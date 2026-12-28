// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! UI states the usability test draws, and a test that clicks everything in them.

use super::*;

type Setup = Box<dyn Fn(&mut Tiephoid)>;

/// Every state of the window the UI tests look at.
pub(super) const STATES: &[&str] = &["editor", "panels", "colour-tab", "audio-effects", "chroma-key", "keyframes", "hl-menu", "proxy", "floater", "sound-region", "fx-menu", "areas-quiet", "picker-128", "inspector-linked", "zone-menu", "area-note", "home", "quiet", "captions", "export", "export-queue", "export-social", "prefs", "designer", "cuts-dropdown", "clip-menu", "track-menu", "browser", "area-inspector", "marker-menu", "marker-naming", "browser-picture", "caption-style", "first-start", "install", "install-licence", "install-browse", "install-existing", "install-others", "install-others-existing", "library-view", "library-prompt", "team", "save-conflict", "tracking", "shots", "finish", "about", "updates", "voice-model", "help", "recent-list", "workspace-name"];

/// Closes whatever an earlier state opened.
pub(super) fn clear(app: &mut Tiephoid) {
    app.home = None;
    app.quiet_win = None;
    app.cc_win = None;
    app.export_dialog = None;
    app.export_bg = None;
    app.prefs_dialog = None;
    app.designer = None;
    app.browser = None;
    app.editor.cuts_dd = None;
    app.editor.clip_menu = None;
    app.editor.track_menu = None;
    app.editor.pending_add = None;
    app.team_dialog = None;
    app.lib_prompt = None;
    app.ask = None;
    app.finish_dlg = None;
    app.modal = None;
    app.ui.help = None;
    app.list_window = None;
    app.ws_prompt = None;
}

