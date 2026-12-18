// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio fades on clips: the little bumpers at a clip's top corners (drag
//! them for the fade length, click one for the Fades box) and the Fades box
//! itself - lengths, the curve, and a listen button. The box floats near the
//! clip; clicking anywhere else keeps its settings and makes them the
//! default for new fades (your preset).

use super::editor::Editor;
use super::timeline_popups::{chip, chip_w};
use crate::gfx::Rect;
use crate::ui::{id, id_n, Ui};

/// Fade curves: how the level rises from silence (falls the same way back).
pub const CURVES: [(&str, &str); 4] = [
    ("Natural", "Starts gently, rises faster: sounds even to the ear (the classic fade)"),
    ("Linear", "A straight line: quick to start, slow to finish"),
    ("Even", "Equal power: holds the loudness up through the middle (good for crossfades)"),
    ("S-curve", "Eases in and out at both ends: the smoothest start and finish"),
];

/// Gain (0..1) of curve `c` at `k` (0 = silent, 1 = full).
pub fn curve(c: u8, k: f32) -> f32 {
    let k = k.clamp(0.0, 1.0);
    match c {
        1 => k,
        2 => (k * std::f32::consts::FRAC_PI_2).sin(),
        3 => k * k * (3.0 - 2.0 * k),
        _ => k * k,
    }
}

/// The fades new bumper drags and the Fades box start from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FadePreset {
    pub fade_in: f64,
    pub fade_out: f64,
    pub curve: u8,
}

impl Default for FadePreset {
    fn default() -> Self {
        FadePreset { fade_in: 0.5, fade_out: 0.5, curve: 0 }
    }
}

/// The open Fades box: which clip, where, and whether it opened this frame.
#[derive(Clone, Debug)]
pub struct FadeBox {
    pub clip: u64,
    pub x: i32,
    pub y: i32,
    pub fresh: bool,
    pub rect: Rect,
}

impl Editor {
    /// Opens the Fades box for `clip` near (x, y): a clip without fades gets
    /// the preset at once (one undo step for everything done in the box).
    pub fn open_fade_box(&mut self, clip: u64, x: i32, y: i32) {
        let Some(i) = self.clips.iter().position(|c| c.id == clip) else { return };
        self.record_edit("Fades");
        let p = self.fade_preset;
        let c = &mut self.clips[i];
        if c.afx.fade_in <= 0.0 && c.afx.fade_out <= 0.0 {
            c.afx.fade_in = p.fade_in.min(c.dur / 2.0);
            c.afx.fade_out = p.fade_out.min(c.dur / 2.0);
            c.afx.fade_curve = p.curve;
        }
        self.fade_box = Some(FadeBox { clip, x, y, fresh: true, rect: Rect::default() });
    }

    /// Plays `secs` from `at` on the timeline, then stops (the Listen buttons).
    pub fn listen(&mut self, at: f64, secs: f64) {
        if self.listen_stop.is_none() {
            self.listen_return = Some(self.program.position);
        }
        self.program.position = at.max(0.0);
        self.program.playing = true;
        self.listen_stop = Some(at.max(0.0) + secs);
    }
}

