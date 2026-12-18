// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Test-only record of what a frame drew: every clickable widget (its rect,
//! the clip it was drawn in, whether input was blocked, its label) and every
//! line of text (its extent and clip). `check` turns that into a list of
//! usability problems: text cut off sideways, buttons too small for their
//! label, controls outside the window, and live controls on top of each
//! other (one hiding the other).

use crate::gfx::{font, Rect};
use std::cell::RefCell;

#[derive(Clone, Debug)]
pub struct Widget {
    pub id: u64,
    pub r: Rect,
    pub clip: Rect,
    pub blocked: bool,
    pub label: Option<String>,
    /// The mouse was over it and it would take a click.
    pub hot: bool,
    /// Inside a scrolling region (it can be scrolled into view).
    pub in_scroll: bool,
}

#[derive(Clone, Debug)]
pub struct Text {
    pub r: Rect,
    pub clip: Rect,
    pub s: String,
}

#[derive(Default)]
struct Rec {
    widgets: Vec<Widget>,
    texts: Vec<Text>,
    hscroll: Vec<Rect>,
    vscroll: Vec<Rect>,
}

thread_local! {
    static REC: RefCell<Option<Rec>> = const { RefCell::new(None) };
}

/// Starts recording (this thread).
pub fn start() {
    REC.with(|r| *r.borrow_mut() = Some(Rec::default()));
}

/// Stops recording and returns what was drawn.
pub fn take() -> (Vec<Widget>, Vec<Text>) {
    REC.with(|r| {
        r.borrow_mut()
            .take()
            .map(|r| {
                // Text cut at the edge of a region that scrolls sideways is just scrolled.
                let (hs, vs) = (r.hscroll, r.vscroll);
                let mut widgets = r.widgets;
                for w in &mut widgets {
                    w.in_scroll = vs.iter().any(|v| v.intersect(&w.clip) == w.clip && w.clip.w > 0) || hs.iter().any(|h| h.intersect(&w.clip) == w.clip && w.clip.w > 0);
                }
                let texts = r
                    .texts
                    .into_iter()
                    .filter(|t| !hs.iter().any(|h| (t.clip.x - h.x).abs() <= 1 && t.r.x < t.clip.x || (t.clip.right() - h.right()).abs() <= 1 && t.r.right() > t.clip.right()))
                    .filter(|t| !vs.iter().any(|v| (t.clip.y - v.y).abs() <= 1 && t.r.y < t.clip.y || (t.clip.bottom() - v.bottom()).abs() <= 1 && t.r.bottom() > t.clip.bottom()))
                    .collect();
                (widgets, texts)
            })
            .unwrap_or_default()
    })
}

/// A region whose content scrolls up and down (text cut at its top or bottom is fine).
pub fn vscroll(r: Rect) {
    REC.with(|rec| {
        if let Some(rec) = rec.borrow_mut().as_mut() {
            rec.vscroll.push(r);
        }
    });
}

/// A region whose content scrolls sideways (text cut at its edges is fine).
pub fn hscroll(r: Rect) {
    REC.with(|rec| {
        if let Some(rec) = rec.borrow_mut().as_mut() {
            rec.hscroll.push(r);
        }
    });
}

pub fn widget(id: u64, r: Rect, clip: Rect, blocked: bool, hot: bool) {
    REC.with(|rec| {
        if let Some(rec) = rec.borrow_mut().as_mut() {
            rec.widgets.push(Widget { id, r, clip, blocked, label: None, hot, in_scroll: false });
        }
    });
}

/// The label of the widget just recorded with `id`.
pub fn label(id: u64, s: &str) {
    REC.with(|rec| {
        if let Some(rec) = rec.borrow_mut().as_mut() {
            if let Some(w) = rec.widgets.iter_mut().rev().find(|w| w.id == id) {
                w.label = Some(s.to_string());
            }
        }
    });
}

pub fn text(x: i32, y: i32, w: i32, h: i32, clip: Rect, s: &str) {
    REC.with(|rec| {
        if let Some(rec) = rec.borrow_mut().as_mut() {
            if !s.trim().is_empty() {
                rec.texts.push(Text { r: Rect::new(x, y, w, h), clip, s: s.to_string() });
            }
        }
    });
}

fn area(r: &Rect) -> i64 {
    r.w.max(0) as i64 * r.h.max(0) as i64
}

