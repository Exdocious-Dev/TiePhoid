// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Shared form layout and compact select controls.
//!
//! Labels sit right-aligned left of a shared vertical centre line (the longest
//! label in the group sets the offset). Multi-option picks with more than two
//! choices use a compact dropdown (tight border, limited height and width) so
//! panels stay readable. Two-option picks may stay as a paired choice.
//!
//! Faces and lists use the same neon chrome as the rest of the UI (`button_face`,
//! `outline`, `popup_box` — green-to-orange fade, inverted when hot / open).

use super::{id_n, Ui};
use crate::gfx::{with_alpha, Rect};

/// Max visible rows in a compact select list (scrolls past that).
const SELECT_ROWS: i32 = 8;
/// Horizontal pad inside the closed select and its list.
const SELECT_PAD_X: i32 = 8;
/// Extra width for the caret on the closed select.
const SELECT_CARET: i32 = 14;

/// Form column: right-aligned labels, controls immediately to the right.
#[derive(Clone, Copy, Debug)]
pub struct FormCol {
    pub x: i32,
    pub w: i32,
    pub label_w: i32,
    pub gap: i32,
}

impl FormCol {
    /// `labels` are the row titles in this group; the longest sets the centre.
    pub fn new(ui: &Ui, x: i32, w: i32, labels: &[&str]) -> Self {
        let s = ui.s();
        let gap = 8 * s;
        let want = labels.iter().map(|l| ui.measure(l)).max().unwrap_or(0);
        // Leave room for a usable control; never take more than half the row.
        let max_label = ((w - gap) / 2).max(40 * s);
        FormCol { x, w, label_w: want.min(max_label).max(36 * s), gap }
    }

    /// Label rect (right-aligned text) and control rect for a row at `y`.
    pub fn row(&self, y: i32, rh: i32) -> (Rect, Rect) {
        let lr = Rect::new(self.x, y, self.label_w, rh);
        let cx = self.x + self.label_w + self.gap;
        let cr = Rect::new(cx, y, (self.w - self.label_w - self.gap).max(0), rh);
        (lr, cr)
    }

    /// Draw a dim right-aligned label; return the control rect.
    pub fn label(&self, ui: &mut Ui, y: i32, rh: i32, text: &str) -> Rect {
        let th = ui.th;
        let (lr, cr) = self.row(y, rh);
        ui.text_right(lr, text, th.text_dim);
        cr
    }
}

/// Open compact-select state (at most one list open across the UI).
#[derive(Clone, Debug)]
pub struct SelectOpen {
    pub wid: u64,
    /// Top-left of the list (usually just under the closed control).
    pub ax: i32,
    pub ay: i32,
    /// Preferred list width (content-sized, then clamped).
    pub prefer_w: i32,
    pub labels: Vec<String>,
    pub tips: Vec<String>,
    pub selected: usize,
    /// Which options are enabled (same length as labels; default all true).
    pub enabled: Vec<bool>,
    pub scroll: i32,
    /// Ignore outside-press closes until this frame's press is gone (the click
    /// that opened the list must not close it in the same press/release).
    pub ignore_outside: bool,
}

/// Ideal closed-select width for `label` (capped so it does not dominate a panel).
pub fn select_w(ui: &Ui, label: &str, max_w: i32) -> i32 {
    let s = ui.s();
    let want = ui.measure(label) + SELECT_PAD_X * s * 2 + SELECT_CARET * s;
    want.min(max_w).max(72 * s)
}

/// Closed select face: current value + caret. Click toggles the open list.
fn select_button(ui: &mut Ui, wid: u64, r: Rect, label: &str) -> bool {
    let th = ui.th;
    let s = ui.s();
    let open = ui.st.select.as_ref().is_some_and(|o| o.wid == wid);
    let b = ui.behave(wid, r);
    #[cfg(test)]
    super::audit::label(wid, label);
    let rad = ui.radius().min(r.h / 3);
    // Same face chrome as ordinary buttons (RULES 22–23); open inverts the fade.
    let hot = b.hovered || b.held || open;
    let bg = if b.held {
        th.button_press
    } else if b.hovered || open {
        th.button_hover
    } else {
        th.button
    };
    ui.c.fill_round_rect(r, rad, bg);
    if !super::FLAT {
        ui.outline(r, rad, hot);
    }
    let pad = SELECT_PAD_X * s;
    let text_r = Rect::new(r.x + pad, r.y, (r.w - pad - SELECT_CARET * s).max(0), r.h);
    ui.c.push_clip(text_r);
    ui.text_left(text_r, label, th.text);
    ui.c.pop_clip();
    ui.text_right(
        Rect::new(r.right() - SELECT_CARET * s - 2 * s, r.y, SELECT_CARET * s, r.h),
        "v",
        if open { th.accent_hover } else { th.text_dim },
    );
    b.clicked
}

