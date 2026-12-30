// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid application: window chrome, docking workspace, menus, dialogs.

pub mod audio;
pub mod audiofx;
pub mod audiorepair;
pub mod beats;
pub mod captions;
#[cfg(test)]
mod click_test;
#[cfg(test)]
mod content_kit;
pub mod chapters;
pub mod colormatch;
pub mod loudness;
pub mod lut;
pub mod titles_tab;
pub mod track;
pub mod tracker;
mod compound;
mod tracking_panel;
pub mod areas_panel;
pub mod compose;
pub mod denoise;
pub mod speech_prep;
pub mod design;
pub mod designer;
pub mod home;
pub mod office;
pub mod passphrase;
pub mod browser;
pub mod dock;
pub mod editor;
pub mod encpick;
pub mod effects_panel;
pub mod export;
pub mod export_dialog;
pub mod pdf;
pub mod fades;
pub mod fxregion;
pub mod highlights;
pub mod holdmark;
pub mod shots;
pub mod import_dialog;
pub mod library;
pub mod menu;
pub mod multicam;
pub mod panels;
mod timeline_draw;
mod actions_apply;
pub mod prefs;
pub mod prefs_dialog;
mod prefs_socials;
pub mod proxy;
mod project_ops;
pub mod quiet;
pub mod ramp;
pub mod reframe;
pub mod install_dialog;
pub mod libstore;
pub mod merge;
pub mod team;
pub mod shelf;
pub mod team_dialog;
pub mod templates;
pub mod safe_write;
pub mod gpu_fx;
pub mod scenes;
pub mod stabilize;
pub mod social;
pub mod sounds;
pub mod sync;
mod timeline_popups;
pub mod transcript;
pub mod voice_people;
pub mod voice_train;
pub mod voice_fit;
pub mod job;
pub mod speech_join;
pub mod whisper_models;
pub mod transitions;
pub mod titles;
pub mod updates;
pub mod video;
pub mod videofx;
pub mod wavefx;

use crate::gfx::{font, rgb, with_alpha, Canvas, Rect};
use crate::platform::{App, Cursor, Event, FrameOutput, HitArea, Key, Mods};
use crate::ui::{id, id_n, Icon, Input, Metrics, Ui, UiState};
use browser::{BrowserResult, FileBrowser};
use dock::{Dock, DockLayout, DropShape, DropTarget, Place, Slot};
use editor::{default_enabled_list, Editor, Tool};
use prefs::{Cmd, Prefs};
use prefs_dialog::{PrefsDialog, PrefsResult};
use export_dialog::{ExportDialog, ExportUi};
use menu::{Action, MenuCtx, MenuState};
use panels::PanelId;
use project_ops::{Ask, ListResult, ListWindow, Then};
use std::path::PathBuf;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Modal {
    About,
    /// About > Check for Updates.
    Updates,
}

/// The least room (in 1x pixels) the whole interface needs: a bigger scale is
/// only used while the window has this much room at it.
pub(crate) const MIN_UI: (i32, i32) = (1100, 640);

pub struct Tiephoid {
    input: Input,
    ui: UiState,
    dpi_scale: f32,
    scale: i32,
    /// The largest scale the window holds the whole interface at (see `MIN_UI`).
    fit_scale: i32,
    auto_scale: bool,
    dock: Dock,
    menu: MenuState,
    editor: Editor,
    modal: Option<Modal>,
    updates: updates::Updates,
    browser: Option<FileBrowser>,
    export_dialog: Option<ExportDialog>,
    /// The Quiet times window (doesn't block the rest).
    quiet_win: Option<quiet::QuietWindow>,
    /// The Captions window (doesn't block the rest either).
    cc_win: Option<captions::CaptionsWindow>,
    /// Popups (Quiet times, Captions, Preferences, Export) in their own OS
    /// windows (Windows), with their own input; else drawn over the panels.
    pop_windows: bool,
    /// "Save layout as workstation": the name being typed, and an error.
    ws_prompt: Option<(crate::ui::textfield::TextField, String)>,
    /// The name box is for a template (the selection's text, the library it goes in).
    tpl_prompt: Option<(String, libstore::Scope)>,
    /// Help > Install Tiephoid...: the choices (and About > Licence, to read).
    install_dialog: Option<install_dialog::InstallDialog>,
    /// Music just imported: which to keep in a library (ticked), and which one.
    lib_prompt: Option<(Vec<(PathBuf, bool)>, libstore::Scope, i32)>,
    /// The first start, until Run portable or Install is chosen: the files to open
    /// and the session to start (nothing opens before).
    held_start: Option<(Vec<PathBuf>, Option<PathBuf>, bool)>,
    /// The first window's size asked of the system (it is only the dialog).
    compact_sent: Option<(i32, i32)>,
    /// The layout as last remembered (it comes back at the next start).
    last_dock: String,
    /// Bumped when a popup that is already open is opened again (its window comes to the front).
    popup_raise: std::collections::HashMap<u64, u32>,
    /// The support reminder was hidden for this session (its x).
    support_hidden: bool,
    /// What the Title designer asked for this frame (handled after drawing).
    designer_res: Option<designer::DesignerUi>,
    popup_io: std::collections::HashMap<u64, (Input, UiState)>,
    /// The Title designer window.
    designer: Option<designer::Designer>,
    /// The home screen (shown over the panels at start-up and from File > Home).
    home: Option<home::Home>,
    /// Effect favourites / quiet settings changed: saved once the mouse is let go.
    fx_dirty: bool,
    /// User preferences (saved to the settings folder) and their window.
    prefs: Prefs,
    prefs_dialog: Option<PrefsDialog>,
    /// An export running with its dialog hidden.
    export_bg: Option<Box<ExportDialog>>,
    /// When the exports now running started (for the done notice).
    export_since: Option<std::time::Instant>,
    /// A tooltip is waiting to show (keep drawing frames).
    tip_wait: bool,
    /// The common key (Preferences > Keyboard) is held: it works as Shift.
    common_held: bool,
    /// The key pressed last and still down.
    key_down: Option<Key>,
    /// A held key is being left alone: the characters it types too.
    mute_text: bool,
    /// Shift itself, as the last event had it (the common key adds to it).
    real_shift: bool,
    /// The window is full screen (follows `editor.fullscreen`), and since when.
    fullscreen_window: bool,
    fullscreen_since: std::time::Instant,
    /// A transition sound being listened to, and when it ends.
    sound_preview: Option<(audio::Engine, std::time::Instant)>,
    /// The Title designer's preview sound: its player, the designer's time last
    /// frame, and what it plays (sounds and length: a change starts it afresh).
    designer_sound: Option<(audio::Engine, f64, u64)>,
    /// Running playback engine and whether it serves the program (true) or
    /// the source monitor (false).
    engine: Option<(audio::Engine, bool)>,
    /// Sound while dragging the playhead: (engine, its sources' signature,
    /// last position scrubbed, when, when the drag last moved).
    scrub_engine: Option<(audio::Engine, u64, f64, std::time::Instant, std::time::Instant)>,
    audio_error_shown: bool,
    /// The sound clock between its steps: (last reported position, when it
    /// changed, last position given out), all in played time.
    audio_smooth: Option<SoundClock>,
    /// The position the sound last gave its transport (played time): when the
    /// transport is somewhere else, it jumped (a loop, +10 s) and the sound follows.
    audio_gave: Option<f64>,
    /// Name of the GPU renderer in use, if any.
    gpu_name: Option<String>,
    /// (program, source) playing state at the end of the previous frame.
    was_playing: (bool, bool),
    last_dir: PathBuf,
    status: String,
    quit: bool,
    /// The open project's file (None = not saved yet).
    project_path: Option<PathBuf>,
    /// The project as last saved / opened (unsaved changes = different now).
    saved_text: String,
    /// Cached unsaved-changes flag and when it was computed.
    dirty: (bool, Option<std::time::Instant>),
    /// Question dialog (save changes? / recover?).
    ask: Option<Ask>,
    /// The Finish dialog, open: its ticks (cut the areas, cut music past the end).
    finish_dlg: Option<[bool; 2]>,
    /// Working together: the project file as we know it, who else is on it.
    team: team::TeamState,
    /// The Team dialog (who is on the episode, work orders, notes).
    team_dialog: Option<team_dialog::TeamDialog>,
    /// What to do after the Save As browser saves (e.g. quit).
    after_save: Option<Then>,
    /// The window asked to close (handled at the next frame).
    close_requested: bool,
    /// Real session (autosave on); false in tests.
    session: bool,
    last_autosave: std::time::Instant,
    /// When the project's training list was last looked at.
    train_synced: std::time::Instant,
    autosaved_text: String,
    /// This run's id (autosaves and the crash marker use it).
    session_id: String,
    /// The open project's autosave file, once written.
    autosave_file: Option<PathBuf>,
    autosave_seq: u64,
    /// Replace media > Choose a file: the clip that gets the next imported file.
    replace_target: Option<u64>,
    /// An import being read in the background (folders, many files).
    import_job: Option<ImportJob>,
    /// Recent projects / autosaves window.
    list_window: Option<ListWindow>,
    /// Track options popup: its name field, the track it was opened for, delete armed.
    track_field: crate::ui::textfield::TextField,
    track_menu_for: Option<usize>,
    track_delete_armed: bool,
    /// Title bar layout of the last frame (window dragging), maximized state,
    /// and a window action the title bar asked for.
    bar_layout: menu::BarLayout,
    maximized: bool,
    window_cmd: Option<crate::platform::WindowCmd>,
}

impl Tiephoid {
    pub fn new(files: Vec<PathBuf>) -> Self {
        let mut app = Tiephoid {
            input: Input::default(),
            ui: UiState::default(),
            dpi_scale: 1.0,
            scale: 1,
            fit_scale: 4,
            auto_scale: true,
            // The layout last used (not in tests: they start from the default).
            dock: if cfg!(test) { Dock::default() } else { dock::last_layout().unwrap_or_default() },
            menu: MenuState::default(),
            editor: Editor::default(),
            modal: None,
            updates: Default::default(),
            browser: None,
            export_dialog: None,
            quiet_win: None,
            cc_win: None,
            pop_windows: crate::platform::popup_windows() && !cfg!(test),
            ws_prompt: None,
            tpl_prompt: None,
            install_dialog: None,
            lib_prompt: None,
            held_start: None,
            compact_sent: None,
            last_dock: String::new(),
            designer_res: None,
            support_hidden: false,
            popup_raise: Default::default(),
            popup_io: Default::default(),
            designer: None,
            home: None,
            fx_dirty: false,
            export_bg: None,
            export_since: None,
            tip_wait: false,
            common_held: false,
            key_down: None,
            mute_text: false,
            real_shift: false,
            fullscreen_window: false,
            fullscreen_since: std::time::Instant::now(),
            sound_preview: None,
            designer_sound: None,
            prefs: Prefs::load(),
            prefs_dialog: None,
            engine: None,
            scrub_engine: None,
            audio_error_shown: false,
            audio_smooth: None,
            audio_gave: None,
            gpu_name: None,
            was_playing: (false, false),
            last_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            status: "Ready".into(),
            quit: false,
            project_path: None,
            saved_text: String::new(),
            dirty: (false, None),
            ask: None,
            finish_dlg: None,
            team: team::TeamState::default(),
            team_dialog: None,
            after_save: None,
            close_requested: false,
            session: false,
            last_autosave: std::time::Instant::now(),
            train_synced: std::time::Instant::now(),
            autosaved_text: String::new(),
            session_id: String::new(),
            autosave_file: None,
            autosave_seq: 0,
            replace_target: None,
            import_job: None,
            list_window: None,
            track_field: Default::default(),
            track_menu_for: None,
            track_delete_armed: false,
            bar_layout: Default::default(),
            maximized: false,
            window_cmd: None,
        };
        app.apply_prefs(true);
        app.mark_saved();
        // A copy that isn't installed starts with its one window: Run portable
        // (straight away), Install / Update, or Cancel; nothing else opens before. (TIEPHOID_NO_WELCOME=1 skips it while developing.)
        let first = !cfg!(test) && !crate::platform::install::is_installed() && std::env::var_os("TIEPHOID_NO_WELCOME").is_none();
        if first {
            app.install_dialog = Some(install_dialog::InstallDialog::welcome());
            app.held_start = Some((files, None, false));
            return app;
        }
        app.open_start_files(files);
        app
    }

    /// The files Tiephoid was started with: a project (double-clicked
    /// .tieproj) opens, media files are imported; none, the home screen.
    fn open_start_files(&mut self, files: Vec<PathBuf>) {
        let app = self;
        let (projects, media): (Vec<PathBuf>, Vec<PathBuf>) = files.into_iter().partition(|p| browser::is_project(p));
        // Started without a project or media: the home screen.
        if projects.is_empty() && media.is_empty() {
            app.home = Some(home::Home::default());
        }
        if let Some(p) = projects.first() {
            app.open_path(p);
        }
        if !media.is_empty() {
            app.import_paths(&media, None);
        }
    }

    /// Run portable chosen at the first start: what was held back opens and the
    /// session starts.
    fn finish_first_start(&mut self) {
        if let Some((files, project, session)) = self.held_start.take() {
            self.open_start_files(files);
            if session {
                self.start_session(project);
            }
        }
    }

    /// A frame of the first start: only the choice, on the
    /// plain background (nothing of the editor behind it).
    fn first_start_frame(&mut self, canvas: &mut Canvas) -> FrameOutput {
        let th = crate::ui::theme::current();
        let m = Metrics::new(self.scale);
        self.ui.cursor = Cursor::Arrow;
        self.ui.caret_shown = false;
        self.ui.ring.new_frame();
        if std::mem::take(&mut self.close_requested) {
            self.quit = true;
        }
        let (res, cursor) = {
            let mut ui = Ui { c: canvas, inp: &self.input, st: &mut self.ui, th, m, blocked: false };
            let res = self.install_dialog.as_mut().map(|d| d.draw(&mut ui));
            ui.draw_tip();
            if self.input.released[0] {
                ui.st.active = 0;
            }
            (res, ui.st.cursor)
        };
        let busy = self.install_dialog.as_ref().is_some_and(|d| d.busy());
        let mut window = None;
        if let Some(d) = self.install_dialog.as_ref() {
            // The window is just the dialog: its size for the page shown, and its
            // title bar the part that drags the window.
            let bar_h = if crate::platform::custom_title_bar() { m.menu_h } else { 0 };
            let want = d.wanted_size(m.s, bar_h);
            if self.compact_sent != Some(want) {
                self.compact_sent = Some(want);
                window = Some(crate::platform::WindowCmd::Compact(Some(want)));
            }
            if let Some((h, buttons_x)) = d.caption {
                self.bar_layout = menu::BarLayout { menus_end: 0, buttons_x, height: h };
            }
        }
        match res {
            Some(install_dialog::InstallUi::Quit) | Some(install_dialog::InstallUi::Closed) => self.quit = true,
            Some(install_dialog::InstallUi::Minimize) => window = Some(crate::platform::WindowCmd::Minimize),
            Some(install_dialog::InstallUi::RunPortable) => {
                // The editor's own window again.
                window = Some(crate::platform::WindowCmd::Compact(None));
                self.compact_sent = None;
                // Portable: its settings and data beside it (a read-only drive: the user folder).
                if let Err(e) = crate::platform::install::run_here_portable() {
                    self.status = format!("Running portable with your settings in your user folder ({e})");
                }
                self.install_dialog = None;
                self.prefs = Prefs::load();
                self.apply_prefs(true);
                self.finish_first_start();
            }
            Some(install_dialog::InstallUi::StartInstalled(exe)) => {
                let _ = std::process::Command::new(&exe).spawn(); // the installed copy starts; this one closes either way
                self.quit = true;
            }
            _ => {}
        }
        FrameOutput { cursor, quit: self.quit, animate: busy, window, wake_ms: crate::ui::textfield::caret_wake(&self.ui), ..Default::default() }
    }

    /// Put the preferences into effect. `startup` also sets the "at start"
    /// defaults (snapping, follow, volume, loop).
    fn apply_prefs(&mut self, startup: bool) {
        let p = self.prefs.clone();
        // The speech model picked (Preferences > Training), and models where older
        // versions kept them moved to the models folder in the settings.
        voice_fit::set_pick(&p.speech_model);
        // (Not in tests: the speech tests put their own model in the settings folder.)
        if startup && !cfg!(test) {
            if let Some(models) = voice_fit::models_dir() {
                // (From where older versions kept them: the settings folder, beside the program.)
                let n: usize = voice_fit::old_model_places().iter().map(|from| voice_fit::gather_models(from, &models)).sum();
                if n > 0 {
                    self.status = format!("{n} speech model(s) moved to {}", models.display());
                }
            }
        }
        // The tools are on the timeline bar now: the layout from before hides the
        // Tools panel once (View > Tools brings it back).
        if startup && !cfg!(test) && !p.tools_on_bar {
            self.dock.hide(PanelId::Tools);
            dock::remember_last(&self.dock);
            self.prefs.tools_on_bar = true;
            self.save_prefs();
        }
        // The tool tiles show the keys as bound now.
        self.editor.tool_keys = [
            (Tool::Select, Cmd::ToolSelect),
            (Tool::Razor, Cmd::ToolRazor),
            (Tool::Ripple, Cmd::ToolRipple),
            (Tool::Slip, Cmd::ToolSlip),
            (Tool::Area, Cmd::ToolArea),
            (Tool::Suggest, Cmd::ToolSuggest),
            (Tool::Duck, Cmd::ToolDuck),
            (Tool::Highlight, Cmd::ToolHighlight),
            (Tool::Shot, Cmd::ToolSocial),
            (Tool::Speed, Cmd::ToolSpeed),
            (Tool::Keyframe, Cmd::ToolKeyframe),
            (Tool::Crop, Cmd::ToolCrop),
            (Tool::Marker, Cmd::ToolMarker),
        ]
        .into_iter()
        .map(|(t, c)| (t, p.keys.hint(c)))
        .collect();
        self.editor.cmd_keys = prefs::CMDS.iter().map(|i| (i.cmd, p.keys.hint(i.cmd))).collect();
        crate::platform::audio_out::set_device(&p.audio_device);
        crate::ui::theme::set(&p.theme);
        office::set_root(&p.offices_dir);
        // A shared offices folder: your own file in its Users folder (on a
        // thread: the other computer may be slow to answer).
        if !p.user_name.trim().is_empty() {
            let name = p.user_name.clone();
            std::thread::spawn(move || {
                if office::root_is_shared() {
                    let _ = office::sign_in(&name);
                }
            });
        }
        if p.ui_scale == 0 {
            self.auto_scale = true;
            self.scale = self.auto_scale_value();
        } else {
            self.auto_scale = false;
            self.scale = p.ui_scale as i32;
        }
        let ed = &mut self.editor;
        ed.undo_limit = p.undo_steps;
        ed.view = editor::ViewPrefs {
            invert_h: p.invert_scroll_h,
            invert_v: p.invert_scroll_v,
            scroll_speed: [0.5, 1.0, 2.0][(p.scroll_speed as usize).min(2)],
            snap_px: p.snap_px as f64,
            filmstrips: p.filmstrips,
            waveforms: p.waveforms,
            wave_fx: p.wave_fx,
            row_scale: [0.75, 1.0, 1.4][(p.row_size as usize).min(2)],
            track_ids: p.track_ids,
        };
        crate::platform::hwdec::set_enabled(p.hw_decode);
        crate::platform::set_hw_encode(p.hw_encode);
        gpu_fx::set_enabled(p.gpu_effects);
        crate::media::LIGHT_PREVIEW.store(p.light_preview, std::sync::atomic::Ordering::Relaxed);
        crate::gfx::font::set_smooth(p.smooth_text);
        ed.tools_flow = p.tools_flow;
        ed.fade_preset = fades::FadePreset { fade_in: p.fade_in, fade_out: p.fade_out, curve: p.fade_curve };
        ed.add_ask = p.import_ask;
        ed.add_all_audio = p.import_all_audio;
        ed.quiet.settings = quiet::QuietSettings { threshold_db: p.quiet_threshold, keep_around: p.quiet_keep, min_speech: p.quiet_min_speech, min_quiet: p.quiet_min_quiet };
        ed.smooth = quiet::SmoothCuts { enabled: p.smooth_cuts, kind: p.smooth_kind.clone(), dur: p.smooth_dur, sound: p.smooth_sound.clone(), sound_db: p.tr_sound_db, ..Default::default() };
        ed.fav_fx = p.fav_fx.clone();
        ed.tr_dur = p.tr_dur;
        ed.hold_secs = p.hold_secs;
        ed.ramp_secs = p.ramp_secs;
        ed.ramp_slow = p.ramp_slow;
        ed.zone_db = p.zone_db;
        // Preview quality menu drives whether proxies play: Source (0) always
        // uses the files; a picked height uses proxies when Preferences allow.
        ed.proxy_hw = p.hw_encode;
        ed.proxy_cap_gb = p.proxy_cap_gb;
        crate::media::scancache::set_cap_bytes((p.cache_cap_gb as f64 * 1e9) as u64);
        if ed.preview_size == 0 {
            ed.video.use_proxies = false;
        } else {
            ed.video.use_proxies = p.use_proxies;
            if p.use_proxies {
                proxy::set_height(ed.preview_size);
            }
        }
        ed.lib.zoom = p.lib_zoom;
        captions::set_word_lists(captions::WordLists { foul: p.foul_words.clone(), fine: p.fine_words.clone(), retake: p.retake_phrases.clone(), filler: p.filler_words.clone() });
        ed.voice_people = p.voice_people.clone();
        ed.voice_channels = p.voice_channels.clone();
        voice_people::apply_channel_people_to_tracks(&mut ed.tracks, &p.voice_people, &p.voice_channels);
        if startup {
            // Captions on the picture start hidden (the CC button or Subtitles shows them).
            ed.cap_show = dock::current_name(&self.dock).is_some_and(|n| n == "Subtitles");
            ed.cap_timeline = p.cap_timeline;
            ed.area_timeline = p.area_timeline;
            ed.hl_timeline = p.hl_timeline;
            ed.shot_timeline = p.shot_timeline;
            ed.snapping = p.snap_default;
            ed.follow = p.follow_default;
            ed.volume = p.volume as f32 / 100.0;
            ed.volume_default = ed.volume;
            ed.program.looping = p.loop_default;
        }
    }

    /// Effect favourites, transition length, quiet settings and smooth cuts
    /// from the editor into the preferences (and the settings file).
    fn save_fx_prefs(&mut self) {
        let ed = &self.editor;
        let p = &mut self.prefs;
        let q = ed.quiet.settings;
        (p.quiet_threshold, p.quiet_keep, p.quiet_min_speech, p.quiet_min_quiet) = (q.threshold_db, q.keep_around, q.min_speech, q.min_quiet);
        (p.smooth_cuts, p.smooth_kind, p.smooth_dur) = (ed.smooth.enabled, ed.smooth.kind.clone(), ed.smooth.dur);
        p.smooth_sound = ed.smooth.sound.clone();
        p.tr_sound_db = ed.smooth.sound_db;
        p.fav_fx = ed.fav_fx.clone();
        p.tr_dur = ed.tr_dur;
        p.tools_flow = ed.tools_flow;
        p.lib_zoom = ed.lib.zoom;
        (p.fade_in, p.fade_out, p.fade_curve) = (ed.fade_preset.fade_in, ed.fade_preset.fade_out, ed.fade_preset.curve);
        self.save_prefs();
    }

    /// Save the interface scale chosen from the menu into the preferences.
    /// Writes the settings; a failure is shown in the status bar instead of passing unseen.
    pub(super) fn save_prefs(&mut self) {
        save_prefs_into(&self.prefs, &mut self.status);
    }

    /// The scale drawn at: the one chosen, or smaller while the window is too
    /// small to hold the interface at it.
    fn ui_scale(&self) -> i32 {
        self.scale.min(self.fit_scale).max(1)
    }

    /// The largest scale at which a `w` x `h` window still holds `MIN_UI`.
    fn scale_that_fits(w: i32, h: i32) -> i32 {
        (1..=4).rev().find(|k| w >= MIN_UI.0 * k && h >= MIN_UI.1 * k).unwrap_or(1)
    }

    /// Preferences closed without OK (Cancel, Esc, its X): the settings as
    /// they were when it opened, even if Apply changed them since.
    fn cancel_prefs(&mut self) {
        let Some(d) = self.prefs_dialog.take() else { return };
        if let Some(p) = d.reverted(&self.prefs) {
            self.prefs = p;
            self.apply_prefs(false);
            self.status = match self.prefs.save() {
                Ok(_) => "Preferences back as they were when opened".into(),
                Err(e) => format!("Preferences back as they were, but could not be saved: {e}"),
            };
        }
    }

    fn remember_scale(&mut self) {
        self.prefs.ui_scale = if self.auto_scale { 0 } else { self.scale.clamp(1, 4) as u8 };
        self.save_prefs();
    }

    /// The transport the playback keys drive (the focused monitor) and its length.
    fn transport(&mut self) -> (&mut editor::Transport, f64) {
        if self.focused_is_source() {
            let d = self.editor.source_duration;
            (&mut self.editor.source, d)
        } else {
            let d = self.editor.program_duration();
            (&mut self.editor.program, d)
        }
    }

    /// Timeline zoom by `f` keeping the middle of the view in place.
    fn zoom_by(&mut self, f: f64) {
        let s = self.ui_scale() as f64;
        let ed = &mut self.editor;
        let w = ed.lanes_w.max(1) as f64;
        let mid = ed.scroll + w / 2.0 / (ed.zoom * s);
        ed.zoom = (ed.zoom * f).clamp(0.5, 4000.0);
        ed.scroll = (mid - w / 2.0 / (ed.zoom * s)).max(0.0);
    }

    /// Run a keyboard command (from the key map).
    /// A tool's key (with `alt`, its Shift variant's); pressed again, the
    /// tool's job at the playhead.
    fn pick_tool_key(&mut self, actions: &mut Vec<Action>, t: Tool, alt: bool) {
        let mut more = Vec::new();
        panels::pick_tool_as(&mut self.editor, t, alt, &mut more);
        for a in more {
            match a {
                Action::Notify(m) => self.status = m,
                a => actions.push(a),
            }
        }
    }

