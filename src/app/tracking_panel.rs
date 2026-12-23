// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Subject / tracking panel, laid out as the steps of making a track:
//! box it, track it, shape what it drives, use it. A strip of the four steps
//! says which one is next and what to do there.
//!
//! The subject's clip at the playhead shows on the panel's own preview,
//! where boxes are dragged around subjects or points clicked (several per
//! clip; the panel works on one at a time). Each tracked path is drawn over
//! it (green where the tracker was sure, orange where unsure, red where it
//! lost the subject), live while tracking; dragging a subject's marker
//! corrects its path there. Under the picture: the zoom over the clip (for
//! Vertical / Zoom; orange where it eases in and out, handles to drag the
//! easing, a dashed line as far as it zooms and stays clear) and how sure the
//! track was.
//!
//! Right under the picture, a scrubber over the clip: markers ticked on it,
//! Socials and areas under it, and the range (if any) a band locked at both
//! ends: the scrubber stops there unless Alt is held, and comes back inside
//! when Alt is let go. It snaps to markers, Socials, areas and the range.
//!
//! The settings come in cards: Follow (the subject, what it drives), Range
//! (a Social, an area, or between two markers / chapters: tracking and the
//! framing keep inside it), Framing (Vertical / Zoom: zoom from start to end,
//! easing in and out or locking straight on, clarity, which keys it writes,
//! lead room) and Feel (ready-made feels, fine tuning on request). A framing
//! is written again as its settings change.
//! Start here / End here make the framing start or end at the playhead, eased
//! from / to the picture around it.
//!
//! The preview shows the framing that following gives (only here: the
//! program monitor shows nothing but the picture): the part a vertical 9:16
//! crop or a zoom keeps (the rest dimmed), lines at the edges the frame moves
//! away from with the direction and how far, and how much the kept part is
//! enlarged.

use super::editor::{Clip, Editor};
use super::menu::Action;
use super::track::{FramePlan, Subject, TrackRange, CLARITY, FEELS};
use super::tracker::{TrackPt, LOST};
use crate::gfx::{with_alpha, Rect};
use crate::ui::{id, id_n, Icon, ScrubLook, Ui};

/// A look's colour by how sure the tracker was.
fn sure_col(ui: &Ui, sure: f32) -> u32 {
    if sure < LOST {
        ui.th.warn_text
    } else if sure < 0.6 {
        ui.th.orange
    } else {
        ui.th.accent
    }
}

/// The framing a drive gives: 1 a vertical 9:16 crop, 2 a zoom, 0 none.
fn frame_kind(drive: u8) -> u8 {
    match drive {
        2 => 1,
        4 => 2,
        _ => 0,
    }
}

/// Width of the value box in a stepper.
fn val_w(ui: &Ui) -> i32 {
    50 * ui.s()
}

/// Width of a [-] value [+] stepper.
fn stepper_w(ui: &Ui) -> i32 {
    2 * ui.m.row_h + val_w(ui) + 4 * ui.s()
}

/// A [-] value [+] stepper at (x, y), the value in `col`; returns -1, 0 or +1.
fn stepper(ui: &mut Ui, wid: &str, x: i32, y: i32, val: &str, col: u32, tip: &str) -> i32 {
    let (s, rh) = (ui.s(), ui.m.row_h);
    let mb = Rect::new(x, y, rh, rh);
    let vb = Rect::new(mb.right() + 2 * s, y, val_w(ui), rh);
    let pb = Rect::new(vb.right() + 2 * s, y, rh, rh);
    ui.tip(Rect::new(x, y, pb.right() - x, rh), tip);
    ui.text_center(vb, val, col);
    let (m, p) = (ui.button(id_n(wid, 0), mb, "-"), ui.button(id_n(wid, 1), pb, "+"));
    p as i32 - m as i32
}

/// The steps of making a track.
const STEPS: [&str; 4] = ["Box it", "Track", "Shape", "Use it"];

/// The step to do now (0..3; 4 when all are done).
fn step_of(ed: &Editor, base: Option<&Clip>, active: Option<&Subject>, kind: u8) -> usize {
    let (Some(b), Some(a)) = (base, active) else { return 0 };
    if a.path.len() < 2 {
        return 1;
    }
    if kind == 0 {
        return 4;
    }
    let written = ed.clip(b.id).is_some_and(|c| if ed.track_to_edit && kind == 2 { !c.keys.is_empty() } else { !c.social_keys.is_empty() });
    if written { 4 } else { 2 }
}

/// What to do at `step` (said under the steps).
fn hint_of(ed: &Editor, has_base: bool, step: usize, kind: u8) -> String {
    match step {
        0 if !has_base => "Select the video clip with the person or thing to follow on the timeline".into(),
        0 => "Drag a box around who or what to follow on the picture (a click follows a point)".into(),
        1 if ed.track_range.is_some() => "Track both ways follows it through the range; Forward / Back go from the playhead to its ends".into(),
        1 => "Track both ways follows it through the whole clip; Forward / Back go from the playhead".into(),
        2 => "Shape the framing below (zoom, easing, clarity), then Apply".into(),
        _ if kind == 0 => "It follows. Drag the marker on the picture where it slips; Apply writes the path again".into(),
        _ if ed.track_to_edit && kind == 2 => "The zoom is in the edit: changes below show straight away. Start here / End here limit it".into(),
        _ => "Blue keys written: export a Social (or a social area) to use them. Changes below show straight away".into(),
    }
}

/// The cards of settings.
#[derive(Clone, Copy, PartialEq)]
enum Card {
    Follow,
    Range,
    Framing,
    Feel,
}

impl Card {
    fn title(self) -> &'static str {
        match self {
            Card::Follow => "Follow",
            Card::Range => "Range",
            Card::Framing => "Framing",
            Card::Feel => "Feel",
        }
    }

    /// Its row labels (`narrow`: the Framing card's start / end and in / out on rows of their own).
    fn labels(self, narrow: bool) -> &'static [&'static str] {
        match self {
            Card::Follow => &["Subject", "Drives"],
            Card::Range => &["Keep to", "From", "To"],
            Card::Framing if narrow => &["Start zoom", "End zoom", "Ease in", "Ease out", "Clarity", "Writes to"],
            Card::Framing => &["Zoom", "Ease", "Clarity", "Writes to"],
            Card::Feel => &["Feel", "Smoothness", "Still zone", "Search", "Looks / s"],
        }
    }

    /// Rows it has now.
    fn rows(self, ed: &Editor, kind: u8, narrow: bool, base: Option<&Clip>) -> i32 {
        match self {
            Card::Follow => 2,
            Card::Range => 2 + if matches!(ed.panel_range(base.map(|b| b.id)), Some(TrackRange::Marks(..))) { 2 } else { 0 },
            Card::Framing => 6 + (kind == 2) as i32 + if narrow { 2 } else { 0 },
            Card::Feel => 3 + if ed.track_tune { 4 } else { 0 },
        }
    }
}

/// Width the Framing card's two-stepper rows (zoom from / to, ease in / out) need.
fn framing_pairs_w(ui: &Ui) -> i32 {
    let s = ui.s();
    (2 * stepper_w(ui) + ui.measure("to") + 12 * s).max(2 * stepper_w(ui) + ui.measure("in") + ui.measure("out") + 20 * s)
}

/// Whether the Framing card stacks its pairs in a body `w` wide.
fn framing_narrow(ui: &Ui, w: i32) -> bool {
    label_col(ui, Card::Framing, false) + framing_pairs_w(ui) > w
}

/// The panel's subjects on clip `base`: (id, name, tracked).
fn subjects_of(ed: &Editor, base: u64) -> Vec<(u64, String, bool)> {
    ed.subjects.iter().filter(|q| q.clip == base).map(|q| (q.id, q.name.clone(), q.path.len() >= 2)).collect()
}

/// Width of a card's label column and its controls.
fn card_w(ui: &Ui, ed: &Editor, card: Card, base: Option<&Clip>) -> (i32, i32) {
    let s = ui.s();
    let rh = ui.m.row_h;
    let label_w = label_col(ui, card, false);
    let btn = |t: &str| ui.measure(t) + 16 * s;
    let ctrl = match card {
        Card::Follow => {
            let names = base.map(|b| subjects_of(ed, b.id)).unwrap_or_default();
            let longest = names.iter().map(|(_, n, _)| n.as_str()).max_by_key(|n| ui.measure(n)).unwrap_or("Subject 1");
            let subj = crate::ui::form::select_w(ui, longest, 160 * s) + 4 * s + btn("New") + 4 * s + btn("Remove");
            subj.max(crate::ui::form::select_w(ui, "Overlay", 160 * s))
        }
        Card::Range => {
            let names = range_choices(ed, base);
            let pick = names.iter().map(|c| crate::ui::form::select_w(ui, &c.1, 220 * s)).max().unwrap_or(0);
            pick.max(ui.measure("0:00:00:00 to 0:00:00:00 (00.0 s)") + 8 * s)
        }
        Card::Framing => framing_pairs_w(ui).max(ui.measure("Update as I change") + rh + 16 * s),
        Card::Feel => {
            let feel = crate::ui::form::select_w(ui, "Balanced", 140 * s) + 6 * s + crate::app::timeline_popups::chip_w(ui, "Fine tune");
            feel.max(stepper_w(ui)).max(ui.measure("Follow its size") + rh + 16 * s)
        }
    };
    (label_w, ctrl)
}

/// Cards placed left to right, wrapping in `w`: (card, x, y, w, h) relative
/// to the cards' top left, and their height in all.
fn lay_cards(ui: &Ui, ed: &Editor, w: i32, kind: u8, base: Option<&Clip>) -> (Vec<(Card, Rect)>, i32) {
    let s = ui.s();
    let (rh, gap, pad) = (ui.m.row_h, 6 * s, 8 * s);
    let cards: Vec<Card> = [Card::Follow, Card::Range, Card::Framing, Card::Feel].into_iter().filter(|c| *c != Card::Framing || kind > 0).collect();
    let mut out = Vec::new();
    let (mut x, mut y, mut line_h) = (0, 0, 0);
    for c in cards {
        let (lw, cw) = card_w(ui, ed, c, base);
        let cw = (lw + cw + 2 * pad).min(w);
        let narrow = c == Card::Framing && framing_narrow(ui, cw - 2 * pad);
        let ch = pad + rh + c.rows(ed, kind, narrow, base) * (rh + gap) + pad - gap + 2 * s;
        if x > 0 && x + cw > w {
            x = 0;
            y += line_h + gap;
            line_h = 0;
        }
        out.push((c, Rect::new(x, y, cw, ch)));
        x += cw + gap;
        line_h = line_h.max(ch);
    }
    // Cards on one line share its height and its width (tidy rows).
    let mut i = 0;
    while i < out.len() {
        let y0 = out[i].1.y;
        let j = out[i..].iter().position(|(_, r)| r.y != y0).map_or(out.len(), |k| i + k);
        let h = out[i..j].iter().map(|(_, r)| r.h).max().unwrap_or(0);
        let used: i32 = out[i..j].iter().map(|(_, r)| r.w).sum::<i32>() + gap * (j - i - 1) as i32;
        let n = (j - i) as i32;
        let extra = (w - used).max(0);
        let mut x = 0;
        for (k, (_, r)) in out[i..j].iter_mut().enumerate() {
            r.h = h;
            r.x = x;
            r.w += extra / n + if (k as i32) < extra % n { 1 } else { 0 };
            x += r.w + gap;
        }
        i = j;
    }
    let total = out.iter().map(|(_, r)| r.bottom()).max().unwrap_or(0);
    (out, total)
}

