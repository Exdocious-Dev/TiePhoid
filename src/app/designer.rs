// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Title designer window: presets (built in and your own) on the left, a
//! stage in the middle (the frame with room around it, so layers can wait
//! outside and fly in), the layers and their settings on the right, and a
//! keyframe strip along the bottom.
//!
//! Keyframes: a layer with one keyframe just sits where it is (changes edit
//! it). With two or more, changes made between keyframes are a draft until
//! "Set keyframe" stores them at the playhead; moving the playhead never adds
//! keyframes by itself. Drag a layer on the stage to move it; Shift keeps it
//! to the frame's centre lines. The selected layer has handles (corners, edge
//! middles, centre): dragging one moves the layer, Shift+drag scales it from
//! the opposite handle. Dragged points hook onto the frame's corners, edge
//! middles and centre, the same just outside the frame, the safe area and
//! the other layers' handles when close; Alt shows them all.

use super::design::{self, Content, Design, Ease, Key, Layer, EASES};
use super::timeline_popups::{chip, chip_w};
use crate::gfx::{rgb, with_alpha, Rect};
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};

const COLOURS: [u32; 10] = [0xFFFF_FFFF, 0xFF10_1014, 0xFF80_8088, 0xFFFF_D23C, 0xFFFF_5050, 0xFFFF_9632, 0xFF3C_C8FF, 0xFF50_E080, 0xFFFF_64DC, 0xFF96_64FF];

pub struct Designer {
    /// The title being changed (index on the timeline), or None for a new one.
    pub target: Option<usize>,
    pub design: Design,
    sel: usize,
    t: f64,
    playing: Option<(std::time::Instant, f64)>,
    draft: Option<Key>,
    text: TextField,
    name: TextField,
    drag: Option<StageDrag>,
    fonts: Option<Vec<(String, String)>>,
    prop_scroll: i32,
    prop_total: i32,
    pub rect: Rect,
    /// Live changes to the timeline title have their undo step already.
    pub recorded: bool,
    /// The colour wheel: which colour (0 letters, 1 outline, 2 box), where it
    /// opened, its hue / saturation / value and which part is held.
    wheel: Option<(u8, i32, i32)>,
    wheel_hsv: (f32, f32, f32),
    wheel_grab: u8,
    /// The wheel's box last frame (clicks there don't reach what's under it).
    wheel_rect: Rect,
    wheel_fresh: bool,
    /// Keyframe timeline: pixels per second at UI scale 1 (0 = fit the length),
    /// its scroll (seconds), lane scroll (pixels) and a keyframe being dragged
    /// (layer, key index, its time at the press, mouse x at the press).
    tl_zoom: f64,
    tl_scroll: f64,
    tl_vscroll: i32,
    key_drag: Option<(usize, usize, f64, i32)>,
    /// Ctrl+drag off a keyframe: (layer, the key copied, mouse x at the press,
    /// the copy's index once the mouse is 16 px away; it follows the mouse).
    key_clone: Option<(usize, usize, i32, Option<usize>)>,
    /// The "+ Sound here" list is open at (x, y).
    sound_dd: Option<(i32, i32)>,
    /// That list replaces this sound's file instead of adding one.
    sound_replace: Option<usize>,
    /// A sound mark's right-click menu at (x, y).
    sound_menu: Option<(i32, i32, usize)>,
    /// A sound mark being dragged along the time bar.
    sound_drag: Option<usize>,
    /// Whether the designer was blocked by what is over it (its own menus
    /// are drawn with this, everything else blocked while one is open).
    outer_blocked: bool,
    /// "From a file..." was picked in the sound list (draw passes it on).
    want_sound_file: bool,
    /// The timeline's zoom buttons stay open (clicked), as on the editor's timeline.
    zoom_pinned: bool,
    /// The zoom buttons are showing (the pointer went to the magnifier).
    zoom_open: bool,
    /// The horizontal scroll bar's grab point while dragged.
    bar_anchor: Option<(u64, i32, f64)>,
    /// Drawn in its own window (filling it) instead of over the editor.
    pub detached: bool,
    /// Its own window stays in front of every window (pinned on top).
    pub on_top: bool,
    /// What its title on the timeline holds as last written (to find the title
    /// again if the timeline changed while the designer was in its own window).
    pub follows: Option<Design>,
    /// Over the editor: where it was dragged to (its title bar), and a drag
    /// under way (mouse and position at the press).
    pos: Option<(i32, i32)>,
    move_drag: Option<(i32, i32, i32, i32)>,
    /// Undo / redo: the design before each change, and after an undo.
    undo: Vec<Design>,
    redo: Vec<Design>,
    /// A change under way (a drag, typing): the design before it, and when it last changed.
    change_from: Option<(Design, std::time::Instant)>,
    /// A layer is selected (else nothing is: the panel offers adding things).
    chosen: bool,
    /// A press on the stage: when, where, and the design then (held still for a
    /// second, it lists every layer under the mouse instead).
    press: Option<(std::time::Instant, i32, i32, Design)>,
    /// That list: where, and the layers under the mouse (front first).
    pick_menu: Option<(i32, i32, Vec<usize>)>,
    /// A layer being dragged to another level in the list.
    layer_drag: Option<usize>,
    /// Where the frame was drawn last (screen pixels).
    frame_rect: Rect,
    /// Saving as a custom title: the name being confirmed (the original's to
    /// replace it, a new one for a copy of its own).
    save_prompt: Option<TextField>,
    /// Its category: one already in use (typed or picked from the list) or a
    /// new one (made by saving into it); the list is open.
    save_cat: TextField,
    save_cat_list: bool,
    /// The selected layer's label being typed, and which layer it was loaded for.
    label: TextField,
    label_for: Option<usize>,
    /// The layer list's scroll and its last click (for double-click).
    layer_scroll: i32,
    last_row_click: Option<(usize, std::time::Instant)>,
    /// Settings sections folded away.
    closed: std::collections::HashSet<u8>,
    /// The presets' scroll, and their little pictures (by name and size).
    preset_scroll: i32,
    thumbs: std::collections::HashMap<(String, i32), Vec<u32>>,
    /// A custom title card's right-click menu: where, its file, the title, opened this frame.
    card_menu: Option<(i32, i32, std::path::PathBuf, Box<Design>, bool)>,
    /// "Delete this custom title?", asked here (in its own window the app's
    /// question would be hidden behind it): the question and the file.
    asking: Option<(super::project_ops::Ask, std::path::PathBuf)>,
    /// The areas' sizes (unscaled pixels): presets width, settings width,
    /// keyframe timeline height (0: as it fits). Dragged at the gaps between
    /// them; kept for next time.
    panes: [i32; 3],
    /// A gap being dragged: (which, mouse at the start, its size then).
    pane_drag: Option<(usize, i32, i32)>,
    /// A message for the status bar.
    note: Option<String>,
}

/// A drag on the stage: mouse and layer state at the press.
#[derive(Clone, Copy)]
struct StageDrag {
    mx: i32,
    my: i32,
    x0: f32,
    y0: f32,
    /// The handle held (see `handle_points`), or None: the layer's body.
    handle: Option<usize>,
    /// Shift at the press on a handle: scaling instead of moving.
    scaling: bool,
    /// The layer's box at the press (frame pixels: x, y, w, h).
    rect0: (f32, f32, f32, f32),
    /// Its width / height stretch and turn at the press.
    sx0: f32,
    sy0: f32,
    rot0: f32,
    /// What resizing works from: a point of the layer that sat on an anchor
    /// point at the press (frame pixels), else None (its centre).
    anchor: Option<(f32, f32)>,
    /// The mouse has gone past the jitter allowance (nothing moves before).
    moved: bool,
}

/// A box's handle points: corners and edge middles clockwise from the top
/// left, then the centre.
fn handle_points(r: (f32, f32, f32, f32)) -> [(f32, f32); 9] {
    let (x, y, w, h) = r;
    let (cx, cy, rx, by) = (x + w / 2.0, y + h / 2.0, x + w, y + h);
    [(x, y), (cx, y), (rx, y), (rx, cy), (rx, by), (cx, by), (x, by), (x, cy), (cx, cy)]
}

/// The handle across from handle `i` (the centre stays the centre).
fn opposite(i: usize) -> usize {
    if i == 8 {
        8
    } else {
        (i + 4) % 8
    }
}

/// Points a dragged layer hooks onto (frame pixels): the frame's corners,
/// edge middles and centre, the same half a margin outside it (for waiting
/// off-screen), the safe area's, and the other layers' handles.
/// The file the designer's area sizes are kept in.
fn panes_file() -> Option<std::path::PathBuf> {
    super::prefs::config_dir().map(|d| d.join("designer-areas.txt"))
}

/// The designer's area sizes as last left (else the usual ones).
fn load_panes() -> [i32; 3] {
    let mut p = [214, 330, 0];
    if let Some(t) = panes_file().and_then(|f| std::fs::read_to_string(f).ok()) {
        for (k, v) in t.split_whitespace().take(3).enumerate() {
            if let Ok(v) = v.parse::<i32>() {
                p[k] = v.clamp(0, 4000);
            }
        }
    }
    p
}

fn save_panes(p: [i32; 3]) {
    if let Some(f) = panes_file() {
        let _ = std::fs::write(f, format!("{} {} {}", p[0], p[1], p[2]));
    }
}

/// A dashed outline (dashes `dash` long).
fn dashed_rect(ui: &mut Ui, r: Rect, dash: i32, col: u32) {
    let dash = dash.max(2);
    let mut x = r.x;
    while x < r.right() {
        let w = dash.min(r.right() - x);
        ui.c.fill_rect(Rect::new(x, r.y, w, 1), col);
        ui.c.fill_rect(Rect::new(x, r.bottom() - 1, w, 1), col);
        x += 2 * dash;
    }
    let mut y = r.y;
    while y < r.bottom() {
        let h = dash.min(r.bottom() - y);
        ui.c.fill_rect(Rect::new(r.x, y, 1, h), col);
        ui.c.fill_rect(Rect::new(r.right() - 1, y, 1, h), col);
        y += 2 * dash;
    }
}

/// The title-safe area's margins in a `fw` x `fh` frame: 5% of the width at
/// the sides, 5% of the height at the top and bottom (the faint line on the
/// stage, and its hook points, are both this).
fn safe_margins(fw: f32, fh: f32) -> (f32, f32) {
    ((fw * 0.05).round(), (fh * 0.05).round())
}

fn hook_points(fw: f32, fh: f32, others: &[(f32, f32, f32, f32)]) -> Vec<(f32, f32)> {
    let mut v = Vec::new();
    let (mx, my) = safe_margins(fw, fh);
    for r in [(0.0, 0.0, fw, fh), (-mx, -my, fw + 2.0 * mx, fh + 2.0 * my), (mx, my, fw - 2.0 * mx, fh - 2.0 * my)] {
        v.extend(handle_points(r));
    }
    for r in others {
        v.extend(handle_points(*r));
    }
    v
}

/// The shift that hooks one of `pts` onto the nearest of `hooks` within
/// `range` (frame pixels), and the hook used.
fn hook(pts: &[(f32, f32)], hooks: &[(f32, f32)], range: f32) -> Option<((f32, f32), (f32, f32))> {
    let mut best: Option<(f32, (f32, f32), (f32, f32))> = None;
    for p in pts {
        for h in hooks {
            let d = ((p.0 - h.0).powi(2) + (p.1 - h.1).powi(2)).sqrt();
            if d <= range && best.is_none_or(|b| d < b.0) {
                best = Some((d, (h.0 - p.0, h.1 - p.1), *h));
            }
        }
    }
    best.map(|b| (b.1, b.2))
}

pub enum DesignerUi {
    None,
    /// Delete this custom title preset (it has asked already).
    Delete(std::path::PathBuf),
    Close,
    /// Put the design on the timeline (new) or back into its title.
    Apply,
    /// Open the file browser for a PNG picture layer.
    PickPicture,
    /// Open the file browser for a sound file (copied into the sounds folder,
    /// then placed at the playhead).
    PickSound,
    /// Put the timeline title back as it was (undo the live changes) and close.
    Revert,
    Notify(String),
}

impl Designer {
    /// Its own window's size and the strip that drags it (as it sits over a
    /// `full`-sized main window).
    pub fn popup_size(s: i32, full: Rect, menu_h: i32, status_h: i32) -> (i32, i32, (i32, i32, i32, i32)) {
        let (w, h) = (full.w - 48 * s, full.h - menu_h - status_h - 24 * s);
        (w, h, (0, 0, w - 170 * s, 30 * s))
    }

    /// A new window starts where the title is in view.
    pub fn at_start(mut self) -> Designer {
        self.t = self.design.shows_at();
        self
    }

    pub fn new(target: Option<usize>, design: Design) -> Designer {
        let mut d = Designer {
            target,
            design,
            sel: 0,
            t: 0.0,
            playing: None,
            draft: None,
            text: TextField::default(),
            name: TextField::default(),
            drag: None,
            fonts: None,
            prop_scroll: 0,
            prop_total: 0,
            rect: Rect::default(),
            recorded: false,
            wheel: None,
            wheel_hsv: (0.0, 0.0, 1.0),
            wheel_grab: 0,
            wheel_rect: Rect::default(),
            wheel_fresh: false,
            tl_zoom: 0.0,
            tl_scroll: 0.0,
            tl_vscroll: 0,
            key_drag: None,
            sound_dd: None, sound_replace: None, sound_menu: None, sound_drag: None, outer_blocked: false, want_sound_file: false, key_clone: None, zoom_pinned: false, on_top: false, follows: None, zoom_open: false, bar_anchor: None, detached: false, pos: None, move_drag: None,
            undo: Vec::new(),
            redo: Vec::new(),
            change_from: None,
            chosen: true,
            press: None,
            pick_menu: None,
            layer_drag: None,
            frame_rect: Rect::default(),
            save_prompt: None,
            save_cat: TextField::default(),
            save_cat_list: false,
            label: TextField::default(),
            label_for: None,
            layer_scroll: 0,
            last_row_click: None,
            closed: [5u8, 6].into_iter().collect(),
            preset_scroll: 0,
            thumbs: std::collections::HashMap::new(),
            card_menu: None,
            asking: None,
            panes: load_panes(),
            pane_drag: None,
            note: None,
        };
        d.design.give_ids();
        d.name.set(&d.design.name);
        d.retidy();
        d.load_text();
        d
    }

    /// Keeps the layers in their order (each right after what places it); the
    /// selection and a dragged row stay on the same layers.
    fn retidy(&mut self) {
        let id_at = |d: &Design, i: Option<usize>| i.and_then(|i| d.layers.get(i)).map(|l| l.id);
        let (sel, drag) = (id_at(&self.design, Some(self.sel)), id_at(&self.design, self.layer_drag));
        if !self.design.tidy() {
            return;
        }
        if let Some(i) = sel.and_then(|id| self.design.index_of(id)) {
            self.sel = i;
        }
        self.layer_drag = drag.and_then(|id| self.design.index_of(id));
        self.draft = None;
    }

    pub fn typing(&self) -> bool {
        self.text.focused || self.name.focused || self.label.focused || self.save_prompt.as_ref().is_some_and(|f| f.focused) || (self.save_prompt.is_some() && self.save_cat.focused)
    }

