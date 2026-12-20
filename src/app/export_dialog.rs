// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! "Export" dialog: output file, size, quality and range; then a progress
//! view with cancel while the export runs in the background. Several
//! exports can be queued and run one after another (`Batch`).

use super::editor::{timecode, Editor};
use super::export::{ExportJob, ExportProgress, Quality};
use crate::gfx::{font, with_alpha, Rect};
use crate::platform::hwenc::VideoCodec;
use crate::ui::form::{self, FormCol};
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

/// Output size choices: (label, width, height). Width 0: the sequence's shape
/// at that height (0 high = the sequence size); a width: exactly that frame,
/// the picture fitted inside (bars where the shape differs). New ones go at
/// the end (Preferences saves the index).
const SIZES: [(&str, usize, usize); 8] = [("Sequence", 0, 0), ("1080p", 0, 1080), ("720p", 0, 720), ("480p", 0, 480), ("4K", 3840, 2160), ("Vertical 9:16", 1080, 1920), ("Square 1:1", 1080, 1080), ("Portrait 4:5", 1080, 1350)];

/// One-click settings per platform: (name, what it sets, size, sound only, loudness).
const PRESETS: [(&str, &str, usize, bool, Option<f64>); 5] = [
    ("YouTube 1080p", "1920 x 1080, high quality, the format picked for this PC (AV1 where the graphics card makes it, else H.264), sound at -14 LUFS (where YouTube plays it)", 1, false, Some(-14.0)),
    ("YouTube 4K", "3840 x 2160, high quality, the format picked for this PC (AV1 where the graphics card makes it, else H.264), sound at -14 LUFS", 4, false, Some(-14.0)),
    ("Shorts / Reels / TikTok", "1080 x 1920 vertical (the frame filled), high quality, H.264, sound at -14 LUFS", 5, false, Some(-14.0)),
    ("Instagram feed", "1080 x 1350 portrait 4:5 (the frame filled), high quality, H.264, sound at -14 LUFS", 7, false, Some(-14.0)),
    ("Podcast (WAV)", "The sound only, as a WAV file, at -16 LUFS (where podcast apps play it)", 0, true, Some(-16.0)),
];

/// What timeline span the export uses (shot is by id so deleting another shot cannot retarget it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaSel {
    Whole,
    InOut,
    Shot(u64),
}

pub struct ExportDialog {
    pub path: PathBuf,
    /// Free space where it goes: (for which path, looked at when, bytes).
    free: Option<(PathBuf, std::time::Instant, Option<u64>)>,
    size: usize,
    quality: Quality,
    codec: crate::platform::hwenc::VideoCodec,
    /// H.264 by Tiephoid's own encoder (not the graphics card's / Windows').
    own_encoder: bool,
    /// The format follows what suits this PC (Preferences: Automatic): a
    /// Social goes H.264, other media back to the pick.
    auto_format: bool,
    hw_encode: bool,
    /// Sound only: a WAV file instead of a video.
    wav: bool,
    /// The mix brought to this loudness (LUFS) when exporting; None = as mixed.
    loudness: Option<f64>,
    media: MediaSel,
    /// Fill a frame of another shape (crop) instead of bars.
    fill: bool,
    /// Draw the captions into the picture (remembered in the project).
    pub burn: bool,
    /// Drawn in its own popup window (filling it) instead of over the editor.
    pub detached: bool,
    /// Its own window stays in front of every window (pinned on top).
    pub on_top: bool,
    /// Exports added with "Add to queue", each a snapshot of the timeline then.
    queue: Vec<ExportJob>,
    /// Several sound tracks: the choices (written into the project by the
    /// app each frame, see `apply_sound`).
    sound: SoundDraft,
    /// What the settings view shows: the settings, the sound tracks, or the
    /// question about muted / soloed channels.
    page: Page,
    /// Asked and answered: do this now (after "Unmute all" took effect).
    pending: Option<Go>,
    /// Running exports.
    running: Option<Batch>,
    /// Final message when done.
    done: Option<Result<String, String>>,
    error: Option<String>,
}

/// The export dialog's sound track choices (see Editor::multi_sound).
struct SoundDraft {
    on: bool,
    names: Vec<TextField>,
    /// Per timeline track: Track::out.
    outs: Vec<u64>,
    /// The sound tracks page: which sections are open (the baseline's, then
    /// one per track), how far it is scrolled, the track being dragged
    /// (its index, and where the pointer took it).
    base_open: bool,
    open: Vec<bool>,
    scroll: i32,
    drag: Option<(usize, i32)>,
}

impl SoundDraft {
    fn names(&self) -> Vec<String> {
        self.names.iter().map(|f| f.text.trim().to_string()).collect()
    }

    /// A new sound track, with the baseline channels ticked; its index.
    fn add_track(&mut self) -> usize {
        for f in &mut self.names {
            f.focused = false;
        }
        self.names.push(TextField { focused: true, ..Default::default() });
        self.open.push(true);
        let k = self.names.len();
        for o in &mut self.outs {
            if *o & 1 != 0 {
                *o |= 1 << k;
            }
        }
        k - 1
    }

    /// Track `from` moved to `to` (its ticks with it).
    fn move_track(&mut self, from: usize, to: usize) {
        let n = self.names.len();
        if from >= n || to >= n || from == to {
            return;
        }
        let f = self.names.remove(from);
        self.names.insert(to, f);
        let o = self.open.remove(from);
        self.open.insert(to, o);
        for out in &mut self.outs {
            let mut bits: Vec<bool> = (0..n).map(|k| (*out >> (k + 1)) & 1 != 0).collect();
            let b = bits.remove(from);
            bits.insert(to, b);
            let mut v = *out & 1;
            for (k, on) in bits.into_iter().enumerate() {
                if on {
                    v |= 1 << (k + 1);
                }
            }
            *out = v | (*out & !((1u64 << (n + 1)) - 1));
        }
    }

