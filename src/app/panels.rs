// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Panel definitions and their content.

use super::editor::{timecode, Clip, Editor, Tool, TrackKind, Transport};
use super::menu::Action;
use crate::gfx::{font, rgb, with_alpha, Rect};
use crate::media::{fmt_fps, StreamKind};
use crate::platform::Cursor;
use crate::ui::{id, id_n, Icon, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelId {
    MediaLibrary,
    Effects,
    TimelinePreview,
    MediaPreview,
    Inspector,
    History,
    Tools,
    Timeline,
    AudioMeters,
    Transcript,
    Transitions,
    Titles,
    Areas,
    Tracking,
}

impl PanelId {
    pub const COUNT: usize = 14;
    pub const ALL: [PanelId; Self::COUNT] = [
        PanelId::MediaLibrary,
        PanelId::Effects,
        PanelId::TimelinePreview,
        PanelId::MediaPreview,
        PanelId::Inspector,
        PanelId::History,
        PanelId::Tools,
        PanelId::Timeline,
        PanelId::AudioMeters,
        PanelId::Transcript,
        PanelId::Transitions,
        PanelId::Titles,
        PanelId::Areas,
        PanelId::Tracking,
    ];
    pub fn index(self) -> usize {
        self as usize
    }
    pub fn title(self) -> &'static str {
        match self {
            PanelId::MediaLibrary => "Media Library",
            PanelId::Effects => "Effects",
            PanelId::TimelinePreview => "Timeline Preview",
            PanelId::MediaPreview => "Media Preview",
            PanelId::Inspector => "Inspector",
            PanelId::History => "History",
            PanelId::Tools => "Tools",
            PanelId::Timeline => "Timeline",
            PanelId::AudioMeters => "Mixer",
            PanelId::Transcript => "Transcript",
            PanelId::Transitions => "Transitions",
            PanelId::Titles => "Titles",
            PanelId::Areas => "Areas",
            PanelId::Tracking => "Subject / tracking",
        }
    }

    /// What the panel is for, in a few words (menus and tips).
    pub fn about(self) -> &'static str {
        match self {
            PanelId::MediaLibrary => "your imported files and the libraries",
            PanelId::Effects => "looks, colour and effects for clips",
            PanelId::TimelinePreview => "the edit as it plays",
            PanelId::MediaPreview => "a file before it goes on the timeline",
            PanelId::Inspector => "the selected clip's settings",
            PanelId::History => "every change, to step back to",
            PanelId::Tools => "select, razor, crop, keyframe and the rest",
            PanelId::Timeline => "the channels and clips",
            PanelId::AudioMeters => "levels and faders for each channel",
            PanelId::Transcript => "the words spoken, captions and their style",
            PanelId::Transitions => "transitions between clips",
            PanelId::Titles => "titles and the Title designer",
            PanelId::Areas => "cuts, quiet times, highlights and socials",
            PanelId::Tracking => "follow a subject: framing that tracks it",
        }
    }
}

/// The panels in groups by the work they do (View > Panels shows a dropdown
/// for each). One table, so a panel can change group in one place.
pub const PANEL_GROUPS: [(&str, &[PanelId]); 5] = [
    ("Editing", &[PanelId::Tools, PanelId::Timeline, PanelId::TimelinePreview, PanelId::MediaPreview, PanelId::Inspector, PanelId::History]),
    ("Media and looks", &[PanelId::MediaLibrary, PanelId::Effects, PanelId::Transitions, PanelId::Titles]),
    ("Captions and review", &[PanelId::Transcript, PanelId::Areas]),
    ("Tracking", &[PanelId::Tracking]),
    ("Sound", &[PanelId::AudioMeters]),
];

/// TIEPHOID_PANEL_PROF=1: time spent per panel, printed every 120 frames (profiling).
pub fn draw(ui: &mut Ui, ed: &mut Editor, p: PanelId, r: Rect, out: &mut Vec<Action>) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("TIEPHOID_PANEL_PROF").is_some()) {
        return draw_inner(ui, ed, p, r, out);
    }
    thread_local! {
        static T: std::cell::RefCell<(std::collections::BTreeMap<&'static str, f64>, u32)> = Default::default();
    }
    let t0 = std::time::Instant::now();
    draw_inner(ui, ed, p, r, out);
    let ms = t0.elapsed().as_secs_f64() * 1e3;
    T.with(|t| {
        let mut t = t.borrow_mut();
        *t.0.entry(p.title()).or_default() += ms;
        if p == PanelId::Timeline {
            t.1 += 1;
            if t.1 % 120 == 0 {
                let line: Vec<String> = t.0.iter().map(|(k, v)| format!("{k} {:.3}", v / 120.0)).collect();
                eprintln!("[panels ms/frame] {}", line.join(", "));
                t.0.clear();
            }
        }
    });
}

fn draw_inner(ui: &mut Ui, ed: &mut Editor, p: PanelId, r: Rect, out: &mut Vec<Action>) {
    // Panels laid out top to bottom scroll when their content doesn't fit
    // (the timeline, viewers, library and tools scroll their own way).
    // Effects (its tiles), Transitions and Titles have their own scrolling lists;
    // the Colour tab uses the panel's.
    let own_scroll = matches!(p, PanelId::Timeline | PanelId::TimelinePreview | PanelId::MediaPreview | PanelId::MediaLibrary | PanelId::Tools | PanelId::Transitions | PanelId::Titles) || (p == PanelId::Effects && ed.fx_tab != 1);
    // (Tests: TIEPHOID_TEST_NO_OVERFLOW proves the usability check catches unreachable content.)
    let off = cfg!(test) && std::env::var_os("TIEPHOID_TEST_NO_OVERFLOW").is_some();
    if !own_scroll && !off {
        let key = id_n("panel-overflow", p.index());
        ui.overflow(key, r, |ui, r| draw_one(ui, ed, p, r, out));
        return;
    }
    draw_one(ui, ed, p, r, out);
}

fn draw_one(ui: &mut Ui, ed: &mut Editor, p: PanelId, r: Rect, out: &mut Vec<Action>) {
    match p {
        PanelId::MediaLibrary => super::library::panel(ui, ed, r, out),
        PanelId::Effects => super::effects_panel::panel(ui, ed, r, out),
        PanelId::TimelinePreview => monitor(ui, ed, r, true),
        PanelId::MediaPreview => monitor(ui, ed, r, false),
        PanelId::Inspector => inspector(ui, ed, r),
        PanelId::History => history(ui, ed, r),
        PanelId::Tools => tools(ui, ed, r, out),
        PanelId::Timeline => timeline(ui, ed, r, out),
        PanelId::AudioMeters => meters(ui, ed, r),
        PanelId::Transcript => super::transcript::panel(ui, ed, r, out),
        PanelId::Transitions => super::effects_panel::transitions_panel(ui, ed, r, out),
        PanelId::Titles => super::titles_tab::titles_tab(ui, ed, r, out),
        PanelId::Areas => super::areas_panel::panel(ui, ed, r, out),
        PanelId::Tracking => super::tracking_panel::panel(ui, ed, r, out),
    }
}

pub fn empty_state_pub(ui: &mut Ui, r: Rect, icon: Icon, title: &str, hint: &str) {
    empty_state(ui, r, icon, title, hint)
}

fn empty_state(ui: &mut Ui, r: Rect, icon: Icon, title: &str, hint: &str) {
    let th = ui.th;
    let s = ui.s();
    let icon_sz = 28 * s;
    // The hint wraps (centred) instead of being cut short.
    let lines = crate::gfx::font::wrap(hint, (r.w - 16 * s).max(40 * s), s);
    let lh = ui.m.text_h() + 4 * s;
    let total = icon_sz + 8 * s + ui.m.text_h() + 6 * s + lines.len() as i32 * lh;
    let mut y = r.y + (r.h - total) / 2;
    if r.h > total {
        ui.icon(Rect::new(r.cx() - icon_sz / 2, y, icon_sz, icon_sz), icon, th.text_faint);
        y += icon_sz + 8 * s;
    }
    ui.text_center(Rect::new(r.x, y, r.w, ui.m.text_h()), title, th.text_dim);
    y += ui.m.text_h() + 6 * s;
    for l in &lines {
        ui.text_center(Rect::new(r.x, y, r.w, ui.m.text_h()), l, th.text_faint);
        y += lh;
    }
}

// ---------------------------------------------------------------------------
// Media Library

// ---------------------------------------------------------------------------
// Effects

// (super::effects_panel)

// ---------------------------------------------------------------------------
// Monitors (Timeline Preview = program, Media Preview = source)

/// A monitor filling `r` (full screen).
/// The full-screen player: the picture fills the screen; the controls float
/// over it and fade away while the mouse rests. Returns true while they're
/// still fading (keep drawing frames).
pub fn monitor_full(ui: &mut Ui, ed: &mut Editor, r: Rect, program: bool) -> bool {
    monitor_in(ui, ed, r, program, true);
    full_controls(ui, ed, r, program)
}

fn monitor(ui: &mut Ui, ed: &mut Editor, r: Rect, program: bool) {
    monitor_in(ui, ed, r, program, false);
}

fn monitor_in(ui: &mut Ui, ed: &mut Editor, r: Rect, program: bool, full: bool) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    let tag = if program { "pgm" } else { "src" };
    let src_media = if program { None } else { ed.selected_media.and_then(|id| ed.media_item(id)).cloned() };
    let fps = if program {
        ed.fps
    } else {
        src_media.as_ref().and_then(|m| m.info.video().map(|v| v.fps)).filter(|f| *f > 0.0).unwrap_or(ed.fps)
    };
    let dur = if program { ed.program_duration() } else { ed.source_duration };
    let (vw, vh) = match (&src_media, program) {
        (Some(m), false) => m.info.video().map(|v| (v.width as i32, v.height as i32)).unwrap_or((ed.width as i32, ed.height as i32)),
        _ => (ed.width as i32, ed.height as i32),
    };

    let ctrl_h = if full { 0 } else { ui.m.row_h + 2 * pad };
    let scrub_h = if full { 0 } else { 12 * s };
    let (ctrl, rest) = r.take_bottom(ctrl_h);
    let (scrub, view_area) = rest.take_bottom(if full { 0 } else { scrub_h + pad / 2 });

    // Nothing is drawn over the picture (outside full screen): its size and
    // frame rate, "decoding..." and notes go in a line under it, and captions
    // read as text under that.
    let (info_strip, view_area) = if full { (Rect::default(), view_area) } else { view_area.take_bottom(ui.m.text_h() + 6 * s) };
    let position = if program { ed.program.position } else { ed.source.position };
    // Captions (when shown): the lines spoken right now, small, on the
    // picture at its very bottom (drawn with the picture, below).
    let active_caps = if program && ed.cap_show && !ed.captions.is_empty() {
        super::captions::active_caption_indices(&ed.captions, position)
    } else {
        Vec::new()
    };
    ui.c.fill_rect(view_area, if full { 0xFF00_0000 } else { th.panel });
    let area = if full { view_area } else { view_area.shrink(pad) };
    if area.w > 4 && area.h > 4 {
        let (mut w, mut h) = (area.w, area.w * vh.max(1) / vw.max(1));
        if h > area.h {
            h = area.h;
            w = area.h * vw.max(1) / vh.max(1);
        }
        let frame = area.center_sized(w, h);
        if program && !full {
            ed.pgm_frame = Some((frame.x, frame.y, frame.w, frame.h));
        }
        // Double-click the picture: full screen (or back).
        // Full screen: clicks on the floating controls are theirs, not the picture's.
        let pb = if full && ed.fs_over { crate::ui::Btn::default() } else { ui.behave(id(&format!("{tag}-picture")), frame) };
        // Colour tab "Pick white": this click samples the selected clip's picture there.
        if program && ed.pick_white && pb.clicked {
            ed.pick_white = false;
            let (fx_, fy_) = ((ui.inp.mx - frame.x) as f64 / frame.w.max(1) as f64, (ui.inp.my - frame.y) as f64 / frame.h.max(1) as f64);
            let t = ed.program.position;
            let pick = ed.clips.iter().find(|c| c.kind == TrackKind::Video && ed.selected.contains(&c.id) && t >= c.start && t < c.end()).map(|c| (c.media, c.stream, c.src_at(t), c.vfx.clone()));
            if let Some((m, st, src_t, vfx)) = pick {
                let path = ed.media_item(m).map(|mi| mi.info.path.clone()).unwrap_or_default();
                if let super::video::FrameState::Ready(f) | super::video::FrameState::Pending(Some(f)) = ed.video.frame_at(m, st, &path, src_t) {
                    let im = f.rgb();
                    let (px, py) = (((fx_ * im.w as f64) as usize).min(im.w.saturating_sub(1)), ((fy_ * im.h as f64) as usize).min(im.h.saturating_sub(1)));
                    // A small patch, averaged (less noise), as the grade without its balance shows it.
                    let mut acc = [0f32; 3];
                    let mut n = 0.0;
                    for dy in 0..5usize {
                        for dx in 0..5usize {
                            let (x, y) = ((px + dx).saturating_sub(2).min(im.w - 1), (py + dy).saturating_sub(2).min(im.h - 1));
                            let p = im.px[y * im.w + x];
                            let fx0 = crate::app::videofx::VideoFx { warmth: 0.0, tint: 0.0, blur: 0.0, sharpen: 0.0, lut: String::new(), ..vfx.clone() };
                            let one = crate::media::video::Image { w: 1, h: 1, px: vec![p] };
                            let (g, _, _) = crate::app::videofx::apply_rgb(&fx0, &one, 1);
                            acc[0] += ((g[0] >> 16) & 255) as f32 / 255.0;
                            acc[1] += ((g[0] >> 8) & 255) as f32 / 255.0;
                            acc[2] += (g[0] & 255) as f32 / 255.0;
                            n += 1.0;
                        }
                    }
                    ed.picked_white = Some(crate::app::videofx::neutralise(acc[0] / n, acc[1] / n, acc[2] / n));
                }
            }
        } else if pb.clicked {
            let now = std::time::Instant::now();
            if ed.last_pic_click.is_some_and(|t| now.duration_since(t).as_millis() < 400) {
                ed.fullscreen = if ed.fullscreen.is_some() { None } else { Some(program) };
                ed.last_pic_click = None;
            } else {
                ed.last_pic_click = Some(now);
            }
        }
        if program && ed.pick_white {
            ui.st.cursor = crate::platform::Cursor::Hand;
        }
        ui.c.fill_rect(frame, if full { 0xFF00_0000 } else { th.monitor_bg });
        if !full {
            if crate::ui::FLAT {
                // A slight dark edge round the player (just outside the picture).
                let e = 3 * s;
                let edge = if th.dark { with_alpha(0, 150) } else { with_alpha(0, 40) };
                ui.c.fill_round_rect(Rect::new(frame.x - e, frame.y - e, frame.w + 2 * e, frame.h + 2 * e), 2 * e, edge);
                ui.c.fill_rect(frame, th.monitor_bg);
            } else {
                // The frame's border fade, just outside the picture (never on it).
                let lw = ui.line_w().ceil() as i32;
                ui.outline(Rect::new(frame.x - lw, frame.y - lw, frame.w + 2 * lw, frame.h + 2 * lw), 2 * s, false);
            }
        }
        ui.c.push_clip(frame);
        let lh = ui.m.text_h() + 6 * s;
        let mut lines: Vec<(String, u32)> = Vec::new();
        // Which (media, video stream, source time) is visible right now.
        let mut want: Option<(u64, usize, f64)> = None;
        // Over the picture: a dim (fade / dip) and a note.
        let mut dim: Option<(u32, u8)> = None;
        let mut note: Option<String> = None;
        // A transition at the playhead: both sides, to blend exactly when both frames are here.
        let mut mix_pair: Option<((u64, usize, f64), (u64, usize, f64), String, f32)> = None;
        // Layers to composite (bottom first): (media, stream, source time, effects, placement, black).
        let mut layers_v: Vec<(u64, usize, f64, crate::app::videofx::VideoFx, crate::app::compose::Transform, f32, usize)> = Vec::new();
        let mut adj_grades: Vec<(usize, crate::app::videofx::VideoFx)> = Vec::new();
        // Video effects of the clip(s) shown (the preview applies them on the CPU).
        let mut shown_fx = crate::app::videofx::VideoFx::default();
        let mut pair_fx = (crate::app::videofx::VideoFx::default(), crate::app::videofx::VideoFx::default());
        if program {
            use super::transitions::Shot;
            // While playing, what plays (closed flags left out, with their transitions).
            let pc;
            let grid_clips;
            let (clips, tp): (&[Clip], f64) = if let Some(g) = ed.multicam_grid() {
                // Multicam view: every angle at once, a quarter of the picture each.
                grid_clips = g;
                (&grid_clips, position)
            } else if ed.program.playing && !ed.areas.is_empty() {
                pc = ed.played_clips();
                (&pc, ed.to_play(position))
            } else {
                (&ed.clips, position)
            };
            // Placed picture effects / colour floaters, in the same time as `clips`.
            let regs: Vec<Vec<crate::app::fxregion::FxRegion>> = if ed.tracks.iter().all(|t| t.fx.is_empty()) {
                Vec::new()
            } else if ed.program.playing && !ed.areas.is_empty() {
                ed.played_regions()
            } else {
                ed.tracks.iter().map(|t| t.fx.clone()).collect()
            };
            // Adjustment layers: each grades the picture of everything below it, once
            // (composited on the CPU here, as the export does).
            let adj = if ed.grade_bypass { Vec::new() } else { crate::app::fxregion::adjustment_grades(&ed.tracks, tp) };
            adj_grades = adj.clone();
            let bypass = ed.grade_bypass;
            let grade = |c: &Clip| if bypass { crate::app::videofx::VideoFx::default() } else { crate::app::fxregion::grade_at(&crate::app::compose::keyed_fx(c, tp), regs.get(c.track).map_or(&[][..], |v| v), tp).into_owned() };
            let shot = super::transitions::shot_at(clips, |c| ed.tracks.get(c.track).is_some_and(|t| t.enabled), tp, fps);
            let ls = crate::app::compose::layers_at(clips, |c| ed.tracks.get(c.track).is_some_and(|t| t.enabled), |c| !ed.media_item(c.media).is_some_and(|m| m.info.streams.get(c.stream).is_some_and(|s| s.alpha)), tp, fps);
            if ls.len() > 1 || !adj.is_empty() || ls.first().is_some_and(|(_, xf)| !xf.is_identity()) {
                for (sh, xf) in &ls {
                    let pick = match sh {
                        Shot::None => None,
                        Shot::One(c, st) => Some((*c, *st, 0.0)),
                        Shot::Fade { clip: (c, st), black } => Some((*c, *st, *black)),
                        Shot::Mix { a, b, p, .. } => Some(if *p < 0.5 { (a.0, a.1, 0.0) } else { (b.0, b.1, 0.0) }),
                    };
                    if let Some((c, st, k)) = pick {
                        layers_v.push((c.media, c.stream, st, grade(c), *xf, k, c.track));
                    }
                }
            }
            let picked = match shot {
                Shot::None => None,
                Shot::One(c, st) => {
                    shown_fx = grade(c);
                    Some((c.media, c.stream, st, c.label.clone()))
                }
                Shot::Fade { clip: (c, st), black } => {
                    dim = Some((0, (black * 255.0) as u8));
                    shown_fx = grade(c);
                    Some((c.media, c.stream, st, c.label.clone()))
                }
                Shot::Mix { a, b, kind, p } => {
                    mix_pair = Some(((a.0.media, a.0.stream, a.1), (b.0.media, b.0.stream, b.1), kind.to_string(), p));
                    pair_fx = (grade(a.0), grade(b.0));
                    let (c, st) = if p < 0.5 { a } else { b };
                    shown_fx = grade(c);
                    // Dips are shown as they are; other kinds switch half-way here (exact on export).
                    let k = 1.0 - (p - 0.5).abs() * 2.0;
                    match kind {
                        "dip_black" => dim = Some((0, (k * 255.0) as u8)),
                        "dip_white" => dim = Some((rgb(240, 240, 240), (k * 255.0) as u8)),
                        "dip_brand" => dim = Some((rgb(0x0A, 0x12, 0x0E), (k * 255.0) as u8)),
                        _ => note = Some(format!("{} (exact on export)", super::transitions::info(kind).map_or("Transition", |k| k.label))),
                    }
                    Some((c.media, c.stream, st, c.label.clone()))
                }
            };
            match picked {
                Some((m, st_i, src_t, label)) => {
                    want = Some((m, st_i, src_t));
                    lines.push((label, th.text));
                    lines.push((format!("source {}", timecode(src_t, fps)), th.text_dim));
                }
                None if ed.clips.is_empty() => {
                    lines.push(("No clips in sequence".into(), th.text_dim));
                    lines.push(("Drag media from the library onto the timeline".into(), th.text_faint));
                }
                None => lines.push(("(gap)".into(), th.text_faint)),
            }
            if !ed.program.playing && ed.closed_end_at(position).is_some() {
                note = Some("In a closed flag: left out when playing".into());
            }
        } else {
            match &src_media {
                Some(m) => {
                    if let Some(v) = m.info.video() {
                        want = Some((m.id, v.index, position));
                    }
                    lines.push((m.info.file_name(), th.text));
                    lines.push((format!("{} audio stream(s)", m.info.audio().count()), th.text_dim));
                }
                None => {
                    lines.push(("No media loaded".into(), th.text_dim));
                    lines.push(("Select an item in the Media Library".into(), th.text_faint));
                }
            }
        }
        let mut badge = None;
        // Exact transition: both frames blended as the export draws them.
        let mut blended = false;
        // Several layers (or a placed top layer): composited on the CPU.
        if !layers_v.is_empty() {
            use super::video::FrameState;
            let dw = (frame.w as usize).clamp(2, 960);
            let dh = (dw * frame.h.max(1) as usize / frame.w.max(1) as usize).max(2);
            let mut buf = vec![0xFF00_0000u32; dw * dh];
            let mut any = false;
            let mut used: Vec<(u64, usize)> = Vec::new();
            let mut pending = adj_grades.clone();
            let grade_buf = |buf: &mut Vec<u32>, g: &crate::app::videofx::VideoFx| {
                let im = crate::media::video::Image { w: dw, h: dh, px: std::mem::take(buf) };
                let (px, _, _) = crate::app::videofx::apply_rgb(g, &im, dw);
                *buf = if px.len() == dw * dh { px } else { im.px };
            };
            for (m, st_i, src_t, vfx, xf, black, ti) in layers_v.clone() {
                // An adjustment layer between the layers below and this one: on what's drawn so far.
                while pending.first().is_some_and(|(j, _)| *j > ti) {
                    let (_, g) = pending.remove(0);
                    if any {
                        grade_buf(&mut buf, &g);
                    }
                }
                let path = ed.media_item(m).map(|mi| mi.info.path.clone()).unwrap_or_default();
                // A file already shown by a layer below: its second decoder.
                let f = if used.contains(&(m, st_i)) {
                    match ed.video.frame_second(m, st_i, &path, src_t) {
                        Some(f) => f,
                        None => continue,
                    }
                } else {
                    used.push((m, st_i));
                    match ed.video.frame_at(m, st_i, &path, src_t) {
                        FrameState::Ready(f) | FrameState::Pending(Some(f)) => f,
                        _ => continue,
                    }
                };
                // At the size it shows.
                let (lw, lh) = ((dw as f32 * xf.scale).ceil().max(2.0) as usize, (dh as f32 * xf.scale).ceil().max(2.0) as usize);
                let mut img = if vfx.is_empty() {
                    f.rgb().shrunk(lw, lh)
                } else {
                    let (px, w, h) = crate::app::videofx::apply_rgb(&vfx, f.rgb(), lw.min(960));
                    crate::media::video::Image { w, h, px }
                };
                if black > 0.0 {
                    let k = ((1.0 - black) * 256.0) as u32;
                    for p in img.px.iter_mut() {
                        let ch = |sh: u32| ((((*p >> sh) & 255) * k) >> 8) & 255;
                        *p = 0xFF00_0000 | ch(16) << 16 | ch(8) << 8 | ch(0);
                    }
                }
                crate::app::compose::composite_rgb(&mut buf, dw, dh, &img, &xf);
                any = true;
            }
            if any {
                for (_, g) in &pending {
                    grade_buf(&mut buf, g);
                }
                ui.c.blit_smooth(frame, &buf, dw, dh);
                blended = true;
                lines.clear();
                dim = None;
                mix_pair = None;
            }
        }
        if let Some(((am, ast, at), (bm, bst, bt), kind, p)) = mix_pair.clone() {
            use super::video::FrameState;
            let path_of = |ed: &Editor, m: u64| ed.media_item(m).map(|m| m.info.path.clone()).unwrap_or_default();
            let (pa, pb) = (path_of(ed, am), path_of(ed, bm));
            let usable = |st: FrameState| match st {
                FrameState::Ready(f) | FrameState::Pending(Some(f)) => Some(f),
                _ => None,
            };
            let fa = usable(ed.video.frame_at(am, ast, &pa, at));
            let fb = if (am, ast) == (bm, bst) { ed.video.frame_second(bm, bst, &pb, bt) } else { usable(ed.video.frame_at(bm, bst, &pb, bt)) };
            if let (Some(fa), Some(fb)) = (fa, fb) {
                // Blended at up to 960 pixels wide (the monitor scales it up),
                // each side with its own video effects.
                let dw = (frame.w as usize).clamp(2, 960);
                let dh = (dw * frame.h.max(1) as usize / frame.w.max(1) as usize).max(2);
                let with_fx = |im: &crate::media::video::Image, fx: &crate::app::videofx::VideoFx| -> crate::media::video::Image {
                    if fx.is_empty() {
                        return im.shrunk(dw, dh);
                    }
                    let (px, w, h) = crate::app::videofx::apply_rgb(fx, im, dw);
                    crate::media::video::Image { w, h, px }
                };
                let (ia, ib) = (with_fx(fa.rgb(), &pair_fx.0), with_fx(fb.rgb(), &pair_fx.1));
                let px = super::transitions::blend_rgb(&kind, p, &ia, &ib, dw, dh);
                ui.c.blit_smooth(frame, &px, dw, dh);
                blended = true;
                lines.clear();
                dim = None;
                note = None;
            }
        }
        if let (false, Some((mid, si, t))) = (blended, want) {
            let path = ed.media_item(mid).map(|m| m.info.path.clone()).unwrap_or_default();
            use super::video::FrameState;
            // The Source monitor has players of its own (it may show the file the Program plays).
            let got = if program { ed.video.frame_at(mid, si, &path, t) } else { ed.video.frame_at_source(mid, si, &path, t) };
            let img = match got {
                FrameState::Ready(img) => Some(img),
                FrameState::Pending(prev) => {
                    badge = Some("decoding...".to_string());
                    prev
                }
                FrameState::Failed(e) => {
                    let col = if e == super::video::OFFLINE { th.offline } else { th.text_faint };
                    lines.push((e, col));
                    None
                }
            };
            if let Some(img) = img {
                if !shown_fx.is_empty() {
                    // Video effects: drawn on the CPU so they show as they export.
                    let (px, w, h) = crate::app::videofx::apply_rgb(&shown_fx, img.rgb(), (frame.w as usize).clamp(2, 960));
                    ui.c.blit_smooth(frame, &px, w, h);
                } else if ed.gpu {
                    // GPU path: leave a transparent window; the compositor draws
                    // the YUV frame underneath with GPU conversion + scaling.
                    let vis = frame.intersect(&ui.c.clip());
                    ui.c.clear_rect(vis, 0);
                    ed.overlays.push(crate::platform::VideoOverlay { rect: frame, frame: img });
                } else {
                    let rgb = img.rgb();
                    ui.c.blit_scaled(frame, &rgb.px, rgb.w, rgb.h);
                }
                lines.clear();
                if badge.is_none() && !ed.video.exact_playback(mid, si) {
                    badge = Some("key frame preview".to_string());
                }
            }
        }
        // Titles at the playhead, over the picture.
        if program {
            let now = position;
            let on: Vec<crate::app::titles::Title> = ed.titles.iter().filter(|t| now >= t.start && now < t.end).cloned().collect();
            for t in &on {
                crate::app::titles::draw_ui(ui, frame, t, now);
            }
        }
        if let Some((col, a)) = dim {
            ui.c.fill_rect(frame, with_alpha(col, a));
        }
        // Captions on the picture: white with a fine black edge (readable on
        // light pictures too), no box, at the very bottom; the newest lowest.
        if !active_caps.is_empty() {
            let show = &active_caps[active_caps.len().saturating_sub(2)..];
            let lh = ui.m.text_h() + 2 * s;
            let mut y = frame.bottom() - 6 * s - lh * show.len() as i32;
            for &i in show {
                let line = ed.captions[i].text.replace('\n', " ");
                let rr = Rect::new(frame.x + 8 * s, y, frame.w - 16 * s, lh);
                let o = s.max(1);
                for (dx, dy) in [(-o, 0), (o, 0), (0, -o), (0, o), (-o, -o), (o, -o), (-o, o), (o, o)] {
                    ui.text_center(Rect::new(rr.x + dx, rr.y + dy, rr.w, rr.h), &line, 0xFF00_0000);
                }
                ui.text_center(rr, &line, 0xFFFF_FFFF);
                y += lh;
            }
        }
        // Messages only while there is no picture (they are cleared when one shows).
        let mut y = frame.cy() - lines.len() as i32 * lh / 2;
        for (t, c) in &lines {
            ui.text_center(Rect::new(frame.x, y, frame.w, ui.m.text_h()), t, *c);
            y += lh;
        }
        // The selected clip's path mask points (an editing tool the user is using).
        if program {
            path_mask_handles(ui, ed, frame);
        }
        // Shorts safe-zone guide (preview only; never drawn into exports).
        if program && ed.safe_zone {
            draw_safe_zone(ui, frame);
        }
        ui.c.pop_clip();
        // Non-blocking proxy busy chip on the picture (generation / quality switch).
        if program {
            if let Some(label) = ed.proxy_busy_label() {
                let tw = ui.measure(&label) + 16 * s;
                let chip = Rect::new(frame.x + 6 * s, frame.y + 6 * s, tw.min(frame.w - 12 * s), ui.m.row_h + 4 * s);
                ui.c.fill_round_rect(chip, 4 * s, with_alpha(th.dark_ink, 200));
                ui.c.stroke_rect(chip, 1, th.orange);
                ui.text_center(chip, &label, th.orange);
                ui.tip(chip, "Working in the background: the rest of the app stays usable");
                ui.st.animating = true;
            }
        }
        // Under the picture: size and frame rate on the left, a note in the
        // middle, "decoding..." / "key frame preview" on the right.
        if !full && info_strip.h > 0 {
            let ir = info_strip.shrink_xy(pad, 0);
            let info = if program && ed.preview_size > 0 && ed.video.use_proxies {
                format!("{}x{}  {} fps  ·  {}p proxy", vw, vh, fmt_fps(fps), ed.preview_size)
            } else {
                format!("{}x{}  {} fps", vw, vh, fmt_fps(fps))
            };
            ui.text_left(ir, &info, th.text_faint);
            let mut right = ir.right();
            if let Some(b) = &badge {
                let bw = ui.measure(b);
                right -= bw;
                ui.text(right, ui.m.text_y(ir), b, th.text_faint);
            }
            let angles = if program && ed.multicam_track().is_some() { ed.multicam_angles() } else { Vec::new() };
            if !angles.is_empty() {
                // The grid of angles on / off.
                let gl = "Grid";
                let gw = ui.measure(gl) + 14 * s;
                right -= gw + 6 * s;
                let gr = Rect::new(right + 6 * s, ir.y + s, gw, ir.h - 2 * s);
                ui.tip(gr, "Multicam view: every angle at once (up to four), to choose the next cut while playing");
                if super::timeline_popups::chip(ui, id("mcam-grid"), gr, gl, ed.multicam_view) {
                    ed.multicam_view = !ed.multicam_view;
                }
                // Multicam: a button per angle; the one showing at the playhead lit.
                let t = ed.program.position;
                let mt = ed.multicam_track();
                let showing = ed.clips.iter().find(|c| Some(c.track) == mt && c.start <= t && t < c.end()).map(|c| (c.media, c.stream));
                let mut x = ir.x + ui.measure(&info) + 12 * s;
                for (k, (aid, name)) in angles.iter().enumerate() {
                    let label = format!("{} {}", k + 1, name);
                    let w = (ui.measure(&label) + 14 * s).min(140 * s);
                    if x + w > right - 8 * s {
                        break;
                    }
                    let br = Rect::new(x, ir.y + s, w, ir.h - 2 * s);
                    let lit = ed.clip(*aid).is_some_and(|a| Some((a.media, a.stream)) == showing);
                    let keys = if k < super::multicam::KEYS { " (its key: Preferences > Keyboard > Multicam)" } else { "" };
                    ui.tip(br, &format!("Cut to angle {} ({name}) at the playhead, also while playing{keys}", k + 1));
                    if super::timeline_popups::chip(ui, id_n("mcam-angle", k), br, &label, lit) {
                        let t = ed.program.position;
                        ed.notice = Some(ed.multicam_cut(k, t));
                    }
                    x += w + 4 * s;
                }
            } else if let Some(n) = &note {
                let left = ir.x + ui.measure(&info) + 12 * s;
                let nr = Rect::new(left, ir.y, (right - 12 * s - left).max(0), ir.h);
                ui.text_center(nr, n, th.orange);
            }
        }
    }

    if full {
        return;
    }
    // Scrub bar: the time where the mouse is shown over it; on the Timeline
    // Preview the markers along it.
    let bar = scrub.shrink_xy(pad, 0);
    ui.tip(bar, "Drag to move through the video (the time under the mouse shows over the bar)");
    let marks: Vec<(f32, u32)> = if program && dur > 0.0 { ed.markers.iter().map(|m| ((m.t / dur) as f32, m.kind.color())).collect() } else { Vec::new() };
    let label = |u: f32| timecode(u as f64 * dur, fps);
    // In to Out as a band: the timeline's, or the Media Preview's own for its file.
    let (mi, mo) = if program { (ed.mark_in, ed.mark_out) } else if ed.src_marks_of == ed.selected_media { (ed.src_in, ed.src_out) } else { (None, None) };
    let span = (dur > 0.0 && (mi.is_some() || mo.is_some())).then(|| ((mi.unwrap_or(0.0) / dur) as f32, (mo.unwrap_or(dur) / dur) as f32));
    let look = crate::ui::ScrubLook { marks: &marks, label: (dur > 0.0).then_some(&label as &dyn Fn(f32) -> String), span, ..Default::default() };
    if !program && span.is_some() {
        ui.tip(bar, "Orange: the part between In and Out (I / O here). Comma puts it in at the timeline's playhead, full stop overwrites there");
    }
    let tr = if program { &mut ed.program } else { &mut ed.source };
    let pos = if dur > 0.0 { (tr.position / dur) as f32 } else { 0.0 };
    if let (Some(u), true) = (ui.scrubber(id(&format!("{tag}-scrub")), bar, pos, &look), dur > 0.0) {
        tr.playing = false;
        tr.position = ((u as f64 * dur).clamp(0.0, dur) * fps).round() / fps;
        if program {
            ed.scrubbing = true;
        }
    }

    // Controls row
    ui.c.fill_rect(ctrl, th.panel);
    let row = ctrl.shrink_xy(pad, pad);
    let tc = timecode(tr.position, fps);
    let tc_w = ui.text_tabular(row.x, row, &tc, th.accent_hover);
    let dtc = timecode(dur, fps);
    ui.text_right(row, &dtc, th.text_faint);

    let bs = row.h;
    let icons = [Icon::ToStart, Icon::StepBack, if tr.playing { Icon::Pause } else { Icon::Play }, Icon::StepFwd, Icon::ToEnd];
    // Outlined transport buttons; Play is wider and solid green.
    let play_w = bs * 2;
    let total_w = bs * (icons.len() as i32 - 1) + play_w + s * 4 * (icons.len() as i32 - 1);
    let mut x = row.cx() - total_w / 2;
    x = x.max(row.x + tc_w + 6 * s);
    for (i, ic) in icons.iter().enumerate() {
        let br = Rect::new(x, row.y, if i == 2 { play_w } else { bs }, bs);
        ui.tip(br, ["Go to the start (Home)", "Back one frame (Left)", "Play / pause (Space)", "Forward one frame (Right)", "Go to the end (End)"][i]);
        if transport_button(ui, id_n(tag, i), br, *ic, i == 2) {
            transport_action(tr, i, fps, dur);
        }
        x += br.w + 4 * s;
    }
    let loop_r = Rect::new(x + 6 * s, row.y, bs, bs);
    // Full screen, just left of the length.
    let fs_r = Rect::new(row.right() - ui.measure(&dtc) - bs - 8 * s, row.y, bs, bs);
    if fs_r.x > loop_r.right() + 4 * s {
        let on = ed.fullscreen.is_some();
        ui.tip(fs_r, if on { "Leave full screen (Esc)" } else { "Full screen (F11, or double-click the picture)" });
        if ui.icon_button(id(&format!("{tag}-fullscreen")), fs_r, if on { Icon::FullscreenExit } else { Icon::Fullscreen }, false) {
            ed.fullscreen = if on { None } else { Some(program) };
        }
    }
    // Preview quality (program monitor): Source, or smaller copies; the list opens
    // over the picture. While open the app blocks under it (see mod.rs) so a pick
    // never hits the scrubber / timeline; this control stays interactive.
    if program {
        let label = if ed.preview_size == 0 { "Source".to_string() } else { format!("{}p", ed.preview_size) };
        let qw = ui.measure("1440p") + 22 * s;
        let qr = Rect::new(fs_r.x - qw - 6 * s, row.y, qw, bs);
        if qr.x > loop_r.right() + 4 * s {
            let was = ui.blocked;
            // (Only under its own open list: under a dialog it stays out of reach.)
            ui.blocked &= !ed.preview_menu;
            ui.tip(qr, "Preview quality: Source plays the files; a size re-proxies every video on the timeline to that height so scrubbing stays smooth (exports always use the source)");
            if ui.button(id("pgm-quality"), qr, &format!("{label} v")) {
                ed.preview_menu = !ed.preview_menu;
            }
            if ed.preview_menu {
                let opts: Vec<usize> = std::iter::once(0).chain(super::proxy::sizes_below(ed.height as usize)).collect();
                let ih = ui.m.row_h + 4 * s;
                let list = Rect::new(qr.x, qr.y - opts.len() as i32 * ih - 4 * s, qw, opts.len() as i32 * ih + 4 * s);
                ui.popup_box_r(list, 4 * s, true);
                for (k, h) in opts.iter().enumerate() {
                    let ir = Rect::new(list.x + 2 * s, list.y + 2 * s + k as i32 * ih, list.w - 4 * s, ih);
                    let text = if *h == 0 { "Source".to_string() } else { format!("{h}p") };
                    let on = *h == ed.preview_size;
                    if on {
                        ui.c.fill_round_rect(ir, 2 * s, with_alpha(th.accent, if th.dark { 40 } else { 28 }));
                    }
                    if ui.button(id_n("pgm-q-opt", k), ir, &text) {
                        ed.notice = Some(ed.set_preview_size(*h));
                        ed.preview_menu = false;
                    }
                }
                // Outside press closes without the scrubber / timeline taking it
                // (those stay blocked while the list is open).
                if ui.inp.pressed[0] && !list.contains(ui.inp.mx, ui.inp.my) && !qr.contains(ui.inp.mx, ui.inp.my) {
                    ed.preview_menu = false;
                }
            }
            // Captions on the picture on / off, beside the quality button.
            let cr = Rect::new(qr.x - bs - 4 * s, row.y, bs, bs);
            if cr.x > loop_r.right() + 4 * s {
                let cb = ui.press(id("pgm-cc"), cr);
                let col = ui.chip_face(cr, ui.radius(), ed.cap_show, cb.hovered);
                ui.text_center(cr, "CC", col);
                ui.tip(cr, if ed.cap_show { "Hide the captions on the picture" } else { "Show the captions on the picture" });
                if cb.clicked {
                    ed.cap_show = !ed.cap_show;
                }
            }
            ui.blocked = was;
        }
    }
    let tr = if program { &mut ed.program } else { &mut ed.source };
    if loop_r.right() < row.right() - ui.measure(&dtc) - 4 * s {
        let on = tr.looping;
        ui.tip(loop_r, if program { "Loop: play round again (between In and Out when they're set)" } else { "Loop: play this media round again" });
        if ui.icon_button(id(&format!("{tag}-loop")), loop_r, Icon::Loop, on) {
            tr.looping = !tr.looping;
        }
    }
    if program && !full && ed.tool == Tool::Crop {
        // The Crop tool's cursor over the picture (its handles set their own).
        if let (Some((x, y, w, h)), Some(c)) = (ed.pgm_frame, tool_cursor(Tool::Crop)) {
            if ui.hover(Rect::new(x, y, w, h)) {
                ui.st.cursor = c;
            }
        }
        crop_overlay(ui, ed);
    }
}

