//! Flagged areas on the timeline: stretches marked by quiet
//! detection, by hand ("cut this"), or as a reviewer's suggestion.
//!
//! A flag is closed (`remove`: cut) or open (kept). Nothing changes on the
//! tracks while flags are only set: playback and export leave the closed ones
//! out (the "played" version), so the result can be watched before anything
//! is cut. Finish (or Confirm in Quiet times) makes the cuts for good, on the
//! tracks that follow cuts (Linked / Auto), and closes up. Open flags are
//! dismissed then, except a reviewer's (someone's undecided suggestion).
//!
//! A deleted detected area goes to `invalid`, so finding quiet times again
//! won't bring it back; areas moved by hand (`edited`) stay as they were left.

use super::{Clip, Editor};
use crate::app::transitions::Transition;
use std::collections::HashMap;

/// The shortest an area may be (its end is always at least this far after its start).
pub const MIN_SPAN: f64 = 0.2;
const EPS: f64 = 1e-6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// Found by quiet-time detection: nobody on a Voice track is talking.
    Quiet,
    /// Marked by hand to cut.
    Cut,
    /// A reviewer's suggested cut (starts open; Finish never dismisses it).
    Review,
}

impl MarkKind {
    pub fn id(self) -> &'static str {
        match self {
            MarkKind::Quiet => "quiet",
            MarkKind::Cut => "cut",
            MarkKind::Review => "review",
        }
    }
    pub fn from_id(s: &str) -> Option<MarkKind> {
        [MarkKind::Quiet, MarkKind::Cut, MarkKind::Review].into_iter().find(|k| k.id() == s)
    }
    /// What it is, in words.
    pub fn what(self) -> &'static str {
        match self {
            MarkKind::Quiet => "quiet",
            MarkKind::Cut => "cut",
            MarkKind::Review => "reviewer's cut",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Area {
    pub start: f64,
    pub end: f64,
    /// Flag closed: cut (on playback and export now, for good on Finish).
    pub remove: bool,
    pub kind: MarkKind,
    /// Who suggested it (reviewer's cut), or a note.
    pub label: String,
    /// Moved or resized by hand: finding quiet times again leaves it as it is.
    pub edited: bool,
    /// Its own transition (and sound) where its cut joins; None = the
    /// "Add transitions to the cuts" choice, if that's on.
    pub tr: Option<Transition>,
}

/// Which part of an area is being dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaPart {
    Start,
    End,
    Body,
}

/// An area drag in progress.
#[derive(Clone, Debug)]
pub struct AreaDrag {
    pub index: usize,
    pub part: AreaPart,
    pub orig: (f64, f64),
    /// Timeline time under the pointer at the press.
    pub grab: f64,
    pub moved: bool,
    pub(super) before: super::Snapshot,
}

/// What Finish / Confirm did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Finished {
    pub cuts: usize,
    pub secs: f64,
    /// Where each cut landed (timeline time after cutting).
    pub points: Vec<f64>,
    pub dismissed: usize,
    pub transitions: usize,
}

/// `orig` after dragging `part` by `delta` seconds: stays within 0..limit and
/// the end stays at least MIN_SPAN after the start.
pub fn drag_span(orig: (f64, f64), part: AreaPart, delta: f64, limit: f64) -> (f64, f64) {
    let (a, b) = orig;
    let limit = limit.max(b);
    match part {
        AreaPart::Start => ((a + delta).clamp(0.0, (b - MIN_SPAN).max(0.0)), b),
        AreaPart::End => (a, (b + delta).clamp(a + MIN_SPAN, limit.max(a + MIN_SPAN))),
        AreaPart::Body => {
            let d = delta.clamp(-a, limit - b);
            (a + d, b + d)
        }
    }
}

