// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Highlights: a stretch of the edit kept for later, e.g.
//! for a preroll. Marking one (Shift+H: 1 s each side of the playhead; In to
//! Out; or the selected clips) keeps a copy of the clips in it, starting at
//! 0, so later edits can't change it. It shows as a yellow strip on the
//! timeline (drag its ends to adjust: the copy is taken again) and as a tile
//! in the Media Library: click to watch it, double-click or drag it onto the
//! timeline to place a copy (normally on free tracks, nothing moves; Alt
//! when dropping: everything from there moves later to make room).

use super::editor::{Clip, Editor, TrackKind};

#[derive(Clone, Debug)]
pub struct Highlight {
    pub id: u64,
    pub name: String,
    /// Copies of the clips, starting at 0.
    pub clips: Vec<Clip>,
    pub len: f64,
    /// Where it's marked on the timeline.
    pub start: f64,
    pub end: f64,
}

const MIN_LEN: f64 = 0.2;

impl Editor {
    /// Copies of the clips in [a, b), cut to it and moved to start at 0.
    fn copy_span(&mut self, a: f64, b: f64) -> Vec<Clip> {
        let mut links = std::collections::HashMap::new();
        let mut out = Vec::new();
        let src: Vec<Clip> = self.clips.iter().filter(|c| c.start < b - 1e-9 && c.end() > a + 1e-9).cloned().collect();
        for mut c in src {
            let s = c.start.max(a);
            let e = c.end().min(b);
            c.in_point = c.piece_in(s, e);
            c.start = s - a;
            c.dur = e - s;
            if c.start > 1e-9 {
                c.tin = None;
            }
            c.id = self.new_id();
            let l = *links.entry(c.link).or_insert_with(|| self.new_id());
            c.link = l;
            // A copy inside a highlight is its own footage, not a placed copy.
            c.hl = (0, 0, 0.0, 0);
            out.push(c);
        }
        out
    }

    /// Every placed copy of highlight `id` made again from it (after the
    /// highlight was taken again): same places, same tracks. How many copies.
    pub fn refresh_placed(&mut self, id: u64) -> usize {
        let Some(h) = self.highlights.iter().find(|h| h.id == id).cloned() else { return 0 };
        // Each placement: where it starts, and highlight track -> its track.
        let mut places: Vec<(u64, f64, std::collections::HashMap<usize, usize>)> = Vec::new();
        for c in self.clips.iter().filter(|c| c.hl.0 == id) {
            match places.iter_mut().find(|p| p.0 == c.hl.1) {
                Some(p) => {
                    p.2.insert(c.hl.3, c.track);
                }
                None => places.push((c.hl.1, c.hl.2, std::collections::HashMap::from([(c.hl.3, c.track)]))),
            }
        }
        if places.is_empty() {
            return 0;
        }
        self.clips.retain(|c| c.hl.0 != id);
        for (inst, at, tracks) in &places {
            let mut links = std::collections::HashMap::new();
            for c in &h.clips {
                let mut n = c.clone();
                n.id = self.new_id();
                n.link = *links.entry(c.link).or_insert_with(|| self.new_id());
                n.start += at;
                // Its track in this placement (a new highlight track: a track of that kind already used).
                n.track = tracks.get(&c.track).copied().or_else(|| tracks.values().copied().find(|t| self.tracks.get(*t).is_some_and(|tr| tr.kind == c.kind))).unwrap_or(c.track);
                n.hl = (id, *inst, *at, c.track);
                self.clips.push(n);
            }
        }
        self.update_duration_pub();
        places.len()
    }

    /// Highlight `id` taken again from the timeline and its placed copies
    /// updated (one undo step). How many copies.
    pub fn update_placed(&mut self, id: u64) -> usize {
        let Some(h) = self.highlights.iter().find(|h| h.id == id) else { return 0 };
        let (a, b) = (h.start, h.end);
        self.record_edit("Update highlight copies");
        let clips = self.copy_span(a, b);
        if let Some(h) = self.highlights.iter_mut().find(|h| h.id == id) {
            if !clips.is_empty() {
                h.clips = clips;
                h.len = b - a;
            }
        }
        self.refresh_placed(id)
    }

