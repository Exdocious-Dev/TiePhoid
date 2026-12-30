// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Spectral band replication (HE-AAC; ISO/IEC 14496-3, 4.6.18): the AAC core
//! carries the low half of the spectrum at half the sample rate, and a few
//! numbers a frame say how to rebuild the high half from it. The core's sound
//! is split into 32 bands, copied upwards, shaped to the envelope sent, given
//! noise and tones, and put together again at twice the rate. Parametric
//! stereo (`aac_ps`) comes along in the same data.
//!
//! Always the full-rate form (64 bands out), with complex numbers throughout.

use super::aac_ps::Ps;
use super::aac_sbr_tables as t;
use super::bits::BitReader;
use super::{err, Result};
use std::sync::OnceLock;

/// Time slots of a frame (two make one of the format's own "slots").
pub const SLOTS: usize = 32;
/// Slots of the low band kept from the frame before, and how far the
/// envelopes' time runs behind them.
const HISTORY: usize = 8;
const ADJUST: usize = 2;
/// Slots a frame's envelopes may reach into the next frame (3 of the format's).
const REACH: usize = 6;
/// Low-band slots there are past a frame's own: parametric stereo looks ahead into them.
pub const AHEAD: usize = HISTORY - ADJUST;
const MAX_ENV: usize = 5;

pub type C = [f32; 2];
/// A frame's bands: slot, then band.
pub type Bands = Vec<[C; 64]>;

#[inline]
fn mul(a: C, b: C) -> C {
    [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]]
}

// ---------------------------------------------------------------------------
// Variable-length codes

/// Decoding table of a book: the next 20 bits' first 10 lead to a value, or to a search.
struct Code {
    /// (length, value index) by the next 10 bits; length 0: longer than that.
    short: Vec<(u8, u8)>,
    /// (length, code, value index), shortest first.
    long: Vec<(u8, u32, u8)>,
    lav: i32,
}

impl Code {
    fn new((lens, codes): t::Book) -> Code {
        let mut c = Code { short: vec![(0, 0); 1024], long: Vec::new(), lav: lens.len() as i32 / 2 };
        for (i, (&l, &v)) in lens.iter().zip(codes).enumerate() {
            if l <= 10 {
                let first = (v as usize) << (10 - l);
                c.short[first..first + (1 << (10 - l))].fill((l, i as u8));
            } else {
                c.long.push((l, v, i as u8));
            }
        }
        c.long.sort_unstable();
        c
    }
    fn read(&self, r: &mut BitReader) -> i32 {
        let (l, i) = self.short[r.peek(10) as usize];
        if l > 0 {
            r.skip(l as usize);
            return i as i32 - self.lav;
        }
        let v = r.peek(20);
        for &(l, code, i) in &self.long {
            if v >> (20 - l) == code {
                r.skip(l as usize);
                return i as i32 - self.lav;
            }
        }
        // (The books are complete: every pattern is a code.)
        0
    }
}

pub(super) struct Codes {
    /// [balance][3 dB steps][along time]
    env: [[[Code; 2]; 2]; 2],
    noise_t: [Code; 2],
    /// Parametric stereo: [fine][along time], and coherence [along time].
    iid: [[Code; 2]; 2],
    icc: [Code; 2],
}

pub(super) fn codes() -> &'static Codes {
    static T: OnceLock<Codes> = OnceLock::new();
    T.get_or_init(|| {
        let c = Code::new;
        Codes {
            env: [
                [[c(t::ENV_LEVEL_1_5_F), c(t::ENV_LEVEL_1_5_T)], [c(t::ENV_LEVEL_3_F), c(t::ENV_LEVEL_3_T)]],
                [[c(t::ENV_BALANCE_1_5_F), c(t::ENV_BALANCE_1_5_T)], [c(t::ENV_BALANCE_3_F), c(t::ENV_BALANCE_3_T)]],
            ],
            noise_t: [c(t::NOISE_LEVEL_T), c(t::NOISE_BALANCE_T)],
            iid: [[c(t::IID_F), c(t::IID_T)], [c(t::IID_FINE_F), c(t::IID_FINE_T)]],
            icc: [c(t::ICC_F), c(t::ICC_T)],
        }
    })
}

impl Codes {
    pub(super) fn iid(&self, fine: bool, time: bool, r: &mut BitReader) -> i32 {
        self.iid[fine as usize][time as usize].read(r)
    }
    pub(super) fn icc(&self, time: bool, r: &mut BitReader) -> i32 {
        self.icc[time as usize].read(r)
    }
}

// ---------------------------------------------------------------------------
// The filterbanks

struct Filters {
    /// The window, from its first value (0) on.
    window: [f32; 640],
    /// Analysis: for each of the 64 folded samples, what it gives the 32 bands.
    split: Vec<[C; 32]>,
    /// Synthesis: for each band, its real and imaginary part's 128 samples.
    join: Vec<[[f32; 128]; 2]>,
    /// The same at half the rate: 32 bands, 64 samples.
    join_half: Vec<[[f32; 128]; 2]>,
}

fn filters() -> &'static Filters {
    static T: OnceLock<Box<Filters>> = OnceLock::new();
    T.get_or_init(|| {
        use std::f64::consts::PI;
        let window = std::array::from_fn(|n| t::WINDOW[639 - n]);
        let split = (0..64)
            .map(|n| {
                std::array::from_fn(|k| {
                    let a = PI / 64.0 * (k as f64 + 0.5) * (2.0 * n as f64 - 0.5);
                    [(2.0 * a.cos()) as f32, (2.0 * a.sin()) as f32]
                })
            })
            .collect();
        let join = |bands: usize| {
            let wave = |k: usize, n: usize| PI / (2 * bands) as f64 * (k as f64 + 0.5) * (2.0 * n as f64 - (4 * bands - 1) as f64 + if bands == 32 { -0.5 } else { 0.0 });
            (0..bands).map(|k| [std::array::from_fn(|n| (wave(k, n).cos() / 64.0) as f32), std::array::from_fn(|n| (-wave(k, n).sin() / 64.0) as f32)]).collect::<Vec<_>>()
        };
        Box::new(Filters { window, split, join: join(64), join_half: join(32) })
    })
}

/// Sound into 32 bands, 32 samples a slot.
struct Analysis {
    /// The newest sample last; the frame's behind 288 from before.
    x: Vec<f32>,
}