/// Draws the box; true when it closed (clicked elsewhere = kept, and saved as the preset).
pub fn draw_fade_box(ui: &mut Ui, ed: &mut Editor) -> bool {
    let Some(mut fb) = ed.fade_box.clone() else { return false };
    let Some(ci) = ed.clips.iter().position(|c| c.id == fb.clip) else {
        ed.fade_box = None;
        return true;
    };
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let full = ui.c.bounds();
    let w = 300 * s;
    let h = 7 * rh + 40 * s;
    let x = (fb.x - w / 2).clamp(full.x + 4 * s, full.right() - w - 4 * s);
    let y = if fb.y + h + 10 * s < full.bottom() - ui.m.status_h { fb.y + 10 * s } else { (fb.y - h - 10 * s).max(full.y + ui.m.menu_h) };
    let b = Rect::new(x, y, w, h);
    fb.rect = b;
    // Clicked elsewhere (or the x): keep, remember as the preset, close.
    let x_r = Rect::new(b.right() - 26 * s, b.y + 6 * s, 20 * s, 20 * s);
    let x_hit = !fb.fresh && ui.inp.pressed[0] && x_r.contains(ui.inp.mx, ui.inp.my);
    if x_hit || (!fb.fresh && (ui.inp.pressed[0] || ui.inp.pressed[1]) && !b.contains(ui.inp.mx, ui.inp.my)) {
        let c = &ed.clips[ci];
        ed.fade_preset = FadePreset { fade_in: if c.afx.fade_in > 0.0 { c.afx.fade_in } else { ed.fade_preset.fade_in }, fade_out: if c.afx.fade_out > 0.0 { c.afx.fade_out } else { ed.fade_preset.fade_out }, curve: c.afx.fade_curve };
        ed.fade_box = None;
        return true;
    }
    fb.fresh = false;
    ui.popup_box(b);
    let pad = 12 * s;
    let inner = Rect::new(b.x + pad, b.y + 8 * s, b.w - 2 * pad, b.h - 16 * s);
    let mut yy = inner.y;
    ui.text_left(Rect::new(inner.x, yy, inner.w, rh), "Fades", th.text);
    let xh = ui.hover(x_r);
    ui.close_face(x_r, xh);
    ui.tip(x_r, "Close");
    yy += rh;
    let (start, end, dur) = (ed.clips[ci].start, ed.clips[ci].end(), ed.clips[ci].dur);
    // Lengths with - / +.
    for (k, label) in ["Fade in", "Fade out"].into_iter().enumerate() {
        ui.text_left(Rect::new(inner.x, yy, 100 * s, rh), label, th.text_dim);
        let bw = 26 * s;
        let plus = Rect::new(inner.right() - bw, yy + s, bw, rh - 2 * s);
        let val = Rect::new(plus.x - 64 * s, yy, 64 * s, rh);
        let minus = Rect::new(val.x - bw, yy + s, bw, rh - 2 * s);
        let a = &ed.clips[ci].afx;
        let v = if k == 0 { a.fade_in } else { a.fade_out };
        ui.text_center(val, &if v > 0.0 { format!("{v:.1} s") } else { "off".to_string() }, th.text);
        let step = if ui.inp.mods.shift { 0.5 } else { 0.1 };
        let d = if ui.button(id_n("fb-minus", k), minus, "-") {
            -step
        } else if ui.button(id_n("fb-plus", k), plus, "+") {
            step
        } else {
            0.0
        };
        if d != 0.0 {
            let a = &mut ed.clips[ci].afx;
            let other = if k == 0 { a.fade_out } else { a.fade_in };
            let nv = ((v + d) * 10.0).round() / 10.0;
            let nv = nv.clamp(0.0, (dur - other).max(0.0));
            if k == 0 {
                a.fade_in = nv;
            } else {
                a.fade_out = nv;
            }
        }
        yy += rh + 2 * s;
    }
    // Curve.
    ui.text_left(Rect::new(inner.x, yy, inner.w, rh), "Curve", th.text_dim);
    yy += rh;
    let mut cx = inner.x;
    for (k, (name, tip)) in CURVES.iter().enumerate() {
        let cw = chip_w(ui, name);
        let r = Rect::new(cx, yy, cw, rh);
        ui.tip(r, tip);
        if chip(ui, id_n("fb-curve", k), r, name, ed.clips[ci].afx.fade_curve as usize == k) {
            ed.clips[ci].afx.fade_curve = k as u8;
        }
        cx += cw + 4 * s;
    }
    yy += rh + 8 * s;
    // Listen at either end, or take the fades off.
    let bw = (inner.w - 8 * s) / 3;
    let (fi, fo) = (ed.clips[ci].afx.fade_in, ed.clips[ci].afx.fade_out);
    let r0 = Rect::new(inner.x, yy, bw, rh);
    let r1 = Rect::new(inner.x + bw + 4 * s, yy, bw, rh);
    let r2 = Rect::new(inner.x + 2 * (bw + 4 * s), yy, bw, rh);
    ui.tip(r0, "Play the start of the clip with its fade in");
    ui.tip(r1, "Play the end of the clip with its fade out");
    if ui.accent_button(id("fb-l0"), r0, "Listen: in") {
        ed.listen(start, (fi + 1.5).min(dur));
    }
    if ui.accent_button(id("fb-l1"), r1, "Listen: out") {
        let back = (fo + 1.5).min(dur);
        ed.listen(end - back, back);
    }
    if ui.button(id("fb-off"), r2, "No fades") {
        ed.clips[ci].afx.fade_in = 0.0;
        ed.clips[ci].afx.fade_out = 0.0;
    }
    yy += rh + 6 * s;
    ui.text_wrap(Rect::new(inner.x, yy, inner.w, 2 * rh), "Click anywhere else to keep these: they become your default fades.", th.text_faint);
    ed.fade_box = Some(fb);
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_run_from_silence_to_full() {
        for c in 0..4u8 {
            assert_eq!(curve(c, 0.0), 0.0);
            assert!((curve(c, 1.0) - 1.0).abs() < 1e-6);
            assert!(curve(c, 0.3) < curve(c, 0.6));
        }
        assert!(curve(2, 0.5) > curve(1, 0.5) && curve(1, 0.5) > curve(0, 0.5));
    }
}