    /// The playhead (seconds into the title).
    pub fn time(&self) -> f64 {
        self.t
    }

    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
    }

    /// Screenshots: the playhead at `t`.
    #[cfg(test)]
    pub fn seek(&mut self, t: f64) {
        self.t = t;
    }

    /// Screenshots: layer `i` selected.
    #[cfg(test)]
    pub fn shot_select(mut self, i: usize) -> Designer {
        self.sel = i;
        self.chosen = true;
        self.load_text();
        self
    }

    /// Screenshots: the selected layer's first word shifted right and selected.
    #[cfg(test)]
    pub fn shot_word(&mut self) {
        if let Some(Content::Text { text, spans, .. }) = self.design.layers.get_mut(self.sel).map(|l| &mut l.content) {
            *text = "Your Name here".into();
            spans.push(design::Span { a: 5, b: 9, align: 3, shift: 1.5 });
            self.load_text();
            self.text.anchor = Some(5);
            self.text.caret = 9;
            self.text.focused = true;
        }
    }

    fn load_text(&mut self) {
        if let Some(Content::Text { text, spans, .. }) = self.design.layers.get_mut(self.sel).map(|l| &mut l.content) {
            // Word ranges only inside its words (a damaged or older title may have others).
            let n = text.chars().count();
            spans.retain(|sp| sp.a < sp.b && sp.b <= n);
            self.text.set(text);
        }
    }

    /// Adds a sound (a file name in the sounds folder) at the playhead.
    pub fn add_sound(&mut self, name: &str) {
        self.design.sounds.push(design::TitleSound { t: self.t, name: name.to_string(), db: -6.0 });
        self.design.sounds.sort_by(|a, b| a.t.total_cmp(&b.t));
    }

    /// Adds a PNG picture layer (from the file browser).
    pub fn add_picture(&mut self, path: &str) {
        let mut l = Layer::text("Picture", "", 0.1, 0);
        l.name = design::file_name(path);
        l.content = Content::Picture { path: path.to_string(), size: 0.3, tint: 0, flip: false, stretch: false };
        self.design.layers.push(l);
        self.design.give_ids();
        self.sel = self.design.layers.len() - 1;
        self.draft = None;
    }

    /// The design as shown: with the draft (unsaved change) applied.
    pub fn shown(&self) -> Design {
        let mut d = self.design.clone();
        if let (Some(k), Some(l)) = (self.draft, d.layers.get_mut(self.sel)) {
            l.set_key(k);
        }
        d
    }

    /// Changes the selected layer's place / scale / opacity at the playhead.
    fn edit_key(&mut self, f: impl Fn(&mut Key)) {
        let t = self.t;
        let Some(l) = self.design.layers.get_mut(self.sel) else { return };
        if let Some(i) = l.key_at(t) {
            f(&mut l.keys[i]);
        } else if l.keys.len() == 1 {
            f(&mut l.keys[0]);
        } else {
            let mut k = self.draft.unwrap_or(l.state(t));
            k.t = t;
            f(&mut k);
            self.draft = Some(k);
        }
    }

    fn set_keyframe(&mut self) {
        let t = self.t;
        let Some(l) = self.design.layers.get_mut(self.sel) else { return };
        let k = self.draft.take().unwrap_or(Key { t, ..l.state(t) });
        l.set_key(Key { t, ..k });
    }

    pub fn draw(&mut self, ui: &mut Ui) -> DesignerUi {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let full = ui.c.bounds();
        let mut res = DesignerUi::None;
        // Ctrl+Z / Ctrl+Y (Ctrl+Shift+Z): its own undo and redo (the words being
        // typed keep theirs).
        if !self.typing() {
            for (k, m) in ui.inp.keys.iter() {
                if m.ctrl && matches!(k, crate::platform::Key::Char('z' | 'Z')) {
                    if m.shift {
                        self.redo_step();
                    } else {
                        self.undo_step();
                    }
                } else if m.ctrl && matches!(k, crate::platform::Key::Char('y' | 'Y')) {
                    self.redo_step();
                }
            }
        }
        self.retidy();
        let before = self.design.clone();
        // The colour wheel is on top: under it, nothing else takes the mouse.
        let was_blocked = ui.blocked;
        self.outer_blocked = was_blocked;
        if self.asking.is_some() || (self.wheel.is_some() && (self.wheel_rect.contains(ui.inp.mx, ui.inp.my) || self.wheel_grab != 0)) {
            ui.blocked = true;
        }
        // One of its own menus open: it takes every click, nothing under it reacts.
        if self.sound_dd.is_some() || self.sound_menu.is_some() || self.pick_menu.is_some() || self.save_prompt.is_some() {
            ui.blocked = true;
        }
        let m = 24 * s;
        let b = if self.detached {
            full
        } else {
            // Over the editor: where it was dragged (kept inside the window).
            let (w, h) = (full.w - 2 * m, full.h - ui.m.menu_h - ui.m.status_h - m);
            let (x0, y0) = self.pos.unwrap_or((full.x + m, full.y + ui.m.menu_h + m / 2));
            let x = x0.clamp(full.x - w + 120 * s, full.right() - 120 * s);
            let y = y0.clamp(full.y, full.bottom() - 40 * s);
            Rect::new(x, y, w, h)
        };
        self.rect = b;
        if self.design.roll > 0.0 {
            self.design.fit_roll();
        }
        if let Some((t0, at)) = self.playing {
            self.t = (at + t0.elapsed().as_secs_f64()) % self.design.len.max(0.1);
        }
        ui.popup_box(b);
        // Title bar: drags the designer around (its own window drags by it too).
        let what = if self.target.is_some() { "this title on the timeline (changes show right away; Ctrl+Z undoes them)" } else { "a new title" };
        let bar = Rect::new(b.x, b.y, b.w - 40 * s, 30 * s);
        if !self.detached {
            let bb = ui.behave(id("ds-titlebar"), bar);
            if bb.hovered || self.move_drag.is_some() {
                ui.st.cursor = crate::platform::Cursor::Move;
            }
            if ui.inp.pressed[0] && bb.hovered {
                self.move_drag = Some((ui.inp.mx, ui.inp.my, b.x, b.y));
            }
            if let Some((mx0, my0, x0, y0)) = self.move_drag {
                if ui.inp.down[0] {
                    self.pos = Some((x0 + ui.inp.mx - mx0, y0 + ui.inp.my - my0));
                } else {
                    self.move_drag = None;
                }
            }
        }
        ui.text_left(Rect::new(b.x + 14 * s, b.y + 6 * s, b.w - 60 * s, rh), &format!("Title designer: {what}"), th.text);
        if self.detached {
            super::timeline_popups::pin_top_chip(ui, id("ds-pin"), Rect::new(b.x, b.y + 4 * s, b.w, 26 * s), b.right() - 36 * s, &mut self.on_top);
        }
        if ui.close_button(id("ds-x"), Rect::new(b.right() - 32 * s, b.y + 6 * s, 24 * s, 22 * s)) {
            res = DesignerUi::Close;
        }
        // Undo / redo (Ctrl+Z, Ctrl+Y), left of the pin / close.
        {
            let uw = 58 * s;
            let rr = Rect::new(b.right() - 32 * s - (if self.detached { 120 * s } else { 8 * s }) - uw, b.y + 6 * s, uw, 22 * s);
            let ur = Rect::new(rr.x - uw - 4 * s, rr.y, uw, rr.h);
            ui.tip(ur, "Undo the last change in the designer (Ctrl+Z)");
            ui.tip(rr, "Redo it (Ctrl+Y or Ctrl+Shift+Z)");
            if ui.button(id("ds-undo"), ur, "Undo") {
                self.undo_step();
            }
            if ui.button(id("ds-redo"), rr, "Redo") {
                self.redo_step();
            }
        }
        let body = Rect::new(b.x + 10 * s, b.y + 34 * s, b.w - 20 * s, b.h - 44 * s);
        // The areas' sizes: as dragged (within limits that keep each usable).
        let lw = (self.panes[0] * s).clamp(140 * s, (body.w / 3).max(140 * s));
        let rw = (self.panes[1] * s).clamp(260 * s, (body.w * 2 / 5).max(260 * s));
        let left = Rect::new(body.x, body.y, lw, body.h);
        let right = Rect::new(body.right() - rw, body.y, rw, body.h);
        // The stage takes what the keyframe timeline doesn't need; the frame sits
        // in it with room around for layers waiting off-screen.
        let mid_w = right.x - left.right() - 20 * s;
        let fit_strip = 7 * rh + 46 * s;
        let want = if self.panes[2] > 0 { self.panes[2] * s } else { fit_strip };
        let strip_h = want.clamp(4 * rh + 46 * s, (body.h - 128 * s).max(4 * rh + 46 * s));
        let stage_h = (body.h - strip_h - 8 * s).max(80 * s);
        let mid = Rect::new(left.right() + 10 * s, body.y, mid_w, stage_h);
        let strip = Rect::new(mid.x, mid.bottom() + 8 * s, mid.w, body.bottom() - mid.bottom() - 8 * s);
        self.drag_panes(ui, [Rect::new(left.right(), body.y, mid.x - left.right(), body.h), Rect::new(mid.right(), body.y, right.x - mid.right(), body.h), Rect::new(mid.x, mid.bottom(), mid.w, strip.y - mid.bottom())], [lw / s, rw / s, strip_h / s]);

        // ---- presets: a little picture of each, two across
        ui.text_left(Rect::new(left.x, left.y, left.w, rh), "Presets", th.text);
        let mut builtin = design::template_presets();
        builtin.extend(design::builtin_presets());
        let saved = design::saved_presets();
        let mut load: Option<Design> = None;
        let mut del: Option<std::path::PathBuf> = None;
        let list = Rect::new(left.x, left.y + rh + 4 * s, left.w, left.bottom() - rh - 10 * s - (left.y + rh + 4 * s));
        ui.c.fill_round_rect(list, 4 * s, th.panel_alt);
        let gap = 6 * s;
        let inner_w = list.w - 8 * s - ui.bar_w() - 2 * s;
        let cw = (inner_w - gap) / 2;
        let card_h = cw * 9 / 16 + rh + 2 * s;
        let rows = |n: usize| (n as i32 + 1) / 2;
        let content = rows(builtin.len()) * (card_h + gap) + if saved.is_empty() { 0 } else { rh + 4 * s + rows(saved.len()) * (card_h + gap) };
        let view = ui.vscroll(id("ds-pre-bar"), list.shrink(4 * s), &mut self.preset_scroll, content, card_h + gap);
        ui.c.push_clip(view);
        let mut y0 = view.y - self.preset_scroll;
        for (i, d) in builtin.iter().enumerate() {
            let cr = Rect::new(view.x + (i as i32 % 2) * (cw + gap), y0 + (i as i32 / 2) * (card_h + gap), cw, card_h);
            if cr.bottom() >= view.y && cr.y <= view.bottom() && self.preset_card(ui, id_n("ds-pre", i), cr, d, None).0 {
                load = Some(d.clone());
            }
        }
        y0 += rows(builtin.len()) * (card_h + gap);
        if !saved.is_empty() {
            ui.text_left(Rect::new(view.x + 2 * s, y0, view.w, rh), "Yours", th.text_dim);
            y0 += rh + 4 * s;
            for (i, (p, d)) in saved.iter().enumerate() {
                let cr = Rect::new(view.x + (i as i32 % 2) * (cw + gap), y0 + (i as i32 / 2) * (card_h + gap), cw, card_h);
                if cr.bottom() < view.y || cr.y > view.bottom() {
                    continue;
                }
                let (open, gone) = self.preset_card(ui, id_n("ds-mine", i), cr, d, Some(id_n("ds-mine-x", i)));
                if ui.hover(cr) && ui.inp.pressed[1] {
                    self.card_menu = Some((ui.inp.mx, ui.inp.my, p.clone(), Box::new(d.clone()), true));
                }
                if open {
                    load = Some(d.clone());
                }
                if gone {
                    del = Some(p.clone());
                }
            }
        }
        ui.c.pop_clip();
        if let Some(d) = load {
            self.load_preset(d);
        }
        if let Some(p) = del {
            self.ask_delete(p);
        }
        // Saving as a custom title: only when asked, the name confirmed each time.
        let save_r = Rect::new(left.x, left.bottom() - rh, left.w, rh);
        ui.tip(save_r, "Keep this as your own custom title (Titles > Custom, in every project): its name is asked (the same name replaces it, a new name makes a copy of its own)");
        let saved_clicked = if self.target.is_some() { ui.button(id("ds-save"), save_r, "Save as custom title...") } else { ui.accent_button(id("ds-save"), save_r, "Save as custom title...") };
        if saved_clicked {
            let mut f = TextField { focused: true, ..Default::default() };
            f.set(if self.design.name.trim().is_empty() { "My title" } else { self.design.name.trim() });
            f.select_all();
            self.save_prompt = Some(f);
            self.save_cat = TextField::default();
            self.save_cat.set(self.design.category.trim());
            self.save_cat_list = false;
        }

        // ---- stage: the frame with half a frame of room each side
        ui.c.fill_rect(mid, rgb(14, 15, 19));
        let fw = (mid.w * 76 / 100).min(mid.h * 76 / 100 * 16 / 9);
        let fh = fw * 9 / 16;
        let frame = Rect::new(mid.cx() - fw / 2, mid.cy() - fh / 2, fw, fh);
        self.frame_rect = frame;
        // See-through: a title is drawn over the video, nothing is behind it.
        let cell = 8 * s;
        for cy in 0..(frame.h + cell - 1) / cell {
            for cx in 0..(frame.w + cell - 1) / cell {
                let c = if (cx + cy) % 2 == 0 { rgb(58, 60, 66) } else { rgb(44, 46, 52) };
                let r = Rect::new(frame.x + cx * cell, frame.y + cy * cell, cell, cell).intersect(&frame);
                ui.c.fill_rect(r, c);
            }
        }
        let shown = self.shown();
        ui.c.push_clip(mid);
        let (placed, ks) = design::render_all_scaled(&shown, self.t, frame.w, frame.h);
        let patches: Vec<(usize, design::Patch, (f32, f32, f32, f32))> =
            placed.into_iter().enumerate().filter_map(|(i, x)| x.map(|(p, c)| (i, p, (c[0], c[1], c[2], c[3])))).collect();
        for (_, p, _) in &patches {
            ui.c.blit_argb_rect(frame.x + p.x, frame.y + p.y, p.w, p.h, &p.px);
        }
        let parents = shown.parents();
        let locked = |i: usize| shown.layers.get(i).is_some_and(|l| l.locked);
        // Outside the frame is dimmed; safe area and centre lines inside.
        let dim = with_alpha(0, 150);
        ui.c.fill_rect(Rect::new(mid.x, mid.y, mid.w, frame.y - mid.y), dim);
        ui.c.fill_rect(Rect::new(mid.x, frame.bottom(), mid.w, mid.bottom() - frame.bottom()), dim);
        ui.c.fill_rect(Rect::new(mid.x, frame.y, frame.x - mid.x, frame.h), dim);
        ui.c.fill_rect(Rect::new(frame.right(), frame.y, mid.right() - frame.right(), frame.h), dim);
        ui.c.stroke_rect(frame, 1, with_alpha(0xFF_FFFF, 140));
        let (mx, my) = safe_margins(frame.w as f32, frame.h as f32);
        let safe = Rect::new(frame.x + mx as i32, frame.y + my as i32, frame.w - 2 * mx as i32 + 1, frame.h - 2 * my as i32 + 1);
        ui.c.stroke_rect(safe, 1, with_alpha(0xFF_FFFF, 40));
        // The selected layer's box and handles; hook points (Alt shows them).
        let sel_box = patches.iter().find(|(i, _, _)| *i == self.sel && self.chosen).map(|(_, _, c)| *c);
        // (Not what the selected layer holds: that moves with it, and hooking
        // onto it while dragging made the layer jump back and forth.)
        let others: Vec<(f32, f32, f32, f32)> = patches.iter().filter(|(i, _, _)| *i != self.sel && !(self.chosen && shown.is_within(*i, self.sel, &parents))).map(|(_, _, c)| *c).collect();
        let to_rect = |c: (f32, f32, f32, f32)| Rect::new(frame.x + c.0.round() as i32, frame.y + c.1.round() as i32, c.2.round() as i32, c.3.round() as i32);
        // The selected layer's parent (what it is placed by): outlined, with its name.
        if let (true, Some(p)) = (self.chosen, parents.get(self.sel).copied().flatten()) {
            if let Some((_, _, c)) = patches.iter().find(|(j, _, _)| *j == p) {
                let pr = to_rect(*c);
                ui.c.stroke_rect(pr, 1, th.orange);
                let tag = format!("in {}", shown.layers[p].label());
                let tw = ui.measure(&tag) + 10 * s;
                let tr = Rect::new(pr.x, pr.y - rh, tw, rh - 2 * s);
                ui.c.fill_round_rect(tr, 3 * s, with_alpha(0, 170));
                ui.text_center(tr, &tag, th.orange);
            }
        }
        // What the selected layer holds: faint outlines.
        if self.chosen {
            for (j, _, c) in &patches {
                if parents.get(*j).copied().flatten() == Some(self.sel) {
                    ui.c.stroke_rect(to_rect(*c), 1, with_alpha(th.accent, 120));
                }
            }
            self.draw_anchor_guides(ui, frame, &shown, &parents, &patches, &ks);
        }
        let sel_locked = self.chosen && locked(self.sel);
        let hooks = hook_points(frame.w as f32, frame.h as f32, &others);
        let hs = (6 * s) as f32;
        let at = |p: (f32, f32)| (frame.x + p.0.round() as i32, frame.y + p.1.round() as i32);
        let handle_under = |mx: i32, my: i32| -> Option<usize> {
            let b = sel_box.filter(|_| !sel_locked)?;
            handle_points(b).iter().position(|p| {
                let (hx, hy) = at(*p);
                (mx - hx).abs() as f32 <= hs && (my - hy).abs() as f32 <= hs
            })
        };
        let hovered_handle = if ui.hover(mid) { handle_under(ui.inp.mx, ui.inp.my) } else { None };
        if let Some(b) = sel_box {
            ui.c.stroke_rect(Rect::new(frame.x + b.0 as i32, frame.y + b.1 as i32, b.2 as i32, b.3 as i32), 1, th.accent);
            for (i, p) in handle_points(b).iter().enumerate().filter(|_| !sel_locked) {
                let (hx, hy) = at(*p);
                let d = (hs * 0.6) as i32;
                let hr = Rect::new(hx - d, hy - d, 2 * d + 1, 2 * d + 1);
                let held = self.drag.is_some_and(|g| g.handle == Some(i));
                ui.c.fill_rect(hr, if held || hovered_handle == Some(i) { th.accent_hover } else { rgb(255, 255, 255) });
                ui.c.stroke_rect(hr, 1, th.accent);
            }
        }
        if ui.inp.mods.alt {
            for p in &hooks {
                let (hx, hy) = at(*p);
                ui.c.fill_rect(Rect::new(hx - 3 * s, hy, 6 * s + 1, 1), rgb(120, 220, 255));
                ui.c.fill_rect(Rect::new(hx, hy - 3 * s, 1, 6 * s + 1), rgb(120, 220, 255));
            }
        }
        // Dragging on the stage: a handle of the selected layer, else the top
        // layer under the mouse.
        let sb = ui.behave(id("ds-stage"), mid);
        let under = |mx: i32, my: i32| -> Vec<usize> { patches.iter().rev().filter(|(i, _, c)| !locked(*i) && to_rect(*c).contains(mx, my)).map(|(i, _, _)| *i).collect() };
        if sb.held && ui.inp.pressed[0] {
            // A handle of the selected layer; else the selected layer itself
            // inside its box (it stays the one moved, even under a picture);
            // else the front layer under the mouse; nothing there: nothing selected.
            let inside_sel = !sel_locked && sel_box.is_some_and(|b| Rect::new(frame.x + b.0 as i32, frame.y + b.1 as i32, b.2 as i32, b.3 as i32).contains(ui.inp.mx, ui.inp.my));
            let pick = match handle_under(ui.inp.mx, ui.inp.my) {
                Some(h) => Some((self.sel, Some(h))),
                None if inside_sel => Some((self.sel, None)),
                None => under(ui.inp.mx, ui.inp.my).first().map(|i| (*i, None)),
            };
            self.press = Some((std::time::Instant::now(), ui.inp.mx, ui.inp.my, self.design.clone()));
            match pick {
                Some((i, handle)) => {
                    if i != self.sel || !self.chosen {
                        self.sel = i;
                        self.chosen = true;
                        self.draft = None;
                        self.load_text();
                    }
                    let k = shown.layers[i].state(self.t);
                    let rect0 = patches.iter().find(|(j, _, _)| *j == i).map(|(_, _, c)| *c).unwrap_or_default();
                    // An outer handle resizes; the centre handle moves (Shift: turns);
                    // the body moves. Resizing works from a point of the layer that
                    // sits on an anchor point (the centre first, then outwards), else
                    // from its centre.
                    let scaling = handle.is_some_and(|h| h < 8);
                    let pts = handle_points(rect0);
                    let range = (8 * s) as f32;
                    let anchor = handle.filter(|h| *h < 8).and_then(|h| {
                        [8, opposite(h), (h + 2) % 8, (h + 6) % 8, (h + 1) % 8, (h + 7) % 8, (h + 3) % 8, (h + 5) % 8]
                            .into_iter()
                            .filter(|j| *j != h)
                            .map(|j| pts[j])
                            .find(|p| hooks.iter().any(|q| (q.0 - p.0).abs() <= range && (q.1 - p.1).abs() <= range))
                    });
                    self.drag = Some(StageDrag { mx: ui.inp.mx, my: ui.inp.my, x0: k.x, y0: k.y, handle, scaling, rect0, sx0: k.sx, sy0: k.sy, rot0: k.rot, anchor, moved: false });
                }
                None => {
                    self.chosen = false;
                    self.drag = None;
                }
            }
        }
        // A press doesn't move anything until the mouse has gone past a small
        // allowance (a hand's jitter); past it while held, it is a move (a list
        // that opened closes, and the selected layer moves).
        let jitter = 5 * s;
        if let (true, Some(g)) = (ui.inp.down[0], self.drag.as_mut()) {
            if !g.moved && ((ui.inp.mx - g.mx).abs() > jitter || (ui.inp.my - g.my).abs() > jitter) {
                g.moved = true;
                self.pick_menu = None;
            }
        }
        // Held within the allowance for a second: every layer under the mouse, to
        // pick from. It stays open after the release, until a layer is picked or
        // somewhere else is clicked (then the next hold works the same way).
        if let Some((t0, px, py, _)) = &self.press {
            let moved = self.drag.is_some_and(|g| g.moved) || (ui.inp.mx - px).abs() > jitter || (ui.inp.my - py).abs() > jitter;
            if !ui.inp.down[0] || moved {
                self.press = None;
            } else if t0.elapsed().as_secs_f32() >= 1.0 {
                let list = under(*px, *py);
                let (px, py) = (*px, *py);
                self.press = None;
                if !list.is_empty() {
                    self.pick_menu = Some((px, py, list));
                }
            }
        }
        if !ui.inp.down[0] {
            self.drag = None;
        }
        let mut hooked: Option<(f32, f32)> = None;
        if let (true, Some(g)) = (sb.held, self.drag.filter(|g| g.moved)) {
            let (fw, fh) = (frame.w as f32, frame.h as f32);
            let (dx, dy) = ((ui.inp.mx - g.mx) as f32, (ui.inp.my - g.my) as f32);
            let range = (8 * s) as f32;
            let pts0 = handle_points(g.rect0);
            if g.handle == Some(8) && ui.inp.mods.shift {
                // The centre handle with Shift: turning about the layer's centre,
                // in steps that grow finer away from the centre (30, 15, 10, 5, 1
                // degrees, then free).
                let c = (frame.x as f32 + g.rect0.0 + g.rect0.2 / 2.0, frame.y as f32 + g.rect0.1 + g.rect0.3 / 2.0);
                let a0 = (g.my as f32 - c.1).atan2(g.mx as f32 - c.0);
                let (mx, my) = (ui.inp.mx as f32 - c.0, ui.inp.my as f32 - c.1);
                let mut rot = g.rot0 + (my.atan2(mx) - a0).to_degrees();
                let dist = (mx * mx + my * my).sqrt() / s as f32;
                let step = match dist {
                    d if d < 40.0 => 30.0,
                    d if d < 80.0 => 15.0,
                    d if d < 120.0 => 10.0,
                    d if d < 160.0 => 5.0,
                    d if d < 200.0 => 1.0,
                    _ => 0.0,
                };
                if step > 0.0 {
                    rot = (rot / step).round() * step;
                }
                self.edit_key(|k| {
                    k.x = g.x0;
                    k.y = g.y0;
                    k.rot = rot;
                });
            } else if g.scaling {
                // An outer handle: resizing from the anchored point (or the centre),
                // worked out from the layer as it was at the press, so Shift pressed
                // or let go any time puts it back and starts over. The held point
                // hooks onto anchor points. Text and pictures keep their proportions;
                // Shift lets a picture stretch, only the way it is dragged.
                let i = g.handle.unwrap_or(0);
                let c = (g.rect0.0 + g.rect0.2 / 2.0, g.rect0.1 + g.rect0.3 / 2.0);
                let a = g.anchor.unwrap_or(c);
                let p0 = pts0[i];
                let mut p = (p0.0 + dx, p0.1 + dy);
                if let Some((d, h)) = hook(&[p], &hooks, range) {
                    p = (p.0 + d.0, p.1 + d.1);
                    hooked = Some(h);
                }
                let ratio = |now: f32, was: f32| if was.abs() < 1.0 { 1.0 } else { (now / was).abs().max(0.02) };
                let (rx, ry) = (ratio(p.0 - a.0, p0.0 - a.0), ratio(p.1 - a.1, p0.1 - a.1));
                let is_picture = matches!(shown.layers.get(self.sel).map(|l| &l.content), Some(Content::Picture { .. }));
                let stretch_box = matches!(shown.layers.get(self.sel).map(|l| &l.content), Some(Content::Picture { stretch: true, .. }));
                let stretchy = is_picture && (stretch_box || ui.inp.mods.shift);
                let (fx, fy) = match (i, stretchy) {
                    (1 | 5, true) => (1.0, ry),
                    (3 | 7, true) => (rx, 1.0),
                    (_, true) => (rx, ry),
                    (1 | 5, false) => (ry, ry),
                    (3 | 7, false) => (rx, rx),
                    (_, false) => (rx.min(ry), rx.min(ry)),
                };
                // Within its limits (a twentieth to twenty times), each way; the
                // anchored point stays where it was.
                let (nsx, nsy) = ((g.sx0 * fx).clamp(0.05, 20.0), (g.sy0 * fy).clamp(0.05, 20.0));
                let (gx, gy) = (nsx / g.sx0.max(1e-6), nsy / g.sy0.max(1e-6));
                // The centre moves so the anchored point stays (a layer placed by
                // another stays on its point: only its size changes).
                let (nx, ny) = if parents.get(self.sel).copied().flatten().is_some() { (g.x0, g.y0) } else { (g.x0 + (a.0 + (c.0 - a.0) * gx - c.0) / fw, g.y0 + (a.1 + (c.1 - a.1) * gy - c.1) / fh) };
                self.edit_key(|k| {
                    k.sx = nsx;
                    k.sy = nsy;
                    k.x = nx;
                    k.y = ny;
                });
            } else {
                let (mut dx, mut dy) = (dx, dy);
                if ui.inp.mods.ctrl {
                    if dx.abs() > dy.abs() {
                        dy = 0.0;
                    } else {
                        dx = 0.0;
                    }
                }
                // The held handle (or, for the body, the nearest of its points) hooks on.
                let pts: Vec<(f32, f32)> = match g.handle {
                    Some(i) => vec![(pts0[i].0 + dx, pts0[i].1 + dy)],
                    None => pts0.iter().map(|p| (p.0 + dx, p.1 + dy)).collect(),
                };
                if let Some((d, h)) = hook(&pts, &hooks, range) {
                    // Ctrl keeps it on its line: hooking only along it.
                    if !ui.inp.mods.ctrl {
                        (dx, dy) = (dx + d.0, dy + d.1);
                    } else if dy == 0.0 {
                        dx += d.0;
                    } else {
                        dy += d.1;
                    }
                    hooked = Some(h);
                }
                let mut nx = g.x0 + dx / fw;
                let mut ny = g.y0 + dy / fh;
                if ui.inp.mods.shift && g.handle.is_none() {
                    if (nx - 0.5).abs() < 0.03 {
                        nx = 0.5;
                    }
                    if (ny - 0.5).abs() < 0.03 {
                        ny = 0.5;
                    }
                }
                self.edit_key(|k| {
                    k.x = nx;
                    k.y = ny;
                });
            }
        }
        if let Some(h) = hooked {
            let (hx, hy) = at(h);
            ui.c.stroke_rect(Rect::new(hx - 5 * s, hy - 5 * s, 10 * s + 1, 10 * s + 1), 1, rgb(120, 220, 255));
        }
        ui.c.pop_clip();
        ui.tip(mid, "Drag a layer to move it. Shift (at the press or during the drag) resizes from its centre: a side handle the width or height alone, a corner both, the middle evenly. Hold the mouse still for a second to pick from every layer under it. Click empty space to select nothing. Points hook onto the frame, its centre, the safe area and other layers; hold Alt to see them; Ctrl: straight across or up / down.");
        // The list of layers under the mouse (held still for a second).
        if let Some((px, py, list)) = self.pick_menu.clone() {
            let was = ui.blocked;
            ui.blocked = self.outer_blocked;
            let rows: Vec<(String, bool)> = list.iter().map(|i| (self.layer_label(*i), true)).collect();
            let (picked, close) = super::timeline_popups::menu_list(ui, "ds-pick", px, py, &rows);
            if let Some(k) = picked {
                self.sel = list[k];
                self.chosen = true;
                self.draft = None;
                self.load_text();
            }
            // Picked, Escape, or a click elsewhere: closed, and a new hold opens it again.
            // (Not the release of the hold that opened it: that keeps it open.)
            if close && (picked.is_some() || ui.inp.pressed[0] || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape)) {
                self.pick_menu = None;
                self.press = None;
                self.drag = None;
            }
            ui.blocked = was;
        }

        // ---- layers and settings
        self.draw_layers(ui, right, &mut res);

        // ---- keyframe strip
        self.draw_strip(ui, strip);
        if std::mem::take(&mut self.want_sound_file) {
            res = DesignerUi::PickSound;
        }

        // ---- apply / close
        let ab = Rect::new(right.x, body.bottom() - rh, right.w / 2 - 3 * s, rh);
        let cb = Rect::new(right.x + right.w / 2 + 3 * s, body.bottom() - rh, right.w / 2 - 3 * s, rh);
        if self.target.is_some() {
            // Changes are already on the timeline title: Done just closes.
            if ui.accent_button(id("ds-apply"), ab, "Done") {
                res = DesignerUi::Close;
            }
            ui.tip(ab, "The title on the timeline already has your changes");
            if ui.button(id("ds-close"), cb, "Undo changes") {
                res = DesignerUi::Revert;
            }
            ui.tip(cb, "Put the title back as it was when this window opened, and close");
        } else {
            if ui.accent_button(id("ds-apply"), ab, "Place on the timeline") {
                if let Some(k) = self.draft.take() {
                    if let Some(l) = self.design.layers.get_mut(self.sel) {
                        l.set_key(k);
                    }
                }
                res = DesignerUi::Apply;
            }
            if ui.button(id("ds-close"), cb, "Close") {
                res = DesignerUi::Close;
            }
        }
        ui.blocked = was_blocked;
        if let Some(n) = self.draw_save_prompt(ui, b) {
            res = n;
        }
        self.draw_wheel(ui);
        self.wheel_fresh = false;
        // A custom title card's right-click menu: start from it, or delete it.
        if let Some((px, py, p, d, fresh)) = self.card_menu.take() {
            let entries = ["Start from it".to_string(), "Delete...".to_string()];
            let (choice, mr) = super::library::lib_menu(ui, px, py, &entries, Some(1), "ds-card-menu");
            match choice {
                Some(0) => self.load_preset(*d),
                Some(_) => self.ask_delete(p),
                None => {
                    let (mx, my) = ui.mouse();
                    let away = (ui.inp.pressed[0] || ui.inp.pressed[1]) && !mr.contains(mx, my) && !fresh;
                    if !away && !ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
                        self.card_menu = Some((px, py, p, d, false));
                    }
                }
            }
        }
        if let Some((q, p)) = self.asking.clone() {
            ui.blocked = was_blocked;
            if let Some(i) = super::project_ops::draw_ask(ui, &q, "") {
                self.asking = None;
                if i == 0 {
                    res = DesignerUi::Delete(p);
                }
            }
        }
        if let (Some(m), DesignerUi::None) = (self.note.take(), &res) {
            res = DesignerUi::Notify(m);
        }
        // A change: one undo step for the whole drag / burst of typing (kept
        // once the mouse is up and nothing changed for a moment).
        if self.design != before {
            let from = self.change_from.take().map(|(d, _)| d).unwrap_or(before);
            self.change_from = Some((from, std::time::Instant::now()));
        } else if let Some((_, t)) = &self.change_from {
            if !ui.inp.down[0] && t.elapsed().as_millis() > 500 {
                self.commit_change();
            } else {
                ui.st.animating = true;
            }
        }
        res
    }

    /// Starts from preset `d`: its look and animation (the length stays when
    /// editing a title on the timeline).
    fn load_preset(&mut self, d: Design) {
        let len = self.design.len;
        self.design = d;
        self.design.give_ids();
        if self.target.is_some() {
            self.design.len = len;
        }
        self.sel = 0;
        self.draft = None;
        self.name.set(&self.design.name);
        self.load_text();
    }

    /// Where the anchors hold things, on the stage: for the selected layer (and,
    /// fainter, what it holds) the point of its parent it hangs from (a
    /// diamond; the parent's other anchor points as dots), the place the anchor
    /// alone puts it (dashed, when its keyframes nudge it away) and a line from
    /// the anchor point to the layer's own point, with the nudge written by it.
    fn draw_anchor_guides(&self, ui: &mut Ui, frame: Rect, shown: &Design, parents: &[Option<usize>], patches: &[(usize, design::Patch, (f32, f32, f32, f32))], ks: &[f32]) {
        let th = ui.th;
        let s = ui.s();
        let rect_of = |j: usize| patches.iter().find(|(i, _, _)| *i == j).map(|(_, _, c)| [c.0, c.1, c.2, c.3]);
        let at = |p: (f32, f32)| (frame.x + p.0.round() as i32, frame.y + p.1.round() as i32);
        for &(j, _, _) in patches {
            let strong = j == self.sel;
            let Some(p) = parents.get(j).copied().flatten() else { continue };
            if !strong && p != self.sel {
                continue;
            }
            let (Some(a), Some(pc), Some(c)) = (shown.layers[j].anchor, rect_of(p), rect_of(j)) else { continue };
            let gap = a.gap * frame.h as f32 * ks.get(j).copied().unwrap_or(1.0);
            let (_, rest, own) = design::anchor_guide(pc, c, &a, gap);
            // The anchor point as it holds the layer: the gap in from the
            // parent's edge (outside: out from it), where the layer's point sits.
            let spot = own;
            let (dx, dy) = (c[0] - rest[0], c[1] - rest[1]);
            let now = (own.0 + dx, own.1 + dy);
            let col = if strong { th.orange } else { with_alpha(th.orange, 130) };
            if strong {
                // Where the gap puts the anchor points: a dotted box the gap in
                // from the parent's edges (outside: out from them), its points on it.
                if gap >= 1.0 {
                    let g = if a.outside { -gap } else { gap };
                    let r = Rect::new(frame.x + (pc[0] + g).round() as i32, frame.y + (pc[1] + g).round() as i32, (pc[2] - 2.0 * g).round() as i32, (pc[3] - 2.0 * g).round() as i32);
                    dashed_rect(ui, r, 2 * s, with_alpha(th.orange, 110));
                }
                // The parent's anchor points (outside: only its edges), each
                // where a layer anchored to it would have its own point.
                for k in (0..9u8).filter(|k| !a.outside || *k != 4) {
                    let ak = design::Anchor { point: k, ..a };
                    let (x, y) = at(design::anchor_guide(pc, c, &ak, gap).2);
                    ui.c.fill_rect(Rect::new(x - s, y - s, 2 * s + 1, 2 * s + 1), with_alpha(th.orange, 170));
                }
            }
            let moved = dx.abs() >= 1.0 || dy.abs() >= 1.0;
            if strong && moved {
                let r = Rect::new(frame.x + rest[0].round() as i32, frame.y + rest[1].round() as i32, rest[2].round() as i32, rest[3].round() as i32);
                dashed_rect(ui, r, 5 * s, with_alpha(th.orange, 170));
            }
            let (sx, sy) = at(spot);
            let (nx, ny) = at(now);
            ui.c.line(sx, sy, nx, ny, 1, col);
            let d = if strong { 5 * s } else { 3 * s };
            for k in -d..=d {
                let w = d - k.abs();
                ui.c.fill_rect(Rect::new(sx - w, sy + k, 2 * w + 1, 1), col);
            }
            ui.c.fill_rect(Rect::new(nx - 2 * s, ny - 2 * s, 4 * s + 1, 4 * s + 1), col);
            if strong && moved {
                let tag = format!("nudged {:+.0}% across, {:+.0}% down", dx / frame.w as f32 * 100.0, dy / frame.h as f32 * 100.0);
                let tw = ui.measure(&tag) + 10 * s;
                let rh = ui.m.row_h;
                let tr = Rect::new((sx + nx) / 2 - tw / 2, (sy + ny) / 2 + 4 * s, tw, rh - 2 * s);
                ui.c.fill_round_rect(tr, 3 * s, with_alpha(0, 170));
                ui.text_center(tr, &tag, th.orange);
            }
        }
    }

    /// The gaps between the areas, dragged to size them (`now`: their sizes,
    /// unscaled).
    fn drag_panes(&mut self, ui: &mut Ui, gaps: [Rect; 3], now: [i32; 3]) {
        let s = ui.s();
        for (k, r) in gaps.iter().enumerate() {
            let b = ui.behave(id_n("ds-pane", k), *r);
            let mine = self.pane_drag.is_some_and(|d| d.0 == k);
            if b.hovered || mine {
                ui.st.cursor = if k == 2 { crate::platform::Cursor::ResizeV } else { crate::platform::Cursor::ResizeH };
                let line = if k == 2 { Rect::new(r.x, r.cy(), r.w, s.max(1)) } else { Rect::new(r.cx(), r.y, s.max(1), r.h) };
                ui.c.fill_rect(line, with_alpha(ui.th.accent, if mine { 220 } else { 120 }));
            }
            if b.held && ui.inp.pressed[0] && self.pane_drag.is_none() {
                self.pane_drag = Some((k, if k == 2 { ui.inp.my } else { ui.inp.mx }, now[k]));
            }
        }
        if let Some((k, m0, v0)) = self.pane_drag {
            let d = (if k == 2 { ui.inp.my } else { ui.inp.mx } - m0) / s.max(1);
            // The presets grow rightwards; the settings and the timeline towards the stage.
            self.panes[k] = (v0 + if k == 0 { d } else { -d }).max(1);
            if !ui.inp.down[0] {
                self.pane_drag = None;
                save_panes(self.panes);
            }
        }
    }

    /// Asks before deleting the custom title in file `p`.
    fn ask_delete(&mut self, p: std::path::PathBuf) {
        let what = format!("the custom title {}", design::file_name(&p.to_string_lossy()));
        let then = Box::new(super::menu::Action::DeleteTitlePreset(p.clone(), true));
        self.asking = Some((super::project_ops::Ask::Delete { what, then }, p));
    }

    /// A preset's card: its picture (made once) and name. (Opened, delete
    /// clicked); `del`: the delete button's id, for your own.
    fn preset_card(&mut self, ui: &mut Ui, wid: u64, r: Rect, d: &Design, del: Option<u64>) -> (bool, bool) {
        let th = ui.th;
        let s = ui.s();
        let b = ui.behave(wid, r);
        let img = Rect::new(r.x, r.y, r.w, r.w * 9 / 16);
        let key = (format!("{}|{}", d.name, d.to_text().len()), img.w);
        if !self.thumbs.contains_key(&key) {
            self.thumbs.insert(key.clone(), thumb_pixels(d, img.w.max(1), img.h.max(1)));
        }
        if let Some(px) = self.thumbs.get(&key) {
            ui.c.blit_scaled(img, px, img.w.max(1) as usize, img.h.max(1) as usize);
        }
        let nr = Rect::new(r.x + 2 * s, img.bottom() + s, r.w - 4 * s, r.bottom() - img.bottom() - s);
        ui.c.push_clip(nr);
        ui.text_left(nr, &d.name, if b.hovered { th.text } else { th.text_dim });
        ui.c.pop_clip();
        ui.outline(img, 3 * s, b.hovered);
        ui.tip(r, &format!("{}: click to start from it", d.name));
        let mut gone = false;
        if let (Some(xid), true) = (del, b.hovered || ui.hover(r)) {
            let xr = Rect::new(img.right() - 20 * s, img.y + 3 * s, 17 * s, 17 * s);
            ui.tip(xr, "Delete this title of yours (asks first; right-click works too)");
            if ui.button(xid, xr, "x") {
                gone = true;
            }
        }
        (b.clicked && !gone, gone)
    }

    /// The name box for saving as a custom title: Save (a new name: a copy of its
    /// own) or Replace (the name of one already saved), Cancel.
    fn draw_save_prompt(&mut self, ui: &mut Ui, over: Rect) -> Option<DesignerUi> {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let f = self.save_prompt.as_mut()?;
        let w = (420 * s).min(over.w - 20 * s);
        let h = rh * 7 + 52 * s;
        let b = Rect::new(over.cx() - w / 2, over.cy() - h / 2, w, h);
        ui.popup_box(b);
        let inner = b.shrink_xy(14 * s, 12 * s);
        ui.text_left(Rect::new(inner.x, inner.y, inner.w, rh), "Save as a custom title", th.text);
        let fr = Rect::new(inner.x, inner.y + rh + 6 * s, inner.w, rh);
        // (While the category list is open, it takes the clicks.)
        let was = ui.blocked;
        ui.blocked |= self.save_cat_list;
        let ev = f.ui(ui, fr, "Its name");
        let name = f.text.trim().to_string();
        let exists = !name.is_empty() && design::saved_presets().iter().any(|(_, d)| d.name.trim().eq_ignore_ascii_case(&name));
        let note = if name.is_empty() {
            "Type a name".to_string()
        } else if exists {
            format!("\"{name}\" is saved already: Replace overwrites it")
        } else {
            "A new name: saved as a custom title of its own".to_string()
        };
        ui.text_left(Rect::new(inner.x, fr.bottom() + 4 * s, inner.w, rh), &note, if exists { th.caution_text } else { th.text_faint });
        // The category: type one (an existing name is used, a new one is made)
        // or pick one from the list (v).
        let cy = fr.bottom() + rh + 14 * s;
        ui.text_left(Rect::new(inner.x, cy, inner.w, rh), "Category", th.text_dim);
        let cats = super::titles_tab::custom_categories();
        let lw = 80 * s;
        let cf = Rect::new(inner.x + lw, cy, inner.w - lw - rh - 4 * s, rh);
        let cev = self.save_cat.ui(ui, cf, super::titles_tab::NO_CATEGORY);
        let vr = Rect::new(cf.right() + 4 * s, cy, rh, rh);
        if !cats.is_empty() && ui.button(id("ds-save-cat-v"), vr, "v") {
            self.save_cat_list = true;
        }
        ui.tip(vr, "Pick a category you already use");
        let typed = self.save_cat.text.trim().to_string();
        let cat = if typed.is_empty() { super::titles_tab::NO_CATEGORY.to_string() } else { typed };
        let known = cats.iter().find(|c| c.eq_ignore_ascii_case(&cat)).cloned();
        let cnote = match &known {
            Some(c) => format!("Goes into \"{c}\""),
            None => format!("A new category: \"{cat}\""),
        };
        ui.text_left(Rect::new(inner.x + lw, cy + rh + 4 * s, inner.w - lw, rh), &cnote, th.text_faint);
        let bw = 110 * s;
        let ok = Rect::new(inner.right() - bw, inner.bottom() - rh, bw, rh);
        let cancel = Rect::new(ok.x - bw - 8 * s, ok.y, bw, rh);
        let go = ui.accent_button(id("ds-save-go"), ok, if exists { "Replace" } else { "Save" }) || ev.enter || cev.enter;
        let esc = ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape);
        let drop = ui.button(id("ds-save-x"), cancel, "Cancel") | ui.box_close(id("ds-save-close"), b) || (esc && !self.save_cat_list);
        ui.blocked = was;
        // The list of categories in use, over the rest.
        if self.save_cat_list {
            let lr = Rect::new(cf.x, cf.bottom() + 2 * s, cf.w + rh + 4 * s, (cats.len() as i32 * rh + 8 * s).min(6 * rh));
            ui.popup_box(lr);
            for (i, c) in cats.iter().enumerate() {
                let ir = Rect::new(lr.x + 4 * s, lr.y + 4 * s + i as i32 * rh, lr.w - 8 * s, rh);
                if ir.bottom() > lr.bottom() {
                    break;
                }
                let ib = ui.behave(id_n("ds-save-cat", i), ir);
                if ib.hovered {
                    ui.c.fill_round_rect(ir, 4 * s, th.menu_hover);
                }
                ui.text_left(ir.shrink_xy(6 * s, 0), c, th.text);
                if ib.clicked {
                    self.save_cat.set(c);
                    self.save_cat_list = false;
                }
            }
            if esc || (ui.inp.pressed[0] && !lr.contains(ui.inp.mx, ui.inp.my)) {
                self.save_cat_list = false;
            }
            return None;
        }
        if go && !name.is_empty() {
            self.save_prompt = None;
            self.design.name = name.clone();
            // An existing category keeps its spelling; "My titles" is no category.
            let cat = known.unwrap_or(cat);
            self.design.category = if cat == super::titles_tab::NO_CATEGORY { String::new() } else { cat.clone() };
            self.name.set(&name);
            return Some(DesignerUi::Notify(match design::save_preset(&self.design, &name) {
                Ok(_) => format!("Saved \"{name}\" as a custom title (Titles > Custom > {cat})"),
                Err(e) => format!("Could not save the custom title: {e}"),
            }));
        }
        if drop {
            self.save_prompt = None;
        }
        None
    }

    /// Frames are wanted without input: a hold being timed, or a change about to
    /// become an undo step.
    pub fn wants_frames(&self) -> bool {
        self.press.is_some() || self.change_from.is_some()
    }

    /// The change under way becomes an undo step.
    fn commit_change(&mut self) {
        if let Some((d, _)) = self.change_from.take() {
            if d != self.design {
                self.undo.push(d);
                if self.undo.len() > 200 {
                    self.undo.remove(0);
                }
                self.redo.clear();
            }
        }
    }

    /// The design as it was before the last change.
    pub fn undo_step(&mut self) {
        self.commit_change();
        if let Some(d) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.design, d));
            self.after_history();
        }
    }

    /// The change undone last, again.
    pub fn redo_step(&mut self) {
        self.commit_change();
        if let Some(d) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.design, d));
            self.after_history();
        }
    }

    fn after_history(&mut self) {
        self.sel = self.sel.min(self.design.layers.len().saturating_sub(1));
        self.draft = None;
        self.drag = None;
        self.load_text();
    }

    /// A new text layer, in front, selected.
    fn add_text(&mut self) {
        let mut l = Layer::text("", "New text", 0.08, 0xFFFF_FFFF);
        if let Content::Text { shadow, .. } = &mut l.content {
            shadow.on = true;
        }
        // Clear of the layers already there (not stacked exactly over one, where
        // clicking the one behind would reach the new one).
        let taken: Vec<(f32, f32)> = self.design.layers.iter().map(|o| o.state(self.t)).map(|k| (k.x, k.y)).collect();
        // The middle, else the first free line below / above it in turn.
        let y = [0.5f32, 0.62, 0.38, 0.74, 0.26, 0.86, 0.14].into_iter().find(|y| !taken.iter().any(|(tx, ty)| (tx - 0.5).abs() < 0.05 && (ty - y).abs() < 0.06)).unwrap_or(0.5);
        for k in &mut l.keys {
            k.x = 0.5;
            k.y = y;
        }
        self.design.layers.push(l);
        self.design.give_ids();
        self.sel = self.design.layers.len() - 1;
        self.chosen = true;
        self.draft = None;
        self.load_text();
    }

    /// Adds a tick box at the top of the list, clear of the others, selected.
    fn add_check(&mut self) {
        let mut l = Layer::check("", 0.05);
        let taken: Vec<(f32, f32)> = self.design.layers.iter().map(|o| o.state(self.t)).map(|k| (k.x, k.y)).collect();
        let y = [0.5f32, 0.62, 0.38, 0.74, 0.26, 0.86, 0.14].into_iter().find(|y| !taken.iter().any(|(tx, ty)| (tx - 0.3).abs() < 0.05 && (ty - y).abs() < 0.06)).unwrap_or(0.5);
        for k in &mut l.keys {
            k.x = 0.3;
            k.y = y;
        }
        self.design.layers.push(l);
        self.design.give_ids();
        self.sel = self.design.layers.len() - 1;
        self.chosen = true;
        self.draft = None;
        self.load_text();
    }

    /// Adds a box (a panel) at the top of the list, in the lower part of the
    /// frame (then a layer under it can be placed in it).
    fn add_box(&mut self) {
        let mut l = Layer::shape("", 0.6, 0.16, 0xD00A_120E);
        for k in &mut l.keys {
            k.x = 0.5;
            k.y = 0.78;
        }
        self.design.layers.push(l);
        self.design.give_ids();
        self.sel = self.design.layers.len() - 1;
        self.chosen = true;
        self.draft = None;
        self.load_text();
    }

    /// A layer's line in the lists: what it is and its words or file.
    fn layer_label(&self, i: usize) -> String {
        self.design.layers.get(i).map(|l| l.label()).unwrap_or_default()
    }

    /// The colour wheel popup for the selected layer's letters / outline / box.
    fn draw_wheel(&mut self, ui: &mut Ui) {
        let Some((ci, ax, ay)) = self.wheel else { return };
        let th = ui.th;
        let s = ui.s();
        let n = 170 * s;
        let pad = 10 * s;
        let full = ui.c.bounds();
        let w = n + 2 * pad;
        let h = n + 2 * pad + ui.m.row_h + 4 * s;
        let b = Rect::new((ax + 20 * s - w).clamp(full.x, full.right() - w), (ay + 4 * s).min(full.bottom() - h).max(full.y), w, h);
        ui.popup_box(b);
        let mut hsv = self.wheel_hsv;
        let picked = crate::ui::color_wheel::color_wheel(ui, id("ds-wheel-w"), Rect::new(b.x + pad, b.y + pad, n, n), &mut hsv, &mut self.wheel_grab);
        self.wheel_hsv = hsv;
        let now = crate::ui::color_wheel::from_hsv(hsv.0, hsv.1, hsv.2);
        let info = Rect::new(b.x + pad, b.y + pad + n + 4 * s, n, ui.m.row_h);
        ui.c.fill_round_rect(Rect::new(info.x, info.y + 3 * s, 30 * s, info.h - 6 * s), 3 * s, now);
        ui.text_left(Rect::new(info.x + 36 * s, info.y, n - 36 * s, info.h), &format!("#{:06X}", now & 0xFF_FFFF), th.text_dim);
        if let Some(c) = picked {
            match self.design.layers.get_mut(self.sel).map(|l| &mut l.content) {
                Some(Content::Text { color, outline, boxed, .. }) => match ci {
                    0 => *color = c | 0xFF00_0000,
                    1 => *outline = c | 0xFF00_0000,
                    _ => *boxed = (c & 0xFF_FFFF) | if *boxed == 0 { 0xC800_0000 } else { *boxed & 0xFF00_0000 },
                },
                Some(Content::Shape { fill, outline, .. }) => match ci {
                    10 => *fill = (c & 0xFF_FFFF) | if *fill == 0 { 0xFF00_0000 } else { *fill & 0xFF00_0000 },
                    _ => *outline = c | 0xFF00_0000,
                },
                _ => {}
            }
        }
        self.wheel_rect = b;
        // A click elsewhere closes it (not while dragging inside, nor the click that opened it).
        if ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my) && self.wheel_grab == 0 && !self.wheel_fresh {
            self.wheel = None;
        }
    }

    /// The layers (front first, children under their parents' names indented)
    /// and the selected layer's settings in sections that fold away.
    fn draw_layers(&mut self, ui: &mut Ui, r: Rect, res: &mut DesignerUi) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        // ---- the list
        let head = Rect::new(r.x, r.y, r.w, rh);
        ui.text_left(head, "Layers", th.text);
        // Adding: text, a box, a picture (on the header's right).
        {
            let mut x = head.right();
            for (k, label, tip) in [
                (2usize, "+ Picture", "A PNG or JPEG picture (logo, sticker, photo...); PNG transparency is kept"),
                (3, "+ Tick", "A tick box: empty, a cross or a tick, changing as the title plays (a checklist of goals)"),
                (1, "+ Box", "A box: a panel to put text and pictures in (they can be placed inside it and follow it)"),
                (0, "+ Text", "Words (a new text layer)"),
            ] {
                let w = chip_w(ui, label);
                x -= w;
                let cr = Rect::new(x, head.y, w, rh);
                x -= 4 * s;
                ui.tip(cr, tip);
                if chip(ui, id_n("ds-add", k), cr, label, false) {
                    match k {
                        0 => self.add_text(),
                        1 => self.add_box(),
                        3 => self.add_check(),
                        _ => *res = DesignerUi::PickPicture,
                    }
                }
            }
        }
        let n = self.design.layers.len();
        let par = self.design.parents();
        let rows_order = self.design.list_order();
        let shown_rows = (n as i32).clamp(3, 7);
        let list = Rect::new(r.x, head.bottom() + 4 * s, r.w, shown_rows * rh + 4 * s);
        ui.c.fill_round_rect(list, 4 * s, th.panel_alt);
        let view = ui.vscroll(id("ds-layers-bar"), list.shrink(2 * s), &mut self.layer_scroll, n as i32 * rh, rh);
        ui.c.push_clip(view);
        let mut pick = None;
        let mut focus_label = false;
        if !ui.inp.down[0] {
            self.layer_drag = None;
        }
        let grip_w = 14 * s;
        let ib = rh - 4 * s;
        let mut toggle: Option<(usize, bool)> = None;
        for (row_i, &i) in rows_order.iter().enumerate() {
            let rr = Rect::new(view.x, view.y + row_i as i32 * rh - self.layer_scroll, view.w, rh);
            if rr.bottom() < view.y || rr.y > view.bottom() {
                continue;
            }
            let l = &self.design.layers[i];
            let selected = i == self.sel && self.chosen;
            let rb = ui.behave(id_n("ds-layer", i), Rect::new(rr.x + grip_w, rr.y, rr.w - grip_w - 2 * ib - 6 * s, rh));
            if selected {
                ui.c.fill_round_rect(rr, 3 * s, with_alpha(th.accent, 70));
            } else if rb.hovered {
                ui.c.fill_round_rect(rr, 3 * s, th.tab_hover);
            }
            // Grip: drag up or down to another level.
            let gr = Rect::new(rr.x, rr.y, grip_w, rh);
            let gb = ui.behave(id_n("ds-grip", i), gr);
            ui.tip(gr, "Drag up or down to put this layer in front of or behind the others at its level (what it holds goes with it)");
            if gb.hovered || self.layer_drag == Some(i) {
                ui.st.cursor = crate::platform::Cursor::ResizeV;
            }
            if gb.held && ui.inp.pressed[0] {
                self.layer_drag = Some(i);
            }
            let ink = if self.layer_drag == Some(i) || gb.hovered { th.accent_hover } else { th.text_faint };
            for k in 0..3 {
                ui.c.hline(gr.x + 3 * s, gr.right() - 3 * s, gr.cy() - 3 * s + k * 3 * s, 1, ink);
            }
            // Placed by another layer: indented under it, with a hook.
            let depth = self.design.depth(i, &par).min(6) as i32;
            let mut x = gr.right() + depth * 12 * s;
            if depth > 0 {
                let c = with_alpha(th.text_faint, 160);
                ui.c.vline(x - 7 * s, rr.y + 3 * s, rr.cy(), 1, c);
                ui.c.hline(x - 7 * s, x - 2 * s, rr.cy(), 1, c);
            }
            let kind_r = Rect::new(x, rr.y + 3 * s, rh - 6 * s, rh - 6 * s);
            kind_glyph(ui, kind_r, &l.content, if l.hidden { th.text_faint } else { th.accent_hover });
            x = kind_r.right() + 5 * s;
            // Eye and lock at the right.
            let lock_r = Rect::new(rr.right() - ib - 2 * s, rr.y + 2 * s, ib, ib);
            let eye_r = Rect::new(lock_r.x - ib - 2 * s, lock_r.y, ib, ib);
            let label = l.label();
            let (hidden, locked) = (l.hidden, l.locked);
            let tr = Rect::new(x, rr.y, eye_r.x - x - 4 * s, rh);
            ui.c.push_clip(tr.intersect(&view));
            ui.text_left(tr, &label, if hidden { th.text_faint } else if selected { th.text } else { th.text_dim });
            ui.c.pop_clip();
            ui.tip(eye_r, if hidden { "Hidden: show this layer (and what is placed by it)" } else { "Hide this layer (and what is placed by it)" });
            if ui.icon_button(id_n("ds-eye", i), eye_r, crate::ui::Icon::Eye, !hidden) {
                toggle = Some((i, false));
            }
            if hidden {
                ui.c.line(eye_r.x + 3 * s, eye_r.bottom() - 3 * s, eye_r.right() - 3 * s, eye_r.y + 3 * s, s.max(1), th.text_dim);
            }
            ui.tip(lock_r, if locked { "Locked: it can't be picked or moved on the stage (click to unlock)" } else { "Lock it: it can't be picked or moved on the stage (handy for a background)" });
            if ui.icon_button(id_n("ds-lock", i), lock_r, crate::ui::Icon::Lock, locked) {
                toggle = Some((i, true));
            }
            if rb.clicked {
                pick = Some(i);
                // Double-click: its label, to type a name.
                let now = std::time::Instant::now();
                if self.last_row_click.is_some_and(|(j, t)| j == i && now.duration_since(t).as_millis() < 450) {
                    focus_label = true;
                }
                self.last_row_click = Some((i, now));
            }
        }
        ui.c.pop_clip();
        if let Some((i, lock)) = toggle {
            if let Some(l) = self.design.layers.get_mut(i) {
                if lock {
                    l.locked = !l.locked;
                } else {
                    l.hidden = !l.hidden;
                }
            }
        }
        // The dragged row follows the mouse: over another layer at its level
        // (held by the same one), it goes in front of or behind it.
        if let Some(i) = self.layer_drag.filter(|&i| i < n) {
            let row = ((ui.inp.my - view.y + self.layer_scroll).max(0) / rh.max(1)) as usize;
            let j = rows_order[row.min(n - 1)];
            let (ri, rj) = (rows_order.iter().position(|&k| k == i).unwrap_or(0), row.min(n - 1));
            if j != i && par[j] == par[i] {
                let (moved, over) = (self.design.layers[i].id, self.design.layers[j].id);
                let sel_id = self.design.layers.get(self.sel).map(|l| l.id);
                let l = self.design.layers.remove(i);
                let at = self.design.index_of(over).unwrap_or(0);
                // Up the list: in front of it (after it); down: behind it.
                self.design.layers.insert(if rj < ri { at + 1 } else { at }, l);
                self.design.tidy();
                self.layer_drag = self.design.index_of(moved);
                if let Some(k) = sel_id.and_then(|id| self.design.index_of(id)) {
                    self.sel = k;
                }
                self.draft = None;
            }
        }
        if let Some(i) = pick {
            if i != self.sel || !self.chosen {
                self.sel = i;
                self.chosen = true;
                self.draft = None;
                self.load_text();
            }
        }
        if focus_label {
            self.label.focused = true;
            self.text.focused = false;
            self.label.select_all();
        }
        // Duplicate / Delete under the list.
        let mut y = list.bottom() + 4 * s;
        {
            let dw = ui.measure("Duplicate") + 20 * s;
            let xw = ui.measure("Delete") + 20 * s;
            let xr = Rect::new(r.right() - xw, y, xw, rh);
            let dr = Rect::new(xr.x - dw - 4 * s, y, dw, rh);
            ui.tip(dr, "A copy of the selected layer, in front of it");
            if ui.button(id("ds-dup"), dr, "Duplicate") && self.chosen && self.sel < n {
                let mut l = self.design.layers[self.sel].clone();
                l.id = 0;
                for k in &mut l.keys {
                    k.x += 0.03;
                    k.y += 0.03;
                }
                self.design.layers.insert(self.sel + 1, l);
                self.design.give_ids();
                self.sel += 1;
                self.draft = None;
                self.load_text();
            }
            ui.tip(xr, "Delete the selected layer (what was placed by it stays where it is)");
            if ui.button(id("ds-del"), xr, "Delete") && n > 1 && self.chosen {
                self.delete_layer(self.sel);
            }
            let cr = Rect::new(r.x, y, dr.x - r.x - 4 * s, rh);
            ui.c.push_clip(cr);
            ui.text_left(cr, &format!("{n} layer{}, the top one in front", if n == 1 { "" } else { "s" }), th.text_faint);
            ui.tip(cr, "The top of the list is in front. A layer placed in another sits under it, indented, and in front of it; a layer can only go in one above it in the list.");
            ui.c.pop_clip();
        }
        y += rh + 8 * s;

        // ---- the settings (scrolled), down to the buttons at the bottom
        let area = Rect::new(r.x, y, r.w, r.bottom() - rh - 8 * s - y);
        let inner = ui.vscroll(id("ds-props-bar"), area, &mut self.prop_scroll, self.prop_total, rh * 2);
        let r = Rect::new(r.x, r.y, inner.w, r.h);
        ui.c.push_clip(area);
        let mut y = area.y - self.prop_scroll;
        // Nothing selected: adding things, and how selecting works.
        if !self.chosen {
            ui.text_left(Rect::new(r.x, y, r.w, rh), "Add to the title", th.text_dim);
            y += rh + 2 * s;
            let big = Rect::new(r.x, y, r.w, rh + 6 * s);
            if ui.accent_button(id("ds-q-text"), big, "+ Text: a line of words") {
                self.add_text();
            }
            y += big.h + 4 * s;
            let third = (r.w - 8 * s) / 3;
            if ui.button(id("ds-q-box"), Rect::new(r.x, y, third, rh + 4 * s), "+ Box") {
                self.add_box();
            }
            if ui.button(id("ds-q-pic"), Rect::new(r.x + third + 4 * s, y, third, rh + 4 * s), "+ Picture...") {
                *res = DesignerUi::PickPicture;
            }
            let sr = Rect::new(r.x + 2 * (third + 4 * s), y, third, rh + 4 * s);
            if ui.button(id("ds-q-snd"), sr, "+ Sound...") {
                self.sound_dd = Some((sr.x, sr.bottom()));
            }
            y += rh + 12 * s;
            y += ui.text_wrap(
                Rect::new(r.x, y, r.w, 8 * rh),
                "Click a layer on the stage or in the list to change it. Hold the mouse still on the stage for a second to pick from every layer under it (e.g. text under a picture). A box holds other layers: set a layer's Placed to Inside the box and it follows the box wherever it goes.",
                th.text_faint,
            );
            self.prop_total = y + self.prop_scroll - area.y;
            ui.c.pop_clip();
            return;
        }
        let n = self.design.layers.len();
        let sel = self.sel.min(n.saturating_sub(1));
        let lw = 64 * s;

        // ---- Layer: its label and where it is placed
        let (ny, open) = self.section(ui, r, y, 0, "Layer");
        y = ny;
        if open {
            // Its label (empty: named after its words or picture).
            let own = self.design.layers[sel].own_name().to_string();
            if self.label_for != Some(sel) || (!self.label.focused && self.label.text != own) {
                self.label.set(&own);
                self.label_for = Some(sel);
            }
            ui.text_left(Rect::new(r.x, y, lw, rh), "Label", th.text_dim);
            let fr = Rect::new(r.x + lw, y, r.w - lw, rh);
            let auto = {
                let mut l = self.design.layers[sel].clone();
                l.name.clear();
                l.label()
            };
            ui.tip(fr, "Its name in the lists (empty: named after its words or picture). Double-click a layer in the list to type here.");
            self.label.ui(ui, fr, &auto);
            if self.label.text != own {
                self.design.layers[sel].name = self.label.text.clone();
            }
            y += rh + 6 * s;
            // Placement: on the frame, or inside / outside another layer.
            ui.text_left(Rect::new(r.x, y, lw, rh), "Placed", th.text_dim);
            let par = self.design.parents();
            let anchor = self.design.layers[sel].anchor.filter(|_| par[sel].is_some());
            let mode = anchor.map_or(0, |a| if a.outside { 2 } else { 1 });
            let mut x = r.x + lw;
            let mut set_mode = None;
            for (k, label, tip) in [(0usize, "On the frame", "Placed on the frame by its keyframes"), (1, "Inside", "Placed inside another layer (a box, a picture...): it follows it"), (2, "Outside", "Placed against another layer's side (above, below, beside): it follows it")] {
                let w = chip_w(ui, label);
                if x + w > r.right() && x > r.x + lw {
                    x = r.x + lw;
                    y += rh + 2 * s;
                }
                let cr = Rect::new(x, y, w, rh);
                ui.tip(cr, tip);
                if chip(ui, id_n("ds-place", k), cr, label, mode == k) && mode != k {
                    set_mode = Some(k);
                }
                x += w + 4 * s;
            }
            y += rh + 4 * s;
            if n < 2 && mode == 0 {
                ui.text_left(Rect::new(r.x + lw, y, r.w - lw, rh), "(Add a box or another layer to place it by)", th.text_faint);
                y += rh;
            }
            if let Some(m) = set_mode {
                self.set_placement(sel, m);
            }
            let par = self.design.parents();
            if let (Some(a), Some(p)) = (self.design.layers[sel].anchor, par[sel]) {
                // Its parent: a layer above it in the list, not one it holds.
                let opts = self.can_hold(sel);
                let names: Vec<String> = opts.iter().map(|&j| self.design.layers[j].label()).collect();
                let refs: Vec<&str> = names.iter().map(|x| x.as_str()).collect();
                let cur = opts.iter().position(|&j| j == p).unwrap_or(0);
                ui.text_left(Rect::new(r.x, y, lw, rh), if a.outside { "Against" } else { "In" }, th.text_dim);
                let sw = crate::ui::form::select_w(ui, refs.get(cur).copied().unwrap_or(""), r.w - lw);
                if let Some(k) = crate::ui::form::select(ui, id("ds-parent"), Rect::new(r.x + lw, y, sw, rh), &refs, cur) {
                    let to = self.design.layers[opts[k]].id;
                    if let Some(an) = self.design.layers[sel].anchor.as_mut() {
                        an.to = to;
                    }
                    self.retidy();
                }
                y += rh + 6 * s;
                // The nine points (outside: the middle one isn't a side).
                let cell = (rh + 2 * s).max(20 * s);
                let grid = Rect::new(r.x + lw, y, cell * 3 + 4 * s, cell * 3 + 4 * s);
                ui.text_left(Rect::new(r.x, y, lw, rh), "Where", th.text_dim);
                ui.c.fill_round_rect(grid, 4 * s, th.panel_alt);
                // Outside: the parent drawn as the box in the middle.
                if a.outside {
                    ui.c.stroke_rect(Rect::new(grid.x + 2 * s + cell, grid.y + 2 * s + cell, cell, cell).shrink(2 * s), 1, th.text_faint);
                } else {
                    ui.c.stroke_rect(grid.shrink(2 * s), 1, th.text_faint);
                }
                for pt in 0..9u8 {
                    if a.outside && pt == 4 {
                        continue;
                    }
                    let (cx, cy) = ((pt % 3) as i32, (pt / 3) as i32);
                    let cr = Rect::new(grid.x + 2 * s + cx * cell, grid.y + 2 * s + cy * cell, cell, cell).shrink(4 * s);
                    let b = ui.behave(id_n("ds-point", pt as usize), cr);
                    ui.tip(cr, &format!("{} ({})", design::POINT_NAMES[pt as usize], if a.outside { "outside, against that side" } else { "inside" }));
                    let on = a.point == pt;
                    ui.c.fill_round_rect(cr, cr.h / 2, if on { th.accent } else if b.hovered { th.accent_dim } else { th.text_faint });
                    if b.clicked {
                        if let Some(an) = self.design.layers[sel].anchor.as_mut() {
                            an.point = pt;
                        }
                    }
                }
                // The gap and Snap, beside the grid.
                let gx = grid.right() + 10 * s;
                let gr = Rect::new(gx, y, r.right() - gx, rh);
                let d = stepper(ui, gr, y, 20, "Gap", &format!("{:.1}%", a.gap * 100.0));
                if d != 0.0 {
                    if let Some(an) = self.design.layers[sel].anchor.as_mut() {
                        an.gap = ((an.gap + d * if ui.inp.mods.shift { 0.01 } else { 0.002 }) * 1000.0).round().clamp(-500.0, 500.0) / 1000.0;
                    }
                }
                let nr = Rect::new(gx, y + rh + 6 * s, r.right() - gx, rh);
                ui.tip(nr, "Right on the point again (its keyframes' nudges cleared; its movement kept)");
                if ui.button(id("ds-snap"), nr, "Snap to it") {
                    self.relative_keys(sel);
                }
                y = grid.bottom() + 8 * s;
            }
        }

        // ---- Position and motion (keyframed)
        let par = self.design.parents();
        let k = self.shown().layers.get(sel).map(|l| l.state(self.t)).unwrap_or_default();
        let anchored = par.get(sel).copied().flatten().is_some();
        let (ny, open) = self.section(ui, r, y, 1, "Position (at the playhead)");
        y = ny;
        if open {
            let (xl, yl) = if anchored { ("Nudge across", "Nudge down") } else { ("Across", "Up / down") };
            for (key, label, val) in [(0, xl, format!("{:.0}%", k.x * 100.0)), (1, yl, format!("{:.0}%", k.y * 100.0)), (2, "Scale", format!("{:.0}%", k.scale * 100.0)), (3, "Opacity", format!("{:.0}%", k.opacity * 100.0)), (4, "Turn", format!("{:.0} deg", k.rot))] {
                let d = stepper(ui, r, y, key, label, &val);
                if d != 0.0 {
                    let step = if ui.inp.mods.shift { 0.1 } else { 0.01 };
                    self.edit_key(|k| match key {
                        0 => k.x += d * step,
                        1 => k.y += d * step,
                        2 => k.scale = (k.scale + d * step * 5.0).max(0.0),
                        3 => k.opacity = (k.opacity + d * step * 5.0).clamp(0.0, 1.0),
                        // 1 degree a click, 10 with Shift.
                        _ => k.rot += d * step * 100.0,
                    });
                }
                y += rh + 2 * s;
            }
            // Width and height on their own: a picture allowed to stretch (text keeps
            // its proportions; Scale above sizes it).
            let stretchy = matches!(self.design.layers.get(sel).map(|l| &l.content), Some(Content::Picture { stretch: true, .. }));
            for (key, label, val) in [(5, "Width", format!("{:.0}%", k.sx * 100.0)), (6, "Height", format!("{:.0}%", k.sy * 100.0))].into_iter().filter(|_| stretchy) {
                let d = stepper(ui, r, y, key, label, &val);
                if d != 0.0 {
                    let step = if ui.inp.mods.shift { 0.25 } else { 0.05 };
                    self.edit_key(|k| {
                        if key == 5 {
                            k.sx = (k.sx + d * step).clamp(0.05, 20.0);
                        } else {
                            k.sy = (k.sy + d * step).clamp(0.05, 20.0);
                        }
                    });
                }
                y += rh + 2 * s;
            }
            if (k.sx - k.sy).abs() > 0.001 {
                let rr = Rect::new(r.x, y, 140 * s, rh);
                ui.tip(rr, "Width and height back to the layer's own shape");
                if ui.button(id("ds-size-reset"), rr, "Original shape") {
                    self.edit_key(|k| {
                        k.sx = 1.0;
                        k.sy = 1.0;
                    });
                }
                y += rh + 2 * s;
            }
            // Keyframed colour ("none" = the layer's own colour).
            if matches!(self.design.layers.get(sel).map(|l| &l.content), Some(Content::Text { .. } | Content::Shape { .. })) {
                ui.text_left(Rect::new(r.x, y, 60 * s, rh), "Colour", th.text_dim);
                ui.tip(Rect::new(r.x, y, 60 * s, rh), "The colour at the playhead (letters, or a box's fill), keyframed like place and size: it blends between keyframes. The crossed-out swatch: the layer's own colour.");
                if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, r.w - 60 * s, rh), "ds-keycol", k.color, true) {
                    self.edit_key(|kk| kk.color = c);
                }
                y += rh + 2 * s;
            }
            y += 4 * s;
        }

        // ---- What the layer is.
        let mut changed_text = None;
        let mut fill_frame = false;
        let mut open_wheel: Option<(u8, u32, Rect)> = None;
        let kind: u8 = match self.design.layers.get(sel).map(|l| &l.content) {
            Some(Content::Text { .. }) => 0,
            Some(Content::Shape { .. }) => 1,
            Some(Content::Check { .. }) => 3,
            _ => 2,
        };
        let now = self.t;
        let mut seek_to: Option<f64> = None;
        let (ny, open) = self.section(ui, r, y, [2, 3, 4, 7][kind as usize], ["Text", "Box", "Picture", "Tick box"][kind as usize]);
        y = ny;
        if open {
            if let Some(l) = self.design.layers.get_mut(sel) {
                match &mut l.content {
                    Content::Text { text, font, size, bold, align, lines, spans, .. } => {
                        // The words, lined up in the box the way the title shows them.
                        let n_lines = self.text.text.chars().filter(|c| *c == '\n').count() + 1;
                        self.text.line_align = (0..n_lines)
                            .map(|li| match lines.get(li).map_or(3, |l| l.0) {
                                3 => *align,
                                4 => 3,
                                a => a,
                            })
                            .collect();
                        self.text.word_align = spans.iter().filter(|sp| sp.align < 3).map(|sp| (sp.a, sp.b, sp.align, sp.shift)).collect();
                        let lh = crate::gfx::font::line_height(s) + 2 * s;
                        let rows = (n_lines as i32 + 2).clamp(6, 16);
                        let box_h = rows * lh + 8 * s;
                        // (Long lines go on below; each line numbered, so a line
                        // going on is told apart from a new one.)
                        (self.text.wrap, self.text.numbers) = (true, true);
                        self.text.area(ui, Rect::new(r.x, y, r.w, box_h), "Type the words... (Enter starts a new line)");
                        if self.text.text != *text {
                            changed_text = Some(self.text.text.clone());
                        }
                        y += box_h + 6 * s;
                        // The whole text's alignment, and Bold.
                        ui.text_left(Rect::new(r.x, y, lw, rh), "All lines", th.text_dim);
                        let mut x = r.x + lw;
                        let aw = rh + 8 * s;
                        for (ai, tip) in ["on the left", "centred", "on the right", "justified: every line but the last spread to the full width"].iter().enumerate() {
                            let cr = Rect::new(x, y, aw, rh);
                            ui.tip(cr, &format!("All lines {tip}"));
                            if align_chip(ui, id_n("ds-align", ai), cr, ai as u8, *align as usize == ai) {
                                *align = ai as u8;
                            }
                            x += aw + 3 * s;
                        }
                        let w = chip_w(ui, "Bold");
                        let br = Rect::new(r.right() - w, y, w, rh);
                        if chip(ui, id("ds-bold"), br, "Bold", *bold) {
                            *bold = !*bold;
                        }
                        y += rh + 4 * s;
                        y = line_format(ui, r, y, lw, &self.text, lines, spans);
                        {
                            if self.fonts.is_none() {
                                self.fonts = Some(design::system_fonts());
                            }
                            let fonts = self.fonts.as_ref().unwrap();
                            let mut names: Vec<String> = vec!["Interface font".into()];
                            let mut paths: Vec<String> = vec![String::new()];
                            for (n, p) in fonts {
                                names.push(n.clone());
                                paths.push(p.clone());
                            }
                            let cur = paths.iter().position(|p| p == font).unwrap_or(0);
                            let refs: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
                            ui.text_left(Rect::new(r.x, y, lw, rh), "Font", th.text_dim);
                            let sw = crate::ui::form::select_w(ui, refs[cur], r.w - lw);
                            if let Some(i) = crate::ui::form::select(ui, id("ds-font"), Rect::new(r.x + lw, y, sw, rh), &refs, cur) {
                                *font = paths[i].clone();
                            }
                        }
                        y += rh + 4 * s;
                        let d = stepper(ui, r, y, 10, "Size", &format!("{:.1}%", *size * 100.0));
                        if d != 0.0 {
                            *size = (*size + d * if ui.inp.mods.shift { 0.01 } else { 0.002 }).clamp(0.005, 1.0);
                        }
                        y += rh + 6 * s;
                    }
                    Content::Shape { w, h, fill, outline, outline_w, round, fit, pad, squeeze } => {
                        // Its size: its own, round what is in it, or its own with what is in it made to fit.
                        ui.text_left(Rect::new(r.x, y, lw, rh), "Size", th.text_dim);
                        let mode = if *fit { 1 } else if *squeeze { 2 } else { 0 };
                        let mut x = r.x + lw;
                        for (k, label, tip) in [
                            (0usize, "Its own", "Its own width and height"),
                            (1, "Fits round", "It grows and shrinks with what is placed inside it (with its padding all round)"),
                            (2, "Squeezes in", "Its own width and height; what is placed inside it is made smaller when it would stick out (keeping its padding)"),
                        ] {
                            let cw = chip_w(ui, label);
                            if x + cw > r.right() && x > r.x + lw {
                                x = r.x + lw;
                                y += rh + 2 * s;
                            }
                            let cr = Rect::new(x, y, cw, rh);
                            ui.tip(cr, tip);
                            if chip(ui, id_n("ds-boxsize", k), cr, label, mode == k) {
                                (*fit, *squeeze) = (k == 1, k == 2);
                            }
                            x += cw + 4 * s;
                        }
                        y += rh + 4 * s;
                        let mut rows: Vec<(usize, &str, String)> = Vec::new();
                        if !*fit {
                            rows.push((22, "Width", format!("{:.0}%", *w * 100.0)));
                            rows.push((23, "Height", format!("{:.0}%", *h * 100.0)));
                        }
                        if *fit || *squeeze {
                            rows.push((21, "Padding", format!("{:.1}%", *pad * 100.0)));
                        }
                        for (key, label, val) in rows {
                            let d = stepper(ui, r, y, key, label, &val);
                            if d != 0.0 {
                                let step = if ui.inp.mods.shift { 0.05 } else { 0.01 };
                                match key {
                                    21 => *pad = ((*pad + d * step * 0.5) * 1000.0).round().clamp(0.0, 500.0) / 1000.0,
                                    22 => *w = ((*w + d * step) * 1000.0).round().clamp(2.0, 4000.0) / 1000.0,
                                    _ => *h = ((*h + d * step) * 1000.0).round().clamp(2.0, 4000.0) / 1000.0,
                                }
                            }
                            y += rh + 2 * s;
                        }
                        let d = stepper(ui, r, y, 24, "Corners", &format!("{:.0}%", *round * 200.0));
                        if d != 0.0 {
                            *round = ((*round + d * if ui.inp.mods.shift { 0.05 } else { 0.025 }) * 1000.0).round().clamp(0.0, 500.0) / 1000.0;
                        }
                        y += rh + 6 * s;
                        for (ci, label) in [(10u8, "Fill"), (11, "Outline")] {
                            ui.text_left(Rect::new(r.x, y, 60 * s, rh), label, th.text_dim);
                            let cur = if ci == 10 { *fill } else { *outline };
                            let wb = (rh - 6 * s).max(10 * s);
                            let wr = Rect::new(r.right() - wb - 2 * s, y + 3 * s, wb, wb);
                            let wbh = ui.behave(id_n("ds-wheel", ci as usize), wr);
                            crate::ui::color_wheel::rainbow_block(ui, wr, wbh.hovered || self.wheel.is_some_and(|w| w.0 == ci));
                            ui.tip(wr, "Any colour: the colour wheel");
                            if wbh.held && ui.inp.pressed[0] {
                                open_wheel = Some((ci, cur, wr));
                            }
                            if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, wr.x - r.x - 64 * s, rh), &format!("ds-boxcol{ci}"), cur, true) {
                                // (A fill keeps how see-through it is.)
                                let a = if ci == 10 && *fill != 0 { *fill & 0xFF00_0000 } else { 0xFF00_0000 };
                                let v = if c == 0 { 0 } else { (c & 0xFF_FFFF) | a };
                                if ci == 10 {
                                    *fill = v;
                                } else {
                                    *outline = v;
                                }
                            }
                            y += rh + 2 * s;
                        }
                        if *fill != 0 {
                            let a = *fill >> 24;
                            let d = stepper(ui, r, y, 25, "Fill strength", &format!("{:.0}%", a as f32 / 2.55));
                            if d != 0.0 {
                                let na = (a as i32 + d as i32 * if ui.inp.mods.shift { 51 } else { 13 }).clamp(13, 255) as u32;
                                *fill = (*fill & 0xFF_FFFF) | (na << 24);
                            }
                            y += rh + 2 * s;
                        }
                        if *outline != 0 {
                            let d = stepper(ui, r, y, 26, "Outline width", &format!("{:.1}%", *outline_w * 100.0));
                            if d != 0.0 {
                                *outline_w = ((*outline_w + d * 0.001) * 10000.0).round().clamp(5.0, 1000.0) / 10000.0;
                            }
                            y += rh + 2 * s;
                        }
                        y += 6 * s;
                    }
                    Content::Check { size, fill, edge, tick, cross, marks } => {
                        // What it shows from the playhead on.
                        let (cur, _) = design::mark_at(marks, now);
                        ui.text_left(Rect::new(r.x, y, r.w, rh), &format!("From the playhead ({now:.2} s) on", ), th.text_dim);
                        y += rh;
                        let mut x = r.x;
                        for (k, label, tip) in [(0u8, "Empty", "Nothing in it (not tried yet)"), (1, "Cross", "A cross: not done, failed"), (2, "Tick", "A tick: done")] {
                            let cw = chip_w(ui, label) + 10 * s;
                            let cr = Rect::new(x, y, cw, rh);
                            ui.tip(cr, &format!("{tip}, from the playhead on (it pops in there)"));
                            if chip(ui, id_n("ds-mark", k as usize), cr, label, cur == k) {
                                set_mark(marks, now, k);
                            }
                            x += cw + 4 * s;
                        }
                        y += rh + 4 * s;
                        // The changes so far: click one to go there, x to drop it.
                        if marks.is_empty() {
                            ui.text_left(Rect::new(r.x, y, r.w, rh), "Empty all the way: move the playhead and pick Tick or Cross", th.text_faint);
                            y += rh;
                        }
                        let mut drop = None;
                        for (mi, (t, m)) in marks.iter().enumerate() {
                            let rr = Rect::new(r.x, y, r.w - rh - 4 * s, rh);
                            let b = ui.behave(id_n("ds-markrow", mi), rr);
                            if b.hovered {
                                ui.c.fill_round_rect(rr, 3 * s, th.tab_hover);
                            }
                            ui.text_left(rr.shrink_xy(6 * s, 0), &format!("{t:.2} s   {}", ["Empty", "Cross", "Tick"][*m as usize]), if (t - now).abs() < 1e-6 { th.text } else { th.text_dim });
                            ui.tip(rr, "Go to this change");
                            if b.clicked {
                                seek_to = Some(*t);
                            }
                            let xr = Rect::new(rr.right() + 4 * s, y + 2 * s, rh - 4 * s, rh - 4 * s);
                            ui.tip(xr, "Take this change out");
                            if ui.button(id_n("ds-markx", mi), xr, "x") {
                                drop = Some(mi);
                            }
                            y += rh + 2 * s;
                        }
                        if let Some(mi) = drop {
                            marks.remove(mi);
                        }
                        y += 4 * s;
                        let d = stepper(ui, r, y, 27, "Size", &format!("{:.1}%", *size * 100.0));
                        if d != 0.0 {
                            *size = ((*size + d * if ui.inp.mods.shift { 0.01 } else { 0.002 }) * 1000.0).round().clamp(5.0, 1000.0) / 1000.0;
                        }
                        y += rh + 4 * s;
                        for (ci, label) in [(0usize, "Tick"), (1, "Cross"), (2, "Box"), (3, "Edge")] {
                            ui.text_left(Rect::new(r.x, y, 60 * s, rh), label, th.text_dim);
                            let cur = [*tick, *cross, *fill, *edge][ci];
                            if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, r.w - 60 * s, rh), &format!("ds-checkcol{ci}"), cur, ci >= 2) {
                                match ci {
                                    0 => *tick = c | 0xFF00_0000,
                                    1 => *cross = c | 0xFF00_0000,
                                    // (The box keeps how see-through it is.)
                                    2 => *fill = if c == 0 { 0 } else { (c & 0xFF_FFFF) | if *fill == 0 { 0x9000_0000 } else { *fill & 0xFF00_0000 } },
                                    _ => *edge = c,
                                }
                            }
                            y += rh + 2 * s;
                        }
                        y += 6 * s;
                    }
                    Content::Picture { path, size, tint, flip, stretch } => {
                        let nr = Rect::new(r.x, y, r.w, rh);
                        ui.c.push_clip(nr);
                        ui.text_left(nr, &design::file_name(path), th.text_dim);
                        ui.c.pop_clip();
                        y += rh;
                        if design::picture(path).is_none() {
                            ui.text_left(Rect::new(r.x, y, r.w, rh), "Could not read it (PNG or JPEG pictures)", th.warn_text);
                            y += rh;
                        }
                        let d = stepper(ui, r, y, 12, "Picture size", &format!("{:.0}%", *size * 100.0));
                        if d != 0.0 {
                            *size = (*size + d * 0.01).clamp(0.01, 3.0);
                        }
                        y += rh + 2 * s;
                        // A colour laid over it (its strength below), mirrored, filling the frame.
                        ui.text_left(Rect::new(r.x, y, 60 * s, rh), "Tint", th.text_dim);
                        ui.tip(Rect::new(r.x, y, 60 * s, rh), "A colour laid over the picture (the crossed-out swatch: none)");
                        if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, r.w - 60 * s, rh), "ds-tint", *tint | if *tint == 0 { 0 } else { 0xFF00_0000 }, true) {
                            *tint = if c == 0 { 0 } else { (c & 0xFF_FFFF) | (*tint & 0xFF00_0000).max(0x8000_0000) };
                        }
                        y += rh + 2 * s;
                        if *tint != 0 {
                            let a = *tint >> 24;
                            let d = stepper(ui, r, y, 13, "Tint strength", &format!("{:.0}%", a as f32 / 2.55));
                            if d != 0.0 {
                                let na = (a as i32 + d as i32 * 26).clamp(26, 255) as u32;
                                *tint = (*tint & 0xFF_FFFF) | (na << 24);
                            }
                            y += rh + 2 * s;
                        }
                        ui.checkbox(id("ds-flip"), Rect::new(r.x, y, r.w, rh), "Mirrored (left to right)", flip);
                        y += rh + 2 * s;
                        let sr = Rect::new(r.x, y, r.w, rh);
                        ui.tip(sr, "Width and height change on their own when resizing (else the picture keeps its shape)");
                        ui.checkbox(id("ds-stretch"), sr, "Stretch (width and height on their own)", stretch);
                        y += rh + 4 * s;
                        let fr = Rect::new(r.x, y, 140 * s, rh);
                        ui.tip(fr, "The picture as tall as the frame, in its middle");
                        if ui.button(id("ds-fill"), fr, "Fill the frame") {
                            *size = 1.0;
                            fill_frame = true;
                        }
                        y += rh + 6 * s;
                    }
                }
            }
        }
        if let Some(t) = seek_to {
            self.t = t;
            self.draft = None;
        }
        // ---- Text look: colours, outline, box; shadows.
        if kind == 0 {
            let (ny, open) = self.section(ui, r, y, 5, "Colours");
            y = ny;
            if let (true, Some(Content::Text { color, outline, outline_w, boxed, .. })) = (open, self.design.layers.get_mut(sel).map(|l| &mut l.content)) {
                for (ci, label) in [(0u8, "Letters"), (1, "Outline"), (2, "Box")] {
                    ui.text_left(Rect::new(r.x, y, 60 * s, rh), label, th.text_dim);
                    let cur = match ci {
                        0 => *color,
                        1 => *outline,
                        _ => (*boxed & 0xFF_FFFF) | if *boxed == 0 { 0 } else { 0xFF00_0000 },
                    };
                    // The rainbow block at the end opens the colour wheel.
                    let wb = (rh - 6 * s).max(10 * s);
                    let wr = Rect::new(r.right() - wb - 2 * s, y + 3 * s, wb, wb);
                    let wbh = ui.behave(id_n("ds-wheel", ci as usize), wr);
                    crate::ui::color_wheel::rainbow_block(ui, wr, wbh.hovered || self.wheel.is_some_and(|w| w.0 == ci));
                    ui.tip(wr, "Any colour: the colour wheel");
                    if wbh.held && ui.inp.pressed[0] {
                        open_wheel = Some((ci, cur, wr));
                    }
                    if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, wr.x - r.x - 64 * s, rh), &format!("ds-col{ci}"), cur, ci != 0) {
                        match ci {
                            0 => *color = c,
                            1 => *outline = c,
                            _ => *boxed = if c == 0 { 0 } else { (c & 0xFF_FFFF) | 0xC800_0000 },
                        }
                    }
                    y += rh + 2 * s;
                }
                if *outline != 0 {
                    let d = stepper(ui, r, y, 11, "Outline width", &format!("{:.0}%", *outline_w * 100.0));
                    if d != 0.0 {
                        *outline_w = (*outline_w + d * 0.01).clamp(0.01, 0.4);
                    }
                    y += rh + 2 * s;
                }
                y += 4 * s;
            }
            let (ny, open) = self.section(ui, r, y, 6, "Shadows and glow");
            y = ny;
            if let (true, Some(Content::Text { shadow, inner, .. })) = (open, self.design.layers.get_mut(sel).map(|l| &mut l.content)) {
                y = shadow_controls(ui, r, y, 0, "Drop shadow", "Behind the letters, as if cast on a wall behind them", shadow);
                y = shadow_controls(ui, r, y, 1, "Inner shadow", "Inside the letters, cast from their edges (they look cut in or raised)", inner);
            }
        }
        if fill_frame {
            self.edit_key(|k| {
                k.x = 0.5;
                k.y = 0.5;
                k.scale = 1.0;
                k.sx = 1.0;
                k.sy = 1.0;
            });
        }
        if let Some(t) = changed_text {
            if let Some(Content::Text { text, spans, .. }) = self.design.layers.get_mut(sel).map(|l| &mut l.content) {
                design::follow_spans(spans, text, &t);
                let n = t.chars().count();
                spans.retain(|sp| sp.a < sp.b && sp.b <= n);
                *text = t;
            }
        }
        if let Some((ci, cur, wr)) = open_wheel {
            self.wheel_fresh = true;
            if self.wheel.is_some_and(|w| w.0 == ci) {
                self.wheel = None;
            } else {
                self.wheel = Some((ci, wr.x, wr.bottom()));
                let base = if cur == 0 { 0xFF_FFFF } else { cur & 0xFF_FFFF };
                self.wheel_hsv = crate::ui::color_wheel::to_hsv(base);
            }
        }
        self.prop_total = y + self.prop_scroll - area.y + 8 * s;
        ui.c.pop_clip();
    }

    /// A section's heading (click: fold it away or open it); where its settings
    /// start and whether it is open.
    fn section(&mut self, ui: &mut Ui, r: Rect, y: i32, key: u8, title: &str) -> (i32, bool) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let hr = Rect::new(r.x, y + 2 * s, r.w, rh + 2 * s);
        let b = ui.behave(id_n("ds-sec", key as usize), hr);
        let open = !self.closed.contains(&key);
        ui.c.fill_round_rect(hr, 4 * s, if b.hovered { th.tab_hover } else { th.panel_alt });
        let ic = Rect::new(hr.x + 4 * s, hr.y + (hr.h - 14 * s) / 2, 14 * s, 14 * s);
        ui.icon(ic, if open { crate::ui::Icon::ChevronDown } else { crate::ui::Icon::ChevronRight }, th.text_dim);
        ui.text_left(Rect::new(ic.right() + 6 * s, hr.y, hr.w - 30 * s, hr.h), title, th.text);
        ui.c.hline(hr.x + 4 * s, hr.right() - 4 * s, hr.bottom() - 1, 1, with_alpha(th.accent, 110));
        ui.tip(hr, if open { "Fold these settings away" } else { "Show these settings" });
        if b.clicked {
            if open {
                self.closed.insert(key);
            } else {
                self.closed.remove(&key);
            }
        }
        (hr.bottom() + 6 * s, open)
    }

    /// Placement of layer `i`: 0 on the frame, 1 inside, 2 outside another
    /// layer. Going onto the frame it stays where it is; going inside /
    /// outside it lands on the point (its movement kept).
    fn set_placement(&mut self, i: usize, mode: usize) {
        let par = self.design.parents();
        if mode == 0 {
            if par[i].is_none() {
                self.design.layers[i].anchor = None;
                return;
            }
            // Where it is at its own keyframes and those of what places it
            // (so it keeps moving and fading as it did), as places on the frame.
            let (w, h) = (1920, 1080);
            let mut chain = vec![i];
            while let Some(p) = par[*chain.last().unwrap_or(&i)] {
                if chain.contains(&p) {
                    break;
                }
                chain.push(p);
            }
            let mut times: Vec<f64> = chain.iter().flat_map(|&j| self.design.layers[j].keys.iter().map(|k| k.t)).collect();
            times.sort_by(f64::total_cmp);
            times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            let mut keys = Vec::new();
            for &t in &times {
                let mut k = self.design.layers[i].state(t);
                k.t = t;
                k.opacity = chain.iter().map(|&j| self.design.layers[j].state(t).opacity).product();
                // (Moving on with the ease of the keyframe there, its own first.)
                if let Some(e) = chain.iter().find_map(|&j| self.design.layers[j].keys.iter().find(|q| (q.t - t).abs() < 1e-6).map(|q| q.ease)) {
                    k.ease = e;
                }
                let all = design::render_all(&self.design, t, w, h);
                if let Some(Some((p, _))) = all.get(i) {
                    k.x = (p.x as f32 + p.w as f32 / 2.0) / w as f32;
                    k.y = (p.y as f32 + p.h as f32 / 2.0) / h as f32;
                } else if let Some(Some((p, _))) = chain.get(1).and_then(|&j| all.get(j)) {
                    // (Faded out with what placed it: where that was.)
                    k.x = (p.x as f32 + p.w as f32 / 2.0) / w as f32;
                    k.y = (p.y as f32 + p.h as f32 / 2.0) / h as f32;
                }
                keys.push(k);
            }
            let l = &mut self.design.layers[i];
            l.anchor = None;
            if !keys.is_empty() {
                l.keys = keys;
            }
            self.draft = None;
            return;
        }
        let outside = mode == 2;
        if let (Some(a), Some(_)) = (self.design.layers[i].anchor.as_mut(), par[i]) {
            a.outside = outside;
            if outside && a.point == 4 {
                a.point = 7;
            }
            return;
        }
        // A parent: the nearest box above it in the list, else the layer just above it.
        let opts = self.can_hold(i);
        let pick = opts.iter().rev().copied().find(|&j| matches!(self.design.layers[j].content, Content::Shape { .. })).or_else(|| opts.last().copied());
        let Some(p) = pick else {
            self.note = Some("Only a layer above it in the list can hold it: drag a box above it first".into());
            return;
        };
        self.design.give_ids();
        let to = self.design.layers[p].id;
        self.design.layers[i].anchor = Some(design::Anchor { to, point: if outside { 7 } else { 0 }, outside, gap: 0.02 });
        self.relative_keys(i);
        let sel_id = self.design.layers.get(self.sel).map(|l| l.id);
        // In front of what is in it already (at the top of what it holds).
        let l = self.design.layers.remove(i);
        self.design.layers.push(l);
        if let Some(k) = sel_id.and_then(|id| self.design.index_of(id)) {
            self.sel = k;
        }
        self.retidy();
    }

    /// The layers that can hold layer `i`: those above it in the list, not
    /// ones it holds itself (top of the list first).
    fn can_hold(&self, i: usize) -> Vec<usize> {
        let par = self.design.parents();
        let order = self.design.list_order();
        let at = order.iter().position(|&j| j == i).unwrap_or(0);
        order[..at].iter().copied().filter(|&j| j != i && !self.design.is_within(j, i, &par)).collect()
    }

    /// Layer `i`'s keyframes as nudges from its anchor point: its first
    /// keyframe right on it, the others moved the same (its movement kept).
    fn relative_keys(&mut self, i: usize) {
        let l = &mut self.design.layers[i];
        let (x0, y0) = l.keys.first().map_or((0.0, 0.0), |k| (k.x, k.y));
        for k in &mut l.keys {
            k.x -= x0;
            k.y -= y0;
        }
        self.draft = None;
    }

    /// Deletes layer `i`; what was placed by it stays where it is (on the frame).
    fn delete_layer(&mut self, i: usize) {
        let par = self.design.parents();
        let kids: Vec<usize> = (0..self.design.layers.len()).filter(|&j| par[j] == Some(i)).collect();
        for j in kids {
            self.set_placement(j, 0);
        }
        self.design.layers.remove(i);
        self.sel = self.sel.min(self.design.layers.len().saturating_sub(1));
        self.chosen = false;
        self.draft = None;
        self.load_text();
    }

    fn draw_strip(&mut self, ui: &mut Ui, r: Rect) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        ui.c.fill_round_rect(r, 4 * s, th.panel_alt);
        let inner = r.shrink(8 * s);
        let len = self.design.len.max(0.1);
        // ---- controls: play, time, length, keyframe buttons, zoom
        let mut x = inner.x;
        let play_label = if self.playing.is_some() { "Pause" } else { "Play" };
        let pr = Rect::new(x, inner.y, 70 * s, rh);
        if ui.accent_button(id("ds-play"), pr, play_label) || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Space) && !self.text.focused && !self.name.focused {
            self.playing = match self.playing {
                Some(_) => None,
                None => Some((std::time::Instant::now(), if self.t >= len - 1e-3 { 0.0 } else { self.t })),
            };
        }
        ui.tip(pr, "Play the title like a short video, round and round (Space)");
        x += 76 * s;
        ui.text_left(Rect::new(x, inner.y, 110 * s, rh), &format!("{:.2} / {:.1} s", self.t, self.design.len), th.text);
        x += 112 * s;
        let has_key = self.design.layers.get(self.sel).and_then(|l| l.key_at(self.t)).is_some();
        let kl = if self.draft.is_some() { "Set keyframe *" } else { "Set keyframe" };
        let kw = ui.measure(kl) + 20 * s;
        if ui.accent_button(id("ds-key"), Rect::new(x, inner.y, kw, rh), kl) {
            self.set_keyframe();
        }
        ui.tip(Rect::new(x, inner.y, kw, rh), "Stores the selected layer's place, scale, opacity and turn at the playhead (* = unsaved changes here)");
        x += kw + 6 * s;
        let dw = ui.measure("Delete keyframe") + 20 * s;
        if has_key && x + dw <= inner.right() && ui.button(id("ds-delkey"), Rect::new(x, inner.y, dw, rh), "Delete keyframe") {
            if let Some(l) = self.design.layers.get_mut(self.sel) {
                if l.keys.len() > 1 {
                    if let Some(i) = l.key_at(self.t) {
                        l.keys.remove(i);
                    }
                }
            }
        }
        // Second row: credits roll and length.
        let row2 = inner.y + rh + 6 * s;
        let mut x2 = inner.x;
        // Credits roll: the length follows the words; the speed is set instead.
        let rl = "Credits roll";
        let rw = chip_w(ui, rl);
        let rr = Rect::new(x2, row2, rw, rh);
        if chip(ui, id("ds-roll"), rr, rl, self.design.roll > 0.0) {
            self.design.roll = if self.design.roll > 0.0 { 0.0 } else { 0.12 };
            if self.design.roll > 0.0 {
                self.design.fit_roll();
                self.draft = None;
            }
        }
        ui.tip(rr, "Credits roll: the first text layer scrolls up through the frame; the length follows how many lines it has (one line per name: | in the text starts a new line)");
        x2 += rw + 8 * s;
        if self.design.roll > 0.0 {
            let d = stepper(ui, Rect::new(x2, row2, 200 * s, rh), row2, 21, "Speed", &format!("{:.0}%", self.design.roll * 100.0));
            if d != 0.0 {
                self.design.roll = (self.design.roll + d * 0.02).clamp(0.02, 1.0);
            }
        } else {
            let d = stepper(ui, Rect::new(x2, row2, 200 * s, rh), row2, 20, "Length", &format!("{:.1} s", self.design.len));
            if d != 0.0 {
                self.design.len = (self.design.len + d as f64 * 0.5).clamp(0.5, 600.0);
            }
        }
        x2 += 206 * s;
        let sl = "+ Sound here";
        let sw = ui.measure(sl) + 20 * s;
        let sr = Rect::new(x2, row2, sw, rh);
        if sr.right() <= inner.right() && ui.button(id("ds-sound"), sr, sl) {
            self.sound_dd = if self.sound_dd.is_some() { None } else { Some((sr.x, sr.bottom())) };
        }
        ui.tip(sr, "A sound at the playhead (from the sounds folder: whooshes, hits, risers..., or a file of your own). It plays with the title in the preview and exports. Drag its mark on the time bar to move it; right-click it to change its volume, swap it or remove it.");
        // ---- the timeline: ruler, then one lane per layer
        let names_w = 110 * s;
        // The ease choices: beside their label, or under it when the strip is narrow.
        let ease_w: i32 = EASES.iter().map(|(_, n)| chip_w(ui, n) + 4 * s).sum();
        let ease_two_rows = 120 * s + ease_w > inner.w;
        let ease_y = inner.bottom() - if ease_two_rows { 2 * rh + 4 * s } else { rh };
        let ruler = Rect::new(inner.x + names_w, row2 + rh + 8 * s, inner.w - names_w, ui.m.ruler_h);
        // Below the lanes: a strip whose right end holds the zoom corner, as on
        // the editor's timeline.
        let zc = 22 * s;
        let lanes = Rect::new(ruler.x, ruler.bottom(), ruler.w, (ease_y - 8 * s - zc - 4 * s - ruler.bottom()).max(rh));
        let foot = Rect::new(lanes.x, lanes.bottom() + 2 * s, lanes.w, zc);
        let fit = ruler.w.max(1) as f64 / len / s as f64;
        if self.tl_zoom <= 0.0 {
            self.tl_zoom = fit;
        }
        let mut zoom_to = None;
        // The corner above the layer names matches the time bar.
        ui.c.fill_rect(Rect::new(inner.x, ruler.y, names_w, ruler.h), th.panel_header);
        ui.text_left(Rect::new(inner.x + 6 * s, ruler.y, names_w - 8 * s, ruler.h), "Layers", th.text_dim);
        let corner = Rect::new(foot.right() - zc, foot.y, zc, zc);
        // The lanes and time bar leave the pointer alone over the zoom buttons
        // (they're drawn last, on top).
        let zone = super::panels::zoom_zone(ui, corner, self.zoom_pinned, self.zoom_open);
        let lanes_blocked = ui.blocked;
        if zone.contains(ui.inp.mx, ui.inp.my) {
            ui.blocked = true;
        }
        let over = ui.hover(Rect::new(ruler.x, ruler.y, ruler.w, lanes.bottom() - ruler.y));
        let mut anchor_x = ruler.x + ((self.t - self.tl_scroll) * self.tl_zoom * s as f64) as i32;
        if over && ui.inp.wheel != 0.0 {
            if ui.inp.mods.shift {
                // Shift + wheel: scroll sideways.
                self.tl_scroll -= ui.inp.wheel as f64 * 60.0 / (self.tl_zoom * s as f64);
            } else {
                zoom_to = Some(self.tl_zoom * if ui.inp.wheel > 0.0 { 1.25 } else { 0.8 });
                anchor_x = ui.inp.mx;
            }
        }
        if over && ui.inp.hwheel != 0.0 {
            self.tl_scroll += ui.inp.hwheel as f64 * 60.0 / (self.tl_zoom * s as f64);
        }
        if let Some(z) = zoom_to {
            // Keep the time under the mouse (or the playhead) where it is.
            let z = z.clamp(fit * 0.5, 4000.0);
            let at = self.tl_scroll + (anchor_x - ruler.x) as f64 / (self.tl_zoom * s as f64);
            self.tl_zoom = z;
            self.tl_scroll = at - (anchor_x - ruler.x) as f64 / (z * s as f64);
        }
        let pxps = self.tl_zoom * s as f64;
        let visible = ruler.w as f64 / pxps;
        self.tl_scroll = self.tl_scroll.clamp(0.0, (len - visible).max(0.0));
        // While playing, keep the playhead in view.
        if self.playing.is_some() && (self.t < self.tl_scroll || self.t > self.tl_scroll + visible) {
            self.tl_scroll = (self.t - visible * 0.1).clamp(0.0, (len - visible).max(0.0));
        }
        let scroll = self.tl_scroll;
        let t2x = |t: f64| ruler.x + ((t - scroll) * pxps).round() as i32;
        let x2t = |x: i32| scroll + (x - ruler.x) as f64 / pxps;
        // The time bar: the same as the editor's timeline.
        super::panels::time_ruler(ui, ruler, scroll, pxps, visible, &t2x, &|t| if (t - t.round()).abs() < 1e-6 { format!("{t:.0} s") } else { format!("{t:.2} s") });
        ui.c.push_clip(Rect::new(ruler.x, ruler.y, ruler.w, lanes.bottom() - ruler.y));
        // The end of the title.
        let ex = t2x(len);
        ui.c.fill_rect(Rect::new(ex, ruler.y, (ruler.right() - ex).max(0), lanes.bottom() - ruler.y), with_alpha(0, 90));
        ui.c.pop_clip();
        // The sounds' marks first (they take a press before the time bar does):
        // drag one to move it, right-click for its menu.
        if !ui.inp.down[0] && self.sound_drag.take().is_some() {
            self.design.sounds.sort_by(|a, b| a.t.total_cmp(&b.t));
        }
        for i in 0..self.design.sounds.len() {
            let (st, name, db) = (self.design.sounds[i].t, self.design.sounds[i].name.clone(), self.design.sounds[i].db);
            let sx = t2x(st);
            if sx < ruler.x - 6 * s || sx > ruler.right() + 6 * s {
                continue;
            }
            let m = Rect::new(sx - 6 * s, ruler.bottom() - 12 * s, 12 * s, 12 * s);
            let bh = ui.behave(id_n("ds-snd", i), m);
            let lit = bh.hovered || bh.held || self.sound_drag == Some(i) || self.sound_menu.is_some_and(|x| x.2 == i);
            ui.c.fill_triangle([(sx, m.bottom()), (m.x, m.y), (m.right(), m.y)], if lit { rgb(255, 200, 110) } else { rgb(255, 150, 40) });
            if lit {
                ui.st.cursor = crate::platform::Cursor::ResizeH;
            }
            let short = name.rsplit_once('.').map_or(name.as_str(), |(a, _)| a).to_string();
            ui.tip(m, &format!("Sound: {short} at {st:.2} s ({db:+.0} dB). Drag to move it; right-click to change its volume, swap or remove it"));
            if bh.held && ui.inp.pressed[0] {
                self.sound_drag = Some(i);
            }
            if self.sound_drag == Some(i) && bh.held {
                self.design.sounds[i].t = (x2t(ui.inp.mx).max(0.0) * 100.0).round() / 100.0;
                self.design.sounds[i].t = self.design.sounds[i].t.min(len);
            }
            if ui.hover(m) && ui.inp.pressed[1] && !ui.blocked {
                self.sound_menu = Some((ui.inp.mx, ui.inp.my, i));
            }
        }
        let rb = ui.behave(id("ds-ruler"), ruler);
        if rb.held {
            self.playing = None;
            let t = x2t(ui.inp.mx).clamp(0.0, len);
            let snap = self.design.layers.get(self.sel).and_then(|l| l.keys.iter().map(|k| k.t).find(|kt| (t2x(*kt) - ui.inp.mx).abs() <= 5 * s));
            let nt = if ui.inp.mods.shift { t } else { snap.unwrap_or((t * 30.0).round() / 30.0) };
            if (nt - self.t).abs() > 1e-9 {
                self.draft = None;
            }
            self.t = nt;
        }
        ui.tip(ruler, "Click or drag to move the playhead (snaps to keyframes and 1/30 s; Shift: free). Wheel zooms, Shift+wheel scrolls.");
        // Lanes.
        let lane_h = rh + 2 * s;
        let n = self.design.layers.len();
        let content = n as i32 * lane_h;
        if ui.hover(Rect::new(inner.x, lanes.y, names_w, lanes.h)) && ui.inp.wheel != 0.0 {
            self.tl_vscroll -= (ui.inp.wheel * lane_h as f32) as i32;
        }
        self.tl_vscroll = self.tl_vscroll.clamp(0, (content - lanes.h).max(0));
        let all = Rect::new(inner.x, lanes.y, inner.w, lanes.h);
        ui.c.fill_rect(lanes, th.panel);
        ui.c.push_clip(all);
        if !ui.inp.down[0] {
            self.key_drag = None;
            self.key_clone = None;
        }
        let mut pick_layer = None;
        let mut press_key: Option<(usize, usize)> = None;
        for li in 0..n {
            let ly = lanes.y + li as i32 * lane_h - self.tl_vscroll;
            if ly + lane_h < lanes.y || ly > lanes.bottom() {
                continue;
            }
            let lane = Rect::new(lanes.x, ly, lanes.w, lane_h);
            let name_r = Rect::new(inner.x, ly, names_w - 4 * s, lane_h);
            let sel = li == self.sel;
            if sel {
                ui.c.fill_rect(Rect::new(inner.x, ly, inner.w, lane_h), with_alpha(th.accent, 40));
            }
            ui.c.hline(inner.x, lanes.right(), ly + lane_h - 1, 1, th.border);
            let nb = ui.behave(id_n("ds-lane-name", li), name_r);
            let name = self.design.layers[li].label();
            ui.text_left(name_r.shrink_xy(6 * s, 0), &name, if sel { th.text } else { th.text_dim });
            if nb.clicked {
                pick_layer = Some(li);
            }
            // The layer's span (first to last keyframe) and its keyframes.
            let keys = self.design.layers[li].keys.clone();
            if let (Some(a), Some(z)) = (keys.first(), keys.last()) {
                let (xa, xz) = (t2x(a.t), t2x(z.t));
                ui.c.fill_rect(Rect::new(xa, lane.cy() - s, (xz - xa).max(1), 2 * s), with_alpha(if sel { th.accent } else { th.text_faint }, 130));
            }
            // A tick box's changes: a small tick or cross where each starts.
            if let Content::Check { marks, tick, cross, .. } = &self.design.layers[li].content {
                for (t, m) in marks {
                    let (cx, cy) = (t2x(*t), lane.cy());
                    let col = match m {
                        2 => *tick | 0xFF00_0000,
                        1 => *cross | 0xFF00_0000,
                        _ => th.text_faint,
                    };
                    let q = 4 * s;
                    let (x0, y0) = (cx + 7 * s, cy - q);
                    match m {
                        2 => {
                            ui.c.line(x0, y0 + q, x0 + q * 2 / 3, y0 + 2 * q - s, s.max(1), col);
                            ui.c.line(x0 + q * 2 / 3, y0 + 2 * q - s, x0 + 2 * q, y0, s.max(1), col);
                        }
                        1 => {
                            ui.c.line(x0, y0, x0 + 2 * q, y0 + 2 * q, s.max(1), col);
                            ui.c.line(x0 + 2 * q, y0, x0, y0 + 2 * q, s.max(1), col);
                        }
                        _ => ui.c.stroke_rect(Rect::new(x0, y0, 2 * q, 2 * q), 1, col),
                    }
                    ui.c.vline(cx, lane.y + 2 * s, lane.bottom() - 2 * s, 1, col);
                }
            }
            let lb = ui.behave(id_n("ds-lane", li), lane);
            for (ki, k) in keys.iter().enumerate() {
                let (cx, cy) = (t2x(k.t), lane.cy());
                let dragging = self.key_drag.is_some_and(|d| d.0 == li && d.1 == ki);
                let d = if sel { 6 * s } else { 5 * s };
                let hot = lb.hovered && (ui.inp.mx - cx).abs() <= d + 2 * s;
                let col = if dragging { rgb(255, 255, 255) } else if sel { rgb(255, 210, 80) } else { with_alpha(th.text_dim, 200) };
                ui.c.fill_triangle([(cx, cy - d), (cx + d, cy), (cx - d, cy)], col);
                ui.c.fill_triangle([(cx, cy + d), (cx + d, cy), (cx - d, cy)], col);
                if hot {
                    ui.c.stroke_rect(Rect::new(cx - d - 2 * s, cy - d - 2 * s, 2 * d + 4 * s, 2 * d + 4 * s), 1, th.text);
                    ui.tip(Rect::new(cx - d, cy - d, 2 * d, 2 * d), &format!("Keyframe at {:.2} s: drag to move it (snaps to 1/30 s; Shift: free). Ctrl+drag: a copy of it follows the mouse once you're 16 px away.", k.t));
                    if lb.held && ui.inp.pressed[0] {
                        press_key = Some((li, ki));
                    }
                }
            }
            if lb.held && ui.inp.pressed[0] && press_key.is_none() {
                // Empty part of a lane: pick the layer and move the playhead there.
                pick_layer = Some(li);
                self.playing = None;
                self.t = (x2t(ui.inp.mx).clamp(0.0, len) * 30.0).round() / 30.0;
                self.draft = None;
            }
        }
        ui.c.pop_clip();
        let px = t2x(self.t);
        if px >= ruler.x && px <= ruler.right() {
            ui.c.push_clip(Rect::new(ruler.x, ruler.y, ruler.w, lanes.bottom() - ruler.y));
            super::panels::playhead(ui, px, ruler, lanes.bottom());
            ui.c.pop_clip();
        }
        if let Some((li, ki)) = press_key.filter(|_| ui.inp.mods.ctrl) {
            // Ctrl: copy it (made once the mouse is 16 px away; the original stays).
            self.key_clone = Some((li, ki, ui.inp.mx, None));
            pick_layer = Some(li);
            self.playing = None;
        } else if let Some((li, ki)) = press_key {
            let t0 = self.design.layers[li].keys[ki].t;
            self.key_drag = Some((li, ki, t0, ui.inp.mx));
            pick_layer = Some(li);
            self.playing = None;
            self.t = t0;
            self.draft = None;
        }
        if let Some(li) = pick_layer {
            if li != self.sel {
                self.sel = li;
                self.draft = None;
                self.load_text();
            }
        }
        if let Some((li, ki, mx0, copy)) = self.key_clone {
            let far = (ui.inp.mx - mx0).abs() > 16 * s;
            if let (Some(l), true) = (self.design.layers.get_mut(li), far || copy.is_some()) {
                let raw = x2t(ui.inp.mx).clamp(0.0, len);
                let nt = if ui.inp.mods.shift { raw } else { (raw * 30.0).round() / 30.0 };
                let (at, nt) = place_copy(&mut l.keys, ki, copy, nt, ui.inp.mx >= mx0, len);
                self.key_clone = Some((li, ki, mx0, Some(at)));
                self.t = nt;
                self.draft = None;
            }
        }
        if let Some((li, ki, t0, mx0)) = self.key_drag {
            if ui.inp.mx != mx0 {
                let raw = (t0 + (ui.inp.mx - mx0) as f64 / pxps).clamp(0.0, len);
                let nt = if ui.inp.mods.shift { raw } else { (raw * 30.0).round() / 30.0 };
                if let Some(l) = self.design.layers.get_mut(li) {
                    // Between its neighbours (keyframes stay in order).
                    let lo = if ki > 0 { l.keys[ki - 1].t + 1.0 / 60.0 } else { 0.0 };
                    let hi = l.keys.get(ki + 1).map_or(len, |k| k.t - 1.0 / 60.0);
                    let nt = nt.clamp(lo, hi.max(lo));
                    l.keys[ki].t = nt;
                    self.t = nt;
                }
            }
        }
        // Its menus, over everything (drawn with what was over the designer only).
        let inner_blocked = ui.blocked;
        ui.blocked = self.outer_blocked;
        if let Some((ax, ay)) = self.sound_dd {
            let names = super::sounds::list();
            // First a file of your own (copied into the sounds folder), then the folder's sounds.
            let mut rows: Vec<(String, bool)> = vec![("From a file...".into(), true), (String::new(), false)];
            if names.is_empty() {
                rows.push(("No sounds in the sounds folder yet".into(), false));
            } else {
                rows.extend(names.iter().map(|n| (n.rsplit_once('.').map_or(n.as_str(), |(a, _)| a).to_string(), true)));
            }
            let (picked, close) = super::timeline_popups::menu_list(ui, "ds-sound-list", ax, ay, &rows);
            match picked {
                Some(0) => {
                    self.want_sound_file = true;
                    self.sound_dd = None;
                }
                Some(k) if k >= 2 && k - 2 < names.len() => {
                    let name = names[k - 2].clone();
                    match self.sound_replace.take() {
                        Some(si) if si < self.design.sounds.len() => self.design.sounds[si].name = name,
                        _ => self.add_sound(&name),
                    }
                    self.sound_dd = None;
                }
                _ if close => {
                    self.sound_dd = None;
                    self.sound_replace = None;
                }
                _ => {}
            }
        }
        if let Some((ax, ay, si)) = self.sound_menu {
            match self.design.sounds.get(si).map(|x| x.db) {
                None => self.sound_menu = None,
                Some(db) => {
                    let rows: Vec<(String, bool)> = vec![
                        (format!("Volume {db:+.0} dB"), false),
                        ("Louder".into(), db < 12.0),
                        ("Quieter".into(), db > -40.0),
                        (String::new(), false),
                        ("Swap for another sound...".into(), true),
                        ("Move it to the playhead".into(), true),
                        (String::new(), false),
                        ("Remove".into(), true),
                    ];
                    let (picked, close) = super::timeline_popups::menu_list(ui, "ds-sound-menu", ax, ay, &rows);
                    match picked {
                        Some(1) => self.design.sounds[si].db = (db + 3.0).min(12.0),
                        Some(2) => self.design.sounds[si].db = (db - 3.0).max(-40.0),
                        Some(4) => {
                            self.sound_replace = Some(si);
                            self.sound_dd = Some((ax, ay));
                        }
                        Some(5) => {
                            self.design.sounds[si].t = self.t.clamp(0.0, len);
                            self.design.sounds.sort_by(|a, b| a.t.total_cmp(&b.t));
                        }
                        Some(7) => {
                            self.design.sounds.remove(si);
                        }
                        _ => {}
                    }
                    if close {
                        self.sound_menu = None;
                    }
                }
            }
        }
        ui.blocked = inner_blocked;
        ui.blocked = lanes_blocked;
        // The scroll bar under the lanes (short of the zoom corner), then the corner on top.
        let track = Rect::new(foot.x, foot.y + 3 * s, (foot.w - zc - 12 * s).max(20 * s), foot.h - 6 * s);
        let max_scroll = (len - visible).max(0.0);
        if let Some(p) = super::panels::scroll_bar(ui, id("ds-hbar"), track, false, self.tl_scroll, max_scroll, visible, &mut self.bar_anchor) {
            self.tl_scroll = p.clamp(0.0, max_scroll);
        }
        let (zoom, _zone) = super::panels::zoom_corner(ui, "ds-zoom", corner, &mut self.zoom_pinned, &mut self.zoom_open);
        let z_mid = self.tl_scroll + visible / 2.0;
        let z = match zoom {
            Some(super::panels::Zoom::Out) => Some((self.tl_zoom / 1.5).clamp(fit * 0.5, 4000.0)),
            Some(super::panels::Zoom::In) => Some((self.tl_zoom * 1.5).clamp(fit * 0.5, 4000.0)),
            Some(super::panels::Zoom::Fit) => {
                self.tl_zoom = fit;
                self.tl_scroll = 0.0;
                None
            }
            None => None,
        };
        if let Some(z) = z {
            // Keep the middle of the view in place (applied from the next frame).
            self.tl_zoom = z;
            self.tl_scroll = (z_mid - ruler.w as f64 / 2.0 / (z * s as f64)).max(0.0);
        }
        // ---- how the keyframe at / before the playhead moves on
        ui.text_left(Rect::new(inner.x, ease_y, 120 * s, rh), "Moves on with", th.text_dim);
        let ki = self.design.layers.get(self.sel).map(|l| l.keys.partition_point(|k| k.t <= self.t + 1e-9).saturating_sub(1));
        let cur = ki.and_then(|i| self.design.layers.get(self.sel).and_then(|l| l.keys.get(i)).map(|k| k.ease)).unwrap_or(Ease::Linear);
        let (mut ex, mut ey) = if ease_two_rows { (inner.x, ease_y + rh + 4 * s) } else { (inner.x + 120 * s, ease_y) };
        for (ei, (e, name)) in EASES.iter().enumerate() {
            let w = chip_w(ui, name);
            if ex + w > inner.right() && ex > inner.x {
                ex = inner.x;
                ey += rh + 4 * s;
            }
            if chip(ui, id_n("ds-ease", ei), Rect::new(ex, ey, w, rh), name, *e == cur) {
                if let (Some(i), Some(l)) = (ki, self.design.layers.get_mut(self.sel)) {
                    if let Some(k) = l.keys.get_mut(i) {
                        k.ease = *e;
                    }
                }
            }
            ex += w + 4 * s;
        }
    }
}

