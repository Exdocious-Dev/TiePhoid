// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Compositing: each video clip can be moved, scaled, cropped and made
//! see-through, and the video tracks are layered (the top track over the ones
//! below), in export (planar Y'CbCr 4:2:0) and preview (RGB) alike.
//!
//! Only what can show is drawn: going down from the top track, a layer that
//! fills the frame (no transform, fully opaque) hides everything under it.

use super::editor::{Clip, TrackKind};
use super::transitions::{shot_at, Shot};
use std::cell::Cell;

thread_local! {
    /// When true, placement / look sample orange keys and blue social keys together
    /// (social export). Normal preview and normal export leave this false so
    /// social keys never affect the main picture.
    static SOCIAL_COMPOSE: Cell<bool> = const { Cell::new(false) };
}

/// Run `f` with social (blue) keyframes included in `keyed` / `keyed_fx`.
pub fn with_social_keys<R>(on: bool, f: impl FnOnce() -> R) -> R {
    SOCIAL_COMPOSE.with(|c| {
        let prev = c.replace(on);
        let r = f();
        c.set(prev);
        r
    })
}

/// Set social compose for the current thread (export job start / end).
pub fn set_social_compose(on: bool) {
    SOCIAL_COMPOSE.with(|c| c.set(on));
}

fn social_compose() -> bool {
    SOCIAL_COMPOSE.with(|c| c.get())
}

/// Where and how a clip's picture sits in the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    /// Centre offset as a share of the frame width / height (0 = centred).
    pub x: f32,
    pub y: f32,
    /// Size (1 = fills the frame as before).
    pub scale: f32,
    /// Cropped share of each side: left, top, right, bottom (0..0.5).
    pub crop: [f32; 4],
    /// 0 (invisible) .. 1 (solid).
    pub opacity: f32,
    /// How it combines with what's below: 0 normal, 1 screen (glow), 2 add,
    /// 3 multiply, 4 overlay, 5 darken, 6 lighten (see `BLENDS`).
    pub blend: u8,
    /// Animation at the start / end: 0 none, 1 fade, 2 slide from / to the
    /// left, 3 right, 4 top, 5 bottom, 6 zoom (pop).
    pub anim_in: u8,
    pub anim_out: u8,
    /// Animation length (seconds).
    pub anim_dur: f32,
    /// Green / blue screen: that colour turns see-through.
    pub key: Option<ChromaKey>,
    /// Turned clockwise this many degrees about its centre.
    pub rot: f32,
    /// Rows shifted sideways by this share of the width per height below the
    /// middle (stabilization's rolling-shutter correction; not saved).
    pub shear: f32,
    /// A shape that limits where the picture shows (on the picture itself).
    pub mask: Option<Mask>,
}

/// A mask: a rectangle or an ellipse on the clip's picture (centre and size
/// as shares of it), a soft edge, and inside-out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mask {
    pub ellipse: bool,
    pub cx: f32,
    pub cy: f32,
    pub w: f32,
    pub h: f32,
    /// Soft edge width (share of the picture, 0..0.5).
    pub feather: f32,
    pub invert: bool,
    /// A path instead: its points (picture shares), the first `n` used (3..8; 0 = a shape above).
    pub pts: [(f32, f32); 8],
    pub n: u8,
    /// A second shape combined with this one: (how: 1 add, 2 cut out, 3 overlap
    /// only; 0 = none), centre, size, ellipse.
    pub second: (u8, f32, f32, f32, f32, bool),
}

impl Mask {
    pub fn new(ellipse: bool) -> Mask {
        Mask { ellipse, cx: 0.5, cy: 0.5, w: 0.6, h: 0.6, feather: 0.05, invert: false, pts: [(0.0, 0.0); 8], n: 0, second: (0, 0.5, 0.5, 0.3, 0.3, true) }
    }

    /// Part way (`e` 0..1) from this shape to `q` (keyframes): place, size and
    /// soft edge glide; paths with the same number of points glide too.
    pub fn lerp(&self, q: &Mask, e: f32) -> Mask {
        let l = |a: f32, b: f32| a + (b - a) * e;
        Mask {
            cx: l(self.cx, q.cx),
            cy: l(self.cy, q.cy),
            w: l(self.w, q.w),
            h: l(self.h, q.h),
            feather: l(self.feather, q.feather),
            pts: if self.n == q.n { std::array::from_fn(|k| (l(self.pts[k].0, q.pts[k].0), l(self.pts[k].1, q.pts[k].1))) } else { self.pts },
            ..*self
        }
    }

    /// A path mask: a diamond in the middle to start from.
    pub fn path() -> Mask {
        let mut m = Mask::new(false);
        m.n = 4;
        m.pts[..4].copy_from_slice(&[(0.5, 0.2), (0.8, 0.5), (0.5, 0.8), (0.2, 0.5)]);
        m
    }

    /// The path's points in use.
    pub fn points(&self) -> &[(f32, f32)] {
        &self.pts[..(self.n as usize).min(8)]
    }

    /// Adds a point half-way between the last and the first (up to 8).
    pub fn add_point(&mut self) {
        let n = self.n as usize;
        if (3..8).contains(&n) {
            let (a, b) = (self.pts[n - 1], self.pts[0]);
            self.pts[n] = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            self.n += 1;
        }
    }

    /// How much of picture point (u, v) shows (0..1), with the second shape combined.
    #[inline]
    pub fn alpha(&self, u: f32, v: f32) -> f32 {
        let (op, cx, cy, w, h, ellipse) = self.second;
        if op == 0 {
            return self.alpha_one(u, v);
        }
        // Both shapes before inverting, combined, then inverted as a whole.
        let first = Mask { invert: false, second: (0, 0.0, 0.0, 0.0, 0.0, false), ..*self };
        let other = Mask { ellipse, cx, cy, w, h, feather: self.feather, invert: false, pts: self.pts, n: 0, second: (0, 0.0, 0.0, 0.0, 0.0, false) };
        let (a, b) = (first.alpha_one(u, v), other.alpha_one(u, v));
        let m = match op {
            1 => a.max(b),
            2 => a * (1.0 - b),
            _ => a.min(b),
        };
        if self.invert {
            1.0 - m
        } else {
            m
        }
    }

    #[inline]
    fn alpha_one(&self, u: f32, v: f32) -> f32 {
        let (hw, hh) = ((self.w / 2.0).max(1e-4), (self.h / 2.0).max(1e-4));
        // Signed distance to the edge (negative inside), in picture units.
        let d = if self.n >= 3 {
            let p = self.points();
            let mut inside = false;
            let mut best = f32::MAX;
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                if (a.1 > v) != (b.1 > v) && u < a.0 + (v - a.1) * (b.0 - a.0) / (b.1 - a.1) {
                    inside = !inside;
                }
                // Distance to this edge.
                let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                let t = (((u - a.0) * ex + (v - a.1) * ey) / (ex * ex + ey * ey).max(1e-12)).clamp(0.0, 1.0);
                let (dx, dy) = (u - a.0 - t * ex, v - a.1 - t * ey);
                best = best.min((dx * dx + dy * dy).sqrt());
            }
            if inside {
                -best
            } else {
                best
            }
        } else if self.ellipse {
            let (x, y) = ((u - self.cx) / hw, (v - self.cy) / hh);
            ((x * x + y * y).sqrt() - 1.0) * hw.min(hh)
        } else {
            ((u - self.cx).abs() - hw).max((v - self.cy).abs() - hh)
        };
        let a = if self.feather > 0.0 { (0.5 - d / self.feather).clamp(0.0, 1.0) } else if d <= 0.0 { 1.0 } else { 0.0 };
        if self.invert {
            1.0 - a
        } else {
            a
        }
    }
}

