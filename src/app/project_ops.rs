//! Project files in the app: New / Open / Save / Save As, recent projects,
//! the "save changes?" prompt (also on closing the window), and autosave
//! with crash recovery.
//!
//! Autosaves: each open project gets its own copy in the settings folder's
//! `autosave` folder while it has unsaved changes. A session marker file
//! shows whether Tiephoid closed properly: only after a crash is recovery
//! offered. A normal close (whatever the save answer was) removes the
//! session's autosaves. Autosaves left over from a crash are removed after
//! 10 more project activities (opened / new / closed projects), when nobody
//! wanted them. File > Recover Autosaves lists the ones on this computer.

use super::browser::{BrowseMode, FileBrowser};
use super::editor::Editor;
use super::{prefs, Tiephoid};
use crate::gfx::{font, with_alpha, Rect};
use crate::platform::Key;
use crate::ui::{id, id_n, Ui};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What to do once unsaved changes are dealt with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    Quit,
    New,
    OpenBrowse,
    OpenPath(PathBuf),
    /// Make an episode in an office and open it.
    NewEpisode(Box<(super::office::Office, super::office::EpisodeInfo)>),
    /// Open an autosave (a recovered project).
    OpenAutosave(PathBuf),
}

/// A question shown in a small dialog.
#[derive(Clone, Debug)]
pub enum Ask {
    /// "Save changes to X?" before `Then` happens.
    SaveChanges(Then),
    /// Autosaves from a session that did not close properly.
    Recover(Vec<AutoSave>),
}

/// A list window: every recent project, or every autosave.
#[derive(Clone, Debug)]
pub struct ListWindow {
    pub kind: ListKind,
    pub scroll: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListKind {
    Recent,
    Autosaves,
}

/// Recent projects kept, and how many the File menu shows.
pub const RECENT_KEEP: usize = 20;
pub const RECENT_MENU: usize = 5;
/// Project activities after which leftover autosaves are removed.
const AUTOSAVE_KEEP_ACTIVITIES: u64 = 10;

/// One autosave on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoSave {
    pub file: PathBuf,
    /// The project it belongs to (None: never saved).
    pub owner: Option<PathBuf>,
    pub session: String,
    /// When it was written (seconds since 1970).
    pub saved: u64,
    /// Project activity count when it was written / found after a crash.
    pub activity: u64,
}

fn autosave_dir() -> Option<PathBuf> {
    prefs::config_dir().map(|d| d.join("autosave"))
}

fn session_marker() -> Option<PathBuf> {
    prefs::config_dir().map(|d| d.join("session.lock"))
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
fn ago(secs: u64) -> String {
    let d = now_secs().saturating_sub(secs);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        _ => format!("{} days ago", d / 86_400),
    }
}

impl AutoSave {
    fn info_path(file: &Path) -> PathBuf {
        file.with_extension("info")
    }

    fn read(file: &Path) -> Option<AutoSave> {
        let text = std::fs::read_to_string(Self::info_path(file)).ok()?;
        let mut a = AutoSave { file: file.to_path_buf(), owner: None, session: String::new(), saved: 0, activity: 0 };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "owner" if !v.is_empty() => a.owner = Some(PathBuf::from(v)),
                "session" => a.session = v.to_string(),
                "saved" => a.saved = v.parse().unwrap_or(0),
                "activity" => a.activity = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        Some(a)
    }

    fn write_info(&self) -> std::io::Result<()> {
        let owner = self.owner.as_deref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        let text = format!("owner={owner}\nsession={}\nsaved={}\nactivity={}\n", self.session, self.saved, self.activity);
        crate::app::safe_write::write_atomic(Self::info_path(&self.file), text)
    }

    fn delete(&self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(Self::info_path(&self.file));
    }

    /// The name shown for it.
    pub fn title(&self) -> String {
        self.owner.as_deref().map(file_name).unwrap_or_else(|| "Untitled project".into())
    }
}

/// Every autosave on this computer, newest first.
pub fn list_autosaves() -> Vec<AutoSave> {
    let Some(dir) = autosave_dir() else { return Vec::new() };
    let mut v: Vec<AutoSave> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "tieproj")).filter_map(|p| AutoSave::read(&p)).collect())
        .unwrap_or_default();
    v.sort_by_key(|a| std::cmp::Reverse(a.saved));
    v
}

