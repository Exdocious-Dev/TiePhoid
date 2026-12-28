// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio side of the editor: a background decode cache (one entry per
//! media stream) and the playback engine that mixes clips to the device.

use crate::media::audio::{decode_streams, Pcm};
use crate::platform::audio_out::AudioOut;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub const RATE: u32 = 48_000;

pub enum AudioState {
    Loading(Arc<AtomicU32>),
    Ready(Arc<Pcm>),
    Failed(String),
}

type Key = (u64, usize); // (media id, stream index)

pub struct AudioCache {
    entries: HashMap<Key, AudioState>,
    tx: Sender<(Key, Result<Pcm, String>)>,
    rx: Receiver<(Key, Result<Pcm, String>)>,
    cancel: Arc<AtomicBool>,
    /// Media whose file is missing: not decoded, and silent.
    offline: std::collections::HashSet<u64>,
}

impl Default for AudioCache {
    fn default() -> Self {
        let (tx, rx) = channel();
        AudioCache { entries: HashMap::new(), tx, rx, cancel: Arc::new(AtomicBool::new(false)), offline: Default::default() }
    }
}

impl Drop for AudioCache {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl AudioCache {
    /// Decode several streams of one file in a single read of the file.
    pub fn request_streams(&mut self, media: u64, streams: &[usize], path: PathBuf) {
        if self.offline.contains(&media) {
            return;
        }
        let todo: Vec<usize> = streams.iter().copied().filter(|s| !self.entries.contains_key(&(media, *s))).collect();
        if todo.is_empty() {
            return;
        }
        let progress: Vec<Arc<AtomicU32>> = todo.iter().map(|_| Arc::new(AtomicU32::new(0))).collect();
        for (s, p) in todo.iter().zip(&progress) {
            self.entries.insert((media, *s), AudioState::Loading(p.clone()));
        }
        let tx = self.tx.clone();
        let cancel = self.cancel.clone();
        std::thread::spawn(move || {
            let refs: Vec<&AtomicU32> = progress.iter().map(|p| p.as_ref()).collect();
            let results = decode_streams(&path, &todo, RATE, &refs, &cancel);
            for (s, r) in todo.iter().zip(results) {
                let _ = tx.send(((media, *s), r.map_err(|e| e.to_string())));
            }
        });
    }

    /// Collect finished decodes. Returns true if anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok((key, r)) = self.rx.try_recv() {
            if self.offline.contains(&key.0) {
                continue;
            }
            let st = match r {
                Ok(p) => AudioState::Ready(Arc::new(p)),
                Err(e) => AudioState::Failed(e),
            };
            self.entries.insert(key, st);
            changed = true;
        }
        changed
    }

    /// Tests: a decoded stream without reading a file.
    #[cfg(test)]
    pub fn insert_pcm(&mut self, media: u64, stream: usize, pcm: Arc<Pcm>) {
        self.entries.insert((media, stream), AudioState::Ready(pcm));
    }

    /// Marks `media` offline (silent, nothing decoded) or back online (decoded
    /// again when asked). Its decoded sound is dropped either way.
    pub fn set_offline(&mut self, media: u64, off: bool) {
        let changed = if off { self.offline.insert(media) } else { self.offline.remove(&media) };
        if changed {
            self.entries.retain(|k, _| k.0 != media);
        }
    }

    pub fn get(&self, media: u64, stream: usize) -> Option<&AudioState> {
        self.entries.get(&(media, stream))
    }

    pub fn pcm(&self, media: u64, stream: usize) -> Option<Arc<Pcm>> {
        match self.entries.get(&(media, stream)) {
            Some(AudioState::Ready(p)) => Some(p.clone()),
            _ => None,
        }
    }

    pub fn ready_count(&self) -> usize {
        self.entries.values().filter(|e| matches!(e, AudioState::Ready(_))).count()
    }

    pub fn loading(&self) -> bool {
        self.entries.values().any(|e| matches!(e, AudioState::Loading(_)))
    }
}

/// One clip's audio as seen by the mixer (all positions in frames).
#[derive(Clone)]
pub struct Source {
    pub pcm: Arc<Pcm>,
    pub start: i64,
    pub src_in: i64,
    pub len: i64,
    /// Timeline track (its fader / pan apply); usize::MAX = none (media preview).
    pub track: usize,
    /// The clip's audio effects and their running state.
    pub fx: super::audiofx::AudioFx,
    pub st: super::audiofx::FxState,
    /// Clip speed: the sound plays faster / slower like tape (pitch follows,
    /// unless `keep_pitch`); 0 = a freeze frame (silent).
    pub speed: f64,
    /// Played backwards (the clip's footage, its end first).
    pub reverse: bool,
    /// Time-stretched instead of tape speed: the pitch stays.
    pub keep_pitch: bool,
    /// The clip's speed zone (seconds from its in-point), if it has one: the
    /// speed then changes along the clip instead of `speed` all the way.
    pub ramp: Option<std::sync::Arc<super::ramp::SpeedMap>>,
    /// Time-stretch grain shifts found so far: (grain, shift).
    pub grains: Vec<(i64, i64)>,
    /// Sound effects placed over part of the clip's track (timeline time).
    pub regions: Vec<super::fxregion::AudioRegion>,
    /// The clip's sound keyframes: (timeline seconds, dB, pan), in time order.
    pub env: Vec<(f64, f32, f32)>,
    /// Noise reduction: the clip's background noise, measured on first use.
    pub noise: Option<Vec<f32>>,
}

