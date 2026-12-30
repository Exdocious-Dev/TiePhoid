// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What reading a whole media file found out, kept on disk so the file need
//! not be read again: where its key frames are, and per sound stream its
//! waveform overview and where each packet is. Opening a project again then
//! takes moments instead of a read of every file (a three-hour recording is
//! over 10 GB).
//!
//! Each entry belongs to a file as it is now (its path, length and last
//! change): a file that changes gets a new entry and the old one is no longer
//! used. The folder is kept under a size limit (Preferences > Performance),
//! the entries used longest ago removed first. Each entry is written once,
//! when the file is first read, and after that only read.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &[u8; 8] = b"TIESCAN1";
const EXT: &str = "tiescan";

/// The size limit in bytes.
static CAP: AtomicU64 = AtomicU64::new(2 << 30);

/// Sets the size limit (Preferences).
pub fn set_cap_bytes(b: u64) {
    CAP.store(b.max(16 << 20), Ordering::Relaxed);
}

/// Files being read right now by a pass that keeps their key frames too.
static READING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static READ_DONE: std::sync::Condvar = std::sync::Condvar::new();

/// While held, `path` is being read through by a pass that keeps what it
/// finds (key frames included); others wait for it rather than read it too.
pub struct Reading(PathBuf);

pub fn reading(path: &Path) -> Reading {
    let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    READING.lock().unwrap_or_else(|e| e.into_inner()).push(p.clone());
    Reading(p)
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut v = READING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = v.iter().position(|p| *p == self.0) {
            v.swap_remove(i);
        }
        READ_DONE.notify_all();
    }
}

/// Waits while another pass is reading `path` (what it keeps is then here).
pub fn wait_for_reading(path: &Path) {
    let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut v = READING.lock().unwrap_or_else(|e| e.into_inner());
    while v.contains(&p) {
        v = READ_DONE.wait(v).unwrap_or_else(|e| e.into_inner());
    }
}

/// Earlier test runs leave a folder each; ones untouched for an hour are
/// from runs that have finished, so the first use in a run clears them.
#[cfg(test)]
fn sweep_old_test_dirs() {
    let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) else { return };
    let mine = format!("tiephoid-test-cache-{}", std::process::id());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with("tiephoid-test-cache-") || name == mine {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() > 3600);
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Where the entries live: a Cache folder in Tiephoid's local data (beside
/// the program for a portable copy). Tests use a folder of their own.
pub fn dir() -> Option<PathBuf> {
    #[cfg(test)]
    {
        static SWEPT: std::sync::Once = std::sync::Once::new();
        SWEPT.call_once(sweep_old_test_dirs);
        Some(TEST_DIR.with(|d| d.borrow().clone()).unwrap_or_else(|| std::env::temp_dir().join(format!("tiephoid-test-cache-{}", std::process::id()))))
    }
    #[cfg(not(test))]
    {
        if let Some(d) = crate::platform::install::data_beside() {
            return Some(d.join("Cache"));
        }
        #[cfg(windows)]
        {
            std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join("Tiephoid").join("Cache"))
        }
        #[cfg(not(windows))]
        {
            std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
                .map(|d| d.join("tiephoid"))
        }
    }
}

#[cfg(test)]
thread_local! {
    /// A test's own folder (others running beside it keep theirs).
    static TEST_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// The file as it is now: its full path, length and last change.
fn identity(path: &Path) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Some(format!("{}|{}|{}", p.display(), m.len(), t.as_nanos()))
}

fn entry(id: &str, what: &str) -> Option<PathBuf> {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes().chain(what.bytes()) {
        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
    Some(dir()?.join(format!("{h:016x}-{what}.{EXT}")))
}

/// What was kept as `what` (e.g. "keys0") for `path`, if it is still the same file.
pub fn load(path: &Path, what: &str) -> Option<Vec<u8>> {
    let id = identity(path)?;
    let file = entry(&id, what)?;
    let d = std::fs::read(&file).ok()?;
    let mut r = R::new(d.get(MAGIC.len()..)?);
    if !d.starts_with(MAGIC) || r.bytes()? != id.as_bytes() {
        return None;
    }
    let body = r.rest().to_vec();
    // Used now: the last to go when the folder is trimmed.
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&file) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
    Some(body)
}

/// Keeps `body` as `what` for `path`, then trims the folder to its limit.
pub fn store(path: &Path, what: &str, body: &[u8]) {
    let (Some(id), Some(d)) = (identity(path), dir()) else { return };
    let Some(file) = entry(&id, what) else { return };
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    let mut w = W(MAGIC.to_vec());
    w.bytes(id.as_bytes());
    w.0.extend_from_slice(body);
    let part = file.with_extension("part");
    if std::fs::write(&part, &w.0).is_ok() && std::fs::rename(&part, &file).is_err() {
        let _ = std::fs::remove_file(&part);
    }
    trim(CAP.load(Ordering::Relaxed));
}

