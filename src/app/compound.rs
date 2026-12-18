// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Compound clips: several clips (on any tracks) folded into one block on the
//! timeline that edits as one clip. The clips stay real clips where they are
//! (so playback, the mixer and exports need nothing new): the compound links
//! them (they move, split and delete together) and, while closed, the timeline
//! shows them as one block on the top member's track. Open shows them again
//! (still linked); Break apart gives them back their own links.

use super::editor::Editor;

/// A compound clip: its members (clip id, the link it had before), name, and
/// whether it is open (members shown) or closed (one block).
#[derive(Clone, Debug, PartialEq)]
pub struct Compound {
    pub id: u64,
    pub name: String,
    /// The link its clips share: every clip with it is in the compound (split pieces too).
    pub link: u64,
    /// The clips it was made of, with the link each had before (for Break apart).
    pub members: Vec<(u64, u64)>,
    pub open: bool,
}

impl Editor {
    /// The closed compound clip `clip` belongs to, if any (index in `compounds`).
    pub fn closed_compound_of(&self, clip: u64) -> Option<usize> {
        let link = self.clip(clip)?.link;
        self.compounds.iter().position(|k| !k.open && k.link == link)
    }

    /// The compound clip `clip` belongs to (open or closed).
    pub fn compound_of(&self, clip: u64) -> Option<usize> {
        let link = self.clip(clip)?.link;
        self.compounds.iter().position(|k| k.link == link)
    }

    /// Where compound `k` shows: (the top member's track, start, end, a member on that track).
    pub fn compound_span(&self, k: usize) -> Option<(usize, f64, f64, u64)> {
        let comp = self.compounds.get(k)?;
        let ms: Vec<&super::editor::Clip> = self.clips.iter().filter(|c| c.link == comp.link).collect();
        let top = ms.iter().min_by_key(|c| (c.kind != super::editor::TrackKind::Video, c.track))?;
        let start = ms.iter().map(|c| c.start).fold(f64::MAX, f64::min);
        let end = ms.iter().map(|c| c.end()).fold(f64::MIN, f64::max);
        Some((top.track, start, end, top.id))
    }

    /// Folds `ids` (2 or more clips, none in a compound yet) into a closed
    /// compound clip. One undo step.
    pub fn make_compound(&mut self, ids: &[u64]) -> String {
        let ids: Vec<u64> = ids.iter().copied().filter(|i| self.clip(*i).is_some()).collect();
        if ids.len() < 2 {
            return "Select two or more clips to fold into a compound clip".into();
        }
        if ids.iter().any(|i| self.compound_of(*i).is_some()) {
            return "A selected clip is already in a compound clip (open it or break it apart first)".into();
        }
        if ids.iter().any(|i| self.clip(*i).is_some_and(|c| self.is_locked(c))) {
            return "A selected clip is on a locked channel".into();
        }
        self.record_edit("Make compound clip");
        let link = self.new_id();
        let members: Vec<(u64, u64)> = ids.iter().filter_map(|i| self.clip(*i).map(|c| (c.id, c.link))).collect();
        for c in self.clips.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.link = link;
        }
        let n = self.compounds.len() + 1;
        let id = self.new_id();
        self.compounds.push(Compound { id, name: format!("Compound {n}"), link, members, open: false });
        self.selected = ids.clone();
        format!("Compound clip made of {} clips: it moves, splits and deletes as one (right-click: Open / Break apart)", ids.len())
    }

    /// Opens or closes compound `k` (its members shown, or one block). One undo step.
    pub fn toggle_compound(&mut self, k: usize) -> String {
        let Some(open) = self.compounds.get(k).map(|c| !c.open) else { return String::new() };
        self.record_edit(if open { "Open compound clip" } else { "Close compound clip" });
        self.compounds[k].open = open;
        if open { "Compound clip open: its clips show (still moving together)".into() } else { "Compound clip closed: one block".into() }
    }

    /// Breaks compound `k` apart: its clips back as they were linked before. One undo step.
    pub fn break_compound(&mut self, k: usize) -> String {
        if k >= self.compounds.len() {
            return String::new();
        }
        self.record_edit("Break apart compound clip");
        let comp = self.compounds.remove(k);
        // Each clip back to its old link; a piece split off later gets a new one
        // shared with the other pieces of the same old link (so pairs stay paired).
        let mut fresh: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
        let ids: Vec<usize> = (0..self.clips.len()).filter(|&i| self.clips[i].link == comp.link).collect();
        let n = ids.len();
        for i in ids {
            let (id, media) = (self.clips[i].id, self.clips[i].media);
            let old = comp.members.iter().find(|m| m.0 == id).map(|m| m.1);
            let link = match old {
                Some(l) => l,
                None => {
                    let l = comp.members.iter().find_map(|m| self.clip(m.0).filter(|c| c.media == media).map(|_| m.1)).unwrap_or(0);
                    match fresh.get(&l) {
                        Some(v) => *v,
                        None => {
                            let v = self.new_id();
                            fresh.insert(l, v);
                            v
                        }
                    }
                }
            };
            self.clips[i].link = link;
        }
        format!("{} broken apart into its {n} clips", comp.name)
    }

    /// Members that are gone (deleted, or cut away) leave their compounds; a
    /// compound with fewer than two members left is dissolved.
    pub fn tidy_compounds(&mut self) {
        let clips = &self.clips;
        self.compounds.retain(|k| clips.iter().filter(|c| c.link == k.link).count() >= 2);
    }
}

