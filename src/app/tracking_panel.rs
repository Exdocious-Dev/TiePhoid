//! The Subject / tracking panel: the subject's clip at the playhead on its
//! own preview, where boxes are dragged around subjects or points clicked
//! (several per clip; the panel works on one at a time). Each tracked path is
//! drawn over it (green where the tracker was sure, orange where unsure, red
//! where it lost the subject), live while tracking; dragging a subject's
//! marker corrects its path there, and tracking again from the playhead
//! re-tracks from the corrected place. A strip under the picture shows how
//! sure the track was over the whole clip. What the track drives: an
//! overlay's place, the clip's mask, a title, a vertical 9:16 crop or a zoom
//! (with a push-in from a start to an end zoom); Switch here hands the
//! framing over to another subject from the playhead on.
//!
//! The preview also shows the framing that following gives (only here: the
//! program monitor shows nothing but the picture): the followed subject's
//! box, the part a vertical 9:16 crop or a zoom keeps (the rest dimmed), lines
//! at the edges the frame moves away from with the direction and how far, and
//! how much the kept part would be enlarged.

use super::editor::Editor;
use super::menu::Action;
use super::track::Subject;
use super::tracker::{TrackPt, LOST};
use crate::gfx::{with_alpha, Rect};
use crate::ui::{id, id_n, Ui};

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

/// A [-] value [+] stepper at `x` (right-aligned label, then controls); returns -1, 0 or +1 and the right edge.
fn stepper(ui: &mut Ui, wid: &str, x: i32, y: i32, label: &str, label_w: i32, val: &str, tip: &str) -> (i32, i32) {
    let (s, rh) = (ui.s(), ui.m.row_h);
    let th = ui.th;
    // Preferences: labels right-align against the shared centre line; controls butt up after.
    ui.text_right(Rect::new(x, y, label_w, rh), label, th.text_dim);
    let mb = Rect::new(x + label_w, y, rh, rh);
    let vb = Rect::new(mb.right() + 2 * s, y, 50 * s, rh);
    let pb = Rect::new(vb.right() + 2 * s, y, rh, rh);
    ui.tip(Rect::new(x, y, pb.right() - x, rh), tip);
    ui.text_center(vb, val, th.text);
    let (m, p) = (ui.button(id_n(wid, 0), mb, "-"), ui.button(id_n(wid, 1), pb, "+"));
    (p as i32 - m as i32, pb.right())
}

/// Width a stepper takes (`label_w` already includes the gap before the minus).
fn stepper_w(ui: &Ui, label_w: i32) -> i32 {
    label_w + 2 * ui.m.row_h + 54 * ui.s()
}

