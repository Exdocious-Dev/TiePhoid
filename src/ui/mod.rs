// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Small immediate-mode UI toolkit on top of the software [`Canvas`].
//!
//! Each frame the app rebuilds the interface; widgets both draw and react
//! to the current [`Input`] snapshot. Persistent interaction state (which
//! widget is being pressed) lives in [`UiState`].


pub mod color_wheel;

/// Whether `k` reads as a key or a combination ("R", "Shift+Delete", "Ctrl+Shift+L").
fn key_like(k: &str) -> bool {
    let k = k.trim();
    !k.is_empty() && k.len() <= 16 && !k.contains(' ') && k.split('+').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ',' | '.' | '/' | ';' | '`')) && (p.len() <= 1 || p.chars().next().is_some_and(|c| c.is_ascii_uppercase())))
}

/// A tip's parts: its heading (name, key) and the lines under it. Tips written
/// "Name\tKey\nline\nline" are taken as they are; "Name (Key): what it does" and
/// "Name: what it does" (a short name) get the same layout; anything else is
/// a plain paragraph.
pub(crate) fn tip_parts(text: &str) -> (Option<(String, String)>, Vec<String>) {
    let name_key = |t: &str| -> (String, String) {
        let t = t.trim();
        if let Some((n, k)) = t.split_once('\t') {
            return (n.trim().to_string(), k.trim().to_string());
        }
        if let Some(open) = t.rfind(" (").filter(|_| t.ends_with(')')) {
            let k = &t[open + 2..t.len() - 1];
            if key_like(k) {
                return (t[..open].trim().to_string(), k.to_string());
            }
        }
        (t.to_string(), String::new())
    };
    if text.contains('\n') || text.contains('\t') {
        let mut it = text.split('\n');
        let head = name_key(it.next().unwrap_or(""));
        return (Some(head), it.map(|l| l.to_string()).filter(|l| !l.trim().is_empty()).collect());
    }
    if let Some((pre, rest)) = text.split_once(": ") {
        let words = pre.split_whitespace().count();
        let plain = !pre.contains(['.', ',', '"', ';']) || pre.trim_end().ends_with(')');
        if pre.len() <= 40 && words <= 6 && plain && !rest.trim().is_empty() {
            let (n, k) = name_key(pre);
            if !n.contains(['.', ',', '"', ';']) {
                let mut body = rest.trim().to_string();
                if let Some(c) = body.get(..1) {
                    body = c.to_uppercase() + &body[1..];
                }
                return (Some((n, k)), vec![body]);
            }
        }
    }
    (None, vec![text.to_string()])
}

#[cfg(test)]
pub mod audit;
pub mod form;
pub mod howto;
pub mod textfield;
pub mod theme;

use crate::gfx::{font, with_alpha, Canvas, Rect};
use crate::platform::{Cursor, Key, Mods, MouseButton};

/// The flat look (a trial): no outlines round fields, buttons and boxes;
/// things stand apart by their fill alone, and hover / focus shows as a faint
/// green wash. `false` brings back the neon outlines.
pub const FLAT: bool = true;
pub use theme::Theme;

/// Integer-scaled layout metrics derived from the UI scale.
#[derive(Clone, Copy, Debug)]
pub struct Metrics {
    pub s: i32,
    pub menu_h: i32,
    pub tab_h: i32,
    pub status_h: i32,
    pub splitter: i32,
    pub pad: i32,
    pub edge_zone: i32,
    pub drop_circle_r: i32,
    pub row_h: i32,
    pub ruler_h: i32,
    pub track_h: i32,
    pub track_header_w: i32,
}

impl Metrics {
    pub fn new(s: i32) -> Self {
        let s = s.clamp(1, 4);
        Metrics {
            s,
            menu_h: 30 * s,
            tab_h: 24 * s,
            status_h: 26 * s,
            splitter: 4 * s,
            pad: 6 * s,
            edge_zone: 56 * s,
            drop_circle_r: 32 * s,
            row_h: 20 * s,
            ruler_h: 22 * s,
            track_h: 34 * s,
            track_header_w: 128 * s,
        }
    }
    /// Text height in pixels.
    pub fn text_h(&self) -> i32 {
        font::line_height(self.s)
    }
    /// Y offset that vertically centres a line of capitals in a box of height `h`.
    pub fn text_y(&self, r: Rect) -> i32 {
        r.y + (r.h - font::CAP_H * self.s) / 2
    }
}

#[derive(Debug, Default)]
pub struct Input {
    pub mx: i32,
    pub my: i32,
    pub inside: bool,
    pub down: [bool; 3],
    pub pressed: [bool; 3],
    pub released: [bool; 3],
    pub press_pos: (i32, i32),
    pub wheel: f32,
    pub hwheel: f32,
    pub keys: Vec<(Key, Mods)>,
    /// Characters typed this frame (for text fields).
    pub text: String,
    /// Text pasted this frame (Ctrl+V: the system clipboard's).
    pub paste: String,
    /// Modifiers from the most recent key event (wheel uses these for Ctrl+zoom).
    pub mods: Mods,
}

impl Input {
    pub fn button_event(&mut self, b: MouseButton, down: bool, x: i32, y: i32) {
        let i = b.index();
        self.mx = x;
        self.my = y;
        self.inside = true;
        if down {
            self.down[i] = true;
            self.pressed[i] = true;
            if i == 0 {
                self.press_pos = (x, y);
            }
        } else {
            self.down[i] = false;
            self.released[i] = true;
        }
    }
    pub fn end_frame(&mut self) {
        self.pressed = [false; 3];
        self.released = [false; 3];
        self.wheel = 0.0;
        self.hwheel = 0.0;
        self.keys.clear();
        self.text.clear();
        self.paste.clear();
    }
    pub fn clicked_any(&self) -> bool {
        self.pressed.iter().any(|b| *b) || self.released.iter().any(|b| *b)
    }
}

#[derive(Debug, Default)]
pub struct UiState {
    /// Widget currently held by the left mouse button.
    pub active: u64,
    pub cursor: Cursor,
    /// Tooltip asked for this frame (the hovered element's text).
    pub tip: Option<String>,
    /// The tooltip being waited on / shown, and since when.
    pub tip_seen: Option<(String, std::time::Instant)>,
    /// The pointer is over something to use (a button, chip, slider, text box,
    /// tool or timeline element) this frame / last frame: only then do tips show.
    pub hot: bool,
    pub hot_prev: bool,
    /// No tooltips at all (the preview full screen).
    pub no_tips: bool,
    /// A scroll bar thumb being dragged: (bar id, mouse y at the press, scroll at the press).
    pub bar_drag: Option<(u64, i32, i32)>,
    /// Scrolling panels (`Ui::overflow`): per panel key, (scroll, content height last frame).
    pub overflow: std::collections::HashMap<u64, (i32, i32)>,
    /// The tone curve point being dragged (Colour tab).
    pub curve_point: usize,
    /// While a panel draws inside `Ui::overflow`: its clip and how far down it drew.
    pub extent: Option<(Rect, i32)>,
    /// The mouse is over a scrolling list inside a scrolling panel (this frame /
    /// last frame): the wheel is the list's, not the panel's.
    pub inner_hover: bool,
    pub inner_hover_last: bool,
    /// A "?" was clicked: its title, for the how-to popup (`howto::how_to`).
    pub help: Option<String>,
    /// The field being drawn is not the one last used (flat look: picked
    /// toggles get a grey mark under them instead of the fade).
    pub field_unfocused: bool,
    /// Popups drawn over the rest (a bar's drop-down): what sits under them
    /// leaves the pointer alone. Gathered this frame, used the next.
    pub cover: Vec<Rect>,
    pub cover_prev: Vec<Rect>,
    /// Drawing the popup itself (it does react).
    pub on_cover: bool,
    /// A focused text field drew its caret this frame (it blinks: ask for a wake-up).
    pub caret_shown: bool,
    /// Something drew a moving preview this frame (a hovered effect tile): keep
    /// drawing frames.
    pub animating: bool,
    /// When the focused field was last typed in (the caret stays solid for 0.5 s).
    pub typed_at: Option<std::time::Instant>,
    /// Tab / Shift+Tab between the text boxes of a popup or dialog.
    pub ring: TabRing,
    /// Compact multi-option select list currently open (form controls).
    pub select: Option<form::SelectOpen>,
    /// Pick from last frame's open select list, consumed by [`form::select`].
    pub select_pick: Option<(u64, usize)>,
}

/// Tab between text boxes (one rule for every popup and dialog): each
/// `popup_box` starts a group; the text boxes drawn inside it join it in the
/// order they are drawn. Tab in one focuses the group's next box (Shift+Tab
/// the one before), round the group, with its text selected. Boxes in the
/// main window's panels are in no group (they use Tab themselves).
#[derive(Debug, Default)]
pub struct TabRing {
    /// The current group (0: none) and its box.
    group: u32,
    rect: Rect,
    /// This frame's text boxes: their group.
    seen: Vec<u32>,
    /// Tab was pressed this frame in box `.0` (`.1`: Shift, backwards).
    from: Option<(usize, bool)>,
    /// The box to focus this frame (and the group it is in).
    to: Option<(usize, u32)>,
}

impl TabRing {
    /// Start of a frame: where last frame's Tab goes.
    pub fn new_frame(&mut self) {
        self.to = self.from.take().and_then(|(k, back)| {
            let g = *self.seen.get(k)?;
            let mine: Vec<usize> = (0..self.seen.len()).filter(|&i| self.seen[i] == g).collect();
            if g == 0 || mine.len() < 2 {
                return None;
            }
            let at = mine.iter().position(|&i| i == k)?;
            let n = mine.len();
            Some((mine[if back { (at + n - 1) % n } else { (at + 1) % n }], g))
        });
        self.seen.clear();
        self.group = 0;
    }
    /// A popup / dialog box: the text boxes inside it are a group.
    pub fn begin_group(&mut self, r: Rect) {
        self.group += 1;
        self.rect = r;
    }
    /// A text box in `r` is drawn: its index this frame, and whether it is to
    /// be focused (Some(true)) or left (Some(false)) because of a Tab.
    pub fn field(&mut self, r: Rect) -> (usize, Option<bool>) {
        let g = if self.group > 0 && self.rect.contains(r.x, r.y) && self.rect.contains(r.right() - 1, r.bottom() - 1) { self.group } else { 0 };
        let k = self.seen.len();
        self.seen.push(g);
        let focus = match self.to {
            Some((t, tg)) if tg == g => Some(t == k),
            _ => None,
        };
        (k, focus)
    }
    /// Tab was pressed in box `k` (Shift: `back`).
    pub fn tabbed(&mut self, k: usize, back: bool) {
        self.from = Some((k, back));
    }
}

