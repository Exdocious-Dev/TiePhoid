// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Transition sounds: Tiephoid's built-in sounds (whooshes,
//! risers, impacts... synthesised, written as WAV files into Tiephoid's
//! sounds folder the first time), plus your own sound files (WAV, MP3, FLAC,
//! AIFF, M4A...) put in that folder. A transition can carry one; its
//! middle lands on the cut, in playback and export alike. Files are decoded
//! once by Tiephoid's own audio decoders and kept in memory (they're short).

use super::audio::Source;
use super::editor::{Clip, TrackKind};
use crate::media::audio::Pcm;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

pub const EXTS: [&str; 8] = ["wav", "mp3", "flac", "aif", "aiff", "m4a", "aac", "wma"];

/// The sounds folder (made when first opened).
pub fn dir() -> Option<PathBuf> {
    super::prefs::config_dir().map(|d| d.join("sounds"))
}

/// Sound file names in the folder (looked at again every few seconds, so a
/// file dropped in shows up without re-reading the folder every frame).
pub fn list_cached() -> Vec<String> {
    static C: OnceLock<Mutex<Option<(std::time::Instant, Vec<String>)>>> = OnceLock::new();
    let c = C.get_or_init(Default::default);
    let mut g = c.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = g.as_ref() {
        if t.elapsed().as_secs() < 4 {
            return v.clone();
        }
    }
    // New built-in sounds reach the folder once per run (see ensure_builtins).
    static ADDED: OnceLock<()> = OnceLock::new();
    if ADDED.get().is_none() {
        let _ = ADDED.set(());
        ensure_builtins();
    }
    let mut v = list();
    if v.is_empty() {
        ensure_builtins();
        v = list();
    }
    *g = Some((std::time::Instant::now(), v.clone()));
    v
}

/// Sound file names in the folder, sorted.
pub fn list() -> Vec<String> {
    let Some(d) = dir() else { return Vec::new() };
    let mut v: Vec<String> = std::fs::read_dir(d)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x.to_ascii_lowercase().as_str())))
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

/// Brings a sound file into the sounds folder (a copy; the same file already
/// there is used as it is) and returns its name there.
pub fn import_file(src: &std::path::Path) -> Result<String, String> {
    let d = dir().ok_or("no settings folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    let name = src.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
    let size = std::fs::metadata(src).map_err(|e| format!("{}: {e}", src.display()))?.len();
    let (stem, ext) = name.rsplit_once('.').map_or((name.clone(), String::new()), |(a, b)| (a.to_string(), format!(".{b}")));
    let mut n = 1;
    loop {
        let cand = if n == 1 { name.clone() } else { format!("{stem} ({n}){ext}") };
        let dest = d.join(&cand);
        match std::fs::metadata(&dest) {
            // Already there (the same size, the same file in all likelihood).
            Ok(m) if m.len() == size => return Ok(cand),
            Ok(_) => n += 1,
            Err(_) => {
                std::fs::copy(src, &dest).map_err(|e| format!("couldn't copy it into the sounds folder: {e}"))?;
                return Ok(cand);
            }
        }
        if n > 1000 {
            return Err("too many sounds with that name".into());
        }
    }
}

/// Opens the sounds folder in the file manager (making it if needed).
pub fn open_folder() -> Result<PathBuf, String> {
    let d = dir().ok_or("no settings folder")?;
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    // Unit / UI tests must never pop Explorer / xdg-open (desktop side effect).
    if cfg!(test) {
        return Ok(d);
    }
    let prog = if cfg!(windows) { "explorer" } else { "xdg-open" };
    std::process::Command::new(prog).arg(&d).spawn().map_err(|e| e.to_string())?;
    Ok(d)
}

/// A sound's samples (48 kHz stereo), decoded once.
/// A 4 s demo for listening to audio effects: a plucked melody with a beat,
/// the same in both ears (so space effects are easy to hear).
pub fn demo_pcm() -> Arc<Pcm> {
    static DEMO: std::sync::OnceLock<Arc<Pcm>> = std::sync::OnceLock::new();
    DEMO.get_or_init(|| {
        let rate = 48_000usize;
        let n = rate * 4;
        let notes = [261.6f32, 329.6, 392.0, 523.3, 392.0, 329.6, 293.7, 349.2];
        let mut d = vec![0i16; n * 2];
        let mut seed = 12345u32;
        for i in 0..n {
            let t = i as f32 / rate as f32;
            let k = (t / 0.5) as usize;
            let tn = t - k as f32 * 0.5;
            let f = notes[k % notes.len()];
            let pluck = (std::f32::consts::TAU * f * t).sin() * 0.5 + (std::f32::consts::TAU * 2.0 * f * t).sin() * 0.2;
            let mut v = pluck * (-tn * 5.0).exp();
            // A soft click on every beat.
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let noise = ((seed >> 16) as f32 / 32768.0 - 1.0) * 0.3;
            v += noise * (-tn * 60.0).exp();
            let s = (v * 0.6 * 32767.0).clamp(-32767.0, 32767.0) as i16;
            d[i * 2] = s;
            d[i * 2 + 1] = s;
        }
        Arc::new(Pcm::from_samples(rate as u32, d))
    })
    .clone()
}

pub fn pcm(name: &str) -> Option<Arc<Pcm>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<Pcm>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(p) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return p.clone();
    }
    let path = dir()?.join(name);
    let p = std::sync::atomic::AtomicU32::new(0);
    let c = std::sync::atomic::AtomicBool::new(false);
    let r = crate::media::audio::decode_stream(&path, 0, super::audio::RATE, &p, &c).ok().map(Arc::new);
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), r.clone());
    r
}


