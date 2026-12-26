// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Saving a file so that a crash, a power cut or a failed write never leaves
//! it half-written: the new contents go to a temporary file next to it, are
//! forced to the disk, and only then replace the old file in one step (a
//! rename within the folder). Until that rename the previous file is
//! untouched; after it, the new one is complete.
//!
//! Used for everything Tiephoid keeps of the user's (projects, offices,
//! autosaves, preferences, layouts). Same arguments as `std::fs::write`.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `data` to `path` atomically (see the module notes).
pub fn write_atomic(path: impl AsRef<Path>, data: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_staged(path.as_ref(), data.as_ref(), None)
}

/// Projects (and their autosaves) larger than this aren't read: a normal
/// one is well under 1 MB, so this only stops a wrong or damaged file from
/// being pulled into memory whole.
pub const MAX_PROJECT_BYTES: u64 = 256 << 20;
/// The same for an office file (settings and the episode list).
pub const MAX_OFFICE_BYTES: u64 = 16 << 20;

/// Reads a text file of at most `max` bytes (an error past that, before
/// anything is read).
pub fn read_text_limited(path: impl AsRef<Path>, max: u64) -> std::io::Result<String> {
    use std::io::Read;
    let f = std::fs::File::open(path.as_ref())?;
    let len = f.metadata()?.len();
    if len > max {
        return Err(std::io::Error::other(format!("the file is too large ({} MB; at most {} MB)", len >> 20, max >> 20)));
    }
    let mut s = String::with_capacity(len as usize);
    // (Also bounded if the file grows while it is read.)
    f.take(max + 1).read_to_string(&mut s)?;
    if s.len() as u64 > max {
        return Err(std::io::Error::other("the file is too large"));
    }
    Ok(s)
}

/// Where a test makes the save fail.
#[derive(Clone, Copy, PartialEq, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
enum FailAt {
    /// Part-way through writing the temporary file.
    Writing,
    /// The temporary file complete, before it replaces the old one.
    BeforeReplace,
}

/// A temporary name in the same folder (so the rename stays on one disk),
/// unique to this process and save: two saves at once never share one.
fn temp_name(path: &Path) -> std::io::Result<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?;
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = format!(".{}.{}-{n}.tmp", name.to_string_lossy(), std::process::id());
    Ok(match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.join(tmp),
        _ => PathBuf::from(tmp),
    })
}

#[cfg(test)]
thread_local! {
    /// Files this thread has written (the test that nothing is written while working).
    pub static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn write_staged(path: &Path, data: &[u8], fail: Option<FailAt>) -> std::io::Result<()> {
    #[cfg(test)]
    WRITES.with(|w| w.set(w.get() + 1));
    let tmp = temp_name(path)?;
    let injected = |at: FailAt| -> std::io::Result<()> {
        if fail == Some(at) {
            Err(std::io::Error::other(format!("test failure at {at:?}")))
        } else {
            Ok(())
        }
    };
    let r = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        if fail == Some(FailAt::Writing) {
            f.write_all(&data[..data.len() / 2])?;
            injected(FailAt::Writing)?;
        }
        f.write_all(data)?;
        // On the disk before it can replace anything.
        f.sync_all()?;
        drop(f);
        injected(FailAt::BeforeReplace)?;
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return r;
    }
    // The rename itself on the disk too (Linux: the folder's entry; Windows
    // makes it durable with the file).
    #[cfg(unix)]
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Ok(dir) = std::fs::File::open(d) {
            let _ = dir.sync_all();
        }
    }
    remove_stale(path);
    Ok(())
}

