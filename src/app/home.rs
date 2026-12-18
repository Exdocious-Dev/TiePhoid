// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The home screen: recent projects, New project / Open, and offices (one per
//! series; see office.rs) with their episodes, "New episode" and settings.
//! Shown at start-up and from File > Home; it covers the panels until a
//! project is opened or made.

use super::office::{self, EpisodeInfo, Office};
use crate::gfx::{with_alpha, Rect};
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// What the home screen asks the app to do.
#[derive(Clone, Debug, PartialEq)]
pub enum HomeOut {
    NewProject,
    OpenPath(PathBuf),
    RemoveRecent(PathBuf),
    /// Make this episode in this office and open it.
    NewEpisode(Box<(Office, EpisodeInfo)>),
    Status(String),
    /// Back to the project that's open (only when there is one).
    Close,
    /// Close/release the open project and stay on the home screen.
    CloseProject,
    /// A project file was deleted (take it off the recent list).
    Deleted(PathBuf),
    /// A project file was renamed (old, new: the recent list follows).
    Renamed(PathBuf, PathBuf),
}

pub struct OfficeForm {
    /// The office's saved name (None = a new office).
    original: Option<String>,
    name: TextField,
    project_name: TextField,
    export_name: TextField,
    seasons: bool,
    season: u32,
    next_episode: u32,
    restart: bool,
    base: Office,
    error: String,
    /// New office: the supervisor's pass phrase, typed twice (hidden).
    phrase: TextField,
    phrase2: TextField,
}

/// A hidden text box (pass phrases).
fn masked() -> TextField {
    TextField { masked: true, ..Default::default() }
}

impl OfficeForm {
    fn new(o: Option<&Office>) -> OfficeForm {
        let base = o.cloned().unwrap_or_default();
        let field = |s: &str| {
            let mut f = TextField::default();
            f.set(s);
            f
        };
        let mut name = field(&base.name);
        name.focused = o.is_none();
        OfficeForm {
            original: o.map(|o| o.name.clone()),
            name,
            project_name: field(&base.project_name),
            export_name: field(&base.export_name),
            seasons: base.seasons,
            season: base.season,
            next_episode: base.next_episode,
            restart: base.restart_each_season,
            base,
            error: String::new(),
            phrase: masked(),
            phrase2: masked(),
        }
    }

    fn office(&self) -> Office {
        Office {
            name: self.name.text.trim().to_string(),
            seasons: self.seasons,
            season: self.season.max(1),
            next_episode: self.next_episode.max(1),
            restart_each_season: self.restart,
            project_name: if self.project_name.text.trim().is_empty() { office::DEFAULT_PROJECT.into() } else { self.project_name.text.trim().into() },
            export_name: if self.export_name.text.trim().is_empty() { office::DEFAULT_EXPORT.into() } else { self.export_name.text.trim().into() },
            ..self.base.clone()
        }
    }
}

pub struct EpisodeForm {
    office: Office,
    title: TextField,
    season: u32,
    episode: u32,
    error: String,
}

/// What a confirmation is for.
#[derive(Clone, Debug)]
pub enum Confirm {
    /// A project outside the offices: type "delete".
    DeleteProject(PathBuf),
    /// An office episode: the supervisor's pass phrase (or "delete" when the
    /// office has none).
    DeleteEpisode(String, office::Entry),
    RenameEpisode(String, office::Entry),
    /// The whole office: the pass phrase and "delete".
    DeleteOffice(String),
    /// Set or change the supervisor's pass phrase (the current one first, if set).
    SetPhrase(String),
}

pub struct ConfirmForm {
    what: Confirm,
    /// The supervisor's pass phrase (hidden).
    phrase: TextField,
    /// A new pass phrase, twice (SetPhrase).
    new1: TextField,
    new2: TextField,
    /// The new title (RenameEpisode).
    title: TextField,
    /// "delete" typed to confirm.
    typed: TextField,
    error: String,
    /// After a wrong pass phrase, the next try waits a moment.
    wait_until: Option<Instant>,
}

impl ConfirmForm {
    fn new(what: Confirm) -> ConfirmForm {
        let mut f = ConfirmForm { what, phrase: masked(), new1: masked(), new2: masked(), title: TextField::default(), typed: TextField::default(), error: String::new(), wait_until: None };
        if let Confirm::RenameEpisode(_, e) = &f.what {
            let old = office::episode_title(&e.path).unwrap_or_else(|| stem(&e.path));
            f.title.set(&old);
            f.title.focused = true;
        } else if f.needs_phrase() {
            f.phrase.focused = true;
        } else if matches!(f.what, Confirm::SetPhrase(_)) {
            f.new1.focused = true;
        } else {
            f.typed.focused = true;
        }
        f
    }

    /// The office this is about (None: a project outside the offices).
    fn office_name(&self) -> Option<&str> {
        match &self.what {
            Confirm::DeleteProject(_) => None,
            Confirm::DeleteEpisode(o, _) | Confirm::RenameEpisode(o, _) | Confirm::DeleteOffice(o) | Confirm::SetPhrase(o) => Some(o),
        }
    }

    /// Whether the office has a supervisor pass phrase to ask for.
    fn needs_phrase(&self) -> bool {
        self.office_name().and_then(office::load).is_some_and(|o| !o.guard.is_empty())
    }

    /// Whether "delete" must be typed.
    fn needs_typed(&self) -> bool {
        match &self.what {
            Confirm::DeleteProject(_) | Confirm::DeleteOffice(_) => true,
            Confirm::DeleteEpisode(..) => !self.needs_phrase(),
            _ => false,
        }
    }
}

/// (At most one open at a time: its size doesn't matter.)
#[allow(clippy::large_enum_variant)]
pub enum Form {
    Office(OfficeForm),
    Episode(EpisodeForm),
    Confirm(ConfirmForm),
}

#[derive(Default)]
pub struct Home {
    scroll: [i32; 2],
    /// The office whose episodes are listed.
    open: Option<String>,
    pub form: Option<Form>,
    /// Offices with their episodes, read every few seconds (not every frame).
    cache: Option<(Instant, Vec<(Office, Vec<(office::Entry, String)>, (usize, usize))>)>,
    /// Offices oldest first (else newest first); None until read from the settings folder.
    oldest_first: Option<bool>,
    /// The project open behind the home screen (it can't be renamed or deleted).
    open_path: Option<PathBuf>,
    /// Recent project details: (path, exists, "modified" text, office).
    recent_cache: Option<(Instant, Vec<(PathBuf, bool, String, Option<String>)>)>,
}

