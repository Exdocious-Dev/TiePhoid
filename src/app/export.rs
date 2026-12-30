// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Export: render the timeline to an MP4 file (H.264 + AAC).
//!
//! A snapshot of the edit (clips, tracks, media, decoded audio) is rendered on
//! a background thread, so editing can go on meanwhile:
//! * what plays is exported: closed flags are left out (and "Add transitions
//!   to the cuts" puts a transition at each join);
//! * video: for every output frame, the top visible video clip's exact source
//!   frame (read forwards per file, hardware AV1 / Tiephoid's own H.264),
//!   scaled to fit the sequence size (black bars if the shape differs), black
//!   where there is no clip; transitions mix two clips (each side of a cut is
//!   read by its own decoder, so neither has to seek back);
//! * audio: the timeline mixed like playback (mute / solo, track faders and pan).
//!
//! Encoding and the MP4 file come from `platform::hwenc::Mp4Writer` (Windows
//! encodes the picture; the sound and the final index are Tiephoid's own).

use super::audio::Source;
use super::editor::{Clip, Editor, Track, TrackKind};
use crate::media::av1_decode::Frame;
use crate::media::h264::H264Decoder;
use crate::media::{self, Codec};
use crate::platform::hwdec::HwReader;
use crate::platform::hwenc::{EncodeSettings, Mp4Writer};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// A preset the export dialog offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    High,
    Medium,
    Small,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::High, Quality::Medium, Quality::Small];
    pub fn label(self) -> &'static str {
        match self {
            Quality::High => "High",
            Quality::Medium => "Medium",
            Quality::Small => "Small file",
        }
    }
    /// Bits per pixel per frame (scaled by size and rate).
    fn bpp(self) -> f64 {
        match self {
            Quality::High => 0.16,
            Quality::Medium => 0.09,
            Quality::Small => 0.05,
        }
    }
}

/// Everything an export needs, copied from the editor.
pub struct ExportJob {
    pub path: PathBuf,
    pub settings: EncodeSettings,
    /// Bring each sound track's mix to this loudness (LUFS) with one gain; None = as mixed.
    pub loudness: Option<f64>,
    /// Timeline range (seconds).
    pub range: (f64, f64),
    clips: Vec<Clip>,
    tracks: Vec<Track>,
    /// media id -> (file, video stream, codec)
    media: HashMap<u64, (PathBuf, usize, Codec)>,
    /// Files whose picture has its own transparency.
    alpha_media: std::collections::HashSet<u64>,
    audio: Vec<Source>,
    /// Captions in exported time, and whether they're burned into the picture
    /// (`burn_only` keeps one sound track's).
    captions: Vec<super::captions::Caption>,
    pub burn: bool,
    /// Every caption, for the .srt files beside the video (one per sound track
    /// when there are several).
    subtitles: Vec<super::captions::Caption>,
    /// Fill the frame (crop the picture's sides or top / bottom) instead of
    /// fitting it with bars, e.g. widescreen footage in a vertical export.
    pub fill: bool,
    /// Include social (blue) keyframes compounded with orange ones. Normal
    /// exports leave this false so Vertical / Zoom tracking never affects them.
    pub social: bool,
    /// When set (shot / social export), the timeline is drawn at this size first
    /// (the sequence), then filled into `settings` — same math as Vertical
    /// tracking keys and the Subject panel framing. None = draw straight into
    /// `settings` (normal export).
    pub compose: Option<(usize, usize)>,
    cap_style: super::captions::CaptionStyle,
    /// Titles in exported time (always drawn: they're part of the picture).
    titles: Vec<super::titles::Title>,
    /// The sequence's size (what the titles were made for).
    seq: (usize, usize),
    /// How each title goes into a picture of another shape.
    fits: std::sync::OnceLock<Vec<Option<super::design::TitleFit>>>,
    /// Markers in played time (a YouTube chapter list goes beside the video).
    markers: Vec<(f64, String)>,
    /// Per track: fader, pan and level points (in exported time).
    mixes: Vec<super::audio::TrackMix>,
    /// Several sound tracks (Editor::sound_sets): name, and per timeline
    /// track whether it is in that one. Empty: one mix of everything.
    sound_sets: Vec<(String, Vec<bool>)>,
    /// Decoder lane of each video clip: neighbours on a track alternate, so a
    /// transition between two clips of one file needs no seeking.
    lanes: HashMap<u64, usize>,
    /// Every media file of the project (an export must not write over one).
    sources: Vec<PathBuf>,
    fps: f64,
    /// Effects, transitions and layers drawn on the graphics card when it can
    /// (the picture is the same either way).
    pub gpu: bool,
}

/// Shared state of a running export.
#[derive(Default)]
pub struct ExportProgress {
    /// 0..=1000
    pub done: AtomicU32,
    pub cancel: AtomicBool,
    /// Set when finished: Ok(message) or Err(reason).
    pub result: Mutex<Option<Result<String, String>>>,
    /// What the loudness pass did (for the message).
    pub note: Mutex<String>,
}

/// Loudness targets the export can bring the mix to (LUFS), with who plays at it.
pub const LOUDNESS: [(f64, &str); 3] = [(-14.0, "YouTube, TikTok, Instagram, Spotify"), (-16.0, "Podcasts, Apple"), (-23.0, "TV (EBU R 128)")];
/// Peaks are kept under this (dBFS) when raising the mix.
pub const PEAK_CEILING: f64 = -1.0;

/// Frame rate as a fraction: 29.97 -> 30000/1001, 60 -> 60/1.
pub fn fps_fraction(fps: f64) -> (u32, u32) {
    let r = fps.round();
    if (fps - r).abs() < 1e-3 {
        (r.max(1.0) as u32, 1)
    } else if (fps * 1001.0 / 1000.0 - r).abs() < 1e-2 {
        ((r * 1000.0) as u32, 1001)
    } else {
        ((fps * 1000.0).round() as u32, 1000)
    }
}

impl ExportJob {
    /// Snapshot the editor for exporting `range` at `width` x `height`.
    /// Fails if audio on the timeline is still being read.
    pub fn from_editor(ed: &Editor, path: PathBuf, range: (f64, f64), width: usize, height: usize, quality: Quality) -> Result<ExportJob, String> {
        // What plays: closed flags left out (the range moves with them).
        let clips = ed.played_clips();
        let range = (ed.to_play(range.0), ed.to_play(range.1));
        if range.1 <= range.0 {
            return Err("nothing to export".into());
        }
        let any_audio = clips.iter().any(|c| c.kind == TrackKind::Audio && ed.tracks[c.track].enabled);
        let audio = ed.sources_for(&clips);
        let wanted = clips.iter().filter(|c| c.kind == TrackKind::Audio && ed.tracks[c.track].enabled).count();
        let any_solo = ed.tracks.iter().any(|t| t.kind == TrackKind::Audio && t.solo);
        if !any_solo && audio.len() < wanted {
            // Sound that can't be read never gets ready: say so, not "wait".
            for c in clips.iter().filter(|c| c.kind == TrackKind::Audio && ed.tracks[c.track].enabled) {
                if let Some(crate::app::audio::AudioState::Failed(e)) = ed.audio.get(c.media, c.stream) {
                    let name = ed.media.iter().find(|m| m.id == c.media).and_then(|m| m.info.path.file_name()).map_or(String::new(), |n| n.to_string_lossy().into_owned());
                    return Err(format!("the sound of {name} can't be read ({e}); delete its sound clip or switch its channel off to export without it"));
                }
            }
            return Err("the audio is still loading - try again in a moment".into());
        }
        let mut media = HashMap::new();
        let mut alpha_media = std::collections::HashSet::new();
        for m in &ed.media {
            if let Some(v) = m.info.video() {
                media.insert(m.id, (m.info.path.clone(), v.index, v.codec));
                if v.alpha {
                    alpha_media.insert(m.id);
                }
            }
        }
        let (fps_num, fps_den) = fps_fraction(ed.fps);
        let (w, h) = (width & !1, height & !1);
        let rate = fps_num as f64 / fps_den as f64;
        let video_bitrate = ((w * h) as f64 * rate * quality.bpp()).clamp(1.0e6, 80.0e6) as u32;
        let audio_bitrate = match quality {
            Quality::High => 192_000,
            Quality::Medium => 160_000,
            Quality::Small => 128_000,
        };
        Ok(ExportJob {
            path,
            loudness: None,
            settings: EncodeSettings {
                width: w,
                height: h,
                fps_num,
                fps_den,
                video_bitrate,
                audio_bitrate,
                audio: any_audio,
                codec: Default::default(),
                own_encoder: std::env::var_os("TIEPHOID_OWN_ENCODER").is_some(),
                sound_names: if any_audio { ed.sound_sets().into_iter().map(|s| s.0).collect() } else { Vec::new() },
            },
            range,
            lanes: lanes_of(&clips),
            sources: ed.media.iter().map(|m| m.info.path.clone()).collect(),
            mixes: ed.track_mixes(true),
            sound_sets: if any_audio { ed.sound_sets() } else { Vec::new() },
            captions: ed.played_captions(),
            subtitles: ed.played_captions(),
            burn: ed.cap_burn,
            fill: false,
            social: false,
            compose: None,
            cap_style: ed.cap_style.clone(),
            titles: ed.played_titles(),
            seq: (ed.width.max(2) as usize, ed.height.max(2) as usize),
            fits: Default::default(),
            markers: ed.played_markers(),
            clips,
            // Placed effects in exported time, like the clips.
            tracks: ed.tracks.iter().cloned().zip(ed.played_regions()).map(|(mut t, fx)| {
                t.fx = fx;
                t
            }).collect(),
            media,
            alpha_media,
            audio,
            fps: ed.fps,
            gpu: super::gpu_fx::enabled(),
        })
    }

    /// Snapshot for a still at timeline time `t` (no audio; never waits on sound loading).
    pub fn from_editor_still(ed: &Editor, path: PathBuf, t: f64) -> Result<ExportJob, String> {
        let half = 0.5 / ed.fps.max(1.0);
        let end = (t + 1.0 / ed.fps.max(1.0)).max(t + half);
        let clips = ed.played_clips();
        let range = (ed.to_play(t), ed.to_play(end));
        let mut media = HashMap::new();
        let mut alpha_media = std::collections::HashSet::new();
        for m in &ed.media {
            if let Some(v) = m.info.video() {
                media.insert(m.id, (m.info.path.clone(), v.index, v.codec));
                if v.alpha {
                    alpha_media.insert(m.id);
                }
            }
        }
        let (fps_num, fps_den) = fps_fraction(ed.fps);
        let (w, h) = (ed.width as usize & !1, ed.height as usize & !1);
        Ok(ExportJob {
            path,
            loudness: None,
            settings: EncodeSettings {
                width: w,
                height: h,
                fps_num,
                fps_den,
                video_bitrate: 1_000_000,
                audio_bitrate: 0,
                audio: false,
                codec: Default::default(),
                own_encoder: false,
                sound_names: Vec::new(),
            },
            range,
            lanes: lanes_of(&clips),
            sources: ed.media.iter().map(|m| m.info.path.clone()).collect(),
            mixes: Vec::new(),
            sound_sets: Vec::new(),
            captions: ed.played_captions(),
            subtitles: ed.played_captions(),
            burn: ed.cap_burn,
            fill: false,
            social: false,
            compose: None,
            cap_style: ed.cap_style.clone(),
            titles: ed.played_titles(),
            seq: (ed.width.max(2) as usize, ed.height.max(2) as usize),
            fits: Default::default(),
            markers: Vec::new(),
            clips,
            tracks: ed.tracks.iter().cloned().zip(ed.played_regions()).map(|(mut tr, fx)| {
                tr.fx = fx;
                tr
            }).collect(),
            media,
            alpha_media,
            audio: Vec::new(),
            fps: ed.fps,
            gpu: false,
        })
    }

    /// What an export of `range` at size `out` will look like, small (the
    /// Export window's player). Works while the sound is still loading.
    pub fn preview(ed: &Editor, range: (f64, f64), out: (usize, usize), fill: bool, burn: bool, social: bool) -> Result<ExportJob, String> {
        const SIDE: f64 = 480.0;
        let mut j = Self::from_editor_still(ed, PathBuf::new(), range.0)?;
        j.range = (ed.to_play(range.0), ed.to_play(range.1));
        if j.range.1 <= j.range.0 {
            return Err("nothing to export".into());
        }
        let small = |w: f64, h: f64, k: f64| (((w * k / 2.0).round() as usize * 2).max(2), ((h * k / 2.0).round() as usize * 2).max(2));
        let (w, h) = (out.0 as f64, out.1 as f64);
        (j.settings.width, j.settings.height) = small(w, h, (SIDE / w.max(h)).min(1.0));
        (j.fill, j.burn, j.social) = (fill || social, burn, social);
        let (sw, sh) = (ed.width.max(2) as usize & !1, ed.height.max(2) as usize & !1);
        if social && (sw, sh) != out {
            let (ow, oh) = (j.settings.width as f64, j.settings.height as f64);
            j.compose = Some(small(sw as f64, sh as f64, (ow / sw as f64).max(oh / sh as f64)));
        }
        Ok(j)
    }

    /// The picture at timeline time `t`, for the screen.
    pub fn small_picture(&self, readers: &mut Readers, t: f64) -> Result<crate::media::video::Image, String> {
        let b = self.compose_i420_with(readers, t)?;
        let f = i420_as_frame(&b, self.settings.width & !1, self.settings.height & !1);
        Ok(crate::media::video::to_rgb(&f, &crate::media::video::ColorParams::from_parts(1, false, 8)))
    }

