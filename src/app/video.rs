// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Background video frame cache for the preview monitors.
//!
//! Every stream gets a key-frame index; key frames are decoded on worker
//! threads and act as an instant preview while scrubbing. H.264 streams also
//! get a sequential player: one worker per stream that decodes every picture
//! from the nearest key frame onwards and keeps a short window of frames (in
//! display order) ahead of the requested time, so playback is frame-exact.
//!
//! Robustness rules:
//! * Whenever a request could not be answered with the exact frame, the cache
//!   reports itself busy for the rest of the UI frame, so the app keeps
//!   repainting until the frame arrives (a worker never needs to wake the UI).
//! * Failures are remembered (no retry storms) and retried a few times after
//!   a pause, so a transient problem (file still being copied, etc.) heals
//!   without restarting the program.

use crate::media::h264::{Decoded, H264Decoder};
use crate::media::video::{build_key_index, decode_key, to_rgb, Image, KeyIndex, VideoFrame};
use crate::media::{self, Codec};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

type Key = (u64, usize); // (media, stream)

enum Msg {
    Index(Key, Result<Arc<KeyIndex>, String>),
    Frame(Key, usize, Result<Arc<VideoFrame>, String>),
    Thumb(Key, usize, Option<Arc<Image>>),
}

/// Film-strip thumbnail height in pixels.
pub const THUMB_H: usize = 72;
/// Thumbnail jobs waiting at most (older, scrolled-away ones are dropped).
const THUMB_QUEUE: usize = 96;
/// Thumbnail worker threads.
const THUMB_WORKERS: usize = 3;

type ThumbJob = (Key, usize, Arc<KeyIndex>);

/// A small RGB picture of a decoded frame (box-filtered down to THUMB_H rows).
pub fn make_thumb(f: &crate::media::av1_decode::Frame, cp: &crate::media::video::ColorParams) -> Image {
    make_thumb_h(f, cp, THUMB_H)
}

/// A small RGB copy of `f`, `height` pixels tall (aspect kept).
pub fn make_thumb_h(f: &crate::media::av1_decode::Frame, cp: &crate::media::video::ColorParams, height: usize) -> Image {
    use crate::media::av1_decode::{Frame, Plane};
    let (w, h) = (f.width.max(1), f.height.max(1));
    let th = height.min(h);
    let tw = (w * th / h).max(2) & !1;
    // Only the visible picture: planes can be wider / taller (alignment
    // padding, e.g. 1088 rows for 1080p H.264), and padding is not picture.
    let shrink = |p: &Plane, vw: usize, vh: usize, ow: usize, oh: usize| {
        let (pw, ph) = (vw.min(p.width).max(1), vh.min(p.height).max(1));
        let mut data = vec![0u16; ow * oh];
        for y in 0..oh {
            let (y0, y1) = (y * ph / oh, ((y + 1) * ph / oh).max(y * ph / oh + 1).min(ph));
            for x in 0..ow {
                let (x0, x1) = (x * pw / ow, ((x + 1) * pw / ow).max(x * pw / ow + 1).min(pw));
                let (mut sum, mut n) = (0u32, 0u32);
                // Sample a 4 x 4 grid of the block (enough for a thumbnail).
                let (sy, sx) = (((y1 - y0) / 4).max(1), ((x1 - x0) / 4).max(1));
                let mut yy = y0;
                while yy < y1 {
                    let mut xx = x0;
                    while xx < x1 {
                        sum += p.data[yy * p.stride + xx] as u32;
                        n += 1;
                        xx += sx;
                    }
                    yy += sy;
                }
                data[y * ow + x] = (sum / n.max(1)) as u16;
            }
        }
        Plane { data, stride: ow, width: ow, height: oh }
    };
    let small = Frame {
        planes: {
            let (cw, ch) = (if f.sub_x { w.div_ceil(2) } else { w }, if f.sub_y { h.div_ceil(2) } else { h });
            vec![shrink(&f.planes[0], w, h, tw, th), shrink(&f.planes[1], cw, ch, tw / 2, th.div_ceil(2)), shrink(&f.planes[2], cw, ch, tw / 2, th.div_ceil(2))]
        },
        width: tw,
        height: th,
        bit_depth: f.bit_depth,
        sub_x: true,
        sub_y: true,
    };
    to_rgb(&small, cp)
}

/// Frames decoded ahead of the requested time.
const AHEAD: usize = 8;
/// Packets read ahead of the decoder (bounds the picture reordering depth we can resolve).
const LOOKAHEAD: usize = 16;
/// Non-reference pictures decoded in parallel at most.
const MAX_PARALLEL: usize = 4;
/// Pause before retrying something that failed, and how many retries.
const RETRY_AFTER: Duration = Duration::from_secs(3);
const MAX_RETRIES: u32 = 3;

/// State shared between the UI and a player worker.
struct PlayerState {
    /// Requested source time.
    target: f64,
    /// Decoded frames in display order: (pts, frame).
    frames: VecDeque<(f64, Arc<VideoFrame>)>,
    /// Key frame the current decode run started from.
    seg_key: usize,
    /// Every picture with seg_start <= pts < complete_until has been decoded.
    seg_start: f64,
    complete_until: f64,
    /// Fatal worker error (player stopped).
    error: Option<String>,
    /// Most recent picture that failed to decode (the player keeps going).
    pic_error: Option<String>,
    stop: bool,
    /// Requests are going backwards (reversed clips, scrubbing back): frames
    /// behind the target are kept instead of decoding ahead.
    back: bool,
    /// Going backwards, the run refills below the frames kept: it decodes up
    /// to this time (the oldest kept frame) while they are still shown.
    /// Infinite when not refilling.
    back_aim: f64,
    /// The last refill's aim (never twice the same: no endless refills at
    /// the start of the file).
    last_aim: f64,
    /// Just jumped here (opened, or a seek): the frames decoded on the way
    /// up to the target are partly kept until playing moves forward, so
    /// going backwards from here needn't decode them again.
    sought: bool,
    /// How long decoding a picture takes (seconds; 0 = not measured): a
    /// backwards refill starts early enough to be done in time.
    dec_time: f64,
}

/// Frames kept behind the target when going backwards: about 48 at 1080p,
/// fewer for bigger pictures (memory), at least 12.
fn back_frames(idx: &KeyIndex) -> usize {
    let px = (idx.width * idx.height).max(1);
    (48 * 1920 * 1080 / px).clamp(12, 48)
}

impl PlayerState {
    /// Ask for time `t`; true if it changed (wake the worker). A small step
    /// back turns on going backwards, any step forward turns it off.
    fn set_target(&mut self, t: f64) -> bool {
        if t == self.target {
            return false;
        }
        if t < self.target && self.target - t < 1.0 {
            self.back = true;
        } else if t > self.target {
            self.back = false;
        }
        // A jump (not a step of playing) keeps what its decoding passes.
        self.sought = (t - self.target).abs() >= 1.0;
        self.target = t;
        true
    }

    /// Drop frames that can no longer be shown: forwards the ones before the
    /// frame on screen; backwards the ones after it and those more than
    /// `keep` frames back.
    fn prune(&mut self, keep: usize) {
        let t = self.target.max(self.seg_start);
        if self.back {
            // Keep one frame after t: it shows the frame on screen is complete.
            while self.frames.len() > 2 && self.frames[self.frames.len() - 2].0 > t + 1e-6 {
                self.frames.pop_back();
            }
            while self.frames.len() > 2 * keep {
                self.frames.pop_front();
            }
        } else {
            // After a jump: up to half the backwards store behind t.
            let behind = if self.sought { keep / 2 } else { 0 };
            while self.frames.len() > 1 + behind && self.frames[1 + behind].0 <= t + 1e-6 {
                self.frames.pop_front();
            }
        }
    }

    /// Whether the picture for `t` has been decoded. `first_run`: `t` belongs
    /// to this run's key frame (a time before its first picture shows that one).
    fn covers(&self, t: f64, first_run: bool) -> bool {
        let t = if first_run { t.max(self.seg_start) } else { t };
        t >= self.seg_start && t < self.complete_until
    }

    /// Whether a picture at `pts` is worth keeping for target `t`.
    fn wanted(&self, pts: f64, t: f64, keep: usize, step: f64) -> bool {
        if self.back {
            pts + keep as f64 * step >= t.min(self.back_aim)
        } else if self.sought {
            pts + 0.25f64.max((keep / 2) as f64 * step) >= t
        } else {
            pts + 0.25 >= t
        }
    }

    /// Whether the run can't show `t` by decoding on: it has to seek there.
    fn must_seek(&self, idx: &KeyIndex, t: f64) -> bool {
        let k = idx.key_at(t).unwrap_or(0);
        if k < self.seg_key || (k > self.seg_key && t < self.seg_start) {
            return true;
        }
        if k > self.seg_key && self.back {
            return self.frame_for(idx, t).is_none() && !self.refilling();
        }
        let t = if k == self.seg_key { t.max(self.seg_start) } else { t };
        if t < self.complete_until {
            // Decoded already: only a seek brings it back once it was dropped (a jump
            // back to anywhere in what was played, not just the run's first key frame).
            return self.frames.front().is_none_or(|f| t < f.0 - 1e-6);
        }
        // Still to come: decode through to it from the key frame before, else jump.
        k > self.seg_key && k > idx.key_at(self.complete_until.max(0.0)).unwrap_or(0) + 1
    }