/// "16 Nov 2026" from a file time, in local time.
fn date_text(t: SystemTime) -> String {
    let secs = t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64 + office::local_offset_secs();
    let mut days = secs / 86400;
    let leap = |y: i64| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let mut y = 1970;
    while days >= if leap(y) { 366 } else { 365 } {
        days -= if leap(y) { 366 } else { 365 };
        y += 1;
    }
    let lens = [31, if leap(y) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut m = 0;
    while days >= lens[m] {
        days -= lens[m];
        m += 1;
    }
    let names = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {y}", days + 1, names[m])
}

fn stem(p: &Path) -> String {
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Where the Offices order is kept (one word: "oldest" or "newest").
fn order_file() -> Option<PathBuf> {
    Some(super::prefs::config_dir()?.join("offices_order.txt"))
}

impl Home {
    /// Whether offices are listed oldest first (newest first unless chosen).
    fn oldest_first(&mut self) -> bool {
        *self.oldest_first.get_or_insert_with(|| order_file().and_then(|p| std::fs::read_to_string(p).ok()).is_some_and(|t| t.trim() == "oldest"))
    }

    fn set_oldest_first(&mut self, v: bool) {
        self.oldest_first = Some(v);
        self.cache = None;
        if let Some(p) = order_file() {
            let _ = std::fs::write(p, if v { "oldest" } else { "newest" });
        }
    }

    /// Opens the New office form.
    pub fn new_office(&mut self) {
        self.form = Some(Form::Office(OfficeForm::new(None)));
    }

    /// Opens the New episode form for `o`, numbered by the office.
    pub fn new_episode(&mut self, o: &Office) {
        let title = TextField { focused: true, ..Default::default() };
        self.form = Some(Form::Episode(EpisodeForm { office: o.clone(), title, season: o.season, episode: office::next_free(o), error: String::new() }));
    }

    /// Lists this office's episodes (opened in the Offices column).
    #[cfg(test)]
    pub fn show_office(&mut self, name: &str) {
        self.open = Some(name.to_string());
    }

    /// Asks for a confirmation (screenshots and tests).
    #[cfg(test)]
    pub fn confirm(&mut self, what: Confirm) {
        self.form = Some(Form::Confirm(ConfirmForm::new(what)));
    }

    /// Opens an office's settings.
    #[cfg(test)]
    pub fn office_settings(&mut self, o: &Office) {
        self.form = Some(Form::Office(OfficeForm::new(Some(o))));
    }

    /// Forget cached folder listings (after making or changing an office).
    pub fn refresh(&mut self) {
        self.cache = None;
        self.recent_cache = None;
    }

    fn offices(&mut self) -> Vec<(Office, Vec<(office::Entry, String)>, (usize, usize))> {
        if let Some((t, v)) = &self.cache {
            if t.elapsed() < Duration::from_secs(3) {
                return v.clone();
            }
        }
        // Episodes with their dates, read here (every few seconds), not each frame.
        let mut offices = office::list();
        if !self.oldest_first() {
            offices.reverse();
        }
        let v: Vec<(Office, Vec<(office::Entry, String)>, (usize, usize))> = offices
            .into_iter()
            .map(|o| {
                let eps: Vec<(office::Entry, String)> = office::entries(&o)
                    .into_iter()
                    .map(|e| {
                        let mut when = std::fs::metadata(&e.path).ok().and_then(|m| m.modified().ok()).map(date_text).unwrap_or_default();
                        // Who is working on it now (a shared office).
                        let team = super::team::summary(&e.path);
                        if !team.is_empty() {
                            when = format!("{team} - {when}");
                        }
                        (e, when)
                    })
                    .collect();
                // Working together: episodes someone has taken, and being worked on now.
                let taken = eps.iter().filter(|(e, _)| !super::team::takes(&e.path).is_empty()).count();
                let busy = eps.iter().filter(|(e, _)| !super::team::others(&e.path, "").is_empty()).count();
                (o, eps, (taken, busy))
            })
            .collect();
        self.cache = Some((Instant::now(), v.clone()));
        v
    }

    fn recent(&mut self, recent: &[PathBuf]) -> Vec<(PathBuf, bool, String, Option<String>)> {
        if let Some((t, v)) = &self.recent_cache {
            if t.elapsed() < Duration::from_secs(3) && v.len() == recent.len() && v.iter().zip(recent).all(|(a, b)| a.0 == *b) {
                return v.clone();
            }
        }
        let v: Vec<_> = recent
            .iter()
            .map(|p| {
                let m = std::fs::metadata(p).ok();
                let when = m.as_ref().and_then(|m| m.modified().ok()).map(date_text).unwrap_or_default();
                (p.clone(), m.is_some(), when, office::office_of(p))
            })
            .collect();
        self.recent_cache = Some((Instant::now(), v.clone()));
        v
    }

    /// Draws the home screen into `r`. `has_project` = a project is open behind it.
    pub fn draw(&mut self, ui: &mut Ui, r: Rect, recent: &[PathBuf], has_project: bool, open_path: Option<&Path>) -> Vec<HomeOut> {
        let mut out = Vec::new();
        self.open_path = open_path.map(Path::to_path_buf);
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let pad = 12 * s;
        ui.c.fill_rect(r, th.app_bg);
        let blocked = ui.blocked;
        if self.form.is_some() {
            ui.blocked = true;
        }
        // Header: the logo and TIEPHOID wordmark, and a way back when a project is open.
        let head = Rect::new(r.x + pad, r.y + pad, r.w - 2 * pad, rh * 2);
        let n = (rh * 2) as usize;
        let logo = super::menu::logo(n);
        ui.c.blit_argb(head.x, head.y, n, &logo);
        let tx = head.x + n as i32 + 12 * s;
        ui.text_left_x10(Rect::new(tx, head.y, 400 * s, rh + 4 * s), "TIEPHOID", th.text, 18);
        ui.text_left(Rect::new(tx, head.y + rh + 6 * s, 500 * s, rh), "Start something new, or carry on where you left off", th.text_faint);
        if has_project {
            // Right side: Close project, then Back to the project (same row as the logo).
            let back = "Back to the project";
            let close = "Close project";
            let bw = ui.measure(back) + 24 * s;
            let cw = ui.measure(close) + 24 * s;
            let gap = 8 * s;
            let by = head.y + rh / 2;
            let bh = rh + 6 * s;
            let br = Rect::new(head.right() - bw, by, bw, bh);
            let cr = Rect::new(br.x - gap - cw, by, cw, bh);
            if ui.button(id("home-close-project"), cr, close) {
                out.push(HomeOut::CloseProject);
            }
            ui.tip(cr, "Leave this project and stay on Home (asks to save if needed)");
            if ui.button(id("home-back"), br, back) {
                out.push(HomeOut::Close);
            }
            ui.tip(br, "Close the home screen; the open project is as you left it");
        }
        // Two columns: recent projects, offices.
        let body = Rect::new(r.x + pad, head.bottom() + pad, r.w - 2 * pad, (r.bottom() - head.bottom() - 2 * pad).max(0));
        let narrow = body.w < 720 * s;
        let (left, right) = if narrow {
            let h = body.h / 2 - pad / 2;
            (Rect::new(body.x, body.y, body.w, h), Rect::new(body.x, body.y + h + pad, body.w, body.h - h - pad))
        } else {
            let w = body.w * 9 / 20;
            (Rect::new(body.x, body.y, w, body.h), Rect::new(body.x + w + pad, body.y, body.w - w - pad, body.h))
        };
        self.recent_column(ui, left, recent, &mut out);
        self.offices_column(ui, right, &mut out);
        ui.blocked = blocked;
        if self.form.is_some() {
            self.draw_form(ui, r, &mut out);
        }
        out
    }

    /// A column's panel and title; returns the area below the title (and the
    /// title row, for buttons on its right).
    fn column(ui: &mut Ui, r: Rect, title: &str, hint: &str) -> (Rect, Rect) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        ui.c.fill_round_rect(r, 8 * s, th.panel);
        ui.outline(r, 8 * s, false);
        let title_r = Rect::new(r.x + 10 * s, r.y + 8 * s, r.w - 20 * s, rh + 4 * s);
        ui.text_left_x10(title_r, title, th.text, 13);
        // The hint behind a "?" beside the title.
        let tw = crate::gfx::font::measure_x10(title, s * 13);
        let q = ui.help_size();
        ui.help(crate::ui::id(title) ^ 0x4E1F, Rect::new(title_r.x + tw + 8 * s, title_r.cy() - q / 2, q, q), title, hint);
        let top = title_r.bottom() + 8 * s;
        (Rect::new(r.x + 6 * s, top, r.w - 12 * s, (r.bottom() - top - 6 * s).max(0)), title_r)
    }

    /// One card row: a name (larger, left) and details (right-aligned), with
    /// the details shortened first when space runs out.
    fn card_text(ui: &mut Ui, r: Rect, name: &str, detail: &str, name_col: u32) {
        let th = ui.th;
        let s = ui.s();
        let gap = 24 * s;
        let dw_full = ui.measure(detail);
        let name_w = crate::gfx::font::measure_x10(name, s * 13);
        // The name gets what it needs up to 60% of the row; the details the rest.
        let name_room = name_w.min(r.w * 6 / 10).max(r.w - dw_full - gap);
        let detail_room = (r.w - name_room - gap).max(0);
        ui.text_left_x10(Rect::new(r.x, r.y, name_room, r.h), name, name_col, 13);
        if detail_room > 20 * s && !detail.is_empty() {
            let dr = Rect::new(r.right() - detail_room, r.y, detail_room, r.h);
            let shown = crate::gfx::font::ellipsize(detail, detail_room, s);
            ui.text_right(dr, &shown, th.text_faint);
            if shown != detail {
                ui.tip(dr, detail);
            }
        }
    }

    fn recent_column(&mut self, ui: &mut Ui, r: Rect, recent: &[PathBuf], out: &mut Vec<HomeOut>) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let (list, title_r) = Self::column(ui, r, "Recent projects", "Click one to open it");
        // New project, on the Recent projects title row.
        let label = "New project";
        let w = ui.measure(label) + 20 * s;
        let br = Rect::new(title_r.right() - w, title_r.y, w, rh + 4 * s);
        if ui.accent_button(id("home-new-project"), br, label) {
            out.push(HomeOut::NewProject);
        }
        ui.tip(br, "An empty project (not in an office)");
        // Projects in an office are listed under their office, not here.
        let items: Vec<_> = self.recent(recent).into_iter().filter(|x| x.3.is_none()).collect();
        let card_h = rh + 16 * s;
        let content = items.len() as i32 * (card_h + 4 * s);
        let list = ui.vscroll(id_n("home-bar", 0), list, &mut self.scroll[0], content, 40 * s);
        if items.is_empty() {
            ui.text_left(Rect::new(list.x + 6 * s, list.y, list.w, rh), "No projects outside the offices yet: start with New project (office episodes are under their office).", th.text_faint);
        }
        ui.c.push_clip(list);
        for (i, (p, exists, when, off)) in items.iter().enumerate() {
            let cr = Rect::new(list.x, list.y + i as i32 * (card_h + 4 * s) - self.scroll[0], list.w, card_h);
            if cr.bottom() < list.y || cr.y > list.bottom() {
                continue;
            }
            let xw = 22 * s;
            let dw = if *exists { ui.measure("Delete") + 16 * s } else { 0 };
            let main = Rect::new(cr.x, cr.y, cr.w - xw - dw - 16 * s, cr.h);
            let b = ui.press(id_n("home-recent", i), main);
            // A card: the fade turned round on hover.
            ui.c.fill_round_rect(cr, 6 * s, if b.hovered { th.button_hover } else { th.panel_alt });
            if b.hovered {
                ui.outline(cr, 6 * s, true);
            }
            let detail = match (exists, off) {
                (false, _) => "missing: moved or deleted".to_string(),
                (true, Some(o)) => format!("{o}   {when}"),
                (true, None) => format!("{}   {when}", p.parent().and_then(|d| d.file_name()).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()),
            };
            Self::card_text(ui, Rect::new(cr.x + 10 * s, cr.y, main.w - 14 * s, cr.h), &stem(p), &detail, if *exists { th.text } else { th.text_faint });
            ui.tip(main, &p.display().to_string());
            if b.clicked && *exists {
                out.push(HomeOut::OpenPath(p.clone()));
            }
            let xr = Rect::new(cr.right() - xw - 6 * s, cr.y + (cr.h - xw) / 2, xw, xw);
            if ui.button(id_n("home-recent-x", i), xr, "x") {
                out.push(HomeOut::RemoveRecent(p.clone()));
                self.recent_cache = None;
            }
            ui.tip(xr, "Take it off this list (nothing on disk is touched)");
            if *exists {
                let dr = Rect::new(xr.x - dw - 6 * s, cr.y + (cr.h - rh - 2 * s) / 2, dw, rh + 2 * s);
                if ui.button(id_n("home-recent-del", i), dr, "Delete") {
                    self.form = Some(Form::Confirm(ConfirmForm::new(Confirm::DeleteProject(p.clone()))));
                }
                ui.tip(dr, "Delete the project file (to the Recycle Bin when it can): type \"delete\" to confirm. Its media files are left alone.");
            }
        }
        ui.c.pop_clip();
    }

    fn offices_column(&mut self, ui: &mut Ui, r: Rect, out: &mut Vec<HomeOut>) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let (list, title_r) = Self::column(ui, r, "Offices", "One per series: episodes, exports, media and sounds kept together");
        // New office, on the Offices title row.
        let label = "New office...";
        let w = ui.measure(label) + 20 * s;
        let br = Rect::new(title_r.right() - w, title_r.y, w, rh + 4 * s);
        if ui.accent_button(id("home-new-office"), br, label) {
            self.new_office();
        }
        ui.tip(br, "An office keeps one series together: its episodes, exports, media and sounds, with automatic episode names");
        // The order, left of New office: newest first or oldest first (by when each was made).
        let oldest = self.oldest_first();
        let ol = if oldest { "Oldest first" } else { "Newest first" };
        let ow = ui.measure(ol) + 20 * s;
        let or = Rect::new(br.x - ow - 6 * s, title_r.y, ow, rh + 4 * s);
        if ui.button(id("home-office-order"), or, ol) {
            self.set_oldest_first(!oldest);
        }
        ui.tip(or, "Offices in the order they were made; click to turn it round");
        let offices = self.offices();
        if offices.is_empty() {
            let t = "No offices yet. New office... makes one: give it the series' name, and each New episode gets its folder and its name (\"S1E001 - Title\") by itself.";
            ui.text_wrap(Rect::new(list.x + 6 * s, list.y, list.w - 12 * s, 4 * rh), t, th.text_faint);
            return;
        }
        let head_h = rh + 16 * s;
        let heights: Vec<i32> = offices
            .iter()
            .map(|(o, eps, _)| {
                let open = self.open.as_deref() == Some(o.name.as_str());
                head_h + if open { (eps.len().max(1) as i32) * (rh + 4 * s) + 8 * s } else { 0 }
            })
            .collect();
        let content: i32 = heights.iter().map(|h| h + 6 * s).sum();
        let list = ui.vscroll(id_n("home-bar", 1), list, &mut self.scroll[1], content, 40 * s);
        ui.c.push_clip(list);
        let mut y = list.y - self.scroll[1];
        for (i, (o, eps, (taken, busy))) in offices.iter().enumerate() {
            let cr = Rect::new(list.x, y, list.w, heights[i]);
            y += heights[i] + 6 * s;
            if cr.bottom() < list.y || cr.y > list.bottom() {
                continue;
            }
            let open = self.open.as_deref() == Some(o.name.as_str());
            ui.c.fill_round_rect(cr, 6 * s, th.panel_alt);
            ui.outline_dim(cr, 6 * s, 130);
            // Buttons on the right: New episode, Settings, Folder.
            let mut bx = cr.right() - 8 * s;
            let mut small = |ui: &mut Ui, label: &str, key: usize, accent: bool, tip: &str| -> bool {
                let w = ui.measure(label) + 16 * s;
                bx -= w;
                let br = Rect::new(bx, cr.y + (head_h - rh - 4 * s) / 2, w, rh + 4 * s);
                bx -= 6 * s;
                let hit = if accent { ui.accent_button(id_n("home-off-btn", i * 8 + key), br, label) } else { ui.button(id_n("home-off-btn", i * 8 + key), br, label) };
                ui.tip(br, tip);
                hit
            };
            if small(ui, "Sync", 3, false, "Check the office's episode list against its folder: missing episodes leave the list, episodes found in the folder join it") {
                let mut fresh = office::load(&o.name).unwrap_or_else(|| o.clone());
                match office::sync(&mut fresh) {
                    Ok((0, 0)) => out.push(HomeOut::Status(format!("{}: the episode list already matches the folder", o.name))),
                    Ok((a, d)) => out.push(HomeOut::Status(format!("{}: synced ({a} added, {d} missing removed from the list)", o.name))),
                    Err(e) => out.push(HomeOut::Status(format!("Couldn't sync {}: {e}", o.name))),
                }
                self.refresh();
            }
            if small(ui, "Folder", 0, false, "Open the office's folder (Projects, Exports, Media, Sounds)") {
                if let Some(d) = office::dir_of(&o.name) {
                    if let Err(e) = office::open_folder(&d) {
                        out.push(HomeOut::Status(format!("Could not open the folder: {e}")));
                    }
                }
            }
            if small(ui, "Settings", 1, false, "Name patterns, seasons and numbering") {
                self.form = Some(Form::Office(OfficeForm::new(Some(o))));
            }
            if small(ui, "New episode", 2, true, "The next episode, numbered and named by the office, with its own folders") {
                self.new_episode(o);
            }
            // Name (larger, left) and its details (right), clicking lists the episodes.
            let head = Rect::new(cr.x, cr.y, (bx - cr.x).max(0), head_h);
            let b = ui.press(id_n("home-office", i), head);
            if b.clicked {
                self.open = if open { None } else { Some(o.name.clone()) };
            }
            let next = office::expand(&o.project_name, o, &EpisodeInfo { office: o.name.clone(), season: o.season, episode: o.next_episode, title: "Title".into() }, true);
            let missing = eps.iter().filter(|e| e.0.missing).count();
            let count = eps.len() - missing;
            let lock = if o.guard.is_empty() { "" } else { "supervised   " };
            let team = match (*taken, *busy) {
                (0, 0) => String::new(),
                (t, 0) => format!(", {t} taken"),
                (0, b) => format!(", {b} being worked on"),
                (t, b) => format!(", {t} taken, {b} being worked on"),
            };
            let detail = if missing > 0 {
                format!("{lock}{count} episode{}{team}, {missing} missing   next: {next}", if count == 1 { "" } else { "s" })
            } else {
                format!("{lock}{count} episode{}{team}   next: {next}", if count == 1 { "" } else { "s" })
            };
            let arrow = if open { "v" } else { ">" };
            Self::card_text(ui, Rect::new(cr.x + 10 * s, cr.y, head.w - 24 * s, head_h), &format!("{arrow}  {}", o.name), &detail, if b.hovered { th.accent_hover } else { th.text });
            if open {
                let mut ey = cr.y + head_h + 4 * s;
                if eps.is_empty() {
                    ui.text_left(Rect::new(cr.x + 28 * s, ey, cr.w - 36 * s, rh), "No episodes yet: New episode makes the first.", th.text_faint);
                }
                for (k, (e, when)) in eps.iter().enumerate() {
                    let row = Rect::new(cr.x + 20 * s, ey, cr.w - 28 * s, rh + 2 * s);
                    // Rename / Delete on the right of episodes that are there.
                    let (rw, dw) = (ui.measure("Rename") + 14 * s, ui.measure("Delete") + 14 * s);
                    let tools = if e.missing { 0 } else { rw + dw + 10 * s };
                    let er = Rect::new(row.x, row.y, row.w - tools, row.h);
                    let b = ui.press(id_n("home-ep", i * 1000 + k), er);
                    if b.hovered && !e.missing {
                        ui.c.fill_round_rect(er, 3 * s, th.button_hover);
                    }
                    let name = if e.missing { e.folder.clone() } else { stem(&e.path) };
                    if e.missing {
                        Self::card_text(ui, er.shrink_xy(8 * s, 0), &name, "", th.text_faint);
                        let t = "missing: moved or deleted";
                        let tw = ui.measure(t);
                        ui.text_right(Rect::new(er.right() - tw - 8 * s, er.y, tw, er.h), t, th.offline);
                        ui.tip(er, &format!("{}\nNot there any more. Put it back, or press Sync to take it off the list.", e.path.display()));
                    } else {
                        let detail = if e.unlisted { format!("not in the list: Sync adds it   {when}") } else { when.clone() };
                        Self::card_text(ui, er.shrink_xy(8 * s, 0), &name, &detail, th.text_dim);
                        ui.tip(er, "Open this episode");
                        if b.clicked {
                            out.push(HomeOut::OpenPath(e.path.clone()));
                        }
                        let guarded = !o.guard.is_empty();
                        let by = row.y + (row.h - rh) / 2;
                        let rr = Rect::new(row.right() - dw - rw - 6 * s, by, rw, rh);
                        if ui.button(id_n("home-ep-ren", i * 1000 + k), rr, "Rename") {
                            self.form = Some(Form::Confirm(ConfirmForm::new(Confirm::RenameEpisode(o.name.clone(), e.clone()))));
                        }
                        ui.tip(rr, if guarded { "Give the episode a new title (its folder and file follow): needs the office supervisor's pass phrase" } else { "Give the episode a new title (its folder and file follow)" });
                        let dr = Rect::new(row.right() - dw, by, dw, rh);
                        if ui.button(id_n("home-ep-del", i * 1000 + k), dr, "Delete") {
                            self.form = Some(Form::Confirm(ConfirmForm::new(Confirm::DeleteEpisode(o.name.clone(), e.clone()))));
                        }
                        ui.tip(dr, if guarded { "Delete the episode (its folder, to the Recycle Bin when it can): needs the office supervisor's pass phrase" } else { "Delete the episode (its folder, to the Recycle Bin when it can): type \"delete\" to confirm" });
                    }
                    ey += rh + 4 * s;
                }
            }
        }
        ui.c.pop_clip();
    }

    fn draw_form(&mut self, ui: &mut Ui, r: Rect, out: &mut Vec<HomeOut>) {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        ui.c.fill_rect(r, with_alpha(0, 120));
        let w = (520 * s).min(r.w - 20 * s);
        let h = match &self.form {
            Some(Form::Office(f)) => 10 * rh + 70 * s + if f.original.is_some() { 3 * rh + 12 * s } else { 3 * rh + 16 * s },
            Some(Form::Confirm(_)) => 10 * rh + 60 * s,
            _ => 7 * rh + 60 * s,
        };
        let pr = Rect::new(r.x + (r.w - w) / 2, r.y + ((r.h - h) / 3).max(10 * s), w, h);
        ui.popup_box(pr);
        let inner = pr.shrink(14 * s);
        let lw = 130 * s;
        let row = |y: i32| (Rect::new(inner.x, y, lw, rh), Rect::new(inner.x + lw, y, inner.w - lw, rh));
        let mut y = inner.y;
        let mut close = ui.box_close(id("home-form-x"), pr);
        let mut done: Option<HomeOut> = None;
        let mut err: Option<String> = None;
        // A form opened from this one (shown from the next frame).
        let mut switch: Option<Form> = None;
        match self.form.as_mut() {
            Some(Form::Office(f)) => {
                ui.text_left(Rect::new(inner.x, y, inner.w, rh), if f.original.is_some() { "Office settings" } else { "New office" }, th.text);
                y += rh + 8 * s;
                let (l, rr) = row(y);
                ui.text_left(l, "Name", th.text_dim);
                let ev = f.name.ui(ui, rr, "The series' name, e.g. Dog Walking Daily");
                // (Tab / Shift+Tab move between the boxes: ui::TabRing.)
                // Enter in any box makes (or saves) the office.
                let mut enter = ev.enter;
                y += rh + 6 * s;
                let (l, rr) = row(y);
                ui.text_left(l, "Seasons", th.text_dim);
                ui.checkbox(id("home-of-seasons"), Rect::new(rr.x, rr.y, rr.w / 2, rh), "Episodes come in seasons", &mut f.seasons);
                y += rh + 6 * s;
                if f.seasons {
                    let (l, rr) = row(y);
                    ui.text_left(l, "Current season", th.text_dim);
                    let mr = Rect::new(rr.x, rr.y, 24 * s, rh);
                    let pr2 = Rect::new(rr.x + 70 * s, rr.y, 24 * s, rh);
                    if ui.button(id("home-of-s-"), mr, "-") && f.season > 1 {
                        f.season -= 1;
                    }
                    ui.text_center(Rect::new(rr.x + 24 * s, rr.y, 46 * s, rh), &f.season.to_string(), th.text);
                    if ui.button(id("home-of-s+"), pr2, "+") {
                        f.season += 1;
                        if f.restart {
                            f.next_episode = 1;
                        }
                    }
                    ui.checkbox(id("home-of-restart"), Rect::new(rr.x + 110 * s, rr.y, rr.w - 110 * s, rh), "Numbers restart each season", &mut f.restart);
                    y += rh + 6 * s;
                }
                let o = f.office();
                let ep = EpisodeInfo { office: o.name.clone(), season: o.season, episode: o.next_episode, title: "Getting started".into() };
                let help = office::token_help(&o, &ep);
                let (l, rr) = row(y);
                ui.text_left(l, "Project names", th.text_dim);
                let e = f.project_name.ui(ui, rr, office::DEFAULT_PROJECT);
                enter |= e.enter;
                ui.tip(rr, &help);
                y += rh + 2 * s;
                let (l, rr) = row(y);
                ui.text_left(l, "Export names", th.text_dim);
                let e = f.export_name.ui(ui, rr, office::DEFAULT_EXPORT);
                enter |= e.enter;
                ui.tip(rr, &help);
                y += rh + 2 * s;
                let ex = format!("e.g. {}.tieproj  /  {}.mp4", office::expand(&o.project_name, &o, &ep, true), office::expand(&o.export_name, &o, &ep, false));
                ui.c.push_clip(Rect::new(inner.x, y, inner.w, rh));
                ui.text_left(Rect::new(inner.x + lw, y, inner.w - lw, rh), &ex, th.text_faint);
                ui.c.pop_clip();
                y += rh;
                ui.text_wrap(Rect::new(inner.x, y, inner.w, 2 * rh), "Codes: {Title} {Office} {S#E#} {Season} {Episode} {Date} {Year} {Month} {Day} {Hour} {Minute} {Time} (hover a box for what each gives). A part in [ ] is left out when its code is empty.", th.text_faint);
                y += 2 * rh + 4 * s;
                if f.original.is_some() {
                    let (l, rr) = row(y);
                    ui.text_left(l, "Next episode", th.text_dim);
                    if ui.button(id("home-of-e-"), Rect::new(rr.x, rr.y, 24 * s, rh), "-") && f.next_episode > 1 {
                        f.next_episode -= 1;
                    }
                    ui.text_center(Rect::new(rr.x + 24 * s, rr.y, 46 * s, rh), &f.next_episode.to_string(), th.text);
                    if ui.button(id("home-of-e+"), Rect::new(rr.x + 70 * s, rr.y, 24 * s, rh), "+") {
                        f.next_episode += 1;
                    }
                    y += rh + 8 * s;
                    // The supervisor: pass phrase and deleting the office.
                    let name = f.original.clone().unwrap_or_default();
                    let guarded = office::load(&name).is_some_and(|o| !o.guard.is_empty());
                    let (l, rr) = row(y);
                    ui.text_left(l, "Supervisor", th.text_dim);
                    let label = if guarded { "Change pass phrase..." } else { "Set pass phrase..." };
                    let pw = ui.measure(label) + 20 * s;
                    if ui.button(id("home-of-phrase"), Rect::new(rr.x, rr.y, pw, rh), label) {
                        switch = Some(Form::Confirm(ConfirmForm::new(Confirm::SetPhrase(name.clone()))));
                    }
                    ui.tip(Rect::new(rr.x, rr.y, pw, rh), if guarded { "Needs the current pass phrase" } else { "Whoever sets it becomes the supervisor: renaming and deleting episodes, and deleting the office, will need it" });
                    let dl = "Delete office...";
                    let dw = ui.measure(dl) + 20 * s;
                    let dr = Rect::new(rr.right() - dw, rr.y, dw, rh);
                    if ui.button(id("home-of-delete"), dr, dl) {
                        switch = Some(Form::Confirm(ConfirmForm::new(Confirm::DeleteOffice(name.clone()))));
                    }
                    ui.tip(dr, "Delete the office with all its episodes, exports, media and sounds (asks first)");
                    ui.text_left(Rect::new(rr.x + pw + 10 * s, rr.y, (dr.x - rr.x - pw - 20 * s).max(0), rh), if guarded { "pass phrase set" } else { "none yet" }, th.text_faint);
                } else {
                    // A new office: its supervisor's pass phrase, typed twice.
                    let (l, rr) = row(y);
                    ui.text_left(l, "Pass phrase", th.text_dim);
                    let e = f.phrase.ui(ui, rr, "Optional: leave empty for an office without a supervisor");
                    enter |= e.enter;
                    ui.tip(rr, "Optional. With a pass phrase you become the office's supervisor: renaming or deleting episodes, and deleting the office, will ask for it on any PC (only a fingerprint of it is saved: keep it somewhere safe). It guards against mistakes, not against someone who can edit the office's files. Left empty, the office has no supervisor; one can be set later in Office settings.");
                    y += rh + 4 * s;
                    let (l, rr) = row(y);
                    ui.text_left(l, "Repeat it", th.text_dim);
                        enter |= f.phrase2.ui(ui, rr, "The same phrase again").enter;
                }
                if !f.error.is_empty() {
                    ui.text_left(Rect::new(inner.x, pr.bottom() - 14 * s - 2 * rh - 8 * s, inner.w, rh), &f.error, th.warn_text);
                }
                let by = pr.bottom() - 14 * s - rh - 6 * s;
                let ok_label = if f.original.is_some() { "Save" } else { "Make the office" };
                let ow = ui.measure(ok_label) + 28 * s;
                if ui.button(id("home-of-cancel"), Rect::new(pr.right() - 14 * s - ow - 100 * s, by, 92 * s, rh + 6 * s), "Cancel") || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
                    close = true;
                }
                if ui.accent_button(id("home-of-ok"), Rect::new(pr.right() - 14 * s - ow, by, ow, rh + 6 * s), ok_label) || enter {
                    let o = f.office();
                    let renamed = f.original.as_deref().is_some_and(|n| office::safe_name(n) != office::safe_name(&o.name));
                    if office::safe_name(&o.name).is_empty() {
                        err = Some("Give the office a name".into());
                    } else if (f.original.is_none() || renamed) && office::exists(&o.name) {
                        err = Some("There's already an office with that name".into());
                    } else if renamed {
                        err = Some("Renaming an office isn't possible yet (its folder keeps the name)".into());
                    } else if f.original.is_none() && f.phrase.text != f.phrase2.text {
                        err = Some("The two pass phrases are different".into());
                    } else if let (true, Some(why)) = (f.original.is_none() && !f.phrase.text.is_empty(), super::passphrase::too_weak(&f.phrase.text)) {
                        err = Some(why.into());
                    } else {
                        let mut o = o;
                        if f.original.is_none() {
                            // No pass phrase: an office without a supervisor.
                            o.guard = if f.phrase.text.is_empty() { Default::default() } else { super::passphrase::make(&f.phrase.text) };
                        } else if let Some(cur) = office::load(&o.name) {
                            // Settings never touch the pass phrase or the episode list.
                            (o.guard, o.register, o.registered) = (cur.guard, cur.register, cur.registered);
                        }
                        match office::save(&o) {
                            Ok(_) => {
                                done = Some(HomeOut::Status(if f.original.is_some() { format!("Saved the office {}", o.name) } else { format!("Made the office {}: New episode starts its first episode", o.name) }));
                                self.open = Some(o.name.clone());
                            }
                            Err(e) => err = Some(e),
                        }
                    }
                }
                if let Some(e) = err.take() {
                    f.error = e;
                }
            }
            Some(Form::Episode(f)) => {
                ui.text_left(Rect::new(inner.x, y, inner.w, rh), &format!("New episode in {}", f.office.name), th.text);
                y += rh + 8 * s;
                let (l, rr) = row(y);
                ui.text_left(l, "Title", th.text_dim);
                let ev = f.title.ui(ui, rr, "What this episode is about");
                y += rh + 6 * s;
                if f.office.seasons {
                    let (l, rr) = row(y);
                    ui.text_left(l, "Season", th.text_dim);
                    if ui.button(id("home-ep-s-"), Rect::new(rr.x, rr.y, 24 * s, rh), "-") && f.season > 1 {
                        f.season -= 1;
                    }
                    ui.text_center(Rect::new(rr.x + 24 * s, rr.y, 46 * s, rh), &f.season.to_string(), th.text);
                    if ui.button(id("home-ep-s+"), Rect::new(rr.x + 70 * s, rr.y, 24 * s, rh), "+") {
                        f.season += 1;
                    }
                    y += rh + 6 * s;
                }
                let (l, rr) = row(y);
                ui.text_left(l, "Episode", th.text_dim);
                if ui.button(id("home-ep-e-"), Rect::new(rr.x, rr.y, 24 * s, rh), "-") && f.episode > 1 {
                    f.episode -= 1;
                }
                ui.text_center(Rect::new(rr.x + 24 * s, rr.y, 46 * s, rh), &f.episode.to_string(), th.text);
                if ui.button(id("home-ep-e+"), Rect::new(rr.x + 70 * s, rr.y, 24 * s, rh), "+") {
                    f.episode += 1;
                }
                let taken = office::episode_taken(&f.office, f.season, f.episode);
                if taken {
                    ui.text_left(Rect::new(rr.x + 104 * s, rr.y, rr.w - 104 * s, rh), "already used in this office", th.caution_text);
                }
                y += rh + 6 * s;
                let ep = EpisodeInfo { office: f.office.name.clone(), season: f.season, episode: f.episode, title: f.title.text.trim().to_string() };
                let name = office::expand(&f.office.project_name, &f.office, &ep, true);
                ui.c.push_clip(Rect::new(inner.x, y, inner.w, rh));
                ui.text_left(Rect::new(inner.x, y, inner.w, rh), &format!("Saved as Projects\\{name}\\{name}.tieproj"), th.text_faint);
                ui.c.pop_clip();
                if !f.error.is_empty() {
                    ui.text_left(Rect::new(inner.x, y + rh + 4 * s, inner.w, rh), &f.error, th.warn_text);
                }
                let by = pr.bottom() - 14 * s - rh - 6 * s;
                let ok = "Start the episode";
                let ow = ui.measure(ok) + 28 * s;
                if ui.button(id("home-ep-cancel"), Rect::new(pr.right() - 14 * s - ow - 100 * s, by, 92 * s, rh + 6 * s), "Cancel") || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
                    close = true;
                }
                if ui.accent_button(id("home-ep-ok"), Rect::new(pr.right() - 14 * s - ow, by, ow, rh + 6 * s), ok) || ev.enter {
                    if ep.title.is_empty() {
                        f.error = "Give the episode a title".into();
                    } else if taken {
                        f.error = "That episode number is already used: pick another".into();
                    } else {
                        let mut o = f.office.clone();
                        o.season = f.season.max(o.season);
                        done = Some(HomeOut::NewEpisode(Box::new((o, ep))));
                    }
                }
            }
            Some(Form::Confirm(f)) => {
                let red = th.offline;
                let open = self.open_path.clone();
                let (title, body, ok_label) = match &f.what {
                    Confirm::DeleteProject(p) => (format!("Delete {}?", stem(p)), format!("The project file {} goes to the Recycle Bin (or is deleted for good on a shared drive). Its media files are left alone.", p.display()), "Delete"),
                    Confirm::DeleteEpisode(o, e) => (format!("Delete the episode {}?", stem(&e.path)), format!("Its folder in {o} (project, backups, its own media and sounds) goes to the Recycle Bin, or is deleted for good on a shared drive. Its finished exports stay."), "Delete"),
                    Confirm::RenameEpisode(o, e) => (format!("Rename {}", stem(&e.path)), format!("The new title goes into the project, and its folder and file take the name {o} gives it."), "Rename"),
                    Confirm::DeleteOffice(o) => (format!("Delete the office {o}?"), format!("All its episodes, exports, backups, media and sounds go too ({} episode(s)). To the Recycle Bin on this PC; on a shared drive they're deleted for good.", office::episodes(o).len()), "Delete the office"),
                    Confirm::SetPhrase(o) => (format!("Supervisor pass phrase for {o}"), "Renaming and deleting episodes, and deleting the office, will ask for it on any PC. Only a fingerprint of it is saved, never the phrase: keep it somewhere safe. It guards against mistakes, not against someone who can edit the office's files.".to_string(), "Save the pass phrase"),
                };
                ui.text_left(Rect::new(inner.x, y, inner.w, rh), &title, if ok_label.starts_with("Delete") { red } else { th.text });
                y += rh + 6 * s;
                ui.text_wrap(Rect::new(inner.x, y, inner.w, 3 * rh), &body, th.text_dim);
                y += 3 * rh;
                // Nothing that's open here can be renamed or deleted.
                let target_open = match (&f.what, &open) {
                    (Confirm::DeleteProject(p), Some(op)) => p == op,
                    (Confirm::DeleteEpisode(_, e) | Confirm::RenameEpisode(_, e), Some(op)) => &e.path == op,
                    (Confirm::DeleteOffice(o), Some(op)) => office::dir_of(o).is_some_and(|d| op.starts_with(d)),
                    _ => false,
                };
                if target_open {
                    ui.text_wrap(Rect::new(inner.x, y, inner.w, 2 * rh), "Not now: it's open. Close project on Home (or File > Close Project), then try again — or open something else / start a new project.", th.orange);
                    y += 2 * rh;
                }
                let needs_phrase = f.needs_phrase();
                let mut enter = false;
                if let Confirm::RenameEpisode(..) = f.what {
                    let (l, rr) = row(y);
                    ui.text_left(l, "New title", th.text_dim);
                    enter |= f.title.ui(ui, rr, "What this episode is about").enter;
                    y += rh + 6 * s;
                }
                if needs_phrase {
                    let (l, rr) = row(y);
                    ui.text_left(l, if matches!(f.what, Confirm::SetPhrase(_)) { "Current phrase" } else { "Pass phrase" }, th.text_dim);
                    enter |= f.phrase.ui(ui, rr, "The office supervisor's pass phrase").enter;
                    y += rh + 6 * s;
                }
                if let Confirm::SetPhrase(_) = f.what {
                    let (l, rr) = row(y);
                    ui.text_left(l, "New phrase", th.text_dim);
                    enter |= f.new1.ui(ui, rr, "At least 6 characters").enter;
                    y += rh + 6 * s;
                    let (l, rr) = row(y);
                    ui.text_left(l, "Repeat it", th.text_dim);
                    enter |= f.new2.ui(ui, rr, "The same phrase again").enter;
                    y += rh + 6 * s;
                }
                if f.needs_typed() {
                    let (l, rr) = row(y);
                    ui.text_left(l, "Type delete", th.text_dim);
                    enter |= f.typed.ui(ui, rr, "delete").enter;
                }
                if !f.error.is_empty() {
                    ui.text_left(Rect::new(inner.x, pr.bottom() - 14 * s - 2 * rh - 8 * s, inner.w, rh), &f.error, red);
                }
                let by = pr.bottom() - 14 * s - rh - 6 * s;
                let ow = ui.measure(ok_label) + 28 * s;
                if ui.button(id("home-cf-cancel"), Rect::new(pr.right() - 14 * s - ow - 100 * s, by, 92 * s, rh + 6 * s), "Cancel") || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
                    close = true;
                }
                let waiting = f.wait_until.is_some_and(|t| Instant::now() < t);
                let typed_ok = !f.needs_typed() || f.typed.text.trim().eq_ignore_ascii_case("delete");
                let ready = !target_open && typed_ok && !waiting;
                let okr = Rect::new(pr.right() - 14 * s - ow, by, ow, rh + 6 * s);
                let pressed = if ready { ui.accent_button(id("home-cf-ok"), okr, ok_label) } else { ui.c.fill_round_rect(okr, 4 * s, th.button); ui.text_center(okr, ok_label, th.text_faint); false };
                if pressed || (enter && ready) {
                    // Read the office fresh: someone else may have changed it.
                    let fresh = f.office_name().and_then(office::load);
                    let phrase_ok = match &fresh {
                        Some(o) => !needs_phrase || office::authorised(o, &f.phrase.text),
                        None => f.office_name().is_none(),
                    };
                    if !phrase_ok {
                        f.error = if fresh.is_none() { "That office isn't there any more".into() } else { "That pass phrase doesn't match".into() };
                        f.phrase.set("");
                        f.wait_until = Some(Instant::now() + Duration::from_millis(1500));
                    } else {
                        let result: Result<HomeOut, String> = match (f.what.clone(), fresh) {
                            (Confirm::DeleteProject(p), _) => office::remove(&p).map(|bin| {
                                out.push(HomeOut::Status(if bin { format!("Deleted {} (it's in the Recycle Bin if you need it back)", stem(&p)) } else { format!("Deleted {}", stem(&p)) }));
                                HomeOut::Deleted(p)
                            }),
                            (Confirm::DeleteEpisode(_, e), Some(mut o)) => office::delete_episode(&mut o, &e).map(|bin| {
                                out.push(HomeOut::Status(if bin { format!("Deleted the episode {} (it's in the Recycle Bin if you need it back)", stem(&e.path)) } else { format!("Deleted the episode {}", stem(&e.path)) }));
                                HomeOut::Deleted(e.path.clone())
                            }),
                            (Confirm::RenameEpisode(_, e), Some(mut o)) => office::rename_episode(&mut o, &e, &f.title.text).map(|np| {
                                out.push(HomeOut::Status(format!("Renamed the episode to {}", stem(&np))));
                                HomeOut::Renamed(e.path.clone(), np)
                            }),
                            (Confirm::DeleteOffice(name), Some(o)) => office::delete_office(&o).map(|bin| {
                                if self.open.as_deref() == Some(name.as_str()) {
                                    self.open = None;
                                }
                                HomeOut::Status(if bin { format!("Deleted the office {name} (it's in the Recycle Bin if you need it back)") } else { format!("Deleted the office {name}") })
                            }),
                            (Confirm::SetPhrase(name), Some(mut o)) => {
                                if f.new1.text != f.new2.text {
                                    Err("The two new pass phrases are different".into())
                                } else if let Some(why) = super::passphrase::too_weak(&f.new1.text) {
                                    Err(why.into())
                                } else {
                                    o.guard = super::passphrase::make(&f.new1.text);
                                    office::save(&o).map(|_| HomeOut::Status(format!("{name} has a new supervisor pass phrase")))
                                }
                            }
                            _ => Err("That office isn't there any more".into()),
                        };
                        match result {
                            Ok(o) => done = Some(o),
                            Err(e) => f.error = e,
                        }
                    }
                }
            }
            None => {}
        }
        if let Some(f) = switch {
            self.form = Some(f);
            return;
        }
        if let Some(d) = done {
            out.push(d);
            close = true;
            self.refresh();
        }
        if close {
            self.form = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_read_naturally() {
        // Midday UTC, so the local date is the same in every time zone.
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_794_787_200 + 43_200); // 16 Nov 2026
        assert_eq!(super::date_text(t), "16 Nov 2026");
        assert_eq!(super::date_text(std::time::UNIX_EPOCH + std::time::Duration::from_secs(43_200)), "1 Jan 1970");
    }
}
