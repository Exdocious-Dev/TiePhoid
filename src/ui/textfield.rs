// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Single-line text box with selection: typing replaces the selection;
//! Ctrl+A selects all; arrows / Home / End move (Shift extends the
//! selection, Ctrl moves by word); Backspace / Delete (Ctrl: a word).
//! Mouse: click puts the caret there, drag selects, Shift+click extends,
//! double-click selects a word.
//! Focus is the caller's (click inside to focus, click outside or Escape to leave).

use super::{Input, Ui};
use crate::gfx::{font, with_alpha, Rect};
use crate::platform::Key;

#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub text: String,
    /// Caret position in characters.
    pub caret: usize,
    /// Other end of the selection (None or == caret: nothing selected).
    pub anchor: Option<usize>,
    pub focused: bool,
    /// Selecting with the mouse (button held since a press in the box).
    pub dragging: bool,
    /// The last press (for double-click: select a word).
    pub last_press: Option<(std::time::Instant, usize)>,
    /// Several lines (`area`): Enter starts a new line, Up / Down move between
    /// lines, Home / End go to the line's ends (Ctrl: the text's).
    pub multiline: bool,
    /// The first line shown in an `area` (it scrolls to keep the caret in view).
    pub top: usize,
    /// Hidden typing (a pass phrase): every character shows as a star.
    pub masked: bool,
    /// An `area`'s lines lined up as they will look (by line: 0 left, 1
    /// centre, 2 right, 3 justified; lines past the end: left). Empty: all left.
    pub line_align: Vec<u8>,
    /// Words lined up on their own (as the title shows them).
    pub word_align: Vec<WordAlign>,
    /// The most characters it takes (0: 200, an `area` 2000).
    pub max: usize,
    /// An `area` whose long lines go on below instead of off the edge.
    pub wrap: bool,
    /// Where those go on (characters), and for which text, width and scale.
    pub broken: (Vec<usize>, String, i32, i32),
    /// Ctrl+Z / Ctrl+Y: the text (and caret) before each change, and after
    /// each undone one. Typing a word is one step.
    pub undo: Vec<(String, usize)>,
    pub redo: Vec<(String, usize)>,
    /// The last change was typing in the middle of a word (more typing joins it).
    pub in_word: bool,
    /// An `area` with line numbers in a column on the left: one per line
    /// (Enter), none on the rows a long line goes on to.
    pub numbers: bool,
    /// Where the caret and text were when the area last followed the caret
    /// (it scrolls to it only after a change, so the wheel and bar can look elsewhere).
    pub followed: (usize, usize),
}

/// Each shown row's line (counting from 0) when the row starts that line;
/// None for the rows a long line goes on to.
pub fn row_numbers(chars: &[char], starts: &[(usize, usize)]) -> Vec<Option<usize>> {
    let mut line = 0;
    starts
        .iter()
        .map(|&(ls, _)| {
            if ls == 0 {
                Some(0)
            } else if chars[ls - 1] == '\n' {
                line += 1;
                Some(line)
            } else {
                None
            }
        })
        .collect()
}

/// The most undo steps a box keeps.
const UNDO_STEPS: usize = 200;

/// The places (in characters) where lines of `chars` go on below, for `w` pixels.
fn wrap_at(chars: &[char], w: i32, s: i32) -> Vec<usize> {
    let mut out = Vec::new();
    // The line's start, the place after its last space, its text so far.
    let (mut from, mut space, mut line) = (0, 0, String::new());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            (from, space) = (i + 1, i + 1);
            line.clear();
            i += 1;
            continue;
        }
        line.push(c);
        // (A space at the edge may hang over it.)
        if c != ' ' && i > from && font::measure(&line, s) > w {
            let at = if space > from { space } else { i };
            out.push(at);
            (from, space) = (at, at);
            line.clear();
            i = at;
            continue;
        }
        if c == ' ' {
            space = i + 1;
        }
        i += 1;
    }
    out
}

/// Every line shown, as (start, end) in characters.
fn lines_of(chars: &[char], broken: &[usize]) -> Vec<(usize, usize)> {
    let mut v = Vec::new();
    let mut from = 0;
    let mut b = broken.iter().peekable();
    for i in 0..=chars.len() {
        while b.next_if(|x| **x == i).is_some() {
            v.push((from, i));
            from = i;
        }
        if chars.get(i).is_none_or(|c| *c == '\n') {
            v.push((from, i));
            from = i + 1;
        }
    }
    v
}

/// Words lined up on their own in a text box: characters `a..b`, at the
/// left (0), middle (1) or right (2) of the box, shifted by `shift` letter sizes.
pub type WordAlign = (usize, usize, u8, f32);

/// Where each character of line `ls..le` starts and how wide it is, from the
/// box's left edge, as the title shows them: the line lined up by `align` (0
/// left, 1 centre, 2 right, 3 spread to the width unless it is the `last`
/// line) in `w` pixels, and the words in `lifts` taken out of it and put at
/// the box's edge or middle. (Places for the caret: `le - ls + 1`, the last
/// after the last character.)
fn line_xs(chars: &[char], ls: usize, le: usize, align: u8, last: bool, w: i32, s: i32, lifts: &[WordAlign]) -> (Vec<i32>, Vec<i32>) {
    let n = le - ls;
    let lift_of = |k: usize| lifts.iter().position(|l| ls + k >= l.0 && ls + k < l.1 && l.2 < 3);
    let room = w - 2 * s;
    let mut xs = vec![0; n + 1];
    let mut ws = vec![0; n];
    // The line without the lifted words.
    let flow: Vec<usize> = (0..n).filter(|&k| lift_of(k).is_none()).collect();
    let mut buf = String::new();
    let mut fx = Vec::with_capacity(flow.len() + 1);
    fx.push(0);
    for &k in &flow {
        buf.push(chars[ls + k]);
        fx.push(font::measure(&buf, s));
    }
    let fw = *fx.last().unwrap_or(&0);
    let free = (room - fw).max(0);
    let spaces = flow.iter().filter(|&&k| chars[ls + k] == ' ').count() as i32;
    let (start, spread) = match align {
        1 => (free / 2, false),
        2 => (free, false),
        3 if !last && spaces > 0 => (0, true),
        _ => (0, false),
    };
    let mut seen = 0;
    for (f, &k) in flow.iter().enumerate() {
        let extra = if spread { free * seen / spaces } else { 0 };
        xs[k] = start + fx[f] + extra;
        ws[k] = fx[f + 1] - fx[f];
        if chars[ls + k] == ' ' {
            seen += 1;
            if spread {
                ws[k] += free * seen / spaces - free * (seen - 1) / spaces;
            }
        }
    }
    // The lifted words, run by run.
    let em = font::measure("M", s).max(1) as f32;
    let mut k = 0;
    while k < n {
        let Some(li) = lift_of(k) else {
            k += 1;
            continue;
        };
        let e = (k..n).find(|&j| lift_of(j) != Some(li)).unwrap_or(n);
        let run: String = chars[ls + k..ls + e].iter().collect();
        let rw = font::measure(&run, s);
        let (_, _, a, shift) = lifts[li];
        let x = match a {
            0 => 0,
            1 => (room - rw) / 2,
            _ => room - rw,
        } + (shift * em).round() as i32;
        let x = x.clamp(0, (room - rw).max(0));
        let mut buf = String::new();
        let mut px = 0;
        for j in k..e {
            buf.push(chars[ls + j]);
            let nx = font::measure(&buf, s);
            xs[j] = x + px;
            ws[j] = nx - px;
            px = nx;
        }
        k = e;
    }
    xs[n] = if n == 0 { start } else { xs[n - 1] + ws[n - 1] };
    (xs, ws)
}