#[cfg(test)]
mod tests {
    use crate::app::editor::{tests_support, Editor, TrackKind};

    /// Two clips (each with its sound) fold into one compound: one link, one
    /// block; a split keeps both halves in it; it saves and loads; breaking it
    /// apart gives each clip its own link back (split pieces paired); undo works.
    #[test]
    fn compound_clips_fold_split_save_and_break() {
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 4.0);
        let b = tests_support::add(&mut e, 2, 4.0);
        e.insert_media(a, 0.0, None);
        e.insert_media(b, 4.0, None);
        let links: Vec<(u64, u64)> = e.clips.iter().map(|c| (c.id, c.link)).collect();
        let ids: Vec<u64> = e.clips.iter().map(|c| c.id).collect();
        assert!(e.make_compound(&ids[..1]).starts_with("Select two"));
        let msg = e.make_compound(&ids);
        assert!(msg.starts_with(&format!("Compound clip made of {}", ids.len())), "{msg}");
        let k = e.closed_compound_of(ids[0]).expect("closed compound");
        let (tr, s, end, top) = e.compound_span(k).unwrap();
        assert!(s.abs() < 1e-9 && (end - 8.0).abs() < 1e-9);
        assert_eq!(e.clip(top).unwrap().track, tr);
        assert_eq!(e.clip(top).unwrap().kind, TrackKind::Video);
        // A split inside: all its clips are cut, and every piece stays in the compound.
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video && c.start < 1.0).unwrap().id;
        assert!(e.split_at(v, 2.0));
        let link = e.compounds[0].link;
        assert!(e.clips.iter().all(|c| c.link == link), "every clip, split pieces too");
        // Saved and loaded.
        let mut back = Editor::default();
        back.load_project_text(&e.project_text(None, false), None).unwrap();
        assert_eq!(back.compounds, e.compounds);
        // Open, then break apart: the original pairs come back, the split pieces paired among themselves.
        assert!(e.toggle_compound(0).starts_with("Compound clip open"));
        assert!(e.closed_compound_of(ids[0]).is_none());
        assert!(e.break_compound(0).contains("broken apart"));
        assert!(e.compounds.is_empty());
        for (id, l) in &links {
            assert_eq!(e.clip(*id).map(|c| c.link), Some(*l), "clip {id} back to its link");
        }
        let pieces: Vec<u64> = e.clips.iter().filter(|c| !ids.contains(&c.id)).map(|c| c.link).collect();
        assert!(pieces.len() == 2 && pieces[0] == pieces[1] && !links.iter().any(|(_, l)| *l == pieces[0]), "{pieces:?}");
        e.undo();
        assert_eq!(e.compounds.len(), 1, "undo brings the compound back");
    }
}