impl Tiephoid {
    /// Called once by `main` when the window opens: starts the session marker,
    /// offers to recover a crashed session, and opens a project given on the
    /// command line. (Tests construct the app without this.)
    pub fn start_session(&mut self, project: Option<PathBuf>) {
        self.session = true;
        self.last_autosave = Instant::now();
        self.session_id = format!("{}-{}", std::process::id(), now_secs());
        // A marker left behind = the last session did not close properly.
        let crashed = session_marker().and_then(|m| std::fs::read_to_string(m).ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(m) = session_marker() {
            if let Some(d) = m.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            // Only crash detection depends on the marker; without it the session runs as normal.
            let _ = std::fs::write(m, &self.session_id);
        }
        let mut lost = Vec::new();
        if let Some(old) = crashed {
            for mut a in list_autosaves().into_iter().filter(|a| a.session == old) {
                // Counted from now: kept for the next 10 project activities.
                a.activity = self.prefs.project_activity;
                let _ = a.write_info(); // only how long it is kept; the autosave itself is there
                lost.push(a);
            }
        }
        self.clean_old_autosaves();
        if let Some(p) = project {
            self.open_path(&p);
        }
        if !lost.is_empty() {
            self.ask = Some(Ask::Recover(lost));
        }
    }

    /// The session ends normally: its autosaves and the marker go.
    pub(super) fn end_session(&mut self) {
        if !self.session {
            return;
        }
        for a in list_autosaves().into_iter().filter(|a| a.session == self.session_id) {
            a.delete();
        }
        if let Some(m) = session_marker() {
            let _ = std::fs::remove_file(m);
        }
    }

    /// A project was opened / started / closed: counts toward removing old autosaves.
    fn project_activity(&mut self) {
        if !self.session {
            return;
        }
        // The project being left had its changes dealt with (saved or not wanted).
        if let Some(a) = self.autosave_file.take() {
            if let Some(a) = AutoSave::read(&a) {
                a.delete();
            }
        }
        self.prefs.project_activity += 1;
        self.save_prefs();
        self.clean_old_autosaves();
    }

    /// Autosaves from other sessions that nobody wanted for 10 activities.
    fn clean_old_autosaves(&self) {
        let now = self.prefs.project_activity;
        for a in list_autosaves() {
            if a.session != self.session_id && now.saturating_sub(a.activity) >= AUTOSAVE_KEEP_ACTIVITIES {
                a.delete();
            }
        }
    }

    /// "name.tieproj" or "Untitled", with "*" while there are unsaved changes.
    pub(super) fn project_title(&mut self) -> String {
        let name = self.project_path.as_deref().map(file_name).unwrap_or_else(|| "Untitled".into());
        if self.is_dirty(false) {
            format!("{name}*")
        } else {
            name
        }
    }

    /// Unsaved changes? (`fresh` skips the half-second cache.)
    pub(super) fn is_dirty(&mut self, fresh: bool) -> bool {
        let stale = self.dirty.1.is_none_or(|t| t.elapsed() > Duration::from_millis(400));
        if fresh || stale {
            let d = self.editor.project_text(None, false) != self.saved_text;
            self.dirty = (d, Some(Instant::now()));
        }
        self.dirty.0
    }

    /// The current state counts as saved.
    pub(super) fn mark_saved(&mut self) {
        self.saved_text = self.editor.project_text(None, false);
        self.dirty = (false, Some(Instant::now()));
    }

    /// Do `then`, first asking to save unsaved changes.
    pub(super) fn guard(&mut self, then: Then) {
        self.menu.close();
        if self.is_dirty(true) {
            self.ask = Some(Ask::SaveChanges(then));
        } else {
            self.run_then(then);
        }
    }

    pub(super) fn run_then(&mut self, then: Then) {
        match then {
            Then::Quit => {
                self.end_session();
                self.quit = true;
            }
            Then::New => {
                self.project_activity();
                self.new_project();
            }
            Then::OpenBrowse => {
                let dir = self.project_dir();
                let mut b = FileBrowser::with_mode(dir, BrowseMode::Open, "");
                b.recent = self.prefs.recent_folders.clone();
                self.browser = Some(b);
            }
            Then::OpenPath(p) => {
                self.project_activity();
                self.open_path(&p);
            }
            Then::NewEpisode(b) => {
                self.project_activity();
                self.create_episode(b.0, b.1);
            }
            Then::OpenAutosave(f) => {
                self.project_activity();
                self.recover(&f);
            }
        }
    }

    /// Where the project browsers start.
    fn project_dir(&self) -> PathBuf {
        self.project_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| self.prefs.recent.first().and_then(|p| p.parent()).map(Path::to_path_buf))
            .unwrap_or_else(|| self.last_dir.clone())
    }

