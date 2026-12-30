// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Apple Lossless (ALAC): lossless sound in M4A, MOV, MKV and CAF files, 16 to
//! 32 bits, up to eight channels.
//!
//! A packet holds elements of one or two channels. Each channel is a predictor
//! that learns as it goes and what it got wrong, in codes whose size follows
//! the sound; pairs may be mixed, and the lowest bytes of deep samples come as
//! they are. Every packet stands on its own.

use super::bits::BitReader;
use super::{err, Result};

/// What the file says of the stream (its "magic cookie").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub frame_length: u32,
    pub bits: u8,
    pub channels: u8,
    pub rate: u32,
    /// How the codes' size follows the sound: how fast, where from, at most.
    follow: u32,
    start: u32,
    most: u32,
}

impl Config {
    /// From the cookie, also in its older form inside `frma` and `alac` atoms.
    pub fn parse(mut d: &[u8]) -> Option<Config> {
        for kind in [b"frma", b"alac"] {
            if d.get(4..8) == Some(kind) {
                d = d.get(12..)?;
            }
        }
        let d = d.get(..24)?;
        let u32_at = |o: usize| u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
        let c = Config { frame_length: u32_at(0), bits: d[5], follow: d[6] as u32, start: d[7] as u32, most: d[8] as u32, channels: d[9], rate: u32_at(20) };
        let ok = d[4] == 0 && matches!(c.bits, 16 | 20 | 24 | 32) && (1..=8).contains(&c.channels) && (1..=1 << 16).contains(&c.frame_length) && c.rate > 0 && (1..=24).contains(&c.most);
        ok.then_some(c)
    }

    /// Samples a channel in a packet, from its first element's header.
    pub fn packet_samples(&self, d: &[u8]) -> usize {
        let mut r = BitReader::new(d);
        r.skip(3 + 4 + 12);
        let partial = r.flag();
        r.skip(3);
        if partial { r.f(32).min(self.frame_length) as usize } else { self.frame_length as usize }
    }
}

/// Cuts a value to `bits` bits, with its sign.
#[inline]
fn cut(v: i32, bits: u32) -> i32 {
    v << (32 - bits) >> (32 - bits)
}

/// One number: ones, up to nine, then `k` bits less a bit; nine mean `raw` bits as they are.
#[inline]
fn number(r: &mut BitReader, k: u32, raw: u32) -> u32 {
    let ones = (r.peek(9) << 23).leading_ones();
    if ones == 9 {
        r.skip(9);
        return r.f(raw);
    }
    r.skip(ones as usize + 1);
    let v = ones * ((1u32 << k) - 1);
    if k == 0 {
        return v;
    }
    let low = r.peek(k);
    if low < 2 {
        r.skip(k as usize - 1);
        v
    } else {
        r.skip(k as usize);
        v + low - 1
    }
}

/// One channel's part of an element.
#[derive(Default)]
struct Channel {
    mode: u32,
    shift: u32,
    follow: u32,
    coefs: Vec<i16>,
}

impl Channel {
    fn read(r: &mut BitReader) -> Channel {
        let (mode, shift, follow) = (r.f(4), r.f(4), r.f(3));
        let n = r.f(5);
        Channel { mode, shift, follow, coefs: (0..n).map(|_| r.f(16) as u16 as i16).collect() }
    }
}

pub struct Decoder {
    c: Config,
    /// The samples of an element's two channels, and their lowest bytes.
    x: [Vec<i32>; 2],
    low: [Vec<u32>; 2],
}

impl Decoder {
    pub fn new(c: Config) -> Decoder {
        Decoder { c, x: Default::default(), low: Default::default() }
    }

    pub fn channels(&self) -> usize {
        self.c.channels as usize
    }