/// The Crop / position tool on the program preview: the selected video clip's
/// box with corner and side handles. Drag inside: move; a corner: resize (the
/// shape kept); a side: crop that side; Alt+drag: turn. A keyframed clip
/// changes its keyframe at the playhead; one undo step per drag. The box and
/// handles may reach past the preview (drawn over the panels round it by
/// `crop_draw`), and a drag carries on wherever the mouse goes; the box always
/// keeps a part over the picture, so it can be taken hold of again.
fn crop_overlay(ui: &mut Ui, ed: &mut Editor) {
    let s = ui.s();
    let area = ui.c.clip();
    let Some((fx, fy, fw, fh)) = ed.pgm_frame else { return };
    if !ui.inp.down[0] {
        ed.crop_drag = None;
    }
    if ed.crop_drag.is_none() {
        (ed.crop_off, ed.crop_jump, ed.crop_guides) = ((0, 0), None, [None, None]);
    }
    let t = ed.program.position;
    let Some(ci) = ed.clips.iter().position(|c| c.kind == TrackKind::Video && ed.selected.contains(&c.id) && t >= c.start && t < c.end()) else { return };
    let c = ed.clips[ci].clone();
    let xf = super::compose::keyed(&c, t);
    let (sw, sh) = ed.media_item(c.media).and_then(|m| m.info.video().map(|v| (v.width as f32, v.height as f32))).unwrap_or((fw as f32, fh as f32));
    let k = (fw as f32 / sw.max(1.0)).min(fh as f32 / sh.max(1.0));
    let (bw, bh) = (sw * k * xf.scale, sh * k * xf.scale);
    let (cx, cy) = (fx as f32 + fw as f32 / 2.0 + xf.x * fw as f32, fy as f32 + fh as f32 / 2.0 + xf.y * fh as f32);
    let l = cx - bw / 2.0 + xf.crop[0] * bw;
    let tp = cy - bh / 2.0 + xf.crop[1] * bh;
    let r = cx + bw / 2.0 - xf.crop[2] * bw;
    let b = cy + bh / 2.0 - xf.crop[3] * bh;
    let bx = Rect::new(l as i32, tp as i32, (r - l).max(2.0) as i32, (b - tp).max(2.0) as i32);
    let hs = 4 * s;
    let (mxs, mys) = ((l + r) / 2.0, (tp + b) / 2.0);
    let spots: [(f32, f32); 8] = [(l, tp), (r, tp), (r, b), (l, b), (mxs, tp), (r, mys), (mxs, b), (l, mys)];
    ed.crop_hit = Some(super::editor::CropHit { spots, hs, bx, area, xf });
    let Some((part, (x0, y0), start)) = ed.crop_drag else { return };
    // Sizing and cropping go on past the screen's edge: there the pointer is
    // put back towards the middle and the jump counted in.
    if let Some((to, by, waited)) = ed.crop_jump {
        // There once the pointer is nearer where it was sent than where it
        // was (it may have moved on a little: the hand doesn't wait).
        let from = (to.0 - by.0, to.1 - by.1);
        let d2 = |p: (i32, i32)| (ui.inp.mx - p.0).pow(2) + (ui.inp.my - p.1).pow(2);
        if d2(to) < d2(from) {
            ed.crop_off = (ed.crop_off.0 - by.0, ed.crop_off.1 - by.1);
            ed.crop_jump = None;
        } else if waited > 30 {
            ed.crop_jump = None;
        } else {
            // (Until the pointer is there the box waits.)
            ed.crop_jump = Some((to, by, waited + 1));
            return;
        }
    } else if part != 0 {
        if let Some(sc) = crate::platform::screen() {
            let (mx, my) = (ui.inp.mx, ui.inp.my);
            let (cx, cy) = (sc.x + sc.w / 2, sc.y + sc.h / 2);
            let tx = if mx <= sc.x + 1 || mx >= sc.x + sc.w - 2 { cx } else { mx };
            let ty = if my <= sc.y + 1 || my >= sc.y + sc.h - 2 { cy } else { my };
            if (tx, ty) != (mx, my) {
                ed.warp = Some((tx, ty));
                ed.crop_jump = Some(((tx, ty), (tx - mx, ty - my), 0));
            }
        }
    }
    let (mx, my) = (ui.inp.mx + ed.crop_off.0, ui.inp.my + ed.crop_off.1);
    let (dx, dy) = ((mx - x0) as f32, (my - y0) as f32);
    let mut n = start;
    let alt = ui.inp.mods.alt;
    let (full_w, full_h) = (sw * k * start.scale, sh * k * start.scale);
    let frame = (fx as f32, fy as f32, fw as f32, fh as f32);
    let anchor = corner_anchor(&start, part, frame, (sw * k, sh * k));
    match part {
        0 if alt => n.rot = start.rot + dx * 0.5,
        0 => {
            n.x = start.x + dx / fw as f32;
            n.y = start.y + dy / fh as f32;
        }
        1..=4 => {
            // Resize about the anchor (the centre, or the opposite corner's
            // edges where they sit on a snap line), by how far the mouse went
            // along the line from it to where the corner was taken: past the
            // anchor it stays smallest rather than growing again.
            let (scx, scy) = (fx as f32 + fw as f32 / 2.0 + start.x * fw as f32, fy as f32 + fh as f32 / 2.0 + start.y * fh as f32);
            let (ax, ay) = anchor;
            let (ux, uy) = (x0 as f32 - ax, y0 as f32 - ay);
            let d0 = (ux * ux + uy * uy).sqrt().max(1.0);
            let d1 = ((mx as f32 - ax) * ux + (my as f32 - ay) * uy) / d0;
            n.scale = (start.scale * d1 / d0).clamp(0.05, 8.0);
            let kk = n.scale / start.scale.max(1e-6);
            n.x = start.x + (ax - scx) * (1.0 - kk) / fw.max(1) as f32;
            n.y = start.y + (ay - scy) * (1.0 - kk) / fh.max(1) as f32;
        }
        _ => {
            let side = (part - 5) as usize; // 0 top, 1 right, 2 bottom, 3 left
            let (ci_, delta) = match side {
                0 => (1, dy / full_h.max(1.0)),
                1 => (2, -dx / full_w.max(1.0)),
                2 => (3, -dy / full_h.max(1.0)),
                _ => (0, dx / full_w.max(1.0)),
            };
            n.crop[ci_] = (start.crop[ci_] + delta).clamp(0.0, 0.45);
        }
    }
    // Snapping to the picture's edges and middle (Shift: free).
    ed.crop_guides = [None, None];
    if !ui.inp.mods.shift && !(part == 0 && alt) {
        let (snapped, guides) = snap_box(n, part, frame, (sw * k, sh * k), 8.0 * s as f32, anchor);
        n = snapped;
        ed.crop_guides = guides;
    }
    // Never out of reach: a tenth of the box (or of the picture, if smaller)
    // stays over the picture.
    let (wf, hf) = (sw * k * n.scale / fw.max(1) as f32, sh * k * n.scale / fh.max(1) as f32);
    let (lx, ly) = (0.5 + wf / 2.0 - 0.1 * wf.min(1.0), 0.5 + hf / 2.0 - 0.1 * hf.min(1.0));
    n.x = n.x.clamp(-lx, lx);
    n.y = n.y.clamp(-ly, ly);
    if n != xf {
        let half = 0.5 / ed.fps.max(1.0);
        let cl = &mut ed.clips[ci];
        if cl.keys.is_empty() {
            cl.xf = n;
        } else {
            let f = super::compose::keyed_fx(cl, t);
            super::compose::set_key(cl, t, &n, &f, half);
        }
    }
}

/// The nearest of (where it is, where it would snap to) closer than `tol`:
/// (the move that snaps it, the line it snaps to).
fn nearest(pairs: &[(f32, f32)], tol: f32) -> Option<(f32, f32)> {
    pairs.iter().map(|(v, t)| (t - v, *t)).filter(|(d, _)| d.abs() < tol).min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
}

/// The cropped box's edges (left, top, right, bottom) and centre on screen.
fn box_edges(n: &super::compose::Transform, frame: (f32, f32, f32, f32), full: (f32, f32)) -> ([f32; 4], (f32, f32)) {
    let (fx, fy, fw, fh) = frame;
    let (bw, bh) = (full.0 * n.scale, full.1 * n.scale);
    let (cx, cy) = (fx + fw / 2.0 + n.x * fw, fy + fh / 2.0 + n.y * fh);
    ([cx - bw / 2.0 + n.crop[0] * bw, cy - bh / 2.0 + n.crop[1] * bh, cx + bw / 2.0 - n.crop[2] * bw, cy + bh / 2.0 - n.crop[3] * bh], (cx, cy))
}

/// What a corner (`part` 1-4: top left, top right, bottom right, bottom left)
/// sizes about: on each axis the opposite corner's edge when it sits on one of
/// the picture's snap lines (edges, middle), so a box snapped there stays put;
/// otherwise the box's centre.
fn corner_anchor(n: &super::compose::Transform, part: u8, frame: (f32, f32, f32, f32), full: (f32, f32)) -> (f32, f32) {
    let (fx, fy, fw, fh) = frame;
    let (e, (cx, cy)) = box_edges(n, frame, full);
    let (ox, oy) = match part {
        1 => (2, 3),
        2 => (0, 3),
        3 => (0, 1),
        4 => (2, 1),
        _ => return (cx, cy),
    };
    let on = |v: f32, lines: [f32; 3]| lines.iter().any(|t| (t - v).abs() < 1.5);
    let ax = if on(e[ox], [fx, fx + fw / 2.0, fx + fw]) { e[ox] } else { cx };
    let ay = if on(e[oy], [fy, fy + fh / 2.0, fy + fh]) { e[oy] } else { cy };
    (ax, ay)
}

/// The Crop tool's box snapped to the picture's edges and middle lines (no
/// margin), for the part dragged (0 move, 1-4 corners, 5-8 sides: top,
/// right, bottom, left); the lines it snapped to (screen x, y). `frame` is
/// the picture on screen, `full` the clip's whole size there at scale 1,
/// `anchor` what a corner sizes about (see `corner_anchor`).
fn snap_box(mut n: super::compose::Transform, part: u8, frame: (f32, f32, f32, f32), full: (f32, f32), tol: f32, anchor: (f32, f32)) -> (super::compose::Transform, [Option<i32>; 2]) {
    let (fx, fy, fw, fh) = frame;
    let xs = [fx, fx + fw / 2.0, fx + fw];
    let ys = [fy, fy + fh / 2.0, fy + fh];
    let mut guides = [None, None];
    // The box's centre, whole size, and cropped edges (left, top, right, bottom).
    let at = |n: &super::compose::Transform| {
        let (bw, bh) = (full.0 * n.scale, full.1 * n.scale);
        let (cx, cy) = (fx + fw / 2.0 + n.x * fw, fy + fh / 2.0 + n.y * fh);
        ((cx, cy), (bw, bh), [cx - bw / 2.0 + n.crop[0] * bw, cy - bh / 2.0 + n.crop[1] * bh, cx + bw / 2.0 - n.crop[2] * bw, cy + bh / 2.0 - n.crop[3] * bh])
    };
    let ((cx, cy), (bw, bh), e) = at(&n);
    match part {
        0 => {
            let mid = ((e[0] + e[2]) / 2.0, (e[1] + e[3]) / 2.0);
            let px: Vec<(f32, f32)> = [e[0], mid.0, e[2]].iter().flat_map(|v| xs.iter().map(move |t| (*v, *t))).collect();
            let py: Vec<(f32, f32)> = [e[1], mid.1, e[3]].iter().flat_map(|v| ys.iter().map(move |t| (*v, *t))).collect();
            if let Some((d, g)) = nearest(&px, tol) {
                n.x += d / fw.max(1.0);
                guides[0] = Some(g.round() as i32);
            }
            if let Some((d, g)) = nearest(&py, tol) {
                n.y += d / fh.max(1.0);
                guides[1] = Some(g.round() as i32);
            }
        }
        1..=4 => {
            // An edge meets a line at the size that puts it there, sized about
            // the anchor (whose own edges stay where they are).
            let (ax, ay) = anchor;
            let mut best: Option<(f32, f32, usize, f32)> = None;
            for (side, edge) in e.iter().enumerate() {
                let (lines, a) = if side % 2 == 0 { (&xs, ax) } else { (&ys, ay) };
                if (edge - a).abs() < 1.0 {
                    continue;
                }
                for t in lines.iter() {
                    let d = (t - edge).abs();
                    let m = (t - a) / (edge - a);
                    if d < tol && m > 0.0 && (0.05..=8.0).contains(&(n.scale * m)) && best.is_none_or(|b| d < b.0) {
                        best = Some((d, m, side, *t));
                    }
                }
            }
            if let Some((_, m, side, t)) = best {
                n.scale *= m;
                n.x = (ax + (cx - ax) * m - fx - fw / 2.0) / fw.max(1.0);
                n.y = (ay + (cy - ay) * m - fy - fh / 2.0) / fh.max(1.0);
                guides[side % 2] = Some(t.round() as i32);
            }
        }
        _ => {
            // A side: top, right, bottom, left.
            let side = (part - 5) as usize;
            let (ci, lines) = match side {
                0 => (1, &ys),
                1 => (2, &xs),
                2 => (3, &ys),
                _ => (0, &xs),
            };
            let pairs: Vec<(f32, f32)> = lines.iter().map(|t| (e[ci], *t)).collect();
            if let Some((_, t)) = nearest(&pairs, tol) {
                let c = match ci {
                    0 => (t - (cx - bw / 2.0)) / bw.max(1.0),
                    1 => (t - (cy - bh / 2.0)) / bh.max(1.0),
                    2 => ((cx + bw / 2.0) - t) / bw.max(1.0),
                    _ => ((cy + bh / 2.0) - t) / bh.max(1.0),
                };
                if (0.0..=0.45).contains(&c) {
                    n.crop[ci] = c;
                    guides[ci % 2] = Some(t.round() as i32);
                }
            }
        }
    }
    (n, guides)
}