    fn refilling(&self) -> bool {
        self.back_aim.is_finite()
    }

    /// Whether the worker still has decoding to do for target `t` (beyond
    /// decoding ahead when going forwards).
    fn behind_on(&self, idx: &KeyIndex, t: f64) -> bool {
        if self.back {
            (self.refilling() && self.complete_until < self.back_aim) || (self.frame_for(idx, t).is_none() && t >= self.complete_until)
        } else {
            t >= self.complete_until
        }
    }

    /// Going backwards with few frames left behind `t`: the time to refill
    /// below (the oldest frame kept), if there is footage before it.
    fn refill_aim(&self, idx: &KeyIndex, t: f64, keep: usize, step: f64) -> Option<f64> {
        if !self.back || self.refilling() || self.frame_for(idx, t).is_none() {
            return None;
        }
        let behind = self.frames.iter().filter(|f| f.0 <= t + 1e-6).count();
        let front = self.frames.front()?.0;
        let k = idx.key_at(front - step * 0.5)?;
        // The refill decodes from its key frame up to the oldest frame kept:
        // it starts while there are still frames enough to show meanwhile.
        let run = ((front - idx.times[k]) / step).max(0.0);
        let need = (run * self.dec_time / step * 1.25).ceil() as usize + 2;
        if behind > (keep / 3).max(need) {
            return None;
        }
        (idx.times[k] < front - step * 0.5 && front != self.last_aim).then_some(front)
    }

    /// Keep a decoded picture (once).
    fn insert(&mut self, pts: f64, vf: Arc<VideoFrame>) {
        let at = self.frames.partition_point(|f| f.0 < pts - 1e-6);
        if self.frames.get(at).is_some_and(|f| (f.0 - pts).abs() < 1e-6) {
            return;
        }
        self.frames.insert(at, (pts, vf));
    }

    /// The decoded frame to show for time `t`, if the run covers it.
    fn frame_for(&self, idx: &KeyIndex, t: f64) -> Option<(f64, Arc<VideoFrame>)> {
        // Going backwards, frames kept while a refill runs below them: t
        // between two of them.
        let at = self.frames.partition_point(|f| f.0 <= t + 1e-6);
        // (Only where the kept frames follow each other: across a gap in them
        // the frame before would be a wrong, older picture; that time waits for
        // the refill instead.)
        let next_to_each_other = |a: f64, b: f64| idx.fps <= 0.0 || b - a <= 1.5 / idx.fps;
        if self.back && at > 0 && at < self.frames.len() && self.frames[at - 1].0 >= self.complete_until - 1e-6 && next_to_each_other(self.frames[at - 1].0, self.frames[at].0) {
            return Some(self.frames[at - 1].clone());
        }
        // Times before the first picture of the run (e.g. before the first
        // frame of the file) show that first picture.
        let t = if t < self.seg_start && idx.key_at(t) == Some(self.seg_key) { self.seg_start } else { t };
        if t < self.seg_start || t >= self.complete_until {
            return None;
        }
        let at = self.frames.partition_point(|f| f.0 <= t + 1e-6);
        (at > 0).then(|| self.frames[at - 1].clone())
    }
}

struct Player {
    shared: Arc<(Mutex<PlayerState>, Condvar)>,
    /// Flipped on Drop so a blocked hardware `next` returns and the worker can exit.
    cancel: Arc<std::sync::atomic::AtomicBool>,
    last_used: Instant,
    started: Instant,
    /// Joined on Drop so MF readers finish before a proxy switch opens new ones.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Player {
    fn spawn(path: PathBuf, stream: usize, idx: Arc<KeyIndex>, cpu_rgb: bool, target: f64) -> Player {
        let shared = Arc::new((
            Mutex::new(PlayerState {
                target,
                frames: VecDeque::new(),
                seg_key: usize::MAX,
                seg_start: f64::INFINITY,
                complete_until: f64::NEG_INFINITY,
                error: None,
                pic_error: None,
                stop: false,
                back: false,
                back_aim: f64::INFINITY,
                last_aim: f64::NAN,
                sought: true,
                dec_time: 0.0,
            }),
            Condvar::new(),
        ));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sh = shared.clone();
        let cancel_w = cancel.clone();
        let thread = std::thread::spawn(move || {
            media::mark_preview_thread();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // The graphics card's decoder first (H.264 about 2.7x faster than
                // ours on a laptop; it matters most on older CPUs), else our own.
                hw_worker(&path, stream, &idx, &sh, cpu_rgb, cancel_w)
            }));
            let err = match r {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(e),
                Err(_) => Some("video decoder crashed".to_string()),
            };
            if let Some(e) = err {
                // Cancelled readers are expected during a proxy / preview flush.
                if !e.contains("cancelled") {
                    log_player(&path, &format!("stopped: {e}"));
                    if let Ok(mut s) = sh.0.lock() {
                        s.error = Some(e);
                    }
                }
            }
        });
        Player {
            shared,
            cancel,
            last_used: Instant::now(),
            started: Instant::now(),
            thread: Some(thread),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PlayerState> {
        self.shared.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(mut s) = self.shared.0.lock() {
            s.stop = true;
        }
        self.shared.1.notify_all();
        if let Some(t) = self.thread.take() {
            // Proxy switches must not open a new MF reader while this one still
            // holds COM / D3D. Cancel unblocks HW `next`; join waits for Release.
            let _ = t.join();
        }
    }
}

/// Streams with frame-exact playback: H.264, AV1 and VP9 (the graphics card's
/// decoder when there is one, else Tiephoid's own), VP8, MPEG-2, Motion JPEG (a proxy,
/// every picture a key frame too, needs none).
fn has_player(idx: &KeyIndex) -> bool {
    match idx.codec {
        Codec::Mjpeg => !media::tiepx::is_proxy(&idx.path),
        c => matches!(c, Codec::H264 | Codec::Av1 | Codec::Vp9 | Codec::Vp8 | Codec::Mpeg2),
    }
}

fn next_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 40);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Position the demuxer at key frame `k` and return its packet.
fn seek_to_key(dmx: &mut Box<dyn media::Demuxer>, stream: usize, idx: &KeyIndex, k: usize) -> Result<Option<media::Packet>, String> {
    let kt = idx.times[k];
    dmx.seek(kt).map_err(|e| e.to_string())?;
    let mut first_key = None;
    loop {
        match dmx.next_packet().map_err(|e| e.to_string())? {
            None => return Ok(first_key),
            Some(p) if p.stream == stream && p.key => {
                let pts = p.pts.max(0.0);
                if (pts - kt).abs() < 1e-3 {
                    return Ok(Some(p));
                }
                if pts > kt + 1e-3 {
                    // The demuxer skipped past it (index and seek disagree): take what we have.
                    return Ok(Some(first_key.unwrap_or(p)));
                }
                if first_key.is_none() {
                    first_key = Some(p);
                }
            }
            Some(_) => {}
        }
    }
}