impl Default for Transform {
    fn default() -> Self {
        Transform { x: 0.0, y: 0.0, scale: 1.0, crop: [0.0; 4], opacity: 1.0, blend: 0, anim_in: 0, anim_out: 0, anim_dur: 0.5, key: None, rot: 0.0, shear: 0.0, mask: None }
    }
}

/// Chroma key: parts of the picture whose colour leans towards the key
/// colour (green or blue screen) turn see-through, with a soft edge; the
/// key colour's cast on what stays (spill) is taken out. Worked on the
/// colour difference (Cb / Cr, -0.5..0.5), so brightness doesn't matter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromaKey {
    /// The key colour's direction in Cb / Cr (unit length).
    pub dir: [f32; 2],
    /// How strongly a colour may lean towards the key and stay solid (0..0.4).
    pub tol: f32,
    /// Width of the soft edge between solid and see-through (0.01..0.3).
    pub soft: f32,
    /// How much of the key colour's cast is taken out (0..1).
    pub spill: f32,
}

impl ChromaKey {
    /// Pure green / blue (BT.709) as Cb / Cr directions.
    pub fn green() -> ChromaKey {
        ChromaKey::toward(-0.3854, -0.4542)
    }
    pub fn blue() -> ChromaKey {
        ChromaKey::toward(0.5, -0.0458)
    }
    pub(super) fn toward(cb: f32, cr: f32) -> ChromaKey {
        let l = (cb * cb + cr * cr).sqrt();
        ChromaKey { dir: [cb / l, cr / l], tol: 0.04, soft: 0.06, spill: 0.6 }
    }

    /// For a colour (Cb, Cr): how solid it stays (0..1) and its colour with
    /// the spill taken out.
    #[inline]
    pub fn key(&self, cb: f32, cr: f32) -> (f32, f32, f32) {
        let [dx, dy] = self.dir;
        let along = cb * dx + cr * dy;
        let across = (cr * dx - cb * dy).abs();
        // Leaning towards the key colour more than away from its line.
        let lean = along - across;
        let solid = ((self.tol + self.soft - lean) / self.soft.max(1e-3)).clamp(0.0, 1.0);
        let s = along.max(0.0) * self.spill;
        (solid, cb - dx * s, cr - dy * s)
    }
}

/// Blend mode names (index = `Transform::blend`).
pub const BLENDS: [&str; 7] = ["normal", "screen", "add", "multiply", "overlay", "darken", "lighten"];

/// One channel blended (0..1 each): `d` below, `s` the layer, by `mode`.
#[inline]
pub fn blend_ch(mode: u8, d: f32, s: f32) -> f32 {
    match mode {
        1 => 1.0 - (1.0 - d) * (1.0 - s),
        2 => (d + s).min(1.0),
        3 => d * s,
        4 => {
            if d < 0.5 {
                2.0 * d * s
            } else {
                1.0 - 2.0 * (1.0 - d) * (1.0 - s)
            }
        }
        5 => d.min(s),
        6 => d.max(s),
        _ => s,
    }
}

/// Animation names (index = kind).
pub const ANIMS: [&str; 7] = ["none", "fade", "slide (left)", "slide (right)", "slide (top)", "slide (bottom)", "zoom"];

impl Transform {
    pub fn is_identity(&self) -> bool {
        *self == Transform::default()
    }

    /// Fills the frame, solid, normal blend (whatever its animation settings):
    /// nothing under it shows.
    pub fn covers(&self) -> bool {
        self.x == 0.0 && self.y == 0.0 && self.scale == 1.0 && self.crop == [0.0; 4] && self.opacity >= 1.0 && self.blend == 0 && self.key.is_none() && self.rot == 0.0 && self.shear == 0.0 && self.mask.is_none()
    }

    /// The placement `amount` (0 = in place .. 1 = fully away) through animation `kind`.
    fn away(&self, kind: u8, a: f32) -> Transform {
        let mut t = *self;
        let off = 0.5 + self.scale / 2.0;
        let lerp = |from: f32, to: f32| from + (to - from) * a;
        match kind {
            1 => t.opacity *= 1.0 - a,
            2 => t.x = lerp(self.x, -off),
            3 => t.x = lerp(self.x, off),
            4 => t.y = lerp(self.y, -off),
            5 => t.y = lerp(self.y, off),
            6 => t.scale = (self.scale * (1.0 - a)).max(0.001),
            _ => {}
        }
        t
    }

    pub fn summary(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.rot != 0.0 {
            v.push(format!("Turned {:.0} deg", self.rot));
        }
        if let Some(m) = &self.mask {
            v.push(format!("{} mask{}", if m.n >= 3 { "Path" } else if m.ellipse { "Ellipse" } else { "Rectangle" }, if m.invert { " (inverted)" } else { "" }));
        }
        if self.scale != 1.0 {
            v.push(format!("Size {:.0}%", self.scale * 100.0));
        }
        if self.x != 0.0 || self.y != 0.0 {
            v.push(format!("Moved {:+.0}% / {:+.0}%", self.x * 100.0, self.y * 100.0));
        }
        if self.crop.iter().any(|c| *c > 0.0) {
            v.push("Cropped".into());
        }
        if self.opacity != 1.0 {
            v.push(format!("Opacity {:.0}%", self.opacity * 100.0));
        }
        if self.blend > 0 {
            v.push(format!("Blend: {}", BLENDS[(self.blend as usize).min(BLENDS.len() - 1)]));
        }
        if self.key.is_some() {
            v.push("Chroma key".into());
        }
        if self.anim_in > 0 {
            v.push(format!("In: {} {:.1} s", ANIMS[self.anim_in as usize % 7], self.anim_dur));
        }
        if self.anim_out > 0 {
            v.push(format!("Out: {} {:.1} s", ANIMS[self.anim_out as usize % 7], self.anim_dur));
        }
        v
    }

    /// The share of the frame [x0, y0, x1, y1] the picture covers.
    pub fn rect(&self) -> [f32; 4] {
        let s = self.scale;
        let (cx, cy) = (0.5 + self.x, 0.5 + self.y);
        let [l, t, r, b] = self.crop;
        [cx + (l - 0.5) * s, cy + (t - 0.5) * s, cx + (0.5 - r) * s, cy + (0.5 - b) * s]
    }

    /// The part of the frame [x0, y0, x1, y1] the picture covers, turned
    /// (a frame `aspect` = width / height wide).
    pub fn bounds(&self, aspect: f32) -> [f32; 4] {
        let r = self.rect();
        // (Sheared: wider by the most a row moves.)
        let r = if self.shear == 0.0 {
            r
        } else {
            let e = self.shear.abs() * 0.5 * self.scale;
            [r[0] - e, r[1], r[2] + e, r[3]]
        };
        if self.rot == 0.0 {
            return r;
        }
        let (cx, cy) = (0.5 + self.x, 0.5 + self.y);
        let (sn, cs) = self.rot.to_radians().sin_cos();
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (u, v) in [(r[0], r[1]), (r[2], r[1]), (r[0], r[3]), (r[2], r[3])] {
            let (dx, dy) = ((u - cx) * aspect, v - cy);
            let (rx, ry) = (dx * cs - dy * sn, dx * sn + dy * cs);
            let (pu, pv) = (cx + rx / aspect, cy + ry);
            b = [b[0].min(pu), b[1].min(pv), b[2].max(pu), b[3].max(pv)];
        }
        b
    }