impl Source {
    /// Frames [lo, lo + out.len()/2) of the timeline from this clip, effects
    /// applied, as -1..1 floats (`tmp` is scratch).
    pub fn read_fx(&mut self, lo: i64, tmp: &mut [i16], out: &mut [f32]) {
        match self.fx.denoise {
            Some(strength) => {
                // Read a little more on both sides, so the noise reduction
                // adds no delay; then the rest of the effects as usual.
                let pad = super::denoise::PAD;
                let n = out.len() / 2;
                if self.noise.is_none() {
                    self.noise = Some(self.measure_noise());
                }
                let mut ext = vec![0f32; (n + 2 * pad) * 2];
                let mut tmp2 = vec![0i16; (n + 2 * pad) * 2];
                self.read_raw(lo - pad as i64, &mut tmp2, &mut ext);
                super::denoise::reduce(&ext, self.noise.as_deref().unwrap_or(&[]), strength, out);
            }
            None => {
                // Noise reduction placed over part of the clip's track: the
                // cleaned sound blended in by the placement's weight (its own
                // fade in / out); the other placed effects run below as usual.
                let n = out.len() / 2;
                let rf = RATE as f64;
                let placed = self.regions.iter().find(|g| g.fx.denoise.is_some() && lo < (g.r.end * rf).round() as i64 && lo + n as i64 > (g.r.start * rf).round() as i64).map(|g| (g.fx.denoise.unwrap_or(0.5), g.r.clone()));
                match placed {
                    Some((strength, reg)) => {
                        let pad = super::denoise::PAD;
                        if self.noise.is_none() {
                            self.noise = Some(self.measure_noise());
                        }
                        let mut ext = vec![0f32; (n + 2 * pad) * 2];
                        let mut tmp2 = vec![0i16; (n + 2 * pad) * 2];
                        self.read_raw(lo - pad as i64, &mut tmp2, &mut ext);
                        super::denoise::reduce(&ext, self.noise.as_deref().unwrap_or(&[]), strength, out);
                        for i in 0..n {
                            let w = reg.weight((lo + i as i64) as f64 / rf);
                            for c in 0..2 {
                                let dry = ext[(pad + i) * 2 + c];
                                out[i * 2 + c] = dry + (out[i * 2 + c] - dry) * w;
                            }
                        }
                    }
                    None => self.read_raw(lo, tmp, out),
                }
            }
        }
        super::audiofx::process(&self.fx, &mut self.st, out, lo - self.start, self.len, RATE);
        for g in &mut self.regions {
            g.run(lo, out, RATE);
        }
    }

    /// The clip's background noise: frames from across its footage, mixed to mono.
    fn measure_noise(&self) -> Vec<f32> {
        let n = super::denoise::N;
        let span = self.span().max(1);
        let count = 80.min((span / n as i64).max(1));
        let mut raw = vec![0i16; n * 2];
        let frames: Vec<Vec<f32>> = (0..count)
            .map(|k| {
                self.pcm.read(self.src_in + span * k / count, &mut raw);
                (0..n).map(|i| (raw[i * 2] as f32 + raw[i * 2 + 1] as f32) * (0.5 / 32768.0)).collect()
            })
            .collect();
        super::denoise::profile(&frames)
    }

    /// Frames [lo, ..) of the clip's sound at its speed / direction, before effects.
    fn read_raw(&mut self, lo: i64, tmp: &mut [i16], out: &mut [f32]) {
        let n = out.len() / 2;
        if self.ramp.is_some() {
            if self.keep_pitch {
                self.stretch(lo - self.start, out);
            } else {
                self.varispeed(lo - self.start, out);
            }
        } else if self.keep_pitch && self.speed > 0.0 && (self.speed - 1.0).abs() > 1e-9 {
            self.stretch(lo - self.start, out);
        } else if self.reverse && self.speed > 0.0 {
            self.varispeed(lo - self.start, out);
        } else if (self.speed - 1.0).abs() < 1e-9 {
            self.pcm.read(self.src_in + (lo - self.start), &mut tmp[..n * 2]);
            for (o, v) in out.iter_mut().zip(&tmp[..n * 2]) {
                *o = *v as f32 * (1.0 / 32768.0);
            }
        } else if self.speed <= 0.0 {
            out.iter_mut().for_each(|o| *o = 0.0);
        } else {
            self.varispeed(lo - self.start, out);
        }
    }
}

/// Time-stretch grains: length (40 ms), hop (half: Hann windows add up to 1)
/// and how far a grain may shift to line up with the one before (10 ms).
const GRAIN: usize = 1920;
const HOP: i64 = 960;
const SHIFT: i64 = 480;

impl Source {
    /// Footage frames the clip plays (`len * speed`).
    fn span(&self) -> i64 {
        if self.ramp.is_some() {
            return self.ramp_pos(self.len as f64).round() as i64;
        }
        (self.len as f64 * self.speed).round() as i64
    }

