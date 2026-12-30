// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Options > Preferences: a category list on the left, settings on the right
//! (each with a short description), and the key map editor. Edits a draft;
//! Apply stores it and stays open, OK stores it and closes (both say how many
//! settings changed), Cancel puts back the settings as they were when it
//! opened (even after Apply). Half the window each way, whatever the
//! interface scale (more only if its pages need it), and nothing behind it dimmed.

use super::prefs::{info, Cmd, Combo, Keymap, Prefs, CMDS};
use crate::gfx::{font, Rect};
use crate::platform::Key;
use crate::ui::{id, id_n, Ui};

pub(super) const PAGES: [&str; 11] = ["General", "Timeline", "Playback", "Import", "Export", "Performance", "Quiet & Effects", "Captions & Words", "Training", "Socials", "Keyboard"];
const SOCIALS_PAGE: usize = 9;
const QUIET_PAGE: usize = 6;
const WORDS_PAGE: usize = 7;
const TRAIN_PAGE: usize = 8;

pub struct PrefsDialog {
    pub draft: Prefs,
    /// The settings when it opened (Cancel goes back to them).
    opened: Prefs,
    page: usize,
    scroll: i32,
    /// Waiting for a key press to add to this command.
    pub capture: Option<Cmd>,
    /// The shortcut being changed by that key press (None: a new one).
    replace: Option<Combo>,
    /// A shortcut clicked once: x removes it, clicking it again changes it.
    picked: Option<(Cmd, Combo)>,
    /// Keyboard page search (action names or keys; ":d" = the D key).
    search: crate::ui::textfield::TextField,
    /// What is being typed for the foul / never foul / retake lists.
    word_fields: [crate::ui::textfield::TextField; 4],
    /// Voice people: name being typed, and channel label for an alias.
    person_field: crate::ui::textfield::TextField,
    channel_field: crate::ui::textfield::TextField,
    /// Person picked for a new channel alias (index into draft.voice_people).
    channel_person: u8,
    /// Training page: media path, transcription path, person index for file add.
    train_media: crate::ui::textfield::TextField,
    train_srt: crate::ui::textfield::TextField,
    train_person: u8,
    /// Last training status line (Add / Start).
    train_note: Option<String>,
    /// Quiet times: the name to save the settings as a profile of your own,
    /// and what the last save / delete said.
    qprof_name: crate::ui::textfield::TextField,
    qprof_note: Option<String>,
    /// A recording being checked on its own thread.
    train_job: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    /// Minutes in the training lists (read when the page opens and after adding).
    pub(super) train_mins: Option<f64>,
    /// The open project's lines: confirmed, all, and whether it is saved (set by the app).
    pub(super) project_lines: (usize, usize, bool),
    /// Asks the editor for its file window: 0 the recording, 1 its transcription.
    pub browse: Option<u8>,
    /// The models folder as last read (when the page opens or a run ends).
    models: Option<ModelsSeen>,
    /// The model a run starts from (None: the one picked for transcription).
    train_from: Option<String>,
    /// A run was going last frame (its end refreshes `fit_info`).
    fit_was_running: bool,
    /// Last message from the model switch.
    fit_note: Option<String>,
    /// The audio tracks ticked at first ("1", "5, 14, 38", "Microphone").
    tracks_field: crate::ui::textfield::TextField,
    /// The offices folder being typed.
    offices_field: crate::ui::textfield::TextField,
    pub note: Option<String>,
    /// Your name (General > Offices).
    name_field: crate::ui::textfield::TextField,
    /// The offices folder typed, whether it is on another computer, and who works there.
    shared: Option<(String, bool, Vec<(String, u64)>)>,
    /// Drawn in its own popup window (filling it) instead of over the editor.
    pub detached: bool,
    /// Its own window stays in front of every window (pinned on top).
    pub on_top: bool,
    /// Content height of the page last frame (limits scrolling before drawing).
    content_h: i32,
    /// "Delete all" proxies was pressed (the editor stops using them).
    pub proxies_cleared: bool,
    /// The Socials page's typing boxes.
    socials_page: super::prefs_socials::SocialsPage,
    /// Apply (false) or OK (true) was pressed: asking first, with what changes.
    confirm: Option<bool>,
}

/// The models folder as the Training page last read it.
struct ModelsSeen {
    dir: Option<std::path::PathBuf>,
    list: Vec<super::voice_fit::ModelFile>,
    writable: bool,
    /// A stopped run: (steps done, steps in all).
    stopped: Option<(usize, usize, String)>,
}

/// How many settings differ between two (lines of the settings file).
pub fn changes(a: &Prefs, b: &Prefs) -> usize {
    let (x, y) = (a.to_text(), b.to_text());
    let had: std::collections::HashSet<&str> = x.lines().collect();
    let now: std::collections::HashSet<&str> = y.lines().collect();
    y.lines().filter(|l| !had.contains(l)).count().max(x.lines().filter(|l| !now.contains(l)).count())
}

/// What changes between two settings, a line each ("Timeline › snap px: 16").
pub fn change_lines(a: &Prefs, b: &Prefs) -> Vec<String> {
    let (x, y) = (a.to_text(), b.to_text());
    let had: std::collections::HashSet<&str> = x.lines().collect();
    let now: std::collections::HashSet<&str> = y.lines().collect();
    let nice = |l: &str| {
        let (k, v) = l.split_once('=').map_or((l, ""), |(k, v)| (k.trim(), v.trim()));
        let k: String = k.split('.').map(|p| p.replace('_', " ")).collect::<Vec<_>>().join(" › ");
        let mut k = k;
        if let Some(c) = k.get(..1) {
            k = c.to_uppercase() + &k[1..];
        }
        (k, v.to_string())
    };
    let mut out: Vec<String> = y.lines().filter(|l| !had.contains(l)).map(|l| {
        let (k, v) = nice(l);
        format!("{k}: {}", if v.is_empty() { "(empty)".into() } else { v })
    }).collect();
    // Settings that went with nothing in their place (a removed link or description).
    for l in x.lines().filter(|l| !now.contains(l)) {
        let (k, v) = nice(l);
        if !out.iter().any(|o| o.starts_with(&format!("{k}:"))) {
            out.push(format!("{k}: {v} (taken away)"));
        }
    }
    out
}

pub enum PrefsResult {
    None,
    /// Store and keep the window open.
    Apply(Prefs),
    /// Store and close.
    Ok(Prefs),
    Cancel,
}

impl PrefsDialog {
    /// Its size as a popup window over the main window `full` at UI scale `s`,
    /// and the strip that drags it (the title).
    pub fn popup_size(s: i32, full: Rect) -> (i32, i32, (i32, i32, i32, i32)) {
        let sc = crate::platform::screen().map(|x| (x.w, x.h));
        let (w, h) = Self::size_on(s, full, sc, true);
        (w, h, (0, 0, w - 160 * s, 14 * s + crate::gfx::font::line_height(2 * s) + 10 * s))
    }

    /// Its size inside the main window (see `size_on`).
    pub fn size(s: i32, full: Rect) -> (i32, i32) {
        Self::size_on(s, full, crate::platform::screen().map(|x| (x.w, x.h)), false)
    }

    /// Half the screen each way (the window's when the screen isn't known),
    /// the same at any interface scale; more only where its pages would not
    /// fit (a big scale). In its own window never more than the screen;
    /// inside the main window never more than that.
    pub fn size_on(s: i32, full: Rect, screen: Option<(i32, i32)>, own_window: bool) -> (i32, i32) {
        let need = (720 * s, 16 * s + crate::gfx::font::line_height(2 * s) + 10 * s + PAGES.len() as i32 * 28 * s + 40 * s);
        let half = screen.map_or((full.w / 2, full.h / 2), |(w, h)| (w / 2, h / 2));
        let room = match (own_window, screen) {
            (true, Some((w, h))) => (w - 40 * s, h - 80 * s),
            _ => (full.w - 20 * s, full.h - 20 * s),
        };
        (half.0.max(need.0).min(room.0).max(1), half.1.max(need.1).min(room.1).max(1))
    }

    /// It is asking about Apply / OK (Esc answers Back, not Cancel).
    pub fn asking(&self) -> bool {
        self.confirm.is_some()
    }

    /// Cancel: the settings as they were when it opened, if Apply changed them since.
    pub fn reverted(&self, now: &Prefs) -> Option<Prefs> {
        (self.opened != *now).then(|| self.opened.clone())
    }

