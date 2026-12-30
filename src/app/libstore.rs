// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Libraries: things kept for re-use across projects (theme songs, music,
//! sounds, pictures, titles).
//!
//! * Global: Documents\Tiephoid\Library, or `<offices folder>/Library` when
//!   an offices folder is chosen (a team's on a server). On a shared folder each person's additions,
//!   removals and notes go in their own file (`entries/<name>.tielib`), and
//!   everyone reads them all: the list shows who added what and when.
//! * Local: inside the office (`<office>/Library/library.tielibl`), or beside
//!   the project when it isn't in an office (`<project folder>/Library`).
//!
//! Small things (pictures, sounds, music, titles) are copied in (`files/`), so
//! the library still works when the original moves; big media (video) is only
//! referenced where it is. Each entry has its information (`Info`): where it
//! came from, its copyright / licence, the credit line, the uses allowed and
//! notes.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Local,
}

/// A library entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    /// "music", "sound", "picture", "title", "template", "video" or "other".
    pub kind: String,
    /// Copied into the library (else the original file, referenced).
    pub copied: bool,
    /// As written: relative to the library folder when copied, else the original's path.
    pub stored: String,
    pub by: String,
    pub at: u64,
    pub info: Info,
}

/// What people write about an entry (for copyright questions later).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Info {
    /// Where it came from (a shop, a site, a link, who made it).
    pub source: String,
    /// The copyright notice / licence clause.
    pub licence: String,
    /// What to put in a video's credits.
    pub credit: String,
    /// Uses allowed, and until when.
    pub uses: String,
    pub notes: String,
}

impl Info {
    /// The fields with their record keys and names, in order.
    pub fn fields(&self) -> [(&'static str, &'static str, &String); 5] {
        [("source", "Source", &self.source), ("licence", "Copyright & licence", &self.licence), ("credit", "Credit line", &self.credit), ("uses", "Allowed uses / expires", &self.uses), ("notes", "Notes", &self.notes)]
    }

    pub fn fields_mut(&mut self) -> [&mut String; 5] {
        [&mut self.source, &mut self.licence, &mut self.credit, &mut self.uses, &mut self.notes]
    }

    pub fn is_empty(&self) -> bool {
        self.fields().iter().all(|f| f.2.trim().is_empty())
    }
}

impl Item {
    /// The file on disk.
    pub fn path(&self, dir: &Path) -> PathBuf {
        if self.copied {
            dir.join(&self.stored)
        } else {
            PathBuf::from(&self.stored)
        }
    }
}

/// What kind a file is (by its extension).
pub fn kind_of(p: &Path) -> &'static str {
    let e = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match e.as_str() {
        "mp3" | "flac" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "aif" | "aiff" | "caf" => "music",
        "wav" => "sound",
        "png" | "jpg" | "jpeg" => "picture",
        "tietitle" => "title",
        "tietemplate" => "template",
        "mp4" | "mov" | "mkv" | "webm" | "ts" | "m2ts" | "mts" | "avi" | "mpg" | "mpeg" | "vob" | "mod" | "m2v" | "m1v" | "mpv" => "video",
        _ => "other",
    }
}

/// Small enough to copy in by default (everything but video).
pub fn copy_by_default(p: &Path) -> bool {
    kind_of(p) != "video"
}

/// A file the music import asks about (sound files: music, sounds).
pub fn is_music(p: &Path) -> bool {
    matches!(kind_of(p), "music" | "sound")
}

/// The global library's folder: Documents\Tiephoid\Library, or the chosen
/// offices folder's Library (a team's server). The first call moves one from
/// before 2026-12-14 (Documents\Tiephoid\Offices\Library) up.
pub fn global_dir() -> Option<PathBuf> {
    let root = super::office::root()?;
    if super::office::root_chosen() {
        return Some(root.join("Library"));
    }
    let new = root.parent()?.join("Library");
    static MOVED: std::sync::Once = std::sync::Once::new();
    MOVED.call_once(|| move_old_library(&root.join("Library"), &new));
    Some(new)
}