/// Ctrl+drag copying a keyframe: puts the copy of key `ki` (or moves the copy
/// already made, at `copy`) to time `nt`, in time order and never on top of
/// another keyframe (nudged a 60th of a second the way the mouse went).
/// Returns where the copy is and its time.
fn place_copy(keys: &mut Vec<design::Key>, ki: usize, copy: Option<usize>, mut nt: f64, rightward: bool, len: f64) -> (usize, f64) {
    let k = match copy {
        Some(ci) if ci < keys.len() => keys.remove(ci),
        _ => keys[ki.min(keys.len() - 1)],
    };
    while keys.iter().any(|o| (o.t - nt).abs() < 1.0 / 120.0) {
        nt += if rightward { 1.0 / 60.0 } else { -1.0 / 60.0 };
        if !(0.0..=len).contains(&nt) {
            nt = nt.clamp(0.0, len);
            break;
        }
    }
    let at = keys.partition_point(|o| o.t < nt);
    keys.insert(at, design::Key { t: nt, ..k });
    (at, nt)
}

/// A label with - / + and the value between; returns -1, 0 or 1.
/// A shadow's settings (`k` 0 = drop, 1 = inner): a switch, and when it is on
/// its colour and strength, direction, distance, size, fade and offset.
/// Returns the y below them. Shift with + / -: bigger steps.
pub fn shadow_controls(ui: &mut Ui, r: Rect, mut y: i32, k: usize, title: &str, tip: &str, sh: &mut design::Shadow) -> i32 {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let w = chip_w(ui, title);
    let cr = Rect::new(r.x, y, w, rh);
    ui.tip(cr, tip);
    if chip(ui, id_n("ds-sh-on", k), cr, title, sh.on) {
        sh.on = !sh.on;
    }
    // Drop shadow row: a one-click Glow halo (soft, centred, light).
    if k == 0 {
        let gw = chip_w(ui, "Glow");
        let gr = Rect::new(cr.right() + 4 * s, y, gw, rh);
        ui.tip(gr, "Soft light around the letters (no offset)");
        let glowing = *sh == design::Shadow::GLOW;
        if chip(ui, id_n("ds-sh-glow", k), gr, "Glow", glowing) {
            *sh = if glowing {
                design::Shadow { on: false, ..design::Shadow::DROP }
            } else {
                design::Shadow::GLOW
            };
        }
    }
    y += rh + 2 * s;
    if !sh.on {
        return y + 2 * s;
    }
    ui.text_left(Rect::new(r.x, y, 60 * s, rh), "Colour", th.text_dim);
    if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, r.w - 60 * s, rh), &format!("ds-sh-col{k}"), sh.color | 0xFF00_0000, false) {
        sh.color = (c & 0xFF_FFFF) | (sh.color & 0xFF00_0000);
    }
    y += rh + 2 * s;
    let big = ui.inp.mods.shift;
    let base = 40 + k * 10;
    let pct = |v: f32| format!("{:.0}%", v * 100.0);
    let strength = (sh.color >> 24) as f32 / 255.0;
    let rows: [(&str, String); 7] = [
        ("Strength", pct(strength)),
        ("Direction", format!("{:.0} deg", sh.angle)),
        ("Distance", pct(sh.distance)),
        ("Size", pct(sh.size)),
        ("Fade", pct(sh.fade)),
        ("Offset across", pct(sh.dx)),
        ("Offset down", pct(sh.dy)),
    ];
    for (i, (label, val)) in rows.iter().enumerate() {
        let d = stepper(ui, r, y, base + i, label, val);
        if d != 0.0 {
            let step = if big { 5.0 } else { 1.0 };
            match i {
                0 => {
                    let a = (strength + d * 0.05 * step).clamp(0.0, 1.0);
                    sh.color = (sh.color & 0xFF_FFFF) | (((a * 255.0).round() as u32) << 24);
                }
                1 => sh.angle = (sh.angle + d * 15.0 * step).rem_euclid(360.0),
                2 => sh.distance = ((sh.distance + d * 0.01 * step) * 1000.0).round().clamp(0.0, 2000.0) / 1000.0,
                3 => sh.size = ((sh.size + d * 0.01 * step) * 1000.0).round().clamp(0.0, 1000.0) / 1000.0,
                4 => sh.fade = ((sh.fade + d * 0.01 * step) * 1000.0).round().clamp(0.0, 2000.0) / 1000.0,
                5 => sh.dx = ((sh.dx + d * 0.01 * step) * 1000.0).round().clamp(-2000.0, 2000.0) / 1000.0,
                _ => sh.dy = ((sh.dy + d * 0.01 * step) * 1000.0).round().clamp(-2000.0, 2000.0) / 1000.0,
            }
        }
        y += rh + 2 * s;
    }
    y + 4 * s
}

