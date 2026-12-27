// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Built-in file browser: File > Import Media, Open Project and Save
//! Project As. Cross-platform and dependency-free (no native dialogs).
//!
//! A sidebar gives quick access to the user's folders (Home, Desktop,
//! Documents, Downloads, Music, Pictures, Videos - from the OS), recently
//! used folders and the drives. Typing while the file list has the keyboard
//! jumps to the first matching name (in Save, the name box has it until the
//! list is clicked).

use super::editor::project::EXTENSION;
use crate::gfx::{font, with_alpha, Rect};
use crate::media::is_media_file;
use crate::platform::Key;
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Icon, Ui};
use std::path::{Path, PathBuf};
use std::time::Instant;

struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
}

pub enum BrowserResult {
    None,
    Cancel,
    Import(Vec<PathBuf>),
    Open(PathBuf),
    Save(PathBuf),
}

/// What the browser is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseMode {
    /// Media files, several at once.
    Import,
    /// One project file.
    Open,
    /// A project file name to write (typed, or picked to replace).
    Save,
}

pub fn is_project(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Characters Windows does not allow in file names (also refused on Linux,
/// so projects can move between the two).
const BAD_CHARS: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// Which part of the window gets typed keys.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Name,
    List,
}

pub struct FileBrowser {
    pub mode: BrowseMode,
    /// `None` = list of drives (Windows) / filesystem root.
    pub dir: Option<PathBuf>,
    /// Save mode: the file name box.
    pub name: TextField,
    focus: Focus,
    /// Type-to-find: letters typed in the list, and when the last one came.
    find: String,
    find_at: Option<Instant>,
    entries: Vec<Entry>,
    selected: Vec<usize>,
    scroll: i32,
    /// Bring the selection into view on the next draw.
    reveal: bool,
    last_click: Option<(usize, Instant)>,
    error: Option<String>,
    /// New folder: the name being typed, and why the last one could not be made.
    new_folder: Option<(TextField, String)>,
    /// Quick access: the OS user folders, and recently used folders.
    places: Vec<(String, PathBuf)>,
    pub recent: Vec<PathBuf>,
    /// Save mode: the file type written ("tieproj" projects, "mp4" exports).
    /// Open mode: the type picked ("png" pictures, "sound" sound files,
    /// "srt" captions, "cube" colour tables; else projects).
    pub save_ext: &'static str,
    /// Opened for the Title designer: shown in its window when it has one.
    pub for_designer: bool,
    /// Adding files to a library (not importing them into the project).
    pub for_library: Option<super::libstore::Scope>,
    /// Finding moved media files (the folder of the file picked is searched).
    pub for_relink: bool,
    /// Picking for Preferences (0 the recording, 1 its transcription, 2 the offices folder).
    pub for_training: Option<u8>,
}

fn human_size(b: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{b} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn drives() -> Vec<PathBuf> {
    if cfg!(windows) {
        (b'A'..=b'Z').map(|c| PathBuf::from(format!("{}:\\", c as char))).filter(|p| p.exists()).collect()
    } else {
        vec![PathBuf::from("/")]
    }
}

impl FileBrowser {
    pub fn new(dir: PathBuf) -> Self {
        Self::with_mode(dir, BrowseMode::Import, "")
    }

    /// A browser for `mode`; `name` is the suggested file name (Save).
    pub fn with_mode(dir: PathBuf, mode: BrowseMode, name: &str) -> Self {
        let places: Vec<(String, PathBuf)> = crate::platform::user_folders().into_iter().map(|(l, p)| (l.to_string(), p)).collect();
        let dir = if dir.is_dir() {
            dir
        } else {
            places.iter().find(|(l, _)| l == "Documents").map(|(_, p)| p.clone()).or_else(|| std::env::current_dir().ok()).unwrap_or(dir)
        };
        let mut b = FileBrowser {
            mode,
            dir: Some(dir),
            name: {
                let mut f = TextField::default();
                f.set(name);
                f
            },
            focus: if mode == BrowseMode::Save { Focus::Name } else { Focus::List },
            find: String::new(),
            find_at: None,
            entries: Vec::new(),
            selected: Vec::new(),
            scroll: 0,
            reveal: false,
            last_click: None,
            error: None,
            new_folder: None,
            places,
            recent: Vec::new(),
            save_ext: EXTENSION,
            for_designer: false,
            for_library: None,
            for_relink: false,
            for_training: None,
        };
        b.load();
        b
    }

    /// Choosing where an export goes: an .mp4 name in a folder.
    pub fn export_target(path: &Path) -> Self {
        let dir = path.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Tiephoid".into());
        let mut b = Self::with_mode(dir, BrowseMode::Save, &stem);
        b.save_ext = "mp4";
        b.load();
        b
    }

    /// The file has the type this Save writes.
    fn is_target(&self, p: &Path) -> bool {
        // "media": any recording Tiephoid reads (sound or video).
        if self.save_ext == "media" {
            return crate::media::is_media_file(p);
        }
        // "png" also takes JPEG pictures (the Title designer's picture layers).
        p.extension().is_some_and(|e| {
            e.eq_ignore_ascii_case(self.save_ext)
                || (self.save_ext == "png" && (e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg")))
                // "sound": any sound file Tiephoid plays.
                || (self.save_ext == "sound" && super::sounds::EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
                // Caption import also takes WebVTT (saving stays .srt).
                || (self.save_ext == "srt" && self.mode == BrowseMode::Open && e.eq_ignore_ascii_case("vtt"))
        })
    }

    /// Saving a file of type `ext` (e.g. captions as .srt), name from `path`.
    pub fn save_with_ext(path: &Path, ext: &'static str) -> Self {
        let mut b = Self::export_target(path);
        b.save_ext = ext;
        b.load();
        b
    }

    /// Opening a file of type `ext` (e.g. captions .srt) instead of a project.
    pub fn open_with_ext(dir: PathBuf, ext: &'static str) -> Self {
        let mut b = Self::with_mode(dir, BrowseMode::Open, "");
        b.save_ext = ext;
        b.load();
        b
    }

    /// Choosing an export file (not a project).
    pub fn is_export(&self) -> bool {
        self.mode == BrowseMode::Save && self.save_ext != EXTENSION
    }

    fn wants(&self, p: &Path) -> bool {
        match self.mode {
            BrowseMode::Import => is_media_file(p),
            BrowseMode::Open if self.save_ext != EXTENSION => self.is_target(p),
            BrowseMode::Open => is_project(p),
            BrowseMode::Save => self.is_target(p),
        }
    }

    /// The full path the typed name saves to (".tieproj" added), or why not.
    pub fn save_target(&self) -> Result<PathBuf, String> {
        let name = self.name.text.trim();
        if name.is_empty() {
            return Err("Type a file name".into());
        }
        if let Some(c) = name.chars().find(|c| BAD_CHARS.contains(c) || c.is_control()) {
            return Err(format!("A file name can't contain {c}"));
        }
        let dir = self.dir.clone().ok_or("Choose a folder first")?;
        let file = if self.is_target(Path::new(name)) { name.to_string() } else { format!("{name}.{}", self.save_ext) };
        Ok(dir.join(file))
    }

    /// Typing into the name box (selection, word steps, Ctrl+A).
    fn edit_name(&mut self, ui: &Ui) {
        self.name.focused = true;
        self.name.edit(ui.inp, 200);
    }

    /// Keys while the list has the keyboard: type-to-find, arrows, Backspace = up.
    /// Returns an entry to open (Enter).
    fn list_keys(&mut self, ui: &Ui) -> Option<usize> {
        let mut open = None;
        for (k, m) in &ui.inp.keys {
            let cur = self.selected.last().copied();
            let n = self.entries.len();
            match k {
                Key::Down if n > 0 => {
                    let i = cur.map_or(0, |c| (c + 1).min(n - 1));
                    self.select_one(i);
                }
                Key::Up if n > 0 => {
                    let i = cur.map_or(0, |c| c.saturating_sub(1));
                    self.select_one(i);
                }
                Key::Home if n > 0 && !m.ctrl => self.select_one(0),
                Key::End if n > 0 => self.select_one(n - 1),
                Key::Enter => open = cur,
                Key::Backspace => {
                    self.up();
                    return None;
                }
                _ => {}
            }
        }
        // Type to find (as Windows does): letters typed within a second of each other build a
        // name and the first match is selected (and stays while it still matches);
        // the same letter again and again steps through the names starting with it.
        for c in ui.inp.text.chars().filter(|c| !c.is_control()) {
            // One second after the last key, typing starts a new search.
            let fresh = self.find_at.is_some_and(|t| t.elapsed().as_millis() < 1000);
            if !fresh {
                self.find.clear();
            }
            self.find.extend(c.to_lowercase());
            self.find_at = Some(Instant::now());
            let n = self.entries.len();
            if n == 0 {
                continue;
            }
            let cur = self.selected.last().copied();
            let first = self.find.chars().next().unwrap_or(c);
            let repeated = self.find.chars().all(|x| x == first);
            let lower = |i: usize| self.entries[i].name.to_lowercase();
            let hit = if repeated {
                // "b", "bb", "bbb": the next name starting with b (wrapping round).
                let start = cur.map_or(0, |c| c + 1);
                let f = first.to_string();
                (0..n).map(|k| (start + k) % n).find(|&i| lower(i).starts_with(&f))
            } else {
                // "bol...": stay on the current name while it matches, else the first that does.
                let start = cur.unwrap_or(0);
                (0..n).map(|k| (start + k) % n).find(|&i| lower(i).starts_with(&self.find))
            };
            if let Some(i) = hit {
                self.select_one(i);
            }
        }
        open
    }

    fn select_one(&mut self, i: usize) {
        self.selected = vec![i];
        self.reveal = true;
        if self.mode == BrowseMode::Save && !self.entries[i].is_dir {
            let stem = self.entries[i].path.file_stem().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            self.name.set(&stem);
        }
    }

    fn load(&mut self) {
        self.entries.clear();
        self.selected.clear();
        self.scroll = 0;
        self.error = None;
        self.find.clear();
        let Some(dir) = self.dir.clone() else {
            for p in drives() {
                let name = p.to_string_lossy().trim_end_matches('\\').to_string();
                self.entries.push(Entry { name, path: p, is_dir: true, size: 0 });
            }
            return;
        };
        match std::fs::read_dir(&dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') || name.starts_with('$') {
                        continue;
                    }
                    let Ok(md) = e.metadata() else { continue };
                    let path = e.path();
                    if md.is_dir() {
                        self.entries.push(Entry { name, path, is_dir: true, size: 0 });
                    } else if self.wants(&path) {
                        self.entries.push(Entry { name, path, is_dir: false, size: md.len() });
                    }
                }
                self.entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            }
            Err(e) => self.error = Some(format!("Cannot open folder: {e}")),
        }
    }

    /// Esc while a new folder is being named ends only that. False: nothing to end.
    pub fn stop_naming(&mut self) -> bool {
        self.new_folder.take().is_some()
    }

    /// Makes the folder `name` in the one open and goes into it, or says why not.
    fn make_folder(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Type a name for the folder".into());
        }
        if let Some(c) = name.chars().find(|c| BAD_CHARS.contains(c) || c.is_control()) {
            return Err(format!("A folder name can't contain {c}"));
        }
        // Windows keeps some names for itself, and drops a dot at the end.
        let stem = name.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
        let port = (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.ends_with(|c: char| c.is_ascii_digit());
        if port || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) {
            return Err(format!("Windows keeps the name {name} for itself"));
        }
        if name.starts_with(['.', '$']) || name.ends_with('.') {
            return Err("A folder name can't start with . or $, or end with .".into());
        }
        let p = self.dir.clone().ok_or("Open a drive or folder first")?.join(name);
        if p.exists() {
            return Err(format!("There is already a {name} here"));
        }
        std::fs::create_dir(&p).map_err(|e| format!("Could not make the folder: {e}"))?;
        self.open_dir(p);
        Ok(())
    }

    /// The row a new folder is named in, at the top of `r`; the rest is the list's.
    fn new_folder_row(&mut self, ui: &mut Ui, r: Rect) -> Rect {
        let Some((mut field, mut why)) = self.new_folder.take() else { return r };
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let (row, rest) = r.take_top(if why.is_empty() { rh + 6 * s } else { 2 * rh });
        let cw = ui.measure("Cancel") + 20 * s;
        let mw = ui.measure("Create") + 20 * s;
        let can = Rect::new(row.right() - cw, row.y, cw, rh);
        let make = Rect::new(can.x - 6 * s - mw, row.y, mw, rh);
        field.focused = true;
        let ev = field.ui(ui, Rect::new(row.x, row.y, (make.x - 6 * s - row.x).max(40 * s), rh), "Name of the new folder");
        if ev.changed {
            why.clear();
        }
        let made = ui.accent_button(id("fb-mk"), make, "Create") || ev.enter;
        if ui.button(id("fb-mk-x"), can, "Cancel") {
            return rest;
        }
        if made {
            match self.make_folder(&field.text) {
                Ok(()) => return rest,
                Err(e) => why = e,
            }
        }
        if !why.is_empty() {
            ui.text_left(Rect::new(row.x + 4 * s, row.y + rh, row.w - 4 * s, rh - 2 * s), &why, th.caution_text);
        }
        self.new_folder = Some((field, why));
        rest
    }

    fn open_dir(&mut self, p: PathBuf) {
        self.dir = Some(p);
        self.load();
    }

    fn up(&mut self) {
        let parent = self.dir.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        match parent {
            Some(p) => self.open_dir(p),
            None if cfg!(windows) => {
                self.dir = None;
                self.load();
            }
            None => {}
        }
    }

    /// Quick access sidebar; returns a folder to go to.
    fn sidebar(&mut self, ui: &mut Ui, r: Rect) -> Option<PathBuf> {
        let th = ui.th;
        let s = ui.s();
        ui.c.fill_rect(r, th.panel);
        ui.c.push_clip(r);
        let rh = 20 * s;
        let mut y = r.y + 4 * s;
        let mut go = None;
        let cur = self.dir.clone();
        let section = |ui: &mut Ui, y: &mut i32, title: &str| {
            ui.text_left(Rect::new(r.x + 8 * s, *y, r.w - 12 * s, rh), title, th.text_faint);
            *y += rh;
        };
        let row = |ui: &mut Ui, y: &mut i32, key: usize, label: &str, path: &Path, icon: Icon| {
            let rr = Rect::new(r.x + 2 * s, *y, r.w - 4 * s, rh);
            let b = ui.press(id_n("fb-place", key), rr);
            let here = cur.as_deref() == Some(path);
            if here {
                ui.c.fill_round_rect(rr, 3 * s, with_alpha(th.accent, 80));
            } else if b.hovered {
                ui.c.fill_round_rect(rr, 3 * s, th.tab_hover);
            }
            ui.icon(Rect::new(rr.x + 4 * s, rr.y, rh, rh).shrink(4 * s), icon, if here { th.text } else { th.text_dim });
            ui.text_left(Rect::new(rr.x + rh + 6 * s, rr.y, rr.w - rh - 8 * s, rh), label, if here { th.text } else { th.text_dim });
            *y += rh;
            if b.clicked {
                return Some(path.to_path_buf());
            }
            None
        };
        section(ui, &mut y, "Places");
        let places = self.places.clone();
        for (i, (label, p)) in places.iter().enumerate() {
            if let Some(g) = row(ui, &mut y, i, label, p, Icon::Folder) {
                go = Some(g);
            }
        }
        let recent: Vec<PathBuf> = self.recent.iter().filter(|p| p.is_dir()).take(6).cloned().collect();
        if !recent.is_empty() {
            y += 6 * s;
            section(ui, &mut y, "Recent folders");
            for (i, p) in recent.iter().enumerate() {
                let label = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                if let Some(g) = row(ui, &mut y, 100 + i, &label, p, Icon::Folder) {
                    go = Some(g);
                }
            }
        }
        y += 6 * s;
        section(ui, &mut y, if cfg!(windows) { "This PC" } else { "Computer" });
        for (i, d) in drives().iter().enumerate() {
            let label = d.to_string_lossy().trim_end_matches('\\').to_string();
            if let Some(g) = row(ui, &mut y, 200 + i, &label, d, Icon::Folder) {
                go = Some(g);
            }
        }
        ui.c.pop_clip();
        go
    }

    pub fn draw(&mut self, ui: &mut Ui) -> BrowserResult {
        let th = ui.th;
        let s = ui.s();
        let full = ui.c.bounds();
        ui.c.fill_rect(full, with_alpha(0, 140));
        let w = (860 * s).min(full.w - 40 * s);
        let h = (540 * s).min(full.h - 40 * s);
        let b = full.center_sized(w, h);
        ui.popup_box(b);
        ui.c.push_clip(b);

        let pad = 14 * s;
        let inner = b.shrink_xy(pad, pad);
        let (title, rest) = inner.take_top(font::line_height(2 * s) + 8 * s);
        let title_txt = match self.mode {
            BrowseMode::Import => "Import Media",
            BrowseMode::Open if self.save_ext == "folder" => "Pick a Folder",
            BrowseMode::Open if self.save_ext == "media" => "Pick a Recording",
            BrowseMode::Open if self.save_ext == "srt" && self.for_training.is_some() => "Pick its Transcription",
            BrowseMode::Open if self.save_ext == "srt" => "Import Captions",
            BrowseMode::Open if self.save_ext == "png" => "Add a Picture",
            BrowseMode::Open if self.save_ext == "sound" => "Add a Sound",
            BrowseMode::Open if self.save_ext == "cube" => "Open a Colour Table",
            BrowseMode::Open if self.save_ext == "bin" => "Use a Whisper Model",
            BrowseMode::Open => "Open Project",
            BrowseMode::Save if self.save_ext == "srt" => "Export Captions",
            BrowseMode::Save if self.save_ext == "png" => "Export Still",
            BrowseMode::Save if self.is_export() => "Export To",
            BrowseMode::Save => "Save Project As",
        };
        ui.c.text(title.x, title.y + 2 * s, title_txt, 2 * s, th.text);
        let (x_closed, _) = ui.title_close(id("fb-x"), title);

        // Path bar
        let rh = 24 * s;
        let (bar, rest) = rest.take_top(rh + 8 * s);
        let up_r = Rect::new(bar.x, bar.y, 60 * s, rh);
        let mut result = BrowserResult::None;
        if ui.button(id("fb-up"), up_r, "Up") {
            self.up();
        }
        // (Not among the drives: a folder needs one to be in.)
        let nw = if self.dir.is_some() { ui.measure("New folder") + 20 * s } else { -8 * s };
        let new_r = Rect::new(bar.right() - nw, bar.y, nw, rh);
        let naming = self.new_folder.is_some();
        if self.dir.is_some() {
            if ui.button(id("fb-new"), new_r, "New folder") {
                self.new_folder = if naming { None } else { Some(Default::default()) };
            }
            ui.tip(new_r, "Make a new folder in this one and go into it");
        }
        let path_r = Rect::new(up_r.right() + 8 * s, bar.y, new_r.x - up_r.right() - 16 * s, rh);
        ui.c.fill_round_rect(path_r, 3 * s, th.panel_alt);
        let path_txt = match &self.dir {
            Some(d) => d.display().to_string(),
            None => "Computer".into(),
        };
        let max_chars = ((path_r.w - 16 * s) / font::advance(s)).max(4) as usize;
        let shown = if path_txt.chars().count() > max_chars {
            let tail: String = path_txt.chars().rev().take(max_chars - 2).collect::<Vec<_>>().into_iter().rev().collect();
            format!("..{tail}")
        } else {
            path_txt
        };
        ui.text_left(path_r.shrink_xy(8 * s, 0), &shown, th.text);

        // Footer (Save adds the file name row above the buttons).
        let save = self.mode == BrowseMode::Save;
        let footer_h = if save { 2 * rh + 20 * s } else { rh + 12 * s };
        let (footer, middle) = rest.take_bottom(footer_h);
        let bw = 96 * s;
        let imp_r = Rect::new(footer.right() - bw, footer.bottom() - rh, bw, rh);
        let can_r = Rect::new(imp_r.x - bw - 8 * s, imp_r.y, bw, rh);
        let hint_r = Rect::new(footer.x, imp_r.y, can_r.x - footer.x - 8 * s, rh);

        // Sidebar + list
        let side_w = (170 * s).min(middle.w / 3);
        let (side, list_area) = middle.take_left(side_w);
        let list = Rect::new(list_area.x + 8 * s, list_area.y, list_area.w - 8 * s, list_area.h - 8 * s);
        let list = self.new_folder_row(ui, list);
        if let Some(p) = self.sidebar(ui, Rect::new(side.x, side.y, side.w, side.h - 8 * s)) {
            self.open_dir(p);
            self.focus = Focus::List;
        }

        // Keyboard: the list or the name box.
        let mut key_open = None;
        if naming || self.new_folder.is_some() {
            // The new folder's name has it.
        } else if self.focus == Focus::List || !save {
            key_open = self.list_keys(ui);
        } else {
            self.edit_name(ui);
        }
        let enter = !naming && ui.inp.keys.iter().any(|(k, _)| *k == Key::Enter);

        // Import takes folders too (everything inside them); the others want files.
        let import = self.mode == BrowseMode::Import;
        let files: Vec<PathBuf> = self.selected.iter().filter_map(|i| self.entries.get(*i)).filter(|e| import || !e.is_dir).map(|e| e.path.clone()).collect();
        if ui.button(id("fb-cancel"), can_r, "Cancel") || x_closed {
            result = BrowserResult::Cancel;
        }
        match self.mode {
            BrowseMode::Import => {
                let label = if files.len() > 1 { format!("Import {}", files.len()) } else { "Import".into() };
                if ui.accent_button(id("fb-import"), imp_r, &label) && !files.is_empty() {
                    result = BrowserResult::Import(files.clone());
                }
                ui.text_left(hint_r, "Files or whole folders  -  Ctrl+click for several  -  type to find", th.text_faint);
            }
            BrowseMode::Open if self.save_ext == "folder" => {
                // The folder picked in the list, else the one open.
                let picked = self.selected.iter().filter_map(|i| self.entries.get(*i)).find(|e| e.is_dir).map(|e| e.path.clone()).or_else(|| self.dir.clone());
                let label = if picked.is_some() { "Use this folder" } else { "Pick a folder" };
                let r = Rect::new(imp_r.right() - (ui.measure(label) + 24 * s).max(imp_r.w), imp_r.y, (ui.measure(label) + 24 * s).max(imp_r.w), imp_r.h);
                if ui.accent_button(id("fb-import"), r, label) {
                    if let Some(p) = picked.clone() {
                        result = BrowserResult::Open(p);
                    }
                }
                let hint = match &picked {
                    Some(p) => format!("Uses {}  -  double-click a folder to go into it", p.display()),
                    None => "Open a drive, then pick a folder".into(),
                };
                ui.text_left(Rect::new(hint_r.x, hint_r.y, (r.x - hint_r.x - 8 * s).max(0), hint_r.h), &hint, th.text_faint);
            }
            BrowseMode::Open => {
                if ui.accent_button(id("fb-import"), imp_r, "Open") && files.len() == 1 {
                    result = BrowserResult::Open(files[0].clone());
                }
                let hint = match self.save_ext {
                    "srt" => "Captions (.srt, .vtt)  -  type to find",
                    "media" => "Recordings (sound or video)  -  type to find",
                    "png" => "Pictures (.png, .jpg)  -  double-click one to add it  -  type to find",
                    "sound" => "Sounds (.wav, .mp3, .flac, .aiff, .m4a...)  -  double-click one to add it",
                    "cube" => "Colour tables (.cube)  -  type to find",
                    "bin" => "Whisper models (ggml .bin, e.g. ggml-large-v3-turbo-q5_0.bin)  -  type to find",
                    _ => "Tiephoid projects (.tieproj)  -  type to find",
                };
                ui.text_left(hint_r, hint, th.text_faint);
            }
            BrowseMode::Save => {
                let target = self.save_target();
                let exists = target.as_ref().is_ok_and(|p| p.exists());
                // File name field.
                let name_lbl = "File name";
                let lw = ui.measure(name_lbl) + 10 * s;
                let fr = Rect::new(footer.x + lw, footer.y + 6 * s, footer.w - lw, rh);
                if ui.inp.pressed[0] && fr.contains(ui.inp.mx, ui.inp.my) {
                    self.focus = Focus::Name;
                }
                let focused = self.focus == Focus::Name && self.new_folder.is_none();
                ui.text_left(Rect::new(footer.x, fr.y, lw, rh), name_lbl, th.text_dim);
                ui.c.fill_round_rect(fr, 3 * s, th.panel_alt);
                if focused || !crate::ui::FLAT {
                    ui.c.stroke_rect(fr, 1, if focused { th.accent } else { th.border });
                }
                let tr = fr.shrink_xy(8 * s, 0);
                self.name.focused = focused;
                self.name.mouse(ui, tr);
                let ext = if self.is_target(Path::new(self.name.text.trim())) { String::new() } else { format!(".{}", self.save_ext) };
                self.name.draw_text(ui, tr, "", &ext);
                let label = if exists { "Replace" } else if self.is_export() { "Choose" } else { "Save" };
                let clicked = ui.accent_button(id("fb-import"), imp_r, label);
                let (msg, col) = match &target {
                    Err(e) => (e.clone(), th.text_faint),
                    Ok(_) if exists => ("A file with this name is here - it will be replaced".to_string(), th.meter_mid),
                    Ok(p) => (format!("Saves to {}", p.display()), th.text_faint),
                };
                ui.text_left(hint_r, &msg, col);
                // Enter in the name box saves; in the list it opens folders / picks a file.
                let enter_saves = enter && focused;
                if clicked || enter_saves {
                    if let Ok(p) = target {
                        result = BrowserResult::Save(p);
                    }
                }
            }
        }

        // List
        ui.c.fill_rect(list, th.panel_alt);
        if self.focus == Focus::List && save {
            ui.c.stroke_rect(list, 1, with_alpha(th.accent, 160));
        }
        if ui.inp.pressed[0] && list.contains(ui.inp.mx, ui.inp.my) {
            self.focus = Focus::List;
        }
        let row_h = 22 * s;
        let content_h = self.entries.len() as i32 * row_h;
        if self.reveal {
            if let Some(&i) = self.selected.last() {
                let top = i as i32 * row_h;
                if top < self.scroll {
                    self.scroll = top;
                } else if top + row_h > self.scroll + list.h {
                    self.scroll = top + row_h - list.h;
                }
            }
            self.reveal = false;
        }
        let list = ui.vscroll(id("fb-bar"), list, &mut self.scroll, content_h, row_h * 3);
        ui.c.push_clip(list);
        if let Some(e) = &self.error {
            ui.text_center(list, e, th.text_dim);
        } else if self.entries.is_empty() {
            let empty = match (self.mode, self.save_ext) {
                (BrowseMode::Import, _) => "No folders or media files here",
                (BrowseMode::Open, "png") => "No folders or pictures here",
                (BrowseMode::Open, "sound") => "No folders or sound files here",
                (BrowseMode::Open, "srt") => "No folders or caption files here",
                (BrowseMode::Open, "media") => "No folders or recordings here",
                (BrowseMode::Open, "cube") => "No folders or colour tables here",
                (BrowseMode::Open, "bin") => "No folders or Whisper model files here",
                _ if self.is_export() => "No folders or MP4 files here",
                _ => "No folders or projects here",
            };
            ui.text_center(list, empty, th.text_faint);
        }
        let mut open = key_open;
        let first = (self.scroll / row_h).max(0) as usize;
        let last = ((self.scroll + list.h) / row_h + 1) as usize;
        for i in first..last.min(self.entries.len()) {
            let r = Rect::new(list.x, list.y + i as i32 * row_h - self.scroll, list.w, row_h);
            let sel = self.selected.contains(&i);
            let btn = ui.press(id_n("fb-row", i), r);
            if sel {
                ui.c.fill_rect(r, with_alpha(th.accent, 90));
            } else if btn.hovered {
                ui.c.fill_rect(r, th.tab_hover);
            }
            let e = &self.entries[i];
            let ir = Rect::new(r.x + 6 * s, r.y, row_h, row_h).shrink(4 * s);
            let file_icon = if self.mode == BrowseMode::Import { Icon::Film } else { Icon::Check };
            ui.icon(ir, if e.is_dir { Icon::Folder } else { file_icon }, if e.is_dir { th.text_dim } else { th.accent_hover });
            let size_txt = if e.is_dir { String::new() } else { human_size(e.size) };
            let sw = ui.measure(&size_txt);
            ui.text_left(Rect::new(ir.right() + 8 * s, r.y, r.w - sw - row_h - 30 * s, r.h), &e.name, th.text);
            if !size_txt.is_empty() {
                ui.text_right(Rect::new(r.x, r.y, r.w - 10 * s, r.h), &size_txt, th.text_dim);
            }
            if btn.clicked {
                let now = Instant::now();
                let double = matches!(self.last_click, Some((j, t)) if j == i && now.duration_since(t).as_millis() < 450);
                self.last_click = Some((i, now));
                if double {
                    open = Some(i);
                } else if ui.inp.mods.ctrl && self.mode == BrowseMode::Import {
                    if sel {
                        self.selected.retain(|x| *x != i);
                    } else {
                        self.selected.push(i);
                    }
                } else {
                    self.select_one(i);
                    self.reveal = false;
                }
            }
        }
        ui.c.pop_clip();
        ui.c.pop_clip();

        if let Some(i) = open.filter(|&i| i < self.entries.len()) {
            let e = &self.entries[i];
            if e.is_dir {
                let p = e.path.clone();
                self.open_dir(p);
            } else {
                result = match self.mode {
                    BrowseMode::Import => BrowserResult::Import(vec![e.path.clone()]),
                    BrowseMode::Open => BrowserResult::Open(e.path.clone()),
                    BrowseMode::Save => BrowserResult::Save(e.path.clone()),
                };
            }
        }
        if ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my) {
            result = BrowserResult::Cancel;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_names() {
        let e = FileBrowser::export_target(&std::env::temp_dir().join("clip_export.mp4"));
        assert!(e.is_export());
        assert_eq!(e.save_target().unwrap().file_name().unwrap(), "clip_export.mp4");
        let mut b = FileBrowser::with_mode(std::env::temp_dir(), BrowseMode::Save, "My edit");
        assert_eq!(b.save_target().unwrap().file_name().unwrap(), "My edit.tieproj");
        b.name.set("already.TIEPROJ");
        assert_eq!(b.save_target().unwrap().file_name().unwrap(), "already.TIEPROJ");
        b.name.set("bad:name");
        assert!(b.save_target().is_err());
        b.name.set("   ");
        assert!(b.save_target().is_err());
    }

    /// New folder: made in the open one and gone into; a name that can't be says why and
    /// makes nothing.
    #[test]
    fn a_new_folder_is_made_where_you_are() {
        let d = std::env::temp_dir().join(format!("tiephoid-newfolder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Here")).unwrap();
        let mut b = FileBrowser::with_mode(d.clone(), BrowseMode::Save, "My edit");
        for bad in ["", "  ", "a/b", "..", "..\\up", "a:b", "nul", "COM1.txt", "end.", ".hidden", "Here"] {
            assert!(b.make_folder(bad).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "nothing made");
        b.make_folder(" Episode 1 ").unwrap();
        assert!(d.join("Episode 1").is_dir());
        assert_eq!(b.save_target().unwrap(), d.join("Episode 1").join("My edit.tieproj"), "saves into it");
        b.dir = None;
        assert!(b.make_folder("x").is_err(), "not among the drives");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Picking a picture lists PNG and JPEG files, picking a sound lists sound
    /// files: each says what it is for.
    #[test]
    fn picture_and_sound_modes_list_their_files() {
        let d = std::env::temp_dir().join(format!("tiephoid-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        for f in ["a.png", "b.JPG", "c.jpeg", "d.wav", "e.mp3", "f.txt", "g.tieproj"] {
            std::fs::write(d.join(f), "x").unwrap();
        }
        let names = |b: &FileBrowser| b.entries.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let pic = FileBrowser::open_with_ext(d.clone(), "png");
        assert_eq!(names(&pic), vec!["sub", "a.png", "b.JPG", "c.jpeg"]);
        let snd = FileBrowser::open_with_ext(d.clone(), "sound");
        assert_eq!(names(&snd), vec!["sub", "d.wav", "e.mp3"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn user_folders_exist() {
        for (label, p) in crate::platform::user_folders() {
            assert!(p.is_dir(), "{label}: {}", p.display());
        }
    }
}
