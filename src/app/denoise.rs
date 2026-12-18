// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Noise reduction for voices: the clip's steady background (fans, hiss,
//! room tone) is measured once over the whole clip (the quiet floor of each
//! frequency band), then each moment's spectrum is turned down where it is
//! no louder than that floor. Short-time Fourier transform with 75% overlap;
//! it works on a window with extra sound on both sides, so nothing is
//! delayed and any spot can be played on its own (seeking, export).

use std::sync::OnceLock;

/// Transform size (21 ms at 48 kHz) and step.
pub const N: usize = 1024;
const HOP: usize = N / 4;
/// Extra frames read on each side of what is wanted.
pub const PAD: usize = N;
const BINS: usize = N / 2 + 1;

struct Tables {
    /// sqrt(Hann): analysis and synthesis windows (their product is a Hann).
    win: Vec<f32>,
    /// Twiddles e^(-2 pi i k / N), k < N / 2.
    tw: Vec<(f32, f32)>,
    rev: Vec<u32>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let win = (0..N).map(|i| (0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).sqrt()).collect();
        let tw = (0..N / 2).map(|k| {
            let a = -std::f64::consts::TAU * k as f64 / N as f64;
            (a.cos() as f32, a.sin() as f32)
        });
        let bits = N.trailing_zeros();
        let rev = (0..N as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        Tables { win, tw: tw.collect(), rev }
    })
}