    fn run_command(&mut self, cmd: Cmd, actions: &mut Vec<Action>) {
        let fps = self.editor.fps;
        let step = |me: &mut Self, frames: f64| {
            let (tr, d) = me.transport();
            Editor::step(tr, frames, fps, d);
        };
        let tool = |me: &mut Self, actions: &mut Vec<Action>, t: Tool| me.pick_tool_key(actions, t, false);
        let tool_alt = |me: &mut Self, actions: &mut Vec<Action>, t: Tool| me.pick_tool_key(actions, t, true);
        match cmd {
            Cmd::PlayPause => {
                let (tr, d) = self.transport();
                Editor::toggle_play(tr, d);
            }
            Cmd::ShuttleBack | Cmd::ShuttleForward => {
                let (tr, d) = self.transport();
                let m = Editor::shuttle(tr, if cmd == Cmd::ShuttleBack { -1.0 } else { 1.0 }, d);
                if !m.is_empty() {
                    self.status = m;
                }
            }
            Cmd::StepBack => step(self, -1.0),
            Cmd::StepForward => step(self, 1.0),
            Cmd::Back10 => step(self, -10.0 * fps),
            Cmd::Forward10 => step(self, 10.0 * fps),
            Cmd::Back30 => step(self, -30.0 * fps),
            Cmd::Back10Frames => step(self, -10.0),
            Cmd::Forward10Frames => step(self, 10.0),
            Cmd::GoIn => actions.push(Action::GoIn),
            Cmd::GoOut => actions.push(Action::GoOut),
            Cmd::Forward30 => step(self, 30.0 * fps),
            Cmd::GoStart | Cmd::GoEnd => {
                let (tr, d) = self.transport();
                tr.playing = false;
                tr.position = if cmd == Cmd::GoStart { 0.0 } else { d };
            }
            Cmd::PrevEdge | Cmd::NextEdge | Cmd::PrevMarker | Cmd::NextMarker => {
                self.timeline_worked();
                let t = self.editor.program.position;
                let to = match cmd {
                    Cmd::PrevEdge => self.editor.edge_near(t, false),
                    Cmd::NextEdge => self.editor.edge_near(t, true),
                    Cmd::PrevMarker => self.editor.marker_near(t, false),
                    _ => self.editor.marker_near(t, true),
                };
                if let Some(to) = to {
                    self.editor.program.playing = false;
                    self.editor.program.position = to;
                }
            }
            Cmd::MarkIn => actions.push(Action::MarkIn),
            Cmd::MarkOut => actions.push(Action::MarkOut),
            Cmd::ClearInOut => actions.push(Action::ClearInOut),
            Cmd::InsertRange => actions.push(Action::PlaceRange(false)),
            Cmd::OverwriteRange => actions.push(Action::PlaceRange(true)),
            Cmd::Loop => actions.push(Action::ToggleLoop),
            Cmd::Mute => actions.push(Action::ToggleMute),
            Cmd::Split => actions.push(Action::Split),
            Cmd::Delete => actions.push(Action::Delete),
            Cmd::RippleDelete => actions.push(Action::RippleDelete),
            Cmd::Undo => actions.push(Action::Undo),
            Cmd::Redo => actions.push(Action::Redo),
            Cmd::Cut => actions.push(Action::Cut),
            Cmd::Copy => actions.push(Action::Copy),
            Cmd::Paste => actions.push(Action::Paste),
            Cmd::Duplicate => actions.push(Action::Duplicate),
            Cmd::SelectAll => actions.push(Action::SelectAll),
            Cmd::Link => actions.push(Action::Link),
            Cmd::Unlink => actions.push(Action::Unlink),
            Cmd::AddMarker => actions.push(Action::AddMarker),
            Cmd::AddChapter => actions.push(Action::AddChapter),
            Cmd::KeyframeHere => actions.push(Action::KeyframeHere),
            Cmd::ToolSelect => tool(self, actions, Tool::Select),
            Cmd::ToolRazor => tool(self, actions, Tool::Razor),
            // (The Ripple trim tool is gone: Alt+drag ripples. Suggest cut is Cut area's Shift variant.)
            Cmd::ToolRipple => tool(self, actions, Tool::Select),
            Cmd::ToolSlip => tool(self, actions, Tool::Slip),
            Cmd::ToolDuck => tool(self, actions, Tool::Duck),
            Cmd::ToolHighlight => tool(self, actions, Tool::Highlight),
            Cmd::ToolSocial => tool(self, actions, Tool::Shot),
            Cmd::Highlight => actions.push(Action::HighlightAround),
            Cmd::Fullscreen => {
                let src = self.focused_is_source();
                self.editor.fullscreen = if self.editor.fullscreen.is_some() { None } else { Some(!src) };
            }
            Cmd::ToolArea => tool(self, actions, Tool::Area),
            Cmd::ToolSuggest => tool_alt(self, actions, Tool::Area),
            Cmd::ToolSpeed => tool(self, actions, Tool::Speed),
            Cmd::ToolKeyframe => tool(self, actions, Tool::Keyframe),
            Cmd::ToolCrop => tool(self, actions, Tool::Crop),
            Cmd::ToolMarker => tool(self, actions, Tool::Marker),
            // Shift+G: the Marker tool's Chapter variant; pressed again, a chapter at the playhead.
            Cmd::ToolChapter => tool_alt(self, actions, Tool::Marker),
            Cmd::QuietTimes => actions.push(Action::OpenQuiet),
            Cmd::Transcribe => actions.push(Action::Transcribe),
            Cmd::Finish => actions.push(Action::Finish),
            Cmd::CutFillers => actions.push(Action::CutFillers),
            Cmd::DuckUnderVoices => self.status = self.editor.duck_under_voices(),
            Cmd::SaveTemplate => actions.push(Action::SaveTemplate),
            Cmd::MatchColours => actions.push(Action::MatchColours),
            Cmd::MakeMulticam => actions.push(Action::MakeMulticam),
            Cmd::ReframeVertical => actions.push(Action::ReframeVertical),
            Cmd::AdjustmentLayer => actions.push(Action::AdjustmentLayer),
            Cmd::TrackShape => actions.push(Action::TrackShape),
            Cmd::FollowUnder => actions.push(Action::FollowUnder),
            Cmd::SwitchSubject => actions.push(Action::SwitchSubject),
            Cmd::Angle1 => actions.push(Action::MulticamAngle(0)),
            Cmd::Angle2 => actions.push(Action::MulticamAngle(1)),
            Cmd::Angle3 => actions.push(Action::MulticamAngle(2)),
            Cmd::Angle4 => actions.push(Action::MulticamAngle(3)),
            Cmd::MulticamView => {
                self.editor.multicam_view = !self.editor.multicam_view;
                self.status = if self.editor.multicam_view { "Multicam view: every angle at once".into() } else { "Multicam view off: the cut as it plays".into() };
            }
            Cmd::RampSlow | Cmd::RampNormal | Cmd::RampFast | Cmd::SpeedZone => {
                // The selected clip under the playhead, else the top video clip there, else any.
                let ed = &self.editor;
                let t = ed.program.position;
                let under = |c: &&crate::app::editor::Clip| c.start < t && t < c.end();
                let pick = ed
                    .clips
                    .iter()
                    .filter(under)
                    .find(|c| ed.selected.contains(&c.id))
                    .or_else(|| ed.clips.iter().filter(under).filter(|c| c.kind == crate::app::editor::TrackKind::Video).min_by_key(|c| c.track))
                    .or_else(|| ed.clips.iter().find(under))
                    .map(|c| c.id);
                let to = match cmd {
                    Cmd::RampSlow => ed.ramp_slow,
                    Cmd::RampNormal => 1.0,
                    _ => 2.0,
                };
                let len = ed.ramp_secs;
                self.status = match pick {
                    Some(id) if cmd == Cmd::SpeedZone => self.editor.add_speed_zone(id, t),
                    Some(id) => self.editor.speed_ramp(id, t, to, len),
                    None => "Put the playhead inside the clip where the speed ramp should start".into(),
                };
            }
            Cmd::MarkBeats => {
                let ed = &self.editor;
                let pick = ed.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Audio && ed.selected.contains(&c.id)).map(|c| c.id);
                self.status = match pick {
                    Some(id) => self.editor.mark_beats(id),
                    None => "Select a music clip to mark its beats".into(),
                };
            }
            Cmd::HoldLastFrame => {
                // The selected video clip, else the top one under the playhead.
                let ed = &self.editor;
                let pick = ed.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video && ed.selected.contains(&c.id)).max_by(|a, b| a.end().total_cmp(&b.end())).map(|c| c.id).or_else(|| {
                    let t = ed.program.position;
                    ed.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video && c.start <= t && t < c.end()).min_by_key(|c| c.track).map(|c| c.id)
                });
                self.status = match pick {
                    Some(id) => {
                        let secs = self.editor.hold_secs;
                        self.editor.hold_last_frame(id, secs)
                    }
                    None => "Select a video clip (or put the playhead over one) to hold its last frame".into(),
                };
            }
            Cmd::ZoomIn => self.zoom_by(1.5),
            Cmd::ZoomOut => self.zoom_by(1.0 / 1.5),
            Cmd::ZoomFit => {
                let ui_s = self.ui_scale();
                let ed = &mut self.editor;
                // (In view time: the timeline is stretched where speed zones play.)
                let end = ed.time_warp().d(ed.content_end()).max(1.0);
                ed.zoom = (ed.lanes_w.max(1) as f64 / (end * 1.03) / ui_s as f64).clamp(0.5, 4000.0);
                ed.scroll = 0.0;
            }
            Cmd::ToggleSnapping => actions.push(Action::ToggleSnapping),
            Cmd::ToggleFollow => actions.push(Action::ToggleFollow),
            Cmd::NewProject => actions.push(Action::NewProject),
            Cmd::OpenProject => actions.push(Action::OpenProject),
            Cmd::Save => actions.push(Action::Save),
            Cmd::SaveAs => actions.push(Action::SaveAs),
            Cmd::Import => actions.push(Action::ImportMedia),
            Cmd::Export => actions.push(Action::Export),
            Cmd::Preferences => actions.push(Action::Preferences),
            Cmd::Quit => actions.push(Action::Exit),
            Cmd::ScaleUp => actions.push(Action::SetScale(self.ui_scale() + 1)),
            Cmd::ScaleDown => actions.push(Action::SetScale(self.ui_scale() - 1)),
            Cmd::About => actions.push(Action::About),
            Cmd::Shortcuts => actions.push(Action::Shortcuts),
        }
    }

    /// Probe files; files with several audio streams open the stream
    /// selection dialog, others are added straight away. `drop_at` places
    /// the result on the timeline at that window position.
    fn import_paths(&mut self, paths: &[PathBuf], drop_at: Option<(i32, i32)>) {
        // Templates go onto the timeline at the playhead (not into the media pool).
        let (tpls, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().cloned().partition(|p| templates::is_template(p));
        for p in &tpls {
            let at = self.editor.program.position;
            self.status = match crate::app::safe_write::read_text_limited(p, crate::app::safe_write::MAX_PROJECT_BYTES) {
                Ok(text) => self.editor.insert_template(&text, at).unwrap_or_else(|e| e),
                Err(e) => format!("Couldn't read the template: {e}"),
            };
        }
        if paths.is_empty() {
            return;
        }
        // Folders and many files are read in the background (a progress line in the
        // status bar); a few files straight away. Either way a damaged file that
        // crashes its reader is only reported.
        if paths.len() > IMPORT_NOW_MAX || paths.iter().any(|p| p.is_dir()) {
            self.import_job = Some(ImportJob::start(paths, drop_at));
            self.status = "Reading the files to import...".into();
            return;
        }
        let read = read_import(&paths, &ImportProgress::default());
        self.import_read(read, drop_at);
    }

    /// The files of an import read: into the library (or the errors reported).
    fn import_read(&mut self, read: ImportRead, drop_at: Option<(i32, i32)>) {
        let ImportRead { infos, errors, truncated, last_dir } = read;
        if let Some(d) = last_dir {
            self.last_dir = d;
        }
        // What didn't come in, said after what did.
        let note = match errors.first() {
            Some(e) if errors.len() > 1 => Some(format!("{} files couldn't be read - {e}", errors.len())),
            Some(e) => Some(format!("couldn't read {e}")),
            None if truncated => Some(format!("only the first {IMPORT_MAX} files were imported")),
            None => None,
        };
        if infos.is_empty() {
            if let Some(n) = note {
                self.status = format!("Import failed - {n}");
            }
            return;
        }
        let all = self.prefs.import_all_audio;
        // Import fills the library; which audio tracks to use is asked when a
        // file goes onto the timeline (the audio track picker).
        let items = infos
            .into_iter()
            .map(|(info, folder)| import_dialog::Pending { enabled: default_enabled_list(&info, all, &self.prefs.import_tracks), info, folder })
            .collect();
        self.finish_import(items, drop_at);
        if let Some(n) = note {
            self.status = format!("{} - {n}", self.status);
        }
    }

    fn finish_import(&mut self, items: Vec<import_dialog::Pending>, drop_at: Option<(i32, i32)>) {
        let mut ids = Vec::new();
        for it in items {
            let id = self.editor.add_media(it.info, it.enabled);
            if let Some(f) = it.folder {
                if let Some(m) = self.editor.media.iter_mut().find(|m| m.id == id) {
                    m.folder = Some(f);
                }
            }
            ids.push(id);
        }
        if let Some(last) = ids.last() {
            self.editor.select_media(*last);
        }
        self.status = match ids.len() {
            1 => format!("Imported {}", self.editor.media_item(ids[0]).map(|m| m.info.file_name()).unwrap_or_default()),
            n => format!("Imported {n} files"),
        };
        // A heavy file this PC can't decode on its graphics card: say how to keep editing smooth.
        if let Some(n) = ids.iter().filter_map(|i| self.editor.media_item(*i)).find_map(|m| encpick::import_note(&m.info, self.prefs.hw_decode).map(|n| (m.info.file_name(), n))) {
            self.status = format!("{} - {}: {}", self.status, n.0, n.1);
        }
        // Replace media > Choose a file: the clip plays the file just imported.
        if let (Some(cid), Some(&m)) = (self.replace_target.take(), ids.first()) {
            self.status = self.editor.replace_media(cid, m).unwrap_or_else(|e| e);
            return;
        }
        if let Some((x, y)) = drop_at {
            self.editor.dropped = Some((ids, x, y));
        }
    }

    /// Start/stop/restart the playback engine to match the transports, and
    /// drive the playhead from the audio clock while playing.
    /// Only one preview plays at a time, and only while its tab is visible:
    /// starting one transport stops the other; hiding a monitor stops it.
    fn enforce_exclusive_playback(&mut self) {
        let dock = &self.dock;
        let visible = |p: PanelId| dock.find(p).map(|s| dock.field(s).active_panel() == Some(p)).unwrap_or(false);
        let (mut pgm_vis, trk_vis) = (visible(PanelId::TimelinePreview), visible(PanelId::Tracking));
        let on_trk = dock.field(dock.focus).active_panel() == Some(PanelId::Tracking);
        // The timeline starts to play behind the Media Preview: its own preview comes in front.
        if self.editor.program.playing && !self.was_playing.0 && !trk_vis && !pgm_vis {
            pgm_vis = self.dock.preview_the_timeline();
        }
        let src_vis = self.dock.find(PanelId::MediaPreview).is_some_and(|s| self.dock.field(s).active_panel() == Some(PanelId::MediaPreview));
        let ed = &mut self.editor;
        // The transport that just started wins.
        if ed.program.playing && !self.was_playing.0 {
            ed.source.playing = false;
        } else if ed.source.playing && !self.was_playing.1 {
            ed.program.playing = false;
        }
        if ed.program.playing && !pgm_vis && !trk_vis {
            ed.program.playing = false;
            self.status = "Playback stopped - Timeline Preview is not visible".into();
        }
        // Watched in Subject / tracking, it plays that panel's range. (With both
        // in view: when the panel was the last one used.)
        ed.play_window = if ed.program.playing && trk_vis && (on_trk || !pgm_vis) && ed.listen_stop.is_none() { ed.track_play_window() } else { None };
        if let Some((a, z)) = ed.play_window {
            if ed.cut_ranges().iter().any(|c| c.0 <= a + 1e-6 && c.1 >= z - 1e-6) {
                ed.program.playing = false;
                self.status = "Nothing to play: this range is flagged to be cut out. Open its flag on the timeline to play it".into();
            }
        }
        if ed.source.playing && !src_vis {
            ed.source.playing = false;
            self.status = "Playback stopped - Media Preview is not visible".into();
        }
        // A Listen (Fades box) stops by itself.
        if let Some(t) = ed.listen_stop {
            if !ed.program.playing || ed.program.position >= t {
                ed.program.playing = false;
                ed.listen_stop = None;
                if let Some(p) = ed.listen_return.take() {
                    ed.program.position = p;
                }
            }
        }
        self.was_playing = (ed.program.playing, ed.source.playing);
    }

    fn update_audio(&mut self) {
        if self.engine.is_none() {
            self.audio_smooth = None;
        }
        if let Some(m) = self.editor.notice.take() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_loudness() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_quiet() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_track() {
            self.status = m;
        }
        // Markers and areas made this frame get their numbers.
        self.editor.ensure_mark_ids();
        if let Some(m) = self.editor.poll_reframe() {
            self.status = m;
        }
        // A background import read: into the library.
        if let Some(job) = self.import_job.as_mut() {
            if job.handle.as_ref().is_none_or(|h| h.is_finished()) {
                let read = job.handle.take().and_then(|h| h.join().ok()).unwrap_or_default();
                let drop_at = job.drop_at;
                self.import_job = None;
                self.import_read(read, drop_at);
            } else {
                self.status = job.line();
            }
        }
        self.updates.poll();
        if let Some(m) = self.editor.poll_color_match() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_scenes() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_stabilize() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_sync() {
            self.status = m;
        }
        if let Some(m) = self.editor.poll_speech() {
            self.status = m;
        }
        // A Whisper download done: kept (checked) and picked, or why not.
        let dl_done = self.editor.whisper_dl.as_ref().and_then(|d| job::finished(&d.rx).map(|r| (d.id, r.unwrap_or_else(|| Err(job::stopped("The download"))))));
        if let Some((id, r)) = dl_done {
            self.editor.whisper_dl = None;
            let name = whisper_models::size(id).map_or("", |s| s.name);
            match r {
                Ok(()) => {
                    let lang = if self.editor.whisper_lang.is_empty() { "en".to_string() } else { self.editor.whisper_lang.clone() };
                    if let Some(s) = whisper_models::size(id) {
                        self.apply(Action::PickSpeechModel(whisper_models::pick_size(s, &lang)));
                    }
                    self.status = format!("Whisper {name} downloaded and checked: Transcribe uses it now");
                }
                Err(e) => self.status = format!("Whisper {name} wasn't downloaded: {e}"),
            }
        }
        if let Some(m) = self.editor.poll_proxies() {
            self.status = m;
        }
        // Preferences asked for a file (Training: the recording or its
        // transcription) or a folder (General: the offices folder).
        if let Some(k) = self.prefs_dialog.as_mut().and_then(|d| d.browse.take()) {
            let start = match k {
                2 => Some(std::path::PathBuf::from(&self.prefs_dialog.as_ref().map_or(String::new(), |d| d.draft.offices_dir.clone()))).filter(|p| p.is_dir()).or_else(office::root).unwrap_or_else(|| self.last_dir.clone()),
                _ => self.last_dir.clone(),
            };
            let mut b = FileBrowser::open_with_ext(start, match k {
                0 => "media",
                1 => "srt",
                _ => "folder",
            });
            b.for_training = Some(k);
            self.browser = Some(b);
        }
        if let Some(d) = self.prefs_dialog.as_mut().filter(|d| d.proxies_cleared) {
            d.proxies_cleared = false;
            let n = proxy::usage().0;
            self.ask = Some(project_ops::Ask::Delete { what: format!("all {n} proxy file(s) on this PC (they can be made again, which takes a while)"), then: Box::new(Action::DeleteAllProxies) });
        }
        // A listened-to sound stops (and its output closes) when it's over.
        if self.sound_preview.as_ref().is_some_and(|(_, end)| std::time::Instant::now() >= *end) {
            self.sound_preview = None;
        }
        let ed = &mut self.editor;
        // Missing media files (moved, renamed, deleted): never decoded or played.
        if ed.refresh_offline() {
            // Sound already playing from a file that just went missing stops.
            self.engine = None;
            self.scrub_engine = None;
        }
        let ed = &mut self.editor;
        // The media preview never plays a missing file.
        if ed.source.playing && ed.selected_media.is_some_and(|m| ed.is_offline(m)) {
            ed.source.playing = false;
            self.status = format!("Can't play: {}", video::OFFLINE);
        }
        ed.audio.poll();
        ed.video.poll();
        // Scrubbing: a short grain of sound from each new playhead spot.
        let scrubbing = std::mem::take(&mut ed.scrubbing) && !ed.program.playing;
        if scrubbing {
            let sig = ed.audio_signature() ^ ed.audio.ready_count() as u64;
            if self.scrub_engine.as_ref().is_none_or(|s| s.1 != sig) {
                let e = audio::Engine::scrubber(ed.program_sources(), if ed.muted { 0.0 } else { ed.volume }, sig);
                let long_ago = std::time::Instant::now() - std::time::Duration::from_secs(1);
                self.scrub_engine = Some((e, sig, f64::NAN, long_ago, std::time::Instant::now()));
            }
            if let Some(s) = self.scrub_engine.as_mut() {
                let pos = ed.program.position;
                s.4 = std::time::Instant::now();
                if (pos - s.2).abs() > 1e-4 && s.3.elapsed() >= std::time::Duration::from_millis(45) {
                    s.0.scrub(ed.to_play(pos), 0.08);
                    s.2 = pos;
                    s.3 = std::time::Instant::now();
                }
            }
        } else if self.scrub_engine.as_ref().is_some_and(|s| ed.program.playing || s.4.elapsed() > std::time::Duration::from_millis(600)) {
            // Let go (or playing): the scrub sound closes shortly after.
            self.scrub_engine = None;
        }
        // Sound plays at normal speed only (not while shuttling).
        let want = if ed.program.playing && ed.program.rate == 1.0 {
            Some(true)
        } else if ed.source.playing && ed.source.rate == 1.0 {
            Some(false)
        } else {
            None
        };
        let sig = match want {
            Some(true) => ed.audio_signature() ^ ed.audio.ready_count() as u64,
            Some(false) => ed.selected_media.unwrap_or(0).wrapping_mul(31) ^ ed.audio.ready_count() as u64,
            None => 0,
        };
        let keep = matches!((&self.engine, want), (Some((e, p)), Some(w)) if *p == w && e.signature == sig);
        let at = if want == Some(true) { ed.to_play(ed.program.position) } else { ed.source.position };
        let jumped = jumped(self.audio_gave.take(), at);
        if !keep || jumped {
            self.engine = None; // stops and joins the previous engine
            self.audio_smooth = None;
            if let Some(program) = want {
                let (sources, pos) = if program {
                    // The engine plays the played version (closed flags left out).
                    (ed.program_sources(), ed.to_play(ed.program.position))
                } else {
                    (ed.selected_media.map(|m| ed.media_sources(m)).unwrap_or_default(), ed.source.position)
                };
                self.engine = Some((audio::Engine::start(sources, pos, if ed.muted { 0.0 } else { ed.volume }, sig), program));
            }
        }
        let mut peaks = (0.0f32, 0.0f32);
        let mut tpeaks = Vec::new();
        if let Some((e, program)) = &self.engine {
            e.set_gain(if ed.muted { 0.0 } else { ed.volume });
            e.set_track_mix(ed.track_mixes(true));
            match e.position() {
                Some(pos) => {
                    let pos = smooth_clock(&mut self.audio_smooth, pos, std::time::Instant::now());
                    self.audio_gave = Some(pos);
                    let pos = if *program { ed.to_edit(pos) } else { pos };
                    let tr = if *program { &mut ed.program } else { &mut ed.source };
                    if tr.playing {
                        // (Never shown past the stretch it is kept to: the next tick ends it there.)
                        tr.position = ed.play_window.filter(|_| *program).map_or(pos, |w| pos.min(w.1 - 1e-3));
                    }
                }
                None => {
                    if !self.audio_error_shown {
                        self.audio_error_shown = true;
                        let why = e.error().unwrap_or_default();
                        self.status = if why.contains("not available") {
                            // (No sound system library at all: say it plainly.)
                            "Sound is unavailable on this system. Editing and export still work.".into()
                        } else {
                            format!("Sound output stopped ({why}). Editing and export still work.")
                        };
                    }
                }
            }
            peaks = e.take_peaks();
            tpeaks = e.take_track_peaks();
        }
        ed.meter[0] = peaks.0.max(ed.meter[0] * 0.90);
        ed.meter[1] = peaks.1.max(ed.meter[1] * 0.90);
        let n = ed.tracks.len();
        ed.track_meter.resize(n, [0.0; 2]);
        for (i, m) in ed.track_meter.iter_mut().enumerate() {
            let p = tpeaks.get(i).copied().unwrap_or([0.0; 2]);
            m[0] = p[0].max(m[0] * 0.90);
            m[1] = p[1].max(m[1] * 0.90);
        }
    }

    fn auto_scale_value(&self) -> i32 {
        (self.dpi_scale.round() as i32).clamp(1, 4)
    }


    // Action handling: `actions_apply` (C2).


    /// Which transport keyboard playback controls: the focused monitor.
    fn library_focused(&self) -> bool {
        self.dock.field(self.dock.focus).active_panel() == Some(PanelId::MediaLibrary)
    }

    fn focused_is_source(&self) -> bool {
        self.dock.field(self.dock.focus).active_panel() == Some(PanelId::MediaPreview)
    }

    /// A dialog, menu or popup is open in the main window: what's under it
    /// takes no clicks (every one belongs here, so none can be clicked through).
    fn dialog_open(&self) -> bool {
        self.menu.is_open()
            || self.modal.is_some()
            || self.ws_prompt.is_some()
            || self.install_dialog.is_some()
            || self.lib_prompt.is_some()
            || self.team_dialog.is_some()
            || self.finish_dlg.is_some()
            || self.editor.lib.shelf_ui.info.is_some()
            || self.browser.is_some()
            || (self.export_dialog.is_some() && !self.pop_windows)
            || (self.prefs_dialog.is_some() && !self.pop_windows)
            || self.ask.is_some()
            || self.list_window.is_some()
            || self.editor.pending_add.is_some()
            || self.editor.chan_fx.is_some()
            || self.editor.menu_open()
            || self.editor.color_picker.is_some()
    }

    fn handle_keys(&mut self, actions: &mut Vec<Action>) {
        let keys: Vec<(Key, Mods)> = self.input.keys.clone();
        for (k, m) in keys {
            if k == Key::Escape && self.editor.fullscreen.is_some() {
                self.editor.fullscreen = None;
                continue;
            }
            // (A dialog in its own window reads that window's keys; the main
            // window's keys work the editor.)
            if let Some(d) = self.prefs_dialog.as_ref().filter(|_| !self.pop_windows && self.browser.is_none()) {
                // Keys belong to the window (it captures new shortcuts itself).
                if k == Key::Escape && d.capture.is_none() && !d.asking() {
                    self.cancel_prefs();
                }
                continue;
            }
            if let Some(d) = self.export_dialog.as_ref().filter(|_| !self.pop_windows && self.browser.is_none()) {
                if k == Key::Escape && !d.is_running() {
                    self.export_dialog = None;
                }
                continue;
            }
            if self.ask.is_some() || self.list_window.is_some() || self.finish_dlg.is_some() {
                continue; // the dialog reads its own keys
            }
            if self.editor.pending_add.is_some() || self.editor.menu_open() || self.editor.chan_fx.is_some() {
                continue; // timeline popups and menus read their own keys (an open menu takes every key first)
            }
            let designer_here = self.designer.is_some() && !self.designer_popped();
            if (self.cc_win.as_ref().is_some_and(|w| w.typing() && !self.pop_windows) || self.editor.transcript.typing() || self.editor.title_field.focused || (designer_here && self.designer.as_ref().is_some_and(|d| d.typing()))) && self.browser.is_none() {
                continue; // typing a caption
            }
            if self.editor.lib.filter.focused && self.browser.is_none() {
                continue; // typing into the library filter
            }
            if designer_here && self.browser.is_none() && k == Key::Space {
                continue; // Space plays the title in the designer
            }
            if designer_here && self.browser.is_none() && m.ctrl && matches!(k, Key::Char('z' | 'Z' | 'y' | 'Y')) {
                continue; // the designer's own undo / redo
            }
            if let Some(b) = self.browser.as_mut() {
                // (Esc while naming a new folder ends only the naming.)
                if k == Key::Escape && !b.stop_naming() {
                    self.browser = None;
                    self.after_save = None;
                }
                continue;
            }
            if self.modal.is_some() {
                if matches!(k, Key::Escape | Key::Enter) {
                    self.modal = None;
                }
                continue;
            }
            if self.install_dialog.is_some() || self.lib_prompt.is_some() || self.team_dialog.is_some() || self.editor.lib.shelf_ui.info.is_some() {
                continue; // the Install dialog / library question reads its own keys
            }
            if self.ws_prompt.is_some() {
                if k == Key::Escape {
                    self.ws_prompt = None;
                    self.tpl_prompt = None;
                }
                continue; // the name box reads its own keys
            }
            // Esc always puts the Select tool back in hand (besides closing what it closes).
            if k == Key::Escape && self.editor.tool != Tool::Select {
                self.editor.tool = Tool::Select;
                self.editor.tool_alt = false;
                self.editor.area_new = None;
                self.status = "Select tool".into();
            }
            if k == Key::Escape && self.editor.color_picker.is_some() {
                self.editor.color_picker = None;
                continue;
            }
            if k == Key::Escape && self.editor.drag.is_some() {
                self.editor.cancel_drag();
                self.status = "Edit cancelled".into();
                continue;
            }
            if k == Key::Escape {
                if self.menu.is_open() {
                    self.menu.close();
                } else if self.dock.drag.is_some() {
                    self.dock.drag = None;
                    self.status = "Drag cancelled".into();
                } else if self.editor.tool != Tool::Select {
                    // A quick way out of any tool.
                    self.editor.tool = Tool::Select;
                    self.editor.area_new = None;
                    self.status = "Select tool".into();
                }
                continue;
            }
            // Typing in a text box (its caret showed last frame): its keys don't work the editor.
            if self.ui.caret_shown && !matches!(k, Key::F(_)) && !(m.ctrl && matches!(k, Key::Char('s' | 'S'))) {
                continue;
            }
            // Everything else goes through the key map (Preferences > Keyboard).
            if let Some(cmd) = self.prefs.keys.lookup(k, m) {
                // The start screen covers the editor: only what is about projects and the program.
                let here = matches!(
                    cmd,
                    Cmd::NewProject | Cmd::OpenProject | Cmd::Save | Cmd::SaveAs | Cmd::Preferences | Cmd::Quit | Cmd::ScaleUp | Cmd::ScaleDown | Cmd::About | Cmd::Shortcuts
                );
                if (self.home.is_none() || (here && self.home.as_ref().is_some_and(|h| h.form.is_none())))
                    && !self.hold_starts(cmd, k)
                {
                    self.run_command(cmd, actions);
                }
            }
        }
    }

    /// A marking tool's key went down while playing (Preferences > Timeline >
    /// Hold a key to mark): notes where. True when the press waits for the
    /// release (the tool is in hand: a second press would do its job).
    fn hold_starts(&mut self, cmd: Cmd, key: Key) -> bool {
        let Some(tool) = holdmark::marking_tool(cmd) else { return false };
        let ed = &mut self.editor;
        if !self.prefs.hold_to_mark || !ed.program.playing || self.key_down != Some(key) || ed.hold.is_some() {
            return false;
        }
        let again = ed.tool == tool && tool == Tool::Highlight;
        let at = ed.program.position;
        ed.hold = Some(holdmark::HoldMark { tool, key, start: at, since: std::time::Instant::now(), last: at, again });
        again
    }

    /// Whether a held key's repeat means anything: typing, moving about in a
    /// list, or a command that carries on (`typing`: a text box has the caret).
    fn repeat_counts(&self, key: Key, mods: Mods, typing: bool) -> bool {
        typing || match self.prefs.keys.lookup(key, mods) {
            Some(cmd) => holdmark::repeats(cmd),
            None => holdmark::moves(key),
        }
    }

    /// The window follows the editor's full-screen state.
    fn sync_fullscreen(&mut self) {
        let on = self.editor.fullscreen.is_some();
        if on != self.fullscreen_window {
            self.fullscreen_window = on;
            self.window_cmd = Some(crate::platform::WindowCmd::Fullscreen(on));
            self.fullscreen_since = std::time::Instant::now();
        }
    }

    /// Full screen: only the chosen monitor, filling the screen, with its
    /// controls; Esc / F11 / its button / double-click leave.
    fn run_fullscreen(&mut self, canvas: &mut Canvas, program: bool, actions: Vec<Action>) -> FrameOutput {
        self.sync_fullscreen();
        let th = crate::ui::theme::current();
        self.fit_scale = Self::scale_that_fits(canvas.width(), canvas.height());
        let m = Metrics::new(self.ui_scale());
        let s = m.s;
        canvas.clear(0);
        let full = canvas.bounds();
        self.ui.caret_shown = false;
        self.ui.ring.new_frame();
        self.ui.animating = false;
        // Full screen: no tooltips over the picture.
        self.ui.no_tips = true;
        let mut ui = Ui { c: canvas, inp: &self.input, st: &mut self.ui, th, m, blocked: false };
        let fading = panels::monitor_full(&mut ui, &mut self.editor, full, program);
        // A hint for the first seconds.
        let fresh = self.fullscreen_since.elapsed().as_secs_f32() < 3.0;
        if fresh {
            let t = "Full screen: Esc, F11 or double-click to leave";
            let w = ui.measure(t) + 24 * s;
            let r = Rect::new(full.cx() - w / 2, full.y + 16 * s, w, m.row_h + 8 * s);
            ui.c.fill_round_rect(r, 5 * s, with_alpha(0, 170));
            ui.text_center(r, t, th.text);
        }
        self.tip_wait = ui.draw_tip();
        if self.input.released[0] {
            ui.st.active = 0;
        }
        let cursor = ui.st.cursor;
        for a in actions {
            self.apply(a);
        }
        if self.editor.fullscreen.is_none() {
            self.sync_fullscreen();
        }
        FrameOutput {
            window: self.window_cmd.take(),
            video: std::mem::take(&mut self.editor.overlays),
            cursor,
            quit: self.quit,
            animate: self.editor.program.playing || self.editor.source.playing || self.editor.video.busy() || self.tip_wait || fresh || fading || self.editor.fs_hold.is_some(),
            wake_ms: crate::ui::textfield::caret_wake(&self.ui),
            popups: Vec::new(),
            warp: self.editor.warp.take(),
        }
    }

    fn run(&mut self, canvas: &mut Canvas) -> FrameOutput {
        let th = crate::ui::theme::current();
        self.fit_scale = Self::scale_that_fits(canvas.width(), canvas.height());
        let m = Metrics::new(self.ui_scale());
        let s = m.s;
        canvas.clear(th.app_bg);
        self.ui.cursor = Cursor::Arrow;
        self.editor.overlays.clear();
        // What the libraries need to know: the project's file and who is working.
        self.editor.project_file = self.project_path.clone();
        self.sync_user_name();
        // The first start: how to run it, before anything else.
        if self.install_dialog.as_ref().is_some_and(|d| d.first_start()) {
            return self.first_start_frame(canvas);
        }

        let mut actions = Vec::new();
        if std::mem::take(&mut self.close_requested) && self.ask.is_none() {
            if self.export_dialog.as_ref().or(self.export_bg.as_deref()).is_some_and(|d| d.is_running()) {
                self.ask = Some(project_ops::Ask::StillWorking);
            } else {
                self.guard(Then::Quit);
            }
        }
        self.autosave_tick();
        self.training_tick();
        self.team_tick();
        let title = self.project_title();
        self.handle_keys(&mut actions);
        if let Some(program) = self.editor.fullscreen {
            return self.run_fullscreen(canvas, program, actions);
        }
        self.sync_fullscreen();

        let full = canvas.bounds();
        let (menu_r, rest) = full.take_top(m.menu_h);
        // The status bar is always there (never hidden), like the title bar.
        let (status_r, ws_outer) = rest.take_bottom(m.status_h);
        let ws = ws_outer.shrink(m.splitter);

        let tab_dragging = self.dock.drag.is_some_and(|d| d.active);
        // Dialogs in their own windows leave the main window working (they can
        // go behind it); drawn over it, they take its input.
        let designer_popped = self.designer_popped();
        let overlay = self.dialog_open();
        // Quick windows (Quiet times, Captions) close when clicked off, unless
        // pinned or something of theirs (a dropdown, a dialog) is open.
        if (self.input.pressed[0] || self.input.pressed[1]) && !overlay && self.editor.quiet_dd.is_none() && (self.designer.is_none() || designer_popped) {
            let (mx, my) = (self.input.mx, self.input.my);
            let detached = self.pop_windows;
            let off = |r: Rect, pinned: bool| !pinned && (detached || (r.w > 0 && !r.contains(mx, my)));
            if self.quiet_win.as_ref().is_some_and(|w| off(w.rect, w.pin > 0)) {
                self.quiet_win = None;
            }
            if self.cc_win.as_ref().is_some_and(|w| off(w.rect, w.pin > 0) && !w.typing()) {
                self.cc_win = None;
            }
        }
        // The Quiet times window floats over the panels without blocking them.
        let over_quiet = self.quiet_win.as_ref().is_some_and(|w| w.rect.contains(self.input.mx, self.input.my))
            || self.cc_win.as_ref().is_some_and(|w| w.rect.contains(self.input.mx, self.input.my))
            || self.editor.fade_box.as_ref().is_some_and(|b| b.rect.contains(self.input.mx, self.input.my))
            // An open Quiet times dropdown takes the clicks (its list hangs below the window).
            || self.editor.quiet_dd.is_some()
            // The Title designer covers the panels (unless it's in its own window).
            || (self.designer.is_some() && !designer_popped);
        let lay = self.dock.layout(ws, &m);

        self.ui.caret_shown = false;
        self.ui.ring.new_frame();
        self.ui.animating = false;
        self.ui.no_tips = false;
        // A compact form select (export / panels) or the preview-quality list
        // sits in front: block under it (so a pick never hits the scrubber).
        let form_sel_open = self.ui.select.is_some();
        let preview_menu_open = self.editor.preview_menu;
        let help_open = self.ui.help.is_some();
        // So does the Transcript panel's speech model list.
        let model_list_open = self.editor.transcript.picker.is_some();
        // Transcript lines carry their channel's name as it is now.
        self.editor.follow_channel_names();
        let mut ui = Ui { c: canvas, inp: &self.input, st: &mut self.ui, th, m, blocked: overlay || tab_dragging || over_quiet || form_sel_open || preview_menu_open || help_open || model_list_open };

        // --- splitters (none while the home screen covers the fields) ----------
        if self.home.is_some() {
            self.dock.split_drag = None;
        }
        if self.dock.split_drag.is_some() {
            if self.input.down[0] {
                self.dock.update_split((self.input.mx, self.input.my), &m);
            } else {
                self.dock.split_drag = None;
            }
        }
        let lay = if self.dock.split_drag.is_some() { self.dock.layout(ws, &m) } else { lay };
        let splitting = self.dock.split_drag.is_some();
        for sp in lay.splitters.iter().filter(|_| self.home.is_none()) {
            let horizontal_bar = sp.kind.horizontal_bar();
            let hit = if horizontal_bar { sp.rect.shrink_xy(0, -s) } else { sp.rect.shrink_xy(-s, 0) };
            let hovered = !ui.blocked && !splitting && ui.hover(hit);
            let active = splitting
                && self.dock.split_drag.is_some_and(|d| d.kind.same(&sp.kind));
            if hovered || active {
                ui.st.cursor = if horizontal_bar { Cursor::ResizeV } else { Cursor::ResizeH };
                let line = if horizontal_bar {
                    Rect::new(sp.rect.x, sp.rect.cy() - s / 2, sp.rect.w, s.max(1))
                } else {
                    Rect::new(sp.rect.cx() - s / 2, sp.rect.y, s.max(1), sp.rect.h)
                };
                ui.c.fill_rect(line, if active { th.orange } else { th.splitter_hover });
            }
            if hovered && ui.inp.pressed[0] && ui.st.active == 0 {
                ui.st.active = id("splitter");
                self.dock.begin_split(sp, (ui.inp.mx, ui.inp.my));
            }
        }
        if splitting {
            ui.blocked = true;
        }

        // --- home screen (instead of the panels) ------------------------------------
        let mut any = self.home.is_some();
        let mut close_home = false;
        if let Some(h) = self.home.as_mut() {
            let has_project = self.project_path.is_some() || !self.editor.clips.is_empty();
            let was = ui.blocked;
            ui.blocked = help_open || overlay || self.designer.is_some();
            let outs = h.draw(&mut ui, ws_outer, &self.prefs.recent, has_project, self.project_path.as_deref());
            ui.blocked = was;
            for o in outs {
                match o {
                    home::HomeOut::NewProject => actions.push(Action::NewProject),
                    home::HomeOut::OpenPath(p) => actions.push(Action::OpenPath(p)),
                    home::HomeOut::RemoveRecent(p) => actions.push(Action::RemoveRecent(p)),
                    home::HomeOut::NewEpisode(b) => actions.push(Action::NewEpisode(b)),
                    home::HomeOut::Status(m) => self.status = m,
                    home::HomeOut::Close => close_home = true,
                    home::HomeOut::CloseProject => actions.push(Action::CloseProject),
                    home::HomeOut::Deleted(p) => actions.push(Action::RemoveRecent(p)),
                    home::HomeOut::Renamed(old, new) => actions.push(Action::RenameRecent(old, new)),
                }
            }
        }
        if close_home {
            self.home = None;
        }
        // --- fields ------------------------------------------------------------
        // (The Crop tool's handles first: they may be over another panel.)
        panels::crop_claim(&mut ui, &mut self.editor);
        self.editor.crop_hit = None;
        for &(place, fr) in lay.fields.iter().filter(|_| self.home.is_none()) {
            any = true;
            draw_field(&mut ui, &mut self.dock, &mut self.editor, place, fr, &mut actions);
        }
        if self.home.is_none() {
            panels::crop_draw(&mut ui, &self.editor);
        }
        if !any {
            let r = ws;
            ui.text_center(Rect::new(r.x, r.cy() - 12 * s, r.w, m.text_h()), "All panels are hidden", th.text_dim);
            ui.text_center(Rect::new(r.x, r.cy() + 4 * s, r.w, m.text_h()), "Use View > Show All Panels, or View > Reset Layout", th.text_faint);
        }

        // --- tab drag & drop ---------------------------------------------------
        if let Some(mut d) = self.dock.drag {
            let (mx, my) = (self.input.mx, self.input.my);
            if !d.active {
                let (dx, dy) = (mx - d.start.0, my - d.start.1);
                if dx * dx + dy * dy > (6 * s) * (6 * s) && self.input.down[0] {
                    d.active = true;
                    self.menu.close();
                }
            }
            let target = if d.active { self.dock.drop_target_for(Some(d.panel), &lay, mx, my, &m) } else { None };
            if d.active {
                ui.st.cursor = Cursor::Move;
                draw_drop_overlay(&mut ui, &self.dock, &lay, target, d.panel);
            }
            if self.input.released[0] || !self.input.down[0] {
                if d.active {
                    if let Some(t) = target {
                        self.dock.drop_on(d.panel, t);
                        let to = self.dock.find(d.panel).map(|p| self.dock.place_name(p)).unwrap_or_default();
                        self.status = if t.split.is_some() { format!("{} has a section of its own in {to}", d.panel.title()) } else { format!("Moved {} to {to}", d.panel.title()) };
                    }
                }
                self.dock.drag = None;
            } else {
                self.dock.drag = Some(d);
            }
        }

        // --- media drag (library -> timeline) ----------------------------------
        if let Some(mut md) = self.editor.media_drag.clone() {
            let (mx, my) = (self.input.mx, self.input.my);
            if !md.active && self.input.down[0] {
                let (dx, dy) = (mx - md.start.0, my - md.start.1);
                md.active = dx * dx + dy * dy > (6 * s) * (6 * s);
            }
            if !self.input.down[0] || self.input.released[0] {
                // Dropped somewhere that is not the timeline (the timeline
                // consumes the drag itself when it accepts it).
                self.editor.media_drag = None;
            } else {
                let active = md.active;
                let first = md.media.first().copied();
                let count = md.media.len();
                self.editor.media_drag = Some(md);
                if active {
                    ui.st.cursor = Cursor::Move;
                    let name = if count > 1 {
                        format!("{count} files")
                    } else {
                        first.and_then(|f| self.editor.media_item(f)).map(|m| m.info.file_name()).unwrap_or_default()
                    };
                    let w = ui.measure(&name) + 34 * s;
                    let g = Rect::new(mx + 12 * s, my + 10 * s, w, m.tab_h);
                    ui.c.fill_round_rect(Rect::new(g.x + 2 * s, g.y + 2 * s, g.w, g.h), 3 * s, with_alpha(0, 100));
                    ui.c.fill_round_rect(g, 3 * s, with_alpha(th.video_clip, 235));
                    ui.icon(Rect::new(g.x + 4 * s, g.y, g.h, g.h).shrink(4 * s), Icon::Film, th.text);
                    ui.text_left(Rect::new(g.x + g.h + 2 * s, g.y, g.w - g.h, g.h), &name, th.text);
                }
            }
        }

        // --- a file dragged from the Global / Local library -----------------------
        if let Some(mut fd) = self.editor.lib.shelf_ui.drag.clone() {
            let (mx, my) = (self.input.mx, self.input.my);
            if !fd.active && self.input.down[0] {
                let (dx, dy) = (mx - fd.start.0, my - fd.start.1);
                fd.active = dx * dx + dy * dy > (6 * s) * (6 * s);
            }
            if !self.input.down[0] || self.input.released[0] {
                // Dropped elsewhere (the timeline takes it when it accepts it).
                self.editor.lib.shelf_ui.drag = None;
            } else {
                if fd.active {
                    if fd.read.is_none() {
                        let got = read_import(&fd.paths, &ImportProgress::default()).infos;
                        let ticked = |i: &crate::media::MediaInfo| default_enabled_list(i, self.prefs.import_all_audio, &self.prefs.import_tracks);
                        fd.read = Some(std::sync::Arc::new(got.into_iter().map(|(i, _)| (ticked(&i), i)).map(|(on, i)| (i, on)).collect()));
                    }
                    ui.st.cursor = Cursor::Move;
                    let w = ui.measure(&fd.name) + 34 * s;
                    let g = Rect::new(mx + 12 * s, my + 10 * s, w, m.tab_h);
                    ui.c.fill_round_rect(Rect::new(g.x + 2 * s, g.y + 2 * s, g.w, g.h), 3 * s, with_alpha(0, 100));
                    ui.c.fill_round_rect(g, 3 * s, with_alpha(th.accent, 235));
                    ui.icon(Rect::new(g.x + 4 * s, g.y, g.h, g.h).shrink(4 * s), Icon::Wave, th.text);
                    ui.text_left(Rect::new(g.x + g.h + 2 * s, g.y, g.w - g.h, g.h), &fd.name, th.on_accent);
                }
                self.editor.lib.shelf_ui.drag = Some(fd);
            }
        }

        // --- a title dragged from the Titles panel ------------------------------
        if let Some((d, start, moved)) = self.editor.title_new_drag.clone() {
            let (mx, my) = (self.input.mx, self.input.my);
            let moved = moved || (mx - start.0).abs() > 6 * s || (my - start.1).abs() > 6 * s;
            if !self.input.down[0] || self.input.released[0] {
                // Dropped elsewhere (the timeline takes it when it accepts it).
                self.editor.title_new_drag = None;
            } else {
                self.editor.title_new_drag = Some((d.clone(), start, moved));
                if moved {
                    ui.st.cursor = Cursor::Move;
                    let name = format!("T  {}", d.name);
                    let w = ui.measure(&name) + 16 * s;
                    let g = Rect::new(mx + 12 * s, my + 10 * s, w, m.tab_h);
                    ui.c.fill_round_rect(Rect::new(g.x + 2 * s, g.y + 2 * s, g.w, g.h), 3 * s, with_alpha(0, 100));
                    ui.c.fill_round_rect(g, 3 * s, with_alpha(th.title_clip, 235));
                    ui.text_center(g, &name, th.text);
                }
            }
        }

        // --- track colour picker (over the panels) --------------------------------
        if self.editor.color_picker.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if draw_color_picker(&mut ui, &mut self.editor) {
                self.editor.color_picker = None;
            }
            ui.blocked = was;
        }

        // --- timeline popups (track options, markers, audio track picker) ----------
        if self.editor.track_menu.map(|t| t.0) != self.track_menu_for {
            self.track_menu_for = self.editor.track_menu.map(|t| t.0);
            self.track_delete_armed = false;
            if let Some(t) = self.track_menu_for.and_then(|t| self.editor.tracks.get(t)) {
                self.track_field.set(&t.label);
            }
            self.track_field.focused = false;
        }
        if self.editor.track_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            timeline_popups::draw_track_menu(&mut ui, &mut self.editor, &mut self.track_field, &mut self.track_delete_armed);
            ui.blocked = was;
        }
        if self.editor.chan_fx.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            timeline_popups::draw_channel_fx(&mut ui, &mut self.editor);
            ui.blocked = was;
        }
        if self.editor.markers_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(t) = timeline_popups::draw_markers_menu(&mut ui, &mut self.editor) {
                self.editor.program.playing = false;
                self.editor.program.position = t;
            }
            ui.blocked = was;
        }
        for which in 0..2 {
            let open = if which == 0 { self.editor.area_menu.is_some() } else { self.editor.tr_menu.is_some() };
            if open {
                let was = ui.blocked;
                ui.blocked = false;
                let a = if which == 0 { timeline_popups::draw_area_menu(&mut ui, &mut self.editor) } else { timeline_popups::draw_tr_menu(&mut ui, &mut self.editor) };
                if let Some(a) = a {
                    actions.push(a);
                }
                ui.blocked = was;
            }
        }
        if self.editor.zone_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            timeline_popups::draw_zone_menu(&mut ui, &mut self.editor);
            ui.blocked = was;
        }
        if self.editor.ramp_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(a) = timeline_popups::draw_ramp_menu(&mut ui, &mut self.editor) {
                actions.push(a);
            }
            ui.blocked = was;
        }
        if self.editor.fx_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(a) = timeline_popups::draw_fx_menu(&mut ui, &mut self.editor) {
                actions.push(a);
            }
            ui.blocked = was;
        }
        if self.editor.lane_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(a) = timeline_popups::draw_lane_menu(&mut ui, &mut self.editor) {
                actions.push(a);
            }
            ui.blocked = was;
        }
        if self.editor.clip_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(a) = timeline_popups::draw_clip_menu(&mut ui, &mut self.editor) {
                actions.push(a);
            }
            ui.blocked = was;
        }
        if self.editor.ruler_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(a) = timeline_popups::draw_ruler_menu(&mut ui, &mut self.editor) {
                actions.push(a);
            }
            ui.blocked = was;
        }
        // An effect being dragged from the Effects panel.
        if let Some((fid, _, true)) = &self.editor.fx_drag {
            let name = effects_panel::label_of(fid);
            let (mx, my) = (self.input.mx, self.input.my);
            let w = ui.measure(&name) + 16 * s;
            let g = Rect::new(mx + 12 * s, my + 10 * s, w, m.tab_h);
            ui.c.fill_round_rect(Rect::new(g.x + 2 * s, g.y + 2 * s, g.w, g.h), 3 * s, with_alpha(0, 100));
            ui.c.fill_round_rect(g, 3 * s, with_alpha(th.accent, 235));
            ui.text_center(g, &name, th.text);
        }
        // The Captions window (over the panels, not blocking them; or in its own window).
        if let Some(w) = self.cc_win.as_mut().filter(|_| !self.pop_windows) {
            let was = ui.blocked;
            ui.blocked = overlay;
            match w.draw(&mut ui, &mut self.editor) {
                captions::CaptionsUi::None => {}
                captions::CaptionsUi::Close => self.cc_win = None,
                captions::CaptionsUi::Notify(m) => self.status = m,
                captions::CaptionsUi::Transcribe => actions.push(Action::Transcribe),
            }
            ui.blocked = was;
        }
        // The Title designer (over everything but the menus), unless it has its own window.
        let popped = self.pop_windows && self.browser.is_none() && self.home.is_none();
        if !popped {
            if let Some(d) = self.designer.as_mut() {
                let was = ui.blocked;
                // (Blocked under a dialog, its own file browser, or an open form select.)
                ui.blocked = overlay || ui.st.select.is_some();
                d.detached = false;
                let res = d.draw(&mut ui);
                if !matches!(res, designer::DesignerUi::None) {
                    self.designer_res = Some(res);
                }
                ui.blocked = was;
            }
        }
        if self.editor.cuts_dd.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            timeline_popups::draw_cuts_dropdown(&mut ui, &mut self.editor, &mut actions);
            ui.blocked = was;
        }
        if self.editor.titles_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            titles_tab::draw_menu(&mut ui, &mut self.editor, &mut actions);
            ui.blocked = was;
        }
        if self.editor.lib.menu.is_some() || self.editor.lib.hl_menu.is_some() || self.editor.lib.shelf_ui.menu_open() {
            let was = ui.blocked;
            ui.blocked = false;
            library::draw_menus(&mut ui, &mut self.editor, &mut actions);
            ui.blocked = was;
        }
        if self.editor.marker_menu.is_some() || self.editor.marker_naming.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            timeline_popups::draw_marker_menu(&mut ui, &mut self.editor);
            if self.editor.marker_menu.is_none() {
                timeline_popups::draw_marker_naming(&mut ui, &mut self.editor);
            }
            ui.blocked = was;
        }
        if self.editor.shot_naming.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            timeline_popups::draw_shot_naming(&mut ui, &mut self.editor);
            ui.blocked = was;
        }
        if self.editor.title_menu.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(a) = timeline_popups::draw_title_menu(&mut ui, &mut self.editor) {
                actions.push(a);
            }
            ui.blocked = was;
        }
        // The Fades box (clicking elsewhere keeps it and saves the preset).
        if self.editor.fade_box.is_some() {
            let was = ui.blocked;
            ui.blocked = overlay;
            if fades::draw_fade_box(&mut ui, &mut self.editor) {
                self.fx_dirty = true;
            }
            ui.blocked = was;
        }
        // The Quiet times window (over the panels, not blocking them; or in its own window).
        if let Some(w) = self.quiet_win.as_mut().filter(|_| !self.pop_windows) {
            let was = ui.blocked;
            ui.blocked = overlay || ui.st.select.is_some();
            match w.draw(&mut ui, &mut self.editor) {
                quiet::QuietUi::None => {}
                quiet::QuietUi::Close => self.quiet_win = None,
                quiet::QuietUi::Changed => self.fx_dirty = true,
                quiet::QuietUi::OpenPrefs => {
                    let mut d = PrefsDialog::new(&self.prefs);
                    d.show_quiet();
                    self.prefs_dialog = Some(d);
                }
                quiet::QuietUi::Notify(msg) => self.status = msg,
                quiet::QuietUi::PlaySoundDb(n, db) => {
                    self.fx_dirty = true;
                    actions.push(Action::PlaySoundDb(n, db));
                }
            }
            ui.blocked = was;
        }
        let mut picker_ask = None;
        if self.editor.pending_add.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            let mut ask = self.prefs.import_ask;
            match timeline_popups::draw_picker(&mut ui, &mut self.editor, &mut ask) {
                timeline_popups::PickerResult::None => {}
                timeline_popups::PickerResult::Import { ask_again } => {
                    picker_ask = Some(ask_again);
                    self.editor.next_add();
                }
                timeline_popups::PickerResult::Cancel => {
                    self.editor.pending_add = None;
                    self.editor.add_queue.clear();
                }
            }
            ui.blocked = was;
        }
        if let Some(a) = picker_ask.filter(|a| *a != self.prefs.import_ask) {
            self.prefs.import_ask = a;
            self.editor.add_ask = a;
            save_prefs_into(&self.prefs, &mut self.status);
        }

        // --- status bar --------------------------------------------------------
        {
            // An outlined strip along the bottom, like the fields above it.
            ui.c.fill_rect(status_r, th.menu_bar);
            let strip = Rect::new(status_r.x + m.splitter, status_r.y, status_r.w - 2 * m.splitter, status_r.h - m.splitter / 2);
            ui.c.fill_round_rect(strip, 6 * s, th.panel);
            ui.outline(strip, 6 * s, false);
            let inner = strip.shrink_xy(10 * s, 0);
            let info = format!(
                "{}   |   {}x{} @ {} fps   |   {}   |   UI {}x",
                self.editor.tool_name(),
                self.editor.width,
                self.editor.height,
                crate::media::fmt_fps(self.editor.fps),
                if self.gpu_name.is_some() { "GPU" } else { "CPU render" },
                self.scale.min(self.fit_scale).max(1)
            );
            // A background export's bar sits at the right: the text moves left of it.
            let inner = if self.export_bg.is_some() { Rect::new(inner.x, inner.y, (inner.w - 264 * s).max(0), inner.h) } else { inner };
            // "Bring the joy home": the support reminder at the right, always shown
            // (its x hides it for the rest of the session).
            let inner = if !self.support_hidden && inner.w > 520 * s {
                match support_pill(&mut ui, inner) {
                    SupportPill::Open => {
                        if !cfg!(test) {
                            open_support();
                        }
                    }
                    SupportPill::Hide => self.support_hidden = true,
                    SupportPill::None => {}
                }
                Rect::new(inner.x, inner.y, (inner.w - support_pill_w(&ui) - 12 * s).max(0), inner.h)
            } else {
                inner
            };
            let iw = ui.measure(&info);
            ui.text_right(inner, &info, th.text_faint);
            let mut left = Rect::new(inner.x, inner.y, (inner.w - iw - 20 * s).max(0), inner.h);
            // An office episode: who else is on it; click for the Team dialog.
            if self.team.here_for.is_some() {
                let label = if self.team.others.is_empty() { "Team: just you".to_string() } else { format!("Team: {}", self.team.others.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", ")) };
                let label = crate::gfx::font::ellipsize(&label, 220 * s, s);
                let cw = timeline_popups::chip_w(&ui, &label);
                if left.w > cw + 200 * s {
                    let cr = Rect::new(left.right() - cw, left.y + (left.h - m.row_h) / 2, cw, m.row_h);
                    ui.tip(cr, "Working together: who is on this episode, who has taken what, and notes for everyone");
                    if timeline_popups::chip(&mut ui, id("status-team"), cr, &label, !self.team.others.is_empty()) {
                        self.team_dialog = Some(team_dialog::TeamDialog::default());
                    }
                    left.w -= cw + 12 * s;
                }
            }
            // A newer version is out: said once, here, until it is clicked.
            if let Some(label) = self.updates.label() {
                let cw = timeline_popups::chip_w(&ui, &label);
                if left.w > cw + 200 * s {
                    let cr = Rect::new(left.right() - cw, left.y + (left.h - m.row_h) / 2, cw, m.row_h);
                    ui.tip(cr, "What's new, and where to get it. Nothing updates by itself");
                    if timeline_popups::chip(&mut ui, id("status-update"), cr, &label, false) {
                        actions.push(Action::CheckUpdates);
                    }
                    left.w -= cw + 12 * s;
                }
            }
            let status_line = if let Some(busy) = self.editor.proxy_busy_label() {
                // Keep animating while proxies generate / buffer after a quality switch.
                ui.st.animating = true;
                format!("{busy}   ·   {}", self.status)
            } else {
                self.status.clone()
            };
            ui.text_left(left, &status_line, th.text_dim);
        }

        // --- menus (on top) ----------------------------------------------------
        let mut cmd = None;
        self.bar_layout = menu::bar(
            &mut ui,
            &mut self.menu,
            menu_r,
            self.modal.is_none() && self.ask.is_none() && !tab_dragging,
            &title,
            crate::platform::custom_title_bar(),
            self.maximized,
            &mut cmd,
        );
        if cmd.is_some() {
            self.window_cmd = cmd;
        }
        if self.menu.is_open() {
            let cx = MenuCtx {
                dock: &self.dock,
                editor: &self.editor,
                scale: self.scale,
                auto_scale: self.auto_scale,
                keys: &self.prefs.keys,
                recent: &self.prefs.recent,
                has_project: self.project_path.is_some() || !self.editor.clips.is_empty(),
                smart_panels: self.prefs.smart_panels,
                updates: self.updates.menu_label(),
            };
            ui.blocked = false;
            if let Some(a) = menu::popup(&mut ui, &mut self.menu, menu_r, &cx) {
                actions.push(a);
            }
        } else {
            self.menu.popup = None;
        }

        // --- "save layout as workstation" ----------------------------------------------
        if let Some((f, err)) = self.ws_prompt.as_mut() {
            ui.blocked = false;
            let s = m.s;
            let rh = m.row_h;
            ui.c.fill_rect(full, crate::gfx::with_alpha(0, 120));
            let pw = (460 * s).min(full.w - 20 * s);
            let ph = 5 * rh + 40 * s;
            let pr = Rect::new(full.cx() - pw / 2, full.cy() - ph / 2, pw, ph);
            ui.popup_box(pr);
            let inner = pr.shrink(14 * s);
            let tpl = self.tpl_prompt.is_some();
            let (head, sub, hint) = if tpl {
                ("Save the selection as a template", "Library > Use puts it at the playhead of any episode (its files are referenced).", "Name, e.g. Intro")
            } else {
                ("Save this layout as a workspace", "Which panels show, where they are and how big, and the timeline lanes shown. The Workspace menu switches.", "Name, e.g. Colour grading")
            };
            ui.text_left(Rect::new(inner.x, inner.y, inner.w, rh), head, ui.th.text);
            ui.text_left(Rect::new(inner.x, inner.y + rh + 4 * s, inner.w, rh), sub, ui.th.text_faint);
            let ev = f.ui(&mut ui, Rect::new(inner.x, inner.y + 2 * rh + 12 * s, inner.w, rh), hint);
            // Which library (templates): global, or this office's (everyone in it sees it).
            if let Some((_, scope)) = self.tpl_prompt.as_mut() {
                let local_ok = libstore::local_dir(self.project_path.as_deref()).is_some();
                let mut cx = inner.x;
                let cy = inner.y + 3 * rh + 16 * s;
                for (k, sc, label) in [(0usize, libstore::Scope::Local, "This office / project"), (1, libstore::Scope::Global, "Every project")] {
                    let w = timeline_popups::chip_w(&ui, label);
                    let cr = Rect::new(cx, cy, w, rh);
                    if (sc == libstore::Scope::Global || local_ok) && timeline_popups::chip(&mut ui, id_n("tpl-scope", k), cr, label, *scope == sc) {
                        *scope = sc;
                    }
                    cx += w + 6 * s;
                }
            }
            if !err.is_empty() {
                ui.text_left(Rect::new(inner.x, inner.y + if tpl { 4 * rh + 20 * s } else { 3 * rh + 16 * s }, inner.w, rh), err, ui.th.offline);
            }
            let by = pr.bottom() - 14 * s - rh - 4 * s;
            let ok = "Save";
            let ow = ui.measure(ok) + 28 * s;
            let cancel = ui.button(crate::ui::id("ws-cancel"), Rect::new(pr.right() - 14 * s - ow - 100 * s, by, 92 * s, rh + 4 * s), "Cancel") | ui.box_close(crate::ui::id("ws-x"), pr);
            let save = ui.accent_button(crate::ui::id("ws-ok"), Rect::new(pr.right() - 14 * s - ow, by, ow, rh + 4 * s), ok) || ev.enter;
            if save {
                let name = f.text.trim().to_string();
                if let Some((text, scope)) = self.tpl_prompt.clone() {
                    let user = self.editor.user_name.clone();
                    match templates::save(scope, self.project_path.as_deref(), &name, &text, &user) {
                        Ok(msg) => {
                            self.status = msg;
                            self.ws_prompt = None;
                            self.tpl_prompt = None;
                            self.editor.lib.shelf_ui.cache = None;
                        }
                        Err(e) => *err = e,
                    }
                } else { self.dock.lanes = Some(self.editor.lanes()); self.dock.fx_tab = Some(self.editor.fx_tab.min(2)); match dock::save_workstation(&name, &self.dock) {
                    Ok(()) => {
                        self.status = format!("Saved the workspace \"{name}\" (Workspace menu)");
                        self.ws_prompt = None;
                    }
                    Err(e) => *err = e,
                } }
            } else if cancel {
                self.ws_prompt = None;
                self.tpl_prompt = None;
            }
        }
        // --- modal dialogs -------------------------------------------------------
        if self.modal == Some(Modal::Updates) {
            ui.blocked = false;
            match self.updates.draw(&mut ui, self.prefs.update_check) {
                updates::UpdatesUi::None => {}
                updates::UpdatesUi::Close => self.modal = None,
                updates::UpdatesUi::Open(page) => open_page(page),
                updates::UpdatesUi::AtStart(on) => {
                    self.prefs.update_check = on;
                    save_prefs_into(&self.prefs, &mut self.status);
                }
            }
        } else if let Some(md) = self.modal {
            ui.blocked = false;
            match draw_modal(&mut ui, md) {
                ModalUi::None => {}
                ModalUi::Close => self.modal = None,
                ModalUi::Licence => {
                    self.modal = None;
                    self.install_dialog = Some(install_dialog::InstallDialog::licence());
                }
            }
        }
        let mut to_import = None;
        // Files to add to a library (after drawing): which library, the files, copy or the usual.
        let mut lib_add: Option<(libstore::Scope, Vec<PathBuf>, Option<bool>)> = None;
        let mut to_open = None;
        let mut to_save = None;
        let mut export_target: Option<PathBuf> = None;
        let mut used_folder: Option<PathBuf>;
        // The Team dialog.
        let mut team_out = team_dialog::TeamOut::None;
        if let (Some(d), Some(p)) = (self.team_dialog.as_mut(), self.team.here_for.clone()) {
            let was = ui.blocked;
            ui.blocked = false;
            team_out = d.draw(&mut ui, &p, &self.editor.user_name, self.editor.program.position);
            ui.blocked = was;
        } else if self.team_dialog.is_some() {
            self.team_dialog = None; // the episode was closed
        }
        // A library entry's Info and notes.
        if self.editor.lib.shelf_ui.info.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            if let Some(msg) = shelf::draw_info(&mut ui, &mut self.editor) {
                self.status = msg;
            }
            ui.blocked = was;
        }
        // Music just imported: keep any of it in a library?
        if self.lib_prompt.is_some() {
            let was = ui.blocked;
            ui.blocked = false;
            let local_ok = libstore::local_dir(self.project_path.as_deref()).is_some();
            if let Some((scope, files)) = draw_lib_prompt(&mut ui, &mut self.lib_prompt, local_ok) {
                lib_add = Some((scope, files, Some(true)));
            }
            ui.blocked = was;
        }
        // The Install dialog, over everything.
        if let Some(d) = self.install_dialog.as_mut() {
            let was = ui.blocked;
            ui.blocked = false;
            match d.draw(&mut ui) {
                install_dialog::InstallUi::None => {}
                install_dialog::InstallUi::StartInstalled(exe) => {
                    // The installed copy starts and this window closes (unsaved work asked about first).
                    self.install_dialog = None;
                    actions.push(Action::LaunchInstalled(exe));
                }
                // (Quit and Run portable only come from the first window, handled there.)
                _ => self.install_dialog = None,
            }
            ui.blocked = was;
        }
        // (The designer's file browser is drawn in its own window when it has one.)
        let in_designer = designer_popped;
        if let Some(b) = self.browser.as_mut().filter(|b| !(b.for_designer && in_designer)) {
            used_folder = b.dir.clone();
            ui.blocked = false;
            let for_export = b.is_export();
            let for_srt = b.save_ext == "srt";
            let for_png = b.save_ext == "png";
            let for_lib = b.for_library;
            let for_relink = b.for_relink;
            let for_sound = b.save_ext == "sound";
            let for_cube = b.save_ext == "cube";
            let for_whisper = b.save_ext == "bin";
            let for_training = b.for_training;
            match b.draw(&mut ui) {
                BrowserResult::Open(p) if for_training.is_some() => {
                    self.browser = None;
                    if let Some(d) = self.prefs_dialog.as_mut() {
                        d.picked_for_training(for_training.unwrap_or(0), &p);
                    }
                }
                BrowserResult::Open(p) if for_whisper => {
                    self.browser = None;
                    let lang = if self.editor.whisper_lang.is_empty() { "en".to_string() } else { self.editor.whisper_lang.clone() };
                    match crate::media::whisper::probe(&p) {
                        Ok((_, multi)) if !multi && lang != "en" => self.status = format!("{} knows English only: pick it under English, or a file for {}", p.display(), whisper_models::lang_name(&lang)),
                        Ok(_) => actions.push(Action::PickSpeechModel(whisper_models::pick_file(&p, &lang))),
                        Err(e) => self.status = format!("{}: {e}", p.display()),
                    }
                }
                BrowserResult::Open(p) if for_cube => {
                    self.browser = None;
                    let path = p.to_string_lossy().into_owned();
                    self.status = match lut::get(&path) {
                        Some(_) => {
                            let n = self.editor.set_lut(&path);
                            format!("Colour table {} on {n} clip(s)", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                        }
                        None => format!("Could not read the colour table {}", p.display()),
                    };
                }
                BrowserResult::Open(p) if for_png || for_sound => designer_browser_result(&mut self.designer, &mut self.browser, &mut self.last_dir, &mut self.status, BrowserResult::Open(p)),
                BrowserResult::Save(p) if for_srt => {
                    self.browser = None;
                    self.status = match std::fs::write(&p, captions::to_srt(&self.editor.captions)) {
                        Ok(()) => format!("Captions written to {}", p.display()),
                        Err(e) => format!("Could not write the captions: {e}"),
                    };
                }
                BrowserResult::Save(p) if for_png => {
                    // File > Export Still… (PNG / JPEG of the program at the playhead).
                    self.browser = None;
                    if let Some(parent) = p.parent() {
                        self.last_dir = parent.to_path_buf();
                    }
                    let t = self.editor.program.position;
                    self.status = match export::ExportJob::from_editor_still(&self.editor, p.clone(), t) {
                        Ok(job) => match job.write_still() {
                            Ok(()) => format!("Still written to {}", p.display()),
                            Err(e) => format!("Could not write the still: {e}"),
                        },
                        Err(e) => format!("Could not make the still: {e}"),
                    };
                }
                BrowserResult::Open(p) if for_srt => {
                    self.browser = None;
                    let vtt = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vtt"));
                    let mut caps = std::fs::read_to_string(&p).map(|t| if vtt { captions::from_vtt(&t) } else { captions::from_srt(&t) }).unwrap_or_default();
                    captions::speakers_from_text(&mut caps, &self.editor.speaker_names());
                    self.editor.link_lines(&mut caps);
                    if caps.is_empty() {
                        self.status = format!("No captions found in {}", p.display());
                    } else {
                        self.editor.record_edit("Import captions");
                        let n = caps.len();
                        // Stage 1: imports stay unconfirmed until the user types/Enter
                        // or confirms them in the Transcript panel.
                        self.editor.captions.extend(caps);
                        self.editor.captions.sort_by(|a, b| a.start.total_cmp(&b.start));
                        self.status = format!(
                            "{n} caption(s) imported (not confirmed for training yet — Transcript → Confirmed (confirms all) if you trust them, or the tick on each line)"
                        );
                    }
                }
                BrowserResult::Save(p) if for_export => {
                    export_target = Some(p);
                    self.browser = None;
                }
                BrowserResult::None => {}
                BrowserResult::Cancel => {
                    self.browser = None;
                    self.after_save = None;
                    self.replace_target = None;
                }
                BrowserResult::Import(paths) if for_relink => {
                    self.browser = None;
                    if let Some(dir) = paths.first().and_then(|p| p.parent()) {
                        let (found, left) = self.editor.relink_in(dir);
                        self.engine = None;
                        self.status = match (found, left) {
                            (0, 0) => "No media files are missing".into(),
                            (0, l) => format!("None of the {l} missing file(s) are in {} or the folders inside it", dir.display()),
                            (f, 0) => format!("Found all {f} moved file(s): they play from their new place (save to keep it)"),
                            (f, l) => format!("Found {f} moved file(s); {l} still missing (Find moved files... again in another folder)"),
                        };
                    }
                }
                BrowserResult::Import(paths) if for_lib.is_some() => {
                    self.browser = None;
                    if let Some(scope) = for_lib {
                        lib_add = Some((scope, paths, None));
                    }
                }
                BrowserResult::Import(paths) => {
                    to_import = Some(paths);
                    self.browser = None;
                    if let Some(d) = used_folder.take() {
                        self.prefs.remember_folder(&d);
                        save_prefs_into(&self.prefs, &mut self.status);
                    }
                }
                BrowserResult::Open(p) => {
                    to_open = Some(p);
                    self.browser = None;
                }
                BrowserResult::Save(p) => {
                    to_save = Some(p);
                    self.browser = None;
                }
            }
        }

        // A file chosen for the export: it goes there, and the folder is
        // remembered as the user's own (not an office's).
        if let (Some(p), Some(d)) = (export_target, self.export_dialog.as_mut()) {
            if let Some(dir) = p.parent().filter(|_| !d.in_office()) {
                self.prefs.export_dir = dir.to_path_buf();
                save_prefs_into(&self.prefs, &mut self.status);
            }
            d.path = p;
        }
        if let Some(d) = self.export_dialog.as_mut() {
            d.socials_defaults(&self.prefs);
        }
        if let Some(d) = self.export_dialog.as_ref() {
            self.editor.cap_burn = d.burn;
            d.apply_sound(&mut self.editor);
        }
        if self.pop_windows && self.export_dialog.is_some() && self.browser.is_none() {
            // Export in its own window: the editor stays dimmed and waits for it. (Not while a
            // file is picked for it: the file window is drawn here already, with its own dimming.)
            // Preferences dims nothing: the player stays in view behind it.
            ui.c.fill_rect(full, with_alpha(0, 110));
        }
        let (mut hide_export, mut show_export) = (false, false);
        if let Some(d) = self.export_dialog.as_mut().filter(|_| self.browser.is_none() && !self.pop_windows) {
            // Open compact select lists sit in front of the dialog.
            ui.blocked = ui.st.select.is_some();
            match d.draw(&mut ui, &self.editor) {
                ExportUi::None => {}
                ExportUi::Browse => self.browser = Some(FileBrowser::export_target(&d.path)),
                ExportUi::Close => self.export_dialog = None,
                ExportUi::UnmuteAll => self.editor.unmute_all(),
                ExportUi::Hide => hide_export = true,
            }
        }
        let lines = Self::project_lines(&self.editor, self.project_path.as_deref());
        if let Some(d) = self.prefs_dialog.as_mut().filter(|_| self.browser.is_none() && !self.pop_windows) {
            ui.blocked = ui.st.select.is_some();
            d.project_lines = lines;
            match d.draw(&mut ui, &self.prefs) {
                PrefsResult::None => {}
                PrefsResult::Apply(p) => actions.push(Action::ApplyPrefs(Box::new(p), false)),
                PrefsResult::Ok(p) => actions.push(Action::ApplyPrefs(Box::new(p), true)),
                PrefsResult::Cancel => actions.push(Action::CancelPrefs),
            }
        }
        let mut list_res = ListResult::None;
        if let Some(lw) = self.list_window.as_mut() {
            ui.blocked = false;
            list_res = project_ops::draw_list(&mut ui, lw, &self.prefs.recent);
        }
        let mut answer = None;
        if let Some(mut o) = self.finish_dlg {
            ui.blocked = false;
            match draw_finish(&mut ui, &mut o, self.editor.areas.len()) {
                Some(true) => {
                    self.finish_dlg = None;
                    actions.push(Action::FinishRun(o[0], o[1]));
                }
                Some(false) => self.finish_dlg = None,
                None => self.finish_dlg = Some(o),
            }
        }
        if let Some(q) = self.ask.clone() {
            ui.blocked = false;
            if let Some(i) = project_ops::draw_ask(&mut ui, &q, &title) {
                self.ask = None;
                answer = Some((q, i));
            }
        }
        // The Transcript panel's speech model list, in front of the panels.
        transcript::draw_picker(&mut ui, &mut self.editor, &mut actions);
        // Compact form selects in front of panels and dialogs (after their content).
        crate::ui::form::draw_select(&mut ui);
        // A long export done (in the Export window or hidden): a chime and the taskbar.
        let exporting = self.export_bg.is_some() || self.export_dialog.as_ref().is_some_and(|d| d.is_running());
        match (exporting, self.export_since) {
            (true, None) => self.export_since = Some(std::time::Instant::now()),
            (false, Some(t)) => {
                self.export_since = None;
                if self.prefs.export_notice && t.elapsed().as_secs() >= EXPORT_NOTICE_SECS {
                    self.window_cmd = Some(crate::platform::WindowCmd::Attention);
                    if !cfg!(test) {
                        play_chime();
                    }
                }
            }
            _ => {}
        }
        // A hidden export or upload: progress in the status bar, message when done.
        let hidden = self.export_bg.as_mut().map(|d| d.step_hidden());
        if let Some(export_dialog::Hidden::Done(msg)) = &hidden {
            self.status = msg.clone();
            self.export_bg = None;
            ui.st.animating = true; // (once more: the message and the chime)
        }
        let shown = match hidden {
            Some(export_dialog::Hidden::Busy(frac, what)) => Some((frac as f32, what)),
            Some(export_dialog::Hidden::Stuck(what)) => Some((1.0, what.to_string())),
            _ => None,
        };
        if let Some((frac, what)) = shown {
            let bw = 250 * s;
            let bar = Rect::new(status_r.right() - bw - 8 * s, status_r.y + 3 * s, bw, (status_r.h - 6 * s).max(4));
            // Click it to bring the export window back.
            let was = ui.blocked;
            ui.blocked = self.export_dialog.is_some() || self.prefs_dialog.is_some() || self.browser.is_some();
            let b = ui.behave(id("export-bar"), bar);
            ui.blocked = was;
            ui.progress_bar(bar, frac, b.hovered);
            ui.text_center(bar, &format!("{what}  -  show"), th.text);
            if b.clicked {
                show_export = true;
            }
        }

        ui.help_popup();
        self.tip_wait = ui.draw_tip();
        if self.input.released[0] {
            ui.st.active = 0;
            self.editor.fx_drag = None;
        }
        let cursor = ui.st.cursor;
        if hide_export {
            self.hide_export();
        }
        if show_export {
            self.show_export();
        }
        // Drops not consumed by the timeline this frame are just imported.
        self.editor.dropped = None;
        if let Some(paths) = to_import {
            self.import_paths(&paths, None);
            self.ask_library(&paths);
        }
        self.team_answer(team_out);
        if let Some((scope, files, copy)) = lib_add {
            self.status = self.add_to_library(scope, &files, copy);
        }
        if let Some(p) = to_open {
            self.open_path(&p);
        }
        if let Some(p) = to_save {
            if self.save_to(&p) {
                if let Some(t) = self.after_save.take() {
                    self.run_then(t);
                }
            }
            self.after_save = None;
        }
        if let Some((q, i)) = answer {
            self.answer(q, i);
        }
        match list_res {
            ListResult::None => {}
            ListResult::Close => self.list_window = None,
            ListResult::OpenRecent(p) => {
                self.list_window = None;
                self.guard(Then::OpenPath(p));
            }
            ListResult::OpenAutosave(f) => {
                self.list_window = None;
                self.guard(Then::OpenAutosave(f));
            }
            ListResult::DeleteAutosave(f) => {
                let what = project_ops::list_autosaves().into_iter().find(|a| a.file == f).map_or_else(|| "this autosave".to_string(), |a| format!("the autosave of {}", a.title()));
                self.ask = Some(project_ops::Ask::Delete { what, then: Box::new(Action::DeleteAutosave(f)) });
            }
        }

        for a in actions {
            self.apply(a);
        }
        self.designer_after();
        // The layout in use comes back next time (written only when it changed).
        if !cfg!(test) && self.dock.drag.is_none() && self.dock.split_drag.is_none() {
            let now = self.dock.to_text();
            if now != self.last_dock {
                if !self.last_dock.is_empty() {
                    dock::remember_last(&self.dock);
                }
                self.last_dock = now;
            }
        }
        if self.auto_scale {
            self.scale = self.auto_scale_value();
        }

        if self.fx_dirty && !self.input.down[0] {
            self.fx_dirty = false;
            self.save_fx_prefs();
        }
        // A Social clicked once: it plays now that no double-click (rename) came.
        if let Some(name) = self.editor.shot_play_due() {
            self.status = format!("Playing Social \"{name}\"");
        }
        let meters_live = self.editor.meter.iter().any(|m| *m > 0.002);
        FrameOutput {
            window: self.window_cmd.take(),
            video: std::mem::take(&mut self.editor.overlays),
            cursor,
            quit: self.quit,
            animate: self.editor.program.playing
                || self.editor.source.playing
                || self.editor.audio.loading()
                || self.editor.video.busy()
                || self.editor.lib.posters.busy()
                || self.editor.lib.shelf_ui.looks.busy()
                || meters_live
                || self.export_dialog.is_some()
                || self.export_bg.is_some()
                || self.editor.quiet.job.is_some()
                || self.editor.sync.is_some()
                || self.editor.speech.is_some()
                || self.designer.as_ref().is_some_and(|d| d.is_playing())
                || self.sound_preview.is_some()
                || self.tip_wait
                || self.ui.animating
                || self.designer.as_ref().is_some_and(|d| d.wants_frames())
                || !self.editor.proxy_jobs.is_empty()
                || self.import_job.is_some()
                || self.prefs_dialog.as_ref().is_some_and(|d| d.checking())
                || self.editor.fx_drag.is_some(),
            // The caret's blink, and the support reminder's next glow.
            wake_ms: {
                let support = (!self.support_hidden).then(|| support_wake_ms(crate::ui::anim_time()));
                let update = self.updates.waiting().then_some(300);
                let waits = [crate::ui::textfield::caret_wake(&self.ui), support, self.editor.shot_play_wait(), update];
                waits.into_iter().flatten().min()
            },
            popups: self.popup_specs(full, &m),
            warp: self.editor.warp.take(),
        }
    }
}

