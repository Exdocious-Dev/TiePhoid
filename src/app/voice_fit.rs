//! Speech models (Preferences > Training): which one transcribes, and training new
//! versions on the user's own confirmed speech.
//!
//! Every model is a `.tiem` file in the models folder beside the program
//! (`C:\Program Files\Exdocious\Tiephoid\models` for an install for everyone); any
//! of them can be picked. `speech.tiem` there is the Standard one. A run starts
//! from the model picked, learns from every `*.tielist` in the training folder and
//! checks itself on lines it never trains on (about one in six, the same each
//! run). Only when it gets more of those right than the model it started from is
//! it saved, as a new version beside it ("My voice v1", then "v2"...): no model
//! file is ever written over.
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

/// The Standard model's file name.
pub const STANDARD: &str = "speech.tiem";
/// What versions trained from the Standard model are called.
const FIRST_NAME: &str = "My voice";
const CHECKPOINT: &str = "fit-checkpoint.tiem";
const STATE: &str = "fit-state.txt";

/// The model picked in Preferences (a file name in the models folder; empty: Standard).
static PICK: Mutex<String> = Mutex::new(String::new());

pub fn set_pick(file: &str) {
    if let Ok(mut p) = PICK.lock() {
        *p = file.to_string();
    }
}

pub fn pick() -> String {
    PICK.lock().map(|p| p.clone()).unwrap_or_default()
}

/// The models folder: the installed program's (`C:\Program Files\Exdocious\Tiephoid\models`)
/// whichever copy of Tiephoid runs, so every copy uses the same models; beside this
/// program only when Tiephoid isn't installed (tests: a folder of their own).
pub fn models_dir() -> Option<PathBuf> {
    #[cfg(test)]
    {
        Some(super::prefs::test_dir("models"))
    }
    #[cfg(not(test))]
    {
        static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        DIR.get_or_init(|| {
            let installed = crate::platform::install::find_installed().map(|i| i.plan.dir).filter(|d| d.is_dir());
            let here = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
            installed.or(here).map(|d| crate::platform::install::models_dir_beside(&d))
        })
        .clone()
    }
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

/// What a model file is called on screen.
pub fn display_name(file: &str) -> String {
    if file.is_empty() || file.eq_ignore_ascii_case(STANDARD) {
        "Standard".into()
    } else {
        file.strip_suffix(".tiem").unwrap_or(file).to_string()
    }
}

/// "My voice v3" -> ("My voice", Some(3)).
fn split_version(stem: &str) -> (&str, Option<u32>) {
    if let Some((a, b)) = stem.rsplit_once(" v") {
        if let Ok(n) = b.parse::<u32>() {
            return (a, Some(n));
        }
    }
    (stem, None)
}

/// The models in `dir`: Standard first, then by name (versions in number order).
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
    v.sort_by(|a, b| {
        let std_a = !a.file.eq_ignore_ascii_case(STANDARD);
        let std_b = !b.file.eq_ignore_ascii_case(STANDARD);
        let (na, va) = split_version(&a.name);
        let (nb, vb) = split_version(&b.name);
        (std_a, na.to_lowercase(), va).cmp(&(std_b, nb.to_lowercase(), vb))
    });
    v
}

/// The model file for `pick`: the one picked when it is there, else the Standard one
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

/// The Standard model (when the one picked can't be read).
pub fn standard_model() -> Option<PathBuf> {
    resolve(models_dir().as_deref(), super::prefs::config_dir().as_deref(), "")
}

