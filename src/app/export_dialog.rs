//! "Export" dialog: output file, size, quality and range; then a progress
//! view with cancel while the export runs in the background. Several
//! exports can be queued and run one after another (`Batch`).

use super::editor::{timecode, Editor};
use super::export::{ExportJob, ExportProgress, Quality};
use crate::gfx::{font, rgb, with_alpha, Rect};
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
const SIZES: [(&str, usize, usize); 6] = [("Sequence", 0, 0), ("1080p", 0, 1080), ("720p", 0, 720), ("480p", 0, 480), ("4K", 3840, 2160), ("Vertical 9:16", 1080, 1920)];

pub struct ExportDialog {
    pub path: PathBuf,
    size: usize,
    quality: Quality,
    codec: crate::platform::hwenc::VideoCodec,
    /// H.264 by Tiephoid's own encoder (not the graphics card's / Windows').
    own_encoder: bool,
    /// Sound only: a WAV file instead of a video.
    wav: bool,
    in_out: bool,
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
    /// Running exports.
    running: Option<Batch>,
    /// Final message when done.
    done: Option<Result<String, String>>,
    error: Option<String>,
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
            path: default_path(ed, p.export_folder, &p.export_dir),
            size: (p.export_size as usize).min(SIZES.len() - 1),
            quality: Quality::ALL[(p.export_quality as usize).min(2)],
            codec: Default::default(),
            own_encoder: false,
            wav: false,
            in_out: ed.mark_in.is_some() || ed.mark_out.is_some(),
            fill: false,
            burn: ed.cap_burn,
            detached: false,
            on_top: false,
            queue: Vec::new(),
            running: None,
            done: None,
            error: None,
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

    /// The export the settings describe, for `range`.
    fn job(&self, ed: &Editor, range: (f64, f64), ow: usize, oh: usize) -> Result<ExportJob, String> {
        // The file type follows the format (a browsed name may have come back as .mp4).
        let path = self.path.with_extension(if self.wav { "wav" } else { "mp4" });
        ExportJob::from_editor(ed, path, range, ow, oh, self.quality).map(|mut j| {
            j.settings.codec = self.codec;
            j.settings.own_encoder |= self.own_encoder && self.codec == crate::platform::hwenc::VideoCodec::H264;
            j.settings.video_bitrate = self.codec.bitrate_for(j.settings.video_bitrate);
            j.burn = self.burn;
            j.fill = self.fill;
            j
        })
    }

