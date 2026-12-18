// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The one window a copy of Tiephoid that isn't installed opens with:
//! Welcome, then Run portable (the licence first, every time) or Install /
//! Update (the licence the first time, or only what changed in it since the
//! version the user accepted), the options, the install itself and how it
//! went, all as pages of this window. Cancel / Decline close Tiephoid.
//! Help > Install Tiephoid... opens it at the options.
//!
//! Where it goes: for everyone `<Program Files>\Exdocious\<their choice>`,
//! just for them `<their user folder>\<their choice>`, or a custom folder; the
//! fixed start can't be changed, only the part after it. An installed copy
//! always opens `.tieproj` projects; a portable one never registers anything.

use crate::gfx::{font, with_alpha, Rect};
use crate::platform::install::{self, Asked, Installed, Place, Plan, LICENCE_VERSION};
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};

/// The same folder (Windows paths ignore case and a trailing slash).
fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    let key = |p: &std::path::Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_lowercase();
    key(a) == key(b)
}

/// Lines of a text file joined into paragraphs (for wrapping to any width): a
/// blank line, a numbered point or a list item starts a new one.
fn paragraphs(t: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut open = false;
    for l in t.lines() {
        let l = l.trim();
        let numbered = l.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()));
        let lettered = l.len() > 3 && l.as_bytes()[1] == b')' && l.as_bytes()[0].is_ascii_lowercase() && l.as_bytes()[2] == b' ';
        let starts = numbered || lettered || l.starts_with("- ") || l.starts_with("* ");
        if l.is_empty() {
            out.push(String::new());
            open = false;
        } else if open && !starts {
            let last = out.last_mut().expect("an open paragraph");
            last.push(' ');
            last.push_str(l);
        } else {
            out.push(l.to_string());
            open = true;
        }
    }
    out.join("\n")
}

/// The licence notice and the licence itself, as shown (Markdown marks and
/// link targets taken out).
fn licence_text() -> String {
    let mut notice = String::new();
    for l in include_str!("../../NOTICE.md").lines() {
        let mut l = l.trim_start_matches('#').trim_start().replace("**", "").replace('`', "");
        // [text](target) -> text
        while let (Some(a), Some(m)) = (l.find('['), l.find("](")) {
            let Some(e) = l[m..].find(')').map(|e| m + e) else { break };
            if a >= m {
                break;
            }
            l = format!("{}{}{}", &l[..a], &l[a + 1..m], &l[e + 1..]);
        }
        notice.push_str(&l);
        notice.push('\n');
    }
    format!("{}\n\n\nThe licence in full:\n\n{}", paragraphs(&notice), paragraphs(include_str!("../../LICENSE")))
}

/// Only what changed in the licence since version `from` (an update).
fn licence_changes_text(from: u32) -> String {
    let mut t = format!("The licence has changed since the version you accepted (licence {from}). What is new:\n\n");
    for (v, what) in install::licence_changes_since(from) {
        t += &format!("Licence {v}: {what}\n\n");
    }
    t += "The whole licence stays in LICENSE and NOTICE.md beside the program and in Help > About.";
    t
}

/// What the app does when the window is done.
pub enum InstallUi {
    None,
    /// Cancel or Decline at the start: Tiephoid closes.
    Quit,
    /// Run as it is (the licence accepted).
    RunPortable,
    /// Installed: start the installed copy (and close this one).
    StartInstalled(std::path::PathBuf),
    /// Opened from Help: closed (installed or not).
    Closed,
    /// The title bar's minimize button (the small first window).
    Minimize,
}

/// Where the licence page leads.
#[derive(Clone, Copy, PartialEq)]
enum After {
    Portable,
    Options,
    /// The installed copy's page (update / repair it, or remove it and install again).
    Existing,
}

enum Page {
    Welcome,
    /// Tiephoid is installed: keep it as it is (update / repair in place) or
    /// remove it and install again.
    Existing { keep: bool },
    /// The licence (in full, or only what changed since `from`).
    Licence { after: After, from: Option<u32> },
    Options,
    /// Choosing the folder: where it is, the new folder being named.
    Browse { cur: std::path::PathBuf, naming: Option<TextField>, scroll: i32 },
    /// An install with administrator rights running: its outcome comes in this file;
    /// `exe` is the program to offer launching when it finishes (the Options page's
    /// path is often wrong after Update / Repair, so it is remembered here).
    Working { result: std::path::PathBuf, exe: std::path::PathBuf },
    /// How it went (and the installed program, to start).
    Done(Result<String, String>, Option<std::path::PathBuf>),
    /// Help > Uninstall: asks first (it can't be undone); `sure` is the tick.
    Uninstall { sure: bool },
    /// How the uninstall went.
    Removed(Result<String, String>),
}

pub struct InstallDialog {
    page: Page,
    accepted: bool,
    place: Place,
    /// The part of the folder after the fixed start (the whole path for Custom).
    rest: TextField,
    start_menu: bool,
    desktop: bool,
    data_beside: bool,
    scroll: i32,
    /// The text shown wrapped for a width: (which text, width, lines).
    wrapped: Option<(String, i32, Vec<String>)>,
    error: Option<String>,
    /// An installed Tiephoid found on the computer.
    installed: Option<Installed>,
    /// The other copies found (left alone unless `remove_others` is ticked).
    others: Vec<install::Found>,
    /// The user ticked "Remove these copies" (off unless they do).
    remove_others: bool,
    /// Opened from Help > Install (else: the window Tiephoid starts with).
    in_app: bool,
    /// Its own title bar (the small first window): (height, where its buttons start).
    pub caption: Option<(i32, i32)>,
    /// A clean reinstall: the installed copy to remove first, and whether its
    /// Data folder moves to the new place.
    replace: Option<Plan>,
    migrate: bool,
    /// The folder picker's listing: (folder, its folders), read when the folder changes.
    listing: Option<(std::path::PathBuf, Vec<(String, std::path::PathBuf)>)>,
}