impl TextField {
    /// The text as drawn: stars for a hidden field (one per character, so the
    /// caret and selection line up with the real text).
    pub fn shown(&self) -> String {
        if self.masked {
            "*".repeat(self.text.chars().count())
        } else {
            self.text.clone()
        }
    }
}

/// (start, end) in chars of the line holding char position `pos`; `broken`:
/// where long lines go on below (the end is then before the last character,
/// as the place after it is the next line's start).
fn line_of(chars: &[char], broken: &[usize], pos: usize) -> (usize, usize) {
    let pos = pos.min(chars.len());
    let start = chars[..pos].iter().rposition(|c| *c == '\n').map_or(0, |i| i + 1);
    let end = chars[pos..].iter().position(|c| *c == '\n').map_or(chars.len(), |i| pos + i);
    let start = broken.iter().copied().filter(|b| *b <= pos).max().map_or(start, |b| b.max(start));
    let end = broken.iter().copied().filter(|b| *b > pos).min().map_or(end, |b| (b - 1).min(end));
    (start, end)
}

/// Whether a focused caret shows now: solid while typing, then blinking
/// (530 ms on / off) once typing has stopped for half a second.
pub fn caret_on(ui: &mut Ui) -> bool {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    if !ui.inp.keys.is_empty() || !ui.inp.text.is_empty() || ui.inp.pressed[0] {
        ui.st.typed_at = Some(now);
    }
    ui.st.caret_shown = true;
    let idle = ui.st.typed_at.map_or(Duration::from_secs(9), |t| now - t);
    if idle < Duration::from_millis(500) {
        return true;
    }
    ((idle.as_millis() - 500) / 530).is_multiple_of(2)
}

/// Milliseconds until a shown caret next turns on / off (None: no caret drawn).
pub fn caret_wake(st: &super::UiState) -> Option<u32> {
    if !st.caret_shown {
        return None;
    }
    let idle = st.typed_at.map_or(9000, |t| t.elapsed().as_millis() as u64);
    Some(if idle < 500 { 500 - idle } else { 530 - (idle - 500) % 530 } as u32 + 5)
}

/// What happened to a field this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldEvent {
    pub changed: bool,
    pub enter: bool,
    /// Tab pressed (Shift: backwards): move to the next field.
    pub tab: Option<bool>,
}

