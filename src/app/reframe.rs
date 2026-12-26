// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Auto reframe for vertical: a wide clip panned to keep its subject in a
//! 9:16 picture. Where the subject is comes from the picture itself (a small
//! luma copy every quarter second: where it moves, and where its detail is,
//! column by column); the path is smoothed so the "camera" glides instead of
//! twitching, then written as the clip's placement keyframes.
//!
//! In a wide sequence the clip is only moved sideways, so the middle part a
//! vertical export crops (Export > Fill the frame) follows the subject; in a
//! vertical sequence the clip is also scaled up to fill the frame's height.

use super::compose::XfKey;
use super::editor::{Editor, TrackKind};
use crate::media::av1_decode::Frame;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

const TW: usize = 96;
const TH: usize = 54;
/// A look every STEP seconds of footage; keyframes every KEY_EVERY looks.
const STEP: f64 = 0.25;
const KEY_EVERY: usize = 2;
/// The path is averaged over this long (seconds) either side.
const SMOOTH: f64 = 1.5;
/// The "camera" stays put while the subject is within this much of where it
/// looks (share of the width), and pans at most this fast (widths a second).
const DEAD: f32 = 0.09;
const PAN_SPEED: f32 = 0.2;
/// The vertical picture's shape (width / height).
pub const VERTICAL: f32 = 9.0 / 16.0;

/// A frame's luma, TW x TH.
fn thumb(f: &Frame) -> Vec<f32> {
    let p = &f.planes[0];
    let shift = f.bit_depth.saturating_sub(8) as u32;
    let mut out = Vec::with_capacity(TW * TH);
    for y in 0..TH {
        let sy = (y * 2 + 1) * f.height / (TH * 2);
        for x in 0..TW {
            let sx = (x * 2 + 1) * f.width / (TW * 2);
            out.push((p.data[sy.min(p.height.saturating_sub(1)) * p.stride + sx.min(p.width.saturating_sub(1))] >> shift) as f32);
        }
    }
    out
}

/// Where the subject is across the picture (0 left .. 1 right) and how sure
/// (0..1): columns weighted by movement since `prev` (most) and detail,
/// leaning a little to the middle.
pub fn subject_x(prev: Option<&[f32]>, cur: &[f32], w: usize, h: usize) -> (f32, f32) {
    let mut col = vec![0f32; w];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let detail = (cur[i + 1] - cur[i - 1]).abs() + (cur[i + w] - cur[i - w]).abs();
            let moving = prev.map_or(0.0, |p| (cur[i] - p[i]).abs());
            col[x] += 0.25 * detail + 3.0 * moving.max(0.0);
        }
    }
    // Weak, even weight everywhere is background: only what stands out counts.
    let mean = col.iter().sum::<f32>() / w as f32;
    let peak = col.iter().cloned().fold(0f32, f32::max);
    let mut sum = 0f32;
    let mut at = 0f32;
    for (x, v) in col.iter().enumerate() {
        let u = (x as f32 + 0.5) / w as f32;
        let centre = 1.0 - 0.3 * (u - 0.5).abs();
        let e = ((v - mean * 1.1).max(0.0) * centre).powi(2);
        sum += e;
        at += e * u;
    }
    if sum <= 0.0 || peak <= 0.0 {
        return (0.5, 0.0);
    }
    (at / sum, ((peak - mean) / peak).clamp(0.0, 1.0))
}

/// Where the "camera" looks over time: the subject's path averaged (unsure
/// moments count less, the looks within SMOOTH seconds), then followed like
/// a calm camera operator would: still while the subject stays near the
/// middle (DEAD), panning no faster than PAN_SPEED when it moves away.
pub fn smooth_path(looks: &[(f64, f32, f32)]) -> Vec<(f64, f32)> {
    let avg = average_path(looks);
    let mut out = Vec::with_capacity(avg.len());
    let mut cam = avg.first().map_or(0.5, |p| p.1);
    let mut last_t = avg.first().map_or(0.0, |p| p.0);
    for &(t, u) in &avg {
        let step = PAN_SPEED * (t - last_t).max(0.0) as f32;
        last_t = t;
        let d = u - cam;
        if d.abs() > DEAD {
            cam += d.signum() * (d.abs() - DEAD).min(step);
        }
        out.push((t, cam));
    }
    out
}

/// The subject's path averaged over SMOOTH seconds (unsure looks count less).
fn average_path(looks: &[(f64, f32, f32)]) -> Vec<(f64, f32)> {
    looks
        .iter()
        .map(|&(t, _, _)| {
            let (mut s, mut w) = (0f32, 0f32);
            for &(t2, u, sure) in looks {
                let d = (t2 - t).abs();
                if d <= SMOOTH {
                    let k = (1.0 - d / SMOOTH) as f32 * (0.05 + sure);
                    s += u * k;
                    w += k;
                }
            }
            (t, if w > 0.0 { s / w } else { 0.5 })
        })
        .collect()
}