    /// File > Save: to the project's file, or ask for one. `then` runs after a successful save.
    pub(super) fn save(&mut self, then: Option<Then>) {
        match self.project_path.clone() {
            Some(p) => {
                if self.save_to(&p) {
                    if let Some(t) = then {
                        self.run_then(t);
                    }
                }
            }
            None => self.save_as(then),
        }
    }

    /// File > Save As: pick a name and folder in the browser.
    pub(super) fn save_as(&mut self, then: Option<Then>) {
        self.menu.close();
        let name = self.project_path.as_deref().and_then(|p| p.file_stem()).map(|f| f.to_string_lossy().into_owned());
        // Suggest the first clip's file name for a new project.
        let name = name.or_else(|| self.editor.media.first().and_then(|m| m.info.path.file_stem()).map(|f| f.to_string_lossy().into_owned()));
        let mut b = FileBrowser::with_mode(self.project_dir(), BrowseMode::Save, &name.unwrap_or_else(|| "Untitled".into()));
        b.recent = self.prefs.recent_folders.clone();
        self.browser = Some(b);
        self.after_save = then;
    }

    pub(super) fn save_to(&mut self, p: &Path) -> bool {
        match self.editor.save_project(p) {
            Ok(()) => {
                self.project_path = Some(p.to_path_buf());
                self.mark_saved();
                self.remember_recent(p);
                if let Some(a) = self.autosave_file.take().and_then(|f| AutoSave::read(&f)) {
                    a.delete(); // nothing unsaved any more
                }
                self.autosaved_text.clear();
                self.status = format!("Saved {}", file_name(p));
                true
            }
            Err(e) => {
                self.status = format!("Could not save {}: {e}", file_name(p));
                false
            }
        }
    }

    pub(super) fn open_path(&mut self, p: &Path) {
        let res = self.editor.open_project(p);
        if res.is_ok() {
            self.home = None;
        }
        match res {
            Ok(rep) => {
                self.engine = None;
                self.project_path = Some(p.to_path_buf());
                self.mark_saved();
                self.remember_recent(p);
                self.status = if !rep.missing.is_empty() {
                    let first = file_name(&rep.missing[0]);
                    match rep.missing.len() {
                        1 => format!("Opened {} - media offline: {first}", file_name(p)),
                        n => format!("Opened {} - {n} media files offline (first: {first})", file_name(p)),
                    }
                } else if rep.relinked > 0 {
                    format!("Opened {} - {} moved media file(s) found next to the project", file_name(p), rep.relinked)
                } else {
                    format!("Opened {}", file_name(p))
                };
            }
            Err(e) => {
                self.prefs.recent.retain(|r| r != p);
                self.save_prefs();
                self.status = format!("Could not open {}: {e}", file_name(p));
            }
        }
    }

    /// Open an autosave: the recovered work counts as unsaved changes of its project.
    fn recover(&mut self, file: &Path) {
        let Some(a) = AutoSave::read(file) else {
            self.status = "That autosave is gone".into();
            return;
        };
        let res = crate::app::safe_write::read_text_limited(&a.file, crate::app::safe_write::MAX_PROJECT_BYTES).map_err(|e| e.to_string()).and_then(|t| self.editor.load_project_text(&t, a.owner.as_deref()));
        match res {
            Ok(_) => {
                self.engine = None;
                self.project_path = a.owner.clone();
                self.saved_text.clear(); // recovered work is unsaved
                self.dirty = (true, Some(Instant::now()));
                a.delete();
                self.status = format!("Recovered {} - use File > Save to keep it", a.title());
            }
            Err(e) => self.status = format!("Could not recover the project: {e}"),
        }
    }