    /// Frame point (u, v in 0..1) -> picture point, if the picture covers it
    /// (`aspect`: the frame's width / height, for turning).
    #[inline]
    pub(crate) fn source(&self, u: f32, v: f32, aspect: f32) -> Option<(f32, f32)> {
        let (u, v) = if self.rot == 0.0 {
            (u, v)
        } else {
            // Turn the point back about the picture's centre (in true proportions).
            let (cx, cy) = (0.5 + self.x, 0.5 + self.y);
            let (sn, cs) = self.rot.to_radians().sin_cos();
            let (dx, dy) = ((u - cx) * aspect, v - cy);
            (cx + (dx * cs + dy * sn) / aspect, cy + (-dx * sn + dy * cs))
        };
        let su = (u - 0.5 - self.x) / self.scale + 0.5;
        let sv = (v - 0.5 - self.y) / self.scale + 0.5;
        let su = if self.shear == 0.0 { su } else { su + self.shear * (sv - 0.5) };
        let [l, t, r, b] = self.crop;
        (su >= l && su < 1.0 - r && sv >= t && sv < 1.0 - b).then_some((su, sv))
    }
}

/// A clip's placement at timeline time `t`, its in / out animation applied
/// (ease-out cubic coming in, ease-in cubic going out).
pub fn xf_at(c: &Clip, t: f64) -> Transform {
    let mut x = xf_anim(&keyed(c, t), t - c.start, c.dur);
    // Stabilization: the steadying shift (a share of the picture, so of its
    // drawn size), turn and zoom, the rolling-shutter shear, and the zoom
    // that hides the edges.
    if let Some(st) = &c.stab {
        let k = st.at_all(c.src_at(t));
        x.scale *= st.zoom * k.scl.exp();
        x.x += k.dx * x.scale;
        x.y += k.dy * x.scale;
        x.rot += k.rot;
        x.shear += k.shear;
    }
    x
}

/// A keyframe: on source time `src` (so trims, splits, speed and reverse
/// keep it on the same picture), the placement and the look there.
#[derive(Clone, Debug, PartialEq)]
pub struct XfKey {
    pub src: f64,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub opacity: f32,
    pub crop: [f32; 4],
    /// Turn (degrees).
    pub rot: f32,
    /// Sound: volume (dB) and pan (-1 left .. 1 right) at this key.
    pub gain_db: f32,
    pub pan: f32,
    /// The clip's mask at this key (eased to the next key's when both have
    /// one); None = the clip's own mask.
    pub mask: Option<Mask>,
    /// The clip's picture settings (colour, blur, ...) at this key.
    pub fx: super::videofx::VideoFx,
}

impl XfKey {
    pub fn of(src: f64, x: &Transform, fx: &super::videofx::VideoFx) -> XfKey {
        XfKey { src, x: x.x, y: x.y, scale: x.scale, opacity: x.opacity, crop: x.crop, rot: x.rot, gain_db: 0.0, pan: 0.0, mask: x.mask, fx: fx.clone() }
    }
    fn put(&self, x: &mut Transform) {
        (x.x, x.y, x.scale, x.opacity, x.crop, x.rot) = (self.x, self.y, self.scale, self.opacity, self.crop, self.rot);
        if self.mask.is_some() {
            x.mask = self.mask;
        }
    }
}

/// Sample placement from one key lane onto `base`.
fn sample_place(keys: &[XfKey], base: &Transform, s: f64) -> Transform {
    let mut x = *base;
    if keys.is_empty() {
        return x;
    }
    let i = keys.partition_point(|k| k.src <= s);
    match (i.checked_sub(1).map(|j| &keys[j]), keys.get(i)) {
        (Some(a), Some(b)) if b.src > a.src => {
            let f = ((s - a.src) / (b.src - a.src)).clamp(0.0, 1.0) as f32;
            let e = f * f * (3.0 - 2.0 * f);
            let l = |p: f32, q: f32| p + (q - p) * e;
            x.x = l(a.x, b.x);
            x.y = l(a.y, b.y);
            x.scale = l(a.scale, b.scale);
            x.opacity = l(a.opacity, b.opacity);
            x.crop = std::array::from_fn(|k| l(a.crop[k], b.crop[k]));
            x.rot = l(a.rot, b.rot);
            x.mask = match (a.mask, b.mask) {
                (Some(p), Some(q)) => Some(p.lerp(&q, e)),
                (p, q) => p.or(q).or(x.mask),
            };
        }
        (Some(a), _) => a.put(&mut x),
        (None, Some(b)) => b.put(&mut x),
        (None, None) => {}
    }
    x
}

fn sample_fx(keys: &[XfKey], base: &super::videofx::VideoFx, s: f64) -> super::videofx::VideoFx {
    if keys.is_empty() {
        return base.clone();
    }
    let i = keys.partition_point(|k| k.src <= s);
    match (i.checked_sub(1).map(|j| &keys[j]), keys.get(i)) {
        (Some(a), Some(b)) if b.src > a.src => {
            let f = ((s - a.src) / (b.src - a.src)).clamp(0.0, 1.0) as f32;
            a.fx.lerp(&b.fx, f * f * (3.0 - 2.0 * f))
        }
        (Some(a), _) => a.fx.clone(),
        (None, Some(b)) => b.fx.clone(),
        (None, None) => base.clone(),
    }
}

/// Clip `c`'s placement at timeline time `t` with its keyframes (before any
/// in / out animation): the first key's values before it, the last's after,
/// eased in between. With [`with_social_keys`], orange and blue lanes compound
/// (blue framing on top of orange when both exist; either alone if only one).
pub fn keyed(c: &Clip, t: f64) -> Transform {
    let s = c.src_at(t);
    let orange = sample_place(&c.keys, &c.xf, s);
    if !social_compose() || c.social_keys.is_empty() {
        return orange;
    }
    if c.keys.is_empty() {
        return sample_place(&c.social_keys, &c.xf, s);
    }
    // Both lanes: keep orange opacity / mask defaults, overwrite framing from blue.
    let social = sample_place(&c.social_keys, &c.xf, s);
    let mut x = orange;
    x.x = social.x;
    x.y = social.y;
    x.scale = social.scale;
    x.crop = social.crop;
    x.rot = social.rot;
    if social.mask.is_some() {
        x.mask = social.mask;
    }
    x
}

/// Clip `c`'s picture settings at timeline time `t` with its keyframes
/// (eased between them like the placement). Social export compounds like
/// placement: orange look when present, else blue.
pub fn keyed_fx(c: &Clip, t: f64) -> super::videofx::VideoFx {
    let s = c.src_at(t);
    let orange = sample_fx(&c.keys, &c.vfx, s);
    if !social_compose() || c.social_keys.is_empty() {
        return orange;
    }
    if c.keys.is_empty() {
        return sample_fx(&c.social_keys, &c.vfx, s);
    }
    orange
}