/// Mixer sources for the sounds placed in titles (at title start + their time).
pub fn title_sources(titles: &[super::titles::Title]) -> Vec<Source> {
    let r = super::audio::RATE as f64;
    let mut out = Vec::new();
    for t in titles {
        for snd in &t.design.sounds {
            if snd.t > t.end - t.start {
                continue; // past the end of a shortened title
            }
            let Some(p) = pcm(&snd.name) else { continue };
            let start = ((t.start + snd.t) * r).round() as i64;
            let skip = (-start).max(0);
            // A song longer than the title stops at its end, faded out over its last
            // half second (a short effect plays whole).
            let left = t.end - t.start - snd.t;
            let cut = p.duration() > left;
            let len = if cut { (left * r) as i64 } else { (p.duration() * r) as i64 } - skip;
            let fx = super::audiofx::AudioFx { gain_db: snd.db, fade_out: if cut { left.clamp(0.0, 0.5) } else { 0.0 }, ..Default::default() };
            out.push(Source { ramp: None, speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), pcm: p.clone(), start: start + skip, src_in: skip, len: len.max(0), track: usize::MAX, fx, st: Default::default(), regions: Vec::new(), env: Vec::new(), noise: None });
        }
    }
    out
}

/// Mixer sources for the transition sounds in `clips`: each centred on its
/// cut (or on a lone edge), at its level.
pub fn sources(clips: &[Clip], fps: f64) -> Vec<Source> {
    let r = super::audio::RATE as f64;
    let half = 0.5 / fps.max(1.0);
    let mut out = Vec::new();
    // One sound per moment: cuts on several tracks at the same time don't stack up.
    let mut used: Vec<f64> = Vec::new();
    for c in clips.iter().filter(|c| c.kind == TrackKind::Video) {
        for (tr, at_start) in [(&c.tin, true), (&c.tout, false)] {
            let Some(tr) = tr else { continue };
            let Some(name) = &tr.sound else { continue };
            let Some(p) = pcm(name) else { continue };
            // Centre: the cut (between two clips) or the middle of a lone fade.
            let joined = at_start && clips.iter().any(|o| o.kind == TrackKind::Video && o.track == c.track && o.id != c.id && (o.end() - c.start).abs() < half);
            let centre = if joined {
                c.start - tr.lead() + tr.dur / 2.0
            } else if at_start {
                c.start + tr.dur / 2.0
            } else {
                c.end() - tr.dur / 2.0
            };
            if used.iter().any(|u| (u - centre).abs() < 2.0 * half) {
                continue;
            }
            used.push(centre);
            // The sound's loudest moment (its hit) lands on the centre.
            let len = p.duration();
            let start = ((centre - hit(name)) * r).round() as i64;
            let fx = super::audiofx::AudioFx { gain_db: tr.sound_db, ..Default::default() };
            // A sound starting before 0 is cut at the start of the timeline.
            let skip = (-start).max(0);
            out.push(Source { ramp: None, speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), pcm: p.clone(), start: start + skip, src_in: skip, len: (len * r) as i64 - skip, track: usize::MAX, fx, st: Default::default(), regions: Vec::new(), env: Vec::new(), noise: None });
        }
    }
    out
}


