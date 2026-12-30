// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Project files (`.tieproj`): Tiephoid's own plain-text format.
//!
//! One record per line: a record name, then tab-separated `key=value` fields
//! (values escape `\`, tab and newline). Unknown records and fields are
//! skipped, so older Tiephoid versions can open newer files and vice versa.
//!
//! ```text
//! tiephoid-project    version=1
//! sequence            fps=60  width=1920  height=1080  rate=48000
//! media               id=3  path=D:\clips\a.mkv  rel=clips\a.mkv  enabled=1,1,0
//! stream              media=3  index=0  kind=video  codec=AV1  width=1920 ...
//! track               name=A1  kind=audio  volume=1  pan=0 ...
//! clip                id=7  media=3  stream=1  track=2  start=0  in=0  dur=12.5 ...
//! marker              t=4.2  name=
//! view                zoom=20  scroll=0  position=3.5 ...
//! ```
//!
//! Media is referenced by path. On open, each file is probed again; a file
//! that moved is looked for next to the project (the relative path), and a
//! missing one is kept "offline" from the stream details saved here, so the
//! edit survives intact until the file is back.

use super::{Clip, Editor, Marker, MediaItem, Track, TrackKind};
use crate::media::{Codec, Container, MediaInfo, StreamInfo, StreamKind};
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

/// File extension of project files (without the dot).
pub const EXTENSION: &str = "tieproj";
const MAGIC: &str = "tiephoid-project";
const VERSION: u32 = 1;

/// What opening a project reported besides the editor itself.
#[derive(Debug, Default)]
pub struct LoadReport {
    /// Media files that could not be found (kept offline).
    pub missing: Vec<PathBuf>,
    /// Media files found at their path relative to the project instead.
    pub relinked: usize,
}

/// A transition as "kind:seconds", plus ":sound dB:sound file" when it has a sound.
fn tr_text(t: &crate::app::transitions::Transition) -> String {
    let mut kind = if t.align == 0 { t.kind.clone() } else { format!("{}@{}", t.kind, t.align) };
    // Put there by Auto transitions: "#source".
    if t.auto > 0 {
        kind = format!("{kind}#{}", t.auto);
    }
    match &t.sound {
        Some(n) => format!("{}:{}:{}:{}", kind, t.dur, t.sound_db, n),
        None => format!("{}:{}", kind, t.dur),
    }
}

fn parse_tr(s: &str) -> Option<crate::app::transitions::Transition> {
    let mut it = s.splitn(4, ':');
    let head = it.next()?;
    let (head, auto) = match head.split_once('#') {
        Some((h, a)) => (h, a.parse::<u8>().unwrap_or(0).min(9)),
        None => (head, 0),
    };
    let (k, align) = match head.split_once('@') {
        Some((k, a)) => (k, a.parse::<i8>().unwrap_or(0).clamp(-1, 1)),
        None => (head, 0),
    };
    let dur: f64 = it.next()?.parse().ok()?;
    let sound_db: f32 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let sound = it.next().filter(|n| !n.is_empty()).map(|n| n.to_string());
    (!k.is_empty() && dur > 0.0).then(|| crate::app::transitions::Transition { kind: k.to_string(), dur, sound, sound_db, align, auto })
}

/// Audio effects as "gain,fade in,fade out,high-pass,low-pass,gate,comp threshold,comp ratio,limiter" ("-" = off).
fn afx_text(a: &crate::app::audiofx::AudioFx) -> String {
    let o = |v: Option<f32>| v.map_or("-".to_string(), |v| v.to_string());
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        a.gain_db,
        a.fade_in,
        a.fade_out,
        o(a.highpass),
        o(a.lowpass),
        o(a.gate),
        o(a.comp.map(|c| c.0)),
        o(a.comp.map(|c| c.1)),
        o(a.limiter),
        a.fade_curve,
        a.space.map_or("-".to_string(), |(k, r)| format!("{k}:{r}")),
        o(a.denoise),
        o(a.deess),
        o(a.dehum),
        o(a.declick)
    )
}

fn parse_afx(s: &str) -> crate::app::audiofx::AudioFx {
    let v: Vec<&str> = s.split(',').collect();
    let f = |i: usize| v.get(i).and_then(|x| x.parse::<f32>().ok());
    crate::app::audiofx::AudioFx {
        gain_db: f(0).unwrap_or(0.0),
        fade_in: f(1).unwrap_or(0.0).max(0.0) as f64,
        fade_out: f(2).unwrap_or(0.0).max(0.0) as f64,
        highpass: f(3),
        lowpass: f(4),
        gate: f(5),
        comp: f(6).zip(f(7)),
        limiter: f(8),
        fade_curve: f(9).map_or(0, |c| (c as u8).min(3)),
        space: v.get(10).and_then(|x| x.split_once(':')).and_then(|(k, r)| Some((k.parse::<u8>().ok()?.min(crate::app::audiofx::SPACE.len() as u8 - 1), r.parse::<f32>().ok()?.clamp(0.0, 40.0)))),
        denoise: f(11).map(|d| d.clamp(0.0, 1.0)),
        deess: f(12).map(|t| t.clamp(-60.0, 0.0)),
        dehum: f(13).map(|h| if h > 55.0 { 60.0 } else { 50.0 }),
        declick: f(14).map(|d| d.clamp(0.0, 1.0)),
    }
}

/// A mask as its numbers: kind, centre, size, soft edge, invert, then the
/// path's point count and points.
fn mask_text(m: &crate::app::compose::Mask, sep: &str) -> String {
    let mut v = vec![(m.ellipse as u8).to_string(), m.cx.to_string(), m.cy.to_string(), m.w.to_string(), m.h.to_string(), m.feather.to_string(), (m.invert as u8).to_string(), m.n.to_string()];
    for p in m.points() {
        v.push(p.0.to_string());
        v.push(p.1.to_string());
    }
    // The second shape last: how, centre, size, ellipse.
    if m.second.0 != 0 {
        let (op, cx, cy, w, h, e) = m.second;
        v.extend([op.to_string(), cx.to_string(), cy.to_string(), w.to_string(), h.to_string(), (e as u8).to_string()]);
    }
    v.join(sep)
}

/// A mask back from its numbers (older files: the first seven only).
fn parse_mask(q: &[f32]) -> Option<crate::app::compose::Mask> {
    if q.len() < 7 {
        return None;
    }
    let mut m = crate::app::compose::Mask { ellipse: q[0] != 0.0, cx: q[1].clamp(-1.0, 2.0), cy: q[2].clamp(-1.0, 2.0), w: q[3].clamp(0.01, 3.0), h: q[4].clamp(0.01, 3.0), feather: q[5].clamp(0.0, 0.5), invert: q[6] != 0.0, ..crate::app::compose::Mask::new(false) };
    let n = q.get(7).map_or(0, |n| *n as usize);
    if (3..=8).contains(&n) && q.len() >= 8 + 2 * n {
        m.n = n as u8;
        for k in 0..n {
            m.pts[k] = (q[8 + 2 * k].clamp(-1.0, 2.0), q[9 + 2 * k].clamp(-1.0, 2.0));
        }
    }
    let at = 8 + if m.n >= 3 { 2 * m.n as usize } else { 0 };
    if let Some(s) = q.get(at..at + 6) {
        if (1.0..=3.0).contains(&s[0]) {
            m.second = (s[0] as u8, s[1].clamp(-1.0, 2.0), s[2].clamp(-1.0, 2.0), s[3].clamp(0.01, 3.0), s[4].clamp(0.01, 3.0), s[5] != 0.0);
        }
    }
    Some(m)
}