/// Popup window ids.
pub(super) const POP_CC: u64 = 1;
pub(super) const POP_QUIET: u64 = 2;
pub(super) const POP_PREFS: u64 = 3;
pub(super) const POP_EXPORT: u64 = 4;
/// The file browser opened for the Title designer has an answer: a picture
/// becomes a layer, a sound is copied into the sounds folder and placed.
fn designer_browser_result(designer: &mut Option<designer::Designer>, browser: &mut Option<FileBrowser>, last_dir: &mut PathBuf, status: &mut String, r: BrowserResult) {
    let kind = browser.as_ref().map(|b| b.save_ext).unwrap_or("");
    match r {
        BrowserResult::None => return,
        BrowserResult::Open(p) => {
            if let Some(dir) = p.parent() {
                *last_dir = dir.to_path_buf();
            }
            if let Some(d) = designer.as_mut() {
                *status = if kind == "sound" {
                    match sounds::import_file(&p) {
                        Ok(name) => {
                            d.add_sound(&name);
                            format!("Sound added at the playhead: {name} (kept in the sounds folder)")
                        }
                        Err(e) => format!("Could not add the sound: {e}"),
                    }
                } else {
                    d.add_picture(&p.to_string_lossy());
                    format!("Picture layer added: {}", p.display())
                };
            }
        }
        _ => {}
    }
    *browser = None;
}