    /// A new episode: its folders in the office, the office's tracks, saved at once.
    pub(super) fn create_episode(&mut self, mut o: super::office::Office, ep: super::office::EpisodeInfo) {
        let path = match super::office::make_episode(&mut o, &ep) {
            Ok(p) => p,
            Err(e) => {
                self.status = format!("Could not make the episode: {e}");
                return;
            }
        };
        self.new_project();
        // The office's track names (when it has its own layout).
        use super::editor::TrackKind;
        let vids: Vec<usize> = self.editor.tracks.iter().enumerate().filter(|(_, t)| t.kind == TrackKind::Video && !t.titles).map(|(i, _)| i).collect();
        for (k, name) in o.video_tracks.iter().enumerate() {
            if let Some(&i) = vids.get(k) {
                self.editor.tracks[i].name = name.clone();
            }
        }
        let auds: Vec<usize> = self.editor.tracks.iter().enumerate().filter(|(_, t)| t.kind == TrackKind::Audio).map(|(i, _)| i).collect();
        for (k, (name, voice, cc)) in o.audio_tracks.iter().enumerate() {
            let i = match auds.get(k) {
                Some(&i) => i,
                None => self.editor.add_track(TrackKind::Audio, name),
            };
            let t = &mut self.editor.tracks[i];
            t.name = name.clone();
            t.voice = *voice;
            t.cc = *cc;
        }
        self.editor.episode = Some(ep);
        if self.save_to(&path) {
            self.status = format!("Started {} in {}: import its media, edit, and export goes to the office's Exports folder", path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), o.name);
        }
    }

    pub(super) fn new_project(&mut self) {
        self.home = None;
        self.editor = Editor::default();
        self.engine = None;
        self.apply_prefs(true);
        self.project_path = None;
        self.mark_saved();
        self.status = "New project created".into();
    }

    fn remember_recent(&mut self, p: &Path) {
        let p = std::fs::canonicalize(p).map(strip_verbatim).unwrap_or_else(|_| p.to_path_buf());
        self.prefs.recent.retain(|r| *r != p);
        self.prefs.recent.insert(0, p.clone());
        self.prefs.recent.truncate(RECENT_KEEP);
        if let Some(d) = p.parent() {
            self.prefs.remember_folder(d);
        }
        self.save_prefs();
    }

    /// Write this project's autosave every few minutes while there are unsaved changes.
    pub(super) fn autosave_tick(&mut self) {
        let mins = self.prefs.autosave_min as u64;
        if !self.session || mins == 0 || self.last_autosave.elapsed() < Duration::from_secs(mins * 60) {
            return;
        }
        self.last_autosave = Instant::now();
        self.write_autosave();
    }

    /// The session is ending (logout / shutdown): unsaved work goes to an
    /// autosave and the session stays marked, so the next start offers it, as
    /// after a crash; with nothing unsaved it's a normal close. No questions.
    pub(super) fn session_ending(&mut self) {
        if self.is_dirty(true) {
            self.write_autosave();
            self.quit = true;
        } else {
            self.run_then(Then::Quit);
        }
    }

    /// The project as it is now into this session's autosave (if it differs).
    fn write_autosave(&mut self) {
        if !self.session {
            return;
        }
        let content = self.editor.project_text(None, false);
        if content == self.saved_text || content == self.autosaved_text {
            return; // nothing unsaved, or already written
        }
        let Some(dir) = autosave_dir() else { return };
        let _ = std::fs::create_dir_all(&dir); // a failure shows up in the write below
        let file = self.autosave_file.clone().unwrap_or_else(|| {
            self.autosave_seq += 1;
            dir.join(format!("{}-{}.tieproj", self.session_id, self.autosave_seq))
        });
        let base = self.project_path.clone().unwrap_or_else(|| file.clone());
        let a = AutoSave { file: file.clone(), owner: self.project_path.clone(), session: self.session_id.clone(), saved: now_secs(), activity: self.prefs.project_activity };
        match crate::app::safe_write::write_atomic(&file, self.editor.project_text(Some(&base), true)).and_then(|_| a.write_info()) {
            Ok(_) => {
                self.autosaved_text = content;
                self.autosave_file = Some(file);
            }
            // Tried again at the next interval; meanwhile the user knows.
            Err(e) => self.status = format!("Autosave failed: {e}"),
        }
    }

    /// The answer to the open question (button index), acted on.
    pub(super) fn answer(&mut self, ask: Ask, choice: usize) {
        match ask {
            Ask::SaveChanges(then) => match choice {
                0 => self.save(Some(then)),
                1 => self.run_then(then),
                _ => {} // cancel
            },
            Ask::Recover(list) => match choice {
                // Recover: one opens straight away; several are listed to pick from.
                0 if list.len() == 1 => self.guard(Then::OpenAutosave(list[0].file.clone())),
                0 => self.list_window = Some(ListWindow { kind: ListKind::Autosaves, scroll: 0 }),
                1 => {
                    for a in &list {
                        a.delete();
                    }
                    self.status = "Discarded the unsaved work from last time".into();
                }
                _ => self.status = "Kept for now - File > Recover Autosaves lists it".into(),
            },
        }
    }
}

