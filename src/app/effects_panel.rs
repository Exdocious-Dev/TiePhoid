// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Effects and Transitions panels: tiles (each with a picture, a star for
//! Favourites at the top, and a listen button on sounds):
//! * Effects: colour grading (looks, colour, picture, position) and sound
//!   effects (space and fun ones, clean-up).
//! * Transitions: video transitions by kind and sound transitions, apart.
//!
//! Click a tile to put it on the selected clips, or drag it onto the
//! timeline. Tiles share one size and scale with the panel.

use super::audiofx::{self, AUDIO_EFFECTS};
use super::editor::{Clip, Editor, TrackKind};
use super::menu::Action;
use super::transitions::{self, Transition, GROUPS, KINDS};
use crate::gfx::{rgb, with_alpha, Rect};
use crate::ui::{id, id_n, Icon, Ui};

use super::videofx::{self, VIDEO_EFFECTS, VIDEO_GROUPS};

use super::compose::POSITION_EFFECTS;


/// Is this id a video effect (colour / picture) or a position preset?
pub fn is_video_fx(id: &str) -> bool {
    VIDEO_EFFECTS.iter().any(|e| e.0 == id) || POSITION_EFFECTS.iter().any(|e| e.0 == id)
}

/// The colour floater: a colour grade placed over part of a video track.
pub const FLOATER: &str = "v_floater";

/// A placed effect of `fid` works on the sound (else the picture).
fn sound_effect(fid: &str) -> bool {
    fid != FLOATER && !videofx::apply(fid, &mut videofx::VideoFx::default())
}

/// Can `fid` be placed over part of a track (dropped loose: 3 s with
/// handles)? Transitions, sounds, fades, resets and placement presets go on
/// the whole clip.
pub fn placeable(fid: &str) -> bool {
    if fid == FLOATER {
        return true;
    }
    if fid == "v_reset" || is_transition(fid) || fid.starts_with("snd:") {
        return false;
    }
    if videofx::apply(fid, &mut videofx::VideoFx::default()) {
        return true;
    }
    if matches!(fid, "a_fade_in" | "a_fade_out" | "a_fade_both" | "a_reset") {
        return false;
    }
    let mut a = audiofx::AudioFx::default();
    audiofx::apply(fid, &mut a) && !a.is_empty()
}

/// Applies a video effect or position preset to a clip.
fn apply_picture(fid: &str, c: &mut Clip) {
    if videofx::apply(fid, &mut c.vfx) {
        // A keyed clip's look comes from its keys: the effect goes on each.
        for k in c.keys.iter_mut() {
            videofx::apply(fid, &mut k.fx);
        }
    } else {
        super::compose::apply(fid, &mut c.xf);
        // Position presets set the placement: on every key too (keeping their timing).
        if !c.keys.is_empty() {
            let x = c.xf;
            for k in c.keys.iter_mut() {
                (k.x, k.y, k.scale, k.opacity, k.crop) = (x.x, x.y, x.scale, x.opacity, x.crop);
            }
        }
    }
}

/// Is this id a transition?
pub fn is_transition(id: &str) -> bool {
    transitions::info(id).is_some()
}

/// Label of any effect id.
pub fn label_of(id: &str) -> String {
    if let Some(k) = transitions::info(id) {
        return k.label.to_string();
    }
    if let Some(e) = VIDEO_EFFECTS.iter().find(|e| e.0 == id) {
        return e.1.to_string();
    }
    if let Some(e) = POSITION_EFFECTS.iter().find(|e| e.0 == id) {
        return e.1.to_string();
    }
    if let Some(n) = id.strip_prefix("snd:") {
        return format!("Sound: {n}");
    }
    if let Some(e) = audiofx::SPACE.iter().find(|e| e.0 == id) {
        return e.1.to_string();
    }
    AUDIO_EFFECTS.iter().find(|e| e.0 == id).map_or(id.to_string(), |e| e.1.to_string())
}

fn desc_of(id: &str) -> &'static str {
    if let Some(k) = transitions::info(id) {
        return k.desc;
    }
    if let Some(e) = VIDEO_EFFECTS.iter().find(|e| e.0 == id) {
        return e.3;
    }
    if let Some(e) = POSITION_EFFECTS.iter().find(|e| e.0 == id) {
        return e.2;
    }
    if let Some(e) = audiofx::SPACE.iter().find(|e| e.0 == id) {
        return e.2;
    }
    AUDIO_EFFECTS.iter().find(|e| e.0 == id).map_or("", |e| e.3)
}

/// A five-pointed star (filled = favourite).
fn star(ui: &mut Ui, cx: i32, cy: i32, r: i32, on: bool, col: u32) {
    let pt = |k: i32, rad: f32| -> (i32, i32) {
        let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
        (cx + (a.cos() * rad) as i32, cy + (a.sin() * rad) as i32)
    };
    let (ro, ri) = (r as f32, r as f32 * 0.42);
    for k in 0..5 {
        let (o, a, b) = (pt(2 * k, ro), pt(2 * k - 1, ri), pt(2 * k + 1, ri));
        if on {
            ui.c.fill_triangle([o, a, b], col);
            ui.c.fill_triangle([(cx, cy), a, b], col);
        } else {
            ui.c.line(o.0, o.1, a.0, a.1, 1, col);
            ui.c.line(o.0, o.1, b.0, b.1, 1, col);
        }
    }
}

/// A round badge: a dark ring, then the colour (readable over any picture).
fn badge(ui: &mut Ui, r: Rect, col: u32) {
    let s = ui.s();
    ui.c.fill_round_rect(r.shrink(-s), r.w / 2 + s, with_alpha(0, 200));
    ui.c.fill_round_rect(r, r.w / 2, col);
    ui.c.circle(r.cx() as f32, r.cy() as f32, r.w as f32 / 2.0 - 0.5, 1.0, with_alpha(0xFF_FFFF, 90));
}

/// A small moving picture of a transition (A = blue, B = orange).
fn preview(ui: &mut Ui, r: Rect, kind: &str, p: f32) {
    let (w, h) = ((r.w.max(8) as usize).min(192), (r.h.max(8) as usize).min(108));
    let px = transition_example(kind, p, w, h);
    ui.c.blit_scaled(r, &px, w, h);
}

/// Transition `kind` part-way (`p` 0..1) between two sample shots (a sunny
/// landscape going to the same place at dusk, turned round), drawn by the same
/// code as the preview and export, at w x h.
pub(crate) fn transition_example(kind: &str, p: f32, w: usize, h: usize) -> Vec<u32> {
    thread_local! {
        static SHOTS: (crate::media::video::Image, crate::media::video::Image) = {
            let a = sample_scene();
            let mut b = sample_scene();
            for y in 0..b.h {
                let row = &mut b.px[y * b.w..(y + 1) * b.w];
                row.reverse();
                for v in row.iter_mut() {
                    // Dusk: warmer and darker.
                    let (r, g, bl) = ((*v >> 16) & 255, (*v >> 8) & 255, *v & 255);
                    let r2 = (r * 9 / 10 + 40).min(255);
                    let g2 = g * 6 / 10;
                    let b2 = bl * 5 / 10;
                    *v = 0xFF00_0000 | r2 << 16 | g2 << 8 | b2;
                }
            }
            (a, b)
        };
    }
    SHOTS.with(|(a, b)| transitions::blend_rgb(kind, p, a, b, w, h))
}

/// What a tile shows as its picture.
#[derive(Clone, Copy, PartialEq)]
enum TileKind {
    Transition,
    Picture,
    Position,
    Space,
    CleanUp,
    Sound,
}

struct Tile {
    fid: String,
    label: String,
    kind: TileKind,
}

/// A small made-up scene (sky, sun, hills, a figure) the picture effects are shown on.
fn sample_scene() -> crate::media::video::Image {
    let (w, h) = (96usize, 54usize);
    let mut px = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let fy = y as f32 / h as f32;
            // Sky: deep blue to warm at the horizon.
            let (mut r, mut g, mut b) = (40.0 + 180.0 * fy, 90.0 + 110.0 * fy, 200.0 - 60.0 * fy);
            let (dx, dy) = (x as f32 - 70.0, y as f32 - 18.0);
            if dx * dx + dy * dy < 64.0 {
                (r, g, b) = (255.0, 220.0, 120.0);
            }
            let hill = 34.0 + 6.0 * (x as f32 * 0.12).sin() + 3.0 * (x as f32 * 0.31).cos();
            if (y as f32) > hill {
                let d = (y as f32 - hill) / 20.0;
                (r, g, b) = (50.0 + 30.0 * d, 140.0 - 40.0 * d, 60.0);
            }
            // A figure in red and skin tones.
            if (22..30).contains(&x) && (28..46).contains(&y) {
                (r, g, b) = (200.0, 50.0, 50.0);
            }
            if (23..29).contains(&x) && (21..28).contains(&y) {
                (r, g, b) = (230.0, 180.0, 150.0);
            }
            px[y * w + x] = 0xFF00_0000 | ((r as u32).min(255) << 16) | ((g as u32).min(255) << 8) | (b as u32).min(255);
        }
    }
    crate::media::video::Image { w, h, px }
}

thread_local! {
    static PICTURES: std::cell::RefCell<std::collections::HashMap<String, (Vec<u32>, usize, usize)>> = Default::default();
    static PEAKS: std::cell::RefCell<std::collections::HashMap<String, Vec<f32>>> = Default::default();
}

/// The sample scene with picture effect `fid` on it (cached).
fn picture_of(fid: &str) -> (Vec<u32>, usize, usize) {
    PICTURES.with(|m| {
        m.borrow_mut()
            .entry(fid.to_string())
            .or_insert_with(|| {
                let mut fx = videofx::VideoFx::default();
                videofx::apply(fid, &mut fx);
                videofx::apply_rgb(&fx, &sample_scene(), 96)
            })
            .clone()
    })
}

/// 48 peak levels of a sound (cached; empty while it can't be read).
fn peaks_of(name: &str) -> Vec<f32> {
    PEAKS.with(|m| {
        if let Some(p) = m.borrow().get(name) {
            return p.clone();
        }
        let Some(pcm) = super::sounds::pcm(name) else { return Vec::new() };
        let n = pcm.frames().max(1);
        let mut buf = vec![0i16; n * 2];
        pcm.read(0, &mut buf);
        let peaks: Vec<f32> = (0..48).map(|k| buf[k * n / 48 * 2..((k + 1) * n / 48 * 2).min(buf.len())].iter().map(|v| v.unsigned_abs() as f32 / 32768.0).fold(0.0, f32::max)).collect();
        m.borrow_mut().insert(name.to_string(), peaks.clone());
        peaks
    })
}

/// A tile's picture.
fn draw_thumb(ui: &mut Ui, r: Rect, t: &Tile, hovered: bool, t_anim: f32) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_rect(r, rgb(18, 20, 26));
    match t.kind {
        TileKind::Transition => {
            let p = if hovered { (t_anim * 0.8).fract() } else { 0.5 };
            if hovered {
                ui.st.animating = true;
            }
            preview(ui, r, &t.fid, p);
        }
        TileKind::Picture => {
            let (px, w, h) = picture_of(&t.fid);
            ui.c.blit_scaled(r, &px, w, h);
        }
        TileKind::Position => {
            // The effect as it composites: the scene over a grey "track below".
            let mut xf = super::compose::Transform::default();
            super::compose::apply(&t.fid, &mut xf);
            let animated = xf.anim_in > 0 || xf.anim_out > 0;
            if animated {
                // A 2 s clip, its animation half a second: played over and over
                // while hovered, else caught part-way.
                xf.anim_dur = 0.5;
                let local = if hovered {
                    ui.st.animating = true;
                    // Just the animation, over and over, holding a little at each end.
                    let k = ((t_anim * 0.6).fract() as f64 * 1.4 - 0.2).clamp(0.0, 1.0);
                    if xf.anim_in > 0 {
                        k * 0.5
                    } else {
                        1.5 + k * 0.5
                    }
                } else if xf.anim_in > 0 {
                    0.1
                } else {
                    1.9
                };
                xf = super::compose::xf_anim(&xf, local, 2.0);
            }
            let (bg, w, h) = picture_of("v_bw");
            let (mut px, _, _) = picture_of("");
            // A green / blue screen behind the subject for the chroma key tiles.
            let screen = match t.fid.as_str() {
                "k_green" => Some(0xFF2C_B444),
                "k_blue" => Some(0xFF22_44D0),
                _ => None,
            };
            if let Some(col) = screen {
                for (i, p) in px.iter_mut().enumerate() {
                    let (x, y) = (i % w, i / w);
                    // Keep a figure in the middle; the rest is the screen.
                    let dx = x as f32 / w as f32 - 0.5;
                    let dy = y as f32 / h as f32 - 0.62;
                    if dx * dx * 4.0 + dy * dy * 2.2 > 0.18 {
                        *p = col;
                    }
                }
            }
            let mut buf = bg.clone();
            super::compose::composite_rgb(&mut buf, w, h, &crate::media::video::Image { w, h, px }, &xf);
            ui.c.blit_scaled(r, &buf, w, h);
            // Moved or resized: its outline.
            let [x0, y0, x1, y1] = xf.rect();
            if xf.scale != 1.0 || xf.x != 0.0 || xf.y != 0.0 || xf.crop != [0.0; 4] {
                let rx = |f: f32| r.x + (f * r.w as f32) as i32;
                let ry = |f: f32| r.y + (f * r.h as f32) as i32;
                let o = Rect::new(rx(x0), ry(y0), (rx(x1) - rx(x0)).max(2), (ry(y1) - ry(y0)).max(2)).intersect(&r);
                ui.c.stroke_rect(o, 1, rgb(255, 255, 255));
            }
        }
        TileKind::Space | TileKind::CleanUp => {
            // Left ear above, right ear below: a steady tone through the effect.
            let k = audiofx::SPACE.iter().position(|e| e.0 == t.fid);
            let (mid_l, mid_r) = (r.y + r.h / 4, r.y + 3 * r.h / 4);
            let amp = (r.h / 4 - 2 * s) as f32;
            ui.c.hline(r.x, r.right(), r.cy(), 1, with_alpha(th.border, 200));
            let cols = (r.w / (2 * s)).max(8);
            for i in 0..cols {
                let x = r.x + i * r.w / cols;
                let tt = i as f32 / cols as f32 * 4.0;
                let wob = 0.55 + 0.45 * (tt * 9.0).sin().abs();
                let (gl, gr) = match k {
                    Some(k) => {
                        let speed = audiofx::SPACE[k].3.max(0.5);
                        let m = audiofx::space_matrix(k as u8, speed, tt, 4.0);
                        ((m[0] + m[1]).abs().min(1.2), (m[2] + m[3]).abs().min(1.2))
                    }
                    None => (0.8, 0.8),
                };
                let (hl, hr) = ((amp * gl * wob) as i32, (amp * gr * wob) as i32);
                ui.c.vline(x, mid_l - hl, mid_l + hl, s.max(1), rgb(90, 170, 255));
                ui.c.vline(x, mid_r - hr, mid_r + hr, s.max(1), rgb(255, 160, 70));
            }
            ui.text_left(Rect::new(r.x + 3 * s, r.y + s, 12 * s, 12 * s), "L", th.text_faint);
            ui.text_left(Rect::new(r.x + 3 * s, r.cy() + s, 12 * s, 12 * s), "R", th.text_faint);
        }
        TileKind::Sound => {
            let name = t.fid.strip_prefix("snd:").unwrap_or(&t.fid);
            let peaks = peaks_of(name);
            let n = peaks.len().max(1) as i32;
            for (i, p) in peaks.iter().enumerate() {
                let x0 = r.x + i as i32 * r.w / n;
                let x1 = r.x + (i as i32 + 1) * r.w / n;
                let hh = ((r.h - 6 * s) as f32 * p.min(1.0)) as i32;
                ui.c.fill_rect(Rect::new(x0, r.cy() - hh / 2, (x1 - x0 - 1).max(1), hh.max(1)), rgb(250, 200, 80));
            }
            let sp = Rect::new(r.x + 3 * s, r.y + 3 * s, 22 * s, 22 * s);
            badge(ui, sp, rgb(28, 30, 38));
            ui.icon(sp.shrink(4 * s), Icon::Speaker, rgb(250, 200, 80));
        }
    }
    ui.c.stroke_rect(r, 1, with_alpha(0, 160));
}