/// A press on the Crop tool's box or a handle (as drawn last frame; a handle may
/// be past the preview) starts its drag before any panel sees the press.
pub(crate) fn crop_claim(ui: &mut Ui, ed: &mut Editor) {
    if ed.tool != Tool::Crop || !ui.inp.pressed[0] || ui.st.active != 0 || ui.blocked || ui.under_cover() || ed.crop_drag.is_some() {
        return;
    }
    let Some(h) = ed.crop_hit else { return };
    if let Some(p) = h.part_at(ui.inp.mx, ui.inp.my, ui.s()) {
        ui.st.active = id("crop-drag");
        ed.record_edit(if p >= 5 { "Crop" } else { "Move / size" });
        ed.crop_drag = Some((p, (ui.inp.mx, ui.inp.my), h.xf));
        (ed.crop_off, ed.crop_jump) = ((0, 0), None);
    }
}

/// The Crop tool's box and handles, over every panel (they may reach past the
/// preview), with the cursor and tip for the part under the mouse.
pub(crate) fn crop_draw(ui: &mut Ui, ed: &Editor) {
    let Some(h) = ed.crop_hit else { return };
    let th = ui.th;
    let s = ui.s();
    let (cur, stack) = ui.c.take_clips();
    // The lines it snapped to, across the picture.
    if let (Some((fx, fy, fw, fh)), true) = (ed.pgm_frame, ed.crop_drag.is_some()) {
        if let Some(x) = ed.crop_guides[0] {
            ui.c.fill_rect(Rect::new(x - s / 2, fy, s.max(1), fh), th.accent);
        }
        if let Some(y) = ed.crop_guides[1] {
            ui.c.fill_rect(Rect::new(fx, y - s / 2, fw, s.max(1)), th.accent);
        }
    }
    ui.c.stroke_rect(h.bx, s.max(1), th.keyframe);
    for (i, (hx, hy)) in h.spots.iter().enumerate() {
        let hr = Rect::new(*hx as i32 - h.hs, *hy as i32 - h.hs, 2 * h.hs, 2 * h.hs);
        ui.c.fill_rect(hr, if i < 4 { th.keyframe } else { th.clip_ink });
        ui.c.stroke_rect(hr, 1, with_alpha(0, 160));
    }
    ui.c.restore_clips(cur, stack);
    let part = match ed.crop_drag {
        Some((p, _, _)) => Some(p),
        None if !ui.blocked && !ui.under_cover() && (ui.st.active == 0) => h.part_at(ui.inp.mx, ui.inp.my, s),
        None => None,
    };
    if let Some(p) = part {
        ui.st.cursor = match p {
            6 | 8 => Cursor::ResizeH,
            5 | 7 => Cursor::ResizeV,
            _ => Cursor::Move,
        };
        if ed.crop_drag.is_none() {
            ui.tip(h.bx.intersect(&h.area), "Crop tool: drag inside to move, a corner to resize, a side to crop; Alt+drag turns it\nIt snaps to the picture's edges and middle (Shift: free). The handles work past the preview too");
        }
    }
}

/// A transport button: outlined (the fade, turned round when hot); `primary`
/// (Play): solid green with a dark icon.
fn transport_button(ui: &mut Ui, wid: u64, r: Rect, icon: Icon, primary: bool) -> bool {
    let th = ui.th;
    let s = ui.s();
    let b = ui.behave(wid, r);
    let rad = ui.radius();
    let col = if primary {
        ui.c.fill_round_rect(r, rad, if b.held { crate::gfx::mix(th.accent, th.on_accent, 60) } else if b.hovered { th.accent_hover } else { th.accent });
        th.on_accent
    } else {
        ui.button_face(r, rad, &b, true);
        if b.hovered { th.text } else { th.text_dim }
    };
    let side = r.h.min(r.w);
    ui.icon(r.center_sized(side, side).shrink(s), icon, col);
    b.clicked
}

/// The full-screen player's controls over the picture: a scrubber 15% up from
/// the bottom (watched / total on the left, time left on the right), above it
/// 10 s back, frame back, play / pause, frame forward, 10 s forward; loop and
/// full screen in the bottom-right corner. The pointer hides after 2 s still
/// and the controls fade after 3 s; any movement brings them back. A frame
/// step held over 0.5 s plays that way at 60 frames a second, and after 5 s
/// speeds up to 240.
fn full_controls(ui: &mut Ui, ed: &mut Editor, r: Rect, program: bool) -> bool {
    let s = ui.s();
    let now = std::time::Instant::now();
    let fps = if program { ed.fps } else { ed.selected_media.and_then(|id| ed.media_item(id)).and_then(|m| m.info.video().map(|v| v.fps)).filter(|f| *f > 0.0).unwrap_or(ed.fps) };
    let dur = if program { ed.program_duration() } else { ed.source_duration };
    let mouse = (ui.inp.mx, ui.inp.my);
    if mouse != ed.fs_mouse || ui.inp.down.iter().any(|d| *d) || ed.fs_moved.is_none() {
        ed.fs_mouse = mouse;
        ed.fs_moved = Some(now);
    }
    let idle = ed.fs_moved.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
    if idle >= 2.0 {
        ui.st.cursor = crate::platform::Cursor::Hidden;
    }
    // Fully shown for 3 s, then fading out over half a second.
    let alpha = (1.0 - (idle - 3.0) / 0.5).clamp(0.0, 1.0);
    // A frame step held: playing that way, faster after 5 s.
    if let Some((dir, since)) = ed.fs_hold {
        let held = now.duration_since(since).as_secs_f64();
        if !ui.inp.down[0] {
            ed.fs_hold = None;
        } else if held > 0.5 {
            let rate = if held < 5.0 { 60.0 } else { (60.0 + (held - 5.0) / 3.0 * 180.0).min(240.0) };
            let tr = if program { &mut ed.program } else { &mut ed.source };
            tr.playing = false;
            // Frames a second shown, as video time per drawn frame (about 60 drawn a second).
            tr.position = (tr.position + dir * rate / 60.0 / fps.max(1.0)).clamp(0.0, dur.max(0.0));
        }
    }
    if alpha <= 0.0 {
        ed.fs_over = false;
        return false;
    }
    let mut over = false;
    let mut hit = |r: Rect, ui: &Ui| over |= r.contains(ui.inp.mx, ui.inp.my);
    let a = |c: u32, k: f32| (c & 0x00FF_FFFF) | (((((c >> 24) & 255) as f32) * k * alpha) as u32) << 24;
    let white = 0xFFFF_FFFFu32;
    // Scrubber.
    let bar_w = (r.w * 4 / 5).max(100 * s);
    let bar = Rect::new(r.cx() - bar_w / 2, r.bottom() - r.h * 9 / 100, bar_w, 4 * s);
    let grab = Rect::new(bar.x - 8 * s, bar.y - 10 * s, bar.w + 16 * s, bar.h + 20 * s);
    hit(grab, ui);
    // The same scrubber as the previews', see-through over the picture.
    let marks: Vec<(f32, u32)> = if program && dur > 0.0 { ed.markers.iter().map(|m| ((m.t / dur) as f32, m.kind.color())).collect() } else { Vec::new() };
    let label = |u: f32| timecode(u as f64 * dur, fps);
    let look = crate::ui::ScrubLook { marks: &marks, label: (dur > 0.0).then_some(&label as &dyn Fn(f32) -> String), alpha, over_picture: true, span: None };
    let tr = if program { &mut ed.program } else { &mut ed.source };
    let pos = if dur > 0.0 { (tr.position / dur) as f32 } else { 0.0 };
    let r_bar = Rect::new(bar.x, grab.y, bar.w, grab.h);
    if let (Some(u), true) = (ui.scrubber(id("fs-scrub"), r_bar, pos, &look), dur > 0.0) {
        tr.playing = false;
        tr.position = ((u as f64 * dur).clamp(0.0, dur) * fps).round() / fps;
        if program {
            ed.scrubbing = true;
        }
    }
    let tr = if program { &mut ed.program } else { &mut ed.source };
    let mins = |t: f64| {
        let t = t.max(0.0) as u64;
        if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
    };
    let th_ = ui.m.text_h();
    let watched = format!("{} / {}", mins(tr.position), mins(dur));
    let left = format!("-{}", mins(dur - tr.position));
    // The times under the bar, each on a dark backing so they read over any picture.
    let ty = bar.bottom() + 10 * s;
    let (ww, lw) = (ui.measure(&watched) + 14 * s, ui.measure(&left) + 14 * s);
    let (wr, lr) = (Rect::new(bar.x, ty, ww, th_ + 8 * s), Rect::new(bar.right() - lw, ty, lw, th_ + 8 * s));
    ui.c.fill_round_rect(wr, wr.h / 2, a(0xAA00_0000, 1.0));
    ui.c.fill_round_rect(lr, lr.h / 2, a(0xAA00_0000, 1.0));
    ui.text_center(wr, &watched, a(white, 1.0));
    ui.text_center(lr, &left, a(white, 1.0));
    // Buttons above the scrubber, centred: round, see-through.
    let (bs, ps) = (44 * s, 56 * s);
    let gap = 14 * s;
    let total = 4 * bs + ps + 4 * gap;
    let cy = bar.y - 26 * s - ps / 2;
    let mut x = r.cx() - total / 2;
    let mut clicked = None;
    for k in 0..5 {
        let size = if k == 2 { ps } else { bs };
        let br = Rect::new(x, cy - size / 2, size, size);
        hit(br, ui);
        let bb = ui.behave(id_n("fs-btn", k), br);
        // Play: solid green with a dark mark; the others see-through with the
        // border fade around them (turned round on hover), as they fade out.
        let shown = a(0xFFFF_FFFF, 1.0) >> 24;
        let ink = if k == 2 {
            ui.c.circle(br.cx() as f32, br.cy() as f32, size as f32 / 2.0, 0.0, a(if bb.hovered { ui.th.accent_hover } else { ui.th.accent }, 1.0));
            a(ui.th.on_accent, 1.0)
        } else {
            ui.c.circle(br.cx() as f32, br.cy() as f32, size as f32 / 2.0, 0.0, a(if bb.hovered { 0xDD38_3840 } else { 0xAA10_1014 }, 1.0));
            let (l, rt) = if bb.hovered { (ui.th.orange, ui.th.accent) } else { (ui.th.accent, ui.th.orange) };
            if !crate::ui::FLAT {
                ui.c.outline_fade(br, size as f32 / 2.0, ui.line_w(), l, rt, shown);
            }
            a(white, 1.0)
        };
        let inner = br.shrink(size / 4);
        match k {
            0 | 4 => ui.text_center(br, if k == 0 { "-10" } else { "+10" }, ink),
            1 => ui.icon(inner, Icon::StepBack, ink),
            2 => ui.icon(inner, if tr.playing { Icon::Pause } else { Icon::Play }, ink),
            _ => ui.icon(inner, Icon::StepFwd, ink),
        }
        if (k == 1 || k == 3) && bb.held && ui.inp.pressed[0] {
            // One step now; held, it plays on (above).
            let dir = if k == 1 { -1.0 } else { 1.0 };
            Editor::step(tr, dir, fps, dur);
            ed.fs_hold = Some((dir, now));
        } else if bb.clicked {
            clicked = Some(k);
        }
        x += size + gap;
    }
    let tr = if program { &mut ed.program } else { &mut ed.source };
    match clicked {
        Some(0) => tr.position = (tr.position - 10.0).max(0.0),
        Some(2) => Editor::toggle_play(tr, dur),
        Some(4) => tr.position = (tr.position + 10.0).min(dur.max(0.0)),
        _ => {}
    }
    // Bottom-right corner: loop, then full screen.
    let cs = 40 * s;
    let m = 24 * s;
    let fs_r = Rect::new(r.right() - m - cs, r.bottom() - m - cs, cs, cs);
    let lp_r = Rect::new(fs_r.x - cs - 10 * s, fs_r.y, cs, cs);
    for (k, rr) in [(0, lp_r), (1, fs_r)] {
        hit(rr, ui);
        let bb = ui.behave(id_n("fs-corner", k), rr);
        let on = k == 0 && tr.looping;
        let shown = a(0xFFFF_FFFF, 1.0) >> 24;
        ui.c.circle(rr.cx() as f32, rr.cy() as f32, cs as f32 / 2.0, 0.0, a(if on { ui.th.accent } else if bb.hovered { 0xDD38_3840 } else { 0xAA10_1014 }, 1.0));
        if !on && !crate::ui::FLAT {
            let (l, rt) = if bb.hovered { (ui.th.orange, ui.th.accent) } else { (ui.th.accent, ui.th.orange) };
            ui.c.outline_fade(rr, cs as f32 / 2.0, ui.line_w(), l, rt, shown);
        }
        ui.icon(rr.shrink(cs / 4), if k == 0 { Icon::Loop } else { Icon::FullscreenExit }, a(if on { ui.th.on_accent } else { white }, 1.0));
        if bb.clicked {
            if k == 0 {
                tr.looping = !tr.looping;
            } else {
                ed.fullscreen = None;
            }
        }
    }
    ed.fs_over = over;
    idle < 3.6
}

fn transport_action(tr: &mut Transport, i: usize, fps: f64, dur: f64) {
    match i {
        0 => {
            tr.playing = false;
            tr.position = 0.0;
        }
        1 => Editor::step(tr, -1.0, fps, dur),
        2 => Editor::toggle_play(tr, dur),
        3 => Editor::step(tr, 1.0, fps, dur),
        _ => {
            tr.playing = false;
            tr.position = dur;
        }
    }
}


// Timeline drawing lives in `timeline_draw` (C2).
pub(crate) use super::timeline_draw::{playhead, scroll_bar, time_ruler, zoom_corner, zoom_zone, Zoom};
use super::timeline_draw::{area_inspector, speed_zone_rows, timeline};


// ---------------------------------------------------------------------------
// Inspector

fn kv(ui: &mut Ui, r: Rect, k: &str, v: &str) {
    let th = ui.th;
    let half = (r.w * 2 / 5).min(110 * ui.s());
    ui.text_left(Rect::new(r.x, r.y, half - 4 * ui.s(), r.h), k, th.text_dim);
    ui.text_left(Rect::new(r.x + half, r.y, r.w - half, r.h), v, th.text);
}

