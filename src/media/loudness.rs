//! Programme loudness (ITU-R BS.1770-4 / EBU R 128), written from the spec.
//!
//! K-weighting (a high shelf for the head, then a high-pass), mean square per
//! 400 ms block with 75% overlap, then the two gates: blocks under -70 LUFS
//! are ignored, then blocks more than 10 LU under the average of the rest.
//! The filters are designed for any sample rate from the spec's analogue
//! prototypes; at 48 kHz they give the spec's coefficients.

/// One second-order filter section (direct form I).
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(b: [f64; 3], a0: f64, a1: f64, a2: f64) -> Biquad {
        Biquad { b: [b[0] / a0, b[1] / a0, b[2] / a0], a: [a1 / a0, a2 / a0], x: [0.0; 2], y: [0.0; 2] }
    }
    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

/// The two K-weighting stages for `rate` (bilinear transform of the spec's
/// analogue prototypes; exactly the spec's tables at 48 kHz).
fn k_filter(rate: f64) -> [Biquad; 2] {
    // Stage 1: high shelf, +4 dB above ~1.7 kHz.
    let (g, q, fc) = (3.999_843_853_973_347, 0.707_175_236_955_419_6, 1_681.974_450_955_533);
    let k = (std::f64::consts::PI * fc / rate).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let shelf = Biquad::new([vh + vb * k / q + k * k, 2.0 * (k * k - vh), vh - vb * k / q + k * k], 1.0 + k / q + k * k, 2.0 * (k * k - 1.0), 1.0 - k / q + k * k);
    // Stage 2: high-pass at ~38 Hz (numerator 1, -2, 1 as in the spec).
    let (q, fc) = (0.500_327_037_323_877_3, 38.135_470_876_024_44);
    let k = (std::f64::consts::PI * fc / rate).tan();
    let a0 = 1.0 + k / q + k * k;
    let mut hp = Biquad::new([1.0, -2.0, 1.0], 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0);
    hp.b = [1.0, -2.0, 1.0];
    [shelf, hp]
}

/// Frames in one 100 ms step (a gating block is four).
pub fn step_frames(rate: u32) -> usize {
    (rate.max(1) as f64 * 0.1).round().max(1.0) as usize
}

/// K-weighted energy of stereo frames summed per 100 ms step, from step
/// `s0` on: what `integrated` measures, found once with a sound's overview
/// so a clip's loudness needs no decoding (`from_steps`).
pub struct KSum {
    /// Per channel: both K-weighting stages in single precision (transposed
    /// direct form II: b0..b2, a1, a2, then the two state values).
    f: [[[f32; 7]; 2]; 2],
    step: usize,
    pub s0: usize,
    pub sums: Vec<f64>,
}

impl KSum {
    pub fn new(rate: u32, s0: usize) -> KSum {
        let k = k_filter(rate.max(1) as f64);
        let one = |q: &Biquad| [q.b[0] as f32, q.b[1] as f32, q.b[2] as f32, q.a[0] as f32, q.a[1] as f32, 0.0, 0.0];
        let ch = [one(&k[0]), one(&k[1])];
        KSum { f: [ch, ch], step: step_frames(rate), s0, sums: Vec::new() }
    }

    /// Interleaved stereo frames `d`, the first being frame `f0`.
    pub fn add_block(&mut self, f0: i64, d: &[i16]) {
        let fr = d.as_chunks::<2>().0;
        let mut f = self.f;
        let mut i = 0;
        while i < fr.len() {
            // Up to the end of this step (or to frame 0, before the stream).
            let at = f0 + i as i64;
            let (end, slot) = if at < 0 {
                (((i as i64 - at) as usize).min(fr.len()), None)
            } else {
                let s = at as usize / self.step;
                ((i + self.step - at as usize % self.step).min(fr.len()), s.checked_sub(self.s0))
            };
            let mut e = 0f64;
            for x in &fr[i..end] {
                let mut sum = 0f32;
                for (fl, x) in f.iter_mut().zip([x[0], x[1]]) {
                    let mut v = x as f32 / 32768.0;
                    for q in fl.iter_mut() {
                        let y = q[0] * v + q[5];
                        q[5] = q[1] * v - q[3] * y + q[6];
                        q[6] = q[2] * v - q[4] * y;
                        v = y;
                    }
                    sum += v * v;
                }
                e += sum as f64;
            }
            if let Some(s) = slot {
                if self.sums.len() <= s {
                    self.sums.resize(s + 1, 0.0);
                }
                self.sums[s] += e;
            }
            i = end;
        }
        self.f = f;
    }
}

