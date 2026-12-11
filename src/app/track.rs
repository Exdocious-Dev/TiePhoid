//! Tracking: a clip's effect shape (e.g. a blur over a face, a brighter
//! spot) follows what is under it. From the playhead to the clip's end, the
//! patch under the shape's middle is looked for in each next picture (a
//! small luma copy; the best match within reach, the patch's own brightness
//! taken out so light changes don't throw it), and the shape's place is
//! written as the clip's keyframes.

use super::compose::{keyed, XfKey};
use super::editor::{Clip, Editor, TrackKind};
use super::tracker::{Luma, TrackPt, Tracker};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

/// Looks per second of footage (and keyframes), unless set in the panel.
const RATE: f64 = 12.0;
/// How far (pixels of a 320-wide copy) the subject may move between looks.
const REACH: i32 = 14;

/// Extra zoom so subject `(u,v)` (shares of the picture) can sit at the centre
/// of a filled window of width `wv` (share of the frame) without letterboxing.
fn center_fill_zoom(u: f32, v: f32, fit_w: f32, fit_h: f32, wv: f32) -> f32 {
    let mut z = 1.0f32;
    let dx = (0.5 - u).abs();
    let dy = (0.5 - v).abs();
    let edge = 0.02f32;
    if dx < 0.5 - 1e-4 {
        z = z.max(wv / (fit_w * (1.0 - 2.0 * dx)).max(1e-4));
    } else {
        z = z.max(wv / (fit_w * edge).max(1e-4));
    }
    if dy < 0.5 - 1e-4 {
        z = z.max(1.0 / (fit_h * (1.0 - 2.0 * dy)).max(1e-4));
    } else {
        z = z.max(1.0 / (fit_h * edge).max(1e-4));
    }
    z
}

/// Something followed in a clip's picture: a subject (a box) or a point,
/// with its tracked path. Saved with the project.
#[derive(Clone, Debug, PartialEq)]
pub struct Subject {
    pub id: u64,
    /// The clip whose picture it is in.
    pub clip: u64,
    pub name: String,
    pub point: bool,
    /// Where it was picked (centre x, y and size w, h as shares) at source time `t0`.
    pub at: (f32, f32, f32, f32),
    pub t0: f64,
    /// The tracked looks (source time order).
    pub path: Vec<TrackPt>,
}

/// A point's patch (shares of the picture's width / height): a small spot around it.
pub const POINT_SIZE: f32 = 0.025;

impl Subject {
    /// Where it is at source time `s`: on its path (interpolated, with how sure
    /// and how big), else where it was picked.
    pub fn at_time(&self, s: f64) -> (f32, f32, f32, f32) {
        let p = &self.path;
        if p.is_empty() {
            return (self.at.0, self.at.1, 1.0, 1.0);
        }
        let i = p.partition_point(|q| q.t < s);
        if i == 0 || i >= p.len() {
            let q = p[i.min(p.len() - 1)];
            return (q.x, q.y, q.sure, q.size);
        }
        let (a, b) = (p[i - 1], p[i]);
        let k = if b.t > a.t { ((s - a.t) / (b.t - a.t)) as f32 } else { 0.0 };
        (a.x + (b.x - a.x) * k, a.y + (b.y - a.y) * k, a.sure.min(b.sure), a.size + (b.size - a.size) * k)
    }

    /// The box size (shares) for tracking: a point gets a small spot.
    pub fn patch(&self) -> (f32, f32) {
        if self.point { (POINT_SIZE, POINT_SIZE * 16.0 / 9.0) } else { (self.at.2, self.at.3) }
    }

    /// Takes new looks in: they replace the path's looks over their stretch.
    pub fn merge(&mut self, new: &[TrackPt]) {
        if new.is_empty() {
            return;
        }
        let (a, b) = new.iter().fold((f64::MAX, f64::MIN), |(a, b), q| (a.min(q.t), b.max(q.t)));
        self.path.retain(|q| q.t < a - 1e-6 || q.t > b + 1e-6);
        self.path.extend_from_slice(new);
        self.path.sort_by(|p, q| p.t.total_cmp(&q.t));
    }

    /// How far it has turned at source time `s` (degrees; 0 untracked).
    pub fn turn_at(&self, s: f64) -> f32 {
        let p = &self.path;
        if p.is_empty() {
            return 0.0;
        }
        let i = p.partition_point(|q| q.t < s);
        if i == 0 || i >= p.len() {
            return p[i.min(p.len() - 1)].turn;
        }
        let (a, b) = (p[i - 1], p[i]);
        let k = if b.t > a.t { ((s - a.t) / (b.t - a.t)) as f32 } else { 0.0 };
        a.turn + (b.turn - a.turn) * k
    }

    /// The path as text (saved): "t:x:y:sure:size:turn" per look, ";" between.
    pub fn path_text(&self) -> String {
        self.path.iter().map(|q| format!("{:.3}:{:.4}:{:.4}:{:.2}:{:.3}:{:.1}", q.t, q.x, q.y, q.sure, q.size, q.turn)).collect::<Vec<_>>().join(";")
    }

    pub fn set_path_text(&mut self, s: &str) {
        self.path = s
            .split(';')
            .filter_map(|p| {
                let v: Vec<f64> = p.split(':').filter_map(|x| x.parse().ok()).collect();
                (v.len() >= 5).then(|| TrackPt { t: v[0], x: v[1] as f32, y: v[2] as f32, sure: v[3] as f32, size: v[4] as f32, turn: v.get(5).copied().unwrap_or(0.0) as f32 })
            })
            .collect();
        self.path.sort_by(|p, q| p.t.total_cmp(&q.t));
    }
}

/// How a track follows its subject (the Subject / tracking panel).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackSettings {
    /// 0 snaps to every look .. 1 eases a lot (no snapping).
    pub smooth: f32,
    /// Moves smaller than this share of the picture are held still.
    pub dead: f32,
    /// How far (pixels of a 320-wide copy) the subject may move between looks.
    pub reach: i32,
    /// Follow the subject getting bigger or smaller (overlays, shapes and the
    /// zoom keep its size on screen).
    pub size: bool,
    /// Looks a second.
    pub rate: f32,
    /// Follow the subject turning (overlays turn with it).
    pub turn: bool,
}

impl Default for TrackSettings {
    fn default() -> Self {
        TrackSettings { smooth: 0.5, dead: 0.005, reach: REACH, size: false, rate: RATE as f32, turn: false }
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

/// A path's sizes eased (a running average over about half a second).
pub fn smooth_sizes(path: &[TrackPt]) -> Vec<f32> {
    let n = path.len();
    (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(3), (i + 4).min(n));
            path[a..b].iter().map(|q| q.size).sum::<f32>() / (b - a) as f32
        })
        .collect()
}

/// A path's turns eased (a running average over about half a second).
pub fn smooth_turns(path: &[TrackPt]) -> Vec<f32> {
    let n = path.len();
    (0..n)
        .map(|i| {
            let (a, b) = (i.saturating_sub(3), (i + 4).min(n));
            path[a..b].iter().map(|q| q.turn).sum::<f32>() / (b - a) as f32
        })
        .collect()
}

