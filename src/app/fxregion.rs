// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Effects placed over part of a track: a sound effect or a picture effect
//! (or a colour grade, the "colour floater") from one time to another, eased
//! in and out. They live on the track, so they move with it.
//!
//! Lengthening a region never stretches its effect: a spin keeps its speed,
//! a stutter its rhythm; a fly-by passes again (back the other way) every
//! `CYCLE` seconds. The effect is mixed in over `fade_in` and out over
//! `fade_out` (eased), so it starts and stops smoothly.

use super::audiofx::{AudioFx, FxState};
use super::videofx::VideoFx;
use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};

/// A new region's length (seconds).
pub const DEFAULT_LEN: f64 = 3.0;
/// A new region's fades (seconds).
pub const DEFAULT_FADE: f64 = 0.5;
/// The shortest a region can be.
pub const MIN_LEN: f64 = 0.2;
/// One pass of an effect that goes somewhere (a fly-by): it goes back and
/// forth this often in a longer region.
pub const CYCLE: f32 = 3.0;

#[derive(Clone, Debug, PartialEq)]
pub enum RegionFx {
    Audio(AudioFx),
    /// A grade added on top of the clips' own (default = no change).
    Video(VideoFx),
}

#[derive(Clone, Debug, PartialEq)]
pub struct FxRegion {
    /// Unique while the program runs (selection).
    pub id: u64,
    pub start: f64,
    pub end: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    /// What it is ("Spin around the head", "Colour floater").
    pub label: String,
    pub fx: RegionFx,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn new_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

impl FxRegion {
    pub fn new(label: &str, start: f64, len: f64, fx: RegionFx) -> FxRegion {
        let len = len.max(MIN_LEN);
        let f = DEFAULT_FADE.min(len / 4.0);
        FxRegion { id: new_id(), start: start.max(0.0), end: start.max(0.0) + len, fade_in: f, fade_out: f, label: clean_label(label), fx }
    }

    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    pub fn is_audio(&self) -> bool {
        matches!(self.fx, RegionFx::Audio(_))
    }

    /// How much of the effect is in at `t`: 0 outside, eased up over the fade
    /// in, 1 in the middle, eased down over the fade out.
    pub fn weight(&self, t: f64) -> f32 {
        if t <= self.start || t >= self.end {
            return 0.0;
        }
        let a = if self.fade_in > 1e-6 { ((t - self.start) / self.fade_in).min(1.0) } else { 1.0 };
        let b = if self.fade_out > 1e-6 { ((self.end - t) / self.fade_out).min(1.0) } else { 1.0 };
        let k = a.min(b).clamp(0.0, 1.0) as f32;
        k * k * (3.0 - 2.0 * k)
    }

    /// Keeps the length and fades sensible after an edit.
    pub fn tidy(&mut self) {
        self.start = self.start.max(0.0);
        if self.end < self.start + MIN_LEN {
            self.end = self.start + MIN_LEN;
        }
        let len = self.len();
        self.fade_in = self.fade_in.clamp(0.0, len);
        self.fade_out = self.fade_out.clamp(0.0, len - self.fade_in);
    }

    /// Saved as "start|end|fade in|fade out|A or V|label|effects".
    pub fn to_text(&self, afx: impl Fn(&AudioFx) -> String, vfx: impl Fn(&VideoFx) -> String) -> String {
        let (k, body) = match &self.fx {
            RegionFx::Audio(a) => ("A", afx(a)),
            RegionFx::Video(v) => ("V", vfx(v)),
        };
        format!("{}|{}|{}|{}|{k}|{}|{body}", self.start, self.end, self.fade_in, self.fade_out, clean_label(&self.label))
    }

    pub fn parse(s: &str, afx: impl Fn(&str) -> AudioFx, vfx: impl Fn(&str) -> VideoFx) -> Option<FxRegion> {
        let p: Vec<&str> = s.splitn(7, '|').collect();
        if p.len() < 7 {
            return None;
        }
        let f = |i: usize| p[i].parse::<f64>().ok().filter(|v| v.is_finite());
        let fx = match p[4] {
            "A" => RegionFx::Audio(afx(p[6])),
            "V" => RegionFx::Video(vfx(p[6])),
            _ => return None,
        };
        let mut r = FxRegion { id: new_id(), start: f(0)?, end: f(1)?, fade_in: f(2)?, fade_out: f(3)?, label: p[5].to_string(), fx };
        r.tidy();
        Some(r)
    }
}

/// Labels go in the project file between separators.
fn clean_label(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '|' | ';' | '\n' | '\r')).collect()
}

