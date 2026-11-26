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
    /// Timeline range (seconds).
    pub range: (f64, f64),
    clips: Vec<Clip>,
    tracks: Vec<Track>,
    /// media id -> (file, video stream, codec)
    media: HashMap<u64, (PathBuf, usize, Codec)>,
    audio: Vec<Source>,
    /// Captions in exported time, and whether they're burned into the picture.
    captions: Vec<super::captions::Caption>,
    pub burn: bool,
    /// Fill the frame (crop the picture's sides or top / bottom) instead of
    /// fitting it with bars, e.g. widescreen footage in a vertical export.
    pub fill: bool,
    cap_style: super::captions::CaptionStyle,
    /// Titles in exported time (always drawn: they're part of the picture).
    titles: Vec<super::titles::Title>,
    /// Markers in played time (a YouTube chapter list goes beside the video).
    markers: Vec<(f64, String)>,
    /// Per track: fader, pan and level points (in exported time).
    mixes: Vec<super::audio::TrackMix>,
    /// Decoder lane of each video clip: neighbours on a track alternate, so a
    /// transition between two clips of one file needs no seeking.
    lanes: HashMap<u64, usize>,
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
}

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
            return Err("the audio is still loading - try again in a moment".into());
        }
        let mut media = HashMap::new();
        for m in &ed.media {
            if let Some(v) = m.info.video() {
                media.insert(m.id, (m.info.path.clone(), v.index, v.codec));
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
            settings: EncodeSettings { width: w, height: h, fps_num, fps_den, video_bitrate, audio_bitrate, audio: any_audio, codec: Default::default(), own_encoder: std::env::var_os("TIEPHOID_OWN_ENCODER").is_some() },
            range,
            lanes: lanes_of(&clips),
            mixes: ed.track_mixes(true),
            captions: ed.played_captions(),
            burn: ed.cap_burn,
            fill: false,
            cap_style: ed.cap_style.clone(),
            titles: ed.played_titles(),
            markers: ed.played_markers(),
            clips,
            // Placed effects in exported time, like the clips.
            tracks: ed.tracks.iter().cloned().zip(ed.played_regions()).map(|(mut t, fx)| {
                t.fx = fx;
                t
            }).collect(),
            media,
            audio,
            fps: ed.fps,
            gpu: super::gpu_fx::enabled(),
        })
    }

    /// Start exporting on a background thread.
    pub fn start(self) -> Arc<ExportProgress> {
        let p = Arc::new(ExportProgress::default());
        let pr = p.clone();
        std::thread::spawn(move || {
            let t0 = std::time::Instant::now();
            let r = self.run(&pr);
            let r = match r {
                Ok(n) if pr.cancel.load(Ordering::Relaxed) => {
                    let _ = (std::fs::remove_file(&self.path), n); // a cancelled export leaves nothing behind
                    Err("export cancelled".to_string())
                }
                Ok(n) => {
                    // Files written beside the video that failed (named after the result).
                    let mut extra = String::new();
                    // Captions also go next to the video as SubRip (.srt), timed to the export.
                    if !self.captions.is_empty() {
                        let (a, b) = self.range;
                        let caps: Vec<super::captions::Caption> = self
                            .captions
                            .iter()
                            .filter(|c| c.end > a && c.start < b)
                            .map(|c| super::captions::Caption { start: (c.start - a).max(0.0), end: c.end.min(b) - a, text: c.text.clone(), top: false, color: 0, check: false })
                            .collect();
                        if let Err(e) = std::fs::write(self.path.with_extension("srt"), super::captions::to_srt(&caps)) {
                            extra += &format!("; the captions file (.srt) could not be written: {e}");
                        }
                    }
                    // Markers as YouTube chapters, when there are enough of them.
                    if let Some(c) = super::chapters::youtube_chapters(&self.markers, self.range) {
                        let how = "YouTube chapters for this video.\nIn YouTube Studio: open the video's details and paste the lines below (from 0:00 on) into the description. YouTube shows them as chapters on the progress bar.\n\n";
                        if let Err(e) = std::fs::write(self.path.with_extension("chapters.txt"), format!("{how}{c}")) {
                            extra += &format!("; the chapters file could not be written: {e}");
                        }
                    }
                    let secs = t0.elapsed().as_secs_f64();
                    if self.is_wav() {
                        Ok(format!("Exported {} ({:.0} s of sound in {secs:.1} s){extra}", self.path.display(), n as f64 / 48000.0))
                    } else {
                        Ok(format!("Exported {} ({n} frames in {secs:.1} s, {:.0} fps){extra}", self.path.display(), n as f64 / secs.max(0.001)))
                    }
                }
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

    /// Whether this export is sound only (a .wav file).
    pub fn is_wav(&self) -> bool {
        self.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    }

    /// Sound only: the mix as a 16-bit 48 kHz stereo WAV file (
    /// WAV preset). Returns the number of sample frames.
    fn run_wav(&self, p: &ExportProgress) -> Result<u64, String> {
        use std::io::Write;
        let (a, b) = self.range;
        let a48 = (a * 48000.0).round() as i64;
        let total = ((b - a) * 48000.0).round().max(0.0) as u64;
        let bytes = total * 4;
        if bytes > u32::MAX as u64 - 64 {
            return Err("too long for a WAV file (over 6 hours of stereo sound)".into());
        }
        let f = std::fs::File::create(&self.path).map_err(|e| e.to_string())?;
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
        let mut audio = self.audio.clone();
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
            buf.clear();
            for v in &mix {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            w.write_all(&buf).map_err(|e| e.to_string())?;
            pos += len as u64;
            p.done.store((pos * 1000 / total.max(1)) as u32, Ordering::Relaxed);
        }
        w.flush().map_err(|e| e.to_string())?;
        Ok(total)
    }

    fn run(&self, p: &ExportProgress) -> Result<u64, String> {
        if self.is_wav() {
            return self.run_wav(p);
        }
        let s = &self.settings;
        let writer = Mp4Writer::create(&self.path, s)?;
        let (num, den) = (s.fps_num as u128, s.fps_den as u128);
        let (a, b) = self.range;
        let frames = (((b - a) * num as f64 / den as f64).ceil()).max(1.0) as u64;
        let (w, h) = (s.width, s.height);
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
                let mut readers: HashMap<(u64, usize), Reader> = HashMap::new();
                let mut incoming = vec![0u8; w * h * 3 / 2];
                let mut layer = vec![0u8; w * h * 3 / 2];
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
                    let layers = super::compose::layers_at(&self.clips, |c| self.tracks.get(c.track).is_some_and(|t| t.enabled), t, self.fps);
                    use super::transitions::{blend_i420, fade_i420, Shot};
                    // A clip's look at `t`: its own effects with the track's placed ones.
                    let fx_of = |c: &Clip| {
                        let base = super::compose::keyed_fx(c, t);
                        match self.tracks.get(c.track) {
                            Some(tr) => super::fxregion::grade_at(&base, &tr.fx, t).into_owned(),
                            None => base,
                        }
                    };
                    // Anything beyond one plain picture goes to the card.
                    let busy = gpu_always || layers.len() > 1 || layers.iter().any(|(shot, xf)| !xf.is_identity() || match shot { Shot::One(c, _) => !fx_of(c).is_empty(), Shot::None => false, _ => true });
                    if busy && gpu.is_none() && !gpu_failed {
                        match super::gpu_fx::GpuFx::new(w, h) {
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
                    if let (true, Some(g)) = (busy, gpu.as_mut()) {
                        use super::gpu_fx::Slot;
                        gpu_frames += 1;
                        // Clip `c` at source time `st` into slot `s`: false if it has no frame there.
                        let mut draw = |g: &mut super::gpu_fx::GpuFx, c: &Clip, st: f64, s: Slot| -> bool {
                            match self.frame_of(&mut readers, c, st) {
                                Ok(Some(f)) => {
                                    g.draw_fit(f, s, self.fill);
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
                        for (i, (shot, xf)) in layers.iter().enumerate() {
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
                        for ti in self.titles.iter().filter(|x| t >= x.start && t < x.end) {
                            for pt in super::design::render(&ti.design, t - ti.start, w as i32, h as i32) {
                                g.patch(Slot::Out, &pt);
                            }
                        }
                        if self.burn {
                            if let Some(c) = self.captions.iter().find(|c| t >= c.start && t < c.end) {
                                let top = self.titles.iter().any(|x| t >= x.start && t < x.end && x.at_bottom(t));
                                for pt in super::captions::caption_patches(w, h, c, t, &self.cap_style, top) {
                                    g.patch(Slot::Out, &pt);
                                }
                            }
                        }
                        g.read(Slot::Out, &mut out);
                        drawn = true;
                    } else {
                        // Draws clip `c` at source time `st` into `buf`: false if it has no frame there.
                        let mut draw = |c: &Clip, st: f64, buf: &mut [u8]| -> bool {
                            match self.frame_of(&mut readers, c, st) {
                                Ok(Some(f)) => {
                                    draw_fit(f, buf, w, h, self.fill);
                                    super::videofx::apply_i420(&fx_of(c), buf, w, h);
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
                                        fade_i420(buf, w, h, k);
                                    }
                                    d
                                }
                                Shot::Mix { a, b, kind, p } => {
                                    if !draw(a.0, a.1, buf) {
                                        black(buf, w, h);
                                    }
                                    if !draw(b.0, b.1, incoming) {
                                        black(incoming, w, h);
                                    }
                                    blend_i420(kind, p, buf, incoming, w, h);
                                    true
                                }
                            }
                        };
                        for (i, (shot, xf)) in layers.iter().enumerate() {
                            if i == 0 && xf.is_identity() {
                                drawn = render(shot, &mut out, &mut incoming);
                                continue;
                            }
                            if !drawn {
                                black(&mut out, w, h);
                                drawn = true;
                            }
                            if render(shot, &mut layer, &mut incoming) {
                                super::compose::composite_i420(&mut out, &layer, xf, w, h);
                            }
                        }
                        for ti in self.titles.iter().filter(|x| t >= x.start && t < x.end) {
                            if !drawn {
                                black(&mut out, w, h);
                                drawn = true;
                            }
                            super::titles::burn_i420(&mut out, w, h, ti, t);
                        }
                        if self.burn {
                            if let Some(c) = self.captions.iter().find(|c| t >= c.start && t < c.end) {
                                if !drawn {
                                    black(&mut out, w, h);
                                    drawn = true;
                                }
                                // Out of the way of a title at the bottom.
                                let top = self.titles.iter().any(|x| t >= x.start && t < x.end && x.at_bottom(t));
                                super::captions::burn_styled(&mut out, w, h, c, t, &self.cap_style, top);
                            }
                        }
                    }
                    t_draw += tb.elapsed().as_secs_f64();
                    t_dec += (tb - t0).as_secs_f64();
                    if !drawn {
                        black(&mut out, w, h);
                    }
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
            let mut audio = self.audio.clone();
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
                        mix_block(&mut audio, &self.mixes, a48 + audio_pos as i64, &mut mix);
                        writer.audio(&mix, audio_pos)?;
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
    pub fn open(path: &std::path::Path, stream: usize, codec: Codec) -> Result<FrameReader, String> {
        Ok(FrameReader(Reader::open(path, stream, codec)?))
    }

    /// The picture showing at `t`; None once `t` is past the last one.
    pub fn frame_at(&mut self, t: f64) -> Result<Option<&Frame>, String> {
        let r = &mut self.0;
        r.frame_at(t)?;
        let last = r.cur.as_ref().map(|c| c.0);
        if r.eof && r.next.is_none() && last.is_none_or(|p| t > p + 0.25) {
            return Ok(None);
        }
        Ok(r.cur.as_ref().map(|c| &c.1))
    }
}

/// `draw_fit` for proxies: the whole picture in w x h.
pub fn draw_fit_pub(f: &Frame, out: &mut [u8], w: usize, h: usize) {
    draw_fit(f, out, w, h, false);
}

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

impl FrameSource for HwReader {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        HwReader::seek(self, t)
    }
    fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        HwReader::next(self)
    }
}

impl Reader {
    fn open(path: &std::path::Path, stream: usize, codec: Codec) -> Result<Reader, String> {
        // The GPU's decoder when there is one (fast), else Tiephoid's own.
        let info = media::probe(path).map_err(|e| e.to_string())?;
        let v = info.streams.get(stream).ok_or("no video stream")?;
        let src: Box<dyn FrameSource> = match HwReader::open(path, v.width as usize, v.height as usize) {
            Ok(r) => Box::new(r),
            Err(_) if codec == Codec::H264 => {
                Box::new(H264Source::open(path, stream)?)
            }
            // No AV1 decoder in the OS: Tiephoid's own.
            Err(_) if codec == Codec::Av1 => {
                Box::new(media::av1_source::Av1Source::open(path, stream)?)
            }
            // No HEVC decoder in the OS: Tiephoid's own.
            Err(_) if codec == Codec::Hevc => Box::new(media::hevc_source::HevcSource::open(path, stream)?),
            // No VP9 decoder on the graphics card: Tiephoid's own.
            Err(_) if codec == Codec::Vp9 => Box::new(media::vp9_source::Vp9Source::open(path, stream)?),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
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

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A real edit: trimmed H.264 clip, a gap, then 1080p AV1 (from 10:00)
    /// scaled into the 720p sequence. TIEPHOID_EXPORT_OUT=file.mp4 runs it.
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
                let (ta, a) = HwReader::next(&mut hw).unwrap().unwrap();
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
            let (ta, a) = HwReader::next(&mut hw).unwrap().unwrap();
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

    #[test]
    fn exports_a_multi_clip_edit() {
        let Ok(out) = std::env::var("TIEPHOID_EXPORT_OUT") else { return };
        // TIEPHOID_CODEC=hevc / av1: those formats instead of H.264.
        let codec = match std::env::var("TIEPHOID_CODEC").as_deref() {
            Ok("hevc") => crate::platform::hwenc::VideoCodec::Hevc,
            Ok("av1") => crate::platform::hwenc::VideoCodec::Av1,
            _ => crate::platform::hwenc::VideoCodec::H264,
        };
        // TIEPHOID_HW_ENCODE=0: Windows' software encoder (what PCs without a hardware encoder get).
        crate::platform::set_hw_encode(std::env::var("TIEPHOID_HW_ENCODE").map_or(true, |v| v != "0"));
        let h264 = std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4");
        let av1 = std::path::Path::new("C:/Users/Someone/Videos/recording.mkv");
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
        ed.areas.push(super::super::editor::areas::Area { start: 2.0, end: 4.0, remove: true, kind: super::super::editor::areas::MarkKind::Cut, label: String::new(), edited: true, tr: None });
        let kind = std::env::var("TIEPHOID_TR_KIND").unwrap_or_else(|_| "wipe_left".into());
        ed.smooth = super::super::quiet::SmoothCuts { enabled: true, kind, dur: 1.0, ..Default::default() };
        // TIEPHOID_CC=1: two captions, burned in (and an .srt next to the video).
        if std::env::var("TIEPHOID_CC").is_ok() {
            ed.captions = vec![
                super::super::captions::Caption { start: 0.5, end: 1.8, text: "Scene four, take one.".into(), top: false, color: 0, check: false },
                super::super::captions::Caption { start: 4.5, end: 7.0, text: "A longer caption that wraps onto a second line when the frame is narrow.".into(), top: false, color: 0, check: false },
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
        ed.areas.push(super::super::editor::areas::Area { start: 8.0, end: 9.0, remove: true, kind: super::super::editor::areas::MarkKind::Cut, label: String::new(), edited: true, tr: None });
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
        ed.captions.push(super::super::captions::Caption { start: 0.3, end: 3.5, text: "Scene four, take one.".into(), top: false, color: 0, check: false });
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
