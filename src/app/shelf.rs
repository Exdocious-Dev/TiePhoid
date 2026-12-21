// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Library view of the Media Library panel: the Global / Local libraries
//! as tiles like the project's media (thumbnail or sound wave, the name under
//! it), dragged straight onto the timeline, a right-click menu, and the Info
//! and notes dialog (where it came from, the licence, the credit line, what
//! it may be used for, notes).

use super::editor::Editor;
use super::libstore::{self, Info, Item, Removed, Scope};
use super::menu::Action;
use crate::gfx::{rgb, with_alpha, Rect};
use crate::icon::FileArt;
use crate::media::video::Image;
use crate::media::StreamKind;
use crate::platform::Key;
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Icon, Ui};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

/// Pictures are shrunk to this height for their tiles.
const LOOK_H: usize = 144;
/// A sound's overview on its tile: this many steps.
const LOOK_PEAKS: usize = 256;
/// Pictures bigger than this aren't read for a tile.
const MAX_PICTURE_BYTES: u64 = 80 << 20;

/// What a library file looks like on its tile.
#[derive(Clone, Default)]
pub struct Look {
    pub img: Option<Arc<Image>>,
    /// A sound's overview (0..=255 a step).
    pub peaks: Vec<u8>,
    /// Seconds (0: not known, or a picture).
    pub dur: f64,
}

enum Slot {
    Pending,
    Ready(Look),
}

struct Jobs {
    q: Mutex<(Vec<(PathBuf, String)>, bool)>,
    cv: Condvar,
}

/// The tiles' looks, made by one background worker (newest request first).
pub struct Looks {
    map: HashMap<PathBuf, Slot>,
    /// File type pictures (titles, templates) by kind and size.
    arts: HashMap<(FileArt, usize), Arc<Vec<u32>>>,
    jobs: Arc<Jobs>,
    tx: Sender<(PathBuf, Look)>,
    rx: Receiver<(PathBuf, Look)>,
    started: bool,
}

impl Default for Looks {
    fn default() -> Self {
        let (tx, rx) = channel();
        Looks { map: HashMap::new(), arts: HashMap::new(), jobs: Arc::new(Jobs { q: Mutex::new((Vec::new(), false)), cv: Condvar::new() }), tx, rx, started: false }
    }
}

impl Drop for Looks {
    fn drop(&mut self) {
        self.jobs.q.lock().unwrap_or_else(|p| p.into_inner()).1 = true;
        self.jobs.cv.notify_all();
    }
}

impl Looks {
    fn start(&mut self) {
        self.started = true;
        let (jobs, tx) = (self.jobs.clone(), self.tx.clone());
        std::thread::spawn(move || loop {
            let (path, kind) = {
                let mut g = jobs.q.lock().unwrap_or_else(|p| p.into_inner());
                loop {
                    if g.1 {
                        return;
                    }
                    if let Some(j) = g.0.pop() {
                        break j;
                    }
                    g = jobs.cv.wait(g).unwrap_or_else(|p| p.into_inner());
                }
            };
            // A damaged file that crashes its reader just has no picture.
            let look = std::panic::catch_unwind(|| look_of(&path, &kind)).unwrap_or_default();
            if tx.send((path, look)).is_err() {
                return;
            }
        });
    }

    /// A file's look, asked for when new (None while it is being made).
    pub fn get(&mut self, path: &Path, kind: &str) -> Option<Look> {
        while let Ok((p, l)) = self.rx.try_recv() {
            self.map.insert(p, Slot::Ready(l));
        }
        if !self.map.contains_key(path) {
            if matches!(kind, "video" | "music" | "sound" | "picture") {
                if !self.started {
                    self.start();
                }
                self.map.insert(path.to_path_buf(), Slot::Pending);
                self.jobs.q.lock().unwrap_or_else(|p| p.into_inner()).0.push((path.to_path_buf(), kind.to_string()));
                self.jobs.cv.notify_one();
            } else {
                self.map.insert(path.to_path_buf(), Slot::Ready(Look::default()));
            }
        }
        match self.map.get(path) {
            Some(Slot::Ready(l)) => Some(l.clone()),
            _ => None,
        }
    }

    /// A file type's picture, `n` x `n` (0xAARRGGBB).
    fn art(&mut self, art: FileArt, n: usize) -> Arc<Vec<u32>> {
        self.arts.entry((art, n)).or_insert_with(|| Arc::new(crate::icon::file_icon_pixels(art, n))).clone()
    }

    pub fn busy(&self) -> bool {
        self.map.values().any(|s| matches!(s, Slot::Pending))
    }
}