fn refresh_open(ui: &mut Ui, wid: u64, anchor: Rect, labels: &[&str], tips: &[&str], selected: usize, enabled: &[bool], just_opened: bool) {
    let s = ui.s();
    let labels_v: Vec<String> = labels.iter().map(|l| (*l).to_string()).collect();
    let tips_v: Vec<String> = if tips.is_empty() {
        vec![String::new(); labels_v.len()]
    } else {
        tips.iter().map(|t| (*t).to_string()).collect()
    };
    let enabled_v = if enabled.is_empty() {
        vec![true; labels_v.len()]
    } else {
        enabled.to_vec()
    };
    let prefer_w = labels_v.iter().map(|l| ui.measure(l)).max().unwrap_or(anchor.w) + SELECT_PAD_X * s * 2;
    let prefer_w = prefer_w.max(anchor.w).min(anchor.w.max(220 * s));
    let (scroll, ignore_outside) = match ui.st.select.as_ref().filter(|o| o.wid == wid) {
        Some(o) => (o.scroll, o.ignore_outside && (ui.inp.down[0] || just_opened)),
        None => (0, just_opened),
    };
    ui.st.select = Some(SelectOpen {
        wid,
        ax: anchor.x,
        ay: anchor.bottom() + 2 * s,
        prefer_w,
        labels: labels_v,
        tips: tips_v,
        selected,
        enabled: enabled_v,
        scroll,
        ignore_outside: ignore_outside || just_opened,
    });
}

/// Compact multi-option select in `r`. Returns a newly picked index (from the
/// list drawn at the end of the previous frame).
pub fn select(ui: &mut Ui, wid: u64, r: Rect, options: &[&str], selected: usize) -> Option<usize> {
    select_tips(ui, wid, r, options, &[], selected, &[])
}

/// Like [`select`], with per-option tips and enabled flags (empty = all on).
pub fn select_tips(ui: &mut Ui, wid: u64, r: Rect, options: &[&str], tips: &[&str], selected: usize, enabled: &[bool]) -> Option<usize> {
    select_face(ui, wid, r, None, options, tips, selected, enabled)
}

/// Like [`select_tips`], but the closed face shows `face` instead of `options[selected]`
/// (e.g. "Custom" when no preset matches).
pub fn select_face(
    ui: &mut Ui,
    wid: u64,
    r: Rect,
    face: Option<&str>,
    options: &[&str],
    tips: &[&str],
    selected: usize,
    enabled: &[bool],
) -> Option<usize> {
    let picked = if ui.st.select_pick.as_ref().is_some_and(|(w, _)| *w == wid) {
        ui.st.select_pick.take().map(|(_, i)| i)
    } else {
        None
    };
    let label = face
        .filter(|_| picked.is_none())
        .unwrap_or_else(|| options.get(picked.unwrap_or(selected)).copied().unwrap_or(""));
    let open = ui.st.select.as_ref().is_some_and(|o| o.wid == wid);
    // This select's closed face stays clickable while its list is open (the
    // rest of the UI is blocked for the list).
    let was = ui.blocked;
    if open {
        ui.blocked = false;
    }
    if select_button(ui, wid, r, label) {
        if open {
            ui.st.select = None;
        } else if !was {
            // Only open when the panel / dialog itself was interactive.
            refresh_open(ui, wid, r, options, tips, selected, enabled, true);
        }
    } else if open {
        refresh_open(ui, wid, r, options, tips, selected, enabled, false);
    }
    ui.blocked = was;
    picked
}

/// Draw the open compact-select list in front of everything. Call once per
/// frame after panel / dialog content (clips are suspended for the draw).
pub fn draw_select(ui: &mut Ui) {
    if ui.st.select.is_none() {
        return;
    }
    let (cur, stack) = ui.c.take_clips();
    let was = ui.blocked;
    ui.blocked = false;
    // The list is in front of everything, a popup drawn over the panels too
    // (e.g. Subject / tracking's settings out over the picture).
    let was_cover = ui.st.on_cover;
    ui.st.on_cover = true;
    let result = draw_select_inner(ui);
    ui.st.on_cover = was_cover;
    ui.blocked = was;
    ui.c.restore_clips(cur, stack);
    if let Some(pick) = result {
        ui.st.select_pick = Some(pick);
    }
}

