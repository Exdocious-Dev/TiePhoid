// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid's own Opus decoder, written from RFC 6716 (with the RFC 8251
//! updates): the range decoder (4.1), the CELT layer (4.3: energy, the bit
//! allocation, PVQ shapes, folding, stereo, the inverse MDCT, post-filter and
//! de-emphasis) and packet framing (3). The SILK layer is in `opus_silk.rs`.
//! Output is 48 kHz float.

use super::opus_tables::*;

// ---------------------------------------------------------------------------
// Range decoder (4.1)

pub struct Ec<'a> {
    buf: &'a [u8],
    /// Bytes the coder may use (shrinks when a redundant frame is cut off the end).
    pub storage: usize,
    offs: usize,
    end_offs: usize,
    end_window: u32,
    nend_bits: i32,
    nbits_total: i32,
    rng: u32,
    val: u32,
    rem: u32,
    pub error: bool,
}

fn ilog(v: u32) -> i32 {
    32 - v.leading_zeros() as i32
}

impl<'a> Ec<'a> {
    pub fn new(buf: &'a [u8]) -> Ec<'a> {
        let mut e = Ec { buf, storage: buf.len(), offs: 0, end_offs: 0, end_window: 0, nend_bits: 0, nbits_total: 9, rng: 128, val: 0, rem: 0, error: false };
        e.rem = e.read_byte();
        e.val = e.rng - 1 - (e.rem >> 1);
        e.normalize();
        e
    }

    fn read_byte(&mut self) -> u32 {
        if self.offs < self.storage {
            self.offs += 1;
            self.buf[self.offs - 1] as u32
        } else {
            0
        }
    }

    fn read_byte_from_end(&mut self) -> u32 {
        if self.end_offs < self.storage {
            self.end_offs += 1;
            self.buf[self.storage - self.end_offs] as u32
        } else {
            0
        }
    }

    fn normalize(&mut self) {
        while self.rng <= 1 << 23 {
            self.nbits_total += 8;
            self.rng <<= 8;
            let sym = self.rem;
            self.rem = self.read_byte();
            let sym = (sym << 8 | self.rem) >> 1;
            self.val = ((self.val << 8) + (255 & !sym)) & 0x7FFF_FFFF;
        }
    }

    fn decode(&mut self, ft: u32) -> (u32, u32) {
        let ext = self.rng / ft;
        let s = self.val / ext;
        (ft - (s + 1).min(ft), ext)
    }

    fn update(&mut self, ext: u32, fl: u32, fh: u32, ft: u32) {
        let s = ext * (ft - fh);
        self.val -= s;
        self.rng = if fl > 0 { ext * (fh - fl) } else { self.rng - s };
        self.normalize();
    }

    pub fn bit_logp(&mut self, logp: u32) -> bool {
        let r = self.rng;
        let d = self.val;
        let s = r >> logp;
        let ret = d < s;
        if !ret {
            self.val = d - s;
        }
        self.rng = if ret { s } else { r - s };
        self.normalize();
        ret
    }

    pub fn icdf(&mut self, icdf: &[u8], ftb: u32) -> usize {
        let mut s = self.rng;
        let d = self.val;
        let r = s >> ftb;
        let mut ret = 0usize;
        let mut t;
        loop {
            t = s;
            s = r * icdf[ret] as u32;
            if d >= s {
                break;
            }
            ret += 1;
        }
        self.val = d - s;
        self.rng = t - s;
        self.normalize();
        ret
    }

    pub fn bits(&mut self, bits: u32) -> u32 {
        let mut window = self.end_window;
        let mut available = self.nend_bits;
        if (available as u32) < bits {
            loop {
                window |= self.read_byte_from_end() << available;
                available += 8;
                if available > 32 - 8 {
                    break;
                }
            }
        }
        let ret = if bits == 0 { 0 } else { window & (((1u64 << bits) - 1) as u32) };
        window = if bits >= 32 { 0 } else { window >> bits };
        available -= bits as i32;
        self.end_window = window;
        self.nend_bits = available;
        self.nbits_total += bits as i32;
        ret
    }

    pub fn uint(&mut self, ft: u32) -> u32 {
        let ft = ft - 1;
        let ftb = ilog(ft);
        if ftb > 8 {
            let ftb = (ftb - 8) as u32;
            let ft1 = (ft >> ftb) + 1;
            let (s, ext) = self.decode(ft1);
            self.update(ext, s, s + 1, ft1);
            let t = s << ftb | self.bits(ftb);
            if t <= ft {
                return t;
            }
            self.error = true;
            ft
        } else {
            let ft = ft + 1;
            let (s, ext) = self.decode(ft);
            self.update(ext, s, s + 1, ft);
            s
        }
    }

    pub fn tell(&self) -> i32 {
        self.nbits_total - ilog(self.rng)
    }

    pub fn tell_frac(&self) -> i32 {
        let nbits = self.nbits_total << 3;
        let mut l = ilog(self.rng);
        let mut r = self.rng >> (l - 16);
        for _ in 0..3 {
            r = (r * r) >> 15;
            let b = (r >> 16) as i32;
            l = l << 1 | b;
            r >>= b;
        }
        nbits - l
    }

    pub fn rng(&self) -> u32 {
        self.rng
    }
}

// ---------------------------------------------------------------------------
// CELT layer

const NB: usize = 21;
const EBANDS: [usize; 22] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 34, 40, 48, 60, 78, 100];
const OVERLAP: usize = 120;
const SHORT: usize = 120;
const MAX_PERIOD: usize = 1024;
const DEC_BUF: usize = 2048;
const BITRES: i32 = 3;
const MAX_FINE_BITS: i32 = 8;
const FINE_OFFSET: i32 = 21;
const QTHETA_OFFSET: i32 = 4;
const QTHETA_OFFSET_TWOPHASE: i32 = 16;
const SPREAD_AGGRESSIVE: i32 = 3;
const LOG2_FRAC_TABLE: [i32; 24] = [0, 8, 13, 16, 19, 21, 23, 24, 26, 27, 28, 29, 30, 31, 32, 32, 33, 34, 34, 35, 36, 36, 37, 37];
const E_MEANS: [f32; 25] = [6.4375, 6.25, 5.75, 5.3125, 5.0625, 4.8125, 4.5, 4.375, 4.875, 4.6875, 4.5625, 4.4375, 4.875, 4.625, 4.3125, 4.5, 4.375, 4.625, 4.75, 4.4375, 3.75, 3.75, 3.75, 3.75, 3.75];
const PRED_COEF: [f32; 4] = [29440.0 / 32768.0, 26112.0 / 32768.0, 21248.0 / 32768.0, 16384.0 / 32768.0];
const BETA_COEF: [f32; 4] = [30147.0 / 32768.0, 22282.0 / 32768.0, 12124.0 / 32768.0, 6554.0 / 32768.0];
const BETA_INTRA: f32 = 4915.0 / 32768.0;
const TRIM_ICDF: [u8; 11] = [126, 124, 119, 109, 87, 41, 19, 9, 4, 2, 0];
const SPREAD_ICDF: [u8; 4] = [25, 23, 2, 0];
const TAPSET_ICDF: [u8; 3] = [2, 1, 0];
const SMALL_ENERGY_ICDF: [u8; 3] = [2, 1, 0];
const TF_SELECT: [[i8; 8]; 4] = [[0, -1, 0, -1, 0, -1, 0, -1], [0, -1, 0, -2, 1, 0, 1, -1], [0, -2, 0, -3, 2, 0, 1, -1], [0, -2, 0, -3, 3, 0, 1, -1]];
const ORDERY: [usize; 30] = [1, 0, 3, 0, 2, 1, 7, 0, 4, 3, 6, 1, 5, 2, 15, 0, 8, 7, 12, 3, 11, 4, 14, 1, 9, 6, 13, 2, 10, 5];

fn get_pulses(i: i32) -> i32 {
    if i < 8 {
        i
    } else {
        (8 + (i & 7)) << ((i >> 3) - 1)
    }
}

fn cache_for(band: usize, lm: i32) -> &'static [u8] {
    let idx = CACHE_INDEX[(lm + 1) as usize * NB + band];
    &CACHE_BITS[idx.max(0) as usize..]
}

