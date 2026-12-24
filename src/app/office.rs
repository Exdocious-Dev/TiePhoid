// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Offices: one workspace per series. An office keeps its
//! episodes (projects), their exports and the media / sounds the series shares
//! together, numbers and names new episodes for you, and starts each one with
//! the same tracks.
//!
//! ```text
//! Documents\Tiephoid\Offices\
//!   Dog Walking Daily\
//!     office.tieoff        the office's settings (Tiephoid text format)
//!     Projects\              one folder per episode:
//!       S1E003 - Getting happy\
//!         S1E003 - Getting happy.tieproj
//!         Media\  Sounds\  Backups\    only this episode's
//!     Exports\<episode>\     finished videos
//!     Media\  Sounds\        shared by every episode
//! ```
//!
//! Name patterns: {Title}, {Office}, {S#E#} (S1E003, or E003 without seasons),
//! {Season}, {Episode}, {Date} (2026-11-16). A part in [square brackets] is left
//! out when a token in it is empty, e.g. "{Title} [{S#E#}] [{Office}]".

use std::path::{Path, PathBuf};

pub const FILE: &str = "office.tieoff";
const MAGIC: &str = "tiephoid-office 1";

/// Folders of an office and of each episode in it.
pub const OFFICE_DIRS: [&str; 4] = ["Projects", "Exports", "Media", "Sounds"];
pub const EPISODE_DIRS: [&str; 3] = ["Media", "Sounds", "Backups"];

pub const DEFAULT_PROJECT: &str = "{S#E#} - {Title}";
pub const DEFAULT_EXPORT: &str = "{Title} [{S#E#}] [{Office}]";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Office {
    pub name: String,
    /// Episodes come in seasons (S1E001).
    pub seasons: bool,
    pub season: u32,
    /// The number the next episode gets.
    pub next_episode: u32,
    /// Numbering starts at 1 again with each new season.
    pub restart_each_season: bool,
    pub project_name: String,
    pub export_name: String,
    /// Track names new episodes start with (top to bottom); empty = Tiephoid's defaults.
    pub video_tracks: Vec<String>,
    /// Audio tracks: (name, voice, CC).
    pub audio_tracks: Vec<(String, bool, bool)>,
    pub notes: String,
    /// The supervisor's pass phrase, as a fingerprint (passphrase::make); empty
    /// = none set. Renaming or deleting episodes and deleting the office ask for it.
    pub guard: String,
    /// The office's own list of its episodes (folder names under Projects), so
    /// a deleted or moved one shows as missing until Sync. Used once `registered`.
    pub register: Vec<String>,
    /// The register is kept (new offices, and older ones after their first Sync).
    pub registered: bool,
}

impl Default for Office {
    fn default() -> Self {
        Office {
            name: String::new(),
            seasons: false,
            season: 1,
            next_episode: 1,
            restart_each_season: true,
            project_name: DEFAULT_PROJECT.into(),
            export_name: DEFAULT_EXPORT.into(),
            video_tracks: Vec::new(),
            audio_tracks: Vec::new(),
            notes: String::new(),
            guard: String::new(),
            register: Vec::new(),
            registered: true,
        }
    }
}

/// What a project knows about its office (saved in the project).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct EpisodeInfo {
    pub office: String,
    pub season: u32,
    pub episode: u32,
    pub title: String,
}

/// The offices folder chosen in Preferences (None = the default).
static CHOSEN_ROOT: std::sync::RwLock<Option<PathBuf>> = std::sync::RwLock::new(None);

/// Sets the offices folder from Preferences > General (empty: Documents\Tiephoid\Offices).
/// The office a project belongs to (the folder above it holding an office
/// file), if any.
pub fn office_dir_of(project: &Path) -> Option<PathBuf> {
    project.ancestors().skip(1).take(4).find(|d| d.join(FILE).is_file()).map(Path::to_path_buf)
}

/// The offices folder is on another computer (a team shares it).
pub fn root_is_shared() -> bool {
    root().is_some_and(|r| crate::platform::is_remote(&r))
}

/// The people working in a shared offices folder: one file each in its
/// Users folder (name, when last seen). Everyone reads them; each writes only
/// their own.
pub fn users_dir() -> Option<PathBuf> {
    root().map(|r| r.join("Users"))
}

/// Writes (or refreshes) `name`'s own file in the Users folder.
pub fn sign_in(name: &str) -> Result<(), String> {
    let n = safe_name(name);
    if n.is_empty() {
        return Err("no name".into());
    }
    let d = users_dir().ok_or("no offices folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs());
    crate::app::safe_write::write_atomic(d.join(format!("{n}.tieuser")), format!("tiephoid-user\tversion=1\nname={}\nseen={secs}\n", esc(name.trim()))).map_err(|e| e.to_string())
}

/// Everyone who has worked in the offices folder: (name, last seen, unix seconds), newest first.
pub fn users() -> Vec<(String, u64)> {
    let Some(d) = users_dir() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(d) else { return Vec::new() };
    let mut v: Vec<(String, u64)> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "tieuser"))
        .filter_map(|e| {
            let t = crate::app::safe_write::read_text_limited(e.path(), 64 * 1024).ok()?;
            let mut name = None;
            let mut seen = 0;
            for l in t.lines() {
                if let Some(v) = l.strip_prefix("name=") {
                    name = Some(unesc(v));
                } else if let Some(v) = l.strip_prefix("seen=") {
                    seen = v.trim().parse().unwrap_or(0);
                }
            }
            Some((name?, seen))
        })
        .collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