fn inspector(ui: &mut Ui, ed: &mut Editor, r: Rect) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let pad = ui.m.pad;
    let mut y = r.y;
    let kx = r.x + 2 * pad;
    let kw = r.w - 4 * pad;

    // --- A selected placed effect (sound effect, picture effect, colour floater)
    let used = super::effects_panel::inspector_region(ui, ed, r, kx, kw, y);
    if used > 0 {
        return;
    }

    // --- A selected area (Alt+click its banner)
    if let Some(ai) = ed.selected_area() {
        y = area_inspector(ui, ed, ai, r, kx, kw, y);
        if ed.selected.is_empty() {
            return;
        }
    } else {
        ed.area_sel = None;
    }

    // --- A selected transition
    if let Some((cid, at_start)) = ed.tr_sel {
        let t = ed.clip(cid).and_then(|c| if at_start { c.tin.clone() } else { c.tout.clone() });
        match t {
            None => ed.tr_sel = None,
            Some(t) => {
                let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
                ui.c.fill_rect(hr, th.panel_header);
                ui.text_left(hr.shrink_xy(pad, 0), &format!("Transition: {}", t.label()), th.text);
                y += hr.h + 4 * s;
                let row = |ui: &mut Ui, y: i32, label: &str| ui.text_left(Rect::new(kx, y, 90 * s, rh), label, th.text_dim);
                // Kind and sound: the full lists (favourites on top).
                row(ui, y, "Kind");
                if ui.button(id("insp-tr-kind"), Rect::new(kx + 90 * s, y, kw - 90 * s, rh), &format!("{}  v", t.label())) {
                    ed.tr_menu = Some((kx + 90 * s, y + rh, cid, at_start));
                    ed.tr_sub = Some(0);
                }
                y += rh + 4 * s;
                row(ui, y, "Length");
                let sr = Rect::new(kx + 90 * s, y, kw - 150 * s, rh);
                let mut f = ((t.dur - 0.1) / 3.9) as f32;
                if ui.slider(id("insp-tr-len"), sr, &mut f) {
                    if ui.inp.pressed[0] {
                        ed.record_edit("Transition length");
                    }
                    let nd = ((0.1 + f as f64 * 3.9) * 20.0).round() / 20.0;
                    if let Some(c) = ed.clips.iter_mut().find(|c| c.id == cid) {
                        if let Some(tt) = if at_start { c.tin.as_mut() } else { c.tout.as_mut() } {
                            tt.dur = nd;
                        }
                    }
                }
                ui.text_right(Rect::new(sr.right(), y, 56 * s, rh), &format!("{:.2} s", t.dur), th.text);
                y += rh + 4 * s;
                // Where it sits on the cut (only between two clips).
                let half = 0.5 / ed.fps.max(1.0);
                let joined = at_start && ed.clip(cid).is_some_and(|c| ed.clips.iter().any(|p| p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half));
                if joined {
                    row(ui, y, "On the cut");
                    let aligns: [(i8, &str, &str); 3] = [
                        (-1, "Before", "Ends on the cut (the first clip's end mixes into the next clip's first frame)"),
                        (0, "Centred", "Half before the cut, half after"),
                        (1, "After", "Starts on the cut (the first clip's last frame mixes into the next clip)"),
                    ];
                    let labels: Vec<&str> = aligns.iter().map(|(_, l, _)| *l).collect();
                    let tips: Vec<&str> = aligns.iter().map(|(_, _, t)| *t).collect();
                    let cur = aligns.iter().position(|(a, ..)| t.align == *a).unwrap_or(1);
                    let sw = crate::ui::form::select_w(ui, labels[cur], (kw - 90 * s).min(140 * s));
                    if let Some(i) = crate::ui::form::select_tips(ui, id("insp-tr-align"), Rect::new(kx + 90 * s, y, sw, rh), &labels, &tips, cur, &[]) {
                        let a = aligns[i].0;
                        if t.align != a {
                            ed.record_edit("Transition placement");
                            if let Some(c) = ed.clips.iter_mut().find(|c| c.id == cid) {
                                if let Some(tt) = c.tin.as_mut() {
                                    tt.align = a;
                                }
                            }
                        }
                    }
                    y += rh + 4 * s;
                }
                row(ui, y, "Sound");
                let snd = t.sound.as_deref().map(|n| n.rsplit_once('.').map_or(n, |(a, _)| a).to_string()).unwrap_or_else(|| "None".into());
                if ui.button(id("insp-tr-snd"), Rect::new(kx + 90 * s, y, kw - 90 * s, rh), &format!("{snd}  v")) {
                    ed.tr_menu = Some((kx + 90 * s, y + rh, cid, at_start));
                    ed.tr_sub = Some(1);
                }
                y += rh + 4 * s;
                if t.sound.is_some() {
                    row(ui, y, "Sound level");
                    let sr = Rect::new(kx + 90 * s, y, kw - 150 * s, rh);
                    let mut f = (t.sound_db + 30.0) / 36.0;
                    if ui.slider(id("insp-tr-db"), sr, &mut f) {
                        if ui.inp.pressed[0] {
                            ed.record_edit("Transition sound level");
                        }
                        if let Some(c) = ed.clips.iter_mut().find(|c| c.id == cid) {
                            if let Some(tt) = if at_start { c.tin.as_mut() } else { c.tout.as_mut() } {
                                tt.sound_db = (f * 36.0 - 30.0).round();
                            }
                        }
                    }
                    ui.text_right(Rect::new(sr.right(), y, 56 * s, rh), &format!("{:+.0} dB", t.sound_db), th.text);
                    y += rh + 4 * s;
                }
                if ui.button(id("insp-tr-rm"), Rect::new(kx, y, 160 * s, rh), "Remove the transition") {
                    ed.record_edit("Remove transition");
                    if let Some(c) = ed.clips.iter_mut().find(|c| c.id == cid) {
                        if at_start {
                            c.tin = None;
                        } else {
                            c.tout = None;
                        }
                    }
                    ed.tr_sel = None;
                }
                y += rh + 10 * s;
                // A transition is its own thing: its clip's settings aren't shown with it.
                if ed.selected.is_empty() {
                    return;
                }
            }
        }
    }

    // --- Clip / media section
    let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
    let clip = ed.selected.first().and_then(|id| ed.clip(*id)).cloned();
    let title = if clip.is_some() { "Clip" } else if ed.selected_media.is_some() { "Media" } else { "Clip" };
    ui.section(id("insp-clip"), hr, title, &mut ed.sections[3]);
    y += hr.h + s;
    if ed.sections[3] {
        let mut rows: Vec<(String, String)> = Vec::new();
        let mut stream_rows: Vec<(u64, usize, String, String, bool)> = Vec::new();
        if let Some(c) = &clip {
            let m = ed.media_item(c.media);
            rows.push(("Name".into(), c.label.clone()));
            if let Some(m) = m {
                rows.push(("Source".into(), m.info.file_name()));
                if let Some(st) = m.info.streams.get(c.stream) {
                    rows.push(("Stream".into(), format!("#{} {}", st.index, st.detail)));
                }
            }
            rows.push(("Channel".into(), ed.tracks[c.track].name.clone()));
            rows.push(("Start".into(), ed.timecode(c.start)));
            rows.push(("In".into(), ed.timecode(c.in_point)));
            rows.push(("Duration".into(), ed.timecode(c.dur)));
            if ed.selected.len() > 1 {
                rows.push(("Selected".into(), format!("{} clips", ed.selected.len())));
            }
        } else if let Some(m) = ed.selected_media.and_then(|id| ed.media_item(id)) {
            rows.push(("File".into(), m.info.file_name()));
            rows.push(("Container".into(), m.info.container.name().into()));
            let fps = m.info.video().map(|v| v.fps).unwrap_or(30.0);
            rows.push(("Duration".into(), timecode(m.info.duration, fps)));
            let mut na = 0;
            for st in &m.info.streams {
                let label = match st.kind {
                    StreamKind::Video => "Video".to_string(),
                    StreamKind::Audio => {
                        na += 1;
                        format!("A{na} {}", st.label(na - 1))
                    }
                    _ => continue,
                };
                let detail = if st.kind == StreamKind::Video {
                    format!("{} {}x{}", st.codec.name(), st.width, st.height)
                } else {
                    st.detail.clone()
                };
                stream_rows.push((m.id, st.index, label, detail, m.is_enabled(st.index)));
            }
        } else {
            ui.text_left(Rect::new(kx, y + pad, kw, rh), "Nothing selected", th.text_faint);
            y += rh + 2 * pad;
        }
        for (k, v) in &rows {
            kv(ui, Rect::new(kx, y, kw, rh), k, v);
            y += rh;
        }
        if let Some(c) = &clip {
            // Speed: the footage plays faster or slower; Freeze holds the first frame.
            ui.text_left(Rect::new(kx, y + 2 * s, kw, rh), "Speed", th.text_faint);
            y += rh + 2 * s;
            let speeds: [(&str, f64); 7] = [("Freeze", 0.0), ("0.25x", 0.25), ("0.5x", 0.5), ("1x", 1.0), ("1.5x", 1.5), ("2x", 2.0), ("4x", 4.0)];
            let labels: Vec<&str> = speeds.iter().map(|(l, _)| *l).collect();
            let cur = speeds.iter().position(|(_, v)| (c.speed - v).abs() < 1e-6).unwrap_or(3);
            let tips = [
                "Freeze frame: the clip shows its first frame for its whole length (sound off)",
                "Plays the clip's footage at this speed: the clip gets shorter or longer to fit",
                "Plays the clip's footage at this speed: the clip gets shorter or longer to fit",
                "Plays the clip's footage at this speed: the clip gets shorter or longer to fit",
                "Plays the clip's footage at this speed: the clip gets shorter or longer to fit",
                "Plays the clip's footage at this speed: the clip gets shorter or longer to fit",
                "Plays the clip's footage at this speed: the clip gets shorter or longer to fit",
            ];
            let sw = crate::ui::form::select_w(ui, labels[cur], kw.min(140 * s));
            if let Some(i) = crate::ui::form::select_tips(ui, id("insp-speed"), Rect::new(kx, y, sw, rh), &labels, &tips, cur, &[]) {
                ed.notice = Some(ed.set_speed(c.id, speeds[i].1));
            }
            y += rh + 3 * s;
            if c.kind == TrackKind::Video {
                let label = format!("Hold the last frame ({:.1} s)", ed.hold_secs);
                let bw = (ui.measure(&label) + 20 * s).min(kw);
                let br = Rect::new(kx, y, bw, rh);
                ui.tip(br, "A still of the clip's last picture plays after it (length: Preferences > Timeline); the rest of the edit moves along");
                if ui.button(id("insp-hold"), br, &label) {
                    let secs = ed.hold_secs;
                    ed.notice = Some(ed.hold_last_frame(c.id, secs));
                }
                y += rh + 3 * s;
            }
            // Tracking: the clip's shape (mask) follows its subject from the playhead.
            if c.kind == TrackKind::Video && c.speed > 0.0 && !c.reverse && (c.vfx.mask.is_some() || c.keys.iter().any(|k| k.fx.mask.is_some())) {
                let label = match &ed.tracking {
                    Some(j) => format!("Tracking... {}%", j.done.load(std::sync::atomic::Ordering::Relaxed) * 100 / j.total.max(1)),
                    None => "Track the shape".to_string(),
                };
                let bw = (ui.measure(&label) + 20 * s).min(kw);
                let br = Rect::new(kx, y, bw, rh);
                ui.tip(br, "From the playhead to the clip's end, the clip's shape (e.g. a blur over a face) follows what is under it, written as keyframes. One undo takes them back");
                if ui.button(id("insp-track"), br, &label) && ed.tracking.is_none() {
                    let t = ed.program.position;
                    ed.notice = Some(ed.start_track(c.id, t));
                }
                y += rh + 3 * s;
            }
            // An overlay over another clip: follow something in it (from the playhead on).
            if c.kind == TrackKind::Video && ed.tracking.is_none() && ed.clips.iter().any(|o| o.kind == TrackKind::Video && o.track > c.track && o.start < c.end() && c.start < o.end()) {
                let label = "Follow what's under it";
                let bw = (ui.measure(label) + 20 * s).min(kw);
                let br = Rect::new(kx, y, bw, rh);
                ui.tip(br, "From the playhead on, this clip moves with whatever is under its middle in the clip below (a sticker on a face, a title on a car), as keyframes. Back to the start: the clip menu. One undo takes it back");
                if ui.button(id("insp-follow"), br, label) {
                    let t = ed.program.position;
                    ed.notice = Some(ed.start_follow(c.id, t, false));
                }
                y += rh + 3 * s;
            }
            // Reframe for vertical, and colour match (to the clip before, or another selected clip).
            if c.kind == TrackKind::Video && c.speed > 0.0 {
                let label = if ed.reframe.is_some() { "Reframing..." } else { "Reframe for vertical" };
                let bw = (ui.measure(label) + 20 * s).min(kw);
                let br = Rect::new(kx, y, bw, rh);
                ui.tip(br, "Finds the subject (what moves and has detail) and pans the clip with keyframes to keep it in a 9:16 picture: export vertical with Fill the frame (in a vertical sequence the clip is also scaled to fill it). One undo takes it back");
                if ui.button(id("insp-reframe"), br, label) && ed.reframe.is_none() {
                    ed.notice = Some(ed.start_reframe(c.id));
                }
                y += rh + 3 * s;
            }
            if c.kind == TrackKind::Video {
                let label = if ed.color_match.is_some() { "Matching colours..." } else { "Match colours" };
                let bw = (ui.measure(label) + 20 * s).min(kw);
                let br = Rect::new(kx, y, bw, rh);
                ui.tip(br, "Brightness, contrast, gamma, warmth, tint and saturation set so this clip looks like the clip before it (or like the other selected clip: Ctrl+click it first). One undo takes it back");
                if ui.button(id("insp-cmatch"), br, label) && ed.color_match.is_none() {
                    ed.notice = Some(match ed.match_reference(c.id) {
                        Some(r) => ed.start_color_match(c.id, r),
                        None => "Nothing to match to: select a second video clip, or use a clip with one before it".into(),
                    });
                }
                y += rh + 3 * s;
            }
            // Speed zone: every point's moment and speed, exactly (fine control).
            if c.has_ramp() {
                y = speed_zone_rows(ui, ed, c, kx, kw, y);
            }
            // A speed ramp at the playhead (its points: the rows above, or drag them on the timeline).
            if c.speed > 0.0 && !c.reverse && !c.has_ramp() {
                let label = "Add speed ramp";
                let bw = (ui.measure(label) + 20 * s).min(kw);
                let br = Rect::new(kx, y, bw, rh);
                ui.tip(br, "A speed ramp at the playhead, like a volume zone: drag its middle up for faster, down for slower; right-click it to add points. Alt+click a point for its exact moment and speed here (the first and last points' speed holds before / after the ramp)");
                if ui.button(id("insp-szone"), br, label) {
                    let t = ed.program.position;
                    ed.notice = Some(ed.add_speed_zone(c.id, t));
                }
                y += rh + 3 * s;
            }
            // Direction and pitch.
            let mut x = kx;
            for (k, (label, on, tip)) in [
                ("Reverse", c.reverse, "Plays the clip backwards, picture and sound (the same footage, its end first)"),
                ("Keep pitch", c.keep_pitch, "Sped up or slowed down sound keeps its pitch (voices sound natural) instead of going higher / lower like tape"),
            ]
            .into_iter()
            .enumerate()
            {
                let cw = ui.measure(label) + 12 * s;
                if x + cw > kx + kw && x > kx {
                    x = kx;
                    y += rh + 3 * s;
                }
                let cr = Rect::new(x, y, cw, rh);
                if super::timeline_popups::chip(ui, id_n("insp-dir", k), cr, label, on) {
                    ed.notice = Some(if k == 0 { ed.set_reverse(c.id, !on) } else { ed.set_keep_pitch(c.id, !on) });
                }
                ui.tip(cr, tip);
                x += cw + 4 * s;
            }
            y += rh + 6 * s;
            let same = ed.clips.iter().filter(|o| ed.selected.contains(&o.id) && o.kind == c.kind).count();
            let all = if same > 1 { format!(" (all {same} selected)") } else { String::new() };
            ui.text_left(Rect::new(kx, y + 2 * s, kw, rh), &format!("{}{all}", if c.kind == TrackKind::Video { "Transitions and picture effects" } else { "Audio effects" }), th.text_faint);
            y += rh + 2 * s;
            y += super::effects_panel::inspector_effects(ui, ed, c, kx, kw, y);
            // The selection's other kind too: a linked clip's sound (or picture)
            // effects show here as well, and change on every selected clip of it.
            let other_kind = if c.kind == TrackKind::Video { TrackKind::Audio } else { TrackKind::Video };
            let others: Vec<Clip> = ed.clips.iter().filter(|o| ed.selected.contains(&o.id) && o.kind == other_kind).cloned().collect();
            if let Some(o) = others.first() {
                y += 6 * s;
                let n = if others.len() > 1 { format!(" (all {} selected)", others.len()) } else { String::new() };
                ui.text_left(Rect::new(kx, y + 2 * s, kw, rh), &format!("{}{n}", if other_kind == TrackKind::Video { "Picture effects" } else { "Audio effects" }), th.text_faint);
                y += rh + 2 * s;
                y += super::effects_panel::inspector_effects(ui, ed, o, kx, kw, y);
            }
        }
        if !stream_rows.is_empty() {
            ui.text_left(Rect::new(kx, y + 2 * s, kw, rh), "Streams used (new inserts)", th.text_faint);
            y += rh + 2 * s;
        }
        for (mid, si, label, detail, on) in stream_rows {
            let half = (kw * 11 / 20).max(10);
            let mut v = on;
            if ui.checkbox(id_n("insp-st", si), Rect::new(kx, y, half, rh), &label, &mut v) {
                ed.set_stream_enabled(mid, si, v);
            }
            ui.text_left(Rect::new(kx + half + 6 * s, y, kw - half - 6 * s, rh), &detail, th.text_faint);
            y += rh;
        }
        if !rows.is_empty() {
            y += pad;
        }
    }

    let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
    ui.section(id("insp-seq"), hr, "Sequence", &mut ed.sections[4]);
    y += hr.h + s;
    if ed.sections[4] {
        let rows = [
            ("Resolution", format!("{} x {}", ed.width, ed.height)),
            ("Frame rate", format!("{} fps", fmt_fps(ed.fps))),
            ("Sample rate", format!("{} Hz", ed.sample_rate)),
            ("Length", ed.timecode(ed.content_end())),
            ("Channels", format!("{} video, {} audio", ed.tracks_of(TrackKind::Video).len(), ed.tracks_of(TrackKind::Audio).len())),
        ];
        for (k, v) in rows.iter() {
            kv(ui, Rect::new(kx, y, kw, rh), k, v);
            y += rh;
        }
        // Size presets (art pack vertical Shorts / landscape / square).
        const SIZES: [(&str, u32, u32); 4] = [("1920×1080", 1920, 1080), ("1280×720", 1280, 720), ("1080×1920", 1080, 1920), ("1080×1080", 1080, 1080)];
        let mut x = kx;
        for (i, (label, w, h)) in SIZES.iter().enumerate() {
            let bw = (ui.measure(label) + 14 * s).min(kw);
            if x + bw > kx + kw {
                x = kx;
                y += rh + 2 * s;
            }
            let br = Rect::new(x, y, bw, rh);
            let on = ed.width == *w && ed.height == *h;
            ui.tip(br, "Set the sequence frame size (clips keep their own media; export can still pick Vertical 9:16)");
            if super::timeline_popups::chip(ui, id_n("insp-seq-sz", i), br, label, on) && !on {
                ed.record_edit("Sequence size");
                ed.width = *w;
                ed.height = *h;
            }
            x += bw + 4 * s;
        }
        y += rh + 4 * s;
        let gr = Rect::new(kx, y, kw.min(220 * s), rh);
        ui.tip(gr, "Show the Shorts / Reels keep-clear guide on the program preview (never exported)");
        if super::timeline_popups::chip(ui, id("insp-safe-zone"), gr, "Safe-zone guide", ed.safe_zone) {
            ed.safe_zone = !ed.safe_zone;
        }
        y += rh + pad;
    }

    let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
    ui.section(id("insp-audio"), hr, "Master Audio", &mut ed.sections[5]);
    y += hr.h + s;
    if ed.sections[5] {
        let row = Rect::new(kx, y, kw, rh);
        let half = (row.w * 2 / 5).min(110 * s);
        ui.text_left(Rect::new(row.x, row.y, half, row.h), "Volume", th.text_dim);
        let sr = Rect::new(row.x + half, row.y, row.w - half - 44 * s, row.h);
        ui.slider(id("insp-vol"), sr, &mut ed.volume);
        let pct = format!("{}%", (ed.volume * 100.0).round() as i32);
        ui.text_right(row, &pct, th.text);
    }
}

// ---------------------------------------------------------------------------
// History

fn history(ui: &mut Ui, ed: &mut Editor, r: Rect) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let n = ed.history.len();
    let fit = (r.h / rh).max(1) as usize;
    let start = n.saturating_sub(fit);
    let mut y = r.y + 2 * s;
    for (i, h) in ed.history.iter().enumerate().skip(start) {
        let row = Rect::new(r.x, y, r.w, rh);
        if i == n - 1 {
            ui.c.fill_rect(row, with_alpha(th.accent, 60));
        } else if ui.hover(row) {
            ui.c.fill_rect(row, th.tab_hover);
        }
        ui.text_left(Rect::new(row.x + 10 * s, row.y, row.w - 20 * s, row.h), h, th.text);
        y += rh;
    }
}

// ---------------------------------------------------------------------------
// Tools

pub(crate) fn tool_icon(t: Tool) -> Icon {
    match t {
        Tool::Select => Icon::Pointer,
        Tool::Razor => Icon::Razor,
        Tool::Ripple => Icon::Ripple,
        Tool::Slip => Icon::Slip,
        Tool::Area => Icon::AreaCut,
        Tool::Suggest => Icon::AreaSuggest,
        Tool::Duck => Icon::Speaker,
        Tool::Speed => Icon::Gauge,
        Tool::Keyframe => Icon::Diamond,
        Tool::Crop => Icon::CropCorners,
        Tool::Highlight => Icon::Star,
        Tool::Shot => Icon::Social,
        Tool::Marker => Icon::Marker,
    }
}

/// Picks a tool (its key, its tile, its button on the timeline bar). Picking the
/// tool already in hand does its job at the playhead and puts Select back in
/// hand (unless Preferences > Keyboard sets that off, for people who give the
/// do-it-now actions keys of their own): Razor splits there, Highlight keeps
/// 1 s each side, Speed adds a speed zone, Keyframe keys the clip there,
/// Marker drops a marker there (Chapter: a chapter).
/// With `alt` (Shift), the tool's Shift variant: Cut area's Suggest
/// cut, Marker's Chapter (shown orange).
pub(crate) fn pick_tool_as(ed: &mut Editor, t: Tool, alt: bool, out: &mut Vec<Action>) {
    let (t, alt) = if t == Tool::Suggest { (Tool::Area, true) } else { (t, alt && t.has_alt()) };
    ed.area_new = None;
    if ed.tool == t && t != Tool::Select {
        // The other variant's key (G then Shift+G): that variant in hand.
        if t.has_alt() && ed.tool_alt != alt {
            ed.tool_alt = alt;
            out.push(Action::Notify(format!("Tool: {} (Esc: back to Select)", ed.tool_name())));
            return;
        }
        // The same key again: the tool's job at the playhead, then Select
        // (or nothing, when that is set off).
        if !ed.tool_twice {
            return;
        }
        let again = match t {
            Tool::Razor => Some(Action::Split),
            Tool::Highlight => Some(Action::HighlightAround),
            Tool::Speed => Some(Action::Command(super::prefs::Cmd::SpeedZone)),
            Tool::Keyframe => Some(Action::KeyframeHere),
            Tool::Marker if alt => Some(Action::AddChapter),
            Tool::Marker => Some(Action::AddMarker),
            _ => None,
        };
        if again.is_some() {
            (ed.tool, ed.tool_alt) = (Tool::Select, false);
        }
        out.extend(again);
        return;
    }
    ed.tool = t;
    ed.tool_alt = alt;
    let back = match t {
        Tool::Select => "",
        Tool::Razor if ed.tool_twice => " (click to cut; its key again: a cut at the playhead)",
        Tool::Keyframe if ed.tool_twice => " (click to key; its key again: a key at the playhead)",
        _ => " (Esc: back to Select)",
    };
    out.push(Action::Notify(format!("Tool: {}{back}", ed.tool_name())));
}

/// The cursor for a tool (the arrow with its badge); none for Select.
pub(crate) fn tool_cursor(t: Tool) -> Option<crate::platform::Cursor> {
    if t == Tool::Select {
        return None;
    }
    crate::ui::CURSOR_ICONS.iter().position(|i| *i == tool_icon(t)).map(|k| crate::platform::Cursor::Tool(k as u8))
}

/// The cursor for the tool in hand, its Shift variant (Suggest cut, Chapter)
/// ringed orange.
pub(crate) fn hand_cursor(t: Tool, alt: bool) -> Option<crate::platform::Cursor> {
    let icon = match (t, alt) {
        (Tool::Area, true) | (Tool::Suggest, _) => Some(Icon::AreaSuggest),
        (Tool::Marker, true) => Some(Icon::Marker),
        _ => None,
    };
    match icon.and_then(|i| crate::ui::CURSOR_ALT.iter().position(|a| *a == i)) {
        Some(k) => Some(crate::platform::Cursor::Tool((crate::ui::CURSOR_ICONS.len() + k) as u8)),
        None => tool_cursor(t),
    }
}

/// One tool tile: icon, its name under it, its key in the corner, lit when chosen.
fn tool_tile(ui: &mut Ui, wid: u64, r: Rect, icon: Icon, label: &str, key: &str, on: bool, accent: u32) -> (bool, bool) {
    let th = ui.th;
    let s = ui.s();
    let b = ui.behave(wid, r);
    // The chosen tool: solid in its group's colour with dark marks; the others
    // plain buttons with the fade outline.
    let rad = ui.radius();
    if on {
        ui.c.fill_round_rect(r, rad, if b.hovered { crate::gfx::mix(accent, th.clip_ink, 50) } else { accent });
    } else {
        ui.button_face(r, rad, &b, true);
    }
    let col = if on { th.on_accent } else if b.hovered { th.text } else { th.text_dim };
    if label.is_empty() {
        // Icon only (the flat look's small tiles; the name is in the tip).
        ui.icon(r.shrink(4 * s), icon, col);
    } else {
        let lh = ui.m.text_h() + 3 * s;
        let ir = Rect::new(r.x, r.y + 3 * s, r.w, r.h - lh - 4 * s);
        ui.icon(ir.shrink(4 * s), icon, col);
        ui.text_center(Rect::new(r.x + 3 * s, r.bottom() - lh - 3 * s, r.w - 6 * s, lh), label, col);
    }
    if !key.is_empty() {
        let kr = Rect::new(r.right() - 14 * s, r.y + 3 * s, 10 * s, 10 * s);
        ui.c.fill_round_rect(kr, 2 * s, if on { with_alpha(0, 60) } else if th.dark { with_alpha(0, 150) } else { with_alpha(0, 20) });
        let kw = ui.measure(key);
        ui.text(kr.x + (kr.w - kw) / 2, kr.y + s, key, if on { th.on_accent } else { th.text_faint });
    }
    (b.clicked, b.hovered)
}

/// Tools: editing tools, marking tools (areas, markers), and Finish. Hover
/// any tile for what it does. (Functions that work across the whole project,
/// like Quiet times or Captions, are not tools: they live in the timeline bar
/// and the menus.)
fn tools(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    // Tiles wide enough for the longest name under an icon.
    let bs = if crate::ui::FLAT { 34 * s } else { (46 * s).max(ui.measure("Highlight") + 8 * s) };
    // One gap everywhere (between tiles and between rows), so wrapped rows keep the same columns;
    // a group's | sits inside the gap after its last tile.
    let gap = 7 * s;
    let inner = r.shrink(pad);
    // Layout switch: groups on their own rows, or one flow that wraps.
    let sw_label = if ed.tools_flow { "Flow" } else { "Rows" };
    let sw_w = ui.measure("Rows") + 18 * s;
    let sw = Rect::new(inner.right() - sw_w, inner.y, sw_w, 18 * s);
    if super::timeline_popups::chip(ui, id("tools-layout"), sw, sw_label, ed.tools_flow) {
        ed.tools_flow = !ed.tools_flow;
        ed.tools_scroll = 0;
        out.push(Action::FxPrefsChanged);
    }
    ui.tip(sw, if ed.tools_flow { "Flow: tools run on in one line and wrap; | marks where a group ends. Click for Rows (each group on its own row)." } else { "Rows: each group on its own row. Click for Flow (tools run on and wrap, groups marked with |)." });
    ui.text_left(Rect::new(inner.x, inner.y, inner.w - sw_w - 4 * s, 18 * s), "Tools", th.text_faint);
    let body = Rect::new(inner.x, inner.y + 22 * s, inner.w, inner.h - 22 * s);
    // Tiles by group. (Markers: right-click the time bar; Finish: the timeline's button.
    // Ripple trimming is Alt+drag with Select; a suggested cut is Cut area with Ctrl.)
    let groups: [(&[Tool], u32); 4] = [
        (&[Tool::Select, Tool::Razor, Tool::Slip], th.accent),
        (&[Tool::Crop, Tool::Keyframe], th.keyframe),
        (&[Tool::Area, Tool::Highlight, Tool::Shot, Tool::Marker], th.mark_area),
        (&[Tool::Duck, Tool::Speed], th.mark_duck),
    ];
    // Columns on a fixed grid.
    let cols = ((body.w - 6 * s + gap) / (bs + gap)).max(1);
    let mut places: Vec<(Rect, Tool, u32)> = Vec::new();
    let mut seps: Vec<(i32, i32)> = Vec::new();
    let (mut col, mut row) = (0i32, 0i32);
    for (gi, (list, accent)) in groups.iter().enumerate() {
        if gi > 0 && !ed.tools_flow && col > 0 {
            col = 0;
            row += 1;
        }
        for t in list.iter() {
            if col >= cols {
                col = 0;
                row += 1;
            }
            places.push((Rect::new(body.x + col * (bs + gap), body.y + row * (bs + gap), bs, bs), *t, *accent));
            col += 1;
        }
        // The | in the gap after the group's last tile (flow: groups run on).
        if ed.tools_flow && gi + 1 < groups.len() {
            let last = places.last().map(|p| p.0).unwrap_or_default();
            seps.push((last.right() + gap / 2, last.y));
        }
    }
    let y = body.y + row * (bs + gap);
    // Actions: the jobs used less often (each a plain button; they wrap).
    use super::prefs::Cmd;
    let n_flags = ed.areas.len();
    let acts: [(&str, &str, Option<Cmd>, u8); 15] = [
        ("Captions", "Type and time captions, export .srt, burn them into exports", None, 0),
        ("Quiet times", "Find where nobody on a Voice channel is talking and flag it to cut", Some(Cmd::QuietTimes), 1),
        ("Finish", "Cut every closed flag for good, dismiss open ones (one undo step)", Some(Cmd::Finish), 2),
        ("Sync", "Select the video and the audio recorded separately:\nthe audio moves to match by its sound, and is linked", None, 3),
        ("Censor", "Mask foul words in the captions and mute them\non the CC channels (one undo step)", None, 4),
        ("New title", "The Title designer: presets, your own, text and pictures,\nkeyframed movement", None, 5),
        ("Cut fillers", "Cut filler words (\"um\", \"uh\") as areas", Some(Cmd::CutFillers), 6),
        ("Music under voices", "Lower the music where someone talks", Some(Cmd::DuckUnderVoices), 7),
        ("Mark beats", "Markers on the beats of the selected music clip", Some(Cmd::MarkBeats), 8),
        ("Hold last frame", "Hold the selected video clip's last frame", Some(Cmd::HoldLastFrame), 9),
        ("Match colours", "Match the selected clip's colours to the clip before", Some(Cmd::MatchColours), 10),
        ("Reframe vertical", "Reframe the selected clip for vertical, following the subject", Some(Cmd::ReframeVertical), 11),
        ("Adjustment layer", "A layer whose look grades every clip under it", Some(Cmd::AdjustmentLayer), 12),
        ("Make multicam", "A multicam from the selected clips (one per camera)", Some(Cmd::MakeMulticam), 13),
        ("Save as template", "Save the selected clips as an intro / outro template", Some(Cmd::SaveTemplate), 14),
    ];
    let ah = ui.m.row_h;
    let head_y = y + bs + 12 * s;
    let mut act_places: Vec<Rect> = Vec::new();
    {
        let (mut ax, mut ay) = (body.x, head_y + 20 * s);
        for (label, _, _, _) in acts.iter() {
            let w = ui.measure(label) + 16 * s;
            if ax > body.x && ax + w > body.right() - 6 * s {
                ax = body.x;
                ay += ah + 5 * s;
            }
            act_places.push(Rect::new(ax, ay, w, ah));
            ax += w + 5 * s;
        }
    }
    let acts_bottom = act_places.last().map(|r| r.bottom()).unwrap_or(head_y);
    let total = acts_bottom - body.y + 8 * s;
    let mut ts = ed.tools_scroll;
    ui.vscroll(id("tools-bar"), body, &mut ts, total, bs + gap);
    ed.tools_scroll = ts;
    let dy = -ed.tools_scroll;
    ui.c.push_clip(body);
    for (sx, sy) in seps {
        ui.c.vline(sx, sy + dy + 6 * s, sy + dy + bs - 6 * s, 2 * s, th.text_dim);
    }
    for (br, t, accent) in places {
        let br = Rect::new(br.x, br.y + dy, br.w, br.h);
        if br.bottom() < body.y || br.y > body.bottom() {
            continue;
        }
        let tool = t;
        let key = ed.tool_key(tool);
        // Symbol only (the name and key are in its tip).
        let alt = ed.tool == tool && ed.tool_alt;
        let icon = if alt && tool == Tool::Area { Icon::AreaSuggest } else { tool_icon(tool) };
        let (clicked, _hovered) = tool_tile(ui, id(&format!("tool-{}", tool.name())), br, icon, "", "", ed.tool == tool, if alt { th.orange } else { accent });
        if clicked {
            pick_tool_as(ed, tool, ui.inp.mods.shift, out);
        }
        ui.tip_named(br, &format!("{} tool", tool.name()), &key, tool.help());
    }
    let hy = head_y + dy;
    if hy + 18 * s > body.y && hy < body.bottom() {
        ui.text_left(Rect::new(body.x, hy, body.w, 18 * s), "Actions", th.text_faint);
    }
    for (i, (label, tip, cmd, what)) in acts.iter().enumerate() {
        let ar = act_places[i];
        let ar = Rect::new(ar.x, ar.y + dy, ar.w, ar.h);
        if ar.bottom() < body.y || ar.y > body.bottom() {
            continue;
        }
        let key = cmd.map(|c| ed.key_hint(c)).unwrap_or_default();
        ui.tip_named(ar, label, &key, tip);
        let enabled = *what != 2 || n_flags > 0;
        let b = ui.behave(id_n("tools-act", *what as usize), ar);
        ui.button_face(ar, ui.radius(), &b, enabled);
        ui.text_center(ar, label, if enabled { th.text } else { th.text_faint });
        if b.clicked && enabled {
            out.push(match (what, cmd) {
                (0, _) => Action::OpenCaptions,
                (1, _) => Action::OpenQuiet,
                (2, _) => Action::Finish,
                (3, _) => Action::Sync,
                (4, _) => Action::Notify(ed.censor()),
                (5, _) => Action::OpenTitleDesigner(None),
                (_, Some(c)) => Action::Command(*c),
                _ => continue,
            });
        }
    }
    ui.c.pop_clip();
    if total > body.h {
        let bar = (body.h * body.h / total).max(16 * s);
        let by = body.y + ((body.h - bar) as i64 * ed.tools_scroll as i64 / (total - body.h).max(1) as i64) as i32;
        ui.c.fill_round_rect(Rect::new(body.right() - 3 * s, by, 3 * s, bar), s, with_alpha(th.text_faint, 160));
    }
}

// ---------------------------------------------------------------------------
// Audio meters

/// Fader range of the mixer strips (dB).
const FADER_MIN_DB: f32 = -60.0;
pub(crate) const FADER_MAX_DB: f32 = 12.0;
/// Volume zones: from +12 dB (top of the row) down to -40 dB.
pub(crate) const ZONE_MAX_DB: f32 = 12.0;
pub(crate) const ZONE_SPAN: f32 = 52.0;

fn to_db(v: f32) -> f32 {
    if v <= 0.0 { f32::NEG_INFINITY } else { 20.0 * v.log10() }
}