/// `r`'s grade added to `base`, `w` (0..1) of the way.
fn stack(base: &VideoFx, r: &VideoFx, w: f32) -> VideoFx {
    let add = |b: f32, v: f32, d: f32| b + (v - d) * w;
    let mul = |b: f32, v: f32| b * (1.0 + (v - 1.0) * w);
    VideoFx {
        brightness: add(base.brightness, r.brightness, 0.0).clamp(-1.0, 1.0),
        contrast: mul(base.contrast, r.contrast).clamp(0.0, 2.0),
        saturation: mul(base.saturation, r.saturation).clamp(0.0, 2.0),
        blur: add(base.blur, r.blur, 0.0).max(0.0),
        sharpen: add(base.sharpen, r.sharpen, 0.0).clamp(0.0, 2.0),
        warmth: add(base.warmth, r.warmth, 0.0).clamp(-1.0, 1.0),
        tint: add(base.tint, r.tint, 0.0).clamp(-1.0, 1.0),
        shadows: add(base.shadows, r.shadows, 0.0).clamp(-1.0, 1.0),
        highlights: add(base.highlights, r.highlights, 0.0).clamp(-1.0, 1.0),
        vibrance: add(base.vibrance, r.vibrance, 0.0).clamp(-1.0, 1.0),
        blacks: add(base.blacks, r.blacks, 0.0).clamp(-1.0, 1.0),
        whites: add(base.whites, r.whites, 0.0).clamp(-1.0, 1.0),
        pivot: add(base.pivot, r.pivot, 0.5).clamp(0.2, 0.8),
        lift: add(base.lift, r.lift, 0.0).clamp(-0.5, 0.5),
        gamma: mul(base.gamma, r.gamma).clamp(0.5, 2.0),
        gain: mul(base.gain, r.gain).clamp(0.0, 2.0),
        wheels: std::array::from_fn(|k| add(base.wheels[k], r.wheels[k], 0.0).clamp(-1.0, 1.0)),
        curve: std::array::from_fn(|k| add(base.curve[k], r.curve[k], super::videofx::CURVE_STRAIGHT[k]).clamp(-0.5, 1.5)),
        // The region's LUT fades in by its mix (not switched on half-way).
        lut: if base.lut.is_empty() { r.lut.clone() } else { base.lut.clone() },
        lut_mix: if base.lut.is_empty() { r.lut_mix * w } else { base.lut_mix },
        qual: if base.qual[1] > 0.0 || r.qual[1] <= 0.0 { base.qual } else { [r.qual[0], r.qual[1], r.qual[2] * w, r.qual[3] * w, r.qual[4] * w, r.qual[5]] },
        mask: base.mask,
    }
}

/// The grade a clip on a track with `regions` gets at timeline time `t`:
/// its own, plus each picture region there (eased in and out).
pub fn grade_at<'a>(base: &'a VideoFx, regions: &[FxRegion], t: f64) -> Cow<'a, VideoFx> {
    let mut out = Cow::Borrowed(base);
    for g in regions {
        if let RegionFx::Video(v) = &g.fx {
            let w = g.weight(t);
            if w > 0.0 {
                out = Cow::Owned(stack(&out, v, w));
            }
        }
    }
    out
}

/// The adjustment layers' grades at `t`: (track, grade) for each enabled video
/// track marked Adjustment whose placed picture effects change anything there,
/// lowest track first (tracks with a larger index are drawn lower). Each grades
/// the picture made of everything below it, as one picture.
pub fn adjustment_grades(tracks: &[super::editor::Track], t: f64) -> Vec<(usize, VideoFx)> {
    let mut v: Vec<(usize, VideoFx)> = tracks
        .iter()
        .enumerate()
        .filter(|(_, tr)| tr.adjust && tr.enabled && tr.kind == super::editor::TrackKind::Video)
        .map(|(j, tr)| (j, grade_at(&VideoFx::default(), &tr.fx, t).into_owned()))
        .filter(|(_, g)| !g.is_empty())
        .collect();
    v.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
    v
}

/// The track a shot's picture comes from (a transition: its outgoing clip's).
pub fn shot_track(shot: &super::transitions::Shot) -> Option<usize> {
    use super::transitions::Shot;
    match shot {
        Shot::None => None,
        Shot::One(c, _) | Shot::Fade { clip: (c, _), .. } => Some(c.track),
        Shot::Mix { a, .. } => Some(a.0.track),
    }
}