/// Integrated loudness from mean squares per 100 ms step (four or more, as
/// `integrated` makes them). None when it's all under the -70 LUFS gate.
pub fn from_steps(steps: &[f64]) -> Option<f64> {
    let blocks: Vec<f64> = steps.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
    let lufs = |z: f64| -0.691 + 10.0 * z.max(1e-20).log10();
    let above: Vec<f64> = blocks.iter().copied().filter(|&z| lufs(z) > -70.0).collect();
    if above.is_empty() {
        return None;
    }
    let rel = lufs(above.iter().sum::<f64>() / above.len() as f64) - 10.0;
    let gated: Vec<f64> = above.into_iter().filter(|&z| lufs(z) > rel).collect();
    if gated.is_empty() {
        return None;
    }
    Some(lufs(gated.iter().sum::<f64>() / gated.len() as f64))
}

/// Integrated loudness (LUFS) of interleaved stereo i16 frames, read in
/// pieces by `read(from_frame, out)`, over `frames` frames at `rate`.
/// None when everything is under the -70 LUFS gate (silence).
pub fn integrated(rate: u32, frames: usize, read: &mut dyn FnMut(i64, &mut [i16])) -> Option<f64> {
    let rate_f = rate.max(1) as f64;
    let mut f = [k_filter(rate_f), k_filter(rate_f)];
    // Mean square per 100 ms step; a block is four steps.
    let step = (rate_f * 0.1).round().max(1.0) as usize;
    let mut steps: Vec<f64> = Vec::with_capacity(frames / step + 1);
    let mut buf = vec![0i16; 4096 * 2];
    let (mut acc, mut n_in_step) = (0f64, 0usize);
    let mut pos = 0usize;
    while pos < frames {
        let n = (frames - pos).min(4096);
        read(pos as i64, &mut buf[..n * 2]);
        for i in 0..n {
            for (ch, fl) in f.iter_mut().enumerate() {
                let x = buf[i * 2 + ch] as f64 / 32768.0;
                let s1 = fl[0].run(x);
                let y = fl[1].run(s1);
                acc += y * y;
            }
            n_in_step += 1;
            if n_in_step == step {
                steps.push(acc / step as f64);
                acc = 0.0;
                n_in_step = 0;
            }
        }
        pos += n;
    }
    if steps.len() < 4 {
        // Shorter than one block: measure what there is as one block.
        let total = steps.iter().sum::<f64>() * step as f64 + acc;
        let z = total / (pos.max(1)) as f64;
        let l = -0.691 + 10.0 * z.max(1e-20).log10();
        return (l > -70.0).then_some(l);
    }
    from_steps(&steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, secs: f64, hz: f64, dbfs: f64, both: bool) -> Vec<i16> {
        let n = (rate as f64 * secs) as usize;
        let amp = 10f64.powf(dbfs / 20.0) * 32767.0;
        let mut v = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s = (amp * (2.0 * std::f64::consts::PI * hz * i as f64 / rate as f64).sin()).round() as i16;
            v.push(s);
            v.push(if both { s } else { 0 });
        }
        v
    }

    fn measure(rate: u32, d: &[i16]) -> Option<f64> {
        integrated(rate, d.len() / 2, &mut |from, out| {
            for (i, o) in out.iter_mut().enumerate() {
                *o = d.get(from as usize * 2 + i).copied().unwrap_or(0);
            }
        })
    }

    #[test]
    fn spec_coefficients_at_48k() {
        let [s, h] = k_filter(48_000.0);
        // ITU-R BS.1770-4, table 1 and 2.
        let close = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(close(s.b[0], 1.535_124_859_586_97) && close(s.b[1], -2.691_696_189_406_38) && close(s.b[2], 1.198_392_810_852_85));
        assert!(close(s.a[0], -1.690_659_293_182_41) && close(s.a[1], 0.732_480_774_215_85));
        assert!(close(h.a[0], -1.990_047_454_833_98) && close(h.a[1], 0.990_072_250_366_21));
    }

    #[test]
    fn sine_levels_match_the_spec() {
        for rate in [44_100, 48_000] {
            // A full-scale 1 kHz sine on one channel reads -3.01 LUFS (the spec's check).
            let l = measure(rate, &sine(rate, 5.0, 997.0, 0.0, false)).unwrap();
            assert!((l + 3.01).abs() < 0.05, "{rate}: {l}");
            // -20 dBFS on both channels: -20 LUFS.
            let l = measure(rate, &sine(rate, 5.0, 997.0, -20.0, true)).unwrap();
            assert!((l + 20.0).abs() < 0.05, "{rate}: {l}");
        }
        // Silence: nothing to measure.
        assert!(measure(48_000, &vec![0; 48_000 * 2 * 3]).is_none());
        // The relative gate ignores the quiet half: loud part alone decides.
        let mut d = sine(48_000, 5.0, 997.0, -20.0, true);
        d.extend(sine(48_000, 5.0, 997.0, -45.0, true));
        let l = measure(48_000, &d).unwrap();
        // (the blocks straddling the change count a little: -20.13 here)
        assert!((l + 20.0).abs() < 0.2, "{l}");
    }
}
