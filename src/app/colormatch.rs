// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Colour match: one clip's look brought to another's. A picture of each
//! (decoded in the background), the reference as it shows with its own
//! grade; then the clip's brightness, contrast, gamma, warmth, tint and
//! saturation are searched (its other settings stay) until its light levels
//! (dark, middle and bright parts), colour cast and colourfulness come out
//! like the reference's.

use super::editor::{Clip, Editor, TrackKind};
use super::videofx::{apply_rgb, VideoFx};
use crate::media::video::Image;
use std::sync::mpsc;

/// The pictures are matched this wide (plenty for averages; fast to grade).
const W: usize = 96;

/// What is compared: light at 5 / 50 / 95 % (0..1), the mean colour
/// difference (Cb, Cr) and the mean colourfulness.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub lo: f32,
    pub mid: f32,
    pub hi: f32,
    pub u: f32,
    pub v: f32,
    pub sat: f32,
}

pub fn stats(px: &[u32]) -> Stats {
    if px.is_empty() {
        return Stats::default();
    }
    let mut hist = [0u32; 256];
    let (mut su, mut sv, mut ss) = (0f64, 0f64, 0f64);
    for p in px {
        let (r, g, b) = (((p >> 16) & 255) as f32 / 255.0, ((p >> 8) & 255) as f32 / 255.0, (p & 255) as f32 / 255.0);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (u, v) = ((b - y) / 1.8556, (r - y) / 1.5748);
        hist[(y * 255.0).round().clamp(0.0, 255.0) as usize] += 1;
        su += u as f64;
        sv += v as f64;
        ss += (u * u + v * v).sqrt() as f64;
    }
    let n = px.len() as f64;
    let pct = |q: f64| {
        let want = (q * n).ceil().max(1.0) as u32;
        let mut acc = 0;
        for (i, c) in hist.iter().enumerate() {
            acc += c;
            if acc >= want {
                return i as f32 / 255.0;
            }
        }
        1.0
    };
    Stats { lo: pct(0.05), mid: pct(0.5), hi: pct(0.95), u: (su / n) as f32, v: (sv / n) as f32, sat: (ss / n) as f32 }
}

fn cost(a: &Stats, b: &Stats) -> f32 {
    let d = |x: f32, y: f32, w: f32| w * (x - y) * (x - y);
    d(a.lo, b.lo, 1.0) + d(a.mid, b.mid, 1.5) + d(a.hi, b.hi, 1.0) + d(a.u, b.u, 8.0) + d(a.v, b.v, 8.0) + d(a.sat, b.sat, 4.0)
}

/// A small copy of `im` (W wide), so each try is quick.
pub fn small(im: &Image) -> Image {
    let w = im.w.clamp(1, W);
    let h = (im.h * w / im.w.max(1)).max(1);
    Image { w, h, px: (0..w * h).map(|i| im.px[((i / w) * im.h / h) * im.w + (i % w) * im.w / w]).collect() }
}

/// `base` (the clip's own grade) with the settings changed that bring
/// picture `im` closest to `target`.
pub fn matched(base: &VideoFx, im: &Image, target: &Stats) -> VideoFx {
    let im = small(im);
    let eval = |fx: &VideoFx| cost(&stats(&apply_rgb(fx, &im, W).0), target);
    let mut fx = base.clone();
    let mut best = eval(&fx);
    // (getter / setter, range, first step) per setting.
    type Get = fn(&VideoFx) -> f32;
    type Set = fn(&mut VideoFx, f32);
    let knobs: [(Get, Set, f32, f32, f32); 6] = [
        (|f| f.brightness, |f, v| f.brightness = v, -0.5, 0.5, 0.1),
        (|f| f.contrast, |f, v| f.contrast = v, 0.4, 1.8, 0.2),
        (|f| f.gamma, |f, v| f.gamma = v, 0.5, 2.0, 0.2),
        (|f| f.warmth, |f, v| f.warmth = v, -1.0, 1.0, 0.25),
        (|f| f.tint, |f, v| f.tint = v, -1.0, 1.0, 0.25),
        (|f| f.saturation, |f, v| f.saturation = v, 0.0, 2.0, 0.25),
    ];
    let mut steps: Vec<f32> = knobs.iter().map(|k| k.4).collect();
    for _ in 0..12 {
        let mut moved = false;
        for (k, (get, set, lo, hi, _)) in knobs.iter().enumerate() {
            for dir in [1.0f32, -1.0] {
                // Keep going while it helps.
                loop {
                    let v = (get(&fx) + dir * steps[k]).clamp(*lo, *hi);
                    if (v - get(&fx)).abs() < 1e-6 {
                        break;
                    }
                    let mut t = fx.clone();
                    set(&mut t, v);
                    let c = eval(&t);
                    if c + 1e-7 < best {
                        fx = t;
                        best = c;
                        moved = true;
                    } else {
                        break;
                    }
                }
            }
        }
        if !moved {
            for s in steps.iter_mut() {
                *s *= 0.5;
            }
            if steps[0] < 0.004 {
                break;
            }
        }
    }
    // Tidy numbers (the Inspector shows them).
    let r = |v: f32| (v * 100.0).round() / 100.0;
    fx.brightness = r(fx.brightness);
    fx.contrast = r(fx.contrast);
    fx.gamma = r(fx.gamma);
    fx.warmth = r(fx.warmth);
    fx.tint = r(fx.tint);
    fx.saturation = r(fx.saturation);
    fx
}