    /// Its size as a popup window at UI scale `s`, and the strip that drags it (the title).
    pub fn popup_size(s: i32) -> (i32, i32, (i32, i32, i32, i32)) {
        let (w, h) = (600 * s, 424 * s);
        (w, h, (0, 0, w - 160 * s, 14 * s + crate::gfx::font::line_height(2 * s) + 10 * s))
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
        if self.in_out {
            ed.in_out()
        } else {
            (0.0, ed.content_end())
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
            let h = (424 * s).min(full.h - 40 * s);
            let b = full.center_sized(w, h);
            b
        };
        ui.popup_box_r(b, if self.detached { 0 } else { 8 * s }, !self.detached);
        ui.c.push_clip(b);
        let pad = 14 * s;
        let inner = b.shrink_xy(pad, pad);
        let (title, rest) = inner.take_top(font::line_height(2 * s) + 10 * s);
        ui.c.text(title.x, title.y + 2 * s, "Export", 2 * s, th.text);
        if self.detached {
            super::timeline_popups::pin_top_chip(ui, id("exp-pin"), title, title.right(), &mut self.on_top);
        }
        let rh = 24 * s;
        let (footer, body) = rest.take_bottom(rh + 8 * s);
        let bw = 110 * s;
        let right = Rect::new(footer.right() - bw, footer.bottom() - rh, bw, rh);
        let left = Rect::new(right.x - bw - 8 * s, right.y, bw, rh);
        let far_left = Rect::new(left.x - bw - 8 * s, right.y, bw, rh);
        let mut result = ExportUi::None;

        // Finished (the next queued one starts by itself)?
        if let Some(b) = self.running.as_mut() {
            if self.done.is_none() {
                self.done = b.poll();
            }
        }

        if let Some(done) = &self.done {
            let (msg, col) = match done {
                Ok(m) => (m.clone(), rgb(120, 220, 140)),
                Err(e) => (format!("Export failed: {e}"), rgb(240, 110, 110)),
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
            ui.c.fill_round_rect(bar, 4 * s, th.panel_alt);
            let fill = Rect::new(bar.x, bar.y, ((bar.w as f64) * frac) as i32, bar.h);
            ui.c.fill_round_rect(fill, 4 * s, th.accent);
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
            let hide = ui.button(id("exp-hide"), left, "Hide");
            if ui.button(id("exp-cancel"), right, if bt.total > bt.index { "Cancel all" } else { "Cancel" }) {
                bt.cancel();
            }
            ui.tip(right, "Stop this export (its unfinished file is deleted); queued ones don't start");
            if hide {
                if let Some(b) = self.running.take() {
                    result = ExportUi::Hide(b);
                }
            }
        } else {
            // Settings view.
            let lw = 90 * s;
            let mut y = body.y;
            let row = |y: i32| (Rect::new(body.x, y, lw, rh), Rect::new(body.x + lw, y, body.w - lw, rh));
            let (l, r) = row(y);
            ui.text_left(l, "File", th.text_dim);
            let cw = 96 * s;
            let pr = Rect::new(r.x, r.y, r.w - cw - 8 * s, r.h);
            ui.c.push_clip(pr);
            // Long paths keep their end (the file name) in view.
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
            y += rh + 6 * s;
            // Ready-made settings (size, quality, format in one click).
            let (l, r) = row(y);
            ui.text_left(l, "Preset", th.text_dim);
            let mut x = r.x;
            use crate::platform::hwenc::VideoCodec;
            let presets: [(&str, &str, usize, bool); 4] = [
                ("YouTube 1080p", "1920 x 1080, high quality, H.264", 1, false),
                ("YouTube 4K", "3840 x 2160, high quality, H.264", 4, false),
                ("Shorts / Reels", "1080 x 1920 vertical, high quality, H.264", 5, false),
                ("Podcast (WAV)", "The sound only, as a WAV file", 0, true),
            ];
            for (i, (label, tip, size, wav)) in presets.iter().enumerate() {
                let cw = ui.measure(label) + 16 * s;
                let on = if *wav { self.wav } else { !self.wav && self.size == *size && self.quality == Quality::High && self.codec == VideoCodec::H264 };
                let cr = Rect::new(x, r.y, cw, rh);
                ui.tip(cr, tip);
                if chip(ui, id_n("exp-preset", i), cr, label, on) {
                    if *wav {
                        self.wav = true;
                        self.path.set_extension("wav");
                    } else {
                        (self.size, self.quality, self.codec, self.wav) = (*size, Quality::High, VideoCodec::H264, false);
                        // Vertical: fill the frame (crop the sides) rather than a strip with bars.
                        self.fill = SIZES[*size].1 > 0 && SIZES[*size].2 > SIZES[*size].1;
                        self.path.set_extension("mp4");
                    }
                }
                x += cw + 6 * s;
            }
            y += rh + 6 * s;
            let (l, r) = row(y);
            ui.text_left(l, "Size", th.text_dim);
            let mut x = r.x;
            for (i, (label, ..)) in SIZES.iter().enumerate() {
                let text = if i == 0 { format!("{label} {}x{}", ed.width, ed.height) } else { label.to_string() };
                let cw = ui.measure(&text) + 16 * s;
                // Wraps onto another row in a narrow window.
                if x > r.x && x + cw > r.right() {
                    x = r.x;
                    y += rh + 4 * s;
                }
                let r = Rect::new(r.x, y, r.w, rh);
                if i == 4 {
                    ui.tip(Rect::new(x, r.y, cw, rh), "3840 x 2160 (YouTube 4K)");
                } else if i == 5 {
                    ui.tip(Rect::new(x, r.y, cw, rh), "1080 x 1920 for Shorts, Reels and TikTok (the picture is fitted, with bars above and below)");
                }
                if chip(ui, id_n("exp-size", i), Rect::new(x, r.y, cw, rh), &text, self.size == i) {
                    self.size = i;
                }
                x += cw + 6 * s;
            }
            // A frame of another shape than the edit: fill it (crop) or fit it (bars).
            let (fw_, fh_) = (SIZES[self.size].1, SIZES[self.size].2);
            let other_shape = fw_ > 0 && (fw_ as i64 * ed.height as i64 - fh_ as i64 * ed.width as i64).abs() > (fw_ as i64 * ed.height as i64) / 50;
            if other_shape {
                let fl = "Fill (crop)";
                let cw = ui.measure(fl) + 16 * s;
                if x + cw > r.right() {
                    x = r.x;
                    y += rh + 4 * s;
                }
                let fr = Rect::new(x, y, cw, rh);
                ui.tip(fr, "On: the picture fills the frame, its sides (or top and bottom) cropped. Off: the whole picture, with black bars.");
                if chip(ui, id("exp-fill"), fr, fl, self.fill) {
                    self.fill = !self.fill;
                }
            }
            y += rh + 6 * s;
            let (l, r) = row(y);
            ui.text_left(l, "Quality", th.text_dim);
            let mut x = r.x;
            for (i, q) in Quality::ALL.iter().enumerate() {
                let cw = ui.measure(q.label()) + 16 * s;
                if chip(ui, id_n("exp-q", i), Rect::new(x, r.y, cw, rh), q.label(), self.quality == *q) {
                    self.quality = *q;
                }
                x += cw + 6 * s;
            }
            y += rh + 6 * s;
            let (l, r) = row(y);
            ui.text_left(l, "Format", th.text_dim);
            let mut x = r.x;
            for (i, c) in crate::platform::hwenc::VideoCodec::ALL.iter().enumerate() {
                let cw = ui.measure(c.label()) + 16 * s;
                let cr = Rect::new(x, r.y, cw, rh);
                if c.available() {
                    if chip(ui, id_n("exp-codec", i), cr, c.label(), !self.wav && self.codec == *c) {
                        self.codec = *c;
                        self.wav = false;
                        self.path.set_extension("mp4");
                    }
                } else {
                    ui.c.fill_round_rect(cr, 4 * s, with_alpha(th.button, 110));
                    ui.text_center(cr, c.label(), th.text_faint);
                }
                ui.tip(cr, match c {
                    crate::platform::hwenc::VideoCodec::H264 => "H.264: plays everywhere (phones, browsers, every editor)",
                    crate::platform::hwenc::VideoCodec::Hevc => "HEVC: about a third smaller at the same look; needs a hardware encoder; most new devices play it",
                    crate::platform::hwenc::VideoCodec::Av1 => "AV1: about half the size at the same look; needs a hardware encoder (Intel Arc, AMD RX 7000, NVIDIA RTX 40); YouTube and modern browsers play it",
                });
                x += cw + 6 * s;
            }
            let wl = "WAV (sound only)";
            let wr = Rect::new(x, r.y, ui.measure(wl) + 16 * s, rh);
            if chip(ui, id("exp-wav"), wr, wl, self.wav) {
                self.wav = true;
                self.path.set_extension("wav");
            }
            ui.tip(wr, "Just the sound: the whole mix (levels, volume zones, fades, transition sounds) as an uncompressed 16-bit 48 kHz stereo WAV file, for podcasts or a sound editor");
            // H.264 by Tiephoid's own encoder (beside the formats, where it fits).
            if !self.wav && self.codec == crate::platform::hwenc::VideoCodec::H264 {
                let ol = "Own encoder";
                let orr = Rect::new(wr.right() + 12 * s, r.y, ui.measure(ol) + 16 * s, rh);
                if orr.right() <= r.right() {
                    if chip(ui, id("exp-own"), orr, ol, self.own_encoder) {
                        self.own_encoder = !self.own_encoder;
                    }
                    ui.tip(orr, "Make the H.264 with Tiephoid's own encoder instead of the graphics card's or Windows' (it's used anyway where those aren't there). Slower than a graphics card, the same everywhere.");
                }
            }
            y += rh + 6 * s;
            let (l, r) = row(y);
            ui.text_left(l, "Range", th.text_dim);
            let whole = format!("Whole timeline {}", timecode(ed.content_end(), ed.fps));
            let cw = ui.measure(&whole) + 16 * s;
            if chip(ui, id("exp-whole"), Rect::new(r.x, r.y, cw, rh), &whole, !self.in_out) {
                self.in_out = false;
            }
            if ed.mark_in.is_some() || ed.mark_out.is_some() {
                let (a, bb) = ed.in_out();
                let io = format!("In to Out {}", timecode(bb - a, ed.fps));
                let cw2 = ui.measure(&io) + 16 * s;
                if chip(ui, id("exp-io"), Rect::new(r.x + cw + 6 * s, r.y, cw2, rh), &io, self.in_out) {
                    self.in_out = true;
                }
            }
            y += rh + 6 * s;
            let (l, r) = row(y);
            ui.text_left(l, "Captions", th.text_dim);
            let n = ed.captions.len();
            if n == 0 || self.wav {
                let why = if self.wav { "None (sound only)" } else { "None in this project" };
                ui.text_left(r, why, th.text_faint);
            } else {
                let mut x = r.x;
                for (k, label) in [(false, format!(".srt file only ({n} lines)")), (true, "Burn into the video too".to_string())] {
                    let cw = ui.measure(&label) + 16 * s;
                    let cr = Rect::new(x, r.y, cw, rh);
                    if chip(ui, id_n("exp-burn", k as usize), cr, &label, self.burn == k) {
                        self.burn = k;
                    }
                    ui.tip(cr, if k { "Draw the captions into the picture in the caption style (Transcript > Caption style); the .srt is written too" } else { "Only an .srt file next to the video (players show it as subtitles that can be turned off)" });
                    x += cw + 6 * s;
                }
            }
            y += rh + 6 * s;
            // Queued exports.
            if !self.queue.is_empty() {
                let (l, r) = row(y);
                ui.text_left(l, "Queue", th.text_dim);
                let cl = "Clear";
                let cw = ui.measure(cl) + 16 * s;
                let names: Vec<String> = self.queue.iter().map(|j| file_name(&j.path)).collect();
                let lr = Rect::new(r.x, r.y, (r.w - cw - 8 * s).max(0), rh);
                ui.c.push_clip(lr);
                ui.text_left(lr, &format!("{}: {}", names.len(), names.join(", ")), th.text);
                ui.c.pop_clip();
                ui.tip(lr, &format!("Waiting to export, in this order (each with the timeline as it was when added):
{}", names.join("
")));
                let crr = Rect::new(r.right() - cw, r.y, cw, rh);
                if ui.button(id("exp-qclear"), crr, cl) {
                    self.queue.clear();
                }
                ui.tip(crr, "Empty the queue");
                y += rh + 6 * s;
            }
            y += 6 * s;
            // Estimate.
            let (ow, oh) = self.out_size(ed);
            let (a, bb) = self.range(ed);
            let dummy = self.job(ed, (a, bb.max(a + 0.001)), ow, oh);
            let info = match &dummy {
                Ok(j) if self.wav => format!("Sound only: 48 kHz stereo, about {:.0} MB", (j.range.1 - j.range.0) * 48000.0 * 4.0 / 1e6),
                Ok(j) => {
                    let mb = (j.settings.video_bitrate as f64 + j.settings.audio_bitrate as f64) * (j.range.1 - j.range.0) / 8.0 / 1e6;
                    format!("{}x{}, {:.1} Mbit/s - about {:.0} MB", ow, oh, j.settings.video_bitrate as f64 / 1e6, mb)
                }
                Err(e) => e.clone(),
            };
            ui.text_left(Rect::new(body.x, y, body.w, rh), &info, th.text_faint);
            if let Some(e) = &self.error {
                ui.text_left(Rect::new(body.x, y + rh, body.w, rh), e, rgb(240, 110, 110));
            }
            if ui.button(id("exp-cancel0"), far_left, "Cancel") {
                result = ExportUi::Close;
            }
            if ui.button(id("exp-qadd"), left, "Add to queue") {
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
            }
            ui.tip(left, "Keep this export (file, settings and the timeline as it is now) in a queue; change the settings and add more, then export them all in a row");
            if self.queue.is_empty() {
                if ui.accent_button(id("exp-go"), right, "Export") {
                    self.path.set_extension(if self.wav { "wav" } else { "mp4" });
                    match self.job(ed, (a, bb), ow, oh) {
                        Ok(job) => self.running = Batch::start(VecDeque::from([job])),
                        Err(e) => self.error = Some(e),
                    }
                }
            } else {
                let go = format!("Export queue ({})", self.queue.len());
                let gw = (ui.measure(&go) + 24 * s).max(bw);
                let wide = Rect::new(right.right() - gw, right.y, gw, rh);
                if ui.accent_button(id("exp-go"), wide, &go) {
                    self.running = Batch::start(std::mem::take(&mut self.queue).into());
                }
                ui.tip(wide, "Export the queued files one after another (the settings above aren't in the queue unless added)");
            }
        }
        ui.c.pop_clip();
        result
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