/// The Effects panel's fields as shown: (name, its `fx_tab`: layouts are saved with it).
const FX_TABS: [(&str, u8); 3] = [("Video", 0), ("Audio", FX_AUDIO), ("Colour", 1)];
pub const FX_AUDIO: u8 = 2;

/// The Effects panel: video effects, audio effects, and colour grading.
pub fn panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    panel_mode(ui, ed, r, out, false)
}

/// The Transitions panel: video transitions and transition sounds.
pub fn transitions_panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    panel_mode(ui, ed, r, out, true)
}

fn panel_mode(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>, trans: bool) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    // Tabs (Effects panel only): video effects, audio effects, colour grading.
    let (tabs, rest) = if trans { (Rect::default(), r) } else { r.take_top(rh + 2 * pad) };
    let names: &[(&str, u8)] = if trans { &[] } else { &FX_TABS };
    // (The Transitions panel has no tabs: guard the division.)
    let q = if trans { 0 } else { rh };
    let tw = (tabs.w - q - (names.len() as i32 + 1) * pad) / (names.len() as i32).max(1);
    if !trans {
        ui.help(id("fx-help"), Rect::new(tabs.right() - q - pad / 2, tabs.y + pad, q, rh), "Effects", "Click a tile: it goes on the selected clips. Drag it onto a clip. Fine-tune in the Inspector.");
    }
    if !trans && !names.iter().any(|n| n.1 == ed.fx_tab) {
        ed.fx_tab = 0;
    }
    for (i, &(name, tab)) in names.iter().enumerate() {
        let tr = Rect::new(tabs.x + pad + i as i32 * (tw + pad), tabs.y + pad, tw, rh);
        let b = ui.press(id_n("fx-tab", i), tr);
        let on = ed.fx_tab == tab;
        let col = ui.choice_face(tr, ui.radius(), on, &b);
        ui.text_center(tr, name, col);
        if b.clicked && !on {
            ed.fx_tab = tab;
            ed.fx_scroll = 0;
        }
    }
    if !trans && ed.fx_tab == 1 {
        colour_tab(ui, ed, rest, out);
        return;
    }
    // Effects and Transitions can both be on screen: each keeps its own scroll.
    let (mut scroll, mut total_h) = if trans { (ed.tr_scroll, ed.tr_total) } else { (ed.fx_scroll, ed.fx_total) };
    let list = rest;

    // Sections of tiles.
    let mut sections: Vec<(String, Vec<Tile>)> = Vec::new();
    let tile = |fid: &str, label: &str, kind: TileKind| Tile { fid: fid.to_string(), label: label.to_string(), kind };
    let sounds = super::sounds::list_cached();
    if trans && ed.tr_tab == 0 {
        // Video: favourites on top, then the kinds.
        let fav: Vec<Tile> = KINDS.iter().filter(|k| ed.fav_fx.iter().any(|f| f == k.id)).map(|k| tile(k.id, k.label, TileKind::Transition)).collect();
        sections.push(("Favourites".into(), fav));
        for g in GROUPS {
            sections.push((g.to_string(), KINDS.iter().filter(|k| k.group == g).map(|k| tile(k.id, k.label, TileKind::Transition)).collect()));
        }
    } else if trans {
        // Sound: favourite sounds on top, then all of them.
        let fav: Vec<Tile> = ed.fav_fx.iter().filter_map(|f| f.strip_prefix("snd:")).map(|n| tile(&format!("snd:{n}"), n, TileKind::Sound)).collect();
        sections.push(("Favourites".into(), fav));
        sections.push(("Sound transitions".into(), sounds.iter().map(|n| tile(&format!("snd:{n}"), n, TileKind::Sound)).collect()));
    } else if ed.fx_tab == FX_AUDIO {
        let mut fav: Vec<Tile> = audiofx::SPACE.iter().filter(|e| ed.fav_fx.iter().any(|f| f == e.0)).map(|e| tile(e.0, e.1, TileKind::Space)).collect();
        fav.extend(AUDIO_EFFECTS.iter().filter(|e| CLEANUP.contains(&e.0) && ed.fav_fx.iter().any(|f| f == e.0)).map(|e| tile(e.0, e.1, TileKind::CleanUp)));
        sections.push(("Favourites".into(), fav));
        sections.push(("Space and fun".into(), audiofx::SPACE.iter().map(|e| tile(e.0, e.1, TileKind::Space)).collect()));
        sections.push(("Clean-up".into(), AUDIO_EFFECTS.iter().filter(|e| CLEANUP.contains(&e.0)).map(|e| tile(e.0, e.1, TileKind::CleanUp)).collect()));
    } else {
        let mut fav: Vec<Tile> = VIDEO_EFFECTS.iter().filter(|e| ed.fav_fx.iter().any(|f| f == e.0)).map(|e| tile(e.0, e.1, TileKind::Picture)).collect();
        fav.extend(POSITION_EFFECTS.iter().filter(|e| ed.fav_fx.iter().any(|f| f == e.0)).map(|e| tile(e.0, e.1, TileKind::Position)));
        sections.push(("Favourites".into(), fav));
        for g in VIDEO_GROUPS {
            let name = if g == "Colour" { "Quick colour" } else { g };
            sections.push((name.into(), VIDEO_EFFECTS.iter().filter(|e| e.2 == g).map(|e| tile(e.0, e.1, TileKind::Picture)).collect()));
        }
        sections.push(("Position".into(), POSITION_EFFECTS.iter().map(|e| tile(e.0, e.1, TileKind::Position)).collect()));
    }

    // The scroll bar (content height from the last frame), then the grid in the rest.
    let list = ui.vscroll(id_n("fx-bar", trans as usize), list, &mut scroll, total_h, 60 * s);
    // Grid metrics: tiles share one size, scaled to the panel.
    let gap = 6 * s;
    let inner_w = list.w - 2 * pad - 6 * s;
    let cols = ((inner_w + gap) / (104 * s + gap)).clamp(1, 8);
    let tile_w = (inner_w - gap * (cols - 1)) / cols;
    let thumb_h = tile_w * 9 / 16;
    let tile_h = thumb_h + ui.m.text_h() + 8 * s;
    ui.c.push_clip(list);
    let t_anim = crate::ui::anim_time();
    let x0 = list.x + pad;
    let mut y = list.y - scroll;
    let tab_key = if trans { if ed.tr_tab == 0 { "t" } else { "ts" } } else if ed.fx_tab == FX_AUDIO { "ea" } else { "e" };
    for (si, (name, tiles)) in sections.iter().enumerate() {
        // At the top of the Transitions panel: Auto transitions, then Video /
        // Sound, then the length new ones get.
        if trans && si == 0 {
            y = auto_section(ui, ed, x0, y, inner_w, list.w, list.x, out);
            let half = (inner_w - rh - 2 * pad) / 2;
            for (k, name) in ["Video", "Sound"].iter().enumerate() {
                let tr = Rect::new(x0 + k as i32 * (half + pad), y, half, rh);
                let b = ui.press(id_n("tr-tab", k), tr);
                let on = ed.tr_tab as usize == k;
                let col = ui.choice_face(tr, ui.radius(), on, &b);
                ui.text_center(tr, name, col);
                if b.clicked && !on {
                    ed.tr_tab = k as u8;
                }
            }
            ui.help(id("tr-help"), Rect::new(x0 + inner_w - rh, y, rh, rh), if ed.tr_tab == 0 { "Transitions" } else { "Transition sounds" }, if ed.tr_tab == 0 { "Click a tile: it goes on the selected clips' cuts. Drag it onto a cut." } else { "Sounds that play with a transition. Click: on the selected clips' transitions; drag onto a cut." });
            y += rh + 6 * s;
            let row = Rect::new(x0, y, inner_w, rh);
            ui.text_left(Rect::new(row.x, row.y, 150 * s, rh), "New transitions last", th.text_dim);
            let bw = rh;
            let vx = row.right() - 2 * bw - 50 * s;
            if ui.button(id("fx-len-minus"), Rect::new(vx, row.y + s, bw, rh - 2 * s), "-") {
                ed.tr_dur = ((ed.tr_dur - 0.1) * 10.0).round().max(2.0) / 10.0;
                out.push(Action::FxPrefsChanged);
            }
            ui.text_center(Rect::new(vx + bw, row.y, 50 * s, rh), &format!("{:.1} s", ed.tr_dur), th.text);
            if ui.button(id("fx-len-plus"), Rect::new(vx + bw + 50 * s, row.y + s, bw, rh - 2 * s), "+") {
                ed.tr_dur = ((ed.tr_dur + 0.1) * 10.0).round().min(40.0) / 10.0;
                out.push(Action::FxPrefsChanged);
            }
            y += rh + 4 * s;
        }
        // No favourites yet: no Favourites section at all.
        if name == "Favourites" && tiles.is_empty() {
            continue;
        }
        let key = format!("{tab_key}:{name}");
        let mut open = !ed.fx_closed.contains(&key);
        let hr = Rect::new(list.x, y, list.w, rh);
        if hr.bottom() >= list.y && hr.y <= list.bottom() {
            let label = format!("{name}  ({})", tiles.len());
            if name == "Favourites" {
                ui.section_help(id_n("fx-head", si + 1000 * trans as usize), hr, &label, &mut open, "Favourites", "The star on any tile keeps it here, on top.");
            } else {
                ui.section(id_n("fx-head", si + 1000 * trans as usize), hr, &label, &mut open);
            }
            if open {
                ed.fx_closed.remove(&key);
            } else {
                ed.fx_closed.insert(key);
            }
        }
        y += rh + 2 * s;
        if !open {
            continue;
        }
        if name == "Sound transitions" {
            let br = Rect::new(x0, y, inner_w, rh);
            if ui.button(id("fx-snd-folder"), br, "Open the sounds folder") {
                out.push(Action::Notify(match super::sounds::open_folder() {
                    Ok(d) => format!("Put your sounds (WAV, MP3, FLAC, M4A...) in {}", d.display()),
                    Err(e) => format!("Could not open the sounds folder: {e}"),
                }));
            }
            ui.tip(br, "Your own sounds for transitions: put WAV, MP3, FLAC, AIFF or M4A files in this folder. They show here within a few seconds.");
            y += rh + 4 * s;
        }
        if tiles.is_empty() {
            continue;
        }
        for (i, t) in tiles.iter().enumerate() {
            let (cx, cy) = (i as i32 % cols, i as i32 / cols);
            let tr = Rect::new(x0 + cx * (tile_w + gap), y + cy * (tile_h + gap), tile_w, tile_h);
            if tr.bottom() < list.y || tr.y > list.bottom() {
                continue;
            }
            let thumb = Rect::new(tr.x, tr.y, tr.w, thumb_h);
            let bd = 24 * s;
            let star_r = Rect::new(thumb.right() - bd - 3 * s, thumb.y + 3 * s, bd, bd);
            let play_r = Rect::new(thumb.right() - bd - 3 * s, thumb.bottom() - bd - 3 * s, bd, bd);
            let audio = matches!(t.kind, TileKind::Sound | TileKind::Space | TileKind::CleanUp);
            let sb = ui.behave(id(&format!("fx-star-{}-{si}", t.fid)), star_r);
            let listen = audio && ui.icon_button(id(&format!("fx-play-{}-{si}", t.fid)), play_r, Icon::Play, false);
            let b = ui.behave(id(&format!("fx-item-{}-{si}", t.fid)), tr);
            let hot = b.hovered || sb.hovered;
            ui.c.fill_round_rect(tr.shrink(-2 * s), 4 * s, if hot { th.tab_hover } else { th.panel_alt });
            draw_thumb(ui, thumb, t, hot, t_anim);
            if audio {
                // A round accent button with a white triangle, ringed so it stands out on any picture.
                let ph = ui.hover(play_r);
                badge(ui, play_r, if ph { th.accent_hover } else { th.accent });
                let (cx, cy, k) = (play_r.cx() + s, play_r.cy(), 6 * s);
                ui.c.fill_triangle([(cx - k / 2 - s, cy - k), (cx - k / 2 - s, cy + k), (cx + k, cy)], rgb(255, 255, 255));
                ui.tip(play_r, "Listen to it");
            }
            let fav = ed.fav_fx.contains(&t.fid);
            badge(ui, star_r, if fav { rgb(70, 52, 10) } else if sb.hovered { rgb(60, 62, 72) } else { rgb(28, 30, 38) });
            star(ui, star_r.cx(), star_r.cy() + s / 2, 8 * s, fav || sb.hovered, if fav { rgb(255, 205, 60) } else if sb.hovered { rgb(230, 230, 235) } else { rgb(200, 200, 210) });
            ui.tip(star_r, if fav { "Remove from Favourites" } else { "Add to Favourites" });
            ui.c.push_clip(Rect::new(tr.x, thumb.bottom(), tr.w, tile_h - thumb_h).intersect(&list));
            ui.text_left(Rect::new(tr.x + 4 * s, thumb.bottom() + 3 * s, tr.w - 8 * s, ui.m.text_h()), &t.label, if hot { th.text } else { th.text_dim });
            ui.c.pop_clip();
            let desc = if let Some(n) = t.fid.strip_prefix("snd:") { format!("{n}: a sound for transitions. Click: on the selected clips' transitions; drag onto a cut.") } else { desc_of(&t.fid).to_string() };
            ui.tip(tr, &desc);
            if sb.clicked {
                if fav {
                    ed.fav_fx.retain(|f| *f != t.fid);
                } else {
                    ed.fav_fx.push(t.fid.clone());
                }
                out.push(Action::FxPrefsChanged);
            }
            if listen {
                out.push(match t.fid.strip_prefix("snd:") {
                    Some(n) => Action::PlaySound(n.to_string()),
                    None => Action::PreviewFx(t.fid.clone()),
                });
            }
            // Press: a drag may start; a click (no drag) applies it.
            if b.held && ui.inp.pressed[0] && !sb.hovered && !ui.hover(play_r) {
                ed.fx_drag = Some((t.fid.clone(), (ui.inp.mx, ui.inp.my), false));
            }
            if b.held {
                if let Some(d) = ed.fx_drag.as_mut() {
                    if d.0 == t.fid && ((ui.inp.mx - d.1 .0).abs() > 4 * s || (ui.inp.my - d.1 .1).abs() > 4 * s) {
                        d.2 = true;
                    }
                }
            }
            if b.clicked && !sb.hovered && !(audio && ui.hover(play_r)) && !ed.fx_drag.as_ref().is_some_and(|d| d.2) {
                out.push(Action::ApplyFx(t.fid.clone()));
            }
        }
        let rows = (tiles.len() as i32 + cols - 1) / cols;
        y += rows * (tile_h + gap) + 4 * s;
    }
    total_h = y + scroll - list.y;
    ui.c.pop_clip();
    if trans {
        (ed.tr_scroll, ed.tr_total) = (scroll, total_h);
    } else {
        (ed.fx_scroll, ed.fx_total) = (scroll, total_h);
    }
}