/// The track buttons now: (what, label, tip, primary).
fn actions(ed: &Editor, base: Option<&Clip>, active: Option<&Subject>, kind: u8) -> Vec<(u8, &'static str, &'static str, bool)> {
    let tracked = active.is_some_and(|a| a.path.len() >= 2);
    let spanned = active.is_some_and(|a| a.span != (None, None));
    let base_id = base.map_or(0, |b| b.id);
    let n_tracked = ed.subjects.iter().filter(|q| q.clip == base_id && q.path.len() >= 2).count();
    let has_social = base.and_then(|c| ed.clip(c.id)).is_some_and(|c| !c.social_keys.is_empty());
    let mut v = vec![
        (0, "Track both ways", "Follow the subject through the whole clip: forward from the playhead, then back to the start", !tracked),
        (1, "Forward", "From the playhead to the clip's end (from where the subject is on its path here: after a correction, this re-tracks from it)", false),
        (2, "Back", "From the playhead back to the clip's start", false),
    ];
    if tracked {
        v.push((3, "Apply", "Write the subject's path to what Drives says again (after a correction, or for a second overlay)", kind == 0 || !ed.track_live));
        v.push((4, "Start here", "The framing (or what it drives) starts at the playhead, eased in from the picture before it (Ease in)", false));
        v.push((5, "End here", "The framing (or what it drives) ends at the playhead, eased back out to the picture after it (Ease out)", false));
        if spanned {
            v.push((6, "Whole track", "Forget Start here / End here: it follows over the whole tracked stretch again", false));
        }
    }
    if n_tracked >= 2 {
        v.push((7, "Switch here", "What Drives says follows the picked subject from the playhead on, eased over half a second from the one before (which keeps it until then)", false));
    }
    if has_social {
        v.push((8, "Clear framing keys", "Remove all Vertical / Zoom (blue) keyframes on this clip; the clip and subjects stay; Ctrl+Z brings the keys back", false));
    }
    v
}

/// Buttons placed left to right, wrapping in `w` (relative rects), and their height.
fn lay_buttons(ui: &Ui, labels: &[&str], w: i32) -> (Vec<Rect>, i32) {
    let s = ui.s();
    let rh = ui.m.row_h;
    let gap = 4 * s;
    let (mut x, mut y) = (0, 0);
    let mut out = Vec::new();
    for l in labels {
        let bw = (ui.measure(l) + 16 * s).min(w);
        if x > 0 && x + bw > w {
            x = 0;
            y += rh + gap;
        }
        out.push(Rect::new(x, y, bw, rh));
        x += bw + gap;
    }
    (out, if labels.is_empty() { 0 } else { y + rh })
}

/// Writes the framing again when its settings change (Update as I change):
/// Vertical / Zoom with a tracked subject, once the mouse is let go.
fn live_apply(ui: &Ui, ed: &mut Editor, active: Option<&Subject>, kind: u8, out: &mut Vec<Action>) {
    let now = (ed.track_set, ed.track_zoom, ed.track_zoom_end, ed.track_drive, ed.track_to_edit);
    if ui.inp.down[0] {
        return; // (mid-drag: once it is let go)
    }
    let Some(was) = ed.track_seen.replace(now) else { return };
    if !ed.track_live || ed.tracking.is_some() || kind == 0 || was == now || was.3 != now.3 {
        return;
    }
    if active.is_some_and(|a| a.path.len() >= 2) {
        let msg = ed.apply_subject(ed.program.position);
        out.push(Action::Notify(if msg.contains("keyframes") { format!("Framing updated (Ctrl+Z puts it back). {msg}") } else { msg }));
    }
}

/// The file the panel's sizes are kept in (the side column's share, the
/// picture's share when stacked).
fn sizes_file() -> Option<std::path::PathBuf> {
    super::prefs::config_dir().map(|d| d.join("tracking-areas.txt"))
}

/// The panel's sizes as last left: (side column, picture), shares of the panel.
pub fn load_sizes() -> (f32, f32) {
    let mut v = (0.34f32, 0.55f32);
    if let Some(t) = sizes_file().and_then(|f| std::fs::read_to_string(f).ok()) {
        let n: Vec<f32> = t.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if let [a, b, ..] = n[..] {
            v = (a.clamp(0.15, 0.75), b.clamp(0.2, 0.9));
        }
    }
    v
}

/// The column of settings hides at the side (the third number; on when not there).
pub fn load_hide() -> bool {
    sizes_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.split_whitespace().nth(2).map(|x| x != "0")).unwrap_or(true)
}

fn save_sizes(v: (f32, f32), hide: bool) {
    if let Some(f) = sizes_file() {
        let _ = std::fs::write(f, format!("{:.3} {:.3} {}", v.0, v.1, u8::from(hide)));
    }
}

/// The strip at the side where the hidden column of settings is: an arrow
/// and dots, lit while the column is out.
fn hide_strip(ui: &mut Ui, r: Rect, out: bool) {
    let th = ui.th;
    let s = ui.s();
    let rad = ui.radius();
    ui.c.fill_round_rect(r, rad, crate::gfx::mix(th.panel, th.button, if out { 200 } else { 140 }));
    let col = if out { th.accent } else { th.text_dim };
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    let k = (r.w / 4).max(3 * s);
    ui.c.fill_triangle([(cx + k / 2, cy - k), (cx + k / 2, cy + k), (cx - k / 2, cy)], col);
    for d in [-3, -2, 2, 3] {
        ui.c.fill_round_rect(Rect::new(cx - s, cy + d * 8 * s - s, 2 * s, 2 * s), s, col);
    }
    ui.tip(r, "The settings: move the mouse here to bring them out. They go again when the mouse leaves them (Auto-hide off at their top keeps them out)");
}

/// The column's top: Auto-hide on or off. Its height.
fn hide_head(ui: &mut Ui, ed: &mut Editor, r: Rect) -> i32 {
    let s = ui.s();
    let h = 22 * s;
    let label = "Auto-hide";
    let cr = Rect::new(r.right() - ui.measure(label) - 20 * s, r.y, ui.measure(label) + 20 * s, h);
    let b = ui.press(id("trk-hide"), cr);
    let col = ui.chip_face(cr, ui.radius(), ed.track_hide, b.hovered);
    ui.text_center(cr, label, col);
    ui.tip(cr, if ed.track_hide { "On: the settings hide at the side, so the picture has the room; the mouse at the strip brings them out. Click to keep them out" } else { "Off: the settings stay beside the picture. Click to hide them at the side" });
    if b.clicked {
        ed.track_hide = !ed.track_hide;
        ed.track_peek = None;
        save_sizes(ed.track_sizes, ed.track_hide);
    }
    h + 4 * s
}

/// A gap that drags (between the picture and the side column, or under the
/// picture): a grip in it, orange while hot. Returns the mouse while held.
fn grip(ui: &mut Ui, wid: u64, r: Rect, across: bool) -> Option<(i32, i32)> {
    let th = ui.th;
    let s = ui.s();
    let b = ui.behave(wid, r);
    let hot = b.hovered || b.held;
    if hot {
        ui.st.cursor = if across { crate::platform::Cursor::ResizeH } else { crate::platform::Cursor::ResizeV };
    }
    let col = if hot { th.orange } else { th.text_faint };
    let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
    if across {
        ui.c.fill_round_rect(Rect::new(cx - s, cy - 14 * s, (2 * s).max(2), 28 * s), s, col);
    } else {
        ui.c.fill_round_rect(Rect::new(cx - 14 * s, cy - s, 28 * s, (2 * s).max(2)), s, col);
    }
    ui.tip(r, if across { "Drag: a wider picture or a wider column of settings" } else { "Drag: a taller or shorter picture" });
    b.held.then_some((ui.inp.mx, ui.inp.my))
}