/// The ways to set up one of `STATES`.
pub(super) fn variants(state: &str) -> Vec<Setup> {
    let mut variants: Vec<Setup> = Vec::new();
    match state {
        "panels" => {
            for p in crate::app::panels::PanelId::ALL {
                variants.push(Box::new(move |app: &mut Tiephoid| app.dock.show(p)));
            }
        }
        "floater" | "sound-region" | "fx-menu" => {
            let which = state.to_string();
            variants.push(Box::new(move |app: &mut Tiephoid| {
                use crate::app::editor::TrackKind;
                let v = app.editor.clips.iter().find(|c| c.kind == TrackKind::Video).map(|c| c.id).unwrap_or(0);
                let _ = app.editor.place_region("s_spin", v, 2.0);
                let snd = app.editor.fx_sel;
                let _ = app.editor.place_region("v_floater", v, 1.0);
                match which.as_str() {
                    "floater" => {
                        app.dock.show(crate::app::panels::PanelId::Effects);
                        app.editor.fx_tab = 1;
                    }
                    "sound-region" => {
                        app.dock.show(crate::app::panels::PanelId::Inspector);
                        if let Some(g) = snd {
                            app.editor.select_region(g);
                        }
                    }
                    _ => app.editor.fx_menu = app.editor.fx_sel.map(|g| (300, 300, g)),
                }
            }));
        }
        "proxy" => variants.push(Box::new(|app: &mut Tiephoid| {
            // A video with a proxy being made, its menu open (Make / Delete proxy).
            app.dock.show(crate::app::panels::PanelId::MediaLibrary);
            let id = crate::app::editor::tests_support::add(&mut app.editor, 1, 5.0);
            app.editor.lib.selection = vec![id];
            app.editor.proxy_jobs.push(crate::app::proxy::Job::fake(id, 0.4));
            app.editor.lib.menu = Some((60, 200));
        })),
        "inspector-linked" => variants.push(Box::new(|app: &mut Tiephoid| {
            // A linked video + sound selected, effects on both: two sections in the Inspector.
            app.dock.show(crate::app::panels::PanelId::Inspector);
            let ids: Vec<u64> = app.editor.clips.iter().map(|c| c.id).collect();
            for c in app.editor.clips.iter_mut() {
                c.afx.gain_db = 3.0;
                c.vfx.blur = 4.0;
            }
            app.editor.selected = ids;
        })),
        "picker-128" => variants.push(Box::new(|app: &mut Tiephoid| {
            // A file with 128 audio tracks in the audio track picker (the list scrolls).
            let id = crate::app::editor::tests_support::add(&mut app.editor, 128, 5.0);
            app.editor.add_ask = true;
            app.editor.pending_add = None;
            app.editor.request_add(id, 12.0, None);
        })),
        "hl-menu" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::MediaLibrary);
            if let Some(h) = app.editor.add_highlight(0.0, 1.0) {
                app.editor.lib.hl_menu = Some((60, 120, h));
            }
        })),
        "area-note" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Areas);
            if let Some(i) = app.editor.add_area(1.0, 6.0, crate::app::editor::areas::MarkKind::Review, "", false) {
                let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
                f.set("Too long, trim");
                app.editor.area_note = Some((i, f));
            }
        })),
        "tracking" => variants.push(Box::new(|app: &mut Tiephoid| {
            // The tracking panel with two tracked subjects (a box and a point), the Zoom drive.
            use crate::app::tracker::TrackPt;
            app.dock.show(crate::app::panels::PanelId::Tracking);
            let Some(c) = app.editor.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Video).cloned() else { return };
            app.editor.selected = vec![c.id];
            app.editor.track_drive = 4;
            app.editor.subjects.clear();
            app.editor.subject_sel = 0;
            let a = app.editor.pick_subject(c.id, c.in_point, (0.3, 0.5, 0.12, 0.2), false);
            app.editor.subject_sel = 0;
            app.editor.pick_subject(c.id, c.in_point, (0.7, 0.3, 0.0, 0.0), true);
            for q in app.editor.subjects.iter_mut() {
                q.path = (0..48).map(|k| TrackPt { t: c.in_point + k as f64 / 12.0, x: q.at.0 + k as f32 * 0.002, y: q.at.1, sure: if k % 7 == 0 { 0.2 } else { 0.9 }, size: 1.0, turn: 0.0 }).collect();
            }
            app.editor.subject_sel = a;
            app.editor.program.position = c.start + 1.0;
        })),
        "shots" => variants.push(Box::new(|app: &mut Tiephoid| {
            // Shot strip + blue social keys + export Media picking that shot.
            let Some(c) = app.editor.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Video).cloned() else { return };
            app.editor.selected = vec![c.id];
            if let Some(sid) = app.editor.add_shot(c.start, (c.start + 2.0).min(c.end())) {
                app.editor.shot_sel = Some(sid);
            }
            let path: Vec<(f64, f32, f32)> = (0..8).map(|k| (c.in_point + k as f64 * 0.2, 0.4, 0.5)).collect();
            let _ = app.editor.apply_frame(c.id, &path, &[1.0; 8], 1, 1.0, 1.5);
            app.editor.tool = crate::app::editor::Tool::Shot;
            let mut d = ExportDialog::new(&app.editor, &app.prefs);
            d.pick_first_shot(&app.editor);
            app.export_dialog = Some(d);
        })),
        "areas-quiet" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Areas);
            app.editor.areas_tab = 1;
        })),
        "zone-menu" => variants.push(Box::new(|app: &mut Tiephoid| {
            let a = app.editor.tracks.iter().position(|t| t.kind == crate::app::editor::TrackKind::Audio).unwrap_or(0);
            app.editor.add_duck(a, 1.0, 3.0, -12.0);
            app.editor.zone_menu = Some((300, 300, a, 0));
        })),
        "audio-effects" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Effects);
            app.editor.fx_tab = crate::app::effects_panel::FX_AUDIO;
        })),
        "colour-tab" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Effects);
            app.editor.fx_tab = 1;
            let v = app.editor.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Video).map(|c| c.id);
            app.editor.selected = v.into_iter().collect();
        })),
        "chroma-key" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Inspector);
            let v = app.editor.clips.iter().position(|c| c.kind == crate::app::editor::TrackKind::Video);
            if let Some(i) = v {
                app.editor.clips[i].xf.key = Some(crate::app::compose::ChromaKey::green());
                app.editor.selected = vec![app.editor.clips[i].id];
            }
        })),
        "keyframes" => {
            variants.push(Box::new(|app: &mut Tiephoid| {
            // An audio clip with sound keys (Volume / Pan rows) in the Inspector.
            app.dock.show(crate::app::panels::PanelId::Inspector);
            if let Some(i) = app.editor.clips.iter().position(|c| c.kind == crate::app::editor::TrackKind::Audio) {
                let c = &mut app.editor.clips[i];
                let t = c.start + 0.3;
                crate::app::compose::set_sound_key(c, t, -6.0, -0.5, 0.01);
                app.editor.selected = vec![c.id];
                app.editor.program.position = t;
            }
        }));
            variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Inspector);
            let v = app.editor.clips.iter().position(|c| c.kind == crate::app::editor::TrackKind::Video);
            if let Some(i) = v {
                let c = &mut app.editor.clips[i];
                let (a, b) = (c.start + 0.2, c.start + c.dur * 0.6);
                c.xf.mask = Some(crate::app::compose::Mask { second: (2, 0.5, 0.5, 0.2, 0.2, true), ..crate::app::compose::Mask::path() });
                crate::app::compose::set_key(c, a, &crate::app::compose::Transform { scale: 0.5, ..Default::default() }, &crate::app::videofx::VideoFx::default(), 0.01);
                crate::app::compose::set_key(c, b, &crate::app::compose::Transform { x: 0.3, ..Default::default() }, &crate::app::videofx::VideoFx::default(), 0.01);
                app.editor.selected = vec![c.id];
                app.editor.program.position = b;
            }
        }));
        }
        "home" => variants.push(Box::new(|app: &mut Tiephoid| {
            let mut h = home::Home::default();
            h.refresh();
            app.home = Some(h);
        })),
        "quiet" => variants.push(Box::new(|app: &mut Tiephoid| app.quiet_win = Some(quiet::QuietWindow::new()))),
        "captions" => variants.push(Box::new(|app: &mut Tiephoid| app.cc_win = Some(captions::CaptionsWindow::new()))),
        "export" => variants.push(Box::new(|app: &mut Tiephoid| app.export_dialog = Some(ExportDialog::new(&app.editor, &app.prefs)))),
        "export-queue" => variants.push(Box::new(|app: &mut Tiephoid| {
            let mut d = ExportDialog::new(&app.editor, &app.prefs);
            d.queue_twice(&app.editor);
            app.export_dialog = Some(d);
        })),
        "export-social" => {
            for what in ["pick", "post", "post-tiktok", "post-ready", "none", "unlinked", "signing", "linked", "short", "scheduled", "bottom", "making", "sending", "sent", "failed", "later"] {
                variants.push(Box::new(move |app: &mut Tiephoid| {
                    app.prefs.socials = super::social::posts::example();
                    let mut d = ExportDialog::new(&app.editor, &app.prefs);
                    d.shot_social(&app.editor, what);
                    app.export_dialog = Some(d);
                }));
            }
        }
        "prefs" => {
            for page in 0..super::prefs_dialog::PAGES.len() {
                variants.push(Box::new(move |app: &mut Tiephoid| {
                    let mut d = PrefsDialog::new(&app.prefs);
                    d.set_page(page);
                    app.prefs_dialog = Some(d);
                }));
            }
        }
        "designer" => variants.push(Box::new(|app: &mut Tiephoid| app.designer = Some(designer::Designer::new(None, design::builtin_presets()[1].clone())))),
        "cuts-dropdown" => {
            for k in 0..2u8 {
                variants.push(Box::new(move |app: &mut Tiephoid| {
                    app.dock.show(crate::app::panels::PanelId::Transitions);
                    app.editor.cuts_dd = Some((k, 40, 200));
                }));
            }
        }
        "clip-menu" => variants.push(Box::new(|app: &mut Tiephoid| {
            let id = app.editor.clips[0].id;
            app.editor.clip_menu = Some((300, 300, id, 1.0));
        })),
        "track-menu" => variants.push(Box::new(|app: &mut Tiephoid| app.editor.track_menu = Some((0, 200, 300)))),
        "browser" => variants.push(Box::new(|app: &mut Tiephoid| app.browser = Some(FileBrowser::new(app.last_dir.clone())))),
        "area-inspector" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Inspector);
            if let Some(i) = app.editor.add_area(1.0, 6.0, crate::app::editor::areas::MarkKind::Review, "Too long", false) {
                app.editor.select_area(i);
            }
        })),
        "marker-menu" | "marker-naming" => {
            let naming = state == "marker-naming";
            variants.push(Box::new(move |app: &mut Tiephoid| {
                if let Some(i) = app.editor.add_chapter(3.0) {
                    if naming {
                        app.editor.marker_menu = None;
                        app.editor.name_marker(i, 300, 300);
                    } else {
                        app.editor.marker_menu = Some((300, 300, i));
                    }
                }
            }))
        }
        "first-start" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::welcome()))),
        "library-view" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.install_dialog = None;
            app.dock.show(crate::app::panels::PanelId::MediaLibrary);
            app.editor.lib.shelf = true;
            app.editor.lib.scope = Some(libstore::Scope::Global);
        })),
        "save-conflict" => {
            for merged in [Ok(String::new()), Err("you both changed the same parts (3 places)".to_string())] {
                variants.push(Box::new(move |app: &mut Tiephoid| {
                    app.ask = Some(Ask::Conflict { path: PathBuf::from("C:/Offices/Dog Walking Daily/Projects/S1E003 - Getting happy/S1E003 - Getting happy.tieproj"), by: Some(("Sam Longername".into(), 0)), then: None, merged: merged.clone() });
                }));
            }
        }
        "team" => variants.push(Box::new(|app: &mut Tiephoid| {
            // An office episode with two others on it, work orders and notes.
            let mut o = office::Office { name: "Audit Team".into(), ..Default::default() };
            let _ = office::save(&o);
            let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 7, title: "A rather long episode title for the audit".into() };
            let p = office::make_episode(&mut o, &ep).unwrap_or_else(|_| office::dir_of("Audit Team").unwrap().join("Projects").join("S1E007").join("S1E007.tieproj"));
            let _ = std::fs::write(&p, "");
            for (who, part) in [("Sam Longername", "Intro to 2:30 and the opening titles"), ("Jo", "")] {
                let _ = team::here(&p, who, 1, part);
                let _ = team::take(&p, who, part);
                let _ = team::add_note(&p, who, "Music at 1:10 is from the global library; check the licence before export");
            }
            app.project_path = Some(p.clone());
            app.team.here_for = Some(p);
            app.team.others = Vec::new();
            app.team_dialog = Some(team_dialog::TeamDialog::default());
        })),
        "finish" => variants.push(Box::new(|app: &mut Tiephoid| app.finish_dlg = Some([true, true]))),
        "about" => variants.push(Box::new(|app: &mut Tiephoid| app.modal = Some(Modal::About))),
        "updates" => variants.push(Box::new(|app: &mut Tiephoid| {
            let news = ["Transcript lines keep the channel they were heard on, and can have a name of their own.", "The Transcript shows where the playhead is.", "Smoother playback: videos of 60 pictures a second show every picture."];
            app.updates = updates::Updates::answered(Ok(updates::Latest { version: (99, 0, 0), date: "5 January 2027".into(), news: news.map(String::from).to_vec() }));
            app.modal = Some(Modal::Updates);
        })),
        "voice-model" => variants.push(Box::new(|app: &mut Tiephoid| app.ask_for_voice_model())),
        "help" => variants.push(Box::new(|app: &mut Tiephoid| app.ui.help = Some("Auto transitions".into()))),
        "recent-list" => variants.push(Box::new(|app: &mut Tiephoid| app.list_window = Some(ListWindow { kind: project_ops::ListKind::Recent, scroll: 0 }))),
        "workspace-name" => variants.push(Box::new(|app: &mut Tiephoid| app.apply(Action::SaveWorkstation))),
        "library-prompt" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.lib_prompt = Some(((1..=4).map(|i| (PathBuf::from(format!("C:/Music/Theme song {i}.mp3")), i % 2 == 1)).collect(), libstore::Scope::Global, 0));
        })),
        "install-existing" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::welcome().on_existing()))),
        "install-others" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::welcome().with_others()))),
        "install-others-existing" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::welcome().with_others().on_existing()))),
        "install-browse" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::from_help().on_browse()))),
        "install-licence" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::licence()))),
        "install" => variants.push(Box::new(|app: &mut Tiephoid| app.install_dialog = Some(install_dialog::InstallDialog::from_help()))),
        "caption-style" => variants.push(Box::new(|app: &mut Tiephoid| {
            app.dock.show(crate::app::panels::PanelId::Transcript);
            app.editor.transcript.tab = 1;
            app.editor.area_sel = None;
            app.editor.marker_menu = None;
            app.editor.marker_naming = None;
        })),
        "browser-picture" => variants.push(Box::new(|app: &mut Tiephoid| app.browser = Some(FileBrowser::open_with_ext(app.last_dir.clone(), "png")))),
        _ => variants.push(Box::new(|_: &mut Tiephoid| {})),
    }
    variants
}