/// The Colour tab: grade the selected video clips with sliders (each with its
/// own reset), see it on a sample picture, start from a look.
/// The colour controls (looks, then a slider per setting) from `y` down;
/// returns the y under them.
fn grade_controls(ui: &mut Ui, inner: Rect, mut y: i32, fx: &mut videofx::VideoFx) -> i32 {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    // Looks as starting points.
    let mut x = inner.x;
    for (k, (id_, label, _, _)) in VIDEO_EFFECTS.iter().filter(|e| e.2 == "Looks").enumerate() {
        let cw = super::timeline_popups::chip_w(ui, label);
        if x + cw > inner.right() {
            x = inner.x;
            y += rh + 4 * s;
        }
        if super::timeline_popups::chip(ui, id_n("col-look", k), Rect::new(x, y, cw, rh), label, false) {
            videofx::apply(id_, fx);
        }
        x += cw + 4 * s;
    }
    y += rh + 8 * s;
    // Sliders: (label, value, lo, hi, default, unit scale)
    let rows: [(&str, f32, f32, f32, f32); 16] = [
        ("Exposure", fx.brightness, -0.5, 0.5, 0.0),
        ("Contrast", fx.contrast, 0.5, 1.5, 1.0),
        ("Saturation", fx.saturation, 0.0, 2.0, 1.0),
        ("Vibrance", fx.vibrance, -1.0, 1.0, 0.0),
        ("Warmth", fx.warmth, -1.0, 1.0, 0.0),
        ("Tint", fx.tint, -1.0, 1.0, 0.0),
        ("Shadows", fx.shadows, -1.0, 1.0, 0.0),
        ("Highlights", fx.highlights, -1.0, 1.0, 0.0),
        ("Blur", fx.blur, 0.0, 30.0, 0.0),
        ("Sharpen", fx.sharpen, 0.0, 2.0, 0.0),
        ("Blacks", fx.blacks, -1.0, 1.0, 0.0),
        ("Whites", fx.whites, -1.0, 1.0, 0.0),
        ("Pivot", fx.pivot, 0.2, 0.8, 0.5),
        ("Lift", fx.lift, -0.5, 0.5, 0.0),
        ("Gamma", fx.gamma, 0.5, 2.0, 1.0),
        ("Gain", fx.gain, 0.0, 2.0, 1.0),
    ];
    let lw = 80 * s;
    let vw = 56 * s;
    for (k, (label, v, lo, hi, def)) in rows.iter().enumerate() {
        let row = Rect::new(inner.x, y, inner.w, rh);
        ui.text_right(Rect::new(row.x, y, lw, rh), label, if (v - def).abs() > 1e-4 { th.text } else { th.text_dim });
        let rr = Rect::new(row.right() - 22 * s, y + 2 * s, 20 * s, rh - 4 * s);
        let sr = Rect::new(row.x + lw + 8 * s, y, row.w - lw - vw - 34 * s, rh);
        let mut f = (v - lo) / (hi - lo);
        let shown = if k == 8 {
            format!("{v:.0} px")
        } else if (1..=2).contains(&k) || k == 12 {
            format!("{:.0}%", v * 100.0)
        } else if k >= 14 {
            format!("{v:.2}")
        } else {
            format!("{:+.0}", v * 100.0)
        };
        let moved = crate::ui::form::unit_slider(ui, id_n("col-sl", k), Rect::new(sr.x, sr.y, sr.w + vw, rh), &mut f, &shown, vw);
        let nv = if moved { Some(lo + f * (hi - lo)) } else { None };
        ui.tip(rr, "Back to the default");
        let reset = (v - def).abs() > 1e-4 && ui.button(id_n("col-rs", k), rr, "o");
        let val = if reset { Some(*def) } else { nv };
        if let Some(nv) = val {
            let nv = (nv * 100.0).round() / 100.0;
            match k {
                0 => fx.brightness = nv,
                1 => fx.contrast = nv,
                2 => fx.saturation = nv,
                3 => fx.vibrance = nv,
                4 => fx.warmth = nv,
                5 => fx.tint = nv,
                6 => fx.shadows = nv,
                7 => fx.highlights = nv,
                8 => fx.blur = nv.round(),
                9 => fx.sharpen = nv,
                10 => fx.blacks = nv,
                11 => fx.whites = nv,
                12 => fx.pivot = nv,
                13 => fx.lift = nv,
                14 => fx.gamma = nv,
                _ => fx.gain = nv,
            }
        }
        y += rh + 3 * s;
    }
    // Tone curve: five points (darks to lights); drag one up / down; right-click straightens it.
    y += 4 * s;
    {
        let side = (inner.w - 8 * s).clamp(60 * s, 220 * s);
        let box_r = Rect::new(inner.x + (inner.w - side) / 2, y, side, side * 2 / 3);
        ui.c.fill_rect(box_r, th.panel_alt);
        for k in 1..4 {
            let gx = box_r.x + box_r.w * k / 4;
            ui.c.vline(gx, box_r.y, box_r.bottom(), 1, th.border);
            let gy = box_r.y + box_r.h * k / 4;
            ui.c.hline(box_r.x, box_r.right(), gy, 1, th.border);
        }
        let to_screen = |x: f32, v: f32| (box_r.x as f32 + x * box_r.w as f32, box_r.bottom() as f32 - v.clamp(-0.1, 1.1) * box_r.h as f32);
        let mut prev = to_screen(0.0, videofx::curve_at(&fx.curve, 0.0));
        for i in 1..=48 {
            let x = i as f32 / 48.0;
            let p = to_screen(x, videofx::curve_at(&fx.curve, x));
            ui.c.line(prev.0 as i32, prev.1 as i32, p.0 as i32, p.1 as i32, s.max(1), th.text);
            prev = p;
        }
        let b = ui.behave(id("col-curve"), box_r);
        ui.tip(box_r, "Tone curve: drag a point up to brighten that part of the light range, down to darken it (an S shape adds contrast); right-click straightens it");
        if b.hovered && ui.inp.pressed[0] {
            ui.st.curve_point = ((ui.inp.mx - box_r.x) as f32 / box_r.w as f32 * 4.0).round().clamp(0.0, 4.0) as usize;
        }
        if b.held {
            let k = ui.st.curve_point.min(4);
            let v = (box_r.bottom() - ui.inp.my) as f32 / box_r.h as f32;
            fx.curve[k] = (v.clamp(-0.2, 1.2) * 100.0).round() / 100.0;
        }
        if b.hovered && ui.inp.pressed[1] {
            fx.curve = videofx::CURVE_STRAIGHT;
        }
        for (k, v) in fx.curve.iter().enumerate() {
            let (px, py) = to_screen(k as f32 / 4.0, *v);
            ui.c.circle(px, py, 3.5 * s as f32, 0.0, if b.held && ui.st.curve_point == k { th.accent_hover } else { rgb(255, 255, 255) });
        }
        ui.c.stroke_rect(box_r, 1, th.border);
        ui.text_center(Rect::new(box_r.x, box_r.bottom() + 2 * s, box_r.w, rh), "Tone curve", if fx.curve != videofx::CURVE_STRAIGHT { th.text } else { th.text_dim });
        y = box_r.bottom() + rh + 8 * s;
    }
    // Where the grade applies: everywhere, or inside a rectangle / ellipse (a soft "window").
    {
        let lw = 80 * s;
        ui.text_left(Rect::new(inner.x, y, lw, rh), "Grade in", if fx.mask.is_some() { th.text } else { th.text_dim });
        let bx = inner.x + lw;
        let cur = fx.mask.map(|m| if m.ellipse { 2 } else { 1 }).unwrap_or(0);
        let masks = ["Everywhere", "Rectangle", "Ellipse"];
        let sw = crate::ui::form::select_w(ui, masks[cur], (inner.w - lw).min(160 * s));
        if let Some(k) = crate::ui::form::select(ui, id("col-mask"), Rect::new(bx, y, sw, rh), &masks, cur) {
            if k != cur {
                fx.mask = match k {
                    0 => None,
                    _ => Some(fx.mask.map_or(super::compose::Mask { feather: 0.15, ..super::compose::Mask::new(k == 2) }, |m| super::compose::Mask { ellipse: k == 2, ..m })),
                };
            }
        }
        y += rh + 3 * s;
        if let Some(m) = fx.mask {
            let rows: [(&str, f32, f32, f32); 5] = [("Across", m.cx, 0.0, 1.0), ("Up / down", m.cy, 0.0, 1.0), ("Width", m.w, 0.02, 1.5), ("Height", m.h, 0.02, 1.5), ("Soft edge", m.feather, 0.0, 0.5)];
            for (k, (label, v, lo, hi)) in rows.iter().enumerate() {
                ui.text_left(Rect::new(inner.x + 8 * s, y, lw - 8 * s, rh), label, th.text_dim);
                let sr = Rect::new(inner.x + lw, y, inner.w - lw - 56 * s, rh);
                let mut f = (v - lo) / (hi - lo);
                if ui.slider(id_n("col-mask-sl", k), sr, &mut f) {
                    let nv = ((lo + f * (hi - lo)) * 100.0).round() / 100.0;
                    if let Some(mm) = fx.mask.as_mut() {
                        match k {
                            0 => mm.cx = nv,
                            1 => mm.cy = nv,
                            2 => mm.w = nv,
                            3 => mm.h = nv,
                            _ => mm.feather = nv,
                        }
                    }
                }
                ui.text_right(Rect::new(sr.right(), y, 52 * s, rh), &format!("{:.0}%", v * 100.0), th.text);
                y += rh + 3 * s;
            }
            let w = super::timeline_popups::chip_w(ui, "Invert (outside)");
            if super::timeline_popups::chip(ui, id("col-mask-inv"), Rect::new(inner.x + lw, y, w, rh), "Invert (outside)", m.invert) {
                if let Some(mm) = fx.mask.as_mut() {
                    mm.invert = !mm.invert;
                }
            }
            y += rh + 3 * s;
        }
        y += 4 * s;
    }
    // Qualifier: pick a colour on the hue strip, then change just that colour.
    {
        let lw = 80 * s;
        let on = fx.qual[1] > 0.0;
        ui.text_left(Rect::new(inner.x, y, lw, rh), "Qualifier", if on { th.text } else { th.text_dim });
        let xw = if on { rh } else { 0 };
        let strip = Rect::new(inner.x + lw, y + 3 * s, (inner.w - lw - xw - 4 * s).max(20 * s), rh - 6 * s);
        // The hues (as pushes from mid grey), and the chosen range.
        let n = strip.w.max(1);
        for i in 0..n {
            let a = (i as f32 + 0.5) / n as f32 * 360.0;
            let (sn, cs) = a.to_radians().sin_cos();
            let (u, v) = (cs * 0.25, sn * 0.25);
            let q = |c: f32| (c.clamp(0.0, 1.0) * 255.0) as u32;
            let col = 0xFF00_0000 | q(0.5 + 1.5748 * v) << 16 | q(0.5 - 0.1873 * u - 0.4681 * v) << 8 | q(0.5 + 1.8556 * u);
            ui.c.vline(strip.x + i, strip.y, strip.bottom(), 1, col);
        }
        if on {
            let x_of = |deg: f32| strip.x + (deg.rem_euclid(360.0) / 360.0 * n as f32) as i32;
            for d in [fx.qual[0] - fx.qual[1] / 2.0, fx.qual[0] + fx.qual[1] / 2.0] {
                ui.c.vline(x_of(d), strip.y - 2 * s, strip.bottom() + 2 * s, s.max(1), rgb(255, 255, 255));
            }
            ui.c.circle(x_of(fx.qual[0]) as f32, strip.cy() as f32, 3.0 * s as f32, 0.0, rgb(255, 255, 255));
        }
        let b = ui.behave(id("col-qual"), strip);
        ui.tip(strip, "Click a colour to change just that colour (skies, skin, grass...); then Width, Hue shift, Saturation and Lightness below");
        if b.held {
            fx.qual[0] = (((ui.inp.mx - strip.x) as f32 / n as f32) * 360.0).clamp(0.0, 359.0).round();
            if fx.qual[1] <= 0.0 {
                fx.qual[1] = 40.0;
            }
        }
        if on {
            let xr = Rect::new(strip.right() + 4 * s, y, xw, rh);
            ui.tip(xr, "Turn the qualifier off");
            if ui.button(id("col-qual-x"), xr, "x") {
                fx.qual = videofx::QUAL_OFF;
            }
        }
        y += rh + 3 * s;
        if fx.qual[1] > 0.0 {
            let rows: [(&str, usize, f32, f32, String); 4] = [
                ("Width", 1, 10.0, 180.0, format!("{:.0} deg", fx.qual[1])),
                ("Hue shift", 2, -180.0, 180.0, format!("{:+.0} deg", fx.qual[2])),
                ("Saturation", 3, -1.0, 1.0, format!("{:+.0}%", fx.qual[3] * 100.0)),
                ("Lightness", 4, -0.5, 0.5, format!("{:+.0}", fx.qual[4] * 100.0)),
            ];
            for (label, k, lo, hi, shown) in rows {
                ui.text_left(Rect::new(inner.x + 8 * s, y, lw - 8 * s, rh), label, th.text_dim);
                let sr = Rect::new(inner.x + lw, y, inner.w - lw - 56 * s, rh);
                let mut f = (fx.qual[k] - lo) / (hi - lo);
                if ui.slider(id_n("col-qual-sl", k), sr, &mut f) {
                    fx.qual[k] = ((lo + f * (hi - lo)) * 100.0).round() / 100.0;
                }
                ui.text_right(Rect::new(sr.right(), y, 52 * s, rh), &shown, th.text);
                y += rh + 3 * s;
            }
        }
        y += 4 * s;
    }
    // Colour wheels: drag the dot towards a colour to push the shadows / mids / highlights that way.
    let n = 3;
    let gap = 8 * s;
    let d = ((inner.w - gap * (n - 1)) / n).clamp(40 * s, 110 * s);
    let total = d * n + gap * (n - 1);
    let x0 = inner.x + (inner.w - total).max(0) / 2;
    for (k, label) in ["Shadows", "Mids", "Highlights"].iter().enumerate() {
        let wr = Rect::new(x0 + k as i32 * (d + gap), y, d, d);
        colour_wheel(ui, wr);
        let (cb, cr) = (fx.wheels[k * 2], fx.wheels[k * 2 + 1]);
        let rad = d as f32 / 2.0 - 2.0;
        let (dx, dy) = (wr.cx() as f32 + cb * rad, wr.cy() as f32 - cr * rad);
        ui.c.circle(dx, dy, 4.0 * s as f32, 1.5 * s as f32, rgb(255, 255, 255));
        let b = ui.behave(id_n("col-wheel", k), wr);
        ui.tip(wr, &format!("{label}: drag towards a colour to push the {} that way; right-click to reset", label.to_lowercase()));
        if b.held {
            let (mx, my) = (ui.inp.mx as f32 - wr.cx() as f32, ui.inp.my as f32 - wr.cy() as f32);
            let (mut u, mut v) = (mx / rad, -my / rad);
            let m = (u * u + v * v).sqrt();
            if m > 1.0 {
                u /= m;
                v /= m;
            }
            fx.wheels[k * 2] = (u * 100.0).round() / 100.0;
            fx.wheels[k * 2 + 1] = (v * 100.0).round() / 100.0;
        }
        if b.hovered && ui.inp.pressed[1] {
            fx.wheels[k * 2] = 0.0;
            fx.wheels[k * 2 + 1] = 0.0;
        }
        ui.text_center(Rect::new(wr.x, wr.bottom() + 2 * s, wr.w, rh), label, if cb != 0.0 || cr != 0.0 { th.text } else { th.text_dim });
    }
    y + d + rh + 4 * s
}

