// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid's own AAC encoder (AAC-LC, ISO/IEC 14496-3), written for exports.
//!
//! Each frame of 1024 samples per channel: a sine-windowed MDCT of 2048,
//! a simple hearing model (masking spread on the Bark scale, half-way noise
//! shaping, the threshold of hearing) giving the noise each band may have,
//! a scalefactor per band chosen as the coarsest that keeps under that
//! noise, and one quality setting per frame searched so the frame fits its
//! share of the bit rate (with a bit reservoir). Spectral data use the
//! cheapest mix of Huffman codebooks and section breaks. A sharp sound
//! (found one block ahead) switches to eight short windows, with the start /
//! stop windows around them; stereo as left / right or middle / side per band.
//!
//! Output: raw AAC frames (no ADTS header) for an MP4 track, with the
//! AudioSpecificConfig from `asc()`. The first frame holds the encoder's
//! 1024-sample delay ("priming"), which the MP4 edit list skips.

use super::aac_tables as t;
use super::mdct::Mdct;

/// Frame length (samples per channel).
pub const FRAME: usize = 1024;
/// Samples of delay before the input appears in the decoded output.
pub const PRIMING: usize = 1024;

struct Bits {
    v: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn new() -> Bits {
        Bits { v: Vec::new(), acc: 0, n: 0 }
    }
    fn put(&mut self, x: u32, bits: u32) {
        if bits == 0 {
            return;
        }
        self.acc = (self.acc << bits) | (x as u64 & ((1u64 << bits) - 1));
        self.n += bits;
        while self.n >= 8 {
            self.n -= 8;
            self.v.push((self.acc >> self.n) as u8);
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            let pad = 8 - self.n;
            self.put(0, pad);
        }
        self.v
    }
}

/// One channel's quantised frame. Bands are numbered window by window:
/// index `w * bands + b` (one window for long frames, eight for short).
#[derive(Clone, Default)]
struct Chan {
    q: Vec<i32>,
    sf: Vec<i32>,
    cb: Vec<u8>,
    max_sfb: usize,
}

/// The window sequence of a frame (its number in the bitstream).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seq {
    Long = 0,
    Start = 1,
    Short = 2,
    Stop = 3,
}

/// The band layout of one window size: band edges, bands in use, the
/// threshold of hearing per band and how masking spreads between bands.
struct Grid {
    swb: &'static [u16],
    bands: usize,
    ath: Vec<f32>,
    spread: Vec<Vec<f32>>,
}

impl Grid {
    /// `n`: coefficients per window (1024 or 128).
    fn new(swb: &'static [u16], n: usize, rate: u32, cutoff: f32) -> Grid {
        let bin_hz = rate as f32 / 2.0 / n as f32;
        let bands = (0..swb.len() - 1).take_while(|&b| (swb[b] as f32) * bin_hz < cutoff).count();
        // Threshold of hearing (dB, a standard approximation) at each band's middle,
        // as coefficient power: quiet 16-bit noise (1/12 per sample) is 4n / 12
        // per coefficient through this MDCT.
        let ath = (0..swb.len() - 1)
            .map(|b| {
                let f = ((swb[b] + swb[b + 1]) as f32 / 2.0 * bin_hz).max(20.0) / 1000.0;
                let db = 3.64 * f.powf(-0.8) - 6.5 * (-0.6 * (f - 3.3).powi(2)).exp() + 1e-3 * f.powi(4);
                4.0 * n as f32 / 12.0 * 10f32.powf((db.min(60.0) - 5.0) / 10.0)
            })
            .collect();
        // Masking spreads on the hearing (Bark) scale: steeply downwards (27 dB
        // per Bark), gently upwards (15 dB per Bark).
        let bark = |f: f32| 13.0 * (0.00076 * f).atan() + 3.5 * (f / 7500.0).powi(2).atan();
        let z: Vec<f32> = (0..swb.len() - 1).map(|b| bark((swb[b] + swb[b + 1]) as f32 / 2.0 * bin_hz)).collect();
        let spread = z
            .iter()
            .map(|&zm| {
                z.iter()
                    .map(|&zb| {
                        let dz = zb - zm;
                        10f32.powf(-(if dz >= 0.0 { 15.0 * dz } else { -27.0 * dz }) / 10.0)
                    })
                    .collect()
            })
            .collect();
        Grid { swb, bands, ath, spread }
    }
}

pub struct AacEncoder {
    rate: u32,
    channels: usize,
    bitrate: u32,
    long: Grid,
    short: Grid,
    win_long: Vec<f32>,
    win_short: Vec<f32>,
    mdct_long: Mdct,
    mdct_short: Mdct,
    /// The previous block per channel (the first half of the next MDCT), 16-bit scale.
    prev: Vec<Vec<f32>>,
    /// The block waiting to be coded (one block of look-ahead, so the frame
    /// before a sharp sound can use the "start" window), interleaved.
    held: Option<Vec<f32>>,
    /// Whether the held block's frame is short (decided when it was the look-ahead).
    held_short: bool,
    /// A sharp sound late in the held block: the frame after it goes short.
    held_late: bool,
    /// The last coded frame's sequence.
    last_seq: Seq,
    /// Sharp-sound detector: the last sample per channel and recent energies.
    hp_last: Vec<f32>,
    hp_hist: [f32; 8],
    /// Gathered input not yet a full block (interleaved).
    pending: Vec<f32>,
    reservoir: i64,
    /// The last frame's quality setting, where the next search starts.
    last_q: f32,
    /// Short windows allowed (off only to compare in tests).
    allow_short: bool,
}