/// Made on the worker: a video's thumbnail, a picture shrunk, a sound's overview.
fn look_of(path: &Path, kind: &str) -> Look {
    if kind == "picture" {
        return Look { img: picture(path).map(Arc::new), ..Look::default() };
    }
    let Ok(info) = crate::media::probe(path) else { return Look::default() };
    if kind == "video" {
        let img = info.video().and_then(|v| super::library::poster(path, v.index, info.duration));
        return Look { img: img.map(Arc::new), peaks: Vec::new(), dur: info.duration };
    }
    let peaks = info
        .streams
        .iter()
        .find(|s| s.kind == StreamKind::Audio)
        .and_then(|s| crate::media::audio::decode_stream(path, s.index, 48000, &AtomicU32::new(0), &AtomicBool::new(false)).ok())
        .map(|p| squeeze(&p.peaks, LOOK_PEAKS))
        .unwrap_or_default();
    Look { img: None, peaks, dur: info.duration }
}

/// `peaks` as at most `n` steps (the loudest of each).
fn squeeze(peaks: &[u8], n: usize) -> Vec<u8> {
    if peaks.len() <= n {
        return peaks.to_vec();
    }
    (0..n).map(|i| peaks[i * peaks.len() / n..((i + 1) * peaks.len() / n).max(i * peaks.len() / n + 1)].iter().copied().max().unwrap_or(0)).collect()
}

/// A PNG / JPEG file shrunk to LOOK_H high (each pixel the average of its block).
fn picture(path: &Path) -> Option<Image> {
    if std::fs::metadata(path).ok()?.len() > MAX_PICTURE_BYTES {
        return None;
    }
    let d = std::fs::read(path).ok()?;
    let (w, h, px) = match crate::media::png::decode(&d) {
        Ok(p) => (p.w, p.h, p.px),
        Err(_) => crate::media::jpeg::decode(&d).ok().map(|j| (j.w, j.h, j.px))?,
    };
    Some(shrink(w, h, &px, LOOK_H))
}

/// `w` x `h` pixels made at most `max_h` high (block averages), opaque.
fn shrink(w: usize, h: usize, px: &[u32], max_h: usize) -> Image {
    if w == 0 || h == 0 || px.len() < w * h {
        return Image { w: 1, h: 1, px: vec![0xFF00_0000] };
    }
    if h <= max_h {
        return Image { w, h, px: px[..w * h].iter().map(|p| p | 0xFF00_0000).collect() };
    }
    let nh = max_h;
    let nw = (w * nh / h).max(1);
    let mut out = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        let (y0, y1) = (y * h / nh, ((y + 1) * h / nh).max(y * h / nh + 1));
        for x in 0..nw {
            let (x0, x1) = (x * w / nw, ((x + 1) * w / nw).max(x * w / nw + 1));
            let (mut r, mut g, mut b, mut n) = (0u64, 0u64, 0u64, 0u64);
            for row in px[y0 * w..y1 * w].chunks_exact(w) {
                for p in &row[x0..x1] {
                    r += (*p >> 16 & 255) as u64;
                    g += (*p >> 8 & 255) as u64;
                    b += (*p & 255) as u64;
                    n += 1;
                }
            }
            out.push(0xFF00_0000 | ((r / n) as u32) << 16 | ((g / n) as u32) << 8 | (b / n) as u32);
        }
    }
    Image { w: nw, h: nh, px: out }
}

/// A library file being dragged (onto the timeline).
#[derive(Clone, Debug)]
pub struct FileDrag {
    pub paths: Vec<PathBuf>,
    pub name: String,
    pub start: (i32, i32),
    pub active: bool,
    /// What is in the files (read once the drag is under way), to show where they land.
    pub read: Option<super::editor::landing::ReadFiles>,
}

/// The Library view's own state.
#[derive(Default)]
pub struct ShelfState {
    scroll: i32,
    /// The library as read (folder, when, entries, removals): read again every few seconds.
    pub cache: Option<(PathBuf, Instant, Vec<Item>, Vec<Removed>)>,
    pub looks: Looks,
    /// The selected entry (its id).
    sel: Option<String>,
    last_click: Option<(String, Instant)>,
    /// The right-click menu: where, the entry, its library.
    menu: Option<(i32, i32, Item, Scope, PathBuf)>,
    menu_rect: Rect,
    menu_fresh: bool,
    pub drag: Option<FileDrag>,
    pub info: Option<InfoDialog>,
}

impl ShelfState {
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }
    /// The menu was drawn (it has a place on screen).
    #[cfg(test)]
    pub fn menu_drawn(&self) -> bool {
        self.menu.is_some() && self.menu_rect.w > 0
    }
}

