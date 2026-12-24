// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Export window's "Social uploading" half: the platform buttons, the
//! video's details, the checks against the platform's rules, and the way from
//! the button to the finished upload: the link is checked, the video made,
//! the file checked again, then sent.
//!
//! Private unless the user ticks "Details finished": nothing half filled in
//! is ever shown to anyone.

use super::*;
use crate::app::social::{self, link, youtube, Facts, Kind, Level, PLATFORMS};
use crate::platform::secrets::open_browser;
use crate::ui::{theme, Icon};
use link::{Account, Channel, Status};
use std::sync::Mutex;
use youtube::{Details, Visibility, CATEGORIES, LANGUAGES};

const TERMS: &str = "https://www.youtube.com/t/terms";
const PRIVACY: &str = "https://policies.google.com/privacy";
const PERMISSIONS: &str = "https://myaccount.google.com/permissions";

/// Where an upload is.
pub(super) enum Stage {
    /// Asking YouTube whose channel it is; then the video is made.
    Checking(Arc<Mutex<Option<Result<Channel, String>>>>, Box<ExportJob>),
    /// The video is being made (`ExportDialog::running`).
    Making,
    Sending(Arc<youtube::Progress>, PathBuf, Visibility),
    Sent(String, Visibility),
    /// Why, and the finished video when there is one (it can be sent again).
    Failed(String, Option<PathBuf>),
}

pub(super) struct Upload {
    /// Uploading can be used (`social::OPEN`).
    open: bool,
    /// A platform button was pressed: its page shows and the buttons are put away.
    pub chosen: bool,
    account: Arc<Account>,
    pub stage: Option<Stage>,
    /// The one picked, of `social::PLATFORMS`.
    pub platform: usize,
    kind: Kind,
    /// Not opened yet: its settings follow the kind of video when it is.
    fresh: bool,
    /// The user has gone through the details: the visibility counts.
    finished: bool,
    title: TextField,
    description: TextField,
    /// The description made from the chapters, to renew while it is untouched.
    from_chapters: String,
    tags: TextField,
    date: TextField,
    time: TextField,
    recorded: TextField,
    d: Details,
    /// What to put right, after the button was pressed.
    pub told: Vec<String>,
    #[cfg(test)]
    status: Option<Status>,
}

