// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Is there a newer Tiephoid? Asks GitHub for the latest release, once each time
//! Tiephoid starts (Preferences > General turns that off) or when asked for
//! (About > Check for Updates). It only tells: a newer version is a small label in
//! the status strip and a window with what's new and a link to the download page.
//! Nothing is ever downloaded or installed by itself, and the request holds nothing
//! about the user, their computer or the version they have.

use super::social::json::Json;
use super::VERSION;
use crate::gfx::{with_alpha, Rect};
use crate::platform::https;
use crate::ui::{id, Ui};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// Where a newer version is downloaded (by the user, in their browser).
pub const DOWNLOADS: &str = "https://tiephoid.com/downloads/";
const RELEASES: &str = "https://github.com/Exdocious-Dev/TiePhoid/releases/latest";
const HOST: &str = "api.github.com";
const PATH: &str = "/repos/Exdocious-Dev/TiePhoid/releases/latest";
/// The heading in the release notes (`changelogs/`) over the lines shown here.
const SHORT: &str = "in short";
const MAX_LINES: usize = 8;
const MAX_CHARS: usize = 200;

type Version = (u32, u32, u32);

#[derive(Clone, Debug, PartialEq)]
pub struct Latest {
    pub version: Version,
    /// "26 December 2026", or empty.
    pub date: String,
    /// What's new, a line each (none: the notes have no short list).
    pub news: Vec<String>,
}

#[derive(Default)]
pub struct Updates {
    waiting: Option<Receiver<Result<Latest, String>>>,
    answer: Option<Result<Latest, String>>,
    /// The window was opened: the label in the status strip has done its job.
    seen: bool,
}

/// What the window was clicked for.
pub enum UpdatesUi {
    None,
    Close,
    Open(&'static str),
    /// Look for a new version at each start, or not.
    AtStart(bool),
}

/// "v1.2.3" or "1.2.3"; anything else (a test version) is none.
fn version(s: &str) -> Option<Version> {
    let s = s.trim();
    let mut p = s.strip_prefix('v').unwrap_or(s).split('.').map(|n| if n.bytes().all(|b| b.is_ascii_digit()) { n.parse().ok() } else { None });
    let v = (p.next()??, p.next()??, p.next()??);
    p.next().is_none().then_some(v)
}

fn text(v: Version) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

/// "2026-12-26T20:01:02Z" as "26 December 2026".
fn date(s: &str) -> Option<String> {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut p = s.split('T').next()?.split('-').map(|n| n.parse::<usize>().ok());
    let (y, m, d) = (p.next()??, p.next()??, p.next()??);
    (1..=31).contains(&d).then_some(())?;
    Some(format!("{d} {} {y}", MONTHS.get(m.checked_sub(1)?)?))
}

/// The list under "In short" in release notes (Markdown), as plain lines.
fn short_list(notes: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut lines = notes.lines().skip_while(|l| !l.strip_prefix('#').is_some_and(|h| h.trim_start_matches('#').trim().eq_ignore_ascii_case(SHORT)));
    lines.next();
    for l in lines.take_while(|l| !l.starts_with('#')) {
        if let Some(item) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
            out.push(item.trim().to_string());
        } else if let (Some(last), true) = (out.last_mut(), l.starts_with(' ')) {
            last.push(' ');
            last.push_str(l.trim());
        }
    }
    out.truncate(MAX_LINES);
    for l in &mut out {
        *l = l.replace("**", "").replace('`', "").chars().filter(|c| !c.is_control()).take(MAX_CHARS).collect();
    }
    out.retain(|l| !l.is_empty());
    out
}

fn read(status: u16, body: &[u8]) -> Result<Latest, String> {
    if status != 200 {
        // (403 and 429: too many requests from one address in an hour.)
        return Err(if matches!(status, 403 | 429) { "GitHub is busy: try again later".into() } else { format!("GitHub answered {status}") });
    }
    let bad = "GitHub's answer couldn't be read";
    let j = Json::parse(body).ok_or(bad)?;
    Ok(Latest {
        version: j.text("tag_name").and_then(version).ok_or(bad)?,
        date: j.text("published_at").and_then(date).unwrap_or_default(),
        news: short_list(j.text("body").unwrap_or_default()),
    })
}

/// Asks GitHub for the latest release (waits for the answer).
pub fn ask() -> Result<Latest, String> {
    let headers = vec![("Accept", "application/vnd.github+json".to_string())];
    let r = https::send(&https::Request { method: "GET", host: HOST, path: PATH, headers, body: &[] }, &mut |_| true)?;
    read(r.status, &r.body)
}

