// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Working together in an office (a shared offices folder): who has which
//! episode open and which part of it they've taken, who saved it last, and
//! saves that never overwrite someone else's newer save.
//!
//! Each episode keeps a Team folder beside its project file:
//!
//! ```text
//! Projects\S1E003 - Getting happy\Team\
//!   Sam.tiework       Sam has it open: since, last seen, the part taken
//!   Sam.tietake       Sam has taken it (a work order): the whole episode or a part
//!   Sam.tienotes      Sam's notes on the episode (everyone's are shown together)
//!   saved.tiesave     who saved the project last, and when
//! ```
//!
//! Each person writes only their own `.tiework` file (two people never write
//! the same file at once on a shared drive); `saved.tiesave` is written right
//! after each save, so the last one written is the last save. Every project
//! (in an office or not) remembers a fingerprint of its file as opened or last
//! saved: a save finding a different file asks first (see `App::save_to`).

use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::office;
use super::safe_write::{read_text_limited, write_atomic};

/// Someone counts as working on an episode while their file was refreshed
/// this recently (seconds); it is refreshed every `HERE_EVERY`.
pub const AWAY_AFTER: u64 = 180;
pub const HERE_EVERY: u64 = 30;

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\t', " ")
}

fn unesc(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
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

fn fields(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| l.split_once('='))
}

/// An office episode's Team folder (None for a project outside an office).
pub fn team_dir(project: &Path) -> Option<PathBuf> {
    office::office_dir_of(project)?;
    let mut d = project.parent()?;
    // A copy kept in the episode's Backups folder belongs to the episode.
    if d.file_name().is_some_and(|n| n == "Backups") {
        d = d.parent()?;
    }
    Some(d.join("Team"))
}

/// The project file's fingerprint (its bytes hashed, FNV-1a): file times on
/// shared drives can't be trusted to tell two saves apart.
pub fn fingerprint(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    Some(h ^ 0x9e37_79b9) // never 0-like for an empty file
}

/// Records who saved the project (office episodes; nothing elsewhere).
pub fn note_save(project: &Path, user: &str) {
    if let Some(d) = team_dir(project) {
        let _ = std::fs::create_dir_all(&d);
        let _ = write_atomic(d.join("saved.tiesave"), format!("tiephoid-saved\tversion=1\nby={}\nat={}\n", esc(user), now()));
    }
}

/// Who saved the project last, and when (unix seconds).
pub fn last_save(project: &Path) -> Option<(String, u64)> {
    let t = read_text_limited(team_dir(project)?.join("saved.tiesave"), 16 * 1024).ok()?;
    let (mut by, mut at) = (None, 0);
    for (k, v) in fields(&t) {
        match k {
            "by" => by = Some(unesc(v)),
            "at" => at = v.trim().parse().unwrap_or(0),
            _ => {}
        }
    }
    Some((by?, at))
}

/// Someone working on an episode.
#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    pub name: String,
    /// When they opened it, and when their file was last refreshed (unix seconds).
    pub since: u64,
    pub seen: u64,
    /// The part they've taken (a work order, e.g. "Intro to 2:30"); empty for none.
    pub part: String,
}

fn work_file(project: &Path, user: &str) -> Option<PathBuf> {
    let n = office::safe_name(user.trim());
    if n.is_empty() {
        return None;
    }
    Some(team_dir(project)?.join(format!("{n}.tiework")))
}

/// Writes (refreshes) `user`'s own file: working on this episode since `since`,
/// on `part`.
pub fn here(project: &Path, user: &str, since: u64, part: &str) -> std::io::Result<()> {
    let Some(f) = work_file(project, user) else { return Ok(()) };
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    write_atomic(f, format!("tiephoid-work\tversion=1\nname={}\nsince={since}\nseen={}\npart={}\n", esc(user.trim()), now(), esc(part)))
}

/// `user` stopped working on the episode (their file removed).
pub fn leave(project: &Path, user: &str) {
    if let Some(f) = work_file(project, user) {
        let _ = std::fs::remove_file(f);
    }
}