/// Minus infinity (silent): the sign when the font has it.
fn minus_inf() -> &'static str {
    if font::draws('\u{221e}') { "-\u{221e}" } else { "-inf" }
}

pub(crate) fn db_label(v: f32) -> String {
    let db = to_db(v);
    if db <= FADER_MIN_DB + 0.05 { format!("{} dB", minus_inf()) } else { format!("{db:+.1} dB") }
}

fn pan_label(p: f32) -> String {
    let n = (p * 100.0).round() as i32;
    match n {
        0 => "C".into(),
        n if n < 0 => format!("L{}", -n),
        n => format!("R{n}"),
    }
}

/// One peak meter bar (vertical), lit up to `lvl` (linear), scaled like the fader.
fn meter_bar(ui: &mut Ui, br: Rect, lvl: f32, max_db: f32) {
    let th = ui.th;
    if br.w <= 0 || br.h <= 0 {
        return;
    }
    let y_of = |db: f32| br.y + (((max_db - db) / (max_db - FADER_MIN_DB)).clamp(0.0, 1.0) * br.h as f32) as i32;
    let (y6, y18) = (y_of(-6.0), y_of(-18.0));
    // A rounded slot, its zones faintly coloured.
    let rad = (br.w / 2).max(1);
    ui.c.fill_round_rect(br, rad, th.app_bg);
    ui.c.push_clip(br);
    ui.c.fill_rect(Rect::new(br.x, br.y, br.w, y6 - br.y), with_alpha(th.meter_high, 40));
    ui.c.fill_rect(Rect::new(br.x, y6, br.w, y18 - y6), with_alpha(th.meter_mid, 30));
    ui.c.fill_rect(Rect::new(br.x, y18, br.w, br.bottom() - y18), with_alpha(th.meter_low, 25));
    if lvl > 0.0 {
        let ly = y_of(to_db(lvl.max(1e-6)).max(FADER_MIN_DB));
        for (a, b, col) in [(y18, br.bottom(), th.meter_low), (y6, y18, th.meter_mid), (br.y, y6, th.meter_high)] {
            let a = a.max(ly);
            if b > a {
                ui.c.fill_rect(Rect::new(br.x, a, br.w, b - a), col);
            }
        }
    }
    if lvl >= 1.0 {
        // Clip indicator.
        ui.c.fill_rect(Rect::new(br.x, br.y, br.w, 2 * ui.s()), th.meter_high);
    }
    ui.c.pop_clip();
}

/// What one mixer strip edits.
struct StripVals<'a> {
    volume: &'a mut f32,
    pan: Option<&'a mut f32>,
    muted: bool,
    solo: Option<bool>,
    meter: [f32; 2],
    max_db: f32,
    /// Where a right-click on the fader puts it (0 dB; the Master: Preferences' playback level).
    reset: f32,
    /// The fader in percent (0-100 %, straight along its travel) instead of dB: the Master.
    percent: bool,
}

#[derive(Default)]
struct StripOut {
    toggle_mute: bool,
    toggle_solo: bool,
}

/// A bordered channel strip: colour bar, name + label, pan, fader with dB
/// scale and L/R meters beside it, dB readout, mute / solo.
fn strip(ui: &mut Ui, key: usize, sr: Rect, color: u32, name: &str, label: &str, v: StripVals) -> StripOut {
    let th = ui.th;
    let s = ui.s();
    let mut out = StripOut::default();
    let hovered = ui.hover(sr);
    // A rounded grey field with the fade outline (turned round when hovered);
    // its head (name, label, pan) tinted with the channel's colour, a bar of it
    // along the top.
    let rad = 10 * s;
    ui.c.fill_round_rect(sr, rad, th.panel_header);
    let rh0 = ui.m.text_h() + 4 * s;
    let head = Rect::new(sr.x, sr.y, sr.w, 6 * s + 3 * rh0 + 2 * s);
    ui.c.push_clip(head);
    ui.c.fill_round_rect(sr, rad, with_alpha(color, if th.dark { 34 } else { 46 }));
    ui.c.pop_clip();
    ui.c.fill_round_rect(Rect::new(sr.x + 8 * s, sr.y + 3 * s, sr.w - 16 * s, 3 * s), (s * 3 / 2).max(1), color);
    ui.outline(sr, rad, hovered);
    let inner = Rect::new(sr.x + 4 * s, sr.y + 6 * s, sr.w - 8 * s, sr.h - 10 * s);
    if inner.w <= 0 || inner.h <= 0 {
        return out;
    }
    let rh = ui.m.text_h() + 4 * s;
    ui.c.push_clip(sr);
    let (name_r, rest) = inner.take_top(rh);
    ui.text_center(name_r, name, th.text);
    let (lab_r, rest) = rest.take_top(rh - 2 * s);

    // Pan (horizontal, centre-detented) - or a caption on the master strip.
    // While the pan is hovered / dragged, its value replaces the label.
    let (pan_r, rest) = rest.take_top(rh + 2 * s);
    let mut lab = label.to_string();
    let mut lab_col = th.text_faint;
    if let Some(pan) = v.pan {
        let sl = pan_r.shrink_xy(5 * s, 0);
        let b = ui.behave(id_n("mx-pan", key), sl);
        ui.tip(sl, "Pan: drag left / right");
        if b.held && sl.w > 0 {
            let mut p = ((ui.inp.mx - sl.x) as f32 / sl.w as f32) * 2.0 - 1.0;
            if p.abs() < 0.04 {
                p = 0.0;
            }
            *pan = p.clamp(-1.0, 1.0);
        }
        if b.hovered && ui.inp.pressed[1] {
            *pan = 0.0;
        }
        if b.hovered && ui.inp.wheel != 0.0 {
            *pan = (*pan + ui.inp.wheel.signum() * 0.05).clamp(-1.0, 1.0);
        }
        let cy = sl.cy();
        ui.c.fill_rect(Rect::new(sl.x, cy - s, sl.w, 2 * s), th.button);
        ui.c.vline(sl.cx(), cy - 4 * s, cy + 4 * s, 1, th.text_faint);
        let px = sl.x + ((*pan + 1.0) * 0.5 * sl.w as f32) as i32;
        let (a, z) = (px.min(sl.cx()), px.max(sl.cx()));
        ui.c.fill_rect(Rect::new(a, cy - s, z - a, 2 * s), th.accent);
        let col = if b.held || b.hovered { th.text } else { th.text_dim };
        ui.c.circle(px as f32, cy as f32, 4.0 * s as f32, 0.0, col);
        if b.hovered || b.held {
            lab = format!("Pan {}", pan_label(*pan));
            lab_col = th.text;
        }
    } else {
        ui.text_center(pan_r, "Playback", th.text_faint);
    }
    ui.text_center(lab_r, if lab.is_empty() { " " } else { &lab }, lab_col);

    // Bottom: mute / solo, dB readout.
    let (btn_r, rest) = rest.take_bottom(rh);
    let (db_r, fader_area) = rest.take_bottom(rh);
    let half = (btn_r.w - 2 * s) / 2;
    let (mr, sr2) = if v.solo.is_some() {
        (Rect::new(btn_r.x, btn_r.y + s, half, btn_r.h - 2 * s), Some(Rect::new(btn_r.x + half + 2 * s, btn_r.y + s, half, btn_r.h - 2 * s)))
    } else {
        (Rect::new(btn_r.x, btn_r.y + s, btn_r.w, btn_r.h - 2 * s), None)
    };
    let mb = ui.behave(id_n("mx-mute", key), mr);
    ui.tip(mr, "Mute");
    let bg = if v.muted { th.mute } else if mb.hovered { th.button_hover } else { th.button };
    ui.c.fill_round_rect(mr, 4 * s, bg);
    ui.text_center(mr, "M", if v.muted { th.clip_ink } else { th.text_dim });
    out.toggle_mute = mb.clicked;
    if let (Some(solo), Some(r)) = (v.solo, sr2) {
        let sb = ui.behave(id_n("mx-solo", key), r);
        ui.tip(r, "Solo: hear only the soloed channels");
        let bg = if solo { th.solo } else if sb.hovered { th.button_hover } else { th.button };
        ui.c.fill_round_rect(r, 4 * s, bg);
        ui.text_center(r, "S", if solo { th.dark_ink } else { th.text_dim });
        out.toggle_solo = sb.clicked;
    }
    let dbl = if v.percent { format!("{}%", (*v.volume * 100.0).round() as i32) } else { db_label(*v.volume) };
    ui.text_center(db_r, &dbl, if v.muted { th.text_faint } else { th.text });
    if v.percent {
        ui.tip(db_r, &format!("Playback level {dbl} ({})", db_label(*v.volume)));
    }

    // Fader + scale + meters.
    let fa = fader_area.shrink_xy(0, ui.m.text_h() / 2);
    if fa.h > 4 * s {
        let max_db = v.max_db;
        let y_of = |db: f32| fa.y + (((max_db - db) / (max_db - FADER_MIN_DB)).clamp(0.0, 1.0) * fa.h as f32) as i32;
        // (The Master's fader: straight in percent.)
        let y_pct = |p: f32| fa.y + ((1.0 - p.clamp(0.0, 1.0)) * fa.h as f32) as i32;
        let scale_w = ui.measure(if v.percent { "100" } else { "-36" }) + 3 * s;
        let bar_w = 4 * s;
        let meters_w = bar_w * 2 + 2 * s;
        let (scale_r, rest) = fa.take_left(scale_w);
        let (met_r, fad_r) = rest.take_right(meters_w + 2 * s);
        // The scale: marks down to minus infinity at the bottom (silent), a
        // mark left out where it would crowd the one above.
        let mut last_y = i32::MIN / 2;
        if v.percent {
            for p in [100, 80, 60, 40, 20, 0] {
                let y = y_pct(p as f32 / 100.0);
                if y - last_y < font::CAP_H * s + 3 * s && p != 0 {
                    continue;
                }
                last_y = y;
                let lbl = format!("{p}");
                let w = ui.measure(&lbl);
                ui.text(scale_r.right() - 2 * s - w, y - font::CAP_H * s / 2, &lbl, th.text_dim);
                ui.c.hline(fad_r.x + 2 * s, fad_r.right() - 2 * s, y, 1, with_alpha(th.text_faint, 70));
            }
        }
        for db in [12, 6, 3, 0, -3, -6, -9, -12, -18, -24, -30, -36, -42, -48, -54, -60] {
            if v.percent {
                break;
            }
            if db as f32 > max_db {
                continue;
            }
            let y = y_of(db as f32);
            let bottom = db as f32 <= FADER_MIN_DB;
            if y - last_y < font::CAP_H * s + 3 * s && !bottom {
                continue;
            }
            last_y = y;
            let lbl = if bottom { minus_inf().to_string() } else if db > 0 { format!("+{db}") } else { format!("{db}") };
            let w = ui.measure(&lbl);
            ui.text(scale_r.right() - 2 * s - w, y - font::CAP_H * s / 2, &lbl, if db == 0 { th.text } else { th.text_dim });
            ui.c.hline(fad_r.x + 2 * s, fad_r.right() - 2 * s, y, 1, with_alpha(th.text_faint, if db == 0 { 120 } else { 60 }));
        }
        // Fader: drag, wheel (1 dB per notch), right-click resets to 0 dB.
        let b = ui.behave(id_n("mx-fader", key), fad_r);
        ui.tip(fad_r, if v.reset < 1.0 { "Level: drag the fader; right-click: back to your playback level (Preferences > Playback)" } else { "Level: drag the fader; right-click: back to 0 dB" });
        if b.held && fa.h > 0 {
            let t = ((ui.inp.my - fa.y) as f32 / fa.h as f32).clamp(0.0, 1.0);
            let db = max_db - t * (max_db - FADER_MIN_DB);
            *v.volume = if v.percent { ((1.0 - t) * 100.0).round() / 100.0 } else if db <= FADER_MIN_DB + 0.5 { 0.0 } else { 10f32.powf(db / 20.0) };
        }
        if b.hovered && ui.inp.pressed[1] {
            *v.volume = v.reset;
        }
        if v.percent && b.hovered && ui.inp.wheel != 0.0 {
            // (1 % a notch.)
            *v.volume = ((*v.volume * 100.0).round() + ui.inp.wheel.signum()).clamp(0.0, 100.0) / 100.0;
        } else if b.hovered && ui.inp.wheel != 0.0 {
            let db = to_db(*v.volume).max(FADER_MIN_DB) + ui.inp.wheel.signum();
            *v.volume = if db <= FADER_MIN_DB + 0.5 { 0.0 } else { 10f32.powf(db.min(max_db) / 20.0) };
        }
        // A rounded slot filled up to the level, and a rounded cap with a line at the level.
        let cx = fad_r.cx();
        let slot = Rect::new(cx - 2 * s, fa.y - 2 * s, 5 * s, fa.h + 4 * s);
        ui.c.fill_round_rect(slot, (5 * s / 2).max(1), th.app_bg);
        let vy = if v.percent { y_pct(*v.volume) } else { y_of(to_db(*v.volume).max(FADER_MIN_DB)) };
        if fa.bottom() > vy {
            ui.c.fill_round_rect(Rect::new(slot.x + s, vy, slot.w - 2 * s, fa.bottom() + s - vy), (3 * s / 2).max(1), if v.muted { th.text_faint } else { th.accent });
        }
        let tw = (fad_r.w - 4 * s).clamp(8 * s, 22 * s);
        let thumb = Rect::new(cx - tw / 2 + s / 2, vy - 5 * s, tw, 10 * s);
        let hot = b.held || b.hovered;
        ui.c.fill_round_rect(thumb, 4 * s, if hot { th.text } else { th.text_dim });
        ui.c.hline(thumb.x + 3 * s, thumb.right() - 3 * s, vy, s.max(1), if hot { th.accent } else { th.panel });
        // Meters (post-fader).
        for (i, lvl) in v.meter.iter().enumerate() {
            let br = Rect::new(met_r.x + 2 * s + i as i32 * (bar_w + 2 * s), fa.y, bar_w, fa.h);
            meter_bar(ui, br, if v.muted { 0.0 } else { *lvl }, max_db);
        }
    }
    ui.c.pop_clip();
    out
}

/// A mixer strip's width (times the scale).
const STRIP_W: i32 = 66;

/// The mixer: the Master strip on the left, always in view, and one strip
/// per audio track beside it (fader, pan, mute / solo, meters), side by side
/// from there; when they don't fit they scroll sideways, passing behind the
/// Master strip.
fn meters(ui: &mut Ui, ed: &mut Editor, r: Rect) {
    let th = ui.th;
    let s = ui.s();
    let inner = r.shrink(ui.m.pad);
    if inner.w <= 0 || inner.h <= 0 {
        return;
    }
    let gap = 4 * s;
    let sw = (STRIP_W * s).min(inner.w);
    let (master_r, tracks_r) = inner.take_left(sw);
    // (A wider gap after the Master: the channels go behind it there.)
    let tracks_r = Rect::new(tracks_r.x + 2 * gap, tracks_r.y, (tracks_r.w - 2 * gap).max(0), tracks_r.h);

    // Master = playback (monitor) level; the export is not affected by it.
    let mut vol = ed.volume;
    let o = strip(
        ui,
        usize::MAX,
        master_r,
        th.accent,
        "Master",
        "Monitor",
        StripVals { volume: &mut vol, pan: None, muted: ed.muted, solo: None, meter: ed.meter, max_db: 0.0, reset: ed.volume_default, percent: true },
    );
    ed.volume = vol.min(1.0);
    if o.toggle_mute {
        ed.muted = !ed.muted;
    }
    // A line between the Master and the channels.
    ui.c.vline(master_r.right() + gap, master_r.y + 6 * s, master_r.bottom() - 6 * s, s.max(1), th.border);

    let audio: Vec<usize> = (0..ed.tracks.len()).filter(|&i| ed.tracks[i].kind == TrackKind::Audio).collect();
    if audio.is_empty() {
        ui.text_center(tracks_r, "No audio channels", th.text_faint);
        return;
    }
    let content = audio.len() as i32 * (sw + gap) - gap;
    let max_scroll = (content - tracks_r.w).max(0);
    if ui.hover(tracks_r) {
        let d = if ui.inp.hwheel != 0.0 { ui.inp.hwheel } else if ui.inp.mods.shift { ui.inp.wheel } else { 0.0 };
        ed.mixer_scroll -= (d * 40.0 * s as f32) as i32;
    }
    ed.mixer_scroll = ed.mixer_scroll.clamp(0, max_scroll);
    let any_solo = audio.iter().any(|&i| ed.tracks[i].solo);
    let bar_h = if max_scroll > 0 { ui.bar_w() } else { 0 };
    let (bar_r, strips_r) = tracks_r.take_bottom(bar_h);
    #[cfg(test)]
    crate::ui::audit::hscroll(strips_r);
    ui.c.push_clip(strips_r);
    // Scrolled: a soft shade at the left edge, where they pass behind the Master.
    let shade = ed.mixer_scroll > 0;
    for (k, &ti) in audio.iter().enumerate() {
        let x = strips_r.x + k as i32 * (sw + gap) - ed.mixer_scroll;
        if x + sw < strips_r.x || x > strips_r.right() {
            continue;
        }
        let sr = Rect::new(x, strips_r.y, sw, strips_r.h);
        let meter = ed.track_meter.get(ti).copied().unwrap_or([0.0; 2]);
        // A level point in effect at the playhead: the fader shows and edits it.
        let point = ed.level_point_at(ti, ed.program.position);
        let t = &mut ed.tracks[ti];
        // Silenced by another track's solo: shown as muted.
        let muted = !t.enabled || (any_solo && !t.solo);
        let (name, label, color, solo) = (t.name.clone(), t.label.clone(), t.color, t.solo);
        let label = if point.is_some() { format!("{label} (point)") } else { label };
        // Ducked at the playhead: how far down right now.
        let pos = ed.program.position;
        let duck = t.ducks.iter().map(|d| d.gain(pos)).product::<f32>();
        let label = if duck < 0.999 { format!("{label} (zone {:+.0} dB)", 20.0 * duck.max(1e-5).log10()) } else { label };
        let mut pv = point.map(|i| t.levels[i].1);
        let vol: &mut f32 = match pv.as_mut() {
            Some(v) => v,
            None => &mut t.volume,
        };
        let o = strip(ui, ti, sr, color, &name, &label, StripVals { volume: vol, pan: Some(&mut t.pan), muted, solo: Some(solo), meter, max_db: FADER_MAX_DB, reset: 1.0, percent: false });
        if let (Some(i), Some(v)) = (point, pv) {
            t.levels[i].1 = v;
        }
        if duck < 0.999 {
            ui.tip(sr, "A volume zone changes this channel's level at the playhead; the fader is the level outside it");
        } else if point.is_some() {
            ui.tip(sr, "Following a level point at the playhead: the fader changes that point's level");
        }
        if o.toggle_mute {
            t.enabled = !t.enabled;
        }
        if o.toggle_solo {
            t.solo = !t.solo;
        }
    }
    if shade {
        for i in 0..6 {
            ui.c.fill_rect(Rect::new(strips_r.x + i * s, strips_r.y, s, strips_r.h), with_alpha(th.panel, (150 - i * 25).max(0) as u8));
        }
    }
    ui.c.pop_clip();
    if max_scroll > 0 && bar_r.w > 0 {
        ui.c.fill_round_rect(bar_r.shrink_xy(0, s), 2 * s, th.button);
        let tw = ((bar_r.w as i64 * tracks_r.w as i64 / content as i64) as i32).max(10 * s).min(bar_r.w);
        let b = ui.behave(id("mx-scroll"), bar_r);
        let tx0 = bar_r.x + ((bar_r.w - tw) as i64 * ed.mixer_scroll as i64 / max_scroll as i64) as i32;
        if b.held && bar_r.w > tw {
            // Grab the thumb where it was pressed (a press beside it centres it there).
            if ui.inp.pressed[0] {
                let on = ui.inp.mx >= tx0 && ui.inp.mx < tx0 + tw;
                ui.st.bar_drag = Some((id("mx-scroll"), ui.inp.mx, if on { ed.mixer_scroll } else { (((ui.inp.mx - bar_r.x - tw / 2) as f32 / (bar_r.w - tw) as f32).clamp(0.0, 1.0) * max_scroll as f32) as i32 }));
            }
            if let Some((_, x0, s0)) = ui.st.bar_drag.filter(|d| d.0 == id("mx-scroll")) {
                let d = ((ui.inp.mx - x0) as i64 * max_scroll as i64 / (bar_r.w - tw).max(1) as i64) as i32;
                ed.mixer_scroll = (s0 + d).clamp(0, max_scroll);
            }
        } else if ui.st.bar_drag.is_some_and(|d| d.0 == id("mx-scroll")) {
            ui.st.bar_drag = None;
        }
        let tx = bar_r.x + ((bar_r.w - tw) as i64 * ed.mixer_scroll as i64 / max_scroll as i64) as i32;
        let thumb = Rect::new(tx, bar_r.y + s, tw, bar_r.h - 2 * s);
        ui.c.fill_round_rect(thumb, 2 * s, if b.held || b.hovered { th.text_dim } else { th.text_faint });
    }
}

#[cfg(test)]
mod tests {
    //! The timeline panel driven headlessly: simulated mouse input through
    //! the real UI code onto an off-screen canvas.
    use super::*;
    use crate::app::editor::tests_support::add;
    use crate::app::timeline_draw::{lanes_rect, row_heights, timeline, Geo};
    use crate::gfx::Canvas;
    use crate::platform::Mods;
    use crate::ui::theme::DARK;
    use crate::ui::{Input, Metrics, UiState};

    struct Harness {
        canvas: Canvas,
        inp: Input,
        st: UiState,
        ed: Editor,
        r: Rect,
        notes: Vec<String>,
    }

    /// Effects has three fields, Video, Audio and Colour, left to right.
    #[test]
    fn effects_has_video_audio_and_colour() {
        let mut h = Harness::new();
        let mut seen = Vec::new();
        for k in 0..3 {
            for down in [true, false] {
                h.at(50 + 100 * k, 14);
                h.inp.down[0] = down;
                h.inp.pressed[0] = down;
                h.inp.released[0] = !down;
                let mut ui = Ui { c: &mut h.canvas, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                crate::app::effects_panel::panel(&mut ui, &mut h.ed, Rect::new(0, 0, 320, 400), &mut Vec::new());
                if !down {
                    h.st.active = 0;
                }
                h.inp.end_frame();
            }
            seen.push(h.ed.fx_tab);
        }
        assert_eq!(seen, [0, crate::app::effects_panel::FX_AUDIO, 1]);
    }

    /// Media held over the timeline shows where it lands the whole time; let
    /// go, it lands there. On a locked channel it is refused and nothing changes.
    #[test]
    fn a_drag_shows_where_it_lands() {
        let mut h = Harness::new();
        h.ed.add_ask = false;
        h.ed.snapping = false;
        let m = add(&mut h.ed, 2, 3.0);
        h.hold_media(m, 3.0, 0);
        let l = h.ed.landing.clone().expect("shown").1;
        assert!(l.ok && (l.at - 4.0).abs() < 1e-9, "the clip's nearer edge, not the pointer: {}", l.at);
        assert_eq!(l.ghosts.len(), 3, "picture and both sounds");
        assert_eq!(h.ed.clips.len(), 4, "only shown");
        h.hold_media(m, 14.0, 0);
        assert!((h.ed.landing.clone().unwrap().1.at - 14.0).abs() < 0.05, "follows the pointer");
        h.inp.down[0] = false;
        h.inp.released[0] = true;
        h.frame();
        assert_eq!(h.ed.clips.len(), 7);
        assert!(h.ed.landing.is_none() && h.ed.media_drag.is_none());
        let text = h.ed.project_text(None, false);
        h.ed.tracks[0].locked = true;
        let locked = h.ed.project_text(None, false);
        h.hold_media(m, 25.0, 0);
        assert!(!h.ed.landing.clone().unwrap().1.ok);
        h.inp.down[0] = false;
        h.inp.released[0] = true;
        h.frame();
        assert_eq!(h.ed.project_text(None, false), locked);
        assert_ne!(text, locked);
        assert!(h.notes.last().unwrap().contains("locked"), "{:?}", h.notes);
    }

    /// Every panel draws without panicking at any size (tiny, narrow, wide,
    /// tall, high-DPI scale), with areas, highlights and captions present.
    #[test]
    fn every_panel_draws_at_any_size() {
        let mut h = Harness::new();
        h.ed.add_area(1.0, 2.0, crate::app::editor::areas::MarkKind::Quiet, "", true);
        h.ed.add_area(7.0, 8.5, crate::app::editor::areas::MarkKind::Review, "", false);
        h.ed.add_caption(0.5, "hello");
        let sizes = [(1, 1), (2, 2), (20, 15), (40, 30), (90, 400), (120, 80), (300, 600), (288, 500), (800, 60), (1600, 900)];
        for scale in [1, 2] {
            for p in PanelId::ALL {
                for &(w, hh) in &sizes {
                    let mut c = Canvas::new(w, hh);
                    let mut out = Vec::new();
                    for _ in 0..2 {
                        let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(scale), blocked: false };
                        draw(&mut ui, &mut h.ed, p, Rect::new(0, 0, w, hh), &mut out);
                    }
                }
            }
        }
    }

