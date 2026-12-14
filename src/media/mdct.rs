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

/// In-place iterative radix-2 FFT with precomputed twiddles and bit reversal.
struct Fft {
    n: usize,
    rev: Vec<usize>,
    /// Each stage's twiddles in the order its butterflies use them (stage
    /// of length `len` at [len/2 - 1 .. len - 1]; the first stage's are 1).
    tw: Vec<C>,
}

impl Fft {
    fn new(n: usize) -> Self {
        assert!(n.is_power_of_two());
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| if bits == 0 { 0 } else { i.reverse_bits() >> (usize::BITS - bits) }).collect();
        let mut tw = Vec::with_capacity(n);
        let mut len = 2;
        while len <= n {
            for k in 0..len / 2 {
                let a = -2.0 * PI * k as f64 / len as f64;
                tw.push(C { re: a.cos(), im: a.sin() });
            }
            len <<= 1;
        }
        Fft { n, rev, tw }
    }

    fn run(&self, x: &mut [C]) {
        let n = self.n;
        for i in 0..n {
            let j = self.rev[i];
            if j > i {
                x.swap(i, j);
            }
        }
        let x = &mut x[..n];
        // Length 2: the twiddle is 1.
        for p in x.as_chunks_mut::<2>().0 {
            let (a, b) = (p[0], p[1]);
            p[0] = C { re: a.re + b.re, im: a.im + b.im };
            p[1] = C { re: a.re - b.re, im: a.im - b.im };
        }
        let mut len = 4;
        while len <= n {
            let half = len / 2;
            let tw = &self.tw[half - 1..len - 1];
            for block in x.chunks_exact_mut(len) {
                let (lo, hi) = block.split_at_mut(half);
                for ((a, b), w) in lo.iter_mut().zip(hi.iter_mut()).zip(tw) {
                    let t = b.mul(*w);
                    let u = *a;
                    *a = C { re: u.re + t.re, im: u.im + t.im };
                    *b = C { re: u.re - t.re, im: u.im - t.im };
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
    buf: Vec<C>,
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
        Imdct { n, fft: Fft::new(q), pre, post, buf: vec![C::default(); q], u: vec![0.0; m] }
    }

    /// The (unscaled) DCT-IV of `x` (length n/2) into `self.u`.
    fn dct4(&mut self, x: impl Fn(usize) -> f64) {
        let m = self.n / 2;
        let q = m / 2;
        for p in 0..q {
            let v = C { re: x(2 * p), im: x(m - 1 - 2 * p) };
            self.buf[p] = v.mul(self.pre[p]);
        }
        self.fft.run(&mut self.buf);
        for k in 0..q {
            let s = self.buf[k].mul(self.post[k]);
            self.u[2 * k] = s.re;
            self.u[m - 1 - 2 * k] = -s.im;
        }
    }

    /// `input.len() == n/2`, `out.len() == n`.
    pub fn run(&mut self, input: &[f32], out: &mut [f32]) {
        let m = self.n / 2;
        self.dct4(|i| input[i] as f64);
        // Unfold DCT-IV into the 2M-point IMDCT output.
        let scale = 2.0 / self.n as f64;
        let (h, u) = (m / 2, &self.u);
        for i in 0..h {
            out[i] = (u[i + h] * scale) as f32;
        }
        for i in h..3 * h {
            out[i] = (-u[3 * h - 1 - i] * scale) as f32;
        }
        for i in 3 * h..2 * m {
            out[i] = (-u[i - 3 * h] * scale) as f32;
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
        self.inner.dct4(|i| v[i]);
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
