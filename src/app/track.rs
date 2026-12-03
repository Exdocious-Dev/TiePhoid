//! Tracking: a clip's effect shape (e.g. a blur over a face, a brighter
//! spot) follows what is under it. From the playhead to the clip's end, the
//! patch under the shape's middle is looked for in each next picture (a
//! small luma copy; the best match within reach, the patch's own brightness
//! taken out so light changes don't throw it), and the shape's place is
//! written as the clip's keyframes.

use super::compose::{keyed, XfKey};
use super::editor::{Clip, Editor, TrackKind};
use crate::media::av1_decode::Frame;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// The pictures are tracked this wide.
const W: usize = 320;
/// Looks per second of footage (and keyframes).
const RATE: f64 = 12.0;
/// How far (pixels of the W-wide copy) the subject may move between looks.
const REACH: i32 = 14;

fn luma(f: &Frame, w: usize, h: usize) -> Vec<u8> {
    let p = &f.planes[0];
    let shift = f.bit_depth.saturating_sub(8) as u32;
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        let sy = (y * 2 + 1) * f.height / (h * 2);
        for x in 0..w {
            let sx = (x * 2 + 1) * f.width / (w * 2);
            out.push((p.data[sy.min(p.height.saturating_sub(1)) * p.stride + sx.min(p.width.saturating_sub(1))] >> shift) as u8);
        }
    }
    out
}

/// The patch (pw x ph) at (x, y) top-left, its mean taken out.
fn patch(img: &[u8], w: usize, x: i32, y: i32, pw: usize, ph: usize) -> Vec<f32> {
    let mut v: Vec<f32> = (0..ph).flat_map(|j| (0..pw).map(move |i| img[(y as usize + j) * w + x as usize + i] as f32)).collect();
    let m = v.iter().sum::<f32>() / v.len().max(1) as f32;
    v.iter_mut().for_each(|p| *p -= m);
    v
}

/// The subject's middle in each picture (pixels), starting at `start` in
/// `frames[0]`, with a patch of `pw` x `ph` pixels. Each next picture: the
/// closest match within REACH of the last place.
pub fn follow(frames: &[Vec<u8>], w: usize, h: usize, start: (f32, f32), pw: usize, ph: usize) -> Vec<(f32, f32)> {
    let (pw, ph) = (pw.clamp(8, w / 2), ph.clamp(8, h / 2));
    let clampx = |x: i32| x.clamp(0, (w - pw) as i32);
    let clampy = |y: i32| y.clamp(0, (h - ph) as i32);
    let (mut x, mut y) = (clampx((start.0 - pw as f32 / 2.0).round() as i32), clampy((start.1 - ph as f32 / 2.0).round() as i32));
    let Some(first) = frames.first() else { return Vec::new() };
    let mut tpl = patch(first, w, x, y, pw, ph);
    let mut out = vec![(x as f32 + pw as f32 / 2.0, y as f32 + ph as f32 / 2.0)];
    for f in &frames[1..] {
        let sad = |cx: i32, cy: i32| -> f32 {
            let p = patch(f, w, cx, cy, pw, ph);
            p.iter().zip(&tpl).map(|(a, b)| (a - b).abs()).sum()
        };
        // Coarse (every 2 pixels), then the neighbours of the best.
        let mut best = (x, y, f32::MAX);
        for dy in (-REACH..=REACH).step_by(2) {
            for dx in (-REACH..=REACH).step_by(2) {
                let (cx, cy) = (clampx(x + dx), clampy(y + dy));
                let s = sad(cx, cy);
                if s < best.2 {
                    best = (cx, cy, s);
                }
            }
        }
        let (bx, by) = (best.0, best.1);
        for dy in -1..=1 {
            for dx in -1..=1 {
                let (cx, cy) = (clampx(bx + dx), clampy(by + dy));
                let s = sad(cx, cy);
                if s < best.2 {
                    best = (cx, cy, s);
                }
            }
        }
        (x, y) = (best.0, best.1);
        // The look changes slowly (turning heads, light): the patch follows a little.
        let now = patch(f, w, x, y, pw, ph);
        for (t, n) in tpl.iter_mut().zip(&now) {
            *t = *t * 0.75 + n * 0.25;
        }
        out.push((x as f32 + pw as f32 / 2.0, y as f32 + ph as f32 / 2.0));
    }
    out
}

/// What a track moves: the clip's own shape (mask), or an overlay clip
/// following something in the clip under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackMode {
    Mask,
    Follow { base: u64 },
}