// --- built-in sounds (synthesised here, so they can be used anywhere) ---

/// The moment a sound is loudest (seconds): its "hit" goes on the cut.
pub fn hit(name: &str) -> f64 {
    static HITS: OnceLock<Mutex<HashMap<String, f64>>> = OnceLock::new();
    let m = HITS.get_or_init(Default::default);
    if let Some(h) = m.lock().unwrap_or_else(|e| e.into_inner()).get(name) {
        return *h;
    }
    let h = pcm(name).map_or(0.0, |p| {
        let rate = p.rate.max(1) as usize;
        let win = rate / 50; // 20 ms
        let n = p.frames();
        let mut buf = vec![0i16; win * 2];
        let (mut best, mut at) = (0f64, 0usize);
        let mut i = 0;
        while i < n {
            p.read(i as i64, &mut buf);
            let e: f64 = buf.iter().map(|v| (*v as f64) * (*v as f64)).sum();
            if e > best {
                best = e;
                at = i;
            }
            i += win;
        }
        (at + win / 2) as f64 / rate as f64
    });
    m.lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_string(), h);
    h
}

/// Writes the built-in sounds into the sounds folder when it has none.
/// Writes the built-in sounds the folder hasn't had yet: all of them into an
/// empty folder, later only ones added in a newer Tiephoid (the names given
/// so far are kept in `.builtins`, so a sound you deleted stays deleted).
pub fn ensure_builtins() {
    let Some(d) = dir() else { return };
    if std::fs::create_dir_all(&d).is_err() {
        return;
    }
    let marker = d.join(".builtins");
    let empty = list().is_empty();
    let mut given: Vec<String> = if empty { Vec::new() } else { std::fs::read_to_string(&marker).map(|s| s.lines().map(str::to_string).collect()).unwrap_or_default() };
    // (A folder from before the list existed: its original sounds count as given.)
    if !empty && given.is_empty() {
        given = ORIGINAL.iter().map(|s| s.to_string()).collect();
    }
    let names: Vec<&str> = BUILTIN_NAMES.iter().copied().filter(|n| !given.iter().any(|g| g == n)).collect();
    if names.is_empty() {
        return;
    }
    for (name, samples) in builtins().into_iter().filter(|(n, _)| names.contains(n)) {
        let p = d.join(format!("{name}.wav"));
        // A cache: when it can't be written the sound is made again next time.
        if p.exists() || write_wav(&p, &samples).is_ok() {
            given.push(name.to_string());
        }
    }
    let _ = std::fs::write(&marker, given.join("\n"));
}

/// The built-in sounds of the first versions (folders made before `.builtins`).
const ORIGINAL: [&str; 11] = ["Whoosh", "Whoosh fast", "Whoosh deep", "Riser", "Impact boom", "Reverse cymbal", "Glitch", "Shimmer", "Zap", "Pop", "Power down"];

/// Every built-in sound's name (as in `builtins`).
const BUILTIN_NAMES: [&str; 16] = ["Whoosh", "Whoosh fast", "Whoosh deep", "Riser", "Impact boom", "Reverse cymbal", "Glitch", "Shimmer", "Zap", "Pop", "Power down", "Page slide", "Page slide soft", "Rub", "Blow", "Suck"];

const SRATE: u32 = 48000;