/// What a track moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrackMode {
    /// The clip's own shape (mask).
    Mask,
    /// An overlay clip following something in the clip under it.
    Follow { base: u64 },
    /// Title `index` (in the edit's titles) follows the subject in the clip.
    Title { index: usize },
    /// The clip itself framed around the subject: `kind` 1 a vertical 9:16
    /// crop, 2 a zoom; zoom `z0` at the start of the stretch to `z1` at its end.
    Frame { kind: u8, z0: f32, z1: f32 },
}

/// A track being worked out.
pub struct TrackJob {
    /// The clip that gets the keyframes.
    pub clip: u64,
    pub mode: TrackMode,
    pub done: Arc<AtomicU32>,
    pub total: u32,
    /// The clip whose pictures are followed, and the subject followed.
    pub base: u64,
    pub subject: u64,
    /// The looks so far (the panel draws the path while it runs).
    pub live: Arc<Mutex<Vec<TrackPt>>>,
    /// After a forward track, the same back from where it started (Both ways).
    pub then_back: Option<f64>,
    rx: Receiver<Result<Vec<TrackPt>, String>>,
    cancel: Arc<AtomicBool>,
}

impl Drop for TrackJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

/// What a tracker is sent: a look's time and its picture.
type Look = Result<(f64, Luma), String>;

/// Decodes the pictures at `times` and sends each as it comes. Going back, a
/// stretch at a time is decoded forwards and handed over from its end (each
/// key frame is then decoded from once, not for every half second).
fn track_pictures(path: &std::path::Path, v: &crate::media::StreamInfo, times: &[f64], backwards: bool, stop: &AtomicBool, tx: &std::sync::mpsc::SyncSender<Look>) -> Result<(), String> {
    let mut r = super::export::FrameReader::open(path, v.index, v.codec)?;
    if !backwards {
        for &s in times {
            let Some(f) = r.frame_at(s)? else { break };
            let img = Luma::of(f);
            if stop.load(Ordering::Relaxed) || tx.send(Ok((s, img))).is_err() {
                break;
            }
        }
        return Ok(());
    }
    // As many pictures at once as fit in about 200 MB.
    let one = (v.width.max(1) as usize) * (v.height.max(1) as usize);
    for part in times.chunks((200_000_000 / one).clamp(2, 60)) {
        r.restart();
        let mut held = Vec::with_capacity(part.len());
        for &s in part.iter().rev() {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let Some(f) = r.frame_at(s)? else { break };
            held.push((s, Luma::of(f)));
        }
        while let Some(p) = held.pop() {
            if tx.send(Ok(p)).is_err() {
                return Ok(());
            }
        }
    }
    Ok(())
}

/// The video clip under overlay `o` at `t`: the top one on a track below its own.
fn under(ed: &Editor, o: &Clip, t: f64) -> Option<Clip> {
    ed.clips.iter().filter(|c| c.kind == TrackKind::Video && c.track > o.track && c.start <= t && t < c.end() && c.speed > 0.0 && !c.reverse).min_by_key(|c| c.track).cloned()
}

impl Editor {
    /// The subject the panel works on.
    pub fn active_subject(&self) -> Option<&Subject> {
        self.subjects.iter().find(|s| s.id == self.subject_sel)
    }

    /// Picks something to follow in clip `clip` at its source time `t0`: a box
    /// (centre, size as shares) or a point. The panel's subject, when it is in
    /// this clip, of the same kind and not tracked yet, is moved there; else a
    /// new one is made. Returns its id.
    pub fn pick_subject(&mut self, clip: u64, t0: f64, at: (f32, f32, f32, f32), point: bool) -> u64 {
        if let Some(s) = self.subjects.iter_mut().find(|s| s.id == self.subject_sel && s.clip == clip && s.point == point && s.path.is_empty()) {
            s.at = at;
            s.t0 = t0;
            return s.id;
        }
        self.record_edit(if point { "Add a point to track" } else { "Add a subject to track" });
        let n = self.subjects.iter().filter(|s| s.clip == clip && s.point == point).count() + 1;
        let id = self.new_id();
        self.subjects.push(Subject { id, clip, name: format!("{} {n}", if point { "Point" } else { "Subject" }), point, at, t0, path: Vec::new() });
        self.subject_sel = id;
        id
    }

    /// After a clip is cut in two, the right piece gets its own copies of the
    /// subjects that lived on the left (same paths in source time), so the
    /// panel and follow still see them there. Subjects stay keyed by clip id.
    pub fn carry_subjects_across_split(&mut self, left: u64, right: u64) {
        let copies: Vec<Subject> = self
            .subjects
            .iter()
            .filter(|s| s.clip == left)
            .map(|s| Subject { id: 0, clip: right, ..s.clone() })
            .collect();
        for mut s in copies {
            s.id = self.new_id();
            self.subjects.push(s);
        }
    }

