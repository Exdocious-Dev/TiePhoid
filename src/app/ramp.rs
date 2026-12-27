// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Speed zones: a clip's speed changing over its footage, like a volume zone
//! changes its level. A zone is a list of keys on moments of the footage
//! (source seconds) with a speed each; between two keys the speed goes
//! straight from one to the other (a ramp), two keys on the same moment make
//! a step. Outside the zone the clip plays at its own speed.
//!
//! The clip's length on the timeline follows: a part played twice as fast
//! takes half the time, so the clip (and the edit after it) gets shorter.
//! Every place that turns timeline time into footage time (the picture, the
//! sound, captions, keyframes, exports) goes through `SpeedMap`.

/// A point of a speed zone: the speed at a moment of the footage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RampKey {
    /// Source seconds.
    pub at: f64,
    pub speed: f64,
}

/// The slowest and fastest a zone may go.
pub const MIN: f64 = 0.1;
pub const MAX: f64 = 16.0;

/// One straight piece of the speed curve: footage [u0, u1] with the speed
/// going from s0 to s1, and the timeline seconds (from the in-point) at u0.
#[derive(Clone, Copy, Debug)]
struct Piece {
    u0: f64,
    u1: f64,
    s0: f64,
    s1: f64,
    tau0: f64,
}

impl Piece {
    /// Timeline seconds the piece takes (to footage `u`, inside it).
    fn tau_to(&self, u: f64) -> f64 {
        let l = u - self.u0;
        if l <= 0.0 {
            return 0.0;
        }
        let s = self.speed_at(u);
        let ds = s - self.s0;
        if ds.abs() < 1e-9 {
            l / self.s0
        } else {
            // dt = du / s with s linear in u: t = ln(s / s0) / k, k = ds / l.
            l * (s / self.s0).ln() / ds
        }
    }
    fn speed_at(&self, u: f64) -> f64 {
        if !self.u0.is_finite() || !self.u1.is_finite() || self.u1 - self.u0 < 1e-12 {
            return self.s0;
        }
        self.s0 + (self.s1 - self.s0) * ((u - self.u0) / (self.u1 - self.u0)).clamp(0.0, 1.0)
    }
    /// Footage reached `tau` timeline seconds into the piece.
    fn src_after(&self, tau: f64) -> f64 {
        let k = if self.u1.is_finite() && self.u1 - self.u0 > 1e-12 { (self.s1 - self.s0) / (self.u1 - self.u0) } else { 0.0 };
        if k.abs() < 1e-9 {
            self.u0 + tau * self.s0
        } else {
            // s(t) = s0 e^(k t); u = u0 + s0 (e^(k t) - 1) / k.
            self.u0 + self.s0 * ((k * tau).exp() - 1.0) / k
        }
    }
}

/// A clip's speed over its footage, from its in-point on, for turning
/// timeline seconds into footage seconds and back.
#[derive(Clone, Debug)]
pub struct SpeedMap {
    in_point: f64,
    pieces: Vec<Piece>,
}

impl SpeedMap {
    /// The map of a clip playing at `base` with the zone `keys` (sorted by
    /// `at`), from footage `in_point` on.
    pub fn new(keys: &[RampKey], base: f64, in_point: f64) -> SpeedMap {
        let base = base.max(1e-6);
        let sp = |s: f64| s.clamp(MIN, MAX);
        // The whole curve: base before the zone, the keys' ramps, base after.
        let mut raw: Vec<(f64, f64, f64, f64)> = Vec::new();
        match (keys.first(), keys.last()) {
            (Some(f), Some(l)) => {
                // Before and after the ramp: the speed of its first / last point (the clip's
                // own speed unless that point was changed in the Inspector).
                raw.push((f64::NEG_INFINITY, sp(f.speed), f.at, sp(f.speed)));
                for w in keys.windows(2) {
                    raw.push((w[0].at, sp(w[0].speed), w[1].at, sp(w[1].speed)));
                }
                raw.push((l.at, sp(l.speed), f64::INFINITY, sp(l.speed)));
            }
            _ => raw.push((f64::NEG_INFINITY, base, f64::INFINITY, base)),
        }
        let mut pieces = Vec::new();
        let mut tau = 0.0;
        for (u0, s0, u1, s1) in raw {
            if u1 <= in_point || u1 - u0 < 1e-12 {
                continue;
            }
            let mut p = Piece { u0, u1, s0, s1, tau0: tau };
            if u0 < in_point {
                // Starts at the in-point, with the speed there.
                p.s0 = p.speed_at(in_point);
                p.u0 = in_point;
            }
            if p.u1.is_finite() {
                tau += p.tau_to(p.u1);
            }
            pieces.push(p);
        }
        SpeedMap { in_point, pieces }
    }

    /// The speed at footage `u`.
    pub fn speed_at(&self, u: f64) -> f64 {
        self.piece_of_src(u).map_or(1.0, |p| p.speed_at(u))
    }

    fn piece_of_src(&self, u: f64) -> Option<&Piece> {
        self.pieces.iter().find(|p| u < p.u1).or(self.pieces.last())
    }

    /// Footage seconds `tau` timeline seconds after the in-point (before it:
    /// at the in-point's speed).
    pub fn src_at(&self, tau: f64) -> f64 {
        let Some(first) = self.pieces.first() else { return self.in_point + tau };
        if tau <= 0.0 {
            return self.in_point + tau * first.s0;
        }
        for (i, p) in self.pieces.iter().enumerate() {
            let next = self.pieces.get(i + 1).map_or(f64::INFINITY, |n| n.tau0);
            if tau < next || i + 1 == self.pieces.len() {
                return p.src_after(tau - p.tau0).min(p.u1);
            }
        }
        self.in_point + tau
    }

