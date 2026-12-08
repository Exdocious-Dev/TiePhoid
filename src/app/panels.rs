//! Panel definitions and their content.

use super::audio::AudioState;
use super::editor::{timecode, Clip, DragKind, Edge, Editor, Tool, TrackKind, Transport};
use crate::media::audio::PEAK_BLOCK;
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
}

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
    let cap_lines = if program && ed.cap_show && !ed.captions.is_empty() && !full { 2 } else { 0 };
    let (cap_strip, view_area) = view_area.take_bottom(cap_lines * (ui.m.text_h() + 4 * s) + if cap_lines > 0 { 6 * s } else { 0 });
    ui.c.fill_rect(view_area, if full { 0xFF00_0000 } else { th.panel });
    let area = if full { view_area } else { view_area.shrink(pad) };
    let position = if program { ed.program.position } else { ed.source.position };
    if cap_lines > 0 {
        ui.c.fill_rect(cap_strip, th.panel);
        let now = ed.captions.iter().position(|c| position >= c.start && position < c.end);
        let next = ed.captions.iter().position(|c| c.start > position);
        let lh = ui.m.text_h() + 4 * s;
        let r1 = Rect::new(cap_strip.x + pad, cap_strip.y + 3 * s, cap_strip.w - 2 * pad, lh);
        let r2 = Rect::new(r1.x, r1.bottom(), r1.w, lh);
        ui.c.push_clip(cap_strip);
        match now {
            Some(i) => ui.text_center(r1, &ed.captions[i].text.replace('\n', " "), th.text),
            None => ui.text_center(r1, "", th.text),
        }
        if let Some(j) = next {
            ui.text_center(r2, &format!("next: {}", ed.captions[j].text.replace('\n', " ")), th.text_faint);
        }
        ui.c.pop_clip();
        ui.tip(cap_strip, "Captions at the playhead (the next one faint). Burned into exports when Burn is on, in the caption style (Transcript > Style).");
    }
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
            // The frame's border fade, just outside the picture (never on it).
            let lw = ui.line_w().ceil() as i32;
            ui.outline(Rect::new(frame.x - lw, frame.y - lw, frame.w + 2 * lw, frame.h + 2 * lw), 2 * s, false);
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
                let mut img = if vfx.is_empty() {
                    let r = f.rgb();
                    crate::media::video::Image { w: r.w, h: r.h, px: r.px.clone() }
                } else {
                    let (px, w, h) = crate::app::videofx::apply_rgb(&vfx, f.rgb(), 960);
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
                ui.c.blit_scaled(frame, &buf, dw, dh);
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
                let with_fx = |im: &crate::media::video::Image, fx: &crate::app::videofx::VideoFx| -> Option<crate::media::video::Image> {
                    (!fx.is_empty()).then(|| {
                        let (px, w, h) = crate::app::videofx::apply_rgb(fx, im, 960);
                        crate::media::video::Image { w, h, px }
                    })
                };
                let (ia, ib) = (with_fx(fa.rgb(), &pair_fx.0), with_fx(fb.rgb(), &pair_fx.1));
                let px = super::transitions::blend_rgb(&kind, p, ia.as_ref().unwrap_or(fa.rgb()), ib.as_ref().unwrap_or(fb.rgb()), dw, dh);
                ui.c.blit_scaled(frame, &px, dw, dh);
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
                    let (px, w, h) = crate::app::videofx::apply_rgb(&shown_fx, img.rgb(), 960);
                    ui.c.blit_scaled(frame, &px, w, h);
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
    // Scrub bar
    let tr = if program { &mut ed.program } else { &mut ed.source };
    let bar = scrub.shrink_xy(pad, 0);
    let track = Rect::new(bar.x, bar.cy() - 2 * s, bar.w, 4 * s);
    let b = ui.behave(id(&format!("{tag}-scrub")), bar);
    ui.tip(bar, "Drag to move through the video");
    ui.c.fill_round_rect(track, 2 * s, th.button);
    if dur > 0.0 {
        let fx = track.x + ((tr.position / dur).clamp(0.0, 1.0) * track.w as f64) as i32;
        ui.c.fill_round_rect(Rect::new(track.x, track.y, fx - track.x, track.h), 2 * s, th.accent);
        ui.c.circle(fx as f32, track.cy() as f32, 5.0 * s as f32, 0.0, if b.hovered || b.held { th.text } else { th.text_dim });
        if b.held && track.w > 0 {
            tr.playing = false;
            let t = (ui.inp.mx - track.x) as f64 / track.w as f64 * dur;
            tr.position = ((t.clamp(0.0, dur) * fps).round()) / fps;
            if program {
                ed.scrubbing = true;
            }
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
            ui.blocked = false;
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
        crop_overlay(ui, ed);
    }
}

/// The Crop / position tool on the program preview: the selected video clip's
/// box with corner and side handles. Drag inside: move; a corner: resize (the
/// shape kept); a side: crop that side; Alt+drag: turn. A keyframed clip
/// changes its keyframe at the playhead; one undo step per drag.
fn crop_overlay(ui: &mut Ui, ed: &mut Editor) {
    let th = ui.th;
    let s = ui.s();
    let Some((fx, fy, fw, fh)) = ed.pgm_frame else { return };
    if !ui.inp.down[0] {
        ed.crop_drag = None;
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
    ui.c.stroke_rect(bx, s.max(1), th.keyframe);
    let hs = 4 * s;
    let (mxs, mys) = ((l + r) / 2.0, (tp + b) / 2.0);
    let spots: [(f32, f32); 8] = [(l, tp), (r, tp), (r, b), (l, b), (mxs, tp), (r, mys), (mxs, b), (l, mys)];
    for (i, (hx, hy)) in spots.iter().enumerate() {
        let hr = Rect::new(*hx as i32 - hs, *hy as i32 - hs, 2 * hs, 2 * hs);
        ui.c.fill_rect(hr, if i < 4 { th.keyframe } else { th.clip_ink });
        ui.c.stroke_rect(hr, 1, with_alpha(0, 160));
    }
    let (mx, my) = (ui.inp.mx, ui.inp.my);
    let part_at = || -> Option<u8> {
        for (i, (hx, hy)) in spots.iter().enumerate() {
            if (mx - *hx as i32).abs() <= hs + s && (my - *hy as i32).abs() <= hs + s {
                return Some(i as u8 + 1);
            }
        }
        bx.contains(mx, my).then_some(0)
    };
    let hover = part_at();
    if let Some(p) = hover {
        ui.st.cursor = match p {
            0 => Cursor::Move,
            6 | 8 => Cursor::ResizeH,
            5 | 7 => Cursor::ResizeV,
            _ => Cursor::Move,
        };
        ui.tip(bx, "Crop tool: drag inside to move, a corner to resize, a side to crop; Alt+drag turns it");
    }
    if ui.inp.pressed[0] && ed.crop_drag.is_none() {
        if let Some(p) = hover {
            ed.record_edit(if p >= 5 { "Crop" } else { "Move / size" });
            ed.crop_drag = Some((p, (mx, my), xf.clone()));
        }
    }
    let Some((part, (x0, y0), start)) = ed.crop_drag.clone() else { return };
    let (dx, dy) = ((mx - x0) as f32, (my - y0) as f32);
    let mut n = start.clone();
    let alt = ui.inp.mods.alt;
    let (full_w, full_h) = (sw * k * start.scale, sh * k * start.scale);
    match part {
        0 if alt => n.rot = start.rot + dx * 0.5,
        0 => {
            n.x = start.x + dx / fw as f32;
            n.y = start.y + dy / fh as f32;
        }
        1..=4 => {
            // Resize about the centre, by how far the corner moved from it.
            let (scx, scy) = (fx as f32 + fw as f32 / 2.0 + start.x * fw as f32, fy as f32 + fh as f32 / 2.0 + start.y * fh as f32);
            let d0 = ((x0 as f32 - scx).powi(2) + (y0 as f32 - scy).powi(2)).sqrt().max(1.0);
            let d1 = ((mx as f32 - scx).powi(2) + (my as f32 - scy).powi(2)).sqrt();
            n.scale = (start.scale * d1 / d0).clamp(0.05, 8.0);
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
    let b = ui.behave(id("fs-scrub"), grab);
    let tr = if program { &mut ed.program } else { &mut ed.source };
    ui.c.fill_round_rect(bar, 2 * s, a(0x99FF_FFFF, 0.5));
    if dur > 0.0 {
        let fx = bar.x + ((tr.position / dur).clamp(0.0, 1.0) * bar.w as f64) as i32;
        ui.c.fill_round_rect(Rect::new(bar.x, bar.y, (fx - bar.x).max(1), bar.h), 2 * s, a(ui.th.accent, 1.0));
        ui.c.circle(fx as f32, bar.cy() as f32, if b.hovered || b.held { 8.0 } else { 6.0 } * s as f32, 0.0, a(white, 1.0));
        if b.held && bar.w > 0 {
            tr.playing = false;
            let t = (ui.inp.mx - bar.x) as f64 / bar.w as f64 * dur;
            tr.position = ((t.clamp(0.0, dur) * fps).round()) / fps;
            if program {
                ed.scrubbing = true;
            }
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
            ui.c.outline_fade(br, size as f32 / 2.0, ui.line_w(), l, rt, shown);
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
        if !on {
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

// ---------------------------------------------------------------------------
// Timeline

fn ruler_step(pxps: f64, min_px: f64) -> f64 {
    const STEPS: [f64; 14] = [1.0 / 30.0, 0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    for st in STEPS {
        if st * pxps >= min_px {
            return st;
        }
    }
    1200.0
}

fn short_tc(t: f64, fps: f64) -> String {
    let full = timecode(t, fps);
    if let Some(rest) = full.strip_prefix("00:") {
        rest.to_string()
    } else {
        full
    }
}

/// Snap a time to the playhead / clip edges when within `px` pixels.
fn snap_time(ed: &Editor, t: f64, pxps: f64, px: f64) -> f64 {
    if !ed.snapping {
        return t;
    }
    let mut best = t;
    let mut bd = px / pxps;
    let mut check = |p: f64| {
        if (p - t).abs() < bd {
            bd = (p - t).abs();
            best = p;
        }
    };
    check(0.0);
    check(ed.program.position);
    for c in &ed.clips {
        check(c.start);
        check(c.end());
    }
    best
}

/// Where the track lanes go inside the timeline panel rect `r` (below the
/// toolbar and ruler, right of the headers, above the horizontal scroll bar).
fn lanes_rect(r: Rect, m: &crate::ui::Metrics) -> Rect {
    let (_, body) = r.take_top(m.row_h + 2 * m.pad);
    let (_, lanes_all) = body.take_left(m.track_header_w);
    let (_, area) = lanes_all.take_top(m.ruler_h);
    area.take_bottom(12 * m.s).1
}

/// Row heights: video rows are taller (they show a film strip); `scale` from Preferences.
fn row_heights(m: &crate::ui::Metrics, scale: f64) -> (i32, i32) {
    let f = |v: i32| ((v as f64 * scale).round() as i32).max(20 * m.s);
    (f(m.track_h * 17 / 10), f(m.track_h + 10 * m.s))
}

/// Timeline rows: an optional Areas bar under the ruler, video tracks, a
/// divider, optional Captions lane, then audio. Each track section scrolls on
/// its own. If one kind fits in half the height it keeps all its rows and the
/// other gets the rest; otherwise they get half each.
struct Geo {
    /// Section rects: [video, audio].
    sec: [Rect; 2],
    divider: Rect,
    /// Cut / quiet / review bar under the ruler (0 high when there are no areas).
    /// One physical lane: banners and their handles live inside this rect.
    bar: Rect,
    /// The Captions lane under the divider (0 high when captions aren't shown on the timeline).
    cc: Rect,
    /// (track, row rect on screen - may extend outside its section, section index).
    rows: Vec<(usize, Rect, usize)>,
    /// Scrollable distance per section.
    max_v: [i32; 2],
    row_h: [i32; 2],
}

impl Geo {
    fn new(ed: &Editor, lanes: Rect, s: i32, hv: i32, ha: i32, scroll: [i32; 2]) -> Geo {
        Geo::with_split(ed, lanes, s, hv, ha, scroll, ed.tl_split)
    }

    /// How many content rows the Areas bar needs (stagger depth across socials /
    /// highlights / quiet / cut / review so overlapping markers stay visible).
    fn areas_bar_rows(ed: &Editor) -> i32 {
        let items = ed.areas_stagger_items();
        if items.is_empty() {
            return 0;
        }
        let lanes = crate::app::editor::areas::stagger_lanes(&items);
        (lanes.iter().copied().max().unwrap_or(0) + 1) as i32
    }

    /// Header-only strip height when minimized (Bar height control stays visible; shorter than a content row).
    fn banner_header_h(s: i32) -> i32 {
        14 * s
    }

    /// Height of the Areas timeline bar (one row per kind present + padding).
    /// Minimized (`!areas_bar_exp`): header only so the Bar height control stays visible.
    fn areas_bar_h(ed: &Editor, s: i32) -> i32 {
        if !ed.area_timeline {
            return 0;
        }
        let rows = Geo::areas_bar_rows(ed);
        if rows == 0 {
            return 0;
        }
        if !ed.areas_bar_exp {
            return Geo::banner_header_h(s);
        }
        rows * 18 * s + 4 * s
    }

    /// Captions lane height (0 when chip off / empty). Minimized: header only.
    fn captions_lane_h(ed: &Editor, s: i32, lanes_h: i32) -> i32 {
        if !ed.cap_timeline || ed.captions.is_empty() {
            return 0;
        }
        if !ed.cap_bar_exp {
            return Geo::banner_header_h(s);
        }
        (crate::gfx::font::line_height(s) + 6 * s).min(lanes_h / 3).max(Geo::banner_header_h(s))
    }

    /// `split`: share of the height for the video section (None = automatic).
    fn with_split(ed: &Editor, lanes: Rect, s: i32, hv: i32, ha: i32, scroll: [i32; 2], split: Option<f32>) -> Geo {
        let vt: Vec<usize> = (0..ed.tracks.len()).filter(|i| ed.tracks[*i].kind == TrackKind::Video).collect();
        let at: Vec<usize> = (0..ed.tracks.len()).filter(|i| ed.tracks[*i].kind == TrackKind::Audio).collect();
        let (cv, ca) = (vt.len() as i32 * hv, at.len() as i32 * ha);
        let div = if vt.is_empty() || at.is_empty() { 0 } else { 6 * s };
        let bar_h = Geo::areas_bar_h(ed, s);
        let cc_h = Geo::captions_lane_h(ed, s, lanes.h);
        let avail = (lanes.h - div - cc_h - bar_h).max(0);
        let half = avail / 2;
        let min = (24 * s).min(avail / 2);
        let hvs = if at.is_empty() {
            avail
        } else if vt.is_empty() {
            0
        } else if let Some(f) = split {
            ((avail as f32 * f).round() as i32).clamp(min, avail - min)
        } else if cv <= half {
            cv
        } else if ca <= half {
            avail - ca
        } else {
            half
        };
        let bar = Rect::new(lanes.x, lanes.y, lanes.w, bar_h);
        let vsec = Rect::new(lanes.x, bar.bottom(), lanes.w, hvs);
        let divider = Rect::new(lanes.x, vsec.bottom(), lanes.w, div);
        let cc = Rect::new(lanes.x, divider.bottom(), lanes.w, cc_h);
        let asec = Rect::new(lanes.x, cc.bottom(), lanes.w, (lanes.bottom() - cc.bottom()).max(0));
        let max_v = [(cv - vsec.h).max(0), (ca - asec.h).max(0)];
        let sc = [scroll[0].clamp(0, max_v[0]), scroll[1].clamp(0, max_v[1])];
        let mut rows = Vec::new();
        for (k, &t) in vt.iter().enumerate() {
            rows.push((t, Rect::new(lanes.x, vsec.y + k as i32 * hv - sc[0], lanes.w, hv), 0));
        }
        for (k, &t) in at.iter().enumerate() {
            rows.push((t, Rect::new(lanes.x, asec.y + k as i32 * ha - sc[1], lanes.w, ha), 1));
        }
        Geo { sec: [vsec, asec], divider, bar, cc, rows, max_v, row_h: [hv, ha] }
    }

    /// Row rect of `track` and the section it is drawn in.
    fn row(&self, track: usize) -> Option<(Rect, Rect)> {
        self.rows.iter().find(|(t, _, _)| *t == track).map(|(_, r, k)| (*r, self.sec[*k]))
    }

    /// Section index (0 video, 1 audio) under y.
    fn section_at(&self, y: i32) -> usize {
        if y < self.divider.y {
            0
        } else {
            1
        }
    }

    /// Track whose visible row contains y.
    fn track_at(&self, y: i32) -> Option<usize> {
        let k = self.section_at(y);
        let sec = self.sec[k];
        if y < sec.y || y >= sec.bottom() {
            return None;
        }
        self.rows.iter().find(|(_, r, kk)| *kk == k && y >= r.y && y < r.bottom()).map(|(t, _, _)| *t)
    }
}

/// A scroll bar: `track` rect, scrolled `pos` of `max` with `view` of
/// `total` visible. Returns the new position while dragged / clicked.
pub(crate) fn scroll_bar(ui: &mut Ui, wid: u64, track: Rect, vertical: bool, pos: f64, max: f64, view: f64, anchor: &mut Option<(u64, i32, f64)>) -> Option<f64> {
    let th = ui.th;
    let s = ui.s();
    if max <= 0.0 || track.w <= 0 || track.h <= 0 {
        return None;
    }
    let len = if vertical { track.h } else { track.w };
    let total = max + view;
    let tl = ((len as f64 * view / total) as i32).clamp((16 * s).min(len), len);
    let tp = ((len - tl) as f64 * (pos / max)).round() as i32;
    let thumb = if vertical { Rect::new(track.x, track.y + tp, track.w, tl) } else { Rect::new(track.x + tp, track.y, tl, track.h) };
    ui.c.fill_round_rect(track, 3 * s, with_alpha(0, 70));
    let b = ui.behave(wid, track);
    let m = if vertical { ui.inp.my } else { ui.inp.mx };
    let mut out = None;
    if b.held {
        let a = *anchor.get_or_insert_with(|| {
            let on_thumb = thumb.contains(ui.inp.mx, ui.inp.my);
            // Clicked beside the thumb: jump so the thumb centres there, then drag.
            let start = if on_thumb { pos } else { ((m - (if vertical { track.y } else { track.x }) - tl / 2) as f64 / (len - tl).max(1) as f64 * max).clamp(0.0, max) };
            (wid, m, start)
        });
        if a.0 == wid {
            let d = (m - a.1) as f64 / (len - tl).max(1) as f64 * max;
            out = Some((a.2 + d).clamp(0.0, max));
        }
    } else if anchor.is_some_and(|a| a.0 == wid) {
        *anchor = None;
    }
    let col = if b.held { th.accent_hover } else if b.hovered { th.text_dim } else { with_alpha(th.text_faint, 200) };
    let tp = out.map(|p| ((len - tl) as f64 * (p / max)).round() as i32).unwrap_or(tp);
    let thumb = if vertical { Rect::new(track.x + s, track.y + tp, track.w - 2 * s, tl) } else { Rect::new(track.x + tp, track.y + s, tl, track.h - 2 * s) };
    ui.c.fill_round_rect(thumb, 3 * s, col);
    out
}

fn timeline(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    let fps = ed.fps;

    // ---- toolbar: edits on the left, switches on the right
    let (bar, body) = r.take_top(ui.m.row_h + 2 * pad);
    let row = bar.shrink_xy(pad, pad);
    let tc = ed.timecode(ed.program.position);
    // Equal-width digits: the time and the buttons after it hold still while playing.
    let tc_w = ui.text_tabular(row.x, row, &tc, th.accent_hover);
    let bs = row.h;
    // Right side first (it keeps its place): Follow, Loop, Snap, then visibility.
    // Narrow timelines (e.g. 420 wide): short labels; chips that still don't fit are dropped
    // (Transcript / Preferences still toggle the same flags).
    let mut rx = row.right();
    let left_keep = row.x + tc_w + 14 * s + 36 * s;
    let fl = if row.w < 560 * s { "Follow" } else { "Follow playhead" };
    let fw = super::timeline_popups::chip_w(ui, fl);
    if rx - fw >= left_keep {
        rx -= fw;
        if super::timeline_popups::chip(ui, id("tl-follow"), Rect::new(rx, row.y, fw, bs), fl, ed.follow) {
            ed.follow = !ed.follow;
        }
    }
    let lw = super::timeline_popups::chip_w(ui, "Loop");
    if rx - lw - 6 * s >= left_keep {
        rx -= lw + 6 * s;
        if super::timeline_popups::chip(ui, id("tl-loop"), Rect::new(rx, row.y, lw, bs), "Loop", ed.program.looping) {
            out.push(Action::ToggleLoop);
        }
    }
    if rx - bs - 6 * s >= left_keep {
        rx -= bs + 6 * s;
        ui.tip(Rect::new(rx, row.y, bs, bs), "Snapping (N): clips, the playhead, markers and flags pull to each other's edges. Hold Shift while dragging to place freely.");
        if ui.icon_button(id("tl-snap"), Rect::new(rx, row.y, bs, bs), Icon::Magnet, ed.snapping) {
            ed.snapping = !ed.snapping;
        }
    }
    // Visibility chips (left of Snap). Placed right→left so L→R reads
    // Captions · Areas · Highlights · Socials.
    for (wid, label, short, tip, on) in [
        ("tl-vis-shot", "Socials", "Soc", "Show Social strips inside the Areas bar. Off: hidden, not clickable (default on).", ed.shot_timeline),
        ("tl-vis-hl", "Highlights", "HL", "Show highlight strips inside the Areas bar. Off: hidden, not clickable (default on).", ed.hl_timeline),
        ("tl-vis-areas", "Areas", "Ar", "Show the Areas bar under the ruler (cut / quiet / review, and Highlights / Socials when those chips are on). Off: hidden, not clickable.", ed.area_timeline),
        ("tl-vis-cc", "Captions", "CC", "Show the Captions lane between video and audio (same as Transcript > Show on timeline). Off: hidden, not clickable.", ed.cap_timeline),
    ] {
        let full_w = super::timeline_popups::chip_w(ui, label);
        let short_w = super::timeline_popups::chip_w(ui, short);
        let (lab, cw) = if rx - full_w - 6 * s >= left_keep {
            (label, full_w)
        } else if rx - short_w - 6 * s >= left_keep {
            (short, short_w)
        } else {
            continue;
        };
        rx -= cw + 6 * s;
        let cr = Rect::new(rx, row.y, cw, bs);
        ui.tip(cr, tip);
        if super::timeline_popups::chip(ui, id(wid), cr, lab, on) {
            match wid {
                "tl-vis-cc" => ed.cap_timeline = !ed.cap_timeline,
                "tl-vis-areas" => ed.area_timeline = !ed.area_timeline,
                "tl-vis-hl" => ed.hl_timeline = !ed.hl_timeline,
                _ => ed.shot_timeline = !ed.shot_timeline,
            }
        }
    }
    let seq = format!("{}x{} @ {} fps", ed.width, ed.height, crate::media::fmt_fps(ed.fps));
    let sw = ui.measure(&seq);
    let mut left_limit = rx - 10 * s;
    if left_limit - sw - 12 * s > row.x + 640 * s {
        left_limit -= sw + 12 * s;
        ui.text_left(Rect::new(left_limit + 6 * s, row.y, sw + 6 * s, row.h), &seq, th.text_faint);
    }
    // Left: edit buttons (those that don't fit are left out).
    let mut x = row.x + tc_w + 14 * s;
    let has_sel = !ed.selected.is_empty();
    let n_markers = ed.markers.len();
    let markers_label = if n_markers > 0 { format!("Markers ({n_markers})") } else { "Markers".to_string() };
    let (n_quiet, _, _) = ed.quiet_counts();
    let quiet_label = if ed.quiet.job.is_some() { "Quiet ...".to_string() } else if n_quiet > 0 { format!("Quiet ({n_quiet})") } else { "Quiet".to_string() };
    let n_flags = ed.areas.len();
    let finish_label = if n_flags > 0 { format!("Finish ({n_flags})") } else { "Finish".to_string() };
    // (label, enabled, what it does)
    // One Link / Unlink toggle: links clips from different groups, unlinks a linked group.
    let link_state = ed.link_toggle_state(&ed.selected);
    let link_label = if link_state == Some(false) { "Unlink" } else { "Link" };
    let buttons: [(&str, bool, u8); 11] = [
        ("Split", true, 0),
        ("Delete", has_sel, 1),
        ("Ripple Delete", has_sel, 2),
        (link_label, link_state.is_some(), 3),
        ("Sync", true, 5),
        (&quiet_label, true, 6),
        (&finish_label, n_flags > 0, 7),
        (&markers_label, true, 8),
        ("CC", true, 9),
        ("Censor", true, 10),
        ("Titles", true, 11),
    ];
    for (label, enabled, what) in buttons {
        let w = ui.measure(label) + 16 * s;
        if x + w > left_limit {
            break;
        }
        let br = Rect::new(x, row.y, w, bs);
        let b = ui.behave(id_n("tl-tool", what as usize), br);
        ui.tip(br, match what {
            0 => "Split (S): cut the clips under the playhead (the selected ones, if any are there)",
            1 => "Delete the selected clips, leaving a gap (Delete)",
            2 => "Ripple Delete: delete the selected clips and close the gap (Shift+Delete)",
            3 => match link_state {
                Some(false) => "Unlink: the selected clips stop moving and cutting together (Ctrl+Shift+L)",
                Some(true) => "Link: the selected clips move and cut together (Ctrl+L)",
                None => "Link / Unlink: select clips from two groups to link them, or a linked clip to unlink it",
            },
            5 => "Sync: select the video and the audio you recorded separately, then click: the audio is moved to match by its sound, and linked",
            6 => "Quiet times (Q): find where nobody on a Voice track is talking and flag it to cut",
            7 => "Finish: cut every closed flag for good, dismiss open ones (one undo step)",
            8 => "Markers: add one at the playhead, rename, remove, or jump to one",
            9 => "CC: the Captions window: type and time captions, export .srt, burn them into exports",
            10 => "Censor: mask foul words in the captions (\"f***\") and mute them on the CC tracks (one undo step)",
            _ => "Titles: open the Title designer to make a title (presets, your own, text and pictures, keyframed movement)",
        });
        ui.button_face(br, ui.radius(), &b, enabled);
        ui.text_center(br, label, if enabled { th.text } else { th.text_faint });
        if b.clicked && enabled {
            match what {
                0 => out.push(Action::Split),
                1 => out.push(Action::Delete),
                2 => out.push(Action::RippleDelete),
                3 => out.push(if link_state == Some(false) { Action::Unlink } else { Action::Link }),
                5 => out.push(Action::Sync),
                6 => out.push(Action::OpenQuiet),
                7 => out.push(Action::Finish),
                8 => ed.markers_menu = Some((br.x, br.bottom() + 2 * s)),
                9 => out.push(Action::OpenCaptions),
                10 => out.push(Action::Notify(ed.censor())),
                11 => out.push(Action::OpenTitleDesigner(None)),
                _ => {}
            }
        }
        x += w + 4 * s;
        if what == 3 || what == 7 {
            ui.c.vline(x + 2 * s, row.y + 3 * s, row.bottom() - 3 * s, 1, th.border);
            x += 8 * s;
        }
    }
    ui.c.hline(body.x, body.right(), body.y, 1, th.border);

    let (headers, lanes_all) = body.take_left(ui.m.track_header_w);
    let (ruler, lanes_area) = lanes_all.take_top(ui.m.ruler_h);
    let lanes = lanes_rect(r, &ui.m);
    let hbar = Rect::new(lanes.x, lanes.bottom(), lanes.w, lanes_area.bottom() - lanes.bottom());
    let (corner, header_rows) = headers.take_top(ui.m.ruler_h);
    ui.c.fill_rect(corner, th.panel_header);
    ui.c.fill_rect(ruler, th.panel_header);
    ui.c.fill_rect(header_rows, th.panel);
    ui.c.fill_rect(lanes_area, th.panel_alt);
    // Add tracks: beside the time ruler, above the track names.
    {
        let bh = (corner.h - 4 * s).max(10 * s);
        let mut x = corner.x + 4 * s;
        // Two equal buttons filling the corner.
        let w = ((corner.w - 12 * s) / 2).max(10 * s);
        for (k, (label, kind)) in [("+Video", TrackKind::Video), ("+Audio", TrackKind::Audio)].into_iter().enumerate() {
            if ui.button(id_n("tl-addtrack", k), Rect::new(x, corner.y + (corner.h - bh) / 2, w, bh), label) {
                ed.add_track(kind, "");
                out.push(Action::Notify(format!("Added a{} {} track", if kind == TrackKind::Audio { "n" } else { "" }, if kind == TrackKind::Video { "video" } else { "audio" })));
            }
            x += w + 4 * s;
        }
    }

    // ---- geometry: video rows above a divider, audio rows below, each section scrolls
    let (hv, ha) = row_heights(&ui.m, ed.view.row_scale);
    ed.lanes_w = lanes.w;
    let mut geo = Geo::new(ed, lanes, s, hv, ha, ed.vscroll);
    // Drag the divider to share the height between video and audio, like a window splitter.
    let mut divider_hot = false;
    if geo.divider.h > 0 {
        let hit = Rect::new(headers.x, geo.divider.y - 2 * s, body.right() - headers.x, geo.divider.h + 4 * s);
        let b = ui.behave(id("tl-divider"), hit);
        if b.held {
            let avail = (lanes.h - geo.divider.h - geo.cc.h - geo.bar.h).max(1);
            let f = (ui.inp.my - geo.sec[0].y - geo.divider.h / 2) as f32 / avail as f32;
            ed.tl_split = Some(f.clamp(0.0, 1.0));
            geo = Geo::new(ed, lanes, s, hv, ha, ed.vscroll);
        }
        if b.hovered || b.held {
            ui.st.cursor = Cursor::ResizeV;
            divider_hot = true;
        }
    }

    // ---- wheel: Ctrl = zoom, Shift / tilt = through time, plain = the
    // section under the pointer (through time when it all fits)
    let pxps0 = ed.zoom * s as f64;
    let visible0 = lanes.w.max(1) as f64 / pxps0;
    if ui.hover(body) && !ui.blocked {
        let wheel = ui.inp.wheel as f64;
        let hwheel = ui.inp.hwheel as f64;
        let k = geo.section_at(ui.inp.my);
        if wheel != 0.0 && ui.inp.mods.ctrl {
            let mt = ed.scroll + (ui.inp.mx - lanes.x) as f64 / pxps0;
            ed.zoom = (ed.zoom * 1.25f64.powf(wheel)).clamp(0.5, 4000.0);
            ed.scroll = mt - (ui.inp.mx - lanes.x) as f64 / (ed.zoom * s as f64);
        } else if hwheel != 0.0 || (wheel != 0.0 && (ui.inp.mods.shift || geo.max_v[k] == 0)) {
            // Through time (direction and speed from Preferences).
            let h = if hwheel != 0.0 { hwheel } else { -wheel };
            let dir = if ed.view.invert_h { 1.0 } else { -1.0 };
            ed.scroll += h * dir * visible0 * 0.08 * ed.view.scroll_speed;
        } else if wheel != 0.0 {
            let dir = if ed.view.invert_v { -1.0 } else { 1.0 };
            ed.vscroll[k] -= (wheel * dir * geo.row_h[k] as f64 * ed.view.scroll_speed) as i32;
        }
    }
    for k in 0..2 {
        ed.vscroll[k] = ed.vscroll[k].clamp(0, geo.max_v[k]);
    }
    let pxps = ed.zoom * s as f64;
    let visible = lanes.w.max(1) as f64 / pxps;
    // Time on screen is stretched where speed zones play (ramp::Warp); the scroll
    // and zoom are in that view time. While a clip is dragged the stretch stays as
    // it was when the drag began (a moving zoned clip never shifts the view).
    let warp = match (&ed.drag, &ed.warp_hold) {
        (Some(_), Some(w)) => w.clone(),
        (Some(_), None) => {
            let w = ed.time_warp();
            ed.warp_hold = Some(w.clone());
            w
        }
        _ => {
            ed.warp_hold = None;
            ed.time_warp()
        }
    };
    let max_scroll = (warp.d(ed.duration) - visible * 0.75).max(0.0);
    ed.scroll = ed.scroll.clamp(0.0, max_scroll);

    // ---- scroll bars: one per section (vertical) and one for time (horizontal)
    let bw = ui.bar_w();
    for k in 0..2 {
        let sec = geo.sec[k];
        let track = Rect::new(sec.right() - bw, sec.y + s, bw - s, sec.h - 2 * s);
        if let Some(p) = scroll_bar(ui, id_n("tl-vbar", k), track, true, ed.vscroll[k] as f64, geo.max_v[k] as f64, sec.h as f64, &mut ed.bar_anchor) {
            ed.vscroll[k] = p.round() as i32;
        }
    }
    let zc = (hbar.h + 10 * s).max(20 * s);
    // The bar stops short of the zoom corner (never under the magnifier).
    let htrack = Rect::new(hbar.x, hbar.y + 2 * s, (hbar.w - zc - 12 * s).max(20 * s), hbar.h - 3 * s);
    if let Some(p) = scroll_bar(ui, id("tl-hbar"), htrack, false, ed.scroll, max_scroll, visible, &mut ed.bar_anchor) {
        ed.scroll = p;
    }
    if max_scroll > 0.0 {
        // Playhead tick on the time bar.
        let px = htrack.x + ((warp.d(ed.program.position) / (max_scroll + visible)).clamp(0.0, 1.0) * htrack.w as f64) as i32;
        ui.c.vline(px, htrack.y, htrack.bottom(), 2 * s, th.orange);
    }
    geo = Geo::new(ed, lanes, s, hv, ha, ed.vscroll);

    // Far-left Bar height toggles: shrink / grow the strip only (never dock
    // panels, Captions window, or Transcript). Hit-tested before ruler / clips.
    if geo.bar.h > 0
        && lane_popout(
            ui,
            headers,
            geo.bar,
            "tl-bar-pop",
            if ed.areas_bar_exp {
                "Bar height: shrink the Areas bar (thin range lines stay on the timeline)"
            } else {
                "Bar height: grow the Areas bar"
            },
            ed.areas_bar_exp,
        )
    {
        ed.areas_bar_exp = !ed.areas_bar_exp;
    }
    if geo.cc.h > 0
        && lane_popout(
            ui,
            headers,
            geo.cc,
            "tl-cc-pop",
            if ed.cap_bar_exp {
                "Bar height: shrink the Captions bar"
            } else {
                "Bar height: grow the Captions bar"
            },
            ed.cap_bar_exp,
        )
    {
        ed.cap_bar_exp = !ed.cap_bar_exp;
    }

    let scroll = ed.scroll;
    let (wa, wb) = (warp.clone(), warp.clone());
    let t2x = move |t: f64| lanes.x + ((wa.d(t) - scroll) * pxps).round() as i32;
    let x2t = move |x: i32| wb.t(scroll + (x - lanes.x) as f64 / pxps);
    let track_at = |my: i32| -> Option<usize> { geo.track_at(my) };

    // ---- ruler (hover: a guide line and the time a click would land on)
    #[cfg(test)]
    crate::ui::audit::hscroll(ruler);
    time_ruler(ui, ruler, x2t(lanes.x), pxps, x2t(lanes.right()) - x2t(lanes.x), &t2x, &|t| short_tc(t, fps));
    // Highlights / Socials live in the Areas bar (not on the ruler face).
    let rb = ui.behave(id("tl-ruler"), ruler);
    if ui.hover(ruler) && ui.inp.pressed[1] {
        // On a marker's flag: that marker's menu; elsewhere the ruler's.
        let grab = 7 * s;
        let near = ed.markers.iter().enumerate().map(|(i, m)| (i, (t2x(m.t) - ui.inp.mx).abs())).filter(|&(_, d)| d <= grab).min_by_key(|&(_, d)| d).map(|(i, _)| i);
        match near {
            Some(i) => ed.marker_menu = Some((ui.inp.mx, ui.inp.my, i)),
            None => ed.ruler_menu = Some((ui.inp.mx, ui.inp.my, x2t(ui.inp.mx).max(0.0))),
        }
    }
    if rb.held {
        ed.program.playing = false;
        ed.program.position = ed.snap_frame(x2t(ui.inp.mx).clamp(0.0, ed.duration));
        ed.scrubbing = true;
    }
    let ruler_hover = rb.hovered && !rb.held && ed.drag.is_none();

    // ---- track rows (lanes + headers), clipped to their section
    for (i, lr, k) in geo.rows.iter().copied() {
        let sec = geo.sec[k];
        let band = Rect::new(body.x, sec.y, body.w, sec.h);
        if lr.bottom() < sec.y || lr.y > sec.bottom() {
            continue;
        }
        ui.c.push_clip(band);
        let alt = geo.rows.iter().position(|(t, _, _)| *t == i).unwrap_or(0) % 2 == 1;
        ui.c.fill_rect(lr, if alt { th.lane_alt } else { th.lane });
        ui.c.hline(body.x, body.right(), lr.bottom() - 1, 1, th.border);
        ui.c.pop_clip();
    }
    if geo.divider.h > 0 {
        let d = Rect::new(body.x, geo.divider.y, body.w, geo.divider.h);
        ui.c.fill_rect(d, if divider_hot { th.accent_dim } else { th.border });
        // Grip in the middle of the lanes.
        let (gx, gy) = (lanes.x + lanes.w / 2, d.cy());
        for k in -2..=2 {
            ui.c.fill_rect(Rect::new(gx + k * 6 * s - s, gy - s, 2 * s, 2 * s), if divider_hot { th.text } else { th.text_faint });
        }
    }

    #[cfg(test)]
    crate::ui::audit::hscroll(lanes);
    #[cfg(test)]
    for sec in geo.sec {
        crate::ui::audit::vscroll(sec);
    }
    // ---- clips
    if ed.fx_waves.poll() || ed.fx_waves.busy() {
        ui.st.animating = true; // (a render came in, or is coming: draw again)
    }
    let mixes = std::sync::Arc::new(ed.track_mixes(false));
    let sel = ed.selected.clone();
    let paths: std::collections::HashMap<u64, std::path::PathBuf> = ed.media.iter().map(|m| (m.id, m.info.path.clone())).collect();
    // What lies over clips (transition blocks spanning a cut, keyframes, tags)
    // is drawn after every clip, so a neighbour drawn later never covers it.
    let mut over: Vec<(Clip, Rect, Rect)> = Vec::new();
    // Volume lines are hit-tested last (lowest priority): fades, ducks, levels
    // and other overlays on the clip take the click when they overlap.
    let mut vol_hits: Vec<(usize, Rect, Rect)> = Vec::new();
    ed.tidy_compounds();
    for ci in 0..ed.clips.len() {
        let c = ed.clips[ci].clone();
        // A closed compound clip's clips show as one block (drawn below).
        if ed.closed_compound_of(c.id).is_some() {
            continue;
        }
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let x0 = t2x(c.start);
        let x1 = t2x(c.end());
        if x1 < lanes.x || x0 > lanes.right() || lr.bottom() < sec.y || lr.y > sec.bottom() {
            continue;
        }
        let cr = Rect::new(x0, lr.y + 2 * s, (x1 - x0).max(2), lr.h - 4 * s);
        // Film strip: one thumbnail per tile, from the key frame at that point of the source.
        let mut strip = Vec::new();
        if c.kind == TrackKind::Video && cr.w > 24 * s && ed.view.filmstrips {
            let hh = (12 * s).min(cr.h / 2);
            let th_h = cr.h - hh - 2 * s;
            let tile_w = (th_h * 16 / 9).max(8 * s);
            let vis = cr.intersect(&lanes);
            if let Some(path) = paths.get(&c.media) {
                let mut x = cr.x + ((vis.x - cr.x) / tile_w) * tile_w;
                while x < vis.right() && th_h > 6 * s {
                    let src = c.src_at(x2t(x));
                    if let Some(img) = ed.video.thumb(c.media, c.stream, path, src) {
                        strip.push((Rect::new(x, cr.y + hh + s, tile_w, th_h), img));
                    }
                    x += tile_w;
                }
            }
        }
        // Effects in the waveform: the rendered sound (when something changes it
        // beyond its level), and its level at each moment.
        let wave = if c.kind == TrackKind::Audio && ed.view.waveforms && ed.view.wave_fx {
            let rendered = match ed.wave_fx_sig(&c) {
                Some(sig) => {
                    let src = || ed.wave_source(&c);
                    let src = src();
                    ed.fx_waves.get(c.id, sig, move || src)
                }
                None => None,
            };
            Some(WaveFx { rendered, mixes: mixes.clone() })
        } else {
            None
        };
        let audio = if c.kind == TrackKind::Audio && ed.view.waveforms { ed.audio.get(c.media, c.stream) } else { None };
        let tr = &ed.tracks[c.track];
        ui.c.push_clip(sec);
        let offline = ed.is_offline(c.media);
        draw_clip(ui, &c, cr, sel.contains(&c.id), tr.enabled, tr.color, audio, &x2t, &strip, offline, wave.as_ref());
        if offline {
            let p = paths.get(&c.media).map(|p| p.display().to_string()).unwrap_or_default();
            ui.tip(cr.intersect(&sec), &format!("Media offline: the file is missing, so this clip doesn't play.
{p}
Put the file back, or use Replace media."));
        }
        vol_hits.push((ci, cr, sec.intersect(&lanes)));
        ui.c.pop_clip();
        over.push((c, cr, sec));
    }
    for (c, cr, sec) in &over {
        ui.c.push_clip(*sec);
        clip_marks(ui, ed, c, *cr, &t2x);
        ui.c.pop_clip();
    }
    // Closed compound clips: one block each on their top clip's track.
    for k in 0..ed.compounds.len() {
        if ed.compounds[k].open {
            continue;
        }
        let Some((tr, a, b, _)) = ed.compound_span(k) else { continue };
        let Some((lr, sec)) = geo.row(tr) else { continue };
        let cr = Rect::new(t2x(a), lr.y + 2 * s, (t2x(b) - t2x(a)).max(2), lr.h - 4 * s);
        if cr.right() < lanes.x || cr.x > lanes.right() {
            continue;
        }
        let link = ed.compounds[k].link;
        let n = ed.clips.iter().filter(|c| c.link == link).count();
        let sel = ed.clips.iter().any(|c| c.link == link && ed.selected.contains(&c.id));
        ui.c.push_clip(sec);
        ui.c.fill_round_rect(cr, 3 * s, crate::gfx::mix(th.title_clip, th.accent_dim, 128));
        // Stacked look: a second edge under the block.
        ui.c.hline(cr.x + 3 * s, cr.right() - 3 * s, cr.bottom() - 2 * s, s.max(1), with_alpha(th.clip_ink, 90));
        ui.c.stroke_rect(cr, if sel { 2 * s } else { 1 }, if sel { th.clip_ink } else { with_alpha(0, 170) });
        let label = format!("{}  ({n} clips)", ed.compounds[k].name);
        ui.text_left(Rect::new(cr.x + 6 * s, cr.y, (cr.w - 8 * s).max(0), ui.m.row_h.min(cr.h)), &label, th.clip_ink);
        ui.tip(cr, "A compound clip: its clips move, split and delete as one. Double-click or right-click > Open to see them; Break apart gives them back");
        ui.c.pop_clip();
    }

    // ---- headers (drawn after clips so they stay on top)
    let mut pick = None;
    let mut open_fx: Option<(usize, i32, i32)> = None;
    for (i, lr, k) in geo.rows.iter().copied() {
        let sec = geo.sec[k];
        if lr.bottom() < sec.y || lr.y > sec.bottom() {
            continue;
        }
        ui.c.push_clip(Rect::new(headers.x, sec.y, headers.w, sec.h));
        let hr = Rect::new(headers.x, lr.y, headers.w - 1, lr.h);
        ui.c.fill_rect(hr, th.panel);
        let linked = ed.follows_cuts(i);
        let trk = &mut ed.tracks[i];
        // Colour bar: click to pick the track colour.
        let bar = Rect::new(hr.x, hr.y, 6 * s, hr.h - 1);
        let bb = ui.behave(id_n("trk-color", i), bar);
        ui.tip(bar, "Track colour: click to change it");
        ui.c.fill_rect(bar, trk.color);
        if bb.hovered {
            ui.c.stroke_rect(bar, 1, th.clip_ink);
            ui.st.cursor = Cursor::Hand;
        }
        if bb.clicked {
            pick = Some((i, bar.right() + 2 * s, bar.y));
        }
        let ib = (ui.m.track_h - 12 * s).clamp(10 * s, 16 * s);
        let r1 = Rect::new(hr.right() - 2 * ib - 6 * s, hr.y + 3 * s, ib, ib);
        let r2 = Rect::new(hr.right() - ib - 4 * s, hr.y + 3 * s, ib, ib);
        // The track's own name in front; "A1" / "V1" small after it (or alone when unnamed).
        let left = if trk.kind == TrackKind::Audio { r1.x - ib - 4 * s } else { r1.x - 2 * s };
        let id_w = ui.measure(&trk.name) + 6 * s;
        if trk.label.is_empty() {
            ui.text_left(Rect::new(hr.x + 10 * s, hr.y + 3 * s, left - hr.x - 12 * s, ib), &trk.name, th.text);
        } else {
            let name_w = (left - hr.x - 14 * s - if ed.view.track_ids { id_w } else { 0 }).max(8 * s);
            let lab = trk.label.clone();
            ui.text_left(Rect::new(hr.x + 10 * s, hr.y + 3 * s, name_w, ib), &lab, th.text);
            let nw = ui.measure(&crate::gfx::font::ellipsize(&lab, name_w, s)).min(name_w);
            if ed.view.track_ids {
                let tn = trk.name.clone();
                ui.text_left(Rect::new(hr.x + 10 * s + nw + 6 * s, hr.y + 3 * s, id_w, ib), &tn, th.text_faint);
            }
        }
        // Flags at a glance (second line), as icons with tips: voice, captions,
        // linked / independent; then the channel effects button (audio).
        {
            let fy = hr.y + ib + 6 * s;
            let fh = (ui.m.text_h() + 2 * s).min(hr.bottom() - fy - 2 * s);
            if fh > 6 * s {
                let mut fx = hr.x + 10 * s;
                let fx_w = if trk.kind == TrackKind::Audio { ui.measure("Fx") + 12 * s } else { 0 };
                let room = hr.right() - 4 * s - fx_w - 3 * s;
                let mut tag = |ui: &mut Ui, icon: Icon, tip: &str, col: u32| {
                    let w = fh + 6 * s;
                    if fx + w > room {
                        return;
                    }
                    let r = Rect::new(fx, fy, w, fh);
                    ui.tip(r, tip);
                    // A small pill in the flag's colour, its icon inside.
                    ui.c.fill_round_rect(r, r.h / 2, with_alpha(col, if th.dark { 60 } else { 70 }));
                    ui.c.outline_fade(r, (r.h / 2) as f32, s as f32, col, col, 200);
                    ui.icon(r.shrink_xy(3 * s, s), icon, th.text);
                    fx += w + 3 * s;
                };
                if trk.kind == TrackKind::Audio {
                    if trk.voice {
                        tag(ui, Icon::Mic, "Voice: someone speaks on this channel (Quiet times listens to it)", th.tag_voice);
                    }
                    if trk.cc {
                        tag(ui, Icon::Captions, "Captions are made from this channel's speech", th.tag_captions);
                    }
                }
                if linked {
                    tag(ui, Icon::Link, "Linked: cut with the video (stays in sync). Right-click the header to change.", th.tag_linked);
                } else {
                    tag(ui, Icon::Unlink, "Independent: keeps running when the video is cut (music, ambience). Right-click the header to change.", th.tag_free);
                }
                if trk.kind == TrackKind::Audio {
                    let r = Rect::new(hr.right() - 4 * s - fx_w, fy, fx_w, fh);
                    let on = !trk.cfx.is_empty();
                    let b = ui.behave(id_n("trk-fx", i), r);
                    let col = ui.chip_face(r, r.h / 2, on, b.hovered);
                    ui.text_center(r, "Fx", col);
                    ui.tip(r, if on { "Channel effects (on): levels, clean-up and effects for everything on this channel" } else { "Channel effects: levels, clean-up and effects for everything on this channel (Alt+drop an effect here too)" });
                    if b.clicked {
                        open_fx = Some((i, r.x, r.bottom() + 2 * s));
                    }
                }
            }
        }
        // Right-click a track header: its options (flags, level, linked / independent, delete).
        if ui.hover(hr) && ui.inp.pressed[1] {
            ed.track_menu = Some((i, ui.inp.mx, ui.inp.my));
        }
        let vis_icon = if trk.kind == TrackKind::Video { Icon::Eye } else { Icon::Speaker };
        ui.tip(r1, if trk.kind == TrackKind::Video { "Show / hide this track" } else { "Mute / unmute this track" });
        ui.tip(r2, "Lock: clips on this track can't be moved, trimmed or cut");
        if ui.icon_button(id_n("trk-en", i), r1, vis_icon, trk.enabled) {
            trk.enabled = !trk.enabled;
        }
        if ui.icon_button(id_n("trk-lock", i), r2, Icon::Lock, trk.locked) {
            trk.locked = !trk.locked;
        }
        if trk.kind == TrackKind::Audio {
            // Solo
            let r0 = Rect::new(r1.x - ib - 2 * s, r1.y, ib, ib);
            let sb = ui.behave(id_n("trk-solo", i), r0);
            ui.tip(r0, "Solo: hear only the soloed tracks");
            // Solo: solid yellow when on, else a plain button.
            if trk.solo {
                ui.c.fill_round_rect(r0, 4 * s, th.solo);
            } else {
                ui.button_face(r0, 4 * s, &sb, true);
            }
            ui.text_center(r0, "S", if trk.solo { th.dark_ink } else { th.text_dim });
            if sb.clicked {
                trk.solo = !trk.solo;
            }
        }
        ui.c.hline(hr.x, hr.right(), hr.bottom() - 1, 1, th.border);
        ui.c.pop_clip();
        if trk.locked {
            ui.c.push_clip(sec);
            ui.c.fill_rect(Rect::new(lanes.x, lr.y, lanes.w, lr.h), with_alpha(0, 70));
            ui.c.pop_clip();
        }
    }
    if pick.is_some() {
        ed.color_picker = pick;
    }
    if open_fx.is_some() {
        ed.chan_fx = open_fx;
        ed.chan_fx_rec = false;
    }
    ui.c.vline(headers.right() - 1, body.y, body.bottom(), 1, th.border);

    // Region past the end of the sequence content.
    let end_x = t2x(ed.content_end().max(0.0));
    if !ed.clips.is_empty() && end_x < lanes.right() {
        let ex = end_x.max(lanes.x);
        ui.c.fill_rect(Rect::new(ex, ruler.y, lanes.right() - ex, ruler.h), with_alpha(0, 60));
    }
    if ruler_hover {
        let t = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
        let xx = t2x(t);
        ui.c.push_clip(lanes_all);
        ui.c.vline(xx, ruler.y, lanes.bottom(), 1, with_alpha(th.clip_ink, 90));
        let tc = short_tc(t, fps);
        let tw = ui.measure(&tc) + 8 * s;
        let tr = Rect::new((xx + 4 * s).min(lanes.right() - tw), ruler.y + ruler.h - 14 * s, tw, 12 * s);
        ui.c.fill_round_rect(tr, 2 * s, with_alpha(0, 180));
        ui.text_center(tr, &tc, th.text);
        ui.c.pop_clip();
    }

    // ---- drop from Media Library
    let (mx, my) = ui.mouse();
    let over_lanes = ui.inp.inside && lanes.contains(mx, my) && !ui.blocked;
    if let Some(md) = ed.media_drag.clone() {
        if md.active && over_lanes {
            let dur: f64 = md.media.iter().filter_map(|id| ed.media_item(*id)).map(|m| m.info.duration).sum();
            // Shift: free placement (no snapping to edges, playhead, markers).
            let free_place = ui.inp.mods.shift;
            let t = if free_place { x2t(mx).max(0.0) } else { snap_time(ed, x2t(mx).max(0.0), pxps, ed.view.snap_px * s as f64) };
            let x0 = t2x(t);
            ui.c.push_clip(lanes);
            ui.c.fill_rect(Rect::new(x0, lanes.y, (t2x(t + dur) - x0).max(2), lanes.h), with_alpha(th.accent, 45));
            ui.c.vline(x0, lanes.y, lanes.bottom(), 2 * s, th.accent_hover);
            ui.c.pop_clip();
            if ui.inp.released[0] {
                let target = track_at(my);
                let mut at = t;
                let mut n = 0;
                // Ctrl: free / new tracks; Alt: cut there and make room.
                ed.place = super::editor::Place { new_track: ui.inp.mods.ctrl, split_insert: ui.inp.mods.alt };
                for mid in &md.media {
                    let d = ed.media_item(*mid).map(|m| m.info.duration).unwrap_or(0.0);
                    let ok = match md.stream {
                        Some(st) => ed.add_stream(*mid, st, at, target),
                        None => ed.request_add(*mid, at, target),
                    };
                    if ok {
                        at += d;
                        n += 1;
                    }
                }
                ed.place = Default::default();
                if n > 0 {
                    let what = if n > 1 { format!("{n} files") } else { "Inserted".into() };
                    out.push(Action::Notify(format!("{what} at {}", ed.timecode(t))));
                }
                ed.media_drag = None;
            }
        }
    }
    // ---- a title dragged from the Titles panel (the media rules: Shift free, Ctrl exact, Alt room)
    if let Some((d, _, true)) = ed.title_new_drag.clone() {
        if over_lanes {
            let len = d.len.max(0.5);
            let t = if ui.inp.mods.shift { x2t(mx).max(0.0) } else { snap_time(ed, x2t(mx).max(0.0), pxps, ed.view.snap_px * s as f64) };
            let x0 = t2x(t);
            let row = ed.tracks.iter().position(|t| t.titles).and_then(|tt| geo.row(tt)).map(|(lr, _)| lr).unwrap_or(lanes);
            ui.c.push_clip(lanes);
            ui.c.fill_rect(Rect::new(x0, row.y, (t2x(t + len) - x0).max(2), row.h), with_alpha(th.title_clip, 120));
            ui.c.vline(x0, lanes.y, lanes.bottom(), 2 * s, th.title_clip);
            ui.c.pop_clip();
            if ui.inp.released[0] {
                let place = super::editor::Place { new_track: ui.inp.mods.ctrl, split_insert: ui.inp.mods.alt };
                ed.place_title(*d, t, place);
                out.push(Action::Notify(format!("Title placed at {} (double-click it to change it)", ed.timecode(t))));
                ed.title_new_drag = None;
            }
        }
    }
    // ---- a highlight dragged from the library (Alt when dropping: make room for it)
    if let Some((hid, start, moved)) = ed.highlight_drag {
        let moved = moved || (mx - start.0).abs() > 6 * s || (my - start.1).abs() > 6 * s;
        ed.highlight_drag = Some((hid, start, moved));
        if moved && over_lanes {
            let len = ed.highlights.iter().find(|h| h.id == hid).map_or(0.0, |h| h.len);
            let t = if ui.inp.mods.shift { x2t(mx).max(0.0) } else { snap_time(ed, x2t(mx).max(0.0), pxps, ed.view.snap_px * s as f64) };
            let x0 = t2x(t);
            ui.c.push_clip(lanes);
            ui.c.fill_rect(Rect::new(x0, lanes.y, (t2x(t + len) - x0).max(2), lanes.h), with_alpha(th.mark_highlight, 50));
            ui.c.vline(x0, lanes.y, lanes.bottom(), 2 * s, th.mark_highlight);
            ui.c.pop_clip();
            ui.st.cursor = Cursor::Move;
            if ui.inp.released[0] {
                let n = ed.place_highlight(hid, t, ui.inp.mods.alt);
                out.push(Action::Notify(format!("Highlight placed at {} ({n} clip(s)){}", ed.timecode(t), if ui.inp.mods.alt { ", everything after moved to make room" } else { "" })));
                ed.highlight_drag = None;
            }
        }
        if !ui.inp.down[0] {
            ed.highlight_drag = None;
        }
    }
    // ---- an effect / transition dragged from the Effects panel
    if let Some((fid, _, true)) = ed.fx_drag.clone() {
        if over_lanes {
            let under = track_at(my).and_then(|tr| ed.clips.iter().find(|c| c.track == tr && x2t(mx) >= c.start && x2t(mx) < c.end()).cloned());
            if let Some(c) = &under {
                if let Some((lr, _)) = geo.row(c.track) {
                    let (x0, x1) = (t2x(c.start), t2x(c.end()));
                    ui.c.push_clip(lanes);
                    // Drop: the whole clip; Shift: a part of it (placed); Alt: the whole channel.
                    let alt = ui.inp.mods.alt;
                    let loose = super::effects_panel::placeable(&fid) && ui.inp.mods.shift && !alt;
                    if super::effects_panel::is_transition(&fid) {
                        // The edge it would go on.
                        let xe = if x2t(mx) - c.start < c.end() - x2t(mx) { x0 } else { x1 };
                        ui.c.fill_rect(Rect::new(xe - 3 * s, lr.y, 6 * s, lr.h), with_alpha(th.accent_hover, 200));
                    } else if let Some((tr, a, len)) = ed.region_spot(&fid, c.id, x2t(mx)).filter(|_| loose) {
                        // Where the 3 s placed effect would go (on the linked track for a sound on video).
                        if let Some((rr, _)) = geo.row(tr) {
                            let (xa, xb) = (t2x(a), t2x(a + len));
                            let br = Rect::new(xa, rr.y + s, (xb - xa).max(2 * s), rr.h - 2 * s);
                            ui.c.fill_rect(br, with_alpha(th.accent_hover, 50));
                            ui.c.stroke_rect(br, 2 * s, th.accent_hover);
                        }
                        ui.tip_hot(Rect::new(mx - 2, my - 2, 4, 4), "Shift+drop: placed here for 3 s (drag its ends after). Without Shift: the whole clip; Alt: the whole channel.");
                    } else if alt && !super::effects_panel::is_transition(&fid) {
                        // The whole channel.
                        ui.c.fill_rect(Rect::new(lanes.x, lr.y + s, lanes.w, lr.h - 2 * s), with_alpha(th.accent_hover, 40));
                        ui.c.stroke_rect(Rect::new(lanes.x, lr.y + s, lanes.w, lr.h - 2 * s), 2 * s, th.accent_hover);
                        ui.tip_hot(Rect::new(mx - 2, my - 2, 4, 4), "Alt+drop: on the whole channel (its Fx button changes it)");
                    } else {
                        ui.c.stroke_rect(Rect::new(x0, lr.y + s, x1 - x0, lr.h - 2 * s), 2 * s, th.accent_hover);
                    }
                    ui.c.pop_clip();
                }
            }
            if ui.inp.released[0] {
                ed.fx_drag = None;
                let msg = match under {
                    Some(c) => {
                        let shift = ui.inp.mods.shift;
                        let alt = ui.inp.mods.alt;
                        let tr = super::effects_panel::is_transition(&fid) || fid.starts_with("snd:");
                        let r = if alt && !tr && fid != super::effects_panel::FLOATER {
                            ed.channel_effect(&fid, c.id)
                        } else if !super::effects_panel::placeable(&fid) || (!shift && fid != super::effects_panel::FLOATER) {
                            ed.drop_effect(&fid, c.id, x2t(mx))
                        } else {
                            let r = ed.place_region(&fid, c.id, x2t(mx));
                            // The colour floater without Shift: over the whole clip.
                            if let (false, Ok(_), Some(g)) = (shift, &r, ed.fx_sel) {
                                ed.fill_region(g);
                            }
                            if fid == super::effects_panel::FLOATER && r.is_ok() {
                                ed.fx_tab = 1;
                                out.push(Action::ShowPanel(PanelId::Effects));
                            }
                            r
                        };
                        match r {
                            Ok(m) | Err(m) => m,
                        }
                    }
                    None => "Drop it on a clip".to_string(),
                };
                out.push(Action::Notify(msg));
            }
        }
    }
    // ---- files dropped from the OS onto the timeline
    if let Some((ids, dx, dy)) = ed.dropped.clone() {
        if lanes.contains(dx, dy) {
            let mut t = if ui.inp.mods.shift { x2t(dx).max(0.0) } else { snap_time(ed, x2t(dx).max(0.0), pxps, ed.view.snap_px * s as f64) };
            let target = track_at(dy);
            ed.place = super::editor::Place { new_track: ui.inp.mods.ctrl, split_insert: ui.inp.mods.alt };
            for mid in ids {
                let d = ed.media_item(mid).map(|m| m.info.duration).unwrap_or(0.0);
                if ed.request_add(mid, t, target) {
                    t += d;
                }
            }
            ed.dropped = None;
        }
    }

    // ---- markers and In / Out on the ruler (lines through the lanes)
    {
        ui.c.push_clip(lanes_all);
        if ed.mark_in.is_some() || ed.mark_out.is_some() {
            let (a, b) = ed.in_out();
            let (xa, xb) = (t2x(a), t2x(b));
            ui.c.fill_rect(Rect::new(xa, ruler.y, (xb - xa).max(1), ruler.h), with_alpha(th.accent, 60));
            for (t, set) in [(a, ed.mark_in.is_some()), (b, ed.mark_out.is_some())] {
                if set {
                    let xx = t2x(t);
                    ui.c.vline(xx, ruler.y, lanes.bottom(), s.max(1), with_alpha(th.accent_hover, 150));
                }
            }
        }
        // Beats in music: thin ticks along the bottom of the ruler (clips snap to them).
        if !ed.beats.is_empty() {
            let (lo, hi) = (scroll - 1.0, scroll + visible + 1.0);
            let from = ed.beats.partition_point(|t| *t < lo);
            let tall = (ruler.h / 4).max(3 * s);
            for t in ed.beats[from..].iter().take_while(|t| **t <= hi) {
                ui.c.vline(t2x(*t), ruler.bottom() - tall, ruler.bottom(), s.max(1), with_alpha(th.accent, 170));
            }
        }
        for (t, who, text) in &ed.team_notes {
            let xx = t2x(*t);
            if xx < lanes.x - 8 * s || xx > lanes.right() + 8 * s {
                continue;
            }
            let w = 4 * s;
            let cy = ruler.bottom() - w - s;
            ui.c.fill_triangle([(xx - w, cy), (xx, cy - w), (xx + w + 1, cy)], th.orange);
            ui.c.fill_triangle([(xx - w, cy), (xx + w + 1, cy), (xx, cy + w)], th.orange);
            if ruler.contains(ui.inp.mx, ui.inp.my) && (ui.inp.mx - xx).abs() <= w + 2 * s && ui.inp.my >= cy - w - 2 * s {
                let line = format!("{who}: {}  {}", text.replace('\n', " "), short_tc(*t, fps));
                ui.text(xx + w + 3 * s, cy - ui.m.row_h / 2, &line, th.orange);
            }
        }
        for m in &ed.markers {
            let mcol = m.kind.color();
            let xx = t2x(m.t);
            if xx < lanes.x - 8 * s || xx > lanes.right() + 8 * s {
                continue;
            }
            ui.c.vline(xx, ruler.y + ruler.h / 2, lanes.bottom(), 1, with_alpha(mcol, 90));
            let w = 5 * s;
            ui.c.fill_triangle([(xx - w, ruler.y + 2 * s), (xx + w + 1, ruler.y + 2 * s), (xx, ruler.y + 2 * s + 2 * w)], mcol);
            if ruler.contains(ui.inp.mx, ui.inp.my) && (ui.inp.mx - xx).abs() <= w + 2 * s {
                let name = format!("{}: {}  {}   (right-click: rename, change, delete)", m.kind.label(), m.name, short_tc(m.t, fps));
                ui.text(xx + w + 3 * s, ruler.y + 2 * s, &name, mcol);
            }
        }
        ui.c.pop_clip();
    }

    let zoom_zone: Rect;
    // ---- zoom corner (bottom right): hover or click the magnifier for - / + / Fit
    {
        let zc = (hbar.h + 10 * s).max(20 * s);
        let corner = Rect::new(hbar.right() - zc, hbar.y + hbar.h - zc.min(hbar.h + 8 * s), zc, zc.min(hbar.h + 8 * s));
        let (zoom, zone) = zoom_corner(ui, "tl-zoom", corner, &mut ed.zoom_pinned, &mut ed.zoom_open);
        zoom_zone = zone;
        let mt = scroll + visible / 2.0;
        let zoom_to = match zoom {
            Some(Zoom::Out) => Some((ed.zoom / 1.5).max(0.5)),
            Some(Zoom::In) => Some((ed.zoom * 1.5).min(4000.0)),
            Some(Zoom::Fit) => {
                // The whole edit fills the lanes.
                let end = warp.d(ed.content_end()).max(1.0);
                ed.zoom = (lanes.w as f64 / (end * 1.03) / s as f64).clamp(0.5, 4000.0);
                ed.scroll = 0.0;
                None
            }
            None => None,
        };
        if let Some(z) = zoom_to {
            // Keep the middle of the view in place.
            ed.zoom = z;
            ed.scroll = (mt - lanes.w as f64 / 2.0 / (z * s as f64)).max(0.0);
        }
    }

    // ---- Areas bar: socials + highlights + cut/quiet/review (under the ruler)
    if ed.hl_timeline {
        highlight_tint(ui, ed, lanes, &t2x);
    }
    if ed.shot_timeline {
        social_tint(ui, ed, lanes, &t2x);
    }
    let area_rclick = draw_areas_bar(ui, ed, lanes, ruler, geo.bar, headers, &t2x, &x2t, pxps, out);
    // ---- level points on audio tracks (the mixer follows them)
    let level_rclick = draw_levels(ui, ed, lanes, &geo, &t2x, &x2t);
    let level_rclick = draw_ducks(ui, ed, lanes, &geo, &t2x, &x2t) || level_rclick;
    let level_rclick = draw_speed_zones(ui, ed, lanes, &geo, &t2x, &x2t, out) || level_rclick;
    let level_rclick = draw_fx_regions(ui, ed, lanes, &geo, &t2x, &x2t) || level_rclick;
    draw_fade_bumpers(ui, ed, lanes, &geo, &t2x, &x2t);
    // Volume line after overlays so fade handles (and ducks / levels) always win.
    for (ci, cr, area) in vol_hits {
        clip_volume(ui, ed, ci, cr, area);
    }
    // ---- titles on the Titles row: like clips (click selects, drag moves, edges trim,
    // double-click opens the Title designer, right-click for its menu, Delete removes it)
    // A right click on a title opens only its menu (not the lane's as well).
    let mut title_rclick = false;
    if let Some(tt) = ed.tracks.iter().position(|t| t.titles) {
        if let Some((lr, sec)) = geo.row(tt) {
            let band = lr.intersect(&sec).intersect(&lanes);
            if !ui.inp.down[0]
                && ed.title_drag.take().is_some() {
                    // Back in time order, keeping the selection.
                    let sel = ed.title_sel.and_then(|i| ed.titles.get(i).cloned());
                    ed.titles.sort_by(|a, b| a.start.total_cmp(&b.start));
                    ed.title_sel = sel.and_then(|t| ed.titles.iter().position(|x| *x == t));
                }
            if band.h > 6 * s && !ed.titles.is_empty() {
                ui.c.push_clip(band);
                let (mut open, mut menu) = (None, None);
                let snap = |ed: &Editor, t: f64| if ui.inp.mods.shift { t.max(0.0) } else { ed.snap_frame(t.max(0.0)) };
                for i in 0..ed.titles.len() {
                    let t = ed.titles[i].clone();
                    let (xa, xb) = (t2x(t.start), t2x(t.end));
                    if xb < lanes.x || xa > lanes.right() {
                        continue;
                    }
                    let r = Rect::new(xa, lr.y + 2 * s, (xb - xa).max(6 * s), (lr.h - 4 * s).max(10 * s));
                    let grab = (6 * s).min(r.w / 3);
                    let sel = ed.title_sel == Some(i);
                    for (part, pr) in [(0u8, Rect::new(r.x, r.y, grab, r.h)), (1, Rect::new(r.right() - grab, r.y, grab, r.h)), (2, Rect::new(r.x + grab, r.y, (r.w - 2 * grab).max(1), r.h))] {
                        let b = ui.behave(id_n(&format!("title-{part}"), i), pr);
                        if b.hovered {
                            ui.st.cursor = if part == 2 { Cursor::Move } else { Cursor::ResizeH };
                        }
                        if b.held && ui.inp.pressed[0] {
                            ed.record_edit("Move title");
                            ed.title_sel = Some(i);
                            ed.selected.clear();
                            ed.title_drag = Some((i, part, x2t(ui.inp.mx) - t.start));
                            ed.banner_press = Some(ui.inp.mx);
                            let now = std::time::Instant::now();
                            if ed.title_click.is_some_and(|(k, at)| k == i && now.duration_since(at).as_millis() < 400) {
                                open = Some(i);
                                ed.title_click = None;
                            } else {
                                ed.title_click = Some((i, now));
                            }
                        }
                        let moved = ed.banner_press.is_some_and(|x| (ui.inp.mx - x).abs() > 3 * s);
                        if b.held && moved && ed.title_drag.is_some_and(|d| d.0 == i && d.1 == part) {
                            let off = ed.title_drag.map_or(0.0, |d| d.2);
                            let x = x2t(ui.inp.mx);
                            let (st, en) = (ed.titles[i].start, ed.titles[i].end);
                            match part {
                                0 => ed.titles[i].start = snap(ed, x).min(en - 0.2),
                                1 => ed.titles[i].end = snap(ed, x).max(st + 0.2),
                                _ => {
                                    let ns = snap(ed, x - off);
                                    ed.titles[i].start = ns;
                                    ed.titles[i].end = ns + (en - st);
                                }
                            }
                        }
                        if b.hovered && ui.inp.pressed[1] {
                            menu = Some((ui.inp.mx, ui.inp.my, i));
                            ed.title_sel = Some(i);
                        }
                    }
                    let col = th.title_clip;
                    ui.c.fill_round_rect(r, 3 * s, with_alpha(col, if sel { 250 } else { 205 }));
                    ui.c.stroke_rect(r, if sel { 2 * s } else { 1 }, if sel { th.clip_ink } else { with_alpha(0, 170) });
                    ui.c.fill_rect(Rect::new(r.x + 2 * s, r.y + r.h / 3, s.max(1), r.h / 3), with_alpha(0xFF_FFFF, 160));
                    ui.c.fill_rect(Rect::new(r.right() - 3 * s, r.y + r.h / 3, s.max(1), r.h / 3), with_alpha(0xFF_FFFF, 160));
                    if r.w > 24 * s {
                        ui.c.push_clip(r.shrink(grab).intersect(&band));
                        ui.text_left(Rect::new(r.x + grab + 2 * s, r.y, r.w - 2 * grab, r.h), &format!("T  {}", ed.titles[i].label()), th.clip_ink);
                        ui.c.pop_clip();
                    }
                    ui.tip_hot(r, &format!("Title: {} - drag to move, edges to trim, double-click to change it in the Title designer, right-click for more, Delete removes it", ed.titles[i].label()));
                }
                ui.c.pop_clip();
                if let Some(i) = open {
                    ed.title_drag = None;
                    out.push(Action::OpenTitleDesigner(Some(i)));
                }
                if menu.is_some() {
                    ed.title_menu = menu;
                    title_rclick = true;
                }
            }
        }
    }
    // ---- the Captions lane (between video and audio): a block per caption.
    // Click: show it in the Transcript panel; drag its sides to time it, its
    // middle to move it; a line across every track shows the edge being set.
    // Far-left Bar height only expands / minimizes this banner (never Captions window).
    if geo.cc.h > 0 {
        let lane = geo.cc;
        ui.c.fill_rect(Rect::new(headers.x, lane.y, lanes.right() - headers.x, lane.h), th.lane_alt);
        ui.c.hline(headers.x, lanes.right(), lane.bottom() - 1, 1, th.border);
        // After chrome fill so Minus / Plus stays visible (hit claimed earlier).
        draw_lane_height(ui, headers, lane, "tl-cc-pop", ed.cap_bar_exp);
        let cc_label_x = headers.x + 22 * s;
        let cc_label = Rect::new(cc_label_x, lane.y, (headers.right() - cc_label_x).max(0), lane.h);
        ui.text_left(cc_label, &format!("Captions ({})", ed.captions.len()), th.text_dim);
        ui.tip(
            cc_label,
            "Captions lane. Far-left Bar height shrinks or grows this banner. Click a caption (or this label) for Transcript details; toolbar Captions chip hides the lane. Top-right menus open the Captions window.",
        );
        // Label click: Transcript details (not the Captions window).
        if ui.press(id("tl-cc-label"), cc_label).clicked && !ed.captions.is_empty() {
            let at = ed.captions.iter().position(|c| ed.program.position >= c.start && ed.program.position < c.end).unwrap_or(0);
            out.push(Action::ShowCaption(at));
        }
        if !ui.inp.down[0] {
            ed.cap_drag = None;
        }
        if ed.cap_bar_exp {
        ui.c.push_clip(lane);
        let mut go = None;
        let n = ed.captions.len();
        let grab = (5 * s).max(3);
        for i in 0..n {
            let c = ed.captions[i].clone();
            let (xa, xb) = (t2x(c.start), t2x(c.end));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            let r = Rect::new(xa, lane.y + s, (xb - xa).max(3), lane.h - 2 * s);
            let now = ed.program.position >= c.start && ed.program.position < c.end;
            let dragging = ed.cap_drag.is_some_and(|d| d.0 == i);
            let mut hovered = false;
            for (part, pr) in [(0u8, Rect::new(r.x - grab / 2, r.y, grab, r.h)), (1, Rect::new(r.right() - grab / 2, r.y, grab, r.h)), (2, Rect::new(r.x + grab / 2, r.y, (r.w - grab).max(1), r.h))] {
                let b = ui.behave(id_n(&format!("cc-lane{part}"), i), pr);
                hovered |= b.hovered;
                if part < 2 && (b.hovered || b.held) {
                    ui.st.cursor = Cursor::ResizeH;
                }
                if b.held && ui.inp.pressed[0] {
                    ed.cap_drag = Some((i, part, x2t(ui.inp.mx) - c.start, false));
                    ed.banner_press = Some(ui.inp.mx);
                }
                if b.clicked && part == 2 && ed.banner_press.is_none_or(|x| (ui.inp.mx - x).abs() <= 3 * s) {
                    go = Some(i);
                }
            }
            let base = if now { th.caption_now } else { th.caption_clip };
            ui.c.fill_round_rect(r, 3 * s, with_alpha(base, if hovered || dragging { 245 } else { 205 }));
            ui.c.stroke_rect(r, if dragging { 2 * s } else { 1 }, if dragging { th.accent } else { with_alpha(0, 160) });
            // Handles.
            ui.c.fill_rect(Rect::new(r.x + s, r.y + r.h / 4, s.max(1) * 2, r.h / 2), with_alpha(0, 120));
            ui.c.fill_rect(Rect::new(r.right() - 3 * s, r.y + r.h / 4, s.max(1) * 2, r.h / 2), with_alpha(0, 120));
            if r.w > 20 * s {
                ui.c.push_clip(r.shrink_xy(4 * s, 0).intersect(&lane));
                ui.text_left(r.shrink_xy(5 * s, 0), &c.text.replace('\n', " "), th.dark_ink);
                ui.c.pop_clip();
            }
            ui.tip_hot(r, &format!("{}  ({:.1} s) - drag the sides to time it, the middle to move it; click: Transcript", c.text, c.end - c.start));
        }
        ui.c.pop_clip();
        // Dragging: within its neighbours, at least MIN_LEN long, snapped to frames
        // (Shift: free), with a line over every track at the edge being set.
        if let Some((i, part, off, recorded)) = ed.cap_drag {
            let moved = ed.banner_press.is_some_and(|x| (ui.inp.mx - x).abs() > 3 * s);
            if moved && i < ed.captions.len() {
                if !recorded {
                    // One undo step per drag (a plain click makes none).
                    ed.record_edit("Time caption");
                    ed.cap_drag = Some((i, part, off, true));
                }
                let raw = x2t(ui.inp.mx).max(0.0);
                let t = if ui.inp.mods.shift { raw } else { ed.snap_frame(raw) };
                let min = super::captions::MIN_LEN;
                let lo = if i > 0 { ed.captions[i - 1].end } else { 0.0 };
                let hi = ed.captions.get(i + 1).map_or(f64::MAX, |c| c.start);
                let (a, b) = (ed.captions[i].start, ed.captions[i].end);
                let (na, nb) = match part {
                    0 => (t.clamp(lo, b - min), b),
                    1 => (a, t.clamp(a + min, hi)),
                    _ => {
                        let len = b - a;
                        let na = (if ui.inp.mods.shift { raw - off } else { ed.snap_frame(raw - off) }).clamp(lo, (hi - len).max(lo));
                        (na, na + len)
                    }
                };
                ed.captions[i].start = na;
                ed.captions[i].end = nb;
                let edge = if part == 1 { nb } else { na };
                let ex = t2x(edge);
                ui.c.push_clip(lanes);
                ui.c.vline(ex, lanes.y, lanes.bottom(), s.max(1), with_alpha(th.caption_now, 220));
                ui.c.pop_clip();
                ui.st.cursor = if part == 2 { Cursor::Move } else { Cursor::ResizeH };
            }
        }
        if let Some(i) = go {
            out.push(Action::ShowCaption(i));
        }
        } // cap_bar_exp: caption blocks
    }

    // ---- lane interaction
    let edge_px = (5 * s).max(4);
    // Clip under the pointer and which edge (if near one).
    let hit = |ed: &Editor, mx: i32, my: i32| -> Option<(u64, Option<Edge>)> {
        let tr = track_at(my)?;
        // A closed compound clip's block: the whole compound (its clips move together; no trimming).
        for k in 0..ed.compounds.len() {
            if ed.compounds[k].open {
                continue;
            }
            if let Some((ktr, a, b, top)) = ed.compound_span(k) {
                if ktr == tr && mx >= t2x(a) && mx < t2x(b).max(t2x(a) + 2) {
                    return Some((top, None));
                }
            }
        }
        let c = ed.clips.iter().rev().find(|c| c.track == tr && mx >= t2x(c.start) && mx < t2x(c.end()).max(t2x(c.start) + 2) && ed.closed_compound_of(c.id).is_none())?;
        let (x0, x1) = (t2x(c.start), t2x(c.end()));
        let zone = edge_px.min((x1 - x0) / 3);
        let edge = if mx - x0 < zone {
            Some(Edge::Left)
        } else if x1 - mx <= zone {
            Some(Edge::Right)
        } else {
            None
        };
        Some((c.id, edge))
    };
    let lanes_id = id("tl-lanes");
    let lane_hover = ui.hover(lanes) && !ui.blocked && !zoom_zone.contains(mx, my);
    transition_marks(ui, ed, &geo, lanes, &t2x, &x2t);
    let free = ui.st.active == 0 && ed.drag.is_none();
    let pressed = lane_hover && free && ui.inp.pressed[0];
    let mid_pressed = lane_hover && free && ui.inp.pressed[2];
    if pressed || mid_pressed {
        ui.st.active = lanes_id;
    }
    let held = ui.st.active == lanes_id && ui.inp.down[0];
    let mods = ui.inp.mods;
    let snap_tol = if ed.snapping && !mods.shift { ed.view.snap_px * s as f64 / pxps } else { 0.0 };

    // Closable gaps: a red X in each (click its arms to close the gap).
    let mut gap_hot = None;
    if ed.drag.is_none() && matches!(ed.tool, Tool::Select | Tool::Ripple | Tool::Slip | Tool::Crop) {
        let mut seen: Vec<(u64, u64)> = Vec::new();
        ui.c.push_clip(lanes);
        for (track, a, b) in ed.closable_gaps() {
            if seen.contains(&(a.to_bits(), b.to_bits())) {
                continue;
            }
            seen.push((a.to_bits(), b.to_bits()));
            let Some((lr, sec)) = geo.row(track) else { continue };
            if lr.cy() < sec.y || lr.cy() >= sec.bottom() {
                continue;
            }
            let (xa, xb) = (t2x(a), t2x(b));
            let size = (10 * s).min((xb - xa) - 4 * s).min(lr.h - 6 * s);
            if size < 6 * s {
                continue;
            }
            let (cx, cy) = ((xa + xb) / 2, lr.y + lr.h / 2);
            let xr = Rect::new(cx - size / 2, cy - size / 2, size, size);
            let hot = lane_hover && Rect::new(xr.x - 2 * s, xr.y - 2 * s, xr.w + 4 * s, xr.h + 4 * s).contains(mx, my);
            let col = if hot { th.mark_area_hot } else { with_alpha(th.mark_area, 200) };
            let w = if hot { 3 * s } else { 2 * s };
            ui.c.line(xr.x, xr.y, xr.right(), xr.bottom(), w, col);
            ui.c.line(xr.x, xr.bottom(), xr.right(), xr.y, w, col);
            if hot {
                gap_hot = Some((a, b));
                ui.st.cursor = Cursor::Hand;
            }
        }
        ui.c.pop_clip();
    }

    // Right-click a clip: its menu (the clip's group is selected); an empty
    // part of a track: the track's menu (level points, options...).
    // A transition's mark on a clip (the row's height): its own menu.
    let tr_hit = track_at(my).and_then(|tr| {
        geo.row(tr)?;
        let half = 0.5 / ed.fps.max(1.0);
        ed.clips.iter().filter(|c| c.track == tr && c.kind == TrackKind::Video).find_map(|c| {
            if let Some(t) = &c.tin {
                let joined = ed.clips.iter().any(|p| p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half);
                let from = if joined { c.start - t.lead() } else { c.start };
                let (a, b) = (t2x(from), t2x(from + t.dur).max(t2x(from) + 6 * s));
                if mx >= a && mx <= b {
                    return Some((c.id, true));
                }
            }
            if let Some(t) = &c.tout {
                let w = (t2x(c.end()) - t2x(c.end() - t.dur)).max(6 * s);
                if mx >= t2x(c.end()) - w && mx <= t2x(c.end()) {
                    return Some((c.id, false));
                }
            }
            None
        })
    });
    if tr_hit.is_some() {
        ui.tip_hot(Rect::new(mx - 2, my - 2, 4, 4), "Transition: click to select it (drag its sides to change the length, Delete removes it, settings in the Inspector); right-click for its kind and sound");
    }
    if let (true, Some((cid, at_start))) = (lane_hover && ui.inp.pressed[1] && ed.drag.is_none() && !level_rclick && !area_rclick && !title_rclick, tr_hit) {
        ed.tr_menu = Some((mx, my, cid, at_start));
    } else if lane_hover && ui.inp.pressed[1] && ed.drag.is_none() && !level_rclick && !area_rclick && !title_rclick {
        if let Some((cid, _)) = hit(ed, mx, my) {
            if !ed.selected.contains(&cid) {
                ed.selected = ed.group_of(cid);
            }
            ed.clip_menu = Some((mx, my, cid, x2t(mx).max(0.0)));
            ed.clip_sub = None;
        } else if let Some(tr) = track_at(my) {
            ed.lane_menu = Some((mx, my, tr, x2t(mx).max(0.0)));
        }
    }
    match ed.tool {
        Tool::Area | Tool::Suggest | Tool::Highlight | Tool::Shot => {
            // Drag across the timeline to mark an area, highlight, or shot (snaps like clips do);
            // Cut area with Ctrl held suggests a cut instead.
            let suggest = ed.tool == Tool::Suggest || (ed.tool == Tool::Area && mods.ctrl);
            use super::editor::areas::MarkKind;
            if lane_hover || held {
                ui.st.cursor = Cursor::ResizeH;
            }
            let snapped = |ed: &Editor, x: i32| if mods.shift { x2t(x).max(0.0) } else { snap_time(ed, x2t(x).max(0.0), pxps, ed.view.snap_px * s as f64) };
            if pressed {
                ed.area_new = Some(snapped(ed, mx));
            }
            if let Some(t0) = ed.area_new {
                let t1 = snapped(ed, mx);
                let (a, b) = (t0.min(t1), t0.max(t1));
                let col = match ed.tool {
                    _ if suggest => th.mark_suggest,
                    Tool::Area => th.mark_area,
                    Tool::Highlight => th.mark_highlight,
                    Tool::Shot => th.keyframe_social,
                    _ => th.mark_suggest,
                };
                ui.c.push_clip(lanes);
                ui.c.fill_rect(Rect::new(t2x(a), lanes.y, (t2x(b) - t2x(a)).max(1), lanes.h), with_alpha(col, 50));
                ui.c.vline(t2x(a), lanes.y, lanes.bottom(), s.max(1), col);
                ui.c.vline(t2x(b), lanes.y, lanes.bottom(), s.max(1), col);
                let label = format!("{:.2} s", b - a);
                let lw = ui.measure(&label) + 10 * s;
                let lr = Rect::new(t2x(b) + 4 * s, (my - 10 * s).max(lanes.y), lw, ui.m.text_h() + 6 * s);
                ui.c.fill_round_rect(lr, 3 * s, with_alpha(0, 180));
                ui.text_center(lr, &label, th.clip_ink);
                ui.c.pop_clip();
                if !ui.inp.down[0] && ed.tool == Tool::Highlight {
                    ed.area_new = None;
                    let msg = if b - a >= 0.2 && ed.add_highlight(a, b).is_some() { format!("Highlighted {:.1} s (in the Media Library under Highlights)", b - a) } else { "Drag across the timeline to highlight a stretch (at least 0.2 s)".to_string() };
                    out.push(Action::Notify(msg));
                } else if !ui.inp.down[0] && ed.tool == Tool::Shot {
                    ed.area_new = None;
                    let msg = if b - a >= 0.2 && ed.add_shot(a, b).is_some() {
                        format!("Social {:.1} s — Vertical / Zoom tracking writes blue keys; export this Social to use them", b - a)
                    } else {
                        "Drag across the timeline to mark a Social (at least 0.2 s)".to_string()
                    };
                    out.push(Action::Notify(msg));
                } else if !ui.inp.down[0] {
                    ed.area_new = None;
                    let (kind, closed) = if !suggest { (MarkKind::Cut, true) } else { (MarkKind::Review, false) };
                    let msg = match ed.add_area(a, b, kind, "", closed) {
                        Some(_) if closed => "Area flagged to cut: left out when playing; click its strip to keep it, Finish cuts it".to_string(),
                        Some(_) => "Suggested cut added (open: nothing is cut until its flag is closed)".to_string(),
                        None => "Drag across the timeline to mark an area (at least 0.2 s)".to_string(),
                    };
                    out.push(Action::Notify(msg));
                }
            }
        }
        Tool::Duck => {
            // Drag across an audio track: duck it there; a click: a level point.
            if lane_hover || held {
                ui.st.cursor = Cursor::ResizeH;
            }
            let at = |ed: &Editor, x: i32| if mods.shift { x2t(x).max(0.0) } else { snap_time(ed, x2t(x).max(0.0), pxps, ed.view.snap_px * s as f64) };
            if pressed {
                match track_at(my).filter(|t| ed.tracks[*t].kind == TrackKind::Audio) {
                    Some(t) => {
                        ed.area_new = Some(at(ed, mx));
                        ed.duck_track = Some(t);
                    }
                    None => out.push(Action::Notify("The Volume zone tool works on audio tracks: drag across one".into())),
                }
            }
            if let (Some(t0), Some(tr)) = (ed.area_new, ed.duck_track) {
                let t1 = at(ed, mx);
                let (a, b) = (t0.min(t1), t0.max(t1));
                if let Some((lr, _)) = geo.row(tr) {
                    let col = th.keyframe;
                    ui.c.push_clip(lanes);
                    ui.c.fill_rect(Rect::new(t2x(a), lr.y, (t2x(b) - t2x(a)).max(1), lr.h), with_alpha(col, 45));
                    ui.c.vline(t2x(a), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.vline(t2x(b), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.pop_clip();
                }
                if !ui.inp.down[0] {
                    ed.area_new = None;
                    ed.duck_track = None;
                    if b - a >= 0.1 {
                        let db = ed.zone_db;
                        ed.add_duck(tr, a, b, db);
                        out.push(Action::Notify(format!("Volume zone over {:.1} s at {db:+} dB: drag the middle up or down for its level (up to +12 dB), the top handles for its length; hold Ctrl for the fades", b - a)));
                    } else {
                        let now = ed.level_at(tr, a);
                        ed.add_level_point(tr, a, now, "Add level point");
                        out.push(Action::Notify("Level point added: drag it up / down to change the level from here".into()));
                    }
                }
            }
        }
        Tool::Razor => {
            if lane_hover {
                let t = snap_time(ed, ed.snap_frame(x2t(mx)), pxps, if mods.shift { 0.0 } else { 6.0 * s as f64 });
                if let Some((cid, _)) = hit(ed, mx, my) {
                    let xx = t2x(t);
                    // Show the cut line across the whole linked group.
                    ui.c.push_clip(lanes);
                    for g in ed.group_of(cid) {
                        if let Some(c) = ed.clip(g) {
                            if let Some((lr, _)) = geo.row(c.track) {
                                ui.c.vline(xx, lr.y + 2 * s, lr.bottom() - 2 * s, s.max(1), th.clip_ink);
                            }
                        }
                    }
                    ui.c.pop_clip();
                    if pressed && ed.razor_at(cid, t) {
                        out.push(Action::Notify(format!("Split at {}", ed.timecode(t))));
                    }
                }
            }
        }
        Tool::Speed => {
            // Drag across a clip: a speed ramp there; a click: one around it, or a point on its ramp.
            let under = |ed: &Editor, t: f64| -> Option<u64> {
                let tr = track_at(my)?;
                ed.clips.iter().find(|c| c.track == tr && t >= c.start && t < c.end() && c.speed > 0.0).map(|c| c.id)
            };
            if pressed && ed.ramp_drag.is_none() {
                let t = x2t(mx).max(0.0);
                if let Some(id) = under(ed, t) {
                    ed.area_new = Some(t);
                    ed.speed_clip = Some(id);
                }
            }
            if let (Some(t0), Some(id)) = (ed.area_new, ed.speed_clip) {
                let t1 = x2t(mx).max(0.0);
                let (a, b) = (t0.min(t1), t0.max(t1));
                if let Some((lr, _)) = ed.clip(id).and_then(|c| geo.row(c.track)) {
                    let col = th.zone_speed;
                    ui.c.push_clip(lanes);
                    ui.c.fill_rect(Rect::new(t2x(a), lr.y, (t2x(b) - t2x(a)).max(1), lr.h), with_alpha(col, 45));
                    ui.c.vline(t2x(a), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.vline(t2x(b), lr.y, lr.bottom(), s.max(1), col);
                    ui.c.pop_clip();
                }
                if !ui.inp.down[0] {
                    ed.area_new = None;
                    ed.speed_clip = None;
                    let has = ed.clip(id).is_some_and(|c| c.has_ramp());
                    let msg = if has {
                        ed.ramp_add_point(id, t0)
                    } else if b - a >= 0.2 {
                        ed.add_speed_zone_span(id, a, b)
                    } else {
                        ed.add_speed_zone(id, t0)
                    };
                    out.push(Action::Notify(msg));
                }
            }
        }
        Tool::Keyframe => {
            // Click a clip: orange (normal) key; diamond: go there (Alt: remove).
            // Blue social diamonds: go there / Alt removes from the social lane only.
            if pressed {
                let t = x2t(mx).max(0.0);
                let hit = track_at(my).and_then(|tr| ed.clips.iter().position(|c| c.track == tr && t >= c.start && t < c.end()));
                if let Some(ci) = hit {
                    let c = ed.clips[ci].clone();
                    let near_s = c.social_keys.iter().position(|k| (t2x(c.t_at(k.src)) - mx).abs() <= 5 * s);
                    let near = c.keys.iter().position(|k| (t2x(c.t_at(k.src)) - mx).abs() <= 5 * s);
                    let half = 0.5 / ed.fps.max(1.0);
                    if let Some(i) = near_s {
                        if mods.alt {
                            ed.record_edit("Remove social keyframe");
                            ed.clips[ci].social_keys.remove(i);
                            out.push(Action::Notify("Social (blue) keyframe removed".into()));
                        } else {
                            ed.program.position = c.t_at(c.social_keys[i].src);
                        }
                    } else {
                        match near {
                            Some(i) if mods.alt => {
                                ed.record_edit("Remove keyframe");
                                let now = c.t_at(c.keys[i].src);
                                let (nx, nf) = (super::compose::keyed(&c, now), super::compose::keyed_fx(&c, now));
                                let cl = &mut ed.clips[ci];
                                cl.keys.remove(i);
                                if cl.keys.is_empty() {
                                    cl.xf = nx;
                                    cl.vfx = nf;
                                }
                                out.push(Action::Notify("Keyframe removed".into()));
                            }
                            Some(i) => ed.program.position = c.t_at(c.keys[i].src),
                            None => {
                                let t = ed.snap_frame(t).clamp(c.start, c.end());
                                ed.record_edit("Add keyframe");
                                let (nx, nf) = (super::compose::keyed(&c, t), super::compose::keyed_fx(&c, t));
                                super::compose::set_key(&mut ed.clips[ci], t, &nx, &nf, half);
                                ed.program.position = t;
                                out.push(Action::Notify("Keyframe added: change the picture here (Crop tool on the preview, or the Inspector); it eases to the next keyframe".into()));
                            }
                        }
                    }
                }
            }
        }
        Tool::Select | Tool::Ripple | Tool::Slip | Tool::Crop => {
            if pressed {
                if let Some((a, b)) = gap_hot {
                    if ed.close_gap(a, b) {
                        out.push(Action::Notify("Gap closed".into()));
                    }
                } else {
                    match hit(ed, mx, my) {
                        Some((cid, edge)) => {
                            let group = ed.whole_groups(&[cid]);
                            if mods.ctrl && edge.is_none() && !mods.alt {
                                // Ctrl+click adds / removes the clip's group.
                                if ed.selected.contains(&cid) {
                                    ed.selected.retain(|x| !group.contains(x));
                                } else {
                                    ed.selected.extend(group.iter().copied());
                                }
                            } else if !ed.selected.contains(&cid) {
                                ed.selected = group.clone();
                            }
                            let c = ed.clip(cid).cloned().unwrap();
                            let start_track = track_at(my);
                            // Ripple tool: wherever the clip is pressed, its end ripples
                            // (no jumping to the nearer edge); Alt picks the edge.
                            let edge = if ed.tool == Tool::Ripple && !mods.alt { Some(Edge::Right) } else { edge };
                            let kind = match edge {
                                Some(e) => {
                                    let at = if e == Edge::Left { c.start } else { c.end() };
                                    let orig = ed.mates(c.link, e, at);
                                    let roll = ed.touching(&c, e == Edge::Left).cloned().filter(|_| mods.ctrl);
                                    match roll {
                                        // Ctrl on a cut between touching clips: roll it.
                                        Some(n) => {
                                            let (left, right) = if e == Edge::Left {
                                                (ed.mates(n.link, Edge::Right, n.end()), orig.clone())
                                            } else {
                                                (orig.clone(), ed.mates(n.link, Edge::Left, n.start))
                                            };
                                            Some((DragKind::Roll { left, right }, Vec::new()))
                                        }
                                        None if mods.alt || ed.tool == Tool::Ripple => Some((DragKind::Ripple(e), orig)),
                                        None => Some((DragKind::Trim(e), orig)),
                                    }
                                }
                                None => {
                                    let mine: Vec<Clip> = ed.clips.iter().filter(|o| o.link == c.link).cloned().collect();
                                    if mods.alt && mods.ctrl {
                                        // Ctrl+Alt: slide between the neighbours.
                                        let left: Vec<Clip> = mine.iter().filter_map(|m| ed.touching(m, true).cloned()).collect();
                                        let right: Vec<Clip> = mine.iter().filter_map(|m| ed.touching(m, false).cloned()).collect();
                                        Some((DragKind::Slide { left, right }, mine))
                                    } else if mods.alt || ed.tool == Tool::Slip {
                                        Some((DragKind::Slip, mine))
                                    } else if ed.selected.contains(&cid) {
                                        let sel: Vec<Clip> = ed.clips.iter().filter(|o| ed.selected.contains(&o.id)).cloned().collect();
                                        Some((DragKind::Move { kind: c.kind }, sel))
                                    } else {
                                        None
                                    }
                                }
                            };
                            if let Some((k, orig)) = kind {
                                ed.begin_drag(k, orig, (mx, my), start_track, 0);
                            }
                        }
                        None => {
                            // Empty space: selection box (Ctrl keeps the selection).
                            let base = if mods.ctrl { ed.selected.clone() } else { Vec::new() };
                            ed.selected = base.clone();
                            ed.begin_drag(DragKind::Box { base }, Vec::new(), (mx, my), None, 0);
                        }
                    }
                }
            }
            if mid_pressed {
                // Middle button: move the clip's whole chain.
                if let Some((cid, _)) = hit(ed, mx, my) {
                    let chain = ed.chain_of(cid);
                    let kind = ed.clip(cid).map(|c| c.kind).unwrap_or(TrackKind::Video);
                    let orig: Vec<Clip> = ed.clips.iter().filter(|o| chain.contains(&o.id)).cloned().collect();
                    ed.selected = chain;
                    ed.begin_drag(DragKind::Move { kind }, orig, (mx, my), track_at(my), 2);
                }
            }
            if lane_hover && ed.drag.is_none() && gap_hot.is_none() {
                match hit(ed, mx, my) {
                    Some((_, Some(_))) => ui.st.cursor = Cursor::ResizeH,
                    Some((_, None)) => ui.st.cursor = Cursor::Hand,
                    None => {}
                }
            }
        }
    }

    // ---- drag in progress
    if let Some(d) = ed.drag.clone() {
        if ui.inp.down[d.button] {
            match &d.kind {
                DragKind::Box { base } => {
                    let (x0, y0) = d.start;
                    let br = Rect::new(x0.min(mx), y0.min(my), (x0 - mx).abs().max(1), (y0 - my).abs().max(1));
                    let mut sel = base.clone();
                    for c in &ed.clips {
                        let Some((lr, sec)) = geo.row(c.track) else { continue };
                        let lr = lr.intersect(&sec);
                        let cr = Rect::new(t2x(c.start), lr.y, (t2x(c.end()) - t2x(c.start)).max(1), lr.h);
                        if cr.intersect(&br).w > 0 && cr.intersect(&br).h > 0 && !sel.contains(&c.id) {
                            sel.push(c.id);
                        }
                    }
                    ed.selected = ed.whole_groups(&sel);
                    ui.c.push_clip(lanes);
                    ui.c.fill_rect(br, with_alpha(th.accent, 40));
                    ui.c.stroke_rect(br, 1, th.accent_hover);
                    ui.c.pop_clip();
                }
                kind => {
                    let started = d.moved || (mx - d.start.0).abs() >= 3 || (my - d.start.1).abs() >= 3;
                    if started {
                        let dt = x2t(mx) - x2t(d.start.0);
                        // (The row under the pointer as the timeline was at the press:
                        // a video track the move's placement added shows rows below
                        // it one further down; that track itself stands for Titles,
                        // which is what made it.)
                        let row = track_at(my).map(|b| match d.added_at {
                            Some(at) if b == at => d.titles_at().unwrap_or(b),
                            Some(at) if b > at => b - 1,
                            _ => b,
                        });
                        let dtrack = match (d.start_track, row) {
                            (Some(a), Some(b)) if d.kind_at(a).is_some() && d.kind_at(a) == d.kind_at(b) => b as i64 - a as i64,
                            _ => 0,
                        };
                        // Moving places like dropping a file: Ctrl onto free / new
                        // tracks, Alt cuts at the drop point (Shift: no snapping).
                        if matches!(kind, DragKind::Move { .. }) {
                            ed.place = super::editor::Place { new_track: mods.ctrl, split_insert: mods.alt };
                        }
                        let moved = ed.update_drag(dt, if matches!(kind, DragKind::Move { .. }) { dtrack } else { 0 }, snap_tol);
                        let tip = match kind {
                            DragKind::Move { .. } => format!("move {:+.2}s", moved),
                            DragKind::Slip => format!("slip {:+.2}s", moved),
                            _ => format!("{:+.2}s", moved),
                        };
                        ui.text(mx + 12 * s, my - 14 * s, &tip, th.text);
                    }
                    ui.st.cursor = match kind {
                        DragKind::Move { .. } => Cursor::Move,
                        _ => Cursor::ResizeH,
                    };
                }
            }
        } else {
            if ui.st.active == lanes_id {
                ui.st.active = 0;
            }
            match ed.end_drag() {
                Some(label) => out.push(Action::Notify(label)),
                None => {
                    // A plain click on empty space just deselects (done at the press).
                }
            }
        }
    }

    // ---- a jump asked for elsewhere (a caption picked in the Transcript): show it
    if let Some(t) = ed.reveal.take() {
        let t = warp.d(t);
        if t < scroll || t > scroll + visible * 0.95 {
            ed.scroll = (t - visible * 0.3).clamp(0.0, max_scroll.max(0.0));
        }
    }

    // ---- follow the playhead while playing
    if ed.follow && ed.program.playing && ed.drag.is_none() {
        let pos = warp.d(ed.program.position);
        if pos > scroll + visible * 0.95 || pos < scroll {
            ed.scroll = (pos - visible * 0.05).clamp(0.0, max_scroll.max(pos));
        }
    }

    // ---- playhead
    let px = t2x(ed.program.position);
    if px >= lanes.x && px < lanes.right() {
        ui.c.push_clip(lanes_all);
        playhead(ui, px, ruler, lanes.bottom());
        ui.c.pop_clip();
    }
}

/// A zoom button choice (the zoom corner of a timeline).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Zoom {
    Out,
    In,
    Fit,
}

/// Where a zoom corner's - / + / Fit buttons sit, and the whole area they and
/// the magnifier cover when open.
fn zoom_pop(ui: &Ui, corner: Rect) -> (Rect, Rect) {
    let s = ui.s();
    let bw = 26 * s;
    let fit_w = ui.measure("Fit") + 14 * s;
    let pw = 2 * bw + fit_w + 16 * s;
    let pop = Rect::new(corner.x - pw - 4 * s, corner.bottom() - bw - 8 * s, pw, bw + 8 * s);
    let zone = Rect::new(pop.x - 4 * s, pop.y - 4 * s, corner.right() - pop.x + 8 * s, corner.bottom() - pop.y + 8 * s);
    (pop, zone)
}

/// The area a zoom corner covers now (from last frame's state): the lanes
/// under it leave the pointer alone.
pub(crate) fn zoom_zone(ui: &Ui, corner: Rect, pinned: bool, open: bool) -> Rect {
    if pinned || open {
        zoom_pop(ui, corner).1
    } else {
        corner
    }
}

/// The zoom corner of a timeline (the editor's and the Title designer's): a
/// magnifier in `corner`; pointing at the magnifier itself shows - / + / Fit
/// beside it, which stay while the pointer moves onto them; a click keeps them
/// (`pinned`). `open` remembers whether they show. Returns the button pressed
/// and the area covered now (the lanes leave the pointer there alone).
pub(crate) fn zoom_corner(ui: &mut Ui, key: &str, corner: Rect, pinned: &mut bool, open_state: &mut bool) -> (Option<Zoom>, Rect) {
    let th = ui.th;
    let s = ui.s();
    let (mx, my) = (ui.inp.mx, ui.inp.my);
    let cb = ui.behave(id(&format!("{key}-corner")), corner);
    ui.tip_hot(corner, "Zoom: point at the magnifier for - / + / Fit, click it to keep them open. Ctrl+wheel zooms at the pointer.");
    if cb.clicked {
        *pinned = !*pinned;
    }
    let bw = 26 * s;
    let fit_w = ui.measure("Fit") + 14 * s;
    let (pop, open_zone) = zoom_pop(ui, corner);
    let stay = *open_state && open_zone.contains(mx, my) && ui.inp.inside;
    let open = *pinned || cb.hovered || stay;
    *open_state = open;
    let zone = if open { open_zone } else { corner };
    ui.c.fill_round_rect(corner, 4 * s, if open { th.button_hover } else { th.button });
    ui.outline(corner, 4 * s, open);
    ui.icon(corner.shrink(4 * s), Icon::Zoom, th.text);
    let mut out = None;
    if open {
        ui.popup_box(pop);
        let mut x = pop.x + 4 * s;
        let y = pop.y + 4 * s;
        if ui.button(id(&format!("{key}-out")), Rect::new(x, y, bw, bw), "-") {
            out = Some(Zoom::Out);
        }
        x += bw + 4 * s;
        if ui.button(id(&format!("{key}-in")), Rect::new(x, y, bw, bw), "+") {
            out = Some(Zoom::In);
        }
        x += bw + 4 * s;
        if ui.button(id(&format!("{key}-fit")), Rect::new(x, y, fit_w, bw), "Fit") {
            out = Some(Zoom::Fit);
        }
    }
    (out, zone)
}

/// The time bar over a timeline's lanes, the same on the editor's timeline and
/// in the Title designer: a band set off from the lanes, tall ticks with the
/// time at each step and short ones between, and the green-to-orange line
/// along its foot. `t2x` places a time; `label` writes it.
pub(crate) fn time_ruler(ui: &mut Ui, ruler: Rect, scroll: f64, pxps: f64, visible: f64, t2x: &dyn Fn(f64) -> i32, label: &dyn Fn(f64) -> String) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_rect(ruler, crate::gfx::mix(th.panel_header, th.accent, 20));
    ui.c.push_clip(ruler);
    let major = ruler_step(pxps, 90.0 * s as f64);
    let minor = if major >= 1.0 { major / 5.0 } else { major / 2.0 };
    let line = (s * 3 / 2).max(2);
    let foot = ruler.bottom() - line;
    let mut t = (scroll / minor).floor() * minor;
    // (Where time is squeezed on screen, a label that would run into the last one is left out.)
    let mut free_x = i32::MIN;
    while t <= scroll + visible + minor {
        let xx = t2x(t);
        let is_major = ((t / major).round() * major - t).abs() < minor * 0.01;
        if is_major {
            ui.c.vline(xx, ruler.y + ruler.h * 2 / 5, foot, s.max(1), th.text_dim);
            let text = label(t);
            if xx >= free_x {
                ui.text(xx + 4 * s, ruler.y + 3 * s, &text, th.text);
                free_x = xx + 4 * s + ui.measure(&text) + 6 * s;
            }
        } else {
            ui.c.vline(xx, foot - ruler.h / 4, foot, 1, th.text_faint);
        }
        t += minor;
    }
    ui.c.hline_fade(ruler.x, ruler.right(), foot, line, th.accent, th.orange, 255);
    ui.c.pop_clip();
}

/// The playhead on a timeline: its head on the time bar and its line down to `bottom`.
pub(crate) fn playhead(ui: &mut Ui, px: i32, ruler: Rect, bottom: i32) {
    let th = ui.th;
    let s = ui.s();
    ui.c.vline(px, ruler.y + ruler.h / 2, bottom, s.max(1), th.playhead);
    let hw = 6 * s;
    let ry = ruler.y + ruler.h / 2;
    ui.c.fill_triangle([(px - hw, ry - hw), (px + hw + s, ry - hw), (px + s / 2, ry + 2 * s)], th.playhead);
}

/// Text on clips: clips keep their deep colours in every theme, so their
/// names stay light.
const CLIP_TEXT: u32 = rgb(0xf2, 0xf5, 0xf2);

/// The volume line of an audio clip (Select tool): its gain from -30 to +12
/// dB, bottom to top (0 dB about two thirds up). Drag it up or down to change
/// the clip's level (one undo step, half-dB steps, a catch at 0 dB);
/// double-click puts it back to 0 dB.
fn clip_volume(ui: &mut Ui, ed: &mut Editor, ci: usize, cr: Rect, area: Rect) {
    const LO: f32 = -30.0;
    const HI: f32 = 12.0;
    let s = ui.s();
    let c = ed.clips[ci].clone();
    if c.kind != TrackKind::Audio || ed.tool != Tool::Select || cr.h < 16 * s || cr.w < 10 * s || ed.is_locked(&c) {
        return;
    }
    // Leave the clip name band free so the volume line does not cover the label.
    let label_band = (ui.m.text_h() + 4 * s).min(cr.h / 3).max(3 * s);
    let (top, span) = (cr.y + label_band, (cr.h - label_band - 3 * s).max(1));
    let y_of = |db: f32| top + span - (((db.clamp(LO, HI) - LO) / (HI - LO)) * span as f32).round() as i32;
    let db_of = |y: i32| LO + (top + span - y).clamp(0, span) as f32 / span as f32 * (HI - LO);
    let ly = y_of(c.afx.gain_db);
    let wid = id_n("clip-vol", c.id as usize);
    let grab = Rect::new(cr.x, ly - 3 * s, cr.w, 7 * s).intersect(&area);
    let pressed = ui.inp.pressed[0];
    let b = ui.behave(wid, grab);
    let active = ui.st.active == wid;
    if b.hovered && pressed {
        ed.record_edit("Clip volume");
        // Double-click: back to 0 dB.
        let now = std::time::Instant::now();
        let again = ed.vol_click.is_some_and(|(id, t)| id == c.id && now.duration_since(t).as_millis() < 400);
        ed.vol_click = Some((c.id, now));
        if again {
            ed.clips[ci].afx.gain_db = 0.0;
        }
    } else if active && b.held && ui.inp.my != ly {
        let mut db = (db_of(ui.inp.my) * 2.0).round() / 2.0;
        if db.abs() < 0.75 {
            db = 0.0;
        }
        ed.clips[ci].afx.gain_db = db;
    }
    let hot = b.hovered || active;
    if hot {
        ui.st.cursor = Cursor::ResizeV;
    }
    let ly = y_of(ed.clips[ci].afx.gain_db);
    let col = with_alpha(CLIP_TEXT, if hot { 240 } else { 150 });
    ui.c.fill_rect(Rect::new(cr.x, ly - if hot { s } else { 0 }, cr.w, if hot { 2 * s } else { s }), col);
    if hot {
        let g = ed.clips[ci].afx.gain_db;
        let label = if g == 0.0 { "0 dB".to_string() } else { format!("{g:+.1} dB") };
        let tx = ui.inp.mx.clamp(cr.x + 2 * s, (cr.right() - ui.measure(&label) - 4 * s).max(cr.x + 2 * s));
        let ty = if ly - cr.y > 14 * s { ly - 13 * s } else { ly + 3 * s };
        ui.text(tx, ty, &label, CLIP_TEXT);
        ui.tip(grab, "The clip's volume: drag up or down; double-click for 0 dB");
    }
}
const CLIP_TEXT_DIM: u32 = rgb(0xc2, 0xca, 0xc4);

#[allow(clippy::too_many_arguments)]
/// The waveform with the clip's effects (see wavefx): its sound through the
/// effects, when rendered, and the channels' levels.
struct WaveFx {
    rendered: Option<std::sync::Arc<Vec<u8>>>,
    mixes: std::sync::Arc<Vec<super::audio::TrackMix>>,
}

impl WaveFx {
    /// Audio clip `c`'s level at timeline time `t`: its gain, fades and
    /// keyframes, and its channel's fader, level points and ducks.
    fn level(&self, c: &Clip, env: &[(f64, f32, f32)], t: f64) -> f32 {
        let a = &c.afx;
        let mut g = 10f32.powf(a.gain_db / 20.0);
        let local = t - c.start;
        if a.fade_in > 0.0 && local < a.fade_in {
            g *= super::fades::curve(a.fade_curve, (local.max(0.0) / a.fade_in) as f32);
        }
        if a.fade_out > 0.0 && local > c.dur - a.fade_out {
            g *= super::fades::curve(a.fade_curve, ((c.dur - local).max(0.0) / a.fade_out) as f32);
        }
        let e = super::audio::env_gains(env, t);
        g * e[0].max(e[1]) * self.mixes.get(c.track).map_or(1.0, |m| m.level(t))
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_clip(ui: &mut Ui, c: &Clip, r: Rect, selected: bool, enabled: bool, color: u32, audio: Option<&AudioState>, x2t: &dyn Fn(i32) -> f64, strip: &[(Rect, std::sync::Arc<crate::media::video::Image>)], offline: bool, wave: Option<&WaveFx>) {
    use crate::gfx::mix;
    let s = ui.s();
    // Clip body: the track colour, darkened so content (waveform, label) pops.
    let body_col = mix(color, rgb(0, 0, 0), if c.kind == TrackKind::Audio { 150 } else { 90 });
    ui.c.fill_round_rect(r, 3 * s, with_alpha(body_col, if enabled { 235 } else { 110 }));
    let audio_clip = c.kind == TrackKind::Audio;
    // Video clips: a header strip in the full track colour. Audio clips have
    // none: the waveform uses the whole height (name drawn on top of it).
    let hh = if audio_clip { 0 } else { (12 * s).min(r.h / 2) };
    if !audio_clip {
        ui.c.fill_rect(Rect::new(r.x + s, r.y + s, (r.w - 2 * s).max(0), hh), with_alpha(color, if enabled { 230 } else { 100 }));
    } else {
        // A thin line of the track colour along the top keeps the clip easy to place.
        ui.c.fill_rect(Rect::new(r.x + s, r.y + s, (r.w - 2 * s).max(0), (2 * s).max(1)), with_alpha(color, if enabled { 255 } else { 110 }));
    }
    if audio_clip {
        let body = Rect::new(r.x + s, r.y + 3 * s, r.w - 2 * s, r.h - 4 * s);
        let cy = body.cy();
        match audio {
            Some(AudioState::Ready(pcm)) => {
                // Waveform: mirrored filled envelope with a brighter core and a
                // highlighted edge. Square-root scaling keeps quiet passages visible.
                let clip = ui.c.clip().intersect(&body);
                let half = (body.h / 2 - s).max(1) as f32;
                let a = if enabled { 255 } else { 110 };
                let fill = with_alpha(mix(color, ui.th.clip_ink, 90), a);
                let core = with_alpha(mix(color, ui.th.clip_ink, 200), a);
                let edge = with_alpha(ui.th.clip_ink, if enabled { 230 } else { 90 });
                ui.c.hline(body.x, body.right(), cy, 1, with_alpha(mix(color, ui.th.clip_ink, 60), a));
                let mut prev_h = 0;
                let env = if wave.is_some() { super::compose::sound_envelope(c) } else { Vec::new() };
                for x in clip.x..clip.right() {
                    // Peak blocks per pixel here (time on screen may be stretched).
                    let tl = x2t(x);
                    let spp = (x2t(x + 1) - tl).max(1e-9);
                    let bpp = pcm.rate as f64 / PEAK_BLOCK as f64 * spp * c.speed.max(1e-6);
                    let rbpp = super::audio::RATE as f64 / PEAK_BLOCK as f64 * spp;
                    let amp = match wave.and_then(|w| w.rendered.as_ref()) {
                        // Through the clip's effects (peaks of the clip, timeline time).
                        Some(rp) => {
                            let b0 = ((tl - c.start).max(0.0) * super::audio::RATE as f64 / PEAK_BLOCK as f64) as usize;
                            let b1 = (b0 + rbpp.ceil().max(1.0) as usize).min(rp.len());
                            rp.get(b0..b1).and_then(|p| p.iter().max().copied()).unwrap_or(0) as f32 / 255.0
                        }
                        None => {
                            let t = c.src_at(tl);
                            let b0 = (t * pcm.rate as f64 / PEAK_BLOCK as f64) as usize;
                            let b1 = (b0 + bpp.ceil().max(1.0) as usize).min(pcm.peaks.len());
                            pcm.peaks.get(b0..b1).and_then(|p| p.iter().max().copied()).unwrap_or(0) as f32 / 255.0
                        }
                    };
                    let amp = match wave {
                        Some(w) => (amp * w.level(c, &env, tl)).min(1.0),
                        None => amp,
                    };
                    let h = (amp.sqrt() * half).round() as i32;
                    if h > 0 {
                        ui.c.vline(x, cy - h, cy + h + 1, 1, fill);
                        let hc = h / 2;
                        if hc > 0 {
                            ui.c.vline(x, cy - hc, cy + hc + 1, 1, core);
                        }
                        // Edge highlight: connect to the previous column's height.
                        let (lo, hi) = (h.min(prev_h), h.max(prev_h));
                        ui.c.vline(x, cy - hi, cy - lo + 1, 1, edge);
                        ui.c.vline(x, cy + lo, cy + hi + 1, 1, edge);
                    }
                    prev_h = h;
                }
            }
            Some(AudioState::Loading(p)) => {
                ui.c.hline(r.x + 2 * s, r.right() - 2 * s, cy, 1, with_alpha(ui.th.clip_ink, 70));
                let pct = p.load(std::sync::atomic::Ordering::Relaxed) / 10;
                if body.w > 90 * s {
                    ui.text(body.x + 4 * s, cy - 3 * s, &format!("decoding {pct}%"), CLIP_TEXT_DIM);
                }
            }
            Some(AudioState::Failed(e)) => {
                if body.w > 60 * s {
                    // Shortened to fit the clip ("..."); the whole message is in the tip.
                    let full = format!("Can't read the sound: {e}");
                    let shown = font::ellipsize(&full, body.w - 8 * s, s);
                    ui.c.push_clip(body);
                    ui.text(body.x + 4 * s, cy - 3 * s, &shown, CLIP_TEXT_DIM);
                    ui.c.pop_clip();
                    ui.tip(body, &full);
                }
            }
            None => ui.c.hline(r.x + 2 * s, r.right() - 2 * s, cy, 1, with_alpha(ui.th.clip_ink, 70)),
        }
    } else if !strip.is_empty() {
        // Film strip of thumbnails (dimmed when the track is hidden).
        let body = Rect::new(r.x + s, r.y + hh + s, (r.w - 2 * s).max(0), (r.h - hh - 2 * s).max(0));
        let vis = ui.c.clip().intersect(&body);
        ui.c.push_clip(vis);
        for (tr, img) in strip {
            ui.c.blit_scaled(*tr, &img.px, img.w, img.h);
            ui.c.vline(tr.right() - 1, tr.y, tr.bottom(), 1, with_alpha(0, 160));
        }
        if !enabled {
            ui.c.fill_rect(body, with_alpha(0, 150));
        }
        ui.c.pop_clip();
    } else if r.w > 30 * s {
        ui.icon(Rect::new(r.x + 3 * s, r.y + hh + 2 * s, r.h - hh - 4 * s, r.h - hh - 4 * s), Icon::Film, with_alpha(ui.th.clip_ink, 80));
    }
    if offline {
        cross_hatch(ui, r, ui.th.offline);
    }
    if r.w > 16 * s {
        ui.c.push_clip(r);
        // The name follows the view: when the clip starts left of the visible
        // lanes, it sits at their left edge instead of scrolling away.
        let lx = ui.c.clip().x.max(r.x);
        let vis_w = r.right() - lx;
        // A changed speed or direction shows after the name ("2x", "Freeze", "Reverse").
        let mut tags = Vec::new();
        if c.speed == 0.0 {
            tags.push("Freeze".to_string());
        } else if c.has_ramp() {
            tags.push("Speed zone".to_string());
        } else if c.speed != 1.0 {
            tags.push(format!("{}x", super::editor::fmt_speed(c.speed)));
        }
        if c.reverse && c.speed != 0.0 {
            tags.push("Reverse".to_string());
        }
        if offline {
            tags.push("Media offline".to_string());
        }
        let name: std::borrow::Cow<str> = if tags.is_empty() { std::borrow::Cow::Borrowed(&c.label) } else { format!("{}  [{}]", c.label, tags.join(", ")).into() };
        if audio_clip {
            // Name on a small dark tab over the waveform.
            let tw = (ui.measure(&name) + 8 * s).min(vis_w - 4 * s);
            let tab = Rect::new(lx + 3 * s, r.y + 4 * s, tw, font::CAP_H * s + 6 * s);
            ui.c.fill_round_rect(tab, 2 * s, with_alpha(0, 150));
            // (Longer than the clip: shortened with "...", the whole name in its tip.)
            ui.text_left(tab.shrink_xy(4 * s, 0), &name, CLIP_TEXT);
        } else {
            ui.text_left(Rect::new(lx + 4 * s, r.y + s, (vis_w - 8 * s).max(0), hh), &name, CLIP_TEXT);
        }
        ui.c.pop_clip();
    }
    if selected {
        ui.c.stroke_rect(r, (2 * s).max(2), ui.th.clip_ink);
    } else {
        ui.c.stroke_rect(r, 1, with_alpha(rgb(0, 0, 0), 120));
    }
}

/// Red cross-hatching over `r` (missing media), on a dark wash so it reads on
/// any clip colour.
pub(crate) fn cross_hatch(ui: &mut Ui, r: Rect, col: u32) {
    let s = ui.s();
    let vis = ui.c.clip().intersect(&r);
    if vis.w <= 0 || vis.h <= 0 {
        return;
    }
    ui.c.push_clip(vis);
    ui.c.fill_rect(r, with_alpha(0, 110));
    let gap = 9 * s;
    let t = s.max(1);
    let a = with_alpha(col, 200);
    // Lines both ways, anchored to the clip so they move with it.
    let mut k = (vis.x - r.x - r.h).div_euclid(gap) * gap;
    while k < vis.right() - r.x {
        ui.c.line(r.x + k, r.bottom(), r.x + k + r.h, r.y, t, a);
        ui.c.line(r.x + k, r.y, r.x + k + r.h, r.bottom(), t, a);
        k += gap;
    }
    ui.c.stroke_rect(r, (2 * s).max(2), col);
    ui.c.pop_clip();
}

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
            rows.push(("Track".into(), ed.tracks[c.track].name.clone()));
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
            ("Tracks", format!("{} video, {} audio", ed.tracks_of(TrackKind::Video).len(), ed.tracks_of(TrackKind::Audio).len())),
        ];
        for (k, v) in rows.iter() {
            kv(ui, Rect::new(kx, y, kw, rh), k, v);
            y += rh;
        }
        y += pad;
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

fn tool_icon(t: Tool) -> Icon {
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
    let lh = ui.m.text_h() + 3 * s;
    let ir = Rect::new(r.x, r.y + 3 * s, r.w, r.h - lh - 4 * s);
    ui.icon(ir.shrink(4 * s), icon, col);
    ui.text_center(Rect::new(r.x + 3 * s, r.bottom() - lh - 3 * s, r.w - 6 * s, lh), label, col);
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
    let bs = (46 * s).max(ui.measure("Highlight") + 8 * s);
    // One gap everywhere (between tiles and between rows), so wrapped rows keep the same columns;
    // a group's | sits inside the gap after its last tile.
    let gap = 7 * s;
    let inner = r.shrink(pad);
    let mut info: Option<(String, String)> = None;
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
        (&[Tool::Area, Tool::Highlight, Tool::Shot], th.mark_area),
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
    let right = body.right() - 6 * s;
    let content_h = y + bs - body.y + 8 * s;
    let help_h = 70 * s;
    let total = content_h + help_h;
    // (The bar sits at the right edge; the buttons are laid out before it is known.)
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
        let (clicked, hovered) = tool_tile(ui, id(&format!("tool-{}", tool.name())), br, tool_icon(tool), tool.short(), &key, ed.tool == tool, accent);
        if clicked {
            ed.tool = tool;
        }
        if hovered {
            info = Some((format!("{} ({key})", tool.name()), tool.help().to_string()));
        }
    }
    // What the hovered (or current) tool does, under the tiles.
    let (title, help) = info.unwrap_or_else(|| (if ed.tool_key(ed.tool).is_empty() { ed.tool.name().to_string() } else { format!("{} ({})", ed.tool.name(), ed.tool_key(ed.tool)) }, ed.tool.help().to_string()));
    let hy = body.y + content_h + dy;
    ui.c.hline(body.x, right, hy - 3 * s, 1, th.border);
    ui.text_left(Rect::new(body.x, hy, body.w, ui.m.row_h), &title, th.text);
    ui.text_wrap(Rect::new(body.x, hy + ui.m.row_h, right - body.x, help_h), &help, th.text_dim);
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
const FADER_MAX_DB: f32 = 12.0;
/// Volume zones: from +12 dB (top of the row) down to -40 dB.
const ZONE_MAX_DB: f32 = 12.0;
const ZONE_SPAN: f32 = 52.0;

fn to_db(v: f32) -> f32 {
    if v <= 0.0 { f32::NEG_INFINITY } else { 20.0 * v.log10() }
}

fn db_label(v: f32) -> String {
    let db = to_db(v);
    if db <= FADER_MIN_DB + 0.05 { "-inf dB".into() } else { format!("{db:+.1} dB") }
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
    ui.c.fill_rect(br, th.monitor_bg);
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
}

/// What one mixer strip edits.
struct StripVals<'a> {
    volume: &'a mut f32,
    pan: Option<&'a mut f32>,
    muted: bool,
    solo: Option<bool>,
    meter: [f32; 2],
    max_db: f32,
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
    ui.c.fill_round_rect(sr, 4 * s, th.panel_alt);
    ui.c.stroke_rect(sr, 1, if hovered { color } else { th.border });
    ui.c.fill_rect(Rect::new(sr.x + 1, sr.y + 1, sr.w - 2, 3 * s), color);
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
    ui.c.fill_round_rect(mr, 2 * s, bg);
    ui.text_center(mr, "M", if v.muted { th.clip_ink } else { th.text_dim });
    out.toggle_mute = mb.clicked;
    if let (Some(solo), Some(r)) = (v.solo, sr2) {
        let sb = ui.behave(id_n("mx-solo", key), r);
        ui.tip(r, "Solo: hear only the soloed tracks");
        let bg = if solo { th.solo } else if sb.hovered { th.button_hover } else { th.button };
        ui.c.fill_round_rect(r, 2 * s, bg);
        ui.text_center(r, "S", if solo { th.dark_ink } else { th.text_dim });
        out.toggle_solo = sb.clicked;
    }
    let dbl = db_label(*v.volume);
    ui.text_center(db_r, &dbl, if v.muted { th.text_faint } else { th.text });

    // Fader + scale + meters.
    let fa = fader_area.shrink_xy(0, ui.m.text_h() / 2);
    if fa.h > 4 * s {
        let max_db = v.max_db;
        let y_of = |db: f32| fa.y + (((max_db - db) / (max_db - FADER_MIN_DB)).clamp(0.0, 1.0) * fa.h as f32) as i32;
        let scale_w = ui.measure("-36") + 3 * s;
        let bar_w = 4 * s;
        let meters_w = bar_w * 2 + 2 * s;
        let (scale_r, rest) = fa.take_left(scale_w);
        let (met_r, fad_r) = rest.take_right(meters_w + 2 * s);
        for db in [12, 6, 0, -6, -12, -24, -36, -60] {
            if db as f32 > max_db {
                continue;
            }
            let y = y_of(db as f32);
            let lbl = if db > 0 { format!("+{db}") } else { format!("{db}") };
            let w = ui.measure(&lbl);
            ui.text(scale_r.right() - 2 * s - w, y - font::CAP_H * s / 2, &lbl, th.text_faint);
            ui.c.hline(fad_r.x + 2 * s, fad_r.right() - 2 * s, y, 1, with_alpha(th.text_faint, 60));
        }
        // Fader: drag, wheel (1 dB per notch), right-click resets to 0 dB.
        let b = ui.behave(id_n("mx-fader", key), fad_r);
        ui.tip(fad_r, "Level: drag the fader");
        if b.held && fa.h > 0 {
            let t = ((ui.inp.my - fa.y) as f32 / fa.h as f32).clamp(0.0, 1.0);
            let db = max_db - t * (max_db - FADER_MIN_DB);
            *v.volume = if db <= FADER_MIN_DB + 0.5 { 0.0 } else { 10f32.powf(db / 20.0) };
        }
        if b.hovered && ui.inp.pressed[1] {
            *v.volume = 1.0;
        }
        if b.hovered && ui.inp.wheel != 0.0 {
            let db = to_db(*v.volume).max(FADER_MIN_DB) + ui.inp.wheel.signum();
            *v.volume = if db <= FADER_MIN_DB + 0.5 { 0.0 } else { 10f32.powf(db.min(max_db) / 20.0) };
        }
        let cx = fad_r.cx();
        ui.c.fill_rect(Rect::new(cx - s, fa.y, 3 * s, fa.h), th.monitor_bg);
        let vy = y_of(to_db(*v.volume).max(FADER_MIN_DB));
        ui.c.fill_rect(Rect::new(cx - s, vy, 3 * s, fa.bottom() - vy), if v.muted { th.text_faint } else { th.accent });
        let tw = (fad_r.w - 4 * s).clamp(6 * s, 22 * s);
        let thumb = Rect::new(cx - tw / 2 + s / 2, vy - 4 * s, tw, 8 * s);
        ui.c.fill_round_rect(thumb, 2 * s, if b.held || b.hovered { th.text } else { th.text_dim });
        ui.c.hline(thumb.x + 2 * s, thumb.right() - 2 * s, vy, 1, th.panel);
        // Meters (post-fader).
        for (i, lvl) in v.meter.iter().enumerate() {
            let br = Rect::new(met_r.x + 2 * s + i as i32 * (bar_w + 2 * s), fa.y, bar_w, fa.h);
            meter_bar(ui, br, if v.muted { 0.0 } else { *lvl }, max_db);
        }
    }
    ui.c.pop_clip();
    out
}

/// The mixer: one bordered strip per audio track (fader, pan, mute / solo,
/// meters), scrolling sideways when they overflow, and the Master strip.
fn meters(ui: &mut Ui, ed: &mut Editor, r: Rect) {
    let th = ui.th;
    let s = ui.s();
    let inner = r.shrink(ui.m.pad);
    if inner.w <= 0 || inner.h <= 0 {
        return;
    }
    let gap = 4 * s;
    let n_audio = ed.tracks.iter().filter(|t| t.kind == TrackKind::Audio).count().max(1) as i32;
    // Strips share the width (master included), within a usable range.
    let sw = ((inner.w - gap * n_audio) / (n_audio + 1)).clamp(62 * s, 90 * s);
    let (master_r, tracks_r) = inner.take_right(sw.min(inner.w));
    let tracks_r = Rect::new(tracks_r.x, tracks_r.y, (tracks_r.w - gap).max(0), tracks_r.h);

    // Master = playback (monitor) level; the export is not affected by it.
    let mut vol = ed.volume;
    let o = strip(
        ui,
        usize::MAX,
        master_r,
        th.accent,
        "Master",
        "Monitor",
        StripVals { volume: &mut vol, pan: None, muted: ed.muted, solo: None, meter: ed.meter, max_db: 0.0 },
    );
    ed.volume = vol.min(1.0);
    if o.toggle_mute {
        ed.muted = !ed.muted;
    }

    let audio: Vec<usize> = (0..ed.tracks.len()).filter(|&i| ed.tracks[i].kind == TrackKind::Audio).collect();
    if audio.is_empty() {
        ui.text_center(tracks_r, "No audio tracks", th.text_faint);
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
        let o = strip(ui, ti, sr, color, &name, &label, StripVals { volume: vol, pan: Some(&mut t.pan), muted, solo: Some(solo), meter, max_db: FADER_MAX_DB });
        if let (Some(i), Some(v)) = (point, pv) {
            t.levels[i].1 = v;
        }
        if duck < 0.999 {
            ui.tip(sr, "A volume zone changes this track's level at the playhead; the fader is the level outside it");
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
        let x0 = m.pad; // first audio strip
        let fx = x0 + 42; // fader column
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
        h.at(x0 + 89, pan_y);
        mixer_frame(&mut h);
        h.inp.down[0] = false;
        h.inp.released[0] = true;
        mixer_frame(&mut h);
        assert_eq!(h.ed.tracks[a].pan, 1.0);
        assert_eq!(h.ed.track_gains()[a], [0.0, 1.0]);
        // Mute (M) and solo (S) buttons at the bottom of the strip.
        let by = 300 - m.pad - 4 - rh / 2;
        for (x, _) in [(x0 + 12, "M"), (x0 + 60, "S")] {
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
        h.ed.areas.push(Area { start: 1.0, end: 3.0, remove: true, kind: MarkKind::Cut, label: String::new(), edited: true, tr: None });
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
    fn captions_lane_times_a_caption_by_its_edge() {
        let mut h = Harness::new();
        h.ed.captions = vec![
            crate::app::captions::Caption { start: 1.0, end: 2.0, text: "one".into(), top: false, color: 0, check: false, confirmed: false, who: String::new() },
            crate::app::captions::Caption { start: 5.0, end: 6.0, text: "two".into(), top: false, color: 0, check: false, confirmed: false, who: String::new() },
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
            check: false, confirmed: false, who: String::new(),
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
        let tt = h.ed.tracks.iter().position(|t| t.titles).expect("a Titles row");
        h.frame();
        let mid = (h.ed.titles[i].start + h.ed.titles[i].end) / 2.0;
        h.at(h.x(mid), h.y(tt));
        h.inp.pressed[1] = true;
        h.inp.down[1] = true;
        h.frame();
        assert!(h.ed.title_menu.is_some(), "title menu open");
        assert!(h.ed.lane_menu.is_none() && h.ed.clip_menu.is_none(), "no second menu");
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
        let q = |a: f64, b: f64, remove: bool, kind: MarkKind, label: &str| Area { start: a, end: b, remove, kind, label: label.into(), edited: false, tr: None };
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
        for tab in 0..2 {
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
            crate::app::captions::Caption { start: 0.2, end: 2.4, text: "ja so this is the first line of the talk".into(), top: false, color: 0, check: false, confirmed: false, who: "Microphone".into() },
            crate::app::captions::Caption { start: 2.6, end: 5.0, text: "and the second one, where the playhead is".into(), top: false, color: 0, check: false, confirmed: false, who: String::new() },
            crate::app::captions::Caption { start: 5.2, end: 8.0, text: "".into(), top: false, color: 0, check: false, confirmed: false, who: String::new() },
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
            crate::app::captions::Caption { start: 0.5, end: 2.0, text: "Hello and welcome to the show.".into(), top: false, color: 0, check: false, confirmed: false, who: String::new() },
            crate::app::captions::Caption { start: 2.5, end: 4.0, text: String::new(), top: false, color: 0, check: false, confirmed: false, who: String::new() },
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
}

/// Level points on audio tracks: a line across the track at the level in
/// effect (dB scale, -60..+6) with a handle at each point. Drag a handle to
/// move it (time) and change its level (height); right-click it to remove it.
/// Returns true when a right-click was used here.
fn draw_levels(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) -> bool {
    let s = ui.s();
    let col = ui.th.keyframe;
    let mut used = false;
    if !ui.inp.down[0] {
        ed.level_drag = None;
    }
    for ti in 0..ed.tracks.len() {
        if ed.tracks[ti].kind != TrackKind::Audio || ed.tracks[ti].levels.is_empty() {
            continue;
        }
        let Some((lr, sec)) = geo.row(ti) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h <= 4 * s {
            continue;
        }
        let (top, h) = (lr.y + 3 * s, (lr.h - 6 * s).max(1));
        let y_of = |g: f32| -> i32 {
            let db = if g <= 0.0 { -60.0 } else { (20.0 * g.log10()).clamp(-60.0, FADER_MAX_DB) };
            top + ((1.0 - (db + 60.0) / (60.0 + FADER_MAX_DB)) * h as f32) as i32
        };
        let g_of = |y: i32| -> f32 {
            let f = 1.0 - (y - top) as f32 / h as f32;
            let db = (f * (60.0 + FADER_MAX_DB) - 60.0).clamp(-60.0, FADER_MAX_DB);
            if db <= -59.5 { 0.0 } else { 10f32.powf(db / 20.0) }
        };
        let vol = ed.tracks[ti].volume;
        let pts = ed.tracks[ti].levels.clone();
        let at = |g: f32| if g < 0.0 { vol } else { g };
        // The line: the fader level, then each point's level from its time on.
        ui.c.push_clip(band);
        let mut x = lanes.x;
        let mut y = y_of(vol);
        for &(t, g) in &pts {
            let px = t2x(t);
            ui.c.line(x, y, px, y, s.max(1), with_alpha(col, 200));
            let ny = y_of(at(g));
            let rx = t2x(t + crate::app::audio::LEVEL_RAMP).max(px + 1);
            ui.c.line(px, y, rx, ny, s.max(1), with_alpha(col, 200));
            x = rx;
            y = ny;
        }
        ui.c.line(x, y, lanes.right(), y, s.max(1), with_alpha(col, 200));
        ui.c.pop_clip();
        // Handles.
        for (k, &(t, g)) in pts.iter().enumerate() {
            let (hx, hy) = (t2x(t), y_of(at(g)));
            let hr = Rect::new(hx - 5 * s, hy - 5 * s, 10 * s, 10 * s);
            if !band.contains(hx, hy) {
                continue;
            }
            let wid = id_n(&format!("lvl-{ti}"), k);
            let b = ui.behave(wid, hr);
            let level = if g < 0.0 { "back to the fader".to_string() } else { db_label(g) };
            ui.tip_hot(hr, &format!("Level point: {level}. Drag to move it or change its level; right-click to remove it."));
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Move level point");
                ed.level_drag = Some((ti, k));
            }
            if ed.level_drag == Some((ti, k)) && b.held {
                let nt = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
                let ng = if g < 0.0 { g } else { g_of(ui.inp.my) };
                if let Some(p) = ed.tracks[ti].levels.get_mut(k) {
                    *p = (nt, ng);
                }
                ed.tracks[ti].levels.sort_by(|a, b| a.0.total_cmp(&b.0));
                ed.level_drag = ed.tracks[ti].levels.iter().position(|p| p.0 == nt && p.1 == ng).map(|i| (ti, i));
                ui.st.cursor = Cursor::Move;
            }
            if b.hovered && ui.inp.pressed[1] {
                ed.record_edit("Remove level point");
                ed.tracks[ti].levels.remove(k);
                used = true;
                break;
            }
            let hot = b.hovered || b.held;
            let d = if hot { 6 * s } else { 4 * s };
            ui.c.fill_triangle([(hx, hy - d), (hx + d, hy), (hx - d, hy)], if hot { ui.th.clip_ink } else { col });
            ui.c.fill_triangle([(hx, hy + d), (hx + d, hy), (hx - d, hy)], if hot { ui.th.clip_ink } else { col });
        }
    }
    used
}

/// Fade bumpers: a small handle at each top corner of an audio clip (at the
/// end of its fade). Drag one for the fade length; click one for the Fades box.
/// Placed effects (sound effects, picture effects, colour floaters): a bar
/// on their track over the clips (under the clips' names), its strength drawn as a
/// ramp (eased in and out). Drag an end to change the length (the effect
/// repeats, it never stretches), the middle to move it, the small triangles
/// on top for the fades. Click selects (Delete removes; a colour floater's
/// settings are in Effects > Colour); right-click for its menu.
fn draw_fx_regions(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) -> bool {
    use crate::app::fxregion::MIN_LEN;
    let s = ui.s();
    let mut used = false;
    if !ui.inp.down[0] {
        ed.fx_rdrag = None;
    }
    let (mx, my) = (ui.inp.mx, ui.inp.my);
    let mut hit_any = false;
    for ti in 0..ed.tracks.len() {
        if ed.tracks[ti].fx.is_empty() {
            continue;
        }
        let Some((lr, sec)) = geo.row(ti) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h <= 8 * s {
            continue;
        }
        let bh = (crate::gfx::font::line_height(s) + 4 * s).min(lr.h / 2).max(8 * s);
        let regions = ed.tracks[ti].fx.clone();
        for g in &regions {
            let (xa, xb) = (t2x(g.start), t2x(g.end).max(t2x(g.start) + 4 * s));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            // Under the clips' names (clear of the flags' labels and duck levels lower down).
            let bar = Rect::new(xa, (lr.y + 22 * s).min(lr.bottom() - bh - s), xb - xa, bh);
            if bar.intersect(&band).h < 4 * s {
                continue;
            }
            let col = if g.is_audio() { ui.th.group_audio } else { ui.th.group_video };
            let sel = ed.fx_sel == Some(g.id);
            let (fi, fo) = (t2x(g.start + g.fade_in).clamp(xa, xb), t2x(g.end - g.fade_out).clamp(xa, xb));
            ui.c.push_clip(band);
            ui.c.fill_round_rect(bar, 3 * s, with_alpha(col, 60));
            // The strength: up over the fade in, full, down over the fade out.
            let (top, bot) = (bar.y + 2 * s, bar.bottom());
            ui.c.fill_rect(Rect::new(fi, top, (fo - fi).max(0), bot - top), with_alpha(col, 150));
            ui.c.fill_triangle([(xa, bot), (fi, top), (fi, bot)], with_alpha(col, 150));
            ui.c.fill_triangle([(fo, top), (xb, bot), (fo, bot)], with_alpha(col, 150));
            if sel {
                ui.c.stroke_rect(bar, 2 * s, ui.th.clip_ink);
            } else {
                ui.c.stroke_rect(bar, 1, col);
            }
            let vis = bar.intersect(&lanes);
            if vis.w > 30 * s {
                ui.text_left(vis.shrink_xy(5 * s, 0), &g.label, ui.th.dark_ink);
            }
            ui.c.pop_clip();
            // Parts: ends, fade triangles (wide enough, or selected), the body.
            let zone = (6 * s).min((xb - xa) / 3).max(2 * s);
            let fades = xb - xa >= 40 * s || sel;
            let tri = 6 * s;
            let fade_r = |x: i32| Rect::new(x - tri, bar.y - tri, 2 * tri, tri + 3 * s);
            let mut parts: Vec<(u8, Rect)> = Vec::new();
            if fades {
                parts.push((3, fade_r(fi)));
                parts.push((4, fade_r(fo)));
            }
            parts.push((0, Rect::new(xa, bar.y, zone, bar.h)));
            parts.push((1, Rect::new(xb - zone, bar.y, zone, bar.h)));
            parts.push((2, Rect::new(xa + zone, bar.y, (xb - xa - 2 * zone).max(0), bar.h)));
            for (part, pr) in parts {
                let pr = pr.intersect(&band);
                if pr.w <= 0 || pr.h <= 0 {
                    continue;
                }
                let b = ui.behave(id_n(&format!("fxr-{}", g.id), part as usize), pr);
                if b.hovered {
                    hit_any = true;
                }
                let tip = match part {
                    0 => format!("{}: drag to change where it starts (it repeats, it isn't stretched)", g.label),
                    1 => format!("{}: drag to change where it ends (it repeats, it isn't stretched)", g.label),
                    3 => format!("Fade in {:.2} s: drag", g.fade_in),
                    4 => format!("Fade out {:.2} s: drag", g.fade_out),
                    _ => format!("{} ({:.1} s): drag to move, click to select (Delete removes it{}); right-click for more", g.label, g.len(), if g.is_audio() { "" } else { "; its colour is in Effects > Colour" }),
                };
                ui.tip(pr, &tip);
                if b.held && ui.inp.pressed[0] {
                    ed.select_region(g.id);
                    ed.fx_rdrag = Some((g.id, part, x2t(mx) - g.start, false));
                }
                if b.held && ed.fx_rdrag.is_some_and(|d| d.0 == g.id && d.1 == part) {
                    let (_, _, grab, recorded) = ed.fx_rdrag.unwrap_or_default();
                    let t = if ui.inp.mods.shift { x2t(mx).max(0.0) } else { ed.snap_frame(x2t(mx).max(0.0)) };
                    let mut n = g.clone();
                    let len = g.len();
                    match part {
                        0 => n.start = t.min(g.end - MIN_LEN),
                        1 => n.end = t.max(g.start + MIN_LEN),
                        2 => {
                            n.start = ed.snap_frame((x2t(mx) - grab).max(0.0));
                            n.end = n.start + len;
                        }
                        3 => n.fade_in = (t - g.start).clamp(0.0, (len - g.fade_out).max(0.0)),
                        _ => n.fade_out = (g.end - t).clamp(0.0, (len - g.fade_in).max(0.0)),
                    }
                    n.tidy();
                    if n != *g {
                        if !recorded {
                            ed.record_edit(&format!("Adjust {}", g.label));
                            if let Some(d) = ed.fx_rdrag.as_mut() {
                                d.3 = true;
                            }
                        }
                        if let Some(r) = ed.region_mut(g.id) {
                            *r = n;
                        }
                    }
                }
                if b.hovered || b.held {
                    ui.st.cursor = if part == 2 { Cursor::Move } else { Cursor::ResizeH };
                }
                if b.hovered && ui.inp.pressed[1] && !used {
                    ed.select_region(g.id);
                    ed.fx_menu = Some((mx, my, g.id));
                    used = true;
                }
                if part >= 3 {
                    let x = pr.x + pr.w / 2;
                    let fill = if b.hovered || b.held { ui.th.clip_ink } else { col };
                    ui.c.push_clip(band);
                    ui.c.fill_triangle([(x - tri / 2 - s, bar.y - tri + s), (x + tri / 2 + s, bar.y - tri + s), (x, bar.y + s)], fill);
                    ui.c.pop_clip();
                } else if part < 2 && (b.hovered || b.held || sel) {
                    ui.c.push_clip(band);
                    let x = if part == 0 { xa } else { xb - 3 * s };
                    ui.c.fill_rect(Rect::new(x, bar.y, 3 * s, bar.h), ui.th.clip_ink);
                    ui.c.pop_clip();
                }
            }
        }
        // Keep them in order (a moved one may have passed another).
        ed.tracks[ti].fx.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    // A click anywhere else on the tracks: no placed effect selected.
    if ui.inp.pressed[0] && lanes.contains(mx, my) && !hit_any && !ui.blocked {
        ed.fx_sel = None;
    }
    used
}

fn draw_fade_bumpers(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) {
    let s = ui.s();
    if !ui.inp.down[0] {
        ed.fade_drag = None;
    }
    let ids: Vec<u64> = ed.clips.iter().filter(|c| c.kind == TrackKind::Audio).map(|c| c.id).collect();
    for cid in ids {
        let Some(ci) = ed.clips.iter().position(|c| c.id == cid) else { continue };
        let c = ed.clips[ci].clone();
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        let (x0, x1) = (t2x(c.start), t2x(c.end()));
        if band.h < 12 * s || x1 - x0 < 24 * s || x1 < lanes.x || x0 > lanes.right() {
            continue;
        }
        let over = Rect::new(x0, lr.y, x1 - x0, lr.h).contains(ui.inp.mx, ui.inp.my);
        let show = over || c.afx.fade_in > 0.0 || c.afx.fade_out > 0.0 || ed.fade_drag.is_some_and(|d| d.0 == cid) || ed.fade_box.as_ref().is_some_and(|b| b.clip == cid);
        if !show {
            continue;
        }
        for side in 0..2u8 {
            let len = if side == 0 { c.afx.fade_in } else { c.afx.fade_out };
            let hx = if side == 0 { t2x(c.start + len) } else { t2x(c.end() - len) };
            let hx = hx.clamp(x0 + 5 * s, x1 - 5 * s);
            let hr = Rect::new(hx - 5 * s, lr.y + 2 * s, 10 * s, 10 * s);
            if !band.contains(hx, hr.cy()) {
                continue;
            }
            let b = ui.behave(id_n(&format!("fade-{side}"), cid as usize), hr);
            ui.tip_hot(hr, &format!("Fade {} {:.1} s: drag to change it; click for the Fades box (length, curve, listen)", if side == 0 { "in" } else { "out" }, len));
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Fade");
                ed.fade_drag = Some((cid, side));
                ed.banner_press = Some(ui.inp.mx);
            }
            let moved = ed.banner_press.is_some_and(|x| (ui.inp.mx - x).abs() > 3 * s);
            if b.held && moved && ed.fade_drag == Some((cid, side)) {
                let t = x2t(ui.inp.mx);
                let a = &mut ed.clips[ci].afx;
                let room = (c.dur - if side == 0 { a.fade_out } else { a.fade_in }).max(0.0);
                let v = if side == 0 { t - c.start } else { c.end() - t };
                let v = ((v * 20.0).round() / 20.0).clamp(0.0, room);
                if side == 0 {
                    a.fade_in = v;
                } else {
                    a.fade_out = v;
                }
                ui.st.cursor = Cursor::ResizeH;
            }
            if b.clicked && !moved {
                ed.open_fade_box(cid, hx, hr.bottom());
            }
            let hot = b.hovered || b.held;
            let col = if hot { ui.th.clip_ink } else { ui.th.keyframe };
            ui.c.fill_round_rect(hr, 2 * s, col);
            ui.c.stroke_rect(hr, 1, with_alpha(0, 200));
        }
    }
}

/// Far-left Bar height button rect on a lane header (`headers` column).
fn lane_height_btn(headers: Rect, lane: Rect, s: i32) -> Option<Rect> {
    if lane.h <= 0 || headers.w < 8 {
        return None;
    }
    let sz = (lane.h - 2 * s).clamp(14 * s, 20 * s);
    Some(Rect::new(headers.x + 2 * s, lane.y + (lane.h - sz) / 2, sz, sz))
}

/// Hit-test + tip for Bar height. Uses `press` so the first claim wins —
/// call this before ruler / clip hits. Drawing is separate (`draw_lane_height`)
/// because Areas / Captions chrome fills paint over early draws.
/// Never opens panels or menus.
fn lane_popout(ui: &mut Ui, headers: Rect, lane: Rect, wid: &str, tip: &str, _expanded: bool) -> bool {
    let Some(btn) = lane_height_btn(headers, lane, ui.s()) else {
        return false;
    };
    let b = ui.press(id(wid), btn);
    ui.tip(btn, tip);
    b.clicked
}

/// Draw Bar height chrome after lane fills so the control stays visible.
/// Expanded → Minus (shrink); minimized → Plus (grow).
fn draw_lane_height(ui: &mut Ui, headers: Rect, lane: Rect, wid: &str, expanded: bool) {
    let Some(btn) = lane_height_btn(headers, lane, ui.s()) else {
        return;
    };
    let s = ui.s();
    let th = ui.th;
    let b = ui.behave(id(wid), btn);
    let rad = 3 * s;
    // Same face + green→orange outline as other buttons (reads on lane_alt).
    ui.button_face(btn, rad, &b, true);
    let ink = th.text;
    if expanded {
        let cy = btn.cy();
        let bar_h = (2 * s).max(2);
        ui.c.fill_rect(Rect::new(btn.x + 3 * s, cy - bar_h / 2, btn.w - 6 * s, bar_h), ink);
    } else {
        ui.icon(btn.shrink(2 * s), Icon::Plus, ink);
    }
}

/// Trash-can glyph for timeline remove (Areas / Socials / Highlights).
/// Same lid + body as cut/quiet/review banners — never an X on these strips.
fn draw_trash_can(ui: &mut Ui, r: Rect, ink: u32) {
    let s = ui.s();
    let (cx, cy) = (r.cx(), r.cy());
    ui.c.fill_rect(Rect::new(cx - 4 * s, cy - 4 * s, 8 * s, s.max(1)), ink);
    ui.c.stroke_rect(Rect::new(cx - 3 * s, cy - 2 * s, 6 * s, 7 * s), 1, ink);
}

/// Social strips inside an Areas-bar row: blue fill, phone badge,
/// green→orange outline (inverted when selected), grabbers, click selects /
/// plays, trash removes. Vertical / Zoom tracking writes blue keys used only when
/// this Social is exported.
fn shot_strips(ui: &mut Ui, ed: &mut Editor, band: Rect, lanes: Rect, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64, out: &mut Vec<Action>, only: Option<&[u64]>) {
    if !ed.shot_timeline || band.h <= 0 {
        return;
    }
    let s = ui.s();
    let th = ui.th;
    let col = th.keyframe_social;
    if !ui.inp.down[0] {
        ed.shot_edge = None;
    }
    let ids: Vec<u64> = ed
        .shots
        .iter()
        .map(|h| h.id)
        .filter(|id| only.map_or(true, |want| want.contains(id)))
        .collect();
    let at_play = ed.shot_at(ed.program.position).map(|s| s.id);
    let mut remove = None;
    let pad = 2 * s;
    let strip_h = (band.h - 2 * pad).max(8 * s);
    ui.c.push_clip(band.intersect(&Rect::new(lanes.x, band.y, lanes.w, band.h)));
    for sid in ids {
        let Some(sh) = ed.shots.iter().find(|h| h.id == sid).cloned() else { continue };
        let (xa, xb) = (t2x(sh.start), t2x(sh.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let strip = Rect::new(xa, band.y + pad, (xb - xa).max(6 * s), strip_h);
        let rad = 3 * s;
        let grab = (6 * s).min(strip.w / 3).max(2);
        for (part, r) in [(0u8, Rect::new(strip.x - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s)), (1, Rect::new(strip.right() - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s))] {
            let b = ui.behave(id_n(&format!("shot-edge-{part}"), sid as usize), r);
            if b.hovered || b.held {
                ui.st.cursor = Cursor::ResizeH;
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Adjust Social");
                ed.shot_edge = Some((sid, part));
            }
            if b.held && ed.shot_edge == Some((sid, part)) {
                let t = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
                ed.nudge_shot_edge(sid, part, t);
            }
        }
        let bin_s = 12 * s;
        let has_bin = strip.w > bin_s + 3 * grab + 10 * s;
        let br = Rect::new(strip.right() - grab / 2 - bin_s - s, strip.y + strip.h / 2 - bin_s / 2, bin_s, bin_s);
        let bin_btn = if has_bin { ui.behave(id_n("shot-bin", sid as usize), br) } else { crate::ui::Btn::default() };
        let body_w = if has_bin { br.x - (strip.x + grab / 2) - s } else { strip.w - grab };
        let body = Rect::new(strip.x + grab / 2, strip.y, body_w.max(1), strip.h);
        let bb = ui.behave(id_n("shot-body", sid as usize), body);
        let selected = ed.shot_sel == Some(sid) || at_play == Some(sid);
        let hot = bb.hovered || ed.shot_edge.is_some_and(|e| e.0 == sid) || selected;
        // Fill: social blue; selected / hot a touch brighter.
        ui.c.fill_round_rect(strip, rad, with_alpha(col, if selected { 255 } else if hot { 230 } else { 190 }));
        // Neon chrome: green→orange outline (inverted when selected / open).
        ui.outline(strip, rad, selected || hot);
        // Phone badge (vertical frame) on the left of the strip.
        let badge = Rect::new(strip.x + 2 * s, strip.y + s, 6 * s, strip.h - 2 * s);
        if badge.w >= 3 * s && strip.w > 14 * s {
            ui.c.fill_round_rect(badge, s, with_alpha(th.clip_ink, if selected { 90 } else { 60 }));
            ui.c.stroke_rect(badge, 1, th.clip_ink);
            let screen = badge.shrink(s.max(1));
            if screen.w > 1 && screen.h > 2 {
                ui.c.fill_round_rect(screen, (s / 2).max(1), with_alpha(col, 255));
            }
        }
        // Name when there is room.
        let name_x = strip.x + if strip.w > 18 * s { 10 * s } else { 3 * s };
        let name_r = Rect::new(name_x, strip.y, (if has_bin { br.x - name_x - s } else { strip.right() - name_x - grab }).max(0), strip.h);
        if name_r.w > ui.measure(&sh.name) / 2 {
            ui.c.push_clip(name_r);
            ui.text_left(name_r, &sh.name, th.clip_ink);
            ui.c.pop_clip();
        }
        if has_bin {
            ui.c.fill_round_rect(br, bin_s / 2, if bin_btn.hovered { th.danger } else { with_alpha(th.clip_ink, 140) });
            let ink = th.clip_ink;
            draw_trash_can(ui, br, ink);
            ui.tip(br, "Remove this Social (blue keys stay on clips; Ctrl+Z brings it back)");
            if bin_btn.clicked {
                remove = Some(sid);
            }
        }
        ui.tip(body, &format!("Social: {} ({:.1} s) — click to select / watch; double-click to rename; Export > Range picks this for vertical + tracking. Drag its ends to adjust.", sh.name, sh.end - sh.start));
        if bb.clicked {
            let now = std::time::Instant::now();
            if ed.shot_click.is_some_and(|(k, at)| k == sid && now.duration_since(at).as_millis() < 400) {
                ed.shot_click = None;
                ed.shot_sel = Some(sid);
                ed.name_shot(sid, body.x, body.bottom() + 4 * s);
            } else {
                ed.shot_click = Some((sid, now));
                ed.shot_sel = Some(sid);
                ed.listen(sh.start, sh.end - sh.start);
                out.push(Action::Notify(format!("Playing Social \"{}\"", sh.name)));
            }
        }
    }
    ui.c.pop_clip();
    if let Some(id) = remove {
        ed.delete_shot(id);
        out.push(Action::Notify("Social removed (blue keys stay; Ctrl+Z brings it back)".into()));
    }
}

/// Highlight strips inside an Areas-bar row: yellow, with grabbers at the
/// ends (drag to adjust; the copy is taken again), a click plays it, trash
/// removes it.
fn highlight_strips(ui: &mut Ui, ed: &mut Editor, band: Rect, lanes: Rect, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64, out: &mut Vec<Action>, only: Option<&[u64]>) {
    if !ed.hl_timeline || band.h <= 0 {
        return;
    }
    let s = ui.s();
    let col = ui.th.mark_highlight;
    if !ui.inp.down[0] {
        if let Some((id, _)) = ed.hl_edge.take() {
            ed.retake_highlight(id);
        }
    }
    let ids: Vec<u64> = ed
        .highlights
        .iter()
        .map(|h| h.id)
        .filter(|id| only.map_or(true, |want| want.contains(id)))
        .collect();
    let mut remove = None;
    let pad = 2 * s;
    let strip_h = (band.h - 2 * pad).max(6 * s);
    ui.c.push_clip(band.intersect(&Rect::new(lanes.x, band.y, lanes.w, band.h)));
    for hid in ids {
        let Some(h) = ed.highlights.iter().find(|h| h.id == hid).cloned() else { continue };
        let (xa, xb) = (t2x(h.start), t2x(h.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let strip = Rect::new(xa, band.y + pad, (xb - xa).max(4 * s), strip_h);
        let grab = (6 * s).min(strip.w / 3).max(2);
        for (part, r) in [(0u8, Rect::new(strip.x - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s)), (1, Rect::new(strip.right() - grab / 2, strip.y - 3 * s, grab, strip.h + 3 * s))] {
            let b = ui.behave(id_n(&format!("hl-edge-{part}"), hid as usize), r);
            if b.hovered || b.held {
                ui.st.cursor = Cursor::ResizeH;
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Adjust highlight");
                ed.hl_edge = Some((hid, part));
            }
            if b.held && ed.hl_edge == Some((hid, part)) {
                let t = ed.snap_frame(x2t(ui.inp.mx).max(0.0));
                if let Some(hh) = ed.highlights.iter_mut().find(|x| x.id == hid) {
                    if part == 0 {
                        hh.start = t.min(hh.end - 0.2);
                    } else {
                        hh.end = t.max(hh.start + 0.2);
                    }
                }
            }
        }
        // Trash: same affordance as cut/quiet/review area banners (not an X).
        let bin_s = 12 * s;
        let has_bin = strip.w > bin_s + 3 * grab;
        let br = Rect::new(strip.right() - grab / 2 - bin_s - s, strip.y + strip.h / 2 - bin_s / 2, bin_s, bin_s);
        let bin_btn = if has_bin { ui.behave(id_n("hl-bin", hid as usize), br) } else { crate::ui::Btn::default() };
        let body_w = if has_bin { br.x - (strip.x + grab / 2) - s } else { strip.w - grab };
        let body = Rect::new(strip.x + grab / 2, strip.y, body_w.max(1), strip.h);
        let bb = ui.behave(id_n("hl-body", hid as usize), body);
        let hot = bb.hovered || ed.hl_edge.is_some_and(|e| e.0 == hid);
        ui.c.fill_round_rect(strip, 2 * s, with_alpha(col, if hot { 255 } else { 210 }));
        ui.c.fill_rect(Rect::new(strip.x, strip.y, 2 * s, strip.h), rgb(120, 90, 0));
        ui.c.fill_rect(Rect::new(strip.right() - 2 * s, strip.y, 2 * s, strip.h), rgb(120, 90, 0));
        if has_bin {
            ui.c.fill_round_rect(br, bin_s / 2, if bin_btn.hovered { ui.th.danger } else { rgb(90, 60, 10) });
            draw_trash_can(ui, br, ui.th.clip_ink);
            ui.tip(br, "Remove this highlight (its clips stay; Ctrl+Z brings it back)");
            if bin_btn.clicked {
                remove = Some(hid);
            }
        }
        ui.tip(body, &format!("Highlight: {} ({:.1} s) - click to watch it, drag its ends to adjust. It's in the Media Library too.", h.name, h.end - h.start));
        if bb.clicked {
            ed.listen(h.start, h.end - h.start);
            out.push(Action::Notify(format!("Playing the highlight \"{}\"", h.name)));
        }
    }
    ui.c.pop_clip();
    if let Some(id) = remove {
        ed.delete_highlight(id);
        out.push(Action::Notify("Highlight removed (its clips stay where they are; Ctrl+Z brings it back)".into()));
    }
}

/// Highlighted footage: a light yellow tint over the tracks.
fn highlight_tint(ui: &mut Ui, ed: &Editor, lanes: Rect, t2x: &dyn Fn(f64) -> i32) {
    ui.c.push_clip(lanes);
    for h in &ed.highlights {
        let (xa, xb) = (t2x(h.start), t2x(h.end));
        if xb >= lanes.x && xa <= lanes.right() {
            ui.c.fill_rect(Rect::new(xa, lanes.y, (xb - xa).max(1), lanes.h), with_alpha(ui.th.mark_highlight, 26));
        }
    }
    ui.c.pop_clip();
}

/// Social ranges: a light blue tint over the tracks (same idea as highlight yellow).
fn social_tint(ui: &mut Ui, ed: &Editor, lanes: Rect, t2x: &dyn Fn(f64) -> i32) {
    ui.c.push_clip(lanes);
    for sh in &ed.shots {
        let (xa, xb) = (t2x(sh.start), t2x(sh.end));
        if xb >= lanes.x && xa <= lanes.right() {
            ui.c.fill_rect(Rect::new(xa, lanes.y, (xb - xa).max(1), lanes.h), with_alpha(ui.th.keyframe_social, 28));
        }
    }
    ui.c.pop_clip();
}

/// When the Areas bar is minimized: thin coloured lines for every visible range
/// inside the collapsed strip (track tints / ruler flags are drawn separately).
fn draw_minimized_area_lines(ui: &mut Ui, ed: &Editor, bar: Rect, lanes: Rect, t2x: &dyn Fn(f64) -> i32) {
    use super::editor::areas::{stagger_lanes, StaggerKind};
    let items = ed.areas_stagger_items();
    if items.is_empty() || bar.h <= 0 {
        return;
    }
    let lanes_assign = stagger_lanes(&items);
    let n = (lanes_assign.iter().copied().max().unwrap_or(0) + 1) as i32;
    let s = ui.s();
    // Keep lines inside the header: one or more 2–3 px rows, staggered when needed.
    let line_h = (3 * s).max(2).min((bar.h - 2).max(1));
    let gap = 1.max(s / 2);
    let usable = (bar.h - 2).max(line_h);
    let step = ((line_h + gap).min(usable / n.max(1))).max(line_h);
    let band = Rect::new(lanes.x, bar.y, lanes.w, bar.h);
    ui.c.push_clip(band);
    for (item, &lane) in items.iter().zip(&lanes_assign) {
        let (xa, xb) = (t2x(item.start), t2x(item.end));
        if xb < lanes.x || xa > lanes.right() {
            continue;
        }
        let col = match item.kind {
            StaggerKind::Social => ui.th.keyframe_social,
            StaggerKind::Highlight => ui.th.mark_highlight,
            StaggerKind::Quiet => ui.th.mark_quiet,
            StaggerKind::Cut | StaggerKind::Review => {
                // Match open/closed colours used on the timeline tints.
                if let Some(q) = ed.areas.get(item.index) {
                    area_col(q)
                } else {
                    ui.th.mark_area
                }
            }
        };
        let y = (bar.y + 1 + lane as i32 * step).min(bar.bottom() - line_h);
        let a = xa.max(lanes.x);
        let w = (xb.min(lanes.right()) - a).max(2);
        ui.c.fill_rect(Rect::new(a, y, w, line_h), with_alpha(col, 235));
    }
    ui.c.pop_clip();
}

/// Quiet / cut / review marks over the tracks and on the ruler (always, even
/// when the Areas bar is shrunk — banners alone are hidden when minimized).
fn draw_area_track_and_ruler(ui: &mut Ui, ed: &Editor, lanes: Rect, ruler: Rect, bar: Rect, t2x: &dyn Fn(f64) -> i32) {
    if ed.areas.is_empty() {
        return;
    }
    let s = ui.s();
    let tracks = Rect::new(lanes.x, bar.bottom(), lanes.w, (lanes.bottom() - bar.bottom()).max(0));
    for q in &ed.areas {
        let (sa, sb) = (t2x(q.start), t2x(q.end));
        let (xa, xb) = (sa.max(lanes.x), sb.min(lanes.right()));
        if xb <= xa {
            continue;
        }
        let col = area_col(q);
        if tracks.h > 0 {
            let over = Rect::new(xa, tracks.y, xb - xa, tracks.h);
            ui.c.push_clip(tracks);
            ui.c.fill_rect(over, with_alpha(col, if q.remove { 38 } else { 14 }));
            if q.remove {
                ui.c.push_clip(over.intersect(&tracks));
                let step = 12 * s;
                let mut x = over.x - over.h - ((over.x - lanes.x) % step);
                while x < over.right() {
                    ui.c.line(x, over.bottom(), x + over.h, over.y, 1, with_alpha(col, 60));
                    x += step;
                }
                ui.c.pop_clip();
            }
            for x in [sa, sb] {
                if x >= lanes.x && x <= lanes.right() {
                    ui.c.vline(x, tracks.y, tracks.bottom(), 1, with_alpha(col, 160));
                }
            }
            ui.c.pop_clip();
        }
        ui.c.push_clip(ruler);
        let rs = Rect::new(xa, ruler.bottom() - 5 * s, xb - xa, 5 * s);
        ui.c.fill_rect(rs, if q.remove { col } else { with_alpha(col, 120) });
        if sa >= lanes.x - 1 {
            let top = ruler.bottom() - 15 * s;
            ui.c.vline(sa, top, ruler.bottom(), (s + s / 2).max(1), col);
            let cloth = [(sa + s, top), (sa + 9 * s, top + 3 * s + s / 2), (sa + s, top + 7 * s)];
            if q.remove {
                ui.c.fill_triangle(cloth, col);
            } else {
                ui.c.line(cloth[0].0, cloth[0].1, cloth[1].0, cloth[1].1, 1, col);
                ui.c.line(cloth[1].0, cloth[1].1, cloth[2].0, cloth[2].1, 1, col);
            }
        }
        ui.c.pop_clip();
    }
}

/// Transitions on clips: click a mark to select it (Delete removes it; the
/// Inspector shows its settings), drag either side to change its length.
fn transition_marks(ui: &mut Ui, ed: &mut Editor, geo: &Geo, lanes: Rect, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) {
    let s = ui.s();
    if !ui.inp.down[0] {
        ed.tr_drag = None;
    }
    let half = 0.5 / ed.fps.max(1.0);
    let clips: Vec<Clip> = ed.clips.iter().filter(|c| c.kind == TrackKind::Video && (c.tin.is_some() || c.tout.is_some())).cloned().collect();
    for c in clips {
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h < 8 * s {
            continue;
        }
        for at_start in [true, false] {
            let Some(t) = (if at_start { c.tin.clone() } else { c.tout.clone() }) else { continue };
            let joined = at_start && ed.clips.iter().any(|p| p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half);
            let (a, b) = if !at_start {
                (t2x(c.end() - t.dur).min(t2x(c.end()) - 6 * s), t2x(c.end()))
            } else {
                let from = if joined { c.start - t.lead() } else { c.start };
                (t2x(from), t2x(from + t.dur).max(t2x(from) + 6 * s))
            };
            let mark = Rect::new(a, lr.y + s, (b - a).max(1), (lr.h - 2 * s).max(8 * s)).intersect(&band);
            if mark.w <= 0 {
                continue;
            }
            let sel = ed.tr_sel == Some((c.id, at_start));
            let grab = (5 * s).min(mark.w / 3).max(2);
            let wid = (c.id as usize).wrapping_mul(2) + at_start as usize;
            for (part, r) in [(0u8, Rect::new(mark.x - grab / 2, mark.y, grab, mark.h)), (1, Rect::new(mark.right() - grab / 2, mark.y, grab, mark.h)), (2, Rect::new(mark.x + grab / 2, mark.y, (mark.w - grab).max(1), mark.h))] {
                // The edges only work on the selected transition (so clicking a clip still selects the clip).
                if part < 2 && !sel {
                    continue;
                }
                let bh = ui.behave(id_n(&format!("trm-{part}"), wid), r);
                if part < 2 && (bh.hovered || bh.held) {
                    ui.st.cursor = Cursor::ResizeH;
                }
                if bh.held && ui.inp.pressed[0] {
                    if part == 2 {
                        ed.tr_sel = Some((c.id, at_start));
                        ed.selected.clear();
                    } else {
                        ed.record_edit("Transition length");
                        ed.tr_drag = Some(part);
                    }
                }
                if part < 2 && bh.held && ed.tr_drag == Some(part) {
                    let x = x2t(ui.inp.mx);
                    let nd = if !at_start {
                        c.end() - x
                    } else if joined {
                        match t.align {
                            0 => 2.0 * (x - c.start).abs(),
                            _ => (x - c.start).abs(),
                        }
                    } else {
                        x - c.start
                    };
                    let nd = ((nd * 20.0).round() / 20.0).clamp(0.1, c.dur.max(0.1));
                    if let Some(cc) = ed.clips.iter_mut().find(|x| x.id == c.id) {
                        if let Some(tt) = if at_start { cc.tin.as_mut() } else { cc.tout.as_mut() } {
                            tt.dur = nd;
                        }
                    }
                }
            }
            if sel {
                ui.c.stroke_rect(mark.shrink(-s), 2 * s, ui.th.clip_ink);
                ui.c.fill_rect(Rect::new(mark.x - s, mark.y, 2 * s, mark.h), ui.th.clip_ink);
                ui.c.fill_rect(Rect::new(mark.right() - s, mark.y, 2 * s, mark.h), ui.th.clip_ink);
            }
        }
    }
}

/// The Inspector's speed zone: a row per point (its place on the timeline,
/// nudged a frame at a time, and its speed, stepped), then Add a point at the
/// playhead and Remove the zone. Returns the y below it.
fn speed_zone_rows(ui: &mut Ui, ed: &mut Editor, c: &Clip, kx: i32, kw: i32, mut y: i32) -> i32 {
    use crate::app::ramp::{is_edge, snap_speed, MAX, MIN};
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    ui.text_left(Rect::new(kx, y + 2 * s, kw, rh), &format!("Speed zone ({} points)", c.ramp.len()), th.text_faint);
    y += rh + 2 * s;
    let bw = 20 * s;
    let mut change: Option<(usize, f64, f64)> = None;
    let mut remove = None;
    let f = ed.frame();
    for (k, p) in c.ramp.iter().enumerate() {
        let t = c.t_at(p.at);
        let edge = is_edge(&c.ramp, k, c.speed) || k == 0 || k + 1 == c.ramp.len();
        // [x] [-] time [+]   [-] speed [+]   (from the right: speed, then time)
        let xr = Rect::new(kx + kw - bw, y, bw, rh);
        let sp_plus = Rect::new(xr.x - bw - 6 * s, y, bw, rh);
        let sp_val = Rect::new(sp_plus.x - 46 * s, y, 46 * s, rh);
        let sp_minus = Rect::new(sp_val.x - bw, y, bw, rh);
        let t_plus = Rect::new(sp_minus.x - bw - 6 * s, y, bw, rh);
        let t_minus = Rect::new(kx, y, bw, rh);
        let t_val = Rect::new(t_minus.right(), y, (t_plus.x - t_minus.right()).max(0), rh);
        ui.text_center(t_val, &ed.timecode(t), th.text);
        ui.tip(t_val, "Where the point is on the timeline (the moment of the footage it is on stays with it)");
        if ui.button(id_n("sz-tm", k), t_minus, "<") {
            change = Some((k, c.src_at(t - f), p.speed));
        }
        ui.tip(t_minus, "A frame earlier");
        if ui.button(id_n("sz-tp", k), t_plus, ">") {
            change = Some((k, c.src_at(t + f), p.speed));
        }
        ui.tip(t_plus, "A frame later");
        // (The first and last points too: here only. Their speed holds before / after the ramp.)
        {
            ui.text_center(sp_val, &format!("{}x", super::editor::fmt_speed(p.speed)), if edge { th.text_dim } else { th.text });
            if ui.button(id_n("sz-sm", k), sp_minus, "-") {
                change = Some((k, p.at, snap_speed((p.speed / 1.1).max(MIN))));
            }
            ui.tip(sp_minus, "Slower");
            if ui.button(id_n("sz-sp", k), sp_plus, "+") {
                change = Some((k, p.at, snap_speed((p.speed * 1.1).min(MAX))));
            }
            ui.tip(sp_plus, "Faster");
        }
        if ui.button(id_n("sz-x", k), xr, "x") {
            remove = Some(k);
        }
        ui.tip(xr, "Remove this point (with two left, the whole zone)");
        y += rh + 2 * s;
    }
    if let Some((k, at, sp)) = change {
        let mut keys = c.ramp.clone();
        let lo = if k > 0 { keys[k - 1].at } else { f64::NEG_INFINITY };
        let hi = keys.get(k + 1).map_or(f64::INFINITY, |n| n.at);
        keys[k].at = at.clamp(lo, hi);
        keys[k].speed = sp;
        ed.notice = Some(ed.set_ramp(c.id, keys, "Adjust speed zone"));
    }
    if let Some(k) = remove {
        ed.notice = Some(ed.ramp_remove_point(c.id, k));
    }
    let mut x = kx;
    for (k, label) in [(0, "Add a point at the playhead"), (1, "Remove the zone")] {
        let w = (ui.measure(label) + 16 * s).min(kw);
        if x + w > kx + kw && x > kx {
            x = kx;
            y += rh + 3 * s;
        }
        let br = Rect::new(x, y, w, rh);
        if ui.button(id_n("sz-act", k), br, label) {
            let t = ed.program.position;
            ed.notice = Some(if k == 0 { ed.ramp_add_point(c.id, t) } else { ed.remove_speed_zone(c.id) });
        }
        x += w + 4 * s;
    }
    y + rh + 6 * s
}

/// Speed zones on clips, drawn like volume zones: the speed as a line over
/// the clip (1x across the middle, faster higher, slower lower: each step up
/// doubles it), with a handle on every point and on the middle of every part.
/// Ticks along the clip's top mark each second of footage (closer together
/// where it plays faster). Drag a point: its moment and speed (Ctrl: only
/// its speed, Shift: only its moment; the zone's end points only move, with
/// Ctrl their ramp moves along). Drag a part's middle: that part faster /
/// slower (Ctrl: the part moves along the footage). Alt+click: the
/// Inspector's fine control. Right-click: the zone's menu.
fn draw_speed_zones(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64, out: &mut Vec<Action>) -> bool {
    use crate::app::ramp::{dragged, is_edge, snap_speed, RampDrag, MAX, MIN};
    let s = ui.s();
    let col = ui.th.zone_speed;
    let mut used = false;
    if !ui.inp.down[0] {
        ed.ramp_drag = None;
    }
    let (ctrl, shift, alt) = (ui.inp.mods.ctrl, ui.inp.mods.shift, ui.inp.mods.alt);
    // On the video clip of a group (its sound has the same zone), else on the clip.
    let ids: Vec<u64> = ed
        .clips
        .iter()
        .filter(|c| c.has_ramp() && (c.kind == TrackKind::Video || !ed.clips.iter().any(|o| c.link != 0 && o.link == c.link && o.kind == TrackKind::Video)))
        .map(|c| c.id)
        .collect();
    for id in ids {
        let Some(c) = ed.clip(id).cloned() else { continue };
        let Some((lr, sec)) = geo.row(c.track) else { continue };
        let (x0, x1) = (t2x(c.start), t2x(c.end()));
        let area = Rect::new(x0, lr.y, (x1 - x0).max(1), lr.h).intersect(&sec).intersect(&lanes);
        if area.w <= 0 || area.h <= 12 * s {
            continue;
        }
        let top = lr.y + 8 * s;
        let h = (lr.h - 16 * s).max(8);
        let mid = top + h / 2;
        let half = h as f64 / 2.0;
        let y_of = |sp: f64| (mid - (sp.max(1e-3).log2() / 4.0 * half) as i32).clamp(top, top + h);
        let sp_of = |y: i32| snap_speed(2f64.powf((mid - y) as f64 / half * 4.0).clamp(MIN, MAX));
        let map = c.speed_map();
        ui.c.push_clip(area);
        // Each second of footage: a tick along the top.
        let (ua, ub) = (c.in_point, c.src_end());
        let mut u = ua.ceil();
        let mut ticks = 0;
        while u < ub && ticks < 4000 {
            let x = t2x(c.start + map.tau_at(u));
            if x >= area.x && x <= area.right() {
                ui.c.vline(x, lr.y + 2 * s, lr.y + 6 * s, 1, with_alpha(col, 200));
            }
            u += 1.0;
            ticks += 1;
        }
        // The clip's own speed, and the zone's speed along it.
        let yb = y_of(c.speed);
        ui.c.hline(area.x, area.right(), yb, 1, with_alpha(col, 80));
        let step = (2 * s).max(1);
        let mut prev: Option<(i32, i32)> = None;
        let mut x = area.x;
        while x <= area.right() {
            let y = y_of(map.speed_at(map.src_at(x2t(x) - c.start)));
            ui.c.fill_rect(Rect::new(x, y.min(yb), step, (y - yb).abs().max(1)), with_alpha(col, 40));
            if let Some((px, py)) = prev {
                ui.c.line(px, py, x, y, s.max(1), col);
            }
            prev = Some((x, y));
            x += step;
        }
        ui.c.pop_clip();
        // Handles: the parts' middles, then the points (on top).
        let keys = c.ramp.clone();
        let n = keys.len();
        let kx = |k: usize| t2x(c.start + map.tau_at(keys[k].at));
        let mut spots: Vec<(u8, usize, i32, i32)> = Vec::new();
        for k in 0..n.saturating_sub(1) {
            let (xa, xb) = (kx(k), kx(k + 1));
            if xb - xa >= 28 * s {
                spots.push((1, k, (xa + xb) / 2, y_of(map.speed_at((keys[k].at + keys[k + 1].at) / 2.0))));
            }
        }
        for k in 0..n {
            // A step (two points on one moment): side by side, the speed
            // before it on the left, after it on the right.
            let same = |a: usize, b: usize| b < n && (keys[a].at - keys[b].at).abs() < 1e-9;
            let nudge = if k > 0 && same(k - 1, k) { 6 * s } else if same(k, k + 1) { -6 * s } else { 0 };
            spots.push((0, k, kx(k) + nudge, y_of(keys[k].speed)));
        }
        for (part, k, hx, hy) in spots {
            let hr = Rect::new(hx - 6 * s, hy - 6 * s, 12 * s, 12 * s);
            if !area.contains(hx.clamp(area.x, area.right() - 1), hy) || hx < area.x - 6 * s || hx > area.right() + 6 * s {
                continue;
            }
            let b = ui.behave(id_n(&format!("rz-{id}-{part}"), k), hr);
            let edge = part == 0 && is_edge(&keys, k, c.speed);
            let tip = match part {
                0 if edge => format!("Speed zone {}: drag to move it (Ctrl: its ramp moves along). Right-click for options, Alt+click for fine control", if k == 0 { "start" } else { "end" }),
                0 => format!("Speed point {}x: drag (Ctrl: only the speed, Shift: only the moment). Right-click for options, Alt+click for fine control", super::editor::fmt_speed(keys[k].speed)),
                _ => "This part of the speed zone: drag up = faster, down = slower (Ctrl: move it along). Right-click for options, Alt+click for fine control".to_string(),
            };
            ui.tip(hr, &tip);
            if b.hovered && ui.inp.pressed[0] && alt {
                // Fine control: the clip in the Inspector.
                ed.selected = ed.group_of(id);
                ed.ramp_drag = None;
                ui.st.active = 0;
                out.push(Action::ShowPanel(PanelId::Inspector));
                out.push(Action::Notify("The speed zone's points are in the Inspector: exact moments and speeds".into()));
                used = true;
                break;
            }
            if b.held && ui.inp.pressed[0] {
                ed.record_edit("Adjust speed zone");
                ed.ramp_drag = Some(RampDrag { clip: id, part, idx: k, ctrl, shift, keys: keys.clone(), before: c.clone(), u0: c.src_at(x2t(ui.inp.mx)) });
            }
            if b.held && ed.ramp_drag.as_ref().is_some_and(|d| d.clip == id && d.part == part && d.idx == k) {
                if let Some(d) = ed.ramp_drag.clone() {
                    // The footage under the pointer: the clip's footage keeps its place on
                    // screen however the zone changes (ramp::Warp), so nothing shifts under
                    // the pointer. A point keeps where it was grabbed (a step's halves sit
                    // beside their moment).
                    let u = c.src_at(x2t(ui.inp.mx));
                    let u = match d.keys.get(d.idx) {
                        Some(k) if d.part == 0 => k.at + u - d.u0,
                        _ => u,
                    };
                    let nk = dragged(&d, u, sp_of(ui.inp.my));
                    if nk != c.ramp {
                        let _ = ed.set_ramp_now(id, nk);
                    }
                }
                ui.st.cursor = if part == 1 && !ctrl { Cursor::ResizeV } else { Cursor::Move };
            }
            if b.hovered && ui.inp.pressed[1] {
                ed.ramp_menu = Some((ui.inp.mx, ui.inp.my, id, k, part, x2t(ui.inp.mx)));
                used = true;
                break;
            }
            let hot = b.hovered || b.held;
            let fill = if hot { ui.th.clip_ink } else { col };
            if part == 1 {
                ui.c.fill_round_rect(Rect::new(hx - 7 * s, hy - 3 * s, 14 * s, 6 * s), 2 * s, fill);
            } else {
                let d = 5 * s;
                ui.c.fill_triangle([(hx, hy - d), (hx + d, hy), (hx - d, hy)], fill);
                ui.c.fill_triangle([(hx - d, hy), (hx + d, hy), (hx, hy + d)], fill);
            }
            // The speed, while dragging or pointing, and on parts with room.
            let label_it = hot || (part == 1 && keys.get(k).zip(keys.get(k + 1)).is_some_and(|(a, b)| (a.speed - b.speed).abs() < 1e-6));
            if label_it {
                let sp = if part == 0 { keys[k].speed } else { map.speed_at((keys[k].at + keys.get(k + 1).map_or(keys[k].at, |n| n.at)) / 2.0) };
                let label = format!("{}x", super::editor::fmt_speed(sp));
                let lw = ui.measure(&label) + 8 * s;
                let ly = if hy + 8 * s + ui.m.text_h() < area.bottom() { hy + 7 * s } else { hy - 9 * s - ui.m.text_h() };
                let lrr = Rect::new(hx - lw / 2, ly, lw, ui.m.text_h() + 2 * s);
                ui.c.push_clip(area);
                ui.c.fill_round_rect(lrr, 2 * s, with_alpha(0, 170));
                ui.text_center(lrr, &label, col);
                ui.c.pop_clip();
            }
        }
        if used {
            break;
        }
    }
    used
}

/// Ducks on audio tracks: a shaded dip with three handles - its start and end
/// at the top corners (with Ctrl: the fade in / out, on the floor) and its
/// level in the middle of the floor. Right-click a handle to remove the duck.
fn draw_ducks(ui: &mut Ui, ed: &mut Editor, lanes: Rect, geo: &Geo, t2x: &dyn Fn(f64) -> i32, x2t: &dyn Fn(i32) -> f64) -> bool {
    use crate::app::audio::LEVEL_RAMP;
    let s = ui.s();
    let col = ui.th.zone_volume;
    let mut used = false;
    if !ui.inp.down[0] {
        ed.duck_drag = None;
    }
    let ctrl = ui.inp.mods.ctrl;
    for ti in 0..ed.tracks.len() {
        if ed.tracks[ti].kind != TrackKind::Audio || ed.tracks[ti].ducks.is_empty() {
            continue;
        }
        let Some((lr, sec)) = geo.row(ti) else { continue };
        let band = lr.intersect(&sec).intersect(&lanes);
        if band.h <= 8 * s {
            continue;
        }
        // 0 dB at the top of the row, -40 dB at the bottom.
        // 0 dB a little below the top of the row (the clips' fade bumpers live up there).
        let (top, h) = (lr.y + 14 * s, (lr.h - 18 * s).max(1));
        // +12 dB at the top, 0 dB a little below, -40 dB at the bottom (a zone can raise or lower).
        let y_of = |db: f32| top + ((ZONE_MAX_DB - db).clamp(0.0, ZONE_SPAN) / ZONE_SPAN * h as f32) as i32;
        let db_of = |y: i32| ZONE_MAX_DB - ((((y - top) as f32 / h as f32) * ZONE_SPAN).clamp(0.0, ZONE_SPAN) * 2.0).round() / 2.0;
        let ducks = ed.tracks[ti].ducks.clone();
        for (k, d) in ducks.iter().enumerate() {
            let (xa, xb) = (t2x(d.start), t2x(d.end));
            if xb < lanes.x || xa > lanes.right() {
                continue;
            }
            let mid = (xa + xb) / 2;
            let fi = t2x(d.start + d.fade_in.max(LEVEL_RAMP)).min(mid);
            let fo = t2x(d.end - d.fade_out.max(LEVEL_RAMP)).max(mid);
            let yf = y_of(d.db);
            ui.c.push_clip(band);
            let shade = with_alpha(col, 50);
            ui.c.fill_rect(Rect::new(fi, top, (fo - fi).max(1), (yf - top).max(1)), shade);
            ui.c.fill_triangle([(xa, top), (fi, top), (fi, yf)], shade);
            ui.c.fill_triangle([(fo, top), (xb, top), (fo, yf)], shade);
            ui.c.line(xa, top, fi, yf, s.max(1), col);
            ui.c.line(fi, yf, fo, yf, s.max(1), col);
            ui.c.line(fo, yf, xb, top, s.max(1), col);
            ui.c.line(xa, top, xb, top, 1, with_alpha(col, 120));
            ui.c.pop_clip();
            let fades = ed.duck_drag.map(|g| g.3).unwrap_or(ctrl);
            let spots = [
                (0u8, if fades { (fi, yf) } else { (xa, top) }),
                (1, if fades { (fo, yf) } else { (xb, top) }),
                (2, ((fi + fo) / 2, yf)),
            ];
            for (part, (hx, hy)) in spots {
                let hr = Rect::new(hx - 6 * s, hy - 6 * s, 12 * s, 12 * s);
                if !band.contains(hx, hy.clamp(band.y, band.bottom() - 1)) {
                    continue;
                }
                let b = ui.behave(id_n(&format!("duck-{ti}-{part}"), k), hr);
                let tip = match (part, fades) {
                    (2, _) => format!("Volume zone {:+.1} dB: drag up / down (up to +12 dB). Right-click for its options.", d.db),
                    (0, false) => "Volume zone start: drag. Hold Ctrl for the fade in.".to_string(),
                    (1, false) => "Volume zone end: drag. Hold Ctrl for the fade out.".to_string(),
                    (0, true) => format!("Fade in {:.2} s: drag", d.fade_in),
                    _ => format!("Fade out {:.2} s: drag", d.fade_out),
                };
                ui.tip(hr, &tip);
                if b.held && ui.inp.pressed[0] {
                    ed.record_edit("Adjust volume zone");
                    ed.duck_drag = Some((ti, k, part, ctrl));
                }
                if b.held && ed.duck_drag.is_some_and(|g| g.0 == ti && g.1 == k && g.2 == part) {
                    let t = if ui.inp.mods.shift { x2t(ui.inp.mx).max(0.0) } else { ed.snap_frame(x2t(ui.inp.mx).max(0.0)) };
                    if let Some(dd) = ed.tracks[ti].ducks.get_mut(k) {
                        let len = dd.end - dd.start;
                        match (part, fades) {
                            (0, false) => dd.start = t.min(dd.end - 0.1),
                            (1, false) => dd.end = t.max(dd.start + 0.1),
                            (0, true) => dd.fade_in = (t - dd.start).clamp(0.0, (len - dd.fade_out).max(0.0)),
                            (1, true) => dd.fade_out = (dd.end - t).clamp(0.0, (len - dd.fade_in).max(0.0)),
                            _ => dd.db = db_of(ui.inp.my),
                        }
                        let len = dd.end - dd.start;
                        dd.fade_in = dd.fade_in.min(len);
                        dd.fade_out = dd.fade_out.min(len - dd.fade_in);
                    }
                    ui.st.cursor = if part == 2 { Cursor::ResizeV } else { Cursor::ResizeH };
                }
                if b.hovered && ui.inp.pressed[1] {
                    // Its options and shortcuts (deleting is one choice there).
                    ed.zone_menu = Some((ui.inp.mx, ui.inp.my, ti, k));
                    used = true;
                    break;
                }
                let hot = b.hovered || b.held;
                let fill = if hot { ui.th.clip_ink } else { col };
                if part == 2 {
                    ui.c.fill_round_rect(hr.shrink(s), 2 * s, fill);
                    if hot || xb - xa > 90 * s {
                        let label = format!("{:.1} dB", d.db);
                        let lw = ui.measure(&label) + 8 * s;
                        let lrr = Rect::new(hx - lw / 2, (hy + 8 * s).min(band.bottom() - ui.m.text_h() - 2 * s), lw, ui.m.text_h() + 2 * s);
                        ui.c.fill_round_rect(lrr, 2 * s, with_alpha(0, 170));
                        ui.text_center(lrr, &label, col);
                    }
                } else if fades {
                    ui.c.fill_triangle([(hx, hy - 6 * s), (hx + 6 * s, hy + 5 * s), (hx - 6 * s, hy + 5 * s)], fill);
                } else {
                    ui.c.fill_rect(Rect::new(hx - 2 * s, hy - 5 * s, 4 * s, 12 * s), fill);
                }
            }
            if used {
                break;
            }
            if ed.tracks[ti].ducks.len() != ducks.len() {
                break;
            }
        }
        ed.tracks[ti].ducks.sort_by(|x, y| x.start.total_cmp(&y.start));
    }
    used
}

/// Transition marks and audio effect signs on a clip.
fn clip_marks(ui: &mut Ui, ed: &Editor, c: &Clip, cr: Rect, t2x: &dyn Fn(f64) -> i32) {
    let s = ui.s();
    let half = 0.5 / ed.fps.max(1.0);
    let tcol = ui.th.mark_highlight;
    // A solid block over the cut (or at a lone edge) the height of the clip,
    // showing the transition itself half way through (between two stand-in
    // shots), labelled when there's room.
    let mark = |ui: &mut Ui, xa: i32, xb: i32, label: &str, kind: &str| {
        let r = Rect::new(xa, cr.y + s, (xb - xa).max(4 * s), (cr.h - 2 * s).max(8 * s));
        let (w, h) = ((r.w as usize).clamp(4, 96), (r.h as usize).clamp(4, 54));
        // Half way through; played over and over while the pointer is on it.
        let p = if ui.hover(r.intersect(&ui.c.clip())) {
            ui.st.animating = true;
            let t = crate::ui::anim_time();
            (t * 0.8).fract()
        } else {
            0.5
        };
        let px = super::effects_panel::transition_example(kind, p, w, h);
        ui.c.blit_scaled(r, &px, w, h);
        ui.c.stroke_rect(r, 1, with_alpha(tcol, 230));
        let lw = ui.measure(label) + 8 * s;
        if r.w > lw + 4 * s {
            let lr = Rect::new(r.cx() - lw / 2, r.y + (r.h - ui.m.text_h()) / 2 - s, lw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(lr, 2 * s, with_alpha(0, 170));
            ui.text_center(lr, label, tcol);
        }
    };
    let x0 = cr.x;
    let x1 = cr.right();
    if let Some(tr) = &c.tin {
        let w = t2x(c.start + tr.dur) - x0;
        let joined = ed.clips.iter().any(|p| p.kind == c.kind && p.track == c.track && p.id != c.id && (p.end() - c.start).abs() < half);
        if joined {
            mark(ui, x0 - w / 2, x0 + w / 2, tr.label(), &tr.kind);
        } else {
            mark(ui, x0, x0 + w, tr.label(), &tr.kind);
        }
    }
    if let Some(tr) = &c.tout {
        let w = x1 - t2x(c.end() - tr.dur);
        mark(ui, x1 - w, x1, tr.label(), &tr.kind);
    }
    // Keyframes: orange (normal) and blue (social) diamonds along the clip's foot.
    {
        let d = (3 * s).max(2);
        let yk = cr.bottom() - d - 2 * s;
        let draw = |ui: &mut Ui, keys: &[super::compose::XfKey], col: u32| {
            for k in keys {
                let t = c.t_at(k.src);
                if t < c.start - 1e-6 || t > c.end() + 1e-6 {
                    continue;
                }
                let xk = t2x(t);
                ui.c.fill_triangle([(xk, yk - d), (xk + d, yk), (xk - d, yk)], col);
                ui.c.fill_triangle([(xk - d, yk), (xk + d, yk), (xk, yk + d)], col);
            }
        };
        draw(ui, &c.keys, ui.th.keyframe);
        draw(ui, &c.social_keys, ui.th.keyframe_social);
    }
    if c.kind == TrackKind::Video && (!c.vfx.is_empty() || !c.xf.is_identity() || !c.keys.is_empty() || !c.social_keys.is_empty()) {
        let tag = "fx";
        let tw = ui.measure(tag) + 8 * s;
        if cr.w > tw + 10 * s {
            let tr = Rect::new(x1 - tw - 3 * s, cr.y + 2 * s, tw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(tr, 2 * s, rgb(40, 150, 200));
            ui.text_center(tr, tag, ui.th.clip_ink);
            ui.tip(tr, &c.vfx.summary().into_iter().chain(c.xf.summary()).collect::<Vec<_>>().join(", "));
        }
    }
    if c.kind == TrackKind::Audio && !c.afx.is_empty() {
        // Fades as slopes; "fx" in the corner.
        let shade = with_alpha(0, 110);
        let fi = t2x(c.start + c.afx.fade_in) - x0;
        if fi > 1 {
            ui.c.fill_triangle([(x0, cr.y), (x0 + fi, cr.y), (x0, cr.bottom())], shade);
            ui.c.line(x0, cr.bottom(), x0 + fi, cr.y, 1, ui.th.clip_ink);
        }
        let fo = x1 - t2x(c.end() - c.afx.fade_out);
        if fo > 1 {
            ui.c.fill_triangle([(x1 - fo, cr.y), (x1, cr.y), (x1, cr.bottom())], shade);
            ui.c.line(x1 - fo, cr.y, x1, cr.bottom(), 1, ui.th.clip_ink);
        }
        let tag = "fx";
        let tw = ui.measure(tag) + 8 * s;
        if cr.w > tw + 10 * s {
            let tr = Rect::new(x1 - tw - 3 * s, cr.y + 2 * s, tw, ui.m.text_h() + 2 * s);
            ui.c.fill_round_rect(tr, 2 * s, rgb(150, 90, 220));
            ui.text_center(tr, tag, ui.th.clip_ink);
        }
    }
}

/// Colour of an area: by kind when closed (reviewer's cuts always), green when kept.
fn area_col(q: &super::editor::areas::Area) -> u32 {
    use super::editor::areas::MarkKind;
    // Orange: found automatically (quiet times). Blue: a recommendation (open);
    // purple: an area that will be cut (closed). Highlights are yellow (their own strip).
    match (q.kind, q.remove) {
        (MarkKind::Quiet, _) => crate::ui::theme::current().mark_quiet,
        (_, true) => crate::ui::theme::current().mark_should_cut,
        (_, false) => crate::ui::theme::current().mark_suggest,
    }
}

/// Areas bar under the ruler: chrome + staggered Social / Highlight / cut-quiet-review rows.
fn draw_areas_bar(
    ui: &mut Ui,
    ed: &mut Editor,
    lanes: Rect,
    ruler: Rect,
    bar: Rect,
    headers: Rect,
    t2x: &dyn Fn(f64) -> i32,
    x2t: &dyn Fn(i32) -> f64,
    pxps: f64,
    out: &mut Vec<Action>,
) -> bool {
    use super::editor::areas::{stagger_lanes, StaggerKind};
    if bar.h <= 0 {
        ed.area_drag = None;
        return false;
    }
    let th = ui.th;
    let s = ui.s();
    let row_h = 18 * s;
    // Continuous bar chrome (pop-out control already claimed hits earlier).
    ui.c.fill_rect(Rect::new(headers.x, bar.y, lanes.right() - headers.x, bar.h), th.lane_alt);
    ui.c.hline(headers.x, lanes.right(), bar.bottom() - 1, 1, th.border);
    // After chrome fill so Minus / Plus stays visible (hit claimed earlier).
    draw_lane_height(ui, headers, bar, "tl-bar-pop", ed.areas_bar_exp);
    let label_x = headers.x + 22 * s;
    let n = ed.areas.len() + ed.highlights.len() + ed.shots.len();
    ui.text_left(Rect::new(label_x, bar.y, (headers.right() - label_x).max(0), bar.h), &format!("Areas ({n})"), th.text_dim);
    ui.tip(
        Rect::new(label_x, bar.y, (headers.right() - label_x).max(0), bar.h),
        "Areas bar: Socials, Highlights, and cut / quiet / review. Overlapping markers stagger so each stays visible (confirmed quiet + recommended cuts stay linked). Toolbar chips hide kinds or the whole bar. Far-left Bar height shrink / grow keeps thin range lines and track marks when shrunk. Double-click an area banner for the Areas panel.",
    );
    // Track tints / ruler flags always (expanded banners are optional).
    draw_area_track_and_ruler(ui, ed, lanes, ruler, bar, t2x);
    if !ed.areas_bar_exp {
        // Minimized: chrome + Bar height control + thin range lines (no full strips / hits).
        draw_minimized_area_lines(ui, ed, bar, lanes, t2x);
        return false;
    }
    let items = ed.areas_stagger_items();
    if items.is_empty() {
        return false;
    }
    let lane_of = stagger_lanes(&items);
    let y0 = bar.y + 2 * s;
    // Track tints / ruler flags for cut-quiet-review still drawn once via draw_areas.
    let area_indices: Vec<usize> = items
        .iter()
        .filter(|it| matches!(it.kind, StaggerKind::Quiet | StaggerKind::Cut | StaggerKind::Review))
        .map(|it| it.index)
        .collect();
    let mut area_rclick = false;
    if !area_indices.is_empty() {
        // Full stagger height so banners can sit on their assigned lanes.
        let depth = (lane_of.iter().copied().max().unwrap_or(0) + 1) as i32;
        let row = Rect::new(lanes.x, y0, lanes.w, depth * row_h);
        area_rclick = draw_areas(ui, ed, lanes, bar, row, t2x, x2t, pxps, out, &items, &lane_of);
    }
    // Socials / highlights: one band per assigned lane (only that item's id).
    for (it, &lane) in items.iter().zip(&lane_of) {
        let band = Rect::new(lanes.x, y0 + lane as i32 * row_h, lanes.w, row_h);
        match it.kind {
            StaggerKind::Social => {
                if let Some(id) = ed.shots.get(it.index).map(|s| s.id) {
                    shot_strips(ui, ed, band, lanes, t2x, x2t, out, Some(&[id]));
                }
            }
            StaggerKind::Highlight => {
                if let Some(id) = ed.highlights.get(it.index).map(|h| h.id) {
                    highlight_strips(ui, ed, band, lanes, t2x, x2t, out, Some(&[id]));
                }
            }
            StaggerKind::Quiet | StaggerKind::Cut | StaggerKind::Review => {}
        }
    }
    area_rclick
}

/// Cut / quiet / review banners and handles inside the Areas-bar stagger stack.
/// Tracks below still get a tint / hatch and the ruler still shows flags.
/// Double-click a banner body: Areas dock field only (never Captions / Transcript).
fn draw_areas(
    ui: &mut Ui,
    ed: &mut Editor,
    lanes: Rect,
    bar: Rect,
    row: Rect,
    t2x: &dyn Fn(f64) -> i32,
    x2t: &dyn Fn(i32) -> f64,
    pxps: f64,
    out: &mut Vec<Action>,
    stagger: &[super::editor::areas::StaggerItem],
    lane_of: &[usize],
) -> bool {
    use super::editor::areas::{AreaPart, MarkKind, StaggerKind};
    if ed.areas.is_empty() || row.h <= 0 {
        ed.area_drag = None;
        return false;
    }
    let mut rclick = false;
    let s = ui.s();
    let pad = 2 * s;
    let row_h = 18 * s;
    let strip_h = (row_h - 2 * pad).max(12 * s);
    let grab = 4 * s;
    let area_lane = |i: usize| -> i32 {
        stagger
            .iter()
            .zip(lane_of.iter())
            .find(|(it, _)| matches!(it.kind, StaggerKind::Quiet | StaggerKind::Cut | StaggerKind::Review) && it.index == i)
            .map(|(_, &l)| l as i32)
            .unwrap_or(0)
    };
    let strip_box = |i: usize, xa: i32, xb: i32| {
        let top = row.y + area_lane(i) * row_h + pad;
        Rect::new(xa, top, xb - xa, strip_h)
    };
    // Track / ruler marks are drawn once in draw_areas_bar (including when shrunk).
    let tracks = Rect::new(lanes.x, bar.bottom(), lanes.w, (lanes.bottom() - bar.bottom()).max(0));
    // Banners inside the bar: interaction first (the bin wins), then drawing.
    let snap = if ed.snapping && !ui.inp.mods.shift { ed.view.snap_px * s as f64 / pxps } else { 0.0 };
    let mut toggle = None;
    let mut select = None;
    let mut delete = None;
    let mut hot: Option<(usize, AreaPart)> = None;
    let mut bin_hot = None;
    let n = ed.areas.len();
    for i in 0..n {
        let q = ed.areas[i].clone();
        let (sa, sb) = (t2x(q.start), t2x(q.end));
        if sb - sa < 6 * s || sb < lanes.x || sa > lanes.right() {
            continue;
        }
        let strip = strip_box(i, sa.max(lanes.x), sb.min(lanes.right())).intersect(&row);
        // An editor's recommendation: a pencil to write its note.
        if q.kind == MarkKind::Review && strip.w >= 70 * s {
            let pen = Rect::new(strip.right() - grab - 31 * s, strip.y, 14 * s, strip.h) .intersect(&row);
            let b = ui.behave(id_n("area-pen", i), pen);
            ui.tip(pen, "Write a short note on this recommendation");
            if b.hovered {
                ui.st.cursor = Cursor::Hand;
                bin_hot = Some(i);
            }
            if b.clicked {
                let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
                f.set(&q.label);
                f.select_all();
                ed.area_note = Some((i, f));
            }
        }
        if strip.w >= 40 * s {
            let bin = Rect::new(strip.right() - grab - 15 * s, strip.y, 14 * s, strip.h) .intersect(&row);
            let b = ui.behave(id_n("area-bin", i), bin);
            ui.tip(bin, "Delete this area (a deleted quiet area won't come back when you find quiet times again)");
            if b.hovered {
                bin_hot = Some(i);
                ui.st.cursor = Cursor::Hand;
            }
            if b.clicked {
                delete = Some(i);
            }
        }
        // Size handles are always live (Areas bar is separate from clips; can
        // be minimized). Body click still toggles keep/cut; Ctrl+drag moves.
        for (part, r) in [
            (AreaPart::Start, strip_box(i, sa - grab, sa + grab)),
            (AreaPart::End, strip_box(i, sb - grab, sb + grab)),
            (AreaPart::Body, strip_box(i, sa + grab, sb - grab)),
        ] {
            let r = r .intersect(&row);
            if r.w <= 0 {
                continue;
            }
            let wid = id_n(match part {
                AreaPart::Start => "area-a",
                AreaPart::End => "area-b",
                AreaPart::Body => "area-m",
            }, i);
            let b = ui.behave(wid, r);
            if bin_hot != Some(i) {
                ui.tip(r, match part {
                    AreaPart::Body if q.remove => "Closed flag: cut when playing and exporting. Click to keep it; double-click for the Areas field; Alt+click for the Inspector; Ctrl+drag to move; right-click for more.",
                    AreaPart::Body => "Open flag: kept. Click to cut it; double-click for the Areas field; Alt+click for the Inspector; Ctrl+drag to move; right-click for more.",
                    _ => "Drag to change the area's time",
                });
            }
            if (b.hovered || b.held) && bin_hot != Some(i) {
                hot = Some((i, part));
                ui.st.cursor = match part {
                    AreaPart::Body if ui.inp.mods.ctrl => Cursor::Move,
                    AreaPart::Body => Cursor::Hand,
                    _ => Cursor::ResizeH,
                };
            }
            if b.held && ui.inp.pressed[0] && part == AreaPart::Body {
                ed.banner_press = Some(ui.inp.mx);
            }
            if b.held && ui.inp.pressed[0] && (part != AreaPart::Body || ui.inp.mods.ctrl) {
                ed.begin_area_drag(i, part, x2t(ui.inp.mx));
            }
            if b.held && ed.area_drag.as_ref().is_some_and(|d| d.index == i && d.part == part) {
                ed.drag_area_to(x2t(ui.inp.mx), snap);
            }
            let stayed = ed.banner_press.is_none_or(|x0| (ui.inp.mx - x0).abs() <= 4 * s);
            if b.clicked && part == AreaPart::Body && stayed && !ed.area_drag.as_ref().is_some_and(|d| d.moved) {
                if ui.inp.mods.alt {
                    select = Some(i);
                } else {
                    let now = std::time::Instant::now();
                    let dbl = matches!(ed.last_area_click, Some((j, t)) if j == i && now.duration_since(t).as_millis() < 450);
                    ed.last_area_click = Some((i, now));
                    if dbl {
                        // Areas field only — never Captions window / Transcript.
                        out.push(Action::TogglePanel(PanelId::Areas));
                        ed.last_area_click = None;
                    } else {
                        toggle = Some(i);
                    }
                }
            }
            // Right-click the banner: the area's menu (flag, transition, sound...).
            if b.hovered && ui.inp.pressed[1] && !rclick {
                ed.area_menu = Some((ui.inp.mx, ui.inp.my, i));
                rclick = true;
            }
        }
    }
    if !ui.inp.down[0] && ed.area_drag.is_some() {
        ed.end_area_drag();
    }
    if let Some(i) = delete {
        ed.delete_area(i);
        return rclick;
    }
    if let Some(i) = toggle {
        ed.toggle_area(i);
    }
    if let Some(i) = select {
        ed.select_area(i);
    } else if ui.inp.pressed[0] && (bar.contains(ui.inp.mx, ui.inp.my) || tracks.contains(ui.inp.mx, ui.inp.my)) && hot.is_none() && bin_hot.is_none() {
        // A press anywhere else on the timeline lets go of the area.
        ed.area_sel = None;
    }
    let sel_area = ed.selected_area();
    let active = ed.area_drag.as_ref().map(|d| (d.index, d.part));
    ui.c.push_clip(row);
    for (i, q) in ed.areas.iter().enumerate() {
        let (sa, sb) = (t2x(q.start), t2x(q.end));
        if sb - sa < 6 * s || sb < lanes.x || sa > lanes.right() {
            continue;
        }
        let col = area_col(q);
        let strip = strip_box(i, sa.max(lanes.x), sb.min(lanes.right())).intersect(&row);
        // Dark body with the flag's colour as the border: white text stays readable.
        ui.c.fill_round_rect(strip, 3 * s, with_alpha(col, if q.remove { 255 } else { 190 }));
        ui.c.fill_round_rect(strip.shrink(s), 2 * s, with_alpha(0, 150));
        ui.c.stroke_rect(strip, 1, with_alpha(0, 190));
        let what = q.kind.what();
        let who = if q.kind == MarkKind::Review && !q.label.is_empty() { format!(" - {}", q.label) } else { String::new() };
        let label = match (q.remove, q.kind) {
            (true, MarkKind::Review) => format!("cut agreed{who}"),
            (false, MarkKind::Review) => format!("suggested cut{who}"),
            (true, _) => format!("cut {what} {:.1}s", q.end - q.start),
            (false, _) => format!("kept {what}"),
        };
        let pen_room = if q.kind == MarkKind::Review && strip.w >= 70 * s { 16 * s } else { 0 };
        if pen_room > 0 {
            // A pencil: a slanted stroke with a tip.
            let pr = Rect::new(strip.right() - grab - 31 * s, strip.y, 14 * s, strip.h);
            let ink = with_alpha(ui.th.clip_ink, 220);
            ui.c.line(pr.x + 3 * s, pr.bottom() - 4 * s, pr.right() - 4 * s, pr.y + 3 * s, (s + s / 2).max(1), ink);
            ui.c.fill_rect(Rect::new(pr.x + 2 * s, pr.bottom() - 4 * s, 2 * s, 2 * s), ink);
        }
        if strip.w > 50 * s {
            let room = Rect::new(strip.x + 8 * s, strip.y, strip.w - 30 * s - pen_room, strip.h);
            ui.c.push_clip(room .intersect(&row));
            ui.text_center(room, &label, ui.th.clip_ink);
            ui.c.pop_clip();
        }
        if strip.w >= 40 * s {
            let bin = Rect::new(strip.right() - grab - 15 * s, strip.y, 14 * s, strip.h);
            if bin_hot == Some(i) {
                ui.c.fill_round_rect(bin.shrink_xy(0, s), 2 * s, ui.th.mark_area_hot);
            }
            let ink = if bin_hot == Some(i) { ui.th.clip_ink } else { with_alpha(ui.th.clip_ink, 220) };
            draw_trash_can(ui, bin, ink);
        }
        // Its own transition: a lit bow tie on the banner's trailing edge.
        if let Some(t) = &q.tr {
            let bx = Rect::new(sa.max(lanes.x) + 2 * s, strip.y + (strip.h - 13 * s) / 2, 18 * s, 13 * s) .intersect(&row);
            if bx.w > 4 * s {
                let ink = if q.remove { ui.th.mark_highlight } else { with_alpha(ui.th.mark_highlight, 110) };
                ui.c.fill_round_rect(bx, 3 * s, with_alpha(0, 190));
                ui.c.line(bx.x + 3 * s, bx.y + 3 * s, bx.right() - 3 * s, bx.bottom() - 3 * s, 1, ink);
                ui.c.line(bx.x + 3 * s, bx.bottom() - 3 * s, bx.right() - 3 * s, bx.y + 3 * s, 1, ink);
                ui.c.stroke_rect(bx, 1, ink);
                let mut tip = format!("{} ({:.2} s) on this cut", t.label(), t.dur);
                if let Some(snd) = &t.sound {
                    let sr = Rect::new(bx.right() + s, bx.y, 13 * s, 13 * s) .intersect(&row);
                    if sr.w > 0 {
                        ui.icon(sr, Icon::Speaker, ink);
                    }
                    tip.push_str(&format!(", sound {snd} ({:+.0} dB)", t.sound_db));
                }
                tip.push_str(". Right-click the banner to change it.");
                ui.tip(Rect::new(bx.x, bx.y, bx.w + 14 * s, bx.h), &tip);
            }
        }
        if sel_area == Some(i) {
            ui.c.stroke_rect(strip.shrink(-s), 2 * s, ui.th.clip_ink);
        }
        // Size handles always drawn (with times under the bar).
        for (x, part, t) in [(sa, AreaPart::Start, q.start), (sb, AreaPart::End, q.end)] {
            let h = hot == Some((i, part)) || active == Some((i, part));
            let w = if h { 7 * s } else { 5 * s };
            let gr = Rect::new(x - w / 2, strip.y - s, w, strip.h + 2 * s) .intersect(&row);
            ui.c.fill_rect(gr, if h { ui.th.clip_ink } else { col });
            ui.c.stroke_rect(gr, 1, with_alpha(0, 220));
            let tc = short_tc(t, ed.fps);
            let tw = ui.measure(&tc) + 8 * s;
            let tx = if part == AreaPart::Start { x - tw - 3 * s } else { x + 3 * s };
            // Times just under the bar into the tracks (still readable).
            let tr = Rect::new(tx, bar.bottom() + s, tw, ui.m.text_h() + 2 * s);
            if tr.bottom() <= lanes.bottom() {
                ui.c.fill_round_rect(tr, 2 * s, with_alpha(0, 190));
                ui.text_center(tr, &tc, ui.th.clip_ink);
            }
        }
    }
    ui.c.pop_clip();
    // The recommendation note being typed, over its banner (Enter keeps it, Escape leaves it).
    if let Some((i, mut f)) = ed.area_note.take() {
        if let Some(q) = ed.areas.get(i).cloned() {
            let (sa, sb) = (t2x(q.start), t2x(q.end));
            let w = (sb - sa).max(220 * s).min(lanes.w);
            let x = sa.max(lanes.x).min(lanes.right() - w);
            let fr = strip_box(i, x, x + w).intersect(&row);
            let ev = f.ui(ui, fr, "A short note (Enter keeps it)");
            if ev.enter {
                let note: String = f.text.trim().to_string();
                if note != q.label {
                    ed.record_edit("Recommendation note");
                    ed.areas[i].label = note;
                }
            } else if f.focused {
                ed.area_note = Some((i, f));
            }
        }
    }
    rclick
}

/// The Inspector for area `i`: what it is, kept or cut, its time (frame by
/// frame), its note and transition, removing it. Returns the y under it.
fn area_inspector(ui: &mut Ui, ed: &mut Editor, i: usize, r: Rect, kx: i32, kw: i32, mut y: i32) -> i32 {
    use super::editor::areas::MarkKind;
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let q = ed.areas[i].clone();
    let hr = Rect::new(r.x, y, r.w, rh + 2 * s);
    ui.c.fill_rect(hr, th.panel_header);
    ui.c.fill_rect(Rect::new(hr.x, hr.y, 4 * s, hr.h), area_col(&q));
    let what = match q.kind {
        MarkKind::Review => "editor's recommendation".to_string(),
        k => k.what().to_string(),
    };
    ui.text_left(hr.shrink_xy(ui.m.pad + 4 * s, 0), &format!("Area: {what}"), th.text);
    y += hr.h + 4 * s;
    let lw = 90 * s;
    let row = |ui: &mut Ui, y: i32, label: &str| ui.text_left(Rect::new(kx, y, lw, rh), label, th.text_dim);
    // Kept or cut.
    row(ui, y, "On playback");
    let mut cx = kx + lw;
    for (cut, label, tip) in [(false, "Kept", "It plays (an open flag)"), (true, "Cut", "Cut when playing and exporting (a closed flag)")] {
        let w = super::timeline_popups::chip_w(ui, label);
        // (On the next line when the panel is narrow.)
        if cx + w > kx + kw && cx > kx + lw {
            cx = kx + lw;
            y += rh + 4 * s;
        }
        let cr = Rect::new(cx, y, w, rh);
        ui.tip(cr, tip);
        if super::timeline_popups::chip(ui, id_n("insp-area-cut", cut as usize), cr, label, q.remove == cut) && q.remove != cut {
            ed.toggle_area(i);
        }
        cx += w + 4 * s;
    }
    y += rh + 4 * s;
    // Its time: a frame at a time either way (the length follows).
    let frame = 1.0 / ed.fps.max(1.0);
    let mut span = None;
    for (k, label, t) in [(0usize, "Starts", q.start), (1, "Ends", q.end)] {
        row(ui, y, label);
        let bw = 24 * s;
        let minus = Rect::new(kx + lw, y, bw, rh);
        let val = Rect::new(minus.right() + 4 * s, y, (kw - lw - 2 * bw - 8 * s).max(40 * s), rh);
        let plus = Rect::new(val.right() + 4 * s, y, bw, rh);
        ui.c.fill_round_rect(val, 3 * s, th.panel_alt);
        ui.text_center(val, &ed.timecode(t), th.text);
        ui.tip(minus, "A frame earlier");
        ui.tip(plus, "A frame later");
        let d = if ui.button(id_n("insp-area-m", k), minus, "-") {
            -frame
        } else if ui.button(id_n("insp-area-p", k), plus, "+") {
            frame
        } else {
            0.0
        };
        if d != 0.0 {
            span = Some(if k == 0 { (q.start + d, q.end) } else { (q.start, q.end + d) });
        }
        y += rh + 4 * s;
    }
    if let Some((a, b)) = span {
        ed.set_area_span(i, a, b);
    }
    row(ui, y, "Length");
    ui.text_left(Rect::new(kx + lw, y, kw - lw, rh), &format!("{:.2} s", q.end - q.start), th.text);
    y += rh + 4 * s;
    if q.kind == MarkKind::Review {
        row(ui, y, "Note");
        let note = if q.label.is_empty() { "Write a note...".to_string() } else { q.label.clone() };
        if ui.button(id("insp-area-note"), Rect::new(kx + lw, y, kw - lw, rh), &note) {
            let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
            f.set(&q.label);
            f.select_all();
            ed.area_note = Some((i, f));
        }
        y += rh + 4 * s;
    }
    row(ui, y, "Transition");
    let tl = q.tr.as_ref().map(|t| t.label().to_string()).unwrap_or_else(|| "As set for all cuts".into());
    let tb = Rect::new(kx + lw, y, kw - lw, rh);
    ui.tip(tb, "The transition where this area's cut joins (its menu: transition, sound and more)");
    if ui.button(id("insp-area-tr"), tb, &format!("{tl}  v")) {
        ed.area_menu = Some((tb.x, tb.bottom(), i));
    }
    y += rh + 6 * s;
    if ui.button(id("insp-area-rm"), Rect::new(kx, y, 160 * s, rh), "Remove the area") {
        ed.delete_area(i);
        ed.area_sel = None;
    }
    y + rh + 10 * s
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