/// Placement as "x,y,scale,crop left,top,right,bottom,opacity".
/// Keyframes: "src:x:y:scale:opacity:cl:ct:cr:cb" then the ten picture
/// settings, ";" between keys (keys without settings take `look`).
fn parse_keys(s: &str, look: &crate::app::videofx::VideoFx) -> Vec<crate::app::compose::XfKey> {
    let mut v: Vec<crate::app::compose::XfKey> = s
        .split(';')
        .filter_map(|k| {
            // "...|mask": this key's mask after a bar.
            let (k, mask) = match k.split_once('|') {
                Some((a, m)) => {
                    let q: Vec<f32> = m.split(':').filter_map(|x| x.parse().ok()).collect();
                    (a, parse_mask(&q))
                }
                None => (k, None),
            };
            let p: Vec<f64> = k.split(':').filter_map(|x| x.parse().ok()).collect();
            let fx = if p.len() >= 22 + 16 {
                // The whole look, after the sound values.
                parse_vfx(&p[22..].iter().map(|v| v.to_string()).collect::<Vec<_>>().join(","))
            } else if p.len() >= 19 {
                let f = |i: usize| p[i] as f32;
                crate::app::videofx::VideoFx { brightness: f(9), contrast: f(10), saturation: f(11), blur: f(12), sharpen: f(13), warmth: f(14), tint: f(15), shadows: f(16), highlights: f(17), vibrance: f(18), ..Default::default() }
            } else {
                look.clone()
            };
            (p.len() >= 9 && p[0].is_finite()).then(|| crate::app::compose::XfKey {
                fx,
                mask,
                rot: p.get(19).map_or(0.0, |r| (*r as f32).clamp(-3600.0, 3600.0)),
                gain_db: p.get(20).map_or(0.0, |g| (*g as f32).clamp(-60.0, 24.0)),
                pan: p.get(21).map_or(0.0, |g| (*g as f32).clamp(-1.0, 1.0)),
                src: p[0],
                x: (p[1] as f32).clamp(-4.0, 4.0),
                y: (p[2] as f32).clamp(-4.0, 4.0),
                scale: (p[3] as f32).clamp(0.01, 8.0),
                opacity: (p[4] as f32).clamp(0.0, 1.0),
                crop: [p[5] as f32, p[6] as f32, p[7] as f32, p[8] as f32].map(|c| c.clamp(0.0, 0.5)),
            })
        })
        .collect();
    v.sort_by(|a, b| a.src.total_cmp(&b.src));
    v
}

fn parse_xf(s: &str) -> crate::app::compose::Transform {
    let v: Vec<f32> = s.split(',').map(|x| x.parse::<f32>().unwrap_or(f32::NAN)).collect();
    let g = |i: usize, def: f32, lo: f32, hi: f32| v.get(i).copied().filter(|x| x.is_finite()).map_or(def, |x| x.clamp(lo, hi));
    crate::app::compose::Transform {
        x: g(0, 0.0, -2.0, 2.0),
        y: g(1, 0.0, -2.0, 2.0),
        scale: g(2, 1.0, 0.01, 10.0),
        crop: [g(3, 0.0, 0.0, 0.5), g(4, 0.0, 0.0, 0.5), g(5, 0.0, 0.0, 0.5), g(6, 0.0, 0.0, 0.5)],
        opacity: g(7, 1.0, 0.0, 1.0),
        blend: g(8, 0.0, 0.0, 6.0) as u8,
        anim_in: g(9, 0.0, 0.0, 6.0) as u8,
        anim_out: g(10, 0.0, 0.0, 6.0) as u8,
        anim_dur: g(11, 0.5, 0.05, 10.0),
        key: None,
        rot: g(12, 0.0, -3600.0, 3600.0),
        shear: 0.0,
        mask: None,
    }
}

/// A chroma key from "dir_cb,dir_cr,tol,soft,spill".
fn parse_key(s: &str) -> Option<crate::app::compose::ChromaKey> {
    let v: Vec<f32> = s.split(',').filter_map(|x| x.parse::<f32>().ok()).filter(|x| x.is_finite()).collect();
    let [a, b, tol, soft, spill] = v[..] else { return None };
    let l = (a * a + b * b).sqrt();
    // Saved directions are unit length already (kept exactly as written).
    let l = if (l - 1.0).abs() < 1e-4 { 1.0 } else { l };
    (l > 1e-3).then(|| crate::app::compose::ChromaKey { dir: [a / l, b / l], tol: tol.clamp(0.0, 0.4), soft: soft.clamp(0.01, 0.3), spill: spill.clamp(0.0, 1.0) })
}

fn vfx_text(v: &crate::app::videofx::VideoFx) -> String {
    let (w, c) = (&v.wheels, &v.curve);
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        v.brightness, v.contrast, v.saturation, v.blur, v.sharpen, v.warmth, v.tint, v.shadows, v.highlights, v.vibrance, v.blacks, v.whites, v.pivot, v.lift, v.gamma, v.gain, w[0], w[1], w[2], w[3], w[4], w[5], c[0], c[1], c[2], c[3], c[4], v.lut_mix,
        v.qual[0], v.qual[1], v.qual[2], v.qual[3], v.qual[4], v.qual[5]
    ) + &v.mask.map_or(String::new(), |m| format!(",{}", mask_text(&m, ",")))
}

/// Video effects as "brightness,contrast,saturation,blur,sharpen".
fn parse_vfx(s: &str) -> crate::app::videofx::VideoFx {
    let v: Vec<f32> = s.split(',').map(|x| x.parse::<f32>().unwrap_or(f32::NAN)).collect();
    let d = crate::app::videofx::VideoFx::default();
    let g = |i: usize, def: f32, lo: f32, hi: f32| v.get(i).copied().filter(|x| x.is_finite()).map_or(def, |x| x.clamp(lo, hi));
    crate::app::videofx::VideoFx {
        brightness: g(0, d.brightness, -1.0, 1.0),
        contrast: g(1, d.contrast, 0.0, 2.0),
        saturation: g(2, d.saturation, 0.0, 2.0),
        blur: g(3, d.blur, 0.0, 100.0),
        sharpen: g(4, d.sharpen, 0.0, 2.0),
        warmth: g(5, 0.0, -1.0, 1.0),
        tint: g(6, 0.0, -1.0, 1.0),
        shadows: g(7, 0.0, -1.0, 1.0),
        highlights: g(8, 0.0, -1.0, 1.0),
        vibrance: g(9, 0.0, -1.0, 1.0),
        blacks: g(10, 0.0, -1.0, 1.0),
        whites: g(11, 0.0, -1.0, 1.0),
        pivot: g(12, 0.5, 0.2, 0.8),
        lift: g(13, 0.0, -0.5, 0.5),
        gamma: g(14, 1.0, 0.5, 2.0),
        gain: g(15, 1.0, 0.0, 2.0),
        wheels: std::array::from_fn(|k| g(16 + k, 0.0, -1.0, 1.0)),
        curve: std::array::from_fn(|k| g(22 + k, crate::app::videofx::CURVE_STRAIGHT[k], -0.5, 1.5)),
        lut: String::new(),
        lut_mix: g(27, 1.0, 0.0, 1.0),
        qual: [g(28, 0.0, 0.0, 360.0), g(29, 0.0, 0.0, 180.0), g(30, 0.0, -180.0, 180.0), g(31, 0.0, -1.0, 1.0), g(32, 0.0, -0.5, 0.5), g(33, 0.08, 0.0, 1.0)],
        mask: if v.len() >= 41 && v[34..41].iter().all(|x| x.is_finite()) { parse_mask(&v[34..]) } else { None },
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\t' => o.push_str("\\t"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            c => o.push(c),
        }
    }
    o
}

fn unesc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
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

/// One line being written.
struct Rec<'a>(&'a mut String);

