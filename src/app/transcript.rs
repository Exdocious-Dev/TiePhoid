//! The Transcript panel (View > Panels > Transcript): the whole transcript as
//! editable lines next to the picture, and the quiet-time detection beside it.
//!
//! * Transcript tab: make captions from speech (Tiephoid's own recogniser),
//!   click a line (its time or text) to go there, double-click it to retype
//!   it (Enter keeps it, Tab goes on to the next line), split a line at the
//!   playhead, join it with the next, delete it. The line under
//!   the playhead is lit and, with Follow on, kept in view while playing.
//! * Quiet times tab: the detection settings with live re-marking, and every
//!   quiet stretch found: go there, keep it or cut it, or drop the mark.

use super::captions::{Caption, MIN_LEN};
use super::editor::areas::MarkKind;
use super::editor::Editor;
use super::menu::Action;
use super::timeline_popups::{chip, chip_w};
use crate::gfx::{with_alpha, Rect};
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};

#[derive(Default)]
pub struct TranscriptView {
    /// Caption style: the sample magnified under the pointer (off = false).
    no_zoom: bool,
    /// The sample drawn 3x as big, for the magnifier: (style, width, height, pixels).
    zoom_cache: Option<(super::captions::CaptionStyle, usize, usize, Vec<u32>)>,
    /// The caption close up (drawn on a full-size frame, cut to it): (style, w, h, pixels).
    closeup_cache: Option<(super::captions::CaptionStyle, usize, usize, Vec<u32>)>,
    /// Caption style: the settings' scroll under the pinned sample, and how tall they were.
    style_scroll: i32,
    style_h: i32,
    /// The lines' text size, in tenths (10 = the interface's; up to 30): larger
    /// for reading, e.g. with the panel where the timeline usually is. 0 = not
    /// set yet (the first time a wide, short place makes it larger).
    pub zoom: u8,
    /// Quiet times: the name being typed for a new preset (Save as preset).
    quiet_name: Option<crate::ui::textfield::TextField>,
    /// The font list is open (Caption style), and its scroll.
    fonts_open: bool,
    font_scroll: i32,
    fonts: Option<Vec<(String, String)>>,
    pub tab: usize,
    scroll: i32,
    editing: Option<usize>,
    field: TextField,
    followed: Option<usize>,
    quiet_scroll: i32,
    /// Last click on a line (line, when): a second click soon after edits it.
    last_click: Option<(usize, std::time::Instant)>,
    /// The picked line (outlined), and a line to scroll into view next frame.
    selected: Option<usize>,
    want_scroll: Option<usize>,
}


impl TranscriptView {
    /// Typing into a line (keys belong to the panel).
    pub fn typing(&self) -> bool {
        self.editing.is_some()
    }
    /// Show line `i` (Transcript tab, scrolled to it, outlined).
    pub fn focus(&mut self, i: usize) {
        self.tab = 0;
        self.editing = None;
        self.selected = Some(i);
        self.want_scroll = Some(i);
    }
    fn start_edit(&mut self, ed: &Editor, i: usize) {
        if let Some(c) = ed.captions.get(i) {
            self.editing = Some(i);
            self.field.set(&c.text);
            self.field.select_all();
            self.field.focused = true;
        }
    }
}

impl Editor {
    /// Go to caption `i`: playhead to its start, the timeline scrolled to show it.
    pub fn go_to_caption(&mut self, i: usize) {
        if let Some(c) = self.captions.get(i) {
            let t = c.start;
            self.program.playing = false;
            self.program.position = t;
            self.reveal = Some(t);
        }
    }
}

#[cfg(test)]
pub fn set_tab(tv: &mut TranscriptView, tab: usize) {
    tv.tab = tab;
}

/// Split caption `i` at time `t`: the words are shared out by time.
pub fn split_caption(caps: &mut Vec<Caption>, i: usize, t: f64) -> bool {
    let Some(c) = caps.get(i).cloned() else { return false };
    if t < c.start + MIN_LEN || t > c.end - MIN_LEN {
        return false;
    }
    let words: Vec<&str> = c.text.split_whitespace().collect();
    let k = (((t - c.start) / (c.end - c.start)) * words.len() as f64).round() as usize;
    let k = k.clamp(usize::from(words.len() > 1), words.len().saturating_sub(usize::from(words.len() > 1)));
    caps[i] = Caption { start: c.start, end: t, text: words[..k].join(" "), top: false, color: 0, check: false };
    caps.insert(i + 1, Caption { start: t, end: c.end, text: words[k..].join(" "), top: false, color: 0, check: false });
    true
}

/// Join caption `i` with the one after it.
pub fn join_caption(caps: &mut Vec<Caption>, i: usize) -> bool {
    if i + 1 >= caps.len() {
        return false;
    }
    let next = caps.remove(i + 1);
    let c = &mut caps[i];
    c.end = c.end.max(next.end);
    c.text = format!("{} {}", c.text.trim(), next.text.trim()).trim().to_string();
    true
}

/// The next text size up or down (in tenths: 10, 13, 16, 20, 25, 30).
fn step_zoom(z: u8, d: i32) -> u8 {
    const STEPS: [u8; 6] = [10, 13, 16, 20, 25, 30];
    let i = STEPS.iter().position(|v| *v >= z).unwrap_or(0) as i32;
    STEPS[(i + d).clamp(0, STEPS.len() as i32 - 1) as usize]
}

pub fn panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = 8 * s;
    let inner = Rect::new(r.x + pad, r.y + pad, r.w - 2 * pad, r.h - 2 * pad);
    let mut tv = std::mem::take(&mut ed.transcript);
    // Tabs.
    // Tabs, wrapping onto a second row when the panel is narrow.
    let (mut x, mut y) = (inner.x, inner.y);
    for (k, label) in ["Transcript".to_string(), "Caption style".to_string()].iter().enumerate() {
        let w = chip_w(ui, label);
        if x + w > inner.right() && x > inner.x {
            x = inner.x;
            y += rh + 4 * s;
        }
        if chip(ui, id_n("tr-tab", k), Rect::new(x, y, w, rh), label, tv.tab == k) {
            tv.tab = k;
            tv.editing = None;
        }
        x += w + 6 * s;
    }
    // The lines' text size (Transcript tab): A- / A+ (and Ctrl+wheel over the list).
    if tv.zoom == 0 {
        // A wide, short place (where the timeline usually is) starts larger.
        tv.zoom = if r.w > 3 * r.h { 16 } else { 10 };
    }
    if tv.tab == 0 {
        let bw = 30 * s;
        let plus = Rect::new(inner.right() - bw, inner.y, bw, rh);
        let minus = Rect::new(plus.x - bw - 4 * s, inner.y, bw, rh);
        if minus.x > x {
            ui.tip(minus, "Smaller text (Ctrl+wheel over the lines)");
            ui.tip(plus, "Larger text (Ctrl+wheel over the lines)");
            if ui.button(id("tr-zoom-m"), minus, "A-") {
                tv.zoom = step_zoom(tv.zoom, -1);
            }
            if ui.button(id("tr-zoom-p"), plus, "A+") {
                tv.zoom = step_zoom(tv.zoom, 1);
            }
        }
    }
    let top = y + rh + 8 * s;
    let body = Rect::new(inner.x, top, inner.w, (inner.bottom() - top).max(0));
    match tv.tab {
        0 => transcript_tab(ui, ed, &mut tv, body, out),
        _ => style_tab(ui, ed, &mut tv, body, out),
    }
    ed.transcript = tv;
}