/// Everyone's files in the episode's Team folder (also those away), newest seen first.
pub fn workers(project: &Path) -> Vec<Worker> {
    let Some(d) = team_dir(project) else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(d) else { return Vec::new() };
    let mut v: Vec<Worker> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "tiework"))
        .filter_map(|e| {
            let t = read_text_limited(e.path(), 64 * 1024).ok()?;
            let mut w = Worker { name: String::new(), since: 0, seen: 0, part: String::new() };
            for (k, v) in fields(&t) {
                match k {
                    "name" => w.name = unesc(v),
                    "since" => w.since = v.trim().parse().unwrap_or(0),
                    "seen" => w.seen = v.trim().parse().unwrap_or(0),
                    "part" => w.part = unesc(v),
                    _ => {}
                }
            }
            (!w.name.is_empty()).then_some(w)
        })
        .collect();
    v.sort_by(|a, b| b.seen.cmp(&a.seen).then_with(|| a.name.cmp(&b.name)));
    v
}

/// Others working on the episode now (seen in the last `AWAY_AFTER` seconds).
pub fn others(project: &Path, user: &str) -> Vec<Worker> {
    let t = now();
    let me = office::safe_name(user.trim());
    workers(project).into_iter().filter(|w| office::safe_name(&w.name) != me && t.saturating_sub(w.seen) <= AWAY_AFTER).collect()
}

/// "Sam (Intro to 2:30), Jo" for a list of workers.
pub fn names(ws: &[Worker]) -> String {
    ws.iter().map(|w| if w.part.is_empty() { w.name.clone() } else { format!("{} ({})", w.name, w.part) }).collect::<Vec<_>>().join(", ")
}

/// Keeps the other person's version before it is replaced: copied into the
/// episode's Backups folder (or beside the project outside an office).
/// Returns the copy's path.
pub fn keep_theirs(project: &Path, by: &str) -> std::io::Result<PathBuf> {
    let dir = project.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    let stem = project.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = project.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "tieproj".into());
    let (into, ext) = if office::office_dir_of(project).is_some() { (dir.join("Backups"), ext) } else { (dir.to_path_buf(), format!("{ext}.bak")) };
    std::fs::create_dir_all(&into)?;
    let who = office::safe_name(by.trim());
    let who = if who.is_empty() { "other".to_string() } else { who };
    let (h, m) = office::now_hm();
    let base = format!("{stem} - {who}'s save {h:02}{m:02}");
    let mut p = into.join(format!("{base}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = into.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    std::fs::copy(project, &p)?;
    Ok(p)
}

/// Where "Keep both" saves your version: beside theirs outside an office, in
/// the episode's Backups folder inside one (an episode folder holds one project).
pub fn copy_path(project: &Path, user: &str) -> PathBuf {
    let dir = project.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = project.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let into = if office::office_dir_of(project).is_some() { dir.join("Backups") } else { dir };
    let who = office::safe_name(user.trim());
    let base = format!("{stem} - {}", if who.is_empty() { "my copy".into() } else { format!("{who}'s copy") });
    let mut p = into.join(format!("{base}.tieproj"));
    let mut n = 2;
    while p.exists() {
        p = into.join(format!("{base} ({n}).tieproj"));
        n += 1;
    }
    p
}

/// A work order: someone has taken the episode (or a part of it) until they let it go.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub name: String,
    /// The part (e.g. "Intro to 2:30"); empty for the whole episode.
    pub part: String,
    pub at: u64,
}

fn user_file(project: &Path, user: &str, ext: &str) -> Option<PathBuf> {
    let n = office::safe_name(user.trim());
    if n.is_empty() {
        return None;
    }
    Some(team_dir(project)?.join(format!("{n}.{ext}")))
}

/// `user` takes the episode, or `part` of it (replacing what they had taken).
pub fn take(project: &Path, user: &str, part: &str) -> std::io::Result<()> {
    let Some(f) = user_file(project, user, "tietake") else { return Ok(()) };
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    write_atomic(f, format!("tiephoid-take\tversion=1\nname={}\npart={}\nat={}\n", esc(user.trim()), esc(part.trim()), now()))
}

/// `user` lets go of what they had taken.
pub fn let_go(project: &Path, user: &str) {
    if let Some(f) = user_file(project, user, "tietake") {
        let _ = std::fs::remove_file(f);
    }
}

fn read_dir_ext(project: &Path, ext: &str) -> Vec<String> {
    let Some(d) = team_dir(project) else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(d) else { return Vec::new() };
    rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == ext)).filter_map(|e| read_text_limited(e.path(), 1024 * 1024).ok()).collect()
}