fn player_worker(path: &std::path::Path, stream: usize, idx: &KeyIndex, sh: &(Mutex<PlayerState>, Condvar), cpu_rgb: bool) -> Result<(), String> {
    let mut dmx = media::open(path).map_err(|e| e.to_string())?;
    let mut dec = H264Decoder::new(&idx.extradata)?;
    let keep = back_frames(idx);
    let step = if idx.fps > 0.0 { 1.0 / idx.fps } else { 1.0 / 30.0 };
    let mut look: VecDeque<media::Packet> = VecDeque::new();
    let mut eof = false;
    let mut running = false;
    // Pictures handed to the decoder but not yet published: (pts, result).
    let mut inflight: VecDeque<(f64, Decoded)> = VecDeque::new();
    let lock = || sh.0.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        // Decide what to do under the lock.
        let (target, restart, aim) = {
            let mut s = lock();
            loop {
                if s.stop {
                    return Ok(());
                }
                let t = s.target;
                let restart = !running || s.must_seek(idx, t);
                if restart {
                    break (t, true, None);
                }
                if let Some(a) = s.refill_aim(idx, t, keep, step) {
                    break (t, true, Some(a));
                }
                let ahead = s.frames.iter().filter(|f| f.0 > t).count();
                let want_more = (!s.back && ahead + inflight.len() < AHEAD) || s.behind_on(idx, t);
                if (want_more && !(eof && look.is_empty())) || !inflight.is_empty() {
                    break (t, false, None);
                }
                s = sh.1.wait_timeout(s, Duration::from_millis(100)).unwrap_or_else(|p| p.into_inner()).0;
            }
        };
        if restart {
            // A refill starts below the frames kept (and keeps them).
            let k = idx.key_at(aim.map_or(target, |a| a - step * 0.5)).ok_or("no key frames")?;
            dec.reset();
            look.clear();
            inflight.clear(); // abandoned pictures finish on their own threads
            eof = false;
            let first = seek_to_key(&mut dmx, stream, idx, k)?;
            let mut s = lock();
            if aim.is_none() {
                s.frames.clear();
            }
            s.back_aim = aim.unwrap_or(f64::INFINITY);
            if let Some(a) = aim {
                s.last_aim = a;
            }
            s.seg_key = k;
            s.seg_start = first.as_ref().map(|p| p.pts.max(0.0)).unwrap_or(idx.times[k]).min(idx.times[k]);
            s.complete_until = s.seg_start;
            match first {
                Some(p) => look.push_back(p),
                None => {
                    eof = true;
                    s.complete_until = f64::INFINITY;
                }
            }
            running = true;
            drop(s);
            sh.1.notify_all();
            continue;
        }
        // Hand the next picture to the decoder, unless enough are queued.
        let mut submitted = false;
        let (want_more, back, upto) = {
            let s = lock();
            ((!s.back && s.frames.iter().filter(|f| f.0 > target).count() + inflight.len() < AHEAD) || s.behind_on(idx, target), s.back, target.min(s.back_aim))
        };
        if want_more && inflight.len() < MAX_PARALLEL {
            // Read ahead so we know which presentation times are still to come.
            while !eof && look.len() < LOOKAHEAD {
                match dmx.next_packet().map_err(|e| e.to_string())? {
                    None => eof = true,
                    Some(p) if p.stream == stream => look.push_back(p),
                    Some(_) => {}
                }
            }
            if let Some(p) = look.pop_front() {
                let pts = p.pts.max(0.0);
                // Pictures well before the target are only needed as references.
                let want = if back { pts + keep as f64 * step >= upto } else { pts + 0.25 >= target };
                match dec.decode_parallel(&p.data, want) {
                    Ok(Some((d, _))) if want => inflight.push_back((pts, d)),
                    Ok(_) => {}
                    // A broken picture is skipped; later ones may still decode.
                    Err(e) => lock().pic_error = Some(e),
                }
                submitted = true;
            }
        }
        // Collect finished pictures in decoding order; block on the oldest
        // when there is nothing else to do.
        let mut done = Vec::new();
        while let Some(front) = inflight.front() {
            if front.1.is_ready() || inflight.len() > MAX_PARALLEL || (!submitted && done.is_empty()) {
                let (pts, d) = inflight.pop_front().unwrap();
                done.push((pts, d.wait()));
            } else {
                break;
            }
        }
        let pending_min = inflight.iter().map(|f| f.0).fold(f64::INFINITY, f64::min);
        let complete = if eof && look.is_empty() { f64::INFINITY } else { look.iter().map(|q| q.pts.max(0.0)).fold(f64::INFINITY, f64::min) }.min(pending_min);
        let mut published = Vec::new();
        for (pts, r) in done {
            match r {
                Ok(f) => {
                    let vf = Arc::new(VideoFrame::new(next_id(), f, idx.color));
                    if cpu_rgb {
                        vf.rgb();
                    }
                    published.push((pts, Ok(vf)));
                }
                Err(e) => published.push((pts, Err(e))),
            }
        }
        let mut s = lock();
        for (pts, r) in published {
            match r {
                Ok(vf) => {
                    s.insert(pts, vf);
                    s.pic_error = None;
                }
                Err(e) => s.pic_error = Some(e),
            }
        }
        s.complete_until = complete;
        if s.complete_until >= s.back_aim - 1e-6 {
            s.back_aim = f64::INFINITY;
        }
        // Drop frames that can no longer be shown (keep the one on screen).
        s.prune(keep);
        drop(s);
        sh.1.notify_all();
    }
}

/// Player worker using the OS / GPU hardware decoder (AV1 on Windows).
/// Frames come out decoded and in display order, so a frame at `pts` means
/// everything up to it is done.
/// The GPU's decoder, or Tiephoid's own AV1 decoder when there is none.
/// (One per playing stream, so the size of the largest variant doesn't matter.)
#[allow(clippy::large_enum_variant)]
enum Reader {
    Hw(crate::platform::hwdec::HwReader),
    Own(crate::media::av1_source::Av1Source),
    OwnHevc(crate::media::hevc_source::HevcSource),
    OwnVp9(crate::media::vp9_source::Vp9Source),
    OwnMjpeg(crate::media::mjpeg::MjpegSource),
    OwnMpeg2(Box<crate::media::mpeg2::Mpeg2Source>),
}

impl Reader {
    fn seek(&mut self, t: f64) -> Result<(), String> {
        match self {
            Reader::Hw(r) => r.seek(t),
            Reader::Own(r) => r.seek(t),
            Reader::OwnHevc(r) => r.seek(t),
            Reader::OwnVp9(r) => r.seek(t),
            Reader::OwnMjpeg(r) => r.seek(t),
            Reader::OwnMpeg2(r) => r.seek(t),
        }
    }
    fn next(&mut self) -> Result<Option<(f64, crate::media::av1_decode::Frame, Option<HwGpu>)>, String> {
        match self {
            #[cfg(windows)]
            Reader::Hw(r) => Ok(r.next()?.map(|(t, f, g)| (t, f, g.map(HwGpu::Nv12)))),
            #[cfg(not(windows))]
            Reader::Hw(r) => Ok(r.next()?.map(|(t, f, _)| (t, f, None))),
            Reader::Own(r) => Ok(r.next()?.map(|(t, f)| (t, f, None))),
            Reader::OwnHevc(r) => Ok(r.next()?.map(|(t, f)| (t, f, None))),
            Reader::OwnVp9(r) => Ok(r.next()?.map(|(t, f)| (t, f, None))),
            Reader::OwnMjpeg(r) => Ok(r.next()?.map(|(t, f)| (t, f, None))),
            Reader::OwnMpeg2(r) => Ok(r.next()?.map(|(t, f)| (t, f, None))),
        }
    }
}

/// Hardware GPU share attached to a decoded frame (Windows NV12↔GL).
enum HwGpu {
    #[cfg(windows)]
    Nv12(crate::platform::dxgl::Nv12Token),
}

/// Tiephoid's own decoder for a codec (H.264 has `player_worker`; an empty
/// error: there is none).
fn own_reader(path: &std::path::Path, stream: usize, codec: Codec) -> Result<Reader, String> {
    match codec {
        Codec::Av1 => Ok(Reader::Own(crate::media::av1_source::Av1Source::open(path, stream)?)),
        Codec::Hevc => Ok(Reader::OwnHevc(crate::media::hevc_source::HevcSource::open(path, stream)?)),
        Codec::Vp9 | Codec::Vp8 => Ok(Reader::OwnVp9(crate::media::vp9_source::Vp9Source::open(path, stream)?)),
        Codec::Mjpeg => Ok(Reader::OwnMjpeg(crate::media::mjpeg::MjpegSource::open(path, stream)?)),
        Codec::Mpeg2 => Ok(Reader::OwnMpeg2(Box::new(crate::media::mpeg2::Mpeg2Source::open(path, stream)?))),
        _ => Err(String::new()),
    }
}

/// The graphics card's reader opened again (after it failed).
fn reopen(path: &std::path::Path, idx: &KeyIndex, cancel: &Arc<std::sync::atomic::AtomicBool>) -> Option<Reader> {
    crate::platform::hwdec::HwReader::open_cancel(path, idx.width, idx.height, cancel.clone())
        .ok()
        .map(Reader::Hw)
}

