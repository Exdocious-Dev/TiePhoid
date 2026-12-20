// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Speech models (Preferences > Training, the Transcript panel): which one
//! transcribes, and training one on the user's own confirmed speech.
//!
//! Every model is a `.tiem` file in the models folder of the user's own settings
//! (`%APPDATA%\Tiephoid\models`: only they and the system can use it, as Windows
//! keeps every user folder), shown by its file name; any of them can be picked. Training a model (`speech.tiem`): it is copied and the copy
//! checked byte for byte, then the original is renamed with the date and time
//! (`speech-17-12-2026_14-05-33.tiem`, never written to again) and the copy takes
//! the model's name. The run learns from every `*.tielist` in the training folder
//! and checks itself on lines it never trains on (about one in six, the same each
//! run). Only when it gets more of those right than the original is the result
//! written into `speech.tiem`; otherwise the copy goes and the original gets its
//! name back.
//!
//! The run itself is a second copy of Tiephoid (`tiephoid --train-voice`), so a
//! failure there can never take the editor and its project down with it. It
//! reports on its output and stops (saving where it got to) when told to, or
//! when the editor goes away.

use crate::media::speech::{augment, error_rates, load_corpus, train_batch, Adam, Model, Utt};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Fewest confirmed lines, and seconds of speech, worth a run.
pub const MIN_PIECES: usize = 6;
pub const MIN_SECS: f64 = 60.0;
/// Lines per step, the most steps, and the top learning rate (gentle: it adjusts, not relearns).
const BATCH: usize = 8;
pub const MAX_STEPS: usize = 300;
const PEAK_LR: f32 = 1e-4;
const WARMUP: usize = 20;
/// Each line is seen about this many times in a short run.
const SEEN: usize = 20;

/// The model used when none is picked (or the one picked is gone).
pub const STANDARD: &str = "speech.tiem";
/// A word list file's name (optional: one is built in).
pub const WORDS: &str = "words.tielm";
const CHECKPOINT: &str = "fit-checkpoint.tiem";
const STATE: &str = "fit-state.txt";

/// The model picked (a file name in the models folder; empty: speech.tiem).
static PICK: Mutex<String> = Mutex::new(String::new());

pub fn set_pick(file: &str) {
    if let Ok(mut p) = PICK.lock() {
        *p = file.to_string();
    }
}

pub fn pick() -> String {
    PICK.lock().map(|p| p.clone()).unwrap_or_default()
}

/// The models folder: `models` in the user's own settings folder (a portable copy's
/// Data folder), private to them the way Windows keeps every user folder, so no
/// permissions are ever changed (tests: a folder of their own).
pub fn models_dir() -> Option<PathBuf> {
    #[cfg(test)]
    {
        Some(super::prefs::test_dir("models"))
    }
    #[cfg(not(test))]
    {
        super::prefs::config_dir().map(|d| d.join("models"))
    }
}

/// Where models were kept before: loose in the settings folder, and beside the
/// program (the installed one and this one). Gathered into `models_dir()` at start.
pub fn old_model_places() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(d) = super::prefs::config_dir() {
        v.push(d);
    }
    if let Some(i) = crate::platform::install::find_installed() {
        v.push(crate::platform::install::old_models_dir_beside(&i.plan.dir));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        v.push(crate::platform::install::old_models_dir_beside(&d));
    }
    v.dedup();
    v
}

/// The models folder's list, read again at most every two seconds (for panels drawn each frame).
pub fn models_now() -> Vec<ModelFile> {
    static SEEN: Mutex<Option<(std::time::Instant, Vec<ModelFile>)>> = Mutex::new(None);
    let Ok(mut g) = SEEN.lock() else { return Vec::new() };
    if g.as_ref().is_none_or(|(t, _)| t.elapsed().as_secs() >= 2) {
        *g = Some((std::time::Instant::now(), models_dir().as_deref().map(list_models).unwrap_or_default()));
    }
    g.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
}

/// A model that can be picked.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelFile {
    pub file: String,
    pub name: String,
}

/// What a model file is called on screen: its name, as in the file browser.
pub fn display_name(file: &str) -> String {
    let f = if file.is_empty() { STANDARD } else { file };
    f.strip_suffix(".tiem").unwrap_or(f).to_string()
}

/// The models in `dir`, by name.
pub fn list_models(dir: &Path) -> Vec<ModelFile> {
    let mut v: Vec<ModelFile> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|f| f.to_ascii_lowercase().ends_with(".tiem"))
                .map(|f| ModelFile { name: display_name(&f), file: f })
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|m| m.name.to_lowercase());
    v
}

/// The model file for `pick`: the one picked when it is there, else speech.tiem
/// (models folder, then where it used to be: the settings folder, beside the program).
pub fn resolve(models: Option<&Path>, settings: Option<&Path>, pick: &str) -> Option<PathBuf> {
    let mut c = Vec::new();
    if let Some(m) = models {
        if !pick.is_empty() && !pick.contains(['/', '\\']) {
            c.push(m.join(pick));
        }
        c.push(m.join(STANDARD));
    }
    if let Some(d) = settings {
        c.push(d.join(STANDARD));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        c.push(d.join(STANDARD));
    }
    c.into_iter().find(|p| p.is_file())
}

/// The model transcription uses now.
pub fn model_in_use() -> Option<PathBuf> {
    resolve(models_dir().as_deref(), super::prefs::config_dir().as_deref(), &pick())
}