impl InstallDialog {
    /// The window Tiephoid starts with (a copy that isn't installed).
    pub fn welcome() -> InstallDialog {
        let place = Self::default_place();
        let mut rest = TextField::default();
        rest.set(place.default_rest());
        let installed = install::find_installed();
        let others = install::find_copies().into_iter().filter(|c| installed.as_ref().is_none_or(|i| !same_dir(&i.plan.dir, &c.dir))).collect();
        InstallDialog {
            page: Page::Welcome,
            accepted: false,
            place,
            rest,
            start_menu: true,
            desktop: true,
            data_beside: false,
            scroll: 0,
            wrapped: None,
            error: None,
            installed,
            others,
            remove_others: false,
            in_app: false,
            caption: None,
            replace: None,
            migrate: true,
            listing: None,
        }
    }

    /// Where an install goes unless chosen otherwise: for everyone on Windows
    /// (Program Files\Exdocious\Tiephoid), for the user elsewhere.
    fn default_place() -> Place {
        if cfg!(windows) {
            Place::Everyone
        } else {
            Place::JustMe
        }
    }

    /// The other copies, for the pages: None when there are none.
    fn others_note(&self) -> Option<String> {
        let n = self.others.len();
        (n > 0).then(|| {
            let dirs: Vec<String> = self.others.iter().map(|c| c.dir.display().to_string()).collect();
            format!("{} other {} of Tiephoid found: {}. {} left as {} unless you tick below.", n, if n == 1 { "copy" } else { "copies" }, dirs.join("; "), if n == 1 { "It is" } else { "They are" }, if n == 1 { "it is" } else { "they are" })
        })
    }

    /// The choice to remove the other copies found (off unless ticked).
    fn remove_others_box(&mut self, ui: &mut Ui, r: Rect) {
        ui.tip(r, "Removes the other copies listed (their programs, shortcuts and registration); settings kept beside them come along. Off: they are left exactly as they are");
        ui.checkbox(id("inst-remove-others"), r, "Remove these copies", &mut self.remove_others);
    }

    /// Help > Install Tiephoid... (running portable: the licence was accepted).
    pub fn from_help() -> InstallDialog {
        InstallDialog { page: Page::Options, accepted: true, in_app: true, ..InstallDialog::welcome() }
    }

    /// Help > Uninstall Tiephoid...: a page that asks before anything is removed.
    pub fn uninstall() -> InstallDialog {
        InstallDialog { page: Page::Uninstall { sure: false }, accepted: true, in_app: true, ..InstallDialog::welcome() }
    }

    /// The licence page (the usability audit looks at it).
    #[cfg(test)]
    pub fn on_licence(mut self) -> InstallDialog {
        self.page = Page::Licence { after: After::Options, from: None };
        self
    }

    /// The installed copy's page (the usability audit looks at it).
    #[cfg(test)]
    pub fn on_existing(mut self) -> InstallDialog {
        let mut plan = Plan::new(false);
        plan.data_beside = true;
        self.installed = Some(Installed { plan, version: "0.1.2".into(), licence: LICENCE_VERSION });
        self.page = Page::Existing { keep: true };
        self
    }

    /// Two other copies found (the usability audit looks at their list and its box).
    #[cfg(test)]
    pub fn with_others(mut self) -> InstallDialog {
        let f = |d: &str| install::Found { dir: d.into(), everyone: false, registered: true, has_exe: true, listed_version: None };
        self.others = vec![f("C:/Users/Someone/Tools/Tiephoid"), f("D:/Portable/Tiephoid old copy")];
        self
    }

    /// The folder picker (the usability audit looks at it).
    #[cfg(test)]
    pub fn on_browse(mut self) -> InstallDialog {
        self.page = Page::Browse { cur: std::env::temp_dir(), naming: None, scroll: 0 };
        self.place = Place::Custom;
        self
    }

    /// The first window (nothing else is shown while it is open).
    pub fn first_start(&self) -> bool {
        !self.in_app
    }

    /// The window's size for the page shown (pixels at scale `s`): the first
    /// window is only this dialog (and its title bar).
    pub fn wanted_size(&self, s: i32, bar_h: i32) -> (i32, i32) {
        let (w, h) = match self.page {
            Page::Welcome if !self.others.is_empty() => (560, 400),
            Page::Welcome | Page::Working { .. } | Page::Done(..) | Page::Removed(_) => (560, 300),
            Page::Uninstall { .. } => (640, 400),
            Page::Existing { .. } => (640, if self.others.is_empty() { 400 } else { 490 }),
            _ => (780, 640),
        };
        (w * s, h * s + bar_h)
    }

    /// Still installing with administrator rights (keep drawing frames).
    pub fn busy(&self) -> bool {
        matches!(self.page, Page::Working { .. })
    }