fn stepper(ui: &mut Ui, r: Rect, y: i32, key: usize, label: &str, val: &str) -> f32 {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pw = (118 * s).min(r.w * 3 / 5);
    let pill = Rect::new(r.right() - pw, y + s, pw, rh - 2 * s);
    let lr = Rect::new(r.x, y, pill.x - r.x - 4 * s, rh);
    ui.c.push_clip(lr);
    ui.text_left(lr, label, th.text_dim);
    ui.c.pop_clip();
    let bw = pill.h + 4 * s;
    let minus = Rect::new(pill.x, pill.y, bw, pill.h);
    let plus = Rect::new(pill.right() - bw, pill.y, bw, pill.h);
    let mb = ui.behave(id_n("ds-minus", key), minus);
    let pb = ui.behave(id_n("ds-plus", key), plus);
    ui.c.fill_round_rect(pill, pill.h / 2, th.panel_alt);
    for (b, rr) in [(&mb, minus), (&pb, plus)] {
        if b.held {
            ui.c.fill_round_rect(rr.shrink(2 * s), (rr.h - 4 * s) / 2, th.button_press);
        } else if b.hovered {
            ui.c.fill_round_rect(rr.shrink(2 * s), (rr.h - 4 * s) / 2, th.button_hover);
        }
    }
    let ink = |h: bool| if h { th.accent_hover } else { th.text_dim };
    let m = 4 * s;
    ui.c.hline(minus.cx() - m, minus.cx() + m, minus.cy(), s.max(1) + s / 2, ink(mb.hovered));
    ui.c.hline(plus.cx() - m, plus.cx() + m, plus.cy(), s.max(1) + s / 2, ink(pb.hovered));
    ui.c.vline(plus.cx(), plus.cy() - m, plus.cy() + m, s.max(1) + s / 2, ink(pb.hovered));
    ui.text_center(Rect::new(minus.right(), pill.y, plus.x - minus.right(), pill.h), val, th.text);
    ui.outline(pill, pill.h / 2, mb.hovered || pb.hovered);
    ui.tip(minus, "Less (Shift: in bigger steps)");
    ui.tip(plus, "More (Shift: in bigger steps)");
    if mb.clicked {
        -1.0
    } else if pb.clicked {
        1.0
    } else {
        0.0
    }
}