/// Temporary files of earlier saves of `path` that never finished (the
/// program was stopped part-way): removed once they are an hour old, so a
/// save still running elsewhere (another Tiephoid on a shared drive) keeps
/// its own.
fn remove_stale(path: &Path) {
    let (Some(name), dir) = (path.file_name(), path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))) else { return };
    let prefix = format!(".{}.", name.to_string_lossy());
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !(n.starts_with(&prefix) && n.ends_with(".tmp")) {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 3600);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tiephoid-safe-write-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn temps(d: &Path) -> usize {
        std::fs::read_dir(d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".tmp")).count()
    }

    #[test]
    fn writes_new_and_replaces_existing_files() {
        let d = dir("replace");
        let p = d.join("office.tieoff");
        write_atomic(&p, "first").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "first");
        write_atomic(&p, "second, longer").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "second, longer");
        write_atomic(&p, "").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "");
        assert_eq!(temps(&d), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A save that fails at any stage leaves the previous file exactly as it
    /// was, and no temporary file behind.
    #[test]
    fn a_failed_save_keeps_the_previous_file() {
        let d = dir("fail");
        let p = d.join("office.tieoff");
        write_atomic(&p, "the good version\n").unwrap();
        for at in [FailAt::Writing, FailAt::BeforeReplace] {
            assert!(write_staged(&p, b"a new version that never lands\n", Some(at)).is_err());
            assert_eq!(std::fs::read_to_string(&p).unwrap(), "the good version\n", "{at:?}");
            assert_eq!(temps(&d), 0, "{at:?}");
        }
        // Into a folder that isn't there: an error, nothing made.
        assert!(write_atomic(d.join("missing").join("x.tieoff"), "x").is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Saves from several threads at once each land whole: the file always
    /// holds one complete version.
    #[test]
    fn concurrent_saves_never_mix() {
        let d = dir("concurrent");
        let p = d.join("p.tieproj");
        let versions: Vec<String> = (0..8).map(|t| format!("v{t}\n").repeat(20_000)).collect();
        std::thread::scope(|s| {
            for v in &versions {
                let p = &p;
                s.spawn(move || {
                    for _ in 0..5 {
                        // (Windows may refuse a rename while another replaces
                        // the same file: that save fails, the file stays whole.)
                        let _ = write_atomic(p, v);
                    }
                });
            }
        });
        let got = std::fs::read_to_string(&p).unwrap();
        assert!(versions.contains(&got));
        assert_eq!(temps(&d), 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// One complete version's text: its number, a body, and the body's length
    /// at the end (a cut-off or mixed file can't pass `whole`).
    fn version_text(i: u64) -> String {
        let body = format!("version {i}
").repeat(5000 + (i as usize % 7) * 3000);
        format!("{body}end {}
", body.len())
    }
    fn whole(t: &str) -> bool {
        let Some(k) = t.trim_end().rfind("end ") else { return false };
        t[k + 4..].trim().parse::<usize>().is_ok_and(|n| n == k)
    }

    /// Run by `a_killed_save_leaves_a_whole_file` as a separate process:
    /// saves versions of one file until it is stopped.
    #[test]
    #[ignore]
    fn child_saves_forever() {
        let Ok(p) = std::env::var("TIEPHOID_CHILD_SAVE") else { return };
        for i in 0..u64::MAX {
            let _ = write_atomic(&p, version_text(i));
        }
    }

    /// The program stopped at any moment of a save (the process killed): the
    /// file is always one complete version, never cut off or empty.
    #[test]
    fn a_killed_save_leaves_a_whole_file() {
        let d = dir("killed");
        let p = d.join("project.tieproj");
        write_atomic(&p, version_text(0)).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut seed = 0x9E37_79B9u64;
        for round in 0..10 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let wait = 40 + (seed >> 33) % 260;
            let mut child = std::process::Command::new(&exe)
                .args(["--exact", "app::safe_write::tests::child_saves_forever", "--ignored", "--test-threads=1"])
                .env("TIEPHOID_CHILD_SAVE", &p)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(std::time::Duration::from_millis(wait));
            let _ = child.kill();
            let _ = child.wait();
            let t = std::fs::read_to_string(&p).unwrap();
            assert!(whole(&t), "round {round} (killed after {wait} ms): the file is cut off or mixed ({} bytes)", t.len());
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Free space is known for a folder and for a file not yet written in it.
    #[test]
    fn free_space_is_known() {
        let d = std::env::temp_dir();
        let a = crate::platform::free_space(&d).expect("free space of the temp folder");
        assert!(a > 0);
        let b = crate::platform::free_space(&d.join("not-yet").join("export.mp4")).expect("for a file to come");
        assert!(b > 0);
    }

    #[test]
    fn reading_is_limited() {
        let d = dir("limit");
        let p = d.join("big.tieproj");
        std::fs::write(&p, "x".repeat(5000)).unwrap();
        assert_eq!(read_text_limited(&p, 5000).unwrap().len(), 5000);
        assert!(read_text_limited(&p, 4999).is_err());
        assert!(read_text_limited(d.join("none"), 10).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A temporary file left by a save that was cut off goes once it is old;
    /// a recent one (a save running elsewhere) stays.
    #[test]
    fn stale_temporary_files_are_cleaned_up() {
        let d = dir("stale");
        let p = d.join("office.tieoff");
        let old = d.join(".office.tieoff.999-0.tmp");
        let recent = d.join(".office.tieoff.999-1.tmp");
        std::fs::write(&old, "half").unwrap();
        std::fs::write(&recent, "half").unwrap();
        let f = std::fs::File::options().write(true).open(&old).unwrap();
        f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7200)).unwrap();
        drop(f);
        write_atomic(&p, "ok").unwrap();
        assert!(!old.exists());
        assert!(recent.exists());
        let _ = std::fs::remove_dir_all(&d);
    }
}