/// 16-bit stereo WAV.
fn write_wav(path: &std::path::Path, st: &[(f64, f64)]) -> std::io::Result<()> {
    let data_len = (st.len() * 4) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&SRATE.to_le_bytes());
    b.extend_from_slice(&(SRATE * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for (l, r) in st {
        for v in [l, r] {
            b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
    }
    std::fs::write(path, b)
}

use std::f64::consts::PI;

/// Small deterministic noise source.
struct Noise(u64);
impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// State-variable filter (low / band / high at once).
#[derive(Default)]
struct Svf {
    low: f64,
    band: f64,
}
impl Svf {
    fn run(&mut self, x: f64, freq: f64, q: f64) -> (f64, f64, f64) {
        let f = 2.0 * (PI * freq.min(SRATE as f64 / 6.0) / SRATE as f64).sin();
        self.low += f * self.band;
        let high = x - self.low - self.band / q;
        self.band += f * high;
        (self.low, self.band, high)
    }
}

fn n_samples(secs: f64) -> usize {
    (secs * SRATE as f64) as usize
}

/// Equal-power pan (-1 .. 1).
fn pan(v: f64, p: f64) -> (f64, f64) {
    let a = (p.clamp(-1.0, 1.0) + 1.0) * PI / 4.0;
    (v * a.cos(), v * a.sin())
}

fn normalise(mut s: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let peak = s.iter().fold(0f64, |m, (l, r)| m.max(l.abs()).max(r.abs())).max(1e-9);
    let n = s.len();
    let edge = n_samples(0.004).min(n / 2);
    for i in 0..edge {
        let g = i as f64 / edge as f64;
        s[i].0 *= g;
        s[i].1 *= g;
        s[n - 1 - i].0 *= g;
        s[n - 1 - i].1 *= g;
    }
    s.into_iter().map(|(l, r)| (l * 0.9 / peak, r * 0.9 / peak)).collect()
}

/// Bell-shaped swell peaking at `peak` (0..1 of the length).
fn swell(x: f64, peak: f64) -> f64 {
    if x < peak { (x / peak).powf(2.2) } else { ((1.0 - x) / (1.0 - peak)).powf(1.6) }
}

/// Noise through a band-pass sweeping f0 -> f1 -> f2, panned left -> right.
fn whoosh(secs: f64, f0: f64, f1: f64, f2: f64, q: f64, seed: u64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut noise = Noise(seed);
    let (mut a, mut b) = (Svf::default(), Svf::default());
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let f = if x < 0.55 { f0 + (f1 - f0) * (x / 0.55) } else { f1 + (f2 - f1) * ((x - 0.55) / 0.45) };
            let v = swell(x, 0.55);
            let (_, bl, _) = a.run(noise.next(), f, q);
            let (_, br, _) = b.run(noise.next(), f * 1.04, q);
            let (pl, _) = pan(1.0, -0.9 + 1.8 * x);
            let (_, pr) = pan(1.0, -0.9 + 1.8 * x);
            (bl * v * pl, br * v * pr)
        })
        .collect()
}

fn riser(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut noise = Noise(7);
    let mut f = Svf::default();
    let mut phase = 0.0;
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let freq = 180.0 * (8.0f64).powf(x);
            phase += 2.0 * PI * freq / SRATE as f64;
            let tone = phase.sin() * 0.5 + (phase * 1.5).sin() * 0.25 + (phase * 2.0).sin() * 0.15;
            let (_, band, _) = f.run(noise.next(), 400.0 + 6000.0 * x, 1.2);
            let v = x.powf(2.0);
            let wob = 1.0 + 0.3 * (2.0 * PI * (4.0 + 20.0 * x) * x * secs).sin();
            let s = (tone * 0.6 + band * 0.8) * v * wob;
            (s * (1.0 - 0.15 * (x * 9.0).sin()), s * (1.0 + 0.15 * (x * 9.0).sin()))
        })
        .collect()
}

fn impact(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut noise = Noise(99);
    let mut lp = Svf::default();
    let mut phase = 0.0;
    (0..n)
        .map(|i| {
            let t = i as f64 / SRATE as f64;
            let freq = 45.0 + 90.0 * (-t * 9.0).exp();
            phase += 2.0 * PI * freq / SRATE as f64;
            let boom = phase.sin() * (-t * 2.2).exp();
            let (low, _, _) = lp.run(noise.next(), 2500.0 * (-t * 6.0).exp() + 200.0, 0.7);
            let crack = low * (-t * 14.0).exp() * 1.4;
            let s = (boom + crack).tanh();
            (s, s)
        })
        .collect()
}