/// Each track's placed effects with those of the adjustment tracks above it
/// (`adjust[t]`: track t is an enabled adjustment video track; tracks with a
/// smaller index are drawn above). Indexed like `regs`.
#[cfg(test)]
pub fn with_adjustments(regs: &[Vec<FxRegion>], adjust: &[bool]) -> Vec<Vec<FxRegion>> {
    (0..regs.len())
        .map(|t| {
            let mut v = regs[t].clone();
            for (j, r) in regs.iter().enumerate().take(t) {
                if adjust.get(j).copied().unwrap_or(false) {
                    v.extend(r.iter().filter(|g| !g.is_audio()).cloned());
                }
            }
            v
        })
        .collect()
}

/// A sound region as the mixer runs it: its effect's state and a scratch buffer.
#[derive(Clone, Debug)]
pub struct AudioRegion {
    pub r: FxRegion,
    pub fx: AudioFx,
    pub st: FxState,
    pub wet: Vec<f32>,
    /// It was running in the last block (its filters carry on).
    pub live: bool,
}

impl AudioRegion {
    pub fn new(r: &FxRegion) -> Option<AudioRegion> {
        match &r.fx {
            RegionFx::Audio(a) if !a.is_empty() => Some(AudioRegion { r: r.clone(), fx: a.clone(), st: Default::default(), wet: Vec::new(), live: false }),
            _ => None,
        }
    }

    /// Mixes the effect into `out` (interleaved stereo, timeline frames from
    /// `lo` at `rate`) where the region is.
    pub fn run(&mut self, lo: i64, out: &mut [f32], rate: u32) {
        let n = out.len() / 2;
        let rf = rate as f64;
        let (a, b) = ((self.r.start * rf).round() as i64, (self.r.end * rf).round() as i64);
        if lo + n as i64 <= a || lo >= b {
            if self.live {
                self.st = Default::default();
                self.live = false;
            }
            return;
        }
        self.live = true;
        self.wet.clear();
        self.wet.extend_from_slice(out);
        super::audiofx::process_in(&self.fx, &mut self.st, &mut self.wet, lo - a, b - a, rate, Some(CYCLE));
        for i in 0..n {
            let w = self.r.weight((lo + i as i64) as f64 / rf);
            if w > 0.0 {
                for c in 0..2 {
                    let d = out[i * 2 + c];
                    out[i * 2 + c] = d + (self.wet[i * 2 + c] - d) * w;
                }
            }
        }
    }
}

#[cfg(test)]
mod adjustment_tests {
    use crate::app::editor::{tests_support, Editor, TrackKind};