fn draw_select_inner(ui: &mut Ui) -> Option<(u64, usize)> {
    let mut open = ui.st.select.clone()?;
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = 3 * s;
    let n = open.labels.len() as i32;
    let rows = n.min(SELECT_ROWS);
    let content_h = n * rh;
    let list_h = rows * rh + 2 * pad;
    let list_w = open.prefer_w.min(ui.c.bounds().w - 8 * s).max(72 * s);
    let full = ui.c.bounds();
    let ax = open.ax.clamp(full.x + 2 * s, full.right() - list_w - 2 * s);
    // Flip above the control when there is no room below.
    let ay = if open.ay + list_h > full.bottom() - 4 * s {
        (open.ay - 2 * s - list_h - rh).max(full.y + 2 * s)
    } else {
        open.ay
    };
    let box_r = Rect::new(ax, ay, list_w, list_h);
    // Same raised popup chrome as menus (RULES 22).
    ui.popup_box_r(box_r, 4 * s, true);

    let inner = Rect::new(box_r.x + pad, box_r.y + pad, box_r.w - 2 * pad, box_r.h - 2 * pad);
    let mut scroll = open.scroll;
    let view = if content_h > inner.h {
        ui.vscroll(id_n("form-sel", open.wid as usize), inner, &mut scroll, content_h, rh * 2)
    } else {
        scroll = 0;
        inner
    };
    open.scroll = scroll;

    ui.c.push_clip(view);
    let mut picked = None;
    let mut fy = view.y - scroll;
    for (i, label) in open.labels.iter().enumerate() {
        let rr = Rect::new(view.x, fy, view.w, rh);
        if fy + rh >= view.y && fy <= view.bottom() {
            let enabled = open.enabled.get(i).copied().unwrap_or(true);
            let b = ui.behave(id_n("form-sel-row", (open.wid as usize) ^ (i * 9973)), rr);
            let on = i == open.selected;
            if b.hovered && enabled {
                ui.c.fill_rect(rr, th.menu_hover);
            } else if on {
                ui.c.fill_rect(rr, with_alpha(th.accent, if th.dark { 40 } else { 28 }));
            }
            let col = if !enabled {
                th.text_faint
            } else if on {
                th.accent_hover
            } else {
                th.text
            };
            ui.text_left(rr.shrink_xy(SELECT_PAD_X * s / 2, 0), label, col);
            if let Some(tip) = open.tips.get(i).filter(|t| !t.is_empty()) {
                ui.tip(rr, tip);
            }
            if b.clicked && enabled {
                picked = Some(i);
            }
        }
        fy += rh;
    }
    ui.c.pop_clip();

    // After the opening click's button is released, outside presses close the list.
    if open.ignore_outside && !ui.inp.down[0] {
        open.ignore_outside = false;
    }
    let on_button = ui.st.active == open.wid;
    let outside = ui.inp.pressed[0] && !box_r.contains(ui.inp.mx, ui.inp.my) && !on_button;
    let close = picked.is_some()
        || (outside && !open.ignore_outside)
        || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape);

    if let Some(i) = picked {
        let wid = open.wid;
        ui.st.select = None;
        return Some((wid, i));
    }
    if close {
        ui.st.select = None;
    } else {
        ui.st.select = Some(open);
    }
    None
}

/// Two-option paired choice. Returns the new side when clicked (`true` = first).
pub fn pair(ui: &mut Ui, wid_base: u64, r: Rect, a: &str, b: &str, left_on: bool) -> Option<bool> {
    let s = ui.s();
    let gap = 4 * s;
    let half = (r.w - gap) / 2;
    let mut out = None;
    for (i, (label, on)) in [(a, true), (b, false)].into_iter().enumerate() {
        let br = Rect::new(r.x + i as i32 * (half + gap), r.y, half, r.h);
        let bh = ui.behave(wid_base.wrapping_add(i as u64 + 1), br);
        #[cfg(test)]
        super::audit::label(wid_base.wrapping_add(i as u64 + 1), label);
        let sel = left_on == on;
        let rad = ui.radius().min(br.h / 3);
        let col = ui.choice_face(br, rad, sel, &bh);
        ui.text_center(br, label, col);
        if bh.clicked && !sel {
            out = Some(on);
        }
    }
    out
}