impl Rec<'_> {
    fn new<'a>(out: &'a mut String, name: &str) -> Rec<'a> {
        out.push_str(name);
        Rec(out)
    }
    fn f(self, k: &str, v: impl std::fmt::Display) -> Self {
        let _ = write!(self.0, "\t{k}={v}"); // writing into a String cannot fail
        self
    }
    fn s(self, k: &str, v: &str) -> Self {
        let e = esc(v);
        self.f(k, e)
    }
    fn end(self) {
        self.0.push('\n');
    }
}

/// One line being read.
struct Fields<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Fields<'a> {
    fn get(&self, k: &str) -> Option<&'a str> {
        self.0.iter().find(|(a, _)| *a == k).map(|(_, v)| *v)
    }
    fn s(&self, k: &str) -> String {
        self.get(k).map(unesc).unwrap_or_default()
    }
    fn f64(&self, k: &str, d: f64) -> f64 {
        self.get(k).and_then(|v| v.parse().ok()).filter(|v: &f64| v.is_finite()).unwrap_or(d)
    }
    fn u64(&self, k: &str, d: u64) -> u64 {
        self.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }
    fn b(&self, k: &str, d: bool) -> bool {
        self.get(k).map(|v| v == "1" || v == "true").unwrap_or(d)
    }
    fn opt(&self, k: &str) -> Option<f64> {
        self.get(k).and_then(|v| v.parse().ok()).filter(|v: &f64| v.is_finite())
    }
}

fn kind_name(k: TrackKind) -> &'static str {
    match k {
        TrackKind::Video => "video",
        TrackKind::Audio => "audio",
    }
}

fn stream_kind_name(k: StreamKind) -> &'static str {
    match k {
        StreamKind::Video => "video",
        StreamKind::Audio => "audio",
        StreamKind::Subtitle => "subtitle",
        StreamKind::Other => "other",
    }
}

fn parse_stream_kind(s: &str) -> StreamKind {
    match s {
        "video" => StreamKind::Video,
        "audio" => StreamKind::Audio,
        "subtitle" => StreamKind::Subtitle,
        _ => StreamKind::Other,
    }
}

const CODECS: [Codec; 19] = [
    Codec::Av1,
    Codec::H264,
    Codec::Hevc,
    Codec::Vp9,
    Codec::Vp8,
    Codec::ProRes,
    Codec::Mjpeg,
    Codec::Mpeg2,
    Codec::Aac,
    Codec::Opus,
    Codec::Vorbis,
    Codec::Flac,
    Codec::Alac,
    Codec::Mp3,
    Codec::Ac3,
    Codec::Eac3,
    Codec::Pcm,
    Codec::Text,
    Codec::Unknown,
];

fn parse_codec(s: &str) -> Codec {
    CODECS.iter().copied().find(|c| c.name() == s).unwrap_or(Codec::Unknown)
}

fn container_name(c: Container) -> &'static str {
    match c {
        Container::Matroska => "matroska",
        Container::Mp4 => "mp4",
        Container::Wav => "wav",
        Container::AudioFile => "audiofile",
        Container::Ts => "mpegts",
        Container::Ps => "mpegps",
        Container::Avi => "avi",
    }
}

fn parse_container(s: &str) -> Container {
    match s {
        "mp4" => Container::Mp4,
        "wav" => Container::Wav,
        "audiofile" => Container::AudioFile,
        "mpegts" => Container::Ts,
        "mpegps" => Container::Ps,
        "avi" => Container::Avi,
        _ => Container::Matroska,
    }
}

/// `path` relative to `base` when they share a root (for moved project folders).
fn relative_to(path: &Path, base: &Path) -> Option<PathBuf> {
    let p: Vec<Component> = path.components().collect();
    let b: Vec<Component> = base.components().collect();
    if p.first() != b.first() {
        return None;
    }
    let common = p.iter().zip(&b).take_while(|(a, b)| a == b).count();
    let mut r = PathBuf::new();
    for _ in common..b.len() {
        r.push("..");
    }
    for c in &p[common..] {
        r.push(c.as_os_str());
    }
    Some(r)
}

