// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
use crate::ui::form::{self, FormCol};
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};

#[derive(Default)]
pub struct TranscriptView {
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
    /// Cached system fonts for the caption-style compact select.
    fonts: Option<Vec<(String, String)>>,
    pub tab: usize,
    scroll: i32,
    editing: Option<usize>,
    field: TextField,
    followed: Option<usize>,
    /// The playhead's flag was in view, and it was playing, the last time this was drawn.
    flag_seen: bool,
    was_playing: bool,
    quiet_scroll: i32,
    /// Last click on a line (line, when): a second click soon after edits it.
    last_click: Option<(usize, std::time::Instant)>,
    /// The picked line (outlined), and a line to scroll into view next frame.
    selected: Option<usize>,
    want_scroll: Option<usize>,
    /// Typing who says this line.
    naming: Option<usize>,
    name_field: TextField,
    /// The speech model list (open over everything; drawn by `draw_picker`).
    pub picker: Option<Picker>,
}

/// The speech model list: languages on the left, the model sizes for the one
/// picked on the right (Tiephoid's own models first), or the licences.
#[derive(Clone, Debug)]
pub struct Picker {
    /// The face it opened from (clicks on it don't close the list).
    pub anchor: Rect,
    /// The language whose sizes are shown (an index into LANGS); None: Tiephoid's own models.
    pub lang: Option<usize>,
    scroll: i32,
    pub licences: bool,
    text_scroll: i32,
    text_h: i32,
}

impl Picker {
    pub fn new(anchor: Rect, pick: &str) -> Picker {
        let lang = match super::whisper_models::parse(pick) {
            Some(super::whisper_models::Pick::Size(_, l)) | Some(super::whisper_models::Pick::File(_, l)) => crate::media::whisper::LANGS.iter().position(|x| x.0 == l),
            None => None,
        };
        Picker { anchor, lang, scroll: 0, licences: false, text_scroll: 0, text_h: 0 }
    }
}