    /// The export would write over one of the project's own media files.
    pub fn overwrites_source(&self) -> bool {
        let same = |a: &std::path::Path, b: &std::path::Path| match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => if cfg!(windows) { a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy()) } else { a == b },
        };
        self.media.values().map(|(m, _, _)| m).chain(self.sources.iter()).any(|m| same(m, &self.path))
    }


    /// One program frame as packed I420 at timeline time `t` (CPU path; same
    /// layering / titles / burned captions as a video export). Size is the
    /// job's output size (`settings`, after an optional compose→fill step).
    pub fn compose_i420_at(&self, t: f64) -> Result<Vec<u8>, String> {
        self.compose_i420_with(&mut Readers::default(), t)
    }

    /// `compose_i420_at`, keeping the files open in `readers` (for many
    /// pictures in a row).
    fn compose_i420_with(&self, readers: &mut Readers, t: f64) -> Result<Vec<u8>, String> {
        let readers = &mut readers.0;
        let (w, h) = (self.settings.width & !1, self.settings.height & !1);
        let (cw, ch) = self.compose.map(|(a, b)| (a & !1, b & !1)).unwrap_or((w, h));
        let scale_out = (cw, ch) != (w, h);
        let layer_fill = self.fill && !scale_out;
        let mut incoming = vec![0u8; cw * ch * 3 / 2];
        let mut layer = vec![0u8; cw * ch * 3 / 2];
        let mut composed = vec![0u8; cw * ch * 3 / 2];
        let mut out = vec![0u8; w * h * 3 / 2];
        let alpha_buf = std::cell::RefCell::new(vec![255u8; cw * ch]);
        let has_alpha = std::cell::Cell::new(false);
        super::compose::set_social_compose(self.social);
        let layers = super::compose::layers_at(&self.clips, |c| self.tracks.get(c.track).is_some_and(|tr| tr.enabled), |c| !self.alpha_media.contains(&c.media), t, self.fps);
        use super::transitions::{blend_i420, fade_i420, Shot};
        let fx_of = |c: &Clip| {
            let base = super::compose::keyed_fx(c, t);
            match self.tracks.get(c.track) {
                Some(tr) => super::fxregion::grade_at(&base, &tr.fx, t).into_owned(),
                None => base,
            }
        };
        let adj = super::fxregion::adjustment_grades(&self.tracks, t);
        let work = &mut composed;
        let mut drawn = false;
        let mut err = None;
        {
            let mut draw = |c: &Clip, st: f64, buf: &mut [u8]| -> bool {
                match self.frame_of(readers, c, st) {
                    Ok(Some(f)) => {
                        draw_fit(f, buf, cw, ch, layer_fill);
                        if f.planes.len() > 3 {
                            draw_fit_alpha(f, &mut alpha_buf.borrow_mut(), cw, ch, layer_fill);
                            has_alpha.set(true);
                        }
                        super::videofx::apply_i420(&fx_of(c), buf, cw, ch);
                        true
                    }
                    Ok(None) => false,
                    Err(e) => {
                        err = Some(e);
                        false
                    }
                }
            };
            let mut render = |shot: &Shot, buf: &mut [u8], incoming: &mut [u8]| -> bool {
                match *shot {
                    Shot::None => false,
                    Shot::One(c, st) => draw(c, st, buf),
                    Shot::Fade { clip: (c, st), black: k } => {
                        let d = draw(c, st, buf);
                        if d {
                            fade_i420(buf, cw, ch, k);
                        }
                        d
                    }
                    Shot::Mix { a, b, kind, p } => {
                        if !draw(a.0, a.1, buf) {
                            black(buf, cw, ch);
                        }
                        if !draw(b.0, b.1, incoming) {
                            black(incoming, cw, ch);
                        }
                        blend_i420(kind, p, buf, incoming, cw, ch);
                        has_alpha.set(false);
                        true
                    }
                }
            };
            let mut pending = adj.clone();
            for (i, (shot, xf)) in layers.iter().enumerate() {
                has_alpha.set(false);
                let ti = super::fxregion::shot_track(shot).unwrap_or(usize::MAX);
                while pending.first().is_some_and(|(j, _)| *j > ti) {
                    let (_, gfx) = pending.remove(0);
                    if drawn {
                        super::videofx::apply_i420(&gfx, work, cw, ch);
                    }
                }
                if i == 0 && xf.is_identity() {
                    drawn = render(shot, work, &mut incoming);
                    if drawn && has_alpha.get() {
                        layer.copy_from_slice(work);
                        black(work, cw, ch);
                        super::compose::composite_i420_alpha(work, &layer, Some(&alpha_buf.borrow()), xf, cw, ch);
                    }
                    continue;
                }
                if !drawn {
                    black(work, cw, ch);
                    drawn = true;
                }
                if render(shot, &mut layer, &mut incoming) {
                    let a = has_alpha.get().then(|| alpha_buf.borrow());
                    super::compose::composite_i420_alpha(work, &layer, a.as_deref().map(|v| v.as_slice()), xf, cw, ch);
                }
            }
            if drawn {
                for (_, gfx) in &pending {
                    super::videofx::apply_i420(gfx, work, cw, ch);
                }
            }
            if !scale_out && self.titles_show(t) {
                if !drawn {
                    black(work, cw, ch);
                    drawn = true;
                }
                self.burn_titles(work, cw, ch, t);
            }
            if self.burn && !scale_out && !super::captions::active_caption_indices(&self.captions, t).is_empty() {
                if !drawn {
                    black(work, cw, ch);
                    drawn = true;
                }
                let top = self.titles.iter().any(|x| t >= x.start && t < x.end && x.at_bottom(t));
                super::captions::burn_active_stack(work, cw, ch, &self.captions, t, &self.cap_style, top);
            }
            if !drawn {
                black(work, cw, ch);
            }
        }
        if let Some(e) = err {
            return Err(e);
        }
        if scale_out {
            let f = i420_as_frame(&composed, cw, ch);
            draw_fit(&f, &mut out, w, h, true);
            self.burn_after_fill(&mut out, w, h, t);
            Ok(out)
        } else {
            Ok(composed)
        }
    }

    fn titles_show(&self, t: f64) -> bool {
        self.titles.iter().any(|x| t >= x.start && t < x.end)
    }

    /// The titles at `t` drawn for a w x h picture, bottom first.
    fn title_patches(&self, t: f64, w: usize, h: usize) -> Vec<super::design::Patch> {
        if !self.titles_show(t) {
            return Vec::new();
        }
        let fits = self.fits.get_or_init(|| self.titles.iter().map(|x| super::design::TitleFit::new(&x.design, x.end - x.start, self.seq, (w, h))).collect());
        self.titles
            .iter()
            .zip(fits)
            .filter(|(x, _)| t >= x.start && t < x.end)
            .flat_map(|(x, fit)| match fit {
                Some(f) => f.render(&x.design, t - x.start, w as i32, h as i32),
                None => super::design::render(&x.design, t - x.start, w as i32, h as i32),
            })
            .collect()
    }

    fn burn_titles(&self, buf: &mut [u8], w: usize, h: usize, t: f64) {
        for p in self.title_patches(t, w, h) {
            super::design::blend_patch_i420(buf, w, h, &p);
        }
    }

    /// Titles and captions on a Social's finished frame: on the wide picture
    /// they were composed with, the crop would cut their ends off.
    fn burn_after_fill(&self, out: &mut [u8], w: usize, h: usize, t: f64) {
        self.burn_titles(out, w, h, t);
        if self.burn {
            let top = self.titles.iter().any(|x| t >= x.start && t < x.end && x.at_bottom(t));
            super::captions::burn_active_stack(out, w, h, &self.captions, t, &self.cap_style, top);
        }
    }

    /// Write one still of the program at `range.0` as JPEG or PNG (by path
    /// extension). Safe-zone guide is never drawn. Sync (no background thread).
    pub fn write_still(&self) -> Result<(), String> {
        if self.overwrites_source() {
            return Err(format!("{} is one of this project's own media files: export under another name", self.path.display()));
        }
        let ext = self.path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let png = ext == "png";
        let jpg = ext == "jpg" || ext == "jpeg";
        if !png && !jpg {
            return Err("still export needs a .png, .jpg, or .jpeg path".into());
        }
        let (w, h) = (self.settings.width & !1, self.settings.height & !1);
        let i420 = self.compose_i420_at(self.range.0)?;
        let bytes = if jpg {
            let y = w * h;
            let c = (w / 2) * (h / 2);
            if i420.len() < y + 2 * c {
                return Err("composed frame was too short".into());
            }
            crate::media::jpeg_enc::encode_i420(&i420[..y], &i420[y..y + c], &i420[y + c..y + 2 * c], w, h, 92)
        } else {
            let f = i420_as_frame(&i420, w, h);
            // Export picture is limited-range BT.709 (same as black bars = luma 16).
            let cp = crate::media::video::ColorParams::from_parts(1, false, 8);
            let img = crate::media::video::to_rgb(&f, &cp);
            crate::media::png_enc::encode_rgba(&img.px, img.w, img.h)
        };
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        crate::app::safe_write::write_atomic(&self.path, &bytes).map_err(|e| e.to_string())
    }
    /// Start exporting on a background thread. The video is written into a
    /// temporary file beside the target (".part" before its extension) and
    /// only replaces the target once it is complete: a failed or cancelled
    /// export leaves an earlier file of that name as it was.
    pub fn start(self) -> Arc<ExportProgress> {
        self.start_with(Arc::new(ExportProgress::default()))
    }

    /// `start`, reporting into `p` (a test cancels it before it starts).
    fn start_with(mut self, p: Arc<ExportProgress>) -> Arc<ExportProgress> {
        let pr = p.clone();
        if self.overwrites_source() {
            *p.result.lock().unwrap_or_else(|e| e.into_inner()) = Some(Err(format!("{} is one of this project's own media files: export under another name", self.path.display())));
            return p;
        }
        let final_path = self.path.clone();
        // (Several WAV tracks are written as files of their own, named after the target.)
        let staged = !(self.is_wav() && self.sound_sets.len() > 1);
        if staged {
            self.path = part_path(&final_path);
        }
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            // (A fault inside is reported like any other error: the dialog must not wait for ever.)
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(&pr))).unwrap_or_else(|_| Err("the export stopped on a fault inside Tiephoid (see crash.log in the settings folder)".into()));
            // The finished file takes the target's place.
            let r = match r {
                Ok(n) if staged && !pr.cancel.load(Ordering::Relaxed) => match std::fs::rename(&self.path, &final_path) {
                    Ok(()) => {
                        self.path = final_path.clone();
                        Ok(n)
                    }
                    Err(e) => Err(format!("the export is complete but couldn't replace {} (is it open somewhere?): {e}. It is kept as {}", final_path.display(), self.path.display())),
                },
                r => r,
            };
            let r = match r {
                Ok(n) if pr.cancel.load(Ordering::Relaxed) => {
                    let _ = (std::fs::remove_file(&self.path), n); // a cancelled export leaves nothing behind
                    Err("export cancelled".to_string())
                }
                Ok(n) => {
                    // Files written beside the video that failed (named after the result).
                    let mut extra = pr.note.lock().map(|g| g.clone()).unwrap_or_default();
                    // Captions also go next to the video as SubRip (.srt), timed to the
                    // export: one per sound track when there are several.
                    for (file, caps) in self.subtitle_files() {
                        if let Err(e) = std::fs::write(&file, super::captions::to_srt(&caps)) {
                            extra += &format!("; the captions file {} could not be written: {e}", file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                        }
                    }
                    // Markers as YouTube chapters, when there are enough of them.
                    if let Some(c) = super::chapters::youtube_chapters(&self.markers, self.range) {
                        let how = "YouTube chapters for this video (from the chapter markers, Shift+G).\nIn YouTube Studio: open the video's details and paste the block below (CHAPTERS: and the times) into the description. YouTube shows them as chapters on the progress bar.\n\n";
                        if let Err(e) = std::fs::write(self.path.with_extension("chapters.txt"), format!("{how}{c}")) {
                            extra += &format!("; the chapters file could not be written: {e}");
                        } else {
                            extra += "; YouTube chapters in the .chapters.txt beside it";
                        }
                    }
                    let secs = t0.elapsed().as_secs_f64();
                    if self.is_wav() && self.sound_sets.len() > 1 {
                        let names: Vec<String> = self.wav_paths().iter().map(|p| p.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default()).collect();
                        Ok(format!("Exported {} WAV files ({:.0} s of sound each, in {secs:.1} s): {}{extra}", names.len(), n as f64 / 48000.0, names.join(", ")))
                    } else if self.is_wav() {
                        Ok(format!("Exported {} ({:.0} s of sound in {secs:.1} s){extra}", self.path.display(), n as f64 / 48000.0))
                    } else {
                        Ok(format!("Exported {} ({n} frames in {secs:.1} s, {:.0} fps){extra}", self.path.display(), n as f64 / secs.max(0.001)))
                    }
                }
                Err(e) if e.contains("It is kept as") => Err(e),
                Err(e) => {
                    let _ = std::fs::remove_file(&self.path); // a half-written file is no use (may not exist)
                    Err(e)
                }
            };
            *pr.result.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
        });
        p
    }


    /// Clip `c`'s source frame at `st` (its file's reader made when first needed).
    fn frame_of<'r>(&self, readers: &'r mut HashMap<(u64, usize), Reader>, c: &Clip, st: f64) -> Result<Option<&'r Frame>, String> {
        let Some((file, stream, codec)) = self.media.get(&c.media).cloned() else { return Ok(None) };
        let key = (c.media, self.lanes.get(&c.id).copied().unwrap_or(0));
        let r = match readers.entry(key) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => v.insert(Reader::open(&file, stream, codec)?),
        };
        r.frame_at(st)
    }

    /// Several sound tracks (name, per timeline track: in it); empty = one mix.
    pub fn set_sound_sets(&mut self, sets: Vec<(String, Vec<bool>)>) {
        if self.settings.audio {
            self.settings.sound_names = sets.iter().map(|s| s.0.clone()).collect();
            self.sound_sets = sets;
        }
    }

    /// Whether caption `c` belongs in sound track `k`: its speaker's channel
    /// is in it. A line without a speaker (or one no channel is named after)
    /// is in every track.
    pub fn caption_in(&self, c: &super::captions::Caption, k: usize) -> bool {
        let who = super::captions::speaker_key(&c.who);
        let Some(set) = self.sound_sets.get(k) else { return true };
        let cid = if c.chan != 0 { c.chan } else { c.heard };
        let linked = self.tracks.iter().position(|t| cid != 0 && t.cid == cid);
        let ch = linked.or_else(|| self.tracks.iter().position(|t| !who.is_empty() && t.kind == super::editor::TrackKind::Audio && (t.name.trim().eq_ignore_ascii_case(who) || t.label.trim().eq_ignore_ascii_case(who))));
        ch.is_none_or(|i| set.1.get(i).copied().unwrap_or(true))
    }

    /// Burns only sound track `k`'s captions (its speakers' lines and lines
    /// without a speaker) into the picture.
    pub fn burn_only(&mut self, k: usize) {
        if k < self.sound_sets.len() {
            let keep: Vec<bool> = self.captions.iter().map(|c| self.caption_in(c, k)).collect();
            let mut it = keep.into_iter();
            self.captions.retain(|_| it.next().unwrap_or(true));
        }
    }

    /// The .srt files beside the video: (path, captions in exported time).
    /// Several sound tracks: one each, named after it ("Trip.English.srt"),
    /// with its speakers' lines; otherwise one with every line.
    pub fn subtitle_files(&self) -> Vec<(PathBuf, Vec<super::captions::Caption>)> {
        let (a, b) = self.range;
        let timed = |keep: &dyn Fn(&super::captions::Caption) -> bool| -> Vec<super::captions::Caption> {
            self.subtitles
                .iter()
                .filter(|c| c.end > a && c.start < b && keep(c))
                .map(|c| super::captions::Caption { start: (c.start - a).max(0.0), end: c.end.min(b) - a, text: c.text.clone(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() })
                .collect()
        };
        if self.subtitles.is_empty() {
            return Vec::new();
        }
        if self.sound_sets.len() < 2 {
            return vec![(self.path.with_extension("srt"), timed(&|_| true))];
        }
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut used: Vec<String> = Vec::new();
        (0..self.sound_sets.len())
            .map(|k| {
                // (A name safe for a file, and not used twice.)
                let mut name: String = self.sound_sets[k].0.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' || c == '_' { c } else { '_' }).collect::<String>().trim().to_string();
                if name.is_empty() || used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
                    name = format!("{} {}", if name.is_empty() { "Sound" } else { &name }, k + 1);
                }
                used.push(name.clone());
                (self.path.with_file_name(format!("{stem}.{name}.srt")), timed(&|c| self.caption_in(c, k)))
            })
            .collect()
    }

    /// How many sound tracks it writes.
    pub fn sound_count(&self) -> usize {
        self.sound_sets.len().max(1)
    }

    /// The mixer sources of each sound track written: one set (everything)
    /// or one per `sound_sets` entry. Sounds on no audio track (transition
    /// and title sounds) are in every one.
    /// The loudness pass: each sound track's mix measured over the range and
    /// the gain (linear) that brings it to `loudness`, kept under the peak
    /// ceiling. 1.0 each when off or silent. Notes what it did in `p.note`.
    fn master_gains(&self, p: &ExportProgress) -> Vec<f32> {
        let sets = self.sound_sources();
        let Some(target) = self.loudness else { return vec![1.0; sets.len()] };
        let (a, b) = self.range;
        let a48 = (a * 48000.0).round() as i64;
        let frames = ((b - a) * 48000.0).round().max(0.0) as usize;
        let mut notes = Vec::new();
        let gains = sets
            .into_iter()
            .map(|mut audio| {
                let mut peak = 0i32;
                let lufs = crate::media::loudness::integrated(48000, frames, &mut |from, out: &mut [i16]| {
                    if p.cancel.load(Ordering::Relaxed) {
                        out.fill(0);
                        return;
                    }
                    mix_block(&mut audio, &self.mixes, a48 + from, out);
                    peak = out.iter().fold(peak, |m, v| m.max((*v as i32).abs()));
                });
                let Some(lufs) = lufs else {
                    notes.push("silent: left as it is".to_string());
                    return 1.0;
                };
                let peak_db = 20.0 * (peak.max(1) as f64 / 32768.0).log10();
                let want = (target - lufs).clamp(-20.0, 20.0);
                let gain = want.min(PEAK_CEILING - peak_db);
                notes.push(if gain < want - 0.05 {
                    format!("{:.1} LUFS ({gain:+.1} dB; the peaks kept it {:.1} dB short of {target:.0})", lufs + gain, want - gain)
                } else {
                    format!("{:.1} LUFS ({gain:+.1} dB)", lufs + gain)
                });
                10f64.powf(gain / 20.0) as f32
            })
            .collect();
        p.note.lock().unwrap_or_else(|e| e.into_inner()).push_str(&format!("; loudness {}", notes.join(", ")));
        gains
    }

    fn sound_sources(&self) -> Vec<Vec<Source>> {
        if self.sound_sets.is_empty() {
            return vec![self.audio.clone()];
        }
        self.sound_sets.iter().map(|(_, ins)| self.audio.iter().filter(|s| ins.get(s.track).copied().unwrap_or(true)).cloned().collect()).collect()
    }

    /// The WAV files written: one, or one per sound track ("name - English.wav").
    pub fn wav_paths(&self) -> Vec<PathBuf> {
        if self.sound_sets.is_empty() {
            return vec![self.path.clone()];
        }
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        self.sound_sets
            .iter()
            .map(|(n, _)| {
                let clean: String = n.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
                self.path.with_file_name(format!("{stem} - {clean}.wav"))
            })
            .collect()
    }

    /// Whether this export is sound only (a .wav file).
    pub fn is_wav(&self) -> bool {
        self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    }

    /// Sound only: the mix as a 16-bit 48 kHz stereo WAV file (
    /// WAV preset). Returns the number of sample frames.
    fn run_wav(&self, p: &ExportProgress) -> Result<u64, String> {
        let paths = self.wav_paths();
        let gains = self.master_gains(p);
        let sets = self.sound_sources();
        let mut total = 0;
        for (k, (path, audio)) in paths.iter().zip(sets).enumerate() {
            total = self.write_wav(path, audio, gains.get(k).copied().unwrap_or(1.0), p, (k, paths.len()))?;
            if p.cancel.load(Ordering::Relaxed) {
                break;
            }
        }
        Ok(total)
    }

    /// One WAV file of `audio`'s mix (part `part.0` of `part.1`, for the progress).
    fn write_wav(&self, path: &std::path::Path, mut audio: Vec<Source>, gain: f32, p: &ExportProgress, part: (usize, usize)) -> Result<u64, String> {
        use std::io::Write;
        let (a, b) = self.range;
        let a48 = (a * 48000.0).round() as i64;
        let total = ((b - a) * 48000.0).round().max(0.0) as u64;
        let bytes = total * 4;
        if bytes > u32::MAX as u64 - 64 {
            return Err("too long for a WAV file (over 6 hours of stereo sound)".into());
        }
        let f = std::fs::File::create(path).map_err(|e| e.to_string())?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
        let mut head = Vec::with_capacity(44);
        head.extend_from_slice(b"RIFF");
        head.extend_from_slice(&(36 + bytes as u32).to_le_bytes());
        head.extend_from_slice(b"WAVEfmt ");
        head.extend_from_slice(&16u32.to_le_bytes());
        head.extend_from_slice(&1u16.to_le_bytes()); // PCM
        head.extend_from_slice(&2u16.to_le_bytes());
        head.extend_from_slice(&48000u32.to_le_bytes());
        head.extend_from_slice(&(48000u32 * 4).to_le_bytes());
        head.extend_from_slice(&4u16.to_le_bytes());
        head.extend_from_slice(&16u16.to_le_bytes());
        head.extend_from_slice(b"data");
        head.extend_from_slice(&(bytes as u32).to_le_bytes());
        w.write_all(&head).map_err(|e| e.to_string())?;
        let mut mix = Vec::new();
        let mut buf = Vec::with_capacity(4800 * 4);
        let mut pos = 0u64;
        while pos < total {
            if p.cancel.load(Ordering::Relaxed) {
                break;
            }
            let len = ((total - pos) as usize).min(4800);
            mix.resize(len * 2, 0);
            mix_block(&mut audio, &self.mixes, a48 + pos as i64, &mut mix);
            apply_gain(&mut mix, gain);
            buf.clear();
            for v in &mix {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            w.write_all(&buf).map_err(|e| e.to_string())?;
            pos += len as u64;
            p.done.store(((part.0 as u64 * total.max(1) + pos) * 1000 / (total.max(1) * part.1.max(1) as u64)) as u32, Ordering::Relaxed);
        }
        w.flush().map_err(|e| e.to_string())?;
        Ok(total)
    }

    fn run(&self, p: &ExportProgress) -> Result<u64, String> {
        if self.is_wav() {
            return self.run_wav(p);
        }
        // A format made by the graphics card is tried once per PC first; one
        // that doesn't work here becomes H.264 (and the message says so).
        let mut settings = self.settings.clone();
        if let Err(why) = super::encpick::ensure(settings.codec) {
            let was = settings.codec;
            settings.video_bitrate = was.h264_bitrate(settings.video_bitrate);
            settings.codec = crate::platform::hwenc::VideoCodec::H264;
            p.note.lock().unwrap_or_else(|e| e.into_inner()).push_str(&format!("; made in H.264: {} doesn't work on this PC's graphics card ({why})", was.label()));
        }
        let s = &settings;
        let writer = Mp4Writer::create(&self.path, s)?;
        let (num, den) = (s.fps_num as u128, s.fps_den as u128);
        let (a, b) = self.range;
        let frames = (((b - a) * num as f64 / den as f64).ceil()).max(1.0) as u64;
        let (w, h) = (s.width, s.height);
        // Social / shot: draw at the sequence size (where Vertical keys were
        // written), then fill into the output — same as the tracking preview.
        let (cw, ch) = self.compose.unwrap_or((w, h));
        let (cw, ch) = (cw & !1, ch & !1);
        let scale_out = (cw, ch) != (w, h);
        // Per-layer Fill only when composing straight into the output. With an
        // intermediate sequence frame, keys do the pan; the final Fill crops.
        let layer_fill = self.fill && !scale_out;
        let a48 = (a * 48000.0).round() as i64;
        let prof = std::env::var("TIEPHOID_PROF").is_ok();
        // Two stages in parallel: this thread encodes, a helper decodes and
        // draws the next frames (a few ahead). Frame buffers go round in a loop.
        let (tx_frame, rx_frame) = std::sync::mpsc::sync_channel::<Result<Vec<u8>, String>>(4);
        let (tx_free, rx_free) = std::sync::mpsc::channel::<Vec<u8>>();
        for _ in 0..6 {
            let _ = tx_free.send(vec![0u8; w * h * 3 / 2]);
        }
        let result = std::thread::scope(|sc| -> Result<(), String> {
            let producer = sc.spawn(move || {
                // Social (blue) keys only when exporting a shot / social area.
                super::compose::set_social_compose(self.social);
                let mut readers: HashMap<(u64, usize), Reader> = HashMap::new();
                let mut incoming = vec![0u8; cw * ch * 3 / 2];
                let mut layer = vec![0u8; cw * ch * 3 / 2];
                let mut composed = if scale_out { vec![0u8; cw * ch * 3 / 2] } else { Vec::new() };
                // The drawn layer's own transparency, when it has one.
                let alpha_buf = std::cell::RefCell::new(vec![255u8; cw * ch]);
                let has_alpha = std::cell::Cell::new(false);
                let (mut t_dec, mut t_draw) = (0f64, 0f64);
                // The graphics card's shaders, made when the first frame with
                // work on it comes (and not again if that fails).
                let mut gpu: Option<super::gpu_fx::GpuFx> = None;
                let mut gpu_failed = !self.gpu;
                let gpu_always = std::env::var_os("TIEPHOID_GPU_FX").is_some();
                let mut gpu_frames = 0u64;
                for n in 0..frames {
                    if p.cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(mut out) = rx_free.recv() else { break };
                    let t = a + (n as u128 * den) as f64 / num as f64;
                    let t0 = std::time::Instant::now();
                    let mut err = None;
                    // The tracks that show, bottom first (moved / small / see-through
                    // clips let the ones below show).
                    let layers = super::compose::layers_at(&self.clips, |c| self.tracks.get(c.track).is_some_and(|t| t.enabled), |c| !self.alpha_media.contains(&c.media), t, self.fps);
                    // A picture with its own transparency: drawn on the CPU (the card's path has no alpha yet).
                    let any_alpha = layers.iter().any(|(sh, _)| match sh {
                        Shot::One(c, _) | Shot::Fade { clip: (c, _), .. } => self.alpha_media.contains(&c.media),
                        Shot::Mix { a, b, .. } => self.alpha_media.contains(&a.0.media) || self.alpha_media.contains(&b.0.media),
                        Shot::None => false,
                    });
                    use super::transitions::{blend_i420, fade_i420, Shot};
                    // A clip's look at `t`: its own effects with the track's placed ones.
                    let fx_of = |c: &Clip| {
                        let base = super::compose::keyed_fx(c, t);
                        match self.tracks.get(c.track) {
                            Some(tr) => super::fxregion::grade_at(&base, &tr.fx, t).into_owned(),
                            None => base,
                        }
                    };
                    // Adjustment layers: each grades the picture of everything below it, once.
                    let adj = super::fxregion::adjustment_grades(&self.tracks, t);
                    // Anything beyond one plain picture goes to the card.
                    let busy = !any_alpha && (gpu_always || !adj.is_empty() || layers.len() > 1 || layers.iter().any(|(shot, xf)| !xf.is_identity() || match shot { Shot::One(c, _) => !fx_of(c).is_empty(), Shot::None => false, _ => true }));
                    if busy && gpu.is_none() && !gpu_failed {
                        // Compose size (sequence when scaling out to a social frame).
                        match super::gpu_fx::GpuFx::new(cw, ch) {
                            Ok(g) => {
                                if prof {
                                    eprintln!("export effects on {}", g.renderer());
                                }
                                gpu = Some(g);
                            }
                            Err(e) => {
                                if prof {
                                    eprintln!("export effects on the CPU ({e})");
                                }
                                gpu_failed = true;
                            }
                        }
                    }
                    let mut drawn = false;
                    let tb = std::time::Instant::now();
                    // Draw into the sequence-sized work buffer when scaling out.
                    {
                        let work: &mut [u8] = if scale_out { &mut composed } else { &mut out };
                        if let (true, Some(g)) = (busy, gpu.as_mut()) {
                            use super::gpu_fx::Slot;
                            gpu_frames += 1;
                            // Clip `c` at source time `st` into slot `s`: false if it has no frame there.
                            let mut draw = |g: &mut super::gpu_fx::GpuFx, c: &Clip, st: f64, s: Slot| -> bool {
                                match self.frame_of(&mut readers, c, st) {
                                    Ok(Some(f)) => {
                                        g.draw_fit(f, s, layer_fill);
                                        g.fx(&fx_of(c), s);
                                        true
                                    }
                                    Ok(None) => false,
                                    Err(e) => {
                                        err = Some(e);
                                        false
                                    }
                                }
                            };
                            let mut render = |g: &mut super::gpu_fx::GpuFx, shot: &Shot, s: Slot| -> bool {
                                match *shot {
                                    Shot::None => false,
                                    Shot::One(c, st) => draw(g, c, st, s),
                                    Shot::Fade { clip: (c, st), black: k } => {
                                        let d = draw(g, c, st, s);
                                        if d {
                                            g.fade(s, k);
                                        }
                                        d
                                    }
                                    Shot::Mix { a, b, kind, p } => {
                                        if !draw(g, a.0, a.1, s) {
                                            g.black(s);
                                        }
                                        if !draw(g, b.0, b.1, Slot::Incoming) {
                                            g.black(Slot::Incoming);
                                        }
                                        g.transition(kind, p, s, Slot::Incoming);
                                        true
                                    }
                                }
                            };
                            let mut pending = adj.clone();
                            for (i, (shot, xf)) in layers.iter().enumerate() {
                                // An adjustment layer between the ones below and this one: on what's drawn so far.
                                let ti = super::fxregion::shot_track(shot).unwrap_or(usize::MAX);
                                while pending.first().is_some_and(|(j, _)| *j > ti) {
                                    let (_, gfx) = pending.remove(0);
                                    if drawn {
                                        g.fx(&gfx, Slot::Out);
                                    }
                                }
                                if i == 0 && xf.is_identity() {
                                    drawn = render(g, shot, Slot::Out);
                                    continue;
                                }
                                if !drawn {
                                    g.black(Slot::Out);
                                    drawn = true;
                                }
                                if render(g, shot, Slot::Layer) {
                                    g.composite(Slot::Out, Slot::Layer, xf);
                                }
                            }
                            if !drawn {
                                g.black(Slot::Out);
                            }
                            // Adjustment layers above every clip: on the whole picture.
                            for (_, gfx) in &pending {
                                g.fx(gfx, Slot::Out);
                            }
                            if !scale_out {
                                for pt in self.title_patches(t, cw, ch) {
                                    g.patch(Slot::Out, &pt);
                                }
                            }
                            if self.burn && !scale_out {
                                let top = self.titles.iter().any(|x| t >= x.start && t < x.end && x.at_bottom(t));
                                for pt in super::captions::active_caption_patches(cw, ch, &self.captions, t, &self.cap_style, top) {
                                    g.patch(Slot::Out, &pt);
                                }
                            }
                            g.read(Slot::Out, work);
                            drawn = true;
                        } else {
                            // Draws clip `c` at source time `st` into `buf`: false if it has no frame there.
                            // A picture with its own transparency leaves it in `alpha_buf`.
                            let mut draw = |c: &Clip, st: f64, buf: &mut [u8]| -> bool {
                                match self.frame_of(&mut readers, c, st) {
                                    Ok(Some(f)) => {
                                        draw_fit(f, buf, cw, ch, layer_fill);
                                        if f.planes.len() > 3 {
                                            draw_fit_alpha(f, &mut alpha_buf.borrow_mut(), cw, ch, layer_fill);
                                            has_alpha.set(true);
                                        }
                                        super::videofx::apply_i420(&fx_of(c), buf, cw, ch);
                                        true
                                    }
                                    Ok(None) => false,
                                    Err(e) => {
                                        err = Some(e);
                                        false
                                    }
                                }
                            };
                            // One track's shot drawn full frame into `buf`.
                            let mut render = |shot: &Shot, buf: &mut [u8], incoming: &mut [u8]| -> bool {
                                match *shot {
                                    Shot::None => false,
                                    Shot::One(c, st) => draw(c, st, buf),
                                    Shot::Fade { clip: (c, st), black: k } => {
                                        let d = draw(c, st, buf);
                                        if d {
                                            fade_i420(buf, cw, ch, k);
                                        }
                                        d
                                    }
                                    Shot::Mix { a, b, kind, p } => {
                                        if !draw(a.0, a.1, buf) {
                                            black(buf, cw, ch);
                                        }
                                        if !draw(b.0, b.1, incoming) {
                                            black(incoming, cw, ch);
                                        }
                                        blend_i420(kind, p, buf, incoming, cw, ch);
                                        // (A transition shows both pictures whole.)
                                        has_alpha.set(false);
                                        true
                                    }
                                }
                            };
                            let mut pending = adj.clone();
                            for (i, (shot, xf)) in layers.iter().enumerate() {
                                has_alpha.set(false);
                                let ti = super::fxregion::shot_track(shot).unwrap_or(usize::MAX);
                                while pending.first().is_some_and(|(j, _)| *j > ti) {
                                    let (_, gfx) = pending.remove(0);
                                    if drawn {
                                        super::videofx::apply_i420(&gfx, work, cw, ch);
                                    }
                                }
                                if i == 0 && xf.is_identity() {
                                    drawn = render(shot, work, &mut incoming);
                                    // Transparent at the bottom: over black.
                                    if drawn && has_alpha.get() {
                                        layer.copy_from_slice(work);
                                        black(work, cw, ch);
                                        super::compose::composite_i420_alpha(work, &layer, Some(&alpha_buf.borrow()), xf, cw, ch);
                                    }
                                    continue;
                                }
                                if !drawn {
                                    black(work, cw, ch);
                                    drawn = true;
                                }
                                if render(shot, &mut layer, &mut incoming) {
                                    let a = has_alpha.get().then(|| alpha_buf.borrow());
                                    super::compose::composite_i420_alpha(work, &layer, a.as_deref().map(|v| v.as_slice()), xf, cw, ch);
                                }
                            }
                            if drawn {
                                for (_, gfx) in &pending {
                                    super::videofx::apply_i420(gfx, work, cw, ch);
                                }
                            }
                            if !scale_out && self.titles_show(t) {
                                if !drawn {
                                    black(work, cw, ch);
                                    drawn = true;
                                }
                                self.burn_titles(work, cw, ch, t);
                            }
                            if self.burn && !scale_out && !super::captions::active_caption_indices(&self.captions, t).is_empty() {
                                if !drawn {
                                    black(work, cw, ch);
                                    drawn = true;
                                }
                                // Out of the way of a title at the bottom; overlapping speakers stack.
                                let top = self.titles.iter().any(|x| t >= x.start && t < x.end && x.at_bottom(t));
                                super::captions::burn_active_stack(work, cw, ch, &self.captions, t, &self.cap_style, top);
                            }
                        }
                        if !drawn {
                            black(work, cw, ch);
                        }
                    }
                    // Social / shot: sequence frame → fill the output (same as tracking preview).
                    if scale_out {
                        let f = i420_as_frame(&composed, cw, ch);
                        draw_fit(&f, &mut out, w, h, true);
                        self.burn_after_fill(&mut out, w, h, t);
                    }
                    t_draw += tb.elapsed().as_secs_f64();
                    t_dec += (tb - t0).as_secs_f64();
                    let msg = match err {
                        Some(e) => Err(e),
                        None => Ok(out),
                    };
                    let stop = msg.is_err();
                    if tx_frame.send(msg).is_err() || stop {
                        break;
                    }
                }
                if prof {
                    eprintln!("{gpu_frames} of {frames} frames drawn on the graphics card");
                }
                (t_dec, t_draw)
            });
            let mut writer = writer;
            let gains = if s.audio { self.master_gains(p) } else { Vec::new() };
            let mut sets = self.sound_sources();
            let mut audio_pos: u64 = 0;
            let mut mix = Vec::new();
            let (mut t_enc, mut t_audio) = (0f64, 0f64);
            let mut written = 0u64;
            while written < frames {
                let Ok(frame) = rx_frame.recv() else { break }; // producer stopped (cancel)
                let frame = frame?;
                let t0 = std::time::Instant::now();
                writer.video(&frame, written)?;
                let _ = tx_free.send(frame);
                let t1 = std::time::Instant::now();
                // Audio up to the end of this frame.
                if s.audio {
                    let end = ((written as u128 + 1) * 48000 * den / num) as u64;
                    while audio_pos < end {
                        let len = ((end - audio_pos) as usize).min(4800);
                        mix.resize(len * 2, 0);
                        for (k, audio) in sets.iter_mut().enumerate() {
                            mix_block(audio, &self.mixes, a48 + audio_pos as i64, &mut mix);
                            apply_gain(&mut mix, gains.get(k).copied().unwrap_or(1.0));
                            writer.audio_track(k, &mix, audio_pos)?;
                        }
                        audio_pos += len as u64;
                    }
                }
                t_enc += (t1 - t0).as_secs_f64();
                t_audio += t1.elapsed().as_secs_f64();
                written += 1;
                p.done.store((written * 1000 / frames) as u32, Ordering::Relaxed);
            }
            drop(rx_frame);
            let (t_dec, t_draw) = producer.join().unwrap_or((0.0, 0.0));
            if prof {
                let f = written.max(1) as f64 * 1e-3;
                eprintln!(
                    "export per frame: plan {:.2} ms, decode + draw {:.2} ms (helper thread) | encode {:.2} ms, audio {:.2} ms (main)",
                    t_dec / f,
                    t_draw / f,
                    t_enc / f,
                    t_audio / f
                );
            }
            if !p.cancel.load(Ordering::Relaxed) {
                writer.finish()?;
            }
            Ok(())
        });
        result?;
        Ok(frames)
    }
}