/// A track being worked out.
pub struct TrackJob {
    /// The clip that gets the keyframes.
    pub clip: u64,
    pub mode: TrackMode,
    pub done: Arc<AtomicU32>,
    pub total: u32,
    rx: Receiver<Result<Vec<(f64, f32, f32)>, String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for TrackJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// The video clip under overlay `o` at `t`: the top one on a track below its own.
fn under(ed: &Editor, o: &Clip, t: f64) -> Option<Clip> {
    ed.clips.iter().filter(|c| c.kind == TrackKind::Video && c.track > o.track && c.start <= t && t < c.end() && c.speed > 0.0 && !c.reverse).min_by_key(|c| c.track).cloned()
}

impl Editor {
    /// Starts tracking the effect shape of video clip `id` from timeline time
    /// `t` to the clip's end (or back to its start).
    pub fn start_track(&mut self, id: u64, t: f64) -> String {
        self.start_track_dir(id, t, false)
    }

    pub fn start_track_dir(&mut self, id: u64, t: f64, backwards: bool) -> String {
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        if c.kind != TrackKind::Video || c.speed <= 0.0 || c.reverse {
            return "Tracking works on video clips playing forwards".into();
        }
        let t = if t >= c.start && t < c.end() { t } else { c.start };
        let fx = super::compose::keyed_fx(&c, t);
        let Some(mask) = fx.mask else {
            return "Put a shape on the clip's look first (Inspector > the clip's mask, e.g. with a blur), over what it should follow; then Track".into();
        };
        self.spawn_track(id, TrackMode::Mask, &c, t, (mask.cx, mask.cy), (mask.w * 0.6, mask.h * 0.6), backwards)
    }

    /// Overlay clip `id` (a picture, sticker or title clip on a track above
    /// another clip) follows what is under its middle in the clip below,
    /// from `t` to the end of either clip (or back to the start).
    pub fn start_follow(&mut self, id: u64, t: f64, backwards: bool) -> String {
        let Some(o) = self.clip(id).cloned() else { return String::new() };
        if o.kind != TrackKind::Video {
            return "Follow works on video and picture clips".into();
        }
        let t = if t >= o.start && t < o.end() { t } else { o.start };
        let Some(b) = under(self, &o, t) else { return "Put the clip over another video clip (on a track above it) to follow something in it".into() };
        let (ox, bx) = (keyed(&o, t), keyed(&b, t));
        // The overlay's middle on the frame, then on the picture below (its placement undone).
        let (fx, fy) = (0.5 + ox.x, 0.5 + ox.y);
        let s = bx.scale.max(0.01);
        let (u, v) = ((fx - 0.5 - bx.x) / s + 0.5, (fy - 0.5 - bx.y) / s + 0.5);
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return "The clip's middle isn't over the picture below".into();
        }
        let size = (ox.scale / s).clamp(0.08, 0.3);
        self.spawn_track(id, TrackMode::Follow { base: b.id }, &b, t, (u, v), (size, size), backwards)
    }

    /// Reads clip `src`'s pictures (from `t` to its end, or from its start
    /// to `t`) and follows the patch at `at` (shares of its picture).
    #[allow(clippy::too_many_arguments)]
    fn spawn_track(&mut self, target: u64, mode: TrackMode, src: &Clip, t: f64, at: (f32, f32), patch: (f32, f32), backwards: bool) -> String {
        if self.tracking.is_some() {
            return "Something is already being tracked".into();
        }
        let Some(m) = self.media_item(src.media) else { return String::new() };
        let Some(v) = m.info.video().cloned() else { return "That clip has no picture".into() };
        let h = (W * v.height as usize / v.width.max(1) as usize).max(16);
        let (from, to) = if backwards { (src.in_point, src.src_at(t)) } else { (src.src_at(t), src.src_end()) };
        if to - from < 2.0 / RATE {
            return if backwards { "The playhead is at the clip's start: nothing to track back to".into() } else { "Too little of the clip left to track".into() };
        }
        let path = m.info.path.clone();
        let total = ((to - from) * RATE).ceil().max(1.0) as u32;
        let (pw, ph) = ((patch.0 * W as f32) as usize, (patch.1 * h as f32) as usize);
        let start = (at.0 * W as f32, at.1 * h as f32);
        let done = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (d, cc) = (done.clone(), cancel.clone());
        let started = std::thread::Builder::new().name("tiephoid-track".into()).spawn(move || {
            let res = (|| {
                let mut r = super::export::FrameReader::open(&path, v.index, v.codec)?;
                let (mut frames, mut times) = (Vec::new(), Vec::new());
                let mut s = from;
                while s < to + 1e-6 {
                    if cc.load(Ordering::Relaxed) {
                        return Err("stopped".to_string());
                    }
                    let Some(f) = r.frame_at(s)? else { break };
                    frames.push(luma(f, W, h));
                    times.push(s);
                    d.fetch_add(1, Ordering::Relaxed);
                    s += 1.0 / RATE;
                }
                // Backwards: the pictures read forwards, followed from the last one.
                if backwards {
                    frames.reverse();
                    times.reverse();
                }
                let at = follow(&frames, W, h, start, pw, ph);
                Ok(times.into_iter().zip(at).map(|(s, (x, y))| (s, x / W as f32, y / h as f32)).collect())
            })();
            let _ = tx.send(res);
        });
        if let Err(e) = started {
            return format!("Couldn't start: {e}");
        }
        self.tracking = Some(TrackJob { clip: target, mode, done, total, rx, cancel });
        match (mode, backwards) {
            (TrackMode::Mask, false) => "Tracking the shape from the playhead to the clip's end...".into(),
            (TrackMode::Mask, true) => "Tracking the shape from the playhead back to the clip's start...".into(),
            (_, false) => "Following what is under the clip, from the playhead on...".into(),
            (_, true) => "Following what is under the clip, from the playhead back...".into(),
        }
    }