/// Spaces off both ends (a pasted link often has some).
fn trim_chars(v: &[char]) -> &[char] {
    let s = v.iter().position(|c| !c.is_whitespace()).unwrap_or(v.len());
    let e = v.iter().rposition(|c| !c.is_whitespace()).map_or(s, |i| i + 1);
    &v[s..e]
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Start of the word before `i` (skipping spaces / punctuation first).
fn word_left(chars: &[char], mut i: usize) -> usize {
    while i > 0 && !is_word(chars[i - 1]) {
        i -= 1;
    }
    while i > 0 && is_word(chars[i - 1]) {
        i -= 1;
    }
    i
}

/// End of the word after `i`.
fn word_right(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && !is_word(chars[i]) {
        i += 1;
    }
    while i < chars.len() && is_word(chars[i]) {
        i += 1;
    }
    i
}

impl TextField {
    pub fn set(&mut self, s: &str) {
        self.text = s.to_string();
        self.caret = self.text.chars().count();
        self.anchor = None;
        self.in_word = false;
    }

    /// `s` put in at the caret, over the selection if there is one.
    pub fn insert(&mut self, s: &str) {
        let mut chars: Vec<char> = self.text.chars().collect();
        let mut at = self.caret.min(chars.len());
        if let Some((a, b)) = self.selection() {
            let (a, b) = (a.min(chars.len()), b.min(chars.len()));
            chars.drain(a..b);
            at = a;
        }
        let add: Vec<char> = s.chars().collect();
        let n = add.len();
        chars.splice(at..at, add);
        self.text = chars.into_iter().collect();
        self.caret = at + n;
        self.anchor = None;
    }

    /// Everything selected (e.g. a field just focused for renaming).
    pub fn select_all(&mut self) {
        self.caret = self.text.chars().count();
        self.anchor = Some(0);
    }

    /// The selected range (start, end) in chars, if any.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        if a == self.caret {
            None
        } else {
            Some((a.min(self.caret), a.max(self.caret)))
        }
    }

    /// Apply this frame's typing (only call while focused).
    pub fn edit(&mut self, inp: &Input, max_chars: usize) -> FieldEvent {
        let mut ev = FieldEvent::default();
        let before = (self.text.clone(), self.caret);
        // Undo / redo this frame (their change isn't a step of its own).
        let mut history = false;
        let broken = if self.wrap { self.broken.0.clone() } else { Vec::new() };
        let mut chars: Vec<char> = self.text.chars().collect();
        self.caret = self.caret.min(chars.len());
        if let Some(a) = self.anchor {
            self.anchor = Some(a.min(chars.len()));
        }
        // Remove the selection (returns true if there was one).
        let cut = |chars: &mut Vec<char>, caret: &mut usize, anchor: &mut Option<usize>| -> bool {
            let sel = anchor.filter(|a| *a != *caret).map(|a| (a.min(*caret), a.max(*caret)));
            *anchor = None;
            match sel {
                Some((s, e)) => {
                    chars.drain(s..e);
                    *caret = s;
                    true
                }
                None => false,
            }
        };
        for (k, m) in &inp.keys {
            let n = chars.len();
            // Moving: Shift keeps / starts a selection, otherwise it ends.
            let move_to = |to: usize, caret: &mut usize, anchor: &mut Option<usize>| {
                if m.shift {
                    if anchor.is_none() {
                        *anchor = Some(*caret);
                    }
                } else {
                    *anchor = None;
                }
                *caret = to;
            };
            match k {
                Key::Char('a') if m.ctrl => {
                    self.anchor = Some(0);
                    self.caret = n;
                }
                // Undo (Ctrl+Z) and redo (Ctrl+Y, Ctrl+Shift+Z).
                Key::Char('z' | 'Z' | 'y' | 'Y') if m.ctrl && !m.alt => {
                    let back = matches!(k, Key::Char('z' | 'Z')) && !m.shift;
                    let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
                    if let Some((text, caret)) = from.pop() {
                        to.push((chars.iter().collect(), self.caret));
                        chars = text.chars().collect();
                        self.caret = caret.min(chars.len());
                        self.anchor = None;
                        self.in_word = false;
                        history = true;
                        ev.changed = true;
                    }
                }
                // Copy / cut the selection to the system clipboard (not from a
                // hidden pass phrase); Ctrl+V's text comes as `inp.paste`.
                Key::Char('c' | 'C' | 'x' | 'X') if m.ctrl && !m.alt => {
                    let sel = self.anchor.filter(|a| *a != self.caret).map(|a| (a.min(self.caret).min(n), a.max(self.caret).min(n)));
                    if let (Some((s, e)), false) = (sel, self.masked) {
                        crate::platform::copy_text(&chars[s..e].iter().collect::<String>());
                        if matches!(k, Key::Char('x' | 'X')) {
                            cut(&mut chars, &mut self.caret, &mut self.anchor);
                            ev.changed = true;
                        }
                    }
                }
                Key::Left => {
                    let to = if m.ctrl {
                        word_left(&chars, self.caret)
                    } else if !m.shift && self.selection().is_some() {
                        self.selection().map_or(self.caret, |(s, _)| s)
                    } else {
                        self.caret.saturating_sub(1)
                    };
                    move_to(to, &mut self.caret, &mut self.anchor);
                }
                Key::Right => {
                    let to = if m.ctrl {
                        word_right(&chars, self.caret)
                    } else if !m.shift && self.selection().is_some() {
                        self.selection().map_or(self.caret, |(_, e)| e)
                    } else {
                        (self.caret + 1).min(n)
                    };
                    move_to(to, &mut self.caret, &mut self.anchor);
                }
                Key::Home if self.multiline && !m.ctrl => {
                    let (ls, _) = line_of(&chars, &broken, self.caret);
                    move_to(ls, &mut self.caret, &mut self.anchor);
                }
                Key::End if self.multiline && !m.ctrl => {
                    let (_, le) = line_of(&chars, &broken, self.caret);
                    move_to(le, &mut self.caret, &mut self.anchor);
                }
                Key::Home => move_to(0, &mut self.caret, &mut self.anchor),
                Key::End => move_to(n, &mut self.caret, &mut self.anchor),
                Key::Up | Key::Down if self.multiline => {
                    let (ls, le) = line_of(&chars, &broken, self.caret);
                    let col = self.caret - ls;
                    let to = if *k == Key::Up {
                        if ls == 0 {
                            0
                        } else {
                            let (ps, pe) = line_of(&chars, &broken, ls - 1);
                            ps + col.min(pe - ps)
                        }
                    } else if le >= n {
                        n
                    } else {
                        let (ns, ne) = line_of(&chars, &broken, le + 1);
                        ns + col.min(ne - ns)
                    };
                    move_to(to, &mut self.caret, &mut self.anchor);
                }
                Key::Enter if self.multiline => {
                    cut(&mut chars, &mut self.caret, &mut self.anchor);
                    if chars.len() < max_chars {
                        chars.insert(self.caret, '\n');
                        self.caret += 1;
                    }
                    ev.changed = true;
                }
                Key::Backspace => {
                    if !cut(&mut chars, &mut self.caret, &mut self.anchor) && self.caret > 0 {
                        let from = if m.ctrl { word_left(&chars, self.caret) } else { self.caret - 1 };
                        chars.drain(from..self.caret);
                        self.caret = from;
                    }
                    ev.changed = true;
                }
                Key::Delete => {
                    if !cut(&mut chars, &mut self.caret, &mut self.anchor) && self.caret < n {
                        let to = if m.ctrl { word_right(&chars, self.caret) } else { self.caret + 1 };
                        chars.drain(self.caret..to);
                    }
                    ev.changed = true;
                }
                Key::Enter => ev.enter = true,
                Key::Tab => ev.tab = Some(m.shift),
                Key::Escape => self.focused = false,
                _ => {}
            }
        }
        // Typed characters after the keys; they replace a selection.
        let typed: Vec<char> = inp.text.chars().filter(|c| !c.is_control()).collect();
        let ctrl_held = inp.keys.iter().any(|(_, m)| m.ctrl);
        if !typed.is_empty() && !ctrl_held {
            cut(&mut chars, &mut self.caret, &mut self.anchor);
            for c in typed {
                if chars.len() < max_chars {
                    chars.insert(self.caret, c);
                    self.caret += 1;
                }
            }
            ev.changed = true;
        }
        // Pasted text over the selection: one line in a one-line box (line
        // breaks and tabs as spaces), as much as fits.
        if !inp.paste.is_empty() {
            let pasted: String = inp.paste.replace("\r\n", "\n").replace('\r', "\n");
            let pasted: Vec<char> = pasted
                .chars()
                .map(|c| if c == '\t' || (c == '\n' && !self.multiline) { ' ' } else { c })
                .filter(|c| *c == '\n' || !c.is_control())
                .collect();
            let pasted: &[char] = if self.multiline { &pasted } else { trim_chars(&pasted) };
            cut(&mut chars, &mut self.caret, &mut self.anchor);
            for &c in pasted {
                if chars.len() >= max_chars {
                    break;
                }
                chars.insert(self.caret, c);
                self.caret += 1;
            }
            ev.changed = true;
        }
        if ev.changed {
            self.text = chars.into_iter().collect();
            // A step to undo: what it was before (typing on in a word joins the last).
            let only_typing = inp.paste.is_empty() && !inp.text.is_empty() && inp.keys.iter().all(|(k, _)| matches!(k, Key::Char(_)) && !matches!(k, Key::Char(' ')));
            if !history && self.text != before.0 {
                if !(only_typing && self.in_word) {
                    self.undo.push(before);
                    if self.undo.len() > UNDO_STEPS {
                        self.undo.remove(0);
                    }
                }
                self.redo.clear();
                self.in_word = only_typing && !inp.text.ends_with(char::is_whitespace);
            }
        }
        ev
    }

    /// Draw `text` (scrolled so the caret shows) with the selection and caret
    /// into `tr`; `suffix` is drawn faint after the text (e.g. ".tieproj").
    pub fn draw_text(&self, ui: &mut Ui, tr: Rect, hint: &str, suffix: &str) {
        let th = ui.th;
        let s = ui.s();
        let ty = ui.m.text_y(tr);
        ui.c.push_clip(tr);
        let text = self.shown();
        let upto = |n: usize| -> i32 {
            let t: String = text.chars().take(n).collect();
            ui.measure(&t)
        };
        let cx = upto(self.caret);
        let shift = (cx - (tr.w - 4 * s)).max(0);
        if text.is_empty() && !self.focused {
            ui.text(tr.x, ty, hint, th.text_faint);
        } else {
            if let (true, Some((a, b))) = (self.focused, self.selection()) {
                let (xa, xb) = (upto(a), upto(b));
                ui.c.fill_rect(Rect::new(tr.x - shift + xa, ty - 2 * s, xb - xa, font::line_height(s)), with_alpha(th.accent, 140));
            }
            ui.text(tr.x - shift, ty, &text, th.text);
            if !suffix.is_empty() && !text.is_empty() {
                let nw = ui.measure(&text);
                ui.text(tr.x - shift + nw, ty, suffix, th.text_faint);
            }
        }
        if self.focused && caret_on(ui) {
            ui.c.fill_rect(Rect::new(tr.x - shift + cx, ty - 2 * s, s + s / 2, font::line_height(s)), th.text);
        }
        ui.c.pop_clip();
    }

    /// Mouse selection in the text drawn in `tr` (as `draw_text` lays it out).
    pub fn mouse(&mut self, ui: &mut Ui, tr: Rect) {
        if !self.focused {
            self.dragging = false;
            return;
        }
        let s = ui.s();
        let chars: Vec<char> = self.shown().chars().collect();
        // x of each caret position, as drawn.
        let mut xs = Vec::with_capacity(chars.len() + 1);
        let mut buf = String::new();
        xs.push(0);
        for ch in &chars {
            buf.push(*ch);
            xs.push(ui.measure(&buf));
        }
        let shift = (xs[self.caret.min(chars.len())] - (tr.w - 4 * s)).max(0);
        let at = |x: i32| -> usize {
            let rel = x - tr.x + shift;
            (0..xs.len()).min_by_key(|i| (xs[*i] - rel).abs()).unwrap_or(0)
        };
        let (mx, my) = (ui.inp.mx, ui.inp.my);
        if ui.inp.pressed[0] && tr.contains(mx, my.clamp(tr.y, tr.bottom() - 1)) && ui.hover(Rect::new(tr.x - 6 * s, tr.y, tr.w + 12 * s, tr.h)) {
            let i = at(mx);
            let now = std::time::Instant::now();
            let double = self.last_press.is_some_and(|(t, j)| j == i && now.duration_since(t).as_millis() < 450);
            self.last_press = Some((now, i));
            if double {
                // The word around i.
                let word = |c: char| c.is_alphanumeric() || c == '\'' || c == '_';
                let mut a = i.min(chars.len());
                while a > 0 && word(chars[a - 1]) {
                    a -= 1;
                }
                let mut b = i.min(chars.len());
                while b < chars.len() && word(chars[b]) {
                    b += 1;
                }
                self.anchor = Some(a);
                self.caret = b;
                self.dragging = false;
            } else if ui.inp.mods.shift {
                if self.anchor.is_none() {
                    self.anchor = Some(self.caret);
                }
                self.caret = i;
                self.dragging = true;
            } else {
                self.anchor = Some(i);
                self.caret = i;
                self.dragging = true;
            }
        } else if self.dragging {
            if ui.inp.down[0] {
                self.caret = at(mx);
            } else {
                self.dragging = false;
            }
        }
    }

    /// Every line shown (start, end), with long ones broken when `wrap` is on.
    fn lay_lines(&mut self, chars: &[char], w: i32, s: i32) -> Vec<(usize, usize)> {
        if !self.wrap {
            return lines_of(chars, &[]);
        }
        if self.broken.1 != self.text || (self.broken.2, self.broken.3) != (w, s) {
            self.broken = (wrap_at(chars, w - 4 * s, s), self.text.clone(), w, s);
        }
        lines_of(chars, &self.broken.0)
    }

    /// A box of several lines in `r` (Enter: a new line). Focus, typing and
    /// mouse selection as `ui`.
    pub fn area(&mut self, ui: &mut Ui, r: Rect, hint: &str) -> FieldEvent {
        self.multiline = true;
        let ring_k = self.ring(ui, r);
        let th = ui.th;
        let s = ui.s();
        let hovered = ui.hover(r);
        if ui.inp.pressed[0] {
            let was = self.focused;
            self.focused = hovered;
            if self.focused && !was {
                self.caret = self.text.chars().count();
                self.anchor = None;
            }
        }
        let mut inner = r.shrink_xy(6 * s, 4 * s);
        // (The line numbers' column, wide enough for the highest.)
        let n_lines = self.text.chars().filter(|c| *c == '\n').count() + 1;
        let gutter = if self.numbers { ui.measure(&n_lines.max(10).to_string()) + 10 * s } else { 0 };
        inner = Rect::new(inner.x + gutter, inner.y, (inner.w - gutter).max(1), inner.h);
        let lh = font::line_height(s) + 2 * s;
        let rows = (inner.h / lh).max(1) as usize;
        let chars: Vec<char> = self.text.chars().collect();
        let mut starts = self.lay_lines(&chars, inner.w, s);
        // More lines than it shows: a scroll bar at the right (the text a little narrower).
        let bw = ui.bar_w();
        let scrolls = starts.len() > rows && inner.w > 3 * bw;
        if scrolls {
            inner.w -= bw;
            starts = self.lay_lines(&chars, inner.w, s);
        }
        let aligns = self.line_align.clone();
        let lifts = self.word_align.clone();
        // A row's alignment is its line's (a long line's rows all follow it).
        let xs_of = |chars: &[char], starts: &[(usize, usize)], li: usize| -> (Vec<i32>, Vec<i32>) {
            let (ls, le) = starts[li];
            let line = chars[..ls].iter().filter(|c| **c == '\n').count();
            line_xs(chars, ls, le, aligns.get(line).copied().unwrap_or(0), li + 1 == starts.len(), inner.w, s, &lifts)
        };
        // Mouse: the line under the pointer, then the nearest caret place on it.
        if self.focused {
            let (mx, my) = (ui.inp.mx, ui.inp.my);
            let pos_at = |_ui: &Ui, top: usize| -> usize {
                let li = (top + ((my - inner.y).max(0) / lh) as usize).min(starts.len() - 1);
                let (xs, ws) = xs_of(&chars, &starts, li);
                // The caret place nearest the pointer: before a character (its
                // left half) or after it.
                let x = mx - inner.x;
                let n = ws.len();
                let k = (0..n).min_by_key(|&k| (xs[k] + ws[k] / 2 - x).abs()).map_or(0, |k| if x < xs[k] + ws[k] / 2 { k } else { k + 1 });
                starts[li].0 + k.min(n)
            };
            if ui.inp.pressed[0] && hovered && mx < inner.right() + 3 * s {
                let i = pos_at(ui, self.top);
                let now = std::time::Instant::now();
                let double = self.last_press.is_some_and(|(t, j)| j == i && now.duration_since(t).as_millis() < 450);
                self.last_press = Some((now, i));
                if double {
                    let word = |c: char| c.is_alphanumeric() || c == '\'' || c == '_';
                    let (mut a, mut b) = (i, i);
                    while a > 0 && word(chars[a - 1]) {
                        a -= 1;
                    }
                    while b < chars.len() && word(chars[b]) {
                        b += 1;
                    }
                    (self.anchor, self.caret, self.dragging) = (Some(a), b, false);
                } else {
                    if !ui.inp.mods.shift || self.anchor.is_none() {
                        self.anchor = Some(if ui.inp.mods.shift { self.caret } else { i });
                    }
                    self.caret = i;
                    self.dragging = true;
                }
            } else if self.dragging {
                if ui.inp.down[0] {
                    self.caret = pos_at(ui, self.top);
                } else {
                    self.dragging = false;
                }
            }
        } else {
            self.dragging = false;
        }
        let ev = if self.focused { self.edit(ui.inp, if self.max > 0 { self.max } else { 2000 }) } else { FieldEvent::default() };
        if let Some(back) = ev.tab {
            ui.st.ring.tabbed(ring_k, back);
        }
        // (Typing may have changed the text: lay it out again.)
        let chars: Vec<char> = self.text.chars().collect();
        let starts = self.lay_lines(&chars, inner.w, s);
        let line_at = |pos: usize| starts.iter().rposition(|st| st.0 <= pos).unwrap_or(0);
        let cl = line_at(self.caret.min(chars.len()));
        // The caret moved or the text changed: keep the caret in view.
        let now = (self.caret, chars.len());
        if now != self.followed || self.dragging {
            self.followed = now;
            if cl < self.top {
                self.top = cl;
            } else if cl >= self.top + rows {
                self.top = cl + 1 - rows;
            }
        }
        // A well with the border fade; turned round while typing or hovered.
        ui.c.fill_round_rect(r, 4 * s, well(th));
        ui.outline(r, 4 * s, self.focused || hovered);
        if scrolls {
            // The wheel over it and the bar scroll it a line at a time.
            let mut px = self.top as i32 * lh;
            let content = starts.len() as i32 * lh + (r.h - rows as i32 * lh);
            let wid = super::id_n("tf-scroll", self as *const TextField as usize);
            ui.vscroll(wid, Rect::new(r.x, r.y + 2 * s, r.w - 2 * s, r.h - 4 * s), &mut px, content, lh * 3);
            self.top = ((px + lh / 2) / lh).max(0) as usize;
        }
        self.top = self.top.min(starts.len().saturating_sub(rows.min(starts.len())));
        ui.c.push_clip(inner);
        // Lined-up lines: faint guides at the edges and the middle.
        if self.line_align.iter().any(|a| *a > 0) || !self.word_align.is_empty() {
            let g = with_alpha(th.text_faint, 40);
            for x in [inner.x, inner.x + inner.w / 2, inner.right() - 1] {
                ui.c.fill_rect(Rect::new(x, inner.y, 1, inner.h), g);
            }
        }
        if chars.is_empty() && !self.focused {
            ui.text(inner.x, inner.y + s, hint, th.text_faint);
        }
        let sel = self.selection();
        for li in self.top..(self.top + rows).min(starts.len()) {
            let (ls, le) = starts[li];
            let y = inner.y + (li - self.top) as i32 * lh;
            let (xs, ws) = xs_of(&chars, &starts, li);
            let wd = |p: usize| xs[(p - ls).min(xs.len() - 1)];
            // The selection: each selected character (lifted words sit apart),
            // and a little past the end when it runs on to the next line.
            if let (true, Some((a, b))) = (self.focused, sel) {
                for p in a.max(ls)..b.min(le) {
                    let k = p - ls;
                    ui.c.fill_rect(Rect::new(inner.x + xs[k], y, ws[k].max(1), lh), with_alpha(th.accent, 140));
                }
                if a <= le && b > le {
                    ui.c.fill_rect(Rect::new(inner.x + wd(le), y, 4 * s, lh), with_alpha(th.accent, 140));
                }
            }
            // In runs that sit side by side (a justified line's spaces grow,
            // lifted words sit apart).
            let mut k = ls;
            while k < le {
                let mut e = k + 1;
                while e < le && chars[e - 1] != ' ' && xs[e - ls] == xs[e - 1 - ls] + ws[e - 1 - ls] {
                    e += 1;
                }
                let run: String = chars[k..e].iter().collect();
                if !run.trim().is_empty() {
                    ui.text(inner.x + xs[k - ls], y + s, run.trim_end(), th.text);
                }
                k = e;
            }
            if self.focused && li == cl && caret_on(ui) {
                let cx = wd(self.caret);
                ui.c.fill_rect(Rect::new(inner.x + cx, y, s + s / 2, lh), th.text);
            }
        }
        ui.c.pop_clip();
        if self.numbers {
            // The line numbers: on the first row of each line (the rows a long
            // line goes on to have none); the caret's line brighter.
            let gx = r.x + 4 * s;
            ui.c.vline(inner.x - 5 * s, inner.y, inner.bottom(), 1, with_alpha(th.text_faint, 70));
            let caret_line = chars[..self.caret.min(chars.len())].iter().filter(|c| **c == '\n').count();
            let numbered = row_numbers(&chars, &starts);
            for li in self.top..(self.top + rows).min(starts.len()) {
                let Some(line) = numbered[li] else { continue };
                let t = (line + 1).to_string();
                let y = inner.y + (li - self.top) as i32 * lh;
                let x = inner.x - 9 * s - ui.measure(&t);
                ui.text(x.max(gx), y + s, &t, if self.focused && line == caret_line { th.text_dim } else { th.text_faint });
            }
        }
        ev
    }

    /// Joins the popup's Tab group (ui::TabRing); focused / left when a Tab
    /// moves here / elsewhere in the group. Its index this frame.
    fn ring(&mut self, ui: &mut Ui, r: Rect) -> usize {
        let (k, focus) = ui.st.ring.field(r);
        match focus {
            Some(true) => {
                self.focused = true;
                self.select_all();
            }
            Some(false) => self.focused = false,
            None => {}
        }
        k
    }

    /// Draw (and handle focus clicks / typing). `hint` shows while empty.
    pub fn ui(&mut self, ui: &mut Ui, r: Rect, hint: &str) -> FieldEvent {
        let ring_k = self.ring(ui, r);
        let th = ui.th;
        let s = ui.s();
        let hovered = ui.hover(r);
        ui.st.hot |= hovered;
        if ui.inp.pressed[0] {
            let was = self.focused;
            self.focused = hovered;
            if self.focused && !was {
                self.caret = self.text.chars().count();
                self.anchor = None;
            }
        }
        self.mouse(ui, r.shrink_xy(6 * s, 0));
        let ev = if self.focused { self.edit(ui.inp, if self.max > 0 { self.max } else { 200 }) } else { FieldEvent::default() };
        if let Some(back) = ev.tab {
            ui.st.ring.tabbed(ring_k, back);
        }
        // A well with the border fade; turned round while typing or hovered.
        ui.c.fill_round_rect(r, 4 * s, well(th));
        ui.outline(r, 4 * s, self.focused || hovered);
        self.draw_text(ui, r.shrink_xy(6 * s, 0), hint, "");
        ev
    }
}

