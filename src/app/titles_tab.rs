// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Titles panel: "Create a custom title..." (opens the Title designer),
//! then your custom titles, then the built-in ones (ready-made for videos:
//! subscribe, newsletter, credits roll, like and comment; then plain ones), each with a small
//! picture. Drag one onto the timeline (as with media: Shift places it
//! freely, Ctrl exactly there with nothing moved, Alt makes room); Edit opens
//! it in the designer first.

use super::design::{self, Design};
use super::editor::Editor;
use super::menu::Action;
use crate::gfx::{rgb, with_alpha, Rect};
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

/// What custom titles with no category are listed under.
pub const NO_CATEGORY: &str = "My titles";

/// A custom title's category (empty: `NO_CATEGORY`).
pub fn category_of(d: &Design) -> String {
    let c = d.category.trim();
    if c.is_empty() { NO_CATEGORY.to_string() } else { c.to_string() }
}

/// The categories in use by custom titles, sorted (a category exists while a
/// title is in it, so empty ones are never listed).
pub fn custom_categories() -> Vec<String> {
    categories_in(&presets().0)
}

/// The categories `titles` are in, sorted, each once (case ignored).
fn categories_in(titles: &[(std::path::PathBuf, Design)]) -> Vec<String> {
    let mut v: Vec<String> = titles.iter().map(|(_, d)| category_of(d)).collect();
    v.sort_by_key(|c| c.to_lowercase());
    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    v
}

/// The built-in titles' categories, in the order they are listed.
const DEFAULT_CATEGORIES: [&str; 5] = ["Actions", "Objectives", "Credits", "Headlines", "General"];

/// Which default category a built-in title belongs to (by its name).
fn default_category(name: &str) -> &'static str {
    match name {
        "Subscribe" | "Newsletter" | "Like and comment" => "Actions",
        "Checklist" => "Objectives",
        "Credits roll" | "Name card" | "Lower third" | "Corner tag" => "Credits",
        "Thumbnail" | "Top banner" | "Neon" => "Headlines",
        _ => "General",
    }
}

