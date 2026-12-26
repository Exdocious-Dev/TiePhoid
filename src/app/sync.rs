// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Sync: lines up separately recorded audio (a recorder, a second camera) with
//! the selected video by its sound, then links them. Tiephoid's own audio
//! decoding provides the samples; the match is found on loudness envelopes,
//! first coarse (20 ms steps over +-60 s), then fine (1 ms steps around it).

use super::editor::{Editor, TrackKind};
use crate::media::audio::Pcm;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// How far a clip may be off (seconds) and still be found.
const SEARCH: f64 = 60.0;

/// A running match.
pub struct SyncJob {
    rx: Receiver<Vec<(u64, f64, f32)>>,
    /// The reference group and the groups that move.
    reference: u64,
    pub movers: Vec<u64>,
}

struct Side {
    pcm: Arc<Pcm>,
    /// Timeline start and the source in-point / length (seconds).
    start: f64,
    src_in: f64,
    dur: f64,
}

/// Mean-removed loudness envelope at `rate` Hz over the clip's timeline span.
fn envelope(s: &Side, rate: f64) -> Vec<f32> {
    let pr = s.pcm.rate as f64;
    let step = (pr / rate).max(1.0) as usize;
    let n = (s.dur * rate) as usize;
    let first = (s.src_in * pr) as i64;
    let mut buf = vec![0i16; step * 2];
    let mut v = Vec::with_capacity(n);
    for k in 0..n {
        s.pcm.read(first + (k * step) as i64, &mut buf);
        let e: f32 = buf.chunks(2).map(|p| ((p[0] as f32 + p[1] as f32) * 0.5).abs()).sum::<f32>() / step as f32;
        v.push(e);
    }
    let mean = v.iter().sum::<f32>() / v.len().max(1) as f32;
    v.iter_mut().for_each(|x| *x -= mean);
    v
}

/// Best shift (in envelope steps, applied to `m`) within `lags`, by normalised
/// correlation; `r0` / `m0` = where each envelope starts (in steps).
fn best_lag(r: &[f32], m: &[f32], r0: i64, m0: i64, lags: std::ops::RangeInclusive<i64>) -> (i64, f32) {
    let mut best = (0i64, f32::MIN);
    for d in lags {
        // Mover sample j lands at m0 + j + d; ref sample i is at r0 + i.
        let off = m0 + d - r0; // i = j + off
        let (j0, j1) = ((-off).max(0), (m.len() as i64).min(r.len() as i64 - off));
        // Too little overlap gives chance matches: at least a third of the shorter one.
        if j1 - j0 < ((r.len().min(m.len()) / 3) as i64).max(10) {
            continue;
        }
        let (mut sum, mut er, mut em) = (0f64, 0f64, 0f64);
        for j in j0..j1 {
            let (a, b) = (r[(j + off) as usize] as f64, m[j as usize] as f64);
            sum += a * b;
            er += a * a;
            em += b * b;
        }
        let c = (sum / (er * em).sqrt().max(1e-9)) as f32;
        if c > best.1 {
            best = (d, c);
        }
    }
    best
}

/// How far (seconds) `m` must move to line up with `r`, and how sure (0..1).
fn find_shift(r: &Side, m: &Side) -> (f64, f32) {
    // Coarse: 50 Hz envelopes, +-SEARCH.
    let (cr, cm) = (envelope(r, 50.0), envelope(m, 50.0));
    let w = (SEARCH * 50.0) as i64;
    let (d, _) = best_lag(&cr, &cm, (r.start * 50.0).round() as i64, (m.start * 50.0).round() as i64, -w..=w);
    let coarse = d as f64 / 50.0;
    // Fine: 1 kHz envelopes over +-40 ms around the coarse answer.
    let (fr, fm) = (envelope(r, 1000.0), envelope(m, 1000.0));
    let c = (coarse * 1000.0).round() as i64;
    let (d2, conf) = best_lag(&fr, &fm, (r.start * 1000.0).round() as i64, (m.start * 1000.0).round() as i64, c - 40..=c + 40);
    (d2 as f64 / 1000.0, conf)
}