pub fn set_root(dir: &str) {
    let d = dir.trim();
    if let Ok(mut g) = CHOSEN_ROOT.write() {
        *g = (!d.is_empty()).then(|| PathBuf::from(d));
    }
}

/// The offices folder was chosen (Preferences, TIEPHOID_OFFICES_DIR; tests'
/// own), not the default Documents\Tiephoid\Offices.
pub fn root_chosen() -> bool {
    cfg!(test) || std::env::var_os("TIEPHOID_OFFICES_DIR").is_some() || CHOSEN_ROOT.read().ok().is_some_and(|g| g.is_some())
}

/// Where offices live: the folder chosen in Preferences (on a shared drive a
/// team works in the same offices), else Documents\Tiephoid\Offices; a temp
/// folder in tests; TIEPHOID_OFFICES_DIR overrides both.
pub fn root() -> Option<PathBuf> {
    #[cfg(test)]
    {
        return Some(super::prefs::test_dir("offices"));
    }
    #[cfg(not(test))]
    {
        if let Some(d) = std::env::var_os("TIEPHOID_OFFICES_DIR") {
            return Some(PathBuf::from(d));
        }
        if let Some(d) = CHOSEN_ROOT.read().ok().and_then(|g| g.clone()) {
            return Some(d);
        }
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        Some(PathBuf::from(home).join("Documents").join("Tiephoid").join("Offices"))
    }
}

/// Characters a file or folder name can't have (Windows' rules, used everywhere).
pub fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    t.trim_matches(|c: char| c == '.' || c == ' ').to_string()
}

pub fn dir_of(name: &str) -> Option<PathBuf> {
    Some(root()?.join(safe_name(name)))
}

/// Every office, oldest first (by when its folder was made; the same moment
/// by name).
pub fn list() -> Vec<Office> {
    let Some(r) = root() else { return Vec::new() };
    let mut v: Vec<(std::time::SystemTime, Office)> = std::fs::read_dir(r)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let o = load_file(&e.path().join(FILE))?;
            let m = std::fs::metadata(e.path()).ok();
            let made = m.and_then(|m| m.created().or_else(|_| m.modified()).ok()).unwrap_or(std::time::UNIX_EPOCH);
            Some((made, o))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase())));
    v.into_iter().map(|x| x.1).collect()
}

pub fn load(name: &str) -> Option<Office> {
    load_file(&dir_of(name)?.join(FILE))
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

fn unesc(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => o.push('\n'),
                Some(c) => o.push(c),
                None => {}
            }
        } else {
            o.push(c);
        }
    }
    o
}

pub fn to_text(o: &Office) -> String {
    let mut t = format!("{MAGIC}\nname={}\nseasons={}\nseason={}\nnext_episode={}\nrestart_each_season={}\nproject_name={}\nexport_name={}\n", esc(&o.name), o.seasons as u8, o.season, o.next_episode, o.restart_each_season as u8, esc(&o.project_name), esc(&o.export_name));
    for v in &o.video_tracks {
        t += &format!("video_track={}\n", esc(v));
    }
    for (n, voice, cc) in &o.audio_tracks {
        t += &format!("audio_track={}|{}|{}\n", *voice as u8, *cc as u8, esc(n));
    }
    t += &format!("notes={}\n", esc(&o.notes));
    if !o.guard.is_empty() {
        t += &format!("guard={}\n", esc(&o.guard));
    }
    if o.registered {
        t += "registered=1\n";
        for e in &o.register {
            t += &format!("episode={}\n", esc(e));
        }
    }
    t
}

pub fn from_text(s: &str) -> Option<Office> {
    let mut lines = s.lines();
    if lines.next()?.trim() != MAGIC {
        return None;
    }
    // Offices from before the register list their episodes from the folder
    // until their first Sync.
    let mut o = Office { registered: false, ..Office::default() };
    for l in lines {
        let Some((k, v)) = l.split_once('=') else { continue };
        let n = |d: u32| v.trim().parse::<u32>().unwrap_or(d);
        match k {
            "name" => o.name = unesc(v),
            "seasons" => o.seasons = v == "1",
            "season" => o.season = n(1).clamp(1, 99),
            "next_episode" => o.next_episode = n(1).clamp(1, 9999),
            "restart_each_season" => o.restart_each_season = v == "1",
            "project_name" => o.project_name = unesc(v),
            "export_name" => o.export_name = unesc(v),
            "video_track" => o.video_tracks.push(unesc(v)),
            "audio_track" => {
                let mut p = v.splitn(3, '|');
                let (a, b, name) = (p.next().unwrap_or("0"), p.next().unwrap_or("0"), p.next().unwrap_or(""));
                o.audio_tracks.push((unesc(name), a == "1", b == "1"));
            }
            "notes" => o.notes = unesc(v),
            "guard" => o.guard = unesc(v),
            "registered" => o.registered = v == "1",
            "episode" => o.register.push(unesc(v)),
            _ => {} // newer settings: ignored
        }
    }
    (!o.name.trim().is_empty()).then_some(o)
}

fn load_file(p: &Path) -> Option<Office> {
    from_text(&crate::app::safe_write::read_text_limited(p, crate::app::safe_write::MAX_OFFICE_BYTES).ok()?)
}