/// Width of the track-action button row (content size).
fn actions_w(ui: &Ui, has_social: bool) -> i32 {
    let s = ui.s();
    let names = ["Track forward", "Track back", "Both ways", "Apply", "Switch here", "Clear framing keys"];
    let n = if has_social { 6 } else { 5 };
    let mut w = 0;
    for name in names.iter().take(n) {
        w += ui.measure(name) + 16 * s + 4 * s;
    }
    (w - 4 * s).max(0)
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
    // Settings and buttons take the bottom; the preview (and its sureness strip) the rest.
    // Three columns (source | settings | framing) when wide; a single stack when narrow.
    let gap = 6 * s;
    let row_step0 = rh + gap;
    let pad_box0 = 8 * s;
    // Rough three-column content width to pick control height before measuring labels.
    let use_three_h = inner.w >= 520 * s + 2 * pad_box0;
    let ctrl_rows = if use_three_h { 6 } else { 13 };
    let ctrl_h = ctrl_rows * row_step0 + 2 * pad_box0 + 8 * s;
    let (view, ctrl) = if inner.h > ctrl_h + 60 * s { (Rect::new(inner.x, inner.y, inner.w, inner.h - ctrl_h), Rect::new(inner.x, inner.bottom() - ctrl_h, inner.w, ctrl_h)) } else { (Rect::default(), inner) };
    let base = ed.subject_base(t);
    // The live path while this clip is being tracked.
    let live: Vec<TrackPt> = match (&ed.tracking, &base) {
        (Some(j), Some(b)) if j.base == b.id => j.live.lock().map(|l| l.clone()).unwrap_or_default(),
        _ => Vec::new(),
    };
    // ---- the preview
    if view.h > 20 * s {
        let strip_h = 8 * s;
        let pv = Rect::new(view.x, view.y, view.w, view.h - strip_h - gap);
        ui.c.fill_round_rect(pv, 4 * s, th.panel_alt);
        match &base {
            None => ui.text_center(pv, "Select the video clip on the timeline, then drag a box around what to follow", th.text_faint),
            Some(b) => {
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
                // The framing around the panel's subject (zoom at this point of a push-in).
                let active = subs.iter().find(|q| q.id == sel);
                if let Some(a) = active {
                    let (x, y, _, size) = a.at_time(src_t);
                    let z = zoom_at(ed, a, src_t) / if ed.track_set.size { size.max(0.2) } else { 1.0 };
                    draw_framing(
                        ui,
                        pic,
                        ed.track_frame,
                        z.max(1.0),
                        (vw.max(1) as f32, vh.max(1) as f32),
                        (ed.width.max(1) as f32, ed.height.max(1) as f32),
                        Some((x, y)),
                    );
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
                    let near = subs.iter().map(|q| {
                        let (x, y, _, _) = q.at_time(src_t);
                        let (cx, cy) = to_px(x, y);
                        (q.id, (cx - mx).abs().max((cy - my).abs()))
                    }).filter(|&(_, d)| d <= 8 * s).min_by_key(|&(_, d)| d);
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
                // The sureness strip: the panel's subject over the clip, the playhead on it.
                let sr = Rect::new(view.x, pv.bottom() + gap, view.w, strip_h);
                ui.c.fill_round_rect(sr, 2 * s, th.panel_alt);
                let (a0, a1) = (b.in_point, b.src_end().max(b.in_point + 1e-3));
                let sx = |src: f64| sr.x + (((src - a0) / (a1 - a0)).clamp(0.0, 1.0) * sr.w as f64) as i32;
                let path: &[TrackPt] = if live.is_empty() { active.map_or(&[], |a| &a.path[..]) } else { &live };
                for w2 in path.windows(2) {
                    if w2[1].t - w2[0].t > 0.5 {
                        continue;
                    }
                    let (x0, x1) = (sx(w2[0].t.min(w2[1].t)), sx(w2[0].t.max(w2[1].t)));
                    ui.c.fill_rect(Rect::new(x0, sr.y + s, (x1 - x0).max(1), sr.h - 2 * s), sure_col(ui, w2[1].sure));
                }
                let ph = sx(src_t);
                ui.c.fill_rect(Rect::new(ph - s / 2, sr.y - s, s.max(1), sr.h + 2 * s), th.text);
                let sb = ui.behave(id("trk-strip"), sr);
                ui.tip(sr, "How sure the track was over the clip (green sure, orange unsure, red lost). Click to go there");
                if sb.hovered && ui.inp.down[0] {
                    let k = ((ui.inp.mx - sr.x) as f64 / sr.w.max(1) as f64).clamp(0.0, 1.0);
                    ed.program.position = b.t_at(a0 + k * (a1 - a0)).clamp(b.start, b.end() - 1e-3);
                }
            }
        }
    }
    // ---- subjects, what it drives, settings, buttons
    // Layout: content-hugging box with left | middle | right columns (fills the void;
    // falls back to a single stack when the panel is too narrow).
    let row_step = rh + gap;
    let pad_box = 8 * s;
    let col_gap = 20 * s;
    let has_social = base.as_ref().and_then(|c| ed.clip(c.id)).is_some_and(|c| !c.social_keys.is_empty());

    // Measure column widths from their labels + controls (not the dock width).
    let left_labels = ["Subjects", "Source", "Drives"];
    let mid_labels = ["Smoothness", "Still zone", "Search", "Looks / s"];
    let right_labels = ["Framing", "Start", "End"];
    // Probe FormCol against a generous width so label_w is content-driven, not half-panel capped.
    let probe_w = 400 * s;
    let left_probe = crate::ui::form::FormCol::new(ui, 0, probe_w, &left_labels);
    let mid_probe = crate::ui::form::FormCol::new(ui, 0, probe_w, &mid_labels);
    let right_probe = crate::ui::form::FormCol::new(ui, 0, probe_w, &right_labels);
    let left_lw = left_probe.label_w + left_probe.gap;
    let mid_lw = mid_probe.label_w + mid_probe.gap;
    let right_lw = right_probe.label_w + right_probe.gap;
    let src_face = ed.shot_sel.and_then(|id| ed.shots.iter().find(|sh| sh.id == id).map(|sh| sh.name.as_str())).unwrap_or("Selected clip");
    let drive_face = match ed.track_drive {
        4 => "Zoom",
        0 => "Overlay",
        1 => "Mask",
        3 => "Title",
        _ => "Vertical",
    };
    let frame_face = ["Off", "9:16", "Zoom"][(ed.track_frame as usize).min(2)];
    let left_ctrl_w = crate::ui::form::select_w(ui, src_face, 180 * s)
        .max(crate::ui::form::select_w(ui, drive_face, 160 * s))
        .max(ui.measure("Follow its size") + rh + 16 * s);
    let mid_col_w = stepper_w(ui, mid_lw);
    let right_col_w = stepper_w(ui, right_lw).max(crate::ui::form::select_w(ui, frame_face, 100 * s) + right_lw);
    let left_col_w = left_lw + left_ctrl_w;
    let three_w = left_col_w + col_gap + mid_col_w + col_gap + right_col_w;
    let subjects_tail = ui.measure("New") + ui.measure("Remove") + 40 * s;
    let subjects_w = left_lw + subjects_tail + 120 * s; // room for a couple of chips
    let act_w = actions_w(ui, has_social);
    let content_w = three_w.max(subjects_w).max(act_w);
    let box_w = (content_w + 2 * pad_box).min(ctrl.w);
    let use_three = ctrl.w >= three_w + 2 * pad_box;
    // Wide: subjects + 4 body rows + actions. Narrow stack: subjects + source/drives/followx2 + 4 settings + framing/start/end + actions.
    let body_rows = if use_three { 4 } else { 11 }; // source/drives/followx2 + 4 settings + framing/start/end
    let box_h = (1 + body_rows + 1) * row_step + 2 * pad_box;
    let box_w = if use_three { box_w } else { ctrl.w.min((stepper_w(ui, mid_lw.max(left_lw).max(right_lw)) + 2 * pad_box).max(act_w + 2 * pad_box).max(240 * s)) };
    let box_x = ctrl.x + ((ctrl.w - box_w) / 2).max(0);
    let box_y = ctrl.y + ((ctrl.h - box_h) / 2).max(0);
    let chrome = Rect::new(box_x, box_y, box_w, box_h.min(ctrl.h));
    // Hug the controls: rounded field chrome, not a full-bleed empty strip.
    ui.c.fill_round_rect(chrome, 6 * s, th.panel_alt);
    ui.c.round_corners(chrome, 6 * s, th.panel);
    ui.outline(chrome, 6 * s, false);

    let inner_x = chrome.x + pad_box;
    let inner_w = chrome.w - 2 * pad_box;
    let mut y = chrome.y + pad_box;
    let subj_form = crate::ui::form::FormCol::new(ui, inner_x, inner_w, &left_labels);
    let subj_lw = subj_form.label_w + subj_form.gap;

    // Subjects of this clip: pick one; New (the next box / point makes another); Remove.
    ui.text_right(Rect::new(inner_x, y, subj_form.label_w, rh), "Subjects", th.text_dim);
    let mut x = inner_x + subj_lw;
    let base_id = base.as_ref().map_or(0, |b| b.id);
    let subs: Vec<(u64, String, bool)> = ed.subjects.iter().filter(|q| q.clip == base_id).map(|q| (q.id, q.name.clone(), q.path.is_empty())).collect();
    let tail = ui.measure("New") + ui.measure("Remove") + 40 * s;
    for (k, (sid, name, fresh)) in subs.iter().enumerate() {
        let bw = ui.measure(name) + 16 * s;
        if x + bw > chrome.right() - pad_box - tail {
            break;
        }
        let br = Rect::new(x, y, bw, rh);
        ui.tip(br, if *fresh { "Not tracked yet" } else { "Tracked: its path shows on the preview" });
        if super::timeline_popups::chip(ui, id_n("trk-sub", k), br, name, ed.subject_sel == *sid) {
            ed.subject_sel = *sid;
        }
        x += bw + 4 * s;
    }
    let nb = Rect::new(x, y, ui.measure("New") + 16 * s, rh);
    ui.tip(nb, "The next box or point makes a new subject (the others stay)");
    if ui.button(id("trk-new"), nb, "New") {
        ed.subject_sel = 0;
    }
    let db = Rect::new(nb.right() + 4 * s, y, ui.measure("Remove") + 16 * s, rh);
    ui.tip(db, "Remove the picked subject and its path (keyframes already written stay; Ctrl+Z brings it back)");
    if ui.button(id("trk-del"), db, "Remove") && ed.delete_subject(ed.subject_sel) {
        out.push(Action::Notify("Subject removed".into()));
    }
    y += row_step;

    let (left_x, mid_x, right_x) = if use_three {
        (inner_x, inner_x + left_col_w + col_gap, inner_x + left_col_w + col_gap + mid_col_w + col_gap)
    } else {
        (inner_x, inner_x, inner_x)
    };
    let y_body = y;

    // ---- LEFT: Source / Drives / Follow
    {
        let mut ly = y_body;
        let left_form = crate::ui::form::FormCol::new(ui, left_x, if use_three { left_col_w } else { inner_w }, &left_labels);
        // Source: selected clip, or a Social (range) — Vertical / Zoom write blue keys.
        {
            let cr = left_form.label(ui, ly, rh, "Source");
            let mut labels: Vec<String> = vec!["Selected clip".into()];
            let mut tips: Vec<String> = vec!["Track on the selected video clip. Vertical / Zoom still write blue social keys (normal export ignores them)".into()];
            let mut ids: Vec<Option<u64>> = vec![None];
            for sh in &ed.shots {
                labels.push(sh.name.clone());
                tips.push("Track for this Social: blue keys only; export that Social to use them. Normal export is unchanged".into());
                ids.push(Some(sh.id));
            }
            let cur = ids.iter().position(|id| *id == ed.shot_sel).unwrap_or(0);
            let label_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
            let tip_refs: Vec<&str> = tips.iter().map(|s| s.as_str()).collect();
            let sw = crate::ui::form::select_w(ui, label_refs[cur], cr.w.min(180 * s));
            if let Some(i) = crate::ui::form::select_tips(ui, id("trk-src"), Rect::new(cr.x, cr.y, sw, rh), &label_refs, &tip_refs, cur, &[]) {
                ed.shot_sel = ids[i];
            }
        }
        ly += row_step;
        // What it drives (compact select; Vertical / Zoom first for shorts).
        {
            let cr = left_form.label(ui, ly, rh, "Drives");
            let drives: [(u8, &str, &str); 5] = [
                (2, "Vertical", "Keeps the subject framed in a vertical 9:16 crop (blue social keys — export a Social to use them; normal export ignores them). Select the video, box the person, then Track"),
                (4, "Zoom", "Zooms in and keeps the subject centred (blue social keys; zooms further near edges so there are no bars). Export a Social to use them"),
                (0, "Overlay", "The selected clip (a sticker, logo or picture above the subject's clip) follows the subject — select that overlay clip, then Track"),
                (1, "Mask", "The clip's mask (e.g. a blur over a face) follows the subject"),
                (3, "Title", "The title at the playhead follows the subject (select the subject's video clip): each layer keeps its place relative to it"),
            ];
            let labels: Vec<&str> = drives.iter().map(|(_, n, _)| *n).collect();
            let tips: Vec<&str> = drives.iter().map(|(_, _, t)| *t).collect();
            let cur = drives.iter().position(|(k, ..)| *k == ed.track_drive).unwrap_or(0);
            let sw = crate::ui::form::select_w(ui, labels[cur], cr.w.min(160 * s));
            if let Some(i) = crate::ui::form::select_tips(ui, id("trk-drive"), Rect::new(cr.x, cr.y, sw, rh), &labels, &tips, cur, &[]) {
                let k = drives[i].0;
                ed.track_drive = k;
                match k {
                    2 => ed.track_frame = 1,
                    4 => {
                        ed.track_frame = 2;
                        if ed.track_zoom < 1.25 && ed.track_zoom_end < 1.25 {
                            (ed.track_zoom, ed.track_zoom_end) = (2.0, 2.0);
                        }
                    }
                    _ => {}
                }
            }
        }
        ly += row_step;
        // Follow size / turn (single-action checkboxes — not multi-select chrome).
        let mut size = ed.track_set.size;
        let cb = Rect::new(left_x, ly, (ui.measure("Follow its size") + rh + 16 * s).min(if use_three { left_col_w } else { inner_w }), rh);
        ui.tip(cb, "Follow the subject getting nearer or further: overlays and shapes grow and shrink with it; the zoom keeps it the same size on screen");
        if ui.checkbox(id("trk-size"), cb, "Follow its size", &mut size) {
            ed.track_set.size = size;
        }
        ly += row_step;
        let mut turn = ed.track_set.turn;
        let tb = Rect::new(left_x, ly, (ui.measure("Follow its turn") + rh + 16 * s).min(if use_three { left_col_w } else { inner_w }), rh);
        ui.tip(tb, "Follow the subject turning: overlays and titles turn with it; a path mask's points turn; a box or ellipse mask and the framing stay upright");
        if ui.checkbox(id("trk-turn"), tb, "Follow its turn", &mut turn) {
            ed.track_set.turn = turn;
        }
        if !use_three {
            y = ly + row_step;
        }
    }

    // ---- MIDDLE: Smoothness / Still zone / Search / Looks
    {
        let mut my = if use_three { y_body } else { y };
        let set = ed.track_set;
        let items: [(&str, String, &str); 4] = [
            ("Smoothness", format!("{:.0}%", set.smooth * 100.0), "How softly it follows: low snaps to every look, high eases (no jumps)"),
            ("Still zone", format!("{:.1}%", set.dead * 100.0), "Moves smaller than this share of the picture are held still (no jitter)"),
            ("Search", format!("{} px", set.reach), "How far the subject may move between looks: larger for fast subjects, smaller is steadier"),
            ("Looks / s", format!("{:.0}", set.rate), "How often it looks (and keys): more for fast or shaky shots, fewer is quicker to track"),
        ];
        let mid_form = crate::ui::form::FormCol::new(ui, mid_x, if use_three { mid_col_w } else { inner_w }, &mid_labels);
        let set_lw = mid_form.label_w + mid_form.gap;
        for (k, (name, val, tip)) in items.iter().enumerate() {
            let (d, _) = stepper(ui, &format!("trk-set{k}"), mid_x, my, name, set_lw, val, tip);
            let st = &mut ed.track_set;
            let d = d as f32;
            match k {
                0 => st.smooth = (st.smooth + d * 0.1).clamp(0.0, 1.0),
                1 => st.dead = (st.dead + d * 0.0025).clamp(0.0, 0.05),
                2 => st.reach = (st.reach + d as i32 * 2).clamp(4, 48),
                _ => st.rate = (st.rate + d * if st.rate + d * 0.5 >= 12.0 { 6.0 } else { 2.0 }).clamp(4.0, 60.0),
            }
            my += row_step;
        }
        if !use_three {
            y = my;
        }
    }

    // ---- RIGHT: Framing + Start/End zoom
    {
        let mut fy = if use_three { y_body } else { y };
        let right_form = crate::ui::form::FormCol::new(ui, right_x, if use_three { right_col_w } else { inner_w }, &right_labels);
        let zl = right_form.label_w + right_form.gap;
        let cr = right_form.label(ui, fy, rh, "Framing");
        let frames = [
            ("Off", "Only the picture and the subjects"),
            ("9:16", "What a vertical (short-form) crop following the subject keeps; the dimmed sides are cut away"),
            ("Zoom", "What a full-screen zoom keeping the subject in the middle keeps; the dimmed edges are cut away"),
        ];
        let labels: Vec<&str> = frames.iter().map(|(n, _)| *n).collect();
        let tips: Vec<&str> = frames.iter().map(|(_, t)| *t).collect();
        let cur = (ed.track_frame as usize).min(2);
        let sw = crate::ui::form::select_w(ui, labels[cur], cr.w.min(100 * s));
        if let Some(i) = crate::ui::form::select_tips(ui, id("trk-frame"), Rect::new(cr.x, cr.y, sw, rh), &labels, &tips, cur, &[]) {
            ed.track_frame = i as u8;
        }
        fy += row_step;
        let (d, _) = stepper(ui, "trk-z0", right_x, fy, "Start", zl, &format!("{:.2}x", ed.track_zoom), "The zoom where the tracked stretch starts: 1x keeps the whole height; more is a tighter shot (a far-away subject)");
        fy += row_step;
        let (d2, _) = stepper(ui, "trk-z1", right_x, fy, "End", zl, &format!("{:.2}x", ed.track_zoom_end), "The zoom where the stretch ends: more than the start pushes in over the shot, less pulls out");
        let was = ed.track_zoom;
        ed.track_zoom = (ed.track_zoom + d as f32 * 0.25).clamp(1.0, 6.0);
        if (ed.track_zoom_end - was).abs() < 1e-4 && d != 0 {
            ed.track_zoom_end = ed.track_zoom;
        } else {
            ed.track_zoom_end = (ed.track_zoom_end + d2 as f32 * 0.25).clamp(1.0, 6.0);
        }
        y = if use_three { y_body + 4 * row_step } else { fy + row_step };
    }

    // Track forward / back / both, apply, switch; progress while tracking.
    let mut x = inner_x;
    if let Some(j) = &ed.tracking {
        let done = j.done.load(std::sync::atomic::Ordering::Relaxed).min(j.total);
        ui.text_left(Rect::new(x, y, (inner_w - 80 * s).max(40 * s), rh), &format!("Tracking... {done} / {} looks", j.total), th.text);
        let sb = Rect::new(chrome.right() - pad_box - 70 * s, y, 70 * s, rh);
        ui.tip(sb, "Stop here: what was followed so far is kept");
        if ui.button(id("trk-stop"), sb, "Stop") {
            out.push(Action::Notify(ed.stop_track()));
        }
        ui.st.animating = true;
        return;
    }
    for (k, (name, tip)) in [
        ("Track forward", "From the playhead to the clip's end (from where the subject is on its path here: after a correction, this re-tracks from it)"),
        ("Track back", "From the playhead back to the clip's start"),
        ("Both ways", "Forward from the playhead, then back to the start"),
        ("Apply", "Write the subject's path to what Drives says again (after changing a setting, a correction, or for a second overlay)"),
        ("Switch here", "Several subjects: what Drives says follows the picked subject from the playhead on (eased over half a second); before it keeps following the one before"),
        ("Clear framing keys", "Remove all Vertical / Zoom (blue) keyframes on this clip — the clip and subjects stay; Ctrl+Z brings the keys back"),
    ]
    .into_iter()
    .enumerate()
    {
        let bw = ui.measure(name) + 16 * s;
        if x + bw > chrome.right() - pad_box && x > inner_x {
            break;
        }
        let br = Rect::new(x, y, bw, rh);
        ui.tip(br, tip);
        if k == 5 && !has_social {
            continue;
        }
        let clicked = if k == 0 { ui.accent_button(id_n("trk-go", k), br, name) } else { ui.button(id_n("trk-go", k), br, name) };
        if clicked {
            let msg = match k {
                0 => ed.start_subject(t, false),
                1 => ed.start_subject(t, true),
                2 => ed.start_subject_both(t),
                3 => ed.apply_subject(t),
                5 => base.as_ref().map(|c| ed.clear_social_keys(c.id)).unwrap_or_else(|| "Select a video clip".into()),
                _ => ed.switch_subject(t, 0.5),
            };
            out.push(Action::Notify(msg));
        }
        x += bw + 4 * s;
    }
}

/// The zoom at source time `s` of a subject's tracked stretch (the push-in
/// from the panel's start zoom to its end zoom over the path).
fn zoom_at(ed: &Editor, sub: &Subject, s: f64) -> f32 {
    let (z0, z1) = (ed.track_zoom, ed.track_zoom_end);
    match (sub.path.first(), sub.path.last()) {
        (Some(a), Some(b)) if b.t > a.t => z0 + (z1 - z0) * (((s - a.t) / (b.t - a.t)).clamp(0.0, 1.0) as f32),
        _ => z0,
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

/// Draws the framing over the preview picture `pic` (only on this panel's own
/// preview): the cut-away parts dimmed, the kept window outlined, a line at
/// each edge the frame moved away from (an arrow the way it moves, how far),
/// a line from the picture's centre to the subject, and a readout.
/// `src`: the source picture's size in pixels. `seq`: the edit's frame size
/// (so the readout can warn when a zoom asks for more than the source holds sharply).
pub fn draw_framing(ui: &mut Ui, pic: Rect, kind: u8, zoom: f32, src: (f32, f32), seq: (f32, f32), subject: Option<(f32, f32)>) {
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
    // Readout: kept source pixels and enlargement. Zoom warns when it asks for
    // more than the source holds sharply vs the edit's frame (e.g. 4K in 1080p → 2x).
    // Vertical already measures against a 1920-tall short (`up`); don't compare that to src/seq.
    let (cw, ch) = (w * src.0, h * src.1);
    let up = if kind == 1 { 1920.0 / ch.max(1.0) } else { zoom.max(1.0) };
    let sharp = if kind == 1 { 1.0 } else { (src.0 / seq.0.max(1.0)).min(src.1 / seq.1.max(1.0)).max(1.0) };
    let soft = if kind == 1 { up > 2.0 } else { up > sharp + 0.01 };
    let name = if kind == 1 { "Vertical 9:16" } else { "Zoom" };
    let mut msg = format!("{name}: keeps {:.0} x {:.0} px, enlarged {up:.1}x", cw, ch);
    if kind != 1 && soft {
        msg += &format!(" (soft past {sharp:.1}x for this source)");
    }
    if stuck {
        msg += ", the picture's edge keeps the subject off centre";
    }
    let caution = (kind == 1 && up > 1.2) || (kind != 1 && up > sharp * 0.85);
    let col = if stuck || soft {
        th.warn_text
    } else if caution {
        th.caution_text
    } else {
        th.ok_text
    };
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
                draw_framing(&mut ui, pic, kind, zoom, (1920.0, 1080.0), (1920.0, 1080.0), Some(subj));
                let (sx, sy) = (pic.x + (subj.0 * 800.0) as i32, pic.y + (subj.1 * 450.0) as i32);
                ui.c.stroke_rect(Rect::new(sx - 30, sy - 30, 60, 60), 2, th.accent);
            }
        }
        let raw: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
        std::fs::write(out, raw).unwrap();
    }
}