/// A row of colour swatches (with "none" first when `none`); Some(colour) when one is clicked.
/// Sets a tick box's mark from `t` on (replacing a change at that moment;
/// a change to what it shows already is dropped).
fn set_mark(marks: &mut Vec<(f64, u8)>, t: f64, m: u8) {
    marks.retain(|x| (x.0 - t).abs() > 1.0 / 120.0);
    marks.push((t, m));
    marks.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut prev = 0u8;
    marks.retain(|x| {
        let keep = x.1 != prev;
        prev = x.1;
        keep
    });
}

fn swatches(ui: &mut Ui, r: Rect, key: &str, cur: u32, none: bool) -> Option<u32> {
    let th = ui.th;
    let s = ui.s();
    let sw = (r.h - 6 * s).max(10 * s);
    let mut x = r.x;
    let mut out = None;
    let opts: Vec<u32> = if none { std::iter::once(0).chain(COLOURS.iter().copied()).collect() } else { COLOURS.to_vec() };
    for (i, c) in opts.iter().enumerate() {
        if x + sw > r.right() {
            break;
        }
        let br = Rect::new(x, r.y + 3 * s, sw, sw);
        let b = ui.behave(id_n(key, i), br);
        if *c == 0 {
            ui.c.fill_round_rect(br, 3 * s, th.button);
            ui.c.line(br.x + 2 * s, br.bottom() - 2 * s, br.right() - 2 * s, br.y + 2 * s, s.max(1), th.warn_text);
        } else {
            ui.c.fill_round_rect(br, 3 * s, *c);
        }
        if (cur | if cur == 0 { 0 } else { 0xFF00_0000 }) == *c {
            ui.c.stroke_rect(br.shrink(-2 * s), 2 * s, th.accent);
        } else if b.hovered {
            ui.c.stroke_rect(br.shrink(-s), 1, th.text);
        }
        if b.clicked {
            out = Some(*c);
        }
        x += sw + 4 * s;
    }
    out
}