/// Buttons laid out left to right, wrapping; returns the index clicked and the bottom.
fn button_row(ui: &mut Ui, key: &str, r: Rect, labels: &[(&str, &str, bool)]) -> (Option<usize>, i32) {
    let s = ui.s();
    let rh = ui.m.row_h;
    let (mut x, mut y) = (r.x, r.y);
    let mut hit = None;
    for (k, (label, tip, accent)) in labels.iter().enumerate() {
        let w = ui.measure(label) + 18 * s;
        if x + w > r.right() && x > r.x {
            x = r.x;
            y += rh + 4 * s;
        }
        let b = Rect::new(x, y, w, rh);
        let go = if *accent { ui.accent_button(id_n(key, k), b, label) } else { ui.button(id_n(key, k), b, label) };
        ui.tip(b, tip);
        if go {
            hit = Some(k);
        }
        x += w + 6 * s;
    }
    (hit, y + rh)
}

/// Buttons in named groups, one group a line ("Speech: [Transcribe]"); the
/// name goes on its own line when the panel is narrow. `(index, label, tip,
/// accent)`: the index is what comes back when that button is clicked.
type GroupButton<'a> = (usize, &'a str, &'a str, bool);
fn grouped_rows(ui: &mut Ui, key: &str, r: Rect, groups: &[(&str, &[GroupButton])]) -> (Option<usize>, i32) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let name_w = groups.iter().map(|(n, _)| ui.measure(n)).max().unwrap_or(0) + 10 * s;
    let side = r.w >= name_w + 160 * s;
    let mut y = r.y;
    let mut hit = None;
    for (name, list) in groups {
        let mut x = r.x;
        if side {
            ui.text_left(Rect::new(r.x, y, name_w, rh), name, th.text_faint);
            x += name_w;
        } else {
            ui.text_left(Rect::new(r.x, y, r.w, rh * 3 / 4), name, th.text_faint);
            y += rh * 3 / 4;
        }
        let left = x;
        for (k, label, tip, accent) in list.iter() {
            let w = ui.measure(label) + 18 * s;
            if x + w > r.right() && x > left {
                x = left;
                y += rh + 4 * s;
            }
            let b = Rect::new(x, y, w, rh);
            let go = if *accent { ui.accent_button(id_n(key, *k), b, label) } else { ui.button(id_n(key, *k), b, label) };
            ui.tip(b, tip);
            if go {
                hit = Some(*k);
            }
            x += w + 6 * s;
        }
        y += rh + 4 * s;
    }
    (hit, y - 4 * s)
}