    /// The clips of placement `inst` stop following their highlight.
    pub fn unlink_placed(&mut self, inst: u64) -> usize {
        if inst == 0 {
            return 0;
        }
        self.record_edit("Unlink from highlight");
        let mut n = 0;
        for c in self.clips.iter_mut().filter(|c| c.hl.1 == inst) {
            c.hl = (0, 0, 0.0, 0);
            n += 1;
        }
        n
    }

    /// Keeps [a, b) as a highlight, named after its first words if there are captions. Undoable.
    pub fn add_highlight(&mut self, a: f64, b: f64) -> Option<u64> {
        if b - a < MIN_LEN {
            return None;
        }
        let clips = self.copy_span(a, b);
        if clips.is_empty() {
            return None;
        }
        self.record_edit("Highlight");
        let said: Vec<String> = self.captions.iter().filter(|c| c.end > a && c.start < b).flat_map(|c| c.text.split_whitespace().map(|w| w.to_string()).collect::<Vec<_>>()).take(5).collect();
        let name = if said.is_empty() { format!("Highlight {}", self.highlights.len() + 1) } else { format!("{}...", said.join(" ")) };
        let id = self.new_id();
        self.highlights.push(Highlight { id, name, clips, len: b - a, start: a, end: b });
        Some(id)
    }

    /// 1 s before the playhead to 1 s after.
    pub fn highlight_around(&mut self, t: f64) -> Option<u64> {
        let end = self.duration.max(t);
        self.add_highlight((t - 1.0).max(0.0), (t + 1.0).min(end))
    }

    /// The time the selected clips cover.
    pub fn highlight_selected(&mut self) -> Option<u64> {
        let picked: Vec<&Clip> = self.clips.iter().filter(|c| self.selected.contains(&c.id)).collect();
        let a = picked.iter().map(|c| c.start).reduce(f64::min)?;
        let b = picked.iter().map(|c| c.end()).reduce(f64::max)?;
        self.add_highlight(a, b)
    }

    /// Takes the copy again after its strip was moved / resized.
    pub fn retake_highlight(&mut self, id: u64) {
        let Some(i) = self.highlights.iter().position(|h| h.id == id) else { return };
        let (a, b) = (self.highlights[i].start, self.highlights[i].end);
        let clips = self.copy_span(a, b);
        if !clips.is_empty() {
            let h = &mut self.highlights[i];
            h.clips = clips;
            h.len = b - a;
        }
        // Placed copies follow.
        self.refresh_placed(id);
    }

    pub fn delete_highlight(&mut self, id: u64) -> bool {
        let Some(i) = self.highlights.iter().position(|h| h.id == id) else { return false };
        self.record_edit("Delete highlight");
        self.highlights.remove(i);
        true
    }

    /// Moves everything from `at` on later by `d` (clips crossing it are split first).
    pub fn open_gap(&mut self, at: f64, d: f64) {
        let all: Vec<u64> = self.clips.iter().map(|c| c.id).collect();
        self.split_all_inner(at, Some(&all), true);
        let mv = |t: &mut f64| {
            if *t >= at - 1e-9 {
                *t += d;
            }
        };
        for c in &mut self.clips {
            mv(&mut c.start);
        }
        for m in &mut self.markers {
            mv(&mut m.t);
        }
        for c in &mut self.captions {
            mv(&mut c.start);
            mv(&mut c.end);
        }
        for t in &mut self.titles {
            mv(&mut t.start);
            mv(&mut t.end);
        }
        for q in &mut self.areas {
            mv(&mut q.start);
            mv(&mut q.end);
        }
        for h in &mut self.highlights {
            mv(&mut h.start);
            mv(&mut h.end);
        }
        for t in &mut self.tracks {
            for p in &mut t.levels {
                mv(&mut p.0);
            }
            for du in &mut t.ducks {
                mv(&mut du.start);
                mv(&mut du.end);
            }
        }
        self.update_duration_pub();
    }

    /// Puts a copy of highlight `id` on the timeline at `at`: each of its
    /// tracks lands on a free track of the same kind (or a new one), so
    /// nothing moves. With `insert`, everything from `at` on moves later by its
    /// length first (a preroll). Returns how many clips were placed. Undoable.
    pub fn place_highlight(&mut self, id: u64, at: f64, insert: bool) -> usize {
        self.place_highlight_in(id, at, insert, false)
    }