    pub fn new(p: &Prefs) -> Self {
        PrefsDialog {
            draft: p.clone(),
            opened: p.clone(),
            page: 0,
            scroll: 0,
            capture: None,
            replace: None,
            picked: None,
            search: Default::default(),
            word_fields: Default::default(),
            person_field: Default::default(),
            channel_field: Default::default(),
            channel_person: 0,
            train_media: Default::default(),
            train_srt: Default::default(),
            train_person: 0,
            train_note: None,
            qprof_name: Default::default(),
            qprof_note: None,
            train_job: None,
            train_mins: None,
            project_lines: (0, 0, false),
            browse: None,
            models: None,
            train_from: None,
            fit_was_running: false,
            fit_note: None,
            tracks_field: {
                let mut f = crate::ui::textfield::TextField::default();
                f.set(&p.import_tracks);
                f
            },
            offices_field: {
                let mut f = crate::ui::textfield::TextField::default();
                f.set(&p.offices_dir);
                f
            },
            name_field: {
                let mut f = crate::ui::textfield::TextField::default();
                f.set(&p.user_name);
                f
            },
            shared: None,
            note: None,
            content_h: 0,
            detached: false,
            on_top: false,
            proxies_cleared: false,
            socials_page: Default::default(),
            confirm: None,
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, saved: &Prefs) -> PrefsResult {
        let th = ui.th;
        let s = ui.s();
        let full = ui.c.bounds();
        // (Nothing behind it is dimmed: the player stays in view.)
        let b = if self.detached {
            full
        } else {
            let (w, h) = Self::size(s, full);
            full.center_sized(w, h)
        };
        ui.popup_box_r(b, if self.detached { 0 } else { 8 * s }, !self.detached);
        ui.c.push_clip(b);
        // While it asks about Apply / OK, the rest waits.
        let blocked_was = ui.blocked;
        if self.confirm.is_some() {
            ui.blocked = true;
        }
        let pad = 14 * s;
        let inner = b.shrink_xy(pad, pad);
        let (title, rest) = inner.take_top(font::line_height(2 * s) + 10 * s);
        ui.c.text(title.x, title.y + 2 * s, "Preferences", 2 * s, th.text);
        let (x_closed, x_left) = ui.title_close(id("pref-x"), title);
        if self.detached {
            super::timeline_popups::pin_top_chip(ui, id("pref-pin"), title, x_left, &mut self.on_top);
        }
        let rh = 24 * s;
        let (footer, main) = rest.take_bottom(rh + 10 * s);
        let (nav, body) = main.take_left(150 * s);

        // Category list.
        for (i, name) in PAGES.iter().enumerate() {
            let r = Rect::new(nav.x, nav.y + i as i32 * (rh + 4 * s), nav.w - 10 * s, rh);
            let bh = ui.behave(id_n("pref-page", i), r);
            let on = self.page == i;
            // Pages: the open one picked out in deep green with the fade turned round.
            if on || bh.hovered {
                ui.c.fill_round_rect(r, ui.radius(), if on { th.accent_dim } else { th.button_hover });
                ui.outline(r, ui.radius(), true);
            }
            ui.text_left(r.shrink_xy(8 * s, 0), name, if on { th.text } else { th.text_dim });
            if bh.clicked && self.page != i {
                self.page = i;
                self.scroll = 0;
                self.content_h = 0;
                self.capture = None;
            }
        }
        ui.c.vline(nav.right() - 4 * s, nav.y, nav.bottom(), 1, th.border);

        // Page body (scrolls).
        let body = Rect::new(body.x + 8 * s, body.y, body.w - 8 * s, body.h - 6 * s);
        // Quiet & Effects: saving the settings as a profile stays in view at the bottom.
        let (body, qbar) = if self.page == QUIET_PAGE {
            let bh = 2 * rh + 14 * s;
            (Rect::new(body.x, body.y, body.w, body.h - bh), Some(Rect::new(body.x, body.bottom() - bh, body.w, bh)))
        } else {
            (body, None)
        };
        // Limited before drawing, so an over-scroll is never shown.
        let body = ui.vscroll(id("prefs-bar"), body, &mut self.scroll, self.content_h, 60 * s);
        ui.c.push_clip(body);
        let mut y = body.y - self.scroll;
        let content_top = y;
        match self.page {
            0 => self.page_general(ui, body, &mut y),
            1 => self.page_timeline(ui, body, &mut y),
            2 => self.page_playback(ui, body, &mut y),
            3 => self.page_import(ui, body, &mut y),
            4 => self.page_export(ui, body, &mut y),
            5 => self.page_performance(ui, body, &mut y),
            QUIET_PAGE => self.page_quiet(ui, body, &mut y),
            WORDS_PAGE => self.page_words(ui, body, &mut y),
            TRAIN_PAGE => self.page_training(ui, body, &mut y),
            SOCIALS_PAGE => self.socials_page.draw(ui, body, &mut y, &mut self.draft.socials),
            _ => self.page_keys(ui, body, &mut y),
        }
        let content_h = y - content_top;
        self.content_h = content_h;
        ui.c.pop_clip();
        // One scroll bar: the draggable one from vscroll above.
        self.scroll = self.scroll.clamp(0, (content_h - body.h).max(0));
        if let Some(q) = qbar {
            self.quiet_profile_bar(ui, q);
        }

        // Footer.
        let bw = 96 * s;
        let ok_r = Rect::new(footer.right() - bw, footer.bottom() - rh, bw, rh);
        let apply_r = Rect::new(ok_r.x - bw - 8 * s, ok_r.y, bw, rh);
        let cancel_r = Rect::new(apply_r.x - bw - 8 * s, ok_r.y, bw, rh);
        let reset_r = Rect::new(footer.x, ok_r.y, 150 * s, rh);
        let mut result = PrefsResult::None;
        // (Socials holds only what the user wrote: nothing to restore.)
        if self.page != SOCIALS_PAGE && ui.button(id("pref-reset"), reset_r, "Restore defaults") {
            self.restore_page();
        }
        let dirty = &self.draft != saved;
        if let Some(n) = &self.note {
            ui.text_left(Rect::new(reset_r.right() + 10 * s, ok_r.y, cancel_r.x - reset_r.right() - 20 * s, rh), n, th.text_faint);
        } else if dirty {
            ui.text_left(Rect::new(reset_r.right() + 10 * s, ok_r.y, cancel_r.x - reset_r.right() - 20 * s, rh), "Unsaved changes", th.caution_text);
        }
        if ui.button(id("pref-cancel"), cancel_r, "Cancel") || x_closed {
            result = PrefsResult::Cancel;
        }
        let apply = ui.button(id("pref-apply"), apply_r, "Apply") && dirty;
        let ok = ui.accent_button(id("pref-ok"), ok_r, "OK");
        if (apply || ok) && self.missing_name() {
            self.page = 0;
            self.note = Some("Type your name (General): the offices folder is shared".into());
        } else if apply {
            self.confirm = Some(false);
        } else if ok && dirty {
            self.confirm = Some(true);
        } else if ok {
            // Nothing changed: OK just closes.
            result = PrefsResult::Ok(self.draft.clone());
        }
        ui.blocked = blocked_was;
        // Asking first: what changes, then Apply (stays open) / Save and close, or Back.
        if let Some(close) = self.confirm {
            let lines = change_lines(saved, &self.draft);
            if lines.is_empty() && !close {
                self.confirm = None;
            } else {
                let rh2 = ui.m.text_h() + 2 * s;
                let shown = lines.len().min(10);
                let more = lines.len() - shown;
                let cw = (b.w - 80 * s).clamp(200 * s, 560 * s);
                let ch = 44 * s + 2 * rh2 + (shown as i32 + i32::from(more > 0)) * rh2 + rh + 24 * s;
                let cbox = b.center_sized(cw, ch.min(b.h - 20 * s));
                ui.popup_box(cbox);
                let inner = cbox.shrink_xy(14 * s, 12 * s);
                let mut cy = inner.y;
                let n = lines.len();
                let head = if close { format!("Save {n} change{} and close?", if n == 1 { "" } else { "s" }) } else { format!("Apply {n} change{}?", if n == 1 { "" } else { "s" }) };
                ui.text_left(Rect::new(inner.x, cy, inner.w, rh2), &head, th.text);
                cy += rh2 + 6 * s;
                for l in lines.iter().take(shown) {
                    ui.text_left(Rect::new(inner.x + 8 * s, cy, inner.w - 8 * s, rh2), l, th.text_dim);
                    cy += rh2;
                }
                if more > 0 {
                    ui.text_left(Rect::new(inner.x + 8 * s, cy, inner.w - 8 * s, rh2), &format!("and {more} more"), th.text_faint);
                }
                let yes = if close { "Save and close" } else { "Apply" };
                let yw = ui.measure(yes) + 30 * s;
                let yr = Rect::new(inner.right() - yw, inner.bottom() - rh, yw, rh);
                let nr = Rect::new(yr.x - 90 * s - 8 * s, yr.y, 90 * s, rh);
                if ui.button(id("pref-confirm-back"), nr, "Back") || ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) {
                    self.confirm = None;
                } else if ui.accent_button(id("pref-confirm-yes"), yr, yes) || ui.inp.keys.iter().any(|(k, _)| *k == Key::Enter) {
                    self.confirm = None;
                    if close {
                        result = PrefsResult::Ok(self.draft.clone());
                    } else {
                        let n = changes(saved, &self.draft);
                        self.note = Some(format!("Applied and saved: {n} setting{} changed", if n == 1 { "" } else { "s" }));
                        result = PrefsResult::Apply(self.draft.clone());
                    }
                }
            }
        }
        if dirty {
            if let Some(n) = &self.note {
                if n.starts_with("Applied and saved") && !matches!(result, PrefsResult::Apply(_)) {
                    self.note = None;
                }
            }
        }
        ui.c.pop_clip();
        result
    }

    fn restore_page(&mut self) {
        let d = Prefs::default();
        let p = &mut self.draft;
        match self.page {
            0 => {
                p.theme = d.theme.clone();
                p.offices_dir = d.offices_dir.clone();
                self.offices_field.set(&d.offices_dir);
                p.ui_scale = d.ui_scale;
                p.smooth_text = d.smooth_text;
                p.smart_panels = d.smart_panels;
                p.update_check = d.update_check;
                p.undo_steps = d.undo_steps;
                p.autosave_min = d.autosave_min;
                p.lib_zoom = d.lib_zoom;
            }
            1 => {
                p.invert_scroll_h = d.invert_scroll_h;
                p.invert_scroll_v = d.invert_scroll_v;
                p.scroll_speed = d.scroll_speed;
                p.snap_default = d.snap_default;
                p.snap_px = d.snap_px;
                p.hold_secs = d.hold_secs;
                p.ramp_secs = d.ramp_secs;
                p.ramp_slow = d.ramp_slow;
                p.follow_default = d.follow_default;
                p.hold_to_mark = d.hold_to_mark;
                p.tool_keep = d.tool_keep;
                p.filmstrips = d.filmstrips;
                p.waveforms = d.waveforms;
                p.wave_fx = d.wave_fx;
                p.row_size = d.row_size;
                p.track_ids = d.track_ids;
                p.zone_db = d.zone_db;
            }
            2 => {
                p.volume = d.volume;
                p.loop_default = d.loop_default;
                p.audio_device = d.audio_device.clone();
            }
            3 => {
                p.import_all_audio = d.import_all_audio;
                p.import_tracks = d.import_tracks.clone();
                p.import_ask = d.import_ask;
            }
            4 => {
                p.export_quality = d.export_quality;
                p.export_format = d.export_format;
                p.export_size = d.export_size;
                p.export_folder = d.export_folder;
                p.export_notice = d.export_notice;
                p.post_doc = d.post_doc;
                p.post_page = d.post_page;
                p.post_contents = d.post_contents;
            }
            5 => {
                p.hw_decode = d.hw_decode;
                p.hw_encode = d.hw_encode;
                p.light_preview = d.light_preview;
                p.gpu_draw = d.gpu_draw;
                p.gpu_effects = d.gpu_effects;
                p.use_proxies = d.use_proxies;
                p.proxy_cap_gb = d.proxy_cap_gb;
                p.cache_cap_gb = d.cache_cap_gb;
            }
            QUIET_PAGE => {
                (p.quiet_threshold, p.quiet_keep, p.quiet_min_speech, p.quiet_min_quiet) = (d.quiet_threshold, d.quiet_keep, d.quiet_min_speech, d.quiet_min_quiet);
                (p.smooth_cuts, p.smooth_kind, p.smooth_dur) = (d.smooth_cuts, d.smooth_kind.clone(), d.smooth_dur);
                p.tr_dur = d.tr_dur;
                p.fav_fx = d.fav_fx.clone();
            }
            WORDS_PAGE => {
                (p.cap_show, p.cap_timeline) = (d.cap_show, d.cap_timeline);
                (p.area_timeline, p.hl_timeline, p.shot_timeline) = (d.area_timeline, d.hl_timeline, d.shot_timeline);
                p.foul_words = d.foul_words.clone();
                p.fine_words = d.fine_words.clone();
                p.retake_phrases = d.retake_phrases.clone();
                p.filler_words = d.filler_words.clone();
                p.voice_people = d.voice_people.clone();
                p.voice_channels = d.voice_channels.clone();
                self.person_field.set("");
                self.channel_field.set("");
                self.channel_person = 0;
            }
            _ => {
                p.keys = Keymap::default();
                p.tool_twice = d.tool_twice;
                self.capture = None;
            }
        }
    }

    // ----- pages -------------------------------------------------------------

