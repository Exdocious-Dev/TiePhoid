// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Pictures of the program for the website and the README (tests only, never
//! in a build): the real interface drawn off screen with real media.
//!
//! TIEPHOID_KIT_OUT=<folder> TIEPHOID_KIT_MEDIA=<folder with the CC0 files>
//! [TIEPHOID_KIT_ONLY=<words in the names, comma between>] [TIEPHOID_KIT_THEME=neon_light]
//! cargo test --release content_kit_pictures -- --ignored
//! Point TMP / TEMP at a plain folder first: the settings and offices drawn are there.

use super::editor::{areas::MarkKind, Editor, Tool, TrackKind};
use super::panels::PanelId;
use super::*;
use std::time::{Duration, Instant};

const SIZE: (i32, i32) = (1920, 1080);

/// A short travel edit from six CC0 files already in the library, in this order:
/// clouds, kitesurf, light show, snowy city, trains, music. Trimmed shots with
/// transitions, B-roll picture-in-picture with keyframes, a speed ramp, titles,
/// captions, music with fades and a dip, areas, a highlight, a marker, a chapter.
pub(super) fn showcase_edit(ed: &mut Editor) {
    use crate::app::editor::{areas::MarkKind, TrackKind};
    use crate::app::transitions::Transition;
    let ids: Vec<u64> = ed.media.iter().map(|m| m.id).collect();
    let (clouds, kite, light, snow, trains, music) = (ids[0], ids[1], ids[2], ids[3], ids[4], ids[5]);
    // The B-roll comes in without its sound.
    if let Some(m) = ed.media.iter_mut().find(|m| m.id == trains) {
        for (i, s) in m.info.streams.iter().enumerate() {
            if s.kind == crate::media::StreamKind::Audio {
                m.enabled[i] = false;
            }
        }
    }
    // A piece [inp, inp + dur) of a file at `at`; returns its (video, audio) clip ids.
    let place = |ed: &mut crate::app::editor::Editor, m: u64, at: f64, inp: f64, dur: f64, target: Option<usize>| -> (Option<u64>, Option<u64>) {
        let before: Vec<u64> = ed.clips.iter().map(|c| c.id).collect();
        ed.insert_media(m, at, target);
        let mut out = (None, None);
        for c in ed.clips.iter_mut().filter(|c| !before.contains(&c.id)) {
            c.start = at;
            c.in_point = inp;
            c.dur = dur;
            match c.kind {
                TrackKind::Video => out.0 = Some(c.id),
                TrackKind::Audio => out.1 = Some(c.id),
            }
        }
        out
    };
    let shots = [(clouds, 0.0, 3.0, 6.0, None), (kite, 6.0, 4.0, 9.0, Some("dissolve")), (snow, 15.0, 3.0, 8.0, Some("slide_left")), (light, 23.0, 4.0, 12.0, Some("iris_open")), (clouds, 35.0, 20.0, 7.0, Some("dip_white"))];
    let mut v1 = Vec::new();
    for (m, at, inp, dur, tr) in shots {
        let (v, _) = place(ed, m, at, inp, dur, None);
        if let (Some(v), Some(kind)) = (v, tr) {
            if let Some(c) = ed.clips.iter_mut().find(|c| c.id == v) {
                c.tin = Some(Transition { kind: kind.into(), dur: 1.0, ..Default::default() });
            }
        }
        v1.extend(v);
    }
    let broll = ed.add_track(TrackKind::Video, "B-roll");
    // B-roll in a corner, gliding in.
    if let (Some(b), _) = place(ed, trains, 17.0, 1.0, 6.0, Some(broll)) {
        if let Some(c) = ed.clips.iter_mut().find(|c| c.id == b) {
            let corner = crate::app::compose::Transform { scale: 0.5, x: 0.25, y: -0.21, crop: [0.225, 0.0, 0.225, 0.0], ..Default::default() };
            let off = crate::app::compose::Transform { scale: 0.5, x: 0.75, y: -0.21, crop: [0.225, 0.0, 0.225, 0.0], ..Default::default() };
            let fx = crate::app::videofx::VideoFx::default();
            crate::app::compose::set_key(c, 17.0, &off, &fx, 0.01);
            crate::app::compose::set_key(c, 18.0, &corner, &fx, 0.01);
            crate::app::compose::set_key(c, 22.0, &corner, &fx, 0.01);
            c.xf = corner;
        }
    }
    // Music under it all, fading in and out, lower under the kitesurfing.
    let music_track = ed.tracks_of(TrackKind::Audio).get(1).copied().unwrap_or_else(|| ed.add_track(TrackKind::Audio, "Music"));
    if let (_, Some(a)) = place(ed, music, 0.0, 30.0, 42.0, Some(music_track)) {
        if let Some(c) = ed.clips.iter_mut().find(|c| c.id == a) {
            c.afx.fade_in = 2.0;
            c.afx.fade_out = 3.0;
        }
    }
    ed.tracks[music_track].label = "Music".into();
    ed.add_duck(music_track, 7.0, 14.5, -10.0);
    if let Some(&l) = v1.get(3) {
        ed.add_speed_zone_span(l, 27.0, 31.0);
    }
    let preset = |n: &str| design::builtin_presets().into_iter().find(|d| d.name == n).unwrap_or_else(|| design::builtin_presets()[0].clone());
    ed.program.position = 0.5;
    ed.add_title(worded(preset("Lower third"), &["Weekend trip", "Four stops, one day"]));
    ed.program.position = 36.0;
    ed.add_title(worded(preset("Fade"), &["Until next weekend"]));
    let line = |a: f64, b: f64, t: &str| crate::app::captions::Caption { start: a, end: b, text: t.into(), top: false, color: 0, check: false, confirmed: true, heard: 0, chan: 0, who: String::new() };
    ed.captions = vec![line(6.5, 9.0, "Wind's up on the beach today"), line(9.2, 12.0, "Kites everywhere you look"), line(15.5, 18.5, "Then off to the city in the snow"), line(24.0, 27.0, "And the trees light up at night")];
    ed.add_area(11.0, 12.5, MarkKind::Cut, "", true);
    ed.add_area(32.0, 33.5, MarkKind::Quiet, "", true);
    ed.add_highlight(23.5, 31.0);
    ed.toggle_marker(15.0);
    ed.add_chapter(23.0);
    ed.selected = v1.get(3).copied().into_iter().collect();
    ed.program.position = 20.0;
    ed.view.row_scale = 0.8;
}

