// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Video transitions, Tiephoid's own (no FFmpeg): stored on a clip's start
//! (`tin`) or end (`tout`). Between two clips on a track it's centred on the
//! cut (the outgoing clip runs on past its end, the incoming one starts
//! early, using the footage beyond their edges when the file has it); at a
//! clip edge with nothing next to it, it fades from / to black inside the clip.
//!
//! `shot_at` says what shows at a moment (one clip, two mixing, or a fade);
//! `blend_i420` / `fade_i420` draw it into an exported frame.

use super::editor::{Clip, TrackKind};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Transition {
    /// Kind id ("dissolve", "wipe_left", ...).
    pub kind: String,
    /// Seconds.
    pub dur: f64,
    /// A sound with it (file name in the sounds folder), its middle on the cut.
    pub sound: Option<String>,
    /// The sound's level (dB).
    pub sound_db: f32,
    /// Where it sits on a cut: -1 before it (ends on the cut), 0 centred,
    /// 1 after it (starts on the cut).
    pub align: i8,
    /// Put there by Auto transitions: 1 + the source (AUTO_SOURCES); 0 placed by hand.
    pub auto: u8,
}

/// What makes cuts that Auto transitions can give a transition (and sound):
/// (id, name, what it is, transition on by default, sound on by default, sound dB).
/// Razor and split are manual edits: off unless asked for.
pub const AUTO_SOURCES: [(&str, &str, &str, bool, bool, f32); 9] = [
    ("razor", "Razor slices", "Cuts made with the Razor tool (S)", false, false, -8.0),
    ("split", "Split at playhead", "Cuts made with Split at the playhead (S twice)", false, false, -8.0),
    ("quiet", "Quiet times", "Where quiet stretches are cut out", true, true, -10.0),
    ("cut", "Cut areas", "Areas you marked to cut (Cut area tool, A)", true, true, -8.0),
    ("filler", "Filler words", "Where Cut fillers takes out \"um\", \"uh\"...", false, true, -16.0),
    ("text", "Edit by text", "Words deleted in the Transcript, cut from the video", false, true, -14.0),
    ("suggest", "Suggested cuts", "Retakes, foul words and reviewers' suggestions, when cut", true, true, -12.0),
    ("delete", "Delete In to Out / ripple", "Where a deleted stretch closes up", false, false, -8.0),
    ("multicam", "Multicam switches", "Cuts between camera angles", false, false, -10.0),
];

/// Source numbers (indexes into AUTO_SOURCES).
pub mod src {
    pub const RAZOR: usize = 0;
    pub const SPLIT: usize = 1;
    pub const QUIET: usize = 2;
    pub const CUT: usize = 3;
    pub const FILLER: usize = 4;
    pub const TEXT: usize = 5;
    pub const SUGGEST: usize = 6;
    pub const DELETE: usize = 7;
    pub const MULTICAM: usize = 8;
}

impl Transition {
    /// How much of it runs before the cut (seconds).
    pub fn lead(&self) -> f64 {
        match self.align {
            a if a < 0 => self.dur,
            0 => self.dur / 2.0,
            _ => 0.0,
        }
    }

    pub fn label(&self) -> &'static str {
        info(&self.kind).map_or("Transition", |k| k.label)
    }
}

pub struct Kind {
    pub id: &'static str,
    pub label: &'static str,
    /// Sub-category in the Effects panel.
    pub group: &'static str,
    pub desc: &'static str,
}

const fn k(id: &'static str, label: &'static str, group: &'static str, desc: &'static str) -> Kind {
    Kind { id, label, group, desc }
}

pub const GROUPS: [&str; 5] = ["Dissolves", "Wipes", "Slides", "Shapes", "Stylised"];