pub fn panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    let rh = ui.m.row_h;
    let inner = r.shrink(pad);
    ui.c.fill_rect(r, th.panel);
    if inner.w < 40 * s || inner.h < 40 * s {
        return;
    }
    let t = ed.program.position;
    let gap = 6 * s;
    let kind = frame_kind(ed.track_drive);
    let base = ed.subject_base(t);
    let active: Option<Subject> = base.as_ref().and_then(|b| ed.subjects.iter().find(|q| q.id == ed.subject_sel && q.clip == b.id).cloned());
    live_apply(ui, ed, active.as_ref(), kind, out);
    let plan = active.as_ref().and_then(|a| ed.frame_preview(a));
    // The live path while this clip is being tracked.
    let live: Vec<TrackPt> = match (&ed.tracking, &base) {
        (Some(j), Some(b)) if j.base == b.id => j.live.lock().map(|l| l.clone()).unwrap_or_default(),
        _ => Vec::new(),
    };

    // Wide: the picture with what reads it (scrubber, sureness, zoom curve)
    // and the track buttons on the left, the steps and the cards in a column
    // of their own at the right (it scrolls by itself); the gap between drags.
    // Narrow: one column; the gap under the picture drags its height.
    let split = 10 * s;
    let (min_side, min_pic) = (250 * s, 300 * s);
    let wide = inner.w >= min_side + min_pic + split;
    let side_w = if wide { ((inner.w as f32 * ed.track_sizes.0) as i32).clamp(min_side, inner.w - min_pic - split) } else { 0 };
    // Hidden at the side: the picture takes the room up to a strip (the gap
    // before it keeps the mouse on the picture from bringing the column out).
    let hide = wide && ed.track_hide;
    let strip_w = 16 * s;
    let left_w = match (wide, hide) {
        (false, _) => inner.w,
        (true, true) => inner.w - strip_w - split,
        (true, false) => inner.w - side_w - split,
    };
    let left = Rect::new(inner.x, inner.y, left_w, inner.h);

    // ---- what goes under the picture, measured first
    let curve_h = if plan.is_some() && base.is_some() { 34 * s } else { 0 };
    let scrub_h = if base.is_some() { rh } else { 0 };
    let strip_h = 6 * s;
    let step = step_of(ed, base.as_ref(), active.as_ref(), kind);
    let hint = hint_of(ed, base.is_some(), step, kind);
    let acts = actions(ed, base.as_ref(), active.as_ref(), kind);
    let labels: Vec<&str> = acts.iter().map(|a| a.1).collect();
    let (btns, btns_h) = if ed.tracking.is_some() { (Vec::new(), rh) } else { lay_buttons(ui, &labels, left.w) };
    let under = gap + scrub_h + s + strip_h + gap + if curve_h > 0 { curve_h + gap } else { 0 };
    let pv_h = if wide {
        // The picture gets the rest (at least a usable one; past that the panel scrolls).
        (left.h - under - btns_h).max(150 * s)
    } else {
        ((inner.h as f32 * ed.track_sizes.1) as i32).max(150 * s)
    };
    let pv = Rect::new(left.x, left.y, left.w, pv_h);
    let mut y = pv.bottom() + gap;
    // The scrubber over the clip with how sure the track was just under it,
    // then the zoom's curve (all three across the same stretch: the clip).
    // Play / pause stands before them.
    let play_r = Rect::new(left.x, y, scrub_h, scrub_h);
    let (bx, bw) = (left.x + rh + gap, left.w - rh - gap);
    let scrub_r = Rect::new(bx, y, bw, scrub_h);
    y += scrub_h + s;
    let strip_r = Rect::new(bx, y, bw, strip_h);
    y += strip_h + gap;
    let curve_r = Rect::new(bx, y, bw, curve_h);
    if curve_h > 0 {
        y += curve_h + gap;
    }

    // ---- the picture
    let src_t = base.as_ref().map(|b| b.src_at(t.clamp(b.start, b.end() - 1e-3)));
    preview(ui, ed, pv, base.as_ref(), active.as_ref(), plan.as_ref(), &live, kind, out);
    if let (Some(b), Some(st)) = (&base, src_t) {
        let win = ed.range_on(b, ed.panel_range(Some(b.id)));
        let snaps = snap_points(ed, b, active.as_ref(), win);
        // Taken past the range with Alt: back inside once Alt is let go.
        if ed.track_free && !ui.inp.mods.alt {
            ed.track_free = false;
            if let Some((a, z)) = win {
                ed.program.position = ed.program.position.clamp(a, z - 1e-3);
            }
        }
        ui.tip(play_r, if win.is_some() { "Play / pause (Space): the timeline, inside the range (round and round with Loop on)" } else { "Play / pause (Space): the timeline over this clip. Pick a Range to play only that" });
        if ui.icon_button(id("trk-play"), play_r, if ed.program.playing { Icon::Pause } else { Icon::Play }, false) {
            let d = ed.program_duration();
            Editor::toggle_play(&mut ed.program, d);
        }
        scrubber(ui, ed, scrub_r, b, win, active.as_ref(), &snaps);
        sure_strip(ui, ed, strip_r, b, active.as_ref(), &live, win, &snaps);
        if let (Some(p), true) = (&plan, curve_h > 0) {
            curve(ui, ed, curve_r, b, p, st, win, &snaps);
        }
    }

    // ---- the buttons (or the progress while tracking), right under what they work on
    track_buttons(ui, ed, Rect::new(left.x, y, left.w, btns_h), &acts, &btns, base.as_ref(), out);
    y += btns_h + gap;

    // ---- the steps and the cards: hidden at the side, beside the picture, or under it
    if hide {
        let strip = Rect::new(inner.right() - strip_w, inner.y, strip_w, inner.h);
        let side = Rect::new(inner.right() - side_w, inner.y, side_w, inner.h);
        let now = std::time::Instant::now();
        let (mx, my) = (ui.inp.mx, ui.inp.my);
        let mouse_in = |r: Rect| !ui.blocked && ui.inp.inside && r.contains(mx, my);
        // Out while the mouse is at the strip or over the column (a little past
        // its edge too), a list of it is open, or something of it is held.
        let out_now = ed.track_peek.is_some();
        let keep = out_now && (mouse_in(side.shrink(-12 * s)) || ui.st.select.is_some() || (ui.st.active != 0 && ui.inp.down[0]));
        if (ui.hover(strip) && ui.st.active == 0) || keep {
            ed.track_peek = Some(now);
        } else if ed.track_peek.is_some_and(|t| now.duration_since(t).as_millis() > 350) {
            ed.track_peek = None;
        }
        hide_strip(ui, strip, ed.track_peek.is_some());
        if ed.track_peek.is_some() {
            // Over the picture, which leaves the pointer alone under it.
            ui.cover_begin(side);
            ui.c.fill_rect(Rect::new(side.x - 2 * s, side.y, side.w + 2 * s, side.h), th.panel);
            ui.c.fill_rect(Rect::new(side.x - 2 * s, side.y, s.max(1), side.h), th.border);
            ui.overflow(id("trk-side"), side, |ui, sr| {
                let h = hide_head(ui, ed, sr);
                settings(ui, ed, Rect::new(sr.x, sr.y + h, sr.w, sr.h), base.as_ref(), plan.as_ref(), kind, step, &hint, out);
            });
            ui.cover_end();
            // (Frames go on so it can go again when the mouse has left.)
            ui.st.animating = true;
        }
    } else if wide {
        let gr = Rect::new(left.right(), inner.y, split, inner.h);
        if let Some((mx, _)) = grip(ui, id("trk-split"), gr, true) {
            ed.track_sizes.0 = ((inner.right() - mx - split / 2) as f32 / inner.w.max(1) as f32).clamp(0.15, 0.75);
            ed.track_sizes_dirty = true;
        }
        let side = Rect::new(inner.right() - side_w, inner.y, side_w, inner.h);
        ui.overflow(id("trk-side"), side, |ui, sr| {
            let h = hide_head(ui, ed, sr);
            settings(ui, ed, Rect::new(sr.x, sr.y + h, sr.w, sr.h), base.as_ref(), plan.as_ref(), kind, step, &hint, out);
        });
    } else {
        // The gap under the buttons drags the picture's height.
        let gr = Rect::new(inner.x, y - gap, inner.w, gap + 4 * s);
        if let Some((_, my)) = grip(ui, id("trk-split-v"), gr, false) {
            let want = my - inner.y - (y - gap - pv.bottom());
            ed.track_sizes.1 = (want as f32 / inner.h.max(1) as f32).clamp(0.2, 0.9);
            ed.track_sizes_dirty = true;
        }
        y += 4 * s;
        settings(ui, ed, Rect::new(inner.x, y, inner.w, 0), base.as_ref(), plan.as_ref(), kind, step, &hint, out);
    }
    // Sizes kept for next time once the drag ends.
    if ed.track_sizes_dirty && !ui.inp.down[0] {
        ed.track_sizes_dirty = false;
        save_sizes(ed.track_sizes, ed.track_hide);
    }
}

/// The steps and the cards from the top of `r` (its height is not used: what
/// is under them is the caller's).
#[allow(clippy::too_many_arguments)]
fn settings(ui: &mut Ui, ed: &mut Editor, r: Rect, base: Option<&Clip>, plan: Option<&FramePlan>, kind: u8, step: usize, hint: &str, out: &mut Vec<Action>) {
    let s = ui.s();
    let gap = 6 * s;
    let rh = ui.m.row_h;
    let steps_h = rh + 2 * s + ui.wrap_h(r.w, hint);
    steps(ui, Rect::new(r.x, r.y, r.w, steps_h), step, hint);
    let y = r.y + steps_h + gap;
    let (cards, _) = lay_cards(ui, ed, r.w, kind, base);
    for (c, cr) in &cards {
        let cr = Rect::new(r.x + cr.x, y + cr.y, cr.w, cr.h);
        let body = card_box(ui, cr, c.title());
        match c {
            Card::Follow => card_follow(ui, ed, body, base, out),
            Card::Range => card_range(ui, ed, body, base, out),
            Card::Framing => card_framing(ui, ed, body, base, plan, kind),
            Card::Feel => card_feel(ui, ed, body),
        }
    }
}

/// The track buttons laid out in `r` (`btns` relative to it), or the
/// progress and Stop while tracking.
#[allow(clippy::too_many_arguments)]
fn track_buttons(ui: &mut Ui, ed: &mut Editor, r: Rect, acts: &[(u8, &str, &str, bool)], btns: &[Rect], base: Option<&Clip>, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let t = ed.program.position;
    if let Some(j) = &ed.tracking {
        let done = j.done.load(std::sync::atomic::Ordering::Relaxed).min(j.total);
        let sw = ui.measure("Stop") + 24 * s;
        let label = format!("Tracking... {done} / {} looks", j.total);
        let lw = (ui.measure(&label) + 8 * s).min((r.w - sw - 4 * s).max(0));
        ui.text_left(Rect::new(r.x, r.y, lw, rh), &label, th.text);
        let bar = Rect::new(r.x + lw + 4 * s, r.y + rh / 2 - 3 * s, (r.w - lw - sw - 12 * s).max(0), 6 * s);
        if bar.w > 10 * s {
            ui.progress_bar(bar, done as f32 / j.total.max(1) as f32, false);
        }
        let sb = Rect::new(r.right() - sw, r.y, sw, rh);
        ui.tip(sb, "Stop here: what was followed so far is kept");
        if ui.button(id("trk-stop"), sb, "Stop") {
            out.push(Action::Notify(ed.stop_track()));
        }
        ui.st.animating = true;
        return;
    }
    for ((code, name, tip, primary), br) in acts.iter().zip(btns) {
        let br = Rect::new(r.x + br.x, r.y + br.y, br.w, br.h);
        ui.tip(br, tip);
        let wid = id_n("trk-go", *code as usize);
        let clicked = if *primary { ui.accent_button(wid, br, name) } else { ui.button(wid, br, name) };
        if clicked {
            let msg = match code {
                0 => ed.start_subject_both(t),
                1 => ed.start_subject(t, false),
                2 => ed.start_subject(t, true),
                3 => ed.apply_subject(t),
                4 => ed.set_frame_span(t, false, false),
                5 => ed.set_frame_span(t, true, false),
                6 => ed.set_frame_span(t, false, true),
                7 => ed.switch_subject(t, 0.5),
                _ => base.map(|c| ed.clear_social_keys(c.id)).unwrap_or_else(|| "Select a video clip".into()),
            };
            // (What was just written isn't a change to write again.)
            ed.track_seen = Some((ed.track_set, ed.track_zoom, ed.track_zoom_end, ed.track_drive, ed.track_to_edit));
            out.push(Action::Notify(msg));
        }
    }
}

