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
#[cfg(test)]
pub fn follow(frames: &[Vec<u8>], w: usize, h: usize, start: (f32, f32), pw: usize, ph: usize) -> Vec<(f32, f32)> {
    follow_reach(frames, w, h, start, pw, ph, REACH).into_iter().map(|p| (p.0, p.1)).collect()
}

/// `follow` with how far the subject may move between looks (`reach`), and how
/// sure each step is (0..1: how well the best match fits).
pub fn follow_reach(frames: &[Vec<u8>], w: usize, h: usize, start: (f32, f32), pw: usize, ph: usize, reach: i32) -> Vec<(f32, f32, f32)> {
    let (pw, ph) = (pw.clamp(8, w / 2), ph.clamp(8, h / 2));
    let clampx = |x: i32| x.clamp(0, (w - pw) as i32);
    let clampy = |y: i32| y.clamp(0, (h - ph) as i32);
    let (mut x, mut y) = (clampx((start.0 - pw as f32 / 2.0).round() as i32), clampy((start.1 - ph as f32 / 2.0).round() as i32));
    let Some(first) = frames.first() else { return Vec::new() };
    let mut tpl = patch(first, w, x, y, pw, ph);
    let mut out = vec![(x as f32 + pw as f32 / 2.0, y as f32 + ph as f32 / 2.0, 1.0)];
    for f in &frames[1..] {
        let sad = |cx: i32, cy: i32| -> f32 {
            let p = patch(f, w, cx, cy, pw, ph);
            p.iter().zip(&tpl).map(|(a, b)| (a - b).abs()).sum()
        };
        // Coarse (every 2 pixels), then the neighbours of the best.
        let mut best = (x, y, f32::MAX);
        for dy in (-reach..=reach).step_by(2) {
            for dx in (-reach..=reach).step_by(2) {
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
        // Sure: a match within a few levels per pixel on average.
        let sure = (1.0 - best.2 / (pw * ph) as f32 / 40.0).clamp(0.0, 1.0);
        out.push((x as f32 + pw as f32 / 2.0, y as f32 + ph as f32 / 2.0, sure));
    }
    out
}

/// How a track follows its subject (the Subject / tracking panel).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackSettings {
    /// 0 snaps to every look .. 1 eases a lot (no snapping).
    pub smooth: f32,
    /// Moves smaller than this share of the picture are held still.
    pub dead: f32,
    /// How far (pixels of the 320-wide copy) the subject may move between looks.
    pub reach: i32,
}

impl Default for TrackSettings {
    fn default() -> Self {
        TrackSettings { smooth: 0.5, dead: 0.005, reach: REACH }
    }
}

/// Eases a tracked path (time, x, y as shares): small moves under `dead` held,
/// the rest followed at a rate set by `smooth`, once forwards and once
/// backwards so it doesn't lag behind the subject.
pub fn smooth_path(path: &mut [(f64, f32, f32)], set: &TrackSettings) {
    let k = 1.0 - set.smooth.clamp(0.0, 1.0) * 0.9;
    let pass = |p: &mut dyn Iterator<Item = &mut (f64, f32, f32)>| {
        let mut held: Option<(f32, f32)> = None;
        for q in p {
            let (hx, hy) = held.unwrap_or((q.1, q.2));
            let (dx, dy) = (q.1 - hx, q.2 - hy);
            let (nx, ny) = if (dx * dx + dy * dy).sqrt() < set.dead { (hx, hy) } else { (hx + dx * k, hy + dy * k) };
            q.1 = nx;
            q.2 = ny;
            held = Some((nx, ny));
        }
    };
    pass(&mut path.iter_mut());
    pass(&mut path.iter_mut().rev());
}

/// What a track moves: the clip's own shape (mask), or an overlay clip
/// following something in the clip under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackMode {
    Mask,
    Follow { base: u64 },
    /// Title `index` (in the edit's titles) follows the subject in the clip.
    Title { index: usize },
}

/// A track being worked out.
pub struct TrackJob {
    /// The clip that gets the keyframes.
    pub clip: u64,
    pub mode: TrackMode,
    pub done: Arc<AtomicU32>,
    pub total: u32,
    /// The clip whose pictures are followed (for the panel's path).
    pub base: u64,
    /// After a forward track, the same back from where it started (Both ways).
    pub then_back: Option<f64>,
    rx: Receiver<Result<Vec<(f64, f32, f32, f32)>, String>>,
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