pub const KINDS: &[Kind] = &[
    k("dissolve", "Cross dissolve", "Dissolves", "The classic: one shot melts into the next."),
    k("dip_black", "Dip to black", "Dissolves", "Fades down to black, then up into the next shot."),
    k("dip_white", "Dip to white", "Dissolves", "A flash to white between the shots."),
    k("dip_brand", "Dip to Base Black", "Dissolves", "Fades through Exdocious Base Black (#0A120E), then up into the next shot."),
    k("dissolve_fast", "Quick dissolve", "Dissolves", "A dissolve that hurries through the middle."),
    k("wipe_left", "Wipe left", "Wipes", "A hard edge sweeps right to left."),
    k("wipe_right", "Wipe right", "Wipes", "A hard edge sweeps left to right."),
    k("wipe_up", "Wipe up", "Wipes", "A hard edge sweeps upwards."),
    k("wipe_down", "Wipe down", "Wipes", "A hard edge sweeps downwards."),
    k("wipe_slant", "Brand wipe", "Wipes", "A hard edge at the brand slant (0.47 sideways per height) sweeps across."),
    k("soft_slant", "Soft brand wipe", "Wipes", "A feathered edge at the brand slant sweeps across."),
    k("soft_left", "Soft wipe left", "Wipes", "A feathered wipe to the left."),
    k("soft_right", "Soft wipe right", "Wipes", "A feathered wipe to the right."),
    k("clock", "Clock wipe", "Wipes", "Sweeps round like a clock hand."),
    k("slide_left", "Slide left", "Slides", "The new shot pushes the old one out to the left."),
    k("slide_right", "Slide right", "Slides", "The new shot pushes the old one out to the right."),
    k("slide_up", "Slide up", "Slides", "The new shot pushes the old one up."),
    k("slide_down", "Slide down", "Slides", "The new shot pushes the old one down."),
    k("iris_open", "Iris open", "Shapes", "A growing circle reveals the next shot."),
    k("iris_close", "Iris close", "Shapes", "A shrinking circle closes on the old shot."),
    k("doors_open", "Doors open", "Shapes", "Opens from the middle like sliding doors."),
    k("doors_close", "Doors close", "Shapes", "Closes to the middle like sliding doors."),
    k("box", "Box", "Shapes", "A growing box reveals the next shot."),
    k("circle_crop", "Circle crop", "Shapes", "Shrinks to a circle in black, then grows into the next shot."),
    k("diag_tl", "Diagonal (top-left)", "Wipes", "A diagonal edge sweeps from the top-left corner."),
    k("diag_br", "Diagonal (bottom-right)", "Wipes", "A diagonal edge sweeps from the bottom-right corner."),
    k("slices_left", "Slices left", "Wipes", "Venetian-blind slices sweep left, one after another."),
    k("slices_up", "Slices up", "Wipes", "Venetian-blind slices sweep up, one after another."),
    k("cover_left", "Cover left", "Slides", "The new shot slides in over the old one."),
    k("reveal_left", "Reveal left", "Slides", "The old shot slides away to reveal the new one."),
    k("squeeze_h", "Squeeze sideways", "Slides", "The old shot squeezes away to a line."),
    k("squeeze_v", "Squeeze vertically", "Slides", "The old shot squeezes away to a flat line."),
    k("wind_left", "Wind left", "Stylised", "Blown away to the left in streaks."),
    k("wind_right", "Wind right", "Stylised", "Blown away to the right in streaks."),
    k("grain", "Grain dissolve", "Stylised", "Dissolves through random speckle."),
    k("pixelize", "Pixelate", "Stylised", "Breaks into big pixels and rebuilds as the next shot."),
    k("zoom_in", "Zoom in", "Stylised", "Punches in on the old shot as the new one fades up."),
];

pub fn info(id: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.id == id)
}