/// A design's little picture: `w` x `h` on a dark ground, at the moment all of it is in view.
fn thumb_pixels(d: &Design, w: i32, h: i32) -> Vec<u32> {
    let mut px: Vec<u32> = (0..w * h)
        .map(|i| {
            let k = (i / w) as u32 * 24 / h.max(1) as u32;
            rgb(26 + k as u8 / 2, 29 + k as u8 / 2, 38 + k as u8)
        })
        .collect();
    let t = d.shows_at();
    for p in design::render(d, t, w, h) {
        for y in 0..p.h {
            let dy = p.y + y;
            if dy < 0 || dy >= h {
                continue;
            }
            for x in 0..p.w {
                let dx = p.x + x;
                if dx < 0 || dx >= w {
                    continue;
                }
                let c = p.px[(y * p.w + x) as usize];
                let a = c >> 24;
                if a == 0 {
                    continue;
                }
                let o = &mut px[(dy * w + dx) as usize];
                let mix = |sh: u32| ((((c >> sh) & 255) * a + ((*o >> sh) & 255) * (255 - a)) / 255) << sh;
                *o = 0xFF00_0000 | mix(16) | mix(8) | mix(0);
            }
        }
    }
    px
}

/// A small picture of what a layer is: T for text, a box, a picture (hills).
fn kind_glyph(ui: &mut Ui, r: Rect, c: &Content, col: u32) {
    let s = ui.s();
    match c {
        Content::Text { .. } => {
            ui.c.hline(r.x + s, r.right() - s, r.y + s, 2 * s, col);
            ui.c.vline(r.cx() - s / 2, r.y + s, r.bottom() - s, 2 * s, col);
        }
        Content::Shape { .. } => {
            ui.c.stroke_rect(r.shrink(s), s.max(1), col);
            ui.c.fill_rect(r.shrink(3 * s), with_alpha(col, 90));
        }
        Content::Check { .. } => {
            ui.c.stroke_rect(r.shrink(s), s.max(1), col);
            let (x0, y0, w) = (r.x as f32, r.y as f32, r.w as f32);
            let p = |u: f32, v: f32| ((x0 + u * w) as i32, (y0 + v * w) as i32);
            let (a, b, c) = (p(0.25, 0.52), p(0.43, 0.72), p(0.78, 0.3));
            ui.c.line(a.0, a.1, b.0, b.1, s.max(1) + 1, col);
            ui.c.line(b.0, b.1, c.0, c.1, s.max(1) + 1, col);
        }
        Content::Picture { .. } => {
            ui.c.stroke_rect(r.shrink(s), 1, col);
            let b = r.bottom() - 2 * s;
            ui.c.fill_triangle([(r.x + 2 * s, b), (r.x + r.w * 2 / 5, r.y + r.h * 2 / 5), (r.x + r.w * 3 / 5, b)], col);
            ui.c.fill_triangle([(r.x + r.w * 2 / 5, b), (r.x + r.w * 7 / 10, r.y + r.h / 2), (r.right() - 2 * s, b)], with_alpha(col, 160));
        }
    }
}

