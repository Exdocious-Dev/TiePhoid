// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio repair: mains hum and clicks taken out (next to noise reduction
//! and the de-esser in a clip's audio effects).
//!
//! * Hum: narrow notches on the mains frequency (50 or 60 Hz, found from the
//!   clip) and its overtones; the voice between them stays.
//! * Clicks: a click is a jump the sound around it doesn't explain (a large
//!   second difference, far above the clip's usual), lasting at most a couple
//!   of milliseconds; those samples are drawn in again from their neighbours.

use super::audiofx::Biquad;

/// Overtones notched (the mains frequency times 1..=HUM_HARMONICS).
pub const HUM_HARMONICS: usize = 6;
/// Width of each notch (Hz).
const HUM_WIDTH: f32 = 4.0;
/// The longest click (seconds); anything longer is real sound, left alone.
const CLICK_MAX: f32 = 0.0015;

/// The notches for mains frequency `f`, per channel (L then R).
pub fn hum_filters(f: f32, rate: f32) -> Vec<Biquad> {
    let mut v = Vec::new();
    for _ in 0..2 {
        for h in 1..=HUM_HARMONICS {
            let fh = f * h as f32;
            if fh < rate * 0.45 {
                v.push(Biquad::notch(fh, fh / HUM_WIDTH, rate));
            }
        }
    }
    v
}

/// Runs the notches over interleaved stereo `buf`.
pub fn dehum(q: &mut [Biquad], buf: &mut [f32]) {
    let per = q.len() / 2;
    for (i, x) in buf.iter_mut().enumerate() {
        let ch = i & 1;
        let mut y = *x;
        for b in &mut q[ch * per..(ch + 1) * per] {
            y = b.run(y);
        }
        *x = y;
    }
}

/// The level of frequency `f` in `x` (Goertzel).
fn power(x: &[f32], f: f32, rate: f32) -> f32 {
    let w = std::f32::consts::TAU * f / rate;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0f32, 0f32);
    for v in x {
        let s = v + c * s1 - s2;
        s2 = s1;
        s1 = s;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len().max(1) as f32)
}

/// Which mains hum `mono` has: 50 or 60 (Hz), and how strong it stands out
/// (the hum's overtones over the sound just beside them; over ~4 = clear).
pub fn detect_hum(mono: &[f32], rate: u32) -> (f32, f32) {
    let r = rate as f32;
    let x = &mono[..mono.len().min(rate as usize * 10)];
    let score = |f: f32| {
        let (mut on, mut off) = (0f32, 0f32);
        for h in 1..=4 {
            let fh = f * h as f32;
            on += power(x, fh, r);
            off += 0.5 * (power(x, fh - 7.0, r) + power(x, fh + 7.0, r));
        }
        on / (off + 1e-12)
    };
    let (a, b) = (score(50.0), score(60.0));
    if b > a { (60.0, b) } else { (50.0, a) }
}

/// Click state per channel: the last two samples seen and the usual size
/// of the second difference.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClickState {
    prev: [[f32; 2]; 2],
    env: [f32; 2],
}

/// Takes clicks out of interleaved stereo `buf`. `strength` 0..1: how small
/// a jump still counts as a click.
pub fn declick(st: &mut ClickState, buf: &mut [f32], strength: f32, rate: u32) {
    let n = buf.len() / 2;
    if n == 0 {
        return;
    }
    let thr = 12.0 - 8.0 * strength.clamp(0.0, 1.0);
    let max_len = ((CLICK_MAX * rate as f32) as usize).max(2);
    let rel = (-1.0 / (0.010 * rate as f32)).exp();
    let mut mask = vec![false; n];
    for ch in 0..2 {
        let [mut p1, mut p2] = st.prev[ch];
        let mut env = st.env[ch];
        if env == 0.0 {
            // First buffer: start from its typical second difference.
            let mut d: Vec<f32> = (2..n).map(|i| (buf[i * 2 + ch] - 2.0 * buf[(i - 1) * 2 + ch] + buf[(i - 2) * 2 + ch]).abs()).collect();
            d.sort_by(f32::total_cmp);
            env = d.get(d.len() / 2).copied().unwrap_or(0.0).max(1e-4);
        }
        mask.iter_mut().for_each(|m| *m = false);
        for i in 0..n {
            let x = buf[i * 2 + ch];
            let r = (x - 2.0 * p1 + p2).abs();
            if r > thr * env + 2e-3 {
                mask[i] = true;
            } else {
                env = rel * env + (1.0 - rel) * r;
            }
            p2 = p1;
            p1 = x;
        }
        st.prev[ch] = [p1, p2];
        st.env[ch] = env.max(1e-5);
        // Each run of flagged samples (a sample of margin each side) drawn in
        // as a straight line between the good ones around it.
        let mut i = 0;
        while i < n {
            if !mask[i] {
                i += 1;
                continue;
            }
            let a = i.saturating_sub(1);
            let mut b = i;
            while b < n && (mask[b] || (b + 1 < n && mask[b + 1])) {
                b += 1;
            }
            let b = (b + 1).min(n);
            i = b;
            if b - a > max_len {
                continue;
            }
            let left = if a > 0 { buf[(a - 1) * 2 + ch] } else { buf[a * 2 + ch] };
            let right = if b < n { buf[b * 2 + ch] } else { left };
            let span = (b - a + 1) as f32;
            for k in a..b {
                let t = (k - a + 1) as f32 / span;
                buf[k * 2 + ch] = left + (right - left) * t;
            }
        }
    }
}