/// An earlier library folder to its new place (when there isn't one there yet).
fn move_old_library(old: &Path, new: &Path) {
    if old.is_dir() && !new.exists() {
        let _ = std::fs::rename(old, new); // (else it stays where it was, still on disk)
    }
}

/// The local library's folder for a project: its office's, else beside the
/// project (None for a project not saved yet).
pub fn local_dir(project: Option<&Path>) -> Option<PathBuf> {
    let p = project?;
    match super::office::office_dir_of(p) {
        Some(o) => Some(o.join("Library")),
        None => p.parent().map(|d| d.join("Library")),
    }
}

/// The folder of a scope (for this project).
pub fn dir_of(scope: Scope, project: Option<&Path>) -> Option<PathBuf> {
    match scope {
        Scope::Global => global_dir(),
        Scope::Local => local_dir(project),
    }
}

/// The file this user writes to in a library folder.
fn own_file(scope: Scope, dir: &Path, user: &str) -> PathBuf {
    match scope {
        Scope::Global => {
            let n = super::office::safe_name(user);
            dir.join("entries").join(format!("{}.tielib", if n.is_empty() { "me".to_string() } else { n }))
        }
        Scope::Local => dir.join("library.tielibl"),
    }
}

/// Every record file of a library folder.
fn record_files(scope: Scope, dir: &Path) -> Vec<PathBuf> {
    match scope {
        Scope::Global => std::fs::read_dir(dir.join("entries"))
            .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "tielib")).collect())
            .unwrap_or_default(),
        Scope::Local => vec![dir.join("library.tielibl")],
    }
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n")
}

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some(o) => out.push(o),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A removal: who and when (shown, so a shared library says what went).
#[derive(Clone, Debug, PartialEq)]
pub struct Removed {
    pub id: String,
    pub name: String,
    pub by: String,
    pub at: u64,
}

/// The library's entries (oldest first), and what was removed.
pub fn list(scope: Scope, dir: &Path) -> (Vec<Item>, Vec<Removed>) {
    let mut items: Vec<Item> = Vec::new();
    let mut removes: Vec<(String, String, u64)> = Vec::new();
    // Notes (older records) and information, applied in time order.
    let mut infos: Vec<(String, Option<Info>, String, u64)> = Vec::new();
    let mut backs: Vec<(String, u64)> = Vec::new();
    let mut deleted: Vec<String> = Vec::new();
    for f in record_files(scope, dir) {
        let Ok(text) = super::safe_write::read_text_limited(&f, 16 << 20) else { continue };
        for line in text.lines() {
            let mut it = line.split('\t');
            let rec = it.next().unwrap_or("");
            let fields: Vec<(&str, &str)> = it.filter_map(|kv| kv.split_once('=')).collect();
            let get = |k: &str| fields.iter().find(|(a, _)| *a == k).map(|(_, v)| unesc(v)).unwrap_or_default();
            let at = get("at").parse().unwrap_or(0);
            match rec {
                "add" => items.push(Item { id: get("id"), name: get("name"), kind: get("kind"), copied: get("copied") == "1", stored: get("file"), by: get("by"), at, info: Info::default() }),
                "remove" => removes.push((get("id"), get("by"), at)),
                "notes" => infos.push((get("id"), None, get("text"), at)),
                "info" => {
                    let mut i = Info::default();
                    for (f, k) in i.fields_mut().into_iter().zip(["source", "licence", "credit", "uses", "notes"]) {
                        *f = get(k);
                    }
                    infos.push((get("id"), Some(i), String::new(), at));
                }
                "putback" => backs.push((get("id"), at)),
                "delete" => deleted.push(get("id")),
                _ => {}
            }
        }
    }
    infos.sort_by_key(|n| n.3);
    for (id, info, text, _) in infos {
        if let Some(i) = items.iter_mut().find(|i| i.id == id) {
            match info {
                Some(info) => i.info = info,
                None => i.info.notes = text,
            }
        }
    }
    items.retain(|i| !deleted.contains(&i.id));
    // An entry is out when its latest removal is newer than its latest putting back.
    let mut removed = Vec::new();
    items.retain(|i| {
        let back = backs.iter().filter(|b| b.0 == i.id).map(|b| b.1).max();
        match removes.iter().filter(|r| r.0 == i.id).max_by_key(|r| r.2).filter(|r| back.is_none_or(|b| r.2 > b)) {
        Some(r) => {
            removed.push(Removed { id: i.id.clone(), name: i.name.clone(), by: r.1.clone(), at: r.2 });
            false
        }
        None => true,
    }
    });
    items.sort_by_key(|i| i.at);
    (items, removed)
}