/// The kind's words for people.
fn kind_name(kind: &str) -> &'static str {
    match kind {
        "music" => "Music",
        "sound" => "Sound",
        "picture" => "Picture",
        "title" => "Title",
        "template" => "Template",
        "video" => "Video",
        _ => "File",
    }
}

/// The Library view: Global / Local, Add files..., and the entries as tiles.
pub fn view(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    let rh = ui.m.row_h;
    let inner = r.shrink_xy(pad, pad / 2);
    let project = ed.project_file.clone();
    let in_office = project.as_deref().and_then(super::office::office_dir_of).is_some();
    let scope = ed.lib.scope.unwrap_or(if in_office { Scope::Local } else { Scope::Global });
    let (mut x, mut y) = (inner.x, inner.y);
    let local_name = if in_office { "Local (this office)" } else { "Local (this project)" };
    for (k, sc, label, tip) in [(0usize, Scope::Global, "Global", "Kept for every project and office (Documents\\Tiephoid\\Library, or the shared offices folder's Library)"), (1, Scope::Local, local_name, "Kept with this office, or with this project when it isn't in an office")] {
        let w = super::timeline_popups::chip_w(ui, label);
        // (On the next line when the panel is narrow.)
        if x + w > inner.right() && x > inner.x {
            x = inner.x;
            y += rh + 4 * s;
        }
        let cr = Rect::new(x, y, w, rh);
        ui.tip(cr, tip);
        if super::timeline_popups::chip(ui, id_n("lib-scope", k), cr, label, scope == sc) {
            ed.lib.scope = Some(sc);
            ed.lib.shelf_ui.cache = None;
            ed.lib.shelf_ui.sel = None;
        }
        x += w + 4 * s;
    }
    let dir = libstore::dir_of(scope, project.as_deref());
    let aw = ui.measure("Add files...") + 20 * s;
    // Beside the switch when there is room, else on its own line.
    if x + aw > inner.right() {
        y += rh + 4 * s;
    }
    let ar = Rect::new(inner.right() - aw, y, aw, rh);
    ui.tip(ar, "Add files to this library: music, sounds, pictures and titles are copied in; videos are referenced where they are");
    if dir.is_some() && ui.button(id("lib-add"), ar, "Add files...") {
        out.push(Action::LibraryAdd(scope));
    }
    let mut y = y + rh + 6 * s;
    let Some(dir) = dir else {
        ui.text_wrap(Rect::new(inner.x, y, inner.w, 3 * rh), "Save the project first: its local library is kept beside it (or in its office).", th.text_faint);
        return;
    };
    let shown_dir = dir.display().to_string();
    let dr = Rect::new(inner.x, y, inner.w, rh);
    ui.text_left(dr, &shown_dir, th.text_faint);
    ui.tip(dr, &shown_dir);
    y += rh + 4 * s;
    // The entries (read again every few seconds: others may add to a shared one).
    let st = &mut ed.lib.shelf_ui;
    if st.cache.as_ref().is_none_or(|(d, t, _, _)| *d != dir || t.elapsed().as_secs() >= 3) {
        let (items, removed) = libstore::list(scope, &dir);
        st.cache = Some((dir.clone(), Instant::now(), items, removed));
    }
    let (items, removed) = st.cache.as_ref().map(|c| (c.2.clone(), c.3.clone())).unwrap_or_default();

    // ---- the tiles (as the project's media: grid or list, Ctrl+wheel size)
    let list = ed.lib.view == super::library::LibView::List;
    let zf = 1.0 + ed.lib.zoom.clamp(super::library::MIN_ZOOM, super::library::MAX_ZOOM) as f32 * 0.2;
    let gap = 6 * s;
    let body = Rect::new(inner.x, y, inner.w, inner.bottom() - y);
    let sb_w = ui.bar_w();
    let area_w = body.w - sb_w - 4 * s;
    let (cols, tw, th_) = if list {
        (1, area_w, (ui.m.text_h() * 2 + 12 * s).max(30 * s))
    } else {
        let want = (120.0 * s as f32 * zf) as i32;
        let cols = ((area_w + gap) / (want + gap)).max(1);
        let tw = ((area_w - gap * (cols - 1)) / cols).max(20);
        (cols, tw, tw * 9 / 16 - 6 * s + ui.m.text_h() + 13 * s)
    };
    let rows = (items.len() as i32 + cols - 1) / cols;
    let tiles_h = rows * (th_ + gap);
    let extra = if removed.is_empty() { 0 } else { (removed.len().min(5) as i32 + 1) * rh + 8 * s };
    let content = tiles_h + extra + 4 * s;
    if ui.hover(body) && ui.inp.wheel != 0.0 && ui.inp.mods.ctrl {
        let step = if ui.inp.wheel > 0.0 { 1 } else { -1 };
        ed.lib.zoom = (ed.lib.zoom + step).clamp(super::library::MIN_ZOOM, super::library::MAX_ZOOM);
        out.push(Action::FxPrefsChanged);
    }
    let st = &mut ed.lib.shelf_ui;
    let view = ui.vscroll(id("lib-shelf-bar"), body, &mut st.scroll, content, th_ + gap);
    // The open menu covers the tiles: they must not take its clicks.
    let was_blocked = ui.blocked;
    let (mx, my) = ui.mouse();
    if st.menu.is_some() && st.menu_rect.contains(mx, my) {
        ui.blocked = true;
    }
    ui.c.push_clip(view);
    if items.is_empty() {
        ui.text_center(Rect::new(view.x, view.y, view.w, 3 * rh), "Nothing here yet: Add files..., or import music (it asks)", th.text_faint);
    }
    let user = ed.user_name.clone();
    let mut use_now: Option<usize> = None;
    let mut open_info: Option<usize> = None;
    for (i, it) in items.iter().enumerate() {
        let (c, rw) = (i as i32 % cols, i as i32 / cols);
        let tr = Rect::new(view.x + c * (tw + gap), view.y + rw * (th_ + gap) - st.scroll, tw, th_);
        if tr.bottom() < view.y || tr.y > view.bottom() {
            continue;
        }
        let path = it.path(&dir);
        let look = st.looks.get(&path, &it.kind);
        let hovered = ui.hover(tr);
        let sel = st.sel.as_deref() == Some(it.id.as_str());
        ui.c.fill_round_rect(tr, 4 * s, if sel { with_alpha(th.accent, 70) } else { th.panel_alt });
        let img = if list {
            let ih = tr.h - 6 * s;
            Rect::new(tr.x + 3 * s, tr.y + 3 * s, ih * 16 / 9, ih)
        } else {
            Rect::new(tr.x + 3 * s, tr.y + 3 * s, tr.w - 6 * s, tr.w * 9 / 16 - 6 * s)
        };
        draw_look(ui, &mut st.looks, it, look.as_ref(), img);
        let dur = look.as_ref().map_or(0.0, |l| l.dur);
        if !list {
            super::library::duration_badge(ui, img, dur);
        }
        // The Info button: always there when something is written, else on hover.
        let isz = (16 * s).min(img.h / 2).max(8);
        let ir = Rect::new(img.right() - isz - 3 * s, img.y + 3 * s, isz, isz);
        let has_info = !it.info.is_empty();
        let over_i = ui.hover(ir);
        if hovered || has_info {
            let col = if over_i { th.accent_hover } else if has_info { th.accent } else { with_alpha(0, 170) };
            ui.c.fill_round_rect(ir, isz / 2, col);
            ui.text_center(ir, "i", if over_i || has_info { th.on_accent } else { rgb(235, 235, 235) });
            ui.tip(ir, if has_info { "Info and notes (written): where it came from, the licence, the credit line..." } else { "Info and notes: where it came from, the licence, the credit line..." });
        }
        let name = it.name.clone();
        if list {
            let tx = img.right() + 8 * s;
            let dtxt = if dur > 0.0 { super::library::short_duration(dur) } else { String::new() };
            let dw = if dtxt.is_empty() { 0 } else { ui.measure(&dtxt) + 10 * s };
            let line = ui.m.text_h() + 2 * s;
            let top = tr.cy() - line;
            let tw2 = tr.right() - tx - dw;
            ui.text_left(Rect::new(tx, top, tw2, line), &name, th.text);
            let who = if it.by.is_empty() { "added".to_string() } else { format!("{} added it", it.by) };
            let how = if it.copied { "copied in" } else { "where it is" };
            ui.text_left(Rect::new(tx, top + line, tw2, line), &format!("{} - {how} - {who} {}", kind_name(&it.kind), super::project_ops::ago(it.at)), th.text_faint);
            if !dtxt.is_empty() {
                ui.text_right(Rect::new(tr.x, tr.y, tr.w - 6 * s, tr.h), &dtxt, th.text_dim);
            }
        } else {
            let ny = img.bottom() + 3 * s;
            ui.c.push_clip(tr.intersect(&view));
            ui.text_left(Rect::new(tr.x + 5 * s, ny, tr.w - 10 * s, tr.bottom() - ny), &name, th.text);
            ui.c.pop_clip();
        }
        ui.outline(tr, 4 * s, sel || hovered);
        if hovered && !over_i {
            let how = if it.copied { "copied into the library" } else { "used where it is (not copied)" };
            ui.tip(tr, &format!("{name}\n{} - {how}\nDrag it onto the timeline; double-click: into this project; right-click: more", kind_name(&it.kind)));
        }
        // Clicks.
        if over_i && ui.inp.pressed[0] {
            open_info = Some(i);
            continue;
        }
        if hovered && ui.inp.pressed[0] {
            st.sel = Some(it.id.clone());
            let now = Instant::now();
            let double = st.last_click.as_ref().is_some_and(|(id, t)| *id == it.id && now.duration_since(*t).as_millis() < 450);
            st.last_click = Some((it.id.clone(), now));
            if double {
                use_now = Some(i);
                st.drag = None;
            } else {
                st.drag = Some(FileDrag { paths: vec![path.clone()], name: name.clone(), start: (mx, my), active: false, read: None });
            }
        }
        if hovered && ui.inp.pressed[1] {
            st.sel = Some(it.id.clone());
            st.menu = Some((mx, my, it.clone(), scope, dir.clone()));
            st.menu_fresh = true;
        }
    }
    // Taken out (the newest five), with Put back.
    if !removed.is_empty() {
        let mut ry = view.y + tiles_h - st.scroll + 8 * s;
        ui.text_left(Rect::new(view.x + 6 * s, ry, view.w, rh), "Taken out:", th.text_faint);
        ry += rh;
        let mut back = None;
        for (k, rmv) in removed.iter().rev().take(5).enumerate() {
            let bl = "Put back";
            let bw = ui.measure(bl) + 16 * s;
            let dw = ui.measure("Delete") + 16 * s;
            let xr = Rect::new(view.right() - dw - 4 * s, ry + 1, dw, rh - 2);
            let br = Rect::new(xr.x - bw - 4 * s, ry + 1, bw, rh - 2);
            ui.tip(xr, "Delete it for good (asks first; a copy kept in the library folder is deleted too)");
            if ui.button(id_n("lib-gone", k), xr, "Delete") {
                out.push(Action::LibraryDelete(scope, dir.clone(), rmv.id.clone(), rmv.name.clone(), false));
            }
            ui.text_left(Rect::new(view.x + 12 * s, ry, br.x - view.x - 16 * s, rh), &format!("{} - by {} {}", rmv.name, if rmv.by.is_empty() { "someone" } else { &rmv.by }, super::project_ops::ago(rmv.at)), th.text_faint);
            ui.tip(br, "Put it back in the library (taking out only recorded it as removed)");
            if ui.button(id_n("lib-back", k), br, bl) {
                back = Some(rmv.clone());
            }
            ry += rh;
        }
        if let Some(r) = back {
            if libstore::put_back(scope, &dir, &r.id, &user).is_ok() {
                st.cache = None;
                out.push(Action::Notify(format!("{} put back in the library", r.name)));
            }
        }
    }
    ui.c.pop_clip();
    ui.blocked = was_blocked;
    // A click on empty space clears the selection.
    if ui.hover(view) && ui.inp.pressed[0] && use_now.is_none() && open_info.is_none() && st.drag.as_ref().is_none_or(|d| d.start != (mx, my)) {
        st.sel = None;
    }
    if let Some(i) = use_now {
        out.push(Action::UseFiles(vec![items[i].path(&dir)]));
    }
    if let Some(i) = open_info {
        let it = &items[i];
        let dur = st.looks.get(&it.path(&dir), &it.kind).map_or(0.0, |l| l.dur);
        st.info = Some(InfoDialog::new(it.clone(), scope, dir.clone(), dur));
    }
}