fn reverse_cymbal(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut noise = Noise(3);
    let (mut a, mut b) = (Svf::default(), Svf::default());
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let v = (x * 5.0).exp() / 5f64.exp();
            let (_, _, hl) = a.run(noise.next(), 5000.0, 0.8);
            let (_, _, hr) = b.run(noise.next(), 5200.0, 0.8);
            (hl * v, hr * v)
        })
        .collect()
}

fn glitch(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut rnd = Noise(1234);
    let slice = n_samples(0.035);
    let (mut freq, mut on, mut side) = (400.0, true, 0.0);
    let mut phase = 0.0;
    (0..n)
        .map(|i| {
            if i % slice == 0 {
                freq = 120.0 + 1800.0 * (rnd.next() * 0.5 + 0.5);
                on = rnd.next() > -0.4;
                side = rnd.next();
            }
            phase += 2.0 * PI * freq / SRATE as f64;
            let sq = if phase.sin() >= 0.0 { 1.0 } else { -1.0 };
            let crushed = ((sq * 0.6 + rnd.next() * 0.4) * 4.0).round() / 4.0;
            let s = if on { crushed * 0.7 } else { 0.0 };
            pan(s, side * 0.8)
        })
        .collect()
}

fn shimmer(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let notes = [523.25, 659.25, 783.99, 1046.5, 1318.5];
    (0..n)
        .map(|i| {
            let t = i as f64 / SRATE as f64;
            let x = i as f64 / n as f64;
            let env = swell(x, 0.4);
            let (mut l, mut r) = (0.0, 0.0);
            for (k, f) in notes.iter().enumerate() {
                let trem = 0.6 + 0.4 * (2.0 * PI * (5.0 + k as f64 * 1.3) * t).sin();
                l += (2.0 * PI * f * t).sin() * trem;
                r += (2.0 * PI * f * 1.003 * t + k as f64).sin() * trem;
            }
            (l * env, r * env)
        })
        .collect()
}

fn zap(secs: f64, from: f64, to: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut phase = 0.0;
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let freq = from * (to / from).powf(x);
            phase += 2.0 * PI * freq / SRATE as f64;
            let s = (phase.sin() + 0.3 * (phase * 3.0).sin()) * (1.0 - x).powf(1.5);
            (s, s)
        })
        .collect()
}

fn power_down(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let mut phase = 0.0;
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let freq = 520.0 * (1.0 - x).powf(2.0) + 30.0;
            phase += 2.0 * PI * freq / SRATE as f64;
            let saw = (phase / (2.0 * PI)).fract() * 2.0 - 1.0;
            let s = (phase.sin() * 0.6 + saw * 0.3) * (1.0 - x * 0.8);
            (s, s)
        })
        .collect()
}

/// The built-in sounds: (file name, stereo samples).
pub fn builtins() -> Vec<(&'static str, Vec<(f64, f64)>)> {
    vec![
        ("Whoosh", normalise(whoosh(0.9, 300.0, 2600.0, 700.0, 2.5, 11))),
        ("Whoosh fast", normalise(whoosh(0.45, 600.0, 4200.0, 1500.0, 2.0, 12))),
        ("Whoosh deep", normalise(whoosh(1.4, 120.0, 900.0, 250.0, 3.0, 13))),
        ("Riser", normalise(riser(2.0))),
        ("Impact boom", normalise(impact(1.8))),
        ("Reverse cymbal", normalise(reverse_cymbal(1.6))),
        ("Glitch", normalise(glitch(0.6))),
        ("Shimmer", normalise(shimmer(1.5))),
        ("Zap", normalise(zap(0.35, 1800.0, 90.0))),
        ("Pop", normalise(zap(0.12, 500.0, 140.0))),
        ("Power down", normalise(power_down(0.9))),
        // Subtle cues: paper and air.
        ("Page slide", quiet(normalise(page_slide(0.5, 3400.0, 1.0, 21)), 0.7)),
        ("Page slide soft", quiet(normalise(page_slide(0.75, 2200.0, 0.55, 22)), 0.55)),
        ("Rub", quiet(normalise(rub(0.7)), 0.6)),
        ("Blow", quiet(normalise(air(0.7, false)), 0.6)),
        ("Suck", quiet(normalise(air(0.55, true)), 0.6)),
    ]
}