    /// Track `k` taken away (the later ones move up, their ticks with them).
    fn remove_track(&mut self, k: usize) {
        if k >= self.names.len() {
            return;
        }
        self.names.remove(k);
        self.open.remove(k);
        let k = k + 1;
        for out in &mut self.outs {
            let low = *out & ((1u64 << k) - 1);
            let high = if k + 1 < 64 { *out >> (k + 1) } else { 0 };
            *out = low | (high << k);
        }
        if self.names.is_empty() {
            self.on = false;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Go {
    Export,
    Queue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Settings,
    Tracks,
    /// Some channels are muted or soloed: ask before `Go`.
    Ask(Go),
}

/// Exports run one after another: the one being written and those waiting.
pub struct Batch {
    current: Arc<ExportProgress>,
    /// The file being written.
    pub path: PathBuf,
    started: Instant,
    waiting: VecDeque<ExportJob>,
    /// The current one's number (from 1) of `total`.
    pub index: usize,
    pub total: usize,
    results: Vec<Result<String, String>>,
    t0: Instant,
}

impl Batch {
    /// Start the first of `jobs` (None when there are none).
    pub fn start(mut jobs: VecDeque<ExportJob>) -> Option<Batch> {
        #[cfg(test)]
        if super::click_test::SEALED.get() {
            return None;
        }
        let total = jobs.len();
        let job = jobs.pop_front()?;
        let now = Instant::now();
        Some(Batch { path: job.path.clone(), current: job.start(), started: now, waiting: jobs, index: 1, total, results: Vec::new(), t0: now })
    }

    /// Check the current export; when it ends the next one starts. The
    /// outcome once all have ended (or one was cancelled).
    pub fn poll(&mut self) -> Option<Result<String, String>> {
        let r = self.current.result.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        let cancelled = self.current.cancel.load(Ordering::Relaxed);
        self.results.push(r);
        if !cancelled {
            if let Some(job) = self.waiting.pop_front() {
                self.path = job.path.clone();
                self.current = job.start();
                self.started = Instant::now();
                self.index += 1;
                return None;
            }
        }
        if self.total == 1 {
            return self.results.pop();
        }
        let ok = self.results.iter().filter(|r| r.is_ok()).count();
        let lines: Vec<String> = self
            .results
            .iter()
            .map(|r| match r {
                Ok(m) => m.clone(),
                Err(e) => format!("Failed: {e}"),
            })
            .collect();
        let head = if cancelled {
            format!("Cancelled: {ok} of {} exported.", self.total)
        } else {
            format!("{ok} of {} exported in {:.1} s.", self.total, self.t0.elapsed().as_secs_f64())
        };
        let text = format!("{head}
{}", lines.join("
"));
        Some(if ok == self.total { Ok(text) } else { Err(text) })
    }

    /// Stop the current export; the waiting ones don't start.
    pub fn cancel(&self) {
        self.current.cancel.store(true, Ordering::Relaxed);
    }

    /// How far the current export is (0..=1).
    pub fn fraction(&self) -> f64 {
        self.current.done.load(Ordering::Relaxed) as f64 / 1000.0
    }

    /// The files still waiting.
    fn waiting_names(&self) -> Vec<String> {
        self.waiting.iter().map(|j| file_name(&j.path)).collect()
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `p` or, when its name is taken (a file on disk or one in `taken`, any
/// extension), the same name numbered: "clip_export (2).mp4".
fn free_variant(p: &Path, taken: &[&Path]) -> PathBuf {
    let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    let ext = p.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "mp4".into());
    let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    // "name (3)" counts on from "name".
    let base = match stem.rsplit_once(" (") {
        Some((b, n)) if n.ends_with(')') && n[..n.len() - 1].parse::<u32>().is_ok() => b.to_string(),
        _ => stem.clone(),
    };
    let busy = |q: &Path| q.exists() || taken.iter().any(|t| t.with_extension("") == q.with_extension(""));
    if !busy(p) {
        return p.to_path_buf();
    }
    (2..).map(|n| dir.join(format!("{base} ({n}).{ext}"))).find(|q| !busy(q)).unwrap_or_else(|| p.to_path_buf())
}

pub enum ExportUi {
    None,
    /// Close the dialog (export finished, cancelled before starting, or hidden).
    Close,
    /// Hide the dialog; the exports keep running (progress in the status bar).
    Hide(Batch),
    /// Choose the output file in the file browser.
    Browse,
    /// Unmute (and un-solo) every channel, then the export goes on.
    UnmuteAll,
}

/// The user's Videos folder (Windows / Linux), if it exists.
fn videos_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let d = PathBuf::from(home).join("Videos");
    d.is_dir().then_some(d)
}

/// A free file name: <folder>/<stem>_export.mp4, numbered if taken. The
/// folder: 0 = next to the first clip, 1 = Videos, 2 = the last one used
/// (Videos until there is one).
fn default_path(ed: &Editor, folder: u8, last: &std::path::Path) -> PathBuf {
    let first = ed.clips.iter().min_by(|a, b| a.start.total_cmp(&b.start)).and_then(|c| ed.media_item(c.media)).map(|m| m.info.path.clone());
    let (dir, stem) = match &first {
        Some(p) => (
            p.parent().map(|d| d.to_path_buf()).unwrap_or_default(),
            p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Tiephoid".into()),
        ),
        None => (std::env::current_dir().unwrap_or_default(), "Tiephoid".into()),
    };
    let dir = match folder {
        0 => dir,
        1 => videos_dir().unwrap_or(dir),
        _ if last.is_dir() => last.to_path_buf(),
        _ => videos_dir().unwrap_or(dir),
    };
    let mut p = dir.join(format!("{stem}_export.mp4"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}_export ({n}).mp4"));
        n += 1;
    }
    p
}

impl ExportDialog {
    pub fn new(ed: &Editor, p: &super::prefs::Prefs) -> Self {
        ExportDialog {
            free: None,
            path: default_path(ed, p.export_folder, &p.export_dir),
            size: (p.export_size as usize).min(SIZES.len() - 1),
            quality: Quality::ALL[(p.export_quality as usize).min(2)],
            codec: match p.export_format {
                1 => VideoCodec::H264,
                2 if VideoCodec::Hevc.available() => VideoCodec::Hevc,
                3 if VideoCodec::Av1.available() => VideoCodec::Av1,
                0 => super::encpick::auto_codec(false, p.hw_encode),
                _ => VideoCodec::H264,
            },
            auto_format: p.export_format == 0,
            hw_encode: p.hw_encode,
            own_encoder: false,
            wav: false,
            loudness: None,
            media: if ed.mark_in.is_some() || ed.mark_out.is_some() { MediaSel::InOut } else { MediaSel::Whole },
            fill: false,
            burn: ed.cap_burn,
            detached: false,
            on_top: false,
            queue: Vec::new(),
            sound: SoundDraft {
                on: ed.multi_sound,
                names: ed.sound_tracks.iter().map(|n| {
                    let mut f = TextField::default();
                    f.set(n);
                    f
                }).collect(),
                outs: ed.tracks.iter().map(|t| t.out).collect(),
                base_open: true,
                open: vec![false; ed.sound_tracks.len()],
                scroll: 0,
                drag: None,
            },
            page: Page::Settings,
            pending: None,
            running: None,
            done: None,
            error: None,
        }
    }

    /// The sound track choices into the project (kept with it).
    pub fn apply_sound(&self, ed: &mut Editor) {
        ed.multi_sound = self.sound.on;
        ed.sound_tracks = self.sound.names();
        if self.sound.outs.len() == ed.tracks.len() {
            for (t, o) in ed.tracks.iter_mut().zip(&self.sound.outs) {
                t.out = *o;
            }
        }
    }

    /// The window again for exports running in the background.
    pub fn reopen(ed: &Editor, p: &super::prefs::Prefs, batch: Batch) -> Self {
        let mut d = Self::new(ed, p);
        d.path = batch.path.clone();
        d.running = Some(batch);
        d
    }

    /// Queue the current settings twice (for the usability check).
    #[cfg(test)]
    pub fn queue_twice(&mut self, ed: &Editor) {
        let (ow, oh) = self.out_size(ed);
        let (a, b) = self.range(ed);
        for _ in 0..2 {
            if let Ok(j) = self.job(ed, (a, b.max(a + 0.001)), ow, oh) {
                self.queue.push(j);
            }
        }
    }

    /// Screenshots: two sound tracks set up, on their page (or a channel
    /// muted and the question about it).
    #[cfg(test)]
    pub fn shot_sound(&mut self, ed: &mut Editor, ask: bool) {
        use crate::app::editor::TrackKind;
        let a = ed.tracks_of(TrackKind::Audio);
        while ed.tracks_of(TrackKind::Audio).len() < 3 {
            ed.add_track(TrackKind::Audio, "");
        }
        let a2 = ed.tracks_of(TrackKind::Audio);
        for (t, (label, out)) in a2.iter().zip([("Music", 0b11111u64), ("Voice EN", 0b100), ("Voice ZH", 0b10)]) {
            ed.tracks[*t].label = label.into();
            ed.tracks[*t].out = out;
        }
        let _ = a;
        self.sound.on = true;
        self.sound.names = ["Chinese", "English", "German", "Afrikaans"].iter().map(|n| {
            let mut f = TextField::default();
            f.set(n);
            f
        }).collect();
        self.sound.outs = ed.tracks.iter().map(|t| t.out).collect();
        self.sound.open = vec![false, true, false, false];
        self.sound.base_open = false;
        if ask {
            ed.tracks[a2[2]].enabled = false;
            ed.tracks[a2[0]].solo = true;
            self.page = Page::Ask(Go::Export);
        } else {
            self.page = Page::Tracks;
        }
    }

    #[cfg(test)]
    pub fn shot_settings(&mut self) {
        self.page = Page::Settings;
    }

    /// Screenshots: where the file goes, a preset picked, different exports queued.
    #[cfg(test)]
    pub fn shot_path(&mut self, p: PathBuf) {
        self.path = p;
    }

    #[cfg(test)]
    pub fn shot_preset(&mut self, i: usize) {
        let (_, _, size, wav, loud) = PRESETS[i];
        (self.loudness, self.size, self.quality, self.codec, self.wav) = (loud, size, Quality::High, self.preset_codec(size), wav);
        self.fill = SIZES[size].2 > SIZES[size].1;
        self.path.set_extension(if wav { "wav" } else { "mp4" });
    }

    #[cfg(test)]
    pub fn shot_job(&self, ed: &Editor) -> ExportJob {
        let (ow, oh) = self.out_size(ed);
        self.job(ed, self.range(ed), ow, oh).unwrap()
    }

    #[cfg(test)]
    pub fn shot_queue(&mut self, ed: &Editor) {
        let base = self.path.clone();
        for (i, tail) in [(0, ""), (2, " Short"), (3, " Feed"), (4, " Sound")] {
            let stem = base.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            self.path = base.with_file_name(format!("{stem}{tail}.mp4"));
            self.shot_preset(i);
            let (ow, oh) = self.out_size(ed);
            let (a, b) = self.range(ed);
            if let Ok(j) = self.job(ed, (a, b.max(a + 0.001)), ow, oh) {
                self.queue.push(j);
            }
        }
        self.path = base;
        self.shot_preset(0);
    }

    /// Usability audit: Media = first shot (vertical + fill + social keys).
    #[cfg(test)]
    pub fn pick_first_shot(&mut self, ed: &Editor) {
        self.page = Page::Settings;
        if let Some(s) = ed.shots.first() {
            self.select_shot(ed, s.id);
        }
    }

    #[cfg(test)]
    pub fn test_range(&self, ed: &Editor) -> (f64, f64) {
        self.range(ed)
    }

    #[cfg(test)]
    pub fn test_social_defaults(&self) -> (bool, bool, usize, usize) {
        let (w, h) = if self.size < SIZES.len() { (SIZES[self.size].1, SIZES[self.size].2) } else { (0, 0) };
        (self.exporting_shot(), self.fill, w, h)
    }

    /// Pick a shot for social export (vertical + fill + blue keys).
    fn select_shot(&mut self, ed: &Editor, id: u64) {
        self.media = MediaSel::Shot(id);
        if self.auto_format {
            self.codec = VideoCodec::H264;
        }
        self.size = 5; // Vertical 9:16
        self.fill = true;
        self.wav = false;
        self.path.set_extension("mp4");
        if let Some(sh) = ed.shots.iter().find(|s| s.id == id) {
            // Name the file after the shot so queued exports of several shots don't collide.
            let stem = self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "export".into());
            let base = stem.split("_Social_").next().or_else(|| stem.split("_Shot_").next()).unwrap_or(&stem);
            let safe: String = sh.name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
            let parent = self.path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            // ("Social 1" gives "_Social_1", not "_Social_Social_1".)
            let safe = safe.strip_prefix("Social_").unwrap_or(&safe);
            self.path = parent.join(format!("{base}_Social_{safe}.mp4"));
        }
    }

    /// The format a preset of output `size` gives: H.264 for social shapes
    /// (vertical, portrait), else the format picked for this PC (Automatic) or H.264.
    fn preset_codec(&self, size: usize) -> VideoCodec {
        if self.auto_format && !matches!(size, 5..=7) {
            super::encpick::auto_codec(false, self.hw_encode)
        } else {
            VideoCodec::H264
        }
    }

    /// True when the chosen media is a shot (social area).
    fn exporting_shot(&self) -> bool {
        matches!(self.media, MediaSel::Shot(_))
    }

    /// The export the settings describe, for `range`.
    fn job(&self, ed: &Editor, range: (f64, f64), ow: usize, oh: usize) -> Result<ExportJob, String> {
        // The file type follows the format (a browsed name may have come back as .mp4).
        let path = self.path.with_extension(if self.wav { "wav" } else { "mp4" });
        let social = self.exporting_shot();
        ExportJob::from_editor(ed, path, range, ow, oh, self.quality).map(|mut j| {
            j.set_sound_sets(ed.sound_sets_with(self.sound.on, &self.sound.names(), &self.sound.outs));
            j.settings.codec = self.codec;
            j.settings.own_encoder |= self.own_encoder && self.codec == crate::platform::hwenc::VideoCodec::H264;
            j.settings.video_bitrate = self.codec.bitrate_for(j.settings.video_bitrate);
            j.burn = self.burn;
            // Shots: compound orange + blue keys; compose at the sequence size
            // then fill into the vertical frame (same as the tracking preview).
            j.social = social;
            j.fill = self.fill || social;
            if social {
                let (sw, sh) = (ed.width.max(2) as usize & !1, ed.height.max(2) as usize & !1);
                if sw != ow || sh != oh {
                    j.compose = Some((sw, sh));
                }
            }
            j.loudness = self.loudness;
            j
        })
    }

    /// Its size as a popup window at UI scale `s`, and the strip that drags it (the title).
    pub fn popup_size(s: i32) -> (i32, i32, (i32, i32, i32, i32)) {
        let (w, h) = (600 * s, 456 * s);
        (w, h, (0, 0, w - 160 * s, 14 * s + crate::gfx::font::line_height(2 * s) + 10 * s))
    }

    /// Esc closes it: not while exporting, or while it asks or shows its sound page.
    pub fn esc_closes(&self) -> bool {
        !self.is_running() && matches!(self.page, Page::Settings)
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some() && self.done.is_none()
    }

    /// Output size for the current choice (even numbers, sequence aspect).
    fn out_size(&self, ed: &Editor) -> (usize, usize) {
        let (sw, sh) = (ed.width.max(2) as usize, ed.height.max(2) as usize);
        let (w, h) = (SIZES[self.size].1, SIZES[self.size].2);
        if w > 0 {
            return (w, h);
        }
        if h == 0 || h >= sh {
            (sw & !1, sh & !1)
        } else {
            ((sw * h / sh) & !1, h & !1)
        }
    }

    fn range(&self, ed: &Editor) -> (f64, f64) {
        match self.media {
            MediaSel::Whole => (0.0, ed.content_end()),
            MediaSel::InOut => ed.in_out(),
            MediaSel::Shot(id) => ed
                .shots
                .iter()
                .find(|s| s.id == id)
                .map(|s| (s.start, s.end))
                .unwrap_or((0.0, ed.content_end())),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, ed: &Editor) -> ExportUi {
        let th = ui.th;
        let s = ui.s();
        let full = ui.c.bounds();
        let b = if self.detached {
            full
        } else {
            ui.c.fill_rect(full, with_alpha(0, 140));
            let w = (600 * s).min(full.w - 40 * s);
            let h = (456 * s).min(full.h - 40 * s);
            
            full.center_sized(w, h)
        };
        ui.popup_box_r(b, if self.detached { 0 } else { 8 * s }, !self.detached);
        ui.c.push_clip(b);
        let pad = 14 * s;
        let inner = b.shrink_xy(pad, pad);
        let (title, rest) = inner.take_top(font::line_height(2 * s) + 10 * s);
        ui.c.text(title.x, title.y + 2 * s, "Export", 2 * s, th.text);
        // The x: closes, or hides a running export (it keeps going).
        let (x_closed, x_left) = ui.title_close(id("exp-x"), title);
        if self.detached {
            super::timeline_popups::pin_top_chip(ui, id("exp-pin"), title, x_left, &mut self.on_top);
        }
        let rh = 24 * s;
        let (footer, body) = rest.take_bottom(rh + 8 * s);
        let bw = 110 * s;
        let right = Rect::new(footer.right() - bw, footer.bottom() - rh, bw, rh);
        let left = Rect::new(right.x - bw - 8 * s, right.y, bw, rh);
        let far_left = Rect::new(left.x - bw - 8 * s, right.y, bw, rh);
        let mut result = ExportUi::None;
        if x_closed && self.running.is_none() {
            result = ExportUi::Close;
        }

        // Finished (the next queued one starts by itself)?
        if let Some(b) = self.running.as_mut() {
            if self.done.is_none() {
                self.done = b.poll();
            }
        }

        if let Some(done) = &self.done {
            let (msg, col) = match done {
                Ok(m) => (m.clone(), th.ok_text),
                Err(e) => (format!("Export failed: {e}"), th.warn_text),
            };
            wrap_text(ui, Rect::new(body.x, body.y + 10 * s, body.w, body.h - 10 * s), &msg, col);
            if ui.accent_button(id("exp-close"), right, "Close") {
                result = ExportUi::Close;
            }
        } else if let Some(bt) = &self.running {
            // Progress view.
            let frac = bt.fraction();
            let el = bt.started.elapsed().as_secs_f64();
            let eta = if frac > 0.01 { el / frac - el } else { 0.0 };
            let what = if bt.total > 1 { format!("Export {} of {}: writing {}", bt.index, bt.total, bt.path.display()) } else { format!("Writing {}", bt.path.display()) };
            ui.text_left(Rect::new(body.x, body.y + 6 * s, body.w, 18 * s), &what, th.text_dim);
            let bar = Rect::new(body.x, body.y + 40 * s, body.w, 18 * s);
            ui.progress_bar(bar, frac as f32, false);
            ui.text_center(bar, &format!("{:.0}%", frac * 100.0), th.text);
            ui.text_left(
                Rect::new(body.x, bar.bottom() + 10 * s, body.w, 18 * s),
                &format!("{:.0} s elapsed, about {:.0} s left", el, eta.max(0.0)),
                th.text_faint,
            );
            let next = bt.waiting_names();
            if !next.is_empty() {
                let nr = Rect::new(body.x, bar.bottom() + 36 * s, body.w, (body.bottom() - bar.bottom() - 36 * s).max(0));
                wrap_text(ui, nr, &format!("Then: {}", next.join(", ")), th.text_faint);
            }
            let hide = ui.button(id("exp-hide"), left, "Hide") || x_closed;
            if ui.button(id("exp-cancel"), right, if bt.total > bt.index { "Cancel all" } else { "Cancel" }) {
                bt.cancel();
            }
            ui.tip(right, "Stop this export (its unfinished file is deleted); queued ones don't start");
            if hide {
                if let Some(b) = self.running.take() {
                    result = ExportUi::Hide(b);
                }
            }
        } else if self.page == Page::Tracks {
            if self.tracks_page(ui, ed, body, footer) {
                self.page = Page::Settings;
            }
        } else if let Page::Ask(go) = self.page {
            match self.ask_page(ui, ed, body, footer, go) {
                Some(Answer::Back) => self.page = Page::Settings,
                Some(Answer::AsItIs) => {
                    self.page = Page::Settings;
                    self.pending = Some(go);
                }
                Some(Answer::Unmute) => {
                    self.page = Page::Settings;
                    self.pending = Some(go);
                    result = ExportUi::UnmuteAll;
                }
                None => {}
            }
        } else {
            // Settings view: right-aligned labels, compact selects for multi-option rows.
            let form = FormCol::new(ui, body.x, body.w, &["File", "Preset", "Size", "Loudness", "Quality", "Format", "Range", "Captions", "Sound", "Queue", "Cropped"]);
            let mut y = body.y;
            let step = rh + 6 * s;
            // File
            let r = form.label(ui, y, rh, "File");
            let cw = 96 * s;
            let pr = Rect::new(r.x, r.y, (r.w - cw - 8 * s).max(0), r.h);
            ui.c.push_clip(pr);
            let full = self.path.display().to_string();
            let mut shown_t = full.clone();
            while ui.measure(&shown_t) > pr.w && shown_t.chars().count() > 4 {
                let rest: String = shown_t.trim_start_matches("...").chars().skip(1).collect();
                shown_t = format!("...{rest}");
            }
            ui.text_left(pr, &shown_t, th.text);
            ui.c.pop_clip();
            ui.tip(pr, &full);
            if ui.button(id("exp-browse"), Rect::new(r.right() - cw, r.y, cw, rh), "Change...") {
                result = ExportUi::Browse;
            }
            ui.tip(Rect::new(r.right() - cw, r.y, cw, rh), "Choose the folder and file name for the export");
            y += step;
            // Preset
            {
                let r = form.label(ui, y, rh, "Preset");
                let labels: Vec<&str> = PRESETS.iter().map(|(n, ..)| *n).collect();
                let tips: Vec<&str> = PRESETS.iter().map(|(_, t, ..)| *t).collect();
                let cur = PRESETS.iter().position(|(_, _, size, wav, loud)| {
                    self.loudness == *loud && if *wav { self.wav } else { !self.wav && self.size == *size && self.quality == Quality::High && self.codec == self.preset_codec(*size) }
                });
                let face = if cur.is_none() { Some("Custom") } else { None };
                let sel = cur.unwrap_or(0);
                let shown = face.unwrap_or(labels[sel]);
                let sw = form::select_w(ui, shown, r.w);
                let sr = Rect::new(r.x, r.y, sw, rh);
                if let Some(i) = form::select_face(ui, id("exp-preset"), sr, face, &labels, &tips, sel, &[]) {
                    let (_, _, size, wav, loud) = PRESETS[i];
                    self.loudness = loud;
                    if wav {
                        self.wav = true;
                        self.path.set_extension("wav");
                    } else {
                        (self.size, self.quality, self.codec, self.wav) = (size, Quality::High, self.preset_codec(size), false);
                        self.fill = SIZES[size].1 > 0 && SIZES[size].2 > SIZES[size].1;
                        self.path.set_extension("mp4");
                    }
                }
            }
            y += step;
            // Size
            {
                let r = form.label(ui, y, rh, "Size");
                let size_labels: Vec<String> = SIZES
                    .iter()
                    .enumerate()
                    .map(|(i, (label, ..))| if i == 0 { format!("{label} {}x{}", ed.width, ed.height) } else { (*label).to_string() })
                    .collect();
                let refs: Vec<&str> = size_labels.iter().map(|s| s.as_str()).collect();
                let tips = [
                    "The sequence's own frame size",
                    "1920 x 1080 (or sequence aspect at 1080 high)",
                    "1280 x 720",
                    "854 x 480",
                    "3840 x 2160 (YouTube 4K)",
                    "1080 x 1920 for Shorts, Reels and TikTok",
                    "1080 x 1080 square",
                    "1080 x 1350 portrait 4:5",
                ];
                let sw = form::select_w(ui, refs.get(self.size).copied().unwrap_or(""), r.w);
                if let Some(i) = form::select_tips(ui, id("exp-size"), Rect::new(r.x, r.y, sw, rh), &refs, &tips, self.size, &[]) {
                    self.size = i;
                }
            }
            y += step;
            // Cropped / fill when the frame shape differs.
            let (fw_, fh_) = (SIZES[self.size].1, SIZES[self.size].2);
            let other_shape = fw_ > 0 && (fw_ as i64 * ed.height as i64 - fh_ as i64 * ed.width as i64).abs() > (fw_ as i64 * ed.height as i64) / 50;
            if other_shape {
                let r = form.label(ui, y, rh, "Cropped");
                let mut fill = self.fill;
                ui.tip(r, "On: the picture fills the frame, its sides (or top and bottom) cropped. Off: the whole picture, with black bars.");
                if ui.checkbox(id("exp-fill"), r, "Fill the frame, edges cropped", &mut fill) {
                    self.fill = fill;
                }
                y += step;
            }
            // Loudness
            {
                let r = form.label(ui, y, rh, "Loudness");
                let mut opts: Vec<(Option<f64>, String, String)> = vec![(None, "As mixed".into(), "The sound exactly as mixed (no change)".into())];
                opts.extend(crate::app::export::LOUDNESS.iter().map(|(v, who)| {
                    (Some(*v), format!("{v:.0} LUFS"), format!("The whole mix measured first, then raised or lowered to {v:.0} LUFS (where {who} play it); peaks kept under -1 dB"))
                }));
                let labels: Vec<&str> = opts.iter().map(|(_, l, _)| l.as_str()).collect();
                let tips: Vec<&str> = opts.iter().map(|(_, _, t)| t.as_str()).collect();
                let cur = opts.iter().position(|(v, ..)| self.loudness == *v).unwrap_or(0);
                let sw = form::select_w(ui, labels[cur], r.w);
                if let Some(i) = form::select_tips(ui, id("exp-loud"), Rect::new(r.x, r.y, sw, rh), &labels, &tips, cur, &[]) {
                    self.loudness = opts[i].0;
                }
            }
            y += step;
            // Quality
            {
                let r = form.label(ui, y, rh, "Quality");
                let labels: Vec<&str> = Quality::ALL.iter().map(|q| q.label()).collect();
                let cur = Quality::ALL.iter().position(|q| *q == self.quality).unwrap_or(0);
                let sw = form::select_w(ui, labels[cur], r.w);
                if let Some(i) = form::select(ui, id("exp-q"), Rect::new(r.x, r.y, sw, rh), &labels, cur) {
                    self.quality = Quality::ALL[i];
                }
            }
            y += step;
            // Format (codecs + WAV)
            {
                let r = form.label(ui, y, rh, "Format");
                let mut labels = Vec::new();
                let mut tips = Vec::new();
                let mut enabled = Vec::new();
                for c in VideoCodec::ALL.iter() {
                    labels.push(c.label());
                    tips.push(match c {
                        VideoCodec::H264 => "H.264: plays everywhere (phones, browsers, every editor). Socials use it",
                        VideoCodec::Hevc => "HEVC: about a third smaller at the same look; needs a hardware encoder; most new devices play it",
                        VideoCodec::Av1 => "AV1: about half the size at the same look; needs a hardware encoder (Intel Arc, AMD RX 7000, NVIDIA RTX 40); YouTube and modern browsers play it",
                    });
                    enabled.push(c.available());
                }
                labels.push("WAV (sound only)");
                tips.push("Just the sound: the whole mix as an uncompressed 16-bit 48 kHz stereo WAV file");
                enabled.push(true);
                let cur = if self.wav {
                    labels.len() - 1
                } else {
                    VideoCodec::ALL.iter().position(|c| *c == self.codec).unwrap_or(0)
                };
                let sw = form::select_w(ui, labels[cur], (r.w - 120 * s).max(80 * s));
                if self.auto_format && !self.wav {
                    let why = super::encpick::why(self.exporting_shot(), self.hw_encode);
                    if super::encpick::auto_codec(self.exporting_shot(), self.hw_encode) == self.codec {
                        ui.tip(Rect::new(r.x, r.y, sw, rh), &format!("Picked for this PC: {why} (Preferences > Export > Format)"));
                    }
                }
                if let Some(i) = form::select_tips(ui, id("exp-format"), Rect::new(r.x, r.y, sw, rh), &labels, &tips, cur, &enabled) {
                    if i == labels.len() - 1 {
                        self.wav = true;
                        self.path.set_extension("wav");
                    } else {
                        self.codec = VideoCodec::ALL[i];
                        self.wav = false;
                        self.path.set_extension("mp4");
                    }
                }
                if !self.wav && self.codec == VideoCodec::H264 {
                    let ol = "Own encoder";
                    let orr = Rect::new(r.x + sw + 8 * s, r.y, ui.measure(ol) + 16 * s, rh);
                    if orr.right() <= r.right() {
                        if chip(ui, id("exp-own"), orr, ol, self.own_encoder) {
                            self.own_encoder = !self.own_encoder;
                        }
                        ui.tip(orr, "Make the H.264 with Tiephoid's own encoder instead of the graphics card's (it is used anyway where there is none). Slower than a graphics card, the same everywhere.");
                    }
                }
            }
            y += step;
            // Range: whole timeline, In–Out, or a Social (vertical export range).
            {
                let r = form.label(ui, y, rh, "Range");
                if let MediaSel::Shot(id) = self.media {
                    if !ed.shots.iter().any(|s| s.id == id) {
                        self.media = MediaSel::Whole;
                    }
                }
                let whole = format!("Whole {}", timecode(ed.to_play(ed.content_end()), ed.fps));
                let mut labels: Vec<String> = vec![whole];
                let mut tips: Vec<String> = vec!["The whole edit from the start to the end of content, closed areas left out".into()];
                let mut kinds: Vec<MediaSel> = vec![MediaSel::Whole];
                if ed.mark_in.is_some() || ed.mark_out.is_some() {
                    let (a, bb) = ed.in_out();
                    labels.push(format!("In–Out {}", timecode(ed.to_play(bb) - ed.to_play(a), ed.fps)));
                    tips.push("Only between the In and Out marks".into());
                    kinds.push(MediaSel::InOut);
                }
                for sh in &ed.shots {
                    labels.push(format!("{} {}", sh.name, timecode(ed.to_play(sh.end) - ed.to_play(sh.start), ed.fps)));
                    tips.push("Export this Social only: vertical + fill, orange and blue keyframes together. Normal Whole / In–Out export never uses blue social keys.".into());
                    kinds.push(MediaSel::Shot(sh.id));
                }
                let cur = kinds.iter().position(|k| *k == self.media).unwrap_or(0);
                let label_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                let tip_refs: Vec<&str> = tips.iter().map(|s| s.as_str()).collect();
                let sw = form::select_w(ui, label_refs[cur], r.w);
                if kinds.len() == 1 {
                    ui.text_left(r, label_refs[0], th.text);
                } else if let Some(i) = form::select_tips(ui, id("exp-range"), Rect::new(r.x, r.y, sw, rh), &label_refs, &tip_refs, cur, &[]) {
                    match kinds[i] {
                        MediaSel::Shot(id) => self.select_shot(ed, id),
                        other => {
                            // (From a Social back to the format picked for this PC.)
                            if self.auto_format && self.exporting_shot() {
                                self.codec = super::encpick::auto_codec(false, self.hw_encode);
                            }
                            self.media = other;
                        }
                    }
                }
                ui.tip(r, "Whole / In–Out leave blue social keys unused. A Social range uses them and defaults to vertical 9:16 with Fill.");
            }
            y += step;
            // Captions
            {
                let r = form.label(ui, y, rh, "Captions");
                let n = ed.captions.len();
                if n == 0 || self.wav {
                    let why = if self.wav { "None (sound only)" } else { "None in this project" };
                    ui.text_left(r, why, th.text_faint);
                } else {
                    let a = format!(".srt only ({n})");
                    let b = "Burn into video";
                    if let Some(left) = form::pair(ui, id("exp-burn"), r, &a, b, !self.burn) {
                        self.burn = !left;
                    }
                    ui.tip(r, "Burn: draw captions into the picture in the caption style; the .srt is written too. .srt only: players show them as subtitles that can be turned off.");
                }
            }
            y += step;
            // Sound
            {
                let r = form.label(ui, y, rh, "Sound");
                let setup_w = if self.sound.on { ui.measure("Set up...") + 16 * s } else { 0 };
                let pr = Rect::new(r.x, r.y, (r.w - setup_w - 8 * s).max(80 * s), rh);
                if let Some(left) = form::pair(ui, id("exp-sound"), pr, "One mix", "Several tracks", !self.sound.on) {
                    self.sound.on = !left;
                    if self.sound.on && self.sound.names.is_empty() {
                        if self.sound.outs.len() != ed.tracks.len() {
                            self.sound.outs = ed.tracks.iter().map(|t| t.out).collect();
                        }
                        self.sound.add_track();
                        self.page = Page::Tracks;
                    }
                }
                ui.tip(pr, if self.sound.on {
                    "Several sound tracks in one file, each with its own name"
                } else {
                    "Everything heard on the timeline, mixed into one sound track"
                });
                if self.sound.on {
                    let sr = Rect::new(r.right() - setup_w, r.y, setup_w, rh);
                    if ui.button(id("exp-sound-setup"), sr, "Set up...") {
                        self.page = Page::Tracks;
                    }
                    ui.tip(sr, "Name the sound tracks and choose the channels in each");
                }
            }
            y += step;
            // Queued exports.
            if !self.queue.is_empty() {
                let r = form.label(ui, y, rh, "Queue");
                let cl = "Clear";
                let cw = ui.measure(cl) + 16 * s;
                let names: Vec<String> = self.queue.iter().map(|j| file_name(&j.path)).collect();
                let lr = Rect::new(r.x, r.y, (r.w - cw - 8 * s).max(0), rh);
                ui.c.push_clip(lr);
                ui.text_left(lr, &format!("{}: {}", names.len(), names.join(", ")), th.text);
                ui.c.pop_clip();
                ui.tip(lr, &format!("Waiting to export, in this order (each with the timeline as it was when added):\n{}", names.join("\n")));
                let crr = Rect::new(r.right() - cw, r.y, cw, rh);
                if ui.button(id("exp-qclear"), crr, cl) {
                    self.queue.clear();
                }
                ui.tip(crr, "Empty the queue");
                y += step;
            }
            y += 6 * s;
            // Estimate.
            let (ow, oh) = self.out_size(ed);
            let (a, bb) = self.range(ed);
            let dummy = self.job(ed, (a, bb.max(a + 0.001)), ow, oh);
            let info = match &dummy {
                Ok(j) if self.wav => format!("Sound only: 48 kHz stereo, about {:.0} MB", (j.range.1 - j.range.0) * 48000.0 * 4.0 * j.sound_count() as f64 / 1e6),
                Ok(j) => {
                    let mb = (j.settings.video_bitrate as f64 + j.settings.audio_bitrate as f64 * j.sound_count() as f64) * (j.range.1 - j.range.0) / 8.0 / 1e6;
                    format!("{}x{}, {:.1} Mbit/s - about {:.0} MB", ow, oh, j.settings.video_bitrate as f64 / 1e6, mb)
                }
                Err(e) => e.clone(),
            };
            ui.text_left(Rect::new(body.x, y, body.w, rh), &info, th.text_faint);
            // Will it fit? (Looked at again every few seconds, not every frame.)
            let need_mb = match &dummy {
                Ok(j) if self.wav => (j.range.1 - j.range.0) * 48000.0 * 4.0 * j.sound_count() as f64 / 1e6,
                Ok(j) => (j.settings.video_bitrate as f64 + j.settings.audio_bitrate as f64 * j.sound_count() as f64) * (j.range.1 - j.range.0) / 8.0 / 1e6,
                Err(_) => 0.0,
            };
            let stale = self.free.as_ref().is_none_or(|(p, t, _)| *p != self.path || t.elapsed().as_secs() >= 3);
            if stale {
                self.free = Some((self.path.clone(), std::time::Instant::now(), crate::platform::free_space(&self.path)));
            }
            if let Some((_, _, Some(free))) = &self.free {
                let free_mb = *free as f64 / 1e6;
                let reserve_mb = crate::app::proxy::DISK_RESERVE as f64 / 1e6;
                // Same spirit as proxies: estimate = bitrate × time / 8; leave spare free.
                if need_mb + reserve_mb > free_mb {
                    y += rh;
                    let msg = if need_mb > free_mb {
                        format!("The drive has only {:.1} GB free; this export may need about {:.1} GB", free_mb / 1000.0, need_mb / 1000.0)
                    } else {
                        format!("The drive has {:.1} GB free; after this export (~{:.1} GB) less than 2 GB would remain", free_mb / 1000.0, need_mb / 1000.0)
                    };
                    ui.text_left(Rect::new(body.x, y, body.w, rh), &msg, th.caution_text);
                }
            }
            if let Some(e) = &self.error {
                ui.text_left(Rect::new(body.x, y + rh, body.w, rh), e, th.warn_text);
            }
            if ui.button(id("exp-cancel0"), far_left, "Cancel") {
                result = ExportUi::Close;
            }
            // Export / Add to queue: first a word about muted or soloed channels.
            let mut go = self.pending.take();
            if ui.button(id("exp-qadd"), left, "Add to queue") {
                go = self.ask_first(ed, Go::Queue);
            }
            ui.tip(left, "Keep this export (file, settings and the timeline as it is now) in a queue; change the settings and add more, then export them all in a row");
            if self.queue.is_empty() {
                if ui.accent_button(id("exp-go"), right, "Export") {
                    go = self.ask_first(ed, Go::Export);
                }
            } else {
                let go_l = format!("Export queue ({})", self.queue.len());
                let gw = (ui.measure(&go_l) + 24 * s).max(bw);
                let wide = Rect::new(right.right() - gw, right.y, gw, rh);
                if ui.accent_button(id("exp-go"), wide, &go_l) {
                    self.running = Batch::start(std::mem::take(&mut self.queue).into());
                }
                ui.tip(wide, "Export the queued files one after another (the settings above aren't in the queue unless added)");
            }
            if go == Some(Go::Queue) {
                match self.job(ed, (a, bb), ow, oh) {
                    Ok(job) => {
                        self.error = None;
                        self.queue.push(job);
                        // The next one gets a name of its own.
                        let taken: Vec<&Path> = self.queue.iter().map(|j| j.path.as_path()).collect();
                        self.path = free_variant(&self.path, &taken);
                    }
                    Err(e) => self.error = Some(e),
                }
            } else if go == Some(Go::Export) {
                self.path.set_extension(if self.wav { "wav" } else { "mp4" });
                match self.job(ed, (a, bb), ow, oh) {
                    Ok(job) => self.running = Batch::start(VecDeque::from([job])),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        ui.c.pop_clip();
        result
    }
}

/// The answer to "some channels are muted or soloed".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Back,
    AsItIs,
    Unmute,
}

impl ExportDialog {
    /// `go` now, or first the question when channels are muted or soloed.
    fn ask_first(&mut self, ed: &Editor, go: Go) -> Option<Go> {
        let (muted, soloed) = ed.muted_and_soloed();
        if muted.is_empty() && soloed.is_empty() {
            Some(go)
        } else {
            self.page = Page::Ask(go);
            None
        }
    }

    /// The question about muted / soloed channels.
    fn ask_page(&mut self, ui: &mut Ui, ed: &Editor, body: Rect, footer: Rect, go: Go) -> Option<Answer> {
        let th = ui.th;
        let s = ui.s();
        let rh = 24 * s;
        let (muted, soloed) = ed.muted_and_soloed();
        let mut text = String::from("Some channels won't be heard in the export as things are:\n");
        if !muted.is_empty() {
            text += &format!("Muted: {}\n", muted.join(", "));
        }
        if !soloed.is_empty() {
            text += &format!("Soloed (only these are heard): {}\n", soloed.join(", "));
        }
        text += "\nExport as it is, or turn every channel on first (mutes and solos off; Ctrl+Z brings them back)?";
        wrap_text(ui, Rect::new(body.x, body.y + 6 * s, body.w, body.h - 6 * s), &text, th.text);
        let labels = ["Cancel", "Continue as it is", "Unmute all"];
        let ws: Vec<i32> = labels.iter().map(|l| ui.measure(l) + 28 * s).collect();
        let mut x = footer.right();
        let mut rects = [Rect::default(); 3];
        for i in (0..3).rev() {
            x -= ws[i];
            rects[i] = Rect::new(x, footer.bottom() - rh, ws[i], rh);
            x -= 8 * s;
        }
        let mut out = None;
        if ui.button(id("exp-ask-back"), rects[0], labels[0]) || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
            out = Some(Answer::Back);
        }
        if ui.button(id("exp-ask-asis"), rects[1], labels[1]) {
            out = Some(Answer::AsItIs);
        }
        ui.tip(rects[1], if go == Go::Queue { "Queue it with those channels left out" } else { "Export with those channels left out" });
        if ui.accent_button(id("exp-ask-unmute"), rects[2], labels[2]) {
            out = Some(Answer::Unmute);
        }
        ui.tip(rects[2], "Every channel heard (mutes and solos off), then the export goes on");
        out
    }

    /// The sound tracks page: the baseline (the channels every new track
    /// starts with), then a section per track (open it to tick its channels),
    /// each dragged by its handle to put the tracks in order (the first plays
    /// first). True: done.
    fn tracks_page(&mut self, ui: &mut Ui, ed: &Editor, body: Rect, footer: Rect) -> bool {
        let th = ui.th;
        let s = ui.s();
        let rh = 24 * s;
        if self.sound.outs.len() != ed.tracks.len() {
            self.sound.outs = ed.tracks.iter().map(|t| t.out).collect();
        }
        if self.sound.open.len() != self.sound.names.len() {
            self.sound.open.resize(self.sound.names.len(), true);
        }
        let audio: Vec<usize> = (0..ed.tracks.len()).filter(|&t| ed.tracks[t].kind == crate::app::editor::TrackKind::Audio).collect();
        let name_of = |t: usize| {
            let tr = &ed.tracks[t];
            if tr.label.trim().is_empty() { tr.name.clone() } else { format!("{}  {}", tr.name, tr.label.trim()) }
        };
        let view = Rect::new(body.x, body.y, body.w, (footer.y - 4 * s - body.y).max(0));
        // How tall it all is (to scroll), at this size.
        let n = self.sound.names.len();
        let sec_h = |open: bool| rh + 6 * s + if open { audio.len() as i32 * (rh - 2 * s) + 4 * s } else { 0 };
        let content = 2 * rh + sec_h(self.sound.base_open) + 8 * s + (0..n).map(|k| sec_h(self.sound.open[k]) + 6 * s).sum::<i32>();
        let max_scroll = (content - view.h).max(0);
        if ui.hover(view) && ui.inp.wheel != 0.0 {
            self.sound.scroll -= (ui.inp.wheel * 40.0 * s as f32) as i32;
        }
        self.sound.scroll = self.sound.scroll.clamp(0, max_scroll);
        ui.c.push_clip(view);
        let mut y = view.y - self.sound.scroll;
        y = wrap_para(ui, Rect::new(view.x, y, view.w, 3 * rh), "Baseline: the channels every sound track starts with (ticking one here ticks it in every track). Then open a track to choose its channels. Drag a track by its handle to put them in order: the first plays first.", th.text_faint);
        y += 6 * s;
        let x0 = view.x;
        let w = view.w - if max_scroll > 0 { 8 * s } else { 0 };
        // A section's box and header; returns the header rect.
        let section = |ui: &mut Ui, y: i32, open: bool| -> Rect {
            let r = Rect::new(x0, y, w, sec_h(open));
            ui.c.fill_round_rect(r, 6 * s, th.panel_alt);
            ui.outline(r, 6 * s, false);
            Rect::new(r.x + 6 * s, r.y + 3 * s, r.w - 12 * s, rh)
        };
        // One channel's tick in a section.
        let row = |ui: &mut Ui, wid: u64, y: i32, t: usize, on: &mut bool| -> bool {
            let r = Rect::new(x0 + 34 * s, y, w - 44 * s, rh - 2 * s);
            ui.checkbox(wid, r, &name_of(t), on)
        };
        // -- the baseline
        let hr = section(ui, y, self.sound.base_open);
        let count = audio.iter().filter(|&&t| self.sound.outs[t] & 1 != 0).count();
        let cr = Rect::new(hr.x, hr.y, hr.w, rh);
        let hb = ui.behave(id("exp-snd-base-hdr"), cr);
        ui.icon(Rect::new(hr.x + 2 * s, hr.y + 4 * s, rh - 8 * s, rh - 8 * s), if self.sound.base_open { crate::ui::Icon::ChevronDown } else { crate::ui::Icon::ChevronRight }, th.text_dim);
        ui.text_left(Rect::new(hr.x + rh, hr.y, 160 * s, rh), "Baseline", th.text);
        ui.text_left(Rect::new(hr.right() - 150 * s, hr.y, 150 * s, rh), &format!("{count} of {} channels", audio.len()), th.text_faint);
        ui.tip(cr, "The channels every sound track starts with (music, ambience, effects): ticking or unticking one here does it in every track");
        if hb.clicked {
            self.sound.base_open = !self.sound.base_open;
        }
        let mut yy = hr.bottom() + 4 * s;
        if self.sound.base_open {
            for &t in &audio {
                let mut on = self.sound.outs[t] & 1 != 0;
                if row(ui, id_n("exp-snd-base", t), yy, t, &mut on) {
                    // Into (or out of) every track too.
                    let all = ((1u64 << (n + 1)) - 1) & !1;
                    let o = &mut self.sound.outs[t];
                    *o = if on { *o | 1 | all } else { *o & !1 & !all };
                }
                yy += rh - 2 * s;
            }
        }
        y += sec_h(self.sound.base_open) + 8 * s;
        // -- the tracks, in order
        let mut tops = Vec::with_capacity(n);
        let mut remove = None;
        let mut toggle = None;
        let mut start_drag = None;
        for k in 0..n {
            let open = self.sound.open[k];
            tops.push(y);
            let dragged = self.sound.drag.is_some_and(|d| d.0 == k);
            let hr = section(ui, y, open);
            if dragged {
                ui.c.stroke_rect(Rect::new(x0, y, w, sec_h(open)), 2 * s, th.accent_hover);
            }
            // The handle: three bars.
            let hd = Rect::new(hr.x, hr.y, 16 * s, rh);
            let hb = ui.behave(id_n("exp-snd-hdl", k), hd);
            for i in 0..3 {
                ui.c.fill_rect(Rect::new(hd.x + 3 * s, hd.y + 7 * s + i * 4 * s, 10 * s, (s + s / 2).max(1)), if hb.hovered || dragged { th.text } else { th.text_dim });
            }
            ui.tip(hd, "Drag up or down to change the order (the first plays first)");
            if hb.hovered || dragged {
                ui.st.cursor = crate::platform::Cursor::Move;
            }
            if hb.hovered && ui.inp.pressed[0] {
                start_drag = Some((k, ui.inp.my - y));
            }
            let ch = Rect::new(hd.right() + 2 * s, hr.y, rh - 4 * s, rh);
            if ui.icon_button(id_n("exp-snd-open", k), ch.shrink_xy(0, 4 * s), if open { crate::ui::Icon::ChevronDown } else { crate::ui::Icon::ChevronRight }, false) {
                toggle = Some(k);
            }
            ui.tip(ch, if open { "Close: hide its channels" } else { "Open: choose its channels" });
            ui.text_left(Rect::new(ch.right() + 2 * s, hr.y, 22 * s, rh), &format!("{}.", k + 1), th.text_dim);
            let fr = Rect::new(ch.right() + 24 * s, hr.y + 2 * s, (hr.w - 300 * s).max(80 * s), rh - 4 * s);
            self.sound.names[k].ui(ui, fr, &format!("Sound {} (e.g. English)", k + 1));
            ui.tip(fr, "The track's name, shown in players");
            let count = audio.iter().filter(|&&t| (self.sound.outs[t] >> (k + 1)) & 1 != 0).count();
            ui.text_left(Rect::new(fr.right() + 10 * s, hr.y, 120 * s, rh), &format!("{count} channel{}", if count == 1 { "" } else { "s" }), th.text_faint);
            let xr = Rect::new(hr.right() - 20 * s, hr.y + 3 * s, 18 * s, rh - 6 * s);
            if ui.button(id_n("exp-snd-x", k), xr, "x") {
                remove = Some(k);
            }
            ui.tip(xr, "Remove this sound track");
            let mut yy = hr.bottom() + 4 * s;
            if open {
                for &t in &audio {
                    let bit = 1u64 << (k + 1);
                    let mut on = self.sound.outs[t] & bit != 0;
                    if row(ui, id_n("exp-snd-in", t * 64 + k), yy, t, &mut on) {
                        let o = &mut self.sound.outs[t];
                        *o = if on { *o | bit } else { *o & !bit };
                    }
                    yy += rh - 2 * s;
                }
            }
            y += sec_h(open) + 6 * s;
        }
        // Dragging a track: where it would go (a line), moved when let go.
        if let Some((k, _)) = start_drag {
            self.sound.drag = Some((k, 0));
        }
        if let Some((from, _)) = self.sound.drag {
            let my = ui.inp.my;
            let to = tops.iter().rposition(|&t| my >= t).unwrap_or(0).min(n.saturating_sub(1));
            if to != from {
                let ly = if to > from { tops.get(to + 1).copied().unwrap_or(y) - 3 * s } else { tops[to] - 3 * s };
                ui.c.fill_rect(Rect::new(x0, ly - s, w, 2 * s), th.accent);
            }
            // Near the edges: it scrolls.
            if my < view.y + rh {
                self.sound.scroll -= 6 * s;
            } else if my > view.bottom() - rh {
                self.sound.scroll += 6 * s;
            }
            if !ui.inp.down[0] {
                self.sound.drag = None;
                self.sound.move_track(from, to);
            }
        }
        ui.c.pop_clip();
        if max_scroll > 0 {
            let tr = Rect::new(view.right() - 5 * s, view.y, 4 * s, view.h);
            ui.c.fill_round_rect(tr, 2 * s, with_alpha(th.text_faint, 60));
            let th_h = (view.h * view.h / content.max(1)).max(20 * s);
            let ty = view.y + ((view.h - th_h) as i64 * self.sound.scroll as i64 / max_scroll.max(1) as i64) as i32;
            ui.c.fill_round_rect(Rect::new(tr.x, ty, tr.w, th_h), 2 * s, th.text_dim);
        }
        if let Some(k) = toggle {
            self.sound.open[k] = !self.sound.open[k];
        }
        if let Some(k) = remove {
            self.sound.remove_track(k);
        }
        // Footer: add a track, done.
        let al = "+ Add sound track";
        let aw = ui.measure(al) + 24 * s;
        let ar = Rect::new(footer.x, footer.bottom() - rh, aw, rh);
        if ui.button(id("exp-snd-add"), ar, al) && self.sound.names.len() < 63 {
            self.sound.add_track();
            // Into view: the new one is last.
            self.sound.scroll = i32::MAX;
        }
        ui.tip(ar, "Another sound track (e.g. another language), the baseline channels ticked");
        let dw = 110 * s;
        let dr = Rect::new(footer.right() - dw, footer.bottom() - rh, dw, rh);
        let enter = self.sound.names.iter().any(|f| f.focused) && ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Enter);
        ui.accent_button(id("exp-snd-done"), dr, "Done") || enter
    }
}

/// A toggle chip: filled when `on`. Returns true when clicked.
fn chip(ui: &mut Ui, wid: u64, r: Rect, label: &str, on: bool) -> bool {
    let b = ui.behave(wid, r);
    let col = ui.chip_face(r, ui.radius(), on, b.hovered);
    ui.text_center(r, label, col);
    b.clicked
}

/// Draw text wrapped at word boundaries inside `r` (a newline starts a new line).
fn wrap_text(ui: &mut Ui, r: Rect, text: &str, col: u32) {
    let mut y = r.y;
    for para in text.split('\n') {
        if para.is_empty() {
            y += ui.m.row_h / 2; // a blank line: a gap
            continue;
        }
        y = wrap_para(ui, Rect::new(r.x, y, r.w, (r.bottom() - y).max(0)), para, col);
    }
}

/// One paragraph of `wrap_text`; returns the y below it.
fn wrap_para(ui: &mut Ui, r: Rect, text: &str, col: u32) -> i32 {
    let lh = ui.m.row_h;
    let mut y = r.y;
    let mut line = String::new();
    for word in text.split(' ') {
        let try_line = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if ui.measure(&try_line) > r.w && !line.is_empty() {
            ui.text_left(Rect::new(r.x, y, r.w, lh), &line, col);
            y += lh;
            line = word.to_string();
        } else {
            line = try_line;
        }
    }
    if !line.is_empty() {
        ui.text_left(Rect::new(r.x, y, r.w, lh), &line, col);
        y += lh;
    }
    y
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::export::Quality;

    /// Sound tracks: a new one starts with the baseline channels; moving a
    /// track takes its ticks along; removing one closes up.
    #[test]
    fn sound_tracks_start_from_the_baseline_and_keep_their_ticks_when_moved() {
        // Channels: 0 music (baseline), 1 voice A, 2 voice B.
        let mut d = SoundDraft { on: true, names: Vec::new(), outs: vec![1, 0, 0], base_open: true, open: Vec::new(), scroll: 0, drag: None };
        for name in ["Chinese", "English", "German", "Afrikaans"] {
            let k = d.add_track();
            d.names[k].set(name);
        }
        assert!((1..=4).all(|k| d.outs[0] >> k & 1 == 1), "the baseline in every new track");
        d.outs[1] |= 1 << 2; // voice A in English
        d.outs[2] |= 1 << 3; // voice B in German
        // English to the top, then Afrikaans, German, Chinese.
        d.move_track(1, 0);
        d.move_track(3, 1);
        d.move_track(3, 2);
        assert_eq!(d.names(), vec!["English", "Afrikaans", "German", "Chinese"]);
        assert_eq!(d.outs[1], 1 << 1, "voice A went with English");
        assert_eq!(d.outs[2], 1 << 3, "voice B went with German");
        assert_eq!(d.outs[0] & 0b11110, 0b11110);
        // Remove Afrikaans: German and Chinese move up, their ticks too.
        d.remove_track(1);
        assert_eq!(d.names(), vec!["English", "German", "Chinese"]);
        assert_eq!(d.outs[2], 1 << 2);
    }

    /// A project saved before each track had its own ticks: the baseline
    /// channels go into every track when it is opened.
    #[test]
    fn old_sound_track_projects_tick_the_baseline_in_every_track() {
        let mut e = Editor::default();
        e.add_track(crate::app::editor::TrackKind::Audio, "Music");
        let t = e.tracks.len() - 1;
        e.tracks[t].out = 1;
        e.multi_sound = true;
        e.sound_tracks = vec!["English".into(), "Spanish".into()];
        let new = e.project_text(None, false);
        assert!(new.contains("\tv=2"));
        // (An old file: no version on its "sound" line.)
        let text = new.replace("\tv=2", "");
        let mut f = Editor::default();
        f.load_project_text(&text, None).unwrap();
        assert_eq!(f.tracks[t].out, 0b111, "the baseline ticked in both tracks");
        // Saved by this version: as it was.
        let mut g = Editor::default();
        g.load_project_text(&new, None).unwrap();
        assert_eq!(g.tracks[t].out, 1);
    }

    /// An editor with 1 s of tone on an audio clip (sound-only exports are quick).
    fn tone_editor() -> Editor {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let m = add(&mut ed, 1, 1.0);
        ed.insert_media(m, 0.0, None);
        let d: Vec<i16> = (0..48_000).flat_map(|i| {
            let v = ((i as f64 * 0.13).sin() * 8000.0) as i16;
            [v, v]
        }).collect();
        ed.audio.insert_pcm(m, 1, Arc::new(crate::media::audio::Pcm::from_samples(48_000, d)));
        ed
    }

    fn wait(b: &mut Batch) -> Result<String, String> {
        for _ in 0..1000 {
            if let Some(r) = b.poll() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the queue never finished");
    }

    #[test]
    fn queued_exports_run_one_after_another() {
        let ed = tone_editor();
        let dir = std::env::temp_dir().join(format!("tie-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("a.wav");
        let second = free_variant(&first, &[first.as_path()]);
        assert_eq!(second, dir.join("a (2).wav"));
        assert_eq!(free_variant(&second, &[first.as_path(), second.as_path()]), dir.join("a (3).wav"));
        let jobs: VecDeque<ExportJob> = [&first, &second].iter().map(|p| ExportJob::from_editor(&ed, (*p).clone(), (0.0, 0.25), 1920, 1080, Quality::High).unwrap()).collect();
        let mut b = Batch::start(jobs).unwrap();
        assert_eq!((b.index, b.total), (1, 2));
        let r = wait(&mut b);
        let ok = (first.exists(), second.exists());
        // Cancelling stops the rest: the second never starts.
        let (c1, c2) = (dir.join("c1.wav"), dir.join("c2.wav"));
        let jobs: VecDeque<ExportJob> = [&c1, &c2].iter().map(|p| ExportJob::from_editor(&ed, (*p).clone(), (0.0, 0.25), 1920, 1080, Quality::High).unwrap()).collect();
        let mut b2 = Batch::start(jobs).unwrap();
        b2.cancel();
        let r2 = wait(&mut b2);
        let c2_made = c2.exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok.0 && ok.1, "both files written");
        let text = r.unwrap();
        assert!(text.starts_with("2 of 2 exported"), "{text}");
        assert_eq!(b.index, 2);
        assert!(r2.is_err());
        assert!(!c2_made, "a cancelled queue doesn't go on");
    }
}