/// A tile's picture: thumbnail, sound wave, or the file type's picture.
fn draw_look(ui: &mut Ui, looks: &mut Looks, it: &Item, look: Option<&Look>, img: Rect) {
    let th = ui.th;
    let s = ui.s();
    match it.kind.as_str() {
        "music" | "sound" => {
            ui.c.fill_rect(img, rgb(24, 30, 38));
            let strip_h = (img.h * 32 / 100).max(4 * s);
            let strip = Rect::new(img.x + 3 * s, img.bottom() - strip_h - 2 * s, img.w - 6 * s, strip_h);
            let icon_r = Rect::new(img.x, img.y, img.w, strip.y - img.y);
            let isz = (icon_r.h * 7 / 10).max(8 * s);
            ui.icon(icon_r.center_sized(isz, isz), Icon::Wave, rgb(200, 205, 215));
            ui.c.fill_rect(strip, with_alpha(0, 110));
            let peaks = look.map_or(&[][..], |l| &l.peaks[..]);
            let n = peaks.len();
            if n > 0 && strip.w > 2 {
                let mid = strip.cy();
                for x in 0..strip.w {
                    let a = x as usize * n / strip.w as usize;
                    let b = ((x as usize + 1) * n / strip.w as usize).max(a + 1).min(n);
                    let v = peaks[a..b].iter().copied().max().unwrap_or(0) as i32;
                    let hh = (v * (strip.h / 2 - s) / 255).max(if v > 0 { 1 } else { 0 });
                    ui.c.fill_rect(Rect::new(strip.x + x, mid - hh, 1, hh * 2 + 1), rgb(120, 200, 240));
                }
            }
        }
        "title" | "template" => {
            ui.c.fill_rect(img, th.monitor_bg);
            let n = (img.h * 8 / 10).max(8) as usize;
            let art = looks.art(if it.kind == "title" { FileArt::Title } else { FileArt::Template }, n);
            let r = img.center_sized(n as i32, n as i32);
            ui.c.blit_argb(r.x, r.y, n, &art);
        }
        _ => {
            ui.c.fill_rect(img, th.monitor_bg);
            match look.and_then(|l| l.img.clone()) {
                Some(p) => {
                    // Fit, keeping the aspect ratio.
                    let (iw, ih) = (img.w as i64, img.h as i64);
                    let (pw, ph) = (p.w.max(1) as i64, p.h.max(1) as i64);
                    let (dw, dh) = if pw * ih > ph * iw { (iw, iw * ph / pw) } else { (ih * pw / ph, ih) };
                    ui.c.blit_scaled(img.center_sized(dw as i32, dh as i32), &p.px, p.w, p.h);
                }
                None => {
                    let icon = if it.kind == "video" { Icon::Film } else { Icon::Folder };
                    ui.icon(img.center_sized(img.h / 2, img.h / 2), icon, th.text_faint);
                }
            }
        }
    }
    // A referenced file that is gone: the Media Library's red X.
    if !it.copied && !Path::new(&it.stored).exists() {
        super::library::offline_x(ui, img);
        ui.tip(img, &format!("The file is missing, so it can't be used:\n{}", it.stored));
    }
}