/// A sound at `g` of full scale (the subtle cues sit under speech).
fn quiet(s: Vec<(f64, f64)>, g: f64) -> Vec<(f64, f64)> {
    s.into_iter().map(|(l, r)| (l * g, r * g)).collect()
}

/// Rough "grain": a wobbling level from noise smoothed to about `hz` (paper
/// fibres catching, a breath's turbulence), between 1 - `depth` and 1.
struct Grain {
    noise: Noise,
    v: f64,
    hz: f64,
    depth: f64,
}
impl Grain {
    fn next(&mut self) -> f64 {
        let a = (2.0 * PI * self.hz / SRATE as f64).min(1.0);
        self.v += a * (self.noise.next() - self.v);
        (1.0 - self.depth * 0.5 + self.depth * 2.2 * self.v).clamp(0.0, 1.6)
    }
}

/// Paper sliding over paper (only the slide, no landing): bright friction
/// noise around `centre` Hz, rough with fibre grain and the odd tiny catch,
/// a quick start and a long fade, drifting a little left to right.
fn page_slide(secs: f64, centre: f64, rough: f64, seed: u64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let (mut nl, mut nr) = (Noise(seed), Noise(seed ^ 0xA5A5));
    let mut g = Grain { noise: Noise(seed + 7), v: 0.0, hz: 140.0, depth: 0.8 * rough };
    let mut catches = Noise(seed + 13);
    let (mut hl, mut hr, mut bl, mut br, mut body) = (Svf::default(), Svf::default(), Svf::default(), Svf::default(), Svf::default());
    let mut click = 0.0;
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            // Fast in (25 ms), then easing away.
            let att = (x * secs / 0.025).min(1.0);
            let env = att * (1.0 - x).powf(1.3) * (1.0 + 0.25 * (PI * x).sin());
            // The odd fibre catching: a tiny click.
            if catches.next() > 1.0 - 0.0016 * rough {
                click = 0.8;
            }
            click *= 0.93;
            let gr = g.next();
            let f = centre * (1.1 - 0.2 * x);
            let (_, _, xl) = hl.run(nl.next(), 900.0, 0.7);
            let (_, _, xr) = hr.run(nr.next(), 900.0, 0.7);
            let (_, sl, _) = bl.run(xl + click, f, 0.9);
            let (_, sr, _) = br.run(xr + click, f * 1.06, 0.9);
            let (lo, _, _) = body.run(nl.next(), 280.0, 0.7);
            let (pl, pr) = pan(1.0, -0.35 + 0.7 * x);
            let v = env * gr;
            ((sl + lo * 0.25) * v * pl, (sr + lo * 0.25) * v * pr)
        })
        .collect()
}

/// A rub: two soft strokes of fabric or a hand over a surface, lower and
/// coarser than paper, the pitch of the friction following each stroke.
fn rub(secs: f64) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let (mut nl, mut nr) = (Noise(31), Noise(32));
    let mut g = Grain { noise: Noise(33), v: 0.0, hz: 45.0, depth: 0.9 };
    let (mut bl, mut br, mut body) = (Svf::default(), Svf::default(), Svf::default());
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            // Two strokes, the second a little weaker; each a smooth push.
            let k = (x * 2.0).min(1.999);
            let p = k.fract();
            let stroke = (PI * p).sin().powf(1.4) * if k < 1.0 { 1.0 } else { 0.75 };
            let f = 1300.0 + 500.0 * (PI * p).sin() * if k < 1.0 { 1.0 } else { -0.6 };
            let gr = g.next();
            let (_, sl, _) = bl.run(nl.next(), f, 1.1);
            let (_, sr, _) = br.run(nr.next(), f * 1.05, 1.1);
            let (lo, _, _) = body.run(nl.next(), 220.0, 0.8);
            let v = stroke * gr;
            let side = if k < 1.0 { -0.2 } else { 0.2 };
            let (pl, pr) = pan(1.0, side);
            ((sl + lo * 0.4) * v * pl, (sr + lo * 0.4) * v * pr)
        })
        .collect()
}