    fn page_general(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        heading(ui, r, y, "General");
        {
            let th = ui.th;
            let s = ui.s();
            ui.text_wrap(
                Rect::new(r.x + 4 * s, *y, r.w - 14 * s, 2 * ui.m.row_h),
                "Look and feel for Tiephoid itself. Changes apply when you press Apply or OK (Interface scale may need a moment to redraw).",
                th.text_faint,
            );
            *y += 2 * ui.m.row_h + 4 * s;
        }
        let p = &mut self.draft;
        let themes = crate::ui::theme::THEMES;
        let names: Vec<&str> = themes.iter().map(|t| t.name).collect();
        let mut ti = themes.iter().position(|t| t.id == p.theme).unwrap_or(0) as u8;
        if choice(ui, r, y, "Theme", "Neon Dark (default) or Neon Light: every outline fades green to orange; hovered / selected controls reverse that fade.", "p-theme", &names, &mut ti) {
            p.theme = themes[ti as usize].id.to_string();
        }
        let mut sc = p.ui_scale;
        if choice(ui, r, y, "Interface scale", "Size of text and controls. Automatic follows the screen's DPI.", "p-scale", &["Automatic", "1x", "2x", "3x", "4x"], &mut sc) {
            p.ui_scale = sc;
        }
        if crate::gfx::font::smooth_available() {
            let mut t = if p.smooth_text { 0 } else { 1 };
            if choice(ui, r, y, "Interface text", "Smooth uses your system's interface font, anti-aliased. Pixel is Tiephoid's built-in font.", "p-text", &["Smooth", "Pixel"], &mut t) {
                p.smooth_text = t == 0;
            }
        }
        toggle(ui, r, y, "Panels follow their work", "Showing the Transcript turns the timeline's Captions lane on, the Areas panel its Areas bar; a panel that works on the picture (tracking, effects, captions, areas) opens in a section of its own beside the Timeline Preview instead of covering it. Also in the Workspace menu.", "p-smartpanels", &mut p.smart_panels);
        toggle(ui, r, y, "Look for a new version at start", "Asks GitHub once at each start whether a newer Tiephoid is out, and says so in the strip at the bottom. Nothing is downloaded or installed by itself, and nothing about you is sent (GitHub sees your internet address, as any website does). Off: only About > Check for Updates asks.", "p-updates", &mut p.update_check);
        let steps = [50usize, 100, 200, 500, 1000];
        let mut i = steps.iter().position(|v| *v == p.undo_steps).unwrap_or(2) as u8;
        if choice(ui, r, y, "Undo steps", "How many edits Undo can go back.", "p-undo", &["50", "100", "200", "500", "1000"], &mut i) {
            p.undo_steps = steps[i as usize];
        }
        let mins = [0u8, 1, 2, 5, 10];
        let mut i = mins.iter().position(|v| *v == p.autosave_min).unwrap_or(2) as u8;
        if choice(ui, r, y, "Autosave", "Keep a recovery copy of unsaved work. If Tiephoid closes unexpectedly, it offers the copy next time.", "p-autosave", &["Off", "1 min", "2 min", "5 min", "10 min"], &mut i) {
            p.autosave_min = mins[i as usize];
        }
        let zooms = [-2i32, 0, 2, 4, 6];
        let mut i = zooms.iter().enumerate().min_by_key(|(_, z)| (**z - p.lib_zoom).abs()).map(|(i, _)| i).unwrap_or(1) as u8;
        if choice(ui, r, y, "Media Library tiles", "Size of the thumbnails in the Media Library (Ctrl+wheel over the library changes it too).", "p-libzoom", &["Small", "Normal", "Large", "Larger", "Largest"], &mut i) {
            p.lib_zoom = zooms[i as usize];
        }
        heading(ui, r, y, "Offices");
        let s = ui.s();
        let cr = row_rects(
            ui,
            r,
            y,
            "Offices folder",
            "Where offices are kept. Empty: Documents\\Tiephoid\\Offices on this PC. A folder on a shared drive (e.g. \\\\server\\Videos\\Offices) lets a team work in the same offices from their own PCs; renaming and deleting episodes there still needs the office supervisor's pass phrase.",
            300 * s,
        );
        // The folder typed, or picked in a file window (Browse).
        let bw = ui.measure("Browse...") + 20 * s;
        let fr = Rect::new(cr.x, cr.y, cr.w - bw - 6 * s, cr.h);
        self.offices_field.ui(ui, fr, "Documents\\Tiephoid\\Offices");
        let br = Rect::new(fr.right() + 6 * s, cr.y, bw, cr.h);
        if ui.button(id("p-offices-browse"), br, "Browse...") {
            self.browse = Some(2);
        }
        ui.tip(br, "Pick the folder in a file window");
        self.draft.offices_dir = self.offices_field.text.trim().to_string();
        // Your name: needed when the folder is on another computer.
        let dir = self.draft.offices_dir.clone();
        if self.shared.as_ref().is_none_or(|(d, _, _)| *d != dir) {
            let remote = !dir.is_empty() && crate::platform::is_remote(std::path::Path::new(&dir));
            let people = if remote { super::office::users() } else { Vec::new() };
            self.shared = Some((dir.clone(), remote, people));
        }
        let (remote, people) = self.shared.as_ref().map(|(_, r, p)| (*r, p.clone())).unwrap_or_default();
        let nr = row_rects(
            ui,
            r,
            y,
            "Your name",
            "Shown to the people you share offices with (who added or changed what). Needed when the offices folder is on another computer; on this PC alone it can stay empty.",
            300 * s,
        );
        self.name_field.ui(ui, nr, if remote { "Needed: the folder is on another computer" } else { "Optional on this PC" });
        self.draft.user_name = self.name_field.text.trim().to_string();
        if remote {
            let th = ui.th;
            let rh = ui.m.row_h;
            let line = if self.draft.user_name.is_empty() {
                ("This offices folder is on another computer: type your name so the others see who did what.".to_string(), th.caution_text)
            } else if people.is_empty() {
                ("A shared folder: you'll be the first one listed in it.".to_string(), th.text_faint)
            } else {
                (format!("Working here: {}", people.iter().map(|(n, _)| n.as_str()).take(8).collect::<Vec<_>>().join(", ")), th.text_faint)
            };
            ui.text_left(Rect::new(nr.x, *y, r.right() - nr.x, rh), &line.0, line.1);
            *y += rh + 4 * s;
        }
    }

    /// A shared offices folder needs your name (else OK / Apply say so and wait).
    fn missing_name(&self) -> bool {
        self.draft.user_name.trim().is_empty() && self.shared.as_ref().is_some_and(|(d, r, _)| *r && *d == self.draft.offices_dir)
    }

    fn page_timeline(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let p = &mut self.draft;
        heading(ui, r, y, "Scrolling");
        toggle(ui, r, y, "Invert horizontal scroll", "Turn the direction the timeline moves with the tilt wheel / Shift + wheel around.", "p-invh", &mut p.invert_scroll_h);
        toggle(ui, r, y, "Invert vertical scroll", "Turn the direction the channel rows move with the mouse wheel around.", "p-invv", &mut p.invert_scroll_v);
        choice(ui, r, y, "Scroll speed", "How far one wheel step moves the timeline.", "p-speed", &["Slow", "Normal", "Fast"], &mut p.scroll_speed);
        heading(ui, r, y, "Editing");
        {
            let th = ui.th;
            let s = ui.s();
            ui.text_wrap(
                Rect::new(r.x + 4 * s, *y, r.w - 14 * s, 3 * ui.m.row_h),
                "Socials (Tools > Social, or Mark > Social Around the Playhead): blue strips on the ruler for Shorts / Reels / vertical export. Vertical / Zoom tracking writes blue keys used only when you export that Social; ordinary Whole / In–Out export ignores them.",
                th.text_faint,
            );
            *y += 3 * ui.m.row_h + 4 * s;
        }
        toggle(ui, r, y, "Snapping on at start", "Moved, trimmed and dropped clips pull to clip edges, the playhead and markers.", "p-snap", &mut p.snap_default);
        let dists = super::prefs::SNAP_CHOICES;
        let labels: Vec<String> = dists.iter().map(|d| format!("{d} px")).collect();
        let labels: Vec<&str> = labels.iter().map(|l| l.as_str()).collect();
        let mut i = dists.iter().position(|v| *v == p.snap_px).unwrap_or(3) as u8;
        if choice(ui, r, y, "Snap distance", "How close (in pixels) an edge must come before it snaps (also beside the magnet above the timeline).", "p-snappx", &labels, &mut i) {
            p.snap_px = dists[i as usize];
        }
        toggle(ui, r, y, "Follow playhead on at start", "Scroll the timeline to keep the playhead in view while playing.", "p-follow", &mut p.follow_default);
        choice(ui, r, y, "After using a tool", "After a tool does its job with the mouse (a cut, a marker, an area...): back to Select, or keep the tool in hand. Holding Alt while using it does the other. (What a tool's key pressed twice does: Keyboard page.)", "p-toolkeep", &["Back to Select (Alt keeps it)", "Keep it (Alt: back to Select)"], &mut p.tool_keep);
        toggle(ui, r, y, "Hold a key to mark while playing", "While the timeline plays, hold the Cut area, Highlight or Social key for a second or more: what plays from the press to the release is marked (Cut area only suggests the cut). A short press picks the tool as always.", "p-holdmark", &mut p.hold_to_mark);
        if let Some(v) = slider_row(ui, r, y, "Hold the last frame", "How long Hold the last frame (clip menu, Inspector) shows a clip's last picture.", "p-hold", p.hold_secs as f32, 0.5, 10.0, 0.5, "s") {
            p.hold_secs = v as f64;
        }
        if let Some(v) = slider_row(ui, r, y, "Speed ramp length", "How long a speed ramp (clip menu, Inspector) takes to change from one speed to the other.", "p-ramp", p.ramp_secs as f32, 0.2, 3.0, 0.1, "s") {
            p.ramp_secs = v as f64;
        }
        if let Some(v) = slider_row(ui, r, y, "Slow motion speed", "The speed Ramp into slow motion goes to (0.3 = under a third of normal speed).", "p-rampslow", p.ramp_slow as f32, 0.1, 0.9, 0.05, "x") {
            p.ramp_slow = v as f64;
        }
        let dbs = [-24.0f32, -18.0, -12.0, -6.0, 6.0];
        let mut i = dbs.iter().position(|v| (*v - p.zone_db).abs() < 0.01).unwrap_or(2) as u8;
        if choice(ui, r, y, "New volume zones", "The level a new volume zone starts at (right-click menus and the Volume zone tool); drag it afterwards to change it.", "p-zonedb", &["-24 dB", "-18 dB", "-12 dB", "-6 dB", "+6 dB"], &mut i) {
            p.zone_db = dbs[i as usize];
        }
        heading(ui, r, y, "Look");
        toggle(ui, r, y, "Film strips on video clips", "Thumbnails from the clip's footage along video clips.", "p-strips", &mut p.filmstrips);
        toggle(ui, r, y, "Waveforms on audio clips", "The sound's shape drawn on audio clips.", "p-waves", &mut p.waveforms);
        if p.waveforms {
            toggle(ui, r, y, "Effects in waveforms", "Waveforms show each clip's effects: its volume, fades and keyframes, and the sound after filters, noise reduction, compressor and channel effects (worked out in the background after each change). On a slow PC, turning it off saves that work.", "p-wavefx", &mut p.wave_fx);
        }
        choice(ui, r, y, "Channel height", "Height of the channel rows.", "p-rows", &["Compact", "Normal", "Large"], &mut p.row_size);
        toggle(ui, r, y, "Show channel numbers", "\"A1\" / \"V1\" beside channels you named (unnamed channels always show them).", "p-trackids", &mut p.track_ids);
    }

    fn page_playback(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let p = &mut self.draft;
        heading(ui, r, y, "Playback");
        let vols = [25u8, 50, 80, 100];
        let mut i = vols.iter().position(|v| *v == p.volume).unwrap_or(2) as u8;
        if choice(ui, r, y, "Volume at start", "Playback volume when Tiephoid opens.", "p-vol", &["25%", "50%", "80%", "100%"], &mut i) {
            p.volume = vols[i as usize];
        }
        toggle(ui, r, y, "Loop on at start", "Playback starts over at In (or the start) when it reaches Out (or the end).", "p-loop", &mut p.loop_default);
        heading(ui, r, y, "Output device");
        let s = ui.s();
        let th = ui.th;
        let mut names = vec![String::new()];
        names.extend(crate::platform::audio_out::devices());
        if !p.audio_device.is_empty() && !names.contains(&p.audio_device) {
            names.push(p.audio_device.clone()); // chosen before, not connected now
        }
        for (i, n) in names.iter().enumerate() {
            let row = Rect::new(r.x, *y, r.w, ui.m.row_h);
            let b = ui.behave(id(&format!("p-dev-{i}")), row);
            let sel = p.audio_device == *n;
            if b.hovered {
                ui.c.fill_round_rect(row, 3 * s, th.button_hover);
            }
            let dot = Rect::new(row.x + 8 * s, row.y + row.h / 2 - 5 * s, 10 * s, 10 * s);
            ui.c.fill_round_rect(dot, 5 * s, if sel { th.accent } else { th.button });
            let label = if n.is_empty() {
                "System default (follows Windows' choice)".to_string()
            } else if i >= names.len() - 1 && !crate::platform::audio_out::devices().contains(n) {
                format!("{n} (not connected: the default plays meanwhile)")
            } else {
                n.clone()
            };
            ui.text_left(Rect::new(dot.right() + 8 * s, row.y, row.w - 30 * s, row.h), &label, if sel { th.text } else { th.text_dim });
            if b.clicked {
                p.audio_device = n.clone();
            }
            *y += ui.m.row_h + 2 * s;
        }
    }

    fn page_import(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let p = &mut self.draft;
        heading(ui, r, y, "Videos with sound");
        toggle(ui, r, y, "Ask which audio tracks to use", "When a video with sound goes onto the timeline, choose which audio tracks, onto which channels, and which are voices / get captions. Sound files and titles go straight on.", "p-ask", &mut p.import_ask);
        let mut all = p.import_all_audio as u8;
        if choice(ui, r, y, "Tracks ticked at first", "Which audio tracks start ticked (or come in directly when not asking): the ones listed below, or every one.", "p-all", &["Listed", "All audio"], &mut all) {
            p.import_all_audio = all == 1;
        }
        if !p.import_all_audio {
            let s = ui.s();
            let cr = row_rects(
                ui,
                r,
                y,
                "Audio tracks listed",
                "Numbers and / or names, separated by commas: 1 = the first audio track; \"5, 14, 38\" for a studio master; a name such as \"Microphone\" picks the tracks called so, wherever they are in the file. When none match, the first track.",
                220 * s,
            );
            self.tracks_field.ui(ui, cr, "1");
            let t = self.tracks_field.text.trim().to_string();
            self.draft.import_tracks = if t.is_empty() { "1".into() } else { t };
        }
    }