impl Editor {
    /// The project as text. `view` adds the timeline view (zoom, scroll,
    /// playhead), which is saved but does not count as an unsaved change.
    pub fn project_text(&self, project_path: Option<&Path>, view: bool) -> String {
        let mut o = String::new();
        Rec::new(&mut o, MAGIC).f("version", VERSION).f("app", super::super::VERSION).end();
        if let Some(ep) = &self.episode {
            Rec::new(&mut o, "episode").s("office", &ep.office).f("season", ep.season).f("episode", ep.episode).s("title", &ep.title).end();
        }
        Rec::new(&mut o, "sequence")
            .f("fps", self.fps)
            .f("width", self.width)
            .f("height", self.height)
            .f("rate", self.sample_rate)
            .f("adopted", self.adopted_format as u8)
            .f("safe", self.safe_zone as u8)
            .end();
        // Auto transitions: the settings and the project's seed (random picks stay the same).
        let sm = &self.smooth;
        Rec::new(&mut o, "auto_tr")
            .f("on", sm.enabled as u8)
            .s("kind", &sm.kind)
            .f("dur", sm.dur)
            .s("sound", &sm.sound)
            .f("db", sm.sound_db)
            .f("seed", self.smooth_seed)
            .s("src", &sm.src_text())
            .end();
        // Tracked subjects (boxes and points) with their paths.
        for q in &self.subjects {
            let r = Rec::new(&mut o, "subject")
                .f("id", q.id)
                .f("clip", q.clip)
                .s("name", &q.name)
                .f("point", q.point as u8)
                .f("at", format!("{}:{}:{}:{}", q.at.0, q.at.1, q.at.2, q.at.3))
                .f("t0", q.t0)
                .s("path", &q.path_text());
            let r = match q.span.0 {
                Some(a) => r.f("from", a),
                None => r,
            };
            let r = match q.range {
                Some(g) => r.s("range", &g.to_text()),
                None => r,
            };
            let r = match q.span.1 {
                Some(b) => r.f("until", b),
                None => r,
            };
            r.end();
        }
        let base = project_path.and_then(Path::parent);
        for m in &self.media {
            let en: Vec<&str> = m.enabled.iter().map(|e| if *e { "1" } else { "0" }).collect();
            let mut r = Rec::new(&mut o, "media")
                .f("id", m.id)
                .s("path", &m.info.path.to_string_lossy())
                .f("enabled", en.join(","))
                .f("duration", m.info.duration)
                .f("size", m.info.file_size)
                .f("container", container_name(m.info.container));
            if !m.in_library {
                r = r.f("hidden", 1);
            }
            if self.video.no_proxy.contains(&m.id) {
                r = r.f("noproxy", 1);
            }
            if self.favourites.contains(&m.id) {
                r = r.f("fav", 1);
            }
            if let Some(fd) = &m.folder {
                r = r.s("folder", fd);
            }
            if let Some(rel) = base.and_then(|b| relative_to(&m.info.path, b)) {
                r = r.s("rel", &rel.to_string_lossy());
            }
            r.end();
            for st in &m.info.streams {
                Rec::new(&mut o, "stream")
                    .f("media", m.id)
                    .f("index", st.index)
                    .f("kind", stream_kind_name(st.kind))
                    .s("codec", st.codec.name())
                    .s("name", &st.name)
                    .f("width", st.width)
                    .f("height", st.height)
                    .f("fps", st.fps)
                    .f("rate", st.sample_rate)
                    .f("channels", st.channels)
                    .end();
            }
        }
        for t in &self.tracks {
            Rec::new(&mut o, "track")
                .f("cid", t.cid)
                .s("name", &t.name)
                .s("label", &t.label)
                .f("kind", kind_name(t.kind))
                .f("enabled", t.enabled as u8)
                .f("locked", t.locked as u8)
                .f("solo", t.solo as u8)
                .f("color", format_args!("{:08X}", t.color))
                .f("volume", t.volume)
                .f("pan", t.pan)
                .f("voice", t.voice as u8)
                .f("cc", t.cc as u8)
                .s("person", &t.person)
                .f("ccquiet", t.cc_skip_quiet as u8)
                .f("titles", t.titles as u8)
                .f("adjust", t.adjust as u8)
                .s("levels", &t.levels.iter().map(|(a, g)| format!("{a}:{g}")).collect::<Vec<_>>().join(";"))
                .s("ducks", &t.ducks.iter().map(|d| format!("{}:{}:{}:{}:{}", d.start, d.end, d.db, d.fade_in, d.fade_out)).collect::<Vec<_>>().join(";"))
                .s("fx", &t.fx.iter().map(|g| g.to_text(afx_text, vfx_text)).collect::<Vec<_>>().join(";"))
                .f("out", t.out)
                .s("cfx", &afx_text(&t.cfx))
                .s(
                    "follow",
                    &match &t.follow {
                        super::Follow::Auto => "auto".to_string(),
                        super::Follow::Cuts => "cuts".to_string(),
                        super::Follow::Never => "never".to_string(),
                        super::Follow::Track(n) => format!("track:{n}"),
                    },
                )
                .end();
        }
        for h in &self.highlights {
            Rec::new(&mut o, "highlight").f("id", h.id).s("name", &h.name).f("len", h.len).f("start", h.start).f("end", h.end).end();
        }
        for s in &self.shots {
            Rec::new(&mut o, "shot").f("id", s.id).s("name", &s.name).f("start", s.start).f("end", s.end).end();
        }
        let hl_clips = self.highlights.iter().flat_map(|h| h.clips.iter().map(move |c| (c, Some(h.id))));
        for (c, hl) in self.clips.iter().map(|c| (c, None)).chain(hl_clips) {
            let r = Rec::new(&mut o, "clip")
                .f("id", c.id)
                .f("media", c.media)
                .f("stream", c.stream)
                .f("track", c.track)
                .f("start", c.start)
                .f("in", c.in_point)
                .f("dur", c.dur)
                .f("srclen", c.src_len)
                .f("link", c.link)
                .f("kind", kind_name(c.kind))
                .s("label", &c.label);
            let mut r = r;
            if let Some(t) = &c.tin {
                r = r.s("tin", &tr_text(t));
            }
            if let Some(t) = &c.tout {
                r = r.s("tout", &tr_text(t));
            }
            if !c.xf.is_identity() {
                let x = &c.xf;
                r = r.s("xf", &format!("{},{},{},{},{},{},{},{},{},{},{},{},{}", x.x, x.y, x.scale, x.crop[0], x.crop[1], x.crop[2], x.crop[3], x.opacity, x.blend, x.anim_in, x.anim_out, x.anim_dur, x.rot));
                if let Some(k) = &x.key {
                    r = r.s("key", &format!("{},{},{},{},{}", k.dir[0], k.dir[1], k.tol, k.soft, k.spill));
                }
                if let Some(m) = &x.mask {
                    r = r.s("mask", &mask_text(m, ","));
                }
            }
            let key_text = |keys: &[crate::app::compose::XfKey]| {
                keys.iter()
                    .map(|k| {
                        let f = &k.fx;
                        format!("{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}", k.src, k.x, k.y, k.scale, k.opacity, k.crop[0], k.crop[1], k.crop[2], k.crop[3], f.brightness, f.contrast, f.saturation, f.blur, f.sharpen, f.warmth, f.tint, f.shadows, f.highlights, f.vibrance, k.rot, k.gain_db, k.pan)
                            + &format!(":{}", vfx_text(f).replace(',', ":"))
                            + &k.mask.map_or(String::new(), |m| format!("|{}", mask_text(&m, ":")))
                    })
                    .collect::<Vec<_>>()
                    .join(";")
            };
            if !c.keys.is_empty() {
                r = r.s("keys", &key_text(&c.keys));
            }
            if !c.social_keys.is_empty() {
                r = r.s("skeys", &key_text(&c.social_keys));
            }
            if c.hl.0 != 0 {
                r = r.s("hlcopy", &format!("{}:{}:{}:{}", c.hl.0, c.hl.1, c.hl.2, c.hl.3));
            }
            if c.speed != 1.0 {
                r = r.f("speed", c.speed);
            }
            if c.reverse {
                r = r.s("reverse", "1");
            }
            if !c.ramp.is_empty() {
                r = r.s("ramp", &c.ramp.iter().map(|k| format!("{}:{}", k.at, k.speed)).collect::<Vec<_>>().join(";"));
            }
            if c.keep_pitch {
                r = r.s("keeppitch", "1");
            }
            if let Some(st) = &c.stab {
                r = r.s("stab", &st.to_text());
            }
            if !c.vfx.is_empty() {
                r = r.s("vfx", &vfx_text(&c.vfx));
            }
            if !c.vfx.lut.is_empty() {
                r = r.s("vlut", &c.vfx.lut);
            }
            if !c.afx.is_empty() {
                r = r.s("afx", &afx_text(&c.afx));
            }
            if let Some(h) = hl {
                r = r.f("hl", h);
            }
            r.end();
        }
        for k in &self.compounds {
            let ms: Vec<String> = k.members.iter().map(|(c, l)| format!("{c}:{l}")).collect();
            Rec::new(&mut o, "compound").f("id", k.id.to_string()).f("name", k.name.clone()).f("link", k.link.to_string()).f("open", (k.open as u8).to_string()).f("members", ms.join(",")).end();
        }
        if !self.multicam.is_empty() {
            let list: Vec<String> = self.multicam.iter().map(|id| id.to_string()).collect();
            Rec::new(&mut o, "multicam").f("angles", list.join(",")).end();
        }
        if !self.beats.is_empty() {
            let list: Vec<String> = self.beats.iter().map(|t| format!("{t:.3}")).collect();
            Rec::new(&mut o, "beats").f("t", list.join(",")).end();
        }
        for w in self.words.iter() {
            let r = Rec::new(&mut o, "word").f("start", w.start).f("end", w.end).s("text", &w.text);
            if w.doubt { r.s("doubt", "1").end() } else { r.end() }
        }
        for c in &self.captions {
            let mut r = Rec::new(&mut o, "caption").f("start", c.start).f("end", c.end).s("text", &c.text);
            if c.top {
                r = r.s("top", "1");
            }
            if c.color != 0 {
                r = r.s("color", &format!("{:08X}", c.color));
            }
            if c.check {
                r = r.s("check", "1");
            }
            if c.confirmed {
                r = r.s("confirmed", "1");
            }
            if !c.who.is_empty() {
                r = r.s("who", &c.who).f("chan", c.chan);
            }
            if c.heard != 0 {
                r = r.f("heard", c.heard);
            }
            r.end();
        }
        Rec::new(&mut o, "sound").f("several", self.multi_sound as u8).f("v", 2).end();
        for n in &self.sound_tracks {
            Rec::new(&mut o, "soundtrack").s("name", n).end();
        }
        Rec::new(&mut o, "captions").f("show", self.cap_show as u8).f("burn", self.cap_burn as u8).f("timeline", self.cap_timeline as u8).s("style", &self.cap_style.to_text()).end();
        Rec::new(&mut o, "tlshow").f("areas", self.area_timeline as u8).f("highlights", self.hl_timeline as u8).f("socials", self.shot_timeline as u8).end();
        for t in &self.titles {
            Rec::new(&mut o, "title").f("start", t.start).f("end", t.end).s("design", &t.design.to_text()).end();
        }
        for (rec, list) in [("area", &self.areas), ("invalid", &self.invalid)] {
            for q in list {
                Rec::new(&mut o, rec)
                    .f("id", q.id)
                    .f("start", q.start)
                    .f("end", q.end)
                    .f("remove", q.remove as u8)
                    .f("kind", q.kind.id())
                    .f("edited", q.edited as u8)
                    .s("label", &q.label)
                    .s("tr", &q.tr.as_ref().map(tr_text).unwrap_or_default())
                    .end();
            }
        }
        for mk in &self.markers {
            Rec::new(&mut o, "marker").f("id", mk.id).f("t", mk.t).s("name", &mk.name).s("kind", mk.kind.id()).end();
        }
        let mut r = Rec::new(&mut o, "marks");
        if let Some(i) = self.mark_in {
            r = r.f("in", i);
        }
        if let Some(x) = self.mark_out {
            r = r.f("out", x);
        }
        r.end();
        if view {
            let mut r = Rec::new(&mut o, "view")
                .f("zoom", self.zoom)
                .f("scroll", self.scroll)
                .f("vscroll_video", self.vscroll[0])
                .f("vscroll_audio", self.vscroll[1])
                .f("position", self.program.position)
                .f("next_id", self.next_id)
                .f("library", if self.lib.view == super::super::library::LibView::List { "list" } else { "grid" });
            if let Some(sp) = self.tl_split {
                r = r.f("split", sp);
            }
            r.end();
        }
        o
    }