/// A word list file for `model`, instead of the built-in one: one of the same name beside it (`speech.tielm`), else
/// `words.tielm` beside it, in the models or settings folder, or beside the program.
/// None: the one built into the program is used.
pub fn words_for(model: &Path, models: Option<&Path>, settings: Option<&Path>) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let mut c = vec![model.with_extension("tielm")];
    c.extend([model.parent(), models, settings, exe.as_deref().and_then(Path::parent)].into_iter().flatten().map(|d| d.join(WORDS)));
    c.into_iter().find(|p| p.is_file())
}

/// The word list file transcription uses now with `model`, when there is one.
pub fn words_in_use(model: &Path) -> Option<PathBuf> {
    words_for(model, models_dir().as_deref(), super::prefs::config_dir().as_deref())
}

/// speech.tiem (when the one picked can't be read).
pub fn standard_model() -> Option<PathBuf> {
    resolve(models_dir().as_deref(), super::prefs::config_dir().as_deref(), "")
}

/// "17-12-2026_14-05-33": local time now, for the original's new name.
pub fn stamp_now() -> String {
    let utc = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    stamp(utc + super::office::local_offset_secs())
}

/// Seconds since 1970 as "DD-MM-YYYY_HH-MM-SS".
pub fn stamp(secs: i64) -> String {
    let (days, tod) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Days to a date (the civil calendar, from 1 March 0000).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{d:02}-{m:02}-{y}_{:02}-{:02}-{:02}", tod / 3600, tod / 60 % 60, tod % 60)
}

/// The same bytes in both files (read a piece at a time).
fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    if fa.metadata().map(|m| m.len()).ok() != fb.metadata().map(|m| m.len()).ok() {
        return false;
    }
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = match fa.read(&mut ba) {
            Ok(n) => n,
            Err(_) => return false,
        };
        if n == 0 {
            return true;
        }
        if fb.read_exact(&mut bb[..n]).is_err() || ba[..n] != bb[..n] {
            return false;
        }
    }
}

/// A model set up for training: copied (the copy checked byte for byte), then the
/// original renamed `<name>-<stamp>.tiem` (only ever renamed) and the copy given the
/// model's name. The model's name never goes missing. Returns the original's new name.
pub fn set_aside(models: &Path, file: &str, stamp: &str) -> Result<String, String> {
    let work = models.join(file);
    if !work.is_file() {
        return Err(format!("{} is not in the models folder", display_name(file)));
    }
    let stem = display_name(file);
    let mut orig = format!("{stem}-{stamp}.tiem");
    let mut k = 2;
    while models.join(&orig).exists() {
        orig = format!("{stem}-{stamp}-{k}.tiem");
        k += 1;
    }
    let part = models.join(format!("{file}.copying"));
    let _ = std::fs::remove_file(&part);
    if let Err(e) = std::fs::copy(&work, &part) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("could not copy {}: {e}", display_name(file)));
    }
    if !same_bytes(&work, &part) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("the copy of {} did not come out the same; nothing was changed", display_name(file)));
    }
    if let Err(e) = std::fs::rename(&work, models.join(&orig)) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("could not rename {}: {e}", display_name(file)));
    }
    if let Err(e) = std::fs::rename(&part, &work) {
        let _ = std::fs::rename(models.join(&orig), &work); // (the original gets its name back)
        let _ = std::fs::remove_file(&part);
        return Err(format!("could not put the copy in place: {e}"));
    }
    Ok(orig)
}

/// Undo `set_aside` when nothing was learned: the copy goes (only while it is still the
/// same as the original) and the original gets its name back.
pub fn put_back(models: &Path, file: &str, orig: &str) -> Result<(), String> {
    let (work, o) = (models.join(file), models.join(orig));
    if !o.is_file() {
        return Err(format!("{} is not in the models folder", display_name(orig)));
    }
    if work.exists() {
        if !same_bytes(&work, &o) {
            return Err(format!("{} has changed, so both are kept", display_name(file)));
        }
        std::fs::remove_file(&work).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&o, &work).map_err(|e| e.to_string())
}

/// New files can be put in `dir` (made when missing).
pub fn writable(dir: &Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".tiephoid-write-check");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Models left in the settings folder move to the models folder (once it can be
/// written to). A file with the same name and size there already: the extra copy
/// goes; a different one keeps both ("name (moved).tiem"). Returns how many moved.
pub fn gather_models(settings: &Path, models: &Path) -> usize {
    if settings == models {
        return 0;
    }
    let Ok(rd) = std::fs::read_dir(settings) else { return 0 };
    let found: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tiem"))).collect();
    if found.is_empty() || !writable(models) {
        return 0;
    }
    let mut n = 0;
    for from in found {
        let Some(name) = from.file_name().and_then(|f| f.to_str()).map(str::to_string) else { continue };
        let mut to = models.join(&name);
        if to.exists() {
            // Only an exact copy (byte for byte) counts as already there.
            if same_bytes(&to, &from) {
                let _ = std::fs::remove_file(&from);
                continue;
            }
            to = models.join(format!("{} (moved).tiem", name.trim_end_matches(".tiem")));
            if to.exists() {
                continue;
            }
        }
        // Same drive: a rename. Otherwise copied, checked byte for byte, and only then removed.
        if std::fs::rename(&from, &to).is_err() {
            if std::fs::copy(&from, &to).is_ok() && same_bytes(&to, &from) {
                let _ = std::fs::remove_file(&from);
            } else {
                let _ = std::fs::remove_file(&to);
                continue;
            }
        }
        n += 1;
    }
    n
}

/// What a run needs to know.
pub struct FitOpts {
    /// The training folder (the lists; the stopped run is kept here too).
    pub dir: PathBuf,
    /// The models folder.
    pub models: PathBuf,
    /// The model to train (a file name there).
    pub file: String,
    pub cpu: bool,
    /// Start again even when a stopped run could carry on.
    pub fresh: bool,
    pub min_pieces: usize,
    pub min_secs: f64,
    pub max_steps: usize,
}

/// Progress while a run goes.
pub enum Event {
    Note(String),
    Step { done: usize, total: usize, loss: f32 },
}

/// How a run ended. Error rates are (letters wrong, words wrong), 0..1.
#[derive(Debug, PartialEq)]
pub enum Fit {
    /// `file` is the trained one now; the original is kept as `original`.
    Kept { before: (f64, f64), after: (f64, f64), lines: usize, held: usize, file: String, original: String },
    /// `file` is back as it was.
    NotBetter { before: (f64, f64), after: (f64, f64), lines: usize, held: usize, file: String },
    /// Until it carries on, `file` is a copy and the original is kept as `original`.
    Stopped { done: usize, total: usize, file: String, original: String },
}

fn fnv(h: &mut u64, b: &[u8]) {
    for &x in b {
        *h ^= x as u64;
        *h = h.wrapping_mul(0x100_0000_01B3);
    }
}

/// The lists in the training folder, in name order.
pub fn lists_in(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "tielist")).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Changes when the material or the starting model changes (a stopped run then starts again).
fn fingerprint(lists: &[PathBuf], file: &str) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for l in lists {
        fnv(&mut h, l.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().as_bytes());
        fnv(&mut h, &std::fs::read(l).unwrap_or_default());
    }
    fnv(&mut h, file.as_bytes());
    h
}

