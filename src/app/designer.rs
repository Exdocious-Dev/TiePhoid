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
    font_list: bool,
    font_scroll: i32,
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
}

/// A drag on the stage: mouse and layer state at the press.
#[derive(Clone, Copy)]
struct StageDrag {
    mx: i32,
    my: i32,
    x0: f32,
    y0: f32,
    s0: f32,
    /// The handle held (see `handle_points`), or None: the layer's body.
    handle: Option<usize>,
    /// Shift at the press on a handle: scaling instead of moving.
    scaling: bool,
    /// The layer's box at the press (frame pixels: x, y, w, h).
    rect0: (f32, f32, f32, f32),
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
fn hook_points(fw: f32, fh: f32, others: &[(f32, f32, f32, f32)]) -> Vec<(f32, f32)> {
    let mut v = Vec::new();
    let m = fw.min(fh) * 0.05;
    for r in [(0.0, 0.0, fw, fh), (-m, -m, fw + 2.0 * m, fh + 2.0 * m), (m, m, fw - 2.0 * m, fh - 2.0 * m)] {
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
            font_list: false,
            font_scroll: 0,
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
        };
        d.name.set(&d.design.name);
        d.load_text();
        d
    }

    pub fn typing(&self) -> bool {
        self.text.focused || self.name.focused
    }