/// Decoder lane per video clip: two per track, alternating along it (so
/// layered tracks and both sides of a cut each read forwards on their own).
fn lanes_of(clips: &[Clip]) -> HashMap<u64, usize> {
    let mut by_track: HashMap<usize, Vec<&Clip>> = HashMap::new();
    for c in clips.iter().filter(|c| c.kind == TrackKind::Video) {
        by_track.entry(c.track).or_default().push(c);
    }
    let mut out = HashMap::new();
    for (track, v) in by_track.iter_mut() {
        v.sort_by(|a, b| a.start.total_cmp(&b.start));
        for (i, c) in v.iter().enumerate() {
            out.insert(c.id, track * 2 + i % 2);
        }
    }
    out
}

/// Mix the audio sources over `out.len() / 2` frames from timeline frame `pos` (48 kHz),
/// each scaled by its track's fader, pan and level points.
/// The loudness pass's gain on a mixed block (1.0 leaves it exactly as it is).
fn apply_gain(mix: &mut [i16], g: f32) {
    if (g - 1.0).abs() > 1e-6 {
        for v in mix.iter_mut() {
            *v = (*v as f32 * g).round().clamp(-32768.0, 32767.0) as i16;
        }
    }
}

pub fn mix_block(sources: &mut [Source], mixes: &[super::audio::TrackMix], pos: i64, out: &mut [i16]) {
    let n = out.len() / 2;
    let mut acc = vec![0f32; n * 2];
    let mut tmp = vec![0i16; n * 2];
    let mut fbuf = vec![0f32; n * 2];
    let (b0, b1) = (pos, pos + n as i64);
    for s in sources.iter_mut() {
        let (c0, c1) = (s.start, s.start + s.len);
        let (lo, hi) = (b0.max(c0), b1.min(c1));
        if lo >= hi {
            continue;
        }
        let k = (hi - lo) as usize;
        s.read_fx(lo, &mut tmp, &mut fbuf[..k * 2]);
        let o = ((lo - b0) * 2) as usize;
        let mut g = [1.0f32, 1.0];
        for (i, (m, v)) in acc[o..o + k * 2].iter_mut().zip(&fbuf[..k * 2]).enumerate() {
            if i % 128 == 0 {
                let tt = (lo + (i / 2) as i64) as f64 / 48000.0;
                g = super::audio::gains_at(mixes, s.track, tt);
                let e = super::audio::env_gains(&s.env, tt);
                g = [g[0] * e[0], g[1] * e[1]];
            }
            *m += *v * 32768.0 * g[i & 1];
        }
    }
    for (o, v) in out.iter_mut().zip(&acc) {
        *o = v.clamp(-32768.0, 32767.0) as i16;
    }
}