#[cfg(test)]
mod tests {
    /// The text box shows a line as it will be lined up: centred, right, and
    /// justified (spread to both edges, except the last line).
    #[test]
    fn lines_are_shown_lined_up() {
        let chars: Vec<char> = "ab cd ef".chars().collect();
        let (w, s) = (400, 1);
        let xs = |align: u8, last: bool| super::line_xs(&chars, 0, chars.len(), align, last, w, s, &[]).0;
        let left = xs(0, false);
        let end = *left.last().unwrap();
        assert_eq!(left[0], 0);
        let right = xs(2, false);
        assert_eq!(*right.last().unwrap(), w - 2 * s, "right: ends at the edge");
        let mid = xs(1, false);
        assert_eq!(mid[0], (w - end - 2 * s) / 2, "centred");
        let just = xs(3, false);
        assert!(just[0] == 0 && *just.last().unwrap() == w - 2 * s, "justified: edge to edge {just:?}");
        assert!(just.windows(2).all(|p| p[0] <= p[1]), "in order");
        assert_eq!(xs(3, true), left, "the last line stays left");
        // "Left Right" with Left at the left edge and Right at the right edge
        // (as the title draws them), the line itself centred.
        let chars: Vec<char> = "Left Right".chars().collect();
        let (x, wd) = super::line_xs(&chars, 0, chars.len(), 1, true, w, s, &[(0, 4, 0, 0.0), (5, 10, 2, 0.0)]);
        assert_eq!(x[0], 0, "Left at the left edge");
        assert_eq!(x[9] + wd[9], w - 2 * s, "Right at the right edge: {x:?}");
        assert!(x[4] > x[0] + wd[0] * 3 && x[4] < x[5], "the space in the middle: {x:?}");
    }