impl AacEncoder {
    /// 48 kHz (or another standard rate), 1 or 2 channels, bits per second for all channels.
    pub fn new(rate: u32, channels: usize, bitrate: u32) -> Result<AacEncoder, String> {
        if !(1..=2).contains(&channels) {
            return Err("AAC encoding: one or two channels".into());
        }
        let ti = super::aac::t_index(rate);
        if super::AAC_RATES[ti] != rate {
            return Err(format!("AAC encoding: {rate} Hz is not a standard rate"));
        }
        // Bandwidth from the bit rate per channel: 16 kHz at 64 kbit/s, 20 kHz at 96.
        let per = bitrate as f32 / channels as f32;
        let cutoff = (8000.0 + per / 1000.0 * 125.0).clamp(6000.0, 20000.0).min(rate as f32 / 2.0);
        let sine = |n: usize| -> Vec<f32> { (0..n).map(|i| (std::f64::consts::PI / n as f64 * (i as f64 + 0.5)).sin() as f32).collect() };
        Ok(AacEncoder {
            rate,
            channels,
            bitrate,
            long: Grid::new(t::SWB_1024[ti], FRAME, rate, cutoff),
            short: Grid::new(t::SWB_128[ti], FRAME / 8, rate, cutoff),
            win_long: sine(2 * FRAME),
            win_short: sine(FRAME / 4),
            mdct_long: Mdct::new(2 * FRAME),
            mdct_short: Mdct::new(FRAME / 4),
            prev: vec![vec![0.0; FRAME]; channels],
            held: None,
            held_short: false,
            held_late: false,
            last_seq: Seq::Long,
            hp_last: vec![0.0; channels],
            hp_hist: [0.0; 8],
            pending: Vec::new(),
            reservoir: 0,
            last_q: 20.0,
            allow_short: true,
        })
    }

    /// The AudioSpecificConfig for the MP4 track (AAC-LC).
    pub fn asc(&self) -> Vec<u8> {
        let ti = super::aac::t_index(self.rate) as u16;
        let v = (2u16 << 11) | (ti << 7) | ((self.channels as u16) << 3);
        v.to_be_bytes().to_vec()
    }

    /// Interleaved samples in -1..1; returns the frames completed (each 1024 samples).
    pub fn encode(&mut self, pcm: &[f32]) -> Vec<Vec<u8>> {
        self.pending.extend_from_slice(pcm);
        let step = FRAME * self.channels;
        let mut out = Vec::new();
        let mut at = 0;
        while self.pending.len() - at >= step {
            let block: Vec<f32> = self.pending[at..at + step].to_vec();
            out.extend(self.push(block));
            at += step;
        }
        self.pending.drain(..at);
        out
    }

    /// The rest: the partial block padded with silence, one more block so the
    /// decoder's overlap gives out the last samples, and the held block.
    pub fn finish(&mut self) -> Vec<Vec<u8>> {
        let step = FRAME * self.channels;
        let mut out = Vec::new();
        if !self.pending.is_empty() {
            let mut block = std::mem::take(&mut self.pending);
            block.resize(step, 0.0);
            out.extend(self.push(block));
        }
        out.extend(self.push(vec![0.0; step]));
        if let Some(h) = self.held.take() {
            let seq = self.sequence(false);
            out.push(self.frame(&h, seq));
        }
        out
    }

    /// Where a sharp sound starts in a block (one of 8 pieces of 128), if any:
    /// a piece whose high-frequency energy jumps well above the recent ones.
    fn attack(&mut self, block: &[f32]) -> Option<usize> {
        let nch = self.channels;
        let mut found = None;
        for j in 0..8 {
            let mut e = 0f32;
            for i in j * 128..(j + 1) * 128 {
                for c in 0..nch {
                    let x = block[i * nch + c];
                    let d = x - self.hp_last[c];
                    self.hp_last[c] = x;
                    e += d * d;
                }
            }
            let recent = self.hp_hist.iter().sum::<f32>() / 8.0;
            if found.is_none() && e > 10.0 * recent && e > 1e-3 {
                found = Some(j);
            }
            self.hp_hist.rotate_left(1);
            self.hp_hist[7] = e;
        }
        found
    }

    /// A new block arrives: the held one is coded, now that the look-ahead
    /// says whether the next frame is short.
    fn push(&mut self, block: Vec<f32>) -> Option<Vec<u8>> {
        let a = if self.allow_short { self.attack(&block) } else { None };
        // A sharp sound early in a block falls in that block's own frame's
        // short windows; a late one in the next frame's.
        let early = a.is_some_and(|j| j < 4);
        let late = a.is_some_and(|j| j >= 4);
        let Some(h) = self.held.replace(block) else {
            self.held_short = early;
            self.held_late = late;
            return None;
        };
        let next_short = early || self.held_late;
        let seq = self.sequence(next_short);
        let out = self.frame(&h, seq);
        self.held_short = next_short;
        self.held_late = late;
        Some(out)
    }