fn transcript_tab(ui: &mut Ui, ed: &mut Editor, tv: &mut TranscriptView, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let listening = ed.speech.is_some();
    let pct = ed.speech.as_ref().map(|j| j.progress.load(std::sync::atomic::Ordering::Relaxed) / 10).unwrap_or(0);
    let stop_label = format!("Stop listening ({pct}%)");
    let speech_label = if listening { stop_label.as_str() } else { "Transcribe speech" };
    let foul: Vec<usize> = ed.captions.iter().enumerate().filter(|(_, c)| c.text.split_whitespace().any(super::captions::is_foul)).map(|(i, _)| i).collect();
    let foul_label = format!("Foul words ({})", foul.len());
    let unsure: Vec<usize> = ed.captions.iter().enumerate().filter(|(_, c)| super::captions::needs_check(c)).map(|(i, _)| i).collect();
    let unsure_label = format!("Check words ({})", unsure.len());
    let speech_tip = "Listens to the tracks marked CC (all audio tracks when none is) with Tiephoid's own recogniser and adds lines where there are none.";
    let (hit, mut y) = grouped_rows(
        ui,
        "tr-act",
        r,
        &[
            ("Speech", &[(0, speech_label, speech_tip, true)]),
            ("Files", &[(2, "Import .srt", "Add lines from a SubRip (.srt) or WebVTT (.vtt) file", false), (3, "Export .srt", "Save the lines as a SubRip file", false)]),
            (
                "Check",
                &[
                    (7, &unsure_label, "Go to the next line to check (marked orange): \"(inaudible)\" where a word couldn't be made out, or a word the recogniser wasn't sure of. Retype it (double-click), or press Enter on it if it's right; it then leaves the list", false),
                    (4, &foul_label, "Go to the next line with a foul word (they're marked red in the list), to keep the video within YouTube's rules", false),
                    (5, "Censor", "Mask foul words in the lines (\"f***\") and mute them on the CC tracks (one undo step)", false),
                    (6, "Find retakes", "Flag lines said again soon after (the earlier take, to cut) and lines with foul words, as suggestions on the timeline (one undo step)", false),
                    (8, "Cut fillers", "Cut \"um\", \"uh\" and long pauses as areas (one undo step; the Areas panel can keep any). Exact with captions from speech; from an .srt they're suggestions to look at. Words and pause length: Preferences > Captions", false),
                ],
            ),
        ],
    );
    match hit {
        Some(0) => {
            if let Some(j) = &ed.speech {
                j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            } else {
                out.push(Action::Notify(match ed.start_speech() {
                    Ok(m) | Err(m) => m,
                }));
            }
        }
        Some(2) => out.push(Action::ImportSrt),
        Some(3) => out.push(Action::ExportSrt),
        Some(4) => {
            // The next line with a foul word after the selected one (round again at the end).
            // Foul markers on the timeline at each line with one (one undo step, never twice).
            let starts: Vec<f64> = foul.iter().map(|i| ed.captions[*i].start).collect();
            let half = 0.5 / ed.fps.max(1.0);
            if starts.iter().any(|t| !ed.markers.iter().any(|m| m.kind == super::editor::MarkerKind::Foul && (m.t - t).abs() <= half)) {
                ed.record_edit("Foul markers");
                for t in starts {
                    ed.push_marker(t, "Foul word", super::editor::MarkerKind::Foul);
                }
            }
            let after = tv.selected.map_or(-1, |i| i as i64);
            match foul.iter().find(|i| **i as i64 > after).or(foul.first()) {
                Some(&i) => {
                    tv.selected = Some(i);
                    tv.want_scroll = Some(i);
                    ed.program.playing = false;
                    ed.program.position = ed.captions[i].start;
                }
                None => out.push(Action::Notify("No foul words in the captions".into())),
            }
        }
        Some(7) => {
            // The next line to check after the selected one (round again at the end), opened for typing.
            let after = tv.selected.map_or(-1, |i| i as i64);
            match unsure.iter().find(|i| **i as i64 > after).or(unsure.first()) {
                Some(&i) => {
                    tv.selected = Some(i);
                    tv.want_scroll = Some(i);
                    ed.program.playing = false;
                    ed.program.position = ed.captions[i].start;
                    tv.start_edit(ed, i);
                    out.push(Action::Notify(format!("Line {} of {} to check: retype it, or press Enter if it's right", unsure.iter().position(|x| *x == i).unwrap_or(0) + 1, unsure.len())));
                }
                None => out.push(Action::Notify("Nothing left to check in the captions".into())),
            }
        }
        Some(5) => out.push(Action::Notify(ed.censor())),
        Some(8) => out.push(Action::Notify(ed.cut_fillers_msg())),
        Some(6) => {
            let (r, f) = ed.flag_retakes_and_foul();
            out.push(Action::Notify(if r + f == 0 { "No new retakes or foul words found in the captions".into() } else { format!("Flagged {r} retake(s) and {f} line(s) with foul words (blue suggestions on the timeline; Areas panel lists them)") }));
        }
        _ => {}
    }
    y += 6 * s;
    let mut cx = r.x;
    for (k, label, on, tip) in [
        (0, "Show on preview", ed.cap_show, "The line under the playhead over the picture"),
        (1, "Show on timeline", ed.cap_timeline, "A Captions lane on the timeline, between video and audio: drag a line's sides to time it, its middle to move it (click one to come here)"),
        (2, "Edit the video by its text", ed.edit_by_text, "On: words you delete from a line (double-click it to type) are cut from the timeline, exactly where the recogniser heard them. Off: typing only fixes the caption's words"),
    ] {
        let w = chip_w(ui, label);
        if cx + w > r.right() && cx > r.x {
            cx = r.x;
            y += rh + 4 * s;
        }
        let cr = Rect::new(cx, y, w, rh);
        ui.tip(cr, tip);
        if chip(ui, id_n("tr-sw", k), cr, label, on) {
            match k {
                0 => ed.cap_show = !ed.cap_show,
                1 => ed.cap_timeline = !ed.cap_timeline,
                _ => {
                    ed.edit_by_text = !ed.edit_by_text;
                    out.push(Action::Notify(if ed.edit_by_text { "Editing the video by its text: words deleted from a line are cut from the timeline".into() } else { "Typing in a line only fixes its words again".into() }));
                }
            }
        }
        cx += w + 6 * s;
    }
    y += rh + 6 * s;
    // Above the list's scroll bar: + (a new line), left of "Line 3 of 40".
    let now = ed.program.position;
    let n = ed.captions.len();
    let txt = if n == 0 {
        String::new()
    } else {
        let at = ed.captions.iter().position(|c| now < c.end).unwrap_or(n - 1);
        let inside = ed.captions.get(at).is_some_and(|c| now >= c.start);
        if inside {
            format!("Line {} of {n}", at + 1)
        } else {
            format!("{n} lines (between {} and {})", at.max(1), at + 1)
        }
    };
    let tw = if txt.is_empty() { 0 } else { ui.measure(&txt) + 6 * s };
    let pr = Rect::new((r.right() - tw - rh).max(r.x), y, rh, rh);
    if ui.button(id("tr-plus"), pr, "+") {
        let i = ed.add_caption(ed.program.position, "");
        tv.start_edit(ed, i);
    }
    ui.tip(pr, "A new line at the playhead, ready to type");
    ui.text_right(Rect::new(pr.right(), y, r.right() - pr.right(), rh), &txt, th.text_dim);
    y += rh + 2 * s;

    // The lines.
    let list = Rect::new(r.x, y, r.w, (r.bottom() - y).max(rh * 2));
    ui.c.fill_rect(list, th.panel_alt);
    if n == 0 {
        let msg = if listening { format!("Listening... {pct}%") } else { "No lines yet: Transcribe speech, or + for a line".to_string() };
        ui.text_center(list, &msg, th.text_faint);
        return;
    }
    // The text row is as tall as its text size.
    let zoom = tv.zoom.clamp(10, 30) as i32;
    let s10 = s * zoom;
    let text_h = (ui.m.text_h() * zoom / 10 + 6 * s).max(rh);
    let row_h = rh + text_h + 2 * s;
    if ui.hover(list) && ui.inp.mods.ctrl && ui.inp.wheel != 0.0 {
        tv.zoom = step_zoom(tv.zoom, if ui.inp.wheel > 0.0 { 1 } else { -1 });
    }
    let current = ed.captions.iter().position(|c| now >= c.start && now < c.end);
    if ed.program.playing && current.is_some() && current != tv.followed && tv.editing.is_none() {
        let i = current.unwrap_or(0) as i32;
        tv.scroll = i * row_h - list.h / 3;
    }
    tv.followed = current;
    if let Some(i) = tv.want_scroll.take() {
        tv.scroll = i as i32 * row_h - list.h / 3;
    }
    let list = ui.vscroll(id("tr-bar"), list, &mut tv.scroll, n as i32 * row_h, row_h * 3 / 2);
    ui.c.push_clip(list);
    let fps = ed.fps;
    let mut action: Option<(usize, u8)> = None;
    let mut commit: Option<(usize, String, bool)> = None;
    for i in 0..n {
        let ry = list.y + i as i32 * row_h - tv.scroll;
        if ry + row_h < list.y || ry > list.bottom() {
            continue;
        }
        let c = ed.captions[i].clone();
        let rr = Rect::new(list.x, ry, list.w, row_h);
        if Some(i) == current {
            ui.c.fill_rect(rr, with_alpha(th.accent, 45));
        }
        if Some(i) == tv.selected {
            ui.c.stroke_rect(rr.shrink(s), s.max(1) + 1, th.accent);
        }
        if foul.contains(&i) {
            ui.c.fill_rect(Rect::new(rr.x, rr.y + s, 3 * s, rr.h - 2 * s), crate::gfx::rgb(230, 60, 60));
        } else if unsure.contains(&i) {
            ui.c.fill_rect(Rect::new(rr.x, rr.y + s, 3 * s, rr.h - 2 * s), crate::gfx::rgb(240, 150, 40));
        }
        ui.c.hline(rr.x, rr.right(), rr.bottom() - 1, 1, th.border);
        // Top row: time, length, buttons.
        let top = Rect::new(rr.x + 6 * s, ry + s, rr.w - 12 * s, rh);
        let tc = super::editor::timecode(c.start, fps);
        let tw = ui.measure(&tc) + 8 * s;
        let tr = Rect::new(top.x, top.y, tw, rh);
        let tb = ui.behave(id_n("tr-time", i), tr);
        ui.text_left(tr, &tc, if tb.hovered { th.accent_hover } else { th.text_dim });
        ui.tip(tr, "Go there (double-click to retype the line)");
        if tb.clicked {
            action = Some((i, 0));
        }
        ui.text_left(Rect::new(tr.right(), top.y, 60 * s, rh), &format!("{:.1} s", c.end - c.start), th.text_faint);
        let inside = now > c.start + MIN_LEN && now < c.end - MIN_LEN;
        let bw = 24 * s;
        let mut bx = top.right() - bw;
        for (k, label, tip, enabled) in [
            (5u8, "x", "Delete this line", true),
            (4, "+", "Join with the next line", i + 1 < n),
            (3, "/", "Split at the playhead", inside),
            (6, if c.top { "^" } else { "v" }, if c.top { "This line is at the top: click for the style's place" } else { "Put this line at the top of the picture (out of the way of something below)" }, true),
            (7, "o", "This line's colour (a speaker's): click for the next colour", true),
        ] {
            let b = Rect::new(bx, top.y + s, bw, rh - 2 * s);
            ui.tip(b, tip);
            if enabled {
                if ui.button(id_n(&format!("tr-b{k}"), i), b, label) {
                    action = Some((i, k));
                }
                if k == 7 && c.color != 0 {
                    ui.c.circle(b.cx() as f32, b.cy() as f32, 4.0 * s as f32, 0.0, c.color);
                }
            } else {
                ui.c.fill_round_rect(b, 3 * s, th.panel_alt);
                ui.text_center(b, label, th.text_faint);
            }
            bx -= bw + 3 * s;
        }
        // Bottom row: the text.
        let text_r = Rect::new(rr.x + 6 * s, ry + rh + s, rr.w - 12 * s, text_h - 2 * s);
        if tv.editing == Some(i) {
            tv.field.focused = true;
            let ev = tv.field.ui(ui, text_r, "Type the line...");
            if ev.enter || ev.tab.is_some() || !tv.field.focused {
                commit = Some((i, tv.field.text.clone(), ev.tab.is_some()));
            }
        } else {
            let b2 = ui.behave(id_n("tr-text", i), text_r);
            if b2.hovered {
                ui.c.fill_round_rect(text_r, 3 * s, th.button_hover);
            }
            let shown = if c.text.is_empty() { "(empty - double-click to type)".to_string() } else { c.text.replace('\n', " / ") };
            let col = if c.text.is_empty() { th.text_faint } else { th.text };
            if zoom == 10 {
                ui.text_left(text_r.shrink_xy(4 * s, 0), &shown, col);
            } else {
                // Larger: drawn at its size, shortened with "..." to fit.
                let room = text_r.w - 8 * s;
                let mut t = shown.clone();
                if crate::gfx::font::measure_x10(&t, s10) > room {
                    while !t.is_empty() && crate::gfx::font::measure_x10(&(t.clone() + "..."), s10) > room {
                        t.pop();
                    }
                    t.push_str("...");
                }
                let ty = text_r.y + (text_r.h - ui.m.text_h() * zoom / 10) / 2;
                ui.c.push_clip(text_r);
                crate::gfx::font::draw_x10(ui.c, text_r.x + 4 * s, ty, &t, s10, col);
                ui.c.pop_clip();
            }
            ui.tip(text_r, if c.text.is_empty() { "Click to go there, double-click to type" } else { &c.text });
            if b2.clicked {
                action = Some((i, 0));
            }
        }
    }
    ui.c.pop_clip();
    if let Some((i, text, next)) = commit {
        let cut = if ed.edit_by_text { super::captions::cut_removed_words(ed, i, text.clone()) } else { None };
        match cut {
            Some((n, true)) => out.push(Action::Notify(format!("Cut {n} stretch(es) of words from the timeline (red areas; one undo puts the words back)"))),
            Some((n, false)) => out.push(Action::Notify(format!("Flagged {n} stretch(es) of words to cut (this line's word times aren't known exactly, so they're suggestions: check them on the timeline)"))),
            None => super::captions::commit_line(ed, i, text),
        }
        tv.editing = None;
        if next && i + 1 < ed.captions.len() {
            tv.start_edit(ed, i + 1);
        }
    }
    if let Some((i, k)) = action {
        let t = ed.snap_frame(now);
        match k {
            0 => {
                // One click goes there (playhead and timeline); a second soon after retypes it.
                let now_i = std::time::Instant::now();
                let again = tv.last_click.is_some_and(|(j, at)| j == i && now_i.duration_since(at).as_millis() < 450);
                ed.go_to_caption(i);
                tv.selected = Some(i);
                if again {
                    tv.last_click = None;
                    tv.start_edit(ed, i);
                } else {
                    tv.last_click = Some((i, now_i));
                }
            }
            3 => {
                let mut caps = ed.captions.clone();
                if split_caption(&mut caps, i, t) {
                    ed.record_edit("Split caption");
                    ed.captions = caps;
                }
            }
            4 => {
                let mut caps = ed.captions.clone();
                if join_caption(&mut caps, i) {
                    ed.record_edit("Join captions");
                    ed.captions = caps;
                }
            }
            5 => {
                ed.record_edit("Delete caption");
                ed.captions.remove(i);
                tv.editing = None;
                tv.selected = None;
            }
            6 => {
                ed.record_edit("Caption at the top");
                ed.captions[i].top = !ed.captions[i].top;
            }
            7 => {
                // Speaker colours in turn, then back to the style's.
                const COLOURS: [u32; 6] = [0, 0xFFFF_DD33, 0xFF66_CCFF, 0xFF99_FF66, 0xFFFF_8866, 0xFFDD_99FF];
                ed.record_edit("Caption colour");
                let k = COLOURS.iter().position(|c| *c == ed.captions[i].color).map_or(1, |k| (k + 1) % COLOURS.len());
                ed.captions[i].color = COLOURS[k];
            }
            _ => tv.start_edit(ed, i),
        }
    }
}