    /// Timeline seconds after the in-point at which footage `u` shows.
    pub fn tau_at(&self, u: f64) -> f64 {
        let Some(first) = self.pieces.first() else { return u - self.in_point };
        if u <= self.in_point {
            return (u - self.in_point) / first.s0;
        }
        match self.piece_of_src(u) {
            Some(p) => p.tau0 + p.tau_to(u.min(p.u1)),
            None => u - self.in_point,
        }
    }
}

/// A zone's keys tidied: sorted by moment, speeds within MIN..MAX.
pub fn tidy(keys: &mut [RampKey]) {
    for k in keys.iter_mut() {
        k.speed = k.speed.clamp(MIN, MAX);
    }
    keys.sort_by(|a, b| a.at.total_cmp(&b.at));
}

/// A new zone over footage [a, b] at `speed`, ramping in and out from the
/// clip's own speed `base` over `ramp` seconds of footage at each side.
pub fn zone(a: f64, b: f64, base: f64, speed: f64, ramp: f64) -> Vec<RampKey> {
    let r = ramp.min((b - a) / 3.0).max(0.0);
    vec![RampKey { at: a, speed: base }, RampKey { at: a + r, speed }, RampKey { at: b - r, speed }, RampKey { at: b, speed: base }]
}

use super::editor::{Clip, Editor};

/// A speed zone handle being dragged: which, how it started (the keys and
/// the clip then, the pointer's footage moment, Ctrl / Shift held).
#[derive(Clone, Debug)]
pub struct RampDrag {
    pub clip: u64,
    /// 0 = a point, 1 = the middle of the part after point `idx`.
    pub part: u8,
    pub idx: usize,
    pub ctrl: bool,
    pub shift: bool,
    pub keys: Vec<RampKey>,
    pub before: Clip,
    /// The footage moment under the pointer when the drag began.
    pub u0: f64,
}

/// Speeds a drag snaps to (within 4%).
const NICE: [f64; 14] = [0.1, 0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0];

/// A dragged speed tidied: a nice value when close, else rounded.
pub fn snap_speed(s: f64) -> f64 {
    let s = s.clamp(MIN, MAX);
    if let Some(n) = NICE.iter().find(|n| (s / **n).ln().abs() < 0.04) {
        return *n;
    }
    let step = if s < 2.0 { 0.05 } else if s < 8.0 { 0.1 } else { 0.5 };
    ((s / step).round() * step).clamp(MIN, MAX)
}

/// A point at the zone's edge playing at the clip's own speed (it marks
/// where the zone starts or ends: only its moment moves).
pub fn is_edge(keys: &[RampKey], k: usize, base: f64) -> bool {
    (k == 0 || k + 1 == keys.len()) && keys.get(k).is_some_and(|p| (p.speed - base).abs() < 1e-6)
}

/// The keys a drag makes: point / part `d` moved to footage moment `u` and
/// speed `sp`. The timeline shows a zoned clip's footage at fixed places (see
/// `Warp`), so the pointer's moment on the footage is where the point goes.
pub fn dragged(d: &RampDrag, u: f64, sp: f64) -> Vec<RampKey> {
    let mut keys = d.keys.clone();
    let n = keys.len();
    if n == 0 {
        return keys;
    }
    let base = d.before.speed;
    let lo_of = |k: usize, ks: &[RampKey]| if k > 0 { ks[k - 1].at } else { f64::NEG_INFINITY };
    let hi_of = |k: usize, ks: &[RampKey]| if k + 1 < ks.len() { ks[k + 1].at } else { f64::INFINITY };
    let i = d.idx.min(n - 1);
    match d.part {
        0 => {
            let edge = is_edge(&d.keys, i, base);
            if edge && d.ctrl && n >= 2 {
                // The zone's side moves: the edge and its ramp together.
                let j = if i == 0 { 1 } else { n - 2 };
                let delta = u - d.keys[i].at;
                let (a, b) = (i.min(j), i.max(j));
                let lo = lo_of(a, &d.keys);
                let hi = hi_of(b, &d.keys);
                let delta = delta.clamp(lo - d.keys[a].at, hi - d.keys[b].at);
                keys[a].at += delta;
                keys[b].at += delta;
            } else {
                if !d.ctrl {
                    keys[i].at = u.clamp(lo_of(i, &d.keys), hi_of(i, &d.keys));
                }
                if !edge && !d.shift {
                    keys[i].speed = sp;
                }
            }
        }
        _ => {
            let j = (i + 1).min(n - 1);
            if d.ctrl {
                // The part moves along the footage.
                let delta = u - d.u0;
                let delta = delta.clamp(lo_of(i, &d.keys) - d.keys[i].at, hi_of(j, &d.keys) - d.keys[j].at);
                keys[i].at += delta;
                keys[j].at += delta;
            } else {
                // Faster / slower: its points scaled (an edge stays at the clip's speed).
                let old = (d.keys[i].speed * d.keys[j].speed).sqrt().max(1e-6);
                let f = sp / old;
                for k in [i, j] {
                    if !is_edge(&d.keys, k, base) {
                        keys[k].speed = snap_speed(d.keys[k].speed * f);
                    }
                }
            }
        }
    }
    keys
}

/// The timeline's view of time: stretched where a speed zone plays, so a
/// zoned clip keeps the width it has at its own speed and everything before
/// and after it stays in place on screen while its zone changes. Only the
/// playhead shows the difference: it crosses a 2x part twice as fast. View
/// time ("d") is timeline time ("t") outside the zones, shifted by what the
/// zones before it stretched.
#[derive(Clone, Debug, Default)]
pub struct Warp {
    spans: Vec<WarpSpan>,
}

#[derive(Clone, Debug)]
struct WarpSpan {
    /// Timeline time the zoned clip covers, and its view time.
    t0: f64,
    t1: f64,
    d0: f64,
    d1: f64,
    in_point: f64,
    speed: f64,
    map: SpeedMap,
}