/// Everyone's work orders on the episode, oldest first.
pub fn takes(project: &Path) -> Vec<Take> {
    let mut v: Vec<Take> = read_dir_ext(project, "tietake")
        .iter()
        .filter_map(|t| {
            let mut k = Take { name: String::new(), part: String::new(), at: 0 };
            for (key, v) in fields(t) {
                match key {
                    "name" => k.name = unesc(v),
                    "part" => k.part = unesc(v),
                    "at" => k.at = v.trim().parse().unwrap_or(0),
                    _ => {}
                }
            }
            (!k.name.is_empty()).then_some(k)
        })
        .collect();
    v.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.name.cmp(&b.name)));
    v
}

/// What `user` has taken, if anything.
pub fn my_take(project: &Path, user: &str) -> Option<Take> {
    let me = office::safe_name(user.trim());
    takes(project).into_iter().find(|t| office::safe_name(&t.name) == me)
}

/// A note on the episode.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub name: String,
    pub at: u64,
    pub text: String,
    /// The moment on the timeline it is about (seconds), if any.
    pub t: Option<f64>,
    /// A reply: the id of the note it answers.
    pub re: Option<String>,
    /// Marked done (resolved): by whom, when.
    pub done: Option<(String, u64)>,
    /// Its place among its writer's notes (with `name` and `at`, its id).
    pub seq: usize,
}

impl Note {
    /// The note's id (who wrote it and when): replies and "done" point at it.
    pub fn id(&self) -> String {
        format!("{}@{}#{}", office::safe_name(&self.name), self.at, self.seq)
    }
}

/// Adds `user`'s note (to their own notes file).
#[cfg(test)]
pub fn add_note(project: &Path, user: &str, text: &str) -> std::io::Result<()> {
    add_note_at(project, user, text, None)
}

/// Adds `user`'s note about the moment `t` on the timeline (None: the whole episode).
pub fn add_note_at(project: &Path, user: &str, text: &str, t: Option<f64>) -> std::io::Result<()> {
    let text = text.trim();
    let Some(f) = user_file(project, user, "tienotes") else { return Ok(()) };
    if text.is_empty() {
        return Ok(());
    }
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut all = read_text_limited(&f, 1024 * 1024).unwrap_or_else(|_| format!("tiephoid-notes\tversion=1\nname={}\n", esc(user.trim())));
    if !all.ends_with('\n') {
        all.push('\n');
    }
    match t {
        Some(t) => all.push_str(&format!("note={}\t{}\t{:.3}\n", now(), esc(text), t.max(0.0))),
        None => all.push_str(&format!("note={}\t{}\n", now(), esc(text))),
    }
    write_atomic(f, all)
}

/// Appends one line to `user`'s notes file.
fn append_note_line(project: &Path, user: &str, line: String) -> std::io::Result<()> {
    let Some(f) = user_file(project, user, "tienotes") else { return Ok(()) };
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut all = read_text_limited(&f, 1024 * 1024).unwrap_or_else(|_| format!("tiephoid-notes\tversion=1\nname={}\n", esc(user.trim())));
    if !all.ends_with('\n') {
        all.push('\n');
    }
    all.push_str(&line);
    all.push('\n');
    write_atomic(f, all)
}

/// `user`'s reply to note `re` (its id).
pub fn add_reply(project: &Path, user: &str, re: &str, text: &str) -> std::io::Result<()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(());
    }
    append_note_line(project, user, format!("reply={}\t{}\t{}", now(), esc(text), esc(re)))
}

/// Marks note `id` done (or open again); the latest mark by anyone counts.
pub fn set_done(project: &Path, user: &str, id: &str, done: bool) -> std::io::Result<()> {
    append_note_line(project, user, format!("{}={}\t{}", if done { "done" } else { "open" }, now(), esc(id)))
}