/// The subject's clip at the playhead with every subject's path, the
/// framing and the mouse: a box dragged or a point clicked picks a subject,
/// a subject's marker dragged corrects its path there.
#[allow(clippy::too_many_arguments)]
fn preview(ui: &mut Ui, ed: &mut Editor, pv: Rect, base: Option<&Clip>, active: Option<&Subject>, plan: Option<&FramePlan>, live: &[TrackPt], kind: u8, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    ui.c.fill_round_rect(pv, 4 * s, th.panel_alt);
    let Some(b) = base else {
        ui.text_center(pv, "Select the video clip on the timeline, then drag a box around what to follow", th.text_faint);
        return;
    };
    let t = ed.program.position;
    let m = ed.media_item(b.media).cloned();
    let (vw, vh) = m.as_ref().and_then(|m| m.info.video().map(|v| (v.width as i32, v.height as i32))).unwrap_or((16, 9));
    let (mut w, mut h) = (pv.w - 8 * s, (pv.w - 8 * s) * vh.max(1) / vw.max(1));
    if h > pv.h - 8 * s {
        h = pv.h - 8 * s;
        w = h * vw.max(1) / vh.max(1);
    }
    let pic = pv.center_sized(w.max(1), h.max(1));
    let src_t = b.src_at(t.clamp(b.start, b.end() - 1e-3));
    if let Some(m) = &m {
        if let super::video::FrameState::Ready(f) | super::video::FrameState::Pending(Some(f)) = ed.video.frame_at(b.media, b.stream, &m.info.path, src_t) {
            let im = f.rgb();
            let im = im.shrunk(pic.w.max(1) as usize, pic.h.max(1) as usize);
            ui.c.blit_smooth(pic, &im.px, im.w, im.h);
        } else {
            ui.text_center(pic, "reading the picture...", th.text_faint);
        }
    }
    let to_px = |x: f32, y: f32| (pic.x + (x * pic.w as f32) as i32, pic.y + (y * pic.h as f32) as i32);
    let share = |mx: i32, my: i32| (((mx - pic.x) as f32 / pic.w.max(1) as f32).clamp(0.0, 1.0), ((my - pic.y) as f32 / pic.h.max(1) as f32).clamp(0.0, 1.0));
    let subs: Vec<Subject> = ed.subjects.iter().filter(|q| q.clip == b.id).cloned().collect();
    let sel = ed.subject_sel;
    // The framing around the panel's subject: what Vertical / Zoom will keep here.
    if let Some(a) = active {
        let (x, y, _, size) = a.at_time(src_t);
        let view = match plan {
            Some(p) => {
                let (z, cu, cv, k) = p.at(src_t);
                let held = p.keys.iter().min_by(|m, n| (m.s - src_t).abs().total_cmp(&(n.s - src_t).abs())).is_some_and(|q| q.held);
                FrameView { kind, zoom: z, aim: (cu, cv), subject: (x, y), held, k }
            }
            None => {
                let z = ed.track_zoom / if ed.track_set.size { size.max(0.2) } else { 1.0 };
                let zmax = ed.frame_geom(b, kind, super::track::clarity_limit(ed.track_set.clarity, kind)).map_or(16.0, |g| g.zmax);
                FrameView { kind, zoom: z.clamp(1.0, zmax), aim: (x, y), subject: (x, y), held: z > zmax + 1e-4, k: 1.0 }
            }
        };
        draw_framing(ui, pic, &view, (vw.max(1) as f32, vh.max(1) as f32), (ed.width.max(1) as f32, ed.height.max(1) as f32));
    }
    // Every subject's path and where it is now (the panel's one bright, the rest faint).
    for q in &subs {
        let on = q.id == sel;
        for w2 in q.path.windows(2) {
            if w2[1].t - w2[0].t > 0.5 {
                continue; // (a gap: not tracked between)
            }
            let ((x0, y0), (x1, y1)) = (to_px(w2[0].x, w2[0].y), to_px(w2[1].x, w2[1].y));
            let col = if on { sure_col(ui, w2[1].sure) } else { with_alpha(th.text_faint, 160) };
            ui.c.line(x0, y0, x1, y1, s.max(1), col);
        }
        let (x, y, sure, size) = q.at_time(src_t);
        let col = if !on { th.text_faint } else if q.path.is_empty() { th.accent } else { sure_col(ui, sure) };
        let (cx, cy) = to_px(x, y);
        if q.point {
            let rr = 6 * s;
            ui.c.stroke_rect(Rect::new(cx - rr, cy - rr, 2 * rr, 2 * rr), s.max(1), col);
        } else {
            let (bw, bh) = (q.at.2 * size, q.at.3 * size);
            let (x0, y0) = to_px(x - bw / 2.0, y - bh / 2.0);
            let (x1, y1) = to_px(x + bw / 2.0, y + bh / 2.0);
            let br = Rect::new(x0, y0, (x1 - x0).max(2), (y1 - y0).max(2));
            if on && q.path.is_empty() {
                ui.c.fill_rect(br, with_alpha(th.accent, 40));
            }
            ui.c.stroke_rect(br, (if on { 2 * s } else { s }).max(1), col);
        }
        ui.c.line(cx - 4 * s, cy, cx + 4 * s, cy, s.max(1), col);
        ui.c.line(cx, cy - 4 * s, cx, cy + 4 * s, s.max(1), col);
        ui.text_left(Rect::new(cx + 8 * s, cy - rh, 120 * s, rh), &q.name, th.clip_ink);
    }
    // The live path (being tracked now).
    for w2 in live.windows(2) {
        let ((x0, y0), (x1, y1)) = (to_px(w2[0].x, w2[0].y), to_px(w2[1].x, w2[1].y));
        ui.c.line(x0, y0, x1, y1, (2 * s).max(1), sure_col(ui, w2[1].sure));
    }
    if let Some(p) = live.last() {
        let (cx, cy) = to_px(p.x, p.y);
        ui.c.stroke_rect(Rect::new(cx - 5 * s, cy - 5 * s, 10 * s, 10 * s), (2 * s).max(1), sure_col(ui, p.sure));
    }
    // Mouse: press on a subject's marker picks it (and drags it to
    // correct its path here); elsewhere a drag makes a box, a click a point.
    let pb = ui.behave(id("trk-pic"), pic);
    if pb.hovered && ui.inp.pressed[0] && ed.tracking.is_none() {
        let (mx, my) = (ui.inp.mx, ui.inp.my);
        let near = subs
            .iter()
            .map(|q| {
                let (x, y, _, _) = q.at_time(src_t);
                let (cx, cy) = to_px(x, y);
                (q.id, (cx - mx).abs().max((cy - my).abs()))
            })
            .filter(|&(_, d)| d <= 8 * s)
            .min_by_key(|&(_, d)| d);
        if let Some((sid, _)) = near {
            ed.subject_sel = sid;
            ed.record_edit("Correct a tracked path");
            ed.track_fix = Some(sid);
        } else {
            ed.track_drag = Some(share(mx, my));
        }
    }
    if let Some(sid) = ed.track_fix {
        let (x, y) = share(ui.inp.mx, ui.inp.my);
        ed.correct_subject(sid, src_t, x, y);
        if !ui.inp.down[0] {
            ed.track_fix = None;
            out.push(Action::Notify("Corrected here: Apply writes it again, or Track forward / back re-tracks from this place".into()));
        }
    }
    if let Some((x0, y0)) = ed.track_drag {
        let (x1, y1) = share(ui.inp.mx, ui.inp.my);
        let (bw, bh) = ((x1 - x0).abs(), (y1 - y0).abs());
        let (a, b2) = (to_px(x0.min(x1), y0.min(y1)), to_px(x0.max(x1), y0.max(y1)));
        let br = Rect::new(a.0, a.1, (b2.0 - a.0).max(1), (b2.1 - a.1).max(1));
        ui.c.fill_rect(br, with_alpha(th.accent, 40));
        ui.c.stroke_rect(br, s.max(1), th.accent);
        if !ui.inp.down[0] {
            ed.track_drag = None;
            let point = bw < 0.015 && bh < 0.015;
            let at = if point { (x0, y0, super::track::POINT_SIZE, super::track::POINT_SIZE * 16.0 / 9.0) } else { ((x0 + x1) / 2.0, (y0 + y1) / 2.0, bw.max(0.02), bh.max(0.02)) };
            ed.pick_subject(b.id, src_t, at, point);
        }
    }
    if subs.is_empty() && ed.track_drag.is_none() {
        ui.text_center(Rect::new(pic.x, pic.bottom() - rh - 4 * s, pic.w, rh), "Drag a box around the subject, or click a point to follow", th.clip_ink);
    }
    ui.tip(pic, "Drag a box around what to follow, or click a point. Drag a subject's marker to correct its path there. The path is green where the tracker was sure, orange where unsure, red where it lost it");
}

/// The zoom over clip `b` (source time across): orange where it eases in
/// or out, handles to drag the easing, the clarity limit dashed, the playhead.
#[allow(clippy::too_many_arguments)]
fn curve(ui: &mut Ui, ed: &mut Editor, r: Rect, b: &Clip, plan: &FramePlan, src_t: f64, win: Option<(f64, f64)>, snaps: &[f64]) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_round_rect(r, 3 * s, th.panel_alt);
    let (a0, a1) = (b.in_point, b.src_end().max(b.in_point + 1e-3));
    let sx = |src: f64| r.x + (((src - a0) / (a1 - a0)).clamp(0.0, 1.0) * r.w as f64) as i32;
    let src_of = |x: i32| a0 + ((x - r.x) as f64 / r.w.max(1) as f64).clamp(0.0, 1.0) * (a1 - a0);
    let zmax = plan.geom.zmax;
    let top_z = plan.keys.iter().map(|k| k.z).fold(1.5f32, f32::max).max(if zmax < 8.0 { zmax * 1.15 } else { 1.0 });
    let low_z = plan.keys.iter().map(|k| k.z).fold(1.0f32, f32::min).max(0.05);
    let (inset, ih) = (3 * s, r.h - 6 * s);
    let yz = |z: f32| r.bottom() - inset - (((z.max(low_z).ln() - low_z.ln()) / (top_z.ln() - low_z.ln()).max(1e-3)) * ih as f32) as i32;
    // The curve, a column at a time.
    let line = (2 * s).max(2);
    for px in 0..r.w {
        let (z, _, _, k) = plan.at(src_of(r.x + px));
        let y = yz(z).clamp(r.y + inset, r.bottom() - inset);
        // Following: green; easing in or out: orange; not framed: faint.
        let col = if k <= 1e-3 { th.text_faint } else if k < 0.999 { th.orange } else { th.accent };
        ui.c.fill_rect(Rect::new(r.x + px, y, 1, r.bottom() - inset - y), with_alpha(col, 50));
        ui.c.fill_rect(Rect::new(r.x + px, y - line / 2, 1, line), col);
    }
    // As far as it zooms and stays clear: dashed.
    if zmax < top_z {
        let y = yz(zmax);
        let mut x = r.x;
        while x < r.right() {
            ui.c.fill_rect(Rect::new(x, y, (6 * s).min(r.right() - x), s.max(1)), th.caution_text);
            x += 10 * s;
        }
    }
    let label = if plan.held() { format!("held at {zmax:.1}x to stay clear") } else { format!("up to {:.1}x", plan.keys.iter().map(|k| k.z).fold(1.0f32, f32::max)) };
    let lw = ui.measure(&label) + 8 * s;
    let lr = Rect::new(r.right() - lw - 2 * s, r.y + s, lw, ui.m.text_h() + 2 * s);
    ui.c.fill_round_rect(lr, 3 * s, with_alpha(th.panel_alt, 220));
    ui.text_center(lr, &label, if plan.held() { th.caution_text } else { th.text_dim });
    // The playhead.
    let ph = sx(src_t);
    ui.c.fill_rect(Rect::new(ph - s / 2, r.y, s.max(1), r.h), th.text);
    // Easing handles: where easing in ends and easing out starts.
    let (Some(first), Some(last)) = (plan.keys.first(), plan.keys.last()) else { return };
    let (ta, tb) = (b.t_at(first.s), b.t_at(last.s));
    let room = (tb - ta).max(0.0);
    let (ein, eout) = (ed.track_set.ease_in_now() as f64, ed.track_set.ease_out as f64);
    let k = if ein + eout > room && ein + eout > 0.0 { room / (ein + eout) } else { 1.0 };
    let handles = [(0u8, b.src_at((ta + ein * k).min(tb))), (1u8, b.src_at((tb - eout * k).max(ta)))];
    let hs = 5 * s;
    let mut grabbed = false;
    for (which, src) in handles {
        let hx = sx(src);
        let hit = Rect::new(hx - hs - 2 * s, r.y, 2 * hs + 4 * s, r.h);
        let hb = ui.behave(id_n("trk-ease", which as usize), hit);
        ui.tip(hit, if which == 0 { "Drag: how long the framing takes to ease in from the picture before it" } else { "Drag: how long the framing takes to ease back out at its end" });
        if hb.held {
            ed.track_ease_drag = Some(which);
        }
        let on = hb.hovered || ed.track_ease_drag == Some(which);
        let cy = r.y + r.h / 2;
        let col = if on { th.orange } else { with_alpha(th.orange, 200) };
        ui.c.fill_triangle([(hx, cy - hs - 2 * s), (hx - hs, cy), (hx + hs, cy)], col);
        ui.c.fill_triangle([(hx - hs, cy), (hx + hs, cy), (hx, cy + hs + 2 * s)], col);
        if on {
            let secs = if which == 0 { ed.track_set.ease_in_now() } else { ed.track_set.ease_out };
            let txt = if which == 0 && ed.track_set.lock_on { "locks on".to_string() } else if secs <= 0.0 { "no easing".to_string() } else { format!("{secs:.1} s") };
            let tw = ui.measure(&txt) + 8 * s;
            let tr = Rect::new((hx - tw / 2).clamp(r.x, r.right() - tw), r.y + s, tw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(tr, 3 * s, with_alpha(th.dark_ink, 220));
            ui.text_center(tr, &txt, th.orange);
        }
        grabbed |= hb.hovered || hb.held;
    }
    if let Some(which) = ed.track_ease_drag {
        if ui.inp.down[0] {
            let tm = b.t_at(src_of(ui.inp.mx));
            let secs = if which == 0 { tm - ta } else { tb - tm };
            let secs = ((secs.clamp(0.0, 3.0) * 20.0).round() / 20.0) as f32;
            if which == 0 {
                ed.track_set.ease_in = secs;
                ed.track_set.lock_on = secs <= 0.0;
            } else {
                ed.track_set.ease_out = secs;
            }
            ui.st.animating = true;
        } else {
            ed.track_ease_drag = None;
        }
        return;
    }
    // Elsewhere: go there.
    let cb = ui.behave(id("trk-curve"), r);
    if !grabbed {
        ui.tip(r, "The zoom over the clip (orange while it eases in or out; the dashed line is as far as it zooms and stays clear). Drag the orange handles to ease longer or shorter; click to go there");
    }
    if cb.held && !grabbed {
        let t = b.t_at(src_of(ui.inp.mx));
        seek(ui, ed, b, t, win, snaps, (b.end() - b.start) / r.w.max(1) as f64);
    }
}