/// An alignment button: lines drawn the way it lines them up (0 left, 1
/// centre, 2 right, 3 justified); true when clicked.
fn align_chip(ui: &mut Ui, wid: u64, r: Rect, kind: u8, on: bool) -> bool {
    let b = ui.behave(wid, r);
    let col = ui.chip_face(r, r.h / 2, on, b.hovered);
    let s = ui.s();
    let gw = (r.w - 12 * s).min(16 * s);
    let g = Rect::new(r.cx() - gw / 2, r.cy() - 5 * s, gw, 11 * s);
    for (k, frac) in [10, 7, 10, 6].iter().enumerate() {
        let w = if kind == 3 && k < 3 { gw } else { gw * frac / 10 };
        let x = match kind {
            1 => g.x + (gw - w) / 2,
            2 => g.right() - w,
            _ => g.x,
        };
        ui.c.fill_rect(Rect::new(x, g.y + k as i32 * 3 * s, w, s.max(1)), col);
    }
    b.clicked
}

/// The selected lines' (or words') own alignment and shift; the next row's y.
fn line_format(ui: &mut Ui, r: Rect, mut y: i32, lw: i32, field: &TextField, lines: &mut Vec<(u8, f32)>, spans: &mut Vec<design::Span>) -> i32 {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let chars: Vec<char> = field.text.chars().collect();
    let line_at = |pos: usize| chars[..pos.min(chars.len())].iter().filter(|c| **c == '\n').count();
    let (a, b) = field.selection().unwrap_or((field.caret, field.caret));
    // (Held inside the words: the caret and the layer's word ranges can be a
    // step behind a text that just changed; a range past its end never slices.)
    let n_chars = chars.len();
    let (a, b) = (a.min(n_chars), b.min(n_chars).max(a.min(n_chars)));
    spans.retain(|sp| sp.a < sp.b && sp.b <= n_chars);
    let (la, lb) = (line_at(a), line_at(b));
    let n_lines = chars.iter().filter(|c| **c == '\n').count() + 1;
    if lines.len() < n_lines {
        lines.resize(n_lines, (3, 0.0));
    }
    lines.truncate(n_lines);
    // Part of one line selected (or the caret in words placed on their own):
    // the buttons work on those words instead.
    let line_start = chars[..a].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let line_end = chars[a..].iter().position(|c| *c == '\n').map_or(chars.len(), |i| a + i);
    let partial = a < b && la == lb && (a > line_start || b < line_end);
    let in_span = if a == b { spans.iter().position(|sp| a > sp.a && a < sp.b) } else { None };
    let words: Option<(usize, usize)> = if partial { Some((a, b)) } else { in_span.map(|i| (spans[i].a, spans[i].b)) };
    let which = match words {
        Some((wa, wb)) => {
            let w: String = chars[wa..wb].iter().collect();
            let w = if w.chars().count() > 7 { format!("{}...", w.chars().take(6).collect::<String>()) } else { w };
            format!("\"{w}\"")
        }
        None if la == lb => format!("Line {}", la + 1),
        None => format!("Lines {}-{}", la + 1, lb + 1),
    };
    let lr = Rect::new(r.x, y, lw - 4 * s, rh);
    ui.c.push_clip(lr);
    ui.text_left(lr, &which, if words.is_some() { th.accent_hover } else { th.text_dim });
    ui.c.pop_clip();
    ui.tip(lr, "These settings are for the line the caret is on (or the lines or words selected in the box above)");
    let cur_span = words.and_then(|(wa, wb)| spans.iter().find(|sp| sp.a == wa && sp.b == wb).copied());
    let cur = match words {
        Some(_) => cur_span.map_or((3, 0.0), |sp| (sp.align, sp.shift)),
        None => lines.get(la).copied().unwrap_or((3, 0.0)),
    };
    let mut x = r.x + lw;
    let aw = rh + 8 * s;
    // Alignment (lines can be justified; words can't), then shift and back to normal.
    let n_align = if words.is_some() { 3 } else { 4 };
    let mut act: Option<usize> = None;
    for k in 0..n_align {
        let cr = Rect::new(x, y, aw, rh);
        let tip = match (words.is_some(), k) {
            (true, 0) => "These words at the left edge of the text on their line",
            (true, 1) => "These words in the middle of the text on their line",
            (true, _) => "These words at the right edge of the text on their line",
            (false, 0) => "These lines on the left",
            (false, 1) => "These lines centred",
            (false, 2) => "These lines on the right",
            _ => "These lines justified (spread to the full width; not the text's last line)",
        };
        ui.tip(cr, tip);
        let stored = if words.is_none() && k == 3 { 4 } else { k as u8 };
        if align_chip(ui, id_n("ds-lfmt", k), cr, k as u8, cur.0 == stored) {
            act = Some(k);
        }
        x += aw + 3 * s;
    }
    y += rh + 4 * s;
    let mut x = r.x + lw;
    for (k, label, tip) in [(4usize, "< Move", "Shift them left (a quarter letter a click)"), (5, "Move >", "Shift them right"), (6, "Normal", "Back to the text's own alignment, no shift")] {
        let w = chip_w(ui, label);
        let cr = Rect::new(x, y, w, rh);
        ui.tip(cr, tip);
        if chip(ui, id_n("ds-lfmt", k), cr, label, false) {
            act = Some(k);
        }
        x += w + 4 * s;
    }
    if cur.1 != 0.0 {
        let t = format!("{:+.2}", cur.1);
        let tr = Rect::new(x, y, r.right() - x, rh);
        if ui.measure(&t) <= tr.w {
            ui.text_left(tr, &t, th.text_faint);
        }
    }
    y += rh + 6 * s;
    let Some(k) = act else { return y };
    if let Some((wa, wb)) = words {
        // These words get (or change) their own span; overlapping ones go.
        let mut sp = cur_span.unwrap_or(design::Span { a: wa, b: wb, align: 3, shift: 0.0 });
        spans.retain(|o| o.b <= wa || o.a >= wb);
        match k {
            0..=2 => sp.align = k as u8,
            4 => sp.shift = ((sp.shift - 0.25) * 4.0).round() / 4.0,
            5 => sp.shift = ((sp.shift + 0.25) * 4.0).round() / 4.0,
            _ => sp = design::Span { align: 3, shift: 0.0, ..sp },
        }
        if sp.align < 3 || sp.shift != 0.0 {
            spans.push(sp);
            spans.sort_by_key(|o| o.a);
        }
        return y;
    }
    for l in lines.iter_mut().take(lb + 1).skip(la) {
        match k {
            0..=2 => l.0 = k as u8,
            3 => l.0 = 4,
            4 => l.1 = ((l.1 - 0.25) * 4.0).round() / 4.0,
            5 => l.1 = ((l.1 + 0.25) * 4.0).round() / 4.0,
            _ => *l = (3, 0.0),
        }
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ctrl+drag a keyframe: the copy keeps the original's values, lands in
    /// time order wherever it's dragged, never on another keyframe, and the
    /// original stays.
    #[test]
    fn ctrl_drag_copies_a_keyframe() {
        let base = design::Key { t: 0.0, ..design::builtin_presets()[0].layers[0].keys[0] };
        let mut keys = vec![design::Key { t: 0.0, x: 0.1, ..base }, design::Key { t: 1.0, x: 0.5, ..base }, design::Key { t: 2.0, x: 0.9, ..base }];
        // Copy key 0 to 1.5 s: between the 1 s and 2 s keys, with key 0's values.
        let (at, t) = place_copy(&mut keys, 0, None, 1.5, true, 3.0);
        assert_eq!((at, t), (2, 1.5));
        assert_eq!(keys.len(), 4);
        assert_eq!(keys[2].x, 0.1, "the copy has the original's values");
        assert_eq!(keys[0].t, 0.0, "the original stays");
        // Dragged on past the 2 s key: it moves (still one copy), in order.
        let (at, _) = place_copy(&mut keys, 0, Some(at), 2.5, true, 3.0);
        assert_eq!((keys.len(), at), (4, 3));
        assert!(keys.windows(2).all(|w| w[0].t < w[1].t));
        // Dropped onto the 1 s key: nudged off it.
        let (at, t) = place_copy(&mut keys, 0, Some(at), 1.0, false, 3.0);
        assert!((t - (1.0 - 1.0 / 60.0)).abs() < 1e-9 && keys[at].t == t);
        assert!(keys.windows(2).all(|w| w[0].t < w[1].t));
    }

    /// Frames of the designer filling a 1400 x 900 window, with this input.
    struct Bench {
        d: Designer,
        st: crate::ui::UiState,
        inp: crate::ui::Input,
    }
    impl Bench {
        fn new(layers: usize) -> Bench {
            let mut design = design::builtin_presets()[0].clone();
            design.layers.truncate(1);
            while design.layers.len() < layers {
                let mut l = design.layers[0].clone();
                l.name = format!("L{}", design.layers.len());
                design.layers.push(l);
            }
            // Every layer in the middle of the frame, at rest.
            for l in &mut design.layers {
                l.keys = vec![design::Key { t: 0.0, x: 0.5, y: 0.5, ..design::Key::default() }];
            }
            let mut d = Designer::new(None, design);
            d.detached = true;
            let mut b = Bench { d, st: Default::default(), inp: Default::default() };
            b.inp.inside = true;
            b.frame();
            b
        }
        fn frame(&mut self) -> DesignerUi {
            let mut c = crate::gfx::Canvas::new(1400, 900);
            let r;
            {
                let mut ui = Ui { c: &mut c, inp: &self.inp, st: &mut self.st, th: &crate::ui::theme::DARK, m: crate::ui::Metrics::new(1), blocked: false };
                r = self.d.draw(&mut ui);
                if self.inp.released[0] {
                    ui.st.active = 0;
                }
            }
            self.inp.end_frame();
            r
        }
        fn mid(&self) -> (i32, i32) {
            (self.d.frame_rect.cx(), self.d.frame_rect.cy())
        }
        fn press(&mut self, x: i32, y: i32, shift: bool) -> DesignerUi {
            self.inp.mx = x;
            self.inp.my = y;
            self.inp.mods.shift = shift;
            self.inp.pressed[0] = true;
            self.inp.down[0] = true;
            self.frame()
        }
        fn move_to(&mut self, x: i32, y: i32, shift: bool) {
            self.inp.mx = x;
            self.inp.my = y;
            self.inp.mods.shift = shift;
            self.frame();
        }
        fn release(&mut self) -> DesignerUi {
            self.inp.down[0] = false;
            self.inp.released[0] = true;
            self.frame()
        }
        fn key0(&self, i: usize) -> design::Key {
            self.d.design.layers[i].keys[0]
        }
    }

    /// Deleting a custom title asks in the designer itself (in its own window
    /// the app's question was hidden behind it, so nothing was deleted):
    /// Delete gives it to the app to delete, and nothing else reacts meanwhile.
    #[test]
    fn deleting_a_custom_title_asks_in_the_designer() {
        let mut b = Bench::new(1);
        let p = std::path::PathBuf::from("mine.tietitle");
        b.d.ask_delete(p.clone());
        crate::ui::audit::start();
        b.frame();
        let (widgets, _) = crate::ui::audit::take();
        let del = widgets.iter().find(|w| w.id == id_n("ask-btn", 0)).expect("the Delete button").r;
        let mut got = vec![b.press(del.cx(), del.cy(), false)];
        got.push(b.release());
        assert!(got.iter().any(|r| matches!(r, DesignerUi::Delete(q) if *q == p)), "Delete deletes it");
        assert!(b.d.asking.is_none());
        // Cancel: nothing deleted.
        b.d.ask_delete(p);
        crate::ui::audit::start();
        b.frame();
        let (widgets, _) = crate::ui::audit::take();
        let cancel = widgets.iter().find(|w| w.id == id_n("ask-btn", 1)).expect("Cancel").r;
        let mut got = vec![b.press(cancel.cx(), cancel.cy(), false)];
        got.push(b.release());
        assert!(!got.iter().any(|r| matches!(r, DesignerUi::Delete(_))));
        assert!(b.d.asking.is_none());
    }

    /// Undo / redo in the designer: a whole drag is one step.
    #[test]
    fn undo_and_redo_steps() {
        let mut b = Bench::new(1);
        let (x, y) = b.mid();
        let x0 = b.key0(0).x;
        b.press(x, y, false);
        for k in 1..=5 {
            b.move_to(x + k * 8, y, false);
        }
        b.release();
        let moved = b.key0(0).x;
        assert!(moved > x0 + 0.01, "dragged: {x0} -> {moved}");
        b.d.undo_step();
        assert!((b.key0(0).x - x0).abs() < 1e-6, "one undo takes the whole drag back");
        b.d.redo_step();
        assert!((b.key0(0).x - moved).abs() < 1e-6, "redo puts it back");
        b.d.undo_step();
        b.d.undo_step(); // nothing more to undo: stays
        assert!((b.key0(0).x - x0).abs() < 1e-6);
    }

    /// Held still for a second on stacked layers: a list of them (front first),
    /// and nothing moves; picking one selects it, and it stays the one dragged
    /// inside its box even though another layer is in front.
    #[test]
    fn holding_still_lists_the_layers_under_the_mouse() {
        let mut b = Bench::new(3);
        let (x, y) = b.mid();
        b.d.chosen = false;
        b.press(x, y, false);
        assert_eq!(b.d.sel, 2, "nothing selected: the front layer");
        // A second later, still held and not moved.
        if let Some(p) = b.d.press.as_mut() {
            p.0 -= std::time::Duration::from_millis(1100);
        }
        b.move_to(x + 1, y, false);
        let list = b.d.pick_menu.as_ref().map(|m| m.2.clone()).expect("the list of layers under the mouse");
        assert_eq!(list, vec![2, 1, 0]);
        assert!((b.key0(2).x - 0.5).abs() < 1e-6, "nothing moved");
        b.release();
        // Picking the back layer (as the list would) selects it ...
        b.d.pick_menu = None;
        b.d.sel = 0;
        b.d.chosen = true;
        // ... and a drag inside its box moves it, not the one in front.
        b.press(x, y, false);
        b.move_to(x + 40, y, false);
        b.release();
        assert!(b.key0(0).x > 0.51 && (b.key0(2).x - 0.5).abs() < 1e-6, "the selected layer moved: {} / front {}", b.key0(0).x, b.key0(2).x);
    }

    /// A hold within the jitter allowance moves nothing; after a second the list
    /// opens and stays open after the release; a pick closes it; the next hold
    /// opens it again; moving past the allowance while held closes it and moves
    /// the selected layer.
    #[test]
    fn hold_to_pick_is_reliable() {
        let mut b = Bench::new(3);
        b.d.chosen = false;
        let (x, y) = b.mid();
        for round in 0..2 {
            b.press(x, y, false);
            // A hand's jitter: nothing moves.
            b.move_to(x + 3, y - 2, false);
            b.move_to(x - 2, y + 3, false);
            assert!((b.key0(2).x - 0.5).abs() < 1e-6, "round {round}: jitter moved nothing");
            if let Some(p) = b.d.press.as_mut() {
                p.0 -= std::time::Duration::from_millis(1100);
            }
            b.move_to(x + 1, y, false);
            assert!(b.d.pick_menu.is_some(), "round {round}: the list opened");
            b.release();
            assert!(b.d.pick_menu.is_some(), "round {round}: still open after the release");
            b.frame();
            // Picking (as a click on its row does) closes it.
            b.d.sel = 0;
            b.d.pick_menu = None;
            b.d.chosen = round == 1;
        }
        // Held past the allowance after the list opened: it closes and the layer moves.
        b.d.chosen = true;
        b.d.sel = 0;
        b.press(x, y, false);
        if let Some(p) = b.d.press.as_mut() {
            p.0 -= std::time::Duration::from_millis(1100);
        }
        b.move_to(x + 1, y, false);
        assert!(b.d.pick_menu.is_some());
        b.move_to(x + 40, y, false);
        assert!(b.d.pick_menu.is_none(), "moving closed the list");
        b.release();
        assert!(b.key0(0).x > 0.51, "the selected layer moved: {}", b.key0(0).x);
    }

    /// The body only moves (Shift too); the centre handle with Shift turns the
    /// layer about its centre in steps (30 degrees near the centre).
    #[test]
    fn body_moves_and_centre_handle_turns() {
        let mut b = Bench::new(1);
        b.d.chosen = true;
        let (x, y) = b.mid();
        // Body, Shift held: a move, no resizing.
        let f = b.d.frame_rect;
        let p = design::render_layer(&b.d.design.layers[0], 0.0, f.w, f.h).unwrap();
        let (bx, by) = (f.x + p.x + p.w / 4, f.y + p.y + p.h / 2);
        b.press(bx, by, true);
        b.move_to(bx + 40, by, true);
        b.release();
        let k = b.key0(0);
        assert!(k.x > 0.51 && (k.sx - 1.0).abs() < 1e-6, "moved, not resized: {} / {}", k.x, k.sx);
        // The centre handle with Shift, near the centre: turned in 30 degree steps.
        let c = (f.x + (k.x * f.w as f32) as i32, f.y + (k.y * f.h as f32) as i32);
        b.press(c.0, c.1, true);
        b.move_to(c.0 + 25, c.1 + 2, true);
        b.move_to(c.0 + 2, c.1 + 25, true);
        b.release();
        let r = b.key0(0).rot;
        assert!((r % 30.0).abs() < 1e-3 && r.abs() > 1.0, "turned in 30 degree steps: {r}");
        let _ = (x, y);
    }

    /// Outer handle of a text: it grows in proportion about its centre when
    /// nothing is anchored (the centre stays).
    #[test]
    fn outer_handle_resizes_in_proportion() {
        let mut b = Bench::new(1);
        b.d.chosen = true;
        // Off the frame's anchor points: a little away from the middle.
        b.d.design.layers[0].keys[0].x = 0.45;
        b.d.design.layers[0].keys[0].y = 0.43;
        b.frame();
        let f = b.d.frame_rect;
        // (The handles sit on the layer's own box: its letters, not their glow.)
        let c = design::render_all(&b.d.design, 0.0, f.w, f.h)[0].as_ref().unwrap().1;
        let (hx, hy) = (f.x + (c[0] + c[2]) as i32, f.y + (c[1] + c[3] / 2.0) as i32);
        b.press(hx, hy, false);
        b.move_to(hx + 50, hy, false);
        b.release();
        let k = b.key0(0);
        assert!(k.sx > 1.1 && (k.sx - k.sy).abs() < 1e-4, "in proportion: {} x {}", k.sx, k.sy);
        assert!((k.x - 0.45).abs() < 0.01, "the centre stays: {}", k.x);
    }

    /// The crash of 2026-12-02: a layer's word range reaching past its text
    /// (here letter 7 of a one-letter text) with the caret inside it no longer
    /// slices out of range; the stale range is dropped.
    #[test]
    fn stale_word_ranges_never_slice_out_of_range() {
        let mut b = Bench::new(1);
        b.d.sel = 0;
        b.d.chosen = true;
        if let Content::Text { text, spans, .. } = &mut b.d.design.layers[0].content {
            *text = "X".into();
            *spans = vec![design::Span { a: 0, b: 7, align: 0, shift: 0.0 }];
        }
        b.d.text.set("X");
        b.d.text.caret = 1;
        b.frame();
        if let Content::Text { spans, .. } = &b.d.design.layers[0].content {
            assert!(spans.iter().all(|sp| sp.b <= 1), "the stale range went");
        }
    }

    /// Put back on the frame, a layer stays where it was (its keys become the
    /// place it had); put inside a box, it goes into the nearest box behind it.
    #[test]
    fn placing_a_layer_keeps_it_where_it_is() {
        let mut d = Designer::new(None, design::name_card());
        d.detached = true;
        let centre = |d: &Designer, t: f64| {
            let (p, _) = design::render_all(&d.design, t, 1920, 1080).swap_remove(2).unwrap();
            (p.x + p.w / 2, p.y + p.h / 2)
        };
        // (At rest, and sliding in with the card: it keeps the card's move.)
        let before = [centre(&d, 2.0), centre(&d, 0.3)];
        d.set_placement(2, 0);
        assert!(d.design.layers[2].anchor.is_none());
        let after = [centre(&d, 2.0), centre(&d, 0.3)];
        for (b, a) in before.iter().zip(&after) {
            assert!((b.0 - a.0).abs() <= 3 && (b.1 - a.1).abs() <= 3, "stayed: {before:?} {after:?}");
        }
        // At the top of the list now: nothing above it can hold it.
        d.set_placement(2, 1);
        assert!(d.design.layers[2].anchor.is_none() && d.note.take().is_some(), "refused, with a note");
        // Moved to the bottom of the list: it goes into the box above it, and
        // comes right after it (in front of the name, at the top of what it holds).
        let l = d.design.layers.remove(2);
        d.design.layers.insert(0, l);
        d.sel = 0;
        d.set_placement(0, 1);
        let a = d.design.layers[2].anchor.expect("placed again");
        assert!(a.to == d.design.layers[0].id && !a.outside && d.sel == 2, "inside the card: {a:?}");
        assert_eq!(d.design.list_order(), vec![0, 2, 1], "the card, then the role and the name under it");
        // Deleting the card leaves the name where it was.
        let name = design::render_all(&d.design, 2.0, 1920, 1080).swap_remove(1).unwrap().0;
        d.delete_layer(0);
        let back = design::render_all(&d.design, 2.0, 1920, 1080).swap_remove(0).unwrap().0;
        assert!((name.x - back.x).abs() <= 2 && (name.y - back.y).abs() <= 2, "the name stayed");
    }

    /// A box holding centred text, dragged to the frame's centre and held
    /// still: it stays put (it hooked onto its own text, which moves with it,
    /// and jumped up and down every frame). The text came after the box in the
    /// file: it is put right after it (in front of it, under it in the list).
    #[test]
    fn a_box_dragged_with_its_text_stays_put() {
        let src = "TIETITLE 1\nname=Bob\nlen=4\ntext=Text\nwords=Transition incoming\\nthis\nsize=0.12\ncolor=FFFFFFFF\nalign=1\nid=1\nanchor=2 1 in 0.005\nkey=0 0 0 1 1 linear 0 00000000 1 1\nshape=\nbox_size=0.6 0.16\nfill=D00A120E\nround=0.15\nid=2\nkey=0 0.43 0.47 1 1 linear 0 00000000 1 1\n";
        let design = Design::from_text(src).expect("reads");
        assert!(matches!(design.layers[0].content, Content::Shape { .. }) && design.layers[1].anchor.is_some(), "the box first");
        let mut d = Designer::new(None, design);
        d.detached = true;
        let mut b = Bench { d, st: Default::default(), inp: Default::default() };
        b.inp.inside = true;
        b.frame();
        b.d.sel = 0;
        b.d.chosen = true;
        b.frame();
        let f = b.d.frame_rect;
        let (bx, by) = (f.x + (0.43 * f.w as f32) as i32, f.y + (0.47 * f.h as f32) as i32);
        b.press(bx - 40, by + 5, false);
        // To about the centre (within hooking range), in steps, then held still.
        let (tx, ty) = (f.cx() - 40 + 3, f.cy() + 5 + 2);
        for k in 1..=6 {
            b.move_to(bx - 40 + (tx - bx + 40) * k / 6, by + 5 + (ty - by - 5) * k / 6, false);
        }
        let mut seen = Vec::new();
        for _ in 0..6 {
            b.move_to(tx, ty, false);
            seen.push((b.key0(0).x, b.key0(0).y));
        }
        b.release();
        assert!(seen.windows(2).all(|w| w[0] == w[1]), "held still, it stays put: {seen:?}");
        assert!((seen[0].0 - 0.5).abs() < 0.002 && (seen[0].1 - 0.5).abs() < 0.002, "hooked onto the centre: {seen:?}");
    }

    /// Picking Tick / Cross / Empty at the playhead: a change from there on;
    /// one where it changes nothing is left out.
    #[test]
    fn tick_box_changes_are_set_at_the_playhead() {
        let mut m = Vec::new();
        set_mark(&mut m, 1.0, 2);
        set_mark(&mut m, 2.0, 1);
        assert_eq!(m, vec![(1.0, 2), (2.0, 1)]);
        set_mark(&mut m, 2.0, 2);
        assert_eq!(m, vec![(1.0, 2)], "the same as before it: dropped");
        set_mark(&mut m, 0.5, 0);
        assert_eq!(m, vec![(1.0, 2)], "empty at the start changes nothing");
        set_mark(&mut m, 1.0, 0);
        assert!(m.is_empty());
    }

    /// The + Text button adds a layer and leaves the text already there exactly as it was
    /// (it was overwritten with "New text": the panel edited the old last layer
    /// with the new layer's words).
    #[test]
    fn adding_text_keeps_the_text_already_there() {
        let mut b = Bench::new(1);
        b.d.sel = 0;
        b.d.chosen = true;
        let original = "Transition incoming\nthis\nLeft Right".to_string();
        if let Content::Text { text, .. } = &mut b.d.design.layers[0].content {
            *text = original.clone();
        }
        b.d.load_text();
        // Where + Text is (from a recorded frame), then a click on it.
        crate::ui::audit::start();
        b.frame();
        let (widgets, _) = crate::ui::audit::take();
        let add = widgets.iter().find(|w| w.id == id_n("ds-add", 0)).expect("+ Text").r;
        b.press(add.cx(), add.cy(), false);
        b.release();
        b.frame();
        assert_eq!(b.d.design.layers.len(), 2, "a layer added");
        assert!(matches!(&b.d.design.layers[0].content, Content::Text { text, .. } if *text == original), "the first text is untouched: {:?}", b.d.layer_label(0));
        assert!(matches!(&b.d.design.layers[1].content, Content::Text { text, .. } if text == "New text"));
        assert_eq!(b.d.sel, 1);
    }

    /// A new text layer doesn't land exactly over one already there.
    #[test]
    fn new_text_lands_clear_of_the_others() {
        let mut b = Bench::new(1);
        b.d.add_text();
        b.d.add_text();
        let pos: Vec<(f32, f32)> = b.d.design.layers.iter().map(|l| (l.keys[0].x, l.keys[0].y)).collect();
        for i in 0..pos.len() {
            for j in 0..i {
                assert!((pos[i].1 - pos[j].1).abs() > 0.05, "layers {j} and {i} stacked: {pos:?}");
            }
        }
    }

    /// Text resizes in proportion (never stretched), whichever handle is held.
    #[test]
    fn text_keeps_its_proportions() {
        let mut b = Bench::new(1);
        b.d.chosen = true;
        let f = b.d.frame_rect;
        let (x, y) = b.mid();
        // The right edge's handle: a side handle, Shift held.
        let p = b.d.design.layers[0].clone();
        let _ = p;
        let c = design::render_all(&b.d.design, 0.0, f.w, f.h)[0].as_ref().unwrap().1;
        let hx = f.x + (c[0] + c[2]) as i32;
        b.press(hx, y, true);
        b.move_to(hx + 60, y, true);
        b.release();
        let k = b.key0(0);
        assert!(k.sx > 1.1 && (k.sx - k.sy).abs() < 1e-4, "bigger in proportion: {} x {}", k.sx, k.sy);
        let _ = x;
    }

    /// Clicking empty stage selects nothing (the panel offers adding instead);
    /// the layer list's grip moves a layer to another level.
    #[test]
    fn nothing_selected_and_reordering() {
        let mut b = Bench::new(3);
        let f = b.d.frame_rect;
        b.press(f.x + 4, f.y + 4, false);
        b.release();
        assert!(!b.d.chosen, "empty stage: nothing selected");
        // The back layer's grip dragged above the list's first row: in front now.
        let back = b.d.design.layers[0].name.clone();
        b.d.layer_drag = Some(0);
        b.inp.down[0] = true;
        b.move_to(1300, 0, false); // (the row comes from the height)
        b.release();
        assert_eq!(b.d.design.layers[2].name, back, "moved to the front");
        assert_eq!(b.d.design.layers.len(), 3);
    }

    #[test]
    fn handles_and_hooks() {
        let b = (10.0, 20.0, 100.0, 40.0);
        let p = handle_points(b);
        assert_eq!((p[0], p[4], p[8]), ((10.0, 20.0), (110.0, 60.0), (60.0, 40.0)));
        assert_eq!((opposite(0), opposite(1), opposite(3), opposite(8)), (4, 5, 7, 8));
        let hooks = hook_points(1920.0, 1080.0, &[b]);
        assert!(hooks.contains(&(960.0, 540.0)), "the centre of the frame");
        assert!(hooks.contains(&(960.0, 0.0)) && hooks.contains(&(0.0, 540.0)), "edge middles");
        assert!(hooks.iter().any(|h| h.0 < 0.0 && h.1 < 0.0), "just outside the frame");
        // On the title-safe line: 5% of the width in at the sides, of the height at the top.
        assert!(hooks.contains(&(96.0, 54.0)) && hooks.contains(&(1824.0, 1026.0)), "the safe area's corners");
        assert!(hooks.contains(&(110.0, 60.0)), "another layer's handle");
        // A point 5 px from the centre hooks on; 50 px away it doesn't.
        let (d, h) = hook(&[(955.0, 543.0)], &hooks, 8.0).unwrap();
        assert_eq!((d, h), ((5.0, -3.0), (960.0, 540.0)));
        assert!(hook(&[(900.0, 500.0)], &hooks, 8.0).is_none());
    }
}