/// The entries: (path, size, last used).
fn entries() -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let Some(d) = dir() else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(d) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == EXT))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.len(), m.modified().unwrap_or(std::time::UNIX_EPOCH)))
        })
        .collect()
}

/// Removes the entries used longest ago until the rest fit in `cap` bytes.
fn trim(cap: u64) {
    let mut all = entries();
    let mut total: u64 = all.iter().map(|e| e.1).sum();
    all.sort_by_key(|e| e.2);
    for (p, n, _) in all {
        if total <= cap {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= n;
        }
    }
}

/// How many entries there are and how much space they take.
pub fn usage() -> (usize, u64) {
    let all = entries();
    (all.len(), all.iter().map(|e| e.1).sum())
}

/// Removes every entry (each file is read again the next time it is opened).
pub fn clear() {
    for (p, ..) in entries() {
        let _ = std::fs::remove_file(p);
    }
}

/// Writes numbers compactly (small numbers in one byte).
pub struct W(pub Vec<u8>);

impl W {
    pub fn new() -> W {
        W(Vec::new())
    }
    pub fn u(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push(v as u8 | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }
    pub fn i(&mut self, v: i64) {
        self.u(((v << 1) ^ (v >> 63)) as u64);
    }
    pub fn f(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bytes(&mut self, b: &[u8]) {
        self.u(b.len() as u64);
        self.0.extend_from_slice(b);
    }
}

impl Default for W {
    fn default() -> Self {
        W::new()
    }
}

/// Reads what `W` wrote; None where the data runs out.
pub struct R<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> R<'a> {
    pub fn new(d: &'a [u8]) -> R<'a> {
        R { d, p: 0 }
    }
    pub fn u(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for sh in (0..64).step_by(7) {
            let b = *self.d.get(self.p)?;
            self.p += 1;
            v |= ((b & 0x7F) as u64) << sh;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    pub fn i(&mut self) -> Option<i64> {
        let v = self.u()?;
        Some((v >> 1) as i64 ^ -((v & 1) as i64))
    }
    pub fn f(&mut self) -> Option<f64> {
        let b = self.d.get(self.p..self.p + 8)?;
        self.p += 8;
        Some(f64::from_le_bytes(b.try_into().ok()?))
    }
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.u()? as usize;
        let b = self.d.get(self.p..self.p.checked_add(n)?)?;
        self.p += n;
        Some(b)
    }
    fn rest(&self) -> &'a [u8] {
        &self.d[self.p.min(self.d.len())..]
    }
    pub fn done(&self) -> bool {
        self.p == self.d.len()
    }
}

/// Bytes `len` at `pos` of `path`.
pub fn read_at(path: &Path, pos: u64, len: u32) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(pos))?;
    let mut b = vec![0u8; len as usize];
    f.read_exact(&mut b)?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_belong_to_the_file_as_it_is_and_the_folder_keeps_its_limit() {
        let d = std::env::temp_dir().join(format!("tiephoid-test-cache-own-{}", std::process::id()));
        TEST_DIR.with(|t| *t.borrow_mut() = Some(d.clone()));
        let src = d.with_extension("src");
        std::fs::write(&src, b"one").unwrap();
        let mut w = W::new();
        for v in [0i64, 1, -1, 300, -70000, i64::MAX / 3] {
            w.i(v);
        }
        w.f(2.5);
        w.bytes(b"abc");
        store(&src, "t", &w.0);
        let got = load(&src, "t").unwrap();
        let mut r = R::new(&got);
        for v in [0i64, 1, -1, 300, -70000, i64::MAX / 3] {
            assert_eq!(r.i(), Some(v));
        }
        assert_eq!((r.f(), r.bytes()), (Some(2.5), Some(&b"abc"[..])));
        assert!(r.done() && load(&src, "other").is_none());
        // The file changes: what was kept for it is not used.
        std::fs::write(&src, b"longer").unwrap();
        assert!(load(&src, "t").is_none());
        // Over the limit: the entry used longest ago goes first.
        for k in 0..4 {
            store(&src, &format!("big{k}"), &vec![7u8; 1000]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(load(&src, "big0").is_some());
        std::thread::sleep(std::time::Duration::from_millis(20));
        trim(2500);
        assert!(load(&src, "big0").is_some() && load(&src, "big3").is_some());
        assert!(load(&src, "big1").is_none() && load(&src, "big2").is_none());
        clear();
        assert_eq!(usage().0, 0);
        let _ = std::fs::remove_file(&src);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Opening a file again with what was kept gives exactly what reading it
    /// gave: the sound (AAC) and the key frames (MP4 and MKV).
    #[test]
    fn what_is_kept_gives_the_same_as_reading_the_file() {
        use std::sync::atomic::{AtomicBool, AtomicU32};
        let d = std::env::temp_dir().join(format!("tiephoid-test-cache-same-{}", std::process::id()));
        TEST_DIR.with(|t| *t.borrow_mut() = Some(d.clone()));
        let fx = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs");
        let aac = fx.join("aac.m4a");
        let decode = || crate::media::audio::decode_stream(&aac, 0, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        let read = |p: &crate::media::audio::Pcm| {
            let mut v = vec![0i16; (p.frames() + 4000) * 2];
            p.read(-2000, &mut v);
            v
        };
        let fresh = decode();
        assert_eq!(usage().0, 1, "kept after the first read");
        let kept = decode();
        assert!(fresh.reads_from_file() && kept.reads_from_file());
        assert_eq!((kept.frames(), &kept.peaks), (fresh.frames(), &fresh.peaks));
        assert_eq!(read(&kept), read(&fresh));
        for name in ["h264.mp4", "av1.mkv", "hevc.mp4", "vp9.webm", "vp8.webm"] {
            let f = fx.join(name);
            let s = crate::media::probe(&f).unwrap().video().unwrap().index;
            let a = crate::media::video::build_key_index(&f, s).unwrap();
            let b = crate::media::video::build_key_index(&f, s).unwrap();
            assert!(!a.times.is_empty() && a.data.is_empty() && b.data.is_empty(), "{name}");
            assert_eq!((&a.times, &a.offsets), (&b.times, &b.offsets), "{name}");
            for i in 0..a.times.len() {
                assert_eq!(a.key_data(i).unwrap(), b.key_data(i).unwrap(), "{name} key {i}");
            }
        }
        assert_eq!(usage().0, 6);
        clear();
        // One read for both: the sound's pass keeps the key frames, exactly
        // as the picture's own pass finds them.
        for name in ["av_aac.mp4", "av_aac.mkv"] {
            let f = fx.join(name);
            let info = crate::media::probe(&f).unwrap();
            let (v, a) = (info.video().unwrap().index, info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Audio).unwrap().index);
            let own = crate::media::video::build_key_index(&f, v).unwrap();
            clear();
            let pcm = crate::media::audio::decode_stream(&f, a, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
            assert!(pcm.reads_from_file() && load(&f, &format!("keys{v}")).is_some(), "{name}: kept by the sound's pass");
            let kept = crate::media::video::build_key_index(&f, v).unwrap();
            assert!(own.times.len() >= 5, "{name}: {} keys", own.times.len());
            assert_eq!((&own.times, &own.offsets), (&kept.times, &kept.offsets), "{name}");
            clear();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// TIEPHOID_CACHE_BENCH=<media>: opening it the first time and again
    /// (key frames and every sound stream), and what is kept.
    #[test]
    fn opening_again_bench() {
        use std::sync::atomic::{AtomicBool, AtomicU32};
        let Ok(file) = std::env::var("TIEPHOID_CACHE_BENCH") else { return };
        let f = Path::new(&file);
        let d = std::env::temp_dir().join(format!("tiephoid-test-cache-bench-{}", std::process::id()));
        TEST_DIR.with(|t| *t.borrow_mut() = Some(d.clone()));
        let t = std::time::Instant::now();
        let info = crate::media::probe(f).unwrap();
        println!("probe (what import waits for): {:?}", t.elapsed());
        let v = info.video().unwrap().index;
        let audio: Vec<usize> = info.streams.iter().filter(|s| s.kind == crate::media::StreamKind::Audio).map(|s| s.index).collect();
        let prog: Vec<AtomicU32> = audio.iter().map(|_| AtomicU32::new(0)).collect();
        let prog: Vec<&AtomicU32> = prog.iter().collect();
        // As the app does it: the sound is asked for on import, the picture
        // a moment later, each on its own thread.
        for round in ["first", "again"] {
            let t = std::time::Instant::now();
            let dir = d.clone();
            let (audio, prog) = (audio.clone(), &prog);
            let (k, a, tk, ta) = std::thread::scope(|sc| {
                let snd = sc.spawn(move || {
                    TEST_DIR.with(|t| *t.borrow_mut() = Some(dir));
                    let a = crate::media::audio::decode_streams(f, &audio, 48000, prog, &AtomicBool::new(false));
                    (a, t.elapsed())
                });
                std::thread::sleep(std::time::Duration::from_millis(30));
                let k = crate::media::video::build_key_index(f, v).unwrap();
                let tk = t.elapsed();
                let (a, ta) = snd.join().unwrap();
                (k, a, tk, ta)
            });
            let held: usize = k.data.iter().map(|x| x.len()).sum();
            println!("{round}: key frames ready after {tk:?} ({} keys, {:.1} MB held), {} sound streams after {ta:?}, from file {:?}", k.times.len(), held as f64 / 1e6, a.len(), a.iter().map(|p| p.as_ref().map(|p| p.reads_from_file()).unwrap_or(false)).collect::<Vec<_>>());
        }
        let (n, b) = usage();
        println!("kept: {n} entries, {:.2} MB", b as f64 / 1e6);
        clear();
        let _ = std::fs::remove_dir_all(&d);
    }
}