    use super::*;
    use crate::platform::Mods;

    fn keys(f: &mut TextField, k: &[(Key, Mods)], text: &str) {
        let inp = Input { keys: k.to_vec(), text: text.into(), ..Default::default() };
        f.edit(&inp, 100);
    }
    const N: Mods = Mods { ctrl: false, shift: false, alt: false };
    const C: Mods = Mods { ctrl: true, shift: false, alt: false };
    const S: Mods = Mods { ctrl: false, shift: true, alt: false };
    const CS: Mods = Mods { ctrl: true, shift: true, alt: false };

    #[test]
    fn paste_copy_and_cut() {
        let paste = |f: &mut TextField, s: &str| {
            let inp = Input { keys: vec![(Key::Char('v'), C)], paste: s.into(), ..Default::default() };
            f.edit(&inp, 100);
        };
        // A link pasted into a one-line box: its spaces and line break gone.
        let mut f = TextField { focused: true, ..Default::default() };
        paste(&mut f, "  https://kick.com/me\r\n");
        assert_eq!(f.text, "https://kick.com/me");
        // Over the selection; tabs and breaks as spaces in one line.
        f.anchor = Some(8);
        paste(&mut f, "a\tb\nc");
        assert_eq!(f.text, "https://a b c");
        // Several lines keep their breaks; no more than fits.
        let mut a = TextField { focused: true, multiline: true, ..Default::default() };
        paste(&mut a, "one\r\ntwo");
        assert_eq!(a.text, "one\ntwo");
        let inp = Input { paste: "x".repeat(300), ..Default::default() };
        a.edit(&inp, 100);
        assert_eq!(a.text.chars().count(), 100);
        // Copy leaves the text, cut takes it out; a hidden pass phrase isn't copied.
        let _ = crate::platform::take_copy();
        f.anchor = Some(0);
        f.caret = 5;
        keys(&mut f, &[(Key::Char('c'), C)], "");
        assert_eq!((crate::platform::take_copy().as_deref(), f.text.as_str()), (Some("https"), "https://a b c"));
        keys(&mut f, &[(Key::Char('x'), C)], "");
        assert_eq!((crate::platform::take_copy().as_deref(), f.text.as_str()), (Some("https"), "://a b c"));
        let mut p = TextField { focused: true, masked: true, ..Default::default() };
        keys(&mut p, &[], "secret");
        p.select_all();
        keys(&mut p, &[(Key::Char('c'), C)], "");
        assert_eq!(crate::platform::take_copy(), None);
    }