/// Sorts and merges intervals closer than `gap`.
pub fn merge(mut v: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, b) in v {
        match out.last_mut() {
            Some(last) if a <= last.1 + gap => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Timeline time -> played time, given the cut ranges (merged, in order).
pub fn map_to_play(cuts: &[(f64, f64)], t: f64) -> f64 {
    let mut off = 0.0;
    for &(a, b) in cuts {
        if t >= b {
            off += b - a;
        } else if t > a {
            return a - off;
        } else {
            break;
        }
    }
    t - off
}

/// Played time -> timeline time, given the cut ranges (merged, in order).
pub fn map_to_edit(cuts: &[(f64, f64)], p: f64) -> f64 {
    let mut t = p;
    for &(a, b) in cuts {
        if t >= a {
            t += b - a;
        } else {
            break;
        }
    }
    t
}

/// `clips` with `ranges` (merged, in order) taken out of the tracks `cut`
/// accepts; what follows closes up. Pieces after the first get ids from
/// `new_id`, and pieces of a linked group after each cut share a new link.
pub fn cut_out(clips: &[Clip], ranges: &[(f64, f64)], cut: impl Fn(usize) -> bool, mut new_id: impl FnMut() -> u64) -> Vec<Clip> {
    if ranges.is_empty() {
        return clips.to_vec();
    }
    let mut out = Vec::with_capacity(clips.len() + ranges.len());
    let mut links: HashMap<(u64, usize), u64> = HashMap::new();
    for c in clips {
        if !cut(c.track) {
            out.push(c.clone());
            continue;
        }
        let mut pieces = vec![(c.start, c.end())];
        for &(a, b) in ranges {
            pieces = pieces
                .into_iter()
                .flat_map(|(s, e)| {
                    let mut v = Vec::new();
                    if a >= e - EPS || b <= s + EPS {
                        v.push((s, e));
                    } else {
                        if a > s + EPS {
                            v.push((s, a));
                        }
                        if b < e - EPS {
                            v.push((b, e));
                        }
                    }
                    v
                })
                .collect();
        }
        let mut first = true;
        for (s, e) in pieces {
            if e - s < 1e-4 {
                continue;
            }
            let seg = ranges.iter().filter(|r| r.1 <= s + EPS).count();
            let mut p = c.clone();
            p.in_point = c.piece_in(s, e);
            p.dur = e - s;
            p.start = map_to_play(ranges, s);
            if !first {
                p.id = new_id();
            }
            first = false;
            // A transition stays on the edge it was put on.
            if (s - c.start).abs() > EPS {
                p.tin = None;
            }
            if (e - c.end()).abs() > EPS {
                p.tout = None;
            }
            if seg > 0 {
                p.link = *links.entry((c.link, seg)).or_insert_with(&mut new_id);
            }
            out.push(p);
        }
    }
    out
}

/// Puts a transition (from `pick`, by cut number) on every video cut at
/// `points`: where one clip ends and the next on that track starts.
/// Clips that already have one keep it. Returns how many were placed.
pub fn transition_cuts(clips: &mut [Clip], points: &[f64], half_frame: f64, mut pick: impl FnMut(usize) -> Option<Transition>) -> usize {
    let mut n = 0;
    for (i, &p) in points.iter().enumerate() {
        let pairs: Vec<(usize, usize)> = clips
            .iter()
            .enumerate()
            .filter(|(_, b)| b.kind == super::TrackKind::Video && (b.start - p).abs() < half_frame && b.tin.is_none())
            .filter_map(|(bi, b)| {
                let ai = clips.iter().position(|a| a.kind == super::TrackKind::Video && a.track == b.track && (a.end() - p).abs() < half_frame)?;
                Some((ai, bi))
            })
            .collect();
        for (ai, bi) in pairs {
            let Some(tr) = pick(i) else { continue };
            clips[bi].tin = Some(tr);
            clips[ai].tout = None;
            n += 1;
        }
    }
    n
}

impl Editor {
    /// Closed flags as merged (start, end) ranges, in order: what playback and
    /// export leave out.
    pub fn cut_ranges(&self) -> Vec<(f64, f64)> {
        merge(self.areas.iter().filter(|q| q.remove).map(|q| (q.start, q.end)).collect(), 0.0)
    }

    /// Timeline time -> played time (closed flags left out).
    pub fn to_play(&self, t: f64) -> f64 {
        map_to_play(&self.cut_ranges(), t)
    }

    /// Played time -> timeline time.
    pub fn to_edit(&self, p: f64) -> f64 {
        map_to_edit(&self.cut_ranges(), p)
    }

    /// End of the closed flag `t` is in, if any.
    pub fn closed_end_at(&self, t: f64) -> Option<f64> {
        self.cut_ranges().into_iter().find(|(a, b)| t >= *a - EPS && t < *b - EPS).map(|r| r.1)
    }

    /// Track `t` is cut with flagged areas (follows cuts and isn't locked).
    fn cut_track(&self, t: usize) -> bool {
        self.follows_cuts(t) && !self.tracks.get(t).is_some_and(|t| t.locked)
    }

    /// Each track's placed effects in played time (closed flags left out, on
    /// tracks that follow cuts), like `played_clips`.
    pub fn played_regions(&self) -> Vec<Vec<crate::app::fxregion::FxRegion>> {
        let ranges = self.cut_ranges();
        (0..self.tracks.len())
            .map(|ti| {
                let rs = &self.tracks[ti].fx;
                if ranges.is_empty() || !self.cut_track(ti) {
                    return rs.clone();
                }
                rs.iter()
                    .filter_map(|g| {
                        let (a, b) = (map_to_play(&ranges, g.start), map_to_play(&ranges, g.end));
                        (b - a > 0.02).then(|| crate::app::fxregion::FxRegion { start: a, end: b, ..g.clone() }).map(|mut g| {
                            g.tidy();
                            g
                        })
                    })
                    .collect()
            })
            .collect()
    }

    /// What plays and exports: the clips with every closed flag cut out (on the
    /// tracks that follow cuts), with "Add transitions to the cuts" applied.
    pub fn played_clips(&self) -> Vec<Clip> {
        let ranges = self.cut_ranges();
        if ranges.is_empty() {
            return self.clips.clone();
        }
        let mut n = u64::MAX / 2;
        let mut clips = cut_out(&self.clips, &ranges, |t| self.cut_track(t), || {
            n += 1;
            n
        });
        let picks = self.range_transitions(&ranges, |q| q.remove);
        if picks.iter().any(|p| p.is_some()) {
            let points: Vec<f64> = ranges.iter().map(|r| map_to_play(&ranges, r.0)).collect();
            let half = 0.5 / self.fps.max(1.0);
            transition_cuts(&mut clips, &points, half, |i| picks.get(i).cloned().flatten());
        }
        clips
    }

    /// The transition at each merged range's cut: an area's own (the first one
    /// in the range that has one), else the "Add transitions to the cuts" choice.
    fn range_transitions(&self, ranges: &[(f64, f64)], pick: impl Fn(&Area) -> bool) -> Vec<Option<Transition>> {
        ranges
            .iter()
            .enumerate()
            .map(|(i, &(a, b))| {
                let own = self.areas.iter().filter(|q| pick(q) && q.start >= a - 1e-3 && q.end <= b + 1e-3).find_map(|q| q.tr.clone());
                own.or_else(|| self.smooth.enabled.then(|| self.smooth_pick(i)))
            })
            .collect()
    }

    /// A transition for area `i` from the defaults (kind and length from
    /// Quiet times > Add transitions to the cuts); `with_sound` always gives it
    /// a sound (the chosen one, a random favourite, or any).
    pub fn default_transition(&self, i: usize, with_sound: bool) -> Transition {
        let mut t = self.smooth_pick(i);
        if with_sound && t.sound.is_none() {
            let favs: Vec<String> = self.fav_fx.iter().filter_map(|f| f.strip_prefix("snd:").map(|s| s.to_string())).collect();
            t.sound = super::super::sounds::pick(&self.smooth.sound, &favs, self.smooth_seed ^ (i as u64 * 31 + 7));
            t.sound_db = self.smooth.sound_db;
        }
        t
    }

    /// Sets (or clears) area `i`'s own transition. Undoable.
    pub fn set_area_transition(&mut self, i: usize, tr: Option<Transition>) {
        if i < self.areas.len() {
            self.begin_edit(if tr.is_some() { "Area transition" } else { "Remove area transition" });
            self.areas[i].tr = tr;
        }
    }

    /// The transition "Add transitions to the cuts" puts on cut number `i`.
    pub fn smooth_pick(&self, i: usize) -> Transition {
        let kind = if self.smooth.kind == "*" {
            let favs: Vec<&str> = crate::app::transitions::KINDS.iter().filter(|k| self.fav_fx.iter().any(|f| f == k.id)).map(|k| k.id).collect();
            if favs.is_empty() {
                "dissolve".to_string()
            } else {
                // Spread over the favourites (stable for a given cut).
                let h = (i as u64 ^ self.smooth_seed).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33;
                favs[h as usize % favs.len()].to_string()
            }
        } else {
            self.smooth.kind.clone()
        };
        // The sound: none, a random favourite sound, or a chosen one.
        let sound = match self.smooth.sound.as_str() {
            "" => None,
            "*" => {
                let favs: Vec<&str> = self.fav_fx.iter().filter_map(|f| f.strip_prefix("snd:")).collect();
                if favs.is_empty() {
                    None
                } else {
                    let h = ((i as u64 + 7) ^ self.smooth_seed).wrapping_mul(0xD6E8_FEB8_6659_FD93) >> 33;
                    Some(favs[h as usize % favs.len()].to_string())
                }
            }
            n => Some(n.to_string()),
        };
        Transition { kind, dur: self.smooth.dur, sound, sound_db: self.smooth.sound_db, align: 0 }
    }

    /// Puts a transition on every video cut (one clip ending where the next
    /// on its track starts) that has none, within `range` (None = all): the
    /// "Add transitions to the cuts" choice (random favourite or one kind), at
    /// the new-transition length. One undo step; returns how many.
    pub fn transition_all_cuts(&mut self, range: Option<(f64, f64)>) -> usize {
        let half = 0.5 / self.fps.max(1.0);
        let mut points: Vec<f64> = self
            .clips
            .iter()
            .filter(|b| b.kind == super::TrackKind::Video && b.tin.is_none() && range.is_none_or(|(x, y)| b.start >= x - half && b.start <= y + half))
            .filter(|b| self.clips.iter().any(|a| a.kind == super::TrackKind::Video && a.track == b.track && a.id != b.id && (a.end() - b.start).abs() < half))
            .map(|b| b.start)
            .collect();
        points.sort_by(f64::total_cmp);
        points.dedup_by(|a, b| (*a - *b).abs() < half);
        if points.is_empty() {
            return 0;
        }
        let dur = self.tr_dur;
        let picks: Vec<Transition> = (0..points.len()).map(|i| Transition { dur, ..self.smooth_pick(i) }).collect();
        self.begin_edit("Transitions on the cuts");
        transition_cuts(&mut self.clips, &points, half, |i| picks.get(i).cloned())
    }

    /// Adds an area over `a..b` (snapped to frames, at least MIN_SPAN).
    /// Returns its index.
    pub fn add_area(&mut self, a: f64, b: f64, kind: MarkKind, label: &str, remove: bool) -> Option<usize> {
        let end = self.content_end().max(b);
        let (a, b) = (self.snap_frame(a.max(0.0)), self.snap_frame(b.min(end)));
        if b - a < MIN_SPAN - EPS {
            return None;
        }
        self.begin_edit(&format!("Flag {}", kind.what()));
        self.areas.push(Area { start: a, end: b, remove, kind, label: label.trim().to_string(), edited: true, tr: None });
        let i = self.areas.len() - 1;
        self.merge_areas(i);
        self.areas.sort_by(|x, y| x.start.total_cmp(&y.start));
        self.areas.iter().position(|q| q.start <= a + EPS && q.end >= b - EPS && q.kind == kind)
    }

    /// An undo step for a change to the flags made by the caller.
    pub fn areas_edit(&mut self, label: &str) {
        self.begin_edit(label);
    }

    /// Open <-> close a flag.
    pub fn toggle_area(&mut self, i: usize) {
        let Some(q) = self.areas.get(i) else { return };
        let label = if q.remove { "Open flag" } else { "Close flag" };
        self.begin_edit(label);
        self.areas[i].remove = !self.areas[i].remove;
        // Turned the same colour as an overlapping area: they become one.
        self.merge_areas(i);
        self.areas.sort_by(|x, y| x.start.total_cmp(&y.start));
    }

    /// Makes area `i` a recommendation (blue, open) or an area to cut (purple / orange, closed); merges with its colour.
    pub fn set_area_state(&mut self, i: usize, cut: bool) {
        let Some(was_quiet) = self.areas.get(i).map(|q| q.kind == MarkKind::Quiet) else { return };
        self.begin_edit(if cut { "Should cut" } else { "Recommendation" });
        let kind = if was_quiet && cut { MarkKind::Quiet } else { MarkKind::Cut };
        self.areas[i].kind = kind;
        self.areas[i].remove = cut;
        self.areas[i].edited = true;
        self.merge_areas(i);
        self.areas.sort_by(|x, y| x.start.total_cmp(&y.start));
    }

    /// Turns area `i` into a highlight (yellow strip; a copy of its clips is kept).
    pub fn area_to_highlight(&mut self, i: usize) -> bool {
        let Some(q) = self.areas.get(i).cloned() else { return false };
        if self.add_highlight(q.start, q.end).is_none() {
            return false;
        }
        self.areas.remove(i);
        true
    }

    /// The area selected for the Inspector (the one holding `area_sel`).
    pub fn selected_area(&self) -> Option<usize> {
        let t = self.area_sel?;
        self.areas.iter().position(|q| q.start - EPS <= t && t <= q.end + EPS)
    }

    /// Selects area `i` for the Inspector (clips and transitions are deselected).
    pub fn select_area(&mut self, i: usize) {
        if let Some(q) = self.areas.get(i) {
            self.area_sel = Some((q.start + q.end) / 2.0);
            self.selected.clear();
            self.tr_sel = None;
            self.fx_sel = None;
        }
    }

    /// Sets area `i`'s start and end (frame-snapped, at least MIN_SPAN long; one
    /// undo step); it takes in areas of its colour it now touches. Its index
    /// afterwards.
    pub fn set_area_span(&mut self, i: usize, start: f64, end: f64) -> Option<usize> {
        let q = self.areas.get(i)?;
        let a = self.snap_frame(start.max(0.0));
        let b = self.snap_frame(end).max(a + MIN_SPAN);
        if (q.start - a).abs() < EPS && (q.end - b).abs() < EPS {
            return Some(i);
        }
        self.begin_edit("Area time");
        let q = &mut self.areas[i];
        q.start = a;
        q.end = b;
        q.edited = true;
        let mid = (a + b) / 2.0;
        self.merge_areas(i);
        self.areas.sort_by(|x, y| x.start.total_cmp(&y.start));
        if self.area_sel.is_some() {
            self.area_sel = Some(mid);
        }
        self.areas.iter().position(|q| q.start - EPS <= mid && mid <= q.end + EPS)
    }

    /// Deletes an area for good: finding quiet times again won't bring it back.
    pub fn delete_area(&mut self, i: usize) {
        if i < self.areas.len() {
            self.begin_edit("Delete area");
            let q = self.areas.remove(i);
            if q.kind == MarkKind::Quiet {
                self.invalid.push(q);
            }
        }
    }

    /// Was a detected area like this one deleted before (same kind, overlapping)?
    pub fn is_invalid(&self, q: &Area) -> bool {
        self.invalid.iter().any(|x| x.kind == q.kind && x.start < q.end && q.start < x.end)
    }

    /// Start dragging part of area `i` (the press at timeline time `grab`).
    pub fn begin_area_drag(&mut self, i: usize, part: AreaPart, grab: f64) {
        let Some(q) = self.areas.get(i) else { return };
        let before = self.snapshot(match part {
            AreaPart::Body => "Move area",
            _ => "Resize area",
        });
        self.area_drag = Some(AreaDrag { index: i, part, orig: (q.start, q.end), grab, moved: false, before });
    }

    /// The drag moved to timeline time `t`; `snap` pulls to clip edges within it (seconds).
    pub fn drag_area_to(&mut self, t: f64, snap: f64) {
        let Some(d) = self.area_drag.clone() else { return };
        let mut delta = t - d.grab;
        if snap > 0.0 {
            let moved: Vec<f64> = match d.part {
                AreaPart::Start => vec![d.orig.0],
                AreaPart::End => vec![d.orig.1],
                AreaPart::Body => vec![d.orig.0, d.orig.1],
            };
            let mut best: Option<f64> = None;
            for c in &self.clips {
                for edge in [c.start, c.end()] {
                    for p in &moved {
                        let off = edge - (p + delta);
                        if off.abs() <= snap && best.is_none_or(|b| off.abs() < b.abs()) {
                            best = Some(off);
                        }
                    }
                }
            }
            delta += best.unwrap_or(0.0);
        }
        let (mut a, mut b) = drag_span(d.orig, d.part, delta, self.content_end().max(d.orig.1));
        match d.part {
            AreaPart::Start => a = self.snap_frame(a).min(b - MIN_SPAN).max(0.0),
            AreaPart::End => b = self.snap_frame(b).max(a + MIN_SPAN),
            AreaPart::Body => {
                let len = b - a;
                a = self.snap_frame(a);
                b = a + len;
            }
        }
        if let Some(q) = self.areas.get_mut(d.index) {
            if (q.start - a).abs() > EPS || (q.end - b).abs() > EPS {
                q.start = a;
                q.end = b;
                q.edited = true;
                if let Some(dd) = self.area_drag.as_mut() {
                    dd.moved = true;
                }
            }
        }
    }

    /// The drag ended: an area dragged onto others takes them in (one area from
    /// the first start to the last end, closed if any of them was); one undo step.
    pub fn end_area_drag(&mut self) {
        let Some(d) = self.area_drag.take() else { return };
        if !d.moved {
            return;
        }
        self.commit(d.before);
        self.merge_areas(d.index);
        self.areas.sort_by(|x, y| x.start.total_cmp(&y.start));
    }

    /// Area `i` takes in the areas it touches (a reviewer's cut only joins
    /// other reviewer's cuts).
    pub fn merge_areas(&mut self, i: usize) {
        let Some(mut q) = self.areas.get(i).cloned() else { return };
        let reach = 1.0 / self.fps.max(1.0);
        let mut taken = vec![i];
        while let Some(j) = (0..self.areas.len()).find(|&j| {
            let o = &self.areas[j];
            // Only areas of the same colour join: quiet with quiet (open / closed alike), recommendations with
            // recommendations, cuts with cuts.
            let colour = |a: &Area| if a.kind == MarkKind::Quiet { 0 } else if a.remove { 1 } else { 2 };
            !taken.contains(&j) && colour(o) == colour(&q) && o.start <= q.end + reach && q.start <= o.end + reach
        }) {
            let o = &self.areas[j];
            (q.start, q.end, q.remove) = (q.start.min(o.start), q.end.max(o.end), q.remove || o.remove);
            taken.push(j);
        }
        if taken.len() > 1 {
            q.edited = true;
            let mut k = 0;
            self.areas.retain(|_| {
                k += 1;
                !taken.contains(&(k - 1))
            });
            self.areas.push(q);
        }
    }

    /// Concludes the flags in `range` (None = all): closed flags are cut for
    /// good on the tracks that follow cuts, open flags are dismissed (a
    /// reviewer's open suggestion stays). With "Add transitions to the cuts"
    /// on, every cut gets a transition. One undo step.
    /// Finish: independent audio (music, ambience: tracks that don't follow cuts) ends
    /// where the last video clip or title ends, with a short fade-out. One undo step
    /// when anything changes; (clips changed, seconds taken off).
    pub fn trim_past_end(&mut self) -> (usize, f64) {
        let end = self.clips.iter().filter(|c| c.kind == super::TrackKind::Video).map(|c| c.end()).chain(self.titles.iter().map(|t| t.end)).fold(0.0, f64::max);
        if end <= 0.0 {
            return (0, 0.0);
        }
        let free: Vec<bool> = (0..self.tracks.len()).map(|t| !self.follows_cuts(t) && !self.tracks[t].locked).collect();
        let hits: Vec<usize> = (0..self.clips.len()).filter(|&i| {
            let c = &self.clips[i];
            c.kind == super::TrackKind::Audio && free.get(c.track).copied().unwrap_or(false) && c.end() > end + 1e-6
        }).collect();
        if hits.is_empty() {
            return (0, 0.0);
        }
        self.record_edit("Cut music past the end");
        let mut secs = 0.0;
        let mut gone = Vec::new();
        for &i in &hits {
            let c = &mut self.clips[i];
            if c.start >= end - 1e-6 {
                secs += c.dur;
                gone.push(c.id);
            } else {
                secs += c.end() - end;
                c.dur = end - c.start;
                c.afx.fade_out = c.afx.fade_out.max(0.5_f64.min(c.dur / 2.0));
            }
        }
        self.clips.retain(|c| !gone.contains(&c.id));
        self.update_duration_pub();
        (hits.len(), secs)
    }

    pub fn finish_areas(&mut self, range: Option<(f64, f64)>) -> Finished {
        // Only the kinds ticked in the Areas panel.
        let kinds = self.finish_kinds;
        let ticked = |q: &Area| kinds[match q.kind {
            MarkKind::Quiet => 0,
            MarkKind::Cut => 1,
            MarkKind::Review => 2,
        }];
        let within = |q: &Area| range.is_none_or(|(a, b)| q.start < b && a < q.end) && ticked(q);
        let n = self.areas.iter().filter(|q| within(q)).count();
        // Markers that only mark a place (not chapters), when ticked.
        let clear_marks = kinds[3] && range.is_none() && self.markers.iter().any(|m| m.kind != super::ops::MarkerKind::Chapter);
        if n == 0 && !clear_marks {
            return Finished::default();
        }
        let before = self.snapshot("Finish");
        if clear_marks {
            self.markers.retain(|m| m.kind == super::ops::MarkerKind::Chapter);
        }
        // Closed areas are cut; open ones (suggestions, kept quiet times, open
        // edits: nothing permanent) are cleared. Highlights stay.
        let dismissed = self.areas.iter().filter(|q| within(q) && !q.remove).count();
        self.areas.retain(|q| !(within(q) && !q.remove));
        let mut f = self.cut_marks(|q| within(q) && q.remove);
        f.dismissed = dismissed;
        self.commit(before);
        f
    }

    /// Cuts the closed quiet-time flags (Quiet times > Confirm); the ones kept
    /// open are dismissed (kept on purpose: the marks are done with). One undo step.
    pub fn confirm_quiet(&mut self) -> Finished {
        if !self.areas.iter().any(|q| q.kind == MarkKind::Quiet) {
            return Finished::default();
        }
        let before = self.snapshot("Remove quiet times");
        let dismissed = self.areas.iter().filter(|q| q.kind == MarkKind::Quiet && !q.remove).count();
        self.areas.retain(|q| !(q.kind == MarkKind::Quiet && !q.remove));
        let mut f = self.cut_marks(|q| q.kind == MarkKind::Quiet && q.remove);
        f.dismissed = dismissed;
        self.commit(before);
        f
    }

    /// Adds `add` (closed areas) and cuts them for good at once, closing the
    /// gaps on the tracks that follow cuts (no undo step of its own: the
    /// caller records one first).
    pub fn cut_areas_now(&mut self, add: Vec<Area>) -> Finished {
        let keys: Vec<(f64, f64, String)> = add.iter().map(|q| (q.start, q.end, q.label.clone())).collect();
        self.areas.extend(add);
        self.cut_marks(|q| q.remove && keys.iter().any(|(a, b, l)| q.start == *a && q.end == *b && q.label == *l))
    }

    /// Cuts every area `pick` accepts (no undo step of its own).
    fn cut_marks(&mut self, pick: impl Fn(&Area) -> bool) -> Finished {
        let n = self.areas.iter().filter(|q| pick(q)).count();
        let raw: Vec<(f64, f64)> = self.areas.iter().filter(|q| pick(q)).map(|q| (self.snap_frame(q.start.max(0.0)), self.snap_frame(q.end))).collect();
        let ranges: Vec<(f64, f64)> = merge(raw, 0.0).into_iter().filter(|(a, b)| b - a > EPS).collect();
        // Each cut's transition (the areas' own, or the default) before the areas go.
        let tr_picks = self.range_transitions(&ranges, &pick);
        self.areas.retain(|q| !pick(q));
        let secs = ranges.iter().map(|(a, b)| b - a).sum();
        let points: Vec<f64> = ranges.iter().map(|r| map_to_play(&ranges, r.0)).collect();
        let cut: Vec<bool> = (0..self.tracks.len()).map(|t| self.cut_track(t)).collect();
        let mut ids = Vec::new();
        for _ in 0..(ranges.len() + 1) * (self.clips.len() + 1) {
            ids.push(self.new_id());
        }
        let mut it = ids.into_iter();
        self.clips = cut_out(&self.clips, &ranges, |t| cut.get(t).copied().unwrap_or(true), || it.next().unwrap_or(u64::MAX - 1));
        // Markers, In / Out and the flags left move with the cut.
        let shift = |t: f64| map_to_play(&ranges, t);
        for m in &mut self.markers {
            m.t = shift(m.t);
        }
        // Captions move too; one left with (almost) no time is dropped.
        for c in &mut self.captions {
            c.start = shift(c.start);
            c.end = shift(c.end);
        }
        self.captions.retain(|c| c.end - c.start >= super::super::captions::MIN_LEN * 0.5);
        // The recogniser's word times too (editing by the text and Cut fillers
        // stay exact after a cut); words that were cut go.
        self.words.retain(|w| !ranges.iter().any(|(a, b)| (w.start + w.end) / 2.0 > *a && (w.start + w.end) / 2.0 < *b));
        for w in &mut self.words {
            w.start = shift(w.start);
            w.end = shift(w.end);
        }
        for t in &mut self.titles {
            t.start = shift(t.start);
            t.end = shift(t.end);
        }
        self.titles.retain(|t| t.end - t.start >= 0.1);
        for h in &mut self.highlights {
            h.start = shift(h.start);
            h.end = shift(h.end);
        }
        self.mark_in = self.mark_in.map(shift);
        self.mark_out = self.mark_out.map(shift);
        // Level points move with the tracks they're on.
        for (ti, t) in self.tracks.iter_mut().enumerate() {
            if cut.get(ti).copied().unwrap_or(true) {
                for p in &mut t.levels {
                    p.0 = shift(p.0);
                }
                t.levels.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
                for d in &mut t.ducks {
                    d.start = shift(d.start);
                    d.end = shift(d.end);
                }
                t.ducks.retain(|d| d.end - d.start >= 0.05);
            }
        }
        for q in &mut self.areas {
            q.start = shift(q.start);
            q.end = shift(q.end);
        }
        self.areas.retain(|q| q.end - q.start >= MIN_SPAN - EPS);
        let mut transitions = 0;
        if n > 0 && tr_picks.iter().any(|p| p.is_some()) {
            let half = 0.5 / self.fps.max(1.0);
            transitions = transition_cuts(&mut self.clips, &points, half, |i| tr_picks.get(i).cloned().flatten());
        }
        let ids: Vec<u64> = self.clips.iter().map(|c| c.id).collect();
        self.selected.retain(|s| ids.contains(s));
        self.update_duration();
        Finished { cuts: n, secs, points, dismissed: 0, transitions }
    }

    /// A new quiet-time result. A re-check keeps your choices: a new stretch
    /// that overlaps one you opened stays open; areas you moved by hand stay as
    /// you left them; ones you deleted don't come back. Returns (found, closed seconds).
    pub fn set_quiet_result(&mut self, mut spans: Vec<Area>) -> (usize, f64) {
        let old: Vec<Area> = self.areas.iter().filter(|q| q.kind == MarkKind::Quiet).cloned().collect();
        for s in &mut spans {
            if old.iter().any(|o| !o.remove && o.start < s.end && s.start < o.end) {
                s.remove = false;
            }
        }
        let kept: Vec<(f64, f64)> = old.iter().filter(|q| q.edited).map(|q| (q.start, q.end)).collect();
        spans.retain(|s| !kept.iter().any(|(a, b)| *a < s.end && s.start < *b) && !self.is_invalid(s));
        let found = spans.len();
        let secs = spans.iter().filter(|q| q.remove).map(|q| q.end - q.start).sum();
        if spans != old.iter().filter(|q| !q.edited).cloned().collect::<Vec<_>>() {
            self.begin_edit("Find quiet times");
            self.areas.retain(|q| q.kind != MarkKind::Quiet || q.edited);
            self.areas.extend(spans);
            self.areas.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        (found, secs)
    }

    /// Quiet-time flags: (count, closed count, closed seconds).
    pub fn quiet_counts(&self) -> (usize, usize, f64) {
        let q = self.areas.iter().filter(|q| q.kind == MarkKind::Quiet);
        let n = q.clone().count();
        let closed: Vec<f64> = q.filter(|q| q.remove).map(|q| q.end - q.start).collect();
        (n, closed.len(), closed.iter().sum())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::editor::TrackKind;

    fn clip(id: u64, track: usize, start: f64, dur: f64, link: u64) -> Clip {
        Clip { speed: 1.0, reverse: false, keep_pitch: false, keys: Vec::new(), hl: (0, 0, 0.0, 0), stab: None, ramp: Vec::new(),
            id,
            media: 1,
            stream: 0,
            track,
            start,
            in_point: 0.0,
            dur,
            src_len: 100.0,
            link,
            label: String::new(),
            kind: TrackKind::Video,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf: Default::default(),
        }
    }

    #[test]
    fn mapping_round_trips() {
        let cuts = [(2.0, 3.0), (5.0, 7.0)];
        assert_eq!(map_to_play(&cuts, 1.0), 1.0);
        assert_eq!(map_to_play(&cuts, 2.5), 2.0);
        assert_eq!(map_to_play(&cuts, 4.0), 3.0);
        assert_eq!(map_to_play(&cuts, 8.0), 5.0);
        for p in [0.5, 2.5, 4.0, 6.0] {
            assert!((map_to_play(&cuts, map_to_edit(&cuts, p)) - p).abs() < 1e-9);
        }
        // Played time at a cut start lands after the cut.
        assert_eq!(map_to_edit(&cuts, 2.0), 3.0);
    }

    #[test]
    fn cut_out_closes_up_and_relinks() {
        let clips = vec![clip(1, 0, 0.0, 10.0, 7), clip(2, 1, 0.0, 10.0, 7), clip(3, 2, 0.0, 10.0, 9)];
        let mut n = 100;
        // Track 2 doesn't follow cuts (music).
        let out = cut_out(&clips, &[(2.0, 4.0)], |t| t != 2, || {
            n += 1;
            n
        });
        let v: Vec<(u64, usize, f64, f64, f64, u64)> = out.iter().map(|c| (c.id, c.track, c.start, c.in_point, c.dur, c.link)).collect();
        assert_eq!(v.len(), 5);
        assert_eq!(v[0], (1, 0, 0.0, 0.0, 2.0, 7));
        assert_eq!((v[1].1, v[1].2, v[1].3, v[1].4), (0, 2.0, 4.0, 6.0));
        assert_eq!(v[2].0, 2);
        // The two pieces after the cut share one new link.
        assert_eq!(v[1].5, v[3].5);
        assert_ne!(v[1].5, 7);
        assert_eq!(v[4], (3, 2, 0.0, 0.0, 10.0, 9));
    }

    #[test]
    fn played_version_follows_closed_flags() {
        let mut e = Editor::default();
        e.clips = vec![clip(1, 1, 0.0, 10.0, 7)];
        e.areas.push(Area { start: 2.0, end: 4.0, remove: true, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        e.areas.push(Area { start: 6.0, end: 7.0, remove: false, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        let p = e.played_clips();
        assert_eq!(p.iter().map(|c| c.dur).sum::<f64>(), 8.0, "only the closed flag is left out");
        assert_eq!(e.clips.len(), 1, "the edit itself is untouched");
        assert_eq!(e.closed_end_at(3.0), Some(4.0));
        assert_eq!(e.closed_end_at(6.5), None);
    }

    #[test]
    fn finish_cuts_closed_and_clears_open_of_the_ticked_kinds() {
        let mut e = Editor::default();
        e.clips = vec![clip(1, 1, 0.0, 10.0, 7)];
        e.markers.push(super::super::Marker { t: 8.0, name: "m".into(), kind: Default::default() });
        e.areas.push(Area { start: 2.0, end: 4.0, remove: true, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        e.areas.push(Area { start: 5.0, end: 5.5, remove: false, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        e.areas.push(Area { start: 6.0, end: 7.0, remove: false, kind: MarkKind::Review, label: "Sam".into(), edited: true, tr: None });
        // Recommendations unticked: they stay (moved along with the cut).
        e.finish_kinds = [true, true, false, false];
        let f = e.finish_areas(None);
        assert_eq!((f.cuts, f.dismissed), (1, 1));
        assert!((f.secs - 2.0).abs() < 1e-9);
        assert_eq!(e.content_end(), 8.0);
        assert_eq!(e.areas.len(), 1);
        assert_eq!((e.areas[0].start, e.areas[0].kind), (4.0, MarkKind::Review));
        assert_eq!(e.markers[0].t, 6.0);
        // Ticked: the open recommendation is cleared too (nothing permanent stays).
        e.finish_kinds = [true, true, true, false];
        let f = e.finish_areas(None);
        assert_eq!((f.cuts, f.dismissed), (0, 1));
        assert!(e.areas.is_empty());
        e.undo();
        // One undo step brings everything back.
        e.undo();
        assert_eq!(e.content_end(), 10.0);
        assert_eq!(e.areas.len(), 3);
    }

    #[test]
    fn confirm_quiet_also_clears_the_kept_ones() {
        let mut e = Editor::default();
        e.clips = vec![clip(1, 1, 0.0, 10.0, 7)];
        e.areas.push(Area { start: 2.0, end: 4.0, remove: true, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        e.areas.push(Area { start: 5.0, end: 5.5, remove: false, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None });
        e.areas.push(Area { start: 6.0, end: 7.0, remove: false, kind: MarkKind::Review, label: String::new(), edited: true, tr: None });
        let f = e.confirm_quiet();
        assert_eq!((f.cuts, f.dismissed), (1, 1));
        assert_eq!(e.areas.len(), 1, "only the recommendation is left");
        assert_eq!(e.areas[0].kind, MarkKind::Review);
    }

    #[test]
    fn smooth_cuts_put_transitions_on_the_joins() {
        let mut e = Editor::default();
        e.clips = vec![clip(1, 1, 0.0, 10.0, 7)];
        e.areas.push(Area { start: 2.0, end: 4.0, remove: true, kind: MarkKind::Cut, label: String::new(), edited: true, tr: None });
        e.smooth.enabled = true;
        e.smooth.kind = "wipe_left".into();
        let p = e.played_clips();
        let b = p.iter().find(|c| (c.start - 2.0).abs() < 1e-9).unwrap();
        assert_eq!(b.tin.as_ref().map(|t| t.kind.as_str()), Some("wipe_left"));
        let f = e.finish_areas(None);
        assert_eq!(f.transitions, 1);
    }

    #[test]
    fn transitions_go_on_every_cut_once() {
        let mut e = Editor::default();
        e.clips = vec![clip(1, 1, 0.0, 4.0, 1), clip(2, 1, 4.0, 4.0, 2), clip(3, 1, 8.0, 4.0, 3), clip(4, 1, 20.0, 2.0, 4)];
        e.smooth.kind = "wind_left".into();
        assert_eq!(e.transition_all_cuts(None), 2, "two cuts; the clip after a gap has none");
        assert_eq!(e.clips[1].tin.as_ref().map(|t| t.kind.as_str()), Some("wind_left"));
        assert_eq!(e.transition_all_cuts(None), 0, "cuts that have one are left alone");
    }

    #[test]
    fn an_area_keeps_its_own_transition_and_sound() {
        let mut e = Editor::default();
        e.clips = vec![clip(1, 1, 0.0, 10.0, 7)];
        let tr = Transition { kind: "wind_left".into(), dur: 0.8, sound: Some("Whoosh.wav".into()), sound_db: -3.0, align: 0 };
        e.areas.push(Area { start: 2.0, end: 4.0, remove: true, kind: MarkKind::Cut, label: String::new(), edited: true, tr: Some(tr.clone()) });
        // Plays with it (no "Add transitions to the cuts" needed)...
        let p = e.played_clips();
        assert_eq!(p.iter().find(|c| (c.start - 2.0).abs() < 1e-9).unwrap().tin.as_ref(), Some(&tr));
        // ... and Finish makes it real.
        let f = e.finish_areas(None);
        assert_eq!(f.transitions, 1);
        assert_eq!(e.clips.iter().find(|c| (c.start - 2.0).abs() < 1e-9).unwrap().tin.as_ref(), Some(&tr));
    }

    #[test]
    fn a_recheck_keeps_your_choices() {
        let mut e = Editor::default();
        let q = |a: f64, b: f64| Area { start: a, end: b, remove: true, kind: MarkKind::Quiet, label: String::new(), edited: false, tr: None };
        e.set_quiet_result(vec![q(1.0, 3.0), q(5.0, 8.0), q(10.0, 12.0)]);
        e.toggle_area(0); // kept
        e.delete_area(2); // not valid
        e.set_quiet_result(vec![q(1.2, 3.1), q(5.0, 8.0), q(10.0, 12.0)]);
        assert_eq!(e.areas.len(), 2);
        assert!(!e.areas[0].remove, "a stretch you opened stays open");
        assert!(e.areas[1].remove);
    }
}

#[cfg(test)]
mod colour_tests {
    use super::*;

    #[test]
    fn areas_merge_only_with_their_own_colour() {
        let mut ed = Editor::default();
        ed.duration = 30.0;
        ed.add_area(1.0, 4.0, MarkKind::Cut, "", true); // purple
        ed.add_area(3.0, 6.0, MarkKind::Cut, "", false); // blue, over the purple
        assert_eq!(ed.areas.len(), 2, "different colours stay apart");
        let blue = ed.areas.iter().position(|q| !q.remove).unwrap();
        ed.toggle_area(blue);
        assert_eq!(ed.areas.len(), 1, "the blue turned purple and joined");
        assert_eq!((ed.areas[0].start, ed.areas[0].end, ed.areas[0].remove), (1.0, 6.0, true));
        // A recommendation over it stays apart; making it "should cut" merges again.
        let i = ed.add_area(5.0, 9.0, MarkKind::Cut, "", false).unwrap();
        assert_eq!(ed.areas.len(), 2);
        ed.set_area_state(i, true);
        assert_eq!(ed.areas.len(), 1);
        assert_eq!(ed.areas[0].end, 9.0);
    }
}