/// Which lines are only for checking: those marked so in a list, and about one
/// in six of the rest (always at least one), picked by their words and length so
/// the same lines are picked every run.
pub fn held_out(utts: &[Utt]) -> Vec<bool> {
    let mut held: Vec<bool> = utts.iter().map(|u| u.holdout).collect();
    let mut keyed: Vec<(u64, usize)> = utts
        .iter()
        .enumerate()
        .filter(|(_, u)| !u.holdout)
        .map(|(i, u)| {
            let mut h = 0xCBF2_9CE4_8422_2325u64;
            fnv(&mut h, u.text.as_bytes());
            fnv(&mut h, &(u.t as u64).to_le_bytes());
            (h, i)
        })
        .collect();
    keyed.sort_unstable();
    let want = (keyed.len() / 6).max(1).min(keyed.len().saturating_sub(1));
    if held.iter().any(|h| *h) && keyed.len() < 12 {
        return held; // (the lists already chose; too few to spare more)
    }
    for &(_, i) in keyed.iter().take(want) {
        held[i] = true;
    }
    held
}

/// Lines of step `step`: every line once per pass, passes shuffled, the same on a re-run.
fn step_items(n: usize, step: usize, cache: &mut (usize, Vec<usize>)) -> Vec<usize> {
    (0..BATCH)
        .map(|k| {
            let g = step * BATCH + k;
            let pass = g / n;
            if cache.1.is_empty() || cache.0 != pass {
                let mut order: Vec<usize> = (0..n).collect();
                let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ (pass as u64).wrapping_mul(0xD1B5_4A32_D192_ED03);
                for i in (1..n).rev() {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    order.swap(i, (seed % (i as u64 + 1)) as usize);
                }
                *cache = (pass, order);
            }
            cache.1[g % n]
        })
        .collect()
}

/// A stopped run: its fingerprint, steps done and in all, the model and its original's name.
struct State {
    print: u64,
    done: usize,
    total: usize,
    file: String,
    original: String,
}

fn read_state(dir: &Path) -> Option<State> {
    let t = std::fs::read_to_string(dir.join(STATE)).ok()?;
    let f: Vec<&str> = t.trim_end().split('\t').collect();
    Some(State { print: f.first()?.parse().ok()?, done: f.get(1)?.parse().ok()?, total: f.get(2)?.parse().ok()?, file: f.get(3)?.to_string(), original: f.get(4)?.to_string() })
}

fn write_state(dir: &Path, s: &State) -> Result<(), String> {
    let t = format!("{}\t{}\t{}\t{}\t{}\n", s.print, s.done, s.total, s.file, s.original);
    crate::app::safe_write::write_atomic(dir.join(STATE), t.as_bytes()).map_err(|e| e.to_string())
}

fn clear_state(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(STATE));
    let _ = std::fs::remove_file(dir.join(CHECKPOINT));
}

/// A stopped run that can carry on: (steps done, steps in all, the model it trains).
pub fn stopped_run(dir: &Path) -> Option<(usize, usize, String)> {
    read_state(dir).filter(|_| dir.join(CHECKPOINT).exists()).map(|s| (s.done, s.total, s.file))
}