/// The title a video starts with: the episode's, or the file's name.
pub(super) fn first_title(ed: &Editor, path: &Path) -> String {
    let name = match &ed.episode {
        Some(e) if !e.title.trim().is_empty() => e.title.clone(),
        _ => path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    social::title_from(&name)
}

impl Upload {
    pub fn new(ed: &Editor, path: &Path) -> Upload {
        let name = first_title(ed, path);
        let field = |text: &str, max: usize| {
            let mut f = TextField { max, ..Default::default() };
            f.set(text);
            f
        };
        Upload {
            open: social::OPEN,
            chosen: false,
            account: link::youtube(),
            stage: None,
            platform: 0,
            kind: Kind::Video,
            fresh: true,
            finished: false,
            title: field(&name, youtube::MAX_TITLE),
            description: TextField { wrap: true, ..field("", youtube::MAX_DESCRIPTION) },
            from_chapters: String::new(),
            tags: field("", youtube::MAX_TAGS),
            date: field("", 10),
            time: field("18:00", 5),
            recorded: field("", 10),
            d: Details::default(),
            told: Vec::new(),
            #[cfg(test)]
            status: None,
        }
    }

    pub fn suggest_title(&mut self, name: &str) {
        self.title.set(&social::title_from(name));
    }

    fn status(&self) -> Status {
        #[cfg(test)]
        if let Some(s) = &self.status {
            return s.clone();
        }
        self.account.status()
    }

    fn details(&self) -> Details {
        Details {
            title: self.title.text.clone(),
            description: self.description.text.clone(),
            tags: self.tags.text.clone(),
            date: self.date.text.clone(),
            time: self.time.text.clone(),
            recorded: self.recorded.text.clone(),
            ..self.d.clone()
        }
    }

    /// The details as they go now: private until the user says they're finished.
    fn going(&self) -> Details {
        let d = self.details();
        if self.finished {
            d
        } else {
            d.held_private()
        }
    }

    fn problems(&self) -> Vec<String> {
        let mut p = self.going().problems();
        if self.finished && self.d.made_for_kids.is_none() {
            p.push("Say whether the video is made for kids (YouTube has to know by law).".into());
        }
        p
    }

    /// Being checked, made or sent.
    pub fn busy(&self) -> bool {
        matches!(self.stage, Some(Stage::Checking(..) | Stage::Making | Stage::Sending(..)))
    }

    fn send(&mut self, file: PathBuf) {
        let d = self.going();
        if let Some(p) = self.problems().into_iter().next() {
            self.stage = Some(Stage::Failed(format!("The video is ready, but: {p}"), Some(file)));
            return;
        }
        let v = d.visibility;
        self.stage = Some(Stage::Sending(youtube::start(self.account.clone(), file.clone(), d), file, v));
    }
}

/// ", about 3 min left" at `f` (0..1) after `secs`; empty while it is too soon to say.
fn time_left(f: f64, secs: f64) -> String {
    if f < 0.02 || f >= 1.0 || secs < 3.0 {
        return String::new();
    }
    let left = secs / f - secs;
    if left < 60.0 {
        ", under a minute left".into()
    } else if left < 90.0 * 60.0 {
        format!(", about {:.0} min left", left / 60.0)
    } else {
        format!(", about {:.0} h left", left / 3600.0)
    }
}

fn mb(n: u64) -> String {
    format!("{:.0} MB", n as f64 / 1e6)
}

/// The finished file as the platform will see it.
fn facts_of(file: &Path) -> Result<Facts, String> {
    let info = crate::media::probe(file).map_err(|e| format!("The finished video can't be read back: {e}"))?;
    let v = info.video().ok_or("The finished file has no picture.")?;
    let bytes = std::fs::metadata(file).map_err(|e| e.to_string())?.len() as f64;
    Ok(Facts { width: v.width as usize, height: v.height as usize, secs: info.duration, bytes, fps: 0.0, bars: false })
}

impl ExportDialog {
    /// Moves an upload along; called every frame, shown or hidden.
    pub(super) fn step_upload(&mut self) {
        match self.up.stage.take() {
            Some(Stage::Checking(answer, job)) => {
                let a = answer.lock().unwrap_or_else(|e| e.into_inner()).take();
                self.up.stage = Some(match a {
                    None => Stage::Checking(answer, job),
                    Some(Err(e)) => Stage::Failed(e, None),
                    Some(Ok(_)) => {
                        self.running = Batch::start(VecDeque::from([*job]));
                        Stage::Making
                    }
                });
            }
            Some(Stage::Making) => {
                let Some(b) = self.running.as_mut() else {
                    // (Screenshots: shown as if a video were being made.)
                    if cfg!(test) {
                        self.up.stage = Some(Stage::Making);
                    }
                    return;
                };
                let Some(r) = b.poll() else {
                    self.up.stage = Some(Stage::Making);
                    return;
                };
                let (file, cancelled) = (b.path.clone(), b.current.cancel.load(Ordering::Relaxed));
                self.running = None;
                // The file itself against the rules, before a byte is sent.
                let stop = |f: &Facts, kind| social::check(kind, f).into_iter().find(|c| c.0 == Level::Stop).map(|c| c.1);
                match r {
                    Err(_) if cancelled => {}
                    Err(e) => self.up.stage = Some(Stage::Failed(format!("The video couldn't be made: {e}"), None)),
                    Ok(_) => match facts_of(&file).and_then(|f| stop(&f, self.up.kind).map_or(Ok(()), Err)) {
                        // (Not sent, and sending it again wouldn't help; it isn't lost.)
                        Err(why) => self.up.stage = Some(Stage::Failed(format!("{why} Nothing was uploaded; the video is kept on this PC: {}", file_name(&file)), None)),
                        Ok(()) => self.up.send(file),
                    },
                }
            }
            Some(Stage::Sending(p, file, v)) => {
                let r = p.result.lock().unwrap_or_else(|e| e.into_inner()).take();
                self.up.stage = Some(match r {
                    None => Stage::Sending(p, file, v),
                    Some(Ok(id)) => Stage::Sent(id, v),
                    Some(Err(e)) => Stage::Failed(e, Some(file)),
                });
            }
            s => self.up.stage = s,
        }
    }

    /// How far the upload is, for the bar: (0..1, words). None: not busy.
    pub(super) fn upload_progress(&self) -> Option<(f64, String)> {
        match self.up.stage.as_ref()? {
            Stage::Checking(..) => Some((0.0, "Checking the link to YouTube...".into())),
            Stage::Making => {
                let f = self.running.as_ref().map_or(0.0, |b| b.fraction());
                let left = self.running.as_ref().map_or(String::new(), |b| time_left(f, b.started.elapsed().as_secs_f64()));
                Some((f, format!("Step 1 of 2: making the video, {:.0}%{left}", f * 100.0)))
            }
            Stage::Sending(p, ..) => {
                let f = p.fraction() as f64;
                let note = p.note.lock().unwrap_or_else(|e| e.into_inner()).clone();
                let what = if note.is_empty() { format!("Step 2 of 2: uploading, {:.0}% ({} of {}){}", f * 100.0, mb(p.sent.load(Ordering::Relaxed)), mb(p.total.load(Ordering::Relaxed)), time_left(f, p.secs())) } else { note };
                Some((f, what))
            }
            _ => None,
        }
    }

    /// "Details finished" stands at the left of the buttons (width; 0: not there).
    pub(super) fn finished_w(&self, ui: &Ui) -> i32 {
        if !self.direct() || self.exporting_alone() || matches!(self.up.stage, Some(Stage::Sent(..) | Stage::Sending(..))) {
            0
        } else {
            ui.measure("Details finished") + 28 * ui.s()
        }
    }

    /// YouTube's page uploads straight away (when uploading is switched on).
    pub(super) fn direct(&self) -> bool {
        self.up.open && self.up.platform == 0
    }

    /// An export that has nothing to do with an upload is running.
    fn exporting_alone(&self) -> bool {
        self.is_running() && !self.up.busy()
    }

    pub(super) fn cancel_upload(&mut self) {
        match &self.up.stage {
            Some(Stage::Checking(..)) => self.up.stage = None,
            Some(Stage::Sending(p, ..)) => p.cancel.store(true, Ordering::Relaxed),
            _ => {
                if let Some(b) = &self.running {
                    b.cancel();
                }
            }
        }
    }

    /// The planned video, as YouTube will see it.
    fn facts(&self, ed: &Editor) -> Facts {
        let (w, h) = self.out_size(ed);
        let (a, b) = self.range(ed);
        let secs = (ed.to_play(b) - ed.to_play(a)).max(0.0);
        let rate = self.job(ed, (a, b.max(a + 0.001)), w, h).map_or(0.0, |j| j.settings.video_bitrate as f64 + j.settings.audio_bitrate as f64 * j.sound_count() as f64);
        Facts { width: w, height: h, secs, bytes: rate * secs / 8.0, fps: ed.fps, bars: self.other_shape(ed) && !self.fill && !self.exporting_shot() }
    }

    /// The settings that suit the kind of video.
    fn set_kind(&mut self, ed: &Editor, kind: Kind) {
        self.up.kind = kind;
        self.wav = false;
        self.path.set_extension("mp4");
        self.quality = Quality::High;
        self.loudness = Some(-14.0);
        match kind {
            // (A Social marked on the timeline is what a Short is made from.)
            Kind::Short => match ed.shots.first().filter(|_| self.media == MediaSel::Whole) {
                Some(sh) => self.select_shot(ed, sh.id),
                None => (self.size, self.fill, self.codec) = (5, true, self.preset_codec(5)),
            },
            Kind::Video => {
                if self.exporting_shot() {
                    self.media = MediaSel::Whole;
                }
                (self.size, self.fill, self.codec) = (1, false, self.preset_codec(1));
            }
        }
    }

    /// The Social half was opened: settings from before are kept if they suit it.
    pub(super) fn open_social(&mut self, ed: &Editor) {
        self.tab = Tab::Social;
        if !self.up.open {
            return;
        }
        self.up.account.look();
        if !std::mem::take(&mut self.up.fresh) {
            return;
        }
        let (w, h) = self.out_size(ed);
        if h >= w || self.exporting_shot() {
            self.up.kind = Kind::Short;
            self.loudness = Some(-14.0);
        } else {
            self.set_kind(ed, Kind::Video);
        }
        self.wav = false;
    }

    /// The button: says what is missing, or gives the go to start it all.
    pub(super) fn press_upload(&mut self, ed: &Editor) -> Option<Go> {
        self.up.told.clear();
        if !self.up.open {
            return None;
        }
        if self.running.is_some() {
            self.up.told.push("Wait for the export that is running.".into());
            return None;
        }
        match self.up.status() {
            Status::Linked(_) => {}
            Status::NotAvailable => self.up.told.push("This copy of Tiephoid can't link to YouTube (see above).".into()),
            _ => self.up.told.push("Link your YouTube channel first, with the button above.".into()),
        }
        self.wav = false;
        self.up.told.extend(self.up.problems());
        self.up.told.extend(social::check(self.up.kind, &self.facts(ed)).into_iter().filter(|c| c.0 == Level::Stop).map(|c| c.1));
        if self.up.told.is_empty() {
            self.ask_first(ed, Go::Upload)
        } else {
            None
        }
    }

    pub(super) fn start_upload(&mut self, ed: &Editor) {
        if !self.up.open {
            return;
        }
        self.wav = false;
        self.path.set_extension("mp4");
        self.path = free_variant(&self.path, &[]);
        let (ow, oh) = self.out_size(ed);
        let job = match self.job(ed, self.range(ed), ow, oh) {
            Ok(j) => Box::new(j),
            Err(e) => return self.up.told.push(e),
        };
        if cfg!(test) {
            return; // (nothing goes online from a test)
        }
        if let Some(p) = &self.preview {
            p.pause();
        }
        let answer = Arc::new(Mutex::new(None));
        let (a, account) = (answer.clone(), self.up.account.clone());
        std::thread::spawn(move || {
            let r = account.verify(&crate::platform::https::send);
            *a.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        });
        self.up.stage = Some(Stage::Checking(answer, job));
    }

    /// Below the video, filling `area`: a button per platform, one under the
    /// other (the program's own button face; the platform's colour on its icon
    /// badge); a whole chain on it when it is linked, a broken one when it isn't.
    pub(super) fn platforms(&mut self, ui: &mut Ui, ed: &Editor, area: Rect) {
        const ICONS: [Icon; 4] = [Icon::Play, Icon::Note, Icon::Camera, Icon::LetterF];
        let s = ui.s();
        let open = self.up.open;
        if open {
            self.up.account.look();
        }
        let status = self.up.status();
        let (n, gap) = (ICONS.len() as i32, 8 * s);
        let h = ((area.h - gap * (n - 1)) / n).clamp(26 * s, 72 * s);
        for (i, (name, works)) in social::PLATFORMS.iter().enumerate() {
            // (Room for the edge around it.)
            let r = Rect::new(area.x, area.y + i as i32 * (h + gap), area.w, h).shrink(2 * s);
            let b = ui.behave(id_n("exp-plat", i), r);
            let on = self.tab == Tab::Social && self.up.chosen && self.up.platform == i;
            // (The picked one is the solid green of a picked choice.)
            let ink = ui.choice_face(r, 8 * s, on, &b);
            // The platform's colour on a rounded badge holding its icon; the
            // name beside it, the chain on the right.
            let k = (r.h * 3 / 5).clamp(20 * s, 32 * s);
            let badge = Rect::new(r.x + 10 * s, r.cy() - k / 2 - 3 * s, k + 6 * s, k + 6 * s);
            ui.c.fill_round_rect(badge, 7 * s, theme::PLATFORM_COLORS[i]);
            let ir = badge.shrink(3 * s + k / 6);
            ui.icon(ir, ICONS[i], theme::PLATFORM_INK);
            let ir = Rect::new(badge.x + 2 * s, ir.y, badge.w - 4 * s, ir.h);
            let big = if r.h >= 30 * s { 2 * s } else { s };
            ui.c.text(ir.right() + 12 * s, r.cy() - crate::gfx::font::line_height(big) / 2 + big / 2, name, big, ink);
            let cr = Rect::new(r.right() - 14 * s - k, r.cy() - k / 2, k, k);
            // (Straight uploading: whether it is linked. Otherwise its page opens.)
            if !(open && i == 0) {
                ui.icon(cr.shrink(k / 6), Icon::ChevronRight, ink);
                ui.tip(r, &format!("{name}: the video and its words, ready to post"));
                if b.clicked {
                    (self.up.platform, self.up.chosen) = (i, true);
                    self.open_social(ed);
                }
                continue;
            }
            let linked = *works && matches!(status, Status::Linked(_));
            // (Fainter where uploading isn't built yet.)
            ui.icon(cr, if linked { Icon::Chain } else { Icon::ChainBroken }, if *works { ink } else { with_alpha(ink, 120) });
            let tip = match &status {
                _ if !works => "Not linked: uploading here isn't built yet".to_string(),
                Status::Linked(c) => format!("Linked: {}", c.name),
                Status::SigningIn | Status::Working => "Linking...".into(),
                _ => "Not linked: click, then \"Link my YouTube account\"".into(),
            };
            ui.tip(r, &tip);
            if b.clicked {
                (self.up.platform, self.up.chosen) = (i, true);
                self.open_social(ed);
            }
        }
    }

    /// The platforms put away beside (or above, `side` false) a platform's
    /// page: a small button each, and one to bring the big ones back.
    pub(super) fn strip(&mut self, ui: &mut Ui, ed: &Editor, area: Rect, side: bool) {
        const ICONS: [Icon; 4] = [Icon::Play, Icon::Note, Icon::Camera, Icon::LetterF];
        let (th, s) = (ui.th, ui.s());
        let k = if side { area.w.min(48 * s) } else { area.h.min(40 * s) };
        let gap = 8 * s;
        let at = |n: i32| if side { Rect::new(area.x + (area.w - k) / 2, area.y + n * (k + gap), k, k) } else { Rect::new(area.x + n * (k + gap), area.y, k, k) };
        let back = at(0);
        if ui.button(id("exp-plat-all"), back.shrink_xy(0, k / 5), "All") {
            self.up.chosen = false;
        }
        ui.tip(back, "Show the big platform buttons again");
        for (i, (name, _)) in PLATFORMS.iter().enumerate() {
            let r = at(i as i32 + 1).shrink(2 * s);
            let b = ui.behave(id_n("exp-plat-s", i), r);
            let on = self.up.platform == i;
            let e = if on { 2 * s } else { s };
            ui.c.fill_round_rect(Rect::new(r.x - e, r.y - e, r.w + 2 * e, r.h + 2 * e), 8 * s, if on { th.accent } else { th.border });
            let col = theme::PLATFORM_COLORS[i];
            ui.c.fill_round_rect(r, 7 * s, if b.hovered { crate::gfx::mix(col, theme::PLATFORM_INK, 40) } else { col });
            ui.icon(r.shrink(r.w / 4), ICONS[i], theme::PLATFORM_INK);
            let ticked = self.hand.posts[i].on;
            ui.tip(r, &format!("{name}{}", if ticked { ": ticked to post" } else { "" }));
            if ticked {
                // (A dot: it is in the post.)
                let d = 7 * s;
                ui.c.fill_round_rect(Rect::new(r.right() - d - 3 * s, r.y + 3 * s, d, d), d / 2, th.ok_text);
            }
            if b.clicked && !on {
                self.up.platform = i;
                self.up.told.clear();
                self.open_social(ed);
            }
        }
    }

    /// Whose channel it goes to: link it, or unlink it.
    fn account_box(&mut self, ui: &mut Ui, x: i32, y: i32, w: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let status = self.up.status();
        let (text, col, button) = match &status {
            Status::NotAvailable => ("Linking isn't available in this copy of Tiephoid.".to_string(), th.caution_text, "Link my YouTube account"),
            Status::NotLinked => ("Google's sign-in page opens in your browser. Pick your own account there; Tiephoid never sees your password.".into(), th.text_dim, "Link my YouTube account"),
            Status::SigningIn => ("Sign in on the page that opened in your browser, then come back here.".into(), th.text, "Stop waiting"),
            Status::Working => ("One moment...".into(), th.text_dim, ""),
            Status::Linked(c) => (format!("Uploads go to: {}", c.name), th.ok_text, "Unlink"),
        };
        let bw = if button.is_empty() { 0 } else { ui.measure(button) + 24 * s };
        let r = Rect::new(x, y, bw.min(w), rh);
        // The words beside the button, or below it where there is little room.
        let beside = w - bw - 10 * s >= 150 * s;
        let tr = if beside { Rect::new(x + bw + 10 * s, y + 4 * s, w - bw - 10 * s, 6 * rh) } else { Rect::new(x, y + rh + 4 * s, w, 6 * rh) };
        if status == Status::NotAvailable {
            ui.c.fill_round_rect(r, ui.radius(), with_alpha(th.button, 90));
            ui.text_center(r, button, th.text_faint);
        } else if !button.is_empty() && ui.button(id("exp-link"), r, button) {
            match status {
                Status::NotLinked => self.up.account.link(),
                Status::SigningIn => self.up.account.cancel_link(),
                _ if self.up.busy() => {}
                _ => self.up.account.unlink(),
            }
        }
        if matches!(status, Status::Linked(_)) {
            ui.tip(r, "Remove the key from this PC and end the permission at Google (not during an upload)");
        }
        let mut y = (tr.y + ui.text_wrap(tr, &text, col)).max(r.bottom()) + 6 * s;
        if let Some(n) = self.up.account.note() {
            y += ui.text_wrap(Rect::new(x, y, w, 6 * rh), &n, th.caution_text) + 4 * s;
        }
        y + 4 * s
    }

    /// The Social half's fields from `y`; returns the y below them.
    pub(super) fn social_form(&mut self, ui: &mut Ui, ed: &Editor, x: i32, mut y: i32, w: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let step = rh + 6 * s;
        if !self.up.chosen {
            y += 6 * s;
            ui.c.text(x, y, "Where does it go?", 2 * s, th.text);
            y += font::line_height(2 * s) + 8 * s;
            let more = "Pick a platform with the buttons below the video. Each has its own page: the shape, the title, the description from your own text (Preferences > Socials) and the tags. Then one button makes the video for every platform you ticked, with a post document (PDF) holding links to each upload page and everything to paste. Posting is by hand: the platforms restrict posting from other programs.";
            return y + ui.text_wrap(Rect::new(x, y, w, 8 * rh), more, th.text) + 6 * s;
        }
        if !self.direct() {
            let y = self.handover_form(ui, ed, x, y, w);
            let mut y = y;
            for t in &self.up.told {
                y += ui.text_wrap(Rect::new(x, y, w, 4 * rh), t, th.warn_text) + 4 * s;
            }
            return y;
        }
        if self.upload_progress().is_some() {
            let more = match &self.up.stage {
                Some(Stage::Sending(_, _, v)) => format!("\"{}\" is going up as {}. You can hide this window and go on editing. Changes to the details are made in YouTube Studio once it is there.", self.up.title.text.trim(), v.label()),
                _ => "You can go on filling in the details until the upload starts.".into(),
            };
            y += ui.text_wrap(Rect::new(x, y, w, 3 * rh), &more, th.text_dim) + 8 * s;
            if matches!(self.up.stage, Some(Stage::Sending(..))) {
                return y;
            }
        }
        match &self.up.stage {
            _ if self.up.platform != 0 => {}
            Some(Stage::Sent(_, v)) => {
                y += ui.text_wrap(Rect::new(x, y, w, 3 * rh), &format!("Uploaded as {}.", v.label()), th.ok_text) + 4 * s;
                let more = "YouTube is still preparing it: the best quality can take a while to show. A thumbnail, playlists and later changes are made in YouTube Studio.";
                return y + ui.text_wrap(Rect::new(x, y, w, 6 * rh), more, th.text) + 6 * s;
            }
            Some(Stage::Failed(why, file)) => {
                y += ui.text_wrap(Rect::new(x, y, w, 8 * rh), why, th.warn_text) + 4 * s;
                if let Some(f) = file {
                    y += ui.text_wrap(Rect::new(x, y, w, 4 * rh), &format!("The finished video is kept: {}", file_name(f)), th.text_dim) + 4 * s;
                }
                y += 4 * s;
            }
            _ => {}
        }
        if !social::PLATFORMS[self.up.platform].1 {
            let name = social::PLATFORMS[self.up.platform].0;
            let more = format!("Uploading to {name} isn't built yet; YouTube comes first. Until then: make the file in Exporting (there are presets for vertical and portrait videos) and post it on {name} yourself.");
            return y + ui.text_wrap(Rect::new(x, y, w, 8 * rh), &more, th.text) + 6 * s;
        }
        y = self.account_box(ui, x, y, w);
        for t in &self.up.told {
            y += ui.text_wrap(Rect::new(x, y, w, 4 * rh), t, th.warn_text) + 4 * s;
        }

        let form = FormCol::new(ui, x, w, &["Kind", "Range", "Title", "Description", "Visibility", "Kids"]);
        // (While the file is made or sent, what it is made of stays as it is.)
        if !self.up.busy() {
            let r = form.label(ui, y, rh, "Kind");
            if let Some(left) = form::pair(ui, id("exp-kind"), r, "Video", "Short", self.up.kind == Kind::Video) {
                self.set_kind(ed, if left { Kind::Video } else { Kind::Short });
            }
            ui.tip(r, "Video: 1080p. Short: vertical 1080 x 1920, up to 3 minutes. Exporting has every other setting.");
            y += step;
            self.range_row(ui, ed, &form, y, rh);
            y += step;
            // How it fits YouTube's rules.
            let cx = form.x + form.label_w + form.gap;
            for (level, text) in social::check(self.up.kind, &self.facts(ed)) {
                let (icon, col) = match level {
                    Level::Good => (Some(Icon::Check), th.ok_text),
                    Level::Note => (None, th.caution_text),
                    Level::Stop => (Some(Icon::Close), th.warn_text),
                };
                let m = Rect::new(cx, y + 2 * s, 12 * s, 12 * s);
                match icon {
                    Some(i) => ui.icon(m, i, col),
                    None => ui.text_center(m, "!", col),
                }
                let tr = Rect::new(cx + 18 * s, y, x + w - cx - 18 * s, 5 * rh);
                y += ui.text_wrap(tr, &text, if level == Level::Good { th.text_dim } else { col }) + 2 * s;
            }
            y += 6 * s;
        }

        // First what every video needs.
        let r = form.label(ui, y, rh, "Title");
        field_edge(ui, r);
        self.up.title.ui(ui, r, "What people see first");
        ui.tip(r, "Up to 100 characters");
        y += step;
        let r = form.label(ui, y, rh, "Description");
        let r = Rect::new(r.x, r.y, r.w, 92 * s);
        // The chapters on the timeline, as long as nobody typed here.
        if !self.up.description.focused && self.up.description.text == self.up.from_chapters {
            let (a, b) = self.range(ed);
            let c = crate::app::chapters::youtube_chapters(&ed.played_markers(), (ed.to_play(a), ed.to_play(b))).unwrap_or_default();
            if c != self.up.from_chapters {
                self.up.description.set(&c);
                self.up.from_chapters = c;
            }
        }
        field_edge(ui, r);
        self.up.description.area(ui, r, "What the video is about, links, credits");
        ui.tip(r, "Up to 5000 characters. Chapters on the timeline are filled in for you.");
        y += r.h + 2 * s;
        let counts = format!("Title {} of {}, description {} of {}", self.up.title.text.trim().chars().count(), youtube::MAX_TITLE, self.up.description.text.len(), youtube::MAX_DESCRIPTION);
        ui.text_left(Rect::new(r.x, y, r.w, 16 * s), &counts, th.text_faint);
        y += 22 * s;
        let r = form.label(ui, y, rh, "Visibility");
        let labels = Visibility::ALL.map(|v| v.label());
        let tips = ["Only you (and people you invite on YouTube)", "Anyone with the link", "Everyone, in search and on your channel", "Private until the time you give, then public"];
        let sw = form::select_w(ui, "Scheduled", r.w);
        if let Some(i) = form::select_tips(ui, id("exp-vis"), Rect::new(r.x, r.y, sw, rh), &labels, &tips, self.up.d.visibility as usize, &[]) {
            self.up.d.visibility = Visibility::ALL[i];
        }
        if self.up.d.visibility == Visibility::Scheduled {
            let dr = Rect::new(r.x + sw + 8 * s, r.y, (90 * s).min(r.right() - r.x - sw - 8 * s), rh);
            field_edge(ui, dr);
            self.up.date.ui(ui, dr, "2026-12-31");
            ui.tip(dr, "The day, as year-month-day");
            let tr = Rect::new(dr.right() + 6 * s, r.y, (52 * s).min(r.right() - dr.right() - 6 * s), rh);
            field_edge(ui, tr);
            self.up.time.ui(ui, tr, "18:00");
            ui.tip(tr, "The time on this PC's clock");
        }
        y += step;
        if !self.up.finished && self.up.d.visibility != Visibility::Private {
            y += ui.text_wrap(Rect::new(r.x, y - 2 * s, r.w, 3 * rh), "It goes up as Private until \"Details finished\" below is ticked.", th.caution_text) + 6 * s;
        }
        let r = form.label(ui, y, rh, "Kids");
        let (a, b) = ("Made for kids", "Not made for kids");
        let aw = ui.measure(a) + 28 * s;
        if ui.radio(id("exp-kids-yes"), Rect::new(r.x, y, aw.min(r.w), rh), a, self.up.d.made_for_kids == Some(true)) {
            self.up.d.made_for_kids = Some(true);
        }
        let bw = ui.measure(b) + 28 * s;
        // (Below it when both don't fit side by side.)
        let br = if aw + 8 * s + bw <= r.w { Rect::new(r.x + aw + 8 * s, y, bw, rh) } else { Rect::new(r.x, y + rh, bw.min(r.w), rh) };
        if ui.radio(id("exp-kids-no"), br, b, self.up.d.made_for_kids == Some(false)) {
            self.up.d.made_for_kids = Some(false);
        }
        ui.tip(r, "Whether children are who the video is for. YouTube needs your answer by law; Tiephoid doesn't answer it for you.");
        y = br.bottom() + 12 * s;

        self.more_fields(ui, x, y, w)
    }

    /// What may stay empty, below what every video needs, group after group.
    fn more_fields(&mut self, ui: &mut Ui, x: i32, mut y: i32, w: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let step = rh + 6 * s;
        let head = |ui: &mut Ui, y: i32, text: &str| {
            let tw = ui.measure(text);
            ui.text_left(Rect::new(x, y, w, 18 * s), text, th.text_dim);
            ui.c.hline(x + tw + 10 * s, x + w, y + 9 * s, s, th.border);
            y + 26 * s
        };
        let form = FormCol::new(ui, x, w, &["Tags", "Category", "Language", "Spoken", "Recorded", "Licence"]);
        let up = &mut self.up;
        y = head(ui, y, "Finding it (optional)");
        let r = form.label(ui, y, rh, "Tags");
        field_edge(ui, r);
        up.tags.ui(ui, r, "dogs, beach, road trip");
        ui.tip(r, "Words people search for, a comma between them (500 characters in all)");
        y += step;
        let r = form.label(ui, y, rh, "Category");
        let names = CATEGORIES.map(|c| c.1);
        let cur = CATEGORIES.iter().position(|c| c.0 == up.d.category).unwrap_or(0);
        let sw = form::select_w(ui, names[cur], r.w);
        if let Some(i) = form::select(ui, id("exp-cat"), Rect::new(r.x, r.y, sw, rh), &names, cur) {
            up.d.category = CATEGORIES[i].0;
        }
        y += step;
        let names = LANGUAGES.map(|c| c.1);
        for (label, wid, tip, v) in [("Language", "exp-lang", "The language of the title and description", &mut up.d.language), ("Spoken", "exp-lang2", "The language spoken in the video", &mut up.d.audio_language)] {
            let r = form.label(ui, y, rh, label);
            let cur = LANGUAGES.iter().position(|c| c.0 == *v).unwrap_or(0);
            let sr = Rect::new(r.x, r.y, form::select_w(ui, names[cur], r.w), rh);
            if let Some(i) = form::select(ui, id(wid), sr, &names, cur) {
                *v = LANGUAGES[i].0;
            }
            ui.tip(sr, tip);
            y += step;
        }
        y = head(ui, y + 8 * s, "What's in it");
        for (wid, label, tip, v) in [
            ("exp-synth", "Realistic altered or AI-made content", "YouTube asks for this when something looks real but isn't: a person made to say or do something, a changed event or place, a realistic scene that never happened", &mut up.d.synthetic),
            ("exp-paid", "Paid promotion", "Someone paid for, or gave something for, what is shown (sponsorship, product placement)", &mut up.d.paid_promotion),
        ] {
            let r = Rect::new(x, y, w, rh);
            ui.checkbox(id(wid), r, label, v);
            ui.tip(r, tip);
            y += step;
        }
        let r = form.label(ui, y, rh, "Recorded");
        let r = Rect::new(r.x, r.y, r.w.min(110 * s), rh);
        field_edge(ui, r);
        up.recorded.ui(ui, r, "2026-12-31");
        ui.tip(r, "The day it was filmed, as year-month-day (may stay empty)");
        y += step;
        y = head(ui, y + 8 * s, "Options");
        let r = form.label(ui, y, rh, "Licence");
        if let Some(left) = form::pair(ui, id("exp-lic"), r, "Standard", "Creative Commons", !up.d.creative_commons) {
            up.d.creative_commons = !left;
        }
        ui.tip(r, "Creative Commons lets others reuse the video if they name you; Standard doesn't");
        y += step;
        for (wid, label, tip, v) in [
            ("exp-embed", "May be shown on other websites", "Others can embed the video in their pages", &mut up.d.embeddable),
            ("exp-likes", "Show how many people like it", "The number of likes is shown to everyone", &mut up.d.show_likes),
            ("exp-notify", "Tell subscribers", "Your subscribers hear about it when it becomes public (never for Private or Unlisted)", &mut up.d.notify),
        ] {
            let r = Rect::new(x, y, w, rh);
            ui.checkbox(id(wid), r, label, v);
            ui.tip(r, tip);
            y += step;
        }
        // What YouTube asks every uploading program to show.
        y += 6 * s;
        y += ui.text_wrap(Rect::new(x, y, w, 4 * rh), "By uploading you agree to YouTube's Terms of Service and confirm the video is yours to share. Tiephoid sends the video and these details to YouTube, and nothing else.", th.text_faint) + 4 * s;
        let mut bx = x;
        for (wid, label, url) in [("exp-terms", "YouTube terms", TERMS), ("exp-privacy", "Google privacy", PRIVACY), ("exp-perms", "Permissions", PERMISSIONS)] {
            let bw = ui.measure(label) + 20 * s;
            if bx > x && bx + bw > x + w {
                bx = x;
                y += rh + 4 * s;
            }
            let r = Rect::new(bx, y, bw, rh);
            if ui.button(id(wid), r, label) {
                if let Err(e) = open_browser(url) {
                    self.up.told = vec![e];
                }
            }
            ui.tip(r, &format!("Opens {url} in your browser"));
            bx += bw + 6 * s;
        }
        y + step
    }

    /// The Social half's buttons.
    pub(super) fn social_footer(&mut self, ui: &mut Ui, ed: &Editor, footer: Rect, x_closed: bool) -> (ExportUi, Option<Go>) {
        let s = ui.s();
        let rh = 24 * s;
        let mut result = ExportUi::None;
        let mut go = None;
        // Right to left; each as wide as its words.
        let mut right = footer.right();
        let mut place = |ui: &Ui, label: &str| {
            let w = (ui.measure(label) + 24 * s).max(84 * s);
            right -= w + 8 * s;
            Rect::new(right + 8 * s, footer.bottom() - rh, w, rh)
        };
        // An export of its own goes on: this half can only be put away, not closed.
        if self.exporting_alone() {
            let r = place(ui, "Cancel");
            if ui.button(id("exp-cancel"), r, "Cancel") {
                self.cancel_upload();
            }
            ui.tip(r, "Stop making it (unfinished files are deleted)");
            let r = place(ui, "Hide");
            if ui.button(id("exp-hide"), r, "Hide") || x_closed {
                result = ExportUi::Hide;
            }
            ui.tip(r, "Go on editing; the status bar shows how far it is");
            return (result, go);
        }
        if !self.up.chosen || self.done.is_some() && self.hand.made.is_none() {
            let r = place(ui, "Close");
            if ui.button(id("exp-close"), r, "Close") {
                result = ExportUi::Close;
            }
            return (result, go);
        }
        if !self.direct() {
            return (self.handover_footer(ui, ed, footer), go);
        }
        if self.up.platform != 0 && !self.up.busy() {
            let r = place(ui, "Close");
            if ui.button(id("exp-close"), r, "Close") {
                result = ExportUi::Close;
            }
            return (result, go);
        }
        if self.up.busy() {
            let r = place(ui, "Cancel");
            if ui.button(id("exp-cancel"), r, "Cancel") {
                self.cancel_upload();
            }
            ui.tip(r, "Stop: nothing appears on YouTube");
            let r = place(ui, "Hide");
            if ui.button(id("exp-hide"), r, "Hide") || x_closed {
                result = ExportUi::Hide;
            }
            ui.tip(r, "Go on editing; the status bar shows how far it is");
        } else if let Some(Stage::Sent(v, _)) = &self.up.stage {
            let url = youtube::studio_url(v);
            let r = place(ui, "Close");
            if ui.accent_button(id("exp-close"), r, "Close") {
                result = ExportUi::Close;
            }
            let r = place(ui, "Open in YouTube Studio");
            if ui.button(id("exp-studio"), r, "Open in YouTube Studio") {
                if let Some(Err(e)) = url.map(|u| open_browser(&u)) {
                    self.up.told = vec![e];
                }
            }
        } else {
            let kept = match &self.up.stage {
                Some(Stage::Failed(_, Some(f))) => Some(f.clone()),
                _ => None,
            };
            let label = if kept.is_some() { "Send it again".to_string() } else { format!("Upload as {}", self.up.going().visibility.label()) };
            let r = place(ui, &label);
            if ui.accent_button(id("exp-upload"), r, &label) {
                match kept {
                    Some(f) if f.is_file() => {
                        self.up.told.clear();
                        // (Unlinked, or the link ended, since: the finished video waits.)
                        if matches!(self.up.status(), Status::Linked(_)) {
                            self.up.send(f);
                        } else {
                            self.up.told.push("Link your YouTube channel again first, with the button above. The finished video is kept.".into());
                        }
                    }
                    _ => {
                        self.up.stage = None;
                        go = self.press_upload(ed);
                    }
                }
            }
            ui.tip(r, "Makes the video, then uploads it straight away (the file is kept in the export folder too)");
            let failed = self.up.stage.is_some();
            let label = if failed { "Start over" } else { "Cancel" };
            let r = place(ui, label);
            if ui.button(id("exp-cancel0"), r, label) {
                if failed {
                    self.up.stage = None;
                } else {
                    result = ExportUi::Close;
                }
            }
        }
        let w = self.finished_w(ui);
        if w > 0 {
            let label = "Details finished";
            let r = Rect::new(footer.x, footer.bottom() - rh, w.min(right - footer.x), rh);
            ui.checkbox(id("exp-finished"), r, label, &mut self.up.finished);
            ui.tip(r, "Tick it when everything is filled in: the visibility you chose then counts. Until then the video goes up as Private, so nobody sees it half done.");
        }
        (result, go)
    }
}

#[cfg(test)]
impl ExportDialog {
    /// Screenshots and the usability check: the Social half in one of its states.
    pub fn shot_social(&mut self, ed: &Editor, what: &str) {
        // Straight uploading for the states of YouTube's own page; "pick" and
        // "post..." are posting by hand.
        self.up.open = !(what == "pick" || what.starts_with("post"));
        self.up.chosen = what != "pick";
        self.hand.defaults = social::posts::example();
        self.hand.sync_shorts(ed);
        if let Some(x) = self.hand.shorts.first_mut() {
            x.on = true;
        }
        self.open_social(ed);
        let me = Channel { id: "UC1".into(), name: "Weekend Trips".into() };
        self.up.status = Some(match what {
            "none" => Status::NotAvailable,
            "unlinked" => Status::NotLinked,
            "signing" => Status::SigningIn,
            _ => Status::Linked(me),
        });
        match what {
            "short" => self.set_kind(ed, Kind::Short),
            "later" | "post-tiktok" => self.up.platform = 1,
            "post-ready" => {
                self.hand.seen(0);
                self.hand.seen(1);
                self.hand.posts[0].title.set("Beach trip");
                let v = |path: &str, item, mask, size| handover::MadeVideo { path: path.into(), item, mask, size, secs: 62.0 };
                self.hand.made = Some(handover::Made {
                    videos: vec![v("Beach trip.mp4", handover::Item::Main, 1, (1920, 1080)), v("Beach trip Vertical.mp4", handover::Item::Main, 2, (1080, 1920)), v("Beach trip Dunk.mp4", handover::Item::Short(1), 3, (1080, 1920))],
                    post_file: std::env::temp_dir().join("Beach trip - post.txt"),
                    pdf_file: std::env::temp_dir().join("Beach trip - post.pdf"),
                    names: vec![(1, "Dunk".into())],
                    fps: 30.0,
                    made_on: "2026-12-23 21:00".into(),
                    chapters: String::new(),
                    chapters_note: String::new(),
                    written: Some(Ok(())),
                    written_at: "21:00".into(),
                });
                self.done = Some(Ok("2 of 2 exported.".into()));
            }
            "scheduled" => self.up.d.visibility = Visibility::Scheduled,
            // (Scrolled down to the last fields.)
            "bottom" | "post-bottom" => (self.scroll[0], self.up.finished) = ((20_000, 40_000), true),
            "post-mid" => self.scroll[0] = (420, 40_000),
            "post-warn" => {
                self.hand.seen(0);
                self.hand.seen(1);
                self.start_handover(ed);
                if self.warn.is_none() {
                    self.warn = Some(handover::Warn { stop: Vec::new(), look: vec!["TikTok: Bonk: shorter than 3 seconds.".into()], then: None });
                }
            }
            "sending" => {
                let p = youtube::Progress::default();
                p.sent.store(98_000_000, Ordering::Relaxed);
                p.total.store(240_000_000, Ordering::Relaxed);
                self.up.stage = Some(Stage::Sending(Arc::new(p), "Beach trip.mp4".into(), Visibility::Private));
            }
            "making" => self.up.stage = Some(Stage::Making),
            "sent" => self.up.stage = Some(Stage::Sent("abcDEF_-123".into(), Visibility::Private)),
            "failed" => self.up.stage = Some(Stage::Failed("The upload didn't get through. Check the connection and try again.".into(), Some("Beach trip.mp4".into()))),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(secs: f64) -> (Editor, ExportDialog) {
        let mut ed = Editor::default();
        (ed.width, ed.height) = (1920, 1080);
        let m = crate::app::editor::tests_support::add(&mut ed, 1, secs);
        ed.insert_media(m, 0.0, None);
        let d = ExportDialog::new(&ed, &Default::default());
        (ed, d)
    }

    #[test]
    fn nothing_starts_until_everything_is_right() {
        let (ed, mut d) = dialog(30.0);
        d.shot_social(&ed, "unlinked");
        assert!(d.press_upload(&ed).is_none() && d.up.told[0].contains("Link your YouTube channel"));
        d.shot_social(&ed, "linked");
        d.up.title.set("");
        assert!(d.press_upload(&ed).is_none() && d.up.told[0].contains("title"));
        d.up.title.set("A day out");
        assert_eq!(d.press_upload(&ed), Some(Go::Upload), "{:?}", d.up.told);
        // Finished details have to say whether it is for kids.
        d.up.finished = true;
        assert!(d.press_upload(&ed).is_none() && d.up.told[0].contains("kids"));
    }

    /// Work in progress: nothing of it can be started, and looking at it
    /// leaves the export's settings as they were.
    #[test]
    fn switched_off_it_does_nothing() {
        let (ed, mut d) = dialog(30.0);
        // (Tests are built as the program is given out.)
        assert!(!social::OPEN && !link::available() && !d.up.open);
        let before = (d.size, d.fill, d.loudness, d.wav, d.path.clone());
        d.shot_social(&ed, "pick");
        assert!(d.tab == Tab::Social);
        assert_eq!(before, (d.size, d.fill, d.loudness, d.wav, d.path.clone()));
        assert!(d.press_upload(&ed).is_none());
        d.start_upload(&ed);
        assert!(!d.is_running() && d.up.stage.is_none() && d.up.told.is_empty());
    }

    #[test]
    fn time_left_in_words() {
        assert_eq!(time_left(0.01, 60.0), "");
        assert_eq!(time_left(0.5, 2.0), "");
        assert_eq!(time_left(0.5, 30.0), ", under a minute left");
        assert_eq!(time_left(0.25, 60.0), ", about 3 min left");
        assert_eq!(time_left(0.1, 3600.0), ", about 9 h left");
        assert_eq!(time_left(1.0, 60.0), "");
    }

    #[test]
    fn private_until_the_details_are_finished() {
        let (_, mut d) = dialog(30.0);
        d.up.d.visibility = Visibility::Public;
        assert_eq!(d.up.going().visibility, Visibility::Private);
        d.up.finished = true;
        assert_eq!(d.up.going().visibility, Visibility::Public);
    }

    #[test]
    fn a_short_gets_its_shape_and_a_long_one_is_stopped() {
        let (ed, mut d) = dialog(200.0);
        d.shot_social(&ed, "short");
        assert_eq!(d.out_size(&ed), (1080, 1920));
        assert!(d.fill && !d.wav);
        assert!(d.press_upload(&ed).is_none() && d.up.told.iter().any(|t| t.contains("up to 3:00")), "{:?}", d.up.told);
        d.set_kind(&ed, Kind::Video);
        assert_eq!(d.out_size(&ed), (1920, 1080));
        assert_eq!(d.press_upload(&ed), Some(Go::Upload));
    }

    /// From the checked link to the finished file and on to sending (which
    /// can't go anywhere from a test): the file is made, checked, and kept.
    #[test]
    fn the_video_is_made_checked_and_kept_when_it_cant_be_sent() {
        let mut ed = Editor::default();
        (ed.width, ed.height, ed.fps) = (1280, 720, 30.0);
        let design = crate::app::design::builtin_presets()[0].clone();
        ed.titles.push(crate::app::titles::Title { start: 0.0, end: 0.5, design });
        let file = std::env::temp_dir().join(format!("tie-short-{}.mp4", std::process::id()));
        for (size, short) in [((360, 640), true), ((640, 360), false)] {
            let mut d = ExportDialog::new(&ed, &Default::default());
            d.up.account = Arc::new(Account::for_test("Weekend Trips"));
            d.up.title.set("A day out");
            d.up.kind = Kind::Short;
            let mut job = ExportJob::from_editor(&ed, file.clone(), (0.0, 0.5), size.0, size.1, Quality::Small).unwrap();
            job.settings.own_encoder = true;
            let me = Channel { id: "UC1".into(), name: "Weekend Trips".into() };
            d.up.stage = Some(Stage::Checking(Arc::new(Mutex::new(Some(Ok(me)))), Box::new(job)));
            let t0 = Instant::now();
            while d.is_running() && t0.elapsed().as_secs() < 60 {
                d.step_upload();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let made = file.is_file();
            let end = match &d.up.stage {
                Some(Stage::Failed(why, f)) => (why.clone(), f.is_some()),
                _ => (String::new(), false),
            };
            let _ = std::fs::remove_file(&file);
            assert!(made, "{end:?}");
            // The vertical one got as far as sending; the wide one isn't a Short.
            assert_eq!(end.1, short, "{end:?}");
            assert_eq!(end.0.contains("vertical or square"), !short, "{end:?}");
        }
    }

    /// The steps after the button, with the answers put in by hand.
    #[test]
    fn a_refused_link_stops_before_the_video_is_made() {
        let (ed, mut d) = dialog(30.0);
        let job = ExportJob::from_editor_still(&ed, d.path.clone(), 0.0).unwrap();
        d.up.stage = Some(Stage::Checking(Arc::new(Mutex::new(Some(Err("The link to YouTube has ended.".into())))), Box::new(job)));
        assert!(d.is_running());
        d.step_upload();
        assert!(matches!(&d.up.stage, Some(Stage::Failed(e, None)) if e.contains("ended")));
        assert!(d.running.is_none() && !d.is_running());
        // A lost connection keeps the finished file for another go.
        let p = youtube::Progress::default();
        *p.result.lock().unwrap() = Some(Err("lost".into()));
        d.up.stage = Some(Stage::Sending(Arc::new(p), "x.mp4".into(), Visibility::Private));
        d.step_upload();
        assert!(matches!(&d.up.stage, Some(Stage::Failed(_, Some(f))) if f == Path::new("x.mp4")));
    }
}