/// How sure the track was over the clip (green sure, orange unsure, red lost), the playhead on it.
#[allow(clippy::too_many_arguments)]
fn sure_strip(ui: &mut Ui, ed: &mut Editor, sr: Rect, b: &Clip, active: Option<&Subject>, live: &[TrackPt], win: Option<(f64, f64)>, snaps: &[f64]) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_round_rect(sr, 2 * s, th.panel_alt);
    let (a0, a1) = (b.in_point, b.src_end().max(b.in_point + 1e-3));
    let sx = |src: f64| sr.x + (((src - a0) / (a1 - a0)).clamp(0.0, 1.0) * sr.w as f64) as i32;
    let path: &[TrackPt] = if live.is_empty() { active.map_or(&[], |a| &a.path[..]) } else { live };
    for w2 in path.windows(2) {
        if w2[1].t - w2[0].t > 0.5 {
            continue;
        }
        let (x0, x1) = (sx(w2[0].t.min(w2[1].t)), sx(w2[0].t.max(w2[1].t)));
        ui.c.fill_rect(Rect::new(x0, sr.y + s, (x1 - x0).max(1), sr.h - 2 * s), sure_col(ui, w2[1].sure));
    }
    // Outside the range: dimmed.
    if let Some((a, z)) = win {
        let (xa, xz) = (sx(b.src_at(a)), sx(b.src_at(z)));
        ui.c.fill_rect(Rect::new(sr.x, sr.y, xa - sr.x, sr.h), with_alpha(th.panel, 170));
        ui.c.fill_rect(Rect::new(xz, sr.y, sr.right() - xz, sr.h), with_alpha(th.panel, 170));
    }
    let sb = ui.behave(id("trk-strip"), sr);
    ui.tip(sr, "How sure the track was over the clip: green sure, orange unsure, red lost (dimmed outside the range). Click to go there");
    if sb.held {
        let k = ((ui.inp.mx - sr.x) as f64 / sr.w.max(1) as f64).clamp(0.0, 1.0);
        let t = b.t_at(a0 + k * (a1 - a0));
        seek(ui, ed, b, t, win, snaps, (b.end() - b.start) / sr.w.max(1) as f64);
    }
}

/// Where the panel's scrubber snaps on clip `b`: markers and chapters, the
/// range's ends, Socials' and areas' ends, Start here / End here, the clip's ends.
fn snap_points(ed: &Editor, b: &Clip, active: Option<&Subject>, win: Option<(f64, f64)>) -> Vec<f64> {
    let mut v: Vec<f64> = vec![b.start];
    v.extend(ed.markers.iter().map(|m| m.t));
    v.extend(ed.shots.iter().flat_map(|q| [q.start, q.end]));
    v.extend(ed.areas.iter().flat_map(|q| [q.start, q.end]));
    if let Some((a, z)) = win {
        v.extend([a, z]);
    }
    if let Some(a) = active {
        v.extend([a.span.0, a.span.1].into_iter().flatten().map(|e| b.t_at(e)));
    }
    v.retain(|&t| t >= b.start - 1e-6 && t <= b.end() + 1e-6);
    v
}

/// Puts the playhead at `t` from the panel's scrubber, strip or curve (clip
/// `b`, `per_px` seconds a pixel): snapped to `snaps` within a few pixels and
/// kept inside the range `win`, both unless Alt is held (then it may go past
/// the range, and comes back inside when Alt is let go).
fn seek(ui: &Ui, ed: &mut Editor, b: &Clip, t: f64, win: Option<(f64, f64)>, snaps: &[f64], per_px: f64) {
    let mut t = t;
    if ui.inp.mods.alt {
        ed.track_free = win.is_some();
    } else {
        if let Some(&m) = snaps.iter().min_by(|x, y| (**x - t).abs().total_cmp(&(**y - t).abs())) {
            if (m - t).abs() <= 6.0 * ui.s() as f64 * per_px {
                t = m;
            }
        }
        if let Some((a, z)) = win {
            t = t.clamp(a, z - 1e-3);
        }
    }
    ed.program.playing = false;
    ed.program.position = t.clamp(b.start, b.end() - 1e-3);
}

/// The panel's scrubber over clip `b`: markers ticked on it, Socials and
/// areas under it, the range a band with locks at its ends (the scrubber
/// stops there; Alt goes past), Start here / End here as small flags.
fn scrubber(ui: &mut Ui, ed: &mut Editor, r: Rect, b: &Clip, win: Option<(f64, f64)>, active: Option<&Subject>, snaps: &[f64]) {
    let th = ui.th;
    let s = ui.s();
    let (t0, t1) = (b.start, b.end().max(b.start + 1e-3));
    let x_of = |t: f64| r.x + (((t - t0) / (t1 - t0)).clamp(0.0, 1.0) * r.w as f64) as i32;
    // The range: a band behind the bar, locked at both ends.
    if let Some((a, z)) = win {
        let (xa, xz) = (x_of(a), x_of(z));
        ui.c.fill_round_rect(Rect::new(xa, r.y, (xz - xa).max(1), r.h), 4 * s, with_alpha(th.accent, if th.dark { 40 } else { 56 }));
        let bw = (2 * s).max(2);
        for (x, dir) in [(xa, 1), (xz - bw, -1)] {
            ui.c.fill_rect(Rect::new(x, r.y, bw, r.h), th.orange);
            let hx = if dir > 0 { x } else { x + bw - 5 * s };
            ui.c.fill_rect(Rect::new(hx, r.y, 5 * s, bw), th.orange);
            ui.c.fill_rect(Rect::new(hx, r.bottom() - bw, 5 * s, bw), th.orange);
        }
    }
    // Socials (blue) and areas (their colours) under the bar.
    let lane = Rect::new(r.x, r.bottom() - 3 * s, r.w, 2 * s);
    let bar = |ui: &mut Ui, a: f64, z: f64, col: u32| {
        if z > t0 && a < t1 {
            let (xa, xz) = (x_of(a), x_of(z));
            ui.c.fill_rect(Rect::new(xa, lane.y, (xz - xa).max(1), lane.h), col);
        }
    };
    for q in &ed.shots {
        bar(ui, q.start, q.end, th.keyframe_social);
    }
    for q in &ed.areas {
        let col = match (q.kind, q.remove) {
            (super::editor::areas::MarkKind::Quiet, _) => th.mark_quiet,
            (_, true) => th.mark_should_cut,
            (_, false) => th.mark_suggest,
        };
        bar(ui, q.start, q.end, col);
    }
    // Start here / End here: small orange flags on top.
    if let Some(a) = active {
        for e in [a.span.0, a.span.1].into_iter().flatten() {
            let x = x_of(b.t_at(e));
            ui.c.fill_triangle([(x - 4 * s, r.y), (x + 4 * s, r.y), (x, r.y + 5 * s)], th.orange);
        }
    }
    // Markers and chapters ticked on the bar.
    let marks: Vec<(f32, u32)> = ed.markers.iter().filter(|m| m.t >= t0 && m.t <= t1).map(|m| (((m.t - t0) / (t1 - t0)) as f32, m.kind.color())).collect();
    let pos = ((ed.program.position - t0) / (t1 - t0)).clamp(0.0, 1.0) as f32;
    let got = ui.scrubber(id("trk-scrub"), r, pos, &ScrubLook { marks: &marks, ..ScrubLook::default() });
    let hot = ui.hover(r) || got.is_some();
    if let Some(u) = got {
        seek(ui, ed, b, t0 + u as f64 * (t1 - t0), win, snaps, (t1 - t0) / r.w.max(1) as f64);
        ui.st.animating = true;
    }
    // The time (and the marker there) under the bar while it is hot; not over the picture.
    if hot {
        let t = if got.is_some() { ed.program.position } else { t0 + ((ui.inp.mx - r.x) as f64 / r.w.max(1) as f64).clamp(0.0, 1.0) * (t1 - t0) };
        let near = ed.markers.iter().filter(|m| (m.t - t).abs() <= 6.0 * s as f64 * (t1 - t0) / r.w.max(1) as f64).min_by(|p, q| (p.t - t).abs().total_cmp(&(q.t - t).abs()));
        let mut txt = super::editor::timecode(t, ed.fps);
        if let Some(m) = near {
            txt = format!("{}  {txt}", if m.name.is_empty() { m.kind.label() } else { &m.name });
        }
        if ui.inp.mods.alt && win.is_some() {
            txt += "  (past the range)";
        }
        let w = ui.measure(&txt) + 12 * s;
        let h = ui.m.text_h() + 6 * s;
        let x = (x_of(t) - w / 2).clamp(r.x, (r.right() - w).max(r.x));
        let br = Rect::new(x, r.bottom() + s, w, h);
        ui.c.fill_round_rect(br, h / 2, with_alpha(th.dark_ink, 225));
        ui.text_center(br, &txt, 0xFFFF_FFFF);
    }
    ui.tip(
        r,
        if win.is_some() {
            "Drag through the clip. It stops at the range's ends (the orange locks): hold Alt to go past them, it comes back inside when Alt is let go. Snaps to markers, Socials and areas"
        } else {
            "Drag through the clip. Snaps to markers, Socials and areas (Alt: no snapping). Range (below) keeps tracking to a Social, an area or between two markers"
        },
    );
}

/// What the Range card offers on clip `base`: (range, name, what it does).
/// "Between markers" is `Marks(0, 0)` until two are picked.
fn range_choices(ed: &Editor, base: Option<&Clip>) -> Vec<(Option<TrackRange>, String, String)> {
    let over = |a: f64, z: f64| base.is_none_or(|b| z > b.start + 1e-3 && a < b.end() - 1e-3);
    let mut v: Vec<(Option<TrackRange>, String, String)> = vec![(None, "Whole clip".into(), "Tracking and the framing go over the whole clip".into())];
    for q in ed.shots.iter().filter(|q| over(q.start, q.end)) {
        v.push((Some(TrackRange::Social(q.id)), q.name.clone(), "From the Social's in to its out: tracking stays inside it and the framing eases in and out at its ends (keys outside it stay)".into()));
    }
    for q in ed.areas.iter().filter(|q| q.id != 0 && over(q.start, q.end)) {
        v.push((Some(TrackRange::Area(q.id)), super::track::area_name(q, ed), "From the area's start to its end".into()));
    }
    v.push((Some(TrackRange::Marks(0, 0)), "Between markers".into(), "From one marker or chapter to another (pick them below); moving a marker moves the range".into()));
    v
}

/// Markers and chapters a range can run between: (id, "name  timecode").
fn range_marks(ed: &Editor) -> Vec<(u64, String)> {
    use super::editor::MarkerKind;
    ed.markers
        .iter()
        .filter(|m| m.id != 0 && matches!(m.kind, MarkerKind::Editor | MarkerKind::Chapter))
        .map(|m| (m.id, format!("{}  {}", if m.name.is_empty() { m.kind.label() } else { &m.name }, super::editor::timecode(m.t, ed.fps))))
        .collect()
}