    pub fn is_playing(&self) -> bool {
        self.playing.is_some()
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
        if let Some(Content::Text { text, .. }) = self.design.layers.get(self.sel).map(|l| &l.content) {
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
        l.content = Content::Picture { path: path.to_string(), size: 0.3 };
        self.design.layers.push(l);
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
        // The colour wheel is on top: under it, nothing else takes the mouse.
        let was_blocked = ui.blocked;
        self.outer_blocked = was_blocked;
        if self.wheel.is_some() && (self.wheel_rect.contains(ui.inp.mx, ui.inp.my) || self.wheel_grab != 0) {
            ui.blocked = true;
        }
        // One of its own menus open: it takes every click, nothing under it reacts.
        if self.sound_dd.is_some() || self.sound_menu.is_some() {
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
        if ui.button(id("ds-x"), Rect::new(b.right() - 32 * s, b.y + 6 * s, 24 * s, 22 * s), "x") {
            res = DesignerUi::Close;
        }
        let body = Rect::new(b.x + 10 * s, b.y + 34 * s, b.w - 20 * s, b.h - 44 * s);
        let left = Rect::new(body.x, body.y, 190 * s, body.h);
        let right = Rect::new(body.right() - 290 * s, body.y, 290 * s, body.h);
        // The frame is a third of the window each way; the stage around it has room
        // for layers waiting off-screen; the keyframe timeline gets the rest.
        let mid_w = right.x - left.right() - 20 * s;
        let fh0 = (b.h / 3).min((b.w / 3) * 9 / 16).min(mid_w * 9 / 16);
        let min_strip = 7 * rh + 46 * s;
        let stage_h = (fh0 * 7 / 4).min(body.h - min_strip - 8 * s).max(80 * s);
        let mid = Rect::new(left.right() + 10 * s, body.y, mid_w, stage_h);
        let strip = Rect::new(mid.x, mid.bottom() + 8 * s, mid.w, body.bottom() - mid.bottom() - 8 * s);

        // ---- presets
        let mut yy = left.y;
        ui.text_left(Rect::new(left.x, yy, left.w, rh), "Presets", th.text_dim);
        yy += rh;
        let mut builtin = design::template_presets();
        builtin.extend(design::builtin_presets());
        let saved = design::saved_presets();
        let mut load: Option<Design> = None;
        let mut del: Option<std::path::PathBuf> = None;
        let list = Rect::new(left.x, yy, left.w, left.bottom() - yy - 3 * rh - 16 * s);
        ui.c.fill_rect(list, th.panel_alt);
        ui.c.push_clip(list);
        let mut ly = list.y + 2 * s;
        for (i, d) in builtin.iter().enumerate() {
            let r = Rect::new(list.x, ly, list.w, rh);
            if list_row(ui, id_n("ds-pre", i), r, &d.name, false) {
                load = Some(d.clone());
            }
            ly += rh;
        }
        if !saved.is_empty() {
            ui.text_left(Rect::new(list.x + 6 * s, ly + 4 * s, list.w, rh), "Yours", th.text_faint);
            ly += rh + 4 * s;
        }
        for (i, (p, d)) in saved.iter().enumerate() {
            let r = Rect::new(list.x, ly, list.w - 26 * s, rh);
            if list_row(ui, id_n("ds-mine", i), r, &d.name, false) {
                load = Some(d.clone());
            }
            let xr = Rect::new(list.right() - 24 * s, ly + 2 * s, 20 * s, rh - 4 * s);
            ui.tip(xr, "Delete this preset");
            if ui.button(id_n("ds-mine-x", i), xr, "x") {
                del = Some(p.clone());
            }
            ly += rh;
        }
        ui.c.pop_clip();
        if let Some(d) = load {
            // A preset brings its look and animation; the length stays if editing a title.
            let len = self.design.len;
            self.design = d;
            if self.target.is_some() {
                self.design.len = len;
            }
            self.sel = 0;
            self.draft = None;
            self.name.set(&self.design.name);
            self.load_text();
        }
        if let Some(p) = del {
            let _ = std::fs::remove_file(&p);
            res = DesignerUi::Notify(format!("Deleted the preset {}", design::file_name(&p.to_string_lossy())));
        }
        let mut fy = list.bottom() + 8 * s;
        self.name.ui(ui, Rect::new(left.x, fy, left.w, rh), "Custom title name...");
        fy += rh + 4 * s;
        let save_r = Rect::new(left.x, fy, left.w, rh);
        ui.tip(save_r, if self.target.is_some() {
            "Also keep a copy as your own custom title (in Titles > Custom, for any project). The title on the timeline is changed either way, and changing the copy later never changes this one."
        } else {
            "Keep this as your own custom title (in Titles > Custom, for any project)"
        });
        let saved_clicked = if self.target.is_some() { ui.button(id("ds-save"), save_r, "Save as custom title") } else { ui.accent_button(id("ds-save"), save_r, "Save as custom title") };
        if saved_clicked {
            let name = if self.name.text.trim().is_empty() { "My title".to_string() } else { self.name.text.trim().to_string() };
            self.design.name = name.clone();
            res = DesignerUi::Notify(match design::save_preset(&self.design, &name) {
                Ok(_) => format!("Saved \"{name}\" as a custom title (Titles > Custom, in every project)"),
                Err(e) => format!("Could not save the custom title: {e}"),
            });
        }

        // ---- stage: the frame with half a frame of room each side
        ui.c.fill_rect(mid, rgb(14, 15, 19));
        let fw = (b.w / 3).min((mid.h * 4 / 7) * 16 / 9).min(mid.w * 3 / 4);
        let fh = fw * 9 / 16;
        let frame = Rect::new(mid.cx() - fw / 2, mid.cy() - fh / 2, fw, fh);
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
        let patches: Vec<(usize, design::Patch)> = shown.layers.iter().enumerate().filter_map(|(i, l)| design::render_layer(l, self.t, frame.w, frame.h).map(|p| (i, p))).collect();
        for (_, p) in &patches {
            ui.c.blit_argb_rect(frame.x + p.x, frame.y + p.y, p.w, p.h, &p.px);
        }
        // Outside the frame is dimmed; safe area and centre lines inside.
        let dim = with_alpha(0, 150);
        ui.c.fill_rect(Rect::new(mid.x, mid.y, mid.w, frame.y - mid.y), dim);
        ui.c.fill_rect(Rect::new(mid.x, frame.bottom(), mid.w, mid.bottom() - frame.bottom()), dim);
        ui.c.fill_rect(Rect::new(mid.x, frame.y, frame.x - mid.x, frame.h), dim);
        ui.c.fill_rect(Rect::new(frame.right(), frame.y, mid.right() - frame.right(), frame.h), dim);
        ui.c.stroke_rect(frame, 1, with_alpha(0xFF_FFFF, 140));
        let safe = Rect::new(frame.x + frame.w / 20, frame.y + frame.h / 20, frame.w * 9 / 10, frame.h * 9 / 10);
        ui.c.stroke_rect(safe, 1, with_alpha(0xFF_FFFF, 40));
        // The selected layer's box and handles; hook points (Alt shows them).
        let boxf = |p: &design::Patch| (p.x as f32, p.y as f32, p.w as f32, p.h as f32);
        let sel_box = patches.iter().find(|(i, _)| *i == self.sel).map(|(_, p)| boxf(p));
        let others: Vec<(f32, f32, f32, f32)> = patches.iter().filter(|(i, _)| *i != self.sel).map(|(_, p)| boxf(p)).collect();
        let hooks = hook_points(frame.w as f32, frame.h as f32, &others);
        let hs = (6 * s) as f32;
        let at = |p: (f32, f32)| (frame.x + p.0.round() as i32, frame.y + p.1.round() as i32);
        let handle_under = |mx: i32, my: i32| -> Option<usize> {
            let b = sel_box?;
            handle_points(b).iter().position(|p| {
                let (hx, hy) = at(*p);
                (mx - hx).abs() as f32 <= hs && (my - hy).abs() as f32 <= hs
            })
        };
        let hovered_handle = if ui.hover(mid) { handle_under(ui.inp.mx, ui.inp.my) } else { None };
        if let Some(b) = sel_box {
            ui.c.stroke_rect(Rect::new(frame.x + b.0 as i32, frame.y + b.1 as i32, b.2 as i32, b.3 as i32), 1, th.accent);
            for (i, p) in handle_points(b).iter().enumerate() {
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
        if sb.held && ui.inp.pressed[0] {
            let pick = match handle_under(ui.inp.mx, ui.inp.my) {
                Some(h) => Some((self.sel, Some(h))),
                None => patches.iter().rev().find(|(_, p)| Rect::new(frame.x + p.x, frame.y + p.y, p.w, p.h).contains(ui.inp.mx, ui.inp.my)).map(|(i, _)| (*i, None)),
            };
            if let Some((i, handle)) = pick {
                if i != self.sel {
                    self.sel = i;
                    self.draft = None;
                    self.load_text();
                }
                let k = shown.layers[i].state(self.t);
                let rect0 = patches.iter().find(|(j, _)| *j == i).map(|(_, p)| boxf(p)).unwrap_or_default();
                self.drag = Some(StageDrag { mx: ui.inp.mx, my: ui.inp.my, x0: k.x, y0: k.y, s0: k.scale, handle, scaling: handle.is_some() && ui.inp.mods.shift, rect0 });
            }
        }
        if !ui.inp.down[0] {
            self.drag = None;
        }
        let mut hooked: Option<(f32, f32)> = None;
        if let (true, Some(g)) = (sb.held, self.drag) {
            let (fw, fh) = (frame.w as f32, frame.h as f32);
            let (dx, dy) = ((ui.inp.mx - g.mx) as f32, (ui.inp.my - g.my) as f32);
            let range = (8 * s) as f32;
            let pts0 = handle_points(g.rect0);
            if g.scaling {
                // Scale from the opposite handle; the held point hooks on.
                let i = g.handle.unwrap_or(8);
                let a = pts0[opposite(i)];
                let p0 = pts0[i];
                let mut p = (p0.0 + dx, p0.1 + dy);
                if let Some((d, h)) = hook(&[p], &hooks, range) {
                    p = (p.0 + d.0, p.1 + d.1);
                    hooked = Some(h);
                }
                // The centre handle scales around the centre by distance.
                let f = if i == 8 {
                    let d0 = (g.rect0.2.max(1.0) + g.rect0.3.max(1.0)) / 4.0;
                    ((d0 + dx - dy) / d0).max(0.05)
                } else {
                    let (vx, vy) = (p0.0 - a.0, p0.1 - a.1);
                    let l2 = (vx * vx + vy * vy).max(1.0);
                    (((p.0 - a.0) * vx + (p.1 - a.1) * vy) / l2).max(0.05)
                };
                let c0 = (g.x0 * fw, g.y0 * fh);
                let anchor = if i == 8 { c0 } else { a };
                let (nx, ny) = ((anchor.0 + (c0.0 - anchor.0) * f) / fw, (anchor.1 + (c0.1 - anchor.1) * f) / fh);
                let ns = (g.s0 * f).clamp(0.05, 20.0);
                self.edit_key(|k| {
                    k.scale = ns;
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
        ui.tip(mid, "Drag a layer or a handle to move it; Shift+drag a handle to scale (from the opposite one). Points hook onto the frame, its centre, just outside it, the safe area and other layers when close; hold Alt to see them. Shift on the layer: the centre lines; Ctrl: straight across or up / down.");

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
        self.draw_wheel(ui);
        self.wheel_fresh = false;
        res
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
            if let Some(Content::Text { color, outline, boxed, .. }) = self.design.layers.get_mut(self.sel).map(|l| &mut l.content) {
                match ci {
                    0 => *color = c | 0xFF00_0000,
                    1 => *outline = c | 0xFF00_0000,
                    _ => *boxed = (c & 0xFF_FFFF) | if *boxed == 0 { 0xC800_0000 } else { *boxed & 0xFF00_0000 },
                }
            }
        }
        self.wheel_rect = b;
        // A click elsewhere closes it (not while dragging inside, nor the click that opened it).
        if ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my) && self.wheel_grab == 0 && !self.wheel_fresh {
            self.wheel = None;
        }
    }

    fn draw_layers(&mut self, ui: &mut Ui, r: Rect, res: &mut DesignerUi) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let area = Rect::new(r.x, r.y, r.w, r.h - rh - 8 * s);
        let step = if self.font_list { 0 } else { rh * 2 };
        let inner = ui.vscroll(id("ds-props-bar"), area, &mut self.prop_scroll, self.prop_total, step);
        // The settings keep clear of the scroll bar.
        let r = Rect::new(r.x, r.y, inner.w, r.h);
        ui.c.push_clip(area);
        let mut y = area.y - self.prop_scroll;
        ui.text_left(Rect::new(r.x, y, r.w, rh), "Layers (top is in front)", th.text_dim);
        y += rh;
        let n = self.design.layers.len();
        let mut pick = None;
        for i in (0..n).rev() {
            let l = &self.design.layers[i];
            let kind = if matches!(l.content, Content::Picture { .. }) { "Picture" } else { "Text" };
            let label = match &l.content {
                Content::Text { text, .. } => format!("{kind}: {}", text.lines().next().unwrap_or("")),
                Content::Picture { path, .. } => format!("{kind}: {}", design::file_name(path)),
            };
            if list_row(ui, id_n("ds-layer", i), Rect::new(r.x, y, r.w, rh), &label, i == self.sel) {
                pick = Some(i);
            }
            y += rh;
        }
        if let Some(i) = pick {
            self.sel = i;
            self.draft = None;
            self.load_text();
        }
        let bw = (r.w - 12 * s) / 4;
        let row = |k: i32| Rect::new(r.x + k * (bw + 4 * s), y + 2 * s, bw, rh);
        if ui.button(id("ds-add-text"), row(0), "+ Text") {
            let mut l = Layer::text("Text", "New text", 0.08, 0xFFFF_FFFF);
            if let Content::Text { shadow, .. } = &mut l.content {
                shadow.on = true;
            }
            self.design.layers.push(l);
            self.sel = self.design.layers.len() - 1;
            self.draft = None;
            self.load_text();
        }
        if ui.button(id("ds-add-pic"), row(1), "+ Picture") {
            *res = DesignerUi::PickPicture;
        }
        ui.tip(row(1), "A PNG or JPEG picture (logo, sticker, photo...); PNG transparency is kept");
        if ui.button(id("ds-up"), row(2), "Forward") && self.sel + 1 < n {
            self.design.layers.swap(self.sel, self.sel + 1);
            self.sel += 1;
        }
        if ui.button(id("ds-del"), row(3), "Delete") && n > 1 {
            self.design.layers.remove(self.sel);
            self.sel = self.sel.min(self.design.layers.len() - 1);
            self.draft = None;
            self.load_text();
        }
        y += rh + 10 * s;
        let sel = self.sel.min(n.saturating_sub(1));
        // Place, size, opacity (keyframed).
        let k = self.shown().layers.get(sel).map(|l| l.state(self.t)).unwrap_or_default();
        ui.c.hline(r.x, r.right(), y - 4 * s, 1, th.border);
        ui.text_left(Rect::new(r.x, y, r.w, rh), "At the playhead (keyframed)", th.text_dim);
        y += rh;
        for (key, label, val) in [(0, "Across", format!("{:.0}%", k.x * 100.0)), (1, "Up / down", format!("{:.0}%", k.y * 100.0)), (2, "Scale", format!("{:.0}%", k.scale * 100.0)), (3, "Opacity", format!("{:.0}%", k.opacity * 100.0)), (4, "Turn", format!("{:.0} deg", k.rot))] {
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
        // Keyframed letter colour ("none" = the layer's own colour below).
        if matches!(self.design.layers.get(sel).map(|l| &l.content), Some(Content::Text { .. })) {
            ui.text_left(Rect::new(r.x, y, 60 * s, rh), "Colour", th.text_dim);
            ui.tip(Rect::new(r.x, y, 60 * s, rh), "The letters' colour at the playhead, keyframed like place and size (it blends between keyframes). The crossed-out swatch: the layer's own colour.");
            if let Some(c) = swatches(ui, Rect::new(r.x + 60 * s, y, r.w - 60 * s, rh), "ds-keycol", k.color, true) {
                self.edit_key(|kk| kk.color = c);
            }
            y += rh + 2 * s;
        }
        y += 6 * s;
        ui.c.hline(r.x, r.right(), y - 4 * s, 1, th.border);
        // What the layer is.
        let mut changed_text = None;
        let mut want_fonts = false;
        let mut open_wheel: Option<(u8, u32, Rect)> = None;
        if let Some(l) = self.design.layers.get_mut(sel) {
            match &mut l.content {
                Content::Text { text, font, size, color, outline, outline_w, shadow, inner, boxed, bold, align, lines, spans } => {
                    ui.text_left(Rect::new(r.x, y, r.w, rh), "Text", th.text_dim);
                    y += rh;
                    // A box of several lines, like a word processor's (Enter: a new line).
                    let lines_h = 4 * (crate::gfx::font::line_height(s) + 2 * s) + 8 * s;
                    self.text.area(ui, Rect::new(r.x, y, r.w, lines_h), "Type the words... (Enter starts a new line)");
                    if self.text.text != *text {
                        changed_text = Some(self.text.text.clone());
                    }
                    y += lines_h + 4 * s;
                    // The selected lines (or the caret's): their own alignment and a shift sideways.
                    {
                        let chars: Vec<char> = self.text.text.chars().collect();
                        let line_at = |pos: usize| chars[..pos.min(chars.len())].iter().filter(|c| **c == '\n').count();
                        let (a, b) = self.text.selection().unwrap_or((self.text.caret, self.text.caret));
                        let (la, lb) = (line_at(a), line_at(b));
                        let n_lines = chars.iter().filter(|c| **c == '\n').count() + 1;
                        if lines.len() < n_lines {
                            lines.resize(n_lines, (3, 0.0));
                        }
                        lines.truncate(n_lines);
                        // Part of one line selected (or the caret in a word placed on its
                        // own): the buttons work on those words instead.
                        let line_start = chars[..a.min(chars.len())].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
                        let line_end = chars[a.min(chars.len())..].iter().position(|c| *c == '\n').map_or(chars.len(), |i| a + i);
                        let partial = a < b && la == lb && (a > line_start || b < line_end);
                        let in_span = if a == b { spans.iter().position(|sp| a > sp.a && a < sp.b) } else { None };
                        let words: Option<(usize, usize)> = if partial { Some((a, b)) } else { in_span.map(|i| (spans[i].a, spans[i].b)) };
                        let which = match words {
                            Some((wa, wb)) => {
                                let w: String = chars[wa..wb].iter().collect();
                                let w = if w.chars().count() > 9 { format!("{}...", w.chars().take(8).collect::<String>()) } else { w };
                                format!("\"{w}\"")
                            }
                            None if la == lb => format!("Line {}", la + 1),
                            None => format!("Lines {}-{}", la + 1, lb + 1),
                        };
                        let lw2 = ui.measure("Lines 00-00") + 8 * s;
                        ui.c.push_clip(Rect::new(r.x, y, lw2 - 4 * s, rh));
                        ui.text_left(Rect::new(r.x, y, lw2, rh), &which, if words.is_some() { th.accent_hover } else { th.text_dim });
                        ui.c.pop_clip();
                        let mut x = r.x + lw2;
                        let cur_span = words.and_then(|(wa, wb)| spans.iter().find(|sp| sp.a == wa && sp.b == wb).copied());
                        let cur = match words {
                            Some(_) => cur_span.map_or((3, 0.0), |sp| (sp.align, sp.shift)),
                            None => lines.get(la).copied().unwrap_or((3, 0.0)),
                        };
                        let opts: [(&str, &str); 6] = if words.is_some() {
                            [
                                ("<", "These words at the left edge of the text on their line"),
                                ("=", "These words in the middle of the text on their line"),
                                (">", "These words at the right edge of the text on their line"),
                                ("<-", "Shift these words left"),
                                ("->", "Shift these words right"),
                                ("o", "These words back in the line, no shift"),
                            ]
                        } else {
                            [("<", "These lines on the left"), ("=", "These lines centred"), (">", "These lines on the right"), ("<-", "Shift these lines left"), ("->", "Shift these lines right"), ("o", "These lines back to the layer's alignment, no shift")]
                        };
                        for (k, (label, tip)) in opts.iter().enumerate() {
                            let w = chip_w(ui, label);
                            if x + w > r.right() && x > r.x + lw2 {
                                x = r.x + lw2;
                                y += rh + 2 * s;
                            }
                            let cr = Rect::new(x, y, w, rh);
                            ui.tip(cr, tip);
                            if chip(ui, id_n("ds-lfmt", k), cr, label, k < 3 && cur.0 as usize == k) {
                                if let Some((wa, wb)) = words {
                                    // These words get (or change) their own span; overlapping ones go.
                                    let mut sp = cur_span.unwrap_or(design::Span { a: wa, b: wb, align: 3, shift: 0.0 });
                                    spans.retain(|o| o.b <= wa || o.a >= wb);
                                    match k {
                                        0..=2 => sp.align = k as u8,
                                        3 => sp.shift = ((sp.shift - 0.25) * 4.0).round() / 4.0,
                                        4 => sp.shift = ((sp.shift + 0.25) * 4.0).round() / 4.0,
                                        _ => sp = design::Span { align: 3, shift: 0.0, ..sp },
                                    }
                                    if sp.align < 3 || sp.shift != 0.0 {
                                        spans.push(sp);
                                        spans.sort_by_key(|o| o.a);
                                    }
                                    x += w + 4 * s;
                                    continue;
                                }
                                for l in lines.iter_mut().take(lb + 1).skip(la) {
                                    match k {
                                        0..=2 => l.0 = k as u8,
                                        3 => l.1 = ((l.1 - 0.25) * 4.0).round() / 4.0,
                                        4 => l.1 = ((l.1 + 0.25) * 4.0).round() / 4.0,
                                        _ => *l = (3, 0.0),
                                    }
                                }
                            }
                            x += w + 4 * s;
                        }
                        y += rh + 4 * s;
                    }
                    let fname = if font.is_empty() { "Interface font".to_string() } else { design::file_name(font) };
                    ui.text_left(Rect::new(r.x, y, 50 * s, rh), "Font", th.text_dim);
                    if ui.button(id("ds-font"), Rect::new(r.x + 50 * s, y, r.w - 50 * s, rh), &format!("{fname}  v")) {
                        want_fonts = true;
                    }
                    y += rh + 2 * s;
                    let d = stepper(ui, r, y, 10, "Size", &format!("{:.1}%", *size * 100.0));
                    if d != 0.0 {
                        *size = (*size + d * if ui.inp.mods.shift { 0.01 } else { 0.002 }).clamp(0.005, 1.0);
                    }
                    y += rh + 2 * s;
                    let mut x = r.x;
                    for (ai, name) in ["Left", "Centre", "Right"].iter().enumerate() {
                        let w = chip_w(ui, name);
                        if chip(ui, id_n("ds-align", ai), Rect::new(x, y, w, rh), name, *align as usize == ai) {
                            *align = ai as u8;
                        }
                        x += w + 4 * s;
                    }
                    let w = chip_w(ui, "Bold");
                    if chip(ui, id("ds-bold"), Rect::new(x + 6 * s, y, w, rh), "Bold", *bold) {
                        *bold = !*bold;
                    }
                    y += rh + 4 * s;
                    for (ci, label) in [(0, "Colour"), (1, "Outline"), (2, "Box")] {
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
                    // Shadows: a drop shadow behind the letters and an inner shadow in them.
                    y += 2 * s;
                    y = shadow_controls(ui, r, y, 0, "Drop shadow", "Behind the letters, as if cast on a wall behind them", shadow);
                    y = shadow_controls(ui, r, y, 1, "Inner shadow", "Inside the letters, cast from their edges (they look cut in or raised)", inner);
                }
                Content::Picture { path, size } => {
                    ui.text_left(Rect::new(r.x, y, r.w, rh), &format!("Picture: {}", design::file_name(path)), th.text_dim);
                    y += rh;
                    if design::picture(path).is_none() {
                        ui.text_left(Rect::new(r.x, y, r.w, rh), "Could not read it (PNG or JPEG pictures)", rgb(240, 110, 110));
                        y += rh;
                    }
                    let d = stepper(ui, r, y, 12, "Height", &format!("{:.0}%", *size * 100.0));
                    if d != 0.0 {
                        *size = (*size + d * 0.01).clamp(0.01, 3.0);
                    }
                    y += rh + 2 * s;
                }
            }
        }
        if let Some(t) = changed_text {
            if let Some(Content::Text { text, spans, .. }) = self.design.layers.get_mut(sel).map(|l| &mut l.content) {
                design::follow_spans(spans, text, &t);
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
        if want_fonts {
            self.font_list = !self.font_list;
            if self.fonts.is_none() {
                self.fonts = Some(design::system_fonts());
            }
        }
        self.prop_total = y + self.prop_scroll - area.y;
        ui.c.pop_clip();
        // The font list, over the settings.
        if self.font_list {
            let fl = Rect::new(r.x, r.y + 3 * rh, r.w, (r.h - 5 * rh).max(4 * rh));
            ui.c.fill_round_rect(fl.shrink(-2 * s), 4 * s, th.border);
            ui.c.fill_rect(fl, th.panel_alt);
            let fonts = self.fonts.clone().unwrap_or_default();
            let fl = ui.vscroll(id("ds-font-bar"), fl, &mut self.font_scroll, (fonts.len() as i32 + 1) * rh, rh * 3);
            ui.c.push_clip(fl);
            let mut picked: Option<String> = None;
            let mut fy = fl.y - self.font_scroll;
            for (i, (name, path)) in std::iter::once(("Interface font".to_string(), String::new())).chain(fonts).enumerate() {
                if fy + rh >= fl.y && fy <= fl.bottom() && list_row(ui, id_n("ds-fontrow", i), Rect::new(fl.x, fy, fl.w, rh), &name, false) {
                    picked = Some(path);
                }
                fy += rh;
            }
            ui.c.pop_clip();
            if let Some(p) = picked {
                if let Some(Content::Text { font, .. }) = self.design.layers.get_mut(sel).map(|l| &mut l.content) {
                    *font = p;
                }
                self.font_list = false;
            } else if ui.inp.pressed[0] && !fl.contains(ui.inp.mx, ui.inp.my) {
                self.font_list = false;
            }
        }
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
            let name = match &self.design.layers[li].content {
                Content::Text { text, .. } => text.lines().next().unwrap_or("").to_string(),
                Content::Picture { path, .. } => design::file_name(path),
            };
            let name = if name.trim().is_empty() { self.design.layers[li].name.clone() } else { name };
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
    ui.text_left(Rect::new(r.x, y, r.w / 2, rh), label, th.text_dim);
    let bw = 24 * s;
    let plus = Rect::new(r.right() - bw, y, bw, rh);
    let v = Rect::new(plus.x - 64 * s, y, 64 * s, rh);
    let minus = Rect::new(v.x - bw, y, bw, rh);
    ui.text_center(v, val, th.text);
    if ui.button(id_n("ds-minus", key), minus, "-") {
        -1.0
    } else if ui.button(id_n("ds-plus", key), plus, "+") {
        1.0
    } else {
        0.0
    }
}

/// A row of colour swatches (with "none" first when `none`); Some(colour) when one is clicked.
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
            ui.c.line(br.x + 2 * s, br.bottom() - 2 * s, br.right() - 2 * s, br.y + 2 * s, s.max(1), rgb(220, 80, 80));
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

/// A clickable row (lit when selected or hovered); true when clicked.
fn list_row(ui: &mut Ui, wid: u64, r: Rect, label: &str, selected: bool) -> bool {
    let th = ui.th;
    let s = ui.s();
    let b = ui.behave(wid, r);
    if selected {
        ui.c.fill_rect(r, with_alpha(th.accent, 70));
    } else if b.hovered {
        ui.c.fill_rect(r, th.tab_hover);
    }
    ui.c.push_clip(r);
    ui.text_left(r.shrink_xy(8 * s, 0), label, if selected { th.text } else { th.text_dim });
    ui.c.pop_clip();
    b.clicked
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
        assert!(hooks.contains(&(110.0, 60.0)), "another layer's handle");
        // A point 5 px from the centre hooks on; 50 px away it doesn't.
        let (d, h) = hook(&[(955.0, 543.0)], &hooks, 8.0).unwrap();
        assert_eq!((d, h), ((5.0, -3.0), (960.0, 540.0)));
        assert!(hook(&[(900.0, 500.0)], &hooks, 8.0).is_none());
    }
}
