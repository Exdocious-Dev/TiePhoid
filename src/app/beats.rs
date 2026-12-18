// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Beats in music: where they fall, so cuts can land on them (beat ticks on
//! the ruler are snap targets like markers).
//!
//! An onset envelope (rises in loudness, 10 ms steps), the tempo from its
//! autocorrelation (60-180 beats a minute, leaning towards 120), the phase
//! that lines the beats up with the strongest onsets, then each beat moved
//! onto the strongest onset near where the tempo puts it.

/// Onset envelope steps (seconds).
const HOP: f64 = 0.01;

/// Beat times (seconds from the start of `mono`, a mono signal at `rate`).
/// Empty for silence or anything too short (under 4 s).
pub fn detect(mono: &[f32], rate: u32) -> Vec<f64> {
    let hop = ((rate as f64 * HOP) as usize).max(1);
    let n = mono.len() / hop;
    if n < (4.0 / HOP) as usize {
        return Vec::new();
    }
    // Log energy per step; the onset envelope is its rise (half-wave rectified).
    let energy: Vec<f64> = (0..n).map(|i| (mono[i * hop..(i + 1) * hop].iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / hop as f64 + 1e-10).ln()).collect();
    let mut env: Vec<f64> = (0..n).map(|i| if i == 0 { 0.0 } else { (energy[i] - energy[i - 1]).max(0.0) }).collect();
    // Less weight on the loudness of the whole: minus a running mean (1 s).
    let w = (1.0 / HOP) as usize;
    let mut sum: f64 = env.iter().take(w).sum();
    let base: Vec<f64> = (0..n)
        .map(|i| {
            if i + w < n {
                sum += env[i + w];
            }
            if i >= w {
                sum -= env[i - w];
            }
            sum / w as f64
        })
        .collect();
    for (e, b) in env.iter_mut().zip(&base) {
        *e = (*e - b).max(0.0);
    }
    if env.iter().all(|e| *e < 1e-6) {
        return Vec::new();
    }
    // Tempo: the lag (60-180 bpm) with the strongest autocorrelation,
    // weighted gently towards 120 bpm (half / double tempo is common).
    // hi uses 60 bpm → 60.0/60.0 = 1 second of audio per lag step.
    const MAX_BPM: f64 = 180.0;
    const MIN_BPM: f64 = 60.0;
    let (lo, hi) = ((60.0 / MAX_BPM / HOP) as usize, (60.0 / MIN_BPM / HOP) as usize);
    let ac = |lag: usize| -> f64 { (0..n - lag).map(|i| env[i] * env[i + lag]).sum::<f64>() / (n - lag) as f64 };
    let scores: Vec<(usize, f64)> = (lo..=hi.min(n / 2))
        .map(|lag| {
            let bpm = 60.0 / (lag as f64 * HOP);
            let lean = (-0.5 * ((bpm / 120.0).log2() / 0.9).powi(2)).exp();
            (lag, ac(lag) * lean)
        })
        .collect();
    let Some(&(best, _)) = scores.iter().max_by(|a, b| a.1.total_cmp(&b.1)) else { return Vec::new() };
    // A finer period (parabola through the neighbours).
    let at = |l: usize| scores.iter().find(|s| s.0 == l).map_or(0.0, |s| s.1);
    let (y0, y1, y2) = (at(best.saturating_sub(1)), at(best), at(best + 1));
    let den = y0 - 2.0 * y1 + y2;
    let period = best as f64 + if den.abs() > 1e-12 { (0.5 * (y0 - y2) / den).clamp(-0.5, 0.5) } else { 0.0 };
    // Phase: the offset whose beats sit on the most onset.
    let phase = (0..best)
        .max_by(|&a, &b| {
            let s = |o: usize| (0..).map(|k| o as f64 + k as f64 * period).take_while(|p| (*p as usize) < n).map(|p| env[p as usize]).sum::<f64>();
            s(a).total_cmp(&s(b))
        })
        .unwrap_or(0);
    // Each beat moved onto the strongest onset within an eighth of a beat.
    let reach = (period / 8.0).max(1.0) as isize;
    let mut beats = Vec::new();
    let mut p = phase as f64;
    while (p as usize) < n {
        let c = p.round() as isize;
        let (a, b) = ((c - reach).max(0) as usize, ((c + reach) as usize).min(n - 1));
        let k = (a..=b).max_by(|&x, &y| env[x].total_cmp(&env[y])).unwrap_or(c as usize);
        let k = if env[k] > 0.0 { k as f64 } else { p };
        beats.push(k * HOP);
        // The next beat a period after this one (follows small drifts).
        p = k + period;
    }
    beats
}

#[cfg(test)]
mod tests {
    /// Clicks at 120 bpm (every 0.5 s) under steady noise: beats every 0.5 s,
    /// on the clicks.
    #[test]
    fn finds_the_beat_of_clicks() {
        let rate = 16_000u32;
        let mut seed = 7u64;
        let mono: Vec<f32> = (0..rate as usize * 10)
            .map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = ((seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.02;
                let since = (i as f64 / rate as f64 + 0.2) % 0.5;
                let click = if since < 0.03 { (1.0 - since / 0.03) as f32 * ((i as f32 * 0.3).sin()) * 0.8 } else { 0.0 };
                noise + click
            })
            .collect();
        let b = super::detect(&mono, rate);
        assert!(b.len() >= 16 && b.len() <= 22, "{} beats", b.len());
        let gaps: Vec<f64> = b.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.iter().all(|g| (g - 0.5).abs() < 0.03), "{gaps:?}");
        // The clicks start at 0.3 s, 0.8 s, ...
        assert!(b.iter().all(|t| ((t - 0.3) % 0.5 + 0.5) % 0.5 < 0.03 || ((t - 0.3) % 0.5 + 0.5) % 0.5 > 0.47), "{b:?}");
        assert!(super::detect(&vec![0.0; 16_000 * 6], rate).is_empty(), "silence has no beat");
    }
}