/// A colour wheel: the colours a push towards each point gives mid grey.
fn colour_wheel(ui: &mut Ui, r: Rect) {
    let th = ui.th;
    let sz = r.w.min(r.h).max(2) as usize;
    let rad = sz as f32 / 2.0;
    let mut px = vec![0u32; sz * sz];
    for yy in 0..sz {
        for xx in 0..sz {
            let (u, v) = ((xx as f32 + 0.5 - rad) / rad, -(yy as f32 + 0.5 - rad) / rad);
            let m = (u * u + v * v).sqrt();
            if m > 1.0 {
                px[yy * sz + xx] = th.panel;
                continue;
            }
            let (cb, cr) = (u * 0.3, v * 0.3);
            let y = 0.5f32;
            let q = |c: f32| (c.clamp(0.0, 1.0) * 255.0) as u32;
            let (rr, gg, bb) = (y + 1.5748 * cr, y - 0.1873 * cb - 0.4681 * cr, y + 1.8556 * cb);
            px[yy * sz + xx] = 0xFF00_0000 | q(rr) << 16 | q(gg) << 8 | q(bb);
        }
    }
    ui.c.blit_scaled(Rect::new(r.x, r.y, sz as i32, sz as i32), &px, sz, sz);
    ui.c.circle(r.cx() as f32, r.cy() as f32, rad - 1.0, 1.0, th.border);
}

/// A placed effect's length and fades (sliders and quick choices) in `inner`
/// from `y`; returns the y under the last row (its bottom).
pub fn region_time_controls(ui: &mut Ui, inner: Rect, mut y: i32, n: &mut crate::app::fxregion::FxRegion) -> i32 {
    use crate::app::fxregion::MIN_LEN;
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    // Length and fades (seconds).
    let lw = 80 * s;
    let vw = 56 * s;
    let len = n.len();
    let rows: [(&str, f64, f64); 3] = [("Length", len, 30.0), ("Fade in", n.fade_in, len.min(10.0)), ("Fade out", n.fade_out, len.min(10.0))];
    for (k, (label, v, hi)) in rows.iter().enumerate() {
        ui.text_left(Rect::new(inner.x, y, lw, rh), label, th.text_dim);
        let sr = Rect::new(inner.x + lw, y, inner.w - lw - vw, rh);
        let lo = if k == 0 { MIN_LEN } else { 0.0 };
        let mut f = ((v - lo) / (hi - lo).max(1e-6)) as f32;
        if ui.slider(id_n("colr-time", k), sr, &mut f) {
            let nv = ((lo + f.clamp(0.0, 1.0) as f64 * (hi - lo)) * 20.0).round() / 20.0;
            match k {
                0 => n.end = n.start + nv.max(MIN_LEN),
                1 => n.fade_in = nv,
                _ => n.fade_out = nv,
            }
        }
        ui.text_right(Rect::new(sr.right(), y, vw, rh), &format!("{v:.2} s"), th.text);
        y += rh + 3 * s;
    }
    // Quick fade choices.
    let mut x = inner.x;
    for (k, (label, f)) in [("No fades", 0.0f64), ("Quick fades", 0.25), ("Slow fades", 1.0)].iter().enumerate() {
        let cw = super::timeline_popups::chip_w(ui, label);
        if x + cw > inner.right() {
            x = inner.x;
            y += rh + 4 * s;
        }
        if super::timeline_popups::chip(ui, id_n("colr-fade", k), Rect::new(x, y, cw, rh), label, false) {
            n.fade_in = (*f).min(n.len() / 2.0);
            n.fade_out = (*f).min(n.len() / 2.0);
        }
        x += cw + 4 * s;
    }
    y + rh
}

/// A placed picture effect / colour floater in the Colour tab: when and how
/// it fades, then its grade (added on top of the clips' own).
fn region_colour(ui: &mut Ui, ed: &mut Editor, inner: Rect, g: crate::app::fxregion::FxRegion) {
    use crate::app::fxregion::RegionFx;
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let RegionFx::Video(fx0) = &g.fx else { return };
    let mut fx = fx0.clone();
    let mut n = g.clone();
    let mut y = inner.y;
    let track = ed.find_region(g.id).map_or(String::new(), |(t, _)| ed.tracks[t].name.clone());
    ui.text_left(Rect::new(inner.x, y, inner.w, rh), &format!("{} on {track}", g.label), th.text);
    y += rh;
    ui.text_left(Rect::new(inner.x, y, inner.w, rh), &format!("{} to {} ({:.2} s)", ed.timecode(g.start), ed.timecode(g.end), g.len()), th.text_dim);
    y += rh + 4 * s;
    // A live picture.
    let ph = (inner.w * 9 / 16).min(150 * s);
    let pic = Rect::new(inner.x, y, ph * 16 / 9, ph);
    let (px, w, h) = videofx::apply_rgb(&fx, &sample_scene(), 192);
    ui.c.blit_scaled(pic, &px, w, h);
    ui.c.stroke_rect(pic, 1, with_alpha(0, 160));
    y = pic.bottom() + 6 * s;
    y = region_time_controls(ui, inner, y, &mut n);
    y += 8 * s;
    y = grade_controls(ui, inner, y, &mut fx);
    y += 6 * s;
    let bw = 140 * s;
    let reset = ui.button(id("colr-reset"), Rect::new(inner.x, y, bw.min(inner.w), rh), "Reset all");
    if reset {
        fx = videofx::VideoFx::default();
    }
    let (rx, ry) = if inner.x + 2 * bw + 6 * s <= inner.right() { (inner.x + bw + 6 * s, y) } else { (inner.x, y + rh + 4 * s) };
    if ui.button(id("colr-remove"), Rect::new(rx, ry, bw.min(inner.w), rh), "Remove it") {
        ed.remove_region(g.id);
        return;
    }
    n.fx = RegionFx::Video(fx);
    n.tidy();
    if n != g {
        if ui.inp.pressed[0] || !ui.inp.down[0] {
            ed.record_edit(&format!("Adjust {}", g.label));
        }
        if let Some(r) = ed.region_mut(g.id) {
            *r = n;
        }
    }
}

fn colour_tab(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    let inner = Rect::new(r.x + pad, r.y + pad, r.w - 2 * pad, r.h - 2 * pad);
    // A selected colour floater / placed picture effect: its own settings.
    if let Some(g) = ed.fx_sel.and_then(|g| ed.region(g)).filter(|g| !g.is_audio()).cloned() {
        region_colour(ui, ed, inner, g);
        return;
    }
    // The clips it works on: the selected video clips (and the video linked to selected audio).
    let mut ids: Vec<u64> = ed.clips.iter().filter(|c| ed.selected.contains(&c.id) && c.kind == TrackKind::Video).map(|c| c.id).collect();
    if ids.is_empty() {
        let links: Vec<u64> = ed.clips.iter().filter(|c| ed.selected.contains(&c.id)).map(|c| c.link).collect();
        ids = ed.clips.iter().filter(|c| c.kind == TrackKind::Video && links.contains(&c.link)).map(|c| c.id).collect();
    }
    let Some(first) = ids.first().and_then(|i| ed.clip(*i)).cloned() else {
        ui.text_wrap(Rect::new(inner.x, inner.y, inner.w, 4 * rh), "Select a video clip to grade it: exposure, contrast, saturation, vibrance, warmth, tint, shadows, highlights, blur and sharpen, with a live picture.", th.text_faint);
        return;
    };
    // A keyed clip: the look at the playhead (changes are keyed there).
    let at = |c: &Clip| ed.program.position.clamp(c.start, (c.end() - 1e-6).max(c.start));
    let mut fx = super::compose::keyed_fx(&first, at(&first));
    let before = fx.clone();
    let mut y = inner.y;
    // The picture: the sample scene, or a scope of the clip's frame at the playhead (graded).
    {
        let views = ["Sample", "Waveform", "Vectorscope", "Histogram"];
        let cur = ed.colour_view as usize;
        let sw = crate::ui::form::select_w(ui, views.get(cur).copied().unwrap_or("Sample"), (inner.w / 2).max(100 * s));
        if let Some(i) = crate::ui::form::select(ui, id("col-view"), Rect::new(inner.x, y, sw, rh), &views, cur.min(3)) {
            ed.colour_view = i as u8;
        }
        y += rh + 4 * s;
    }
    let ph = (inner.w * 9 / 16).min(170 * s);
    let pic = Rect::new(inner.x, y, ph * 16 / 9, ph);
    let frame = (ed.colour_view > 0).then(|| {
        let t = ed.program.position;
        let c = ed.clips.iter().find(|c| ids.contains(&c.id) && t >= c.start && t < c.end()).or_else(|| ed.clip(first.id)).cloned()?;
        let path = ed.media_item(c.media).map(|m| m.info.path.clone())?;
        match ed.video.frame_at(c.media, c.stream, &path, c.src_at(t.clamp(c.start, c.end() - 1e-6))) {
            super::video::FrameState::Ready(f) | super::video::FrameState::Pending(Some(f)) => Some(f),
            _ => None,
        }
    });
    match frame.flatten() {
        Some(f) => {
            let (px, w, h) = videofx::apply_rgb(&fx, f.rgb(), 240);
            let im = crate::media::video::Image { w, h, px };
            let (sw, sh) = (pic.w.max(2) as usize, pic.h.max(2) as usize);
            let sc = videofx::scope(ed.colour_view, &im, sw, sh);
            ui.c.blit_scaled(pic, &sc, sw, sh);
            ui.tip(pic, match ed.colour_view {
                1 => "Waveform: the light of each column of the picture, from black (bottom) to white (top)",
                2 => "Vectorscope: colours by hue and strength (centre = grey); the brown line is where skin tones sit",
                _ => "Histogram: how many pixels are at each level, for red, green and blue",
            });
        }
        None => {
            let (px, w, h) = videofx::apply_rgb(&fx, &sample_scene(), 192);
            ui.c.blit_scaled(pic, &px, w, h);
            if ed.colour_view > 0 {
                ui.text_center(pic, "Put the playhead on the clip for its scopes", rgb(240, 240, 240));
            }
        }
    }
    ui.c.stroke_rect(pic, 1, with_alpha(0, 160));
    let n = ids.len();
    let keyed_note = if first.keys.is_empty() { "" } else { " (keyframe at the playhead)" };
    ui.text_left(Rect::new(inner.x, pic.bottom() + 2 * s, inner.w, rh), &if n > 1 { format!("{n} clips: {}{keyed_note}", first.label) } else { format!("{}{keyed_note}", first.label) }, th.text_dim);
    y = pic.bottom() + rh + 4 * s;
    // The picture stays in view: the settings scroll in their own box under it
    // (when there's room for one; else the panel scrolls as a whole).
    let pinned = inner.bottom() - y >= 5 * rh;
    let inner = if pinned {
        ui.c.hline(inner.x, inner.right(), y - 2 * s, 1, th.border);
        let view = ui.vscroll(id("col-scroll"), Rect::new(inner.x, y, inner.w, inner.bottom() - y), &mut ed.colour_scroll, ed.colour_h, rh * 3);
        ui.c.push_clip(view);
        y = view.y - ed.colour_scroll;
        Rect::new(view.x, y, view.w, view.h)
    } else {
        inner
    };
    let top = y;
    y = grade_controls(ui, inner, y, &mut fx);
    y += 6 * s;
    // Colour table (.cube): which, and how much.
    {
        let name = if fx.lut.is_empty() { "No colour table".to_string() } else { std::path::Path::new(&fx.lut).file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() };
        let lw = 80 * s;
        ui.text_left(Rect::new(inner.x, y, lw, rh), "LUT", if fx.lut.is_empty() { th.text_dim } else { th.text });
        let chw = ui.measure("Choose...") + 16 * s;
        let xw = if fx.lut.is_empty() { 0 } else { rh };
        let nr = Rect::new(inner.x + lw, y, (inner.w - lw - chw - xw - 8 * s).max(20 * s), rh);
        ui.c.push_clip(nr);
        ui.text_left(nr, &name, if fx.lut.is_empty() { th.text_faint } else { th.text });
        ui.c.pop_clip();
        let cr = Rect::new(nr.right() + 4 * s, y, chw, rh);
        ui.tip(cr, "A colour look-up table (.cube) for the selected clips, applied after the grade");
        if ui.button(id("col-lut"), cr, "Choose...") {
            out.push(Action::PickLut);
        }
        if !fx.lut.is_empty() {
            let xr = Rect::new(cr.right() + 4 * s, y, xw, rh);
            ui.tip(xr, "Take the colour table off");
            if ui.button(id("col-lut-x"), xr, "x") {
                fx.lut.clear();
            }
            y += rh + 3 * s;
            let mut f = fx.lut_mix;
            ui.text_left(Rect::new(inner.x, y, lw, rh), "LUT amount", th.text_dim);
            let sr = Rect::new(inner.x + lw, y, inner.w - lw - 56 * s, rh);
            if ui.slider(id("col-lut-mix"), sr, &mut f) {
                fx.lut_mix = (f * 100.0).round() / 100.0;
            }
            ui.text_right(Rect::new(sr.right(), y, 52 * s, rh), &format!("{:.0}%", fx.lut_mix * 100.0), th.text);
        }
        y += rh + 6 * s;
    }
    // White balance from the picture: Pick white, then click something white or grey in the preview.
    {
        let lw = ui.measure("Pick white") + 20 * s;
        let pr = Rect::new(inner.x, y, lw, rh);
        ui.tip(pr, "Then click something that should be white or grey in the timeline preview: Warmth and Tint are set to make it neutral");
        if super::timeline_popups::chip(ui, id("col-pickwhite"), pr, "Pick white", ed.pick_white) {
            ed.pick_white = !ed.pick_white;
        }
        if ed.pick_white {
            ui.text_left(Rect::new(pr.right() + 6 * s, y, inner.w - lw - 6 * s, rh), "Click a white or grey spot in the preview", th.accent_hover);
        }
        if let Some((wm, tn)) = ed.picked_white.take() {
            fx.warmth = (wm * 100.0).round() / 100.0;
            fx.tint = (tn * 100.0).round() / 100.0;
        }
        y += rh + 6 * s;
    }
    let bw = ((inner.w - 12 * s) / 4).max(40 * s);
    if ui.button(id("col-reset"), Rect::new(inner.x, y, bw, rh), "Reset all") {
        fx = videofx::VideoFx::default();
    }
    let cr = Rect::new(inner.x + bw + 4 * s, y, bw, rh);
    ui.tip(cr, "Copy this grade (paste it on other clips)");
    if ui.button(id("col-copy"), cr, "Copy") {
        ed.grade_clipboard = Some(fx.clone());
        out.push(Action::Notify("Grade copied: select other clips and Paste".into()));
    }
    let pr = Rect::new(cr.right() + 4 * s, y, bw, rh);
    ui.tip(pr, "Put the copied grade on the selected clips");
    if ui.button(id("col-paste"), pr, "Paste") {
        if let Some(g) = ed.grade_clipboard.clone() {
            fx = g;
        }
    }
    let br = Rect::new(pr.right() + 4 * s, y, bw, rh);
    ui.tip(br, "Before: the preview shows the clips without their grade (exports always have it)");
    if super::timeline_popups::chip(ui, id("col-before"), br, "Before", ed.grade_bypass) {
        ed.grade_bypass = !ed.grade_bypass;
    }
    if pinned {
        ed.colour_h = y + rh + 6 * s - top;
        ui.c.pop_clip();
    }
    if fx != before {
        // One undo step per slider drag (recorded at the press).
        if ui.inp.pressed[0] || !ui.inp.down[0] {
            ed.record_edit("Colour");
        }
        let (pos, fps) = (ed.program.position, ed.fps.max(1.0));
        for c in ed.clips.iter_mut().filter(|c| ids.contains(&c.id)) {
            if c.keys.is_empty() {
                c.vfx = fx.clone();
            } else {
                let now = pos.clamp(c.start, (c.end() - 1e-6).max(c.start));
                let nx = super::compose::keyed(c, now);
                let half = 0.5 / fps * c.speed.max(0.01);
                super::compose::set_key(c, now, &nx, &fx, half);
            }
        }
    }
}

