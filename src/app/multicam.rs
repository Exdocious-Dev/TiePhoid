// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Multicam: several camera angles of the same moment (synced by sound with
//! Sync, or lined up by hand), cut between while playing.
//!
//! Make multicam puts a "Multicam" video track on top with angle 1 on it.
//! Choosing angle k (a key, the buttons under the program monitor, or the
//! menu) cuts that track at the playhead to angle k's footage of the same
//! moment. The cuts are ordinary clips: trim, roll or delete them as usual;
//! the angles stay underneath, whole.

use super::editor::{Clip, Editor, TrackKind};

/// The label of the track the cuts go on.
pub const TRACK: &str = "Multicam";
/// Angles that have a key / button (more can be in a multicam, cut from the menu).
pub const KEYS: usize = 4;

const EPS: f64 = 1e-6;

impl Editor {
    /// The multicam track (index), if there is one.
    pub fn multicam_track(&self) -> Option<usize> {
        self.tracks.iter().position(|t| t.kind == TrackKind::Video && t.label == TRACK)
    }

    /// The angles still in the edit: (clip id, name).
    pub fn multicam_angles(&self) -> Vec<(u64, String)> {
        self.multicam
            .iter()
            .filter_map(|id| self.clip(*id))
            .map(|c| {
                let tn = self.tracks.get(c.track).map(|t| if t.label.is_empty() { t.name.clone() } else { t.label.clone() }).unwrap_or_default();
                (c.id, if c.label.is_empty() { tn } else { c.label.clone() })
            })
            .collect()
    }

    /// Multicam view: the angles (up to four) as clips placed in the four
    /// quarters of the picture, for the program monitor. None when it's off.
    pub fn multicam_grid(&self) -> Option<Vec<Clip>> {
        if !self.multicam_view || self.multicam_track().is_none() {
            return None;
        }
        let angles = self.multicam_angles();
        if angles.is_empty() {
            return None;
        }
        Some(
            angles
                .iter()
                .take(KEYS)
                .enumerate()
                .filter_map(|(k, (id, _))| {
                    let mut c = self.clip(*id)?.clone();
                    c.xf = super::compose::Transform { scale: 0.5, x: if k % 2 == 0 { -0.25 } else { 0.25 }, y: if k < 2 { -0.25 } else { 0.25 }, ..Default::default() };
                    c.keys.clear();
                    c.tin = None;
                    c.tout = None;
                    Some(c)
                })
                .collect(),
        )
    }

    /// The selected video clips (2 or more) become a multicam's angles, in
    /// track order (V1 first). Their sound: only angle 1's tracks stay on.
    pub fn make_multicam(&mut self, ids: &[u64]) -> String {
        let group = self.whole_groups(ids);
        let mut angles: Vec<Clip> = self.clips.iter().filter(|c| group.contains(&c.id) && c.kind == TrackKind::Video && self.multicam_track() != Some(c.track)).cloned().collect();
        angles.sort_by_key(|c| (self.track_pos(c.track), c.start.to_bits()));
        if angles.len() < 2 {
            return "Select two or more video clips of the same moment (one per camera; Sync lines them up by sound)".into();
        }
        if angles.iter().any(|c| c.speed <= 0.0) {
            return "A freeze frame can't be an angle".into();
        }
        let (a, b) = angles.iter().fold((f64::MAX, f64::MIN), |(a, b), c| (a.min(c.start), b.max(c.end())));
        let overlap = angles.iter().fold((f64::MIN, f64::MAX), |(a, b), c| (a.max(c.start), b.min(c.end())));
        self.begin_edit("Make multicam");
        let track = match self.multicam_track() {
            Some(t) => {
                // A new multicam: the old cuts go.
                self.clips.retain(|c| c.track != t);
                t
            }
            None => self.add_track(TrackKind::Video, TRACK),
        };
        // (add_track moved the angles' tracks.)
        let first = self.clip(angles[0].id).cloned().unwrap_or_else(|| angles[0].clone());
        let mut p = first.clone();
        p.id = self.new_id();
        p.link = 0;
        p.track = track;
        p.tin = None;
        p.tout = None;
        p.hl = (0, 0, 0.0, 0);
        self.clips.push(p);
        self.multicam = angles.iter().map(|c| c.id).collect();
        // Sound from angle 1 only (the others' audio tracks muted, unless angle 1 uses them too).
        let mut keep = std::collections::HashSet::new();
        let mut mute = std::collections::HashSet::new();
        for (k, ang) in angles.iter().enumerate() {
            for c in self.clips.iter().filter(|c| c.link == ang.link && ang.link != 0 && c.kind == TrackKind::Audio) {
                if k == 0 { keep.insert(c.track) } else { mute.insert(c.track) };
            }
        }
        let mut muted = 0;
        for t in mute.difference(&keep) {
            if self.tracks[*t].enabled {
                self.tracks[*t].enabled = false;
                muted += 1;
            }
        }
        self.update_duration_pub();
        let sync = if overlap.0 >= overlap.1 { " (they don't overlap in time: sync them first, Edit > Sync)" } else { "" };
        let snd = if muted > 0 { format!("; sound from angle 1, {muted} other audio channel(s) muted") } else { String::new() };
        format!(
            "Multicam of {} angles from {} to {}{sync}{snd}: play, and press an angle's key (or click its button under the program monitor) to cut to it",
            angles.len(),
            self.timecode(a),
            self.timecode(b)
        )
    }

