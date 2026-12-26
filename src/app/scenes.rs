// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Scene detection: where a clip's picture cuts to another shot, found by
//! comparing each frame with the one before (a small luma thumbnail: how much
//! the pixels and the brightness histogram change), and marked on the timeline.

use super::editor::{Editor, MarkerKind, TrackKind};
use crate::media::av1_decode::Frame;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

const TW: usize = 64;
const TH: usize = 36;

/// Scene cuts being looked for on a thread.
pub struct SceneJob {
    rx: Receiver<Result<Vec<f64>, String>>,
    /// Clips done, of `total`.
    pub done: Arc<AtomicU32>,
    pub total: u32,
    cancel: Arc<AtomicBool>,
}

impl Drop for SceneJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// One clip to look through: its file, the source span it shows and where.
struct ClipSpan {
    path: std::path::PathBuf,
    stream: usize,
    codec: crate::media::Codec,
    start: f64,
    in_point: f64,
    src_dur: f64,
    speed: f64,
    reverse: bool,
    /// The clip's speed zone, if it has one (exact times inside it).
    map: Option<super::ramp::SpeedMap>,
}

impl ClipSpan {
    /// Source time -> timeline time.
    fn program(&self, ts: f64) -> f64 {
        if let Some(m) = &self.map {
            return self.start + m.tau_at(ts);
        }
        let off = if self.reverse { self.in_point + self.src_dur - ts } else { ts - self.in_point };
        self.start + off / self.speed.max(1e-6)
    }
}

/// A frame's luma as a TW x TH thumbnail (8-bit).
fn thumb(f: &Frame) -> Vec<u8> {
    let p = &f.planes[0];
    let shift = f.bit_depth.saturating_sub(8) as u32;
    let mut out = Vec::with_capacity(TW * TH);
    for y in 0..TH {
        let sy = (y * 2 + 1) * f.height / (TH * 2);
        for x in 0..TW {
            let sx = (x * 2 + 1) * f.width / (TW * 2);
            out.push((p.data[sy.min(p.height.saturating_sub(1)) * p.stride + sx.min(p.width.saturating_sub(1))] >> shift) as u8);
        }
    }
    out
}

/// How different two thumbnails are, 0 (same) .. 1: half the mean pixel
/// change (scaled), half the brightness histograms' difference.
fn change(a: &[u8], b: &[u8]) -> f32 {
    let mad = a.iter().zip(b).map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs()).sum::<u32>() as f32 / (a.len() as f32 * 255.0);
    let hist = |t: &[u8]| {
        let mut h = [0f32; 16];
        for v in t {
            h[(*v >> 4) as usize] += 1.0;
        }
        h
    };
    let (ha, hb) = (hist(a), hist(b));
    let hd = ha.iter().zip(&hb).map(|(x, y)| (x - y).abs()).sum::<f32>() / (2.0 * a.len() as f32);
    0.5 * (mad * 4.0).min(1.0) + 0.5 * hd
}

/// Cuts from (time, change) pairs: a change well above the usual one around
/// it (and big in itself), at least half a second after the last cut.
pub fn cuts_from(scores: &[(f64, f32)]) -> Vec<f64> {
    let mut cuts = Vec::new();
    let mut last = f64::NEG_INFINITY;
    for (i, &(t, s)) in scores.iter().enumerate() {
        // (A few frames of what's usual first: the clip's start is no cut.)
        if i < 3 {
            continue;
        }
        let lo = i.saturating_sub(15);
        let around: Vec<f32> = scores[lo..i].iter().map(|x| x.1).collect();
        let usual = around.iter().sum::<f32>() / around.len() as f32;
        if s > 0.3 && s > 3.0 * usual + 0.05 && t - last >= 0.5 {
            cuts.push(t);
            last = t;
        }
    }
    cuts
}

/// The cuts (source times) in `path`'s video between `from` and `to`, a frame every `step` seconds.
fn cuts_in(path: &std::path::Path, stream: usize, codec: crate::media::Codec, from: f64, to: f64, step: f64, cancel: &AtomicBool) -> Result<Vec<f64>, String> {
    let mut r = super::export::FrameReader::open(path, stream, codec)?;
    let mut scores = Vec::new();
    let mut prev: Option<Vec<u8>> = None;
    let mut t = from;
    while t < to {
        if cancel.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        let Some(f) = r.frame_at(t)? else { break };
        let th = thumb(f);
        if let Some(p) = &prev {
            scores.push((t, change(p, &th)));
        }
        prev = Some(th);
        t += step;
    }
    Ok(cuts_from(&scores))
}