/// A colour match being worked out in the background.
pub struct MatchJob {
    pub clip: u64,
    pub reference: u64,
    rx: mpsc::Receiver<Result<VideoFx, String>>,
}

impl MatchJob {
    fn poll(&self) -> Option<Option<Result<VideoFx, String>>> {
        super::job::finished(&self.rx)
    }
}

/// The picture shown in the middle of `c` (its footage time), with `c`'s file.
fn frame_of(ed: &Editor, c: &Clip) -> Option<(std::path::PathBuf, usize, f64)> {
    let m = ed.media_item(c.media)?;
    Some((m.info.path.clone(), c.stream, c.src_at(c.start + c.dur / 2.0).max(0.0)))
}

impl Editor {
    /// Match colours from a menu or key: the selected video clip (else the
    /// top one under the playhead) to its reference.
    pub fn match_colours_cmd(&mut self) -> String {
        let t = self.program.position;
        let sel = self.clips.iter().filter(|c| c.kind == TrackKind::Video && self.selected.contains(&c.id)).collect::<Vec<_>>();
        // Two selected: the later one is matched to the earlier one.
        let target = if sel.len() >= 2 {
            sel.iter().max_by(|a, b| a.start.total_cmp(&b.start)).map(|c| c.id)
        } else {
            sel.first().map(|c| c.id).or_else(|| self.clips.iter().filter(|c| c.kind == TrackKind::Video && c.start <= t && t < c.end()).min_by_key(|c| c.track).map(|c| c.id))
        };
        let Some(id) = target else { return "Select the video clip to change (and the one to match, or it matches the clip before it)".into() };
        match self.match_reference(id) {
            Some(r) => self.start_color_match(id, r),
            None => "Nothing to match to: select a second video clip, or use a clip with one before it".into(),
        }
    }

    /// The reference for matching video clip `id`: another selected video
    /// clip, else the clip before it on its track (else on any video track).
    pub fn match_reference(&self, id: u64) -> Option<u64> {
        let c = self.clip(id)?;
        let video = |o: &&Clip| o.kind == TrackKind::Video && o.id != id && o.link != c.link && o.speed >= 0.0;
        if let Some(o) = self.clips.iter().filter(video).find(|o| self.selected.contains(&o.id)) {
            return Some(o.id);
        }
        let before = |same: bool| self.clips.iter().filter(video).filter(|o| (!same || o.track == c.track) && o.end() <= c.start + 1e-6).max_by(|a, b| a.end().total_cmp(&b.end())).map(|o| o.id);
        before(true).or_else(|| before(false))
    }