/// Sets (or adds) clip `c`'s keyframe at timeline time `t` to placement `x`
/// and look `fx`; one at the same frame (`half` seconds of source) is replaced.
pub fn set_key(c: &mut Clip, t: f64, x: &Transform, fx: &super::videofx::VideoFx, half: f64) {
    let s = c.src_at(t);
    let (g, p) = keyed_sound(c, t);
    let k = XfKey { gain_db: g, pan: p, ..XfKey::of(s, x, fx) };
    match c.keys.iter().position(|o| (o.src - s).abs() <= half) {
        Some(i) => c.keys[i] = XfKey { src: c.keys[i].src, gain_db: c.keys[i].gain_db, pan: c.keys[i].pan, ..k },
        None => {
            c.keys.push(k);
            c.keys.sort_by(|a, b| a.src.total_cmp(&b.src));
        }
    }
}

/// Clip `c`'s keyed volume (dB) and pan at timeline time `t` (0, 0 without keys).
pub fn keyed_sound(c: &Clip, t: f64) -> (f32, f32) {
    if c.keys.is_empty() {
        return (0.0, 0.0);
    }
    let s = c.src_at(t);
    let i = c.keys.partition_point(|k| k.src <= s);
    match (i.checked_sub(1).map(|j| &c.keys[j]), c.keys.get(i)) {
        (Some(a), Some(b)) if b.src > a.src => {
            let f = ((s - a.src) / (b.src - a.src)).clamp(0.0, 1.0) as f32;
            let e = f * f * (3.0 - 2.0 * f);
            (a.gain_db + (b.gain_db - a.gain_db) * e, a.pan + (b.pan - a.pan) * e)
        }
        (Some(a), _) => (a.gain_db, a.pan),
        (None, Some(b)) => (b.gain_db, b.pan),
        (None, None) => (0.0, 0.0),
    }
}

/// Sets (or adds) clip `c`'s keyframe at `t` to volume `gain_db` and `pan`,
/// keeping its placement and look.
pub fn set_sound_key(c: &mut Clip, t: f64, gain_db: f32, pan: f32, half: f64) {
    let s = c.src_at(t);
    match c.keys.iter().position(|o| (o.src - s).abs() <= half) {
        Some(i) => (c.keys[i].gain_db, c.keys[i].pan) = (gain_db, pan),
        None => {
            let k = XfKey { gain_db, pan, ..XfKey::of(s, &keyed(c, t), &keyed_fx(c, t)) };
            c.keys.push(k);
            c.keys.sort_by(|a, b| a.src.total_cmp(&b.src));
        }
    }
}

/// A clip's sound keys as the mixer uses them: (timeline seconds, dB, pan), in time order.
pub fn sound_envelope(c: &Clip) -> Vec<(f64, f32, f32)> {
    let mut v: Vec<(f64, f32, f32)> = c.keys.iter().map(|k| (c.t_at(k.src), k.gain_db, k.pan)).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

/// Placement `x` at `local` seconds into a clip `dur` long, its in / out
/// animation applied.
pub fn xf_anim(x: &Transform, local: f64, dur: f64) -> Transform {
    let x = *x;
    if x.anim_in == 0 && x.anim_out == 0 {
        return x;
    }
    let d = (x.anim_dur as f64).clamp(0.05, dur / 2.0).max(1e-3);
    if x.anim_in > 0 && local < d {
        let k = (local / d).clamp(0.0, 1.0) as f32;
        let eased = 1.0 - (1.0 - k).powi(3);
        return x.away(x.anim_in, 1.0 - eased);
    }
    let left = dur - local;
    if x.anim_out > 0 && left < d {
        let k = (1.0 - left / d).clamp(0.0, 1.0) as f32;
        return x.away(x.anim_out, k.powi(3));
    }
    x
}

/// The picture effects the Effects panel offers: (id, label, description).
pub const POSITION_EFFECTS: &[(&str, &str, &str)] = &[
    ("p_pip_tr", "Picture in picture: top right", "A third of the size, in the top-right corner over the channel below."),
    ("p_pip_tl", "Picture in picture: top left", "A third of the size, in the top-left corner."),
    ("p_pip_br", "Picture in picture: bottom right", "A third of the size, in the bottom-right corner."),
    ("p_pip_bl", "Picture in picture: bottom left", "A third of the size, in the bottom-left corner."),
    ("p_half", "Half size, centred", "Half the size, in the middle."),
    ("p_crop", "Crop the sides (10%)", "Cuts 10% off the left and right."),
    ("p_fade50", "Half see-through (50%)", "The channel below shows through."),
    ("p_in_left", "Slide in from the left", "Comes in from the left edge (eases out)."),
    ("p_in_right", "Slide in from the right", "Comes in from the right edge."),
    ("p_out_left", "Slide out to the left", "Leaves to the left edge at the end (eases in)."),
    ("p_out_right", "Slide out to the right", "Leaves to the right edge at the end."),
    ("p_fade_in", "Fade the picture in", "Becomes solid over the channel below at the start."),
    ("p_fade_out", "Fade the picture out", "Fades away over the channel below at the end."),
    ("p_pop", "Pop in (zoom)", "Grows from nothing at the start."),
    ("p_screen", "Blend: screen (glow)", "Only lightens what's below: glows, light leaks."),
    ("p_add", "Blend: add", "Adds its light to what's below."),
    ("p_normal", "Blend: normal", "Covers what's below (as usual)."),
    ("p_multiply", "Blend: multiply", "Darkens what's below by the layer (white leaves it as it is): shadows, textures."),
    ("p_overlay", "Blend: overlay", "Adds contrast: lights get lighter, darks darker, mid grey leaves it as it is."),
    ("p_darken", "Blend: darken", "Keeps the darker of the two."),
    ("p_lighten", "Blend: lighten", "Keeps the lighter of the two."),
    ("p_reset", "Reset position, size and crop", "Back to filling the frame, solid, no animation."),
    ("k_green", "Green screen (chroma key)", "The green turns see-through: the channel below shows behind. Adjust Key, Key edge and Spill in the Inspector."),
    ("k_blue", "Blue screen (chroma key)", "The blue turns see-through: the channel below shows behind."),
    ("k_off", "Chroma key off", "The whole picture again."),
];

/// Applies picture effect `id` to `t`; false if unknown.
pub fn apply(id: &str, t: &mut Transform) -> bool {
    let pip = |t: &mut Transform, x: f32, y: f32| {
        t.scale = 1.0 / 3.0;
        // A small margin from the edges.
        t.x = x * (0.5 - 1.0 / 6.0 - 0.03);
        t.y = y * (0.5 - 1.0 / 6.0 - 0.05);
    };
    match id {
        "p_pip_tr" => pip(t, 1.0, -1.0),
        "p_pip_tl" => pip(t, -1.0, -1.0),
        "p_pip_br" => pip(t, 1.0, 1.0),
        "p_pip_bl" => pip(t, -1.0, 1.0),
        "p_half" => {
            t.scale = 0.5;
            t.x = 0.0;
            t.y = 0.0;
        }
        "p_crop" => {
            t.crop[0] = 0.1;
            t.crop[2] = 0.1;
        }
        "p_fade50" => t.opacity = 0.5,
        "p_in_left" => t.anim_in = 2,
        "p_in_right" => t.anim_in = 3,
        "p_out_left" => t.anim_out = 2,
        "p_out_right" => t.anim_out = 3,
        "p_fade_in" => t.anim_in = 1,
        "p_fade_out" => t.anim_out = 1,
        "p_pop" => t.anim_in = 6,
        "p_screen" => t.blend = 1,
        "p_add" => t.blend = 2,
        "p_normal" => t.blend = 0,
        "p_multiply" => t.blend = 3,
        "p_overlay" => t.blend = 4,
        "p_darken" => t.blend = 5,
        "p_lighten" => t.blend = 6,
        "p_reset" => *t = Transform::default(),
        "k_green" => t.key = Some(ChromaKey::green()),
        "k_blue" => t.key = Some(ChromaKey::blue()),
        "k_off" => t.key = None,
        _ => return false,
    }
    true
}

/// The shots to draw at `t`, bottom first: the top track's, and below it the
/// ones that show through (while the one above is moved, small or see-through).
/// Each comes with the transform it's drawn with.
pub fn layers_at<'a>(clips: &'a [Clip], visible: impl Fn(&Clip) -> bool, opaque: impl Fn(&Clip) -> bool, t: f64, fps: f64) -> Vec<(Shot<'a>, Transform)> {
    let mut tracks: Vec<usize> = clips.iter().filter(|c| c.kind == TrackKind::Video && visible(c)).map(|c| c.track).collect();
    tracks.sort_unstable();
    tracks.dedup();
    let mut out = Vec::new();
    for tr in tracks {
        let shot = shot_at(clips, |c| c.track == tr && visible(c), t, fps);
        let xf = match &shot {
            Shot::None => continue,
            Shot::One(c, _) | Shot::Fade { clip: (c, _), .. } => xf_at(c, t),
            // During a transition: the incoming clip's placement once past half-way.
            Shot::Mix { a, b, p, .. } => {
                if *p < 0.5 {
                    xf_at(a.0, t)
                } else {
                    xf_at(b.0, t)
                }
            }
        };
        // (A picture with its own transparency never hides what is below.)
        let both_identity = match &shot {
            Shot::Mix { a, b, .. } => xf_at(a.0, t).covers() && xf_at(b.0, t).covers() && opaque(a.0) && opaque(b.0),
            Shot::One(c, _) | Shot::Fade { clip: (c, _), .. } => xf.covers() && opaque(c),
            Shot::None => xf.covers(),
        };
        out.push((shot, xf));
        if both_identity {
            break; // fills the frame: nothing below shows
        }
    }
    out.reverse();
    out
}