    /// Roadmap S6: after Split / Razor, both pieces keep the full blue social
    /// key list (source times unchanged) — not trimmed to each piece's in/out.
    /// Social export over a cut still eases across keys that sit on the other
    /// side of the cut.
    pub fn keep_social_keys_whole_across_split(&mut self, left: u64, right: u64, whole: &[super::compose::XfKey]) {
        for id in [left, right] {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == id) {
                c.social_keys = whole.to_vec();
            }
        }
    }

    /// Takes the panel's subject away. Undoable.
    pub fn delete_subject(&mut self, id: u64) -> bool {
        if !self.subjects.iter().any(|s| s.id == id) {
            return false;
        }
        self.record_edit("Remove a tracked subject");
        self.subjects.retain(|s| s.id != id);
        if self.subject_sel == id {
            self.subject_sel = self.subjects.last().map_or(0, |s| s.id);
        }
        true
    }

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
        let sid = self.pick_subject(c.id, c.src_at(t), (mask.cx, mask.cy, mask.w * 0.6, mask.h * 0.6), false);
        self.spawn_track(id, TrackMode::Mask, &c, sid, t, backwards)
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
        let sid = self.pick_subject(b.id, b.src_at(t), (u, v, size, size), false);
        self.spawn_track(id, TrackMode::Follow { base: b.id }, &b, sid, t, backwards)
    }

    /// The Subject / tracking panel's start: its subject followed from `t`
    /// (forwards, back, or `both`), driving what the panel's Drives choice says.
    pub fn start_subject_both(&mut self, t: f64) -> String {
        let m = self.start_subject(t, false);
        if let Some(j) = self.tracking.as_mut() {
            j.then_back = Some(t);
        }
        m
    }

    /// A selected video clip that can be an Overlay drive target (above `base`), if any.
    fn overlay_sel(&self, base: u64) -> Option<u64> {
        self.selected.iter().copied().find(|&i| i != base && self.clip(i).is_some_and(|c| c.kind == TrackKind::Video))
    }

    /// What the panel's Drives choice moves with subject `sid` (in clip `base`):
    /// the mode and the clip that gets the keyframes.
    fn drive_target(&self, base: &Clip, t: f64) -> Result<(TrackMode, u64), String> {
        match self.track_drive {
            1 => {
                if super::compose::keyed_fx(base, t).mask.is_none() {
                    return Err("Put a shape on the clip first (Inspector > mask, e.g. with a blur), then track it".into());
                }
                Ok((TrackMode::Mask, base.id))
            }
            2 => Ok((TrackMode::Frame { kind: 1, z0: self.track_zoom, z1: self.track_zoom_end }, base.id)),
            4 => Ok((TrackMode::Frame { kind: 2, z0: self.track_zoom, z1: self.track_zoom_end }, base.id)),
            3 => {
                let index = self.titles.iter().position(|ti| t >= ti.start && t < ti.end).ok_or("Put the playhead on the title that should follow")?;
                Ok((TrackMode::Title { index }, base.id))
            }
            _ => match self.overlay_sel(base.id) {
                Some(o) => Ok((TrackMode::Follow { base: base.id }, o)),
                None => Err(
                    "Overlay needs a sticker, logo or picture clip selected on a track above this video. To lock onto someone in the video itself, pick Vertical or Zoom under Drives"
                        .into(),
                ),
            },
        }
    }

    pub fn start_subject(&mut self, t: f64, backwards: bool) -> String {
        let Some(b) = self.subject_base(t) else {
            return "Select the video clip on the timeline (the one with the person or object to follow)".into();
        };
        if b.speed <= 0.0 || b.reverse {
            return "Tracking works on clips playing forwards".into();
        }
        // Reframe for vertical without a subject: the automatic reframe.
        let sid = match self.active_subject().filter(|s| s.clip == b.id) {
            Some(s) => s.id,
            None if self.track_drive == 2 => return self.start_reframe(b.id),
            None => return "Drag a box around the subject (or click a point) on the tracking preview first".into(),
        };
        let t = if t >= b.start && t < b.end() { t } else { b.start };
        let (mode, target) = match self.drive_target(&b, t) {
            Ok(v) => v,
            Err(e) => return e,
        };
        self.spawn_track(target, mode, &b, sid, t, backwards)
    }

    /// Applies the panel's subject's path again (without tracking) to what
    /// Drives says: e.g. a second overlay pinned to the same point.
    pub fn apply_subject(&mut self, t: f64) -> String {
        let Some(b) = self.subject_base(t) else { return "Select a clip first".into() };
        let Some(s) = self.active_subject().filter(|s| s.clip == b.id && s.path.len() >= 2).cloned() else { return "Track the subject first (its path is what gets applied)".into() };
        match self.drive_target(&b, t) {
            Ok((mode, target)) => self.apply_mode(mode, target, &s.path),
            Err(e) => e,
        }
    }

    /// A title follows a tracked subject (source time, x, y as shares of clip
    /// `base`'s picture): each of its layers keeps its offset from the subject
    /// at the first tracked moment; their keyframes in the tracked stretch are
    /// replaced (one undo step). `turns` (degrees) turn each layer with the
    /// subject when Follow its turn is on.
    pub fn apply_title_follow(&mut self, index: usize, base: u64, path: &[(f64, f32, f32)], turns: &[f32]) -> String {
        let Some(b) = self.clip(base).cloned() else { return "The subject's clip is gone".into() };
        let Some(title) = self.titles.get(index).cloned() else { return "The title is gone".into() };
        // The subject on the frame, at title time.
        let pts: Vec<(f64, f32, f32, f32)> = path
            .iter()
            .enumerate()
            .map(|(k, &(s, u, v))| {
                let t = b.t_at(s);
                let x = keyed(&b, t);
                (t - title.start, 0.5 + x.x + (u - 0.5) * x.scale, 0.5 + x.y + (v - 0.5) * x.scale, turns.get(k).copied().unwrap_or(0.0))
            })
            .filter(|p| p.0 >= 0.0 && p.0 <= title.end - title.start)
            .collect();
        if pts.len() < 2 {
            return "The track and the title don't overlap in time".into();
        }
        self.record_edit("Title follows the subject");
        let (t0, t1) = (pts[0].0.min(pts[pts.len() - 1].0), pts[0].0.max(pts[pts.len() - 1].0));
        let first = pts.iter().min_by(|a, c| a.0.total_cmp(&c.0)).copied().unwrap_or(pts[0]);
        let turn0 = first.3;
        let ti = &mut self.titles[index];
        for layer in &mut ti.design.layers {
            let s0 = layer.state(first.0);
            let (ox, oy) = (s0.x - first.1, s0.y - first.2);
            let states: Vec<_> = pts.iter().map(|p| (p.0, layer.state(p.0), p.1, p.2, p.3)).collect();
            layer.keys.retain(|k| k.t < t0 - 1e-6 || k.t > t1 + 1e-6);
            for (tt, st, x, y, turn) in states {
                // Keep the layer's own rotation at each moment; add the subject's turn on top.
                layer.keys.push(super::design::Key { t: tt, x: x + ox, y: y + oy, rot: st.rot + (turn - turn0), ..st });
            }
            layer.keys.sort_by(|a, c| a.t.total_cmp(&c.t));
        }
        format!("The title follows the subject over {:.1} s ({} keyframes per layer)", t1 - t0, pts.len())
    }

    /// The clip whose picture the panel shows and tracks: when Drives is Overlay
    /// and the selection is a clip above another video, the picture below;
    /// otherwise the selected video itself.
    pub fn subject_base(&self, t: f64) -> Option<Clip> {
        let o = self.selected.iter().filter_map(|i| self.clip(*i)).find(|c| c.kind == TrackKind::Video)?.clone();
        if self.track_drive == 0 {
            if let Some(b) = under(self, &o, t) {
                return Some(b);
            }
        }
        Some(o)
    }

    /// Follows subject `sid` in clip `src`'s pictures from `t` to its end (or
    /// back to its start), from where the subject is at `t` (on its path, else
    /// where it was picked); the result drives `mode` on clip `target`.
    fn spawn_track(&mut self, target: u64, mode: TrackMode, src: &Clip, sid: u64, t: f64, backwards: bool) -> String {
        if self.tracking.is_some() {
            return "Something is already being tracked".into();
        }
        let Some(sub) = self.subjects.iter().find(|s| s.id == sid).cloned() else { return String::new() };
        let Some(m) = self.media_item(src.media) else { return String::new() };
        let Some(v) = m.info.video().cloned() else { return "That clip has no picture".into() };
        let s0 = src.src_at(t);
        let (from, to) = if backwards { (src.in_point, s0) } else { (s0, src.src_end()) };
        let rate = self.track_set.rate.clamp(4.0, 60.0) as f64;
        if to - from < 2.0 / rate {
            return if backwards { "The playhead is at the clip's start: nothing to track back to".into() } else { "Too little of the clip left to track".into() };
        }
        // Where it starts: on its path at the playhead if it was tracked there, else as picked.
        let (x, y, _, size) = if sub.path.is_empty() { (sub.at.0, sub.at.1, 1.0, 1.0) } else { sub.at_time(s0) };
        let turn0 = sub.turn_at(s0);
        let (pw, ph) = sub.patch();
        let (pw, ph) = (pw * size, ph * size);
        let path = m.info.path.clone();
        let (reach, follow_size, follow_turn) = (self.track_set.reach.clamp(4, 48), self.track_set.size, self.track_set.turn);
        let total = ((to - from) * rate).ceil().max(1.0) as u32;
        let done = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let live = Arc::new(Mutex::new(Vec::new()));
        let (tx, rx) = channel();
        let (d, cc, lv) = (done.clone(), cancel.clone(), live.clone());
        let started = std::thread::Builder::new().name("tiephoid-track".into()).spawn(move || {
            let res = (|| {
                // The looks' times, in the order they are followed.
                let mut times = Vec::new();
                let mut s = from;
                while s < to + 1e-6 {
                    times.push(s);
                    s += 1.0 / rate;
                }
                if backwards {
                    times.reverse();
                }
                let mut tracker: Option<Tracker> = None;
                let mut out = Vec::with_capacity(times.len());
                // Decoding goes on while the pictures already there are followed.
                let (ptx, prx) = std::sync::mpsc::sync_channel::<Look>(4);
                let stop = cc.clone();
                let pics = std::thread::Builder::new().name("tiephoid-track-pics".into()).spawn(move || {
                    if let Err(e) = track_pictures(&path, &v, &times, backwards, &stop, &ptx) {
                        let _ = ptx.send(Err(e));
                    }
                });
                pics.map_err(|e| e.to_string())?;
                for got in prx {
                    if cc.load(Ordering::Relaxed) {
                        return Err("stopped".to_string());
                    }
                    let (s, img) = got?;
                    let p = match tracker.as_mut() {
                        Some(tr) => tr.step(&img, s),
                        None => {
                            let tr = Tracker::new(&img, (x, y), (pw, ph), reach, follow_size, follow_turn);
                            let p = tr.first(s);
                            tracker = Some(tr);
                            p
                        }
                    };
                    // (Size and turn relative to the subject as picked.)
                    let p = TrackPt { size: p.size * size, turn: p.turn + turn0, ..p };
                    out.push(p);
                    if let Ok(mut l) = lv.lock() {
                        l.push(p);
                    }
                    d.fetch_add(1, Ordering::Relaxed);
                }
                Ok(out)
            })();
            let _ = tx.send(res);
        });
        if let Err(e) = started {
            return format!("Couldn't start: {e}");
        }
        self.tracking = Some(TrackJob { clip: target, mode, done, total, base: src.id, subject: sid, live, then_back: None, rx, cancel });
        let what = if sub.point { "the point" } else { "the subject" };
        if backwards { format!("Following {what} from the playhead back...") } else { format!("Following {what} from the playhead on...") }
    }

    /// A finished track: the looks go into the subject's path, and its whole
    /// path drives the clip (one undo step).
    pub fn poll_track(&mut self) -> Option<String> {
        let res = self.tracking.as_ref()?.rx.try_recv().ok()?;
        let job = self.tracking.take()?;
        let msg = match res {
            Err(e) => format!("Couldn't track: {e}"),
            Ok(new) => self.finish_track(&job, new),
        };
        if let Some(t) = job.then_back {
            let m2 = self.start_subject(t, true);
            return Some(format!("{msg}; {m2}"));
        }
        Some(msg)
    }

    /// A track's looks into the subject's path; the whole path drives the clip.
    fn finish_track(&mut self, job: &TrackJob, new: Vec<TrackPt>) -> String {
        if new.len() < 2 {
            return "Too little of the clip to track".into();
        }
        let lost = new.iter().filter(|q| q.sure < super::tracker::LOST).count();
        let full = match self.subjects.iter_mut().find(|s| s.id == job.subject) {
            Some(s) => {
                s.merge(&new);
                s.path.clone()
            }
            None => new,
        };
        let m = self.apply_mode(job.mode, job.clip, &full);
        if lost > 0 { format!("{m} ({lost} looks unsure: shown red on the strip; fix them by dragging the subject there)") } else { m }
    }

    /// Stops the running track; what it followed so far is kept.
    pub fn stop_track(&mut self) -> String {
        let Some(job) = self.tracking.take() else { return String::new() };
        let new = job.live.lock().map(|l| l.clone()).unwrap_or_default();
        if new.len() < 2 {
            return "Tracking stopped".into();
        }
        format!("Stopped. {}", self.finish_track(&job, new))
    }

    /// Moves subject `id` to (x, y) at source time `s`: the path's looks
    /// near `s` shift with it (fully at `s`, fading out over half a second each
    /// side) and count as sure; with no path, where it was picked moves. Call
    /// `record_edit` first (the panel does, once per drag).
    pub fn correct_subject(&mut self, id: u64, s: f64, x: f32, y: f32) {
        let Some(sub) = self.subjects.iter_mut().find(|q| q.id == id) else { return };
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        if sub.path.is_empty() {
            sub.at.0 = x;
            sub.at.1 = y;
            sub.t0 = s;
            return;
        }
        let (cx, cy, _, _) = sub.at_time(s);
        let (dx, dy) = (x - cx, y - cy);
        const SPAN: f64 = 0.5;
        for q in sub.path.iter_mut() {
            let d = (q.t - s).abs();
            if d < SPAN {
                let k = (0.5 + 0.5 * (std::f64::consts::PI * d / SPAN).cos()) as f32;
                q.x = (q.x + dx * k).clamp(0.0, 1.0);
                q.y = (q.y + dy * k).clamp(0.0, 1.0);
                if k > 0.5 {
                    q.sure = q.sure.max(1.0);
                }
            }
        }
    }

    /// Several subjects: what Drives says follows the panel's subject from the
    /// playhead on (what came before keeps following the one before), eased
    /// over `ease` seconds from where it was. One undo step.
    pub fn switch_subject(&mut self, t: f64, ease: f64) -> String {
        let Some(b) = self.subject_base(t) else { return "Select a clip first".into() };
        let Some(sub) = self.active_subject().filter(|s| s.clip == b.id && s.path.len() >= 2).cloned() else { return "Track the subject to switch to first".into() };
        let (mode, target) = match self.drive_target(&b, t) {
            Ok(v) => v,
            Err(e) => return e,
        };
        if matches!(mode, TrackMode::Title { .. }) {
            return "Switching works for overlays, shapes, the vertical crop and the zoom".into();
        }
        let s0 = b.src_at(t);
        let from: Vec<TrackPt> = sub.path.iter().copied().filter(|q| q.t >= s0 - 1e-6).collect();
        if from.len() < 2 {
            return "The subject's path doesn't go on past the playhead".into();
        }
        let Some(before) = self.clip(target).cloned() else { return String::new() };
        let social = matches!(mode, TrackMode::Frame { .. });
        let was = if social {
            super::compose::with_social_keys(true, || keyed(&before, t))
        } else {
            keyed(&before, t)
        };
        let msg = self.apply_mode(mode, target, &from);
        // Eased in from where it was (a whip from one subject to the next).
        if let Some(i) = self.clips.iter().position(|c| c.id == target) {
            let c = self.clips[i].clone();
            let keys = if social { &mut self.clips[i].social_keys } else { &mut self.clips[i].keys };
            for key in keys.iter_mut() {
                let d = c.t_at(key.src) - t;
                if (0.0..ease).contains(&d) {
                    let k = (d / ease) as f32;
                    let k = k * k * (3.0 - 2.0 * k);
                    key.x = was.x + (key.x - was.x) * k;
                    key.y = was.y + (key.y - was.y) * k;
                    key.scale = was.scale + (key.scale - was.scale) * k;
                    if let (Some(m), Some(w)) = (key.mask.as_mut(), was.mask) {
                        m.cx = w.cx + (m.cx - w.cx) * k;
                        m.cy = w.cy + (m.cy - w.cy) * k;
                    }
                }
            }
        }
        format!("Switched to {} from the playhead: {msg}", sub.name)
    }

    /// Writes a path (eased by the panel's settings) as what `mode` moves on clip `target`.
    pub fn apply_mode(&mut self, mode: TrackMode, target: u64, raw: &[TrackPt]) -> String {
        let mut path: Vec<(f64, f32, f32)> = raw.iter().map(|q| (q.t, q.x, q.y)).collect();
        let set = self.track_set;
        smooth_path(&mut path, &set);
        let sizes = if set.size { smooth_sizes(raw) } else { vec![1.0; raw.len()] };
        let turns = if set.turn { smooth_turns(raw) } else { vec![0.0; raw.len()] };
        match mode {
            TrackMode::Mask => self.apply_track_sized(target, &path, &sizes, &turns),
            TrackMode::Follow { base } => self.apply_follow_sized(target, base, &path, &sizes, &turns),
            TrackMode::Title { index } => self.apply_title_follow(index, target, &path, &turns),
            TrackMode::Frame { kind, z0, z1 } => self.apply_frame(target, &path, &sizes, kind, z0, z1),
        }
    }

    /// Clears Vertical / Zoom tracking (blue social keys) on the clip. The
    /// clip stays; orange keys and subjects are untouched. One undo step.
    pub fn clear_social_keys(&mut self, id: u64) -> String {
        let Some(i) = self.clips.iter().position(|c| c.id == id) else { return "That clip is gone".into() };
        let n = self.clips[i].social_keys.len();
        if n == 0 {
            return "That clip has no social (blue) keyframes".into();
        }
        self.record_edit("Remove vertical / zoom tracking");
        self.clips[i].social_keys.clear();
        format!("Removed {n} social (blue) keyframe{}; the clip stays — Ctrl+Z brings them back", if n == 1 { "" } else { "s" })
    }

    /// The clip framed around the subject (source time, x, y as shares of its
    /// picture): `kind` 1 a vertical 9:16 crop, 2 a zoom in the sequence's own
    /// shape. Writes **social (blue)** keys only — normal export ignores them;
    /// exporting a shot compounds orange + blue. The subject is always centred;
    /// when it sits near the edge the zoom grows so the frame stays filled
    /// (no letterbox bars). One undo step.
    pub fn apply_frame(&mut self, id: u64, path: &[(f64, f32, f32)], sizes: &[f32], kind: u8, z0: f32, z1: f32) -> String {
        let Some(i) = self.clips.iter().position(|c| c.id == id) else { return "The clip went while it was being tracked".into() };
        let c = self.clips[i].clone();
        let Some(v) = self.media_item(c.media).and_then(|m| m.info.video()).cloned() else { return "That clip has no picture".into() };
        // When a shot is the tracking source, only keys inside that span.
        let owned: Vec<(f64, f32, f32)>;
        let path: &[(f64, f32, f32)] = if let Some(sh) = self.shot_sel.and_then(|sid| self.shots.iter().find(|s| s.id == sid)).cloned() {
            owned = path
                .iter()
                .copied()
                .filter(|&(s, _, _)| {
                    let t = c.t_at(s);
                    t >= sh.start - 1e-6 && t <= sh.end + 1e-6
                })
                .collect();
            &owned
        } else {
            path
        };
        if path.len() < 2 {
            return "Too little of a path to frame by".into();
        }
        let seq = self.width as f32 / self.height.max(1) as f32;
        let ca = v.width as f32 / v.height.max(1) as f32;
        // Vertical: always a 9:16 window (crop; never preserve a wide frame with bars).
        let view = if kind == 1 { super::reframe::VERTICAL.min(seq) } else { seq };
        let (fit_scale, fit_w, _) = super::reframe::framing(ca, seq, view);
        let fit_h = fit_w * seq / ca;
        let (a, b) = (path[0].0.min(path[path.len() - 1].0), path[0].0.max(path[path.len() - 1].0));
        let mut keys: Vec<XfKey> = c.social_keys.iter().filter(|k| k.src < a - 1e-6 || k.src > b + 1e-6).cloned().collect();
        let fx = c.vfx.clone();
        let span = (b - a).max(1e-6);
        let wv = view / seq;
        for (k, &(s, u, vv)) in path.iter().enumerate() {
            let tl = c.t_at(s);
            let mut x = keyed(&c, tl);
            let z_want = ((z0 + (z1 - z0) * ((s - a) / span) as f32) / sizes.get(k).copied().unwrap_or(1.0).max(0.2)).max(1.0);
            // Zoom up until the subject can sit dead-centre with the window still filled.
            let z = z_want.max(center_fill_zoom(u, vv, fit_w, fit_h, wv)).min(16.0);
            let (w, h) = (fit_w * z, fit_h * z);
            x.scale = fit_scale * z;
            x.crop = [0.0; 4];
            x.x = (0.5 - u) * w;
            x.y = (0.5 - vv) * h;
            // Safety: if still short of coverage (extreme edge), clamp without bars.
            let (rx, ry) = (((w - wv) / 2.0).max(0.0), ((h - 1.0) / 2.0).max(0.0));
            x.x = x.x.clamp(-rx, rx);
            x.y = x.y.clamp(-ry, ry);
            keys.push(XfKey::of(s, &x, &fx));
        }
        keys.sort_by(|p, q| p.src.total_cmp(&q.src));
        let n = path.len();
        self.record_edit(if kind == 1 { "Vertical crop follows the subject (social)" } else { "Zoom follows the subject (social)" });
        self.clips[i].social_keys = keys;
        format!(
            "{} follows the subject over {:.1} s: {n} social (blue) keyframes — export a shot / social area to use them; normal export ignores them; one undo takes them back",
            if kind == 1 { "The vertical crop" } else { "The zoom" },
            b - a
        )
    }

    /// `apply_track` with the shape growing and shrinking with the subject,
    /// and a path mask's points turning with it (`turns`: degrees).
    pub fn apply_track_sized(&mut self, id: u64, path: &[(f64, f32, f32)], sizes: &[f32], turns: &[f32]) -> String {
        let msg = self.apply_track(id, path);
        let size_on = !sizes.iter().all(|s| (s - 1.0).abs() < 1e-3);
        let turn_on = !turns.iter().all(|a| a.abs() < 1e-3);
        if !size_on && !turn_on {
            return msg;
        }
        let t0 = turns.first().copied().unwrap_or(0.0);
        if let Some(i) = self.clips.iter().position(|c| c.id == id) {
            let (a, b) = (path[0].0.min(path[path.len() - 1].0), path[0].0.max(path[path.len() - 1].0));
            let keys = &mut self.clips[i].keys;
            for (k, key) in keys.iter_mut().filter(|key| key.src >= a - 1e-6 && key.src <= b + 1e-6).enumerate() {
                let s = sizes.get(k).copied().unwrap_or(1.0);
                let deg = turns.get(k).copied().unwrap_or(t0) - t0;
                if let Some(m) = key.mask.as_mut() {
                    if size_on {
                        m.w *= s;
                        m.h *= s;
                    }
                    // Path masks: turn the points about the centre. Box / ellipse
                    // masks stay upright (no rot field on Mask; GPU packs 30 floats).
                    if turn_on && m.n >= 3 && deg.abs() > 1e-3 {
                        let (cx, cy) = (m.cx, m.cy);
                        let r = deg.to_radians();
                        let (sn, cs) = r.sin_cos();
                        for p in m.pts.iter_mut().take(m.n as usize) {
                            let (dx, dy) = (p.0 - cx, p.1 - cy);
                            *p = (cx + dx * cs - dy * sn, cy + dx * sn + dy * cs);
                        }
                    }
                }
            }
        }
        msg
    }

    /// `apply_follow` with the overlay growing and shrinking with the
    /// subject and turning with it (`turns`: degrees since the start of the stretch).
    pub fn apply_follow_sized(&mut self, id: u64, base: u64, path: &[(f64, f32, f32)], sizes: &[f32], turns: &[f32]) -> String {
        let before: Option<Clip> = self.clip(id).cloned();
        let msg = self.apply_follow(id, base, path);
        if sizes.iter().all(|s| (s - 1.0).abs() < 1e-3) && turns.iter().all(|a| a.abs() < 1e-3) {
            return msg;
        }
        let t0 = turns.first().copied().unwrap_or(0.0);
        let (Some(o), Some(b)) = (before, self.clip(base).cloned()) else { return msg };
        if let Some(i) = self.clips.iter().position(|c| c.id == id) {
            for (k, &(s, _, _)) in path.iter().enumerate() {
                let src = o.src_at(b.t_at(s));
                if let Some(key) = self.clips[i].keys.iter_mut().find(|key| (key.src - src).abs() < 1e-6) {
                    key.scale *= sizes.get(k).copied().unwrap_or(1.0);
                    key.rot += turns.get(k).copied().unwrap_or(t0) - t0;
                }
            }
        }
        msg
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
    use super::super::compose::Transform;

    fn subject_clip(e: &mut Editor) -> Clip {
        use super::super::editor::tests_support;
        let a = tests_support::add(e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone()
    }

    fn pts(path: &[(f64, f32, f32)]) -> Vec<TrackPt> {
        path.iter().map(|&(t, x, y)| TrackPt { t, x, y, sure: 1.0, size: 1.0, turn: 0.0 }).collect()
    }

    /// The zoom keeps the subject in the middle, pushing in from start to end
    /// zoom; keys go on the social (blue) lane; undo takes them back.
    #[test]
    fn the_zoom_follows_and_pushes_in() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let path: Vec<(f64, f32, f32)> = (0..13).map(|k| (1.0 + k as f64 / 12.0, 0.4, 0.45)).collect();
        let msg = e.apply_frame(c.id, &path, &[1.0; 13], 2, 2.0, 3.0);
        assert!(msg.contains("13 social"), "{msg}");
        assert!(e.clip(c.id).unwrap().keys.is_empty(), "orange lane untouched");
        let k = &e.clip(c.id).unwrap().social_keys;
        assert_eq!(k.len(), 13);
        let (f, l) = (&k[0], &k[12]);
        assert!(l.scale / f.scale > 1.45 && l.scale / f.scale < 1.55, "{} {}", f.scale, l.scale);
        let fit = f.scale / 2.0;
        assert!((f.x - (0.5 - 0.4) * 2.0 * fit).abs() < 0.02 && (f.y - 0.05 * 2.0 * fit).abs() < 0.02, "{} {}", f.x, f.y);
        // Near the edge: zoom grows so the subject stays centred and the frame stays filled.
        let edge: Vec<(f64, f32, f32)> = (0..3).map(|k| (1.0 + k as f64, 0.99, 0.5)).collect();
        e.apply_frame(c.id, &edge, &[1.0; 3], 2, 2.0, 2.0);
        let k = &e.clip(c.id).unwrap().social_keys;
        assert!(k.iter().all(|q| q.x.abs() <= (q.scale - 1.0) / 2.0 + 0.01), "{:?}", k.iter().map(|q| q.x).collect::<Vec<_>>());
        assert!(k.iter().all(|q| q.scale >= 2.0 - 1e-3), "edge subject zooms in enough to centre");
        e.undo();
        e.undo();
        assert!(e.clip(c.id).unwrap().social_keys.is_empty());
        assert!(e.clip(c.id).unwrap().keys.is_empty());
    }

    /// Clear framing keys removes blue keys and leaves the clip; undo restores.
    #[test]
    fn clear_social_keys_keeps_the_clip() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let path: Vec<(f64, f32, f32)> = (0..5).map(|k| (1.0 + k as f64, 0.4, 0.5)).collect();
        e.apply_frame(c.id, &path, &[1.0; 5], 1, 1.0, 1.0);
        assert!(!e.clip(c.id).unwrap().social_keys.is_empty());
        let msg = e.clear_social_keys(c.id);
        assert!(msg.contains("Removed"), "{msg}");
        assert!(e.clip(c.id).is_some(), "clip stays");
        assert!(e.clip(c.id).unwrap().social_keys.is_empty());
        e.undo();
        assert_eq!(e.clip(c.id).unwrap().social_keys.len(), 5);
    }

    #[test]
    fn social_keys_ignored_unless_compose_social() {
        use super::super::compose::{keyed, with_social_keys};
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let path: Vec<(f64, f32, f32)> = (0..3).map(|k| (1.0 + k as f64, 0.3, 0.5)).collect();
        e.apply_frame(c.id, &path, &[1.0; 3], 2, 2.0, 2.0);
        let clip = e.clip(c.id).unwrap().clone();
        let normal = keyed(&clip, 2.0);
        assert!((normal.x).abs() < 0.02 && (normal.scale - 1.0).abs() < 0.05, "normal ignores blue: {:?}", normal);
        let social = with_social_keys(true, || keyed(&clip, 2.0));
        assert!(social.scale > 1.5 && social.x.abs() > 0.1, "social uses blue: {:?}", social);
    }

    /// Picking, correcting and removing subjects; undo brings a removed one back.
    #[test]
    fn subjects_are_picked_corrected_and_removed() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let a = e.pick_subject(c.id, 1.0, (0.3, 0.3, 0.1, 0.1), false);
        // Picking again before tracking moves it, it doesn't add one.
        assert_eq!(e.pick_subject(c.id, 1.0, (0.35, 0.3, 0.1, 0.1), false), a);
        let p = e.pick_subject(c.id, 1.0, (0.7, 0.6, 0.0, 0.0), true);
        assert_ne!(p, a);
        assert_eq!(e.subjects.len(), 2);
        assert!(e.subjects[1].name.starts_with("Point"));
        // A path, then a correction at 2 s: shifted fully there, not at all a second away.
        e.subjects[0].path = pts(&(0..37).map(|k| (1.0 + k as f64 / 12.0, 0.3, 0.3)).collect::<Vec<_>>());
        e.correct_subject(a, 2.0, 0.4, 0.3);
        let q = &e.subjects[0];
        assert!((q.at_time(2.0).0 - 0.4).abs() < 1e-3);
        assert!((q.at_time(1.0).0 - 0.3).abs() < 1e-3 && (q.at_time(3.0).0 - 0.3).abs() < 1e-3);
        // Saved and read back.
        let mut r = Subject { path: Vec::new(), ..q.clone() };
        r.set_path_text(&q.path_text());
        assert_eq!(r.path.len(), q.path.len());
        assert!((r.at_time(2.0).0 - 0.4).abs() < 1e-3);
        assert!(e.delete_subject(a));
        assert_eq!(e.subjects.len(), 1);
        e.undo();
        assert_eq!(e.subjects.len(), 2);
    }

    /// A razor / split gives the right piece its own copies of the subjects.
    #[test]
    fn subjects_carry_across_a_razor() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let sid = e.pick_subject(c.id, 1.0, (0.4, 0.5, 0.1, 0.1), false);
        e.subjects.iter_mut().find(|q| q.id == sid).unwrap().path = pts(&(0..24).map(|k| (k as f64 / 12.0, 0.4, 0.5)).collect::<Vec<_>>());
        assert!(e.razor_at(c.id, 2.0));
        let left = c.id;
        let rights: Vec<u64> = e.clips.iter().filter(|q| q.id != left).map(|q| q.id).collect();
        assert!(e.subjects.iter().any(|q| q.clip == left && q.path.len() >= 2));
        assert!(
            e.subjects.iter().any(|q| rights.contains(&q.clip) && q.path.len() >= 2),
            "right piece sees subjects: subjects on {:?} rights {:?}",
            e.subjects.iter().map(|q| q.clip).collect::<Vec<_>>(),
            rights
        );
    }

    /// S6: blue social keys spanning both sides of a cut stay whole on each piece
    /// (Razor), not trimmed to that piece's in/out.
    #[test]
    fn social_keys_stay_whole_across_a_razor() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let xf = e.clip(c.id).unwrap().xf;
        let fx = e.clip(c.id).unwrap().vfx.clone();
        // Keys at source 0.5 (left of cut) and 3.5 (right of cut).
        let whole = vec![
            XfKey::of(0.5, &Transform { scale: 1.5, ..xf }, &fx),
            XfKey::of(3.5, &Transform { scale: 2.5, ..xf }, &fx),
        ];
        e.clips.iter_mut().find(|q| q.id == c.id).unwrap().social_keys = whole.clone();
        assert!(e.razor_at(c.id, 2.0));
        let left = e.clip(c.id).unwrap();
        let right = e.clips.iter().find(|q| q.kind == TrackKind::Video && q.id != c.id).expect("right piece");
        assert!(left.src_end() <= 2.0 + 1e-6, "left ends at the cut in source");
        assert!(right.in_point >= 2.0 - 1e-6, "right starts at the cut in source");
        assert_eq!(left.social_keys.len(), 2, "left keeps both blue keys");
        assert_eq!(right.social_keys.len(), 2, "right keeps both blue keys");
        assert!((left.social_keys[0].src - 0.5).abs() < 1e-9 && (left.social_keys[1].src - 3.5).abs() < 1e-9);
        assert!((right.social_keys[0].src - 0.5).abs() < 1e-9 && (right.social_keys[1].src - 3.5).abs() < 1e-9);
        assert!((left.social_keys[0].scale - 1.5).abs() < 1e-6 && (right.social_keys[1].scale - 2.5).abs() < 1e-6);
    }

    /// S6: same whole-copy rule for Split (S / split_all), not only the Razor tool.
    #[test]
    fn social_keys_stay_whole_across_split_all() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        let xf = e.clip(c.id).unwrap().xf;
        let fx = e.clip(c.id).unwrap().vfx.clone();
        let whole = vec![
            XfKey::of(0.5, &Transform { scale: 1.2, ..xf }, &fx),
            XfKey::of(1.5, &Transform { scale: 1.8, ..xf }, &fx),
            XfKey::of(3.5, &Transform { scale: 2.4, ..xf }, &fx),
        ];
        e.clips.iter_mut().find(|q| q.id == c.id).unwrap().social_keys = whole.clone();
        assert!(e.split_all(2.0, None));
        let left = e.clip(c.id).unwrap();
        let right = e.clips.iter().find(|q| q.kind == TrackKind::Video && q.id != c.id).expect("right piece");
        assert_eq!(left.social_keys.len(), 3);
        assert_eq!(right.social_keys.len(), 3);
        let srcs = |c: &Clip| c.social_keys.iter().map(|k| (k.src * 100.0).round() as i64).collect::<Vec<_>>();
        assert_eq!(srcs(left), vec![50, 150, 350]);
        assert_eq!(srcs(right), vec![50, 150, 350]);
    }

    /// Overlay with only the subject video selected: clear error, Drives unchanged
    /// (no silent switch to Vertical). Default Drives is Vertical for the common case.
    #[test]
    fn overlay_without_a_sticker_explains_and_does_not_switch() {
        let mut e = Editor::default();
        assert_eq!(e.track_drive, 2, "default Drives is Vertical");
        let c = subject_clip(&mut e);
        e.selected = vec![c.id];
        e.track_drive = 0;
        let a = e.pick_subject(c.id, 0.0, (0.4, 0.5, 0.1, 0.1), false);
        e.subjects.iter_mut().find(|q| q.id == a).unwrap().path = pts(&(0..24).map(|k| (k as f64 / 12.0, 0.4, 0.5)).collect::<Vec<_>>());
        let msg = e.apply_subject(0.0);
        assert!(msg.contains("Overlay needs"), "{msg}");
        assert!(msg.contains("Vertical") || msg.contains("Zoom"), "{msg}");
        assert_eq!(e.track_drive, 0, "Drives stays Overlay — no silent switch");
        assert!(e.clip(c.id).unwrap().keys.is_empty());
    }

    /// Switching: the zoom follows the second subject from the playhead on,
    /// eased from where it was; before it keeps following the first.
    #[test]
    fn the_framing_switches_subjects() {
        let mut e = Editor::default();
        let c = subject_clip(&mut e);
        e.selected = vec![c.id];
        e.track_drive = 4;
        (e.track_zoom, e.track_zoom_end) = (2.0, 2.0);
        let a = e.pick_subject(c.id, 0.0, (0.3, 0.5, 0.1, 0.1), false);
        e.subjects.iter_mut().find(|q| q.id == a).unwrap().path = pts(&(0..60).map(|k| (k as f64 / 12.0, 0.3, 0.5)).collect::<Vec<_>>());
        assert!(e.apply_subject(0.0).contains("keyframes"));
        e.subject_sel = 0;
        let b = e.pick_subject(c.id, 0.0, (0.7, 0.5, 0.1, 0.1), false);
        e.subjects.iter_mut().find(|q| q.id == b).unwrap().path = pts(&(0..60).map(|k| (k as f64 / 12.0, 0.7, 0.5)).collect::<Vec<_>>());
        let msg = e.switch_subject(2.0, 0.5);
        assert!(msg.starts_with("Switched"), "{msg}");
        let cl = e.clip(c.id).unwrap().clone();
        let at = |t: f64| super::super::compose::with_social_keys(true, || keyed(&cl, t)).x;
        assert!(at(1.0) > 0.05, "before: the first subject (left of centre: the picture moves right) {}", at(1.0));
        assert!(at(3.0) < -0.05, "after: the second {}", at(3.0));
        assert!(at(2.0) > at(2.25) && at(2.25) > at(2.6), "eased: {} {} {}", at(2.0), at(2.25), at(2.6));
    }

    /// TIEPHOID_TRACK_FILE=<mp4>: a real file tracked through the decoder
    /// thread (our own decoder, never the GPU). Made with ffmpeg: a 60 px
    /// mandelbrot over testsrc2 (640 x 360), at x = 80 + 90 t, y = 100 + 25 t.
    #[test]
    fn a_real_file_is_tracked() {
        let Ok(p) = std::env::var("TIEPHOID_TRACK_FILE") else { return };
        crate::platform::hwdec::set_enabled(false);
        let mut e = Editor::default();
        let info = crate::media::probe(std::path::Path::new(&p)).unwrap();
        let n = info.streams.len();
        let m = e.add_media(info, vec![true; n]);
        e.insert_media(m, 0.0, None);
        let c = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        e.selected = vec![c.id];
        e.track_drive = 4;
        e.pick_subject(c.id, 0.0, (110.0 / 640.0, 130.0 / 360.0, 60.0 / 640.0, 60.0 / 360.0), false);
        let t0 = std::time::Instant::now();
        let msg = e.start_subject(0.0, false);
        assert!(msg.starts_with("Following"), "{msg}");
        let done = loop {
            if let Some(m) = e.poll_track() {
                break m;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        let path = e.active_subject().unwrap().path.clone();
        println!("{done} | {} looks in {:.2} s", path.len(), t0.elapsed().as_secs_f64());
        assert!(path.len() > 40, "{}", path.len());
        for q in &path {
            let (tx, ty) = ((110.0 + 90.0 * q.t) / 640.0, (130.0 + 25.0 * q.t) / 360.0);
            assert!((q.x as f64 - tx).abs() < 0.01 && (q.y as f64 - ty).abs() < 0.015, "{q:?} vs {tx:.3} {ty:.3}");
        }
        assert!(e.clip(c.id).unwrap().social_keys.len() >= path.len(), "Vertical/Zoom writes blue social keys");
        // A second subject picked in the middle, followed both ways.
        e.subject_sel = 0;
        let (x2, y2) = ((110.0 + 180.0) / 640.0, (130.0 + 50.0) / 360.0);
        e.pick_subject(c.id, 2.0, (x2, y2, 60.0 / 640.0, 60.0 / 360.0), false);
        e.program.position = 2.0;
        assert!(e.start_subject_both(2.0).starts_with("Following"));
        let keep = e.subject_sel;
        let mut msgs = Vec::new();
        while e.tracking.is_some() || msgs.is_empty() {
            if let Some(m) = e.poll_track() {
                msgs.push(m);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // Stopped part way: what was followed is kept.
        e.subject_sel = 0;
        e.pick_subject(c.id, 0.0, (110.0 / 640.0, 130.0 / 360.0, 60.0 / 640.0, 60.0 / 360.0), false);
        e.start_subject(0.0, false);
        while e.tracking.as_ref().is_some_and(|j| j.live.lock().unwrap().len() < 5) {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        e.stop_track();
        assert!(e.tracking.is_none() && e.active_subject().unwrap().path.len() >= 5);
        e.subject_sel = keep;
        let path = e.active_subject().unwrap().path.clone();
        println!("{msgs:?} | {} looks", path.len());
        assert!(path.first().unwrap().t < 0.1 && path.last().unwrap().t > 3.8, "{} {}", path[0].t, path[path.len() - 1].t);
        for q in &path {
            let (tx, ty) = ((110.0 + 90.0 * q.t) / 640.0, (130.0 + 25.0 * q.t) / 360.0);
            assert!((q.x as f64 - tx).abs() < 0.01 && (q.y as f64 - ty).abs() < 0.015, "{q:?} vs {tx:.3} {ty:.3}");
        }
    }

    /// TIEPHOID_TRACK_BENCH=<file>: how long decoding and following take
    /// (4 s from 10 s in, a box in the middle), with and without the card.
    #[test]
    fn track_bench() {
        let Ok(p) = std::env::var("TIEPHOID_TRACK_BENCH") else { return };
        let info = crate::media::probe(std::path::Path::new(&p)).unwrap();
        let v = info.video().unwrap().clone();
        for hw in [true, false] {
            crate::platform::hwdec::set_enabled(hw);
            let mut r = crate::app::export::FrameReader::open(std::path::Path::new(&p), v.index, v.codec).unwrap();
            let (mut dec, mut fol, mut n) = (0.0, 0.0, 0);
            let mut tr: Option<Tracker> = None;
            let mut s = 10.0;
            while s < 14.0 {
                let t0 = std::time::Instant::now();
                let Some(f) = r.frame_at(s).unwrap() else { break };
                let img = Luma::of(f);
                dec += t0.elapsed().as_secs_f64();
                let t0 = std::time::Instant::now();
                match tr.as_mut() {
                    Some(t) => {
                        t.step(&img, s);
                    }
                    None => tr = Some(Tracker::new(&img, (0.5, 0.5), (0.1, 0.15), 16, false, false)),
                }
                fol += t0.elapsed().as_secs_f64();
                n += 1;
                s += 1.0 / RATE;
            }
            println!("hw {hw}: {n} looks, decode {:.1} ms each, follow {:.1} ms each", dec * 1000.0 / n as f64, fol * 1000.0 / n as f64);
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
        // Growing and turning with the subject.
        let sizes: Vec<f32> = (0..12).map(|k| 1.0 + k as f32 * 0.1).collect();
        let turns: Vec<f32> = (0..12).map(|k| 5.0 + k as f32 * 3.0).collect();
        e.apply_follow_sized(o.id, base.id, &path, &sizes, &turns);
        let c = e.clip(o.id).unwrap();
        let (f, l) = (&c.keys[0], c.keys.last().unwrap());
        assert!((l.scale / f.scale - 2.1).abs() < 1e-3 && (l.rot - f.rot - 33.0).abs() < 1e-3, "{} {} {} {}", f.scale, l.scale, f.rot, l.rot);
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
        let set = TrackSettings { smooth: 0.8, dead: 0.01, reach: 14, ..Default::default() };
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
        let msg = e.apply_title_follow(0, v, &path, &[]);
        assert!(msg.starts_with("The title follows"), "{msg}");
        // (Title time: the track covers 1..3 s of the title, which starts at 2 s.)
        let l = &e.titles[0].design.layers[0];
        assert!((l.state(1.0).x - x0).abs() < 1e-4, "starts where it was: {} vs {x0}", l.state(1.0).x);
        assert!((l.state(3.0).x - (x0 + 0.2)).abs() < 1e-3, "moved with the subject: {}", l.state(3.0).x);
        assert!((l.state(2.0).x - (x0 + 0.1)).abs() < 1e-3, "in between too");
        e.undo();
        assert_eq!(e.titles[0].design.layers[0].keys, keys_before, "undo puts it back");
    }

    /// Following with turn off keeps a layer's own rotation keys (0 → 90 over the stretch).
    #[test]
    fn a_title_keeps_its_own_rotation_when_followed() {
        use crate::app::design::{Ease, Key};
        use crate::app::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        let mut design = crate::app::design::builtin_presets()[0].clone();
        design.layers[0].keys = vec![
            Key { t: 1.0, x: 0.5, y: 0.5, scale: 1.0, opacity: 1.0, rot: 0.0, ease: Ease::Linear, color: 0, sx: 1.0, sy: 1.0 },
            Key { t: 3.0, x: 0.5, y: 0.5, scale: 1.0, opacity: 1.0, rot: 90.0, ease: Ease::Linear, color: 0, sx: 1.0, sy: 1.0 },
        ];
        e.titles.push(crate::app::titles::Title { start: 2.0, end: 6.0, design });
        let path: Vec<(f64, f32, f32)> = (0..=20).map(|i| (3.0 + i as f64 * 0.1, 0.5, 0.5)).collect();
        assert!(e.apply_title_follow(0, v, &path, &[]).starts_with("The title follows"));
        let l = &e.titles[0].design.layers[0];
        assert!((l.state(1.0).rot - 0.0).abs() < 1e-3, "start rot kept: {}", l.state(1.0).rot);
        assert!((l.state(3.0).rot - 90.0).abs() < 1e-3, "end rot kept: {}", l.state(3.0).rot);
        assert!((l.state(2.0).rot - 45.0).abs() < 1e-2, "mid rot kept: {}", l.state(2.0).rot);
    }
}