    /// Write the project to `path` (through a temporary file forced to the
    /// disk, so a failed write or a crash never destroys the previous save).
    pub fn save_project(&self, path: &Path) -> Result<(), String> {
        let text = self.project_text(Some(path), true);
        crate::app::safe_write::write_atomic(path, text.as_bytes()).map_err(|e| e.to_string())
    }

    /// Read a project file. `self` keeps its preferences-driven settings
    /// (view prefs, undo limit, volume); everything in the file replaces the rest.
    pub fn open_project(&mut self, path: &Path) -> Result<LoadReport, String> {
        let text = crate::app::safe_write::read_text_limited(path, crate::app::safe_write::MAX_PROJECT_BYTES).map_err(|e| e.to_string())?;
        self.load_project_text(&text, Some(path))
    }

    pub fn load_project_text(&mut self, text: &str, project_path: Option<&Path>) -> Result<LoadReport, String> {
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        let head = lines.next().ok_or("the file is empty")?;
        let mut parts = head.split('\t');
        if parts.next() != Some(MAGIC) {
            return Err("not a Tiephoid project".into());
        }
        let mut report = LoadReport::default();
        let mut fresh = Editor {
            view: self.view,
            undo_limit: self.undo_limit,
            volume: self.volume,
            muted: self.muted,
            snapping: self.snapping,
            follow: self.follow,
            gpu: self.gpu,
            // (Projects from before Auto transitions were saved keep the current settings.)
            smooth: self.smooth.clone(),
            // Voice people live in Preferences, not the project file.
            voice_people: self.voice_people.clone(),
            voice_channels: self.voice_channels.clone(),
            ..Editor::default()
        };
        fresh.video.cpu_rgb = self.video.cpu_rgb;
        fresh.tracks.clear();
        fresh.history = vec![format!(
            "Open {}",
            project_path.and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into())
        )];
        let base = project_path.and_then(Path::parent);
        // Media records come before their streams; gather then build.
        struct PendingMedia {
            id: u64,
            path: PathBuf,
            rel: Option<PathBuf>,
            enabled: Vec<bool>,
            duration: f64,
            size: u64,
            container: Container,
            streams: Vec<StreamInfo>,
            hidden: bool,
            folder: Option<String>,
        }
        let mut pending: Vec<PendingMedia> = Vec::new();
        // (Projects before 2026-11-27: the baseline was in every track without its own ticks.)
        let mut sound_v = 2u64;
        let mut max_id = 1u64;
        for line in lines {
            let mut it = line.split('\t');
            let rec = it.next().unwrap_or("");
            let f = Fields(it.filter_map(|kv| kv.split_once('=')).collect());
            match rec {
                "sequence" => {
                    fresh.fps = f.f64("fps", fresh.fps).clamp(1.0, 1000.0);
                    fresh.width = (f.u64("width", fresh.width as u64) as u32).clamp(16, 16384);
                    fresh.height = (f.u64("height", fresh.height as u64) as u32).clamp(16, 16384);
                    fresh.sample_rate = (f.u64("rate", 48_000) as u32).clamp(8_000, 384_000);
                    fresh.adopted_format = f.b("adopted", true);
                    fresh.safe_zone = f.b("safe", false);
                }
                "auto_tr" => {
                    let sm = &mut fresh.smooth;
                    sm.enabled = f.b("on", false);
                    sm.kind = f.s("kind");
                    if sm.kind.is_empty() {
                        sm.kind = "*".into();
                    }
                    sm.dur = f.f64("dur", 0.5).clamp(0.1, 10.0);
                    sm.sound = f.s("sound");
                    sm.sound_db = f.f64("db", -6.0).clamp(-40.0, 6.0) as f32;
                    sm.set_src_text(&f.s("src"));
                    fresh.smooth_seed = f.u64("seed", fresh.smooth_seed);
                }
                "subject" => {
                    let id = f.u64("id", 0);
                    max_id = max_id.max(id);
                    let v: Vec<f32> = f.s("at").split(':').filter_map(|x| x.parse().ok()).collect();
                    let at = if v.len() == 4 { (v[0], v[1], v[2], v[3]) } else { (0.5, 0.5, 0.1, 0.1) };
                    let mut q = crate::app::track::Subject { id, clip: f.u64("clip", 0), name: f.s("name"), point: f.b("point", false), at, t0: f.f64("t0", 0.0), path: Vec::new(), span: (f.opt("from"), f.opt("until")), range: super::super::track::TrackRange::from_text(&f.s("range")) };
                    q.set_path_text(&f.s("path"));
                    fresh.subject_sel = id;
                    fresh.subjects.push(q);
                }
                "media" => {
                    let id = f.u64("id", 0);
                    max_id = max_id.max(id);
                    if f.s("noproxy") == "1" {
                        fresh.video.no_proxy.insert(id);
                    }
                    if f.s("fav") == "1" {
                        fresh.favourites.insert(id);
                    }
                    pending.push(PendingMedia {
                        id,
                        path: PathBuf::from(f.s("path")),
                        rel: f.get("rel").map(|r| PathBuf::from(unesc(r))),
                        enabled: f.s("enabled").split(',').filter(|s| !s.is_empty()).map(|s| s == "1").collect(),
                        duration: f.f64("duration", 0.0),
                        size: f.u64("size", 0),
                        container: parse_container(&f.s("container")),
                        streams: Vec::new(),
                        hidden: f.b("hidden", false),
                        folder: f.get("folder").map(unesc).filter(|s| !s.is_empty()),
                    });
                }
                "stream" => {
                    let media = f.u64("media", 0);
                    if let Some(pm) = pending.iter_mut().find(|p| p.id == media) {
                        let mut st = StreamInfo::new(f.u64("index", 0) as usize, 0, parse_stream_kind(&f.s("kind")));
                        st.codec = parse_codec(&f.s("codec"));
                        st.name = f.s("name");
                        st.width = f.u64("width", 0) as u32;
                        st.height = f.u64("height", 0) as u32;
                        st.fps = f.f64("fps", 0.0);
                        st.sample_rate = f.u64("rate", 0) as u32;
                        st.channels = f.u64("channels", 0) as u16;
                        pm.streams.push(st);
                    }
                }
                "track" => {
                    let kind = if f.s("kind") == "video" { TrackKind::Video } else { TrackKind::Audio };
                    fresh.tracks.push(Track {
                        cid: f.u64("cid", 0) as u32,
                        name: f.s("name"),
                        label: f.s("label"),
                        kind,
                        enabled: f.b("enabled", true),
                        locked: f.b("locked", false),
                        solo: f.b("solo", false),
                        color: u32::from_str_radix(&f.s("color"), 16).unwrap_or(0xFF80_8080) | 0xFF00_0000,
                        volume: f.f64("volume", 1.0).clamp(0.0, 4.0) as f32,
                        pan: f.f64("pan", 0.0).clamp(-1.0, 1.0) as f32,
                        voice: f.b("voice", false),
                        cc: f.b("cc", false),
                        person: f.s("person"),
                        cc_skip_quiet: f.b("ccquiet", true),
                        titles: f.b("titles", false),
                        adjust: f.b("adjust", false),
                        levels: f
                            .get("levels")
                            .map(unesc)
                            .unwrap_or_default()
                            .split(';')
                            .filter_map(|p| p.split_once(':').and_then(|(a, g)| Some((a.parse::<f64>().ok()?.max(0.0), g.parse::<f32>().ok()?))))
                            .collect(),
                        ducks: f
                            .get("ducks")
                            .map(unesc)
                            .unwrap_or_default()
                            .split(';')
                            .filter_map(|p| {
                                let v: Vec<f64> = p.split(':').filter_map(|x| x.parse().ok()).collect();
                                (v.len() == 5 && v[1] > v[0]).then(|| crate::app::audio::Duck { start: v[0].max(0.0), end: v[1], db: v[2].clamp(-60.0, 12.0) as f32, fade_in: v[3].max(0.0), fade_out: v[4].max(0.0) })
                            })
                            .collect(),
                        fx: f.get("fx").map(unesc).unwrap_or_default().split(';').filter_map(|p| crate::app::fxregion::FxRegion::parse(p, parse_afx, parse_vfx)).collect(),
                        follow: {
                            let v = f.s("follow");
                            match v.as_str() {
                                "cuts" => super::Follow::Cuts,
                                "never" => super::Follow::Never,
                                _ => match v.strip_prefix("track:") {
                                    Some(n) => super::Follow::Track(n.to_string()),
                                    None => super::Follow::Auto,
                                },
                            }
                        },
                        out: f.u64("out", 1),
                        cfx: f.get("cfx").map(|v| parse_afx(&unesc(v))).unwrap_or_default(),
                    });
                }
                "highlight" => {
                    let id = f.u64("id", 0);
                    max_id = max_id.max(id);
                    fresh.highlights.push(crate::app::highlights::Highlight { id, name: f.s("name"), clips: Vec::new(), len: f.f64("len", 0.0), start: f.f64("start", 0.0), end: f.f64("end", 0.0) });
                }
                "shot" => {
                    let id = f.u64("id", 0);
                    max_id = max_id.max(id);
                    fresh.shots.push(crate::app::shots::Shot { id, name: f.s("name"), start: f.f64("start", 0.0), end: f.f64("end", 0.0) });
                }
                "clip" => {
                    let id = f.u64("id", 0);
                    max_id = max_id.max(id).max(f.u64("link", 0));
                    let hl = f.u64("hl", 0);
                    let list = match fresh.highlights.iter_mut().find(|h| h.id == hl && hl != 0) {
                        Some(h) => &mut h.clips,
                        None => &mut fresh.clips,
                    };
                    list.push(Clip {
                        speed: f.f64("speed", 1.0).clamp(0.0, 16.0),
                        reverse: f.s("reverse") == "1",
                        keep_pitch: f.s("keeppitch") == "1",
                        stab: super::super::stabilize::Stab::from_text(&f.s("stab")).map(std::sync::Arc::new),
                        ramp: {
                            // Speed zone: "at:speed;at:speed..." (source seconds).
                            let mut v: Vec<super::super::ramp::RampKey> = f
                                .s("ramp")
                                .split(';')
                                .filter_map(|p| p.split_once(':'))
                                .filter_map(|(a, s)| Some(super::super::ramp::RampKey { at: a.parse().ok()?, speed: s.parse().ok()? }))
                                .filter(|k| k.at.is_finite() && k.speed.is_finite())
                                .collect();
                            super::super::ramp::tidy(&mut v);
                            v
                        },
                        keys: parse_keys(&f.s("keys"), &f.get("vfx").map(|v| parse_vfx(&unesc(v))).unwrap_or_default()),
                        social_keys: parse_keys(&f.s("skeys"), &f.get("vfx").map(|v| parse_vfx(&unesc(v))).unwrap_or_default()),
                        hl: {
                            let hs = f.s("hlcopy");
                            let p: Vec<&str> = hs.split(':').collect();
                            match (p.first().and_then(|v| v.parse().ok()), p.get(1).and_then(|v| v.parse().ok()), p.get(2).and_then(|v| v.parse().ok()), p.get(3).and_then(|v| v.parse().ok())) {
                                (Some(a), Some(b), Some(c), Some(d)) => (a, b, c, d),
                                _ => (0, 0, 0.0, 0),
                            }
                        },
                        id,
                        media: f.u64("media", 0),
                        stream: f.u64("stream", 0) as usize,
                        track: f.u64("track", 0) as usize,
                        start: f.f64("start", 0.0).max(0.0),
                        in_point: f.f64("in", 0.0).max(0.0),
                        dur: f.f64("dur", 0.0).max(0.0),
                        src_len: f.f64("srclen", 0.0),
                        link: f.u64("link", 0),
                        label: f.s("label"),
                        kind: if f.s("kind") == "video" { TrackKind::Video } else { TrackKind::Audio },
                        tin: f.get("tin").and_then(|v| parse_tr(&unesc(v))),
                        tout: f.get("tout").and_then(|v| parse_tr(&unesc(v))),
                        afx: f.get("afx").map(|v| parse_afx(&unesc(v))).unwrap_or_default(),
                        vfx: f.get("vfx").map(|v| parse_vfx(&unesc(v))).unwrap_or_default(),
                        xf: {
                            let mut x = f.get("xf").map(|v| parse_xf(&unesc(v))).unwrap_or_default();
                            x.key = f.get("key").and_then(|v| parse_key(&unesc(v)));
                            x.mask = f.get("mask").and_then(|v| parse_mask(&unesc(v).split(',').filter_map(|t| t.parse().ok()).collect::<Vec<f32>>()));
                            x
                        },
                    });
                    // A colour table (its path): on the clip and every key.
                    let lut = f.s("vlut");
                    if let (false, Some(c)) = (lut.is_empty(), list.last_mut()) {
                        c.vfx.lut = lut.clone();
                        for k in c.keys.iter_mut() {
                            k.fx.lut = lut.clone();
                        }
                    }
                }
                "marker" => fresh.markers.push(Marker { id: f.u64("id", 0), t: f.f64("t", 0.0).max(0.0), name: f.s("name"), kind: super::ops::MarkerKind::from_id(&f.s("kind")) }),
                "episode" => {
                    fresh.episode = Some(crate::app::office::EpisodeInfo { office: f.s("office"), season: f.u64("season", 1) as u32, episode: f.u64("episode", 0) as u32, title: f.s("title") })
                }
                "compound" => {
                    let members = f.s("members").split(',').filter_map(|p| p.split_once(':')).filter_map(|(a, b)| Some((a.trim().parse().ok()?, b.trim().parse().ok()?))).collect();
                    fresh.compounds.push(crate::app::compound::Compound { id: f.u64("id", 0), name: f.s("name"), link: f.u64("link", 0), members, open: f.u64("open", 0) == 1 });
                }
                "multicam" => {
                    fresh.multicam = f.s("angles").split(',').filter_map(|v| v.trim().parse::<u64>().ok()).collect();
                }
                "beats" => {
                    fresh.beats = f.s("t").split(',').filter_map(|v| v.trim().parse::<f64>().ok()).filter(|t| t.is_finite() && *t >= 0.0).collect();
                    fresh.beats.sort_by(f64::total_cmp);
                }
                "word" => {
                    let (a, b) = (f.f64("start", 0.0).max(0.0), f.f64("end", 0.0));
                    if b >= a {
                        fresh.words_mut().push(crate::media::speech::Word { start: a, end: b, text: f.s("text"), doubt: f.s("doubt") == "1" });
                    }
                }
                "caption" => {
                    let (a, b) = (f.f64("start", 0.0).max(0.0), f.f64("end", 0.0));
                    if b > a {
                        let who = f.s("who");
                        // Saved before lines knew their channel: found by its name, below.
                        let chan = if f.get("chan").is_none() && !who.is_empty() { u32::MAX } else { f.u64("chan", 0) as u32 };
                        fresh.captions.push(crate::app::captions::Caption { start: a, end: b, text: f.s("text"), top: f.s("top") == "1", color: u32::from_str_radix(&f.s("color"), 16).unwrap_or(0), check: f.s("check") == "1", confirmed: f.s("confirmed") == "1", heard: f.u64("heard", 0) as u32, chan, who });
                    }
                }
                "title" => {
                    let (a, b) = (f.f64("start", 0.0).max(0.0), f.f64("end", 0.0));
                    if let (true, Some(design)) = (b > a, crate::app::design::Design::from_text(&f.s("design"))) {
                        fresh.titles.push(crate::app::titles::Title { start: a, end: b, design });
                    }
                }
                "sound" => {
                    fresh.multi_sound = f.b("several", false);
                    sound_v = f.u64("v", 1);
                }
                "soundtrack" => fresh.sound_tracks.push(f.s("name")),
                "captions" => {
                    fresh.cap_show = f.b("show", true);
                    fresh.cap_burn = f.b("burn", false);
                    fresh.cap_timeline = f.b("timeline", true);
                    if let Some(st) = f.get("style") {
                        fresh.cap_style = crate::app::captions::CaptionStyle::from_text(&unesc(st));
                    }
                }
                "tlshow" => {
                    fresh.area_timeline = f.b("areas", true);
                    fresh.hl_timeline = f.b("highlights", true);
                    fresh.shot_timeline = f.b("socials", true);
                }
                "area" | "invalid" => {
                    let (a, b) = (f.f64("start", 0.0).max(0.0), f.f64("end", 0.0));
                    if let (Some(kind), true) = (super::areas::MarkKind::from_id(&f.s("kind")), b > a) {
                        let q = super::areas::Area { id: f.u64("id", 0), start: a, end: b, remove: f.b("remove", true), kind, label: f.s("label"), edited: f.b("edited", false), tr: f.get("tr").and_then(|v| parse_tr(&unesc(v))) };
                        if rec == "area" {
                            fresh.areas.push(q);
                        } else {
                            fresh.invalid.push(q);
                        }
                    }
                }
                "marks" => {
                    fresh.mark_in = f.opt("in");
                    fresh.mark_out = f.opt("out");
                }
                "view" => {
                    fresh.zoom = f.f64("zoom", fresh.zoom).clamp(0.5, 4000.0);
                    fresh.scroll = f.f64("scroll", 0.0).max(0.0);
                    fresh.vscroll = [f.u64("vscroll_video", 0) as i32, f.u64("vscroll_audio", 0) as i32];
                    fresh.program.position = f.f64("position", 0.0).max(0.0);
                    fresh.tl_split = f.opt("split").map(|v| (v as f32).clamp(0.1, 0.9));
                    if f.s("library") == "list" {
                        fresh.lib.view = super::super::library::LibView::List;
                    }
                    max_id = max_id.max(f.u64("next_id", 0));
                }
                _ => {} // newer record type: ignore
            }
        }