/// A player problem, kept in player.log in the settings folder (for finding
/// playback faults that leave no other trace). At most 256 KB: a fault that
/// repeats starts it over (the previous one kept as player.log.old).
fn log_player(path: &std::path::Path, what: &str) {
    #[cfg(not(test))]
    if let Some(dir) = super::prefs::config_dir() {
        use std::io::Write;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let log = dir.join("player.log");
        if std::fs::metadata(&log).is_ok_and(|m| m.len() > 256 << 10) {
            let _ = std::fs::rename(&log, dir.join("player.log.old"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            let _ = writeln!(f, "{secs} {}: {what}", path.display());
        }
    }
    #[cfg(test)]
    eprintln!("player: {}: {what}", path.display());
}

fn hw_worker(
    path: &std::path::Path,
    stream: usize,
    idx: &KeyIndex,
    sh: &(Mutex<PlayerState>, Condvar),
    cpu_rgb: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
) -> Result<(), String> {
    // A VP9 picture with transparency: Tiephoid's own decoder (graphics cards drop the alpha).
    // VP8 and MPEG-2 always, and Motion JPEG (Windows' reader gives its colours another range).
    let own = matches!(idx.codec, Codec::Mjpeg | Codec::Vp8 | Codec::Mpeg2) || (idx.alpha && idx.codec == Codec::Vp9);
    let opened = if own {
        Err("our own".to_string())
    } else {
        crate::platform::hwdec::HwReader::open_cancel(path, idx.width, idx.height, cancel.clone())
    };
    let mut reader = match opened {
        Ok(r) => Reader::Hw(r),
        // No hardware H.264 (turned off, old driver, no GPU): our own decoder.
        Err(_) if idx.codec == Codec::H264 => return player_worker(path, stream, idx, sh, cpu_rgb),
        // Not on the graphics card (or not in Windows): Tiephoid's own.
        Err(e) => own_reader(path, stream, idx.codec).map_err(|own| if own.is_empty() { e } else { own })?,
    };
    let lock = || sh.0.lock().unwrap_or_else(|p| p.into_inner());
    let keep = back_frames(idx);
    let mut running = false;
    let mut eof = false;
    // Typical frame step (from the stream's rate, refined from timestamps).
    let mut step = if idx.fps > 0.0 { 1.0 / idx.fps } else { 1.0 / 30.0 };
    let mut last_pts: Option<f64> = None;
    let mut read_failures = 0u32;
    loop {
        let (target, restart, aim) = {
            let mut s = lock();
            loop {
                if s.stop || cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(());
                }
                let t = s.target;
                let restart = !running || s.must_seek(idx, t);
                if restart {
                    break (t, true, None);
                }
                if let Some(a) = s.refill_aim(idx, t, keep, step) {
                    break (t, true, Some(a));
                }
                let ahead = s.frames.iter().filter(|f| f.0 > t).count();
                if ((!s.back && ahead < AHEAD) || s.behind_on(idx, t)) && !eof {
                    break (t, false, None);
                }
                s = sh.1.wait_timeout(s, Duration::from_millis(100)).unwrap_or_else(|p| p.into_inner()).0;
            }
        };
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        if restart {
            // A refill starts below the frames kept (and keeps them).
            let k = idx.key_at(aim.map_or(target, |a| a - step * 0.5)).ok_or("no key frames")?;
            let kt = idx.times[k];
            // A reader that fails here (the graphics card's decoder can, after
            // a seek) is opened again once; after that our own decoder takes over.
            if let Err(e) = reader.seek(kt) {
                let card = matches!(reader, Reader::Hw(_));
                if e.contains("cancelled") || cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(());
                }
                log_player(path, &format!("seek to {kt:.2} s: {e}"));
                let again = reopen(path, idx, &cancel).and_then(|mut r| r.seek(kt).ok().map(|_| r));
                reader = match again {
                    Some(r) => r,
                    None if card && idx.codec == Codec::H264 => return player_worker(path, stream, idx, sh, cpu_rgb),
                    None if card => {
                        let mut r = own_reader(path, stream, idx.codec)?;
                        r.seek(kt)?;
                        r
                    }
                    None => return Err(e),
                };
            }
            eof = false;
            last_pts = None;
            let mut s = lock();
            if aim.is_none() {
                s.frames.clear();
            }
            s.back_aim = aim.unwrap_or(f64::INFINITY);
            if let Some(a) = aim {
                s.last_aim = a;
            }
            s.seg_key = k;
            s.seg_start = kt;
            s.complete_until = kt;
            running = true;
            drop(s);
            sh.1.notify_all();
            continue;
        }
        let t_read = Instant::now();
        let got = match reader.next() {
            Ok(g) => {
                read_failures = 0;
                let d = t_read.elapsed().as_secs_f64();
                let mut s = lock();
                s.dec_time = if s.dec_time == 0.0 { d } else { s.dec_time * 0.9 + d * 0.1 };
                drop(s);
                g
            }
            Err(e) => {
                if e.contains("cancelled") || cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(());
                }
                // Opened again and started over from the target (a few times in a row at most).
                log_player(path, &format!("reading: {e}"));
                read_failures += 1;
                let card = matches!(reader, Reader::Hw(_));
                let again = if read_failures > 3 { None } else { reopen(path, idx, &cancel) };
                reader = match again {
                    Some(r) => r,
                    None if card && idx.codec == Codec::H264 => return player_worker(path, stream, idx, sh, cpu_rgb),
                    None if card => own_reader(path, stream, idx.codec)?,
                    None => return Err(e),
                };
                running = false;
                continue;
            }
        };
        let mut s = lock();
        match got {
            Some((pts, f, gpu)) => {
                if let Some(lp) = last_pts {
                    let d = pts - lp;
                    if d > 1e-4 && d < 1.0 {
                        step = step * 0.8 + d * 0.2;
                    }
                }
                last_pts = Some(pts);
                // Pictures well before the target are skipped (decoding them is cheap here).
                if s.wanted(pts, s.target, keep, step) {
                    drop(s);
                    let id = next_id();
                    let vf = match gpu {
                        #[cfg(windows)]
                        Some(HwGpu::Nv12(tok)) => Arc::new(VideoFrame::new_gpu(id, f, idx.color, Some(tok))),
                        _ => Arc::new(VideoFrame::new(id, f, idx.color)),
                    };
                    if cpu_rgb {
                        vf.rgb();
                    }
                    s = lock();
                    s.insert(pts, vf);
                }
                // Display order: everything up to this frame (and until the next one is due) is final.
                s.complete_until = s.complete_until.max(pts + step * 0.5);
                if s.complete_until >= s.back_aim - 1e-6 {
                    s.back_aim = f64::INFINITY;
                }
                s.pic_error = None;
            }
            None => {
                eof = true;
                s.complete_until = f64::INFINITY;
            }
        }
        s.prune(keep);
        drop(s);
        sh.1.notify_all();
    }
}

pub struct VideoCache {
    /// Media whose proxy is switched off (the original plays, per clip's file).
    pub no_proxy: std::collections::HashSet<u64>,
    index: HashMap<Key, Result<Arc<KeyIndex>, String>>,
    /// When an index failed, and how many times.
    index_failed: HashMap<Key, (Instant, u32)>,
    frames: HashMap<(Key, usize), Arc<VideoFrame>>,
    /// Key frames that failed to decode (not retried every repaint).
    key_failed: HashMap<(Key, usize), String>,
    /// Most recent frame shown per stream (avoids flicker while decoding).
    last: HashMap<Key, (usize, Arc<VideoFrame>)>,
    pending: HashSet<(Key, usize)>,
    indexing: HashSet<Key>,
    players: HashMap<Key, Player>,
    player_retries: HashMap<Key, u32>,
    /// Last exact (player) frame shown per stream: (pts, frame).
    last_exact: HashMap<Key, (f64, Arc<VideoFrame>)>,
    /// A second player per stream: the other side of a transition between
    /// two parts of one file (so neither has to seek back and forth).
    players2: HashMap<Key, Player>,
    /// The Source monitor's own players: it can show a file the Program is
    /// playing, at another time, without pulling that player back and forth.
    src_players: HashMap<Key, Player>,
    src_last_exact: HashMap<Key, (f64, Arc<VideoFrame>)>,
    last_exact2: HashMap<Key, (f64, Arc<VideoFrame>)>,
    /// A request this UI frame was answered with a stand-in: keep repainting.
    waiting: bool,
    /// Film-strip thumbnails per (stream, key frame); None = could not be made.
    thumbs: HashMap<(Key, usize), Option<Arc<Image>>>,
    thumb_pending: HashSet<(Key, usize)>,
    thumb_queue: Arc<(Mutex<VecDeque<ThumbJob>>, Condvar)>,
    thumb_workers: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// No GPU: build the RGB copy on the worker thread too.
    pub cpu_rgb: bool,
    /// Proxy per media (checked once): (proxy file, the source stream it copies).
    proxies: HashMap<u64, Option<(PathBuf, usize)>>,
    /// Heights on disk per media (Media Library "P" list); cleared when proxies change.
    proxy_heights: HashMap<u64, Vec<usize>>,
    /// Preview from proxies when they exist (exports never use them).
    pub use_proxies: bool,
    /// Media whose file is missing: nothing is decoded or played for them.
    offline: HashSet<u64>,
}

/// What a monitor says for media whose file is missing.
pub const OFFLINE: &str = "Media offline: the file is missing";

/// Proxy frames are cached under the media id with this bit set (and stream 0).
const PROXY_ID: u64 = 1 << 62;

/// The key frames of `key`'s stream in `path`.
fn index_for(key: Key, path: &Path) -> Result<Arc<KeyIndex>, String> {
    let mut i = build_key_index(path, key.1).map_err(|e| e.to_string())?;
    // (Proxies are in the exports' colours, small ones too.)
    if key.0 & PROXY_ID != 0 {
        i.color = media::video::export_color();
    }
    Ok(Arc::new(i))
}

impl Default for VideoCache {
    fn default() -> Self {
        let (tx, rx) = channel();
        VideoCache {
            no_proxy: Default::default(),
            index: HashMap::new(),
            index_failed: HashMap::new(),
            frames: HashMap::new(),
            key_failed: HashMap::new(),
            last: HashMap::new(),
            pending: HashSet::new(),
            indexing: HashSet::new(),
            players: HashMap::new(),
            player_retries: HashMap::new(),
            last_exact: HashMap::new(),
            players2: HashMap::new(),
            src_players: HashMap::new(),
            src_last_exact: HashMap::new(),
            last_exact2: HashMap::new(),
            waiting: false,
            thumbs: HashMap::new(),
            thumb_pending: HashSet::new(),
            thumb_queue: Arc::new((Mutex::new(VecDeque::new()), Condvar::new())),
            thumb_workers: false,
            tx,
            rx,
            cpu_rgb: true,
            proxies: HashMap::new(),
            proxy_heights: HashMap::new(),
            use_proxies: true,
            offline: HashSet::new(),
        }
    }
}

pub enum FrameState {
    Ready(Arc<VideoFrame>),
    /// Waiting for a decode; carries the previous frame if any.
    Pending(Option<Arc<VideoFrame>>),
    Failed(String),
}

impl VideoCache {
    /// Where frames of (media, stream) come from: its proxy when there is one
    /// (and proxies are on), else the file itself.
    fn route(&mut self, media: u64, stream: usize, path: &Path) -> (u64, usize, PathBuf) {
        if !self.use_proxies || media & PROXY_ID != 0 || self.no_proxy.contains(&media) {
            return (media, stream, path.to_path_buf());
        }
        let p = self.proxies.entry(media).or_insert_with(|| super::proxy::find(path));
        match p {
            Some((pp, st)) if *st == stream => (media | PROXY_ID, 0, pp.clone()),
            _ => (media, stream, path.to_path_buf()),
        }
    }