impl Warp {
    /// The warp of these clips' zones: one clip per linked group (its video),
    /// and where zones on different tracks overlap, only the first.
    pub fn of(clips: &[Clip]) -> Warp {
        use super::editor::TrackKind;
        let mut zoned: Vec<&Clip> = clips
            .iter()
            .filter(|c| c.has_ramp() && (c.kind == TrackKind::Video || !clips.iter().any(|o| c.link != 0 && o.link == c.link && o.kind == TrackKind::Video)))
            .collect();
        zoned.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.track.cmp(&b.track)));
        let mut spans: Vec<WarpSpan> = Vec::new();
        let mut shift = 0.0;
        for c in zoned {
            if spans.last().is_some_and(|p| c.start < p.t1 - 1e-9) {
                continue;
            }
            let speed = c.speed.max(1e-6);
            let (t0, t1) = (c.start, c.end());
            let d0 = t0 + shift;
            let d1 = d0 + (c.src_end() - c.in_point) / speed;
            shift = d1 - t1;
            spans.push(WarpSpan { t0, t1, d0, d1, in_point: c.in_point, speed, map: c.speed_map() });
        }
        Warp { spans }
    }

    #[cfg(test)]
    pub fn is_flat(&self) -> bool {
        self.spans.is_empty()
    }

    /// Timeline time -> view time.
    pub fn d(&self, t: f64) -> f64 {
        let mut shift = 0.0;
        for s in &self.spans {
            if t < s.t0 {
                break;
            }
            if t <= s.t1 {
                return s.d0 + (s.map.src_at(t - s.t0) - s.in_point) / s.speed;
            }
            shift = s.d1 - s.t1;
        }
        t + shift
    }

    /// View time -> timeline time.
    pub fn t(&self, d: f64) -> f64 {
        let mut shift = 0.0;
        for s in &self.spans {
            if d < s.d0 {
                break;
            }
            if d <= s.d1 {
                return s.t0 + s.map.tau_at(s.in_point + (d - s.d0) * s.speed);
            }
            shift = s.d1 - s.t1;
        }
        d - shift
    }
}

/// A speed in words ("0.25x", "2x").
fn fmt(s: f64) -> String {
    format!("{}x", super::editor::fmt_speed(s))
}

impl Editor {
    /// The timeline's stretched view of time (see `Warp`).
    pub fn time_warp(&self) -> Warp {
        Warp::of(&self.clips)
    }

    /// Sets the speed zone of clip `id` and its linked clips to `keys` (on
    /// clip `id`'s footage; empty = none), without an undo step (the caller
    /// records one; a drag records one when it starts). Each clip keeps the
    /// footage it shows, so it gets shorter where the zone is faster; the edit
    /// after it moves along, and captions, markers, volume zones and the like
    /// stay with their footage. Returns how much later the edit after now ends.
    pub fn set_ramp_now(&mut self, id: u64, mut keys: Vec<RampKey>) -> Result<f64, String> {
        self.ramp_check(id)?;
        let group = self.speed_group(id).ok_or("That clip is on a locked channel")?;
        let c0 = self.clip(id).cloned().ok_or("No such clip")?;
        tidy(&mut keys);
        let before = self.clips.clone();
        let old_end = group.iter().map(|&i| self.clips[i].end()).fold(f64::MIN, f64::max);
        let frame = self.frame();
        for &i in &group {
            let c = &self.clips[i];
            // The same moments on this clip's own footage (linked clips may start elsewhere in their file).
            let off = (c.in_point - c0.in_point) + (c0.start - c.start) * c0.speed;
            let mine: Vec<RampKey> = keys.iter().map(|k| RampKey { at: k.at + off, speed: k.speed }).collect();
            let src_end = c.src_end();
            let c = &mut self.clips[i];
            c.ramp = mine;
            c.dur = c.speed_map().tau_at(src_end).max(frame);
        }
        let new_end = group.iter().map(|&i| self.clips[i].end()).fold(f64::MIN, f64::max);
        let d = new_end - old_end;
        let ids: Vec<u64> = group.iter().map(|&i| self.clips[i].id).collect();
        let locked: Vec<bool> = self.tracks.iter().map(|t| t.locked).collect();
        let is_locked = |tr: usize| locked.get(tr).copied().unwrap_or(false);
        let follows: Vec<bool> = (0..self.tracks.len()).map(|t| self.follows_cuts(t)).collect();
        let follows_t = |tr: usize| follows.get(tr).copied().unwrap_or(true);
        // A zone on the main edit (a track that follows cuts, like V1) changes the
        // whole edit's timing: tracks that follow cuts, titles, areas, markers,
        // In / Out go with it (moments inside the clip to their footage, what
        // comes after by the change in length). Independent tracks (music,
        // ambience) stay free; what is pinned to a clip always follows that clip.
        let edit_wide = group.iter().any(|&i| follows_t(self.clips[i].track));
        let own_tracks: Vec<usize> = group.iter().map(|&i| self.clips[i].track).collect();
        let n0 = self.clip(id).cloned().unwrap_or_else(|| c0.clone());
        let c0_start = c0.start;
        let inside = move |t: f64| t > c0_start + 1e-6 && t < old_end - 1e-6;
        // Pulled earlier, everything after stops together at a clip that stays
        // where it is (one still playing past this clip on another track).
        let mut d = d;
        if d < 0.0 {
            let goes = |o: &Clip| !ids.contains(&o.id) && !is_locked(o.track) && (own_tracks.contains(&o.track) || (edit_wide && follows_t(o.track))) && o.start >= old_end - 1e-6;
            for o in self.clips.iter().filter(|o| goes(o)) {
                for x in self.clips.iter().filter(|x| x.track == o.track && !ids.contains(&x.id) && !goes(x) && x.start < o.start) {
                    if own_tracks.contains(&x.track) || !inside(x.start) {
                        d = d.max(-(o.start - x.end()).max(0.0));
                    }
                }
            }
        }
        let edit_map = move |t: f64| {
            if t <= c0.start {
                t
            } else if t < old_end - 1e-6 {
                n0.t_at(c0.src_at(t))
            } else {
                t + d
            }
        };
        let mut touched: Vec<usize> = Vec::new();
        for o in self.clips.iter_mut().filter(|o| !ids.contains(&o.id) && !is_locked(o.track)) {
            let moves = if own_tracks.contains(&o.track) { true } else { edit_wide && follows_t(o.track) };
            if !moves {
                continue;
            }
            if inside(o.start) && !own_tracks.contains(&o.track) {
                o.start = edit_map(o.start);
                touched.push(o.track);
            } else if o.start >= old_end - 1e-6 && d.abs() > 1e-9 {
                o.start += d;
            }
        }
        // A moved clip never runs into the next one on its track: the earlier one ends there.
        touched.sort_unstable();
        touched.dedup();
        for tr in touched {
            let mut on: Vec<usize> = (0..self.clips.len()).filter(|&i| self.clips[i].track == tr).collect();
            on.sort_by(|&a, &b| self.clips[a].start.total_cmp(&self.clips[b].start));
            for w in on.windows(2) {
                let next = self.clips[w[1]].start;
                let c = &mut self.clips[w[0]];
                if c.end() > next + 1e-9 {
                    c.dur = (next - c.start).max(frame);
                }
            }
        }
        if edit_wide {
            // Titles re-pin via `follow_clips` (same as areas / captions); only
            // In / Out still need an edit-wide map here.
            for m in [&mut self.mark_in, &mut self.mark_out].into_iter().flatten() {
                *m = edit_map(*m);
            }
        }
        let gap: Option<&dyn Fn(f64) -> f64> = if edit_wide { Some(&edit_map) } else { None };
        self.follow_ramp(&before, gap);
        self.update_duration_pub();
        Ok(d)
    }