/// Saves the office (making its folders the first time); returns its folder.
pub fn save(o: &Office) -> Result<PathBuf, String> {
    if safe_name(&o.name).is_empty() {
        return Err("The office needs a name".into());
    }
    let d = dir_of(&o.name).ok_or("no Documents folder")?;
    for sub in OFFICE_DIRS {
        std::fs::create_dir_all(d.join(sub)).map_err(|e| e.to_string())?;
    }
    crate::app::safe_write::write_atomic(d.join(FILE), to_text(o)).map_err(|e| e.to_string())?;
    Ok(d)
}

/// An office with this name already exists (names are compared as folder names).
pub fn exists(name: &str) -> bool {
    dir_of(name).is_some_and(|d| d.join(FILE).exists())
}

/// The episodes (project files) of an office, newest change first.
pub fn episodes(name: &str) -> Vec<PathBuf> {
    let Some(d) = dir_of(name).map(|d| d.join("Projects")) else { return Vec::new() };
    let mut v: Vec<(PathBuf, std::time::SystemTime)> = std::fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            // Projects\<episode>\<episode>.tieproj (any .tieproj in the folder).
            let ep = e.path();
            std::fs::read_dir(&ep).ok()?.flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tieproj")))
        })
        .map(|p| {
            let t = std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            (p, t)
        })
        .collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    v.into_iter().map(|(p, _)| p).collect()
}

/// The office a project file sits in (…\Offices\<office>\Projects\<episode>\x.tieproj).
pub fn office_of(project: &Path) -> Option<String> {
    let projects = project.parent()?.parent()?;
    if projects.file_name()? != "Projects" {
        return None;
    }
    let office_dir = projects.parent()?;
    load_file(&office_dir.join(FILE)).map(|o| o.name)
}

/// Seconds to add to UTC for local time now (Windows: local minus system clock; elsewhere 0).
pub fn local_offset_secs() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
            fn GetSystemTime(t: *mut SystemTime);
        }
        let (mut l, mut u) = (SystemTime::default(), SystemTime::default());
        // SAFETY: both calls only fill the struct they are given.
        unsafe {
            GetLocalTime(&mut l);
            GetSystemTime(&mut u);
        }
        // Day difference (at most one either way) plus the time of day.
        let day = |t: &SystemTime| (t.year as i64) * 400 + (t.month as i64) * 32 + t.day as i64;
        let dd = (day(&l) - day(&u)).signum();
        let tod = |t: &SystemTime| t.hour as i64 * 3600 + t.minute as i64 * 60 + t.second as i64;
        let off = dd * 86400 + tod(&l) - tod(&u);
        // Whole quarter hours (time zones are).
        (off as f64 / 900.0).round() as i64 * 900
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Today as (year, month, day) in local time.
pub fn today() -> (i32, u32, u32) {
    #[cfg(windows)]
    {
        #[repr(C)]
        #[derive(Default)]
        struct SystemTime {
            year: u16,
            month: u16,
            dow: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            ms: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetLocalTime(t: *mut SystemTime);
        }
        let mut t = SystemTime::default();
        // SAFETY: GetLocalTime only fills the struct it is given.
        unsafe { GetLocalTime(&mut t) };
        (t.year as i32, t.month as u32, t.day as u32)
    }
    #[cfg(not(windows))]
    {
        // UTC days since 1970 counted off year by year, then month by month.
        let mut days = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() / 86400) as i64;
        let leap = |y: i32| (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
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
        (y, m as u32 + 1, days as u32 + 1)
    }
}

/// A token's value ("" when it has none); None = not a token.
fn token(name: &str, o: &Office, ep: &EpisodeInfo, padded: bool, date: (i32, u32, u32)) -> Option<String> {
    let num = |n: u32| if n == 0 { String::new() } else if padded { format!("{n:03}") } else { n.to_string() };
    let key: String = name.chars().filter(|c| !c.is_whitespace() && *c != '_').flat_map(char::to_lowercase).collect();
    Some(match key.as_str() {
        "title" => safe_name(&ep.title),
        "office" | "officename" => safe_name(&o.name),
        "s#e#" | "episodecode" => match (ep.episode, o.seasons) {
            (0, _) => String::new(),
            (_, true) => format!("S{}E{}", ep.season.max(1), num(ep.episode)),
            (_, false) => format!("E{}", num(ep.episode)),
        },
        "season" | "s#" => {
            if o.seasons {
                ep.season.max(1).to_string()
            } else {
                String::new()
            }
        }
        "episode" | "e#" => num(ep.episode),
        _ => return date_token(&key, date),
    })
}

/// The date and time tokens ({Date}, {Year}, ... {Time}) by their lowercase key.
fn date_token(key: &str, date: (i32, u32, u32)) -> Option<String> {
    Some(match key {
        "date" => format!("{:04}-{:02}-{:02}", date.0, date.1, date.2),
        "year" | "yyyy" => format!("{:04}", date.0),
        "month" | "mm" => format!("{:02}", date.1),
        "day" | "dd" => format!("{:02}", date.2),
        "hour" | "hh" => format!("{:02}", now_hm().0),
        "minute" | "min" => format!("{:02}", now_hm().1),
        "time" => format!("{:02}-{:02}", now_hm().0, now_hm().1),
        _ => return None,
    })
}

/// A date or time code's value today ({Date}, {Year}, ...: they need no
/// office); None = not one of them.
pub fn date_code(name: &str) -> Option<String> {
    let key: String = name.chars().filter(|c| !c.is_whitespace() && *c != '_').flat_map(char::to_lowercase).collect();
    date_token(&key, today())
}