    fn page_export(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let p = &mut self.draft;
        heading(ui, r, y, "Export defaults");
        {
            let th = ui.th;
            let s = ui.s();
            ui.text_wrap(
                Rect::new(r.x + 4 * s, *y, r.w - 14 * s, 2 * ui.m.row_h),
                "These are the starting choices in File > Export. Presets (YouTube, Shorts / Reels, Instagram, Podcast) and the Range (Whole, In–Out, or a Social) still override size and fill when you pick them.",
                th.text_faint,
            );
            *y += 2 * ui.m.row_h + 4 * s;
        }
        {
            let auto = super::encpick::why(false, p.hw_encode);
            let desc = format!(
                "The video format a new export starts with. Automatic picks for this PC: {auto}. Socials are always H.264 (every app and phone plays it). The first export in a format made by the graphics card is tried on half a second first; if the card can't make it, the export is H.264 and says so."
            );
            choice(ui, r, y, "Format", &desc, "p-fmt", &["Automatic", "H.264", "HEVC", "AV1"], &mut p.export_format);
        }
        choice(ui, r, y, "Quality", "Starting bitrate / file-size trade-off in the Export window (High looks best; Small file is for drafts and uploads with a tight limit).", "p-q", &["High", "Medium", "Small file"], &mut p.export_quality);
        // Indices match ExportDialog::SIZES (Sequence, 1080p, 720p, 480p, 4K, Vertical, Square, Portrait).
        choice(
            ui,
            r,
            y,
            "Size",
            "Starting output frame. Vertical / Square / Portrait are for social posts; Sequence keeps the project's own shape. Exporting a Social forces Vertical 9:16 with Fill.",
            "p-size",
            &["Sequence", "1080p", "720p", "480p", "4K", "Vertical 9:16", "Square 1:1", "Portrait 4:5"],
            &mut p.export_size,
        );
        let own = if p.export_dir.as_os_str().is_empty() { "none picked yet: Videos until then".to_string() } else { p.export_dir.display().to_string() };
        let tip = format!("Where a new export goes. My own folder: the one you last picked with Change... in the Export window (now: {own}). Office episodes always go to their office's Exports folder. The file browser shows recent folders for going anywhere else.");
        choice(ui, r, y, "Save to", &tip, "p-dest", &["Videos folder", "My own folder"], &mut p.export_folder);
        toggle(ui, r, y, "Tell me when a long export is done", "An export that took more than 20 seconds plays a short chime when it finishes and the taskbar button flashes (useful when working in another program meanwhile).", "p-expnotice", &mut p.export_notice);
        heading(ui, r, y, "Post document (Social uploading)");
        choice(
            ui,
            r,
            y,
            "Format",
            "What Social uploading writes beside the videos: each platform's title, description, tags and settings, and links to its upload page. The PDF has a box for each part (click in it, Ctrl+A, Ctrl+C) and opens in any PDF reader or browser.",
            "p-postdoc",
            &["PDF", "Text", "Both"],
            &mut p.post_doc,
        );
        choice(ui, r, y, "Page size", "The PDF's pages.", "p-postpage", &["A4", "US Letter"], &mut p.post_page);
        toggle(ui, r, y, "Contents page", "The PDF starts with a page of links to each platform's part (and the same as bookmarks in the reader's side list).", "p-postcont", &mut p.post_contents);
    }

    fn page_performance(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let p = &mut self.draft;
        heading(ui, r, y, "Performance");
        toggle(
            ui,
            r,
            y,
            "Hardware video decoding",
            "Use the graphics card's decoder (AV1 / H.264) for previews and export: H.264 decodes about 2.7x faster than on the CPU, which helps older and slower PCs most. Off = Tiephoid's own decoders only (also used whenever the card has no decoder).",
            "p-hw",
            &mut p.hw_decode,
        );
        toggle(
            ui,
            r,
            y,
            "Hardware video encoding",
            "Export through the graphics card's encoder (Intel Quick Sync, AMD, NVIDIA NVENC): much faster. Off = Tiephoid's own H.264 encoder (slower; use it if a driver misbehaves).",
            "p-hwenc",
            &mut p.hw_encode,
        );
        heading(ui, r, y, "Older PCs");
        toggle(
            ui,
            r,
            y,
            "Light preview",
            "For older or slower PCs: the preview skips the decoder's smoothing filters (about 10% less work per H.264 frame, 17% per AV1 frame), which helps playback keep up. The picture can look a little blocky while previewing; exports are always full quality.",
            "p-light",
            &mut p.light_preview,
        );
        toggle(
            ui,
            r,
            y,
            "Draw with the graphics card",
            "Uses OpenGL 2.1 (any graphics card from about 2006 on) to draw the interface and video. Turn off if the window flickers, stays black or crashes with an old driver: everything is then drawn on the CPU. Takes effect the next time Tiephoid starts.",
            "p-gpudraw",
            &mut p.gpu_draw,
        );
        toggle(
            ui,
            r,
            y,
            "Export effects with the graphics card",
            "Grades, blur, masks, keying, layers, transitions, titles and captions are worked out by the graphics card during export (OpenGL 4.3, about 2012 on): several times faster on busy edits, and the picture is exactly the same as on the CPU. Turn off if exports fail with an old driver.",
            "p-gpufx",
            &mut p.gpu_effects,
        );
        heading(ui, r, y, "Proxies");
        toggle(
            ui,
            r,
            y,
            "Preview with proxies",
            "A proxy is a small copy of a video (Media Library: right-click > Make proxy), made in the background. The preview and scrubbing play it so big files (4K, AV1, HEVC) stay smooth; exports always use the original.",
            "p-proxy",
            &mut p.use_proxies,
        );
        if let Some(v) = slider_row(
            ui,
            r,
            y,
            "Proxy disk limit",
            "Total space proxies may use on this PC. At 80% Tiephoid warns; at 100% it stops new proxies that would go over. Also keeps about 2 GB free on the drive. Size is estimated like Export (bitrate × time). Default 20 GB.",
            "p-proxycap",
            p.proxy_cap_gb,
            1.0,
            200.0,
            1.0,
            "GB",
        ) {
            p.proxy_cap_gb = v;
        }
        let (n, bytes) = super::proxy::usage();
        let s = ui.s();
        let th = ui.th;
        let cap_b = super::proxy::cap_bytes(p.proxy_cap_gb);
        let pct = if cap_b > 0 { (bytes as f64 / cap_b as f64 * 100.0).min(999.0) } else { 0.0 };
        let used_line = format!(
            "Proxies on this PC: {n} ({:.1} GB of {:.0} GB, {:.0}%)",
            bytes as f64 / 1e9,
            p.proxy_cap_gb.max(1.0),
            pct
        );
        let used_hint = if pct >= 100.0 {
            "At the limit: new proxies that would exceed it are stopped. Delete some or raise the limit."
        } else if pct >= 80.0 {
            "Near the limit (80%+): Tiephoid warns before making more. Delete some or raise the limit."
        } else {
            "Made only when you ask. Deleting them frees the space; the preview then plays the originals."
        };
        let cr = row_rects(ui, r, y, &used_line, used_hint, 100 * s);
        if pct >= 80.0 {
            let tone = if pct >= 100.0 { th.warn_text } else { th.caution_text };
            ui.text_wrap(Rect::new(r.x, *y, r.w - 10 * s, ui.m.row_h), if pct >= 100.0 { "Proxy disk limit reached." } else { "Proxy disk limit nearly full." }, tone);
            *y += ui.m.row_h + 4 * s;
        }
        if ui.button(id("p-proxy-del"), cr, "Delete all") && n > 0 {
            self.proxies_cleared = true; // the app asks first
        }
        heading(ui, r, y, "Media cache");
        if let Some(v) = slider_row(
            ui,
            r,
            y,
            "Media cache limit",
            "Opening a video the first time reads all of it (a long recording is many gigabytes) to find its key frames and draw its sound. What that finds is kept here, so opening it again is quick. The entries used longest ago go first when it is full. Default 2 GB.",
            "p-cachecap",
            p.cache_cap_gb,
            0.5,
            20.0,
            0.5,
            "GB",
        ) {
            p.cache_cap_gb = v;
        }
        let (n, bytes) = crate::media::scancache::usage();
        let s = ui.s();
        let line = format!("Media cache: {n} entries, {:.0} MB of {:.1} GB", bytes as f64 / 1e6, p.cache_cap_gb);
        let cr = row_rects(ui, r, y, &line, "Clearing it is safe: each file is read again the next time it is opened.", 100 * s);
        if ui.button(id("p-cache-clear"), cr, "Clear") && n > 0 {
            crate::media::scancache::clear();
        }
        // What this PC has.
        let th = ui.th;
        heading(ui, r, y, "Found on this PC");
        let list = crate::platform::hardware_codecs();
        if list.is_empty() {
            ui.text_wrap(Rect::new(r.x, *y, r.w, 2 * ui.m.row_h), "No hardware video codecs found: Tiephoid's own decoders and encoder are used.", th.text_faint);
            *y += 2 * ui.m.row_h;
        }
        for (what, name) in list {
            ui.text_left(Rect::new(r.x, *y, 120 * s, ui.m.row_h), &what, th.text_dim);
            ui.c.push_clip(Rect::new(r.x + 120 * s, *y, r.w - 120 * s, ui.m.row_h));
            ui.text_left(Rect::new(r.x + 120 * s, *y, r.w - 120 * s, ui.m.row_h), &name, th.text);
            ui.c.pop_clip();
            *y += ui.m.row_h;
        }
        ui.text_wrap(Rect::new(r.x, *y + 4 * s, r.w, 3 * ui.m.row_h), "Decoding on the graphics card goes through Windows' own decoders (they use the GPU without being listed here). Hardware is always optional: AV1 and H.264 also decode with Tiephoid's own decoders, so every PC can open your recordings.", th.text_faint);
        *y += 3 * ui.m.row_h;
    }

