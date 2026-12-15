//! Quiet times: where nobody on a Voice track is talking.
//!
//! The audio comes from Tiephoid's own decoding (the same samples playback
//! uses; nothing extra is read from disk): each voice clip is band-limited
//! to speech (200-3800 Hz), measured in 20 ms frames, and compared with its
//! own noise floor. The levels are kept, so changing the settings re-marks
//! the areas at once (live preview) without listening again.
//!
//! Found areas become closed flags (cut on playback / export); nothing is
//! cut for good until Confirm (or Finish).

use super::editor::areas::{merge, Area, MarkKind};
use super::editor::{Editor, TrackKind};
use crate::gfx::{rgb, with_alpha, Rect};
use crate::media::audio::Pcm;
use crate::ui::{id, id_n, Ui};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

pub const FRAME_SECS: f64 = 0.02;
const BRIDGE_SECS: f64 = 0.25;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuietSettings {
    /// Talking is louder than this (and 8 dB over the clip's own noise floor).
    pub threshold_db: f32,
    /// Kept next to talking (seconds), so words aren't clipped.
    pub keep_around: f64,
    /// Sounds shorter than this aren't talking (clicks, bumps).
    pub min_speech: f64,
    /// Quiet stretches shorter than this stay.
    pub min_quiet: f64,
}

impl Default for QuietSettings {
    fn default() -> Self {
        PROFILES[0].1
    }
}

/// Built-in profiles; anything else is "Custom".
pub const PROFILES: [(&str, QuietSettings); 4] = [
    ("Balanced", QuietSettings { threshold_db: -42.0, keep_around: 0.6, min_speech: 0.25, min_quiet: 1.0 }),
    ("Tight", QuietSettings { threshold_db: -40.0, keep_around: 0.3, min_speech: 0.2, min_quiet: 0.6 }),
    ("Relaxed", QuietSettings { threshold_db: -45.0, keep_around: 1.0, min_speech: 0.3, min_quiet: 2.0 }),
    ("Noisy room", QuietSettings { threshold_db: -36.0, keep_around: 0.6, min_speech: 0.35, min_quiet: 1.0 }),
];

/// The profile these settings match, if any.
pub fn profile_of(s: &QuietSettings) -> Option<usize> {
    PROFILES.iter().position(|(_, p)| p == s)
}

// ---------------------------------------------------------------------------
// Your own profiles (saved presets): quiet-profiles.txt in the settings folder,
// one per line: name|talking above dB|keep around s|shortest talking s|shortest quiet s

fn user_file() -> Option<std::path::PathBuf> {
    super::prefs::config_dir().map(|d| d.join("quiet-profiles.txt"))
}

/// Your saved profiles, in the order saved (read at most once a second; a
/// save or delete reads them again).
pub fn user_profiles() -> Vec<(String, QuietSettings)> {
    let mut c = USER_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = c.as_ref() {
        if t.elapsed().as_secs_f32() < 1.0 && !cfg!(test) {
            return v.clone();
        }
    }
    let v = read_user();
    *c = Some((std::time::Instant::now(), v.clone()));
    v
}

type UserCache = Option<(std::time::Instant, Vec<(String, QuietSettings)>)>;
static USER_CACHE: std::sync::Mutex<UserCache> = std::sync::Mutex::new(None);

fn read_user() -> Vec<(String, QuietSettings)> {
    let Some(text) = user_file().and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
    text.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('|').collect();
            if p.len() != 5 || p[0].trim().is_empty() {
                return None;
            }
            let f = |i: usize| p[i].trim().parse::<f64>().ok().filter(|v| v.is_finite());
            Some((p[0].trim().to_string(), QuietSettings { threshold_db: f(1)?.clamp(-90.0, 0.0) as f32, keep_around: f(2)?.clamp(0.0, 10.0), min_speech: f(3)?.clamp(0.0, 10.0), min_quiet: f(4)?.clamp(0.0, 60.0) }))
        })
        .collect()
}

fn write_user(v: &[(String, QuietSettings)]) -> Result<(), String> {
    let f = user_file().ok_or("no settings folder")?;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let text: String = v.iter().map(|(n, s)| format!("{}|{}|{}|{}|{}\n", n.replace(['|', '\n'], " "), s.threshold_db, s.keep_around, s.min_speech, s.min_quiet)).collect();
    crate::app::safe_write::write_atomic(f, text).map_err(|e| e.to_string())?;
    *USER_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

/// Saves `s` as your profile `name` (replacing one of that name).
pub fn save_profile(name: &str, s: QuietSettings) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the preset a name".into());
    }
    if PROFILES.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Err("That's the name of a built-in profile: pick another".into());
    }
    let mut v = user_profiles();
    v.retain(|(n, _)| !n.eq_ignore_ascii_case(name));
    v.push((name.to_string(), s));
    write_user(&v)
}

/// Deletes your profile `name`.
pub fn delete_profile(name: &str) -> Result<(), String> {
    let mut v = user_profiles();
    v.retain(|(n, _)| n != name);
    write_user(&v)
}

/// "Add transitions to the cuts": every closed flag plays (and exports) with a
/// transition where it joins; Confirm / Finish makes them real.
#[derive(Clone, Debug, PartialEq)]
pub struct SmoothCuts {
    /// Auto transitions at all.
    pub enabled: bool,
    /// Transition id, or "*" = a random favourite (none: Cross dissolve).
    pub kind: String,
    pub dur: f64,
    /// Sound with each: "" none, "*" a random favourite sound, or a file name.
    pub sound: String,
    pub sound_db: f32,
    /// Per source (transitions::AUTO_SOURCES): transition, sound, its level.
    pub src: [AutoSrc; 9],
}

/// One kind of cut's auto transition settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoSrc {
    pub tr: bool,
    pub snd: bool,
    pub db: f32,
}

impl Default for SmoothCuts {
    fn default() -> Self {
        let src = std::array::from_fn(|i| {
            let d = super::transitions::AUTO_SOURCES[i];
            AutoSrc { tr: d.3, snd: d.4, db: d.5 }
        });
        SmoothCuts { enabled: false, kind: "*".into(), dur: 0.5, sound: "*".into(), sound_db: -6.0, src }
    }
}

impl SmoothCuts {
    /// The settings as text (saved with the project): "tr,snd,dB" per source, ";" between.
    pub fn src_text(&self) -> String {
        self.src.iter().map(|s| format!("{},{},{}", s.tr as u8, s.snd as u8, s.db)).collect::<Vec<_>>().join(";")
    }
    pub fn set_src_text(&mut self, t: &str) {
        for (s, part) in self.src.iter_mut().zip(t.split(';')) {
            let v: Vec<&str> = part.split(',').collect();
            if v.len() == 3 {
                s.tr = v[0] == "1";
                s.snd = v[1] == "1";
                s.db = v[2].parse().unwrap_or(s.db).clamp(-40.0, 6.0);
            }
        }
    }
}

/// One voice clip's speech levels (dB per 20 ms frame) and where it sits.
#[derive(Clone, Debug)]
pub struct ClipLevels {
    /// Timeline start (seconds).
    pub start: f64,
    pub levels: Vec<f32>,
}

/// A voice clip to listen to.
struct VoiceClip {
    pcm: Arc<Pcm>,
    start: f64,
    src_in: f64,
    dur: f64,
    /// Clip speed (levels come out per 20 ms of timeline either way).
    speed: f64,
    /// Played backwards: the levels turn round to the timeline's order.
    reverse: bool,
    /// The clip's speed zone, if it has one: each 20 ms of timeline reads the
    /// footage the zone plays there.
    map: Option<super::ramp::SpeedMap>,
}

/// The speech levels of any sound clip from what was measured when its file was read (nothing is
/// decoded; where only the waveform was kept, its peaks stand in). None: not read yet.
pub fn clip_levels(ed: &Editor, c: &super::editor::Clip) -> Option<ClipLevels> {
    let pcm = ed.audio.pcm(c.media, c.stream)?;
    let dur = c.dur;
    let v = VoiceClip { pcm, start: c.start, src_in: c.in_point, dur, speed: c.mean_speed(), reverse: c.reverse, map: c.has_ramp().then(|| c.speed_map()) };
    if v.speed > 0.0 && v.pcm.speech.is_empty() {
        let per = v.pcm.rate.max(1) as f64 / crate::media::audio::PEAK_BLOCK as f64;
        let at = |t: f64| ((v.src_in + t * v.speed) * per) as usize;
        let level = |k: usize| {
            let (a, b) = (at(k as f64 * FRAME_SECS), at((k + 1) as f64 * FRAME_SECS));
            let p = v.pcm.peaks.get(a..(b + 1).min(v.pcm.peaks.len())).and_then(|p| p.iter().max()).copied().unwrap_or(0);
            (20.0 * (p as f32 / 255.0 + 1e-6).log10() - 9.0).max(-120.0) // (a peak stands well above the mean)
        };
        let mut levels: Vec<f32> = (0..(dur / FRAME_SECS).ceil() as usize).map(level).collect();
        if v.reverse {
            levels.reverse();
        }
        return Some(ClipLevels { start: c.start, levels });
    }
    Some(ClipLevels { start: c.start, levels: levels_of(&v, &AtomicBool::new(false)) })
}