pub fn titles_tab(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    let (mine, built) = presets();
    // Groups: (top level, category, tiles as (design, its file for your own)).
    type Tiles = Vec<(Design, Option<std::path::PathBuf>)>;
    let mut custom: Vec<(String, Tiles)> = Vec::new();
    for (p, d) in mine {
        let c = category_of(&d);
        match custom.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&c)) {
            Some((_, v)) => v.push((d, Some(p))),
            None => custom.push((c, vec![(d, Some(p))])),
        }
    }
    custom.sort_by_key(|(n, _)| n.to_lowercase());
    let defaults: Vec<(String, Tiles)> = DEFAULT_CATEGORIES
        .iter()
        .map(|c| (c.to_string(), built.iter().filter(|d| default_category(&d.name) == *c).map(|d| (d.clone(), None)).collect::<Tiles>()))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let mut tops: Vec<(&str, Vec<(String, Tiles)>)> = Vec::new();
    // Custom shows only when there is one.
    if !custom.is_empty() {
        tops.push(("Custom", custom));
    }
    tops.push(("Defaults", defaults));

    // The floating "+" (a new custom title) at the bottom right; the tiles
    // under it take no clicks.
    let d = 40 * s;
    let plus = Rect::new(r.right() - pad - ui.bar_w() - 4 * s - d, r.bottom() - pad - d, d, d);
    let over_plus = ui.hover(plus);

    let list_full = Rect::new(r.x, r.y + pad / 2, r.w, (r.h - pad / 2).max(0));
    ui.vscroll(id("tt-bar"), list_full, &mut ed.titles_scroll, ed.titles_total, 40 * s);
    let list = Rect::new(list_full.x, list_full.y, (list_full.w - ui.bar_w() - 2 * s).max(0), list_full.h);
    let tile_w = (150 * s).min(list.w - 2 * pad).max(60 * s);
    let cols = ((list.w - pad) / (tile_w + pad)).max(1);
    let tile_w = (list.w - pad) / cols - pad;
    let pic_h = tile_w * 9 / 16;
    let tile_h = pic_h + rh + 6 * s;
    let rows = |n: usize| (n as i32 + cols - 1) / cols;
    let was = ui.blocked;
    ui.blocked |= over_plus;
    ui.c.push_clip(list);
    let mut yy = list.y - ed.titles_scroll;
    let mut key = 0usize;
    for (ti, (top, groups)) in tops.iter().enumerate() {
        // The top level (Custom / Defaults) as a dropdown.
        let tkey = format!("tt:{top}");
        let mut open = !ed.fx_closed.contains(&tkey);
        let hr = Rect::new(list.x, yy, list.w, rh);
        let n: usize = groups.iter().map(|g| g.1.len()).sum();
        if *top == "Defaults" {
            ui.section_help(id_n("tt-top", ti), hr, &format!("{top}  ({n})"), &mut open, "Titles", "Drag a title onto the timeline. The + makes your own.");
        } else {
            ui.section(id_n("tt-top", ti), hr, &format!("{top}  ({n})"), &mut open);
        }
        if open { ed.fx_closed.remove(&tkey); } else { ed.fx_closed.insert(tkey); }
        yy += rh + 2 * s;
        if !open {
            continue;
        }
        for (gi, (cat, tiles)) in groups.iter().enumerate() {
            // Its categories, each a dropdown of its own (indented).
            let ckey = format!("tt:{top}/{cat}");
            let mut copen = !ed.fx_closed.contains(&ckey);
            let ind = 14 * s;
            let cr = Rect::new(list.x + ind, yy, list.w - ind, rh);
            ui.section(id_n("tt-cat", ti * 1000 + gi), cr, &format!("{cat}  ({})", tiles.len()), &mut copen);
            if copen { ed.fx_closed.remove(&ckey); } else { ed.fx_closed.insert(ckey); }
            yy += rh + 4 * s;
            if !copen {
                continue;
            }
            for (i, (d, path)) in tiles.iter().enumerate() {
                key += 1;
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
                if ui.hover(tr) && ui.inp.pressed[1] && !ui.blocked {
                    ed.titles_menu = Some((ui.inp.mx, ui.inp.my, path.clone(), Box::new(d.clone()), true));
                }
                let name = if d.name.is_empty() { format!("Title {}", i + 1) } else { d.name.clone() };
                ui.tip(pic, &format!("{name} ({:.1} s): drag it onto the timeline. Shift: place freely; Ctrl: exactly there, nothing moves; Alt: make room. Right-click: edit{}", d.len, if path.is_some() { " or delete it" } else { "" }));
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
            yy += rows(tiles.len()) * (tile_h + pad);
        }
    }
    // Room under the last row so the "+" never covers a tile for good.
    ed.titles_total = yy + ed.titles_scroll - list.y + d + pad;
    ui.c.pop_clip();
    ui.blocked = was;
    // The "+" itself.
    let pb = ui.behave(id("tt-create"), plus);
    #[cfg(test)]
    crate::ui::audit::label(id("tt-create"), "+");
    ui.c.circle(plus.cx() as f32, plus.cy() as f32, d as f32 / 2.0 + s as f32, 0.0, with_alpha(0, 90));
    ui.c.circle(plus.cx() as f32, plus.cy() as f32, d as f32 / 2.0, 0.0, if pb.hovered { th.accent_hover } else { th.accent });
    ui.icon(plus.shrink(d / 4), crate::ui::Icon::Plus, th.on_accent);
    ui.tip(plus, "Create a custom title (opens the Title designer)");
    if pb.clicked {
        out.push(Action::OpenTitleDesigner(None));
    }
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
    /// A category exists while a custom title is in it: saved titles list
    /// theirs (once, case ignored; none = "My titles"), and when the last
    /// title in one is deleted, the category is gone with it.
    #[test]
    fn a_category_lasts_while_a_title_is_in_it() {
        let _alone = super::design::presets_test_lock();
        let base = super::design::builtin_presets()[0].clone();
        let with = |name: &str, cat: &str| {
            let mut d = base.clone();
            d.category = cat.into();
            let p = super::design::save_preset(&d, name).unwrap();
            (p.clone(), super::Design::from_text(&std::fs::read_to_string(&p).unwrap()).unwrap())
        };
        let a = with("Cat test intro", "Intros");
        let b = with("Cat test intro 2", "intros");
        let c = with("Cat test plain", "");
        assert_eq!(a.1.category, "Intros", "the category is saved with the title");
        assert_eq!(super::categories_in(&[a.clone(), b.clone(), c.clone()]), vec!["Intros".to_string(), "My titles".to_string()]);
        // Both Intros titles deleted: only My titles is left.
        for p in [&a.0, &b.0] {
            std::fs::remove_file(p).unwrap();
        }
        let left: Vec<_> = super::design::saved_presets().into_iter().filter(|(_, d)| d.name.starts_with("Cat test")).collect();
        assert_eq!(super::categories_in(&left), vec!["My titles".to_string()]);
        let _ = std::fs::remove_file(&c.0);
    }

    /// A custom title's tile: right-click opens its menu, and Delete in it
    /// asks to delete that title's file (a built-in one has no Delete).
    #[test]
    fn custom_titles_have_a_right_click_menu_with_delete() {
        let _alone = super::design::presets_test_lock();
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
