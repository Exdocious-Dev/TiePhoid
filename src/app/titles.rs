//! Titles: designs (layers of text and pictures moved by keyframes, see
//! design.rs) placed on the Titles banner bar (like Areas / Captions — not a
//! video track). They act like clips there - select, move, trim, delete,
//! duplicate - and are drawn over the picture like a video overlay, in the
//! preview and in exports. The bar appears once the first title exists. Made
//! and changed in the Title designer window. Saved with the project, part of
//! undo, moved by Finish and by ripple edits.

use super::design::Design;
use super::editor::Editor;

#[derive(Clone, Debug, PartialEq)]
pub struct Title {
    pub start: f64,
    pub end: f64,
    pub design: Design,
}

impl Title {
    /// The text of its first text layer (for labels).
    pub fn label(&self) -> String {
        self.design
            .layers
            .iter()
            .find_map(|l| match &l.content {
                super::design::Content::Text { text, .. } => Some(text.lines().next().unwrap_or("").to_string()),
                _ => None,
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.design.name.clone())
    }

    /// Whether a layer sits in the bottom part of the frame at `now` (captions then move to the top).
    pub fn at_bottom(&self, now: f64) -> bool {
        self.design.layers.iter().any(|l| {
            let k = l.state(now - self.start);
            k.opacity > 0.05 && k.y > 0.62
        })
    }
}

/// Draws a title over the picture in `frame` (the preview).
pub fn draw_ui(ui: &mut crate::ui::Ui, frame: crate::gfx::Rect, t: &Title, now: f64) {
    super::design::draw_canvas(ui.c, frame, &t.design, now - t.start);
}

/// Draws a title into a planar 4:2:0 frame (exports).
pub fn burn_i420(buf: &mut [u8], w: usize, h: usize, t: &Title, now: f64) {
    super::design::burn_i420(buf, w, h, &t.design, now - t.start);
}

impl Editor {
    /// Titles in played time (closed flags left out), for preview and export.
    pub fn played_titles(&self) -> Vec<Title> {
        let cuts = self.cut_ranges();
        self.titles
            .iter()
            .filter_map(|t| {
                let (a, b) = (super::editor::areas::map_to_play(&cuts, t.start), super::editor::areas::map_to_play(&cuts, t.end));
                (b - a >= 0.1).then(|| Title { start: a, end: b, ..t.clone() })
            })
            .collect()
    }

    /// Places a design at the playhead (as long as the design); returns its index. Undoable.
    pub fn add_title(&mut self, design: Design) -> usize {
        self.record_edit("Add title");
        let t = self.snap_frame(self.program.position);
        let len = design.len.max(0.5);
        self.titles.push(Title { start: t, end: t + len, design });
        self.titles.sort_by(|a, b| a.start.total_cmp(&b.start));
        let i = self.titles.iter().position(|x| x.start == t).unwrap_or(0);
        self.title_sel = Some(i);
        i
    }

    /// Drops a title at `t` on the Titles bar, with the media rules: Ctrl
    /// (`place.new_track`): exactly there, nothing else moves; Alt
    /// (`place.split_insert`): exactly there, the titles from there on move
    /// later to make room; neither: onto a title it goes to that title's
    /// nearer edge, and titles in the way move later. Undoable; returns its index.
    pub fn place_title(&mut self, design: Design, t: f64, place: super::editor::Place) -> usize {
        self.record_edit("Add title");
        let len = design.len.max(0.5);
        let mut at = self.snap_frame(t.max(0.0));
        if !place.new_track {
            if !place.split_insert {
                if let Some(o) = self.titles.iter().find(|o| at > o.start + 1e-6 && at < o.end - 1e-6) {
                    at = if at - o.start < o.end - at { o.start } else { o.end };
                }
            }
            if self.titles.iter().any(|o| o.start < at + len - 1e-6 && o.end > at + 1e-6) || place.split_insert {
                for o in self.titles.iter_mut().filter(|o| o.start >= at - 1e-6) {
                    o.start += len;
                    o.end += len;
                }
            }
        }
        self.titles.push(Title { start: at, end: at + len, design });
        self.titles.sort_by(|a, b| a.start.total_cmp(&b.start));
        let i = self.titles.iter().position(|x| x.start == at && (x.end - at - len).abs() < 1e-9).unwrap_or(0);
        self.title_sel = Some(i);
        i
    }

    /// Removes title `i`. Undoable.
    pub fn delete_title(&mut self, i: usize) -> bool {
        if i >= self.titles.len() {
            return false;
        }
        self.record_edit("Delete title");
        self.titles.remove(i);
        self.title_sel = None;
        true
    }

    /// A copy of title `i` right after it. Undoable.
    pub fn duplicate_title(&mut self, i: usize) -> Option<usize> {
        let t = self.titles.get(i)?.clone();
        self.record_edit("Duplicate title");
        let len = t.end - t.start;
        self.titles.push(Title { start: t.end, end: t.end + len, ..t });
        self.titles.sort_by(|a, b| a.start.total_cmp(&b.start));
        let at = self.titles.iter().position(|x| (x.start - (self.titles[i.min(self.titles.len() - 1)].end)).abs() < 1e-9);
        self.title_sel = at;
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_place_duplicate_and_delete() {
        let mut ed = Editor::default();
        ed.program.position = 2.0;
        let d = super::super::design::builtin_presets()[2].clone();
        let i = ed.add_title(d.clone());
        assert_eq!((ed.titles[i].start, ed.titles[i].end), (2.0, 2.0 + d.len));
        assert_eq!(ed.titles[i].label(), "WOW!");
        let j = ed.duplicate_title(i).unwrap();
        assert_eq!(ed.titles.len(), 2);
        assert!((ed.titles[j].start - (2.0 + d.len)).abs() < 1e-9);
        assert!(ed.delete_title(0));
        assert_eq!(ed.titles.len(), 1);
        ed.undo();
        assert_eq!(ed.titles.len(), 2);
    }
}
