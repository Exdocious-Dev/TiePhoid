// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Team dialog (status bar > Team, on an office episode): who is working
//! on the episode now, the work orders (who has taken it or a part of it),
//! and everyone's notes on it.

use std::path::Path;
use std::time::Instant;

use super::project_ops::ago;
use super::team::{self, Note, Take, Worker};
use crate::gfx::{with_alpha, Rect};
use crate::platform::Key;
use crate::ui::textfield::TextField;
use crate::ui::{id, Ui};

/// "1:10" / "1:02:03" for a moment on the timeline.
pub fn tc(t: f64) -> String {
    let t = t.max(0.0) as u64;
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

#[derive(Default)]
pub struct TeamDialog {
    part: TextField,
    note: TextField,
    /// The next note is about the playhead's moment.
    at_playhead: bool,
    scroll: i32,
    /// The note being answered (id, who wrote it).
    reply_to: Option<(String, String)>,
    /// Done notes hidden.
    hide_done: bool,
    /// Read every few seconds (others write to the Team folder too).
    cache: Option<(Instant, Vec<Worker>, Vec<Take>, Vec<Note>)>,
}

/// What the dialog asks for.
#[derive(Debug, PartialEq)]
pub enum TeamOut {
    None,
    Close,
    /// Take the episode (empty) or a part of it.
    Take(String),
    LetGo,
    /// A note, about a moment on the timeline or not.
    Note(String, Option<f64>),
    /// Go to a note's moment.
    Seek(f64),
    /// A reply (text, the note's id).
    Reply(String, String),
    /// A note marked done (true) or open again.
    Done(String, bool),
}

impl TeamDialog {
    #[cfg(test)]
    pub fn focus_part(&mut self) {
        self.part.focused = true;
    }
    #[cfg(test)]
    pub fn focus_note(&mut self) {
        self.part.focused = false;
        self.note.focused = true;
    }

    /// Read the Team folder again at the next frame.
    pub fn refresh(&mut self) {
        self.cache = None;
    }

    pub fn draw(&mut self, ui: &mut Ui, project: &Path, user: &str, playhead: f64) -> TeamOut {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let full = ui.c.bounds();
        if self.cache.as_ref().is_none_or(|c| c.0.elapsed().as_secs() >= 3) {
            self.cache = Some((Instant::now(), team::workers(project), team::takes(project), team::notes(project)));
        }
        let (_, workers, takes, notes) = self.cache.clone().unwrap_or((Instant::now(), Vec::new(), Vec::new(), Vec::new()));
        let me = crate::app::office::safe_name(user.trim());
        let is_me = |n: &str| crate::app::office::safe_name(n) == me;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let here: Vec<&Worker> = workers.iter().filter(|w| now.saturating_sub(w.seen) <= team::AWAY_AFTER).collect();

        ui.c.fill_rect(full, with_alpha(0, 120));
        let w = (640 * s).min(full.w - 30 * s);
        let h = (22 * rh).min(full.h - 30 * s);
        let b = full.center_sized(w, h);
        ui.popup_box(b);
        let inner = b.shrink_xy(16 * s, 12 * s);
        ui.c.push_clip(b);
        let mut out = TeamOut::None;
        let x_closed = ui.box_close(id("team-x"), b);
        let mut y = inner.y;
        let name = project.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.text_left_x10(Rect::new(inner.x, y, inner.w, rh + 4 * s), &format!("Working together - {name}"), th.text, 13);
        y += rh + 10 * s;

        // Who is on it now.
        ui.text_left(Rect::new(inner.x, y, inner.w, rh), "Working on it now", th.text_dim);
        y += rh;
        for wk in here.iter().take(4) {
            let who = if is_me(&wk.name) { format!("{} (you)", wk.name) } else { wk.name.clone() };
            ui.text_left(Rect::new(inner.x + 12 * s, y, inner.w - 12 * s, rh), &format!("{who} - opened it {}", ago(wk.since)), th.text_faint);
            y += rh;
        }
        if here.len() > 4 {
            ui.text_left(Rect::new(inner.x + 12 * s, y, inner.w - 12 * s, rh), &format!("and {} more", here.len() - 4), th.text_faint);
            y += rh;
        }
        y += 6 * s;

        // Work orders.
        ui.text_left(Rect::new(inner.x, y, inner.w, rh), "Taken (who does what)", th.text_dim);
        y += rh;
        if takes.is_empty() {
            ui.text_left(Rect::new(inner.x + 12 * s, y, inner.w - 12 * s, rh), "Nobody has taken this episode or a part of it yet", th.text_faint);
            y += rh;
        }
        for t in takes.iter().take(4) {
            let who = if is_me(&t.name) { "You".to_string() } else { t.name.clone() };
            let what = if t.part.is_empty() { format!("{who}: the whole episode") } else { format!("{who}: {}", t.part) };
            ui.text_left(Rect::new(inner.x + 12 * s, y, inner.w - 12 * s, rh), &format!("{what} - {}", ago(t.at)), th.text_faint);
            y += rh;
        }
        y += 4 * s;
        let mine = takes.iter().find(|t| is_me(&t.name));
        let bw = ui.measure("Let go").max(ui.measure("Take it")) + 28 * s;
        let fr = Rect::new(inner.x, y, inner.w - bw - 8 * s, rh);
        let br = Rect::new(fr.right() + 8 * s, y, bw, rh);
        let ev = self.part.ui(ui, fr, "The part you take, e.g. Intro to 2:30 (empty: the whole episode)");
        ui.tip(br, "Take this episode (or the part typed) so others know it's yours; the office's episode list shows it");
        if ui.button(id("team-take"), br, "Take it") || (ev.enter && self.part.focused) {
            out = TeamOut::Take(self.part.text.trim().to_string());
            self.part.set("");
        }
        y += rh + 4 * s;
        if let Some(m) = mine {
            let what = if m.part.is_empty() { "You have the whole episode".to_string() } else { format!("You have: {}", m.part) };
            let lr = Rect::new(inner.right() - bw, y, bw, rh);
            ui.text_left(Rect::new(inner.x, y, lr.x - inner.x - 8 * s, rh), &what, th.text);
            ui.tip(lr, "Let go of what you took (others can take it)");
            if ui.button(id("team-letgo"), lr, "Let go") {
                out = TeamOut::LetGo;
            }
            y += rh + 4 * s;
        }
        y += 6 * s;

        // Notes.
        ui.text_left(Rect::new(inner.x, y, inner.w, rh), "Notes", th.text_dim);
        let ndone = notes.iter().filter(|n| n.done.is_some()).count();
        if ndone > 0 {
            let label = format!("Hide done ({ndone})");
            let hw = super::timeline_popups::chip_w(ui, &label);
            let hr = Rect::new(inner.right() - hw, y, hw, rh);
            ui.tip(hr, "Hide the notes someone has marked done (they stay in the Team folder)");
            if super::timeline_popups::chip(ui, id("team-hide-done"), hr, &label, self.hide_done) {
                self.hide_done = !self.hide_done;
            }
        }
        y += rh;
        if let Some((_, who)) = self.reply_to.clone() {
            let lr = Rect::new(inner.x, y, inner.w, rh);
            ui.text_left(lr, &format!("Replying to {who} (Esc: a new note instead)"), th.accent);
            y += rh;
        }
        let aw = ui.measure("Add") + 28 * s;
        let tick = format!("At {}", tc(playhead));
        let kw = ui.measure(&tick) + 36 * s;
        let nr = Rect::new(inner.x, y, inner.w - aw - kw - 16 * s, rh);
        let kr = Rect::new(nr.right() + 8 * s, y, kw, rh);
        let ar = Rect::new(kr.right() + 8 * s, y, aw, rh);
        let ev = self.note.ui(ui, nr, if self.reply_to.is_some() { "Your reply..." } else { "A note for everyone on this episode..." });
        if self.reply_to.is_none() {
            ui.tip(kr, "The note is about this moment (the playhead): it shows on the timeline's ruler for everyone");
            ui.checkbox(id("team-note-at"), kr, &tick, &mut self.at_playhead);
        }
        if (ui.button(id("team-note"), ar, if self.reply_to.is_some() { "Reply" } else { "Add" }) || (ev.enter && self.note.focused)) && !self.note.text.trim().is_empty() {
            out = match self.reply_to.take() {
                Some((re, _)) => TeamOut::Reply(self.note.text.trim().to_string(), re),
                None => TeamOut::Note(self.note.text.trim().to_string(), self.at_playhead.then_some(playhead)),
            };
            self.note.set("");
        }
        y += rh + 6 * s;
        let close_h = rh + 4 * s;
        let list = Rect::new(inner.x, y, inner.w, (inner.bottom() - close_h - 8 * s - y).max(0));
        ui.c.fill_round_rect(list, 4 * s, th.panel_alt);
        // Notes newest first, each with its replies under it (oldest first).
        let ids: Vec<String> = notes.iter().map(|n| n.id()).collect();
        let mut rows: Vec<(&Note, bool)> = Vec::new();
        for n in notes.iter().filter(|n| n.re.as_ref().is_none_or(|r| !ids.contains(r))) {
            if self.hide_done && n.done.is_some() {
                continue;
            }
            rows.push((n, false));
            let id = n.id();
            let mut replies: Vec<&Note> = notes.iter().filter(|r| r.re.as_deref() == Some(id.as_str())).collect();
            replies.sort_by_key(|r| r.at);
            rows.extend(replies.into_iter().map(|r| (r, true)));
        }
        let view = ui.vscroll(id("team-notes-bar"), list.shrink(3 * s), &mut self.scroll, rows.len() as i32 * rh + 4 * s, rh);
        ui.c.push_clip(view);
        if rows.is_empty() {
            ui.text_left(Rect::new(view.x + 6 * s, view.y, view.w, rh), if notes.is_empty() { "No notes yet" } else { "Every note is done" }, th.text_faint);
        }
        for (i, (n, reply)) in rows.iter().enumerate() {
            let full = Rect::new(view.x + 6 * s, view.y + i as i32 * rh - self.scroll, view.w - 12 * s, rh);
            if full.bottom() < view.y || full.y > view.bottom() {
                continue;
            }
            // Reply and Done on the notes themselves (not on replies).
            let (rw, dw) = (ui.measure("Reply") + 14 * s, ui.measure("Reopen") + 14 * s);
            let tools = !reply;
            let r = if *reply { Rect::new(full.x + 22 * s, full.y, full.w - 22 * s, rh) } else if tools { Rect::new(full.x, full.y, full.w - rw - dw - 10 * s, rh) } else { full };
            if tools {
                let rr = Rect::new(full.right() - rw - dw - 4 * s, full.y + 2 * s, rw, rh - 4 * s);
                let dr = Rect::new(full.right() - dw, full.y + 2 * s, dw, rh - 4 * s);
                ui.tip(rr, "Answer this note (the reply shows under it for everyone)");
                if ui.button(crate::ui::id_n("team-reply", i), rr, "Reply") {
                    self.reply_to = Some((n.id(), n.name.clone()));
                    self.note.focused = true;
                    self.part.focused = false;
                }
                let done = n.done.is_some();
                ui.tip(dr, if done { "Open it again (it shows on the ruler again)" } else { "Mark it done for everyone: it leaves the timeline's ruler" });
                if ui.button(crate::ui::id_n("team-done", i), dr, if done { "Reopen" } else { "Done" }) {
                    out = TeamOut::Done(n.id(), !done);
                }
            }
            let at = n.t.map(|t| format!(" at {}", tc(t))).unwrap_or_default();
            let done_txt = n.done.as_ref().map(|(by, _)| format!(" (done - {by})")).unwrap_or_default();
            let line = format!("{}{}, {}{at}{done_txt}: {}", if *reply { "Reply - " } else { "" }, n.name, ago(n.at), n.text.replace('\n', " "));
            if let Some(t) = n.t {
                // A note about a moment: click to go there.
                let b = ui.behave(crate::ui::id_n("team-note-go", i), r);
                if b.hovered {
                    ui.c.fill_round_rect(r, 3 * s, th.button_hover);
                }
                if b.clicked {
                    out = TeamOut::Seek(t);
                }
            }
            let col = if n.done.is_some() { th.text_faint } else if is_me(&n.name) { th.text_dim } else { th.text };
            ui.c.push_clip(r);
            ui.text_left(r, &line, col);
            ui.c.pop_clip();
            ui.tip(r, &if n.t.is_some() { format!("{}\n(click: go there)", n.text) } else { n.text.clone() });
        }
        ui.c.pop_clip();

        let cw = ui.measure("Close") + 32 * s;
        let cr = Rect::new(inner.right() - cw, inner.bottom() - close_h, cw, close_h);
        let typing = self.part.focused || self.note.focused;
        if ui.accent_button(id("team-close"), cr, "Close") || x_closed || (!typing && ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape)) {
            out = TeamOut::Close;
        } else if typing && ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) {
            self.part.focused = false;
            self.note.focused = false;
            self.reply_to = None;
        }
        ui.c.pop_clip();
        out
    }
}