/// Appends a record line to this user's file.
fn append(scope: Scope, dir: &Path, user: &str, line: String) -> Result<(), String> {
    let f = own_file(scope, dir, user);
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut text = super::safe_write::read_text_limited(&f, 16 << 20).unwrap_or_default();
    if text.is_empty() {
        text = "tiephoid-library\tversion=1\n".into();
    }
    text.push_str(&line);
    text.push('\n');
    super::safe_write::write_atomic(&f, text).map_err(|e| e.to_string())
}

/// Adds `file` to the library: copied in (`copy`) or referenced where it is.
pub fn add(scope: Scope, dir: &Path, file: &Path, copy: bool, user: &str) -> Result<Item, String> {
    let name = file.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
    let stored = if copy {
        let files = dir.join("files");
        std::fs::create_dir_all(&files).map_err(|e| format!("{}: {e}", files.display()))?;
        // A name of its own in the library (the same file twice: one copy).
        let size = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?.len();
        let (stem, ext) = name.rsplit_once('.').map_or((name.clone(), String::new()), |(a, b)| (a.to_string(), format!(".{b}")));
        let mut n = 1;
        loop {
            let cand = if n == 1 { name.clone() } else { format!("{stem} ({n}){ext}") };
            let dest = files.join(&cand);
            match std::fs::metadata(&dest) {
                Ok(m) if m.len() == size => break format!("files/{cand}"),
                Ok(_) => n += 1,
                Err(_) => {
                    std::fs::copy(file, &dest).map_err(|e| format!("copying into the library: {e}"))?;
                    break format!("files/{cand}");
                }
            }
        }
    } else {
        file.display().to_string()
    };
    let at = now();
    // Its own id even for the same file added twice in one second.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = format!("{}-{at}-{:x}", super::office::safe_name(user), nanos ^ n.wrapping_mul(0x9E37_79B9));
    let item = Item { id, name, kind: kind_of(file).into(), copied: copy, stored, by: user.to_string(), at, info: Info::default() };
    append(
        scope,
        dir,
        user,
        format!("add\tid={}\tname={}\tkind={}\tcopied={}\tfile={}\tby={}\tat={at}", esc(&item.id), esc(&item.name), item.kind, item.copied as u8, esc(&item.stored), esc(user)),
    )?;
    Ok(item)
}

/// Removes an entry (recorded: who and when). A copied file stays on disk.
pub fn remove(scope: Scope, dir: &Path, id: &str, user: &str) -> Result<(), String> {
    append(scope, dir, user, format!("remove\tid={}\tby={}\tat={}", esc(id), esc(user), now()))
}