    /// With a speed zone: the footage frame (from `src_in`) played at clip frame `u`.
    fn ramp_pos(&self, u: f64) -> f64 {
        match &self.ramp {
            Some(m) => {
                let r = RATE as f64;
                let in_point = self.src_in as f64 / r;
                (m.src_at(u / r) - in_point) * r
            }
            None => u * self.speed,
        }
    }

    /// The clip's sound in playing order: frames from `v` (0 = what plays
    /// first; reversed clips run from their footage's end).
    fn read_virtual(&self, v: i64, out: &mut [i16]) {
        if !self.reverse {
            self.pcm.read(self.src_in + v, out);
            return;
        }
        let m = (out.len() / 2) as i64;
        // Virtual frame v is footage frame span - 1 - v.
        self.pcm.read(self.src_in + self.span() - v - m, out);
        let (mut i, mut j) = (0usize, out.len() / 2);
        while j > i + 1 {
            j -= 1;
            out.swap(i * 2, j * 2);
            out.swap(i * 2 + 1, j * 2 + 1);
            i += 1;
        }
    }

    /// Tape speed: frame u0 + i of the clip plays virtual frame (u0 + i) * speed
    /// (linearly interpolated).
    fn varispeed(&self, u0: i64, out: &mut [f32]) {
        let n = out.len() / 2;
        let sp = self.speed;
        if self.ramp.is_some() {
            // The speed changes along the clip: each frame's own footage place.
            let p0 = self.ramp_pos(u0 as f64);
            let p1 = self.ramp_pos((u0 + n as i64) as f64);
            let first = p0.floor() as i64;
            let need = ((p1 - first as f64).ceil().max(0.0) as usize + 3).min(n * 32 + 3);
            let mut raw = vec![0i16; need * 2];
            self.read_virtual(first, &mut raw);
            for i in 0..n {
                let p = (self.ramp_pos((u0 + i as i64) as f64) - first as f64).max(0.0);
                let k = (p.floor() as usize).min(need - 2);
                let f = (p - k as f64).min(1.0) as f32;
                for ch in 0..2 {
                    let (a, b) = (raw[k * 2 + ch] as f32, raw[(k + 1) * 2 + ch] as f32);
                    out[i * 2 + ch] = (a + (b - a) * f) * (1.0 / 32768.0);
                }
            }
            return;
        }
        let p0 = u0 as f64 * sp;
        let first = p0.floor() as i64;
        let need = ((n as f64) * sp).ceil() as usize + 2;
        let mut raw = vec![0i16; need * 2];
        self.read_virtual(first, &mut raw);
        for i in 0..n {
            let p = p0 + i as f64 * sp - first as f64;
            let k = (p.floor() as usize).min(need - 2);
            let f = (p - k as f64) as f32;
            for ch in 0..2 {
                let (a, b) = (raw[k * 2 + ch] as f32, raw[(k + 1) * 2 + ch] as f32);
                out[i * 2 + ch] = (a + (b - a) * f) * (1.0 / 32768.0);
            }
        }
    }

    /// Where grain `k` reads (virtual frames, before its shift).
    fn grain_at(&self, k: i64) -> i64 {
        self.ramp_pos((k * HOP) as f64).round() as i64
    }

    /// Grain `k`'s shift: the one (within SHIFT) whose start sounds most like
    /// the natural continuation of grain k - 1 (shifted by `prev`), so the
    /// overlap adds up without cancelling (no phasing, no clicks).
    fn find_shift(&self, k: i64, prev: i64) -> i64 {
        const L: usize = GRAIN / 2;
        let want_at = self.grain_at(k - 1) + prev + HOP;
        let mut want = vec![0i16; L * 2];
        self.read_virtual(want_at, &mut want);
        let base = self.grain_at(k) - SHIFT;
        let mut have = vec![0i16; (L + 2 * SHIFT as usize + 1) * 2];
        self.read_virtual(base, &mut have);
        let mono = |b: &[i16], i: usize| (b[i * 2] as f32 + b[i * 2 + 1] as f32) * 0.5;
        let score = |off: usize, step: usize| -> f32 {
            let (mut xy, mut yy) = (0f32, 1.0f32);
            let mut i = 0;
            while i < L {
                let (x, y) = (mono(&want, i), mono(&have, off + i));
                xy += x * y;
                yy += y * y;
                i += step;
            }
            xy / yy.sqrt()
        };
        // Coarse (every 4th frame, steps of 4), then exact around the best.
        let span = 2 * SHIFT as usize;
        let mut best = (SHIFT as usize, f32::MIN);
        for off in (0..=span).step_by(4) {
            let sc = score(off, 4);
            if sc > best.1 {
                best = (off, sc);
            }
        }
        let c = best.0;
        let mut fine = (c, f32::MIN);
        for off in c.saturating_sub(3)..=(c + 3).min(span) {
            let sc = score(off, 1);
            if sc > fine.1 {
                fine = (off, sc);
            }
        }
        fine.0 as i64 - SHIFT
    }