    fn page_keys(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let th = ui.th;
        let s = ui.s();
        // The first key press while capturing becomes a new shortcut (Escape cancels).
        if let (Some(cmd), Some(&(k, m))) = (self.capture, ui.inp.keys.first()) {
            if k == Key::Escape {
                self.capture = None;
            } else {
                let combo = Combo::new(k, m);
                let users = self.draft.keys.users(&combo, Some(cmd));
                if let Some(old) = self.replace.take() {
                    self.draft.keys.remove(cmd, &old);
                }
                self.draft.keys.add(cmd, combo);
                self.picked = None;
                self.note = Some(if users.is_empty() {
                    format!("{} = {}", info(cmd).label, combo.label())
                } else {
                    format!("{} is also used by {}", combo.label(), info(users[0]).label)
                });
                self.capture = None;
            }
        }
        let note = "Click a shortcut: x removes it, clicking it again changes it (press the new keys). + adds one. Red = used twice.";
        ui.text_left(Rect::new(r.x, *y, r.w, 18 * s), note, th.text_faint);
        *y += 22 * s;
        // The common key: held, it works as Shift with every click and key (a pen's
        // button, a macro pad key, or a key the other hand reaches easily).
        {
            use crate::app::prefs::{key_label, COMMON_KEYS};
            let mut labels: Vec<String> = vec!["None (Shift only)".into()];
            labels.extend(COMMON_KEYS.iter().map(|k| key_label(*k)));
            let opts: Vec<&str> = labels.iter().map(|l| l.as_str()).collect();
            let mut v = self.draft.common_key.and_then(|k| COMMON_KEYS.iter().position(|c| *c == k)).map(|i| i + 1).unwrap_or(0) as u8;
            let users = self.draft.common_key.map(|k| self.draft.keys.users(&Combo::new(k, Default::default()), None)).unwrap_or_default();
            let desc = match users.first() {
                Some(c) => format!("Held, it works as Shift (Shift-click, Shift+key). It no longer runs {}", info(*c).label),
                None => "Held, it works as Shift with every click and key: set a pen button or a macro pad key to it".to_string(),
            };
            if choice(ui, r, y, "Common key", &desc, "p-common-key", &opts, &mut v) {
                self.draft.common_key = if v == 0 { None } else { COMMON_KEYS.get(v as usize - 1).copied() };
            }
        }
        let sr = Rect::new(r.x, *y, (r.w - 10 * s).min(360 * s), 24 * s);
        self.search.ui(ui, sr, "Search actions or keys (:d = the D key, down, page down)");
        *y += 30 * s;
        let q = self.search.text.clone();
        let rowh = 26 * s;
        let mut shown = 0;
        let found = |ci: &super::prefs::CmdInfo, keys: &Keymap| crate::app::prefs::key_search(&q, ci, keys.combos(ci.cmd));
        // The tools first: each tool's key beside the key that does its job at
        // once at the playhead (with the tool not in hand).
        let tools: Vec<(Cmd, Option<Cmd>)> = TOOL_ROWS.iter().copied().filter(|(t, n)| found(info(*t), &self.draft.keys) || n.is_some_and(|n| found(info(n), &self.draft.keys))).collect();
        if !tools.is_empty() {
            *y += 6 * s;
            heading(ui, r, y, "Tools");
            let mut v = self.draft.tool_twice;
            choice(ui, r, y, "A tool's key again", "Pressed with the tool in hand: its job at the playhead, then Select (S S splits). Pick Nothing if you use the right-hand column.", "p-tooltwice", &["Does its job at the playhead", "Nothing (only picks the tool)"], &mut v);
            self.draft.tool_twice = v;
            let w = r.w - 10 * s;
            let name_w = (150 * s).min(w / 3);
            let col_w = (w - name_w) / 2;
            let (c1, c2) = (r.x + name_w, r.x + name_w + col_w);
            ui.text_left(Rect::new(c1 + 4 * s, *y, col_w - 4 * s, 18 * s), "Pick the tool", th.text_dim);
            ui.text_left(Rect::new(c2 + 4 * s, *y, col_w - 4 * s, 18 * s), "Do it now (at the playhead)", th.text_dim);
            *y += 20 * s;
            for (tool, now) in tools {
                shown += 1;
                let row = Rect::new(r.x, *y, w, rowh);
                if row.bottom() > r.y && row.y < r.bottom() {
                    let name = info(tool).label.trim_end_matches(" tool");
                    ui.c.push_clip(Rect::new(row.x, row.y, name_w - 4 * s, rowh));
                    ui.text_left(Rect::new(row.x + 4 * s, row.y, name_w - 8 * s, rowh), name, th.text);
                    ui.c.pop_clip();
                    ui.c.push_clip(Rect::new(c1, row.y, col_w - 4 * s, rowh));
                    self.key_chips(ui, tool, c1, row.y, rowh);
                    ui.c.pop_clip();
                    ui.c.push_clip(Rect::new(c2, row.y, col_w, rowh));
                    match now {
                        Some(n) => {
                            self.key_chips(ui, n, c2, row.y, rowh);
                            ui.tip(Rect::new(c2, row.y, col_w, rowh), info(n).label);
                        }
                        None => ui.text_left(Rect::new(c2 + 4 * s, row.y, col_w - 4 * s, rowh), "-", th.text_faint),
                    }
                    ui.c.pop_clip();
                }
                *y += rowh;
            }
        }
        // Then the rest, a group at a time (in the order the groups first come).
        let mut groups: Vec<&str> = Vec::new();
        for ci in CMDS {
            if !groups.contains(&ci.group) {
                groups.push(ci.group);
            }
        }
        for group in groups {
            let mut first = true;
            for ci in CMDS.iter().filter(|ci| ci.group == group) {
                if TOOL_ROWS.iter().any(|(t, n)| *t == ci.cmd || *n == Some(ci.cmd)) || !found(ci, &self.draft.keys) {
                    continue;
                }
                shown += 1;
                if first {
                    first = false;
                    *y += 6 * s;
                    heading(ui, r, y, group);
                }
                let row = Rect::new(r.x, *y, r.w - 10 * s, rowh);
                if row.bottom() > r.y && row.y < r.bottom() {
                    ui.text_left(Rect::new(row.x + 4 * s, row.y, 220 * s, rowh), ci.label, th.text);
                    self.key_chips(ui, ci.cmd, row.x + 230 * s, row.y, rowh);
                }
                *y += rowh;
            }
        }
        if shown == 0 {
            ui.text_left(Rect::new(r.x, *y, r.w, 18 * s), "No action or key matches the search.", th.text_faint);
            *y += 24 * s;
        }
        *y += 8 * s;
    }

    /// One command's shortcuts as chips from `x` (click: pick, again: change,
    /// x: remove) and its + (add one).
    fn key_chips(&mut self, ui: &mut Ui, cmd: Cmd, x: i32, ry: i32, rowh: i32) {
        let th = ui.th;
        let s = ui.s();
        let mut x = x;
        let label_of = info(cmd).label;
        let combos: Vec<Combo> = self.draft.keys.combos(cmd).to_vec();
        for (j, combo) in combos.iter().enumerate() {
            let label = combo.label();
            let cw = ui.measure(&label) + 14 * s;
            let cr = Rect::new(x, ry + 3 * s, cw, rowh - 6 * s);
            let clash = !self.draft.keys.users(combo, Some(cmd)).is_empty();
            let picked = self.picked == Some((cmd, *combo));
            let changing = self.capture == Some(cmd) && self.replace == Some(*combo);
            let bh = ui.behave(id_n("key-chip", (cmd as usize) * 16 + j), cr);
            let bg = if changing {
                th.accent_dim
            } else if clash {
                th.danger
            } else if bh.hovered || picked {
                th.button_hover
            } else {
                th.button
            };
            ui.c.fill_round_rect(cr, 4 * s, bg);
            ui.text_center(cr, if changing { "Press keys..." } else { &label }, th.text);
            if picked || bh.hovered {
                ui.c.stroke_rect(cr, 1, th.accent_hover);
            }
            ui.tip(cr, if picked { "Click again to change this shortcut; x removes it" } else { "Click to pick this shortcut (then x removes it, another click changes it)" });
            if bh.clicked {
                if picked {
                    // Second click: the next key press replaces it.
                    self.capture = Some(cmd);
                    self.replace = Some(*combo);
                } else {
                    self.picked = Some((cmd, *combo));
                    self.capture = None;
                    self.replace = None;
                }
            }
            x += cw + 4 * s;
            if picked {
                let xr = Rect::new(x, cr.y, cr.h, cr.h);
                let xb = ui.behave(id_n("key-x", (cmd as usize) * 16 + j), xr);
                ui.c.fill_round_rect(xr, 4 * s, if xb.hovered { th.danger } else { th.button });
                ui.text_center(xr, "x", th.text);
                ui.tip(xr, "Remove this shortcut");
                if xb.clicked {
                    self.draft.keys.remove(cmd, combo);
                    self.note = Some(format!("Removed {} from {}", label, label_of));
                    self.picked = None;
                    self.capture = None;
                    self.replace = None;
                }
                x += xr.w + 4 * s;
            }
            x += 2 * s;
        }
        let capturing = self.capture == Some(cmd) && self.replace.is_none();
        let pw = if capturing { ui.measure("Press keys... (Esc)") + 14 * s } else { 24 * s };
        let pr = Rect::new(x, ry + 3 * s, pw, rowh - 6 * s);
        let bh = ui.behave(id_n("key-add", cmd as usize), pr);
        if capturing {
            ui.c.fill_round_rect(pr, ui.radius(), th.accent);
        } else {
            ui.button_face(pr, ui.radius(), &bh, true);
        }
        ui.text_center(pr, if capturing { "Press keys... (Esc)" } else { "+" }, if capturing { th.on_accent } else { th.text });
        if bh.clicked {
            self.capture = if capturing { None } else { Some(cmd) };
            self.replace = None;
            self.picked = None;
        }
    }
}

/// The Keyboard page's tool rows: each tool and the command that does its
/// job at once at the playhead (if it has one).
const TOOL_ROWS: &[(Cmd, Option<Cmd>)] = &[
    (Cmd::ToolSelect, None),
    (Cmd::ToolRazor, Some(Cmd::Split)),
    (Cmd::ToolMarker, Some(Cmd::AddMarker)),
    (Cmd::ToolChapter, Some(Cmd::AddChapter)),
    (Cmd::ToolHighlight, Some(Cmd::Highlight)),
    (Cmd::ToolSpeed, Some(Cmd::SpeedZone)),
    (Cmd::ToolKeyframe, Some(Cmd::KeyframeHere)),
    (Cmd::ToolArea, None),
    (Cmd::ToolSuggest, None),
    (Cmd::ToolSlip, None),
    (Cmd::ToolRipple, None),
    (Cmd::ToolDuck, None),
    (Cmd::ToolSocial, None),
    (Cmd::ToolCrop, None),
];

// ----- widgets ------------------------------------------------------------------

/// A table of words in columns, each with an x that removes it; the index
/// of the one removed.
fn word_table(ui: &mut Ui, r: Rect, y: &mut i32, key: &str, words: &[String]) -> Option<usize> {
    let s = ui.s();
    let th = ui.th;
    let rh = ui.m.row_h;
    let w = r.w - 10 * s;
    if words.is_empty() {
        ui.text_left(Rect::new(r.x, *y, w, rh), "(none)", th.text_faint);
        *y += rh;
        return None;
    }
    let cell_w = (words.iter().map(|t| ui.measure(t)).max().unwrap_or(0) + rh + 20 * s).clamp(110 * s, w.max(110 * s));
    let cols = (w / cell_w).max(1);
    let cell_w = w / cols;
    let rows = (words.len() as i32 + cols - 1) / cols;
    let tr = Rect::new(r.x, *y, cols * cell_w, rows * rh);
    ui.c.fill_round_rect(tr, 3 * s, th.panel_alt);
    let mut gone = None;
    for (i, t) in words.iter().enumerate() {
        let (c, row) = (i as i32 % cols, i as i32 / cols);
        let cr = Rect::new(tr.x + c * cell_w, tr.y + row * rh, cell_w, rh);
        if row > 0 && c == 0 {
            ui.c.hline(tr.x, tr.right(), cr.y, 1, th.border);
        }
        if c > 0 {
            ui.c.vline(cr.x, cr.y, cr.bottom(), 1, th.border);
        }
        let xr = Rect::new(cr.right() - rh, cr.y, rh, rh).shrink(3 * s);
        ui.c.push_clip(Rect::new(cr.x, cr.y, cr.w - rh, rh));
        ui.text_left(Rect::new(cr.x + 8 * s, cr.y, cr.w - rh - 8 * s, rh), t, th.text);
        ui.c.pop_clip();
        let b = ui.behave(id_n(key, i), xr);
        ui.c.fill_round_rect(xr, 3 * s, if b.hovered { th.danger } else { th.button });
        ui.text_center(xr, "x", th.text);
        ui.tip(xr, "Remove it from the list");
        if b.clicked {
            gone = Some(i);
        }
    }
    if !crate::ui::FLAT {
        ui.c.stroke_rect(tr, 1, th.border);
    }
    *y += tr.h + 4 * s;
    gone
}

pub(super) fn heading(ui: &mut Ui, r: Rect, y: &mut i32, text: &str) {
    let s = ui.s();
    let th = ui.th;
    ui.text_left(Rect::new(r.x, *y, r.w, 20 * s), text, th.accent_hover);
    ui.c.hline(r.x, r.right() - 10 * s, *y + 20 * s, 1, th.border);
    *y += 26 * s;
}

/// Title + description on the left; a control on the right.
fn row_rects(ui: &mut Ui, r: Rect, y: &mut i32, title: &str, desc: &str, control_w: i32) -> Rect {
    let s = ui.s();
    let th = ui.th;
    let w = r.w - 10 * s;
    let text_w = (w - control_w - 12 * s).max(60 * s);
    // The description wraps onto more lines rather than being cut short.
    let desc_h = ui.wrap_h(text_w, desc);
    let h = (20 * s + desc_h).max(42 * s);
    let row = Rect::new(r.x, *y, w, h);
    ui.text_left(Rect::new(row.x + 4 * s, row.y + 2 * s, text_w, 18 * s), title, th.text);
    ui.text_wrap(Rect::new(row.x + 4 * s, row.y + 18 * s, text_w, desc_h), desc, th.text_faint);
    *y += h + 6 * s;
    Rect::new(row.right() - control_w, row.y + 8 * s, control_w, 24 * s)
}