    /// Cuts the multicam track to angle `k` (0 = angle 1) at `t`, until the
    /// next cut (or the angle's end). One undo step.
    pub fn multicam_cut(&mut self, k: usize, t: f64) -> String {
        let Some(track) = self.multicam_track() else { return "No multicam yet: select the angles' clips, then Make multicam".into() };
        let angles = self.multicam_angles();
        let Some((aid, name)) = angles.get(k).cloned() else { return format!("The multicam has no angle {}", k + 1) };
        let Some(a) = self.clip(aid).cloned() else { return String::new() };
        if self.tracks[track].locked {
            return "The Multicam channel is locked".into();
        }
        let t = self.snap_frame(t);
        if t < a.start - EPS || t >= a.end() - EPS {
            return format!("Angle {} ({name}) has no footage here", k + 1);
        }
        let on = |c: &Clip| c.track == track && c.start <= t + EPS && t < c.end() - EPS;
        let piece = self.clips.iter().position(on);
        // Already showing this angle here?
        if let Some(i) = piece {
            let p = &self.clips[i];
            if p.media == a.media && p.stream == a.stream && (p.src_at(t) - a.src_at(t)).abs() < 1e-3 {
                return format!("Angle {} ({name}) already shows here", k + 1);
            }
        }
        self.begin_edit(&format!("Multicam: angle {}", k + 1));
        let next = self.clips.iter().filter(|c| c.track == track && c.start > t + EPS).map(|c| c.start).fold(f64::INFINITY, f64::min);
        let end = match piece {
            Some(i) => {
                let p = self.clips[i].clone();
                if t > p.start + EPS {
                    self.clips[i].dur = t - p.start;
                    self.clips[i].tout = None;
                } else {
                    self.clips.remove(i);
                }
                p.end().min(next)
            }
            None => next,
        }
        .min(a.end());
        let mut n = a.clone();
        n.id = self.new_id();
        n.link = 0;
        n.track = track;
        n.start = t;
        n.in_point = a.src_at(t);
        n.dur = (end - t).max(self.frame());
        n.tin = None;
        n.tout = None;
        n.hl = (0, 0, 0.0, 0);
        self.clips.push(n);
        // Two pieces of the same angle side by side become one.
        self.join_multicam_pieces(track);
        // The switch is a cut: an auto transition there if that's on.
        self.auto_at(crate::app::transitions::src::MULTICAM, &[t]);
        self.update_duration_pub();
        format!("Angle {} ({name}) from {}", k + 1, self.timecode(t))
    }