    /// The held frame's window sequence, given whether the next frame is short.
    /// Long frames around short ones take the start / stop windows; a single
    /// long frame between two short ones becomes short too (no window joins both).
    fn sequence(&mut self, next_short: bool) -> Seq {
        let prev_short = self.last_seq == Seq::Short || self.last_seq == Seq::Start;
        let short = self.held_short || (prev_short && next_short) || self.last_seq == Seq::Start;
        let seq = if short {
            Seq::Short
        } else if next_short {
            Seq::Start
        } else if self.last_seq == Seq::Short {
            Seq::Stop
        } else {
            Seq::Long
        };
        self.last_seq = seq;
        seq
    }

    fn grid(&self, seq: Seq) -> &Grid {
        if seq == Seq::Short { &self.short } else { &self.long }
    }

    /// Coefficient range of band b in window w.
    fn range(&self, seq: Seq, w: usize, b: usize) -> (usize, usize) {
        let g = self.grid(seq);
        let off = if seq == Seq::Short { w * FRAME / 8 } else { 0 };
        (off + g.swb[b] as usize, off + g.swb[b + 1] as usize)
    }

    fn frame(&mut self, block: &[f32], seq: Seq) -> Vec<u8> {
        let nch = self.channels;
        let short = seq == Seq::Short;
        let nw = if short { 8 } else { 1 };
        // The 2048 samples of this frame per channel (16-bit sample scale, as
        // the standard's decoder outputs), windowed for the sequence, MDCT.
        let mut spec = vec![vec![0f32; FRAME]; nch];
        let mut z = vec![0f32; 2 * FRAME];
        let (wl, ws) = (&self.win_long, &self.win_short);
        for c in 0..nch {
            for i in 0..FRAME {
                z[i] = self.prev[c][i];
                let s = block[i * nch + c] * 32768.0;
                z[FRAME + i] = s;
                self.prev[c][i] = s;
            }
            if short {
                // Eight short windows of 256, 128 apart, from sample 448.
                let mut seg = vec![0f32; 256];
                for w in 0..8 {
                    for (i, v) in seg.iter_mut().enumerate() {
                        *v = z[448 + 128 * w + i] * ws[i];
                    }
                    self.mdct_short.run(&seg, &mut spec[c][w * 128..(w + 1) * 128]);
                }
            } else {
                for (i, v) in z.iter_mut().enumerate() {
                    let g = match (seq, i) {
                        (Seq::Start, 1024..1472) | (Seq::Stop, 576..1024) => 1.0,
                        (Seq::Start, 1472..1600) => ws[i - 1472 + 128],
                        (Seq::Start, 1600..) | (Seq::Stop, ..448) => 0.0,
                        (Seq::Stop, 448..576) => ws[i - 448],
                        _ => wl[i],
                    };
                    *v *= g;
                }
                self.mdct_long.run(&z, &mut spec[c]);
            }
        }
        let g = self.grid(seq);
        let nb = g.bands;
        let n = nw * nb;
        let width = |b: usize| (g.swb[b + 1] - g.swb[b]) as f32;
        let energy: Vec<Vec<f32>> = spec
            .iter()
            .map(|x| (0..n).map(|i| {
                let (lo, hi) = self.range(seq, i / nb, i % nb);
                x[lo..hi].iter().map(|v| v * v).sum::<f32>()
            }).collect())
            .collect();
        // What each band can hide: the strongest masker's spread energy there
        // (within its window). The noise curve follows the masking only half as
        // steeply (in dB) as it falls: the geometric mean of the masking and an
        // even noise level (the window's mean energy per coefficient). Fully
        // masking-shaped noise left loud bands too noisy; even noise puts hiss
        // in quiet treble.
        let per = (FRAME / nw) as f32;
        let masked: Vec<Vec<f32>> = energy
            .iter()
            .map(|e| {
                let mut m = vec![0f32; n];
                for w in 0..nw {
                    let ew = &e[w * nb..(w + 1) * nb];
                    let mean = ew.iter().sum::<f32>() / per;
                    for b in 0..nb {
                        let mk = (0..nb).map(|j| ew[j] * g.spread[j][b]).fold(0.0, f32::max);
                        m[w * nb + b] = (mk * mean * width(b)).sqrt();
                    }
                }
                m
            })
            .collect();
        let floor: Vec<f32> = (0..n).map(|i| g.ath[i % nb] * width(i % nb)).collect();
        // Stereo: per band, left / right or middle / side, whichever needs
        // fewer bits by a rough estimate (log of signal over allowed noise).
        let mut ms = vec![false; n];
        let mut coded = spec.clone();
        let mut cenergy = energy.clone();
        if nch == 2 {
            let k = 10f32.powf(-self.last_q / 10.0);
            let cost = |e: f32, a: f32| if e > a { (e / a).log2() } else { 0.0 };
            for i in 0..n {
                let (lo, hi) = self.range(seq, i / nb, i % nb);
                let (al, ar) = ((masked[0][i] * k).max(floor[i]), (masked[1][i] * k).max(floor[i]));
                let (mut em, mut es) = (0f32, 0f32);
                for j in lo..hi {
                    let (m, d) = ((spec[0][j] + spec[1][j]) / 2.0, (spec[0][j] - spec[1][j]) / 2.0);
                    em += m * m;
                    es += d * d;
                }
                let a = al.min(ar) / 2.0;
                if cost(em, a) + cost(es, a) < cost(energy[0][i], al) + cost(energy[1][i], ar) {
                    ms[i] = true;
                    for j in lo..hi {
                        let (l, r) = (spec[0][j], spec[1][j]);
                        coded[0][j] = (l + r) / 2.0;
                        coded[1][j] = (l - r) / 2.0;
                    }
                    cenergy[0][i] = em;
                    cenergy[1][i] = es;
                }
            }
        }
        // The noise each coded band may have at quality q (dB under its masker).
        let allowances = |q: f32| -> Vec<Vec<f32>> {
            let k = 10f32.powf(-q / 10.0);
            let mut a: Vec<Vec<f32>> = masked.iter().map(|m| (0..n).map(|i| (m[i] * k).max(floor[i])).collect()).collect();
            for i in (0..n).filter(|&i| ms[i]) {
                // Middle and side noise both land in left and right.
                let v = a[0][i].min(a[1][i]) / 2.0;
                a[0][i] = v;
                a[1][i] = v;
            }
            a
        };
        // Bits: the average share plus some of the reservoir (more for short
        // frames, which need it).
        let avg = (self.bitrate as u64 * FRAME as u64 / self.rate as u64) as i64;
        let max_res = 6144 * nch as i64 - avg;
        let res = self.reservoir.clamp(0, max_res);
        let allowed = avg + if short { res * 3 / 4 } else { res / 2 };
        // Search the quality so the frame fits.
        let (mut lo, mut hi) = (-20.0f32, 70.0f32);
        let mut best: Option<(Vec<u8>, f32)> = None;
        let mut q = self.last_q;
        let xp: Vec<Vec<f32>> = coded.iter().map(|x| x.iter().map(|v| v.abs().powf(0.75)).collect()).collect();
        let encode = |q: f32| {
            let a = allowances(q);
            let chans: Vec<Chan> = (0..nch).map(|c| self.quantise(seq, &coded[c], &xp[c], &cenergy[c], &a[c])).collect();
            self.write(seq, &chans, &ms)
        };
        for _ in 0..9 {
            let bytes = encode(q);
            if (bytes.len() * 8) as i64 <= allowed {
                if best.as_ref().is_none_or(|b| b.1 < q) {
                    best = Some((bytes, q));
                }
                lo = q;
            } else {
                hi = q;
            }
            if hi - lo < 0.5 {
                break;
            }
            q = (lo + hi) / 2.0;
        }
        // Even the lowest quality doesn't fit: send it anyway (rare: a burst the reservoir absorbs).
        let (bytes, q) = best.unwrap_or_else(|| (encode(lo), lo));
        self.last_q = q;
        self.reservoir = (self.reservoir + avg - (bytes.len() * 8) as i64).clamp(-max_res, max_res);
        bytes
    }