/// Usability problems in one frame drawn at UI scale `s` on a `screen`-sized window.
pub fn check(widgets: &[Widget], texts: &[Text], screen: Rect, s: i32) -> Vec<String> {
    let mut out = Vec::new();
    let tol = 2 * s;
    // Text cut off sideways by its clip (fully inside it up and down, so a
    // row half scrolled out of a list doesn't count).
    for t in texts {
        let vis_v = t.r.y >= t.clip.y - tol && t.r.bottom() <= t.clip.bottom() + tol;
        let inside_screen = t.clip.intersect(&screen);
        if vis_v && inside_screen.w > 0 && t.r.x < t.clip.right() && t.r.right() > t.clip.x && (t.r.x < t.clip.x - tol || t.r.right() > t.clip.right() + tol) {
            out.push(format!("text cut off: {:?} at {:?} (room {:?})", t.s, t.r, t.clip));
        }
    }
    // Text taller than a small box it sits in (cut off above or below).
    let lh = font::line_height(s);
    for t in texts {
        let small_box = t.clip.h < 2 * lh;
        let cut = t.r.y < t.clip.y - tol || t.r.bottom() > t.clip.bottom() + tol;
        let shown = t.r.y < t.clip.bottom() && t.r.bottom() > t.clip.y && t.r.x < t.clip.right() && t.r.right() > t.clip.x;
        if small_box && cut && shown && t.clip.intersect(&screen).w > 0 {
            out.push(format!("text squashed: {:?} at {:?} (room {:?})", t.s, t.r, t.clip));
        }
    }
    let live: Vec<&Widget> = widgets.iter().filter(|w| !w.blocked && area(&w.r.intersect(&w.clip).intersect(&screen)) > 0).collect();
    for w in &live {
        let Some(label) = &w.label else { continue };
        if label.trim().is_empty() {
            continue;
        }
        // Fully shown (not scrolled half out of a list).
        if w.r.intersect(&w.clip) != w.r {
            continue;
        }
        let lh = font::line_height(s);
        if w.r.h < lh {
            out.push(format!("too small: {label:?} is {} high (text {lh})", w.r.h));
        }
        if !w.r.intersect(&screen).eq(&w.r) {
            out.push(format!("outside the window: {label:?} at {:?}", w.r));
        }
    }
    // Controls drawn wholly below their panel with no way to scroll to them.
    for w in widgets {
        let labelled = w.label.as_deref().is_some_and(|l| !l.trim().is_empty());
        let below = w.r.y >= w.clip.bottom() && w.r.x < w.clip.right() && w.r.right() > w.clip.x;
        if labelled && below && !w.in_scroll && w.clip.intersect(&screen).h > 0 && !w.blocked {
            out.push(format!("out of reach (below its panel, no scrolling): {:?}", w.label.as_deref().unwrap_or("")));
        }
    }
    // Live labelled controls on top of each other (one hides the other).
    let lab: Vec<&&Widget> = live.iter().filter(|w| w.label.as_deref().is_some_and(|l| !l.trim().is_empty())).collect();
    for (i, a) in lab.iter().enumerate() {
        for b in lab.iter().skip(i + 1) {
            if a.id == b.id {
                continue;
            }
            let (va, vb) = (a.r.intersect(&a.clip), b.r.intersect(&b.clip));
            let o = area(&va.intersect(&vb));
            let small = area(&va).min(area(&vb)).max(1);
            if o * 4 > small {
                let c = va.intersect(&vb);
                out.push(format!("on top of each other: {:?} at {:?} and {:?} at {:?} @{},{}@{},{}", a.label.as_deref().unwrap_or(""), a.r, b.label.as_deref().unwrap_or(""), b.r, c.x + c.w / 2, c.y + c.h / 2, a.id, b.id));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// From an overlap finding: the point to test and the two widget ids.
pub fn overlap_probe(p: &str) -> Option<((i32, i32), u64, u64)> {
    let (_, rest) = p.split_once(" @")?;
    let (pt, ids) = rest.split_once('@')?;
    let (x, y) = pt.split_once(',')?;
    let (a, b) = ids.split_once(',')?;
    Some(((x.parse().ok()?, y.parse().ok()?), a.parse().ok()?, b.parse().ok()?))
}
