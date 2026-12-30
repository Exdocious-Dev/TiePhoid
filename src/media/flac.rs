// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! FLAC decoder (RFC 9639), written from the specification: fixed and LPC
//! subframes, Rice-coded residuals, stereo decorrelation, any bit depth up to 32.

use super::bits::BitReader;
use super::{err, Result};

fn signed(br: &mut BitReader, n: u32) -> i64 {
    if n == 0 {
        return 0;
    }
    let v = br.f(n) as i64;
    (v << (64 - n)) >> (64 - n)
}

fn unary(br: &mut BitReader) -> u32 {
    let mut n = 0;
    while br.bit() == 0 {
        n += 1;
        if n > 1 << 20 || br.overrun() {
            break;
        }
    }
    n
}

fn residual(br: &mut BitReader, block: usize, order: usize, out: &mut Vec<i64>) -> Result<()> {
    let method = br.f(2);
    if method > 1 {
        return err("FLAC: reserved residual coding");
    }
    let (pbits, escape) = if method == 0 { (4, 15) } else { (5, 31) };
    let porder = br.f(4);
    let parts = 1usize << porder;
    if !block.is_multiple_of(parts) || (block >> porder) < order {
        return err("FLAC: bad partition order");
    }
    for p in 0..parts {
        let n = (block >> porder) - if p == 0 { order } else { 0 };
        let k = br.f(pbits);
        if k == escape {
            let bits = br.f(5);
            for _ in 0..n {
                out.push(signed(br, bits));
            }
        } else {
            for _ in 0..n {
                let q = unary(br) as u64;
                let v = (q << k) | br.f(k) as u64;
                out.push(((v >> 1) as i64) ^ -((v & 1) as i64));
            }
        }
    }
    Ok(())
}

fn subframe(br: &mut BitReader, block: usize, bps: u32) -> Result<Vec<i64>> {
    if br.bit() != 0 {
        return err("FLAC: bad subframe padding");
    }
    let kind = br.f(6);
    let mut wasted = 0;
    if br.flag() {
        wasted = unary(br) + 1;
    }
    if wasted >= bps {
        return err("FLAC: bad wasted-bits count");
    }
    let bps = bps - wasted;
    let mut s: Vec<i64> = Vec::with_capacity(block);
    match kind {
        0 => {
            let v = signed(br, bps);
            s.resize(block, v);
        }
        1 => {
            for _ in 0..block {
                s.push(signed(br, bps));
            }
        }
        8..=12 => {
            let order = (kind - 8) as usize;
            for _ in 0..order {
                s.push(signed(br, bps));
            }
            let mut r = Vec::with_capacity(block);
            residual(br, block, order, &mut r)?;
            for e in r {
                let n = s.len();
                let p = match order {
                    0 => 0,
                    1 => s[n - 1],
                    2 => 2 * s[n - 1] - s[n - 2],
                    3 => 3 * s[n - 1] - 3 * s[n - 2] + s[n - 3],
                    _ => 4 * s[n - 1] - 6 * s[n - 2] + 4 * s[n - 3] - s[n - 4],
                };
                s.push(p + e);
            }
        }
        32..=63 => {
            let order = (kind - 31) as usize;
            for _ in 0..order {
                s.push(signed(br, bps));
            }
            let prec = br.f(4) + 1;
            if prec == 16 {
                return err("FLAC: bad LPC precision");
            }
            let shift = signed(br, 5);
            let coefs: Vec<i64> = (0..order).map(|_| signed(br, prec)).collect();
            let mut r = Vec::with_capacity(block);
            residual(br, block, order, &mut r)?;
            for e in r {
                let n = s.len();
                let mut acc = 0i64;
                for (j, c) in coefs.iter().enumerate() {
                    acc += c * s[n - 1 - j];
                }
                s.push(e + if shift >= 0 { acc >> shift } else { acc << -shift });
            }
        }
        _ => return err("FLAC: reserved subframe type"),
    }
    if wasted > 0 {
        s.iter_mut().for_each(|v| *v <<= wasted);
    }
    Ok(s)
}

/// Decode a whole FLAC file: (sample rate, channels, interleaved samples in -1..1).
pub fn decode(d: &[u8]) -> Result<(u32, u16, Vec<f32>)> {
    let mut p = 0;
    if d.len() > 10 && &d[0..3] == b"ID3" {
        p = 10 + (((d[6] as usize & 0x7F) << 21) | ((d[7] as usize & 0x7F) << 14) | ((d[8] as usize & 0x7F) << 7) | (d[9] as usize & 0x7F));
    }
    if d.get(p..p + 4) != Some(b"fLaC") {
        return err("not a FLAC file");
    }
    p += 4;
    let (mut rate, mut chans, mut bps) = (0u32, 0u16, 0u32);
    loop {
        let h = d.get(p..p + 4).ok_or_else(|| super::MediaError("FLAC: truncated metadata".into()))?;
        let last = h[0] & 0x80 != 0;
        let len = ((h[1] as usize) << 16) | ((h[2] as usize) << 8) | h[3] as usize;
        if h[0] & 0x7F == 0 {
            let si = d.get(p + 4..p + 4 + 18).ok_or_else(|| super::MediaError("FLAC: truncated STREAMINFO".into()))?;
            rate = ((si[10] as u32) << 12) | ((si[11] as u32) << 4) | (si[12] as u32 >> 4);
            chans = ((si[12] >> 1) & 7) as u16 + 1;
            bps = ((((si[12] & 1) as u32) << 4) | (si[13] as u32 >> 4)) + 1;
        }
        p += 4 + len;
        if last {
            break;
        }
    }
    let mut out: Vec<f32> = Vec::new();
    while p + 2 <= d.len() {
        // (A false start or damage: look for the next frame.)
        p += frame(&d[p..], chans, bps, &mut out).unwrap_or(1);
    }
    if rate == 0 {
        return err("FLAC: no STREAMINFO");
    }
    Ok((rate, chans, out))
}