    /// Neighbouring pieces on the multicam track showing the same footage
    /// continuously are joined.
    fn join_multicam_pieces(&mut self, track: usize) {
        let mut ids: Vec<(f64, u64)> = self.clips.iter().filter(|c| c.track == track).map(|c| (c.start, c.id)).collect();
        ids.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut k = 1;
        while k < ids.len() {
            let (Some(a), Some(b)) = (self.clip(ids[k - 1].1).cloned(), self.clip(ids[k].1).cloned()) else { break };
            let joined = a.media == b.media && a.stream == b.stream && (a.end() - b.start).abs() < EPS && (a.src_at(b.start) - b.in_point).abs() < 1e-3 && a.speed == b.speed && a.ramp.is_empty() && b.ramp.is_empty() && !a.reverse && !b.reverse;
            if joined {
                if let Some(c) = self.clips.iter_mut().find(|c| c.id == a.id) {
                    c.dur += b.dur;
                    c.tout = b.tout.clone();
                }
                self.clips.retain(|c| c.id != b.id);
                ids.remove(k);
            } else {
                k += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::editor::{tests_support, Editor, TrackKind};

    /// Two angles: make a multicam, cut to angle 2 and back while "playing";
    /// the cuts show the same moment of each camera; one undo per cut.
    #[test]
    fn cutting_between_two_angles() {
        let mut e = Editor::default();
        let a = tests_support::add(&mut e, 1, 20.0);
        let b = tests_support::add(&mut e, 2, 20.0);
        e.insert_media(b, 0.0, None);
        e.insert_media(a, 0.0, None);
        // Camera B started 2 s later: its clips sit at 2 s on tracks of their own.
        let v2 = e.add_track(TrackKind::Video, "");
        let a2: Vec<usize> = (0..3).map(|_| e.add_track(TrackKind::Audio, "")).collect();
        let mut k = 0;
        for c in e.clips.iter_mut().filter(|c| c.media == b) {
            c.start = 2.0;
            c.track = if c.kind == TrackKind::Video {
                v2
            } else {
                k += 1;
                a2[k - 1]
            };
        }
        let ids: Vec<u64> = e.clips.iter().filter(|c| c.kind == TrackKind::Video).map(|c| c.id).collect();
        assert!(e.make_multicam(&ids[..1]).contains("two or more"));
        let msg = e.make_multicam(&ids);
        assert!(msg.starts_with("Multicam of 2 angles"), "{msg}");
        let mt = e.multicam_track().unwrap();
        let on = |e: &Editor| {
            let mut v: Vec<(f64, f64, u64, f64)> = e.clips.iter().filter(|c| c.track == mt).map(|c| (c.start, c.dur, c.media, c.in_point)).collect();
            v.sort_by(|x, y| x.0.total_cmp(&y.0));
            v
        };
        assert_eq!(on(&e).len(), 1);
        assert_eq!(on(&e)[0].2, a, "angle 1 to start with");
        // Angle 2 at 5 s: camera B's footage of 5 s is 3 s into it.
        let m = e.multicam_cut(1, 5.0);
        assert!(m.starts_with("Angle 2"), "{m}");
        let v = on(&e);
        assert_eq!(v.len(), 2);
        assert!((v[0].1 - 5.0).abs() < 1e-6, "{v:?}");
        assert_eq!(v[1].2, b);
        assert!((v[1].0 - 5.0).abs() < 1e-6 && (v[1].3 - 3.0).abs() < 1e-6);
        assert!((v[1].0 + v[1].1 - 20.0).abs() < 1e-6, "to the end of angle 1's piece");
        // Back to angle 1 at 9 s: three pieces; angle 1 continues where it would be.
        e.multicam_cut(0, 9.0);
        let v = on(&e);
        assert_eq!(v.len(), 3);
        assert_eq!(v[2].2, a);
        assert!((v[2].3 - 9.0).abs() < 1e-6);
        assert!(e.multicam_cut(0, 12.0).contains("already shows"));
        // Undo the last cut: angle 2 runs on again as one piece.
        e.undo();
        assert_eq!(on(&e).len(), 2);
        // Angle 2 before it starts (camera B began at 2 s).
        assert!(e.multicam_cut(1, 1.0).contains("no footage"));
        // Multicam view: the angles in the quarters of the picture.
        assert!(e.multicam_grid().is_none());
        e.multicam_view = true;
        let g = e.multicam_grid().unwrap();
        assert_eq!(g.len(), 2);
        assert!((g[0].xf.scale - 0.5).abs() < 1e-6 && g[0].xf.x < 0.0 && g[1].xf.x > 0.0 && g[0].xf.y < 0.0);
        assert!(g.iter().all(|c| e.multicam_track() != Some(c.track)));
        // Kept in the project.
        let mut back = Editor::default();
        back.load_project_text(&e.project_text(None, false), None).unwrap();
        assert_eq!(back.multicam_angles().len(), 2);
    }
}
