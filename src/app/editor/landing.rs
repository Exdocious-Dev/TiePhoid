// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Where a drag from a library would land. The real drop is made on a scratch
//! copy of the project (`sketch`), so what is shown is what the drop does: the
//! nearer edge of a clip, the channels it takes or makes, what moves to make
//! room, and a locked channel in the way. The project itself is not touched.

use super::*;
use std::sync::Arc;

/// What is being dragged onto the timeline.
pub enum Dropping {
    /// Library media, or one stream of a file.
    Media(Vec<u64>, Option<usize>),
    /// Files not in the project yet, as read (with their ticked streams).
    Files(ReadFiles),
    Highlight(u64),
    Title(Box<crate::app::design::Design>),
}

/// Files read for a drag: (what is in them, their ticked streams).
pub type ReadFiles = Arc<Vec<(MediaInfo, Vec<bool>)>>;

/// The row a piece goes on, in the project as it is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Track(usize),
    /// A channel the drop makes: 0 is next to the existing ones.
    New(TrackKind, usize),
    Titles,
}

/// One piece as it would lie on the timeline (times as shown there).
#[derive(Clone, Debug)]
pub struct Ghost {
    pub row: Row,
    pub start: f64,
    pub end: f64,
    pub name: String,
    /// The channel's name ("V1").
    pub channel: String,
    pub color: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Landing {
    /// Something would land (false: a locked channel is in the way).
    pub ok: bool,
    /// Where the first piece starts.
    pub at: f64,
    /// How long it all is (also when it can't land).
    pub len: f64,
    pub ghosts: Vec<Ghost>,
    /// Clips already there that would move: their new places.
    pub moved: Vec<(Row, f64, f64)>,
    /// How far they move (seconds; 0: nothing moves).
    pub shift: f64,
}

/// The pointer's time, channel and keys a landing was worked out for.
pub type LandingKey = (f64, Option<usize>, Place);

impl Editor {
    /// Where `what` would land, dropped now at `t` over channel `target`.
    /// Kept until one of them changes (the caller clears `landing` when the
    /// drag is over).
    pub fn landing_for(&mut self, what: &Dropping, t: f64, target: Option<usize>, place: Place) -> Arc<Landing> {
        let key = (t, target, place);
        if let Some((k, l)) = &self.landing {
            if *k == key {
                return Arc::clone(l);
            }
        }
        let l = Arc::new(self.work_out_landing(what, t, target, place));
        self.landing = Some((key, Arc::clone(&l)));
        l
    }