    /// The Subject / tracking panel's start: the subject box (shares of the base
    /// picture) followed from `t`, driving an overlay's place (the selected clip
    /// over another) or the selected clip's own mask. `both`: forwards, then back.
    pub fn start_subject_both(&mut self, t: f64) -> String {
        let m = self.start_subject(t, false);
        if let Some(j) = self.tracking.as_mut() {
            j.then_back = Some(t);
        }
        m
    }

    pub fn start_subject(&mut self, t: f64, backwards: bool) -> String {
        let Some((cx, cy, bw, bh)) = self.track_box else { return "Drag a box around the subject on the tracking preview first".into() };
        let Some(id) = self.selected.iter().copied().find(|i| self.clip(*i).is_some_and(|c| c.kind == TrackKind::Video)) else {
            return "Select the clip to move (an overlay over the subject's clip, or the clip with the mask)".into();
        };
        let Some(o) = self.clip(id).cloned() else { return String::new() };
        let t = if t >= o.start && t < o.end() { t } else { o.start };
        match self.track_drive {
            1 => {
                let c = o;
                if c.speed <= 0.0 || c.reverse {
                    return "Tracking works on clips playing forwards".into();
                }
                if super::compose::keyed_fx(&c, t).mask.is_none() {
                    return "Put a shape on the clip first (Inspector > mask, e.g. with a blur), then track it".into();
                }
                self.spawn_track(id, TrackMode::Mask, &c, t, (cx, cy), (bw, bh), backwards)
            }
            2 => self.start_reframe(id),
            3 => {
                let Some(index) = self.titles.iter().position(|ti| t >= ti.start && t < ti.end) else {
                    return "Put the playhead on the title that should follow (and select the subject's video clip)".into();
                };
                if o.speed <= 0.0 || o.reverse {
                    return "Tracking works on clips playing forwards".into();
                }
                self.spawn_track(id, TrackMode::Title { index }, &o, t, (cx, cy), (bw, bh), backwards)
            }
            _ => {
                let Some(b) = under(self, &o, t).or_else(|| (o.speed > 0.0 && !o.reverse).then(|| o.clone())) else {
                    return "Put the overlay over another video clip (a track above it)".into();
                };
                if b.id == o.id {
                    return "Select the overlay (a sticker, logo or title clip above the subject's clip) to make it follow".into();
                }
                self.spawn_track(id, TrackMode::Follow { base: b.id }, &b, t, (cx, cy), (bw, bh), backwards)
            }
        }
    }

    /// A title follows a tracked subject (source time, x, y as shares of clip
    /// `base`'s picture): each of its layers keeps its offset from the subject
    /// at the first tracked moment; their keyframes in the tracked stretch are
    /// replaced (one undo step).
    pub fn apply_title_follow(&mut self, index: usize, base: u64, path: &[(f64, f32, f32)]) -> String {
        let Some(b) = self.clip(base).cloned() else { return "The subject's clip is gone".into() };
        let Some(title) = self.titles.get(index).cloned() else { return "The title is gone".into() };
        // The subject on the frame, at title time.
        let pts: Vec<(f64, f32, f32)> = path
            .iter()
            .map(|&(s, u, v)| {
                let t = b.t_at(s);
                let x = keyed(&b, t);
                (t - title.start, 0.5 + x.x + (u - 0.5) * x.scale, 0.5 + x.y + (v - 0.5) * x.scale)
            })
            .filter(|p| p.0 >= 0.0 && p.0 <= title.end - title.start)
            .collect();
        if pts.len() < 2 {
            return "The track and the title don't overlap in time".into();
        }
        self.record_edit("Title follows the subject");
        let (t0, t1) = (pts[0].0.min(pts[pts.len() - 1].0), pts[0].0.max(pts[pts.len() - 1].0));
        let first = pts.iter().min_by(|a, c| a.0.total_cmp(&c.0)).copied().unwrap_or(pts[0]);
        let ti = &mut self.titles[index];
        for layer in &mut ti.design.layers {
            let s0 = layer.state(first.0);
            let (ox, oy) = (s0.x - first.1, s0.y - first.2);
            let states: Vec<_> = pts.iter().map(|p| (p.0, layer.state(p.0), p.1, p.2)).collect();
            layer.keys.retain(|k| k.t < t0 - 1e-6 || k.t > t1 + 1e-6);
            for (tt, st, x, y) in states {
                layer.keys.push(super::design::Key { t: tt, x: x + ox, y: y + oy, ..st });
            }
            layer.keys.sort_by(|a, c| a.t.total_cmp(&c.t));
        }
        format!("The title follows the subject over {:.1} s ({} keyframes per layer)", t1 - t0, pts.len())
    }