impl Analysis {
    fn new() -> Analysis {
        Analysis { x: vec![0.0; 288] }
    }
    fn run(&mut self, pcm: &[f32], out: &mut [[C; 32]]) {
        let f = filters();
        self.x.truncate(288);
        self.x.extend_from_slice(pcm);
        for (l, o) in out.iter_mut().enumerate() {
            let newest = 288 + l * 32 + 31;
            let mut u = [0f32; 64];
            for j in 0..5 {
                for (n, v) in u.iter_mut().enumerate() {
                    let i = n + 64 * j;
                    *v += self.x[newest - i] * f.window[2 * i];
                }
            }
            *o = [[0.0; 2]; 32];
            for (v, s) in u.iter().zip(&f.split) {
                for (o, s) in o.iter_mut().zip(s) {
                    o[0] += v * s[0];
                    o[1] += v * s[1];
                }
            }
        }
        let n = self.x.len();
        self.x.copy_within(n - 288.., 0);
    }
}

/// 64 bands into sound, 64 samples a slot (`half`: the lower 32, 32 samples).
pub(super) struct Synthesis {
    /// The last ten slots' 128 values each, the newest at `at`.
    v: Vec<f32>,
    at: usize,
    half: bool,
}

impl Synthesis {
    pub(super) fn new(half: bool) -> Synthesis {
        Synthesis { v: vec![0.0; 1280], at: 0, half }
    }
    /// `bands`: how many hold anything.
    pub(super) fn run(&mut self, x: &[[C; 64]], bands: usize, out: &mut [f32]) {
        let f = filters();
        // (At half the rate: half the samples, every other value of the window.)
        let n_out = if self.half { 32 } else { 64 };
        let join = if self.half { &f.join_half } else { &f.join };
        for (x, out) in x.iter().zip(out.chunks_exact_mut(n_out)) {
            self.at = (self.at + 9) % 10;
            let mut v = [0f32; 128];
            for (x, j) in x.iter().zip(join).take(bands) {
                for ((v, a), b) in v.iter_mut().zip(&j[0]).zip(&j[1]) {
                    *v += x[0] * a + x[1] * b;
                }
            }
            self.v[self.at * 128..][..128].copy_from_slice(&v);
            out.fill(0.0);
            for n in 0..10 {
                // Even parts from the slot's first half, odd ones from its second.
                let slot = (self.at + n) % 10;
                let from = &self.v[slot * 128 + n_out * (n & 1)..][..n_out];
                if self.half {
                    for ((o, v), w) in out.iter_mut().zip(from).zip(f.window[n * 64..].iter().step_by(2)) {
                        *o += v * w;
                    }
                } else {
                    for ((o, v), w) in out.iter_mut().zip(from).zip(&f.window[n * 64..]) {
                        *o += v * w;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// What is sent

/// The header (sbr_header): sent now and then, and in force until the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    fine_steps: bool,
    start_freq: u8,
    stop_freq: u8,
    xover: u8,
    freq_scale: u8,
    alter_scale: bool,
    noise_bands: u8,
    limiter_bands: u8,
    limiter_gains: u8,
    interpolate: bool,
    smoothing_off: bool,
}

impl Header {
    fn read(r: &mut BitReader) -> Header {
        let mut h = Header { fine_steps: !r.flag(), start_freq: r.f(4) as u8, stop_freq: r.f(4) as u8, xover: r.f(3) as u8, freq_scale: 2, alter_scale: true, noise_bands: 2, limiter_bands: 2, limiter_gains: 2, interpolate: true, smoothing_off: true };
        r.f(2);
        let (one, two) = (r.flag(), r.flag());
        if one {
            (h.freq_scale, h.alter_scale, h.noise_bands) = (r.f(2) as u8, r.flag(), r.f(2) as u8);
        }
        if two {
            (h.limiter_bands, h.limiter_gains, h.interpolate, h.smoothing_off) = (r.f(2) as u8, r.f(2) as u8, r.flag(), r.flag());
        }
        h
    }
    /// Whether the band tables stay as they are.
    fn same_bands(&self, o: &Header) -> bool {
        let k = |h: &Header| (h.start_freq, h.stop_freq, h.xover, h.freq_scale, h.alter_scale, h.noise_bands);
        k(self) == k(o)
    }
}

/// The band tables a header stands for (4.6.18.3.2).
#[derive(Clone, Default)]
struct Tables {
    /// Envelope bands' borders: coarse, fine.
    env: [Vec<usize>; 2],
    noise: Vec<usize>,
    limits: Vec<usize>,
    /// Copies of low bands upwards: (from, how many).
    patches: Vec<(usize, usize)>,
    /// The first band rebuilt, and how many.
    kx: usize,
    m: usize,
}

fn near(v: f64) -> usize {
    (v + 0.5).floor().max(0.0) as usize
}

impl Tables {
    fn new(h: &Header, rate: u32) -> Result<Tables> {
        let fs = rate as f64;
        let by_rate = |a: f64, b: f64, c: f64| if rate < 32000 { a } else if rate < 64000 { b } else { c };
        let start = near(by_rate(3000.0, 4000.0, 5000.0) * 128.0 / fs) as i32;
        let offsets: [i32; 16] = match rate {
            0..=16000 => [-8, -7, -6, -5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7],
            16001..=22050 => [-5, -4, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13],
            22051..=24000 => [-5, -3, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
            24001..=32000 => [-6, -4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16],
            32001..=64000 => [-4, -2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20],
            _ => [-2, -1, 0, 1, 2, 3, 4, 5, 6, 7, 9, 11, 13, 16, 20, 24],
        };
        let k0 = (start + offsets[h.start_freq as usize & 15]).max(1) as usize;
        // `n` steps from a to b, each as many times the last (whole bands), by size.
        let steps = |a: f64, b: f64, n: usize| -> Vec<usize> {
            let at = |k: usize| near(a * (b / a).powf(k as f64 / n as f64));
            let mut d: Vec<usize> = (0..n).map(|k| at(k + 1) - at(k)).collect();
            d.sort_unstable();
            d
        };
        let k2 = match h.stop_freq {
            14 => 2 * k0,
            15 => 3 * k0,
            n => {
                let stop = near(by_rate(6000.0, 8000.0, 10000.0) * 128.0 / fs);
                stop + steps(stop as f64, 64.0, 13)[..n as usize].iter().sum::<usize>()
            }
        }
        .min(64);
        let widest = if rate <= 32000 { 48 } else if rate <= 44100 { 35 } else { 32 };
        if k2 <= k0 || k2 - k0 > widest {
            return err("HE-AAC: a band range that isn't allowed");
        }
        // The master table.
        let mut master = vec![k0];
        let push = |v: &mut Vec<usize>, d: &[usize]| {
            for d in d {
                v.push(v[v.len() - 1] + d);
            }
        };
        if h.freq_scale == 0 {
            let (dk, span) = (1 + h.alter_scale as usize, k2 - k0);
            let n = if dk == 1 { span / 2 * 2 } else { (span + 2) / 4 * 2 };
            if n == 0 {
                return err("HE-AAC: no bands");
            }
            let mut d = vec![dk; n];
            let mut left = span as i32 - (n * dk) as i32;
            let mut k = if left > 0 { n - 1 } else { 0 };
            while left != 0 {
                if left > 0 {
                    d[k] += 1;
                    k = k.saturating_sub(1);
                    left -= 1;
                } else {
                    d[k] -= 1;
                    k = (k + 1).min(n - 1);
                    left += 1;
                }
            }
            push(&mut master, &d);
        } else {
            let per_octave = [12.0, 10.0, 8.0][h.freq_scale as usize - 1];
            let warp = if h.alter_scale { 1.3 } else { 1.0 };
            let two = k2 as f64 / k0 as f64 > 2.2449;
            let k1 = if two { 2 * k0 } else { k2 };
            let count = |a: usize, b: usize, warp: f64| 2 * near(per_octave * (b as f64 / a as f64).log2() / (2.0 * warp));
            let n0 = count(k0, k1, 1.0);
            if n0 == 0 {
                return err("HE-AAC: no bands");
            }
            let d0 = steps(k0 as f64, k1 as f64, n0);
            push(&mut master, &d0);
            if two {
                let n1 = count(k1, k2, warp);
                if n1 > 0 {
                    let mut d1 = steps(k1 as f64, k2 as f64, n1);
                    let most = d0[n0 - 1];
                    if d1[0] < most {
                        let change = (most - d1[0]).min((d1[n1 - 1] - d1[0]) / 2);
                        d1[0] += change;
                        d1[n1 - 1] -= change;
                        d1.sort_unstable();
                    }
                    push(&mut master, &d1);
                }
            }
            if d0[0] == 0 {
                return err("HE-AAC: a band with nothing in it");
            }
        }
        // The envelope's bands.
        let xover = h.xover as usize;
        if xover + 1 >= master.len() {
            return err("HE-AAC: no bands above the crossover");
        }
        let high = master[xover..].to_vec();
        let n = high.len() - 1;
        let low: Vec<usize> = std::iter::once(high[0]).chain((1..=n.div_ceil(2)).map(|k| high[2 * k - (n & 1)])).collect();
        let (kx, m) = (high[0], high[n] - high[0]);
        if kx > 32 {
            return err("HE-AAC: the crossover is too high");
        }
        // The noise's.
        let nq = near(h.noise_bands as f64 * (k2 as f64 / kx as f64).log2()).max(1);
        if nq > 5 {
            return err("HE-AAC: too many noise bands");
        }
        let (mut noise, mut i, n_low) = (vec![low[0]], 0, low.len() - 1);
        for k in 1..=nq {
            i += (n_low - i) / (nq + 1 - k);
            noise.push(low[i]);
        }
        // Where the high bands are copied from.
        let goal = near(2.048e6 / fs);
        let mut k = if goal < kx + m { master.iter().position(|b| *b >= goal).unwrap_or(master.len() - 1) } else { master.len() - 1 };
        let (mut msb, mut usb, mut patches) = (k0, kx, Vec::<(usize, usize)>::new());
        for _ in 0..64 {
            let (mut j, mut sb, mut odd);
            j = k;
            loop {
                sb = master[j];
                odd = (sb + k0) & 1; // (sb - 2 + k0) mod 2
                if sb <= k0 + msb - 1 - odd || j == 0 {
                    break;
                }
                j -= 1;
            }
            let count = sb.saturating_sub(usb);
            if count > 0 {
                // (The copy ends just below the first band of the master table.)
                let Some(from) = k0.checked_sub(odd + count) else { return err("HE-AAC: no low bands to copy") };
                patches.push((from, count));
                usb = sb;
                msb = sb;
            } else {
                msb = kx;
            }
            if master[k] < sb + 3 {
                k = master.len() - 1;
            }
            if sb == kx + m {
                break;
            }
        }
        if patches.len() > 1 && patches.last().is_some_and(|p| p.1 < 3) {
            patches.pop();
        }
        if patches.is_empty() || patches.len() > 6 || patches.iter().any(|p| p.0 + p.1 > 32) {
            return err("HE-AAC: bands that can't be copied");
        }
        // The limiter's bands: the coarse ones and the copies' borders, thinned out.
        let limits = if h.limiter_bands == 0 {
            vec![low[0], low[n_low]]
        } else {
            let per_octave = [1.2, 2.0, 3.0][h.limiter_bands as usize - 1];
            let mut borders = vec![kx];
            for p in &patches {
                borders.push(borders[borders.len() - 1] + p.1);
            }
            let mut l = low.clone();
            l.extend_from_slice(&borders[1..patches.len()]);
            l.sort_unstable();
            let mut k = 1;
            while k < l.len() {
                if (l[k] as f64 / l[k - 1] as f64).log2() * per_octave >= 0.49 {
                    k += 1;
                } else if l[k] == l[k - 1] || !borders.contains(&l[k]) {
                    l.remove(k);
                } else if !borders.contains(&l[k - 1]) {
                    l.remove(k - 1);
                } else {
                    k += 1;
                }
            }
            l
        };
        Ok(Tables { env: [low, high], noise, limits, patches, kx, m })
    }
}

/// A frame's division in time (sbr_grid), in the format's slots (16 a frame).
#[derive(Clone, Default)]
struct Grid {
    borders: Vec<usize>,
    fine: Vec<bool>,
    noise: Vec<usize>,
    /// The envelope a transient starts in.
    attack: Option<usize>,
    /// Steps of 3 dB (else 1.5).
    coarse_steps: bool,
}

impl Grid {
    fn read(r: &mut BitReader, h: &Header) -> Result<Grid> {
        let class = r.f(2);
        let mut coarse_steps = !h.fine_steps;
        let rel = |r: &mut BitReader, n: usize| -> Vec<usize> { (0..n).map(|_| 2 * r.f(2) as usize + 2).collect() };
        // (ceil(log2(n + 1)) bits)
        let pointer = |r: &mut BitReader, n: usize| r.f(usize::BITS - n.leading_zeros()) as usize;
        let (borders, fine, attack, middle);
        if class == 0 {
            let n = 1usize << r.f(2);
            if n == 1 {
                coarse_steps = false;
            }
            fine = vec![r.flag(); n];
            borders = (0..=n).map(|k| k * 16 / n).collect();
            attack = None;
            middle = n / 2;
        } else {
            let (mut lead, mut trail) = (0, 16);
            if class & 2 != 0 {
                lead = r.f(2) as usize;
            }
            if class & 1 != 0 {
                trail = 16 + r.f(2) as usize;
            }
            let n0 = if class & 2 != 0 { r.f(2) as usize } else { 0 };
            let n1 = if class & 1 != 0 { r.f(2) as usize } else { 0 };
            let (before, after) = (rel(r, n0), rel(r, n1));
            let n = n0 + n1 + 1;
            let mut b = vec![lead];
            for d in before {
                b.push(b[b.len() - 1] + d);
            }
            let mut back = vec![trail];
            for d in after {
                let Some(v) = back[back.len() - 1].checked_sub(d) else { return err("HE-AAC: a wrong time grid") };
                back.push(v);
            }
            back.reverse();
            b.extend(back);
            borders = b;
            let p = pointer(r, n);
            let mut f: Vec<bool> = (0..n).map(|_| r.flag()).collect();
            if class == 1 {
                f.reverse();
            }
            fine = f;
            if p > n + 1 {
                return err("HE-AAC: a wrong time grid");
            }
            if class == 2 {
                attack = (p > 1).then(|| p - 1);
                middle = match p {
                    0 => 1,
                    1 => n - 1,
                    p => p - 1,
                };
            } else {
                attack = (p > 0).then(|| n + 1 - p);
                middle = if p > 1 { n + 1 - p } else { n - 1 };
            }
        }
        let n = fine.len();
        if n > MAX_ENV || borders.windows(2).any(|w| w[0] >= w[1]) || borders[n] > 16 + REACH / 2 {
            return err("HE-AAC: a wrong time grid");
        }
        let noise = if n > 1 { vec![borders[0], borders[middle.min(n)], borders[n]] } else { vec![borders[0], borders[n]] };
        if noise.windows(2).any(|w| w[0] >= w[1]) {
            return err("HE-AAC: a wrong time grid");
        }
        Ok(Grid { borders, fine, noise, attack, coarse_steps })
    }
}

/// One channel's numbers for a frame.
#[derive(Clone, Default)]
struct Side {
    grid: Grid,
    /// How the low band's own peaks are flattened, per noise band.
    invf: Vec<u8>,
    /// Envelope and noise, as sent: per envelope, per band.
    env: Vec<Vec<i32>>,
    noise: Vec<Vec<i32>>,
    /// Bands with a tone, by fine band.
    tones: Vec<bool>,
}

/// What a channel keeps from frame to frame.
struct Channel {
    side: Side,
    split: Analysis,
    /// The low band: `HISTORY` slots from before, the frame's 32.
    low: Vec<[C; 32]>,
    /// The high band as made, from the frame's start; its end belongs to the next.
    high: Bands,
    chirp: [f32; 5],
    invf_before: [u8; 5],
    /// The last frame's kx, m, and where its envelopes ended (past its end).
    before: (usize, usize, usize),
    /// Its last envelope was the transient's.
    attack_last: bool,
    /// Tones that were on in the last envelope, by band above kx.
    tones_on: [bool; 64],
    /// The last gains and noise levels, for smoothing (the newest last).
    gains: Vec<([f32; 64], [f32; 64])>,
    noise_at: usize,
    tone_at: usize,
    /// Envelope and noise were sent whole since the start (not only as
    /// differences from a frame that was never read).
    whole: [bool; 2],
}

impl Channel {
    fn new() -> Channel {
        Channel {
            side: Side::default(),
            split: Analysis::new(),
            low: vec![[[0.0; 2]; 32]; HISTORY + SLOTS],
            high: vec![[[0.0; 2]; 64]; SLOTS + REACH],
            chirp: [0.0; 5],
            invf_before: [0; 5],
            before: (32, 0, 0),
            attack_last: false,
            tones_on: [false; 64],
            gains: Vec::new(),
            noise_at: 0,
            tone_at: 0,
            whole: [false; 2],
        }
    }
}

/// Spectral band replication of one element (a channel, or a pair).
pub struct Sbr {
    rate: u32,
    header: Option<Header>,
    tables: Tables,
    ch: Vec<Channel>,
    coupled: bool,
    /// This frame's data was read and is whole.
    ready: bool,
    /// The band tables are new since the last frame made.
    reset: bool,
    ps: Option<Box<Ps>>,
    out: Vec<Synthesis>,
    /// Samples given a slot.
    per_slot: usize,
    /// Frames of the stream before the next one, for a decoder started in the
    /// middle: the noise carries on where it would be.
    frame: usize,
    /// Frames made here.
    made: usize,
    x: Bands,
}

impl Sbr {
    /// `rate`: twice the core's, the rate it gives unless `half`. `header`: one known from
    /// elsewhere in the stream, until its own comes.
    pub fn new(rate: u32, channels: usize, header: Option<Header>, half: bool) -> Sbr {
        let mut s = Sbr {
            rate,
            header: None,
            tables: Tables::default(),
            ch: (0..channels).map(|_| Channel::new()).collect(),
            coupled: false,
            ready: false,
            reset: true,
            ps: None,
            out: (0..2).map(|_| Synthesis::new(half)).collect(),
            per_slot: if half { 32 } else { 64 },
            frame: 0,
            made: 0,
            x: vec![[[0.0; 2]; 64]; SLOTS + AHEAD],
        };
        if let Some(h) = header {
            let _ = s.set_header(h);
        }
        s
    }

    /// The next frame is not the stream's first, but this one.
    pub fn starts_at(mut self, frame: usize) -> Sbr {
        self.frame = frame;
        self
    }

    fn set_header(&mut self, h: Header) -> Result<()> {
        if !self.header.is_some_and(|o| o.same_bands(&h)) {
            self.header = None;
            self.tables = Tables::new(&h, self.rate)?;
            self.reset = true;
        }
        self.header = Some(h);
        Ok(())
    }

    /// The SBR data of the next frame (a fill element's payload).
    pub fn read(&mut self, payload: &[u8]) -> Result<()> {
        self.ready = false;
        let mut r = BitReader::new(payload);
        match r.f(4) {
            13 => {}
            14 => r.skip(10), // (a check sum)
            _ => return Ok(()),
        }
        if r.flag() {
            let h = Header::read(&mut r);
            self.set_header(h)?;
        }
        let Some(h) = self.header else { return Ok(()) };
        if r.flag() {
            r.skip(4 * self.ch.len()); // reserved
        }
        let pair = self.ch.len() == 2;
        let coupled = pair && r.flag();
        let mut s: Vec<Side> = Vec::new();
        s.push(Side { grid: Grid::read(&mut r, &h)?, ..Default::default() });
        if pair {
            let grid = if coupled { s[0].grid.clone() } else { Grid::read(&mut r, &h)? };
            s.push(Side { grid, ..Default::default() });
        }
        // Which envelopes are told from the one before (else from their own first band).
        let along: Vec<(Vec<bool>, Vec<bool>)> = s.iter().map(|s| ((0..s.grid.fine.len()).map(|_| r.flag()).collect(), (1..s.grid.noise.len()).map(|_| r.flag()).collect())).collect();
        let nq = self.tables.noise.len() - 1;
        for c in 0..if coupled { 1 } else { s.len() } {
            s[c].invf = (0..nq).map(|_| r.f(2) as u8).collect();
        }
        if coupled {
            s[1].invf = s[0].invf.clone();
        }
        if coupled {
            for (c, along) in along.iter().enumerate() {
                s[c].env = self.read_env(&mut r, &s[c].grid, &along.0, c, c == 1)?;
                s[c].noise = self.read_noise(&mut r, &along.1, c, c == 1)?;
            }
        } else {
            for (c, along) in along.iter().enumerate() {
                s[c].env = self.read_env(&mut r, &s[c].grid, &along.0, c, false)?;
            }
            for (c, along) in along.iter().enumerate() {
                s[c].noise = self.read_noise(&mut r, &along.1, c, false)?;
            }
        }
        let fine = self.tables.env[1].len() - 1;
        for s in &mut s {
            s.tones = if r.flag() { (0..fine).map(|_| r.flag()).collect() } else { vec![false; fine] };
        }
        if r.flag() {
            let mut n = r.f(4) as usize;
            if n == 15 {
                n += r.f(8) as usize;
            }
            let end = r.bit_pos() + 8 * n;
            while r.bit_pos() + 7 < end && !r.overrun() {
                let id = r.f(2);
                if id != 2 || pair {
                    break; // (nothing else is defined)
                }
                let ps = self.ps.get_or_insert_with(|| Box::new(Ps::new()));
                ps.read(&mut r);
            }
        }
        if r.overrun() {
            return err("HE-AAC: a frame's data is cut off");
        }
        for ((c, s), (env, noise)) in self.ch.iter_mut().zip(s).zip(&along) {
            c.whole = [c.whole[0] || env.contains(&false), c.whole[1] || noise.contains(&false)];
            c.side = s;
        }
        self.coupled = coupled;
        self.ready = true;
        Ok(())
    }

    fn read_env(&self, r: &mut BitReader, g: &Grid, along: &[bool], c: usize, balance: bool) -> Result<Vec<Vec<i32>>> {
        let book = &codes().env[balance as usize][g.coarse_steps as usize];
        let step = 1 + balance as i32;
        let first = 7 - g.coarse_steps as u32 - balance as u32;
        let old = &self.ch[c].side;
        let mut last: Option<(Vec<i32>, bool)> = old.env.last().map(|e| (e.clone(), old.grid.fine.last() == Some(&true)));
        let mut out: Vec<Vec<i32>> = Vec::new();
        for (&fine, &time) in g.fine.iter().zip(along) {
            let bands = &self.tables.env[fine as usize];
            let n = bands.len() - 1;
            let mut e = Vec::with_capacity(n);
            if time {
                // From the envelope before; where that had other bands, from the one that holds it.
                let prev = last.as_ref().filter(|(v, f)| v.len() + 1 == self.tables.env[*f as usize].len());
                for (k, &from) in bands[..n].iter().enumerate() {
                    let p = prev.map_or(0, |(v, f)| if *f == fine { v[k] } else { v[self.tables.env[*f as usize].partition_point(|b| *b <= from).saturating_sub(1).min(v.len() - 1)] });
                    e.push(p + step * book[1].read(r));
                }
            } else {
                let mut v = step * r.f(first) as i32;
                e.push(v);
                for _ in 1..n {
                    v += step * book[0].read(r);
                    e.push(v);
                }
            }
            if e.iter().any(|v| !(0..=127).contains(v)) {
                return err("HE-AAC: a wrong envelope");
            }
            last = Some((e.clone(), fine));
            out.push(e);
        }
        Ok(out)
    }

    fn read_noise(&self, r: &mut BitReader, along: &[bool], c: usize, balance: bool) -> Result<Vec<Vec<i32>>> {
        let n = self.tables.noise.len() - 1;
        let step = 1 + balance as i32;
        let mut last = self.ch[c].side.noise.last().filter(|v| v.len() == n).cloned().unwrap_or_else(|| vec![0; n]);
        let mut out = Vec::new();
        for &time in along {
            if time {
                let book = &codes().noise_t[balance as usize];
                last.iter_mut().for_each(|v| *v += step * book.read(r));
            } else {
                // (Its steps along the bands use the envelope's 3 dB book.)
                let book = &codes().env[balance as usize][1][0];
                last[0] = step * r.f(5) as i32;
                for k in 1..n {
                    last[k] = last[k - 1] + step * book.read(r);
                }
            }
            if last.iter().any(|v| !(0..=30).contains(v)) {
                return err("HE-AAC: a wrong noise level");
            }
            out.push(last.clone());
        }
        Ok(out)
    }

    /// The envelope and noise as energies (4.6.18.3.5), per channel.
    fn energies(&self) -> Vec<(Vec<Vec<f32>>, Vec<Vec<f32>>)> {
        let p = |v: f32| v.exp2();
        let steps = |c: usize| if self.ch[c].side.grid.coarse_steps { 1.0 } else { 0.5 };
        if !self.coupled {
            return self
                .ch
                .iter()
                .enumerate()
                .map(|(c, ch)| {
                    let a = steps(c);
                    (ch.side.env.iter().map(|e| e.iter().map(|v| p(6.0 + *v as f32 * a)).collect()).collect(), ch.side.noise.iter().map(|q| q.iter().map(|v| p((6 - *v) as f32)).collect()).collect())
                })
                .collect();
        }
        // A level and a balance between the two.
        let (a, b) = (&self.ch[0].side, &self.ch[1].side);
        let k = steps(0);
        let share = |level: &[Vec<i32>], bal: &[Vec<i32>], f: &dyn Fn(i32) -> f32, mid: f32, k: f32, right: bool| -> Vec<Vec<f32>> {
            let side = if right { 1.0 } else { -1.0 };
            level.iter().zip(bal).map(|(l, b)| l.iter().zip(b).map(|(l, b)| f(*l) / (1.0 + p(side * (*b as f32 - mid) * k))).collect()).collect()
        };
        let e = |v: i32| p(7.0 + v as f32 * k);
        let q = |v: i32| p((7 - v) as f32);
        [false, true].map(|right| (share(&a.env, &b.env, &e, 12.0 / k, k, right), share(&a.noise, &b.noise, &q, 12.0, 1.0, right))).into()
    }

    /// A frame: the core's sound (1024 samples a channel, 16-bit scale) into
    /// 2048 a channel. Returns the channels given (2 for a pair, or with
    /// parametric stereo).
    pub fn process(&mut self, pcm: &[&[f32]], out: &mut [Vec<f32>; 2]) -> usize {
        let ready = std::mem::take(&mut self.ready) && self.header.is_some();
        let energies = if ready { self.energies() } else { Vec::new() };
        if ready && std::mem::take(&mut self.reset) {
            for c in &mut self.ch {
                // (From the stream's start it counts from where the data does.)
                let before = self.frame.checked_sub(self.made).filter(|f| *f > 0).map_or(0, |_| self.frame * SLOTS + c.side.grid.borders[0] * 2);
                c.noise_at = (before * self.tables.m) & 511;
                c.gains.clear();
                c.tones_on = [false; 64];
            }
        }
        self.frame += 1;
        self.made += 1;
        let mut given = 0;
        for (i, c) in self.ch.iter_mut().enumerate() {
            c.low.copy_within(SLOTS.., 0);
            c.split.run(pcm[i], &mut c.low[HISTORY..]);
            // What the last frame's envelopes already made of this one.
            c.high.copy_within(SLOTS.., 0);
            c.high[REACH..].fill([[0.0; 2]; 64]);
            let (kx, m, end) = if ready {
                let h = self.header.as_ref().expect("a header");
                rebuild(c, &self.tables, h, &energies[i].0, &energies[i].1);
                let last = c.side.grid.borders.last().map_or(SLOTS, |b| b * 2);
                (self.tables.kx, self.tables.m, last - SLOTS)
            } else {
                // Nothing sent: the core's sound on its own.
                c.attack_last = false;
                c.tones_on = [false; 64];
                (32, 0, 0)
            };
            let (kx0, _, end0) = c.before;
            for (l, x) in self.x.iter_mut().enumerate() {
                *x = [[0.0; 2]; 64];
                let k = if l < end0 { kx0 } else { kx };
                x[..k].copy_from_slice(&c.low[l + ADJUST][..k]);
                if let Some(h) = c.high.get(l).filter(|_| l < SLOTS) {
                    x[k..].copy_from_slice(&h[k..]);
                }
            }
            c.before = (kx, m, end);
            let used = if m == 0 && end0 == 0 { 32 } else { 64 };
            if let Some(ps) = self.ps.as_mut().filter(|_| pcm.len() == 1) {
                let (l, r) = ps.process(&self.x, kx + m);
                for (k, x) in [l, r].into_iter().enumerate() {
                    out[k].resize(self.per_slot * SLOTS, 0.0);
                    self.out[k].run(x, 64, &mut out[k]);
                }
                return 2;
            }
            out[i].resize(self.per_slot * SLOTS, 0.0);
            self.out[i].run(&self.x[..SLOTS], used, &mut out[i]);
            given += 1;
        }
        given
    }

    /// Its data has parametric stereo in it (one channel makes two).
    pub fn stereo_from_mono(&self) -> bool {
        self.ps.is_some()
    }

    pub fn channels(&self) -> usize {
        self.ch.len()
    }

    /// All it needs from earlier frames was sent: a decoder started in the
    /// middle now gives what one from the start does.
    /// (`stereo`: the stream is known to have parametric stereo.)
    pub fn settled(&self, stereo: bool) -> bool {
        self.ch.iter().all(|c| c.whole == [true; 2]) && self.ps.as_ref().map_or(!stereo, |p| p.settled())
    }

    /// The header in force.
    pub fn header(&self) -> Option<Header> {
        self.header
    }
}

/// How much of the low band's peaks to take away (4.6.18.5): from the last
/// frame's setting and this one's.
fn chirp(before: u8, now: u8, last: f32) -> f32 {
    let new = match (before, now) {
        (0, 1) | (1, 0) => 0.6,
        (_, 0) => 0.0,
        (_, 1) => 0.75,
        (_, 2) => 0.9,
        _ => 0.98,
    };
    let v = if new < last { 0.75 * new + 0.25 * last } else { 0.90625 * new + 0.09375 * last };
    if v < 0.015625 { 0.0 } else { v.min(0.99609375) }
}

/// The two predictor values of a low band over the whole frame (covariance method).
fn predictor(low: &[[C; 32]], k: usize) -> [C; 2] {
    let x = |n: usize| low[n][k];
    // phi(i, j): sums of x(n - i) times x(n - j)'s conjugate, n from 2 on.
    let n = SLOTS + REACH;
    let mut p = [[0f64; 2]; 5]; // 01, 02, 12, (11, 22)
    for i in 2..n + 2 {
        let (a, b, c) = (x(i), x(i - 1), x(i - 2));
        let f = |a: C, b: C| [(a[0] * b[0] + a[1] * b[1]) as f64, (a[1] * b[0] - a[0] * b[1]) as f64];
        for (p, v) in p.iter_mut().zip([f(a, b), f(a, c), f(b, c), f(b, b), f(c, c)]) {
            p[0] += v[0];
            p[1] += v[1];
        }
    }
    let [p01, p02, p12, p11, p22] = p;
    let (p11, p22) = (p11[0], p22[0]);
    let m = |a: [f64; 2], b: [f64; 2]| [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
    let d = p22 * p11 - (p12[0] * p12[0] + p12[1] * p12[1]) / (1.0 + 1e-6);
    let a1 = if d == 0.0 {
        [0.0; 2]
    } else {
        let v = m(p01, p12);
        [(v[0] - p02[0] * p11) / d, (v[1] - p02[1] * p11) / d]
    };
    let a0 = if p11 == 0.0 {
        [0.0; 2]
    } else {
        let v = m(a1, [p12[0], -p12[1]]);
        [-(p01[0] + v[0]) / p11, -(p01[1] + v[1]) / p11]
    };
    if [a0, a1].iter().any(|a| a[0] * a[0] + a[1] * a[1] >= 16.0) {
        return [[0.0; 2]; 2];
    }
    [[a0[0] as f32, a0[1] as f32], [a1[0] as f32, a1[1] as f32]]
}

/// One channel's high band for the frame: copied up from the low band, then
/// brought to the envelope sent (4.6.18.6 and 4.6.18.7).
fn rebuild(c: &mut Channel, t: &Tables, h: &Header, env: &[Vec<f32>], noise: &[Vec<f32>]) {
    let g = c.side.grid.clone();
    let (kx, m) = (t.kx, t.m);
    let (from, to) = (g.borders[0] * 2, g.borders[g.fine.len()] * 2);
    // The copies, their peaks flattened as asked.
    let mut bw = [0f32; 5];
    for (k, now) in c.side.invf.iter().enumerate() {
        bw[k] = chirp(c.invf_before[k], *now, c.chirp[k]);
        c.invf_before[k] = *now;
    }
    c.chirp = bw;
    let mut copy = vec![[[0f32; 2]; 64]; to]; // slot, band above kx
    let mut at = 0;
    for &(first, count) in &t.patches {
        for x in 0..count {
            let (p, k) = (first + x, at + x);
            if k >= m {
                break;
            }
            let b = bw[(t.noise.partition_point(|n| *n <= kx + k) - 1).min(4)];
            let [a0, a1] = if b > 0.0 { predictor(&c.low, p) } else { [[0.0; 2]; 2] };
            let (a0, a1) = ([a0[0] * b, a0[1] * b], [a1[0] * b * b, a1[1] * b * b]);
            for (l, o) in copy.iter_mut().enumerate().take(to).skip(from) {
                let (u, v) = (mul(a0, c.low[l + 1][p]), mul(a1, c.low[l][p]));
                let w = c.low[l + ADJUST][p];
                o[k] = [w[0] + u[0] + v[0], w[1] + u[1] + v[1]];
            }
        }
        at += count;
    }
    // Tones sit in the middle of their fine band; one that starts, starts with the transient.
    let fine = &t.env[1];
    let mut tone_at = [false; 64];
    for (i, on) in c.side.tones.iter().enumerate() {
        tone_at[(fine[i] + fine[i + 1]) / 2 - kx] = *on;
    }
    let limit = [0.70795f32, 1.0, 1.41254, 1e10][h.limiter_gains as usize & 3];
    let smooth = !h.smoothing_off;
    const SMOOTH: [f32; 5] = [0.333_333_33, 0.301_502_83, 0.218_169_5, 0.115_163_83, 0.031_830_5];
    let attack_before = std::mem::take(&mut c.attack_last);
    for (e, (w, energy)) in g.borders.windows(2).zip(env).enumerate() {
        let (l0, l1) = (w[0] * 2, w[1] * 2);
        let bands = &t.env[g.fine[e] as usize];
        let q = noise.iter().zip(&g.noise[1..]).find(|(_, end)| w[0] < **end).map_or(&noise[noise.len() - 1], |x| x.0);
        let sharp = g.attack == Some(e) || (e == 0 && attack_before);
        // By band: the energy sent, the noise's part, tones.
        let (mut want, mut nz, mut tone, mut toned) = ([0f32; 64], [0f32; 64], [false; 64], [false; 64]);
        for (b, v) in bands.windows(2).zip(energy) {
            let r = b[0] - kx..b[1] - kx;
            want[r.clone()].fill(*v);
            for k in r.clone() {
                tone[k] = tone_at[k] && (g.attack.is_none_or(|a| e >= a) || c.tones_on[k]);
            }
            let any = r.clone().any(|k| tone[k]);
            toned[r].fill(any);
        }
        for (b, v) in t.noise.windows(2).zip(q) {
            nz[b[0] - kx..b[1] - kx].fill(*v);
        }
        // What the copies hold.
        let mut have = [0f32; 64];
        for x in &copy[l0..l1] {
            for (h, x) in have[..m].iter_mut().zip(x) {
                *h += x[0] * x[0] + x[1] * x[1];
            }
        }
        have.iter_mut().for_each(|v| *v /= (l1 - l0) as f32);
        if !h.interpolate {
            for b in bands.windows(2) {
                let r = b[0] - kx..b[1] - kx;
                let mean = have[r.clone()].iter().sum::<f32>() / r.len() as f32;
                have[r].fill(mean);
            }
        }
        // The gains, limited, then raised together for what the limit took.
        let (mut gain, mut nq, mut st) = ([0f32; 64], [0f32; 64], [0f32; 64]);
        for k in 0..m {
            let share = want[k] / (1.0 + nz[k]);
            nq[k] = (share * nz[k]).sqrt();
            st[k] = if tone[k] { share.sqrt() } else { 0.0 };
            let over = 1.0 + have[k];
            gain[k] = if toned[k] { (share * nz[k] / over).sqrt() } else if sharp { (want[k] / over).sqrt() } else { (share / over).sqrt() };
        }
        for b in t.limits.windows(2) {
            let r = b[0] - kx..(b[1] - kx).min(m);
            let (w, hv) = r.clone().fold((1e-12f32, 1e-12f32), |s, k| (s.0 + want[k], s.1 + have[k]));
            let most = ((w / hv).sqrt() * limit).min(1e5);
            let mut made = 1e-12f32;
            for k in r.clone() {
                if gain[k] > most {
                    nq[k] *= most / gain[k];
                    gain[k] = most;
                }
                made += have[k] * gain[k] * gain[k] + st[k] * st[k];
                if st[k] == 0.0 && !sharp {
                    made += nq[k] * nq[k];
                }
            }
            let up = (w / made).sqrt().min(1.584_893_2);
            for k in r {
                gain[k] *= up;
                nq[k] *= up;
                st[k] *= up;
            }
        }
        // Onto the copies, slot by slot.
        for l in l0..l1 {
            let (gl, ql);
            if smooth {
                if c.gains.is_empty() {
                    c.gains = vec![(gain, nq); 4];
                }
                c.gains.push((gain, nq));
                if c.gains.len() > 5 {
                    c.gains.remove(0);
                }
                if sharp {
                    (gl, ql) = (gain, nq);
                } else {
                    let (mut a, mut b) = ([0f32; 64], [0f32; 64]);
                    for (f, (g, q)) in SMOOTH.iter().zip(c.gains.iter().rev()) {
                        for k in 0..m {
                            a[k] += f * g[k];
                            b[k] += f * q[k];
                        }
                    }
                    (gl, ql) = (a, b);
                }
            } else {
                c.gains.clear();
                (gl, ql) = (gain, nq);
            }
            let phase = c.tone_at & 3;
            c.tone_at += 1;
            let o = &mut c.high[l];
            for k in 0..m {
                let x = copy[l][k];
                let mut v = [x[0] * gl[k], x[1] * gl[k]];
                c.noise_at = (c.noise_at + 1) & 511;
                if st[k] != 0.0 {
                    let odd = if (k + kx) & 1 == 1 { -1.0 } else { 1.0 };
                    match phase {
                        0 => v[0] += st[k],
                        1 => v[1] += st[k] * odd,
                        2 => v[0] -= st[k],
                        _ => v[1] -= st[k] * odd,
                    }
                } else if !sharp {
                    let n = super::aac_sbr_tables::NOISE[c.noise_at];
                    v[0] += ql[k] * n[0];
                    v[1] += ql[k] * n[1];
                }
                o[kx + k] = v;
            }
        }
        if e + 1 == g.fine.len() {
            c.tones_on = tone;
        }
    }
    c.attack_last = g.attack == Some(g.fine.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bits(Vec<bool>);
    impl Bits {
        fn put(&mut self, v: u32, n: u32) -> &mut Self {
            self.0.extend((0..n).rev().map(|i| v >> i & 1 == 1));
            self
        }
        fn bytes(&self) -> Vec<u8> {
            self.0.chunks(8).map(|c| c.iter().enumerate().fold(0, |a, (i, b)| a | (*b as u8) << (7 - i))).collect()
        }
    }

    /// How strong a frequency is in a stretch of sound.
    fn at(x: &[f32], hz: f64, rate: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, v) in x.iter().enumerate() {
            let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * n as f64 / x.len() as f64).cos();
            let a = 2.0 * std::f64::consts::PI * hz * n as f64 / rate;
            re += *v as f64 * w * a.cos();
            im += *v as f64 * w * a.sin();
        }
        4.0 * re.hypot(im) / x.len() as f64
    }

    /// A tone of the core comes out at the same pitch and strength at twice
    /// the rate; without a header nothing is above it, with one the high
    /// range has the strength sent.
    #[test]
    fn the_high_range_is_rebuilt_as_told() {
        let (rate, hz) = (48000u32, 9000.0);
        let core: Vec<f32> = (0..1024 * 12).map(|n| (8000.0 * (2.0 * std::f64::consts::PI * hz * n as f64 / 24000.0).sin()) as f32).collect();
        let run = |payload: Option<&dyn Fn(usize) -> Vec<u8>>, half: bool| {
            let mut s = Sbr::new(rate, 1, None, half);
            let (mut all, mut out) = (Vec::new(), [Vec::new(), Vec::new()]);
            for (i, c) in core.chunks(1024).enumerate() {
                if let Some(p) = payload {
                    s.read(&p(i)).unwrap();
                }
                assert_eq!(s.process(&[c], &mut out), 1);
                all.extend_from_slice(&out[0]);
            }
            all
        };
        let plain = run(None, false);
        assert_eq!(plain.len(), core.len() * 2);
        let tail = &plain[8 * 2048..];
        assert!((at(tail, hz, 48000.0) - 8000.0).abs() < 80.0, "{}", at(tail, hz, 48000.0));
        assert!(at(tail, 24000.0 - hz, 48000.0) < 1.0 && at(tail, 14000.0, 48000.0) < 1.0);
        assert_eq!(run(None, true).len(), core.len());

        // One envelope a frame, all its bands alike.
        let told = |level: u32| {
            move |_: usize| {
                let mut b = Bits(Vec::new());
                b.put(13, 4).put(1, 1); // the kind; a header comes
                b.put(1, 1).put(5, 4).put(9, 4).put(0, 3).put(0, 2).put(0, 2); // steps, start, stop, crossover
                b.put(0, 1).put(0, 2).put(0, 2).put(1, 1); // one envelope, fine bands
                b.put(0, 1).put(0, 1); // both told on their own
                let t = Tables::new(&Header { fine_steps: false, start_freq: 5, stop_freq: 9, xover: 0, freq_scale: 2, alter_scale: true, noise_bands: 2, limiter_bands: 2, limiter_gains: 2, interpolate: true, smoothing_off: true }, 48000).unwrap();
                b.put(0, 2 * (t.noise.len() as u32 - 1)); // peaks stay
                b.put(level, 7);
                let same = |b: &mut Bits, (lens, codes): t::Book| {
                    let mid = lens.len() / 2;
                    b.put(codes[mid], lens[mid] as u32);
                };
                for _ in 2..t.env[1].len() {
                    same(&mut b, t::ENV_LEVEL_1_5_F);
                }
                b.put(30, 5); // next to no noise
                for _ in 2..t.noise.len() {
                    same(&mut b, t::ENV_LEVEL_3_F);
                }
                b.put(0, 2); // no tones, nothing more
                b.bytes()
            }
        };
        let power = |x: &[f32]| x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64;
        let (quiet, loud) = (run(Some(&told(20)), false), run(Some(&told(28)), false));
        let (q, l) = (power(&quiet[8 * 2048..]), power(&loud[8 * 2048..]));
        assert!(l > q, "{l} {q}");
        // The low range stays.
        assert!((at(&loud[8 * 2048..], 3000.0, 48000.0) - at(tail, 3000.0, 48000.0)).abs() < 80.0);
    }

    /// Any data at all is refused or read, never more.
    #[test]
    fn random_data_never_panics() {
        let mut seed = 7u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 24) as u8
        };
        let core = [0.5f32; 1024];
        for round in 0..300 {
            let n = 1 + round % 2;
            let mut s = Sbr::new([32000, 44100, 48000, 96000][round % 4], n, None, false);
            let mut out = [Vec::new(), Vec::new()];
            for _ in 0..12 {
                let mut d: Vec<u8> = (0..120).map(|_| next()).collect();
                d[0] = 0xD0 | d[0] & 15;
                let _ = s.read(&d);
                s.process(&vec![&core[..]; n], &mut out);
            }
        }
    }
}