        // Media: probe again (fresh details), else try next to the project, else offline.
        for pm in pending {
            let mut candidates = vec![pm.path.clone()];
            if let (Some(b), Some(r)) = (base, &pm.rel) {
                candidates.push(b.join(r));
            }
            if let Some(b) = base {
                if let Some(name) = pm.path.file_name() {
                    candidates.push(b.join(name));
                }
            }
            let found = candidates.iter().enumerate().find_map(|(i, p)| crate::media::probe(p).ok().map(|info| (i, info)));
            let gone = found.is_none();
            let info = match found {
                Some((i, info)) => {
                    if i > 0 {
                        report.relinked += 1;
                    }
                    info
                }
                None => {
                    report.missing.push(pm.path.clone());
                    let mut streams = pm.streams;
                    streams.sort_by_key(|s| s.index);
                    MediaInfo { path: pm.path.clone(), container: pm.container, file_size: pm.size, duration: pm.duration, title: String::new(), streams }
                }
            };
            let mut enabled = pm.enabled;
            enabled.resize(info.streams.len(), false);
            let id = pm.id;
            fresh.media.push(MediaItem { id, info, enabled, in_library: !pm.hidden, folder: pm.folder });
            if gone {
                fresh.set_offline(id, true);
            }
        }

        // Titles live on the Titles banner bar — drop legacy Titles video tracks first.
        fresh.strip_titles_video_tracks();
        // Keep only consistent clips (valid track, kind and media).
        let ntracks = fresh.tracks.len();
        let media_ids: Vec<u64> = fresh.media.iter().map(|m| m.id).collect();
        fresh.clips.retain(|c| c.track < ntracks && media_ids.contains(&c.media) && c.dur > 0.0);
        let tracks = fresh.tracks.clone();
        fresh.clips.retain(|c| tracks[c.track].kind == c.kind);
        if fresh.tracks.is_empty() {
            fresh.add_track(TrackKind::Video, "Main");
            fresh.add_track(TrackKind::Audio, "Main");
        }
        // Every channel has its own number; lines point only at channels that are there.
        for i in 0..fresh.tracks.len() {
            let cid = fresh.tracks[i].cid;
            if cid == 0 || fresh.tracks[..i].iter().any(|t| t.cid == cid) {
                fresh.tracks[i].cid = fresh.next_channel_id();
            }
        }
        let mut caps = std::mem::take(&mut fresh.captions);
        for c in &mut caps {
            if fresh.channel_by_id(c.heard).is_none() {
                c.heard = 0;
            }
            if c.chan == u32::MAX {
                c.chan = 0;
                fresh.link_lines(std::slice::from_mut(c));
            }
        }
        fresh.captions = caps;
        fresh.follow_channel_names();
        fresh.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
        max_id = fresh.markers.iter().map(|m| m.id).chain(fresh.areas.iter().chain(&fresh.invalid).map(|a| a.id)).fold(max_id, u64::max);
        fresh.next_id = max_id; // the last id handed out; new_id() goes above it
        // (Projects from before markers and areas had numbers get them now.)
        fresh.ensure_mark_ids();
        let ids: Vec<u64> = fresh.media.iter().map(|m| m.id).collect();
        for id in ids {
            fresh.request_audio(id);
        }
        if sound_v < 2 {
            // Baseline channels were in every sound track: now ticked in each.
            let n = fresh.sound_tracks.len().min(63);
            for t in fresh.tracks.iter_mut().filter(|t| t.out & 1 != 0) {
                for k in 1..=n {
                    t.out |= 1 << k;
                }
            }
        }
        crate::app::voice_people::apply_channel_people_to_tracks(&mut fresh.tracks, &fresh.voice_people, &fresh.voice_channels);
        fresh.update_duration();
        *self = fresh;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn transition_placement_is_saved_and_old_ones_are_centred() {
        use crate::app::transitions::Transition;
        for align in [-1i8, 0, 1] {
            let t = Transition { kind: "wipe_left".into(), dur: 0.75, sound: Some("Whoosh.wav".into()), sound_db: -4.0, align, auto: 0 };
            assert_eq!(super::parse_tr(&super::tr_text(&t)), Some(t.clone()));
            // Put there by Auto transitions: the source survives saving.
            let ta = Transition { auto: 4, ..t.clone() };
            assert_eq!(parse_tr(&tr_text(&ta)), Some(ta));
            let t2 = Transition { sound: None, sound_db: 0.0, ..t };
            assert_eq!(super::parse_tr(&super::tr_text(&t2)), Some(t2.clone()));
        }
        assert_eq!(super::parse_tr("dissolve:1").map(|t| t.align), Some(0));
    }