/// Layer `src` (a full frame, planar 4:2:0 w x h) drawn over `dst` with `xf`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn composite_i420(dst: &mut [u8], src: &[u8], xf: &Transform, w: usize, h: usize) {
    composite_i420_alpha(dst, src, None, xf, w, h);
}

/// `composite_i420` for a layer with its own transparency: `alpha` (w x h,
/// 0 clear .. 255 solid) beside its picture.
pub fn composite_i420_alpha(dst: &mut [u8], src: &[u8], alpha: Option<&[u8]>, xf: &Transform, w: usize, h: usize) {
    if xf.opacity <= 0.0 {
        return;
    }
    let ysz = w * h;
    let csz = (w / 2) * (h / 2);
    let a = (xf.opacity.clamp(0.0, 1.0) * 256.0) as u32;
    let r = xf.bounds(w as f32 / h.max(1) as f32);
    // Keyed: a copy with the spill taken out, and how solid each colour sample is.
    let keyed = xf.key.map(|k| key_i420(src, w, h, &k));
    let (src, solid): (&[u8], Option<&[u16]>) = match &keyed {
        Some((s, m)) => (s, Some(m)),
        None => (src, None),
    };
    let (cw, chh) = ((w / 2).max(1), (h / 2).max(1));
    for (base, pw, ph) in [(0, w, h), (ysz, w / 2, h / 2), (ysz + csz, w / 2, h / 2)] {
        if pw == 0 || ph == 0 {
            continue;
        }
        // Only the rows / columns the picture covers.
        let (x0, x1) = (((r[0] * pw as f32).floor().max(0.0)) as usize, ((r[2] * pw as f32).ceil().min(pw as f32)) as usize);
        let (y0, y1) = (((r[1] * ph as f32).floor().max(0.0)) as usize, ((r[3] * ph as f32).ceil().min(ph as f32)) as usize);
        for y in y0..y1 {
            let v = (y as f32 + 0.5) / ph as f32;
            for x in x0..x1 {
                let u = (x as f32 + 0.5) / pw as f32;
                let Some((su, sv)) = xf.source(u, v, w as f32 / h.max(1) as f32) else { continue };
                // Masked: as solid as the mask is there.
                let a = match &xf.mask {
                    Some(m) => (a * (m.alpha(su, sv) * 256.0) as u32) >> 8,
                    None => a,
                };
                if a == 0 {
                    continue;
                }
                // Bilinear sample of the source plane.
                let fx = (su * pw as f32 - 0.5).max(0.0);
                let fy = (sv * ph as f32 - 0.5).max(0.0);
                let (ix, iy) = ((fx as usize).min(pw - 1), (fy as usize).min(ph - 1));
                let (jx, jy) = ((ix + 1).min(pw - 1), (iy + 1).min(ph - 1));
                let (wx, wy) = (fx - ix as f32, fy - iy as f32);
                let p = |xx: usize, yy: usize| src[base + yy * pw + xx] as f32;
                let mut s = (p(ix, iy) * (1.0 - wx) + p(jx, iy) * wx) * (1.0 - wy) + (p(ix, jy) * (1.0 - wx) + p(jx, jy) * wx) * wy;
                // Its own transparency (at the luma sample this lies in).
                let a = match alpha {
                    Some(m) => {
                        let (ax, ay) = if base == 0 { (ix, iy) } else { ((ix * 2).min(w - 1), (iy * 2).min(h - 1)) };
                        (a * (m[ay * w + ax] as u32 + 1)) >> 8
                    }
                    None => a,
                };
                // Keyed: as solid as its colour sample (luma reads the one it lies in).
                let a = match solid {
                    Some(m) => {
                        let (kx, ky) = if base == 0 { ((fx as usize / 2).min(cw - 1), (fy as usize / 2).min(chh - 1)) } else { (ix, iy) };
                        (a * m[ky * cw + kx] as u32) >> 8
                    }
                    None => a,
                };
                if a == 0 {
                    continue;
                }
                let d = &mut dst[base + y * pw + x];
                if xf.blend > 0 {
                    let dv = *d as f32;
                    s = if base == 0 {
                        // Luma: screen / add on the 16..235 scale.
                        let (a1, b1) = (((dv - 16.0) / 219.0).clamp(0.0, 1.0), ((s - 16.0) / 219.0).clamp(0.0, 1.0));
                        let v = blend_ch(xf.blend, a1, b1);
                        16.0 + v.clamp(0.0, 1.0) * 219.0
                    } else {
                        // Colour: the brighter layer's tint leads, softly.
                        let (a1, b1) = (dv - 128.0, s - 128.0);
                        128.0 + (a1 + b1).clamp(-112.0, 112.0)
                    };
                }
                *d = ((s as u32 * a + *d as u32 * (256 - a)) >> 8) as u8;
            }
        }
    }
}