    /// Scalefactors and quantised values for one channel, each band's noise
    /// kept under `allowed`.
    fn quantise(&self, seq: Seq, x: &[f32], xp: &[f32], energy: &[f32], allowed: &[f32]) -> Chan {
        let nb = self.grid(seq).bands;
        let n = energy.len();
        let mut ch = Chan { q: vec![0; FRAME], sf: vec![0; n], cb: vec![0; n], max_sfb: 0 };
        let mut prev_sf: Option<i32> = None;
        for i in 0..n {
            let (lo, hi) = self.range(seq, i / nb, i % nb);
            let allowed = allowed[i];
            if energy[i] <= allowed {
                continue; // inaudible: zero band
            }
            // The coarsest scalefactor whose noise stays under the allowance.
            let (mut a, mut z) = (0i32, 255i32);
            while a < z {
                let m = (a + z + 1) / 2;
                if noise(&x[lo..hi], &xp[lo..hi], m) <= allowed {
                    a = m;
                } else {
                    z = m - 1;
                }
            }
            let mut sf = a;
            // Neighbouring scalefactors (in coding order) may differ by at most 60.
            if let Some(p) = prev_sf {
                sf = sf.clamp(p - 60, p + 60);
            }
            // Keep values within what the codebooks can carry.
            while sf < 255 && xp[lo..hi].iter().any(|p| p * qt().step34[sf as usize] + 0.4054 > 8191.0) {
                sf += 1;
            }
            let qs: Vec<i32> = x[lo..hi].iter().zip(&xp[lo..hi]).map(|(v, p)| quant(*v, *p, sf)).collect();
            if qs.iter().all(|v| *v == 0) {
                continue;
            }
            ch.q[lo..hi].copy_from_slice(&qs);
            ch.sf[i] = sf;
            ch.cb[i] = best_book(&qs).0;
            ch.max_sfb = ch.max_sfb.max(i % nb + 1);
            prev_sf = Some(sf);
        }
        ch
    }