/// The placement for a clip of shape `clip_aspect` in a sequence of shape
/// `seq_aspect`, viewed through a `view` aspect window in the middle: (scale,
/// the clip's width as a share of the frame, how far it may move sideways).
pub fn framing(clip_aspect: f32, seq_aspect: f32, view: f32) -> (f32, f32, f32) {
    let view = view.min(seq_aspect);
    // Fitted in the sequence (with bars) first.
    let (wshare, hshare) = if clip_aspect > seq_aspect { (1.0, seq_aspect / clip_aspect) } else { (clip_aspect / seq_aspect, 1.0) };
    // Scaled up to cover the window's height.
    let scale = (1.0 / hshare).max(1.0);
    let cw = wshare * scale;
    let wv = view / seq_aspect;
    (scale, cw, ((cw - wv) / 2.0).max(0.0))
}

/// The reframing of one clip being worked out.
pub struct ReframeJob {
    pub clip: u64,
    rx: Receiver<Result<Vec<(f64, f32, f32)>, String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for ReframeJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Editor {
    /// Starts reframing video clip `id` for a vertical picture.
    pub fn start_reframe(&mut self, id: u64) -> String {
        if self.reframe.is_some() {
            return "A clip is already being reframed".into();
        }
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        if c.kind != TrackKind::Video || c.speed <= 0.0 {
            return "Reframe works on moving video clips".into();
        }
        if self.is_locked(&c) {
            return "That clip is on a locked channel".into();
        }
        let Some(m) = self.media_item(c.media) else { return String::new() };
        let Some(v) = m.info.video().cloned() else { return "That clip has no picture".into() };
        let seq = self.width as f32 / self.height.max(1) as f32;
        let ca = v.width as f32 / v.height.max(1) as f32;
        let (_, _, room) = framing(ca, seq, VERTICAL.min(seq));
        if room <= 0.001 && seq <= VERTICAL + 0.01 && ca <= seq + 0.01 {
            return "The clip already fills a vertical picture".into();
        }
        let (path, from, to) = (m.info.path.clone(), c.in_point, c.src_end());
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let cc = cancel.clone();
        let started = std::thread::Builder::new().name("tiephoid-reframe".into()).spawn(move || {
            let res = (|| {
                let mut r = super::export::FrameReader::open(&path, v.index, v.codec)?;
                let mut looks = Vec::new();
                let mut prev: Option<Vec<f32>> = None;
                let mut t = from;
                while t < to {
                    if cc.load(Ordering::Relaxed) {
                        return Err("stopped".to_string());
                    }
                    let Some(f) = r.frame_at(t)? else { break };
                    let th = thumb(f);
                    let (u, sure) = subject_x(prev.as_deref(), &th, TW, TH);
                    looks.push((t, u, sure));
                    prev = Some(th);
                    t += STEP;
                }
                Ok(looks)
            })();
            let _ = tx.send(res);
        });
        if let Err(e) = started {
            return format!("Couldn't start: {e}");
        }
        self.reframe = Some(ReframeJob { clip: id, rx, cancel });
        format!("Finding the subject in {} to reframe it for vertical...", c.label)
    }

    /// A finished reframe: the clip's placement keyframes set (one undo step).
    pub fn poll_reframe(&mut self) -> Option<String> {
        let Some(res) = super::job::finished(&self.reframe.as_ref()?.rx)? else {
            self.reframe = None;
            return Some(super::job::stopped("Reframing"));
        };
        let job = self.reframe.take()?;
        Some(match res {
            Err(e) => format!("Couldn't reframe: {e}"),
            Ok(looks) if looks.is_empty() => "No pictures could be read from the clip".into(),
            Ok(looks) => self.apply_reframe(job.clip, &looks),
        })
    }

    /// Writes the reframing keyframes from the looks (source time, subject x, sureness).
    pub fn apply_reframe(&mut self, id: u64, looks: &[(f64, f32, f32)]) -> String {
        let Some(i) = self.clips.iter().position(|c| c.id == id) else { return "The clip went while it was being reframed".into() };
        let c = &self.clips[i];
        let Some(v) = self.media_item(c.media).and_then(|m| m.info.video()) else { return String::new() };
        let seq = self.width as f32 / self.height.max(1) as f32;
        let (scale, cw, room) = framing(v.width as f32 / v.height.max(1) as f32, seq, VERTICAL.min(seq));
        let path = smooth_path(looks);
        let mut base = c.xf;
        base.y = 0.0;
        base.scale = scale;
        base.crop = [0.0; 4];
        let fx = c.vfx.clone();
        let mut keys: Vec<XfKey> = path
            .iter()
            .enumerate()
            .filter(|(k, _)| k % KEY_EVERY == 0 || *k == path.len() - 1)
            .map(|(_, &(t, u))| {
                let mut x = base;
                x.x = ((0.5 - u) * cw).clamp(-room, room);
                XfKey::of(t, &x, &fx)
            })
            .collect();
        keys.dedup_by(|b, a| (a.x - b.x).abs() < 1e-4 && (b.src - a.src) < 1.0);
        let n = keys.len();
        self.record_edit("Reframe for vertical (social)");
        let c = &mut self.clips[i];
        // Blue social lane: normal export ignores these; export a shot to use them.
        c.social_keys = keys;
        let how = "export a shot / social area (vertical + fill) to use the blue keys; normal export ignores them";
        format!("Reframed for vertical: {n} social (blue) keyframes follow the subject ({how}); one undo takes them back")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real footage: TIEPHOID_REFRAME_FILE=<video> [TIEPHOID_REFRAME_SECS=n]: the
    /// subject's path (raw and smoothed), and how much of the time it is sure.
    #[test]
    fn reframe_real_footage() {
        let Ok(f) = std::env::var("TIEPHOID_REFRAME_FILE") else { return };
        let secs: f64 = std::env::var("TIEPHOID_REFRAME_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(10.0);
        let p = std::path::Path::new(&f);
        let info = crate::media::probe(p).unwrap();
        let v = info.video().unwrap().clone();
        let mut r = super::super::export::FrameReader::open(p, v.index, v.codec).unwrap();
        let (mut looks, mut prev) = (Vec::new(), None::<Vec<f32>>);
        let mut t = 0.0;
        while t < secs {
            let Some(fr) = r.frame_at(t).unwrap() else { break };
            let th = thumb(fr);
            let (u, sure) = subject_x(prev.as_deref(), &th, TW, TH);
            looks.push((t, u, sure));
            prev = Some(th);
            t += STEP;
        }
        let path = smooth_path(&looks);
        for (l, p) in looks.iter().zip(&path).step_by(4) {
            eprintln!("{:5.2}s  raw {:.2} (sure {:.2})  smooth {:.2}", l.0, l.1, l.2, p.1);
        }
        let jumps = path.windows(2).map(|w| (w[1].1 - w[0].1).abs()).fold(0f32, f32::max);
        eprintln!("largest step between looks: {jumps:.3}");
    }

    /// A bright moving block over a busy but steady background: the subject
    /// is found where the block is.
    #[test]
    fn the_moving_subject_is_found() {
        let (w, h) = (TW, TH);
        let bg: Vec<f32> = (0..w * h).map(|i| ((i * 7919) % 97) as f32 * 0.6 + 40.0).collect();
        let frame = |at: usize| {
            let mut f = bg.clone();
            for y in 15..40 {
                for x in at..at + 12 {
                    f[y * w + x] = 230.0 - ((x + y) % 5) as f32 * 8.0;
                }
            }
            f
        };
        let mut prev = frame(10);
        let mut us = Vec::new();
        for k in 0..6 {
            let at = 12 + k * 12;
            let cur = frame(at);
            let (u, sure) = subject_x(Some(&prev), &cur, w, h);
            let want = (at as f32 + 6.0) / w as f32;
            assert!((u - want).abs() < 0.1, "look {k}: {u} vs {want}");
            assert!(sure > 0.2);
            us.push(u);
            prev = cur;
        }
        assert!(us.windows(2).all(|p| p[1] > p[0]), "follows it to the right: {us:?}");
    }

    /// The path is smoothed (one wild look hardly moves it) and the framing
    /// keeps the vertical window inside the picture.
    #[test]
    fn the_path_glides_and_stays_inside() {
        let mut looks: Vec<(f64, f32, f32)> = (0..20).map(|k| (k as f64 * STEP, 0.3, 0.8)).collect();
        looks[10].1 = 0.9;
        looks[10].2 = 0.1;
        let p = smooth_path(&looks);
        assert!((p[10].1 - 0.3).abs() < 0.05, "{:?}", p[10]);
        // Wide sequence, wide clip: no scaling, may move a third of the width either way.
        let (s, cw, room) = framing(16.0 / 9.0, 16.0 / 9.0, VERTICAL);
        assert!((s - 1.0).abs() < 1e-6 && (cw - 1.0).abs() < 1e-6 && (room - (1.0 - VERTICAL / (16.0 / 9.0)) / 2.0).abs() < 1e-6);
        // Vertical sequence: scaled up to fill the height.
        let (s, cw, room) = framing(16.0 / 9.0, VERTICAL, VERTICAL);
        assert!((s - (16.0 / 9.0) / VERTICAL).abs() < 1e-4 && (cw - s).abs() < 1e-4 && room > 1.0);
    }

    /// Applying looks writes keyframes that move the clip against the subject.
    #[test]
    fn keyframes_follow_the_subject() {
        use super::super::editor::tests_support;
        let mut e = Editor::default();
        let m = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(m, 0.0, None);
        let id = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        let looks: Vec<(f64, f32, f32)> = (0..40).map(|k| (k as f64 * STEP, if k < 20 { 0.25 } else { 0.75 }, 0.9)).collect();
        let msg = e.apply_reframe(id, &looks);
        assert!(msg.starts_with("Reframed"), "{msg}");
        let c = e.clip(id).unwrap();
        assert!(c.keys.is_empty(), "orange lane untouched");
        assert!(c.social_keys.len() >= 5);
        let first = c.social_keys.first().unwrap().x;
        let last = c.social_keys.last().unwrap().x;
        assert!(first > 0.1 && last < -0.1, "subject on the left: the clip moves right ({first}), then left ({last})");
        e.undo();
        assert!(e.clip(id).unwrap().social_keys.is_empty());
    }
}