    #[test]
    fn undo_and_redo() {
        let mut f = TextField { focused: true, ..Default::default() };
        // Typed a letter a frame: a word is one step, the space ends it.
        for c in "hello world".chars() {
            keys(&mut f, &[], &c.to_string());
        }
        keys(&mut f, &[(Key::Backspace, N)], "");
        assert_eq!(f.text, "hello worl");
        keys(&mut f, &[(Key::Char('z'), C)], "");
        assert_eq!(f.text, "hello world", "the backspace undone");
        keys(&mut f, &[(Key::Char('z'), C)], "");
        assert_eq!(f.text, "hello ", "the second word undone");
        keys(&mut f, &[(Key::Char('z'), C)], "");
        assert_eq!(f.text, "", "the first word (with its space)");
        keys(&mut f, &[(Key::Char('z'), C)], "");
        assert_eq!(f.text, "", "nothing more");
        keys(&mut f, &[(Key::Char('y'), C)], "");
        assert_eq!(f.text, "hello ");
        let cs = Mods { ctrl: true, shift: true, alt: false };
        keys(&mut f, &[(Key::Char('Z'), cs)], "");
        assert_eq!(f.text, "hello world", "Ctrl+Shift+Z redoes too");
        // A new change after undoing: nothing left to redo.
        keys(&mut f, &[(Key::Char('z'), C)], "");
        keys(&mut f, &[], "x");
        keys(&mut f, &[(Key::Char('y'), C)], "");
        assert_eq!(f.text, "hello x");
        // A paste is a step of its own.
        let inp = Input { keys: vec![(Key::Char('v'), C)], paste: "PASTE".into(), ..Default::default() };
        f.edit(&inp, 100);
        assert_eq!(f.text, "hello xPASTE");
        keys(&mut f, &[(Key::Char('z'), C)], "");
        assert_eq!(f.text, "hello x");
    }