/// FNV-1a hash used for widget ids.
pub fn id(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
pub fn id_n(s: &str, n: usize) -> u64 {
    let mut h = id(s) ^ (n as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h = h.wrapping_mul(0x0100_0000_01b3);
    h
}

/// How a scrubber looks beyond its position (see `Ui::scrubber`).
pub struct ScrubLook<'a> {
    /// Ticks along it: (position 0..1, colour), e.g. markers.
    pub marks: &'a [(f32, u32)],
    /// The text shown over the bar where the mouse is (e.g. that timecode).
    pub label: Option<&'a dyn Fn(f32) -> String>,
    /// 1 shown, down to 0 faded out (full screen's controls fade).
    pub alpha: f32,
    /// Drawn over a picture: a light bar and a white knob.
    pub over_picture: bool,
    /// A stretch shown as a band behind the bar (In to Out), 0..1 each end.
    pub span: Option<(f32, f32)>,
}

impl Default for ScrubLook<'_> {
    fn default() -> Self {
        ScrubLook { marks: &[], label: None, alpha: 1.0, over_picture: false, span: None }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Btn {
    pub hovered: bool,
    pub held: bool,
    pub clicked: bool,
}

/// The tools' icons, in the order of `Cursor::Tool`'s number (`cursor_art`).
pub const CURSOR_ICONS: [Icon; 12] = [Icon::Razor, Icon::Ripple, Icon::Slip, Icon::AreaCut, Icon::AreaSuggest, Icon::Speaker, Icon::Gauge, Icon::Diamond, Icon::CropCorners, Icon::Star, Icon::Social, Icon::Marker];

/// The Shift variants' cursors (Suggest cut, Chapter): after the tools', ringed orange.
pub const CURSOR_ALT: [Icon; 2] = [Icon::AreaSuggest, Icon::Marker];

/// How many tool cursors there are (`Cursor::Tool(k)`, k below this).
pub const fn cursor_count() -> usize {
    CURSOR_ICONS.len() + CURSOR_ALT.len()
}

/// A tool cursor's picture: the usual arrow (its tip the hotspot, so clicks
/// land where they always did) with the tool's icon on a dark disc at its lower
/// right. (ARGB pixels, size, hotspot.) Drawn on black and on white to get
/// the see-through edges right.
pub fn cursor_art(k: u8) -> (Vec<u32>, usize, (u16, u16)) {
    const N: i32 = 32;
    // (Past the tools: their Shift variants, with an orange ring.)
    let k = (k as usize).min(cursor_count() - 1);
    let (icon, alt) = if k < CURSOR_ICONS.len() { (CURSOR_ICONS[k], false) } else { (CURSOR_ALT[k - CURSOR_ICONS.len()], true) };
    let draw = |bg: u32| -> Vec<u32> {
        let mut c = Canvas::new(N, N);
        c.fill_rect(Rect::new(0, 0, N, N), bg);
        // The arrow: black edge, white inside.
        let head = [(1, 1), (1, 17), (12, 12)];
        let tail = [(5, 12), (8, 11), (11, 18), (8, 19)];
        let arrow = |c: &mut Canvas, dx: i32, dy: i32, col: u32| {
            let h = head.map(|(x, y)| (x + dx, y + dy));
            c.fill_triangle(h, col);
            let t = tail.map(|(x, y)| (x + dx, y + dy));
            c.fill_triangle([t[0], t[1], t[2]], col);
            c.fill_triangle([t[0], t[2], t[3]], col);
        };
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (1, -1), (-1, 1)] {
            arrow(&mut c, dx, dy, 0xFF00_0000);
        }
        arrow(&mut c, 0, 0, 0xFFFF_FFFF);
        // The badge.
        let (cx, cy, r) = (22.0, 22.0, 9.5);
        c.circle(cx, cy, r, 0.0, 0xFF0A_120E);
        c.circle(cx, cy, r, if alt { 2.0 } else { 1.2 }, if alt { theme::NEON_DARK.orange } else { theme::NEON_DARK.accent } | 0xFF00_0000);
        let st = &mut UiState::default();
        let inp = Input::default();
        let mut ui = Ui { c: &mut c, inp: &inp, st, th: &theme::NEON_DARK, m: Metrics::new(1), blocked: true };
        ui.icon(Rect::new(15, 15, 14, 14), icon, 0xFFFF_FFFF);
        c.pixels().to_vec()
    };
    let (on_black, on_white) = (draw(0xFF00_0000), draw(0xFFFF_FFFF));
    let px = on_black
        .iter()
        .zip(&on_white)
        .map(|(&b, &w)| {
            // White minus black = how much shows through.
            let a = 255 - (((w >> 8) & 255) as i32 - ((b >> 8) & 255) as i32).clamp(0, 255) as u32;
            if a == 0 {
                return 0;
            }
            let un = |ch: u32| ((((b >> ch) & 255) * 255 + a / 2) / a).min(255);
            (a << 24) | (un(16) << 16) | (un(8) << 8) | un(0)
        })
        .collect();
    (px, N as usize, (1, 1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    ToStart,
    ToEnd,
    StepBack,
    StepFwd,
    Close,
    Check,
    Pointer,
    Razor,
    Zoom,
    Slip,
    Ripple,
    Plus,
    Folder,
    Speaker,
    Eye,
    Lock,
    Film,
    Wave,
    Loop,
    Magnet,
    ChevronRight,
    ChevronDown,
    /// Area tools: to cut (filled flag) / suggested (open flag).
    AreaCut,
    AreaSuggest,
    /// The Highlight tool (a star).
    Star,
    /// The Social tool (vertical phone frame for Shorts / Reels ranges).
    Social,
    /// The Speed ramp tool (a gauge), the Keyframe tool (a diamond), the Crop tool (two corners).
    Gauge,
    Diamond,
    CropCorners,
    /// Full screen (corner brackets out) / leave it (in).
    Fullscreen,
    FullscreenExit,
    /// Channel flags: a voice (microphone), captions, cut with the video (a
    /// chain) or not (a broken chain).
    Mic,
    Captions,
    Link,
    Unlink,
    Trash,
    Marker,
    /// The platforms' buttons: a note, a camera, a letter f.
    Note,
    Camera,
    LetterF,
    /// Two chain links, joined / pulled apart (an account linked or not).
    Chain,
    ChainBroken,
}

/// Seconds since Tiephoid started, for animations (small, so an f32 keeps
/// milliseconds; seconds since 1970 in an f32 only change every ~2 minutes).
pub fn anim_time() -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    (START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64() % 100_000.0) as f32
}

pub struct Ui<'a> {
    pub c: &'a mut Canvas,
    pub inp: &'a Input,
    pub st: &'a mut UiState,
    pub th: &'static Theme,
    pub m: Metrics,
    /// When true, pointer interaction is suppressed (something is on top).
    pub blocked: bool,
}

impl<'a> Ui<'a> {
    pub fn s(&self) -> i32 {
        self.m.s
    }

    pub fn mouse(&self) -> (i32, i32) {
        (self.inp.mx, self.inp.my)
    }

    pub fn hover(&self, r: Rect) -> bool {
        !self.blocked
            && self.inp.inside
            && r.contains(self.inp.mx, self.inp.my)
            && self.c.clip().contains(self.inp.mx, self.inp.my)
            && !self.under_cover()
    }

    /// The pointer is over a popup drawn over the rest (see `cover`), and this
    /// isn't that popup: leave it alone.
    pub fn under_cover(&self) -> bool {
        !self.st.on_cover && self.st.cover_prev.iter().any(|c| c.contains(self.inp.mx, self.inp.my))
    }

    /// `r` is a popup over the rest: from the next frame on, what's under it
    /// doesn't react to the pointer (draw the popup between `cover_begin` and
    /// `cover_end`, last).
    pub fn cover_begin(&mut self, r: Rect) {
        self.st.cover.push(r);
        self.st.on_cover = true;
    }

    pub fn cover_end(&mut self) {
        self.st.on_cover = false;
    }

    /// Generic press/release behaviour for a clickable rect.
    /// How far down a panel drew (see `overflow`): things in the panel's own
    /// clip count in full, things in a nested clip (a list) only to its edge.
    #[inline]
    fn grow_extent(&mut self, bottom: i32) {
        if let Some((pc, e)) = self.st.extent.as_mut() {
            let clip = self.c.clip();
            // Clipped to nothing (e.g. a row scrolled out of a box of its own):
            // nothing shows, so the panel doesn't grow for it.
            if clip != *pc && (clip.w <= 0 || clip.h <= 0) {
                return;
            }
            let b = if clip == *pc { bottom } else { bottom.min(clip.bottom()) };
            if b > *e {
                *e = b;
            }
        }
    }

    /// Draws a panel `f` in `r`; when what it draws is taller than `r`, a
    /// scroll bar appears and the panel scrolls (wheel or drag), so nothing is
    /// ever out of reach. `key` keeps its scroll between frames.
    pub fn overflow(&mut self, key: u64, r: Rect, f: impl FnOnce(&mut Ui, Rect)) {
        let (mut scroll, content) = self.st.overflow.get(&key).copied().unwrap_or((0, 0));
        // The wheel over one of the panel's own lists is that list's.
        let step = if self.st.inner_hover_last { 0 } else { 40 * self.m.s };
        let area = self.vscroll(key ^ 0x5c_a11, r, &mut scroll, content.max(r.h), step);
        let outer_hover = std::mem::take(&mut self.st.inner_hover);
        let shifted = Rect::new(area.x, area.y - scroll, area.w, area.h);
        self.c.push_clip(area);
        let outer = self.st.extent.take();
        self.st.extent = Some((self.c.clip(), shifted.y));
        f(self, shifted);
        let drawn = self.st.extent.take().map_or(0, |(_, e)| e);
        self.st.extent = outer;
        self.c.pop_clip();
        self.st.inner_hover_last = std::mem::replace(&mut self.st.inner_hover, outer_hover);
        // Content height: how far it drew below its top.
        let need = drawn - shifted.y;
        self.st.overflow.insert(key, (scroll, if need > r.h + 2 { need } else { 0 }));
    }

    pub fn behave(&mut self, wid: u64, r: Rect) -> Btn {
        self.grow_extent(r.bottom());
        let hovered = self.hover(r);
        #[cfg(test)]
        audit::widget(wid, r, self.c.clip(), self.blocked, hovered);
        self.st.hot |= hovered;
        if hovered && self.inp.pressed[0] && self.st.active == 0 {
            self.st.active = wid;
        }
        let held = self.st.active == wid && self.inp.down[0];
        let clicked = self.st.active == wid && self.inp.released[0] && hovered;
        Btn { hovered, held, clicked }
    }

    /// Like `behave`, but fires on press instead of release (for tabs, toggles).
    pub fn press(&mut self, wid: u64, r: Rect) -> Btn {
        self.grow_extent(r.bottom());
        let hovered = self.hover(r);
        #[cfg(test)]
        audit::widget(wid, r, self.c.clip(), self.blocked, hovered);
        self.st.hot |= hovered;
        let mut clicked = false;
        if hovered && self.inp.pressed[0] && self.st.active == 0 {
            self.st.active = wid;
            clicked = true;
        }
        let held = self.st.active == wid && self.inp.down[0];
        Btn { hovered, held, clicked }
    }

    // ----- drawing helpers -------------------------------------------------

    pub fn text(&mut self, x: i32, y: i32, s: &str, color: u32) -> i32 {
        #[cfg(test)]
        audit::text(x, y, font::measure(s, self.m.s), font::line_height(self.m.s), self.c.clip(), s);
        self.grow_extent(y + font::line_height(self.m.s));
        let sc = self.m.s;
        self.c.text(x, y, s, sc, color)
    }

    /// Show `text` as a tooltip while the pointer rests on `r`.
    /// A tooltip for `r`, shown only over something to use (tools, functions,
    /// buttons, text boxes): over plain labels and text it stays hidden, and
    /// never while the preview is full screen.
    pub fn tip(&mut self, r: Rect, text: &str) {
        if self.hover(r) && !text.is_empty() && (self.st.hot || self.st.hot_prev) && !self.st.no_tips {
            self.st.tip = Some(text.to_string());
        }
    }

    /// Size of a "?" help button (it sits in a row that is already there:
    /// beside a title, a section header or a button, never on a line of its own).
    pub fn help_size(&self) -> i32 {
        (self.m.row_h * 3 / 4).max(10)
    }

    /// A "?" help button centred in `r`: hovered, a short hint; clicked, the
    /// how-to popup for `title` (work in progress for now).
    pub fn help(&mut self, wid: u64, r: Rect, title: &str, hint: &str) {
        let d = self.help_size().min(r.w).min(r.h);
        let c = Rect::new(r.cx() - d / 2, r.cy() - d / 2, d, d);
        let b = self.behave(wid, c);
        #[cfg(test)]
        audit::label(wid, "?");
        let th = self.th;
        self.c.fill_round_rect(c, d / 2, if b.hovered { th.button_hover } else { th.button });
        self.text_center(c, "?", if b.hovered { th.text } else { th.text_dim });
        self.tip(c, hint);
        if b.clicked {
            self.st.help = Some(title.to_string());
        }
    }

    /// The how-to popup a "?" opened: what the section is for, how to use it,
    /// and examples (`howto::how_to`). Drawn over everything; OK, the close
    /// box, Esc or a click outside closes it.
    pub fn help_popup(&mut self) {
        let Some(title) = self.st.help.clone() else { return };
        let th = self.th;
        let s = self.m.s;
        let rh = self.m.row_h;
        let full = self.c.bounds();
        self.c.fill_rect(full, with_alpha(0, 110));
        let text = howto::how_to(&title).unwrap_or("Hover the ? for a short hint.");
        let pad = 16 * s;
        let w = (520 * s).min(full.w - 20 * s);
        let tw = w - 2 * pad;
        let bullet = 14 * s;
        let gap = 6 * s;
        // Lines as (kind, text): 0 paragraph, 1 heading, 2 list item, 3 gap.
        let lines: Vec<(u8, &str)> = text
            .lines()
            .map(|l| if l.trim().is_empty() { (3, "") } else if let Some(b) = l.strip_prefix("- ") { (2, b) } else if l.ends_with(':') { (1, l) } else { (0, l) })
            .collect();
        let body_h: i32 = lines
            .iter()
            .map(|(k, l)| match k {
                3 => gap,
                1 => rh,
                2 => self.wrap_h(tw - bullet, l),
                _ => self.wrap_h(tw, l),
            })
            .sum();
        let h = (pad + rh + 10 * s + body_h + 14 * s + rh + pad).min(full.h - 20 * s);
        let b = Rect::new(full.cx() - w / 2, full.cy() - h / 2, w, h);
        self.popup_box(b);
        self.text_left_x10(Rect::new(b.x + pad, b.y + pad, w - 2 * pad - 30 * s, rh), &format!("How to: {title}"), th.text, 12);
        let mut y = b.y + pad + rh + 10 * s;
        let x = b.x + pad;
        for (k, l) in &lines {
            match k {
                3 => y += gap,
                1 => {
                    self.text_left(Rect::new(x, y, tw, rh), l, th.accent);
                    y += rh;
                }
                2 => {
                    let lh = self.m.text_h() + 4 * s;
                    self.c.circle((x + 5 * s) as f32, (y + lh / 2 + s) as f32, 2.2 * s as f32, 0.0, th.text_dim);
                    y += self.text_wrap(Rect::new(x + bullet, y, tw - bullet, 0), l, th.text);
                }
                _ => y += self.text_wrap(Rect::new(x, y, tw, 0), l, th.text_dim),
            }
        }
        let was_x = self.blocked;
        self.blocked = false;
        let closed = self.box_close(id("help-x"), b);
        self.blocked = was_x;
        let ok = Rect::new(b.right() - pad - 80 * s, b.bottom() - pad - rh, 80 * s, rh);
        let was = self.blocked;
        self.blocked = false;
        let clicked = self.button(id("help-ok"), ok, "OK");
        self.blocked = was;
        let esc = self.inp.keys.iter().any(|(k, _)| *k == Key::Escape);
        let outside = self.inp.pressed[0] && !b.contains(self.inp.mx, self.inp.my);
        if clicked || closed || esc || outside {
            self.st.help = None;
        }
    }

    /// `tip` for something to use that checks the pointer itself (timeline
    /// clips, transitions, handles): it counts as usable where it is.
    pub fn tip_hot(&mut self, r: Rect, text: &str) {
        if self.hover(r) {
            self.st.hot = true;
        }
        self.tip(r, text);
    }

    /// Text vertically centred in `r`, left-aligned with padding. Cut short
    /// with "..." when it doesn't fit; the whole text shows as a tooltip.
    pub fn text_left(&mut self, r: Rect, s: &str, color: u32) {
        let y = self.m.text_y(r);
        let t = font::ellipsize(s, r.w, self.m.s);
        if t.len() != s.len() && self.st.tip.is_none() {
            self.tip(r, s);
        }
        self.text(r.x, y, &t, color);
    }

    /// Width of a scroll bar (wide enough to grab).
    pub fn bar_w(&self) -> i32 {
        12 * self.m.s
    }

    /// `bar_w` at UI scale `s` (for tests and layout outside a frame).
    #[cfg(test)]
    pub fn bar_w_at(s: i32) -> i32 {
        12 * s
    }

    /// A vertical scrolling area: the wheel over `area` scrolls `scroll` (by
    /// `step` pixels a notch), it is kept within `content`, and when the
    /// content is taller than the area a scroll bar is drawn at its right
    /// edge: drag its thumb, or click beside it to jump there. Returns the
    /// area left for the content (without the bar).
    pub fn vscroll(&mut self, wid: u64, area: Rect, scroll: &mut i32, content: i32, step: i32) -> Rect {
        #[cfg(test)]
        audit::vscroll(area);
        let max = (content - area.h).max(0);
        if max > 0 && self.st.extent.is_some() && self.hover(area) {
            self.st.inner_hover = true;
        }
        if self.hover(area) && self.inp.wheel != 0.0 && !self.inp.mods.ctrl {
            *scroll -= (self.inp.wheel * step as f32) as i32;
        }
        *scroll = (*scroll).clamp(0, max);
        if max == 0 || area.h < 8 * self.m.s {
            if self.st.bar_drag.is_some_and(|d| d.0 == wid) && !self.inp.down[0] {
                self.st.bar_drag = None;
            }
            return area;
        }
        let s = self.m.s;
        let bw = self.bar_w();
        let track = Rect::new(area.right() - bw, area.y, bw, area.h);
        let len = track.h;
        let tl = ((len as i64 * area.h as i64 / content.max(1) as i64) as i32).clamp((24 * s).min(len), len);
        let tp = |sc: i32| ((len - tl) as i64 * sc as i64 / max.max(1) as i64) as i32;
        let thumb = Rect::new(track.x + 2 * s, track.y + tp(*scroll), bw - 4 * s, tl);
        let b = self.behave(wid, track);
        if b.held && self.inp.pressed[0] {
            if thumb.contains(self.inp.mx, self.inp.my) {
                self.st.bar_drag = Some((wid, self.inp.my, *scroll));
            } else {
                // Beside the thumb: centre it there, then keep dragging.
                let at = ((self.inp.my - track.y - tl / 2) as i64 * max as i64 / (len - tl).max(1) as i64) as i32;
                *scroll = at.clamp(0, max);
                self.st.bar_drag = Some((wid, self.inp.my, *scroll));
            }
        }
        if let Some((id0, y0, s0)) = self.st.bar_drag {
            if id0 == wid {
                if self.inp.down[0] {
                    let d = ((self.inp.my - y0) as i64 * max as i64 / (len - tl).max(1) as i64) as i32;
                    *scroll = (s0 + d).clamp(0, max);
                } else {
                    self.st.bar_drag = None;
                }
            }
        }
        let th = self.th;
        let dragging = self.st.bar_drag.is_some_and(|d| d.0 == wid);
        self.c.fill_round_rect(track, bw / 2, if th.dark { with_alpha(0, 90) } else { with_alpha(0, 22) });
        let thumb = Rect::new(track.x + 2 * s, track.y + tp(*scroll), bw - 4 * s, tl);
        // Solid, always shown; green while dragged.
        let col = if dragging { th.accent } else if b.hovered { th.text_dim } else { with_alpha(th.text_faint, 200) };
        self.c.fill_round_rect(thumb, (bw - 4 * s) / 2, col);
        Rect::new(area.x, area.y, (area.w - bw - 2 * s).max(0), area.h)
    }

    /// Digits in equal-width cells (as wide as the widest digit), so a
    /// changing number (a timecode) doesn't shift; returns the width used.
    pub fn text_tabular(&mut self, x: i32, r: Rect, s: &str, color: u32) -> i32 {
        let y = self.m.text_y(r);
        let dw = self.digit_w();
        let mut cx = x;
        let mut buf = [0u8; 4];
        for ch in s.chars() {
            let t = ch.encode_utf8(&mut buf);
            let w = self.measure(t);
            if ch.is_ascii_digit() {
                self.text(cx + (dw - w) / 2, y, t, color);
                cx += dw;
            } else {
                self.text(cx, y, t, color);
                cx += w;
            }
        }
        cx - x
    }

    fn digit_w(&self) -> i32 {
        ('0'..='9').map(|d| self.measure(d.encode_utf8(&mut [0u8; 4]))).max().unwrap_or(0)
    }

    /// Like `text_left`, at `scale10` tenths of the UI's text size (13 = 30% larger).
    pub fn text_left_x10(&mut self, r: Rect, s: &str, color: u32, scale10: i32) {
        // Tenths of the pixel scale: UI scale 2 at 13 tenths = 26 (2.6x).
        let s10 = (self.m.s * scale10).max(1);
        let cap = font::CAP_H * s10 / 10;
        let y = r.y + (r.h - cap) / 2;
        let mut t = s.to_string();
        if font::measure_x10(&t, s10) > r.w {
            while !t.is_empty() && font::measure_x10(&(t.clone() + "..."), s10) > r.w {
                t.pop();
            }
            t.push_str("...");
            if self.st.tip.is_none() {
                self.tip(r, s);
            }
        }
        font::draw_x10(self.c, r.x, y, &t, s10, color);
    }

    /// Text wrapped onto as many lines as it needs in `r`'s width, from its
    /// top; returns the height used.
    pub fn text_wrap(&mut self, r: Rect, s: &str, color: u32) -> i32 {
        let lh = self.m.text_h() + 4 * self.m.s;
        let lines = font::wrap(s, r.w, self.m.s);
        let mut y = r.y;
        for l in &lines {
            self.text(r.x, y + 2 * self.m.s, l, color);
            y += lh;
        }
        y - r.y
    }

    /// Height `text_wrap` would use.
    pub fn wrap_h(&self, w: i32, s: &str) -> i32 {
        font::wrap(s, w, self.m.s).len() as i32 * (self.m.text_h() + 4 * self.m.s)
    }

    /// Draw the tooltip asked for this frame once the pointer has rested
    /// ~0.45 s. Returns true while waiting (keep drawing frames).
    pub fn draw_tip(&mut self) -> bool {
        self.st.hot_prev = std::mem::take(&mut self.st.hot);
        self.st.cover_prev = std::mem::take(&mut self.st.cover);
        self.st.on_cover = false;
        let want = self.st.tip.take();
        let Some(text) = want.filter(|_| !self.inp.down.iter().any(|d| *d)) else {
            self.st.tip_seen = None;
            return false;
        };
        let now = std::time::Instant::now();
        match &self.st.tip_seen {
            Some((t, since)) if *t == text => {
                if now.duration_since(*since).as_millis() < 450 {
                    return true;
                }
            }
            _ => {
                self.st.tip_seen = Some((text, now));
                return true;
            }
        }
        let s = self.m.s;
        let th = self.th;
        let full = self.c.bounds();
        let max_w = (320 * s).min(full.w - 20 * s);
        // One layout for every tip: the name on the left, its key on the right,
        // what it does in short lines under it (or a plain paragraph).
        let (head, body) = tip_parts(&text);
        let key_txt = head.as_ref().filter(|(_, k)| !k.is_empty()).map(|(_, k)| format!("({k})"));
        let head_w = head.as_ref().map(|(t, _)| font::measure(t, s) + key_txt.as_ref().map(|k| 18 * s + font::measure(k, s)).unwrap_or(0)).unwrap_or(0);
        let lines: Vec<String> = body.iter().flat_map(|l| font::wrap(l, max_w - 16 * s, s)).collect();
        let w = lines.iter().map(|l| font::measure(l, s)).max().unwrap_or(0).max(head_w).min(max_w - 16 * s).max(head_w) + 16 * s;
        let lh = self.m.text_h() + 4 * s;
        let head_h = if head.is_some() { lh + if lines.is_empty() { 0 } else { 2 * s } } else { 0 };
        let h = head_h + lines.len() as i32 * lh + 10 * s;
        let mut x = self.inp.mx + 14 * s;
        let mut y = self.inp.my + 20 * s;
        if x + w > full.right() - 4 * s {
            x = (self.inp.mx - w - 6 * s).max(full.x + 4 * s);
        }
        if y + h > full.bottom() - 4 * s {
            y = (self.inp.my - h - 8 * s).max(full.y + 4 * s);
        }
        let b = Rect::new(x, y, w, h);
        self.c.push_clip(full);
        self.popup_box(b);
        let mut ty = b.y + 5 * s;
        if let Some((title, _)) = &head {
            self.c.text(b.x + 8 * s, ty + 2 * s, title, s, th.text);
            if let Some(k) = &key_txt {
                self.c.text(b.right() - 8 * s - font::measure(k, s), ty + 2 * s, k, s, th.accent_hover);
            }
            ty += head_h;
        }
        let body_col = if head.is_some() { th.text_dim } else { th.text };
        for l in &lines {
            self.c.text(b.x + 8 * s, ty + 2 * s, l, s, body_col);
            ty += lh;
        }
        self.c.pop_clip();
        false
    }

    /// A tip in the standard layout: "Name\tKey\nwhat it does\nmore" (the key
    /// optional). Built from the tool's name, its key as bound now, and its lines.
    pub fn tip_named(&mut self, r: Rect, name: &str, key: &str, lines: &str) {
        let t = if lines.is_empty() { format!("{name}\t{key}") } else { format!("{name}\t{key}\n{lines}") };
        self.tip(r, &t);
    }

    pub fn text_center(&mut self, r: Rect, s: &str, color: u32) {
        let t = font::ellipsize(s, r.w, self.m.s);
        if t.len() != s.len() && self.st.tip.is_none() {
            self.tip(r, s);
        }
        let w = font::measure(&t, self.m.s);
        let y = self.m.text_y(r);
        self.text(r.x + (r.w - w) / 2, y, &t, color);
    }

    pub fn text_right(&mut self, r: Rect, s: &str, color: u32) {
        let w = font::measure(s, self.m.s);
        let y = self.m.text_y(r);
        self.text(r.right() - w, y, s, color);
    }

    pub fn measure(&self, s: &str) -> i32 {
        font::measure(s, self.m.s)
    }

    // ----- the neon outline --------------------------------------------------

    /// Width of every outline (panels, buttons, fields, menus): 1.5 px a scale step.
    pub fn line_w(&self) -> f32 {
        1.5 * self.m.s as f32
    }

    /// Corner radius of buttons and fields.
    pub fn radius(&self) -> i32 {
        6 * self.m.s
    }

    /// The outline at rest: the border fade across `r`'s own width (green to
    /// orange). `hot` (hovered, pressed, selected): the fade inverted.
    /// Flat look (`FLAT`): no outline; hot draws a faint green wash instead.
    pub fn outline(&mut self, r: Rect, radius: i32, hot: bool) {
        let th = self.th;
        if FLAT {
            if hot {
                self.c.fill_round_rect(r, radius, with_alpha(th.accent, if th.dark { 30 } else { 40 }));
            }
            return;
        }
        let (a, b) = if hot { (th.orange, th.accent) } else { (th.accent, th.orange) };
        let w = self.line_w();
        self.c.outline_fade(r, radius as f32, w, a, b, 255);
    }

    /// The outline at rest, dimmed (0..=255): for things that are switched off.
    pub fn outline_dim(&mut self, r: Rect, radius: i32, alpha: u8) {
        if FLAT {
            return;
        }
        let th = self.th;
        let w = self.line_w();
        self.c.outline_fade(r, radius as f32, w, th.accent, th.orange, alpha as u32);
    }

    /// A raised box (menus, popups, tooltips, dialogs): soft shadow, fill and the fade outline.
    pub fn popup_box(&mut self, r: Rect) {
        let rad = 8 * self.m.s;
        self.popup_box_r(r, rad, true);
    }

    /// `popup_box` with its own corner radius; `shadow` false for a window of
    /// its own (popped out: the system draws its edge, radius 0).
    pub fn popup_box_r(&mut self, r: Rect, rad: i32, shadow: bool) {
        self.st.ring.begin_group(r);
        let th = self.th;
        let s = self.m.s;
        if shadow {
            for (k, a) in [(6, 0.18f32), (4, 0.3), (2, 0.45)] {
                let o = k * s;
                let sh = Rect::new(r.x - o / 2, r.y + o / 2, r.w + o, r.h + o);
                self.c.fill_round_rect(sh, rad + o / 2, with_alpha(0, (th.shadow as f32 * a) as u8));
            }
        }
        self.c.fill_round_rect(r, rad, th.menu_bg);
        self.outline(r, rad, false);
    }

    /// A button's face for widgets that handle their own clicks: the fill for
    /// its state and the fade outline (inverted while hovered or pressed).
    /// `enabled` false: dimmed, no outline change.
    pub fn button_face(&mut self, r: Rect, radius: i32, b: &Btn, enabled: bool) {
        let th = self.th;
        let hot = enabled && (b.hovered || b.held);
        let bg = if !enabled {
            with_alpha(th.button, 110)
        } else if b.held {
            th.button_press
        } else if b.hovered {
            th.button_hover
        } else {
            th.button
        };
        self.c.fill_round_rect(r, radius, bg);
        if FLAT {
        } else if enabled {
            self.outline(r, radius, hot);
        } else {
            self.outline_dim(r, radius, 70);
        }
    }

    /// A toggle chip's face: on = solid green (draw its text in
    /// `th.on_accent`); off = faint orange with a faint orange edge, which
    /// turns full orange on hover. Returns the text colour to use.
    pub fn chip_face(&mut self, r: Rect, radius: i32, on: bool, hovered: bool) -> u32 {
        let th = self.th;
        let s = self.m.s;
        if FLAT {
            return self.flat_toggle(r, radius, on, hovered);
        }
        if on {
            self.c.fill_round_rect(r, radius, if hovered { th.accent_hover } else { th.accent });
            th.on_accent
        } else {
            let base = if th.dark { th.panel } else { th.panel_alt };
            self.c.fill_round_rect(r, radius, crate::gfx::mix(base, th.orange, if th.dark { 36 } else { 28 }));
            let edge = if FLAT { 0 } else if hovered { th.orange } else { with_alpha(th.orange, 115) };
            self.c.outline_fade(r, radius as f32, 1.5 * s as f32, edge, edge, edge >> 24);
            if th.dark {
                crate::gfx::mix(th.text, th.orange, 120)
            } else {
                crate::gfx::mix(th.text, th.orange, 150)
            }
        }
    }

    /// Flat look's toggle / choice: the buttons' grey and rounding; on (picked)
    /// with a touch of green and a mark under it like the active tab's (the
    /// fade in the field last used, grey in others), off with a touch of orange.
    /// A toggle on in its second way (a tool's Shift variant): orange.
    pub fn chip_face_alt(&mut self, r: Rect, radius: i32, hovered: bool) -> u32 {
        let th = self.th;
        let s = self.m.s;
        let rad = radius.min(self.radius());
        self.c.fill_round_rect(r, rad, crate::gfx::mix(th.button, th.orange, if hovered { 120 } else { 90 }));
        let ul = Rect::new(r.x + rad.max(3 * s), r.bottom() - 3 * s, r.w - 2 * rad.max(3 * s), 2 * s);
        self.c.fill_round_rect(ul, s, th.orange);
        th.text
    }

    fn flat_toggle(&mut self, r: Rect, radius: i32, on: bool, hovered: bool) -> u32 {
        let th = self.th;
        let s = self.m.s;
        let rad = radius.min(self.radius());
        let (tint, k) = if on { (th.accent, if hovered { 70 } else { 40 }) } else { (th.orange, if hovered { 44 } else { 22 }) };
        self.c.fill_round_rect(r, rad, crate::gfx::mix(th.button, tint, k));
        if on {
            let ul = Rect::new(r.x + rad.max(3 * s), r.bottom() - 3 * s, r.w - 2 * rad.max(3 * s), 2 * s);
            if self.st.field_unfocused {
                self.c.fill_round_rect(ul, s, with_alpha(th.text_faint, 160));
            } else {
                self.c.hline_fade(ul.x, ul.right(), ul.y, ul.h, th.accent, th.orange, 255);
            }
            th.text
        } else if hovered {
            th.text
        } else {
            th.text_dim
        }
    }

    /// One of a row of choices (only one is picked): picked = solid green,
    /// others plain buttons.
    pub fn choice_face(&mut self, r: Rect, radius: i32, picked: bool, b: &Btn) -> u32 {
        let th = self.th;
        if FLAT {
            return self.flat_toggle(r, radius, picked, b.hovered);
        }
        if picked {
            self.c.fill_round_rect(r, radius, if b.hovered { th.accent_hover } else { th.accent });
            th.on_accent
        } else {
            self.button_face(r, radius, b, true);
            if b.hovered {
                th.text
            } else {
                th.text_dim
            }
        }
    }

    // ----- widgets ---------------------------------------------------------

    /// A button: solid fill with the fade outline; hovered or pressed, the
    /// fade turns round (orange to green).
    pub fn button(&mut self, wid: u64, r: Rect, label: &str) -> bool {
        let b = self.behave(wid, r);
        #[cfg(test)]
        audit::label(wid, label);
        let th = self.th;
        let bg = if b.held {
            th.button_press
        } else if b.hovered {
            th.button_hover
        } else {
            th.button
        };
        let rad = self.radius();
        self.c.fill_round_rect(r, rad, bg);
        if !FLAT {
            self.outline(r, rad, b.hovered || b.held);
        }
        self.text_center(r, label, th.text);
        b.clicked
    }

    /// A close box: soft red with a white x, brighter red when hovered, so the
    /// way to close a window, dialog or popup is always easy to see.
    pub fn close_face(&mut self, r: Rect, hot: bool) {
        let th = self.th;
        let rad = (3 * self.m.s).min(r.h / 3);
        self.c.fill_round_rect(r, rad, if hot { th.danger } else { th.close });
        let d = r.w.min(r.h);
        self.icon(r.center_sized(d, d).shrink(d / 6), Icon::Close, th.clip_ink);
    }

    /// A close button (see `close_face`); true when clicked.
    pub fn close_button(&mut self, wid: u64, r: Rect) -> bool {
        let b = self.behave(wid, r);
        #[cfg(test)]
        audit::label(wid, "x");
        self.close_face(r, b.hovered || b.held);
        b.clicked
    }

    /// The close box at the right end of a dialog's title row; returns
    /// (clicked, its left edge) so things beside it go left of it.
    pub fn title_close(&mut self, wid: u64, title: Rect) -> (bool, i32) {
        let d = (24 * self.m.s).min(title.h);
        let r = Rect::new(title.right() - d, title.y + (title.h - d) / 2, d, d);
        self.tip(r, "Close");
        (self.close_button(wid, r), r.x - 4 * self.m.s)
    }

    /// The close box at the top right of a dialog or popup box `b`; true when clicked.
    pub fn box_close(&mut self, wid: u64, b: Rect) -> bool {
        let s = self.m.s;
        let d = 22 * s;
        let r = Rect::new(b.right() - d - 8 * s, b.y + 8 * s, d, d);
        self.tip(r, "Close");
        self.close_button(wid, r)
    }

    /// The main action: solid green with dark text (flat look: the same plain
    /// button as every other, like Import).
    pub fn accent_button(&mut self, wid: u64, r: Rect, label: &str) -> bool {
        if FLAT {
            return self.button(wid, r, label);
        }
        let b = self.behave(wid, r);
        #[cfg(test)]
        audit::label(wid, label);
        let th = self.th;
        let bg = if b.held {
            crate::gfx::mix(th.accent, th.on_accent, 60)
        } else if b.hovered {
            th.accent_hover
        } else {
            th.accent
        };
        let rad = self.radius();
        self.c.fill_round_rect(r, rad, bg);
        if !FLAT && (b.hovered || b.held) {
            self.outline(r, rad, true);
        }
        self.text_center(r, label, th.on_accent);
        b.clicked
    }

    /// Square icon button; `on` draws it switched on (solid green, dark icon).
    pub fn icon_button(&mut self, wid: u64, r: Rect, icon: Icon, on: bool) -> bool {
        let b = self.behave(wid, r);
        let th = self.th;
        let rad = self.radius().min(r.h / 3);
        // Flat look: an "on" icon is a toggle like every other one (grey with a
        // touch of green, underlined); tiny ones (channel eye / lock) skip the line.
        if FLAT && on {
            let col = if r.h >= 20 * self.m.s {
                self.flat_toggle(r, rad, true, b.hovered)
            } else {
                self.c.fill_round_rect(r, rad, crate::gfx::mix(th.button, th.accent, if b.hovered { 120 } else { 90 }));
                th.text
            };
            self.icon(r, icon, col);
            return b.clicked;
        }
        if on {
            self.c.fill_round_rect(r, rad, if b.hovered { th.accent_hover } else { th.accent });
        } else if b.held {
            self.c.fill_round_rect(r, rad, th.button_press);
        } else if b.hovered {
            self.c.fill_round_rect(r, rad, th.button_hover);
        }
        if !FLAT && (b.hovered || b.held) {
            self.outline(r, rad, true);
        }
        let col = if on { th.on_accent } else if b.hovered { th.text } else { th.text_dim };
        self.icon(r, icon, col);
        b.clicked
    }

    pub fn checkbox(&mut self, wid: u64, r: Rect, label: &str, value: &mut bool) -> bool {
        let b = self.behave(wid, r);
        #[cfg(test)]
        audit::label(wid, label);
        let th = self.th;
        let s = self.m.s;
        // Fixed box size so rows stay aligned; on = solid green + check.
        let box_sz = 14 * s;
        let bx = Rect::new(r.x, r.cy() - box_sz / 2, box_sz, box_sz);
        if *value {
            self.c.fill_round_rect(bx, 3 * s, if b.hovered { th.accent_hover } else { th.accent });
            if !FLAT {
                self.outline(bx, 3 * s, true);
            }
            self.icon(bx.shrink(s), Icon::Check, th.on_accent);
        } else {
            let off = if FLAT { th.button } else { th.panel_alt };
            self.c.fill_round_rect(bx, 3 * s, if b.hovered { th.button_hover } else { off });
            if !FLAT {
                self.outline(bx, 3 * s, b.hovered);
            }
        }
        let tr = Rect::new(bx.right() + 6 * s, r.y, r.w - box_sz - 6 * s, r.h);
        self.text_left(tr, label, th.text);
        if b.clicked {
            *value = !*value;
        }
        b.clicked
    }

    /// An option button (one of several, a round mark) with its label;
    /// true when clicked.
    pub fn radio(&mut self, wid: u64, r: Rect, label: &str, selected: bool) -> bool {
        let b = self.behave(wid, r);
        #[cfg(test)]
        audit::label(wid, label);
        let th = self.th;
        let s = self.m.s;
        let d = 12 * s;
        let bx = Rect::new(r.x, r.cy() - d / 2, d, d);
        let off = if FLAT { th.button } else { th.panel_alt };
        self.c.fill_round_rect(bx, d / 2, if b.hovered { th.button_hover } else { off });
        if !FLAT {
            self.outline(bx, d / 2, b.hovered || selected);
        }
        if selected {
            let dot = bx.shrink(3 * s);
            self.c.fill_round_rect(dot, dot.w / 2, if b.hovered { th.accent_hover } else { th.accent });
        }
        let tr = Rect::new(bx.right() + 6 * s, r.y, r.w - d - 6 * s, r.h);
        self.text_left(tr, label, th.text);
        b.clicked
    }

    /// Horizontal slider for a value in `0..=1`. Returns true while changed.
    /// (The scrubbers' look: see `scrubber`.)
    pub fn slider(&mut self, wid: u64, r: Rect, v: &mut f32) -> bool {
        let b = self.behave(wid, r);
        let hot = b.held || b.hovered;
        self.scrub_track(r, v.clamp(0.0, 1.0), hot, b.held, &[], 255, false);
        if b.held && r.w > 0 {
            let nv = ((self.inp.mx - r.x) as f32 / r.w as f32).clamp(0.0, 1.0);
            if (nv - *v).abs() > f32::EPSILON {
                *v = nv;
                return true;
            }
        }
        false
    }

    /// A position bar (the previews', full screen's): `r` is where it can be
    /// grabbed, the bar runs along its middle. The part played in the
    /// green-to-orange fade, a ringed knob, the bar thicker under the mouse,
    /// `look.marks` along it, and (`look.label`) the time where the mouse is
    /// in a bubble over it. The new position (0..1) while it is dragged.
    pub fn scrubber(&mut self, wid: u64, r: Rect, pos: f32, look: &ScrubLook) -> Option<f32> {
        let b = self.behave(wid, r);
        let hot = b.held || b.hovered;
        let alpha = (look.alpha.clamp(0.0, 1.0) * 255.0) as u32;
        if let (Some((u0, u1)), true) = (look.span, alpha > 0 && r.w > 0) {
            let s = self.m.s;
            let (x0, x1) = (r.x + (r.w as f32 * u0.clamp(0.0, 1.0)) as i32, r.x + (r.w as f32 * u1.clamp(0.0, 1.0)) as i32);
            let h = 12 * s;
            let band = Rect::new(x0, r.cy() - h / 2, (x1 - x0).max(2 * s), h);
            self.c.fill_round_rect(band, 2 * s, crate::gfx::with_alpha(self.th.orange, (110 * alpha / 255) as u8));
            for x in [band.x, band.right() - s.max(1)] {
                self.c.fill_rect(Rect::new(x, band.y, s.max(1), band.h), crate::gfx::with_alpha(self.th.orange, alpha as u8));
            }
        }
        self.scrub_track(r, pos.clamp(0.0, 1.0), hot, b.held, look.marks, alpha, look.over_picture);
        let at = |x: i32| if r.w > 0 { ((x - r.x) as f32 / r.w as f32).clamp(0.0, 1.0) } else { 0.0 };
        if hot && alpha > 0 {
            if let Some(label) = look.label {
                // The time under the mouse (where it is held: there).
                let u = at(self.inp.mx);
                let text = label(u);
                let s = self.m.s;
                let w = self.measure(&text) + 12 * s;
                let h = self.m.text_h() + 6 * s;
                let x = (r.x + (r.w as f32 * u) as i32 - w / 2).clamp(r.x - 4 * s, r.right() - w + 4 * s);
                let br = Rect::new(x, r.cy() - 8 * s - h, w, h);
                self.c.fill_round_rect(br, h / 2, crate::gfx::with_alpha(0, (200 * alpha / 255) as u8));
                self.text_center(br, &text, crate::gfx::with_alpha(0xFF_FFFF, alpha as u8));
            }
        }
        b.held.then(|| at(self.inp.mx))
    }

    /// A scrubber's or slider's bar in `r` at `pos` (0..1): `hot` thickens it
    /// and turns the knob's ring orange, `held` darkens the knob; marks
    /// (position, colour) as ticks across it; `alpha` for fading controls;
    /// `over_picture`: a light bar and a white knob that read over any video.
    fn scrub_track(&mut self, r: Rect, pos: f32, hot: bool, held: bool, marks: &[(f32, u32)], alpha: u32, over_picture: bool) {
        if alpha == 0 || r.w <= 0 {
            return;
        }
        let th = self.th;
        let s = self.m.s;
        let a = |c: u32| crate::gfx::with_alpha(c, (((c >> 24) & 255).max(1) * alpha / 255) as u8);
        let t = if hot { 6 * s } else { 4 * s };
        let track = Rect::new(r.x, r.cy() - t / 2, r.w, t);
        let bg = if over_picture {
            0x66FF_FFFF
        } else if th.dark {
            crate::gfx::with_alpha(th.text_dim, 0x40)
        } else {
            th.border | 0xFF00_0000
        };
        self.c.fill_round_rect(track, t / 2, a(bg));
        let fx = r.x + (r.w as f32 * pos) as i32;
        if fx > track.x {
            // Played: green, warming to orange at the knob (the outlines' fade).
            self.c.fill_round_rect(Rect::new(track.x, track.y, (fx - track.x).min(t), t), t / 2, a(th.accent | 0xFF00_0000));
            self.c.hline_fade(track.x + t / 2, fx, track.y, t, th.accent, th.orange, alpha);
        }
        for (m, col) in marks {
            let mx = r.x + (r.w as f32 * m.clamp(0.0, 1.0)) as i32;
            self.c.fill_rect(Rect::new(mx - s / 2, track.y - 2 * s, s.max(1), t + 4 * s), a(*col | 0xFF00_0000));
        }
        // The knob: filled, with a ring (orange while hovered or held).
        let kr = if hot { 7.5 } else { 6.0 } * s as f32;
        let (cx, cy) = (fx as f32, r.cy() as f32);
        let fill = if over_picture { 0xFFFF_FFFF } else if held { th.button_press | 0xFF00_0000 } else { th.button | 0xFF00_0000 };
        self.c.circle(cx, cy, kr, 0.0, a(fill));
        self.c.circle(cx, cy, kr, 1.5 * s as f32, a((if hot { th.orange } else { th.accent }) | 0xFF00_0000));
    }

    /// A progress bar in `r` (`frac` done): rounded, the done part in the
    /// green-to-orange fade, brighter while `hot` (it can be clicked).
    pub fn progress_bar(&mut self, r: Rect, frac: f32, hot: bool) {
        let th = self.th;
        let rad = (r.h / 2).max(1);
        self.c.fill_round_rect(r, rad, if hot { th.button_hover } else { th.button });
        let w = (r.w as f32 * frac.clamp(0.0, 1.0)) as i32;
        if w > 0 {
            self.c.fill_round_rect(Rect::new(r.x, r.y, w.min(r.h), r.h), rad, th.accent);
            self.c.hline_fade(r.x + rad, r.x + w, r.y, r.h, th.accent, th.orange, 255);
        }
        if !FLAT {
            self.outline(r, rad, hot);
        }
    }

    /// Section header with a disclosure chevron.
    pub fn section(&mut self, wid: u64, r: Rect, label: &str, open: &mut bool) {
        let b = self.behave(wid, r);
        let th = self.th;
        self.c.fill_rect(r, if b.hovered { th.button_hover } else { th.panel_header });
        let s = self.m.s;
        let ir = Rect::new(r.x + 2 * s, r.y, r.h, r.h);
        self.icon(ir.shrink(3 * s), if *open { Icon::ChevronDown } else { Icon::ChevronRight }, th.text_dim);
        self.text_left(Rect::new(ir.right(), r.y, r.w - ir.w - 4 * s, r.h), label, th.text);
        if b.clicked {
            *open = !*open;
        }
    }

    /// `section` with a "?" at the right end of its header row.
    pub fn section_help(&mut self, wid: u64, r: Rect, label: &str, open: &mut bool, title: &str, hint: &str) {
        let q = r.h;
        self.c.fill_rect(r, self.th.panel_header);
        self.section(wid, Rect::new(r.x, r.y, r.w - q, r.h), label, open);
        self.help(wid ^ 0x5EC7_10E1, Rect::new(r.right() - q, r.y, q, r.h), title, hint);
    }

    // ----- vector icons ----------------------------------------------------

    /// Icons are drawn on a 24 x 24 design grid, anti-aliased.
    pub fn icon(&mut self, r: Rect, icon: Icon, col: u32) {
        let sz = r.w.min(r.h);
        let b = r.center_sized(sz, sz);
        let inset = sz as f32 * 0.12;
        let mut p = Shape { v: Vec::new(), ox: b.x as f32 + inset, oy: b.y as f32 + inset, k: (sz as f32 - 2.0 * inset) / 24.0 };
        let mut faint: Option<Shape> = None;
        match icon {
            Icon::Play => p.poly(&[(7.0, 4.5), (19.5, 12.0), (7.0, 19.5)]),
            Icon::Pause => {
                p.rrect(5.5, 4.5, 4.5, 15.0, 1.0);
                p.rrect(14.0, 4.5, 4.5, 15.0, 1.0);
            }
            Icon::ToStart => {
                p.rrect(4.5, 5.0, 2.8, 14.0, 0.8);
                p.poly(&[(19.5, 5.0), (19.5, 19.0), (8.5, 12.0)]);
            }
            Icon::ToEnd => {
                p.rrect(16.7, 5.0, 2.8, 14.0, 0.8);
                p.poly(&[(4.5, 5.0), (4.5, 19.0), (15.5, 12.0)]);
            }
            Icon::StepBack => {
                p.poly(&[(12.0, 6.0), (12.0, 18.0), (3.5, 12.0)]);
                p.poly(&[(20.5, 6.0), (20.5, 18.0), (12.0, 12.0)]);
            }
            Icon::StepFwd => {
                p.poly(&[(3.5, 6.0), (3.5, 18.0), (12.0, 12.0)]);
                p.poly(&[(12.0, 6.0), (12.0, 18.0), (20.5, 12.0)]);
            }
            Icon::Close => {
                p.line(6.0, 6.0, 18.0, 18.0, 2.4);
                p.line(18.0, 6.0, 6.0, 18.0, 2.4);
            }
            Icon::Check => {
                p.line(5.0, 12.5, 10.0, 17.5, 2.6);
                p.line(10.0, 17.5, 19.5, 6.5, 2.6);
            }
            Icon::Pointer => p.poly(&[(6.0, 2.5), (6.0, 19.5), (10.2, 15.6), (13.2, 21.8), (16.2, 20.4), (13.3, 14.2), (19.0, 14.2)]),
            Icon::Razor => {
                // Scissors.
                p.ring(7.0, 17.0, 3.4, 1.8);
                p.ring(17.0, 17.0, 3.4, 1.8);
                p.line(8.8, 14.2, 16.5, 2.5, 2.0);
                p.line(15.2, 14.2, 7.5, 2.5, 2.0);
            }
            Icon::Zoom => {
                p.ring(10.0, 10.0, 6.5, 2.2);
                p.line(14.8, 14.8, 20.5, 20.5, 3.0);
            }
            Icon::Slip => {
                p.frame(2.5, 7.0, 19.0, 10.0, 1.7);
                p.line(7.0, 12.0, 17.0, 12.0, 1.7);
                p.poly(&[(5.0, 12.0), (8.5, 9.2), (8.5, 14.8)]);
                p.poly(&[(19.0, 12.0), (15.5, 9.2), (15.5, 14.8)]);
            }
            Icon::Ripple => {
                p.rrect(11.0, 3.5, 2.0, 17.0, 0.8);
                p.poly(&[(2.5, 12.0), (9.0, 6.5), (9.0, 17.5)]);
                p.poly(&[(21.5, 12.0), (15.0, 6.5), (15.0, 17.5)]);
            }
            Icon::Plus => {
                p.line(12.0, 5.0, 12.0, 19.0, 2.6);
                p.line(5.0, 12.0, 19.0, 12.0, 2.6);
            }
            Icon::Folder => p.poly(&[(3.0, 6.0), (9.5, 6.0), (11.5, 8.5), (21.0, 8.5), (21.0, 19.0), (3.0, 19.0)]),
            Icon::Gauge => {
                p.arc(12.0, 15.0, 8.0, -3.0, -0.14, 1.8);
                p.line(12.0, 15.0, 16.5, 9.0, 1.8);
                p.disc(12.0, 15.0, 1.8);
            }
            Icon::Diamond => p.poly(&[(12.0, 4.0), (19.0, 12.0), (12.0, 20.0), (5.0, 12.0)]),
            Icon::CropCorners => {
                p.line(7.0, 3.0, 7.0, 17.0, 1.8);
                p.line(7.0, 17.0, 21.0, 17.0, 1.8);
                p.line(3.0, 7.0, 17.0, 7.0, 1.8);
                p.line(17.0, 7.0, 17.0, 21.0, 1.8);
            }
            Icon::Speaker => {
                p.poly(&[(3.5, 9.0), (7.5, 9.0), (12.5, 4.5), (12.5, 19.5), (7.5, 15.0), (3.5, 15.0)]);
                p.arc(13.0, 12.0, 4.0, -0.9, 0.9, 1.8);
                p.arc(13.0, 12.0, 7.5, -0.9, 0.9, 1.8);
            }
            Icon::Eye => {
                p.lens(12.0, 12.0, 10.0, 6.5, 1.8);
                p.disc(12.0, 12.0, 3.2);
            }
            Icon::Lock => {
                p.rrect(5.0, 10.5, 14.0, 10.5, 1.8);
                p.arc(12.0, 10.5, 4.6, std::f32::consts::PI, std::f32::consts::TAU, 2.2);
            }
            Icon::Film => {
                p.frame(3.0, 4.0, 18.0, 16.0, 1.8);
                for i in 0..4 {
                    let y = 6.3 + i as f32 * 3.4;
                    p.rect(5.0, y, 2.0, 1.8);
                    p.rect(17.0, y, 2.0, 1.8);
                }
                p.rect(8.8, 6.0, 6.4, 12.0);
            }
            Icon::Wave => {
                for (i, h) in [3.0, 7.0, 12.0, 6.0, 10.0, 4.0, 8.0].iter().enumerate() {
                    let x = 4.0 + i as f32 * 2.7;
                    p.line(x, 12.0 - h / 2.0, x, 12.0 + h / 2.0, 1.8);
                }
            }
            Icon::Loop => {
                p.arc(12.0, 12.0, 7.0, 0.5, 5.6, 2.2);
                let (ax, ay) = (12.0 + 7.0 * 0.5f32.cos(), 12.0 + 7.0 * 0.5f32.sin());
                p.poly(&[(ax - 3.4, ay - 1.0), (ax + 3.4, ay - 1.0), (ax, ay + 3.6)]);
            }
            Icon::Magnet => {
                p.arc(12.0, 11.0, 5.5, 0.0, std::f32::consts::PI, 4.0);
                p.rect(4.5, 4.0, 4.0, 7.0);
                p.rect(15.5, 4.0, 4.0, 7.0);
                let mut f = p.blank();
                f.rect(4.5, 2.5, 4.0, 1.2);
                f.rect(15.5, 2.5, 4.0, 1.2);
                faint = Some(f);
            }
            Icon::ChevronRight => p.poly(&[(9.0, 6.0), (16.0, 12.0), (9.0, 18.0)]),
            Icon::ChevronDown => p.poly(&[(6.0, 9.0), (18.0, 9.0), (12.0, 16.0)]),
            Icon::AreaCut | Icon::AreaSuggest => {
                // A range in brackets with a flag: filled = to cut, open = suggested.
                for (x, d) in [(4.0f32, 3.0f32), (20.0, -3.0)] {
                    p.line(x, 6.0, x, 20.0, 1.8);
                    p.line(x, 6.0, x + d, 6.0, 1.8);
                    p.line(x, 20.0, x + d, 20.0, 1.8);
                }
                p.line(10.0, 4.0, 10.0, 17.0, 1.6);
                if icon == Icon::AreaCut {
                    p.poly(&[(10.5, 4.0), (17.5, 7.0), (10.5, 10.0)]);
                } else {
                    p.line(10.5, 4.2, 17.0, 7.0, 1.4);
                    p.line(17.0, 7.0, 10.5, 9.8, 1.4);
                }
            }
            Icon::Star => p.poly(&[(12.0, 3.5), (14.2, 9.4), (20.6, 9.7), (15.6, 13.7), (17.3, 19.8), (12.0, 16.3), (6.7, 19.8), (8.4, 13.7), (3.4, 9.7), (9.8, 9.4)]),
            Icon::Social => {
                // Portrait phone: body, screen, home bar — reads as vertical / Shorts.
                p.rrect(7.0, 2.0, 10.0, 20.0, 2.2);
                p.rrect(8.5, 4.5, 7.0, 13.5, 1.0);
                p.rrect(10.0, 19.0, 4.0, 1.4, 0.6);
            }
            Icon::Fullscreen | Icon::FullscreenExit => {
                // Four corners: pointing out (enter) or in (leave).
                let out = icon == Icon::Fullscreen;
                for (cx, cy, dx, dy) in [(4.0f32, 4.0f32, 1.0f32, 1.0f32), (20.0, 4.0, -1.0, 1.0), (4.0, 20.0, 1.0, -1.0), (20.0, 20.0, -1.0, -1.0)] {
                    let (x, y) = if out { (cx, cy) } else { (cx + dx * 5.0, cy + dy * 5.0) };
                    let (sx, sy) = if out { (dx, dy) } else { (-dx, -dy) };
                    p.line(x, y, x + sx * 5.0, y, 2.0);
                    p.line(x, y, x, y + sy * 5.0, 2.0);
                }
            }
            Icon::Mic => {
                p.rrect(9.0, 2.5, 6.0, 11.5, 3.0);
                p.arc(12.0, 10.5, 6.0, 0.0, std::f32::consts::PI, 1.8);
                p.line(12.0, 16.5, 12.0, 20.5, 1.8);
                p.line(8.0, 20.5, 16.0, 20.5, 1.8);
            }
            Icon::Captions => {
                p.frame(2.5, 5.5, 19.0, 13.0, 1.7);
                p.line(5.5, 11.0, 13.0, 11.0, 1.8);
                p.line(15.0, 11.0, 18.5, 11.0, 1.8);
                p.line(5.5, 14.5, 9.0, 14.5, 1.8);
                p.line(11.0, 14.5, 18.5, 14.5, 1.8);
            }
            Icon::Link => {
                p.ring(8.5, 12.0, 4.6, 1.9);
                p.ring(15.5, 12.0, 4.6, 1.9);
            }
            Icon::Unlink => {
                p.ring(6.5, 12.0, 4.0, 1.9);
                p.ring(17.5, 12.0, 4.0, 1.9);
                p.line(11.0, 6.0, 12.0, 3.5, 1.6);
                p.line(13.0, 18.0, 12.0, 20.5, 1.6);
            }
            Icon::Trash => {
                p.line(4.5, 6.5, 19.5, 6.5, 1.8);
                p.frame(9.0, 3.0, 6.0, 3.5, 1.5);
                p.frame(6.5, 8.5, 11.0, 12.5, 1.8);
                p.line(10.5, 11.5, 10.5, 18.0, 1.4);
                p.line(13.5, 11.5, 13.5, 18.0, 1.4);
            }
            Icon::Note => {
                p.line(14.0, 4.0, 14.0, 17.0, 2.4);
                p.line(14.0, 4.5, 19.5, 8.5, 2.4);
                p.rrect(6.0, 14.0, 9.2, 6.5, 3.2);
            }
            Icon::Camera => {
                p.frame(3.5, 6.5, 17.0, 13.0, 2.0);
                p.rrect(8.5, 3.5, 7.0, 3.5, 0.8);
                p.rrect(9.0, 10.0, 6.0, 6.0, 3.0);
            }
            Icon::Chain => {
                p.chain_link(8.6, 15.4);
                p.chain_link(15.4, 8.6);
            }
            Icon::ChainBroken => {
                p.chain_link(6.6, 17.4);
                p.chain_link(17.4, 6.6);
                for (a, b, c, d) in [(8.0, 8.0, 4.8, 4.8), (16.0, 16.0, 19.2, 19.2)] {
                    p.line(a, b, c, d, 1.8);
                }
            }
            Icon::LetterF => {
                p.line(11.0, 6.5, 11.0, 21.0, 3.2);
                p.line(10.0, 5.0, 17.0, 5.0, 3.2);
                p.line(6.5, 11.5, 16.0, 11.5, 3.0);
            }
            Icon::Marker => p.poly(&[(6.5, 4.0), (17.5, 4.0), (17.5, 14.0), (12.0, 20.0), (6.5, 14.0)]),
        }
        if let Some(f) = faint {
            self.c.fill_polys(&f.v, with_alpha(col, ((col >> 24) * 140 / 255).max(1) as u8));
        }
        self.c.fill_polys(&p.v, col);
    }
}

/// An icon being built on the 24-unit grid (`k` px per unit from `ox`, `oy`).
struct Shape {
    v: Vec<Vec<(f32, f32)>>,
    ox: f32,
    oy: f32,
    k: f32,
}

impl Shape {
    fn blank(&self) -> Shape {
        Shape { v: Vec::new(), ox: self.ox, oy: self.oy, k: self.k }
    }
    /// One long link of a chain around (`cx`, `cy`), leaning up to the right.
    fn chain_link(&mut self, cx: f32, cy: f32) {
        let (half, r) = (2.6f32, 3.1f32);
        let at = |k: usize| {
            // Round the outline: two half circles with straight sides between.
            let a = std::f32::consts::PI * (k % 16) as f32 / 7.0;
            let (a, along) = if k % 16 < 8 { (a - std::f32::consts::FRAC_PI_2, half) } else { (a - std::f32::consts::PI / 7.0 - std::f32::consts::FRAC_PI_2, -half) };
            let (u, v) = (along + r * a.cos(), r * a.sin());
            let q = std::f32::consts::FRAC_1_SQRT_2;
            (cx + (u + v) * q, cy + (v - u) * q)
        };
        for k in 0..16 {
            let ((x0, y0), (x1, y1)) = (at(k), at(k + 1));
            self.line(x0, y0, x1, y1, 2.0);
        }
    }
    /// Add a polygon (grid units); all fills share one direction, holes the other.
    fn push(&mut self, pts: Vec<(f32, f32)>, hole: bool) {
        let area: f32 = (0..pts.len()).map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            a.0 * b.1 - b.0 * a.1
        }).sum();
        let mut px: Vec<(f32, f32)> = pts.into_iter().map(|(x, y)| (self.ox + x * self.k, self.oy + y * self.k)).collect();
        if (area > 0.0) == hole {
            px.reverse();
        }
        self.v.push(px);
    }
    fn poly(&mut self, pts: &[(f32, f32)]) {
        self.push(pts.to_vec(), false);
    }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.push(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], false);
    }
    fn circle_pts(cx: f32, cy: f32, r: f32) -> Vec<(f32, f32)> {
        let n = 28;
        (0..n).map(|i| {
            let a = i as f32 / n as f32 * std::f32::consts::TAU;
            (cx + r * a.cos(), cy + r * a.sin())
        }).collect()
    }
    fn disc(&mut self, cx: f32, cy: f32, r: f32) {
        self.push(Self::circle_pts(cx, cy, r), false);
    }
    fn ring(&mut self, cx: f32, cy: f32, r: f32, w: f32) {
        self.push(Self::circle_pts(cx, cy, r + w / 2.0), false);
        self.push(Self::circle_pts(cx, cy, r - w / 2.0), true);
    }
    /// Rounded rectangle.
    fn rrect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let r = r.min(w / 2.0).min(h / 2.0);
        let mut pts = Vec::new();
        for (cx, cy, a0) in [(x + w - r, y + r, -std::f32::consts::FRAC_PI_2), (x + w - r, y + h - r, 0.0), (x + r, y + h - r, std::f32::consts::FRAC_PI_2), (x + r, y + r, std::f32::consts::PI)] {
            for i in 0..=6 {
                let a = a0 + i as f32 / 6.0 * std::f32::consts::FRAC_PI_2;
                pts.push((cx + r * a.cos(), cy + r * a.sin()));
            }
        }
        self.push(pts, false);
    }
    /// Rectangle outline of stroke width `t`.
    fn frame(&mut self, x: f32, y: f32, w: f32, h: f32, t: f32) {
        self.rrect(x, y, w, h, 1.5);
        self.push(vec![(x + t, y + t), (x + w - t, y + t), (x + w - t, y + h - t), (x + t, y + h - t)], true);
    }
    /// A stroke with round ends.
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, w: f32) {
        let (dx, dy) = (x1 - x0, y1 - y0);
        let len = (dx * dx + dy * dy).sqrt().max(1e-3);
        let (nx, ny) = (-dy / len * w / 2.0, dx / len * w / 2.0);
        self.push(vec![(x0 + nx, y0 + ny), (x1 + nx, y1 + ny), (x1 - nx, y1 - ny), (x0 - nx, y0 - ny)], false);
        self.disc(x0, y0, w / 2.0);
        self.disc(x1, y1, w / 2.0);
    }
    /// An arc stroke from angle a0 to a1 (radians, y down).
    fn arc(&mut self, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, w: f32) {
        let n = 20;
        let mut pts = Vec::new();
        for i in 0..=n {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            pts.push((cx + (r + w / 2.0) * a.cos(), cy + (r + w / 2.0) * a.sin()));
        }
        for i in (0..=n).rev() {
            let a = a0 + (a1 - a0) * i as f32 / n as f32;
            pts.push((cx + (r - w / 2.0) * a.cos(), cy + (r - w / 2.0) * a.sin()));
        }
        self.push(pts, false);
    }
    /// An eye-shaped outline (half width `rx`, half height `ry`).
    fn lens(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, w: f32) {
        let shape = |rx: f32, ry: f32| -> Vec<(f32, f32)> {
            let n = 16;
            let mut v = Vec::new();
            for i in 0..=n {
                let t = -1.0 + 2.0 * i as f32 / n as f32;
                v.push((cx + rx * t, cy - ry * (1.0 - t * t)));
            }
            for i in (1..n).rev() {
                let t = -1.0 + 2.0 * i as f32 / n as f32;
                v.push((cx + rx * t, cy + ry * (1.0 - t * t)));
            }
            v
        };
        self.push(shape(rx, ry), false);
        self.push(shape(rx - w * 1.6, ry - w), true);
    }
}