    /// Puts a copy of highlight `id` at `at` over what is there: its picture
    /// on the video track just above the top one in use there (a new track
    /// when none is free; never the titles track), its sound on free tracks.
    pub fn place_highlight_over(&mut self, id: u64, at: f64) -> usize {
        self.place_highlight_in(id, at, false, true)
    }

    fn place_highlight_in(&mut self, id: u64, at: f64, insert: bool, over: bool) -> usize {
        let Some(h) = self.highlights.iter().find(|h| h.id == id).cloned() else { return 0 };
        self.record_edit(if insert { "Insert highlight" } else { "Place highlight" });
        let at = self.snap_frame(at.max(0.0));
        if insert {
            self.open_gap(at, h.len);
        }
        let mut lanes: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        let mut taken: Vec<usize> = Vec::new();
        for c in &h.clips {
            if lanes.contains_key(&c.track) {
                continue;
            }
            let mine: Vec<&Clip> = h.clips.iter().filter(|o| o.kind == c.kind && o.track == c.track).collect();
            let free = |ed: &Editor, tr: usize| {
                !taken.contains(&tr) && ed.tracks.get(tr).is_some_and(|t| t.kind == c.kind && !t.titles && !t.locked) && mine.iter().all(|m| ed.clips.iter().all(|o| o.track != tr || o.end() <= at + m.start + 1e-9 || o.start >= at + m.end() - 1e-9))
            };
            let n = self.tracks.len();
            let order: Vec<usize> = if over && c.kind == TrackKind::Video {
                // Above the top video track in use over the highlight's length (smaller
                // index = higher), nearest first.
                let busy = |ed: &Editor, tr: usize| ed.clips.iter().any(|o| o.track == tr && o.start < at + h.len - 1e-9 && o.end() > at + 1e-9);
                let top = (0..n).find(|&t| self.tracks[t].kind == TrackKind::Video && !self.tracks[t].titles && busy(self, t)).unwrap_or(n);
                (0..top).rev().collect()
            } else {
                (c.track.min(n)..n).chain(0..c.track.min(n)).collect()
            };
            let tr = match order.into_iter().find(|t| free(self, *t)) {
                Some(t) => t,
                None => {
                    let label = if c.kind == TrackKind::Video { "Video" } else { "Audio" };
                    let ni = self.add_track(c.kind, label);
                    // A new track pushes the ones from its place down a row.
                    for v in lanes.values_mut().chain(taken.iter_mut()) {
                        if *v >= ni {
                            *v += 1;
                        }
                    }
                    ni
                }
            };
            taken.push(tr);
            lanes.insert(c.track, tr);
        }
        let mut links = std::collections::HashMap::new();
        let mut n = 0;
        // The copies remember their highlight and this placement (they follow it).
        let inst = self.new_id();
        for mut c in h.clips {
            c.id = self.new_id();
            c.link = *links.entry(c.link).or_insert_with(|| self.new_id());
            c.start += at;
            let orig = c.track;
            c.track = lanes[&c.track];
            c.hl = (id, inst, at, orig);
            self.clips.push(c);
            n += 1;
        }
        self.update_duration_pub();
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Placed copies follow their highlight: taking it again (longer) remakes
    /// every copy in place; unlinked copies stay as they are.
    #[test]
    fn placed_copies_follow_their_highlight() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let m = add(&mut ed, 1, 10.0);
        ed.insert_media(m, 0.0, None);
        let h = ed.add_highlight(1.0, 3.0).unwrap();
        assert_eq!(ed.place_highlight(h, 20.0, false), 2);
        assert_eq!(ed.place_highlight(h, 30.0, false), 2);
        let copies = |ed: &Editor| ed.clips.iter().filter(|c| c.hl.0 == h).map(|c| (c.start, c.dur)).collect::<Vec<_>>();
        assert!(copies(&ed).iter().all(|(_, d)| (d - 2.0).abs() < 1e-9));
        // The highlight's strip made longer (1..4): both copies grow, at their places.
        if let Some(x) = ed.highlights.iter_mut().find(|x| x.id == h) {
            x.end = 4.0;
        }
        ed.retake_highlight(h);
        let c = copies(&ed);
        assert_eq!(c.len(), 4);
        assert!(c.iter().all(|(s, d)| (d - 3.0).abs() < 1e-9 && ((s - 20.0).abs() < 1e-9 || (s - 30.0).abs() < 1e-9)), "{c:?}");
        // One placement unlinked: it keeps its length when the highlight changes again.
        let inst = ed.clips.iter().find(|c| c.hl.0 == h && (c.start - 30.0).abs() < 1e-9).unwrap().hl.1;
        ed.unlink_placed(inst);
        if let Some(x) = ed.highlights.iter_mut().find(|x| x.id == h) {
            x.end = 2.0;
        }
        ed.retake_highlight(h);
        assert!(ed.clips.iter().any(|c| (c.start - 30.0).abs() < 1e-9 && (c.dur - 3.0).abs() < 1e-9 && c.hl.0 == 0), "unlinked: as it was");
        assert!(ed.clips.iter().any(|c| (c.start - 20.0).abs() < 1e-9 && (c.dur - 1.0).abs() < 1e-9 && c.hl.0 == h), "linked: shorter");
    }