/// The Quiet times tab, shown in the Areas panel.
pub fn quiet_panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let mut tv = std::mem::take(&mut ed.transcript);
    quiet_tab(ui, ed, &mut tv, r, out);
    ed.transcript = tv;
}

fn quiet_tab(ui: &mut Ui, ed: &mut Editor, tv: &mut TranscriptView, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let busy = ed.quiet.job.is_some();
    let (hit, mut y) = button_row(
        ui,
        "tq-act",
        r,
        &[
            (if busy { "Listening..." } else { "Find quiet times" }, "Listen to the Voice tracks (all audio tracks when none is) and mark where nobody talks", true),
            ("More settings...", "The full Quiet Times window (profiles, smooth cuts)", false),
        ],
    );
    match hit {
        Some(0) if !busy => out.push(Action::Notify(match ed.start_quiet() {
            Ok(m) | Err(m) => m,
        })),
        Some(1) => out.push(Action::OpenQuiet),
        _ => {}
    }
    y += 8 * s;
    // Settings, each with - / + (re-marks at once when the levels are known).
    let mut changed = false;
    let st = ed.quiet.settings;
    let rows: [(&str, String, &str); 4] = [
        ("Talking louder than", format!("{:.0} dB", st.threshold_db), "Lower finds quieter speech; raise it in a noisy room"),
        ("Keep around talking", format!("{:.1} s", st.keep_around), "Time left either side of speech so words aren't clipped"),
        ("Shortest talking", format!("{:.2} s", st.min_speech), "Sounds shorter than this are ignored (clicks, bumps)"),
        ("Shortest quiet", format!("{:.1} s", st.min_quiet), "Quiet stretches shorter than this stay"),
    ];
    // Each setting: its name, a slider, the value (range and step per setting).
    let ranges: [(f64, f64, f64); 4] = [(-70.0, -10.0, 1.0), (0.0, 3.0, 0.1), (0.05, 2.0, 0.05), (0.2, 10.0, 0.1)];
    for (k, (label, value, tip)) in rows.iter().enumerate() {
        // Wide: name, slider, value on one line. Narrow: name and value, the slider under them.
        let vw = 56 * s;
        let sr = if r.w >= 260 * s {
            let lw = (r.w * 2 / 5).clamp(60 * s, 150 * s);
            ui.text_left(Rect::new(r.x, y, lw, rh), label, th.text);
            let sr = Rect::new(r.x + lw + 4 * s, y, r.w - lw - vw - 8 * s, rh);
            ui.text_right(Rect::new(sr.right() + 4 * s, y, vw, rh), value, th.text);
            sr
        } else {
            ui.text_left(Rect::new(r.x, y, r.w - vw, rh), label, th.text);
            ui.text_right(Rect::new(r.right() - vw, y, vw, rh), value, th.text);
            y += rh;
            Rect::new(r.x, y, r.w, rh)
        };
        ui.tip(sr, tip);
        let (lo, hi, step) = ranges[k];
        let q = &mut ed.quiet.settings;
        let cur = match k {
            0 => q.threshold_db as f64,
            1 => q.keep_around,
            2 => q.min_speech,
            _ => q.min_quiet,
        };
        let mut f = ((cur - lo) / (hi - lo)) as f32;
        if ui.slider(id_n("tq-slider", k), sr, &mut f) {
            let v = (((lo + f as f64 * (hi - lo)) / step).round() * step).clamp(lo, hi);
            if (v - cur).abs() > 1e-9 {
                match k {
                    0 => q.threshold_db = v as f32,
                    1 => q.keep_around = v,
                    2 => q.min_speech = v,
                    _ => q.min_quiet = v,
                }
                changed = true;
            }
        }
        y += rh + 4 * s;
    }
    if changed {
        out.push(Action::FxPrefsChanged);
        // Only from levels that still match the voice clips (else the areas
        // would land where the voice used to be).
        if ed.quiet_levels_current() {
            let m = ed.remark_quiet();
            out.push(Action::Notify(m));
        }
    }
    // Presets: the built-in profiles and yours; Save as preset keeps these settings.
    {
        use super::quiet::{profile_of, user_profiles, PROFILES};
        use super::timeline_popups::{chip, chip_w};
        let mine = user_profiles();
        let cur_builtin = profile_of(&ed.quiet.settings);
        let cur_mine = mine.iter().position(|(_, p)| *p == ed.quiet.settings);
        let mut cx = r.x;
        ui.text_left(Rect::new(cx, y, 56 * s, rh), "Presets", th.text_dim);
        cx += 56 * s;
        let mut pick = None;
        let names: Vec<(String, bool, super::quiet::QuietSettings)> = PROFILES
            .iter()
            .enumerate()
            .map(|(i, (n, p))| (n.to_string(), cur_builtin == Some(i), *p))
            .chain(mine.iter().enumerate().map(|(i, (n, p))| (n.clone(), cur_mine == Some(i), *p)))
            .collect();
        for (i, (name, on, p)) in names.iter().enumerate() {
            let w = chip_w(ui, name);
            if cx + w > r.right() && cx > r.x + 56 * s {
                cx = r.x + 56 * s;
                y += rh + 4 * s;
            }
            let cr = Rect::new(cx, y, w, rh);
            if chip(ui, id_n("tq-preset", i), cr, name, *on) {
                pick = Some(*p);
            }
            ui.tip(cr, if i < PROFILES.len() { "A built-in profile" } else { "Your preset" });
            cx += w + 4 * s;
        }
        y += rh + 6 * s;
        if let Some(p) = pick {
            ed.quiet.settings = p;
            out.push(Action::FxPrefsChanged);
            if ed.quiet_levels_current() {
                let m = ed.remark_quiet();
                out.push(Action::Notify(m));
            }
        }
        // Save these settings under a name, or delete the selected preset of yours.
        if let Some(f) = tv.quiet_name.as_mut() {
            let bw = ui.measure("Save") + 20 * s;
            let cw = ui.measure("Cancel") + 20 * s;
            let fr = Rect::new(r.x, y, (r.w - bw - cw - 12 * s).max(40 * s), rh);
            let ev = f.ui(ui, fr, "Name for these settings");
            let save = ui.accent_button(id("tq-save-ok"), Rect::new(fr.right() + 6 * s, y, bw, rh), "Save") || ev.enter;
            let cancel = ui.button(id("tq-save-no"), Rect::new(fr.right() + 12 * s + bw, y, cw, rh), "Cancel");
            if save {
                match super::quiet::save_profile(&f.text, ed.quiet.settings) {
                    Ok(()) => {
                        out.push(Action::Notify(format!("Saved the Quiet times preset \"{}\"", f.text.trim())));
                        tv.quiet_name = None;
                    }
                    Err(e) => out.push(Action::Notify(e)),
                }
            } else if cancel {
                tv.quiet_name = None;
            }
        } else {
            let sl = "Save as preset...";
            let sw = ui.measure(sl) + 20 * s;
            let sr = Rect::new(r.x, y, sw, rh);
            if ui.button(id("tq-save"), sr, sl) {
                let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
                f.set(cur_mine.map_or("", |i| mine[i].0.as_str()));
                tv.quiet_name = Some(f);
            }
            ui.tip(sr, "Keep these four settings as a preset of your own (it shows with the profiles here and in the Quiet times window)");
            if let Some(i) = cur_mine {
                let dl = "Delete preset";
                let dw = ui.measure(dl) + 20 * s;
                let dr = Rect::new(sr.right() + 6 * s, y, dw, rh);
                if ui.button(id("tq-del"), dr, dl) {
                    let name = mine[i].0.clone();
                    out.push(Action::Notify(match super::quiet::delete_profile(&name) {
                        Ok(()) => format!("Deleted the preset \"{name}\""),
                        Err(e) => e,
                    }));
                }
                ui.tip(dr, &format!("Delete your preset \"{}\" (the settings stay as they are)", mine[i].0));
            }
        }
        y += rh + 6 * s;
    }
    y += 6 * s;
    // What these settings find, on a made-up example.
    y += super::quiet::draw_example(ui, Rect::new(r.x, y, r.w, 0), &ed.quiet.settings) + 6 * s;
    // The quiet stretches.
    let list = Rect::new(r.x, y, r.w, (r.bottom() - y).max(rh * 2));
    ui.c.fill_rect(list, th.panel_alt);
    let idx: Vec<usize> = ed.areas.iter().enumerate().filter(|(_, a)| a.kind == MarkKind::Quiet).map(|(i, _)| i).collect();
    if idx.is_empty() {
        ui.text_center(list, if busy { "Listening..." } else { "No quiet times marked: Find quiet times" }, th.text_faint);
        return;
    }
    let row_h = rh + 2 * s;
    let list = ui.vscroll(id("tq-bar"), list, &mut tv.quiet_scroll, idx.len() as i32 * row_h, row_h * 2);
    ui.c.push_clip(list);
    let now = ed.program.position;
    let fps = ed.fps;
    let mut action: Option<(usize, u8)> = None;
    for (row, &ai) in idx.iter().enumerate() {
        let ry = list.y + row as i32 * row_h - tv.quiet_scroll;
        if ry + row_h < list.y || ry > list.bottom() {
            continue;
        }
        let a = ed.areas[ai].clone();
        let rr = Rect::new(list.x, ry, list.w, row_h);
        if now >= a.start && now < a.end {
            ui.c.fill_rect(rr, with_alpha(th.accent, 45));
        }
        let tc = super::editor::timecode(a.start, fps);
        let tw = ui.measure(&tc) + 8 * s;
        let tr = Rect::new(rr.x + 6 * s, ry, tw, row_h);
        let tb = ui.behave(id_n("tq-time", ai), tr);
        ui.text_left(tr, &tc, if tb.hovered { th.accent_hover } else { th.text_dim });
        ui.tip(tr, "Go there");
        if tb.clicked {
            action = Some((ai, 0));
        }
        ui.text_left(Rect::new(tr.right(), ry, 70 * s, row_h), &format!("{:.1} s", a.end - a.start), th.text_faint);
        let bw = 24 * s;
        let xr = Rect::new(rr.right() - bw - 6 * s, ry + s, bw, row_h - 2 * s);
        ui.tip(xr, "Remove this mark (the quiet stays in the video)");
        if ui.button(id_n("tq-x", ai), xr, "x") {
            action = Some((ai, 2));
        }
        let label = if a.remove { "Cut" } else { "Keep" };
        let cw = chip_w(ui, "Keep");
        let cr = Rect::new(xr.x - cw - 6 * s, ry + s, cw, row_h - 2 * s);
        ui.tip(cr, "Cut: removed by Finish. Keep: stays in the video");
        if chip(ui, id_n("tq-cut", ai), cr, label, a.remove) {
            action = Some((ai, 1));
        }
    }
    ui.c.pop_clip();
    if let Some((ai, k)) = action {
        match k {
            0 => {
                ed.program.playing = false;
                ed.program.position = ed.areas[ai].start;
            }
            1 => {
                ed.record_edit("Keep / cut quiet time");
                ed.areas[ai].remove = !ed.areas[ai].remove;
                ed.areas[ai].edited = true;
            }
            _ => {
                ed.record_edit("Remove quiet mark");
                ed.areas.remove(ai);
            }
        }
    }
}

