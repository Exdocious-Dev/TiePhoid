//! Training the speech model on the user's own confirmed speech (Preferences > Training).
//!
//! The run starts from the standard model, learns from every `*.tielist` in the
//! training folder and checks itself on lines it never trains on (about one in
//! six, picked the same way every time). The result becomes the personal model
//! (`speech-mine.tiem` in the settings folder) only when it gets more of those
//! lines right than the model in use; otherwise nothing changes. The standard
//! model is never written to. Switching back is a rename (`speech-mine.off.tiem`).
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

const MINE: &str = "speech-mine.tiem";
const CHECKPOINT: &str = "fit-checkpoint.tiem";
const STATE: &str = "fit-state.txt";

/// The standard model: the settings folder's `speech.tiem`, then the one beside tiephoid.exe.
pub fn base_model_in(settings: Option<&Path>) -> Option<PathBuf> {
    let mut c = Vec::new();
    if let Some(d) = settings {
        c.push(d.join("speech.tiem"));
    }
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) {
        c.push(d.join("speech.tiem"));
    }
    c.into_iter().find(|p| p.exists())
}

/// The model in use: the personal one when it is switched on, else the standard one.
pub fn model_in(settings: Option<&Path>) -> Option<PathBuf> {
    settings.map(|d| d.join(MINE)).filter(|p| p.exists()).or_else(|| base_model_in(settings))
}

/// `speech-mine.tiem` -> `speech-mine.<tag>.tiem`.
fn sibling(p: &Path, tag: &str) -> PathBuf {
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("speech-mine");
    p.with_file_name(format!("{stem}.{tag}.tiem"))
}

/// The personal model in a settings folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mine {
    None,
    On,
    Off,
}

pub fn mine_state(settings: &Path) -> Mine {
    let p = settings.join(MINE);
    if p.exists() {
        Mine::On
    } else if sibling(&p, "off").exists() {
        Mine::Off
    } else {
        Mine::None
    }
}