/// Rate, channels and bits from the STREAMINFO block among a file's metadata
/// (`fLaC` before it or not), as MP4 and MKV keep it.
pub fn stream_info(d: &[u8]) -> Option<(u32, u16, u32)> {
    let d = d.strip_prefix(b"fLaC").unwrap_or(d);
    let si = d.get(4..4 + 18).filter(|_| d[0] & 0x7F == 0)?;
    let rate = ((si[10] as u32) << 12) | ((si[11] as u32) << 4) | (si[12] as u32 >> 4);
    let bps = ((((si[12] & 1) as u32) << 4) | (si[13] as u32 >> 4)) + 1;
    (rate > 0 && bps >= 4).then_some((rate, ((si[12] >> 1) & 7) as u16 + 1, bps))
}

/// A frame's header: its samples a channel, bits (0: the stream's), channel code.
fn frame_header(br: &mut BitReader) -> Option<(usize, u32, u32)> {
    if br.f(16) & 0xFFFE != 0xFFF8 {
        return None;
    }
    let bs_code = br.f(4);
    let sr_code = br.f(4);
    let ch_code = br.f(4);
    let ss_code = br.f(3);
    br.skip(1);
    // Frame / sample number, UTF-8 style.
    let first = br.f(8);
    let extra = (first as u8).leading_ones().saturating_sub(1);
    br.skip(8 * extra as usize);
    let block = match bs_code {
        1 => 192,
        2..=5 => 576 << (bs_code - 2),
        6 => br.f(8) as usize + 1,
        7 => br.f(16) as usize + 1,
        8..=15 => 256 << (bs_code - 8),
        _ => return None,
    };
    match sr_code {
        12 => br.skip(8),
        13 | 14 => br.skip(16),
        15 => return None,
        _ => {}
    }
    br.skip(8); // header CRC-8
    let bits = match ss_code {
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        7 => 32,
        _ => 0,
    };
    Some((block, bits, ch_code))
}

/// The samples a channel of the frame in a packet.
pub fn packet_samples(d: &[u8]) -> usize {
    frame_header(&mut BitReader::new(d)).map_or(0, |h| h.0)
}

/// The frame `d` begins with, its samples appended to `out`; returns its length in bytes.
pub fn frame(d: &[u8], chans: u16, bps: u32, out: &mut Vec<f32>) -> Option<usize> {
    let full = (1i64 << (bps.max(1) - 1)) as f32;
    let mut br = BitReader::new(d);
    let (block, bits, ch_code) = frame_header(&mut br)?;
    let fbps = if bits > 0 { bits } else { bps };
    let nch = if ch_code < 8 { ch_code as usize + 1 } else { 2 };
    if ch_code > 10 || nch != chans as usize {
        return None;
    }
    let mut subs = Vec::with_capacity(nch);
    for c in 0..nch {
        let side = matches!((ch_code, c), (8, 1) | (9, 0) | (10, 1));
        match subframe(&mut br, block, fbps + side as u32) {
            Ok(s) if s.len() == block && !br.overrun() => subs.push(s),
            _ => return None,
        }
    }
    match ch_code {
        8 => {
            for i in 0..block {
                subs[1][i] = subs[0][i] - subs[1][i];
            }
        }
        9 => {
            for i in 0..block {
                subs[0][i] += subs[1][i];
            }
        }
        10 => {
            for i in 0..block {
                let (m, s) = (subs[0][i], subs[1][i]);
                let m = (m << 1) | (s & 1);
                subs[0][i] = (m + s) >> 1;
                subs[1][i] = (m - s) >> 1;
            }
        }
        _ => {}
    }
    for i in 0..block {
        for s in &subs {
            out.push(s[i] as f32 / full);
        }
    }
    br.byte_align();
    Some(br.bit_pos() / 8 + 2) // + CRC-16
}

#[cfg(test)]
mod tests {
    /// Lossless: identical to ffmpeg's decode when TIEPHOID_FLAC_REF=<file.flac>|<ref.f32> is set.
    #[test]
    fn matches_reference_decoder() {
        let Ok(v) = std::env::var("TIEPHOID_FLAC_REF") else { return };
        let (f, rf) = v.split_once('|').unwrap();
        let (_, _, ours) = super::decode(&std::fs::read(f).unwrap()).unwrap();
        let r: Vec<f32> = std::fs::read(rf).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        assert_eq!(ours.len(), r.len());
        let diff = ours.iter().zip(&r).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        eprintln!("{} samples, max difference {diff}", r.len());
        assert!(diff < 1e-6);
    }
}