/// The right-click menu of a library entry (drawn after the panels).
pub fn draw_menu(ui: &mut Ui, ed: &mut Editor, out: &mut Vec<Action>) {
    let Some((px, py, it, scope, dir)) = ed.lib.shelf_ui.menu.clone() else { return };
    let fresh = std::mem::take(&mut ed.lib.shelf_ui.menu_fresh);
    let entries = ["Use in this project", "Put at the end of the timeline", "Info and notes...", "Take out of the library", "Delete..."].map(String::from);
    let (choice, mr) = super::library::lib_menu(ui, px, py, &entries, Some(4), "lib-shelf-menu");
    let st = &mut ed.lib.shelf_ui;
    st.menu_rect = mr;
    let path = it.path(&dir);
    match choice {
        Some(0) => out.push(Action::UseFiles(vec![path])),
        Some(1) => out.push(Action::UseFilesAtEnd(vec![path])),
        Some(2) => {
            let dur = st.looks.get(&path, &it.kind).map_or(0.0, |l| l.dur);
            st.info = Some(InfoDialog::new(it.clone(), scope, dir.clone(), dur));
        }
        Some(3) => {
            if libstore::remove(scope, &dir, &it.id, &ed.user_name).is_ok() {
                out.push(Action::Notify(format!("{} taken out of the library (Put back, under Taken out, returns it)", it.name)));
            }
            ed.lib.shelf_ui.cache = None;
        }
        Some(4) => out.push(Action::LibraryDelete(scope, dir.clone(), it.id.clone(), it.name.clone(), false)),
        _ => {
            let (mx, my) = ui.mouse();
            let away = (ui.inp.pressed[0] || ui.inp.pressed[1]) && !mr.contains(mx, my) && !fresh;
            if !away && !ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) {
                return;
            }
        }
    }
    ed.lib.shelf_ui.menu = None;
}

