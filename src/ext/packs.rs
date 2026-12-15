//! Extension packages: a folder with `extension.json` and one program.
//!
//! What was looked at is what runs: a package gets a fingerprint (SHA-256 over
//! every file) when its card is shown, the copy in the settings folder must
//! have the same one, and it is checked again each time before the extension
//! starts. A changed file means it doesn't start.

use super::json::{obj, s, Json};
use super::rules::{clean, one_line, only, Perms};
use crate::app::passphrase::sha256;
use std::path::{Path, PathBuf};

pub const MANIFEST: &str = "extension.json";
const MAX_FILES: usize = 200;
const MAX_BYTES: u64 = 64 << 20;
const MAX_DEPTH: usize = 6;

/// What an extension says about itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    /// Its own short name, a folder's name too: a-z, 0-9 and "-".
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub about: String,
    /// The program's file, right in the folder.
    pub program: String,
    pub needs: Perms,
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Manifest, String> {
        let v = Json::parse(text).map_err(|e| format!("{MANIFEST} can't be read: {e}"))?;
        Manifest::from_json(&v)
    }

    fn from_json(v: &Json) -> Result<Manifest, String> {
        only(v, &["format", "id", "name", "version", "publisher", "about", "program", "needs"]).map_err(|e| format!("{MANIFEST}: {e}"))?;
        if v.get("format").and_then(Json::num) != Some(1.0) {
            return Err("It was made for another version of Tiephoid (format 1 is the one known here)".into());
        }
        let line = |k: &str, max: usize| {
            let t = v.get(k).and_then(Json::str).map(|t| clean(&one_line(t), max + 1)).filter(|t| !t.is_empty()).ok_or(format!("{MANIFEST}: \"{k}\" is missing"))?;
            if t.chars().count() > max {
                return Err(format!("{MANIFEST}: \"{k}\" is longer than {max} characters"));
            }
            Ok(t)
        };
        let m = Manifest {
            id: line("id", 40)?,
            name: line("name", 40)?,
            version: line("version", 20)?,
            publisher: line("publisher", 60)?,
            about: line("about", 300)?,
            program: line("program", 60)?,
            needs: v.get("needs").and_then(Perms::from_json).ok_or(format!("{MANIFEST}: \"needs\" is a list of what it may ask for (timeline, words, sound, suggest, setup, network)"))?,
        };
        if !good_id(&m.id) {
            return Err(format!("{MANIFEST}: \"id\" is 3 to 40 of a-z, 0-9 and -"));
        }
        let plain = m.program.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) && !m.program.starts_with('.') && !m.program.contains("..");
        if !plain || (cfg!(windows) && !m.program.to_ascii_lowercase().ends_with(".exe")) {
            return Err(format!("{MANIFEST}: \"program\" is the name of a program file in the same folder"));
        }
        Ok(m)
    }

    fn json(&self) -> Json {
        obj([
            ("format", Json::Num(1.0)),
            ("id", s(&*self.id)),
            ("name", s(&*self.name)),
            ("version", s(&*self.version)),
            ("publisher", s(&*self.publisher)),
            ("about", s(&*self.about)),
            ("program", s(&*self.program)),
            ("needs", self.needs.json()),
        ])
    }
}