thread_local! {
    /// Set while the click test runs: exports it presses aren't started.
    pub(super) static SEALED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

const W: i32 = 1440;
const H: i32 = 860;

/// Every dialog and popup takes its own clicks while it is open: a real
/// press on its red x closes it (nothing under it gets the click first), and
/// the project is untouched.
#[test]
fn every_dialog_closes_with_its_x() {
    SEALED.set(true);
    type Open = fn(&Tiephoid) -> bool;
    let cases: [(&str, &str, Open); 18] = [
        ("finish", "fin-x", |a| a.finish_dlg.is_some()),
        ("about", "modal-x", |a| a.modal.is_some()),
        ("updates", "upd-x", |a| a.modal.is_some()),
        ("help", "help-x", |a| a.ui.help.is_some()),
        ("recent-list", "list-x", |a| a.list_window.is_some()),
        ("workspace-name", "ws-x", |a| a.ws_prompt.is_some()),
        ("save-conflict", "ask-x", |a| a.ask.is_some()),
        ("voice-model", "ask-x", |a| a.ask.is_some()),
        ("library-prompt", "libq-x", |a| a.lib_prompt.is_some()),
        ("prefs", "pref-x", |a| a.prefs_dialog.is_some()),
        ("export", "exp-x", |a| a.export_dialog.is_some()),
        ("picker-128", "pick-x", |a| a.editor.pending_add.is_some()),
        ("quiet", "quiet-x", |a| a.quiet_win.is_some()),
        ("captions", "cc-x", |a| a.cc_win.is_some()),
        ("designer", "ds-x", |a| a.designer.is_some()),
        ("install", "inst-x", |a| a.install_dialog.is_some()),
        ("install-licence", "inst-x", |a| a.install_dialog.is_some()),
        ("team", "team-x", |a| a.team_dialog.is_some()),
    ];
    for (state, x, open) in cases {
        let setup = variants(state).into_iter().next().unwrap_or_else(|| panic!("no setup for {state}"));
        let mut c = Canvas::new(W, H);
        let mut app = editor_app();
        setup(&mut app);
        app.frame(&mut c);
        app.frame(&mut c);
        assert!(open(&app), "{state}: open");
        let before = app.editor.project_text(None, true);
        let ws = widgets(&mut app, &mut c);
        let Some(w) = ws.iter().find(|w| w.0 == crate::ui::id(x)) else { panic!("{state}: no close box {x} to click") };
        press(&mut app, &mut c, (w.1.x + w.1.w / 2, w.1.y + w.1.h / 2), 0);
        assert!(!open(&app), "{state}: the x did not close it");
        assert_eq!(app.editor.project_text(None, true), before, "{state}: a click went through to the project");
    }
}

/// G and Shift+G both pick the Marker tool; the second press says what lands at
/// the playhead (G G a marker, Shift+G Shift+G a chapter) and puts Select
/// back; the other variant's key only switches to it.
#[test]
fn g_and_shift_g_markers_and_chapters() {
    use super::editor::{MarkerKind, Tool};
    use super::prefs::Cmd;
    let count = |app: &Tiephoid, k: MarkerKind| app.editor.markers.iter().filter(|m| m.kind == k).count();
    for (first, second, chapter) in [(Cmd::ToolMarker, Cmd::ToolMarker, false), (Cmd::ToolChapter, Cmd::ToolChapter, true)] {
        let mut app = editor_app();
        app.editor.program.position = 6.0;
        let (m0, c0) = (count(&app, MarkerKind::Editor), count(&app, MarkerKind::Chapter));
        let mut acts = Vec::new();
        app.run_command(first, &mut acts);
        assert_eq!(app.editor.tool, Tool::Marker, "{first:?} picks the Marker tool");
        app.run_command(second, &mut acts);
        assert_eq!(app.editor.tool, Tool::Select, "{first:?} then {second:?}");
        for a in acts {
            app.apply(a);
        }
        if chapter {
            assert_eq!(count(&app, MarkerKind::Chapter), c0 + 2, "{first:?} {second:?}: Intro and a chapter at 6 s");
            assert!(app.editor.name_at_playhead.is_some(), "its name box opens");
        } else {
            assert_eq!(count(&app, MarkerKind::Editor), m0 + 1, "{first:?} {second:?}: a marker at 6 s");
        }
    }
}

/// A tool's key pressed twice: its job at the playhead, then Select. Used
/// with the mouse: back to Select (Alt held, or Preferences: it stays).
#[test]
fn tools_go_back_to_select_after_their_job() {
    use super::editor::Tool;
    use super::prefs::Cmd;
    for (tool, cmd) in [(Tool::Highlight, Cmd::ToolHighlight), (Tool::Speed, Cmd::ToolSpeed)] {
        let mut app = editor_app();
        app.editor.selected = app.editor.clips.iter().map(|c| c.id).collect();
        app.editor.program.position = 6.0;
        let mut acts = Vec::new();
        app.run_command(cmd, &mut acts);
        assert_eq!(app.editor.tool, tool);
        app.run_command(cmd, &mut acts);
        assert_eq!((app.editor.tool, acts.len()), (Tool::Select, 1), "{tool:?}: its job at the playhead, then Select");
    }
    // With the mouse: a cut, then Select; with Preferences keeping tools, two cuts.
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    app.editor.tool = Tool::Razor;
    app.frame(&mut c);
    let n = app.editor.clips.len();
    let lane = widgets(&mut app, &mut c).into_iter().find(|w| w.0 == crate::ui::id("tl-ruler")).expect("the time bar").1;
    let y = (lane.bottom()..H).step_by(4).find(|&y| {
        press(&mut app, &mut c, (lane.x + 60, y), 0);
        app.editor.clips.len() > n
    });
    let y = y.expect("a clip to cut");
    assert_eq!(app.editor.tool, Tool::Select, "one cut, then Select");
    app.prefs.tool_keep = 1;
    app.editor.tool = Tool::Razor;
    let n = app.editor.clips.len();
    press(&mut app, &mut c, (lane.x + 120, y), 0);
    press(&mut app, &mut c, (lane.x + 160, y), 0);
    assert!(app.editor.clips.len() > n + 1, "the second cut needs no second pick");
    assert_eq!(app.editor.tool, Tool::Razor, "kept in hand (Preferences)");
    app.prefs.tool_keep = 0;
    // S twice / D twice: the job at the playhead, then Select.
    for (tool, cmd) in [(Tool::Razor, Cmd::ToolRazor), (Tool::Keyframe, Cmd::ToolKeyframe)] {
        let mut acts = Vec::new();
        app.editor.tool = Tool::Select;
        app.run_command(cmd, &mut acts);
        assert_eq!(app.editor.tool, tool);
        app.run_command(cmd, &mut acts);
        assert_eq!((app.editor.tool, acts.len()), (Tool::Select, 1), "{tool:?}");
    }
}

/// The Crop tool: a corner dragged far past the preview keeps resizing; a move
/// far off stops with part of the box still over the picture.
#[test]
fn crop_handles_work_past_the_preview() {
    use super::editor::Tool;
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    app.editor.tool = Tool::Crop;
    app.editor.program.position = 2.0;
    app.editor.selected = app.editor.clips.iter().filter(|c| c.kind == super::editor::TrackKind::Video).map(|c| c.id).collect();
    app.frame(&mut c);
    app.frame(&mut c);
    let h = app.editor.crop_hit.expect("the crop box is drawn");
    let drag = |app: &mut Tiephoid, c: &mut Canvas, from: (i32, i32), to: (i32, i32)| {
        (app.input.mx, app.input.my, app.input.inside) = (from.0, from.1, true);
        app.input.press_pos = from;
        app.input.pressed[0] = true;
        app.input.down[0] = true;
        app.frame(c);
        app.input.pressed[0] = false;
        // Out past the preview and the window.
        (app.input.mx, app.input.my, app.input.inside) = (to.0, to.1, false);
        app.frame(c);
        app.input.down[0] = false;
        app.input.released[0] = true;
        app.frame(c);
        app.input.released[0] = false;
        app.frame(c);
    };
    let corner = (h.spots[2].0 as i32, h.spots[2].1 as i32);
    let s0 = h.xf.scale;
    drag(&mut app, &mut c, corner, (corner.0 + 900, corner.1 + 700));
    let v = app.editor.clips.iter().find(|c| c.kind == super::editor::TrackKind::Video).unwrap().xf;
    assert!(v.scale > s0 * 1.5, "resized past the preview: {} from {s0}", v.scale);
    assert!(app.editor.crop_drag.is_none());
    // A move far off: the box stays in reach.
    let h = app.editor.crop_hit.expect("still drawn");
    let mid = h.bx.intersect(&h.area);
    drag(&mut app, &mut c, (mid.cx(), mid.cy()), (mid.cx() - 20000, mid.cy() - 20000));
    let v = app.editor.clips.iter().find(|c| c.kind == super::editor::TrackKind::Video).unwrap().xf;
    assert!(v.x < -0.4 && v.x > -10.0 && v.y > -10.0, "moved but kept in reach: {v:?}");
    let h = app.editor.crop_hit.expect("still drawn");
    assert!(h.bx.intersect(&h.area).w > 0 && h.bx.intersect(&h.area).h > 0, "part of it over the picture");
}

/// Shift+A and Shift+G: the Cut area and Marker tools' Shift variants (orange),
/// kept until another tool or Select; the plain key goes back to the plain tool.
#[test]
fn shift_variants_stay_until_select() {
    use super::editor::{MarkerKind, Tool};
    use super::prefs::Cmd;
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    let mut acts = Vec::new();
    app.run_command(Cmd::ToolSuggest, &mut acts);
    assert_eq!((app.editor.tool, app.editor.tool_alt, app.editor.tool_name()), (Tool::Area, true, "Suggest cut"));
    app.run_command(Cmd::ToolArea, &mut acts);
    assert_eq!((app.editor.tool, app.editor.tool_alt), (Tool::Area, false));
    app.run_command(Cmd::ToolSuggest, &mut acts);
    assert!(acts.is_empty());
    // A drag with the Suggest cut variant suggests (no Ctrl needed).
    app.frame(&mut c);
    let ruler = widgets(&mut app, &mut c).into_iter().find(|w| w.0 == crate::ui::id("tl-ruler")).expect("the time bar").1;
    let reviews = |app: &Tiephoid| app.editor.areas.iter().filter(|q| q.kind == super::editor::areas::MarkKind::Review).count();
    let n = reviews(&app);
    let y = ruler.bottom() + 30;
    (app.input.mx, app.input.my, app.input.inside) = (ruler.x + 40, y, true);
    app.input.press_pos = (ruler.x + 40, y);
    app.input.pressed[0] = true;
    app.input.down[0] = true;
    app.frame(&mut c);
    app.input.pressed[0] = false;
    app.input.mx = ruler.x + 140;
    app.frame(&mut c);
    app.input.down[0] = false;
    app.input.released[0] = true;
    app.frame(&mut c);
    app.input.released[0] = false;
    app.frame(&mut c);
    assert_eq!(reviews(&app), n + 1, "a suggested cut");
    assert_eq!((app.editor.tool, app.editor.tool_alt), (Tool::Select, false), "used: back to Select");
    // The Chapter variant: a click on the timeline is a chapter.
    app.run_command(Cmd::ToolChapter, &mut acts);
    assert_eq!((app.editor.tool, app.editor.tool_name()), (Tool::Marker, "Chapter"));
    let c0 = app.editor.markers.iter().filter(|m| m.kind == MarkerKind::Chapter).count();
    press(&mut app, &mut c, (ruler.x + 200, y), 0);
    assert!(app.editor.markers.iter().filter(|m| m.kind == MarkerKind::Chapter).count() > c0, "a chapter where clicked");
    assert!(app.editor.marker_naming.is_some(), "its name box is open after the click (in the whole app)");
    assert_eq!(app.editor.tool, Tool::Select, "one chapter, then Select");
    app.editor.marker_naming = None;
    app.editor.name_at_playhead = None;
    app.run_command(Cmd::ToolSelect, &mut acts);
    assert_eq!((app.editor.tool, app.editor.tool_alt), (Tool::Select, false));
}

/// Work on the timeline brings its own preview in front of the Media
/// Preview; Subject / tracking stays, and plays the timeline inside its range.
#[test]
fn the_preview_follows_work_on_the_timeline() {
    use super::panels::PanelId;
    use super::prefs::Cmd;
    let front = |app: &Tiephoid, p: PanelId| app.dock.find(p).is_some_and(|q| app.dock.field(q).active_panel() == Some(p));
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    app.frame(&mut c);
    let ruler = widgets(&mut app, &mut c).into_iter().find(|w| w.0 == crate::ui::id("tl-ruler")).expect("the time bar").1;
    let at = (ruler.x + 100, ruler.y + ruler.h / 2);
    // A click on the timeline, a key that works at its playhead, playing it.
    app.dock.show(PanelId::MediaPreview);
    app.editor.source.playing = true;
    press(&mut app, &mut c, at, 0);
    assert!(front(&app, PanelId::TimelinePreview) && !app.editor.source.playing);
    app.dock.show(PanelId::MediaPreview);
    app.apply(Action::AddMarker);
    assert!(front(&app, PanelId::TimelinePreview));
    app.dock.show(PanelId::MediaPreview);
    app.run_command(Cmd::NextEdge, &mut Vec::new());
    assert!(front(&app, PanelId::TimelinePreview));
    app.dock.show(PanelId::MediaPreview);
    app.frame(&mut c);
    app.editor.program.position = 0.0;
    app.editor.program.playing = true;
    app.frame(&mut c);
    assert!(front(&app, PanelId::TimelinePreview) && app.editor.program.playing);
    app.editor.program.playing = false;
    app.frame(&mut c);

    // Subject / tracking stays in front through all of it.
    app.dock.show(PanelId::Tracking);
    press(&mut app, &mut c, at, 0);
    app.apply(Action::AddMarker);
    assert!(front(&app, PanelId::Tracking));
    let clip = app.editor.clips.iter().find(|c| c.kind == super::editor::TrackKind::Video).cloned().unwrap();
    app.editor.areas.clear();
    app.editor.selected = vec![clip.id];
    app.editor.add_shot(2.0, 2.3).unwrap();
    let (from, to) = (app.editor.shots[0].start, app.editor.shots[0].end);
    app.editor.track_range = Some(super::track::TrackRange::Social(app.editor.shots[0].id));
    let run = |app: &mut Tiephoid, c: &mut Canvas| {
        let (mut lo, mut hi) = (f64::MAX, f64::MIN);
        let t0 = std::time::Instant::now();
        while app.editor.program.playing && t0.elapsed().as_millis() < 900 {
            app.frame(c);
            (lo, hi) = (lo.min(app.editor.program.position), hi.max(app.editor.program.position));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (lo, hi)
    };
    // From outside the range: from its start to its end, and again from there.
    app.editor.program.position = 6.0;
    for _ in 0..2 {
        app.run_command(Cmd::PlayPause, &mut Vec::new());
        let (lo, hi) = run(&mut app, &mut c);
        assert!(!app.editor.program.playing, "it stops at the range's end");
        assert!(lo >= from - 1e-6 && lo < from + 0.15 && hi < to, "{lo} {hi}");
    }
    // With Loop on it goes round.
    app.editor.program.looping = true;
    app.run_command(Cmd::PlayPause, &mut Vec::new());
    let (lo, hi) = run(&mut app, &mut c);
    assert!(app.editor.program.playing && lo >= from - 1e-6 && hi < to, "{lo} {hi}");
    // The Timeline Preview in front again: the whole edit plays.
    app.dock.show(PanelId::TimelinePreview);
    app.frame(&mut c);
    assert!(app.editor.program.playing && app.editor.play_window.is_none());
    app.editor.program.playing = false;
    // No range: its clip. A range that is cut out: nothing, and it says so.
    app.dock.show(PanelId::Tracking);
    app.editor.track_range = None;
    assert_eq!(app.editor.track_play_window(), Some((clip.start, clip.end())));
    app.frame(&mut c);
    let cut = app.editor.add_area(4.0, 5.0, super::editor::areas::MarkKind::Cut, "", true);
    assert!(cut.is_some());
    app.editor.ensure_mark_ids();
    app.editor.track_range = Some(super::track::TrackRange::Area(app.editor.areas[0].id));
    app.editor.program.playing = true;
    app.frame(&mut c);
    assert!(!app.editor.program.playing && app.status.contains("cut out"), "{}", app.status);
}

fn editor_app() -> Tiephoid {
    let mut app = Tiephoid::new(Vec::new());
    let a = super::editor::tests_support::add(&mut app.editor, 2, 10.0);
    app.editor.insert_media(a, 0.0, None);
    app.editor.toggle_marker(3.0);
    app.editor.add_caption(1.0, "Hello and welcome back to the show");
    app.editor.add_area(4.0, 5.0, super::editor::areas::MarkKind::Quiet, "", true);
    app.last_dir = std::env::temp_dir();
    app.home = None;
    app.auto_scale = false;
    app.scale = 1;
    app
}

/// What must hold whatever was clicked.
fn check_editor(ed: &super::editor::Editor) -> Result<(), String> {
    for (i, c) in ed.clips.iter().enumerate() {
        let Some(t) = ed.tracks.get(c.track) else { return Err(format!("clip on track {} of {}", c.track, ed.tracks.len())) };
        if t.kind != c.kind {
            return Err("a clip is on a track of the other kind".into());
        }
        if !c.start.is_finite() || !c.dur.is_finite() || c.start < -1e-6 || c.dur <= 0.0 {
            return Err(format!("clip at {} for {}", c.start, c.dur));
        }
        for d in &ed.clips[i + 1..] {
            if d.track == c.track && c.start < d.end() - 1e-4 && d.start < c.end() - 1e-4 {
                return Err(format!("clips overlap: {}..{} and {}..{}", c.start, c.end(), d.start, d.end()));
            }
        }
    }
    if ed.captions.iter().any(|c| c.end <= c.start) || ed.titles.iter().any(|c| c.end <= c.start) || ed.areas.iter().any(|c| c.end <= c.start) {
        return Err("a caption, title or area of no length".into());
    }
    if ed.selected.iter().any(|id| ed.clip(*id).is_none()) {
        return Err("a clip that is gone is selected".into());
    }
    Ok(())
}

fn press(app: &mut Tiephoid, c: &mut Canvas, (x, y): (i32, i32), b: usize) {
    for k in 0..5 {
        app.input.mx = x;
        app.input.my = y;
        app.input.inside = true;
        app.input.down[b] = k == 1;
        if k == 1 {
            app.input.pressed[b] = true;
            app.input.press_pos = (x, y);
        }
        app.input.released[b] = k == 2;
        app.frame(c);
    }
}

/// The picture with the mouse away, the project and the status line.
fn look(app: &mut Tiephoid, c: &mut Canvas) -> (u64, String, String) {
    app.input.mx = -10;
    app.input.my = -10;
    app.input.inside = false;
    for _ in 0..3 {
        app.frame(c);
    }
    let h = c.pixels().iter().fold(0xcbf29ce484222325u64, |h, p| (h ^ *p as u64).wrapping_mul(0x100000001b3));
    (h, app.editor.project_text(None, true), app.status.clone())
}

/// The speech model list hangs over the preview and the timeline: clicks, drags and the
/// wheel on it (and the click beside it that closes it) reach nothing underneath.
#[test]
fn the_speech_model_list_takes_its_own_clicks() {
    let mut app = editor_app();
    let mut c = Canvas::new(W, H);
    app.frame(&mut c);
    app.editor.program.position = 7.0;
    let state = |app: &Tiephoid| (app.editor.project_text(None, false), app.editor.program.position, app.editor.program.playing, app.editor.selected.clone());
    let before = state(&app);
    for (x, y) in (0..W).step_by(200).flat_map(|x| (60..H - 40).step_by(130).map(move |y| (x, y))) {
        // The list with its corner above and left of the place clicked, on English.
        let open = |app: &mut Tiephoid| app.editor.transcript.picker = Some(super::transcript::Picker::new(Rect::new(x - 60, y - 90, 40, 20), "whisper:turbo:en"));
        open(&mut app);
        press(&mut app, &mut c, (x, y), 0);
        assert!(state(&app) == before, "a click on the list at {x}, {y} went through");
        open(&mut app);
        press(&mut app, &mut c, (x, y), 1);
        assert!(!app.editor.menu_open() && state(&app) == before, "a right click at {x}, {y} went through");
    }
    // It still works itself: another language picked.
    app.editor.transcript.picker = Some(super::transcript::Picker::new(Rect::new(300, 100, 40, 20), "whisper:turbo:en"));
    app.frame(&mut c);
    let row = widgets(&mut app, &mut c).into_iter().find(|w| w.0 == crate::ui::id_n("tr-pick-lang", 4)).expect("a language row").1;
    press(&mut app, &mut c, (row.cx(), row.cy()), 0);
    assert_eq!(app.editor.transcript.picker.as_ref().and_then(|p| p.lang), Some(3));
    // A click beside it closes it, and does nothing else.
    press(&mut app, &mut c, (W - 40, H - 120), 0);
    assert!(app.editor.transcript.picker.is_none() && state(&app) == before);
}

/// Who says a line, by hand: the name on it, Name this line, typed, Enter.
/// Esc leaves it. TIEPHOID_SHOT_NAMING=<file.rgba>: a picture of the list and one of the typing.
#[test]
fn a_transcript_line_is_named_by_hand() {
    use crate::platform::{Key, Mods};
    let mut app = editor_app();
    if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
        crate::ui::theme::set(&t);
    }
    app.dock.show(super::panels::PanelId::Transcript);
    let t = app.editor.tracks_of(super::editor::TrackKind::Audio)[0];
    app.editor.tracks[t].label = "Coms".into();
    app.editor.tracks[t].cc = true;
    app.editor.captions.clear();
    for i in 0..3 {
        app.editor.add_caption(i as f64 * 3.0, "Go left, I have them");
    }
    let cid = app.editor.tracks[t].cid;
    let mut c = Canvas::new(W, H);
    app.frame(&mut c);
    let shot = |c: &Canvas, end: &str| {
        if let Ok(p) = std::env::var("TIEPHOID_SHOT_NAMING") {
            let b: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
            std::fs::write(format!("{p}{end}"), b).unwrap();
        }
    };
    shot(&c, "0");
    // Row `from_end` from the end of line `i`'s list, then the name and a key.
    let mut name = |app: &mut Tiephoid, i: usize, from_end: usize, text: &str, key: Key| {
        let face = widgets(app, &mut c).into_iter().find(|w| w.0 == crate::ui::id_n("tr-who", i)).expect("the name on the line").1;
        press(app, &mut c, (face.cx(), face.cy()), 0);
        app.frame(&mut c);
        shot(&c, "1");
        let sel = app.ui.select.as_ref().expect("its list").clone();
        let row = sel.labels.len() - from_end;
        let r = widgets(app, &mut c).into_iter().find(|w| w.0 == crate::ui::id_n("form-sel-row", sel.wid as usize ^ (row * 9973))).expect("the row").1;
        press(app, &mut c, (r.cx(), r.cy()), 0);
        assert!(app.editor.transcript.typing(), "typing the name");
        app.input.text = text.into();
        app.frame(&mut c);
        app.input.text.clear();
        shot(&c, "2");
        app.input.keys = vec![(key, Mods::default())];
        app.frame(&mut c);
        app.input.keys.clear();
        app.frame(&mut c);
        assert!(!app.editor.transcript.typing(), "done typing");
        app.editor.captions.iter().map(|c| c.who.clone()).collect::<Vec<_>>()
    };
    assert_eq!(name(&mut app, 1, 1, "Sam", Key::Enter), ["Coms", "Sam", "Coms"]);
    assert_eq!(name(&mut app, 0, 1, "Nobody", Key::Escape), ["Coms", "Sam", "Coms"]);
    assert_eq!(name(&mut app, 0, 1, "Jo", Key::Enter), ["Jo", "Sam", "Coms"]);
    assert!(app.editor.captions.iter().all(|c| c.heard == cid));
    assert_eq!(app.editor.captions.iter().map(|c| c.chan).collect::<Vec<_>>(), [0, 0, cid]);
}

/// The playhead among the transcript's lines: with its flag scrolled out of view a button
/// goes back to it, and playing doesn't pull the list away from what is being read.
/// TIEPHOID_SHOT_FLAG=<file.rgba>: pictures (on a line, between two, out of view).
#[test]
fn the_transcript_shows_where_the_playhead_is() {
    let mut app = editor_app();
    if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
        crate::ui::theme::set(&t);
    }
    app.dock.show(super::panels::PanelId::Transcript);
    app.editor.captions.clear();
    for i in 0..40 {
        app.editor.add_caption(i as f64 * 3.0, &format!("Line {} of the talk", i + 1));
    }
    let mut c = Canvas::new(W, H);
    let shot = |c: &Canvas, end: &str| {
        if let Ok(p) = std::env::var("TIEPHOID_SHOT_FLAG") {
            let b: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
            std::fs::write(format!("{p}{end}"), b).unwrap();
        }
    };
    let find = |app: &mut Tiephoid, c: &mut Canvas, id: u64| widgets(app, c).into_iter().find(|w| w.0 == id).map(|w| w.1);
    let button = crate::ui::id("tr-to-flag");
    app.editor.program.position = 4.0; // line 2, part way
    app.frame(&mut c);
    assert!(find(&mut app, &mut c, button).is_none(), "in view: no button");
    shot(&c, "0");
    app.editor.program.position = 5.8; // between 2 and 3
    app.frame(&mut c);
    shot(&c, "1");
    // Far off: the button, and it goes there.
    app.editor.program.position = 91.0; // line 31
    let b = find(&mut app, &mut c, button).expect("the way to the playhead");
    shot(&c, "2");
    press(&mut app, &mut c, (b.cx(), b.cy()), 0);
    assert!(find(&mut app, &mut c, button).is_none());
    let said = crate::ui::id_n("tr-time", 30);
    assert!(find(&mut app, &mut c, said).is_some(), "the line at the playhead shows");
    assert_eq!(app.editor.program.position, 91.0, "the playhead itself stays");
    // The fixed button does the same from anywhere.
    app.editor.program.position = 1.0;
    assert!(find(&mut app, &mut c, button).is_some(), "out of view again");
    let go = find(&mut app, &mut c, crate::ui::id("tr-go-playhead")).expect("Go to playhead");
    press(&mut app, &mut c, (go.cx(), go.cy()), 0);
    assert!(find(&mut app, &mut c, button).is_none() && find(&mut app, &mut c, crate::ui::id_n("tr-time", 0)).is_some());
    assert_eq!(app.editor.program.position, 1.0);
}