    /// Grain `k`'s shift, remembered: worked out from the one before when it
    /// is known (playing / exporting straight on), else from a fresh start.
    fn shift_of(&mut self, k: i64) -> i64 {
        if k <= 0 {
            return 0;
        }
        if let Some(&(_, d)) = self.grains.iter().find(|g| g.0 == k) {
            return d;
        }
        let prev = match self.grains.iter().find(|g| g.0 == k - 1) {
            Some(&(_, d)) => d,
            None if k == 1 => 0,
            None => self.find_shift(k - 1, 0),
        };
        let d = self.find_shift(k, prev);
        self.grains.retain(|g| (g.0 - k).abs() < 8 && g.0 != k - 1);
        self.grains.push((k - 1, prev));
        self.grains.push((k, d));
        d
    }

    /// Speed with the pitch kept: grains read at `speed` times their place,
    /// laid down at their own place, overlapped with Hann windows.
    fn stretch(&mut self, u0: i64, out: &mut [f32]) {
        let n = out.len() as i64 / 2;
        out.iter_mut().for_each(|o| *o = 0.0);
        let g = GRAIN as i64;
        let k0 = (u0 - g + 1).div_euclid(HOP) + 1;
        let k1 = (u0 + n - 1).div_euclid(HOP);
        let mut buf = vec![0i16; GRAIN * 2];
        for k in k0..=k1 {
            let d = self.shift_of(k);
            self.read_virtual(self.grain_at(k) + d, &mut buf);
            let at = k * HOP - u0;
            let (i0, i1) = ((-at).max(0), (n - at).min(g));
            for i in i0..i1 {
                let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / GRAIN as f32).cos();
                let o = ((at + i) * 2) as usize;
                let iu = i as usize * 2;
                out[o] += buf[iu] as f32 * w * (1.0 / 32768.0);
                out[o + 1] += buf[iu + 1] as f32 * w * (1.0 / 32768.0);
            }
        }
    }
}

/// Level points take this long to reach their level (no clicks).
pub const LEVEL_RAMP: f64 = 0.05;

/// A duck: the track lowered by `db` from `start` to `end`, faded down over
/// `fade_in` and back up over `fade_out` (both inside the span).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Duck {
    pub start: f64,
    pub end: f64,
    pub db: f32,
    pub fade_in: f64,
    pub fade_out: f64,
}

impl Duck {
    /// Gain (linear) the duck applies at time t.
    pub fn gain(&self, t: f64) -> f32 {
        if t <= self.start || t >= self.end {
            return 1.0;
        }
        let low = 10f32.powf(self.db / 20.0);
        let k = ((t - self.start) / self.fade_in.max(LEVEL_RAMP)).min((self.end - t) / self.fade_out.max(LEVEL_RAMP)).clamp(0.0, 1.0) as f32;
        1.0 + (low - 1.0) * k
    }
}

/// A track as the mixer sees it: fader level, pan, level points (time, level;
/// a negative level = back to the fader) and ducks, in the mixer's time.
#[derive(Clone, Debug, Default)]
pub struct TrackMix {
    pub vol: f32,
    pub pan: f32,
    pub points: Vec<(f64, f32)>,
    pub ducks: Vec<Duck>,
}

impl TrackMix {
    /// Level (linear) at time t: the last point at or before t (ramped in
    /// over LEVEL_RAMP from the level before it), else the fader.
    pub fn level(&self, t: f64) -> f32 {
        self.points_level(t) * self.ducks.iter().map(|d| d.gain(t)).product::<f32>()
    }

    fn points_level(&self, t: f64) -> f32 {
        let at = |g: f32| if g < 0.0 { self.vol } else { g };
        let i = self.points.partition_point(|p| p.0 <= t);
        if i == 0 {
            return self.vol;
        }
        let (pt, g) = self.points[i - 1];
        let prev = if i >= 2 { at(self.points[i - 2].1) } else { self.vol };
        let k = ((t - pt) / LEVEL_RAMP).clamp(0.0, 1.0) as f32;
        prev + (at(g) - prev) * k
    }
}

/// [left, right] gains of `track` at time t (unknown track = unity).
pub fn gains_at(mixes: &[TrackMix], track: usize, t: f64) -> [f32; 2] {
    match mixes.get(track) {
        Some(m) => track_gains(m.level(t), m.pan),
        None => [1.0, 1.0],
    }
}

/// Left / right gains from a clip's sound keyframes at timeline time `t`
/// (eased between keys like the picture's); [1, 1] without keys.
pub fn env_gains(env: &[(f64, f32, f32)], t: f64) -> [f32; 2] {
    if env.is_empty() {
        return [1.0, 1.0];
    }
    let i = env.partition_point(|k| k.0 <= t);
    let (db, pan) = match (i.checked_sub(1).map(|j| env[j]), env.get(i)) {
        (Some(a), Some(b)) if b.0 > a.0 => {
            let f = ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) as f32;
            let e = f * f * (3.0 - 2.0 * f);
            (a.1 + (b.1 - a.1) * e, a.2 + (b.2 - a.2) * e)
        }
        (Some(a), _) => (a.1, a.2),
        (None, Some(b)) => (b.1, b.2),
        (None, None) => (0.0, 0.0),
    };
    track_gains(10f32.powf(db / 20.0), pan)
}