    /// Media `media` has (or no longer has) a proxy.
    /// Marks `media` offline (its file is missing) or back online. Either way
    /// everything decoded or open for it is dropped: offline nothing plays,
    /// online it starts fresh (earlier failures forgotten).
    pub fn set_offline(&mut self, media: u64, off: bool) {
        let changed = if off { self.offline.insert(media) } else { self.offline.remove(&media) };
        if !changed {
            return;
        }
        let pid = media | PROXY_ID;
        let mine = |k: &Key| k.0 == media || k.0 == pid;
        self.index.retain(|k, _| !mine(k));
        self.index_failed.retain(|k, _| !mine(k));
        crate::platform::hwdec::set_sync_close(true);
        self.players.retain(|k, _| !mine(k));
        self.players2.retain(|k, _| !mine(k));
        self.src_players.retain(|k, _| !mine(k));
        crate::platform::hwdec::set_sync_close(false);
        self.src_last_exact.retain(|k, _| !mine(k));
        self.player_retries.retain(|k, _| !mine(k));
        self.frames.retain(|k, _| !mine(&k.0));
        self.key_failed.retain(|k, _| !mine(&k.0));
        self.last.retain(|k, _| !mine(k));
        self.last_exact.retain(|k, _| !mine(k));
        self.last_exact2.retain(|k, _| !mine(k));
        if !off {
            self.thumbs.retain(|k, v| !(mine(&k.0) && v.is_none()));
        }
    }

    /// Whether `media`'s file is missing.
    pub fn is_offline(&self, media: u64) -> bool {
        self.offline.contains(&media)
    }

    pub fn set_proxy(&mut self, media: u64, p: Option<(PathBuf, usize)>) {
        let pid = media | PROXY_ID;
        self.index.retain(|k, _| k.0 != pid);
        self.index_failed.retain(|k, _| k.0 != pid);
        crate::platform::hwdec::set_sync_close(true);
        self.players.retain(|k, _| k.0 != pid);
        self.players2.retain(|k, _| k.0 != pid);
        self.src_players.retain(|k, _| k.0 != pid);
        crate::platform::hwdec::set_sync_close(false);
        self.src_last_exact.retain(|k, _| k.0 != pid);
        self.frames.retain(|k, _| k.0 .0 != pid);
        self.last.retain(|k, _| k.0 != pid);
        self.last_exact.retain(|k, _| k.0 != pid);
        self.proxies.insert(media, p);
        self.proxy_heights.remove(&media);
    }

    /// Every proxy was deleted: back to the files.
    pub fn clear_proxies(&mut self) {
        let ids: Vec<u64> = self.proxies.keys().copied().collect();
        for m in ids {
            self.set_proxy(m, None);
        }
    }

    /// The proxy size changed: every proxy is looked for again (at the new size).
    pub fn forget_proxies(&mut self) {
        self.clear_proxies();
        self.proxies.clear();
        self.proxy_heights.clear();
    }

    /// Proxy heights already on disk for `media` at `path` (cached; tallest first).
    pub fn proxy_heights_for(&mut self, media: u64, path: &Path) -> &[usize] {
        self.proxy_heights.entry(media).or_insert_with(|| super::proxy::heights_present(path));
        self.proxy_heights.get(&media).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// Drop decoded frames and open players for `media` (and its proxy id) so
    /// the next `frame_at` reloads from the routed file (source or new proxy).
    ///
    /// Does not flip the offline flag (a true→false dance raced with the GPU
    /// compositor and MF hardware readers still finishing a frame, and showed
    /// up as ACCESS_VIOLATION at 0x0 / BEX64 when switching preview quality).
    ///
    /// Players are joined under `hwdec::set_sync_close(true)` so Media Foundation
    /// Releases finish before the next open (proxy quality switch).
    pub fn flush_media(&mut self, media: u64) {
        if self.is_offline(media) {
            return;
        }
        let pid = media | PROXY_ID;
        let mine = |k: &Key| k.0 == media || k.0 == pid;
        self.index.retain(|k, _| !mine(k));
        self.index_failed.retain(|k, _| !mine(k));
        crate::platform::hwdec::set_sync_close(true);
        self.players.retain(|k, _| !mine(k));
        self.players2.retain(|k, _| !mine(k));
        self.src_players.retain(|k, _| !mine(k));
        crate::platform::hwdec::set_sync_close(false);
        self.src_last_exact.retain(|k, _| !mine(k));
        self.player_retries.retain(|k, _| !mine(k));
        self.frames.retain(|k, _| !mine(&k.0));
        self.key_failed.retain(|k, _| !mine(&k.0));
        self.last.retain(|k, _| !mine(k));
        self.last_exact.retain(|k, _| !mine(k));
        self.last_exact2.retain(|k, _| !mine(k));
        self.pending.retain(|(k, _)| !mine(k));
        self.indexing.retain(|k| !mine(k));
    }

    /// Plays `media` from its original file (`off`) or its proxy again;
    /// what was decoded for it is dropped either way.
    ///
    /// Uses `flush_media` (drop players/caches only). Do **not** flip offline
    /// true→false here: that raced MF/hardware closer threads and showed up as
    /// ACCESS_VIOLATION at 0x0 / BEX64 on proxy quality switches (TIE-8).
    pub fn set_proxy_off(&mut self, media: u64, off: bool) {
        let changed = if off { self.no_proxy.insert(media) } else { self.no_proxy.remove(&media) };
        if changed && !self.is_offline(media) {
            self.flush_media(media);
        }
    }

    /// Whether `media` (at `path`) has a finished proxy.
    pub fn has_proxy(&mut self, media: u64, path: &std::path::Path) -> bool {
        self.proxies.entry(media).or_insert_with(|| super::proxy::find(path)).is_some()
    }

    /// Collect worker results. Call once at the start of every UI frame.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        self.waiting = false;
        while let Ok(m) = self.rx.try_recv() {
            changed = true;
            match m {
                Msg::Index(k, r) => {
                    self.indexing.remove(&k);
                    if r.is_err() {
                        let e = self.index_failed.entry(k).or_insert((Instant::now(), 0));
                        e.0 = Instant::now();
                        e.1 += 1;
                    } else {
                        self.index_failed.remove(&k);
                    }
                    self.index.insert(k, r);
                }
                Msg::Thumb(k, i, img) => {
                    self.thumb_pending.remove(&(k, i));
                    if self.thumbs.len() > 4000 {
                        self.thumbs.clear();
                    }
                    self.thumbs.insert((k, i), img);
                }
                Msg::Frame(k, i, r) => {
                    self.pending.remove(&(k, i));
                    match r {
                        Ok(img) => {
                            // Keep the cache bounded (key frames are ~4-8 MB as RGB at 1080p).
                            if self.frames.len() > 48 {
                                self.frames.clear();
                            }
                            self.frames.insert((k, i), img);
                        }
                        Err(e) => {
                            self.key_failed.insert((k, i), e);
                        }
                    }
                }
            }
        }
        // Retry failed indexes after a pause (e.g. the file was still being written).
        let retry: Vec<Key> = self
            .index_failed
            .iter()
            .filter(|(k, (t, n))| *n <= MAX_RETRIES && t.elapsed() > RETRY_AFTER && matches!(self.index.get(k), Some(Err(_))))
            .map(|(k, _)| *k)
            .collect();
        for k in retry {
            self.index.remove(&k);
        }
        // Stop players nobody has asked for in a while.
        self.players.retain(|_, p| p.last_used.elapsed() < Duration::from_secs(10));
        self.players2.retain(|_, p| p.last_used.elapsed() < Duration::from_secs(5));
        self.src_players.retain(|_, p| p.last_used.elapsed() < Duration::from_secs(10));
        changed
    }

    pub fn busy(&self) -> bool {
        if self.waiting || !self.pending.is_empty() || !self.indexing.is_empty() || !self.thumb_pending.is_empty() {
            return true;
        }
        self.players.iter().chain(self.src_players.iter()).any(|(k, p)| {
            let s = p.lock();
            // (Before the first picture of a video that starts late, that
            // picture is what shows: nothing left to wait for.)
            let first = self.index.get(k).and_then(|i| i.as_ref().ok()).is_some_and(|i| i.key_at(s.target) == Some(s.seg_key));
            s.error.is_none() && !s.covers(s.target, first)
        })
    }

