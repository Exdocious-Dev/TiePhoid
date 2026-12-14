//! The Titles panel: "Create a custom title..." (opens the Title designer),
//! then your custom titles, then the built-in ones (ready-made for videos:
//! subscribe, newsletter, credits roll, like and comment; then plain ones), each with a small
//! picture. Drag one onto the timeline (as with media: Shift places it
//! freely, Ctrl exactly there with nothing moved, Alt makes room); Edit opens
//! it in the designer first.

use super::design::{self, Design};
use super::editor::Editor;
use super::menu::Action;
use crate::gfx::{rgb, Rect};
use crate::ui::{id, id_n, Ui};

/// The presets: (your custom titles, the built-in ones: ready-made for videos
/// first). Custom ones are read from disk at most every few seconds (not every frame).
fn presets() -> (Vec<(std::path::PathBuf, Design)>, Vec<Design>) {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};
    thread_local! {
        static CACHE: RefCell<Option<(Instant, Vec<(std::path::PathBuf, Design)>, Vec<Design>)>> = const { RefCell::new(None) };
    }
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if let Some((t, mine, built)) = c.as_ref() {
            if t.elapsed() < Duration::from_secs(3) {
                return (mine.clone(), built.clone());
            }
        }
        let mine = design::saved_presets();
        let mut built = design::template_presets();
        built.extend(design::builtin_presets());
        *c = Some((Instant::now(), mine.clone(), built.clone()));
        (mine, built)
    })
}