    /// Codebooks for each window's bands 0..max_sfb with the fewest bits in
    /// all, section breaks included: a band may take a larger book than it
    /// needs, or an all-zero band a real book, to stay in its neighbours'
    /// section. Such a zero band gets the previous scalefactor (1 bit).
    fn sections(&self, seq: Seq, c: &Chan, max_sfb: usize) -> (Vec<u8>, Vec<i32>) {
        const BOOKS: usize = 12;
        let brk = if seq == Seq::Short { 4 + 3 } else { 4 + 5 };
        let inf = usize::MAX / 4;
        let nb = self.grid(seq).bands;
        let nw = c.cb.len() / nb.max(1);
        let mut cbs = vec![0u8; c.cb.len()];
        for w in 0..nw {
            let cost: Vec<[usize; BOOKS]> = (0..max_sfb)
                .map(|b| {
                    let (lo, hi) = self.range(seq, w, b);
                    let zero = c.cb[w * nb + b] == 0;
                    let mut row = [inf; BOOKS];
                    row[0] = if zero { 0 } else { inf };
                    for (cb, r) in row.iter_mut().enumerate().skip(1) {
                        let bits = band_bits(cb as u8, &c.q[lo..hi]);
                        // A zero band in a real book also sends a scalefactor (1 bit).
                        *r = if bits == usize::MAX { inf } else { bits + zero as usize };
                    }
                    row
                })
                .collect();
            // best[b][cb]: fewest bits for bands 0..=b with band b in book cb.
            let mut best = vec![[inf; BOOKS]; max_sfb];
            let mut from = vec![[0u8; BOOKS]; max_sfb];
            for b in 0..max_sfb {
                let (pmin, parg) = if b == 0 { (0, 0) } else { best[b - 1].iter().enumerate().map(|(i, v)| (*v, i)).min().unwrap_or((inf, 0)) };
                for cb in 0..BOOKS {
                    if cost[b][cb] >= inf {
                        continue;
                    }
                    let stay = if b > 0 { best[b - 1][cb] } else { inf };
                    let (v, f) = if stay <= pmin + brk { (stay, cb) } else { (pmin + brk, parg) };
                    best[b][cb] = v + cost[b][cb];
                    from[b][cb] = f as u8;
                }
            }
            if max_sfb > 0 {
                let mut cb = best[max_sfb - 1].iter().enumerate().min_by_key(|x| *x.1).map_or(0, |x| x.0);
                for b in (0..max_sfb).rev() {
                    cbs[w * nb + b] = cb as u8;
                    cb = from[b][cb] as usize;
                }
            }
        }
        // Scalefactors: real bands keep theirs; zero bands in a book repeat the last.
        let mut sfs = c.sf.clone();
        let order = (0..nw).flat_map(|w| (0..max_sfb).map(move |b| w * nb + b));
        let mut last = order.clone().find(|&i| c.cb[i] != 0).map_or(100, |i| c.sf[i]);
        for i in order {
            if c.cb[i] != 0 {
                last = c.sf[i];
            } else if cbs[i] != 0 {
                sfs[i] = last;
            }
        }
        (cbs, sfs)
    }

    /// One raw_data_block: SCE (mono) or CPE (stereo, one shared window and
    /// the middle / side choice per band), then END.
    fn write(&self, seq: Seq, chans: &[Chan], ms: &[bool]) -> Vec<u8> {
        let mut w = Bits::new();
        let max_sfb = chans.iter().map(|c| c.max_sfb).max().unwrap_or(0);
        let nb = self.grid(seq).bands;
        if chans.len() == 1 {
            w.put(0, 3); // ID_SCE
            w.put(0, 4); // element_instance_tag
        } else {
            w.put(1, 3); // ID_CPE
            w.put(0, 4);
            w.put(1, 1); // common_window
            ics_info(&mut w, seq, max_sfb);
            let used: Vec<bool> = (0..ms.len() / nb.max(1)).flat_map(|win| (0..max_sfb).map(move |b| ms[win * nb + b])).collect();
            if used.iter().any(|m| *m) {
                w.put(1, 2); // ms_mask_present: per band (window by window)
                for m in used {
                    w.put(m as u32, 1);
                }
            } else {
                w.put(0, 2);
            }
        }
        for c in chans {
            self.ics(&mut w, seq, c, max_sfb, chans.len() == 1);
        }
        w.put(7, 3); // ID_END
        w.finish()
    }