    /// What the right-hand button offers: Update (an older one is installed),
    /// Repair (this version is), else Install.
    fn install_label(&self) -> &'static str {
        match &self.installed {
            Some(i) if install::version_key(&i.version) < install::version_key(env!("CARGO_PKG_VERSION")) => "Update",
            Some(i) if install::version_key(&i.version) == install::version_key(env!("CARGO_PKG_VERSION")) => "Repair",
            _ => "Install",
        }
    }

    /// The plan the options make, or why not yet.
    fn plan(&self) -> Result<Plan, String> {
        let dir = install::place_dir(self.place, &self.rest.text)?;
        Ok(Plan { dir, everyone: self.place == Place::Everyone, data_beside: self.data_beside, start_menu: self.start_menu, desktop: self.desktop, associate: true })
    }

    /// The program file for a plan (or the installed one, or this running copy).
    fn program_exe(plan: &Plan) -> std::path::PathBuf {
        plan.dir.join(if cfg!(windows) { "tiephoid.exe" } else { "tiephoid" })
    }

    /// Where "Launch Tiephoid" should start after a successful install / update / repair.
    fn launch_exe(&self, preferred: Option<&std::path::Path>) -> Option<std::path::PathBuf> {
        preferred
            .filter(|e| e.is_file())
            .map(|p| p.to_path_buf())
            .or_else(|| self.installed.as_ref().map(|i| Self::program_exe(&i.plan)).filter(|e| e.is_file()))
            .or_else(|| self.plan().ok().map(|p| Self::program_exe(&p)).filter(|e| e.is_file()))
            .or_else(|| std::env::current_exe().ok().filter(|e| e.is_file()))
    }

    /// Runs the install (or update) of `plan`: done now, or waiting for the
    /// administrator copy.
    fn start(&mut self, plan: Plan) {
        let exe = Self::program_exe(&plan);
        self.page = match install::request_replace(&plan, self.replace.as_ref(), self.migrate, self.remove_others && !self.others.is_empty()) {
            Asked::Done(r) => {
                let ok = r.is_ok();
                Page::Done(r, ok.then_some(exe))
            }
            Asked::Waiting(f) => Page::Working { result: f, exe },
        };
    }

    /// The update: the installed copy's own choices, the program replaced.
    fn update(&mut self) {
        if let Some(i) = self.installed.clone() {
            let mut p = i.plan;
            p.associate = true;
            self.start(p);
        }
    }

    pub fn draw(&mut self, ui: &mut Ui) -> InstallUi {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let full = ui.c.bounds();
        let mut out = InstallUi::None;
        let b = if self.in_app {
            // Over the editor (Help > Install).
            ui.c.fill_rect(full, with_alpha(0, 140));
            let small = matches!(self.page, Page::Welcome | Page::Working { .. } | Page::Done(..) | Page::Removed(_) | Page::Uninstall { .. });
            let w = (if small { 560 } else { 760 } * s).min(full.w - 30 * s);
            let more = if matches!(self.page, Page::Welcome) && !self.others.is_empty() { 100 } else { 0 };
            let h = ((if small { 300 + more } else { 620 }) * s).min(full.h - 30 * s);
            full.center_sized(w, h)
        } else {
            // The first window: only this dialog, with its own title bar (Windows;
            // on Linux the window manager's frame is there).
            ui.c.fill_rect(full, th.app_bg);
            if crate::platform::custom_title_bar() {
                let bar_h = ui.m.menu_h;
                let bar = Rect::new(full.x, full.y, full.w, bar_h);
                ui.c.fill_rect(bar, th.menu_bar);
                let n = (bar_h - 8 * s).max(8) as usize;
                ui.c.blit_argb(bar.x + 8 * s, bar.y + 4 * s, n, &super::menu::logo(n));
                ui.text_left(Rect::new(bar.x + n as i32 + 16 * s, bar.y, 200 * s, bar_h), "Tiephoid", th.text);
                let bw = 46 * s;
                let close = Rect::new(bar.right() - bw, bar.y, bw, bar_h);
                let min = Rect::new(close.x - bw, bar.y, bw, bar_h);
                // Minimise and close, as on the editor's own title bar.
                for (k, r) in [(0usize, min), (1, close)] {
                    let bt = ui.behave(id_n("inst-winbtn", k), r);
                    ui.tip(r, if k == 0 { "Minimise" } else { "Close (Tiephoid doesn't start)" });
                    if bt.hovered {
                        ui.c.fill_rect(r, if k == 1 { th.danger } else { th.tab_hover });
                    }
                    let col = if bt.hovered && k == 1 { th.clip_ink } else { th.text_dim };
                    let (cx, cy, g) = (r.cx(), r.cy(), 5 * s);
                    if k == 0 {
                        ui.c.hline(cx - g, cx + g, cy, s.max(1), col);
                    } else {
                        ui.c.line(cx - g, cy - g, cx + g, cy + g, s.max(1), col);
                        ui.c.line(cx - g, cy + g, cx + g, cy - g, s.max(1), col);
                    }
                    if bt.clicked {
                        out = if k == 0 { InstallUi::Minimize } else { InstallUi::Quit };
                    }
                }
                self.caption = Some((bar_h, min.x));
                Rect::new(full.x, full.y + bar_h, full.w, full.h - bar_h)
            } else {
                self.caption = None;
                full
            }
        };
        if self.in_app {
            ui.popup_box(b);
        } else {
            // The whole small window, outlined like every field (green to orange).
            ui.c.fill_rect(b, th.panel);
            ui.outline(full, 0, false);
        }
        ui.c.push_clip(b);
        let pad = 18 * s;
        let inner = b.shrink_xy(pad, pad);
        let bw = 120 * s;
        let bh = rh + 6 * s;
        let row_y = inner.bottom() - bh;
        // Buttons along the bottom: right-most first.
        let right = |k: i32| Rect::new(inner.right() - (k + 1) * bw - k * 8 * s, row_y, bw, bh);
        let left = Rect::new(inner.x, row_y, bw, bh);
        let quit = if self.in_app { InstallUi::Closed } else { InstallUi::Quit };
        // The x: the same as Cancel / Close (not while installing).
        let x_closed = !matches!(self.page, Page::Working { .. }) && ui.box_close(id("inst-x"), b);

        match self.page {
            Page::Welcome => {
                let mut y = inner.y + 6 * s;
                let n = font::line_height(3 * s) as usize;
                ui.c.blit_argb(inner.x, y, n, &super::menu::logo(n));
                ui.c.text(inner.x + n as i32 + 14 * s, y, "Welcome to Tiephoid", 3 * s, th.text);
                y += n as i32 + 14 * s;
                ui.text_left(Rect::new(inner.x, y, inner.w, rh), "The video editor made for you: free, open, and yours to shape.", th.text);
                y += rh + 4 * s;
                ui.text_left(Rect::new(inner.x, y, inner.w, rh), &format!("Version {}", env!("CARGO_PKG_VERSION")), th.text_faint);
                y += rh + 10 * s;
                if let Some(i) = &self.installed {
                    let note = match self.install_label() {
                        "Update" => format!("Tiephoid {} is installed on this computer: Update brings it to {}.", i.version, env!("CARGO_PKG_VERSION")),
                        "Repair" => "This version is already installed on this computer.".to_string(),
                        _ => format!("A newer Tiephoid ({}) is installed on this computer.", i.version),
                    };
                    ui.text_wrap(Rect::new(inner.x, y, inner.w, 2 * rh), &note, th.text_dim);
                    y += 2 * rh;
                }
                if let Some(o) = self.others_note() {
                    y += ui.text_wrap(Rect::new(inner.x, y, inner.w, 3 * rh), &o, th.text_faint) + 2 * s;
                    self.remove_others_box(ui, Rect::new(inner.x, y, inner.w, rh));
                }
                ui.tip(left, "Run Tiephoid as it is, from here (e.g. a flash drive): nothing is installed, and its settings stay in a Data folder beside it");
                if ui.button(id("inst-portable"), left, "Run portable") {
                    self.accepted = false;
                    self.page = Page::Licence { after: After::Portable, from: None };
                }
                if ui.button(id("inst-cancel"), right(0), "Cancel") {
                    out = InstallUi::Quit;
                }
                let label = self.install_label();
                ui.tip(right(1), "Install Tiephoid on this computer: menu and desktop shortcuts, and .tieproj projects open with a double-click");
                if ui.accent_button(id("inst-go"), right(1), label) {
                    self.accepted = false;
                    self.page = match (&self.installed, label) {
                        // Installed: its page (the licence's changes first, if any).
                        (Some(i), "Update" | "Repair") if i.licence >= LICENCE_VERSION => {
                            self.accepted = true;
                            Page::Existing { keep: true }
                        }
                        (Some(i), "Update" | "Repair") => Page::Licence { after: After::Existing, from: (i.licence > 0).then_some(i.licence) },
                        _ => Page::Licence { after: After::Options, from: None },
                    };
                }
            }
            Page::Licence { after, from } => {
                let mut y = inner.y;
                let title = if from.is_some() { "What changed in the licence" } else { "Licence" };
                ui.c.text(inner.x, y, title, 2 * s, th.text);
                y += font::line_height(2 * s) + 8 * s;
                let text = match from {
                    Some(f) => licence_changes_text(f),
                    None => licence_text(),
                };
                let boxr = Rect::new(inner.x, y, inner.w, row_y - y - rh - 18 * s);
                self.text_box(ui, boxr, &text);
                let cr = Rect::new(inner.x, boxr.bottom() + 8 * s, inner.w, rh);
                if ui.checkbox(id("inst-accept"), cr, "I have read and accept the licence and the hardware and data notice", &mut self.accepted) {
                    self.error = None;
                }
                ui.tip(left, if self.in_app { "Back without accepting" } else { "Not accepting closes Tiephoid" });
                if ui.button(id("inst-decline"), left, "Decline") {
                    out = if self.in_app { InstallUi::Closed } else { InstallUi::Quit };
                }
                if ui.accent_button(id("inst-continue"), right(0), "Continue") {
                    if !self.accepted {
                        self.error = Some("Tick \"I accept\" to carry on, or Decline".into());
                    } else {
                        match after {
                            After::Portable => out = InstallUi::RunPortable,
                            After::Options => self.page = Page::Options,
                            After::Existing => self.page = Page::Existing { keep: true },
                        }
                    }
                }
                if let Some(e) = &self.error {
                    ui.text_left(Rect::new(left.right() + 10 * s, row_y, right(0).x - left.right() - 20 * s, bh), e, th.warn_text);
                }
            }
            Page::Existing { keep } => {
                let Some(i) = self.installed.clone() else {
                    self.page = Page::Options;
                    ui.c.pop_clip();
                    return InstallUi::None;
                };
                let action = self.install_label();
                let mut y = inner.y;
                ui.c.text(inner.x, y, &format!("Tiephoid {} is installed", i.version), 2 * s, th.text);
                y += font::line_height(2 * s) + 10 * s;
                let p = &i.plan;
                let mut also = Vec::new();
                if p.start_menu {
                    also.push("Start menu");
                }
                if p.desktop {
                    also.push("desktop");
                }
                let facts = [
                    ("Folder", p.dir.display().to_string()),
                    ("For", if p.everyone { "everyone on this PC".to_string() } else { "just you".to_string() }),
                    ("Settings", if p.data_beside { "beside the program (Data folder)".to_string() } else { "in your user folder".to_string() }),
                    ("Shortcuts", if also.is_empty() { "none".to_string() } else { also.join(", ") }),
                ];
                let others = self.others_note();
                for (k, v) in facts {
                    ui.text_left(Rect::new(inner.x, y, 90 * s, rh), k, th.text_dim);
                    ui.text_left(Rect::new(inner.x + 90 * s, y, inner.w - 90 * s, rh), &v, th.text);
                    y += rh + 2 * s;
                }
                if let Some(o) = &others {
                    ui.text_left(Rect::new(inner.x, y, 90 * s, rh), "Also", th.text_dim);
                    y += ui.text_wrap(Rect::new(inner.x + 90 * s, y, inner.w - 90 * s, 3 * rh), o, th.text_faint) + 2 * s;
                    self.remove_others_box(ui, Rect::new(inner.x + 90 * s, y, inner.w - 90 * s, rh));
                    y += rh + 2 * s;
                }
                y += 10 * s;
                let keep_label = format!("Keep it as it is: {} it in place (the same folder and options)", if action == "Update" { "update" } else { "repair" });
                if ui.radio(id_n("inst-keep", 0), Rect::new(inner.x, y, inner.w, rh), &keep_label, keep) {
                    self.page = Page::Existing { keep: true };
                }
                y += rh + 4 * s;
                if ui.radio(id_n("inst-keep", 1), Rect::new(inner.x, y, inner.w, rh), "Remove it and install again (the folder and options chosen afresh)", !keep) {
                    self.page = Page::Existing { keep: false };
                }
                y += rh + 2 * s;
                ui.text_wrap(
                    Rect::new(inner.x + 18 * s, y, inner.w - 18 * s, 3 * rh),
                    if keep { "Your settings and projects are kept either way." } else { "The old program, its shortcuts and registration go first. If it kept its settings beside it, you can bring them along to the new folder." },
                    th.text_faint,
                );
                if ui.button(id("inst-back"), left, "Back") {
                    self.page = Page::Welcome;
                }
                if ui.button(id("inst-cancel"), right(0), "Cancel") {
                    out = quit;
                }
                let go = if keep { action } else { "Continue" };
                if ui.accent_button(id("inst-go"), right(1), go) {
                    if keep {
                        self.replace = None;
                        self.update();
                    } else {
                        // Afresh: the options from their defaults, the old install removed when installing.
                        self.replace = Some(i.plan.clone());
                        self.migrate = i.plan.data_beside;
                        self.place = Self::default_place();
                        self.rest.set(self.place.default_rest());
                        self.start_menu = true;
                        self.desktop = true;
                        self.data_beside = false;
                        self.page = Page::Options;
                    }
                }
            }
            Page::Options => {
                let mut y = inner.y;
                ui.c.text(inner.x, y, if self.replace.is_some() { "Install again" } else { "Install Tiephoid" }, 2 * s, th.text);
                y += font::line_height(2 * s) + 10 * s;
                let lw = 130 * s;
                let label = |ui: &mut Ui, y: i32, t: &str| ui.text_left(Rect::new(inner.x, y, lw, rh), t, th.text_dim);
                // Who for (Windows offers everyone; Linux installs for the user).
                label(ui, y, "Install for");
                let mut places = vec![(Place::JustMe, "Just me (no administrator rights needed)")];
                if cfg!(windows) {
                    places.push((Place::Everyone, "Everyone on this PC (asks for administrator rights)"));
                }
                places.push((Place::Custom, "A folder of my choice"));
                for (k, (p, t)) in places.into_iter().enumerate() {
                    let r = Rect::new(inner.x + lw, y, inner.w - lw, rh);
                    if ui.radio(id_n("inst-place", k), r, t, self.place == p) && self.place != p {
                        // A new choice starts from its own default (nothing carried over).
                        self.place = p;
                        self.rest.set(&Self::default_text(p));
                        self.error = None;
                    }
                    y += rh + 2 * s;
                }
                y += 8 * s;
                // The folder: its fixed start, then the part they choose.
                label(ui, y, "Folder");
                let base = self.place.base().map(|b| {
                    let mut t = b.display().to_string();
                    if !t.ends_with(std::path::MAIN_SEPARATOR) {
                        t.push(std::path::MAIN_SEPARATOR);
                    }
                    t
                });
                let mut fx = inner.x + lw;
                if let Some(bt) = &base {
                    let bw2 = ui.measure(bt) + 6 * s;
                    ui.text_left(Rect::new(fx, y, bw2, rh), bt, th.text);
                    fx += bw2;
                }
                let brw = 90 * s;
                let fr = Rect::new(fx, y, (inner.right() - fx - brw - 6 * s).max(80 * s), rh);
                let _ = self.rest.ui(ui, fr, if base.is_some() { "folder" } else { "the whole folder" });
                let br = Rect::new(fr.right() + 6 * s, y, brw, rh);
                ui.tip(br, "Pick the folder (and make new ones) like in the file manager");
                if ui.button(id("inst-browse"), br, "Browse...") {
                    self.page = Page::Browse { cur: self.browse_start(), naming: None, scroll: 0 };
                }
                y += rh + 4 * s;
                ui.text_left(
                    Rect::new(inner.x + lw, y, inner.w - lw, rh),
                    if base.is_some() { "Only the part after the fixed start can change." } else { "Any folder you can write to." },
                    th.text_faint,
                );
                y += rh + 10 * s;
                // Options: standard check boxes.
                label(ui, y, "Also");
                let opts: [(&str, &str); 3] = [
                    ("Start menu entry", "Tiephoid in the Start menu / applications menu"),
                    ("Desktop shortcut", "A shortcut on the desktop"),
                    ("Keep settings and data beside the program", "A Data folder next to the program instead of your user settings folder"),
                ];
                for (k, (t, tip)) in opts.iter().enumerate() {
                    let r = Rect::new(inner.x + lw, y, inner.w - lw, rh);
                    ui.tip(r, tip);
                    let v = match k {
                        0 => &mut self.start_menu,
                        1 => &mut self.desktop,
                        _ => &mut self.data_beside,
                    };
                    ui.checkbox(id_n("inst-opt", k), r, t, v);
                    y += rh + 2 * s;
                }
                if let Some(old) = self.replace.clone() {
                    let new_dir = self.plan().map(|p| p.dir).ok();
                    if old.data_beside && new_dir.as_ref() != Some(&old.dir) {
                        let r = Rect::new(inner.x + lw, y, inner.w - lw, rh);
                        ui.tip(r, &format!("The settings and data kept beside the old install ({}) move to the new one", old.dir.join("Data").display()));
                        ui.checkbox(id("inst-migrate"), r, "Bring my settings and data from the old install", &mut self.migrate);
                        y += rh + 2 * s;
                    }
                    ui.text_left(Rect::new(inner.x + lw, y, inner.w - lw, rh), &format!("The install in {} is removed first.", old.dir.display()), th.text_faint);
                    y += rh + 2 * s;
                }
                y += 8 * s;
                ui.text_wrap(Rect::new(inner.x, y, inner.w, 2 * rh), "Projects (.tieproj) will open with Tiephoid. Your shared offices folder and your name stay in your settings (Preferences > General).", th.text_faint);
                if ui.button(id("inst-back"), left, if self.in_app { "Close" } else { "Back" }) {
                    if self.in_app {
                        out = InstallUi::Closed;
                    } else if self.replace.is_some() {
                        self.replace = None;
                        self.page = Page::Existing { keep: false };
                    } else {
                        self.page = Page::Welcome;
                    }
                }
                if ui.button(id("inst-cancel"), right(0), "Cancel") {
                    out = quit;
                }
                let plan = self.plan();
                if ui.accent_button(id("inst-go"), right(1), "Install") {
                    match plan.clone() {
                        Ok(p) => self.start(p),
                        Err(e) => self.error = Some(e),
                    }
                }
                let hint = match (&self.error, &plan) {
                    (Some(e), _) => (e.clone(), th.warn_text),
                    (None, Err(e)) => (e.clone(), th.caution_text),
                    (None, Ok(p)) => (format!("Installs in {}", p.dir.display()), th.text_faint),
                };
                ui.text_left(Rect::new(inner.x, row_y - rh - 6 * s, inner.w, rh), &hint.0, hint.1);
            }
            Page::Browse { .. } => {
                if let Some(o) = self.draw_browse(ui, inner, left, right(0), right(1), row_y, bh) {
                    out = o;
                }
            }
            Page::Working { ref result, ref exe } => {
                ui.c.text(inner.x, inner.y, "Installing...", 2 * s, th.text);
                ui.text_wrap(Rect::new(inner.x, inner.y + 50 * s, inner.w, 3 * rh), "Windows asks for administrator rights to install for everyone: answer its prompt to carry on.", th.text_dim);
                if let Some(r) = install::read_result(result) {
                    let ok = r.is_ok();
                    let launch = ok.then(|| exe.clone());
                    self.page = Page::Done(r, launch);
                }
            }
            Page::Uninstall { sure } => {
                let mut y = inner.y;
                ui.c.text(inner.x, y, "Uninstall Tiephoid?", 2 * s, th.text);
                y += font::line_height(2 * s) + 10 * s;
                let what = match &self.installed {
                    Some(i) => format!("Tiephoid {} in {} is removed from this computer, with its shortcuts and its file registration. This can't be undone (you would have to install it again). Your settings and projects are kept.", i.version, i.plan.dir.display()),
                    None => "No installed Tiephoid was found on this computer: there may be nothing to remove. This can't be undone. Your settings and projects are kept.".to_string(),
                };
                ui.text_wrap(Rect::new(inner.x, y, inner.w, 4 * rh), &what, th.text_dim);
                y += 4 * rh + 8 * s;
                let mut tick = sure;
                ui.checkbox(id("unin-sure"), Rect::new(inner.x, y, inner.w, rh), "Yes, I want to uninstall Tiephoid", &mut tick);
                if tick != sure {
                    self.page = Page::Uninstall { sure: tick };
                }
                // Cancel is the main (safe) button; Uninstall only works once ticked.
                if ui.accent_button(id("unin-cancel"), right(0), "Cancel") {
                    out = quit;
                }
                ui.tip(right(1), if sure { "Remove Tiephoid from this computer now" } else { "Tick \"Yes, I want to uninstall\" first" });
                if ui.button(id("unin-go"), right(1), "Uninstall") {
                    if sure {
                        self.page = Page::Removed(install::request_uninstall());
                    } else {
                        self.error = Some("Tick the box first to confirm".into());
                    }
                }
                if let Some(e) = &self.error {
                    ui.text_left(Rect::new(inner.x, row_y, right(1).x - inner.x - 10 * s, bh), e, th.warn_text);
                }
            }
            Page::Removed(ref r) => {
                let (title, msg, ok) = match r {
                    Ok(m) => ("Uninstalled", m.clone(), true),
                    Err(e) => ("Tiephoid wasn't uninstalled", e.clone(), false),
                };
                ui.c.text(inner.x, inner.y, title, 2 * s, th.text);
                ui.text_wrap(Rect::new(inner.x, inner.y + 50 * s, inner.w, 5 * rh), &msg, if ok { th.text_dim } else { th.warn_text });
                if ui.accent_button(id("unin-close"), right(0), "Close") {
                    out = quit;
                }
            }
            Page::Done(ref r, ref exe) => {
                let title = match (r.is_ok(), self.install_label()) {
                    (true, "Update") => "Tiephoid is updated",
                    (true, "Repair") => "Tiephoid is repaired",
                    (true, _) => "Tiephoid is installed",
                    (false, _) => "Tiephoid wasn't installed",
                };
                let msg = match r {
                    Ok(m) => m.clone(),
                    Err(e) => e.clone(),
                };
                let ok = r.is_ok();
                ui.c.text(inner.x, inner.y, title, 2 * s, th.text);
                ui.text_wrap(Rect::new(inner.x, inner.y + 50 * s, inner.w, 5 * rh), &msg, if ok { th.text_dim } else { th.warn_text });
                if ok {
                    // Prefer the path remembered from the install / update; fall back so
                    // Update / Repair (especially after the administrator step) still offers Launch.
                    if let Some(e) = self.launch_exe(exe.as_deref()) {
                        ui.tip(right(0), "Starts Tiephoid and closes this window");
                        if ui.accent_button(id("inst-start"), right(0), "Launch Tiephoid") {
                            out = InstallUi::StartInstalled(e);
                        }
                        if ui.button(id("inst-close"), right(1), "Close") {
                            out = quit;
                        }
                    } else if ui.accent_button(id("inst-close"), right(0), "Close") {
                        out = quit;
                    }
                } else {
                    if ui.button(id("inst-back"), left, "Back") {
                        self.page = Page::Options;
                    }
                    if ui.button(id("inst-cancel"), right(0), "Cancel") {
                        out = quit;
                    }
                }
            }
        }
        ui.c.pop_clip();
        if x_closed {
            out = if self.in_app { InstallUi::Closed } else { InstallUi::Quit };
        }
        out
    }

    /// The folder text a choice starts with (Custom: the whole usual folder).
    fn default_text(p: Place) -> String {
        if p == Place::Custom {
            install::place_dir(Place::JustMe, Place::JustMe.default_rest()).map(|d| d.display().to_string()).unwrap_or_default()
        } else {
            p.default_rest().to_string()
        }
    }

    /// Where the folder picker opens: the folder typed, or the nearest one of it that exists.
    fn browse_start(&self) -> std::path::PathBuf {
        let mut p = install::place_dir(self.place, &self.rest.text).ok().or_else(|| self.place.base()).unwrap_or_default();
        while !p.is_dir() {
            match p.parent() {
                Some(q) => p = q.to_path_buf(),
                None => break,
            }
        }
        if let Some(b) = self.place.base() {
            if !p.starts_with(&b) {
                p = b;
            }
        }
        p
    }

    /// The folder picker: the current folder, its folders (open one with a
    /// click), Up (never above the fixed start), New folder (named, made and
    /// opened: folders inside folders as deep as wanted), and Choose.
    #[allow(clippy::too_many_arguments)]
    fn draw_browse(&mut self, ui: &mut Ui, inner: Rect, left: Rect, r0: Rect, r1: Rect, row_y: i32, bh: i32) -> Option<InstallUi> {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let base = self.place.base();
        let listing = &mut self.listing;
        let Page::Browse { cur, naming, scroll } = &mut self.page else { return None };
        let mut y = inner.y;
        ui.c.text(inner.x, y, "Choose the folder", 2 * s, th.text);
        y += font::line_height(2 * s) + 8 * s;
        // Where it is (the fixed start can't be left).
        let at_top = match &base {
            Some(b) => cur == b,
            None => cur.parent().is_none(),
        };
        let up = Rect::new(inner.x, y, 70 * s, rh + 2 * s);
        let mut go: Option<std::path::PathBuf> = None;
        if !at_top && ui.button(id("inst-up"), up, "Up") {
            go = cur.parent().map(|p| p.to_path_buf());
        }
        let nf = Rect::new(inner.right() - 130 * s, y, 130 * s, rh + 2 * s);
        if naming.is_none() && ui.button(id("inst-newdir"), nf, "New folder...") {
            let mut f = TextField { focused: true, ..Default::default() };
            f.set("New folder");
            f.select_all();
            *naming = Some(f);
        }
        let pr = Rect::new(up.right() + 8 * s, y, nf.x - up.right() - 16 * s, rh + 2 * s);
        ui.c.fill_round_rect(pr, 3 * s, th.panel_alt);
        ui.text_left(pr.shrink_xy(8 * s, 0), &cur.display().to_string(), th.text);
        y += rh + 10 * s;
        // Naming a new folder: made inside this one and opened.
        let mut err = None;
        if let Some(f) = naming.as_mut() {
            let lr = Rect::new(inner.x, y, 90 * s, rh);
            ui.text_left(lr, "New folder", th.text_dim);
            let fr = Rect::new(lr.right(), y, inner.w - 90 * s - 200 * s, rh);
            let ev = f.ui(ui, fr, "its name");
            let make = Rect::new(fr.right() + 6 * s, y, 94 * s, rh);
            let cancel = Rect::new(make.right() + 6 * s, y, 94 * s, rh);
            let create = ui.accent_button(id("inst-mk"), make, "Create") || ev.enter;
            let drop = ui.button(id("inst-mk-x"), cancel, "Cancel");
            if create {
                let name = f.text.trim().to_string();
                if name.is_empty() || name == "." || name == ".." || name.chars().any(|c| "<>:\"/\\|?*".contains(c) || c.is_control()) {
                    err = Some("A folder name can't be empty or contain < > : \" / \\ | ? *".to_string());
                } else {
                    let p = cur.join(&name);
                    match std::fs::create_dir(&p) {
                        // Made (or already there): opened. Where only an administrator may
                        // write (Program Files), it is made when installing.
                        Ok(()) => go = Some(p),
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists || e.kind() == std::io::ErrorKind::PermissionDenied => go = Some(p),
                        Err(e) => err = Some(format!("Couldn't make it: {e}")),
                    }
                }
            }
            if create && err.is_none() || drop {
                *naming = None;
            }
            y += rh + 8 * s;
        }
        // Its folders.
        let list = Rect::new(inner.x, y, inner.w, row_y - y - rh - 14 * s);
        ui.c.fill_round_rect(list, 4 * s, th.panel_alt);
        // (Read once per folder, not every frame.)
        let fresh = listing.as_ref().is_none_or(|(p, _)| p != cur);
        let mut dirs: Vec<(String, std::path::PathBuf)> = if fresh { Vec::new() } else { listing.as_ref().map(|(_, d)| d.clone()).unwrap_or_default() };
        if !fresh {
        } else if cfg!(windows) && base.is_none() && cur.as_os_str().is_empty() {
            for c in b'A'..=b'Z' {
                let d = std::path::PathBuf::from(format!("{}:\\", c as char));
                if d.exists() {
                    dirs.push((d.display().to_string(), d));
                }
            }
        } else if let Ok(rd) = std::fs::read_dir(&*cur) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with('.') || n.starts_with('$') || !e.path().is_dir() {
                    continue;
                }
                dirs.push((n, e.path()));
            }
            dirs.sort_by_key(|d| d.0.to_lowercase());
        }
        if fresh {
            *listing = Some((cur.clone(), dirs.clone()));
        }
        let lh = rh + 2 * s;
        let view = ui.vscroll(id("inst-dirs"), list.shrink(4 * s), scroll, dirs.len() as i32 * lh + 4 * s, lh * 3);
        ui.c.push_clip(view);
        if dirs.is_empty() {
            let note = if cur.is_dir() { "No folders in here: Choose this folder, or make a New folder" } else { "A new folder (made when installing)" };
            ui.text_center(view, note, th.text_faint);
        }
        for (i, (n, p)) in dirs.iter().enumerate() {
            let r = Rect::new(view.x, view.y + i as i32 * lh - *scroll, view.w, lh);
            if r.bottom() < view.y || r.y > view.bottom() {
                continue;
            }
            let bt = ui.behave(id_n("inst-dir", i), r);
            if bt.hovered {
                ui.c.fill_rect(r, th.tab_hover);
            }
            ui.icon(Rect::new(r.x + 6 * s, r.y, lh, lh).shrink(4 * s), crate::ui::Icon::Folder, th.text_dim);
            ui.text_left(Rect::new(r.x + lh + 10 * s, r.y, r.w - lh - 14 * s, r.h), n, th.text);
            if bt.clicked {
                go = Some(p.clone());
            }
        }
        ui.c.pop_clip();
        if let Some(e) = err {
            ui.text_left(Rect::new(inner.x, row_y - rh - 6 * s, inner.w, rh), &e, th.warn_text);
        } else {
            ui.text_left(Rect::new(inner.x, row_y - rh - 6 * s, inner.w, rh), "Click a folder to open it; New folder makes one inside the folder shown.", th.text_faint);
        }
        if let Some(g) = go {
            // (Never above the fixed start.)
            if base.as_ref().is_none_or(|b| g.starts_with(b)) {
                *cur = g;
                *scroll = 0;
            }
            *listing = None;
        }
        let chosen = cur.clone();
        if ui.button(id("inst-browse-back"), left, "Back") {
            self.page = Page::Options;
            return None;
        }
        let _ = r1;
        if ui.accent_button(id("inst-choose"), r0, "Choose this folder") {
            let text = match &base {
                Some(b) => chosen.strip_prefix(b).map(|r| r.display().to_string()).unwrap_or_default(),
                None => chosen.display().to_string(),
            };
            if text.is_empty() {
                // The fixed start itself: Tiephoid gets a folder of its own inside it.
                self.rest.set("Tiephoid");
            } else {
                self.rest.set(&text);
            }
            self.page = Page::Options;
        }
        let _ = bh;
        None
    }

    /// A scrolling box of wrapped text (wrapped once per text and width).
    fn text_box(&mut self, ui: &mut Ui, r: Rect, text: &str) {
        let th = ui.th;
        let s = ui.s();
        ui.c.fill_round_rect(r, 4 * s, th.panel_alt);
        let lh = ui.m.text_h() + 3 * s;
        let tw = r.w - 8 * s - ui.bar_w() - 16 * s;
        let key = format!("{}:{}", text.len(), &text[..text.len().min(40)]);
        if self.wrapped.as_ref().is_none_or(|(k, ww, _)| *k != key || *ww != tw) {
            let lines: Vec<String> = text.lines().flat_map(|l| if l.trim().is_empty() { vec![String::new()] } else { font::wrap(l, tw, s) }).collect();
            self.wrapped = Some((key, tw, lines));
            self.scroll = 0;
        }
        let n = self.wrapped.as_ref().map_or(0, |(_, _, l)| l.len()) as i32;
        let view = ui.vscroll(id("inst-text"), r.shrink(4 * s), &mut self.scroll, n * lh + 8 * s, lh * 3);
        ui.c.push_clip(view);
        if let Some((_, _, lines)) = &self.wrapped {
            let first = (self.scroll / lh).max(0) as usize;
            let last = ((self.scroll + view.h) / lh + 1) as usize;
            for (i, l) in lines.iter().enumerate().take(last.min(lines.len())).skip(first) {
                ui.text(view.x + 6 * s, view.y + 4 * s + i as i32 * lh - self.scroll, l, th.text_dim);
            }
        }
        ui.c.pop_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The licence text as shown, and only the changes on an update.
    #[test]
    fn licence_texts() {
        let t = licence_text();
        assert!(t.contains("GNU GENERAL PUBLIC LICENSE") && t.contains("Hardware and data"));
        assert!(!t.contains("](") && !t.contains("**"), "Markdown marks taken out");
        assert!(t.lines().any(|l| l.starts_with("1. Author attribution") && l.contains("closable for the session")));
        assert!(t.lines().any(|l| l.starts_with("2. Origin")));
        let c = licence_changes_text(0);
        assert!(c.contains("Licence 1:") && !c.contains("GNU GENERAL PUBLIC LICENSE"));
    }

    /// Each choice starts from its own default; the desktop shortcut is on.
    #[test]
    fn choices_start_from_their_defaults() {
        let d = InstallDialog::welcome();
        assert!(d.desktop && d.start_menu);
        // Other copies are never removed unless the user ticks it.
        assert!(!d.remove_others);
        // For everyone by default on Windows (Program Files\Exdocious\Tiephoid).
        assert_eq!(d.place, if cfg!(windows) { Place::Everyone } else { Place::JustMe });
        assert_eq!(d.rest.text, d.place.default_rest());
        assert_eq!(InstallDialog::default_text(Place::JustMe), Place::JustMe.default_rest());
        assert_eq!(InstallDialog::default_text(Place::Everyone), "Tiephoid");
        assert!(std::path::Path::new(&InstallDialog::default_text(Place::Custom)).is_absolute());
    }

    /// The button names the situation: Update (older installed), Repair (this
    /// version), Install (none, or a newer one).
    #[test]
    fn install_button_names_the_situation() {
        let mut d = InstallDialog::welcome();
        let mk = |v: &str| Some(Installed { plan: Plan::new(false), version: v.into(), licence: LICENCE_VERSION });
        d.installed = mk("0.0.1");
        assert_eq!(d.install_label(), "Update");
        d.installed = mk(env!("CARGO_PKG_VERSION"));
        assert_eq!(d.install_label(), "Repair");
        d.installed = mk("99.0.0");
        assert_eq!(d.install_label(), "Install");
        d.installed = None;
        assert_eq!(d.install_label(), "Install");
    }

    /// The options make a plan only for a folder inside its fixed start.
    #[test]
    fn options_make_a_plan_inside_the_fixed_start() {
        let mut d = InstallDialog::welcome();
        d.place = Place::JustMe;
        d.rest.set("Tools/Tiephoid");
        let p = d.plan().unwrap();
        assert!(p.dir.starts_with(Place::JustMe.base().unwrap()) && p.associate && !p.everyone);
        d.rest.set("../../Windows");
        assert!(d.plan().is_err());
        d.place = Place::Custom;
        d.rest.set(&std::env::temp_dir().join("T").display().to_string());
        assert!(d.plan().is_ok());
    }
}