/// Range: where tracking and the framing keep to (a Social, an area, or
/// between two markers / chapters), what it covers, or why it can't be used.
fn card_range(ui: &mut Ui, ed: &mut Editor, body: Rect, base: Option<&Clip>, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let step = rh + 6 * s;
    let lw = label_col(ui, Card::Range, false);
    let t = ed.program.position;
    let cur = ed.panel_range(base.map(|b| b.id));
    let mut y = body.y;
    let choices = range_choices(ed, base);
    let marks = range_marks(ed);
    {
        let x = row_label(ui, body, lw, y, "Keep to");
        let names: Vec<&str> = choices.iter().map(|c| c.1.as_str()).collect();
        let tips: Vec<&str> = choices.iter().map(|c| c.2.as_str()).collect();
        let on: Vec<bool> = choices.iter().map(|c| !matches!(c.0, Some(TrackRange::Marks(..))) || marks.len() >= 2).collect();
        let at = match cur {
            Some(TrackRange::Marks(..)) => choices.len() - 1,
            c => choices.iter().position(|q| q.0 == c).unwrap_or(0),
        };
        // (A range on something not over this clip shows by its name.)
        let face = (cur.is_some() && at == 0).then(|| cur.map(|r| ed.range_name(r))).flatten();
        let sw = crate::ui::form::select_w(ui, face.as_deref().unwrap_or(names[at]), (body.right() - x).max(40 * s).min(220 * s));
        if let Some(i) = crate::ui::form::select_face(ui, id("trk-range"), Rect::new(x, y, sw, rh), face.as_deref(), &names, &tips, at, &on) {
            let pick = match choices[i].0 {
                // Between markers: the ones either side of the playhead to start with.
                Some(TrackRange::Marks(..)) => {
                    let ts: Vec<(u64, f64)> = marks.iter().filter_map(|(mid, _)| ed.markers.iter().find(|m| m.id == *mid).map(|m| (m.id, m.t))).collect();
                    let k = ts.iter().rposition(|m| m.1 <= t + 1e-6).unwrap_or(0).min(ts.len().saturating_sub(2));
                    (ts.len() >= 2).then(|| TrackRange::Marks(ts[k].0, ts[k + 1].0))
                }
                r => r,
            };
            // (A Social picked here is the one the export picks too.)
            if let Some(TrackRange::Social(sid)) = pick {
                ed.shot_sel = Some(sid);
            }
            let msg = ed.set_track_range(pick, t);
            if !msg.is_empty() {
                out.push(Action::Notify(msg));
            }
        }
    }
    y += step;
    if let Some(TrackRange::Marks(a, z)) = cur {
        let names: Vec<&str> = marks.iter().map(|m| m.1.as_str()).collect();
        for (k, (label, mine, other)) in [("From", a, z), ("To", z, a)].into_iter().enumerate() {
            let x = row_label(ui, body, lw, y, label);
            let at = marks.iter().position(|m| m.0 == mine);
            let on: Vec<bool> = marks.iter().map(|m| m.0 != other).collect();
            let face = if at.is_none() { Some("(gone: pick one)") } else { None };
            let sw = crate::ui::form::select_w(ui, at.map_or("(gone: pick one)", |i| names[i]), (body.right() - x).max(40 * s).min(220 * s));
            if let Some(i) = crate::ui::form::select_face(ui, id_n("trk-rmark", k), Rect::new(x, y, sw, rh), face, &names, &[], at.unwrap_or(0), &on) {
                let r = if k == 0 { TrackRange::Marks(marks[i].0, z) } else { TrackRange::Marks(a, marks[i].0) };
                let msg = ed.set_track_range(Some(r), t);
                if !msg.is_empty() {
                    out.push(Action::Notify(msg));
                }
            }
            y += step;
        }
    }
    // What it covers (or why it can't be used).
    let (note, col) = match (cur, base) {
        (None, _) => ("Alt lets the scrubber past a range".to_string(), th.text_faint),
        (Some(r), _) if ed.range_times(r).is_none() => (
            match r {
                TrackRange::Social(_) => "Its Social is gone: pick another".to_string(),
                TrackRange::Area(_) => "Its area is gone: pick another".to_string(),
                TrackRange::Marks(..) => "A marker it used is gone: pick another".to_string(),
            },
            th.caution_text,
        ),
        (Some(r), Some(b)) if ed.range_on(b, Some(r)).is_none() => ("It doesn't cover this clip".to_string(), th.caution_text),
        (Some(r), _) => {
            let (a, z) = ed.range_times(r).unwrap_or_default();
            (format!("{} to {} ({:.1} s)", super::editor::timecode(a, ed.fps), super::editor::timecode(z, ed.fps), z - a), th.text_dim)
        }
    };
    ui.text_left(Rect::new(body.x, y, body.w, rh), &crate::gfx::font::ellipsize(&note, body.w, s), col);
}

/// The four steps, done ones ticked, the one to do now ringed, and what to do there.
fn steps(ui: &mut Ui, r: Rect, step: usize, hint: &str) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let d = rh - 4 * s;
    let link = 14 * s;
    let full: i32 = STEPS.iter().map(|n| d + 4 * s + ui.measure(n) + 6 * s).sum::<i32>() + 3 * link;
    // Narrow: numbers only, with the step to do now named.
    let named = |i: usize| full <= r.w || i == step;
    let mut x = r.x;
    for (i, name) in STEPS.iter().enumerate() {
        let c = Rect::new(x, r.y + 2 * s, d, d);
        let (done, now) = (i < step, i == step);
        if done {
            ui.c.fill_round_rect(c, d / 2, th.accent);
            ui.icon(c.shrink(3 * s), Icon::Check, th.on_accent);
        } else {
            ui.c.fill_round_rect(c, d / 2, if now { th.orange } else { th.text_faint });
            ui.c.fill_round_rect(c.shrink((2 * s).max(1)), d / 2, th.panel);
            ui.text_center(c, &(i + 1).to_string(), if now { th.orange } else { th.text_faint });
        }
        x += d + 4 * s;
        if named(i) {
            let w = ui.measure(name);
            ui.text_left(Rect::new(x, r.y, w + 2 * s, rh), name, if now { th.text } else if done { th.text_dim } else { th.text_faint });
            x += w + 6 * s;
        }
        if i + 1 < STEPS.len() {
            ui.c.fill_rect(Rect::new(x, r.y + rh / 2, link - 4 * s, s.max(1)), if done { th.accent } else { th.text_faint });
            x += link;
        }
    }
    ui.text_wrap(Rect::new(r.x, r.y + rh + 2 * s, r.w, r.h - rh - 2 * s), hint, th.text_dim);
}

/// A card: a rounded box with its title; returns the area for its rows.
fn card_box(ui: &mut Ui, r: Rect, title: &str) -> Rect {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = 8 * s;
    ui.c.fill_round_rect(r, 6 * s, th.panel_alt);
    ui.c.round_corners(r, 6 * s, th.panel);
    ui.outline(r, 6 * s, false);
    ui.text_left(Rect::new(r.x + pad, r.y + pad / 2, r.w - 2 * pad, rh), title, th.accent);
    Rect::new(r.x + pad, r.y + pad / 2 + rh + 2 * s, r.w - 2 * pad, r.h - pad - rh - 2 * s - pad / 2)
}

/// Label column for a card's rows: (label width incl. gap).
fn label_col(ui: &Ui, card: Card, narrow: bool) -> i32 {
    card.labels(narrow).iter().map(|l| ui.measure(l)).max().unwrap_or(0) + 8 * ui.s()
}

/// A row's label (right-aligned in the label column); returns the control's x.
fn row_label(ui: &mut Ui, body: Rect, lw: i32, y: i32, label: &str) -> i32 {
    let th = ui.th;
    let s = ui.s();
    ui.text_right(Rect::new(body.x, y, lw - 8 * s, ui.m.row_h), label, th.text_dim);
    body.x + lw
}

/// Follow: the subject (pick, New, Remove), the source and what it drives.
fn card_follow(ui: &mut Ui, ed: &mut Editor, body: Rect, base: Option<&Clip>, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let step = rh + 6 * s;
    let lw = label_col(ui, Card::Follow, false);
    let mut y = body.y;
    // Subject: pick one; New (the next box / point makes another); Remove.
    let mut x = row_label(ui, body, lw, y, "Subject");
    let subs = base.map(|b| subjects_of(ed, b.id)).unwrap_or_default();
    let btn = |ui: &Ui, t: &str| ui.measure(t) + 16 * s;
    let tail = btn(ui, "New") + 4 * s + btn(ui, "Remove");
    if subs.is_empty() {
        let w = (body.right() - x - tail - 4 * s).max(0);
        ui.text_left(Rect::new(x, y, w, rh), "box one on the picture", th.text_faint);
        x += w + 4 * s;
    } else {
        let names: Vec<String> = subs.iter().map(|(_, n, tracked)| if *tracked { n.clone() } else { format!("{n} (new)") }).collect();
        let refs: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
        let tips: Vec<&str> = subs.iter().map(|(_, _, tracked)| if *tracked { "Tracked: its path shows on the picture" } else { "Not tracked yet: Track both ways follows it" }).collect();
        let cur = subs.iter().position(|(sid, ..)| *sid == ed.subject_sel);
        let w = crate::ui::form::select_w(ui, refs[cur.unwrap_or(0)], (body.right() - x - tail - 4 * s).max(40 * s));
        let face = if cur.is_none() { Some("pick one") } else { None };
        if let Some(i) = crate::ui::form::select_face(ui, id("trk-sub"), Rect::new(x, y, w, rh), face, &refs, &tips, cur.unwrap_or(0), &[]) {
            ed.subject_sel = subs[i].0;
        }
        x += w + 4 * s;
    }
    let nb = Rect::new(x, y, btn(ui, "New"), rh);
    ui.tip(nb, "The next box or point on the picture makes a new subject (the others stay)");
    if ui.button(id("trk-new"), nb, "New") {
        ed.subject_sel = 0;
        out.push(Action::Notify("Drag a box around the next subject (or click a point) on the picture".into()));
    }
    let db = Rect::new(nb.right() + 4 * s, y, btn(ui, "Remove"), rh);
    ui.tip(db, "Remove the picked subject and its path (keyframes already written stay; Ctrl+Z brings it back)");
    if ui.button(id("trk-del"), db, "Remove") && ed.delete_subject(ed.subject_sel) {
        out.push(Action::Notify("Subject removed".into()));
    }
    y += step;
    // What it drives (Vertical / Zoom first for shorts). A feel to suit comes with it.
    {
        let x = row_label(ui, body, lw, y, "Drives");
        let drives: [(u8, &str, &str); 5] = [
            (2, "Vertical", "Keeps the subject framed in a vertical 9:16 crop (blue social keys: export a Social to use them; normal export ignores them). Select the video, box the person, then Track"),
            (4, "Zoom", "Zooms in and keeps the subject centred (blue social keys, or the edit's own keys: Framing > Writes to)"),
            (0, "Overlay", "The selected clip (a sticker, logo or picture above the subject's clip) follows the subject: select that overlay clip, then Track"),
            (1, "Mask", "The clip's mask (e.g. a blur over a face) follows the subject"),
            (3, "Title", "The title at the playhead follows the subject (select the subject's video clip): each layer keeps its place relative to it"),
        ];
        let labels: Vec<&str> = drives.iter().map(|(_, n, _)| *n).collect();
        let tips: Vec<&str> = drives.iter().map(|(_, _, t)| *t).collect();
        let cur = drives.iter().position(|(k, ..)| *k == ed.track_drive).unwrap_or(0);
        let sw = crate::ui::form::select_w(ui, labels[cur], (body.right() - x).max(40 * s).min(160 * s));
        if let Some(i) = crate::ui::form::select_tips(ui, id("trk-drive"), Rect::new(x, y, sw, rh), &labels, &tips, cur, &[]) {
            let k = drives[i].0;
            ed.track_drive = k;
            if k == 4 && ed.track_zoom < 1.25 && ed.track_zoom_end < 1.25 {
                (ed.track_zoom, ed.track_zoom_end) = (1.5, 1.5);
            }
            // A ready-made feel follows the drive (one tuned by hand stays).
            if ed.track_set.feel().is_some() {
                ed.track_set.set_feel(if frame_kind(k) > 0 { 1 } else { 3 });
            }
        }
    }
}

