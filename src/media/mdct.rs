// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Fast IMDCT via DCT-IV via an N/4-point complex FFT. Used by the AAC
//! filterbank (N = 2048 long, 256 short).

use std::f64::consts::PI;

#[derive(Clone, Copy, Default)]
struct C {
    re: f64,
    im: f64,
}

impl C {
    #[inline]
    fn mul(self, o: C) -> C {
        C { re: self.re * o.re - self.im * o.im, im: self.re * o.im + self.im * o.re }
    }
}

/// In-place iterative radix-2 FFT on split real / imaginary arrays (so each
/// stage's butterflies run as plain vector arithmetic), with precomputed
/// twiddles. The input is given in bit-reversed order (`rev`).
struct Fft {
    n: usize,
    rev: Vec<usize>,
    /// Each stage's twiddles in the order its butterflies use them (stage
    /// of length `len` at [len/2 - 1 .. len - 1]; the first stages' are not
    /// needed).
    tw_re: Vec<f64>,
    tw_im: Vec<f64>,
    #[cfg(target_arch = "x86_64")]
    avx2: bool,
}

impl Fft {
    fn new(n: usize) -> Self {
        assert!(n.is_power_of_two() && n >= 4);
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let (mut tw_re, mut tw_im) = (Vec::with_capacity(n), Vec::with_capacity(n));
        let mut len = 2;
        while len <= n {
            for k in 0..len / 2 {
                let a = -2.0 * PI * k as f64 / len as f64;
                tw_re.push(a.cos());
                tw_im.push(a.sin());
            }
            len <<= 1;
        }
        #[cfg(target_arch = "x86_64")]
        let avx2 = std::arch::is_x86_feature_detected!("avx2");
        Fft { n, rev, tw_re, tw_im, #[cfg(target_arch = "x86_64")] avx2 }
    }

    fn run(&self, re: &mut [f64], im: &mut [f64]) {
        #[cfg(target_arch = "x86_64")]
        if self.avx2 {
            // SAFETY: the CPU has AVX2 (checked in `new`).
            unsafe { self.stages_avx2(re, im) };
            return;
        }
        self.stages(re, im);
    }

    /// The same code with 4-wide vectors; no FMA, so the results are the same.
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn stages_avx2(&self, re: &mut [f64], im: &mut [f64]) {
        self.stages(re, im);
    }

    #[inline(always)]
    fn stages(&self, re: &mut [f64], im: &mut [f64]) {
        let n = self.n;
        let (re, im) = (&mut re[..n], &mut im[..n]);
        // Lengths 2 and 4 together: their twiddles are 1 and -i.
        for (r, i) in re.as_chunks_mut::<4>().0.iter_mut().zip(im.as_chunks_mut::<4>().0) {
            let (a0r, a0i) = (r[0] + r[1], i[0] + i[1]);
            let (a1r, a1i) = (r[0] - r[1], i[0] - i[1]);
            let (a2r, a2i) = (r[2] + r[3], i[2] + i[3]);
            let (a3r, a3i) = (r[2] - r[3], i[2] - i[3]);
            r[0] = a0r + a2r;
            i[0] = a0i + a2i;
            r[2] = a0r - a2r;
            i[2] = a0i - a2i;
            // a3 * -i = (a3i, -a3r)
            r[1] = a1r + a3i;
            i[1] = a1i - a3r;
            r[3] = a1r - a3i;
            i[3] = a1i + a3r;
        }
        let mut len = 8;
        while len <= n {
            let half = len / 2;
            let (wr, wi) = (&self.tw_re[half - 1..len - 1], &self.tw_im[half - 1..len - 1]);
            for (br, bi) in re.chunks_exact_mut(len).zip(im.chunks_exact_mut(len)) {
                let (lr, hr) = br.split_at_mut(half);
                let (li, hi) = bi.split_at_mut(half);
                let (hr, li, hi, wr, wi) = (&mut hr[..lr.len()], &mut li[..lr.len()], &mut hi[..lr.len()], &wr[..lr.len()], &wi[..lr.len()]);
                for k in 0..lr.len() {
                    let (xr, xi) = (hr[k], hi[k]);
                    let tr = xr * wr[k] - xi * wi[k];
                    let ti = xr * wi[k] + xi * wr[k];
                    let (ur, ui) = (lr[k], li[k]);
                    lr[k] = ur + tr;
                    li[k] = ui + ti;
                    hr[k] = ur - tr;
                    hi[k] = ui - ti;
                }
            }
            len <<= 1;
        }
    }
}

/// IMDCT producing `n` outputs from `n/2` coefficients, scaled by 2/n
/// (the ISO 14496-3 definition).
pub struct Imdct {
    n: usize,
    fft: Fft,
    pre: Vec<C>,
    post: Vec<C>,
    re: Vec<f64>,
    im: Vec<f64>,
    u: Vec<f64>,
}

impl Imdct {
    pub fn new(n: usize) -> Self {
        let m = n / 2; // DCT-IV size
        let q = m / 2; // FFT size
        let pre = (0..q).map(|p| {
            let a = -PI * (p as f64 + 0.25) / m as f64;
            C { re: a.cos(), im: a.sin() }
        }).collect();
        let post = (0..q).map(|k| {
            let a = -PI * k as f64 / m as f64;
            C { re: a.cos(), im: a.sin() }
        }).collect();
        Imdct { n, fft: Fft::new(q), pre, post, re: vec![0.0; q], im: vec![0.0; q], u: vec![0.0; m] }
    }