/// For every colour sample pair (index Cb * 256 + Cr): how solid it stays
/// (0..=256) | the keyed Cb << 16 | Cr << 24, as `key_i420` works them out.
pub(crate) fn key_table(k: &ChromaKey) -> Vec<u32> {
    let mut t = vec![0u32; 65536];
    for u in 0..256usize {
        for v in 0..256usize {
            let (s, cb, cr) = k.key((u as f32 - 128.0) / 224.0, (v as f32 - 128.0) / 224.0);
            let solid = (s * 256.0).round() as u16 as u32;
            let cb = (128.0 + cb * 224.0).round().clamp(16.0, 240.0) as u8 as u32;
            let cr = (128.0 + cr * 224.0).round().clamp(16.0, 240.0) as u8 as u32;
            t[u * 256 + v] = solid | cb << 16 | cr << 24;
        }
    }
    t
}

/// A planar 4:2:0 frame keyed: its copy with the spill taken out, and how
/// solid each colour sample is (0..=256 over the half-size colour planes).
fn key_i420(src: &[u8], w: usize, h: usize, k: &ChromaKey) -> (Vec<u8>, Vec<u16>) {
    let ysz = w * h;
    let (cw, ch) = ((w / 2).max(1), (h / 2).max(1));
    let csz = (w / 2) * (h / 2);
    let mut out = src.to_vec();
    let mut solid = vec![256u16; cw * ch];
    for i in 0..csz.min(cw * ch) {
        let (u, v) = (src[ysz + i] as f32, src[ysz + csz + i] as f32);
        // Studio range: 16..240 around 128.
        let (s, cb, cr) = k.key((u - 128.0) / 224.0, (v - 128.0) / 224.0);
        solid[i] = (s * 256.0).round() as u16;
        out[ysz + i] = (128.0 + cb * 224.0).round().clamp(16.0, 240.0) as u8;
        out[ysz + csz + i] = (128.0 + cr * 224.0).round().clamp(16.0, 240.0) as u8;
    }
    (out, solid)
}

/// An RGB pixel keyed: its colour (spill out) and how solid it is (0..=256).
#[inline]
fn key_rgb(k: &ChromaKey, p: u32) -> (u32, u32) {
    let (r, g, b) = (((p >> 16) & 255) as f32 / 255.0, ((p >> 8) & 255) as f32 / 255.0, (p & 255) as f32 / 255.0);
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let (s, cb, cr) = k.key((b - y) / 1.8556, (r - y) / 1.5748);
    let r2 = y + 1.5748 * cr;
    let g2 = y - 0.1873 * cb - 0.4681 * cr;
    let b2 = y + 1.8556 * cb;
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (0xFF00_0000 | q(r2) << 16 | q(g2) << 8 | q(b2), (s * 256.0).round() as u32)
}