    use super::*;
    use crate::app::editor::tests_support::add;

    #[test]
    fn escaping_round_trips() {
        for s in ["", "plain", "tab\there", "line\nbreak", "back\\slash\\t", "C:\\clips\\a b.mkv"] {
            assert_eq!(unesc(&esc(s)), s);
            assert!(!esc(s).contains('\t') && !esc(s).contains('\n'));
        }
    }

    #[test]
    fn relative_paths() {
        let r = relative_to(Path::new("/a/b/media/x.mkv"), Path::new("/a/b/proj")).unwrap();
        assert_eq!(r, PathBuf::from("../media/x.mkv"));
    }

    /// Save -> open gives back the same project (the media files here don't
    /// exist, so they come back offline from the saved stream details).
    #[test]
    fn project_round_trips() {
        let mut ed = Editor::default();
        let a = add(&mut ed, 2, 8.0);
        let b = add(&mut ed, 1, 5.0);
        ed.insert_media(a, 0.0, None);
        ed.insert_media(b, 10.0, None);
        ed.toggle_marker(3.25);
        ed.set_mark_in(1.0);
        let ai = ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        ed.tracks[ai].volume = 0.5;
        ed.tracks[ai].pan = -0.25;
        ed.tracks[ai].label = "Mic\twith tab".into();
        ed.tracks[ai].solo = true;
        ed.zoom = 55.0;
        ed.program.position = 4.5;
        ed.width = 1080;
        ed.height = 1920;
        ed.safe_zone = true;
        // Titles, ducks, fades (with a curve) and a space effect come back too.
        ed.titles.push(crate::app::titles::Title { start: 1.0, end: 3.5, design: crate::app::design::builtin_presets()[1].clone() });
        ed.tracks[ai].ducks.push(crate::app::audio::Duck { start: 2.0, end: 4.0, db: -15.0, fade_in: 0.2, fade_out: 0.4 });
        // Placed effects: a sound effect and a colour floater.
        use crate::app::fxregion::{FxRegion, RegionFx};
        ed.tracks[ai].fx.push(FxRegion::new("Spin around the head", 1.0, 3.0, RegionFx::Audio(crate::app::audiofx::AudioFx { space: Some((0, 0.5)), ..Default::default() })));
        let vi = ed.tracks.iter().position(|t| t.kind == TrackKind::Video && !t.titles).unwrap();
        ed.tracks[vi].fx.push(FxRegion::new("Colour floater", 0.5, 2.0, RegionFx::Video(crate::app::videofx::VideoFx { blur: 12.0, brightness: 0.2, ..Default::default() })));
        if let Some(c) = ed.clips.iter_mut().find(|c| c.kind == TrackKind::Audio) {
            c.afx.fade_in = 0.5;
            c.afx.fade_curve = 3;
            c.afx.space = Some((2, 0.75));
        }
        // A keyed, reversed video clip; pitch kept on the sound.
        if let Some(c) = ed.clips.iter_mut().find(|c| c.kind == TrackKind::Video) {
            c.xf.key = Some(crate::app::compose::ChromaKey { tol: 0.1, soft: 0.05, spill: 0.3, ..crate::app::compose::ChromaKey::green() });
            c.reverse = true;
            c.xf.mask = Some(crate::app::compose::Mask { feather: 0.1, invert: true, ..crate::app::compose::Mask::path() });
            crate::app::compose::set_key(c, c.start + 0.5, &crate::app::compose::Transform { x: 0.25, scale: 0.5, opacity: 0.75, crop: [0.1, 0.0, 0.0, 0.2], ..Default::default() }, &crate::app::videofx::VideoFx::default(), 0.01);
        }
        if let Some(c) = ed.clips.iter_mut().find(|c| c.kind == TrackKind::Audio) {
            c.keep_pitch = true;
        }
        assert!(ed.add_highlight(0.5, 2.5).is_some());
        let shot_id = ed.add_shot(1.0, 3.0).expect("shot");
        ed.rename_shot(shot_id, "Shorts A".into());
        if let Some(c) = ed.clips.iter_mut().find(|c| c.kind == TrackKind::Video) {
            let fx = c.vfx.clone();
            c.social_keys.push(crate::app::compose::XfKey::of(
                c.in_point + 0.2,
                &crate::app::compose::Transform { x: 0.15, scale: 2.0, ..Default::default() },
                &fx,
            ));
        }
        let text = ed.project_text(None, true);

        let mut back = Editor::default();
        let rep = back.load_project_text(&text, None).unwrap();
        assert_eq!(rep.missing.len(), 2);
        assert_eq!(back.project_text(None, true), text, "save -> open -> save is identical");
        assert_eq!(back.clips.len(), ed.clips.len());
        assert_eq!(back.tracks[ai].volume, 0.5);
        assert_eq!(back.tracks[ai].label, "Mic\twith tab");
        assert_eq!(back.markers.len(), 1);
        assert_eq!(back.mark_in, Some(1.0));
        assert_eq!(back.program.position, 4.5);
        assert_eq!(back.width, 1080);
        assert_eq!(back.height, 1920);
        assert!(back.safe_zone);
        assert_eq!(back.titles, ed.titles);
        assert_eq!(back.highlights.len(), 1);
        assert_eq!(back.highlights[0].clips.len(), ed.highlights[0].clips.len());
        assert_eq!(back.clips.len(), ed.clips.len(), "highlight copies stay out of the timeline");
        assert_eq!(back.shots.len(), 1);
        assert_eq!(back.shots[0].name, "Shorts A");
        assert!((back.shots[0].start - 1.0).abs() < 1e-9 && (back.shots[0].end - 3.0).abs() < 1e-9);
        assert!(
            back.clips.iter().any(|c| c.kind == TrackKind::Video && c.social_keys.len() == 1 && (c.social_keys[0].scale - 2.0).abs() < 1e-6),
            "social (blue) keys come back"
        );
        assert_eq!(back.tracks[ai].ducks, ed.tracks[ai].ducks);
        let same = |a: &[FxRegion], b: &[FxRegion]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x.start, x.end, x.fade_in, x.fade_out, &x.label, &x.fx) == (y.start, y.end, y.fade_in, y.fade_out, &y.label, &y.fx));
        for t in 0..ed.tracks.len() {
            assert!(same(&back.tracks[t].fx, &ed.tracks[t].fx), "track {t}: {:?}", back.tracks[t].fx);
        }
        let fx = |e: &Editor| e.clips.iter().find(|c| c.kind == TrackKind::Audio).map(|c| c.afx.clone());
        assert_eq!(fx(&back), fx(&ed));
        let vid = |e: &Editor| e.clips.iter().find(|c| c.kind == TrackKind::Video).map(|c| (c.xf, c.reverse, c.keys.clone()));
        assert_eq!(vid(&back), vid(&ed), "key and reverse come back");
        assert!(back.clips.iter().any(|c| c.keep_pitch));
        // New ids never collide with loaded ones.
        let id = back.new_id();
        assert!(back.clips.iter().all(|c| c.id != id && c.link != id));
        assert!(back.media.iter().all(|m| m.id != id));
    }

    #[test]
    fn rejects_other_files() {
        let mut ed = Editor::default();
        assert!(ed.load_project_text("hello", None).is_err());
        assert!(ed.load_project_text("", None).is_err());
    }
}