    impl Harness {
        /// Clip A on 0..4 s and clip B on 6..10 s (each video + one audio).
        fn new() -> Self {
            let mut ed = Editor::default();
            let a = add(&mut ed, 1, 4.0);
            let b = add(&mut ed, 1, 4.0);
            ed.insert_media(a, 0.0, None);
            ed.insert_media(b, 6.0, None);
            ed.selected.clear();
            ed.zoom = 20.0;
            let r = Rect::new(0, 0, 1200, 400);
            Harness { canvas: Canvas::new(r.w, r.h), inp: Input::default(), st: UiState::default(), ed, r, notes: Vec::new() }
        }
        fn frame(&mut self) {
            let mut out = Vec::new();
            {
                let mut ui = Ui { c: &mut self.canvas, inp: &self.inp, st: &mut self.st, th: &DARK, m: Metrics::new(1), blocked: false };
                timeline(&mut ui, &mut self.ed, self.r, &mut out);
            }
            for a in out {
                if let Action::Notify(n) = a {
                    self.notes.push(n);
                }
            }
            if self.inp.released[0] {
                self.st.active = 0;
            }
            self.inp.end_frame();
        }
        fn x(&self, t: f64) -> i32 {
            let m = Metrics::new(1);
            m.track_header_w + (t * 20.0).round() as i32
        }
        /// Middle of the row of track `track` (same layout code as the panel).
        fn y(&self, track: usize) -> i32 {
            let m = Metrics::new(1);
            let (hv, ha) = row_heights(&m, 1.0);
            Geo::new(&self.ed, lanes_rect(self.r, &m), 1, hv, ha, self.ed.vscroll).row(track).unwrap().0.cy()
        }
        fn at(&mut self, x: i32, y: i32) {
            self.inp.mx = x;
            self.inp.my = y;
            self.inp.inside = true;
        }
        fn drag(&mut self, from: (i32, i32), to: (i32, i32), button: usize, mods: Mods) {
            self.inp.mods = mods;
            self.at(from.0, from.1);
            self.inp.down[button] = true;
            self.inp.pressed[button] = true;
            self.frame();
            self.at((from.0 + to.0) / 2, (from.1 + to.1) / 2);
            self.frame();
            self.at(to.0, to.1);
            self.frame();
            self.inp.down[button] = false;
            self.inp.released[button] = true;
            self.frame();
            self.inp.mods = Mods::default();
        }
        fn click(&mut self, p: (i32, i32)) {
            self.drag(p, p, 0, Mods::default());
        }
        /// Run one timeline frame and return the actions it produced.
        fn frame_actions(&mut self) -> Vec<Action> {
            let mut out = Vec::new();
            {
                let mut ui = Ui { c: &mut self.canvas, inp: &self.inp, st: &mut self.st, th: &DARK, m: Metrics::new(1), blocked: false };
                timeline(&mut ui, &mut self.ed, self.r, &mut out);
            }
            for a in &out {
                if let Action::Notify(n) = a {
                    self.notes.push(n.clone());
                }
            }
            if self.inp.released[0] {
                self.st.active = 0;
            }
            self.inp.end_frame();
            out
        }
        /// The library's drag of `m` held over (t, track) for a frame.
        fn hold_media(&mut self, m: u64, t: f64, track: usize) {
            let p = (self.x(t), self.y(track));
            self.at(p.0, p.1);
            self.inp.down[0] = true;
            self.ed.media_drag = Some(crate::app::editor::MediaDrag { media: vec![m], stream: None, start: (0, 0), active: true });
            self.frame();
        }
        /// Full click (press→release) returning actions from the release frame.
        fn frame_actions_at_click(&mut self, p: (i32, i32)) -> Vec<Action> {
            self.at(p.0, p.1);
            self.inp.down[0] = true;
            self.inp.pressed[0] = true;
            self.frame();
            self.inp.down[0] = false;
            self.inp.released[0] = true;
            self.frame_actions()
        }
        fn canvas_measure(&self, t: &str) -> i32 {
            crate::gfx::font::measure(t, 1)
        }
        fn video(&self, start_near: f64) -> &Clip {
            self.ed.clips.iter().filter(|c| c.kind == TrackKind::Video).min_by(|a, b| (a.start - start_near).abs().total_cmp(&(b.start - start_near).abs())).unwrap()
        }
        fn v1(&self) -> usize {
            self.ed.tracks_of(TrackKind::Video)[0]
        }
    }