/// A code's value for this office and episode today (for descriptions:
/// {S#E#}, {Season}, {Episode}, {Office}, {Date}, ...); None = not a code.
pub fn code(name: &str, o: &Office, ep: &EpisodeInfo) -> Option<String> {
    token(name, o, ep, false, today())
}

/// Local time of day now as (hour, minute).
pub fn now_hm() -> (u32, u32) {
    let utc = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let t = (utc + local_offset_secs()).rem_euclid(86_400);
    ((t / 3600) as u32, (t / 60 % 60) as u32)
}

/// The codes a name pattern takes, each with what it gives for this office
/// and episode right now (for the naming boxes' tooltip).
pub fn token_help(o: &Office, ep: &EpisodeInfo) -> String {
    let codes = ["Title", "Office", "S#E#", "Season", "Episode", "Date", "Year", "Month", "Day", "Hour", "Minute", "Time"];
    let mut out = String::from("Codes in { }, filled in when the file is made:\n");
    for c in codes {
        let v = expand(&format!("{{{c}}}"), o, ep, false);
        out.push_str(&format!("{{{c}}} = {}\n", if v.is_empty() { "(empty here)".to_string() } else { v }));
    }
    out.push_str("A part in [ ] is left out when its code is empty, e.g. [ - {S#E#}].");
    out
}

/// Fills a name pattern. `padded` = episode numbers as 003 (project files and
/// folders, so they sort); exports get plain numbers.
pub fn expand(pattern: &str, o: &Office, ep: &EpisodeInfo, padded: bool) -> String {
    expand_at(pattern, o, ep, padded, today())
}

pub fn expand_at(pattern: &str, o: &Office, ep: &EpisodeInfo, padded: bool, date: (i32, u32, u32)) -> String {
    // Fill {tokens} in a piece; also say whether any token in it came out empty.
    let fill = |piece: &str| -> (String, bool) {
        let mut out = String::new();
        let mut empty = false;
        let mut rest = piece;
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            match rest[i..].find('}') {
                Some(j) => {
                    let name = &rest[i + 1..i + j];
                    match token(name, o, ep, padded, date) {
                        Some(v) => {
                            empty |= v.is_empty();
                            out.push_str(&v);
                        }
                        None => out.push_str(&rest[i..=i + j]),
                    }
                    rest = &rest[i + j + 1..];
                }
                None => {
                    out.push_str(&rest[i..]);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        (out, empty)
    };
    let mut out = String::new();
    let mut rest = pattern;
    while !rest.is_empty() {
        match (rest.find('['), rest.find(']')) {
            (Some(i), Some(j)) if i < j => {
                out.push_str(&fill(&rest[..i]).0);
                let (inner, empty) = fill(&rest[i + 1..j]);
                if !empty {
                    out.push_str(&inner);
                }
                rest = &rest[j + 1..];
            }
            _ => {
                out.push_str(&fill(rest).0);
                rest = "";
            }
        }
    }
    let out = safe_name(&out);
    let out = out.trim_matches(|c: char| c == '-' || c == '_' || c == ' ').to_string();
    if out.is_empty() {
        "Untitled".into()
    } else {
        out
    }
}

/// Whether an episode number is already used in the office (by its folder's code).
pub fn episode_taken(o: &Office, season: u32, episode: u32) -> bool {
    let code = EpisodeInfo { office: o.name.clone(), season, episode, title: String::new() };
    let tag = token("s#e#", o, &code, true, today()).unwrap_or_default();
    if tag.is_empty() {
        return false;
    }
    episodes(&o.name).iter().any(|p| p.file_stem().is_some_and(|s| s.to_string_lossy().split_whitespace().any(|w| w == tag)))
}

/// The next free episode number from the office's counter.
pub fn next_free(o: &Office) -> u32 {
    let mut n = o.next_episode.max(1);
    while n < 9999 && episode_taken(o, o.season, n) {
        n += 1;
    }
    n
}

/// A folder name not used yet in `parent` ("Name", "Name 2", ...).
pub fn unique_dir(parent: &Path, stem: &str) -> PathBuf {
    let mut p = parent.join(stem);
    let mut n = 2;
    while p.exists() {
        p = parent.join(format!("{stem} {n}"));
        n += 1;
    }
    p
}

/// Makes a new folder in `parent` under a name not used yet ("Name",
/// "Name 2", ...) and returns it. The folder is claimed by making it (which
/// fails when it already exists), so two people adding an episode to a shared
/// office at the same moment never end up in the same folder.
pub fn create_unique_dir(parent: &Path, stem: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    let mut n = 1;
    loop {
        let p = if n == 1 { parent.join(stem) } else { parent.join(format!("{stem} {n}")) };
        match std::fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
        if n > 100_000 {
            return Err(std::io::Error::other("no free folder name"));
        }
    }
}

/// Makes an episode's folders and returns its project file path
/// (Projects\<name>\<name>.tieproj); the counter moves on and the office is saved.
pub fn make_episode(o: &mut Office, ep: &EpisodeInfo) -> Result<PathBuf, String> {
    let d = dir_of(&o.name).ok_or("no Documents folder")?;
    let name = expand(&o.project_name, o, ep, true);
    let ed = create_unique_dir(&d.join("Projects"), &name).map_err(|e| e.to_string())?;
    for sub in EPISODE_DIRS {
        std::fs::create_dir_all(ed.join(sub)).map_err(|e| e.to_string())?;
    }
    let stem = ed.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
    if ep.season == o.season && ep.episode >= o.next_episode {
        o.next_episode = ep.episode + 1;
    }
    if o.registered && !o.register.contains(&stem) {
        o.register.push(stem.clone());
    }
    save(o)?;
    Ok(ed.join(format!("{stem}.tieproj")))
}

// ---------------------------------------------------------------------------
// The episode list, Sync, rename and delete (supervised)

/// One episode as the office lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Its project file (where it should be when missing).
    pub path: PathBuf,
    /// Its folder's name under Projects.
    pub folder: String,
    /// In the office's list but not on disk (moved, renamed or deleted).
    pub missing: bool,
    /// On disk but not in the office's list (Sync adds it).
    pub unlisted: bool,
}

/// The project file in an episode folder (any .tieproj there).
fn project_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tieproj")))
}