/// "Keep this music in a library?": a tick per file, Global / Local, Add / Not now.
fn draw_lib_prompt(ui: &mut Ui, prompt: &mut Option<(Vec<(PathBuf, bool)>, libstore::Scope, i32)>, local_ok: bool) -> Option<(libstore::Scope, Vec<PathBuf>)> {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let full = ui.c.bounds();
    let (files, scope, scroll) = prompt.as_mut()?;
    ui.c.fill_rect(full, with_alpha(0, 120));
    let w = (560 * s).min(full.w - 30 * s);
    let list_h = (files.len() as i32 * (rh + 2 * s)).min(8 * rh);
    let h = (list_h + 7 * rh + 40 * s).min(full.h - 30 * s);
    let b = full.center_sized(w, h);
    ui.popup_box(b);
    let inner = b.shrink_xy(16 * s, 12 * s);
    let mut y = inner.y;
    ui.text_left(Rect::new(inner.x, y, inner.w, rh), "Keep this music in a library?", th.text);
    y += rh + 4 * s;
    y += ui.text_wrap(Rect::new(inner.x, y, inner.w, 2 * rh), "Ticked files are copied into the library for every project to use (theme songs, music beds). The others are only used here, where they are.", th.text_faint) + 4 * s;
    let mut x = inner.x;
    for (k, sc, label) in [(0usize, libstore::Scope::Global, "Global (every project)"), (1, libstore::Scope::Local, "Local (this office / project)")] {
        let cw = timeline_popups::chip_w(ui, label);
        let cr = Rect::new(x, y, cw, rh);
        if (sc == libstore::Scope::Global || local_ok) && timeline_popups::chip(ui, id_n("libq-scope", k), cr, label, *scope == sc) {
            *scope = sc;
        }
        x += cw + 6 * s;
    }
    y += rh + 6 * s;
    let list = Rect::new(inner.x, y, inner.w, list_h);
    let view = ui.vscroll(id("libq-bar"), list, scroll, files.len() as i32 * (rh + 2 * s), rh * 2);
    ui.c.push_clip(view);
    for (i, (p, on)) in files.iter_mut().enumerate() {
        let r = Rect::new(view.x, view.y + i as i32 * (rh + 2 * s) - *scroll, view.w, rh);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.checkbox(id_n("libq-file", i), r, &name, on);
    }
    ui.c.pop_clip();
    let bw = 150 * s;
    let add = Rect::new(inner.right() - bw, inner.bottom() - rh - 4 * s, bw, rh + 4 * s);
    let not = Rect::new(add.x - 110 * s - 8 * s, add.y, 110 * s, add.h);
    let n_on = files.iter().filter(|f| f.1).count();
    let go = ui.accent_button(id("libq-add"), add, &format!("Add the ticked ({n_on})"));
    let skip = ui.button(id("libq-not"), not, "Not now") | ui.box_close(id("libq-x"), b) || ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape);
    if go {
        let (files, scope) = (files.clone(), *scope);
        *prompt = None;
        let chosen: Vec<PathBuf> = files.into_iter().filter(|f| f.1).map(|f| f.0).collect();
        return (!chosen.is_empty()).then_some((scope, chosen));
    }
    if skip {
        *prompt = None;
    }
    None
}


pub(super) const POP_DESIGNER: u64 = 5;

/// Exports at least this long (seconds) are announced when they finish.
const EXPORT_NOTICE_SECS: u64 = 20;

/// A short two-note chime (Tiephoid's own sound, on its own thread).
fn play_chime() {
    std::thread::spawn(|| {
        let Ok(mut out) = crate::platform::audio_out::AudioOut::open(48_000) else { return };
        let mut pcm = Vec::with_capacity(48_000 * 2);
        for (hz, len) in [(880.0f64, 0.16f64), (1318.5, 0.34)] {
            let n = (48_000.0 * len) as usize;
            for i in 0..n {
                let t = i as f64 / 48_000.0;
                // Soft start, ringing fade.
                let env = (t / 0.01).min(1.0) * (-t * 9.0).exp();
                let v = ((2.0 * std::f64::consts::PI * hz * t).sin() * env * 9000.0) as i16;
                pcm.extend_from_slice(&[v, v]);
            }
        }
        pcm.extend(std::iter::repeat_n(0i16, 48_000 / 5 * 2));
        let _ = out.write(&pcm);
        std::thread::sleep(std::time::Duration::from_millis(900));
    });
}

impl Tiephoid {
    /// Brings popup `id`'s window to the front (it was opened again).
    fn raise_popup(&mut self, id: u64) {
        *self.popup_raise.entry(id).or_insert(0) += 1;
    }

    /// Whether the Title designer is in its own window now.
    /// The Title designer playing: its sounds play with it, from its playhead
    /// (started again when it loops round or its sounds change; stopped with it).
    fn designer_sound_tick(&mut self) {
        let Some(d) = self.designer.as_ref().filter(|d| d.is_playing()) else {
            self.designer_sound = None;
            return;
        };
        let (t, design) = (d.time(), d.design.clone());
        let mut sig: u64 = design.len.to_bits();
        for snd in &design.sounds {
            sig = sig.rotate_left(7) ^ snd.t.to_bits() ^ (snd.db.to_bits() as u64) ^ snd.name.bytes().fold(0u64, |a, b| a.rotate_left(5) ^ b as u64);
        }
        let fresh = match &self.designer_sound {
            Some((_, last_t, s)) => *s != sig || t + 1e-3 < *last_t,
            None => true,
        };
        if fresh {
            let title = titles::Title { start: 0.0, end: design.len, design };
            let srcs = sounds::title_sources(std::slice::from_ref(&title));
            let gain = if self.editor.muted { 0.0 } else { self.editor.volume };
            self.designer_sound = Some((audio::Engine::start(srcs, t, gain, 0), t, sig));
        } else if let Some(ds) = self.designer_sound.as_mut() {
            ds.1 = t;
        }
    }

    /// Adds files to a library (small things copied in, video referenced);
    /// what happened, for the status bar.
    fn add_to_library(&mut self, scope: libstore::Scope, paths: &[PathBuf], copy: Option<bool>) -> String {
        let Some(dir) = libstore::dir_of(scope, self.project_path.as_deref()) else {
            return "Save the project first: its local library is kept beside it".into();
        };
        let user = self.editor.user_name.clone();
        let (mut ok, mut err) = (0, None);
        for p in paths.iter().filter(|p| p.is_file()) {
            match libstore::add(scope, &dir, p, copy.unwrap_or_else(|| libstore::copy_by_default(p)), &user) {
                Ok(_) => ok += 1,
                Err(e) => err = Some(e),
            }
        }
        self.editor.lib.shelf = true;
        self.editor.lib.scope = Some(scope);
        match err {
            Some(e) => format!("{ok} added to the library; one couldn't be: {e}"),
            None => format!("{ok} file(s) added to the {} library", if scope == libstore::Scope::Global { "global" } else { "local" }),
        }
    }

    /// Music among files just imported: asks which to keep in a library.
    fn ask_library(&mut self, paths: &[PathBuf]) {
        let music: Vec<(PathBuf, bool)> = paths.iter().filter(|p| p.is_file() && libstore::is_music(p)).map(|p| (p.clone(), true)).collect();
        if music.is_empty() || cfg!(test) {
            return;
        }
        let scope = if self.project_path.as_deref().and_then(office::office_dir_of).is_some() { libstore::Scope::Local } else { libstore::Scope::Global };
        self.lib_prompt = Some((music, scope, 0));
    }

    /// The Team dialog's choice, acted on.
    fn team_answer(&mut self, out: team_dialog::TeamOut) {
        use team_dialog::TeamOut;
        let Some(p) = self.team.here_for.clone() else { return };
        let user = self.editor.user_name.clone();
        let res = match out {
            TeamOut::None => return,
            TeamOut::Close => {
                self.team_dialog = None;
                return;
            }
            TeamOut::Take(part) => team::take(&p, &user, &part).map(|_| {
                self.team.part = part.clone();
                if part.is_empty() { "You have taken this episode".to_string() } else { format!("You have taken: {part}") }
            }),
            TeamOut::LetGo => {
                team::let_go(&p, &user);
                self.team.part.clear();
                Ok("You let go of what you had taken".to_string())
            }
            TeamOut::Note(text, t) => team::add_note_at(&p, &user, &text, t).map(|_| match t {
                Some(t) => format!("Note added at {} for everyone on this episode", team_dialog::tc(t)),
                None => "Note added for everyone on this episode".to_string(),
            }),
            TeamOut::Reply(text, re) => team::add_reply(&p, &user, &re, &text).map(|_| "Reply added".to_string()),
            TeamOut::Done(id, done) => team::set_done(&p, &user, &id, done).map(|_| if done { "Marked done for everyone (it leaves the ruler)".to_string() } else { "Open again".to_string() }),
            TeamOut::Seek(t) => {
                self.editor.program.playing = false;
                self.editor.program.position = t.clamp(0.0, self.editor.duration.max(t));
                self.editor.reveal = Some(t);
                self.team_dialog = None;
                return;
            }
        };
        self.team.last_check = None; // the timeline's notes are read again at once
        self.team.last_here = None; // the part shows in our working file at once
        if let Some(d) = self.team_dialog.as_mut() {
            d.refresh();
        }
        self.status = match res {
            Ok(m) => m,
            Err(e) => format!("Couldn't write to the episode's Team folder: {e}"),
        };
    }

    /// Who is working: the name in Preferences, else the computer's user name.
    pub(crate) fn sync_user_name(&mut self) {
        if self.editor.user_name.is_empty() || (!self.prefs.user_name.trim().is_empty() && self.editor.user_name != self.prefs.user_name.trim()) {
            self.editor.user_name = if self.prefs.user_name.trim().is_empty() { std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "me".into()) } else { self.prefs.user_name.trim().to_string() };
        }
    }

    fn designer_popped(&self) -> bool {
        self.designer.is_some() && self.pop_windows && self.browser.as_ref().is_none_or(|b| b.for_designer) && self.home.is_none()
    }


    /// What the Title designer asked for this frame (either window), and a
    /// title being changed following it as you go.
    fn designer_after(&mut self) {
        let Some(res) = self.designer_res.take() else {
            self.designer_follow();
            return;
        };
        let Some(d) = self.designer.as_mut() else { return };
        match res {
            designer::DesignerUi::None => {}
            designer::DesignerUi::Close => self.designer = None,
            designer::DesignerUi::Revert => {
                if d.recorded {
                    self.editor.undo();
                }
                self.designer = None;
                self.status = "Title left as it was".into();
            }
            designer::DesignerUi::Notify(m) => self.status = m,
            designer::DesignerUi::Delete(p) => {
                self.apply(Action::DeleteTitlePreset(p, true));
            }
            designer::DesignerUi::PickPicture | designer::DesignerUi::PickSound => {
                let kind = if matches!(res, designer::DesignerUi::PickSound) { "sound" } else { "png" };
                let mut b = FileBrowser::open_with_ext(self.last_dir.clone(), kind);
                // In the designer's own window when it has one (no swapping windows).
                b.for_designer = true;
                self.browser = Some(b);
            }
            designer::DesignerUi::Apply => {
                let design = d.design.clone();
                match d.target.filter(|i| *i < self.editor.titles.len()) {
                    Some(i) => {
                        self.editor.record_edit("Change title");
                        let t = &mut self.editor.titles[i];
                        t.end = t.start + design.len.max(0.5);
                        t.design = design;
                        self.status = "Title changed".into();
                    }
                    None => {
                        let i = self.editor.add_title(design);
                        d.follows = self.editor.titles.get(i).map(|t| t.design.clone());
                        d.target = Some(i);
                        d.recorded = true;
                        self.status = "Title placed at the playhead (on the Titles bar); changes now go straight into it".into();
                    }
                }
            }
        }
        self.designer_follow();
    }

    /// A title being changed follows the designer as you go (its own copy,
    /// kept in the project; presets are never touched). One undo step.
    fn designer_follow(&mut self) {
        // The timeline can change while the designer is in its own window:
        // find its title again by what it holds (titles have no ids), or stop
        // following when it was deleted or changed there.
        if let Some(d) = self.designer.as_mut() {
            if let (Some(i), Some(f)) = (d.target, d.follows.clone()) {
                let same = |t: &titles::Title| {
                    let mut a = f.clone();
                    a.len = t.design.len;
                    a == t.design
                };
                if !self.editor.titles.get(i).is_some_and(same) {
                    match self.editor.titles.iter().position(same) {
                        Some(j) => d.target = Some(j),
                        None => {
                            d.target = None;
                            d.recorded = false;
                            self.status = "The title being designed was changed or deleted on the timeline: Place on the timeline adds this one again".into();
                        }
                    }
                }
            }
        }
        if let Some(d) = self.designer.as_mut() {
            if let Some(i) = d.target.filter(|i| *i < self.editor.titles.len()) {
                let now = d.shown();
                let t = &self.editor.titles[i];
                let same_len = (t.end - t.start - now.len.max(0.5)).abs() < 1e-6;
                let mut cur = t.design.clone();
                cur.len = now.len;
                if cur != now || !same_len {
                    if !d.recorded {
                        self.editor.record_edit("Change title");
                        d.recorded = true;
                    }
                    let t = &mut self.editor.titles[i];
                    t.end = t.start + now.len.max(0.5);
                    t.design = now;
                }
                d.follows = Some(self.editor.titles[i].design.clone());
            }
        }
    }


    /// The popups to show as their own windows now (first placed where they
    /// used to appear over the editor).
    fn popup_specs(&mut self, full: Rect, m: &Metrics) -> Vec<crate::platform::PopupSpec> {
        let mut v = Vec::new();
        if !self.pop_windows {
            return v;
        }
        let s = m.s;
        let raise = &self.popup_raise;
        let spec = |id: u64, title: &str, x: i32, y: i32, (w, h, drag): (i32, i32, (i32, i32, i32, i32)), on_top: bool| crate::platform::PopupSpec {
            id,
            title: title.into(),
            x,
            y,
            w,
            h,
            drag,
            on_top,
            raise: raise.get(&id).copied().unwrap_or(0),
        };
        if let Some(w) = self.cc_win.as_mut() {
            w.detached = true;
            let sz = w.popup_size(s);
            v.push(spec(POP_CC, "Captions", full.right() - sz.0 - 30 * s, full.y + m.menu_h + 50 * s, sz, w.pin == 2));
        }
        if let Some(w) = self.quiet_win.as_mut() {
            w.detached = true;
            let n_quiet = self.editor.quiet_counts().0;
            let sz = w.popup_size(s, m.row_h, n_quiet);
            v.push(spec(POP_QUIET, "Quiet times", full.right() - sz.0 - 30 * s, full.y + 80 * s, sz, w.pin == 2));
        }
        // (Away while a file is picked for it.)
        if let Some(d) = self.prefs_dialog.as_mut().filter(|_| self.browser.is_none()) {
            d.detached = true;
            let sz = PrefsDialog::popup_size(s, full);
            // (Half the screen: in the middle of the screen when it is known.)
            let (cx, cy) = crate::platform::screen().map_or((full.cx(), full.cy()), |sc| (sc.x + sc.w / 2, sc.y + sc.h / 2));
            v.push(spec(POP_PREFS, "Preferences", cx - sz.0 / 2, cy - sz.1 / 2, sz, d.on_top));
        }
        if let Some(d) = self.export_dialog.as_mut().filter(|_| self.browser.is_none()) {
            d.detached = true;
            let sz = ExportDialog::popup_size(s, full);
            v.push(spec(POP_EXPORT, "Export", full.cx() - sz.0 / 2, full.cy() - sz.1 / 2, sz, d.on_top));
        }
        if self.designer_popped() {
            if let Some(d) = self.designer.as_mut() {
                d.detached = true;
                let sz = designer::Designer::popup_size(s, full, m.menu_h, m.status_h);
                v.push(spec(POP_DESIGNER, "Title designer", full.x + 24 * s, full.y + m.menu_h + 12 * s, sz, d.on_top));
            }
        }
        v
    }
}

/// The common key (Preferences > Keyboard): held, it is Shift for every
/// click and key; its own press and release go no further (it types as
/// usual in a text box). None: the event is used up.
fn common_key_event(app: &mut Tiephoid, e: Event) -> Option<Event> {
    let ck = app.prefs.common_key;
    let held = app.common_held;
    match e {
        Event::KeyDown { key, mods } if ck == Some(key) && !app.ui.caret_shown => {
            app.common_held = true;
            app.real_shift = mods.shift;
            app.input.mods.shift = true;
            None
        }
        Event::KeyUp { key } if ck == Some(key) => {
            app.common_held = false;
            app.input.mods.shift = app.real_shift;
            (!held).then_some(e)
        }
        Event::FocusLost => {
            app.common_held = false;
            Some(e)
        }
        Event::KeyDown { key, mut mods } => {
            app.real_shift = mods.shift;
            mods.shift |= held;
            Some(Event::KeyDown { key, mods })
        }
        Event::MouseDown { button, x, y, mut mods } => {
            app.real_shift = mods.shift;
            mods.shift |= held;
            Some(Event::MouseDown { button, x, y, mods })
        }
        Event::Wheel { delta, horizontal, mut mods } => {
            app.real_shift = mods.shift;
            mods.shift |= held;
            Some(Event::Wheel { delta, horizontal, mods })
        }
        Event::Mods(mut m) => {
            app.real_shift = m.shift;
            m.shift |= held;
            Some(Event::Mods(m))
        }
        e => Some(e),
    }
}

/// An input event into an `Input` (shared by the main window and popups).
fn feed_input(inp: &mut Input, e: &Event) {
    match *e {
        Event::MouseMove { x, y } => {
            inp.mx = x;
            inp.my = y;
            inp.inside = true;
        }
        Event::MouseDown { button, x, y, mods } => {
            inp.mods = mods;
            inp.button_event(button, true, x, y);
        }
        Event::MouseUp { button, x, y } => inp.button_event(button, false, x, y),
        Event::Wheel { delta, horizontal, mods } => {
            if horizontal {
                inp.hwheel += delta;
            } else {
                inp.wheel += delta;
            }
            inp.mods = mods;
        }
        Event::KeyDown { key, mods } => {
            inp.keys.push((key, mods));
            inp.mods = mods;
        }
        Event::Text(c) => inp.text.push(c),
        Event::Paste(ref t) => inp.paste.push_str(t),
        Event::MouseLeave => {
            if !inp.down.iter().any(|d| *d) {
                inp.inside = false;
            }
        }
        Event::FocusLost => {
            inp.down = [false; 3];
            inp.released[0] = true;
        }
        Event::Mods(m) => inp.mods = m,
        _ => {}
    }
}

/// The Finish dialog: what Finish does (ticks), then Finish or Cancel
/// (Enter finishes, Escape cancels). Some(true): finish; Some(false): cancel.
fn draw_finish(ui: &mut Ui, o: &mut [bool; 2], n_flags: usize) -> Option<bool> {
    let th = ui.th;
    let s = ui.s();
    let full = ui.c.bounds();
    ui.c.fill_rect(full, with_alpha(0, 140));
    let rh = ui.m.row_h;
    let w = (560 * s).min(full.w - 20 * s);
    let h = (24 * s + font::line_height(2 * s) + 14 * s + 4 * (rh + 6 * s) + rh + 30 * s).min(full.h - 20 * s);
    let b = full.center_sized(w, h);
    ui.popup_box(b);
    ui.c.push_clip(b);
    let mut y = b.y + 20 * s;
    ui.c.text(b.x + 24 * s, y, "Finish the edit", 2 * s, th.text);
    y += font::line_height(2 * s) + 14 * s;
    let rows = [
        (format!("Cut the flagged areas for good ({n_flags}): closed flags are cut, open ones dismissed"), "Areas flagged to cut (closed) are cut from the timeline; open flags and suggestions are dismissed. Transitions from Quiet times > Add transitions to the cuts."),
        ("Cut music and ambience running past the end".to_string(), "Independent audio channels (music, ambience) end where the last video clip or title ends, with a short fade-out: no black screen with sound at the end."),
    ];
    for (i, (label, tip)) in rows.iter().enumerate() {
        let r = Rect::new(b.x + 24 * s, y, b.w - 48 * s, rh);
        let cw = 18 * s;
        let cr = Rect::new(r.x, r.y + (rh - cw) / 2, cw, cw);
        if timeline_popups::chip(ui, id_n("fin-tick", i), cr, if o[i] { "x" } else { "" }, o[i]) {
            o[i] = !o[i];
        }
        ui.text_left(Rect::new(cr.right() + 8 * s, r.y, r.w - cw - 8 * s, rh), label, th.text);
        ui.tip(r, tip);
        y += rh + 6 * s;
    }
    let bw = 104 * s;
    let by = b.bottom() - rh - 16 * s;
    let mut out = None;
    if ui.accent_button(id("fin-go"), Rect::new(b.right() - 20 * s - bw, by, bw, rh), "Finish") {
        out = Some(true);
    }
    if ui.button(id("fin-cancel"), Rect::new(b.right() - 28 * s - 2 * bw, by, bw, rh), "Cancel") | ui.box_close(id("fin-x"), b) {
        out = Some(false);
    }
    ui.c.pop_clip();
    for (k, _) in &ui.inp.keys {
        match k {
            Key::Enter => out = Some(true),
            Key::Escape => out = Some(false),
            _ => {}
        }
    }
    out
}

/// The most files one import brings in, and the most read without a background job.
const IMPORT_MAX: usize = 2000;
const IMPORT_NOW_MAX: usize = 16;

/// What reading an import found.
#[derive(Default)]
struct ImportRead {
    /// Each file's info and its folder in the library ("Root/Sub").
    infos: Vec<(crate::media::MediaInfo, Option<String>)>,
    errors: Vec<String>,
    /// More than IMPORT_MAX files: the rest were left out.
    truncated: bool,
    last_dir: Option<PathBuf>,
}

/// How far a background import is (files read / found; found is 0 while folders
/// are still being listed), and its stop flag.
#[derive(Default)]
struct ImportProgress {
    done: std::sync::atomic::AtomicUsize,
    total: std::sync::atomic::AtomicUsize,
    cancel: std::sync::atomic::AtomicBool,
}

/// An import being read in the background. Dropped = stopped.
struct ImportJob {
    progress: std::sync::Arc<ImportProgress>,
    handle: Option<std::thread::JoinHandle<ImportRead>>,
    drop_at: Option<(i32, i32)>,
}

impl ImportJob {
    fn start(paths: Vec<PathBuf>, drop_at: Option<(i32, i32)>) -> ImportJob {
        let progress = std::sync::Arc::new(ImportProgress::default());
        let p = progress.clone();
        let handle = std::thread::Builder::new().name("import".into()).spawn(move || read_import(&paths, &p)).ok();
        ImportJob { progress, handle, drop_at }
    }
    /// The status line while it reads.
    fn line(&self) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        match self.progress.total.load(Relaxed) {
            0 => "Import: looking through the folders...".into(),
            n => format!("Import: reading {} of {n} files...", self.progress.done.load(Relaxed).min(n)),
        }
    }
}