fn toggle(ui: &mut Ui, r: Rect, y: &mut i32, title: &str, desc: &str, key: &str, v: &mut bool) {
    let s = ui.s();
    let cr = row_rects(ui, r, y, title, desc, 90 * s);
    let half = cr.w / 2;
    for (i, (label, on)) in [("Off", false), ("On", true)].into_iter().enumerate() {
        let br = Rect::new(cr.x + i as i32 * half, cr.y, half - 2 * s, cr.h);
        let bh = ui.behave(id(&format!("{key}-{i}")), br);
        let sel = *v == on;
        let col = ui.choice_face(br, ui.radius(), sel, &bh);
        ui.text_center(br, label, col);
        if bh.clicked {
            *v = on;
        }
    }
}

/// A slider row; Some(new value) when it moved (snapped to `step`).
fn slider_row(ui: &mut Ui, r: Rect, y: &mut i32, title: &str, desc: &str, key: &str, v: f32, lo: f32, hi: f32, step: f32, unit: &str) -> Option<f32> {
    let s = ui.s();
    let th = ui.th;
    let cr = row_rects(ui, r, y, title, desc, 260 * s);
    let sr = Rect::new(cr.x, cr.y, cr.w - 70 * s, cr.h);
    let mut f = (v - lo) / (hi - lo);
    let moved = ui.slider(id(key), sr, &mut f);
    let shown = if step >= 1.0 { format!("{v:.0} {unit}") } else { format!("{v:.2} {unit}") };
    ui.text_right(Rect::new(sr.right(), cr.y, 66 * s, cr.h), &shown, th.text);
    moved.then(|| ((lo + f * (hi - lo)) / step).round() * step)
}

/// A multi-option row: two choices stay as paired buttons; more use a compact select.
fn choice(ui: &mut Ui, r: Rect, y: &mut i32, title: &str, desc: &str, key: &str, labels: &[&str], v: &mut u8) -> bool {
    let s = ui.s();
    let cur = (*v as usize).min(labels.len().saturating_sub(1));
    let control_w = if labels.len() <= 2 {
        labels.iter().map(|l| ui.measure(l) + 16 * s).sum::<i32>() + 4 * s
    } else {
        crate::ui::form::select_w(ui, labels.get(cur).copied().unwrap_or(""), 200 * s)
    };
    let cr = row_rects(ui, r, y, title, desc, control_w.max(90 * s));
    let mut changed = false;
    if labels.len() <= 2 {
        if let Some(i) = crate::ui::form::choice(ui, id(key), cr, labels, cur) {
            if i != cur {
                *v = i as u8;
                changed = true;
            }
        }
    } else if let Some(i) = crate::ui::form::select(ui, id(key), Rect::new(cr.x, cr.y, control_w.min(cr.w), cr.h), labels, cur) {
        if i != cur {
            *v = i as u8;
            changed = true;
        }
    }
    changed
}

impl PrefsDialog {
    /// Open on the Keyboard page (Help > Keyboard Shortcuts).
    /// A recording is being checked (Training page): the window must keep drawing.
    pub fn checking(&self) -> bool {
        self.train_job.is_some() || super::voice_fit::running()
    }

    /// A file picked in the editor's file window for the Training page.
    /// A file or folder picked for it: 0 a recording, 1 its transcription
    /// (Training), 2 the offices folder (General).
    pub fn picked_for_training(&mut self, which: u8, p: &std::path::Path) {
        if which == 2 {
            self.offices_field.set(&p.display().to_string());
            self.draft.offices_dir = self.offices_field.text.trim().to_string();
            return;
        }
        let field = if which == 0 { &mut self.train_media } else { &mut self.train_srt };
        field.set(&p.display().to_string());
        // The transcription usually sits beside the recording with the same name.
        if which == 0 && self.train_srt.text.trim().is_empty() {
            if let Some(t) = ["srt", "vtt"].iter().map(|e| p.with_extension(e)).find(|t| t.exists()) {
                self.train_srt.set(&t.display().to_string());
            }
        }
    }

    pub fn set_page(&mut self, page: usize) {
        self.page = page.min(PAGES.len() - 1);
        self.train_mins = None;
        self.models = None;
        self.scroll = 0;
    }

    pub fn show_keyboard(&mut self) {
        self.set_page(PAGES.len() - 1);
    }