/// The audio clean-up effects the Effects tab offers (fades and volume live
/// on the clip's bumpers and the mixer now).
const CLEANUP: [&str; 12] = ["a_voice", "a_loudness", "a_denoise", "a_dehum", "a_declick", "a_deess", "a_highpass", "a_lowpass", "a_gate", "a_comp", "a_limiter", "a_reset"];

impl Editor {
    /// Puts effect `fid` on the selected clips (a transition on video clips'
    /// starts; an audio effect on audio clips and the audio linked to selected
    /// video). Nothing selected: a transition goes on the cut at the playhead.
    pub fn apply_effect(&mut self, fid: &str) -> Result<String, String> {
        if let Some(name) = fid.strip_prefix("snd:") {
            // A sound on the selected clips' transitions.
            let targets: Vec<u64> = self.clips.iter().filter(|c| self.selected.contains(&c.id) && (c.tin.is_some() || c.tout.is_some())).map(|c| c.id).collect();
            if targets.is_empty() {
                return Err("Select clips that have a transition (or drag the sound onto a cut).".into());
            }
            self.record_edit(&format!("Transition sound: {name}"));
            let db = self.smooth.sound_db;
            for c in self.clips.iter_mut().filter(|c| targets.contains(&c.id)) {
                for tr in [&mut c.tin, &mut c.tout].into_iter().flatten() {
                    if tr.sound.is_none() {
                        tr.sound_db = db;
                    }
                    tr.sound = Some(name.to_string());
                }
            }
            return Ok(format!("{name} on {} transition(s)", targets.len()));
        }
        if is_transition(fid) {
            let mut targets: Vec<u64> = self.selected.iter().copied().filter(|id| self.clip(*id).is_some_and(|c| c.kind == TrackKind::Video)).collect();
            if targets.is_empty() {
                // The cut nearest the playhead (within half a second) on the top video track.
                let t = self.program.position;
                let c = self
                    .clips
                    .iter()
                    .filter(|c| c.kind == TrackKind::Video && (c.start - t).abs() < 0.5 && c.start > 1e-6)
                    .min_by(|a, b| (a.start - t).abs().total_cmp(&(b.start - t).abs()).then(a.track.cmp(&b.track)));
                match c {
                    Some(c) => targets.push(c.id),
                    None => return Err("Select video clips (or put the playhead on a cut), then click the transition.".into()),
                }
            }
            self.record_edit(&format!("Add {}", label_of(fid)));
            let tr = Transition { kind: fid.to_string(), dur: self.tr_dur, ..Default::default() };
            for id in &targets {
                if let Some(c) = self.clips.iter_mut().find(|c| c.id == *id) {
                    c.tin = Some(tr.clone());
                }
            }
            return Ok(format!("{} on {} clip(s)", label_of(fid), targets.len()));
        }
        let links: Vec<u64> = self.selected.iter().filter_map(|id| self.clip(*id)).map(|c| c.link).collect();
        // A placed highlight copy takes effects as one: every clip of that placement.
        let insts: Vec<u64> = self.selected.iter().filter_map(|id| self.clip(*id)).map(|c| c.hl.1).filter(|i| *i != 0).collect();
        if fid == FLOATER {
            // At the playhead, on a selected video clip there (else the top one there).
            let t = self.program.position;
            let at = |c: &&Clip| c.kind == TrackKind::Video && t >= c.start && t < c.end() && !self.tracks.get(c.track).is_some_and(|tr| tr.titles);
            let c = self.clips.iter().filter(at).find(|c| self.selected.contains(&c.id) || links.contains(&c.link)).or_else(|| self.clips.iter().filter(at).min_by_key(|c| c.track)).map(|c| c.id);
            return match c {
                Some(c) => self.place_region(fid, c, t),
                None => Err("Put the playhead on a video clip (or drag the colour floater onto one).".into()),
            };
        }
        if is_video_fx(fid) {
            let targets: Vec<u64> = self.clips.iter().filter(|c| c.kind == TrackKind::Video && (self.selected.contains(&c.id) || links.contains(&c.link) || (c.hl.1 != 0 && insts.contains(&c.hl.1)))).map(|c| c.id).collect();
            if targets.is_empty() {
                return Err("Select video clips (or audio with its video), then click the effect.".into());
            }
            self.record_edit(&format!("Video effect: {}", label_of(fid)));
            for c in self.clips.iter_mut().filter(|c| targets.contains(&c.id)) {
                apply_picture(fid, c);
            }
            return Ok(format!("{} on {} video clip(s)", label_of(fid), targets.len()));
        }
        let targets: Vec<u64> = self
            .clips
            .iter()
            .filter(|c| c.kind == TrackKind::Audio && (self.selected.contains(&c.id) || links.contains(&c.link) || (c.hl.1 != 0 && insts.contains(&c.hl.1))))
            .map(|c| c.id)
            .collect();
        if targets.is_empty() {
            return Err("Select audio clips (or video with its audio), then click the effect.".into());
        }
        self.record_edit(&format!("Audio effect: {}", label_of(fid)));
        for c in self.clips.iter_mut().filter(|c| targets.contains(&c.id)) {
            audiofx::apply(fid, &mut c.afx);
        }
        if fid == "a_dehum" {
            // Which mains hum each clip has (50 or 60 Hz), heard from its sound.
            let mut found = Vec::new();
            for id in &targets {
                if let Some((f, clear)) = self.hum_of(*id) {
                    if let Some(c) = self.clips.iter_mut().find(|c| c.id == *id) {
                        c.afx.dehum = Some(f);
                    }
                    found.push((f, clear));
                }
            }
            let hz = |f: f32| found.iter().filter(|x| x.0 == f).count();
            let unclear = found.iter().filter(|x| x.1 < 3.0).count();
            let what = match (hz(50.0), hz(60.0)) {
                (0, 0) => "50 Hz (the sound is still being read: change it in Effects > the clip if it is 60 Hz)".to_string(),
                (_, 0) => "50 Hz hum".to_string(),
                (0, _) => "60 Hz hum".to_string(),
                (a, b) => format!("50 Hz on {a}, 60 Hz on {b}"),
            };
            let note = if unclear > 0 { format!(" ({unclear} clip(s) have little hum to take out)") } else { String::new() };
            return Ok(format!("Hum removal on {} audio clip(s): {what}{note}", targets.len()));
        }
        Ok(format!("{} on {} audio clip(s)", label_of(fid), targets.len()))
    }

    /// Where `fid` dropped on clip `clip` at `t` would be placed: (track,
    /// start, length). A sound effect on a video clip goes on its audio, a
    /// picture effect on an audio clip on its video; it starts at `t` and stays
    /// on the clip (3 s, or the clip if it is shorter).
    pub fn region_spot(&self, fid: &str, clip: u64, t: f64) -> Option<(usize, f64, f64)> {
        let c = self.clip(clip)?;
        let want = if sound_effect(fid) { TrackKind::Audio } else { TrackKind::Video };
        let tc = if c.kind == want {
            c
        } else {
            let linked = || self.clips.iter().filter(|o| o.kind == want && o.link == c.link && o.id != c.id);
            linked().find(|o| t >= o.start && t < o.end()).or_else(|| linked().next())?
        };
        let (cs, ce) = (tc.start, tc.end());
        let len = crate::app::fxregion::DEFAULT_LEN.min(ce - cs).max(crate::app::fxregion::MIN_LEN);
        let start = self.snap_frame(t.max(0.0)).clamp(cs, (ce - len).max(cs));
        Some((tc.track, start, len))
    }

    /// Places effect `fid` over 3 s of the track at `t` (see `region_spot`)
    /// and selects it. Undoable.
    pub fn place_region(&mut self, fid: &str, clip: u64, t: f64) -> Result<String, String> {
        use crate::app::fxregion::{FxRegion, RegionFx};
        let audio = sound_effect(fid);
        let Some((track, start, len)) = self.region_spot(fid, clip, t) else {
            return Err(if audio { "That clip has no audio".into() } else { "That clip has no video".into() });
        };
        let fx = if audio {
            let mut a = audiofx::AudioFx::default();
            audiofx::apply(fid, &mut a);
            RegionFx::Audio(a)
        } else {
            let mut v = videofx::VideoFx::default();
            videofx::apply(fid, &mut v);
            RegionFx::Video(v)
        };
        let label = if fid == FLOATER { "Colour floater".to_string() } else { label_of(fid) };
        self.record_edit(&format!("Place {label}"));
        let g = FxRegion::new(&label, start, len, fx);
        let id = g.id;
        let v = &mut self.tracks[track].fx;
        v.push(g);
        v.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.select_region(id);
        let more = if fid == FLOATER { " Set its colour in Effects > Colour." } else { "" };
        Ok(format!("{label} placed on {} for {len:.1} s: drag its ends to change the length (a drop without Shift covers the whole clip).{more}", self.tracks[track].name))
    }

    /// Selects a placed effect (and nothing else).
    /// A new adjustment layer: an "Adjustment" video track on top whose
    /// picture effect (a colour floater to start with) grades every clip
    /// under it, from In to Out, else over the selected clips, else the
    /// whole edit. Selected for editing in the Effects panel. One undo step.
    pub fn add_adjustment_layer(&mut self) -> String {
        let sel: Vec<&Clip> = self.clips.iter().filter(|c| self.selected.contains(&c.id)).collect();
        let (a, b) = match (self.mark_in, self.mark_out) {
            (Some(a), Some(b)) if b > a => (a, b),
            _ if !sel.is_empty() => sel.iter().fold((f64::MAX, f64::MIN), |(a, b), c| (a.min(c.start), b.max(c.end()))),
            _ => (0.0, self.content_end().max(super::fxregion::DEFAULT_LEN)),
        };
        self.record_edit("Add adjustment layer");
        let t = self.add_track(TrackKind::Video, "Adjustment");
        self.tracks[t].adjust = true;
        let mut g = super::fxregion::FxRegion::new("Adjustment layer", a, b - a, super::fxregion::RegionFx::Video(super::videofx::VideoFx::default()));
        g.fade_in = 0.0;
        g.fade_out = 0.0;
        let id = g.id;
        self.tracks[t].fx.push(g);
        self.select_region(id);
        format!("Adjustment layer from {} to {}: its look (Effects panel) grades every clip under it; drag its ends to change where", self.timecode(a), self.timecode(b))
    }

    pub fn select_region(&mut self, id: u64) {
        self.fx_sel = Some(id);
        self.selected.clear();
        self.tr_sel = None;
        self.title_sel = None;
    }

    /// (track, index) of placed effect `id`.
    pub fn find_region(&self, id: u64) -> Option<(usize, usize)> {
        self.tracks.iter().enumerate().find_map(|(ti, t)| t.fx.iter().position(|g| g.id == id).map(|k| (ti, k)))
    }

    pub fn region(&self, id: u64) -> Option<&crate::app::fxregion::FxRegion> {
        self.find_region(id).map(|(t, k)| &self.tracks[t].fx[k])
    }

    pub fn region_mut(&mut self, id: u64) -> Option<&mut crate::app::fxregion::FxRegion> {
        self.find_region(id).map(|(t, k)| &mut self.tracks[t].fx[k])
    }

    /// Removes placed effect `id`. Undoable.
    pub fn remove_region(&mut self, id: u64) {
        if let Some((t, k)) = self.find_region(id) {
            self.record_edit(&format!("Remove {}", self.tracks[t].fx[k].label));
            self.tracks[t].fx.remove(k);
        }
        if self.fx_sel == Some(id) {
            self.fx_sel = None;
        }
    }

    /// Stretches placed effect `id` over the clip(s) under it on its track.
    pub fn fill_region(&mut self, id: u64) {
        let Some((t, k)) = self.find_region(id) else { return };
        let g = self.tracks[t].fx[k].clone();
        let under: Vec<&Clip> = self.clips.iter().filter(|c| c.track == t && c.end() > g.start && c.start < g.end).collect();
        let (Some(a), Some(b)) = (under.iter().map(|c| c.start).min_by(f64::total_cmp), under.iter().map(|c| c.end()).max_by(f64::total_cmp)) else { return };
        self.record_edit(&format!("Fill the clip with {}", g.label));
        let r = &mut self.tracks[t].fx[k];
        (r.start, r.end) = (a, b);
        r.tidy();
    }

    /// Effect `fid` dropped with Alt on clip `clip`: on its whole channel. A
    /// sound effect goes into the channel's own effects (the audio channel of
    /// the clip, or those of a video clip's sound), everything on it now and
    /// later; a picture effect on every video clip of that channel.
    pub fn channel_effect(&mut self, fid: &str, clip: u64) -> Result<String, String> {
        let Some(c) = self.clip(clip).cloned() else { return Err("Drop it on a clip".into()) };
        if is_video_fx(fid) {
            let track = if c.kind == TrackKind::Video { Some(c.track) } else { self.clips.iter().find(|o| o.kind == TrackKind::Video && o.link == c.link).map(|o| o.track) };
            let Some(track) = track else { return Err("That clip has no video".into()) };
            let ids: Vec<u64> = self.clips.iter().filter(|o| o.track == track && o.kind == TrackKind::Video).map(|o| o.id).collect();
            self.record_edit(&format!("Video effect on {}: {}", self.tracks[track].name, label_of(fid)));
            for o in self.clips.iter_mut().filter(|o| ids.contains(&o.id)) {
                apply_picture(fid, o);
            }
            return Ok(format!("{} on every clip of {} ({})", label_of(fid), self.tracks[track].name, ids.len()));
        }
        let mut tracks: Vec<usize> = if c.kind == TrackKind::Audio { vec![c.track] } else { self.clips.iter().filter(|o| o.kind == TrackKind::Audio && o.link == c.link).map(|o| o.track).collect() };
        tracks.sort_unstable();
        tracks.dedup();
        if tracks.is_empty() {
            return Err("That clip has no audio".into());
        }
        let mut probe = audiofx::AudioFx::default();
        if !audiofx::apply(fid, &mut probe) {
            // (Not a plain effect, e.g. Even out loudness: on the clip as usual.)
            return self.drop_effect(fid, clip, c.start);
        }
        self.record_edit(&format!("Channel effect: {}", label_of(fid)));
        for &t in &tracks {
            audiofx::apply(fid, &mut self.tracks[t].cfx);
        }
        let names: Vec<String> = tracks.iter().map(|&t| self.tracks[t].name.clone()).collect();
        Ok(format!("{} on channel {} (all its clips; change it with its Fx button)", label_of(fid), names.join(", ")))
    }