    /// A packet's samples, interleaved in WAV's order, -1..1, appended to `out`.
    pub fn decode(&mut self, d: &[u8], out: &mut Vec<f32>) -> Result<()> {
        let mut r = BitReader::new(d);
        let (total, base) = (self.channels(), out.len());
        let scale = 1.0 / (1u64 << (self.c.bits - 1)) as f32;
        // Where each channel goes: sent centre first, then pairs, the LFE last.
        let order: &[usize] = match total {
            3 => &[2, 0, 1],
            4 => &[2, 0, 1, 3],
            5 => &[2, 0, 1, 3, 4],
            6 => &[2, 0, 1, 4, 5, 3],
            7 => &[2, 0, 1, 5, 6, 4, 3],
            8 => &[2, 6, 7, 0, 1, 4, 5, 3],
            _ => &[0, 1],
        };
        let mut n = 0;
        let mut ch = 0;
        while ch < total {
            let tag = r.f(3);
            let count = match tag {
                0 | 3 => 1,
                1 => 2,
                // Data that isn't sound.
                4 => {
                    r.skip(4);
                    let align = r.flag();
                    let mut bytes = r.f(8);
                    if bytes == 255 {
                        bytes += r.f(8);
                    }
                    if align {
                        r.byte_align();
                    }
                    r.skip(8 * bytes as usize);
                    continue;
                }
                6 => {
                    let mut bytes = r.f(4);
                    if bytes == 15 {
                        bytes += r.f(8) - 1;
                    }
                    r.skip(8 * bytes as usize);
                    continue;
                }
                7 => break,
                _ => return err("ALAC: a kind of element that isn't used"),
            };
            if r.overrun() || ch + count > total {
                return err("ALAC: a damaged packet");
            }
            let got = self.element(&mut r, count)?;
            if ch == 0 {
                n = got;
                out.resize(base + n * total, 0.0);
            } else if got != n {
                return err("ALAC: channels of different lengths");
            }
            for (k, x) in self.x[..count].iter().enumerate() {
                for (o, v) in out[base + order[ch + k]..].iter_mut().step_by(total).zip(x) {
                    *o = *v as f32 * scale;
                }
            }
            ch += count;
        }
        if n == 0 {
            return err("ALAC: a packet without sound");
        }
        Ok(())
    }

    /// One element into `x`; returns its samples a channel.
    fn element(&mut self, r: &mut BitReader, count: usize) -> Result<usize> {
        r.skip(4 + 12);
        let partial = r.flag();
        let bytes = r.f(2);
        let plain = r.flag();
        let n = if partial { r.f(32) } else { self.c.frame_length };
        if n == 0 || n > self.c.frame_length {
            return err("ALAC: a wrong packet length");
        }
        let n = n as usize;
        let bits = self.c.bits as u32;
        for x in &mut self.x[..count] {
            x.clear();
            x.resize(n, 0);
        }
        if plain {
            for i in 0..n {
                for x in &mut self.x[..count] {
                    x[i] = cut(r.f(bits) as i32, bits);
                }
            }
            return if r.overrun() { err("ALAC: a cut-off packet") } else { Ok(n) };
        }
        // (A pair's difference takes a bit more.)
        let Some(wide) = (bits + count as u32 - 1).checked_sub(8 * bytes).filter(|b| (1..=32).contains(b)) else { return err("ALAC: a wrong sample size") };
        let (mix_shift, mix) = (r.f(8), r.f(8) as u8 as i8 as i32);
        let chans: Vec<Channel> = (0..count).map(|_| Channel::read(r)).collect();
        if bytes > 0 {
            for low in &mut self.low[..count] {
                low.clear();
            }
            for _ in 0..n {
                for low in &mut self.low[..count] {
                    low.push(r.f(8 * bytes));
                }
            }
        }
        for (c, x) in chans.iter().zip(&mut self.x) {
            residual(r, &self.c, c.follow, wide, x);
            if r.overrun() {
                return err("ALAC: a cut-off packet");
            }
            if c.mode != 0 {
                running_sum(x, wide);
            }
            predict(x, c, wide);
        }
        if count == 2 && mix != 0 {
            let (a, b) = self.x.split_at_mut(1);
            for (u, v) in a[0].iter_mut().zip(&mut b[0]) {
                let l = u.wrapping_add(*v).wrapping_sub(mix.wrapping_mul(*v) >> mix_shift.min(31));
                (*u, *v) = (l, l.wrapping_sub(*v));
            }
        }
        if bytes > 0 {
            for (x, low) in self.x[..count].iter_mut().zip(&self.low) {
                for (x, low) in x.iter_mut().zip(low) {
                    *x = (*x << (8 * bytes)) | *low as i32;
                }
            }
        }
        Ok(n)
    }
}