// ---------------------------------------------------------------------------
// The Info and notes dialog

pub struct InfoDialog {
    item: Item,
    scope: Scope,
    dir: PathBuf,
    dur: f64,
    size: Option<u64>,
    fields: [TextField; 5],
    /// Enlarged to (nearly) the whole window.
    big: bool,
    scroll: i32,
}

impl InfoDialog {
    pub fn new(item: Item, scope: Scope, dir: PathBuf, dur: f64) -> Self {
        let size = std::fs::metadata(item.path(&dir)).ok().map(|m| m.len());
        let mut fields: [TextField; 5] = Default::default();
        for (f, (_, _, v)) in fields.iter_mut().zip(item.info.fields()) {
            f.set(v);
        }
        InfoDialog { item, scope, dir, dur, size, fields, big: false, scroll: 0 }
    }

    /// What is typed now.
    fn typed(&self) -> Info {
        let mut info = Info::default();
        for (v, f) in info.fields_mut().into_iter().zip(&self.fields) {
            *v = f.text.trim_end().to_string();
        }
        info
    }
}

/// What the dialog asks for.
#[derive(Debug, PartialEq)]
pub enum InfoOut {
    None,
    Close,
    Save,
}

fn size_text(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.0} KB", n as f64 / 1024.0),
        n => format!("{n} bytes"),
    }
}

