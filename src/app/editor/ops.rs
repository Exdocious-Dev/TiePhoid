//! Timeline editing operations:
//!
//! * Clips never overlap: a move that would land on another clip doesn't happen
//!   (the drag keeps the last position that fitted).
//! * Linked clips (video + its audio) are one group: selecting, moving,
//!   trimming, splitting and deleting act on whole groups. Split makes two groups.
//! * Trim (edge drag), ripple trim (Alt / Ripple tool), roll (Ctrl on a cut),
//!   slip (Alt / Slip tool on a clip), slide (Ctrl+Alt on a clip).
//! * Ripple delete, closing gaps, chains (middle mouse), duplicate, copy/paste.
//! * Markers and In / Out.
//!
//! Clips on locked tracks are never changed or moved.

use super::{Clip, Editor, TrackKind};
use std::collections::{HashMap, HashSet};

const EPS: f64 = 1e-6;
/// Shortest In..Out span.
const MIN_SPAN: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct Marker {
    pub t: f64,
    pub name: String,
    pub kind: MarkerKind,
}

/// Editor and foul markers only mark a place for now (Finish can clear
/// them); chapters stay and become the video's YouTube chapters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MarkerKind {
    #[default]
    Editor,
    Foul,
    Chapter,
}

impl MarkerKind {
    pub fn label(self) -> &'static str {
        match self {
            MarkerKind::Editor => "Marker",
            MarkerKind::Foul => "Foul",
            MarkerKind::Chapter => "Chapter",
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            MarkerKind::Editor => "editor",
            MarkerKind::Foul => "foul",
            MarkerKind::Chapter => "chapter",
        }
    }
    pub fn from_id(s: &str) -> MarkerKind {
        match s {
            "foul" => MarkerKind::Foul,
            "chapter" => MarkerKind::Chapter,
            _ => MarkerKind::Editor,
        }
    }
    /// The next kind (a click on its chip cycles through them).
    pub fn next(self) -> MarkerKind {
        match self {
            MarkerKind::Editor => MarkerKind::Chapter,
            MarkerKind::Chapter => MarkerKind::Foul,
            MarkerKind::Foul => MarkerKind::Editor,
        }
    }
    /// Its colour on the ruler.
    pub fn color(self) -> u32 {
        match self {
            MarkerKind::Editor => crate::gfx::rgb(240, 180, 40),
            MarkerKind::Foul => crate::gfx::rgb(235, 70, 70),
            MarkerKind::Chapter => crate::gfx::rgb(90, 200, 120),
        }
    }
}

/// A copied clip: the clip plus its track position counted within its kind
/// (V1 = 0, A1 = 0), so it pastes onto the same tracks.
#[derive(Clone, Debug)]
pub struct Copied {
    pub clip: Clip,
    pub pos: usize,
}

impl Editor {
    /// One frame in seconds.
    pub fn frame(&self) -> f64 {
        1.0 / self.fps.max(1.0)
    }

    pub fn is_locked(&self, c: &Clip) -> bool {
        self.tracks.get(c.track).map(|t| t.locked).unwrap_or(false)
    }

    /// Start of the first clip on `track` (other than `ignore`) overlapping [a, b).
    pub fn conflict(&self, track: usize, a: f64, b: f64, ignore: &HashSet<u64>) -> Option<f64> {
        self.clips
            .iter()
            .filter(|c| c.track == track && !ignore.contains(&c.id) && c.start < b - EPS && c.end() > a + EPS)
            .map(|c| c.start)
            .reduce(f64::min)
    }

    /// `ids` widened to whole linked groups.
    pub fn whole_groups(&self, ids: &[u64]) -> Vec<u64> {
        let links: HashSet<u64> = self.clips.iter().filter(|c| ids.contains(&c.id)).map(|c| c.link).collect();
        self.clips.iter().filter(|c| links.contains(&c.link)).map(|c| c.id).collect()
    }

    #[cfg(test)]
    fn clips_of(&self, ids: &[u64]) -> Vec<Clip> {
        self.clips.iter().filter(|c| ids.contains(&c.id)).cloned().collect()
    }

    fn put(&mut self, n: &Clip) {
        if let Some(c) = self.clips.iter_mut().find(|c| c.id == n.id) {
            *c = n.clone();
        }
    }

    /// Restores clips to the given snapshot copies.
    pub fn restore_clips(&mut self, orig: &[Clip]) {
        for o in orig {
            self.put(o);
        }
    }

    // ----- moving ----------------------------------------------------------

    /// Places `orig` (a snapshot of the clips being dragged) shifted by `dt`
    /// seconds and, for clips of kind `kind`, by `dtrack` tracks. Returns
    /// false, changing nothing, if that would overlap other clips, leave the
    /// clips' kind of track or touch a locked track.
    #[cfg_attr(not(test), allow(dead_code))] // (drags place through Editor::move_place now)
    pub fn apply_move(&mut self, orig: &[Clip], dt: f64, kind: TrackKind, dtrack: i64) -> bool {
        let moving: HashSet<u64> = orig.iter().map(|c| c.id).collect();
        let mut placed = Vec::with_capacity(orig.len());
        for c in orig {
            let mut n = c.clone();
            n.start = c.start + dt;
            if c.kind == kind && dtrack != 0 {
                let t = c.track as i64 + dtrack;
                if t < 0 || t >= self.tracks.len() as i64 || self.tracks[t as usize].kind != c.kind {
                    return false;
                }
                n.track = t as usize;
            }
            if self.tracks[n.track].locked || n.start < -EPS || self.conflict(n.track, n.start, n.end(), &moving).is_some() {
                return false;
            }
            n.start = n.start.max(0.0);
            placed.push(n);
        }
        for n in &placed {
            self.put(n);
        }
        true
    }

    /// `dt` adjusted so a moving clip edge lands on a nearby clip edge, mark,
    /// the playhead or 0:00 (within `tol` seconds).
    pub fn snap_move(&self, orig: &[Clip], dt: f64, tol: f64) -> f64 {
        if tol <= 0.0 {
            return dt;
        }
        let moving: HashSet<u64> = orig.iter().map(|c| c.id).collect();
        let targets = self.snap_targets(&moving);
        let mut best: Option<f64> = None;
        for c in orig {
            for edge in [c.start + dt, c.end() + dt] {
                for &t in &targets {
                    let d = t - edge;
                    if d.abs() <= tol && best.is_none_or(|b| d.abs() < b.abs()) {
                        best = Some(d);
                    }
                }
            }
        }
        dt + best.unwrap_or(0.0)
    }

    /// Points that clip edges snap to: 0:00, playhead, markers, In / Out and
    /// the edges of clips not in `skip`.
    pub fn snap_targets(&self, skip: &HashSet<u64>) -> Vec<f64> {
        let mut v = vec![0.0, self.program.position];
        v.extend(self.markers.iter().map(|m| m.t));
        v.extend(self.mark_in);
        v.extend(self.mark_out);
        for c in self.clips.iter().filter(|c| !skip.contains(&c.id)) {
            v.push(c.start);
            v.push(c.end());
        }
        v
    }