/// In-place radix-2 FFT of size N (forward).
fn fft(re: &mut [f32], im: &mut [f32]) {
    let t = tables();
    for i in 0..N {
        let j = t.rev[i] as usize;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= N {
        let step = N / len;
        for start in (0..N).step_by(len) {
            for k in 0..len / 2 {
                let (c, s) = t.tw[k * step];
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

/// Power spectrum of one windowed frame of `x` (N samples).
fn power(x: &[f32]) -> Vec<f32> {
    let t = tables();
    let mut re: Vec<f32> = x.iter().zip(&t.win).map(|(v, w)| v * w).collect();
    let mut im = vec![0f32; N];
    fft(&mut re, &mut im);
    (0..BINS).map(|k| re[k] * re[k] + im[k] * im[k]).collect()
}

/// The background noise of a sound (mono frames handed in from across the
/// clip): for each band, a low percentile of its power over the frames.
pub fn profile(frames: &[Vec<f32>]) -> Vec<f32> {
    if frames.is_empty() {
        return vec![0.0; BINS];
    }
    let spectra: Vec<Vec<f32>> = frames.iter().filter(|f| f.len() >= N).map(|f| power(&f[..N])).collect();
    (0..BINS)
        .map(|k| {
            let mut v: Vec<f32> = spectra.iter().map(|s| s[k]).collect();
            v.sort_by(|a, b| a.total_cmp(b));
            // The quietest fifth is background, not speech; a band's noise
            // power swings a lot frame to frame, so its average is about three
            // times that (an exponential spread: the fifth sits near 0.22 of the mean).
            v.get(v.len() / 5).copied().unwrap_or(0.0) * 3.0
        })
        .collect()
}

/// Turns the noise down in `ext` (interleaved stereo; PAD frames of extra
/// sound before and after the `out.len() / 2` frames wanted) into `out`.
/// `strength` 0..1: how far the noise goes down (6 to 24 dB) and how eagerly.
pub fn reduce(ext: &[f32], noise: &[f32], strength: f32, out: &mut [f32]) {
    let t = tables();
    let n = out.len() / 2;
    let len = ext.len() / 2;
    if len < n + 2 * PAD || noise.len() != BINS {
        out.copy_from_slice(&ext[PAD * 2..PAD * 2 + n * 2]);
        return;
    }
    let st = strength.clamp(0.0, 1.0);
    let over = 1.0 + 1.5 * st;
    let floor = 10f32.powf((-6.0 - 18.0 * st) / 20.0);
    let mut re = vec![0f32; N];
    let mut im = vec![0f32; N];
    let mut g = vec![0f32; BINS];
    let mut y = vec![0f32; len];
    for ch in 0..2 {
        y.iter_mut().for_each(|v| *v = 0.0);
        // Frames that touch the wanted part.
        let mut s = 0;
        while s + N <= len {
            if s + N > PAD && s < PAD + n {
                for i in 0..N {
                    re[i] = ext[(s + i) * 2 + ch] * t.win[i];
                    im[i] = 0.0;
                }
                fft(&mut re, &mut im);
                for k in 0..BINS {
                    let p = re[k] * re[k] + im[k] * im[k];
                    g[k] = (1.0 - over * noise[k] / (p + 1e-12)).max(floor);
                }
                // Smoothed across neighbouring bands (less "musical" noise).
                let mut prev = g[0];
                for k in 0..BINS {
                    let next = g[(k + 1).min(BINS - 1)];
                    let cur = g[k];
                    g[k] = (prev + 2.0 * cur + next) * 0.25;
                    prev = cur;
                }
                for k in 0..N {
                    let gk = g[if k < BINS { k } else { N - k }];
                    re[k] *= gk;
                    im[k] *= gk;
                }
                // Inverse: conjugate, forward transform, conjugate, scale.
                im.iter_mut().for_each(|v| *v = -*v);
                fft(&mut re, &mut im);
                for i in 0..N {
                    y[s + i] += re[i] / N as f32 * t.win[i];
                }
            }
            s += HOP;
        }
        // sqrt(Hann)^2 = Hann, which adds up to 2 at a quarter step.
        for i in 0..n {
            out[i * 2 + ch] = y[PAD + i] * 0.5;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: &mut u64) -> f32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed % 2001) as f32 / 1000.0 - 1.0
    }

    /// With no noise profile (silence) the sound comes back as it was; with
    /// a hiss profile, a steady hiss drops while a loud tone stays.
    #[test]
    fn hiss_goes_down_and_the_voice_stays() {
        let n = 2048;
        let len = n + 2 * PAD;
        let mut seed = 0x1234_5678u64;
        let tone = |i: usize| 0.5 * (std::f32::consts::TAU * 440.0 * i as f32 / 48000.0).sin();
        let mut ext = vec![0f32; len * 2];
        for i in 0..len {
            let v = tone(i);
            ext[i * 2] = v;
            ext[i * 2 + 1] = v;
        }
        // Silence profile: the tone passes through unchanged (apart from rounding).
        let mut out = vec![0f32; n * 2];
        reduce(&ext, &vec![0.0; BINS], 0.5, &mut out);
        let err = (0..n).map(|i| (out[i * 2] - tone(PAD + i)).abs()).fold(0f32, f32::max);
        assert!(err < 1e-3, "untouched without noise: {err}");
        // Hiss only, profiled from itself: most of it goes.
        let hiss: Vec<f32> = (0..len * 2).map(|_| 0.05 * noise(&mut seed)).collect();
        let frames: Vec<Vec<f32>> = (0..20).map(|k| (0..N).map(|i| hiss[((k * 100 + i) % len) * 2]).collect()).collect();
        let prof = profile(&frames);
        reduce(&hiss, &prof, 1.0, &mut out);
        let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt();
        let before = rms(&hiss[PAD * 2..PAD * 2 + n * 2]);
        let after = rms(&out);
        assert!(after < before * 0.3, "hiss down: {before} -> {after}");
        // The tone with that hiss: the tone stays (within 1 dB).
        let mixed: Vec<f32> = ext.iter().zip(&hiss).map(|(a, b)| a + b).collect();
        reduce(&mixed, &prof, 1.0, &mut out);
        let t_rms = rms(&ext[PAD * 2..PAD * 2 + n * 2]);
        let o_rms = rms(&out);
        assert!((o_rms / t_rms - 1.0).abs() < 0.12, "tone kept: {t_rms} -> {o_rms}");
    }
}
