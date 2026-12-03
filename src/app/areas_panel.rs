//! The Areas panel: every area on the timeline (quiet times, recommendations,
//! should-cut areas) and the highlights, with where each starts, how long it
//! is and what type it is. Click one to go there; x deletes it; "Clear all
//! areas" removes every area (one undo step).

use super::editor::areas::MarkKind;
use super::editor::Editor;
use crate::gfx::Rect;
use crate::ui::{id, id_n, Ui};

/// Type name and colour of an area (the same colours as on the timeline).
pub fn area_type(q: &super::editor::areas::Area) -> (&'static str, u32) {
    match (q.kind, q.remove) {
        (MarkKind::Quiet, true) => ("Quiet time (cut)", crate::ui::theme::current().mark_quiet),
        (MarkKind::Quiet, false) => ("Quiet time (kept)", crate::ui::theme::current().mark_quiet),
        (_, true) => ("Should cut", crate::ui::theme::current().mark_should_cut),
        (_, false) => ("Recommendation", crate::ui::theme::current().mark_suggest),
    }
}

/// "12.4 s" or "1:05.2".
fn length_text(d: f64) -> String {
    if d < 60.0 {
        format!("{d:.1} s")
    } else {
        format!("{}:{:04.1}", (d / 60.0) as u32, d % 60.0)
    }
}