/// Left / right gains of a track from its volume (linear) and pan (-1..1).
pub fn track_gains(volume: f32, pan: f32) -> [f32; 2] {
    let p = pan.clamp(-1.0, 1.0);
    [volume * (1.0 - p).min(1.0), volume * (1.0 + p).min(1.0)]
}

struct Shared {
    stop: AtomicBool,
    written: AtomicU64,
    latency: AtomicU64,
    peak_l: AtomicU32,
    peak_r: AtomicU32,
    gain: AtomicU32,
    failed: Mutex<Option<String>>,
    /// Per-track fader, pan and level points, set live by the UI.
    track_mix: Mutex<Vec<TrackMix>>,
    /// Per-track peak levels after the fader since the last read.
    track_peaks: Mutex<Vec<[f32; 2]>>,
    /// Scrubbing: play from this frame next (i64::MIN: carry on).
    jump: std::sync::atomic::AtomicI64,
    /// Scrubbing: silence from this frame on (i64::MAX: no limit).
    until: std::sync::atomic::AtomicI64,
    /// The next frame to be mixed (`read_ahead` keeps in front of it).
    next: std::sync::atomic::AtomicI64,
}

pub struct Engine {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    start_frame: i64,
    pub signature: u64,
}

const BLOCK: usize = 1024;
/// How far ahead of the mixer footage is decoded (0.7 s).
const AHEAD: i64 = 32 * BLOCK as i64;