/// The office's episodes: its list (missing ones marked) and episodes found in
/// its folder that aren't listed yet. Offices without a list show the folder's.
pub fn entries(o: &Office) -> Vec<Entry> {
    let on_disk = episodes(&o.name);
    let folder_of = |p: &Path| p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !o.registered {
        return on_disk.iter().map(|p| Entry { path: p.clone(), folder: folder_of(p), missing: false, unlisted: false }).collect();
    }
    let projects = dir_of(&o.name).map(|d| d.join("Projects")).unwrap_or_default();
    let mut v: Vec<Entry> = Vec::new();
    // Listed ones, newest change first (missing ones after them).
    for p in &on_disk {
        let f = folder_of(p);
        let listed = o.register.contains(&f);
        v.push(Entry { path: p.clone(), folder: f, missing: false, unlisted: !listed });
    }
    for f in &o.register {
        if !v.iter().any(|e| &e.folder == f) {
            let d = projects.join(f);
            v.push(Entry { path: project_in(&d).unwrap_or_else(|| d.join(format!("{f}.tieproj"))), folder: f.clone(), missing: true, unlisted: false });
        }
    }
    v
}

/// Sync: the office's list becomes the episodes in its folder now (missing ones
/// leave it, unlisted ones join it). Returns (added, removed).
pub fn sync(o: &mut Office) -> Result<(usize, usize), String> {
    let found: Vec<String> = episodes(&o.name).iter().filter_map(|p| p.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned())).collect();
    let added = found.iter().filter(|f| !o.register.contains(f)).count();
    let removed = if o.registered { o.register.iter().filter(|f| !found.contains(f)).count() } else { 0 };
    o.register = found;
    o.register.sort();
    o.registered = true;
    save(o)?;
    Ok((added, removed))
}

/// Whether `phrase` is the office's supervisor pass phrase (true when none is set).
pub fn authorised(o: &Office, phrase: &str) -> bool {
    o.guard.is_empty() || super::passphrase::check(&o.guard, phrase)
}

/// Sends a file or folder to the Recycle Bin when Windows can (a local drive),
/// else deletes it for good (a network share has no Recycle Bin). Returns true
/// if it went to the Recycle Bin. (Tests always delete for good.)
pub fn remove(path: &Path) -> Result<bool, String> {
    if !path.exists() {
        return Err("it isn't there any more".into());
    }
    #[cfg(windows)]
    if !cfg!(test) && recycle(path) && !path.exists() {
        return Ok(true);
    }
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())?;
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(false)
}

#[cfg(windows)]
fn recycle(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    #[repr(C)]
    struct Op {
        hwnd: isize,
        func: u32,
        from: *const u16,
        to: *const u16,
        flags: u16,
        aborted: i32,
        mappings: isize,
        title: *const u16,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn SHFileOperationW(op: *mut Op) -> i32;
    }
    // A double-NUL-terminated list of one path.
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = Op {
        hwnd: 0,
        func: 3, // FO_DELETE
        from: from.as_ptr(),
        to: std::ptr::null(),
        flags: 0x0040 | 0x0010 | 0x0004 | 0x0400, // ALLOWUNDO | NOCONFIRMATION | SILENT | NOERRORUI
        aborted: 0,
        mappings: 0,
        title: std::ptr::null(),
    };
    // SAFETY: the struct and the path buffer live for the call.
    unsafe { SHFileOperationW(&mut op) == 0 && op.aborted == 0 }
}

/// Deletes an episode (its folder: project, backups, its own media and sounds)
/// and takes it off the office's list. Its finished exports stay. Returns
/// true if it went to the Recycle Bin.
pub fn delete_episode(o: &mut Office, e: &Entry) -> Result<bool, String> {
    let dir = dir_of(&o.name).ok_or("no offices folder")?.join("Projects").join(&e.folder);
    let recycled = if e.missing || !dir.exists() { false } else { remove(&dir)? };
    o.register.retain(|f| f != &e.folder);
    save(o)?;
    Ok(recycled)
}

/// The episode record in a project file's text, read (office, season, episode, title).
fn episode_line(text: &str) -> Option<(usize, EpisodeInfo)> {
    for (i, l) in text.lines().enumerate() {
        let mut it = l.split('\t');
        if it.next() != Some("episode") {
            continue;
        }
        let mut ep = EpisodeInfo::default();
        for kv in it {
            let Some((k, v)) = kv.split_once('=') else { continue };
            match k {
                "office" => ep.office = proj_unesc(v),
                "season" => ep.season = v.parse().unwrap_or(1),
                "episode" => ep.episode = v.parse().unwrap_or(0),
                "title" => ep.title = proj_unesc(v),
                _ => {}
            }
        }
        return Some((i, ep));
    }
    None
}