    fn work_out_landing(&self, what: &Dropping, t: f64, target: Option<usize>, place: Place) -> Landing {
        let mut sk = Editor { sketch: true, ..Editor::default() };
        sk.restore(self.snapshot(""));
        (sk.fps, sk.width, sk.height, sk.sample_rate) = (self.fps, self.width, self.height, self.sample_rate);
        sk.next_id = self.next_id;
        sk.adopted_format = self.adopted_format;
        sk.add_all_audio = self.add_all_audio;
        sk.place = place;
        let mut placed: Vec<u64> = Vec::new();
        let mut len = 0.0;
        let mut title = None;
        match what {
            Dropping::Media(..) | Dropping::Files(_) => {
                let (ids, stream): (Vec<u64>, _) = match what {
                    Dropping::Media(ids, stream) => {
                        sk.media = self.media.iter().filter(|m| ids.contains(&m.id)).cloned().collect();
                        (ids.clone(), *stream)
                    }
                    Dropping::Files(files) => {
                        sk.media = self.media.iter().filter(|m| files.iter().any(|(i, _)| i.path == m.info.path)).cloned().collect();
                        (files.iter().map(|(i, on)| sk.add_media(i.clone(), on.clone())).collect(), None)
                    }
                    _ => return Landing::default(),
                };
                for id in ids {
                    let Some(m) = sk.media_item(id) else { continue };
                    let dur = m.info.duration;
                    // The track picker's first suggestion, when it would be asked.
                    let asked = self.add_ask && m.info.video().is_some() && m.info.audio().next().is_some();
                    let at = t + len;
                    let ok = match stream {
                        Some(st) => sk.add_stream(id, st, at, target),
                        None if asked => {
                            let plan = sk.default_plan(id, target);
                            sk.insert_media_with(id, at, target, Some(&plan))
                        }
                        None => sk.insert_media(id, at, target),
                    };
                    if ok {
                        placed.extend(&sk.selected);
                        len += dur;
                    } else if placed.is_empty() {
                        // (Shown where it can't go.)
                        return Landing { at: t, len: dur, ..Default::default() };
                    }
                }
            }
            Dropping::Highlight(id) => {
                let had: HashSet<u64> = self.clips.iter().map(|c| c.hl.1).collect();
                sk.place_highlight(*id, t, place.split_insert);
                placed = sk.clips.iter().filter(|c| c.hl.0 == *id && !had.contains(&c.hl.1)).map(|c| c.id).collect();
                len = self.highlights.iter().find(|h| h.id == *id).map_or(0.0, |h| h.len);
            }
            Dropping::Title(d) => {
                title = Some(sk.place_title((**d).clone(), t, place));
                len = d.len.max(0.5);
            }
        }
        if placed.is_empty() && title.is_none() {
            return Landing { at: t, len, ..Default::default() };
        }
        // New video channels go in above the others (below old Titles tracks),
        // new audio ones at the end: the sketch's rows as the project's.
        let video = |e: &Editor| e.tracks.iter().filter(|t| t.kind == TrackKind::Video).count();
        let lead = self.tracks.iter().take_while(|t| t.kind == TrackKind::Video && t.titles).count();
        let nv = video(&sk) - video(self);
        let row = |i: usize| match i {
            i if i < lead => Row::Track(i),
            i if i < lead + nv => Row::New(TrackKind::Video, lead + nv - 1 - i),
            i if i - nv < self.tracks.len() => Row::Track(i - nv),
            i => Row::New(TrackKind::Audio, i - nv - self.tracks.len()),
        };
        let folds = sk.folds();
        let mut l = Landing { ok: true, at: f64::MAX, len, ..Default::default() };
        let was: std::collections::HashMap<u64, f64> = self.clips.iter().map(|c| (c.id, c.start)).collect();
        for c in &sk.clips {
            let (start, end) = (folds[c.track].edit(c.start), folds[c.track].edit_end(c.end()));
            if placed.contains(&c.id) {
                let tr = &sk.tracks[c.track];
                l.ghosts.push(Ghost { row: row(c.track), start, end, name: c.label.clone(), channel: tr.name.clone(), color: tr.color });
                l.at = l.at.min(start);
                continue;
            }
            match was.get(&c.id) {
                Some(s) if (s - c.start).abs() < 1e-6 => {}
                old => {
                    // (The far half of a clip cut at the drop is new, and moves too.)
                    l.moved.push((row(c.track), start, end));
                    l.shift = l.shift.max(old.map_or(0.0, |s| c.start - s));
                }
            }
        }
        if !l.moved.is_empty() && l.shift == 0.0 {
            l.shift = len;
        }
        if let Some(ti) = title.and_then(|i| sk.titles.get(i)) {
            l.at = ti.start;
            let stays = |o: &crate::app::titles::Title| sk.titles.iter().any(|x| !std::ptr::eq(x, ti) && (x.start - o.start).abs() < 1e-6 && (x.end - o.end).abs() < 1e-6);
            if self.titles.iter().any(|o| !stays(o)) {
                l.shift = len;
            }
            l.ghosts.push(Ghost { row: Row::Titles, start: ti.start, end: ti.end, name: "Title".into(), channel: "Titles".into(), color: 0 });
        }
        l
    }
}

impl Landing {
    /// What the drop does, in words: where and on what, then what moves.
    pub fn words(&self, ed: &Editor) -> (String, Option<String>) {
        if !self.ok {
            return ("Can't go here".into(), Some("A locked channel is in the way".into()));
        }
        let mut on: Vec<&str> = Vec::new();
        let mut new: Vec<&str> = Vec::new();
        for g in &self.ghosts {
            let v = if matches!(g.row, Row::New(..)) { &mut new } else { &mut on };
            if !v.contains(&g.channel.as_str()) {
                v.push(&g.channel);
            }
        }
        let list = |v: &[&str]| match v.len() {
            0..=4 => v.join(" + "),
            n => format!("{} + {} more", v[..3].join(" + "), n - 3),
        };
        let mut a = format!("Lands at {}", ed.timecode(self.at));
        if !on.is_empty() {
            a += &format!(" on {}", list(&on));
        }
        if !new.is_empty() {
            a += &format!("{} new {}", if on.is_empty() { " on" } else { ", and" }, list(&new));
        }
        (a, (self.shift > 1e-6).then(|| format!("What comes after moves {:.1} s later", self.shift)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests_support::add;
    use super::*;

    type Laid = Vec<(String, i64, i64)>;

    /// (channel, start, end in ms) of everything a drop put down.
    fn laid(ed: &Editor, had: &[u64]) -> Laid {
        let mut v: Laid = ed.clips.iter().filter(|c| !had.contains(&c.id)).map(|c| (ed.tracks[c.track].name.clone(), (c.start * 1000.0).round() as i64, (c.end() * 1000.0).round() as i64)).collect();
        v.sort();
        v
    }

    fn two_clips() -> Editor {
        let mut ed = Editor::default();
        ed.add_ask = false;
        for (at, d) in [(0.0, 4.0), (6.0, 4.0)] {
            let m = add(&mut ed, 1, d);
            ed.insert_media(m, at, None);
        }
        ed
    }

    /// What is shown is what the drop does: on free space, onto a clip, with
    /// Ctrl, for several files and several sounds, aimed at each channel; and
    /// showing it changes nothing in the project.
    #[test]
    fn a_landing_is_what_the_drop_does() {
        for case in 0..216 {
            let (sounds, files) = ([0, 1, 3][case % 3], 1 + case / 3 % 2);
            let t = [0.0, 1.0, 3.0, 4.5, 7.0, 12.0][case / 6 % 6];
            let target = [None, Some(0), Some(1)][case / 36 % 3];
            let place = Place { new_track: case / 108 == 1, split_insert: false };
            let mut ed = two_clips();
            let ids: Vec<u64> = (0..files).map(|_| add(&mut ed, sounds, 3.0)).collect();
            let (text, undo) = (ed.project_text(None, false), ed.undo.len());
            let l = ed.landing_for(&Dropping::Media(ids.clone(), None), t, target, place);
            assert_eq!((ed.project_text(None, false), ed.undo.len()), (text, undo), "nothing changed");
            let old: Vec<(u64, f64)> = ed.clips.iter().map(|c| (c.id, c.start)).collect();
            let had: Vec<u64> = old.iter().map(|o| o.0).collect();
            ed.place = place;
            for (k, id) in ids.iter().enumerate() {
                assert!(ed.request_add(*id, t + 3.0 * k as f64, target));
            }
            let mut shown: Laid = l.ghosts.iter().map(|g| (g.channel.clone(), (g.start * 1000.0).round() as i64, (g.end * 1000.0).round() as i64)).collect();
            shown.sort();
            assert!(l.ok);
            assert_eq!(shown, laid(&ed, &had), "{sounds} sounds, {files} files at {t} on {target:?}, {place:?}");
            let moved = old.iter().filter(|(id, s)| ed.clip(*id).unwrap().start != *s).count();
            assert_eq!(l.moved.len(), moved);
            assert_eq!(l.shift > 0.0, moved > 0);
        }
    }

    /// Alt cuts what is there: the far half is shown moving. A locked channel
    /// refuses. New channels are told from the ones there.
    #[test]
    fn alt_locked_and_new_channels() {
        let mut ed = two_clips();
        let m = add(&mut ed, 2, 3.0);
        let alt = Place { new_track: false, split_insert: true };
        let l = ed.landing_for(&Dropping::Media(vec![m], None), 2.0, None, alt);
        assert_eq!((l.at, l.shift), (2.0, 3.0));
        assert_eq!(l.moved.len(), 4, "the far half and the later clip, picture and sound");
        assert!(l.ghosts.iter().any(|g| g.row == Row::New(TrackKind::Audio, 0) && g.channel == "A2"));
        assert!(l.words(&ed).0.contains("new A2"), "{:?}", l.words(&ed));
        ed.landing = None;
        let ctrl = Place { new_track: true, split_insert: false };
        let l = ed.landing_for(&Dropping::Media(vec![m], None), 1.0, None, ctrl);
        assert!(l.ghosts.iter().any(|g| g.row == Row::New(TrackKind::Video, 0) && g.channel == "V2"));
        assert!(l.moved.is_empty());
        ed.landing = None;
        ed.tracks[0].locked = true;
        let l = ed.landing_for(&Dropping::Media(vec![m], None), 12.0, None, Place::default());
        assert!(!l.ok && l.ghosts.is_empty() && l.len == 3.0);
    }

    /// Files not imported yet, highlights and titles.
    #[test]
    fn files_highlights_and_titles_land_too() {
        let mut ed = two_clips();
        let info = super::super::tests_support::fake_media(1, 5.0);
        let on = vec![true; info.streams.len()];
        let n = ed.media.len();
        let l = ed.landing_for(&Dropping::Files(Arc::new(vec![(info, on)])), 12.0, None, Place::default());
        assert_eq!((l.ghosts.len(), l.at, ed.media.len()), (2, 12.0, n), "not imported by looking");
        ed.landing = None;
        let h = ed.add_highlight(1.0, 3.0).unwrap();
        let l = ed.landing_for(&Dropping::Highlight(h), 20.0, None, Place::default());
        assert_eq!((l.ghosts.len(), l.at, l.shift), (2, 20.0, 0.0));
        ed.landing = None;
        let d = crate::app::design::builtin_presets()[0].clone();
        ed.place_title(d.clone(), 0.0, Place::default());
        let l = ed.landing_for(&Dropping::Title(Box::new(d)), 0.1, None, Place::default());
        assert_eq!((l.ghosts[0].row, l.at), (Row::Titles, 0.0), "its nearer edge");
        assert!(l.shift > 0.0, "the title there makes room");
        assert_eq!(ed.titles.len(), 1);
    }
}
