// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! "Even out loudness" (loudness normalising): each selected
//! audio clip is measured (ITU-R BS.1770 / EBU R 128, `media::loudness`) on a
//! background thread, then its gain is set so talking tracks (Voice or CC)
//! sit at -16 LUFS and everything else at -23 LUFS, under the voices.

use super::editor::{Editor, TrackKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// Where talking ends up (LUFS): YouTube and podcasts play around -14 to -16.
pub const VOICE_LUFS: f64 = -16.0;
/// Where other sound (game, music) ends up: 7 LU under the voices.
pub const OTHER_LUFS: f64 = -23.0;
/// The most a clip's gain is changed by (dB).
const MAX_CHANGE: f64 = 24.0;

pub struct LoudnessJob {
    rx: Receiver<Vec<(u64, Option<f64>)>>,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for LoudnessJob {
    /// A closed project or a new measurement stops the old one.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// A clip's loudness from the 100 ms steps kept with its sound's overview
/// (no decoding): the whole steps inside frames [from, from + n). None when
/// they aren't there or the clip is under a block long (then it's measured).
fn kept_loudness(pcm: &crate::media::audio::Pcm, from: i64, n: usize) -> Option<Option<f64>> {
    let step = crate::media::loudness::step_frames(pcm.rate) as i64;
    let a = (from.max(0) as u64).div_ceil(step as u64) as usize;
    let b = (((from + n as i64) / step).max(0) as usize).min(pcm.loud.len());
    if b < a + 4 {
        return None;
    }
    let steps: Vec<f64> = pcm.loud[a..b].iter().map(|v| *v as f64).collect();
    Some(crate::media::loudness::from_steps(&steps))
}

/// The gain (dB) that brings a clip measured at `lufs` to `target`.
pub fn gain_for(lufs: f64, target: f64) -> f32 {
    (target - lufs).clamp(-MAX_CHANGE, MAX_CHANGE) as f32
}

impl Editor {
    /// The selected audio clips, plus the audio of selected video clips.
    fn loudness_targets(&self) -> Vec<usize> {
        let links: Vec<u64> = self.clips.iter().filter(|c| self.selected.contains(&c.id) && c.link != 0).map(|c| c.link).collect();
        (0..self.clips.len())
            .filter(|&i| {
                let c = &self.clips[i];
                c.kind == TrackKind::Audio && (self.selected.contains(&c.id) || (c.link != 0 && links.contains(&c.link)))
            })
            .collect()
    }

    /// Starts measuring the selected clips. Ok(message) or Err(why not).
    pub fn start_loudness(&mut self) -> Result<String, String> {
        if self.loudness_job.is_some() {
            return Err("Already measuring loudness...".into());
        }
        let idx = self.loudness_targets();
        if idx.is_empty() {
            return Err("Select the clips to even out first (audio clips, or videos with their sound)".into());
        }
        let mut work = Vec::new();
        for &i in &idx {
            let c = &self.clips[i];
            let Some(pcm) = self.audio.pcm(c.media, c.stream) else {
                return Err("The audio is still being read - try again in a moment.".into());
            };
            // The footage the clip plays (a freeze frame is silent: nothing to measure).
            work.push((c.id, pcm, c.in_point, c.src_span(c.dur)));
        }
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            for (id, pcm, inp, dur) in work {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                let rate = pcm.rate as f64;
                let (from, n) = ((inp * rate).round() as i64, (dur * rate).round().max(0.0) as usize);
                let l = kept_loudness(&pcm, from, n).unwrap_or_else(|| crate::media::loudness::integrated(pcm.rate, n, &mut |f, o| pcm.read(from + f, o)));
                out.push((id, l));
            }
            let _ = tx.send(out);
        });
        self.loudness_job = Some(LoudnessJob { rx, cancel });
        Ok(format!("Measuring the loudness of {} clip(s)...", idx.len()))
    }

    /// A finished measurement: set the gains (one undo step). Some(message) when done.
    pub fn poll_loudness(&mut self) -> Option<String> {
        let Some(res) = super::job::finished(&self.loudness_job.as_ref()?.rx)? else {
            self.loudness_job = None;
            return Some(super::job::stopped("Measuring the loudness"));
        };
        self.loudness_job = None;
        let mut changes = Vec::new();
        let mut silent = 0;
        for (id, l) in res {
            let Some(i) = self.clips.iter().position(|c| c.id == id) else { continue };
            let Some(l) = l else {
                silent += 1;
                continue;
            };
            let t = &self.tracks[self.clips[i].track];
            let target = if t.voice || t.cc { VOICE_LUFS } else { OTHER_LUFS };
            changes.push((i, gain_for(l, target), l));
        }
        if changes.is_empty() {
            return Some(if silent > 0 { "Those clips are silent: nothing to even out".into() } else { "The clips are gone".into() });
        }
        self.record_edit("Even out loudness");
        let mut parts = Vec::new();
        for &(i, g, l) in &changes {
            self.clips[i].afx.gain_db = g;
            if parts.len() < 3 {
                parts.push(format!("{} {:.0} LUFS -> {:+.1} dB", self.clips[i].label, l, g));
            }
        }
        let more = if changes.len() > 3 { format!(" and {} more", changes.len() - 3) } else { String::new() };
        let sil = if silent > 0 { format!("; {silent} silent clip(s) left alone") } else { String::new() };
        Some(format!("Loudness evened out (voices {VOICE_LUFS:.0} LUFS, the rest {OTHER_LUFS:.0}): {}{more}{sil}", parts.join(", ")))
    }
}

#[cfg(test)]
mod tests {

    /// TIEPHOID_LOUD_BENCH=<media>: the first sound stream's loudness over
    /// its whole length, measured by decoding it (as before) and from the
    /// kept steps.
    #[test]
    fn loudness_bench() {
        let Ok(f) = std::env::var("TIEPHOID_LOUD_BENCH") else { return };
        let path = std::path::Path::new(&f);
        let info = crate::media::probe(path).unwrap();
        let s = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Audio).unwrap().index;
        let pcm = crate::media::audio::decode_stream(path, s, 48000, &std::sync::atomic::AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        let n = pcm.frames();
        let t = std::time::Instant::now();
        let measured = crate::media::loudness::integrated(48000, n, &mut |f, o| pcm.read(f, o));
        println!("decoding again: {:?} ({measured:?} LUFS)", t.elapsed());
        let t = std::time::Instant::now();
        let kept = kept_loudness(&pcm, 0, n).flatten();
        println!("kept steps: {:?} ({kept:?} LUFS)", t.elapsed());
    }

    /// A clip's loudness from the kept 100 ms steps is what measuring its
    /// samples gives (within 0.1 LU), wherever the clip starts and ends.
    #[test]
    fn kept_steps_give_the_measured_loudness() {
        let mut d = Vec::new();
        let mut rng = 3u64;
        for i in 0..40 * 48000 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let t = i as f64 / 48000.0;
            let level = if (t * 0.7).sin() > 0.0 { 9000.0 } else { 900.0 } * (1.0 + 0.5 * (t * 0.13).sin());
            let noise = ((rng >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * 0.4;
            let v = (((t * std::f64::consts::TAU * 220.0).sin() * 0.6 + noise) * level) as i16;
            d.push(v);
            d.push((v as f64 * 0.7) as i16);
        }
        let pcm = crate::media::audio::Pcm::from_samples(48000, d);
        for (a, secs) in [(0.0, 40.0), (3.37, 20.0), (11.01, 7.5), (0.25, 1.0)] {
            let (from, n) = ((a * 48000.0) as i64, (secs * 48000.0) as usize);
            let measured = crate::media::loudness::integrated(48000, n, &mut |f, o| pcm.read(from + f, o)).unwrap();
            let kept = kept_loudness(&pcm, from, n).unwrap().unwrap();
            assert!((measured - kept).abs() < 0.1, "{a} s for {secs} s: measured {measured:.3}, kept {kept:.3}");
        }
    }
    use super::*;

    #[test]
    fn gain_reaches_the_target_within_limits() {
        assert_eq!(gain_for(-30.0, VOICE_LUFS), 14.0);
        assert_eq!(gain_for(-9.0, OTHER_LUFS), -14.0);
        assert_eq!(gain_for(-70.0, VOICE_LUFS), 24.0, "capped");
    }

    #[test]
    fn measures_selected_clips_and_sets_gain() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        // A 4 s stereo 1 kHz tone at -20 dBFS: -20 LUFS.
        let rate = 48_000u32;
        let n = rate as usize * 4;
        let amp = 0.1 * 32767.0;
        let d: Vec<i16> = (0..n).flat_map(|i| {
            let s = (amp * (2.0 * std::f64::consts::PI * 997.0 * i as f64 / rate as f64).sin()) as i16;
            [s, s]
        }).collect();
        let m = add(&mut ed, 1, 4.0);
        ed.insert_media(m, 0.0, None);
        ed.audio.insert_pcm(m, 1, Arc::new(crate::media::audio::Pcm::from_samples(rate, d)));
        let a = ed.clips.iter().position(|c| c.kind == TrackKind::Audio && c.media == m).expect("audio clip");
        let track = ed.clips[a].track;
        ed.tracks[track].voice = true;
        ed.selected = vec![ed.clips[a].id];
        ed.start_loudness().unwrap();
        let t0 = std::time::Instant::now();
        let msg = loop {
            if let Some(m) = ed.poll_loudness() {
                break m;
            }
            assert!(t0.elapsed().as_secs() < 10);
            std::thread::yield_now();
        };
        assert!((ed.clips[a].afx.gain_db - 4.0).abs() < 0.2, "{} ({msg})", ed.clips[a].afx.gain_db);
    }
}