const SWATCHES: [u32; 9] = [0xFFFF_FFFF, 0xFF10_1014, 0xFFFF_D23C, 0xFFFF_5050, 0xFFFF_9632, 0xFF3C_C8FF, 0xFF50_E080, 0xFFFF_64DC, 0xFF80_8088];

/// Colour swatches; Some(colour) when one is clicked (0 = none, when allowed).
fn swatch_row(ui: &mut Ui, r: Rect, key: &str, cur: u32, none: bool) -> Option<u32> {
    let th = ui.th;
    let s = ui.s();
    let sw = (r.h - 6 * s).max(10 * s);
    let mut x = r.x;
    let mut out = None;
    let opts: Vec<u32> = if none { std::iter::once(0).chain(SWATCHES.iter().copied()).collect() } else { SWATCHES.to_vec() };
    for (i, c) in opts.iter().enumerate() {
        if x + sw > r.right() {
            break;
        }
        let br = Rect::new(x, r.y + 3 * s, sw, sw);
        let b = ui.behave(id_n(key, i), br);
        if *c == 0 {
            ui.c.fill_round_rect(br, 3 * s, th.button);
            ui.c.line(br.x + 2 * s, br.bottom() - 2 * s, br.right() - 2 * s, br.y + 2 * s, s.max(1), crate::gfx::rgb(220, 80, 80));
        } else {
            ui.c.fill_round_rect(br, 3 * s, *c);
        }
        let curc = if cur == 0 { 0 } else { cur | 0xFF00_0000 };
        if curc == *c {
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

/// Caption style: how burned-in captions look, with a live sample.
use super::captions::CaptionStyle;

/// The sample's caption: long enough to run onto a second line (more with a
/// larger size or a shorter longest line).
const SAMPLE_TEXT: &str = "This is how your captions look on the video, and here is the second line of a longer caption";

fn sample_caption() -> super::captions::Caption {
    super::captions::Caption { start: 0.0, end: 2.0, text: SAMPLE_TEXT.into(), top: false, color: 0, check: false }
}

/// The sample frame's dusk colours: rows `y0..` of a frame `h` tall.
fn dusk(c: &mut crate::gfx::Canvas, y0: usize, h: usize) {
    for yy in 0..c.height() {
        let k = (y0 + yy as usize) as f32 / h.max(1) as f32;
        c.fill_rect(Rect::new(0, yy as i32, c.width() as i32, 1), crate::gfx::rgb((50.0 + 50.0 * k) as u8, (70.0 + 40.0 * k) as u8, (100.0 - 30.0 * k) as u8));
    }
}

/// The caption style sample at w x h: a dusk-coloured frame with a caption
/// drawn by the export's own caption drawing.
fn caption_sample(w: usize, h: usize, st: &super::captions::CaptionStyle) -> Vec<u32> {
    let mut c = crate::gfx::Canvas::new(w as i32, h as i32);
    dusk(&mut c, 0, h);
    for p in super::captions::caption_patches(w, h, &sample_caption(), 1.0, st, false) {
        c.blit_argb_rect(p.x, p.y, p.w, p.h, &p.px);
    }
    c.pixels().to_vec()
}

/// The caption close up: drawn on a full-size (1920 x 1080) frame as an export
/// draws it, then cut to the caption and a little around it. (w, h, pixels).
fn caption_closeup(st: &super::captions::CaptionStyle) -> (usize, usize, Vec<u32>) {
    let (fw, fh) = (1920i32, 1080i32);
    let patches = super::captions::caption_patches(fw as usize, fh as usize, &sample_caption(), 1.0, st, false);
    let Some(first) = patches.first() else { return (16, 9, vec![0; 16 * 9]) };
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x + first.w, first.y + first.h);
    for p in &patches {
        (x0, y0, x1, y1) = (x0.min(p.x), y0.min(p.y), x1.max(p.x + p.w), y1.max(p.y + p.h));
    }
    let pad = fh * 3 / 100;
    let (x0, y0, x1, y1) = ((x0 - pad).max(0), (y0 - pad).max(0), (x1 + pad).min(fw), (y1 + pad).min(fh));
    let (w, h) = ((x1 - x0).max(16), (y1 - y0).max(9));
    let mut c = crate::gfx::Canvas::new(w, h);
    dusk(&mut c, y0 as usize, fh as usize);
    for p in &patches {
        c.blit_argb_rect(p.x - x0, p.y - y0, p.w, p.h, &p.px);
    }
    (w as usize, h as usize, c.pixels().to_vec())
}

fn style_tab(ui: &mut Ui, ed: &mut Editor, tv: &mut TranscriptView, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let mut st = ed.cap_style.clone();
    let panel = r;
    // Pinned at the top (it stays in view while the settings below scroll):
    // the whole frame as an export draws it, and the caption close up.
    let gap = 6 * s;
    let (sample, close) = if r.w >= 460 * s {
        let fh = (r.h * 2 / 5).clamp(80 * s, 240 * s);
        let fw = (fh * 16 / 9).min(r.w * 45 / 100);
        let fh = fw * 9 / 16;
        (Rect::new(r.x, r.y, fw, fh), Rect::new(r.x + fw + gap, r.y, r.w - fw - gap, fh))
    } else {
        let fh = (r.w * 9 / 16).min((r.h / 3).max(60 * s));
        let fw = fh * 16 / 9;
        (Rect::new(r.x, r.y, fw, fh), Rect::new(r.x, r.y + fh + gap, r.w, (fh * 3 / 4).max(48 * s)))
    };
    let sample_px = caption_sample(sample.w.max(16) as usize, sample.h.max(9) as usize, &st);
    ui.c.blit_scaled(sample, &sample_px, sample.w.max(16) as usize, sample.h.max(9) as usize);
    ui.c.stroke_rect(sample, 1, with_alpha(0, 160));
    // The close-up: the caption alone, as large as the box allows.
    if !matches!(&tv.closeup_cache, Some((cs, ..)) if *cs == st) {
        let (w, h, px) = caption_closeup(&st);
        tv.closeup_cache = Some((st.clone(), w, h, px));
    }
    ui.c.fill_rect(close, th.panel_alt);
    if let Some((_, cw, ch, px)) = &tv.closeup_cache {
        // Its lines fill the box's height (much larger than in the frame): the
        // middle of the caption (lines are centred), as far as the box is wide.
        let (cw, ch) = (*cw, *ch);
        let sw = ((ch as f32 * close.w as f32 / close.h.max(1) as f32) as usize).clamp(1, cw);
        let x0 = (cw - sw) / 2;
        let mut part = vec![0u32; sw * ch];
        for yy in 0..ch {
            part[yy * sw..(yy + 1) * sw].copy_from_slice(&px[yy * cw + x0..yy * cw + x0 + sw]);
        }
        let k = (close.w as f32 / sw as f32).min(close.h as f32 / ch as f32);
        let (dw, dh) = ((sw as f32 * k) as i32, (ch as f32 * k) as i32);
        let dr = Rect::new(close.x + (close.w - dw) / 2, close.y + (close.h - dh) / 2, dw.max(1), dh.max(1));
        ui.c.blit_scaled(dr, &part, sw, ch);
        ui.c.stroke_rect(dr, 1, with_alpha(0, 160));
    }
    ui.tip(close, "The caption close up, as it is drawn on a 1080p export: its letters, outline, box and shadows");
    let mut y = sample.bottom().max(close.bottom()) + gap;
    // Zoom on hover: a magnifier under the pointer, the caption drawn 3x as big.
    let zl = "Zoom on hover";
    let zw = chip_w(ui, zl);
    let zr = Rect::new(r.x, y, zw, rh);
    if chip(ui, id("ts-zoom"), zr, zl, !tv.no_zoom) {
        tv.no_zoom = !tv.no_zoom;
    }
    ui.tip(zr, "Hover the sample to see the caption under the pointer magnified (its letters, outline and shadows up close)");
    y += rh + 6 * s;
    let loupe = (!tv.no_zoom && ui.hover(sample) && !ui.blocked).then_some((ui.inp.mx, ui.inp.my));
    // The settings: a scroll box under the pinned part.
    ui.c.hline(r.x, r.right(), y - 3 * s, 1, th.border);
    let view = ui.vscroll(id("cs-scroll"), Rect::new(r.x, y, r.w, (r.bottom() - y).max(0)), &mut tv.style_scroll, tv.style_h, rh * 3);
    ui.c.push_clip(view);
    let r = Rect::new(view.x, view.y - tv.style_scroll, view.w, view.h);
    let mut y = r.y;
    // Ready-made styles.
    let mut x = r.x;
    for (k, (name, preset)) in super::captions::style_presets().into_iter().enumerate() {
        let w = chip_w(ui, name);
        if x + w > r.right() && x > r.x {
            x = r.x;
            y += rh + 4 * s;
        }
        let on = st == CaptionStyle { font: st.font.clone(), ..preset.clone() };
        if chip(ui, id_n("cs-preset", k), Rect::new(x, y, w, rh), name, on) {
            st = CaptionStyle { font: st.font.clone(), ..preset };
        }
        x += w + 6 * s;
    }
    y += rh + 8 * s;
    // Font.
    let fname = if st.font.is_empty() { "Interface font".to_string() } else { super::design::file_name(&st.font) };
    ui.text_left(Rect::new(r.x, y, 70 * s, rh), "Font", th.text_dim);
    if ui.button(id("cs-font"), Rect::new(r.x + 70 * s, y, r.w - 70 * s, rh), &format!("{fname}  v")) {
        tv.fonts_open = !tv.fonts_open;
        if tv.fonts.is_none() {
            tv.fonts = Some(super::design::system_fonts());
        }
    }
    y += rh + 4 * s;
    let font_y = y;
    // Size.
    ui.text_left(Rect::new(r.x, y, 70 * s, rh), "Size", th.text_dim);
    let bw = 24 * s;
    let plus = Rect::new(r.right() - bw, y, bw, rh);
    let val = Rect::new(plus.x - 64 * s, y, 64 * s, rh);
    let minus = Rect::new(val.x - bw, y, bw, rh);
    ui.text_center(val, &format!("{:.1}%", st.size * 100.0), th.text);
    if ui.button(id("cs-minus"), minus, "-") {
        st.size = (st.size - 0.0025).max(0.015);
    }
    if ui.button(id("cs-plus"), plus, "+") {
        st.size = (st.size + 0.0025).min(0.15);
    }
    y += rh + 4 * s;
    for (k, label) in [(0, "Text"), (1, "Background"), (2, "Outline")] {
        ui.text_left(Rect::new(r.x, y, 80 * s, rh), label, th.text_dim);
        let cur = match k {
            0 => st.color,
            1 => st.bg & 0xFF_FFFF | if st.bg == 0 { 0 } else { 0xFF00_0000 },
            _ => st.outline,
        };
        if let Some(c) = swatch_row(ui, Rect::new(r.x + 80 * s, y, r.w - 80 * s, rh), &format!("cs-col{k}"), cur, k != 0) {
            match k {
                0 => st.color = c,
                1 => st.bg = if c == 0 { 0 } else { (c & 0xFF_FFFF) | (st.bg & 0xFF00_0000).max(0x4000_0000) },
                _ => st.outline = c,
            }
        }
        y += rh + 2 * s;
    }
    if st.bg != 0 {
        let a = st.bg >> 24;
        ui.text_left(Rect::new(r.x, y, 140 * s, rh), "Background opacity", th.text_dim);
        let plus = Rect::new(r.right() - bw, y, bw, rh);
        let val = Rect::new(plus.x - 64 * s, y, 64 * s, rh);
        let minus = Rect::new(val.x - bw, y, bw, rh);
        ui.text_center(val, &format!("{:.0}%", a as f32 / 2.55), th.text);
        let d: i32 = if ui.button(id("cs-a-minus"), minus, "-") { -26 } else if ui.button(id("cs-a-plus"), plus, "+") { 26 } else { 0 };
        if d != 0 {
            let na = (a as i32 + d).clamp(26, 255) as u32;
            st.bg = (st.bg & 0xFF_FFFF) | (na << 24);
        }
        y += rh + 2 * s;
    }
    let mut x = r.x;
    for (k, label, on) in [(0, "Bold", st.bold), (1, "At the top", st.top)] {
        let w = chip_w(ui, label);
        if x + w > r.right() && x > r.x {
            x = r.x;
            y += rh + 4 * s;
        }
        if chip(ui, id_n("cs-chip", k), Rect::new(x, y, w, rh), label, on) {
            match k {
                0 => st.bold = !st.bold,
                _ => st.top = !st.top,
            }
        }
        x += w + 6 * s;
    }
    y += rh + 6 * s;
    // Shadows, as in the Title designer: a drop shadow and an inner shadow.
    y = super::designer::shadow_controls(ui, r, y, 0, "Drop shadow", "Behind the letters, as if cast on a wall behind them", &mut st.shadow);
    y = super::designer::shadow_controls(ui, r, y, 1, "Inner shadow", "Inside the letters, cast from their edges", &mut st.inner);
    // Steppers: box padding, distance from the edge, longest line.
    for (k, label) in [(0, "Box padding"), (1, "From the edge"), (2, "Longest line")] {
        ui.text_left(Rect::new(r.x, y, 140 * s, rh), label, th.text_dim);
        let plus = Rect::new(r.right() - bw, y, bw, rh);
        let val = Rect::new(plus.x - 64 * s, y, 64 * s, rh);
        let minus = Rect::new(val.x - bw, y, bw, rh);
        let shown = match k {
            0 => format!("{:.0}%", st.pad * 100.0),
            1 => format!("{:.0}%", st.margin * 100.0),
            _ => if st.max_chars == 0 { "any".to_string() } else { format!("{} letters", st.max_chars) },
        };
        ui.text_center(val, &shown, th.text);
        let d: i32 = if ui.button(id_n("cs-st-minus", k), minus, "-") { -1 } else if ui.button(id_n("cs-st-plus", k), plus, "+") { 1 } else { 0 };
        if d != 0 {
            match k {
                0 => st.pad = (st.pad + d as f32 * 0.25).clamp(0.0, 3.0),
                1 => st.margin = (st.margin + d as f32 * 0.01).clamp(0.0, 0.4),
                _ => st.max_chars = (st.max_chars as i32 + d * 4).clamp(0, 80) as u32,
            }
        }
        y += rh + 2 * s;
    }
    // Karaoke: the colour words turn as they are spoken (none = off).
    ui.text_left(Rect::new(r.x, y, 80 * s, rh), "Karaoke", th.text_dim);
    if let Some(c) = swatch_row(ui, Rect::new(r.x + 80 * s, y, r.w - 80 * s, rh), "cs-kar", st.karaoke, true) {
        st.karaoke = c;
    }
    y += rh + 6 * s;
    if ui.button(id("cs-reset"), Rect::new(r.x, y, 140 * s, rh), "Default style") {
        st = super::captions::CaptionStyle::default();
    }
    ui.text_wrap(Rect::new(r.x, y + rh + 6 * s, r.w, 3 * rh), "Used when captions are burned into exports (Burn into exports). In the preview, captions read as text under the picture. Each line can go to the top (v) or take a speaker's colour (o) in the Transcript.", th.text_faint);
    tv.style_h = y + rh + 6 * s + 3 * rh - r.y;
    ui.c.pop_clip();
    let r = panel;
    // The magnifier, over everything else in the tab.
    if let Some((mx, my)) = loupe {
        const K: usize = 3;
        let (bw, bh) = (sample.w.max(16) as usize * K, sample.h.max(9) as usize * K);
        let fresh = !matches!(&tv.zoom_cache, Some((cs, w, h, _)) if *cs == st && *w == bw && *h == bh);
        if fresh {
            tv.zoom_cache = Some((st.clone(), bw, bh, caption_sample(bw, bh, &st)));
        }
        if let Some((_, _, _, big)) = &tv.zoom_cache {
            // A box of the sample around the pointer, shown K times as big.
            let lw = (sample.w * 2 / 3).clamp(160 * s, 420 * s);
            let lh = lw * 9 / 16;
            let (cw, ch) = (lw as usize, lh as usize);
            let cx = ((mx - sample.x) as usize * K).saturating_sub(cw / 2).min(bw.saturating_sub(cw));
            let cy = ((my - sample.y) as usize * K).saturating_sub(ch / 2).min(bh.saturating_sub(ch));
            let mut crop = vec![0u32; cw * ch];
            for yy in 0..ch.min(bh) {
                let row = &big[(cy + yy) * bw + cx..(cy + yy) * bw + (cx + cw).min(bw)];
                crop[yy * cw..yy * cw + row.len()].copy_from_slice(row);
            }
            let full = ui.c.bounds();
            let lx = (mx - lw / 2).clamp(full.x + 4 * s, full.right() - lw - 4 * s);
            let ly = if my - lh - 16 * s >= full.y { my - lh - 16 * s } else { my + 20 * s };
            let lr = Rect::new(lx, ly, lw, lh);
            ui.c.push_clip(full);
            ui.c.fill_rect(lr.shrink(-3 * s), th.panel);
            ui.c.blit_scaled(lr, &crop, cw, ch);
            ui.outline(lr.shrink(-3 * s), 4 * s, true);
            ui.c.pop_clip();
            ui.st.cursor = crate::platform::Cursor::Arrow;
        }
    }
    // The font list, over the settings.
    if tv.fonts_open {
        // (Within the settings' box, from the Font row down.)
        let top = font_y.clamp(view.y, view.bottom());
        let fl = Rect::new(r.x, top, r.w, (view.bottom() - top).max(4 * rh));
        ui.c.fill_round_rect(fl.shrink(-2 * s), 4 * s, th.border);
        ui.c.fill_rect(fl, th.panel_alt);
        let fonts = tv.fonts.clone().unwrap_or_default();
        let fl = ui.vscroll(id("ts-font-bar"), fl, &mut tv.font_scroll, (fonts.len() as i32 + 1) * rh, rh * 3);
        ui.c.push_clip(fl);
        let mut fy = fl.y - tv.font_scroll;
        let mut picked = None;
        for (i, (name, path)) in std::iter::once(("Interface font".to_string(), String::new())).chain(fonts).enumerate() {
            let rr = Rect::new(fl.x, fy, fl.w, rh);
            if fy + rh >= fl.y && fy <= fl.bottom() {
                let b = ui.behave(id_n("cs-fontrow", i), rr);
                if b.hovered {
                    ui.c.fill_rect(rr, th.tab_hover);
                }
                ui.text_left(rr.shrink_xy(8 * s, 0), &name, if path == st.font { th.accent_hover } else { th.text });
                if b.clicked {
                    picked = Some(path);
                }
            }
            fy += rh;
        }
        ui.c.pop_clip();
        if let Some(p) = picked {
            st.font = p;
            tv.fonts_open = false;
        } else if ui.inp.pressed[0] && !fl.contains(ui.inp.mx, ui.inp.my) {
            tv.fonts_open = false;
        }
    }
    if st != ed.cap_style {
        ed.cap_style = st;
        out.push(Action::Notify("Caption style changed (saved with the project)".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_join_lines() {
        let mut caps = vec![Caption { start: 0.0, end: 4.0, text: "one two three four".into(), top: false, color: 0, check: false }, Caption { start: 5.0, end: 6.0, text: "five".into(), top: false, color: 0, check: false }];
        assert!(split_caption(&mut caps, 0, 2.0));
        assert_eq!(caps.len(), 3);
        assert_eq!((caps[0].text.as_str(), caps[0].end), ("one two", 2.0));
        assert_eq!((caps[1].text.as_str(), caps[1].start), ("three four", 2.0));
        assert!(!split_caption(&mut caps, 2, 5.05), "too close to the start");
        assert!(join_caption(&mut caps, 1));
        assert_eq!((caps[1].text.as_str(), caps[1].start, caps[1].end), ("three four five", 2.0, 6.0));
        assert!(!join_caption(&mut caps, 1));
    }
}
