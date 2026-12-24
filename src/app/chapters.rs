// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Chapter markers as a YouTube chapter list: exports write
//! `<name>.chapters.txt` beside the video, with how to use it on top.
//!
//! YouTube's rules: the first chapter starts at 0:00, there are at least three,
//! and each is at least 10 seconds long. Markers that would break them are
//! dropped (a missing 0:00 gets an "Intro" chapter); with fewer than three
//! left, no list is written.

use super::editor::Editor;

/// YouTube's shortest chapter (seconds).
pub const MIN_CHAPTER: f64 = 10.0;

impl Editor {
    /// Chapter markers as (time on the played timeline, name): closed areas taken out.
    pub fn played_markers(&self) -> Vec<(f64, String)> {
        let cuts = self.cut_ranges();
        self.markers.iter().filter(|m| m.kind == super::editor::MarkerKind::Chapter).map(|m| (super::editor::areas::map_to_play(&cuts, m.t), m.name.clone())).collect()
    }
}

/// "mm:ss", or "hh:mm:ss" when the video runs an hour or more.
fn stamp(t: f64, long: bool) -> String {
    let s = t.max(0.0).floor() as u64;
    if long {
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// The chapter list ("CHAPTERS:" then "00:00 Intro" lines, ready to paste into
/// a YouTube description) for markers in `range` (played time), or None when
/// YouTube wouldn't accept it (fewer than three chapters of 10 s or more).
pub fn youtube_chapters(markers: &[(f64, String)], range: (f64, f64)) -> Option<String> {
    let (a, b) = range;
    let len = b - a;
    let mut m: Vec<(f64, String)> = markers.iter().filter(|(t, _)| *t >= a - 0.5 && *t < b).map(|(t, n)| ((t - a).max(0.0), n.trim().to_string())).collect();
    m.sort_by(|x, y| x.0.total_cmp(&y.0));
    // Starts at 0:00: a marker in the first second is moved there, else "Intro".
    match m.first_mut() {
        Some(f) if f.0 < 1.0 => f.0 = 0.0,
        _ => m.insert(0, (0.0, "Intro".to_string())),
    }
    let mut out: Vec<(f64, String)> = Vec::new();
    for (t, n) in m {
        if let Some(last) = out.last() {
            if t - last.0 < MIN_CHAPTER {
                continue; // too close to the one before
            }
        }
        out.push((t, n));
    }
    // The last chapter needs 10 s before the end too.
    while out.len() > 1 && len - out.last().map_or(0.0, |l| l.0) < MIN_CHAPTER {
        out.pop();
    }
    if out.len() < 3 {
        return None;
    }
    let long = len >= 3600.0;
    let lines: Vec<String> = out.iter().enumerate().map(|(i, (t, n))| format!("{} {}", stamp(*t, long), if n.is_empty() { format!("Chapter {}", i + 1) } else { n.clone() })).collect();
    Some(format!("CHAPTERS:\n{}\n", lines.join("\n")))
}

/// Why the chapter markers in `range` give YouTube no chapter list (None:
/// there are none there, or the list is fine).
pub fn chapters_note(markers: &[(f64, String)], range: (f64, f64)) -> Option<String> {
    let (a, b) = range;
    let mut m: Vec<(f64, String)> = markers.iter().filter(|(t, _)| *t >= a - 0.5 && *t < b).map(|(t, n)| ((t - a).max(0.0), n.trim().to_string())).collect();
    let n = m.len();
    if n == 0 || youtube_chapters(markers, range).is_some() {
        return None;
    }
    m.sort_by(|x, y| x.0.total_cmp(&y.0));
    let name = |s: &str| if s.is_empty() { "a chapter".to_string() } else { format!("\"{s}\"") };
    // Which ones break the 10-second rule.
    let mut why: Vec<String> = Vec::new();
    for w in m.windows(2) {
        let gap = w[1].0 - w[0].0;
        if gap < MIN_CHAPTER {
            why.push(format!("{} is only {:.0} s after {}", name(&w[1].1), gap, name(&w[0].1)));
        }
    }
    if let Some(l) = m.last().filter(|l| (b - a) - l.0 < MIN_CHAPTER && l.0 > 0.0) {
        why.push(format!("{} is only {:.0} s before the end", name(&l.1), (b - a) - l.0));
    }
    let head = format!("{n} chapter{} marked, but YouTube needs at least 3, the first at 0:00 and each 10 seconds or longer", if n == 1 { "" } else { "s" });
    Some(if why.is_empty() {
        format!("{head}: add more, then they go in the description.")
    } else {
        format!("{head}: {}. Space them further apart, then they go in the description.", why.join("; "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_markers_feed_the_list_and_finish_keeps_them() {
        use crate::app::editor::{Editor, MarkerKind};
        let mut e = Editor::default();
        e.toggle_marker(5.0);
        e.add_chapter(60.0);
        // The first chapter brings Intro at 0:00.
        let ch: Vec<(f64, String)> = e.played_markers();
        assert_eq!(ch.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["Intro", "Chapter 2"]);
        assert!(super::youtube_chapters(&ch, (0.0, 300.0)).is_none(), "two chapters: not enough for YouTube");
        e.add_chapter(150.0);
        assert!(super::youtube_chapters(&e.played_markers(), (0.0, 300.0)).is_some());
        // Finish with Markers ticked clears the place markers, never chapters.
        e.finish_kinds[3] = true;
        e.finish_areas(None);
        assert!(e.markers.iter().all(|m| m.kind == MarkerKind::Chapter) && e.markers.len() == 3);
    }

    #[test]
    fn chapters_follow_youtube_rules() {
        let m = |v: &[(f64, &str)]| v.iter().map(|(t, n)| (*t, n.to_string())).collect::<Vec<_>>();
        // Intro added, a too-close marker dropped, unnamed numbered.
        let c = youtube_chapters(&m(&[(30.0, "Boss"), (35.0, "skip me"), (95.0, ""), (200.0, "End")]), (0.0, 300.0)).unwrap();
        assert_eq!(c, "CHAPTERS:\n00:00 Intro\n00:30 Boss\n01:35 Chapter 3\n03:20 End\n");
        // A marker at 0.4 s becomes 0:00; a last chapter shorter than 10 s goes.
        let c = youtube_chapters(&m(&[(0.4, "Start"), (60.0, "Mid"), (120.0, "Late"), (295.0, "Too late")]), (0.0, 300.0)).unwrap();
        assert_eq!(c, "CHAPTERS:\n00:00 Start\n01:00 Mid\n02:00 Late\n");
        // Too few: nothing.
        assert!(youtube_chapters(&m(&[(30.0, "Only")]), (0.0, 300.0)).is_none());
        assert!(chapters_note(&m(&[(30.0, "Only")]), (0.0, 300.0)).is_some_and(|n| n.starts_with("1 chapter marked") && n.contains("add more")));
        let close = chapters_note(&m(&[(0.0, "Intro"), (12.0, "test 1"), (16.0, "test 2"), (55.0, "test 3")]), (0.0, 60.0)).unwrap();
        assert!(close.contains("\"test 2\" is only 4 s after \"test 1\"") && close.contains("\"test 3\" is only 5 s before the end"), "{close}");
        assert_eq!(chapters_note(&m(&[]), (0.0, 300.0)), None);
        assert_eq!(chapters_note(&m(&[(30.0, "A"), (95.0, "B"), (200.0, "C")]), (0.0, 300.0)), None);
        // In to Out: times from the range start; hours when long.
        let c = youtube_chapters(&m(&[(100.0, "A"), (1000.0, "B"), (4000.0, "C")]), (100.0, 5000.0)).unwrap();
        assert_eq!(c, "CHAPTERS:\n00:00:00 A\n00:15:00 B\n01:05:00 C\n");
    }
}