    /// Effect `fid` dropped on clip `clip`: a transition goes on the edge
    /// nearer `t` (at a cut: the next clip's start), an audio effect on the
    /// clip (or the audio linked to a video clip).
    pub fn drop_effect(&mut self, fid: &str, clip: u64, t: f64) -> Result<String, String> {
        let Some(c) = self.clip(clip).cloned() else { return Err("Drop it on a clip".into()) };
        if let Some(name) = fid.strip_prefix("snd:") {
            // On the transition at the nearer edge (a new one, the first favourite kind, if there is none).
            if c.kind != TrackKind::Video {
                return Err("Transition sounds go on video clips' transitions".into());
            }
            let half = 0.5 / self.fps.max(1.0);
            let at_start = t - c.start < c.end() - t;
            let target = if at_start { Some(clip) } else { self.clips.iter().find(|n| n.kind == TrackKind::Video && n.track == c.track && (n.start - c.end()).abs() < half).map(|n| n.id) };
            let kind = KINDS.iter().find(|k| self.fav_fx.iter().any(|f| f == k.id)).map_or("dissolve", |k| k.id).to_string();
            let dur = self.tr_dur.min(c.dur);
            self.record_edit(&format!("Transition sound: {name}"));
            let db = self.smooth.sound_db;
            let mk = |old: &Option<Transition>| {
                let base = old.clone().unwrap_or(Transition { kind: kind.clone(), dur, ..Default::default() });
                let sound_db = if base.sound.is_none() { db } else { base.sound_db };
                Some(Transition { sound: Some(name.to_string()), sound_db, ..base })
            };
            match target {
                Some(id) => {
                    if let Some(x) = self.clips.iter_mut().find(|x| x.id == id) {
                        x.tin = mk(&x.tin);
                    }
                }
                None => {
                    if let Some(x) = self.clips.iter_mut().find(|x| x.id == clip) {
                        x.tout = mk(&x.tout);
                    }
                }
            }
            return Ok(format!("{name} on the transition"));
        }
        if is_transition(fid) {
            if c.kind != TrackKind::Video {
                return Err("Transitions go on video clips".into());
            }
            let tr = Transition { kind: fid.to_string(), dur: self.tr_dur.min(c.dur), ..Default::default() };
            let half = 0.5 / self.fps.max(1.0);
            let at_start = t - c.start < c.end() - t;
            self.record_edit(&format!("Add {}", label_of(fid)));
            let next = self.clips.iter().position(|n| n.kind == TrackKind::Video && n.track == c.track && (n.start - c.end()).abs() < half);
            if at_start {
                if let Some(x) = self.clips.iter_mut().find(|x| x.id == clip) {
                    x.tin = Some(tr);
                }
                return Ok(format!("{} at the start of {}", label_of(fid), c.label));
            }
            match next {
                Some(i) => {
                    self.clips[i].tin = Some(tr);
                    Ok(format!("{} on the cut", label_of(fid)))
                }
                None => {
                    if let Some(x) = self.clips.iter_mut().find(|x| x.id == clip) {
                        x.tout = Some(tr);
                    }
                    Ok(format!("{} at the end of {}", label_of(fid), c.label))
                }
            }
        } else {
            if is_video_fx(fid) {
                let targets: Vec<u64> = self.clips.iter().filter(|o| o.kind == TrackKind::Video && (o.id == clip || o.link == c.link || (c.hl.1 != 0 && o.hl.1 == c.hl.1))).map(|o| o.id).collect();
                if targets.is_empty() {
                    return Err("That clip has no video".into());
                }
                self.record_edit(&format!("Video effect: {}", label_of(fid)));
                for o in self.clips.iter_mut().filter(|o| targets.contains(&o.id)) {
                    apply_picture(fid, o);
                }
                return Ok(format!("{} on {} clip(s)", label_of(fid), targets.len()));
            }
            let targets: Vec<u64> = self.clips.iter().filter(|o| o.kind == TrackKind::Audio && (o.id == clip || (c.kind == TrackKind::Video && o.link == c.link) || (c.hl.1 != 0 && o.hl.1 == c.hl.1))).map(|o| o.id).collect();
            if targets.is_empty() {
                return Err("That clip has no audio".into());
            }
            self.record_edit(&format!("Audio effect: {}", label_of(fid)));
            for o in self.clips.iter_mut().filter(|o| targets.contains(&o.id)) {
                audiofx::apply(fid, &mut o.afx);
            }
            Ok(format!("{} on {} clip(s)", label_of(fid), targets.len()))
        }
    }
}