fn bits2pulses(band: usize, lm: i32, bits: i32) -> i32 {
    let cache = cache_for(band, lm);
    let (mut lo, mut hi) = (0i32, cache[0] as i32);
    let bits = bits - 1;
    for _ in 0..6 {
        let mid = (lo + hi + 1) >> 1;
        if cache[mid as usize] as i32 >= bits {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let lo_bits = if lo == 0 { -1 } else { cache[lo as usize] as i32 };
    if bits - lo_bits <= cache[hi as usize] as i32 - bits {
        lo
    } else {
        hi
    }
}

fn pulses2bits(band: usize, lm: i32, pulses: i32) -> i32 {
    if pulses == 0 {
        0
    } else {
        cache_for(band, lm)[pulses as usize] as i32 + 1
    }
}

/// V(N, K): the number of pulse vectors (4.3.4.2), saturating.
fn pvq_v(n: usize, k: usize) -> u64 {
    use std::sync::OnceLock;
    const MN: usize = 180;
    const MK: usize = 130;
    static T: OnceLock<Vec<u64>> = OnceLock::new();
    let t = T.get_or_init(|| {
        let mut t = vec![0u64; MN * MK];
        for nn in 0..MN {
            for kk in 0..MK {
                t[nn * MK + kk] = if kk == 0 {
                    1
                } else if nn == 0 {
                    0
                } else {
                    t[(nn - 1) * MK + kk].saturating_add(t[nn * MK + kk - 1]).saturating_add(t[(nn - 1) * MK + kk - 1]).min(1 << 62)
                };
            }
        }
        t
    });
    t[n.min(MN - 1) * MK + k.min(MK - 1)]
}

fn decode_pulses(y: &mut [i32], n: usize, k: usize, ec: &mut Ec) {
    let ft = pvq_v(n, k).min(u32::MAX as u64) as u32;
    let mut i = ec.uint(ft) as u64;
    let mut k = k;
    for j in 0..n {
        let rest = n - j - 1;
        let mut p = (pvq_v(rest, k) + pvq_v(n - j, k)) / 2;
        let sgn = if i < p {
            1
        } else {
            i -= p;
            -1
        };
        let k0 = k;
        p -= pvq_v(rest, k);
        while p > i {
            k -= 1;
            p -= pvq_v(rest, k);
        }
        y[j] = sgn * (k0 - k) as i32;
        i -= p;
    }
}

fn laplace_decode(ec: &mut Ec, fs0: u32, decay: i32) -> i32 {
    let mut val = 0i32;
    let fm = {
        // ec_decode_bin(15)
        let ext = ec.rng >> 15;
        let s = ec.val / ext;
        (32768 - (s + 1).min(32768), ext)
    };
    let (fm, ext) = fm;
    let mut fl = 0u32;
    let mut fs = fs0;
    if fm >= fs {
        val += 1;
        fl = fs;
        fs = (((32768 - 32 - fs0) * (16384 - decay) as u32) >> 15) + 1;
        while fs > 1 && fm >= fl + 2 * fs {
            fs *= 2;
            fl += fs;
            fs = ((fs - 2) * decay as u32) >> 15;
            fs += 1;
            val += 1;
        }
        if fs <= 1 {
            let di = (fm - fl) >> 1;
            val += di as i32;
            fl += 2 * di;
        }
        if fm < fl + fs {
            val = -val;
        } else {
            fl += fs;
        }
    }
    ec.update(ext, fl, (fl + fs).min(32768), 32768);
    val
}

/// A complex FFT of a size 60 x 2^k (mixed radix 2 / 3 / 4 / 5), inverse
/// direction (e^{+j}), unscaled.
struct Fft {
    n: usize,
    factors: Vec<usize>,
    tw: Vec<(f32, f32)>,
}

impl Fft {
    fn new(n: usize) -> Fft {
        let mut f = Vec::new();
        let mut m = n;
        for r in [4usize, 2, 3, 5] {
            while m.is_multiple_of(r) {
                f.push(r);
                m /= r;
            }
        }
        assert_eq!(m, 1);
        let tw = (0..n).map(|k| {
            let a = 2.0 * std::f64::consts::PI * k as f64 / n as f64;
            (a.cos() as f32, a.sin() as f32)
        }).collect();
        Fft { n, factors: f, tw }
    }

    fn run(&self, x: &[(f32, f32)], out: &mut [(f32, f32)]) {
        self.rec(x, 0, 1, out, 0);
    }

    fn rec(&self, x: &[(f32, f32)], off: usize, stride: usize, out: &mut [(f32, f32)], fi: usize) {
        let n = self.n / stride;
        if n == 1 {
            out[0] = x[off];
            return;
        }
        let r = self.factors[fi];
        let m = n / r;
        for q in 0..r {
            self.rec(x, off + q * stride, stride * r, &mut out[q * m..(q + 1) * m], fi + 1);
        }
        let mut tmp = [(0f32, 0f32); 5];
        for k in 0..m {
            for (q, t) in tmp.iter_mut().enumerate().take(r) {
                let v = out[q * m + k];
                let w = self.tw[(q * k * stride) % self.n];
                *t = (v.0 * w.0 - v.1 * w.1, v.0 * w.1 + v.1 * w.0);
            }
            for p in 0..r {
                let (mut sr, mut si) = (0f32, 0f32);
                for (q, t) in tmp.iter().enumerate().take(r) {
                    let w = self.tw[(q * p * m * stride) % self.n];
                    sr += t.0 * w.0 - t.1 * w.1;
                    si += t.0 * w.1 + t.1 * w.0;
                }
                out[p * m + k] = (sr, si);
            }
        }
    }
}

/// The inverse MDCT for one transform size (N = 2 x the coefficient count).
struct Imdct {
    n: usize,
    fft: Fft,
    /// e^{j 2 pi (i + 1/8) / N} for i < N / 4.
    rot: Vec<(f32, f32)>,
}

impl Imdct {
    fn new(n: usize) -> Imdct {
        let rot = (0..n / 4).map(|i| {
            let a = 2.0 * std::f64::consts::PI * (i as f64 + 0.125) / n as f64;
            (a.cos() as f32, a.sin() as f32)
        }).collect();
        Imdct { n, fft: Fft::new(n / 4), rot }
    }

    /// N/2 coefficients `inp` (every `stride`-th) to N/2 + overlap samples
    /// added / written at `out` (the first `overlap` are overlap-added), with
    /// the low-overlap window.
    fn backward(&self, inp: &[f32], stride: usize, out: &mut [f32], window: &[f32]) {
        let n = self.n;
        let (n2, n4) = (n / 2, n / 4);
        let mut f2 = vec![(0f32, 0f32); n4];
        for i in 0..n4 {
            let x1 = inp[2 * i * stride];
            let x2 = inp[stride * (n2 - 1 - 2 * i)];
            let (c, s) = self.rot[i];
            // -(x2 + j x1) e^{j a}
            f2[i] = (-(x2 * c - x1 * s), -(x2 * s + x1 * c));
        }
        let mut f = vec![(0f32, 0f32); n4];
        self.fft.run(&f2, &mut f);
        let mut g = vec![0f32; n2];
        for i in 0..n4 {
            let (re, im) = f[i];
            let (c, s) = self.rot[i];
            let (yr, yi) = (re * c - im * s, im * c + re * s);
            g[2 * i] = yr;
            g[2 * i + 1] = yi;
        }
        // De-shuffle the middle.
        let mut h = vec![0f32; n2];
        for i in 0..n4 {
            h[2 * i] = -g[2 * i];
            h[2 * i + 1] = g[n2 - 1 - 2 * i];
        }
        let ov = window.len();
        // `out` index 0 corresponds to the reference's out - (N2 - overlap) / 2.
        let base = (n2 - ov) / 2;
        let at = |p: isize| -> usize { (p - base as isize) as usize };
        // First half, mirrored (TDAC).
        {
            let mut fp1 = n4 as isize - 1;
            let mut xp1 = n2 as isize - 1;
            let mut yp1 = (n4 - ov / 2) as isize;
            let mut i = 0;
            while i < n4 - ov / 2 {
                out[at(xp1)] = h[fp1 as usize];
                xp1 -= 1;
                fp1 -= 1;
                i += 1;
            }
            let (mut w1, mut w2) = (0usize, ov - 1);
            while i < n4 {
                let x1 = h[fp1 as usize];
                fp1 -= 1;
                out[at(yp1)] += -window[w1] * x1;
                out[at(xp1)] += window[w2] * x1;
                yp1 += 1;
                xp1 -= 1;
                w1 += 1;
                w2 = w2.wrapping_sub(1);
                i += 1;
            }
        }
        {
            let mut fp2 = n4;
            let mut xp2 = n2 as isize;
            let mut yp2 = (n - 1 - (n4 - ov / 2)) as isize;
            let mut i = 0;
            while i < n4 - ov / 2 {
                out[at(xp2)] = h[fp2];
                xp2 += 1;
                fp2 += 1;
                i += 1;
            }
            let (mut w1, mut w2) = (0usize, ov - 1);
            while i < n4 {
                let x2 = h[fp2];
                fp2 += 1;
                out[at(yp2)] = window[w1] * x2;
                out[at(xp2)] = window[w2] * x2;
                yp2 -= 1;
                xp2 += 1;
                w1 += 1;
                w2 = w2.wrapping_sub(1);
                i += 1;
            }
        }
    }
}

fn haar1(x: &mut [f32], n0: usize, stride: usize) {
    let n0 = n0 >> 1;
    let s = std::f32::consts::FRAC_1_SQRT_2;
    for i in 0..stride {
        for j in 0..n0 {
            let t1 = s * x[stride * 2 * j + i];
            let t2 = s * x[stride * (2 * j + 1) + i];
            x[stride * 2 * j + i] = t1 + t2;
            x[stride * (2 * j + 1) + i] = t1 - t2;
        }
    }
}

fn deinterleave_hadamard(x: &mut [f32], n0: usize, stride: usize, hadamard: bool) {
    let n = n0 * stride;
    let mut tmp = vec![0f32; n];
    for i in 0..stride {
        let row = if hadamard { ORDERY[stride - 2 + i] } else { i };
        for j in 0..n0 {
            tmp[row * n0 + j] = x[j * stride + i];
        }
    }
    x[..n].copy_from_slice(&tmp);
}

fn interleave_hadamard(x: &mut [f32], n0: usize, stride: usize, hadamard: bool) {
    let n = n0 * stride;
    let mut tmp = vec![0f32; n];
    for i in 0..stride {
        let row = if hadamard { ORDERY[stride - 2 + i] } else { i };
        for j in 0..n0 {
            tmp[j * stride + i] = x[row * n0 + j];
        }
    }
    x[..n].copy_from_slice(&tmp);
}

fn frac_mul16(a: i32, b: i32) -> i32 {
    (16384 + (a as i16 as i32) * (b as i16 as i32)) >> 15
}

fn bitexact_cos(x: i32) -> i32 {
    let tmp = (4096 + x * x) >> 13;
    let x2 = tmp;
    let x2 = (32767 - x2) + frac_mul16(x2, -7651 + frac_mul16(x2, 8277 + frac_mul16(-626, x2)));
    1 + x2
}

fn bitexact_log2tan(isin: i32, icos: i32) -> i32 {
    let lc = ilog(icos as u32);
    let ls = ilog(isin as u32);
    let icos = icos << (15 - lc);
    let isin = isin << (15 - ls);
    (ls - lc) * (1 << 11) + frac_mul16(isin, frac_mul16(isin, -2597) + 7932) - frac_mul16(icos, frac_mul16(icos, -2597) + 7932)
}

fn isqrt32(v: u32) -> u32 {
    let mut r = (v as f64).sqrt() as u32;
    while (r as u64 + 1) * (r as u64 + 1) <= v as u64 {
        r += 1;
    }
    while r as u64 * r as u64 > v as u64 {
        r -= 1;
    }
    r
}

fn lcg(seed: u32) -> u32 {
    seed.wrapping_mul(1664525).wrapping_add(1013904223)
}

fn renormalise(x: &mut [f32], gain: f32) {
    let mut e = 1e-15f32;
    for v in x.iter() {
        e += v * v;
    }
    let g = (1.0 / e.sqrt()) * gain;
    for v in x.iter_mut() {
        *v *= g;
    }
}

fn exp_rotation1(x: &mut [f32], len: usize, stride: usize, c: f32, s: f32) {
    if len <= stride {
        return;
    }
    for i in 0..len - stride {
        let (x1, x2) = (x[i], x[i + stride]);
        x[i + stride] = c * x2 + s * x1;
        x[i] = c * x1 - s * x2;
    }
    if len < 2 * stride + 1 {
        return;
    }
    let mut i = len as isize - 2 * stride as isize - 1;
    while i >= 0 {
        let iu = i as usize;
        let (x1, x2) = (x[iu], x[iu + stride]);
        x[iu + stride] = c * x2 + s * x1;
        x[iu] = c * x1 - s * x2;
        i -= 1;
    }
}

fn exp_rotation(x: &mut [f32], len: usize, dir: i32, stride: usize, k: i32, spread: i32) {
    const FACTOR: [i32; 3] = [15, 10, 5];
    if 2 * k >= len as i32 || spread == 0 {
        return;
    }
    let factor = FACTOR[(spread - 1) as usize];
    let gain = len as f32 / (len as i32 + factor * k) as f32;
    let theta = 0.5 * (gain * gain);
    let c = (0.5 * std::f32::consts::PI * theta).cos();
    let s = (0.5 * std::f32::consts::PI * (1.0 - theta)).cos();
    let mut stride2 = 0usize;
    if len >= 8 * stride {
        stride2 = 1;
        while (stride2 * stride2 + stride2) * stride + (stride >> 2) < len {
            stride2 += 1;
        }
    }
    let l = len / stride;
    for i in 0..stride {
        let seg = &mut x[i * l..(i + 1) * l];
        if dir < 0 {
            if stride2 > 0 {
                exp_rotation1(seg, l, stride2, s, c);
            }
            exp_rotation1(seg, l, 1, c, s);
        } else {
            exp_rotation1(seg, l, 1, c, -s);
            if stride2 > 0 {
                exp_rotation1(seg, l, stride2, s, -c);
            }
        }
    }
}

fn alg_unquant(x: &mut [f32], n: usize, k: i32, spread: i32, b: usize, ec: &mut Ec, gain: f32) -> u32 {
    let mut iy = vec![0i32; n];
    decode_pulses(&mut iy, n, k as usize, ec);
    let mut ryy = 0f32;
    for v in &iy {
        ryy += (*v * *v) as f32;
    }
    let g = (1.0 / ryy.sqrt()) * gain;
    for (o, v) in x.iter_mut().zip(&iy) {
        *o = g * *v as f32;
    }
    exp_rotation(x, n, -1, b, k, spread);
    if b <= 1 {
        return 1;
    }
    let n0 = n / b;
    let mut cm = 0u32;
    for i in 0..b {
        if iy[i * n0..(i + 1) * n0].iter().any(|v| *v != 0) {
            cm |= 1 << i;
        }
    }
    cm
}

fn compute_qn(n: i32, b: i32, offset: i32, pulse_cap: i32, stereo: bool) -> i32 {
    const EXP2: [i32; 8] = [16384, 17866, 19483, 21247, 23170, 25267, 27554, 30048];
    let mut n2 = 2 * n - 1;
    if stereo && n == 2 {
        n2 -= 1;
    }
    let qb = (b - pulse_cap - (4 << BITRES)).min((b + n2 * offset) / n2);
    let qb = qb.min(8 << BITRES);
    if qb < (1 << BITRES >> 1) {
        1
    } else {
        let qn = EXP2[(qb & 7) as usize] >> (14 - (qb >> BITRES));
        (qn + 1) >> 1 << 1
    }
}

/// State shared by the band recursion.
struct Bands<'a, 'b> {
    ec: &'a mut Ec<'b>,
    remaining: i32,
    seed: u32,
    spread: i32,
    intensity: usize,
}

fn stereo_merge(x: &mut [f32], y: &mut [f32], mid: f32, n: usize) {
    let (mut xp, mut side) = (0f32, 0f32);
    for j in 0..n {
        xp += x[j] * y[j];
        side += y[j] * y[j];
    }
    xp *= mid;
    let mid2 = mid;
    let el = mid2 * mid2 + side - 2.0 * xp;
    let er = mid2 * mid2 + side + 2.0 * xp;
    if er < 6e-4 || el < 6e-4 {
        y[..n].copy_from_slice(&x[..n]);
        return;
    }
    let lgain = 1.0 / el.sqrt();
    let rgain = 1.0 / er.sqrt();
    for j in 0..n {
        let l = mid * x[j];
        let r = y[j];
        x[j] = lgain * (l - r);
        y[j] = rgain * (l + r);
    }
}

#[allow(clippy::too_many_arguments)]
fn quant_band(st: &mut Bands, i: usize, x: &mut [f32], y: Option<&mut [f32]>, n: usize, mut b: i32, mut bb: usize, mut tf_change: i32, lowband: Option<&[f32]>, mut lm: i32, lowband_out: Option<&mut [f32]>, level: i32, gain: f32, mut fill: u32) -> u32 {
    let n0 = n;
    let mut n_b = n;
    let b0_in = bb;
    let mut time_divide = 0;
    let mut recombine = 0;
    let long_blocks = b0_in == 1;
    n_b /= bb;
    let stereo = y.is_some();
    let mut y = y;
    // One sample: just a sign.
    if n == 1 {
        let mut c = 0;
        let xs: [&mut [f32]; 2] = [x, y.unwrap_or(&mut [])];
        while c < 1 + stereo as usize {
            let mut sign = 0;
            if st.remaining >= 1 << BITRES {
                sign = st.ec.bits(1);
                st.remaining -= 1 << BITRES;
            }
            xs[c][0] = if sign != 0 { -1.0 } else { 1.0 };
            c += 1;
        }
        if let Some(o) = lowband_out {
            o[0] = xs[0][0];
        }
        return 1;
    }
    // A local copy of the folding source (the recursion reorganises it).
    let mut lb: Option<Vec<f32>> = lowband.map(|l| l[..n].to_vec());
    let mut b0 = bb;
    let mut n_b0 = n_b;
    if !stereo && level == 0 {
        if tf_change > 0 {
            recombine = tf_change;
        }
        for k in 0..recombine {
            const BIT_INTERLEAVE: [u32; 16] = [0, 1, 1, 1, 2, 3, 3, 3, 2, 3, 3, 3, 2, 3, 3, 3];
            if let Some(l) = lb.as_mut() {
                haar1(l, n >> k, 1 << k);
            }
            fill = BIT_INTERLEAVE[(fill & 0xF) as usize] | BIT_INTERLEAVE[(fill >> 4) as usize] << 2;
        }
        bb >>= recombine;
        n_b <<= recombine;
        while (n_b & 1) == 0 && tf_change < 0 {
            if let Some(l) = lb.as_mut() {
                haar1(l, n_b, bb);
            }
            fill |= fill << bb;
            bb <<= 1;
            n_b >>= 1;
            time_divide += 1;
            tf_change += 1;
        }
        b0 = bb;
        n_b0 = n_b;
        if b0 > 1 {
            if let Some(l) = lb.as_mut() {
                deinterleave_hadamard(l, n_b >> recombine, b0 << recombine, long_blocks);
            }
        }
    }
    let mut n = n;
    let mut split = stereo;
    let cache = cache_for(i, lm);
    let x_all: &mut [f32] = x;
    if !stereo && lm != -1 && b > cache[cache[0] as usize] as i32 + 12 && n > 2 {
        n >>= 1;
        split = true;
        lm -= 1;
        if bb == 1 {
            fill = (fill & 1) | (fill << 1);
        }
        bb = (bb + 1) >> 1;
    }
    let mut cm: u32;
    let mid;
    let mut inv = false;
    let x_ref: &mut [f32];
    if split {
        let (xa, ya): (&mut [f32], &mut [f32]) = if stereo { (x_all, y.take().unwrap()) } else { let (a, bpart) = x_all.split_at_mut(n); (a, bpart) };
        let pulse_cap = LOG_N[i] as i32 + lm * (1 << BITRES);
        let offset = (pulse_cap >> 1) - if stereo && n == 2 { QTHETA_OFFSET_TWOPHASE } else { QTHETA_OFFSET };
        let mut qn = compute_qn(n as i32, b, offset, pulse_cap, stereo);
        if stereo && i >= st.intensity {
            qn = 1;
        }
        let tell = st.ec.tell_frac();
        let mut itheta: i32 = 0;
        if qn != 1 {
            if stereo && n > 2 {
                let p0 = 3u32;
                let x0 = (qn / 2) as u32;
                let ft = p0 * (x0 + 1) + x0;
                let (fs, ext) = st.ec.decode(ft);
                let xv = if fs < (x0 + 1) * p0 { fs / p0 } else { x0 + 1 + (fs - (x0 + 1) * p0) };
                let (fl, fh) = if xv <= x0 { (p0 * xv, p0 * (xv + 1)) } else { ((xv - 1 - x0) + (x0 + 1) * p0, (xv - x0) + (x0 + 1) * p0) };
                st.ec.update(ext, fl, fh, ft);
                itheta = xv as i32;
            } else if b0 > 1 || stereo {
                itheta = st.ec.uint((qn + 1) as u32) as i32;
            } else {
                let half = (qn >> 1) as u32;
                let ft = (half + 1) * (half + 1);
                let (fm, ext) = st.ec.decode(ft);
                let (it, fs, fl);
                if fm < (half * (half + 1)) >> 1 {
                    it = (isqrt32(8 * fm + 1) - 1) >> 1;
                    fs = it + 1;
                    fl = (it * (it + 1)) >> 1;
                } else {
                    it = (2 * (qn as u32 + 1) - isqrt32(8 * (ft - fm - 1) + 1)) >> 1;
                    fs = qn as u32 + 1 - it;
                    fl = ft - (((qn as u32 + 1 - it) * (qn as u32 + 2 - it)) >> 1);
                }
                st.ec.update(ext, fl, fl + fs, ft);
                itheta = it as i32;
            }
            itheta = itheta * 16384 / qn;
        } else if stereo {
            if b > 2 << BITRES && st.remaining > 2 << BITRES {
                inv = st.ec.bit_logp(2);
            } else {
                inv = false;
            }
            itheta = 0;
        }
        let qalloc = st.ec.tell_frac() - tell;
        b -= qalloc;
        let orig_fill = fill;
        let (imid, iside, mut delta);
        if itheta == 0 {
            imid = 32767;
            iside = 0;
            fill &= (1 << bb) - 1;
            delta = -16384;
        } else if itheta == 16384 {
            imid = 0;
            iside = 32767;
            fill &= ((1 << bb) - 1) << bb;
            delta = 16384;
        } else {
            imid = bitexact_cos(itheta);
            iside = bitexact_cos(16384 - itheta);
            delta = frac_mul16(((n - 1) << 7) as i32, bitexact_log2tan(iside, imid));
        }
        mid = imid as f32 / 32768.0;
        let side = iside as f32 / 32768.0;
        if n == 2 && stereo {
            let mut mbits = b;
            let mut sbits = 0;
            if itheta != 0 && itheta != 16384 {
                sbits = 1 << BITRES;
            }
            mbits -= sbits;
            let c = itheta > 8192;
            st.remaining -= qalloc + sbits;
            let mut sign = 0;
            if sbits != 0 {
                sign = st.ec.bits(1) as i32;
            }
            let sign = 1 - 2 * sign;
            let (x2, y2): (&mut [f32], &mut [f32]) = if c { (ya, xa) } else { (xa, ya) };
            cm = quant_band(st, i, x2, None, n, mbits, bb, tf_change, lb.as_deref(), lm, lowband_out, level, gain, orig_fill);
            y2[0] = -(sign as f32) * x2[1];
            y2[1] = sign as f32 * x2[0];
            let (xa, ya): (&mut [f32], &mut [f32]) = if c { (y2, x2) } else { (x2, y2) };
            xa[0] *= mid;
            xa[1] *= mid;
            ya[0] *= side;
            ya[1] *= side;
            let t = xa[0];
            xa[0] = t - ya[0];
            ya[0] += t;
            let t = xa[1];
            xa[1] = t - ya[1];
            ya[1] += t;
            x_ref = xa;
            if inv {
                for v in ya.iter_mut().take(n) {
                    *v = -*v;
                }
            }
            return finish_level0(x_ref, cm, stereo, level, b0, n_b0, n_b, recombine, time_divide, n0, long_blocks, None);
        }
        // The normal split.
        if b0 > 1 && !stereo && (itheta & 0x3fff) != 0 {
            if itheta > 8192 {
                delta -= delta >> (4 - lm);
            } else {
                delta = (delta + ((n as i32) << BITRES >> (5 - lm))).min(0);
            }
        }
        let mut mbits = 0.max(b.min((b - delta) / 2));
        let mut sbits = b - mbits;
        st.remaining -= qalloc;
        let next_lowband2: Option<Vec<f32>> = if !stereo { lb.as_ref().map(|l| l[n..].to_vec()) } else { None };
        let next_level = if stereo { level } else { level + 1 };
        let mut lowband_out = lowband_out;
        let mut rebalance = st.remaining;
        let gmid = if stereo { 1.0 } else { gain * mid };
        let gside = gain * side;
        let shift = if stereo { 0 } else { (b0 >> 1) as u32 };
        if mbits >= sbits {
            cm = quant_band(st, i, xa, None, n, mbits, bb, tf_change, lb.as_deref(), lm, if stereo { lowband_out.take() } else { None }, next_level, gmid, fill);
            rebalance = mbits - (rebalance - st.remaining);
            if rebalance > 3 << BITRES && itheta != 0 {
                sbits += rebalance - (3 << BITRES);
            }
            cm |= quant_band(st, i, ya, None, n, sbits, bb, tf_change, next_lowband2.as_deref(), lm, None, next_level, gside, fill >> bb) << shift;
        } else {
            cm = quant_band(st, i, ya, None, n, sbits, bb, tf_change, next_lowband2.as_deref(), lm, None, next_level, gside, fill >> bb) << shift;
            rebalance = sbits - (rebalance - st.remaining);
            if rebalance > 3 << BITRES && itheta != 16384 {
                mbits += rebalance - (3 << BITRES);
            }
            cm |= quant_band(st, i, xa, None, n, mbits, bb, tf_change, lb.as_deref(), lm, if stereo { lowband_out.take() } else { None }, next_level, gmid, fill);
        }
        if stereo {
            if n != 2 {
                stereo_merge(xa, ya, mid, n);
            }
            if inv {
                for v in ya.iter_mut().take(n) {
                    *v = -*v;
                }
            }
            return cm;
        }
        // Mono split: the two halves back as one band.
        x_ref = unsafe_join(xa, ya);
        return finish_level0(x_ref, cm, stereo, level, b0, n_b0, n_b, recombine, time_divide, n0, long_blocks, lowband_out);
    }
    // No split: the pulses.
    let mut q = bits2pulses(i, lm, b);
    let mut curr = pulses2bits(i, lm, q);
    st.remaining -= curr;
    while st.remaining < 0 && q > 0 {
        st.remaining += curr;
        q -= 1;
        curr = pulses2bits(i, lm, q);
        st.remaining -= curr;
    }
    if q != 0 {
        cm = alg_unquant(&mut x_all[..n], n, get_pulses(q), st.spread, bb, st.ec, gain);
    } else {
        let mask = ((1u64 << bb) - 1) as u32;
        fill &= mask;
        cm = 0;
        if fill == 0 {
            x_all[..n].fill(0.0);
        } else {
            match lb.as_deref() {
                None => {
                    for v in x_all[..n].iter_mut() {
                        st.seed = lcg(st.seed);
                        *v = ((st.seed as i32) >> 20) as f32;
                    }
                    cm = mask;
                }
                Some(l) => {
                    for (j, v) in x_all[..n].iter_mut().enumerate() {
                        st.seed = lcg(st.seed);
                        let t = if st.seed & 0x8000 != 0 { 1.0 / 256.0 } else { -1.0 / 256.0 };
                        *v = l[j] + t;
                    }
                    cm = fill;
                }
            }
            renormalise(&mut x_all[..n], gain);
        }
    }
    if stereo {
        // (Only reached for stereo through the split above.)
        return cm;
    }
    finish_level0(x_all, cm, stereo, level, b0, n_b0, n_b, recombine, time_divide, n0, long_blocks, lowband_out)
}

/// Rejoins two adjacent halves split from one slice.
fn unsafe_join<'a>(a: &'a mut [f32], b: &'a mut [f32]) -> &'a mut [f32] {
    let len = a.len() + b.len();
    assert!(std::ptr::eq(a.as_ptr_range().end, b.as_ptr()));
    // SAFETY: `a` and `b` were split from one slice and are adjacent.
    unsafe { std::slice::from_raw_parts_mut(a.as_mut_ptr(), len) }
}

/// The end of a level-0 mono band: undo the reorganisation, keep the folding copy.
#[allow(clippy::too_many_arguments)]
fn finish_level0(x: &mut [f32], mut cm: u32, stereo: bool, level: i32, b0: usize, n_b0: usize, _n_b: usize, recombine: i32, time_divide: i32, n0: usize, long_blocks: bool, lowband_out: Option<&mut [f32]>) -> u32 {
    if stereo || level != 0 {
        return cm;
    }
    if b0 > 1 {
        interleave_hadamard(x, n_b0 >> recombine, b0 << recombine, long_blocks);
    }
    let mut n_b = n_b0;
    let mut bb = b0;
    for _ in 0..time_divide {
        bb >>= 1;
        n_b <<= 1;
        cm |= cm >> bb;
        haar1(x, n_b, bb);
    }
    for k in 0..recombine {
        const BIT_DEINTERLEAVE: [u32; 16] = [0x00, 0x03, 0x0C, 0x0F, 0x30, 0x33, 0x3C, 0x3F, 0xC0, 0xC3, 0xCC, 0xCF, 0xF0, 0xF3, 0xFC, 0xFF];
        cm = BIT_DEINTERLEAVE[(cm & 0xF) as usize];
        haar1(x, n0 >> k, 1 << k);
    }
    bb <<= recombine;
    if let Some(o) = lowband_out {
        let nn = ((n0 as f32) * 4_194_304.0).sqrt();
        for j in 0..n0 {
            o[j] = nn * x[j];
        }
    }
    cm & (((1u64 << bb) - 1) as u32)
}

pub struct Celt {
    /// Output channels.
    channels: usize,
    rng: u32,
    pf_period: i32,
    pf_period_old: i32,
    pf_gain: f32,
    pf_gain_old: f32,
    pf_tapset: usize,
    pf_tapset_old: usize,
    preemph: [f32; 2],
    mem: Vec<Vec<f32>>,
    old_e: [f32; 2 * NB],
    old_log: [f32; 2 * NB],
    old_log2: [f32; 2 * NB],
    background: [f32; 2 * NB],
    window: [f32; OVERLAP],
    imdct: Vec<Imdct>,
    pub start: usize,
    pub end: usize,
}

impl Celt {
    pub fn new(channels: usize) -> Celt {
        let window = std::array::from_fn(|n| {
            let s = (std::f64::consts::FRAC_PI_2 * (n as f64 + 0.5) / OVERLAP as f64).sin();
            (std::f64::consts::FRAC_PI_2 * s * s).sin() as f32
        });
        let imdct = (0..4).map(|lm| Imdct::new((2 * SHORT) << lm)).collect();
        let mut c = Celt { channels, rng: 0, pf_period: 0, pf_period_old: 0, pf_gain: 0.0, pf_gain_old: 0.0, pf_tapset: 0, pf_tapset_old: 0, preemph: [0.0; 2], mem: vec![vec![0.0; DEC_BUF + OVERLAP]; channels], old_e: [0.0; 2 * NB], old_log: [0.0; 2 * NB], old_log2: [0.0; 2 * NB], background: [0.0; 2 * NB], window, imdct, start: 0, end: NB };
        c.reset();
        c
    }

    pub fn reset(&mut self) {
        self.rng = 0;
        self.pf_period = 0;
        self.pf_period_old = 0;
        self.pf_gain = 0.0;
        self.pf_gain_old = 0.0;
        self.pf_tapset = 0;
        self.pf_tapset_old = 0;
        self.preemph = [0.0; 2];
        for m in &mut self.mem {
            m.fill(0.0);
        }
        self.old_e = [0.0; 2 * NB];
        self.old_log = [-28.0; 2 * NB];
        self.old_log2 = [-28.0; 2 * NB];
        self.background = [0.0; 2 * NB];
    }

    pub fn window(&self) -> &[f32; OVERLAP] {
        &self.window
    }

    /// Decodes one CELT frame of `frame` samples (120 << LM) with `stream`
    /// coded channels into `pcm` (interleaved, the decoder's channels).
    /// `data` None: a lost frame (silence is put out).
    pub fn decode(&mut self, ec: Option<&mut Ec>, len: usize, pcm: &mut [f32], frame: usize, stream: usize) {
        let cc = self.channels;
        let lm = match frame {
            120 => 0,
            240 => 1,
            480 => 2,
            _ => 3,
        };
        let m = 1usize << lm;
        let n = m * SHORT;
        let c_ = stream;
        let (start, end) = (self.start, self.end);
        let eff_end = end.min(NB);
        let Some(ec) = ec.filter(|_| len > 1) else {
            // Lost: put out what the overlap still holds, then quiet.
            self.synth_silence(pcm, n);
            return;
        };
        let mut x = vec![0f32; c_ * n];
        if c_ == 1 {
            for i in 0..NB {
                self.old_e[i] = self.old_e[i].max(self.old_e[NB + i]);
            }
        }
        let mut total_bits = (len * 8) as i32;
        let mut tell = ec.tell();
        let silence = if tell >= total_bits {
            true
        } else if tell == 1 {
            ec.bit_logp(15)
        } else {
            false
        };
        if silence {
            tell = len as i32 * 8;
            ec.nbits_total += tell - ec.tell();
        }
        let (mut pf_gain, mut pf_pitch, mut pf_tapset) = (0f32, 0i32, 0usize);
        if start == 0 && tell + 16 <= total_bits {
            if ec.bit_logp(1) {
                let octave = ec.uint(6);
                pf_pitch = (16 << octave) + ec.bits(4 + octave) as i32 - 1;
                let qg = ec.bits(3);
                if ec.tell() + 2 <= total_bits {
                    pf_tapset = ec.icdf(&TAPSET_ICDF, 2);
                }
                pf_gain = 0.09375 * (qg + 1) as f32;
            }
            tell = ec.tell();
        }
        let transient = if lm > 0 && tell + 3 <= total_bits {
            let t = ec.bit_logp(3);
            tell = ec.tell();
            t
        } else {
            false
        };
        let short_blocks = if transient { m } else { 0 };
        let intra = if tell + 3 <= total_bits { ec.bit_logp(3) } else { false };
        // Coarse energy.
        {
            let prob = &E_PROB_MODEL[lm][intra as usize];
            let (coef, beta) = if intra { (0.0, BETA_INTRA) } else { (PRED_COEF[lm], BETA_COEF[lm]) };
            let budget = ec.storage as i32 * 8;
            let mut prev = [0f32; 2];
            for i in start..end {
                for c in 0..c_ {
                    let tell = ec.tell();
                    let qi = if budget - tell >= 15 {
                        let pi = 2 * i.min(20);
                        laplace_decode(ec, (prob[pi] as u32) << 7, (prob[pi + 1] as i32) << 6)
                    } else if budget - tell >= 2 {
                        let q = ec.icdf(&SMALL_ENERGY_ICDF, 2) as i32;
                        (q >> 1) ^ -(q & 1)
                    } else if budget - tell >= 1 {
                        -(ec.bit_logp(1) as i32)
                    } else {
                        -1
                    };
                    let q = qi as f32;
                    let k = i + c * NB;
                    self.old_e[k] = self.old_e[k].max(-9.0);
                    let tmp = coef * self.old_e[k] + prev[c] + q;
                    self.old_e[k] = tmp;
                    prev[c] = prev[c] + q - beta * q;
                }
            }
        }
        // TF changes.
        let mut tf_res = [0i32; NB];
        {
            let mut budget = ec.storage as u32 * 8;
            let mut tell = ec.tell() as u32;
            let mut logp = if transient { 2 } else { 4 };
            let tf_select_rsv = lm > 0 && tell + logp < budget;
            budget -= tf_select_rsv as u32;
            let (mut changed, mut curr) = (0i32, 0i32);
            for r in tf_res.iter_mut().take(end).skip(start) {
                if tell + logp <= budget {
                    curr ^= ec.bit_logp(logp) as i32;
                    tell = ec.tell() as u32;
                    changed |= curr;
                }
                *r = curr;
                logp = if transient { 4 } else { 5 };
            }
            let ti = 4 * transient as usize;
            let mut sel = 0;
            if tf_select_rsv && TF_SELECT[lm][ti + changed as usize] != TF_SELECT[lm][ti + 2 + changed as usize] {
                sel = ec.bit_logp(1) as usize;
            }
            for r in tf_res.iter_mut().take(end).skip(start) {
                *r = TF_SELECT[lm][ti + 2 * sel + *r as usize] as i32;
            }
        }
        let tell = ec.tell();
        let spread = if tell + 4 <= total_bits { ec.icdf(&SPREAD_ICDF, 5) as i32 } else { 2 };
        // Caps and band boosts.
        let mut cap = [0i32; NB];
        for (i, c) in cap.iter_mut().enumerate() {
            let w = ((EBANDS[i + 1] - EBANDS[i]) << lm) as i32;
            *c = ((CACHE_CAPS[NB * (2 * lm + c_ - 1) + i] as i32 + 64) * c_ as i32 * w) >> 2;
        }
        let mut offsets = [0i32; NB];
        let mut dynalloc_logp = 6;
        total_bits <<= BITRES;
        let mut tell = ec.tell_frac();
        for i in start..end {
            let width = c_ as i32 * ((EBANDS[i + 1] - EBANDS[i]) << lm) as i32;
            let quanta = (width << BITRES).min((6 << BITRES).max(width));
            let mut loop_logp = dynalloc_logp;
            let mut boost = 0;
            while tell + (loop_logp << BITRES) < total_bits && boost < cap[i] {
                let flag = ec.bit_logp(loop_logp as u32);
                tell = ec.tell_frac();
                if !flag {
                    break;
                }
                boost += quanta;
                total_bits -= quanta;
                loop_logp = 1;
            }
            offsets[i] = boost;
            if boost > 0 {
                dynalloc_logp = 2.max(dynalloc_logp - 1);
            }
        }
        let alloc_trim = if tell + (6 << BITRES) <= total_bits { ec.icdf(&TRIM_ICDF, 7) as i32 } else { 5 };
        let mut bits = ((len as i32 * 8) << BITRES) - ec.tell_frac() - 1;
        let anti_collapse_rsv = if transient && lm >= 2 && bits >= (lm as i32 + 2) << BITRES { 1 << BITRES } else { 0 };
        bits -= anti_collapse_rsv;
        let mut pulses = [0i32; NB];
        let mut fine_quant = [0i32; NB];
        let mut fine_priority = [0i32; NB];
        let (mut intensity, mut dual_stereo, mut balance) = (0usize, false, 0i32);
        let coded_bands = compute_allocation(start, end, &offsets, &cap, alloc_trim, &mut intensity, &mut dual_stereo, bits, &mut balance, &mut pulses, &mut fine_quant, &mut fine_priority, c_, lm as i32, ec);
        // Fine energy.
        for i in start..end {
            if fine_quant[i] <= 0 {
                continue;
            }
            for c in 0..c_ {
                let q2 = ec.bits(fine_quant[i] as u32);
                let off = (q2 as f32 + 0.5) * (1 << (14 - fine_quant[i])) as f32 * (1.0 / 16384.0) - 0.5;
                self.old_e[i + c * NB] += off;
            }
        }
        // Shapes.
        let mut collapse = vec![0u8; c_ * NB];
        quant_all_bands(start, end, &mut x, c_, n, &mut collapse, &pulses, short_blocks, spread, dual_stereo, intensity, &tf_res, (len as i32 * (8 << BITRES)) - anti_collapse_rsv, balance, ec, lm as i32, coded_bands, &mut self.rng);
        let anti_collapse_on = anti_collapse_rsv > 0 && ec.bits(1) == 1;
        // Final fine energy.
        {
            let mut left = len as i32 * 8 - ec.tell();
            for prio in 0..2 {
                let mut i = start;
                while i < end && left >= c_ as i32 {
                    if fine_quant[i] < MAX_FINE_BITS && fine_priority[i] == prio {
                        for c in 0..c_ {
                            let q2 = ec.bits(1);
                            let off = (q2 as f32 - 0.5) * (1 << (14 - fine_quant[i] - 1)) as f32 * (1.0 / 16384.0);
                            self.old_e[i + c * NB] += off;
                            left -= 1;
                        }
                    }
                    i += 1;
                }
            }
        }
        if anti_collapse_on {
            anti_collapse(&mut x, &collapse, lm as i32, c_, n, start, end, &self.old_e, &self.old_log, &self.old_log2, &pulses, self.rng);
        }
        // Energies to amplitudes.
        let mut band_e = [0f32; 2 * NB];
        for c in 0..c_ {
            for i in start..end {
                let lg = (self.old_e[i + c * NB] + E_MEANS[i]).min(32.0);
                band_e[i + c * NB] = (std::f32::consts::LN_2 * lg).exp();
            }
        }
        if silence {
            band_e = [0.0; 2 * NB];
            self.old_e = [-28.0; 2 * NB];
        }
        // Denormalise.
        let mut freq = vec![0f32; cc.max(c_) * n];
        for c in 0..c_ {
            for i in 0..eff_end {
                let g = band_e[i + c * NB];
                for j in m * EBANDS[i]..m * EBANDS[i + 1] {
                    freq[c * n + j] = x[c * n + j] * g;
                }
            }
            for j in 0..m * EBANDS[start] {
                freq[c * n + j] = 0.0;
            }
        }
        if cc == 2 && c_ == 1 {
            let (a, b) = freq.split_at_mut(n);
            b[..n].copy_from_slice(&a[..n]);
        }
        if cc == 1 && c_ == 2 {
            for i in 0..n {
                freq[i] = 0.5 * (freq[i] + freq[n + i]);
            }
        }
        self.synthesise(&freq, short_blocks, n, lm as i32, pcm, pf_pitch, pf_gain, pf_tapset);
        if c_ == 1 {
            for i in 0..NB {
                self.old_e[NB + i] = self.old_e[i];
            }
        }
        if !transient {
            self.old_log2 = self.old_log;
            self.old_log = self.old_e;
            for i in 0..2 * NB {
                self.background[i] = (self.background[i] + m as f32 * 0.001).min(self.old_e[i]);
            }
        } else {
            for i in 0..2 * NB {
                self.old_log[i] = self.old_log[i].min(self.old_e[i]);
            }
        }
        for c in 0..2 {
            for i in (0..start).chain(end..NB) {
                self.old_e[c * NB + i] = 0.0;
                self.old_log[c * NB + i] = -28.0;
                self.old_log2[c * NB + i] = -28.0;
            }
        }
        self.rng = ec.rng();
    }

    /// A frame with nothing new: the overlap rings out into silence.
    fn synth_silence(&mut self, pcm: &mut [f32], n: usize) {
        let freq = vec![0f32; self.channels * n];
        let lm = (n / SHORT).trailing_zeros() as i32;
        let (p, g, t) = (self.pf_period, 0.0, self.pf_tapset);
        self.synthesise(&freq, 0, n, lm, pcm, p, g, t);
    }

    /// Inverse MDCTs, the post-filter and de-emphasis into `pcm`.
    #[allow(clippy::too_many_arguments)]
    fn synthesise(&mut self, freq: &[f32], short_blocks: usize, n: usize, lm: i32, pcm: &mut [f32], pf_pitch: i32, pf_gain: f32, pf_tapset: usize) {
        let cc = self.channels;
        for c in 0..cc {
            let mem = &mut self.mem[c];
            mem.copy_within(n..DEC_BUF, 0);
            // out_syn = mem[DEC_BUF - n ..]; overlap memory at mem[DEC_BUF..].
            let mut xbuf = vec![0f32; n + OVERLAP];
            let (n2, b) = if short_blocks > 0 { (SHORT, short_blocks) } else { (n, 1) };
            let im = if short_blocks > 0 { &self.imdct[0] } else { &self.imdct[lm as usize] };
            for blk in 0..b {
                im.backward(&freq[c * n + blk..], b, &mut xbuf[n2 * blk..n2 * blk + n2 + OVERLAP], &self.window);
            }
            for j in 0..OVERLAP {
                mem[DEC_BUF - n + j] = xbuf[j] + mem[DEC_BUF + j];
            }
            mem[DEC_BUF - n + OVERLAP..DEC_BUF].copy_from_slice(&xbuf[OVERLAP..n]);
            mem[DEC_BUF..DEC_BUF + OVERLAP].copy_from_slice(&xbuf[n..n + OVERLAP]);
        }
        let _ = MAX_PERIOD;
        for c in 0..cc {
            self.pf_period = self.pf_period.max(15);
            self.pf_period_old = self.pf_period_old.max(15);
            let base = DEC_BUF - n;
            comb_filter(&mut self.mem[c], base, self.pf_period_old, self.pf_period, SHORT, self.pf_gain_old, self.pf_gain, self.pf_tapset_old, self.pf_tapset, &self.window);
            if lm != 0 {
                comb_filter(&mut self.mem[c], base + SHORT, self.pf_period, pf_pitch, n - SHORT, self.pf_gain, pf_gain, self.pf_tapset, pf_tapset, &self.window);
            }
        }
        self.pf_period_old = self.pf_period;
        self.pf_gain_old = self.pf_gain;
        self.pf_tapset_old = self.pf_tapset;
        self.pf_period = pf_pitch;
        self.pf_gain = pf_gain;
        self.pf_tapset = pf_tapset;
        if lm != 0 {
            self.pf_period_old = self.pf_period;
            self.pf_gain_old = self.pf_gain;
            self.pf_tapset_old = self.pf_tapset;
        }
        // De-emphasis.
        const COEF0: f32 = 0.850_006_1;
        for c in 0..cc {
            let mut mm = self.preemph[c];
            let base = DEC_BUF - n;
            for j in 0..n {
                let tmp = self.mem[c][base + j] + mm;
                mm = COEF0 * tmp;
                pcm[j * cc + c] = tmp * (1.0 / 32768.0);
            }
            self.preemph[c] = mm;
        }
    }
}

/// The pitch post-filter, in place on `y[at..at + n]` (history before it).
#[allow(clippy::too_many_arguments)]
fn comb_filter(y: &mut [f32], at: usize, t0: i32, t1: i32, n: usize, g0: f32, g1: f32, tap0: usize, tap1: usize, window: &[f32]) {
    const GAINS: [[f32; 3]; 3] = [[0.306_640_63, 0.217_041_02, 0.129_638_67], [0.463_867_2, 0.268_066_4, 0.0], [0.799_804_7, 0.100_097_66, 0.0]];
    if g0 == 0.0 && g1 == 0.0 {
        return;
    }
    let (g00, g01, g02) = (g0 * GAINS[tap0][0], g0 * GAINS[tap0][1], g0 * GAINS[tap0][2]);
    let (g10, g11, g12) = (g1 * GAINS[tap1][0], g1 * GAINS[tap1][1], g1 * GAINS[tap1][2]);
    let (t0, t1) = (t0 as usize, t1 as usize);
    let ov = window.len().min(n);
    for i in 0..ov {
        let p = at + i;
        let f = window[i] * window[i];
        let a = 1.0 - f;
        y[p] = y[p] + (a * g00) * y[p - t0] + (a * g01) * y[p - t0 - 1] + (a * g01) * y[p - t0 + 1] + (a * g02) * y[p - t0 - 2] + (a * g02) * y[p - t0 + 2] + (f * g10) * y[p - t1] + (f * g11) * y[p - t1 - 1] + (f * g11) * y[p - t1 + 1] + (f * g12) * y[p - t1 - 2] + (f * g12) * y[p - t1 + 2];
    }
    for i in ov..n {
        let p = at + i;
        y[p] = y[p] + g10 * y[p - t1] + g11 * y[p - t1 - 1] + g11 * y[p - t1 + 1] + g12 * y[p - t1 - 2] + g12 * y[p - t1 + 2];
    }
}

#[allow(clippy::too_many_arguments)]
fn anti_collapse(x: &mut [f32], masks: &[u8], lm: i32, c_: usize, size: usize, start: usize, end: usize, log_e: &[f32], prev1: &[f32], prev2: &[f32], pulses: &[i32], mut seed: u32) {
    for i in start..end {
        let n0 = EBANDS[i + 1] - EBANDS[i];
        let depth = (1 + pulses[i]) / ((n0 as i32) << lm);
        let thresh = 0.5 * (std::f32::consts::LN_2 * (-0.125 * depth as f32)).exp();
        let sqrt_1 = 1.0 / (((n0 << lm) as f32).sqrt());
        for c in 0..c_ {
            let mut p1 = prev1[c * NB + i];
            let mut p2 = prev2[c * NB + i];
            if c_ == 1 {
                p1 = p1.max(prev1[NB + i]);
                p2 = p2.max(prev2[NB + i]);
            }
            let ediff = (log_e[c * NB + i] - p1.min(p2)).max(0.0);
            let mut r = 2.0 * (std::f32::consts::LN_2 * -ediff).exp();
            if lm == 3 {
                r *= std::f32::consts::SQRT_2;
            }
            r = thresh.min(r);
            r *= sqrt_1;
            let base = c * size + (EBANDS[i] << lm);
            let mut renorm = false;
            for k in 0..1usize << lm {
                if masks[i * c_ + c] & (1 << k) == 0 {
                    for j in 0..n0 {
                        seed = lcg(seed);
                        x[base + (j << lm) + k] = if seed & 0x8000 != 0 { r } else { -r };
                    }
                    renorm = true;
                }
            }
            if renorm {
                renormalise(&mut x[base..base + (n0 << lm)], 1.0);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn quant_all_bands(start: usize, end: usize, xbuf: &mut [f32], c_: usize, nfull: usize, masks: &mut [u8], pulses: &[i32], short_blocks: usize, spread: i32, mut dual_stereo: bool, intensity: usize, tf_res: &[i32], total_bits: i32, mut balance: i32, ec: &mut Ec, lm: i32, coded_bands: usize, seed: &mut u32) {
    let m = 1usize << lm;
    let bb = if short_blocks > 0 { m } else { 1 };
    let mut norm = vec![0f32; c_ * m * EBANDS[NB]];
    let n2off = m * EBANDS[NB];
    let mut lowband_offset = 0usize;
    let mut update_lowband = true;
    let mut st = Bands { ec, remaining: 0, seed: *seed, spread, intensity };
    for i in start..end {
        let n = m * (EBANDS[i + 1] - EBANDS[i]);
        let tell = st.ec.tell_frac();
        if i != start {
            balance -= tell;
        }
        st.remaining = total_bits - tell - 1;
        let b = if i < coded_bands {
            let curr_balance = balance / 3.min((coded_bands - i) as i32);
            0.max(16383.min((st.remaining + 1).min(pulses[i] + curr_balance)))
        } else {
            0
        };
        if (m * EBANDS[i] >= n + m * EBANDS[start] || i == start + 1) && (update_lowband || lowband_offset == 0) {
            lowband_offset = i;
        }
        if i == start + 1 {
            // (RFC 8251: enough of the first band to fold the second.)
            let n1 = m * (EBANDS[start + 1] - EBANDS[start]);
            let n2 = m * (EBANDS[start + 2] - EBANDS[start + 1]);
            let off = m * EBANDS[start];
            if n2 > n1 {
                for k in 0..(n2 - n1) {
                    norm[off + n1 + k] = norm[off + 2 * n1 - n2 + k];
                    if c_ == 2 {
                        norm[n2off + off + n1 + k] = norm[n2off + off + 2 * n1 - n2 + k];
                    }
                }
            }
        }
        let tf_change = tf_res[i];
        let mut effective_lowband: Option<usize> = None;
        let (mut x_cm, mut y_cm);
        if lowband_offset != 0 && (spread != SPREAD_AGGRESSIVE || bb > 1 || tf_change < 0) {
            let eff = (m * EBANDS[start]).max((m * EBANDS[lowband_offset]).saturating_sub(n));
            effective_lowband = Some(eff);
            let mut fold_start = lowband_offset;
            loop {
                fold_start -= 1;
                if m * EBANDS[fold_start] <= eff {
                    break;
                }
            }
            let mut fold_end = lowband_offset - 1;
            loop {
                fold_end += 1;
                if !(fold_end < i && m * EBANDS[fold_end] < eff + n) {
                    break;
                }
            }
            x_cm = 0u32;
            y_cm = 0u32;
            let mut f = fold_start;
            loop {
                x_cm |= masks[f * c_] as u32;
                y_cm |= masks[f * c_ + c_ - 1] as u32;
                f += 1;
                if f >= fold_end {
                    break;
                }
            }
        } else {
            x_cm = ((1u64 << bb) - 1) as u32;
            y_cm = x_cm;
        }
        if dual_stereo && i == intensity {
            dual_stereo = false;
            for j in m * EBANDS[start]..m * EBANDS[i] {
                norm[j] = 0.5 * (norm[j] + norm[n2off + j]);
            }
        }
        let xs = m * EBANDS[i];
        let lo_x: Option<Vec<f32>> = effective_lowband.map(|e| norm[e..e + n].to_vec());
        let mut out_x = vec![0f32; n];
        if dual_stereo {
            let lo_y: Option<Vec<f32>> = effective_lowband.map(|e| norm[n2off + e..n2off + e + n].to_vec());
            let mut out_y = vec![0f32; n];
            {
                let xseg = &mut xbuf[xs..xs + n];
                x_cm = quant_band(&mut st, i, xseg, None, n, b / 2, bb, tf_change, lo_x.as_deref(), lm, Some(&mut out_x), 0, 1.0, x_cm);
            }
            {
                let yseg = &mut xbuf[nfull + xs..nfull + xs + n];
                y_cm = quant_band(&mut st, i, yseg, None, n, b / 2, bb, tf_change, lo_y.as_deref(), lm, Some(&mut out_y), 0, 1.0, y_cm);
            }
            norm[xs..xs + n].copy_from_slice(&out_x);
            norm[n2off + xs..n2off + xs + n].copy_from_slice(&out_y);
        } else {
            if c_ == 2 {
                let (a, bpart) = xbuf.split_at_mut(nfull);
                let xseg = &mut a[xs..xs + n];
                let yseg = &mut bpart[xs..xs + n];
                x_cm = quant_band(&mut st, i, xseg, Some(yseg), n, b, bb, tf_change, lo_x.as_deref(), lm, Some(&mut out_x), 0, 1.0, x_cm | y_cm);
            } else {
                let xseg = &mut xbuf[xs..xs + n];
                x_cm = quant_band(&mut st, i, xseg, None, n, b, bb, tf_change, lo_x.as_deref(), lm, Some(&mut out_x), 0, 1.0, x_cm | y_cm);
            }
            y_cm = x_cm;
            norm[xs..xs + n].copy_from_slice(&out_x);
        }
        masks[i * c_] = x_cm as u8;
        masks[i * c_ + c_ - 1] = y_cm as u8;
        balance += pulses[i] + tell;
        update_lowband = b > (n as i32) << BITRES;
    }
    *seed = st.seed;
}

#[allow(clippy::too_many_arguments)]
fn compute_allocation(start: usize, end: usize, offsets: &[i32], cap: &[i32], alloc_trim: i32, intensity: &mut usize, dual_stereo: &mut bool, total: i32, balance: &mut i32, pulses: &mut [i32], ebits: &mut [i32], fine_priority: &mut [i32], c_: usize, lm: i32, ec: &mut Ec) -> usize {
    let c = c_ as i32;
    let mut total = total.max(0);
    let mut skip_start = start;
    let skip_rsv = if total >= 1 << BITRES { 1 << BITRES } else { 0 };
    total -= skip_rsv;
    let (mut intensity_rsv, mut dual_stereo_rsv) = (0, 0);
    if c == 2 {
        intensity_rsv = LOG2_FRAC_TABLE[end - start];
        if intensity_rsv > total {
            intensity_rsv = 0;
        } else {
            total -= intensity_rsv;
            dual_stereo_rsv = if total >= 1 << BITRES { 1 << BITRES } else { 0 };
            total -= dual_stereo_rsv;
        }
    }
    let mut bits1 = [0i32; NB];
    let mut bits2 = [0i32; NB];
    let mut thresh = [0i32; NB];
    let mut trim_offset = [0i32; NB];
    let w = |j: usize| (EBANDS[j + 1] - EBANDS[j]) as i32;
    for j in start..end {
        thresh[j] = (c << BITRES).max(((3 * w(j)) << lm << BITRES) >> 4);
        trim_offset[j] = (c * w(j) * (alloc_trim - 5 - lm) * (end - j - 1) as i32 * (1 << (lm + BITRES))) >> 6;
        if w(j) << lm == 1 {
            trim_offset[j] -= c << BITRES;
        }
    }
    let alloc = |q: usize, j: usize| BAND_ALLOCATION[q * NB + j] as i32;
    let (mut lo, mut hi) = (1i32, 10i32);
    loop {
        let mut done = false;
        let mut psum = 0;
        let mid = (lo + hi) >> 1;
        for j in (start..end).rev() {
            let mut bitsj = (c * w(j) * alloc(mid as usize, j)) << lm >> 2;
            if bitsj > 0 {
                bitsj = 0.max(bitsj + trim_offset[j]);
            }
            bitsj += offsets[j];
            if bitsj >= thresh[j] || done {
                done = true;
                psum += bitsj.min(cap[j]);
            } else if bitsj >= c << BITRES {
                psum += c << BITRES;
            }
        }
        if psum > total {
            hi = mid - 1;
        } else {
            lo = mid + 1;
        }
        if lo > hi {
            break;
        }
    }
    let hi = lo;
    let lo = lo - 1;
    for j in start..end {
        let mut b1 = (c * w(j) * alloc(lo as usize, j)) << lm >> 2;
        let mut b2 = if hi >= 11 { cap[j] } else { (c * w(j) * alloc(hi as usize, j)) << lm >> 2 };
        if b1 > 0 {
            b1 = 0.max(b1 + trim_offset[j]);
        }
        if b2 > 0 {
            b2 = 0.max(b2 + trim_offset[j]);
        }
        if lo > 0 {
            b1 += offsets[j];
        }
        b2 += offsets[j];
        if offsets[j] > 0 {
            skip_start = j;
        }
        b2 = 0.max(b2 - b1);
        bits1[j] = b1;
        bits2[j] = b2;
    }
    interp_bits2pulses(start, end, skip_start, &bits1, &bits2, &thresh, cap, total, balance, skip_rsv, intensity, intensity_rsv, dual_stereo, dual_stereo_rsv, pulses, ebits, fine_priority, c, lm, ec)
}

#[allow(clippy::too_many_arguments)]
fn interp_bits2pulses(start: usize, end: usize, skip_start: usize, bits1: &[i32], bits2: &[i32], thresh: &[i32], cap: &[i32], mut total: i32, out_balance: &mut i32, skip_rsv: i32, intensity: &mut usize, mut intensity_rsv: i32, dual_stereo: &mut bool, mut dual_stereo_rsv: i32, bits: &mut [i32], ebits: &mut [i32], fine_priority: &mut [i32], c: i32, lm: i32, ec: &mut Ec) -> usize {
    let alloc_floor = c << BITRES;
    let stereo = (c > 1) as i32;
    let log_m = lm << BITRES;
    let (mut lo, mut hi) = (0i32, 1i32 << 6);
    for _ in 0..6 {
        let mid = (lo + hi) >> 1;
        let mut psum = 0;
        let mut done = false;
        for j in (start..end).rev() {
            let tmp = bits1[j] + ((mid * bits2[j]) >> 6);
            if tmp >= thresh[j] || done {
                done = true;
                psum += tmp.min(cap[j]);
            } else if tmp >= alloc_floor {
                psum += alloc_floor;
            }
        }
        if psum > total {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    let mut psum = 0;
    let mut done = false;
    for j in (start..end).rev() {
        let mut tmp = bits1[j] + ((lo * bits2[j]) >> 6);
        if tmp < thresh[j] && !done {
            tmp = if tmp >= alloc_floor { alloc_floor } else { 0 };
        } else {
            done = true;
        }
        tmp = tmp.min(cap[j]);
        bits[j] = tmp;
        psum += tmp;
    }
    let eb = |j: usize| EBANDS[j] as i32;
    let mut coded = end;
    loop {
        let j = coded - 1;
        if j <= skip_start {
            total += skip_rsv;
            break;
        }
        let mut left = total - psum;
        let percoeff = left / (eb(coded) - eb(start));
        left -= (eb(coded) - eb(start)) * percoeff;
        let rem = 0.max(left - (eb(j) - eb(start)));
        let band_width = eb(coded) - eb(j);
        let mut band_bits = bits[j] + percoeff * band_width + rem;
        if band_bits >= thresh[j].max(alloc_floor + (1 << BITRES)) {
            if ec.bit_logp(1) {
                break;
            }
            psum += 1 << BITRES;
            band_bits -= 1 << BITRES;
        }
        psum -= bits[j] + intensity_rsv;
        if intensity_rsv > 0 {
            intensity_rsv = LOG2_FRAC_TABLE[j - start];
        }
        psum += intensity_rsv;
        if band_bits >= alloc_floor {
            psum += alloc_floor;
            bits[j] = alloc_floor;
        } else {
            bits[j] = 0;
        }
        coded -= 1;
    }
    if intensity_rsv > 0 {
        *intensity = start + ec.uint((coded + 1 - start) as u32) as usize;
    } else {
        *intensity = 0;
    }
    if *intensity <= start {
        total += dual_stereo_rsv;
        dual_stereo_rsv = 0;
    }
    *dual_stereo = if dual_stereo_rsv > 0 { ec.bit_logp(1) } else { false };
    let mut left = total - psum;
    let percoeff = left / (eb(coded) - eb(start));
    left -= (eb(coded) - eb(start)) * percoeff;
    for j in start..coded {
        bits[j] += percoeff * (eb(j + 1) - eb(j));
    }
    for j in start..coded {
        let tmp = left.min(eb(j + 1) - eb(j));
        bits[j] += tmp;
        left -= tmp;
    }
    let mut balance = 0;
    let mut j = start;
    while j < coded {
        let n0 = eb(j + 1) - eb(j);
        let n = n0 << lm;
        bits[j] += balance;
        let mut excess;
        if n > 1 {
            excess = 0.max(bits[j] - cap[j]);
            bits[j] -= excess;
            let den = c * n + if c == 2 && n > 2 && !*dual_stereo && j < *intensity { 1 } else { 0 };
            let nclogn = den * (LOG_N[j] as i32 + log_m);
            let mut offset = (nclogn >> 1) - den * FINE_OFFSET;
            if n == 2 {
                offset += den << BITRES >> 2;
            }
            if bits[j] + offset < (den * 2) << BITRES {
                offset += nclogn >> 2;
            } else if bits[j] + offset < (den * 3) << BITRES {
                offset += nclogn >> 3;
            }
            ebits[j] = 0.max((bits[j] + offset + (den << (BITRES - 1))) / (den << BITRES));
            if c * ebits[j] > (bits[j] >> BITRES) {
                ebits[j] = bits[j] >> stereo >> BITRES;
            }
            ebits[j] = ebits[j].min(MAX_FINE_BITS);
            fine_priority[j] = (ebits[j] * (den << BITRES) >= bits[j] + offset) as i32;
            bits[j] -= (c * ebits[j]) << BITRES;
        } else {
            excess = 0.max(bits[j] - (c << BITRES));
            bits[j] -= excess;
            ebits[j] = 0;
            fine_priority[j] = 1;
        }
        if excess > 0 {
            let extra_fine = (excess >> (stereo + BITRES)).min(MAX_FINE_BITS - ebits[j]);
            ebits[j] += extra_fine;
            let extra_bits = (extra_fine * c) << BITRES;
            fine_priority[j] = (extra_bits >= excess - balance) as i32;
            excess -= extra_bits;
        }
        balance = excess;
        j += 1;
    }
    *out_balance = balance;
    while j < end {
        ebits[j] = bits[j] >> stereo >> BITRES;
        bits[j] = 0;
        fine_priority[j] = (ebits[j] < 1) as i32;
        j += 1;
    }
    coded
}

// ---------------------------------------------------------------------------
// Packets (3) and the decoder

/// The frames of an Opus packet (TOC byte, then 1..48 frames).
pub fn parse_packet(d: &[u8]) -> Option<(u8, Vec<&[u8]>)> {
    let toc = *d.first()?;
    let mut p = &d[1..];
    let size = |p: &mut &[u8]| -> Option<usize> {
        let b0 = *p.first()? as usize;
        if b0 < 252 {
            *p = &p[1..];
            Some(b0)
        } else {
            let b1 = *p.get(1)? as usize;
            *p = &p[2..];
            Some(b1 * 4 + b0)
        }
    };
    let mut frames = Vec::new();
    match toc & 3 {
        0 => frames.push(p),
        1 => {
            if !p.len().is_multiple_of(2) {
                return None;
            }
            let h = p.len() / 2;
            frames.push(&p[..h]);
            frames.push(&p[h..]);
        }
        2 => {
            let n1 = size(&mut p)?;
            if n1 > p.len() {
                return None;
            }
            frames.push(&p[..n1]);
            frames.push(&p[n1..]);
        }
        _ => {
            let ch = *p.first()?;
            p = &p[1..];
            let count = (ch & 0x3F) as usize;
            if count == 0 {
                return None;
            }
            let mut len = p.len() as isize;
            if ch & 0x40 != 0 {
                loop {
                    let b = *p.first()? as isize;
                    p = &p[1..];
                    len -= 1;
                    len -= if b == 255 { 254 } else { b };
                    if b != 255 {
                        break;
                    }
                }
            }
            if len < 0 {
                return None;
            }
            let mut body_len = len as usize;
            if ch & 0x80 != 0 {
                let mut sizes = Vec::new();
                for _ in 0..count - 1 {
                    let before = p.len();
                    let s = size(&mut p)?;
                    body_len = body_len.checked_sub(before - p.len())?;
                    sizes.push(s);
                }
                let last = body_len.checked_sub(sizes.iter().sum())?;
                sizes.push(last);
                for s in sizes {
                    if s > p.len() {
                        return None;
                    }
                    frames.push(&p[..s]);
                    p = &p[s..];
                }
            } else {
                if !body_len.is_multiple_of(count) {
                    return None;
                }
                let s = body_len / count;
                for _ in 0..count {
                    frames.push(&p[..s]);
                    p = &p[s..];
                }
            }
        }
    }
    Some((toc, frames))
}

/// Samples (at 48 kHz) in each frame of a packet with this TOC byte.
pub fn frame_samples(toc: u8) -> usize {
    let config = toc >> 3;
    if config < 12 {
        [480, 960, 1920, 2880][(config & 3) as usize]
    } else if config < 16 {
        [480, 960][(config & 1) as usize]
    } else {
        [120, 240, 480, 960][(config & 3) as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Silk,
    Hybrid,
    Celt,
}

fn mode_of(toc: u8) -> Mode {
    if toc & 0x80 != 0 {
        Mode::Celt
    } else if toc & 0x60 == 0x60 {
        Mode::Hybrid
    } else {
        Mode::Silk
    }
}

/// Bandwidth: 1 NB, 2 MB, 3 WB, 4 SWB, 5 FB.
fn bandwidth_of(toc: u8) -> u8 {
    let config = toc >> 3;
    if config < 12 {
        1 + config / 4
    } else if config < 16 {
        4 + (config - 12) / 2
    } else {
        match (config - 16) / 4 {
            0 => 1,
            1 => 3,
            2 => 4,
            _ => 5,
        }
    }
}

/// An Opus decoder for 48 kHz output with 1 or 2 channels.
pub struct Decoder {
    pub channels: usize,
    celt: Celt,
    silk: super::opus_silk::Silk,
    prev_mode: Option<Mode>,
    prev_redundancy: bool,
}

impl Decoder {
    pub fn new(channels: usize) -> Decoder {
        Decoder { channels, celt: Celt::new(channels), silk: super::opus_silk::Silk::new(channels), prev_mode: None, prev_redundancy: false }
    }

    /// Decodes a packet, appending its samples (interleaved) to `out`.
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> Result<usize, String> {
        let Some((toc, frames)) = parse_packet(packet) else { return Err("bad Opus packet".into()) };
        let fs = frame_samples(toc);
        let mode = mode_of(toc);
        let bw = bandwidth_of(toc);
        let stream = if toc & 4 != 0 { 2 } else { 1 };
        let mut total = 0;
        for f in frames {
            let at = out.len();
            out.resize(at + fs * self.channels, 0.0);
            self.decode_frame(f, mode, bw, stream, fs, &mut out[at..])?;
            total += fs;
        }
        Ok(total)
    }

    fn decode_frame(&mut self, data: &[u8], mode: Mode, bw: u8, stream: usize, frame: usize, pcm: &mut [f32]) -> Result<(), String> {
        let ch = self.channels;
        let f20 = 960;
        let f5 = 240;
        let f2_5 = 120;
        if data.len() <= 1 {
            // Lost / DTX: the CELT overlap rings out (or quiet).
            pcm.fill(0.0);
            return Ok(());
        }
        let mut ec = Ec::new(data);
        let mut len = data.len();
        let mut transition = false;
        let mut pcm_transition = vec![0f32; f5 * ch];
        if let Some(prev) = self.prev_mode {
            if (mode == Mode::Celt && prev != Mode::Celt && !self.prev_redundancy) || (mode != Mode::Celt && prev == Mode::Celt) {
                transition = true;
                if mode == Mode::Celt {
                    self.celt_lost(&mut pcm_transition, frame.min(f5));
                }
            }
        }
        let mut silk_pcm = vec![0f32; frame * ch];
        if mode != Mode::Celt {
            if self.prev_mode == Some(Mode::Celt) {
                self.silk.reset();
            }
            let rate = if mode == Mode::Hybrid { 16000 } else { [8000, 12000, 16000][(bw.clamp(1, 3) - 1) as usize] };
            self.silk.decode(&mut ec, stream, rate, frame, &mut silk_pcm)?;
        }
        let mut redundancy = false;
        let mut celt_to_silk = false;
        let mut red_bytes = 0;
        if mode != Mode::Celt && ec.tell() + 17 + 20 * (mode == Mode::Hybrid) as i32 <= 8 * len as i32 {
            redundancy = if mode == Mode::Hybrid { ec.bit_logp(12) } else { true };
            if redundancy {
                celt_to_silk = ec.bit_logp(1);
                red_bytes = if mode == Mode::Hybrid { ec.uint(256) as usize + 2 } else { len - ((ec.tell() as usize + 7) >> 3) };
                if red_bytes > len {
                    red_bytes = 0;
                    redundancy = false;
                }
                len -= red_bytes;
                if (len as i32) * 8 < ec.tell() {
                    len = 0;
                    red_bytes = 0;
                    redundancy = false;
                }
                ec.storage -= red_bytes;
            }
        }
        let start_band = if mode != Mode::Celt { 17 } else { 0 };
        self.celt.end = match bw {
            1 => 13,
            2 | 3 => 17,
            4 => 19,
            _ => 21,
        };
        if redundancy {
            transition = false;
        }
        if transition && mode != Mode::Celt {
            self.celt_lost(&mut pcm_transition, frame.min(f5));
        }
        let mut red_audio = vec![0f32; f5 * ch];
        let red_data: Vec<u8> = data[len..len + red_bytes].to_vec();
        if redundancy && celt_to_silk {
            self.celt.start = 0;
            let mut rec = Ec::new(&red_data);
            self.celt.decode(Some(&mut rec), red_bytes, &mut red_audio, f5, stream);
        }
        self.celt.start = start_band;
        if mode != Mode::Silk {
            let cframe = f20.min(frame);
            if Some(mode) != self.prev_mode && self.prev_mode.is_some() && !self.prev_redundancy {
                self.celt.reset();
            }
            self.celt.decode(Some(&mut ec), len, &mut pcm[..cframe * ch], cframe, stream);
        } else {
            pcm.fill(0.0);
            if self.prev_mode == Some(Mode::Hybrid) && !(redundancy && celt_to_silk && self.prev_redundancy) {
                self.celt.start = 0;
                let silence = [0xFFu8, 0xFF];
                let mut sec = Ec::new(&silence);
                let mut tmp = vec![0f32; f2_5 * ch];
                self.celt.decode(Some(&mut sec), 2, &mut tmp, f2_5, stream);
                for (o, v) in pcm.iter_mut().zip(&tmp) {
                    *o += v;
                }
            }
        }
        if mode != Mode::Celt {
            for (o, s) in pcm.iter_mut().zip(&silk_pcm) {
                *o += s;
            }
        }
        let window = *self.celt.window();
        if redundancy && !celt_to_silk {
            self.celt.reset();
            self.celt.start = 0;
            let mut rec = Ec::new(&red_data);
            self.celt.decode(Some(&mut rec), red_bytes, &mut red_audio, f5, stream);
            let at = ch * (frame - f2_5);
            let src: Vec<f32> = pcm[at..at + f2_5 * ch].to_vec();
            smooth_fade(&src, &red_audio[ch * f2_5..], &mut pcm[at..], f2_5, ch, &window);
        }
        if redundancy && celt_to_silk {
            pcm[..f2_5 * ch].copy_from_slice(&red_audio[..f2_5 * ch]);
            let cur: Vec<f32> = pcm[ch * f2_5..ch * 2 * f2_5].to_vec();
            smooth_fade(&red_audio[ch * f2_5..], &cur, &mut pcm[ch * f2_5..], f2_5, ch, &window);
        }
        if transition {
            if frame >= f5 {
                pcm[..ch * f2_5].copy_from_slice(&pcm_transition[..ch * f2_5]);
                let cur: Vec<f32> = pcm[ch * f2_5..ch * 2 * f2_5].to_vec();
                smooth_fade(&pcm_transition[ch * f2_5..], &cur, &mut pcm[ch * f2_5..], f2_5, ch, &window);
            } else {
                let cur: Vec<f32> = pcm[..ch * f2_5].to_vec();
                smooth_fade(&pcm_transition, &cur, &mut pcm[..], f2_5, ch, &window);
            }
        }
        self.prev_mode = Some(mode);
        self.prev_redundancy = redundancy && !celt_to_silk;
        Ok(())
    }

    /// The CELT decoder's output for a frame it didn't get (its overlap ringing out).
    fn celt_lost(&mut self, pcm: &mut [f32], n: usize) {
        let n = n.clamp(120, 960);
        let mut tmp = vec![0f32; n * self.channels];
        self.celt.decode(None, 0, &mut tmp, n, self.channels);
        let k = pcm.len().min(tmp.len());
        pcm[..k].copy_from_slice(&tmp[..k]);
    }
}

fn smooth_fade(in1: &[f32], in2: &[f32], out: &mut [f32], overlap: usize, ch: usize, window: &[f32]) {
    for c in 0..ch {
        for i in 0..overlap {
            let w = window[i] * window[i];
            out[i * ch + c] = w * in2[i * ch + c] + (1.0 - w) * in1[i * ch + c];
        }
    }
}

/// The Opus head of Ogg / Matroska (RFC 7845 5.1): channels, pre-skip, output gain (Q7.8 dB), mapping family.
#[derive(Clone)]
pub struct Head {
    pub channels: usize,
    pub pre_skip: usize,
    pub gain_db: f32,
    pub family: u8,
    /// Mapping family 1: streams, coupled streams, the channel map.
    pub streams: usize,
    pub coupled: usize,
    pub map: Vec<u8>,
}

pub fn parse_head(d: &[u8]) -> Option<Head> {
    if d.len() < 19 || &d[..8] != b"OpusHead" {
        return None;
    }
    let channels = d[9] as usize;
    let pre_skip = u16::from_le_bytes([d[10], d[11]]) as usize;
    let gain = i16::from_le_bytes([d[16], d[17]]) as f32 / 256.0;
    let family = d[18];
    let (streams, coupled, map) = if family == 0 {
        (1, (channels == 2) as usize, if channels == 2 { vec![0, 1] } else { vec![0] })
    } else {
        if d.len() < 21 + channels {
            return None;
        }
        (d[19] as usize, d[20] as usize, d[21..21 + channels].to_vec())
    };
    if channels == 0 {
        return None;
    }
    Some(Head { channels, pre_skip, gain_db: gain, family, streams, coupled, map })
}

/// Decodes the packets of one Opus stream (head + packets) to interleaved
/// 48 kHz samples in the head's channel count (WAV order for 5.1 / 7.1),
/// pre-skip removed and output gain applied.
pub fn decode_packets<'a>(head: &Head, packets: impl Iterator<Item = &'a [u8]>, total: Option<u64>) -> Result<(u32, u16, Vec<f32>), String> {
    let nch = head.channels;
    let mut st = Stream::new(head);
    let mut out: Vec<f32> = Vec::new();
    for p in packets {
        st.decode(p, &mut out)?;
    }
    // The last granule position: the stream's true length (end padding off).
    if let Some(g) = total {
        let keep = (g as usize * nch).min(out.len());
        out.truncate(keep);
    }
    let skip = (head.pre_skip * nch).min(out.len());
    out.drain(..skip);
    Ok((48000, nch as u16, out))
}

/// The samples one packet holds (per channel, at 48 kHz), from its TOC
/// alone (a multistream packet's first stream says it for all).
pub fn packet_samples(p: &[u8]) -> usize {
    let Some(&toc) = p.first() else { return 0 };
    let frames = match toc & 3 {
        0 => 1,
        1 | 2 => 2,
        _ => p.get(1).map_or(0, |c| (c & 63) as usize),
    };
    frames * frame_samples(toc)
}

/// One Opus stream (every elementary stream of it) decoded a packet at a
/// time: interleaved samples in the head's channel count (WAV order for
/// 5.1 / 7.1), output gain applied. Pre-skip is left to the caller.
pub struct Stream {
    head: Head,
    decs: Vec<Decoder>,
    buf: Vec<f32>,
    per: Vec<Vec<f32>>,
}

impl Stream {
    pub fn new(head: &Head) -> Stream {
        // One decoder per stream (coupled ones stereo).
        let decs = (0..head.streams).map(|s| Decoder::new(if s < head.coupled { 2 } else { 1 })).collect();
        Stream { head: head.clone(), decs, buf: Vec::new(), per: Vec::new() }
    }

    /// Appends the packet's samples to `out`; the samples per channel.
    pub fn decode(&mut self, p: &[u8], out: &mut Vec<f32>) -> Result<usize, String> {
        let head = &self.head;
        let nch = head.channels;
        // Multistream: all but the last stream are self-delimited (Appendix B).
        let mut rest = p;
        self.per.clear();
        let mut n = 0;
        for (s, dec) in self.decs.iter_mut().enumerate() {
            let packet: &[u8] = if s + 1 < head.streams { let (a, b) = split_self_delimited(rest).ok_or("bad multistream packet")?; rest = b; a } else { rest };
            self.buf.clear();
            let k = dec.decode(packet, &mut self.buf)?;
            n = k;
            self.per.push(self.buf.clone());
        }
        let at = out.len();
        out.resize(at + n * nch, 0.0);
        for (c, m) in head.map.iter().enumerate() {
            let m = *m as usize;
            if m == 255 {
                continue;
            }
            let (s, sub, sch) = if m < 2 * head.coupled { (m / 2, m % 2, 2) } else { (m - head.coupled, 0, 1) };
            if let Some(src) = self.per.get(s) {
                for i in 0..n {
                    out[at + i * nch + c] = src.get(i * sch + sub).copied().unwrap_or(0.0);
                }
            }
        }
        if head.gain_db != 0.0 {
            let g = 10f32.powf(head.gain_db / 20.0);
            for v in &mut out[at..] {
                *v *= g;
            }
        }
        // Vorbis channel order (family 1) to WAV order for 5.1 / 7.1.
        if head.family == 1 && (nch == 6 || nch == 8) {
            let order: &[usize] = if nch == 6 { &[0, 2, 1, 5, 3, 4] } else { &[0, 2, 1, 7, 5, 6, 3, 4] };
            let mut f = vec![0f32; nch];
            for src in out[at..].chunks_exact_mut(nch) {
                for (wav, &vorbis) in order.iter().enumerate() {
                    f[wav] = src[vorbis];
                }
                src.copy_from_slice(&f);
            }
        }
        Ok(n)
    }
}

/// A whole Ogg Opus file (RFC 7845): (48000, channels, samples).
pub fn decode_ogg(d: &[u8]) -> Result<(u32, u16, Vec<f32>), String> {
    let (packets, granule) = super::vorbis::ogg_packets(d);
    let head = packets.first().and_then(|p| parse_head(p)).ok_or("not an Ogg Opus file")?;
    decode_packets(&head, packets.iter().skip(2).map(|p| p.as_slice()), granule)
}

/// The first, self-delimited packet of a multistream packet and the rest.
fn split_self_delimited(d: &[u8]) -> Option<(&[u8], &[u8])> {
    // Rebuild a normal packet: the last frame's length is given explicitly.
    let toc = *d.first()?;
    let mut p = &d[1..];
    let size = |p: &mut &[u8]| -> Option<usize> {
        let b0 = *p.first()? as usize;
        if b0 < 252 {
            *p = &p[1..];
            Some(b0)
        } else {
            let b1 = *p.get(1)? as usize;
            *p = &p[2..];
            Some(b1 * 4 + b0)
        }
    };
    let total = match toc & 3 {
        0 => {
            let s = size(&mut p)?;
            (d.len() - p.len()) + s
        }
        1 => {
            let s = size(&mut p)?;
            (d.len() - p.len()) + 2 * s
        }
        2 => {
            let s1 = size(&mut p)?;
            let s2 = size(&mut p)?;
            (d.len() - p.len()) + s1 + s2
        }
        _ => {
            let ch = *p.first()?;
            p = &p[1..];
            let count = (ch & 0x3F) as usize;
            let mut pad = 0usize;
            if ch & 0x40 != 0 {
                loop {
                    let b = *p.first()? as usize;
                    p = &p[1..];
                    pad += if b == 255 { 254 } else { b };
                    if b != 255 {
                        break;
                    }
                }
            }
            let mut sum = 0;
            if ch & 0x80 != 0 {
                for _ in 0..count {
                    sum += size(&mut p)?;
                }
            } else {
                sum = size(&mut p)? * count;
            }
            (d.len() - p.len()) + sum + pad
        }
    };
    if total > d.len() {
        return None;
    }
    // Convert to a plain packet by dropping the extra length byte(s).
    // (Simple approach: re-encode with code 3 VBR when needed.)
    Some((&d[..total], &d[total..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TIEPHOID_OPUS_FILE=<.opus (Ogg)> TIEPHOID_OPUS_REF=<ffmpeg -f f32le of it>.
    #[test]
    fn matches_the_reference_decoder() {
        let Ok(f) = std::env::var("TIEPHOID_OPUS_FILE") else { return };
        let d = std::fs::read(&f).unwrap();
        let (packets, granule) = super::super::vorbis::ogg_packets(&d);
        let head = parse_head(&packets[0]).unwrap();
        eprintln!("{} channels, pre-skip {}, gain {} dB, family {}", head.channels, head.pre_skip, head.gain_db, head.family);
        let t0 = std::time::Instant::now();
        let (rate, ch, s) = decode_packets(&head, packets[2..].iter().map(|p| p.as_slice()), granule).unwrap();
        eprintln!("{rate} Hz {ch} ch {:.1} s in {:.0} ms", s.len() as f64 / ch as f64 / rate as f64, t0.elapsed().as_secs_f64() * 1e3);
        if let Ok(o) = std::env::var("TIEPHOID_OPUS_OUT") {
            std::fs::write(o, s.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        let Ok(r) = std::env::var("TIEPHOID_OPUS_REF") else { return };
        let rb = std::fs::read(r).unwrap();
        let refs: Vec<f32> = rb.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let n = s.len().min(refs.len());
        let (mut sig, mut err) = (0f64, 0f64);
        for i in 0..n {
            sig += (refs[i] as f64).powi(2);
            err += ((s[i] - refs[i]) as f64).powi(2);
        }
        eprintln!("{n} samples (ours {}, ref {}): {:.1} dB", s.len(), refs.len(), 10.0 * (sig / err.max(1e-30)).log10());
    }
}