    /// After a speed change: what is pinned to footage follows it
    /// (`follow_clips`), and the word times and beats too: each with the sound
    /// under it, else (over no sound) by `gap`, the edit's change, if any.
    fn follow_ramp(&mut self, before: &[Clip], gap: Option<&dyn Fn(f64) -> f64>) {
        let moved = |t: f64, clips: &[Clip]| -> Option<f64> {
            let old = before.iter().find(|c| c.kind == super::editor::TrackKind::Audio && t >= c.start && t < c.end())?;
            let now = clips.iter().find(|c| c.id == old.id)?;
            Some(now.t_at(old.src_at(t)))
        };
        let clips = self.clips.clone();
        let to = |t: f64| moved(t, &clips).or_else(|| gap.map(|g| g(t))).unwrap_or(t);
        for w in self.words_mut().iter_mut() {
            let mid = (w.start + w.end) / 2.0;
            let k = to(mid) - mid;
            w.start += k;
            w.end += k;
        }
        for b in &mut self.beats {
            *b = to(*b);
        }
        self.follow_clips_with(before, gap);
    }

    /// Why clip `id` can't have a speed zone, if it can't.
    pub fn ramp_check(&self, id: u64) -> Result<(), String> {
        let c = self.clip(id).ok_or("No such clip")?;
        if c.speed <= 0.0 {
            return Err("A freeze frame has no speed to change".into());
        }
        if c.reverse {
            return Err("Speed zones work on clips playing forwards".into());
        }
        if self.speed_group(id).is_none() {
            return Err("That clip is on a locked channel".into());
        }
        Ok(())
    }

    /// `set_ramp_now` as one undo step, with a message for the status bar.
    pub fn set_ramp(&mut self, id: u64, keys: Vec<RampKey>, label: &str) -> String {
        if let Err(e) = self.ramp_check(id) {
            return e;
        }
        self.record_edit(label);
        match self.set_ramp_now(id, keys) {
            Ok(d) if d.abs() > 0.05 => format!("{label} (the edit after it moved {:.1} s {}; one undo puts it back)", d.abs(), if d > 0.0 { "later" } else { "earlier" }),
            Ok(_) => format!("{label} (one undo puts it back)"),
            Err(e) => e,
        }
    }

    /// A new speed zone on video / audio clip `id` around timeline time `t`
    /// (a second of the clip either side, inside it) at 2x, eased in and out:
    /// drag its middle up (faster) or down (slower), its ends to move it.
    pub fn add_speed_zone(&mut self, id: u64, t: f64) -> String {
        self.add_speed_zone_span(id, t - 1.0, t + 1.0)
    }

    /// A speed ramp over timeline times [a, b] of clip `id` (2x, eased in and out).
    pub fn add_speed_zone_span(&mut self, id: u64, a: f64, b: f64) -> String {
        let t = (a + b) / 2.0;
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        if c.speed <= 0.0 || c.reverse {
            return "Speed zones work on clips playing forwards".into();
        }
        if c.has_ramp() {
            return "The clip has a speed zone already: drag its points, or right-click the zone to add one".into();
        }
        let _ = t;
        let (a, b) = (a.max(c.start), b.min(c.end()));
        let (ua, ub) = (c.src_at(a), c.src_at(b));
        if ub - ua < 0.1 {
            return "Too little of the clip here for a speed zone".into();
        }
        let ramp = (self.ramp_secs * c.speed).min((ub - ua) / 3.0);
        self.set_ramp(id, zone(ua, ub, c.speed, 2.0 * c.speed, ramp), "Speed zone")
    }