pub fn titles_tab(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    let mut y = r.y + pad;
    // The way into the designer.
    let br = Rect::new(r.x + pad, y, r.w - 2 * pad, rh + 6 * s);
    if ui.accent_button(id("tt-create"), br, "Create a custom title...") {
        out.push(Action::OpenTitleDesigner(None));
    }
    ui.tip(br, "Opens the Title designer: text and picture layers, any font, sizes, colours, and keyframed place, scale, opacity and turn. Save it as a custom title to reuse it in any project.");
    y += br.h + pad;
    ui.text_left(Rect::new(r.x + pad, y, r.w - 2 * pad, rh), "Drag a title onto the timeline (it goes on the Titles bar).", th.text_faint);
    y += rh + 2 * s;
    // Tiles: picture on top, name and Edit below; custom first, then built in.
    let list = Rect::new(r.x, y, r.w, (r.bottom() - y).max(0));
    let (mine, built) = presets();
    // Room for the scroll bar at the right edge.
    let list_full = list;
    let list = Rect::new(list.x, list.y, (list.w - ui.bar_w() - 2 * s).max(0), list.h);
    let tile_w = (150 * s).min(list.w - 2 * pad).max(60 * s);
    let cols = ((list.w - pad) / (tile_w + pad)).max(1);
    let tile_w = (list.w - pad) / cols - pad;
    let pic_h = tile_w * 9 / 16;
    let tile_h = pic_h + rh + 6 * s;
    let head_h = rh + 4 * s;
    let rows = |n: usize| (n as i32 + cols - 1) / cols;
    let empty_msg = "None yet: make one with \"Create a custom title...\" (or Edit a built-in one) and press \"Save as custom title\".";
    let empty_h = ui.wrap_h(list.w - 2 * pad - 8 * s, empty_msg) + 8 * s;
    let mine_h = if mine.is_empty() { empty_h + pad } else { rows(mine.len()) * (tile_h + pad) };
    let content = 2 * head_h + mine_h + rows(built.len()) * (tile_h + pad) + pad;
    ui.vscroll(id("tt-bar"), list_full, &mut ed.titles_scroll, content, 40 * s);
    ui.c.push_clip(list);
    let mut yy = list.y - ed.titles_scroll;
    let mine_paths: Vec<std::path::PathBuf> = mine.iter().map(|(p, _)| p.clone()).collect();
    let mine: Vec<Design> = mine.into_iter().map(|(_, d)| d).collect();
    for (sec, (label, items)) in [("Custom", &mine), ("Built in", &built)].into_iter().enumerate() {
        let hr = Rect::new(list.x + pad, yy, list.w - 2 * pad, head_h);
        ui.text_left(hr, &format!("{label} ({})", items.len()), th.text_dim);
        ui.c.hline(hr.x, hr.right(), hr.bottom() - 2 * s, 1, th.border);
        yy += head_h;
        if items.is_empty() {
            let er = Rect::new(list.x + pad, yy, list.w - 2 * pad, empty_h);
            ui.text_wrap(er.shrink(4 * s), empty_msg, th.text_faint);
            yy += empty_h + pad;
            continue;
        }
        for (i, d) in items.iter().enumerate() {
            let key = sec * 10_000 + i;
            let (cx, cy) = (i as i32 % cols, i as i32 / cols);
            let tr = Rect::new(list.x + pad + cx * (tile_w + pad), yy + cy * (tile_h + pad), tile_w, tile_h);
            if tr.bottom() < list.y || tr.y > list.bottom() {
                continue;
            }
            let pic = Rect::new(tr.x, tr.y, tr.w, pic_h);
            let b = ui.press(id_n("tt-tile", key), pic);
            ui.c.fill_round_rect(tr, 4 * s, if b.hovered { th.button_hover } else { th.panel_alt });
            ui.c.fill_rect(pic.shrink(2 * s), rgb(20, 22, 28));
            // The preset at its middle moment (after any fly-in).
            design::draw_canvas(ui.c, pic.shrink(2 * s), d, (d.len * 0.5).min(2.0));
            if b.held && ui.inp.pressed[0] {
                ed.title_new_drag = Some((Box::new(d.clone()), (ui.inp.mx, ui.inp.my), false));
            }
            // Right-click: Edit, and Delete for your own.
            if ui.hover(tr) && ui.inp.pressed[1] {
                let path = if sec == 0 { mine_paths.get(i).cloned() } else { None };
                ed.titles_menu = Some((ui.inp.mx, ui.inp.my, path, Box::new(d.clone()), true));
            }
            let name = if d.name.is_empty() { format!("Title {}", i + 1) } else { d.name.clone() };
            ui.tip(pic, &format!("{name} ({:.1} s): drag it onto the timeline. Shift: place freely; Ctrl: exactly there, nothing moves; Alt: make room. Right-click: edit{}", d.len, if sec == 0 { " or delete it" } else { "" }));
            let ew = ui.measure("Edit") + 12 * s;
            let row = Rect::new(tr.x + 4 * s, pic.bottom() + 3 * s, tr.w - ew - 10 * s, rh);
            ui.c.push_clip(row);
            ui.text_left(row, &name, th.text);
            ui.c.pop_clip();
            let er = Rect::new(tr.right() - ew - 3 * s, pic.bottom() + 3 * s, ew, rh);
            if ui.button(id_n("tt-edit", key), er, "Edit") {
                out.push(Action::EditTitle(Box::new(d.clone())));
            }
            ui.tip(er, "Open it in the Title designer to change it before placing it");
        }
        yy += rows(items.len()) * (tile_h + pad);
    }
    ui.c.pop_clip();
}