fn black(out: &mut [u8], w: usize, h: usize) {
    out[..w * h].fill(16);
    out[w * h..].fill(128);
}

/// Wrap a packed I420 buffer as a Frame so `draw_fit` can fill it into another size
/// (shot export: sequence picture → vertical output).
fn i420_as_frame(buf: &[u8], w: usize, h: usize) -> Frame {
    use crate::media::av1_decode::Plane;
    let y = w * h;
    let c = (w / 2) * (h / 2);
    let plane = |data: &[u8], pw: usize, ph: usize| Plane {
        data: data.iter().map(|&v| v as u16).collect(),
        stride: pw,
        width: pw,
        height: ph,
    };
    Frame {
        planes: vec![plane(&buf[..y], w, h), plane(&buf[y..y + c], w / 2, h / 2), plane(&buf[y + c..y + 2 * c], w / 2, h / 2)],
        width: w,
        height: h,
        bit_depth: 8,
        sub_x: true,
        sub_y: true,
    }
}

/// Draw `f` scaled to fit inside w x h (aspect kept, black bars), as I420.
pub(crate) fn draw_fit(f: &Frame, out: &mut [u8], w: usize, h: usize, fill: bool) {
    let (fw, fh) = (f.width.max(1), f.height.max(1));
    // Fill: the middle of the picture in the frame's shape (crop), scaled to all of it.
    // Else: fitted size, even, centred on even offsets.
    let (cx, cy, cw, ch) = if !fill {
        (0, 0, fw, fh)
    } else if fw * h > fh * w {
        let cw = (fh * w / h).clamp(2, fw) & !1;
        (((fw - cw) / 2) & !1, 0, cw, fh)
    } else {
        let ch = (fw * h / w).clamp(2, fh) & !1;
        (0, ((fh - ch) / 2) & !1, fw, ch)
    };
    let (dw, dh) = if fill { (w, h) } else if fw * h > fh * w { (w, (w * fh / fw) & !1) } else { ((h * fw / fh) & !1, h) };
    let (ox, oy) = (((w - dw) / 2) & !1, ((h - dh) / 2) & !1);
    if dw != w || dh != h {
        black(out, w, h);
    }
    let shift = f.bit_depth.saturating_sub(8) as u32;
    let planes = [(0usize, w, h, ox, oy, dw, dh), (w * h, w / 2, h / 2, ox / 2, oy / 2, dw / 2, dh / 2), (w * h + (w / 2) * (h / 2), w / 2, h / 2, ox / 2, oy / 2, dw / 2, dh / 2)];
    for (pi, &(base, stride, _ph, x0, y0, pw, ph)) in planes.iter().enumerate() {
        let src = &f.planes[pi];
        // Visible size (planes can be padded, e.g. 1088 rows for 1080p H.264).
        // Chroma planes as the frame has them: halved for 4:2:0, full width for 4:4:4 / 4:4:0, full height for 4:2:2 / 4:4:4.
            let (csx, csy) = (f.sub_x as usize, f.sub_y as usize);
            let (sw, sh) = if pi == 0 { (fw, fh) } else { ((fw + csx) >> csx, (fh + csy) >> csy) };
        let (sw, sh) = (sw.min(src.width).max(1), sh.min(src.height).max(1));
        // The part of the plane used (all of it unless filling).
        let (ox_s, oy_s, sw, sh) = if pi == 0 { (cx, cy, cw.min(sw), ch.min(sh)) } else { (cx >> csx, cy >> csy, (cw >> csx).min(sw).max(1), (ch >> csy).min(sh).max(1)) };
        let same = sw == pw && sh == ph && ox_s == 0 && oy_s == 0;
        for y in 0..ph {
            let row = &mut out[base + (y0 + y) * stride + x0..base + (y0 + y) * stride + x0 + pw];
            if same {
                let s = &src.data[y * src.stride..y * src.stride + pw];
                for (d, v) in row.iter_mut().zip(s) {
                    *d = (*v >> shift).min(255) as u8;
                }
                continue;
            }
            // Bilinear (16.16 fixed point, pixel centres).
            let fy = (((y as u64 * 2 + 1) * sh as u64 * 65536) / (ph as u64 * 2)).saturating_sub(32768);
            let (y0s, wy) = (((fy >> 16) as usize).min(sh - 1) + oy_s, (fy & 0xFFFF) as u32);
            let y1s = (y0s + 1).min(oy_s + sh - 1);
            for (x, d) in row.iter_mut().enumerate() {
                let fx = (((x as u64 * 2 + 1) * sw as u64 * 65536) / (pw as u64 * 2)).saturating_sub(32768);
                let (x0s, wx) = (((fx >> 16) as usize).min(sw - 1) + ox_s, (fx & 0xFFFF) as u32);
                let x1s = (x0s + 1).min(ox_s + sw - 1);
                let px = |xx: usize, yy: usize| (src.data[yy * src.stride + xx] >> shift) as u32;
                let top = px(x0s, y0s) * (65536 - wx) + px(x1s, y0s) * wx;
                let bot = px(x0s, y1s) * (65536 - wx) + px(x1s, y1s) * wx;
                let v = ((top >> 8) as u64 * (65536 - wy) as u64 + (bot >> 8) as u64 * wy as u64 + (1 << 23)) >> 24;
                *d = v.min(255) as u8;
            }
        }
    }
}

/// A video read forwards for making a proxy (the export's own reader).
pub struct FrameReader(Reader);

impl FrameReader {
    /// The next picture is found afresh (decoding on from there, going forwards).
    pub fn restart(&mut self) {
        let r = &mut self.0;
        (r.cur, r.next, r.eof) = (None, None, false);
        r.back.clear();
    }

    pub fn open(path: &std::path::Path, stream: usize, codec: Codec) -> Result<FrameReader, String> {
        Ok(FrameReader(Reader::open(path, stream, codec)?))
    }

    /// The picture showing at `t`; None once `t` is past the last one.
    pub fn frame_at(&mut self, t: f64) -> Result<Option<&Frame>, String> {
        let r = &mut self.0;
        let got = r.frame_at(t)?.is_some();
        // (Going backwards the picture comes from the back buffer, not `cur`.)
        let last = r.cur.as_ref().map(|c| c.0);
        if !got || r.back.is_empty() && r.eof && r.next.is_none() && last.is_none_or(|p| t > p + 0.25) {
            return Ok(None);
        }
        // (Again for the borrow: nothing is read the second time.)
        r.frame_at(t)
    }
}

/// `draw_fit` for proxies: the whole picture in w x h.
/// The alpha plane of `f` (its fourth) placed as `draw_fit` places the
/// picture: w x h, 0 (clear) .. 255 (solid), clear outside the picture.
fn draw_fit_alpha(f: &Frame, out: &mut [u8], w: usize, h: usize, fill: bool) {
    let Some(ap) = f.planes.get(3) else { return };
    let (fw, fh) = (f.width.max(1), f.height.max(1));
    let (cx, cy, cw, ch) = if !fill {
        (0, 0, fw, fh)
    } else if fw * h > fh * w {
        let cw = (fh * w / h).clamp(2, fw) & !1;
        (((fw - cw) / 2) & !1, 0, cw, fh)
    } else {
        let ch = (fw * h / w).clamp(2, fh) & !1;
        (0, ((fh - ch) / 2) & !1, fw, ch)
    };
    let (dw, dh) = if fill { (w, h) } else if fw * h > fh * w { (w, (w * fh / fw) & !1) } else { ((h * fw / fh) & !1, h) };
    let (ox, oy) = (((w - dw) / 2) & !1, ((h - dh) / 2) & !1);
    let shift = f.bit_depth.saturating_sub(8) as u32;
    out[..w * h].fill(0);
    for y in 0..dh {
        let sy = (cy + y * ch / dh.max(1)).min(ap.height.saturating_sub(1));
        for x in 0..dw {
            let sx = (cx + x * cw / dw.max(1)).min(ap.width.saturating_sub(1));
            out[(oy + y) * w + ox + x] = (ap.data[sy * ap.stride + sx] >> shift).min(255) as u8;
        }
    }
}

pub fn draw_fit_pub(f: &Frame, out: &mut [u8], w: usize, h: usize) {
    draw_fit(f, out, w, h, false);
}

/// Media files kept open from one picture to the next.
#[derive(Default)]
pub struct Readers(HashMap<(u64, usize), Reader>);

/// Reads one file's video forwards, seeking only when the time jumps.
/// Going backwards (reversed clips) it decodes half a second at a time and
/// hands those frames out last first.
struct Reader {
    src: Box<dyn FrameSource>,
    cur: Option<(f64, Frame)>,
    next: Option<(f64, Frame)>,
    eof: bool,
    /// Frames for going backwards, in display order, complete up to `back_to`.
    back: Vec<(f64, Frame)>,
    back_to: f64,
}

/// How much video one backwards step decodes (seconds).
const BACK_SPAN: f64 = 0.5;

/// Decoded frames in display order.
trait FrameSource {
    fn seek(&mut self, t: f64) -> Result<(), String>;
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String>;
}

impl FrameSource for media::hevc_source::HevcSource {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        media::hevc_source::HevcSource::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        media::hevc_source::HevcSource::next(self)
    }
}

impl FrameSource for media::av1_source::Av1Source {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        media::av1_source::Av1Source::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        media::av1_source::Av1Source::next(self)
    }
}

impl FrameSource for media::vp9_source::Vp9Source {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        media::vp9_source::Vp9Source::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        media::vp9_source::Vp9Source::next(self)
    }
}

impl FrameSource for media::mpeg2::Mpeg2Source {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        media::mpeg2::Mpeg2Source::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        media::mpeg2::Mpeg2Source::next(self)
    }
}

impl FrameSource for media::mjpeg::MjpegSource {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        media::mjpeg::MjpegSource::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        media::mjpeg::MjpegSource::next(self)
    }
}

impl FrameSource for HwReader {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        HwReader::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        Ok(HwReader::next(self)?.map(|(t, f, _)| (t, f)))
    }
}