#[cfg(test)]
mod cursor_tests {
    /// Every tool cursor: see-through round its shapes, the arrow solid near
    /// its tip (the hotspot), the badge solid. TIEPHOID_CURSOR_OUT=<dir> writes
    /// them as .rgba (32 x 32) to look at.
    #[test]
    fn tool_cursors_are_see_through_round_a_solid_arrow_and_badge() {
        for k in 0..super::cursor_count() as u8 {
            let (px, n, hot) = super::cursor_art(k);
            assert_eq!((px.len(), n, hot), (32 * 32, 32, (1, 1)));
            let a = |x: usize, y: usize| px[y * n + x] >> 24;
            assert_eq!(a(31, 0), 0, "top-right corner see-through");
            assert_eq!(a(0, 31), 0, "bottom-left corner see-through");
            assert!(a(3, 8) > 200, "the arrow is solid");
            assert!(a(22, 22) > 200, "the badge is solid");
            if let Some(dir) = std::env::var_os("TIEPHOID_CURSOR_OUT") {
                let bytes: Vec<u8> = px.iter().flat_map(|p| [((p >> 16) & 255) as u8, ((p >> 8) & 255) as u8, (p & 255) as u8, (p >> 24) as u8]).collect();
                std::fs::write(std::path::Path::new(&dir).join(format!("cursor{k}.rgba")), bytes).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;

    #[test]
    fn scroll_bars_drag_and_jump() {
        let mut c = Canvas::new(400, 400);
        let mut st = UiState::default();
        let area = Rect::new(0, 0, 200, 100);
        let mut scroll = 0;
        let mut frame = |inp: &Input, st: &mut UiState, scroll: &mut i32| {
            let mut ui = Ui { c: &mut c, inp, st, th: &theme::DARK, m: Metrics::new(1), blocked: false };
            ui.vscroll(id("t-bar"), area, scroll, 1000, 40)
        };
        // Content 1000 high in 100: the thumb is 24 px (its minimum) at the top.
        let inner = frame(&Input::default(), &mut st, &mut scroll);
        assert!(inner.w < area.w, "room is left for the bar");
        let bx = area.right() - 6;
        // Press on the thumb and drag down half the track.
        let mut inp = Input { mx: bx, my: 5, inside: true, ..Default::default() };
        inp.down[0] = true;
        inp.pressed[0] = true;
        frame(&inp, &mut st, &mut scroll);
        assert_eq!(scroll, 0, "pressing the thumb doesn't jump");
        inp.pressed[0] = false;
        inp.my = 5 + (100 - 24) / 2;
        frame(&inp, &mut st, &mut scroll);
        assert!((scroll - 450).abs() <= 15, "half the track = half the scroll: {scroll}");
        inp.down[0] = false;
        inp.released[0] = true;
        frame(&inp, &mut st, &mut scroll);
        assert!(st.bar_drag.is_none());
        // Click near the bottom of the track: jumps there.
        let mut inp = Input { mx: bx, my: 95, inside: true, ..Default::default() };
        inp.down[0] = true;
        inp.pressed[0] = true;
        frame(&inp, &mut st, &mut scroll);
        assert!(scroll > 850, "{scroll}");
        // The wheel scrolls too.
        let inp = Input { mx: 50, my: 50, inside: true, wheel: 1.0, ..Default::default() };
        let before = scroll;
        frame(&inp, &mut st, &mut scroll);
        assert_eq!(scroll, before - 40);
    }
}

#[cfg(test)]
mod scrub_tests {
    use super::*;

    /// A scrubber reports where it is held, nothing when only hovered,
    /// and follows a drag past its ends without leaving 0..1.
    #[test]
    fn scrubbers_seek_where_held() {
        let mut c = Canvas::new(300, 60);
        let mut st = UiState::default();
        let bar = Rect::new(50, 20, 200, 20);
        let label = |u: f32| format!("{u:.2}");
        let look = ScrubLook { marks: &[(0.25, 0xFF00_FF00)], label: Some(&label), ..Default::default() };
        let mut frame = |inp: &Input, st: &mut UiState| {
            let mut ui = Ui { c: &mut c, inp, st, th: &theme::DARK, m: Metrics::new(1), blocked: false };
            ui.scrubber(id("t-scrub"), bar, 0.1, &look)
        };
        let hover = Input { mx: 150, my: 30, inside: true, ..Default::default() };
        assert_eq!(frame(&hover, &mut st), None, "hovering doesn't seek");
        let mut inp = Input { mx: 150, my: 30, inside: true, ..Default::default() };
        inp.down[0] = true;
        inp.pressed[0] = true;
        let at = frame(&inp, &mut st).expect("a press seeks");
        assert!((at - 0.5).abs() < 0.01, "{at}");
        inp.pressed[0] = false;
        inp.mx = 400;
        assert_eq!(frame(&inp, &mut st), Some(1.0), "dragged past the end: the end");
        inp.mx = -20;
        assert_eq!(frame(&inp, &mut st), Some(0.0));
        inp.down[0] = false;
        inp.released[0] = true;
        assert_eq!(frame(&inp, &mut st), None, "let go: no more seeking");
    }
}

#[cfg(test)]
mod tip_tests {
    use super::*;

    /// Tooltips show over things to use, not over plain labels, and never
    /// while tips are off (full screen).
    #[test]
    fn tips_only_over_things_to_use() {
        let mut c = Canvas::new(300, 100);
        let mut st = UiState::default();
        let inp = Input { mx: 20, my: 10, inside: true, ..Default::default() };
        let label = Rect::new(0, 0, 100, 20);
        // A plain label: no tip (this frame or the next).
        for _ in 0..2 {
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::DARK, m: Metrics::new(1), blocked: false };
            ui.tip(label, "a label");
            assert!(ui.st.tip.is_none(), "no tip over a label");
            ui.draw_tip();
        }
        // A button under the pointer: its tip shows.
        let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::DARK, m: Metrics::new(1), blocked: false };
        ui.button(id("t-btn"), label, "Go");
        ui.tip(label, "a button");
        assert_eq!(ui.st.tip.as_deref(), Some("a button"));
        ui.draw_tip();
        // Full screen: none at all.
        st.no_tips = true;
        let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &theme::DARK, m: Metrics::new(1), blocked: false };
        ui.button(id("t-btn"), label, "Go");
        ui.tip(label, "a button");
        assert!(ui.st.tip.is_none(), "no tips full screen");
    }
}