    /// Dragging a speed zone's point on the timeline: the point follows the
    /// pointer, the zoned clip keeps its width on screen and the clip after it
    /// stays where it was (the timeline stretches instead), while the edit
    /// itself gets shorter.
    #[test]
    fn dragging_a_zone_point_moves_nothing_else_on_screen() {
        use crate::app::ramp::RampKey;
        let mut h = Harness::new();
        let a = h.video(0.0).id;
        let b = h.video(6.0).id;
        let keys = vec![RampKey { at: 1.0, speed: 1.0 }, RampKey { at: 1.0, speed: 2.0 }, RampKey { at: 3.0, speed: 2.0 }, RampKey { at: 3.0, speed: 1.0 }];
        h.ed.set_ramp(a, keys, "Speed zone");
        h.frame();
        let screen = |h: &Harness, t: f64| h.x(0.0) + (h.ed.time_warp().d(t) * 20.0).round() as i32;
        assert_eq!(screen(&h, h.ed.clip(b).unwrap().start), h.x(6.0), "the next clip stays put");
        assert_eq!(screen(&h, h.ed.clip(a).unwrap().end()), h.x(4.0), "the zoned clip keeps its width");
        // The point at the zone's 2x end (the left half of the step at 3 s), dragged
        // half a second earlier: 2x until 2.5 s, then a ramp back to 1x at 3 s.
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lr = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).row(h.v1()).unwrap().0;
        let (top, hh) = (lr.y + 8, (lr.h - 16).max(8));
        let y2 = top + hh / 2 - (1.0 / 4.0 * (hh as f64 / 2.0)) as i32;
        let from = (h.x(3.0) - 6, y2);
        let to = (h.x(2.5) - 6, y2);
        let shift = Mods { shift: true, ..Default::default() };
        h.at(from.0, from.1);
        h.frame(); // (the pointer over the point first, as a real mouse is)
        h.drag(from, to, 0, shift);
        let c = h.ed.clip(a).unwrap().clone();
        assert!((c.ramp[2].at - 2.5).abs() < 0.06, "the point went where the pointer went: {:?}", c.ramp);
        assert!((c.ramp[2].speed - 2.0).abs() < 1e-9, "Shift keeps its speed");
        let want = 6.0 - 4.0 + (1.0 + 0.75 + 0.5 * 2f64.ln() + 1.0);
        assert!((h.ed.clip(b).unwrap().start - want).abs() < 0.05, "the edit is shorter: {} (want {want})", h.ed.clip(b).unwrap().start);
        assert_eq!(screen(&h, h.ed.clip(b).unwrap().start), h.x(6.0), "the next clip still stays put on screen");
        assert_eq!(screen(&h, c.end()), h.x(4.0));
    }

    /// One frame of the mixer panel.
    fn mixer_frame(h: &mut Harness) {
        {
            let mut ui = Ui { c: &mut h.canvas, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            meters(&mut ui, &mut h.ed, h.r);
        }
        if h.inp.released[0] {
            h.st.active = 0;
        }
        h.inp.end_frame();
    }

    #[test]
    fn mixer_strips_control_each_audio_track() {
        let mut h = Harness::new();
        h.r = Rect::new(0, 0, 600, 300);
        let a = h.ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        let m = Metrics::new(1);
        let x0 = m.pad + STRIP_W + 8; // first audio strip (after the Master and its gap)
        let fx = x0 + 34; // fader column
        // Drag the first strip's fader to the bottom: silence.
        h.at(fx, 150);
        h.inp.down[0] = true;
        h.inp.pressed[0] = true;
        mixer_frame(&mut h);
        h.at(fx, 299);
        mixer_frame(&mut h);
        h.inp.down[0] = false;
        h.inp.released[0] = true;
        mixer_frame(&mut h);
        assert_eq!(h.ed.tracks[a].volume, 0.0);
        assert_eq!(h.ed.track_gains()[a], [0.0, 0.0]);
        // Right-click resets to 0 dB.
        h.at(fx, 150);
        h.inp.pressed[1] = true;
        mixer_frame(&mut h);
        assert_eq!(h.ed.tracks[a].volume, 1.0);
        // Pan fully right: left gain 0, right gain 1.
        let rh = m.text_h() + 4;
        let pan_y = 6 + rh + rh - 2 + (rh + 2) / 2 + m.pad;
        h.at(x0 + 14, pan_y);
        h.inp.down[0] = true;
        h.inp.pressed[0] = true;
        mixer_frame(&mut h);
        h.at(x0 + STRIP_W - 1, pan_y);
        mixer_frame(&mut h);
        h.inp.down[0] = false;
        h.inp.released[0] = true;
        mixer_frame(&mut h);
        assert_eq!(h.ed.tracks[a].pan, 1.0);
        assert_eq!(h.ed.track_gains()[a], [0.0, 1.0]);
        // Mute (M) and solo (S) buttons at the bottom of the strip.
        let by = 300 - m.pad - 4 - rh / 2;
        for (x, _) in [(x0 + 12, "M"), (x0 + STRIP_W - 12, "S")] {
            h.at(x, by);
            h.inp.down[0] = true;
            h.inp.pressed[0] = true;
            mixer_frame(&mut h);
            h.inp.down[0] = false;
            h.inp.released[0] = true;
            mixer_frame(&mut h);
        }
        assert!(!h.ed.tracks[a].enabled);
        assert!(h.ed.tracks[a].solo);
        // Other tracks untouched.
        for (i, t) in h.ed.tracks.iter().enumerate().filter(|(i, _)| *i != a) {
            assert_eq!((t.volume, t.pan, t.solo), (1.0, 0.0, false), "track {i}");
        }
        // The Master (left): right-click goes back to the playback level from Preferences.
        h.ed.volume = 0.3;
        h.ed.volume_default = 0.65;
        h.at(m.pad + 34, 150);
        h.inp.pressed[1] = true;
        mixer_frame(&mut h);
        assert_eq!(h.ed.volume, 0.65);
        // Its fader is in percent: one wheel notch is 1 %.
        h.at(m.pad + 34, 150);
        h.inp.wheel = 1.0;
        mixer_frame(&mut h);
        assert!((h.ed.volume - 0.66).abs() < 1e-4, "{}", h.ed.volume);
    }

    fn r3(v: f64) -> f64 {
        (v * 1000.0).round() / 1000.0
    }

    #[test]
    fn dragging_a_clip_edge_trims_it_and_its_linked_audio() {
        let mut h = Harness::new();
        let (y, x4, x3) = (h.y(h.v1()), h.x(4.0), h.x(3.0));
        h.drag((x4 - 2, y), (x3 - 2, y), 0, Mods::default());
        let a = h.video(0.0);
        assert_eq!(r3(a.dur), 3.0, "{:?}", h.notes);
        let audio = h.ed.clips.iter().find(|c| c.kind == TrackKind::Audio && c.link == a.link).unwrap();
        assert_eq!(r3(audio.dur), 3.0, "linked audio trimmed too");
        assert!(h.ed.undo().is_some());
        assert_eq!(r3(h.video(0.0).dur), 4.0);
    }

    #[test]
    fn dragging_a_clip_moves_it_but_never_onto_another() {
        let mut h = Harness::new();
        let y = h.y(h.v1());
        h.drag((h.x(8.0), y), (h.x(7.0), y), 0, Mods::default());
        assert_eq!(r3(h.video(6.0).start), 5.0);
        // onto clip A: stays at the last place that fitted
        h.drag((h.x(7.0), y), (h.x(2.0), y), 0, Mods::default());
        assert!(h.video(5.0).start >= 4.0 - 1e-9, "no overlap: {}", h.video(5.0).start);
    }

    #[test]
    fn red_x_closes_a_gap() {
        let mut h = Harness::new();
        h.frame();
        let y = h.y(h.v1());
        h.click((h.x(5.0), y));
        assert_eq!(r3(h.video(6.0).start), 4.0, "{:?}", h.notes);
    }

    #[test]
    fn box_select_and_alt_slip() {
        let mut h = Harness::new();
        let y = h.y(h.v1());
        // box from empty space (in the gap, above the X) across clip B
        h.drag((h.x(4.5), y - 12), (h.x(9.0), y + 4), 0, Mods::default());
        let b = h.video(6.0).clone();
        assert!(h.ed.selected.contains(&b.id), "box selected B");
        assert_eq!(h.ed.selected.len(), 2, "whole group");
        // trim B's start by 1 s, then Alt-drag slips its footage
        h.drag((h.x(6.0) + 2, y), (h.x(7.0) + 2, y), 0, Mods::default());
        let b = h.video(7.0).clone();
        assert_eq!((r3(b.start), r3(b.in_point)), (7.0, 1.0));
        // B shows the last 3 s of its 4 s footage: it can only slip to earlier footage
        h.drag((h.x(8.0), y), (h.x(8.5), y), 0, Mods { alt: true, ..Default::default() });
        let b2 = h.video(7.0);
        assert_eq!((r3(b2.start), r3(b2.in_point)), (7.0, 0.5), "slip moves the footage, not the clip");
        h.drag((h.x(8.0), y), (h.x(6.0), y), 0, Mods { alt: true, ..Default::default() });
        assert_eq!(r3(h.video(7.0).in_point), 1.0, "limited by the end of the footage");
    }

    #[test]
    fn alt_edge_ripples_and_ctrl_cut_rolls() {
        let mut h = Harness::new();
        let y = h.y(h.v1());
        // Alt + A's end: ripple trim 1 s shorter, B follows (6 -> 5)
        h.drag((h.x(4.0) - 2, y), (h.x(3.0) - 2, y), 0, Mods { alt: true, ..Default::default() });
        assert_eq!((r3(h.video(0.0).end()), r3(h.video(5.0).start)), (3.0, 5.0));
        // close the gap: A 0..3 touches B 3..7; trim B's start in by 1 s (B 4..7,
        // footage from 1 s) and close again so the cut has room both ways
        h.click((h.x(4.0), y));
        h.drag((h.x(3.0) + 2, y), (h.x(4.0) + 2, y), 0, Mods::default());
        h.click((h.x(3.5), y));
        assert_eq!((r3(h.video(0.0).end()), r3(h.video(3.5).start)), (3.0, 3.0), "{:?}", h.notes);
        // Ctrl on the cut: roll it 0.5 s left; A shorter, B longer, nothing else moves
        h.drag((h.x(3.0) + 2, y), (h.x(2.5) + 2, y), 0, Mods { ctrl: true, ..Default::default() });
        let (a, b) = (h.video(0.0).clone(), h.video(3.0).clone());
        assert_eq!((r3(a.end()), r3(b.start), r3(b.end()), r3(b.in_point)), (2.5, 2.5, 6.0, 0.5), "{:?}", h.notes);
    }

    #[test]
    fn video_and_audio_sections_scroll_on_their_own() {
        let mut h = Harness::new();
        h.ed.add_track(TrackKind::Video, "");
        for _ in 0..8 {
            h.ed.add_track(TrackKind::Audio, "");
        }
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lanes = lanes_rect(h.r, &m);
        let g = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        assert_eq!(g.sec[0].h, 2 * hv, "the video rows fit in half: they all show");
        assert!(g.max_v[1] > 0 && g.max_v[0] == 0, "only the audio section scrolls");
        // wheel over the audio rows scrolls them only
        let ay = g.sec[1].y + 10;
        h.at(h.x(1.0), ay);
        h.inp.wheel = -2.0;
        h.frame();
        h.inp.wheel = 0.0;
        assert!(h.ed.vscroll[1] > 0 && h.ed.vscroll[0] == 0, "{:?}", h.ed.vscroll);
        // dragging the audio scroll bar down scrolls further
        let before = h.ed.vscroll[1];
        let bar_x = g.sec[1].right() - 5;
        // centre of the thumb (same maths as scroll_bar)
        let len = g.sec[1].h - 2;
        let (max, view) = (g.max_v[1] as f64, g.sec[1].h as f64);
        let tl = ((len as f64 * view / (max + view)) as i32).clamp(16, len);
        let tp = ((len - tl) as f64 * (before as f64 / max)).round() as i32;
        let thumb_y = g.sec[1].y + 1 + tp + tl / 2;
        h.drag((bar_x, thumb_y), (bar_x, thumb_y + 40), 0, Mods::default());
        assert!(h.ed.vscroll[1] > before, "{} -> {}", before, h.ed.vscroll[1]);
        // the horizontal bar: click near its right end jumps later in time
        h.ed.zoom = 200.0;
        h.frame();
        let hb_y = lanes.bottom() + 6;
        h.click((lanes.right() - 40, hb_y)); // right end of the time bar (left of the zoom corner)
        assert!(h.ed.scroll > 1.0, "scroll {}", h.ed.scroll);
    }

    #[test]
    fn divider_zoom_corner_and_add_track_buttons() {
        let mut h = Harness::new();
        h.ed.add_track(TrackKind::Video, "");
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lanes = lanes_rect(h.r, &m);
        let g = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        // drag the divider up by 40 px: the video section shrinks by 40
        let dy = g.divider.cy();
        h.drag((lanes.x + 200, dy), (lanes.x + 200, dy - 40), 0, Mods::default());
        let g2 = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        assert!(h.ed.tl_split.is_some());
        assert!((g2.sec[0].h - (g.sec[0].h - 40)).abs() <= 2, "{} -> {}", g.sec[0].h, g2.sec[0].h);
        // zoom corner: hover opens - / + / Fit; + zooms in, nothing gets selected
        let z0 = h.ed.zoom;
        let zc = 22;
        let corner = (lanes.right() - zc / 2, lanes.bottom() + 12 - zc / 2 + 4);
        h.at(corner.0, corner.1);
        h.frame();
        let bw = 26;
        let fit_w = h.canvas_measure("Fit") + 14;
        let pw = 2 * bw + fit_w + 16;
        let pop_x = lanes.right() - zc - pw - 4;
        let plus = (pop_x + 4 + bw + 4 + bw / 2, lanes.bottom() + 12 - bw / 2 - 4);
        h.click(plus);
        assert!(h.ed.zoom > z0 * 1.4, "zoom {z0} -> {}", h.ed.zoom);
        assert!(h.ed.selected.is_empty(), "clicking the zoom buttons must not box-select");
        // Fit: the whole edit (0..10 s) fills the lanes
        let fit = (pop_x + 4 + 2 * (bw + 4) + fit_w / 2, plus.1);
        h.at(corner.0, corner.1);
        h.frame();
        h.click(fit);
        let px_per_s = h.ed.zoom;
        assert!((px_per_s * 10.0 * 1.03 - lanes.w as f64).abs() < 2.0, "fit zoom {px_per_s}");
        // +V / +A beside the ruler
        let n = h.ed.tracks.len();
        let corner_y = m.row_h + 2 * m.pad + m.ruler_h / 2;
        h.click((4 + 8, corner_y));
        assert_eq!(h.ed.tracks.len(), n + 1);
        assert_eq!(h.ed.tracks.iter().filter(|t| t.kind == TrackKind::Video).count(), 3);
    }

    #[test]
    fn horizontal_scroll_direction_follows_the_preference() {
        let mut h = Harness::new();
        h.ed.zoom = 200.0;
        h.ed.scroll = 3.0;
        let y = h.y(h.v1());
        let shift = Mods { shift: true, ..Default::default() };
        let step = |h: &mut Harness| {
            let before = h.ed.scroll;
            h.at(h.x(0.0) + 50, y);
            h.inp.mods = shift;
            h.inp.wheel = -1.0; // wheel down
            h.frame();
            h.inp.wheel = 0.0;
            h.inp.mods = Mods::default();
            h.ed.scroll - before
        };
        let normal = step(&mut h);
        h.ed.scroll = 3.0;
        h.ed.view.invert_h = true;
        let inverted = step(&mut h);
        assert!(normal != 0.0 && inverted != 0.0);
        assert!(normal.signum() != inverted.signum(), "{normal} vs {inverted}");
        assert!(normal < 0.0, "default: wheel down scrolls back in time (flipped from before)");
    }

    #[test]
    fn middle_drag_moves_the_chain() {
        let mut h = Harness::new();
        let y = h.y(h.v1());
        // close the gap so A and B touch, then middle-drag A: B comes along
        h.click((h.x(5.0), y));
        h.drag((h.x(2.0), y), (h.x(3.0), y), 2, Mods::default());
        assert_eq!((r3(h.video(1.0).start), r3(h.video(5.0).start)), (1.0, 5.0));
    }

    /// Where the area / cut banners sit: centre of the cut/quiet/review row
    /// (last row of the Areas bar when only areas are present).
    fn strip_y(h: &Harness) -> i32 {
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let g = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert!(g.bar.h > 0, "Areas bar should appear when there are areas");
        // Only the areas row (18 px + 2 pad top in s=1): centre of that row.
        g.bar.y + 2 + 18 / 2
    }

    #[test]
    fn transitions_select_and_their_sides_change_the_length() {
        let mut h = Harness::new();
        let b = h.video(6.0).id;
        for c in h.ed.clips.iter_mut().filter(|c| c.id == b) {
            c.tin = Some(crate::app::transitions::Transition { kind: "dissolve".into(), dur: 1.0, ..Default::default() });
        }
        h.frame();
        let v1 = h.v1();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lr = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).row(v1).unwrap().0;
        let y = lr.y + lr.h / 4;
        let st = h.ed.clip(b).unwrap().start;
        let joined = h.ed.clips.iter().any(|c| c.track == v1 && c.id != b && (c.end() - st).abs() < 1e-6);
        // Centred on a cut, or starting at a lone clip edge.
        let (mid, right, want) = if joined { (st, st + 0.5, 2.0) } else { (st + 0.5, st + 1.0, 1.5) };
        // Click the middle of the mark: selected (not the clip).
        h.click((h.x(mid), y));
        assert_eq!(h.ed.tr_sel, Some((b, true)));
        // Drag its right side 0.5 s further.
        let to = right + 0.5;
        h.drag((h.x(right), y), (h.x(to), y), 0, Mods::default());
        let d = h.ed.clip(b).unwrap().tin.as_ref().unwrap().dur;
        assert!((d - want).abs() < 0.11, "length {d}, joined {joined}");
    }

    #[test]
    fn fade_bumpers_drag_and_the_fades_box_keeps_a_preset() {
        let mut h = Harness::new();
        let a = h.ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        let mut cs: Vec<Clip> = h.ed.clips.iter().filter(|c| c.track == a).cloned().collect();
        cs.sort_by(|x, y| x.start.total_cmp(&y.start));
        let (c, c2) = (cs[0].clone(), cs[1].clone());
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lr = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).row(a).unwrap().0;
        let y = lr.y + 7;
        // Drag the fade-in bumper 1 s in.
        h.drag((h.x(c.start) + 5, y), (h.x(c.start + 1.0), y), 0, Mods::default());
        let got = h.ed.clips.iter().find(|x| x.id == c.id).unwrap().afx.fade_in;
        assert!((got - 1.0).abs() < 0.1, "fade in {got}");
        // A click on a fade-less clip's bumper opens the box with the preset applied.
        h.ed.fade_preset = crate::app::fades::FadePreset { fade_in: 0.3, fade_out: 0.7, curve: 2 };
        h.click((h.x(c2.start) + 5, y));
        assert!(h.ed.fade_box.is_some(), "the Fades box opened");
        let fx = h.ed.clips.iter().find(|x| x.id == c2.id).unwrap().afx.clone();
        assert_eq!((fx.fade_in, fx.fade_out, fx.fade_curve), (0.3, 0.7, 2));
        // Change the curve in the box, then click elsewhere: kept, and it's the new preset.
        h.ed.clips.iter_mut().find(|x| x.id == c2.id).unwrap().afx.fade_curve = 3;
        let mut canvas = Canvas::new(h.r.w, h.r.h);
        h.inp.pressed[0] = false;
        {
            let mut ui = Ui { c: &mut canvas, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            assert!(!crate::app::fades::draw_fade_box(&mut ui, &mut h.ed));
        }
        h.inp.mx = 2;
        h.inp.my = 2;
        h.inp.pressed[0] = true;
        {
            let mut ui = Ui { c: &mut canvas, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            assert!(crate::app::fades::draw_fade_box(&mut ui, &mut h.ed), "clicking elsewhere closes it");
        }
        h.inp.pressed[0] = false;
        assert!(h.ed.fade_box.is_none());
        assert_eq!(h.ed.fade_preset, crate::app::fades::FadePreset { fade_in: 0.3, fade_out: 0.7, curve: 3 });
        // One undo step takes the box's fades back off.
        h.ed.undo();
        assert_eq!(h.ed.clips.iter().find(|x| x.id == c2.id).unwrap().afx.fade_in, 0.0);
    }

    #[test]
    fn duck_handles_set_length_level_and_fades() {
        let mut h = Harness::new();
        let a = h.ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        h.ed.add_duck(a, 1.0, 4.0, -12.0);
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lr = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).row(a).unwrap().0;
        let (top, hh) = (lr.y + 14, lr.h - 18);
        let y_of = |db: f32| top + ((ZONE_MAX_DB - db) / ZONE_SPAN * hh as f32) as i32;
        // The level handle (middle of the floor): drag it down to about -24 dB.
        let d = h.ed.tracks[a].ducks[0];
        let mid = (h.x(d.start + d.fade_in) + h.x(d.end - d.fade_out)) / 2;
        h.drag((mid, y_of(-12.0)), (mid, y_of(-24.0)), 0, Mods::default());
        assert!((h.ed.tracks[a].ducks[0].db + 24.0).abs() < 1.5, "{:?}", h.ed.tracks[a].ducks[0]);
        // The end handle (top right corner): out to 5 s.
        h.drag((h.x(4.0), top + 1), (h.x(5.0), top + 1), 0, Mods::default());
        assert!((h.ed.tracks[a].ducks[0].end - 5.0).abs() < 0.1, "{:?}", h.ed.tracks[a].ducks[0]);
        // With Ctrl the start handle is the fade in, on the floor: a 1 s fade.
        let d = h.ed.tracks[a].ducks[0];
        let yf = y_of(d.db);
        h.drag((h.x(d.start + d.fade_in), yf), (h.x(2.0), yf), 0, Mods { ctrl: true, ..Mods::default() });
        let d = h.ed.tracks[a].ducks[0];
        assert!((d.fade_in - 1.0).abs() < 0.1 && (d.start - 1.0).abs() < 1e-6, "{d:?}");
        // The mixer follows: halfway down the fade, then the floor.
        let mix = &h.ed.track_mixes(false)[a];
        let low = 10f32.powf(d.db / 20.0);
        assert!((mix.level(1.5) - (1.0 + (low - 1.0) * 0.5)).abs() < 0.02, "{}", mix.level(1.5));
        assert!((mix.level(3.0) - low).abs() < 0.01);
        assert_eq!(mix.level(5.5), 1.0);
        // Right-click a handle: its options menu (not deleted); Delete there removes it.
        let mid = (h.x(d.start + d.fade_in) + h.x(d.end - d.fade_out)) / 2;
        h.drag((mid, yf), (mid, yf), 1, Mods::default());
        assert_eq!(h.ed.tracks[a].ducks.len(), 1, "right-click doesn't delete");
        assert!(matches!(h.ed.zone_menu, Some((_, _, t, 0)) if t == a), "its menu opens");
        // Pick Delete (the menu's last row).
        let (ax, ay) = (h.ed.zone_menu.unwrap().0, h.ed.zone_menu.unwrap().1);
        let mut picked = false;
        for y in (ay..ay + 400).step_by(4) {
            h.at(ax + 30, y);
            h.inp.pressed[0] = true;
            h.inp.down[0] = true;
            {
                let mut ui = Ui { c: &mut h.canvas, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                crate::app::timeline_popups::draw_zone_menu(&mut ui, &mut h.ed);
            }
            h.inp.pressed[0] = false;
            h.inp.down[0] = false;
            h.inp.released[0] = true;
            {
                let mut ui = Ui { c: &mut h.canvas, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                crate::app::timeline_popups::draw_zone_menu(&mut ui, &mut h.ed);
            }
            h.st.active = 0;
            h.inp.end_frame();
            if h.ed.tracks[a].ducks.is_empty() {
                picked = true;
                break;
            }
            if h.ed.zone_menu.is_none() {
                h.ed.zone_menu = Some((ax, ay, a, 0));
            }
        }
        assert!(picked, "Delete in the menu removes it");
        h.ed.undo();
        assert_eq!(h.ed.tracks[a].ducks.len(), 1);
    }

    #[test]
    fn area_strips_toggle_move_and_delete() {
        use crate::app::editor::areas::{Area, MarkKind};
        let mut h = Harness::new();
        h.ed.areas.push(Area { id: 0, start: 1.0, end: 3.0, remove: true, kind: MarkKind::Cut, label: String::new(), edited: true, tr: None });
        h.frame();
        let y = strip_y(&h);
        // Click: the flag opens (kept).
        h.click((h.x(1.5), y));
        assert!(!h.ed.areas[0].remove, "click opens the flag");
        let undo_before = h.ed.history.len();
        // A plain drag on the middle leaves it where it is (and as it is).
        h.drag((h.x(1.5), y), (h.x(2.5), y), 0, Mods::default());
        assert!((h.ed.areas[0].start - 1.0).abs() < 1e-6, "moved without Ctrl: {:?}", h.ed.areas[0]);
        assert!(!h.ed.areas[0].remove, "a drag doesn't toggle");
        assert_eq!(h.ed.history.len(), undo_before);
        // Ctrl + drag the middle: it moves (1 s right) as one undo step, still open.
        h.drag((h.x(1.5), y), (h.x(2.5), y), 0, Mods { ctrl: true, ..Mods::default() });
        assert!((h.ed.areas[0].start - 2.0).abs() < 1e-6 && (h.ed.areas[0].end - 4.0).abs() < 1e-6, "{:?}", h.ed.areas[0]);
        assert!(!h.ed.areas[0].remove, "a drag doesn't toggle");
        assert_eq!(h.ed.history.len(), undo_before + 1);
        // Size handles are always live: a plain drag on the end changes time.
        h.drag((h.x(4.0), y), (h.x(5.0), y), 0, Mods::default());
        assert!((h.ed.areas[0].end - 5.0).abs() < 1e-6, "end handle without Ctrl: {:?}", h.ed.areas[0]);
        // Alt+click: selected for the Inspector, not toggled.
        let open = h.ed.areas[0].remove;
        h.drag((h.x(3.0), y), (h.x(3.0), y), 0, Mods { alt: true, ..Mods::default() });
        assert_eq!(h.ed.selected_area(), Some(0));
        assert_eq!(h.ed.areas[0].remove, open, "Alt+click doesn't toggle");
        // Its time changed from the Inspector stays the same selected area.
        assert_eq!(h.ed.set_area_span(0, 2.0, 5.5), Some(0));
        assert_eq!(h.ed.selected_area(), Some(0));
        assert!((h.ed.areas[0].end - 5.5).abs() < 0.05);
        h.ed.set_area_span(0, 2.0, 5.0);
        // A plain click elsewhere on the timeline lets go of it.
        h.click((h.x(9.0), h.y(h.v1())));
        assert_eq!(h.ed.selected_area(), None);
        // The bin deletes it.
        h.click((h.x(5.0) - 4 - 8, y));
        assert!(h.ed.areas.is_empty(), "{:?}", h.ed.areas);
        // The clips never moved.
        assert_eq!(h.video(0.0).start, 0.0);
        assert_eq!(h.video(6.0).start, 6.0);
    }

    #[test]
    fn ripple_tool_moves_the_end_from_anywhere_and_duck_tool_ducks() {
        let mut h = Harness::new();
        let v1 = h.v1();
        // Ripple: pressed near the clip's START, it still ripples its end.
        h.ed.tool = Tool::Ripple;
        h.drag((h.x(1.3), h.y(v1)), (h.x(0.3), h.y(v1)), 0, Mods::default());
        assert!((h.video(0.0).dur - 3.0).abs() < 0.06, "end moved back 1 s: {}", h.video(0.0).dur);
        assert_eq!(h.video(0.0).start, 0.0, "the start stays");
        assert!((h.video(5.0).start - 5.0).abs() < 0.06, "the next clip followed: {}", h.video(5.0).start);
        // Duck: drag across the audio track.
        let a = h.ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        h.ed.tool = Tool::Duck;
        h.drag((h.x(1.0), h.y(a)), (h.x(3.0), h.y(a)), 0, Mods::default());
        let m = &h.ed.track_mixes(false)[a];
        assert!(m.level(2.0) < 0.3, "ducked: {}", m.level(2.0));
        assert_eq!(m.level(3.5), 1.0, "back after");
    }

    #[test]
    fn track_right_click_adds_level_points_the_mixer_follows() {
        let mut h = Harness::new();
        let a = h.ed.tracks.iter().position(|t| t.kind == TrackKind::Audio).unwrap();
        // Right-click an empty part of the audio track (between the clips).
        h.at(h.x(5.0), h.y(a));
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        let (_, _, tr, t) = h.ed.lane_menu.expect("track menu open");
        assert_eq!(tr, a);
        h.ed.lane_menu = None;
        h.ed.duck_level(tr, t, 2.0, -12.0);
        let m = &h.ed.track_mixes(false)[a];
        assert!((m.level(t + 1.0) - 0.251).abs() < 0.01, "{}", m.level(t + 1.0));
        assert_eq!(m.level(t + 3.0), 1.0, "back to the fader after the duck");
        // The mixer fader edits the point in effect at the playhead.
        h.ed.program.position = t + 1.0;
        assert_eq!(h.ed.level_point_at(a, t + 1.0), Some(0));
        // Undo removes the duck in one step.
        h.ed.undo();
        assert!(h.ed.tracks[a].levels.is_empty());
    }

    #[test]
    fn area_tools_drag_out_areas_and_clips_have_a_menu() {
        use crate::app::editor::areas::MarkKind;
        let mut h = Harness::new();
        let v1 = h.v1();
        h.ed.tool = Tool::Area;
        h.drag((h.x(1.0), h.y(v1)), (h.x(3.0), h.y(v1)), 0, Mods::default());
        assert_eq!(h.ed.areas.len(), 1);
        let q = &h.ed.areas[0];
        assert!((q.start - 1.0).abs() < 1e-6 && (q.end - 3.0).abs() < 1e-6 && q.remove && q.kind == MarkKind::Cut, "{q:?}");
        h.ed.tool = Tool::Suggest;
        h.drag((h.x(7.0), h.y(v1)), (h.x(8.0), h.y(v1)), 0, Mods::default());
        assert_eq!(h.ed.areas.len(), 2);
        assert!(!h.ed.areas[1].remove && h.ed.areas[1].kind == MarkKind::Review);
        assert_eq!(h.video(0.0).dur, 4.0, "marking areas never edits clips");
        // Right-click a clip: its menu, with its group selected.
        h.ed.tool = Tool::Select;
        h.at(h.x(6.5), h.y(v1));
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        let (_, _, cid, _) = h.ed.clip_menu.expect("clip menu open");
        assert_eq!(cid, h.video(6.0).id);
        assert!(h.ed.selected.contains(&cid));
    }

    #[test]
    fn marker_tool_click_and_shift_click() {
        use crate::app::editor::{MarkerKind, Tool};
        // Shift+click on the timeline: a chapter there, its name box open; a click: a marker.
        let mut h = Harness::new();
        h.ed.tool = Tool::Marker;
        let (x, y) = (h.x(5.0), h.y(0));
        h.drag((x, y), (x, y), 0, Mods { shift: true, ..Mods::default() });
        let ch: Vec<f64> = h.ed.markers.iter().filter(|m| m.kind == MarkerKind::Chapter).map(|m| m.t).collect();
        assert_eq!(ch.len(), 2, "Intro at 0:00 and the clicked one: {ch:?}");
        assert!((ch[1] - 5.0).abs() < 0.2, "{ch:?}");
        assert!(h.ed.marker_naming.is_some(), "the name box opens");
        assert_eq!(h.ed.tool, Tool::Select, "used with the mouse: back to Select");
        h.ed.marker_naming = None;
        h.ed.naming_field.focused = false;
        // Alt held: it stays in hand.
        h.ed.tool = Tool::Marker;
        let x = h.x(3.0);
        h.drag((x, y), (x, y), 0, Mods { alt: true, ..Mods::default() });
        assert!(h.ed.markers.iter().any(|m| m.kind == MarkerKind::Editor && (m.t - 3.0).abs() < 0.2));
        assert_eq!(h.ed.tool, Tool::Marker, "Alt keeps it");
        // Preferences say keep tools: it stays, and Alt puts Select back.
        h.ed.tool_keep = true;
        h.click((h.x(8.0), y));
        assert_eq!(h.ed.tool, Tool::Marker);
        h.drag((h.x(9.0), y), (h.x(9.0), y), 0, Mods { alt: true, ..Mods::default() });
        assert_eq!(h.ed.tool, Tool::Select);
        h.ed.tool_keep = false;
        // The Chapter tool: one chapter, its name box open (not closed by the
        // same click), then back to Select.
        (h.ed.tool, h.ed.tool_alt) = (Tool::Marker, true);
        let x = h.x(7.0);
        h.click((x, y));
        assert!(h.ed.marker_naming.is_some() && h.ed.naming_fresh, "the name box opens and stays");
        assert_eq!((h.ed.tool, h.ed.tool_alt), (Tool::Select, false));
    }

    #[test]
    fn a_tools_key_twice_does_its_job_unless_set_off() {
        use crate::app::editor::Tool;
        let mut ed = Editor::default();
        let mut out = Vec::new();
        pick_tool_as(&mut ed, Tool::Razor, false, &mut out);
        pick_tool_as(&mut ed, Tool::Razor, false, &mut out);
        assert!(out.iter().any(|a| matches!(a, Action::Split)), "S S: a cut at the playhead");
        assert_eq!(ed.tool, Tool::Select);
        // Set off (the jobs have keys of their own): the tool just stays in hand.
        ed.tool_twice = false;
        out.clear();
        pick_tool_as(&mut ed, Tool::Razor, false, &mut out);
        pick_tool_as(&mut ed, Tool::Razor, false, &mut out);
        assert!(!out.iter().any(|a| matches!(a, Action::Split)));
        assert_eq!(ed.tool, Tool::Razor);
        // The other variant's key still switches (G then Shift+G).
        pick_tool_as(&mut ed, Tool::Marker, false, &mut out);
        pick_tool_as(&mut ed, Tool::Marker, true, &mut out);
        assert_eq!((ed.tool, ed.tool_alt), (Tool::Marker, true));
    }

    #[test]
    fn every_tool_shows_on_the_pointer_over_the_timeline() {
        use crate::app::editor::Tool;
        use crate::platform::Cursor;
        let all = [Tool::Razor, Tool::Ripple, Tool::Slip, Tool::Area, Tool::Suggest, Tool::Duck, Tool::Highlight, Tool::Shot, Tool::Speed, Tool::Keyframe, Tool::Crop, Tool::Marker];
        for t in all {
            let mut h = Harness::new();
            h.ed.tool = t;
            // Over a clip (the middle of A) and over empty lane.
            for x in [h.x(2.0), h.x(5.0)] {
                let y = h.y(0);
                h.at(x, y);
                h.st.cursor = Cursor::Arrow;
                h.frame();
                assert_eq!(Some(h.st.cursor), hand_cursor(t, false), "{t:?} at x {x}");
            }
        }
        // The Shift variants (Suggest cut, Chapter) have their own, orange-ringed.
        for t in [Tool::Area, Tool::Marker] {
            let mut h = Harness::new();
            (h.ed.tool, h.ed.tool_alt) = (t, true);
            let (x, y) = (h.x(5.0), h.y(0));
            h.at(x, y);
            h.frame();
            assert!(Some(h.st.cursor) == hand_cursor(t, true) && hand_cursor(t, true) != tool_cursor(t), "{t:?}");
        }
        // Select keeps the usual cursors (never a tool badge).
        let mut h = Harness::new();
        let (x, y) = (h.x(5.0), h.y(0));
        h.at(x, y);
        h.st.cursor = Cursor::Arrow;
        h.frame();
        assert!(!matches!(h.st.cursor, Cursor::Tool(_)), "{:?}", h.st.cursor);
    }

    #[test]
    fn captions_lane_times_a_caption_by_its_edge() {
        let mut h = Harness::new();
        h.ed.captions = vec![
            crate::app::captions::Caption { start: 1.0, end: 2.0, text: "one".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            crate::app::captions::Caption { start: 5.0, end: 6.0, text: "two".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
        ];
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, h.ed.view.row_scale);
        let cc = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).cc;
        assert!(cc.h > 0, "the lane shows");
        // Drag the first caption's end from 2 s to 3 s.
        h.drag((h.x(2.0), cc.cy()), (h.x(3.0), cc.cy()), 0, Mods::default());
        assert!((h.ed.captions[0].end - 3.0).abs() < 0.05, "{}", h.ed.captions[0].end);
        assert_eq!(h.ed.captions[0].start, 1.0);
        // Not past the next one.
        h.drag((h.x(3.0), cc.cy()), (h.x(8.0), cc.cy()), 0, Mods::default());
        assert!(h.ed.captions[0].end <= 5.0 + 1e-9);
        // One undo step per drag.
        h.ed.undo();
        assert!((h.ed.captions[0].end - 3.0).abs() < 0.05);
        // Hidden: no height.
        h.ed.cap_timeline = false;
        assert_eq!(Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).cc.h, 0);
    }

    #[test]
    fn timeline_layer_visibility_hides_strip_hits() {
        let mut h = Harness::new();
        let hid = h.ed.add_highlight(1.0, 3.0).expect("highlight");
        let sid = h.ed.add_shot(1.0, 3.0).expect("social");
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let g = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert!(g.bar.h > 0, "Areas bar hosts Socials + Highlights");
        // Overlapping Social + Highlight stagger: Social lane 0, Highlight lane 1 (s=1 → 18 px).
        let shot_y = g.bar.y + 2 + 9;
        let hl_y = g.bar.y + 2 + 18 + 9;
        h.click((h.x(2.0), shot_y));
        assert_eq!(h.ed.shot_sel, Some(sid), "Social strip is clickable when shown");
        h.ed.shot_sel = None;
        h.ed.shot_timeline = false;
        h.frame();
        let g2 = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        // Only highlight remains (lane 0).
        let hl_only_y = g2.bar.y + 2 + 9;
        h.click((h.x(2.0), shot_y));
        assert_eq!(h.ed.shot_sel, None, "hidden Social strip has no hit area");
        h.ed.hl_timeline = true;
        h.frame();
        h.click((h.x(2.0), hl_only_y));
        assert!((h.ed.program.position - 1.0).abs() < 0.2, "highlight click listens from start: {}", h.ed.program.position);
        let _ = hid;
        let _ = hl_y;
        h.ed.program.position = 0.0;
        h.ed.hl_timeline = false;
        h.frame();
        assert_eq!(Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).bar.h, 0, "bar gone when no kinds shown");
        h.click((h.x(2.0), hl_only_y));
        assert!((h.ed.program.position - 1.0).abs() > 0.2, "hidden highlight strip has no hit: {}", h.ed.program.position);
        // Areas chip hides the whole bar even with content.
        h.ed.hl_timeline = true;
        h.ed.shot_timeline = true;
        h.ed.area_timeline = false;
        h.frame();
        assert_eq!(Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).bar.h, 0, "Areas chip off → no bar");
    }

    /// Far-left Bar height only expands / minimizes banner strips (never panels / Captions window).
    #[test]
    fn banner_toggles_minimize_only() {
        let mut h = Harness::new();
        h.ed.add_area(1.0, 3.0, crate::app::editor::areas::MarkKind::Quiet, "", true);
        h.ed.captions = vec![crate::app::captions::Caption {
            start: 1.0,
            end: 2.0,
            text: "hi".into(),
            top: false,
            color: 0,
            check: false, confirmed: false, heard: 0, chan: 0, who: String::new(),
        }];
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lanes = lanes_rect(h.r, &m);
        let g0 = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        assert!(g0.bar.h > Geo::banner_header_h(1), "expanded Areas has content height");
        assert!(g0.cc.h > Geo::banner_header_h(1), "expanded Captions has content height");
        let areas_full = g0.bar.h;
        let cc_full = g0.cc.h;

        h.ed.areas_bar_exp = false;
        h.ed.cap_bar_exp = false;
        let g1 = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        assert_eq!(g1.bar.h, Geo::banner_header_h(1), "minimized Areas keeps header (Bar height visible)");
        assert_eq!(g1.cc.h, Geo::banner_header_h(1), "minimized Captions keeps header (Bar height visible)");
        assert!(g1.bar.h < areas_full && g1.cc.h < cc_full);

        // Click Areas Bar height (headers column, bar y) → expand again.
        let btn = (headers_x_for(&h) + 8, g1.bar.y + g1.bar.h / 2);
        h.click(btn);
        assert!(h.ed.areas_bar_exp, "Areas Bar height grow expands the strip");
        assert!(!h.ed.cap_bar_exp, "Areas Bar height does not touch Captions");

        // Click Captions Bar height → grow captions only.
        let g2 = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        let cc_btn = (headers_x_for(&h) + 8, g2.cc.y + g2.cc.h / 2);
        let acts_cc = h.frame_actions_at_click(cc_btn);
        assert!(h.ed.cap_bar_exp, "Captions Bar height grow expands the Captions bar");
        assert!(h.ed.areas_bar_exp, "Captions Bar height does not collapse Areas");
        assert!(
            !acts_cc.iter().any(|a| matches!(a, Action::TogglePanel(_) | Action::OpenCaptions | Action::ShowCaption(_))),
            "Captions Bar height never opens panels / Captions window / Transcript: {acts_cc:?}"
        );

        // Shrink Areas again and confirm no panel action.
        let g3 = Geo::new(&h.ed, lanes, 1, hv, ha, h.ed.vscroll);
        let acts_ar = h.frame_actions_at_click((headers_x_for(&h) + 8, g3.bar.y + g3.bar.h / 2));
        assert!(!h.ed.areas_bar_exp, "Areas Bar height shrink collapses the strip");
        assert!(
            !acts_ar.iter().any(|a| matches!(a, Action::TogglePanel(_) | Action::OpenCaptions)),
            "Areas Bar height never opens panels or Captions window: {acts_ar:?}"
        );
    }

    /// Shrunk Areas bar still has ranges to draw (thin lines + track marks).
    #[test]
    fn minimized_areas_bar_keeps_range_marks() {
        let mut h = Harness::new();
        h.ed.add_area(1.0, 3.0, crate::app::editor::areas::MarkKind::Quiet, "", true);
        h.ed.add_area(4.0, 5.0, crate::app::editor::areas::MarkKind::Review, "", false);
        h.ed.areas_bar_exp = false;
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let g = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert_eq!(g.bar.h, Geo::banner_header_h(1), "shrunk to header height");
        let items = h.ed.areas_stagger_items();
        assert_eq!(items.len(), 2, "ranges remain while bar height is shrunk");
        assert!(items.iter().any(|i| matches!(i.kind, crate::app::editor::areas::StaggerKind::Quiet)));
        assert!(items.iter().any(|i| matches!(i.kind, crate::app::editor::areas::StaggerKind::Review)));
    }

    /// Double-click an area banner toggles the Areas field only (not Captions).
    #[test]
    fn double_click_area_toggles_areas_field_only() {
        let mut h = Harness::new();
        h.ed.add_area(1.0, 3.0, crate::app::editor::areas::MarkKind::Quiet, "", true);
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let g = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        // Cut/quiet row is the only content row (pad 2 + half of 18).
        let y = g.bar.y + 2 + 9;
        let p = (h.x(2.0), y);
        h.click(p);
        let acts1 = h.frame_actions_at_click(p);
        // Second click soon after (Harness has no wall clock between frames, so
        // seed last_area_click as a recent first click).
        h.ed.last_area_click = Some((0, std::time::Instant::now()));
        let acts = h.frame_actions_at_click(p);
        assert!(
            acts.iter().any(|a| matches!(a, Action::TogglePanel(PanelId::Areas))),
            "double-click opens Areas field: {acts:?} (prior {acts1:?})"
        );
        assert!(
            !acts.iter().any(|a| matches!(a, Action::OpenCaptions | Action::ShowCaption(_))),
            "double-click must not open Captions / Transcript: {acts:?}"
        );
    }

    fn headers_x_for(h: &Harness) -> i32 {
        h.r.x
    }

    #[test]
    fn right_click_on_a_marker_opens_its_menu() {
        let mut h = Harness::new();
        h.ed.add_chapter(5.0);
        let i = h.ed.markers.iter().position(|m| (m.t - 5.0).abs() < 0.1).unwrap();
        h.frame();
        let m = Metrics::new(1);
        let ruler_y = lanes_rect(h.r, &m).y - m.ruler_h / 2;
        // On its flag: the marker's menu.
        h.at(h.x(5.0) + 2, ruler_y);
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        assert_eq!(h.ed.marker_menu.map(|m| m.2), Some(i));
        assert!(h.ed.ruler_menu.is_none());
        // Elsewhere on the ruler: the ruler's own menu.
        h.ed.marker_menu = None;
        h.inp.down[1] = false;
        h.frame();
        h.at(h.x(8.0), ruler_y);
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        assert!(h.ed.marker_menu.is_none() && h.ed.ruler_menu.is_some());
    }

    /// Every panel can go anywhere in the layout: each is drawn alone in a wide,
    /// short strip (where the timeline usually is), a tall narrow column, a small
    /// box and a medium one, and must stay usable (nothing cut off or out of reach).
    #[test]
    fn every_panel_is_usable_in_every_place() {
        let mut problems = Vec::new();
        for (w, h) in [(1400, 190), (270, 860), (420, 260), (900, 600)] {
            for p in PanelId::ALL {
                let mut h0 = Harness::new();
                h0.ed.add_caption(1.0, "Hello and welcome back to the show");
                h0.ed.add_area(4.0, 5.0, crate::app::editor::areas::MarkKind::Quiet, "", true);
                let r = Rect::new(0, 0, w, h);
                let mut canvas = Canvas::new(w, h);
                let mut st = UiState::default();
                let inp = Input::default();
                let mut out = Vec::new();
                // Twice: the first frame measures what the panel holds.
                for frame in 0..2 {
                    if frame == 1 {
                        crate::ui::audit::start();
                    }
                    let mut ui = Ui { c: &mut canvas, inp: &inp, st: &mut st, th: &DARK, m: Metrics::new(1), blocked: false };
                    draw(&mut ui, &mut h0.ed, p, r, &mut out);
                }
                let (widgets, texts) = crate::ui::audit::take();
                for issue in crate::ui::audit::check(&widgets, &texts, r, 1) {
                    problems.push(format!("{} in {w}x{h}: {issue}", p.title()));
                }
            }
        }
        assert!(problems.is_empty(), "{} problem(s):\n{}", problems.len(), problems.join("\n"));
    }

    #[test]
    fn title_right_click_opens_only_the_title_menu() {
        let mut h = Harness::new();
        h.ed.program.position = 1.0;
        let i = h.ed.add_title(crate::app::design::builtin_presets()[0].clone());
        h.frame();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let g = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert!(g.titles.h > 0, "Titles bar appears after first title");
        let mid = (h.ed.titles[i].start + h.ed.titles[i].end) / 2.0;
        h.at(h.x(mid), g.titles.cy());
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        assert!(h.ed.title_menu.is_some(), "title menu open");
        assert!(h.ed.lane_menu.is_none() && h.ed.clip_menu.is_none(), "no second menu");
    }

    #[test]
    fn titles_bar_hidden_until_first_title() {
        let mut h = Harness::new();
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let g0 = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert_eq!(g0.titles.h, 0, "no Titles bar before any title");
        assert!(!h.ed.tracks.iter().any(|t| t.titles), "Main only — no Titles video track");
        h.ed.add_title(crate::app::design::builtin_presets()[0].clone());
        let g1 = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert!(g1.titles.h > 0, "Titles bar after first title");
        h.ed.titles_bar_exp = false;
        let g2 = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll);
        assert_eq!(g2.titles.h, Geo::banner_header_h(1), "minimized Titles keeps header");
    }

    /// Where the placed-effect bar of track `tr` is (its middle row).
    fn fx_bar_y(h: &Harness, tr: usize) -> i32 {
        let m = Metrics::new(1);
        let (hv, ha) = row_heights(&m, 1.0);
        let lr = Geo::new(&h.ed, lanes_rect(h.r, &m), 1, hv, ha, h.ed.vscroll).row(tr).unwrap().0;
        let bh = (crate::gfx::font::line_height(1) + 4).min(lr.h / 2).max(8);
        (lr.y + 22).min(lr.bottom() - bh - 1) + bh / 2
    }

    #[test]
    fn highlight_tool_drags_out_a_highlight() {
        let mut h = Harness::new();
        h.ed.tool = Tool::Highlight;
        let v1 = h.v1();
        h.drag((h.x(1.0), h.y(v1)), (h.x(3.0), h.y(v1)), 0, Mods::default());
        assert_eq!(h.ed.highlights.len(), 1, "{:?}", h.notes);
        let hl = &h.ed.highlights[0];
        assert!((hl.start - 1.0).abs() < 0.1 && (hl.len - 2.0).abs() < 0.15, "{} {}", hl.start, hl.len);
        assert!(h.ed.areas.is_empty(), "no area made");
    }

    #[test]
    fn effects_drop_on_the_clip_shift_for_3_seconds_alt_for_the_channel() {
        let mut h = Harness::new();
        let v1 = h.v1();
        let a_clip = h.ed.clips.iter().find(|c| c.kind == TrackKind::Audio && c.start == 0.0).unwrap().clone();
        let a1 = a_clip.track;
        // A plain drop: on the whole clip (its sound, for a sound effect on video).
        h.ed.fx_drag = Some(("a_highpass".into(), (0, 0), true));
        h.at(h.x(0.5), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        assert_eq!(h.ed.clip(a_clip.id).unwrap().afx.highpass, Some(80.0), "{:?}", h.notes);
        assert!(h.ed.tracks[a1].fx.is_empty());
        // Alt: on the channel.
        h.inp.mods.alt = true;
        h.ed.fx_drag = Some(("a_limiter".into(), (0, 0), true));
        h.at(h.x(0.5), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        h.inp.mods = Mods::default();
        assert_eq!(h.ed.tracks[a1].cfx.limiter, Some(-1.0), "{:?}", h.notes);
        h.ed.undo();
        h.ed.undo();
        // Shift: a sound effect dropped on clip A's video at 0.5 s: 3 s on its audio track.
        h.inp.mods.shift = true;
        h.ed.fx_drag = Some(("s_spin".into(), (0, 0), true));
        h.at(h.x(0.5), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        h.inp.mods = Mods::default();
        let g = h.ed.tracks[a1].fx.first().cloned().expect("placed on the audio track");
        assert!((g.start - 0.5).abs() < 0.06 && (g.len() - 3.0).abs() < 1e-6, "{g:?}");
        assert!(g.is_audio() && h.ed.fx_sel == Some(g.id));
        assert!(h.ed.clips.iter().all(|c| c.afx.is_empty()), "not on the whole clip");
        // Drag its end out to 3.9 s: longer (the effect repeats, see fxregion).
        let y = fx_bar_y(&h, a1);
        h.drag((h.x(g.end) - 2, y), (h.x(3.9), y), 0, Mods::default());
        let g2 = h.ed.region(g.id).unwrap().clone();
        assert!((g2.end - 3.9).abs() < 0.06 && (g2.start - g.start).abs() < 1e-9, "{g2:?}");
        // Drag its middle: it moves, the same length.
        let mid = (g2.start + g2.end) / 2.0;
        h.drag((h.x(mid), y), (h.x(mid - 0.4), y), 0, Mods::default());
        let g3 = h.ed.region(g.id).unwrap().clone();
        assert!((g3.len() - g2.len()).abs() < 1e-6 && (g3.start - (g2.start - 0.4)).abs() < 0.06, "{g3:?}");
        // One undo step per drag.
        h.ed.undo();
        assert!((h.ed.region(g.id).unwrap().start - g2.start).abs() < 1e-9);
        // Right-click: its menu (not the clip's).
        h.at(h.x(mid), y);
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        h.inp.down[1] = false;
        assert!(h.ed.fx_menu.is_some() && h.ed.clip_menu.is_none());
        h.ed.fx_menu = None;
        // Shift+dropped near the end of clip A (0..4 s): a part, kept on the clip.
        h.inp.mods.shift = true;
        h.ed.fx_drag = Some(("v_blur".into(), (0, 0), true));
        h.at(h.x(3.5), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        h.inp.mods = Mods::default();
        let b = h.ed.tracks[v1].fx.first().cloned().expect("on the video track");
        assert!((b.start - 1.0).abs() < 0.06 && !b.is_audio(), "{b:?}");
        assert!(h.video(0.0).vfx.is_empty());
        // Its grade comes in eased at the ends, full in the middle.
        let full = crate::app::fxregion::grade_at(&h.video(0.0).vfx, &h.ed.tracks[v1].fx, 2.5).blur;
        let edge = crate::app::fxregion::grade_at(&h.video(0.0).vfx, &h.ed.tracks[v1].fx, 1.05).blur;
        assert!((full - 8.0).abs() < 1e-4 && edge < 1.0, "{full} {edge}");
        // A plain drop: on the whole clip.
        h.ed.fx_drag = Some(("v_blur".into(), (0, 0), true));
        h.at(h.x(7.0), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        assert_eq!(h.video(6.0).vfx.blur, 8.0);
        assert_eq!(h.ed.tracks[v1].fx.len(), 1);
        // The colour floater dropped plainly: fills clip B.
        h.ed.fx_drag = Some(("v_floater".into(), (0, 0), true));
        h.at(h.x(7.0), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        let f = h.ed.region(h.ed.fx_sel.unwrap()).unwrap().clone();
        assert!((f.start - 6.0).abs() < 1e-6 && (f.end - 10.0).abs() < 1e-6 && f.label == "Colour floater", "{f:?}");
        // Remove: gone, undo brings it back.
        h.ed.remove_region(f.id);
        assert!(h.ed.region(f.id).is_none());
        h.ed.undo();
        assert_eq!(h.ed.tracks[v1].fx.len(), 2);
    }

    /// The In and Out on the ruler drag by their edges; the playhead stays.
    #[test]
    fn in_and_out_drag_on_the_ruler() {
        let mut h = Harness::new();
        h.ed.snapping = false;
        let m = Metrics::new(1);
        let y = m.row_h + 2 * m.pad + m.ruler_h / 2;
        (h.ed.mark_in, h.ed.mark_out) = (Some(2.0), Some(6.0));
        h.ed.program.position = 0.0;
        let grab = |h: &mut Harness, from: f64, to: f64| {
            h.at(h.x(from) + 1, y);
            h.inp.pressed[0] = true;
            h.inp.down[0] = true;
            h.frame();
            h.inp.pressed[0] = false;
            h.at(h.x(to), y);
            h.frame();
            h.inp.down[0] = false;
            h.inp.released[0] = true;
            h.frame();
            h.inp.released[0] = false;
            h.frame();
        };
        grab(&mut h, 6.0, 8.0);
        assert!((h.ed.mark_out.unwrap() - 8.0).abs() < 0.1, "{:?}", h.ed.mark_out);
        grab(&mut h, 2.0, 1.0);
        assert!((h.ed.mark_in.unwrap() - 1.0).abs() < 0.1, "{:?}", h.ed.mark_in);
        assert!(h.ed.program.position.abs() < 1e-9, "the playhead stays: {}", h.ed.program.position);
        // The In can't pass the Out.
        grab(&mut h, 1.0, 9.0);
        assert!(h.ed.mark_in.unwrap() < h.ed.mark_out.unwrap());
    }

    /// Dragging the ruler moves the playhead and scrubs (the app plays a
    /// grain of sound from each spot).
    #[test]
    fn dragging_the_ruler_scrubs() {
        let mut h = Harness::new();
        let m = Metrics::new(1);
        let y = m.row_h + 2 * m.pad + m.ruler_h / 2;
        h.at(h.x(1.0), y);
        h.inp.pressed[0] = true;
        h.inp.down[0] = true;
        h.frame();
        h.inp.pressed[0] = false;
        h.at(h.x(3.0), y);
        h.frame();
        assert!((h.ed.program.position - 3.0).abs() < 0.1, "{}", h.ed.program.position);
        assert!(h.ed.scrubbing, "scrubbing while the ruler is held");
        h.ed.scrubbing = false;
        h.inp.down[0] = false;
        h.inp.released[0] = true;
        h.frame();
        h.inp.released[0] = false;
        h.frame();
        assert!(!h.ed.scrubbing, "let go: no more scrubbing");
    }

    #[test]
    fn ruler_right_click_opens_its_menu_and_effects_drop_on_clips() {
        let mut h = Harness::new();
        let m = Metrics::new(1);
        h.at(h.x(2.0), m.row_h + 2 * m.pad + m.ruler_h / 2);
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        let (_, _, t) = h.ed.ruler_menu.expect("menu open");
        assert!((t - 2.0).abs() < 0.1, "{t}");
        // A transition dropped near clip B's start goes on its start.
        h.ed.ruler_menu = None;
        h.ed.fx_drag = Some(("wipe_left".into(), (0, 0), true));
        let v1 = h.v1();
        h.at(h.x(6.3), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        assert_eq!(h.video(6.0).tin.as_ref().map(|t| t.kind.as_str()), Some("wipe_left"));
        // An audio effect dropped on the video clip goes on its audio.
        h.ed.fx_drag = Some(("a_fade_in".into(), (0, 0), true));
        h.at(h.x(1.0), h.y(v1));
        h.inp.released[0] = true;
        h.frame();
        let a = h.ed.clips.iter().find(|c| c.kind == TrackKind::Audio && c.start == 0.0).unwrap();
        assert_eq!(a.afx.fade_in, 1.0);
    }

    /// Pictures of the timeline (flags, transitions, effects) and the Effects
    /// panel for a look: set TIEPHOID_SNAP to a folder.
    #[test]
    fn snapshot_areas_and_effects() {
        use crate::app::editor::areas::{Area, MarkKind};
        let Ok(dir) = std::env::var("TIEPHOID_SNAP") else { return };
        // As the app draws it (run this test alone: the text mode is global).
        crate::gfx::font::set_smooth(std::env::var("TIEPHOID_SNAP_PIXEL").is_err());
        let mut h = Harness::new();
        let q = |a: f64, b: f64, remove: bool, kind: MarkKind, label: &str| Area { id: 0, start: a, end: b, remove, kind, label: label.into(), edited: false, tr: None };
        h.ed.areas = vec![q(0.0, 1.5, true, MarkKind::Quiet, ""), q(2.0, 3.5, false, MarkKind::Quiet, ""), q(4.5, 5.5, true, MarkKind::Cut, ""), q(7.0, 9.0, false, MarkKind::Review, "Sam")];
        let b = h.video(6.0).id;
        for c in h.ed.clips.iter_mut() {
            if c.id == b {
                c.tin = Some(crate::app::transitions::Transition { kind: "dissolve".into(), dur: 1.0, ..Default::default() });
            }
            if c.kind == TrackKind::Audio && c.start == 0.0 {
                c.afx.fade_in = 1.0;
                c.afx.fade_out = 0.5;
            }
        }
        h.ed.zoom = 80.0;
        if let Some(at) = h.ed.tracks.iter().position(|t| t.kind == TrackKind::Audio) {
            h.ed.add_duck(at, 2.0, 5.0, -15.0);
        }
        h.ed.add_caption(1.0, "Hello and welcome back");
        h.ed.add_caption(4.0, "Today we try something new");
        // Placed effects: a sound effect on A1, a colour floater on V1 (selected).
        let v = h.video(0.0).id;
        let _ = h.ed.place_region("s_spin", v, 0.5);
        let _ = h.ed.place_region("v_floater", v, 1.0);
        h.frame();
        let save = |name: &str, c: &Canvas, w: usize, hh: usize| {
            let px: Vec<u32> = c.pixels().iter().map(|p| p | 0xFF00_0000).collect();
            std::fs::write(std::path::Path::new(&dir).join(name), crate::platform::install::png_rect(&px, w, hh)).unwrap();
        };
        save("timeline.png", &h.canvas, h.r.w as usize, h.r.h as usize);
        // A key held while playing (Hold a key to mark), from 1 s to 5 s.
        let since = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(4)).unwrap();
        h.ed.hold = Some(crate::app::holdmark::HoldMark { tool: Tool::Area, key: crate::platform::Key::Char('a'), start: 1.0, since, last: 5.0, again: false });
        h.frame();
        save("timeline-hold.png", &h.canvas, h.r.w as usize, h.r.h as usize);
        h.ed.hold = None;
        h.frame();
        if let Some(cid) = h.ed.clips.iter().find(|c| c.kind == TrackKind::Audio && c.start > 1.0).map(|c| c.id) {
            h.ed.open_fade_box(cid, 300, 200);
            h.frame();
            let mut c2 = Canvas::new(h.r.w, h.r.h);
            c2.pixels_mut().copy_from_slice(h.canvas.pixels());
            {
                let mut ui = Ui { c: &mut c2, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                crate::app::fades::draw_fade_box(&mut ui, &mut h.ed);
            }
            save("fadebox.png", &c2, h.r.w as usize, h.r.h as usize);
            h.ed.fade_box = None;
        }
        h.ed.fav_fx = vec!["dissolve".into(), "wipe_left".into(), "s_spin".into(), "v_look_teal".into()];
        let vid = h.video(0.0).id;
        h.ed.selected = vec![vid].into_iter().collect();
        for tab in 0..3 {
            let mut c = Canvas::new(320, 560);
            h.ed.fx_tab = tab;
            let mut out = Vec::new();
            for _ in 0..2 {
                let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                crate::app::effects_panel::panel(&mut ui, &mut h.ed, Rect::new(0, 0, 320, 560), &mut out);
            }
            save(&format!("effects{tab}.png"), &c, 320, 560);
        }
        // The Title designer with a preset loaded.
        {
            let mut c = Canvas::new(1100, 700);
            let mut d = crate::app::designer::Designer::new(None, crate::app::design::builtin_presets()[1].clone());
            for _ in 0..2 {
                let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                d.draw(&mut ui);
            }
            save("designer.png", &c, 1100, 700);
        }
        // The Titles panel.
        {
            let mut c = Canvas::new(360, 900);
            let mut out = Vec::new();
            for _ in 0..2 {
                let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                crate::app::titles_tab::titles_tab(&mut ui, &mut h.ed, Rect::new(0, 0, 360, 900), &mut out);
            }
            save("titles.png", &c, 360, 900);
        }
        h.ed.captions = vec![
            crate::app::captions::Caption { start: 0.2, end: 2.4, text: "ja so this is the first line of the talk".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: "Microphone".into() },
            crate::app::captions::Caption { start: 2.6, end: 5.0, text: "and the second one, where the playhead is".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            crate::app::captions::Caption { start: 5.2, end: 8.0, text: "".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
        ];
        h.ed.program.position = 3.0;
        for (tab, th, name) in [(0, &DARK, "transcript0"), (1, &DARK, "transcript1"), (0, &crate::ui::theme::NEON_LIGHT, "transcript0_light")] {
            let mut c = Canvas::new(360, 620);
            let mut out = Vec::new();
            for _ in 0..2 {
                let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th, m: Metrics::new(1), blocked: false };
                crate::app::transcript::set_tab(&mut h.ed.transcript, tab);
                crate::app::transcript::panel(&mut ui, &mut h.ed, Rect::new(0, 0, 360, 620), &mut out);
            }
            save(&format!("{name}.png"), &c, 360, 620);
        }
        // The quiet window, with the areas listed (and smooth cuts on).
        h.ed.smooth.enabled = true;
        let mut c = Canvas::new(520, 760);
        let mut w = crate::app::quiet::QuietWindow::new();
        for _ in 0..2 {
            c.fill_rect(Rect::new(0, 0, 520, 760), 0xFF00_0000);
            let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            w.draw(&mut ui, &mut h.ed);
        }
        save("quiet.png", &c, 520, 760);
        // The Tools panel and a clip's right-click menu.
        let mut out = Vec::new();
        h.ed.tool = Tool::Area;
        for (flow, w, hh, name) in [(true, 240usize, 300usize, "tools.png"), (true, 620, 140, "tools_wide.png"), (false, 240, 300, "tools_rows.png")] {
            let mut c = Canvas::new(w as i32, hh as i32);
            h.ed.tools_flow = flow;
            {
                let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                tools(&mut ui, &mut h.ed, Rect::new(0, 0, w as i32, hh as i32), &mut out);
            }
            save(name, &c, w, hh);
        }
        let mut c = Canvas::new(360, 640);
        h.ed.clip_menu = Some((10, 10, h.video(6.0).id, 7.0));
        {
            let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            crate::app::timeline_popups::draw_clip_menu(&mut ui, &mut h.ed);
        }
        save("clipmenu.png", &c, 360, 640);
        // A short window: the menu moves up and splits into columns.
        let mut c = Canvas::new(520, 300);
        h.ed.clip_menu = Some((10, 200, h.video(6.0).id, 7.0));
        {
            let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            crate::app::timeline_popups::draw_clip_menu(&mut ui, &mut h.ed);
        }
        save("clipmenu_short.png", &c, 520, 300);
        // The Captions window with two lines.
        h.ed.captions = vec![
            crate::app::captions::Caption { start: 0.5, end: 2.0, text: "Hello and welcome to the show.".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            crate::app::captions::Caption { start: 2.5, end: 4.0, text: String::new(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
        ];
        let mut c = Canvas::new(600, 560);
        let mut cw = crate::app::captions::CaptionsWindow::new();
        for _ in 0..2 {
            let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
            cw.draw(&mut ui, &mut h.ed);
        }
        save("captions.png", &c, 600, 560);
        // An area's menu (with its own transition) and a transition's menu.
        h.ed.areas[0].tr = Some(crate::app::transitions::Transition { kind: "wind_left".into(), dur: 0.5, sound: Some("Whoosh.wav".into()), sound_db: -6.0, align: 0, auto: 0 });
        for (name, which) in [("areamenu.png", 0), ("trmenu.png", 1)] {
            let mut c = Canvas::new(700, 520);
            if which == 0 {
                h.ed.area_menu = Some((10, 40, 0));
            } else {
                h.ed.tr_menu = Some((10, 40, h.video(6.0).id, true));
            }
            {
                let mut ui = Ui { c: &mut c, inp: &h.inp, st: &mut h.st, th: &DARK, m: Metrics::new(1), blocked: false };
                if which == 0 {
                    crate::app::timeline_popups::draw_area_menu(&mut ui, &mut h.ed);
                } else {
                    crate::app::timeline_popups::draw_tr_menu(&mut ui, &mut h.ed);
                }
            }
            save(name, &c, 700, 520);
        }
    }

    /// Safe-zone wash and dashed outline paint into the program frame (preview only).
    #[test]
    fn safe_zone_guide_paints_preview() {
        let mut canvas = Canvas::new(108, 192);
        let clear = canvas.pixels()[0];
        let inp = Input::default();
        let mut st = UiState::default();
        {
            let mut ui = Ui { c: &mut canvas, inp: &inp, st: &mut st, th: &DARK, m: Metrics::new(1), blocked: false };
            super::draw_safe_zone(&mut ui, Rect::new(0, 0, 108, 192));
        }
        let px = canvas.pixels();
        let top = px[0];
        // Mid of the safe text area (below top bar ~25, above bottom ~42, left of right ~18).
        let mid = px[96 * 108 + 54];
        let bot = px[(192 - 5) * 108 + 54];
        assert_ne!(top, clear, "top keep-clear wash");
        assert_ne!(bot, clear, "bottom keep-clear wash");
        assert_eq!(mid, clear, "safe middle stays clear");
    }
}

/// Shorts / Reels keep-clear zones scaled into `frame` (from the 1080×1920 art-pack guide).
fn draw_safe_zone(ui: &mut Ui, frame: Rect) {
    let th = ui.th;
    let s = ui.s();
    let (fw, fh) = (frame.w as f32, frame.h as f32);
    // Top bar, bottom captions, right buttons, dashed safe rect (where captions and Social titles go).
    let [l, t, r, b] = super::design::SOCIAL_EDGES;
    let (safe_x, right) = ((l * fw).round() as i32, (r * fw).round() as i32);
    let (top, bot) = ((t * fh).round() as i32, (b * fh).round() as i32);
    let safe_y = top;
    let safe_w = frame.w - safe_x - right;
    let safe_h = frame.h - top - bot;
    let wash = with_alpha(th.warn_text, if th.dark { 70 } else { 50 });
    ui.c.fill_rect(Rect::new(frame.x, frame.y, frame.w, top), wash);
    ui.c.fill_rect(Rect::new(frame.x, frame.bottom() - bot, frame.w, bot), wash);
    ui.c.fill_rect(Rect::new(frame.right() - right, frame.y + top, right, frame.h - top - bot), wash);
    let safe = Rect::new(frame.x + safe_x, frame.y + safe_y, safe_w.max(1), safe_h.max(1));
    // Dashed outline of the safe text/logo area.
    let dash = (6 * s).max(4);
    let gap = (4 * s).max(3);
    let t = s.max(1);
    let col = th.accent;
    let mut x = safe.x;
    while x < safe.right() {
        let x2 = (x + dash).min(safe.right());
        ui.c.line(x, safe.y, x2, safe.y, t, col);
        ui.c.line(x, safe.bottom() - 1, x2, safe.bottom() - 1, t, col);
        x += dash + gap;
    }
    let mut y = safe.y;
    while y < safe.bottom() {
        let y2 = (y + dash).min(safe.bottom());
        ui.c.line(safe.x, y, safe.x, y2, t, col);
        ui.c.line(safe.right() - 1, y, safe.right() - 1, y2, t, col);
        y += dash + gap;
    }
}

/// The selected video clip's path mask on the timeline preview: its outline
/// and points; drag a point to move it (keyed at the playhead when the clip
/// has keyframes).
fn path_mask_handles(ui: &mut Ui, ed: &mut Editor, frame: Rect) {
    let t = ed.program.position;
    let Some(ci) = ed.clips.iter().position(|c| c.kind == TrackKind::Video && ed.selected.contains(&c.id) && t >= c.start && t < c.end()) else { return };
    let xf = crate::app::compose::keyed(&ed.clips[ci], t);
    let Some(m) = xf.mask.filter(|m| m.n >= 3) else { return };
    let s = ui.s();
    // Picture point -> screen (placement without turn).
    let to_screen = |p: (f32, f32)| {
        let u = 0.5 + xf.x + (p.0 - 0.5) * xf.scale;
        let v = 0.5 + xf.y + (p.1 - 0.5) * xf.scale;
        (frame.x + (u * frame.w as f32) as i32, frame.y + (v * frame.h as f32) as i32)
    };
    let pts: Vec<(i32, i32)> = m.points().iter().map(|p| to_screen(*p)).collect();
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        ui.c.line(a.0, a.1, b.0, b.1, s.max(1), ui.th.keyframe);
    }
    let r = (5 * s).max(4);
    let mut moved = None;
    for (k, p) in pts.iter().enumerate() {
        let hr = Rect::new(p.0 - r, p.1 - r, 2 * r, 2 * r);
        let b = ui.behave(id_n("mask-pt", k), hr);
        ui.c.fill_rect(hr.shrink(s), if b.hovered || b.held { ui.th.clip_ink } else { ui.th.keyframe });
        ui.c.stroke_rect(hr.shrink(s), 1, rgb(0, 0, 0));
        ui.tip(hr, "Drag this point of the path mask");
        if b.held {
            let u = (ui.inp.mx - frame.x) as f32 / frame.w.max(1) as f32;
            let v = (ui.inp.my - frame.y) as f32 / frame.h.max(1) as f32;
            moved = Some((k, (((u - 0.5 - xf.x) / xf.scale.max(0.01) + 0.5).clamp(-0.5, 1.5), ((v - 0.5 - xf.y) / xf.scale.max(0.01) + 0.5).clamp(-0.5, 1.5)), ui.inp.pressed[0]));
        }
    }
    if let Some((k, p, first)) = moved {
        if first {
            ed.record_edit("Move a mask point");
        }
        let half = 0.5 / ed.fps.max(1.0);
        let c = &mut ed.clips[ci];
        let mut nm = m;
        nm.pts[k] = p;
        if c.keys.is_empty() {
            c.xf.mask = Some(nm);
        } else {
            let nx = crate::app::compose::Transform { mask: Some(nm), ..xf };
            let nf = crate::app::compose::keyed_fx(c, t);
            crate::app::compose::set_key(c, t, &nx, &nf, half * c.speed.max(0.01));
        }
    }
}
#[cfg(test)]
mod snap_tests {
    use super::*;

    /// The box snaps its middle and edges to the picture's middle and edges
    /// (no margin), only when close.
    #[test]
    fn the_crop_box_snaps_to_the_middle_and_the_edges() {
        let frame = (0.0, 0.0, 200.0, 100.0);
        let full = (200.0, 100.0);
        let mut n = crate::app::compose::Transform { scale: 0.5, ..Default::default() };
        // Moved 3 px off the middle: back to it, the middle line shown.
        n.x = 3.0 / 200.0;
        let (m, g) = snap_box(n, 0, frame, full, 8.0, (0.0, 0.0));
        assert!(m.x.abs() < 1e-4 && g[0] == Some(100), "{m:?} {g:?}");
        // Its left edge 4 px from the picture's: on it.
        n.x = -0.25 + 4.0 / 200.0;
        let (m, g) = snap_box(n, 0, frame, full, 8.0, (0.0, 0.0));
        assert!((m.x + 0.25).abs() < 1e-4 && g[0] == Some(0), "{m:?}");
        // Far from every line: left as it is.
        n.x = 0.1;
        let (m, g) = snap_box(n, 0, frame, full, 8.0, (0.0, 0.0));
        assert!(m.x == 0.1 && g[0].is_none(), "{m:?} {g:?}");
        // A corner sized to 0.97: the box fills the picture.
        let c = crate::app::compose::Transform { scale: 0.97, ..Default::default() };
        let (m, g) = snap_box(c, 1, frame, full, 8.0, corner_anchor(&c, 1, frame, full));
        assert!((m.scale - 1.0).abs() < 1e-4 && g.iter().any(|x| x.is_some()), "{m:?}");
        // The top side cropped to 3 px below the picture's middle line: on it.
        let mut t = crate::app::compose::Transform { scale: 1.0, ..Default::default() };
        t.crop[1] = 0.53;
        let (m, _) = snap_box(t, 5, frame, full, 8.0, (0.0, 0.0));
        assert_eq!(m.crop[1], 0.53, "past the 0.45 limit: not snapped");
        t.crop[1] = 0.03;
        let (m, g) = snap_box(t, 5, frame, full, 8.0, (0.0, 0.0));
        assert!(m.crop[1].abs() < 1e-4 && g[1] == Some(0), "{m:?}");
    }

    /// A box snapped into the top left corner sizes from its bottom right
    /// about that corner: the top left stays, and it snaps to the far edges.
    #[test]
    fn a_box_snapped_in_a_corner_sizes_about_it() {
        let frame = (0.0, 0.0, 200.0, 100.0);
        let full = (200.0, 100.0);
        let n = crate::app::compose::Transform { scale: 0.5, x: -0.25, y: -0.25, ..Default::default() };
        let a = corner_anchor(&n, 3, frame, full);
        assert_eq!(a, (0.0, 0.0), "the top left corner");
        // Not snapped anywhere: about the centre.
        let free = crate::app::compose::Transform { scale: 0.5, x: -0.2, y: 0.1, ..Default::default() };
        assert_eq!(corner_anchor(&free, 3, frame, full), (60.0, 60.0));
        // Sized to 0.98 about the corner: snaps to fill the picture, centred.
        let mut big = n;
        big.scale = 0.98;
        big.x = (0.0 + (50.0 - 0.0) * (0.98 / 0.5) - 100.0) / 200.0;
        big.y = (0.0 + (25.0 - 0.0) * (0.98 / 0.5) - 50.0) / 100.0;
        let (m, g) = snap_box(big, 3, frame, full, 8.0, a);
        assert!((m.scale - 1.0).abs() < 1e-4 && m.x.abs() < 1e-4 && m.y.abs() < 1e-4 && g.iter().any(|x| x.is_some()), "{m:?}");
    }
}