/// Decodes the footage the mixer comes to next into the streams' caches, on a thread of its
/// own: sound is decoded over a second at a time, for every track at the same moment, and the
/// device would run dry if the mixer did that itself. Ends by itself when the engine stops.
fn read_ahead(mut sources: Vec<Source>, start: i64, sh: Arc<Shared>) {
    for s in &mut sources {
        // (Only the footage matters: no time-stretching.)
        s.keep_pitch = false;
    }
    std::thread::spawn(move || {
        let (mut tmp, mut out) = (vec![0i16; BLOCK * 2], vec![0f32; BLOCK * 2]);
        let step = 4 * BLOCK as i64;
        let mut done = start;
        while !sh.stop.load(Ordering::Relaxed) && sh.failed.lock().unwrap_or_else(|e| e.into_inner()).is_none() {
            let at = sh.next.load(Ordering::Relaxed);
            // (Scrubbing plays short grains here and there: nothing to read ahead.)
            if sh.until.load(Ordering::Relaxed) != i64::MAX || done >= at + AHEAD {
                if done > at + AHEAD + step {
                    done = at; // jumped back
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            done = done.max(at) + step;
            for s in sources.iter_mut().filter(|s| done + BLOCK as i64 > s.start && done < s.start + s.len) {
                if sh.stop.load(Ordering::Relaxed) {
                    return;
                }
                let lo = done.max(s.start);
                s.read_raw(lo, &mut tmp, &mut out);
            }
        }
    });
}

/// Level of frame `f` in a scrub grain from `start` to `until` (fades of 256
/// frames, about 5 ms, so grains don't click); 1 when not scrubbing.
fn grain_env(f: i64, start: i64, until: i64) -> f32 {
    if until == i64::MAX {
        return 1.0;
    }
    ((f - start) as f32 / 256.0).min((until - f) as f32 / 256.0).clamp(0.0, 1.0)
}

impl Engine {
    pub fn start(sources: Vec<Source>, start_time: f64, gain: f32, signature: u64) -> Engine {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            written: AtomicU64::new(0),
            latency: AtomicU64::new(0),
            peak_l: AtomicU32::new(0),
            peak_r: AtomicU32::new(0),
            gain: AtomicU32::new(gain.to_bits()),
            failed: Mutex::new(None),
            track_mix: Mutex::new(Vec::new()),
            track_peaks: Mutex::new(Vec::new()),
            jump: std::sync::atomic::AtomicI64::new(i64::MIN),
            until: std::sync::atomic::AtomicI64::new(i64::MAX),
            next: std::sync::atomic::AtomicI64::new((start_time * RATE as f64).round() as i64),
        });
        let start_frame = (start_time * RATE as f64).round() as i64;
        let sh = shared.clone();
        let mut sources = sources;
        read_ahead(sources.clone(), start_frame, shared.clone());
        let thread = std::thread::spawn(move || {
            // (Tests make no sound.)
            let mut out = match if cfg!(test) && std::env::var_os("TIEPHOID_BENCH_PROJECT").is_none() { Err("no sound in tests".into()) } else { AudioOut::open(RATE) } {
                Ok(o) => o,
                Err(e) => {
                    *sh.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                    return;
                }
            };
            let mut mix = vec![0f32; BLOCK * 2];
            let mut pcm = vec![0i16; BLOCK * 2];
            let mut tmp = vec![0i16; BLOCK * 2];
            let mut fbuf = vec![0f32; BLOCK * 2];
            let mut pos = start_frame;
            let mut mixes: Vec<TrackMix> = Vec::new();
            let mut tpeaks: Vec<[f32; 2]> = Vec::new();
            let mut grain_start = i64::MIN;
            while !sh.stop.load(Ordering::Relaxed) {
                // Scrubbing: jump to the new spot; silence past the grain's end.
                let j = sh.jump.swap(i64::MIN, Ordering::Relaxed);
                if j != i64::MIN {
                    pos = j;
                    grain_start = j;
                }
                let until = sh.until.load(Ordering::Relaxed);
                if pos >= until {
                    pcm.iter_mut().for_each(|v| *v = 0);
                    if let Err(e) = out.write(&pcm) {
                        *sh.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                        return;
                    }
                    continue;
                }
                mix.iter_mut().for_each(|v| *v = 0.0);
                mixes.clone_from(&sh.track_mix.lock().unwrap_or_else(|p| p.into_inner()));
                tpeaks.iter_mut().for_each(|p| *p = [0.0; 2]);
                let (b0, b1) = (pos, pos + BLOCK as i64);
                for s in sources.iter_mut() {
                    let (c0, c1) = (s.start, s.start + s.len);
                    let (lo, hi) = (b0.max(c0), b1.min(c1));
                    if lo >= hi {
                        continue;
                    }
                    // Samples for [lo, hi) of this clip (decoded on demand), effects applied.
                    let n = (hi - lo) as usize;
                    s.read_fx(lo, &mut tmp, &mut fbuf[..n * 2]);
                    let o0 = ((lo - b0) * 2) as usize;
                    let mut g = [1.0f32, 1.0];
                    let (mut pl, mut pr) = (0f32, 0f32);
                    for (i, v) in fbuf[..n * 2].iter().enumerate() {
                        // Level points: the gain is looked up every 64 frames.
                        if i % 128 == 0 {
                            let tt = (lo + (i / 2) as i64) as f64 / RATE as f64;
                            g = gains_at(&mixes, s.track, tt);
                            let e = env_gains(&s.env, tt);
                            g = [g[0] * e[0], g[1] * e[1]];
                        }
                        let x = *v * g[i & 1];
                        mix[o0 + i] += x;
                        if i & 1 == 0 {
                            pl = pl.max(x.abs());
                        } else {
                            pr = pr.max(x.abs());
                        }
                    }
                    if s.track != usize::MAX {
                        if tpeaks.len() <= s.track {
                            tpeaks.resize(s.track + 1, [0.0; 2]);
                        }
                        tpeaks[s.track][0] = tpeaks[s.track][0].max(pl);
                        tpeaks[s.track][1] = tpeaks[s.track][1].max(pr);
                    }
                }
                // (A benchmark uses the device for its clock: silent.)
                let g = if cfg!(test) { 0.0 } else { f32::from_bits(sh.gain.load(Ordering::Relaxed)) };
                let (mut pl, mut pr) = (0f32, 0f32);
                for i in 0..BLOCK {
                    // A scrub grain fades in and out over ~5 ms (no clicks).
                    let env = grain_env(pos + i as i64, grain_start, until);
                    let l = (mix[i * 2] * g * env).clamp(-1.0, 1.0);
                    let r = (mix[i * 2 + 1] * g * env).clamp(-1.0, 1.0);
                    pl = pl.max(l.abs());
                    pr = pr.max(r.abs());
                    pcm[i * 2] = (l * 32767.0) as i16;
                    pcm[i * 2 + 1] = (r * 32767.0) as i16;
                }
                {
                    let mut tp = sh.track_peaks.lock().unwrap_or_else(|p| p.into_inner());
                    if tp.len() < tpeaks.len() {
                        tp.resize(tpeaks.len(), [0.0; 2]);
                    }
                    for (a, b) in tp.iter_mut().zip(&tpeaks) {
                        a[0] = a[0].max(b[0]);
                        a[1] = a[1].max(b[1]);
                    }
                }
                sh.peak_l.fetch_max(pl.to_bits(), Ordering::Relaxed);
                sh.peak_r.fetch_max(pr.to_bits(), Ordering::Relaxed);
                if let Err(e) = out.write(&pcm) {
                    *sh.failed.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
                    return;
                }
                pos += BLOCK as i64;
                sh.next.store(pos, Ordering::Relaxed);
                sh.latency.store(out.latency_frames() as u64, Ordering::Relaxed);
                sh.written.fetch_add(BLOCK as u64, Ordering::Relaxed);
            }
        });
        Engine { shared, thread: Some(thread), start_frame, signature }
    }

    /// An engine for scrubbing: the device stays open, silent until `scrub`.
    pub fn scrubber(sources: Vec<Source>, gain: f32, signature: u64) -> Engine {
        let e = Engine::start(sources, 0.0, gain, signature);
        e.shared.until.store(i64::MIN, Ordering::Relaxed);
        e
    }

    /// Scrubbing: play `len` seconds from `t` (played time), then silence.
    pub fn scrub(&self, t: f64, len: f64) {
        let f = (t.max(0.0) * RATE as f64).round() as i64;
        self.shared.jump.store(f, Ordering::Relaxed);
        self.shared.until.store(f + (len * RATE as f64) as i64, Ordering::Relaxed);
    }

    /// Current audible position in seconds (None if the device failed).
    pub fn position(&self) -> Option<f64> {
        if self.shared.failed.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return None;
        }
        let w = self.shared.written.load(Ordering::Relaxed) as i64;
        let lat = self.shared.latency.load(Ordering::Relaxed) as i64;
        Some((self.start_frame + (w - lat).max(0)) as f64 / RATE as f64)
    }

    pub fn error(&self) -> Option<String> {
        self.shared.failed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Per-track [left, right] gains (index = track), applied from the next block.
    pub fn set_track_mix(&self, m: Vec<TrackMix>) {
        *self.shared.track_mix.lock().unwrap_or_else(|p| p.into_inner()) = m;
    }

    /// Per-track peak levels (after fader and pan) since the last call.
    pub fn take_track_peaks(&self) -> Vec<[f32; 2]> {
        std::mem::take(&mut *self.shared.track_peaks.lock().unwrap_or_else(|p| p.into_inner()))
    }

    pub fn set_gain(&self, g: f32) {
        self.shared.gain.store(g.to_bits(), Ordering::Relaxed);
    }

    /// Peak levels since the last call (linear 0..1).
    pub fn take_peaks(&self) -> (f32, f32) {
        (
            f32::from_bits(self.shared.peak_l.swap(0, Ordering::Relaxed)),
            f32::from_bits(self.shared.peak_r.swap(0, Ordering::Relaxed)),
        )
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join(); // a mixer thread that panicked has nothing left to hand back
        }
    }
}