    /// `t` pulled to the nearest snap target within `tol` seconds.
    pub fn snap_point(&self, t: f64, skip: &HashSet<u64>, tol: f64) -> f64 {
        if tol <= 0.0 {
            return t;
        }
        self.snap_targets(skip).into_iter().filter(|e| (e - t).abs() <= tol).min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())).unwrap_or(t)
    }

    /// Every clip joined to `id`: end to end on its track (a gap of up to one
    /// frame still counts as touching), and through links onto other tracks.
    pub fn chain_of(&self, id: u64) -> Vec<u64> {
        let reach = self.frame() * 1.01;
        let mut chain = HashSet::new();
        let mut todo = vec![id];
        while let Some(x) = todo.pop() {
            if !chain.insert(x) {
                continue;
            }
            let Some(c) = self.clip(x) else { continue };
            for o in self.clips.iter().filter(|o| !chain.contains(&o.id)) {
                let touching = o.track == c.track && ((o.start - c.end()).abs() <= reach || (c.start - o.end()).abs() <= reach);
                if touching || o.link == c.link {
                    todo.push(o.id);
                }
            }
        }
        self.clips.iter().filter(|c| chain.contains(&c.id)).map(|c| c.id).collect()
    }

    // ----- trimming --------------------------------------------------------

    /// Moves one edge of every clip in `orig` by up to `d` seconds, limited by
    /// the source length, neighbours and a one-frame minimum. Returns the
    /// change used.
    /// Clip `id` and its linked clips play backwards (`on`) or forwards again.
    /// Their captions turn round with them.
    pub fn set_reverse(&mut self, id: u64, on: bool) -> String {
        let Some(group) = self.speed_group(id) else { return "That clip is on a locked track".into() };
        let before = self.clips.clone();
        self.record_edit(if on { "Reverse" } else { "Play forwards" });
        for i in group {
            self.clips[i].reverse = on;
        }
        self.follow_clips(&before);
        if on { "Reversed: the clip plays backwards".into() } else { "The clip plays forwards again".into() }
    }

    /// Files that can stand in for clip `id`'s file (Replace media): ones in
    /// the library with the same kind of picture / sound, newest first.
    pub fn replace_candidates(&self, id: u64) -> Vec<u64> {
        let Some(c) = self.clip(id) else { return Vec::new() };
        let video = c.kind == TrackKind::Video;
        self.media
            .iter()
            .rev()
            .filter(|m| m.id != c.media && if video { m.info.video().is_some() } else { m.info.audio().next().is_some() })
            .map(|m| m.id)
            .collect()
    }

    /// Clip `id` (and the clips linked with it from the same file) plays
    /// `media` instead, keeping its place, length, trims and settings: the
    /// picture from the new file's picture, each sound from the sound in the
    /// same place among its tracks. Clips the new file has nothing for go;
    /// a clip longer than the new file is shortened. One undo step.
    pub fn replace_media(&mut self, id: u64, media: u64) -> Result<String, String> {
        let group = self.speed_group(id).ok_or("That clip is on a locked track")?;
        let c0 = self.clip(id).ok_or("No such clip")?.clone();
        let new = self.media_item(media).ok_or("That file is not in the library")?.info.clone();
        let old = self.media_item(c0.media).map(|m| m.info.clone());
        let old_audio: Vec<usize> = old.as_ref().map(|i| i.audio().map(|s| s.index).collect()).unwrap_or_default();
        let new_audio: Vec<usize> = new.audio().map(|s| s.index).collect();
        let new_video = new.video().map(|s| s.index);
        self.record_edit("Replace media");
        let mut gone = Vec::new();
        let group: Vec<usize> = group.into_iter().filter(|&i| self.clips[i].media == c0.media).collect();
        for i in group {
            let c = &mut self.clips[i];
            let stream = match c.kind {
                TrackKind::Video => new_video,
                _ => old_audio.iter().position(|s| *s == c.stream).and_then(|k| new_audio.get(k).copied()).or(if c.id == id { new_audio.first().copied() } else { None }),
            };
            let Some(stream) = stream else {
                gone.push(c.id);
                continue;
            };
            c.media = media;
            c.stream = stream;
            // Within the new file: from its start if the old in-point is past its end.
            let speed = c.speed.abs().max(1e-6);
            if c.in_point >= new.duration {
                c.in_point = 0.0;
            }
            let room = (new.duration - c.in_point) / speed;
            if room > 0.0 && c.dur > room {
                c.dur = room;
            }
        }
        self.clips.retain(|c| !gone.contains(&c.id));
        let name = new.file_name();
        Ok(if gone.is_empty() { format!("Replaced with {name}") } else { format!("Replaced with {name} ({} part(s) it has no track for removed)", gone.len()) })
    }

    /// Sped up / slowed down sound of clip `id` and its linked clips keeps
    /// its pitch (`on`) or follows the speed like tape.
    pub fn set_keep_pitch(&mut self, id: u64, on: bool) -> String {
        let Some(group) = self.speed_group(id) else { return "That clip is on a locked track".into() };
        self.record_edit(if on { "Keep pitch" } else { "Tape speed" });
        for i in group {
            self.clips[i].keep_pitch = on;
        }
        if on { "The sound keeps its pitch at other speeds".into() } else { "The sound's pitch follows the speed, like tape".into() }
    }

    /// Clip `id` and its linked clips (indices), None if one is locked.
    fn speed_group(&self, id: u64) -> Option<Vec<usize>> {
        let c0 = self.clip(id)?;
        let group: Vec<usize> = (0..self.clips.len()).filter(|&i| self.clips[i].id == id || (c0.link != 0 && self.clips[i].link == c0.link)).collect();
        (!group.iter().any(|&i| self.is_locked(&self.clips[i]))).then_some(group)
    }

    /// Sets the speed of clip `id` and its linked clips (0 = freeze frame).
    /// The footage they show stays the same, so the clips get longer or
    /// shorter; slowing down stops at the next clip on any of their tracks
    /// (less footage then). Returns a message for the status bar.
    pub fn set_speed(&mut self, id: u64, speed: f64) -> String {
        let Some(c0) = self.clip(id).cloned() else { return String::new() };
        let group: Vec<usize> = (0..self.clips.len()).filter(|&i| self.clips[i].id == id || (c0.link != 0 && self.clips[i].link == c0.link)).collect();
        if group.iter().any(|&i| self.is_locked(&self.clips[i])) {
            return "That clip is on a locked track".into();
        }
        let speed = if speed <= 0.0 { 0.0 } else { speed.clamp(0.05, 16.0) };
        // New length: the same footage at the new speed (a freeze keeps its length).
        let want = |c: &Clip| if speed == 0.0 || c.speed == 0.0 { c.dur } else { c.dur * c.speed / speed };
        let mut dur = group.iter().map(|&i| want(&self.clips[i])).fold(0.0, f64::max);
        let mut limited = false;
        for &i in &group {
            let c = &self.clips[i];
            let next = self.clips.iter().filter(|o| o.track == c.track && !group.iter().any(|&g| self.clips[g].id == o.id) && o.start >= c.end() - EPS).map(|o| o.start).fold(f64::INFINITY, f64::min);
            if c.start + dur > next + EPS {
                dur = next - c.start;
                limited = true;
            }
        }
        let dur = dur.max(self.frame());
        self.record_edit(if speed == 0.0 { "Freeze frame" } else { "Clip speed" });
        for &i in &group {
            let c = &mut self.clips[i];
            c.speed = speed;
            c.dur = dur;
            // Still inside the footage.
            if speed > 0.0 && c.in_point + dur * speed > c.src_len && c.src_len > 0.0 {
                c.dur = ((c.src_len - c.in_point) / speed).max(1.0 / 60.0);
            }
        }
        self.update_duration();
        let what = if speed == 0.0 { "Freeze frame".to_string() } else { format!("Speed {}x", fmt_speed(speed)) };
        if limited {
            format!("{what} - the next clip stops it growing, so it shows less footage")
        } else {
            what
        }
    }

    pub fn apply_trim(&mut self, orig: &[Clip], edge: Edge, d: f64) -> f64 {
        let ids: HashSet<u64> = orig.iter().map(|c| c.id).collect();
        let min = self.frame();
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for c in orig {
            let others = || self.clips.iter().filter(|o| o.track == c.track && !ids.contains(&o.id));
            match edge {
                Edge::Left => {
                    let prev = others().filter(|o| o.end() <= c.start + EPS).map(Clip::end).fold(0.0, f64::max);
                    lo = lo.max(-c.room_before()).max(prev - c.start);
                    hi = hi.min(c.dur - min);
                }
                Edge::Right => {
                    let next = others().filter(|o| o.start >= c.end() - EPS).map(|o| o.start).fold(f64::INFINITY, f64::min);
                    lo = lo.max(min - c.dur);
                    hi = hi.min(c.room_after()).min(next - c.end());
                }
            }
        }
        let d = if lo > hi { 0.0 } else { d.clamp(lo, hi) };
        for o in orig {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == o.id) {
                match edge {
                    Edge::Left => {
                        c.start = o.start + d;
                        c.in_point = o.piece_in(o.start + d, o.end());
                        c.dur = o.dur - d;
                    }
                    Edge::Right => {
                        c.dur = o.dur + d;
                        c.in_point = o.piece_in(o.start, o.end() + d);
                    }
                }
            }
        }
        d
    }

    /// Ripple trim: the edge of `group` moves by `d` and everything that
    /// started at or after the group's end moves with it, so no gap opens or
    /// closes. The left edge keeps the clip where it starts (its footage is
    /// trimmed instead). `all` = every clip when the drag began.
    pub fn apply_ripple_trim(&mut self, all: &[Clip], group: &[Clip], edge: Edge, d: f64) -> f64 {
        self.clips = all.to_vec();
        let ids: HashSet<u64> = group.iter().map(|c| c.id).collect();
        let Some(old_end) = group.iter().map(Clip::end).reduce(f64::max) else { return 0.0 };
        let min = self.frame();
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for c in group {
            lo = lo.max(min - c.dur);
            let room = match edge {
                Edge::Right => c.room_after(),
                Edge::Left => c.room_before(),
            };
            hi = hi.min(room);
        }
        let later: Vec<&Clip> = all.iter().filter(|c| !ids.contains(&c.id) && c.start >= old_end - EPS).collect();
        for l in &later {
            if self.is_locked(l) {
                // a locked clip can't move: the group can't grow into it either
                hi = hi.min(0.0);
            }
            let prev = all
                .iter()
                .filter(|o| o.track == l.track && !ids.contains(&o.id) && o.start < old_end - EPS && o.end() <= l.start + EPS)
                .map(Clip::end)
                .fold(f64::NEG_INFINITY, f64::max);
            if prev.is_finite() {
                lo = lo.max(prev - l.start);
            }
        }
        let grow = if edge == Edge::Right { d } else { -d };
        let grow = if lo > hi { 0.0 } else { grow.clamp(lo, hi) };
        for o in group {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == o.id) {
                c.dur = o.dur + grow;
                c.in_point = if edge == Edge::Left { o.piece_in(o.start - grow, o.end()) } else { o.piece_in(o.start, o.end() + grow) };
            }
        }
        for c in self.clips.iter_mut().filter(|c| !ids.contains(&c.id) && c.start >= old_end - EPS) {
            c.start += grow;
        }
        if edge == Edge::Right {
            grow
        } else {
            -grow
        }
    }

    /// Roll: the cut between `left` (clips ending there) and `right` (clips
    /// starting there) moves by `d`; one side grows as the other shrinks.
    pub fn apply_roll(&mut self, left: &[Clip], right: &[Clip], d: f64) -> f64 {
        let restore = |e: &mut Editor| {
            e.restore_clips(left);
            e.restore_clips(right);
        };
        restore(self);
        // The side that shrinks first (so the other has room), then the other.
        let (d1, d2) = if d < 0.0 {
            let a = self.apply_trim(left, Edge::Right, d);
            let b = self.apply_trim(right, Edge::Left, a);
            (a, b)
        } else {
            let b = self.apply_trim(right, Edge::Left, d);
            let a = self.apply_trim(left, Edge::Right, b);
            (a, b)
        };
        if (d1 - d2).abs() > 1e-9 {
            let m = if d1.abs() < d2.abs() { d1 } else { d2 };
            restore(self);
            if m < 0.0 {
                self.apply_trim(left, Edge::Right, m);
                self.apply_trim(right, Edge::Left, m);
            } else {
                self.apply_trim(right, Edge::Left, m);
                self.apply_trim(left, Edge::Right, m);
            }
            return m;
        }
        d1
    }

    /// Slide: `mid` moves by `d` with its footage as it is; `left` (ending
    /// where mid starts) and `right` (starting where mid ends) give and take.
    /// Without a neighbour on a side, mid can't run into what's there.
    pub fn apply_slide(&mut self, left: &[Clip], mid: &[Clip], right: &[Clip], d: f64) -> f64 {
        for o in left.iter().chain(mid).chain(right) {
            self.put(o);
        }
        let min = self.frame();
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for l in left {
            lo = lo.max(min - l.dur);
            hi = hi.min(l.room_after());
        }
        for r in right {
            hi = hi.min(r.dur - min);
            lo = lo.max(-r.room_before());
        }
        let ids: HashSet<u64> = left.iter().chain(mid).chain(right).map(|c| c.id).collect();
        for m in mid {
            let others = || self.clips.iter().filter(|o| o.track == m.track && !ids.contains(&o.id));
            if !left.iter().any(|l| l.track == m.track) {
                let prev = others().filter(|o| o.end() <= m.start + EPS).map(Clip::end).fold(0.0, f64::max);
                lo = lo.max(prev - m.start);
            }
            if !right.iter().any(|r| r.track == m.track) {
                let next = others().filter(|o| o.start >= m.end() - EPS).map(|o| o.start).fold(f64::INFINITY, f64::min);
                hi = hi.min(next - m.end());
            }
        }
        let d = if lo > hi { 0.0 } else { d.clamp(lo, hi) };
        for o in mid {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == o.id) {
                c.start = o.start + d;
            }
        }
        for o in left {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == o.id) {
                c.dur = o.dur + d;
                c.in_point = o.piece_in(o.start, o.end() + d);
            }
        }
        for o in right {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == o.id) {
                c.start = o.start + d;
                c.dur = o.dur - d;
                c.in_point = o.piece_in(o.start + d, o.end());
            }
        }
        d
    }

    /// Slip: the footage slides inside the clips `orig` (a linked group),
    /// which stay where they are. `d` > 0 shows earlier footage (the picture
    /// moves right with the mouse).
    pub fn apply_slip(&mut self, orig: &[Clip], d: f64) -> f64 {
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for c in orig {
            lo = lo.max(-c.room_after());
            hi = hi.min(c.room_before());
        }
        let d = if lo > hi { 0.0 } else { d.clamp(lo, hi) };
        for o in orig {
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == o.id) {
                // Reversed footage runs the other way under the clip.
                let span = if o.reverse { -o.src_span(d) } else { o.src_span(d) };
                c.in_point = (o.in_point - span).max(0.0);
            }
        }
        d
    }

    /// Clips touching `c` on its track at its left / right edge (from other groups).
    pub fn touching(&self, c: &Clip, left: bool) -> Option<&Clip> {
        let half = self.frame() / 2.0;
        self.clips.iter().find(|o| {
            o.track == c.track && o.link != c.link && (if left { (o.end() - c.start).abs() } else { (o.start - c.end()).abs() }) <= half
        })
    }

    /// Clips of `link` whose `edge` lies at time `at` (linked mates sharing that edge).
    pub fn mates(&self, link: u64, edge: Edge, at: f64) -> Vec<Clip> {
        self.clips
            .iter()
            .filter(|o| o.link == link && !self.is_locked(o))
            .filter(|o| (if edge == Edge::Left { o.start } else { o.end() } - at).abs() < 1e-6)
            .cloned()
            .collect()
    }

    // ----- cutting and deleting ----------------------------------------------

    /// Cuts the clips under `t` (only those in `only`, if given; never on
    /// locked tracks). Each cut group becomes two linked groups.
    pub fn split_all(&mut self, t: f64, only: Option<&[u64]>) -> bool {
        self.split_all_inner(t, only, true)
    }

    /// `split_all`, recording its own undo step or not (when part of a bigger edit).
    pub(crate) fn split_all_inner(&mut self, t: f64, only: Option<&[u64]>, record: bool) -> bool {
        let t = self.snap_frame(t);
        // Nothing selected: every clip there, except tracks set not to be cut with the media.
        let targeted = |e: &Editor, c: &Clip| {
            !e.is_locked(c) && match only {
                Some(s) => s.contains(&c.id),
                None => e.follows_cuts(c.track),
            }
        };
        let cut_groups: HashSet<u64> =
            self.clips.iter().filter(|c| targeted(self, c) && c.start < t - EPS && c.end() > t + EPS).map(|c| c.link).collect();
        if cut_groups.is_empty() {
            return false;
        }
        if record {
            self.begin_edit("Split");
        }
        let mut new_link: HashMap<u64, u64> = HashMap::new();
        for g in &cut_groups {
            let id = self.new_id();
            new_link.insert(*g, id);
        }
        let mut added = Vec::new();
        for i in 0..self.clips.len() {
            let c = self.clips[i].clone();
            if !cut_groups.contains(&c.link) || !targeted(self, &c) {
                continue;
            }
            let nl = new_link[&c.link];
            if c.start >= t - EPS {
                self.clips[i].link = nl;
            } else if c.end() > t + EPS {
                let left = t - c.start;
                let mut right = c.clone();
                right.start = t;
                right.in_point = c.piece_in(t, c.end());
                right.dur -= left;
                right.link = nl;
                self.clips[i].dur = left;
                self.clips[i].in_point = c.piece_in(c.start, t);
                added.push(right);
            }
        }
        for mut c in added {
            c.id = self.new_id();
            self.clips.push(c);
        }
        true
    }

    /// Removes everything between `a` and `b` on the tracks that follow cuts
    /// (cut at both ends first; locked tracks stay). `close`: everything after
    /// moves back to close the gap (captions, titles, markers too); else the
    /// gap stays (lift). One undo step; returns how many clips went.
    pub fn delete_range(&mut self, a: f64, b: f64, close: bool) -> usize {
        let (a, b) = (self.snap_frame(a.max(0.0)), self.snap_frame(b));
        if b - a < EPS {
            return 0;
        }
        let before = self.snapshot(if close { "Delete In to Out" } else { "Lift In to Out" });
        self.split_all_inner(a, None, false);
        self.split_all_inner(b, None, false);
        let gone: Vec<u64> = self.clips.iter().filter(|c| !self.is_locked(c) && self.follows_cuts(c.track) && c.start >= a - EPS && c.end() <= b + EPS).map(|c| c.id).collect();
        let pre = self.clips.clone();
        self.clips.retain(|c| !gone.contains(&c.id));
        if !close {
            // Lifted: the captions of what went go too (the rest stay put).
            self.follow_clips(&pre);
        }
        if close {
            if let Some((moving, d)) = self.gap_pull(a, b) {
                for c in self.clips.iter_mut().filter(|c| moving.contains(&c.id)) {
                    c.start -= d;
                }
                self.shift_marks_after(b, d);
            }
        }
        self.selected.clear();
        self.update_duration();
        self.commit(before);
        gone.len()
    }

    /// Closes every empty stretch on track `t` (between its clips): what comes
    /// after moves back, as ripple delete does. One undo step; returns how many gaps closed.
    pub fn close_gaps(&mut self, t: usize) -> usize {
        let before = self.snapshot("Close gaps");
        let mut closed = 0;
        loop {
            let mut spans: Vec<(f64, f64)> = self.clips.iter().filter(|c| c.track == t).map(|c| (c.start, c.end())).collect();
            spans.sort_by(|x, y| x.0.total_cmp(&y.0));
            // The first gap (from the left) that can still close.
            let mut done = true;
            let mut end = 0.0f64;
            for (s, e) in spans {
                if s > end + EPS {
                    if let Some((moving, d)) = self.gap_pull(end, s) {
                        if d > EPS {
                            for c in self.clips.iter_mut().filter(|c| moving.contains(&c.id)) {
                                c.start -= d;
                            }
                            self.shift_marks_after(s, d);
                            closed += 1;
                            done = false;
                            break;
                        }
                    }
                }
                end = end.max(e);
            }
            if done || closed > 10_000 {
                break;
            }
        }
        if closed > 0 {
            self.update_duration();
            self.commit(before);
        }
        closed
    }

    /// Deletes clips (whole groups) and closes the gaps: everything after a
    /// deleted stretch moves back by its length, as far as what stays on each
    /// track allows. Locked clips stay.
    pub fn ripple_delete(&mut self, ids: &[u64]) -> usize {
        let ids: Vec<u64> = self.whole_groups(ids).into_iter().filter(|id| self.clip(*id).is_some_and(|c| !self.is_locked(c))).collect();
        let spans: Vec<(f64, f64)> = self.clips.iter().filter(|c| ids.contains(&c.id)).map(|c| (c.start, c.end())).collect();
        if spans.is_empty() {
            return 0;
        }
        self.begin_edit(&format!("Ripple delete {} clip(s)", ids.len()));
        self.clips.retain(|c| !ids.contains(&c.id));
        self.close_spans(spans);
        self.selected.clear();
        self.update_duration();
        ids.len()
    }

    /// Closes the stretches `spans` (clips just taken out there): everything
    /// after each moves back by its length, as far as what stays on each
    /// track allows (marks and markers with it).
    pub(crate) fn close_spans(&mut self, mut spans: Vec<(f64, f64)>) {
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (a, b) in spans {
            match merged.last_mut() {
                Some(last) if a <= last.1 + EPS => last.1 = last.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        // Right to left, so earlier gaps also pull in what later ones moved.
        for &(a, b) in merged.iter().rev() {
            if let Some((moving, d)) = self.gap_pull(a, b) {
                for c in self.clips.iter_mut().filter(|c| moving.contains(&c.id)) {
                    c.start -= d;
                }
                self.shift_marks_after(b, d);
            }
        }
    }

    /// What closing the empty stretch [a, b) moves, and how far: every linked
    /// group starting at or after b (without locked clips), as far as what
    /// stays behind allows.
    fn gap_pull(&self, a: f64, b: f64) -> Option<(HashSet<u64>, f64)> {
        let mut group_start: HashMap<u64, f64> = HashMap::new();
        let mut group_locked: HashSet<u64> = HashSet::new();
        for c in &self.clips {
            let e = group_start.entry(c.link).or_insert(c.start);
            *e = e.min(c.start);
            if self.is_locked(c) {
                group_locked.insert(c.link);
            }
        }
        let moving: HashSet<u64> =
            self.clips.iter().filter(|c| group_start[&c.link] >= b - EPS && !group_locked.contains(&c.link)).map(|c| c.id).collect();
        let mut d = b - a;
        for m in self.clips.iter().filter(|c| moving.contains(&c.id)) {
            d = d.min(m.start);
            for o in self.clips.iter().filter(|o| !moving.contains(&o.id) && o.track == m.track && o.end() <= m.start + EPS) {
                d = d.min(m.start - o.end());
            }
        }
        (!moving.is_empty() && d > EPS).then_some((moving, d))
    }

    /// Markers and In / Out from `b` on move back by `d`.
    /// Everything timed on the timeline follows a ripple: what starts at or
    /// after b moves back by d; what sat wholly in the closed stretch
    /// [b - d, b) goes (its clips are gone). Markers, In / Out, captions,
    /// titles, flagged areas, and the level points and ducks of unlocked tracks.
    fn shift_marks_after(&mut self, b: f64, d: f64) {
        let a = b - d;
        let mv = |t: f64| if t >= b - EPS { t - d } else { t };
        let inside = |s: f64, e: f64| s >= a - EPS && e <= b + EPS;
        for m in self.markers.iter_mut().filter(|m| m.t >= b - EPS) {
            m.t -= d;
        }
        for m in [&mut self.mark_in, &mut self.mark_out].into_iter().flatten() {
            if *m >= b - EPS {
                *m -= d;
            }
        }
        self.captions.retain(|c| !inside(c.start, c.end));
        for c in &mut self.captions {
            (c.start, c.end) = (mv(c.start), mv(c.end));
        }
        self.titles.retain(|t| !inside(t.start, t.end));
        for t in &mut self.titles {
            (t.start, t.end) = (mv(t.start), mv(t.end));
        }
        for h in &mut self.highlights {
            (h.start, h.end) = (mv(h.start), mv(h.end));
        }
        self.areas.retain(|q| !inside(q.start, q.end));
        for q in &mut self.areas {
            (q.start, q.end) = (mv(q.start), mv(q.end));
        }
        for t in self.tracks.iter_mut().filter(|t| !t.locked) {
            t.levels.retain(|p| !(p.0 >= a - EPS && p.0 < b - EPS));
            for p in &mut t.levels {
                p.0 = mv(p.0);
            }
            t.ducks.retain(|du| !inside(du.start, du.end));
            for du in &mut t.ducks {
                (du.start, du.end) = (mv(du.start), mv(du.end));
            }
            // Placed effects: those on what went go with it, the rest move along.
            t.fx.retain(|g| !inside(g.start, g.end));
            for g in &mut t.fx {
                (g.start, g.end) = (mv(g.start), mv(g.end));
            }
        }
    }

    /// Empty stretches with media after them that can really be closed:
    /// (track, start, end). Nothing to the right of a track's last clip.
    pub fn closable_gaps(&self) -> Vec<(usize, f64, f64)> {
        let reach = self.frame() * 1.01;
        let mut known: HashMap<(u64, u64), bool> = HashMap::new();
        let mut out = Vec::new();
        for track in 0..self.tracks.len() {
            let mut spans: Vec<(f64, f64)> = self.clips.iter().filter(|c| c.track == track).map(|c| (c.start, c.end())).collect();
            spans.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut at = 0.0_f64;
            for (a, b) in spans {
                if a - at > reach && *known.entry((at.to_bits(), a.to_bits())).or_insert_with(|| self.gap_pull(at, a).is_some()) {
                    out.push((track, at, a));
                }
                at = at.max(b);
            }
        }
        out
    }

    /// Closes the empty stretch [a, b): everything after it moves back, and
    /// so do the markers and In / Out after it.
    pub fn close_gap(&mut self, a: f64, b: f64) -> bool {
        let Some((moving, d)) = self.gap_pull(a, b) else { return false };
        self.begin_edit("Close gap");
        for c in self.clips.iter_mut().filter(|c| moving.contains(&c.id)) {
            c.start -= d;
        }
        self.shift_marks_after(b, d);
        self.update_duration();
        true
    }

    // ----- linking, copying, duplicating -----------------------------------

    /// Joins the clips' groups into one group.
    pub fn link(&mut self, ids: &[u64]) -> bool {
        let groups: HashSet<u64> = self.clips.iter().filter(|c| ids.contains(&c.id)).map(|c| c.link).collect();
        if groups.len() < 2 {
            return false;
        }
        self.begin_edit("Link clips");
        let g = self.new_id();
        for c in self.clips.iter_mut().filter(|c| groups.contains(&c.link)) {
            c.link = g;
        }
        true
    }

    /// Every clip becomes its own group.
    pub fn unlink(&mut self, ids: &[u64]) -> bool {
        let targets: Vec<u64> = self.whole_groups(ids);
        if targets.len() < 2 {
            return false;
        }
        self.begin_edit("Unlink clips");
        for id in targets {
            let g = self.new_id();
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == id) {
                c.link = g;
            }
        }
        true
    }

    /// Track position of `track` within its kind (V1 / A1 = 0).
    pub fn track_pos(&self, track: usize) -> usize {
        let kind = self.tracks[track].kind;
        self.tracks_of(kind).iter().position(|t| *t == track).unwrap_or(0)
    }

    /// Whole groups of the selection, for copying (in time order).
    pub fn copy_groups(&self, ids: &[u64]) -> Vec<Copied> {
        let ids = self.whole_groups(ids);
        let mut v: Vec<Copied> = self.clips.iter().filter(|c| ids.contains(&c.id)).map(|c| Copied { clip: c.clone(), pos: self.track_pos(c.track) }).collect();
        v.sort_by(|a, b| a.clip.start.total_cmp(&b.clip.start));
        v
    }

    /// Pastes copied clips so the earliest starts at `at`, keeping their
    /// tracks and spacing (links stay within the copy). Nothing existing
    /// moves: if their tracks are busy there, they go that many tracks
    /// further along (new ones made as needed), else at the end of the edit.
    pub fn paste(&mut self, copied: &[Copied], at: f64, label: &str) -> Vec<u64> {
        let Some(a) = copied.iter().map(|c| c.clip.start).reduce(f64::min) else { return Vec::new() };
        let at = self.snap_frame(at.max(0.0));
        let none = HashSet::new();
        let fits = |e: &Editor, at: f64, shift: usize| {
            copied.iter().all(|c| match e.tracks_of(c.clip.kind).get(c.pos + shift) {
                Some(&t) => !e.tracks[t].locked && e.conflict(t, c.clip.start - a + at, c.clip.end() - a + at, &none).is_none(),
                None => true,
            })
        };
        let (at, shift) = match (0..8).find(|&k| fits(self, at, k)) {
            Some(k) => (at, k),
            None => (self.content_end(), 0),
        };
        self.begin_edit(label);
        for c in copied {
            while self.tracks_of(c.clip.kind).len() <= c.pos + shift {
                self.add_track(c.clip.kind, "");
            }
        }
        let mut new_link: HashMap<u64, u64> = HashMap::new();
        let mut out = Vec::new();
        for c in copied {
            let track = self.tracks_of(c.clip.kind)[c.pos + shift];
            let link = match new_link.get(&c.clip.link) {
                Some(l) => *l,
                None => {
                    let l = self.new_id();
                    new_link.insert(c.clip.link, l);
                    l
                }
            };
            let id = self.new_id();
            self.clips.push(Clip { id, link, track, start: c.clip.start - a + at, ..c.clip.clone() });
            out.push(id);
        }
        self.selected = out.clone();
        self.update_duration();
        out
    }

    /// Copies of the selected groups right after them on the same tracks; if
    /// that's taken, after the end of the edit.
    pub fn duplicate(&mut self, ids: &[u64]) -> Vec<u64> {
        let copied = self.copy_groups(ids);
        let Some(b) = copied.iter().map(|c| c.clip.end()).reduce(f64::max) else { return Vec::new() };
        self.paste(&copied, b, "Duplicate")
    }

    /// Deletes clips (whole groups, not on locked tracks), leaving gaps.
    pub fn delete_clips(&mut self, ids: &[u64]) -> usize {
        let ids: Vec<u64> = self.whole_groups(ids).into_iter().filter(|id| self.clip(*id).is_some_and(|c| !self.is_locked(c))).collect();
        if ids.is_empty() {
            return 0;
        }
        self.begin_edit(&format!("Delete {} clip(s)", ids.len()));
        let before = self.clips.clone();
        self.clips.retain(|c| !ids.contains(&c.id));
        // Their captions go with them.
        self.follow_clips(&before);
        self.selected.retain(|s| !ids.contains(s));
        self.update_duration();
        ids.len()
    }

    // ----- markers, In / Out, navigation -------------------------------------

    /// Adds a marker at `t` (or removes the one already there).
    pub fn toggle_marker(&mut self, t: f64) -> bool {
        let t = self.snap_frame(t.max(0.0));
        let half = self.frame() / 2.0;
        self.begin_edit("Marker");
        if let Some(i) = self.markers.iter().position(|m| (m.t - t).abs() <= half) {
            self.markers.remove(i);
            return false;
        }
        let name = format!("Marker {}", self.markers.len() + 1);
        self.markers.push(Marker { t, name, kind: MarkerKind::Editor });
        self.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
        true
    }

    /// Adds a marker of `kind` at `t` (no undo step: the caller records one).
    pub fn push_marker(&mut self, t: f64, name: &str, kind: MarkerKind) {
        let t = self.snap_frame(t.max(0.0));
        let half = self.frame() / 2.0;
        if self.markers.iter().any(|m| (m.t - t).abs() <= half && m.kind == kind) {
            return;
        }
        self.markers.push(Marker { t, name: name.to_string(), kind });
        self.markers.sort_by(|a, b| a.t.total_cmp(&b.t));
    }

    /// A chapter at `t` (undoable). The first chapter of a video is "Intro" at 0:00.
    /// Its index in `markers` (also when one was there already).
    pub fn add_chapter(&mut self, t: f64) -> Option<usize> {
        self.begin_edit("Add chapter");
        if !self.markers.iter().any(|m| m.kind == MarkerKind::Chapter) && t > 0.5 {
            self.push_marker(0.0, "Intro", MarkerKind::Chapter);
        }
        let n = self.markers.iter().filter(|m| m.kind == MarkerKind::Chapter).count() + 1;
        let name = if t <= 0.5 { "Intro".to_string() } else { format!("Chapter {n}") };
        self.push_marker(t, &name, MarkerKind::Chapter);
        let (t, half) = (self.snap_frame(t.max(0.0)), self.frame() / 2.0);
        self.markers.iter().position(|m| m.kind == MarkerKind::Chapter && (m.t - t).abs() <= half)
    }

    /// Opens the small box that names marker `i` (at x, y on the screen),
    /// its current name selected, ready to type over.
    pub fn name_marker(&mut self, i: usize, x: i32, y: i32) {
        let Some(name) = self.markers.get(i).map(|m| m.name.clone()) else { return };
        self.naming_field.set(&name);
        self.naming_field.select_all();
        self.naming_field.focused = true;
        self.marker_naming = Some((x, y, i));
    }

    /// Changes marker `i`'s kind (undoable).
    pub fn set_marker_kind(&mut self, i: usize, kind: MarkerKind) {
        if self.markers.get(i).is_some_and(|m| m.kind != kind) {
            self.begin_edit("Marker kind");
            self.markers[i].kind = kind;
        }
    }

    /// Nearest marker after (or before) `t`.
    /// Rename marker `i` (undoable).
    pub fn rename_marker(&mut self, i: usize, name: &str) -> bool {
        if i >= self.markers.len() || self.markers[i].name == name {
            return false;
        }
        self.begin_edit("Rename marker");
        self.markers[i].name = name.to_string();
        true
    }

    /// Remove marker `i` (undoable).
    pub fn remove_marker(&mut self, i: usize) -> bool {
        if i >= self.markers.len() {
            return false;
        }
        self.begin_edit("Remove marker");
        self.markers.remove(i);
        true
    }

    pub fn marker_near(&self, t: f64, forward: bool) -> Option<f64> {
        let half = self.frame() / 2.0;
        let ts = self.markers.iter().map(|m| m.t);
        if forward {
            ts.filter(|m| *m > t + half).reduce(f64::min)
        } else {
            ts.filter(|m| *m < t - half).reduce(f64::max)
        }
    }

    /// Nearest clip edge after (or before) `t`.
    pub fn edge_near(&self, t: f64, forward: bool) -> Option<f64> {
        let half = self.frame() / 2.0;
        let edges = self.clips.iter().flat_map(|c| [c.start, c.end()]);
        if forward {
            edges.filter(|e| *e > t + half).reduce(f64::min)
        } else {
            edges.filter(|e| *e < t - half).reduce(f64::max)
        }
    }

    /// Sets In; Out stays at least MIN_SPAN after it (it moves if needed).
    pub fn set_mark_in(&mut self, t: f64) {
        let t = self.snap_frame(t.max(0.0));
        self.mark_in = Some(t);
        if self.mark_out.is_some_and(|o| o < t + MIN_SPAN) {
            self.mark_out = Some(t + MIN_SPAN);
        }
    }

    /// Sets Out; In stays at least MIN_SPAN before it (it moves if needed).
    pub fn set_mark_out(&mut self, t: f64) {
        let t = self.snap_frame(t.max(MIN_SPAN));
        self.mark_out = Some(t);
        if self.mark_in.is_some_and(|i| i > t - MIN_SPAN) {
            self.mark_in = Some((t - MIN_SPAN).max(0.0));
        }
    }

    /// The In..Out range (the whole edit without marks).
    pub fn in_out(&self) -> (f64, f64) {
        let dur = self.program_duration();
        let a = self.mark_in.unwrap_or(0.0).max(0.0);
        let b = self.mark_out.unwrap_or(dur).min(dur);
        if b > a + EPS {
            (a, b)
        } else {
            (0.0, dur)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::*;
    use super::*;

    /// Everything marked on a clip follows it when it is dragged: quiet and cut
    /// areas, markers, highlights, volume zones, level points and placed
    /// effects (the first chapter stays at 0, marks elsewhere stay put), all
    /// in one undo step. Deleting the clip takes its areas and markers with it.
    #[test]
    fn marks_follow_their_media() {
        use crate::app::editor::areas::{Area, MarkKind};
        use crate::app::fxregion::{FxRegion, RegionFx};
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        let b = add(&mut e, 1, 10.0);
        assert!(e.insert_media(a, 0.0, None));
        assert!(e.insert_media(b, 10.0, None));
        let atrack = e.clips.iter().find(|c| c.kind == TrackKind::Audio && c.media == b).unwrap().track;
        let area = |kind, s: f64, en: f64| Area { start: s, end: en, remove: true, kind, label: String::new(), edited: false, tr: None };
        e.areas = vec![area(MarkKind::Quiet, 2.0, 3.0), area(MarkKind::Quiet, 12.0, 13.0), area(MarkKind::Cut, 15.0, 16.0)];
        e.markers = vec![
            Marker { t: 0.0, name: "Intro".into(), kind: MarkerKind::Chapter },
            Marker { t: 11.0, name: "Foul".into(), kind: MarkerKind::Foul },
            Marker { t: 14.0, name: "Part 2".into(), kind: MarkerKind::Chapter },
            Marker { t: 17.0, name: "Look".into(), kind: MarkerKind::Editor },
        ];
        e.highlights.push(crate::app::highlights::Highlight { id: 1, name: "H".into(), clips: Vec::new(), len: 1.0, start: 18.0, end: 19.0 });
        e.tracks[atrack].ducks.push(crate::app::audio::Duck { start: 12.5, end: 13.5, db: -6.0, fade_in: 0.1, fade_out: 0.1 });
        e.tracks[atrack].levels.push((16.5, 0.5));
        e.tracks[atrack].fx.push(FxRegion::new("fx", 14.0, 1.0, RegionFx::Audio(crate::app::audiofx::AudioFx::default())));
        // Drag b (picture and sound) 20 s later.
        let group: Vec<Clip> = e.clips.iter().filter(|c| c.media == b).cloned().collect();
        e.begin_drag(crate::app::editor::DragKind::Move { kind: TrackKind::Video }, group, (0, 0), None, 0);
        e.update_drag(20.0, 0, 0.0);
        assert!(e.end_drag().is_some());
        let spans: Vec<(f64, f64)> = e.areas.iter().map(|q| (q.start, q.end)).collect();
        assert_eq!(spans, vec![(2.0, 3.0), (32.0, 33.0), (35.0, 36.0)], "areas on b moved with it, a's stayed");
        let ts: Vec<f64> = e.markers.iter().map(|m| m.t).collect();
        assert_eq!(ts, vec![0.0, 31.0, 34.0, 37.0], "markers moved, the first chapter stayed at 0");
        assert_eq!((e.highlights[0].start, e.highlights[0].end), (38.0, 39.0));
        assert_eq!((e.tracks[atrack].ducks[0].start, e.tracks[atrack].ducks[0].end), (32.5, 33.5), "volume zone");
        assert_eq!(e.tracks[atrack].levels, vec![(36.5, 0.5)], "level point");
        assert_eq!(e.tracks[atrack].fx[0].start, 34.0, "placed effect");
        // One undo puts it all back.
        e.undo();
        assert_eq!(e.areas[1].start, 12.0);
        assert_eq!(e.markers[1].t, 11.0);
        // Deleting b: its areas and markers go, chapters stay, a's are untouched.
        let ids: Vec<u64> = e.clips.iter().filter(|c| c.media == b).map(|c| c.id).collect();
        e.delete_clips(&ids);
        let spans: Vec<(f64, f64)> = e.areas.iter().map(|q| (q.start, q.end)).collect();
        assert_eq!(spans, vec![(2.0, 3.0)]);
        let names: Vec<&str> = e.markers.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Intro", "Part 2"]);
    }

    /// Moving clips places them as dropping a file does: never onto the
    /// Titles track (a new video track instead), in between clips (the rest
    /// moves later), Ctrl onto a free track, Alt cutting at the drop point.
    #[test]
    fn moving_places_like_dropping() {
        let setup = || {
            let mut e = Editor::default();
            let a = add(&mut e, 1, 10.0);
            let b = add(&mut e, 1, 4.0);
            assert!(e.insert_media(a, 0.0, None));
            assert!(e.insert_media(b, 20.0, None));
            (e, a, b)
        };
        let drag = |e: &mut Editor, b: u64, dt: f64, dtrack: i64, place: crate::app::editor::Place| {
            let group: Vec<Clip> = e.clips.iter().filter(|c| c.media == b).cloned().collect();
            let vt = group.iter().find(|c| c.kind == TrackKind::Video).unwrap().track;
            e.begin_drag(crate::app::editor::DragKind::Move { kind: TrackKind::Video }, group, (0, 0), Some(vt), 0);
            e.place = place;
            e.update_drag(dt, dtrack, 0.0);
            e.end_drag()
        };
        let span = |e: &Editor, m: u64| -> Vec<(usize, f64, f64)> { e.clips.iter().filter(|c| c.media == m && c.kind == TrackKind::Video).map(|c| (c.track, c.start, c.end())).collect() };
        let plain = crate::app::editor::Place::default();
        // Into a's first part: in before it, a moves 4 s later.
        let (mut e, a, b) = setup();
        let vt = span(&e, a)[0].0;
        assert!(drag(&mut e, b, -17.0, 0, plain).is_some());
        assert_eq!(span(&e, b), vec![(vt, 0.0, 4.0)]);
        assert_eq!(span(&e, a), vec![(vt, 4.0, 14.0)]);
        assert!(e.clips.iter().filter(|c| c.media == b).all(|c| (c.start - 0.0).abs() < 1e-9), "its sound went with it");
        // Up onto Titles: a new video track (never the Titles track).
        let (mut e, a, b) = setup();
        let titles = e.tracks.iter().position(|t| t.titles).unwrap();
        let vt = span(&e, b)[0].0;
        let n = e.tracks.len();
        drag(&mut e, b, 0.0, titles as i64 - vt as i64, plain);
        assert_eq!(e.tracks.len(), n + 1, "a new track");
        let (t, ..) = span(&e, b)[0];
        assert!(!e.tracks[t].titles && e.tracks[t].kind == TrackKind::Video);
        assert_ne!(t, span(&e, a)[0].0);
        // Ctrl onto a: a free (here new) track, a stays.
        let (mut e, a, b) = setup();
        drag(&mut e, b, -17.0, 0, crate::app::editor::Place { new_track: true, split_insert: false });
        assert_eq!(span(&e, a)[0].1, 0.0, "nothing moved out of the way");
        let (t, s0, _) = span(&e, b)[0];
        assert_ne!(t, span(&e, a)[0].0);
        assert!((s0 - 3.0).abs() < 1e-9);
        // Alt: a is cut at 3 s and its second part moves 4 s later.
        let (mut e, a, b) = setup();
        drag(&mut e, b, -17.0, 0, crate::app::editor::Place { new_track: false, split_insert: true });
        let mut parts = span(&e, a);
        parts.sort_by(|x, y| x.1.total_cmp(&y.1));
        assert_eq!(parts.iter().map(|p| (p.1, p.2)).collect::<Vec<_>>(), vec![(0.0, 3.0), (7.0, 14.0)]);
        assert_eq!(span(&e, b)[0].1, 3.0);
        // One undo puts the Alt move back.
        e.undo();
        assert_eq!(span(&e, a).len(), 1);
    }

    /// A moved clip leaves no hole: what followed it closes up, so a small
    /// drag changes nothing and the clips after it keep their order.
    #[test]
    fn moving_closes_up_behind() {
        let mut e = Editor::default();
        let ids: Vec<u64> = (0..3).map(|_| add(&mut e, 1, 4.0)).collect();
        for (k, m) in ids.iter().enumerate() {
            assert!(e.insert_media(*m, 4.0 * k as f64, None));
        }
        let start = |e: &Editor, m: u64| e.clips.iter().find(|c| c.media == m && c.kind == TrackKind::Video).unwrap().start;
        let drag = |e: &mut Editor, m: u64, dt: f64| {
            let group: Vec<Clip> = e.clips.iter().filter(|c| c.media == m).cloned().collect();
            e.begin_drag(crate::app::editor::DragKind::Move { kind: TrackKind::Video }, group, (0, 0), None, 0);
            e.update_drag(dt, 0, 0.0);
            e.end_drag()
        };
        // A nudge of the middle clip: everything stays where it was.
        drag(&mut e, ids[1], 0.3);
        assert_eq!(ids.iter().map(|m| start(&e, *m)).collect::<Vec<_>>(), vec![0.0, 4.0, 8.0]);
        // The middle clip to the end: the last one moves up into its place.
        drag(&mut e, ids[1], 10.0);
        assert_eq!(start(&e, ids[2]), 4.0);
        assert_eq!(start(&e, ids[1]), 14.0);
        assert!(e.clips.iter().filter(|c| c.media == ids[2]).all(|c| c.start == 4.0), "its sound came along");
    }

    /// Alt+drop of a sound effect: on the channel, heard on all its clips
    /// (the mixer gets it as a whole-clip effect), saved with the project.
    #[test]
    fn channel_effects_cover_every_clip() {
        let mut e = Editor::default();
        let a = add(&mut e, 1, 4.0);
        let b = add(&mut e, 1, 4.0);
        assert!(e.insert_media(a, 0.0, None));
        assert!(e.insert_media(b, 4.0, None));
        for m in [a, b] {
            e.audio.insert_pcm(m, 1, std::sync::Arc::new(crate::media::audio::Pcm::from_samples(48_000, vec![0i16; 48_000 * 8])));
        }
        let ca = e.clips.iter().find(|c| c.media == a && c.kind == TrackKind::Audio).unwrap().clone();
        let r = e.channel_effect("a_highpass", ca.id);
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(e.tracks[ca.track].cfx.highpass, Some(80.0));
        assert!(e.clips.iter().all(|c| c.afx.highpass.is_none()), "not on the clips themselves");
        // Every audio clip of the channel gets it (a later one too).
        let clips = e.played_clips();
        let srcs = e.sources_for(&clips);
        let on: Vec<bool> = srcs.iter().filter(|s| s.track == ca.track).map(|s| s.regions.iter().any(|g| g.fx.highpass == Some(80.0) && g.r.fade_in == 0.0)).collect();
        assert_eq!(on, vec![true, true]);
        // Kept in the project file.
        let text = e.project_text(None, false);
        let mut f = Editor::default();
        f.load_project_text(&text, None).unwrap();
        assert_eq!(f.tracks[ca.track].cfx.highpass, Some(80.0));
        // One undo takes it off.
        e.undo();
        assert!(e.tracks[ca.track].cfx.is_empty());
    }

    /// Measured quiet levels move with the voice: changing a setting after a
    /// move marks the quiet areas where the voice now is, not where it was.
    #[test]
    fn quiet_levels_follow_a_moved_voice() {
        use crate::app::quiet::ClipLevels;
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        assert!(e.insert_media(a, 0.0, None));
        // Talking for the first 4 s, then quiet (levels per 20 ms).
        let levels: Vec<f32> = (0..500).map(|i| if i < 200 { -20.0 } else { -80.0 }).collect();
        e.quiet.levels = Some((e.voice_sig(), vec![ClipLevels { start: 0.0, levels }]));
        e.remark_quiet();
        let first = e.areas.iter().map(|q| q.start).fold(f64::MAX, f64::min);
        assert!(first > 3.0 && first < 5.0, "quiet after the talking: {first}");
        let group: Vec<Clip> = e.clips.iter().filter(|c| c.media == a).cloned().collect();
        e.begin_drag(crate::app::editor::DragKind::Move { kind: TrackKind::Video }, group, (0, 0), None, 0);
        e.update_drag(30.0, 0, 0.0);
        e.end_drag();
        assert!(e.quiet_levels_current(), "the levels moved with the clip");
        e.remark_quiet();
        let first = e.areas.iter().filter(|q| q.start > 30.0).map(|q| q.start).fold(f64::MAX, f64::min);
        assert!(first > 33.0 && first < 35.0, "re-marked where the voice is now: {first}");
    }

    /// Placed effects belong to the clip under them: deleting it removes them,
    /// moving it takes them along, ripple delete removes and shifts them.
    #[test]
    fn placed_effects_go_with_their_clip() {
        use crate::app::fxregion::{FxRegion, RegionFx};
        let mut e = Editor::default();
        let a = add(&mut e, 1, 4.0);
        let b = add(&mut e, 1, 4.0);
        assert!(e.insert_media(a, 0.0, None));
        assert!(e.insert_media(b, 4.0, None));
        let audio_track = e.clips.iter().find(|c| c.kind == TrackKind::Audio && c.media == a).unwrap().track;
        let fx = || RegionFx::Audio(crate::app::audiofx::AudioFx::default());
        e.tracks[audio_track].fx.push(FxRegion::new("on a", 1.0, 2.0, fx()));
        e.tracks[audio_track].fx.push(FxRegion::new("on b", 5.0, 2.0, fx()));
        // Ripple delete a: its effect goes, b's moves back 4 s with b.
        let ga: Vec<u64> = e.clips.iter().filter(|c| c.media == a).map(|c| c.id).collect();
        e.ripple_delete(&ga);
        let left: Vec<(String, f64)> = e.tracks.iter().flat_map(|t| t.fx.iter().map(|g| (g.label.clone(), g.start))).collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0].0, "on b");
        assert!((left[0].1 - 1.0).abs() < 1e-6, "moved with b: {left:?}");
        // Plain delete of b: its effect goes too.
        let gb: Vec<u64> = e.clips.iter().filter(|c| c.media == b).map(|c| c.id).collect();
        e.delete_clips(&gb);
        assert!(e.tracks.iter().all(|t| t.fx.is_empty()), "nothing left behind");
    }

    /// Replace media: the linked picture and sound play the new file, in
    /// place, shortened to fit; one undo step brings the old file back.
    #[test]
    fn replace_media_keeps_the_place() {
        let mut e = Editor::default();
        let a = add(&mut e, 2, 10.0);
        let b = add(&mut e, 1, 4.0);
        assert!(e.insert_media(a, 2.0, None));
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        assert!(e.replace_candidates(v.id).contains(&b));
        let msg = e.replace_media(v.id, b).unwrap();
        assert!(msg.contains("removed"), "{msg}");
        let now: Vec<&Clip> = e.clips.iter().filter(|c| c.media == b).collect();
        assert_eq!(now.len(), 2, "picture and the one sound");
        assert!(now.iter().all(|c| (c.start - 2.0).abs() < 1e-9 && c.dur <= 4.0 + 1e-9));
        assert_eq!(e.clips.len(), 2, "the second sound had nothing to play");
        e.undo();
        assert_eq!(e.clips.iter().filter(|c| c.media == a).count(), 3);
    }

    /// Two 4 s files back to back on V1/A1 (each linked video + audio).
    fn two_clips() -> (Editor, u64, u64) {
        let mut e = Editor::default();
        let a = add(&mut e, 1, 4.0);
        let b = add(&mut e, 1, 4.0);
        e.insert_media(a, 0.0, None);
        let ga = e.selected.clone();
        e.insert_media(b, 4.0, None);
        let gb = e.selected.clone();
        let va = ga.iter().copied().find(|id| e.clip(*id).unwrap().kind == TrackKind::Video).unwrap();
        let vb = gb.iter().copied().find(|id| e.clip(*id).unwrap().kind == TrackKind::Video).unwrap();
        (e, va, vb)
    }

    #[test]
    fn reversed_clips_keep_each_moment_through_splits_and_trims() {
        let (mut e, va, _) = two_clips();
        let link = e.clip(va).unwrap().link;
        e.set_reverse(va, true);
        assert!(e.clips.iter().filter(|c| c.link == link).all(|c| c.reverse), "the linked sound turns too");
        let c = e.clip(va).unwrap().clone();
        assert!((c.src_at(0.0) - 4.0).abs() < 1e-3 && (c.src_at(3.0) - 1.0).abs() < 1e-3, "the footage's end first");
        assert!((c.t_at(c.src_at(2.5)) - 2.5).abs() < 1e-6);
        let shows = |e: &Editor, t: f64| e.clips.iter().find(|x| x.kind == TrackKind::Video && x.start <= t && x.end() > t).map(|x| x.src_at(t)).unwrap();
        let times = [0.25, 1.5, 3.5];
        let before: Vec<f64> = times.iter().map(|&t| shows(&e, t)).collect();
        assert!(e.split_all(1.0, None));
        let after: Vec<f64> = times.iter().map(|&t| shows(&e, t)).collect();
        assert!(before.iter().zip(&after).all(|(a, b)| (a - b).abs() < 1e-9), "split: {before:?} vs {after:?}");
        // Trim the right piece's start by 0.5 s and its end back by 1 s.
        let right = e.clips.iter().find(|x| x.kind == TrackKind::Video && (x.start - 1.0).abs() < 1e-9).unwrap().clone();
        e.apply_trim(std::slice::from_ref(&right), Edge::Left, 0.5);
        let r2 = e.clip(right.id).unwrap().clone();
        e.apply_trim(std::slice::from_ref(&r2), Edge::Right, -1.0);
        assert!((shows(&e, 2.0) - right.src_at(2.0)).abs() < 1e-9, "trims keep the rest in place");
        let r3 = e.clip(right.id).unwrap();
        assert!((r3.src_at(r3.end()) + 1e-4 - right.src_at(3.0) - 1e-4).abs() < 1e-9 && r3.room_after() > 0.99, "trimmed footage is room again");
        e.undo();
        e.undo();
        e.undo();
        assert!(!e.clip(va).unwrap().reverse, "undo plays it forwards again");
    }

    #[test]
    fn speed_changes_length_with_its_links() {
        let (mut e, va, vb) = two_clips();
        let link = e.clip(va).unwrap().link;
        // 2x: the same 4 s of footage in 2 s; the linked audio follows.
        e.set_speed(va, 2.0);
        assert_eq!(span(&e, va), (0.0, 2.0));
        assert!(e.clips.iter().filter(|c| c.link == link).all(|c| c.speed == 2.0 && round(c.dur) == 2.0));
        assert_eq!(round(e.clip(va).unwrap().src_at(1.0)), 2.0);
        // Back to 0.5x: it would be 8 s long, but the next clip at 4 s stops it.
        let msg = e.set_speed(va, 0.5);
        assert!(msg.contains("next clip"), "{msg}");
        assert_eq!(span(&e, va), (0.0, 4.0));
        assert_eq!(span(&e, vb), (4.0, 8.0), "the next clip doesn't move");
        // Freeze keeps the length and one source time.
        e.set_speed(va, 0.0);
        let c = e.clip(va).unwrap();
        assert_eq!((round(c.dur), c.src_at(0.0), c.src_at(3.0)), (4.0, c.in_point, c.in_point));
    }

    #[test]
    fn split_and_trim_follow_speed() {
        let (mut e, va, _) = two_clips();
        e.set_speed(va, 2.0); // 0..2 s on the timeline, footage 0..4 s
        assert!(e.split_at(va, 1.0));
        let right = e.clips.iter().find(|c| c.kind == TrackKind::Video && round(c.start) == 1.0).unwrap().clone();
        assert_eq!((round(right.in_point), round(right.dur)), (2.0, 1.0), "the right half starts 2 s into the footage");
        // Trimming its start forward by 0.5 s of timeline skips 1 s of footage.
        let d = e.apply_trim(std::slice::from_ref(&right), Edge::Left, 0.5);
        assert_eq!(round(d), 0.5);
        let r2 = e.clip(right.id).unwrap();
        assert_eq!((round(r2.start), round(r2.in_point), round(r2.dur)), (1.5, 3.0, 0.5));
        // Room is footage / speed: 3 s before it = 1.5 s of timeline, none after.
        assert_eq!((round(r2.room_before()), round(r2.room_after())), (1.5, 0.0));
    }

    #[test]
    fn varispeed_audio_reads_faster() {
        // A ramp: sample k holds k. At 2x, output frame i reads source frame 2i.
        let d: Vec<i16> = (0..2000).flat_map(|k| [k as i16, k as i16]).collect();
        let pcm = std::sync::Arc::new(crate::media::audio::Pcm::from_samples(48_000, d));
        let mut src = crate::app::audio::Source { pcm, start: 0, src_in: 100, len: 400, track: 0, fx: Default::default(), st: Default::default(), speed: 2.0, reverse: false, keep_pitch: false, grains: Vec::new(), regions: Vec::new(), env: Vec::new(), noise: None };
        let mut tmp = vec![0i16; 200];
        let mut out = vec![0f32; 200];
        src.read_fx(10, &mut tmp, &mut out);
        for i in 0..100 {
            let want = (100 + 2 * (10 + i)) as f32 / 32768.0;
            assert!((out[i * 2] - want).abs() < 1e-6, "frame {i}: {} vs {want}", out[i * 2] * 32768.0);
        }
        // Half speed interpolates between source frames.
        src.speed = 0.5;
        src.read_fx(1, &mut tmp, &mut out);
        assert!((out[0] * 32768.0 - 100.5).abs() < 1e-3, "{}", out[0] * 32768.0);
    }

    fn span(e: &Editor, id: u64) -> (f64, f64) {
        let c = e.clip(id).unwrap();
        (round(c.start), round(c.end()))
    }

    fn round(v: f64) -> f64 {
        (v * 1000.0).round() / 1000.0
    }

    #[test]
    fn moves_never_overlap() {
        let (mut e, va, vb) = two_clips();
        let orig = e.clips_of(&e.whole_groups(&[vb]));
        assert!(!e.apply_move(&orig, -1.0, TrackKind::Video, 0), "would overlap the first clip");
        assert_eq!(span(&e, vb), (4.0, 8.0));
        assert!(e.apply_move(&orig, 2.0, TrackKind::Video, 0));
        assert_eq!(span(&e, vb), (6.0, 10.0));
        assert_eq!(span(&e, va), (0.0, 4.0));
    }

    #[test]
    fn moving_to_another_track_of_the_same_kind() {
        let (mut e, _va, vb) = two_clips();
        let v1 = e.clip(vb).unwrap().track;
        let orig = e.clips_of(&e.whole_groups(&[vb]));
        // V2 is the row above V1 (one index lower). At 0:00 the linked audio
        // would land on A's audio: refused.
        assert!(!e.apply_move(&orig, -4.0, TrackKind::Video, -1));
        assert!(e.apply_move(&orig, 0.0, TrackKind::Video, -1));
        assert_eq!(e.clip(vb).unwrap().track, v1 - 1);
        assert_eq!(span(&e, vb), (4.0, 8.0));
        // audio of the group stays on its track kind
        assert!(e.clips.iter().filter(|c| c.link == e.clip(vb).unwrap().link).all(|c| e.tracks[c.track].kind == c.kind));
    }

    #[test]
    fn trim_is_limited_by_neighbours_and_source() {
        let (mut e, va, vb) = two_clips();
        let a = e.mates(e.clip(va).unwrap().link, Edge::Right, 4.0);
        // growing the end of A runs into B at once (and A has no more footage)
        assert_eq!(e.apply_trim(&a, Edge::Right, 1.0), 0.0);
        let d = e.apply_trim(&a, Edge::Right, -1.5);
        assert!((d + 1.5).abs() < 1e-9);
        assert_eq!(span(&e, va), (0.0, 2.5));
        let b = e.mates(e.clip(vb).unwrap().link, Edge::Left, 4.0);
        // B's start can't go before its footage starts
        assert_eq!(e.apply_trim(&b, Edge::Left, -1.0), 0.0);
        e.apply_trim(&b, Edge::Left, 1.0);
        let c = e.clip(vb).unwrap();
        assert_eq!((round(c.start), round(c.in_point), round(c.dur)), (5.0, 1.0, 3.0));
    }

    #[test]
    fn roll_moves_the_cut_and_slip_moves_the_footage() {
        let (mut e, va, vb) = two_clips();
        let (la, lb) = (e.clip(va).unwrap().link, e.clip(vb).unwrap().link);
        // make room: B starts 1 s into its footage
        let b = e.mates(lb, Edge::Left, 4.0);
        e.apply_trim(&b, Edge::Left, 1.0);
        let a = e.mates(la, Edge::Right, 4.0);
        e.apply_trim(&a, Edge::Right, -1.0); // A ends at 3, B starts at 5
        let b = e.mates(lb, Edge::Left, 5.0);
        e.apply_move(&b, -2.0, TrackKind::Video, 0); // B: 3..6, footage 1..4
        let left = e.mates(la, Edge::Right, 3.0);
        let right = e.mates(lb, Edge::Left, 3.0);
        let d = e.apply_roll(&left, &right, 0.5);
        assert!((d - 0.5).abs() < 1e-9);
        assert_eq!(span(&e, va), (0.0, 3.5));
        assert_eq!(span(&e, vb), (3.5, 6.0));
        // slip B: footage moves, the clip doesn't
        let g = e.clips_of(&e.whole_groups(&[vb]));
        let before = e.clip(vb).unwrap().in_point;
        let s = e.apply_slip(&g, 0.5);
        assert!((s - 0.5).abs() < 1e-9);
        assert_eq!(span(&e, vb), (3.5, 6.0));
        assert!((e.clip(vb).unwrap().in_point - (before - 0.5)).abs() < 1e-9);
    }

    #[test]
    fn ripple_delete_keeps_captions_titles_and_ducks_with_their_audio() {
        let mut ed = Editor::default();
        if !ed.tracks.iter().any(|t| t.kind == TrackKind::Audio) {
            ed.add_track(TrackKind::Audio, "A");
        }
        ed.captions = vec![
            crate::app::captions::Caption { start: 1.0, end: 2.0, text: "in the cut".into(), top: false, color: 0, check: false },
            crate::app::captions::Caption { start: 6.0, end: 7.0, text: "after".into(), top: false, color: 0, check: false },
        ];
        ed.titles = vec![crate::app::titles::Title { start: 6.5, end: 8.0, design: crate::app::design::builtin_presets()[0].clone() }];
        let ai = ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        ed.tracks[ai].ducks.push(crate::app::audio::Duck { start: 6.0, end: 7.5, db: -12.0, fade_in: 0.1, fade_out: 0.1 });
        ed.tracks[ai].levels.push((1.5, 0.5));
        ed.shift_marks_after(4.0, 4.0);
        assert_eq!(ed.captions.len(), 1, "the caption over the removed stretch went");
        assert_eq!((ed.captions[0].start, ed.captions[0].end), (2.0, 3.0));
        assert_eq!((ed.titles[0].start, ed.titles[0].end), (2.5, 4.0));
        assert_eq!((ed.tracks[ai].ducks[0].start, ed.tracks[ai].ducks[0].end), (2.0, 3.5));
        assert!(ed.tracks[ai].levels.is_empty(), "the level point in the removed stretch went");
    }

    #[test]
    fn in_out_range_deletes_lifts_and_gaps_close() {
        let mut e = Editor::default();
        let a = super::super::tests_support::add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let total = e.content_end();
        // Delete 2..5: 3 s shorter, one undo step.
        let n = e.delete_range(2.0, 5.0, true);
        assert!(n > 0);
        assert!((e.content_end() - (total - 3.0)).abs() < 0.05, "{} vs {}", e.content_end(), total);
        e.undo();
        assert!((e.content_end() - total).abs() < 0.05);
        // Lift 2..5: same length, a hole.
        e.delete_range(2.0, 5.0, false);
        assert!((e.content_end() - total).abs() < 0.05);
        let v = e.tracks.iter().position(|t| t.kind == TrackKind::Video && !t.titles).unwrap();
        assert!(!e.clips.iter().any(|c| c.track == v && c.start < 4.0 && c.end() > 3.0), "nothing in the lifted range");
        // Close the gap on that track: back to 3 s shorter.
        assert_eq!(e.close_gaps(v), 1);
        assert!((e.content_end() - (total - 3.0)).abs() < 0.05, "{}", e.content_end());
        e.undo();
        assert!((e.content_end() - total).abs() < 0.05, "close gaps is one step");
    }

    #[test]
    fn ripple_delete_closes_the_gap_and_moves_markers() {
        let (mut e, va, vb) = two_clips();
        e.toggle_marker(6.0);
        assert_eq!(e.ripple_delete(&[va]), 2, "video and its audio");
        assert_eq!(span(&e, vb), (0.0, 4.0));
        assert_eq!(e.markers[0].t, 2.0);
        assert!(e.undo().is_some());
        assert_eq!(span(&e, va), (0.0, 4.0));
    }

    #[test]
    fn gaps_can_be_closed() {
        let (mut e, _va, vb) = two_clips();
        let g = e.clips_of(&e.whole_groups(&[vb]));
        e.apply_move(&g, 3.0, TrackKind::Video, 0); // gap 4..7
        let gaps = e.closable_gaps();
        assert!(gaps.iter().any(|&(_, a, b)| round(a) == 4.0 && round(b) == 7.0), "{gaps:?}");
        assert!(e.close_gap(4.0, 7.0));
        assert_eq!(span(&e, vb), (4.0, 8.0));
        assert!(e.closable_gaps().is_empty());
    }

    #[test]
    fn split_makes_two_linked_groups_and_locks_are_respected() {
        let (mut e, va, _vb) = two_clips();
        let a1 = e.clip(va).unwrap().clone();
        let audio_track = e.clips.iter().find(|c| c.link == a1.link && c.kind == TrackKind::Audio).unwrap().track;
        e.tracks[audio_track].locked = true;
        assert!(e.split_all(2.0, None));
        let video_pieces = e.clips.iter().filter(|c| c.kind == TrackKind::Video && c.start < 4.0 - 1e-9).count();
        let audio_pieces = e.clips.iter().filter(|c| c.kind == TrackKind::Audio && c.start < 4.0 - 1e-9).count();
        assert_eq!((video_pieces, audio_pieces), (2, 1), "locked audio track not cut");
    }

    #[test]
    fn copy_paste_and_duplicate_never_overwrite() {
        let (mut e, va, vb) = two_clips();
        let copied = e.copy_groups(&[va]);
        // pasting at 0 collides on V1/A1: goes one track further along
        let ids = e.paste(&copied, 0.0, "Paste");
        assert_eq!(ids.len(), 2);
        let n = e.clip(ids[0]).unwrap();
        assert_eq!(round(n.start), 0.0);
        assert_ne!(n.track, e.clip(va).unwrap().track);
        let d = e.duplicate(&[vb]);
        assert_eq!(span(&e, d[0]), (8.0, 12.0));
    }

    #[test]
    fn chain_and_link() {
        let (mut e, va, vb) = two_clips();
        let chain = e.chain_of(va);
        assert!(chain.contains(&vb), "end to end clips form a chain");
        assert!(e.unlink(&[va]));
        let la = e.clip(va).unwrap().link;
        assert_eq!(e.whole_groups(&[va]), vec![va]);
        let audio = e.clips.iter().find(|c| c.kind == TrackKind::Audio && c.start == 0.0).unwrap().id;
        assert!(e.link(&[va, audio]));
        assert_ne!(e.clip(va).unwrap().link, la);
        assert_eq!(e.whole_groups(&[va]).len(), 2);
    }

    #[test]
    fn in_out_keep_a_minimum_span() {
        let (mut e, _, _) = two_clips();
        e.set_mark_in(5.0);
        e.set_mark_out(2.0);
        assert!(e.mark_in.unwrap() < e.mark_out.unwrap());
        assert_eq!(e.marker_near(0.0, true), None);
        assert_eq!(e.edge_near(0.0, true), Some(4.0));
    }
}

/// "0.5", "1.5", "2" ...
pub fn fmt_speed(s: f64) -> String {
    let t = format!("{s:.2}");
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}