/// `\\?\C:\x` -> `C:\x` (canonicalize on Windows adds the verbatim prefix).
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

/// Title, message lines and buttons of a question.
fn ask_text(ask: &Ask, title: &str) -> (String, Vec<String>, Vec<&'static str>) {
    match ask {
        Ask::SaveChanges(then) => {
            let what = match then {
                Then::Quit => "before closing",
                Then::New => "before starting a new project",
                _ => "before opening another project",
            };
            (
                "Unsaved changes".into(),
                vec![format!("Save the changes to {} {what}?", title.trim_end_matches('*')), "If you don't save, your changes will be lost.".into()],
                vec!["Save", "Don't Save", "Cancel"],
            )
        }
        Ask::Recover(list) => {
            let what = if list.len() == 1 { format!("Unsaved work in {} was found.", list[0].title()) } else { format!("Unsaved work in {} projects was found.", list.len()) };
            (
                "Recover unsaved work?".into(),
                vec!["Tiephoid did not close properly last time.".into(), what, "Not now keeps it (File > Recover Autosaves) for a while.".into()],
                vec!["Recover", "Discard", "Not now"],
            )
        }
    }
}

/// Draw the question; returns the clicked button (Enter = first, Escape = last).
pub fn draw_ask(ui: &mut Ui, ask: &Ask, title: &str) -> Option<usize> {
    let th = ui.th;
    let s = ui.s();
    let (head, lines, buttons) = ask_text(ask, title);
    let full = ui.c.bounds();
    ui.c.fill_rect(full, with_alpha(0, 140));
    let rh = ui.m.row_h;
    let bw = 104 * s;
    let text_w = lines.iter().map(|l| ui.measure(l)).max().unwrap_or(0);
    let w = (text_w + 48 * s).max(buttons.len() as i32 * (bw + 8 * s) + 40 * s).max(font::measure(&head, 2 * s) + 48 * s).min(full.w - 20 * s);
    let h = (24 * s + font::line_height(2 * s) + 14 * s + lines.len() as i32 * rh + 20 * s + rh + 18 * s).min(full.h - 20 * s);
    let b = full.center_sized(w, h);
    ui.popup_box(b);
    ui.c.push_clip(b);
    let mut y = b.y + 20 * s;
    ui.c.text(b.x + 24 * s, y, &head, 2 * s, th.text);
    y += font::line_height(2 * s) + 14 * s;
    for l in &lines {
        ui.text_left(Rect::new(b.x + 24 * s, y, b.w - 48 * s, rh), l, th.text_dim);
        y += rh;
    }
    let mut out = None;
    let by = b.bottom() - rh - 16 * s;
    let mut x = b.right() - 20 * s;
    for (i, label) in buttons.iter().enumerate().rev() {
        x -= bw;
        let r = Rect::new(x, by, bw, rh);
        let clicked = if i == 0 { ui.accent_button(id_n("ask-btn", i), r, label) } else { ui.button(id_n("ask-btn", i), r, label) };
        if clicked {
            out = Some(i);
        }
        x -= 8 * s;
    }
    ui.c.pop_clip();
    for (k, _) in &ui.inp.keys {
        match k {
            Key::Enter => out = Some(0),
            // Escape cancels / "not now"; it never discards anything.
            Key::Escape => out = Some(buttons.len() - 1),
            _ => {}
        }
    }
    out
}

/// What the list window asks the app to do.
pub enum ListResult {
    None,
    Close,
    OpenRecent(PathBuf),
    OpenAutosave(PathBuf),
    DeleteAutosave(PathBuf),
}