#[cfg(test)]
mod gain_tests {
    use super::{track_gains, TrackMix};

    #[test]
    fn level_points_ramp_and_return_to_the_fader() {
        let m = TrackMix { vol: 1.0, pan: 0.0, points: vec![(2.0, 0.25), (5.0, -1.0)], ducks: Vec::new() };
        assert_eq!(m.level(1.0), 1.0);
        assert!((m.level(2.025) - 0.625).abs() < 1e-3, "half-way through the ramp");
        assert_eq!(m.level(3.0), 0.25);
        assert_eq!(m.level(6.0), 1.0, "a negative level = back to the fader");
    }

    #[test]
    fn pan_is_a_balance_control() {
        assert_eq!(track_gains(1.0, 0.0), [1.0, 1.0]);
        assert_eq!(track_gains(0.5, -1.0), [0.5, 0.0]);
        assert_eq!(track_gains(2.0, 0.5), [1.0, 2.0]);
        assert_eq!(track_gains(1.0, 9.0), [0.0, 1.0]);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn scrub_grains_fade_in_and_out() {
        use super::grain_env;
        assert_eq!(grain_env(5, 0, i64::MAX), 1.0, "normal playback is untouched");
        assert_eq!(grain_env(0, 0, 3840), 0.0);
        assert_eq!(grain_env(1000, 0, 3840), 1.0);
        assert!((grain_env(128, 0, 3840) - 0.5).abs() < 1e-6);
        assert!(grain_env(3839, 0, 3840) < 0.01, "fades out at the end");
    }

    use super::*;

    fn source(d: Vec<i16>, len: i64, speed: f64, reverse: bool, keep_pitch: bool) -> Source {
        Source {
            ramp: None,
            pcm: Arc::new(Pcm::from_samples(RATE, d)),
            start: 0,
            src_in: 0,
            len,
            track: usize::MAX,
            fx: Default::default(),
            st: Default::default(),
            speed,
            reverse,
            keep_pitch,
            grains: Vec::new(),
            regions: Vec::new(),
            env: Vec::new(),
            noise: None,
        }
    }

    /// A speed zone: the sound reads its footage where the zone says (1x for
    /// 0.05 s, then a step to 2x), sample for sample.
    #[test]
    fn a_speed_zone_reads_the_right_footage() {
        use crate::app::ramp::{RampKey, SpeedMap};
        // Left channel = the frame number / 4 (a ramp the reading can be checked against).
        let n = 20_000usize;
        let d: Vec<i16> = (0..n).flat_map(|i| [(i / 4) as i16, 0]).collect();
        let mut src = source(d, 6000, 1.0, false, false);
        let keys = [RampKey { at: 0.05, speed: 1.0 }, RampKey { at: 0.05, speed: 2.0 }, RampKey { at: 1.0, speed: 2.0 }];
        src.ramp = Some(Arc::new(SpeedMap::new(&keys, 1.0, 0.0)));
        let mut tmp = vec![0i16; 8192];
        let mut out = vec![0f32; 2 * 4000];
        src.read_raw(0, &mut tmp, &mut out);
        let at = |i: usize| out[i * 2] * 32768.0 * 4.0;
        // 0.05 s = 2400 frames at 1x; frame 3000 plays footage 2400 + 600 * 2 = 3600.
        assert!((at(1000) - 1000.0).abs() <= 4.0, "{}", at(1000));
        assert!((at(3000) - 3600.0).abs() <= 4.0, "{}", at(3000));
        assert!((at(3999) - (2400.0 + 1599.0 * 2.0)).abs() <= 6.0, "{}", at(3999));
        // Read in two parts: the same.
        let mut part = vec![0f32; 2 * 1000];
        src.read_raw(3000, &mut tmp, &mut part);
        assert!((part[0] - out[3000 * 2]).abs() < 1e-6);
        // Keep pitch: grains follow the zone too (no panic, sound comes out).
        src.keep_pitch = true;
        src.read_raw(0, &mut tmp, &mut out);
        assert!(out.iter().any(|v| v.abs() > 0.01));
    }

    /// Noise reduction placed over part of a clip works there (and only
    /// there): a steady hiss drops inside the placement, stays outside it.
    #[test]
    fn placed_noise_reduction_works() {
        use crate::app::fxregion::{AudioRegion, FxRegion, RegionFx};
        let n = 4 * RATE as usize;
        let mut seed = 0x9E37_79B9u64;
        let d: Vec<i16> = (0..n * 2).map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed % 2001) as i32 - 1000) as i16
        }).collect();
        let mut src = source(d, n as i64, 1.0, false, false);
        let reg = FxRegion::new("nr", 2.0, 2.0, RegionFx::Audio(crate::app::audiofx::AudioFx { denoise: Some(1.0), ..Default::default() }));
        src.regions.push(AudioRegion::new(&reg).unwrap());
        let out = read(&mut src, n, 4800);
        let rms = |a: usize, b: usize| (out[a * 2..b * 2].iter().map(|v| v * v).sum::<f32>() / ((b - a) * 2) as f32).sqrt();
        let r = RATE as usize;
        let (outside, inside) = (rms(r / 2, r + r / 2), rms(r * 5 / 2, r * 7 / 2));
        assert!(inside < outside * 0.4, "hiss inside the placement {inside} vs outside {outside}");
        assert!((outside - 0.0176).abs() < 0.002, "untouched outside: {outside}");
    }

    fn read(src: &mut Source, n: usize, block: usize) -> Vec<f32> {
        let mut out = vec![0f32; n * 2];
        let mut tmp = vec![0i16; block * 2];
        for (b, chunk) in out.chunks_mut(block * 2).enumerate() {
            src.read_fx((b * block) as i64, &mut tmp, chunk);
        }
        out
    }

    /// Tone frequency from the left channel's upward zero crossings (the ends left out).
    fn freq(x: &[f32]) -> f64 {
        let l: Vec<f32> = x.chunks(2).map(|c| c[0]).collect();
        let (a, b) = (2000, l.len() - 2000);
        let ups = (a..b).filter(|&i| l[i - 1] < 0.0 && l[i] >= 0.0).count();
        ups as f64 * RATE as f64 / (b - a) as f64
    }

    fn tone(hz: f64, frames: usize) -> Vec<i16> {
        (0..frames)
            .flat_map(|i| {
                let v = ((std::f64::consts::TAU * hz * i as f64 / RATE as f64).sin() * 12000.0) as i16;
                [v, v]
            })
            .collect()
    }

    #[test]
    fn reversed_sound_plays_the_footage_end_first() {
        let d: Vec<i16> = (0..20_000).flat_map(|i| [i as i16, i as i16]).collect();
        let mut s = source(d, 20_000, 1.0, true, false);
        let out = read(&mut s, 20_000, 480);
        assert_eq!((out[0] * 32768.0).round(), 19_999.0);
        assert_eq!((out[2 * 19_999] * 32768.0).round(), 0.0);
        assert!(out.chunks(2).collect::<Vec<_>>().windows(2).all(|w| w[1][0] < w[0][0]), "steadily down");
    }

    #[test]
    fn keep_pitch_keeps_the_tone_at_other_speeds() {
        // 2 s of 440 Hz, played at 2x (1 s) and 0.5x (first 1 s of footage over 2 s).
        let d = tone(440.0, 96_000);
        let tape = read(&mut source(d.clone(), 48_000, 2.0, false, false), 48_000, 480);
        let kept = read(&mut source(d.clone(), 48_000, 2.0, false, true), 48_000, 480);
        let slow = read(&mut source(d.clone(), 96_000, 0.5, false, true), 96_000, 480);
        let back = read(&mut source(d.clone(), 48_000, 2.0, true, true), 48_000, 480);
        for (name, x, want) in [("tape", &tape, 880.0), ("kept 2x", &kept, 440.0), ("kept 0.5x", &slow, 440.0), ("kept reversed", &back, 440.0)] {
            let f = freq(x);
            assert!((f - want).abs() < want * 0.03, "{name}: {f:.1} Hz, want {want}");
        }
        // Level stays (no gaps or cancelling between grains).
        let peak = kept[4000..90_000].iter().fold(0f32, |m, v| m.max(v.abs()));
        let low = kept[4000..90_000].chunks(96).map(|c| c.iter().fold(0f32, |m, v| m.max(v.abs()))).fold(1f32, f32::min);
        assert!(peak < 0.40 && low > 0.30, "peak {peak}, lowest {low}");
        // Read in other block sizes: the same sound (playing and exporting match).
        let big = read(&mut source(d, 48_000, 2.0, false, true), 48_000, 4800);
        let diff = kept.iter().zip(&big).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(diff < 1e-6, "differs by {diff}");
    }
}