/// A title tile's right-click menu: Edit in the Title designer, and for your
/// own, Delete (asks first).
pub fn draw_menu(ui: &mut Ui, ed: &mut Editor, out: &mut Vec<Action>) {
    let Some((px, py, path, d, fresh)) = ed.titles_menu.take() else { return };
    let mut entries = vec!["Edit in the Title designer...".to_string()];
    if path.is_some() {
        entries.push("Delete...".into());
    }
    let danger = path.as_ref().map(|_| 1);
    let (choice, mr) = super::library::lib_menu(ui, px, py, &entries, danger, "tt-menu");
    match choice {
        Some(0) => out.push(Action::EditTitle(d)),
        Some(_) => {
            if let Some(p) = path {
                out.push(Action::DeleteTitlePreset(p, false));
            }
        }
        None => {
            let (mx, my) = ui.mouse();
            let away = (ui.inp.pressed[0] || ui.inp.pressed[1]) && !mr.contains(mx, my) && !fresh;
            if !away && !ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
                ed.titles_menu = Some((px, py, path, d, false));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A custom title's tile: right-click opens its menu, and Delete in it
    /// asks to delete that title's file (a built-in one has no Delete).
    #[test]
    fn custom_titles_have_a_right_click_menu_with_delete() {
        use crate::gfx::{Canvas, Rect};
        use crate::ui::{theme::DARK, Input, Metrics, Ui, UiState};
        let mut d = super::design::builtin_presets()[0].clone();
        d.name = "Menu test title".into();
        let path = super::design::save_preset(&d, "Menu test title").unwrap();
        let mut ed = super::Editor::default();
        let (mut st, mut inp) = (UiState::default(), Input { inside: true, ..Default::default() });
        let mut c = Canvas::new(400, 900);
        let mut out = Vec::new();
        let mut frame = |ed: &mut super::Editor, st: &mut UiState, inp: &mut Input, out: &mut Vec<super::Action>| {
            // (As the app does: with a menu open, the panel under it takes no clicks.)
            let mut ui = Ui { c: &mut c, inp, st, th: &DARK, m: Metrics::new(1), blocked: ed.menu_open() };
            super::titles_tab(&mut ui, ed, Rect::new(0, 0, 400, 900), out);
            ui.blocked = false;
            super::draw_menu(&mut ui, ed, out);
            inp.end_frame();
        };
        frame(&mut ed, &mut st, &mut inp, &mut out);
        let mut at = None;
        'scan: for y in (60..400).step_by(8) {
            for x in (20..380).step_by(40) {
                (inp.mx, inp.my) = (x, y);
                inp.pressed[1] = true;
                frame(&mut ed, &mut st, &mut inp, &mut out);
                if let Some((_, _, p, _, _)) = &ed.titles_menu {
                    if p.as_deref() == Some(path.as_path()) {
                        at = Some((x, y));
                        break 'scan;
                    }
                    ed.titles_menu = None;
                }
            }
        }
        let (x, y) = at.expect("right-clicking the custom title opens its menu");
        // Its second entry: Delete...
        let rh = Metrics::new(1).row_h;
        // (The menu stays inside the window: pushed left near its right edge.)
        (inp.mx, inp.my) = (x.min(150) + 10, y + 4 + rh + rh / 2);
        frame(&mut ed, &mut st, &mut inp, &mut out);
        inp.pressed[0] = true;
        inp.down[0] = true;
        frame(&mut ed, &mut st, &mut inp, &mut out);
        inp.down[0] = false;
        inp.released[0] = true;
        frame(&mut ed, &mut st, &mut inp, &mut out);
        let _ = std::fs::remove_file(&path);
        assert!(out.iter().any(|a| matches!(a, super::Action::DeleteTitlePreset(p, false) if *p == path)), "Delete asks to delete it: {out:?}");
        assert!(ed.titles_menu.is_none(), "and the menu closed");
    }

    #[test]
    fn presets_include_the_built_in_ones_and_drop_with_the_media_rules() {
        use crate::app::editor::Place;
        let (_, built) = super::presets();
        assert_eq!(built.len(), super::design::builtin_presets().len() + super::design::template_presets().len());
        let mut ed = super::Editor::default();
        let d = built[0].clone();
        let len = d.len;
        let a = ed.place_title(d.clone(), 3.0, Place::default());
        assert!((ed.titles[a].start - 3.0).abs() < 0.05);
        // Dropped inside it (nearer its end): goes after it.
        let b = ed.place_title(d.clone(), 3.0 + len * 0.8, Place::default());
        assert!((ed.titles[b].start - (3.0 + len)).abs() < 0.05, "{}", ed.titles[b].start);
        // Ctrl: exactly there, nothing moves (they overlap).
        ed.place_title(d.clone(), 3.5, Place { new_track: true, split_insert: false });
        assert_eq!(ed.titles.iter().filter(|t| (t.start - 3.0).abs() < 0.05).count(), 1);
        assert!(ed.titles.iter().any(|t| (t.start - 3.5).abs() < 0.05));
        // Alt at 0: everything moves later by its length.
        let n = ed.titles.len();
        ed.place_title(d, 0.0, Place { new_track: false, split_insert: true });
        assert_eq!(ed.titles.len(), n + 1);
        assert!((ed.titles[0].start).abs() < 0.05);
        assert!(ed.titles[1..].iter().all(|t| t.start >= len - 0.05));
    }
}