fn good_id(id: &str) -> bool {
    // (Names Windows keeps for devices can't be folders there.)
    let device = ["con", "prn", "aux", "nul"].contains(&id) || (id.len() == 4 && (id.starts_with("com") || id.starts_with("lpt")));
    (3..=40).contains(&id.len()) && !device && !id.starts_with('-') && !id.ends_with('-') && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A package looked through, not installed yet.
#[derive(Clone, Debug)]
pub struct Pack {
    pub dir: PathBuf,
    pub m: Manifest,
    files: Vec<String>,
    pub hash: String,
}

/// The files under `dir` ("a/b"), in order. Links, and anything that isn't a
/// plain file or folder, refuse the package.
fn files(dir: &Path) -> Result<Vec<(String, u64)>, String> {
    let mut out = Vec::new();
    let mut total = 0;
    let mut todo = vec![(dir.to_path_buf(), String::new(), 0)];
    while let Some((d, pre, depth)) = todo.pop() {
        for e in std::fs::read_dir(&d).map_err(|e| format!("The folder can't be read: {e}"))? {
            let e = e.map_err(|e| e.to_string())?;
            let name = e.file_name().into_string().map_err(|_| "A file's name isn't plain text")?;
            let m = std::fs::symlink_metadata(e.path()).map_err(|e| e.to_string())?;
            let rel = format!("{pre}{name}");
            if m.is_dir() {
                if depth >= MAX_DEPTH {
                    return Err("Its folders are nested too deep".into());
                }
                todo.push((e.path(), format!("{rel}/"), depth + 1));
            } else if m.is_file() {
                total += m.len();
                out.push((rel, m.len()));
                if out.len() > MAX_FILES || total > MAX_BYTES {
                    return Err(format!("It is too big for an extension (at most {MAX_FILES} files and {} MB)", MAX_BYTES >> 20));
                }
            } else {
                return Err(format!("\"{}\" is a link: an extension holds plain files only", clean(&rel, 80)));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// The fingerprint of the files: their names, lengths and contents.
fn fingerprint(dir: &Path, list: &[(String, u64)]) -> Result<String, String> {
    let mut all = Vec::new();
    for (f, _) in list {
        let data = std::fs::read(dir.join(f)).map_err(|e| format!("\"{}\" can't be read: {e}", clean(f, 80)))?;
        if data.len() as u64 > MAX_BYTES {
            return Err("A file grew while it was read".into());
        }
        all.extend_from_slice(&(f.len() as u64).to_le_bytes());
        all.extend_from_slice(f.as_bytes());
        all.extend_from_slice(&(data.len() as u64).to_le_bytes());
        all.extend_from_slice(&sha256(&data));
    }
    Ok(sha256(&all).iter().map(|b| format!("{b:02x}")).collect())
}

/// Looks through a folder that should hold an extension. Runs nothing, changes nothing.
pub fn look(dir: &Path) -> Result<Pack, String> {
    let mf = dir.join(MANIFEST);
    let m = std::fs::symlink_metadata(&mf).map_err(|_| format!("There is no {MANIFEST} in that folder"))?;
    if !m.is_file() || m.len() > 16 * 1024 {
        return Err(format!("{MANIFEST} isn't a plain, short file"));
    }
    let m = Manifest::parse(&std::fs::read_to_string(&mf).map_err(|e| format!("{MANIFEST} can't be read: {e}"))?)?;
    let list = files(dir)?;
    if !list.iter().any(|(f, _)| *f == m.program) {
        return Err(format!("Its program \"{}\" isn't in the folder", m.program));
    }
    let hash = fingerprint(dir, &list)?;
    Ok(Pack { dir: dir.to_path_buf(), m, files: list.into_iter().map(|(f, _)| f).collect(), hash })
}

/// An extension in the settings folder, as it was accepted.
#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    pub m: Manifest,
    pub hash: String,
    /// Started with Tiephoid.
    pub on: bool,
    /// What it may do (never more than it said it needs).
    pub allow: Perms,
}

/// Everything remembered about extensions. Anything wrong in the file: all off.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Store {
    /// The main switch.
    pub on: bool,
    /// What a program that connects with the code may do.
    pub guest: Perms,
    pub list: Vec<Installed>,
}

/// Where extensions live: the settings folder / extensions.
pub fn home() -> Option<PathBuf> {
    crate::app::prefs::config_dir().map(|d| d.join("extensions"))
}

impl Store {
    pub fn read(home: &Path) -> Store {
        let text = match crate::app::safe_write::read_text_limited(home.join("accepted.json"), 1 << 20) {
            Ok(t) => t,
            Err(_) => return Store::default(), // none accepted yet (or unreadable: all off)
        };
        Json::parse(&text).ok().and_then(|v| Store::from_json(&v)).unwrap_or_default()
    }

    fn from_json(v: &Json) -> Option<Store> {
        let mut out = Store { on: v.get("on")?.bool()?, guest: Perms::from_json(v.get("guest")?)?, list: Vec::new() };
        for x in v.get("list")?.arr()? {
            let m = Manifest::from_json(x.get("is")?).ok()?;
            let hash = x.get("hash")?.str()?.to_string();
            let allow = Perms::from_json(x.get("allow")?)?.and(m.needs);
            if hash.len() != 64 || out.list.iter().any(|o: &Installed| o.m.id == m.id) {
                return None;
            }
            out.list.push(Installed { m, hash, on: x.get("on")?.bool()?, allow });
        }
        Some(out)
    }

    pub fn write(&self, home: &Path) -> Result<(), String> {
        let list = self.list.iter().map(|i| obj([("is", i.m.json()), ("hash", s(&*i.hash)), ("on", Json::Bool(i.on)), ("allow", i.allow.json())])).collect();
        let v = obj([("on", Json::Bool(self.on)), ("guest", self.guest.json()), ("list", Json::Arr(list))]);
        std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
        crate::app::safe_write::write_atomic(home.join("accepted.json"), v.text().as_bytes()).map_err(|e| e.to_string())
    }

    /// Puts a package that was looked at and accepted into the settings folder
    /// (in place of an older one with the same id). It starts switched off.
    pub fn install(&mut self, home: &Path, p: &Pack) -> Result<(), String> {
        let (new, to) = (home.join(format!("{}.new", p.m.id)), home.join(&p.m.id));
        let copy = || -> Result<(), String> {
            let _ = std::fs::remove_dir_all(&new); // left over from a copy that stopped half way
            for f in &p.files {
                let t = new.join(f);
                if let Some(d) = t.parent() {
                    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
                }
                std::fs::copy(p.dir.join(f), &t).map_err(|e| format!("\"{}\" couldn't be copied: {e}", clean(f, 80)))?;
            }
            // The copy must be what was looked at.
            let got = look(&new)?;
            if got.hash != p.hash || got.m != p.m {
                return Err("The folder changed after it was looked at: look at it again".into());
            }
            if to.exists() {
                std::fs::remove_dir_all(&to).map_err(|e| format!("The old version couldn't be taken out: {e}"))?;
            }
            std::fs::rename(&new, &to).map_err(|e| e.to_string())
        };
        let r = copy();
        if r.is_err() {
            let _ = std::fs::remove_dir_all(&new); // nothing half-copied stays
            return r;
        }
        // (Not signed: switched off, and allowed only what the person ticks.)
        let allow = self.list.iter().find(|i| i.m.id == p.m.id).map_or(Perms::default(), |i| i.allow.and(p.m.needs));
        self.list.retain(|i| i.m.id != p.m.id);
        self.list.push(Installed { m: p.m.clone(), hash: p.hash.clone(), on: false, allow });
        self.list.sort_by_key(|a| a.m.name.to_lowercase());
        self.write(home)
    }

    pub fn remove(&mut self, home: &Path, id: &str) -> Result<(), String> {
        if !good_id(id) {
            return Err("there is no such extension".into());
        }
        // Forgotten first: even if a file stays behind, it can't start any more.
        self.list.retain(|i| i.m.id != id);
        self.write(home)?;
        match std::fs::remove_dir_all(home.join(id)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("It is off and forgotten, but its folder couldn't be deleted: {e}")),
            _ => Ok(()),
        }
    }
}

/// The folder of an accepted extension, if its files are still the accepted ones.
pub fn checked(home: &Path, i: &Installed) -> Result<PathBuf, String> {
    let dir = home.join(&i.m.id);
    let now = look(&dir)?;
    if now.hash != i.hash || now.m != i.m {
        return Err("Its files changed since you accepted it, so it wasn't started. Add it again if you trust the change".into());
    }
    Ok(dir)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::ext::rules::Perm;

    pub fn folder(what: &str) -> PathBuf {
        let d = home().unwrap().join(format!("test-{what}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    pub fn manifest(id: &str, needs: &str) -> String {
        format!(r#"{{"format":1,"id":"{id}","name":"Sample","version":"1.0","publisher":"Me","about":"Does little.","program":"sample.exe","needs":{needs}}}"#)
    }

    /// A package to look at (a newer version of one that is installed).
    pub fn shown() -> (Pack, Perms) {
        let m = Manifest::parse(&manifest("chapters", r#"["timeline","words","suggest","network"]"#).replace("Sample", "Chapter finder").replace("1.0", "1.1")).unwrap();
        (Pack { dir: PathBuf::new(), m, files: Vec::new(), hash: "ab".repeat(32) }, Perms::default())
    }

    #[test]
    fn manifests_are_strict() {
        let good = manifest("my-ext", r#"["timeline"]"#);
        let m = Manifest::parse(&good).unwrap();
        assert_eq!(Manifest::from_json(&m.json()), Ok(m));
        for (a, b) in [("my-ext", "My Ext"), ("my-ext", "../x"), ("my-ext", "nul"), ("my-ext", "com1"), ("sample.exe", "../sample.exe"), ("sample.exe", "a\\\\b.exe"), ("sample.exe", "c:x.exe"), ("\"format\":1", "\"format\":2"), ("timeline", "files"), ("\"name\"", "\"extra\""), ("Does little.", "")] {
            assert!(Manifest::parse(&good.replace(a, b)).is_err(), "{a} -> {b}");
        }
    }

    #[test]
    fn install_check_and_remove() {
        let (from, at) = (folder("pack"), folder("home"));
        std::fs::write(from.join(MANIFEST), manifest("my-ext", r#"["timeline","network"]"#)).unwrap();
        assert!(look(&from).unwrap_err().contains("isn't in the folder"));
        std::fs::write(from.join("sample.exe"), b"one").unwrap();
        std::fs::create_dir_all(from.join("data/deep")).unwrap();
        std::fs::write(from.join("data/deep/a.txt"), b"a").unwrap();
        let p = look(&from).unwrap();
        let mut st = Store { on: true, ..Default::default() };
        st.install(&at, &p).unwrap();
        assert!(!st.list[0].on && st.list[0].allow == Perms::default(), "off, and allowed nothing yet");
        assert!(checked(&at, &st.list[0]).is_ok());
        st.list[0].allow = Perms::of(&[Perm::Timeline, Perm::Words]);
        st.write(&at).unwrap();
        let back = Store::read(&at);
        assert_eq!(back.list[0].allow.list(), [Perm::Timeline], "never more than it said it needs");
        // A changed file: not started. Changed after looking: not installed.
        std::fs::write(at.join("my-ext/sample.exe"), b"two").unwrap();
        assert!(checked(&at, &st.list[0]).unwrap_err().contains("changed"));
        std::fs::write(from.join("data/deep/a.txt"), b"b").unwrap();
        assert!(st.clone().install(&at, &p).unwrap_err().contains("changed"));
        assert!(!at.join("my-ext.new").exists());
        std::fs::write(from.join("more"), b"").unwrap();
        assert_ne!(look(&from).unwrap().hash, p.hash);
        st.remove(&at, "my-ext").unwrap();
        assert!(!at.join("my-ext").exists() && Store::read(&at).list.is_empty());
        assert!(st.remove(&at, "..").is_err());
        // A damaged list: everything off.
        std::fs::write(at.join("accepted.json"), b"{\"on\":true,\"list\":[{}]}").unwrap();
        assert_eq!(Store::read(&at), Store::default());
        let _ = (std::fs::remove_dir_all(&from), std::fs::remove_dir_all(&at));
    }
}
