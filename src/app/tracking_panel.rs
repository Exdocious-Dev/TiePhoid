//! The Subject / tracking panel: the subject's clip at the playhead on its
//! own preview, where a box is drawn around the subject; the tracked path over
//! it (green where the tracker was sure, orange where not, a dot per keyframe);
//! what the track drives (an overlay's place, the clip's mask, or the vertical
//! reframe), how smoothly it follows, and track forward / back / both ways.
//!
//! The preview also shows the framing that following gives (only here: the
//! program monitor shows nothing but the picture): the followed subject's
//! box, the part a vertical 9:16 crop or a zoom keeps (the rest dimmed), lines
//! at the edges the frame moves away from with the direction and how far, and
//! how much the kept part would be enlarged.

use super::editor::Editor;
use super::menu::Action;
use crate::gfx::{with_alpha, Rect};
use crate::ui::{id, id_n, Ui};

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
    // Settings and buttons take the bottom; the preview the rest.
    let ctrl_h = 6 * (rh + 4 * s) + 8 * s;
    let (view, ctrl) = if inner.h > ctrl_h + 60 * s { (Rect::new(inner.x, inner.y, inner.w, inner.h - ctrl_h), Rect::new(inner.x, inner.bottom() - ctrl_h, inner.w, ctrl_h)) } else { (Rect::default(), inner) };
    let base = ed.subject_base(t);
    // ---- the preview
    if view.h > 20 * s {
        ui.c.fill_round_rect(view, 4 * s, th.panel_alt);
        match &base {
            None => ui.text_center(view, "Select a clip: an overlay over the subject's clip, or the clip itself", th.text_faint),
            Some(b) => {
                let m = ed.media_item(b.media).cloned();
                let (vw, vh) = m.as_ref().and_then(|m| m.info.video().map(|v| (v.width as i32, v.height as i32))).unwrap_or((16, 9));
                let (mut w, mut h) = (view.w - 8 * s, (view.w - 8 * s) * vh.max(1) / vw.max(1));
                if h > view.h - 8 * s {
                    h = view.h - 8 * s;
                    w = h * vw.max(1) / vh.max(1);
                }
                let pic = view.center_sized(w.max(1), h.max(1));
                let src_t = b.src_at(t.clamp(b.start, b.end() - 1e-3));
                if let Some(m) = &m {
                    if let super::video::FrameState::Ready(f) | super::video::FrameState::Pending(Some(f)) = ed.video.frame_at(b.media, b.stream, &m.info.path, src_t) {
                        let im = f.rgb();
                        ui.c.blit_scaled(pic, &im.px, im.w, im.h);
                    } else {
                        ui.text_center(pic, "reading the picture...", th.text_faint);
                    }
                }
                let to_px = |x: f32, y: f32| (pic.x + (x * pic.w as f32) as i32, pic.y + (y * pic.h as f32) as i32);
                // The subject now (on the tracked path, else the box drawn) and the framing around it.
                let subject = subject_at(ed, b.id, src_t);
                draw_framing(ui, pic, ed.track_frame, ed.track_zoom, (vw.max(1) as f32, vh.max(1) as f32), subject.map(|s| (s.0, s.1)));
                // The last track on this clip: its path, coloured by how sure it was.
                if ed.track_path.0 == b.id {
                    let pts = &ed.track_path.1;
                    for w2 in pts.windows(2) {
                        let ((x0, y0), (x1, y1)) = (to_px(w2[0].1, w2[0].2), to_px(w2[1].1, w2[1].2));
                        let col = if w2[1].3 > 0.6 { th.accent } else { th.orange };
                        ui.c.line(x0, y0, x1, y1, s.max(1), col);
                    }
                    for p in pts.iter().step_by(3) {
                        let (x, y) = to_px(p.1, p.2);
                        ui.c.fill_rect(Rect::new(x - s, y - s, 2 * s, 2 * s), th.keyframe);
                    }
                    // The followed subject now: the box at its place on the path.
                    if let Some((sx, sy, sure)) = subject {
                        let (bw, bh) = ed.track_box.map(|b| (b.2, b.3)).unwrap_or((0.08, 0.08));
                        let (x0, y0) = to_px(sx - bw / 2.0, sy - bh / 2.0);
                        let (x1, y1) = to_px(sx + bw / 2.0, sy + bh / 2.0);
                        let col = if sure > 0.6 { th.accent } else { th.orange };
                        ui.c.stroke_rect(Rect::new(x0, y0, (x1 - x0).max(2), (y1 - y0).max(2)), (2 * s).max(1), col);
                        let (cx, cy) = to_px(sx, sy);
                        ui.c.line(cx - 4 * s, cy, cx + 4 * s, cy, s.max(1), col);
                        ui.c.line(cx, cy - 4 * s, cx, cy + 4 * s, s.max(1), col);
                    }
                }
                // The subject box (drawn by dragging on the picture).
                let pb = ui.behave(id("trk-pic"), pic);
                let share = |mx: i32, my: i32| (((mx - pic.x) as f32 / pic.w.max(1) as f32).clamp(0.0, 1.0), ((my - pic.y) as f32 / pic.h.max(1) as f32).clamp(0.0, 1.0));
                if pb.hovered && ui.inp.pressed[0] {
                    ed.track_drag = Some(share(ui.inp.mx, ui.inp.my));
                }
                if let Some((x0, y0)) = ed.track_drag {
                    let (x1, y1) = share(ui.inp.mx, ui.inp.my);
                    let (bw, bh) = ((x1 - x0).abs(), (y1 - y0).abs());
                    if bw > 0.01 && bh > 0.01 {
                        ed.track_box = Some(((x0 + x1) / 2.0, (y0 + y1) / 2.0, bw, bh));
                    }
                    if !ui.inp.down[0] {
                        ed.track_drag = None;
                    }
                }
                // The box drawn (the subject picked), while there is no path to show it moving.
                if let Some((cx, cy, bw, bh)) = ed.track_box.filter(|_| ed.track_path.0 != b.id || ed.track_drag.is_some()) {
                    let (x0, y0) = to_px(cx - bw / 2.0, cy - bh / 2.0);
                    let (x1, y1) = to_px(cx + bw / 2.0, cy + bh / 2.0);
                    let br = Rect::new(x0, y0, (x1 - x0).max(2), (y1 - y0).max(2));
                    ui.c.fill_rect(br, with_alpha(th.accent, 40));
                    ui.c.stroke_rect(br, (2 * s).max(1), th.accent);
                } else if ed.track_box.is_none() {
                    ui.text_center(Rect::new(pic.x, pic.bottom() - rh - 4 * s, pic.w, rh), "Drag a box around the subject", th.clip_ink);
                }
                ui.tip(pic, "Drag a box around what to follow. After tracking, its path shows here: green where the tracker was sure, orange where it wasn't (check those)");
            }
        }
    }
    // ---- what it drives, settings, buttons
    let mut y = ctrl.y + 4 * s;
    let label_w = 96 * s;
    let row = |y: i32| Rect::new(ctrl.x, y, ctrl.w, rh);
    ui.text_left(Rect::new(ctrl.x, y, label_w, rh), "Drives", th.text_dim);
    let mut x = ctrl.x + label_w;
    let drives_y = y;
    for (k, (name, tip)) in [
        ("Overlay", "The selected clip (a sticker, logo or title above the subject's clip) follows the subject"),
        ("Mask", "The selected clip's mask (e.g. a blur over a face) follows the subject"),
        ("Reframe", "The vertical 9:16 crop follows the subject (Reframe for vertical)"),
        ("Title", "The title at the playhead follows the subject (select the subject's video clip): each layer keeps its place relative to it"),
    ]
    .into_iter()
    .enumerate()
    {
        let bw = ui.measure(name) + 16 * s;
        if x + bw > ctrl.right() {
            break; // (a narrow panel: the rest stay as they are)
        }
        let br = Rect::new(x, drives_y, bw, rh);
        ui.tip(br, tip);
        if super::timeline_popups::chip(ui, id_n("trk-drive", k), br, name, ed.track_drive == k as u8) {
            ed.track_drive = k as u8;
        }
        x += bw + 4 * s;
    }
    y += rh + 4 * s;
    // What the preview shows of the framing: off, vertical 9:16, zoom; the zoom.
    ui.text_left(Rect::new(ctrl.x, y, label_w, rh), "Preview", th.text_dim);
    let mut x = ctrl.x + label_w;
    for (k, (name, tip)) in [
        ("Off", "Only the picture and the subject"),
        ("Vertical 9:16", "What a vertical (short-form) crop following the subject keeps; the dimmed sides are cut away"),
        ("Zoom", "What a full-screen zoom keeping the subject in the middle keeps; the dimmed edges are cut away"),
    ]
    .into_iter()
    .enumerate()
    {
        let bw = ui.measure(name) + 16 * s;
        if x + bw > ctrl.right() {
            break;
        }
        let br = Rect::new(x, y, bw, rh);
        ui.tip(br, tip);
        if super::timeline_popups::chip(ui, id_n("trk-frame", k), br, name, ed.track_frame == k as u8) {
            ed.track_frame = k as u8;
            if k == 2 && ed.track_zoom < 1.25 {
                ed.track_zoom = 2.0;
            }
        }
        x += bw + 4 * s;
    }
    if ed.track_frame > 0 && x + 2 * rh + 60 * s <= ctrl.right() {
        let mb = Rect::new(x + 8 * s, y, rh, rh);
        let vb = Rect::new(mb.right() + 4 * s, y, 52 * s, rh);
        let pb2 = Rect::new(vb.right() + 4 * s, y, rh, rh);
        ui.text_center(vb, &format!("{:.2}x", ed.track_zoom), th.text);
        ui.tip(vb, "Zoom: 1x keeps the whole height; more is a tighter shot (for a far-away subject)");
        let (minus, plus) = (ui.button(id("trk-zm"), mb, "-"), ui.button(id("trk-zp"), pb2, "+"));
        let step = (plus as i32 - minus as i32) as f32 * 0.25;
        ed.track_zoom = (ed.track_zoom + step).clamp(1.0, 6.0);
    }
    y += rh + 4 * s;
    // Smoothness, still zone and reach: [-] value [+].
    let set = ed.track_set;
    let rows: [(&str, String, &str); 3] = [
        ("Smoothness", format!("{:.0}%", set.smooth * 100.0), "How softly it follows: low snaps to every look, high eases (no jumps). Changes the next track"),
        ("Still zone", format!("{:.1}%", set.dead * 100.0), "Moves smaller than this share of the picture are held still (no jitter)"),
        ("Search", format!("{} px", set.reach), "How far the subject may move between looks (12 a second): larger for fast subjects, smaller is steadier"),
    ];
    for (k, (name, val, tip)) in rows.iter().enumerate() {
        let rr = row(y);
        ui.text_left(Rect::new(rr.x, y, label_w, rh), name, th.text_dim);
        ui.tip(rr, tip);
        let mb = Rect::new(rr.x + label_w, y, rh, rh);
        let vb = Rect::new(mb.right() + 4 * s, y, 60 * s, rh);
        let pb2 = Rect::new(vb.right() + 4 * s, y, rh, rh);
        ui.text_center(vb, val, th.text);
        let (minus, plus) = (ui.button(id_n("trk-m", k), mb, "-"), ui.button(id_n("trk-p", k), pb2, "+"));
        let st = &mut ed.track_set;
        let step = (plus as i32 - minus as i32) as f32;
        match k {
            0 => st.smooth = (st.smooth + step * 0.1).clamp(0.0, 1.0),
            1 => st.dead = (st.dead + step * 0.0025).clamp(0.0, 0.05),
            _ => st.reach = (st.reach + step as i32 * 2).clamp(4, 48),
        }
        y += rh + 4 * s;
    }
    // Track forward / back / both, clear; progress while tracking.
    let mut x = ctrl.x;
    if let Some(j) = &ed.tracking {
        let done = j.done.load(std::sync::atomic::Ordering::Relaxed).min(j.total);
        ui.text_left(Rect::new(x, y, ctrl.w, rh), &format!("Tracking... {done} / {} looks", j.total), th.text);
        ui.st.animating = true;
        return;
    }
    for (k, (name, tip)) in [
        ("Track forward", "From the playhead to the clip's end"),
        ("Track back", "From the playhead back to the clip's start"),
        ("Both ways", "Forward from the playhead, then back to the start"),
        ("Clear", "Forget the box and the path (keyframes already written stay; Ctrl+Z takes a track back)"),
    ]
    .into_iter()
    .enumerate()
    {
        let bw = ui.measure(name) + 16 * s;
        if x + bw > ctrl.right() && x > ctrl.x {
            break;
        }
        let br = Rect::new(x, y, bw, rh);
        ui.tip(br, tip);
        let clicked = if k == 0 { ui.accent_button(id_n("trk-go", k), br, name) } else { ui.button(id_n("trk-go", k), br, name) };
        if clicked {
            let msg = match k {
                0 => ed.start_subject(t, false),
                1 => ed.start_subject(t, true),
                2 => ed.start_subject_both(t),
                _ => {
                    ed.track_box = None;
                    ed.track_path = (0, Vec::new());
                    "Tracking box and path cleared".into()
                }
            };
            out.push(Action::Notify(msg));
        }
        x += bw + 4 * s;
    }
}