impl InfoDialog {
    pub fn draw(&mut self, ui: &mut Ui) -> InfoOut {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let full = ui.c.bounds();
        ui.c.fill_rect(full, with_alpha(0, 120));
        let (w, h) = if self.big { (full.w - 40 * s, full.h - 40 * s) } else { ((620 * s).min(full.w - 30 * s), (30 * rh).min(full.h - 30 * s)) };
        let b = full.center_sized(w, h);
        ui.popup_box(b);
        let inner = b.shrink_xy(16 * s, 12 * s);
        ui.c.push_clip(b);
        let mut out = InfoOut::None;
        let x_closed = ui.box_close(id("lib-info-x"), b);
        // Heading: the name, the kind.
        ui.text_left_x10(Rect::new(inner.x, inner.y, inner.w, rh + 4 * s), &self.item.name, th.text, 13);
        let lib = if self.scope == Scope::Global { "Global library" } else { "Local library" };
        ui.text_left(Rect::new(inner.x, inner.y + rh + 4 * s, inner.w, rh), &format!("{} in the {lib}", kind_name(&self.item.kind)), th.text_dim);
        let top = inner.y + 2 * rh + 12 * s;
        let foot_h = rh + 4 * s;
        let body = Rect::new(inner.x, top, inner.w, inner.bottom() - foot_h - 10 * s - top);

        // The details, then the boxes (each as tall as its text, scrolled together).
        let lh = crate::gfx::font::line_height(s) + 2 * s;
        let max_lines = if self.big { 30 } else { 8 };
        // (A line to spare under the text, to go on typing.)
        let box_h = |f: &TextField| (f.text.lines().count() + usize::from(f.text.ends_with('\n')) + 1).clamp(2, max_lines) as i32 * lh + 8 * s;
        let mut details: Vec<(&str, String)> = Vec::new();
        if self.dur > 0.0 {
            details.push(("Length", super::library::short_duration(self.dur)));
        }
        if let Some(n) = self.size {
            details.push(("Size", size_text(n)));
        }
        details.push(("Kept", if self.item.copied { "Copied into the library".into() } else { "Used where it is (not copied)".into() }));
        details.push(("File", self.item.path(&self.dir).display().to_string()));
        let who = if self.item.by.is_empty() { "someone".to_string() } else { self.item.by.clone() };
        details.push(("Added", format!("by {who}, {}", super::project_ops::ago(self.item.at))));
        let fields_h: i32 = self.fields.iter().map(|f| rh + box_h(f) + 6 * s).sum();
        let content = details.len() as i32 * rh + 10 * s + fields_h;
        let view = ui.vscroll(id("lib-info-bar"), body, &mut self.scroll, content, rh);
        ui.c.push_clip(view);
        let mut y = view.y - self.scroll;
        let lw = ["Length", "Size", "Kept", "File", "Added"].iter().map(|l| ui.measure(l)).max().unwrap_or(0) + 14 * s;
        for (k, v) in &details {
            ui.text_left(Rect::new(view.x, y, lw, rh), k, th.text_faint);
            let vr = Rect::new(view.x + lw, y, view.w - lw, rh);
            ui.text_left(vr, v, th.text_dim);
            ui.tip(vr, v);
            y += rh;
        }
        y += 10 * s;
        let hints = [
            "A shop, a site or a link, or who made it...",
            "The copyright notice or licence clause, as written...",
            "What to put in the credits, e.g. Music: Name (licence)...",
            "Where it may be used (online, TV, ...), and until when...",
            "Anything else...",
        ];
        let labels: Vec<&str> = self.item.info.fields().iter().map(|(_, l, _)| *l).collect();
        for (k, f) in self.fields.iter_mut().enumerate() {
            ui.text_left(Rect::new(view.x, y, view.w, rh), labels[k], th.text);
            y += rh;
            let hgt = box_h(f);
            let fr = Rect::new(view.x, y, view.w - 4 * s, hgt);
            f.area(ui, fr, hints[k]);
            y += hgt + 6 * s;
        }
        ui.c.pop_clip();

        // The foot: Enlarge / Smaller, Cancel, Save.
        let fy = inner.bottom() - foot_h;
        let big_l = if self.big { "Smaller" } else { "Enlarge" };
        let gw = ui.measure(big_l) + 28 * s;
        let gr = Rect::new(inner.x, fy, gw, foot_h);
        ui.tip(gr, if self.big { "Back to the usual size" } else { "Make the dialog fill the window, to see everything" });
        if ui.button(id("lib-info-big"), gr, big_l) {
            self.big = !self.big;
        }
        let sw = ui.measure("Save").max(ui.measure("Cancel")) + 32 * s;
        let sr = Rect::new(inner.right() - sw, fy, sw, foot_h);
        let cr = Rect::new(sr.x - sw - 8 * s, fy, sw, foot_h);
        let changed = self.typed() != self.item.info;
        let typing = self.fields.iter().any(|f| f.focused);
        let esc = ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape);
        let ctrl_enter = ui.inp.mods.ctrl && ui.inp.keys.iter().any(|(k, _)| *k == Key::Enter);
        ui.tip(sr, "Save it for everyone who uses this library (Ctrl+Enter)");
        if ui.accent_button(id("lib-info-save"), sr, "Save") || ctrl_enter {
            out = if changed { InfoOut::Save } else { InfoOut::Close };
        }
        if ui.button(id("lib-info-cancel"), cr, "Cancel") || x_closed || (esc && !typing) {
            out = InfoOut::Close;
        } else if esc && typing {
            self.fields.iter_mut().for_each(|f| f.focused = false);
        }
        ui.c.pop_clip();
        out
    }
}