/// The selected clip's transitions / audio effects in the inspector: change
/// lengths and levels, or take them off. Returns the height used.
pub fn inspector_effects(ui: &mut Ui, ed: &mut Editor, c: &Clip, kx: i32, kw: i32, y0: i32) -> i32 {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let mut y = y0;
    let lw = (kw * 2 / 5).max(60 * s);
    let xw = rh;
    // One editable row: label, slider (0..1), value text, remove (x).
    let row = |ui: &mut Ui, y: &mut i32, key: &str, label: &str, f: &mut f32, value: String| -> (bool, bool) {
        ui.text_left(Rect::new(kx, *y, lw, rh), label, th.text_dim);
        let sr = Rect::new(kx + lw, *y, kw - lw - 56 * s - xw, rh);
        let ch = ui.slider(id(&format!("insp-fx-{key}")), sr, f);
        ui.text_right(Rect::new(sr.right(), *y, 52 * s, rh), &value, th.text);
        let rm = ui.button(id(&format!("insp-fx-x-{key}")), Rect::new(kx + kw - xw, *y + s, xw, rh - 2 * s), "x");
        *y += rh;
        (ch, rm)
    };
    let mut changed: Option<Clip> = None;
    let mut cc = c.clone();
    if c.kind == TrackKind::Video {
        for (k, which) in [("in", true), ("out", false)] {
            let tr = if which { cc.tin.clone() } else { cc.tout.clone() };
            let Some(mut tr) = tr else { continue };
            let mut f = ((tr.dur - 0.1) / 3.9) as f32;
            let label = format!("{} {}", tr.label(), if which { "(start)" } else { "(end)" });
            let (ch, rm) = row(ui, &mut y, k, &label, &mut f, format!("{:.2} s", tr.dur));
            if ch {
                tr.dur = ((0.1 + f as f64 * 3.9) * 20.0).round() / 20.0;
            }
            let mut snd_changed = false;
            if let (false, Some(name)) = (rm, tr.sound.clone()) {
                let mut f = (tr.sound_db + 24.0) / 30.0;
                let (sch, srm) = row(ui, &mut y, &format!("{k}-snd"), &format!("  Sound: {name}"), &mut f, format!("{:+.0} dB", tr.sound_db));
                if sch {
                    tr.sound_db = (f * 30.0 - 24.0).round();
                }
                if srm {
                    tr.sound = None;
                }
                snd_changed = sch || srm;
            }
            let slot = if which { &mut cc.tin } else { &mut cc.tout };
            *slot = if rm { None } else { Some(tr) };
            if ch || rm || snd_changed {
                changed = Some(cc.clone());
            }
        }
        if cc.tin.is_none() && cc.tout.is_none() {
            ui.text_left(Rect::new(kx, y, kw, rh), "No transitions (Transitions panel)", th.text_faint);
            y += rh;
        }
        // Picture settings that are on: (key, label, value, lo, hi, default, shown).
        // With keyframes, the values shown (and changed) are the ones at the playhead.
        let now = ed.program.position.clamp(cc.start, (cc.end() - 1e-6).max(cc.start));
        let half = 0.5 / ed.fps.max(1.0) * cc.speed.max(0.01);
        let v = super::compose::keyed_fx(&cc, now);
        let parts: [(&str, &str, f32, f32, f32, f32, String); 7] = [
            ("vw", "Warmth", v.warmth, -1.0, 1.0, 0.0, format!("{:+.0}%", v.warmth * 100.0)),
            ("vt", "Tint", v.tint, -1.0, 1.0, 0.0, format!("{:+.0}%", v.tint * 100.0)),
            ("vb", "Brightness", v.brightness, -1.0, 1.0, 0.0, format!("{:+.0}%", v.brightness * 100.0)),
            ("vc", "Contrast", v.contrast, 0.0, 2.0, 1.0, format!("{:.0}%", v.contrast * 100.0)),
            ("vs", "Saturation", v.saturation, 0.0, 2.0, 1.0, format!("{:.0}%", v.saturation * 100.0)),
            ("vbl", "Blur", v.blur, 0.0, 40.0, 0.0, format!("{:.0} px", v.blur)),
            ("vsh", "Sharpen", v.sharpen, 0.0, 2.0, 0.0, format!("{:.1}", v.sharpen)),
        ];
        let x = super::compose::keyed(&cc, now);
        let place: [(&str, &str, f32, f32, f32, f32, String); 9] = [
            ("ps", "Size", x.scale, 0.05, 2.0, 1.0, format!("{:.0}%", x.scale * 100.0)),
            ("pr", "Turn", x.rot, -180.0, 180.0, 0.0, format!("{:.0} deg", x.rot)),
            ("px", "Across", x.x, -1.0, 1.0, 0.0, format!("{:+.0}%", x.x * 100.0)),
            ("py", "Up / down", x.y, -1.0, 1.0, 0.0, format!("{:+.0}%", x.y * 100.0)),
            ("po", "Opacity", x.opacity, 0.0, 1.0, 1.0, format!("{:.0}%", x.opacity * 100.0)),
            ("pcl", "Crop left", x.crop[0], 0.0, 0.5, 0.0, format!("{:.0}%", x.crop[0] * 100.0)),
            ("pct", "Crop top", x.crop[1], 0.0, 0.5, 0.0, format!("{:.0}%", x.crop[1] * 100.0)),
            ("pcr", "Crop right", x.crop[2], 0.0, 0.5, 0.0, format!("{:.0}%", x.crop[2] * 100.0)),
            ("pcb", "Crop bottom", x.crop[3], 0.0, 0.5, 0.0, format!("{:.0}%", x.crop[3] * 100.0)),
        ];
        if x.anim_in > 0 || x.anim_out > 0 {
            let mut f = (x.anim_dur - 0.1) / 2.9;
            let label = format!("Animation ({}{}{})", if x.anim_in > 0 { "in" } else { "" }, if x.anim_in > 0 && x.anim_out > 0 { " + " } else { "" }, if x.anim_out > 0 { "out" } else { "" });
            let (ch, rm) = row(ui, &mut y, "pan", &label, &mut f, format!("{:.2} s", x.anim_dur));
            if ch {
                cc.xf.anim_dur = ((0.1 + f * 2.9) * 20.0).round() / 20.0;
            }
            if rm {
                cc.xf.anim_in = 0;
                cc.xf.anim_out = 0;
            }
            if ch || rm {
                changed = Some(cc.clone());
            }
        }
        // Chroma key: how much is keyed out, its edge and the spill.
        if let Some(k) = x.key {
            let rows: [(&str, &str, f32, f32, f32, String); 3] = [
                ("kt", "Key", k.tol, 0.4, 0.0, format!("{:.0}%", (0.4 - k.tol) / 0.4 * 100.0)),
                ("ks", "Key edge", k.soft, 0.01, 0.3, format!("{:.0}%", (k.soft - 0.01) / 0.29 * 100.0)),
                ("kp", "Spill", k.spill, 0.0, 1.0, format!("{:.0}%", k.spill * 100.0)),
            ];
            for (id, label, val, lo, hi, shown) in rows {
                // "Key" grows as the tolerance shrinks (more is keyed out).
                let mut f = (val - lo) / (hi - lo);
                let (ch, rm) = row(ui, &mut y, id, label, &mut f, shown);
                if rm {
                    // Removing a row takes the key off (the picture whole again).
                    cc.xf.key = None;
                    changed = Some(cc.clone());
                    break;
                }
                if ch {
                    let nv = ((lo + f * (hi - lo)) * 1000.0).round() / 1000.0;
                    if let Some(kk) = cc.xf.key.as_mut() {
                        match id {
                            "kt" => kk.tol = nv,
                            "ks" => kk.soft = nv,
                            _ => kk.spill = nv,
                        }
                    }
                    changed = Some(cc.clone());
                }
            }
        }
        // Placement: shown once anything is set (all of it, so position can be adjusted).
        let mut jump: Option<f64> = None;
        if !x.is_identity() || !cc.keys.is_empty() {
            for (k, label, val, lo, hi, def, shown) in place {
                let mut f = (val - lo) / (hi - lo);
                let (ch, rm) = row(ui, &mut y, k, label, &mut f, shown);
                let nv = if rm { def } else if ch { ((lo + f * (hi - lo)) * 100.0).round() / 100.0 } else { val };
                if !(ch || rm) {
                    continue;
                }
                let mut nx = if cc.keys.is_empty() { cc.xf } else { super::compose::keyed(&cc, now) };
                match k {
                    "ps" => nx.scale = nv.max(0.05),
                    "pr" => nx.rot = nv.round(),
                    "px" => nx.x = nv,
                    "py" => nx.y = nv,
                    "po" => nx.opacity = nv,
                    "pcl" => nx.crop[0] = nv,
                    "pct" => nx.crop[1] = nv,
                    "pcr" => nx.crop[2] = nv,
                    _ => nx.crop[3] = nv,
                }
                if cc.keys.is_empty() {
                    cc.xf = nx;
                } else {
                    // Keyed: the change is a keyframe at the playhead.
                    let fx = super::compose::keyed_fx(&cc, now);
                    super::compose::set_key(&mut cc, now, &nx, &fx, half);
                }
                changed = Some(cc.clone());
            }
        }
        // Mask: none, a rectangle or an ellipse; its place, size and soft edge.
        {
            ui.text_left(Rect::new(kx, y, lw, rh), "Mask", if cc.xf.mask.is_some() { th.text } else { th.text_dim });
            let bx = kx + lw;
            // With keyframes, the mask shown (and changed) is the one at the playhead.
            let shown_mask = super::compose::keyed(&cc, now).mask;
            let mut new_mask: Option<Option<super::compose::Mask>> = None;
            let cur = shown_mask.map(|m| if m.n >= 3 { 3 } else if m.ellipse { 2 } else { 1 }).unwrap_or(0);
            {
                let masks = ["None", "Rectangle", "Ellipse", "Path"];
                let sw = crate::ui::form::select_w(ui, masks[cur], (kw - lw).min(160 * s));
                if let Some(k) = crate::ui::form::select(ui, id("insp-mask"), Rect::new(bx, y + s, sw, rh - 2 * s), &masks, cur) {
                    if k != cur {
                        new_mask = Some(match k {
                            0 => None,
                            3 => Some(super::compose::Mask { invert: shown_mask.is_some_and(|m| m.invert), feather: shown_mask.map_or(0.05, |m| m.feather), ..super::compose::Mask::path() }),
                            _ => Some(shown_mask.map_or(super::compose::Mask::new(k == 2), |m| super::compose::Mask { ellipse: k == 2, n: 0, ..m })),
                        });
                    }
                }
            }
            y += rh;
            if let Some(m) = shown_mask {
                let mut mm = m;
                let rows: [(&str, &str, f32, f32, f32); 5] = [("mcx", "  Across", m.cx, 0.0, 1.0), ("mcy", "  Up / down", m.cy, 0.0, 1.0), ("mw", "  Width", m.w, 0.02, 1.5), ("mh", "  Height", m.h, 0.02, 1.5), ("mf", "  Soft edge", m.feather, 0.0, 0.5)];
                for (key, label, v, lo, hi) in rows {
                    let mut f = (v - lo) / (hi - lo);
                    let (ch, rm) = row(ui, &mut y, key, label, &mut f, format!("{:.0}%", v * 100.0));
                    if rm {
                        new_mask = Some(None);
                        break;
                    }
                    if ch {
                        let nv = ((lo + f * (hi - lo)) * 100.0).round() / 100.0;
                        match key {
                            "mcx" => mm.cx = nv,
                            "mcy" => mm.cy = nv,
                            "mw" => mm.w = nv,
                            "mh" => mm.h = nv,
                            _ => mm.feather = nv,
                        }
                        new_mask = Some(Some(mm));
                    }
                }
                if new_mask != Some(None) {
                    let w = super::timeline_popups::chip_w(ui, "Invert");
                    if super::timeline_popups::chip(ui, id("insp-mask-inv"), Rect::new(kx + lw, y + s, w, rh - 2 * s), "Invert", mm.invert) {
                        mm.invert = !mm.invert;
                        new_mask = Some(Some(mm));
                    }
                    if mm.n >= 3 {
                        let pw = super::timeline_popups::chip_w(ui, "+ point");
                        let pr = Rect::new(kx + lw + w + 6 * s, y + s, pw, rh - 2 * s);
                        ui.tip(pr, "Another point for the path (drag the points on the timeline preview)");
                        if mm.n < 8 && super::timeline_popups::chip(ui, id("insp-mask-pt"), pr, "+ point", false) {
                            mm.add_point();
                            new_mask = Some(Some(mm));
                        }
                    }
                    // A second shape: add it, cut it out, or keep only the overlap.
                    y += rh;
                    ui.text_left(Rect::new(kx, y, lw, rh), "  Second", if mm.second.0 != 0 { th.text } else { th.text_dim });
                    let sx = kx + lw;
                    {
                        let opts = ["None", "Add", "Cut out", "Overlap"];
                        let cur2 = mm.second.0 as usize;
                        let sw = crate::ui::form::select_w(ui, opts.get(cur2).copied().unwrap_or("None"), (kw - lw).min(160 * s));
                        if let Some(k) = crate::ui::form::select(ui, id("insp-mask2"), Rect::new(sx, y + s, sw, rh - 2 * s), &opts, cur2.min(3)) {
                            mm.second.0 = k as u8;
                            new_mask = Some(Some(mm));
                        }
                    }
                    if mm.second.0 != 0 {
                        y += rh;
                        let (_, cx2, cy2, w2, h2, _) = mm.second;
                        let rows: [(&str, &str, f32, f32, f32); 4] = [("m2x", "    Across", cx2, 0.0, 1.0), ("m2y", "    Up / down", cy2, 0.0, 1.0), ("m2w", "    Width", w2, 0.02, 1.5), ("m2h", "    Height", h2, 0.02, 1.5)];
                        for (key, label, v, lo, hi) in rows {
                            let mut f = (v - lo) / (hi - lo);
                            let (ch, rm) = row(ui, &mut y, key, label, &mut f, format!("{:.0}%", v * 100.0));
                            if rm {
                                mm.second.0 = 0;
                                new_mask = Some(Some(mm));
                                break;
                            }
                            if ch {
                                let nv = ((lo + f * (hi - lo)) * 100.0).round() / 100.0;
                                match key {
                                    "m2x" => mm.second.1 = nv,
                                    "m2y" => mm.second.2 = nv,
                                    "m2w" => mm.second.3 = nv,
                                    _ => mm.second.4 = nv,
                                }
                                new_mask = Some(Some(mm));
                            }
                        }
                        let ew = super::timeline_popups::chip_w(ui, "Round");
                        if super::timeline_popups::chip(ui, id("insp-mask2-e"), Rect::new(kx + lw, y + s, ew, rh - 2 * s), "Round", mm.second.5) {
                            mm.second.5 = !mm.second.5;
                            new_mask = Some(Some(mm));
                        }
                    }
                    y += rh;
                }
            }
            if let Some(nm) = new_mask {
                if cc.keys.is_empty() || nm.is_none() {
                    // No mask: off the clip and every key.
                    cc.xf.mask = nm;
                    if nm.is_none() {
                        for k in cc.keys.iter_mut() {
                            k.mask = None;
                        }
                    }
                } else {
                    // Keyed: the mask at the playhead becomes a keyframe.
                    let nx = super::compose::Transform { mask: nm, ..super::compose::keyed(&cc, now) };
                    let nf = super::compose::keyed_fx(&cc, now);
                    super::compose::set_key(&mut cc, now, &nx, &nf, half);
                }
                changed = Some(cc.clone());
            }
        }
        // Keyframes: set / delete one at the playhead, go to the previous / next.
        let (keys_changed, kj) = keyframe_row(ui, &mut cc, ed.program.position, now, half, (kx, kw, lw), &mut y, "A keyframe at the playhead with the placement and look as they are there; between keyframes the clip moves smoothly. Once there are keyframes, changing a value above keys it at the playhead.");
        if keys_changed {
            changed = Some(cc.clone());
        }
        jump = jump.or(kj);
        if let Some(t) = jump {
            ed.program.playing = false;
            ed.program.position = t;
        }
        for (k, label, val, lo, hi, def, shown) in parts {
            if val == def {
                continue;
            }
            let mut f = (val - lo) / (hi - lo);
            let (ch, rm) = row(ui, &mut y, k, label, &mut f, shown);
            let nv = if rm { def } else if ch { ((lo + f * (hi - lo)) * 100.0).round() / 100.0 } else { val };
            if !(ch || rm) {
                continue;
            }
            let mut nf = super::compose::keyed_fx(&cc, now);
            match k {
                "vb" => nf.brightness = nv,
                "vc" => nf.contrast = nv,
                "vs" => nf.saturation = nv,
                "vbl" => nf.blur = nv,
                "vw" => nf.warmth = nv,
                "vt" => nf.tint = nv,
                _ => nf.sharpen = nv,
            }
            if cc.keys.is_empty() {
                cc.vfx = nf;
            } else {
                // Keyed: a keyframe at the playhead with this look.
                let nx = super::compose::keyed(&cc, now);
                super::compose::set_key(&mut cc, now, &nx, &nf, half);
            }
            changed = Some(cc.clone());
        }
    } else {
        // Sound keyframes: volume and pan at the playhead (shown once there are keys).
        let now = ed.program.position.clamp(cc.start, (cc.end() - 1e-6).max(cc.start));
        let half = 0.5 / ed.fps.max(1.0) * cc.speed.max(0.01);
        if !cc.keys.is_empty() {
            let (g, p) = super::compose::keyed_sound(&cc, now);
            let mut f = (g + 40.0) / 52.0;
            let (ch, rm) = row(ui, &mut y, "kvol", "Volume (keyed)", &mut f, format!("{g:+.1} dB"));
            if ch || rm {
                let ng = if rm { 0.0 } else { ((f * 52.0 - 40.0) * 2.0).round() / 2.0 };
                super::compose::set_sound_key(&mut cc, now, ng, p, half);
                changed = Some(cc.clone());
            }
            let mut f = (p + 1.0) / 2.0;
            let shown = if p.abs() < 0.005 { "centre".to_string() } else if p < 0.0 { format!("{:.0}% L", -p * 100.0) } else { format!("{:.0}% R", p * 100.0) };
            let (ch, rm) = row(ui, &mut y, "kpan", "Pan (keyed)", &mut f, shown);
            if ch || rm {
                let np = if rm { 0.0 } else { ((f * 2.0 - 1.0) * 20.0).round() / 20.0 };
                super::compose::set_sound_key(&mut cc, now, g, np, half);
                changed = Some(cc.clone());
            }
        }
        let (keys_changed, kj) = keyframe_row(ui, &mut cc, ed.program.position, now, half, (kx, kw, lw), &mut y, "A keyframe at the playhead: then Volume and Pan show here, and between keyframes they change smoothly (a fade, a pan across). One keyframe holds its pan for the whole clip.");
        if keys_changed {
            changed = Some(cc.clone());
        }
        if let Some(t) = kj {
            ed.program.playing = false;
            ed.program.position = t;
        }
        let a = &mut cc.afx;
        let mut any = false;
        let db = |f: f32| (f * 48.0 - 24.0).round();
        if a.gain_db != 0.0 {
            any = true;
            let mut f = (a.gain_db + 24.0) / 48.0;
            let (ch, rm) = row(ui, &mut y, "gain", "Gain", &mut f, format!("{:+.0} dB", a.gain_db));
            if ch {
                a.gain_db = db(f);
            }
            if rm {
                a.gain_db = 0.0;
            }
            if ch || rm {
                changed = Some(cc.clone());
            }
        }
        let a = &mut cc.afx;
        for (k, label, v) in [("fi", "Fade in", a.fade_in), ("fo", "Fade out", a.fade_out)] {
            if v <= 0.0 {
                continue;
            }
            any = true;
            let mut f = (v / 5.0) as f32;
            let (ch, rm) = row(ui, &mut y, k, label, &mut f, format!("{v:.1} s"));
            let nv = if rm { 0.0 } else if ch { ((f as f64 * 5.0) * 10.0).round().max(1.0) / 10.0 } else { v };
            if k == "fi" {
                cc.afx.fade_in = nv;
            } else {
                cc.afx.fade_out = nv;
            }
            if ch || rm {
                changed = Some(cc.clone());
            }
        }
        // Optional parts: (key, label, value, lo, hi, unit)
        let parts: [(&str, &str, Option<f32>, f32, f32, &str); 8] = [
            ("nr", "Noise reduction", cc.afx.denoise.map(|d| d * 100.0), 0.0, 100.0, "%"),
            ("hum", "Hum removal", cc.afx.dehum, 50.0, 60.0, "Hz"),
            ("clk", "Click removal", cc.afx.declick.map(|d| d * 100.0), 0.0, 100.0, "%"),
            ("ds", "De-esser", cc.afx.deess, -50.0, -10.0, "dB"),
            ("hp", "Rumble cut", cc.afx.highpass, 20.0, 300.0, "Hz"),
            ("lp", "Hiss cut", cc.afx.lowpass, 2000.0, 18000.0, "Hz"),
            ("gate", "Noise gate", cc.afx.gate, -70.0, -20.0, "dB"),
            ("lim", "Limiter", cc.afx.limiter, -12.0, 0.0, "dB"),
        ];
        for (k, label, v, lo, hi, unit) in parts {
            let Some(v) = v else { continue };
            any = true;
            let mut f = (v - lo) / (hi - lo);
            let (ch, rm) = row(ui, &mut y, k, label, &mut f, format!("{v:.0} {unit}"));
            let nv = if rm { None } else if ch { Some((lo + f * (hi - lo)).round()) } else { Some(v) };
            match k {
                "nr" => cc.afx.denoise = nv.map(|v| v / 100.0),
                "hum" => cc.afx.dehum = nv.map(|v| if v > 55.0 { 60.0 } else { 50.0 }),
                "clk" => cc.afx.declick = nv.map(|v| v / 100.0),
                "ds" => cc.afx.deess = nv,
                "hp" => cc.afx.highpass = nv,
                "lp" => cc.afx.lowpass = nv,
                "gate" => cc.afx.gate = nv,
                _ => cc.afx.limiter = nv,
            }
            if ch || rm {
                changed = Some(cc.clone());
            }
        }
        if let Some((t, r)) = cc.afx.comp {
            any = true;
            let mut f = (t + 40.0) / 40.0;
            let (ch, rm) = row(ui, &mut y, "comp", &format!("Compressor {r:.0}:1"), &mut f, format!("{t:.0} dB"));
            cc.afx.comp = if rm { None } else if ch { Some(((f * 40.0 - 40.0).round(), r)) } else { Some((t, r)) };
            if ch || rm {
                changed = Some(cc.clone());
            }
        }
        if let Some((k, speed)) = cc.afx.space {
            any = true;
            let sp = audiofx::SPACE.get(k as usize).copied().unwrap_or(audiofx::SPACE[0]);
            // Speed from 0.05 to 20 cycles per second on a log scale (effects without one just show "on").
            let mut f = if sp.4 { ((speed.max(0.05) / 0.05).ln() / 400f32.ln()).clamp(0.0, 1.0) } else { 1.0 };
            let (ch, rm) = row(ui, &mut y, "space", sp.1, &mut f, if sp.4 { format!("{speed:.2}/s") } else { "on".to_string() });
            let nv = if sp.4 && ch { ((0.05 * 400f32.powf(f)) * 100.0).round() / 100.0 } else { speed };
            cc.afx.space = if rm { None } else { Some((k, nv)) };
            if ch || rm {
                changed = Some(cc.clone());
            }
        }
        if !any {
            ui.text_left(Rect::new(kx, y, kw, rh), "No audio effects (Effects panel)", th.text_faint);
            y += rh;
        }
    }
    if let Some(n) = changed {
        // One undo step per slider drag (recorded at the press).
        let pressed_now = ui.inp.pressed[0];
        if pressed_now || !ui.inp.down[0] {
            ed.record_edit("Change effect");
        }
        // The other selected clips of the same kind take the same effects
        // (sound effects on sound clips, colour / picture effects on video).
        let others: Vec<u64> = ed.selected.iter().copied().filter(|id| *id != n.id).collect();
        for x in ed.clips.iter_mut().filter(|x| others.contains(&x.id) && x.kind == n.kind) {
            if n.kind == TrackKind::Video {
                x.vfx = n.vfx.clone();
            } else {
                x.afx = n.afx.clone();
            }
        }
        if let Some(x) = ed.clips.iter_mut().find(|x| x.id == n.id) {
            x.tin = n.tin;
            x.tout = n.tout;
            x.afx = n.afx;
            x.vfx = n.vfx;
            x.xf = n.xf;
            x.keys = n.keys;
        }
    }
    y - y0
}

/// The keyframe buttons for clip `c` (playhead at `pos`, clamped to `now`
/// inside the clip): previous, Key here, delete, next. (changed, go to).
fn keyframe_row(ui: &mut Ui, c: &mut Clip, pos: f64, now: f64, half: f64, (kx, kw, lw): (i32, i32, i32), y: &mut i32, set_tip: &str) -> (bool, Option<f64>) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let n = c.keys.len();
    let s_now = c.src_at(now);
    let here = c.keys.iter().position(|k| (k.src - s_now).abs() <= half);
    let label = if n == 0 { "Keyframes".to_string() } else { format!("Keyframes ({n})") };
    ui.text_left(Rect::new(kx, *y, lw, rh), &label, th.text_dim);
    let mut bx = kx + lw;
    let inside = pos >= c.start && pos < c.end();
    let times: Vec<f64> = c.keys.iter().map(|k| c.t_at(k.src)).collect();
    let prev = times.iter().copied().filter(|t| *t < pos - 1e-6).fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.max(t))));
    let next = times.iter().copied().filter(|t| *t > pos + 1e-6).fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a| a.min(t))));
    let (mut changed, mut jump) = (false, None);
    for (key, label, tip, on) in [
        ("kprev", "<", "Go to the previous keyframe", prev.is_some()),
        ("kset", if here.is_some() { "Key set" } else { "Key here" }, set_tip, inside),
        ("kdel", "x", "Delete the keyframe at the playhead", here.is_some()),
        ("knext", ">", "Go to the next keyframe", next.is_some()),
    ] {
        let w = ui.measure(label) + 14 * s;
        if bx + w > kx + kw {
            break;
        }
        let br = Rect::new(bx, *y + s, w, rh - 2 * s);
        ui.tip(br, tip);
        let go = ui.button(id(&format!("insp-{key}")), br, label);
        if !on {
            ui.c.fill_round_rect(br, 3 * s, with_alpha(th.panel, 150));
        } else if go {
            match key {
                "kprev" => jump = prev,
                "knext" => jump = next,
                "kset" => {
                    let (nx, nf) = (super::compose::keyed(c, now), super::compose::keyed_fx(c, now));
                    super::compose::set_key(c, now, &nx, &nf, half);
                    changed = true;
                }
                _ => {
                    if let Some(i) = here {
                        let (nx, nf) = (super::compose::keyed(c, now), super::compose::keyed_fx(c, now));
                        c.keys.remove(i);
                        // The last one gone: the clip keeps the placement and look it had there.
                        if c.keys.is_empty() {
                            c.xf = nx;
                            c.vfx = nf;
                        }
                        changed = true;
                    }
                }
            }
        }
        bx += w + 4 * s;
    }
    *y += rh;
    (changed, jump)
}