impl Updates {
    /// Asks in the background; the answer comes with `poll`.
    pub fn start(&mut self) {
        if self.waiting.is_some() {
            return;
        }
        let (tx, rx) = channel();
        self.waiting = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(ask()); // (nobody waiting any more: Tiephoid is closing)
        });
    }

    /// Waiting for the answer (look again soon).
    pub fn waiting(&self) -> bool {
        self.waiting.is_some()
    }

    pub fn poll(&mut self) {
        match self.waiting.as_ref().map(|w| w.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(r) => {
                self.answer = Some(r.unwrap_or_else(|_| Err("the check stopped".into())));
                self.waiting = None;
            }
        }
    }

    #[cfg(test)]
    pub fn answered(a: Result<Latest, String>) -> Updates {
        Updates { answer: Some(a), ..Default::default() }
    }

    /// The latest release, when it is newer than this one.
    pub fn newer(&self) -> Option<&Latest> {
        self.answer.as_ref()?.as_ref().ok().filter(|l| version(VERSION).is_some_and(|v| l.version > v))
    }

    /// The label for the status strip, until the window has been opened.
    pub fn label(&self) -> Option<String> {
        self.newer().filter(|_| !self.seen).map(|l| format!("Version {} is out", text(l.version)))
    }

    /// The row in the About menu: what is known, or the way to find out (the check at
    /// start is off, still under way, or got no answer). A click always works.
    pub fn menu_label(&self) -> String {
        match (&self.answer, self.newer()) {
            (_, Some(l)) => format!("v{} is available...", text(l.version)),
            (Some(Ok(_)), None) => format!("v{VERSION} is up to date"),
            _ => "Check for Updates...".into(),
        }
    }

    /// Opened from the menu or the label: asks now unless a newer one is known.
    pub fn opened(&mut self) {
        self.seen = true;
        if self.newer().is_none() {
            self.answer = None;
            self.start();
        }
    }

    pub fn draw(&self, ui: &mut Ui, mut at_start: bool) -> UpdatesUi {
        let th = ui.th;
        let s = ui.s();
        let full = ui.c.bounds();
        ui.c.fill_rect(full, with_alpha(0, 140));
        let rh = ui.m.row_h;
        let newer = self.newer();
        let (head, sub) = match (&self.answer, newer) {
            (_, Some(l)) => {
                let on = if l.date.is_empty() { String::new() } else { format!(", {}", l.date) };
                (format!("Version {} is out", text(l.version)), format!("You have version {VERSION}. The newest is {}{on}.", text(l.version)))
            }
            (None, _) => ("Looking for a new version...".into(), format!("You have version {VERSION}.")),
            (Some(Ok(_)), _) => ("You have the newest version".into(), format!("Version {VERSION}.")),
            (Some(Err(e)), _) => ("Couldn't check for a new version".into(), format!("You have version {VERSION}. Reason: {e}.")),
        };
        let news: Vec<&str> = newer.map(|l| if l.news.is_empty() { vec!["The release notes on GitHub say what's new."] } else { l.news.iter().map(|n| n.as_str()).collect() }).unwrap_or_default();
        let w = (520 * s).min(full.w - 20 * s);
        let iw = w - 40 * s;
        let news_h: i32 = news.iter().map(|n| ui.wrap_h(iw - 14 * s, n) + 3 * s).sum();
        let news_h = if news.is_empty() { 0 } else { news_h + rh + 10 * s };
        let sub_h = ui.wrap_h(iw, &sub);
        let note = "Tiephoid never updates by itself: you download a new version when you want it.";
        let note_h = ui.wrap_h(iw, note);
        let h = 20 * s + 2 * rh + sub_h + news_h + 10 * s + note_h + 8 * s + rh + 52 * s;
        let b = full.center_sized(w, h.min(full.h - 20 * s));
        ui.popup_box(b);
        ui.c.push_clip(b);
        let x = b.x + 20 * s;
        let mut y = b.y + 18 * s;
        ui.c.text(x, y, &head, 2 * s, th.text);
        y += 2 * rh;
        y += ui.text_wrap(Rect::new(x, y, iw, sub_h), &sub, th.text_dim);
        if !news.is_empty() {
            y += 10 * s;
            ui.text_left(Rect::new(x, y, iw, rh), "What's new", th.accent_hover);
            y += rh;
            for n in &news {
                ui.c.circle((x + 4 * s) as f32, (y + 2 * s + ui.m.text_h() / 2) as f32, 2.0 * s as f32, 0.0, th.orange);
                y += ui.text_wrap(Rect::new(x + 14 * s, y, iw - 14 * s, rh), n, th.text) + 3 * s;
            }
        }
        y += 10 * s;
        y += ui.text_wrap(Rect::new(x, y, iw, note_h), note, th.text_faint) + 8 * s;
        let mut out = UpdatesUi::None;
        let cr = Rect::new(x, y, iw, rh);
        if ui.checkbox(id("upd-start"), cr, "Look for a new version when Tiephoid starts", &mut at_start) {
            out = UpdatesUi::AtStart(at_start);
        }
        ui.tip(cr, "Asks GitHub once at each start, in the background. GitHub sees your internet address, as any website does; nothing about you or your projects is sent.");
        // The buttons, from the right.
        let by = b.bottom() - 36 * s;
        let mut right = b.right() - 16 * s;
        let mut place = |ui: &Ui, label: &str| {
            let bw = ui.measure(label) + 28 * s;
            right -= bw + 10 * s;
            Rect::new(right + 10 * s, by, bw, 24 * s)
        };
        let mut close = ui.box_close(id("upd-x"), b);
        if newer.is_some() {
            let r = place(ui, "Get it at tiephoid.com");
            if ui.accent_button(id("upd-get"), r, "Get it at tiephoid.com") {
                out = UpdatesUi::Open(DOWNLOADS);
            }
            ui.tip(r, "Opens tiephoid.com/downloads in your browser");
            let r = place(ui, "All notes on GitHub");
            if ui.button(id("upd-notes"), r, "All notes on GitHub") {
                out = UpdatesUi::Open(RELEASES);
            }
            ui.tip(r, "Opens the release on GitHub in your browser");
            let r = place(ui, "Close");
            close |= ui.button(id("upd-close"), r, "Close");
        } else {
            let r = place(ui, "Close");
            close |= ui.accent_button(id("upd-close"), r, "Close");
        }
        ui.c.pop_clip();
        if close || (ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)) {
            return UpdatesUi::Close;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number_and_odd_ones_are_left_out() {
        assert_eq!(version("v1.0.10"), Some((1, 0, 10)));
        assert!(version("1.0.10") > version("1.0.9") && version("1.1.0") > version("1.0.99") && version("2.0.0") > version("1.9.9"));
        for odd in ["", "v1.0", "1.0.0.1", "v1.1.0-rc1", "1.+1.0", "latest", "1.0.99999999999"] {
            assert_eq!(version(odd), None, "{odd}");
        }
        assert!(version(VERSION).is_some());
    }

    #[test]
    fn an_answer_is_read_and_only_a_newer_version_is_told() {
        let body = |tag: &str| format!(r###"{{"tag_name":"{tag}","published_at":"2027-01-05T10:00:00Z","body":"# T\r\n\r\n## In short\r\n\r\n- **Fast:** one\r\n  more `x`\r\n- Two\r\n\r\n## Download\r\n- no\r\n"}}"###);
        let l = read(200, body("v99.0.0").as_bytes()).unwrap();
        assert_eq!((l.date.as_str(), l.news.clone()), ("5 January 2027", vec!["Fast: one more x".to_string(), "Two".into()]));
        let u = Updates::answered(Ok(l));
        assert_eq!(u.label().as_deref(), Some("Version 99.0.0 is out"));
        assert_eq!(u.menu_label(), "v99.0.0 is available...");
        // Not checked (turned off), or no answer: the way to check by hand.
        assert_eq!(Updates::default().menu_label(), "Check for Updates...");
        assert_eq!(Updates::answered(Err("offline".into())).menu_label(), "Check for Updates...");
        for tag in [format!("v{VERSION}"), "v0.4.1".into()] {
            let u = Updates::answered(read(200, body(&tag).as_bytes()));
            assert!(u.newer().is_none() && u.label().is_none(), "{tag}");
            assert_eq!(u.menu_label(), format!("v{VERSION} is up to date"));
        }
        assert!(read(403, b"").is_err() && read(200, b"{}").is_err() && read(200, b"<html>").is_err());
        assert!(Updates::answered(Err("offline".into())).label().is_none(), "no internet is not worth a word");
    }

    #[test]
    fn long_notes_are_cut_and_notes_without_a_short_list_give_none() {
        let many = format!("## In short\n{}", format!("- {}\n", "y".repeat(500)).repeat(30));
        let l = short_list(&many);
        assert!(l.len() == MAX_LINES && l.iter().all(|l| l.chars().count() == MAX_CHARS));
        assert!(short_list("# Title\n- a\n").is_empty());
    }

    /// What people with an older version will see: every release's notes need it.
    #[test]
    fn this_versions_notes_have_a_short_list() {
        let l = short_list(include_str!(concat!("../../changelogs/v", env!("CARGO_PKG_VERSION"), ".md")));
        assert!((1..=MAX_LINES).contains(&l.len()) && l.iter().all(|l| l.chars().count() <= 120), "{l:?}");
    }
}