/// Deletes an entry for good: it leaves the list (and Taken out), and its copy
/// in the library folder is deleted when no other entry uses it. A file used
/// where it is (not copied) is never touched.
pub fn delete(scope: Scope, dir: &Path, id: &str, user: &str) -> Result<(), String> {
    let (items, removed) = list(scope, dir);
    let all = all_items(scope, dir);
    append(scope, dir, user, format!("delete\tid={}\tby={}\tat={}", esc(id), esc(user), now()))?;
    if let Some(it) = all.iter().find(|i| i.id == id).filter(|i| i.copied && i.stored.starts_with("files/")) {
        // Kept while another entry (in the list or taken out) uses the same copy.
        let others = items.iter().map(|i| &i.id).chain(removed.iter().map(|r| &r.id)).filter(|o| *o != id);
        let shared = others.filter_map(|o| all.iter().find(|i| i.id == *o)).any(|o| o.stored == it.stored);
        if !shared {
            let f = it.path(dir);
            if f.starts_with(dir.join("files")) {
                std::fs::remove_file(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            }
        }
    }
    Ok(())
}

/// Every entry ever added (deleted ones too), for finding its file.
fn all_items(scope: Scope, dir: &Path) -> Vec<Item> {
    let mut out = Vec::new();
    for f in record_files(scope, dir) {
        let Ok(text) = super::safe_write::read_text_limited(&f, 16 << 20) else { continue };
        for line in text.lines().filter(|l| l.starts_with("add\t")) {
            let fields: Vec<(&str, &str)> = line.split('\t').skip(1).filter_map(|kv| kv.split_once('=')).collect();
            let get = |k: &str| fields.iter().find(|(a, _)| *a == k).map(|(_, v)| unesc(v)).unwrap_or_default();
            out.push(Item { id: get("id"), name: get("name"), kind: get("kind"), copied: get("copied") == "1", stored: get("file"), by: get("by"), at: 0, info: Info::default() });
        }
    }
    out
}

/// Puts a taken-out entry back (it was only recorded as removed, never deleted).
pub fn put_back(scope: Scope, dir: &Path, id: &str, user: &str) -> Result<(), String> {
    append(scope, dir, user, format!("putback\tid={}\tby={}\tat={}", esc(id), esc(user), now()))
}

/// An entry's notes alone (as written before there was `Info`).
#[cfg(test)]
pub fn set_notes(scope: Scope, dir: &Path, id: &str, text: &str, user: &str) -> Result<(), String> {
    append(scope, dir, user, format!("notes\tid={}\ttext={}\tby={}\tat={}", esc(id), esc(text), esc(user), now()))
}

/// An entry's information (all of it: the newest written wins).
pub fn set_info(scope: Scope, dir: &Path, id: &str, info: &Info, user: &str) -> Result<(), String> {
    let mut line = format!("info\tid={}", esc(id));
    for (k, _, v) in info.fields() {
        line += &format!("\t{k}={}", esc(v));
    }
    line += &format!("\tby={}\tat={}", esc(user), now());
    append(scope, dir, user, line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tiephoid-lib-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Music is copied in, video referenced; notes and removals are recorded
    /// with who did them.
    #[test]
    fn add_notes_remove() {
        let d = tmp("local");
        let lib = d.join("Library");
        let song = d.join("Theme.mp3");
        std::fs::write(&song, b"music").unwrap();
        let video = d.join("Big.mp4");
        std::fs::write(&video, b"video").unwrap();
        let a = add(Scope::Local, &lib, &song, copy_by_default(&song), "Sam").unwrap();
        let b = add(Scope::Local, &lib, &video, copy_by_default(&video), "Sam").unwrap();
        assert!(a.copied && a.path(&lib).is_file() && a.path(&lib).starts_with(&lib));
        assert!(!b.copied && b.path(&lib) == video);
        set_notes(Scope::Local, &lib, &a.id, "From the free music archive, CC0", "Sam").unwrap();
        let (items, _) = list(Scope::Local, &lib);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].info.notes, "From the free music archive, CC0");
        // The information, every field (tabs and new lines too); a later
        // note alone changes only the notes.
        let info = Info { source: "freemusic.example/theme".into(), licence: "CC BY 4.0\nAttribution required".into(), credit: "Theme by Sam\tR.".into(), uses: "Any, no end".into(), notes: "Loud intro".into() };
        // (In the same second as the note: the order written decides.)
        set_info(Scope::Local, &lib, &a.id, &info, "Sam").unwrap();
        assert_eq!(list(Scope::Local, &lib).0[0].info, info);
        remove(Scope::Local, &lib, &b.id, "Alex").unwrap();
        let (items, removed) = list(Scope::Local, &lib);
        assert_eq!(items.len(), 1);
        assert_eq!(removed, vec![Removed { id: b.id.clone(), name: "Big.mp4".into(), by: "Alex".into(), at: removed[0].at }]);
        // Taken out is never gone: putting it back lists it again.
        put_back(Scope::Local, &lib, &b.id, "Sam").unwrap();
        let (items, removed) = list(Scope::Local, &lib);
        assert_eq!((items.len(), removed.len()), (2, 0));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A library from before (in the offices folder) moves to its new place,
    /// entries and copied files with it; one already there is left alone.
    /// Delete: the entry is gone (not under Taken out), its copy is deleted
    /// unless another entry shares it, and a file used where it is stays.
    #[test]
    fn delete_removes_the_entry_and_its_copy() {
        let d = tmp("delete");
        let lib = d.join("Library");
        let song = d.join("Theme.mp3");
        std::fs::write(&song, b"music").unwrap();
        let video = d.join("Big.mp4");
        std::fs::write(&video, b"video").unwrap();
        let a = add(Scope::Local, &lib, &song, true, "Sam").unwrap();
        let a2 = add(Scope::Local, &lib, &song, true, "Sam").unwrap();
        let b = add(Scope::Local, &lib, &video, false, "Sam").unwrap();
        assert_eq!(a.stored, a2.stored, "the same file twice: one copy");
        delete(Scope::Local, &lib, &a.id, "Sam").unwrap();
        let (items, removed) = list(Scope::Local, &lib);
        assert_eq!(items.iter().map(|i| &i.id).collect::<Vec<_>>(), vec![&a2.id, &b.id]);
        assert!(removed.is_empty());
        assert!(a2.path(&lib).is_file(), "still used by the second entry");
        remove(Scope::Local, &lib, &a2.id, "Sam").unwrap();
        delete(Scope::Local, &lib, &a2.id, "Sam").unwrap();
        assert!(!a2.path(&lib).exists(), "the last entry using the copy deletes it");
        delete(Scope::Local, &lib, &b.id, "Sam").unwrap();
        assert!(video.is_file() && song.is_file(), "originals are never touched");
        let (items, removed) = list(Scope::Local, &lib);
        assert!(items.is_empty() && removed.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_earlier_global_library_moves_up() {
        let d = tmp("move");
        let (old, new) = (d.join("Offices").join("Library"), d.join("Library"));
        let song = d.join("a.mp3");
        std::fs::write(&song, b"x").unwrap();
        add(Scope::Global, &old, &song, true, "Sam").unwrap();
        move_old_library(&old, &new);
        assert!(!old.exists());
        let (items, _) = list(Scope::Global, &new);
        assert!(items.len() == 1 && items[0].path(&new).is_file());
        std::fs::create_dir_all(&old).unwrap();
        move_old_library(&old, &new);
        assert!(old.is_dir() && list(Scope::Global, &new).0.len() == 1, "nothing replaced");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The global library: each person writes their own file, everyone reads all.
    #[test]
    fn global_library_merges_everyones_files() {
        let d = tmp("global");
        let lib = d.join("Library");
        for (who, f) in [("Sam", "a.wav"), ("Alex", "b.png")] {
            let p = d.join(f);
            std::fs::write(&p, f).unwrap();
            add(Scope::Global, &lib, &p, true, who).unwrap();
        }
        assert!(lib.join("entries").join("Sam.tielib").is_file() && lib.join("entries").join("Alex.tielib").is_file());
        let (items, _) = list(Scope::Global, &lib);
        let mut by: Vec<&str> = items.iter().map(|i| i.by.as_str()).collect();
        by.sort();
        assert_eq!(by, vec!["Alex", "Sam"]);
        assert_eq!(kind_of(Path::new("x.FLAC")), "music");
        let _ = std::fs::remove_dir_all(&d);
    }
}
