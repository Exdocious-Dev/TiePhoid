// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
use super::team;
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
    /// A new project with these files imported (dropped on the home screen).
    NewWith(Vec<PathBuf>),
    /// Close the open project and show the home screen (empty editor).
    CloseProject,
    OpenBrowse,
    OpenPath(PathBuf),
    /// Make an episode in an office and open it.
    NewEpisode(Box<(super::office::Office, super::office::EpisodeInfo)>),
    /// Open an autosave (a recovered project).
    OpenAutosave(PathBuf),
    /// Start the installed Tiephoid (just installed / repaired) and close this window.
    Launch(PathBuf),
}

/// A question shown in a small dialog.
#[derive(Clone, Debug)]
pub enum Ask {
    /// "Save changes to X?" before `Then` happens.
    SaveChanges(Then),
    /// Autosaves from a session that did not close properly.
    Recover(Vec<AutoSave>),
    /// The project's file was saved by someone else after we opened it:
    /// keep both, replace theirs (kept in Backups), or open theirs.
    /// `merged`: both saves in one, when they can be merged (else why not).
    Conflict { path: PathBuf, by: Option<(String, u64)>, then: Option<Then>, merged: Result<String, String> },
    /// "Delete <what>?" before something that can't be undone; `then` runs on Delete.
    /// Enter and Escape both cancel.
    Delete { what: String, then: Box<super::menu::Action> },
    /// A speech feature was used with no speech model on this PC: where to get one.
    VoiceModel,
    /// Tiephoid is being closed while an export or upload runs.
    StillWorking,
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
pub(crate) fn ago(secs: u64) -> String {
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
    /// No speech model on this PC: says so and where to get one.
    pub fn ask_for_voice_model(&mut self) {
        self.status = super::captions::no_model();
        self.ask = Some(Ask::VoiceModel);
    }

    /// Called once by `main` when the window opens: starts the session marker,
    /// offers to recover a crashed session, and opens a project given on the
    /// command line. (Tests construct the app without this.)
    pub fn start_session(&mut self, project: Option<PathBuf>) {
        // The first start: once Run portable is chosen (finish_first_start).
        if let Some(h) = self.held_start.as_mut() {
            h.1 = project;
            h.2 = true;
            return;
        }
        self.session = true;
        if self.prefs.update_check && !cfg!(test) {
            self.updates.start();
        }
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
        self.sync_training();
        // Off the episode: our working file goes (others stop seeing us on it).
        if let Some(p) = self.team.here_for.take() {
            team::leave(&p, &self.editor.user_name);
        }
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
            Then::Launch(exe) => {
                // The installed copy takes over; this window isn't left open beside it.
                if std::process::Command::new(&exe).spawn().is_ok() {
                    self.end_session();
                    self.quit = true;
                } else {
                    self.status = format!("Couldn't start {}", exe.display());
                }
            }
            Then::New => {
                self.project_activity();
                self.new_project();
            }
            Then::NewWith(files) => {
                self.project_activity();
                self.new_project();
                self.import_paths(&files, None);
                self.ask_library(&files);
            }
            Then::CloseProject => {
                self.project_activity();
                self.close_project();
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
                // A newer save by someone else takes `then` into its question.
                self.after_save = then;
                if self.save_to(&p) {
                    if let Some(t) = self.after_save.take() {
                        self.run_then(t);
                    }
                }
                self.after_save = None;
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

    /// Saves to `p`, unless someone else saved it after we opened / saved it:
    /// then asks first (the pending `after_save` goes with the question).
    pub(super) fn save_to(&mut self, p: &Path) -> bool {
        if self.project_path.as_deref() == Some(p) && self.team.changed_on_disk(p) {
            let then = self.after_save.take();
            let merged = self.try_merge(p);
            self.ask = Some(Ask::Conflict { path: p.to_path_buf(), by: team::last_save(p), then, merged });
            self.status = "Someone else saved this project after you opened it: choose what to keep".into();
            return false;
        }
        self.write_project(p)
    }

    /// Our unsaved work and the other person's newer save in one project text
    /// (checked to open), or why they can't be merged.
    fn try_merge(&self, p: &Path) -> Result<String, String> {
        let base = self.team.base.clone().ok_or("the version you opened isn't known")?;
        let theirs = crate::app::safe_write::read_text_limited(p, crate::app::safe_write::MAX_PROJECT_BYTES).map_err(|e| e.to_string())?;
        let mine = self.editor.project_text(Some(p), true);
        let merged = super::merge::merge(&base, &theirs, &mine)?;
        let mut check = Editor::default();
        check.load_project_text(&merged, Some(p)).map_err(|e| format!("the merged project doesn't open ({e})"))?;
        Ok(merged)
    }

    /// Writes the project to `p` (no questions).
    pub(super) fn write_project(&mut self, p: &Path) -> bool {
        match self.editor.save_project(p) {
            Ok(()) => {
                self.team.mark_disk(Some(p));
                self.sync_user_name();
                team::note_save(p, &self.editor.user_name);
                self.project_path = Some(p.to_path_buf());
                self.mark_saved();
                self.remember_recent(p);
                self.sync_training();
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
                self.team.mark_disk(Some(p));
                self.project_path = Some(p.to_path_buf());
                self.mark_saved();
                self.remember_recent(p);
                self.status = if !rep.missing.is_empty() {
                    let first = file_name(&rep.missing[0]);
                    match rep.missing.len() {
                        1 => format!("Opened {} - media offline: {first} (Media Library: right-click > Find moved files...)", file_name(p)),
                        n => format!("Opened {} - {n} media files offline (first: {first}; Media Library: right-click > Find moved files...)", file_name(p)),
                    }
                } else if rep.relinked > 0 {
                    format!("Opened {} - {} moved media file(s) found next to the project", file_name(p), rep.relinked)
                } else {
                    format!("Opened {}", file_name(p))
                };
            }
            Err(e) => {
                self.prefs.recent.retain(|r| !same_path(r, p));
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
                self.home = None;
                self.engine = None;
                self.team.mark_disk(a.owner.as_deref());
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
        self.team.mark_disk(None);
        self.mark_saved();
        self.status = "New project created".into();
    }

    /// Release the open project/office episode and return to the home screen.
    pub(super) fn close_project(&mut self) {
        if let Some(p) = self.team.here_for.take() {
            team::leave(&p, &self.editor.user_name);
        }
        self.editor = Editor::default();
        self.engine = None;
        self.apply_prefs(true);
        self.sync_user_name();
        self.project_path = None;
        self.team.mark_disk(None);
        self.mark_saved();
        let mut h = super::home::Home::default();
        h.refresh();
        self.home = Some(h);
        self.status = "Project closed".into();
    }

    fn remember_recent(&mut self, p: &Path) {
        let p = canon_path(p);
        self.prefs.recent.retain(|r| !same_path(r, &p));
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

    /// The open project's confirmed lines are its voice-training material: looked at
    /// every two seconds, written only when they changed.
    pub(super) fn training_tick(&mut self) {
        if !self.session || self.train_synced.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.train_synced = Instant::now();
        self.sync_training();
    }

    /// The open project's lines: confirmed, all (with words), and whether it is saved.
    pub(super) fn project_lines(ed: &Editor, project: Option<&Path>) -> (usize, usize, bool) {
        let caps = &ed.captions;
        (super::captions::training_material(caps).len(), caps.iter().filter(|c| !c.text.trim().is_empty()).count(), project.is_some())
    }

    /// The open (saved) project's training list made the same as its confirmed lines.
    pub(super) fn sync_training(&mut self) {
        if !self.session {
            return;
        }
        let (Some(project), Some(dir)) = (self.project_path.clone(), super::voice_train::training_dir()) else { return };
        if let Ok((_, true)) = super::voice_train::sync_project_list(&self.editor, &dir, &project) {
            if let Some(d) = self.prefs_dialog.as_mut() {
                d.train_mins = None;
            }
        }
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
            Ask::VoiceModel => {
                if choice == 0 {
                    self.show_panel(super::panels::PanelId::Transcript);
                    self.status = "Transcript: click the model list to pick a language and a size".into();
                }
            }
            Ask::StillWorking => {
                if choice == 0 {
                    for d in self.export_dialog.iter_mut().chain(self.export_bg.as_deref_mut()) {
                        d.stop_all();
                    }
                    self.guard(Then::Quit);
                }
            }
            Ask::Delete { then, .. } => {
                if choice == 0 {
                    self.apply(*then);
                }
            }
            Ask::Conflict { path, by, then, merged } => {
                self.sync_user_name();
                let who = by.map(|b| b.0).unwrap_or_default();
                // The buttons start with Merge when the saves can be merged.
                let choice = if merged.is_ok() { choice.wrapping_sub(1) } else { choice };
                let done = match choice {
                    // Merge: theirs kept in Backups (just in case), both in one saved and opened.
                    usize::MAX => {
                        let text = merged.unwrap_or_default();
                        let kept = team::keep_theirs(&path, &who);
                        match crate::app::safe_write::write_atomic(&path, text.as_bytes()) {
                            Ok(()) => {
                                let pos = self.editor.program.position;
                                team::note_save(&path, &self.editor.user_name);
                                self.open_path(&path);
                                self.editor.program.position = pos.min(self.editor.duration);
                                let theirs = if who.is_empty() { "the other save".to_string() } else { format!("{who}'s") };
                                self.status = match kept {
                                    Ok(k) => format!("Merged your changes with {theirs} and saved (the other version is kept as {})", file_name(&k)),
                                    Err(_) => format!("Merged your changes with {theirs} and saved"),
                                };
                                self.project_path.as_deref() == Some(path.as_path())
                            }
                            Err(e) => {
                                self.status = format!("Couldn't save the merged project: {e}");
                                false
                            }
                        }
                    }
                    // Keep both: theirs stays the project; yours is saved as a copy (and stays open).
                    0 => {
                        let cp = team::copy_path(&path, &self.editor.user_name);
                        let ok = self.write_project(&cp);
                        if ok {
                            let theirs = if who.is_empty() { "the other save".to_string() } else { format!("{who}'s save") };
                            self.status = format!("Your version is saved as {} ({theirs} stays as it is)", file_name(&cp));
                        }
                        ok
                    }
                    // Replace: theirs copied into Backups first, then yours saved.
                    1 => match team::keep_theirs(&path, &who) {
                        Ok(kept) => {
                            let ok = self.write_project(&path);
                            if ok {
                                self.status = format!("Saved; the other version is kept as {}", file_name(&kept));
                            }
                            ok
                        }
                        Err(e) => {
                            self.status = format!("Not saved: the other version couldn't be kept first ({e})");
                            false
                        }
                    },
                    // Open theirs (your unsaved changes are let go).
                    2 => {
                        self.open_path(&path);
                        false
                    }
                    _ => false,
                };
                if done {
                    if let Some(t) = then {
                        self.run_then(t);
                    }
                }
            }
        }
    }

    /// Working together, every few seconds: our own working file in the
    /// episode's Team folder, who else is on it, and a newer save by someone
    /// else (opened straight away when we have no unsaved changes).
    pub(super) fn team_tick(&mut self) {
        self.sync_user_name();
        let user = self.editor.user_name.clone();
        let project = self.project_path.clone();
        let in_office = project.clone().filter(|p| team::team_dir(p).is_some());
        if self.team.here_for != in_office {
            if let Some(old) = self.team.here_for.take() {
                team::leave(&old, &user);
            }
            if let Some(p) = in_office {
                self.team.part = team::my_take(&p, &user).map(|t| t.part).unwrap_or_default();
                self.team.here_for = Some(p);
                self.team.since = now_secs();
                self.team.last_here = None;
                self.team.others.clear();
            }
        }
        if let Some(p) = self.team.here_for.clone() {
            if self.team.last_here.is_none_or(|t| t.elapsed() >= Duration::from_secs(team::HERE_EVERY)) {
                self.team.last_here = Some(Instant::now());
                let _ = team::here(&p, &user, self.team.since, &self.team.part);
            }
        }
        let Some(p) = project else { return };
        if self.team.last_check.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.team.last_check = Some(Instant::now());
        self.editor.team_notes = if self.team.here_for.is_some() { team::notes(&p).into_iter().filter(|n| n.done.is_none() && n.re.is_none()).filter_map(|n| Some((n.t?, n.name, n.text))).collect() } else { Vec::new() };
        if self.team.here_for.is_some() {
            let now = team::others(&p, &user);
            let new: Vec<team::Worker> = now.iter().filter(|w| !self.team.others.iter().any(|o| o.name == w.name)).cloned().collect();
            if !new.is_empty() {
                let verb = if new.len() == 1 { "is" } else { "are" };
                self.status = format!("{} {verb} working on this episode too: saves never overwrite each other's", team::names(&new));
            }
            self.team.others = now;
        }
        // Not while a dialog is open, nor during playback (it would stop it): later.
        let busy = self.ask.is_some() || self.home.is_some() || self.browser.is_some() || self.editor.program.playing || self.editor.source.playing;
        if !busy && self.team.changed_cheap(&p) {
            let who = team::last_save(&p).map(|b| b.0).filter(|n| *n != user).unwrap_or_else(|| "Someone".into());
            if !self.is_dirty(true) {
                let pos = self.editor.program.position;
                self.open_path(&p);
                if self.project_path.as_deref() == Some(p.as_path()) {
                    self.editor.program.position = pos.min(self.editor.duration);
                    self.status = format!("{who} saved a newer version of this project: it is open now");
                }
            } else if !self.team.newer_told {
                self.team.newer_told = true;
                self.status = match self.try_merge(&p) {
                    Ok(_) => format!("{who} saved this project after you opened it: you changed different things, so saving can merge both"),
                    Err(why) => format!("{who} saved this project after you opened it ({why}): saving will ask what to keep"),
                };
            }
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

/// One form of a path for comparing: canonical (8.3 names resolved, no verbatim prefix).
/// For a path that's gone (deleted, renamed away, its folder renamed too): the nearest
/// folder above it that still exists, canonical, with the rest of the path after it.
pub(crate) fn canon_path(p: &Path) -> PathBuf {
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    let mut at = p;
    loop {
        if let Ok(c) = std::fs::canonicalize(at) {
            let mut out = strip_verbatim(c);
            for n in rest.iter().rev() {
                out.push(n);
            }
            return out;
        }
        match (at.parent(), at.file_name()) {
            (Some(d), Some(n)) if !d.as_os_str().is_empty() => {
                rest.push(n);
                at = d;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// Whether two paths name the same file, whatever form each came in (short or long
/// names, verbatim prefix, letter case on Windows).
pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let (a, b) = (canon_path(a), canon_path(b));
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Title, message lines and buttons of a question.
fn ask_text(ask: &Ask, title: &str) -> (String, Vec<String>, Vec<&'static str>) {
    match ask {
        Ask::SaveChanges(then) => {
            let what = match then {
                Then::Quit => "before closing",
                Then::New | Then::NewWith(_) => "before starting a new project",
                Then::CloseProject => "before closing the project",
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
        Ask::Conflict { path, by, merged, .. } => {
            let first = match by {
                Some((who, at)) => format!("{who} saved {} {}, after you opened it.", file_name(path), ago(*at)),
                None => format!("{} was saved again after you opened it (by someone else, or another Tiephoid window).", file_name(path)),
            };
            let mut lines = vec![first];
            let mut buttons = vec!["Keep both", "Replace", "Open theirs", "Cancel"];
            match merged {
                Ok(_) => {
                    lines.push("Merge: your changes and theirs together (you changed different things).".into());
                    buttons.insert(0, "Merge");
                }
                Err(why) => lines.push(format!("They can't be merged: {why}.")),
            }
            lines.push("Keep both: yours is saved as a copy, theirs stays as it is.".into());
            lines.push("Replace: theirs is kept in Backups first. Open theirs: your changes are let go.".into());
            ("Someone else saved this".into(), lines, buttons)
        }
        Ask::VoiceModel => (
            "A speech model is needed".into(),
            vec![
                "Captions from speech are an optional extra: no speech model comes with the program.".into(),
                "In the Transcript panel, click the model list and pick your language and a size.".into(),
                "The model is downloaded once and kept on this PC. Your sound is never sent anywhere.".into(),
            ],
            vec!["Open Transcript", "Close"],
        ),
        Ask::StillWorking => (
            "Still working".into(),
            vec!["An export or upload isn't finished yet.".into(), "Closing now stops it: the unfinished file is deleted, and nothing half sent appears online.".into()],
            vec!["Close anyway", "Keep going"],
        ),
        Ask::Delete { what, .. } => {
            let mut head = format!("Delete {what}?");
            if let Some(c) = head.get(..1) {
                head = c.to_uppercase() + &head[1..];
            }
            (head, vec!["This can't be undone.".into()], vec!["Delete", "Cancel"])
        }
    }
}

/// Draw the question; returns the clicked button (Enter = first, Escape = last).
pub fn draw_ask(ui: &mut Ui, ask: &Ask, title: &str) -> Option<usize> {
    let th = ui.th;
    let s = ui.s();
    let (head, lines, buttons) = ask_text(ask, title);
    // A deletion (or stopping work): the last button is the highlighted (Enter) one, never the first.
    let safe = if matches!(ask, Ask::Delete { .. } | Ask::StillWorking) { buttons.len() - 1 } else { 0 };
    let full = ui.c.bounds();
    ui.c.fill_rect(full, with_alpha(0, 140));
    let rh = ui.m.row_h;
    let bw = 104 * s;
    let text_w = lines.iter().map(|l| ui.measure(l)).max().unwrap_or(0);
    let w = (text_w + 48 * s).max(buttons.len() as i32 * (bw + 8 * s) + 40 * s).max(font::measure(&head, 2 * s) + 84 * s).min(full.w - 20 * s);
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
        let clicked = if i == safe { ui.accent_button(id_n("ask-btn", i), r, label) } else { ui.button(id_n("ask-btn", i), r, label) };
        if clicked {
            out = Some(i);
        }
        x -= 8 * s;
    }
    // The x: the same as Esc (Cancel / not now; it never discards anything).
    if ui.box_close(id("ask-x"), b) {
        out = Some(buttons.len() - 1);
    }
    ui.c.pop_clip();
    for (k, _) in &ui.inp.keys {
        match k {
            Key::Enter => out = Some(safe),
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
    if ui.button(id("list-close"), close_r, "Close") | ui.box_close(id("list-x"), b) {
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
    fn paths_match_in_any_form() {
        let dir = std::env::temp_dir().join(format!("tiephoid-samepath-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("a.tieproj");
        std::fs::write(&file, "x").unwrap();
        // A detour through "sub\.." is a different spelling of the same file.
        let other = dir.join("sub").join("..").join("a.tieproj");
        assert!(same_path(&file, &other));
        assert!(same_path(&canon_path(&file), &other));
        // A file that's gone still matches through its folder.
        let gone = dir.join("gone.tieproj");
        assert!(same_path(&canon_path(&gone), &dir.join("sub").join("..").join("gone.tieproj")));
        assert!(!same_path(&file, &gone));
        // A file whose folder was renamed away too (an episode renamed from Home).
        let moved = dir.join("old folder").join("e.tieproj");
        assert!(same_path(&canon_path(&moved), &dir.join("sub").join("..").join("old folder").join("e.tieproj")));
        assert_eq!(canon_path(&moved), canon_path(&dir).join("old folder").join("e.tieproj"));
        if cfg!(windows) {
            let upper = PathBuf::from(file.to_string_lossy().to_uppercase());
            assert!(same_path(&file, &upper));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ages() {
        assert_eq!(ago(now_secs()), "just now");
        assert_eq!(ago(now_secs() - 600), "10 min ago");
    }

    #[test]
    fn close_project_asks_to_save_with_clear_wording() {
        let (_t, lines, btns) = ask_text(&Ask::SaveChanges(Then::CloseProject), "Demo.tieproj");
        assert!(lines[0].contains("before closing the project"), "{:?}", lines);
        assert_eq!(btns, vec!["Save", "Don't Save", "Cancel"]);
    }
}
