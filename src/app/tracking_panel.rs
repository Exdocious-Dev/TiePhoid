//! The Subject / tracking panel: the subject's clip at the playhead on its
//! own preview, where a box is drawn around the subject; the tracked path over
//! it (green where the tracker was sure, orange where not, a dot per keyframe);
//! what the track drives (an overlay's place, the clip's mask, or the vertical
//! reframe), how smoothly it follows, and track forward / back / both ways.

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
    let ctrl_h = 5 * (rh + 4 * s) + 8 * s;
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
                    // Where it is now.
                    if let Some(p) = pts.iter().min_by(|a, b2| (a.0 - src_t).abs().total_cmp(&(b2.0 - src_t).abs())) {
                        let (x, y) = to_px(p.1, p.2);
                        ui.c.stroke_rect(Rect::new(x - 5 * s, y - 5 * s, 10 * s, 10 * s), s.max(1), th.playhead);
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
                if let Some((cx, cy, bw, bh)) = ed.track_box {
                    let (x0, y0) = to_px(cx - bw / 2.0, cy - bh / 2.0);
                    let (x1, y1) = to_px(cx + bw / 2.0, cy + bh / 2.0);
                    let br = Rect::new(x0, y0, (x1 - x0).max(2), (y1 - y0).max(2));
                    ui.c.fill_rect(br, with_alpha(th.accent, 40));
                    ui.c.stroke_rect(br, (2 * s).max(1), th.accent);
                } else {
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