    /// individual_channel_stream over the element's `max_sfb` bands; its own
    /// ics_info unless the channel pair shares one.
    fn ics(&self, w: &mut Bits, seq: Seq, c: &Chan, max_sfb: usize, own_info: bool) {
        let nb = self.grid(seq).bands;
        let nw = c.cb.len() / nb.max(1);
        let (cbs, sfs) = self.sections(seq, c, max_sfb);
        let order: Vec<usize> = (0..nw).flat_map(|win| (0..max_sfb).map(move |b| win * nb + b)).collect();
        let global = order.iter().find(|&&i| cbs[i] != 0).map_or(100, |&i| sfs[i]);
        w.put(global as u32, 8);
        if own_info {
            ics_info(w, seq, max_sfb);
        }
        // section_data per window: runs of the same codebook (lengths in
        // 5-bit pieces for long frames, 3-bit for short; all ones = more).
        let (len_bits, esc) = if seq == Seq::Short { (3, 7) } else { (5, 31) };
        for win in 0..nw {
            let mut b = 0;
            while b < max_sfb {
                let cb = cbs[win * nb + b];
                let mut e = b + 1;
                while e < max_sfb && cbs[win * nb + e] == cb {
                    e += 1;
                }
                w.put(cb as u32, 4);
                let mut len = e - b;
                while len >= esc {
                    w.put(esc as u32, len_bits);
                    len -= esc;
                }
                w.put(len as u32, len_bits);
                b = e;
            }
        }
        // scale_factor_data: differences from the previous, from global_gain.
        let mut last = global;
        for &i in &order {
            if cbs[i] != 0 {
                let d = (sfs[i] - last + 60) as usize;
                w.put(t::SF_CODES[d], t::SF_BITS[d] as u32);
                last = sfs[i];
            }
        }
        w.put(0, 1); // pulse_data_present
        w.put(0, 1); // tns_data_present
        w.put(0, 1); // gain_control_data_present
        // spectral_data: window by window, band by band.
        for &i in &order {
            if cbs[i] != 0 {
                let (lo, hi) = self.range(seq, i / nb, i % nb);
                put_band(w, cbs[i], &c.q[lo..hi]);
            }
        }
    }
}

/// ics_info: reserved, the window sequence, sine windows, max_sfb, then no
/// prediction (long) or every short window its own group (short).
fn ics_info(w: &mut Bits, seq: Seq, max_sfb: usize) {
    w.put(0, 1);
    w.put(seq as u32, 2);
    w.put(0, 1);
    if seq == Seq::Short {
        w.put(max_sfb as u32, 4);
        w.put(0, 7); // scale_factor_grouping: no windows grouped
    } else {
        w.put(max_sfb as u32, 6);
        w.put(0, 1);
    }
}

/// Tables for quantising without powers in the inner loops.
struct Q {
    /// q^(4/3) for q up to 8191.
    pow43: Vec<f32>,
    /// 2^(-3/16 (sf-100)): the step in the |x|^(3/4) domain.
    step34: [f32; 256],
    /// 2^(1/4 (sf-100)): the decoder's gain.
    gain: [f32; 256],
}

fn qt() -> &'static Q {
    static T: std::sync::OnceLock<Q> = std::sync::OnceLock::new();
    T.get_or_init(|| Q {
        pow43: (0..8192).map(|q| (q as f64).powf(4.0 / 3.0) as f32).collect(),
        step34: std::array::from_fn(|sf| 2f64.powf(-0.1875 * (sf as f64 - 100.0)) as f32),
        gain: std::array::from_fn(|sf| 2f64.powf(0.25 * (sf as f64 - 100.0)) as f32),
    })
}

/// x quantised with scalefactor sf, from xp = |x|^(3/4): nint(xp / 2^(3/16 (sf-100)))
/// with the standard's rounding offset.
#[inline]
fn quant(x: f32, xp: f32, sf: i32) -> i32 {
    let v = (xp * qt().step34[sf as usize] + 0.4054) as i32;
    if x < 0.0 { -v } else { v }
}

/// Quantisation noise power of a band at scalefactor sf (xp = |x|^(3/4)).
fn noise(x: &[f32], xp: &[f32], sf: i32) -> f32 {
    let t = qt();
    let (s, g) = (t.step34[sf as usize], t.gain[sf as usize]);
    x.iter()
        .zip(xp)
        .map(|(v, p)| {
            let q = ((p * s + 0.4054) as usize).min(8191);
            let d = v.abs() - t.pow43[q] * g;
            d * d
        })
        .sum()
}

/// The codebook (1-11) needing the fewest bits for these values, and the bits.
fn best_book(q: &[i32]) -> (u8, usize) {
    let m = q.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    let books: &[u8] = match m {
        0 => return (0, 0),
        1 => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
        2 => &[3, 4, 5, 6, 7, 8, 9, 10, 11],
        3..=4 => &[5, 6, 7, 8, 9, 10, 11],
        5..=7 => &[7, 8, 9, 10, 11],
        8..=12 => &[9, 10, 11],
        _ => &[11],
    };
    books.iter().map(|&cb| (cb, band_bits(cb, q))).min_by_key(|x| x.1).unwrap_or((11, usize::MAX))
}