    /// The clip whose picture the panel shows and tracks: the selected clip's
    /// clip below (overlay mode), else the selected clip itself.
    pub fn subject_base(&self, t: f64) -> Option<Clip> {
        let o = self.selected.iter().filter_map(|i| self.clip(*i)).find(|c| c.kind == TrackKind::Video)?.clone();
        if self.track_drive == 0 {
            if let Some(b) = under(self, &o, t) {
                return Some(b);
            }
        }
        Some(o)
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
        let reach = self.track_set.reach.clamp(4, 48);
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
                let at = follow_reach(&frames, W, h, start, pw, ph, reach);
                Ok(times.into_iter().zip(at).map(|(s, (x, y, c))| (s, x / W as f32, y / h as f32, c)).collect())
            })();
            let _ = tx.send(res);
        });
        if let Err(e) = started {
            return format!("Couldn't start: {e}");
        }
        self.tracking = Some(TrackJob { clip: target, mode, done, total, base: src.id, then_back: None, rx, cancel });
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
        let msg = match res {
            Err(e) => format!("Couldn't track: {e}"),
            Ok(path) if path.len() < 2 => "Too little of the clip to track".into(),
            Ok(raw) => {
                // The panel shows the path with how sure each step was; the keyframes are eased.
                self.track_path = (job.base, raw.clone());
                let mut path: Vec<(f64, f32, f32)> = raw.iter().map(|p| (p.0, p.1, p.2)).collect();
                path.sort_by(|a, b| a.0.total_cmp(&b.0));
                let set = self.track_set;
                smooth_path(&mut path, &set);
                match job.mode {
                    TrackMode::Mask => self.apply_track(job.clip, &path),
                    TrackMode::Follow { base } => self.apply_follow(job.clip, base, &path),
                    TrackMode::Title { index } => self.apply_title_follow(index, job.clip, &path),
                }
            }
        };
        if let Some(t) = job.then_back {
            let m2 = self.start_subject(t, true);
            return Some(format!("{msg}; {m2}"));
        }
        Some(msg)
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

    /// Smoothing holds jitter under the still zone, eases jumps, and doesn't lag
    /// (it runs both ways): a step ends up centred on the step.
    #[test]
    fn smoothing_holds_jitter_and_eases_jumps() {
        let set = TrackSettings { smooth: 0.8, dead: 0.01, reach: 14 };
        let mut p: Vec<(f64, f32, f32)> = (0..20).map(|i| (i as f64, 0.5 + if i % 2 == 0 { 0.003 } else { -0.003 }, 0.5)).collect();
        smooth_path(&mut p, &set);
        assert!(p.iter().all(|q| (q.1 - p[0].1).abs() < 1e-6), "jitter held still: {:?}", &p[..4]);
        let mut j: Vec<(f64, f32, f32)> = (0..20).map(|i| (i as f64, if i < 10 { 0.2 } else { 0.8 }, 0.5)).collect();
        smooth_path(&mut j, &set);
        assert!(j[9].1 > 0.2 && j[10].1 < 0.8, "eased, not snapped");
        assert!((j[9].1 + j[10].1 - 1.0).abs() < 0.2, "about centred on the step: {} {}", j[9].1, j[10].1);
    }

    /// A title follows a tracked subject: its layer moves by what the subject
    /// moved, from where it was; one undo puts it back.
    #[test]
    fn a_title_follows_the_subject() {
        use crate::app::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        e.titles.push(crate::app::titles::Title { start: 2.0, end: 6.0, design: crate::app::design::builtin_presets()[0].clone() });
        let x0 = e.titles[0].design.layers[0].state(1.0).x;
        let keys_before = e.titles[0].design.layers[0].keys.clone();
        // The subject goes from the middle to 0.2 further right between 3 s and 5 s.
        let path: Vec<(f64, f32, f32)> = (0..=20).map(|i| (3.0 + i as f64 * 0.1, 0.5 + 0.01 * i as f32, 0.5)).collect();
        let msg = e.apply_title_follow(0, v, &path);
        assert!(msg.starts_with("The title follows"), "{msg}");
        // (Title time: the track covers 1..3 s of the title, which starts at 2 s.)
        let l = &e.titles[0].design.layers[0];
        assert!((l.state(1.0).x - x0).abs() < 1e-4, "starts where it was: {} vs {x0}", l.state(1.0).x);
        assert!((l.state(3.0).x - (x0 + 0.2)).abs() < 1e-3, "moved with the subject: {}", l.state(3.0).x);
        assert!((l.state(2.0).x - (x0 + 0.1)).abs() < 1e-3, "in between too");
        e.undo();
        assert_eq!(e.titles[0].design.layers[0].keys, keys_before, "undo puts it back");
    }
}