/// The selected placed effect in the Inspector: what it is, its length and
/// fades, its speed (moving sound effects), fill the clip / remove. Returns
/// the height used (0 when none is selected).
pub fn inspector_region(ui: &mut Ui, ed: &mut Editor, r: Rect, kx: i32, kw: i32, y0: i32) -> i32 {
    use crate::app::fxregion::RegionFx;
    let Some(g) = ed.fx_sel.and_then(|g| ed.region(g)).cloned() else { return 0 };
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    let mut y = y0;
    let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
    ui.c.fill_rect(hr, th.panel_header);
    ui.text_left(hr.shrink_xy(pad, 0), &format!("Placed effect: {}", g.label), th.text);
    y += hr.h + 4 * s;
    let track = ed.find_region(g.id).map_or(String::new(), |(t, _)| ed.tracks[t].name.clone());
    ui.text_left(Rect::new(kx, y, kw, rh), &format!("On {track}, {} to {}", ed.timecode(g.start), ed.timecode(g.end)), th.text_dim);
    y += rh + 4 * s;
    let mut n = g.clone();
    let inner = Rect::new(kx, y, kw, 0);
    y = region_time_controls(ui, inner, y, &mut n) + 4 * s;
    match &mut n.fx {
        RegionFx::Audio(a) => {
            for line in a.summary() {
                ui.text_left(Rect::new(kx, y, kw, rh), &line, th.text_dim);
                y += rh;
            }
            if let Some((k, speed)) = a.space.as_mut() {
                if audiofx::SPACE.get(*k as usize).is_some_and(|e| e.4) {
                    let lw = 80 * s;
                    ui.text_left(Rect::new(kx, y, lw, rh), "Speed", th.text_dim);
                    let sr = Rect::new(kx + lw, y, kw - lw - 56 * s, rh);
                    let mut f = ((*speed - 0.05) / 19.95).clamp(0.0, 1.0).sqrt();
                    if ui.slider(id("insp-fxr-speed"), sr, &mut f) {
                        *speed = ((0.05 + f * f * 19.95) * 20.0).round() / 20.0;
                    }
                    ui.text_right(Rect::new(sr.right(), y, 56 * s, rh), &format!("{speed:.2} /s"), th.text);
                    y += rh + 3 * s;
                }
            }
        }
        RegionFx::Video(v) => {
            for line in v.summary() {
                ui.text_left(Rect::new(kx, y, kw, rh), &line, th.text_dim);
                y += rh;
            }
            ui.text_wrap(Rect::new(kx, y, kw, 2 * rh), "Its colour settings are in Effects > Colour.", th.text_faint);
            y += 2 * rh;
        }
    }
    y += 4 * s;
    let bw = ((kw - 6 * s) / 2).max(60 * s);
    if ui.button(id("insp-fxr-fill"), Rect::new(kx, y, bw, rh), "Fill the clip") {
        ed.fill_region(g.id);
        return y + rh - y0;
    }
    let (rx, ry) = if kx + 2 * bw + 6 * s <= kx + kw { (kx + bw + 6 * s, y) } else { (kx, y + rh + 4 * s) };
    if ui.button(id("insp-fxr-remove"), Rect::new(rx, ry, bw, rh), "Remove") {
        ed.remove_region(g.id);
        return ry + rh - y0;
    }
    y = ry + rh + 6 * s;
    n.tidy();
    if n != g {
        if ui.inp.pressed[0] || !ui.inp.down[0] {
            ed.record_edit(&format!("Adjust {}", g.label));
        }
        if let Some(rr) = ed.region_mut(g.id) {
            *rr = n;
        }
    }
    y - y0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::Canvas;
    use crate::ui::Input;
    use crate::ui::{theme::DARK, Metrics, UiState};

    /// The tile's picture at animation time `t`, and whether it asked to keep drawing.
    fn thumb(fid: &str, kind: TileKind, hovered: bool, t: f32) -> (Vec<u32>, bool) {
        let mut c = Canvas::new(96, 54);
        let mut st = UiState::default();
        let inp = Input::default();
        let mut ui = Ui { c: &mut c, inp: &inp, st: &mut st, th: &DARK, m: Metrics::new(1), blocked: false };
        draw_thumb(&mut ui, Rect::new(0, 0, 96, 54), &Tile { fid: fid.into(), label: String::new(), kind }, hovered, t);
        let anim = ui.st.animating;
        (c.pixels().to_vec(), anim)
    }

    /// The animation clock moves in milliseconds (seconds since 1970 in an f32
    /// only changed every ~2 minutes: hovered tiles stood still).
    #[test]
    fn animation_clock_moves() {
        let a = crate::ui::anim_time();
        std::thread::sleep(std::time::Duration::from_millis(40));
        let b = crate::ui::anim_time();
        assert!(b - a > 0.03 && b - a < 1.0, "{a} -> {b}");
        // So a hovered transition shows different moments a few frames apart.
        let (p1, p2) = ((a * 0.8).fract(), (b * 0.8).fract());
        assert!(p1 != p2);
    }

    #[test]
    fn hovered_animation_tiles_move() {
        for fid in ["p_in_left", "p_fade_in", "p_pop", "p_out_right"] {
            let (a, anim) = thumb(fid, TileKind::Position, true, 0.3);
            let (b, _) = thumb(fid, TileKind::Position, true, 0.9);
            assert!(anim, "{fid}: keeps drawing while hovered");
            assert_ne!(a, b, "{fid}: the picture moves");
        }
        let (_, anim) = thumb("p_in_left", TileKind::Position, false, 0.3);
        assert!(!anim, "not hovered: still");
        // A transition moves too; a blend shows its effect (not the plain picture).
        let (a, anim) = thumb("dissolve", TileKind::Transition, true, 0.1);
        let (b, _) = thumb("dissolve", TileKind::Transition, true, 0.6);
        assert!(anim && a != b, "transition plays");
        // Every transition that isn't a plain blend shows both pictures part-way
        // (more than one colour), not a single flat colour.
        for k in transitions::KINDS {
            if matches!(k.id, "dissolve" | "dissolve_fast" | "dip_black" | "dip_white" | "dip_brand" | "none") {
                continue;
            }
            let (px, _) = thumb(k.id, TileKind::Transition, true, 0.45 / 0.8);
            let mut cols: Vec<u32> = px.clone();
            cols.sort_unstable();
            cols.dedup();
            eprintln!("{}: {} colours", k.id, cols.len());
            assert!(cols.len() > 1, "{}: one flat colour", k.id);
        }
        assert_ne!(thumb("p_multiply", TileKind::Position, false, 0.0).0, thumb("p_normal", TileKind::Position, false, 0.0).0);
        assert_ne!(thumb("k_green", TileKind::Position, false, 0.0).0, thumb("p_normal", TileKind::Position, false, 0.0).0);
    }
}

/// The Auto transitions section (closed by default): whether cuts get
/// transitions by themselves, which kinds of cut do (each with its own sound
/// and level), the transition, sound and length used, the project's seed,
/// and buttons to add transitions to every cut or remove them all. Returns
/// where the next row goes.
#[allow(clippy::too_many_arguments)]
fn auto_section(ui: &mut Ui, ed: &mut Editor, x0: i32, mut y: i32, inner_w: i32, list_w: i32, list_x: i32, out: &mut Vec<Action>) -> i32 {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let mut open = ed.auto_tr_open;
    ui.section_help(id("fx-auto-head"), Rect::new(list_x, y, list_w, rh), "Auto transitions", &mut open, "Auto transitions", "Cuts get a transition (and sound) by themselves.");
    ed.auto_tr_open = open;
    y += rh + 2 * s;
    if !open {
        return y + 4 * s;
    }
    let before = (ed.smooth.clone(), ed.smooth_seed);
    let mut on = ed.smooth.enabled;
    let cr = Rect::new(x0, y, inner_w, rh);
    if ui.checkbox(id("fx-auto-on"), cr, "Auto transitions", &mut on) {
        ed.record_edit(if on { "Auto transitions on" } else { "Auto transitions off" });
        ed.smooth.enabled = on;
    }
    ui.tip(cr, "On: the kinds of cut ticked below get a transition (and sound) by themselves. What the preview plays is what exports.");
    y += rh + 4 * s;
    if ed.smooth.enabled {
        // The transition and sound used (favourites on top in the lists).
        let kind_label = if ed.smooth.kind == "*" { "Random favourite".to_string() } else { super::transitions::info(&ed.smooth.kind).map_or(ed.smooth.kind.clone(), |k| k.label.to_string()) };
        let snd_label = match ed.smooth.sound.as_str() {
            "" => "No sound".to_string(),
            "*" => "Random favourite sound".to_string(),
            n => n.rsplit_once('.').map_or(n, |(a, _)| a).to_string(),
        };
        let lw = 80 * s;
        for (k, label, value) in [(0u8, "Transition", kind_label), (1, "Sound", snd_label)] {
            ui.text_left(Rect::new(x0, y, lw, rh), label, th.text_dim);
            let dr = Rect::new(x0 + lw, y, inner_w - lw, rh);
            if ui.button(id_n("fx-cuts-dd", k as usize), dr, &format!("{value}  v")) {
                ed.cuts_dd = if ed.cuts_dd.is_some_and(|d| d.0 == k) { None } else { Some((k, dr.x, dr.bottom())) };
            }
            ui.tip(dr, if k == 0 { "The transition auto transitions use; a random favourite (the star) is picked per cut, the same every time" } else { "The sound with them, for the kinds of cut whose sound is on below" });
            y += rh + 2 * s;
        }
        // Length and the seed.
        let bw = rh;
        ui.text_left(Rect::new(x0, y, lw, rh), "Length", th.text_dim);
        let lx = x0 + lw;
        if ui.button(id("fx-auto-len-m"), Rect::new(lx, y + s, bw, rh - 2 * s), "-") {
            ed.record_edit("Auto transition length");
            ed.smooth.dur = ((ed.smooth.dur - 0.1) * 10.0).round().max(1.0) / 10.0;
        }
        ui.text_center(Rect::new(lx + bw, y, 54 * s, rh), &format!("{:.1} s", ed.smooth.dur), th.text);
        if ui.button(id("fx-auto-len-p"), Rect::new(lx + bw + 54 * s, y + s, bw, rh - 2 * s), "+") {
            ed.record_edit("Auto transition length");
            ed.smooth.dur = ((ed.smooth.dur + 0.1) * 10.0).round().min(40.0) / 10.0;
        }
        y += rh + 2 * s;
        ui.text_left(Rect::new(x0, y, lw, rh), "Seed", th.text_dim);
        let sr = Rect::new(x0 + lw, y, inner_w - lw - 100 * s, rh);
        ui.text_left(sr, &format!("{:08X}", (ed.smooth_seed >> 32) as u32 ^ ed.smooth_seed as u32), th.text);
        ui.tip(sr, "Random picks (which favourite, which sound) come from this: made with the project and saved with it, so they stay the same every time you open it");
        let nb = Rect::new(x0 + inner_w - 96 * s, y, 96 * s, rh);
        if ui.button(id("fx-auto-seed"), nb, "New seed") {
            ed.reseed_transitions();
            out.push(Action::Notify("A new seed: auto transitions got new random picks (Ctrl+Z puts the old ones back)".into()));
        }
        ui.tip(nb, "Not happy with the random picks? New ones for every auto transition (yours placed by hand stay)");
        y += rh + 6 * s;
        // Per kind of cut: transition on, sound on, sound level. Narrow panels
        // put each name on its own line, the switches under it.
        let (cw, lvw) = (56 * s, 2 * bw + 50 * s);
        let longest = super::transitions::AUTO_SOURCES.iter().map(|a| ui.measure(a.1)).max().unwrap_or(0) + 8 * s;
        let controls = 2 * (cw + 4 * s) + lvw;
        let stacked = longest + controls > inner_w;
        let name_w = if stacked { inner_w } else { inner_w - controls };
        let col_t = if stacked { x0 + 12 * s } else { x0 + name_w };
        let col_s = col_t + cw + 4 * s;
        let col_l = col_s + cw + 4 * s;
        if !stacked {
            ui.text_left(Rect::new(x0, y, name_w, rh), "Cut made by", th.text_faint);
        }
        ui.text_center(Rect::new(col_t, y, cw, rh), "Transition", th.text_faint);
        ui.text_center(Rect::new(col_s, y, cw, rh), "Sound", th.text_faint);
        ui.text_center(Rect::new(col_l, y, lvw, rh), "Level", th.text_faint);
        y += rh + 2 * s;
        for (i, (_, name, what, _, _, _)) in super::transitions::AUTO_SOURCES.iter().enumerate() {
            let nr = Rect::new(x0, y, name_w, rh);
            ui.text_left(nr, name, th.text);
            ui.tip(nr, what);
            if stacked {
                y += rh;
            }
            let set = ed.smooth.src[i];
            let tr_r = Rect::new(col_t, y, cw, rh);
            if super::timeline_popups::chip(ui, id_n("fx-auto-tr", i), tr_r, if set.tr { "On" } else { "Off" }, set.tr) {
                ed.record_edit("Auto transition on / off");
                ed.smooth.src[i].tr = !set.tr;
            }
            ui.tip(tr_r, "A transition on these cuts by itself");
            let sn_r = Rect::new(col_s, y, cw, rh);
            if super::timeline_popups::chip(ui, id_n("fx-auto-snd", i), sn_r, if set.snd { "On" } else { "Off" }, set.snd) {
                ed.record_edit("Auto transition sound on / off");
                ed.smooth.src[i].snd = !set.snd;
            }
            ui.tip(sn_r, "A sound with those transitions (at the level beside it)");
            let mb = Rect::new(col_l, y + s, bw, rh - 2 * s);
            let vb = Rect::new(col_l + bw, y, 50 * s, rh);
            let pb = Rect::new(col_l + bw + 50 * s, y + s, bw, rh - 2 * s);
            ui.text_center(vb, &format!("{:+.0} dB", set.db), if set.snd { th.text } else { th.text_faint });
            ui.tip(vb, "How loud this kind of cut's sound plays (subtle ones lower)");
            let (minus, plus) = (ui.button(id_n("fx-auto-dbm", i), mb, "-"), ui.button(id_n("fx-auto-dbp", i), pb, "+"));
            if minus || plus {
                ed.record_edit("Auto transition sound level");
                ed.smooth.src[i].db = (set.db + if plus { 1.0 } else { -1.0 }).clamp(-40.0, 6.0);
            }
            y += rh + if stacked { 6 * s } else { 2 * s };
        }
        if ed.smooth.sound.is_empty() && ed.smooth.src.iter().any(|a| a.tr && a.snd) {
            ui.text_left(Rect::new(x0, y, inner_w, rh), "Sound is set to No sound: pick one above to hear them", th.caution_text);
            y += rh;
        }
        y += 4 * s;
    }
    // Whole-project buttons (on or off).
    let half = (inner_w - 4 * s) / 2;
    let ab = Rect::new(x0, y, half, rh);
    if ui.button(id("fx-all-cuts"), ab, "Add to every cut") {
        out.push(Action::TransitionCuts);
    }
    ui.tip(ab, "The transition (and sound) set above on every place two clips meet that has none (only within the selected clips, if any). Ctrl+Z undoes it.");
    let rb = Rect::new(x0 + half + 4 * s, y, inner_w - half - 4 * s, rh);
    if ui.button(id("fx-remove-all-tr"), rb, "Remove all transitions") {
        let n = ed.remove_all_transitions();
        out.push(Action::Notify(if n > 0 { format!("Removed {n} transition(s). Ctrl+Z puts them back{}", if ed.smooth.enabled { " (auto transitions on flagged areas stay while Auto transitions is on)" } else { "" }) } else { "No transitions to remove".into() }));
    }
    ui.tip(rb, "Takes every transition off the clips (yours and auto ones). One undo step.");
    y += rh + 6 * s;
    if (ed.smooth.clone(), ed.smooth_seed) != before {
        out.push(Action::FxPrefsChanged);
    }
    y
}