pub fn panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<crate::app::menu::Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    // Tabs: the areas, and Quiet times (finding them).
    let n_quiet = ed.areas.iter().filter(|a| a.kind == crate::app::editor::areas::MarkKind::Quiet).count();
    let (mut tx, ty) = (r.x + pad, r.y + pad);
    for (k, label) in ["Areas".to_string(), format!("Quiet times ({n_quiet})")].iter().enumerate() {
        let w = crate::app::timeline_popups::chip_w(ui, label);
        if crate::app::timeline_popups::chip(ui, crate::ui::id_n("ar-tab", k), Rect::new(tx, ty, w, rh), label, ed.areas_tab as usize == k) {
            ed.areas_tab = k as u8;
        }
        tx += w + 6 * s;
    }
    let r = Rect::new(r.x, ty + rh + 2 * s, r.w, (r.bottom() - ty - rh - 2 * s).max(0));
    if ed.areas_tab == 1 {
        let inner = Rect::new(r.x + pad, r.y + 4 * s, r.w - 2 * pad, (r.h - 4 * s - pad).max(0));
        crate::app::transcript::quiet_panel(ui, ed, inner, out);
        return;
    }
    // Summary at the top; Clear all (bottom left) and Finish (bottom right) in
    // a footer that stays put while the list scrolls.
    let head = Rect::new(r.x + pad, r.y + pad, r.w - 2 * pad, rh);
    // (+ 0.0: an empty sum is -0.0, which would read "-0.0 s".)
    let cut: f64 = ed.areas.iter().filter(|q| q.remove).map(|q| q.end - q.start).sum::<f64>() + 0.0;
    let summary = format!("{} area(s), {} highlight(s); {} cut", ed.areas.len(), ed.highlights.len(), length_text(cut));
    ui.text_left(head, &summary, th.text_dim);
    let foot = Rect::new(r.x + pad, r.bottom() - pad - rh, r.w - 2 * pad, rh);
    ui.c.hline(foot.x, foot.right(), foot.y - 5 * s, 1, th.border);
    let label = "Clear all areas";
    let bw = ui.measure(label) + 20 * s;
    let br = Rect::new(foot.x, foot.y, bw, rh);
    if ed.areas.is_empty() {
        ui.c.fill_round_rect(br, 4 * s, crate::gfx::with_alpha(th.button, 110));
        ui.text_center(br, label, th.text_faint);
    } else {
        if ui.button(id("ar-clear"), br, label) {
            let n = ed.clear_areas();
            ed.notice = Some(format!("Cleared {n} area(s); Ctrl+Z brings them back"));
        }
        ui.tip(br, "Remove every area (quiet times, recommendations, should-cut). One undo step; highlights stay.");
    }
    // Finish: which kinds it acts on (closed ones are cut, open ones cleared).
    let mut fx = head.x;
    let mut fy = head.bottom() + 6 * s;
    let label_f = "Finish acts on:";
    ui.text_left(Rect::new(fx, fy, ui.measure(label_f) + 6 * s, rh), label_f, th.text_dim);
    fx += ui.measure(label_f) + 10 * s;
    for (k, name) in ["Quiet times", "Cut areas", "Recommendations", "Markers"].iter().enumerate() {
        let text = format!("{} {name}", if ed.finish_kinds[k] { "[x]" } else { "[ ]" });
        let w = crate::app::timeline_popups::chip_w(ui, &text);
        if fx + w > head.right() && fx > head.x {
            fx = head.x;
            fy += rh + 4 * s;
        }
        if crate::app::timeline_popups::chip(ui, crate::ui::id_n("ar-fin", k), Rect::new(fx, fy, w, rh), &text, ed.finish_kinds[k]) {
            ed.finish_kinds[k] = !ed.finish_kinds[k];
        }
        ui.tip(Rect::new(fx, fy, w, rh), if k == 3 { "Ticked: Finish also clears the markers that only mark a place (editor and foul markers). Chapters always stay." } else { "Ticked kinds are finished: closed ones are cut, open ones (suggestions, kept areas) are cleared. Highlights always stay." });
        fx += w + 6 * s;
    }
    let fl = "Finish";
    let fw = ui.measure(fl) + 24 * s;
    let fr = Rect::new(foot.right() - fw, foot.y, fw, rh);
    ui.tip(fr, "Finish the ticked kinds: closed areas are cut, open ones cleared. One undo step.");
    if ui.accent_button(id("ar-finish"), fr, fl) {
        let f = ed.finish_areas(None);
        ed.notice = Some(format!("Finished: {} cut, {} cleared. Ctrl+Z to undo.", f.cuts, f.dismissed));
    }
    let head = Rect::new(head.x, fy, head.w, rh);
    // Column headings.
    let cols = Rect::new(r.x + pad, head.bottom() + 6 * s, r.w - 2 * pad, rh);
    let (cw_type, cw_start, cw_len) = (cols.w * 45 / 100, cols.w * 25 / 100, cols.w * 20 / 100);
    let col_x = [cols.x + 14 * s, cols.x + 14 * s + cw_type, cols.x + 14 * s + cw_type + cw_start];
    for (k, h) in ["Type", "Starts", "Length"].into_iter().enumerate() {
        ui.text_left(Rect::new(col_x[k], cols.y, [cw_type, cw_start, cw_len][k], rh), h, th.text_faint);
    }
    ui.c.hline(cols.x, cols.right(), cols.bottom(), 1, th.border);
    // Rows: areas then highlights, by start.
    let list = Rect::new(r.x, cols.bottom() + 2 * s, r.w, (foot.y - 8 * s - cols.bottom() - 2 * s).max(0));
    // (A note on the area, e.g. "Retake ..." or "Foul word", is shown instead of its type.)
    let mut rows: Vec<(f64, f64, String, u32, Option<usize>)> = ed.areas.iter().enumerate().map(|(i, q)| {
        let (t, c) = area_type(q);
        let name = if q.label.is_empty() { t.to_string() } else { format!("{t}: {}", q.label) };
        (q.start, q.end - q.start, name, c, Some(i))
    }).collect();
    rows.extend(ed.highlights.iter().map(|h| (h.start, h.end - h.start, "Highlight".to_string(), crate::ui::theme::current().mark_highlight, None)));
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    if rows.is_empty() {
        ui.text_wrap(Rect::new(list.x + pad, list.y + 4 * s, list.w - 2 * pad, 3 * rh), "No areas yet. Quiet times finds them, or drag one out on the timeline with the area tools.", th.text_faint);
        return;
    }
    let row_h = rh + 4 * s;
    let content = rows.len() as i32 * row_h;
    let list = ui.vscroll(id("ar-bar"), list, &mut ed.areas_scroll, content, 40 * s);
    ui.c.push_clip(list);
    let mut delete = None;
    for (k, (start, len, kind, col, area)) in rows.iter().enumerate() {
        let rr = Rect::new(list.x + pad, list.y + k as i32 * row_h - ed.areas_scroll, list.w - 2 * pad, row_h - 2 * s);
        if rr.bottom() < list.y || rr.y > list.bottom() {
            continue;
        }
        let xw = 20 * s;
        let main = Rect::new(rr.x, rr.y, rr.w - xw - 6 * s, rr.h);
        let b = ui.press(id_n("ar-row", k), main);
        if b.hovered {
            ui.c.fill_round_rect(rr, 3 * s, th.button_hover);
        }
        ui.c.fill_round_rect(Rect::new(rr.x + 2 * s, rr.y + (rr.h - 8 * s) / 2, 8 * s, 8 * s), 2 * s, *col);
        ui.text_left(Rect::new(col_x[0], rr.y, cw_type, rr.h), kind, th.text);
        ui.text_left(Rect::new(col_x[1], rr.y, cw_start, rr.h), &ed.timecode(*start), th.text_dim);
        ui.text_left(Rect::new(col_x[2], rr.y, cw_len, rr.h), &length_text(*len), th.text_dim);
        ui.tip(main, "Go to its start");
        if b.clicked {
            ed.program.position = *start;
        }
        if let Some(i) = area {
            let xr = Rect::new(rr.right() - xw, rr.y + (rr.h - xw) / 2, xw, xw);
            if ui.button(id_n("ar-x", k), xr, "x") {
                delete = Some(*i);
            }
            ui.tip(xr, "Delete this area (Ctrl+Z brings it back)");
        }
    }
    ui.c.pop_clip();
    if let Some(i) = delete {
        ed.delete_area(i);
    }
}

impl Editor {
    /// Removes every area (one undo step); returns how many there were.
    pub fn clear_areas(&mut self) -> usize {
        let n = self.areas.len();
        if n > 0 {
            self.areas_edit("Clear all areas");
            self.areas.clear();
            self.area_drag = None;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_are_typed_and_clear_all_undoes() {
        let mut ed = Editor::default();
        ed.add_area(1.0, 3.0, MarkKind::Quiet, "", true);
        ed.add_area(10.0, 12.0, MarkKind::Review, "", false);
        let names: Vec<&str> = ed.areas.iter().map(|q| area_type(q).0).collect();
        assert_eq!(names, ["Quiet time (cut)", "Recommendation"]);
        assert_eq!(length_text(2.0), "2.0 s");
        assert_eq!(length_text(65.25), "1:05.2");
        assert_eq!(ed.clear_areas(), 2);
        assert!(ed.areas.is_empty());
        ed.undo();
        assert_eq!(ed.areas.len(), 2);
    }
}