    #[test]
    fn typing_and_editing() {
        let mut f = TextField { focused: true, ..Default::default() };
        keys(&mut f, &[], "hello world");
        assert_eq!(f.text, "hello world");
        keys(&mut f, &[(Key::Backspace, C)], "");
        assert_eq!(f.text, "hello ");
        keys(&mut f, &[(Key::Home, N), (Key::Delete, N)], "");
        assert_eq!(f.text, "ello ");
        keys(&mut f, &[(Key::End, N)], "!");
        assert_eq!(f.text, "ello !");
    }

    /// Tab / Shift+Tab move between the boxes of a popup (round it), with the
    /// text selected; a box outside the popup is left alone.
    #[test]
    fn tab_moves_between_a_popups_boxes() {
        use crate::gfx::Canvas;
        use crate::ui::{theme::DARK, Metrics, UiState};
        let mut c = Canvas::new(400, 200);
        let mut st = UiState::default();
        let mut f: Vec<TextField> = (0..3).map(|i| TextField { text: format!("box {i}"), ..Default::default() }).collect();
        let mut outside = TextField::default();
        f[0].focused = true;
        let mut frame = |f: &mut Vec<TextField>, outside: &mut TextField, st: &mut UiState, key: Option<Mods>| {
            st.ring.new_frame();
            let inp = Input { keys: key.map(|m| vec![(Key::Tab, m)]).unwrap_or_default(), ..Default::default() };
            let mut ui = Ui { c: &mut c, inp: &inp, st, th: &DARK, m: Metrics::new(1), blocked: false };
            outside.ui(&mut ui, Rect::new(0, 170, 100, 24), "");
            ui.popup_box(Rect::new(0, 0, 400, 160));
            for (i, b) in f.iter_mut().enumerate() {
                b.ui(&mut ui, Rect::new(10, 10 + 40 * i as i32, 300, 24), "");
            }
        };
        let focus = |f: &Vec<TextField>| f.iter().position(|b| b.focused);
        frame(&mut f, &mut outside, &mut st, Some(N));
        frame(&mut f, &mut outside, &mut st, None);
        assert_eq!(focus(&f), Some(1));
        assert_eq!(f[1].selection(), Some((0, 5)));
        frame(&mut f, &mut outside, &mut st, Some(N));
        frame(&mut f, &mut outside, &mut st, Some(N));
        frame(&mut f, &mut outside, &mut st, None);
        assert_eq!(focus(&f), Some(0), "round the popup");
        frame(&mut f, &mut outside, &mut st, Some(S));
        frame(&mut f, &mut outside, &mut st, None);
        assert_eq!(focus(&f), Some(2), "Shift+Tab goes back");
        assert!(!outside.focused);
    }