impl Editor {
    /// Starts looking for scene cuts in the selected video clips (all of them
    /// if none is selected). Err: why it can't start.
    pub fn start_scenes(&mut self) -> Result<String, String> {
        if self.scenes.is_some() {
            return Err("Already looking for scene cuts".into());
        }
        let picked = |c: &super::editor::Clip| c.kind == TrackKind::Video && (self.selected.is_empty() || self.selected.contains(&c.id));
        let mut spans = Vec::new();
        for c in self.clips.iter().filter(|c| picked(c)) {
            let Some(m) = self.media.iter().find(|m| m.id == c.media) else { continue };
            let Some(v) = m.info.video() else { continue };
            spans.push(ClipSpan { path: m.info.path.clone(), stream: v.index, codec: v.codec, start: c.start, in_point: c.in_point, src_dur: c.src_span(c.dur), speed: c.mean_speed(), reverse: c.reverse, map: c.has_ramp().then(|| c.speed_map()) });
        }
        if spans.is_empty() {
            return Err("No video clip to look through: put a video on the timeline (or select one).".into());
        }
        let step = 1.0 / self.fps.max(1.0);
        let done = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let total = spans.len() as u32;
        let (d, c) = (done.clone(), cancel.clone());
        std::thread::Builder::new()
            .name("tiephoid-scenes".into())
            .spawn(move || {
                let mut out = Vec::new();
                for s in &spans {
                    match cuts_in(&s.path, s.stream, s.codec, s.in_point, s.in_point + s.src_dur, step * s.speed.max(0.05), &c) {
                        Ok(cuts) => out.extend(cuts.into_iter().map(|t| s.program(t))),
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    }
                    d.fetch_add(1, Ordering::Relaxed);
                }
                let _ = tx.send(Ok(out));
            })
            .map_err(|e| format!("couldn't start looking: {e}"))?;
        self.scenes = Some(SceneJob { rx, done, total, cancel });
        Ok("Looking for scene cuts...".into())
    }

    /// A finished look: the cuts become markers (one undo step). Some(message) when one finished.
    pub fn poll_scenes(&mut self) -> Option<String> {
        let Some(r) = super::job::finished(&self.scenes.as_ref()?.rx)? else {
            self.scenes = None;
            return Some(super::job::stopped("Looking for scene cuts"));
        };
        self.scenes = None;
        Some(match r {
            Err(e) => format!("Couldn't look for scene cuts: {e}"),
            Ok(cuts) if cuts.is_empty() => "No scene cuts found.".into(),
            Ok(mut cuts) => {
                cuts.sort_by(f64::total_cmp);
                self.begin_edit("Find scene cuts");
                for (i, t) in cuts.iter().enumerate() {
                    self.push_marker(*t, &format!("Cut {}", i + 1), MarkerKind::Editor);
                }
                format!("{} scene cut(s) marked.", cuts.len())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_shot_is_a_cut_and_movement_is_not() {
        // Steady small changes (a moving shot) with two jumps (new shots).
        let mut s: Vec<(f64, f32)> = (0..120).map(|i| (i as f64 / 30.0, 0.02 + 0.01 * ((i % 7) as f32 / 7.0))).collect();
        s[40].1 = 0.6;
        s[41].1 = 0.5; // (the frame after the cut: too soon for another)
        s[90].1 = 0.45;
        let c = cuts_from(&s);
        assert_eq!(c.len(), 2, "{c:?}");
        assert!((c[0] - 40.0 / 30.0).abs() < 1e-9 && (c[1] - 3.0).abs() < 1e-9);
        // A busy shot whose changes stay high but even: no cuts.
        let busy: Vec<(f64, f32)> = (0..60).map(|i| (i as f64 / 30.0, 0.35 + 0.05 * ((i % 3) as f32))).collect();
        assert!(cuts_from(&busy).is_empty());
        // Same / very different thumbnails.
        let a = vec![10u8; TW * TH];
        let b = vec![240u8; TW * TH];
        assert_eq!(change(&a, &a), 0.0);
        assert!(change(&a, &b) > 0.9);
    }

    /// TIEPHOID_SCENES_FILE=<video>: prints the cuts found (compare with
    /// ffmpeg -vf "select='gt(scene,0.3)',showinfo").
    #[test]
    fn finds_the_cuts_of_a_real_edit() {
        let Ok(f) = std::env::var("TIEPHOID_SCENES_FILE") else { return };
        let info = crate::media::probe(std::path::Path::new(&f)).unwrap();
        let v = info.video().unwrap();
        let cuts = cuts_in(std::path::Path::new(&f), v.index, v.codec, 0.0, info.duration, 1.0 / v.fps.max(1.0), &AtomicBool::new(false)).unwrap();
        eprintln!("{} cuts: {}", cuts.len(), cuts.iter().map(|t| format!("{t:.2}")).collect::<Vec<_>>().join(" "));
    }
}