/// What shows at a moment on the top video track.
#[derive(Clone, Debug)]
pub enum Shot<'a> {
    None,
    /// One clip at a source time.
    One(&'a Clip, f64),
    /// A transition: `a` going out, `b` coming in, `p` 0..1 through it.
    Mix { a: (&'a Clip, f64), b: (&'a Clip, f64), kind: &'a str, p: f32 },
    /// Fading from / to black: `black` 0 (picture) ..1 (black).
    Fade { clip: (&'a Clip, f64), black: f32 },
}

/// Source time of `c` at timeline time `t`, kept inside its footage.
fn src(c: &Clip, t: f64) -> f64 {
    c.src_at(t).clamp(0.0, (c.src_len - 1e-3).max(0.0))
}

/// What shows at `t`: the top visible video clip there, or a transition
/// reaching into `t` from a cut on that track.
pub fn shot_at<'a>(clips: &'a [Clip], visible: impl Fn(&Clip) -> bool, t: f64, fps: f64) -> Shot<'a> {
    let half = 0.5 / fps.max(1.0);
    let video = |c: &&Clip| c.kind == TrackKind::Video && visible(c);
    // The top track with something at t (a clip, or a transition into the next one).
    let reach = |c: &Clip| -> (f64, f64) {
        let mut a = c.start;
        let mut b = c.end();
        if let Some(tr) = &c.tin {
            if clips.iter().any(|p| p.kind == TrackKind::Video && p.track == c.track && (p.end() - c.start).abs() < half) {
                a -= tr.lead();
            }
        }
        if let Some(n) = clips.iter().find(|n| n.kind == TrackKind::Video && n.track == c.track && (n.start - c.end()).abs() < half) {
            if let Some(tr) = &n.tin {
                b += tr.dur - tr.lead();
            }
        }
        (a, b)
    };
    let Some(top) = clips.iter().filter(video).filter(|c| t >= c.start && t < c.end()).map(|c| c.track).min() else {
        // Only a transition's run-on (past the last frame of a clip) might reach here.
        let Some(c) = clips.iter().filter(video).filter(|c| {
            let (a, b) = reach(c);
            t >= a && t < b
        }).min_by_key(|c| c.track) else {
            return Shot::None;
        };
        return shot_on(clips, c, t, half);
    };
    // A clip starting a bit later on a higher track might already be mixing in.
    let early = clips.iter().filter(video).filter(|c| c.track < top && {
        let (a, b) = reach(c);
        t >= a && t < b
    }).min_by_key(|c| c.track);
    let c = match early {
        Some(c) => c,
        None => clips.iter().filter(video).find(|c| c.track == top && t >= c.start && t < c.end()).unwrap(),
    };
    shot_on(clips, c, t, half)
}

/// The shot of clip `c`'s track at `t` (c is at t, or its transition reaches t).
fn shot_on<'a>(clips: &'a [Clip], c: &'a Clip, t: f64, half: f64) -> Shot<'a> {
    let same = |o: &&Clip| o.kind == TrackKind::Video && o.track == c.track && o.id != c.id;
    let prev = clips.iter().filter(same).find(|p| (p.end() - c.start).abs() < half);
    let next = clips.iter().filter(same).find(|n| (n.start - c.end()).abs() < half);
    // Into the next clip (before, centred on or after the cut).
    if let Some(n) = next {
        if let Some(tr) = n.tin.as_ref().filter(|tr| tr.dur > 0.0) {
            let a0 = n.start - tr.lead();
            if t >= a0 && t < a0 + tr.dur {
                let p = ((t - a0) / tr.dur).clamp(0.0, 1.0) as f32;
                return Shot::Mix { a: (c, src(c, t)), b: (n, src(n, t)), kind: &tr.kind, p };
            }
        }
    }
    if let Some(tr) = c.tin.as_ref().filter(|tr| tr.dur > 0.0) {
        match prev {
            Some(p) => {
                let a0 = c.start - tr.lead();
                if t >= a0 && t < a0 + tr.dur {
                    let pr = ((t - a0) / tr.dur).clamp(0.0, 1.0) as f32;
                    return Shot::Mix { a: (p, src(p, t)), b: (c, src(c, t)), kind: &tr.kind, p: pr };
                }
            }
            None if t < c.start + tr.dur => {
                let black = 1.0 - ((t - c.start) / tr.dur).clamp(0.0, 1.0) as f32;
                return Shot::Fade { clip: (c, src(c, t)), black };
            }
            None => {}
        }
    }
    if let Some(tr) = c.tout.as_ref().filter(|tr| tr.dur > 0.0) {
        if next.is_none() && t > c.end() - tr.dur {
            let black = ((t - (c.end() - tr.dur)) / tr.dur).clamp(0.0, 1.0) as f32;
            return Shot::Fade { clip: (c, src(c, t)), black };
        }
    }
    if t < c.start || t >= c.end() {
        return Shot::None;
    }
    Shot::One(c, src(c, t))
}

fn smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Where the output pixel (x, y) of a w x h frame comes from at progress p.
enum Pick {
    /// Weight of the incoming picture (0 = outgoing only).
    Mix(f32),
    /// Outgoing picture at (x, y).
    A(i32, i32),
    /// Incoming picture at (x, y).
    B(i32, i32),
    /// Toward a level: (picture weight a, picture weight b, level weight, level kind).
    /// Level: 0 = black, 1 = white, 2 = brand Base Black (#0A120E).
    Dip(f32, f32, f32, u8),
    /// Outgoing picture at (x, y), mixed with the incoming one here (weight m).
    AMix(i32, i32, f32),
}

/// Brand stripe slant from the art pack: 0.47 px sideways per 1 px of height.
const BRAND_SLANT: f32 = 0.47;

/// Limited-range luma for dip levels (chroma stays near 128).
fn dip_luma(level: u8) -> f32 {
    match level {
        1 => 235.0,
        2 => 30.0, // Base Black #0A120E ≈ Y 30
        _ => 16.0,
    }
}

/// A steady pseudo-random number 0..1 for an integer (rows, grain).
fn noise(n: u32) -> f32 {
    let mut x = n.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65536.0
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum K {
    Dissolve,
    DipBlack,
    DipWhite,
    DissolveFast,
    WipeLeft,
    WipeRight,
    WipeUp,
    WipeDown,
    SoftLeft,
    SoftRight,
    Clock,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    IrisOpen,
    IrisClose,
    DoorsOpen,
    DoorsClose,
    Box,
    CircleCrop,
    DiagTl,
    DiagBr,
    SlicesLeft,
    SlicesUp,
    CoverLeft,
    RevealLeft,
    SqueezeH,
    SqueezeV,
    WindLeft,
    WindRight,
    Grain,
    Pixelize,
    ZoomIn,
    WipeSlant,
    SoftSlant,
    DipBrand,
}

/// The transition's number for the GPU shader (the order of `K`).
pub(crate) fn kind_index(id: &str) -> i32 {
    kind_of(id) as i32
}

fn kind_of(id: &str) -> K {
    match id {
        "dip_black" => K::DipBlack,
        "dip_white" => K::DipWhite,
        "dissolve_fast" => K::DissolveFast,
        "wipe_left" => K::WipeLeft,
        "wipe_right" => K::WipeRight,
        "wipe_up" => K::WipeUp,
        "wipe_down" => K::WipeDown,
        "soft_left" => K::SoftLeft,
        "soft_right" => K::SoftRight,
        "clock" => K::Clock,
        "slide_left" => K::SlideLeft,
        "slide_right" => K::SlideRight,
        "slide_up" => K::SlideUp,
        "slide_down" => K::SlideDown,
        "iris_open" => K::IrisOpen,
        "iris_close" => K::IrisClose,
        "doors_open" => K::DoorsOpen,
        "doors_close" => K::DoorsClose,
        "box" => K::Box,
        "circle_crop" => K::CircleCrop,
        "diag_tl" => K::DiagTl,
        "diag_br" => K::DiagBr,
        "slices_left" => K::SlicesLeft,
        "slices_up" => K::SlicesUp,
        "cover_left" => K::CoverLeft,
        "reveal_left" => K::RevealLeft,
        "squeeze_h" => K::SqueezeH,
        "squeeze_v" => K::SqueezeV,
        "wind_left" => K::WindLeft,
        "wind_right" => K::WindRight,
        "grain" => K::Grain,
        "pixelize" => K::Pixelize,
        "zoom_in" => K::ZoomIn,
        "wipe_slant" => K::WipeSlant,
        "soft_slant" => K::SoftSlant,
        "dip_brand" => K::DipBrand,
        _ => K::Dissolve,
    }
}

fn pick(kind: K, p: f32, x: f32, y: f32, w: f32, h: f32) -> Pick {
    let hard = |inside: bool| Pick::Mix(if inside { 1.0 } else { 0.0 });
    match kind {
        K::DipBlack | K::DipWhite | K::DipBrand => {
            let level = match kind {
                K::DipWhite => 1u8,
                K::DipBrand => 2,
                _ => 0,
            };
            if p < 0.5 {
                let k = p * 2.0;
                Pick::Dip(1.0 - k, 0.0, k, level)
            } else {
                let k = (p - 0.5) * 2.0;
                Pick::Dip(0.0, k, 1.0 - k, level)
            }
        }
        K::WipeSlant | K::SoftSlant => {
            // Edge at brand slant; sweeps so both corners clear across p = 0..1.
            let along = x - BRAND_SLANT * y;
            let min_a = -BRAND_SLANT * h;
            let max_a = w;
            let t = (along - min_a) / (max_a - min_a).max(1.0);
            if kind == K::WipeSlant {
                hard(t < p)
            } else {
                let edge = p * 1.2 - 0.1;
                Pick::Mix(1.0 - smooth(edge - 0.08, edge + 0.08, t))
            }
        }
        K::DissolveFast => Pick::Mix(smooth(0.2, 0.8, p)),
        K::WipeLeft => hard(x >= w * (1.0 - p)),
        K::WipeRight => hard(x < w * p),
        K::WipeUp => hard(y >= h * (1.0 - p)),
        K::WipeDown => hard(y < h * p),
        K::SoftLeft => {
            let edge = (1.0 - p) * 1.2 - 0.1;
            Pick::Mix(smooth(edge - 0.1, edge + 0.1, x / w))
        }
        K::SoftRight => {
            let edge = p * 1.2 - 0.1;
            Pick::Mix(1.0 - smooth(edge - 0.1, edge + 0.1, x / w))
        }
        K::Clock => {
            let a = (x - w / 2.0).atan2(-(y - h / 2.0)); // 0 at 12 o'clock, clockwise
            let f = (a + std::f32::consts::TAU) % std::f32::consts::TAU / std::f32::consts::TAU;
            hard(f < p)
        }
        K::SlideLeft | K::SlideRight | K::SlideUp | K::SlideDown => {
            let (xi, yi, wi, hi) = (x as i32, y as i32, w as i32, h as i32);
            match kind {
                K::SlideLeft => {
                    let off = (p * w) as i32;
                    if xi + off < wi { Pick::A(xi + off, yi) } else { Pick::B(xi + off - wi, yi) }
                }
                K::SlideRight => {
                    let off = (p * w) as i32;
                    if xi >= off { Pick::A(xi - off, yi) } else { Pick::B(xi + wi - off, yi) }
                }
                K::SlideUp => {
                    let off = (p * h) as i32;
                    if yi + off < hi { Pick::A(xi, yi + off) } else { Pick::B(xi, yi + off - hi) }
                }
                _ => {
                    let off = (p * h) as i32;
                    if yi >= off { Pick::A(xi, yi - off) } else { Pick::B(xi, yi + hi - off) }
                }
            }
        }
        K::IrisOpen | K::IrisClose => {
            let (dx, dy) = (x - w / 2.0, y - h / 2.0);
            let r = (dx * dx + dy * dy).sqrt() / (w * w + h * h).sqrt() * 2.0;
            if kind == K::IrisOpen { hard(r < p) } else { hard(r > 1.0 - p) }
        }
        K::DoorsOpen => hard((x - w / 2.0).abs() < p * w / 2.0),
        K::DoorsClose => hard((x - w / 2.0).abs() > (1.0 - p) * w / 2.0),
        K::Box => hard((x - w / 2.0).abs() < p * w / 2.0 && (y - h / 2.0).abs() < p * h / 2.0),
        K::CircleCrop => {
            let (dx, dy) = (x - w / 2.0, y - h / 2.0);
            let r = (dx * dx + dy * dy).sqrt() / ((w * w + h * h).sqrt() / 2.0);
            if p < 0.5 {
                let inside = r < 1.0 - 2.0 * p;
                Pick::Dip(if inside { 1.0 } else { 0.0 }, 0.0, if inside { 0.0 } else { 1.0 }, 0)
            } else {
                let inside = r < 2.0 * p - 1.0;
                Pick::Dip(0.0, if inside { 1.0 } else { 0.0 }, if inside { 0.0 } else { 1.0 }, 0)
            }
        }
        K::DiagTl => hard((x / w + y / h) / 2.0 < p),
        K::DiagBr => hard((2.0 - x / w - y / h) / 2.0 < p),
        K::SlicesLeft | K::SlicesUp => {
            // 10 slices, each starting a little after the one before.
            let (along, across) = if kind == K::SlicesLeft { (x / w, y / h) } else { (y / h, x / w) };
            let k = (across * 10.0).floor().min(9.0);
            let pk = ((p - k / 9.0 * 0.4) / 0.6).clamp(0.0, 1.0);
            hard(along >= 1.0 - pk && pk > 0.0)
        }
        K::CoverLeft => {
            let off = ((1.0 - p) * w) as i32;
            let xi = x as i32;
            if xi >= off { Pick::B(xi - off, y as i32) } else { Pick::A(xi, y as i32) }
        }
        K::RevealLeft => {
            let off = (p * w) as i32;
            let xi = x as i32;
            if xi + off < w as i32 { Pick::A(xi + off, y as i32) } else { Pick::B(xi, y as i32) }
        }
        K::SqueezeH => {
            let sc = 1.0 - p;
            let d = x - w / 2.0;
            if sc > 0.0 && d.abs() < sc * w / 2.0 { Pick::A((w / 2.0 + d / sc) as i32, y as i32) } else { Pick::B(x as i32, y as i32) }
        }
        K::SqueezeV => {
            let sc = 1.0 - p;
            let d = y - h / 2.0;
            if sc > 0.0 && d.abs() < sc * h / 2.0 { Pick::A(x as i32, (h / 2.0 + d / sc) as i32) } else { Pick::B(x as i32, y as i32) }
        }
        K::WindLeft | K::WindRight => {
            // Each 2-pixel row is blown a different amount; the edge is soft.
            let r = noise((y / 2.0) as u32);
            let u = if kind == K::WindLeft { x / w } else { 1.0 - x / w };
            let spread = 0.6;
            let edge = 1.0 - p * (1.0 + spread) + spread * r;
            Pick::Mix(smooth(edge - 0.04, edge + 0.04, u))
        }
        K::Grain => hard(noise((y as u32).wrapping_mul(7919) ^ (x as u32).wrapping_mul(104_729)) < p),
        K::Pixelize => {
            // Blocks grow to 1/12 of the width at the middle, then shrink.
            let bs = (1.0 + (1.0 - (2.0 * p - 1.0).abs()) * w / 12.0).floor().max(1.0);
            let (bx, by) = (((x / bs).floor() + 0.5) * bs, ((y / bs).floor() + 0.5) * bs);
            if bs <= 1.0 {
                return if p < 0.5 { Pick::A(x as i32, y as i32) } else { Pick::B(x as i32, y as i32) };
            }
            if p < 0.5 { Pick::A(bx as i32, by as i32) } else { Pick::B(bx as i32, by as i32) }
        }
        K::ZoomIn => {
            let z = 1.0 + p;
            Pick::AMix((w / 2.0 + (x - w / 2.0) / z) as i32, (h / 2.0 + (y - h / 2.0) / z) as i32, smooth(0.0, 1.0, p))
        }
        _ => Pick::Mix(p), // dissolve
    }
}

/// `out` (the outgoing frame, planar Y'CbCr 4:2:0 w x h: Y, then Cb, then
/// Cr) becomes the transition at `p` toward `b` (the incoming frame, same size).
pub fn blend_i420(kind: &str, p: f32, out: &mut [u8], b: &[u8], w: usize, h: usize) {
    let a = out.to_vec();
    let k = kind_of(kind);
    let (wf, hf) = (w as f32, h as f32);
    let ysz = w * h;
    let level = |lv: u8, chroma: bool| -> f32 {
        if chroma {
            128.0
        } else {
            dip_luma(lv)
        }
    };
    // One plane: luma (1 sample per pixel) or a chroma plane (half size each way).
    let csz = (w / 2) * (h / 2);
    let mut plane = |chroma: bool, base: usize| {
        let (pw, ph, step) = if chroma { (w / 2, h / 2, 1) } else { (w, h, 1) };
        let sc = if chroma { 2.0 } else { 1.0 };
        for py in 0..ph {
            for px in 0..pw {
                // The picture point this sample stands for.
                let (x, y) = ((px as f32 + 0.5) * sc, (py as f32 + 0.5) * sc);
                let at = |buf: &[u8], qx: i32, qy: i32, c: usize| -> f32 {
                    let (qx, qy) = ((qx as f32 / sc) as usize, (qy as f32 / sc) as usize);
                    buf[base + (qy.min(ph - 1) * pw + qx.min(pw - 1)) * step + c] as f32
                };
                for c in 0..step {
                    let i = base + (py * pw + px) * step + c;
                    let v = match pick(k, p, x, y, wf, hf) {
                        Pick::Mix(m) => a[i] as f32 * (1.0 - m) + b[i] as f32 * m,
                        Pick::A(qx, qy) => at(&a, qx, qy, c),
                        Pick::B(qx, qy) => at(b, qx, qy, c),
                        Pick::Dip(wa, wb, wl, lv) => a[i] as f32 * wa + b[i] as f32 * wb + level(lv, chroma) * wl,
                        Pick::AMix(qx, qy, m) => at(&a, qx, qy, c) * (1.0 - m) + b[i] as f32 * m,
                    };
                    out[i] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    };
    plane(false, 0);
    plane(true, ysz);
    plane(true, ysz + csz);
}

/// The transition at `p` drawn as RGB at w x h from the outgoing picture `a`
/// and the incoming `b` (any sizes; scaled to fit): the preview monitor uses
/// it so transitions show as they export.
pub fn blend_rgb(kind: &str, p: f32, a: &crate::media::video::Image, b: &crate::media::video::Image, w: usize, h: usize) -> Vec<u32> {
    let k = kind_of(kind);
    let (wf, hf) = (w as f32, h as f32);
    let sample = |im: &crate::media::video::Image, x: i32, y: i32| -> u32 {
        let sx = ((x.clamp(0, w as i32 - 1) as usize) * im.w / w.max(1)).min(im.w.saturating_sub(1));
        let sy = ((y.clamp(0, h as i32 - 1) as usize) * im.h / h.max(1)).min(im.h.saturating_sub(1));
        im.px.get(sy * im.w + sx).copied().unwrap_or(0xFF00_0000)
    };
    let mix = |c0: u32, c1: u32, m: f32| -> u32 {
        let ch = |sh: u32| (((c0 >> sh) & 255) as f32 * (1.0 - m) + ((c1 >> sh) & 255) as f32 * m).round().clamp(0.0, 255.0) as u32;
        0xFF00_0000 | ch(16) << 16 | ch(8) << 8 | ch(0)
    };
    let mut out = vec![0xFF00_0000u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let (xi, yi) = (x as i32, y as i32);
            let v = match pick(k, p, x as f32 + 0.5, y as f32 + 0.5, wf, hf) {
                Pick::Mix(m) => mix(sample(a, xi, yi), sample(b, xi, yi), m),
                Pick::A(qx, qy) => sample(a, qx, qy),
                Pick::B(qx, qy) => sample(b, qx, qy),
                Pick::Dip(wa, wb, wl, lv) => {
                    let (ca, cb) = (sample(a, xi, yi), sample(b, xi, yi));
                    let (lr, lg, lb) = match lv {
                        1 => (235.0, 235.0, 235.0),
                        2 => (10.0, 18.0, 14.0), // Base Black #0A120E
                        _ => (16.0, 16.0, 16.0),
                    };
                    let ch = |sh: u32, level: f32| (((ca >> sh) & 255) as f32 * wa + ((cb >> sh) & 255) as f32 * wb + level * wl).round().clamp(0.0, 255.0) as u32;
                    0xFF00_0000 | ch(16, lr) << 16 | ch(8, lg) << 8 | ch(0, lb)
                }
                Pick::AMix(qx, qy, m) => mix(sample(a, qx, qy), sample(b, xi, yi), m),
            };
            out[y * w + x] = v;
        }
    }
    out
}

/// Fade an I420 frame toward black: 0 = as is, 1 = black.
pub fn fade_i420(out: &mut [u8], w: usize, h: usize, black: f32) {
    let (ly, lc) = fade_tables(black);
    let ysz = w * h;
    for v in &mut out[..ysz] {
        *v = ly[*v as usize];
    }
    for v in &mut out[ysz..] {
        *v = lc[*v as usize];
    }
}

/// The fade toward black for each value: luma, colour.
pub(crate) fn fade_tables(black: f32) -> ([u8; 256], [u8; 256]) {
    let k = 1.0 - black.clamp(0.0, 1.0);
    (std::array::from_fn(|v| (16.0 + (v as f32 - 16.0) * k).round() as u8), std::array::from_fn(|v| (128.0 + (v as f32 - 128.0) * k).round() as u8))
}

#[cfg(test)]
mod tests {
    #[test]
    fn placement_before_centre_after_moves_the_mix() {
        let mk = |id: u64, start: f64| clip(id, 0, start, 4.0);
        for (align, inside, outside) in [(-1i8, 3.5, 4.2), (0, 3.6, 4.6), (1, 4.5, 3.9)] {
            let a = mk(1, 0.0);
            let mut b = mk(2, 4.0);
            b.tin = Some(Transition { kind: "dissolve".into(), dur: 1.0, align, ..Default::default() });
            let clips = vec![a, b];
            assert!(matches!(shot_at(&clips, |_| true, inside, 30.0), Shot::Mix { .. }), "align {align}: mixing at {inside}");
            assert!(!matches!(shot_at(&clips, |_| true, outside, 30.0), Shot::Mix { .. }), "align {align}: not mixing at {outside}");
        }
    }

    use super::*;

    fn clip(id: u64, track: usize, start: f64, dur: f64) -> Clip {
        Clip { speed: 1.0, reverse: false, keep_pitch: false, keys: Vec::new(), social_keys: Vec::new(), hl: (0, 0, 0.0, 0), stab: None, ramp: Vec::new(),
            id,
            media: id,
            stream: 0,
            track,
            start,
            in_point: 5.0,
            dur,
            src_len: 100.0,
            link: id,
            label: String::new(),
            kind: TrackKind::Video,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf: Default::default(),
        }
    }

    #[test]
    fn transitions_are_centred_on_the_cut() {
        let mut b = clip(2, 1, 10.0, 10.0);
        b.tin = Some(Transition { kind: "dissolve".into(), dur: 1.0, ..Default::default() });
        let clips = vec![clip(1, 1, 0.0, 10.0), b];
        let all = |_: &Clip| true;
        assert!(matches!(shot_at(&clips, all, 5.0, 30.0), Shot::One(c, _) if c.id == 1));
        match shot_at(&clips, all, 9.75, 30.0) {
            Shot::Mix { a, b, p, .. } => {
                assert_eq!((a.0.id, b.0.id), (1, 2));
                assert!((p - 0.25).abs() < 1e-6);
                // The incoming clip starts early: 0.25 s before its in-point.
                assert!((b.1 - 4.75).abs() < 1e-9);
            }
            s => panic!("{s:?}"),
        }
        assert!(matches!(shot_at(&clips, all, 10.4, 30.0), Shot::Mix { .. }));
        assert!(matches!(shot_at(&clips, all, 10.6, 30.0), Shot::One(c, _) if c.id == 2));
    }

    #[test]
    fn a_lone_edge_fades_to_black() {
        let mut c = clip(1, 1, 0.0, 10.0);
        c.tin = Some(Transition { kind: "dissolve".into(), dur: 2.0, ..Default::default() });
        c.tout = Some(Transition { kind: "dissolve".into(), dur: 2.0, ..Default::default() });
        let clips = vec![c];
        match shot_at(&clips, |_| true, 0.5, 30.0) {
            Shot::Fade { black, .. } => assert!((black - 0.75).abs() < 1e-6),
            s => panic!("{s:?}"),
        }
        match shot_at(&clips, |_| true, 9.5, 30.0) {
            Shot::Fade { black, .. } => assert!((black - 0.75).abs() < 1e-6),
            s => panic!("{s:?}"),
        }
        assert!(matches!(shot_at(&clips, |_| true, 10.5, 30.0), Shot::None));
    }

    #[test]
    fn blends_reach_both_ends() {
        let (w, h) = (8, 4);
        for k in KINDS {
            let mut out = vec![10u8; w * h * 3 / 2];
            let b = vec![200u8; w * h * 3 / 2];
            blend_i420(k.id, 0.0, &mut out, &b, w, h);
            assert!(out[..w * h].iter().all(|v| *v == 10), "{} at 0", k.id);
            let mut out = vec![10u8; w * h * 3 / 2];
            blend_i420(k.id, 1.0, &mut out, &b, w, h);
            assert!(out[..w * h].iter().all(|v| *v == 200), "{} at 1: {:?}", k.id, &out[..w * h]);
        }
    }

    #[test]
    fn brand_wipe_uses_the_art_pack_slant() {
        let (w, h) = (40, 20);
        let ysz = w * h;
        let mut a = vec![10u8; ysz + ysz / 2];
        let b = vec![200u8; ysz + ysz / 2];
        blend_i420("wipe_slant", 0.5, &mut a, &b, w, h);
        // Mid progress: top-left of the slant corridor is B, bottom-right still A.
        assert_eq!(a[0], 200, "top-left revealed");
        assert_eq!(a[(h - 1) * w + (w - 1)], 10, "bottom-right still outgoing");
        assert_eq!(kind_index("wipe_slant"), K::WipeSlant as i32);
        assert_eq!(kind_index("soft_slant"), K::SoftSlant as i32);
        assert_eq!(kind_index("dip_brand"), K::DipBrand as i32);
    }

    #[test]
    fn dip_brand_passes_through_base_black_luma() {
        let (w, h) = (8, 4);
        let ysz = w * h;
        let mut a = vec![100u8; ysz + ysz / 2];
        let b = vec![180u8; ysz + ysz / 2];
        blend_i420("dip_brand", 0.5, &mut a, &b, w, h);
        assert!(a[..ysz].iter().all(|&v| v == 30), "mid dip is Base Black Y≈30: {:?}", &a[..ysz]);
    }

    #[test]
    fn colour_follows_the_wipe_edge() {
        // Planar 4:2:0: A has Cb 60, B has Cb 200; half-way through a wipe right,
        // the left half of every chroma row is B, the right half A.
        let (w, h) = (16, 8);
        let ysz = w * h;
        let csz = (w / 2) * (h / 2);
        let mut a = vec![100u8; ysz];
        a.extend(vec![60u8; csz]);
        a.extend(vec![128u8; csz]);
        let mut b = vec![100u8; ysz];
        b.extend(vec![200u8; csz]);
        b.extend(vec![128u8; csz]);
        blend_i420("wipe_right", 0.5, &mut a, &b, w, h);
        for row in 0..h / 2 {
            let cb = &a[ysz + row * (w / 2)..ysz + (row + 1) * (w / 2)];
            assert_eq!(cb, &[200, 200, 200, 200, 60, 60, 60, 60], "row {row}");
        }
    }
}