/// Everyone's notes on the episode, newest first.
pub fn notes(project: &Path) -> Vec<Note> {
    let mut v = Vec::new();
    let mut marks: Vec<(u64, String, bool, String)> = Vec::new();
    for t in read_dir_ext(project, "tienotes") {
        let name = fields(&t).find(|(k, _)| *k == "name").map(|(_, v)| unesc(v)).unwrap_or_default();
        let mut seq = 0usize;
        for (k, val) in fields(&t) {
            if k == "note" || k == "reply" {
                seq += 1;
            }
            match k {
                "note" => {
                    let mut it = val.splitn(3, '\t');
                    if let (Some(at), Some(text)) = (it.next(), it.next()) {
                        let t = it.next().and_then(|x| x.trim().parse::<f64>().ok()).filter(|x| x.is_finite());
                        v.push(Note { name: name.clone(), at: at.trim().parse().unwrap_or(0), text: unesc(text), t, re: None, done: None, seq });
                    }
                }
                "reply" => {
                    let mut it = val.splitn(3, '\t');
                    if let (Some(at), Some(text), Some(re)) = (it.next(), it.next(), it.next()) {
                        v.push(Note { name: name.clone(), at: at.trim().parse().unwrap_or(0), text: unesc(text), t: None, re: Some(unesc(re.trim())), done: None, seq });
                    }
                }
                "done" | "open" => {
                    if let Some((at, id)) = val.split_once('\t') {
                        marks.push((at.trim().parse::<u64>().unwrap_or(0), unesc(id.trim()), k == "done", name.clone()));
                    }
                }
                _ => {}
            }
        }
    }
    // The latest done / open mark on each note counts.
    marks.sort_by_key(|m| m.0);
    for (at, id, done, by) in marks {
        if let Some(n) = v.iter_mut().find(|n| n.id() == id) {
            n.done = done.then_some((by, at));
        }
    }
    v.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.name.cmp(&b.name)));
    v
}

/// One line for the office's episode list: who has it and who is on it now,
/// e.g. "Sam has: Intro; Jo working". Empty when nobody.
pub fn summary(project: &Path) -> String {
    let mut parts: Vec<String> = takes(project).iter().map(|t| if t.part.is_empty() { format!("{} has it", t.name) } else { format!("{} has: {}", t.name, t.part) }).collect();
    let on = others(project, "");
    if !on.is_empty() {
        parts.push(format!("{} working", on.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")));
    }
    parts.join("; ")
}

/// What the open project knows about its file and the others working on it.
#[derive(Default)]
pub struct TeamState {
    /// The project file's fingerprint as opened or last saved by us.
    pub disk: Option<u64>,
    /// Its text then: what both sides started from when merging saves.
    pub base: Option<String>,
    /// Its size and change time then (checked cheaply before hashing).
    pub disk_meta: Option<(u64, Option<SystemTime>)>,
    /// Our own working file: for which project, since when, the part taken.
    pub here_for: Option<PathBuf>,
    pub since: u64,
    pub part: String,
    pub last_here: Option<Instant>,
    pub last_check: Option<Instant>,
    /// Others working on it now (read with the check).
    pub others: Vec<Worker>,
    /// A newer save was found while we had unsaved changes (told once).
    pub newer_told: bool,
}

fn meta(p: &Path) -> Option<(u64, Option<SystemTime>)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.len(), m.modified().ok()))
}

impl TeamState {
    /// The project file as it is now counts as ours (just opened or saved).
    pub fn mark_disk(&mut self, project: Option<&Path>) {
        self.disk = project.and_then(fingerprint);
        self.base = project.and_then(|p| read_text_limited(p, super::safe_write::MAX_PROJECT_BYTES).ok());
        self.disk_meta = project.and_then(meta);
        self.newer_told = false;
    }

    /// Someone else saved the file since we opened / saved it.
    pub fn changed_on_disk(&self, project: &Path) -> bool {
        let Some(mine) = self.disk else { return false };
        fingerprint(project).is_some_and(|now| now != mine)
    }

