// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Socials: timeline ranges for Shorts / Reels / vertical export.
//! Like highlights they mark a stretch on the ruler, but they do not freeze
//! clips. Object tracking for Vertical / Zoom writes **social** (blue)
//! keyframes that normal export ignores; exporting a Social compounds orange
//! (normal) and blue keys, uses a vertical filled frame, and keeps the
//! subject centred with no letterbox bars.
//!
//! Project files still store them as `shot` records (stable id); the UI name is Social.

use super::editor::Editor;

/// The shortest a shot may be.
pub const MIN_LEN: f64 = 0.2;
/// Two clicks on a Social this close (ms) are a double-click: it is renamed, not played.
pub const DOUBLE_CLICK_MS: u128 = 400;

#[derive(Clone, Debug)]
pub struct Shot {
    pub id: u64,
    pub name: String,
    pub start: f64,
    pub end: f64,
}

impl Shot {
    pub fn len(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

impl Editor {
    /// Shot covering timeline time `t`, if any (the shortest if several overlap).
    pub fn shot_at(&self, t: f64) -> Option<&Shot> {
        self.shots
            .iter()
            .filter(|s| t >= s.start - 1e-9 && t < s.end - 1e-9)
            .min_by(|a, b| a.len().total_cmp(&b.len()))
    }

    /// Adds a shot over [a, b). Undoable. Returns its id.
    pub fn add_shot(&mut self, a: f64, b: f64) -> Option<u64> {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if b - a < MIN_LEN {
            return None;
        }
        self.update_duration_pub();
        let end = self.program_duration().max(a + MIN_LEN);
        let a = a.clamp(0.0, end);
        let b = b.clamp(a + MIN_LEN, end.max(a + MIN_LEN));
        self.record_edit("Add Social");
        let id = self.new_id();
        let n = self.shots.len() + 1;
        self.shots.push(Shot { id, name: format!("Social {n}"), start: a, end: b });
        self.shots.sort_by(|p, q| p.start.total_cmp(&q.start));
        Some(id)
    }

    /// Opens the small box that names shot `id` (at screen x, y).
    pub fn name_shot(&mut self, id: u64, x: i32, y: i32) {
        let Some(name) = self.shots.iter().find(|s| s.id == id).map(|s| s.name.clone()) else { return };
        self.naming_field.set(&name);
        self.naming_field.select_all();
        self.naming_field.focused = true;
        self.shot_naming = Some((x, y, id));
    }

    /// A Social clicked once plays when no second click (to rename it) came
    /// in time; its name, when it starts.
    pub fn shot_play_due(&mut self) -> Option<String> {
        let (id, at) = self.shot_click?;
        if at.elapsed().as_millis() < DOUBLE_CLICK_MS {
            return None;
        }
        self.shot_click = None;
        if self.shot_naming.is_some() {
            return None;
        }
        let sh = self.shots.iter().find(|s| s.id == id)?;
        let (start, secs, name) = (sh.start, sh.end - sh.start, sh.name.clone());
        self.listen(start, secs);
        Some(name)
    }

    /// Milliseconds until a clicked Social plays (for the next frame).
    pub fn shot_play_wait(&self) -> Option<u32> {
        let (_, at) = self.shot_click?;
        Some((DOUBLE_CLICK_MS.saturating_sub(at.elapsed().as_millis()) as u32).max(1))
    }

    /// Renames shot `id`. Undoable.
    pub fn rename_shot(&mut self, id: u64, name: String) -> bool {
        let Some(s) = self.shots.iter().find(|s| s.id == id) else { return false };
        let name = name.trim().to_string();
        if name.is_empty() || name == s.name {
            return false;
        }
        self.record_edit("Rename Social");
        if let Some(s) = self.shots.iter_mut().find(|s| s.id == id) {
            s.name = name;
        }
        true
    }

    /// Moves / resizes shot `id` to [a, b). Undoable.
    pub fn set_shot_span(&mut self, id: u64, a: f64, b: f64) -> bool {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if b - a < MIN_LEN {
            return false;
        }
        let a = a.max(0.0);
        let b = b.max(a + MIN_LEN);
        let Some(s) = self.shots.iter().find(|s| s.id == id) else { return false };
        if (s.start - a).abs() < 1e-9 && (s.end - b).abs() < 1e-9 {
            return false;
        }
        self.record_edit("Resize Social");
        self.nudge_shot_span(id, a, b);
        true
    }

    /// Live resize while a strip end is dragged (undo already recorded on press).
    pub fn nudge_shot_span(&mut self, id: u64, a: f64, b: f64) {
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if let Some(s) = self.shots.iter_mut().find(|s| s.id == id) {
            s.start = a.max(0.0);
            s.end = b.max(s.start + MIN_LEN);
        }
    }

    /// Drags one end of shot `id` to time `t` (`part` 0 = start, 1 = end).
    pub fn nudge_shot_edge(&mut self, id: u64, part: u8, t: f64) {
        let Some(s) = self.shots.iter().find(|s| s.id == id).cloned() else { return };
        if part == 0 {
            self.nudge_shot_span(id, t.min(s.end - MIN_LEN), s.end);
        } else {
            self.nudge_shot_span(id, s.start, t.max(s.start + MIN_LEN));
        }
    }

    /// Removes shot `id`. Undoable. Social keyframes on clips are kept (they
    /// stay unused in normal export until another social export uses them).
    pub fn delete_shot(&mut self, id: u64) -> bool {
        if !self.shots.iter().any(|s| s.id == id) {
            return false;
        }
        self.record_edit("Delete Social");
        self.shots.retain(|s| s.id != id);
        if self.shot_sel == Some(id) {
            self.shot_sel = None;
        }
        true
    }

    /// Shot over In/Out when both marks are set, else the selected clips' span,
    /// else ±1 s at the playhead.
    pub fn add_shot_around_playhead(&mut self) -> Option<u64> {
        if self.mark_in.is_some() && self.mark_out.is_some() {
            let (a, b) = self.in_out();
            return self.add_shot(a, b);
        }
        let sel: Vec<&super::editor::Clip> = self.clips.iter().filter(|c| self.selected.contains(&c.id)).collect();
        if !sel.is_empty() {
            let a = sel.iter().map(|c| c.start).fold(f64::INFINITY, f64::min);
            let b = sel.iter().map(|c| c.end()).fold(0.0_f64, f64::max);
            return self.add_shot(a, b);
        }
        let t = self.program.position;
        self.add_shot((t - 1.0).max(0.0), (t + 1.0).min(self.duration.max(t + 1.0)))
    }
}

#[cfg(test)]
mod tests {
    use crate::app::compose::{keyed, with_social_keys};
    use crate::app::editor::{tests_support, Editor, TrackKind};
    use crate::app::export::Quality;
    use crate::app::export_dialog::ExportDialog;
    use crate::app::prefs::Prefs;

    #[test]
    fn shot_span_and_lookup() {
        let mut ed = Editor::default();
        ed.duration = 20.0;
        let id = ed.add_shot(2.0, 5.0).expect("shot");
        assert_eq!(ed.shots.len(), 1);
        assert_eq!(ed.shot_at(3.0).map(|s| s.id), Some(id));
        assert!(ed.shot_at(1.0).is_none());
        assert!(ed.set_shot_span(id, 1.0, 4.0));
        assert_eq!(ed.shot_at(1.5).map(|s| s.id), Some(id));
        assert!(ed.rename_shot(id, "Shorts A".into()));
        assert_eq!(ed.shots[0].name, "Shorts A");
        // One click plays once the double-click time has passed; a rename doesn't play.
        let long_ago = std::time::Instant::now() - std::time::Duration::from_millis(super::DOUBLE_CLICK_MS as u64 + 50);
        ed.shot_click = Some((id, std::time::Instant::now()));
        assert!(ed.shot_play_due().is_none() && !ed.program.playing && ed.shot_play_wait().is_some());
        ed.shot_click = Some((id, long_ago));
        ed.name_shot(id, 0, 0);
        assert!(ed.shot_play_due().is_none() && !ed.program.playing && ed.shot_click.is_none());
        ed.shot_naming = None;
        ed.shot_click = Some((id, long_ago));
        assert_eq!(ed.shot_play_due().as_deref(), Some("Shorts A"));
        assert!(ed.program.playing && ed.shot_play_wait().is_none());
        ed.program.playing = false;
        assert!(ed.delete_shot(id));
        assert!(ed.shots.is_empty());
        ed.duration = 10.0;
        ed.program.position = 3.0;
        let id = ed.add_shot_around_playhead().expect("around");
        assert!(ed.shot_at(3.0).map(|s| s.id) == Some(id));
    }

    /// Practical path: mark a shot, track Vertical onto blue keys, export that
    /// shot → social+fill+vertical range; normal export leaves blue unused.
    #[test]
    fn shot_tracking_export_uses_blue_only_for_that_shot() {
        let mut ed = Editor::default();
        let m = tests_support::add(&mut ed, 1, 10.0);
        ed.insert_media(m, 0.0, None);
        let c = ed.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().clone();
        let sid = ed.add_shot(1.0, 4.0).expect("shot");
        ed.shot_sel = Some(sid);
        let path: Vec<(f64, f32, f32)> = (0..7).map(|k| (1.0 + k as f64 * 0.4, 0.35, 0.5)).collect();
        let msg = ed.apply_frame(c.id, &path, &[1.0; 7], 1, 1.0, 1.5);
        assert!(msg.contains("social"), "{msg}");
        let clip = ed.clip(c.id).unwrap().clone();
        assert!(clip.keys.is_empty(), "orange lane must stay empty");
        assert!(!clip.social_keys.is_empty());
        assert!((keyed(&clip, 2.0).scale - 1.0).abs() < 0.2, "normal compose ignores blue");
        let social_scale = with_social_keys(true, || keyed(&clip, 2.0)).scale;
        assert!(social_scale > 1.2, "social compose uses blue: {social_scale}");

        // Picture-only export (no waiting on audio decode in unit tests).
        for t in ed.tracks.iter_mut().filter(|t| t.kind == TrackKind::Audio) {
            t.enabled = false;
        }
        let prefs = Prefs::load();
        let mut dlg = ExportDialog::new(&ed, &prefs);
        dlg.pick_first_shot(&ed);
        let (social, fill, w, h) = dlg.test_social_defaults();
        assert!(social && fill && w == 1080 && h == 1920, "shot media → social+fill+9:16");
        let (a, b) = dlg.test_range(&ed);
        assert!((b - a - 3.0).abs() < 0.05, "dialog range is the shot span {a}..{b}");
        let path = std::env::temp_dir().join("tiephoid_shot_export_test.mp4");
        let mut job = crate::app::export::ExportJob::from_editor(&ed, path, (a, b), w, h, Quality::Small).unwrap();
        job.fill = fill;
        job.social = social;
        assert!(job.social && job.fill);
        assert!((job.range.1 - job.range.0 - 3.0).abs() < 0.05, "exports the shot span {:?}", job.range);

        let other = ed.add_shot(5.0, 7.0).expect("other");
        assert_ne!(other, sid);
        assert_eq!(ed.shots[0].id, sid);
        // Keep Media on `sid` while deleting the later shot — must not jump.
        ed.delete_shot(other);
        let (a2, b2) = dlg.test_range(&ed);
        assert!((a2 - a).abs() < 1e-9 && (b2 - b).abs() < 1e-9, "shot id still selects the same span");
    }
}