/// Speech levels of one clip: mono, 200-3800 Hz, dB per 20 ms.
fn levels_of(c: &VoiceClip, cancel: &AtomicBool) -> Vec<f32> {
    let rate = c.pcm.rate.max(1);
    if c.speed <= 0.0 {
        // A freeze frame is silent.
        return vec![-120.0; (c.dur / FRAME_SECS).ceil() as usize];
    }
    if !c.pcm.speech.is_empty() {
        return levels_kept(c);
    }
    if let Some(m) = &c.map {
        return levels_zoned(c, m, cancel);
    }
    // Source samples per 20 ms of timeline, over the footage the clip shows.
    let frame = ((rate as f64 * FRAME_SECS * c.speed) as usize).max(1);
    let first = (c.src_in * rate as f64).round() as i64;
    let total = (c.dur * c.speed * rate as f64).round().max(0.0) as usize;
    let mut hp = super::audiofx::Biquad::new(true, 200.0, rate as f32);
    let mut lp = super::audiofx::Biquad::new(false, 3800.0, rate as f32);
    let block = frame * 250; // 5 s at a time
    let mut buf = vec![0i16; block * 2];
    let mut out = Vec::with_capacity(total / frame + 1);
    let (mut acc, mut n) = (0f64, 0usize);
    let mut done = 0usize;
    while done < total {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let k = block.min(total - done);
        c.pcm.read(first + done as i64, &mut buf[..k * 2]);
        for i in 0..k {
            let m = (buf[i * 2] as f32 + buf[i * 2 + 1] as f32) * (0.5 / 32768.0);
            let v = lp.run(hp.run(m)) as f64;
            acc += v * v;
            n += 1;
            if n == frame {
                out.push((10.0 * (acc / n as f64 + 1e-18).log10()) as f32);
                acc = 0.0;
                n = 0;
            }
        }
        done += k;
    }
    if n > 0 {
        out.push((10.0 * (acc / n as f64 + 1e-18).log10()) as f32);
    }
    if c.reverse {
        out.reverse();
    }
    out
}

/// `levels_of` from the levels the sound's overview found (no decoding: the
/// footage of each 20 ms of timeline, its 10 ms levels averaged by energy).
fn levels_kept(c: &VoiceClip) -> Vec<f32> {
    use crate::media::audio::{speech_db, SPEECH_BLOCK};
    let energy: Vec<f64> = (0..=255u8).map(|v| 10f64.powf(speech_db(v) as f64 / 10.0)).collect();
    let sp = &c.pcm.speech;
    let bs = SPEECH_BLOCK as i64;
    let level = |a: i64, b: i64| -> f32 {
        let b = b.max(a + 1);
        let (mut e, mut x) = (0f64, a);
        while x < b {
            let blk = x.div_euclid(bs);
            let end = ((blk + 1) * bs).min(b);
            let ms = usize::try_from(blk).ok().and_then(|i| sp.get(i)).map_or(1e-18, |v| energy[*v as usize]);
            e += ms * (end - x) as f64;
            x = end;
        }
        (10.0 * (e / (b - a) as f64 + 1e-18).log10()) as f32
    };
    let rate = c.pcm.rate.max(1) as f64;
    let mut out = if let Some(m) = &c.map {
        let frames = (c.dur / FRAME_SECS).ceil() as usize;
        let mut a = (m.src_at(0.0) * rate).round() as i64;
        (0..frames)
            .map(|k| {
                let b = (m.src_at(((k + 1) as f64 * FRAME_SECS).min(c.dur)) * rate).round() as i64;
                let l = level(a, a + (b - a).max(1));
                a = b;
                l
            })
            .collect()
    } else {
        // Source samples per 20 ms of timeline, over the footage the clip shows.
        let frame = ((rate * FRAME_SECS * c.speed) as i64).max(1);
        let first = (c.src_in * rate).round() as i64;
        let total = (c.dur * c.speed * rate).round().max(0.0) as i64;
        (0..(total + frame - 1) / frame).map(|k| level(first + k * frame, (first + (k + 1) * frame).min(first + total))).collect::<Vec<f32>>()
    };
    if c.reverse {
        out.reverse();
    }
    out
}

/// `levels_of` for a clip with a speed zone: each 20 ms of timeline over the
/// footage the zone plays in it.
fn levels_zoned(c: &VoiceClip, m: &super::ramp::SpeedMap, cancel: &AtomicBool) -> Vec<f32> {
    let rate = c.pcm.rate.max(1) as f64;
    let mut hp = super::audiofx::Biquad::new(true, 200.0, rate as f32);
    let mut lp = super::audiofx::Biquad::new(false, 3800.0, rate as f32);
    let frames = (c.dur / FRAME_SECS).ceil() as usize;
    let mut out = Vec::with_capacity(frames);
    let mut buf = Vec::new();
    let mut a = (m.src_at(0.0) * rate).round() as i64;
    for k in 0..frames {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let b = (m.src_at(((k + 1) as f64 * FRAME_SECS).min(c.dur)) * rate).round() as i64;
        let n = (b - a).max(1) as usize;
        buf.resize(n * 2, 0);
        c.pcm.read(a, &mut buf);
        let mut acc = 0f64;
        for i in 0..n {
            let v = lp.run(hp.run((buf[i * 2] as f32 + buf[i * 2 + 1] as f32) * (0.5 / 32768.0))) as f64;
            acc += v * v;
        }
        out.push((10.0 * (acc / n as f64 + 1e-18).log10()) as f32);
        a = b;
    }
    out
}