/// The Info dialog over everything (from the frame): Save writes it to the library.
pub fn draw_info(ui: &mut Ui, ed: &mut Editor) -> Option<String> {
    let mut d = ed.lib.shelf_ui.info.take()?;
    match d.draw(ui) {
        InfoOut::None => {
            ed.lib.shelf_ui.info = Some(d);
            None
        }
        InfoOut::Close => None,
        InfoOut::Save => {
            let info = d.typed();
            ed.lib.shelf_ui.cache = None;
            Some(match libstore::set_info(d.scope, &d.dir, &d.item.id, &info, &ed.user_name) {
                Ok(()) => format!("Info saved for {}", d.item.name),
                Err(e) => {
                    ed.lib.shelf_ui.info = Some(d);
                    format!("Couldn't save the info: {e}")
                }
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_shrunk_by_block_averages() {
        // 4 x 4: left half white, right half black; to 2 high -> 2 x 2.
        let px: Vec<u32> = (0..16).map(|i| if i % 4 < 2 { 0xFFFF_FFFF } else { 0xFF00_0000 }).collect();
        let img = shrink(4, 4, &px, 2);
        assert_eq!((img.w, img.h), (2, 2));
        assert_eq!(img.px, vec![0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF, 0xFF00_0000]);
        // Small enough already: kept, made opaque.
        let img = shrink(2, 1, &[0x0012_3456, 0x80AB_CDEF], 144);
        assert_eq!(img.px, vec![0xFF12_3456, 0xFFAB_CDEF]);
        assert_eq!(squeeze(&[1, 9, 3, 4, 5, 2], 3), vec![9, 4, 5]);
        assert_eq!(squeeze(&[7], 3), vec![7]);
    }

    #[test]
    fn the_info_dialog_saves_what_is_typed() {
        let dir = crate::app::prefs::test_dir("shelf-info");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("song.wav");
        std::fs::write(&f, b"RIFF").unwrap();
        let it = libstore::add(Scope::Local, &dir, &f, false, "Pat").unwrap();
        let mut d = InfoDialog::new(it.clone(), Scope::Local, dir.clone(), 0.0);
        assert_eq!(d.typed(), Info::default());
        d.fields[1].set("CC0\nNo rights reserved\n");
        d.fields[2].set("Music: Someone");
        let info = d.typed();
        assert_eq!(info.licence, "CC0\nNo rights reserved");
        assert_eq!(info.credit, "Music: Someone");
        libstore::set_info(Scope::Local, &dir, &it.id, &info, "Pat").unwrap();
        let (items, _) = libstore::list(Scope::Local, &dir);
        assert_eq!(items[0].info, info);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