/// One run: learn, check on the lines kept aside, keep the result only if it is better.
pub fn fit(o: &FitOpts, stop: &dyn Fn() -> bool, say: &mut dyn FnMut(Event)) -> Result<Fit, String> {
    let lists = lists_in(&o.dir);
    if lists.is_empty() {
        return Err("No training material yet. Confirm lines in a saved project (the tick on each line in the Transcript panel), or add a recording from files above.".into());
    }
    say(Event::Note("Reading the material...".into()));
    let log = |_: &str| {};
    let utts = load_corpus(&lists, &log);
    let secs: f64 = utts.iter().map(|u| u.t as f64 / 100.0).sum();
    if utts.len() < o.min_pieces || secs < o.min_secs {
        return Err(format!(
            "Too little to train on yet: {} confirmed line(s) can be used, {:.0} seconds of speech. Training needs at least {} lines and {:.0} seconds: confirm more lines (the tick on each line in the Transcript panel).",
            utts.len(),
            secs,
            o.min_pieces,
            o.min_secs
        ));
    }
    let held_flags = held_out(&utts);
    let train: Vec<&Utt> = utts.iter().zip(&held_flags).filter(|(_, h)| !**h).map(|(u, _)| u).collect();
    let held: Vec<&Utt> = utts.iter().zip(&held_flags).filter(|(_, h)| **h).map(|(u, _)| u).collect();
    if train.is_empty() || held.is_empty() {
        return Err("Every line is set aside for checking; add more material.".into());
    }
    let print = fingerprint(&lists, &o.file);
    let total_new = (train.len() * SEEN).div_ceil(BATCH).max(40).min(o.max_steps.max(1));
    // Carry on from a stopped run when nothing changed since; else its model is put back first.
    let mut resume = None;
    if let Some(st) = read_state(&o.dir) {
        let same = !o.fresh && st.print == print && st.file == o.file && o.models.join(&st.original).is_file() && o.models.join(&st.file).is_file();
        let ckpt = if same { Model::load(&o.dir.join(CHECKPOINT)).ok() } else { None };
        match ckpt {
            Some(m) => resume = Some((st, m)),
            None => {
                if !o.fresh && st.print != print {
                    say(Event::Note("The material or the model changed since the run was stopped, so it starts again.".into()));
                }
                if o.models.join(&st.original).is_file() {
                    match put_back(&o.models, &st.file, &st.original) {
                        Ok(()) => say(Event::Note(format!("{} is back as it was before the stopped run.", display_name(&st.file)))),
                        Err(e) => say(Event::Note(format!("The stopped run's original is kept as {} ({e}).", display_name(&st.original)))),
                    }
                }
                clear_state(&o.dir);
            }
        }
    }
    let (start, total, original, model) = match resume {
        Some((st, m)) => {
            say(Event::Note(format!("Carrying on from step {} of {}.", st.done, st.total)));
            (st.done.min(st.total), st.total, st.original, Some(m))
        }
        None => {
            // The original keeps its bytes under a dated name; training works on the copy.
            let original = set_aside(&o.models, &o.file, &stamp_now())?;
            say(Event::Note(format!("The original is kept as {}; training works on {}.", display_name(&original), display_name(&o.file))));
            (0, total_new, original, None)
        }
    };
    let r = learn(o, stop, say, &train, &held, (start, total), &original, print, model);
    match &r {
        Ok(Fit::Stopped { .. }) => {}
        Ok(Fit::Kept { .. }) => clear_state(&o.dir),
        // Nothing learned (not better, or it went wrong): the model is put back as it was.
        _ => {
            clear_state(&o.dir);
            if let Err(e) = put_back(&o.models, &o.file, &original) {
                say(Event::Note(format!("The original is kept as {} ({e}).", display_name(&original))));
            }
        }
    }
    r
}

/// The learning itself, on the copy (`o.file`); `original` is never written to.
#[allow(clippy::too_many_arguments)]
fn learn(o: &FitOpts, stop: &dyn Fn() -> bool, say: &mut dyn FnMut(Event), train: &[&Utt], held: &[&Utt], (start, total): (usize, usize), original: &str, print: u64, model: Option<Model>) -> Result<Fit, String> {
    let current = Model::load(&o.models.join(original)).map_err(|e| format!("{}: {e}", display_name(original)))?;
    say(Event::Note(format!("Checking {} on {} line(s) set aside...", display_name(&o.file), held.len())));
    let before = error_rates(&current, held);
    drop(current);
    let mut model = match model {
        Some(m) => m,
        None => Model::load_to_train(&o.models.join(&o.file)).map_err(|e| format!("{}: {e}", display_name(&o.file)))?,
    };
    let mut adam = Adam::new(&model);
    let mut gpu = if o.cpu {
        None
    } else {
        match crate::media::speech_gpu::GpuTrainer::new(&model) {
            Ok(g) => {
                say(Event::Note(format!("Training on the graphics card ({}).", g.renderer())));
                Some(g)
            }
            Err(e) => {
                say(Event::Note(format!("Training on the processor (graphics card: {e}).")));
                None
            }
        }
    };
    if o.cpu {
        say(Event::Note("Training on the processor.".into()));
    }
    let mut seed = 0x2545_F491_4F6C_DD1Du64 ^ start as u64;
    let mut cache = (0, Vec::new());
    for step in start..total {
        if stop() {
            if let Some(g) = &gpu {
                g.download(&mut model);
            }
            model.save(&o.dir.join(CHECKPOINT)).map_err(|e| e.to_string())?;
            write_state(&o.dir, &State { print, done: step, total, file: o.file.clone(), original: original.to_string() })?;
            return Ok(Fit::Stopped { done: step, total, file: o.file.clone(), original: original.to_string() });
        }
        let items: Vec<(Vec<f32>, usize, Vec<usize>)> = step_items(train.len(), step, &mut cache)
            .into_iter()
            .map(|i| {
                let u = train[i];
                let mut f = u.features();
                augment(&mut f, u.t, &mut seed);
                (f, u.t, u.labels.clone())
            })
            .collect();
        // A short warm-up (again after carrying on: the optimiser starts afresh), then down to a tenth.
        let p = step as f32 / total as f32;
        let lr = PEAK_LR * ((step - start + 1) as f32 / WARMUP as f32).min(1.0) * (0.1 + 0.9 * 0.5 * (1.0 + (std::f32::consts::PI * p).cos()));
        let loss = match gpu.as_mut() {
            Some(g) => g.train_batch(&items, lr),
            None => train_batch(&mut model, &mut adam, &items, lr),
        };
        if !loss.is_finite() {
            return Err(format!("The training went wrong (the numbers ran away); {} is put back as it was.", display_name(&o.file)));
        }
        say(Event::Step { done: step + 1, total, loss });
    }
    if let Some(g) = &gpu {
        g.download(&mut model);
    }
    drop(gpu);
    say(Event::Note("Checking the result on the lines set aside...".into()));
    let after = error_rates(&model, held);
    let (lines, held) = (train.len(), held.len());
    if better(before, after) {
        // Written beside, then moved over the copy (the original is untouched).
        model.save(&o.models.join(&o.file)).map_err(|e| format!("could not save {}: {e}", display_name(&o.file)))?;
        Ok(Fit::Kept { before, after, lines, held, file: o.file.clone(), original: original.to_string() })
    } else {
        Ok(Fit::NotBetter { before, after, lines, held, file: o.file.clone() })
    }
}