/// New folder in the file window: named, Enter makes it and goes in (Enter doesn't also save
/// or open); Esc while naming leaves the window open. TIEPHOID_SHOT_FOLDER_ROW=<file.rgba>.
#[test]
fn a_new_folder_from_the_file_window() {
    use crate::platform::{Key, Mods};
    let d = std::env::temp_dir().join(format!("tiephoid-fbnew-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("Raw")).unwrap();
    for mode in [super::browser::BrowseMode::Save, super::browser::BrowseMode::Import] {
        let mut app = editor_app();
        if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
            crate::ui::theme::set(&t);
        }
        app.browser = Some(FileBrowser::with_mode(d.clone(), mode, "My edit"));
        let mut c = Canvas::new(W, H);
        let name = format!("Episode {mode:?}");
        let key = |app: &mut Tiephoid, c: &mut Canvas, k: Key| {
            app.input.keys = vec![(k, Mods::default())];
            app.frame(c);
            app.input.keys.clear();
            app.frame(c);
        };
        for (typed, k) in [("Nothing", Key::Escape), ("Raw", Key::Enter), (name.as_str(), Key::Enter)] {
            let new = widgets(&mut app, &mut c).into_iter().find(|w| w.0 == crate::ui::id("fb-new")).expect("New folder").1;
            press(&mut app, &mut c, (new.cx(), new.cy()), 0);
            app.input.text = typed.into();
            app.frame(&mut c);
            app.input.text.clear();
            key(&mut app, &mut c, k);
            let b = app.browser.as_mut().expect("the file window stays open");
            if typed == "Raw" {
                if let Ok(p) = std::env::var("TIEPHOID_SHOT_FOLDER_ROW") {
                    let px: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
                    std::fs::write(p, px).unwrap();
                }
                assert!(b.stop_naming(), "there is one already: still naming");
            } else {
                assert!(!b.stop_naming(), "done naming");
            }
        }
        assert_eq!(app.browser.as_ref().and_then(|b| b.dir.clone()), Some(d.join(&name)), "made, and gone into");
        assert!(d.join(&name).is_dir() && !d.join("Nothing").exists() && app.project_path.is_none());
    }
    let _ = std::fs::remove_dir_all(&d);
}

fn widgets(app: &mut Tiephoid, c: &mut Canvas) -> Vec<(u64, Rect, String)> {
    crate::ui::audit::start();
    app.frame(c);
    let (ws, _) = crate::ui::audit::take();
    let screen = Rect::new(0, 0, W, H);
    ws.into_iter()
        .filter(|w| !w.blocked)
        .map(|w| (w.id, w.r.intersect(&w.clip).intersect(&screen), w.label.unwrap_or_default()))
        .filter(|w| w.1.w > 3 && w.1.h > 3)
        .collect()
}

/// Presses every control in every state, then every control those bring up, with the left and
/// the right button. Nothing may panic or break the project. Controls that do nothing at all
/// are listed. Run: cargo test --profile fast click_everything -- --ignored --nocapture
/// (TIEPHOID_CLICK_STATE=<state> for one).
#[test]
#[ignore]
fn click_everything() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    SEALED.set(true);
    let only = std::env::var("TIEPHOID_CLICK_STATE").ok();
    let mut bad: std::collections::BTreeMap<String, String> = Default::default();
    let mut dead: std::collections::BTreeMap<String, usize> = Default::default();
    let (mut n, mut seen) = (0usize, std::collections::HashSet::new());
    for state in STATES {
        // (Installing and browsing the real folders are left alone.)
        if state.starts_with("install") || state.starts_with("browser") || *state == "first-start" || only.as_deref().is_some_and(|o| o != *state) {
            continue;
        }
        for (vi, v) in variants(state).iter().enumerate() {
            let make = |c: &mut Canvas| {
                let mut app = editor_app();
                v(&mut app);
                app.frame(c);
                app
            };
            let mut c = Canvas::new(W, H);
            let mut app = make(&mut c);
            let before = look(&mut app, &mut c);
            let base = widgets(&mut app, &mut c);
            let ids: std::collections::HashSet<u64> = base.iter().map(|w| w.0).collect();
            for b in [0usize, 2] {
                for w in &base {
                    // The same control with the same place is pressed once over all the states.
                    if !seen.insert((b, w.0, w.1.x, w.1.y, w.1.w, w.1.h)) {
                        continue;
                    }
                    let at = (w.1.x + w.1.w / 2, w.1.y + w.1.h / 2);
                    let name = format!("{state}#{vi} {:?} at {:?} button {b}", w.2, w.1);
                    n += 1;
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        let mut c = Canvas::new(W, H);
                        let mut app = make(&mut c);
                        press(&mut app, &mut c, at, b);
                        let now = widgets(&mut app, &mut c);
                        let after = look(&mut app, &mut c);
                        let ok = check_editor(&app.editor);
                        let deeper = app.browser.is_none() && app.install_dialog.is_none();
                        (after != before, ok, if deeper { now.into_iter().filter(|x| !ids.contains(&x.0)).collect() } else { Vec::new() })
                    }));
                    match r {
                        Err(_) => {
                            bad.insert(name, "panicked".into());
                        }
                        Ok((changed, ok, new)) => {
                            if let Err(e) = ok {
                                bad.insert(name.clone(), e);
                            }
                            if !changed && b == 0 {
                                *dead.entry(format!("{state}#{vi} {:?} at {:?}", w.2, w.1)).or_default() += 1;
                            }
                            for x in new {
                                if !seen.insert((0, x.0, x.1.x, x.1.y, x.1.w, x.1.h)) || x.2.contains("nstall") {
                                    continue;
                                }
                                n += 1;
                                let name = format!("{name} > {:?} at {:?}", x.2, x.1);
                                let r = catch_unwind(AssertUnwindSafe(|| {
                                    let mut c = Canvas::new(W, H);
                                    let mut app = make(&mut c);
                                    press(&mut app, &mut c, at, b);
                                    let before = look(&mut app, &mut c);
                                    press(&mut app, &mut c, (x.1.x + x.1.w / 2, x.1.y + x.1.h / 2), 0);
                                    (look(&mut app, &mut c) != before, check_editor(&app.editor))
                                }));
                                match r {
                                    Err(_) => {
                                        bad.insert(name, "panicked".into());
                                    }
                                    Ok((changed, ok)) => {
                                        if let Err(e) = ok {
                                            bad.insert(name.clone(), e);
                                        }
                                        if !changed {
                                            *dead.entry(name).or_default() += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            eprintln!("{state}#{vi}: {n} pressed so far, {} problem(s), {} that did nothing", bad.len(), dead.len());
        }
    }
    for d in dead.keys() {
        eprintln!("NOTHING: {d}");
    }
    for (k, v) in &bad {
        eprintln!("PROBLEM: {k}: {v}");
    }
    assert!(bad.is_empty(), "{} problem(s), listed above", bad.len());
}

/// Every command (shortcut), with nothing and with everything selected, at a few places.
#[test]
fn every_command_runs() {
    SEALED.set(true);
    for ci in prefs::CMDS {
        for sel in [false, true] {
            for at in [0.0, 2.0, 10.0] {
                let mut app = editor_app();
                let mut c = Canvas::new(W, H);
                app.frame(&mut c);
                app.editor.selected = if sel { app.editor.clips.iter().map(|c| c.id).collect() } else { Vec::new() };
                app.editor.program.position = at;
                let mut out = Vec::new();
                app.run_command(ci.cmd, &mut out);
                for a in out {
                    app.apply(a);
                }
                app.frame(&mut c);
                check_editor(&app.editor).unwrap_or_else(|e| panic!("{} (selected {sel}, at {at}): {e}", ci.id));
            }
        }
    }
}

/// A long run of random clicks, drags, wheel turns and keys over the editor: nothing may
/// panic or break the project, and what it ends as must save and open again the same.
#[test]
fn random_editing_keeps_the_project_sound() {
    SEALED.set(true);
    let rounds: u64 = std::env::var("TIEPHOID_MONKEY").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let first: u64 = std::env::var("TIEPHOID_MONKEY_SEED").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for seed in first..first + rounds {
        let mut s = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rnd = move |n: u64| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s % n
        };
        let mut app = editor_app();
        let b = super::editor::tests_support::add(&mut app.editor, 1, 6.0);
        app.editor.insert_media(b, 10.0, None);
        app.editor.zoom = 30.0;
        let mut c = Canvas::new(W, H);
        app.frame(&mut c);
        let keys = [Key::Delete, Key::Escape, Key::Char('s'), Key::Char('z'), Key::Char('y'), Key::Char('c'), Key::Char('v'), Key::Char('x'), Key::Char('a'), Key::Char('b'), Key::Char('m'), Key::Char('i'), Key::Char('o'), Key::Left, Key::Right, Key::Enter, Key::Char('r'), Key::Char('w'), Key::Char('g'), Key::Char('h'), Key::Char('k')];
        for step in 0..400 {
            // (No file dialogs, installing or leaving.)
            app.browser = None;
            app.install_dialog = None;
            app.home = None;
            app.quit = false;
            let mods = Mods { ctrl: rnd(5) == 0, shift: rnd(6) == 0, alt: rnd(6) == 0 };
            match rnd(10) {
                0..=2 => {
                    let k = keys[rnd(keys.len() as u64) as usize];
                    app.input.mods = mods;
                    app.input.keys.push((k, mods));
                    app.frame(&mut c);
                }
                3 => {
                    app.input.wheel = if rnd(2) == 0 { 1.0 } else { -1.0 };
                    app.input.mods = mods;
                    app.frame(&mut c);
                }
                k => {
                    // Mostly on the timeline (the lower part of the window).
                    let y0 = if k < 9 { 590 } else { 0 };
                    let (x, y) = (if k < 9 { 240 + rnd(950) as i32 } else { rnd(W as u64) as i32 }, y0 + rnd((H - y0) as u64) as i32);
                    let (x2, y2) = if rnd(2) == 0 { (x, y) } else { (x + rnd(300) as i32 - 150, y + rnd(120) as i32 - 60) };
                    let b = if rnd(6) == 0 { 2 } else { 0 };
                    app.input.mods = mods;
                    for j in 0..6 {
                        app.input.mods = mods;
                        (app.input.mx, app.input.my) = if j < 2 { (x, y) } else if j == 2 { ((x + x2) / 2, (y + y2) / 2) } else { (x2, y2) };
                        app.input.inside = true;
                        app.input.down[b] = (1..4).contains(&j);
                        if j == 1 {
                            app.input.pressed[b] = true;
                            app.input.press_pos = (x, y);
                        }
                        app.input.released[b] = j == 4;
                        app.frame(&mut c);
                    }
                }
            }
            check_editor(&app.editor).unwrap_or_else(|e| {
                let clips: Vec<_> = app.editor.clips.iter().map(|c| (c.id, c.track, c.start, c.end())).collect();
                panic!("seed {seed} step {step} (last: {:?}, status {:?}): {e}
{clips:?}", app.editor.last_edit(), app.status)
            });
        }
        // Saved and opened again: the same project.
        app.editor.cancel_drag();
        let text = app.editor.project_text(None, false);
        let mut back = super::editor::Editor::default();
        back.load_project_text(&text, None).unwrap_or_else(|e| panic!("seed {seed}: {e:?}"));
        let again = back.project_text(None, false);
        // (Numbers may differ in what single precision can't hold.)
        let same = |a: &str, b: &str| {
            let cut = |s: &str| s.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '=').map(String::from).collect::<Vec<_>>();
            let (a, b) = (cut(a), cut(b));
            a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| x == y || matches!((x.parse::<f64>(), y.parse::<f64>()), (Ok(p), Ok(q)) if (p - q).abs() < 1e-4))
        };
        if text.lines().count() != again.lines().count() || text.lines().zip(again.lines()).any(|(a, b)| !same(a, b)) {
            let d: Vec<_> = text.lines().zip(again.lines()).filter(|(a, b)| !same(a, b)).take(3).collect();
            panic!("seed {seed}: the project opens differently: {d:#?}");
        }
        // Undone all the way and redone.
        for _ in 0..500 {
            app.editor.undo();
        }
        check_editor(&app.editor).unwrap_or_else(|e| panic!("seed {seed} undone: {e}"));
        for _ in 0..500 {
            app.editor.redo();
        }
        check_editor(&app.editor).unwrap_or_else(|e| panic!("seed {seed} redone: {e}"));
    }
}

/// Ctrl + / Ctrl -: a bigger interface only where the window holds all of it;
/// a window made too small for the scale chosen draws at the one that fits.
#[test]
fn interface_scale_only_where_it_fits() {
    assert_eq!((Tiephoid::scale_that_fits(1920, 1080), Tiephoid::scale_that_fits(2560, 1440), Tiephoid::scale_that_fits(3840, 2160)), (1, 2, 3));
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    app.frame(&mut c);
    app.apply(Action::SetScale(2));
    assert_eq!(app.scale, 1, "{}", app.status);
    assert!(app.status.contains("needs a window"), "{}", app.status);
    let mut big = Canvas::new(2400, 1400);
    app.frame(&mut big);
    app.apply(Action::SetScale(2));
    assert_eq!(app.scale, 2);
    app.frame(&mut c);
    assert_eq!((app.scale, app.ui_scale()), (2, 1), "kept as chosen, drawn at what fits");
}

/// Preferences: Apply keeps it open and says what changed; Cancel goes back
/// to the settings from when it opened, even after Apply. Half the window
/// each way at any scale where its pages fit, never past the window.
#[test]
fn preferences_cancel_goes_back_even_after_apply() {
    use super::prefs_dialog::PrefsDialog;
    let mut app = editor_app();
    let before = app.prefs.clone();
    app.prefs_dialog = Some(PrefsDialog::new(&app.prefs));
    let mut p = app.prefs.clone();
    p.undo_steps += 7;
    app.apply(Action::ApplyPrefs(Box::new(p), false));
    assert!(app.prefs_dialog.is_some(), "Apply stays open");
    assert_eq!(app.prefs.undo_steps, before.undo_steps + 7);
    assert!(app.status.contains("1 setting changed"), "{}", app.status);
    app.apply(Action::CancelPrefs);
    assert!(app.prefs_dialog.is_none());
    assert!(app.prefs == before, "back as it was");
    // Size: the same at 1x whatever was open before; inside the window always.
    let full = Rect::new(0, 0, 1920, 1080);
    assert_eq!(PrefsDialog::size(1, full), (960, 540));
    for s in 1..=4 {
        for (w, h) in [(1920, 1080), (1280, 720), (2560, 1440), (800, 500)] {
            let (bw, bh) = PrefsDialog::size(s, Rect::new(0, 0, w, h));
            assert!(bw <= w && bh <= h && bw >= (w / 2).min(w - 20 * s) && bh >= (h / 2).min(h - 20 * s), "{s}x in {w}x{h}: {bw}x{bh}");
        }
    }
    // Half the screen, not the window: in its own window as big as that
    // even when the main window is small; inside the window, never past it.
    let small = Rect::new(0, 0, 1100, 700);
    assert_eq!(PrefsDialog::size_on(1, small, Some((2560, 1440)), true), (1280, 720));
    assert_eq!(PrefsDialog::size_on(1, small, Some((2560, 1440)), false), (1080, 680));
    assert_eq!(PrefsDialog::size_on(1, full, Some((2560, 1440)), false), (1280, 720));
}

/// Preferences asks before Apply and OK, with what changes: Apply then stays
/// open, OK (Save and close) closes; Back changes nothing.
#[test]
fn preferences_ask_before_apply_and_ok() {
    use super::prefs_dialog::PrefsDialog;
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    let before = app.prefs.clone();
    let mut d = PrefsDialog::new(&app.prefs);
    d.draft.undo_steps += 5;
    app.prefs_dialog = Some(d);
    app.frame(&mut c);
    let at = |app: &mut Tiephoid, c: &mut Canvas, name: &str| {
        let r = widgets(app, c).into_iter().find(|w| w.0 == crate::ui::id(name)).unwrap_or_else(|| panic!("{name}")).1;
        (r.cx(), r.cy())
    };
    let p = at(&mut app, &mut c, "pref-apply");
    press(&mut app, &mut c, p, 0);
    assert!(app.prefs_dialog.as_ref().is_some_and(|d| d.asking()), "Apply asks first");
    assert!(app.prefs == before, "nothing applied yet");
    let p = at(&mut app, &mut c, "pref-confirm-back");
    press(&mut app, &mut c, p, 0);
    assert!(app.prefs_dialog.as_ref().is_some_and(|d| !d.asking()) && app.prefs == before, "Back changes nothing");
    let p = at(&mut app, &mut c, "pref-apply");
    press(&mut app, &mut c, p, 0);
    let p = at(&mut app, &mut c, "pref-confirm-yes");
    press(&mut app, &mut c, p, 0);
    assert!(app.prefs_dialog.as_ref().is_some_and(|d| !d.asking()), "Apply stays open");
    assert_eq!(app.prefs.undo_steps, before.undo_steps + 5);
    app.prefs_dialog.as_mut().unwrap().draft.undo_steps += 1;
    app.frame(&mut c);
    let p = at(&mut app, &mut c, "pref-ok");
    press(&mut app, &mut c, p, 0);
    assert!(app.prefs_dialog.as_ref().is_some_and(|d| d.asking()), "OK asks first");
    let p = at(&mut app, &mut c, "pref-confirm-yes");
    press(&mut app, &mut c, p, 0);
    assert!(app.prefs_dialog.is_none(), "Save and close closes");
    assert_eq!(app.prefs.undo_steps, before.undo_steps + 6);
    let lines = super::prefs_dialog::change_lines(&before, &app.prefs);
    assert!(lines.iter().any(|l| l.contains("undo") && l.contains(&(before.undo_steps + 6).to_string())), "{lines:?}");
}

/// Snapping reaches 16 px at first (saved settings at the old 8 px follow);
/// the distance picked beside the magnet is kept.
#[test]
fn snap_distance_default_and_choice() {
    use super::prefs::{Prefs, SNAP_DEFAULT};
    assert_eq!((Prefs::default().snap_px, SNAP_DEFAULT), (16, 16));
    assert_eq!(Prefs::from_text("keys.layout = 6\ntimeline.snap_px = 8\n").snap_px, 16);
    assert_eq!(Prefs::from_text("keys.layout = 7\ntimeline.snap_px = 8\n").snap_px, 8);
    assert_eq!(Prefs::from_text("keys.layout = 6\ntimeline.snap_px = 24\n").snap_px, 24);
    let mut c = Canvas::new(W, H);
    let mut app = editor_app();
    app.frame(&mut c);
    assert!(widgets(&mut app, &mut c).iter().any(|w| w.0 == crate::ui::id("tl-snap-px")), "the distance beside the magnet");
    app.editor.view.snap_px = 32.0;
    app.frame(&mut c);
    assert_eq!(app.prefs.snap_px, 32);
}

/// A saved project played in real time as the window does it: frames, how long they take
/// (the slowest too), and how many different pictures were shown each second.
/// TIEPHOID_BENCH_PROJECT=copy.tieproj [TIEPHOID_BENCH_WHISPER=model.bin: transcribed first]
/// cargo test --release bench_project -- --ignored --nocapture
#[test]
#[ignore]
#[cfg(windows)]
fn bench_project() {
    use crate::app::panels::PanelId;
    use std::time::{Duration, Instant};
    let Ok(path) = std::env::var("TIEPHOID_BENCH_PROJECT") else { return };
    let (w, h) = (1920, 1080);
    let mut app = Tiephoid::new(Vec::new());
    let mut show = crate::platform::win32::hidden_compositor(w, h).unwrap();
    app.on_gpu(Some("test".into()));
    app.home = None;
    app.open_path(std::path::Path::new(&path));
    app.home = None;
    app.ask = None;
    println!("{} | {} lines, {} clips", app.status, app.editor.captions.len(), app.editor.clips.len());
    app.on_event(Event::Resize);
    let mut c = Canvas::new(w, h);
    let mut play = |app: &mut Tiephoid, what: &str, from: f64, secs: f64| {
        app.editor.program.playing = false;
        app.editor.program.position = from;
        let t0 = Instant::now();
        while t0.elapsed().as_secs_f64() < 2.0 {
            let o = app.frame(&mut c);
            show(&c, &o.video);
            std::thread::sleep(Duration::from_millis(5));
        }
        app.editor.program.playing = true;
        let (t0, mut sec) = (Instant::now(), 0);
        let (mut n, mut ui, mut gl, mut worst, mut pics) = (0, 0.0f64, 0.0f64, 0.0f64, std::collections::HashSet::new());
        crate::platform::win32::on_redraw_timer(|| {
            let a = Instant::now();
            let o = app.frame(&mut c);
            let b = a.elapsed().as_secs_f64() * 1000.0;
            show(&c, &o.video);
            let all = a.elapsed().as_secs_f64() * 1000.0;
            pics.extend(o.video.iter().map(|v| v.frame.id));
            (n, ui, gl, worst) = (n + 1, ui + b, gl + all - b, worst.max(all));
            if t0.elapsed().as_secs() > sec {
                sec += 1;
                println!("{what}: sound {} at {:5.2} s, {n:3} frames, {:3} pictures, ui {:5.2} ms, card {:5.2} ms, worst {worst:5.1} ms", app.engine.as_ref().is_some_and(|e| e.0.position().is_some()), app.editor.program.position, pics.len(), ui / n as f64, gl / n as f64);
                (n, ui, gl, worst) = (0, 0.0, 0.0, 0.0);
                pics.clear();
            }
            t0.elapsed().as_secs_f64() < secs
        });
    };
    app.dock.show(PanelId::Inspector);
    play(&mut app, "no transcript", 0.0, 5.0);
    app.dock.show(PanelId::Transcript);
    app.session = true;
    play(&mut app, "transcript", 0.0, 12.0);
    // Back to a line in what was just played (after the run's first key frame).
    app.editor.go_to_caption(2);
    let t = app.editor.program.position;
    play(&mut app, "back to line 3", t, 10.0);
    if let Ok(m) = std::env::var("TIEPHOID_BENCH_WHISPER") {
        app.editor.clear_captions();
        voice_fit::set_pick(&whisper_models::pick_file(std::path::Path::new(&m), "en"));
        println!("{:?}", app.editor.start_speech());
        let t = Instant::now();
        play(&mut app, "while listening", 0.0, 8.0);
        while app.editor.speech.is_some() && t.elapsed().as_secs() < 120 {
            app.update_audio();
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("{} ({} lines, {:.0} s)", app.status, app.editor.captions.len(), t.elapsed().as_secs_f64());
        play(&mut app, "after listening", 0.0, 10.0);
    }
}

/// A newer version: a label in the status strip, nothing else; a click opens the window,
/// and then the label is gone. The tick in it is the setting. TIEPHOID_SHOT_UPDATE=<file.rgba>: pictures.
#[test]
fn a_newer_version_is_said_once_in_the_status_strip() {
    let mut app = editor_app();
    if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
        crate::ui::theme::set(&t);
    }
    let news = ["Transcript lines keep the channel they were heard on, and each can have a name of its own.", "The Transcript shows where the playhead is, and takes you back to it.", "Smoother playback: videos of 60 pictures a second show every picture."];
    app.updates = updates::Updates::answered(Ok(updates::Latest { version: (99, 0, 0), date: "5 January 2027".into(), news: news.map(String::from).to_vec() }));
    let mut c = Canvas::new(W, H);
    let shot = |c: &Canvas, end: &str| {
        if let Ok(p) = std::env::var("TIEPHOID_SHOT_UPDATE") {
            let b: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
            std::fs::write(format!("{p}{end}"), b).unwrap();
        }
    };
    let find = |app: &mut Tiephoid, c: &mut Canvas, name: &str| widgets(app, c).into_iter().find(|w| w.0 == crate::ui::id(name)).map(|w| w.1);
    let label = find(&mut app, &mut c, "status-update").expect("the label");
    assert!(app.modal.is_none(), "no window by itself");
    app.home = Some(home::Home::default());
    let on_home = find(&mut app, &mut c, "status-update");
    shot(&c, "h");
    assert!(on_home.is_some(), "on the home screen too");
    app.home = None;
    shot(&c, "0");
    press(&mut app, &mut c, (label.cx(), label.cy()), 0);
    app.frame(&mut c);
    shot(&c, "1");
    assert!(app.modal == Some(Modal::Updates));
    let tick = find(&mut app, &mut c, "upd-start").expect("the tick");
    press(&mut app, &mut c, (tick.x + 6, tick.cy()), 0);
    app.frame(&mut c);
    assert!(!app.prefs.update_check && app.modal.is_some());
    let x = find(&mut app, &mut c, "upd-close").expect("Close");
    press(&mut app, &mut c, (x.cx(), x.cy()), 0);
    app.frame(&mut c);
    assert!(app.modal.is_none() && find(&mut app, &mut c, "status-update").is_none(), "said once");
    // The check at start is off: the About row still checks, with one click.
    app.updates = Default::default();
    assert!(!app.prefs.update_check && app.updates.menu_label() == "Check for Updates...");
    app.apply(Action::CheckUpdates);
    assert!(app.updates.waiting() && app.modal == Some(Modal::Updates));
}