/// Framing (Vertical / Zoom): zoom from start to end, easing in and out,
/// clarity, which keys (Zoom), lead room and writing as it changes.
fn card_framing(ui: &mut Ui, ed: &mut Editor, body: Rect, base: Option<&Clip>, plan: Option<&FramePlan>, kind: u8) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let step = rh + 6 * s;
    let narrow = framing_narrow(ui, body.w);
    let lw = label_col(ui, Card::Framing, narrow);
    let zmax = plan.map(|p| p.geom.zmax).or_else(|| base.and_then(|b| ed.frame_geom(b, kind, super::track::clarity_limit(ed.track_set.clarity, kind))).map(|g| g.zmax)).unwrap_or(16.0);
    let mut y = body.y;
    // Zoom: from [-] 1.00x [+] to [-] 1.50x [+] (narrow: a row each); past
    // what stays clear: caution, with why.
    {
        let x = row_label(ui, body, lw, y, if narrow { "Start zoom" } else { "Zoom" });
        let col = |z: f32| if z > zmax + 1e-3 { th.caution_text } else { th.text };
        let held = format!(" (held at {zmax:.1}x by Clarity: the source would go soft past it)");
        let tip0 = format!("The zoom where the framing starts: 1x keeps the whole height; more is a tighter shot{}", if ed.track_zoom > zmax + 1e-3 { held.as_str() } else { "" });
        let tip1 = format!("The zoom where it ends: more than the start pushes in over the shot, less pulls out{}", if ed.track_zoom_end > zmax + 1e-3 { held.as_str() } else { "" });
        let d0 = stepper(ui, "trk-z0", x, y, &format!("{:.2}x", ed.track_zoom), col(ed.track_zoom), &tip0);
        let (x1, y1) = if narrow {
            y += step;
            (row_label(ui, body, lw, y, "End zoom"), y)
        } else {
            let tx = x + stepper_w(ui) + 4 * s;
            ui.text_left(Rect::new(tx, y, ui.measure("to") + 4 * s, rh), "to", th.text_dim);
            (tx + ui.measure("to") + 8 * s, y)
        };
        let d1 = stepper(ui, "trk-z1", x1, y1, &format!("{:.2}x", ed.track_zoom_end), col(ed.track_zoom_end), &tip1);
        let was = ed.track_zoom;
        ed.track_zoom = (ed.track_zoom + d0 as f32 * 0.25).clamp(1.0, 6.0);
        if (ed.track_zoom_end - was).abs() < 1e-4 && d0 != 0 {
            ed.track_zoom_end = ed.track_zoom; // (a steady zoom stays steady)
        } else {
            ed.track_zoom_end = (ed.track_zoom_end + d1 as f32 * 0.25).clamp(1.0, 6.0);
        }
    }
    y += step;
    // Ease: in [-] 0.6 s [+] out [-] off [+] (narrow: a row each).
    {
        let x = row_label(ui, body, lw, y, if narrow { "Ease in" } else { "Ease" });
        let show = |v: f32| if v <= 0.0 { "off".to_string() } else { format!("{v:.1} s") };
        let bump = |v: f32, d: i32| {
            let st = if v + d as f32 * 0.05 > 1.0 { 0.5 } else { 0.1 };
            (((v + d as f32 * st) * 10.0).round() / 10.0).clamp(0.0, 3.0)
        };
        let tip_in = "How long the framing takes to glide in from the picture before it (the whole picture, or the framing it follows on from): no cut into a zoom. Lock on at start (below) skips it";
        let lock = ed.track_set.lock_on;
        let in_txt = if lock { "locks on".to_string() } else { show(ed.track_set.ease_in) };
        let in_col = if lock { th.text_faint } else { th.text };
        let tip_out = "How long it takes to glide back out to the picture after it at the framing's end";
        let (d0, d1) = if narrow {
            let d0 = stepper(ui, "trk-ein", x, y, &in_txt, in_col, tip_in);
            y += step;
            let x = row_label(ui, body, lw, y, "Ease out");
            (d0, stepper(ui, "trk-eout", x, y, &show(ed.track_set.ease_out), th.text, tip_out))
        } else {
            let iw = ui.measure("in") + 4 * s;
            ui.text_left(Rect::new(x, y, iw, rh), "in", th.text_dim);
            let d0 = stepper(ui, "trk-ein", x + iw + 2 * s, y, &in_txt, in_col, tip_in);
            let ox = x + iw + 2 * s + stepper_w(ui) + 8 * s;
            let ow = ui.measure("out") + 4 * s;
            ui.text_left(Rect::new(ox, y, ow, rh), "out", th.text_dim);
            (d0, stepper(ui, "trk-eout", ox + ow + 2 * s, y, &show(ed.track_set.ease_out), th.text, tip_out))
        };
        if d0 != 0 {
            // (Easing again after locking on: from where it was.)
            ed.track_set.ease_in = if lock && d0 > 0 { ed.track_set.ease_in.max(0.1) } else { bump(ed.track_set.ease_in, d0) };
            ed.track_set.lock_on = ed.track_set.ease_in <= 0.0;
        }
        if d1 != 0 {
            ed.track_set.ease_out = bump(ed.track_set.ease_out, d1);
        }
    }
    y += step;
    // Clarity: how far it may enlarge the source.
    {
        let x = row_label(ui, body, lw, y, "Clarity");
        let names: Vec<&str> = CLARITY.iter().map(|c| c.0).collect();
        let tips: Vec<&str> = CLARITY.iter().map(|c| c.1).collect();
        let cur = (ed.track_set.clarity as usize).min(2);
        let sw = crate::ui::form::select_w(ui, names[cur], 120 * s);
        if let Some(i) = crate::ui::form::select_tips(ui, id("trk-clear"), Rect::new(x, y, sw, rh), &names, &tips, cur, &[]) {
            ed.track_set.clarity = i as u8;
        }
        let note = if zmax >= 16.0 { String::new() } else { format!("stays clear up to {zmax:.1}x") };
        let nx = x + sw + 8 * s;
        if !note.is_empty() && nx + ui.measure(&note) <= body.right() {
            ui.text_left(Rect::new(nx, y, body.right() - nx, rh), &note, th.text_faint);
        }
    }
    y += step;
    // Writes to (Zoom): blue social keys, or the edit's own.
    if kind == 2 {
        let x = row_label(ui, body, lw, y, "Writes to");
        let w = 2 * (ui.measure("The edit").max(ui.measure("Socials")) + 20 * s) + 4 * s;
        let r = Rect::new(x, y, w.min(body.right() - x), rh);
        ui.tip(r, "Socials: blue keys that only social exports use (the edit stays as it is). The edit: the clip's own keys, so the zoom plays in the edit and its export");
        if let Some(left) = crate::ui::form::pair(ui, id("trk-lane"), r, "Socials", "The edit", !ed.track_to_edit) {
            ed.track_to_edit = !left;
        }
        y += step;
    }
    // Lock on at start; lead room; writing as it changes.
    let cw = |ui: &Ui, t: &str| (ui.measure(t) + rh + 16 * s).min(body.w);
    let mut lock = ed.track_set.lock_on;
    let kb = Rect::new(body.x, y, cw(ui, "Lock on at start"), rh);
    ui.tip(kb, "On: the framing starts right on the subject. Off: it starts from the plain picture (no zoom, nothing moved; a keyframe of its own you can delete) and glides onto the subject over Ease in");
    if ui.checkbox(id("trk-lock"), kb, "Lock on at start", &mut lock) {
        ed.track_set.lock_on = lock;
        if !lock && ed.track_set.ease_in <= 0.0 {
            ed.track_set.ease_in = super::track::EASE;
        }
    }
    y += step;
    let mut lead = ed.track_set.lead;
    let lb = Rect::new(body.x, y, cw(ui, "Lead room"), rh);
    ui.tip(lb, "Leave room ahead of a moving subject: the frame leads the way it goes, like a camera operator would");
    if ui.checkbox(id("trk-lead"), lb, "Lead room", &mut lead) {
        ed.track_set.lead = lead;
    }
    y += step;
    let mut live = ed.track_live;
    let ub = Rect::new(body.x, y, cw(ui, "Update as I change"), rh);
    ui.tip(ub, "Write the framing again as soon as a setting here changes (each change is one undo step); off: Apply writes it");
    if ui.checkbox(id("trk-live"), ub, "Update as I change", &mut live) {
        ed.track_live = live;
    }
}

/// Feel: a ready-made feel or fine tuning, and what to follow besides the place.
fn card_feel(ui: &mut Ui, ed: &mut Editor, body: Rect) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let step = rh + 6 * s;
    let lw = label_col(ui, Card::Feel, false);
    let mut y = body.y;
    {
        let x = row_label(ui, body, lw, y, "Feel");
        let names: Vec<&str> = FEELS.iter().map(|f| f.0).collect();
        let tips: Vec<&str> = FEELS.iter().map(|f| f.1).collect();
        let cur = ed.track_set.feel();
        let sw = crate::ui::form::select_w(ui, "Balanced", 140 * s);
        let face = if cur.is_none() { Some("Custom") } else { None };
        if let Some(i) = crate::ui::form::select_face(ui, id("trk-feel"), Rect::new(x, y, sw, rh), face, &names, &tips, cur.unwrap_or(1), &[]) {
            ed.track_set.set_feel(i);
        }
        let cw = crate::app::timeline_popups::chip_w(ui, "Fine tune");
        let cr = Rect::new(x + sw + 6 * s, y, cw, rh);
        ui.tip(cr, "Show the four settings a feel is made of, to tune them by hand");
        if crate::app::timeline_popups::chip(ui, id("trk-tune"), cr, "Fine tune", ed.track_tune) {
            ed.track_tune = !ed.track_tune;
        }
    }
    y += step;
    if ed.track_tune {
        let set = ed.track_set;
        let items: [(&str, String, &str); 4] = [
            ("Smoothness", format!("{:.0}%", set.smooth * 100.0), "How softly it follows: low snaps to every look, high eases (no jumps)"),
            ("Still zone", format!("{:.1}%", set.dead * 100.0), "Moves smaller than this share of the picture are held still (no jitter)"),
            ("Search", format!("{} px", set.reach), "How far the subject may move between looks: larger for fast subjects, smaller is steadier"),
            ("Looks / s", format!("{:.0}", set.rate), "How often it looks (and keys): more for fast or shaky shots, fewer is quicker to track"),
        ];
        for (k, (name, val, tip)) in items.iter().enumerate() {
            let x = row_label(ui, body, lw, y, name);
            let d = stepper(ui, &format!("trk-set{k}"), x, y, val, th.text, tip) as f32;
            let st = &mut ed.track_set;
            match k {
                0 => st.smooth = ((st.smooth + d * 0.1) * 10.0).round() / 10.0,
                1 => st.dead = ((st.dead + d * 0.0025) * 10000.0).round() / 10000.0,
                2 => st.reach += d as i32 * 2,
                _ => st.rate += d * if st.rate + d * 0.5 >= 12.0 { 6.0 } else { 2.0 },
            }
            st.smooth = st.smooth.clamp(0.0, 1.0);
            st.dead = st.dead.clamp(0.0, 0.05);
            st.reach = st.reach.clamp(4, 48);
            st.rate = st.rate.clamp(4.0, 60.0);
            y += step;
        }
    }
    let cw = |ui: &Ui, t: &str| (ui.measure(t) + rh + 16 * s).min(body.w);
    let mut size = ed.track_set.size;
    let cb = Rect::new(body.x, y, cw(ui, "Follow its size"), rh);
    ui.tip(cb, "Follow the subject getting nearer or further: overlays and shapes grow and shrink with it; the zoom keeps it the same size on screen");
    if ui.checkbox(id("trk-size"), cb, "Follow its size", &mut size) {
        ed.track_set.size = size;
    }
    y += step;
    let mut turn = ed.track_set.turn;
    let tb = Rect::new(body.x, y, cw(ui, "Follow its turn"), rh);
    ui.tip(tb, "Follow the subject turning: overlays and titles turn with it; a path mask's points turn; a box or ellipse mask and the framing stay upright");
    if ui.checkbox(id("trk-turn"), tb, "Follow its turn", &mut turn) {
        ed.track_set.turn = turn;
    }
}