/// Pictures put into the colours exports are written in.
struct Recoloured {
    src: Box<dyn FrameSource>,
    color: media::video::ColorParams,
}

impl FrameSource for Recoloured {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        self.src.seek(t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        let mut f = self.src.next()?;
        if let Some((_, f)) = &mut f {
            media::video::to_export_color(f, &self.color);
        }
        Ok(f)
    }
}

/// Tiephoid's own decoder for a video stream.
fn own_source(path: &std::path::Path, stream: usize, codec: Codec) -> Result<Box<dyn FrameSource>, String> {
    Ok(match codec {
        Codec::H264 => Box::new(H264Source::open(path, stream)?),
        Codec::Hevc => Box::new(media::hevc_source::HevcSource::open(path, stream)?),
        Codec::Av1 => Box::new(media::av1_source::Av1Source::open(path, stream)?),
        Codec::Vp9 | Codec::Vp8 => Box::new(media::vp9_source::Vp9Source::open(path, stream)?),
        Codec::Mjpeg => Box::new(media::mjpeg::MjpegSource::open(path, stream)?),
        Codec::Mpeg2 => Box::new(media::mpeg2::Mpeg2Source::open(path, stream)?),
        _ => return Err(format!("no decoder of its own for {}", codec.name())),
    })
}

type OpenSource = Box<dyn Fn() -> Result<Box<dyn FrameSource>, String>>;

/// The graphics card's decoder; when it stops on the way (a video that
/// changes its size, the driver gone), our own carries on from there.
struct Card {
    src: Box<dyn FrameSource>,
    /// None once it has taken over.
    own: Option<OpenSource>,
    /// Where reading began, and the last frame given since.
    from: f64,
    last: Option<f64>,
}

impl Card {
    /// Our own decoder at the place reached; the card's error if there is none.
    fn take_over(&mut self, error: String) -> Result<(), String> {
        let Some(own) = self.own.take() else { return Err(error) };
        self.src = own().map_err(|_| error)?;
        self.src.seek(self.last.unwrap_or(self.from))
    }
}

impl FrameSource for Card {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        (self.from, self.last) = (t, None);
        self.src.seek(t).or_else(|e| self.take_over(e))
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        loop {
            match self.src.next() {
                // (Our own begins again at the key frame before.)
                Ok(Some(f)) if self.last.is_some_and(|l| f.0 <= l + 1e-6) => {}
                Ok(f) => {
                    self.last = f.as_ref().map(|f| f.0).or(self.last);
                    return Ok(f);
                }
                Err(e) => self.take_over(e)?,
            }
        }
    }
}

impl Reader {
    fn open(path: &std::path::Path, stream: usize, codec: Codec) -> Result<Reader, String> {
        // The GPU's decoder when there is one (fast), else Tiephoid's own.
        let info = media::probe(path).map_err(|e| e.to_string())?;
        let v = info.streams.get(stream).ok_or("no video stream")?;
        // A VP9 picture with transparency: Tiephoid's own decoder (graphics cards drop the alpha).
        // VP8 and MPEG-2 always, and Motion JPEG (Windows' reader gives its colours another range).
        let opened = if matches!(codec, Codec::Mjpeg | Codec::Vp8 | Codec::Mpeg2) || (v.alpha && codec == Codec::Vp9) { Err("our own".to_string()) } else { HwReader::open(path, v.width as usize, v.height as usize) };
        let src: Box<dyn FrameSource> = match opened {
            Ok(r) => {
                let path = path.to_path_buf();
                Box::new(Card { src: Box::new(r), own: Some(Box::new(move || own_source(&path, stream, codec))), from: 0.0, last: None })
            }
            Err(e) if !matches!(codec, Codec::H264 | Codec::Hevc | Codec::Av1 | Codec::Vp9 | Codec::Vp8 | Codec::Mjpeg | Codec::Mpeg2) => return Err(format!("{}: {e}", path.display())),
            Err(_) => own_source(path, stream, codec)?,
        };
        let color = media::video::stream_color(&info, stream).map_err(|e| e.to_string())?;
        let src = if color == media::video::export_color() { src } else { Box::new(Recoloured { src, color }) };
        Ok(Reader { src, cur: None, next: None, eof: false, back: Vec::new(), back_to: f64::NEG_INFINITY })
    }

    /// The source frame showing at `t` (the last one starting at or before it).
    fn frame_at(&mut self, t: f64) -> Result<Option<&Frame>, String> {
        // Going backwards: from the buffer, refilled below it as needed.
        let in_back = |r: &Reader| r.back.first().is_some_and(|f| t >= f.0 - 1e-6) && t <= r.back_to + 1e-6;
        let behind = self.cur.as_ref().is_some_and(|c| t < c.0 - 1e-6) || self.back.first().is_some_and(|f| t < f.0 - 1e-6);
        if !in_back(self) && behind {
            self.fill_back(t)?;
        }
        if in_back(self) {
            let i = self.back.partition_point(|f| f.0 <= t + 1e-6);
            return Ok(self.back.get(i.saturating_sub(1)).map(|f| &f.1));
        }
        self.back.clear();
        let behind = self.cur.as_ref().is_some_and(|c| t < c.0 - 1e-6);
        let far = self.cur.as_ref().is_some_and(|c| t > c.0 + 3.0);
        if self.cur.is_none() && self.next.is_none() && !self.eof || behind || far {
            self.src.seek(t)?;
            self.cur = None;
            self.next = None;
            self.eof = false;
        }
        loop {
            if self.next.is_none() && !self.eof {
                self.next = self.src.next()?;
                if self.next.is_none() {
                    self.eof = true;
                }
            }
            match &self.next {
                Some((pts, _)) if *pts <= t + 1e-6 => self.cur = self.next.take(),
                _ => break,
            }
        }
        Ok(self.cur.as_ref().map(|c| &c.1))
    }

    /// Decode the half second up to `t` into the backwards buffer (with the
    /// frame before it, which shows at its start).
    fn fill_back(&mut self, t: f64) -> Result<(), String> {
        let lo = (t - BACK_SPAN).max(0.0);
        self.src.seek(lo)?;
        self.cur = None;
        self.next = None;
        self.eof = false;
        self.back.clear();
        let mut before: Option<(f64, Frame)> = None;
        loop {
            match self.src.next()? {
                Some((pts, _)) if pts > t + 1e-6 => break,
                Some(f) if f.0 < lo - 1e-6 => before = Some(f),
                Some(f) => {
                    if let Some(b) = before.take() {
                        self.back.push(b);
                    }
                    self.back.push(f);
                }
                None => {
                    self.eof = true;
                    break;
                }
            }
        }
        if let Some(b) = before.take() {
            self.back.push(b);
        }
        self.back_to = t;
        // The next forward request seeks afresh.
        self.eof = false;
        Ok(())
    }
}

/// H.264 with Tiephoid's own decoder, frames put into display order.
struct H264Source {
    dmx: Box<dyn media::Demuxer>,
    dec: H264Decoder,
    stream: usize,
    look: VecDeque<media::Packet>,
    ready: Vec<(f64, Frame)>,
    eof: bool,
}

impl H264Source {
    fn open(path: &std::path::Path, stream: usize) -> Result<H264Source, String> {
        let dmx = media::open(path).map_err(|e| e.to_string())?;
        let extra = dmx.info().streams.get(stream).map(|s| s.extradata.clone()).ok_or("no video stream")?;
        Ok(H264Source { dmx, dec: H264Decoder::new(&extra)?, stream, look: VecDeque::new(), ready: Vec::new(), eof: false })
    }
}

impl FrameSource for H264Source {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.dec.reset();
        self.look.clear();
        self.ready.clear();
        self.eof = false;
        // Start at the first key frame the demuxer gives us.
        loop {
            match self.dmx.next_packet().map_err(|e| e.to_string())? {
                None => {
                    self.eof = true;
                    return Ok(());
                }
                Some(p) if p.stream == self.stream && p.key => {
                    self.look.push_back(p);
                    return Ok(());
                }
                Some(_) => {}
            }
        }
    }

    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        loop {
            while !self.eof && self.look.len() < 16 {
                match self.dmx.next_packet().map_err(|e| e.to_string())? {
                    None => self.eof = true,
                    Some(p) if p.stream == self.stream => self.look.push_back(p),
                    Some(_) => {}
                }
            }
            // A decoded frame is final once no packet still to decode can come before it.
            let pending = self.look.iter().map(|p| p.pts.max(0.0)).fold(f64::INFINITY, f64::min);
            if let Some(i) = (0..self.ready.len()).filter(|&i| self.ready[i].0 < pending).min_by(|&x, &y| self.ready[x].0.total_cmp(&self.ready[y].0)) {
                return Ok(Some(self.ready.swap_remove(i)));
            }
            let Some(p) = self.look.pop_front() else {
                return Ok(None);
            };
            // A picture that fails to decode is skipped.
            if let Ok(Some((f, _))) = self.dec.decode(&p.data) {
                self.ready.push((p.pts.max(0.0), f));
            }
        }
    }
}