    /// Voice training: the material so far, adding recordings, and training on them.
    fn page_training(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let s = ui.s();
        let th = ui.th;
        let rh = ui.m.row_h;
        heading(ui, r, y, "Voice training");
        let tw = r.w - 10 * s;
        *y += ui.text_wrap(
            Rect::new(r.x, *y, tw, 0),
            "Tiephoid learns your voice from your own speech, and only from lines you have checked. Everything stays on this PC.",
            th.text_faint,
        ) + 6 * s;
        for step in [
            "1. Transcribe a project (Transcript panel, Transcribe speech) and save it.",
            "2. Go through the whole transcript line by line. When a line is wrong, correct it (double-click its text); when it is right, click its tick. The tick turns green: the line is confirmed.",
            "3. Confirmed lines are training material straight away; there is nothing to add. Take a tick back and that line is no longer used. Lines that aren't confirmed are never used.",
            "4. Train (below) when there is enough: a few minutes of confirmed speech.",
        ] {
            *y += ui.text_wrap(Rect::new(r.x + 8 * s, *y, tw - 8 * s, 0), step, th.text_dim) + 2 * s;
        }
        *y += 10 * s;
        self.model_picker(ui, r, y);
        if let Some(r) = self.train_job.as_ref().and_then(|j| match j.try_recv() {
            Ok(r) => Some(r),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Err("the check stopped unexpectedly".into())),
        }) {
            self.train_job = None;
            self.train_mins = None;
            self.train_note = Some(match r {
                Ok(m) => {
                    self.train_media.set("");
                    self.train_srt.set("");
                    m
                }
                Err(e) => e,
            });
        }
        let mins = *self.train_mins.get_or_insert_with(|| super::voice_train::training_dir().map(|d| super::voice_train::training_minutes(&d)).unwrap_or(0.0));
        let people_n = self.draft.voice_people.len();
        heading(ui, r, y, "Material");
        let (done, all, saved) = self.project_lines;
        let (line, col) = if all == 0 {
            ("This project has no transcript lines yet.".to_string(), th.text_dim)
        } else if !saved {
            (format!("This project: {done} of {all} lines confirmed. Save the project so they can be used."), th.caution_text)
        } else if done == all {
            (format!("This project: all {all} lines confirmed and in use."), th.text)
        } else {
            (format!("This project: {done} of {all} lines confirmed and in use; {} still to check.", all - done), th.text)
        };
        *y += ui.text_wrap(Rect::new(r.x, *y, r.w - 10 * s, 0), &line, col) + 2 * s;
        ui.text_left(
            Rect::new(r.x, *y, r.w - 10 * s, rh),
            &format!("In all (every project and file): {mins:.1} minute(s) of speech · {people_n} person(s)"),
            th.text,
        );
        ui.tip(
            Rect::new(r.x, *y, r.w - 10 * s, rh),
            "A few confirmed lines may not be used: ones with numbers or (inaudible), longer than 16 seconds, shorter than half a second, or where two people talk at once.",
        );
        *y += rh + 4 * s;
        if mins < 2.0 {
            ui.text_wrap(
                Rect::new(r.x, *y, r.w - 10 * s, 2 * ui.m.text_h()),
                "Too little material yet to help much — aim for a few minutes of confirmed speech per person.",
                th.caution_text,
            );
            *y += 2 * ui.m.text_h() + 8 * s;
        }
        *y += 6 * s;
        heading(ui, r, y, "Add from files");
        ui.text_wrap(
            Rect::new(r.x, *y, r.w - 10 * s, 2 * ui.m.text_h()),
            "A recording and its transcription, checked by you first: every line is taken as right. If all of it is a little early or late, that is corrected.",
            th.text_faint,
        );
        *y += 2 * ui.m.text_h() + 8 * s;
        let bw = 90 * s;
        let mw = (r.w - 10 * s - bw - 6 * s).clamp(120 * s, 520 * s);
        let ev_m = self.train_media.ui(ui, Rect::new(r.x, *y, mw, rh), "Recording (sound or video)");
        let br = Rect::new(r.x + mw + 6 * s, *y, bw, rh);
        if ui.button(id("p-tr-bm"), br, "Browse...") {
            self.browse = Some(0);
        }
        ui.tip(br, "Pick the recording");
        *y += rh + 4 * s;
        let ev_s = self.train_srt.ui(ui, Rect::new(r.x, *y, mw, rh), "Transcription (.srt / .vtt)");
        let br = Rect::new(r.x + mw + 6 * s, *y, bw, rh);
        if ui.button(id("p-tr-bs"), br, "Browse...") {
            self.browse = Some(1);
        }
        ui.tip(br, "Pick its transcription");
        *y += rh + 6 * s;
        if !self.draft.voice_people.is_empty() {
            let names: Vec<&str> = self.draft.voice_people.iter().map(|p| p.name.as_str()).collect();
            if self.train_person as usize >= names.len() {
                self.train_person = 0;
            }
            let pr = Rect::new(r.x, *y, 140 * s, rh);
            if let Some(pick) = crate::ui::form::select(ui, id("p-tr-who"), pr, &names, self.train_person as usize) {
                self.train_person = pick as u8;
            }
            ui.tip(pr, "Who speaks in this recording");
            let go = Rect::new(pr.right() + 8 * s, *y, 160 * s, rh);
            let click = ui.button(id("p-tr-add"), go, "Check & add");
            ui.tip(go, "Check timing against the sound, shift if needed, append to from-files.tielist");
            if click || ev_m.enter || ev_s.enter {
                let person = self.draft.voice_people.get(self.train_person as usize).map(|p| p.name.clone());
                match person {
                    Some(name) => {
                        let media = self.train_media.text.trim();
                        let srt = self.train_srt.text.trim();
                        if media.is_empty() || srt.is_empty() {
                            self.train_note = Some("Pick both a recording and its transcription".into());
                        } else if self.train_job.is_none() {
                            let (media, srt) = (std::path::PathBuf::from(media), std::path::PathBuf::from(srt));
                            let (tx, rx) = std::sync::mpsc::channel();
                            std::thread::spawn(move || {
                                let _ = tx.send(super::voice_train::add_file_material(&media, -1, &srt, &name, true));
                            });
                            self.train_job = Some(rx);
                            self.train_note = Some("Checking the recording...".into());
                        }
                    }
                    None => self.train_note = Some("Add a person on Captions & Words first".into()),
                }
            }
            *y += rh + 10 * s;
        } else {
            ui.text_left(Rect::new(r.x, *y, r.w - 10 * s, rh), "Add a person on Captions & Words first.", th.text_faint);
            *y += rh + 10 * s;
        }
        if let Some(n) = &self.train_note {
            ui.text_wrap(Rect::new(r.x, *y, r.w - 10 * s, 4 * ui.m.text_h()), n, th.text);
            *y += 4 * ui.m.text_h() + 8 * s;
        }
        self.train_section(ui, r, y, mins);
    }

    /// The models folder (read again when it was forgotten).
    fn models_seen(&mut self) -> &ModelsSeen {
        use super::voice_fit as fit;
        if self.models.is_none() {
            let dir = fit::models_dir();
            let writable = dir.as_deref().is_some_and(fit::writable);
            let list = dir.as_deref().map(fit::list_models).unwrap_or_default();
            let stopped = super::voice_train::training_dir().and_then(|d| fit::stopped_run(&d));
            self.models = Some(ModelsSeen { dir, list, writable, stopped });
        }
        self.models.as_ref().expect("read above")
    }

    /// The speech model transcription uses: every model in the models folder.
    fn model_picker(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        use super::voice_fit as fit;
        let s = ui.s();
        let th = ui.th;
        let rh = ui.m.row_h;
        let tw = r.w - 10 * s;
        let list = self.models_seen().list.clone();
        heading(ui, r, y, "Transcription model");
        if list.is_empty() {
            let msg = match fit::model_in_use() {
                Some(p) => format!("No models in the models folder yet. Until then: {}", p.display()),
                None => "None here. Whisper models are picked and downloaded in the Transcript panel's model list.".to_string(),
            };
            ui.text_wrap(Rect::new(r.x, *y, tw, 2 * ui.m.text_h()), &msg, th.caution_text);
            *y += 2 * ui.m.text_h() + 10 * s;
            return;
        }
        let picked = if self.draft.speech_model.is_empty() { fit::STANDARD.to_string() } else { self.draft.speech_model.clone() };
        let mut names: Vec<String> = list.iter().map(|m| m.name.clone()).collect();
        let mut at = list.iter().position(|m| m.file.eq_ignore_ascii_case(&picked));
        if at.is_none() {
            // Picked, but not there (moved away, deleted): said so; speech.tiem is used.
            names.push(format!("{} (missing)", fit::display_name(&picked)));
            at = Some(names.len() - 1);
        }
        let nr: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
        let pr = Rect::new(r.x, *y, (tw).clamp(120 * s, 300 * s), rh);
        if let Some(k) = crate::ui::form::select(ui, id("p-model"), pr, &nr, at.unwrap_or(0)) {
            if let Some(m) = list.get(k) {
                self.draft.speech_model = m.file.clone();
            }
        }
        ui.tip(pr, "The model that turns speech into captions (Transcribe), by its file name in the models folder.");
        *y += rh + 4 * s;
        if at.is_some_and(|a| a >= list.len()) {
            ui.text_wrap(Rect::new(r.x, *y, tw, 2 * ui.m.text_h()), "That model is not in the models folder any more, so speech is used. Pick another.", th.caution_text);
            *y += 2 * ui.m.text_h() + 4 * s;
        }
        *y += 6 * s;
    }

    /// Where the models are (and a warning when it can't be written to).
    fn models_folder(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let s = ui.s();
        let th = ui.th;
        let tw = r.w - 10 * s;
        let (dir, writable) = {
            let m = self.models_seen();
            (m.dir.clone(), m.writable)
        };
        let shown = dir.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| "in your settings folder".into());
        ui.text_wrap(Rect::new(r.x, *y, tw, 2 * ui.m.text_h()), &format!("Models folder: {shown}"), th.text_dim);
        *y += 2 * ui.m.text_h() + 4 * s;
        if !writable {
            ui.text_wrap(
                Rect::new(r.x, *y, tw, 2 * ui.m.text_h()),
                "Tiephoid can't save in this folder (is the drive full or read-only?), so training can't keep a new version.",
                th.caution_text,
            );
            *y += 2 * ui.m.text_h() + 8 * s;
        }
    }

    /// Training a new version of a model on the material.
    fn train_section(&mut self, ui: &mut Ui, r: Rect, y: &mut i32, mins: f64) {
        use super::voice_fit as fit;
        let s = ui.s();
        let th = ui.th;
        let rh = ui.m.row_h;
        let tw = r.w - 10 * s;
        let st = fit::status();
        let running = st.as_ref().is_some_and(|j| j.running);
        if self.fit_was_running && !running {
            self.models = None; // (a run ended: the model and its dated original changed)
        }
        self.fit_was_running = running;
        *y += 6 * s;
        heading(ui, r, y, "Train");
        ui.text_wrap(
            Rect::new(r.x, *y, tw, 5 * ui.m.text_h()),
            "Trains the model you pick here on the material above. First the model is copied; the original is then renamed with the date and time and never changed, and the copy is trained. About one line in six is set aside to check it: only a better result is kept; otherwise the original gets its name back. Uses the graphics card when it can; you can keep editing.",
            th.text_faint,
        );
        *y += 5 * ui.m.text_h() + 8 * s;
        self.models_folder(ui, r, y);
        let (list, writable, stopped) = {
            let m = self.models_seen();
            (m.list.clone(), m.writable, m.stopped.clone())
        };
        let bw = 120 * s;
        if running {
            let j = st.as_ref().expect("running");
            let pw = (tw - bw - 10 * s).clamp(80 * s, 400 * s);
            let frac = if j.total > 0 { j.done as f32 / j.total as f32 } else { 0.0 };
            ui.progress_bar(Rect::new(r.x, *y + (rh - 10 * s) / 2, pw, 10 * s), frac, false);
            let sr = Rect::new(r.x + pw + 10 * s, *y, bw, rh);
            if j.stopping {
                ui.text_left(sr, "Stopping...", th.text_dim);
            } else if ui.button(id("p-fit-stop"), sr, "Stop") {
                fit::stop();
            }
            ui.tip(sr, "Stop and keep the place: Continue carries on from there");
            *y += rh + 4 * s;
            ui.text_left(Rect::new(r.x, *y, tw, rh), &j.note, th.text);
            *y += rh + 8 * s;
        } else if writable && !list.is_empty() {
            // The model to train: the one picked for transcription unless another is chosen.
            let picked = if self.draft.speech_model.is_empty() { fit::STANDARD.to_string() } else { self.draft.speech_model.clone() };
            let from = self.train_from.clone().filter(|f| list.iter().any(|m| &m.file == f)).unwrap_or(picked);
            let at = list.iter().position(|m| m.file.eq_ignore_ascii_case(&from)).unwrap_or(0);
            let names: Vec<&str> = list.iter().map(|m| m.name.as_str()).collect();
            let lw = ui.measure("Model to train") + 10 * s;
            ui.text_left(Rect::new(r.x, *y, lw, rh), "Model to train", th.text_dim);
            let fr = Rect::new(r.x + lw, *y, (tw - lw).clamp(100 * s, 260 * s), rh);
            if let Some(k) = crate::ui::form::select(ui, id("p-fit-from"), fr, &names, at) {
                self.train_from = list.get(k).map(|m| m.file.clone());
            }
            let from_file = list.get(at).map(|m| m.file.clone()).unwrap_or_default();
            let name = fit::display_name(&from_file);
            ui.tip(fr, &format!("{name} is trained; before it starts, the original is kept as {name}-<date>_<time> (only renamed, never changed)."));
            *y += rh + 6 * s;
            let b1 = Rect::new(r.x, *y, bw, rh);
            let start = |fresh: bool, note: &mut Option<String>| {
                *note = fit::start(&from_file, fresh).err();
            };
            if let Some((done, total, file)) = stopped {
                if ui.accent_button(id("p-fit-go"), b1, "Continue") {
                    self.fit_note = fit::start(&file, false).err();
                }
                ui.tip(b1, &format!("Carry on training {} from step {done} of {total} (from the start again if the material changed)", fit::display_name(&file)));
                let b2 = Rect::new(b1.right() + 8 * s, *y, bw, rh);
                if ui.button(id("p-fit-new"), b2, "Start again") {
                    start(true, &mut self.fit_note);
                }
                ui.tip(b2, "Put the stopped run's model back as it was, then train the model picked here from the beginning");
            } else {
                if ui.accent_button(id("p-fit-go"), b1, "Train") {
                    start(true, &mut self.fit_note);
                }
                ui.tip(b1, "Train on the material now (a few minutes on a graphics card)");
            }
            *y += rh + 6 * s;
            if mins < 1.0 {
                ui.text_wrap(Rect::new(r.x, *y, tw, 2 * ui.m.text_h()), "Training needs at least a minute of confirmed speech.", th.caution_text);
                *y += 2 * ui.m.text_h() + 4 * s;
            }
            if let Some((ok, msg)) = st.as_ref().and_then(|j| j.end.clone()) {
                ui.text_wrap(Rect::new(r.x, *y, tw, 3 * ui.m.text_h()), &msg, if ok { th.text } else { th.caution_text });
                *y += 3 * ui.m.text_h() + 6 * s;
            }
        }
        if let Some(n) = &self.fit_note {
            ui.text_wrap(Rect::new(r.x, *y, tw, 2 * ui.m.text_h()), n, th.caution_text);
            *y += 2 * ui.m.text_h() + 6 * s;
        }
    }

    /// Voice-training stage 2: people list + channel → person (shared model assumption).
    fn page_people(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        use super::voice_people::{add_person, remove_person, set_channel_person};
        let s = ui.s();
        let th = ui.th;
        let rh = ui.m.row_h;
        heading(ui, r, y, &format!("People ({})", self.draft.voice_people.len()));
        ui.text_wrap(
            Rect::new(r.x, *y, r.w - 10 * s, 3 * ui.m.text_h() + 4 * s),
            "Names for voices you train. Link channel labels (Microphone, Mic 1, …) so different projects feed the same person. One shared personal model for now; see the Training page.",
            th.text_faint,
        );
        *y += 3 * ui.m.text_h() + 10 * s;
        // Add person: name + Add.
        let fr = Rect::new(r.x, *y, (r.w - 100 * s).clamp(80 * s, 320 * s), rh);
        let ev = self.person_field.ui(ui, fr, "Person's name");
        let ar = Rect::new(fr.right() + 6 * s, *y, 70 * s, rh);
        let add = ui.button(id("p-padd"), ar, "Add");
        ui.tip(ar, "Add this person to the list");
        if add || ev.enter {
            match add_person(&mut self.draft.voice_people, &self.person_field.text, "en") {
                Ok(()) => {
                    self.person_field.set("");
                    self.note = None;
                }
                Err(msg) => self.note = Some(msg.into()),
            }
        }
        *y += rh + 8 * s;
        // People rows: name · language · remove.
        let people = self.draft.voice_people.clone();
        if people.is_empty() {
            ui.text_left(Rect::new(r.x, *y, r.w - 10 * s, rh), "(none yet — add yourself first)", th.text_faint);
            *y += rh + 8 * s;
        } else {
            for (i, p) in people.iter().enumerate() {
                let row = Rect::new(r.x, *y, r.w - 10 * s, rh);
                ui.c.fill_round_rect(row, 3 * s, th.panel_alt);
                ui.text_left(Rect::new(row.x + 8 * s, row.y, row.w - 100 * s, rh), &format!("{}  ({})", p.name, p.language), th.text);
                let xr = Rect::new(row.right() - rh - 4 * s, row.y + 2 * s, rh - 4 * s, rh - 4 * s);
                let b = ui.behave(id_n("p-prem", i), xr);
                ui.c.fill_round_rect(xr, 3 * s, if b.hovered { th.danger } else { th.button });
                ui.text_center(xr, "x", th.text);
                ui.tip(xr, "Remove this person and their channel links");
                if b.clicked {
                    remove_person(&mut self.draft.voice_people, &mut self.draft.voice_channels, &p.id);
                    if self.channel_person as usize >= self.draft.voice_people.len() {
                        self.channel_person = 0;
                    }
                }
                *y += rh + 4 * s;
            }
            *y += 4 * s;
        }
        heading(ui, r, y, &format!("Channels → people ({})", self.draft.voice_channels.len()));
        ui.text_wrap(
            Rect::new(r.x, *y, r.w - 10 * s, 2 * ui.m.text_h() + 4 * s),
            "Type a channel label exactly as it appears on the timeline (or after rename). Apply links matching audio channels; renaming a linked channel keeps the person.",
            th.text_faint,
        );
        *y += 2 * ui.m.text_h() + 10 * s;
        if self.draft.voice_people.is_empty() {
            ui.text_left(Rect::new(r.x, *y, r.w - 10 * s, rh), "Add a person above before linking channels.", th.text_faint);
            *y += rh + 12 * s;
            return;
        }
        let names: Vec<&str> = self.draft.voice_people.iter().map(|p| p.name.as_str()).collect();
        if self.channel_person as usize >= names.len() {
            self.channel_person = 0;
        }
        let cfr = Rect::new(r.x, *y, (r.w - 220 * s).clamp(80 * s, 240 * s), rh);
        let cev = self.channel_field.ui(ui, cfr, "Channel label (e.g. Microphone)");
        let pr = Rect::new(cfr.right() + 6 * s, *y, 100 * s, rh);
        if let Some(pick) = crate::ui::form::select(ui, id("p-chwho"), pr, &names, self.channel_person as usize) {
            self.channel_person = pick as u8;
        }
        ui.tip(pr, "Person this channel belongs to");
        let link_r = Rect::new(pr.right() + 6 * s, *y, 70 * s, rh);
        let link = ui.button(id("p-chadd"), link_r, "Link");
        ui.tip(link_r, "Link this channel label to the selected person");
        if link || cev.enter {
            let pid = self.draft.voice_people.get(self.channel_person as usize).map(|p| p.id.clone());
            if let Some(pid) = pid {
                match set_channel_person(&mut self.draft.voice_channels, &self.channel_field.text, &pid, &self.draft.voice_people) {
                    Ok(()) => {
                        self.channel_field.set("");
                        self.note = None;
                    }
                    Err(msg) => self.note = Some(msg.into()),
                }
            }
        }
        *y += rh + 8 * s;
        let aliases = self.draft.voice_channels.clone();
        let people = self.draft.voice_people.clone();
        if aliases.is_empty() {
            ui.text_left(Rect::new(r.x, *y, r.w - 10 * s, rh), "(no channel links yet)", th.text_faint);
            *y += rh + 12 * s;
        } else {
            for (i, (ch, pid)) in aliases.iter().enumerate() {
                let who = people.iter().find(|p| p.id == *pid).map(|p| p.name.as_str()).unwrap_or("?");
                let label = format!("{ch}  →  {who}");
                let row = Rect::new(r.x, *y, r.w - 10 * s, rh);
                ui.c.fill_round_rect(row, 3 * s, th.panel_alt);
                ui.text_left(Rect::new(row.x + 8 * s, row.y, row.w - 100 * s, rh), &label, th.text);
                let xr = Rect::new(row.right() - rh - 4 * s, row.y + 2 * s, rh - 4 * s, rh - 4 * s);
                let b = ui.behave(id_n("p-chrem", i), xr);
                ui.c.fill_round_rect(xr, 3 * s, if b.hovered { th.danger } else { th.button });
                ui.text_center(xr, "x", th.text);
                ui.tip(xr, "Remove this channel link");
                if b.clicked {
                    self.draft.voice_channels.retain(|(c, _)| c != ch);
                }
                *y += rh + 4 * s;
            }
            *y += 8 * s;
        }
    }

    fn page_words(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        let s = ui.s();
        let th = ui.th;
        let rh = ui.m.row_h;
        self.page_people(ui, r, y);
        self.model_picker(ui, r, y);
        heading(ui, r, y, "Captions");
        let p = &mut self.draft;
        toggle(ui, r, y, "Captions on the preview at start", "The caption under the playhead is shown over the picture when Tiephoid opens.", "p-capshow", &mut p.cap_show);
        toggle(ui, r, y, "Captions lane at start", "The Captions lane on the timeline, between video and audio, when Tiephoid opens.", "p-captl", &mut p.cap_timeline);
        toggle(ui, r, y, "Areas bar at start", "The Areas bar under the ruler (cut / quiet / review, highlights, socials) when Tiephoid opens (default on).", "p-areatl", &mut p.area_timeline);
        toggle(ui, r, y, "Highlight strips at start", "Yellow highlight strips inside the Areas bar when Tiephoid opens (default on).", "p-hltl", &mut p.hl_timeline);
        toggle(ui, r, y, "Social strips at start", "Social strips inside the Areas bar when Tiephoid opens (default on).", "p-shottl", &mut p.shot_timeline);
        let lists: [(&str, &str, &str); 4] = [
            ("Foul words", "Found by Foul words, Find retakes and Censor. End a word with * for every word starting so (\"fuck*\" also finds \"fucking\").", "Add a foul word (word* for word starts)"),
            ("Never foul", "Ordinary words that start like a foul one (\"cocktail\"): never counted, even when a foul entry matches.", "Add a word that is never foul"),
            ("Retake phrases", "Find retakes puts a marker where one of these is said (\"let me try that again\"), also when it runs over several lines.", "Add a phrase"),
            ("Filler words", "Cut by Cut fillers (Transcript > Check): \"um\", \"uh\". End a word with * for every word starting so.", "Add a filler word"),
        ];
        for (k, (title, desc, hint)) in lists.iter().enumerate() {
            heading(ui, r, y, &format!("{title} ({})", self.list(k).len()));
            ui.text_wrap(Rect::new(r.x, *y, r.w - 10 * s, 2 * ui.m.text_h() + 4 * s), desc, th.text_faint);
            *y += 2 * ui.m.text_h() + 8 * s;
            // Add: type, then Enter or Add.
            let fr = Rect::new(r.x, *y, (r.w - 100 * s).clamp(80 * s, 320 * s), rh);
            let ev = self.word_fields[k].ui(ui, fr, hint);
            let ar = Rect::new(fr.right() + 6 * s, *y, 70 * s, rh);
            let add = ui.button(id_n("p-wadd", k), ar, "Add");
            if add || ev.enter {
                let w = super::captions::word_entry(&self.word_fields[k].text);
                if !w.is_empty() {
                    let list = self.list(k);
                    if !list.contains(&w) {
                        list.push(w);
                    }
                    self.word_fields[k].set("");
                }
            }
            *y += rh + 6 * s;
            let list = self.list(k).clone();
            if let Some(i) = word_table(ui, r, y, &format!("p-wt{k}"), &list) {
                self.list(k).remove(i);
            }
            *y += 8 * s;
        }
    }

    fn list(&mut self, k: usize) -> &mut Vec<String> {
        match k {
            0 => &mut self.draft.foul_words,
            1 => &mut self.draft.fine_words,
            2 => &mut self.draft.retake_phrases,
            _ => &mut self.draft.filler_words,
        }
    }

    /// Open on Quiet & Effects (from the Quiet times window).
    /// Screenshots: Socials with entries open.
    #[cfg(test)]
    pub fn shot_socials(&mut self) {
        self.socials_page.shot_open(&self.draft.socials);
    }

    pub fn show_quiet(&mut self) {
        self.set_page(QUIET_PAGE);
    }

    /// Quiet & Effects: save the Quiet times settings as a profile of your own
    /// (named; the same name replaces it), or delete yours; always in view.
    fn quiet_profile_bar(&mut self, ui: &mut Ui, r: Rect) {
        use super::quiet::QuietSettings;
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        ui.c.hline(r.x, r.right() - 10 * s, r.y + 2 * s, s.max(1), th.border);
        let p = &self.draft;
        let cur = QuietSettings { threshold_db: p.quiet_threshold, keep_around: p.quiet_keep, min_speech: p.quiet_min_speech, min_quiet: p.quiet_min_quiet };
        let mine = super::quiet::user_profiles();
        let y = r.y + 8 * s;
        let label = "Save as profile";
        let lw = ui.measure(label) + 12 * s;
        ui.text_left(Rect::new(r.x, y, lw, rh), label, th.text);
        let bw = 70 * s;
        let del = mine.iter().find(|(_, q)| *q == cur).map(|(n, _)| n.clone());
        let dw = if del.is_some() { 80 * s } else { 0 };
        let fw = (r.w - 10 * s - lw - bw - dw - 12 * s).clamp(80 * s, 300 * s);
        let fr = Rect::new(r.x + lw, y, fw, rh);
        let ev = self.qprof_name.ui(ui, fr, "Its name");
        ui.tip(fr, "Name these Quiet times settings to pick them again here and in Quiet times (the same name replaces it)");
        let br = Rect::new(fr.right() + 6 * s, y, bw, rh);
        if ui.button(id("p-qprof-save"), br, "Save") || ev.enter {
            let name = self.qprof_name.text.trim().to_string();
            self.qprof_note = Some(match super::quiet::save_profile(&name, cur) {
                Ok(()) => {
                    self.qprof_name.set("");
                    format!("Saved \"{name}\": it's in the Profile list")
                }
                Err(e) => e,
            });
        }
        if let Some(name) = del {
            let dr = Rect::new(br.right() + 6 * s, y, dw, rh);
            if ui.button(id("p-qprof-del"), dr, "Delete") {
                self.qprof_note = Some(match super::quiet::delete_profile(&name) {
                    Ok(()) => format!("Deleted \"{name}\""),
                    Err(e) => e,
                });
            }
            ui.tip(dr, &format!("Delete your profile \"{name}\" from the list (the settings stay as they are)"));
        }
        let note = self.qprof_note.clone().unwrap_or_else(|| "Your profile is offered in the Profile list at the top and in the Quiet times window.".into());
        ui.text_left(Rect::new(r.x, y + rh + 2 * s, r.w - 10 * s, 18 * s), &note, if self.qprof_note.is_some() { th.text_dim } else { th.text_faint });
    }

    fn page_quiet(&mut self, ui: &mut Ui, r: Rect, y: &mut i32) {
        use super::quiet::{profile_of, QuietSettings, PROFILES};
        heading(ui, r, y, "Quiet times");
        let p = &mut self.draft;
        let cur = QuietSettings { threshold_db: p.quiet_threshold, keep_around: p.quiet_keep, min_speech: p.quiet_min_speech, min_quiet: p.quiet_min_quiet };
        // The built-in profiles, then yours; Custom when the settings match none.
        let mine = super::quiet::user_profiles();
        let mine_at = mine.iter().position(|(_, q)| *q == cur);
        let names: Vec<&str> = PROFILES.iter().map(|(n, _)| *n).chain(mine.iter().map(|(n, _)| n.as_str())).chain(std::iter::once("Custom")).collect();
        let mut i = profile_of(&cur).or(mine_at.map(|k| k + PROFILES.len())).unwrap_or(names.len() - 1) as u8;
        if choice(ui, r, y, "Profile", "Starting points (built in, then yours); moving a setting below makes it Custom.", "p-qprof", &names, &mut i) {
            let pick = PROFILES.get(i as usize).map(|(_, q)| *q).or_else(|| mine.get((i as usize).wrapping_sub(PROFILES.len())).map(|(_, q)| *q));
            if let Some(q) = pick {
                (p.quiet_threshold, p.quiet_keep, p.quiet_min_speech, p.quiet_min_quiet) = (q.threshold_db, q.keep_around, q.min_speech, q.min_quiet);
            }
        }
        // (Saving them as a profile: the bar at the bottom, `quiet_profile_bar`.)
        let p = &mut self.draft;
        if let Some(v) = slider_row(ui, r, y, "Talking above", "Louder than this counts as talking (and 8 dB over the clip's own background).", "p-qthr", p.quiet_threshold, -60.0, -20.0, 1.0, "dB") {
            p.quiet_threshold = v;
        }
        if let Some(v) = slider_row(ui, r, y, "Keep around talking", "Kept before and after every bit of talking, so words aren't clipped.", "p-qkeep", p.quiet_keep as f32, 0.0, 2.0, 0.05, "s") {
            p.quiet_keep = v as f64;
        }
        if let Some(v) = slider_row(ui, r, y, "Shortest talking", "Sounds shorter than this (clicks, bumps) aren't talking.", "p-qspeech", p.quiet_min_speech as f32, 0.05, 1.0, 0.05, "s") {
            p.quiet_min_speech = v as f64;
        }
        if let Some(v) = slider_row(ui, r, y, "Shortest quiet", "Quiet stretches shorter than this stay (the very start may be shorter).", "p-qmin", p.quiet_min_quiet as f32, 0.3, 5.0, 0.05, "s") {
            p.quiet_min_quiet = v as f64;
        }
        {
            let s = ui.s();
            let q = QuietSettings { threshold_db: self.draft.quiet_threshold, keep_around: self.draft.quiet_keep, min_speech: self.draft.quiet_min_speech, min_quiet: self.draft.quiet_min_quiet };
            *y += super::quiet::draw_example(ui, Rect::new(r.x + 4 * s, *y, (r.w - 14 * s).min(640 * s), 0), &q) + 8 * s;
        }
        let p = &mut self.draft;
        toggle(ui, r, y, "Add transitions to the cuts", "Every closed flag plays and exports with a transition where it joins; Confirm / Finish makes them real.", "p-smooth", &mut p.smooth_cuts);
        if let Some(v) = slider_row(ui, r, y, "Transition on cuts lasts", "Length of the transitions put on the cuts.", "p-sdur", p.smooth_dur as f32, 0.2, 2.0, 0.05, "s") {
            p.smooth_dur = v as f64;
        }
        heading(ui, r, y, "Effects");
        if let Some(v) = slider_row(ui, r, y, "New transitions last", "Length of a transition clicked or dragged from the Transitions panel.", "p-trdur", p.tr_dur as f32, 0.2, 4.0, 0.1, "s") {
            p.tr_dur = v as f64;
        }
        let s = ui.s();
        let cr = row_rects(ui, r, y, &format!("Favourites ({})", p.fav_fx.len()), "Starred in the Effects and Transitions panels; Quiet times can use the starred transitions.", 120 * s);
        if ui.button(id("p-favclear"), cr, "Clear all") {
            p.fav_fx.clear();
        }
    }
}