/// An RGB picture drawn over `dst` (dw x dh) with `xf` (the preview).
pub fn composite_rgb(dst: &mut [u32], dw: usize, dh: usize, src: &crate::media::video::Image, xf: &Transform) {
    if xf.opacity <= 0.0 || src.w == 0 || src.h == 0 {
        return;
    }
    let a = (xf.opacity.clamp(0.0, 1.0) * 256.0) as u32;
    let r = xf.bounds(dw as f32 / dh.max(1) as f32);
    let (x0, x1) = (((r[0] * dw as f32).floor().max(0.0)) as usize, ((r[2] * dw as f32).ceil().min(dw as f32)) as usize);
    let (y0, y1) = (((r[1] * dh as f32).floor().max(0.0)) as usize, ((r[3] * dh as f32).ceil().min(dh as f32)) as usize);
    for y in y0..y1 {
        let v = (y as f32 + 0.5) / dh as f32;
        for x in x0..x1 {
            let u = (x as f32 + 0.5) / dw as f32;
            let Some((su, sv)) = xf.source(u, v, dw as f32 / dh.max(1) as f32) else { continue };
            let a = match &xf.mask {
                Some(m) => (a * (m.alpha(su, sv) * 256.0) as u32) >> 8,
                None => a,
            };
            if a == 0 {
                continue;
            }
            let sx = ((su * src.w as f32) as usize).min(src.w - 1);
            let sy = ((sv * src.h as f32) as usize).min(src.h - 1);
            let mut s = src.px[sy * src.w + sx];
            // Its own transparency (the top byte).
            let a = if s >> 24 == 255 { a } else { (a * ((s >> 24) + 1)) >> 8 };
            if a == 0 {
                continue;
            }
            let a = match &xf.key {
                Some(k) => {
                    let (c, solid) = key_rgb(k, s);
                    s = c;
                    (a * solid) >> 8
                }
                None => a,
            };
            if a == 0 {
                continue;
            }
            let d = &mut dst[y * dw + x];
            if xf.blend > 0 {
                let mix = |sh: u32| -> u32 {
                    let (a1, b1) = (((*d >> sh) & 255) as f32 / 255.0, ((s >> sh) & 255) as f32 / 255.0);
                    let v = (blend_ch(xf.blend, a1, b1).clamp(0.0, 1.0) * 255.0).round() as u32;
                    v << sh
                };
                s = 0xFF00_0000 | mix(16) | mix(8) | mix(0);
            }
            let ch = |sh: u32| ((((s >> sh) & 255) * a + ((*d >> sh) & 255) * (256 - a)) >> 8) & 255;
            *d = 0xFF00_0000 | ch(16) << 16 | ch(8) << 8 | ch(0);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn blend_modes_follow_their_formulas() {
        use super::blend_ch;
        for m in 0..7u8 {
            assert!((0.0..=1.0).contains(&blend_ch(m, 0.3, 0.8)), "mode {m}");
        }
        assert_eq!(blend_ch(3, 0.6, 1.0), 0.6, "multiply by white keeps it");
        assert_eq!(blend_ch(3, 0.6, 0.0), 0.0, "multiply by black is black");
        assert!((blend_ch(4, 0.25, 0.5) - 0.25).abs() < 1e-6, "overlay with mid grey keeps it (darks)");
        assert!((blend_ch(4, 0.75, 0.5) - 0.75).abs() < 1e-6, "overlay with mid grey keeps it (lights)");
        assert_eq!(blend_ch(5, 0.3, 0.8), 0.3);
        assert_eq!(blend_ch(6, 0.3, 0.8), 0.8);
        assert!((blend_ch(1, 0.5, 0.5) - 0.75).abs() < 1e-6, "screen as before");
    }

    use super::*;

    fn clip(id: u64, track: usize, xf: Transform) -> Clip {
        Clip { speed: 1.0, reverse: false, keep_pitch: false, keys: Vec::new(), social_keys: Vec::new(), hl: (0, 0, 0.0, 0), stab: None, ramp: Vec::new(),
            id,
            media: id,
            stream: 0,
            track,
            start: 0.0,
            in_point: 0.0,
            dur: 10.0,
            src_len: 100.0,
            link: id,
            label: String::new(),
            kind: TrackKind::Video,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf,
        }
    }

    #[test]
    fn only_what_shows_is_drawn() {
        let mut pip = Transform::default();
        apply("p_pip_tr", &mut pip);
        // Track 0 (top) is a picture in picture over track 1, over track 2.
        let clips = vec![clip(1, 0, pip), clip(2, 1, Transform::default()), clip(3, 2, Transform::default())];
        let l = layers_at(&clips, |_| true, |_| true, 1.0, 30.0);
        let ids: Vec<u64> = l.iter().map(|(s, _)| if let Shot::One(c, _) = s { c.id } else { 0 }).collect();
        assert_eq!(ids, vec![2, 1], "bottom first; track 2 is hidden by track 1");
    }

    #[test]
    fn slides_ease_in_and_out() {
        let mut xf = Transform::default();
        apply("p_in_left", &mut xf);
        apply("p_out_right", &mut xf);
        let c = clip(1, 0, xf);
        assert!((xf_at(&c, 0.0).x - -1.0).abs() < 1e-6, "starts fully off the left");
        assert!(xf_at(&c, 0.25).x > -0.2, "ease-out: most of the way in by half-way");
        assert_eq!(xf_at(&c, 5.0).x, 0.0);
        assert!((xf_at(&c, 10.0 - 1e-9).x - 1.0).abs() < 1e-3, "ends off the right");
        assert!(xf_at(&c, 5.0).covers() && !xf_at(&c, 0.1).covers());
        // Screen only lightens.
        let (w, h) = (4, 2);
        let mut dst = vec![100u8; w * h * 3 / 2];
        let src = vec![60u8; w * h * 3 / 2];
        composite_i420(&mut dst, &src, &Transform { blend: 1, ..Default::default() }, w, h);
        assert!(dst[0] > 100, "{}", dst[0]);
    }

    /// An RGB colour as studio-range Cb / Cr bytes (BT.709).
    fn uv(r: f32, g: f32, b: f32) -> (u8, u8) {
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        (((b - y) / 1.8556 * 224.0 + 128.0).round() as u8, ((r - y) / 1.5748 * 224.0 + 128.0).round() as u8)
    }

    /// Keyframes: values eased between keys, held before the first and after
    /// the last, on the source (a trimmed clip keeps them on the same picture).
    /// A picture turned a quarter: a wide strip becomes a tall one (in true
    /// proportions), in the export and the preview alike.
    /// Sound keys: volume and pan eased between keys, as the mixer reads them.
    #[test]
    fn sound_keys_ramp_volume_and_pan() {
        let mut c = clip(1, 0, Transform::default());
        c.dur = 10.0;
        set_sound_key(&mut c, 2.0, 0.0, -1.0, 0.01);
        set_sound_key(&mut c, 6.0, -20.0, 1.0, 0.01);
        assert_eq!(keyed_sound(&c, 1.0), (0.0, -1.0));
        let (g, p) = keyed_sound(&c, 4.0);
        assert!((g + 10.0).abs() < 1e-4 && p.abs() < 1e-4, "half-way: {g} {p}");
        let env = sound_envelope(&c);
        let at = |t: f64| crate::app::audio::env_gains(&env, t);
        assert_eq!(at(1.0), [1.0, 0.0], "panned left");
        let g8 = at(8.0);
        assert!((g8[1] - 0.1).abs() < 1e-3 && g8[0] == 0.0, "-20 dB on the right: {g8:?}");
        assert_eq!(crate::app::audio::env_gains(&[], 3.0), [1.0, 1.0]);
        // Placement keys keep the sound (and the other way round).
        set_key(&mut c, 6.0, &Transform { x: 0.5, ..Default::default() }, &Default::default(), 0.01);
        assert_eq!(keyed_sound(&c, 6.0), (-20.0, 1.0));
    }

    #[test]
    fn a_turned_picture_stands_up() {
        let (w, h) = (32usize, 16usize);
        let (ysz, csz) = (w * h, w * h / 4);
        // Source: bright only in a horizontal strip across the middle.
        let mut src = vec![128u8; ysz + 2 * csz];
        for y in 6..10 {
            for x in 0..w {
                src[y * w + x] = 235;
            }
        }
        src[..ysz].iter_mut().enumerate().filter(|(i, _)| !(6..10).contains(&(i / w))).for_each(|(_, v)| *v = 16);
        let xf = Transform { rot: 90.0, scale: 0.5, ..Default::default() };
        assert!(!xf.covers());
        let mut dst = vec![0u8; ysz + 2 * csz];
        composite_i420(&mut dst, &src, &xf, w, h);
        // Turned: the strip runs up and down through the centre column.
        assert!(dst[4 * w + w / 2] > 200 && dst[12 * w + w / 2] > 200, "vertical strip");
        assert!(dst[8 * w + w / 2 - 6] < 40, "dark beside it");
        let img = crate::media::video::Image { w, h, px: src[..ysz].iter().map(|&v| 0xFF00_0000 | (v as u32) << 16 | (v as u32) << 8 | v as u32).collect() };
        let mut buf = vec![0xFF00_0000u32; w * h];
        composite_rgb(&mut buf, w, h, &img, &xf);
        assert!((buf[4 * w + w / 2] & 255) > 200 && (buf[12 * w + w / 2] & 255) > 200, "preview the same");
    }

    /// An ellipse mask shows the middle of the picture and hides the corners;
    /// inverted, the other way round; preview and export agree.
    #[test]
    fn masks_limit_where_the_picture_shows() {
        let m = Mask::new(true);
        assert_eq!(m.alpha(0.5, 0.5), 1.0);
        assert_eq!(m.alpha(0.02, 0.02), 0.0);
        assert!(m.alpha(0.5 + 0.3, 0.5) > 0.3 && m.alpha(0.5 + 0.3, 0.5) < 0.7, "soft edge");
        assert_eq!(Mask { invert: true, ..m }.alpha(0.02, 0.02), 1.0);
        // A path (a triangle): inside and outside.
        let mut t = Mask { feather: 0.0, ..Mask::new(false) };
        t.n = 3;
        t.pts[..3].copy_from_slice(&[(0.5, 0.1), (0.9, 0.9), (0.1, 0.9)]);
        assert_eq!(t.alpha(0.5, 0.6), 1.0);
        assert_eq!(t.alpha(0.1, 0.1), 0.0);
        let mut d = Mask::path();
        d.add_point();
        assert_eq!(d.n, 5);
        // Combined: a big ellipse with a small one cut out of its middle.
        let ring = Mask { feather: 0.0, second: (2, 0.5, 0.5, 0.2, 0.2, true), ..Mask::new(true) };
        assert_eq!(ring.alpha(0.5, 0.5), 0.0, "the hole");
        assert_eq!(ring.alpha(0.5, 0.3), 1.0, "the ring");
        let both = Mask { feather: 0.0, second: (1, 0.05, 0.05, 0.08, 0.08, false), ..Mask::new(true) };
        assert_eq!(both.alpha(0.05, 0.05), 1.0, "added in the corner");
        let only = Mask { feather: 0.0, second: (3, 0.2, 0.5, 0.3, 0.3, false), ..Mask::new(true) };
        assert_eq!(only.alpha(0.5, 0.5), 0.0, "outside the second: not shown");
        let r = Mask { ellipse: false, feather: 0.0, ..m };
        assert_eq!(r.alpha(0.79, 0.5), 1.0);
        assert_eq!(r.alpha(0.81, 0.5), 0.0);
        let xf = Transform { mask: Some(m), ..Default::default() };
        assert!(!xf.covers(), "the layer below shows around it");
        let (w, h) = (16usize, 16usize);
        let src = vec![200u8; w * h * 3 / 2];
        let mut dst = vec![20u8; w * h * 3 / 2];
        composite_i420(&mut dst, &src, &xf, w, h);
        assert_eq!(dst[8 * w + 8], 200, "middle: the clip");
        assert_eq!(dst[0], 20, "corner: what's below");
        let img = crate::media::video::Image { w, h, px: vec![0xFFC8_C8C8; w * h] };
        let mut buf = vec![0xFF14_1414u32; w * h];
        composite_rgb(&mut buf, w, h, &img, &xf);
        assert_eq!(buf[8 * w + 8], 0xFFC8_C8C8);
        assert_eq!(buf[0], 0xFF14_1414);
    }

    #[test]
    fn keyframes_move_a_clip() {
        let mut c = clip(1, 0, Transform::default());
        c.start = 10.0;
        c.dur = 4.0;
        set_key(&mut c, 11.0, &Transform { x: -0.5, scale: 0.5, ..Default::default() }, &Default::default(), 0.01);
        set_key(&mut c, 13.0, &Transform { x: 0.5, scale: 0.5, opacity: 0.0, ..Default::default() }, &crate::app::videofx::VideoFx { saturation: 0.0, ..Default::default() }, 0.01);
        assert_eq!(c.keys.len(), 2);
        assert_eq!(xf_at(&c, 10.0).x, -0.5, "before the first key: its values");
        assert!(xf_at(&c, 12.0).x.abs() < 1e-6, "half-way");
        assert!(xf_at(&c, 11.5).x < -0.25, "eased (slow start)");
        assert_eq!(xf_at(&c, 13.9).x, 0.5);
        assert_eq!(xf_at(&c, 13.9).opacity, 0.0);
        // Setting the same frame again replaces it.
        set_key(&mut c, 13.0, &Transform { x: 0.25, ..Default::default() }, &crate::app::videofx::VideoFx { saturation: 0.0, ..Default::default() }, 0.01);
        assert_eq!(c.keys.len(), 2);
        assert_eq!(xf_at(&c, 13.5).x, 0.25);
        // The look eases too: colour at the first key, black and white at the second.
        assert_eq!(keyed_fx(&c, 10.5).saturation, 1.0);
        assert!((keyed_fx(&c, 12.0).saturation - 0.5).abs() < 1e-6);
        assert_eq!(keyed_fx(&c, 13.5).saturation, 0.0);
        // A mask on two keys glides between them.
        let mut c2 = clip(2, 0, Transform::default());
        c2.dur = 4.0;
        set_key(&mut c2, 1.0, &Transform { mask: Some(Mask { cx: 0.2, ..Mask::new(true) }), ..Default::default() }, &Default::default(), 0.01);
        set_key(&mut c2, 3.0, &Transform { mask: Some(Mask { cx: 0.8, ..Mask::new(true) }), ..Default::default() }, &Default::default(), 0.01);
        assert!((xf_at(&c2, 2.0).mask.unwrap().cx - 0.5).abs() < 1e-5, "the mask half-way across");
        // Trim the start by 1 s: the keys stay on their pictures (now 1 s earlier on the timeline... same source).
        c.start = 11.0;
        c.in_point = 1.0;
        c.dur = 3.0;
        assert!(xf_at(&c, 12.0).x.abs() < 0.2, "the middle is still at source 2 s");
    }

    #[test]
    fn green_screen_turns_see_through() {
        let k = ChromaKey::green();
        let solid = |r: f32, g: f32, b: f32| {
            let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            k.key((b - y) / 1.8556, (r - y) / 1.5748).0
        };
        // A lit green screen and a darker, duller one go; skin, grey, blue, red and yellow stay.
        assert_eq!(solid(0.16, 0.70, 0.24), 0.0);
        assert_eq!(solid(0.20, 0.45, 0.25), 0.0);
        for (name, c) in [("skin", (0.86, 0.67, 0.55)), ("grey", (0.5, 0.5, 0.5)), ("blue", (0.1, 0.2, 0.8)), ("red", (0.8, 0.1, 0.1)), ("yellow", (0.9, 0.85, 0.2))] {
            assert_eq!(solid(c.0, c.1, c.2), 1.0, "{name}");
        }
        // Spill: a greenish grey edge keeps its place but loses the green cast.
        let (r, g, b) = (0.47f32, 0.53f32, 0.47f32);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let (s, cb, cr) = k.key((b - y) / 1.8556, (r - y) / 1.5748);
        let g2 = y - 0.1873 * cb - 0.4681 * cr;
        assert!(s > 0.99 && g2 < g - 0.005, "solid {s}, green {g} -> {g2}");
        // The blue key leaves green alone.
        let kb = ChromaKey::blue();
        let y = 0.2126 * 0.16 + 0.7152 * 0.70 + 0.0722 * 0.24;
        assert_eq!(kb.key((0.24 - y) / 1.8556, (0.16 - y) / 1.5748).0, 1.0);

        // Export (4:2:0): the left half green shows what's below, the right half (skin) covers it.
        let (w, h) = (16, 8);
        let (ysz, csz) = (w * h, w * h / 4);
        let mut src = vec![120u8; ysz + 2 * csz];
        let (gu, gv) = uv(0.16, 0.70, 0.24);
        let (su, sv) = uv(0.86, 0.67, 0.55);
        for cy in 0..h / 2 {
            for cx in 0..w / 2 {
                let left = cx < w / 4;
                src[ysz + cy * w / 2 + cx] = if left { gu } else { su };
                src[ysz + csz + cy * w / 2 + cx] = if left { gv } else { sv };
            }
        }
        let mut dst = vec![30u8; ysz + 2 * csz];
        let xf = Transform { key: Some(k), ..Default::default() };
        assert!(!xf.covers(), "the track below must be drawn");
        composite_i420(&mut dst, &src, &xf, w, h);
        assert_eq!(dst[2 * w + 2], 30, "green: the layer below shows");
        assert_eq!(dst[2 * w + w - 3], 120, "skin: the clip");
        // Preview (RGB): the same.
        let img = crate::media::video::Image { w: 2, h: 1, px: vec![0xFF29_B33D, 0xFFDB_AB8C] };
        let mut buf = vec![0xFF00_0000u32; 2];
        composite_rgb(&mut buf, 2, 1, &img, &xf);
        assert_eq!(buf[0], 0xFF00_0000, "green: black below shows");
        let d = |a: u32, b: u32, sh: u32| (((a >> sh) & 255) as i32 - ((b >> sh) & 255) as i32).abs();
        assert!([16, 8, 0].iter().all(|&sh| d(buf[1], 0xFFDB_AB8C, sh) <= 2), "skin stays: {:08X}", buf[1]);
    }

    #[test]
    fn a_picture_in_picture_lands_in_its_corner() {
        let (w, h) = (48, 24);
        let mut dst = vec![16u8; w * h * 3 / 2];
        let src = vec![235u8; w * h * 3 / 2];
        let mut pip = Transform::default();
        apply("p_pip_tr", &mut pip);
        composite_i420(&mut dst, &src, &pip, w, h);
        let y = |x: usize, yy: usize| dst[yy * w + x];
        assert_eq!(y(w - 8, 4), 235, "top right is the picture");
        assert_eq!(y(4, h - 4), 16, "bottom left is what was there");
        // Half see-through mixes.
        let mut d2 = vec![16u8; w * h * 3 / 2];
        composite_i420(&mut d2, &src, &Transform { opacity: 0.5, ..Default::default() }, w, h);
        assert!((d2[w * h / 2] as i32 - 125).abs() <= 2, "{}", d2[w * h / 2]);
    }
}