    /// As `changed_on_disk`, hashing only when the size or time moved.
    pub fn changed_cheap(&mut self, project: &Path) -> bool {
        let m = meta(project);
        if m.is_some() && m == self.disk_meta {
            return false;
        }
        let changed = self.changed_on_disk(project);
        if !changed {
            self.disk_meta = m; // touched, same contents
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(name: &str) -> PathBuf {
        let root = office::root().unwrap().join(format!("team-{name}-{}", std::process::id()));
        let ep = root.join("Projects").join("S1E001 - Pilot");
        std::fs::create_dir_all(&ep).unwrap();
        std::fs::write(root.join(office::FILE), "tiephoid-office 1\n").unwrap();
        let p = ep.join("S1E001 - Pilot.tieproj");
        std::fs::write(&p, "one").unwrap();
        p
    }

    #[test]
    fn who_is_working_and_who_saved() {
        let p = episode("who");
        here(&p, "Sam", 100, "Intro to 2:30").unwrap();
        here(&p, "Jo", 200, "").unwrap();
        let o = others(&p, "Jo");
        assert_eq!(o.len(), 1);
        assert_eq!((o[0].name.as_str(), o[0].since, o[0].part.as_str()), ("Sam", 100, "Intro to 2:30"));
        assert_eq!(names(&o), "Sam (Intro to 2:30)");
        leave(&p, "Sam");
        assert!(others(&p, "Jo").is_empty());
        note_save(&p, "Jo");
        assert_eq!(last_save(&p).map(|x| x.0), Some("Jo".into()));
        // Outside an office: no Team folder, nothing written.
        let lone = office::root().unwrap().parent().unwrap().join(format!("lone-{}.tieproj", std::process::id()));
        std::fs::write(&lone, "x").unwrap();
        here(&lone, "Sam", 1, "").unwrap();
        assert!(team_dir(&lone).is_none() && workers(&lone).is_empty());
        let _ = std::fs::remove_file(lone);
    }

    #[test]
    fn a_newer_save_is_noticed_and_theirs_kept() {
        let p = episode("newer");
        let mut st = TeamState::default();
        st.mark_disk(Some(&p));
        assert!(!st.changed_cheap(&p));
        std::fs::write(&p, "two, by someone else").unwrap();
        assert!(st.changed_cheap(&p) && st.changed_on_disk(&p));
        let kept = keep_theirs(&p, "Sam").unwrap();
        assert!(kept.starts_with(p.parent().unwrap().join("Backups")));
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "two, by someone else");
        let c = copy_path(&p, "Jo");
        assert!(c.to_string_lossy().contains("Jo's copy") && c.starts_with(p.parent().unwrap().join("Backups")));
        st.mark_disk(Some(&p));
        assert!(!st.changed_cheap(&p));
    }

    #[test]
    fn work_orders_and_notes() {
        let p = episode("orders");
        take(&p, "Sam", "Intro to 2:30").unwrap();
        take(&p, "Jo", "").unwrap();
        assert_eq!(my_take(&p, "Sam").map(|t| t.part), Some("Intro to 2:30".into()));
        let s = summary(&p);
        assert!(s.contains("Sam has: Intro to 2:30") && s.contains("Jo has it"), "{s}");
        let_go(&p, "Jo");
        assert!(my_take(&p, "Jo").is_none() && takes(&p).len() == 1);
        add_note(&p, "Sam", "Music at 1:10 is from the library").unwrap();
        add_note(&p, "Jo", "Colour still to do\nafter the intro").unwrap();
        add_note(&p, "Jo", "   ").unwrap();
        let n = notes(&p);
        assert_eq!(n.len(), 2);
        assert!(n.iter().any(|x| x.name == "Jo" && x.text == "Colour still to do\nafter the intro"));
        assert!(n.iter().any(|x| x.name == "Sam" && x.text.starts_with("Music") && x.t.is_none()));
        add_note_at(&p, "Sam", "Cut this cough", Some(70.25)).unwrap();
        assert_eq!(notes(&p).iter().find(|x| x.text == "Cut this cough").and_then(|x| x.t), Some(70.25));
        // A reply and a done mark (by someone else), then opened again.
        let cough = notes(&p).into_iter().find(|x| x.text == "Cut this cough").unwrap();
        add_reply(&p, "Jo", &cough.id(), "Cut, and the breath after it").unwrap();
        set_done(&p, "Jo", &cough.id(), true).unwrap();
        let n = notes(&p);
        let reply = n.iter().find(|x| x.re.is_some()).unwrap();
        assert_eq!((reply.name.as_str(), reply.re.as_deref()), ("Jo", Some(cough.id().as_str())));
        assert_eq!(n.iter().find(|x| x.text == "Cut this cough").unwrap().done.as_ref().map(|d| d.0.as_str()), Some("Jo"));
        std::thread::sleep(std::time::Duration::from_millis(1100));
        set_done(&p, "Sam", &cough.id(), false).unwrap();
        assert!(notes(&p).iter().find(|x| x.text == "Cut this cough").unwrap().done.is_none(), "opened again");
    }
}