/// Air: a soft blow (out: swells and fades, the breath's colour opening then
/// closing) or a suck (in: builds with the colour rising, then stops short).
fn air(secs: f64, inhale: bool) -> Vec<(f64, f64)> {
    let n = n_samples(secs);
    let (mut nl, mut nr) = (Noise(41), Noise(42));
    let mut g = Grain { noise: Noise(43), v: 0.0, hz: 11.0, depth: 0.35 };
    let (mut ll, mut lr, mut bl, mut br) = (Svf::default(), Svf::default(), Svf::default(), Svf::default());
    (0..n)
        .map(|i| {
            let x = i as f64 / n as f64;
            let (env, f) = if inhale {
                // Builds, then the last 6 % closes off quickly.
                let e = x.powf(1.7) * ((1.0 - x) / 0.06).min(1.0);
                (e, 600.0 + 2200.0 * x.powf(1.3))
            } else {
                (swell(x, 0.3), 500.0 + 1100.0 * (PI * x.min(0.8) / 0.8).sin() * (1.0 - 0.4 * x))
            };
            let gr = g.next();
            let (l1, _, _) = ll.run(nl.next(), 3200.0, 0.6);
            let (r1, _, _) = lr.run(nr.next(), 3200.0, 0.6);
            let (_, sl, _) = bl.run(l1, f, 0.8);
            let (_, sr, _) = br.run(r1, f * 1.03, 0.8);
            // Mostly the band, a little of the plain breath around it.
            let v = env * gr;
            ((sl * 0.85 + l1 * 0.15) * v, (sr * 0.85 + r1 * 0.15) * v)
        })
        .collect()
}

/// The sound a transition gets by default: the chosen one, a random
/// favourite, else a random one of all (None if there are none).
pub fn pick(chosen: &str, favs: &[String], seed: u64) -> Option<String> {
    if !chosen.is_empty() && chosen != "*" {
        return Some(chosen.to_string());
    }
    ensure_builtins();
    let all = list_cached();
    let from: Vec<String> = if favs.is_empty() { all } else { favs.to_vec() };
    if from.is_empty() {
        return None;
    }
    let h = (seed ^ 0x9E37_79B9_7F4A_7C15).wrapping_mul(0xD6E8_FEB8_6659_FD93) >> 33;
    Some(from[h as usize % from.len()].clone())
}

#[cfg(test)]
mod tests {
    /// Every built-in sound is in BUILTIN_NAMES (the list new folders are filled from).
    #[test]
    fn builtin_names_match() {
        let names: Vec<&str> = super::builtins().iter().map(|b| b.0).collect();
        assert_eq!(names, super::BUILTIN_NAMES.to_vec());
        // Each is sound, not silence or clipping.
        for (n, s) in super::builtins() {
            let peak = s.iter().fold(0f64, |m, (l, r)| m.max(l.abs()).max(r.abs()));
            assert!(peak > 0.3 && peak <= 0.91, "{n}: peak {peak}");
        }
    }

    /// TIEPHOID_SOUNDS_OUT=<folder>: every built-in sound written there as WAV, to listen to.
    #[test]
    fn write_builtins_for_listening() {
        let Ok(d) = std::env::var("TIEPHOID_SOUNDS_OUT") else { return };
        std::fs::create_dir_all(&d).unwrap();
        for (n, s) in super::builtins() {
            super::write_wav(&std::path::Path::new(&d).join(format!("{n}.wav")), &s).unwrap();
        }
    }

    /// A sound placed in a title changes what plays (the player rebuilds its mix):
    /// placing, moving or giving a title a sound changes the audio signature, and
    /// the sound is among the sources.
    #[test]
    fn title_sounds_reach_playback() {
        let mut ed = crate::app::editor::Editor::default();
        let name = super::list_cached().first().cloned().expect("a built-in sound");
        let i = ed.add_title(crate::app::design::builtin_presets()[0].clone());
        let before = ed.audio_signature();
        ed.titles[i].design.sounds.push(crate::app::design::TitleSound { t: 0.5, name, db: -6.0 });
        let with = ed.audio_signature();
        assert_ne!(before, with, "a sound added: the mix is rebuilt");
        ed.titles[i].start += 1.0;
        ed.titles[i].end += 1.0;
        assert_ne!(with, ed.audio_signature(), "the title moved: so does its sound");
        let srcs = super::title_sources(&ed.played_titles());
        assert_eq!(srcs.len(), 1);
        // A sound longer than what is left of the title stops at the title's end.
        let t = &mut ed.titles[i];
        t.end = t.start + 0.6;
        let srcs = super::title_sources(&ed.played_titles());
        let r = crate::app::audio::RATE as f64;
        assert!(srcs[0].len <= (0.1 * r) as i64 + 1, "cut at the end: {} frames", srcs[0].len);
    }