/// Talking stretches (seconds from the clip start) in one clip's levels.
pub fn talking(levels: &[f32], s: &QuietSettings) -> Vec<(f64, f64)> {
    if levels.is_empty() {
        return Vec::new();
    }
    // Noise floor: the quietest tenth of the clip.
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[sorted.len() / 10];
    let threshold = s.threshold_db.max(floor + 8.0);
    let mut runs = Vec::new();
    let mut start: Option<usize> = None;
    for (i, l) in levels.iter().enumerate() {
        match (*l > threshold, start) {
            (true, None) => start = Some(i),
            (false, Some(a)) => {
                runs.push((a as f64 * FRAME_SECS, i as f64 * FRAME_SECS));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(a) = start {
        runs.push((a as f64 * FRAME_SECS, levels.len() as f64 * FRAME_SECS));
    }
    // Bridge little dips inside words, then drop sounds too short to be talking.
    merge(runs, BRIDGE_SECS).into_iter().filter(|(a, b)| b - a >= s.min_speech).collect()
}

/// Quiet stretches over [0, duration] given when anyone is talking: the gaps,
/// minus `keep_around` next to talking, at least `min_quiet` long (the very
/// start may be shorter). All closed (to remove).
pub fn quiet_spans(talking: &[(f64, f64)], duration: f64, s: &QuietSettings) -> Vec<Area> {
    let mut out = Vec::new();
    let mut prev_end: Option<f64> = None;
    let mut push = |a: f64, b: f64| {
        let shortest = if a <= 0.0 { super::editor::areas::MIN_SPAN } else { s.min_quiet };
        if b - a >= shortest {
            out.push(Area { id: 0, start: a, end: b, remove: true, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        }
    };
    for &(a, b) in talking {
        let from = prev_end.map_or(0.0, |e| e + s.keep_around);
        push(from, (a - s.keep_around).max(0.0));
        prev_end = Some(prev_end.map_or(b, |e: f64| e.max(b)));
    }
    let from = prev_end.map_or(0.0, |e| e + s.keep_around);
    push(from, duration);
    out
}

/// Length of the made-up example (seconds).
pub const EXAMPLE_SECS: f64 = 12.0;
/// When the example's chair creak and soft voice happen (seconds).
const CREAK: (f64, f64) = (3.86, 3.98);
const SOFT: (f64, f64) = (5.2, 5.9);

/// A made-up 12 s recording as levels (dB per 20 ms): sentences with a short
/// and a long pause, a chair creak, a soft-spoken phrase and room noise. Only
/// for the preview of what the settings do; real audio is measured.
pub fn example_levels() -> Vec<f32> {
    let n = (EXAMPLE_SECS / FRAME_SECS) as usize;
    let hash = |i: usize| ((i as u32).wrapping_mul(2_654_435_761) >> 16) as f32 / 65536.0;
    let talk = [(0.4, 2.6), (3.0, 3.6), (6.3, 7.6), (10.4, 11.8)];
    (0..n)
        .map(|i| {
            let t = i as f64 * FRAME_SECS;
            let within = |r: &[(f64, f64)]| r.iter().any(|(a, b)| t >= *a && t < *b);
            if within(&talk) {
                // Syllables: loud and soft about five times a second, dips between words.
                let syl = (t * 31.4).sin().abs() as f32;
                if syl < 0.15 {
                    -40.0 + 6.0 * hash(i)
                } else {
                    -26.0 + 12.0 * syl + 3.0 * hash(i + 7)
                }
            } else if t >= CREAK.0 && t < CREAK.1 {
                -30.0
            } else if t >= SOFT.0 && t < SOFT.1 {
                -45.0 + 3.0 * hash(i + 3)
            } else {
                -58.0 + 4.0 * hash(i)
            }
        })
        .collect()
}

/// Draws what the settings would find in the example: the levels (talking in
/// green), the level talking must pass, and a strip of what happens
/// (talking, kept around it, marked to cut, pauses left). Returns its height.
pub fn draw_example(ui: &mut Ui, r: Rect, st: &QuietSettings) -> i32 {
    let th = ui.th;
    let s = ui.s();
    let levels = example_levels();
    let talk = talking(&levels, st);
    let cut = quiet_spans(&talk, EXAMPLE_SECS, st);
    let mut sorted = levels.clone();
    sorted.sort_by(f32::total_cmp);
    let thr = st.threshold_db.max(sorted[sorted.len() / 10] + 8.0);
    let (green, keep, red, line) = (rgb(80, 210, 110), rgb(40, 110, 60), rgb(225, 75, 70), rgb(250, 210, 90));
    let text_h = ui.m.text_h();
    ui.text_left(Rect::new(r.x, r.y, r.w, text_h + 2 * s), "Example: what these settings find", th.text_dim);
    let graph = Rect::new(r.x, r.y + text_h + 4 * s, r.w, 56 * s);
    let lane = Rect::new(r.x, graph.bottom() + 3 * s, r.w, 10 * s);
    ui.c.fill_rect(graph, th.panel_alt);
    let x_of = |t: f64| graph.x + ((t.clamp(0.0, EXAMPLE_SECS) / EXAMPLE_SECS) * graph.w as f64) as i32;
    let y_of = |db: f32| graph.bottom() - (((db + 64.0) / 60.0).clamp(0.0, 1.0) * graph.h as f32) as i32;
    let span = |a: f64, b: f64, row: Rect| Rect::new(x_of(a), row.y, (x_of(b) - x_of(a)).max(1), row.h);
    for q in &cut {
        ui.c.fill_rect(span(q.start, q.end, graph), with_alpha(red, 45));
    }
    let inside = |t: f64| talk.iter().any(|(a, b)| t >= *a && t < *b);
    for (i, l) in levels.iter().enumerate() {
        let t = i as f64 * FRAME_SECS;
        let y = y_of(*l);
        let bar = span(t, t + FRAME_SECS, Rect::new(0, y, 0, graph.bottom() - y));
        ui.c.fill_rect(bar, if inside(t) { green } else { with_alpha(th.text_faint, 160) });
    }
    let ty = y_of(thr);
    for x in (graph.x..graph.right()).step_by((4 * s).max(1) as usize) {
        ui.c.fill_rect(Rect::new(x, ty, 2 * s, s.max(1)), line);
    }
    ui.c.fill_rect(lane, with_alpha(th.text_faint, 90));
    for (a, b) in &talk {
        ui.c.fill_rect(span(a - st.keep_around, b + st.keep_around, lane), keep);
    }
    for (a, b) in &talk {
        ui.c.fill_rect(span(*a, *b, lane), green);
    }
    for q in &cut {
        ui.c.fill_rect(span(q.start, q.end, lane), red);
    }
    ui.c.push_clip(Rect::new(r.x, r.y, r.w, 400 * s));
    if r.w > 260 * s {
        let tag = |ui: &mut Ui, t: f64, dy: i32, text: &str| {
            let w = ui.measure(text) + 6 * s;
            let x = (x_of(t) - w / 2).clamp(graph.x, (graph.right() - w).max(graph.x));
            let tr = Rect::new(x, graph.y + dy, w, text_h + 2 * s);
            ui.c.fill_round_rect(tr, 2 * s, with_alpha(0, 160));
            ui.text_center(tr, text, rgb(235, 235, 235));
        };
        tag(ui, CREAK.0, 2 * s, if inside(CREAK.0 + 0.04) { "creak counts" } else { "creak ignored" });
        tag(ui, SOFT.0 + 0.35, text_h + 6 * s, if inside(SOFT.0 + 0.35) { "soft voice heard" } else { "soft voice missed" });
    }
    // Legend, wrapping in a narrow panel.
    let mut x = r.x;
    let mut y = lane.bottom() + 4 * s;
    for (col, text) in [(line, "talking is louder than"), (green, "talking"), (keep, "kept around words"), (red, "marked to cut"), (with_alpha(th.text_faint, 90), "pause left alone")] {
        let w = 12 * s + ui.measure(text) + 10 * s;
        if x + w > r.right() && x > r.x {
            x = r.x;
            y += text_h + 4 * s;
        }
        ui.c.fill_rect(Rect::new(x, y + text_h / 2 - 3 * s, 8 * s, 6 * s), col);
        ui.text_left(Rect::new(x + 12 * s, y, w, text_h + 2 * s), text, th.text_faint);
        x += w;
    }
    ui.c.pop_clip();
    y + text_h + 4 * s - r.y
}

/// Quiet areas for the whole edit from the measured clips.
pub fn spans_from(levels: &[ClipLevels], duration: f64, s: &QuietSettings) -> Vec<Area> {
    let talk: Vec<(f64, f64)> = levels.iter().flat_map(|c| talking(&c.levels, s).into_iter().map(move |(a, b)| (c.start + a, c.start + b))).collect();
    quiet_spans(&merge(talk, 0.0), duration, s)
}

/// Listening in the background.
pub struct QuietJob {
    pub done: Arc<AtomicU32>,
    pub total: u32,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Vec<ClipLevels>>,
    pub sig: u64,
}

impl Drop for QuietJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl QuietJob {
    pub fn poll(&self) -> Option<Vec<ClipLevels>> {
        self.rx.try_recv().ok()
    }
}

/// Quiet-times state kept with the editor.
#[derive(Default)]
pub struct QuietState {
    pub settings: QuietSettings,
    pub job: Option<QuietJob>,
    /// Levels of the last listen and the voice clips they came from.
    pub levels: Option<(u64, Vec<ClipLevels>)>,
    /// Settings changed while a slider is held: re-mark when it's let go.
    pub pending: bool,
    /// The listen running is for ducking music under the voices (not quiet
    /// areas): Some(None) every music track, Some(Some(t)) only track t.
    pub duck_after: Option<Option<usize>>,
}

/// Music lowered under the voices: talking closer together than this is one
/// stretch (the music doesn't pump between sentences), and the zone starts
/// this much before the talking and ends this much after.
pub const DUCK_BRIDGE: f64 = 1.2;
pub const DUCK_LEAD: f64 = 0.25;
pub const DUCK_TAIL: f64 = 0.45;

/// The zones to lower the music in, from when anyone is talking.
pub fn duck_spans(talk: &[(f64, f64)]) -> Vec<(f64, f64)> {
    merge(talk.to_vec(), DUCK_BRIDGE).into_iter().map(|(a, b)| ((a - DUCK_LEAD).max(0.0), b + DUCK_TAIL)).collect()
}

impl Editor {
    /// The tracks quiet detection listens to: Voice tracks (all audio tracks
    /// when none is marked Voice). Second: whether any was marked.
    pub fn voice_tracks(&self) -> (Vec<usize>, bool) {
        let audio = |t: &&super::editor::Track| t.kind == TrackKind::Audio && t.enabled;
        let voice: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| audio(t) && t.voice).map(|(i, _)| i).collect();
        if !voice.is_empty() {
            return (voice, true);
        }
        // Tracks marked CC talk too (either flag is enough).
        let cc: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| audio(t) && t.cc).map(|(i, _)| i).collect();
        if !cc.is_empty() {
            return (cc, true);
        }
        (self.tracks.iter().enumerate().filter(|(_, t)| audio(t)).map(|(i, _)| i).collect(), false)
    }

    /// Fingerprint of the voice clips (changes when a speaker's clips change).
    pub fn voice_sig(&self) -> u64 {
        self.voice_sig_of(&self.clips)
    }

    /// The same fingerprint of other clips (e.g. as they were before an edit).
    pub fn voice_sig_of(&self, clips: &[super::editor::Clip]) -> u64 {
        let (tracks, _) = self.voice_tracks();
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for c in clips.iter().filter(|c| tracks.contains(&c.track)) {
            let zone = c.ramp.iter().flat_map(|k| [k.at.to_bits(), k.speed.to_bits()]);
            for v in [c.media, c.stream as u64, c.track as u64, c.start.to_bits(), c.in_point.to_bits(), c.dur.to_bits(), c.speed.to_bits(), c.reverse as u64].into_iter().chain(zone) {
                h ^= v;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        h
    }

    /// Start listening to the voice clips. Err: why it can't start.
    pub fn start_quiet(&mut self) -> Result<String, String> {
        if self.quiet.job.is_some() {
            return Err("Already listening".into());
        }
        let (tracks, marked) = self.voice_tracks();
        let clips: Vec<&super::editor::Clip> = self.clips.iter().filter(|c| c.kind == TrackKind::Audio && tracks.contains(&c.track)).collect();
        if clips.is_empty() {
            return Err("No audio to listen to: put the recording on an audio channel (and turn on Voice for the channels with people talking).".into());
        }
        let mut voice = Vec::new();
        for c in clips {
            match self.audio.pcm(c.media, c.stream) {
                Some(pcm) => voice.push(VoiceClip { pcm, start: c.start, src_in: c.in_point, dur: c.dur, speed: c.mean_speed(), reverse: c.reverse, map: c.has_ramp().then(|| c.speed_map()) }),
                None => return Err("The audio is still being read - try again in a moment.".into()),
            }
        }
        let done = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let total = voice.len() as u32;
        let (d, c) = (done.clone(), cancel.clone());
        std::thread::spawn(move || {
            let mut out = Vec::new();
            for v in &voice {
                if c.load(Ordering::Relaxed) {
                    return;
                }
                out.push(ClipLevels { start: v.start, levels: levels_of(v, &c) });
                d.fetch_add(1, Ordering::Relaxed);
            }
            let _ = tx.send(out);
        });
        self.quiet.job = Some(QuietJob { done, total, cancel, rx, sig: self.voice_sig() });
        Ok(if marked { "Listening for quiet times...".into() } else { "No channel is marked Voice: listening to every audio channel...".into() })
    }

    /// A finished listen: mark the areas (or duck, when that's what it was
    /// for). Some(message) when one finished.
    pub fn poll_quiet(&mut self) -> Option<String> {
        let levels = self.quiet.job.as_ref()?.poll()?;
        let sig = self.quiet.job.take().map(|j| j.sig).unwrap_or(0);
        self.quiet.levels = Some((sig, levels));
        if let Some(only) = self.quiet.duck_after.take() {
            return Some(self.duck_under_voices_on(only));
        }
        Some(self.remark_quiet())
    }

    /// Lower the music under the voices: on every audio track that isn't a
    /// Voice track, a volume zone (at the volume-zone level) wherever someone
    /// on a Voice track talks. Uses the last listen when it still matches the
    /// voice clips, else listens first (then ducks). Zones already on a track
    /// stay; new ones aren't put over them. One undo step.
    pub fn duck_under_voices(&mut self) -> String {
        self.duck_under_voices_on(None)
    }

    /// As `duck_under_voices`, on track `only` alone when given (the track
    /// menu's button: the track it was opened on, no other).
    pub fn duck_under_voices_on(&mut self, only: Option<usize>) -> String {
        let (voices, marked) = self.voice_tracks();
        if !marked {
            return "Mark the channels with people talking as Voice first (right-click a channel's name), so Tiephoid knows which is the music".into();
        }
        let music: Vec<usize> = self.tracks.iter().enumerate().filter(|(i, t)| t.kind == TrackKind::Audio && t.enabled && !voices.contains(i) && only.is_none_or(|o| o == *i)).map(|(i, _)| i).collect();
        if music.is_empty() && only.is_some() {
            return "This channel can't be lowered under the voices: it is a Voice channel, muted, or not an audio channel".into();
        }
        if music.is_empty() {
            return "No other audio channel to lower: put the music on an audio channel that isn't marked Voice".into();
        }
        if !self.quiet_levels_current() {
            self.quiet.duck_after = Some(only);
            return match self.start_quiet() {
                Ok(_) => "Listening to the voices first, then the music is lowered under them...".into(),
                Err(e) => {
                    self.quiet.duck_after = None;
                    e
                }
            };
        }
        let Some((_, levels)) = &self.quiet.levels else { return String::new() };
        let talk: Vec<(f64, f64)> = levels.iter().flat_map(|c| talking(&c.levels, &self.quiet.settings).into_iter().map(move |(a, b)| (c.start + a, c.start + b))).collect();
        let spans = duck_spans(&talk);
        let db = self.zone_db;
        let mut adds: Vec<(usize, f64, f64)> = Vec::new();
        for &t in &music {
            for &(a, b) in &spans {
                if !self.tracks[t].ducks.iter().any(|d| d.start < b && a < d.end) {
                    adds.push((t, a, b));
                }
            }
        }
        if adds.is_empty() {
            return if spans.is_empty() { "Nobody is talking on the Voice channels".into() } else { "The music is already lowered there".into() };
        }
        self.areas_edit("Lower the music under the voices");
        for &(t, a, b) in &adds {
            self.push_duck_pub(t, a, b, db);
        }
        format!("Lowered {} channel(s) by {db:.0} dB in {} place(s) where someone talks (volume zones: drag or delete any; one undo removes them all)", music.len(), spans.len())
    }

    /// Mark the quiet areas again from the measured levels (after a listen or
    /// a settings change).
    pub fn remark_quiet(&mut self) -> String {
        let Some((_, levels)) = &self.quiet.levels else { return String::new() };
        let spans = spans_from(levels, self.content_end(), &self.quiet.settings);
        let (n, secs) = self.set_quiet_result(spans);
        if n == 0 {
            "No quiet stretches found.".into()
        } else {
            format!("{n} quiet area(s) found, {} marked to remove. Nothing is cut until Confirm (Quiet times) or Finish.", fmt_secs(secs))
        }
    }

    /// The measured levels still match the voice clips.
    pub fn quiet_levels_current(&self) -> bool {
        self.quiet.levels.as_ref().is_some_and(|(sig, _)| *sig == self.voice_sig())
    }
}

/// "1 min 05 s" / "4.2 s".
pub fn fmt_secs(s: f64) -> String {
    if s >= 60.0 {
        format!("{} min {:02.0} s", (s / 60.0).floor(), s % 60.0)
    } else {
        format!("{s:.1} s")
    }
}

// ---------------------------------------------------------------------------
// The Quiet times window (stays open beside the timeline; it doesn't block it)

pub struct QuietWindow {
    pub rect: Rect,
    /// Height the content needed last frame (the window fits it).
    content_h: i32,
    /// The content's height changed when last drawn (its window is resized).
    pub resized: bool,
    scroll: i32,
    grab: Option<(i32, i32)>,
    /// Where the window was moved to (offset from the default place).
    offset: (i32, i32),
    /// Stays open when clicked off.
    /// 0 closes when you click elsewhere, 1 stays open, 2 stays in front of every window.
    pub pin: u8,
    /// Drawn in its own popup window (filling it) instead of over the panels.
    pub detached: bool,
}

pub enum QuietUi {
    None,
    Close,
    /// The settings or smooth cuts changed (save them in Preferences).
    Changed,
    OpenPrefs,
    Notify(String),
    /// Listen to a sound at a level (dB).
    PlaySoundDb(String, f32),
}

impl QuietWindow {
    pub fn new() -> Self {
        QuietWindow { rect: Rect::default(), content_h: 0, resized: false, scroll: 0, grab: None, offset: (0, 0), pin: 0, detached: false }
    }

    /// Its size as a popup window (width, height) at UI scale `s` (row height
    /// `rh`, `n_quiet` areas), and the strip that drags it.
    pub fn popup_size(&self, s: i32, rh: i32, n_quiet: usize) -> (i32, i32, (i32, i32, i32, i32)) {
        let w = 470 * s;
        let list_rows = n_quiet.clamp(1, 7) as i32;
        let guess = 36 * s + rh * 9 + 4 * 8 * s + if n_quiet > 0 { (list_rows + 2) * rh + rh * 4 + 30 * s } else { 0 };
        let h = if self.content_h > 0 { self.content_h } else { guess };
        (w, h, (0, 0, w - 170 * s, 30 * s))
    }

    pub fn draw(&mut self, ui: &mut Ui, ed: &mut Editor) -> QuietUi {
        // While a dropdown is open, only its list takes clicks.
        let was_blocked = ui.blocked;
        if ed.quiet_dd.is_some() {
            ui.blocked = true;
        }
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let full = ui.c.bounds();
        let mut res = QuietUi::None;
        let (n_quiet, n_closed, closed_secs) = ed.quiet_counts();
        let list_rows = n_quiet.clamp(1, 7) as i32;
        let w = (470 * s).min(full.w - 20 * s);
        let guess = 36 * s + rh * 9 + 4 * 8 * s + if n_quiet > 0 { (list_rows + 2) * rh + rh * 4 + 30 * s } else { 0 };
        let h = if self.content_h > 0 { self.content_h } else { guess }.min(full.h - 20 * s);
        let x = (full.right() - w - 30 * s + self.offset.0).clamp(full.x, full.right() - w);
        let y = (full.y + 80 * s + self.offset.1).clamp(full.y, full.bottom() - h);
        let b = if self.detached { full } else { Rect::new(x, y, w, h) };
        self.rect = if self.detached { Rect::default() } else { b };
        ui.popup_box_r(b, if self.detached { 0 } else { 8 * s }, !self.detached);
        ui.c.push_clip(b);
        // Title bar: drag to move; x closes (the flags stay).
        let title = Rect::new(b.x, b.y, b.w, 30 * s);
        let close_r = Rect::new(title.right() - 28 * s, title.y + 4 * s, 22 * s, 22 * s);
        let pin_x = super::timeline_popups::pin_chip3(ui, id("quiet-pin"), title, close_r.x, &mut self.pin);
        let tb = ui.behave(id("quiet-title"), Rect::new(title.x, title.y, pin_x - title.x - 4 * s, title.h));
        if tb.held && !self.detached {
            let g = *self.grab.get_or_insert((ui.inp.mx - self.offset.0, ui.inp.my - self.offset.1));
            self.offset = (ui.inp.mx - g.0, ui.inp.my - g.1);
        } else {
            self.grab = None;
        }
        ui.c.text(b.x + 14 * s, b.y + 9 * s, "Quiet times", s, th.text);
        if ui.button(id("quiet-x"), close_r, "x") {
            res = QuietUi::Close;
        }
        let pad = 14 * s;
        let inner = Rect::new(b.x + pad, title.bottom(), b.w - 2 * pad, b.bottom() - title.bottom() - pad);
        let mut y = inner.y;
        let line = |ui: &mut Ui, y: &mut i32, t: &str, col: u32| {
            ui.text_left(Rect::new(inner.x, *y, inner.w, rh), t, col);
            *y += rh;
        };
        y += ui.text_wrap(
            Rect::new(inner.x, y, inner.w, 0),
            "Marks where nobody on a Voice channel is talking. Nothing is cut until Confirm: closed flags are left out when playing, so watch it through first. Click a flag's strip on the timeline to keep it.",
            th.text_dim,
        );
        y += 4 * s;

        // Profile chips and the settings (changing them re-marks at once).
        let mut changed = false;
        let cur = profile_of(&ed.quiet.settings);
        let mine = user_profiles();
        let cur_mine = mine.iter().position(|(_, p)| *p == ed.quiet.settings);
        {
            let mut labels: Vec<String> = PROFILES.iter().map(|(n, _)| (*n).to_string()).collect();
            for (name, _) in &mine {
                labels.push(name.clone());
            }
            if cur.is_none() && cur_mine.is_none() {
                labels.push("Custom".into());
            }
            let refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
            let sel = cur.or_else(|| cur_mine.map(|i| i + PROFILES.len())).unwrap_or(refs.len() - 1);
            let face = if cur.is_none() && cur_mine.is_none() { Some("Custom") } else { None };
            ui.text_right(Rect::new(inner.x, y, 70 * s, rh), "Profile", th.text_dim);
            let sw = crate::ui::form::select_w(ui, refs.get(sel).copied().unwrap_or("Custom"), (inner.w - 78 * s).min(200 * s));
            // Built-in + user presets only in the open list (drop trailing Custom).
            let n_pick = PROFILES.len() + mine.len();
            let pick_refs: Vec<&str> = refs.iter().copied().take(n_pick).collect();
            if let Some(i) = crate::ui::form::select_face(ui, id("quiet-prof"), Rect::new(inner.x + 78 * s, y, sw, rh), face, &pick_refs, &[], sel.min(n_pick.saturating_sub(1)), &[]) {
                if i < PROFILES.len() {
                    ed.quiet.settings = PROFILES[i].1;
                    changed = true;
                } else if let Some((_, p)) = mine.get(i - PROFILES.len()) {
                    ed.quiet.settings = *p;
                    changed = true;
                }
            }
        }
        y += rh + 6 * s;
        let qs = &mut ed.quiet.settings;
        let rows: [(&str, f32, f32, f32, &str); 4] = [
            ("Talking above", qs.threshold_db, -60.0, -20.0, "dB"),
            ("Keep around talk", qs.keep_around as f32, 0.0, 2.0, "s"),
            ("Shortest talking", qs.min_speech as f32, 0.05, 1.0, "s"),
            ("Shortest quiet", qs.min_quiet as f32, 0.3, 5.0, "s"),
        ];
        let lw = 130 * s;
        let vw = 60 * s;
        let mut held_any = false;
        for (i, (label, v, lo, hi, unit)) in rows.into_iter().enumerate() {
            ui.text_left(Rect::new(inner.x, y, lw, rh), label, th.text);
            let sr = Rect::new(inner.x + lw, y, inner.w - lw - vw, rh);
            let mut f = (v - lo) / (hi - lo);
            if ui.slider(id_n("quiet-set", i), sr, &mut f) {
                let step = if unit == "dB" { 1.0 } else { 0.05 };
                let nv = ((lo + f * (hi - lo)) / step).round() * step;
                match i {
                    0 => qs.threshold_db = nv,
                    1 => qs.keep_around = nv as f64,
                    2 => qs.min_speech = nv as f64,
                    _ => qs.min_quiet = nv as f64,
                }
                changed = true;
            }
            held_any |= ui.st.active == id_n("quiet-set", i);
            let shown = if unit == "dB" { format!("{v:.0} dB") } else { format!("{v:.2} s") };
            ui.text_right(Rect::new(sr.right(), y, vw, rh), &shown, th.text_dim);
            y += rh + 2 * s;
        }
        if changed {
            res = QuietUi::Changed;
            ed.quiet.pending = true;
        }
        // Re-mark from the measured levels once the slider is let go (one undo step).
        if ed.quiet.pending && !held_any {
            ed.quiet.pending = false;
            if ed.quiet_levels_current() {
                let m = ed.remark_quiet();
                if !m.is_empty() {
                    res = QuietUi::Notify(m);
                }
            }
        }
        y += 4 * s;

        // Find / progress.
        let bw = 170 * s;
        let running = ed.quiet.job.as_ref().map(|j| (j.done.load(Ordering::Relaxed), j.total));
        match running {
            Some((d, t)) => {
                let bar = Rect::new(inner.x, y, inner.w - 90 * s, rh);
                ui.progress_bar(bar, d as f32 / t.max(1) as f32, false);
                ui.text_center(bar, &format!("Listening... {d}/{t} clips"), th.text);
                if ui.button(id("quiet-cancel"), Rect::new(bar.right() + 8 * s, y, 82 * s, rh), "Cancel") {
                    ed.quiet.job = None;
                }
            }
            None => {
                let label = if n_quiet == 0 { "Find quiet times" } else { "Find again" };
                let r = Rect::new(inner.x, y, bw, rh);
                let go = if n_quiet == 0 { ui.accent_button(id("quiet-find"), r, label) } else { ui.button(id("quiet-find"), r, label) };
                if go {
                    res = QuietUi::Notify(match ed.start_quiet() {
                        Ok(m) | Err(m) => m,
                    });
                }
                if ui.button(id("quiet-prefs"), Rect::new(r.right() + 8 * s, y, 110 * s, rh), "Preferences") {
                    res = QuietUi::OpenPrefs;
                }
                if !ed.quiet_levels_current() && ed.quiet.levels.is_some() {
                    ui.text_left(Rect::new(r.right() + 126 * s, y, inner.right() - r.right() - 126 * s, rh), "clips changed", th.caution_text);
                }
            }
        }
        y += rh + 8 * s;

        if n_quiet > 0 {
            ui.c.hline(inner.x, inner.right(), y, 1, th.border);
            y += 6 * s;
            let total = ed.content_end();
            let after = (total - ed.cut_ranges().iter().map(|(a, b)| b - a).sum::<f64>()).max(0.0);
            line(ui, &mut y, &format!("{n_quiet} quiet area(s): {n_closed} to remove ({}), {} kept", fmt_secs(closed_secs), n_quiet - n_closed), th.text);
            line(ui, &mut y, &format!("Plays {} (was {})", ed.timecode(after), ed.timecode(total)), th.text_faint);
            // The list: click a time to jump there; the button switches remove / keep.
            let idx: Vec<usize> = (0..ed.areas.len()).filter(|i| ed.areas[*i].kind == MarkKind::Quiet).collect();
            let list = Rect::new(inner.x, y, inner.w, list_rows * rh);
            ui.c.fill_rect(list, th.panel_alt);
            let list = ui.vscroll(id("quiet-bar"), list, &mut self.scroll, idx.len() as i32 * rh, rh * 2);
            ui.c.push_clip(list);
            let mut toggle = None;
            for (row, &i) in idx.iter().enumerate() {
                let ry = list.y + row as i32 * rh - self.scroll;
                if ry + rh < list.y || ry > list.bottom() {
                    continue;
                }
                let q = ed.areas[i].clone();
                let rr = Rect::new(list.x, ry, list.w, rh);
                let tbw = 84 * s;
                let pbw = 56 * s;
                let tr = Rect::new(rr.right() - tbw - 4 * s, ry + s, tbw, rh - 2 * s);
                let pr = Rect::new(tr.x - pbw - 4 * s, ry + s, pbw, rh - 2 * s);
                let text_r = Rect::new(rr.x + 6 * s, ry, pr.x - rr.x - 10 * s, rh);
                let tb = ui.behave(id_n("quiet-row", i), text_r);
                if tb.hovered {
                    ui.c.fill_rect(rr, th.tab_hover);
                }
                let t = format!("{} - {}   {:.1} s", ed.timecode(q.start), ed.timecode(q.end), q.end - q.start);
                ui.text_left(text_r, &t, if tb.hovered { th.accent_hover } else { th.text });
                if tb.clicked {
                    ed.program.playing = false;
                    ed.program.position = q.start;
                }
                // Play across it: from 2 s before, with the flag as it is.
                if ui.button(id_n("quiet-play", i), pr, "Play") {
                    ed.program.position = (q.start - 2.0).max(0.0);
                    ed.program.playing = true;
                }
                let (label, col) = if q.remove { ("remove", th.mark_quiet) } else { ("keep", th.tag_voice) };
                let bb = ui.behave(id_n("quiet-tog", i), tr);
                ui.c.fill_round_rect(tr, 3 * s, if bb.hovered { th.button_hover } else { th.button });
                ui.c.stroke_rect(tr, 1, col);
                ui.text_center(tr, label, col);
                if bb.clicked {
                    toggle = Some(i);
                }
            }
            ui.c.pop_clip();
            if let Some(i) = toggle {
                ed.toggle_area(i);
            }
            y = list.bottom() + 6 * s;
            // Bulk switches.
            let mut bx = inner.x;
            for (k, label) in ["Close all", "Open all", "Clear markers"].into_iter().enumerate() {
                let w = ui.measure(label) + 20 * s;
                if ui.button(id_n("quiet-bulk", k), Rect::new(bx, y, w, rh), label) {
                    let quiet = |q: &Area| q.kind == MarkKind::Quiet;
                    ed.areas_edit(match k {
                        0 => "Close all quiet flags",
                        1 => "Open all quiet flags",
                        _ => "Clear quiet markers",
                    });
                    match k {
                        0 => ed.areas.iter_mut().filter(|q| quiet(q)).for_each(|q| q.remove = true),
                        1 => ed.areas.iter_mut().filter(|q| quiet(q)).for_each(|q| q.remove = false),
                        _ => ed.areas.retain(|q| !quiet(q)),
                    }
                }
                bx += w + 6 * s;
            }
            y += rh + 8 * s;

            // Transitions on these cuts: Auto transitions' Quiet times setting (shown while playing).
            let before = ed.smooth.clone();
            let qi = super::transitions::src::QUIET;
            let sc = &mut ed.smooth;
            let mut on = sc.enabled && sc.src[qi].tr;
            let cbr = Rect::new(inner.x, y, inner.w, rh);
            if ui.checkbox(id("quiet-smooth"), cbr, "Add transitions to the cuts", &mut on) {
                sc.src[qi].tr = on;
                if on {
                    sc.enabled = true;
                }
            }
            ui.tip(cbr, "Auto transitions for quiet-time cuts (the rest of Auto transitions is in the Transitions panel)");
            y += rh + 2 * s;
            if sc.enabled && sc.src[qi].tr {
                // Dropdowns: every transition / sound, favourites on top.
                let kind_label = if sc.kind == "*" { "Random favourite".to_string() } else { super::transitions::info(&sc.kind).map_or(sc.kind.clone(), |k| k.label.to_string()) };
                let snd_label = match sc.sound.as_str() {
                    "" => "No sound".to_string(),
                    "*" => "Random favourite sound".to_string(),
                    n => n.rsplit_once('.').map_or(n, |(a, _)| a).to_string(),
                };
                for (k, label, value) in [(0u8, "Transition", kind_label), (1, "Sound", snd_label)] {
                    ui.text_left(Rect::new(inner.x, y, lw, rh), label, th.text);
                    let br = Rect::new(inner.x + lw, y, inner.w - lw, rh);
                    if ui.button(id_n("quiet-dd", k as usize), br, &format!("{value}  v")) {
                        ed.quiet_dd = Some((k, br.x, br.bottom()));
                    }
                    ui.tip(br, if k == 0 { "Every transition; your favourites (the star in the Transitions panel) are on top" } else { "Every transition sound; your favourites are on top" });
                    y += rh + 2 * s;
                }
                // How loud transition sounds are (new ones start here), with a listen button.
                ui.text_left(Rect::new(inner.x, y, lw, rh), "Sound level", th.text);
                let lb = Rect::new(inner.right() - 60 * s, y, 60 * s, rh);
                let sr = Rect::new(inner.x + lw, y, inner.w - lw - vw - 66 * s, rh);
                let mut f = (ed.smooth.src[qi].db + 30.0) / 36.0;
                if ui.slider(id("quiet-snd-db"), sr, &mut f) {
                    ed.smooth.src[qi].db = (f * 36.0 - 30.0).round();
                    ed.smooth.src[qi].snd = true;
                }
                ui.text_right(Rect::new(sr.right(), y, vw, rh), &format!("{:+.0} dB", ed.smooth.src[qi].db), th.text_dim);
                ui.tip(sr, "How loud the sounds on quiet-time cuts play");
                let snd = match ed.smooth.sound.as_str() {
                    "" | "*" => ed.fav_fx.iter().find_map(|f| f.strip_prefix("snd:").map(|s| s.to_string())),
                    n => Some(n.to_string()),
                };
                if ui.button(id("quiet-snd-listen"), lb, "Listen") {
                    if let Some(n) = snd {
                        res = QuietUi::PlaySoundDb(n, ed.smooth.src[qi].db);
                    }
                }
                y += rh + 2 * s;
                let sc = &mut ed.smooth;
                ui.text_left(Rect::new(inner.x, y, lw, rh), "Length", th.text);
                let sr = Rect::new(inner.x + lw, y, inner.w - lw - vw, rh);
                let mut f = ((sc.dur - 0.2) / 1.8) as f32;
                if ui.slider(id("quiet-tr-len"), sr, &mut f) {
                    sc.dur = ((0.2 + f as f64 * 1.8) * 20.0).round() / 20.0;
                }
                ui.text_right(Rect::new(sr.right(), y, vw, rh), &format!("{:.2} s", sc.dur), th.text_dim);
                y += rh + 2 * s;
            }
            if ed.smooth != before {
                res = QuietUi::Changed;
            }
            y += 6 * s;
            let label = format!("Confirm quiet removal ({n_closed})");
            let cw = ui.measure(&label) + 28 * s;
            if n_closed > 0 && running.is_none() {
                if ui.accent_button(id("quiet-confirm"), Rect::new(inner.x, y, cw, rh), &label) {
                    let f = ed.confirm_quiet();
                    let tr = if f.transitions > 0 { format!(", {} transition(s) on the cuts", f.transitions) } else { String::new() };
                    let kept = if f.dismissed > 0 { format!("; {} kept one(s) cleared", f.dismissed) } else { String::new() };
                    res = QuietUi::Notify(format!("Removed {} quiet area(s), {} shorter{tr}{kept}. Ctrl+Z to undo.", f.cuts, fmt_secs(f.secs)));
                }
            } else {
                let r = Rect::new(inner.x, y, cw, rh);
                ui.c.fill_round_rect(r, 3 * s, with_alpha(th.button, 120));
                ui.text_center(r, &label, th.text_faint);
            }
            y += rh;
        }
        let h = y - b.y + pad;
        self.resized = h != self.content_h;
        self.content_h = h;
        ui.c.pop_clip();
        // An open dropdown, over everything in the window.
        ui.blocked = was_blocked;
        if let Some((k, ax, ay)) = ed.quiet_dd {
            let (rows, ids) = if k == 0 {
                let (all, favs) = super::timeline_popups::transition_choices(ed);
                let top = vec![("*".to_string(), if favs.is_empty() { "Random favourite (none starred: cross dissolve)".to_string() } else { "Random favourite".to_string() })];
                super::timeline_popups::fav_first_list(&top, &favs, &all, &ed.smooth.kind, "All transitions")
            } else {
                let (all, favs) = super::timeline_popups::sound_choices(ed);
                let top = vec![(String::new(), "No sound".to_string()), ("*".to_string(), "Random favourite sound".to_string())];
                super::timeline_popups::fav_first_list(&top, &favs, &all, &ed.smooth.sound, "All sounds")
            };
            let (picked, close) = super::timeline_popups::menu_list(ui, &format!("quiet-dd-list-{k}"), ax, ay, &rows);
            if let Some(id) = picked.and_then(|i| ids.get(i).cloned().flatten()) {
                if k == 0 {
                    ed.smooth.kind = id;
                } else {
                    ed.smooth.sound = id.clone();
                    if !id.is_empty() && id != "*" {
                        res = QuietUi::PlaySoundDb(id, ed.smooth.sound_db);
                    }
                }
                if !matches!(res, QuietUi::PlaySoundDb(..)) {
                    res = QuietUi::Changed;
                }
                ed.quiet_dd = None;
            } else if close {
                ed.quiet_dd = None;
            }
        }
        for (k, _) in &ui.inp.keys {
            if *k == crate::platform::Key::Escape && ui.hover(b) {
                res = QuietUi::Close;
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Your own Quiet times presets: saved, read back, replaced by name,
    /// built-in names refused, deleted.
    #[test]
    fn user_presets_save_and_delete() {
        let mine = QuietSettings { threshold_db: -38.0, keep_around: 0.45, min_speech: 0.3, min_quiet: 1.5 };
        let _ = delete_profile("Podcast desk");
        save_profile("Podcast desk", mine).unwrap();
        assert!(user_profiles().iter().any(|(n, p)| n == "Podcast desk" && *p == mine));
        let other = QuietSettings { threshold_db: -50.0, ..mine };
        save_profile("podcast desk", other).unwrap();
        let v = user_profiles();
        assert_eq!(v.iter().filter(|(n, _)| n.eq_ignore_ascii_case("podcast desk")).count(), 1, "same name replaces");
        assert!(save_profile("Tight", mine).is_err() && save_profile("  ", mine).is_err());
        delete_profile("podcast desk").unwrap();
        assert!(!user_profiles().iter().any(|(n, _)| n.eq_ignore_ascii_case("podcast desk")));
    }

    /// The example behaves as its picture says: the creak is ignored and the
    /// soft voice missed with the first profile, the long pause is cut, and a
    /// lower threshold hears the soft voice.
    #[test]
    fn example_shows_what_the_settings_do() {
        let lv = example_levels();
        let st = PROFILES[0].1;
        let talk = talking(&lv, &st);
        let at = |t: f64| talk.iter().any(|(a, b)| t >= *a && t < *b);
        assert!(!at(3.9), "creak ignored");
        assert!(!at(5.5), "soft voice missed at {} dB", st.threshold_db);
        let cut = quiet_spans(&talk, EXAMPLE_SECS, &st);
        assert!(cut.iter().any(|q| q.start > 7.6 && q.end < 10.4), "the long pause is cut: {cut:?}");
        let low = QuietSettings { threshold_db: -50.0, ..st };
        assert!(talking(&lv, &low).iter().any(|(a, b)| 5.5 >= *a && 5.5 < *b), "a lower threshold hears the soft voice");
    }

    #[test]
    fn spans_keep_a_buffer_and_skip_short_gaps() {
        let s = QuietSettings { keep_around: 0.5, min_quiet: 1.0, ..Default::default() };
        let talk = [(2.0, 4.0), (4.8, 6.0), (10.0, 12.0)];
        let q = quiet_spans(&talk, 15.0, &s);
        let spans: Vec<(f64, f64)> = q.iter().map(|q| (q.start, q.end)).collect();
        assert_eq!(spans, vec![(0.0, 1.5), (6.5, 9.5), (12.5, 15.0)]);
        assert!(q.iter().all(|q| q.remove));
        assert_eq!(quiet_spans(&[], 8.0, &s).len(), 1);
    }

    #[test]
    fn the_very_start_can_be_quiet_however_short() {
        let s = QuietSettings { keep_around: 0.1, min_quiet: 1.0, ..Default::default() };
        let q = quiet_spans(&[(0.7, 3.0), (3.6, 9.0)], 9.0, &s);
        assert_eq!(q.len(), 1, "{q:?}");
        assert!(q[0].start == 0.0 && (q[0].end - 0.6).abs() < 1e-9, "{q:?}");
    }

    #[test]
    fn short_sounds_are_not_talking() {
        let s = QuietSettings::default();
        let mut lv = vec![-70.0f32; 200];
        for l in &mut lv[20..25] {
            *l = -20.0; // click: 0.1 s
        }
        for l in &mut lv[100..115] {
            *l = -25.0;
        }
        for l in &mut lv[120..130] {
            *l = -25.0; // after a 0.1 s dip
        }
        let t = talking(&lv, &s);
        assert_eq!(t.len(), 1, "{t:?}");
        assert!((t[0].0 - 2.0).abs() < 1e-9 && (t[0].1 - 2.6).abs() < 1e-9, "{t:?}");
    }

    /// The levels kept with the sound's overview give what decoding the clip
    /// again and measuring it gives (the same talking found, to a frame), at
    /// any speed, in a speed zone and played backwards.
    #[test]
    fn kept_levels_match_listening_again() {
        // 6 s: talking-like bursts of tones and noise with pauses.
        let mut d = Vec::new();
        let mut rng = 7u64;
        for i in 0..6 * 48000 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let t = i as f32 / 48000.0;
            let on = (t * 1.7).sin() > -0.2;
            let noise = ((rng >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 300.0;
            let v = if on { (t * std::f32::consts::TAU * (300.0 + 200.0 * (t * 0.9).sin())).sin() * 6000.0 + noise } else { noise * 0.05 };
            d.push(v as i16);
            d.push((v * 0.8) as i16);
        }
        let kept = Arc::new(Pcm::from_samples(48000, d.clone()));
        let mut again = Pcm::from_samples(48000, d);
        again.speech.clear();
        let again = Arc::new(again);
        use super::super::ramp::{RampKey, SpeedMap};
        let keys = [RampKey { at: 1.0, speed: 1.0 }, RampKey { at: 1.0, speed: 1.8 }, RampKey { at: 5.0, speed: 0.6 }];
        let m = SpeedMap::new(&keys, 1.0, 0.0);
        for (src_in, dur, speed, reverse, map) in [(0.0, 6.0, 1.0, false, None), (0.37, 3.0, 1.5, false, None), (1.2, 4.0, 0.75, true, None), (0.0, m.tau_at(5.5), 1.0, false, Some(m))] {
            let clip = |pcm: &Arc<Pcm>| VoiceClip { pcm: pcm.clone(), start: 0.0, src_in, dur, speed, reverse, map: map.clone() };
            let (a, b) = (levels_of(&clip(&kept), &AtomicBool::new(false)), levels_of(&clip(&again), &AtomicBool::new(false)));
            assert_eq!(a.len(), b.len(), "speed {speed}");
            // Away from the start of a sound (where a 10 ms level spreads over
            // the 20 ms frame it falls in): within 3 dB (fast footage in a
            // fade, a frame over parts of four levels), mostly far closer.
            let steady = |i: usize| b[i.saturating_sub(1)..(i + 2).min(b.len())].iter().all(|v| (v - b[i]).abs() < 6.0);
            let worst = (0..a.len()).filter(|&i| b[i] > -90.0 && steady(i)).map(|i| (a[i] - b[i]).abs()).fold(0f32, f32::max);
            assert!(worst < 3.0, "speed {speed}: {worst} dB apart");
            // And the same talking found (to a frame).
            let s = QuietSettings::default();
            let (ta, tb) = (talking(&a, &s), talking(&b, &s));
            assert_eq!(ta.len(), tb.len(), "speed {speed}: {ta:?} / {tb:?}");
            assert!(ta.iter().zip(&tb).all(|(x, y)| (x.0 - y.0).abs() <= FRAME_SECS + 1e-9 && (x.1 - y.1).abs() <= FRAME_SECS + 1e-9), "speed {speed}: {ta:?} / {tb:?}");
        }
    }

    /// TIEPHOID_QUIET_BENCH=<media>: listening for quiet times in its first
    /// sound stream (TIEPHOID_QUIET_SECS long, default 1200) by decoding it
    /// again (as before) and from the kept levels.
    #[test]
    fn quiet_bench() {
        let Ok(f) = std::env::var("TIEPHOID_QUIET_BENCH") else { return };
        let secs: f64 = std::env::var("TIEPHOID_QUIET_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(1200.0);
        let path = std::path::Path::new(&f);
        let info = crate::media::probe(path).unwrap();
        let s = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Audio).unwrap().index;
        let t = std::time::Instant::now();
        let mut pcm = crate::media::audio::decode_stream(path, s, 48000, &std::sync::atomic::AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        println!("sound opened in {:?}", t.elapsed());
        let clip = |pcm: &Arc<Pcm>| VoiceClip { pcm: pcm.clone(), start: 0.0, src_in: 0.0, dur: secs.min(pcm.duration()), speed: 1.0, reverse: false, map: None };
        let speech = std::mem::take(&mut pcm.speech);
        let mut pcm = Arc::new(pcm);
        let t = std::time::Instant::now();
        let old = levels_of(&clip(&pcm), &AtomicBool::new(false));
        println!("decoding again: {:?} for {secs} s", t.elapsed());
        Arc::get_mut(&mut pcm).unwrap().speech = speech;
        let t = std::time::Instant::now();
        let new = levels_of(&clip(&pcm), &AtomicBool::new(false));
        println!("kept levels: {:?}", t.elapsed());
        let st = QuietSettings::default();
        println!("talking stretches: {} / {}", talking(&old, &st).len(), talking(&new, &st).len());
    }

    #[test]
    fn levels_from_real_samples() {
        // 48 kHz stereo: 1 s of a 440 Hz tone, 2 s of silence, 1 s of tone.
        let mut d = Vec::new();
        for i in 0..4 * 48000 {
            let on = !(48000..3 * 48000).contains(&i);
            let v = if on { ((i as f32 * std::f32::consts::TAU * 440.0 / 48000.0).sin() * 8000.0) as i16 } else { 0 };
            d.push(v);
            d.push(v);
        }
        let pcm = Arc::new(Pcm::from_samples(48000, d));
        let c = VoiceClip { pcm, start: 10.0, src_in: 0.0, dur: 4.0, speed: 1.0, reverse: false, map: None };
        let lv = levels_of(&c, &AtomicBool::new(false));
        assert_eq!(lv.len(), 200);
        let set = QuietSettings { min_quiet: 0.5, ..Default::default() };
        let spans = spans_from(&[ClipLevels { start: 10.0, levels: lv }], 14.0, &set);
        let v: Vec<(f64, f64)> = spans.iter().map(|q| (q.start, q.end)).collect();
        // Before the clip (0-10 s minus 0.6 s) and the 2 s pause minus 0.6 s each side.
        assert_eq!(v.len(), 2, "{v:?}");
        assert!((v[1].0 - 11.6).abs() < 0.05 && (v[1].1 - 12.4).abs() < 0.05, "{v:?}");
        // Through a speed zone at 1x: the same levels. At 2x from 0.5 s of
        // footage on: the pause (1-3 s of footage) is 0.75-1.75 s of timeline.
        use super::super::ramp::{RampKey, SpeedMap};
        let with = |dur: f64, map: Option<SpeedMap>| VoiceClip { pcm: c.pcm.clone(), start: 10.0, src_in: 0.0, dur, speed: 1.0, reverse: false, map };
        let flat = with(4.0, Some(SpeedMap::new(&[], 1.0, 0.0)));
        let lz = levels_of(&flat, &AtomicBool::new(false));
        assert_eq!(lz.len(), 200);
        assert!(lz.iter().zip(&levels_of(&with(4.0, None), &AtomicBool::new(false))).all(|(a, b)| (a - b).abs() < 0.5));
        let keys = [RampKey { at: 0.5, speed: 1.0 }, RampKey { at: 0.5, speed: 2.0 }, RampKey { at: 4.0, speed: 2.0 }];
        let m = SpeedMap::new(&keys, 1.0, 0.0);
        let fast = with(m.tau_at(4.0), Some(m));
        let lf = levels_of(&fast, &AtomicBool::new(false));
        assert_eq!(lf.len(), 113, "2.25 s of timeline");
        assert!(lf[45] < -60.0 && lf[30] > -40.0 && lf[95] > -40.0, "{:?}", &lf[30..100]);
    }
}

#[cfg(test)]
mod duck_tests {
    use super::*;

    /// Talking from 2-4 s and 4.6-6 s (one stretch: the gap is short) and
    /// 10-11 s: the music track gets two zones, the voice track none; a
    /// second run adds nothing; one undo removes them.
    #[test]
    fn music_goes_down_where_people_talk() {
        let mut ed = Editor::default();
        let audio: Vec<usize> = ed.tracks.iter().enumerate().filter(|(_, t)| t.kind == TrackKind::Audio).map(|(i, _)| i).collect();
        let (voice, music) = (audio[0], audio[1]);
        assert!(ed.duck_under_voices().contains("Voice"), "asks for Voice tracks first");
        ed.tracks[voice].voice = true;
        let mut levels = vec![-80.0f32; (12.0 / FRAME_SECS) as usize];
        for (a, b) in [(2.0, 4.0), (4.6, 6.0), (10.0, 11.0)] {
            for l in &mut levels[(a / FRAME_SECS) as usize..(b / FRAME_SECS) as usize] {
                *l = -20.0;
            }
        }
        ed.quiet.levels = Some((ed.voice_sig(), vec![ClipLevels { start: 0.0, levels }]));
        let msg = ed.duck_under_voices();
        assert!(msg.starts_with("Lowered"), "{msg}");
        let d = &ed.tracks[music].ducks;
        assert_eq!(d.len(), 2, "{d:?}");
        assert!(d[0].start < 2.0 && d[0].end > 6.0 && d[1].start < 10.0 && d[1].end > 11.0);
        assert!(ed.tracks[voice].ducks.is_empty());
        assert!(ed.duck_under_voices().contains("already"));
        ed.undo();
        assert!(ed.tracks[music].ducks.is_empty());
    }

    /// From a track's menu only that track is lowered, not the other music tracks.
    #[test]
    fn a_track_menu_lowers_only_its_own_track() {
        let mut ed = Editor::default();
        let mut audio: Vec<usize> = ed.tracks.iter().enumerate().filter(|(_, t)| t.kind == TrackKind::Audio).map(|(i, _)| i).collect();
        while audio.len() < 3 {
            ed.tracks.push(ed.tracks[audio[0]].clone());
            ed.tracks.last_mut().unwrap().ducks.clear();
            audio.push(ed.tracks.len() - 1);
        }
        let (voice, music, other) = (audio[0], audio[1], audio[2]);
        ed.tracks[voice].voice = true;
        let mut levels = vec![-80.0f32; (12.0 / FRAME_SECS) as usize];
        for l in &mut levels[(2.0 / FRAME_SECS) as usize..(4.0 / FRAME_SECS) as usize] {
            *l = -20.0;
        }
        ed.quiet.levels = Some((ed.voice_sig(), vec![ClipLevels { start: 0.0, levels }]));
        assert!(ed.duck_under_voices_on(Some(voice)).contains("can't"), "not the Voice track itself");
        let msg = ed.duck_under_voices_on(Some(music));
        assert!(msg.starts_with("Lowered 1 "), "{msg}");
        assert_eq!(ed.tracks[music].ducks.len(), 1);
        assert!(ed.tracks[other].ducks.is_empty(), "the other music track is left alone");
        assert!(ed.tracks[voice].ducks.is_empty());
    }
}