    #[test]
    fn a_highlight_goes_over_the_start_never_on_titles() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let m = add(&mut ed, 1, 6.0);
        ed.insert_media(m, 0.0, None);
        let h = ed.add_highlight(2.0, 4.0).unwrap();
        let v1 = ed.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().track;
        let before = ed.clips.len();
        assert_eq!(ed.place_highlight_over(h, 0.0), 2);
        let placed: Vec<&Clip> = ed.clips[before..].iter().collect();
        let v = placed.iter().find(|c| c.kind == TrackKind::Video).unwrap();
        let v1_now = ed.clips[..before].iter().find(|c| c.kind == TrackKind::Video).unwrap().track;
        assert!(v.track < v1_now, "above the video in use (track {} vs {v1_now}, was {v1})", v.track);
        assert!(!ed.tracks[v.track].titles, "never on the titles track");
        assert_eq!(v.start, 0.0);
        assert!(ed.clips[..before].iter().all(|c| c.start == 0.0), "nothing moved");
        // At the start instead: everything moves later by its length.
        assert!(ed.place_highlight(h, 0.0, true) > 0);
        assert!(ed.clips[..before].iter().all(|c| (c.start - 2.0).abs() < 1e-9), "the rest moved later");
    }

    #[test]
    fn highlights_keep_their_footage_and_place_or_insert() {
        let mut ed = Editor::default();
        let v = ed.tracks.iter().position(|t| t.kind == TrackKind::Video && !t.titles).unwrap();
        let c = Clip { speed: 1.0, reverse: false, keep_pitch: false, keys: Vec::new(), social_keys: Vec::new(), hl: (0, 0, 0.0, 0), stab: None, ramp: Vec::new(),
            id: 1,
            media: 7,
            stream: 0,
            track: v,
            start: 0.0,
            in_point: 10.0,
            dur: 6.0,
            src_len: 60.0,
            link: 1,
            label: "a".into(),
            kind: TrackKind::Video,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf: Default::default(),
        };
        ed.clips.push(c);
        ed.update_duration_pub();
        let id = ed.highlight_around(3.0).unwrap();
        let h = ed.highlights[0].clone();
        assert_eq!((h.start, h.end, h.len), (2.0, 4.0, 2.0));
        assert_eq!((h.clips[0].start, h.clips[0].in_point, h.clips[0].dur), (0.0, 12.0, 2.0), "cut to the stretch, footage from 12 s");
        // Later edits don't change it.
        ed.clips[0].in_point = 0.0;
        assert_eq!(ed.highlights[0].clips[0].in_point, 12.0);
        // Placing over the clip: it goes on a new (free) video track; nothing moves.
        assert_eq!(ed.place_highlight(id, 1.0, false), 1);
        let placed = ed.clips.iter().find(|x| x.id != 1).unwrap();
        let orig_track = ed.clips.iter().find(|x| x.id == 1).unwrap().track;
        assert_ne!(placed.track, orig_track);
        assert_eq!((placed.start, placed.in_point), (1.0, 12.0));
        assert_eq!(ed.clips.iter().find(|x| x.id == 1).unwrap().start, 0.0);
        // Inserting at 0: everything moves 2 s later first.
        ed.undo();
        assert_eq!(ed.place_highlight(id, 0.0, true), 1);
        assert_eq!(ed.clips.iter().find(|x| x.id == 1).unwrap().start, 2.0);
        ed.undo();
        assert!(ed.delete_highlight(id));
        assert!(ed.highlights.is_empty());
    }
}