/// The subject at source time `t` of clip `clip`: on the last tracked path
/// (interpolated, with how sure the tracker was), else the centre of the box
/// drawn. Shares of the picture.
pub fn subject_at(ed: &Editor, clip: u64, t: f64) -> Option<(f32, f32, f32)> {
    let pts = &ed.track_path.1;
    if ed.track_path.0 == clip && !pts.is_empty() {
        let i = pts.partition_point(|p| p.0 < t);
        let p = if i == 0 || i >= pts.len() {
            pts[i.min(pts.len() - 1)]
        } else {
            let (a, b) = (pts[i - 1], pts[i]);
            let k = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)) as f32 } else { 0.0 };
            (t, a.1 + (b.1 - a.1) * k, a.2 + (b.2 - a.2) * k, a.3.min(b.3))
        };
        return Some((p.1, p.2, p.3));
    }
    ed.track_box.map(|b| (b.0, b.1, 1.0))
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

/// Draws the framing over the preview picture `pic` (only on this panel's own
/// preview): the cut-away parts dimmed, the kept window outlined, a line at
/// each edge the frame moved away from (an arrow the way it moves, how far),
/// a line from the picture's centre to the subject, and a readout.
/// `src`: the source picture's size in pixels.
pub fn draw_framing(ui: &mut Ui, pic: Rect, kind: u8, zoom: f32, src: (f32, f32), subject: Option<(f32, f32)>) {
    let th = ui.th;
    let s = ui.s();
    let Some(subj) = subject else { return };
    let px = |x: f32| pic.x + (x * pic.w as f32).round() as i32;
    let py = |y: f32| pic.y + (y * pic.h as f32).round() as i32;
    // The subject's offset from the picture's centre (a thin line).
    let (cx, cy) = (px(0.5), py(0.5));
    ui.c.line(cx, cy, px(subj.0), py(subj.1), s.max(1), with_alpha(th.text_faint, 200));
    ui.c.fill_rect(Rect::new(cx - 2 * s, cy - 2 * s, 4 * s, 4 * s), th.text_faint);
    if kind == 0 {
        return;
    }
    let (x, y, w, h) = crop_window(kind, zoom, src.0 / src.1, subj);
    let r = Rect::new(px(x), py(y), px(x + w) - px(x), py(y + h) - py(y));
    // Cut away: dimmed.
    // (Dark in both themes: it covers picture, not panel.)
    let dim = with_alpha(th.dark_ink, 170);
    ui.c.fill_rect(Rect::new(pic.x, pic.y, pic.w, r.y - pic.y), dim);
    ui.c.fill_rect(Rect::new(pic.x, r.bottom(), pic.w, pic.bottom() - r.bottom()), dim);
    ui.c.fill_rect(Rect::new(pic.x, r.y, r.x - pic.x, r.h), dim);
    ui.c.fill_rect(Rect::new(r.right(), r.y, pic.right() - r.right(), r.h), dim);
    ui.c.stroke_rect(r, s.max(1), th.accent);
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
        if dx > 0.0 { ui.text_left(lr, &label, th.orange) } else { ui.text_right(lr, &label, th.orange) }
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
    // The subject not in the middle of the kept window (the picture's edge stops it): shown.
    let (kx, ky) = (x + w / 2.0, y + h / 2.0);
    // (Only along a side the window is smaller than the picture: a 1x vertical
    // crop keeps the whole height and never moves up or down.)
    let stuck = (w < 0.999 && (kx - subj.0).abs() > 0.005) || (h < 0.999 && (ky - subj.1).abs() > 0.005);
    if stuck {
        ui.c.line(px(kx), py(ky), px(subj.0), py(subj.1), s.max(1), th.warn_text);
    }
    // Readout: the kept part in source pixels and how much it is enlarged
    // (a vertical short is 1080 x 1920; a zoom fills the source's own size).
    let (cw, ch) = (w * src.0, h * src.1);
    let up = if kind == 1 { 1920.0 / ch.max(1.0) } else { zoom.max(1.0) };
    let name = if kind == 1 { "Vertical 9:16" } else { "Zoom" };
    let mut msg = format!("{name}: keeps {:.0} x {:.0} px, enlarged {up:.1}x", cw, ch);
    if stuck {
        msg += ", the picture's edge keeps the subject off centre";
    }
    let col = if stuck || up > 2.0 { th.warn_text } else if up > 1.2 { th.caution_text } else { th.ok_text };
    let strip = Rect::new(pic.x, pic.bottom() - ui.m.row_h - 4 * s, pic.w, ui.m.row_h + 4 * s);
    ui.c.fill_rect(strip, with_alpha(th.dark_ink, 200));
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
                draw_framing(&mut ui, pic, kind, zoom, (1920.0, 1080.0), Some(subj));
                let (sx, sy) = (pic.x + (subj.0 * 800.0) as i32, pic.y + (subj.1 * 450.0) as i32);
                ui.c.stroke_rect(Rect::new(sx - 30, sy - 30, 60, 60), 2, th.accent);
            }
        }
        let raw: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
        std::fs::write(out, raw).unwrap();
    }
}