    /// Speed ramp from timeline time `t`: the clip eases from its speed there
    /// into `to` over `len` seconds and stays at `to` to its end (a speed zone
    /// to the end; any zone points after `t` are replaced).
    pub fn speed_ramp(&mut self, id: u64, t: f64, to: f64, len: f64) -> String {
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        if c.speed <= 0.0 {
            return "A freeze frame has no speed to ramp".into();
        }
        if c.reverse {
            return "Speed ramps work on clips playing forwards".into();
        }
        let f = self.frame();
        if t <= c.start + f || t >= c.end() - f {
            return "Put the playhead (or right-click) inside the clip where the ramp should start".into();
        }
        let to = to.clamp(MIN, MAX);
        let u = c.src_at(t);
        let now = c.speed_map().speed_at(u);
        if (now - to).abs() < 0.01 {
            return format!("The clip already plays at {} there", fmt(to));
        }
        let end = c.src_end();
        let ramp = (len * (now + to) / 2.0).min((end - u) * 0.8);
        let mut keys: Vec<RampKey> = if c.has_ramp() { c.ramp.iter().copied().filter(|k| k.at < u - 1e-6).collect() } else { Vec::new() };
        keys.push(RampKey { at: u, speed: now });
        keys.push(RampKey { at: u + ramp, speed: to });
        // The last point at the end of the file, so a clip lengthened later
        // keeps playing at the ramp's speed.
        keys.push(RampKey { at: end.max(c.src_len), speed: to });
        self.set_ramp(id, keys, &format!("Speed ramp from {} to {}", fmt(now), fmt(to)))
    }

    /// A new point in clip `id`'s zone at timeline time `t`, at the speed
    /// there (then drag it). Outside the zone: the zone grows to it.
    pub fn ramp_add_point(&mut self, id: u64, t: f64) -> String {
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        if !c.has_ramp() {
            return self.add_speed_zone(id, t);
        }
        let u = c.src_at(t.clamp(c.start, c.end()));
        let sp = c.speed_map().speed_at(u);
        let mut keys = c.ramp.clone();
        keys.push(RampKey { at: u, speed: sp });
        self.set_ramp(id, keys, "Add a speed point")
    }

    /// A step at timeline time `t`: the speed jumps there to `to` (two points
    /// on the same moment).
    #[cfg(test)]
    pub fn ramp_add_step(&mut self, id: u64, t: f64, to: f64) -> String {
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        if !c.has_ramp() {
            return self.add_speed_zone(id, t);
        }
        let u = c.src_at(t.clamp(c.start, c.end()));
        let sp = c.speed_map().speed_at(u);
        let mut keys = c.ramp.clone();
        // The rest of the zone after the step plays at `to` where it played as the step's speed.
        let next = keys.iter().position(|k| k.at > u + 1e-6);
        keys.push(RampKey { at: u, speed: sp });
        keys.push(RampKey { at: u + 1e-6, speed: to.clamp(MIN, MAX) });
        if let Some(n) = next {
            if keys[n].speed == sp {
                keys[n].speed = to.clamp(MIN, MAX);
            }
        }
        self.set_ramp(id, keys, &format!("Speed step to {}", fmt(to)))
    }

    /// Removes point `k` of clip `id`'s zone (the last two: the whole zone).
    pub fn ramp_remove_point(&mut self, id: u64, k: usize) -> String {
        let Some(c) = self.clip(id).cloned() else { return String::new() };
        let mut keys = c.ramp.clone();
        if k >= keys.len() {
            return String::new();
        }
        keys.remove(k);
        if keys.len() < 2 {
            keys.clear();
        }
        self.set_ramp(id, keys, "Remove a speed point")
    }