    /// Click places the caret, drag selects, double-click selects a word.
    #[test]
    fn mouse_selects() {
        use crate::gfx::Canvas;
        use crate::ui::{theme::DARK, Metrics, UiState};
        let mut f = TextField { focused: true, ..Default::default() };
        f.set("one two three");
        let mut c = Canvas::new(400, 40);
        let mut st = UiState::default();
        let r = Rect::new(10, 5, 380, 24);
        let tr = r.shrink_xy(6, 0);
        let x_of = |n: usize| tr.x + crate::gfx::font::measure(&"one two three"[..n], 1);
        let mut step = |f: &mut TextField, st: &mut UiState, x: i32, pressed: bool, down: bool| {
            let mut inp = Input { mx: x, my: 15, inside: true, ..Default::default() };
            inp.pressed[0] = pressed;
            inp.down[0] = down;
            let mut ui = Ui { c: &mut c, inp: &inp, st, th: &DARK, m: Metrics::new(1), blocked: false };
            f.ui(&mut ui, r, "");
        };
        // Press after "one", drag to after "two".
        step(&mut f, &mut st, x_of(3), true, true);
        assert_eq!(f.caret, 3);
        step(&mut f, &mut st, x_of(7), false, true);
        assert_eq!(f.selection(), Some((3, 7)));
        step(&mut f, &mut st, x_of(7), false, false);
        // Double-click inside "three" selects it.
        step(&mut f, &mut st, x_of(10), true, true);
        step(&mut f, &mut st, x_of(10), false, false);
        step(&mut f, &mut st, x_of(10), true, true);
        assert_eq!(f.selection(), Some((8, 13)));
    }

    /// Long lines go on below at a space (or inside a word too long for the
    /// box); Up, Down, Home and End follow the lines as shown.
    #[test]
    fn long_lines_go_on_below() {
        let text: Vec<char> = "one two three four\n\nxxxxxxxxxxxxxxxxxxxxxxxx end".chars().collect();
        let w = crate::gfx::font::measure("one two th", 1);
        let b = wrap_at(&text, w, 1);
        let lines = lines_of(&text, &b);
        let shown: Vec<String> = lines.iter().map(|&(a, e)| text[a..e].iter().collect()).collect();
        assert_eq!(shown[0], "one two ", "{shown:?}");
        assert!(shown.iter().all(|l| crate::gfx::font::measure(l.trim_end(), 1) <= w), "{shown:?}");
        assert_eq!(shown.concat().len() + 2, text.len(), "nothing lost but the two line ends");
        assert_eq!(lines_of(&[], &[]), vec![(0, 0)]);
        // Numbers: a line each, none on the rows a long line goes on to.
        let t: Vec<char> = "short\nsomething that needs to wrap\nend".chars().collect();
        let rows = lines_of(&t, &wrap_at(&t, w, 1));
        let nums = row_numbers(&t, &rows);
        assert_eq!(nums.iter().flatten().copied().collect::<Vec<_>>(), vec![0, 1, 2], "{rows:?}");
        assert!(nums.len() > 3 && nums[0] == Some(0) && nums[1] == Some(1) && nums[2].is_none(), "{nums:?}");
        let mut f = TextField { focused: true, multiline: true, wrap: true, ..Default::default() };
        f.set("one two three four");
        f.broken.0 = vec![8];
        keys(&mut f, &[(Key::Home, N)], "");
        assert_eq!(f.caret, 8);
        keys(&mut f, &[(Key::Up, N)], "");
        assert_eq!(f.caret, 0);
        keys(&mut f, &[(Key::End, N)], "");
        assert_eq!(f.caret, 7);
        keys(&mut f, &[(Key::Down, N)], "");
        assert_eq!(f.caret, 15);
    }

    #[test]
    fn several_lines() {
        let mut f = TextField { focused: true, multiline: true, ..Default::default() };
        keys(&mut f, &[], "ab");
        keys(&mut f, &[(Key::Enter, N)], "");
        keys(&mut f, &[], "cdef");
        assert_eq!(f.text, "ab\ncdef");
        // Up keeps the column (clamped to the shorter line), Down goes back.
        keys(&mut f, &[(Key::Up, N)], "");
        assert_eq!(f.caret, 2);
        keys(&mut f, &[(Key::Down, N)], "");
        assert_eq!(f.caret, 5);
        keys(&mut f, &[(Key::Home, N)], "");
        assert_eq!(f.caret, 3, "the line's start");
        keys(&mut f, &[(Key::Home, C)], "");
        assert_eq!(f.caret, 0, "Ctrl: the text's start");
    }

    #[test]
    fn selection() {
        let mut f = TextField { focused: true, ..Default::default() };
        f.set("one two three");
        // Ctrl+A then typing replaces everything.
        keys(&mut f, &[(Key::Char('a'), C)], "");
        assert_eq!(f.selection(), Some((0, 13)));
        keys(&mut f, &[], "x");
        assert_eq!(f.text, "x");
        // Ctrl+Shift+Left selects the last word.
        f.set("one two three");
        keys(&mut f, &[(Key::Left, CS)], "");
        assert_eq!(f.selection(), Some((8, 13)));
        keys(&mut f, &[(Key::Backspace, N)], "");
        assert_eq!(f.text, "one two ");
        // Ctrl+Left jumps words; Shift+Right extends one char.
        f.set("one two");
        keys(&mut f, &[(Key::Left, C)], "");
        assert_eq!(f.caret, 4);
        keys(&mut f, &[(Key::Right, S), (Key::Right, S)], "");
        assert_eq!(f.selection(), Some((4, 6)));
        keys(&mut f, &[], "TW");
        assert_eq!(f.text, "one TWo");
    }
}

/// A text box's fill: in the flat look a step lighter than the panel (dark
/// theme; the light theme's white already is), else the darker well.
fn well(th: &crate::ui::theme::Theme) -> u32 {
    if crate::ui::FLAT && th.dark {
        crate::gfx::mix(th.panel, th.button, 110)
    } else {
        th.panel_alt
    }
}