impl super::editor::Editor {
    /// The mains hum of audio clip `id` (50 or 60 Hz, how clear), from up to
    /// 10 s of its sound; None while its sound is still being read.
    pub fn hum_of(&self, id: u64) -> Option<(f32, f32)> {
        let c = self.clip(id)?;
        let pcm = self.audio.pcm(c.media, c.stream)?;
        let rate = pcm.rate.max(1);
        let first = (c.in_point * rate as f64).round() as i64;
        let total = ((c.src_span(c.dur).max(0.0) * rate as f64).round().max(0.0) as usize).min(rate as usize * 10);
        let mut buf = vec![0i16; total * 2];
        pcm.read(first, &mut buf);
        let mono: Vec<f32> = buf.chunks(2).map(|f| (f[0] as f32 + f[1] as f32) / 65536.0).collect();
        (mono.len() > rate as usize / 2).then(|| detect_hum(&mono, rate))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn stereo(f: impl Fn(f32) -> f32, secs: f32) -> Vec<f32> {
        (0..(secs * RATE as f32) as usize).flat_map(|i| {
            let v = f(i as f32 / RATE as f32);
            [v, v]
        }).collect()
    }

    fn level(buf: &[f32], f: f32) -> f32 {
        let l: Vec<f32> = buf.iter().step_by(2).copied().collect();
        // The last second (the filters have settled).
        power(&l[l.len() - RATE as usize..], f, RATE as f32).sqrt()
    }

    /// 50 Hz hum (and its third overtone) under a 1 kHz tone: found as 50 Hz,
    /// the hum goes down by far, the tone stays.
    #[test]
    fn hum_goes_and_the_voice_stays() {
        use std::f32::consts::TAU;
        let mut buf = stereo(|t| 0.3 * (TAU * 1000.0 * t).sin() + 0.2 * (TAU * 50.0 * t).sin() + 0.1 * (TAU * 150.0 * t).sin(), 3.0);
        let mono: Vec<f32> = buf.iter().step_by(2).copied().collect();
        let (f, clear) = detect_hum(&mono, RATE);
        assert_eq!(f, 50.0);
        assert!(clear > 4.0, "{clear}");
        let (h0, h3, tone0) = (level(&buf, 50.0), level(&buf, 150.0), level(&buf, 1000.0));
        let mut q = hum_filters(f, RATE as f32);
        for chunk in buf.chunks_mut(1024) {
            dehum(&mut q, chunk);
        }
        assert!(level(&buf, 50.0) < h0 * 0.05, "{} vs {h0}", level(&buf, 50.0));
        assert!(level(&buf, 150.0) < h3 * 0.05);
        assert!((level(&buf, 1000.0) / tone0 - 1.0).abs() < 0.02, "the tone stays");
        // 60 Hz hum is told apart.
        let us: Vec<f32> = (0..RATE as usize * 2).map(|i| 0.2 * (TAU * 60.0 * i as f32 / RATE as f32).sin()).collect();
        assert_eq!(detect_hum(&us, RATE).0, 60.0);
    }

    /// Clicks on a tone come out; the tone alone isn't touched.
    #[test]
    fn clicks_go_and_clean_sound_stays() {
        use std::f32::consts::TAU;
        let clean = stereo(|t| 0.4 * (TAU * 440.0 * t).sin() + 0.1 * (TAU * 3000.0 * t).sin(), 1.0);
        let mut clicked = clean.clone();
        for at in [4_000usize, 17_500, 30_001, 45_000] {
            clicked[at * 2] += 0.7;
            clicked[at * 2 + 1] += 0.7;
            clicked[(at + 1) * 2] -= 0.4;
            clicked[(at + 1) * 2 + 1] -= 0.4;
        }
        let worst = |a: &[f32]| a.iter().zip(&clean).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
        assert!(worst(&clicked) > 0.5);
        let mut st = ClickState::default();
        for chunk in clicked.chunks_mut(2048) {
            declick(&mut st, chunk, 0.5, RATE);
        }
        assert!(worst(&clicked) < 0.08, "{}", worst(&clicked));
        let mut same = clean.clone();
        let mut st = ClickState::default();
        for chunk in same.chunks_mut(2048) {
            declick(&mut st, chunk, 0.5, RATE);
        }
        assert!(worst(&same) < 1e-6, "clean sound untouched: {}", worst(&same));
    }
}