/// `d` with its text layers saying `words`.
fn worded(mut d: design::Design, words: &[&str]) -> design::Design {
    for (l, w) in d.layers.iter_mut().zip(words) {
        if let design::Content::Text { text, .. } = &mut l.content {
            *text = w.to_string();
        }
    }
    d
}

const FILES: [&str; 6] = ["Clouds over the canyon.webm", "Kitesurfers.webm", "Light show.webm", "Snowy city.webm", "Miniature trains.webm", "Music.wav"];

struct Kit {
    out: PathBuf,
    media: PathBuf,
    only: Vec<String>,
    light: bool,
}

/// Frames until the pictures, waveforms and posters are in (25 s at most).
fn settle(app: &mut Tiephoid, c: &mut Canvas) {
    let t0 = Instant::now();
    loop {
        app.frame(c);
        let busy = app.editor.video.busy() || app.editor.audio.loading() || app.editor.lib.posters.busy();
        if t0.elapsed().as_secs() > 25 || (t0.elapsed().as_millis() > 1200 && !busy) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    app.frame(c);
}

/// A real press (and release) of mouse button `b`; the pointer stays there.
fn press(app: &mut Tiephoid, c: &mut Canvas, (x, y): (i32, i32), b: usize) {
    for k in 0..4 {
        (app.input.mx, app.input.my, app.input.inside) = (x, y, true);
        app.input.down[b] = k == 1;
        if k == 1 {
            app.input.pressed[b] = true;
            app.input.press_pos = (x, y);
        }
        app.input.released[b] = k == 2;
        app.frame(c);
    }
}

/// Presses the control `name`, wherever it is now.
fn press_control(app: &mut Tiephoid, c: &mut Canvas, name: &str) {
    crate::ui::audit::start();
    app.frame(c);
    let (ws, _) = crate::ui::audit::take();
    match ws.iter().find(|w| w.id == crate::ui::id(name)).map(|w| w.r) {
        Some(r) => press(app, c, (r.x + r.w / 2, r.y + r.h / 2), 0),
        None => eprintln!("no control {name}"),
    }
}

/// Presses the words `s` (the last drawn, so a list on top wins).
fn press_words(app: &mut Tiephoid, c: &mut Canvas, s: &str) -> Option<(i32, i32)> {
    crate::ui::audit::start();
    app.frame(c);
    let (_, ts) = crate::ui::audit::take();
    let r = ts.iter().rev().find(|t| t.s == s).map(|t| t.r)?;
    let at = (r.x + r.w / 2, r.y + r.h / 2);
    press(app, c, at, 0);
    Some(at)
}

/// Listens for the quiet times and marks them (the sound has to be read first).
fn find_quiet(app: &mut Tiephoid) {
    let t0 = Instant::now();
    while let Err(e) = app.editor.start_quiet() {
        if t0.elapsed().as_secs() > 20 {
            eprintln!("{e}");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    while t0.elapsed().as_secs() < 40 {
        if let Some(m) = app.editor.poll_quiet() {
            app.status = m;
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A drag from one point to another, still held.
fn drag(app: &mut Tiephoid, c: &mut Canvas, a: (i32, i32), b: (i32, i32)) {
    (app.input.mx, app.input.my, app.input.inside) = (a.0, a.1, true);
    app.frame(c);
    (app.input.down[0], app.input.pressed[0], app.input.press_pos) = (true, true, a);
    app.frame(c);
    for k in 1..=12 {
        app.input.mx = a.0 + (b.0 - a.0) * k / 12;
        app.input.my = a.1 + (b.1 - a.1) * k / 12;
        app.frame(c);
    }
}

impl Kit {
    /// An empty editor: neutral names everywhere, nothing of this PC's.
    fn blank(&self) -> Tiephoid {
        let mut app = Tiephoid::new(Vec::new());
        crate::ui::theme::set(if self.light { "neon_light" } else { "neon_dark" }); // (new() takes the settings' theme)
        app.home = None;
        app.install_dialog = None;
        (app.auto_scale, app.scale) = (false, 1);
        app.prefs.user_name = "Alex".into();
        app.editor.user_name = "Alex".into();
        app
    }

    /// The editor with `files` in the library (nothing placed yet).
    fn with(&self, files: &[&str]) -> (Tiephoid, Vec<u64>) {
        let mut app = self.blank();
        let ids = files
            .iter()
            .map(|f| {
                let info = crate::media::probe(&self.media.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
                let en = super::editor::default_enabled_with(&info, false);
                app.editor.add_media(info, en)
            })
            .collect();
        let dir = self.media.parent().map(|p| p.join("Projects")).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        app.save_to(&dir.join("Demo project.tieproj"));
        (app, ids)
    }

    /// The travel edit.
    fn trip(&self) -> Tiephoid {
        let (mut app, _) = self.with(&FILES);
        showcase_edit(&mut app.editor);
        app.editor.zoom = 31.0;
        app.save_to(&app.project_path.clone().unwrap_or_default());
        app.status = "Ready".into();
        app
    }

    /// One file on the timeline: source seconds `a` to `b`, selected.
    fn single(&self, file: &str, a: f64, b: f64) -> (Tiephoid, u64) {
        let (mut app, ids) = self.with(&[file]);
        app.editor.insert_media(ids[0], 0.0, None);
        for c in app.editor.clips.iter_mut() {
            (c.start, c.in_point, c.dur) = (0.0, a, b - a);
        }
        let id = app.editor.clips.iter().find(|c| c.kind == TrackKind::Video).or(app.editor.clips.first()).map_or(0, |c| c.id);
        app.editor.selected = vec![id];
        app.editor.zoom = 110.0;
        (app, id)
    }

    /// A shot hurried along, then slowed right down (a speed ramp).
    fn ramp(&self) -> Tiephoid {
        use super::ramp::RampKey;
        let (mut a, id) = self.single("Kitesurfers.webm", 12.0, 26.0);
        let keys = [(13.0, 1.0), (13.8, 3.0), (17.0, 3.0), (17.8, 0.4), (20.5, 0.4), (21.5, 1.0)].map(|(at, speed)| RampKey { at, speed }).to_vec();
        let _ = a.editor.set_ramp(id, keys, "Speed ramp");
        a.editor.selected = a.editor.group_of(id);
        a.editor.program.position = 4.6;
        a.editor.zoom = 88.0;
        a
    }

    /// The kitesurfing shot with one kite tracked (for real) for the whole shot.
    fn tracked(&self, drive: u8) -> (Tiephoid, u64) {
        let (mut app, id) = self.single("Kitesurfers.webm", 12.2, 24.0);
        app.dock.show(PanelId::Tracking);
        let ed = &mut app.editor;
        ed.track_drive = drive;
        (ed.track_zoom, ed.track_zoom_end) = if drive == 4 { (1.4, 2.2) } else { (1.0, 1.0) };
        ed.pick_subject(id, 12.2, KITE, false);
        eprintln!("{}", ed.start_subject(0.0, false));
        let t0 = Instant::now();
        while ed.tracking.is_some() && t0.elapsed().as_secs() < 90 {
            if let Some(m) = ed.poll_track() {
                eprintln!("{m}");
                app.status = m;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (app, id)
    }

    /// The tracked shot exported as a vertical Social (made once): its file.
    fn short(&self) -> PathBuf {
        let f = self.media.parent().unwrap().join("Exports").join("Beach trip Short.mp4");
        if !f.exists() {
            let (mut a, _) = self.tracked(2);
            let _ = a.editor.add_shot(0.0, 11.6);
            let mut c = Canvas::new(SIZE.0, SIZE.1);
            settle(&mut a, &mut c);
            let mut d = ExportDialog::new(&a.editor, &a.prefs);
            d.pick_first_shot(&a.editor);
            d.shot_path(f.clone());
            let mut b = export_dialog::Batch::start([d.shot_job(&a.editor)].into()).unwrap();
            let t0 = Instant::now();
            while t0.elapsed().as_secs() < 180 {
                if let Some(r) = b.poll() {
                    eprintln!("{r:?}");
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        f
    }

    /// Talking over the kitesurfing shot, with music: (program, voice channel, music channel).
    fn voice(&self) -> (Tiephoid, usize, usize) {
        let (mut a, ids) = self.with(&["Kitesurfers.webm", "Narration.wav", "Music.wav"]);
        let ed = &mut a.editor;
        // (The beach without its wind noise.)
        if let Some(m) = ed.media.iter_mut().find(|m| m.id == ids[0]) {
            for (i, s) in m.info.streams.iter().enumerate() {
                if s.kind == crate::media::StreamKind::Audio {
                    m.enabled[i] = false;
                }
            }
        }
        ed.insert_media(ids[0], 0.0, None);
        let n = ed.tracks_of(TrackKind::Audio).first().copied().unwrap_or_else(|| ed.add_track(TrackKind::Audio, "Voice"));
        ed.insert_media(ids[1], 0.0, Some(n));
        let mt = ed.add_track(TrackKind::Audio, "Music");
        ed.insert_media(ids[2], 0.0, Some(mt));
        for c in ed.clips.iter_mut() {
            c.start = 0.0;
            c.dur = c.dur.min(26.0);
        }
        let vt = ed.clips.iter().find(|c| c.media == ids[1]).map_or(n, |c| c.track);
        let mt = ed.clips.iter().find(|c| c.media == ids[2]).map_or(mt, |c| c.track);
        ed.tracks[vt].label = "Voice".into();
        (ed.tracks[vt].voice, ed.tracks[vt].cc) = (true, true);
        ed.tracks[mt].label = "Music".into();
        ed.tracks[mt].volume = 0.35;
        ed.program.position = 9.0;
        ed.zoom = 48.0;
        ed.selected.clear();
        (a, vt, mt)
    }

    fn wanted(&self, name: &str, light: bool) -> bool {
        (light || !self.light) && (self.only.is_empty() || self.only.iter().any(|o| name.contains(o.as_str())))
    }

    /// Draws one picture: `make` the program as wanted, `then` what needs it drawn first.
    fn shot(&self, name: &str, light: bool, make: impl FnOnce() -> Tiephoid, then: impl FnOnce(&mut Tiephoid, &mut Canvas)) {
        if !self.wanted(name, light) {
            return;
        }
        let mut app = make();
        app.on_event(Event::Resize);
        let mut c = Canvas::new(SIZE.0, SIZE.1);
        settle(&mut app, &mut c);
        then(&mut app, &mut c);
        settle(&mut app, &mut c);
        // Every word on it, beside it: for checking nothing personal shows.
        crate::ui::audit::start();
        app.frame(&mut c);
        let (_, texts) = crate::ui::audit::take();
        let words: String = texts.iter().map(|t| t.s.clone() + "\n").collect();
        let px: Vec<u32> = c.pixels().iter().map(|p| p | 0xFF00_0000).collect();
        let name = if self.light { format!("{name}-light") } else { name.to_string() };
        std::fs::write(self.out.join(format!("{name}.png")), crate::media::png_enc::encode_rgba(&px, SIZE.0 as usize, SIZE.1 as usize)).unwrap();
        std::fs::write(self.out.join(format!("{name}.txt")), words).unwrap();
        eprintln!("{name}");
    }
}

fn app_media(a: &mut Tiephoid, info: crate::media::MediaInfo) -> u64 {
    let en = super::editor::default_enabled_with(&info, false);
    a.editor.add_media(info, en)
}

/// The kite followed in the tracking pictures: its box at 12.2 s of the file.
const KITE: (f32, f32, f32, f32) = (0.247, 0.145, 0.07, 0.17);

/// Two offices with numbered episodes; the first episode's project file.
fn offices() -> (office::Office, PathBuf) {
    if let Some(r) = office::root() {
        let _ = std::fs::remove_dir_all(r); // (the tests' own folder)
    }
    let mut first = PathBuf::new();
    let mut open = office::Office::default();
    for (name, eps) in [("Model Railway Club", &["The harbour loop", "Night running"][..]), ("Weekend Trips", &["Beach trip", "City in the snow", "Lights at night", "Up the canyon"][..])] {
        let mut o = office::Office { name: name.into(), seasons: true, ..Default::default() };
        let _ = office::save(&o);
        for (i, t) in eps.iter().enumerate() {
            let ep = office::EpisodeInfo { office: name.into(), season: 1, episode: i as u32 + 1, title: t.to_string() };
            let p = match office::make_episode(&mut o, &ep) {
                Ok(p) => p,
                Err(_) => office::entries(&o).into_iter().map(|e| e.path).find(|p| p.to_string_lossy().contains(t)).unwrap_or_default(),
            };
            if std::fs::metadata(&p).map_or(true, |m| m.len() == 0) {
                let _ = std::fs::write(&p, "tiephoid-project\tversion=1\n");
            }
            if name == "Weekend Trips" && i == 0 {
                first = p;
            }
        }
        let _ = office::save(&o);
        open = o;
    }
    (open, first)
}

#[test]
#[ignore]
fn content_kit_pictures() {
    let (Ok(out), Ok(media)) = (std::env::var("TIEPHOID_KIT_OUT"), std::env::var("TIEPHOID_KIT_MEDIA")) else { return };
    let only = std::env::var("TIEPHOID_KIT_ONLY").map(|v| v.split(',').map(|s| s.to_string()).collect()).unwrap_or_default();
    let theme = std::env::var("TIEPHOID_KIT_THEME").unwrap_or_else(|_| "neon_dark".into());
    let k = Kit { out: out.into(), media: media.into(), only, light: theme == "neon_light" };
    std::fs::create_dir_all(&k.out).unwrap();
    let none = |_: &mut Tiephoid, _: &mut Canvas| {};
    let video_at = |a: &Tiephoid, t: f64| a.editor.clips.iter().find(|c| c.kind == TrackKind::Video && c.start == t).map_or(0, |c| c.id);

    // ---- projects and offices
    let home = |what: &str| {
        let (o, p) = offices();
        let mut app = k.trip();
        let mine = app.project_path.clone().unwrap_or_default();
        app.prefs.recent = vec![mine.clone(), p.clone()];
        for n in ["Birthday montage.tieproj", "Workshop tour.tieproj"] {
            let f = mine.with_file_name(n);
            let _ = std::fs::copy(&mine, &f);
            app.prefs.recent.push(f);
        }
        app.prefs.recent.extend(office::entries(&o).into_iter().map(|e| e.path).filter(|q| *q != p).take(2));
        let mut h = home::Home::default();
        h.refresh();
        h.show_office(&o.name);
        match what {
            "episode" => h.new_episode(&o),
            "settings" => h.office_settings(&o),
            _ => {}
        }
        app.home = Some(h);
        app
    };
    k.shot("tiephoid-home-screen-offices-and-recent-projects", true, || home(""), none);
    k.shot("tiephoid-new-episode-in-an-office", false, || home("episode"), none);
    k.shot("tiephoid-office-settings", false, || home("settings"), none);

    // ---- the editor
    k.shot("tiephoid-main-editor-timeline", true, || k.trip(), none);
    let tools = || {
        let mut a = k.trip();
        a.dock.show(PanelId::Tools);
        a
    };
    k.shot("tiephoid-tools-panel", false, tools, none);
    let show_menu = || {
        let mut a = k.trip();
        a.editor.show_pinned = true;
        a
    };
    k.shot("tiephoid-timeline-show-menu", false, show_menu, none);
    for (name, file, light) in [
        ("Colour", "colour", true),
        ("Subtitles", "subtitles", false),
        ("Tracking", "tracking", false),
        ("Social clipping", "social-clipping", false),
        ("Assembly", "assembly", false),
        ("Audio mix", "audio-mix", false),
        ("Review & captions", "review-and-captions", false),
    ] {
        let make = || {
            let mut a = if file == "tracking" { k.tracked(2).0 } else { k.trip() };
            a.apply(Action::UseWorkstation(name.into()));
            if file == "social-clipping" {
                let _ = a.editor.add_shot(23.5, 31.0);
            }
            if file == "tracking" {
                a.editor.program.position = 4.0;
            }
            if file == "colour" {
                a.editor.program.position = 10.0;
                a.editor.selected = vec![video_at(&a, 6.0)];
            }
            a
        };
        k.shot(&format!("tiephoid-workspace-{file}"), light, make, none);
    }
    k.shot("tiephoid-workspace-menu", false, || k.trip(), |a, _| a.menu.open = Some(4));
    k.shot("tiephoid-clip-right-click-menu", false, || k.trip(), |a, _| {
        let id = a.editor.selected[0];
        a.editor.clip_menu = Some((1000, 560, id, 26.0));
    });

    // ---- editing
    let with_tool = |t: Tool| {
        let mut a = k.trip();
        a.editor.tool = t;
        a
    };
    k.shot("tiephoid-ripple-trim-on-timeline", false, || {
        let mut a = with_tool(Tool::Ripple);
        a.editor.clips.iter_mut().for_each(|c| c.tin = None); // (cuts easy to see)
        a
    }, |a, c| drag(a, c, (594, 866), (540, 866)));
    k.shot("tiephoid-razor-split-clip", false, || with_tool(Tool::Razor), |a, c| {
        press(a, c, (430, 862), 0);
        a.editor.tool = Tool::Razor;
        a.input.mx = 720;
        a.frame(c);
    });
    k.shot("tiephoid-speed-ramp-on-timeline", true, || k.ramp(), none);
    let keys = || {
        let mut a = k.trip();
        a.editor.selected = vec![video_at(&a, 17.0)];
        a.editor.program.position = 18.0;
        a.editor.zoom = 70.0;
        a.editor.scroll = 10.0;
        a
    };
    k.shot("tiephoid-keyframes-moving-a-picture", false, keys, none);
    let compound = || {
        let mut a = k.trip();
        let ids = [video_at(&a, 15.0), video_at(&a, 17.0)];
        a.status = a.editor.make_compound(&ids);
        a
    };
    k.shot("tiephoid-compound-clip", false, compound, none);
    let multicam = || {
        let (mut a, ids) = k.with(&["Kitesurfers.webm", "Clouds over the canyon.webm", "Music.wav"]);
        let ed = &mut a.editor;
        ed.insert_media(ids[0], 0.0, None);
        let v2 = ed.add_track(TrackKind::Video, "Camera 2");
        ed.insert_media(ids[1], 0.0, Some(v2));
        for c in ed.clips.iter_mut() {
            (c.start, c.dur) = (0.0, 24.0);
        }
        let v: Vec<u64> = ed.clips.iter().filter(|c| c.kind == TrackKind::Video).map(|c| c.id).collect();
        a.status = ed.make_multicam(&v);
        for (n, t) in [(1, 5.0), (0, 9.5), (1, 15.0)] {
            ed.multicam_cut(n, t);
        }
        ed.program.position = 11.0;
        ed.multicam_view = true;
        ed.zoom = 50.0;
        a
    };
    k.shot("tiephoid-multicam-angles", false, multicam, none);

    // ---- picture
    let crop = || {
        let mut a = with_tool(Tool::Crop);
        a.editor.selected = vec![video_at(&a, 17.0)];
        a
    };
    k.shot("tiephoid-crop-and-position-on-preview", false, crop, none);
    let mask = || {
        let (mut a, id) = k.single("Miniature trains.webm", 0.0, 9.0);
        if let Some(c) = a.editor.clips.iter_mut().find(|c| c.id == id) {
            c.xf.mask = Some(compose::Mask { cx: 0.46, cy: 0.42, w: 0.36, h: 0.62, feather: 0.12, ..compose::Mask::new(true) });
        }
        a.editor.program.position = 2.0;
        a.dock.show(PanelId::Inspector);
        a
    };
    k.shot("tiephoid-mask-on-preview", false, mask, none);
    let sky = || {
        // The blue sky keyed out of the top shot, the canyon's clouds under it.
        let (mut a, ids) = k.with(&["Clouds over the canyon.webm", "Kitesurfers.webm"]);
        let ed = &mut a.editor;
        ed.insert_media(ids[0], 0.0, None);
        let v2 = ed.add_track(TrackKind::Video, "Beach");
        ed.insert_media(ids[1], 0.0, Some(v2));
        for c in ed.clips.iter_mut() {
            (c.start, c.in_point, c.dur) = (0.0, 12.0, 12.0);
        }
        let top = ed.clips.iter().position(|c| c.media == ids[1] && c.kind == TrackKind::Video).unwrap();
        ed.clips[top].xf.key = Some(compose::ChromaKey { tol: 0.03, soft: 0.06, spill: 0.3, ..compose::ChromaKey::toward(0.22, -0.08) });
        ed.selected = vec![ed.clips[top].id];
        ed.program.position = 6.0;
        ed.zoom = 100.0;
        a.dock.show(PanelId::Inspector);
        a
    };
    k.shot("tiephoid-chroma-key-new-sky", false, sky, none);

    // ---- tracking
    let choose = || {
        let (mut a, id) = k.single("Kitesurfers.webm", 12.2, 24.0);
        a.apply(Action::UseWorkstation("Tracking".into()));
        a.editor.track_drive = 2;
        a.editor.pick_subject(id, 12.2, KITE, false);
        a
    };
    k.shot("tiephoid-subject-tracking-choose-a-subject", false, choose, none);
    let follow = |drive: u8, at: f64| {
        let (mut a, _) = k.tracked(drive);
        a.apply(Action::UseWorkstation("Tracking".into()));
        a.editor.program.position = at;
        a
    };
    k.shot("tiephoid-subject-tracking-path", true, || follow(2, 6.0), none);
    k.shot("tiephoid-subject-tracking-zoom", false, || follow(4, 8.0), none);
    let vertical = || {
        // The exported vertical video, opened again in a vertical project.
        let f = k.short();
        let mut a = k.blank();
        let info = crate::media::probe(&f).unwrap();
        let m = app_media(&mut a, info);
        (a.editor.width, a.editor.height) = (1080, 1920);
        a.editor.insert_media(m, 0.0, None);
        a.save_to(&k.media.parent().unwrap().join("Projects").join("Beach trip Short.tieproj"));
        a.editor.program.position = 5.0;
        a.editor.zoom = 110.0;
        a
    };
    k.shot("tiephoid-vertical-reframe-subject-tracking", true, vertical, none);

    // ---- colour
    let graded = || {
        let mut a = k.trip();
        a.apply(Action::UseWorkstation("Colour".into()));
        a.dock.show(PanelId::Effects);
        a.editor.fx_tab = 1;
        a.editor.program.position = 10.0;
        let id = video_at(&a, 6.0);
        if let Some(c) = a.editor.clips.iter_mut().find(|c| c.id == id) {
            c.vfx.wheels = [0.30, -0.22, 0.0, 0.0, -0.24, 0.30];
            c.vfx.contrast = 1.18;
            c.vfx.vibrance = 0.35;
            c.vfx.curve = [0.0, 0.2, 0.5, 0.82, 1.0];
        }
        a.editor.selected = vec![id];
        a
    };
    k.shot("tiephoid-colour-wheels-graded", true, graded, |a, _| a.editor.colour_scroll = 400);
    let before = || {
        let mut a = graded();
        a.editor.grade_bypass = true;
        a
    };
    k.shot("tiephoid-colour-before-the-grade", false, before, none);
    for (v, n) in [(1, "waveform"), (2, "vectorscope"), (3, "histogram")] {
        let scope = || {
            let mut a = graded();
            a.editor.colour_view = v;
            a
        };
        k.shot(&format!("tiephoid-colour-scope-{n}"), false, scope, none);
    }
    let lut = || {
        let mut a = graded();
        // (A small warm look made here: a .cube file is plain text.)
        let f = k.media.join("Warm evening.cube");
        let n = 9;
        let v = |x: i32| x as f32 / (n - 1) as f32;
        let mut t = format!("TITLE \"Warm evening\"\nLUT_3D_SIZE {n}\n");
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    t += &format!("{:.4} {:.4} {:.4}\n", v(r).powf(0.86), v(g).powf(0.98), v(b).powf(1.2) * 0.94);
                }
            }
        }
        std::fs::write(&f, t).unwrap();
        let id = a.editor.selected[0];
        if let Some(c) = a.editor.clips.iter_mut().find(|c| c.id == id) {
            c.vfx.lut = f.to_string_lossy().into_owned();
            c.vfx.lut_mix = 0.8;
        }
        a
    };
    k.shot("tiephoid-colour-curve-and-lut", false, lut, |a, _| a.editor.colour_scroll = 10_000);

    // ---- effects and transitions
    let front = |p: PanelId, pos: f64| {
        let mut a = k.trip();
        a.dock.show(p);
        a.editor.program.position = pos;
        a
    };
    k.shot("tiephoid-effects-list", false, || front(PanelId::Effects, 20.0), none);
    k.shot("tiephoid-transitions-list", false, || front(PanelId::Transitions, 15.2), none);
    let auto = || {
        let mut a = front(PanelId::Transitions, 23.4);
        a.editor.auto_tr_open = true;
        a.editor.smooth.enabled = true;
        a
    };
    k.shot("tiephoid-auto-transitions", false, auto, none);

    // ---- sound
    let zone = || {
        let mut a = with_tool(Tool::Duck);
        a.editor.view.row_scale = 1.3;
        a.editor.vscroll[1] = 10_000;
        a.editor.program.position = 10.0;
        a.editor.zoom = 60.0;
        a
    };
    k.shot("tiephoid-volume-zone-on-music", false, zone, none);
    let clean = || {
        let (mut a, v, _) = k.voice();
        let t = &mut a.editor.tracks[v];
        t.cfx.highpass = Some(80.0);
        t.cfx.denoise = Some(0.5);
        t.cfx.comp = Some((-18.0, 3.0));
        a.editor.chan_fx = Some((v, 700, 420));
        a
    };
    k.shot("tiephoid-voice-clean-up-channel-effects", false, clean, none);
    let mixer = || {
        let (mut a, _, m) = k.voice();
        a.apply(Action::UseWorkstation("Audio mix".into()));
        a.editor.add_duck(m, 5.0, 12.0, -12.0);
        a
    };
    k.shot("tiephoid-mixer-and-levels", false, mixer, none);

    // ---- titles
    k.shot("tiephoid-title-presets", false, || front(PanelId::Titles, 2.0), none);
    let title = || {
        let mut a = k.trip();
        a.editor.titles.clear();
        let d = worded(design::builtin_presets().into_iter().find(|d| d.name == "Lower third").unwrap(), &["Beach trip", "Episode 1"]);
        a.editor.program.position = 6.8;
        a.editor.add_title(d);
        a.editor.program.position = 8.6;
        a.editor.cap_show = false;
        a
    };
    k.shot("tiephoid-title-on-preview", false, title, none);
    let designer = || {
        let mut a = k.trip();
        a.designer = Some(designer::Designer::new(None, design::name_card()).at_start().shot_select(1));
        a
    };
    k.shot("tiephoid-title-designer", true, designer, none);

    // ---- captions
    let captions = |style: bool| {
        let mut a = front(PanelId::Transcript, 10.0);
        a.editor.cap_show = true;
        if style {
            a.editor.transcript.tab = 1;
            a.editor.cap_style = captions::style_presets()[5].1.clone();
        }
        a
    };
    k.shot("tiephoid-captions-on-preview", true, || captions(false), none);
    k.shot("tiephoid-caption-styles", false, || captions(true), none);
    let model = || {
        let mut a = k.trip();
        a.ask_for_voice_model();
        a
    };
    k.shot("tiephoid-voice-model-needed", false, model, none);

    // ---- review and finish
    let quiet = || {
        let (mut a, _, _) = k.voice();
        a.apply(Action::UseWorkstation("Review & captions".into()));
        a.dock.show(PanelId::Areas);
        a.editor.areas_tab = 1;
        a
    };
    k.shot("tiephoid-quiet-times-found", true, quiet, |a, _| find_quiet(a));
    let quiet_win = || {
        let mut a = quiet();
        a.quiet_win = Some(quiet::QuietWindow::new());
        a
    };
    k.shot("tiephoid-quiet-times-window", false, quiet_win, |a, _| find_quiet(a));
    let areas = || {
        let mut a = front(PanelId::Areas, 18.0);
        let ed = &mut a.editor;
        ed.add_area(1.5, 3.0, MarkKind::Cut, "", true);
        ed.add_area(17.5, 19.0, MarkKind::Review, "Hold this shot a little longer?", false);
        ed.add_area(37.0, 39.0, MarkKind::Cut, "Too long", false);
        a
    };
    k.shot("tiephoid-cut-areas-and-notes", false, areas, none);
    let finish = || {
        let mut a = areas();
        a.finish_dlg = Some([true, true]);
        a
    };
    k.shot("tiephoid-finish-dialog", false, finish, none);
    let chapters = || {
        let mut a = front(PanelId::Areas, 17.0);
        let ed = &mut a.editor;
        ed.markers.clear();
        for (t, n) in [(0.0, "Up the canyon"), (6.0, "Beach trip"), (15.0, "City in the snow"), (23.0, "Lights at night")] {
            ed.push_marker(t, n, super::editor::MarkerKind::Chapter);
        }
        ed.push_marker(30.0, "Music lifts here", super::editor::MarkerKind::Editor);
        a
    };
    k.shot("tiephoid-youtube-chapters-and-markers", false, chapters, |a, _| {
        let i = a.editor.markers.iter().position(|m| (m.t - 15.0).abs() < 0.1).unwrap_or(0);
        a.editor.name_marker(i, 600, 760);
    });

    // ---- export
    let export = |preset: usize| {
        let mut a = k.trip();
        let mut d = ExportDialog::new(&a.editor, &a.prefs);
        d.shot_path(k.media.parent().unwrap().join("Exports").join("Beach trip [S1E001] [Weekend Trips].mp4"));
        d.shot_preset(preset);
        a.export_dialog = Some(d);
        a
    };
    k.shot("tiephoid-export-dialog-youtube-preset", true, || export(0), none);
    k.shot("tiephoid-export-presets-list", false, || export(0), |a, c| press_control(a, c, "exp-preset"));
    k.shot("tiephoid-export-shorts-reels-tiktok-preset", false, || export(2), none);
    k.shot("tiephoid-export-queue", false, || export(0), |a, _| {
        if let Some(d) = a.export_dialog.as_mut() {
            d.shot_queue(&a.editor);
        }
    });
    let tracks = || {
        let mut a = k.trip();
        let mut d = ExportDialog::new(&a.editor, &a.prefs);
        d.shot_sound(&mut a.editor, false);
        a.export_dialog = Some(d);
        a
    };
    k.shot("tiephoid-export-several-sound-tracks", false, tracks, none);
    let safe = || {
        let mut a = vertical();
        a.editor.safe_zone = true;
        a.editor.add_caption(4.0, "Wind's up on the beach today");
        a.editor.cap_show = true;
        a
    };
    k.shot("tiephoid-vertical-safe-zone-guide", false, safe, none);

    // ---- working together
    let team = || {
        let (_, p) = offices();
        let mut a = k.trip();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        a.save_to(&p);
        a.status = "Ready".into();
        let _ = team::here(&p, "Sam", now - 1500, "Intro to 0:15");
        let _ = team::take(&p, "Sam", "Intro to 0:15");
        let _ = team::here(&p, "Jo", now - 600, "Sound mix");
        let _ = team::take(&p, "Jo", "Sound mix");
        if team::notes(&p).is_empty() {
            let _ = team::add_note(&p, "Sam", "Colour still to do after the intro");
            let _ = team::add_note_at(&p, "Jo", "Music a little lower here", Some(24.0));
            let _ = team::add_note(&p, "Sam", "Title says Beach trip, not Beach day");
            let id = |t: &str| team::notes(&p).into_iter().find(|n| n.text.starts_with(t)).map(|n| n.id()).unwrap_or_default();
            let _ = team::add_reply(&p, "Alex", &id("Music"), "Down 3 dB, have a listen");
            let _ = team::set_done(&p, "Alex", &id("Title"), true);
        }
        a.project_path = Some(p.clone());
        a.team.here_for = Some(p.clone());
        a.team.since = now - 120;
        a.team.others = team::others(&p, "Alex");
        a.team_dialog = Some(team_dialog::TeamDialog::default());
        a
    };
    k.shot("tiephoid-team-notes-and-work-orders", false, team, none);

    // ---- preferences, help, about
    let prefs = |keyboard: bool| {
        let mut a = k.trip();
        let mut d = PrefsDialog::new(&a.prefs);
        if keyboard {
            d.show_keyboard();
        } else {
            d.set_page(0);
        }
        a.prefs_dialog = Some(d);
        a
    };
    k.shot("tiephoid-preferences-keyboard-shortcuts", true, || prefs(true), none);
    k.shot("tiephoid-preferences-general", false, || prefs(false), none);
    let how_to = || {
        let mut a = auto();
        a.ui.help = Some("Auto transitions".into());
        a
    };
    k.shot("tiephoid-how-to-popup", false, how_to, none);
    let about = || {
        let mut a = k.trip();
        a.modal = Some(Modal::About);
        a
    };
    k.shot("tiephoid-about-with-support-and-licence", true, about, none);
    let first = || {
        let mut a = k.blank();
        a.install_dialog = Some(install_dialog::InstallDialog::welcome().on_new_pc());
        a
    };
    k.shot("tiephoid-first-start-run-portable-or-install", false, first, none);
}

/// An arrow pointer at (x, y) in an RGB picture (the system draws the real one).
fn pointer(px: &mut [u8], x: i32, y: i32) {
    for r in 0..22i32 {
        for q in 0..=(r * 2 / 3).min(14) {
            let edge = q == 0 || q == (r * 2 / 3).min(14) || r == 21;
            let (a, b) = (x + q, y + r);
            if r > 15 && q > 5 || a < 0 || b < 0 || a >= SIZE.0 || b >= SIZE.1 {
                continue;
            }
            let i = ((b * SIZE.0 + a) * 3) as usize;
            px[i..i + 3].fill(if edge { 0 } else { 255 });
        }
    }
}

impl Kit {
    /// A short film of the interface: `step` sets it up for each moment (30 a second); ffmpeg writes the file.
    fn clip(&self, name: &str, secs: f64, mut app: Tiephoid, mut step: impl FnMut(&mut Tiephoid, &mut Canvas, f64)) {
        use std::io::Write;
        let mut c = Canvas::new(SIZE.0, SIZE.1);
        app.on_event(Event::Resize);
        settle(&mut app, &mut c);
        let size = format!("{}x{}", SIZE.0, SIZE.1);
        let out = self.out.join(format!("{name}.mkv"));
        let mut ff = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", &size, "-r", "30", "-i", "-", "-c:v", "libx264", "-preset", "veryfast", "-qp", "10"])
            .arg(&out)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = ff.stdin.take().unwrap();
        for f in 0..(secs * 30.0) as usize {
            let t = f as f64 / 30.0;
            step(&mut app, &mut c, t);
            let t0 = Instant::now();
            loop {
                app.frame(&mut c);
                if !app.editor.video.busy() {
                    break;
                }
                if t0.elapsed().as_millis() > 600 {
                    eprintln!("waited at {t:.2} (playhead {:.3})", app.editor.program.position);
                    break;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            let mut raw: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            if app.input.inside {
                pointer(&mut raw, app.input.mx, app.input.my);
            }
            pipe.write_all(&raw).unwrap();
        }
        drop(pipe);
        assert!(ff.wait().unwrap().success());
        eprintln!("{name}");
    }
}

/// Moves the pointer towards `to`, there at time `end` (started at `start`).
fn glide(app: &mut Tiephoid, from: (i32, i32), to: (i32, i32), t: f64, (start, end): (f64, f64)) {
    let e = ((t - start) / (end - start)).clamp(0.0, 1.0);
    let e = e * e * (3.0 - 2.0 * e);
    app.input.mx = from.0 + ((to.0 - from.0) as f64 * e) as i32;
    app.input.my = from.1 + ((to.1 - from.1) as f64 * e) as i32;
    app.input.inside = true;
}

/// Short films of the interface, like content_kit_pictures (needs ffmpeg to write them).
#[test]
#[ignore]
fn content_kit_clips() {
    let (Ok(out), Ok(media)) = (std::env::var("TIEPHOID_KIT_OUT"), std::env::var("TIEPHOID_KIT_MEDIA")) else { return };
    let only = std::env::var("TIEPHOID_KIT_ONLY").map(|v| v.split(',').map(|s| s.to_string()).collect()).unwrap_or_default();
    let k = Kit { out: out.into(), media: media.into(), only, light: false };
    if k.wanted("tiephoid-clip-speed-ramp", false) {
        k.clip("tiephoid-clip-speed-ramp", 12.0, k.ramp(), |a, _, t| a.editor.program.position = t + 0.5);
    }
    if k.wanted("tiephoid-clip-subject-tracking", false) {
        let (mut a, id) = k.single("Kitesurfers.webm", 12.2, 24.0);
        a.apply(Action::UseWorkstation("Tracking".into()));
        a.editor.track_drive = 2;
        a.editor.pick_subject(id, 12.2, KITE, false);
        let mut started = false;
        let mut done: Option<f64> = None;
        k.clip("tiephoid-clip-subject-tracking", 16.0, a, |a, _, t| {
            if t >= 1.2 && !started {
                started = true;
                a.status = a.editor.start_subject(0.0, false);
            }
            if started && a.editor.tracking.is_none() && done.is_none() {
                done = Some(t);
            }
            if let Some(d) = done {
                a.editor.program.position = (t - d - 0.4).clamp(0.0, 11.0);
            }
        });
    }
    if k.wanted("tiephoid-clip-quiet-times-cut", false) {
        let (mut a, _, _) = k.voice();
        a.apply(Action::UseWorkstation("Review & captions".into()));
        a.dock.show(PanelId::Areas);
        a.editor.areas_tab = 1;
        a.editor.program.position = 0.0;
        let (mut at, mut pos, mut pressed) = ((1500, 590), 0.0f64, false);
        k.clip("tiephoid-clip-quiet-times-cut", 14.0, a, |a, c, t| {
            if t < 1.5 {
                glide(a, (1200, 800), at, t, (0.0, 1.3));
            } else if !pressed {
                pressed = true;
                if let Some(p) = press_words(a, c, "Find quiet times") {
                    at = p;
                }
            } else if t > 3.0 {
                // Playing: closed areas are left out.
                pos += 1.0 / 30.0;
                if let Some(q) = a.editor.areas.iter().find(|q| q.remove && pos >= q.start && pos < q.end) {
                    pos = q.end;
                }
                a.editor.program.position = pos;
            }
        });
    }
    if k.wanted("tiephoid-clip-captions-karaoke", false) {
        let mut a = k.trip();
        a.dock.show(PanelId::Transcript);
        a.editor.transcript.tab = 1;
        a.editor.cap_show = true;
        a.editor.cap_style = captions::style_presets()[5].1.clone();
        a.editor.cap_style.size *= 2.0;
        let mut pos = 6.3;
        k.clip("tiephoid-clip-captions-karaoke", 11.0, a, |a, _, _| {
            pos += 1.0 / 30.0;
            if let Some(q) = a.editor.areas.iter().find(|q| q.remove && pos >= q.start && pos < q.end) {
                pos = q.end;
            }
            a.editor.program.position = pos;
        });
    }
    if k.wanted("tiephoid-clip-export-shorts-preset", false) {
        let mut a = k.trip();
        let mut d = ExportDialog::new(&a.editor, &a.prefs);
        d.shot_path(k.media.parent().unwrap().join("Exports").join("Beach trip [S1E001] [Weekend Trips].mp4"));
        d.shot_preset(0);
        a.export_dialog = Some(d);
        let mut stage = 0;
        let mut at = (1100, 700);
        k.clip("tiephoid-clip-export-shorts-preset", 8.0, a, |a, c, t| {
            let steps: [(f64, &str); 3] = [(1.5, "YouTube 1080p"), (3.2, "Shorts / Reels / TikTok"), (6.0, "Add to queue")];
            if let Some((when, words)) = steps.get(stage) {
                crate::ui::audit::start();
                a.frame(c);
                let (_, ts) = crate::ui::audit::take();
                let to = ts.iter().rev().find(|x| x.s == *words).map_or(at, |x| (x.r.x + x.r.w / 2, x.r.y + x.r.h / 2));
                glide(a, at, to, t, (when - 1.0, when - 0.2));
                if t >= *when {
                    press(a, c, to, 0);
                    at = to;
                    stage += 1;
                }
            }
        });
    }
}