    /// A finished track: the shape's keyframes written (one undo step).
    pub fn poll_track(&mut self) -> Option<String> {
        let res = self.tracking.as_ref()?.rx.try_recv().ok()?;
        let job = self.tracking.take()?;
        Some(match res {
            Err(e) => format!("Couldn't track: {e}"),
            Ok(path) if path.len() < 2 => "Too little of the clip to track".into(),
            Ok(path) => match job.mode {
                TrackMode::Mask => self.apply_track(job.clip, &path),
                TrackMode::Follow { base } => self.apply_follow(job.clip, base, &path),
            },
        })
    }

    /// Writes the tracked places (source time, shape middle x, y as shares
    /// of the picture) as clip `id`'s keyframes: the keyframes in that
    /// stretch are replaced, its placement and look otherwise kept.
    pub fn apply_track(&mut self, id: u64, path: &[(f64, f32, f32)]) -> String {
        let Some(i) = self.clips.iter().position(|c| c.id == id) else { return "The clip went while it was being tracked".into() };
        let c = self.clips[i].clone();
        let (a, b) = (path[0].0.min(path[path.len() - 1].0), path[0].0.max(path[path.len() - 1].0));
        let mut keys: Vec<XfKey> = c.keys.iter().filter(|k| k.src < a - 1e-6 || k.src > b + 1e-6).cloned().collect();
        for &(s, x, y) in path {
            let tl = c.t_at(s);
            let mut fx = super::compose::keyed_fx(&c, tl);
            if let Some(m) = fx.mask.as_mut() {
                let (dx, dy) = (x - m.cx, y - m.cy);
                m.cx = x;
                m.cy = y;
                // A path shape moves as a whole.
                for p in m.pts.iter_mut().take(m.n as usize) {
                    p.0 += dx;
                    p.1 += dy;
                }
            }
            keys.push(XfKey::of(s, &keyed(&c, tl), &fx));
        }
        keys.sort_by(|p, q| p.src.total_cmp(&q.src));
        let n = path.len();
        self.record_edit("Track the shape");
        self.clips[i].keys = keys;
        format!("The shape follows its subject: {n} keyframes ({:.1} s; drag one on the clip to fix a slip, one undo takes them all back)", b - a)
    }