impl Editor {
    /// Starts lining up the selected groups' audio with the reference: the
    /// selected group with video (the earliest), else the longest audio.
    pub fn start_sync(&mut self) -> Result<String, String> {
        if self.sync.is_some() {
            return Err("Already syncing".into());
        }
        let mut groups: Vec<u64> = Vec::new();
        for c in self.clips.iter().filter(|c| self.selected.contains(&c.id)) {
            if !groups.contains(&c.link) {
                groups.push(c.link);
            }
        }
        let audio_of = |g: u64| self.clips.iter().filter(|c| c.link == g && c.kind == TrackKind::Audio).max_by(|a, b| a.dur.total_cmp(&b.dur));
        let start_of = |g: u64| self.clips.iter().filter(|c| c.link == g).map(|c| c.start).fold(f64::MAX, f64::min);
        let reference = groups
            .iter()
            .copied()
            .filter(|g| self.clips.iter().any(|c| c.link == *g && c.kind == TrackKind::Video))
            .min_by(|a, b| start_of(*a).total_cmp(&start_of(*b)))
            .or_else(|| groups.iter().copied().max_by(|a, b| audio_of(*a).map_or(0.0, |c| c.dur).total_cmp(&audio_of(*b).map_or(0.0, |c| c.dur))));
        let Some(reference) = reference else {
            return Err("Select the video and the audio you recorded separately (Ctrl+click), then Sync.".into());
        };
        let Some(rc) = audio_of(reference).cloned() else {
            return Err("The video has no audio to match against: bring in its audio track too.".into());
        };
        let movers: Vec<u64> = groups.iter().copied().filter(|g| *g != reference && audio_of(*g).is_some()).collect();
        if movers.is_empty() {
            return Err("Select the separately recorded audio too (Ctrl+click), then Sync.".into());
        }
        let side = |c: &super::editor::Clip| -> Option<Side> { Some(Side { pcm: self.audio.pcm(c.media, c.stream)?, start: c.start, src_in: c.in_point, dur: c.dur }) };
        let r = side(&rc).ok_or("The audio is still being read - try again in a moment.")?;
        let mut ms = Vec::new();
        for g in &movers {
            let mc = audio_of(*g).cloned().unwrap();
            ms.push((*g, side(&mc).ok_or("The audio is still being read - try again in a moment.")?));
        }
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let out: Vec<(u64, f64, f32)> = ms.iter().map(|(g, m)| {
                let (d, conf) = find_shift(&r, m);
                (*g, d, conf)
            }).collect();
            let _ = tx.send(out);
        });
        let n = movers.len();
        self.sync = Some(SyncJob { rx, reference, movers });
        Ok(format!("Syncing {n} clip(s) to the video by their sound..."))
    }

    /// A finished sync: moves and links the clips. Some(message) when done.
    pub fn poll_sync(&mut self) -> Option<String> {
        let Some(res) = super::job::finished(&self.sync.as_ref()?.rx)? else {
            self.sync = None;
            return Some(super::job::stopped("Syncing"));
        };
        let job = self.sync.take()?;
        self.record_edit("Sync audio");
        let mut weak = 0;
        let mut moved = Vec::new();
        for (g, d, conf) in &res {
            if *conf < 0.25 {
                weak += 1;
            }
            // Never before the start of the timeline.
            let start = self.clips.iter().filter(|c| c.link == *g).map(|c| c.start).fold(f64::MAX, f64::min);
            let d = d.max(-start);
            for c in self.clips.iter_mut().filter(|c| c.link == *g) {
                c.start += d;
            }
            moved.push(format!("{:+.3} s", d));
        }
        // Link them with the reference so they stay in sync.
        let g = job.reference;
        for c in self.clips.iter_mut().filter(|c| job.movers.contains(&c.link)) {
            c.link = g;
        }
        self.update_duration_pub();
        let warn = if weak > 0 { format!(" {weak} match(es) were weak - check them by ear.") } else { String::new() };
        Some(format!("Synced and linked: moved {}.{warn} Ctrl+Z to undo.", moved.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_bursts(offset: f64, secs: f64) -> Arc<Pcm> {
        // Bursts of noise at fixed song times, shifted by `offset` in this recording.
        let rate = 48000;
        let n = (secs * rate as f64) as usize;
        let mut d = Vec::with_capacity(n * 2);
        let mut seed = 1u32;
        for i in 0..n {
            let t = i as f64 / rate as f64 - offset;
            let on = [1.0, 2.3, 4.1, 5.0, 7.7].iter().any(|b| t >= *b && t < b + 0.15);
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let v = if on { ((seed >> 16) as i16 as f32 * 0.3) as i16 } else { 0 };
            d.push(v);
            d.push(v);
        }
        Arc::new(Pcm::from_samples(rate, d))
    }

    #[test]
    fn finds_the_offset_between_two_recordings() {
        // The camera heard the bursts 0.5 s into its clip; the recorder 1.25 s in.
        let r = Side { pcm: tone_bursts(0.5, 10.0), start: 0.0, src_in: 0.0, dur: 10.0 };
        let m = Side { pcm: tone_bursts(1.25, 10.0), start: 0.0, src_in: 0.0, dur: 10.0 };
        let (d, conf) = find_shift(&r, &m);
        assert!((d - (-0.75)).abs() < 0.003, "shift {d}");
        assert!(conf > 0.5, "confidence {conf}");
    }

    /// Real audio (the sample, skipped if absent): the same recording 1.37 s off.
    #[test]
    fn finds_the_offset_in_real_audio() {
        let path = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !path.exists() {
            return;
        }
        let info = crate::media::probe(path).unwrap();
        let a = info.audio().next().unwrap().index;
        let p = std::sync::atomic::AtomicU32::new(0);
        let c = std::sync::atomic::AtomicBool::new(false);
        let pcm = Arc::new(crate::media::audio::decode_stream(path, a, 48000, &p, &c).unwrap());
        let r = Side { pcm: pcm.clone(), start: 0.0, src_in: 10.0, dur: 30.0 };
        let m = Side { pcm, start: 0.0, src_in: 11.37, dur: 30.0 };
        let (d, conf) = find_shift(&r, &m);
        eprintln!("shift {d} confidence {conf}");
        assert!((d - 1.37).abs() < 0.003, "shift {d}");
    }
}