/// What the predictor got wrong: each number's size follows the ones before;
/// after small ones a run of zeros is counted.
fn residual(r: &mut BitReader, c: &Config, follow: u32, wide: u32, x: &mut [i32]) {
    let follow = c.follow * follow / 4;
    let (mut mean, mut odd) = (c.start, 0);
    let mut i = 0;
    while i < x.len() {
        let k = ((mean >> 9) + 3).ilog2().min(c.most);
        let v = number(r, k, wide).wrapping_add(odd);
        // (Even: from 0 up; odd: from -1 down.)
        x[i] = (v >> 1) as i32 ^ -((v & 1) as i32);
        i += 1;
        mean = if v.wrapping_sub(odd) > 0xFFFF { 0xFFFF } else { mean + follow.wrapping_mul(v) - (follow.wrapping_mul(mean) >> 9) };
        odd = 0;
        if mean < 128 && i < x.len() {
            let k = (mean.leading_zeros() - 24 + ((mean + 16) >> 6)).min(c.most);
            let zeros = number(r, k, 16);
            i += zeros as usize;
            odd = (zeros < 0xFFFF) as u32;
            mean = 0;
        }
        if r.overrun() {
            return;
        }
    }
}

fn running_sum(x: &mut [i32], wide: u32) {
    for i in 1..x.len() {
        x[i] = cut(x[i].wrapping_add(x[i - 1]), wide);
    }
}

/// The sound from the predictor's mistakes. Its factors move a step after each sample.
fn predict(x: &mut [i32], c: &Channel, wide: u32) {
    let n = c.coefs.len();
    match n {
        0 => return,
        31 => return running_sum(x, wide),
        _ => {}
    }
    let first = (n + 1).min(x.len());
    running_sum(&mut x[..first], wide);
    // (The factors the other way round: the oldest sample's first.)
    let mut f: Vec<i32> = c.coefs.iter().rev().map(|c| *c as i32).collect();
    let half = if c.shift > 0 { 1i32 << (c.shift - 1) } else { 0 };
    for i in first..x.len() {
        let (before, rest) = x.split_at_mut(i);
        let base = before[i - n - 1];
        let past = &before[i - n..];
        let sum = f.iter().zip(past).fold(half, |s, (f, p)| s.wrapping_add(f.wrapping_mul(p.wrapping_sub(base))));
        let mut wrong = rest[0];
        rest[0] = cut(wrong.wrapping_add(base).wrapping_add(sum >> c.shift), wide);
        if wrong == 0 {
            continue;
        }
        let up = wrong > 0;
        for (j, (f, p)) in f.iter_mut().zip(past).enumerate() {
            let d = base.wrapping_sub(*p);
            let s = if up { d.signum() } else { -d.signum() };
            *f = (*f - s) as i16 as i32;
            wrong = wrong.wrapping_sub((j as i32 + 1).wrapping_mul(s.wrapping_mul(d) >> c.shift));
            if if up { wrong <= 0 } else { wrong >= 0 } {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(bits: u8, ch: u8) -> Vec<u8> {
        let mut c = 4096u32.to_be_bytes().to_vec();
        c.extend([0, bits, 40, 10, 14, ch, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0]);
        c.extend(48000u32.to_be_bytes());
        c
    }

    #[test]
    fn the_cookie_is_read_in_both_forms() {
        let c = Config::parse(&cookie(16, 2)).unwrap();
        assert_eq!((c.frame_length, c.bits, c.channels, c.rate), (4096, 16, 2, 48000));
        let mut old = b"\0\0\0\x0Cfrmaalac\0\0\0\x24alac\0\0\0\0".to_vec();
        old.extend(cookie(16, 2));
        assert_eq!(Config::parse(&old), Some(c));
        assert!(Config::parse(&cookie(17, 2)).is_none() && Config::parse(&cookie(16, 9)).is_none() && Config::parse(&cookie(16, 2)[..20]).is_none());
    }

    /// A short packet with its samples as they are.
    #[test]
    fn plain_samples_are_read() {
        let mut b: Vec<bool> = Vec::new();
        let mut put = |v: u32, n: u32| b.extend((0..n).rev().map(|i| v >> i & 1 == 1));
        for (v, n) in [(1, 3), (0, 16), (1, 1), (0, 2), (1, 1), (2, 32), (0x4000, 16), (0xC000, 16), (0, 16), (0x8000, 16), (7, 3)] {
            put(v, n);
        }
        let d: Vec<u8> = b.chunks(8).map(|c| c.iter().enumerate().fold(0, |a, (i, b)| a | (*b as u8) << (7 - i))).collect();
        let c = Config::parse(&cookie(16, 2)).unwrap();
        assert_eq!(c.packet_samples(&d), 2);
        let mut out = Vec::new();
        Decoder::new(c).decode(&d, &mut out).unwrap();
        assert_eq!(out, [0.5, -0.5, 0.0, -1.0]);
        assert!(Decoder::new(c).decode(&d[..8], &mut out).is_err());
    }
}