    /// Writes the followed places (the clip below's source time, the
    /// subject's middle as shares of its picture) as overlay `id`'s
    /// placement keyframes: its middle stays on the subject.
    pub fn apply_follow(&mut self, id: u64, base: u64, path: &[(f64, f32, f32)]) -> String {
        let Some(i) = self.clips.iter().position(|c| c.id == id) else { return "The clip went while it was being tracked".into() };
        let Some(b) = self.clip(base).cloned() else { return "The clip below went while it was being tracked".into() };
        let o = self.clips[i].clone();
        // The stretch on the overlay's own footage.
        let ts: Vec<f64> = path.iter().map(|p| b.t_at(p.0)).filter(|t| *t >= o.start - 1e-6 && *t <= o.end() + 1e-6).collect();
        if ts.len() < 2 {
            return "The clips don't overlap long enough to follow".into();
        }
        let (ta, tb) = ts.iter().fold((f64::MAX, f64::MIN), |(a, b), t| (a.min(*t), b.max(*t)));
        let (sa, sb) = (o.src_at(ta).min(o.src_at(tb)), o.src_at(ta).max(o.src_at(tb)));
        let mut keys: Vec<XfKey> = o.keys.iter().filter(|k| k.src < sa - 1e-6 || k.src > sb + 1e-6).cloned().collect();
        let mut n = 0;
        for &(s, u, v) in path {
            let tl = b.t_at(s);
            if tl < o.start - 1e-6 || tl > o.end() + 1e-6 {
                continue;
            }
            let bx = keyed(&b, tl);
            let mut x = keyed(&o, tl);
            // The subject on the frame (through the placement of the clip below).
            x.x = (u - 0.5) * bx.scale + bx.x;
            x.y = (v - 0.5) * bx.scale + bx.y;
            keys.push(XfKey::of(o.src_at(tl), &x, &super::compose::keyed_fx(&o, tl)));
            n += 1;
        }
        keys.sort_by(|p, q| p.src.total_cmp(&q.src));
        self.record_edit("Follow the subject");
        self.clips[i].keys = keys;
        format!("The clip follows what is under it: {n} keyframes ({:.1} s; drag one to fix a slip, one undo takes them all back)", tb - ta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A textured square moving across a busy background (and getting a
    /// little brighter): followed to within a couple of pixels.
    #[test]
    fn a_moving_square_is_followed() {
        let (w, h) = (W, 180usize);
        let hash = |x: usize, y: usize| {
            let mut v = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
            v ^= v >> 15;
            v = v.wrapping_mul(0x2C1B_3C6D);
            v ^= v >> 12;
            v
        };
        let bg = |x: usize, y: usize| (hash(x / 3, y / 3 + 1000) % 40) as u8 + 60;
        let mut frames = Vec::new();
        let mut truth = Vec::new();
        for k in 0..30usize {
            let (sx, sy) = (40 + k * 7, 60 + k * 2);
            let lift = k as u8;
            let f: Vec<u8> = (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    if x >= sx && x < sx + 30 && y >= sy && y < sy + 30 {
                        (hash((x - sx) / 2, (y - sy) / 2) % 90) as u8 + 120 + lift
                    } else {
                        bg(x, y)
                    }
                })
                .collect();
            frames.push(f);
            truth.push((sx as f32 + 15.0, sy as f32 + 15.0));
        }
        let got = follow(&frames, w, h, truth[0], 24, 24);
        assert_eq!(got.len(), frames.len());
        for (k, (g, t)) in got.iter().zip(&truth).enumerate() {
            assert!((g.0 - t.0).abs() <= 2.0 && (g.1 - t.1).abs() <= 2.0, "look {k}: {g:?} vs {t:?}");
        }
    }

    /// An overlay follows the subject of the clip under it: its middle on
    /// the frame where the subject is.
    #[test]
    fn an_overlay_follows_the_clip_below() {
        use super::super::editor::tests_support;
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let base = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        let top = e.add_track(TrackKind::Video, "Sticker");
        let mut o = base.clone();
        o.id = 999_001;
        o.link = 999_002;
        o.track = top;
        o.xf.scale = 0.2;
        e.clips.push(o.clone());
        assert!(e.start_follow(base.id, 1.0, false).contains("over another video clip"));
        let path: Vec<(f64, f32, f32)> = (0..12).map(|k| (1.0 + k as f64 / RATE, 0.5 + k as f32 * 0.02, 0.4)).collect();
        let msg = e.apply_follow(o.id, base.id, &path);
        assert!(msg.starts_with("The clip follows"), "{msg}");
        let c = e.clip(o.id).unwrap();
        assert_eq!(c.keys.len(), 12);
        let last = c.keys.last().unwrap();
        assert!((last.x - 0.22).abs() < 1e-4 && (last.y + 0.1).abs() < 1e-4, "{} {}", last.x, last.y);
        e.undo();
        assert!(e.clip(o.id).unwrap().keys.is_empty());
    }

    /// The tracked places become keyframes moving the clip's mask; undo
    /// takes them away.
    #[test]
    fn the_mask_follows_in_keyframes() {
        use super::super::editor::tests_support;
        let mut e = Editor::default();
        let m = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(m, 0.0, None);
        let id = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        assert!(e.start_track(id, 1.0).contains("shape on the clip"));
        let i = e.clips.iter().position(|c| c.id == id).unwrap();
        e.clips[i].vfx.blur = 20.0;
        e.clips[i].vfx.mask = Some(crate::app::compose::Mask::new(true));
        let path: Vec<(f64, f32, f32)> = (0..24).map(|k| (2.0 + k as f64 / RATE, 0.3 + k as f32 * 0.01, 0.5)).collect();
        let msg = e.apply_track(id, &path);
        assert!(msg.starts_with("The shape follows"), "{msg}");
        let c = e.clip(id).unwrap();
        assert_eq!(c.keys.len(), 24);
        let mid = super::super::compose::keyed_fx(c, c.t_at(2.0 + 12.0 / RATE));
        let mk = mid.mask.unwrap();
        assert!((mk.cx - 0.42).abs() < 0.01 && mid.blur == 20.0, "{mk:?}");
        e.undo();
        assert!(e.clip(id).unwrap().keys.is_empty());
    }
}