/// (index, signed values?) of a tuple in codebook cb; `None` if it can't carry them.
fn index(cb: u8, v: &[i32]) -> Option<usize> {
    let a = |i: usize| v[i].unsigned_abs() as usize;
    Some(match cb {
        1 | 2 => {
            if (0..4).any(|i| a(i) > 1) {
                return None;
            }
            ((v[0] + 1) * 27 + (v[1] + 1) * 9 + (v[2] + 1) * 3 + (v[3] + 1)) as usize
        }
        3 | 4 => {
            if (0..4).any(|i| a(i) > 2) {
                return None;
            }
            a(0) * 27 + a(1) * 9 + a(2) * 3 + a(3)
        }
        5 | 6 => {
            if a(0) > 4 || a(1) > 4 {
                return None;
            }
            ((v[0] + 4) * 9 + (v[1] + 4)) as usize
        }
        7 | 8 => {
            if a(0) > 7 || a(1) > 7 {
                return None;
            }
            a(0) * 8 + a(1)
        }
        9 | 10 => {
            if a(0) > 12 || a(1) > 12 {
                return None;
            }
            a(0) * 13 + a(1)
        }
        _ => a(0).min(16) * 17 + a(1).min(16),
    })
}

fn unsigned(cb: u8) -> bool {
    matches!(cb, 3 | 4 | 7 | 8 | 9 | 10 | 11)
}

/// Bits of an escape value (book 11, |v| >= 16): prefix of N ones, a zero, N+4 bits.
fn esc_bits(v: u32) -> usize {
    let n = 31 - v.leading_zeros() as usize - 4; // v in [2^(n+4), 2^(n+5))
    n + 1 + n + 4
}

/// Bits a band takes in codebook cb (usize::MAX if it can't carry it).
fn band_bits(cb: u8, q: &[i32]) -> usize {
    let dim = if cb < 5 { 4 } else { 2 };
    let bits = t::SPECTRAL_BITS[cb as usize - 1];
    let mut n = 0;
    for tup in q.chunks(dim) {
        let Some(i) = index(cb, tup) else { return usize::MAX };
        n += bits[i] as usize;
        if unsigned(cb) {
            n += tup.iter().filter(|v| **v != 0).count();
        }
        if cb == 11 {
            n += tup.iter().filter(|v| v.unsigned_abs() >= 16).map(|v| esc_bits(v.unsigned_abs())).sum::<usize>();
        }
    }
    n
}

fn put_band(w: &mut Bits, cb: u8, q: &[i32]) {
    let dim = if cb < 5 { 4 } else { 2 };
    let (codes, bits) = (t::SPECTRAL_CODES[cb as usize - 1], t::SPECTRAL_BITS[cb as usize - 1]);
    for tup in q.chunks(dim) {
        let i = index(cb, tup).unwrap_or(0);
        w.put(codes[i] as u32, bits[i] as u32);
        if unsigned(cb) {
            for v in tup {
                if *v != 0 {
                    w.put((*v < 0) as u32, 1);
                }
            }
        }
        if cb == 11 {
            for v in tup {
                let a = v.unsigned_abs();
                if a >= 16 {
                    let n = 31 - a.leading_zeros() - 4;
                    w.put((1 << n) - 1, n); // n ones
                    w.put(0, 1);
                    w.put(a - (1 << (n + 4)), n + 4);
                }
            }
        }
    }
}