/// Use the personal model (`on`) or the standard one: one rename either way.
pub fn switch_mine(settings: &Path, on: bool) -> Result<(), String> {
    let p = settings.join(MINE);
    let off = sibling(&p, "off");
    let (from, to) = if on { (&off, &p) } else { (&p, &off) };
    if !from.exists() {
        return Ok(());
    }
    if to.exists() {
        std::fs::remove_file(to).map_err(|e| e.to_string())?;
    }
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

/// The new personal model goes in; the one it replaces (on or off) is kept as `.prev`.
fn install(model: &Model, out: &Path) -> Result<(), String> {
    let prev = sibling(out, "prev");
    let off = sibling(out, "off");
    let old = if out.exists() { Some(out) } else if off.exists() { Some(off.as_path()) } else { None };
    if let Some(old) = old {
        let _ = std::fs::remove_file(&prev);
        std::fs::rename(old, &prev).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_file(&off);
    model.save(out).map_err(|e| e.to_string())
}

/// What a run needs to know.
pub struct FitOpts {
    /// The training folder (the lists; the stopped run is kept here too).
    pub dir: PathBuf,
    /// The model it starts from (the standard one).
    pub base: PathBuf,
    /// The model in use now, which the result has to beat.
    pub current: PathBuf,
    /// Where the personal model goes.
    pub out: PathBuf,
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
    Kept { before: (f64, f64), after: (f64, f64), lines: usize, held: usize },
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
    let print = fingerprint(&lists, &o.base);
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
    let current = Model::load(&o.current).map_err(|e| format!("the model in use: {e}"))?;
    say(Event::Note(format!("Checking the model in use on {} line(s) set aside...", held.len())));
    let before = error_rates(&current, &held);
    drop(current);
    let mut model = match model {
        Some(m) => m,
        None => Model::load(&o.base).map_err(|e| format!("the standard model: {e}"))?,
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
    let better = after.1 < before.1 || (after.1 == before.1 && after.0 < before.0);
    let (lines, held) = (train.len(), held.len());
    if better {
        install(&model, &o.out)?;
        Ok(Fit::Kept { before, after, lines, held })
    } else {
        Ok(Fit::NotBetter { before, after, lines, held })
    }
}

/// The words for a finished run.
pub fn describe(f: &Fit) -> String {
    let pc = |v: f64| format!("{:.1}%", v * 100.0);
    match f {
        Fit::Kept { before, after, lines, held } => format!(
            "Better: on {held} line(s) it never trained on, words wrong went from {} to {} (letters {} to {}). Your model is in use now (learned from {lines} line(s)).",
            pc(before.1),
            pc(after.1),
            pc(before.0),
            pc(after.0)
        ),
        Fit::NotBetter { before, after, held, .. } => format!(
            "Not better: on {held} line(s) it never trained on, words wrong {} before, {} after. Nothing changed; more confirmed material usually helps.",
            pc(before.1),
            pc(after.1)
        ),
        Fit::Stopped { done, total } => format!("Stopped at step {done} of {total}. Continue carries on from there."),
    }
}

// ----- the run as its own process --------------------------------------------

/// `tiephoid --train-voice [--dir <settings folder>] [--cpu] [--fresh] [--steps N]`.
/// Prints one line per event (`note ...`, `step done total loss`, then `kept` /
/// `notbetter` / `stopped` / `error` with the words). Stops when its input says
/// `stop` or closes.
pub fn cli(args: &[String]) -> i32 {
    let mut settings = super::prefs::config_dir();
    let (mut cpu, mut fresh, mut steps) = (false, false, MAX_STEPS);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dir" => settings = it.next().map(PathBuf::from),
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
    let Some(base) = base_model_in(Some(&settings)) else {
        line("error No speech model to start from (speech.tiem).");
        return 1;
    };
    let current = model_in(Some(&settings)).unwrap_or_else(|| base.clone());
    let o = FitOpts { dir: settings.join("training"), base, current, out: settings.join(MINE), cpu, fresh, min_pieces: MIN_PIECES, min_secs: MIN_SECS, max_steps: steps };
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
            let tag = match f {
                Fit::Kept { .. } => "kept",
                Fit::NotBetter { .. } => "notbetter",
                Fit::Stopped { .. } => "stopped",
            };
            line(&format!("{tag} {}", describe(&f)));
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

/// Start a run (`fresh`: drop a stopped one). Only ever when the user presses Train.
pub fn start(fresh: bool) -> Result<(), String> {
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
            "kept" | "notbetter" | "stopped" => j.end = Some((true, rest.to_string())),
            "error" => j.end = Some((false, rest.to_string())),
            _ => {}
        }
    }
    if j.end.is_none() {
        match j.child.try_wait() {
            Ok(Some(_)) => {
                // (Its last lines may still be on the way.)
                while let Ok(l) = j.rx.recv_timeout(std::time::Duration::from_millis(200)) {
                    if let Some(r) = l.strip_prefix("error ") {
                        j.end = Some((false, r.into()));
                    } else if let Some((_, r)) = ["kept ", "notbetter ", "stopped "].iter().find_map(|p| l.strip_prefix(p).map(|r| (p, r))) {
                        j.end = Some((true, r.into()));
                    }
                }
                if j.end.is_none() {
                    j.end = Some((false, "The training stopped unexpectedly; the model in use stays.".into()));
                }
            }
            Ok(None) if j.stop_at.is_some_and(|t| t.elapsed().as_secs() > 60) => {
                let _ = j.child.kill();
                let _ = j.child.wait();
                j.end = Some((false, "The training did not stop in time and was ended; the model in use stays.".into()));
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

    /// A training folder with `n` lines of 3 s each, and a tiny model as the standard one.
    fn setup(name: &str, n: usize) -> (PathBuf, FitOpts) {
        let root = std::env::temp_dir().join(format!("tiephoid-fit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("training");
        std::fs::create_dir_all(&dir).unwrap();
        let wav = root.join("voice.wav");
        tone_wav(&wav, 3.0 * n as f32 + 1.0, 220.0);
        let words = ["hello there", "this is a test", "one more line", "the cat sat", "we go home", "good morning all", "nice and slow", "red green blue"];
        let mut list = String::new();
        for i in 0..n {
            list += &format!("{}\t-1\t{}\t{}\t0\t{}\n", wav.display(), i as f64 * 3.0, i as f64 * 3.0 + 2.9, words[i % words.len()]);
        }
        std::fs::write(dir.join("from-files.tielist"), list).unwrap();
        let base = root.join("speech.tiem");
        Model::new(16, 1).save(&base).unwrap();
        let o = FitOpts { dir, base: base.clone(), current: base, out: root.join(MINE), cpu: true, fresh: false, min_pieces: 4, min_secs: 5.0, max_steps: 6 };
        (root, o)
    }

    #[test]
    fn refuses_too_little_material() {
        let (root, mut o) = setup("little", 3);
        o.min_pieces = 6;
        let e = fit(&o, &|| false, &mut |_| {}).unwrap_err();
        assert!(e.contains("Too little"), "{e}");
        assert!(!o.out.exists());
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
            Fit::Kept { before, after, .. } => {
                assert!(after.1 < before.1 || after.0 < before.0);
                assert!(o.out.exists());
            }
            Fit::NotBetter { .. } => assert!(!o.out.exists(), "a model that is not better is not put in"),
            f => panic!("{f:?}"),
        }
        // The standard model is never written to.
        assert!(Model::load(&o.base).is_ok());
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
    fn the_personal_model_switches_off_and_on_and_keeps_the_last_one() {
        let root = std::env::temp_dir().join(format!("tiephoid-fit-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Model::new(8, 1).save(&root.join("speech.tiem")).unwrap();
        assert_eq!(mine_state(&root), Mine::None);
        assert_eq!(model_in(Some(&root)), Some(root.join("speech.tiem")));
        install(&Model::new(8, 1), &root.join(MINE)).unwrap();
        assert_eq!(mine_state(&root), Mine::On);
        assert_eq!(model_in(Some(&root)), Some(root.join(MINE)));
        switch_mine(&root, false).unwrap();
        assert_eq!(mine_state(&root), Mine::Off);
        assert_eq!(model_in(Some(&root)), Some(root.join("speech.tiem")));
        // A new one while the old one is off: the old one becomes the previous one.
        install(&Model::new(8, 1), &root.join(MINE)).unwrap();
        assert_eq!(mine_state(&root), Mine::On);
        assert!(root.join("speech-mine.prev.tiem").exists());
        assert!(!root.join("speech-mine.off.tiem").exists());
        switch_mine(&root, false).unwrap();
        switch_mine(&root, true).unwrap();
        assert_eq!(mine_state(&root), Mine::On);
        let _ = std::fs::remove_dir_all(root);
    }
}