/// Where an export is written until it is complete: "name.part.ext" beside
/// the target (the extension kept, so the file's type is still known).
fn part_path(target: &std::path::Path) -> PathBuf {
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "export".into());
    let ext = target.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    target.with_file_name(if ext.is_empty() { format!("{stem}.part") } else { format!("{stem}.part.{ext}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two sound tracks: an .srt each with its speakers' lines (and lines
    /// without a speaker); burning keeps only the chosen track's.
    #[test]
    fn each_sound_track_gets_its_own_subtitles() {
        use super::super::captions::Caption;
        use super::super::editor::TrackKind;
        let mut ed = Editor::default();
        (ed.width, ed.height) = (1280, 720);
        for who in ["Jimmy", "Austin", "Tommy", "Gabe"] {
            ed.add_track(TrackKind::Audio, who);
        }
        let line = |t: f64, text: &str, who: &str| Caption { start: t, end: t + 2.0, text: text.into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: who.into() };
        ed.captions = vec![line(1.0, "Hello", "Jimmy"), line(4.0, "Howzit", "Tommy"), line(7.0, "Music", ""), line(10.0, "Hi", "Austin"), line(13.0, "Lekker", "Gabe")];
        let dir = std::env::temp_dir().join(format!("tie-subs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut job = ExportJob::from_editor(&ed, dir.join("Trip.mp4"), (0.0, 20.0), 1280, 720, Quality::Small).unwrap();
        // One file with every line when there is one sound track.
        let one = job.subtitle_files();
        assert_eq!((one.len(), one[0].1.len()), (1, 5));
        assert_eq!(file_name_of(&one[0].0), "Trip.srt");
        job.settings.audio = true;
        let speakers = |names: &[&str]| job.tracks.iter().map(|t| t.kind != TrackKind::Audio || names.contains(&t.label.as_str())).collect::<Vec<bool>>();
        let sets = vec![("English".to_string(), speakers(&["Jimmy", "Austin"])), ("Afrikaans".to_string(), speakers(&["Tommy", "Gabe"]))];
        job.set_sound_sets(sets);
        let files = job.subtitle_files();
        let texts = |k: usize| files[k].1.iter().map(|c| c.text.as_str()).collect::<Vec<_>>();
        assert_eq!(file_name_of(&files[0].0), "Trip.English.srt");
        assert_eq!(file_name_of(&files[1].0), "Trip.Afrikaans.srt");
        assert_eq!(texts(0), ["Hello", "Music", "Hi"]);
        assert_eq!(texts(1), ["Howzit", "Music", "Lekker"]);
        job.burn_only(1);
        assert_eq!(job.captions.iter().map(|c| c.text.as_str()).collect::<Vec<_>>(), ["Howzit", "Music", "Lekker"]);
    }

    fn file_name_of(p: &std::path::Path) -> String {
        p.file_name().unwrap().to_string_lossy().into_owned()
    }

    /// Shot export path: a sequence frame with the subject already centred
    /// (as Vertical / Zoom keys do), then filled into 9:16, keeps that centre
    /// — not a raw center-crop of the un-panned source.
    #[test]
    fn compose_then_fill_keeps_centred_subject() {
        let (sw, sh) = (160usize, 90usize);
        let mut seq = vec![16u8; sw * sh * 3 / 2];
        // Bright band at the sequence centre (after social pan would put the subject here).
        for y in 0..sh {
            for x in 70..90 {
                seq[y * sw + x] = 220;
            }
        }
        seq[sw * sh..].fill(128);
        let f = i420_as_frame(&seq, sw, sh);
        let (ow, oh) = (54usize, 96usize);
        let mut out = vec![0u8; ow * oh * 3 / 2];
        draw_fit(&f, &mut out, ow, oh, true);
        let mid = out[oh / 2 * ow + ow / 2];
        assert!(mid > 180, "centred subject survives sequence→vertical fill: {mid}");
        // A job that scales out must carry compose size.
        let mut ed = Editor::default();
        ed.width = 1280;
        ed.height = 720;
        let dir = std::env::temp_dir().join(format!("tie-compose-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let mut job = ExportJob::from_editor(&ed, dir.join("x.mp4"), (0.0, 0.1), 1080, 1920, Quality::Small).unwrap();
        job.social = true;
        job.fill = true;
        job.compose = Some((1280, 720));
        assert_eq!(job.compose, Some((1280, 720)));
        // A long burned caption fits the vertical frame: nothing at its sides.
        job.burn = true;
        job.captions = vec![super::super::captions::Caption { start: 0.0, end: 1.0, text: "Okay, see with that, what are we going to do now then?".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        let pic = job.compose_i420_at(0.05).unwrap();
        // It stays clear of what the apps draw over it, in the middle of what is left.
        let clear = |pic: &[u8], what: &str| {
            let lit: Vec<(usize, usize)> = (0..1080 * 1920).filter(|&i| pic[i] > 150).map(|i| (i % 1080, i / 1080)).collect();
            assert!(!lit.is_empty(), "{what} shows");
            let (x0, x1) = (lit.iter().map(|p| p.0).min().unwrap(), lit.iter().map(|p| p.0).max().unwrap());
            let (y0, y1) = (lit.iter().map(|p| p.1).min().unwrap(), lit.iter().map(|p| p.1).max().unwrap());
            assert!(x0 >= 60 && x1 < 900 && y0 >= 250 && y1 < 1440, "{what}: {x0}..{x1} x {y0}..{y1}");
            (x0, x1)
        };
        let (x0, x1) = clear(&pic, "the caption");
        assert!(((x0 + x1) as i32 / 2 - 480).abs() < 12, "centred: {x0}..{x1}");
        // A word wider than the frame, and every ready-made look.
        job.captions[0].text = "Supercalifragilisticexpialidocious".into();
        for (name, st) in super::super::captions::style_presets() {
            job.cap_style = st;
            clear(&job.compose_i420_at(0.05).unwrap(), name);
            job.captions[0].top = true;
            clear(&job.compose_i420_at(0.05).unwrap(), name);
            job.captions[0].top = false;
        }
        // Titles made for the wide frame: whole, and clear too.
        job.burn = false;
        for d in super::super::design::builtin_presets() {
            let len = d.len;
            job.titles = vec![super::super::titles::Title { start: 0.0, end: len, design: d.clone() }];
            job.fits = Default::default();
            clear(&job.compose_i420_at(len / 2.0).unwrap(), &d.name);
        }
        // A widescreen export draws them just as before.
        let mut wide = ExportJob::from_editor(&ed, dir.join("y.mp4"), (0.0, 0.1), 1280, 720, Quality::Small).unwrap();
        let d = super::super::design::builtin_presets()[1].clone();
        wide.titles = vec![super::super::titles::Title { start: 0.0, end: d.len, design: d.clone() }];
        let (a, b) = (wide.title_patches(2.0, 1280, 720), super::super::design::render(&d, 2.0, 1280, 720));
        assert!(a.len() == b.len() && a.iter().zip(&b).all(|(p, q)| (p.x, p.y, p.w, p.h) == (q.x, q.y, q.w, q.h)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Empty timeline still: black PNG and JPEG at the sequence size.
    #[test]
    fn still_export_writes_png_and_jpeg() {
        let mut ed = Editor::default();
        ed.width = 64;
        ed.height = 48;
        let dir = std::env::temp_dir().join(format!("tie-still-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let png_path = dir.join("frame.png");
        let jpg_path = dir.join("frame.jpg");
        ExportJob::from_editor_still(&ed, png_path.clone(), 0.0).unwrap().write_still().unwrap();
        ExportJob::from_editor_still(&ed, jpg_path.clone(), 0.0).unwrap().write_still().unwrap();
        let png = std::fs::read(&png_path).unwrap();
        let jpg = std::fs::read(&jpg_path).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        let d = crate::media::png::decode(&png).unwrap();
        assert_eq!((d.w, d.h), (64, 48));
        // Limited-range black → near-zero RGB after BT.709 convert.
        let mean = d.px.iter().map(|p| ((p >> 16) & 255) as u64 + ((p >> 8) & 255) as u64 + (p & 255) as u64).sum::<u64>() / (d.px.len() as u64 * 3);
        assert!(mean < 8, "near-black still, mean {mean}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fill: a widescreen picture in a vertical frame shows its middle,
    /// edge to edge (no bars); fit keeps it all with bars.
    #[test]
    fn fill_crops_to_the_frame_shape() {
        use crate::media::av1_decode::Plane;
        let (fw, fh) = (192usize, 108usize);
        // Luma = the column (0..191), so we can see which part shows.
        let y: Vec<u16> = (0..fw * fh).map(|i| (i % fw) as u16).collect();
        let c = vec![128u16; (fw / 2) * (fh / 2)];
        let f = Frame {
            planes: vec![Plane { data: y, stride: fw, width: fw, height: fh }, Plane { data: c.clone(), stride: fw / 2, width: fw / 2, height: fh / 2 }, Plane { data: c, stride: fw / 2, width: fw / 2, height: fh / 2 }],
            width: fw,
            height: fh,
            bit_depth: 8,
            sub_x: true,
            sub_y: true,
        };
        let (w, h) = (54usize, 96usize);
        let mut out = vec![0u8; w * h * 3 / 2];
        draw_fit(&f, &mut out, w, h, true);
        // Top and bottom rows have picture (no bars); the columns come from the middle.
        assert!(out[0] > 40 && out[(h - 1) * w] > 40, "no black bar: {} {}", out[0], out[(h - 1) * w]);
        let (left, right) = (out[h / 2 * w], out[h / 2 * w + w - 1]);
        assert!(left > 60 && right < 135 && left < right, "the middle third: {left}..{right}");
        // Fit: bars above and below.
        draw_fit(&f, &mut out, w, h, false);
        assert!(out[0] < 20, "a bar on top when fitting: {}", out[0]);
    }

    /// Reading backwards (reversed clips) gives the same pictures as reading
    /// forwards, for every frame time. Skipped without the sample.
    #[test]
    fn reading_backwards_matches_forwards() {
        for (file, codec, from) in [("../samples/Cinestudy Project 1 Shot 01.mp4", Codec::H264, 3.0), ("../samples/Sample_1.mkv", Codec::Av1, 20.0)] {
            let p = std::path::Path::new(file);
            if !p.exists() {
                continue;
            }
            let info = media::probe(p).unwrap();
            let v = info.video().unwrap().clone();
            let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
            let times: Vec<f64> = (0..(1.6 * fps) as usize).map(|i| from + (i as f64 + 0.5) / fps).collect();
            let hash = |f: &Frame| f.to_yuv8().iter().fold(0u64, |h, b| h.wrapping_mul(31).wrapping_add(*b as u64));
            let mut fwd = Reader::open(p, v.index, codec).unwrap();
            let want: Vec<u64> = times.iter().map(|&t| hash(fwd.frame_at(t).unwrap().unwrap())).collect();
            let mut back = Reader::open(p, v.index, codec).unwrap();
            for (i, &t) in times.iter().enumerate().rev() {
                assert_eq!(hash(back.frame_at(t).unwrap().unwrap()), want[i], "{file} at {t:.3}");
            }
            let distinct = want.iter().collect::<std::collections::HashSet<_>>().len();
            assert!(distinct > 1, "{file}: the pictures change ({distinct} distinct of {})", want.len());
        }
    }

    /// A card that stops in the middle, or when seeking: the frames go on, each once.
    #[test]
    fn an_export_carries_on_when_the_card_stops() {
        /// A frame every second for 10 s, a key frame every 4; stops after `left` calls.
        struct Fake { at: i32, left: i32 }
        impl Fake {
            fn call(&mut self) -> Result<(), String> {
                self.left -= 1;
                if self.left < 0 { Err("stopped".into()) } else { Ok(()) }
            }
        }
        impl FrameSource for Fake {
            fn seek(&mut self, t: f64) -> Result<(), String> {
                self.at = t as i32 / 4 * 4;
                self.call()
            }
            fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
                self.call()?;
                self.at += 1;
                Ok((self.at <= 10).then(|| (self.at as f64 - 1.0, Frame { planes: Vec::new(), width: 0, height: 0, bit_depth: 8, sub_x: true, sub_y: true })))
            }
        }
        let card = |left, own: bool| {
            let own: OpenSource = Box::new(move || if own { Ok(Box::new(Fake { at: 0, left: 99 })) } else { Err("none".into()) });
            Card { src: Box::new(Fake { at: 0, left }), own: Some(own), from: 0.0, last: None }
        };
        let rest = |c: &mut Card| std::iter::from_fn(|| c.next().unwrap()).map(|f| f.0 as i32).collect::<Vec<_>>();
        for left in 0..12 {
            assert_eq!(rest(&mut card(left, true)), (0..10).collect::<Vec<_>>(), "stopping after {left}");
            let mut c = card(left, true);
            c.seek(6.0).unwrap();
            assert_eq!(rest(&mut c), (4..10).collect::<Vec<_>>(), "after a seek, stopping after {left}");
        }
        assert_eq!(card(0, false).next().err().unwrap(), "stopped");
    }

    /// TIEPHOID_VA_FILES=<H.264 / HEVC / VP9 / AV1 files, ':' between them>, on Linux with a
    /// graphics card (and TIEPHOID_VA=1): from the start and after seeks to
    /// and fro, the card's pictures and our own decoder's are, to the last
    /// sample, those of the whole file decoded in one go. TIEPHOID_VA_WHOLE=1:
    /// only the whole file, once each (conformance streams).
    #[cfg(target_os = "linux")]
    #[test]
    fn the_cards_pictures_are_exactly_ours() {
        use std::hash::{Hash, Hasher};
        type Seen = Vec<(i64, u64)>;
        let Ok(files) = std::env::var("TIEPHOID_VA_FILES") else { return };
        fn take(r: &mut dyn FrameSource, n: usize) -> Seen {
            let mut out = Vec::new();
            while out.len() < n {
                let Some((t, f)) = r.next().unwrap() else { break };
                let mut h = std::collections::hash_map::DefaultHasher::new();
                f.bit_depth.hash(&mut h);
                // (The picture itself: our AV1 decoder's planes reach beyond it.)
                (f.width, f.height).hash(&mut h);
                for (i, p) in f.planes.iter().enumerate() {
                    let (sx, sy) = if i > 0 { (f.sub_x as usize, f.sub_y as usize) } else { (0, 0) };
                    let (w, rows) = ((f.width + sx) >> sx, (f.height + sy) >> sy);
                    p.data.chunks(p.stride).take(rows).for_each(|r| r[..w].hash(&mut h));
                }
                out.push(((t * 1000.0).round() as i64, h.finish()));
            }
            out
        }
        for file in files.split(':') {
            let p = std::path::Path::new(file);
            let info = media::probe(p).unwrap();
            let v = info.video().unwrap().clone();
            let parts = [0.0, 0.8, 0.1, 0.5, 0.45, 0.99, 0.0].map(|x| x * info.duration);
            let after_seeks = |r: &mut dyn FrameSource| -> Vec<Seen> {
                parts.iter().map(|t| { r.seek(*t).unwrap(); take(r, 25) }).collect()
            };
            let own = || own_source(p, v.index, v.codec).unwrap();
            // (The card first, on its own: WSL's driver crashes under load, with ffmpeg too.)
            let mut hw = HwReader::open(p, v.width as usize, v.height as usize).unwrap();
            if std::env::var_os("TIEPHOID_VA_WHOLE").is_some() {
                // (As an export reads it: with our own decoder when the card stops on the way.)
                let (file, stream, codec) = (p.to_path_buf(), v.index, v.codec);
                let mut hw = Card { src: Box::new(hw), own: Some(Box::new(move || own_source(&file, stream, codec))), from: 0.0, last: None };
                let (card, ours) = (take(&mut hw, usize::MAX), take(&mut *own(), usize::MAX));
                if hw.own.is_none() {
                    eprintln!("our own decoder took over");
                }
                drop(hw);
                let wrong: Vec<i64> = ours.iter().filter(|p| !card.contains(p)).map(|p| p.0).collect();
                eprintln!("whole: {} pictures, {} only from the card, wrong {} {:?}", ours.len(), card.len() - ours.len().min(card.len()), wrong.len(), &wrong[..wrong.len().min(5)]);
                assert!(!ours.is_empty() && card == ours, "other pictures, or in another order");
                assert!(card.windows(2).all(|w| w[0].0 < w[1].0), "times rise");
                continue;
            }
            let card = after_seeks(&mut hw);
            drop(hw);
            let ours = after_seeks(&mut *own());
            let whole = take(&mut *own(), usize::MAX);
            for (who, seen) in [("the card", card), ("ours", ours)] {
                let mut wrong = Vec::new();
                for (t, s) in parts.iter().zip(&seen) {
                    let Some(at) = s.first().and_then(|f| whole.iter().position(|w| w.0 == f.0)) else { panic!("{file}: {who}, from {t:.2} s: nothing") };
                    // In order without a gap, each the right picture. (Ours also gives
                    // those shown before an open-GOP key frame, which can't be right.)
                    let early = if who == "ours" { s.iter().zip(&whole[at..]).take_while(|(a, b)| a != b).count().min(8) } else { 0 };
                    wrong.extend(s.iter().zip(&whole[at..]).skip(early).filter(|(a, b)| a != b).map(|(a, _)| (format!("{t:.2}"), a.0)));
                    assert!(s.len() == 25.min(whole.len() - at), "{file}: {who}, from {t:.2} s: {} pictures", s.len());
                }
                eprintln!("{file}: {who}: {} pictures, wrong (from s, at ms): {wrong:?}", seen.iter().map(Vec::len).sum::<usize>());
                assert!(wrong.is_empty());
            }
        }
    }

    /// TIEPHOID_VAENC_OUT=<folder>, on Linux with a graphics card (and
    /// TIEPHOID_VA=1): a moving picture encoded on the card in each format and
    /// size, read back with our own decoders: every picture there, in its
    /// place, and like the one given. TIEPHOID_VAENC=<WxH@num/den:Mbit/s:pictures,...>.
    #[cfg(target_os = "linux")]
    #[test]
    fn what_the_card_encodes_is_what_was_given() {
        use crate::platform::hwenc::{EncodeSettings, Mp4Writer, VideoCodec};
        let Ok(dir) = std::env::var("TIEPHOID_VAENC_OUT") else { return };
        let list = std::env::var("TIEPHOID_VAENC").unwrap_or_else(|_| "640x360@30/1:2:130,1920x1080@60000/1001:12:130,1080x1920@24000/1001:8:60,854x480@25/1:2:60".into());
        // Smooth waves drifting, a hard-edged square crossing them, fine lines standing still.
        let picture = |w: usize, h: usize, n: usize| {
            let mut p = Vec::with_capacity(w * h * 3 / 2);
            let (bx, by) = (n * 7 % (w - 64), n * 3 % (h - 64));
            for y in 0..h {
                for x in 0..w {
                    let a = ((x + 2 * n) as f32 * 0.03).sin() * ((y + n) as f32 * 0.041).cos();
                    let line = if y > h * 3 / 4 && (x / 3) % 2 == 0 { 30.0 } else { 0.0 };
                    let inside = (bx..bx + 64).contains(&x) && (by..by + 64).contains(&y);
                    p.push(if inside { 210 } else { (110.0 + 60.0 * a + line) as u8 });
                }
            }
            for k in 0..2 {
                for y in 0..h / 2 {
                    for x in 0..w / 2 {
                        p.push((128.0 + 50.0 * ((x + y * k + n) as f32 * 0.02).sin()) as u8);
                    }
                }
            }
            p
        };
        for spec in list.split(',') {
            let f: Vec<usize> = spec.split(['x', '@', '/', ':']).map(|v| v.parse().unwrap()).collect();
            let (w, h, num, den, mbit, count) = (f[0], f[1], f[2], f[3], f[4], f[5]);
            let only = std::env::var("TIEPHOID_CODEC").unwrap_or_default();
            for codec in VideoCodec::ALL.into_iter().filter(|c| only.is_empty() || c.label().eq_ignore_ascii_case(&only)) {
                let path = std::path::Path::new(&dir).join(format!("{w}x{h}-{num}-{}.mp4", codec.label()));
                let s = EncodeSettings { width: w, height: h, fps_num: num as u32, fps_den: den as u32, video_bitrate: mbit as u32 * 1_000_000, audio_bitrate: 128_000, audio: false, codec, own_encoder: false, sound_names: Vec::new() };
                let mut wr = Mp4Writer::create(&path, &s).unwrap();
                assert!(wr.using_hardware(), "{spec} {}: not the card", codec.label());
                let t0 = std::time::Instant::now();
                for n in 0..count {
                    wr.video(&picture(w, h, n), n as u64).unwrap();
                }
                wr.finish().unwrap();
                let took = t0.elapsed().as_secs_f64();
                let info = media::probe(&path).unwrap();
                let v = info.video().unwrap();
                assert_eq!((v.width as usize, v.height as usize), (w, h));
                let mut own = own_source(&path, v.index, v.codec).unwrap();
                let (mut worst, mut n) = ((f64::MAX, 0), 0);
                while let Some((t, got)) = own.next().unwrap() {
                    assert!((t - n as f64 * den as f64 / num as f64).abs() < 0.001, "picture {n} at {t}");
                    let (a, b) = (got.to_yuv8(), picture(w, h, n));
                    let mse = a.iter().zip(&b).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum::<f64>() / b.len() as f64;
                    let db = 10.0 * (65025.0 / mse.max(1e-9)).log10();
                    if std::env::var_os("TIEPHOID_VAENC_EACH").is_some() {
                        eprint!("{db:.1} ");
                    }
                    if db < worst.0 {
                        worst = (db, n);
                    }
                    n += 1;
                }
                let rate = std::fs::metadata(&path).unwrap().len() as f64 * 8.0 * num as f64 / den as f64 / count as f64 / 1e6;
                eprintln!("{spec} {}: {n} pictures, worst {:.1} dB (picture {}), {rate:.1} Mbit/s, {took:.1} s", codec.label(), worst.0, worst.1);
                assert_eq!(n, count);
            }
        }
    }

    /// The graphics card's H.264 decoder gives the same pictures at the same
    /// times as ours (the preview now prefers it). Skipped without the sample.
    #[test]
    fn hardware_h264_matches_our_decoder() {
        let p = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !p.exists() {
            return;
        }
        let info = media::probe(p).unwrap();
        let v = info.video().unwrap().clone();
        let Ok(mut hw) = HwReader::open(p, v.width as usize, v.height as usize) else { return };
        let mut own = H264Source::open(p, v.index).unwrap();
        if std::env::var_os("TIEPHOID_HWDIAG").is_some() {
            let take = |r: &mut dyn FrameSource| (0..6).map(|_| r.next().unwrap().unwrap()).map(|(t, f)| (t, f.to_yuv8())).collect::<Vec<_>>();
            let a = take(&mut hw);
            let b = take(&mut own);
            let n = (v.width * v.height) as usize;
            for (i, (ta, ya)) in a.iter().enumerate() {
                let row: Vec<String> = b.iter().map(|(tb, yb)| {
                    let mse = ya[..n].iter().zip(&yb[..n]).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum::<f64>() / n as f64;
                    format!("{tb:.3}:{:.0}", 10.0 * (65025.0 / mse.max(1e-9)).log10())
                }).collect();
                eprintln!("hw {i} t={ta:.3} -> {}", row.join(" "));
            }
            return;
        }
        for start in [0.0, 30.0] {
            hw.seek(start).unwrap();
            FrameSource::seek(&mut own, start).unwrap();
            let mut worst = f64::MAX;
            for _ in 0..30 {
                let (ta, a) = FrameSource::next(&mut hw).unwrap().unwrap();
                let (tb, b) = FrameSource::next(&mut own).unwrap().unwrap();
                assert!((ta - tb).abs() < 0.002, "times {ta} vs {tb}");
                let (ya, yb) = (a.to_yuv8(), b.to_yuv8());
                let n = a.width * a.height;
                let mse = ya[..n].iter().zip(&yb[..n]).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum::<f64>() / n as f64;
                worst = worst.min(if mse == 0.0 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() });
            }
            eprintln!("from {start} s: worst luma PSNR {worst:.1} dB");
            assert!(worst > 40.0, "{worst}");
        }
    }

    /// The same for AV1 in MKV (OBS recordings).
    #[test]
    fn hardware_av1_matches_our_decoder() {
        let p = std::path::Path::new("../samples/Sample_1.mkv");
        if !p.exists() {
            return;
        }
        let info = media::probe(p).unwrap();
        let v = info.video().unwrap().clone();
        let Ok(mut hw) = HwReader::open(p, v.width as usize, v.height as usize) else { return };
        let mut own = media::av1_source::Av1Source::open(p, v.index).unwrap();
        let mut worst = f64::MAX;
        for _ in 0..20 {
            let (ta, a) = FrameSource::next(&mut hw).unwrap().unwrap();
            let (tb, b) = FrameSource::next(&mut own).unwrap().unwrap();
            assert!((ta - tb).abs() < 0.002, "times {ta} vs {tb}");
            let (ya, yb) = (a.to_yuv8(), b.to_yuv8());
            let n = a.width * a.height;
            let mse = ya[..n].iter().zip(&yb[..n]).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum::<f64>() / n as f64;
            worst = worst.min(if mse == 0.0 { 99.0 } else { 10.0 * (65025.0 / mse).log10() });
        }
        eprintln!("AV1: worst luma PSNR {worst:.1} dB");
        assert!(worst > 40.0, "{worst}");
    }

    #[test]
    fn exports_sound_only_as_wav() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let m = add(&mut ed, 1, 1.0);
        ed.insert_media(m, 0.0, None);
        // 1 s of a -6 dBFS 1 kHz tone on the audio stream.
        let d: Vec<i16> = (0..48_000).flat_map(|i| {
            let v = ((2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin() * 16384.0) as i16;
            [v, v]
        }).collect();
        ed.audio.insert_pcm(m, 1, Arc::new(crate::media::audio::Pcm::from_samples(48_000, d)));
        let dir = std::env::temp_dir().join(format!("tie-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("mix.wav");
        let job = ExportJob::from_editor(&ed, out.clone(), (0.0, 1.0), 1920, 1080, Quality::High).unwrap();
        assert!(job.is_wav());
        let p = ExportProgress::default();
        assert_eq!(job.run(&p).unwrap(), 48_000);
        let f = std::fs::read(&out).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(&f[0..4], b"RIFF");
        assert_eq!(&f[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(f[40..44].try_into().unwrap()), 48_000 * 4);
        assert_eq!(f.len(), 44 + 48_000 * 4);
        let peak = f[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
        assert!((16000..=16500).contains(&peak), "peak {peak}");
    }

    /// The loudness pass: a quiet tone comes out at the target (measured on
    /// the file); a loud one is held under the peak ceiling instead; off
    /// leaves the samples exactly as mixed.
    #[test]
    fn exports_reach_the_loudness_asked_for() {
        use crate::app::editor::tests_support::add;
        let dir = std::env::temp_dir().join(format!("tie-loud-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let measure = |path: &std::path::Path| -> (f64, i32) {
            let f = std::fs::read(path).unwrap();
            let pcm: Vec<i16> = f[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let peak = pcm.iter().map(|v| (*v as i32).abs()).max().unwrap();
            let lufs = crate::media::loudness::integrated(48000, pcm.len() / 2, &mut |from, out: &mut [i16]| {
                let a = (from as usize * 2).min(pcm.len());
                let n = out.len().min(pcm.len() - a);
                out[..n].copy_from_slice(&pcm[a..a + n]);
                out[n..].fill(0);
            }).unwrap();
            (lufs, peak)
        };
        for (amp, target, name) in [(1000.0, Some(-16.0), "quiet"), (30000.0, Some(-14.0), "loud"), (600.0, Some(-14.0), "spiky"), (1000.0, None, "off")] {
            let mut ed = Editor::default();
            let m = add(&mut ed, 1, 3.0);
            ed.insert_media(m, 0.0, None);
            let pcm = if name == "spiky" {
                // A quiet tone with a full-scale click every half second.
                let d: Vec<i16> = (0..144_000).flat_map(|i| {
                    let v = if i % 24_000 == 0 { 32000 } else { ((2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin() * amp) as i16 };
                    [v, v]
                }).collect();
                Arc::new(crate::media::audio::Pcm::from_samples(48_000, d))
            } else {
                tone(1000.0, amp, 3.0)
            };
            ed.audio.insert_pcm(m, 1, pcm);
            let out = dir.join(format!("{name}.wav"));
            let mut job = ExportJob::from_editor(&ed, out.clone(), (0.0, 3.0), 1920, 1080, Quality::High).unwrap();
            job.loudness = target;
            let p = ExportProgress::default();
            job.run(&p).unwrap();
            let (lufs, peak) = measure(&out);
            let note = p.note.lock().unwrap().clone();
            match name {
                "quiet" => assert!((lufs + 16.0).abs() < 0.3 && note.contains("LUFS"), "{lufs} {note}"),
                "loud" => assert!((lufs + 14.0).abs() < 0.3 && peak < 30000, "lowered: {lufs} {peak} {note}"),
                "spiky" => assert!(peak <= (32768.0 * 10f64.powf(-1.0 / 20.0)) as i32 + 2 && lufs < -14.5 && note.contains("peaks"), "held under the ceiling: {lufs} {peak} {note}"),
                _ => assert!((peak - 1000).abs() <= 1 && note.is_empty(), "as mixed: {peak} {note}"),
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tone: `amp` peak at `hz`, `secs` long, 48 kHz stereo.
    fn tone(hz: f64, amp: f64, secs: f64) -> Arc<crate::media::audio::Pcm> {
        let n = (48_000.0 * secs) as usize;
        let d: Vec<i16> = (0..n).flat_map(|i| {
            let v = ((2.0 * std::f64::consts::PI * hz * i as f64 / 48_000.0).sin() * amp) as i16;
            [v, v]
        }).collect();
        Arc::new(crate::media::audio::Pcm::from_samples(48_000, d))
    }

    /// Several sound tracks: each has the baseline channels and its own; as
    /// WAV one file per track, named after it.
    #[test]
    fn exports_several_sound_tracks_as_wavs() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let m = add(&mut ed, 2, 1.0);
        ed.insert_media(m, 0.0, None);
        ed.audio.insert_pcm(m, 1, tone(1000.0, 8000.0, 1.0));
        ed.audio.insert_pcm(m, 2, tone(1000.0, 4000.0, 1.0));
        let a: Vec<usize> = ed.tracks_of(TrackKind::Audio);
        // A1 (music, the baseline) in both tracks; A2 (a voice) only in "Spanish".
        ed.tracks[a[0]].out = 1 | 2 | 4;
        ed.tracks[a[1]].out = 1 << 2;
        ed.multi_sound = true;
        ed.sound_tracks = vec!["English".into(), "Spanish".into()];
        let dir = std::env::temp_dir().join(format!("tie-wavs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let job = ExportJob::from_editor(&ed, dir.join("ep.wav"), (0.0, 1.0), 1920, 1080, Quality::High).unwrap();
        let paths = job.wav_paths();
        assert_eq!(paths, vec![dir.join("ep - English.wav"), dir.join("ep - Spanish.wav")]);
        job.run(&ExportProgress::default()).unwrap();
        let peak = |p: &std::path::Path| {
            let f = std::fs::read(p).unwrap();
            f[44..].as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap()
        };
        let (en, es) = (peak(&paths[0]), peak(&paths[1]));
        let _ = std::fs::remove_dir_all(&dir);
        assert!((7800..=8200).contains(&en), "English: the music alone ({en})");
        assert!((11700..=12300).contains(&es), "Spanish: music and its voice ({es})");
    }

    /// The committed codec fixtures (tests/fixtures/codecs, made with ffmpeg
    /// from test patterns): every video decoder gives exactly the reference
    /// decode's pictures (their hash, in expected.txt); every sound decoder
    /// gives the reference's samples, FLAC exactly, the lossy ones within 40 dB
    /// (after the codecs' own start-up delays line up).
    #[test]
    fn codec_fixtures_match_the_reference_decodes() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs");
        let expected = std::fs::read_to_string(dir.join("expected.txt")).unwrap();
        let mut failures = Vec::new();
        for line in expected.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (name, frames, hash) = (f[0], f[1].parse::<usize>().unwrap(), u64::from_str_radix(f[2], 16).unwrap());
            let path = dir.join(name);
            let info = media::probe(&path).unwrap();
            let v = info.video().unwrap();
            let mut src: Box<dyn FrameSource> = match v.codec {
                Codec::H264 => Box::new(H264Source::open(&path, v.index).unwrap()),
                Codec::Hevc => Box::new(media::hevc_source::HevcSource::open(&path, v.index).unwrap()),
                Codec::Av1 => Box::new(media::av1_source::Av1Source::open(&path, v.index).unwrap()),
                Codec::Vp9 | Codec::Vp8 => Box::new(media::vp9_source::Vp9Source::open(&path, v.index).unwrap()),
                c => panic!("{name}: {c:?}"),
            };
            let (w, h) = (v.width as usize, v.height as usize);
            let mut fnv = 0xcbf2_9ce4_8422_2325u64;
            let mut n = 0;
            while let Ok(Some((_, fr))) = src.next() {
                for (k, (pw, ph)) in [(w, h), (w / 2, h / 2), (w / 2, h / 2)].into_iter().enumerate() {
                    let pl = &fr.planes[k];
                    for y in 0..ph {
                        for x in 0..pw {
                            fnv = (fnv ^ (pl.data[y * pl.stride + x] as u8) as u64).wrapping_mul(0x0100_0000_01b3);
                        }
                    }
                }
                n += 1;
            }
            if (n, fnv) != (frames, hash) {
                failures.push(format!("{name}: {n} frames hash {fnv:016x}, the reference {frames} frames {hash:016x}"));
            }
        }
        for name in ["flac.flac", "flac.mkv", "alac.m4a", "alac.caf", "aac.m4a", "aac.mov", "mp3.mp3", "opus.webm", "vorbis.webm", "ac3.mkv", "eac3.mkv"] {
            let path = dir.join(name);
            let refd: Vec<i16> = std::fs::read(dir.join(format!("{name}.ref.s16"))).unwrap().as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
            let info = media::probe(&path).unwrap();
            let a = info.streams.iter().find(|s| s.kind == media::StreamKind::Audio).unwrap();
            let pcm = match media::audio::decode_stream(&path, a.index, 48000, &std::sync::atomic::AtomicU32::new(0), &AtomicBool::new(false)) {
                Ok(p) => p,
                Err(e) => {
                    failures.push(format!("{name}: {e}"));
                    continue;
                }
            };
            let mut got = vec![0i16; pcm.frames() * 2];
            pcm.read(0, &mut got);
            // The two decodes lined up (codecs start with a delay that decoders
            // may or may not take out), then compared.
            let (rf, gf) = (refd.len() / 2, got.len() / 2);
            let score = |d: i64| -> (f64, f64, usize) {
                let (mut err, mut sig, mut m) = (0f64, 0f64, 0usize);
                for i in 0..rf {
                    let j = i as i64 + d;
                    if j < 0 || j as usize >= gf {
                        continue;
                    }
                    for c in 0..2 {
                        let (r, g) = (refd[i * 2 + c] as f64, got[j as usize * 2 + c] as f64);
                        err += (r - g) * (r - g);
                        sig += r * r;
                    }
                    m += 1;
                }
                (err, sig, m)
            };
            let best = (-2048i64..=2048).map(|d| (d, score(d))).filter(|(_, (_, _, m))| *m * 2 > rf).min_by(|a, b| (a.1 .0 / a.1 .2 as f64).total_cmp(&(b.1 .0 / b.1 .2 as f64)));
            let Some((d, (err, sig, _))) = best else {
                failures.push(format!("{name}: too short ({gf} frames, the reference {rf})"));
                continue;
            };
            let snr = 10.0 * (sig / err.max(1e-9)).log10();
            // FLAC and ALAC are lossless: the same samples from the first one on.
            let exact = name.starts_with("flac") || name.starts_with("alac");
            let same = exact && got.len() >= refd.len() && got[..refd.len()] == refd[..];
            if (exact && !same) || (!exact && snr < 40.0) {
                failures.push(format!("{name}: {snr:.1} dB from the reference (offset {d} frames)"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("
"));
    }

    /// An export goes into a ".part" file and replaces the target only when
    /// complete: a cancelled one leaves an earlier file of the same name as it
    /// was; a finished one replaces it; one onto the project's own media is refused.
    #[test]
    fn exports_replace_the_target_only_when_complete() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let m = add(&mut ed, 2, 1.0);
        ed.insert_media(m, 0.0, None);
        ed.audio.insert_pcm(m, 1, tone(1000.0, 8000.0, 1.0));
        ed.audio.insert_pcm(m, 2, tone(1000.0, 4000.0, 1.0));
        let dir = std::env::temp_dir().join(format!("tie-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("ep.wav");
        std::fs::write(&target, b"the earlier export").unwrap();
        let wait = |p: &Arc<ExportProgress>| loop {
            if let Some(r) = p.result.lock().unwrap().clone() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        // Cancelled: the earlier file stays, nothing else is left.
        let job = ExportJob::from_editor(&ed, target.clone(), (0.0, 1.0), 1920, 1080, Quality::High).unwrap();
        let p = Arc::new(ExportProgress::default());
        p.cancel.store(true, Ordering::Relaxed);
        let staged = part_path(&target);
        let pr = job.start_with(p);
        assert!(wait(&pr).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"the earlier export");
        assert!(!staged.exists());
        // Finished: it replaces the earlier file.
        let job = ExportJob::from_editor(&ed, target.clone(), (0.0, 1.0), 1920, 1080, Quality::High).unwrap();
        assert!(wait(&job.start()).is_ok());
        assert_eq!(&std::fs::read(&target).unwrap()[..4], b"RIFF");
        assert!(!staged.exists());
        // Onto a file the project uses: refused, the file untouched.
        let src = ed.media[0].info.path.clone();
        let job = ExportJob::from_editor(&ed, src.clone(), (0.0, 1.0), 1920, 1080, Quality::High).unwrap();
        assert!(job.overwrites_source());
        assert!(wait(&job.start()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Several sound tracks in an MP4: named, the first one the default.
    #[test]
    fn mp4_carries_named_sound_tracks() {
        use crate::platform::hwenc::{EncodeSettings, Mp4Writer, VideoCodec};
        let dir = std::env::temp_dir().join(format!("tie-mp4s-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("two.mp4");
        let s = EncodeSettings { width: 64, height: 64, fps_num: 30, fps_den: 1, video_bitrate: 300_000, audio_bitrate: 128_000, audio: true, codec: VideoCodec::H264, own_encoder: true, sound_names: vec!["English".into(), "Spanish".into()] };
        let mut w = Mp4Writer::create(&out, &s).unwrap();
        let frame = vec![128u8; 64 * 64 * 3 / 2];
        let pcm = vec![0i16; 1600 * 2];
        for n in 0..30u64 {
            w.video(&frame, n).unwrap();
            for k in 0..2 {
                w.audio_track(k, &pcm, n * 1600).unwrap();
            }
        }
        w.finish().unwrap();
        let info = crate::media::probe(&out).unwrap();
        // TIEPHOID_MP4_KEEP=<file>: keep it (to check it in other players / ffprobe).
        if let Ok(k) = std::env::var("TIEPHOID_MP4_KEEP") {
            let _ = std::fs::copy(&out, k);
        }
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<&str> = info.audio().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["English", "Spanish"]);
        assert!((info.duration - 1.0).abs() < 0.1, "a second long: {}", info.duration);
    }

    /// A WebM with transparency over a video: where it is clear the video
    /// shows, where it is solid it covers. TIEPHOID_ALPHA_OVER=<file.webm>
    /// (the Cinestudy sample underneath).
    #[test]
    fn transparent_webm_over_video() {
        let Ok(top) = std::env::var("TIEPHOID_ALPHA_OVER") else { return };
        let under = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !under.exists() {
            return;
        }
        let out_of = |with_top: bool| -> Vec<u8> {
            let mut ed = Editor::default();
            let info = media::probe(under).unwrap();
            let en = super::super::editor::default_enabled_with(&info, false);
            let a = ed.add_media(info, en);
            ed.insert_media(a, 0.0, None);
            if with_top {
                let info = media::probe(std::path::Path::new(&top)).unwrap();
                assert!(info.video().unwrap().alpha);
                let en = super::super::editor::default_enabled_with(&info, false);
                let b = ed.add_media(info, en);
                ed.place = crate::app::editor::Place { new_track: true, split_insert: false };
                ed.insert_media(b, 0.0, None);
            }
            let dir = std::env::temp_dir().join(format!("tie-alpha-{}-{}", std::process::id(), with_top));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("a.mp4");
            for t in ed.tracks.iter_mut().filter(|t| t.kind == TrackKind::Audio) {
                t.enabled = false;
            }
            let mut job = ExportJob::from_editor(&ed, path.clone(), (2.0, 2.2), 640, 360, Quality::High).unwrap();
            job.settings.audio = false;
            job.settings.own_encoder = true;
            job.gpu = false;
            job.run(&ExportProgress::default()).unwrap();
            let mut dmx = media::open(&path).unwrap();
            let st = dmx.info().video().unwrap().clone();
            let mut dec = crate::media::h264::H264Decoder::new(&st.extradata).unwrap();
            let mut y = Vec::new();
            while let Some(p) = dmx.next_packet().unwrap() {
                if let Some((f, _)) = dec.decode(&p.data).unwrap() {
                    let pl = &f.planes[0];
                    y = (0..360).flat_map(|r| (0..640).map(move |c| (r, c))).map(|(r, c)| pl.data[r * pl.stride + c] as u8).collect();
                    break;
                }
            }
            let _ = std::fs::remove_dir_all(&dir);
            y
        };
        let (plain, over) = (out_of(false), out_of(true));
        // The top half: the lower third leaves it clear; somewhere low on the left it covers.
        let diff = |a: usize, b: usize| (a..b).filter(|&i| (plain[i] as i32 - over[i] as i32).abs() > 12).count() as f64 / (b - a) as f64;
        let top_part = diff(0, 640 * 120);
        let low_part = diff(640 * 250, 640 * 330);
        eprintln!("changed: top {:.1}%, low band {:.1}%", top_part * 100.0, low_part * 100.0);
        assert!(top_part < 0.02, "the video shows through the clear part");
        assert!(low_part > 0.05, "the lower third covers its part");
    }

    /// A real edit: trimmed H.264 clip, a gap, then 1080p AV1 (from 10:00)
    /// scaled into the 720p sequence. TIEPHOID_EXPORT_OUT=file.mp4 runs it.
    #[test]
    fn exports_a_multi_clip_edit() {
        let Ok(out) = std::env::var("TIEPHOID_EXPORT_OUT") else { return };
        // TIEPHOID_CODEC=hevc / av1: those formats instead of H.264.
        let codec = match std::env::var("TIEPHOID_CODEC").as_deref() {
            Ok("hevc") => crate::platform::hwenc::VideoCodec::Hevc,
            Ok("av1") => crate::platform::hwenc::VideoCodec::Av1,
            _ => crate::platform::hwenc::VideoCodec::H264,
        };
        // TIEPHOID_HW_ENCODE=0: Tiephoid's own encoder (what PCs without a hardware encoder get).
        crate::platform::set_hw_encode(std::env::var("TIEPHOID_HW_ENCODE").map_or(true, |v| v != "0"));
        let h264 = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        // Second clip: AV1 sample next to the checkout (not a personal absolute path).
        let av1 = std::path::Path::new("../samples/Sample_1.mkv");
        if !h264.exists() || !av1.exists() {
            return;
        }
        let mut ed = Editor::default();
        for (p, at) in [(h264, 0.0), (av1, 100.0)] {
            let info = media::probe(p).unwrap();
            let en = super::super::editor::default_enabled_with(&info, false);
            let id = ed.add_media(info, en);
            ed.insert_media(id, at, None);
        }
        // first clip: 0..3 s; second: from 10:00 of its file, placed at 4 s, 2 s long
        let fps = ed.fps;
        for c in ed.clips.iter_mut() {
            if c.start < 1.0 {
                c.dur = 3.0;
            } else {
                c.start = 4.0;
                c.in_point = 600.0;
                c.dur = 2.0;
            }
        }
        while ed.audio.loading() {
            ed.audio.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ed.audio.poll();
        let mut job = ExportJob::from_editor(&ed, out.clone().into(), (0.0, 6.0), ed.width as usize, ed.height as usize, Quality::High).unwrap();
        job.settings.codec = codec;
        job.settings.video_bitrate = codec.bitrate_for(job.settings.video_bitrate);
        println!("sequence {}x{} at {fps} fps", job.settings.width, job.settings.height);
        let p = job.start();
        let r = loop {
            if let Some(r) = p.result.lock().unwrap().take() {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        println!("{r:?}");
        assert!(r.is_ok());
    }

    /// What plays is exported: a closed flag is left out, the cut gets a
    /// transition, the audio fades. Set TIEPHOID_EXPORT_FLAGS to the output file.
    #[test]
    fn exports_closed_flags_with_transitions() {
        let Ok(out) = std::env::var("TIEPHOID_EXPORT_FLAGS") else { return };
        let h264 = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !h264.exists() {
            return;
        }
        let mut ed = Editor::default();
        let info = media::probe(h264).unwrap();
        let en = super::super::editor::default_enabled_with(&info, false);
        let id = ed.add_media(info, en);
        ed.insert_media(id, 0.0, None);
        for c in ed.clips.iter_mut() {
            c.dur = 8.0;
            // TIEPHOID_VFX=v_bw,v_blur,...: video effects on the clip too.
            if c.kind == TrackKind::Video {
                for id in std::env::var("TIEPHOID_VFX").unwrap_or_default().split(',').filter(|x| !x.is_empty()) {
                    super::super::videofx::apply(id, &mut c.vfx);
                }
            }
            if c.kind == TrackKind::Audio {
                c.afx.fade_in = 1.0;
                c.afx.fade_out = 1.0;
            }
        }
        ed.areas.push(super::super::editor::areas::Area { id: 0, start: 2.0, end: 4.0, remove: true, kind: super::super::editor::areas::MarkKind::Cut, label: String::new(), edited: true, tr: None });
        let kind = std::env::var("TIEPHOID_TR_KIND").unwrap_or_else(|_| "wipe_left".into());
        ed.smooth = super::super::quiet::SmoothCuts { enabled: true, kind, dur: 1.0, ..Default::default() };
        // TIEPHOID_CC=1: two captions, burned in (and an .srt next to the video).
        if std::env::var("TIEPHOID_CC").is_ok() {
            ed.captions = vec![
                super::super::captions::Caption { start: 0.5, end: 1.8, text: "Scene four, take one.".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
                super::super::captions::Caption { start: 4.5, end: 7.0, text: "A longer caption that wraps onto a second line when the frame is narrow.".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            ];
            ed.cap_burn = true;
        }
        while ed.audio.loading() {
            ed.audio.poll();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ed.audio.poll();
        let job = ExportJob::from_editor(&ed, out.clone().into(), (0.0, ed.content_end()), 640, 360, Quality::Small).unwrap();
        assert!((job.range.1 - 6.0).abs() < 1e-6, "{:?}", job.range);
        let p = job.start();
        let r = loop {
            if let Some(r) = p.result.lock().unwrap().take() {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        println!("{r:?}");
        assert!(r.is_ok());
        let got = media::probe(std::path::Path::new(&out)).unwrap();
        assert!((got.duration - 6.0).abs() < 0.1, "{}", got.duration);
    }

    /// A project to look at in the app (TIEPHOID_DEMO_PROJECT = where to write
    /// it): the sample cut in two with a wind transition, a closed flag, a
    /// level duck and black and white, the playhead mid-transition.
    #[test]
    fn writes_a_demo_project() {
        let Ok(out) = std::env::var("TIEPHOID_DEMO_PROJECT") else { return };
        let h264 = std::fs::canonicalize("../samples/Cinestudy Project 1 Shot 01.mp4");
        let Ok(h264) = h264 else { return };
        let mut ed = Editor::default();
        let info = media::probe(&h264).unwrap();
        let en = super::super::editor::default_enabled_with(&info, false);
        let id = ed.add_media(info, en);
        ed.insert_media(id, 0.0, None);
        for c in ed.clips.iter_mut() {
            c.dur = 12.0;
        }
        ed.split_all(5.0, None);
        let half = 0.5 / ed.fps;
        for c in ed.clips.iter_mut() {
            if c.kind == TrackKind::Video && (c.start - 5.0).abs() < half {
                c.tin = Some(super::super::transitions::Transition { kind: "wind_left".into(), dur: 1.5, ..Default::default() });
                c.vfx.saturation = 0.0;
            }
        }
        ed.areas.push(super::super::editor::areas::Area { id: 0, start: 8.0, end: 9.0, remove: true, kind: super::super::editor::areas::MarkKind::Cut, label: String::new(), edited: true, tr: None });
        let a = ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        ed.duck_level(a, 2.0, 2.0, -12.0);
        // A picture in picture on a track above, 6-10 s.
        let top = ed.add_track(TrackKind::Video, "PiP");
        let mut pip = ed.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        (pip.id, pip.link, pip.track, pip.start, pip.in_point, pip.dur) = (9_000, 9_000, top, 6.0, 40.0, 4.0);
        pip.tin = None;
        pip.vfx = Default::default();
        super::super::compose::apply("p_pip_tr", &mut pip.xf);
        ed.clips.push(pip);
        ed.program.position = std::env::var("TIEPHOID_DEMO_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(4.9);
        ed.save_project(std::path::Path::new(&out)).unwrap();
    }

    /// Picture in picture (TIEPHOID_EXPORT_PIP = output file): the sample full
    /// frame, and 30 s later of it in the top-right corner, half see-through
    /// for the second half.
    /// TIEPHOID_GPU_EXPORT=1: a busy edit (grades, blur, a mask, a turned
    /// picture-in-picture, a wipe, a fade and burned captions) exported with
    /// the effects on the graphics card and on the CPU, with our own
    /// (repeatable) encoder: the two files must be the same byte for byte.
    #[test]
    fn gpu_and_cpu_exports_are_the_same() {
        if std::env::var_os("TIEPHOID_GPU_EXPORT").is_none() {
            return;
        }
        let h264 = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !h264.exists() {
            return;
        }
        let mut ed = Editor::default();
        let info = media::probe(h264).unwrap();
        let en = super::super::editor::default_enabled_with(&info, false);
        let id = ed.add_media(info, en);
        ed.insert_media(id, 0.0, None);
        ed.clips.retain(|c| c.kind == TrackKind::Video);
        // Two shots on the main track with a wipe between them, the second fading out.
        ed.clips[0].dur = 2.0;
        ed.clips[0].vfx = super::super::videofx::VideoFx { saturation: 1.4, contrast: 1.2, warmth: 0.3, blur: 3.0, ..Default::default() };
        let mut second = ed.clips[0].clone();
        second.id = 500;
        second.link = 500;
        second.start = 2.0;
        second.in_point = 20.0;
        second.vfx = super::super::videofx::VideoFx { brightness: 0.1, sharpen: 0.8, qual: [30.0, 50.0, 20.0, 0.2, 0.0, 0.08], mask: Some(super::super::compose::Mask::new(true)), ..Default::default() };
        second.tin = Some(super::super::transitions::Transition { kind: "wipe_left".into(), dur: 0.8, ..Default::default() });
        second.tout = Some(super::super::transitions::Transition { kind: "dissolve".into(), dur: 0.6, ..Default::default() });
        ed.clips.push(second);
        // A turned, masked picture-in-picture above.
        let top = ed.add_track(TrackKind::Video, "PiP");
        let mut pip = ed.clips[0].clone();
        pip.id = 999;
        pip.link = 999;
        pip.track = top;
        pip.start = 0.5;
        pip.in_point = 30.0;
        pip.dur = 2.5;
        pip.vfx = Default::default();
        super::super::compose::apply("p_pip_tr", &mut pip.xf);
        pip.xf.rot = 12.0;
        pip.xf.mask = Some(super::super::compose::Mask { feather: 0.1, ..super::super::compose::Mask::new(true) });
        pip.xf.blend = 1;
        ed.clips.push(pip);
        ed.captions.push(super::super::captions::Caption { start: 0.3, end: 3.5, text: "Scene four, take one.".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() });
        ed.cap_burn = true;
        let dir = std::env::temp_dir().join(format!("tie-gpuexp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // TIEPHOID_GPU_EXPORT=3840x2160: that size; TIEPHOID_GPU_EXPORT_HW=1: the
        // hardware encoder (for timing; its files aren't compared).
        let size = std::env::var("TIEPHOID_GPU_EXPORT").ok().and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))).unwrap_or((640usize, 360usize));
        let hw = std::env::var_os("TIEPHOID_GPU_EXPORT_HW").is_some();
        let mut files = Vec::new();
        for gpu in [true, false] {
            let out = dir.join(if gpu { "gpu.mp4" } else { "cpu.mp4" });
            let mut job = ExportJob::from_editor(&ed, out.clone(), (0.0, 4.0), size.0, size.1, Quality::Small).unwrap();
            job.settings.own_encoder = !hw;
            job.settings.audio = false;
            job.gpu = gpu;
            let t0 = std::time::Instant::now();
            let p = job.start();
            let r = loop {
                if let Some(r) = p.result.lock().unwrap().take() {
                    break r;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            println!("{} {r:?} in {:.2} s", if gpu { "GPU" } else { "CPU" }, t0.elapsed().as_secs_f64());
            assert!(r.is_ok());
            files.push(std::fs::read(&out).unwrap());
        }
        let _ = std::fs::remove_dir_all(&dir);
        if !hw {
            assert!(files[0] == files[1], "the GPU and CPU exports differ ({} / {} bytes)", files[0].len(), files[1].len());
        }
    }

    #[test]
    fn exports_picture_in_picture() {
        let Ok(out) = std::env::var("TIEPHOID_EXPORT_PIP") else { return };
        let h264 = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !h264.exists() {
            return;
        }
        let mut ed = Editor::default();
        let info = media::probe(h264).unwrap();
        let en = super::super::editor::default_enabled_with(&info, false);
        let id = ed.add_media(info, en);
        ed.insert_media(id, 0.0, None);
        ed.clips.retain(|c| c.kind == TrackKind::Video);
        ed.clips[0].dur = 4.0;
        let top = ed.add_track(TrackKind::Video, "PiP");
        let mut pip = ed.clips[0].clone();
        pip.id = 999;
        pip.link = 999;
        pip.track = top;
        pip.in_point = 30.0;
        pip.dur = 2.0;
        super::super::compose::apply("p_pip_tr", &mut pip.xf);
        super::super::compose::apply("p_in_right", &mut pip.xf);
        let mut pip2 = pip.clone();
        pip2.xf.anim_in = 0;
        pip2.id = 1000;
        pip2.start = 2.0;
        pip2.in_point = 32.0;
        pip2.xf.opacity = 0.5;
        ed.clips.push(pip);
        ed.clips.push(pip2);
        let job = ExportJob::from_editor(&ed, out.clone().into(), (0.0, 4.0), 640, 360, Quality::Small).unwrap();
        let p = job.start();
        let r = loop {
            if let Some(r) = p.result.lock().unwrap().take() {
                break r;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        println!("{r:?}");
        assert!(r.is_ok());
    }
}
