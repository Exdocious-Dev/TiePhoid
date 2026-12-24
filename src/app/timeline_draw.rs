// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Timeline panel drawing (split out of `panels.rs` for code-health C2).

use super::audio::AudioState;
use super::editor::landing::{Dropping, Landing, LandingKey, Row};
use super::editor::{timecode, Clip, DragKind, Edge, Editor, Tool, TrackKind};
use super::menu::Action;
use super::prefs::Cmd;
use super::panels::{db_label, PanelId, FADER_MAX_DB, ZONE_MAX_DB, ZONE_SPAN};
use crate::gfx::{font, rgb, with_alpha, Rect};
use crate::media::audio::PEAK_BLOCK;
use crate::platform::Cursor;
use crate::ui::{id, id_n, Icon, Ui};

// ---------------------------------------------------------------------------
// Timeline

fn ruler_step(pxps: f64, min_px: f64) -> f64 {
    const STEPS: [f64; 14] = [1.0 / 30.0, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    for st in STEPS {
        if st * pxps >= min_px {
            return st;
        }
    }
    1200.0
}

fn short_tc(t: f64, fps: f64) -> String {
    let full = timecode(t, fps);
    if let Some(rest) = full.strip_prefix("00:") {
        rest.to_string()
    } else {
        full
    }
}

/// Snap a time to the playhead / clip edges when within `px` pixels.
fn snap_time(ed: &Editor, t: f64, pxps: f64, px: f64) -> f64 {
    if !ed.snapping {
        return t;
    }
    let mut best = t;
    let mut bd = px / pxps;
    let mut check = |p: f64| {
        if (p - t).abs() < bd {
            bd = (p - t).abs();
            best = p;
        }
    };
    check(0.0);
    check(ed.program.position);
    let folds = ed.folds();
    for c in &ed.clips {
        check(folds[c.track].edit(c.start));
        check(folds[c.track].edit_end(c.end()));
    }
    best
}

/// Where the track lanes go inside the timeline panel rect `r` (below the
/// toolbar and ruler, right of the headers, above the horizontal scroll bar).
pub(crate) fn lanes_rect(r: Rect, m: &crate::ui::Metrics) -> Rect {
    let (_, body) = r.take_top(m.row_h + 2 * m.pad);
    let (_, lanes_all) = body.take_left(m.track_header_w);
    let (_, area) = lanes_all.take_top(m.ruler_h);
    area.take_bottom(12 * m.s).1
}

/// Row heights: video rows are taller (they show a film strip); `scale` from Preferences.
pub(crate) fn row_heights(m: &crate::ui::Metrics, scale: f64) -> (i32, i32) {
    let f = |v: i32| ((v as f64 * scale).round() as i32).max(20 * m.s);
    (f(m.track_h * 17 / 10), f(m.track_h + 10 * m.s))
}

/// Timeline rows: an optional Areas bar under the ruler, optional Titles bar,
/// video tracks, a divider, optional Captions lane, then audio. Each track
/// section scrolls on its own. If one kind fits in half the height it keeps
/// all its rows and the other gets the rest; otherwise they get half each.
pub(crate) struct Geo {
    /// Section rects: [video, audio].
    pub(crate) sec: [Rect; 2],
    pub(crate) divider: Rect,
    /// Cut / quiet / review bar under the ruler (0 high when there are no areas).
    /// One physical lane: banners and their handles live inside this rect.
    pub(crate) bar: Rect,
    /// Titles banner under Areas (0 high until the first title exists).
    pub(crate) titles: Rect,
    /// The Captions lane under the divider (0 high when captions aren't shown on the timeline).
    pub(crate) cc: Rect,
    /// (track, row rect on screen - may extend outside its section, section index).
    pub(crate) rows: Vec<(usize, Rect, usize)>,
    /// Scrollable distance per section.
    pub(crate) max_v: [i32; 2],
    pub(crate) row_h: [i32; 2],
}

impl Geo {
    pub(crate) fn new(ed: &Editor, lanes: Rect, s: i32, hv: i32, ha: i32, scroll: [i32; 2]) -> Geo {
        Geo::with_split(ed, lanes, s, hv, ha, scroll, ed.tl_split)
    }

    /// How many content rows the Areas bar needs (stagger depth across socials /
    /// highlights / quiet / cut / review so overlapping markers stay visible).
    pub(crate) fn areas_bar_rows(ed: &Editor) -> i32 {
        let items = ed.areas_stagger_items();
        if items.is_empty() {
            return 0;
        }
        let lanes = crate::app::editor::areas::stagger_lanes(&items);
        (lanes.iter().copied().max().unwrap_or(0) + 1) as i32
    }

    /// Header-only strip height when minimized (Bar height control stays visible; shorter than a content row).
    pub(crate) fn banner_header_h(s: i32) -> i32 {
        14 * s
    }

    /// Height of the Areas timeline bar (one row per kind present + padding).
    /// Minimized (`!areas_bar_exp`): header only so the Bar height control stays visible.
    pub(crate) fn areas_bar_h(ed: &Editor, s: i32) -> i32 {
        if !ed.area_timeline {
            return 0;
        }
        let rows = Geo::areas_bar_rows(ed);
        if rows == 0 {
            return 0;
        }
        if !ed.areas_bar_exp {
            return Geo::banner_header_h(s);
        }
        rows * 18 * s + 4 * s
    }

    /// Captions lane height (0 when chip off / empty). Minimized: header only.
    /// Expanded: one row per speaker so overlapping talk stays readable (Areas-style).
    pub(crate) fn captions_lane_h(ed: &Editor, s: i32, lanes_h: i32) -> i32 {
        if !ed.cap_timeline || ed.captions.is_empty() {
            return 0;
        }
        if !ed.cap_bar_exp {
            return Geo::banner_header_h(s);
        }
        let rows = super::captions::caption_speaker_rows(&ed.captions).len().max(1) as i32;
        let row_h = crate::gfx::font::line_height(s) + 6 * s;
        (rows * row_h + 4 * s).min((lanes_h / 2).max(row_h + 4 * s)).max(Geo::banner_header_h(s))
    }

    /// How many stagger rows overlapping titles need (Areas-style).
    pub(crate) fn titles_bar_rows(ed: &Editor) -> i32 {
        if ed.titles.is_empty() {
            return 0;
        }
        let lanes = title_stagger_lanes(&ed.titles);
        (lanes.iter().copied().max().unwrap_or(0) + 1) as i32
    }

    /// Titles banner height (0 until the first title exists). Minimized: header only.
    pub(crate) fn titles_bar_h(ed: &Editor, s: i32) -> i32 {
        let rows = Geo::titles_bar_rows(ed);
        if rows == 0 {
            return 0;
        }
        if !ed.titles_bar_exp {
            return Geo::banner_header_h(s);
        }
        rows * 18 * s + 4 * s
    }

    /// `split`: share of the height for the video section (None = automatic).
    pub(crate) fn with_split(ed: &Editor, lanes: Rect, s: i32, hv: i32, ha: i32, scroll: [i32; 2], split: Option<f32>) -> Geo {
        // Titles are a banner bar, not a video track — skip legacy Titles V-tracks.
        let vt: Vec<usize> = (0..ed.tracks.len()).filter(|i| ed.tracks[*i].kind == TrackKind::Video && !ed.tracks[*i].titles).collect();
        let at: Vec<usize> = (0..ed.tracks.len()).filter(|i| ed.tracks[*i].kind == TrackKind::Audio).collect();
        let (cv, ca) = (vt.len() as i32 * hv, at.len() as i32 * ha);
        let div = if vt.is_empty() || at.is_empty() { 0 } else { 6 * s };
        let bar_h = Geo::areas_bar_h(ed, s);
        let titles_h = Geo::titles_bar_h(ed, s);
        let cc_h = Geo::captions_lane_h(ed, s, lanes.h);
        let avail = (lanes.h - div - cc_h - bar_h - titles_h).max(0);
        let half = avail / 2;
        let min = (24 * s).min(avail / 2);
        let hvs = if at.is_empty() {
            avail
        } else if vt.is_empty() {
            0
        } else if let Some(f) = split {
            ((avail as f32 * f).round() as i32).clamp(min, avail - min)
        } else if cv <= half {
            cv
        } else if ca <= half {
            avail - ca
        } else {
            half
        };
        let bar = Rect::new(lanes.x, lanes.y, lanes.w, bar_h);
        let titles = Rect::new(lanes.x, bar.bottom(), lanes.w, titles_h);
        let vsec = Rect::new(lanes.x, titles.bottom(), lanes.w, hvs);
        let divider = Rect::new(lanes.x, vsec.bottom(), lanes.w, div);
        let cc = Rect::new(lanes.x, divider.bottom(), lanes.w, cc_h);
        let asec = Rect::new(lanes.x, cc.bottom(), lanes.w, (lanes.bottom() - cc.bottom()).max(0));
        let max_v = [(cv - vsec.h).max(0), (ca - asec.h).max(0)];
        let sc = [scroll[0].clamp(0, max_v[0]), scroll[1].clamp(0, max_v[1])];
        let mut rows = Vec::new();
        for (k, &t) in vt.iter().enumerate() {
            rows.push((t, Rect::new(lanes.x, vsec.y + k as i32 * hv - sc[0], lanes.w, hv), 0));
        }
        for (k, &t) in at.iter().enumerate() {
            rows.push((t, Rect::new(lanes.x, asec.y + k as i32 * ha - sc[1], lanes.w, ha), 1));
        }
        Geo { sec: [vsec, asec], divider, bar, titles, cc, rows, max_v, row_h: [hv, ha] }
    }

    /// Row rect of `track` and the section it is drawn in.
    pub(crate) fn row(&self, track: usize) -> Option<(Rect, Rect)> {
        self.rows.iter().find(|(t, _, _)| *t == track).map(|(_, r, k)| (*r, self.sec[*k]))
    }

    /// Section index (0 video, 1 audio) under y.
    fn section_at(&self, y: i32) -> usize {
        if y < self.divider.y {
            0
        } else {
            1
        }
    }

    /// Track whose visible row contains y.
    fn track_at(&self, y: i32) -> Option<usize> {
        let k = self.section_at(y);
        let sec = self.sec[k];
        if y < sec.y || y >= sec.bottom() {
            return None;
        }
        self.rows.iter().find(|(_, r, kk)| *kk == k && y >= r.y && y < r.bottom()).map(|(t, _, _)| *t)
    }
}

/// A scroll bar: `track` rect, scrolled `pos` of `max` with `view` of
/// `total` visible. Returns the new position while dragged / clicked.
pub(crate) fn scroll_bar(ui: &mut Ui, wid: u64, track: Rect, vertical: bool, pos: f64, max: f64, view: f64, anchor: &mut Option<(u64, i32, f64)>) -> Option<f64> {
    let th = ui.th;
    let s = ui.s();
    if max <= 0.0 || track.w <= 0 || track.h <= 0 {
        return None;
    }
    let len = if vertical { track.h } else { track.w };
    let total = max + view;
    let tl = ((len as f64 * view / total) as i32).clamp((16 * s).min(len), len);
    let tp = ((len - tl) as f64 * (pos / max)).round() as i32;
    let thumb = if vertical { Rect::new(track.x, track.y + tp, track.w, tl) } else { Rect::new(track.x + tp, track.y, tl, track.h) };
    ui.c.fill_round_rect(track, 3 * s, with_alpha(0, 70));
    let b = ui.behave(wid, track);
    let m = if vertical { ui.inp.my } else { ui.inp.mx };
    let mut out = None;
    if b.held {
        let a = *anchor.get_or_insert_with(|| {
            let on_thumb = thumb.contains(ui.inp.mx, ui.inp.my);
            // Clicked beside the thumb: jump so the thumb centres there, then drag.
            let start = if on_thumb { pos } else { ((m - (if vertical { track.y } else { track.x }) - tl / 2) as f64 / (len - tl).max(1) as f64 * max).clamp(0.0, max) };
            (wid, m, start)
        });
        if a.0 == wid {
            let d = (m - a.1) as f64 / (len - tl).max(1) as f64 * max;
            out = Some((a.2 + d).clamp(0.0, max));
        }
    } else if anchor.is_some_and(|a| a.0 == wid) {
        *anchor = None;
    }
    let col = if b.held { th.accent_hover } else if b.hovered { th.text_dim } else { with_alpha(th.text_faint, 200) };
    let tp = out.map(|p| ((len - tl) as f64 * (p / max)).round() as i32).unwrap_or(tp);
    let thumb = if vertical { Rect::new(track.x + s, track.y + tp, track.w - 2 * s, tl) } else { Rect::new(track.x + tp, track.y + s, tl, track.h - 2 * s) };
    ui.c.fill_round_rect(thumb, 3 * s, col);
    out
}

/// Makes the drop a landing was shown for (`lands`: where it starts).
fn drop_now(ed: &mut Editor, what: Dropping, (t, target, place): LandingKey, at_px: (i32, i32), lands: f64, out: &mut Vec<Action>) {
    let at_tc = ed.timecode(lands);
    match what {
        Dropping::Media(media, stream) => {
            let mut at = t;
            let mut n = 0;
            ed.place = place;
            for mid in media {
                let d = ed.media_item(mid).map(|m| m.info.duration).unwrap_or(0.0);
                let ok = match stream {
                    Some(st) => ed.add_stream(mid, st, at, target),
                    None => ed.request_add(mid, at, target),
                };
                if ok {
                    at += d;
                    n += 1;
                }
            }
            ed.place = Default::default();
            if n > 0 {
                let what = if n > 1 { format!("{n} files") } else { "Inserted".into() };
                out.push(Action::Notify(format!("{what} at {at_tc}")));
            }
        }
        // Imported first, then placed there (`dropped`).
        Dropping::Files(_) => {
            if let Some(fd) = ed.lib.shelf_ui.drag.take() {
                ed.drop_spot = Some((t, target, place));
                out.push(Action::UseFilesAt(fd.paths, at_px.0, at_px.1));
            }
        }
        Dropping::Title(d) => {
            ed.place_title(*d, t, place);
            out.push(Action::Notify(format!("Title placed at {at_tc} (double-click it to change it)")));
        }
        Dropping::Highlight(h) => {
            let n = ed.place_highlight(h, t, place.split_insert);
            out.push(Action::Notify(format!("Highlight placed at {at_tc} ({n} clip(s)){}", if place.split_insert { ", everything after moved to make room" } else { "" })));
        }
    }
}

/// Where a drag would land: every piece solid on its channel (new channels as
/// a row of their own), the clips that make room outlined where they would go,
/// a line at the start, and the same in words by the pointer.
fn draw_landing(ui: &mut Ui, ed: &Editor, geo: &Geo, lanes: Rect, t2x: &dyn Fn(f64) -> i32, l: &Landing, target: Option<usize>) {
    let th = ui.th;
    let s = ui.s();
    let (mx, my) = ui.mouse();
    // The row of a piece on screen, and what it is clipped to.
    let made = |k: TrackKind| {
        let n = l.ghosts.iter().filter_map(|g| match g.row {
            Row::New(kk, i) if kk == k => Some(i as i32 + 1),
            _ => None,
        });
        n.max().unwrap_or(0)
    };
    let (new_v, new_a) = (made(TrackKind::Video), made(TrackKind::Audio));
    let place = |row: Row| -> Option<(Rect, Rect)> {
        match row {
            Row::Track(t) => geo.row(t).map(|(r, sec)| (r, sec.intersect(&lanes))),
            Row::Titles => {
                let r = if geo.titles.h > 0 { geo.titles } else { Rect::new(lanes.x, lanes.y, lanes.w, 20 * s) };
                Some((r, lanes))
            }
            // Beside the last row there is; over the rows' edge when there is no room.
            Row::New(kind, i) => {
                let k = usize::from(kind == TrackKind::Audio);
                let sec = geo.sec[k].intersect(&lanes);
                let n = if k == 0 { new_v } else { new_a }.max(1);
                let rows = || geo.rows.iter().filter(|(_, _, kk)| *kk == k).map(|(_, r, _)| *r);
                let full = rows().next().map_or(30 * s, |r| r.h).max(1);
                let edge = if k == 0 { rows().map(|r| r.y).min().unwrap_or(sec.bottom()) } else { rows().map(|r| r.bottom()).max().unwrap_or(sec.y) };
                let room = if k == 0 { edge - sec.y } else { sec.bottom() - edge };
                let least = (18 * s).min(sec.h / n).clamp(1, full);
                let h = (room / n).clamp(least, full);
                let i = i as i32;
                let y = if k == 0 { (edge - n * h).max(sec.y) + (n - 1 - i) * h } else { edge.min(sec.bottom() - n * h).max(sec.y) + i * h };
                Some((Rect::new(lanes.x, y, lanes.w, h), sec))
            }
        }
    };
    if !l.ok {
        // Refused: red where it was aimed.
        let (r, clip) = target.and_then(|t| geo.row(t)).unwrap_or((lanes, lanes));
        let x0 = t2x(l.at);
        let br = Rect::new(x0, r.y + 2 * s, (t2x(l.at + l.len) - x0).max(3 * s), r.h - 4 * s);
        ui.c.push_clip(clip.intersect(&lanes));
        ui.c.fill_rect(br, with_alpha(th.danger, 70));
        ui.c.stroke_rect(br, 2 * s, th.danger);
        ui.c.pop_clip();
    }
    // Channels it makes.
    for (kind, n) in [(TrackKind::Video, new_v), (TrackKind::Audio, new_a)] {
        for i in 0..n as usize {
            let row = Row::New(kind, i);
            let Some((r, clip)) = place(row) else { continue };
            ui.c.push_clip(clip);
            ui.c.fill_rect(r, th.lane_alt);
            ui.c.fill_rect(r, with_alpha(th.accent, 40));
            ui.c.hline(r.x, r.right(), r.y, s, th.accent);
            ui.c.hline(r.x, r.right(), r.bottom() - s, s, th.accent);
            let t = "New channel";
            let on = || l.ghosts.iter().filter(|g| g.row == row);
            let x0 = on().map(|g| t2x(g.start)).min().unwrap_or(r.x);
            let x1 = on().map(|g| t2x(g.end)).max().unwrap_or(r.x);
            // Where the piece doesn't cover it.
            let tx = if x0 - r.x > ui.measure(t) + 16 * s { r.x + 8 * s } else { x1.max(r.x) + 8 * s };
            let ty = ui.m.text_y(r);
            ui.text(tx, ty, t, th.text_dim);
            ui.c.pop_clip();
        }
    }
    // Clips that make room: where they go.
    for (row, a, b) in &l.moved {
        let Some((r, clip)) = place(*row) else { continue };
        let x0 = t2x(*a);
        let br = Rect::new(x0, r.y + 2 * s, (t2x(*b) - x0).max(2), r.h - 4 * s);
        ui.c.push_clip(clip);
        ui.c.fill_rect(br, with_alpha(th.clip_ink, 22));
        ui.c.stroke_rect(br, s, with_alpha(th.clip_ink, 170));
        ui.c.pop_clip();
    }
    // The pieces.
    for g in &l.ghosts {
        let Some((r, clip)) = place(g.row) else { continue };
        let x0 = t2x(g.start);
        let br = Rect::new(x0, r.y + 2 * s, (t2x(g.end) - x0).max(3 * s), r.h - 4 * s);
        ui.c.push_clip(clip);
        ui.c.fill_rect(br, with_alpha(if g.row == Row::Titles { th.title_clip } else { g.color }, 225));
        ui.c.stroke_rect(br, 2 * s, th.accent_hover);
        ui.c.push_clip(br.shrink(2 * s));
        let head = Rect::new(br.x.max(lanes.x) + 5 * s, br.y, br.w, ui.m.row_h.min(br.h));
        let ty = ui.m.text_y(head);
        ui.text(head.x, ty, &g.name, CLIP_TEXT);
        ui.c.pop_clip();
        ui.c.pop_clip();
    }
    ui.c.push_clip(lanes);
    ui.c.vline(t2x(l.at), lanes.y, lanes.bottom(), 2 * s, if l.ok { th.accent_hover } else { th.danger });
    // In words, above the pointer (below the name tag when there is no room).
    let (a, b) = l.words(ed);
    let line = crate::gfx::font::line_height(s) + 4 * s;
    let w = ui.measure(&a).max(b.as_deref().map_or(0, |b| ui.measure(b))) + 16 * s;
    let h = line * (1 + b.is_some() as i32) + 6 * s;
    let y = if my - h - 10 * s >= lanes.y { my - h - 10 * s } else { my + 16 * s + ui.m.tab_h };
    let bx = Rect::new((mx + 12 * s).min(lanes.right() - w).max(lanes.x), y, w, h);
    ui.c.fill_round_rect(bx, 4 * s, th.menu_bg);
    ui.outline(bx, 4 * s, true);
    ui.text_left(Rect::new(bx.x + 8 * s, bx.y + 3 * s, w - 12 * s, line), &a, if l.ok { th.text } else { th.warn_text });
    if let Some(b) = b {
        ui.text_left(Rect::new(bx.x + 8 * s, bx.y + 3 * s + line, w - 12 * s, line), &b, th.text_dim);
    }
    ui.c.pop_clip();
}

pub(crate) fn timeline(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    let fps = ed.fps;

    // ---- toolbar: edits on the left, switches on the right
    let (bar, body) = r.take_top(ui.m.row_h + 2 * pad);
    let row = bar.shrink_xy(pad, pad);
    let tc = ed.timecode(ed.program.position);
    // Equal-width digits: the time and the buttons after it hold still while playing.
    let tc_w = ui.text_tabular(row.x, row, &tc, th.accent_hover);
    let bs = row.h;
    // One row: the time | the tools | the edits used most || Snap, Show (the rest:
    // less used tools and actions are in the Tools panel; lanes, Follow and Loop
    // in the Show menu).
    let gap = 4 * s;
    // Right side first (it keeps its place): Show, then Snap.
    let show_w = ui.measure("Show v") + 16 * s;
    let show_r = Rect::new(row.right() - show_w, row.y, show_w, bs);
    let sb = ui.behave(id("tl-show"), show_r);
    if sb.clicked {
        ed.show_pinned = !ed.show_pinned;
    }
    // The menu under the button, right-aligned with it.
    let show_rows: [(&str, &str, u8); 6] = [
        ("Captions lane", "The Captions lane between video and audio (also Transcript > Show on timeline)", 0),
        ("Areas lane", "Cut areas, quiet times and suggestions above the clips", 1),
        ("Highlights lane", "Highlights above the clips", 2),
        ("Socials lane", "Socials (ranges for Shorts / Reels) above the clips", 3),
        ("Follow playhead", "The timeline scrolls along while playing", 4),
        ("Loop", "Play round again (between In and Out when they're set)", 5),
    ];
    let rh = ui.m.row_h;
    let pop_w = show_rows.iter().map(|(l, _, _)| ui.measure(l)).max().unwrap_or(0) + 50 * s;
    let pop = Rect::new(show_r.right() - pop_w, show_r.bottom() + 2 * s, pop_w, show_rows.len() as i32 * rh + 10 * s);
    let show_zone = Rect::new(pop.x.min(show_r.x), show_r.y, pop.right().max(show_r.right()) - pop.x.min(show_r.x), pop.bottom() - show_r.y);
    let stay = ed.show_open && show_zone.contains(ui.inp.mx, ui.inp.my) && ui.inp.inside && !ui.blocked;
    ed.show_open = ed.show_pinned || sb.hovered || stay;
    let show_open = ed.show_open;
    ui.tip_named(show_r, "Show", "", "What the timeline shows: the Captions, Areas,\nHighlights and Socials lanes; Follow playhead; Loop\nClick to keep it open");
    let open_face = crate::ui::Btn { hovered: sb.hovered || show_open, held: sb.held, clicked: false };
    ui.button_face(show_r, ui.radius(), &open_face, true);
    ui.text_center(show_r, "Show v", if show_open { th.text } else { th.text_dim });
    let mut rx = show_r.x - gap;
    let left_keep = row.x + tc_w + 14 * s + 36 * s;
    if rx - bs >= left_keep {
        rx -= bs;
        let sr = Rect::new(rx, row.y, bs, bs);
        ui.tip_named(sr, "Snapping", &ed.key_hint(Cmd::ToggleSnapping), "Clips, the playhead, markers and flags pull to each other's edges\nHold Shift while dragging to place freely");
        if icon_chip(ui, id("tl-snap"), sr, Icon::Magnet, ed.snapping) {
            ed.snapping = !ed.snapping;
        }
        rx -= gap;
        // How far snapping reaches, beside the magnet.
        let dists = super::prefs::SNAP_CHOICES;
        let labels: Vec<String> = dists.iter().map(|d| format!("{d} px")).collect();
        let cur = dists.iter().position(|d| *d as f64 == ed.view.snap_px).unwrap_or(3);
        let dw = crate::ui::form::select_w(ui, "64 px", 90 * s);
        if rx - dw >= left_keep + bs {
            rx -= dw;
            let dr = Rect::new(rx, row.y, dw, bs);
            let names: Vec<&str> = labels.iter().map(|l| l.as_str()).collect();
            if let Some(k) = crate::ui::form::select(ui, id("tl-snap-px"), dr, &names, cur) {
                ed.view.snap_px = dists[k] as f64;
            }
            ui.tip_named(dr, "Snap distance", "", "How close an edge comes before it snaps\n(kept for next time; also in Preferences > Timeline)");
            rx -= gap;
        }
    }
    let seq = format!("{}x{} @ {} fps", ed.width, ed.height, crate::media::fmt_fps(ed.fps));
    let sw = ui.measure(&seq);
    let mut left_limit = rx - 6 * s;
    if left_limit - sw - 12 * s > row.x + 640 * s {
        left_limit -= sw + 12 * s;
        ui.text_left(Rect::new(left_limit + 6 * s, row.y, sw + 6 * s, row.h), &seq, th.text_faint);
    }
    // A thin divider between groups (the | of the bar).
    let divider = |ui: &mut Ui, x: i32| ui.c.vline(x, row.y + 4 * s, row.bottom() - 4 * s, s.max(1), with_alpha(th.text_faint, 150));
    let mut x = row.x + tc_w + 10 * s;
    divider(ui, x);
    x += 8 * s;
    // The tools, most used first (those that don't fit are left out: the Tools panel has them all).
    const BAR_TOOLS: [Tool; 11] = [Tool::Select, Tool::Razor, Tool::Slip, Tool::Area, Tool::Duck, Tool::Highlight, Tool::Shot, Tool::Speed, Tool::Keyframe, Tool::Crop, Tool::Marker];
    for t in BAR_TOOLS {
        if x + bs > left_limit {
            break;
        }
        let tr = Rect::new(x, row.y, bs, bs);
        ui.tip_named(tr, &format!("{} tool", t.name()), &ed.tool_key(t), t.help());
        let alt = ed.tool == t && ed.tool_alt;
        let icon = if alt && t == Tool::Area { Icon::AreaSuggest } else { super::panels::tool_icon(t) };
        let clicked = if alt {
            let b = ui.press(id(&format!("tl-tool-{}", t.name())), tr);
            let col = ui.chip_face_alt(tr, ui.radius(), b.hovered);
            ui.icon(tr.shrink(s), icon, col);
            b.clicked
        } else {
            icon_chip(ui, id(&format!("tl-tool-{}", t.name())), tr, icon, ed.tool == t)
        };
        if clicked {
            super::panels::pick_tool_as(ed, t, ui.inp.mods.shift, out);
        }
        x += bs + gap;
    }
    x += 4 * s;
    if x + bs <= left_limit {
        divider(ui, x - gap / 2 - 2 * s);
    }
    x += 4 * s;
    // The edits used most.
    let has_sel = !ed.selected.is_empty();
    let n_markers = ed.markers.len();
    let link_state = ed.link_toggle_state(&ed.selected);
    let listening = ed.speech.is_some();
    let shift = ui.inp.mods.shift;
    for what in 0..4u8 {
        if x + bs > left_limit {
            break;
        }
        let br = Rect::new(x, row.y, bs, bs);
        let enabled = match what {
            1 => has_sel,
            2 => link_state.is_some(),
            _ => true,
        };
        match what {
            0 => {
                let pct = ed.speech.as_ref().map(|j| j.progress.load(std::sync::atomic::Ordering::Relaxed) / 10).unwrap_or(0);
                let lines = if listening { format!("Listening: {pct}%\nPress again to stop") } else { "Captions from the channels marked CC\n(right-click a channel's name to mark it)\nEarly: needs a voice model, check the lines".to_string() };
                ui.tip_named(br, if listening { "Stop transcribing" } else { "Transcribe speech" }, &ed.key_hint(Cmd::Transcribe), &lines);
            }
            1 => ui.tip_named(br, if shift { "Ripple delete" } else { "Delete" }, &ed.key_hint(if shift { Cmd::RippleDelete } else { Cmd::Delete }), "Delete the selected clips (leaves a gap)\nShift-click: ripple delete (closes the gap)"),
            2 => match link_state {
                Some(false) => ui.tip_named(br, "Unlink", &ed.key_hint(Cmd::Unlink), "The selected clips stop moving and cutting together"),
                Some(true) => ui.tip_named(br, "Link", &ed.key_hint(Cmd::Link), "The selected clips move and cut together"),
                None => ui.tip_named(br, "Link / Unlink", "", "Select clips from two groups to link them,\nor a linked clip to unlink it"),
            },
            _ => ui.tip_named(br, "Markers", "", "Add one at the playhead, rename, remove,\nor jump to one\nG: Marker tool (click: marker, Shift+click: chapter)\nThen G: marker at the playhead · Shift+G: chapter"),
        }
        let hit = if what == 0 {
            icon_chip(ui, id_n("tl-tool", 20), br, Icon::Mic, listening)
        } else {
            let b = ui.behave(id_n("tl-tool", 20 + what as usize), br);
            ui.button_face(br, ui.radius(), &b, enabled);
            let icon = match what {
                1 => if shift && has_sel { Icon::Ripple } else { Icon::Trash },
                2 => if link_state == Some(false) { Icon::Unlink } else { Icon::Link },
                _ => Icon::Marker,
            };
            ui.icon(br.shrink(s), icon, if !enabled { th.text_faint } else if b.hovered { th.text } else { th.text_dim });
            b.clicked && enabled
        };
        if what == 3 && n_markers > 0 {
            let t = n_markers.to_string();
            ui.text(br.right() - ui.measure(&t) - s, br.y - s, &t, th.accent_hover);
        }
        if hit {
            match what {
                0 => out.push(Action::Transcribe),
                1 => out.push(if shift { Action::RippleDelete } else { Action::Delete }),
                2 => out.push(if link_state == Some(false) { Action::Unlink } else { Action::Link }),
                _ => ed.markers_menu = Some((br.x, br.bottom() + 2 * s)),
            }
        }
        x += bs + gap;
    }
    ui.c.hline(body.x, body.right(), body.y, 1, th.border);

    let (headers, lanes_all) = body.take_left(ui.m.track_header_w);
    let (ruler, lanes_area) = lanes_all.take_top(ui.m.ruler_h);
    let lanes = lanes_rect(r, &ui.m);
    let hbar = Rect::new(lanes.x, lanes.bottom(), lanes.w, lanes_area.bottom() - lanes.bottom());
    let (corner, header_rows) = headers.take_top(ui.m.ruler_h);
    ui.c.fill_rect(corner, th.panel_header);
    ui.c.fill_rect(ruler, th.panel_header);
    ui.c.fill_rect(header_rows, th.panel);
    ui.c.fill_rect(lanes_area, th.panel_alt);
    // Add tracks: beside the time ruler, above the track names.
    {
        let bh = (corner.h - 4 * s).max(10 * s);
        let mut x = corner.x + 4 * s;
        // Two equal buttons filling the corner.
        let w = ((corner.w - 12 * s) / 2).max(10 * s);
        for (k, (label, kind)) in [("+ Video", TrackKind::Video), ("+ Audio", TrackKind::Audio)].into_iter().enumerate() {
            if ui.button(id_n("tl-addtrack", k), Rect::new(x, corner.y + (corner.h - bh) / 2, w, bh), label) {
                ed.add_track(kind, "");
                out.push(Action::Notify(format!("Added a{} {} channel", if kind == TrackKind::Audio { "n" } else { "" }, if kind == TrackKind::Video { "video" } else { "audio" })));
            }
            x += w + 4 * s;
        }
    }

    // ---- geometry: video rows above a divider, audio rows below, each section scrolls
    let (hv, ha) = row_heights(&ui.m, ed.view.row_scale);
    ed.lanes_w = lanes.w;
    let mut geo = Geo::new(ed, lanes, s, hv, ha, ed.vscroll);
    // Drag the divider to share the height between video and audio, like a window splitter.
    let mut divider_hot = false;
    if geo.divider.h > 0 {
        let hit = Rect::new(headers.x, geo.divider.y - 2 * s, body.right() - headers.x, geo.divider.h + 4 * s);
        let b = ui.behave(id("tl-divider"), hit);
        if b.held {
            let avail = (lanes.h - geo.divider.h - geo.cc.h - geo.bar.h - geo.titles.h).max(1);
            let f = (ui.inp.my - geo.sec[0].y - geo.divider.h / 2) as f32 / avail as f32;
            ed.tl_split = Some(f.clamp(0.0, 1.0));
            geo = Geo::new(ed, lanes, s, hv, ha, ed.vscroll);
        }
        if b.hovered || b.held {
            ui.st.cursor = Cursor::ResizeV;
            divider_hot = true;
        }
    }

    // ---- wheel: Ctrl = zoom, Shift / tilt = through time, plain = up and down
    // in the section under the pointer only (never sideways, even when it all fits)
    let pxps0 = ed.zoom * s as f64;
    let visible0 = lanes.w.max(1) as f64 / pxps0;
    if ui.hover(body) && !ui.blocked {
        let wheel = ui.inp.wheel as f64;
        let hwheel = ui.inp.hwheel as f64;
        let k = geo.section_at(ui.inp.my);
        if wheel != 0.0 && ui.inp.mods.ctrl {
            let mt = ed.scroll + (ui.inp.mx - lanes.x) as f64 / pxps0;
            ed.zoom = (ed.zoom * 1.25f64.powf(wheel)).clamp(0.5, 4000.0);
            ed.scroll = mt - (ui.inp.mx - lanes.x) as f64 / (ed.zoom * s as f64);
        } else if hwheel != 0.0 || (wheel != 0.0 && ui.inp.mods.shift) {
            // Through time (direction and speed from Preferences).
            let h = if hwheel != 0.0 { hwheel } else { -wheel };
            let dir = if ed.view.invert_h { 1.0 } else { -1.0 };
            ed.scroll += h * dir * visible0 * 0.08 * ed.view.scroll_speed;
        } else if wheel != 0.0 {
            let dir = if ed.view.invert_v { -1.0 } else { 1.0 };
            ed.vscroll[k] -= (wheel * dir * geo.row_h[k] as f64 * ed.view.scroll_speed) as i32;
        }
    }
    for k in 0..2 {
        ed.vscroll[k] = ed.vscroll[k].clamp(0, geo.max_v[k]);
    }
    let pxps = ed.zoom * s as f64;
    let visible = lanes.w.max(1) as f64 / pxps;
    // Time on screen is stretched where speed zones play (ramp::Warp); the scroll
    // and zoom are in that view time. While a clip is dragged the stretch stays as
    // it was when the drag began (a moving zoned clip never shifts the view).
    let warp = match (&ed.drag, &ed.warp_hold) {
        (Some(_), Some(w)) => w.clone(),
        (Some(_), None) => {
            let w = ed.time_warp();
            ed.warp_hold = Some(w.clone());
            w
        }
        _ => {
            ed.warp_hold = None;
            ed.time_warp()
        }
    };
    let max_scroll = (warp.d(ed.duration) - visible * 0.75).max(0.0);
    ed.scroll = ed.scroll.clamp(0.0, max_scroll);

    // ---- scroll bars: one per section (vertical) and one for time (horizontal)
    let bw = ui.bar_w();
    for k in 0..2 {
        let sec = geo.sec[k];
        let track = Rect::new(sec.right() - bw, sec.y + s, bw - s, sec.h - 2 * s);
        if let Some(p) = scroll_bar(ui, id_n("tl-vbar", k), track, true, ed.vscroll[k] as f64, geo.max_v[k] as f64, sec.h as f64, &mut ed.bar_anchor) {
            ed.vscroll[k] = p.round() as i32;
        }
    }
    let zc = (hbar.h + 10 * s).max(20 * s);
    // The bar stops short of the zoom corner (never under the magnifier).
    let htrack = Rect::new(hbar.x, hbar.y + 2 * s, (hbar.w - zc - 12 * s).max(20 * s), hbar.h - 3 * s);
    if let Some(p) = scroll_bar(ui, id("tl-hbar"), htrack, false, ed.scroll, max_scroll, visible, &mut ed.bar_anchor) {
        ed.scroll = p;
    }
    if max_scroll > 0.0 {
        // Playhead tick on the time bar.
        let px = htrack.x + ((warp.d(ed.program.position) / (max_scroll + visible)).clamp(0.0, 1.0) * htrack.w as f64) as i32;
        ui.c.vline(px, htrack.y, htrack.bottom(), 2 * s, th.orange);
    }
    geo = Geo::new(ed, lanes, s, hv, ha, ed.vscroll);

    // Far-left Bar height toggles: shrink / grow the strip only (never dock
    // panels, Captions window, or Transcript). Hit-tested before ruler / clips.
    if geo.bar.h > 0
        && lane_popout(
            ui,
            headers,
            geo.bar,
            "tl-bar-pop",
            if ed.areas_bar_exp {
                "Bar height: shrink the Areas bar (thin range lines stay on the timeline)"
            } else {
                "Bar height: grow the Areas bar"
            },
            ed.areas_bar_exp,
        )
    {
        ed.areas_bar_exp = !ed.areas_bar_exp;
    }
    if geo.cc.h > 0
        && lane_popout(
            ui,
            headers,
            geo.cc,
            "tl-cc-pop",
            if ed.cap_bar_exp {
                "Bar height: shrink the Captions bar"
            } else {
                "Bar height: grow the Captions bar"
            },
            ed.cap_bar_exp,
        )
    {
        ed.cap_bar_exp = !ed.cap_bar_exp;
    }
    if geo.titles.h > 0
        && lane_popout(
            ui,
            headers,
            geo.titles,
            "tl-titles-pop",
            if ed.titles_bar_exp {
                "Bar height: shrink the Titles bar (thin range lines stay on the timeline)"
            } else {
                "Bar height: grow the Titles bar"
            },
            ed.titles_bar_exp,
        )
    {
        ed.titles_bar_exp = !ed.titles_bar_exp;
    }

    let scroll = ed.scroll;
    let (wa, wb) = (warp.clone(), warp.clone());
    let t2x = move |t: f64| lanes.x + ((wa.d(t) - scroll) * pxps).round() as i32;
    let x2t = move |x: i32| wb.t(scroll + (x - lanes.x) as f64 / pxps);
    let track_at = |my: i32| -> Option<usize> { geo.track_at(my) };

    // ---- ruler (hover: a guide line and the time a click would land on)
    #[cfg(test)]
    crate::ui::audit::hscroll(ruler);
    time_ruler(ui, ruler, x2t(lanes.x), pxps, x2t(lanes.right()) - x2t(lanes.x), &t2x, &|t| short_tc(t, fps));
    // Highlights / Socials live in the Areas bar (not on the ruler face).
    // In and Out on the ruler: their edges drag (before the ruler takes the press).
    {
        let (in_id, out_id) = (id("tl-mark-in"), id("tl-mark-out"));
        let grab = 4 * s;
        let near = [(true, ed.mark_in), (false, ed.mark_out)]
            .into_iter()
            .filter_map(|(first, m)| m.map(|t| (first, (t2x(t) - ui.inp.mx).abs())))
            .filter(|(_, d)| *d <= grab)
            .min_by_key(|(_, d)| *d)
            .map(|(first, _)| first);
        if ui.hover(ruler) && ed.drag.is_none() {
            if let Some(first) = near {
                ui.st.cursor = Cursor::ResizeH;
                ui.tip(ruler, if first { "In: drag to move it (I sets it at the playhead)" } else { "Out: drag to move it (O sets it at the playhead)" });
                if ui.inp.pressed[0] && ui.st.active == 0 {
                    ui.st.active = if first { in_id } else { out_id };
                }
            }
        }
        if (ui.st.active == in_id || ui.st.active == out_id) && ui.inp.down[0] {
            ui.st.cursor = Cursor::ResizeH;
            let frame = 1.0 / ed.fps.max(1.0);
            let t = ed.snap_frame(snap_time(ed, x2t(ui.inp.mx), pxps, ed.view.snap_px * s as f64).clamp(0.0, ed.duration));
            if ui.st.active == in_id {
                ed.mark_in = Some(ed.mark_out.map_or(t, |o| t.min(o - frame)));
            } else {
                ed.mark_out = Some(ed.mark_in.map_or(t, |i| t.max(i + frame)));
            }
        }
    }
    let rb = ui.behave(id("tl-ruler"), ruler);
    if ui.hover(ruler) && ui.inp.pressed[1] {
        // On a marker's flag: that marker's menu; elsewhere the ruler's.
        let grab = 7 * s;
        let near = ed.markers.iter().enumerate().map(|(i, m)| (i, (t2x(m.t) - ui.inp.mx).abs())).filter(|&(_, d)| d <= grab).min_by_key(|&(_, d)| d).map(|(i, _)| i);
        match near {
            Some(i) => ed.marker_menu = Some((ui.inp.mx, ui.inp.my, i)),
            None => ed.ruler_menu = Some((ui.inp.mx, ui.inp.my, x2t(ui.inp.mx).max(0.0))),
        }
    }
    if rb.held {
        ed.program.playing = false;
        ed.program.position = ed.snap_frame(x2t(ui.inp.mx).clamp(0.0, ed.duration));
        ed.scrubbing = true;
    }
    let ruler_hover = rb.hovered && !rb.held && ed.drag.is_none();

    // ---- track rows (lanes + headers), clipped to their section
    for (i, lr, k) in geo.rows.iter().copied() {
        let sec = geo.sec[k];
        let band = Rect::new(body.x, sec.y, body.w, sec.h);
        if lr.bottom() < sec.y || lr.y > sec.bottom() {
            continue;
        }
        ui.c.push_clip(band);
        let alt = geo.rows.iter().position(|(t, _, _)| *t == i).unwrap_or(0) % 2 == 1;
        ui.c.fill_rect(lr, if alt { th.lane_alt } else { th.lane });
        ui.c.hline(body.x, body.right(), lr.bottom() - 1, 1, th.border);
        ui.c.pop_clip();
    }
    if geo.divider.h > 0 {
        let d = Rect::new(body.x, geo.divider.y, body.w, geo.divider.h);
        ui.c.fill_rect(d, if divider_hot { th.accent_dim } else { th.border });
        // Grip in the middle of the lanes.
        let (gx, gy) = (lanes.x + lanes.w / 2, d.cy());
        for k in -2..=2 {
            ui.c.fill_rect(Rect::new(gx + k * 6 * s - s, gy - s, 2 * s, 2 * s), if divider_hot { th.text } else { th.text_faint });
        }
    }

    #[cfg(test)]
    crate::ui::audit::hscroll(lanes);
    #[cfg(test)]
    for sec in geo.sec {
        crate::ui::audit::vscroll(sec);
    }
    // ---- clips
    if ed.fx_waves.poll() || ed.fx_waves.busy() {
        ui.st.animating = true; // (a render came in, or is coming: draw again)
    }
    let mixes = std::sync::Arc::new(ed.track_mixes(false));
    // Free-running tracks (not cut with the closed areas) are drawn where they
    // are heard: later after each closed area, and torn over it.
    let folds = ed.folds();
    let heard_mixes = if folds.iter().any(|f| !f.is_plain()) { std::sync::Arc::new(ed.track_mixes(true)) } else { mixes.clone() };
    let sel = ed.selected.clone();
    let paths: std::collections::HashMap<u64, std::path::PathBuf> = ed.media.iter().map(|m| (m.id, m.info.path.clone())).collect();
    // What lies over clips (transition blocks spanning a cut, keyframes, tags)
    // is drawn after every clip, so a neighbour drawn later never covers it.
    let mut over: Vec<(Clip, Rect, Rect)> = Vec::new();
    // Volume lines are hit-tested last (lowest priority): fades, ducks, levels
    // and other overlays on the clip take the click when they overlap.
    let mut vol_hits: Vec<(usize, Rect, Rect, Vec<(i32, i32)>, Vec<Rect>)> = Vec::new();
    ed.tidy_compounds();
    for ci in 0..ed.clips.len() {
        let c = ed.clips[ci].clone();
        // A closed compound clip's clips show as one block (drawn below).
        if ed.closed_compound_of(c.id).is_some() {
            continue;
        }
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let fold = &folds[c.track];
        let (x0, x1) = (t2x(fold.edit(c.start)), t2x(fold.edit_end(c.end())));
        let seen_x = &t2x;
        let x2t = |x: i32| fold.play(x2t(x));
        if x1 < lanes.x || x0 > lanes.right() || lr.bottom() < sec.y || lr.y > sec.bottom() {
            continue;
        }
        let cr = Rect::new(x0, lr.y + 2 * s, (x1 - x0).max(2), lr.h - 4 * s);
        // Film strip: one thumbnail per tile, from the key frame at that point of the source.
        let mut strip = Vec::new();
        if c.kind == TrackKind::Video && cr.w > 24 * s && ed.view.filmstrips {
            let hh = (12 * s).min(cr.h / 2);
            let th_h = cr.h - hh - 2 * s;
            let tile_w = (th_h * 16 / 9).max(8 * s);
            let vis = cr.intersect(&lanes);
            if let Some(path) = paths.get(&c.media) {
                let mut x = cr.x + ((vis.x - cr.x) / tile_w) * tile_w;
                while x < vis.right() && th_h > 6 * s {
                    let src = c.src_at(x2t(x));
                    if let Some(img) = ed.video.thumb(c.media, c.stream, path, src) {
                        strip.push((Rect::new(x, cr.y + hh + s, tile_w, th_h), img));
                    }
                    x += tile_w;
                }
            }
        }
        // Effects in the waveform: the rendered sound (when something changes it
        // beyond its level), and its level at each moment.
        let wave = if c.kind == TrackKind::Audio && ed.view.waveforms && ed.view.wave_fx {
            let rendered = match ed.wave_fx_sig(&c) {
                Some(sig) => {
                    let src = || ed.wave_source(&c);
                    let src = src();
                    ed.fx_waves.get(c.id, sig, move || src)
                }
                None => None,
            };
            Some(WaveFx { rendered, mixes: if fold.is_plain() { mixes.clone() } else { heard_mixes.clone() } })
        } else {
            None
        };
        let audio = if c.kind == TrackKind::Audio && ed.view.waveforms { ed.audio.get(c.media, c.stream) } else { None };
        let tr = &ed.tracks[c.track];
        ui.c.push_clip(sec);
        let offline = ed.is_offline(c.media);
        // The closed areas it is torn over, left to right, on screen.
        let gaps: Vec<(i32, i32)> = fold.tears(c.start, c.end()).into_iter().map(|(a, b)| (seen_x(a), seen_x(b))).filter(|g| g.1 - g.0 >= 2).collect();
        let mut names = Vec::new();
        for piece in pieces_of(cr, &gaps) {
            ui.c.push_clip(piece);
            names.extend(draw_clip(ui, &c, cr, sel.contains(&c.id), tr.enabled, tr.color, audio, &x2t, &strip, offline, wave.as_ref()));
            ui.c.pop_clip();
        }
        for &(a, b) in &gaps {
            draw_tear(ui, cr, a, b, &c, tr.color, tr.enabled);
            ui.tip(Rect::new(a, cr.y, b - a, cr.h).intersect(&sec).intersect(&lanes), "This channel isn't cut with the area: it carries on unbroken on the other side of it");
        }
        if offline {
            let p = paths.get(&c.media).map(|p| p.display().to_string()).unwrap_or_default();
            ui.tip(cr.intersect(&sec), &format!("Media offline: the file is missing, so this clip doesn't play.
{p}
Put the file back, or use Replace media."));
        }
        vol_hits.push((ci, cr, sec.intersect(&lanes), gaps, names));
        ui.c.pop_clip();
        over.push((c, cr, sec));
    }
    for (c, cr, sec) in &over {
        ui.c.push_clip(*sec);
        let fold = &folds[c.track];
        clip_marks(ui, ed, c, *cr, &|t| t2x(fold.edit(t)));
        ui.c.pop_clip();
    }
    // Closed compound clips: one block each on their top clip's track.
    for k in 0..ed.compounds.len() {
        if ed.compounds[k].open {
            continue;
        }
        let Some((tr, a, b, _)) = ed.compound_span(k) else { continue };
        let Some((lr, sec)) = geo.row(tr) else { continue };
        let (xa, xb) = (t2x(folds[tr].edit(a)), t2x(folds[tr].edit_end(b)));
        let cr = Rect::new(xa, lr.y + 2 * s, (xb - xa).max(2), lr.h - 4 * s);
        if cr.right() < lanes.x || cr.x > lanes.right() {
            continue;
        }
        let link = ed.compounds[k].link;
        let n = ed.clips.iter().filter(|c| c.link == link).count();
        let sel = ed.clips.iter().any(|c| c.link == link && ed.selected.contains(&c.id));
        ui.c.push_clip(sec);
        ui.c.fill_round_rect(cr, 3 * s, crate::gfx::mix(th.title_clip, th.accent_dim, 128));
        // Stacked look: a second edge under the block.
        ui.c.hline(cr.x + 3 * s, cr.right() - 3 * s, cr.bottom() - 2 * s, s.max(1), with_alpha(th.clip_ink, 90));
        ui.c.stroke_rect(cr, if sel { 2 * s } else { 1 }, if sel { th.clip_ink } else { with_alpha(0, 170) });
        let label = format!("{}  ({n} clips)", ed.compounds[k].name);
        ui.text_left(Rect::new(cr.x + 6 * s, cr.y, (cr.w - 8 * s).max(0), ui.m.row_h.min(cr.h)), &label, th.clip_ink);
        ui.tip(cr, "A compound clip: its clips move, split and delete as one. Double-click or right-click > Open to see them; Break apart gives them back");
        ui.c.pop_clip();
    }

    // ---- headers (drawn after clips so they stay on top)
    let mut pick = None;
    let mut open_fx: Option<(usize, i32, i32)> = None;
    for (i, lr, k) in geo.rows.iter().copied() {
        let sec = geo.sec[k];
        if lr.bottom() < sec.y || lr.y > sec.bottom() {
            continue;
        }
        ui.c.push_clip(Rect::new(headers.x, sec.y, headers.w, sec.h));
        let hr = Rect::new(headers.x, lr.y, headers.w - 1, lr.h);
        ui.c.fill_rect(hr, th.panel);
        let linked = ed.follows_cuts(i);
        let trk = &mut ed.tracks[i];
        // Colour bar: click to pick the track colour.
        let bar = Rect::new(hr.x, hr.y, 6 * s, hr.h - 1);
        let bb = ui.behave(id_n("trk-color", i), bar);
        ui.tip(bar, "Channel colour: click to change it");
        ui.c.fill_rect(bar, trk.color);
        if bb.hovered {
            ui.c.stroke_rect(bar, 1, th.clip_ink);
            ui.st.cursor = Cursor::Hand;
        }
        if bb.clicked {
            pick = Some((i, bar.right() + 2 * s, bar.y));
        }
        let ib = (ui.m.track_h - 12 * s).clamp(10 * s, 16 * s);
        let r1 = Rect::new(hr.right() - 2 * ib - 6 * s, hr.y + 3 * s, ib, ib);
        let r2 = Rect::new(hr.right() - ib - 4 * s, hr.y + 3 * s, ib, ib);
        // The track's own name in front; "A1" / "V1" small after it (or alone when unnamed).
        let left = if trk.kind == TrackKind::Audio { r1.x - ib - 4 * s } else { r1.x - 2 * s };
        let id_w = ui.measure(&trk.name) + 6 * s;
        if trk.label.is_empty() {
            ui.text_left(Rect::new(hr.x + 10 * s, hr.y + 3 * s, left - hr.x - 12 * s, ib), &trk.name, th.text);
        } else {
            let name_w = (left - hr.x - 14 * s - if ed.view.track_ids { id_w } else { 0 }).max(8 * s);
            let lab = trk.label.clone();
            ui.text_left(Rect::new(hr.x + 10 * s, hr.y + 3 * s, name_w, ib), &lab, th.text);
            let nw = ui.measure(&crate::gfx::font::ellipsize(&lab, name_w, s)).min(name_w);
            if ed.view.track_ids {
                let tn = trk.name.clone();
                ui.text_left(Rect::new(hr.x + 10 * s + nw + 6 * s, hr.y + 3 * s, id_w, ib), &tn, th.text_faint);
            }
        }
        // Flags at a glance (second line), as icons with tips: voice, captions,
        // linked / independent; then the channel effects button (audio).
        {
            let fy = hr.y + ib + 6 * s;
            let fh = (ui.m.text_h() + 2 * s).min(hr.bottom() - fy - 2 * s);
            if fh > 6 * s {
                let mut fx = hr.x + 10 * s;
                let fx_w = if trk.kind == TrackKind::Audio { ui.measure("Fx") + 12 * s } else { 0 };
                let room = hr.right() - 4 * s - fx_w - 3 * s;
                let mut tag = |ui: &mut Ui, icon: Icon, tip: &str, col: u32| {
                    let w = fh + 6 * s;
                    if fx + w > room {
                        return;
                    }
                    let r = Rect::new(fx, fy, w, fh);
                    ui.tip(r, tip);
                    // A small pill in the flag's colour, its icon inside.
                    ui.c.fill_round_rect(r, r.h / 2, with_alpha(col, if th.dark { 60 } else { 70 }));
                    if !crate::ui::FLAT {
                        ui.c.outline_fade(r, (r.h / 2) as f32, s as f32, col, col, 200);
                    }
                    ui.icon(r.shrink_xy(3 * s, s), icon, th.text);
                    fx += w + 3 * s;
                };
                if trk.kind == TrackKind::Audio {
                    if trk.voice {
                        tag(ui, Icon::Mic, "Voice: someone speaks on this channel (Quiet times listens to it)", th.tag_voice);
                    }
                    if trk.cc {
                        tag(ui, Icon::Captions, "Captions are made from this channel's speech", th.tag_captions);
                    }
                }
                if linked {
                    tag(ui, Icon::Link, "Linked: cut with the video (stays in sync). Right-click the header to change.", th.tag_linked);
                } else {
                    tag(ui, Icon::Unlink, "Independent: keeps running when the video is cut (music, ambience). Right-click the header to change.", th.tag_free);
                }
                if trk.kind == TrackKind::Audio {
                    let r = Rect::new(hr.right() - 4 * s - fx_w, fy, fx_w, fh);
                    let on = !trk.cfx.is_empty();
                    let b = ui.behave(id_n("trk-fx", i), r);
                    let col = ui.chip_face(r, r.h / 2, on, b.hovered);
                    ui.text_center(r, "Fx", col);
                    ui.tip(r, if on { "Channel effects (on): levels, clean-up and effects for everything on this channel" } else { "Channel effects: levels, clean-up and effects for everything on this channel (Alt+drop an effect here too)" });
                    if b.clicked {
                        open_fx = Some((i, r.x, r.bottom() + 2 * s));
                    }
                }
            }
        }
        // Right-click a track header: its options (flags, level, linked / independent, delete).
        if ui.hover(hr) && ui.inp.pressed[1] {
            ed.track_menu = Some((i, ui.inp.mx, ui.inp.my));
        }
        let vis_icon = if trk.kind == TrackKind::Video { Icon::Eye } else { Icon::Speaker };
        ui.tip(r1, if trk.kind == TrackKind::Video { "Show / hide this channel" } else { "Mute / unmute this channel" });
        ui.tip(r2, "Lock: clips on this channel can't be moved, trimmed or cut");
        if ui.icon_button(id_n("trk-en", i), r1, vis_icon, trk.enabled) {
            trk.enabled = !trk.enabled;
        }
        if ui.icon_button(id_n("trk-lock", i), r2, Icon::Lock, trk.locked) {
            trk.locked = !trk.locked;
        }
        if trk.kind == TrackKind::Audio {
            // Solo
            let r0 = Rect::new(r1.x - ib - 2 * s, r1.y, ib, ib);
            let sb = ui.behave(id_n("trk-solo", i), r0);
            ui.tip(r0, "Solo: hear only the soloed channels");
            // Solo: solid yellow when on, else a plain button.
            if trk.solo {
                ui.c.fill_round_rect(r0, 4 * s, th.solo);
            } else {
                ui.button_face(r0, 4 * s, &sb, true);
            }
            ui.text_center(r0, "S", if trk.solo { th.dark_ink } else { th.text_dim });
            if sb.clicked {
                trk.solo = !trk.solo;
            }
        }
        ui.c.hline(hr.x, hr.right(), hr.bottom() - 1, 1, th.border);
        ui.c.pop_clip();
        if trk.locked {
            ui.c.push_clip(sec);
            ui.c.fill_rect(Rect::new(lanes.x, lr.y, lanes.w, lr.h), with_alpha(0, 70));
            ui.c.pop_clip();
        }
    }
    if pick.is_some() {
        ed.color_picker = pick;
    }
    if open_fx.is_some() {
        ed.chan_fx = open_fx;
        ed.chan_fx_rec = false;
    }
    ui.c.vline(headers.right() - 1, body.y, body.bottom(), 1, th.border);

    // Region past the end of the sequence content.
    let end_x = t2x(ed.content_end().max(0.0));
    if !ed.clips.is_empty() && end_x < lanes.right() {
        let ex = end_x.max(lanes.x);
        ui.c.fill_rect(Rect::new(ex, ruler.y, lanes.right() - ex, ruler.h), with_alpha(0, 60));
    }
    if ruler_hover {
        let t = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
        let xx = t2x(t);
        ui.c.push_clip(lanes_all);
        ui.c.vline(xx, ruler.y, lanes.bottom(), 1, with_alpha(th.clip_ink, 90));
        let tc = short_tc(t, fps);
        let tw = ui.measure(&tc) + 8 * s;
        let tr = Rect::new((xx + 4 * s).min(lanes.right() - tw), ruler.y + ruler.h - 14 * s, tw, 12 * s);
        ui.c.fill_round_rect(tr, 2 * s, with_alpha(0, 180));
        ui.text_center(tr, &tc, th.text);
        ui.c.pop_clip();
    }

    // ---- something dragged over the lanes: where it would land, shown all the while
    let (mx, my) = ui.mouse();
    let over_lanes = ui.inp.inside && lanes.contains(mx, my) && !ui.blocked;
    if let Some((_, start, moved)) = &mut ed.highlight_drag {
        *moved |= (mx - start.0).abs() > 6 * s || (my - start.1).abs() > 6 * s;
    }
    let dropping = if let Some(md) = ed.media_drag.as_ref().filter(|d| d.active) {
        Some(Dropping::Media(md.media.clone(), md.stream))
    } else if let Some(fd) = ed.lib.shelf_ui.drag.as_ref().filter(|d| d.active) {
        fd.read.clone().map(Dropping::Files)
    } else if let Some((d, _, true)) = &ed.title_new_drag {
        Some(Dropping::Title(d.clone()))
    } else if let Some((h, _, true)) = ed.highlight_drag {
        Some(Dropping::Highlight(h))
    } else {
        None
    };
    let mut landing = None;
    match dropping {
        Some(what) if over_lanes => {
            // Shift: free placement (no snapping to edges, playhead, markers).
            // Ctrl: free / new tracks; Alt: cut there and make room.
            let t = if ui.inp.mods.shift { x2t(mx).max(0.0) } else { snap_time(ed, x2t(mx).max(0.0), pxps, ed.view.snap_px * s as f64) };
            let place = super::editor::Place { new_track: ui.inp.mods.ctrl, split_insert: ui.inp.mods.alt };
            let target = track_at(my);
            let land = ed.landing_for(&what, t, target, place);
            ui.st.cursor = Cursor::Move;
            if ui.inp.released[0] {
                if land.ok {
                    drop_now(ed, what, (t, target, place), (mx, my), land.at, out);
                } else {
                    out.push(Action::Notify("It can't go there: a locked channel is in the way".into()));
                }
                ed.media_drag = None;
                ed.lib.shelf_ui.drag = None;
                ed.title_new_drag = None;
                ed.highlight_drag = None;
                ed.landing = None;
            } else {
                landing = Some((land, target));
            }
        }
        Some(_) => {}
        None => ed.landing = None,
    }
    if !ui.inp.down[0] {
        ed.highlight_drag = None;
    }
    // ---- an effect / transition dragged from the Effects panel
    if let Some((fid, _, true)) = ed.fx_drag.clone() {
        if over_lanes {
            let fold = track_at(my).and_then(|t| ed.folds().get(t).cloned()).unwrap_or_default();
            let (raw_t2x, raw_x2t) = (&t2x, &x2t);
            let t2x = |t: f64| raw_t2x(fold.edit(t));
            let x2t = |x: i32| fold.play(raw_x2t(x));
            let under = track_at(my).and_then(|tr| ed.clips.iter().find(|c| c.track == tr && x2t(mx) >= c.start && x2t(mx) < c.end()).cloned());
            if let Some(c) = &under {
                if let Some((lr, _)) = geo.row(c.track) {
                    let (x0, x1) = (t2x(c.start), t2x(c.end()));
                    ui.c.push_clip(lanes);
                    // Drop: the whole clip; Shift: a part of it (placed); Alt: the whole channel.
                    let alt = ui.inp.mods.alt;
                    let loose = super::effects_panel::placeable(&fid) && ui.inp.mods.shift && !alt;
                    if super::effects_panel::is_transition(&fid) {
                        // The edge it would go on.
                        let xe = if x2t(mx) - c.start < c.end() - x2t(mx) { x0 } else { x1 };
                        ui.c.fill_rect(Rect::new(xe - 3 * s, lr.y, 6 * s, lr.h), with_alpha(th.accent_hover, 200));
                    } else if let Some((tr, a, len)) = ed.region_spot(&fid, c.id, x2t(mx)).filter(|_| loose) {
                        // Where the 3 s placed effect would go (on the linked track for a sound on video).
                        if let Some((rr, _)) = geo.row(tr) {
                            let (xa, xb) = (t2x(a), t2x(a + len));
                            let br = Rect::new(xa, rr.y + s, (xb - xa).max(2 * s), rr.h - 2 * s);
                            ui.c.fill_rect(br, with_alpha(th.accent_hover, 50));
                            ui.c.stroke_rect(br, 2 * s, th.accent_hover);
                        }
                        ui.tip_hot(Rect::new(mx - 2, my - 2, 4, 4), "Shift+drop: placed here for 3 s (drag its ends after). Without Shift: the whole clip; Alt: the whole channel.");
                    } else if alt && !super::effects_panel::is_transition(&fid) {
                        // The whole channel.
                        ui.c.fill_rect(Rect::new(lanes.x, lr.y + s, lanes.w, lr.h - 2 * s), with_alpha(th.accent_hover, 40));
                        ui.c.stroke_rect(Rect::new(lanes.x, lr.y + s, lanes.w, lr.h - 2 * s), 2 * s, th.accent_hover);
                        ui.tip_hot(Rect::new(mx - 2, my - 2, 4, 4), "Alt+drop: on the whole channel (its Fx button changes it)");
                    } else {
                        ui.c.stroke_rect(Rect::new(x0, lr.y + s, x1 - x0, lr.h - 2 * s), 2 * s, th.accent_hover);
                    }
                    ui.c.pop_clip();
                }
            }
            if ui.inp.released[0] {
                ed.fx_drag = None;
                let msg = match under {
                    Some(c) => {
                        let shift = ui.inp.mods.shift;
                        let alt = ui.inp.mods.alt;
                        let tr = super::effects_panel::is_transition(&fid) || fid.starts_with("snd:");
                        let r = if alt && !tr && fid != super::effects_panel::FLOATER {
                            ed.channel_effect(&fid, c.id)
                        } else if !super::effects_panel::placeable(&fid) || (!shift && fid != super::effects_panel::FLOATER) {
                            ed.drop_effect(&fid, c.id, x2t(mx))
                        } else {
                            let r = ed.place_region(&fid, c.id, x2t(mx));
                            // The colour floater without Shift: over the whole clip.
                            if let (false, Ok(_), Some(g)) = (shift, &r, ed.fx_sel) {
                                ed.fill_region(g);
                            }
                            if fid == super::effects_panel::FLOATER && r.is_ok() {
                                ed.fx_tab = 1;
                                out.push(Action::ShowPanel(PanelId::Effects));
                            }
                            r
                        };
                        match r {
                            Ok(m) | Err(m) => m,
                        }
                    }
                    None => "Drop it on a clip".to_string(),
                };
                out.push(Action::Notify(msg));
            }
        }
    }
    // ---- files dropped from the OS onto the timeline
    if let Some((ids, dx, dy)) = ed.dropped.clone() {
        if lanes.contains(dx, dy) {
            let (mut t, target, place) = match ed.drop_spot.take() {
                Some(spot) => spot,
                None => (snap_time(ed, x2t(dx).max(0.0), pxps, ed.view.snap_px * s as f64), track_at(dy), Default::default()),
            };
            ed.place = place;
            for mid in ids {
                let d = ed.media_item(mid).map(|m| m.info.duration).unwrap_or(0.0);
                if ed.request_add(mid, t, target) {
                    t += d;
                }
            }
            ed.place = Default::default();
            ed.dropped = None;
        }
    }

    // ---- markers and In / Out on the ruler (lines through the lanes)
    {
        ui.c.push_clip(lanes_all);
        if ed.mark_in.is_some() || ed.mark_out.is_some() {
            let (a, b) = ed.in_out();
            let (xa, xb) = (t2x(a), t2x(b));
            ui.c.fill_rect(Rect::new(xa, ruler.y, (xb - xa).max(1), ruler.h), with_alpha(th.accent, 60));
            for (t, set) in [(a, ed.mark_in.is_some()), (b, ed.mark_out.is_some())] {
                if set {
                    let xx = t2x(t);
                    ui.c.vline(xx, ruler.y, lanes.bottom(), s.max(1), with_alpha(th.accent_hover, 150));
                }
            }
        }
        // Beats in music: thin ticks along the bottom of the ruler (clips snap to them).
        if !ed.beats.is_empty() {
            let (lo, hi) = (scroll - 1.0, scroll + visible + 1.0);
            let from = ed.beats.partition_point(|t| *t < lo);
            let tall = (ruler.h / 4).max(3 * s);
            for t in ed.beats[from..].iter().take_while(|t| **t <= hi) {
                ui.c.vline(t2x(*t), ruler.bottom() - tall, ruler.bottom(), s.max(1), with_alpha(th.accent, 170));
            }
        }
        for (t, who, text) in &ed.team_notes {
            let xx = t2x(*t);
            if xx < lanes.x - 8 * s || xx > lanes.right() + 8 * s {
                continue;
            }
            let w = 4 * s;
            let cy = ruler.bottom() - w - s;
            ui.c.fill_triangle([(xx - w, cy), (xx, cy - w), (xx + w + 1, cy)], th.orange);
            ui.c.fill_triangle([(xx - w, cy), (xx + w + 1, cy), (xx, cy + w)], th.orange);
            if ruler.contains(ui.inp.mx, ui.inp.my) && (ui.inp.mx - xx).abs() <= w + 2 * s && ui.inp.my >= cy - w - 2 * s {
                let line = format!("{who}: {}  {}", text.replace('\n', " "), short_tc(*t, fps));
                ui.text(xx + w + 3 * s, cy - ui.m.row_h / 2, &line, th.orange);
            }
        }
        for m in &ed.markers {
            let mcol = m.kind.color();
            let xx = t2x(m.t);
            if xx < lanes.x - 8 * s || xx > lanes.right() + 8 * s {
                continue;
            }
            ui.c.vline(xx, ruler.y + ruler.h / 2, lanes.bottom(), 1, with_alpha(mcol, 90));
            let w = 5 * s;
            ui.c.fill_triangle([(xx - w, ruler.y + 2 * s), (xx + w + 1, ruler.y + 2 * s), (xx, ruler.y + 2 * s + 2 * w)], mcol);
            if ruler.contains(ui.inp.mx, ui.inp.my) && (ui.inp.mx - xx).abs() <= w + 2 * s {
                let name = format!("{}: {}  {}   (right-click: rename, change, delete)", m.kind.label(), m.name, short_tc(m.t, fps));
                ui.text(xx + w + 3 * s, ruler.y + 2 * s, &name, mcol);
            }
        }
        ui.c.pop_clip();
    }

    let zoom_zone: Rect;
    // ---- zoom corner (bottom right): hover or click the magnifier for - / + / Fit
    {
        let zc = (hbar.h + 10 * s).max(20 * s);
        let corner = Rect::new(hbar.right() - zc, hbar.y + hbar.h - zc.min(hbar.h + 8 * s), zc, zc.min(hbar.h + 8 * s));
        let (zoom, zone) = zoom_corner(ui, "tl-zoom", corner, &mut ed.zoom_pinned, &mut ed.zoom_open);
        zoom_zone = zone;
        let mt = scroll + visible / 2.0;
        let zoom_to = match zoom {
            Some(Zoom::Out) => Some((ed.zoom / 1.5).max(0.5)),
            Some(Zoom::In) => Some((ed.zoom * 1.5).min(4000.0)),
            Some(Zoom::Fit) => {
                // The whole edit fills the lanes.
                let end = warp.d(ed.content_end()).max(1.0);
                ed.zoom = (lanes.w as f64 / (end * 1.03) / s as f64).clamp(0.5, 4000.0);
                ed.scroll = 0.0;
                None
            }
            None => None,
        };
        if let Some(z) = zoom_to {
            // Keep the middle of the view in place.
            ed.zoom = z;
            ed.scroll = (mt - lanes.w as f64 / 2.0 / (z * s as f64)).max(0.0);
        }
    }

    // ---- Areas bar: socials + highlights + cut/quiet/review (under the ruler)
    if ed.hl_timeline {
        highlight_tint(ui, ed, lanes, &t2x);
    }
    if ed.shot_timeline {
        social_tint(ui, ed, lanes, &t2x);
    }
    let area_rclick = draw_areas_bar(ui, ed, lanes, ruler, geo.bar, headers, &t2x, &x2t, pxps, out);
    // ---- level points on audio tracks (the mixer follows them)
    let level_rclick = draw_levels(ui, ed, lanes, &geo, &t2x, &x2t);
    let level_rclick = draw_ducks(ui, ed, lanes, &geo, &t2x, &x2t) || level_rclick;
    let level_rclick = draw_speed_zones(ui, ed, lanes, &geo, &t2x, &x2t, out) || level_rclick;
    let level_rclick = draw_fx_regions(ui, ed, lanes, &geo, &t2x, &x2t) || level_rclick;
    draw_fade_bumpers(ui, ed, lanes, &geo, &t2x, &x2t);
    // Volume line after overlays so fade handles (and ducks / levels) always win.
    for (ci, cr, area, gaps, names) in vol_hits {
        clip_volume(ui, ed, ci, cr, area, &gaps, &names);
    }
    // ---- Titles bar (banner under Areas): like Areas / Captions — not a video track.
    // Click selects, drag moves, edges trim, double-click opens the Title designer,
    // right-click for its menu, Delete removes it. A right click on a title opens
    // only its menu (not a lane menu as well).
    let title_rclick = draw_titles_bar(ui, ed, lanes, geo.titles, headers, &t2x, &x2t, out);
    // ---- the Captions lane (between video and audio): a block per caption.
    // Click: show it in the Transcript panel; drag its sides to time it, its
    // middle to move it; a line across every track shows the edge being set.
    // Far-left Bar height only expands / minimizes this banner (never Captions window).
    if geo.cc.h > 0 {
        let lane = geo.cc;
        ui.c.fill_rect(Rect::new(headers.x, lane.y, lanes.right() - headers.x, lane.h), th.lane_alt);
        ui.c.hline(headers.x, lanes.right(), lane.bottom() - 1, 1, th.border);
        // After chrome fill so Bar height chevrons stay visible (hit claimed earlier).
        draw_lane_height(ui, headers, lane, "tl-cc-pop", ed.cap_bar_exp);
        let cc_label_x = headers.x + 22 * s;
        let cc_label = Rect::new(cc_label_x, lane.y, (headers.right() - cc_label_x).max(0), lane.h);
        ui.text_left(cc_label, &format!("Captions ({})", ed.captions.len()), th.text_dim);
        ui.tip(
            cc_label,
            "Captions lane: one row per speaker so overlapping talk stays readable. Far-left Bar height shrinks or grows this banner. Click a caption (or this label) for Transcript details; toolbar Captions chip hides the lane.",
        );
        // Label click: Transcript details (not the Captions window).
        if ui.press(id("tl-cc-label"), cc_label).clicked && !ed.captions.is_empty() {
            let at = ed.captions.iter().position(|c| ed.program.position >= c.start && ed.program.position < c.end).unwrap_or(0);
            out.push(Action::ShowCaption(at));
        }
        if !ui.inp.down[0] {
            ed.cap_drag = None;
        }
        let speaker_rows = super::captions::caption_speaker_rows(&ed.captions);
        let n_rows = speaker_rows.len().max(1) as i32;
        if ed.cap_bar_exp {
        ui.c.push_clip(lane);
        let mut go = None;
        let n = ed.captions.len();
        let grab = (5 * s).max(3);
        let row_h = ((lane.h - 2 * s) / n_rows).max(crate::gfx::font::line_height(s) + 2 * s);
        for i in 0..n {
            let c = ed.captions[i].clone();
            let (xa, xb) = (t2x(c.start), t2x(c.end));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            let row = super::captions::caption_row_of(&ed.captions, i, &speaker_rows) as i32;
            let ry = lane.y + s + row * row_h;
            let r = Rect::new(xa, ry, (xb - xa).max(3), (row_h - s).max(8 * s).min(lane.bottom() - ry));
            let now = ed.program.position >= c.start && ed.program.position < c.end;
            let dragging = ed.cap_drag.is_some_and(|d| d.0 == i);
            let mut hovered = false;
            for (part, pr) in [(0u8, Rect::new(r.x - grab / 2, r.y, grab, r.h)), (1, Rect::new(r.right() - grab / 2, r.y, grab, r.h)), (2, Rect::new(r.x + grab / 2, r.y, (r.w - grab).max(1), r.h))] {
                let b = ui.behave(id_n(&format!("cc-lane{part}"), i), pr);
                hovered |= b.hovered;
                if part < 2 && (b.hovered || b.held) {
                    ui.st.cursor = Cursor::ResizeH;
                }
                if b.held && ui.inp.pressed[0] {
                    ed.cap_drag = Some((i, part, x2t(ui.inp.mx) - c.start, false));
                    ed.banner_press = Some(ui.inp.mx);
                }
                if b.clicked && part == 2 && ed.banner_press.is_none_or(|x| (ui.inp.mx - x).abs() <= 3 * s) {
                    go = Some(i);
                }
            }
            let base = if now { th.caption_now } else { th.caption_clip };
            ui.c.fill_round_rect(r, 3 * s, with_alpha(base, if hovered || dragging { 245 } else { 205 }));
            ui.c.stroke_rect(r, if dragging { 2 * s } else { 1 }, if dragging { th.accent } else { with_alpha(0, 160) });
            // Handles.
            ui.c.fill_rect(Rect::new(r.x + s, r.y + r.h / 4, s.max(1) * 2, r.h / 2), with_alpha(0, 120));
            ui.c.fill_rect(Rect::new(r.right() - 3 * s, r.y + r.h / 4, s.max(1) * 2, r.h / 2), with_alpha(0, 120));
            if r.w > 20 * s {
                ui.c.push_clip(r.shrink_xy(4 * s, 0).intersect(&lane));
                let label = if !c.who.is_empty() && speaker_rows.len() > 1 && !c.text.starts_with(&format!("{}:", c.who)) {
                    format!("{}: {}", c.who, c.text.replace('\n', " "))
                } else {
                    c.text.replace('\n', " ")
                };
                ui.text_left(r.shrink_xy(5 * s, 0), &label, th.dark_ink);
                ui.c.pop_clip();
            }
            let who_bit = if c.who.is_empty() { String::new() } else { format!("{} · ", c.who) };
            ui.tip_hot(r, &format!("{who_bit}{}  ({:.1} s) - drag the sides to time it, the middle to move it; click: Transcript", c.text, c.end - c.start));
        }
        ui.c.pop_clip();
        // Dragging: within same-speaker neighbours, at least MIN_LEN long, snapped to frames
        // (Shift: free), with a line over every track at the edge being set.
        if let Some((i, part, off, recorded)) = ed.cap_drag {
            let moved = ed.banner_press.is_some_and(|x| (ui.inp.mx - x).abs() > 3 * s);
            if moved && i < ed.captions.len() {
                if !recorded {
                    // One undo step per drag (a plain click makes none).
                    ed.record_edit("Time caption");
                    ed.cap_drag = Some((i, part, off, true));
                }
                let raw = x2t(ui.inp.mx).max(0.0);
                let t = if ui.inp.mods.shift { raw } else { ed.snap_frame(raw) };
                let min = super::captions::MIN_LEN;
                let (lo, hi) = super::captions::same_speaker_neighbors(&ed.captions, i);
                let (a, b) = (ed.captions[i].start, ed.captions[i].end);
                // (Bounds that can't hold, e.g. a neighbour over it: it stays as it is.)
                let (na, nb) = match part {
                    0 => (t.clamp(lo.min(b - min), b - min), b),
                    1 => (a, t.clamp(a + min, hi.max(a + min))),
                    _ => {
                        let len = b - a;
                        let na = (if ui.inp.mods.shift { raw - off } else { ed.snap_frame(raw - off) }).clamp(lo, (hi - len).max(lo));
                        (na, na + len)
                    }
                };
                ed.captions[i].start = na;
                ed.captions[i].end = nb;
                let edge = if part == 1 { nb } else { na };
                let ex = t2x(edge);
                ui.c.push_clip(lanes);
                ui.c.vline(ex, lanes.y, lanes.bottom(), s.max(1), with_alpha(th.caption_now, 220));
                ui.c.pop_clip();
                ui.st.cursor = if part == 2 { Cursor::Move } else { Cursor::ResizeH };
            }
        }
        if let Some(i) = go {
            out.push(Action::ShowCaption(i));
        }
        } else {
            // Minimized: thin range lines per caption, coloured like the expanded blocks.
            let line_h = (3 * s).max(2).min((lane.h - 2).max(1));
            let gap = 1.max(s / 2);
            let step = ((line_h + gap).min(((lane.h - 2) / n_rows).max(line_h))).max(line_h);
            ui.c.push_clip(Rect::new(lanes.x, lane.y, lanes.w, lane.h));
            for i in 0..ed.captions.len() {
                let c = &ed.captions[i];
                let (xa, xb) = (t2x(c.start), t2x(c.end));
                if xb < lanes.x || xa > lanes.right() {
                    continue;
                }
                let row = super::captions::caption_row_of(&ed.captions, i, &speaker_rows) as i32;
                let y = (lane.y + 1 + row * step).min(lane.bottom() - line_h);
                let a = xa.max(lanes.x);
                let w = (xb.min(lanes.right()) - a).max(2);
                let now = ed.program.position >= c.start && ed.program.position < c.end;
                let col = if now { th.caption_now } else { th.caption_clip };
                ui.c.fill_rect(Rect::new(a, y, w, line_h), with_alpha(col, 235));
            }
            ui.c.pop_clip();
        } // cap_bar_exp: caption blocks / minimized lines
    }

    // ---- lane interaction
    let edge_px = (5 * s).max(4);
    // Clip under the pointer and which edge (if near one).
    let hit = |ed: &Editor, mx: i32, my: i32| -> Option<(u64, Option<Edge>)> {
        let tr = track_at(my)?;
        // A closed compound clip's block: the whole compound (its clips move together; no trimming).
        for k in 0..ed.compounds.len() {
            if ed.compounds[k].open {
                continue;
            }
            if let Some((ktr, a, b, top)) = ed.compound_span(k) {
                let (xa, xb) = (t2x(folds[tr].edit(a)), t2x(folds[tr].edit_end(b)));
                if ktr == tr && mx >= xa && mx < xb.max(xa + 2) {
                    return Some((top, None));
                }
            }
        }
        let fold = folds.get(tr)?;
        // (A torn clip isn't there inside the closed area.)
        if fold.in_cut(x2t(mx)) {
            return None;
        }
        let span = |c: &Clip| (t2x(fold.edit(c.start)), t2x(fold.edit_end(c.end())));
        let c = ed.clips.iter().rev().find(|c| c.track == tr && mx >= span(c).0 && mx < span(c).1.max(span(c).0 + 2) && ed.closed_compound_of(c.id).is_none())?;
        let (x0, x1) = span(c);
        let zone = edge_px.min((x1 - x0) / 3);
        let edge = if mx - x0 < zone {
            Some(Edge::Left)
        } else if x1 - mx <= zone {
            Some(Edge::Right)
        } else {
            None
        };
        Some((c.id, edge))
    };
    let lanes_id = id("tl-lanes");
    let lane_hover = ui.hover(lanes) && !ui.blocked && !zoom_zone.contains(mx, my);
    transition_marks(ui, ed, &geo, lanes, &t2x, &x2t);
    let free = ui.st.active == 0 && ed.drag.is_none();
    let pressed = lane_hover && free && ui.inp.pressed[0];
    let mid_pressed = lane_hover && free && ui.inp.pressed[2];
    if pressed || mid_pressed {
        ui.st.active = lanes_id;
    }
    let held = ui.st.active == lanes_id && ui.inp.down[0];
    let mods = ui.inp.mods;
    let snap_tol = if ed.snapping && !mods.shift { ed.view.snap_px * s as f64 / pxps } else { 0.0 };

    // Keyframe diamonds (along a clip's foot): drag one to move it along its
    // clip; Ctrl+drag leaves it and puts a copy where it is let go (Select and
    // Keyframe tools; the Keyframe tool picks them up at any height).
    let kd = (3 * s).max(2);
    let diamond_at = |ed: &Editor, mx: i32, my: i32, any_y: bool| -> Option<(u64, bool, f64)> {
        let tr = track_at(my)?;
        let (lr, _) = geo.row(tr)?;
        let yk = lr.bottom() - 4 * s - kd;
        if !any_y && (my - yk).abs() > kd + 3 * s {
            return None;
        }
        let fold = folds.get(tr)?;
        for c in ed.clips.iter().filter(|c| c.track == tr) {
            for (social, keys) in [(true, &c.social_keys), (false, &c.keys)] {
                for k in keys.iter() {
                    let t = c.t_at(k.src);
                    if t >= c.start - 1e-6 && t <= c.end() + 1e-6 && (t2x(fold.edit(t)) - mx).abs() <= kd + 2 * s {
                        return Some((c.id, social, k.src));
                    }
                }
            }
        }
        None
    };
    let took_key = pressed && !mods.alt && matches!(ed.tool, Tool::Select | Tool::Keyframe) && ed.key_drag.is_none() && {
        match diamond_at(ed, mx, my, ed.tool == Tool::Keyframe) {
            Some((clip, social, src)) => {
                ed.key_drag = Some(super::editor::KeyDrag { clip, social, src, mx0: mx, moved: false });
                if let Some(c) = ed.clip(clip) {
                    ed.program.position = c.t_at(src);
                }
                true
            }
            None => false,
        }
    };
    let pressed = pressed && !took_key;
    if let Some(mut g) = ed.key_drag {
        let fold = ed.clip(g.clip).and_then(|c| folds.get(c.track)).cloned().unwrap_or_default();
        let row = ed.clip(g.clip).and_then(|c| geo.row(c.track)).map(|(r, _)| r);
        if (mx - g.mx0).abs() > 3 * s {
            g.moved = true;
        }
        let copy = mods.ctrl;
        if g.moved {
            if let Some(lr) = row {
                // Where it would land (on its clip), and whether it is a copy.
                let (yk, x) = (lr.bottom() - 4 * s - kd, mx);
                let col = if g.social { th.keyframe_social } else { th.keyframe };
                let dd = kd + s;
                ui.c.push_clip(lanes);
                ui.c.fill_triangle([(x, yk - dd), (x + dd, yk), (x - dd, yk)], with_alpha(col, 200));
                ui.c.fill_triangle([(x - dd, yk), (x + dd, yk), (x, yk + dd)], with_alpha(col, 200));
                let tag = if copy { "copy here" } else { "move here" };
                let tw = ui.measure(tag) + 8 * s;
                let tr = Rect::new(x - tw / 2, yk - dd - ui.m.text_h() - 6 * s, tw, ui.m.text_h() + 2 * s);
                ui.c.fill_round_rect(tr, 3 * s, with_alpha(0, 170));
                ui.text_center(tr, tag, th.text);
                ui.c.pop_clip();
            }
            ui.st.cursor = Cursor::Move;
        }
        if ui.inp.down[0] {
            ed.key_drag = Some(g);
        } else {
            ed.key_drag = None;
            if g.moved {
                let to = fold.play(x2t(mx).max(0.0));
                ed.record_edit(if copy { "Copy keyframe" } else { "Move keyframe" });
                if let Some(src) = ed.move_key(g.clip, g.social, g.src, to, copy) {
                    if let Some(c) = ed.clip(g.clip) {
                        ed.program.position = c.t_at(src);
                    }
                    out.push(Action::Notify(if copy { "Keyframe copied (the original stays)".into() } else { "Keyframe moved".into() }));
                }
            }
        }
    }

    // Closable gaps: a red X in each (click its arms to close the gap).
    let mut gap_hot = None;
    if ed.drag.is_none() && matches!(ed.tool, Tool::Select | Tool::Ripple | Tool::Slip | Tool::Crop) {
        let mut seen: Vec<(u64, u64)> = Vec::new();
        ui.c.push_clip(lanes);
        for (track, a, b) in ed.closable_gaps() {
            if seen.contains(&(a.to_bits(), b.to_bits())) {
                continue;
            }
            seen.push((a.to_bits(), b.to_bits()));
            let Some((lr, sec)) = geo.row(track) else { continue };
            if lr.cy() < sec.y || lr.cy() >= sec.bottom() {
                continue;
            }
            let (xa, xb) = (t2x(folds[track].edit_end(a)), t2x(folds[track].edit(b)));
            let size = (10 * s).min((xb - xa) - 4 * s).min(lr.h - 6 * s);
            if size < 6 * s {
                continue;
            }
            let (cx, cy) = ((xa + xb) / 2, lr.y + lr.h / 2);
            let xr = Rect::new(cx - size / 2, cy - size / 2, size, size);
            let hot = lane_hover && Rect::new(xr.x - 2 * s, xr.y - 2 * s, xr.w + 4 * s, xr.h + 4 * s).contains(mx, my);
            let col = if hot { th.mark_area_hot } else { with_alpha(th.mark_area, 200) };
            let w = if hot { 3 * s } else { 2 * s };
            ui.c.line(xr.x, xr.y, xr.right(), xr.bottom(), w, col);
            ui.c.line(xr.x, xr.bottom(), xr.right(), xr.y, w, col);
            if hot {
                gap_hot = Some((a, b));
                ui.st.cursor = Cursor::Hand;
            }
        }
        ui.c.pop_clip();
    }

    // Right-click a clip: its menu (the clip's group is selected); an empty
    // part of a track: the track's menu (level points, options...).
    // A transition's mark on a clip (the row's height): its own menu.
    let tr_hit = track_at(my).and_then(|tr| {
        geo.row(tr)?;
        let fold = folds.get(tr)?;
        let t2x = |t: f64| t2x(fold.edit(t));
        let half = 0.5 / ed.fps.max(1.0);
        ed.clips.iter().filter(|c| c.track == tr && c.kind == TrackKind::Video).find_map(|c| {
            if let Some(t) = &c.tin {
                let joined = ed.clips.iter().any(|p| p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half);
                let from = if joined { c.start - t.lead() } else { c.start };
                let (a, b) = (t2x(from), t2x(from + t.dur).max(t2x(from) + 6 * s));
                if mx >= a && mx <= b {
                    return Some((c.id, true));
                }
            }
            if let Some(t) = &c.tout {
                let w = (t2x(c.end()) - t2x(c.end() - t.dur)).max(6 * s);
                if mx >= t2x(c.end()) - w && mx <= t2x(c.end()) {
                    return Some((c.id, false));
                }
            }
            None
        })
    });
    if tr_hit.is_some() {
        ui.tip_hot(Rect::new(mx - 2, my - 2, 4, 4), "Transition: click to select it (drag its sides to change the length, Delete removes it, settings in the Inspector); right-click for its kind and sound");
    }
    if let (true, Some((cid, at_start))) = (lane_hover && ui.inp.pressed[1] && ed.drag.is_none() && !level_rclick && !area_rclick && !title_rclick, tr_hit) {
        ed.tr_menu = Some((mx, my, cid, at_start));
    } else if lane_hover && ui.inp.pressed[1] && ed.drag.is_none() && !level_rclick && !area_rclick && !title_rclick {
        if let Some((cid, _)) = hit(ed, mx, my) {
            if !ed.selected.contains(&cid) {
                ed.selected = ed.group_of(cid);
            }
            ed.clip_menu = Some((mx, my, cid, x2t(mx).max(0.0)));
            ed.clip_sub = None;
        } else if let Some(tr) = track_at(my) {
            ed.lane_menu = Some((mx, my, tr, x2t(mx).max(0.0)));
        }
    }
    match ed.tool {
        Tool::Area | Tool::Suggest | Tool::Highlight | Tool::Shot => {
            // Drag across the timeline to mark an area, highlight, or shot (snaps like clips do);
            // Cut area with Ctrl held suggests a cut instead.
            // Area tool: drag also marquee-selects social + normal keyframes in the span
            // (keys win over creating an area); Alt+click a diamond still removes that key.
            let suggest = ed.tool == Tool::Suggest || (ed.tool == Tool::Area && (mods.ctrl || ed.tool_alt));
            use super::editor::areas::MarkKind;
            if lane_hover || held {
                ui.st.cursor = Cursor::ResizeH;
            }
            let snapped = |ed: &Editor, x: i32| if mods.shift { x2t(x).max(0.0) } else { snap_time(ed, x2t(x).max(0.0), pxps, ed.view.snap_px * s as f64) };
            if pressed && ed.tool == Tool::Area {
                // Alt+click a keyframe diamond: remove that one (same as Keyframe tool).
                let fold = track_at(my).and_then(|t| folds.get(t).cloned()).unwrap_or_default();
                let t = fold.play(x2t(mx).max(0.0));
                let hit = track_at(my).and_then(|tr| ed.clips.iter().position(|c| c.track == tr && t >= c.start && t < c.end()));
                if let Some(ci) = hit {
                    let c = ed.clips[ci].clone();
                    let near_s = c.social_keys.iter().position(|k| (t2x(fold.edit(c.t_at(k.src))) - mx).abs() <= 5 * s);
                    let near = c.keys.iter().position(|k| (t2x(fold.edit(c.t_at(k.src))) - mx).abs() <= 5 * s);
                    if mods.alt {
                        if let Some(i) = near_s {
                            if ed.remove_key_at(c.id, true, c.social_keys[i].src) {
                                out.push(Action::Notify("Social (blue) keyframe removed".into()));
                            }
                            // Don't start a drag after Alt-remove.
                        } else if let Some(i) = near {
                            if ed.remove_key_at(c.id, false, c.keys[i].src) {
                                out.push(Action::Notify("Keyframe removed".into()));
                            }
                        } else {
                            ed.area_new = Some(snapped(ed, mx));
                        }
                    } else {
                        ed.area_new = Some(snapped(ed, mx));
                    }
                } else {
                    ed.area_new = Some(snapped(ed, mx));
                }
            } else if pressed {
                ed.area_new = Some(snapped(ed, mx));
            }
            if let Some(t0) = ed.area_new {
                let t1 = snapped(ed, mx);
                let (a, b) = (t0.min(t1), t0.max(t1));
                let col = match ed.tool {
                    _ if suggest => th.mark_suggest,
                    Tool::Area => th.mark_area,
                    Tool::Highlight => th.mark_highlight,
                    Tool::Shot => th.keyframe_social,
                    _ => th.mark_suggest,
                };
                ui.c.push_clip(lanes);
                ui.c.fill_rect(Rect::new(t2x(a), lanes.y, (t2x(b) - t2x(a)).max(1), lanes.h), with_alpha(col, 50));
                ui.c.vline(t2x(a), lanes.y, lanes.bottom(), s.max(1), col);
                ui.c.vline(t2x(b), lanes.y, lanes.bottom(), s.max(1), col);
                let label = format!("{:.2} s", b - a);
                let lw = ui.measure(&label) + 10 * s;
                let lr = Rect::new(t2x(b) + 4 * s, (my - 10 * s).max(lanes.y), lw, ui.m.text_h() + 6 * s);
                ui.c.fill_round_rect(lr, 3 * s, with_alpha(0, 180));
                ui.text_center(lr, &label, th.clip_ink);
                ui.c.pop_clip();
                if !ui.inp.down[0] && ed.tool == Tool::Highlight {
                    ed.area_new = None;
                    let msg = if b - a >= 0.2 && ed.add_highlight(a, b).is_some() {
                        format!("Highlighted {:.1} s (in the Media Library under Highlights)", b - a)
                    } else {
                        "Drag across the timeline to highlight a stretch (at least 0.2 s)".to_string()
                    };
                    out.push(Action::Notify(msg));
                    tool_used(ed, mods.alt);
                } else if !ui.inp.down[0] && ed.tool == Tool::Shot {
                    ed.area_new = None;
                    let msg = if b - a >= 0.2 && ed.add_shot(a, b).is_some() {
                        format!("Social {:.1} s — Vertical / Zoom tracking writes blue keys; export this Social to use them", b - a)
                    } else {
                        "Drag across the timeline to mark a Social (at least 0.2 s)".to_string()
                    };
                    out.push(Action::Notify(msg));
                    tool_used(ed, mods.alt);
                } else if !ui.inp.down[0] && ed.tool == Tool::Area && !suggest {
                    ed.area_new = None;
                    let keys = ed.keys_in_span(a, b);
                    if !keys.is_empty() {
                        ed.select_keys(keys.clone(), mods.ctrl);
                        ed.selected.clear();
                        out.push(Action::Notify(format!(
                            "Selected {} keyframe(s) (Delete removes them; Alt+click removes one)",
                            ed.key_sel.len()
                        )));
                    } else {
                        let msg = match ed.add_area(a, b, MarkKind::Cut, "", true) {
                            Some(_) => {
                                "Area flagged to cut: left out when playing; click its strip to keep it, Finish cuts it".to_string()
                            }
                            None => "Drag across the timeline to mark an area or select keyframes (at least 0.2 s)".to_string(),
                        };
                        if !mods.ctrl {
                            ed.key_sel.clear();
                        }
                        out.push(Action::Notify(msg));
                    }
                    tool_used(ed, mods.alt);
                } else if !ui.inp.down[0] {
                    ed.area_new = None;
                    let (kind, closed) = if !suggest { (MarkKind::Cut, true) } else { (MarkKind::Review, false) };
                    let added = ed.add_area(a, b, kind, "", closed);
                    if added.is_some() {
                    }
                    let msg = match added {
                        Some(_) if closed => "Area flagged to cut: left out when playing; click its strip to keep it, Finish cuts it".to_string(),
                        Some(_) => "Suggested cut added (open: nothing is cut until its flag is closed)".to_string(),
                        None => "Drag across the timeline to mark an area (at least 0.2 s)".to_string(),
                    };
                    out.push(Action::Notify(msg));
                    tool_used(ed, mods.alt);
                }
            }
        }
        Tool::Duck => {
            // Drag across an audio track: duck it there; a click: a level point.
            if lane_hover || held {
                ui.st.cursor = Cursor::ResizeH;
            }
            let at = |ed: &Editor, x: i32| if mods.shift { x2t(x).max(0.0) } else { snap_time(ed, x2t(x).max(0.0), pxps, ed.view.snap_px * s as f64) };
            if pressed {
                match track_at(my).filter(|t| ed.tracks[*t].kind == TrackKind::Audio) {
                    Some(t) => {
                        ed.area_new = Some(at(ed, mx));
                        ed.duck_track = Some(t);
                    }
                    None => out.push(Action::Notify("The Volume zone tool works on audio channels: drag across one".into())),
                }
            }
            if let (Some(t0), Some(tr)) = (ed.area_new, ed.duck_track) {
                let t1 = at(ed, mx);
                let (a, b) = (t0.min(t1), t0.max(t1));
                if let Some((lr, _)) = geo.row(tr) {
                    let col = th.keyframe;
                    ui.c.push_clip(lanes);
                    ui.c.fill_rect(Rect::new(t2x(a), lr.y, (t2x(b) - t2x(a)).max(1), lr.h), with_alpha(col, 45));
                    ui.c.vline(t2x(a), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.vline(t2x(b), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.pop_clip();
                }
                if !ui.inp.down[0] {
                    ed.area_new = None;
                    ed.duck_track = None;
                    if b - a >= 0.1 {
                        let db = ed.zone_db;
                        ed.add_duck(tr, a, b, db);
                        out.push(Action::Notify(format!("Volume zone over {:.1} s at {db:+} dB: drag the middle up or down for its level (up to +12 dB), the top handles for its length; hold Ctrl for the fades", b - a)));
                    } else {
                        let now = ed.level_at(tr, a);
                        ed.add_level_point(tr, a, now, "Add level point");
                        out.push(Action::Notify("Level point added: drag it up / down to change the level from here".into()));
                    }
                    tool_used(ed, mods.alt);
                }
            }
        }
        Tool::Marker => {
            // Click the timeline: a marker there; Shift+click (or the Chapter
            // variant in hand): a chapter, named as it lands.
            let chapter = mods.shift || ed.tool_alt;
            if lane_hover {
                let t = snap_time(ed, ed.snap_frame(x2t(mx).max(0.0)), pxps, 6.0 * s as f64);
                let xx = t2x(t);
                ui.c.push_clip(lanes);
                ui.c.vline(xx, lanes.y, lanes.bottom(), s.max(1), if chapter { th.mark_area } else { th.accent });
                ui.c.pop_clip();
                if pressed {
                    if !chapter {
                        let added = ed.toggle_marker(t);
                        out.push(Action::Notify(format!("Marker {} at {}", if added { "added" } else { "removed" }, ed.timecode(t))));
                    } else if let Some(i) = ed.add_chapter(t) {
                        let x = xx.clamp(lanes.x, (lanes.right() - 220 * s).max(lanes.x));
                        ed.name_marker(i, x, my + 6 * s);
                        out.push(Action::Notify(format!("Chapter at {}: type its name, Enter to keep it", ed.timecode(t))));
                    }
                    tool_used(ed, mods.alt);
                }
            }
        }
        Tool::Razor => {
            if lane_hover {
                let t = snap_time(ed, ed.snap_frame(x2t(mx)), pxps, if mods.shift { 0.0 } else { 6.0 * s as f64 });
                if let Some((cid, _)) = hit(ed, mx, my) {
                    let xx = t2x(t);
                    // Show the cut line across the whole linked group.
                    ui.c.push_clip(lanes);
                    for g in ed.group_of(cid) {
                        if let Some(c) = ed.clip(g) {
                            if let Some((lr, _)) = geo.row(c.track) {
                                ui.c.vline(xx, lr.y + 2 * s, lr.bottom() - 2 * s, s.max(1), th.clip_ink);
                            }
                        }
                    }
                    ui.c.pop_clip();
                    if pressed && ed.razor_at(cid, t) {
                        out.push(Action::Notify(format!("Split at {}", ed.timecode(t))));
                        tool_used(ed, mods.alt);
                    }
                }
            }
        }
        Tool::Speed => {
            // Drag across a clip: a speed ramp there; a click: one around it, or a point on its ramp.
            let fold = ed.speed_clip.and_then(|id| ed.clip(id)).map(|c| c.track).filter(|_| ed.area_new.is_some()).or_else(|| track_at(my)).and_then(|t| folds.get(t).cloned()).unwrap_or_default();
            let (raw_t2x, raw_x2t) = (&t2x, &x2t);
            let t2x = |t: f64| raw_t2x(fold.edit(t));
            let x2t = |x: i32| fold.play(raw_x2t(x));
            let under = |ed: &Editor, t: f64| -> Option<u64> {
                let tr = track_at(my)?;
                ed.clips.iter().find(|c| c.track == tr && t >= c.start && t < c.end() && c.speed > 0.0).map(|c| c.id)
            };
            if pressed && ed.ramp_drag.is_none() {
                let t = x2t(mx).max(0.0);
                if let Some(id) = under(ed, t) {
                    ed.area_new = Some(t);
                    ed.speed_clip = Some(id);
                }
            }
            if let (Some(t0), Some(id)) = (ed.area_new, ed.speed_clip) {
                let t1 = x2t(mx).max(0.0);
                let (a, b) = (t0.min(t1), t0.max(t1));
                if let Some((lr, _)) = ed.clip(id).and_then(|c| geo.row(c.track)) {
                    let col = th.zone_speed;
                    ui.c.push_clip(lanes);
                    ui.c.fill_rect(Rect::new(t2x(a), lr.y, (t2x(b) - t2x(a)).max(1), lr.h), with_alpha(col, 45));
                    ui.c.vline(t2x(a), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.vline(t2x(b), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.pop_clip();
                }
                if !ui.inp.down[0] {
                    ed.area_new = None;
                    ed.speed_clip = None;
                    let has = ed.clip(id).is_some_and(|c| c.has_ramp());
                    let msg = if has {
                        ed.ramp_add_point(id, t0)
                    } else if b - a >= 0.2 {
                        ed.add_speed_zone_span(id, a, b)
                    } else {
                        ed.add_speed_zone(id, t0)
                    };
                    out.push(Action::Notify(msg));
                    tool_used(ed, mods.alt);
                }
            }
        }
        Tool::Keyframe => {
            // Click a clip: orange (normal) key; diamond: go there (Alt: remove).
            // Blue social diamonds: go there / Alt removes from the social lane only.
            if pressed {
                let fold = track_at(my).and_then(|t| folds.get(t).cloned()).unwrap_or_default();
                let t = fold.play(x2t(mx).max(0.0));
                let hit = track_at(my).and_then(|tr| ed.clips.iter().position(|c| c.track == tr && t >= c.start && t < c.end()));
                if let Some(ci) = hit {
                    let c = ed.clips[ci].clone();
                    let near_s = c.social_keys.iter().position(|k| (t2x(fold.edit(c.t_at(k.src))) - mx).abs() <= 5 * s);
                    let near = c.keys.iter().position(|k| (t2x(fold.edit(c.t_at(k.src))) - mx).abs() <= 5 * s);
                    let half = 0.5 / ed.fps.max(1.0);
                    if let Some(i) = near_s {
                        if mods.alt {
                            ed.record_edit("Remove social keyframe");
                            ed.clips[ci].social_keys.remove(i);
                            out.push(Action::Notify("Social (blue) keyframe removed".into()));
                        } else {
                            ed.program.position = c.t_at(c.social_keys[i].src);
                        }
                    } else {
                        match near {
                            Some(i) if mods.alt => {
                                ed.record_edit("Remove keyframe");
                                let now = c.t_at(c.keys[i].src);
                                let (nx, nf) = (super::compose::keyed(&c, now), super::compose::keyed_fx(&c, now));
                                let cl = &mut ed.clips[ci];
                                cl.keys.remove(i);
                                if cl.keys.is_empty() {
                                    cl.xf = nx;
                                    cl.vfx = nf;
                                }
                                out.push(Action::Notify("Keyframe removed".into()));
                            }
                            Some(i) => ed.program.position = c.t_at(c.keys[i].src),
                            None => {
                                let t = ed.snap_frame(t).clamp(c.start, c.end());
                                ed.record_edit("Add keyframe");
                                let (nx, nf) = (super::compose::keyed(&c, t), super::compose::keyed_fx(&c, t));
                                super::compose::set_key(&mut ed.clips[ci], t, &nx, &nf, half);
                                ed.program.position = t;
                                out.push(Action::Notify("Keyframe added: change the picture here (Crop tool on the preview, or the Inspector); it eases to the next keyframe".into()));
                                tool_used(ed, mods.alt);
                            }
                        }
                    }
                }
            }
        }
        Tool::Select | Tool::Ripple | Tool::Slip | Tool::Crop => {
            if pressed {
                if let Some((a, b)) = gap_hot {
                    if ed.close_gap(a, b) {
                        out.push(Action::Notify("Gap closed".into()));
                    }
                } else {
                    match hit(ed, mx, my) {
                        Some((cid, edge)) => {
                            let group = ed.whole_groups(&[cid]);
                            if mods.ctrl && edge.is_none() && !mods.alt {
                                // Ctrl+click adds / removes the clip's group.
                                if ed.selected.contains(&cid) {
                                    ed.selected.retain(|x| !group.contains(x));
                                } else {
                                    ed.selected.extend(group.iter().copied());
                                }
                            } else if !ed.selected.contains(&cid) {
                                ed.selected = group.clone();
                            }
                            ed.key_sel.clear();
                            let c = ed.clip(cid).cloned().unwrap();
                            let start_track = track_at(my);
                            // Ripple tool: wherever the clip is pressed, its end ripples
                            // (no jumping to the nearer edge); Alt picks the edge.
                            let edge = if ed.tool == Tool::Ripple && !mods.alt { Some(Edge::Right) } else { edge };
                            let kind = match edge {
                                Some(e) => {
                                    let at = if e == Edge::Left { c.start } else { c.end() };
                                    let orig = ed.mates(c.link, e, at);
                                    let roll = ed.touching(&c, e == Edge::Left).cloned().filter(|_| mods.ctrl);
                                    match roll {
                                        // Ctrl on a cut between touching clips: roll it.
                                        Some(n) => {
                                            let (left, right) = if e == Edge::Left {
                                                (ed.mates(n.link, Edge::Right, n.end()), orig.clone())
                                            } else {
                                                (orig.clone(), ed.mates(n.link, Edge::Left, n.start))
                                            };
                                            Some((DragKind::Roll { left, right }, Vec::new()))
                                        }
                                        None if mods.alt || ed.tool == Tool::Ripple => Some((DragKind::Ripple(e), orig)),
                                        None => Some((DragKind::Trim(e), orig)),
                                    }
                                }
                                None => {
                                    let mine: Vec<Clip> = ed.clips.iter().filter(|o| o.link == c.link).cloned().collect();
                                    if mods.alt && mods.ctrl {
                                        // Ctrl+Alt: slide between the neighbours.
                                        let left: Vec<Clip> = mine.iter().filter_map(|m| ed.touching(m, true).cloned()).collect();
                                        let right: Vec<Clip> = mine.iter().filter_map(|m| ed.touching(m, false).cloned()).collect();
                                        Some((DragKind::Slide { left, right }, mine))
                                    } else if mods.alt || ed.tool == Tool::Slip {
                                        Some((DragKind::Slip, mine))
                                    } else if ed.selected.contains(&cid) {
                                        let sel: Vec<Clip> = ed.clips.iter().filter(|o| ed.selected.contains(&o.id)).cloned().collect();
                                        Some((DragKind::Move { kind: c.kind }, sel))
                                    } else {
                                        None
                                    }
                                }
                            };
                            if let Some((k, orig)) = kind {
                                ed.begin_drag(k, orig, (mx, my), start_track, 0);
                            }
                        }
                        None => {
                            // Empty space: selection box (Ctrl keeps the selection).
                            let base = if mods.ctrl { ed.selected.clone() } else { Vec::new() };
                            ed.selected = base.clone();
                            ed.begin_drag(DragKind::Box { base }, Vec::new(), (mx, my), None, 0);
                        }
                    }
                }
            }
            if mid_pressed {
                // Middle button: move the clip's whole chain.
                if let Some((cid, _)) = hit(ed, mx, my) {
                    let chain = ed.chain_of(cid);
                    let kind = ed.clip(cid).map(|c| c.kind).unwrap_or(TrackKind::Video);
                    let orig: Vec<Clip> = ed.clips.iter().filter(|o| chain.contains(&o.id)).cloned().collect();
                    ed.selected = chain;
                    ed.begin_drag(DragKind::Move { kind }, orig, (mx, my), track_at(my), 2);
                }
            }
            if lane_hover && ed.drag.is_none() && gap_hot.is_none() {
                match hit(ed, mx, my) {
                    Some((_, Some(_))) => ui.st.cursor = Cursor::ResizeH,
                    Some((_, None)) => ui.st.cursor = Cursor::Hand,
                    None => {}
                }
            }
        }
    }

    // ---- drag in progress
    if let Some(d) = ed.drag.clone() {
        if ui.inp.down[d.button] {
            match &d.kind {
                DragKind::Box { base } => {
                    let (x0, y0) = d.start;
                    let br = Rect::new(x0.min(mx), y0.min(my), (x0 - mx).abs().max(1), (y0 - my).abs().max(1));
                    let mut sel = base.clone();
                    for c in &ed.clips {
                        let Some((lr, sec)) = geo.row(c.track) else { continue };
                        let lr = lr.intersect(&sec);
                        let f = &folds[c.track];
                        let (xa, xb) = (t2x(f.edit(c.start)), t2x(f.edit_end(c.end())));
                        let cr = Rect::new(xa, lr.y, (xb - xa).max(1), lr.h);
                        if cr.intersect(&br).w > 0 && cr.intersect(&br).h > 0 && !sel.contains(&c.id) {
                            sel.push(c.id);
                        }
                    }
                    ed.selected = ed.whole_groups(&sel);
                    ui.c.push_clip(lanes);
                    ui.c.fill_rect(br, with_alpha(th.accent, 40));
                    ui.c.stroke_rect(br, 1, th.accent_hover);
                    ui.c.pop_clip();
                }
                kind => {
                    let started = d.moved || (mx - d.start.0).abs() >= 3 || (my - d.start.1).abs() >= 3;
                    if started {
                        // (On a free-running track: in its clips' own time.)
                        let fold = d.start_track.and_then(|t| folds.get(t).cloned()).unwrap_or_default();
                        let dt = fold.play(x2t(mx)) - fold.play(x2t(d.start.0));
                        // (The row under the pointer as the timeline was at the press:
                        // a video track the move's placement added shows rows below
                        // it one further down; that track itself stands for Titles,
                        // which is what made it.)
                        let row = track_at(my).map(|b| match d.added_at {
                            Some(at) if b == at => d.titles_at().unwrap_or(b),
                            Some(at) if b > at => b - 1,
                            _ => b,
                        });
                        let dtrack = match (d.start_track, row) {
                            (Some(a), Some(b)) if d.kind_at(a).is_some() && d.kind_at(a) == d.kind_at(b) => b as i64 - a as i64,
                            _ => 0,
                        };
                        // Moving places like dropping a file: Ctrl onto free / new
                        // tracks, Alt cuts at the drop point (Shift: no snapping).
                        if matches!(kind, DragKind::Move { .. }) {
                            ed.place = super::editor::Place { new_track: mods.ctrl, split_insert: mods.alt };
                        }
                        let moved = ed.update_drag(dt, if matches!(kind, DragKind::Move { .. }) { dtrack } else { 0 }, snap_tol);
                        let tip = match kind {
                            DragKind::Move { .. } => format!("move {:+.2}s", moved),
                            DragKind::Slip => format!("slip {:+.2}s", moved),
                            _ => format!("{:+.2}s", moved),
                        };
                        ui.text(mx + 12 * s, my - 14 * s, &tip, th.text);
                    }
                    ui.st.cursor = match kind {
                        DragKind::Move { .. } => Cursor::Move,
                        _ => Cursor::ResizeH,
                    };
                }
            }
        } else {
            if ui.st.active == lanes_id {
                ui.st.active = 0;
            }
            let slipping = matches!(ed.tool, Tool::Ripple | Tool::Slip);
            match ed.end_drag() {
                Some(label) => {
                    out.push(Action::Notify(label));
                    if slipping {
                        tool_used(ed, mods.alt);
                    }
                }
                None => {
                    // A plain click on empty space just deselects (done at the press).
                }
            }
        }
    }

    // ---- a jump asked for elsewhere (a caption picked in the Transcript): show it
    if let Some(t) = ed.reveal.take() {
        let t = warp.d(t);
        if t < scroll || t > scroll + visible * 0.95 {
            ed.scroll = (t - visible * 0.3).clamp(0.0, max_scroll.max(0.0));
        }
    }

    // ---- follow the playhead while playing
    if ed.follow && ed.program.playing && ed.drag.is_none() {
        let pos = warp.d(ed.program.position);
        if pos > scroll + visible * 0.95 || pos < scroll {
            ed.scroll = (pos - visible * 0.05).clamp(0.0, max_scroll.max(pos));
        }
    }

    // ---- playhead
    let px = t2x(ed.program.position);
    if px >= lanes.x && px < lanes.right() {
        ui.c.push_clip(lanes_all);
        playhead(ui, px, ruler, lanes.bottom());
        ui.c.pop_clip();
    }
    // A chapter added from the keys: its name box under the ruler, at the playhead.
    if let Some(i) = ed.name_at_playhead.take() {
        let x = px.clamp(lanes.x, (lanes.right() - 220 * s).max(lanes.x));
        ed.name_marker(i, x, ruler.bottom() + 2 * s);
    }

    // ---- a tool's key held while playing: what it marks, growing with the playhead
    if let Some(h) = ed.hold.as_ref().filter(|h| h.ready()) {
        let (a, b) = h.span();
        let col = match h.tool {
            Tool::Highlight => th.mark_highlight,
            Tool::Shot => th.keyframe_social,
            _ => th.mark_suggest,
        };
        ui.c.push_clip(lanes);
        ui.c.fill_rect(Rect::new(t2x(a), lanes.y, (t2x(b) - t2x(a)).max(1), lanes.h), with_alpha(col, 50));
        ui.c.vline(t2x(a), lanes.y, lanes.bottom(), s.max(1), col);
        let label = format!("{:.1} s - let go to end it", b - a);
        let lw = ui.measure(&label) + 10 * s;
        let lr = Rect::new((t2x(b) + 4 * s).min(lanes.right() - lw), lanes.y + 4 * s, lw, ui.m.text_h() + 6 * s);
        ui.c.fill_round_rect(lr, 3 * s, with_alpha(0, 180));
        ui.text_center(lr, &label, CLIP_TEXT);
        ui.c.pop_clip();
    }

    // ---- where the drag would land, over the clips and their handles
    if let Some((land, target)) = &landing {
        draw_landing(ui, ed, &geo, lanes, &t2x, land, *target);
    }

    // ---- the chosen tool on the pointer, over the lanes and the bars above
    // them (last, so every tool shows; Select keeps the usual cursors, and the
    // channel-height edge its own).
    if let Some(c) = super::panels::hand_cursor(ed.tool, ed.tool_alt) {
        if ui.hover(lanes_all) && !ui.blocked && ui.st.cursor != Cursor::ResizeV {
            ui.st.cursor = c;
        }
    }

    // ---- the Show menu, over everything (what's under it leaves the pointer alone)
    if show_open {
        ui.cover_begin(show_zone);
        ui.popup_box(pop);
        let mut y = pop.y + 5 * s;
        for (label, tip, k) in show_rows {
            let cr = Rect::new(pop.x + 10 * s, y, pop.w - 20 * s, rh);
            let mut on = match k {
                0 => ed.cap_timeline,
                1 => ed.area_timeline,
                2 => ed.hl_timeline,
                3 => ed.shot_timeline,
                4 => ed.follow,
                _ => ed.program.looping,
            };
            let key = match k {
                4 => ed.key_hint(Cmd::ToggleFollow),
                5 => ed.key_hint(Cmd::Loop),
                _ => String::new(),
            };
            ui.tip_named(cr, label, &key, tip);
            if ui.checkbox(id_n("tl-show-row", k as usize), cr, label, &mut on) {
                match k {
                    0 => ed.cap_timeline = on,
                    1 => ed.area_timeline = on,
                    2 => ed.hl_timeline = on,
                    3 => ed.shot_timeline = on,
                    4 => ed.follow = on,
                    _ => out.push(Action::ToggleLoop),
                }
            }
            y += rh;
        }
        ui.cover_end();
    }
}

/// A zoom button choice (the zoom corner of a timeline).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Zoom {
    Out,
    In,
    Fit,
}

/// Where a zoom corner's - / + / Fit buttons sit, and the whole area they and
/// the magnifier cover when open.
fn zoom_pop(ui: &Ui, corner: Rect) -> (Rect, Rect) {
    let s = ui.s();
    let bw = 26 * s;
    let fit_w = ui.measure("Fit") + 14 * s;
    let pw = 2 * bw + fit_w + 16 * s;
    let pop = Rect::new(corner.x - pw - 4 * s, corner.bottom() - bw - 8 * s, pw, bw + 8 * s);
    let zone = Rect::new(pop.x - 4 * s, pop.y - 4 * s, corner.right() - pop.x + 8 * s, corner.bottom() - pop.y + 8 * s);
    (pop, zone)
}

/// The area a zoom corner covers now (from last frame's state): the lanes
/// under it leave the pointer alone.
pub(crate) fn zoom_zone(ui: &Ui, corner: Rect, pinned: bool, open: bool) -> Rect {
    if pinned || open {
        zoom_pop(ui, corner).1
    } else {
        corner
    }
}

/// The zoom corner of a timeline (the editor's and the Title designer's): a
/// magnifier in `corner`; pointing at the magnifier itself shows - / + / Fit
/// beside it, which stay while the pointer moves onto them; a click keeps them
/// (`pinned`). `open` remembers whether they show. Returns the button pressed
/// and the area covered now (the lanes leave the pointer there alone).
pub(crate) fn zoom_corner(ui: &mut Ui, key: &str, corner: Rect, pinned: &mut bool, open_state: &mut bool) -> (Option<Zoom>, Rect) {
    let th = ui.th;
    let s = ui.s();
    let (mx, my) = (ui.inp.mx, ui.inp.my);
    let cb = ui.behave(id(&format!("{key}-corner")), corner);
    ui.tip_hot(corner, "Zoom: point at the magnifier for - / + / Fit, click it to keep them open. Ctrl+wheel zooms at the pointer.");
    if cb.clicked {
        *pinned = !*pinned;
    }
    let bw = 26 * s;
    let fit_w = ui.measure("Fit") + 14 * s;
    let (pop, open_zone) = zoom_pop(ui, corner);
    let stay = *open_state && open_zone.contains(mx, my) && ui.inp.inside;
    let open = *pinned || cb.hovered || stay;
    *open_state = open;
    let zone = if open { open_zone } else { corner };
    ui.c.fill_round_rect(corner, 4 * s, if open { th.button_hover } else { th.button });
    ui.outline(corner, 4 * s, open);
    ui.icon(corner.shrink(4 * s), Icon::Zoom, th.text);
    let mut out = None;
    if open {
        ui.popup_box(pop);
        let mut x = pop.x + 4 * s;
        let y = pop.y + 4 * s;
        if ui.button(id(&format!("{key}-out")), Rect::new(x, y, bw, bw), "-") {
            out = Some(Zoom::Out);
        }
        x += bw + 4 * s;
        if ui.button(id(&format!("{key}-in")), Rect::new(x, y, bw, bw), "+") {
            out = Some(Zoom::In);
        }
        x += bw + 4 * s;
        if ui.button(id(&format!("{key}-fit")), Rect::new(x, y, fit_w, bw), "Fit") {
            out = Some(Zoom::Fit);
        }
    }
    (out, zone)
}

/// The time bar over a timeline's lanes, the same on the editor's timeline and
/// in the Title designer: a band set off from the lanes, tall ticks with the
/// time at each step and short ones between, and the green-to-orange line
/// along its foot. `t2x` places a time; `label` writes it.
pub(crate) fn time_ruler(ui: &mut Ui, ruler: Rect, scroll: f64, pxps: f64, visible: f64, t2x: &dyn Fn(f64) -> i32, label: &dyn Fn(f64) -> String) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_rect(ruler, crate::gfx::mix(th.panel_header, th.accent, 20));
    ui.c.push_clip(ruler);
    let major = ruler_step(pxps, 90.0 * s as f64);
    let minor = if major >= 1.0 { major / 5.0 } else { major / 2.0 };
    let line = (s * 3 / 2).max(2);
    let foot = ruler.bottom() - line;
    let mut t = (scroll / minor).floor() * minor;
    // (Where time is squeezed on screen, a label that would run into the last one is left out.)
    let mut free_x = i32::MIN;
    while t <= scroll + visible + minor {
        let xx = t2x(t);
        let is_major = ((t / major).round() * major - t).abs() < minor * 0.01;
        if is_major {
            ui.c.vline(xx, ruler.y + ruler.h * 2 / 5, foot, s.max(1), th.text_dim);
            let text = label(t);
            if xx >= free_x {
                ui.text(xx + 4 * s, ruler.y + 3 * s, &text, th.text);
                free_x = xx + 4 * s + ui.measure(&text) + 6 * s;
            }
        } else {
            ui.c.vline(xx, foot - ruler.h / 4, foot, 1, th.text_faint);
        }
        t += minor;
    }
    ui.c.hline_fade(ruler.x, ruler.right(), foot, line, th.accent, th.orange, 255);
    ui.c.pop_clip();
}

/// The playhead on a timeline: its head on the time bar and its line down to `bottom`.
pub(crate) fn playhead(ui: &mut Ui, px: i32, ruler: Rect, bottom: i32) {
    let th = ui.th;
    let s = ui.s();
    ui.c.vline(px, ruler.y + ruler.h / 2, bottom, s.max(1), th.playhead);
    let hw = 6 * s;
    let ry = ruler.y + ruler.h / 2;
    ui.c.fill_triangle([(px - hw, ry - hw), (px + hw + s, ry - hw), (px + s / 2, ry + 2 * s)], th.playhead);
}

/// Text on clips: clips keep their deep colours in every theme, so their
/// names stay light.
const CLIP_TEXT: u32 = rgb(0xf2, 0xf5, 0xf2);

/// The volume line of an audio clip (Select tool): its gain from -30 to +12
/// dB, bottom to top (0 dB about two thirds up). Drag it up or down to change
/// the clip's level (one undo step, half-dB steps, a catch at 0 dB);
/// double-click puts it back to 0 dB.
/// `cr` without the stretches `gaps` (left to right).
fn pieces_of(cr: Rect, gaps: &[(i32, i32)]) -> Vec<Rect> {
    let mut out = Vec::with_capacity(gaps.len() + 1);
    let mut x = cr.x;
    for &(a, b) in gaps {
        out.push(Rect::new(x, cr.y, (a - x).max(0), cr.h));
        x = b;
    }
    out.push(Rect::new(x, cr.y, (cr.right() - x).max(0), cr.h));
    out.retain(|r| r.w > 0);
    out
}

/// A clip torn over the closed area at [xa, xb): ragged edges reaching into
/// the area from both sides, in the clip's colour.
fn draw_tear(ui: &mut Ui, cr: Rect, xa: i32, xb: i32, c: &Clip, color: u32, enabled: bool) {
    // How far each tooth reaches (in tenths of the longest), one row of them per side.
    const TEETH: [[i32; 7]; 2] = [[10, 5, 8, 4, 9, 6, 7], [6, 9, 4, 10, 5, 8, 7]];
    let s = ui.s();
    let reach = (13 * s).min((xb - xa) / 3);
    if reach < 2 || xb < ui.c.clip().x || xa > ui.c.clip().right() {
        return;
    }
    let body = with_alpha(crate::gfx::mix(color, rgb(0, 0, 0), if c.kind == TrackKind::Audio { 150 } else { 90 }), if enabled { 235 } else { 110 });
    let edge = with_alpha(ui.th.clip_ink, if enabled { 220 } else { 110 });
    let half = (4 * s).max(2);
    for (side, teeth) in TEETH.iter().enumerate() {
        let mut prev = None;
        for y in cr.y..cr.bottom() {
            // Out over half a tooth's height, back over the other.
            let k = y - cr.y;
            let up = k % (2 * half);
            let up = if up < half { up } else { 2 * half - up };
            let d = reach * teeth[(k / (2 * half)) as usize % teeth.len()] * up / (10 * half);
            let p = prev.unwrap_or(d);
            let (lo, hi) = (d.min(p), d.max(p) + s.max(1));
            if side == 0 {
                ui.c.fill_rect(Rect::new(xa, y, d, 1), body);
                ui.c.fill_rect(Rect::new(xa + lo, y, hi - lo, 1), edge);
            } else {
                ui.c.fill_rect(Rect::new(xb - d, y, d, 1), body);
                ui.c.fill_rect(Rect::new(xb - hi, y, hi - lo, 1), edge);
            }
            prev = Some(d);
        }
    }
}

/// `names`: where the clip's name tabs are drawn; the line never crosses them.
#[allow(clippy::too_many_arguments)]
fn clip_volume(ui: &mut Ui, ed: &mut Editor, ci: usize, cr: Rect, area: Rect, gaps: &[(i32, i32)], names: &[Rect]) {
    const LO: f32 = -30.0;
    const HI: f32 = 12.0;
    let s = ui.s();
    let c = ed.clips[ci].clone();
    if c.kind != TrackKind::Audio || ed.tool != Tool::Select || cr.h < 16 * s || cr.w < 10 * s || ed.is_locked(&c) {
        return;
    }
    // The line moves below the clip's name. A low track has no room for that:
    // there the line goes round the name (not through it).
    let below = names.iter().map(|n| n.bottom() + s).max().unwrap_or(cr.y + 3 * s);
    let roomy = cr.bottom() - 3 * s - below >= 10 * s;
    let label_band = if roomy { below - cr.y } else { 3 * s };
    let (top, span) = (cr.y + label_band, (cr.h - label_band - 3 * s).max(1));
    let y_of = |db: f32| top + span - (((db.clamp(LO, HI) - LO) / (HI - LO)) * span as f32).round() as i32;
    let db_of = |y: i32| LO + (top + span - y).clamp(0, span) as f32 / span as f32 * (HI - LO);
    let ly = y_of(c.afx.gain_db);
    let wid = id_n("clip-vol", c.id as usize);
    let grab = Rect::new(cr.x, ly - 3 * s, cr.w, 7 * s).intersect(&area);
    let pressed = ui.inp.pressed[0];
    let b = ui.behave(wid, grab);
    let active = ui.st.active == wid;
    if b.hovered && pressed {
        ed.record_edit("Clip volume");
        // Double-click: back to 0 dB.
        let now = std::time::Instant::now();
        let again = ed.vol_click.is_some_and(|(id, t)| id == c.id && now.duration_since(t).as_millis() < 400);
        ed.vol_click = Some((c.id, now));
        if again {
            ed.clips[ci].afx.gain_db = 0.0;
        }
    } else if active && b.held && ui.inp.my != ly {
        let mut db = (db_of(ui.inp.my) * 2.0).round() / 2.0;
        if db.abs() < 0.75 {
            db = 0.0;
        }
        ed.clips[ci].afx.gain_db = db;
    }
    let hot = b.hovered || active;
    if hot {
        ui.st.cursor = Cursor::ResizeV;
    }
    let ly = y_of(ed.clips[ci].afx.gain_db);
    let col = with_alpha(CLIP_TEXT, if hot { 240 } else { 150 });
    let mut around: Vec<(i32, i32)> = gaps.to_vec();
    around.extend(names.iter().filter(|n| ly + s >= n.y && ly - s < n.bottom()).map(|n| (n.x - s, n.right() + s)));
    around.sort_unstable();
    // (Only over the lanes: a clip that starts out of view keeps its line off the track names.)
    ui.c.push_clip(area);
    for p in pieces_of(cr, &around) {
        ui.c.fill_rect(Rect::new(p.x, ly - if hot { s } else { 0 }, p.w, if hot { 2 * s } else { s }), col);
    }
    ui.c.pop_clip();
    if hot {
        let g = ed.clips[ci].afx.gain_db;
        let label = if g == 0.0 { "0 dB".to_string() } else { format!("{g:+.1} dB") };
        let x0 = cr.x.max(area.x) + 2 * s;
        let tx = ui.inp.mx.clamp(x0, (cr.right().min(area.right()) - ui.measure(&label) - 4 * s).max(x0));
        let ty = if ly - cr.y > 14 * s { ly - 13 * s } else { ly + 3 * s };
        ui.text(tx, ty, &label, CLIP_TEXT);
        ui.tip(grab, "The clip's volume: drag up or down; double-click for 0 dB");
    }
}
const CLIP_TEXT_DIM: u32 = rgb(0xc2, 0xca, 0xc4);

#[allow(clippy::too_many_arguments)]
/// The waveform with the clip's effects (see wavefx): its sound through the
/// effects, when rendered, and the channels' levels.
struct WaveFx {
    rendered: Option<std::sync::Arc<Vec<u8>>>,
    mixes: std::sync::Arc<Vec<super::audio::TrackMix>>,
}

impl WaveFx {
    /// Audio clip `c`'s level at timeline time `t`: its gain, fades and
    /// keyframes, and its channel's fader, level points and ducks.
    fn level(&self, c: &Clip, env: &[(f64, f32, f32)], t: f64) -> f32 {
        let a = &c.afx;
        let mut g = 10f32.powf(a.gain_db / 20.0);
        let local = t - c.start;
        if a.fade_in > 0.0 && local < a.fade_in {
            g *= super::fades::curve(a.fade_curve, (local.max(0.0) / a.fade_in) as f32);
        }
        if a.fade_out > 0.0 && local > c.dur - a.fade_out {
            g *= super::fades::curve(a.fade_curve, ((c.dur - local).max(0.0) / a.fade_out) as f32);
        }
        let e = super::audio::env_gains(env, t);
        g * e[0].max(e[1]) * self.mixes.get(c.track).map_or(1.0, |m| m.level(t))
    }
}

#[allow(clippy::too_many_arguments)]
/// Returns where an audio clip's name tab went (the volume line keeps off it).
fn draw_clip(ui: &mut Ui, c: &Clip, r: Rect, selected: bool, enabled: bool, color: u32, audio: Option<&AudioState>, x2t: &dyn Fn(i32) -> f64, strip: &[(Rect, std::sync::Arc<crate::media::video::Image>)], offline: bool, wave: Option<&WaveFx>) -> Option<Rect> {
    let mut name_tab = None;
    use crate::gfx::mix;
    let s = ui.s();
    // Clip body: the track colour, darkened so content (waveform, label) pops.
    let body_col = mix(color, rgb(0, 0, 0), if c.kind == TrackKind::Audio { 150 } else { 90 });
    ui.c.fill_round_rect(r, 3 * s, with_alpha(body_col, if enabled { 235 } else { 110 }));
    let audio_clip = c.kind == TrackKind::Audio;
    // Video clips: a header strip in the full track colour. Audio clips have
    // none: the waveform uses the whole height (name drawn on top of it).
    let hh = if audio_clip { 0 } else { (12 * s).min(r.h / 2) };
    if !audio_clip {
        ui.c.fill_rect(Rect::new(r.x + s, r.y + s, (r.w - 2 * s).max(0), hh), with_alpha(color, if enabled { 230 } else { 100 }));
    } else {
        // A thin line of the track colour along the top keeps the clip easy to place.
        ui.c.fill_rect(Rect::new(r.x + s, r.y + s, (r.w - 2 * s).max(0), (2 * s).max(1)), with_alpha(color, if enabled { 255 } else { 110 }));
    }
    if audio_clip {
        let body = Rect::new(r.x + s, r.y + 3 * s, r.w - 2 * s, r.h - 4 * s);
        let cy = body.cy();
        match audio {
            Some(AudioState::Ready(pcm)) => {
                // Waveform: mirrored filled envelope with a brighter core and a
                // highlighted edge. Square-root scaling keeps quiet passages visible.
                let clip = ui.c.clip().intersect(&body);
                let half = (body.h / 2 - s).max(1) as f32;
                let a = if enabled { 255 } else { 110 };
                let fill = with_alpha(mix(color, ui.th.clip_ink, 90), a);
                let core = with_alpha(mix(color, ui.th.clip_ink, 200), a);
                let edge = with_alpha(ui.th.clip_ink, if enabled { 230 } else { 90 });
                ui.c.hline(body.x, body.right(), cy, 1, with_alpha(mix(color, ui.th.clip_ink, 60), a));
                let mut prev_h = 0;
                let env = if wave.is_some() { super::compose::sound_envelope(c) } else { Vec::new() };
                for x in clip.x..clip.right() {
                    // Peak blocks per pixel here (time on screen may be stretched).
                    let tl = x2t(x);
                    let spp = (x2t(x + 1) - tl).max(1e-9);
                    let bpp = pcm.rate as f64 / PEAK_BLOCK as f64 * spp * c.speed.max(1e-6);
                    let rbpp = super::audio::RATE as f64 / PEAK_BLOCK as f64 * spp;
                    let amp = match wave.and_then(|w| w.rendered.as_ref()) {
                        // Through the clip's effects (peaks of the clip, timeline time).
                        Some(rp) => {
                            let b0 = ((tl - c.start).max(0.0) * super::audio::RATE as f64 / PEAK_BLOCK as f64) as usize;
                            let b1 = (b0 + rbpp.ceil().max(1.0) as usize).min(rp.len());
                            rp.get(b0..b1).and_then(|p| p.iter().max().copied()).unwrap_or(0) as f32 / 255.0
                        }
                        None => {
                            let t = c.src_at(tl);
                            let b0 = (t * pcm.rate as f64 / PEAK_BLOCK as f64) as usize;
                            let b1 = (b0 + bpp.ceil().max(1.0) as usize).min(pcm.peaks.len());
                            pcm.peaks.get(b0..b1).and_then(|p| p.iter().max().copied()).unwrap_or(0) as f32 / 255.0
                        }
                    };
                    let amp = match wave {
                        Some(w) => (amp * w.level(c, &env, tl)).min(1.0),
                        None => amp,
                    };
                    let h = (amp.sqrt() * half).round() as i32;
                    if h > 0 {
                        ui.c.vline(x, cy - h, cy + h + 1, 1, fill);
                        let hc = h / 2;
                        if hc > 0 {
                            ui.c.vline(x, cy - hc, cy + hc + 1, 1, core);
                        }
                        // Edge highlight: connect to the previous column's height.
                        let (lo, hi) = (h.min(prev_h), h.max(prev_h));
                        ui.c.vline(x, cy - hi, cy - lo + 1, 1, edge);
                        ui.c.vline(x, cy + lo, cy + hi + 1, 1, edge);
                    }
                    prev_h = h;
                }
            }
            Some(AudioState::Loading(p)) => {
                ui.c.hline(r.x + 2 * s, r.right() - 2 * s, cy, 1, with_alpha(ui.th.clip_ink, 70));
                let pct = p.load(std::sync::atomic::Ordering::Relaxed) / 10;
                if body.w > 90 * s {
                    ui.text(body.x + 4 * s, cy - 3 * s, &format!("decoding {pct}%"), CLIP_TEXT_DIM);
                }
            }
            Some(AudioState::Failed(e)) => {
                if body.w > 60 * s {
                    // Shortened to fit the clip ("..."); the whole message is in the tip.
                    let full = format!("Can't read the sound: {e}");
                    let shown = font::ellipsize(&full, body.w - 8 * s, s);
                    ui.c.push_clip(body);
                    ui.text(body.x + 4 * s, cy - 3 * s, &shown, CLIP_TEXT_DIM);
                    ui.c.pop_clip();
                    ui.tip(body, &full);
                }
            }
            None => ui.c.hline(r.x + 2 * s, r.right() - 2 * s, cy, 1, with_alpha(ui.th.clip_ink, 70)),
        }
    } else if !strip.is_empty() {
        // Film strip of thumbnails (dimmed when the track is hidden).
        let body = Rect::new(r.x + s, r.y + hh + s, (r.w - 2 * s).max(0), (r.h - hh - 2 * s).max(0));
        let vis = ui.c.clip().intersect(&body);
        ui.c.push_clip(vis);
        for (tr, img) in strip {
            ui.c.blit_scaled(*tr, &img.px, img.w, img.h);
            ui.c.vline(tr.right() - 1, tr.y, tr.bottom(), 1, with_alpha(0, 160));
        }
        if !enabled {
            ui.c.fill_rect(body, with_alpha(0, 150));
        }
        ui.c.pop_clip();
    } else if r.w > 30 * s {
        ui.icon(Rect::new(r.x + 3 * s, r.y + hh + 2 * s, r.h - hh - 4 * s, r.h - hh - 4 * s), Icon::Film, with_alpha(ui.th.clip_ink, 80));
    }
    if offline {
        cross_hatch(ui, r, ui.th.offline);
    }
    // (A sliver between two tears has no room for the name: the wider pieces show it.)
    let seen = ui.c.clip().intersect(&r);
    if r.w > 16 * s && seen.w >= r.w.min(48 * s) {
        ui.c.push_clip(r);
        // The name follows the view: when the clip starts left of the visible
        // lanes, it sits at their left edge instead of scrolling away.
        let lx = ui.c.clip().x.max(r.x);
        let vis_w = seen.right() - lx;
        // A changed speed or direction shows after the name ("2x", "Freeze", "Reverse").
        let mut tags = Vec::new();
        if c.speed == 0.0 {
            tags.push("Freeze".to_string());
        } else if c.has_ramp() {
            tags.push("Speed zone".to_string());
        } else if c.speed != 1.0 {
            tags.push(format!("{}x", super::editor::fmt_speed(c.speed)));
        }
        if c.reverse && c.speed != 0.0 {
            tags.push("Reverse".to_string());
        }
        if offline {
            tags.push("Media offline".to_string());
        }
        let name: std::borrow::Cow<str> = if tags.is_empty() { std::borrow::Cow::Borrowed(&c.label) } else { format!("{}  [{}]", c.label, tags.join(", ")).into() };
        if audio_clip {
            // Name on a small dark tab over the waveform.
            let tw = (ui.measure(&name) + 8 * s).min(vis_w - 4 * s);
            let tab = Rect::new(lx + 3 * s, r.y + 4 * s, tw, font::CAP_H * s + 6 * s);
            ui.c.fill_round_rect(tab, 2 * s, with_alpha(0, 150));
            name_tab = Some(tab.intersect(&ui.c.clip()));
            // (Longer than the clip: shortened with "...", the whole name in its tip.)
            ui.text_left(tab.shrink_xy(4 * s, 0), &name, CLIP_TEXT);
        } else {
            ui.text_left(Rect::new(lx + 4 * s, r.y + s, (vis_w - 8 * s).max(0), hh), &name, CLIP_TEXT);
        }
        ui.c.pop_clip();
    }
    if selected {
        ui.c.stroke_rect(r, (2 * s).max(2), ui.th.clip_ink);
    } else {
        ui.c.stroke_rect(r, 1, with_alpha(rgb(0, 0, 0), 120));
    }
    name_tab
}

/// Red cross-hatching over `r` (missing media), on a dark wash so it reads on
/// any clip colour.
pub(crate) fn cross_hatch(ui: &mut Ui, r: Rect, col: u32) {
    let s = ui.s();
    let vis = ui.c.clip().intersect(&r);
    if vis.w <= 0 || vis.h <= 0 {
        return;
    }
    ui.c.push_clip(vis);
    ui.c.fill_rect(r, with_alpha(0, 110));
    let gap = 9 * s;
    let t = s.max(1);
    let a = with_alpha(col, 200);
    // Lines both ways, anchored to the clip so they move with it.
    let mut k = (vis.x - r.x - r.h).div_euclid(gap) * gap;
    while k < vis.right() - r.x {
        ui.c.line(r.x + k, r.bottom(), r.x + k + r.h, r.y, t, a);
        ui.c.line(r.x + k, r.y, r.x + k + r.h, r.bottom(), t, a);
        k += gap;
    }
    ui.c.stroke_rect(r, (2 * s).max(2), col);
    ui.c.pop_clip();
}

/// Level points on audio tracks: a line across the track at the level in
/// effect (dB scale, -60..+6) with a handle at each point. Drag a handle to
/// move it (time) and change its level (height); right-click it to remove it.
/// Returns true when a right-click was used here.
fn draw_levels(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) -> bool {
    let s = ui.s();
    let col = ui.th.keyframe;
    let mut used = false;
    if !ui.inp.down[0] {
        ed.level_drag = None;
    }
    for ti in 0..ed.tracks.len() {
        if ed.tracks[ti].kind != TrackKind::Audio || ed.tracks[ti].levels.is_empty() {
            continue;
        }
        let Some((lr, sec)) = geo.row(ti) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h <= 4 * s {
            continue;
        }
        let (top, h) = (lr.y + 3 * s, (lr.h - 6 * s).max(1));
        let y_of = |g: f32| -> i32 {
            let db = if g <= 0.0 { -60.0 } else { (20.0 * g.log10()).clamp(-60.0, FADER_MAX_DB) };
            top + ((1.0 - (db + 60.0) / (60.0 + FADER_MAX_DB)) * h as f32) as i32
        };
        let g_of = |y: i32| -> f32 {
            let f = 1.0 - (y - top) as f32 / h as f32;
            let db = (f * (60.0 + FADER_MAX_DB) - 60.0).clamp(-60.0, FADER_MAX_DB);
            if db <= -59.5 { 0.0 } else { 10f32.powf(db / 20.0) }
        };
        let vol = ed.tracks[ti].volume;
        let pts = ed.tracks[ti].levels.clone();
        let at = |g: f32| if g < 0.0 { vol } else { g };
        // The line: the fader level, then each point's level from its time on.
        ui.c.push_clip(band);
        let mut x = lanes.x;
        let mut y = y_of(vol);
        for &(t, g) in &pts {
            let px = t2x(t);
            ui.c.line(x, y, px, y, s.max(1), with_alpha(col, 200));
            let ny = y_of(at(g));
            let rx = t2x(t + crate::app::audio::LEVEL_RAMP).max(px + 1);
            ui.c.line(px, y, rx, ny, s.max(1), with_alpha(col, 200));
            x = rx;
            y = ny;
        }
        ui.c.line(x, y, lanes.right(), y, s.max(1), with_alpha(col, 200));
        ui.c.pop_clip();
        // Handles.
        for (k, &(t, g)) in pts.iter().enumerate() {
            let (hx, hy) = (t2x(t), y_of(at(g)));
            let hr = Rect::new(hx - 5 * s, hy - 5 * s, 10 * s, 10 * s);
            if !band.contains(hx, hy) {
                continue;
            }
            let wid = id_n(&format!("lvl-{ti}"), k);
            let b = ui.behave(wid, hr);
            let level = if g < 0.0 { "back to the fader".to_string() } else { db_label(g) };
            ui.tip_hot(hr, &format!("Level point: {level}. Drag to move it or change its level; right-click to remove it."));
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Move level point");
                ed.level_drag = Some((ti, k));
            }
            if ed.level_drag == Some((ti, k)) && b.held {
                let nt = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
                let ng = if g < 0.0 { g } else { g_of(ui.inp.my) };
                if let Some(p) = ed.tracks[ti].levels.get_mut(k) {
                    *p = (nt, ng);
                }
                ed.tracks[ti].levels.sort_by(|a, b| a.0.total_cmp(&b.0));
                ed.level_drag = ed.tracks[ti].levels.iter().position(|p| p.0 == nt && p.1 == ng).map(|i| (ti, i));
                ui.st.cursor = Cursor::Move;
            }
            if b.hovered && ui.inp.pressed[1] {
                ed.record_edit("Remove level point");
                ed.tracks[ti].levels.remove(k);
                used = true;
                break;
            }
            let hot = b.hovered || b.held;
            let d = if hot { 6 * s } else { 4 * s };
            ui.c.fill_triangle([(hx, hy - d), (hx + d, hy), (hx - d, hy)], if hot { ui.th.clip_ink } else { col });
            ui.c.fill_triangle([(hx, hy + d), (hx + d, hy), (hx - d, hy)], if hot { ui.th.clip_ink } else { col });
        }
    }
    used
}

/// Fade bumpers: a small handle at each top corner of an audio clip (at the
/// end of its fade). Drag one for the fade length; click one for the Fades box.
/// Placed effects (sound effects, picture effects, colour floaters): a bar
/// on their track over the clips (under the clips' names), its strength drawn as a
/// ramp (eased in and out). Drag an end to change the length (the effect
/// repeats, it never stretches), the middle to move it, the small triangles
/// on top for the fades. Click selects (Delete removes; a colour floater's
/// settings are in Effects > Colour); right-click for its menu.
fn draw_fx_regions(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) -> bool {
    use crate::app::fxregion::MIN_LEN;
    let s = ui.s();
    let mut used = false;
    if !ui.inp.down[0] {
        ed.fx_rdrag = None;
    }
    let (mx, my) = (ui.inp.mx, ui.inp.my);
    let mut hit_any = false;
    for ti in 0..ed.tracks.len() {
        if ed.tracks[ti].fx.is_empty() {
            continue;
        }
        let Some((lr, sec)) = geo.row(ti) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h <= 8 * s {
            continue;
        }
        let fold = ed.fold(ti);
        let (raw_t2x, raw_x2t) = (t2x, x2t);
        let t2x = |t: f64| raw_t2x(fold.edit(t));
        let x2t = |x: i32| fold.play(raw_x2t(x));
        let bh = (crate::gfx::font::line_height(s) + 4 * s).min(lr.h / 2).max(8 * s);
        let regions = ed.tracks[ti].fx.clone();
        for g in &regions {
            let (xa, xb) = (t2x(g.start), t2x(g.end).max(t2x(g.start) + 4 * s));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            // Under the clips' names (clear of the flags' labels and duck levels lower down).
            let bar = Rect::new(xa, (lr.y + 22 * s).min(lr.bottom() - bh - s), xb - xa, bh);
            if bar.intersect(&band).h < 4 * s {
                continue;
            }
            let col = if g.is_audio() { ui.th.group_audio } else { ui.th.group_video };
            let sel = ed.fx_sel == Some(g.id);
            let (fi, fo) = (t2x(g.start + g.fade_in).clamp(xa, xb), t2x(g.end - g.fade_out).clamp(xa, xb));
            ui.c.push_clip(band);
            ui.c.fill_round_rect(bar, 3 * s, with_alpha(col, 60));
            // The strength: up over the fade in, full, down over the fade out.
            let (top, bot) = (bar.y + 2 * s, bar.bottom());
            ui.c.fill_rect(Rect::new(fi, top, (fo - fi).max(0), bot - top), with_alpha(col, 150));
            ui.c.fill_triangle([(xa, bot), (fi, top), (fi, bot)], with_alpha(col, 150));
            ui.c.fill_triangle([(fo, top), (xb, bot), (fo, bot)], with_alpha(col, 150));
            if sel {
                ui.c.stroke_rect(bar, 2 * s, ui.th.clip_ink);
            } else {
                ui.c.stroke_rect(bar, 1, col);
            }
            let vis = bar.intersect(&lanes);
            if vis.w > 30 * s {
                ui.text_left(vis.shrink_xy(5 * s, 0), &g.label, ui.th.dark_ink);
            }
            ui.c.pop_clip();
            // Parts: ends, fade triangles (wide enough, or selected), the body.
            let zone = (6 * s).min((xb - xa) / 3).max(2 * s);
            let fades = xb - xa >= 40 * s || sel;
            let tri = 6 * s;
            let fade_r = |x: i32| Rect::new(x - tri, bar.y - tri, 2 * tri, tri + 3 * s);
            let mut parts: Vec<(u8, Rect)> = Vec::new();
            if fades {
                parts.push((3, fade_r(fi)));
                parts.push((4, fade_r(fo)));
            }
            parts.push((0, Rect::new(xa, bar.y, zone, bar.h)));
            parts.push((1, Rect::new(xb - zone, bar.y, zone, bar.h)));
            parts.push((2, Rect::new(xa + zone, bar.y, (xb - xa - 2 * zone).max(0), bar.h)));
            for (part, pr) in parts {
                let pr = pr.intersect(&band);
                if pr.w <= 0 || pr.h <= 0 {
                    continue;
                }
                let b = ui.behave(id_n(&format!("fxr-{}", g.id), part as usize), pr);
                if b.hovered {
                    hit_any = true;
                }
                let tip = match part {
                    0 => format!("{}: drag to change where it starts (it repeats, it isn't stretched)", g.label),
                    1 => format!("{}: drag to change where it ends (it repeats, it isn't stretched)", g.label),
                    3 => format!("Fade in {:.2} s: drag", g.fade_in),
                    4 => format!("Fade out {:.2} s: drag", g.fade_out),
                    _ => format!("{} ({:.1} s): drag to move, click to select (Delete removes it{}); right-click for more", g.label, g.len(), if g.is_audio() { "" } else { "; its colour is in Effects > Colour" }),
                };
                ui.tip(pr, &tip);
                if b.held && ui.inp.pressed[0] {
                    ed.select_region(g.id);
                    ed.fx_rdrag = Some((g.id, part, x2t(mx) - g.start, false));
                }
                if b.held && ed.fx_rdrag.is_some_and(|d| d.0 == g.id && d.1 == part) {
                    let (_, _, grab, recorded) = ed.fx_rdrag.unwrap_or_default();
                    let t = if ui.inp.mods.shift { x2t(mx).max(0.0) } else { ed.snap_frame(x2t(mx).max(0.0)) };
                    let mut n = g.clone();
                    let len = g.len();
                    match part {
                        0 => n.start = t.min(g.end - MIN_LEN),
                        1 => n.end = t.max(g.start + MIN_LEN),
                        2 => {
                            n.start = ed.snap_frame((x2t(mx) - grab).max(0.0));
                            n.end = n.start + len;
                        }
                        3 => n.fade_in = (t - g.start).clamp(0.0, (len - g.fade_out).max(0.0)),
                        _ => n.fade_out = (g.end - t).clamp(0.0, (len - g.fade_in).max(0.0)),
                    }
                    n.tidy();
                    if n != *g {
                        if !recorded {
                            ed.record_edit(&format!("Adjust {}", g.label));
                            if let Some(d) = ed.fx_rdrag.as_mut() {
                                d.3 = true;
                            }
                        }
                        if let Some(r) = ed.region_mut(g.id) {
                            *r = n;
                        }
                    }
                }
                if b.hovered || b.held {
                    ui.st.cursor = if part == 2 { Cursor::Move } else { Cursor::ResizeH };
                }
                if b.hovered && ui.inp.pressed[1] && !used {
                    ed.select_region(g.id);
                    ed.fx_menu = Some((mx, my, g.id));
                    used = true;
                }
                if part >= 3 {
                    let x = pr.x + pr.w / 2;
                    let fill = if b.hovered || b.held { ui.th.clip_ink } else { col };
                    ui.c.push_clip(band);
                    ui.c.fill_triangle([(x - tri / 2 - s, bar.y - tri + s), (x + tri / 2 + s, bar.y - tri + s), (x, bar.y + s)], fill);
                    ui.c.pop_clip();
                } else if part < 2 && (b.hovered || b.held || sel) {
                    ui.c.push_clip(band);
                    let x = if part == 0 { xa } else { xb - 3 * s };
                    ui.c.fill_rect(Rect::new(x, bar.y, 3 * s, bar.h), ui.th.clip_ink);
                    ui.c.pop_clip();
                }
            }
        }
        // Keep them in order (a moved one may have passed another).
        ed.tracks[ti].fx.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    // A click anywhere else on the tracks: no placed effect selected.
    if ui.inp.pressed[0] && lanes.contains(mx, my) && !hit_any && !ui.blocked {
        ed.fx_sel = None;
    }
    used
}

fn draw_fade_bumpers(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) {
    let s = ui.s();
    if !ui.inp.down[0] {
        ed.fade_drag = None;
    }
    let folds = ed.folds();
    let ids: Vec<u64> = ed.clips.iter().filter(|c| c.kind == TrackKind::Audio).map(|c| c.id).collect();
    for cid in ids {
        let Some(ci) = ed.clips.iter().position(|c| c.id == cid) else { continue };
        let c = ed.clips[ci].clone();
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        let Some(fold) = folds.get(c.track) else { continue };
        let (x0, x1) = (t2x(fold.edit(c.start)), t2x(fold.edit_end(c.end())));
        let t2x = |t: f64| t2x(fold.edit(t));
        let x2t = |x: i32| fold.play(x2t(x));
        if band.h < 12 * s || x1 - x0 < 24 * s || x1 < lanes.x || x0 > lanes.right() {
            continue;
        }
        let over = Rect::new(x0, lr.y, x1 - x0, lr.h).contains(ui.inp.mx, ui.inp.my);
        let show = over || c.afx.fade_in > 0.0 || c.afx.fade_out > 0.0 || ed.fade_drag.is_some_and(|d| d.0 == cid) || ed.fade_box.as_ref().is_some_and(|b| b.clip == cid);
        if !show {
            continue;
        }
        for side in 0..2u8 {
            let len = if side == 0 { c.afx.fade_in } else { c.afx.fade_out };
            let hx = if side == 0 { t2x(c.start + len) } else { t2x(c.end() - len) };
            let hx = hx.clamp(x0 + 5 * s, x1 - 5 * s);
            let hr = Rect::new(hx - 5 * s, lr.y + 2 * s, 10 * s, 10 * s);
            if !band.contains(hx, hr.cy()) {
                continue;
            }
            let b = ui.behave(id_n(&format!("fade-{side}"), cid as usize), hr);
            ui.tip_hot(hr, &format!("Fade {} {:.1} s: drag to change it; click for the Fades box (length, curve, listen)", if side == 0 { "in" } else { "out" }, len));
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Fade");
                ed.fade_drag = Some((cid, side));
                ed.banner_press = Some(ui.inp.mx);
            }
            let moved = ed.banner_press.is_some_and(|x| (ui.inp.mx - x).abs() > 3 * s);
            if b.held && moved && ed.fade_drag == Some((cid, side)) {
                let t = x2t(ui.inp.mx);
                let a = &mut ed.clips[ci].afx;
                let room = (c.dur - if side == 0 { a.fade_out } else { a.fade_in }).max(0.0);
                let v = if side == 0 { t - c.start } else { c.end() - t };
                let v = ((v * 20.0).round() / 20.0).clamp(0.0, room);
                if side == 0 {
                    a.fade_in = v;
                } else {
                    a.fade_out = v;
                }
                ui.st.cursor = Cursor::ResizeH;
            }
            if b.clicked && !moved {
                ed.open_fade_box(cid, hx, hr.bottom());
            }
            let hot = b.hovered || b.held;
            let col = if hot { ui.th.clip_ink } else { ui.th.keyframe };
            ui.c.fill_round_rect(hr, 2 * s, col);
            ui.c.stroke_rect(hr, 1, with_alpha(0, 200));
        }
    }
}

/// Far-left Bar height button rect on a lane header (`headers` column).
/// Always the small (collapsed) chevron box — never grows with an expanded bar.
fn lane_height_btn(headers: Rect, lane: Rect, s: i32) -> Option<Rect> {
    if lane.h <= 0 || headers.w < 8 {
        return None;
    }
    let sz = 14 * s;
    Some(Rect::new(headers.x + 2 * s, lane.y + (lane.h - sz).max(0) / 2, sz, sz.min(lane.h.max(1))))
}

/// Hit-test + tip for Bar height (Areas / Captions / Titles). Uses `press` so
/// the first claim wins — call this before ruler / clip hits. Drawing is
/// separate (`draw_lane_height`) because banner chrome fills paint over early
/// draws. Never opens panels or menus. Button size is always the small box.
fn lane_popout(ui: &mut Ui, headers: Rect, lane: Rect, wid: &str, tip: &str, _expanded: bool) -> bool {
    let Some(btn) = lane_height_btn(headers, lane, ui.s()) else {
        return false;
    };
    let b = ui.press(id(wid), btn);
    ui.tip(btn, tip);
    b.clicked
}

/// Draw Bar height chrome after lane fills so the control stays visible.
/// Expanded → ChevronDown (shrink); minimized → ChevronRight (grow).
/// Both states use the same icon box so size stays consistent.
fn draw_lane_height(ui: &mut Ui, headers: Rect, lane: Rect, wid: &str, expanded: bool) {
    let Some(btn) = lane_height_btn(headers, lane, ui.s()) else {
        return;
    };
    let s = ui.s();
    let th = ui.th;
    let b = ui.behave(id(wid), btn);
    let rad = 3 * s;
    // Same face + green→orange outline as other buttons (reads on lane_alt).
    ui.button_face(btn, rad, &b, true);
    let ink = th.text;
    let icon = if expanded { Icon::ChevronDown } else { Icon::ChevronRight };
    ui.icon(btn.shrink(2 * s), icon, ink);
}

/// Trash-can glyph for timeline remove (Areas / Socials / Highlights).
/// Same lid + body as cut/quiet/review banners — never an X on these strips.
fn draw_trash_can(ui: &mut Ui, r: Rect, ink: u32) {
    let s = ui.s();
    let (cx, cy) = (r.cx(), r.cy());
    ui.c.fill_rect(Rect::new(cx - 4 * s, cy - 4 * s, 8 * s, s.max(1)), ink);
    ui.c.stroke_rect(Rect::new(cx - 3 * s, cy - 2 * s, 6 * s, 7 * s), 1, ink);
}

/// Social strips inside an Areas-bar row: blue fill, phone badge,
/// green→orange outline (inverted when selected), grabbers, click selects /
/// plays, trash removes. Vertical / Zoom tracking writes blue keys used only when
/// this Social is exported.
fn shot_strips(ui: &mut Ui, ed: &mut Editor, band: Rect, lanes: Rect, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64, out: &mut Vec<Action>, only: Option<&[u64]>) {
    if !ed.shot_timeline || band.h <= 0 {
        return;
    }
    let s = ui.s();
    let th = ui.th;
    let col = th.keyframe_social;
    if !ui.inp.down[0] {
        ed.shot_edge = None;
    }
    let ids: Vec<u64> = ed
        .shots
        .iter()
        .map(|h| h.id)
        .filter(|id| only.is_none_or(|want| want.contains(id)))
        .collect();
    let at_play = ed.shot_at(ed.program.position).map(|s| s.id);
    let mut remove = None;
    let pad = 2 * s;
    let strip_h = (band.h - 2 * pad).max(8 * s);
    ui.c.push_clip(band.intersect(&Rect::new(lanes.x, band.y, lanes.w, band.h)));
    for sid in ids {
        let Some(sh) = ed.shots.iter().find(|h| h.id == sid).cloned() else { continue };
        let (xa, xb) = (t2x(sh.start), t2x(sh.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let strip = Rect::new(xa, band.y + pad, (xb - xa).max(6 * s), strip_h);
        let rad = 3 * s;
        let grab = (6 * s).min(strip.w / 3).max(2);
        for (part, r) in [(0u8, Rect::new(strip.x - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s)), (1, Rect::new(strip.right() - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s))] {
            let b = ui.behave(id_n(&format!("shot-edge-{part}"), sid as usize), r);
            if b.hovered || b.held {
                ui.st.cursor = Cursor::ResizeH;
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Adjust Social");
                ed.shot_edge = Some((sid, part));
            }
            if b.held && ed.shot_edge == Some((sid, part)) {
                let t = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
                ed.nudge_shot_edge(sid, part, t);
            }
        }
        let bin_s = 12 * s;
        let has_bin = strip.w > bin_s + 3 * grab + 10 * s;
        let br = Rect::new(strip.right() - grab / 2 - bin_s - s, strip.y + strip.h / 2 - bin_s / 2, bin_s, bin_s);
        let bin_btn = if has_bin { ui.behave(id_n("shot-bin", sid as usize), br) } else { crate::ui::Btn::default() };
        let body_w = if has_bin { br.x - (strip.x + grab / 2) - s } else { strip.w - grab };
        let body = Rect::new(strip.x + grab / 2, strip.y, body_w.max(1), strip.h);
        let bb = ui.behave(id_n("shot-body", sid as usize), body);
        let selected = ed.shot_sel == Some(sid) || at_play == Some(sid);
        let hot = bb.hovered || ed.shot_edge.is_some_and(|e| e.0 == sid) || selected;
        // Fill: social blue; selected / hot a touch brighter.
        ui.c.fill_round_rect(strip, rad, with_alpha(col, if selected { 255 } else if hot { 230 } else { 190 }));
        // Neon chrome: green→orange outline (inverted when selected / open).
        ui.outline(strip, rad, selected || hot);
        // Phone badge (vertical frame) on the left of the strip.
        let badge = Rect::new(strip.x + 2 * s, strip.y + s, 6 * s, strip.h - 2 * s);
        if badge.w >= 3 * s && strip.w > 14 * s {
            ui.c.fill_round_rect(badge, s, with_alpha(th.clip_ink, if selected { 90 } else { 60 }));
            ui.c.stroke_rect(badge, 1, th.clip_ink);
            let screen = badge.shrink(s.max(1));
            if screen.w > 1 && screen.h > 2 {
                ui.c.fill_round_rect(screen, (s / 2).max(1), with_alpha(col, 255));
            }
        }
        // Name when there is room.
        let name_x = strip.x + if strip.w > 18 * s { 10 * s } else { 3 * s };
        let name_r = Rect::new(name_x, strip.y, (if has_bin { br.x - name_x - s } else { strip.right() - name_x - grab }).max(0), strip.h);
        if name_r.w > ui.measure(&sh.name) / 2 {
            ui.c.push_clip(name_r);
            ui.text_left(name_r, &sh.name, th.clip_ink);
            ui.c.pop_clip();
        }
        if has_bin {
            ui.c.fill_round_rect(br, bin_s / 2, if bin_btn.hovered { th.danger } else { with_alpha(th.clip_ink, 140) });
            let ink = th.clip_ink;
            draw_trash_can(ui, br, ink);
            ui.tip(br, "Remove this Social (blue keys stay on clips; Ctrl+Z brings it back)");
            if bin_btn.clicked {
                remove = Some(sid);
            }
        }
        ui.tip(body, &format!("Social: {} ({:.1} s) — click to select / watch; double-click to rename; Export > Range picks this for vertical + tracking. Drag its ends to adjust.", sh.name, sh.end - sh.start));
        if bb.clicked {
            let now = std::time::Instant::now();
            // A double-click renames and doesn't play; one click plays once
            // the time for a second has passed (`shot_play_due`).
            if ed.shot_click.is_some_and(|(k, at)| k == sid && now.duration_since(at).as_millis() < super::shots::DOUBLE_CLICK_MS) {
                ed.shot_click = None;
                ed.shot_sel = Some(sid);
                ed.name_shot(sid, body.x, body.bottom() + 4 * s);
            } else {
                ed.shot_click = Some((sid, now));
                ed.shot_sel = Some(sid);
            }
        }
    }
    ui.c.pop_clip();
    if let Some(id) = remove {
        ed.delete_shot(id);
        out.push(Action::Notify("Social removed (blue keys stay; Ctrl+Z brings it back)".into()));
    }
}

/// Highlight strips inside an Areas-bar row: yellow, with grabbers at the
/// ends (drag to adjust; the copy is taken again), a click plays it, trash
/// removes it.
fn highlight_strips(ui: &mut Ui, ed: &mut Editor, band: Rect, lanes: Rect, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64, out: &mut Vec<Action>, only: Option<&[u64]>) {
    if !ed.hl_timeline || band.h <= 0 {
        return;
    }
    let s = ui.s();
    let col = ui.th.mark_highlight;
    if !ui.inp.down[0] {
        if let Some((id, _)) = ed.hl_edge.take() {
            ed.retake_highlight(id);
        }
    }
    let ids: Vec<u64> = ed
        .highlights
        .iter()
        .map(|h| h.id)
        .filter(|id| only.is_none_or(|want| want.contains(id)))
        .collect();
    let mut remove = None;
    let pad = 2 * s;
    let strip_h = (band.h - 2 * pad).max(6 * s);
    ui.c.push_clip(band.intersect(&Rect::new(lanes.x, band.y, lanes.w, band.h)));
    for hid in ids {
        let Some(h) = ed.highlights.iter().find(|h| h.id == hid).cloned() else { continue };
        let (xa, xb) = (t2x(h.start), t2x(h.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let strip = Rect::new(xa, band.y + pad, (xb - xa).max(4 * s), strip_h);
        let grab = (6 * s).min(strip.w / 3).max(2);
        for (part, r) in [(0u8, Rect::new(strip.x - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s)), (1, Rect::new(strip.right() - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s))] {
            let b = ui.behave(id_n(&format!("hl-edge-{part}"), hid as usize), r);
            if b.hovered || b.held {
                ui.st.cursor = Cursor::ResizeH;
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Adjust highlight");
                ed.hl_edge = Some((hid, part));
            }
            if b.held && ed.hl_edge == Some((hid, part)) {
                let t = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
                if let Some(hh) = ed.highlights.iter_mut().find(|x| x.id == hid) {
                    if part == 0 {
                        hh.start = t.min(hh.end - 0.2);
                    } else {
                        hh.end = t.max(hh.start + 0.2);
                    }
                }
            }
        }
        // Trash: same affordance as cut/quiet/review area banners (not an X).
        let bin_s = 12 * s;
        let has_bin = strip.w > bin_s + 3 * grab;
        let br = Rect::new(strip.right() - grab / 2 - bin_s - s, strip.y + strip.h / 2 - bin_s / 2, bin_s, bin_s);
        let bin_btn = if has_bin { ui.behave(id_n("hl-bin", hid as usize), br) } else { crate::ui::Btn::default() };
        let body_w = if has_bin { br.x - (strip.x + grab / 2) - s } else { strip.w - grab };
        let body = Rect::new(strip.x + grab / 2, strip.y, body_w.max(1), strip.h);
        let bb = ui.behave(id_n("hl-body", hid as usize), body);
        let hot = bb.hovered || ed.hl_edge.is_some_and(|e| e.0 == hid);
        ui.c.fill_round_rect(strip, 2 * s, with_alpha(col, if hot { 255 } else { 210 }));
        let edge = ui.th.mark_highlight_edge;
        ui.c.fill_rect(Rect::new(strip.x, strip.y, 2 * s, strip.h), edge);
        ui.c.fill_rect(Rect::new(strip.right() - 2 * s, strip.y, 2 * s, strip.h), edge);
        if has_bin {
            ui.c.fill_round_rect(br, bin_s / 2, if bin_btn.hovered { ui.th.danger } else { edge });
            draw_trash_can(ui, br, ui.th.clip_ink);
            ui.tip(br, "Remove this highlight (its clips stay; Ctrl+Z brings it back)");
            if bin_btn.clicked {
                remove = Some(hid);
            }
        }
        ui.tip(body, &format!("Highlight: {} ({:.1} s) - click to watch it, drag its ends to adjust. It's in the Media Library too.", h.name, h.end - h.start));
        if bb.clicked {
            ed.listen(h.start, h.end - h.start);
            out.push(Action::Notify(format!("Playing the highlight \"{}\"", h.name)));
        }
    }
    ui.c.pop_clip();
    if let Some(id) = remove {
        ed.delete_highlight(id);
        out.push(Action::Notify("Highlight removed (its clips stay where they are; Ctrl+Z brings it back)".into()));
    }
}

/// Highlighted footage: a light yellow tint over the tracks.
fn highlight_tint(ui: &mut Ui, ed: &Editor, lanes: Rect, t2x: &dyn Fn(f64) -> i32) {
    ui.c.push_clip(lanes);
    for h in &ed.highlights {
        let (xa, xb) = (t2x(h.start), t2x(h.end));
        if xb >= lanes.x && xa <= lanes.right() {
            ui.c.fill_rect(Rect::new(xa, lanes.y, (xb - xa).max(1), lanes.h), with_alpha(ui.th.mark_highlight, 26));
        }
    }
    ui.c.pop_clip();
}

/// Social ranges: a light blue tint over the tracks (same idea as highlight yellow).
fn social_tint(ui: &mut Ui, ed: &Editor, lanes: Rect, t2x: &dyn Fn(f64) -> i32) {
    ui.c.push_clip(lanes);
    for sh in &ed.shots {
        let (xa, xb) = (t2x(sh.start), t2x(sh.end));
        if xb >= lanes.x && xa <= lanes.right() {
            ui.c.fill_rect(Rect::new(xa, lanes.y, (xb - xa).max(1), lanes.h), with_alpha(ui.th.keyframe_social, 28));
        }
    }
    ui.c.pop_clip();
}

/// When the Areas bar is minimized: thin coloured lines for every visible range
/// inside the collapsed strip (track tints / ruler flags are drawn separately).
fn draw_minimized_area_lines(ui: &mut Ui, ed: &Editor, bar: Rect, lanes: Rect, t2x: &dyn Fn(f64) -> i32) {
    use super::editor::areas::{stagger_lanes, StaggerKind};
    let items = ed.areas_stagger_items();
    if items.is_empty() || bar.h <= 0 {
        return;
    }
    let lanes_assign = stagger_lanes(&items);
    let n = (lanes_assign.iter().copied().max().unwrap_or(0) + 1) as i32;
    let s = ui.s();
    // Keep lines inside the header: one or more 2–3 px rows, staggered when needed.
    let line_h = (3 * s).max(2).min((bar.h - 2).max(1));
    let gap = 1.max(s / 2);
    let usable = (bar.h - 2).max(line_h);
    let step = ((line_h + gap).min(usable / n.max(1))).max(line_h);
    let band = Rect::new(lanes.x, bar.y, lanes.w, bar.h);
    ui.c.push_clip(band);
    for (item, &lane) in items.iter().zip(&lanes_assign) {
        let (xa, xb) = (t2x(item.start), t2x(item.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let col = match item.kind {
            StaggerKind::Social => ui.th.keyframe_social,
            StaggerKind::Highlight => ui.th.mark_highlight,
            StaggerKind::Quiet => ui.th.mark_quiet,
            StaggerKind::Cut | StaggerKind::Review => {
                // Match open/closed colours used on the timeline tints.
                if let Some(q) = ed.areas.get(item.index) {
                    area_col(q)
                } else {
                    ui.th.mark_area
                }
            }
        };
        let y = (bar.y + 1 + lane as i32 * step).min(bar.bottom() - line_h);
        let a = xa.max(lanes.x);
        let w = (xb.min(lanes.right()) - a).max(2);
        ui.c.fill_rect(Rect::new(a, y, w, line_h), with_alpha(col, 235));
    }
    ui.c.pop_clip();
}

/// Quiet / cut / review marks over the tracks and on the ruler (always, even
/// when the Areas bar is shrunk — banners alone are hidden when minimized).
fn draw_area_track_and_ruler(ui: &mut Ui, ed: &Editor, lanes: Rect, ruler: Rect, bar: Rect, t2x: &dyn Fn(f64) -> i32) {
    if ed.areas.is_empty() {
        return;
    }
    let s = ui.s();
    let tracks = Rect::new(lanes.x, bar.bottom(), lanes.w, (lanes.bottom() - bar.bottom()).max(0));
    for q in &ed.areas {
        let (sa, sb) = (t2x(q.start), t2x(q.end));
        let (xa, xb) = (sa.max(lanes.x), sb.min(lanes.right()));
        if xb <= xa {
            continue;
        }
        let col = area_col(q);
        if tracks.h > 0 {
            let over = Rect::new(xa, tracks.y, xb - xa, tracks.h);
            ui.c.push_clip(tracks);
            ui.c.fill_rect(over, with_alpha(col, if q.remove { 38 } else { 14 }));
            if q.remove {
                ui.c.push_clip(over.intersect(&tracks));
                let step = 12 * s;
                let mut x = over.x - over.h - ((over.x - lanes.x) % step);
                while x < over.right() {
                    ui.c.line(x, over.bottom(), x + over.h, over.y, 1, with_alpha(col, 60));
                    x += step;
                }
                ui.c.pop_clip();
            }
            for x in [sa, sb] {
                if x >= lanes.x && x <= lanes.right() {
                    ui.c.vline(x, tracks.y, tracks.bottom(), 1, with_alpha(col, 160));
                }
            }
            ui.c.pop_clip();
        }
        ui.c.push_clip(ruler);
        let rs = Rect::new(xa, ruler.bottom() - 5 * s, xb - xa, 5 * s);
        ui.c.fill_rect(rs, if q.remove { col } else { with_alpha(col, 120) });
        if sa >= lanes.x - 1 {
            let top = ruler.bottom() - 15 * s;
            ui.c.vline(sa, top, ruler.bottom(), (s + s / 2).max(1), col);
            let cloth = [(sa + s, top), (sa + 9 * s, top + 3 * s + s / 2), (sa + s, top + 7 * s)];
            if q.remove {
                ui.c.fill_triangle(cloth, col);
            } else {
                ui.c.line(cloth[0].0, cloth[0].1, cloth[1].0, cloth[1].1, 1, col);
                ui.c.line(cloth[1].0, cloth[1].1, cloth[2].0, cloth[2].1, 1, col);
            }
        }
        ui.c.pop_clip();
    }
}

/// Transitions on clips: click a mark to select it (Delete removes it; the
/// Inspector shows its settings), drag either side to change its length.
fn transition_marks(ui: &mut Ui, ed: &mut Editor, geo: &Geo, lanes: Rect, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) {
    let s = ui.s();
    if !ui.inp.down[0] {
        ed.tr_drag = None;
    }
    let half = 0.5 / ed.fps.max(1.0);
    let clips: Vec<Clip> = ed.clips.iter().filter(|c| c.kind == TrackKind::Video && (c.tin.is_some() || c.tout.is_some())).cloned().collect();
    for c in clips {
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h < 8 * s {
            continue;
        }
        let fold = ed.fold(c.track);
        let t2x = |t: f64| t2x(fold.edit(t));
        let x2t = |x: i32| fold.play(x2t(x));
        for at_start in [true, false] {
            let Some(t) = (if at_start { c.tin.clone() } else { c.tout.clone() }) else { continue };
            let joined = at_start && ed.clips.iter().any(|p| p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half);
            let (a, b) = if !at_start {
                (t2x(c.end() - t.dur).min(t2x(c.end()) - 6 * s), t2x(c.end()))
            } else {
                let from = if joined { c.start - t.lead() } else { c.start };
                (t2x(from), t2x(from + t.dur).max(t2x(from) + 6 * s))
            };
            let mark = Rect::new(a, lr.y + s, (b - a).max(1), (lr.h - 2 * s).max(8 * s)).intersect(&band);
            if mark.w <= 0 {
                continue;
            }
            let sel = ed.tr_sel == Some((c.id, at_start));
            let grab = (5 * s).min(mark.w / 3).max(2);
            let wid = (c.id as usize).wrapping_mul(2) + at_start as usize;
            for (part, r) in [(0u8, Rect::new(mark.x - grab / 2, mark.y, grab, mark.h)), (1, Rect::new(mark.right() - grab / 2, mark.y, grab, mark.h)), (2, Rect::new(mark.x + grab / 2, mark.y, (mark.w - grab).max(1), mark.h))] {
                // The edges only work on the selected transition (so clicking a clip still selects the clip).
                if part < 2 && !sel {
                    continue;
                }
                let bh = ui.behave(id_n(&format!("trm-{part}"), wid), r);
                if part < 2 && (bh.hovered || bh.held) {
                    ui.st.cursor = Cursor::ResizeH;
                }
                if bh.held && ui.inp.pressed[0] {
                    if part == 2 {
                        ed.tr_sel = Some((c.id, at_start));
                        ed.selected.clear();
                    } else {
                        ed.record_edit("Transition length");
                        ed.tr_drag = Some(part);
                    }
                }
                if part < 2 && bh.held && ed.tr_drag == Some(part) {
                    let x = x2t(ui.inp.mx);
                    let nd = if !at_start {
                        c.end() - x
                    } else if joined {
                        match t.align {
                            0 => 2.0 * (x - c.start).abs(),
                            _ => (x - c.start).abs(),
                        }
                    } else {
                        x - c.start
                    };
                    let nd = ((nd * 20.0).round() / 20.0).clamp(0.1, c.dur.max(0.1));
                    if let Some(cc) = ed.clips.iter_mut().find(|x| x.id == c.id) {
                        if let Some(tt) = if at_start { cc.tin.as_mut() } else { cc.tout.as_mut() } {
                            tt.dur = nd;
                        }
                    }
                }
            }
            if sel {
                ui.c.stroke_rect(mark.shrink(-s), 2 * s, ui.th.clip_ink);
                ui.c.fill_rect(Rect::new(mark.x - s, mark.y, 2 * s, mark.h), ui.th.clip_ink);
                ui.c.fill_rect(Rect::new(mark.right() - s, mark.y, 2 * s, mark.h), ui.th.clip_ink);
            }
        }
    }
}

/// The Inspector's speed zone: a row per point (its place on the timeline,
/// nudged a frame at a time, and its speed, stepped), then Add a point at the
/// playhead and Remove the zone. Returns the y below it.
pub(crate) fn speed_zone_rows(ui: &mut Ui, ed: &mut Editor, c: &Clip, kx: i32, kw: i32, mut y: i32) -> i32 {
    use crate::app::ramp::{is_edge, snap_speed, MAX, MIN};
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    ui.text_left(Rect::new(kx, y + 2 * s, kw, rh), &format!("Speed zone ({} points)", c.ramp.len()), th.text_faint);
    y += rh + 2 * s;
    let bw = 20 * s;
    let mut change: Option<(usize, f64, f64)> = None;
    let mut remove = None;
    let f = ed.frame();
    for (k, p) in c.ramp.iter().enumerate() {
        let t = c.t_at(p.at);
        let edge = is_edge(&c.ramp, k, c.speed) || k == 0 || k + 1 == c.ramp.len();
        // [x] [-] time [+]   [-] speed [+]   (from the right: speed, then time)
        let xr = Rect::new(kx + kw - bw, y, bw, rh);
        let sp_plus = Rect::new(xr.x - bw - 6 * s, y, bw, rh);
        let sp_val = Rect::new(sp_plus.x - 46 * s, y, 46 * s, rh);
        let sp_minus = Rect::new(sp_val.x - bw, y, bw, rh);
        let t_plus = Rect::new(sp_minus.x - bw - 6 * s, y, bw, rh);
        let t_minus = Rect::new(kx, y, bw, rh);
        let t_val = Rect::new(t_minus.right(), y, (t_plus.x - t_minus.right()).max(0), rh);
        ui.text_center(t_val, &ed.timecode(t), th.text);
        ui.tip(t_val, "Where the point is on the timeline (the moment of the footage it is on stays with it)");
        if ui.button(id_n("sz-tm", k), t_minus, "<") {
            change = Some((k, c.src_at(t - f), p.speed));
        }
        ui.tip(t_minus, "A frame earlier");
        if ui.button(id_n("sz-tp", k), t_plus, ">") {
            change = Some((k, c.src_at(t + f), p.speed));
        }
        ui.tip(t_plus, "A frame later");
        // (The first and last points too: here only. Their speed holds before / after the ramp.)
        {
            ui.text_center(sp_val, &format!("{}x", super::editor::fmt_speed(p.speed)), if edge { th.text_dim } else { th.text });
            if ui.button(id_n("sz-sm", k), sp_minus, "-") {
                change = Some((k, p.at, snap_speed((p.speed / 1.1).max(MIN))));
            }
            ui.tip(sp_minus, "Slower");
            if ui.button(id_n("sz-sp", k), sp_plus, "+") {
                change = Some((k, p.at, snap_speed((p.speed * 1.1).min(MAX))));
            }
            ui.tip(sp_plus, "Faster");
        }
        if ui.button(id_n("sz-x", k), xr, "x") {
            remove = Some(k);
        }
        ui.tip(xr, "Remove this point (with two left, the whole zone)");
        y += rh + 2 * s;
    }
    if let Some((k, at, sp)) = change {
        let mut keys = c.ramp.clone();
        let lo = if k > 0 { keys[k - 1].at } else { f64::NEG_INFINITY };
        let hi = keys.get(k + 1).map_or(f64::INFINITY, |n| n.at);
        keys[k].at = at.clamp(lo, hi);
        keys[k].speed = sp;
        ed.notice = Some(ed.set_ramp(c.id, keys, "Adjust speed zone"));
    }
    if let Some(k) = remove {
        ed.notice = Some(ed.ramp_remove_point(c.id, k));
    }
    let mut x = kx;
    for (k, label) in [(0, "Add a point at the playhead"), (1, "Remove the zone")] {
        let w = (ui.measure(label) + 16 * s).min(kw);
        if x + w > kx + kw && x > kx {
            x = kx;
            y += rh + 3 * s;
        }
        let br = Rect::new(x, y, w, rh);
        if ui.button(id_n("sz-act", k), br, label) {
            let t = ed.program.position;
            ed.notice = Some(if k == 0 { ed.ramp_add_point(c.id, t) } else { ed.remove_speed_zone(c.id) });
        }
        x += w + 4 * s;
    }
    y + rh + 6 * s
}

/// Speed zones on clips, drawn like volume zones: the speed as a line over
/// the clip (1x across the middle, faster higher, slower lower: each step up
/// doubles it), with a handle on every point and on the middle of every part.
/// Ticks along the clip's top mark each second of footage (closer together
/// where it plays faster). Drag a point: its moment and speed (Ctrl: only
/// its speed, Shift: only its moment; the zone's end points only move, with
/// Ctrl their ramp moves along). Drag a part's middle: that part faster /
/// slower (Ctrl: the part moves along the footage). Alt+click: the
/// Inspector's fine control. Right-click: the zone's menu.
fn draw_speed_zones(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64, out: &mut Vec<Action>) -> bool {
    use crate::app::ramp::{dragged, is_edge, snap_speed, RampDrag, MAX, MIN};
    let s = ui.s();
    let col = ui.th.zone_speed;
    let mut used = false;
    if !ui.inp.down[0] {
        ed.ramp_drag = None;
    }
    let (ctrl, shift, alt) = (ui.inp.mods.ctrl, ui.inp.mods.shift, ui.inp.mods.alt);
    // On the video clip of a group (its sound has the same zone), else on the clip.
    let ids: Vec<u64> = ed
        .clips
        .iter()
        .filter(|c| c.has_ramp() && (c.kind == TrackKind::Video || !ed.clips.iter().any(|o| c.link != 0 && o.link == c.link && o.kind == TrackKind::Video)))
        .map(|c| c.id)
        .collect();
    for id in ids {
        let Some(c) = ed.clip(id).cloned() else { continue };
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let fold = ed.fold(c.track);
        let (x0, x1) = (t2x(fold.edit(c.start)), t2x(fold.edit_end(c.end())));
        let t2x = |t: f64| t2x(fold.edit(t));
        let x2t = |x: i32| fold.play(x2t(x));
        let area = Rect::new(x0, lr.y, (x1 - x0).max(1), lr.h).intersect(&sec).intersect(&lanes);
        if area.w <= 0 || area.h <= 12 * s {
            continue;
        }
        let top = lr.y + 8 * s;
        let h = (lr.h - 16 * s).max(8);
        let mid = top + h / 2;
        let half = h as f64 / 2.0;
        let y_of = |sp: f64| (mid - (sp.max(1e-3).log2() / 4.0 * half) as i32).clamp(top, top + h);
        let sp_of = |y: i32| snap_speed(2f64.powf((mid - y) as f64 / half * 4.0).clamp(MIN, MAX));
        let map = c.speed_map();
        ui.c.push_clip(area);
        // Each second of footage: a tick along the top.
        let (ua, ub) = (c.in_point, c.src_end());
        let mut u = ua.ceil();
        let mut ticks = 0;
        while u < ub && ticks < 4000 {
            let x = t2x(c.start + map.tau_at(u));
            if x >= area.x && x <= area.right() {
                ui.c.vline(x, lr.y + 2 * s, lr.y + 6 * s, 1, with_alpha(col, 200));
            }
            u += 1.0;
            ticks += 1;
        }
        // The clip's own speed, and the zone's speed along it.
        let yb = y_of(c.speed);
        ui.c.hline(area.x, area.right(), yb, 1, with_alpha(col, 80));
        let step = (2 * s).max(1);
        let mut prev: Option<(i32, i32)> = None;
        let mut x = area.x;
        while x <= area.right() {
            let y = y_of(map.speed_at(map.src_at(x2t(x) - c.start)));
            ui.c.fill_rect(Rect::new(x, y.min(yb), step, (y - yb).abs().max(1)), with_alpha(col, 40));
            if let Some((px, py)) = prev {
                ui.c.line(px, py, x, y, s.max(1), col);
            }
            prev = Some((x, y));
            x += step;
        }
        ui.c.pop_clip();
        // Handles: the parts' middles, then the points (on top).
        let keys = c.ramp.clone();
        let n = keys.len();
        let kx = |k: usize| t2x(c.start + map.tau_at(keys[k].at));
        let mut spots: Vec<(u8, usize, i32, i32)> = Vec::new();
        for k in 0..n.saturating_sub(1) {
            let (xa, xb) = (kx(k), kx(k + 1));
            if xb - xa >= 28 * s {
                spots.push((1, k, (xa + xb) / 2, y_of(map.speed_at((keys[k].at + keys[k + 1].at) / 2.0))));
            }
        }
        for k in 0..n {
            // A step (two points on one moment): side by side, the speed
            // before it on the left, after it on the right.
            let same = |a: usize, b: usize| b < n && (keys[a].at - keys[b].at).abs() < 1e-9;
            let nudge = if k > 0 && same(k - 1, k) { 6 * s } else if same(k, k + 1) { -6 * s } else { 0 };
            spots.push((0, k, kx(k) + nudge, y_of(keys[k].speed)));
        }
        for (part, k, hx, hy) in spots {
            let hr = Rect::new(hx - 6 * s, hy - 6 * s, 12 * s, 12 * s);
            if !area.contains(hx.clamp(area.x, area.right() - 1), hy) || hx < area.x - 6 * s || hx > area.right() + 6 * s {
                continue;
            }
            let b = ui.behave(id_n(&format!("rz-{id}-{part}"), k), hr);
            let edge = part == 0 && is_edge(&keys, k, c.speed);
            let tip = match part {
                0 if edge => format!("Speed zone {}: drag to move it (Ctrl: its ramp moves along). Right-click for options, Alt+click for fine control", if k == 0 { "start" } else { "end" }),
                0 => format!("Speed point {}x: drag (Ctrl: only the speed, Shift: only the moment). Right-click for options, Alt+click for fine control", super::editor::fmt_speed(keys[k].speed)),
                _ => "This part of the speed zone: drag up = faster, down = slower (Ctrl: move it along). Right-click for options, Alt+click for fine control".to_string(),
            };
            ui.tip(hr, &tip);
            if b.hovered && ui.inp.pressed[0] && alt {
                // Fine control: the clip in the Inspector.
                ed.selected = ed.group_of(id);
                ed.ramp_drag = None;
                ui.st.active = 0;
                out.push(Action::ShowPanel(PanelId::Inspector));
                out.push(Action::Notify("The speed zone's points are in the Inspector: exact moments and speeds".into()));
                used = true;
                break;
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Adjust speed zone");
                ed.ramp_drag = Some(RampDrag { clip: id, part, idx: k, ctrl, shift, keys: keys.clone(), before: c.clone(), u0: c.src_at(x2t(ui.inp.mx)) });
            }
            if b.held && ed.ramp_drag.as_ref().is_some_and(|d| d.clip == id && d.part == part && d.idx == k) {
                if let Some(d) = ed.ramp_drag.clone() {
                    // The footage under the pointer: the clip's footage keeps its place on
                    // screen however the zone changes (ramp::Warp), so nothing shifts under
                    // the pointer. A point keeps where it was grabbed (a step's halves sit
                    // beside their moment).
                    let u = c.src_at(x2t(ui.inp.mx));
                    let u = match d.keys.get(d.idx) {
                        Some(k) if d.part == 0 => k.at + u - d.u0,
                        _ => u,
                    };
                    let nk = dragged(&d, u, sp_of(ui.inp.my));
                    if nk != c.ramp {
                        let _ = ed.set_ramp_now(id, nk);
                    }
                }
                ui.st.cursor = if part == 1 && !ctrl { Cursor::ResizeV } else { Cursor::Move };
            }
            if b.hovered && ui.inp.pressed[1] {
                ed.ramp_menu = Some((ui.inp.mx, ui.inp.my, id, k, part, x2t(ui.inp.mx)));
                used = true;
                break;
            }
            let hot = b.hovered || b.held;
            let fill = if hot { ui.th.clip_ink } else { col };
            if part == 1 {
                ui.c.fill_round_rect(Rect::new(hx - 7 * s, hy - 3 * s, 14 * s, 6 * s), 2 * s, fill);
            } else {
                let d = 5 * s;
                ui.c.fill_triangle([(hx, hy - d), (hx + d, hy), (hx - d, hy)], fill);
                ui.c.fill_triangle([(hx - d, hy), (hx + d, hy), (hx, hy + d)], fill);
            }
            // The speed, while dragging or pointing, and on parts with room.
            let label_it = hot || (part == 1 && keys.get(k).zip(keys.get(k + 1)).is_some_and(|(a, b)| (a.speed - b.speed).abs() < 1e-6));
            if label_it {
                let sp = if part == 0 { keys[k].speed } else { map.speed_at((keys[k].at + keys.get(k + 1).map_or(keys[k].at, |n| n.at)) / 2.0) };
                let label = format!("{}x", super::editor::fmt_speed(sp));
                let lw = ui.measure(&label) + 8 * s;
                let ly = if hy + 8 * s + ui.m.text_h() < area.bottom() { hy + 7 * s } else { hy - 9 * s - ui.m.text_h() };
                let lrr = Rect::new(hx - lw / 2, ly, lw, ui.m.text_h() + 2 * s);
                ui.c.push_clip(area);
                ui.c.fill_round_rect(lrr, 2 * s, with_alpha(0, 170));
                ui.text_center(lrr, &label, col);
                ui.c.pop_clip();
            }
        }
        if used {
            break;
        }
    }
    used
}

/// Ducks on audio tracks: a shaded dip with three handles - its start and end
/// at the top corners (with Ctrl: the fade in / out, on the floor) and its
/// level in the middle of the floor. Right-click a handle to remove the duck.
fn draw_ducks(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) -> bool {
    use crate::app::audio::LEVEL_RAMP;
    let s = ui.s();
    let col = ui.th.zone_volume;
    let mut used = false;
    if !ui.inp.down[0] {
        ed.duck_drag = None;
    }
    let ctrl = ui.inp.mods.ctrl;
    for ti in 0..ed.tracks.len() {
        if ed.tracks[ti].kind != TrackKind::Audio || ed.tracks[ti].ducks.is_empty() {
            continue;
        }
        let Some((lr, sec)) = geo.row(ti) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h <= 8 * s {
            continue;
        }
        // 0 dB at the top of the row, -40 dB at the bottom.
        // 0 dB a little below the top of the row (the clips' fade bumpers live up there).
        let (top, h) = (lr.y + 14 * s, (lr.h - 18 * s).max(1));
        // +12 dB at the top, 0 dB a little below, -40 dB at the bottom (a zone can raise or lower).
        let y_of = |db: f32| top + ((ZONE_MAX_DB - db).clamp(0.0, ZONE_SPAN) / ZONE_SPAN * h as f32) as i32;
        let db_of = |y: i32| ZONE_MAX_DB - ((((y - top) as f32 / h as f32) * ZONE_SPAN).clamp(0.0, ZONE_SPAN) * 2.0).round() / 2.0;
        let ducks = ed.tracks[ti].ducks.clone();
        for (k, d) in ducks.iter().enumerate() {
            let (xa, xb) = (t2x(d.start), t2x(d.end));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            let mid = (xa + xb) / 2;
            let fi = t2x(d.start + d.fade_in.max(LEVEL_RAMP)).min(mid);
            let fo = t2x(d.end - d.fade_out.max(LEVEL_RAMP)).max(mid);
            let yf = y_of(d.db);
            ui.c.push_clip(band);
            let shade = with_alpha(col, 50);
            ui.c.fill_rect(Rect::new(fi, top, (fo - fi).max(1), (yf - top).max(1)), shade);
            ui.c.fill_triangle([(xa, top), (fi, top), (fi, yf)], shade);
            ui.c.fill_triangle([(fo, top), (xb, top), (fo, yf)], shade);
            ui.c.line(xa, top, fi, yf, s.max(1), col);
            ui.c.line(fi, yf, fo, yf, s.max(1), col);
            ui.c.line(fo, yf, xb, top, s.max(1), col);
            ui.c.line(xa, top, xb, top, 1, with_alpha(col, 120));
            ui.c.pop_clip();
            let fades = ed.duck_drag.map(|g| g.3).unwrap_or(ctrl);
            let spots = [
                (0u8, if fades { (fi, yf) } else { (xa, top) }),
                (1, if fades { (fo, yf) } else { (xb, top) }),
                (2, ((fi + fo) / 2, yf)),
            ];
            for (part, (hx, hy)) in spots {
                let hr = Rect::new(hx - 6 * s, hy - 6 * s, 12 * s, 12 * s);
                if !band.contains(hx, hy.clamp(band.y, band.bottom() - 1)) {
                    continue;
                }
                let b = ui.behave(id_n(&format!("duck-{ti}-{part}"), k), hr);
                let tip = match (part, fades) {
                    (2, _) => format!("Volume zone {:+.1} dB: drag up / down (up to +12 dB). Right-click for its options.", d.db),
                    (0, false) => "Volume zone start: drag. Hold Ctrl for the fade in.".to_string(),
                    (1, false) => "Volume zone end: drag. Hold Ctrl for the fade out.".to_string(),
                    (0, true) => format!("Fade in {:.2} s: drag", d.fade_in),
                    _ => format!("Fade out {:.2} s: drag", d.fade_out),
                };
                ui.tip(hr, &tip);
                if b.held && ui.inp.pressed[0] {
                    ed.record_edit("Adjust volume zone");
                    ed.duck_drag = Some((ti, k, part, ctrl));
                }
                if b.held && ed.duck_drag.is_some_and(|g| g.0 == ti && g.1 == k && g.2 == part) {
                    let t = if ui.inp.mods.shift { x2t(ui.inp.mx).max(0.0) } else { ed.snap_frame(x2t(ui.inp.mx).max(0.0)) };
                    if let Some(dd) = ed.tracks[ti].ducks.get_mut(k) {
                        let len = dd.end - dd.start;
                        match (part, fades) {
                            (0, false) => dd.start = t.min(dd.end - 0.1),
                            (1, false) => dd.end = t.max(dd.start + 0.1),
                            (0, true) => dd.fade_in = (t - dd.start).clamp(0.0, (len - dd.fade_out).max(0.0)),
                            (1, true) => dd.fade_out = (dd.end - t).clamp(0.0, (len - dd.fade_in).max(0.0)),
                            _ => dd.db = db_of(ui.inp.my),
                        }
                        let len = dd.end - dd.start;
                        dd.fade_in = dd.fade_in.min(len);
                        dd.fade_out = dd.fade_out.min(len - dd.fade_in);
                    }
                    ui.st.cursor = if part == 2 { Cursor::ResizeV } else { Cursor::ResizeH };
                }
                if b.hovered && ui.inp.pressed[1] {
                    // Its options and shortcuts (deleting is one choice there).
                    ed.zone_menu = Some((ui.inp.mx, ui.inp.my, ti, k));
                    used = true;
                    break;
                }
                let hot = b.hovered || b.held;
                let fill = if hot { ui.th.clip_ink } else { col };
                if part == 2 {
                    ui.c.fill_round_rect(hr.shrink(s), 2 * s, fill);
                    if hot || xb - xa > 90 * s {
                        let label = format!("{:.1} dB", d.db);
                        let lw = ui.measure(&label) + 8 * s;
                        let lrr = Rect::new(hx - lw / 2, (hy + 8 * s).min(band.bottom() - ui.m.text_h() - 2 * s), lw, ui.m.text_h() + 2 * s);
                        ui.c.fill_round_rect(lrr, 2 * s, with_alpha(0, 170));
                        ui.text_center(lrr, &label, col);
                    }
                } else if fades {
                    ui.c.fill_triangle([(hx, hy - 6 * s), (hx + 6 * s, hy + 5 * s), (hx - 6 * s, hy + 5 * s)], fill);
                } else {
                    ui.c.fill_rect(Rect::new(hx - 2 * s, hy - 5 * s, 4 * s, 12 * s), fill);
                }
            }
            if used {
                break;
            }
            if ed.tracks[ti].ducks.len() != ducks.len() {
                break;
            }
        }
        ed.tracks[ti].ducks.sort_by(|x, y| x.start.total_cmp(&y.start));
    }
    used
}

/// Transition marks and audio effect signs on a clip.
fn clip_marks(ui: &mut Ui, ed: &Editor, c: &Clip, cr: Rect, t2x: &dyn Fn(f64) -> i32) {
    let s = ui.s();
    let half = 0.5 / ed.fps.max(1.0);
    let tcol = ui.th.mark_highlight;
    // A solid block over the cut (or at a lone edge) the height of the clip,
    // showing the transition itself half way through (between two stand-in
    // shots), labelled when there's room.
    let mark = |ui: &mut Ui, xa: i32, xb: i32, label: &str, kind: &str| {
        let r = Rect::new(xa, cr.y + s, (xb - xa).max(4 * s), (cr.h - 2 * s).max(8 * s));
        let (w, h) = ((r.w as usize).clamp(4, 96), (r.h as usize).clamp(4, 54));
        // Half way through; played over and over while the pointer is on it.
        let p = if ui.hover(r.intersect(&ui.c.clip())) {
            ui.st.animating = true;
            let t = crate::ui::anim_time();
            (t * 0.8).fract()
        } else {
            0.5
        };
        let px = super::effects_panel::transition_example(kind, p, w, h);
        ui.c.blit_scaled(r, &px, w, h);
        ui.c.stroke_rect(r, 1, with_alpha(tcol, 230));
        let lw = ui.measure(label) + 8 * s;
        if r.w > lw + 4 * s {
            let lr = Rect::new(r.cx() - lw / 2, r.y + (r.h - ui.m.text_h()) / 2 - s, lw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(lr, 2 * s, with_alpha(0, 170));
            ui.text_center(lr, label, tcol);
        }
    };
    let x0 = cr.x;
    let x1 = cr.right();
    if let Some(tr) = &c.tin {
        let w = t2x(c.start + tr.dur) - x0;
        let joined = ed.clips.iter().any(|p| p.kind == c.kind && p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half);
        if joined {
            mark(ui, x0 - w / 2, x0 + w / 2, tr.label(), &tr.kind);
        } else {
            mark(ui, x0, x0 + w, tr.label(), &tr.kind);
        }
    }
    if let Some(tr) = &c.tout {
        let w = x1 - t2x(c.end() - tr.dur);
        mark(ui, x1 - w, x1, tr.label(), &tr.kind);
    }
    // Keyframes: orange (normal) and blue (social) diamonds along the clip's foot.
    // Selected set (Area tool marquee) gets a light outline.
    {
        let d = (3 * s).max(2);
        let yk = cr.bottom() - d - 2 * s;
        let draw = |ui: &mut Ui, ed: &Editor, clip: u64, keys: &[super::compose::XfKey], social: bool, col: u32| {
            for k in keys {
                let t = c.t_at(k.src);
                if t < c.start - 1e-6 || t > c.end() + 1e-6 {
                    continue;
                }
                let xk = t2x(t);
                let sel = ed.key_is_selected(clip, social, k.src);
                let dd = if sel { d + s } else { d };
                let fill = if sel { crate::gfx::mix(col, ui.th.clip_ink, 90) } else { col };
                ui.c.fill_triangle([(xk, yk - dd), (xk + dd, yk), (xk - dd, yk)], fill);
                ui.c.fill_triangle([(xk - dd, yk), (xk + dd, yk), (xk, yk + dd)], fill);
                if sel {
                    ui.c.stroke_rect(Rect::new(xk - dd - s, yk - dd - s, (dd + s) * 2, (dd + s) * 2), s.max(1), ui.th.clip_ink);
                }
            }
        };
        draw(ui, ed, c.id, &c.keys, false, ui.th.keyframe);
        draw(ui, ed, c.id, &c.social_keys, true, ui.th.keyframe_social);
    }
    if c.kind == TrackKind::Video && (!c.vfx.is_empty() || !c.xf.is_identity() || !c.keys.is_empty() || !c.social_keys.is_empty()) {
        let tag = "fx";
        let tw = ui.measure(tag) + 8 * s;
        if cr.w > tw + 10 * s {
            let tr = Rect::new(x1 - tw - 3 * s, cr.y + 2 * s, tw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(tr, 2 * s, ui.th.tag_fx_video);
            ui.text_center(tr, tag, ui.th.clip_ink);
            ui.tip(tr, &c.vfx.summary().into_iter().chain(c.xf.summary()).collect::<Vec<_>>().join(", "));
        }
    }
    if c.kind == TrackKind::Audio && !c.afx.is_empty() {
        // Fades as slopes; "fx" in the corner.
        let shade = with_alpha(0, 110);
        let fi = t2x(c.start + c.afx.fade_in) - x0;
        if fi > 1 {
            ui.c.fill_triangle([(x0, cr.y), (x0 + fi, cr.y), (x0, cr.bottom())], shade);
            ui.c.line(x0, cr.bottom(), x0 + fi, cr.y, 1, ui.th.clip_ink);
        }
        let fo = x1 - t2x(c.end() - c.afx.fade_out);
        if fo > 1 {
            ui.c.fill_triangle([(x1 - fo, cr.y), (x1, cr.y), (x1, cr.bottom())], shade);
            ui.c.line(x1 - fo, cr.y, x1, cr.bottom(), 1, ui.th.clip_ink);
        }
        let tag = "fx";
        let tw = ui.measure(tag) + 8 * s;
        if cr.w > tw + 10 * s {
            let tr = Rect::new(x1 - tw - 3 * s, cr.y + 2 * s, tw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(tr, 2 * s, ui.th.tag_fx_audio);
            ui.text_center(tr, tag, ui.th.clip_ink);
        }
    }
}

/// Colour of an area: by kind when closed (reviewer's cuts always), green when kept.
fn area_col(q: &super::editor::areas::Area) -> u32 {
    use super::editor::areas::MarkKind;
    // Orange: found automatically (quiet times). Pink: a recommendation (open);
    // red: a confirmed cut (closed). Socials stay light blue; highlights yellow.
    match (q.kind, q.remove) {
        (MarkKind::Quiet, _) => crate::ui::theme::current().mark_quiet,
        (_, true) => crate::ui::theme::current().mark_should_cut,
        (_, false) => crate::ui::theme::current().mark_suggest,
    }
}

/// Stagger overlapping titles onto separate rows (same algorithm as Areas).
fn title_stagger_lanes(titles: &[super::titles::Title]) -> Vec<usize> {
    use super::editor::areas::{stagger_lanes, StaggerItem, StaggerKind};
    let items: Vec<StaggerItem> = titles
        .iter()
        .enumerate()
        .map(|(index, t)| StaggerItem {
            start: t.start,
            end: t.end,
            kind: StaggerKind::Cut,
            confirmed: false,
            index,
        })
        .collect();
    stagger_lanes(&items)
}

/// Titles banner under Areas: chrome + staggered title blocks (not a video track).
fn draw_titles_bar(
    ui: &mut Ui,
    ed: &mut Editor,
    lanes: Rect,
    bar: Rect,
    headers: Rect,
    t2x: &dyn Fn(f64) -> i32,
    x2t: &dyn Fn(i32) -> f64,
    out: &mut Vec<Action>,
) -> bool {
    if bar.h <= 0 || ed.titles.is_empty() {
        if !ui.inp.down[0] {
            ed.title_drag = None;
        }
        return false;
    }
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_rect(Rect::new(headers.x, bar.y, lanes.right() - headers.x, bar.h), th.lane_alt);
    ui.c.hline(headers.x, lanes.right(), bar.bottom() - 1, 1, th.border);
    draw_lane_height(ui, headers, bar, "tl-titles-pop", ed.titles_bar_exp);
    let label_x = headers.x + 22 * s;
    let label = Rect::new(label_x, bar.y, (headers.right() - label_x).max(0), bar.h);
    ui.text_left(label, &format!("Titles ({})", ed.titles.len()), th.text_dim);
    ui.tip(
        label,
        "Titles bar: overlapping titles stack on separate rows. Far-left Bar height shrinks or grows this banner. Double-click a title for the Title designer; right-click for more. Appears when the first title is added.",
    );
    if !ui.inp.down[0] && ed.title_drag.take().is_some() {
        let sel = ed.title_sel.and_then(|i| ed.titles.get(i).cloned());
        ed.titles.sort_by(|a, b| a.start.total_cmp(&b.start));
        ed.title_sel = sel.and_then(|t| ed.titles.iter().position(|x| *x == t));
    }
    let lane_of = title_stagger_lanes(&ed.titles);
    let n_rows = (lane_of.iter().copied().max().unwrap_or(0) + 1) as i32;
    if !ed.titles_bar_exp {
        // Minimized: thin coloured range lines per stagger row.
        let line_h = (3 * s).max(2).min((bar.h - 2).max(1));
        let gap = 1.max(s / 2);
        let step = ((line_h + gap).min(((bar.h - 2) / n_rows.max(1)).max(line_h))).max(line_h);
        ui.c.push_clip(Rect::new(lanes.x, bar.y, lanes.w, bar.h));
        for (i, t) in ed.titles.iter().enumerate() {
            let (xa, xb) = (t2x(t.start), t2x(t.end));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            let row = lane_of.get(i).copied().unwrap_or(0) as i32;
            let y = (bar.y + 1 + row * step).min(bar.bottom() - line_h);
            let a = xa.max(lanes.x);
            let w = (xb.min(lanes.right()) - a).max(2);
            ui.c.fill_rect(Rect::new(a, y, w, line_h), with_alpha(th.title_clip, 235));
        }
        ui.c.pop_clip();
        return false;
    }
    let row_h = ((bar.h - 2 * s) / n_rows.max(1)).max(10 * s);
    ui.c.push_clip(Rect::new(lanes.x, bar.y, lanes.w, bar.h));
    let (mut open, mut menu) = (None, None);
    let snap = |ed: &Editor, t: f64| if ui.inp.mods.shift { t.max(0.0) } else { ed.snap_frame(t.max(0.0)) };
    for i in 0..ed.titles.len() {
        let t = ed.titles[i].clone();
        let (xa, xb) = (t2x(t.start), t2x(t.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let row = lane_of.get(i).copied().unwrap_or(0) as i32;
        let ry = bar.y + s + row * row_h;
        let r = Rect::new(xa, ry, (xb - xa).max(6 * s), (row_h - s).max(8 * s).min(bar.bottom() - ry));
        let grab = (6 * s).min(r.w / 3);
        let sel = ed.title_sel == Some(i);
        for (part, pr) in [(0u8, Rect::new(r.x, r.y, grab, r.h)), (1, Rect::new(r.right() - grab, r.y, grab, r.h)), (2, Rect::new(r.x + grab, r.y, (r.w - 2 * grab).max(1), r.h))] {
            let b = ui.behave(id_n(&format!("title-{part}"), i), pr);
            if b.hovered {
                ui.st.cursor = if part == 2 { Cursor::Move } else { Cursor::ResizeH };
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Move title");
                ed.title_sel = Some(i);
                ed.selected.clear();
                ed.title_drag = Some((i, part, x2t(ui.inp.mx) - t.start));
                ed.banner_press = Some(ui.inp.mx);
                let now = std::time::Instant::now();
                if ed.title_click.is_some_and(|(k, at)| k == i && now.duration_since(at).as_millis() < 400) {
                    open = Some(i);
                    ed.title_click = None;
                } else {
                    ed.title_click = Some((i, now));
                }
            }
            let moved = ed.banner_press.is_some_and(|x| (ui.inp.mx - x).abs() > 3 * s);
            if b.held && moved && ed.title_drag.is_some_and(|d| d.0 == i && d.1 == part) {
                let off = ed.title_drag.map_or(0.0, |d| d.2);
                let x = x2t(ui.inp.mx);
                let (st, en) = (ed.titles[i].start, ed.titles[i].end);
                match part {
                    0 => ed.titles[i].start = snap(ed, x).min(en - 0.2),
                    1 => ed.titles[i].end = snap(ed, x).max(st + 0.2),
                    _ => {
                        let ns = snap(ed, x - off);
                        ed.titles[i].start = ns;
                        ed.titles[i].end = ns + (en - st);
                    }
                }
            }
            if b.hovered && ui.inp.pressed[1] {
                menu = Some((ui.inp.mx, ui.inp.my, i));
                ed.title_sel = Some(i);
            }
        }
        let col = th.title_clip;
        ui.c.fill_round_rect(r, 3 * s, with_alpha(col, if sel { 250 } else { 205 }));
        ui.c.stroke_rect(r, if sel { 2 * s } else { 1 }, if sel { th.clip_ink } else { with_alpha(0, 170) });
        ui.c.fill_rect(Rect::new(r.x + 2 * s, r.y + r.h / 3, s.max(1), r.h / 3), with_alpha(0xFF_FFFF, 160));
        ui.c.fill_rect(Rect::new(r.right() - 3 * s, r.y + r.h / 3, s.max(1), r.h / 3), with_alpha(0xFF_FFFF, 160));
        if r.w > 24 * s {
            ui.c.push_clip(r.shrink(grab).intersect(&bar));
            ui.text_left(Rect::new(r.x + grab + 2 * s, r.y, r.w - 2 * grab, r.h), &format!("T  {}", ed.titles[i].label()), th.clip_ink);
            ui.c.pop_clip();
        }
        ui.tip_hot(
            r,
            &format!(
                "Title: {} - drag to move, edges to trim, double-click to change it in the Title designer, right-click for more, Delete removes it",
                ed.titles[i].label()
            ),
        );
    }
    ui.c.pop_clip();
    if let Some(i) = open {
        ed.title_drag = None;
        out.push(Action::OpenTitleDesigner(Some(i)));
    }
    if menu.is_some() {
        ed.title_menu = menu;
        return true;
    }
    false
}

/// Areas bar under the ruler: chrome + staggered Social / Highlight / cut-quiet-review rows.
fn draw_areas_bar(
    ui: &mut Ui,
    ed: &mut Editor,
    lanes: Rect,
    ruler: Rect,
    bar: Rect,
    headers: Rect,
    t2x: &dyn Fn(f64) -> i32,
    x2t: &dyn Fn(i32) -> f64,
    pxps: f64,
    out: &mut Vec<Action>,
) -> bool {
    use super::editor::areas::{stagger_lanes, StaggerKind};
    if bar.h <= 0 {
        ed.area_drag = None;
        return false;
    }
    let th = ui.th;
    let s = ui.s();
    let row_h = 18 * s;
    // Continuous bar chrome (pop-out control already claimed hits earlier).
    ui.c.fill_rect(Rect::new(headers.x, bar.y, lanes.right() - headers.x, bar.h), th.lane_alt);
    ui.c.hline(headers.x, lanes.right(), bar.bottom() - 1, 1, th.border);
    // After chrome fill so Bar height chevrons stay visible (hit claimed earlier).
    draw_lane_height(ui, headers, bar, "tl-bar-pop", ed.areas_bar_exp);
    let label_x = headers.x + 22 * s;
    let n = ed.areas.len() + ed.highlights.len() + ed.shots.len();
    ui.text_left(Rect::new(label_x, bar.y, (headers.right() - label_x).max(0), bar.h), &format!("Areas ({n})"), th.text_dim);
    ui.tip(
        Rect::new(label_x, bar.y, (headers.right() - label_x).max(0), bar.h),
        "Areas bar: Socials, Highlights, and cut / quiet / review. Overlapping markers stagger so each stays visible (confirmed quiet + recommended cuts stay linked). Toolbar chips hide kinds or the whole bar. Far-left Bar height shrink / grow keeps thin range lines and track marks when shrunk. Double-click an area banner for the Areas panel.",
    );
    // Track tints / ruler flags always (expanded banners are optional).
    draw_area_track_and_ruler(ui, ed, lanes, ruler, bar, t2x);
    if !ed.areas_bar_exp {
        // Minimized: chrome + Bar height control + thin range lines (no full strips / hits).
        draw_minimized_area_lines(ui, ed, bar, lanes, t2x);
        return false;
    }
    let items = ed.areas_stagger_items();
    if items.is_empty() {
        return false;
    }
    let lane_of = stagger_lanes(&items);
    let y0 = bar.y + 2 * s;
    // Track tints / ruler flags for cut-quiet-review still drawn once via draw_areas.
    let area_indices: Vec<usize> = items
        .iter()
        .filter(|it| matches!(it.kind, StaggerKind::Quiet | StaggerKind::Cut | StaggerKind::Review))
        .map(|it| it.index)
        .collect();
    let mut area_rclick = false;
    if !area_indices.is_empty() {
        // Full stagger height so banners can sit on their assigned lanes.
        let depth = (lane_of.iter().copied().max().unwrap_or(0) + 1) as i32;
        let row = Rect::new(lanes.x, y0, lanes.w, depth * row_h);
        area_rclick = draw_areas(ui, ed, lanes, bar, row, t2x, x2t, pxps, out, &items, &lane_of);
    }
    // Socials / highlights: one band per assigned lane (only that item's id).
    for (it, &lane) in items.iter().zip(&lane_of) {
        let band = Rect::new(lanes.x, y0 + lane as i32 * row_h, lanes.w, row_h);
        match it.kind {
            StaggerKind::Social => {
                if let Some(id) = ed.shots.get(it.index).map(|s| s.id) {
                    shot_strips(ui, ed, band, lanes, t2x, x2t, out, Some(&[id]));
                }
            }
            StaggerKind::Highlight => {
                if let Some(id) = ed.highlights.get(it.index).map(|h| h.id) {
                    highlight_strips(ui, ed, band, lanes, t2x, x2t, out, Some(&[id]));
                }
            }
            StaggerKind::Quiet | StaggerKind::Cut | StaggerKind::Review => {}
        }
    }
    area_rclick
}

/// Cut / quiet / review banners and handles inside the Areas-bar stagger stack.
/// Tracks below still get a tint / hatch and the ruler still shows flags.
/// Double-click a banner body: Areas dock field only (never Captions / Transcript).
fn draw_areas(
    ui: &mut Ui,
    ed: &mut Editor,
    lanes: Rect,
    bar: Rect,
    row: Rect,
    t2x: &dyn Fn(f64) -> i32,
    x2t: &dyn Fn(i32) -> f64,
    pxps: f64,
    out: &mut Vec<Action>,
    stagger: &[super::editor::areas::StaggerItem],
    lane_of: &[usize],
) -> bool {
    use super::editor::areas::{AreaPart, MarkKind, StaggerKind};
    if ed.areas.is_empty() || row.h <= 0 {
        ed.area_drag = None;
        return false;
    }
    let mut rclick = false;
    let s = ui.s();
    let pad = 2 * s;
    let row_h = 18 * s;
    let strip_h = (row_h - 2 * pad).max(12 * s);
    let grab = 4 * s;
    let area_lane = |i: usize| -> i32 {
        stagger
            .iter()
            .zip(lane_of.iter())
            .find(|(it, _)| matches!(it.kind, StaggerKind::Quiet | StaggerKind::Cut | StaggerKind::Review) && it.index == i)
            .map(|(_, &l)| l as i32)
            .unwrap_or(0)
    };
    let strip_box = |i: usize, xa: i32, xb: i32| {
        let top = row.y + area_lane(i) * row_h + pad;
        Rect::new(xa, top, xb - xa, strip_h)
    };
    // Track / ruler marks are drawn once in draw_areas_bar (including when shrunk).
    let tracks = Rect::new(lanes.x, bar.bottom(), lanes.w, (lanes.bottom() - bar.bottom()).max(0));
    // Banners inside the bar: interaction first (the bin wins), then drawing.
    let snap = if ed.snapping && !ui.inp.mods.shift { ed.view.snap_px * s as f64 / pxps } else { 0.0 };
    let mut toggle = None;
    let mut select = None;
    let mut delete = None;
    let mut hot: Option<(usize, AreaPart)> = None;
    let mut bin_hot = None;
    let n = ed.areas.len();
    for i in 0..n {
        let q = ed.areas[i].clone();
        let (sa, sb) = (t2x(q.start), t2x(q.end));
        if sb - sa < 6 * s || sb < lanes.x || sa > lanes.right() {
            continue;
        }
        let strip = strip_box(i, sa.max(lanes.x), sb.min(lanes.right())).intersect(&row);
        // An editor's recommendation: a pencil to write its note.
        if q.kind == MarkKind::Review && strip.w >= 70 * s {
            let pen = Rect::new(strip.right() - grab - 31 * s, strip.y, 14 * s, strip.h) .intersect(&row);
            let b = ui.behave(id_n("area-pen", i), pen);
            ui.tip(pen, "Write a short note on this recommendation");
            if b.hovered {
                ui.st.cursor = Cursor::Hand;
                bin_hot = Some(i);
            }
            if b.clicked {
                let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
                f.set(&q.label);
                f.select_all();
                ed.area_note = Some((i, f));
            }
        }
        if strip.w >= 40 * s {
            let bin = Rect::new(strip.right() - grab - 15 * s, strip.y, 14 * s, strip.h) .intersect(&row);
            let b = ui.behave(id_n("area-bin", i), bin);
            ui.tip(bin, "Delete this area (a deleted quiet area won't come back when you find quiet times again)");
            if b.hovered {
                bin_hot = Some(i);
                ui.st.cursor = Cursor::Hand;
            }
            if b.clicked {
                delete = Some(i);
            }
        }
        // Size handles are always live (Areas bar is separate from clips; can
        // be minimized). Body click still toggles keep/cut; Ctrl+drag moves.
        for (part, r) in [
            (AreaPart::Start, strip_box(i, sa - grab, sa + grab)),
            (AreaPart::End, strip_box(i, sb - grab, sb + grab)),
            (AreaPart::Body, strip_box(i, sa + grab, sb - grab)),
        ] {
            let r = r .intersect(&row);
            if r.w <= 0 {
                continue;
            }
            let wid = id_n(match part {
                AreaPart::Start => "area-a",
                AreaPart::End => "area-b",
                AreaPart::Body => "area-m",
            }, i);
            let b = ui.behave(wid, r);
            if bin_hot != Some(i) {
                ui.tip(r, match part {
                    AreaPart::Body if q.remove => "Closed flag: cut when playing and exporting. Click to keep it; double-click for the Areas field; Alt+click for the Inspector; Ctrl+drag to move; right-click for more.",
                    AreaPart::Body => "Open flag: kept. Click to cut it; double-click for the Areas field; Alt+click for the Inspector; Ctrl+drag to move; right-click for more.",
                    _ => "Drag to change the area's time",
                });
            }
            if (b.hovered || b.held) && bin_hot != Some(i) {
                hot = Some((i, part));
                ui.st.cursor = match part {
                    AreaPart::Body if ui.inp.mods.ctrl => Cursor::Move,
                    AreaPart::Body => Cursor::Hand,
                    _ => Cursor::ResizeH,
                };
            }
            if b.held && ui.inp.pressed[0] && part == AreaPart::Body {
                ed.banner_press = Some(ui.inp.mx);
            }
            if b.held && ui.inp.pressed[0] && (part != AreaPart::Body || ui.inp.mods.ctrl) {
                ed.begin_area_drag(i, part, x2t(ui.inp.mx));
            }
            if b.held && ed.area_drag.as_ref().is_some_and(|d| d.index == i && d.part == part) {
                ed.drag_area_to(x2t(ui.inp.mx), snap);
            }
            let stayed = ed.banner_press.is_none_or(|x0| (ui.inp.mx - x0).abs() <= 4 * s);
            if b.clicked && part == AreaPart::Body && stayed && !ed.area_drag.as_ref().is_some_and(|d| d.moved) {
                if ui.inp.mods.alt {
                    select = Some(i);
                } else {
                    let now = std::time::Instant::now();
                    let dbl = matches!(ed.last_area_click, Some((j, t)) if j == i && now.duration_since(t).as_millis() < 450);
                    ed.last_area_click = Some((i, now));
                    if dbl {
                        // Areas field only — never Captions window / Transcript.
                        out.push(Action::TogglePanel(PanelId::Areas));
                        ed.last_area_click = None;
                    } else {
                        toggle = Some(i);
                    }
                }
            }
            // Right-click the banner: the area's menu (flag, transition, sound...).
            if b.hovered && ui.inp.pressed[1] && !rclick {
                ed.area_menu = Some((ui.inp.mx, ui.inp.my, i));
                rclick = true;
            }
        }
    }
    if !ui.inp.down[0] && ed.area_drag.is_some() {
        ed.end_area_drag();
    }
    if let Some(i) = delete {
        ed.delete_area(i);
        return rclick;
    }
    if let Some(i) = toggle {
        ed.toggle_area(i);
    }
    if let Some(i) = select {
        ed.select_area(i);
    } else if ui.inp.pressed[0] && (bar.contains(ui.inp.mx, ui.inp.my) || tracks.contains(ui.inp.mx, ui.inp.my)) && hot.is_none() && bin_hot.is_none() {
        // A press anywhere else on the timeline lets go of the area.
        ed.area_sel = None;
    }
    let sel_area = ed.selected_area();
    let active = ed.area_drag.as_ref().map(|d| (d.index, d.part));
    ui.c.push_clip(row);
    for (i, q) in ed.areas.iter().enumerate() {
        let (sa, sb) = (t2x(q.start), t2x(q.end));
        if sb - sa < 6 * s || sb < lanes.x || sa > lanes.right() {
            continue;
        }
        let col = area_col(q);
        let strip = strip_box(i, sa.max(lanes.x), sb.min(lanes.right())).intersect(&row);
        // Dark body with the flag's colour as the border: white text stays readable.
        ui.c.fill_round_rect(strip, 3 * s, with_alpha(col, if q.remove { 255 } else { 190 }));
        ui.c.fill_round_rect(strip.shrink(s), 2 * s, with_alpha(0, 150));
        ui.c.stroke_rect(strip, 1, with_alpha(0, 190));
        let what = q.kind.what();
        let who = if q.kind == MarkKind::Review && !q.label.is_empty() { format!(" - {}", q.label) } else { String::new() };
        let label = match (q.remove, q.kind) {
            (true, MarkKind::Review) => format!("cut agreed{who}"),
            (false, MarkKind::Review) => format!("suggested cut{who}"),
            (true, _) => format!("cut {what} {:.1}s", q.end - q.start),
            (false, _) => format!("kept {what}"),
        };
        let pen_room = if q.kind == MarkKind::Review && strip.w >= 70 * s { 16 * s } else { 0 };
        if pen_room > 0 {
            // A pencil: a slanted stroke with a tip.
            let pr = Rect::new(strip.right() - grab - 31 * s, strip.y, 14 * s, strip.h);
            let ink = with_alpha(ui.th.clip_ink, 220);
            ui.c.line(pr.x + 3 * s, pr.bottom() - 4 * s, pr.right() - 4 * s, pr.y + 3 * s, (s + s / 2).max(1), ink);
            ui.c.fill_rect(Rect::new(pr.x + 2 * s, pr.bottom() - 4 * s, 2 * s, 2 * s), ink);
        }
        if strip.w > 50 * s {
            let room = Rect::new(strip.x + 8 * s, strip.y, strip.w - 30 * s - pen_room, strip.h);
            ui.c.push_clip(room .intersect(&row));
            ui.text_center(room, &label, ui.th.clip_ink);
            ui.c.pop_clip();
        }
        if strip.w >= 40 * s {
            let bin = Rect::new(strip.right() - grab - 15 * s, strip.y, 14 * s, strip.h);
            if bin_hot == Some(i) {
                ui.c.fill_round_rect(bin.shrink_xy(0, s), 2 * s, ui.th.mark_area_hot);
            }
            let ink = if bin_hot == Some(i) { ui.th.clip_ink } else { with_alpha(ui.th.clip_ink, 220) };
            draw_trash_can(ui, bin, ink);
        }
        // Its own transition: a lit bow tie on the banner's trailing edge.
        if let Some(t) = &q.tr {
            let bx = Rect::new(sa.max(lanes.x) + 2 * s, strip.y + (strip.h - 13 * s) / 2, 18 * s, 13 * s) .intersect(&row);
            if bx.w > 4 * s {
                let ink = if q.remove { ui.th.mark_highlight } else { with_alpha(ui.th.mark_highlight, 110) };
                ui.c.fill_round_rect(bx, 3 * s, with_alpha(0, 190));
                ui.c.line(bx.x + 3 * s, bx.y + 3 * s, bx.right() - 3 * s, bx.bottom() - 3 * s, 1, ink);
                ui.c.line(bx.x + 3 * s, bx.bottom() - 3 * s, bx.right() - 3 * s, bx.y + 3 * s, 1, ink);
                ui.c.stroke_rect(bx, 1, ink);
                let mut tip = format!("{} ({:.2} s) on this cut", t.label(), t.dur);
                if let Some(snd) = &t.sound {
                    let sr = Rect::new(bx.right() + s, bx.y, 13 * s, 13 * s) .intersect(&row);
                    if sr.w > 0 {
                        ui.icon(sr, Icon::Speaker, ink);
                    }
                    tip.push_str(&format!(", sound {snd} ({:+.0} dB)", t.sound_db));
                }
                tip.push_str(". Right-click the banner to change it.");
                ui.tip(Rect::new(bx.x, bx.y, bx.w + 14 * s, bx.h), &tip);
            }
        }
        if sel_area == Some(i) {
            ui.c.stroke_rect(strip.shrink(-s), 2 * s, ui.th.clip_ink);
        }
        // Size handles always drawn (with times under the bar).
        for (x, part, t) in [(sa, AreaPart::Start, q.start), (sb, AreaPart::End, q.end)] {
            let h = hot == Some((i, part)) || active == Some((i, part));
            let w = if h { 7 * s } else { 5 * s };
            let gr = Rect::new(x - w / 2, strip.y - s, w, strip.h + 2 * s) .intersect(&row);
            ui.c.fill_rect(gr, if h { ui.th.clip_ink } else { col });
            ui.c.stroke_rect(gr, 1, with_alpha(0, 220));
            let tc = short_tc(t, ed.fps);
            let tw = ui.measure(&tc) + 8 * s;
            let tx = if part == AreaPart::Start { x - tw - 3 * s } else { x + 3 * s };
            // Times just under the bar into the tracks (still readable).
            let tr = Rect::new(tx, bar.bottom() + s, tw, ui.m.text_h() + 2 * s);
            if tr.bottom() <= lanes.bottom() {
                ui.c.fill_round_rect(tr, 2 * s, with_alpha(0, 190));
                ui.text_center(tr, &tc, ui.th.clip_ink);
            }
        }
    }
    ui.c.pop_clip();
    // The recommendation note being typed, over its banner (Enter keeps it, Escape leaves it).
    if let Some((i, mut f)) = ed.area_note.take() {
        if let Some(q) = ed.areas.get(i).cloned() {
            let (sa, sb) = (t2x(q.start), t2x(q.end));
            let w = (sb - sa).max(220 * s).min(lanes.w);
            let x = sa.max(lanes.x).min(lanes.right() - w);
            let fr = strip_box(i, x, x + w).intersect(&row);
            let ev = f.ui(ui, fr, "A short note (Enter keeps it)");
            if ev.enter {
                let note: String = f.text.trim().to_string();
                if note != q.label {
                    ed.record_edit("Recommendation note");
                    ed.areas[i].label = note;
                }
            } else if f.focused {
                ed.area_note = Some((i, f));
            }
        }
    }
    rclick
}

/// The Inspector for area `i`: what it is, kept or cut, its time (frame by
/// frame), its note and transition, removing it. Returns the y under it.
pub(crate) fn area_inspector(ui: &mut Ui, ed: &mut Editor, i: usize, r: Rect, kx: i32, kw: i32, mut y: i32) -> i32 {
    use super::editor::areas::MarkKind;
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let q = ed.areas[i].clone();
    let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
    ui.c.fill_rect(hr, th.panel_header);
    ui.c.fill_rect(Rect::new(hr.x, hr.y, 4 * s, hr.h), area_col(&q));
    let what = match q.kind {
        MarkKind::Review => "editor's recommendation".to_string(),
        k => k.what().to_string(),
    };
    ui.text_left(hr.shrink_xy(ui.m.pad + 4 * s, 0), &format!("Area: {what}"), th.text);
    y += hr.h + 4 * s;
    let lw = 90 * s;
    let row = |ui: &mut Ui, y: i32, label: &str| ui.text_left(Rect::new(kx, y, lw, rh), label, th.text_dim);
    // Kept or cut.
    row(ui, y, "On playback");
    let mut cx = kx + lw;
    for (cut, label, tip) in [(false, "Kept", "It plays (an open flag)"), (true, "Cut", "Cut when playing and exporting (a closed flag)")] {
        let w = super::timeline_popups::chip_w(ui, label);
        // (On the next line when the panel is narrow.)
        if cx + w > kx + kw && cx > kx + lw {
            cx = kx + lw;
            y += rh + 4 * s;
        }
        let cr = Rect::new(cx, y, w, rh);
        ui.tip(cr, tip);
        if super::timeline_popups::chip(ui, id_n("insp-area-cut", cut as usize), cr, label, q.remove == cut) && q.remove != cut {
            ed.toggle_area(i);
        }
        cx += w + 4 * s;
    }
    y += rh + 4 * s;
    // Its time: a frame at a time either way (the length follows).
    let frame = 1.0 / ed.fps.max(1.0);
    let mut span = None;
    for (k, label, t) in [(0usize, "Starts", q.start), (1, "Ends", q.end)] {
        row(ui, y, label);
        let bw = 24 * s;
        let minus = Rect::new(kx + lw, y, bw, rh);
        let val = Rect::new(minus.right() + 4 * s, y, (kw - lw - 2 * bw - 8 * s).max(40 * s), rh);
        let plus = Rect::new(val.right() + 4 * s, y, bw, rh);
        ui.c.fill_round_rect(val, 3 * s, th.panel_alt);
        ui.text_center(val, &ed.timecode(t), th.text);
        ui.tip(minus, "A frame earlier");
        ui.tip(plus, "A frame later");
        let d = if ui.button(id_n("insp-area-m", k), minus, "-") {
            -frame
        } else if ui.button(id_n("insp-area-p", k), plus, "+") {
            frame
        } else {
            0.0
        };
        if d != 0.0 {
            span = Some(if k == 0 { (q.start + d, q.end) } else { (q.start, q.end + d) });
        }
        y += rh + 4 * s;
    }
    if let Some((a, b)) = span {
        ed.set_area_span(i, a, b);
    }
    row(ui, y, "Length");
    ui.text_left(Rect::new(kx + lw, y, kw - lw, rh), &format!("{:.2} s", q.end - q.start), th.text);
    y += rh + 4 * s;
    if q.kind == MarkKind::Review {
        row(ui, y, "Note");
        let note = if q.label.is_empty() { "Write a note...".to_string() } else { q.label.clone() };
        if ui.button(id("insp-area-note"), Rect::new(kx + lw, y, kw - lw, rh), &note) {
            let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
            f.set(&q.label);
            f.select_all();
            ed.area_note = Some((i, f));
        }
        y += rh + 4 * s;
    }
    row(ui, y, "Transition");
    let tl = q.tr.as_ref().map(|t| t.label().to_string()).unwrap_or_else(|| "As set for all cuts".into());
    let tb = Rect::new(kx + lw, y, kw - lw, rh);
    ui.tip(tb, "The transition where this area's cut joins (its menu: transition, sound and more)");
    if ui.button(id("insp-area-tr"), tb, &format!("{tl}  v")) {
        ed.area_menu = Some((tb.x, tb.bottom(), i));
    }
    y += rh + 6 * s;
    if ui.button(id("insp-area-rm"), Rect::new(kx, y, 160 * s, rh), "Remove the area") {
        ed.delete_area(i);
        ed.area_sel = None;
    }
    y + rh + 10 * s
}

/// A square toggle with an icon (the flat look's timeline switches): the
/// toggles' face, the icon in its text colour.
fn icon_chip(ui: &mut Ui, wid: u64, r: Rect, icon: Icon, on: bool) -> bool {
    let b = ui.press(wid, r);
    let col = ui.chip_face(r, ui.radius(), on, b.hovered);
    let s = ui.s();
    ui.icon(r.shrink(s), icon, col);
    b.clicked
}

/// A tool was used with the mouse: back to Select, unless Alt was held or
/// Preferences say to keep tools (then Alt puts Select back).
fn tool_used(ed: &mut Editor, alt: bool) {
    if ed.tool != Tool::Select && ed.tool_keep == alt {
        (ed.tool, ed.tool_alt) = (Tool::Select, false);
    }
}