/// An episode's title as its project file has it.
pub fn episode_title(project: &Path) -> Option<String> {
    let text = std::fs::read_to_string(project).ok()?;
    episode_line(&text).map(|(_, ep)| ep.title)
}

/// The project file's escaping (\\ \t \n \r).
fn proj_esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
}

fn proj_unesc(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            o.push(c);
            continue;
        }
        match it.next() {
            Some('t') => o.push('\t'),
            Some('n') => o.push('\n'),
            Some('r') => o.push('\r'),
            Some(c) => o.push(c),
            None => {}
        }
    }
    o
}

/// Renames an episode: its new title goes into the project, and its folder,
/// project file and exports folder take the name the office gives it.
/// Returns the project file's new path.
pub fn rename_episode(o: &mut Office, e: &Entry, title: &str) -> Result<PathBuf, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("Give the episode a title".into());
    }
    if e.missing {
        return Err("It's missing: Sync first, or put it back".into());
    }
    let text = std::fs::read_to_string(&e.path).map_err(|e| e.to_string())?;
    let (line_no, mut ep) = episode_line(&text).unwrap_or((usize::MAX, EpisodeInfo { office: o.name.clone(), season: o.season, episode: 0, title: String::new() }));
    ep.title = title.to_string();
    // The project with its new title (only the episode line changes).
    let new_line = format!("episode\toffice={}\tseason={}\tepisode={}\ttitle={}", proj_esc(&ep.office), ep.season, ep.episode, proj_esc(&ep.title));
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    if line_no < lines.len() {
        lines[line_no] = new_line;
    } else {
        lines.push(new_line);
    }
    let mut new_text = lines.join("\n");
    if text.ends_with('\n') {
        new_text.push('\n');
    }
    let projects = dir_of(&o.name).ok_or("no offices folder")?.join("Projects");
    let old_dir = projects.join(&e.folder);
    let name = expand(&o.project_name, o, &ep, true);
    let new_dir = if safe_name(&name) == e.folder { old_dir.clone() } else { unique_dir(&projects, &name) };
    let stem = new_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
    crate::app::safe_write::write_atomic(&e.path, new_text).map_err(|e| e.to_string())?;
    if new_dir != old_dir {
        std::fs::rename(&old_dir, &new_dir).map_err(|e| format!("couldn't rename its folder (is it open somewhere?): {e}"))?;
        // Its exports folder follows when there is one.
        if let Some(ex) = dir_of(&o.name).map(|d| d.join("Exports")) {
            let (a, b) = (ex.join(&e.folder), ex.join(&stem));
            if a.is_dir() && !b.exists() {
                let _ = std::fs::rename(a, b); // best effort: the exports stay either way
            }
        }
    }
    let old_file = new_dir.join(e.path.file_name().unwrap_or_default());
    let new_file = new_dir.join(format!("{stem}.tieproj"));
    if old_file != new_file {
        std::fs::rename(&old_file, &new_file).map_err(|e| e.to_string())?;
    }
    if let Some(f) = o.register.iter_mut().find(|f| **f == e.folder) {
        *f = stem;
    } else if o.registered {
        o.register.push(stem);
    }
    save(o)?;
    Ok(new_file)
}

/// Deletes the office and everything in it. Returns true if it went to the Recycle Bin.
pub fn delete_office(o: &Office) -> Result<bool, String> {
    let dir = dir_of(&o.name).ok_or("no offices folder")?;
    if !dir.join(FILE).exists() {
        return Err("that folder isn't an office".into());
    }
    remove(&dir)
}

/// Where an episode's exports go, and the file name the office gives it.
pub fn export_path(o: &Office, ep: &EpisodeInfo, project: &Path, ext: &str) -> Option<PathBuf> {
    let d = dir_of(&o.name)?;
    let folder = project.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Exports".into());
    let dir = d.join("Exports").join(folder);
    // A folder that cannot be made: the Export window keeps its usual path, which it shows.
    std::fs::create_dir_all(&dir).ok()?;
    let stem = expand(&o.export_name, o, ep, false);
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem} {n}.{ext}"));
        n += 1;
    }
    Some(p)
}

/// True when `d` exists and is a directory (safe to hand to the file manager).
fn ensure_real_folder(d: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(d).map_err(|e| format!("couldn't open that folder: {e}"))?;
    if !meta.is_dir() {
        return Err("that path isn't a folder".into());
    }
    Ok(())
}