/// The file name of the next version trained from `from`: "My voice v1" from the
/// Standard model, "My voice v3" from "My voice v2" (one more than any there).
pub fn next_version(dir: &Path, from: &str) -> String {
    let stem = from.strip_suffix(".tiem").unwrap_or(from);
    let base = if from.is_empty() || from.eq_ignore_ascii_case(STANDARD) { FIRST_NAME } else { split_version(stem).0 };
    let top = list_models(dir).iter().filter_map(|m| match split_version(&m.name) {
        (b, Some(n)) if b.eq_ignore_ascii_case(base) => Some(n),
        _ => None,
    }).max().unwrap_or(0);
    format!("{base} v{}.tiem", top + 1)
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
    let Ok(rd) = std::fs::read_dir(settings) else { return 0 };
    let found: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("tiem"))).collect();
    if found.is_empty() || !writable(models) {
        return 0;
    }
    let mut n = 0;
    for from in found {
        let Some(name) = from.file_name().and_then(|f| f.to_str()).map(str::to_string) else { continue };
        let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
        let mut to = models.join(&name);
        if to.exists() {
            if len(&to) == len(&from) {
                let _ = std::fs::remove_file(&from);
                continue;
            }
            to = models.join(format!("{} (moved).tiem", name.trim_end_matches(".tiem")));
            if to.exists() {
                continue;
            }
        }
        // Same drive: a rename. Otherwise copied, checked, and only then removed.
        if std::fs::rename(&from, &to).is_err() {
            if std::fs::copy(&from, &to).is_ok() && len(&to) == len(&from) {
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
    /// The model it starts from, which the result has to beat (never written to).
    pub start: PathBuf,
    /// Where the new version goes.
    pub models: PathBuf,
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
    /// Saved as `file` in the models folder.
    Kept { before: (f64, f64), after: (f64, f64), lines: usize, held: usize, file: String },
    NotBetter { before: (f64, f64), after: (f64, f64), lines: usize, held: usize },
    Stopped { done: usize, total: usize },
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
fn fingerprint(lists: &[PathBuf], base: &Path) -> u64 {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for l in lists {
        fnv(&mut h, l.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().as_bytes());
        fnv(&mut h, &std::fs::read(l).unwrap_or_default());
    }
    fnv(&mut h, base.to_string_lossy().as_bytes());
    fnv(&mut h, &std::fs::metadata(base).map(|m| m.len()).unwrap_or(0).to_le_bytes());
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

fn read_state(dir: &Path) -> Option<(u64, usize, usize)> {
    let t = std::fs::read_to_string(dir.join(STATE)).ok()?;
    let mut f = t.split_whitespace();
    Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?, f.next()?.parse().ok()?))
}

fn clear_state(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(STATE));
    let _ = std::fs::remove_file(dir.join(CHECKPOINT));
}

/// A stopped run that can carry on: (steps done, steps in all).
pub fn stopped_run(dir: &Path) -> Option<(usize, usize)> {
    read_state(dir).filter(|_| dir.join(CHECKPOINT).exists()).map(|(_, d, t)| (d, t))
}

/// One run: learn, check on the lines kept aside, keep the result only if it is better.
pub fn fit(o: &FitOpts, stop: &dyn Fn() -> bool, say: &mut dyn FnMut(Event)) -> Result<Fit, String> {
    let lists = lists_in(&o.dir);
    if lists.is_empty() {
        return Err("No training material yet. Add some from a project (Transcript panel) or from files above.".into());
    }
    say(Event::Note("Reading the material...".into()));
    let log = |_: &str| {};
    let utts = load_corpus(&lists, &log);
    let secs: f64 = utts.iter().map(|u| u.t as f64 / 100.0).sum();
    if utts.len() < o.min_pieces || secs < o.min_secs {
        return Err(format!(
            "Too little to train on yet: {} usable line(s), {:.0} seconds. It needs at least {} confirmed lines and {:.0} seconds of speech.",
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
    let print = fingerprint(&lists, &o.start);
    let total_new = (train.len() * SEEN).div_ceil(BATCH).max(40).min(o.max_steps.max(1));
    // Carry on from a stopped run when nothing changed since.
    let mut start = 0;
    let mut total = total_new;
    let mut model = None;
    if let Some((fp, done, tot)) = read_state(&o.dir) {
        if o.fresh || fp != print {
            if fp != print && !o.fresh {
                say(Event::Note("The material changed since the run was stopped, so it starts again.".into()));
            }
            clear_state(&o.dir);
        } else if let Ok(m) = Model::load(&o.dir.join(CHECKPOINT)) {
            start = done.min(tot);
            total = tot;
            model = Some(m);
            say(Event::Note(format!("Carrying on from step {start} of {total}.")));
        }
    }
    let start_name = o.start.file_name().and_then(|f| f.to_str()).unwrap_or(STANDARD).to_string();
    let current = Model::load(&o.start).map_err(|e| format!("{}: {e}", display_name(&start_name)))?;
    say(Event::Note(format!("Checking {} on {} line(s) set aside...", display_name(&start_name), held.len())));
    let before = error_rates(&current, &held);
    drop(current);
    let mut model = match model {
        Some(m) => m,
        None => Model::load(&o.start).map_err(|e| format!("{}: {e}", display_name(&start_name)))?,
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
            crate::app::safe_write::write_atomic(o.dir.join(STATE), format!("{print} {step} {total}\n").as_bytes()).map_err(|e| e.to_string())?;
            return Ok(Fit::Stopped { done: step, total });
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
            clear_state(&o.dir);
            return Err("The training went wrong (the numbers ran away); the model in use stays.".into());
        }
        say(Event::Step { done: step + 1, total, loss });
    }
    if let Some(g) = &gpu {
        g.download(&mut model);
    }
    drop(gpu);
    say(Event::Note("Checking the result on the lines set aside...".into()));
    let after = error_rates(&model, &held);
    clear_state(&o.dir);
    let (lines, held) = (train.len(), held.len());
    if better(before, after) {
        let file = save_version(&model, &o.models, &start_name)?;
        Ok(Fit::Kept { before, after, lines, held, file })
    } else {
        Ok(Fit::NotBetter { before, after, lines, held })
    }
}

/// Fewer words wrong on the lines set aside (fewer letters wrong on a tie).
fn better(before: (f64, f64), after: (f64, f64)) -> bool {
    after.1 < before.1 || (after.1 == before.1 && after.0 < before.0)
}

/// `model` saved as the next version after `from` in `models`: a new file, never over another.
fn save_version(model: &Model, models: &Path, from: &str) -> Result<String, String> {
    let file = next_version(models, from);
    let path = models.join(&file);
    if path.exists() {
        return Err(format!("{file} is there already; nothing was written over"));
    }
    model.save(&path).map_err(|e| format!("could not save {file}: {e}"))?;
    Ok(file)
}

/// The words for a finished run.
pub fn describe(f: &Fit) -> String {
    let pc = |v: f64| format!("{:.1}%", v * 100.0);
    match f {
        Fit::Kept { before, after, lines, held, file } => format!(
            "Better: on {held} line(s) it never trained on, words wrong went from {} to {} (letters {} to {}). Saved as \"{}\" (learned from {lines} line(s)); the model it started from is unchanged.",
            pc(before.1),
            pc(after.1),
            pc(before.0),
            pc(after.0),
            display_name(file)
        ),
        Fit::NotBetter { before, after, held, .. } => format!(
            "Not better: on {held} line(s) it never trained on, words wrong {} before, {} after. Nothing was saved; more confirmed material usually helps.",
            pc(before.1),
            pc(after.1)
        ),
        Fit::Stopped { done, total } => format!("Stopped at step {done} of {total}. Continue carries on from there."),
    }
}

// ----- the run as its own process --------------------------------------------

/// `tiephoid --train-voice [--from <model file>] [--models <folder>] [--dir <settings folder>]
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
    let Some(start) = resolve(Some(&models), Some(&settings), &from) else {
        line("error No speech model to start from (speech.tiem).");
        return 1;
    };
    if !from.is_empty() && start.file_name().and_then(|f| f.to_str()) != Some(from.as_str()) {
        line(&format!("error {} is not in the models folder any more; pick another to start from.", display_name(&from)));
        return 1;
    }
    let o = FitOpts { dir: settings.join("training"), start, models, cpu, fresh, min_pieces: MIN_PIECES, min_secs: MIN_SECS, max_steps: steps };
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
    /// The new version a run saved (file name in the models folder).
    pub new_model: Option<String>,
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
    pub new_model: Option<String>,
}

/// Start a run from the model `from` (a file in the models folder; empty: Standard),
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
    *g = Some(Job { child, input, rx, done: 0, total: 0, note: "Starting...".into(), end: None, new_model: None, stop_at: None });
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
                if let Some((ok, words, file)) = parse_end(&l) {
                    j.end = Some((ok, words));
                    j.new_model = file;
                }
            }
        }
    }
    if j.end.is_none() {
        match j.child.try_wait() {
            Ok(Some(_)) => {
                // (Its last lines may still be on the way.)
                while let Ok(l) = j.rx.recv_timeout(std::time::Duration::from_millis(200)) {
                    if let Some((ok, words, file)) = parse_end(&l) {
                        j.end = Some((ok, words));
                        j.new_model = file;
                    }
                }
                if j.end.is_none() {
                    j.end = Some((false, "The training stopped unexpectedly; nothing was saved.".into()));
                }
            }
            Ok(None) if j.stop_at.is_some_and(|t| t.elapsed().as_secs() > 60) => {
                let _ = j.child.kill();
                let _ = j.child.wait();
                j.end = Some((false, "The training did not stop in time and was ended; nothing was saved.".into()));
            }
            _ => {}
        }
    }
    Some(Status { running: j.end.is_none(), stopping: j.stop_at.is_some() && j.end.is_none(), done: j.done, total: j.total, note: j.note.clone(), end: j.end.clone(), new_model: j.new_model.clone() })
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

    /// A training folder with `n` lines of 3 s each, and a tiny model as the Standard one.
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
        let start = models.join(STANDARD);
        Model::new(16, 1).save(&start).unwrap();
        let o = FitOpts { dir, start, models, cpu: true, fresh: false, min_pieces: 4, min_secs: 5.0, max_steps: 6 };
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
        assert_eq!(list_models(&o.models).len(), 1);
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

    #[test]
    fn a_run_stops_carries_on_and_keeps_only_a_better_model() {
        let (root, o) = setup("run", 8);
        let original = bytes(&o.start);
        // Stopped after two steps: the place is kept.
        let calls = std::cell::Cell::new(0);
        let r = fit(&o, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 2
        }, &mut |_| {})
        .unwrap();
        let Fit::Stopped { done, total } = r else { panic!("{r:?}") };
        assert_eq!((done, total), (2, 40.min(o.max_steps)));
        assert_eq!(stopped_run(&o.dir), Some((2, total)));
        // Carried on to the end: the steps start where it stopped.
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
            Fit::Kept { before, after, file, .. } => {
                assert!(after.1 < before.1 || after.0 < before.0);
                assert_eq!(file, "My voice v1.tiem");
                assert!(Model::load(&o.models.join(&file)).is_ok());
            }
            Fit::NotBetter { .. } => assert_eq!(list_models(&o.models).len(), 1, "a model that is not better is not saved"),
            f => panic!("{f:?}"),
        }
        // The model it started from is never written to.
        assert_eq!(bytes(&o.start), original);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn changed_material_starts_a_stopped_run_again() {
        let (root, o) = setup("changed", 8);
        let r = fit(&o, &|| true, &mut |_| {}).unwrap();
        assert!(matches!(r, Fit::Stopped { done: 0, .. }));
        let l = o.dir.join("from-files.tielist");
        let mut t = std::fs::read_to_string(&l).unwrap();
        t = t.replacen("hello there", "hello again", 1);
        std::fs::write(&l, t).unwrap();
        let mut notes = Vec::new();
        let mut first = None;
        let _ = fit(&o, &|| false, &mut |e| match e {
            Event::Note(n) => notes.push(n),
            Event::Step { done, .. } => {
                first.get_or_insert(done);
            }
        });
        assert!(notes.iter().any(|n| n.contains("changed")), "{notes:?}");
        assert_eq!(first, Some(1));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_better_result_is_a_new_version_and_nothing_is_written_over() {
        assert!(better((0.3, 0.5), (0.4, 0.4)), "fewer words wrong");
        assert!(better((0.3, 0.5), (0.2, 0.5)), "same words, fewer letters");
        assert!(!better((0.3, 0.5), (0.3, 0.5)), "the same is not better");
        assert!(!better((0.3, 0.5), (0.1, 0.6)), "more words wrong");
        let (root, o) = setup("version", 8);
        let original = bytes(&o.start);
        let v1 = save_version(&Model::new(16, 1), &o.models, STANDARD).unwrap();
        assert_eq!(v1, "My voice v1.tiem");
        let v1_bytes = bytes(&o.models.join(&v1));
        // Stepping up from v1 makes v2; v1 and the Standard one stay as they were.
        let v2 = save_version(&Model::new(8, 1), &o.models, &v1).unwrap();
        assert_eq!(v2, "My voice v2.tiem");
        assert_eq!(bytes(&o.models.join(&v1)), v1_bytes);
        assert_eq!(bytes(&o.start), original);
        // From v1 again later: v3 (the next free number), never over v2.
        assert_eq!(save_version(&Model::new(8, 1), &o.models, &v1).unwrap(), "My voice v3.tiem");
        assert!(Model::load(&o.models.join("My voice v3.tiem")).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn models_are_listed_named_and_picked_with_the_standard_one_as_fallback() {
        let root = std::env::temp_dir().join(format!("tiephoid-fit-pick-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let models = root.join("models");
        std::fs::create_dir_all(&models).unwrap();
        for f in ["My voice v10.tiem", "My voice v2.tiem", STANDARD, "Older.tiem", "notes.txt"] {
            std::fs::write(models.join(f), b"x").unwrap();
        }
        let names: Vec<String> = list_models(&models).into_iter().map(|m| m.name).collect();
        assert_eq!(names, ["Standard", "My voice v2", "My voice v10", "Older"]);
        assert_eq!(next_version(&models, STANDARD), "My voice v11.tiem");
        assert_eq!(next_version(&models, "My voice v2.tiem"), "My voice v11.tiem");
        assert_eq!(next_version(&models, "Older.tiem"), "Older v1.tiem");
        assert_eq!(resolve(Some(&models), None, "Older.tiem"), Some(models.join("Older.tiem")));
        // Missing, or a path instead of a name: the Standard one.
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
        std::fs::write(models.join("same.tiem"), b"SAME").unwrap();
        std::fs::write(settings.join("other.tiem"), b"one").unwrap();
        std::fs::write(models.join("other.tiem"), b"different").unwrap();
        std::fs::write(settings.join("preferences.tiepref"), b"keep").unwrap();
        assert_eq!(gather_models(&settings, &models), 3);
        assert_eq!(std::fs::read(models.join(STANDARD)).unwrap(), b"standard");
        assert_eq!(std::fs::read(models.join("own.tiem")).unwrap(), b"own");
        assert_eq!(std::fs::read(models.join("same.tiem")).unwrap(), b"SAME");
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