    /// A sound file brought in is copied into the sounds folder once; another
    /// file of the same name gets a name of its own.
    #[test]
    fn imported_sounds_are_copied_once() {
        let src = std::env::temp_dir().join(format!("tiephoid-snd-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(src.join("other")).unwrap();
        let a = src.join("Theme tune.wav");
        std::fs::write(&a, vec![1u8; 100]).unwrap();
        let b = src.join("other").join("Theme tune.wav");
        std::fs::write(&b, vec![2u8; 200]).unwrap();
        let n1 = super::import_file(&a).unwrap();
        let n2 = super::import_file(&a).unwrap();
        let n3 = super::import_file(&b).unwrap();
        assert_eq!(n1, n2, "the same file isn't copied twice");
        assert_ne!(n1, n3);
        let dir = super::dir().unwrap();
        assert_eq!(std::fs::read(dir.join(&n1)).unwrap(), vec![1u8; 100]);
        assert_eq!(std::fs::read(dir.join(&n3)).unwrap(), vec![2u8; 200]);
        let _ = std::fs::remove_file(dir.join(&n1));
        let _ = std::fs::remove_file(dir.join(&n3));
        let _ = std::fs::remove_dir_all(&src);
    }

    use super::*;

    #[test]
    fn builtins_are_loud_enough() {
        // (The subtle cues, paper and air, sit lower on purpose.)
        for (name, s) in builtins().into_iter().filter(|b| ORIGINAL.contains(&b.0)) {
            let peak = s.iter().fold(0f64, |m, (l, r)| m.max(l.abs()).max(r.abs()));
            assert!(peak > 0.8 && peak <= 0.9001, "{name}: {peak}");
            assert!(s.iter().all(|(l, r)| l.is_finite() && r.is_finite()), "{name}");
        }
    }

    #[test]
    fn a_sound_is_centred_on_its_cut() {
        // A 1 s sound written to the (test) sounds folder, on the cut at 4 s.
        let d = dir().unwrap();
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("hit.wav");
        let n = 48000u32;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + n * 4).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&48000u32.to_le_bytes());
        wav.extend_from_slice(&(48000u32 * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(n * 4).to_le_bytes());
        for i in 0..n {
            let v = ((i as f32 * 0.05).sin() * 8000.0) as i16;
            wav.extend_from_slice(&v.to_le_bytes());
            wav.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(&path, wav).unwrap();
        assert!(list().contains(&"hit.wav".to_string()));
        let mk = |id: u64, start: f64| Clip { speed: 1.0, reverse: false, keep_pitch: false, keys: Vec::new(), social_keys: Vec::new(), hl: (0, 0, 0.0, 0), stab: None, ramp: Vec::new(),
            id,
            media: 1,
            stream: 0,
            track: 1,
            start,
            in_point: 0.0,
            dur: 4.0,
            src_len: 100.0,
            link: id,
            label: String::new(),
            kind: TrackKind::Video,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf: Default::default(),
        };
        let mut b = mk(2, 4.0);
        b.tin = Some(super::super::transitions::Transition { kind: "dissolve".into(), dur: 1.0, sound: Some("hit.wav".into()), sound_db: -6.0, align: 0, auto: 0 });
        let s = sources(&[mk(1, 0.0), b], 30.0);
        assert_eq!(s.len(), 1);
        // A steady tone: its loudest 20 ms is at the very start (first window).
        let h = hit("hit.wav");
        assert_eq!(s[0].start, ((4.0 - h) * 48000.0).round() as i64, "its hit on the cut");
        assert_eq!(s[0].len, 48000);
        assert_eq!(s[0].fx.gain_db, -6.0);
    }
}