impl Drop for ImportJob {
    fn drop(&mut self) {
        self.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Lists the files of an import (folders opened, sub-folders kept as library
/// folders) and reads each one's headers. A reader that crashes on a damaged
/// file only marks that file as failed.
fn read_import(paths: &[PathBuf], progress: &ImportProgress) -> ImportRead {
    use std::sync::atomic::Ordering::Relaxed;
    let mut out = ImportRead::default();
    let mut files: Vec<PathBuf> = Vec::new();
    let mut folder_of: std::collections::HashMap<PathBuf, String> = std::collections::HashMap::new();
    for p in paths {
        if p.is_dir() {
            let start = files.len();
            collect_media(p, &mut files, 0);
            let base = p.parent().map(|b| b.to_path_buf()).unwrap_or_default();
            for f in &files[start..] {
                if let Some(rel) = f.parent().and_then(|d| d.strip_prefix(&base).ok()) {
                    let s = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                    if !s.is_empty() {
                        folder_of.insert(f.clone(), s);
                    }
                }
            }
        } else {
            files.push(p.clone());
        }
        if progress.cancel.load(Relaxed) {
            return out;
        }
    }
    if files.len() > IMPORT_MAX {
        files.truncate(IMPORT_MAX);
        out.truncated = true;
    }
    progress.total.store(files.len().max(1), Relaxed);
    for p in &files {
        if progress.cancel.load(Relaxed) {
            break;
        }
        let name = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        match std::panic::catch_unwind(|| crate::media::probe(p)) {
            Ok(Ok(info)) => out.infos.push((info, folder_of.get(p).cloned())),
            Ok(Err(e)) => out.errors.push(format!("{name}: {e}")),
            Err(_) => out.errors.push(format!("{name}: the file is damaged (reading it failed)")),
        }
        if let Some(d) = p.parent() {
            out.last_dir = Some(d.to_path_buf());
        }
        progress.done.fetch_add(1, Relaxed);
    }
    out
}

/// Media files under `dir` (sorted by name, sub-folders included).
fn collect_media(dir: &std::path::Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() > IMPORT_MAX {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort_by_key(|p| p.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default());
    for p in entries {
        let hidden = p.file_name().is_some_and(|f| f.to_string_lossy().starts_with('.'));
        if hidden {
            continue;
        }
        if p.is_dir() {
            collect_media(&p, out, depth + 1);
        } else if crate::media::is_media_file(&p) {
            out.push(p);
        }
    }
}

fn draw_field(ui: &mut Ui, dock: &mut Dock, ed: &mut Editor, slot: Place, fr: Rect, actions: &mut Vec<Action>) {
    let th = ui.th;
    let m = ui.m;
    let s = m.s;
    // A field is a rounded panel with the border fade around it; the gaps
    // between fields show the background.
    let rad = 8 * s;
    ui.c.fill_round_rect(fr, rad, th.panel);
    let tabs = dock.tab_rects(slot, fr, &m);
    let bar = Rect::new(fr.x, fr.y, fr.w, Dock::tab_bar_h(&tabs, fr, &m));

    let field = dock.field(slot).clone();
    let focused = dock.focus == slot;
    let mut close = None;
    let mut pressed_tab = None;
    ui.c.push_clip(bar);
    for (i, tr) in tabs.iter().enumerate() {
        let panel = field.tabs[i];
        let active = i == field.active;
        let hovered = ui.hover(*tr);
        let cs = (m.tab_h - 10 * s).max(8);
        let close_r = Rect::new(tr.right() - cs - 6 * s, tr.cy() - cs / 2, cs, cs);
        // Active tab: bright text over a fade underline (full strength in the
        // field last used, faint in the others); others dim, a soft pill on hover.
        if active {
            let ul = Rect::new(tr.x + 6 * s, tr.bottom() - 3 * s, tr.w - 12 * s, 2 * s);
            if focused {
                ui.c.hline_fade(ul.x, ul.right(), ul.y, ul.h, th.accent, th.orange, 255);
            } else {
                ui.c.fill_round_rect(ul, s, with_alpha(th.text_faint, 160));
            }
        } else if hovered {
            ui.c.fill_round_rect(tr.shrink_xy(2 * s, 3 * s), 5 * s, th.tab_hover);
        }
        let label_r = Rect::new(tr.x + 10 * s, tr.y, tr.w - 16 * s - cs, tr.h);
        ui.text_left(label_r, panel.title(), if active { th.text } else { th.text_dim });
        ui.tip(label_r, &format!("{}: {} (drag the tab to move it; onto a field's edge for a section of its own)", panel.title(), panel.about()));

        let mut over_close = false;
        if active || hovered {
            let cb = ui.behave(id_n("tab-close", slot.key() * 32 + i), close_r);
            over_close = cb.hovered;
            ui.close_face(close_r, cb.hovered);
            if cb.clicked {
                close = Some(panel);
            }
        }
        if !over_close {
            let b = ui.press(id_n("tab", slot.key() * 32 + i), *tr);
            if b.clicked {
                pressed_tab = Some(panel);
            }
        }
    }
    ui.c.pop_clip();
    ui.c.hline(fr.x + rad / 2, fr.right() - rad / 2, bar.bottom() - 1, 1, th.border);

    let content = Rect::new(fr.x, bar.bottom(), fr.w, fr.h - bar.h);
    if ui.hover(fr) && ui.inp.pressed.iter().any(|p| *p) {
        dock.focus = slot;
    }
    // Work on the timeline (a press on it, a file dropped on it).
    let dropped = ui.inp.released[0] && ed.media_drag.as_ref().is_some_and(|d| d.active);
    if field.active_panel() == Some(PanelId::Timeline) && ui.hover(content) && (dropped || ui.inp.pressed.iter().any(|p| *p)) && dock.preview_the_timeline() {
        ed.source.playing = false;
    }
    if let Some(p) = field.active_panel() {
        ui.c.push_clip(content);
        ui.st.field_unfocused = !focused;
        panels::draw(ui, ed, p, content, actions);
        ui.st.field_unfocused = false;
        ui.c.pop_clip();
    }
    // Content never pokes out past the rounded corners; then the outline.
    ui.c.round_corners(fr, rad, th.app_bg);
    ui.outline(fr, rad, false);

    if let Some(p) = pressed_tab {
        dock.activate(slot, p);
        dock.drag = Some(dock::TabDrag { panel: p, start: (ui.inp.mx, ui.inp.my), active: false });
    }
    if let Some(p) = close {
        dock.hide(p);
    }
}

fn draw_drop_overlay(ui: &mut Ui, dock: &Dock, lay: &DockLayout, target: Option<DropTarget>, panel: PanelId) {
    let th = ui.th;
    let m = ui.m;
    let s = m.s;
    let acc = th.drop_zone;

    // Available "create field" zones, faint.
    for (slot, r) in dock.edge_zones(lay, &m) {
        let hot = matches!(target, Some(t) if t.shape == DropShape::Edge(r));
        ui.c.fill_rect(r, with_alpha(acc, if hot { 110 } else { 35 }));
        ui.c.stroke_rect(r, s, with_alpha(acc, if hot { 255 } else { 120 }));
        if hot || r.w >= ui.measure(slot.name()) {
            ui.text_center(r, slot.name(), if hot { rgb(255, 255, 255) } else { with_alpha(th.text, 160) });
        }
    }
    for (slot, c) in [(Slot::Center, dock.center_circle(lay, &m)), (Slot::BottomCenter, dock.bottom_circle(lay, &m))] {
        let Some((cx, cy, r)) = c else { continue };
        let hot = matches!(target, Some(t) if t.place.slot == slot && matches!(t.shape, DropShape::Circle(..)));
        let (cxf, cyf, rf) = (cx as f32, cy as f32, r as f32);
        ui.c.circle(cxf, cyf, rf + 3.0 * s as f32, 0.0, with_alpha(0, 120));
        ui.c.circle(cxf, cyf, rf, 0.0, with_alpha(acc, if hot { 200 } else { 70 }));
        ui.c.circle(cxf, cyf, rf, 2.0 * s as f32, with_alpha(acc, 255));
        let ir = Rect::new(cx - r / 2, cy - r / 2, r, r);
        ui.icon(ir, Icon::Plus, if hot { rgb(255, 255, 255) } else { th.text });
        let lr = Rect::new(cx - 60 * s, cy + r + 4 * s, 120 * s, m.text_h() + 4 * s);
        ui.c.fill_round_rect(lr, 3 * s, with_alpha(0, 160));
        ui.text_center(lr, slot.name(), th.text);
    }

    match target.map(|t| t.shape) {
        Some(DropShape::Field(r)) => {
            ui.c.fill_rect(r, with_alpha(acc, 45));
            ui.c.stroke_rect(r, 2 * s, acc);
        }
        Some(DropShape::TabMarker(mk)) => {
            if let Some(t) = target {
                if let Some(fr) = lay.rect(t.place) {
                    ui.c.fill_rect(fr, with_alpha(acc, 25));
                }
            }
            ui.c.fill_rect(mk, acc);
        }
        // A new section: the room it would take, and which way.
        Some(DropShape::Split(r)) => {
            ui.c.fill_round_rect(r, 6 * s, with_alpha(acc, 70));
            ui.c.stroke_rect(r, 2 * s, acc);
            let tag = if target.is_some_and(|t| t.split == Some(true)) { "New section, side by side" } else { "New section, stacked" };
            let tw = ui.measure(tag) + 16 * s;
            let tr = Rect::new(r.cx() - tw / 2, r.cy() - m.tab_h / 2, tw, m.tab_h);
            ui.c.fill_round_rect(tr, 4 * s, with_alpha(0, 170));
            ui.text_center(tr, tag, rgb(255, 255, 255));
        }
        _ => {}
    }

    // Ghost tab following the pointer.
    let title = panel.title();
    let w = ui.measure(title) + 20 * s;
    let g = Rect::new(ui.inp.mx + 12 * s, ui.inp.my + 10 * s, w, m.tab_h);
    ui.c.fill_round_rect(Rect::new(g.x + 2 * s, g.y + 2 * s, g.w, g.h), 3 * s, with_alpha(0, 100));
    ui.c.fill_round_rect(g, 3 * s, with_alpha(th.tab_active, 235));
    ui.c.fill_rect(Rect::new(g.x + 3 * s, g.y, g.w - 6 * s, 2 * s), acc);
    ui.text_center(g, title, th.text);
}

/// Track colour picker: preset swatches plus R/G/B sliders.
/// Returns true when it should close.
fn draw_color_picker(ui: &mut Ui, ed: &mut Editor) -> bool {
    const PRESETS: [u32; 16] = [
        0xFFE6_4646, 0xFFF0_782A, 0xFFF0_A02A, 0xFFE6_D23C, 0xFF8C_D23C, 0xFF46_C85A, 0xFF2E_C8B4, 0xFF28_B4E6,
        0xFF3C_8CF0, 0xFF3C_6EE6, 0xFF6E_5AE6, 0xFF96_5AE6, 0xFFC8_5AE6, 0xFFE6_5AB4, 0xFF9A_6E46, 0xFF78_828C,
    ];
    let Some((ti, ax, ay)) = ed.color_picker else { return true };
    if ti >= ed.tracks.len() {
        return true;
    }
    let th = ui.th;
    let s = ui.s();
    let sw = 18 * s;
    let gap = 4 * s;
    let w = 8 * sw + 7 * gap + 24 * s;
    // Header + swatches + three sliders + margins (all of it kept on screen).
    let h = 24 * s + 2 * (sw + gap) + 4 * s + 3 * 22 * s + 36 * s;
    let full = ui.c.bounds();
    let b = Rect::new(ax.min(full.w - w - 4 * s).max(0), ay.min(full.h - h - 8 * s).max(0), w, h);
    ui.popup_box(b);
    let inner = b.shrink(12 * s);
    let cur = ed.tracks[ti].color;
    // Title + preview
    let name = format!("{} colour", ed.tracks[ti].name);
    ui.text_left(Rect::new(inner.x, inner.y, inner.w - 30 * s, 14 * s), &name, th.text);
    ui.c.fill_round_rect(Rect::new(inner.right() - 26 * s, inner.y, 26 * s, 14 * s), 3 * s, cur);
    // Presets
    let mut y = inner.y + 22 * s;
    for (i, col) in PRESETS.iter().enumerate() {
        let r = Rect::new(inner.x + (i as i32 % 8) * (sw + gap), y + (i as i32 / 8) * (sw + gap), sw, sw);
        let bt = ui.behave(id_n("cp-preset", i), r);
        ui.c.fill_round_rect(r, 3 * s, *col);
        if *col == cur || bt.hovered {
            ui.c.stroke_rect(r.shrink(-s), s.max(1), rgb(255, 255, 255));
        }
        if bt.clicked {
            ed.tracks[ti].color = *col;
        }
    }
    y += 2 * (sw + gap) + 4 * s;
    // RGB sliders
    let cur = ed.tracks[ti].color;
    let mut ch = [((cur >> 16) & 0xFF) as f32 / 255.0, ((cur >> 8) & 0xFF) as f32 / 255.0, (cur & 0xFF) as f32 / 255.0];
    let mut changed = false;
    for (k, (label, tint)) in [("R", rgb(230, 70, 70)), ("G", rgb(70, 200, 90)), ("B", rgb(70, 120, 235))].iter().enumerate() {
        let row = Rect::new(inner.x, y, inner.w, 20 * s);
        ui.text_left(Rect::new(row.x, row.y, 12 * s, row.h), label, *tint);
        let sr = Rect::new(row.x + 16 * s, row.y, row.w - 50 * s, row.h);
        changed |= ui.slider(id_n("cp-rgb", k), sr, &mut ch[k]);
        let v = format!("{}", (ch[k] * 255.0).round() as i32);
        ui.text_right(row, &v, th.text_dim);
        y += 22 * s;
    }
    if changed {
        let to = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        ed.tracks[ti].color = rgb(to(ch[0]), to(ch[1]), to(ch[2]));
    }
    ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)
}

/// Returns true when the dialog should close.
/// The project's support (donation) page, opened by Help > About > Support
/// Tiephoid.
/// The support page on Tiephoid's website (the ways to support are kept up to
/// date there). "" would show the copy built into the program.
pub const SUPPORT_URL: &str = "https://tiephoid.com/support/";

/// The support page as a small web page: SUPPORT.md (built into the program).
pub fn support_page_html() -> String {
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut body = String::new();
    for l in include_str!("../../SUPPORT.md").lines() {
        let l = l.trim_end();
        let bold = |t: String| {
            let mut out = String::new();
            for (i, part) in t.split("**").enumerate() {
                if i % 2 == 1 {
                    out += &format!("<b>{part}</b>");
                } else {
                    out += part;
                }
            }
            out
        };
        if let Some(h) = l.strip_prefix("# ") {
            body += &format!("<h1>{}</h1>\n", esc(h));
        } else if let Some(item) = l.trim_start().strip_prefix("- ") {
            body += &format!("<li>{}</li>\n", bold(esc(item)));
        } else if l.is_empty() {
            body += "<br>\n";
        } else {
            body += &format!("{} \n", bold(esc(l)));
        }
    }
    format!("<!doctype html><html><head><meta charset=\"utf-8\"><title>Support Tiephoid</title><style>body{{font-family:sans-serif;max-width:720px;margin:40px auto;padding:0 16px;line-height:1.5;background:#101418;color:#e8ece8}}h1{{color:#5cff8a}}b{{color:#ffb050}}</style></head><body>{body}</body></html>")
}

impl Tiephoid {
    /// The Export window put away while it works.
    fn hide_export(&mut self) {
        if let Some(mut d) = self.export_dialog.take() {
            d.hide();
            self.export_bg = Some(Box::new(d));
            self.status = "It goes on in the background".into();
        }
    }

    /// The hidden Export window back in front.
    fn show_export(&mut self) {
        if let Some(mut d) = self.export_bg.take() {
            d.show_again(&self.editor);
            self.export_dialog = Some(*d);
        }
    }
}

/// Opens the support page: the website when there is one, else the page that
/// comes with the program (written into the settings folder and shown in the browser).
fn open_support() {
    if cfg!(test) {
        return; // (nothing opens on the desktop from a test)
    }
    let target = if SUPPORT_URL.is_empty() {
        let Some(p) = prefs::config_dir().map(|d| d.join("support.html")) else { return };
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if crate::app::safe_write::write_atomic(&p, support_page_html()).is_err() {
            return; // nothing to open (a settings folder that can't be written)
        }
        p.display().to_string()
    } else {
        SUPPORT_URL.to_string()
    };
    open_page(&target);
}

/// Opens a page in the user's own browser.
fn open_page(target: &str) {
    if cfg!(test) {
        return; // (nothing opens on the desktop from a test)
    }
    let prog = if cfg!(windows) { "explorer" } else { "xdg-open" };
    let _ = std::process::Command::new(prog).arg(target).spawn(); // a browser not opening leaves nothing to undo
}

/// What the support reminder was clicked for.
enum SupportPill {
    None,
    Open,
    Hide,
}

const SUPPORT_TEXT: &str = "Bring the joy home: support Tiephoid";

fn support_pill_w(ui: &Ui) -> i32 {
    let s = ui.s();
    ui.measure(SUPPORT_TEXT) + 54 * s
}

/// Seconds since start when the reminder glows: 20 s in, then every 10 minutes, for 6 s.
fn support_glow(t: f32) -> Option<f32> {
    let k = (t - 20.0).rem_euclid(600.0);
    (t >= 20.0 && k < 6.0).then_some(k)
}

/// Milliseconds until the support reminder next starts to glow.
fn support_wake_ms(t: f32) -> u32 {
    if t < 20.0 {
        return ((20.0 - t) * 1000.0) as u32 + 5;
    }
    let k = (t - 20.0).rem_euclid(600.0);
    ((600.0 - k) * 1000.0) as u32 + 5
}

/// The support reminder at the right of the status strip `inner`: a heart and
/// "Bring the joy home: support Tiephoid" in a pill that glows softly green to
/// orange for a few seconds now and then (otherwise still), with an x that
/// hides it for this session.
fn support_pill(ui: &mut Ui, inner: Rect) -> SupportPill {
    let th = ui.th;
    let s = ui.s();
    let w = support_pill_w(ui);
    let h = (inner.h - 6 * s).max(12 * s);
    let r = Rect::new(inner.right() - w, inner.y + (inner.h - h) / 2, w, h);
    let xr = Rect::new(r.right() - h, r.y, h, h);
    let main = Rect::new(r.x, r.y, r.w - h, r.h);
    let b = ui.behave(id("support-pill"), main);
    let xb = ui.behave(id("support-hide"), xr);
    // The glow: a soft swell of green-to-orange behind it, eased in and out.
    // (Screenshots: TIEPHOID_SHOT_GLOW shows it at the height of a glow.)
    let now = if cfg!(test) && std::env::var_os("TIEPHOID_SHOT_GLOW").is_some() { 23.0 } else { crate::ui::anim_time() };
    let glow = support_glow(now).map(|k| {
        ui.st.animating = true;
        let e = (k / 6.0 * std::f32::consts::PI).sin();
        (e * e * 255.0) as u32
    });
    ui.c.fill_round_rect(r, h / 2, th.panel_alt);
    if let Some(a) = glow {
        let wash = crate::gfx::mix(th.accent, th.orange, 110);
        ui.c.fill_round_rect(r, h / 2, with_alpha(wash, (a * 170 / 255) as u8));
    }
    ui.outline(r, h / 2, b.hovered || glow.is_some_and(|a| a > 140));
    // A small heart: two circles over a point.
    let (hx, hy, k) = (r.x + h / 2 + 4 * s, r.cy(), (h / 5).max(3 * s));
    let heart = if b.hovered || glow.is_some() { th.orange } else { th.accent };
    ui.c.circle((hx - k / 2) as f32, (hy - k / 3) as f32, k as f32 * 0.62, 0.0, heart);
    ui.c.circle((hx + k / 2) as f32, (hy - k / 3) as f32, k as f32 * 0.62, 0.0, heart);
    ui.c.fill_triangle([(hx - k - k / 6, hy - k / 6), (hx + k + k / 6, hy - k / 6), (hx, hy + k)], heart);
    ui.text_left(Rect::new(hx + k + 8 * s, r.y, main.right() - hx - k - 8 * s, r.h), SUPPORT_TEXT, if b.hovered || glow.is_some_and(|a| a > 60) { th.text } else { th.text_dim });
    ui.close_face(xr.shrink(3 * s), xb.hovered);
    ui.tip(main, "Tiephoid is open source. If it brings you joy, please consider supporting it: opens the support page");
    ui.tip(xr, "Hide until Tiephoid starts again");
    if xb.clicked {
        SupportPill::Hide
    } else if b.clicked {
        SupportPill::Open
    } else {
        SupportPill::None
    }
}

/// What a modal dialog was clicked for.
enum ModalUi {
    None,
    Close,
    /// About > Licence: the licence to read.
    Licence,
}

fn draw_modal(ui: &mut Ui, md: Modal) -> ModalUi {
    let th = ui.th;
    let s = ui.s();
    let full = ui.c.bounds();
    ui.c.fill_rect(full, with_alpha(0, 140));

    let lines: Vec<(&str, String)> = match md {
        Modal::About => vec![
            ("", format!("Version {VERSION}")),
            ("", "A video editor for creators, written from scratch.".into()),
            ("", "Copyright (C) 2026 Exdocious. Free and open source:".into()),
            ("", "GNU GPL version 3 or later, with the terms in NOTICE.md.".into()),
            ("", "No warranty (see LICENSE): use it at your own risk.".into()),
            ("", "If it helps you, please support it: Support Tiephoid.".into()),
            ("", "Whisper speech models: OpenAI, MIT / Apache 2.0 (see Licence).".into()),
            ("", String::new()),
            ("Platform", std::env::consts::OS.to_string()),
            ("Architecture", std::env::consts::ARCH.to_string()),
            ("Renderer", "Tiephoid software rasteriser".into()),
        ],
        Modal::Updates => return ModalUi::None, // (draws itself)
    };
    let title = match md {
        Modal::About | Modal::Updates => "Tiephoid",
    };
    let rh = ui.m.row_h;
    let key_w = lines.iter().map(|(k, _)| font::measure(k, s)).max().unwrap_or(0);
    let val_w = lines.iter().map(|(_, v)| font::measure(v, s)).max().unwrap_or(0);
    let title_scale = if md == Modal::About { 3 * s } else { 2 * s };
    let w = (key_w + val_w + 60 * s).max(font::measure(title, title_scale) + 76 * s).max(320 * s).min(full.w - 20 * s);
    let h = 50 * s + font::line_height(title_scale) + lines.len() as i32 * rh + 44 * s;
    let b = full.center_sized(w, h.min(full.h - 20 * s));

    ui.popup_box(b);
    ui.c.push_clip(b);

    let mut y = b.y + 20 * s;
    if md == Modal::About {
        // The logo and the name.
        let n = font::line_height(title_scale) as usize;
        let logo = menu::logo(n);
        ui.c.blit_argb(b.x + 20 * s, y, n, &logo);
        ui.c.text(b.x + 20 * s + n as i32 + 12 * s, y, title, title_scale, th.text);
    } else {
        ui.c.text(b.x + 20 * s, y, title, title_scale, th.text);
    }
    y += font::line_height(title_scale) + 16 * s;

    let has_keys = lines.iter().any(|(k, _)| !k.is_empty());
    for (k, v) in &lines {
        let r = Rect::new(b.x + 20 * s, y, b.w - 40 * s, rh);
        if has_keys && !k.is_empty() {
            ui.text_left(Rect::new(r.x, r.y, key_w + 10 * s, r.h), k, th.accent_hover);
            ui.text_left(Rect::new(r.x + key_w + 24 * s, r.y, r.w - key_w - 24 * s, r.h), v, th.text);
        } else {
            ui.text_left(r, v, th.text_dim);
        }
        y += rh;
    }
    let bw = 80 * s;
    let br = Rect::new(b.right() - bw - 16 * s, b.bottom() - 34 * s, bw, 24 * s);
    let mut licence = false;
    let close = ui.accent_button(id("modal-ok"), br, "OK") | ui.box_close(id("modal-x"), b);
    if md == Modal::About {
        // Support Tiephoid: the donation page.
        let sl = "Support Tiephoid";
        let sw = ui.measure(sl) + 24 * s;
        let sr = Rect::new(br.x - sw - 10 * s, br.y, sw, br.h);
        if ui.button(id("modal-support"), sr, sl) && !cfg!(test) {
            open_support();
        }
        ui.tip(sr, "Opens the support page: how to support Tiephoid");
        let ll = "Licence";
        let lw = ui.measure(ll) + 24 * s;
        let lr = Rect::new(sr.x - lw - 10 * s, br.y, lw, br.h);
        licence = ui.button(id("modal-licence"), lr, ll);
        ui.tip(lr, "The GNU GPL and Tiephoid's notice, to read. Nothing to accept: anyone may run Tiephoid");
    }
    ui.c.pop_clip();

    // Click outside the dialog closes it.
    if licence {
        ModalUi::Licence
    } else if close || (ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)) {
        ModalUi::Close
    } else {
        ModalUi::None
    }
}

impl App for Tiephoid {
    fn on_event(&mut self, e: Event) -> bool {
        // A key held down: once a press, but for typing, stepping and the like
        // (nothing is drawn again for the rest).
        let e = match e {
            Event::KeyRepeat { key, .. } if self.common_held && self.prefs.common_key == Some(key) => return false,
            Event::KeyRepeat { key, mods } => {
                self.mute_text = !self.repeat_counts(key, mods, self.ui.caret_shown);
                if self.mute_text {
                    return false;
                }
                Event::KeyDown { key, mods }
            }
            Event::Text(_) if self.mute_text => return false,
            Event::KeyDown { key, .. } => {
                self.mute_text = false;
                self.key_down = Some(key);
                if key == Key::Escape {
                    self.editor.hold = None;
                }
                e
            }
            Event::KeyUp { key } => {
                self.mute_text = false;
                if self.key_down == Some(key) {
                    self.key_down = None;
                }
                if self.editor.hold.as_ref().is_some_and(|h| h.key == key) {
                    if let Some(m) = self.editor.end_hold() {
                        self.status = m;
                    }
                }
                e
            }
            Event::FocusLost => {
                self.key_down = None;
                self.mute_text = false;
                // (Another window came in front: a mark under way ends there.)
                if self.editor.hold.as_ref().is_some_and(|h| h.ready()) {
                    self.status = self.editor.end_hold().unwrap_or_default();
                }
                self.editor.hold = None;
                e
            }
            e => e,
        };
        let Some(e) = common_key_event(self, e) else { return true };
        match e {
            Event::MouseMove { x, y } => {
                self.input.mx = x;
                self.input.my = y;
                self.input.inside = true;
            }
            Event::MouseDown { button, x, y, mods } => {
                self.input.mods = mods;
                self.input.button_event(button, true, x, y);
            }
            Event::FilesDropped { paths } => {
                // A project dropped on the window opens; media only goes into the
                // Media Library (never straight onto the timeline: drag it from there).
                let (projects, media): (Vec<PathBuf>, Vec<PathBuf>) = paths.into_iter().partition(|p| browser::is_project(p));
                if let Some(p) = projects.first() {
                    self.guard(project_ops::Then::OpenPath(p.clone()));
                } else if self.home.is_some() && !media.is_empty() {
                    // On the home screen: a new project with the files, and the editor opens
                    // (after "save changes?" when the project open has unsaved changes).
                    self.guard(project_ops::Then::NewWith(media));
                    return true;
                }
                if !media.is_empty() {
                    self.import_paths(&media, None);
                    self.ask_library(&media);
                }
            }
            Event::MouseUp { button, x, y } => self.input.button_event(button, false, x, y),
            Event::Wheel { delta, horizontal, mods } => {
                if horizontal {
                    self.input.hwheel += delta;
                } else {
                    self.input.wheel += delta;
                }
                self.input.mods = mods;
            }
            Event::KeyDown { key, mods } => {
                self.input.keys.push((key, mods));
                self.input.mods = mods;
            }
            Event::Text(c) => self.input.text.push(c),
            Event::Paste(t) => self.input.paste.push_str(&t),
            Event::KeyUp { .. } | Event::KeyRepeat { .. } => {}
            Event::Resize => {}
            Event::MouseLeave => {
                if !self.input.down.iter().any(|d| *d) {
                    self.input.inside = false;
                }
            }
            Event::FocusLost => {
                self.input.down = [false; 3];
                self.input.released[0] = true; // end any press interactions cleanly
                self.dock.drag = None;
                self.dock.split_drag = None;
            }
            Event::CloseRequested => self.close_requested = true,
            Event::SessionEnding => self.session_ending(),
            Event::Maximized(m) => self.maximized = m,
            Event::Mods(m) => self.input.mods = m,
        }
        true
    }

    fn frame(&mut self, canvas: &mut Canvas) -> FrameOutput {
        // The transport fed by a healthy audio device follows the audio clock.
        self.enforce_exclusive_playback();
        let audio_clock = self.engine.as_ref().filter(|(e, _)| e.position().is_some()).map(|(_, p)| *p);
        self.editor.tool_keep = self.prefs.tool_keep == 1;
        self.editor.tool_twice = self.prefs.tool_twice == 0;
        self.editor.tick(audio_clock);
        if let Some(m) = self.editor.hold_tick() {
            self.status = m;
        }
        self.update_audio();
        self.designer_sound_tick();
        // Clicks/keys may change state after parts of the UI were drawn; a
        // second pass with consumed input makes the frame consistent.
        let passes = if self.input.clicked_any() || !self.input.keys.is_empty() { 2 } else { 1 };
        let mut out = FrameOutput::default();
        let mut window = None;
        for p in 0..passes {
            out = self.run(canvas);
            window = window.or(out.window);
            if p == 0 {
                self.input.end_frame();
            }
        }
        out.window = window;
        if passes == 1 {
            self.input.end_frame();
        }
        // The snap distance picked above the timeline is kept for next time.
        if self.editor.view.snap_px.round() as u8 != self.prefs.snap_px {
            self.prefs.snap_px = self.editor.view.snap_px.round() as u8;
            self.save_prefs();
        }
        out
    }

    fn on_dpi(&mut self, scale: f32) {
        self.dpi_scale = scale;
        if self.auto_scale {
            self.scale = self.auto_scale_value();
        }
    }

    fn wants_gpu(&self) -> bool {
        self.prefs.gpu_draw
    }

    fn on_gpu(&mut self, renderer: Option<String>) {
        self.editor.gpu = renderer.is_some();
        self.editor.video.cpu_rgb = renderer.is_none();
        // (Started with files: what came of opening them stays readable.)
        match &renderer {
            Some(n) if self.home.is_some() => self.status = format!("GPU compositing: {n}"),
            Some(_) => {}
            None => self.status = "GPU unavailable - using CPU rendering".into(),
        }
        self.gpu_name = renderer;
    }

    fn should_quit(&self) -> bool {
        self.quit
    }

    fn popup_event(&mut self, id: u64, e: Event) -> bool {
        if matches!(e, Event::CloseRequested) {
            match id {
                POP_CC => self.cc_win = None,
                POP_QUIET => self.quiet_win = None,
                POP_PREFS => self.cancel_prefs(),
                POP_EXPORT if self.export_dialog.as_ref().is_some_and(|d| d.is_running()) => self.hide_export(),
                POP_EXPORT => self.export_dialog = None,
                POP_DESIGNER => self.designer = None,
                _ => {}
            }
            return true;
        }
        let e = match e {
            Event::KeyRepeat { key, mods } => {
                let typing = self.popup_io.get(&id).is_some_and(|io| io.1.caret_shown);
                self.mute_text = !self.repeat_counts(key, mods, typing);
                if self.mute_text {
                    return false;
                }
                Event::KeyDown { key, mods }
            }
            Event::Text(_) if self.mute_text => return false,
            Event::KeyDown { .. } => {
                self.mute_text = false;
                e
            }
            e => e,
        };
        let io = self.popup_io.entry(id).or_default();
        feed_input(&mut io.0, &e);
        true
    }

    fn popup_resized(&self, id: u64) -> bool {
        match id {
            POP_CC => self.cc_win.as_ref().is_none_or(|w| w.resized),
            POP_QUIET => self.quiet_win.as_ref().is_none_or(|w| w.resized),
            POP_PREFS => self.prefs_dialog.is_none(),
            POP_EXPORT => self.export_dialog.is_none(),
            POP_DESIGNER => self.designer.is_none(),
            _ => false,
        }
    }

    fn popup_frame(&mut self, id: u64, canvas: &mut Canvas) -> Cursor {
        let th = crate::ui::theme::current();
        let m = Metrics::new(self.ui_scale());
        canvas.clear(th.menu_bg);
        let (mut inp, mut st) = self.popup_io.remove(&id).unwrap_or_default();
        // Esc closes the window (or first its open list / the box being typed in).
        let esc = st.select.is_none() && !st.caret_shown && inp.keys.iter().any(|(k, _)| *k == Key::Escape);
        if esc && id == POP_EXPORT && self.browser.is_none() && self.export_dialog.as_ref().is_some_and(|d| d.esc_closes()) {
            self.export_dialog = None;
        }
        if esc && id == POP_PREFS && self.prefs_dialog.as_ref().is_some_and(|d| d.capture.is_none() && !d.asking()) {
            self.cancel_prefs();
        }
        st.cursor = Cursor::Arrow;
        st.caret_shown = false;
        st.ring.new_frame();
        let mut actions = Vec::new();
        let cursor;
        {
            let mut ui = Ui { c: canvas, inp: &inp, st: &mut st, th, m, blocked: false };
            match id {
                POP_CC => {
                    if let Some(w) = self.cc_win.as_mut() {
                        w.detached = true;
                        match w.draw(&mut ui, &mut self.editor) {
                            captions::CaptionsUi::None => {}
                            captions::CaptionsUi::Close => self.cc_win = None,
                            captions::CaptionsUi::Notify(msg) => self.status = msg,
                            captions::CaptionsUi::Transcribe => actions.push(Action::Transcribe),
                        }
                    }
                }
                POP_QUIET => {
                    if let Some(w) = self.quiet_win.as_mut() {
                        w.detached = true;
                        ui.blocked = ui.st.select.is_some();
                        match w.draw(&mut ui, &mut self.editor) {
                            quiet::QuietUi::None => {}
                            quiet::QuietUi::Close => self.quiet_win = None,
                            quiet::QuietUi::Changed => self.fx_dirty = true,
                            quiet::QuietUi::OpenPrefs => {
                                let mut d = PrefsDialog::new(&self.prefs);
                                d.show_quiet();
                                self.prefs_dialog = Some(d);
                            }
                            quiet::QuietUi::Notify(msg) => self.status = msg,
                            quiet::QuietUi::PlaySoundDb(n, db) => {
                                self.fx_dirty = true;
                                actions.push(Action::PlaySoundDb(n, db));
                            }
                        }
                        ui.blocked = false;
                    }
                }
                POP_PREFS => {
                    let lines = Self::project_lines(&self.editor, self.project_path.as_deref());
                    if let Some(d) = self.prefs_dialog.as_mut() {
                        d.detached = true;
                        d.project_lines = lines;
                        ui.blocked = ui.st.select.is_some();
                        match d.draw(&mut ui, &self.prefs) {
                            PrefsResult::None => {}
                            PrefsResult::Apply(p) => actions.push(Action::ApplyPrefs(Box::new(p), false)),
                            PrefsResult::Ok(p) => actions.push(Action::ApplyPrefs(Box::new(p), true)),
                            PrefsResult::Cancel => actions.push(Action::CancelPrefs),
                        }
                        ui.blocked = false;
                    }
                }
                POP_DESIGNER => {
                    // Its file browser (pictures, sounds) is drawn over it, in its window.
                    let browsing = self.browser.as_ref().is_some_and(|b| b.for_designer);
                    if let Some(d) = self.designer.as_mut() {
                        d.detached = true;
                        ui.blocked = browsing || ui.st.select.is_some();
                        let res = d.draw(&mut ui);
                        ui.blocked = false;
                        if !matches!(res, designer::DesignerUi::None) {
                            self.designer_res = Some(res);
                        }
                    }
                    if browsing {
                        if let Some(r) = self.browser.as_mut().map(|b| b.draw(&mut ui)) {
                            designer_browser_result(&mut self.designer, &mut self.browser, &mut self.last_dir, &mut self.status, r);
                        }
                    }
                }
                POP_EXPORT => {
                    if let Some(d) = self.export_dialog.as_mut() {
                        d.detached = true;
                        // Open compact select lists sit in front of the dialog.
                        ui.blocked = ui.st.select.is_some();
                        match d.draw(&mut ui, &self.editor) {
                            ExportUi::None => {}
                            ExportUi::Browse => self.browser = Some(FileBrowser::export_target(&d.path)),
                            ExportUi::Close => self.export_dialog = None,
                            ExportUi::UnmuteAll => self.editor.unmute_all(),
                            ExportUi::Hide => self.hide_export(),
                        }
                        ui.blocked = false;
                    }
                }
                _ => {}
            }
            // Compact form selects (Export / Prefs / Designer / Quiet) in front.
            crate::ui::form::draw_select(&mut ui);
            ui.draw_tip();
            if inp.released[0] {
                ui.st.active = 0;
            }
            cursor = ui.st.cursor;
        }
        inp.end_frame();
        self.popup_io.insert(id, (inp, st));
        for a in actions {
            self.apply(a);
        }
        if id == POP_DESIGNER {
            self.designer_after();
        }
        cursor
    }

    fn hit_test(&self, x: i32, y: i32) -> HitArea {
        let b = &self.bar_layout;
        // The empty part of the title bar drags the window (not while a dialog
        // or menu is open, so clicks there still close it).
        let overlay = self.dialog_open();
        if !overlay && y >= 0 && y < b.height && x > b.menus_end && x < b.buttons_x {
            HitArea::Caption
        } else {
            HitArea::Client
        }
    }
}

/// Writes the settings; a failure is shown in the status bar instead of passing unseen.
fn save_prefs_into(p: &Prefs, status: &mut String) {
    if let Err(e) = p.save() {
        *status = format!("Settings could not be saved: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{App, Event};

    /// Frame-time benchmark: TIEPHOID_BENCH_FILE=media cargo test --release bench_frames -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_frames() {
        let Ok(path) = std::env::var("TIEPHOID_BENCH_FILE") else { return };
        let mut app = Tiephoid::new(Vec::new());
        app.home = None;
        let info = crate::media::probe(std::path::Path::new(&path)).unwrap();
        let en = crate::app::editor::default_enabled_with(&info, false);
        let m = app.editor.add_media(info, en);
        app.editor.insert_media(m, 0.0, None);
        // TIEPHOID_BENCH_CLIPS=n: the file n times in a row (a long, busy timeline).
        let n: usize = std::env::var("TIEPHOID_BENCH_CLIPS").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        for _ in 1..n {
            let at = app.editor.content_end();
            app.editor.insert_media(m, at, None);
        }
        if n > 1 {
            // Whole timeline in view: every clip on screen.
            app.editor.zoom = 1440.0 / app.editor.content_end().max(1.0);
            println!("{} clips", app.editor.clips.len());
        }
        app.on_event(Event::Resize);
        let mut c = Canvas::new(1440, 860);
        for label in ["idle", "playing", "idle again"] {
            app.editor.program.playing = label == "playing";
            for _ in 0..5 {
                app.frame(&mut c);
            }
            let t0 = std::time::Instant::now();
            let n = 240;
            for _ in 0..n {
                app.frame(&mut c);
            }
            let ms = t0.elapsed().as_secs_f64() * 1000.0 / n as f64;
            println!("{label}: {ms:.2} ms per UI frame (1440 x 860, CPU)");
        }
    }

    /// Working in the editor (looking around, playing, seeking, zooming,
    /// scrolling) writes nothing to the disk: files are written only when
    /// something is saved (and autosave only when something changed).
    #[test]
    fn working_writes_nothing_to_the_disk() {
        use crate::platform::{Key, Mods};
        let mut app = Tiephoid::new(Vec::new());
        app.home = None;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/av_aac.mp4");
        let info = crate::media::probe(&path).unwrap();
        let en = crate::app::editor::default_enabled_with(&info, false);
        let m = app.editor.add_media(info, en);
        for _ in 0..3 {
            let at = app.editor.content_end();
            app.editor.insert_media(m, at, None);
        }
        app.on_event(Event::Resize);
        let mut c = Canvas::new(1440, 860);
        let before = safe_write::WRITES.with(|w| w.get());
        let none = Mods::default();
        for round in 0..400 {
            app.editor.program.playing = (round / 50) % 2 == 1;
            let ev = match round % 25 {
                3 => Some(Event::KeyDown { key: Key::Right, mods: none }),
                7 => Some(Event::KeyDown { key: Key::Home, mods: none }),
                11 => Some(Event::KeyDown { key: Key::End, mods: none }),
                13 => Some(Event::MouseMove { x: 400 + round % 600, y: 650 }),
                15 => Some(Event::Wheel { delta: 1.0, horizontal: false, mods: Mods { ctrl: true, ..none } }),
                17 => Some(Event::Wheel { delta: -1.0, horizontal: true, mods: none }),
                19 => Some(Event::Wheel { delta: -1.0, horizontal: false, mods: Mods { ctrl: true, ..none } }),
                _ => None,
            };
            if let Some(ev) = ev {
                let _ = app.on_event(ev);
            }
            app.frame(&mut c);
        }
        assert_eq!(safe_write::WRITES.with(|w| w.get()) - before, 0, "files written while working");
    }

    /// UI screenshot with real media: TIEPHOID_SHOT=out.rgba TIEPHOID_SHOT_MEDIA="a|b" cargo test --release shot_with_media -- --ignored
    #[test]
    #[ignore]
    fn shot_with_media() {
        let (Ok(out), Ok(files)) = (std::env::var("TIEPHOID_SHOT"), std::env::var("TIEPHOID_SHOT_MEDIA")) else { return };
        let mut app = Tiephoid::new(Vec::new());
        // TIEPHOID_SHOT_THEME=neon_light: the screenshot in another theme.
        if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
            crate::ui::theme::set(&t);
        }
        app.home = None;
        let mut at = 0.0;
        // TIEPHOID_SHOT_INSERT=n puts only the first n files on the timeline.
        let insert: usize = std::env::var("TIEPHOID_SHOT_INSERT").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
        for (i, f) in files.split('|').enumerate() {
            let info = crate::media::probe(std::path::Path::new(f)).unwrap();
            let en = crate::app::editor::default_enabled_with(&info, false);
            let m = app.editor.add_media(info, en);
            if i < insert {
                app.editor.insert_media(m, at, None);
                at = app.editor.content_end();
            }
        }
        if let Ok(f) = std::env::var("TIEPHOID_SHOT_FOLDER") {
            for m in app.editor.media.iter_mut() {
                m.folder = Some(f.clone());
            }
        }
        // TIEPHOID_SHOT_OFFLINE=n: the first n files shown as missing.
        if let Some(n) = std::env::var("TIEPHOID_SHOT_OFFLINE").ok().and_then(|v| v.parse::<usize>().ok()) {
            let ids: Vec<u64> = app.editor.media.iter().take(n).map(|m| m.id).collect();
            for id in ids {
                app.editor.set_offline(id, true);
            }
        }
        if std::env::var("TIEPHOID_SHOT_LIST").is_ok() {
            app.editor.lib.view = library::LibView::List;
        }
        if std::env::var("TIEPHOID_SHOT_OPEN").is_ok() {
            let keys: Vec<String> = app.editor.media.iter().map(|m| library::group_key(&m.info.file_name())).collect();
            app.editor.lib.open_folders.extend(keys);
            let files: Vec<String> = app.editor.media.iter().map(|m| format!("file:{}", m.id)).collect();
            app.editor.lib.open_folders.extend(files);
        }
        if std::env::var("TIEPHOID_SHOT_PICK").is_ok() {
            if let Some(m) = app.editor.media.first().map(|m| m.id) {
                app.editor.add_ask = true;
                app.editor.request_add(m, 0.0, None);
            }
        }
        if let Some(t) = std::env::var("TIEPHOID_SHOT_TRACKMENU").ok().and_then(|v| v.parse::<usize>().ok()) {
            app.editor.track_menu = Some((t, 240, 560));
        }
        if let Some(w) = std::env::var("TIEPHOID_SHOT_LIBW").ok().and_then(|v| v.parse::<f32>().ok()) {
            app.dock.weights[0] = w;
            app.dock.weights[1] = (0.78 - w).max(0.2);
        }
        for c in app.editor.clips.iter_mut() {
            c.dur = c.dur.min(120.0);
        }
        // TIEPHOID_SHOT_FX=<scroll>: the Effects panel, scrolled that far.
        if let Some(sc) = std::env::var("TIEPHOID_SHOT_FX").ok().and_then(|v| v.parse::<i32>().ok()) {
            app.dock.show(crate::app::panels::PanelId::Effects);
            app.editor.fx_scroll = sc;
            // TIEPHOID_SHOT_FXTAB=0 | 1 | 2: Video, Colour, Audio.
            app.editor.fx_tab = std::env::var("TIEPHOID_SHOT_FXTAB").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        }
        // TIEPHOID_SHOT_SRCMARKS=1: the Media Preview with an In and Out on its file.
        if std::env::var("TIEPHOID_SHOT_SRCMARKS").is_ok() {
            if let Some(m) = app.editor.media.first().map(|m| (m.id, m.info.duration)) {
                app.editor.select_media(m.0);
                (app.editor.src_in, app.editor.src_out) = (Some(m.1 * 0.3), Some(m.1 * 0.55));
                app.editor.source.position = m.1 * 0.4;
                app.dock.show(crate::app::panels::PanelId::MediaPreview);
            }
        }
        // TIEPHOID_SHOT_TRACKSIDE=hidden | out | pinned: Subject / tracking with its settings so.
        if let Ok(v) = std::env::var("TIEPHOID_SHOT_TRACKSIDE") {
            app.dock.show(crate::app::panels::PanelId::Tracking);
            app.editor.track_hide = v != "pinned";
            app.editor.track_peek = (v == "out").then(std::time::Instant::now);
        }
        // TIEPHOID_SHOT_HLMENU=1: a highlight with its right-click menu open.
        if std::env::var("TIEPHOID_SHOT_HLMENU").is_ok() {
            if let Some(h) = app.editor.add_highlight(1.0, 3.0) {
                app.editor.lib.hl_menu = Some((80, 200, h));
            }
        }
        // TIEPHOID_SHOT_SOCIAL=<state>: the Export window's Social half (see `shot_social`).
        if let Ok(what) = std::env::var("TIEPHOID_SHOT_SOCIAL") {
            // (The window follows Preferences > Socials: the example goes there.)
            app.prefs.socials = social::posts::example();
            // (Two Socials on the timeline, to be made as Shorts.)
            if what.starts_with("post") && app.editor.shots.is_empty() {
                let end = app.editor.content_end().max(4.0);
                for (id, name, a) in [(901, "Bonk", 0.2), (902, "Dunk", 0.6)] {
                    app.editor.shots.push(crate::app::shots::Shot { id, name: name.into(), start: end * a, end: end * a + end * 0.15 });
                }
            }
            let mut d = ExportDialog::new(&app.editor, &app.prefs);
            d.shot_social(&app.editor, &what);
            app.export_dialog = Some(d);
            let mut c = Canvas::new(1440, 860);
            app.frame(&mut c);
            std::thread::sleep(std::time::Duration::from_secs(2)); // (the player's first picture)
        }
        // TIEPHOID_SHOT_HLS=n: n highlights in the library.
        if let Some(n) = std::env::var("TIEPHOID_SHOT_HLS").ok().and_then(|v| v.parse::<usize>().ok()) {
            for i in 0..n {
                app.editor.add_highlight(i as f64, i as f64 + 1.5);
            }
        }
        // TIEPHOID_SHOT_TRANSCRIPT=1: the Transcript panel with a few lines.
        // TIEPHOID_SHOT_CC=1: a caption at the playhead, shown on the picture,
        // and the Razor tool chosen.
        if std::env::var("TIEPHOID_SHOT_CC").is_ok() {
            let t = app.editor.program.position;
            app.editor.add_caption(t, "This line is spoken right now");
            app.editor.cap_show = true;
            app.editor.tool = crate::app::editor::Tool::Razor;
        }
        if std::env::var("TIEPHOID_SHOT_TRANSCRIPT").is_ok() {
            app.dock.show(crate::app::panels::PanelId::Transcript);
            // (Models to pick from beside Transcribe.)
            if let Some(m) = voice_fit::models_dir() {
                let _ = std::fs::create_dir_all(&m);
                for f in [voice_fit::STANDARD, "speech-own-stt.tiem"] {
                    let _ = std::fs::write(m.join(f), b"x");
                }
            }
            for i in 0..6 {
                app.editor.add_caption(i as f64 * 2.0, &format!("Line number {} of the talk", i + 1));
            }
            for i in [0, 1, 3] {
                app.editor.captions[i].confirmed = true;
            }
            app.editor.program.position = 4.5;
            // TIEPHOID_SHOT_TRANSCRIPT=style: the Caption style tab, the Karaoke preset.
            if std::env::var("TIEPHOID_SHOT_TRANSCRIPT").is_ok_and(|v| v == "style") {
                app.editor.transcript.tab = 1;
                app.editor.cap_style = crate::app::captions::style_presets()[5].1.clone();
            }
        }
        // TIEPHOID_SHOT_SAMPLE=1: a sample edit showing the tools (README picture):
        // a title, quiet times, cut and review areas, a highlight, a marker, a
        // chapter and a transition between the two clips.
        let showcase = std::env::var("TIEPHOID_SHOT_SAMPLE").is_ok_and(|v| v == "showcase");
        if std::env::var("TIEPHOID_SHOT_SAMPLE").is_ok() && !showcase {
            use crate::app::editor::areas::MarkKind;
            let ed = &mut app.editor;
            ed.program.position = 3.0;
            let lower = design::builtin_presets().into_iter().find(|d| d.name == "Lower third").unwrap_or_else(|| design::builtin_presets()[0].clone());
            ed.add_title(lower);
            ed.add_area(22.0, 27.0, MarkKind::Quiet, "", true);
            ed.add_area(52.0, 55.0, MarkKind::Quiet, "", false);
            ed.add_area(118.0, 124.0, MarkKind::Quiet, "", true);
            ed.add_area(74.0, 86.0, MarkKind::Cut, "", true);
            ed.add_area(140.0, 150.0, MarkKind::Review, "Retake", false);
            ed.add_highlight(30.0, 44.0);
            ed.toggle_marker(14.0);
            ed.add_chapter(95.0);
            if let Some(c) = ed.clips.iter_mut().filter(|c| c.kind == crate::app::editor::TrackKind::Video).nth(1) {
                c.tin = Some(crate::app::transitions::Transition { kind: "iris_open".into(), dur: 2.0, ..Default::default() });
            }
            ed.zoom = 3.0;
            ed.program.position = 40.0;
        }
        // TIEPHOID_SHOT_SAMPLE=showcase (README pictures): a short travel edit from the
        // CC0 clips in docs/internal/readme-media, given in this order with
        // TIEPHOID_SHOT_INSERT=0: clouds, kitesurf, lightshow, snow-city, trains, music.
        // Trimmed shots with transitions, B-roll picture-in-picture with keyframes,
        // a speed ramp, titles, captions, music with fades and a dip, areas,
        // a highlight, a marker and a chapter.
        if showcase && app.editor.media.len() >= 6 {
            let ed = &mut app.editor;
            content_kit::showcase_edit(ed);
            // TIEPHOID_SHOT_AT=<seconds>: the playhead there, captions shown on the preview.
            if let Some(t) = std::env::var("TIEPHOID_SHOT_AT").ok().and_then(|v| v.parse::<f64>().ok()) {
                ed.program.position = t;
                ed.cap_show = true;
            }
        }
        // TIEPHOID_SHOT_AREAS=1 | quiet: the Areas panel (or its Quiet times tab) in front.
        if let Ok(v) = std::env::var("TIEPHOID_SHOT_AREAS") {
            app.dock.show(crate::app::panels::PanelId::Areas);
            app.editor.areas_tab = if v == "quiet" { 1 } else { 0 };
        }
        // TIEPHOID_SHOT_WS=1: the "save layout as workstation" prompt.
        if std::env::var("TIEPHOID_SHOT_WS").is_ok() {
            app.apply(Action::SaveWorkstation);
        }
        // TIEPHOID_SHOT_MOUSE=x,y: the pointer there (hover looks, the caption magnifier).
        if let Some((x, y)) = std::env::var("TIEPHOID_SHOT_MOUSE").ok().and_then(|v| v.split_once(',').and_then(|(a, b)| Some((a.trim().parse::<i32>().ok()?, b.trim().parse::<i32>().ok()?)))) {
            app.input.mx = x;
            app.input.my = y;
            app.input.inside = true;
        }
        // TIEPHOID_SHOT_DRAG=ctrl | alt | plain: the last file held over the timeline at SHOT_MOUSE.
        if let Ok(v) = std::env::var("TIEPHOID_SHOT_DRAG") {
            app.input.down[0] = true;
            app.input.mods.ctrl = v == "ctrl";
            app.input.mods.alt = v == "alt";
            let m = app.editor.media.last().map_or(0, |m| m.id);
            app.editor.media_drag = Some(editor::MediaDrag { media: vec![m], stream: None, start: (0, 0), active: true });
        }
        // TIEPHOID_SHOT_KEYS=1: the first video clip with three placement keyframes, selected.
        if std::env::var("TIEPHOID_SHOT_KEYS").is_ok() {
            if let Some(i) = app.editor.clips.iter().position(|c| c.kind == crate::app::editor::TrackKind::Video) {
                let c = &mut app.editor.clips[i];
                for (t, xf) in [(5.0, crate::app::compose::Transform { scale: 0.4, x: -0.3, y: -0.3, ..Default::default() }), (40.0, crate::app::compose::Transform { scale: 0.6, x: 0.25, ..Default::default() }), (90.0, crate::app::compose::Transform::default())] {
                    crate::app::compose::set_key(c, c.start + t, &xf, &crate::app::videofx::VideoFx::default(), 0.01);
                }
                app.editor.selected = vec![c.id];
                app.editor.program.position = c.start + 22.0;
            }
        }
        // TIEPHOID_SHOT_COLOUR=<scroll>: the Colour tab on a graded clip (wheels pushed), scrolled.
        if let Some(sc) = std::env::var("TIEPHOID_SHOT_COLOUR").ok().and_then(|v| v.parse::<i32>().ok()) {
            app.dock.show(crate::app::panels::PanelId::Effects);
            app.editor.fx_tab = 1;
            app.editor.fx_scroll = sc;
            // TIEPHOID_SHOT_SCOPE=1..3: that scope instead of the sample.
            app.editor.colour_view = std::env::var("TIEPHOID_SHOT_SCOPE").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
            app.editor.program.position = 30.0;
            if let Some(c) = app.editor.clips.iter_mut().find(|c| c.kind == crate::app::editor::TrackKind::Video) {
                c.vfx.wheels = [0.4, -0.3, 0.0, 0.0, -0.3, 0.35];
                c.vfx.lift = 0.05;
                c.vfx.contrast = 1.15;
                app.editor.selected = vec![c.id];
            }
        }
        // TIEPHOID_SHOT_PATH=1: the first video clip selected with a path mask (its points on the preview).
        if std::env::var("TIEPHOID_SHOT_PATH").is_ok() {
            if let Some(c) = app.editor.clips.iter_mut().find(|c| c.kind == crate::app::editor::TrackKind::Video) {
                let mut m = crate::app::compose::Mask { feather: 0.08, ..crate::app::compose::Mask::path() };
                m.add_point();
                c.xf.mask = Some(m);
                app.editor.selected = vec![c.id];
                app.editor.program.position = c.start + 20.0;
            }
        }
        // TIEPHOID_SHOT_KEY=1: the video clips green-screen keyed.
        if std::env::var("TIEPHOID_SHOT_KEY").is_ok() {
            for c in app.editor.clips.iter_mut().filter(|c| c.kind == crate::app::editor::TrackKind::Video) {
                c.xf.key = Some(crate::app::compose::ChromaKey::green());
            }
        }
        app.editor.zoom = if showcase { 23.5 } else { 6.0 };
        app.editor.zoom_pinned = std::env::var("TIEPHOID_SHOT_PIN").is_ok();
        // TIEPHOID_SHOT_SHOW=1: the timeline's Show menu open; TIEPHOID_SHOT_TOOLS=1: the Tools panel shown.
        app.editor.show_pinned = std::env::var("TIEPHOID_SHOT_SHOW").is_ok();
        if std::env::var("TIEPHOID_SHOT_TOOLS").is_ok() {
            app.dock.show(PanelId::Tools);
        }
        app.on_event(Event::Resize);
        let mut c = Canvas::new(1440, 860);
        let t0 = std::time::Instant::now();
        let fx_scroll = std::env::var("TIEPHOID_SHOT_FX").ok().and_then(|v| v.parse::<i32>().ok());
        let colour_scroll = std::env::var("TIEPHOID_SHOT_COLOUR").ok().and_then(|v| v.parse::<i32>().ok());
        loop {
            if let Some(sc) = fx_scroll {
                app.editor.fx_scroll = sc;
            }
            if let Some(sc) = colour_scroll {
                let k = crate::ui::id_n("panel-overflow", crate::app::panels::PanelId::Effects.index());
                app.ui.overflow.entry(k).or_insert((0, 0)).0 = sc;
            }
            app.frame(&mut c);
            if t0.elapsed().as_secs() > 25 || (t0.elapsed().as_secs() > 2 && !app.editor.video.busy() && !app.editor.audio.loading() && !app.editor.lib.posters.busy()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        // TIEPHOID_SHOT_PROXY=1: a real proxy of the first file, made and in use.
        if std::env::var("TIEPHOID_SHOT_PROXY").is_ok() {
            if let Some(id) = app.editor.media.first().map(|m| m.id) {
                let _ = app.editor.make_proxy(id);
                let t1 = std::time::Instant::now();
                while !app.editor.proxy_jobs.is_empty() && t1.elapsed().as_secs() < 300 {
                    app.frame(&mut c);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                eprintln!("proxy: {} in {:.1} s", app.status, t1.elapsed().as_secs_f64());
                app.editor.program.position = 30.0;
                for _ in 0..40 {
                    app.frame(&mut c);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        if let Ok(v) = std::env::var("TIEPHOID_SHOT_EXPORT") {
            let mut d = ExportDialog::new(&app.editor, &app.prefs);
            if v == "queue" {
                d.queue_twice(&app.editor);
            }
            app.export_dialog = Some(d);
            app.frame(&mut c);
        }
        // TIEPHOID_SHOT_DESIGNER=1: the Title designer (TIEPHOID_SHOT_ALT=1: Alt held).
        if std::env::var("TIEPHOID_SHOT_DESIGNER").is_ok() {
            // =card: the Name card preset (a box with words placed in it), its name selected.
            // =<file>.tietitle: that title, its first text layer selected, at 3 s.
            let which = std::env::var("TIEPHOID_SHOT_DESIGNER").unwrap_or_default();
            if which.ends_with(".tietitle") {
                let d = design::Design::from_text(&std::fs::read_to_string(&which).unwrap()).unwrap();
                let first_text = d.layers.iter().position(|l| matches!(l.content, design::Content::Text { .. })).unwrap_or(0);
                let mut dz = designer::Designer::new(None, d).shot_select(first_text);
                dz.seek(3.0);
                app.designer = Some(dz);
            } else if which == "checklist" {
                let d = design::checklist();
                let first = d.layers.iter().position(|l| matches!(l.content, design::Content::Check { .. })).unwrap_or(0);
                let mut dz = designer::Designer::new(None, d).shot_select(first);
                dz.seek(3.4);
                app.designer = Some(dz);
            } else if which == "card" {
                app.designer = Some(designer::Designer::new(None, design::name_card()).at_start().shot_select(1));
            } else {
                app.designer = Some(designer::Designer::new(None, design::builtin_presets()[1].clone()));
            }
            // TIEPHOID_SHOT_SEL=<n>: layer n selected.
            if let Ok(n) = std::env::var("TIEPHOID_SHOT_SEL") {
                app.designer = app.designer.take().map(|dz| dz.shot_select(n.parse().unwrap_or(0)));
            }
            if std::env::var("TIEPHOID_SHOT_WORD").is_ok() {
                if let Some(d) = app.designer.as_mut() {
                    d.shot_word();
                }
            }
            app.input.mods.alt = std::env::var("TIEPHOID_SHOT_ALT").is_ok();
            app.on_event(Event::Resize);
            app.frame(&mut c);
        }
        app.frame(&mut c);
        let raw: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
        std::fs::write(out, raw).unwrap();
    }

    /// A scratch folder for project-file tests.
    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tiephoid-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn app_with_edit() -> Tiephoid {
        let mut app = Tiephoid::new(Vec::new());
        app.prefs = Prefs::default();
        let a = crate::app::editor::tests_support::add(&mut app.editor, 2, 10.0);
        app.editor.insert_media(a, 0.0, None);
        app
    }

    /// Save, start over, open: the same project comes back and counts as saved.
    #[test]
    fn save_and_open_a_project() {
        let dir = scratch("roundtrip");
        let mut app = app_with_edit();
        assert!(app.is_dirty(true));
        let path = dir.join("edit.tieproj");
        assert!(app.save_to(&path));
        assert!(!app.is_dirty(true));
        let saved = app.editor.project_text(None, false);
        app.new_project();
        assert!(app.editor.clips.is_empty());
        app.open_path(&path);
        assert_eq!(app.editor.project_text(None, false), saved);
        assert!(!app.is_dirty(true));
        assert_eq!(app.project_path.as_deref(), Some(path.as_path()));
        assert_eq!(app.project_title(), "edit.tieproj");
        app.editor.toggle_marker(2.0);
        assert!(app.is_dirty(true));
        assert_eq!(app.project_title(), "edit.tieproj*");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Title designer in its own window keeps it while its file browser is
    /// open (the browser is drawn there), and a picture picked becomes a layer.
    #[test]
    fn designer_browses_in_its_own_window() {
        let mut app = app_with_edit();
        app.home = None;
        app.pop_windows = true;
        app.designer = Some(designer::Designer::new(None, design::builtin_presets()[0].clone()));
        assert!(app.designer_popped());
        app.designer_res = Some(designer::DesignerUi::PickPicture);
        app.designer_after();
        assert!(app.browser.as_ref().is_some_and(|b| b.for_designer && b.save_ext == "png"));
        assert!(app.designer_popped(), "the designer keeps its window while browsing");
        let layers = app.designer.as_ref().unwrap().design.layers.len();
        designer_browser_result(&mut app.designer, &mut app.browser, &mut app.last_dir, &mut app.status, BrowserResult::Open(std::path::PathBuf::from("C:/pics/logo.png")));
        assert!(app.browser.is_none());
        assert_eq!(app.designer.as_ref().unwrap().design.layers.len(), layers + 1);
        // Any other browser (importing media) is the main window's: the designer
        // leaves its window while it is open, as before.
        app.browser = Some(FileBrowser::new(std::env::temp_dir()));
        assert!(!app.designer_popped());
    }

    /// A new chapter's naming box: what is typed (spaces too) names it, and
    /// the keys don't reach the timeline's shortcuts (Space doesn't play).
    #[test]
    fn a_new_chapter_is_named_in_its_box() {
        let mut c = Canvas::new(1440, 860);
        let mut app = app_with_edit();
        app.home = None;
        app.frame(&mut c);
        let i = app.editor.add_chapter(4.0).unwrap();
        app.editor.name_marker(i, 400, 500);
        app.frame(&mut c);
        app.input.text = " Big opening".into();
        app.input.keys = vec![(Key::Space, Mods::default()), (Key::Char('m'), Mods::default())];
        let markers = app.editor.markers.len();
        app.frame(&mut c);
        assert!(!app.editor.program.playing, "Space typed into the name doesn't play");
        assert_eq!(app.editor.markers.len(), markers, "M typed into the name adds no marker");
        app.input.keys = vec![(Key::Enter, Mods::default())];
        app.frame(&mut c);
        assert!(app.editor.marker_naming.is_none());
        let m = app.editor.markers.iter().find(|m| (m.t - 4.0).abs() < 0.1).unwrap();
        assert!(m.name.ends_with("Big opening"), "{}", m.name);
        // Undo takes the name back first.
        app.editor.undo();
        assert!(!app.editor.markers.iter().any(|m| m.name.ends_with("Big opening")));
    }

    /// Both Support buttons open Tiephoid's support page; the copy built into the
    /// program (SUPPORT.md as HTML) stays for when there is no link.
    #[test]
    fn the_support_page_comes_with_the_program() {
        assert_eq!(SUPPORT_URL, "https://tiephoid.com/support/");
        let h = support_page_html();
        assert!(h.contains("<h1>Supporting Tiephoid</h1>"));
        assert!(h.contains("<b>") && !h.contains("**"));
        assert!(!h.contains("example.com"));
    }

    /// The first start: nothing opens (not even a project given at start) until
    /// Run portable is chosen; then the held project opens. No licence to accept.
    #[test]
    fn nothing_opens_before_run_portable_is_chosen() {
        let dir = scratch("first-start");
        let path = dir.join("held.tieproj");
        let mut a = app_with_edit();
        assert!(a.save_to(&path));
        let mut app = Tiephoid::new(Vec::new());
        app.home = None;
        app.install_dialog = Some(install_dialog::InstallDialog::welcome());
        app.held_start = Some((vec![path.clone()], None, false));
        app.start_session(Some(path.clone()));
        let mut c = Canvas::new(1200, 800);
        for _ in 0..3 {
            app.frame(&mut c);
        }
        assert!(app.project_path.is_none(), "nothing opened yet");
        assert!(!app.session, "no session yet");
        app.install_dialog = None;
        app.finish_first_start();
        assert_eq!(app.project_path.as_deref(), Some(path.as_path()));
        assert!(app.session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The tests that empty and fill the (tests' own) global library take turns.
    static GLOBAL_LIBRARY: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// Files added to the global library: music copied in, video referenced;
    /// the Library view then shows that library.
    #[test]
    fn files_go_into_the_library() {
        let _turn = GLOBAL_LIBRARY.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch("lib-add");
        let song = dir.join("Theme.mp3");
        let video = dir.join("Show.mp4");
        std::fs::write(&song, b"song").unwrap();
        std::fs::write(&video, b"video").unwrap();
        let mut app = app_with_edit();
        if let Some(g) = libstore::global_dir() {
            let _ = std::fs::remove_dir_all(&g);
        }
        let msg = app.add_to_library(libstore::Scope::Global, &[song.clone(), video.clone()], None);
        assert!(msg.contains("2 file(s)"), "{msg}");
        let g = libstore::global_dir().unwrap();
        let (items, _) = libstore::list(libstore::Scope::Global, &g);
        assert_eq!(items.len(), 2);
        let s = items.iter().find(|i| i.name == "Theme.mp3").unwrap();
        let v = items.iter().find(|i| i.name == "Show.mp4").unwrap();
        assert!(s.copied && s.path(&g).is_file() && !v.copied && v.path(&g) == video);
        assert!(app.editor.lib.shelf);
        // Without a saved project there is no local library.
        assert!(app.add_to_library(libstore::Scope::Local, &[song], None).contains("Save the project first"));
        let _ = std::fs::remove_dir_all(&g);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A library file goes straight onto the timeline: dropped there (imported,
    /// then placed where it was dropped) or put at the end from its menu.
    #[test]
    fn library_files_go_straight_onto_the_timeline() {
        let dir = scratch("lib-use");
        let wav = dir.join("Bell.wav");
        crate::app::speech_prep::write_wav_mono_16k(&wav, &vec![0.1; 16000]).unwrap();
        let mut app = app_with_edit();
        app.apply(Action::UseFilesAt(vec![wav.clone()], 300, 400));
        let id = app.editor.media.iter().find(|m| m.info.path == wav).map(|m| m.id).expect("imported");
        assert_eq!(app.editor.dropped.clone(), Some((vec![id], 300, 400)), "placed by the timeline at the drop");
        app.editor.dropped = None;
        assert!(!app.editor.clips.iter().any(|c| c.media == id));
        app.apply(Action::UseFilesAtEnd(vec![wav.clone()]));
        let end = app.editor.clips.iter().filter(|c| c.media != id).map(|c| c.end()).fold(0.0, f64::max);
        let c = app.editor.clips.iter().find(|c| c.media == id).expect("put on the timeline");
        assert!((c.start - end).abs() < 1e-6, "at the end: {} vs {end}", c.start);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Right-clicking a Global library tile opens its menu in the app (it was
    /// only drawn while a project media menu was open), and Delete asks first.
    #[test]
    fn a_library_tile_has_a_right_click_menu() {
        let _turn = GLOBAL_LIBRARY.lock().unwrap_or_else(|e| e.into_inner());
        let dir = scratch("lib-menu");
        let wav = dir.join("Bell.wav");
        crate::app::speech_prep::write_wav_mono_16k(&wav, &vec![0.1; 1600]).unwrap();
        let mut app = app_with_edit();
        app.home = None;
        let g = libstore::global_dir().unwrap();
        let _ = std::fs::remove_dir_all(&g);
        libstore::add(libstore::Scope::Global, &g, &wav, true, "Sam").unwrap();
        app.dock.show(crate::app::panels::PanelId::MediaLibrary);
        app.editor.lib.shelf = true;
        app.editor.lib.scope = Some(libstore::Scope::Global);
        let mut c = Canvas::new(1440, 860);
        app.on_event(Event::Resize);
        app.frame(&mut c);
        app.frame(&mut c);
        let mut found = false;
        'scan: for y in (60..400).step_by(10) {
            for x in (10..280).step_by(30) {
                app.on_event(Event::MouseMove { x, y });
                app.on_event(Event::MouseDown { button: crate::platform::MouseButton::Right, x, y, mods: Default::default() });
                app.on_event(Event::MouseUp { button: crate::platform::MouseButton::Right, x, y });
                app.frame(&mut c);
                if app.editor.lib.shelf_ui.menu_open() {
                    found = true;
                    break 'scan;
                }
            }
        }
        assert!(found, "right-clicking the tile opens its menu");
        app.frame(&mut c);
        assert!(app.editor.lib.shelf_ui.menu_drawn(), "and the app draws it");
        let _ = std::fs::remove_dir_all(&g);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The Colour tab keeps its picture in view: the settings scroll in a box
    /// of their own, and the panel itself doesn't scroll (the picture with it).
    #[test]
    fn colour_picture_stays_in_view() {
        let mut c = Canvas::new(1440, 860);
        let mut app = app_with_edit();
        app.home = None;
        app.dock.show(crate::app::panels::PanelId::Effects);
        app.editor.fx_tab = 1;
        app.editor.selected = app.editor.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video).map(|c| c.id).collect();
        for _ in 0..4 {
            app.frame(&mut c);
        }
        let k = crate::ui::id_n("panel-overflow", crate::app::panels::PanelId::Effects.index());
        assert_eq!(app.ui.overflow.get(&k).map(|o| o.1), Some(0), "the panel itself has nothing to scroll");
        assert!(app.editor.colour_h > 0, "the settings are in their own box");
    }

    /// Damaged project and office files: whatever is in them, loading gives a
    /// project or an error (never a crash), and the editor draws what was loaded.
    /// Values are swapped for hostile ones (negative, huge, NaN, empty) as well
    /// as bytes flipped, cut and repeated. TIEPHOID_FUZZ_ROUNDS sets the rounds.
    #[test]
    fn damaged_projects_and_offices_never_crash() {
        let rounds: usize = std::env::var("TIEPHOID_FUZZ_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(150);
        // A project using most record kinds.
        let mut app = app_with_edit();
        app.home = None;
        let v = app.editor.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Video).map(|c| c.id).unwrap();
        app.editor.add_title(design::builtin_presets()[0].clone());
        app.editor.add_caption(1.0, "Hello and welcome");
        app.editor.add_area(2.0, 3.0, crate::app::editor::areas::MarkKind::Cut, "", true);
        app.editor.add_chapter(4.0);
        app.editor.toggle_marker(6.0);
        let _ = app.editor.add_highlight(1.0, 2.0);
        let _ = app.editor.place_region("v_floater", v, 1.0);
        if let Some(c) = app.editor.clips.iter_mut().find(|c| c.id == v) {
            c.tin = Some(crate::app::transitions::Transition { kind: "dissolve".into(), dur: 1.0, ..Default::default() });
        }
        let project = app.editor.project_text(None, false);
        let office = crate::app::office::to_text(&crate::app::office::Office { name: "Show".into(), register: vec!["S01E01".into()], ..Default::default() });
        assert!(crate::app::office::from_text(&office).is_some());
        let hostile = ["-1", "0", "1e308", "-1e308", "NaN", "inf", "18446744073709551615", "-9223372036854775808", "", "99999999", "0.0000001"];
        let mut seed = 0x005E_ED0F_F1CE_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let damage = |text: &str, next: &mut dyn FnMut() -> u64| -> String {
            let mut t = text.to_string();
            for _ in 0..1 + next() % 6 {
                match next() % 3 {
                    // A value swapped for a hostile one.
                    0 | 1 => {
                        let eqs: Vec<usize> = t.match_indices('=').map(|(i, _)| i).collect();
                        if let Some(&i) = eqs.get((next() % eqs.len().max(1) as u64) as usize) {
                            let end = t[i + 1..].find(['\t', '\n']).map_or(t.len(), |k| i + 1 + k);
                            let h = hostile[(next() % hostile.len() as u64) as usize];
                            t.replace_range(i + 1..end, h);
                        }
                    }
                    // Bytes changed, cut or repeated.
                    _ => {
                        let mut b = t.into_bytes();
                        if !b.is_empty() {
                            match next() % 3 {
                                0 => {
                                    let i = (next() % b.len() as u64) as usize;
                                    b[i] ^= 1 << (next() % 7);
                                }
                                1 => b.truncate((next() % b.len() as u64) as usize),
                                _ => {
                                    let i = (next() % b.len() as u64) as usize;
                                    let n = ((next() % 400) as usize).min(b.len() - i);
                                    let c = b[i..i + n].to_vec();
                                    b.splice(i..i, c);
                                }
                            }
                        }
                        t = String::from_utf8_lossy(&b).into_owned();
                    }
                }
            }
            t
        };
        let mut c = Canvas::new(1000, 640);
        let mut failures = Vec::new();
        let loaded = std::sync::atomic::AtomicUsize::new(0);
        for r in 0..rounds {
            let text = damage(&project, &mut next);
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut a = Tiephoid::new(Vec::new());
                a.home = None;
                if a.editor.load_project_text(&text, None).is_ok() {
                    loaded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    // What was loaded is drawn, saved and loaded again.
                    a.editor.program.position = 2.5;
                    a.frame(&mut c);
                    let again = a.editor.project_text(None, false);
                    let _ = a.editor.load_project_text(&again, None);
                }
            }));
            if res.is_err() {
                failures.push((r, text.clone()));
            }
            let ot = damage(&office, &mut next);
            if std::panic::catch_unwind(|| crate::app::office::from_text(&ot)).is_err() {
                failures.push((r, ot));
            }
        }
        // Most damaged copies must still load (else the drawing isn't tested).
        let loaded = loaded.into_inner();
        assert!(loaded * 2 > rounds, "only {loaded} of {rounds} damaged projects loaded");
        if let Some((r, t)) = failures.first() {
            let f = std::env::temp_dir().join("tiephoid-project-fuzz.txt");
            let _ = std::fs::write(&f, t);
            panic!("{} of {rounds} damaged files crashed (first: round {r}, kept in {})", failures.len(), f.display());
        }
    }

    /// A title's right-click menu takes its clicks: picking an item does it,
    /// and whatever is under the menu (the timeline) doesn't react.
    #[test]
    fn title_menu_takes_its_clicks() {
        let mut c = Canvas::new(1440, 860);
        let mut app = app_with_edit();
        app.home = None;
        let i = app.editor.add_title(crate::app::design::builtin_presets()[0].clone());
        app.frame(&mut c);
        app.editor.selected.clear();
        // Over the lower part of the window (the timeline), "Duplicate" is the second row.
        let m = crate::ui::Metrics::new(1);
        let (ax, ay) = (300, 560);
        app.editor.title_menu = Some((ax, ay, i));
        let (x, y) = (ax + 40, ay + 8 + (m.row_h + 2) + (m.row_h + 2) / 2);
        let n = app.editor.titles.len();
        app.input.mx = x;
        app.input.my = y;
        app.input.inside = true;
        app.input.pressed[0] = true;
        app.input.down[0] = true;
        app.input.press_pos = (x, y);
        app.frame(&mut c);
        app.input.down[0] = false;
        app.input.released[0] = true;
        app.frame(&mut c);
        assert_eq!(app.editor.titles.len(), n + 1, "the menu's Duplicate was picked");
        assert!(app.editor.title_menu.is_none(), "the menu closed");
        assert!(app.editor.selected.is_empty(), "the timeline under the menu didn't take the click");
        assert!(app.editor.lane_menu.is_none() && app.editor.clip_menu.is_none());
    }

    /// Closing the window: no changes = closes at once; changes = asks first.
    #[test]
    fn escape_goes_back_to_the_select_tool() {
        let mut c = Canvas::new(800, 500);
        let mut app = app_with_edit();
        app.home = None;
        app.editor.tool = crate::app::editor::Tool::Highlight;
        app.input.keys = vec![(Key::Escape, Mods::default())];
        app.frame(&mut c);
        assert_eq!(app.editor.tool, crate::app::editor::Tool::Select);
    }

    #[test]
    fn tool_tiles_show_the_keys_as_bound() {
        use crate::app::editor::Tool;
        let mut c = Canvas::new(800, 500);
        let mut app = app_with_edit();
        app.home = None;
        app.apply_prefs(false);
        assert_eq!(app.editor.tool_key(Tool::Highlight), "H");
        let mut p = app.prefs.clone();
        p.keys.remove(Cmd::ToolHighlight, &prefs::Combo::parse("H").unwrap());
        p.keys.add(Cmd::ToolHighlight, prefs::Combo::parse("D").unwrap());
        app.prefs = p;
        app.apply_prefs(false);
        assert_eq!(app.editor.tool_key(Tool::Highlight), "D");
        // And D now picks it.
        app.input.keys = vec![(Key::Char('d'), Mods::default())];
        app.frame(&mut c);
        assert_eq!(app.editor.tool, Tool::Highlight);
    }

    #[test]
    fn closing_asks_to_save_changes() {
        let mut c = Canvas::new(800, 500);
        let mut clean = Tiephoid::new(Vec::new());
        clean.on_event(Event::CloseRequested);
        clean.frame(&mut c);
        assert!(clean.should_quit(), "nothing to save: closes straight away");

        let mut app = app_with_edit();
        app.on_event(Event::CloseRequested);
        app.frame(&mut c);
        assert!(!app.should_quit());
        assert!(matches!(app.ask, Some(Ask::SaveChanges(Then::Quit))));
        // Escape = Cancel: stays open.
        app.input.keys = vec![(Key::Escape, Mods::default())];
        app.frame(&mut c);
        assert!(app.ask.is_none() && !app.should_quit());
        // Ask again; "Don't Save" (second button) closes.
        app.on_event(Event::CloseRequested);
        app.frame(&mut c);
        let q = app.ask.take().unwrap();
        app.answer(q, 1);
        assert!(app.should_quit());
    }

    /// "Save" on an untitled project opens Save As; typing a name and Enter
    /// writes the file, then the pending close goes ahead.
    #[test]
    fn save_as_by_typing_a_name_then_close() {
        let dir = scratch("saveas");
        let mut c = Canvas::new(1000, 700);
        let mut app = app_with_edit();
        app.last_dir = dir.clone();
        app.on_event(Event::CloseRequested);
        app.frame(&mut c);
        let q = app.ask.take().unwrap();
        app.answer(q, 0); // Save
        let b = app.browser.as_ref().expect("Save As browser");
        assert_eq!(b.mode, browser::BrowseMode::Save);
        // Replace the suggested name.
        app.input.keys = vec![(Key::Backspace, Mods { ctrl: true, ..Default::default() }); 4];
        app.frame(&mut c);
        for ch in "My Edit".chars() {
            app.on_event(Event::Text(ch));
        }
        app.frame(&mut c);
        assert_eq!(app.browser.as_ref().unwrap().name.text, "My Edit");
        app.on_event(Event::KeyDown { key: Key::Enter, mods: Mods::default() });
        app.frame(&mut c);
        let path = dir.join("My Edit.tieproj");
        assert!(path.exists(), "project written");
        assert!(app.should_quit(), "the close went ahead after saving");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("tiephoid-project"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Shortcuts come from the key map: rebinding Split moves it to the new keys.
    #[test]
    fn rebound_shortcut_runs_its_command() {
        use crate::platform::{Key, Mods};
        let mut app = Tiephoid::new(Vec::new());
        app.home = None;
        app.prefs = Prefs::default();
        let a = crate::app::editor::tests_support::add(&mut app.editor, 1, 10.0);
        app.editor.insert_media(a, 0.0, None);
        app.editor.program.position = 4.0;
        app.editor.selected.clear();
        let split = prefs::Combo::parse("S").unwrap();
        app.prefs.keys.remove(Cmd::Split, &split);
        app.prefs.keys.add(Cmd::Split, prefs::Combo::parse("Ctrl+K").unwrap());
        let mut c = Canvas::new(800, 500);
        let n = app.editor.clips.len();
        // the old key does nothing now
        app.input.keys = vec![(Key::Char('s'), Mods::default())];
        app.frame(&mut c);
        assert_eq!(app.editor.clips.len(), n);
        app.input.keys = vec![(Key::Char('k'), Mods { ctrl: true, ..Default::default() })];
        app.frame(&mut c);
        assert_eq!(app.editor.clips.len(), n * 2, "video and audio split at the playhead");
    }

    /// Minimised windows report 0 x 0 and may still be painted (the
    /// platform layer clamps the canvas to 1 x 1): every size must render.
    /// Two people on one office episode: a save never overwrites the other's
    /// newer save (Replace keeps theirs in Backups, Keep both saves a copy), an
    /// unchanged project follows the other's save, and each sees who is on it.
    #[test]
    fn two_people_never_overwrite_each_others_saves() {
        let o = office::Office { name: "Team Test".into(), ..Default::default() };
        office::save(&o).unwrap();
        let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 1, title: "Shared".into() };
        let mut jo = Tiephoid::new(Vec::new());
        jo.prefs.user_name = "Jo".into();
        jo.apply(Action::NewEpisode(Box::new((o.clone(), ep))));
        let p = jo.project_path.clone().expect("saved");
        let mut sam = Tiephoid::new(Vec::new());
        sam.prefs.user_name = "Sam".into();
        sam.open_path(&p);
        // Both are on it, and each sees the other.
        jo.team_tick();
        sam.team_tick();
        assert_eq!(team::others(&p, "Sam").iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["Jo"]);
        // Sam saves first; Jo's save then asks instead of overwriting.
        sam.editor.add_track(crate::app::editor::TrackKind::Audio, "Sam's track");
        sam.save(None);
        assert!(sam.ask.is_none());
        let sams = std::fs::read_to_string(&p).unwrap();
        jo.editor.add_track(crate::app::editor::TrackKind::Audio, "Jo's track");
        jo.save(Some(Then::New));
        let Some(Ask::Conflict { by, then, merged, .. }) = jo.ask.clone() else { panic!("Jo's save must ask") };
        assert!(merged.unwrap_err().contains("channels"), "both added a channel: not merged");
        assert_eq!(by.map(|b| b.0).as_deref(), Some("Sam"));
        assert_eq!(then, Some(Then::New), "what was to happen next waits for the answer");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), sams, "nothing overwritten yet");
        // Replace: Sam's version kept in Backups, Jo's saved.
        let q = jo.ask.take().unwrap();
        jo.answer(q, 1);
        let backups: Vec<_> = std::fs::read_dir(p.parent().unwrap().join("Backups")).unwrap().flatten().map(|e| e.path()).collect();
        assert!(backups.iter().any(|b| std::fs::read_to_string(b).ok().as_deref() == Some(sams.as_str())), "Sam's save kept");
        assert!(std::fs::read_to_string(&p).unwrap().contains("Jo's track"));
        // Sam had no unsaved changes: Sam's project follows Jo's save (after playback).
        sam.editor.program.playing = true;
        sam.team.last_check = None;
        sam.team_tick();
        assert!(!sam.editor.project_text(None, false).contains("Jo's track"), "not during playback");
        sam.editor.program.playing = false;
        sam.team.last_check = None;
        sam.team_tick();
        assert!(sam.editor.project_text(None, false).contains("Jo's track"), "opened the newer save: {}", sam.status);
        // Sam saves again; Jo (with changes) picks Keep both: a copy, Sam's stays.
        sam.editor.add_track(crate::app::editor::TrackKind::Audio, "Sam again");
        sam.save(None);
        jo.open_path(&p); // Then::New above started a new project
        jo.team.mark_disk(None);
        jo.team.disk = Some(1); // as if opened before Sam's save
        jo.editor.add_track(crate::app::editor::TrackKind::Audio, "Jo again");
        jo.save(None);
        let q = jo.ask.take().expect("asks again");
        jo.answer(q, 0);
        let copy = jo.project_path.clone().unwrap();
        assert!(copy != p && copy.to_string_lossy().contains("Jo's copy"), "{copy:?} {}", jo.status);
        assert!(std::fs::read_to_string(&p).unwrap().contains("Sam again"), "Sam's save stays");
        assert_eq!(team::team_dir(&copy), team::team_dir(&p), "the copy belongs to the episode");
        jo.end_session();
        sam.end_session();
        let _ = std::fs::remove_dir_all(office::dir_of("Team Test").unwrap());
    }

    /// The status bar's Team pill opens the Team dialog: taking a part and
    /// adding a note land in the episode's Team folder; Escape closes it.
    #[test]
    fn team_dialog_takes_a_part_and_adds_notes() {
        let o = office::Office { name: "Team UI".into(), ..Default::default() };
        office::save(&o).unwrap();
        let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 1, title: "Pill".into() };
        let mut app = Tiephoid::new(Vec::new());
        app.prefs.user_name = "Jo".into();
        app.apply(Action::NewEpisode(Box::new((o.clone(), ep))));
        let p = app.project_path.clone().unwrap();
        let mut c = Canvas::new(1440, 860);
        let click = |app: &mut Tiephoid, c: &mut Canvas, r: Rect| {
            let (x, y) = (r.cx(), r.cy());
            app.input.mx = x;
            app.input.my = y;
            app.input.inside = true;
            app.input.pressed[0] = true;
            app.input.down[0] = true;
            app.input.press_pos = (x, y);
            app.frame(c);
            app.input.down[0] = false;
            app.input.released[0] = true;
            app.frame(c);
        };
        let find = |app: &mut Tiephoid, c: &mut Canvas, wid: u64| -> Rect {
            crate::ui::audit::start();
            app.frame(c);
            let (ws, _) = crate::ui::audit::take();
            ws.iter().find(|w| w.id == wid).map(|w| w.r).expect("drawn")
        };
        app.frame(&mut c);
        let pill = find(&mut app, &mut c, crate::ui::id("status-team"));
        click(&mut app, &mut c, pill);
        assert!(app.team_dialog.is_some(), "the pill opens the Team dialog");
        // Type a part and take it.
        app.input.text = "Intro to 2:30".into();
        if let Some(d) = app.team_dialog.as_mut() {
            d.focus_part();
        }
        app.frame(&mut c);
        let take = find(&mut app, &mut c, crate::ui::id("team-take"));
        click(&mut app, &mut c, take);
        assert_eq!(team::my_take(&p, "Jo").map(|t| t.part).as_deref(), Some("Intro to 2:30"));
        assert!(team::summary(&p).contains("Jo has: Intro to 2:30"));
        // A note, added with Enter.
        if let Some(d) = app.team_dialog.as_mut() {
            d.focus_note();
        }
        app.input.text = "Colour after the intro".into();
        app.frame(&mut c);
        app.input.keys = vec![(Key::Enter, Mods::default())];
        app.frame(&mut c);
        assert_eq!(team::notes(&p).first().map(|n| (n.name.as_str(), n.text.as_str(), n.t)), Some(("Jo", "Colour after the intro", None)));
        // A note at the playhead: ticked "At ...", it carries the moment and shows on the ruler.
        app.editor.program.position = 4.0;
        let at = find(&mut app, &mut c, crate::ui::id("team-note-at"));
        click(&mut app, &mut c, at);
        if let Some(d) = app.team_dialog.as_mut() {
            d.focus_note();
        }
        app.input.text = "Cough here".into();
        app.frame(&mut c);
        app.input.keys = vec![(Key::Enter, Mods::default())];
        app.frame(&mut c);
        assert_eq!(team::notes(&p).iter().find(|n| n.text == "Cough here").and_then(|n| n.t), Some(4.0));
        app.team.last_check = None;
        app.team_tick();
        assert_eq!(app.editor.team_notes.iter().map(|n| (n.0, n.2.as_str())).collect::<Vec<_>>(), [(4.0, "Cough here")]);
        // Clicking the note's row goes to its moment (and closes the dialog).
        app.editor.program.position = 0.0;
        app.team_dialog.as_mut().unwrap().refresh();
        let k = team::notes(&p).iter().position(|n| n.t.is_some()).unwrap();
        let row = find(&mut app, &mut c, crate::ui::id_n("team-note-go", k));
        click(&mut app, &mut c, row);
        assert!((app.editor.program.position - 4.0).abs() < 1e-6 && app.team_dialog.is_none(), "went to the note");
        app.team_dialog = Some(team_dialog::TeamDialog::default());
        app.frame(&mut c);
        // Escape leaves the box first, then closes the dialog.
        app.input.keys = vec![(Key::Escape, Mods::default())];
        app.frame(&mut c);
        app.input.keys = vec![(Key::Escape, Mods::default())];
        app.frame(&mut c);
        assert!(app.team_dialog.is_none(), "Escape closes it");
        app.end_session();
        assert!(team::others(&p, "").is_empty(), "leaving removes our working file");
        let _ = std::fs::remove_dir_all(office::dir_of("Team UI").unwrap());
    }

    /// Two people changing different things: Jo's save merges Sam's changes
    /// with Jo's (both markers end up in the project; Sam's save kept in Backups).
    #[test]
    fn different_changes_merge_into_one_save() {
        let o = office::Office { name: "Merge Test".into(), ..Default::default() };
        office::save(&o).unwrap();
        let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 1, title: "Both".into() };
        let mut jo = Tiephoid::new(Vec::new());
        jo.prefs.user_name = "Jo".into();
        jo.apply(Action::NewEpisode(Box::new((o.clone(), ep))));
        let p = jo.project_path.clone().unwrap();
        let mut sam = Tiephoid::new(Vec::new());
        sam.prefs.user_name = "Sam".into();
        sam.open_path(&p);
        use crate::app::editor::{Marker, MarkerKind};
        sam.editor.markers.push(Marker { id: 0, t: 3.0, name: "Sam's".into(), kind: MarkerKind::default() });
        sam.save(None);
        jo.editor.markers.push(Marker { id: 0, t: 8.0, name: "Jo's".into(), kind: MarkerKind::default() });
        jo.editor.program.position = 2.5;
        jo.save(None);
        let q = jo.ask.take().expect("asks");
        let Ask::Conflict { merged, .. } = &q else { panic!() };
        assert!(merged.is_ok(), "{merged:?}");
        jo.answer(q, 0); // Merge
        let names: Vec<String> = jo.editor.markers.iter().map(|m| m.name.clone()).collect();
        assert!(names.contains(&"Sam's".to_string()) && names.contains(&"Jo's".to_string()), "{names:?} {}", jo.status);
        assert!(jo.status.starts_with("Merged"), "{}", jo.status);
        assert!(!jo.is_dirty(true), "the merge is saved");
        assert_eq!(jo.editor.program.position, 2.5, "the playhead stays");
        let saved = std::fs::read_to_string(&p).unwrap();
        assert!(saved.contains("Sam's") && saved.contains("Jo's"));
        assert!(std::fs::read_dir(p.parent().unwrap().join("Backups")).unwrap().count() >= 1, "Sam's save kept");
        // Jo saving again now asks nothing (the merge is what Jo has).
        jo.editor.markers.push(Marker { id: 0, t: 9.0, name: "more".into(), kind: MarkerKind::default() });
        jo.save(None);
        assert!(jo.ask.is_none());
        jo.end_session();
        sam.end_session();
        let _ = std::fs::remove_dir_all(office::dir_of("Merge Test").unwrap());
    }

    /// A long export finishing flashes the taskbar (and chimes); a short one,
    /// or with the notice turned off in Preferences, doesn't.
    #[test]
    fn a_long_export_finishing_asks_for_attention() {
        let mut c = Canvas::new(1200, 800);
        let mut app = app_with_edit();
        app.home = None;
        for (secs, on, want) in [(30, true, true), (5, true, false), (30, false, false)] {
            app.prefs.export_notice = on;
            app.export_since = Some(std::time::Instant::now() - std::time::Duration::from_secs(secs));
            let out = app.frame(&mut c);
            assert_eq!(matches!(out.window, Some(crate::platform::WindowCmd::Attention)), want, "{secs} s, notice {on}");
            assert!(app.export_since.is_none());
        }
    }

    /// Files dragged in from outside only go into the Media Library, wherever
    /// they are dropped (the timeline too): nothing is placed on the timeline.
    #[test]
    fn files_dropped_from_outside_only_import() {
        let mut c = Canvas::new(1440, 860);
        let mut app = Tiephoid::new(Vec::new());
        app.home = None;
        app.editor.add_ask = false;
        let dir = std::env::temp_dir().join(format!("tiephoid-drop-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let n: u32 = 8000;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + n * 2).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&8000u32.to_le_bytes());
        w.extend_from_slice(&16000u32.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(n * 2).to_le_bytes());
        w.resize(w.len() + n as usize * 2, 0);
        let f = dir.join("dropped.wav");
        std::fs::write(&f, &w).unwrap();
        app.frame(&mut c);
        // Dropped with the pointer over the timeline (low in the window).
        app.on_event(Event::MouseMove { x: 600, y: 720 });
        app.on_event(Event::FilesDropped { paths: vec![f.clone()] });
        let t = std::time::Instant::now();
        while app.import_job.is_some() && t.elapsed().as_secs() < 30 {
            app.update_audio();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        for _ in 0..3 {
            app.frame(&mut c);
        }
        assert!(app.editor.media.iter().any(|m| m.info.file_name() == "dropped.wav"), "in the Media Library");
        assert!(app.editor.clips.is_empty(), "nothing put on the timeline");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder imports in the background: the window carries on, the
    /// files land in the library with their folder, and a damaged file is
    /// only reported.
    #[test]
    fn folder_import_reads_in_the_background() {
        let mut app = Tiephoid::new(Vec::new());
        let dir = std::env::temp_dir().join(format!("tiephoid-import-bg-{}", std::process::id()));
        let sub = dir.join("Clips");
        std::fs::create_dir_all(&sub).unwrap();
        // One second of 8 kHz mono silence.
        let n: u32 = 8000;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + n * 2).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&8000u32.to_le_bytes());
        w.extend_from_slice(&16000u32.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(n * 2).to_le_bytes());
        w.resize(w.len() + n as usize * 2, 0);
        std::fs::write(sub.join("tone.wav"), &w).unwrap();
        std::fs::write(sub.join("broken.mp4"), b"   ftypisom-not-really-a-movie").unwrap();
        app.import_paths(std::slice::from_ref(&sub), None);
        assert!(app.import_job.is_some(), "a folder reads in the background");
        let t = std::time::Instant::now();
        while app.import_job.is_some() && t.elapsed().as_secs() < 30 {
            app.update_audio();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(app.import_job.is_none());
        let m = app.editor.media.iter().find(|m| m.info.file_name() == "tone.wav").expect("imported");
        assert_eq!(m.folder.as_deref(), Some("Clips"));
        assert!(app.status.contains("broken.mp4"), "{}", app.status);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Launch after installing: a program that can't start leaves this window
    /// open (and says so); one that starts closes it.
    #[test]
    fn launching_the_installed_copy_closes_this_window() {
        let mut app = Tiephoid::new(Vec::new());
        app.apply(Action::LaunchInstalled(std::env::temp_dir().join("no-such-tiephoid.exe")));
        assert!(!app.quit, "nothing started: this window stays");
        assert!(app.status.starts_with("Couldn't start"), "{}", app.status);
        // Any program that exists stands in for the installed copy.
        let exe = if cfg!(windows) { std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())).join("System32").join("where.exe") } else { std::path::PathBuf::from("/bin/true") };
        if exe.is_file() {
            app.apply(Action::LaunchInstalled(exe));
            assert!(app.quit, "it started: this window closes");
        }
    }

    /// Deleting what can't be undone asks first; Cancel leaves it, Delete does it.
    #[test]
    fn deletions_ask_first() {
        let mut app = Tiephoid::new(Vec::new());
        let p = prefs::config_dir().unwrap().join("ask-delete-test.tietitle");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
        app.apply(Action::ConfirmDelete("the test preset".into(), Box::new(Action::DeleteTitlePreset(p.clone(), true))));
        let q = app.ask.take().expect("asked");
        app.answer(q.clone(), 1);
        assert!(p.exists(), "Cancel keeps it");
        app.answer(q, 0);
        assert!(!p.exists(), "Delete deletes it");
    }

    /// The timeline's wheel: Ctrl zooms, Shift goes through time, a plain (or Alt)
    /// wheel only goes up and down, never sideways, even when there is nothing to scroll.
    #[test]
    fn a_plain_wheel_on_the_timeline_never_goes_sideways() {
        let mut app = app_with_edit();
        app.home = None;
        app.editor.zoom = 40.0;
        let mut c = Canvas::new(1440, 860);
        app.frame(&mut c);
        let wheel = |app: &mut Tiephoid, c: &mut Canvas, x: i32, y: i32, mods: Mods| {
            app.on_event(Event::MouseMove { x, y });
            app.on_event(Event::Wheel { delta: 1.0, horizontal: false, mods });
            app.input.mods = mods;
            app.frame(c);
            app.input.mods = Mods::default();
        };
        // The timeline's lanes: where Ctrl+wheel zooms.
        let x = 900;
        let mut at = None;
        for y in (300..860).step_by(8) {
            let z = app.editor.zoom;
            wheel(&mut app, &mut c, x, y, Mods { ctrl: true, ..Default::default() });
            if app.editor.zoom != z {
                at = Some(y);
                app.editor.zoom = 40.0;
                break;
            }
        }
        let y = at.expect("the timeline's lanes");
        app.editor.scroll = 0.0;
        wheel(&mut app, &mut c, x, y, Mods::default());
        assert_eq!(app.editor.scroll, 0.0, "a plain wheel doesn't go through time");
        wheel(&mut app, &mut c, x, y, Mods { alt: true, ..Default::default() });
        assert_eq!(app.editor.scroll, 0.0, "nor does Alt+wheel");
        wheel(&mut app, &mut c, x, y, Mods { shift: true, ..Default::default() });
        assert!(app.editor.scroll > 0.0, "Shift+wheel goes through time");
    }

    /// The home screen covers the fields: their dividers show no resize cursor and can't be dragged.
    #[test]
    fn the_home_screen_has_no_field_dividers() {
        let mut app = Tiephoid::new(Vec::new());
        app.home = None;
        let mut c = Canvas::new(1440, 860);
        let y = 300;
        let resize = |app: &Tiephoid| matches!(app.ui.cursor, Cursor::ResizeH | Cursor::ResizeV);
        // A divider between fields, found along a line across the editor.
        let mut at = None;
        for x in 1..1440 {
            app.on_event(Event::MouseMove { x, y });
            app.frame(&mut c);
            if resize(&app) {
                at = Some(x);
                break;
            }
        }
        let x = at.expect("a divider between the fields");
        app.on_event(Event::MouseMove { x: 5, y: 5 });
        app.frame(&mut c);
        let mut h = home::Home::default();
        h.refresh();
        app.home = Some(h);
        app.on_event(Event::MouseMove { x, y });
        app.frame(&mut c);
        assert!(!resize(&app), "no resize cursor over the home screen");
        app.on_event(Event::MouseDown { button: crate::platform::MouseButton::Left, x, y, mods: Default::default() });
        app.frame(&mut c);
        assert!(app.dock.split_drag.is_none(), "no divider dragged under the home screen");
        app.on_event(Event::MouseUp { button: crate::platform::MouseButton::Left, x, y });
        app.frame(&mut c);
    }

    /// A file dropped on the home screen: a new project with it, and the editor opens;
    /// with unsaved changes open, "save changes?" is asked first (nothing added to them).
    #[test]
    fn a_file_dropped_on_home_starts_a_new_project() {
        let dir = scratch("home-drop");
        let wav = dir.join("tone.wav");
        let n: u32 = 8000;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + n * 2).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        {
            let v = 16u32;
            w.extend_from_slice(&v.to_le_bytes());
        }
        for v in [1u16, 1u16] {
            w.extend_from_slice(&v.to_le_bytes());
        }
        for v in [8000u32, 16000u32] {
            w.extend_from_slice(&v.to_le_bytes());
        }
        for v in [2u16, 16u16] {
            w.extend_from_slice(&v.to_le_bytes());
        }
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(n * 2).to_le_bytes());
        w.resize(w.len() + n as usize * 2, 0);
        std::fs::write(&wav, &w).unwrap();
        let mut c = Canvas::new(1440, 860);
        // Nothing unsaved: straight into a new project with the file.
        let mut app = Tiephoid::new(Vec::new());
        assert!(app.home.is_some());
        app.on_event(Event::FilesDropped { paths: vec![wav.clone()] });
        app.frame(&mut c);
        assert!(app.home.is_none(), "the editor opens");
        assert!(app.ask.is_none());
        assert!(app.editor.media.iter().any(|m| m.info.file_name() == "tone.wav"), "imported into the new project");
        // Unsaved changes open: asked first, and the file isn't added to that project.
        let mut app = app_with_edit();
        let clips = app.editor.clips.len();
        let mut h = home::Home::default();
        h.refresh();
        app.home = Some(h);
        app.on_event(Event::FilesDropped { paths: vec![wav.clone()] });
        app.frame(&mut c);
        assert!(app.ask.is_some(), "save changes? first");
        assert_eq!(app.editor.clips.len(), clips);
        assert!(!app.editor.media.iter().any(|m| m.info.file_name() == "tone.wav"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A key held down works once: the tool's job isn't done over and over and
    /// nothing is drawn again. Stepping and typing carry on.
    #[test]
    fn a_held_key_works_once() {
        let mut app = app_with_edit();
        app.home = None;
        let mut c = Canvas::new(1440, 860);
        let m = Mods::default();
        app.frame(&mut c);
        app.editor.program.position = 1.0;
        app.on_event(Event::KeyDown { key: Key::Char('h'), mods: m });
        app.frame(&mut c);
        assert!(app.editor.tool == Tool::Highlight);
        for _ in 0..30 {
            assert!(!app.on_event(Event::KeyRepeat { key: Key::Char('h'), mods: m }), "no redraw");
            assert!(!app.on_event(Event::Text('h')));
            app.frame(&mut c);
        }
        assert!(app.editor.highlights.is_empty(), "held: not a second press");
        app.on_event(Event::KeyUp { key: Key::Char('h') });
        app.on_event(Event::KeyDown { key: Key::Char('h'), mods: m });
        app.frame(&mut c);
        assert_eq!(app.editor.highlights.len(), 1, "a real second press does its job");
        // Stepping carries on.
        let t = app.editor.program.position;
        assert!(app.on_event(Event::KeyRepeat { key: Key::Right, mods: m }));
        app.frame(&mut c);
        assert!(app.editor.program.position > t);
        // Typing carries on.
        app.ui.caret_shown = true;
        assert!(app.on_event(Event::KeyRepeat { key: Key::Char('h'), mods: m }) && app.on_event(Event::Text('h')));
    }

    /// Hold a key to mark: off unless chosen; on, the key waits for its release.
    #[test]
    fn holding_a_key_marks_only_when_chosen() {
        let mut app = app_with_edit();
        app.home = None;
        let mut c = Canvas::new(1440, 860);
        app.frame(&mut c);
        let press = |app: &mut Tiephoid, c: &mut Canvas| {
            app.editor.program.playing = true;
            app.on_event(Event::KeyDown { key: Key::Char('a'), mods: Mods::default() });
            let mut acts = Vec::new();
            app.handle_keys(&mut acts);
            app.input.end_frame();
            let _ = c;
        };
        assert!(!app.prefs.hold_to_mark, "off at first");
        press(&mut app, &mut c);
        assert!(app.editor.hold.is_none());
        app.on_event(Event::KeyUp { key: Key::Char('a') });
        app.prefs.hold_to_mark = true;
        press(&mut app, &mut c);
        let h = app.editor.hold.as_mut().expect("noted");
        h.since = h.since.checked_sub(std::time::Duration::from_secs(2)).unwrap();
        h.last = h.start + 1.5;
        app.on_event(Event::KeyUp { key: Key::Char('a') });
        assert!(app.editor.hold.is_none());
        assert_eq!(app.editor.areas.len(), 1);
        assert!(!app.editor.areas[0].remove, "only suggested");
        // Esc gives it up.
        press(&mut app, &mut c);
        assert!(app.editor.hold.is_some());
        app.on_event(Event::KeyDown { key: Key::Escape, mods: Mods::default() });
        assert!(app.editor.hold.is_none());
    }

    #[test]
    fn new_episode_opens_saved_in_its_office() {
        let mut app = Tiephoid::new(Vec::new());
        assert!(app.home.is_some(), "home screen at start-up");
        // Keys there (an office's name being typed) don't work the editor behind it.
        app.editor.tool = crate::app::editor::Tool::Select;
        for k in ['e', 'm', 's', 'c'] {
            app.on_event(Event::KeyDown { key: Key::Char(k), mods: Default::default() });
        }
        app.frame(&mut Canvas::new(1440, 860));
        assert!(app.editor.tool == crate::app::editor::Tool::Select && app.editor.markers.is_empty());
        let o = office::Office { name: "Flow Test".into(), audio_tracks: vec![("Mic".into(), true, true)], ..Default::default() };
        office::save(&o).unwrap();
        let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 1, title: "First".into() };
        app.apply(Action::NewEpisode(Box::new((o.clone(), ep.clone()))));
        assert!(app.home.is_none(), "the episode opens");
        let p = app.project_path.clone().expect("saved at once");
        assert_eq!(p.file_name().unwrap(), "E001 - First.tieproj");
        assert_eq!(office::office_of(&p).as_deref(), Some("Flow Test"));
        assert_eq!(app.editor.episode.as_ref(), Some(&ep));
        assert!(app.editor.tracks.iter().any(|t| t.name == "Mic" && t.voice && t.cc), "office tracks");
        assert_eq!(office::load("Flow Test").unwrap().next_episode, 2, "counter moved on");
        // Re-opened, it still knows its office; File > Home shows the screen again.
        app.open_path(&p);
        assert_eq!(app.editor.episode.as_ref(), Some(&ep));
        app.apply(Action::ShowHome);
        assert!(app.home.is_some());
        let e = office::export_path(&office::load("Flow Test").unwrap(), &ep, &p, "mp4").unwrap();
        assert!(e.to_string_lossy().contains("Exports"));
        // Renamed by the supervisor: the project opens from its new place with
        // its new title, still in its office, and the recent list follows.
        let mut o2 = office::load("Flow Test").unwrap();
        let entry = office::entries(&o2).into_iter().find(|x| x.path == p).expect("listed");
        let np = office::rename_episode(&mut o2, &entry, "Renamed").unwrap();
        assert_eq!(np.file_name().unwrap(), "E001 - Renamed.tieproj");
        app.apply(Action::RenameRecent(p.clone(), np.clone()));
        let has = |x: &std::path::Path| app.prefs.recent.iter().any(|r| project_ops::same_path(r, x));
        assert!(has(&np) && !has(&p), "recent list follows the rename");
        app.open_path(&np);
        assert_eq!(app.editor.episode.as_ref().map(|e| e.title.as_str()), Some("Renamed"));
        assert_eq!(office::office_of(&np).as_deref(), Some("Flow Test"));
        let _ = std::fs::remove_dir_all(office::dir_of("Flow Test").unwrap());
    }

    /// The support reminder glows 20 s in and then every 10 minutes for 6 s,
    /// and the app wakes itself for the next glow (it's still in between).
    #[test]
    fn support_reminder_glows_now_and_then() {
        assert!(support_glow(5.0).is_none() && support_glow(19.9).is_none());
        assert!(support_glow(20.0).is_some() && support_glow(25.9).is_some());
        assert!(support_glow(26.1).is_none() && support_glow(300.0).is_none());
        assert!(support_glow(621.0).is_some(), "again 10 minutes later");
        assert_eq!(support_wake_ms(10.0), 10_005);
        let w = support_wake_ms(30.0);
        assert!((589_000..=590_010).contains(&w), "{w}");
    }

    /// Preferences opened from the home screen gets its own window (it was
    /// drawn behind the home screen and blocked everything); opening it again
    /// brings it to the front, kept as it was; pins reach the platform.
    #[test]
    fn preferences_from_home_is_its_own_window() {
        let mut app = Tiephoid::new(Vec::new());
        app.pop_windows = true;
        assert!(app.home.is_some());
        app.apply(Action::Preferences);
        let full = Rect::new(0, 0, 1440, 860);
        let m = Metrics::new(1);
        let specs = app.popup_specs(full, &m);
        let p = specs.iter().find(|s| s.id == POP_PREFS).expect("Preferences is its own window over the home screen");
        assert!(!p.on_top && p.raise == 0);
        app.prefs_dialog.as_mut().unwrap().draft.undo_steps = 777;
        app.apply(Action::Preferences);
        assert_eq!(app.prefs_dialog.as_ref().unwrap().draft.undo_steps, 777, "opened again: kept as it was");
        app.prefs_dialog.as_mut().unwrap().on_top = true;
        let p = app.popup_specs(full, &m).into_iter().find(|s| s.id == POP_PREFS).unwrap();
        assert!(p.on_top && p.raise == 1, "pinned on top, and brought to the front");
        // The quick windows' pins: off, pinned (can go behind), on top.
        app.home = None;
        app.apply(Action::OpenQuiet);
        app.quiet_win.as_mut().unwrap().pin = 2;
        assert!(app.popup_specs(full, &m).iter().any(|s| s.id == POP_QUIET && s.on_top));
    }

    /// The model picked beside Transcribe: used at once, kept in the settings, and
    /// shown in Preferences when it is open.
    #[test]
    fn the_model_picked_beside_transcribe_is_used_and_kept() {
        let mut app = Tiephoid::new(Vec::new());
        app.prefs_dialog = Some(PrefsDialog::new(&app.prefs));
        // (Other tests start apps meanwhile, which set the shared pick from their settings,
        // so this one looks at its own app: its settings, Preferences and the status.)
        app.apply(Action::PickSpeechModel("My voice v1.tiem".into()));
        assert_eq!(app.prefs.speech_model, "My voice v1.tiem");
        assert_eq!(app.prefs_dialog.as_ref().unwrap().draft.speech_model, "My voice v1.tiem");
        assert_eq!(app.status, "Transcribing with My voice v1", "used, and saved without a problem");
        assert!(app.prefs.to_text().contains("voice.model") && app.prefs.to_text().contains("My voice v1.tiem"));
        app.apply(Action::PickSpeechModel(String::new()));
        assert_eq!(app.prefs.speech_model, "");
        assert_eq!(app.status, "Transcribing with speech");
    }

    /// A file picked for Preferences or Export: the file window is as bright as
    /// anywhere else (the dimming for their own windows once lay over it), and
    /// Esc closes it alone.
    #[test]
    fn a_file_picked_for_a_dialog_is_in_front() {
        let shot = |dialog: u8, browse: bool| {
            let mut app = Tiephoid::new(Vec::new());
            app.pop_windows = true;
            app.home = None;
            if dialog == 1 {
                app.prefs_dialog = Some(PrefsDialog::new(&app.prefs));
                app.prefs_dialog.as_mut().unwrap().browse = browse.then_some(0);
            }
            if dialog == 2 {
                app.export_dialog = Some(ExportDialog::new(&app.editor, &app.prefs));
            }
            if browse && dialog != 1 {
                let mut b = FileBrowser::open_with_ext(app.last_dir.clone(), "media");
                b.for_training = Some(0);
                app.browser = Some(b);
            }
            let mut c = Canvas::new(1440, 860);
            app.frame(&mut c);
            let out = app.frame(&mut c);
            (app, out.popups.len(), c.pixels().to_vec())
        };
        let (_, _, plain) = shot(0, true);
        for dialog in [1, 2] {
            let (mut app, windows, with) = shot(dialog, true);
            assert!(app.browser.is_some() && windows == 0, "the dialog's window is away while a file is picked");
            let row = 430 * 1440;
            assert_eq!(with[row + 300..row + 1140], plain[row + 300..row + 1140], "not dimmed");
            app.on_event(Event::KeyDown { key: Key::Escape, mods: Default::default() });
            let out = app.frame(&mut Canvas::new(1440, 860));
            assert!(app.browser.is_none() && (app.prefs_dialog.is_some() || app.export_dialog.is_some()), "Esc closes the file window only");
            assert!(out.popups.len() == 1 || app.frame(&mut Canvas::new(1440, 860)).popups.len() == 1, "and the dialog is back");
            assert_ne!(shot(dialog, false).2, plain);
        }
    }

    /// The Title designer keeps changing its own title when the timeline
    /// changes under it (a title added before it moves it along the list), and
    /// stops following one deleted there instead of changing another.
    #[test]
    fn designer_follows_its_title_when_the_list_changes() {
        let mut app = Tiephoid::new(Vec::new());
        let presets = design::builtin_presets();
        app.editor.program.position = 10.0;
        let i = app.editor.add_title(presets[0].clone());
        app.apply(Action::OpenTitleDesigner(Some(i)));
        assert_eq!(app.designer.as_ref().unwrap().target, Some(0));
        // Another title goes in earlier: ours is now second.
        app.editor.program.position = 1.0;
        app.editor.add_title(presets[1].clone());
        let ours_now = app.editor.titles.iter().position(|t| t.start == 10.0).unwrap();
        assert_eq!(ours_now, 1);
        if let Some(d) = app.designer.as_mut() {
            d.design.name = "Changed in the designer".into();
            if let Some(l) = d.design.layers.get_mut(0) {
                l.name = "Moved".into();
            }
        }
        app.designer_after();
        assert_eq!(app.designer.as_ref().unwrap().target, Some(1), "found again");
        assert_eq!(app.editor.titles[1].design.layers[0].name, "Moved", "the change went to our title");
        assert_ne!(app.editor.titles[0].design.layers.first().map(|l| l.name.as_str()), Some("Moved"), "not to the other one");
        // Ours deleted on the timeline: the designer stops following (nothing else changes).
        app.editor.titles.remove(1);
        let other = app.editor.titles[0].design.clone();
        if let Some(d) = app.designer.as_mut() {
            if let Some(l) = d.design.layers.get_mut(0) {
                l.name = "Again".into();
            }
        }
        app.designer_after();
        assert_eq!(app.designer.as_ref().unwrap().target, None);
        assert_eq!(app.editor.titles[0].design, other, "the other title is untouched");
    }

    /// Popups as their own windows: each one is listed for the platform with
    /// a size and a drag strip, draws into its own canvas without problems,
    /// takes clicks there, and a click in the main window closes an unpinned
    /// quick popup.
    #[test]
    fn popups_draw_in_their_own_windows() {
        use crate::ui::audit;
        let mut app = Tiephoid::new(Vec::new());
        app.pop_windows = true;
        app.home = None;
        let a = crate::app::editor::tests_support::add(&mut app.editor, 2, 10.0);
        app.editor.insert_media(a, 0.0, None);
        app.editor.add_caption(1.0, "Hello there");
        app.on_event(Event::Resize);
        app.cc_win = Some(captions::CaptionsWindow::new());
        app.quiet_win = Some(quiet::QuietWindow::new());
        app.prefs_dialog = Some(PrefsDialog::new(&app.prefs));
        app.export_dialog = Some(ExportDialog::new(&app.editor, &app.prefs));
        let mut c = Canvas::new(1440, 860);
        let out = app.frame(&mut c);
        let ids: Vec<u64> = out.popups.iter().map(|p| p.id).collect();
        assert_eq!(ids, vec![POP_CC, POP_QUIET, POP_PREFS, POP_EXPORT]);
        for spec in &out.popups {
            assert!(spec.w > 200 && spec.h > 100 && spec.drag.2 > 50 && spec.drag.3 > 10, "{spec:?}");
            let mut pc = Canvas::new(spec.w, spec.h);
            app.popup_frame(spec.id, &mut pc);
            audit::start();
            app.popup_frame(spec.id, &mut pc);
            let (ws, ts) = audit::take();
            let problems = audit::check(&ws, &ts, Rect::new(0, 0, spec.w, spec.h), app.scale);
            assert!(problems.is_empty(), "{}: {problems:?}", spec.title);
        }
        // Captions' x (top right of its window) closes it.
        let spec = out.popups.iter().find(|p| p.id == POP_CC).unwrap().clone();
        let (x, y) = (spec.w - 17 * app.scale, 15 * app.scale);
        app.popup_event(POP_CC, Event::MouseMove { x, y });
        app.popup_event(POP_CC, Event::MouseDown { button: crate::platform::MouseButton::Left, x, y, mods: Default::default() });
        let mut pc = Canvas::new(spec.w, spec.h);
        app.popup_frame(POP_CC, &mut pc);
        app.popup_event(POP_CC, Event::MouseUp { button: crate::platform::MouseButton::Left, x, y });
        app.popup_frame(POP_CC, &mut pc);
        assert!(app.cc_win.is_none(), "x closed the Captions window");
        // Esc closes the dialogs' windows.
        for id in [POP_PREFS, POP_EXPORT] {
            let spec = out.popups.iter().find(|p| p.id == id).unwrap();
            app.popup_event(id, Event::KeyDown { key: Key::Escape, mods: Default::default() });
            app.popup_frame(id, &mut Canvas::new(spec.w, spec.h));
            assert!(app.popup_resized(id), "the main window closes it");
        }
        assert!(app.prefs_dialog.is_none() && app.export_dialog.is_none(), "Esc");
        // A click in the editor closes the unpinned Quiet times window.
        app.on_event(Event::MouseMove { x: 700, y: 500 });
        app.on_event(Event::MouseDown { button: crate::platform::MouseButton::Left, x: 700, y: 500, mods: Default::default() });
        app.frame(&mut c);
        assert!(app.quiet_win.is_none(), "clicked off");
    }

    /// Every panel and popup, at common window sizes and both UI scales:
    /// no text cut off, no button smaller than its text, nothing outside the
    /// window, no live control hidden under another (see ui::audit).
    #[test]
    /// The full-screen player's buttons work: play starts playback, +10 s
    /// moves on, and a click on a button never counts towards the double-click
    /// that leaves full screen.
    fn full_screen_buttons_respond() {
        let mut app = Tiephoid::new(Vec::new());
        let a = crate::app::editor::tests_support::add(&mut app.editor, 1, 30.0);
        app.editor.insert_media(a, 0.0, None);
        app.home = None;
        app.auto_scale = false;
        app.editor.fullscreen = Some(true);
        let mut c = Canvas::new(1440, 860);
        // Where the player puts them at 1440 x 860, scale 1.
        let bar_y = 860 - 860 * 9 / 100;
        let (play, plus10) = ((720, bar_y - 26 - 28), (720 + 28 + 14 + 44 + 14 + 22, bar_y - 26 - 28));
        let mut click = |app: &mut Tiephoid, (x, y): (i32, i32)| {
            for (down, pressed, released) in [(false, false, false), (true, true, false), (false, false, true), (false, false, false)] {
                app.input.mx = x;
                app.input.my = y;
                app.input.inside = true;
                app.input.down[0] = down;
                app.input.pressed[0] = pressed;
                app.input.released[0] = released;
                app.frame(&mut c);
            }
        };
        click(&mut app, play);
        assert!(app.editor.program.playing, "play started");
        click(&mut app, play);
        assert!(!app.editor.program.playing, "and paused");
        let before = app.editor.program.position;
        click(&mut app, plus10);
        assert!((app.editor.program.position - before - 10.0).abs() < 1e-6, "+10 s: {} -> {}", before, app.editor.program.position);
        // Two quick clicks on a button: still full screen.
        click(&mut app, plus10);
        assert!(app.editor.fullscreen.is_some(), "clicks on buttons don't leave full screen");
    }

    #[test]
    fn ui_is_usable_at_every_size() {
        use crate::ui::audit;
        let mut app = Tiephoid::new(Vec::new());
        let a = crate::app::editor::tests_support::add(&mut app.editor, 2, 10.0);
        app.editor.insert_media(a, 0.0, None);
        app.editor.toggle_marker(3.0);
        app.editor.add_caption(1.0, "Hello and welcome back to the show");
        app.editor.add_area(4.0, 5.0, crate::app::editor::areas::MarkKind::Quiet, "", true);
        app.home = None;
        app.auto_scale = false;
        // (window w, h, UI scale)
        let sizes = [(800, 500, 1), (1024, 640, 1), (1280, 720, 1), (1366, 768, 1), (1440, 860, 1), (1600, 900, 1), (1920, 1080, 1), (2560, 1440, 2), (3840, 2160, 2)];
        let mut found: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        use super::click_test::{clear, variants, STATES};
        // TIEPHOID_AUDIT_STATE=<start of a state's name>: only those; TIEPHOID_SHOT_THEME as below.
        let only = std::env::var("TIEPHOID_AUDIT_STATE").unwrap_or_default();
        if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
            crate::ui::theme::set(&t);
        }
        for state in STATES.iter().filter(|s| s.starts_with(&only)) {
            clear(&mut app);
            let variants = variants(state);
            for (vi, v) in variants.iter().enumerate() {
                for &(w, h, sc) in &sizes {
                    v(&mut app);
                    app.scale = sc;
                    app.on_event(Event::Resize);
                    app.scale = sc;
                    let mut c = Canvas::new(w, h);
                    app.frame(&mut c);
                    audit::start();
                    app.frame(&mut c);
                    let (ws, ts) = audit::take();
                    // TIEPHOID_AUDIT_SHOTS=<folder>: a PNG of every state at 1440 x 860.
                    if let (Ok(dir), true) = (std::env::var("TIEPHOID_AUDIT_SHOTS"), (w, h) == (1440, 860)) {
                        let px: Vec<u32> = c.pixels().iter().map(|p| p | 0xFF00_0000).collect();
                        // Screenshot test tool: a picture that can't be written is just missing.
                        let _ = std::fs::write(std::path::Path::new(&dir).join(format!("{state}-{vi}.png")), crate::platform::install::png_rect(&px, w as usize, h as usize));
                    }
                    for p in audit::check(&ws, &ts, Rect::new(0, 0, w, h), sc) {
                        // Overlaps count only if both would take a click there.
                        if let Some(((px, py), ia, ib)) = audit::overlap_probe(&p) {
                            app.on_event(Event::MouseMove { x: px, y: py });
                            app.frame(&mut c);
                            audit::start();
                            app.frame(&mut c);
                            let (ws2, _) = audit::take();
                            let hot = |id: u64| ws2.iter().any(|x| x.id == id && x.hot && !x.blocked);
                            app.on_event(Event::MouseMove { x: -10, y: -10 });
                            if !(hot(ia) && hot(ib)) {
                                continue;
                            }
                        }
                        let p = p.split(" @").next().unwrap_or(&p).to_string();
                        found.entry(p).or_insert_with(|| format!("{state}#{vi} at {w}x{h} scale {sc}"));
                    }
                }
            }
        }
        for (p, at) in &found {
            eprintln!("{at}: {p}");
        }
        assert!(found.is_empty(), "{} usability problem(s), listed above", found.len());
    }

    #[test]
    fn renders_at_any_window_size() {
        let mut app = Tiephoid::new(Vec::new());
        let a = crate::app::editor::tests_support::add(&mut app.editor, 2, 10.0);
        app.editor.insert_media(a, 0.0, None);
        app.editor.toggle_marker(3.0);
        app.editor.set_mark_in(1.0);
        // TIEPHOID_SHOT=file saves a 1440 x 860 render (raw RGBA) for a look at the UI
        // (TIEPHOID_SHOT_HOME: the home screen with an office, else the editor).
        if let Ok(path) = std::env::var("TIEPHOID_SHOT") {
            if let Ok(t) = std::env::var("TIEPHOID_SHOT_THEME") {
                crate::ui::theme::set(&t);
            }
            if std::env::var("TIEPHOID_SHOT_HOME").is_ok() {
                let mut o = office::Office { name: "Dog Walking Daily".into(), seasons: true, ..Default::default() };
                office::save(&o).unwrap();
                let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 1, title: "Getting happy".into() };
                let p = office::make_episode(&mut o, &ep).unwrap();
                std::fs::write(&p, "tiephoid-project	version=1
").unwrap();
                app.prefs.recent = vec![p.clone(), PathBuf::from("C:/Videos/Old edit.tieproj")];
                // Working together: Sam has taken a part and is on it now.
                let _ = team::take(&p, "Sam", "Intro to 2:30");
                let _ = team::here(&p, "Sam", 1, "Intro to 2:30");
                let mut h = home::Home::default();
                h.refresh();
                // Supervised, with a second episode deleted outside Tiephoid (missing).
                o.guard = passphrase::make("open sesame");
                let ep2 = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 2, title: "Lost one".into() };
                let p2 = office::make_episode(&mut o, &ep2).unwrap();
                let _ = std::fs::remove_dir_all(p2.parent().unwrap());
                office::save(&o).unwrap();
                h.show_office(&o.name);
                let entry = office::entries(&o).into_iter().find(|e| e.path == p).unwrap();
                match std::env::var("TIEPHOID_SHOT_HOME").as_deref() {
                    Ok("episode") => h.new_episode(&o),
                    Ok("office") => h.new_office(),
                    Ok("settings") => h.office_settings(&o),
                    Ok("delete") => h.confirm(home::Confirm::DeleteEpisode(o.name.clone(), entry)),
                    Ok("rename") => h.confirm(home::Confirm::RenameEpisode(o.name.clone(), entry)),
                    Ok("project") => h.confirm(home::Confirm::DeleteProject(PathBuf::from("C:/Videos/Old edit.tieproj"))),
                    _ => {}
                }
                app.home = Some(h);
            } else {
                app.home = None;
            }
            // TIEPHOID_SHOT_ROWS=0.5: track rows at that size (Preferences' row size).
            if let Some(v) = std::env::var("TIEPHOID_SHOT_ROWS").ok().and_then(|v| v.parse().ok()) {
                app.editor.view.row_scale = v;
            }
            // TIEPHOID_SHOT_CONFLICT=1: a save finding someone else's newer save (mergeable).
            if std::env::var_os("TIEPHOID_SHOT_CONFLICT").is_some() {
                app.ask = Some(Ask::Conflict { path: PathBuf::from("S1E003 - Getting happy.tieproj"), by: Some(("Sam".into(), 0)), then: None, merged: Ok(String::new()) });
            }
            // TIEPHOID_SHOT_MULTICAM=1: two angles cut between, the first selected (the Inspector's tools).
            if std::env::var_os("TIEPHOID_SHOT_MULTICAM").is_some() {
                let b = crate::app::editor::tests_support::add(&mut app.editor, 1, 10.0);
                let v2 = app.editor.add_track(crate::app::editor::TrackKind::Video, "Cam B");
                let at = app.editor.content_end();
                app.editor.insert_media(b, at, None);
                for c in app.editor.clips.iter_mut().filter(|c| c.media == b) {
                    c.start = 0.0;
                    if c.kind == crate::app::editor::TrackKind::Video {
                        c.track = v2;
                    }
                }
                app.editor.clips.retain(|c| c.media != b || c.kind == crate::app::editor::TrackKind::Video);
                let ids: Vec<u64> = app.editor.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video).map(|c| c.id).collect();
                app.editor.make_multicam(&ids);
                app.editor.multicam_cut(1, 4.0);
                app.editor.program.position = 5.0;
                app.editor.selected = vec![ids[0]];
                app.editor.multicam_view = true;
            }
            // TIEPHOID_SHOT_QUIET=1: quiet times marked (Areas > Quiet times); =retake: lines with Find retakes run.
            if let Ok(v) = std::env::var("TIEPHOID_SHOT_QUIET") {
                use crate::app::{captions::Caption, editor::areas::MarkKind, panels::PanelId};
                for (a, b, cut) in [(0.5, 1.4, true), (4.0, 5.0, true), (7.0, 7.8, false)] {
                    app.editor.add_area(a, b, MarkKind::Quiet, "", cut);
                }
                for (a, b, t) in [(1.5, 2.7, "a bit of preamble"), (2.7, 3.9, "a bit of testing"), (5.0, 6.0, "this looks bad lets"), (6.0, 7.0, "redo that to improve it"), (8.0, 9.5, "what the crap is that")] {
                    app.editor.captions.push(Caption { start: a, end: b, text: t.into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() });
                }
                app.editor.areas_tab = 1;
                app.editor.mark_retakes_and_foul();
                app.dock.show(if v == "retake" { PanelId::Transcript } else { PanelId::Areas });
            }
            // TIEPHOID_SHOT_SECTIONS=1: fields divided into sections (Field 1 side
            // by side, Field 3 in three stacked).
            if std::env::var_os("TIEPHOID_SHOT_SECTIONS").is_some() {
                use crate::app::panels::PanelId;
                app.dock.split_panel(PanelId::Effects, Place { slot: Slot::Left, part: 1 }, true);
                app.dock.split_panel(PanelId::History, Place { slot: Slot::Right, part: 1 }, false);
                app.dock.split_panel(PanelId::Areas, Place { slot: Slot::Right, part: 2 }, false);
            }
            // TIEPHOID_SHOT_WS=<name>: that workspace. TIEPHOID_SHOT_MENU=<menu>[,<row>]:
            // that menu open (and the list beside row <row>).
            if let Ok(w) = std::env::var("TIEPHOID_SHOT_WS") {
                app.apply(Action::UseWorkstation(w));
            }
            if let Ok(m) = std::env::var("TIEPHOID_SHOT_MENU") {
                let mut it = m.split(',').filter_map(|x| x.trim().parse::<usize>().ok());
                if let Some(n) = it.next() {
                    app.menu.open = Some(n);
                    app.menu.sub = it.next().map(|r| (n, r));
                }
            }
            // TIEPHOID_SHOT_TITLES=1: the Titles panel; "custom": with two
            // custom titles in categories (saved in the test settings folder).
            if let Ok(v) = std::env::var("TIEPHOID_SHOT_TITLES") {
                app.dock.show(crate::app::panels::PanelId::Titles);
                if v == "custom" {
                    for (n, c) in [("Intro card", "Intros"), ("Outro card", "Outros")] {
                        let mut d = crate::app::design::builtin_presets()[1].clone();
                        d.category = c.into();
                        let _ = crate::app::design::save_preset(&d, n);
                    }
                }
            }
            // TIEPHOID_SHOT_TOOL=suggest|chapter|crop: that tool in hand (the Shift
            // variants orange on the bar; Crop with a clip selected).
            if let Ok(t) = std::env::var("TIEPHOID_SHOT_TOOL") {
                let (tool, alt) = match t.as_str() {
                    "suggest" => (Tool::Area, true),
                    "chapter" => (Tool::Marker, true),
                    _ => (Tool::Crop, false),
                };
                app.editor.tool = tool;
                app.editor.tool_alt = alt;
                if tool == Tool::Crop {
                    app.editor.selected = app.editor.clips.iter().filter(|c| c.kind == editor::TrackKind::Video).map(|c| c.id).take(1).collect();
                }
            }
            // TIEPHOID_SHOT_WHISPER=<language code>|licences: the Transcript panel's speech
            // model list open on that language (Turbo picked), or its Licences page.
            if let Ok(v) = std::env::var("TIEPHOID_SHOT_WHISPER") {
                app.dock.show(crate::app::panels::PanelId::Transcript);
                let lang = if v == "licences" { "en" } else { v.as_str() };
                let pick = format!("whisper:turbo:{lang}");
                let mut p = crate::app::transcript::Picker::new(Rect::new(0, 0, 0, 0), &pick);
                p.licences = v == "licences";
                app.editor.transcript.picker = Some(p);
                app.prefs.speech_model = pick.clone();
                crate::app::voice_fit::set_pick(&pick);
            }
            // TIEPHOID_SHOT_AUTOTR=1: the Transitions panel with Auto transitions open and on.
            if std::env::var_os("TIEPHOID_SHOT_AUTOTR").is_some() {
                app.dock.show(crate::app::panels::PanelId::Transitions);
                // "closed": the section shut (the panel's own layout).
                let open = std::env::var("TIEPHOID_SHOT_AUTOTR").is_ok_and(|v| v != "closed");
                app.editor.auto_tr_open = open;
                app.editor.smooth.enabled = open;
            }
            // TIEPHOID_SHOT_TRACKP=1: the tracking panel with two tracked subjects
            // (a box and a point; one with an unsure stretch) on the first video clip.
            if std::env::var_os("TIEPHOID_SHOT_TRACKP").is_some() {
                use crate::app::tracker::TrackPt;
                app.dock.show(crate::app::panels::PanelId::Tracking);
                if let Some(c) = app.editor.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Video).cloned() {
                    app.editor.selected = vec![c.id];
                    app.editor.track_drive = 4;
                    (app.editor.track_zoom, app.editor.track_zoom_end) = (1.5, 2.5);
                    (app.editor.track_set.ease_in, app.editor.track_set.ease_out) = (1.0, 0.8);
                    let u = c.in_point;
                    let a = app.editor.pick_subject(c.id, u, (0.3, 0.5, 0.12, 0.2), false);
                    app.editor.subject_sel = 0;
                    let _ = app.editor.pick_subject(c.id, u, (0.7, 0.3, 0.0, 0.0), true);
                    for q in app.editor.subjects.iter_mut() {
                        let box_ = q.id == a;
                        q.path = (0..96)
                            .map(|k| {
                                let t = k as f64 / 12.0;
                                let (x, y) = if box_ { (0.3 + 0.25 * (t as f32 / 8.0), 0.5 + 0.08 * (t as f32 * 0.9).sin()) } else { (0.7 - 0.1 * (t as f32 / 8.0), 0.3 + 0.03 * (t as f32 * 1.7).sin()) };
                                let sure = if box_ && (40..52).contains(&k) { if (44..48).contains(&k) { 0.2 } else { 0.45 } } else { 0.9 };
                                TrackPt { t: u + t, x, y, sure, size: 1.0, turn: 0.0 }
                            })
                            .collect();
                    }
                    app.editor.subject_sel = a;
                    app.editor.program.position = c.start + 3.0;
                    if std::env::var_os("TIEPHOID_SHOT_TRACKP_TUNE").is_some() {
                        app.editor.track_tune = true;
                    }
                    if let Some(at) = std::env::var("TIEPHOID_SHOT_TRACKP_AT").ok().and_then(|v| v.parse::<f64>().ok()) {
                        app.editor.program.position = c.start + at;
                    }
                    // TIEPHOID_SHOT_TRACKP_RANGE=1: a marker, a chapter and a Social; the range between the markers.
                    if std::env::var_os("TIEPHOID_SHOT_TRACKP_RANGE").is_some() {
                        app.editor.toggle_marker(c.start + 1.5);
                        app.editor.push_marker(c.start + 6.5, "Part 2", crate::app::editor::MarkerKind::Chapter);
                        let _ = app.editor.add_shot(c.start + 0.5, c.start + 2.5);
                        let at = |t: f64| app.editor.markers.iter().find(|m| (m.t - t).abs() < 0.02).map_or(0, |m| m.id);
                        let (m1, m2) = (at(c.start + 1.5), at(c.start + 6.5));
                        let _ = app.editor.set_track_range(Some(crate::app::track::TrackRange::Marks(m1, m2)), app.editor.program.position);
                    }
                    let _ = app.editor.apply_subject(app.editor.program.position);
                }
            }
            // TIEPHOID_SHOT_TORN=1: two closed areas, and music that isn't cut with them.
            if std::env::var_os("TIEPHOID_SHOT_TORN").is_some() {
                use crate::app::editor::{areas::MarkKind, Follow, TrackKind};
                let ed = &mut app.editor;
                let m = crate::app::editor::tests_support::add(ed, 1, 9.0);
                let tr = ed.add_track(TrackKind::Audio, "Rain");
                ed.tracks[tr].follow = Follow::Never;
                if let Some(mut c) = ed.clips.iter().find(|c| c.kind == TrackKind::Audio).cloned() {
                    (c.id, c.link, c.track, c.start, c.dur, c.media, c.label) = (ed.new_id(), ed.new_id(), tr, 0.5, 9.0, m, "Rain.wav".into());
                    ed.clips.push(c);
                }
                ed.view.row_scale = 1.4;
                ed.vscroll[1] = 10_000;
                ed.add_area(2.5, 4.0, MarkKind::Cut, "", true);
                ed.add_area(6.0, 6.8, MarkKind::Quiet, "", true);
                ed.selected.clear();
                ed.zoom = 95.0;
            }
            // TIEPHOID_SHOT_SPEED=1: the first video clip with a speed zone (fast,
            // a step into slow motion, back to normal), selected (the Inspector's rows).
            if std::env::var_os("TIEPHOID_SHOT_SPEED").is_some() {
                use crate::app::ramp::RampKey;
                if let Some(c) = app.editor.clips.iter().find(|c| c.kind == crate::app::editor::TrackKind::Video).cloned() {
                    let u = c.in_point;
                    let keys = vec![
                        RampKey { at: u + 1.0, speed: 1.0 },
                        RampKey { at: u + 1.5, speed: 4.0 },
                        RampKey { at: u + 5.5, speed: 4.0 },
                        RampKey { at: u + 5.5, speed: 0.25 },
                        RampKey { at: u + 6.5, speed: 0.25 },
                        RampKey { at: u + 7.5, speed: 1.0 },
                    ];
                    let _ = app.editor.set_ramp(c.id, keys, "Speed zone");
                    app.editor.selected = app.editor.group_of(c.id);
                    app.editor.program.position = c.start + 3.0;
                }
            }
            // TIEPHOID_SHOT_TEAM=1: the Team dialog on an office episode.
            if std::env::var_os("TIEPHOID_SHOT_TEAM").is_some() {
                let mut o = office::Office { name: "Dog Walking Daily".into(), seasons: true, ..Default::default() };
                let _ = office::save(&o);
                let ep = office::EpisodeInfo { office: o.name.clone(), season: 1, episode: 3, title: "Team shot".into() };
                let p = office::make_episode(&mut o, &ep).unwrap();
                let _ = team::here(&p, "Sam", 1, "Intro to 2:30");
                let _ = team::take(&p, "Sam", "Intro to 2:30");
                let _ = team::here(&p, "Jo", 1, "");
                let _ = team::take(&p, "Jo", "");
                let _ = team::add_note(&p, "Sam", "Music at 1:10 is from the global library");
                let _ = team::add_note(&p, "Jo", "Colour still to do after the intro");
                let _ = team::add_note_at(&p, "Sam", "Cut this cough", Some(70.0));
                if let Some(n) = team::notes(&p).into_iter().find(|n| n.text == "Cut this cough") {
                    let _ = team::add_reply(&p, "Jo", &n.id(), "Cut, and the breath after it");
                }
                if let Some(n) = team::notes(&p).into_iter().find(|n| n.text.starts_with("Music")) {
                    let _ = team::set_done(&p, "Jo", &n.id(), true);
                }
                app.project_path = Some(p.clone());
                app.team.here_for = Some(p.clone());
                app.team.others = team::others(&p, "Jo");
                app.prefs.user_name = "Jo".into();
                app.team_dialog = Some(team_dialog::TeamDialog::default());
            }
            // TIEPHOID_SHOT_CHANFX=1: the first audio channel's effects window, a few on.
            if std::env::var_os("TIEPHOID_SHOT_CHANFX").is_some() {
                if let Some(t) = app.editor.tracks.iter().position(|t| t.kind == crate::app::editor::TrackKind::Audio) {
                    let tr = &mut app.editor.tracks[t];
                    (tr.voice, tr.cc) = (true, true);
                    tr.cfx.highpass = Some(80.0);
                    tr.cfx.denoise = Some(0.5);
                    tr.cfx.comp = Some((-18.0, 3.0));
                    app.editor.chan_fx = Some((t, 300, 330));
                }
            }
            if let Ok(v) = std::env::var("TIEPHOID_SHOT_EXPORT") {
                let mut d = ExportDialog::new(&app.editor, &app.prefs);
                // TIEPHOID_SHOT_EXPORT=queue: two exports queued.
                if v == "queue" {
                    d.queue_twice(&app.editor);
                }
                // =sound: the sound tracks page (English, Spanish); =ask: the
                // question about a muted channel.
                if v == "sound" || v == "ask" || v == "several" {
                    d.shot_sound(&mut app.editor, v == "ask");
                    if v == "several" {
                        d.shot_settings();
                        app.editor.captions.push(captions::Caption { start: 1.0, end: 3.0, text: "Hello".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() });
                    }
                }
                app.export_dialog = Some(d);
            }
            if std::env::var("TIEPHOID_SHOT_SAVE").is_ok() {
                app.browser = Some(FileBrowser::with_mode(app.last_dir.clone(), browser::BrowseMode::Save, "My project"));
            }
            if let Ok(v) = std::env::var("TIEPHOID_SHOT_ASK") {
                match v.as_str() {
                    "voice" => app.ask_for_voice_model(),
                    "about" => app.modal = Some(Modal::About),
                    "licence" => app.install_dialog = Some(install_dialog::InstallDialog::licence()),
                    _ => app.ask = Some(Ask::SaveChanges(Then::Quit)),
                }
            }
            // TIEPHOID_SHOT_FULL=1: the full-screen player with its controls showing.
            if std::env::var("TIEPHOID_SHOT_FULL").is_ok() {
                app.editor.fullscreen = Some(true);
            }
            // TIEPHOID_SHOT_HELP=<title>: that "?" how-to open.
            if let Ok(t) = std::env::var("TIEPHOID_SHOT_HELP") {
                app.ui.help = Some(t);
            }
            if let Some(page) = std::env::var("TIEPHOID_SHOT_PREFS").ok().and_then(|v| v.parse().ok()) {
                // (The Training page with models to pick.)
                if let Some(m) = voice_fit::models_dir() {
                    let _ = std::fs::create_dir_all(&m);
                    for f in [voice_fit::STANDARD, "speech-own-stt.tiem"] {
                        let _ = std::fs::write(m.join(f), b"x");
                    }
                }
                // (Socials with an example filled in.)
                app.prefs.socials = social::posts::example();
                let mut d = PrefsDialog::new(&app.prefs);
                d.set_page(page);
                d.shot_socials();
                app.prefs_dialog = Some(d);
            }
            // TIEPHOID_SHOT_SHELF=1: the Global library with a sound, a picture, a
            // title and a missing video (=info: with the Info dialog open).
            let shelf = std::env::var("TIEPHOID_SHOT_SHELF").ok();
            if shelf.is_some() {
                let src = scratch("shot-shelf");
                if let Some(g) = libstore::global_dir() {
                    let _ = std::fs::remove_dir_all(&g);
                }
                let wav = src.join("Morning bells.wav");
                let pcm: Vec<f32> = (0..48000).map(|i| (i as f32 * 0.05).sin() * (1.0 - i as f32 / 48000.0) * 0.8).collect();
                crate::app::speech_prep::write_wav_mono_16k(&wav, &pcm).unwrap();
                let png = src.join("Sunset.png");
                let px: Vec<u32> = (0..320 * 180).map(|i| { let (x, y) = (i % 320, i / 320); 0xFF00_0000 | ((255 - y) << 16) | ((120 + x / 4) << 8) | (60 + y / 2) }).collect();
                std::fs::write(&png, crate::media::png_enc::encode_rgba(&px, 320, 180)).unwrap();
                let title = src.join("Opening.tietitle");
                std::fs::write(&title, "x").unwrap();
                let video = src.join("Interview.mp4");
                let g = libstore::global_dir().unwrap();
                for f in [&wav, &png, &title] {
                    libstore::add(libstore::Scope::Global, &g, f, true, "Sam").unwrap();
                }
                std::fs::write(&video, "x").unwrap();
                let v = libstore::add(libstore::Scope::Global, &g, &video, false, "Sam").unwrap();
                let _ = std::fs::remove_file(&video);
                let (items, _) = libstore::list(libstore::Scope::Global, &g);
                let info = libstore::Info { source: "Recorded at the harbour".into(), licence: "CC0 1.0: no rights reserved
No credit needed".into(), credit: "Bells: Sam".into(), uses: "Anywhere, no end date".into(), notes: String::new() };
                libstore::set_info(libstore::Scope::Global, &g, &items[0].id, &info, "Sam").unwrap();
                let _ = v;
                app.dock.show(crate::app::panels::PanelId::MediaLibrary);
                app.editor.lib.shelf = true;
                app.editor.lib.scope = Some(libstore::Scope::Global);
                if shelf.as_deref() == Some("info") {
                    let (items, _) = libstore::list(libstore::Scope::Global, &g);
                    app.editor.lib.shelf_ui.info = Some(shelf::InfoDialog::new(items[0].clone(), libstore::Scope::Global, g.clone(), 3.0));
                }
            }
            app.on_event(Event::Resize);
            let mut c = Canvas::new(1440, 860);
            app.frame(&mut c);
            app.frame(&mut c);
            if shelf.is_some() {
                for _ in 0..200 {
                    if !app.editor.lib.shelf_ui.looks.busy() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                app.frame(&mut c);
                app.frame(&mut c);
            }
            let raw: Vec<u8> = c.pixels().iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, 255]).collect();
            std::fs::write(path, raw).unwrap();
            app.export_dialog = None;
            app.prefs_dialog = None;
            app.browser = None;
            app.ask = None;
        }
        let sizes = [(1, 1), (2, 2), (40, 30), (120, 80), (800, 500), (1440, 860), (3, 900), (1600, 4)];
        // plain layout, then with every overlay open
        for pass in 0..8 {
            // The first pass draws the home screen at every size, the rest the editor.
            if pass == 1 {
                app.home = None;
            }
            match pass {
                7 => {
                    app.browser = None;
                    app.ask = Some(Ask::SaveChanges(Then::Quit));
                }
                6 => {
                    app.prefs_dialog = None;
                    app.browser = Some(FileBrowser::with_mode(app.last_dir.clone(), browser::BrowseMode::Save, "My project"));
                }
                5 => {
                    app.export_dialog = None;
                    let mut d = PrefsDialog::new(&app.prefs);
                    d.show_keyboard();
                    app.prefs_dialog = Some(d);
                }
                4 => {
                    app.modal = None;
                    app.export_dialog = Some(ExportDialog::new(&app.editor, &app.prefs));
                }
                1 => app.editor.color_picker = Some((0, 10, 10)),
                2 => app.browser = Some(FileBrowser::new(app.last_dir.clone())),
                3 => {
                    app.browser = None;
                    app.modal = Some(Modal::About);
                }
                _ => {}
            }
            for (w, h) in sizes {
                app.on_event(Event::Resize);
                let mut c = Canvas::new(w, h);
                app.frame(&mut c);
                app.frame(&mut c);
            }
        }
    }
}

/// Whether a transport at `at` was moved since the sound put it at `gave`.
fn jumped(gave: Option<f64>, at: f64) -> bool {
    gave.is_some_and(|g| (g - at).abs() > 2e-3)
}

/// The clock the picture goes by while sound plays: the device's position moves in steps
/// of a block (about 21 ms, each some milliseconds early or late).
#[derive(Clone, Copy)]
struct SoundClock {
    /// The device's last step: where to, and when it was seen.
    step: (f64, std::time::Instant),
    /// What was last given out, and when.
    shown: (f64, std::time::Instant),
}

/// Runs evenly (every picture gets its turn) and leans towards the device's position by at
/// most a twentieth of its speed. It waits when the device does, never goes back by less than
/// 80 ms, and follows bigger jumps (seeks, loops) at once.
fn smooth_clock(st: &mut Option<SoundClock>, pos: f64, now: std::time::Instant) -> f64 {
    let Some(c) = st else {
        *st = Some(SoundClock { step: (pos, now), shown: (pos, now) });
        return pos;
    };
    if c.step.0 != pos {
        c.step = (pos, now);
    }
    let est = pos + now.duration_since(c.step.1).as_secs_f64().min(0.04);
    let dt = now.duration_since(c.shown.1).as_secs_f64();
    let off = est - (c.shown.0 + dt);
    let out = if off.abs() >= 0.08 && (est > c.shown.0 || c.shown.0 - est >= 0.08) {
        est
    } else {
        let even = c.shown.0 + dt + (off * dt).clamp(-0.05 * dt, 0.05 * dt);
        even.min(pos + 0.06).max(c.shown.0)
    };
    c.shown = (out, now);
    out
}

#[cfg(test)]
mod clock_tests {
    #[test]
    fn the_sound_clock_is_smooth_and_never_steps_back() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: f64| t0 + Duration::from_secs_f64(ms / 1000.0);
        let mut st = None;
        let a = super::smooth_clock(&mut st, 1.0, at(0.0));
        let b = super::smooth_clock(&mut st, 1.0, at(10.0));
        assert!((b - a - 0.01).abs() < 0.001, "{a} {b}");
        // A small step back is held, the device standing still is waited for, a seek is followed.
        let c = super::smooth_clock(&mut st, b - 0.02, at(11.0));
        assert!(c >= b, "{b} {c}");
        let waits: Vec<f64> = (1..40).map(|i| super::smooth_clock(&mut st, 1.0, at(11.0 + i as f64 * 16.0))).collect();
        assert!(waits.windows(2).all(|w| w[1] >= w[0]) && waits[38] <= 1.0601, "{waits:?}");
        assert_eq!(super::smooth_clock(&mut st, 0.2, at(700.0)), 0.2);
        assert_eq!(super::smooth_clock(&mut st, 9.0, at(716.0)), 9.0);
        // Blocks of 1024 seen up to 14 ms late, drawn every 15.6 ms: each picture of a 60 a
        // second video is shown, in step with the sound.
        let (mut st, mut shown, mut n) = (None, Vec::new(), 0u64);
        for i in 0..640 {
            let ms = i as f64 * 15.625;
            while (n + 1) as f64 * 1024.0 / 48.0 + ((n + 1) * 7919 % 15) as f64 <= ms {
                n += 1;
            }
            let t = super::smooth_clock(&mut st, n as f64 * 1024.0 / 48_000.0, at(ms));
            assert!(i < 128 || (t - ms / 1000.0).abs() < 0.03, "{t} at {ms} ms");
            shown.push((t * 60.0) as i64);
        }
        assert!(shown.windows(2).all(|w| w[1] >= w[0]));
        let skipped = shown[128..].windows(2).filter(|w| w[1] > w[0] + 1).count();
        assert!(skipped <= 2, "{skipped} pictures skipped in 8 s");
        // A transport moved since the sound placed it (a loop, +10 s) takes the sound along.
        assert!(super::jumped(Some(5.0), 2.0) && super::jumped(Some(5.0), 15.0));
        assert!(!super::jumped(Some(5.0), 5.0) && !super::jumped(None, 2.0));
    }
}