    /// An adjustment layer grades the clips under it (not those on tracks
    /// above it), kept in the project, one undo step.
    #[test]
    fn an_adjustment_layer_grades_what_is_under_it() {
        let mut e = Editor::default();
        let m = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(m, 0.0, None);
        let n = e.tracks.len();
        let msg = e.add_adjustment_layer();
        assert!(msg.starts_with("Adjustment layer"), "{msg}");
        let at = e.tracks.iter().position(|t| t.adjust).unwrap();
        let id = e.fx_sel.unwrap();
        if let super::RegionFx::Video(v) = &mut e.tracks[at].fx.iter_mut().find(|g| g.id == id).unwrap().fx {
            v.saturation = 0.0;
        }
        let clip = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        assert!(clip.track > at, "the clip is under the layer");
        let regs: Vec<Vec<super::FxRegion>> = e.tracks.iter().map(|t| t.fx.clone()).collect();
        let adj: Vec<bool> = e.tracks.iter().map(|t| t.adjust).collect();
        let all = super::with_adjustments(&regs, &adj);
        assert_eq!(super::grade_at(&clip.vfx, &all[clip.track], 5.0).saturation, 0.0, "under it: black and white");
        // A track above the layer is untouched.
        let above = super::with_adjustments(&regs, &adj);
        assert!(at == 0 || above[0].is_empty());
        // As one picture: the layer's grade at its place in the stack, for the compositor.
        let g = super::adjustment_grades(&e.tracks, 5.0);
        assert_eq!(g.len(), 1);
        assert_eq!((g[0].0, g[0].1.saturation), (at, 0.0));
        assert!(super::adjustment_grades(&e.tracks, 50.0).is_empty(), "nothing where the layer doesn't reach");
        e.tracks[at].enabled = false;
        assert!(super::adjustment_grades(&e.tracks, 5.0).is_empty(), "a hidden layer grades nothing");
        e.tracks[at].enabled = true;
        // Saved and read back.
        let mut back = Editor::default();
        back.load_project_text(&e.project_text(None, false), None).unwrap();
        assert!(back.tracks.iter().any(|t| t.adjust && t.fx.len() == 1));
        e.undo();
        assert_eq!(e.tracks.len(), n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weight_eases_in_and_out() {
        let r = FxRegion::new("x", 1.0, 3.0, RegionFx::Video(VideoFx::default()));
        assert_eq!(r.weight(0.5), 0.0);
        assert_eq!(r.weight(4.5), 0.0);
        assert!((r.weight(2.5) - 1.0).abs() < 1e-6);
        let a = r.weight(1.1);
        let b = r.weight(1.3);
        assert!(a > 0.0 && a < b && b < 1.0, "{a} {b}");
    }

    #[test]
    fn grade_stacks_on_the_clip_and_fades() {
        let base = VideoFx { saturation: 1.2, ..Default::default() };
        let g = FxRegion::new("c", 0.0, 4.0, RegionFx::Video(VideoFx { blur: 10.0, saturation: 0.5, ..Default::default() }));
        let mid = grade_at(&base, std::slice::from_ref(&g), 2.0);
        assert!((mid.blur - 10.0).abs() < 1e-4 && (mid.saturation - 0.6).abs() < 1e-4, "{mid:?}");
        let edge = grade_at(&base, std::slice::from_ref(&g), 0.1);
        assert!(edge.blur > 0.0 && edge.blur < 5.0, "{edge:?}");
        assert!(matches!(grade_at(&base, &[g], 5.0), Cow::Borrowed(_)));
    }

    #[test]
    fn a_longer_region_repeats_the_effect_without_stretching_it() {
        // A spin at 1 cycle / s: the same left / right at the same moment
        // into the region whether it is 3 s or 6 s long.
        let rate = 8000u32;
        let mk = |len: f64| {
            let fx = AudioFx { space: Some((0, 1.0)), ..Default::default() };
            let mut a = AudioRegion::new(&FxRegion::new("spin", 0.0, len, RegionFx::Audio(fx))).unwrap();
            let n = (len * rate as f64) as usize;
            let mut buf: Vec<f32> = (0..n).flat_map(|_| [0.5f32, 0.5]).collect();
            for (k, ch) in buf.chunks_mut(1024).enumerate() {
                a.run(k as i64 * 512, ch, rate);
            }
            buf
        };
        let (short, long) = (mk(3.0), mk(6.0));
        // 1.25 s in (both past the fade in, the short one not yet fading out).
        let i = (1.25 * rate as f64) as usize * 2;
        assert!((short[i] - long[i]).abs() < 1e-4 && (short[i + 1] - long[i + 1]).abs() < 1e-4);
        // And the long one keeps spinning: at 4.25 s it is where it was at 1.25 s.
        let j = (4.25 * rate as f64) as usize * 2;
        assert!((long[j] - long[i]).abs() < 1e-3, "{} {}", long[j], long[i]);
        // Before the region and in its fade, less of the effect.
        assert!((short[2] - 0.5).abs() < 0.05);
    }

    #[test]
    fn fly_by_goes_back_and_forth_in_a_long_region() {
        let mut fx = AudioFx { space: Some((3, 0.0)), ..Default::default() };
        let rate = 1000u32;
        let mut buf: Vec<f32> = (0..9000).flat_map(|_| [0.5f32, 0.5]).collect();
        super::super::audiofx::process_in(&fx, &mut FxState::default(), &mut buf, 0, 9000, rate, Some(CYCLE));
        // Left at the start of each pass to the right, right at its end; back again.
        let lr = |t: f32| {
            let i = (t * rate as f32) as usize * 2;
            buf[i + 1] - buf[i]
        };
        assert!(lr(0.1) < 0.0 && lr(2.9) > 0.0, "first pass left to right");
        assert!(lr(3.1) > 0.0 && lr(5.9) < 0.0, "then back right to left");
        fx.space = None;
        assert!(fx.is_empty());
    }

    #[test]
    fn saves_and_loads() {
        let g = FxRegion::new("Colour floater", 2.0, 3.0, RegionFx::Video(VideoFx { blur: 6.0, ..Default::default() }));
        let t = g.to_text(|_| String::new(), |v| v.blur.to_string());
        let b = FxRegion::parse(&t, |_| AudioFx::default(), |s| VideoFx { blur: s.parse().unwrap(), ..Default::default() }).unwrap();
        assert_eq!((b.start, b.end, b.fade_in, b.fade_out, b.label.as_str()), (g.start, g.end, g.fade_in, g.fade_out, "Colour floater"));
        assert_eq!(b.fx, g.fx);
    }
}