    /// Film-strip thumbnail: the key frame at or before source time `t`.
    /// None while it is being made (it is queued; newest requests first).
    pub fn thumb(&mut self, media: u64, stream: usize, path: &Path, t: f64) -> Option<Arc<Image>> {
        let key = (media, stream);
        if self.offline.contains(&media) {
            // Thumbnails made before it went missing still show (under the mark).
            return self.thumbs.iter().find(|(k, _)| k.0 == key).and_then(|(_, v)| v.clone());
        }
        let idx = match self.index.get(&key) {
            Some(Ok(i)) => i.clone(),
            Some(Err(_)) => return None,
            None => {
                if self.indexing.insert(key) {
                    let tx = self.tx.clone();
                    let path = path.to_path_buf();
                    std::thread::spawn(move || {
                        let r = std::panic::catch_unwind(|| index_for(key, &path))
                            .unwrap_or_else(|_| Err("reading the file crashed".to_string()));
                        let _ = tx.send(Msg::Index(key, r));
                    });
                }
                return None;
            }
        };
        let i = idx.key_at(t)?;
        if let Some(img) = self.thumbs.get(&(key, i)) {
            return img.clone();
        }
        if !self.thumb_workers {
            self.thumb_workers = true;
            for _ in 0..THUMB_WORKERS {
                let q = self.thumb_queue.clone();
                let tx = self.tx.clone();
                std::thread::spawn(move || loop {
                    let job = {
                        let mut g = q.0.lock().unwrap_or_else(|p| p.into_inner());
                        loop {
                            if let Some(j) = g.pop_front() {
                                break j;
                            }
                            g = q.1.wait(g).unwrap_or_else(|p| p.into_inner());
                        }
                    };
                    let (k, i, idx) = job;
                    let img = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_key(&idx, i).ok().map(|vf| Arc::new(make_thumb(&vf.frame, &idx.color)))))
                        .unwrap_or(None);
                    if tx.send(Msg::Thumb(k, i, img)).is_err() {
                        return;
                    }
                });
            }
        }
        if self.thumb_pending.insert((key, i)) {
            let mut q = self.thumb_queue.0.lock().unwrap_or_else(|p| p.into_inner());
            q.push_front((key, i, idx));
            while q.len() > THUMB_QUEUE {
                if let Some((k, j, _)) = q.pop_back() {
                    self.thumb_pending.remove(&(k, j));
                }
            }
            self.thumb_queue.1.notify_one();
        }
        // Meanwhile: the nearest finished thumbnail of this stream, if any.
        (1..=8).find_map(|d| i.checked_sub(d).and_then(|j| self.thumbs.get(&(key, j)).cloned().flatten()))
    }

    /// The frame at source time `t` of a media stream: exact for H.264,
    /// otherwise the key frame at or before `t`.
    pub fn frame_at(&mut self, media: u64, stream: usize, path: &Path, t: f64) -> FrameState {
        if self.offline.contains(&media) {
            return FrameState::Failed(OFFLINE.to_string());
        }
        let (media, stream, path) = self.route(media, stream, path);
        let r = self.frame_at_inner(media, stream, &path, t);
        if matches!(r, FrameState::Pending(_)) {
            self.waiting = true;
        }
        r
    }

    /// `frame_at` for the Source monitor, with players of its own.
    pub fn frame_at_source(&mut self, media: u64, stream: usize, path: &Path, t: f64) -> FrameState {
        std::mem::swap(&mut self.players, &mut self.src_players);
        std::mem::swap(&mut self.last_exact, &mut self.src_last_exact);
        let r = self.frame_at(media, stream, path, t);
        std::mem::swap(&mut self.players, &mut self.src_players);
        std::mem::swap(&mut self.last_exact, &mut self.src_last_exact);
        r
    }

    fn frame_at_inner(&mut self, media: u64, stream: usize, path: &Path, t: f64) -> FrameState {
        let key = (media, stream);
        let idx = match self.index.get(&key) {
            Some(Ok(i)) => i.clone(),
            Some(Err(e)) => return FrameState::Failed(e.clone()),
            None => {
                if self.indexing.insert(key) {
                    let tx = self.tx.clone();
                    let path = path.to_path_buf();
                    std::thread::spawn(move || {
                        let r = std::panic::catch_unwind(|| index_for(key, &path))
                            .unwrap_or_else(|_| Err("reading the file crashed".to_string()));
                        let _ = tx.send(Msg::Index(key, r));
                    });
                }
                return FrameState::Pending(self.last.get(&key).map(|l| l.1.clone()));
            }
        };
        let Some(i) = idx.key_at(t) else { return FrameState::Failed("no key frames".into()) };
        let mut player_note = None;
        if has_player(&idx) {
            match self.exact_frame(key, path, &idx, t) {
                Ok(Some(f)) => return f,
                Ok(None) => {}
                Err(e) => player_note = Some(e),
            }
        }
        let key_frame = if let Some(img) = self.frames.get(&(key, i)) {
            self.last.insert(key, (i, img.clone()));
            Some(img.clone())
        } else if let Some(e) = self.key_failed.get(&(key, i)) {
            if !self.last_exact.contains_key(&key) && !self.last.contains_key(&key) {
                return FrameState::Failed(player_note.unwrap_or_else(|| e.clone()));
            }
            None
        } else {
            // At most two key frames decode at once: while scrubbing, the
            // newest request wins (the UI asks again every frame).
            let busy = self.pending.iter().filter(|(k, _)| *k == key).count() >= 2;
            if !busy && self.pending.insert((key, i)) {
                let tx = self.tx.clone();
                let cpu = self.cpu_rgb;
                let idx = idx.clone();
                std::thread::spawn(move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let r = decode_key(&idx, i).map(Arc::new).map_err(|e| e.to_string());
                        if let (true, Ok(vf)) = (cpu, &r) {
                            vf.rgb();
                        }
                        r
                    }))
                    .unwrap_or_else(|_| Err("video decoder crashed".to_string()));
                    let _ = tx.send(Msg::Frame(key, i, r));
                });
            }
            None
        };
        // (Motion JPEG: the key frame is the exact picture.)
        if has_player(&idx) && player_note.is_none() && !(idx.codec == Codec::Mjpeg && key_frame.is_some()) {
            // The exact frame is on its way: keep the last exact frame if it
            // belongs to the same GOP, otherwise preview with the key frame.
            let kt = idx.times[i];
            if let Some((pts, f)) = self.last_exact.get(&key) {
                if *pts >= kt && *pts <= t + 1e-6 {
                    return FrameState::Pending(Some(f.clone()));
                }
            }
            return FrameState::Pending(key_frame.or_else(|| self.nearest_key(key, i)).or_else(|| self.last.get(&key).map(|l| l.1.clone())));
        }
        match key_frame {
            Some(f) => FrameState::Ready(f),
            None => FrameState::Pending(self.nearest_key(key, i).or_else(|| self.last.get(&key).map(|l| l.1.clone()))),
        }
    }

    /// The decoded key frame nearest to key frame `i` of a stream (a stand-in
    /// while scrubbing to somewhere not decoded yet).
    fn nearest_key(&self, key: Key, i: usize) -> Option<Arc<VideoFrame>> {
        self.frames.iter().filter(|((k, _), _)| *k == key).min_by_key(|((_, j), _)| j.abs_diff(i)).map(|(_, f)| f.clone())
    }

    /// The exact frame at `t` from the stream's second player (the incoming
    /// side of a transition within one file). None until it has one close to t
    /// (the caller shows the transition approximately meanwhile).
    pub fn frame_second(&mut self, media: u64, stream: usize, path: &Path, t: f64) -> Option<Arc<VideoFrame>> {
        if self.offline.contains(&media) {
            return None;
        }
        let (media, stream, path) = self.route(media, stream, path);
        let path = &path;
        let key = (media, stream);
        let idx = match self.index.get(&key) {
            Some(Ok(i)) => i.clone(),
            _ => return None,
        };
        if !has_player(&idx) {
            return None;
        }
        let cpu = self.cpu_rgb;
        let p = self.players2.entry(key).or_insert_with(|| Player::spawn(path.to_path_buf(), stream, idx.clone(), cpu, t));
        p.last_used = Instant::now();
        let mut s = p.lock();
        if s.error.is_some() {
            return None;
        }
        if s.set_target(t) {
            p.shared.1.notify_all();
        }
        if let Some((pts, f)) = s.frame_for(&idx, t) {
            drop(s);
            self.last_exact2.insert(key, (pts, f.clone()));
            return Some(f);
        }
        drop(s);
        self.waiting = true;
        self.last_exact2.get(&key).filter(|(pts, _)| (pts - t).abs() < 0.25).map(|x| x.1.clone())
    }

    /// Whether frames of this stream are shown exactly (every picture decoded)
    /// rather than as key-frame previews.
    pub fn exact_playback(&self, media: u64, stream: usize) -> bool {
        let (media, stream) = match self.proxies.get(&media) {
            Some(Some((_, st))) if self.use_proxies && *st == stream => (media | PROXY_ID, 0),
            _ => (media, stream),
        };
        let player = matches!(self.index.get(&(media, stream)), Some(Ok(i)) if has_player(i));
        player && self.players.get(&(media, stream)).map(|p| p.lock().error.is_none()).unwrap_or(true)
    }

    /// Ask the stream's player for time `t`. Ok(Some) with the frame if it has
    /// been decoded, Ok(None) while it is on its way, Err if the player failed.
    fn exact_frame(&mut self, key: Key, path: &Path, idx: &Arc<KeyIndex>, t: f64) -> Result<Option<FrameState>, String> {
        let cpu = self.cpu_rgb;
        // Restart a failed player after a pause, a few times.
        let failed = self.players.get(&key).and_then(|p| p.lock().error.clone().map(|e| (e, p.started.elapsed())));
        if let Some((e, age)) = failed {
            let n = self.player_retries.entry(key).or_insert(0);
            // After a few quick retries, still every 15 s: never key frames only for good.
            if age < if *n >= MAX_RETRIES { Duration::from_secs(15) } else { RETRY_AFTER } {
                return Err(e);
            }
            *n += 1;
            self.players.remove(&key);
        }
        // At the end of a transition within one file, the incoming side was
        // playing on the second player: carry on with it (the first is far
        // away, at the outgoing side, and would have to seek and catch up).
        let near = |p: &Player, max: f64| {
            let s = p.lock();
            s.error.is_none() && (s.target - t).abs() < max
        };
        if let Some(p2) = self.players2.get(&key) {
            let second_here = near(p2, 0.5);
            let first_far = self.players.get(&key).is_none_or(|p| !near(p, 1.0));
            if second_here && first_far {
                if let Some(p2) = self.players2.remove(&key) {
                    if let Some(p1) = self.players.insert(key, p2) {
                        self.players2.insert(key, p1);
                    }
                    let (a, b) = (self.last_exact.remove(&key), self.last_exact2.remove(&key));
                    if let Some(b) = b {
                        self.last_exact.insert(key, b);
                    }
                    if let Some(a) = a {
                        self.last_exact2.insert(key, a);
                    }
                }
            }
        }
        let p = self.players.entry(key).or_insert_with(|| Player::spawn(path.to_path_buf(), key.1, idx.clone(), cpu, t));
        p.last_used = Instant::now();
        let mut s = p.lock();
        if s.set_target(t) {
            p.shared.1.notify_all();
        }
        if let Some((pts, f)) = s.frame_for(idx, t) {
            drop(s);
            self.player_retries.remove(&key);
            self.last_exact.insert(key, (pts, f.clone()));
            return Ok(Some(FrameState::Ready(f)));
        }
        // Everything up to t is decoded but no picture came out: report why.
        if t >= s.seg_start && t < s.complete_until {
            if let Some(e) = &s.pic_error {
                return Err(e.clone());
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A video whose first picture starts late (0.04 s): standing before it,
    /// that picture is the answer and nothing is waited for (it used to keep
    /// the window redrawing for ever).
    #[test]
    fn before_a_late_first_picture_nothing_is_waited_for() {
        let mut s = PlayerState {
            target: 0.0,
            frames: VecDeque::new(),
            seg_key: 0,
            seg_start: 0.04,
            complete_until: 0.5,
            error: None,
            pic_error: None,
            stop: false,
            back: false,
            back_aim: f64::INFINITY,
            last_aim: f64::INFINITY,
            sought: false,
            dec_time: 0.0,
        };
        assert!(s.covers(0.0, true));
        assert!(!s.covers(0.0, false), "a time in another run still has to be decoded");
        assert!(s.covers(0.3, true) && !s.covers(0.5, true));
        // Nothing decoded yet: wait.
        (s.seg_start, s.complete_until) = (f64::INFINITY, f64::NEG_INFINITY);
        assert!(!s.covers(0.0, true));
    }

    /// Jumping back into what was already played (a transcript line, Check words): those
    /// pictures were dropped, so the player seeks there. It used to only when the jump
    /// landed at or before the run's first key frame, else the picture stood still until
    /// playing was back where it had been.
    #[test]
    fn a_jump_back_into_what_was_played_seeks_there() {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/av_aac.mp4");
        let stream = media::probe(&file).unwrap().video().unwrap().index;
        let mut idx = build_key_index(&file, stream).unwrap();
        idx.times = (0..10).map(|i| i as f64 * 2.0).collect();
        idx.fps = 10.0;
        let pic = decode_key(&idx, 0).map(Arc::new).unwrap();
        // Played from 0 to 12 s: only the pictures round the playhead are left.
        let mut s = PlayerState {
            target: 12.0,
            frames: (120..128).map(|i| (i as f64 / 10.0, pic.clone())).collect(),
            seg_key: 0,
            seg_start: 0.0,
            complete_until: 12.75,
            error: None,
            pic_error: None,
            stop: false,
            back: false,
            back_aim: f64::INFINITY,
            last_aim: f64::NAN,
            sought: false,
            dec_time: 0.0,
        };
        let must = |s: &mut PlayerState, t: f64| {
            (s.target, s.back) = (12.0, false);
            s.set_target(t);
            s.must_seek(&idx, t)
        };
        assert!(must(&mut s, 6.46), "a later key frame than the run's first");
        assert!(must(&mut s, 0.5), "the run's first");
        for t in [12.05, 12.7, 13.0, 15.0] {
            assert!(!must(&mut s, t), "{t}: here, or decoded on the way");
        }
        assert!(must(&mut s, 18.5), "far ahead: jump");
        // The same after the end of the file was read.
        s.complete_until = f64::INFINITY;
        assert!(must(&mut s, 6.46) && !must(&mut s, 12.7));
    }

    /// A graphics card that stops decoding halfway: our own decoder carries on.
    /// Linux with a card: TIEPHOID_VA=1 TIEPHOID_VA_FILES=<file of 4 s or more>, on its own.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn our_decoder_takes_over_from_a_failing_card() {
        use std::sync::atomic::Ordering::SeqCst;
        let path = PathBuf::from(std::env::var("TIEPHOID_VA_FILES").unwrap());
        let stream = media::probe(&path).unwrap().video().unwrap().index;
        let idx = Arc::new(build_key_index(&path, stream).unwrap());
        crate::platform::vadec::FAIL_FROM.store(40, SeqCst);
        let p = Player::spawn(path, stream, idx.clone(), false, 0.0);
        for i in 0..100 {
            let t = i as f64 * 0.04;
            p.lock().target = t;
            p.shared.1.notify_all();
            let start = Instant::now();
            loop {
                let s = p.lock();
                assert!(s.error.is_none(), "player error: {:?}", s.error);
                if s.frame_for(&idx, t).is_some_and(|f| t - f.0 < 0.05) {
                    break;
                }
                drop(s);
                assert!(start.elapsed() < Duration::from_secs(10), "no picture for {t} s");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert_eq!(crate::platform::vadec::FAIL_FROM.load(SeqCst), 0, "the card was never used");
    }

    /// Headless check of the H.264 player on the sample (skipped if absent):
    /// first frame, a far seek forward, then a seek backward.
    /// Hardware AV1 player: TIEPHOID_AV1_FILE=file cargo test --release hw_player -- --nocapture
    #[test]
    fn hw_player_delivers_frames_after_seeks() {
        let Ok(file) = std::env::var("TIEPHOID_AV1_FILE") else { return };
        let path = PathBuf::from(file);
        let info = media::probe(&path).unwrap();
        let stream = info.video().unwrap().index;
        let idx = Arc::new(build_key_index(&path, stream).unwrap());
        let p = Player::spawn(path, stream, idx.clone(), false, 0.0);
        for t in [0.0, 0.5, 1.0, 1800.25, 1801.0, 600.0, 3.0] {
            p.lock().target = t;
            p.shared.1.notify_all();
            let start = Instant::now();
            loop {
                let s = p.lock();
                assert!(s.error.is_none(), "player error: {:?}", s.error);
                if let Some((pts, _)) = s.frame_for(&idx, t) {
                    assert!(pts <= t + 1e-6 && t - pts < 0.05, "t {t}: got frame at {pts}");
                    println!("t={t}: frame {pts:.3} after {:?}", start.elapsed());
                    break;
                }
                drop(s);
                assert!(start.elapsed() < Duration::from_secs(10), "no frame for t = {t}");
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        // playback: 2 s of 60 fps, frame by frame, must keep up
        let start = Instant::now();
        let mut shown = 0;
        let mut last = -1.0;
        while start.elapsed() < Duration::from_secs(2) {
            let t = 600.0 + start.elapsed().as_secs_f64();
            p.lock().target = t;
            p.shared.1.notify_all();
            if let Some((pts, _)) = p.lock().frame_for(&idx, t) {
                if pts != last {
                    shown += 1;
                    last = pts;
                }
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        println!("playback: {shown} distinct frames in 2 s");
        assert!(shown >= 100, "only {shown} frames shown in 2 s");
    }

    /// Playback speed of the real player (any codec): TIEPHOID_PLAY_FILE=<file>
    /// [TIEPHOID_NO_HW=1] cargo test --release play_speed -- --ignored --nocapture.
    /// Asks for each frame in turn as soon as the last one came.
    #[test]
    #[ignore]
    fn play_speed() {
        let Ok(f) = std::env::var("TIEPHOID_PLAY_FILE") else { return };
        if std::env::var_os("TIEPHOID_NO_HW").is_some() {
            crate::platform::hwdec::set_enabled(false);
        }
        let path = PathBuf::from(f);
        let info = media::probe(&path).unwrap();
        let v = info.video().unwrap().clone();
        let idx = Arc::new(build_key_index(&path, v.index).unwrap());
        let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
        let p = Player::spawn(path, v.index, idx.clone(), false, 0.0);
        let n = ((info.duration - 0.1) * fps).clamp(1.0, 240.0) as usize;
        let start = Instant::now();
        let mut first = None;
        for i in 0..n {
            let t = (i as f64 + 0.5) / fps;
            {
                p.lock().target = t;
            }
            p.shared.1.notify_all();
            loop {
                let s = p.lock();
                assert!(s.error.is_none(), "player error: {:?}", s.error);
                if s.frame_for(&idx, t).is_some_and(|(pts, _)| t - pts < 1.0 / fps) {
                    break;
                }
                drop(s);
                assert!(start.elapsed() < Duration::from_secs(120), "stuck at frame {i}");
                std::thread::sleep(Duration::from_micros(200));
            }
            if i == 0 {
                first = Some(Instant::now());
            }
        }
        let el = first.unwrap().elapsed().as_secs_f64();
        println!("{} {}x{} {:.0} fps source: {} frames at {:.1} fps ({:.1} ms a frame)", v.codec.name(), v.width, v.height, fps, n - 1, (n - 1) as f64 / el, el * 1e3 / (n - 1) as f64);
    }

    /// Missing media: nothing is decoded or played, and it comes back fresh.
    #[test]
    fn offline_media_is_never_decoded() {
        let mut v = VideoCache::default();
        let path = PathBuf::from("no such file.mp4");
        v.set_offline(7, true);
        assert!(v.is_offline(7));
        assert!(matches!(v.frame_at(7, 0, &path, 1.0), FrameState::Failed(e) if e == OFFLINE));
        assert!(v.frame_second(7, 0, &path, 1.0).is_none());
        assert!(v.thumb(7, 0, &path, 1.0).is_none());
        assert!(v.indexing.is_empty() && v.players.is_empty(), "nothing was started for it");
        v.set_offline(7, false);
        assert!(!v.is_offline(7));
        let mut a = crate::app::audio::AudioCache::default();
        a.set_offline(7, true);
        a.request_streams(7, &[0, 1], path.clone());
        assert!(a.get(7, 0).is_none() && !a.loading(), "no sound decoded for it");
    }

    #[test]
    fn player_delivers_frames_after_seeks() {
        let path = PathBuf::from("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !path.exists() {
            return;
        }
        let info = media::probe(&path).unwrap();
        let stream = info.video().unwrap().index;
        let idx = Arc::new(build_key_index(&path, stream).unwrap());
        let p = Player::spawn(path, stream, idx.clone(), false, 0.0);
        for t in [0.0, 100.0, 100.5, 3.0, 0.0] {
            {
                let mut s = p.lock();
                s.target = t;
            }
            p.shared.1.notify_all();
            let start = Instant::now();
            loop {
                let s = p.lock();
                assert!(s.error.is_none(), "player error: {:?}", s.error);
                if let Some((pts, _)) = s.frame_for(&idx, t) {
                    assert!(pts <= t + 1e-6 && t - pts < 0.1, "t {t}: got frame at {pts}");
                    break;
                }
                drop(s);
                assert!(start.elapsed() < Duration::from_secs(10), "no frame for t = {t}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Playing backwards: every frame of two seconds comes, last first,
    /// quickly enough to play (hardware or our own decoder, both samples).
    /// A transition between two parts of one file: the incoming part plays on
    /// the second player; once the transition is over the picture carries on
    /// from it, without the first player seeking there and catching up.
    #[test]
    fn a_transition_carries_on_with_its_second_player() {
        for (file, from) in [("../samples/Cinestudy Project 1 Shot 01.mp4", 20.0), ("../samples/Sample_1.mkv", 30.0)] {
        let path = PathBuf::from(file);
        if !path.exists() {
            continue;
        }
        let info = media::probe(&path).unwrap();
        let st = info.video().unwrap().index;
        let fps = info.video().unwrap().fps.max(1.0);
        let mut v = VideoCache::default();
        let m = 7u64;
        // The outgoing part from 20 s, the incoming from 4 s, side by side for 1 s.
        let ready = |v: &mut VideoCache, t: f64, second: bool| -> Duration {
            let t0 = Instant::now();
            loop {
                v.poll();
                let got = if second { v.frame_second(m, st, &path, t).is_some() && v.last_exact2.get(&(m, st)).is_some_and(|(p, _)| (p - t).abs() < 1.0 / fps) } else { matches!(v.frame_at(m, st, &path, t), FrameState::Ready(_)) };
                if got {
                    return t0.elapsed();
                }
                assert!(t0.elapsed() < Duration::from_secs(20), "no frame at {t}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let n = fps as usize;
        for i in 0..n {
            let d = i as f64 / fps;
            ready(&mut v, from + d, false);
            ready(&mut v, 4.0 + d, true);
        }
        // The transition is over: only the incoming part, from where it was.
        let first = ready(&mut v, 4.0 + n as f64 / fps, false);
        eprintln!("{file}: first frame after the transition: {:.1} ms", first.as_secs_f64() * 1e3);
        // Proves we did not seek the first player. Standing hardware skip list
        // omits this test from the default release suite (RULES 40). One busy-machine
        // run measured ~21 ms; keep the original 20 ms budget until Exdocious
        // approves a higher limit with a recorded measurement.
        assert!(first < Duration::from_millis(20), "{file}: the picture waited {first:?} after the transition");
        }
    }

    #[test]
    fn player_recovers_after_jumping_back_while_playing() {
        // The user's steps: play to about 15 s, jump back to about 4 s while
        // playing, keep playing: frames must keep coming, in order, on time.
        let path = PathBuf::from("../samples/Cinestudy Project 1 Shot 01.mp4");
        if !path.exists() {
            return;
        }
        let info = media::probe(&path).unwrap();
        let v = info.video().unwrap().clone();
        let idx = Arc::new(build_key_index(&path, v.index).unwrap());
        let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
        let p = Player::spawn(path.clone(), v.index, idx.clone(), false, 13.0);
        // The Source monitor showing the same file (its own player, idle).
        let _source = Player::spawn(path, v.index, idx.clone(), false, 4.0);
        // Plays a stretch at playing speed from `from`: (late frames, out of order, worst wait).
        let play = |from: f64, secs: f64| -> (usize, usize, Duration) {
            let n = (secs * fps) as usize;
            let t0 = Instant::now();
            let (mut late, mut disorder, mut worst, mut last) = (0, 0, Duration::ZERO, f64::NEG_INFINITY);
            for i in 0..n {
                let t = from + i as f64 / fps;
                let due = t0 + Duration::from_secs_f64(i as f64 / fps);
                if let Some(w) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(w);
                }
                if p.lock().set_target(t) {
                    p.shared.1.notify_all();
                }
                let start = Instant::now();
                let pts = loop {
                    let s = p.lock();
                    assert!(s.error.is_none(), "player error: {:?}", s.error);
                    if let Some((pts, _)) = s.frame_for(&idx, t) {
                        break pts;
                    }
                    drop(s);
                    assert!(start.elapsed() < Duration::from_secs(10), "no frame for t = {t}");
                    std::thread::sleep(Duration::from_millis(1));
                };
                if i > 0 {
                    worst = worst.max(start.elapsed());
                    late += (Instant::now() > due + Duration::from_secs_f64(1.0 / fps)) as usize;
                }
                disorder += (pts < last - 1e-6) as usize;
                last = pts;
            }
            (late, disorder, worst)
        };
        let before = play(13.0, 2.0);
        // The jump back, then a small step back too (the clock settling).
        let after = play(4.0, 3.0);
        eprintln!("before the jump: {before:?}; after: {after:?}");
        assert_eq!(after.1, 0, "frames out of order after the jump");
        assert!(after.0 * 10 <= (3.0 * fps) as usize, "{} of {} frames late after the jump", after.0, (3.0 * fps) as usize);
    }

    #[test]
    fn player_plays_backwards() {
        for (file, from) in [("../samples/Cinestudy Project 1 Shot 01.mp4", 6.0), ("../samples/Sample_1.mkv", 22.0)] {
            let path = PathBuf::from(file);
            if !path.exists() {
                continue;
            }
            let info = media::probe(&path).unwrap();
            let v = info.video().unwrap().clone();
            let idx = Arc::new(build_key_index(&path, v.index).unwrap());
            let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
            let p = Player::spawn(path, v.index, idx.clone(), false, from);
            let n = (2.0 * fps) as usize;
            let mut t0 = Instant::now();
            let mut worst = Duration::ZERO;
            let mut late = 0;
            for i in 0..n {
                let t = from - (i as f64 + 0.5) / fps;
                // At playing speed: each frame is due 1/fps after the last.
                let due = t0 + Duration::from_secs_f64(i.saturating_sub(1) as f64 / fps);
                if let Some(w) = due.checked_duration_since(Instant::now()) {
                    std::thread::sleep(w);
                }
                if p.lock().set_target(t) {
                    p.shared.1.notify_all();
                }
                let start = Instant::now();
                loop {
                    let s = p.lock();
                    assert!(s.error.is_none(), "player error: {:?}", s.error);
                    if let Some((pts, _)) = s.frame_for(&idx, t) {
                        assert!(pts <= t + 1e-6 && t - pts < 1.5 / fps, "{file} t {t}: got frame at {pts}");
                        break;
                    }
                    drop(s);
                    assert!(start.elapsed() < Duration::from_secs(10), "{file}: no frame for t = {t}");
                    std::thread::sleep(Duration::from_millis(1));
                }
                // The first frame is a seek (decoded from its key frame): the
                // clock starts after it.
                if i == 0 {
                    t0 = Instant::now();
                } else {
                    worst = worst.max(start.elapsed());
                    late += (Instant::now() > due + Duration::from_secs_f64(1.0 / fps)) as usize;
                }
            }
            eprintln!("{file}: backwards at playing speed, {late} of {n} frames late, worst wait {:.0} ms", worst.as_secs_f64() * 1000.0);
            // Strict (1 in 20) when measuring speed alone (TIEPHOID_SPEED_TESTS); with the whole
            // suite sharing the CPU, only a real slow-down (a third late) fails.
            let strict = std::env::var_os("TIEPHOID_SPEED_TESTS").is_some();
            assert!(if strict { late * 20 <= n } else { late * 3 <= n }, "{file}: {late} of {n} frames late");
            assert!(p.lock().frames.len() <= 2 * back_frames(&idx), "keeps a bounded window");
        }
    }
}