/// Encodes a file's first sound (48 kHz stereo) into an MP4 with Tiephoid's
/// own AAC encoder and MP4 writer. Returns (seconds, bytes of sound).
pub fn encode_file(input: &std::path::Path, output: &std::path::Path, bitrate: u32) -> Result<(f64, usize), String> {
    use std::sync::atomic::{AtomicBool, AtomicU32};
    let info = super::probe(input).ok();
    let stream = info.as_ref().and_then(|i| i.streams.iter().find(|s| s.kind == super::StreamKind::Audio)).map_or(0, |s| s.index);
    let pcm = super::audio::decode_stream(input, stream, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).map_err(|e| e.to_string())?;
    let mut enc = AacEncoder::new(48000, 2, bitrate)?;
    let spec = super::mp4_write::TrackSpec::Aac { rate: 48000, channels: 2, asc: enc.asc(), bitrate, name: String::new() };
    let mut mux = super::mp4_write::Mp4Mux::create(output, &[spec]).map_err(|e| e.to_string())?;
    let frames = pcm.frames();
    let mut buf = vec![0i16; 2 * FRAME * 16];
    let mut at = 0usize;
    let mut bytes = 0usize;
    let mut put = |mux: &mut super::mp4_write::Mp4Mux, f: Vec<Vec<u8>>| -> Result<(), String> {
        for fr in f {
            bytes += fr.len();
            mux.write(0, &fr, FRAME as u32, 0, true).map_err(|e| e.to_string())?;
        }
        Ok(())
    };
    while at < frames {
        let n = (frames - at).min(FRAME * 16);
        pcm.read(at as i64, &mut buf[..2 * n]);
        let f: Vec<f32> = buf[..2 * n].iter().map(|s| *s as f32 / 32768.0).collect();
        put(&mut mux, enc.encode(&f))?;
        at += n;
    }
    put(&mut mux, enc.finish())?;
    mux.skip_start(0, PRIMING as u32);
    mux.show_for(0, frames as u64);
    mux.finish().map_err(|e| e.to_string())?;
    Ok((frames as f64 / 48000.0, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encode, then decode with Tiephoid's own decoder: the signal comes back
    /// (after the priming delay) with a good signal-to-noise ratio.
    fn round_trip(pcm: &[f32], ch: usize, bitrate: u32) -> f64 {
        let mut e = AacEncoder::new(48000, ch, bitrate).unwrap();
        let mut frames = e.encode(pcm);
        frames.extend(e.finish());
        let asc = crate::media::AudioSpecificConfig::parse(&e.asc()).unwrap();
        let mut d = crate::media::aac::AacDecoder::new(&asc).unwrap();
        let mut out = Vec::new();
        for f in &frames {
            d.decode(f, &mut out).unwrap();
        }
        let bytes: usize = frames.iter().map(|f| f.len()).sum();
        let secs = pcm.len() as f64 / ch as f64 / 48000.0;
        let kbps = bytes as f64 * 8.0 / secs / 1000.0;
        assert!(kbps < bitrate as f64 / 1000.0 * 1.1, "{kbps:.0} kbit/s for a {} target", bitrate / 1000);
        let skip = PRIMING * ch;
        let (mut s, mut n) = (0f64, 0f64);
        for (i, x) in pcm.iter().enumerate() {
            let y = out[i + skip];
            s += (*x as f64).powi(2);
            n += (*x as f64 - y as f64).powi(2);
        }
        10.0 * (s / n.max(1e-20)).log10()
    }

    #[test]
    fn tones_come_back_clean() {
        // Two tones and a sweep, stereo, 1 s.
        let pcm: Vec<f32> = (0..48000)
            .flat_map(|i| {
                let t = i as f32 / 48000.0;
                let l = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * t).sin() + 0.2 * (2.0 * std::f32::consts::PI * 3000.0 * t).sin();
                let r = 0.5 * (2.0 * std::f32::consts::PI * (200.0 + 4000.0 * t) * t).sin();
                [l, r]
            })
            .collect();
        let snr = round_trip(&pcm, 2, 128_000);
        assert!(snr > 20.0, "signal-to-noise {snr:.1} dB");
        let mono: Vec<f32> = pcm.iter().step_by(2).copied().collect();
        let snr = round_trip(&mono, 1, 64_000);
        assert!(snr > 20.0, "mono signal-to-noise {snr:.1} dB");
    }

    /// Sharp clicks after silence: with short windows the audible noise in the
    /// quiet stretch before each click ("pre-echo") is far lower, and the
    /// short windows are really used.
    #[test]
    fn short_windows_stop_pre_echo() {
        // A click (a decaying burst) every 0.3 s, at varied places in the frames.
        let mut pcm = vec![0f32; 48000];
        let mut seed = 1u32;
        let starts: Vec<usize> = (0..3).map(|k| 7000 + k * 14400 + k * 333).collect();
        for &st in &starts {
            for i in 0..2000 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let r = (seed >> 16) as f32 / 32768.0 - 1.0;
                pcm[st + i] = 0.8 * r * (-(i as f32) / 300.0).exp();
            }
        }
        let run = |allow: bool| {
            let mut e = AacEncoder::new(48000, 1, 64_000).unwrap();
            e.allow_short = allow;
            let mut frames = e.encode(&pcm);
            frames.extend(e.finish());
            // window_sequence of a mono frame: bits 16-17 (after ID 3, tag 4, global_gain 8, reserved 1).
            let shorts = frames.iter().filter(|f| (f[2] >> 6) & 3 == 2).count();
            let asc = crate::media::AudioSpecificConfig::parse(&e.asc()).unwrap();
            let mut d = crate::media::aac::AacDecoder::new(&asc).unwrap();
            let mut out = Vec::new();
            for f in &frames {
                d.decode(f, &mut out).unwrap();
            }
            // Noise 5 to 20 ms before each click (closer than ~5 ms, the
            // click itself hides it: pre-masking).
            let pre: f64 = starts.iter().map(|&st| (st - 960..st - 240).map(|i| (out[i + PRIMING] as f64).powi(2)).sum::<f64>()).sum();
            (pre, shorts)
        };
        let (with, shorts) = run(true);
        let (without, none) = run(false);
        assert!(shorts >= 3 && none == 0, "short frames used: {shorts} (and {none} when off)");
        assert!(with * 100.0 < without, "pre-echo {with:.3e} with short windows, {without:.3e} without");
    }

    #[test]
    fn silence_is_tiny() {
        let mut e = AacEncoder::new(48000, 2, 128_000).unwrap();
        let frames = e.encode(&vec![0.0; 2 * 48000]);
        assert!(frames.iter().all(|f| f.len() < 16), "silent frames are a few bytes");
    }

    #[test]
    fn asc_says_lc_48k_stereo() {
        let e = AacEncoder::new(48000, 2, 128_000).unwrap();
        assert_eq!(e.asc(), vec![0x11, 0x90]);
    }
}