    /// The (unscaled) DCT-IV of `x` (length n/2) into `self.u`.
    #[inline(always)]
    fn dct4<T: Copy + Into<f64>>(&mut self, x: &[T]) {
        let m = self.n / 2;
        let q = m / 2;
        let x = &x[..m];
        let (re, im) = (&mut self.re[..q], &mut self.im[..q]);
        // x[2p] and x[m - 1 - 2p], twiddled, to the FFT's bit-reversed places
        for (((a, b), w), &j) in x.as_chunks::<2>().0.iter().zip(x.as_rchunks::<2>().1.iter().rev()).zip(&self.pre).zip(&self.fft.rev) {
            let v = C { re: a[0].into(), im: b[1].into() }.mul(*w);
            re[j] = v.re;
            im[j] = v.im;
        }
        self.fft.run(re, im);
        let u = &mut self.u[..m];
        let (lo, hi) = u.split_at_mut(q);
        // u[2k] = re, u[m - 1 - 2k] = -im: even places from the front, odd from the back
        for (k, ((r, i), w)) in self.re.iter().zip(&self.im).zip(&self.post).enumerate() {
            let s = C { re: *r, im: *i }.mul(*w);
            if k < q / 2 {
                lo[2 * k] = s.re;
                hi[q - 1 - 2 * k] = -s.im;
            } else {
                hi[2 * k - q] = s.re;
                lo[m - 1 - 2 * k] = -s.im;
            }
        }
    }

    /// `input.len() == n/2`, `out.len() == n`.
    pub fn run(&mut self, input: &[f32], out: &mut [f32]) {
        #[cfg(target_arch = "x86_64")]
        if self.fft.avx2 {
            // SAFETY: the CPU has AVX2 (checked in `Fft::new`).
            unsafe { self.run_avx2(input, out) };
            return;
        }
        self.run_with(input, out);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn run_avx2(&mut self, input: &[f32], out: &mut [f32]) {
        self.run_with(input, out);
    }

    #[inline(always)]
    fn run_with(&mut self, input: &[f32], out: &mut [f32]) {
        let m = self.n / 2;
        self.dct4(input);
        // Unfold DCT-IV into the 2M-point IMDCT output.
        let scale = 2.0 / self.n as f64;
        let (h, u) = (m / 2, &self.u[..m]);
        let (a, rest) = out[..2 * m].split_at_mut(h);
        let (b, c) = rest.split_at_mut(2 * h);
        for (o, v) in a.iter_mut().zip(&u[h..]) {
            *o = (v * scale) as f32;
        }
        for (o, v) in b.iter_mut().zip(u.iter().rev()) {
            *o = (-v * scale) as f32;
        }
        for (o, v) in c.iter_mut().zip(&u[..h]) {
            *o = (-v * scale) as f32;
        }
    }
}

/// The forward MDCT: `n/2` coefficients from `n` (windowed) samples, with
/// the ISO 14496-3 scaling (2 x the cosine sum), so `Imdct` gives the samples
/// back after windowing and overlap-adding.
pub struct Mdct {
    inner: Imdct,
    v: Vec<f64>,
}

impl Mdct {
    pub fn new(n: usize) -> Self {
        Mdct { inner: Imdct::new(n), v: vec![0.0; n / 2] }
    }

    /// `input.len() == n`, `out.len() == n/2`.
    pub fn run(&mut self, z: &[f32], out: &mut [f32]) {
        let m = self.inner.n / 2;
        let h = m / 2;
        // Fold the 2M samples into M (the transpose of Imdct's unfolding).
        for j in 0..h {
            self.v[j] = -(z[3 * h - 1 - j] as f64) - z[3 * h + j] as f64;
        }
        for j in h..m {
            self.v[j] = z[j - h] as f64 - z[3 * h - 1 - j] as f64;
        }
        let v = std::mem::take(&mut self.v);
        self.inner.dct4(&v);
        self.v = v;
        for (o, u) in out.iter_mut().zip(&self.inner.u) {
            *o = (2.0 * u) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive(x: &[f32]) -> Vec<f64> {
        let m = x.len();
        let n = 2 * m;
        (0..n)
            .map(|i| {
                let mut s = 0.0;
                for (k, v) in x.iter().enumerate() {
                    s += *v as f64 * (PI / m as f64 * (i as f64 + 0.5 + m as f64 / 2.0) * (k as f64 + 0.5)).cos();
                }
                s * 2.0 / n as f64
            })
            .collect()
    }

    /// The forward transform against its definition.
    #[test]
    fn forward_matches_direct_formula() {
        for n in [16usize, 256, 2048] {
            let m = n / 2;
            let z: Vec<f32> = (0..n).map(|i| ((i * 7919 % 113) as f32 - 56.0) / 13.0).collect();
            let mut out = vec![0f32; m];
            Mdct::new(n).run(&z, &mut out);
            let n0 = (m as f64 + 1.0) / 2.0;
            for k in 0..m {
                let r: f64 = (0..n).map(|i| z[i] as f64 * (2.0 * PI / n as f64 * (i as f64 + n0) * (k as f64 + 0.5)).cos()).sum::<f64>() * 2.0;
                assert!((out[k] as f64 - r).abs() < 1e-2 * (1.0 + r.abs()), "n={n} k={k}: {} vs {r}", out[k]);
            }
        }
    }

    #[test]
    fn matches_direct_formula() {
        for n in [16usize, 256, 2048] {
            let x: Vec<f32> = (0..n / 2).map(|i| ((i * 7919 % 113) as f32 - 56.0) / 13.0).collect();
            let mut out = vec![0f32; n];
            Imdct::new(n).run(&x, &mut out);
            let r = naive(&x);
            for i in 0..n {
                assert!((out[i] as f64 - r[i]).abs() < 1e-3, "n={n} i={i}: {} vs {}", out[i], r[i]);
            }
        }
    }
}