/// Opens a folder in the file manager.
///
/// The path must already be a directory. Explorer / xdg-open must not be given a
/// file (or a missing path): on Windows especially, a file argument is unsafe if
/// the path ever came from a shared office or another machine's listing.
pub fn open_folder(d: &Path) -> Result<(), String> {
    ensure_real_folder(d)?;
    // Unit / UI tests must never pop Explorer / xdg-open (desktop side effect).
    if cfg!(test) {
        return Ok(());
    }
    let prog = if cfg!(windows) { "explorer" } else { "xdg-open" };
    std::process::Command::new(prog).arg(d).spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    /// A file (or a missing path) must not be handed to the file manager.
    /// Checks only — never spawn Explorer / xdg-open from tests (desktop side effect).
    #[test]
    fn open_folder_refuses_a_file() {
        let f = std::env::temp_dir().join(format!("tiephoid-not-a-folder-{}", std::process::id()));
        std::fs::write(&f, b"x").unwrap();
        let err = super::ensure_real_folder(&f).unwrap_err();
        assert!(err.contains("isn't a folder"), "{err}");
        let _ = std::fs::remove_file(&f);
        assert!(super::ensure_real_folder(&f).is_err());
        let d = std::env::temp_dir().join(format!("tiephoid-is-a-folder-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let r = super::ensure_real_folder(&d);
        let _ = std::fs::remove_dir_all(&d);
        assert!(r.is_ok(), "{r:?}");
    }

    /// Network folders are told from local ones; each user's own file lists
    /// them (newest first), refreshed rather than duplicated.
    #[test]
    fn shared_folders_and_their_users() {
        assert!(!crate::platform::is_remote(&std::env::temp_dir()));
        assert!(crate::platform::is_remote(std::path::Path::new(r"\\server\Videos\Offices")));
        assert!(crate::platform::is_remote(std::path::Path::new("//server/Videos")));
        if let Some(d) = super::users_dir() {
            let _ = std::fs::remove_dir_all(&d);
        }
        super::sign_in("Sam Editor").unwrap();
        super::sign_in("Alex").unwrap();
        super::sign_in("Sam Editor").unwrap();
        let u = super::users();
        assert_eq!(u.len(), 2, "{u:?}");
        assert!(u.iter().any(|(n, _)| n == "Sam Editor") && u.iter().any(|(n, _)| n == "Alex"));
        assert!(super::sign_in("   ").is_err());
    }

    /// Many threads asking for the same folder name at once each get a
    /// folder of their own.
    #[test]
    fn unique_folders_are_claimed_once_each() {
        let parent = std::env::temp_dir().join(format!("tiephoid-unique-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let got = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..16 {
                s.spawn(|| {
                    let d = super::create_unique_dir(&parent, "S01E03 Pilot").unwrap();
                    got.lock().unwrap().push(d);
                });
            }
        });
        let mut got = got.into_inner().unwrap();
        got.sort();
        got.dedup();
        assert_eq!(got.len(), 16);
        assert!(got.iter().all(|d| d.is_dir()));
        assert!(got.contains(&parent.join("S01E03 Pilot")) && got.contains(&parent.join("S01E03 Pilot 16")));
        let _ = std::fs::remove_dir_all(&parent);
    }

    use super::*;

    #[test]
    fn names_follow_the_patterns() {
        let mut o = Office { name: "Dog Walking Daily".into(), ..Default::default() };
        let ep = EpisodeInfo { office: o.name.clone(), season: 2, episode: 3, title: "Getting: happy?".into() };
        let d = (2026, 11, 16);
        assert_eq!(expand_at(DEFAULT_PROJECT, &o, &ep, true, d), "E003 - Getting_ happy");
        assert_eq!(expand_at(DEFAULT_EXPORT, &o, &ep, false, d), "Getting_ happy_ E3 Dog Walking Daily");
        o.seasons = true;
        assert_eq!(expand_at(DEFAULT_PROJECT, &o, &ep, true, d), "S2E003 - Getting_ happy");
        // Brackets drop out when their token is empty.
        let none = EpisodeInfo { episode: 0, ..ep.clone() };
        assert_eq!(expand_at("{Title} [({S#E#})] {Date}", &o, &none, false, d), "Getting_ happy_ 2026-11-16");
        assert_eq!(expand_at("", &o, &ep, false, d), "Untitled");
        // Unknown tokens stay as typed.
        assert_eq!(expand_at("{Nope} x", &o, &ep, false, d), "{Nope} x");
        assert_eq!(expand_at("{Year}-{Month}-{Day}", &o, &ep, false, d), "2026-11-16");
        assert_eq!(expand_at("{Time}", &o, &ep, false, d).len(), 5, "HH-MM");
        assert!(token_help(&o, &ep).contains("{Year} = 20"));
    }

    #[test]
    fn office_saves_lists_and_makes_episodes() {
        let mut o = Office { name: "Test Series".into(), seasons: true, notes: "line one\nline two".into(), ..Default::default() };
        o.audio_tracks.push(("Mic".into(), true, true));
        let back = from_text(&to_text(&o)).unwrap();
        assert_eq!(back, o);
        let dir = save(&o).unwrap();
        assert!(OFFICE_DIRS.iter().all(|s| dir.join(s).is_dir()));
        assert!(list().iter().any(|x| x.name == "Test Series"));
        let ep = EpisodeInfo { office: o.name.clone(), season: 1, episode: next_free(&o), title: "Pilot".into() };
        let p = make_episode(&mut o, &ep).unwrap();
        assert_eq!(p.file_name().unwrap(), "S1E001 - Pilot.tieproj");
        assert!(EPISODE_DIRS.iter().all(|s| p.parent().unwrap().join(s).is_dir()));
        assert_eq!(o.next_episode, 2);
        std::fs::write(&p, "tiephoid-project\tversion=1\n").unwrap();
        assert_eq!(office_of(&p).as_deref(), Some("Test Series"));
        assert_eq!(episodes("Test Series"), vec![p.clone()]);
        assert!(episode_taken(&o, 1, 1));
        assert_eq!(next_free(&Office { next_episode: 1, ..o.clone() }), 2, "001 is taken");
        let e = export_path(&o, &ep, &p, "mp4").unwrap();
        assert!(e.ends_with("Exports/S1E001 - Pilot/Pilot S1E1 Test Series.mp4") || e.ends_with("Exports\\S1E001 - Pilot\\Pilot S1E1 Test Series.mp4"), "{}", e.display());
        let _ = std::fs::remove_dir_all(dir_of("Test Series").unwrap());
    }

    /// The supervisor's pass phrase and the episode list: saved and read back,
    /// missing episodes marked, Sync, rename and delete.
    #[test]
    fn supervised_list_sync_rename_and_delete() {
        let name = "Guard Test";
        let _ = std::fs::remove_dir_all(dir_of(name).unwrap());
        let mut o = Office { name: name.into(), guard: super::super::passphrase::make("open sesame"), ..Default::default() };
        assert!(o.registered, "new offices keep a list");
        save(&o).unwrap();
        let back = load(name).unwrap();
        assert_eq!(back, o, "pass phrase fingerprint and list round-trip");
        assert!(!to_text(&o).contains("sesame"), "the phrase itself is never saved");
        assert!(authorised(&back, "open sesame") && !authorised(&back, "open says me"));
        assert!(authorised(&Office { guard: String::new(), ..back.clone() }, "anything"), "no phrase set: nothing to check");
        // Older offices (no list) show their folder and get a list on their first Sync.
        let old = from_text("tiephoid-office 1\nname=Old\n").unwrap();
        assert!(!old.registered && old.guard.is_empty());

        // Two episodes, made by the office: both listed.
        let mk = |o: &mut Office, n: u32, t: &str| {
            let ep = EpisodeInfo { office: name.into(), season: 1, episode: n, title: t.into() };
            let p = make_episode(o, &ep).unwrap();
            std::fs::write(&p, format!("tiephoid-project\tversion=1\nepisode\toffice={name}\tseason=1\tepisode={n}\ttitle={t}\n")).unwrap();
            p
        };
        let p1 = mk(&mut o, 1, "Pilot");
        let p2 = mk(&mut o, 2, "Second");
        assert_eq!(o.register, vec!["E001 - Pilot".to_string(), "E002 - Second".to_string()]);
        let es = entries(&o);
        assert_eq!(es.len(), 2);
        assert!(es.iter().all(|e| !e.missing && !e.unlisted));

        // Deleted outside Tiephoid: marked missing until Sync.
        std::fs::remove_dir_all(p2.parent().unwrap()).unwrap();
        let es = entries(&o);
        let gone = es.iter().find(|e| e.folder == "E002 - Second").unwrap();
        assert!(gone.missing && gone.path.ends_with("E002 - Second.tieproj"));
        // Copied in by hand: listed as not in the list.
        let extra = dir_of(name).unwrap().join("Projects").join("Bonus");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join("Bonus.tieproj"), "tiephoid-project\tversion=1\n").unwrap();
        assert!(entries(&o).iter().any(|e| e.folder == "Bonus" && e.unlisted));
        assert_eq!(sync(&mut o).unwrap(), (1, 1), "one added, one missing removed");
        assert!(entries(&o).iter().all(|e| !e.missing && !e.unlisted));
        assert_eq!(load(name).unwrap().register.len(), 2, "saved");

        // Rename: title in the project, folder, file and exports folder follow.
        let ex = dir_of(name).unwrap().join("Exports").join("E001 - Pilot");
        std::fs::create_dir_all(&ex).unwrap();
        let e1 = entries(&o).into_iter().find(|e| e.path == p1).unwrap();
        let np = rename_episode(&mut o, &e1, "The real pilot").unwrap();
        assert!(np.ends_with("E001 - The real pilot/E001 - The real pilot.tieproj") || np.ends_with("E001 - The real pilot\\E001 - The real pilot.tieproj"), "{}", np.display());
        assert!(np.exists() && !p1.exists());
        assert_eq!(episode_title(&np).as_deref(), Some("The real pilot"));
        let text = std::fs::read_to_string(&np).unwrap();
        assert!(text.starts_with("tiephoid-project\tversion=1\n") && text.contains("\tepisode=1\t"), "only the title changed");
        assert!(dir_of(name).unwrap().join("Exports").join("E001 - The real pilot").is_dir() && !ex.exists());
        assert!(o.register.contains(&"E001 - The real pilot".to_string()) && !o.register.contains(&"E001 - Pilot".to_string()));
        let again = entries(&o).into_iter().find(|e| e.path == np).unwrap();
        assert!(rename_episode(&mut o, &again, "  ").is_err(), "a title is needed");

        // Delete an episode: its folder goes and it leaves the list.
        let e = entries(&o).into_iter().find(|e| e.path == np).unwrap();
        delete_episode(&mut o, &e).unwrap();
        assert!(!np.parent().unwrap().exists());
        assert!(entries(&o).iter().all(|x| x.folder != e.folder));
        // A plain file goes too (to the Recycle Bin outside tests).
        let f = dir_of(name).unwrap().join("loose.tieproj");
        std::fs::write(&f, "x").unwrap();
        remove(&f).unwrap();
        assert!(!f.exists() && remove(&f).is_err());
        // Delete the office: everything in it.
        delete_office(&o).unwrap();
        assert!(!dir_of(name).unwrap().exists());
    }
}
