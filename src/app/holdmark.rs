// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Marking while the video plays by holding a tool's key (Preferences >
//! Timeline, off at first): Cut area suggests a cut, Highlight and Social
//! mark theirs, from the moment the key went down to the moment it is let go.
//! Held for less than a second it is an ordinary press.
//!
//! Also which keys carry on while held at all (`repeats`).

use super::editor::areas::MarkKind;
use super::editor::{Editor, Tool};
use super::prefs::Cmd;
use crate::platform::Key;
use std::time::{Duration, Instant};

/// Held this long, a key marks.
pub const HOLD: Duration = Duration::from_secs(1);

/// A key held while the timeline plays.
#[derive(Clone, Debug)]
pub struct HoldMark {
    pub tool: Tool,
    pub key: Key,
    /// Where the playhead was when the key went down, and when that was.
    pub start: f64,
    pub since: Instant,
    /// The playhead at the last frame.
    pub last: f64,
    /// The tool was in hand already: let go early, it does its job there.
    pub again: bool,
}

impl HoldMark {
    /// Held long enough to mark.
    pub fn ready(&self) -> bool {
        self.since.elapsed() >= HOLD
    }

    pub fn span(&self) -> (f64, f64) {
        (self.start.min(self.last), self.start.max(self.last))
    }
}

/// The tool whose marks a command's key makes when held.
pub fn marking_tool(cmd: Cmd) -> Option<Tool> {
    match cmd {
        Cmd::ToolArea | Cmd::ToolSuggest => Some(Tool::Area),
        Cmd::ToolHighlight => Some(Tool::Highlight),
        Cmd::ToolSocial => Some(Tool::Shot),
        _ => None,
    }
}

/// Commands that carry on while their key is held: moving the playhead,
/// zooming, undo and redo. Everything else happens once a press.
pub fn repeats(cmd: Cmd) -> bool {
    matches!(
        cmd,
        Cmd::StepBack
            | Cmd::StepForward
            | Cmd::Back10
            | Cmd::Forward10
            | Cmd::Back30
            | Cmd::Forward30
            | Cmd::Back10Frames
            | Cmd::Forward10Frames
            | Cmd::PrevEdge
            | Cmd::NextEdge
            | Cmd::PrevMarker
            | Cmd::NextMarker
            | Cmd::ZoomIn
            | Cmd::ZoomOut
            | Cmd::Undo
            | Cmd::Redo
    )
}

/// Keys that move about in lists and dialogs: they carry on while held.
pub fn moves(key: Key) -> bool {
    matches!(key, Key::Left | Key::Right | Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Tab)
}

impl Editor {
    /// Follows the playhead for a key held; the mark ends by itself when
    /// playing stops or the playhead jumps (Loop, a click on the ruler).
    pub fn hold_tick(&mut self) -> Option<String> {
        let (at, playing, rate) = (self.program.position, self.program.playing, self.program.rate);
        let h = self.hold.as_mut()?;
        let step = (at - h.last) * if rate < 0.0 { -1.0 } else { 1.0 };
        if step < -0.05 || step > rate.abs().max(1.0) {
            return self.end_hold();
        }
        h.last = at;
        if playing {
            None
        } else {
            self.end_hold()
        }
    }

    /// The key was let go: marks what was played meanwhile (held a second or
    /// more), or does what a press does. Says what it did.
    pub fn end_hold(&mut self) -> Option<String> {
        let h = self.hold.take()?;
        if !h.ready() {
            return h.again.then(|| match self.highlight_around(h.start) {
                Some(_) => "Highlighted 1 s each side of the playhead".into(),
                None => "Nothing to highlight there".into(),
            });
        }
        let (a, b) = h.span();
        let (what, done) = match h.tool {
            Tool::Highlight => ("Highlighted", self.add_highlight(a, b).is_some()),
            Tool::Shot => ("Social marked:", self.add_shot(a, b).is_some()),
            // (Open: nothing is cut until its flag is closed.)
            _ => ("Suggested cut added:", self.add_area(a, b, MarkKind::Review, "", false).is_some()),
        };
        Some(if done { format!("{what} {:.1} s, from {}", b - a, self.timecode(a)) } else { "Nothing was marked there".into() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::editor::tests_support::add;

    fn playing(tool: Tool, held: f64) -> Editor {
        let mut ed = Editor::default();
        let m = add(&mut ed, 1, 30.0);
        ed.insert_media(m, 0.0, None);
        ed.program.playing = true;
        ed.program.position = 5.0;
        let since = Instant::now().checked_sub(Duration::from_secs_f64(held)).unwrap();
        ed.hold = Some(HoldMark { tool, key: Key::Char('a'), start: 5.0, since, last: 5.0, again: tool == Tool::Highlight });
        ed
    }

    fn play_to(ed: &mut Editor, t: f64) {
        while ed.program.position < t - 1e-9 {
            ed.program.position = (ed.program.position + 0.1).min(t);
            assert_eq!(ed.hold_tick(), None);
        }
    }

    /// From the press (not a second later) to the release; a cut is only suggested.
    #[test]
    fn a_held_key_marks_what_played() {
        let mut ed = playing(Tool::Area, 3.0);
        play_to(&mut ed, 8.0);
        assert!(ed.end_hold().unwrap().starts_with("Suggested cut"));
        let q = &ed.areas[0];
        assert!((q.start - 5.0).abs() < 0.02 && (q.end - 8.0).abs() < 0.02 && !q.remove && q.kind == MarkKind::Review);
        let mut ed = playing(Tool::Highlight, 3.0);
        play_to(&mut ed, 8.0);
        ed.end_hold();
        assert_eq!(ed.highlights.len(), 1);
        assert!((ed.highlights[0].start - 5.0).abs() < 1e-6 && (ed.highlights[0].end - 8.0).abs() < 1e-6);
        let mut ed = playing(Tool::Shot, 3.0);
        play_to(&mut ed, 8.0);
        ed.end_hold();
        assert_eq!(ed.shots.len(), 1);
    }

    /// Let go within the second: an ordinary press.
    #[test]
    fn a_short_press_marks_nothing_new() {
        let mut ed = playing(Tool::Area, 0.0);
        play_to(&mut ed, 5.5);
        assert_eq!(ed.end_hold(), None);
        assert!(ed.areas.is_empty() && ed.hold.is_none());
        let mut ed = playing(Tool::Highlight, 0.0);
        ed.end_hold();
        assert!((ed.highlights[0].start - 4.0).abs() < 1e-6, "its double press: 1 s each side");
    }

    /// Playing stops, or Loop goes back to the start: the mark ends there.
    #[test]
    fn it_ends_when_playing_stops_or_jumps() {
        let mut ed = playing(Tool::Area, 3.0);
        play_to(&mut ed, 8.0);
        ed.program.position = 0.0;
        assert!(ed.hold_tick().is_some());
        assert!((ed.areas[0].start - 5.0).abs() < 0.02 && (ed.areas[0].end - 8.0).abs() < 0.02);
        let mut ed = playing(Tool::Area, 3.0);
        play_to(&mut ed, 7.0);
        ed.program.playing = false;
        assert!(ed.hold_tick().is_some() && ed.hold.is_none());
        assert_eq!(ed.areas.len(), 1);
    }
}