/// Fewer words wrong on the lines set aside (fewer letters wrong on a tie).
fn better(before: (f64, f64), after: (f64, f64)) -> bool {
    after.1 < before.1 || (after.1 == before.1 && after.0 < before.0)
}

/// The words for a finished run.
pub fn describe(f: &Fit) -> String {
    let pc = |v: f64| format!("{:.1}%", v * 100.0);
    match f {
        Fit::Kept { before, after, lines, held, file, original } => format!(
            "Better: on {held} line(s) it never trained on, words wrong went from {} to {} (letters {} to {}). {} is the trained one now (learned from {lines} line(s)); the original is kept as {}.",
            pc(before.1),
            pc(after.1),
            pc(before.0),
            pc(after.0),
            display_name(file),
            display_name(original)
        ),
        Fit::NotBetter { before, after, held, file, .. } => format!(
            "Not better: on {held} line(s) it never trained on, words wrong {} before, {} after. {} is back as it was; more confirmed material usually helps.",
            pc(before.1),
            pc(after.1),
            display_name(file)
        ),
        Fit::Stopped { done, total, file, original } => format!(
            "Stopped at step {done} of {total}. Continue carries on; until then {} is a copy and the original is kept as {}.",
            display_name(file),
            display_name(original)
        ),
    }
}

// ----- the run as its own process --------------------------------------------

/// `tiephoid --train-voice [--from <model file to train>] [--models <folder>] [--dir <settings folder>]
/// [--cpu] [--fresh] [--steps N]`. Prints one line per event (`note ...`, `step done total
/// loss`, then `kept <file>\t<words>` / `notbetter` / `stopped` / `error` with the words).
/// Stops when its input says `stop` or closes.
pub fn cli(args: &[String]) -> i32 {
    let mut settings = super::prefs::config_dir();
    let mut models = models_dir();
    let mut from = String::new();
    let (mut cpu, mut fresh, mut steps) = (false, false, MAX_STEPS);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dir" => settings = it.next().map(PathBuf::from),
            "--models" => models = it.next().map(PathBuf::from),
            "--from" => from = it.next().cloned().unwrap_or_default(),
            "--cpu" => cpu = true,
            "--fresh" => fresh = true,
            "--steps" => steps = it.next().and_then(|v| v.parse().ok()).unwrap_or(MAX_STEPS),
            _ => {}
        }
    }
    let out = std::io::stdout();
    let line = |s: &str| {
        let mut o = out.lock();
        let _ = writeln!(o, "{}", s.replace('\n', " "));
        let _ = o.flush();
    };
    let Some(settings) = settings else {
        line("error No settings folder.");
        return 1;
    };
    let Some(models) = models.filter(|m| writable(m)) else {
        line("error The models folder can't be written to yet: set it up on Preferences > Training first.");
        return 1;
    };
    let file = if from.is_empty() { STANDARD.to_string() } else { from };
    if file.contains(['/', '\\']) || !models.join(&file).is_file() {
        line(&format!("error {} is not in the models folder; pick another to train.", display_name(&file)));
        return 1;
    }
    let o = FitOpts { dir: settings.join("training"), models, file, cpu, fresh, min_pieces: MIN_PIECES, min_secs: MIN_SECS, max_steps: steps };
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            let mut s = String::new();
            loop {
                s.clear();
                match stdin.lock().read_line(&mut s) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if s.trim() == "stop" => break,
                    Ok(_) => {}
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
    }
    let r = fit(&o, &|| stop.load(Ordering::Relaxed), &mut |e| match e {
        Event::Note(n) => line(&format!("note {n}")),
        Event::Step { done, total, loss } => line(&format!("step {done} {total} {loss:.4}")),
    });
    match r {
        Ok(f) => {
            let tag = match &f {
                Fit::Kept { file, .. } => format!("kept {file}\t"),
                Fit::NotBetter { .. } => "notbetter ".into(),
                Fit::Stopped { .. } => "stopped ".into(),
            };
            line(&format!("{tag}{}", describe(&f)));
            0
        }
        Err(e) => {
            line(&format!("error {e}"));
            1
        }
    }
}

/// A run seen from the editor.
pub struct Job {
    child: std::process::Child,
    input: Option<std::process::ChildStdin>,
    rx: std::sync::mpsc::Receiver<String>,
    pub done: usize,
    pub total: usize,
    pub note: String,
    /// The last line: (finished well, words).
    pub end: Option<(bool, String)>,
    stop_at: Option<std::time::Instant>,
}