impl TranscriptView {
    /// Typing into a line (keys belong to the panel).
    pub fn typing(&self) -> bool {
        self.editing.is_some() || self.naming.is_some()
    }
    /// Drop selection / edit / scroll state when every line is cleared.
    pub fn clear_lines_ui(&mut self) {
        self.selected = None;
        self.editing = None;
        self.naming = None;
        self.followed = None;
        self.scroll = 0;
        self.last_click = None;
        self.want_scroll = None;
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

#[cfg(test)]
pub fn selected_line(tv: &TranscriptView) -> Option<usize> {
    tv.selected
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
    let conf = c.confirmed;
    caps[i] = Caption { start: c.start, end: t, text: words[..k].join(" "), top: false, color: 0, check: false, confirmed: conf, heard: c.heard, chan: c.chan, who: c.who.clone() };
    caps.insert(i + 1, Caption { start: t, end: c.end, text: words[k..].join(" "), top: false, color: 0, check: false, confirmed: conf, heard: c.heard, chan: c.chan, who: c.who });
    true
}

/// Join caption `i` with the one after it.
pub fn join_caption(caps: &mut Vec<Caption>, i: usize) -> bool {
    if i + 1 >= caps.len() {
        return false;
    }
    let next = caps.remove(i + 1);
    let c = &mut caps[i];
    // Two people's lines as one: nobody's in particular.
    if c.who != next.who {
        c.who.clear();
        c.chan = 0;
        if c.heard != next.heard {
            c.heard = 0;
        }
    }
    c.confirmed = c.confirmed && next.confirmed;
    c.check = c.check || next.check;
    c.end = c.end.max(next.end);
    c.text = format!("{} {}", c.text.trim(), next.text.trim()).trim().to_string();
    true
}

/// The next text size up or down (in tenths: 10, 13, 16, 20, 25, 30).
/// How far down the lines (`row_h` each) the playhead is: within the line being said by the
/// share of it said, else on the divider after the last one said.
fn flag_place(caps: &[Caption], now: f64, row_h: i32) -> i32 {
    match caps.iter().position(|c| now >= c.start && now < c.end) {
        Some(i) => i as i32 * row_h + ((now - caps[i].start) / (caps[i].end - caps[i].start).max(1e-6) * row_h as f64) as i32,
        None => caps.iter().take_while(|c| c.start <= now).count() as i32 * row_h,
    }
}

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
            tv.naming = None;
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
/// `room`: (group, width) kept free after that group's buttons; its place comes back.
fn grouped_rows(ui: &mut Ui, key: &str, r: Rect, groups: &[(&str, &[GroupButton])], room: Option<(usize, i32)>) -> (Option<usize>, i32, Option<Rect>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let name_w = groups.iter().map(|(n, _)| ui.measure(n)).max().unwrap_or(0) + 10 * s;
    let side = r.w >= name_w + 160 * s;
    let mut y = r.y;
    let mut hit = None;
    let mut kept = None;
    for (gi, (name, list)) in groups.iter().enumerate() {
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
        if let Some((_, w)) = room.filter(|(g, _)| *g == gi) {
            let w = w.min(r.right() - left);
            if x + w > r.right() && x > left {
                x = left;
                y += rh + 4 * s;
            }
            kept = Some(Rect::new(x, y, w, rh));
        }
        y += rh + 4 * s;
    }
    (hit, y - 4 * s, kept)
}

fn transcript_tab(ui: &mut Ui, ed: &mut Editor, tv: &mut TranscriptView, r: Rect, out: &mut Vec<Action>) {
    // One speech channel: unset lines belong to that person.
    ed.default_speaker_when_alone();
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
    let lines_n = ed.captions.iter().filter(|c| !c.text.trim().is_empty()).count();
    let confirmed_n = super::captions::training_material(&ed.captions).len();
    let confirm_label = format!("Confirmed {confirmed_n} / {lines_n}");
    let confirm_tip = format!("{confirmed_n} of {lines_n} lines are confirmed. Click to confirm every line at once (for a whole import you trust, or after you have checked them all); one line at a time: the tick on each line. Only confirmed lines are used for voice training. One undo step");
    let speech_tip = "Listens only to the audio channels marked CC Captions (right-click a channel's name to mark it) with Tiephoid's own recogniser and adds lines where there are none. With no channel marked, it doesn't run. An early, optional extra: check the lines.";
    // The model to transcribe with (beside the button): a face that opens the list.
    let models = super::voice_fit::models_now();
    let picked = super::voice_fit::pick();
    let picked_file = if picked.is_empty() { super::voice_fit::STANDARD.to_string() } else { picked.clone() };
    let mut face = super::whisper_models::pick_label(&picked).unwrap_or_else(|| {
        let own = models.iter().find(|m| m.file.eq_ignore_ascii_case(&picked_file)).map(|m| m.name.clone());
        own.unwrap_or_else(|| format!("{} (missing)", super::voice_fit::display_name(&picked_file)))
    });
    if let Some(d) = &ed.whisper_dl {
        face = format!("Downloading {} ({}%)", super::whisper_models::size(d.id).map_or("", |s| s.name), d.percent());
    }
    let face = format!("{face}  v");
    let pick_w = crate::ui::form::select_w(ui, &face, 260 * s);
    let (hit, mut y, pick_r) = grouped_rows(
        ui,
        "tr-act",
        r,
        &[
            ("Speech", &[(0, speech_label, speech_tip, true)]),
            ("Files", &[(2, "Import .srt", "Add lines from a SubRip (.srt) or WebVTT (.vtt) file", false), (3, "Export .srt", "Save the lines as a SubRip file", false)]),
            (
                "Check",
                &[
                    (7, &unsure_label, "Go to the next line to check (marked orange): \"(inaudible)\" where a word couldn't be made out, or a word the recogniser wasn't sure of. Retype it (double-click), or press Enter on it if it's right; it is then confirmed (its tick turns green)", false),
                    (9, &confirm_label, &confirm_tip, false),
                    (4, &foul_label, "Go to the next line with a foul word (they're marked red in the list), to keep the video within YouTube's rules", false),
                    (5, "Censor", "Mask foul words in the lines (\"f***\") and mute them on the CC channels (one undo step)", false),
                    (6, "Find retakes", "A marker on the timeline where you ask for a retake (\"let's redo that\") and at each foul word, also when a phrase runs over several lines. Nothing is cut. The phrases: Preferences > Captions (one undo step)", false),
                    (8, "Cut fillers", "Cut filler words (\"um\", \"uh\") as areas; silences are left to Quiet times (one undo step; the Areas panel can keep any). Exact with captions from speech; from an .srt they're suggestions to look at. The word list: Preferences > Captions", false),
                ],
            ),
        ],
        Some((0, pick_w)),
    );
    if let Some(pr) = pick_r {
        let open = tv.picker.is_some();
        // The list hangs from the face wherever the panel is now.
        if let Some(p) = tv.picker.as_mut() {
            p.anchor = pr;
        }
        let b = ui.behave(id("tr-model"), pr);
        ui.button_face(pr, ui.radius(), &b, true);
        ui.c.push_clip(pr.shrink_xy(6 * s, 0));
        ui.text_left(pr.shrink_xy(8 * s, 0), &face, if open { th.accent_hover } else { th.text });
        ui.c.pop_clip();
        ui.tip(pr, "The speech model Transcribe uses: Tiephoid's own, or Whisper in your language (pick a language, then a size; a size not on this PC yet downloads first). Kept for next time.");
        if b.clicked {
            tv.picker = if open { None } else { Some(Picker::new(pr, &picked)) };
        }
    }
    match hit {
        Some(0) => {
            if let Some(j) = &ed.speech {
                j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            } else {
                out.push(Action::Transcribe);
            }
        }
        Some(2) => out.push(Action::ImportSrt),
        Some(3) => out.push(Action::ExportSrt),
        Some(9) => {
            let n = super::captions::confirm_all_captions(ed);
            let mat = super::captions::training_material(&ed.captions).len();
            out.push(Action::Notify(if n == 0 {
                if mat == 0 {
                    "No lines confirmed for training yet".into()
                } else {
                    format!("Every line is already confirmed ({mat} for training)")
                }
            } else {
                format!("{n} line(s) confirmed ({mat} for voice training; one undo takes that back)")
            }));
        }
        Some(4) => {
            // The next line with a foul word after the selected one (round again at the end).
            // Foul markers on the timeline at each one (one undo step, never twice).
            ed.mark_foul();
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
        Some(8) => out.push(Action::CutFillers),
        Some(6) => {
            let (r, f) = ed.mark_retakes_and_foul();
            out.push(Action::Notify(if r + f == 0 { "No new retakes or foul words found in the captions".into() } else { format!("Marked {r} retake(s) and {f} foul word(s) on the timeline; nothing is cut. Ctrl+Z takes the markers back") }));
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
    // Always there (the button on the list shows only with the flag out of view).
    let mut to_playhead = false;
    if !ed.captions.is_empty() {
        let w = ui.measure("Go to playhead") + 20 * s;
        if cx + w > r.right() && cx > r.x {
            cx = r.x;
            y += rh + 4 * s;
        }
        let br = Rect::new(cx, y, w.min(r.w), rh);
        ui.tip(br, "Scroll the lines to where the playhead is (the playhead stays)");
        to_playhead = ui.button(id("tr-go-playhead"), br, "Go to playhead");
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
        // The playhead to its end: the next line goes after it.
        if let Some(c) = ed.captions.get(i) {
            ed.program.playing = false;
            ed.program.position = c.end;
        }
        tv.start_edit(ed, i);
    }
    ui.tip(pr, "A new line at the playhead, ready to type");
    // All the way to the left: clear every line (one undo brings them back).
    let cl = if ui.measure("Clear all") + 22 * s <= pr.x - r.x { "Clear all" } else { "Clear" };
    let cw = ui.measure(cl) + 16 * s;
    if n > 0 && r.x + cw + 6 * s <= pr.x {
        let cr = Rect::new(r.x, y, cw, rh);
        ui.tip(cr, "Remove every transcript line (and the word times from speech). One undo brings them all back");
        if ui.button(id("tr-clear"), cr, cl) {
            // Panel holds `tv` via mem::take; clear the live copy here. Also refresh
            // `n` below — a stale pre-clear count indexed past an emptied Vec.
            let k = ed.clear_captions();
            tv.clear_lines_ui();
            out.push(Action::Notify(format!("Cleared {k} line(s) from the transcript (Undo brings them back)")));
        }
    }
    ui.text_right(Rect::new(pr.right(), y, r.right() - pr.right(), rh), &txt, th.text_dim);
    y += rh + 2 * s;

    // Re-read after Clear: a count taken before clear must not drive the list.
    let n = ed.captions.len();
    // The lines.
    let list = Rect::new(r.x, y, r.w, (r.bottom() - y).max(rh * 2));
    ui.c.fill_rect(list, th.panel_alt);
    if n == 0 {
        let msg = if listening { format!("Listening... {pct}%") } else if !super::captions::can_hear() { "No lines yet: + for a line, or Transcribe speech (needs a speech model)".to_string() } else { "No lines yet: Transcribe speech, or + for a line".to_string() };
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
    // Playing: the list goes along, unless it was scrolled away from the playhead to read elsewhere.
    let along = tv.flag_seen || !tv.was_playing;
    tv.was_playing = ed.program.playing;
    if ed.program.playing && along && current.is_some() && current != tv.followed && !tv.typing() {
        let i = current.unwrap_or(0) as i32;
        tv.scroll = i * row_h - list.h / 3;
    }
    tv.followed = current;
    if let Some(i) = tv.want_scroll.take() {
        tv.scroll = i as i32 * row_h - list.h / 3;
    }
    let whole = list;
    if to_playhead {
        tv.scroll = flag_place(&ed.captions, now, row_h) - list.h / 3;
    }
    let list = ui.vscroll(id("tr-bar"), list, &mut tv.scroll, n as i32 * row_h, row_h * 3 / 2);
    // Where the playhead is among the lines: a flag in the strip on the left, a mark on the
    // scroll bar, and with the flag out of view a button that goes to it.
    let flag = flag_place(&ed.captions, now, row_h);
    if whole.right() - list.right() > 2 * s {
        let my = whole.y + (whole.h as i64 * flag as i64 / (n as i64 * row_h as i64).max(1)) as i32;
        ui.c.fill_rect(Rect::new(list.right() + 2 * s, (my - s).clamp(whole.y, whole.bottom() - 2 * s), whole.right() - list.right() - 2 * s, 2 * s), th.playhead);
    }
    let fy = list.y + flag - tv.scroll;
    tv.flag_seen = fy >= list.y && fy <= list.bottom();
    let strip = Rect::new(list.x, list.y, 12 * s, list.h);
    let to_flag = (!tv.flag_seen).then(|| {
        let label = format!("{} Playhead {}", if fy < list.y { "^" } else { "v" }, super::editor::timecode(now, ed.fps));
        let w = (ui.measure(&label) + 20 * s).min(list.w);
        let b = Rect::new(list.cx() - w / 2, if fy < list.y { list.y + 4 * s } else { list.bottom() - rh - 4 * s }, w, rh);
        // (Before the lines, so a press on it is not theirs; drawn after them.)
        let bh = ui.behave(id("tr-to-flag"), b);
        if bh.clicked {
            tv.scroll = flag - list.h / 3;
        }
        (b, bh, label)
    });
    let list = Rect::new(strip.right(), list.y, list.w - strip.w, list.h);
    ui.c.push_clip(list);
    let fps = ed.fps;
    let mut action: Option<(usize, u8)> = None;
    let mut commit: Option<(usize, String, bool)> = None;
    let mut named: Option<(usize, String)> = None;
    let speakers = ed.speaker_names();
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
            ui.c.fill_rect(Rect::new(rr.x, rr.y + s, 3 * s, rr.h - 2 * s), th.mark_area);
        } else if unsure.contains(&i) {
            ui.c.fill_rect(Rect::new(rr.x, rr.y + s, 3 * s, rr.h - 2 * s), th.mark_quiet);
        }
        // A retake asked for in it (its marker's colour, at the right).
        if ed.markers.iter().any(|m| m.kind == super::editor::MarkerKind::Retake && m.t > c.start - 0.02 && m.t < c.end) {
            ui.c.fill_rect(Rect::new(rr.right() - 3 * s, rr.y + s, 3 * s, rr.h - 2 * s), th.marker_retake);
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
        // Confirmed by you: green with a tick; to check: faint orange.
        {
            let b = Rect::new(bx, top.y + s, bw, rh - 2 * s);
            let bb = ui.behave(id_n("tr-ok", i), b);
            let col = ui.chip_face(b, ui.radius().min(b.h / 3), c.confirmed, bb.hovered);
            ui.icon(b.shrink(2 * s), crate::ui::Icon::Check, col);
            ui.tip(
                b,
                if c.confirmed {
                    "Confirmed: this line is right, so voice training can learn from it. Click to take that back"
                } else {
                    "Not confirmed yet: when the words are right (correct them first: double-click the text), click to confirm the line"
                },
            );
            if bb.clicked {
                action = Some((i, 8));
            }
            bx -= bw + 3 * s;
        }
        // Who says it: a compact dropdown of the channels, people and names, or a new name typed here.
        let wx = tr.right() + 60 * s;
        let room = bx + bw - 3 * s - wx;
        // (A narrow panel has no room up there: in front of the text.)
        let low = room < 48 * s;
        let (wx, wy, room) = if low { (rr.x + 6 * s, ry + rh + s, (rr.w * 2 / 5).min(140 * s)) } else { (wx, top.y + s, room) };
        let mut text_x = rr.x + 6 * s;
        {
            let trains_as = ed.training_person_for(&c);
            let b = Rect::new(wx, wy, form::select_w(ui, if c.who.is_empty() { "Who?" } else { &c.who }, room.min(160 * s)).min(room), rh - 2 * s);
            let field = Rect::new(wx, b.y, room.min(180 * s), b.h);
            if low {
                text_x = if tv.naming == Some(i) { field.right() } else { b.right() } + 4 * s;
            }
            if tv.naming == Some(i) {
                // Typing the name: Enter keeps it, Escape (or an empty name) leaves it as it was.
                tv.name_field.focused = true;
                let ev = tv.name_field.ui(ui, field, "Name...");
                let esc = ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape);
                if ev.enter || ev.tab.is_some() || esc || !tv.name_field.focused {
                    if !esc && !tv.name_field.text.trim().is_empty() {
                        named = Some((i, tv.name_field.text.clone()));
                    }
                    tv.naming = None;
                }
            } else {
                let mut opts: Vec<&str> = vec!["Who?"];
                opts.extend(speakers.iter().map(String::as_str));
                let new_at = opts.len();
                opts.push("Name this line...");
                let cur = if c.who.is_empty() { 0 } else { speakers.iter().position(|n| super::captions::same_speaker(n, &c.who)).map_or(0, |k| k + 1) };
                let heard = ed.channel_by_id(c.heard).map(|t| format!(" Heard on {} ({}).", ed.tracks[t].name, ed.speaker_name(t))).unwrap_or_default();
                let how = if c.who.is_empty() {
                    "Who says this line."
                } else if c.chan != 0 {
                    "Who says this line: the channel's name, and it follows when the channel is renamed."
                } else {
                    "Who says this line: a name of its own, which stays when a channel is renamed."
                };
                let trains = if trains_as.is_empty() { String::new() } else { format!(" Trains as {trains_as}.") };
                ui.tip(b, &format!("{how}{heard}{trains}"));
                let face = if c.who.is_empty() { "Who?" } else { c.who.as_str() };
                if let Some(pick) = form::select_face(ui, id_n("tr-who", i), b, Some(face), &opts, &[], cur, &[]) {
                    if pick == new_at {
                        tv.naming = Some(i);
                        tv.editing = None;
                        tv.name_field.set(&c.who);
                        tv.name_field.select_all();
                        tv.name_field.focused = true;
                    } else {
                        named = Some((i, if pick == 0 { String::new() } else { speakers[pick - 1].clone() }));
                    }
                }
            }
        }
        // Bottom row: the text.
        let text_r = Rect::new(text_x, ry + rh + s, rr.right() - 6 * s - text_x, text_h - 2 * s);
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
    // The flag: beside the line being said, as far down it as it has been said; between two
    // lines on their divider, with a line across.
    ui.c.push_clip(Rect::new(strip.x, strip.y, strip.w + list.w, strip.h));
    ui.c.fill_rect(strip, th.panel);
    if tv.flag_seen {
        if current.is_none() {
            ui.c.hline(strip.x, list.right(), fy - s, 2 * s, th.playhead);
        }
        let half = 5 * s;
        let at = fy.clamp(strip.y + half, (strip.bottom() - half).max(strip.y + half)) as f32;
        let (x0, x1, x2, h) = (strip.x as f32, (strip.x + 5 * s) as f32, (strip.right() - s) as f32, half as f32);
        ui.c.fill_polys(&[vec![(x0, at - h), (x1, at - h), (x2, at), (x1, at + h), (x0, at + h)]], th.playhead);
    }
    ui.tip(strip, &format!("The playhead among the lines: {}", super::editor::timecode(now, fps)));
    if let Some((b, bh, label)) = to_flag {
        ui.button_face(b, ui.radius(), &bh, true);
        ui.text_center(b, &label, if bh.hovered { th.accent_hover } else { th.text });
        ui.tip(b, "Show the lines at the playhead");
    }
    ui.c.pop_clip();
    if let Some((i, who)) = named {
        ed.name_line(i, &who);
    }
    if let Some((i, text, next)) = commit {
        let cut = if ed.edit_by_text { super::captions::cut_removed_words(ed, i, text.clone()) } else { None };
        match cut {
            Some((n, true)) => out.push(Action::Notify(format!("Cut {n} stretch(es) of words from the timeline (the clips closed up; one undo puts the words back)"))),
            Some((n, false)) => out.push(Action::Notify(format!("Flagged {n} stretch(es) of words to cut (where they were said isn't known exactly, so they're blue suggestions: check them on the timeline, then close them to cut)"))),
            None => super::captions::commit_line(ed, i, text),
        }
        // Done: on top of a line of its voice (its speaker changed), it goes after it.
        let i = match ed.settle_caption(i) {
            Some(j) => {
                ed.program.playing = false;
                ed.program.position = ed.captions[j].end;
                out.push(Action::Notify("The line sat on another of the same voice: moved to just after it".into()));
                j
            }
            None => i,
        };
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
                tv.editing = None;
                tv.selected = None;
                // Editing by the text: the line's speech goes from the timeline too.
                if ed.edit_by_text && !ed.captions[i].text.trim().is_empty() {
                    let before = ed.captions.len();
                    if super::captions::cut_removed_words(ed, i, String::new()).is_some() {
                        // The cut line has (almost) no time left and was dropped; else drop it now.
                        if ed.captions.len() == before {
                            ed.captions.remove(i);
                        }
                        out.push(Action::Notify("Deleted the line and cut its speech from the timeline (one undo puts it back)".into()));
                    }
                } else {
                    ed.record_edit("Delete caption");
                    ed.captions.remove(i);
                }
            }
            6 => {
                ed.record_edit("Caption at the top");
                ed.captions[i].top = !ed.captions[i].top;
            }
            8 => {
                let on = !ed.captions[i].confirmed;
                ed.record_edit(if on { "Confirm line" } else { "Take back the line's confirmation" });
                ed.captions[i].confirmed = on;
                if on {
                    ed.captions[i].check = false;
                }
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
            (if busy { "Listening..." } else { "Find quiet times" }, "Listen to the Voice channels (all audio channels when none is) and mark where nobody talks", true),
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
                    out.push(Action::ConfirmDelete(format!("the Quiet times preset \"{name}\""), Box::new(Action::DeleteQuietPreset(name))));
                }
                ui.tip(dr, &format!("Delete your preset \"{}\" (the settings stay as they are)", mine[i].0));
            }
        }
        y += rh + 6 * s;
    }
    y += 6 * s;
    // Under the list, always in view: Clear all (left) and Confirm all (right).
    let foot = Rect::new(r.x, r.bottom() - rh, r.w, rh);
    // What these settings find, on a made-up example (left out where the list would have no room).
    if foot.y - y > 110 * s + 4 * rh {
        y += super::quiet::draw_example(ui, Rect::new(r.x, y, r.w, 0), &ed.quiet.settings) + 6 * s;
    }
    // The quiet stretches.
    let list = Rect::new(r.x, y, r.w, (foot.y - 6 * s - y).max(0));
    let (n_marks, n_cut, _) = ed.quiet_counts();
    let cl = "Clear all";
    let cr = Rect::new(foot.x, foot.y, ui.measure(cl) + 20 * s, rh);
    let ok = "Confirm all";
    let ow = ui.measure(ok) + 24 * s;
    let or = Rect::new(foot.right() - ow, foot.y, ow, rh);
    if n_marks == 0 || busy {
        for (b, t) in [(cr, cl), (or, ok)] {
            ui.c.fill_round_rect(b, 4 * s, with_alpha(th.button, 110));
            ui.text_center(b, t, th.text_faint);
        }
    } else {
        ui.tip(cr, "Remove every quiet-time mark; the video stays as it is. Other areas stay. One undo step.");
        if ui.button(id("tq-clear"), cr, cl) {
            let n = ed.clear_quiet();
            out.push(Action::Notify(format!("Cleared {n} quiet time(s); nothing was cut. Ctrl+Z brings them back")));
        }
        ui.tip(or, &format!("Cut the {n_cut} quiet time(s) set to Cut out of the video and close the gaps; those set to Keep stay in and lose their mark. Other areas stay. One undo step."));
        if ui.accent_button(id("tq-confirm"), or, ok) {
            let f = ed.confirm_quiet();
            let kept = if f.dismissed > 0 { format!("; {} kept", f.dismissed) } else { String::new() };
            out.push(Action::Notify(format!("Cut {} quiet time(s), {} shorter{kept}. Ctrl+Z to undo", f.cuts, super::quiet::fmt_secs(f.secs))));
        }
    }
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
            ui.c.line(br.x + 2 * s, br.bottom() - 2 * s, br.right() - 2 * s, br.y + 2 * s, s.max(1), th.warn_text);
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
const SAMPLE_TEXT: &str = "This is how your captions look on the video, and a second line";

fn sample_caption() -> super::captions::Caption {
    super::captions::Caption { start: 0.0, end: 2.0, text: SAMPLE_TEXT.into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }
}

/// The sample frame's dusk colours: rows `y0..` of a frame `h` tall.
fn dusk(c: &mut crate::gfx::Canvas, y0: usize, h: usize) {
    for yy in 0..c.height() {
        let k = (y0 + yy as usize) as f32 / h.max(1) as f32;
        c.fill_rect(Rect::new(0, yy, c.width(), 1), crate::gfx::rgb((50.0 + 50.0 * k) as u8, (70.0 + 40.0 * k) as u8, (100.0 - 30.0 * k) as u8));
    }
}

/// The caption close up: drawn on a 1080 high frame as an export draws it (a
/// square one, so the lines wrap short and the close-up stays compact; sizes
/// follow the height, so the letters match a 1080p export), then cut to the
/// caption and a little around it. (w, h, pixels).
fn caption_closeup(st: &super::captions::CaptionStyle) -> (usize, usize, Vec<u32>) {
    let (fw, fh) = (1080i32, 1080i32);
    let patches = super::captions::caption_patches(fw as usize, fh as usize, &sample_caption(), 1.0, st, false);
    let Some(first) = patches.first() else { return (16, 9, vec![0; 16 * 9]) };
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x + first.w, first.y + first.h);
    for p in &patches {
        (x0, y0, x1, y1) = (x0.min(p.x), y0.min(p.y), x1.max(p.x + p.w), y1.max(p.y + p.h));
    }
    let pad = fh * 2 / 100;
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
    // the caption close up, as large as the box allows (the text shows best).
    let gap = 6 * s;
    // The close-up: the whole caption (every line, end to end), scaled to fit
    // a rounded box whose height follows the caption's shape.
    if !matches!(&tv.closeup_cache, Some((cs, ..)) if *cs == st) {
        let (w, h, px) = caption_closeup(&st);
        tv.closeup_cache = Some((st.clone(), w, h, px));
    }
    let (rad, m) = (8 * s, 8 * s);
    let (cw, ch) = tv.closeup_cache.as_ref().map(|(_, w, h, _)| (*w, *h)).unwrap_or((16, 9));
    let fit_h = ((r.w - 2 * m).max(1) as f32 * ch as f32 / cw.max(1) as f32) as i32 + 2 * m;
    let close = Rect::new(r.x, r.y, r.w, fit_h.clamp(48 * s, (r.h * 2 / 5).max(48 * s)));
    ui.c.fill_round_rect(close, rad, th.panel_alt);
    if let Some((_, cw, ch, px)) = &tv.closeup_cache {
        let (cw, ch) = (*cw, *ch);
        let inner = Rect::new(close.x + m, close.y + m, (close.w - 2 * m).max(1), (close.h - 2 * m).max(1));
        let k = (inner.w as f32 / cw as f32).min(inner.h as f32 / ch as f32);
        let (dw, dh) = ((cw as f32 * k) as i32, (ch as f32 * k) as i32);
        let dr = Rect::new(inner.x + (inner.w - dw) / 2, inner.y + (inner.h - dh) / 2, dw.max(1), dh.max(1));
        ui.c.blit_scaled(dr, px, cw, ch);
        ui.c.round_corners(dr, 5 * s, th.panel_alt);
    }
    ui.outline(close, rad, false);
    ui.tip(close, "The caption close up, as it is drawn on a 1080p export: its letters, outline, box and shadows");
    let y = close.bottom() + gap + 3 * s;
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
    let form = FormCol::new(ui, r.x, r.w, &["Font", "Size", "Text", "Background", "Outline", "Background opacity", "Box padding", "From the edge", "Longest line", "Karaoke"]);
    // Font (compact select — visual reference for every multi-option dropdown).
    {
        if tv.fonts.is_none() {
            tv.fonts = Some(super::design::system_fonts());
        }
        let fonts = tv.fonts.as_ref().unwrap();
        let mut names: Vec<String> = vec!["Interface font".into()];
        let mut paths: Vec<String> = vec![String::new()];
        for (n, p) in fonts {
            names.push(n.clone());
            paths.push(p.clone());
        }
        let cur = paths.iter().position(|p| *p == st.font).unwrap_or(0);
        let refs: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
        let cr = form.label(ui, y, rh, "Font");
        let sw = form::select_w(ui, refs[cur], cr.w.min(200 * s));
        if let Some(i) = form::select(ui, id("cs-font"), Rect::new(cr.x, cr.y, sw, rh), &refs, cur) {
            st.font = paths[i].clone();
        }
    }
    y += rh + 4 * s;
    // Size.
    {
        let cr = form.label(ui, y, rh, "Size");
        let bw = 24 * s;
        let plus = Rect::new(cr.right() - bw, y, bw, rh);
        let val = Rect::new(plus.x - 64 * s, y, 64 * s, rh);
        let minus = Rect::new(val.x - bw, y, bw, rh);
        ui.text_center(val, &format!("{:.1}%", st.size * 100.0), th.text);
        if ui.button(id("cs-minus"), minus, "-") {
            st.size = (st.size - 0.0025).max(0.015);
        }
        if ui.button(id("cs-plus"), plus, "+") {
            st.size = (st.size + 0.0025).min(0.15);
        }
    }
    y += rh + 4 * s;
    for (k, label) in [(0, "Text"), (1, "Background"), (2, "Outline")] {
        let cr = form.label(ui, y, rh, label);
        let cur = match k {
            0 => st.color,
            1 => st.bg & 0xFF_FFFF | if st.bg == 0 { 0 } else { 0xFF00_0000 },
            _ => st.outline,
        };
        if let Some(c) = swatch_row(ui, cr, &format!("cs-col{k}"), cur, k != 0) {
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
        let cr = form.label(ui, y, rh, "Background opacity");
        let bw = 24 * s;
        let plus = Rect::new(cr.right() - bw, y, bw, rh);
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
    let bw = 24 * s;
    for (k, label) in [(0, "Box padding"), (1, "From the edge"), (2, "Longest line")] {
        let cr = form.label(ui, y, rh, label);
        let plus = Rect::new(cr.right() - bw, y, bw, rh);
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
    {
        let cr = form.label(ui, y, rh, "Karaoke");
        if let Some(c) = swatch_row(ui, cr, "cs-kar", st.karaoke, true) {
            st.karaoke = c;
        }
    }
    y += rh + 6 * s;
    if ui.button(id("cs-reset"), Rect::new(r.x, y, 140 * s, rh), "Default style") {
        st = super::captions::CaptionStyle::default();
    }
    ui.help(id("cs-help"), Rect::new(r.x + 140 * s + 6 * s, y, rh, rh), "Caption style", "The look of captions burned into exports. Per line: top (v) or a speaker's colour (o) in the Transcript.");
    tv.style_h = y + rh + 6 * s - r.y;
    ui.c.pop_clip();
    let _ = panel;
    if st != ed.cap_style {
        ed.cap_style = st;
        out.push(Action::Notify("Caption style changed (saved with the project)".into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flag_is_on_the_line_said_or_between_two() {
        let c = |a: f64, b: f64| Caption { start: a, end: b, text: "x".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() };
        let caps = [c(1.0, 3.0), c(5.0, 7.0)];
        for (now, want) in [(0.0, 0), (1.0, 0), (2.0, 20), (4.0, 40), (6.0, 60), (9.0, 80)] {
            assert_eq!(flag_place(&caps, now, 40), want, "at {now} s");
        }
    }

    #[test]
    fn playing_goes_along_unless_scrolled_away() {
        let mut ed = Editor::default();
        ed.captions = (0..60).map(|i| Caption { start: i as f64, end: i as f64 + 1.0, text: "x".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }).collect();
        let (mut c, inp, mut st) = (crate::gfx::Canvas::new(400, 600), crate::ui::Input::default(), crate::ui::UiState::default());
        let mut at = |ed: &mut Editor, now: f64| {
            ed.program.playing = true;
            ed.program.position = now;
            let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &crate::ui::theme::NEON_DARK, m: crate::ui::Metrics::new(1), blocked: false };
            panel(&mut ui, ed, Rect::new(0, 0, 400, 600), &mut Vec::new());
            ed.transcript.scroll
        };
        at(&mut ed, 20.5);
        let there = at(&mut ed, 20.6);
        assert!(there > 0, "starts at the playhead");
        assert!(at(&mut ed, 21.5) > there, "and goes along");
        // Scrolled away to read the start: it stays there.
        ed.transcript.scroll = 0;
        at(&mut ed, 21.6);
        assert_eq!((at(&mut ed, 22.5), at(&mut ed, 23.5)), (0, 0));
        // Back at the playhead: it goes along again.
        ed.transcript.scroll = there;
        at(&mut ed, 23.6);
        assert!(at(&mut ed, 24.5) > there);
    }

    #[test]
    fn split_and_join_lines() {
        let mut caps = vec![Caption { start: 0.0, end: 4.0, text: "one two three four".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }, Caption { start: 5.0, end: 6.0, text: "five".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        assert!(split_caption(&mut caps, 0, 2.0));
        assert_eq!(caps.len(), 3);
        assert_eq!((caps[0].text.as_str(), caps[0].end), ("one two", 2.0));
        assert_eq!((caps[1].text.as_str(), caps[1].start), ("three four", 2.0));
        assert!(!split_caption(&mut caps, 2, 5.05), "too close to the start");
        assert!(join_caption(&mut caps, 1));
        assert_eq!((caps[1].text.as_str(), caps[1].start, caps[1].end), ("three four five", 2.0, 6.0));
        assert!(!join_caption(&mut caps, 1));
        // The speaker stays with both halves; joining two people's lines leaves it open.
        caps[0].who = "Ann".into();
        assert!(split_caption(&mut caps, 0, 1.0));
        assert_eq!((caps[0].who.as_str(), caps[1].who.as_str()), ("Ann", "Ann"));
        assert!(join_caption(&mut caps, 0));
        assert_eq!(caps[0].who, "Ann");
        assert!(join_caption(&mut caps, 0));
        assert_eq!(caps[0].who, "");
    }
}

/// The speech model list, in front of everything (call after the panels).
pub fn draw_picker(ui: &mut Ui, ed: &mut Editor, out: &mut Vec<Action>) {
    let Some(mut p) = ed.transcript.picker.take() else { return };
    let (cur, stack) = ui.c.take_clips();
    let was = ui.blocked;
    ui.blocked = false;
    let was_cover = ui.st.on_cover;
    ui.st.on_cover = true;
    let keep = picker_inner(ui, ed, &mut p, out);
    ui.st.on_cover = was_cover;
    ui.blocked = was;
    ui.c.restore_clips(cur, stack);
    if keep {
        ed.transcript.picker = Some(p);
    }
}

fn picker_inner(ui: &mut Ui, ed: &mut Editor, p: &mut Picker, out: &mut Vec<Action>) -> bool {
    use super::whisper_models as wm;
    use crate::media::whisper::LANGS;
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let full = ui.c.bounds();
    let w = (560 * s).min(full.w - 8 * s);
    let h = (400 * s).min(full.h - 8 * s);
    let x = p.anchor.x.clamp(full.x + 4 * s, (full.right() - w - 4 * s).max(full.x));
    let below = p.anchor.bottom() + 2 * s;
    let y = if below + h <= full.bottom() - 4 * s { below } else { (p.anchor.y - h - 2 * s).max(full.y + 4 * s) };
    let b = Rect::new(x, y, w, h);
    ui.popup_box_r(b, 4 * s, true);
    let pad = 6 * s;
    let inner = Rect::new(b.x + pad, b.y + pad, b.w - 2 * pad, b.h - 2 * pad);
    let left_w = (170 * s).min(inner.w * 2 / 5);
    // Languages: Tiephoid's own first, then Whisper's (in Whisper's order).
    let left = Rect::new(inner.x, inner.y + rh, left_w, inner.h - rh);
    ui.text_left(Rect::new(inner.x + 4 * s, inner.y, left_w, rh), "Language", th.text_faint);
    let rows = 1 + LANGS.len() as i32;
    let view = ui.vscroll(id("tr-pick-langs"), left, &mut p.scroll, rows * rh, rh * 3);
    ui.c.push_clip(view);
    for i in 0..rows {
        let rr = Rect::new(view.x, view.y - p.scroll + i * rh, view.w, rh);
        if rr.bottom() < view.y || rr.y > view.bottom() {
            continue;
        }
        let lang = if i == 0 { None } else { Some(i as usize - 1) };
        let bh = ui.behave(id_n("tr-pick-lang", i as usize), rr);
        let on = p.lang == lang;
        if on {
            ui.c.fill_rect(rr, with_alpha(th.accent, if th.dark { 40 } else { 28 }));
        } else if bh.hovered {
            ui.c.fill_rect(rr, th.menu_hover);
        }
        let name = match lang {
            None => "Tiephoid's own",
            Some(k) => LANGS[k].1,
        };
        ui.text_left(rr.shrink_xy(6 * s, 0), name, if on { th.accent_hover } else { th.text });
        ui.text_left(Rect::new(rr.right() - 14 * s, rr.y, 12 * s, rh), ">", th.text_faint);
        if bh.clicked || (bh.hovered && ui.inp.down[0]) {
            p.lang = lang;
            p.licences = false;
        }
    }
    ui.c.pop_clip();
    ui.c.vline(left.right() + 4 * s, inner.y, inner.bottom(), 1, th.border);
    // The right side: the sizes for the language, our own models, or the licences.
    let right = Rect::new(left.right() + 10 * s, inner.y, inner.right() - left.right() - 10 * s, inner.h);
    let pick = super::voice_fit::pick();
    let foot_h = 2 * rh + 8 * s;
    let body = Rect::new(right.x, right.y + rh, right.w, right.h - rh - foot_h);
    let mut close = false;
    if p.licences {
        ui.text_left(Rect::new(right.x, right.y, right.w, rh), "Whisper licences", th.text_faint);
        let view = ui.vscroll(id("tr-pick-lic"), body, &mut p.text_scroll, p.text_h.max(body.h), rh * 3);
        ui.c.push_clip(view);
        let used = ui.text_wrap(Rect::new(view.x, view.y - p.text_scroll, view.w - 4 * s, 100_000), &super::install_dialog::paragraphs(&wm::licences()), th.text_dim);
        ui.c.pop_clip();
        p.text_h = used;
    } else if let Some(k) = p.lang {
        let (code, name) = LANGS[k];
        ui.text_left(Rect::new(right.x, right.y, right.w, rh), &format!("Whisper for {name}"), th.text_faint);
        ui.c.push_clip(body);
        let mut yy = body.y;
        for (j, sz) in wm::sizes_for(code).into_iter().enumerate() {
            let rr = Rect::new(body.x, yy, body.w, rh + 4 * s);
            yy += rr.h;
            let ready = wm::ready(sz);
            let in_use = pick == wm::pick_size(sz, code);
            let downloading = ed.whisper_dl.as_ref().filter(|d| d.id == sz.id);
            let bh = ui.behave(id_n("tr-pick-size", j), rr);
            if in_use {
                ui.c.fill_rect(rr, with_alpha(th.accent, if th.dark { 40 } else { 28 }));
            } else if bh.hovered {
                ui.c.fill_rect(rr, th.menu_hover);
            }
            let mb = sz.bytes / 1_000_000;
            let size_txt = if mb >= 1000 { format!("{:.1} GB", mb as f64 / 1000.0) } else { format!("{mb} MB") };
            let title = if sz.english_only { format!("{} (English only)", sz.name) } else { sz.name.to_string() };
            ui.text_left(Rect::new(rr.x + 6 * s, rr.y, rr.w / 2, rr.h), &title, if in_use { th.accent_hover } else { th.text });
            let state = match downloading {
                Some(d) => format!("{}%  (click: stop)", d.percent()),
                None if in_use && ready => "In use".into(),
                None if in_use => format!("Picked: download {size_txt}"),
                None if ready => "Ready".into(),
                None => format!("Download {size_txt}"),
            };
            let sw = ui.measure(&state) + 8 * s;
            ui.text_left(Rect::new(rr.right() - sw, rr.y, sw, rr.h), &state, if ready || in_use { th.text_dim } else { th.accent_hover });
            let about_x = rr.x + 6 * s + ui.measure(&title) + 10 * s;
            if about_x + 40 * s < rr.right() - sw {
                ui.c.push_clip(Rect::new(about_x, rr.y, rr.right() - sw - about_x - 6 * s, rr.h));
                ui.text_left(Rect::new(about_x, rr.y, 400 * s, rr.h), sz.about, th.text_faint);
                ui.c.pop_clip();
            }
            ui.tip(rr, &format!("Whisper {} ({}, {}): {}. {}", sz.name, size_txt, if sz.licence == wm::Licence::Mit { "MIT licence" } else { "Apache License 2.0" }, sz.about, if ready { "On this PC: click to use it" } else { "Click to download it (checked before it is kept)" }));
            if bh.clicked {
                if downloading.is_some() {
                    out.push(Action::WhisperCancel);
                } else if ready {
                    out.push(Action::PickSpeechModel(wm::pick_size(sz, code)));
                    close = true;
                } else {
                    out.push(Action::WhisperDownload(sz.id.to_string(), code.to_string()));
                }
            }
        }
        ui.c.pop_clip();
    } else {
        ui.text_left(Rect::new(right.x, right.y, right.w, rh), "Tiephoid's own models", th.text_faint);
        ui.c.push_clip(body);
        let models = super::voice_fit::models_now();
        let cur = if pick.is_empty() { super::voice_fit::STANDARD.to_string() } else { pick.clone() };
        if models.is_empty() {
            ui.text_wrap(Rect::new(body.x + 6 * s, body.y, body.w - 12 * s, body.h), "None on this PC yet (Preferences > Training makes one from your voice). Whisper: pick a language on the left.", th.text_faint);
        }
        for (j, m) in models.iter().enumerate() {
            let rr = Rect::new(body.x, body.y + j as i32 * (rh + 4 * s), body.w, rh + 4 * s);
            let bh = ui.behave(id_n("tr-pick-own", j), rr);
            let on = m.file.eq_ignore_ascii_case(&cur);
            if on {
                ui.c.fill_rect(rr, with_alpha(th.accent, if th.dark { 40 } else { 28 }));
            } else if bh.hovered {
                ui.c.fill_rect(rr, th.menu_hover);
            }
            ui.text_left(rr.shrink_xy(6 * s, 0), &m.name, if on { th.accent_hover } else { th.text });
            if bh.clicked {
                out.push(Action::PickSpeechModel(m.file.clone()));
                close = true;
            }
        }
        ui.c.pop_clip();
    }
    // Foot: a file of your own, the licences, the notice.
    let fy = right.bottom() - foot_h + 4 * s;
    let bw = (ui.measure("Use a Whisper file I have...") + 20 * s).min(right.w / 2 - 4 * s);
    if let Some(k) = p.lang.filter(|_| !p.licences) {
        if ui.button(id("tr-pick-file"), Rect::new(right.x, fy, bw, rh), "Use a Whisper file I have...") {
            out.push(Action::PickWhisperFile(LANGS[k].0.to_string()));
            close = true;
        }
    }
    let lw = ui.measure("Licences").max(ui.measure("Back")) + 20 * s;
    if ui.button(id("tr-pick-lic-btn"), Rect::new(right.right() - lw, fy, lw, rh), if p.licences { "Back" } else { "Licences" }) {
        p.licences = !p.licences;
        p.text_scroll = 0;
    }
    ui.c.push_clip(Rect::new(right.x, fy + rh + 2 * s, right.w, rh));
    ui.text_left(Rect::new(right.x, fy + rh + 2 * s, right.w * 4, rh), "Whisper by OpenAI, free: MIT / Apache 2.0.", th.text_faint);
    ui.c.pop_clip();
    // Escape or a press outside closes it (the rest is blocked while it is open).
    let (mx, my) = ui.mouse();
    if ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
        close = true;
    }
    if ui.inp.pressed[0] && !b.contains(mx, my) {
        close = true;
    }
    !close
}