    /// Removes clip `id`'s speed zone (its own speed all the way again).
    pub fn remove_speed_zone(&mut self, id: u64) -> String {
        if !self.clip(id).is_some_and(|c| c.has_ramp()) {
            return "The clip has no speed zone".into();
        }
        self.set_ramp(id, Vec::new(), "Remove the speed zone")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::titles::Title;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    /// No zone: plain speed. A zone at 2x halves the time its footage takes,
    /// and the maps go both ways.
    #[test]
    fn maps_go_both_ways() {
        let m = SpeedMap::new(&[], 1.0, 3.0);
        assert!(close(m.src_at(2.0), 5.0) && close(m.tau_at(5.0), 2.0));
        // 1x to 2 s of footage, a step to 2x until 6 s, a step back to 1x.
        let keys = [RampKey { at: 2.0, speed: 1.0 }, RampKey { at: 2.0, speed: 2.0 }, RampKey { at: 6.0, speed: 2.0 }, RampKey { at: 6.0, speed: 1.0 }];
        let m = SpeedMap::new(&keys, 1.0, 0.0);
        assert!(close(m.tau_at(2.0), 2.0));
        assert!(close(m.tau_at(6.0), 4.0), "4 s of footage at 2x take 2 s: {}", m.tau_at(6.0));
        assert!(close(m.tau_at(8.0), 6.0));
        for tau in [0.0, 0.5, 2.0, 3.3, 4.0, 5.9, 9.0] {
            assert!(close(m.tau_at(m.src_at(tau)), tau), "{tau}");
        }
        // From an in-point inside the zone.
        let m = SpeedMap::new(&keys, 1.0, 4.0);
        assert!(close(m.tau_at(6.0), 1.0) && close(m.src_at(1.0), 6.0) && close(m.src_at(2.0), 7.0));
        // Before the in-point: at the speed there.
        assert!(close(m.src_at(-1.0), 2.0));
    }

    /// A ramp from 1x to 4x: the time is the integral of 1/speed; the map is
    /// smooth and its speed is what the keys say.
    #[test]
    fn a_ramp_takes_the_right_time() {
        let keys = [RampKey { at: 0.0, speed: 1.0 }, RampKey { at: 3.0, speed: 4.0 }];
        let m = SpeedMap::new(&keys, 1.0, 0.0);
        // s(u) = 1 + u: t = ln(1 + u).
        assert!(close(m.tau_at(3.0), 4f64.ln()), "{}", m.tau_at(3.0));
        assert!(close(m.speed_at(1.5), 2.5));
        let mut prev = 0.0;
        for k in 1..200 {
            let tau = k as f64 * 0.01;
            let u = m.src_at(tau);
            assert!(u > prev && close(m.tau_at(u), tau));
            prev = u;
        }
        // After the ramp: its last point's speed holds (4x).
        assert!(close(m.tau_at(5.0) - m.tau_at(3.0), 0.5));
    }

    /// Several parts in one zone: fast, a step into slow motion, a ramp back.
    #[test]
    fn fast_then_slow_then_normal_in_one_zone() {
        let mut keys = vec![
            RampKey { at: 1.0, speed: 1.0 },
            RampKey { at: 1.5, speed: 4.0 },
            RampKey { at: 5.5, speed: 4.0 },
            RampKey { at: 5.5, speed: 0.25 },
            RampKey { at: 6.5, speed: 0.25 },
            RampKey { at: 7.5, speed: 1.0 },
        ];
        tidy(&mut keys);
        let m = SpeedMap::new(&keys, 1.0, 0.0);
        // 4 s of footage at 4x: 1 s; then 1 s of footage at 0.25x: 4 s.
        assert!(close(m.tau_at(5.5) - m.tau_at(1.5), 1.0));
        assert!(close(m.tau_at(6.5) - m.tau_at(5.5), 4.0));
        assert!(close(m.speed_at(6.0), 0.25) && close(m.speed_at(3.0), 4.0));
        for tau in [0.3, 1.2, 2.0, 3.1, 6.0, 8.7, 12.0] {
            assert!(close(m.tau_at(m.src_at(tau)), tau), "{tau}");
        }
        let z = zone(2.0, 8.0, 1.0, 3.0, 0.5);
        assert_eq!(z.len(), 4);
        assert!(close(z[1].at, 2.5) && close(z[1].speed, 3.0) && close(z[3].speed, 1.0));
    }

    /// A zone on a clip: shorter where it's faster, the clip after it moves
    /// along, the linked sound gets the same zone, captions follow their
    /// speech, and one undo puts it all back.
    #[test]
    fn a_zone_shortens_the_clip_and_the_edit_follows() {
        use super::super::captions::Caption;
        use super::super::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        let b = tests_support::add(&mut e, 2, 10.0);
        e.insert_media(a, 0.0, None);
        e.insert_media(b, 10.0, None);
        let v = e.clips.iter().find(|c| c.media == a && c.kind == TrackKind::Video).unwrap().clone();
        let next = e.clips.iter().find(|c| c.media == b && c.kind == TrackKind::Video).unwrap().id;
        // A caption on the speech at 8 s (after the zone).
        e.captions = vec![Caption { start: 8.0, end: 9.0, text: "after".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        // 2..6 s of footage at 2x (steps in and out).
        let keys = vec![RampKey { at: 2.0, speed: 1.0 }, RampKey { at: 2.0, speed: 2.0 }, RampKey { at: 6.0, speed: 2.0 }, RampKey { at: 6.0, speed: 1.0 }];
        let msg = e.set_ramp(v.id, keys, "Speed zone");
        assert!(msg.starts_with("Speed zone"), "{msg}");
        let c = e.clip(v.id).unwrap();
        assert!(close(c.dur, 8.0), "4 s of footage at 2x take 2 s: {}", c.dur);
        assert!(close(c.src_end(), 10.0), "the same footage");
        assert!(close(c.src_at(4.0), 6.0) && close(c.t_at(8.0), 6.0));
        // The linked sound has the same zone and length.
        assert!(e.clips.iter().filter(|o| o.link == v.link).all(|o| close(o.dur, 8.0) && o.ramp.len() == 4));
        // The next clip moved 2 s earlier; the caption with it.
        assert!(close(e.clip(next).unwrap().start, 8.0));
        assert!(close(e.captions[0].start, 6.0), "{:?}", e.captions[0]);
        // Saved and opened again.
        let mut back = Editor::default();
        back.load_project_text(&e.project_text(None, false), None).unwrap();
        assert_eq!(back.clip(v.id).unwrap().ramp, e.clip(v.id).unwrap().ramp);
        // One undo: all as it was.
        e.undo();
        assert!(e.clip(v.id).unwrap().ramp.is_empty() && close(e.clip(v.id).unwrap().dur, 10.0) && close(e.clip(next).unwrap().start, 10.0));
        assert!(close(e.captions[0].start, 8.0));
    }

    /// The commands: a zone around the playhead, a ramp to the end, a step,
    /// points added and removed; a split keeps the zone on both halves.
    #[test]
    fn zone_commands() {
        use super::super::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let id = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        assert!(e.add_speed_zone(id, 5.0).starts_with("Speed zone"));
        let c = e.clip(id).unwrap().clone();
        assert_eq!(c.ramp.len(), 4);
        assert!(c.dur < 10.0 - 0.5, "2x in the middle: shorter ({})", c.dur);
        assert!(e.add_speed_zone(id, 5.0).contains("already"));
        // A point, then a step into slow motion inside the zone.
        let mid = c.t_at(5.0);
        e.ramp_add_point(id, mid);
        assert_eq!(e.clip(id).unwrap().ramp.len(), 5);
        e.ramp_add_step(id, mid, 0.25);
        let c = e.clip(id).unwrap().clone();
        assert!(close(c.speed_map().speed_at(5.0 + 0.01), 0.25), "{:?}", c.ramp);
        assert!(close(c.src_end(), 10.0));
        e.ramp_remove_point(id, 0);
        assert!(e.remove_speed_zone(id).starts_with("Remove"));
        assert!(e.clip(id).unwrap().ramp.is_empty() && close(e.clip(id).unwrap().dur, 10.0));
        // A ramp to 0.5x from 4 s on: slower, so longer, all the footage.
        let msg = e.speed_ramp(id, 4.0, 0.5, 0.6);
        assert!(msg.starts_with("Speed ramp from 1x to 0.5x"), "{msg}");
        let c = e.clip(id).unwrap().clone();
        assert!(c.dur > 14.0 && close(c.src_end(), 10.0), "{}", c.dur);
        assert!(close(c.speed_at(c.end() - 0.1), 0.5));
        // Split in the zone: both halves show what they showed.
        let t = 8.0;
        let (s1, s2) = (c.src_at(t - 1.0), c.src_at(t + 1.0));
        assert!(e.split_at(id, t));
        let left = e.clips.iter().find(|o| o.kind == TrackKind::Video && o.start < 1.0).unwrap().clone();
        let right = e.clips.iter().find(|o| o.kind == TrackKind::Video && o.start > 1.0).unwrap().clone();
        assert!(close(left.src_at(t - 1.0), s1) && close(right.src_at(t + 1.0), s2), "{} {} / {} {}", left.src_at(t - 1.0), s1, right.src_at(t + 1.0), s2);
    }

    /// Clip speed on a zoned clip: the zone scales with it (edges stay at the
    /// clip's speed), the same footage shows, and the length is the zone's.
    /// Reverse removes the zone first, keeping the footage; one undo each.
    #[test]
    fn speed_and_reverse_with_a_zone() {
        use super::super::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let id = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        let keys = vec![RampKey { at: 2.0, speed: 1.0 }, RampKey { at: 2.0, speed: 2.0 }, RampKey { at: 6.0, speed: 2.0 }, RampKey { at: 6.0, speed: 1.0 }];
        e.set_ramp(id, keys, "Speed zone");
        assert!(close(e.clip(id).unwrap().dur, 8.0));
        let msg = e.set_speed(id, 2.0);
        assert!(msg.contains("zone changes"), "{msg}");
        let c = e.clip(id).unwrap().clone();
        assert!(close(c.src_end(), 10.0), "same footage: {}", c.src_end());
        assert!(close(c.dur, 4.0), "everything twice as fast: {}", c.dur);
        let n = c.ramp.len();
        assert!(is_edge(&c.ramp, 0, c.speed) && is_edge(&c.ramp, n - 1, c.speed), "{:?}", c.ramp);
        assert!(close(c.speed_at(c.t_at(4.0)), 4.0));
        e.undo();
        assert!(close(e.clip(id).unwrap().dur, 8.0) && close(e.clip(id).unwrap().speed, 1.0));
        // Reverse: the zone goes, the footage stays.
        let msg = e.set_reverse(id, true);
        assert!(msg.contains("zone was removed"), "{msg}");
        let c = e.clip(id).unwrap().clone();
        assert!(c.reverse && c.ramp.is_empty() && close(c.dur, 10.0), "{c:?}");
        e.undo();
        let c = e.clip(id).unwrap().clone();
        assert!(!c.reverse && c.ramp.len() == 4 && close(c.dur, 8.0));
    }

    /// B-roll and titles starting inside a zoned clip stay over the same
    /// moment of its footage; ones that would now overlap end at the next.
    #[test]
    fn broll_inside_a_zone_follows_its_footage() {
        use super::super::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        let v2 = e.add_track(TrackKind::Video, "V2");
        let mut b1 = v.clone();
        (b1.id, b1.link, b1.track, b1.start, b1.dur) = (e.new_id(), 0, v2, 3.0, 2.0);
        let mut b2 = b1.clone();
        (b2.id, b2.start) = (e.new_id(), 5.0);
        let mut late = b1.clone();
        (late.id, late.start) = (e.new_id(), 12.0);
        let ids = (b1.id, b2.id, late.id);
        e.clips.extend([b1, b2, late]);
        e.titles.push(Title { start: 7.0, end: 8.0, design: super::super::design::builtin_presets()[0].clone() });
        // 2..6 s of footage at 2x: the clip is 2 s shorter.
        let keys = vec![RampKey { at: 2.0, speed: 1.0 }, RampKey { at: 2.0, speed: 2.0 }, RampKey { at: 6.0, speed: 2.0 }, RampKey { at: 6.0, speed: 1.0 }];
        e.set_ramp(v.id, keys, "Speed zone");
        let c = e.clip(v.id).unwrap().clone();
        let at = |e: &Editor, id: u64| e.clip(id).unwrap().clone();
        assert!(close(at(&e, ids.0).start, c.t_at(3.0)) && close(at(&e, ids.0).start, 2.5));
        assert!(close(at(&e, ids.1).start, 3.5), "{}", at(&e, ids.1).start);
        assert!(close(at(&e, ids.0).end(), 3.5), "ends where the next begins: {}", at(&e, ids.0).end());
        assert!(close(at(&e, ids.2).start, 10.0), "after the clip: 2 s earlier");
        assert!(close(e.titles[0].start, 5.0) && close(e.titles[0].end, 6.0), "{:?}", (e.titles[0].start, e.titles[0].end));
        e.undo();
        assert!(close(at(&e, ids.0).start, 3.0) && close(at(&e, ids.0).dur, 2.0) && close(e.titles[0].start, 7.0));
    }

    /// The timeline stretches where a zone plays: the zoned clip keeps its
    /// width at its own speed, what comes after it stays put on screen, and
    /// a dragged point stays where it was put however the zone changes.
    #[test]
    fn the_timeline_stretches_with_a_zone() {
        use super::super::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 20.0);
        let b = tests_support::add(&mut e, 2, 5.0);
        e.insert_media(a, 0.0, None);
        e.insert_media(b, 20.0, None);
        let id = e.clips.iter().find(|c| c.kind == TrackKind::Video && c.media == a).unwrap().id;
        let next = e.clips.iter().find(|c| c.kind == TrackKind::Video && c.media == b).unwrap().id;
        assert!(e.time_warp().is_flat());
        let keys = vec![RampKey { at: 2.0, speed: 1.0 }, RampKey { at: 6.0, speed: 4.0 }, RampKey { at: 12.0, speed: 1.0 }];
        e.set_ramp(id, keys, "Speed zone");
        let w = e.time_warp();
        let c = e.clip(id).unwrap().clone();
        assert!(c.end() < 15.0, "the edit is shorter: {}", c.end());
        // On screen: the clip as wide as 20 s, the next clip where it was.
        assert!(close(w.d(c.end()), 20.0) && close(w.d(e.clip(next).unwrap().start), 20.0));
        for t in [0.0, 1.0, 3.3, 7.0, c.end(), 22.0] {
            assert!(close(w.t(w.d(t)), t), "{t}");
        }
        // Each footage moment of the clip sits at its own place, before and after a drag.
        let place = |e: &Editor, u: f64| { let c = e.clip(id).unwrap(); e.time_warp().d(c.t_at(u)) };
        assert!(close(place(&e, 9.0), 9.0));
        let d = RampDrag { clip: id, part: 0, idx: 1, ctrl: false, shift: false, keys: c.ramp.clone(), before: c.clone(), u0: 6.0 };
        let _ = e.set_ramp_now(id, dragged(&d, 8.0, 2.0));
        assert!(close(e.clip(id).unwrap().ramp[1].at, 8.0));
        assert!(close(place(&e, 8.0), 8.0) && close(place(&e, 15.0), 15.0));
        assert!(close(e.time_warp().d(e.clip(next).unwrap().start), 20.0), "the next clip stays put on screen");
    }

    /// Everything on the edit follows a speed zone on the main video: areas,
    /// markers, In / Out, captions, titles and placed effects over the clip
    /// (to their footage) and after it (by the change in length).
    #[test]
    fn marks_follow_a_zone() {
        use super::super::editor::{areas::MarkKind, tests_support, TrackKind};
        use super::super::fxregion::{FxRegion, RegionFx};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        let b = tests_support::add(&mut e, 2, 5.0);
        e.insert_media(a, 0.0, None);
        e.insert_media(b, 12.0, None); // a gap 10..12 before it
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video && c.media == a).unwrap().clone();
        // Music on an independent track, starting after the zoned clip.
        let music = e.add_track(TrackKind::Audio, "Music");
        e.tracks[music].follow = crate::app::editor::Follow::Never;
        let mut m = e.clips.iter().find(|c| c.kind == TrackKind::Audio && c.media == b).unwrap().clone();
        (m.id, m.link, m.track, m.start) = (e.new_id(), 0, music, 12.5);
        let music_id = m.id;
        e.clips.push(m);
        e.add_area(7.0, 8.0, MarkKind::Review, "", true);
        e.add_area(10.5, 11.5, MarkKind::Review, "", true);
        e.add_area(14.0, 15.0, MarkKind::Review, "", true);
        e.add_caption(8.0, "over a");
        e.add_caption(13.0, "over b");
        e.tracks[v.track].fx.push(FxRegion::new("grade", 13.0, 1.0, RegionFx::Video(Default::default())));
        e.markers.push(crate::app::editor::Marker { id: 0, t: 11.0, name: String::new(), kind: Default::default() });
        e.mark_in = Some(12.0);
        e.mark_out = Some(14.0);
        e.titles.push(Title { start: 13.0, end: 14.0, design: super::super::design::builtin_presets()[0].clone() });
        let keys = vec![RampKey { at: 2.0, speed: 1.0 }, RampKey { at: 2.0, speed: 2.0 }, RampKey { at: 6.0, speed: 2.0 }, RampKey { at: 6.0, speed: 1.0 }];
        e.set_ramp(v.id, keys, "Speed zone");
        let starts: Vec<f64> = e.areas.iter().map(|q| q.start).collect();
        let mut bad = Vec::new();
        let mut want = |what: &str, got: f64, w: f64| if (got - w).abs() > 1e-6 { bad.push(format!("{what}: {got} (want {w})")) };
        want("area over a", starts[0], 5.0);
        want("area in the gap", starts[1], 8.5);
        want("area over b", starts[2], 12.0);
        want("caption over a", e.captions[0].start, 6.0);
        want("caption over b", e.captions[1].start, 11.0);
        want("placed effect", e.tracks[v.track].fx[0].start, 11.0);
        want("marker in the gap", e.markers.iter().map(|m| m.t).fold(0.0, f64::max), 9.0);
        want("music (independent) stays", e.clip(music_id).unwrap().start, 12.5);
        want("clip after", e.clips.iter().find(|c| c.kind == TrackKind::Video && c.media == b).unwrap().start, 10.0);
        want("in", e.mark_in.unwrap(), 10.0);
        want("out", e.mark_out.unwrap(), 12.0);
        want("title", e.titles[0].start, 11.0);
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// Finish's "cut music past the end": independent audio ends with the last
    /// picture (a fade-out), audio that follows cuts stays as it is.
    #[test]
    fn music_past_the_end_is_cut() {
        use super::super::editor::{tests_support, TrackKind};
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 10.0);
        let b = tests_support::add(&mut e, 2, 20.0);
        e.insert_media(a, 0.0, None);
        let music = e.add_track(TrackKind::Audio, "Music");
        e.tracks[music].follow = crate::app::editor::Follow::Never;
        let mut m = e.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().clone();
        (m.id, m.link, m.track, m.media, m.dur, m.src_len) = (e.new_id(), 0, music, b, 15.0, 20.0);
        let mut late = m.clone();
        (late.id, late.start, late.dur) = (e.new_id(), 12.0, 3.0);
        let (mid, lid) = (m.id, late.id);
        e.clips.extend([m, late]);
        let (n, secs) = e.trim_past_end();
        assert_eq!(n, 2);
        assert!(close(secs, 8.0), "{secs}");
        let c = e.clip(mid).unwrap();
        assert!(close(c.end(), 10.0) && c.afx.fade_out > 0.0);
        assert!(e.clip(lid).is_none(), "wholly past the end: gone");
        assert!(e.clips.iter().any(|c| c.kind == TrackKind::Audio && c.media == a && close(c.end(), 10.0)), "the clip's own sound stays");
        e.undo();
        assert!(e.clip(lid).is_some() && close(e.clip(mid).unwrap().end(), 15.0));
    }
}