/// The list of every recent project or every autosave.
pub fn draw_list(ui: &mut Ui, lw: &mut ListWindow, recent: &[PathBuf]) -> ListResult {
    let th = ui.th;
    let s = ui.s();
    let full = ui.c.bounds();
    ui.c.fill_rect(full, with_alpha(0, 140));
    let w = (560 * s).min(full.w - 20 * s);
    let h = (440 * s).min(full.h - 20 * s);
    let b = full.center_sized(w, h);
    ui.popup_box(b);
    ui.c.push_clip(b);
    let title = match lw.kind {
        ListKind::Recent => "Recent Projects",
        ListKind::Autosaves => "Recover Autosaves",
    };
    ui.c.text(b.x + 16 * s, b.y + 16 * s, title, 2 * s, th.text);
    let rh = ui.m.row_h;
    let row_h = rh * 2;
    let list = Rect::new(b.x + 12 * s, b.y + 24 * s + font::line_height(2 * s), b.w - 24 * s, b.h - 48 * s - font::line_height(2 * s) - rh);
    ui.c.fill_rect(list, th.panel_alt);
    let mut res = ListResult::None;
    // Rows: (title, detail, open target, deletable)
    let rows: Vec<(String, String, PathBuf, bool)> = match lw.kind {
        ListKind::Recent => recent
            .iter()
            .map(|p| (file_name(p), p.parent().map(|d| d.display().to_string()).unwrap_or_default(), p.clone(), false))
            .collect(),
        ListKind::Autosaves => list_autosaves()
            .into_iter()
            .map(|a| {
                let detail = format!("saved {}{}", ago(a.saved), a.owner.as_deref().map(|p| format!("  -  {}", p.display())).unwrap_or_default());
                (a.title(), detail, a.file.clone(), true)
            })
            .collect(),
    };
    let content_h = rows.len() as i32 * row_h;
    let list = ui.vscroll(id("lw-bar"), list, &mut lw.scroll, content_h, row_h * 2);
    ui.c.push_clip(list);
    if rows.is_empty() {
        let empty = if lw.kind == ListKind::Recent { "No recent projects" } else { "No autosaves - nothing unsaved was lost" };
        ui.text_center(list, empty, th.text_faint);
    }
    for (i, (t, d, target, deletable)) in rows.iter().enumerate() {
        let r = Rect::new(list.x, list.y + i as i32 * row_h - lw.scroll, list.w, row_h);
        if r.bottom() < list.y || r.y > list.bottom() {
            continue;
        }
        let del_r = Rect::new(r.right() - 80 * s, r.y + (row_h - rh) / 2, 72 * s, rh);
        let over_del = *deletable && ui.hover(del_r);
        let bt = ui.behave(id_n("list-row", i), r);
        if bt.hovered && !over_del {
            ui.c.fill_rect(r, th.tab_hover);
        }
        let tw = if *deletable { del_r.x - r.x - 16 * s } else { r.w - 16 * s };
        ui.text_left(Rect::new(r.x + 8 * s, r.y + 2 * s, tw, rh), t, th.text);
        ui.text_left(Rect::new(r.x + 8 * s, r.y + rh - 2 * s, tw, rh), d, th.text_faint);
        if *deletable && ui.button(id_n("list-del", i), del_r, "Delete") {
            res = ListResult::DeleteAutosave(target.clone());
        } else if bt.clicked && !over_del {
            res = if lw.kind == ListKind::Recent { ListResult::OpenRecent(target.clone()) } else { ListResult::OpenAutosave(target.clone()) };
        }
        ui.c.hline(r.x, r.right(), r.bottom() - 1, 1, th.border);
    }
    ui.c.pop_clip();
    let close_r = Rect::new(b.right() - 96 * s, b.bottom() - rh - 12 * s, 84 * s, rh);
    if ui.button(id("list-close"), close_r, "Close") {
        res = ListResult::Close;
    }
    let hint = if lw.kind == ListKind::Recent { "Click a project to open it" } else { "Click to open the recovered work; it opens as unsaved changes" };
    ui.text_left(Rect::new(b.x + 16 * s, close_r.y, close_r.x - b.x - 24 * s, rh), hint, th.text_faint);
    ui.c.pop_clip();
    if ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) || (ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)) {
        res = ListResult::Close;
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autosave_info_round_trips() {
        let dir = std::env::temp_dir().join(format!("tiephoid-autosave-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("s-1.tieproj");
        std::fs::write(&file, "tiephoid-project\tversion=1\n").unwrap();
        let a = AutoSave { file: file.clone(), owner: Some(PathBuf::from("D:/edits/a b.tieproj")), session: "12-34".into(), saved: 99, activity: 7 };
        a.write_info().unwrap();
        assert_eq!(AutoSave::read(&file).unwrap(), a);
        assert_eq!(a.title(), "a b.tieproj");
        a.delete();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ages() {
        assert_eq!(ago(now_secs()), "just now");
        assert_eq!(ago(now_secs() - 600), "10 min ago");
    }
}