/// Two or more named choices: compact select when `options.len() > 2`, else a
/// paired (or single) control. Returns a new index when the pick changes.
pub fn choice(ui: &mut Ui, wid: u64, r: Rect, options: &[&str], selected: usize) -> Option<usize> {
    match options.len() {
        0 => None,
        1 => None,
        2 => pair(ui, wid, r, options[0], options[1], selected == 0).map(|left| if left { 0 } else { 1 }),
        _ => select(ui, wid, r, options, selected),
    }
}

/// Slider with a reserved unit readout so the value never jumps the layout.
/// `shown` is the full text including unit (e.g. "+3 dB", "50%").
pub fn unit_slider(ui: &mut Ui, wid: u64, r: Rect, v: &mut f32, shown: &str, value_w: i32) -> bool {
    let th = ui.th;
    let vw = value_w.max(ui.measure("000%") + 4 * ui.s());
    let sr = Rect::new(r.x, r.y, (r.w - vw - 4 * ui.s()).max(20 * ui.s()), r.h);
    let moved = ui.slider(wid, sr, v);
    ui.text_right(Rect::new(sr.right(), r.y, r.w - (sr.right() - r.x), r.h), shown, th.text);
    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Canvas;
    use crate::platform::MouseButton;
    use crate::ui::{id, theme, Input, Metrics, UiState};

    #[test]
    fn form_col_uses_longest_label() {
        let mut c = Canvas::new(400, 200);
        let inp = Input::default();
        let mut st = UiState::default();
        let ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
        let f = FormCol::new(&ui, 0, 300, &["Font", "sample", "ADC", "aspect", "Cropped"]);
        assert!(f.label_w >= ui.measure("Cropped"));
        assert!(f.label_w >= ui.measure("sample"));
        let (lr, cr) = f.row(0, 20);
        assert_eq!(lr.right() + f.gap, cr.x);
    }

    #[test]
    fn select_w_is_capped() {
        let mut c = Canvas::new(400, 200);
        let inp = Input::default();
        let mut st = UiState::default();
        let ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
        let w = select_w(&ui, "A very long font name that would dominate the panel", 120);
        assert_eq!(w, 120);
        assert!(select_w(&ui, "Hi", 200) < 200);
    }

    #[test]
    fn select_opens_and_picks() {
        let mut c = Canvas::new(400, 300);
        let mut st = UiState::default();
        let opts = ["One", "Two", "Three", "Four"];
        let r = Rect::new(40, 40, 120, 20);
        let wid = id("t-sel");
        // Press then release on the closed face to open.
        let mut inp = Input::default();
        inp.inside = true;
        inp.mx = r.cx();
        inp.my = r.cy();
        inp.button_event(MouseButton::Left, true, r.cx(), r.cy());
        {
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
            assert!(select(&mut ui, wid, r, &opts, 0).is_none());
        }
        inp.end_frame();
        inp.button_event(MouseButton::Left, false, r.cx(), r.cy());
        {
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
            assert!(select(&mut ui, wid, r, &opts, 0).is_none());
            draw_select(&mut ui);
        }
        assert!(st.select.is_some(), "list stays open after the opening click");
        // App clears active on release at end of frame.
        st.active = 0;
        inp.end_frame();
        // The list opened from a popup over the rest (a cover, as Subject /
        // tracking's settings out over the picture): its rows still take clicks.
        st.cover_prev = vec![Rect::new(0, 0, 400, 300)];
        // Click the third row (index 2) under the face.
        let row_y = r.bottom() + 2 + 3 + 20 * 2 + 10;
        inp.mx = r.x + 20;
        inp.my = row_y;
        inp.button_event(MouseButton::Left, true, inp.mx, inp.my);
        {
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
            let _ = select(&mut ui, wid, r, &opts, 0);
            draw_select(&mut ui);
        }
        inp.end_frame();
        inp.button_event(MouseButton::Left, false, inp.mx, inp.my);
        {
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
            let _ = select(&mut ui, wid, r, &opts, 0);
            draw_select(&mut ui);
        }
        assert_eq!(st.select_pick, Some((wid, 2)));
        st.active = 0;
        // Next face draw consumes the pick.
        inp.end_frame();
        {
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: false };
            assert_eq!(select(&mut ui, wid, r, &opts, 0), Some(2));
        }
    }
}