/// A run's last line: (finished well, words, the new version's file).
fn parse_end(l: &str) -> Option<(bool, String, Option<String>)> {
    if let Some(r) = l.strip_prefix("error ") {
        return Some((false, r.into(), None));
    }
    if let Some(r) = l.strip_prefix("kept ") {
        let (file, words) = r.split_once('\t').unwrap_or(("", r));
        return Some((true, words.into(), Some(file.to_string()).filter(|f| !f.is_empty())));
    }
    ["notbetter ", "stopped "].iter().find_map(|p| l.strip_prefix(p)).map(|r| (true, r.into(), None))
}

static JOB: Mutex<Option<Job>> = Mutex::new(None);

/// What the Training page shows.
pub struct Status {
    pub running: bool,
    pub stopping: bool,
    pub done: usize,
    pub total: usize,
    pub note: String,
    pub end: Option<(bool, String)>,
}

/// Start training the model `from` (a file in the models folder; empty: speech.tiem),
/// `fresh`: dropping a stopped one. Only ever when the user presses Train.
pub fn start(from: &str, fresh: bool) -> Result<(), String> {
    // (Tests never start a second process.)
    if cfg!(test) {
        return Err("Training is not started from tests.".into());
    }
    let mut g = JOB.lock().map_err(|_| "busy")?;
    if g.as_ref().is_some_and(|j| j.end.is_none()) {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--train-voice");
    if !from.is_empty() {
        cmd.arg("--from").arg(from);
    }
    if fresh {
        cmd.arg("--fresh");
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not start the training: {e}"))?;
    let input = child.stdin.take();
    let output = child.stdout.take().ok_or("no output")?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for l in std::io::BufReader::new(output).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    *g = Some(Job { child, input, rx, done: 0, total: 0, note: "Starting...".into(), end: None, stop_at: None });
    Ok(())
}

/// Ask a run to stop (it saves where it got to). A run that does not stop in a minute is ended.
pub fn stop() {
    if let Ok(mut g) = JOB.lock() {
        if let Some(j) = g.as_mut().filter(|j| j.end.is_none()) {
            if let Some(mut i) = j.input.take() {
                let _ = i.write_all(b"stop\n");
            }
            j.stop_at.get_or_insert_with(std::time::Instant::now);
        }
    }
}

/// Read what the run said since the last look.
pub fn status() -> Option<Status> {
    let mut g = JOB.lock().ok()?;
    let j = g.as_mut()?;
    while let Ok(l) = j.rx.try_recv() {
        let (tag, rest) = l.split_once(' ').unwrap_or((l.as_str(), ""));
        match tag {
            "note" => j.note = rest.to_string(),
            "step" => {
                let v: Vec<&str> = rest.split(' ').collect();
                if let (Some(Ok(d)), Some(Ok(t))) = (v.first().map(|s| s.parse()), v.get(1).map(|s| s.parse())) {
                    j.done = d;
                    j.total = t;
                    j.note = format!("Learning: step {d} of {t}");
                }
            }
            _ => {
                if let Some((ok, words, _)) = parse_end(&l) {
                    j.end = Some((ok, words));
                }
            }
        }
    }
    if j.end.is_none() {
        match j.child.try_wait() {
            Ok(Some(_)) => {
                // (Its last lines may still be on the way.)
                while let Ok(l) = j.rx.recv_timeout(std::time::Duration::from_millis(200)) {
                    if let Some((ok, words, _)) = parse_end(&l) {
                        j.end = Some((ok, words));
                    }
                }
                if j.end.is_none() {
                    j.end = Some((false, "The training stopped unexpectedly. If it had begun, the model being trained is a copy and its original is kept beside it with the date and time; Train again puts it back.".into()));
                }
            }
            Ok(None) if j.stop_at.is_some_and(|t| t.elapsed().as_secs() > 60) => {
                let _ = j.child.kill();
                let _ = j.child.wait();
                j.end = Some((false, "The training did not stop in time and was ended; Train again puts the model back as it was.".into()));
            }
            _ => {}
        }
    }
    Some(Status { running: j.end.is_none(), stopping: j.stop_at.is_some() && j.end.is_none(), done: j.done, total: j.total, note: j.note.clone(), end: j.end.clone() })
}

/// A run is going (the window keeps drawing to show it).
pub fn running() -> bool {
    JOB.lock().ok().is_some_and(|g| g.as_ref().is_some_and(|j| j.end.is_none()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone_wav(path: &Path, secs: f32, f: f32) {
        let n = (secs * 16_000.0) as usize;
        let mut seed = 1u32;
        let pcm: Vec<f32> = (0..n)
            .map(|i| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let t = i as f32 / 16_000.0;
                0.3 * (t * f * std::f32::consts::TAU).sin() * (t * 3.0).sin().abs() + 0.02 * ((seed >> 16) as f32 / 32_768.0 - 1.0)
            })
            .collect();
        super::super::speech_prep::write_wav_mono_16k(path, &pcm).unwrap();
    }

    /// A training folder with `n` lines of 3 s each, and a tiny model as speech.tiem.
    fn setup(name: &str, n: usize) -> (PathBuf, FitOpts) {
        let root = std::env::temp_dir().join(format!("tiephoid-fit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("training");
        let models = root.join("models");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        let wav = root.join("voice.wav");
        tone_wav(&wav, 3.0 * n as f32 + 1.0, 220.0);
        let words = ["hello there", "this is a test", "one more line", "the cat sat", "we go home", "good morning all", "nice and slow", "red green blue"];
        let mut list = String::new();
        for i in 0..n {
            list += &format!("{}\t-1\t{}\t{}\t0\t{}\n", wav.display(), i as f64 * 3.0, i as f64 * 3.0 + 2.9, words[i % words.len()]);
        }
        std::fs::write(dir.join("from-files.tielist"), list).unwrap();
        Model::new(16, 1).save(&models.join(STANDARD)).unwrap();
        let o = FitOpts { dir, models, file: STANDARD.into(), cpu: true, fresh: false, min_pieces: 4, min_secs: 5.0, max_steps: 6 };
        (root, o)
    }

    fn bytes(p: &Path) -> Vec<u8> {
        std::fs::read(p).unwrap()
    }

    #[test]
    fn refuses_too_little_material() {
        let (root, mut o) = setup("little", 3);
        o.min_pieces = 6;
        let e = fit(&o, &|| false, &mut |_| {}).unwrap_err();
        assert!(e.contains("Too little"), "{e}");
        assert_eq!(list_models(&o.models).len(), 1, "nothing copied or renamed");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn held_out_lines_are_steady_and_never_all() {
        let (root, o) = setup("held", 13);
        let utts = load_corpus(&lists_in(&o.dir), &|_| {});
        let a = held_out(&utts);
        assert_eq!(a, held_out(&utts));
        let n = a.iter().filter(|h| **h).count();
        assert!(n >= 1 && n < utts.len(), "{n} of {}", utts.len());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The models folder's files and what is in them.
    fn folder(models: &Path) -> Vec<(String, Vec<u8>)> {
        list_models(models).into_iter().map(|m| (m.file.clone(), bytes(&models.join(&m.file)))).collect()
    }

    #[test]
    fn a_run_works_on_a_copy_stops_carries_on_and_leaves_the_original_alone() {
        let (root, o) = setup("run", 8);
        let original = bytes(&o.models.join(STANDARD));
        // Stopped after two steps: the original renamed with the date, its copy under the name.
        let calls = std::cell::Cell::new(0);
        let r = fit(&o, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 2
        }, &mut |_| {})
        .unwrap();
        let Fit::Stopped { done, total, file, original: kept } = r else { panic!("{r:?}") };
        assert_eq!((done, total, file.as_str()), (2, 40.min(o.max_steps), STANDARD));
        assert!(kept.starts_with("speech-") && kept.ends_with(".tiem") && kept.len() == "speech-17-12-2026_14-05-33.tiem".len(), "{kept}");
        assert_eq!(bytes(&o.models.join(&kept)), original);
        assert_eq!(bytes(&o.models.join(STANDARD)), original, "the copy (not trained into until the end)");
        assert_eq!(stopped_run(&o.dir), Some((2, total, STANDARD.to_string())));
        // Carried on to the end: the steps start where it stopped, the same original.
        let mut first = None;
        let r = fit(&o, &|| false, &mut |e| {
            if let Event::Step { done, .. } = e {
                first.get_or_insert(done);
            }
        })
        .unwrap();
        assert_eq!(first, Some(3));
        assert_eq!(stopped_run(&o.dir), None);
        match r {
            Fit::Kept { before, after, file, original: k2, .. } => {
                assert!(better(before, after));
                assert_eq!((file.as_str(), k2.as_str()), (STANDARD, kept.as_str()));
                assert_eq!(bytes(&o.models.join(&kept)), original, "the original is untouched");
                assert!(Model::load(&o.models.join(STANDARD)).is_ok());
            }
            // Not better: back exactly as it was, nothing left over.
            Fit::NotBetter { .. } => assert_eq!(folder(&o.models), vec![(STANDARD.to_string(), original.clone())]),
            f => panic!("{f:?}"),
        }
        assert!(!o.models.join("speech.tiem.copying").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn changed_material_puts_the_stopped_model_back_and_starts_again() {
        let (root, o) = setup("changed", 8);
        let original = bytes(&o.models.join(STANDARD));
        let r = fit(&o, &|| true, &mut |_| {}).unwrap();
        assert!(matches!(r, Fit::Stopped { done: 0, .. }));
        assert_eq!(list_models(&o.models).len(), 2);
        let l = o.dir.join("from-files.tielist");
        let mut t = std::fs::read_to_string(&l).unwrap();
        t = t.replacen("hello there", "hello again", 1);
        std::fs::write(&l, t).unwrap();
        let mut notes = Vec::new();
        let mut first = None;
        let r = fit(&o, &|| false, &mut |e| match e {
            Event::Note(n) => notes.push(n),
            Event::Step { done, .. } => {
                first.get_or_insert(done);
            }
        });
        assert!(notes.iter().any(|n| n.contains("changed")), "{notes:?}");
        assert!(notes.iter().any(|n| n.contains("back as it was")), "{notes:?}");
        assert_eq!(first, Some(1));
        // One dated original at most (the stopped run's was put back first).
        if let Ok(Fit::NotBetter { .. }) = r {
            assert_eq!(folder(&o.models), vec![(STANDARD.to_string(), original)]);
        } else {
            assert_eq!(list_models(&o.models).len(), 2);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_original_is_only_renamed_and_put_back_exactly() {
        assert!(better((0.3, 0.5), (0.4, 0.4)), "fewer words wrong");
        assert!(better((0.3, 0.5), (0.2, 0.5)), "same words, fewer letters");
        assert!(!better((0.3, 0.5), (0.3, 0.5)), "the same is not better");
        assert!(!better((0.3, 0.5), (0.1, 0.6)), "more words wrong");
        let (root, o) = setup("aside", 2);
        let m = &o.models;
        let original = bytes(&m.join(STANDARD));
        let kept = set_aside(m, STANDARD, "17-12-2026_14-05-33").unwrap();
        assert_eq!(kept, "speech-17-12-2026_14-05-33.tiem");
        assert_eq!(bytes(&m.join(&kept)), original);
        assert_eq!(bytes(&m.join(STANDARD)), original);
        assert!(!m.join("speech.tiem.copying").exists());
        // The same second again: a name of its own, never over the first.
        put_back(m, STANDARD, &kept).unwrap();
        std::fs::write(m.join("speech-17-12-2026_14-05-33.tiem"), b"someone else's").unwrap();
        let k2 = set_aside(m, STANDARD, "17-12-2026_14-05-33").unwrap();
        assert_eq!(k2, "speech-17-12-2026_14-05-33-2.tiem");
        assert_eq!(bytes(&m.join("speech-17-12-2026_14-05-33.tiem")), b"someone else's");
        // Trained into the copy: the original stays, and putting back is refused (both kept).
        Model::new(8, 1).save(&m.join(STANDARD)).unwrap();
        assert_eq!(bytes(&m.join(&k2)), original);
        assert!(put_back(m, STANDARD, &k2).is_err());
        assert_eq!(bytes(&m.join(&k2)), original);
        // A model that isn't there: nothing happens.
        assert!(set_aside(m, "gone.tiem", "x").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_date_and_time_for_the_name() {
        assert_eq!(stamp(0), "01-01-1970_00-00-00");
        assert_eq!(stamp(1_797_516_333), "17-12-2026_14-05-33");
        assert_eq!(stamp(951_782_400), "29-02-2000_00-00-00");
        assert_eq!(stamp_now().len(), "17-12-2026_14-05-33".len());
    }

    /// The word list is found beside the model (its own name first), then in the settings folder.
    #[test]
    fn the_word_list_is_found_on_disk() {
        let d = std::env::temp_dir().join(format!("tie-words-for-{}", std::process::id()));
        let (models, settings) = (d.join("models"), d.join("settings"));
        std::fs::create_dir_all(&models).unwrap();
        std::fs::create_dir_all(&settings).unwrap();
        let m = models.join(STANDARD);
        let find = || words_for(&m, Some(&models), Some(&settings));
        assert_eq!(find(), None);
        for p in [settings.join(WORDS), models.join(WORDS), models.join("speech.tielm")] {
            std::fs::write(&p, b"x").unwrap();
            assert_eq!(find(), Some(p));
        }
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn models_are_listed_by_their_file_names_with_speech_as_the_fallback() {
        let root = std::env::temp_dir().join(format!("tiephoid-fit-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let models = root.join("models");
        std::fs::create_dir_all(&models).unwrap();
        for f in ["speech-own-stt.tiem", STANDARD, "Older.tiem", "speech-17-12-2026_14-05-33.tiem", "notes.txt", "speech.tiem.copying"] {
            std::fs::write(models.join(f), b"x").unwrap();
        }
        let names: Vec<String> = list_models(&models).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["Older", "speech", "speech-17-12-2026_14-05-33", "speech-own-stt"]);
        assert_eq!(display_name(""), "speech");
        assert_eq!(resolve(Some(&models), None, "Older.tiem"), Some(models.join("Older.tiem")));
        // Missing, or a path instead of a name: speech.tiem.
        assert_eq!(resolve(Some(&models), None, "Gone.tiem"), Some(models.join(STANDARD)));
        assert_eq!(resolve(Some(&models), None, "..\\x.tiem"), Some(models.join(STANDARD)));
        assert_eq!(resolve(Some(&models), None, ""), Some(models.join(STANDARD)));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn models_in_the_settings_folder_move_to_the_models_folder() {
        let root = std::env::temp_dir().join(format!("tiephoid-fit-gather-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (settings, models) = (root.join("settings"), root.join("models"));
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(settings.join(STANDARD), b"standard").unwrap();
        std::fs::write(settings.join("own.tiem"), b"own").unwrap();
        std::fs::write(settings.join("same.tiem"), b"same").unwrap();
        std::fs::write(models.join("same.tiem"), b"same").unwrap();
        // The same size is not the same model: kept as a model of its own.
        std::fs::write(settings.join("look.tiem"), b"AAAA").unwrap();
        std::fs::write(models.join("look.tiem"), b"BBBB").unwrap();
        std::fs::write(settings.join("other.tiem"), b"one").unwrap();
        std::fs::write(models.join("other.tiem"), b"different").unwrap();
        std::fs::write(settings.join("preferences.tiepref"), b"keep").unwrap();
        assert_eq!(gather_models(&settings, &models), 4);
        assert_eq!(std::fs::read(models.join("look.tiem")).unwrap(), b"BBBB");
        assert_eq!(std::fs::read(models.join("look (moved).tiem")).unwrap(), b"AAAA");
        assert_eq!(gather_models(&models, &models), 0);
        assert_eq!(std::fs::read(models.join(STANDARD)).unwrap(), b"standard");
        assert_eq!(std::fs::read(models.join("own.tiem")).unwrap(), b"own");
        assert_eq!(std::fs::read(models.join("same.tiem")).unwrap(), b"same");
        assert_eq!(std::fs::read(models.join("other.tiem")).unwrap(), b"different");
        assert_eq!(std::fs::read(models.join("other (moved).tiem")).unwrap(), b"one");
        assert!(settings.join("preferences.tiepref").exists());
        assert!(!std::fs::read_dir(&settings).unwrap().flatten().any(|e| e.path().extension().is_some_and(|x| x == "tiem")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_runs_last_line_is_read() {
        assert_eq!(parse_end("kept My voice v1.tiem\tBetter."), Some((true, "Better.".into(), Some("My voice v1.tiem".into()))));
        assert_eq!(parse_end("notbetter Not better."), Some((true, "Not better.".into(), None)));
        assert_eq!(parse_end("error Oops"), Some((false, "Oops".into(), None)));
        assert_eq!(parse_end("step 1 2 3"), None);
    }
}