    /// Starts matching video clip `id`'s colours to clip `reference`'s.
    pub fn start_color_match(&mut self, id: u64, reference: u64) -> String {
        if self.color_match.is_some() {
            return "A colour match is already being worked out".into();
        }
        let (Some(c), Some(r)) = (self.clip(id).cloned(), self.clip(reference).cloned()) else { return String::new() };
        if c.kind != TrackKind::Video || r.kind != TrackKind::Video {
            return "Colour match works on video clips".into();
        }
        if self.is_locked(&c) {
            return "That clip is on a locked channel".into();
        }
        let (Some(a), Some(b)) = (frame_of(self, &c), frame_of(self, &r)) else { return "A clip's file isn't in the project".into() };
        let (base, rfx) = (c.vfx.clone(), r.vfx.clone());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let get = |(p, s, t): &(std::path::PathBuf, usize, f64)| crate::media::video::poster_frame(p, *s, *t).map(|f| {
                let i = f.rgb();
                Image { w: i.w, h: i.h, px: i.px.clone() }
            }).map_err(|e| e.to_string());
            let res = (|| {
                let ref_im = get(&b)?;
                let im = get(&a)?;
                let target = stats(&apply_rgb(&rfx, &small(&ref_im), W).0);
                // A black (or flat) picture there is nothing to match to.
                if target.hi < 0.06 || target.hi - target.lo < 0.03 {
                    return Err("the clip to match is black or flat in its middle (pick another clip, or move it)".to_string());
                }
                let own = stats(&small(&im).px);
                if own.hi < 0.06 || own.hi - own.lo < 0.03 {
                    return Err("this clip is black or flat in its middle".to_string());
                }
                Ok(matched(&base, &im, &target))
            })();
            let _ = tx.send(res);
        });
        self.color_match = Some(MatchJob { clip: id, reference, rx });
        format!("Matching the colours of {} to {}...", c.label, r.label)
    }

    /// A finished colour match: the clip's grade set (one undo step).
    pub fn poll_color_match(&mut self) -> Option<String> {
        let Some(res) = self.color_match.as_ref()?.poll()? else {
            self.color_match = None;
            return Some(super::job::stopped("Matching the colours"));
        };
        let job = self.color_match.take()?;
        Some(match res {
            Err(e) => format!("Couldn't match the colours: {e}"),
            Ok(fx) => match self.clips.iter().position(|c| c.id == job.clip) {
                None => "The clip went while its colours were being matched".into(),
                Some(i) => {
                    self.record_edit("Colour match");
                    self.clips[i].vfx = fx;
                    let rl = self.clip(job.reference).map(|c| c.label.clone()).unwrap_or_default();
                    format!("Matched the colours to {rl} (brightness, contrast, gamma, warmth, tint and saturation in the Inspector; one undo takes it back)")
                }
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(f: impl Fn(f32, f32) -> (f32, f32, f32)) -> Image {
        let (w, h) = (160, 90);
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                let (r, g, b) = f(x, y);
                let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
                0xFF00_0000 | c(r) << 16 | c(g) << 8 | c(b)
            })
            .collect();
        Image { w, h, px }
    }

    /// Real footage: TIEPHOID_CM_A=<file>@<secs> TIEPHOID_CM_B=<file>@<secs>
    /// TIEPHOID_CM_OUT=<raw RGBA> (3 x 320 wide: A, A matched to B, B).
    #[test]
    fn match_real_footage() {
        let (Ok(a), Ok(b), Ok(out)) = (std::env::var("TIEPHOID_CM_A"), std::env::var("TIEPHOID_CM_B"), std::env::var("TIEPHOID_CM_OUT")) else { return };
        let grab = |v: &str| {
            let (f, t) = v.rsplit_once('@').unwrap();
            let p = std::path::Path::new(f);
            let info = crate::media::probe(p).unwrap();
            let st = info.video().unwrap().index;
            let fr = crate::media::video::poster_frame(p, st, t.parse().unwrap()).unwrap();
            let i = fr.rgb();
            Image { w: i.w, h: i.h, px: i.px.clone() }
        };
        let (ia, ib) = (grab(&a), grab(&b));
        let target = stats(&small(&ib).px);
        let t0 = std::time::Instant::now();
        let fx = matched(&VideoFx::default(), &ia, &target);
        eprintln!("matched in {:?}: {fx:?}", t0.elapsed());
        eprintln!("A {:?}
B {:?}
A matched {:?}", stats(&small(&ia).px), target, stats(&apply_rgb(&fx, &small(&ia), W).0));
        let w = 320;
        let (pa, wa, ha) = apply_rgb(&VideoFx::default(), &ia, w);
        let (pm, _, _) = apply_rgb(&fx, &ia, w);
        let (pb, wb, hb) = apply_rgb(&VideoFx::default(), &ib, w);
        let h = ha.max(hb);
        let mut img = vec![0u8; 3 * w * h * 4];
        for (k, (px, pw, ph)) in [(&pa, wa, ha), (&pm, wa, ha), (&pb, wb, hb)].into_iter().enumerate() {
            for y in 0..ph {
                for x in 0..pw {
                    let v = px[y * pw + x];
                    let o = (y * 3 * w + k * w + x) * 4;
                    img[o..o + 4].copy_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]);
                }
            }
        }
        std::fs::write(&out, &img).unwrap();
        eprintln!("{} x {h}", 3 * w);
    }

    /// A scene, and the same scene darker, flatter and bluer: matching the
    /// second to the first brings its levels, cast and colour back close.
    #[test]
    fn a_dull_blue_shot_matches_a_warm_one() {
        let scene = |x: f32, y: f32| (0.15 + 0.7 * x, 0.1 + 0.6 * y * x, 0.1 + 0.4 * (1.0 - x));
        let good = picture(scene);
        let dull = picture(|x, y| {
            let (r, g, b) = scene(x, y);
            let m = (r + g + b) / 3.0;
            let flat = |v: f32| 0.25 + (m + (v - m) * 0.5 - 0.5) * 0.6;
            (flat(r) * 0.9, flat(g) * 0.95, flat(b) * 1.15)
        });
        let target = stats(&small(&good).px);
        let before = stats(&small(&dull).px);
        let fx = matched(&VideoFx::default(), &dull, &target);
        let after = stats(&apply_rgb(&fx, &small(&dull), W).0);
        assert!(cost(&after, &target) < cost(&before, &target) * 0.15, "{before:?} -> {after:?} vs {target:?} with {fx:?}");
        assert!((after.mid - target.mid).abs() < 0.05, "{after:?} {target:?}");
        assert!(fx.warmth > 0.0, "the blue cast is warmed: {fx:?}");
        assert!((after.sat - target.sat).abs() < (before.sat - target.sat).abs() * 0.3, "the dull shot gets its colour back: {after:?} {target:?}");
        // The clip's other settings stay.
        let base = VideoFx { blur: 3.0, ..VideoFx::default() };
        assert_eq!(matched(&base, &dull, &target).blur, 3.0);
    }
}