/// The part of the picture a framing keeps (x, y, w, h as shares): `kind` 1 a
/// vertical 9:16 crop, 2 a zoom (the picture's own shape), at `zoom` (1 = the
/// whole height), centred on the subject `s` as far as the picture allows.
/// `aspect`: the picture's width / height.
pub fn crop_window(kind: u8, zoom: f32, aspect: f32, s: (f32, f32)) -> (f32, f32, f32, f32) {
    let h = 1.0 / zoom.max(1.0);
    let w = if kind == 1 { (h * 9.0 / 16.0 / aspect.max(0.01)).min(1.0) } else { h };
    let x = (s.0 - w / 2.0).clamp(0.0, 1.0 - w);
    let y = (s.1 - h / 2.0).clamp(0.0, 1.0 - h);
    (x, y, w, h)
}

/// What the preview shows of a framing at the playhead: `kind` (0 none, 1
/// vertical, 2 zoom), its zoom, where the window aims (shares), where the
/// subject is, whether the clarity limit holds the zoom, and how far it is
/// into following (below 1 while easing in or out).
#[derive(Clone, Copy, Debug)]
pub struct FrameView {
    pub kind: u8,
    pub zoom: f32,
    pub aim: (f32, f32),
    pub subject: (f32, f32),
    pub held: bool,
    pub k: f32,
}

/// Draws the framing over the preview picture `pic` (only on this panel's own
/// preview): the cut-away parts dimmed, the kept window outlined, a line at
/// each edge the frame moved away from (an arrow the way it moves, how far),
/// a line from the picture's centre to the subject, and a readout.
/// `src`: the source picture's size in pixels. `seq`: the edit's frame size
/// (so the readout can warn when a zoom asks for more than the source holds sharply).
pub fn draw_framing(ui: &mut Ui, pic: Rect, v: &FrameView, src: (f32, f32), seq: (f32, f32)) {
    let th = ui.th;
    let s = ui.s();
    let (kind, zoom, subj) = (v.kind, v.zoom, v.subject);
    let px = |x: f32| pic.x + (x * pic.w as f32).round() as i32;
    let py = |y: f32| pic.y + (y * pic.h as f32).round() as i32;
    // The subject's offset from the picture's centre (a thin line).
    let (cx, cy) = (px(0.5), py(0.5));
    ui.c.line(cx, cy, px(subj.0), py(subj.1), s.max(1), with_alpha(th.text_faint, 200));
    ui.c.fill_rect(Rect::new(cx - 2 * s, cy - 2 * s, 4 * s, 4 * s), th.text_faint);
    if kind == 0 {
        return;
    }
    let (x, y, w, h) = crop_window(kind, zoom, src.0 / src.1, v.aim);
    let r = Rect::new(px(x), py(y), px(x + w) - px(x), py(y + h) - py(y));
    // Cut away: dimmed.
    // (Dark in both themes: it covers picture, not panel.)
    let dim = with_alpha(th.dark_ink, 170);
    ui.c.fill_rect(Rect::new(pic.x, pic.y, pic.w, r.y - pic.y), dim);
    ui.c.fill_rect(Rect::new(pic.x, r.bottom(), pic.w, pic.bottom() - r.bottom()), dim);
    ui.c.fill_rect(Rect::new(pic.x, r.y, r.x - pic.x, r.h), dim);
    ui.c.fill_rect(Rect::new(r.right(), r.y, pic.right() - r.right(), r.h), dim);
    ui.c.stroke_rect(r, s.max(1), if v.k < 0.999 { th.orange } else { th.accent });
    // How far the kept window moved from the middle of the picture to follow:
    // a line at the edge it moved away from, an arrow the way it went.
    let (dx, dy) = (x - (1.0 - w) / 2.0, y - (1.0 - h) / 2.0);
    let t = (2 * s).max(2);
    let a = 6 * s;
    if dx.abs() > 0.002 {
        let ex = if dx > 0.0 { r.x } else { r.right() - t };
        ui.c.fill_rect(Rect::new(ex, r.y, t, r.h), th.orange);
        let my = r.y + r.h / 2;
        let tip = if dx > 0.0 { ex + t + 3 * a } else { ex - 3 * a };
        let base = if dx > 0.0 { tip - 2 * a } else { tip + 2 * a };
        ui.c.fill_triangle([(tip, my), (base, my - a), (base, my + a)], th.orange);
        let lr = if dx > 0.0 { Rect::new(tip + 2 * s, my - ui.m.row_h / 2, 60 * s, ui.m.row_h) } else { Rect::new(tip - 62 * s, my - ui.m.row_h / 2, 60 * s, ui.m.row_h) };
        let label = format!("{:.0}%", dx.abs() * 100.0);
        if dx > 0.0 {
            ui.text_left(lr, &label, th.orange)
        } else {
            ui.text_right(lr, &label, th.orange)
        }
    }
    if dy.abs() > 0.002 {
        // Moved up: the line on the bottom edge, the arrow pointing up (and the other way round).
        let ey = if dy < 0.0 { r.bottom() - t } else { r.y };
        ui.c.fill_rect(Rect::new(r.x, ey, r.w, t), th.orange);
        let mx = r.x + r.w / 2;
        let tip = if dy < 0.0 { ey - 3 * a } else { ey + t + 3 * a };
        let base = if dy < 0.0 { tip + 2 * a } else { tip - 2 * a };
        ui.c.fill_triangle([(mx, tip), (mx - a, base), (mx + a, base)], th.orange);
        let lr = Rect::new(mx + a + 2 * s, if dy < 0.0 { tip } else { tip - ui.m.row_h }, 60 * s, ui.m.row_h);
        ui.text_left(lr, &format!("{:.0}%", dy.abs() * 100.0), th.orange);
    }
    // The window not aimed where it wants (the picture's edge stops it): shown.
    let (kx, ky) = (x + w / 2.0, y + h / 2.0);
    // (Only along a side the window is smaller than the picture: a 1x vertical
    // crop keeps the whole height and never moves up or down.)
    let stuck = v.k >= 0.999 && ((w < 0.999 && (kx - v.aim.0).abs() > 0.005) || (h < 0.999 && (ky - v.aim.1).abs() > 0.005));
    if stuck {
        ui.c.line(px(kx), py(ky), px(v.aim.0), py(v.aim.1), s.max(1), th.warn_text);
    }
    // Readout: kept source pixels and enlargement. Zoom warns when it asks for
    // more than the source holds sharply vs the edit's frame (e.g. 4K in 1080p → 2x).
    // Vertical already measures against a 1920-tall short (`up`); don't compare that to src/seq.
    let (cw, ch) = (w * src.0, h * src.1);
    let up = if kind == 1 { 1920.0 / ch.max(1.0) } else { zoom.max(1.0) / (src.1 / seq.1.max(1.0)).max(1e-3) };
    let soft = if kind == 1 { up > 2.0 + 1e-3 } else { up > 1.5 + 1e-3 };
    let name = if kind == 1 { "Vertical" } else { "Zoom" };
    let held = v.held && v.k >= 0.999;
    let mut msg = format!("{name} {zoom:.2}x: keeps {:.0} x {:.0} px, enlarged {up:.1}x", cw, ch);
    if soft {
        msg += " (soft)";
    }
    if held {
        msg += " · held to stay clear";
    }
    if v.k < 0.999 {
        msg += &format!(" · easing {:.0}%", v.k * 100.0);
    }
    if stuck {
        msg += " · the edge keeps it off centre";
    }
    let caution = (kind == 1 && up > 1.2) || (kind != 1 && up > 1.0 + 1e-3);
    // (On the dark strip over the picture: the dark theme's light colours in both themes.)
    let on_dark = &crate::ui::theme::NEON_DARK;
    let col = if stuck || soft {
        on_dark.warn_text
    } else if caution || held {
        on_dark.caution_text
    } else {
        on_dark.ok_text
    };
    let strip = Rect::new(pic.x, pic.bottom() - ui.m.row_h - 4 * s, pic.w, ui.m.row_h + 4 * s);
    ui.c.fill_rect(strip, with_alpha(th.dark_ink, 200));
    let msg = crate::gfx::font::ellipsize(&msg, strip.w - 8 * s, s);
    ui.text_center(strip, &msg, col);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kept window: centred on the subject, inside the picture, the right shape.
    #[test]
    fn crop_window_follows_and_stays_inside() {
        let a = 16.0 / 9.0;
        // Vertical at 1x: the whole height, 9:16 of it wide (a 1920 x 1080 picture: 607.5 px).
        let (x, y, w, h) = crop_window(1, 1.0, a, (0.5, 0.5));
        assert!((h - 1.0).abs() < 1e-6 && y.abs() < 1e-6);
        assert!((w * 1920.0 - 607.5).abs() < 0.5, "{}", w * 1920.0);
        assert!((x + w / 2.0 - 0.5).abs() < 1e-6);
        // Subject at the right edge: the window stops at the picture's edge.
        let (x, _, w, _) = crop_window(1, 1.0, a, (0.98, 0.5));
        assert!((x + w - 1.0).abs() < 1e-6);
        // Zoom 2x around a subject up and left: half the size, centred on it.
        let (x, y, w, h) = crop_window(2, 2.0, a, (0.4, 0.35));
        assert!((w - 0.5).abs() < 1e-6 && (h - 0.5).abs() < 1e-6);
        assert!((x - 0.15).abs() < 1e-6 && (y - 0.1).abs() < 1e-6);
    }

    /// TIEPHOID_SHOT_TRACK=<file.rgba>: the framing over a test picture (800 x 450,
    /// 2 x 2 panels: vertical / zoom, dark / light theme), saved for a look.
    #[test]
    fn framing_screenshot() {
        let Ok(out) = std::env::var("TIEPHOID_SHOT_TRACK") else { return };
        let (cw, chh) = (1600, 900);
        let mut c = crate::gfx::Canvas::new(cw, chh);
        let mut st = crate::ui::UiState::default();
        let inp = crate::ui::Input::default();
        for (k, th) in [&crate::ui::theme::NEON_DARK, &crate::ui::theme::NEON_LIGHT].into_iter().enumerate() {
            for (j, (kind, zoom, subj)) in [(1u8, 1.0f32, (0.66f32, 0.45f32)), (2, 2.5, (0.3, 0.3))].into_iter().enumerate() {
                let pic = Rect::new(j as i32 * 800, k as i32 * 450, 800, 450);
                // A test picture: a gradient with a grid.
                {
                    let w = cw as usize;
                    let px = c.pixels_mut();
                    for yy in pic.y..pic.bottom() {
                        for xx in pic.x..pic.right() {
                            let (u, v) = ((xx - pic.x) as u32 * 255 / 800, (yy - pic.y) as u32 * 255 / 450);
                            let g = if (xx - pic.x) % 80 == 0 || (yy - pic.y) % 80 == 0 { 40 } else { 0 };
                            px[yy as usize * w + xx as usize] = 0xFF00_0000 | ((40 + u / 3 + g) << 16) | ((60 + v / 3 + g) << 8) | (90 + g);
                        }
                    }
                }
                let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th, m: crate::ui::Metrics::new(1), blocked: false };
                let view = FrameView { kind, zoom, aim: subj, subject: subj, held: kind == 2, k: if k == 1 { 0.4 } else { 1.0 } };
                draw_framing(&mut ui, pic, &view, (1920.0, 1080.0), (1920.0, 1080.0));
                let (sx, sy) = (pic.x + (subj.0 * 800.0) as i32, pic.y + (subj.1 * 450.0) as i32);
                ui.c.stroke_rect(Rect::new(sx - 30, sy - 30, 60, 60), 2, th.accent);
            }
        }
        let raw: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
        std::fs::write(out, raw).unwrap();
    }
}
