// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The Export window's player: the video as it will be written (its shape,
//! crop, titles, burned captions), small, over and over, without sound. The
//! pictures are made by the export's own code, on a thread of their own.

use crate::app::export::{ExportJob, Readers};
use crate::gfx::Rect;
use crate::ui::{id, Icon, ScrubLook, Ui};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

type Picture = Arc<crate::media::video::Image>;

#[derive(Default)]
struct State {
    job: Option<Arc<ExportJob>>,
    /// Counts the jobs given: a picture of an earlier one is dropped.
    turn: u64,
    playing: bool,
    /// Seconds from the start of the range.
    pos: f64,
    /// `pos` was set by hand (or the job changed): draw it even when paused.
    jump: bool,
    stop: bool,
    picture: Option<Picture>,
    error: Option<String>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Preview {
    shared: Arc<Shared>,
    /// What the pictures are of; another key asks for a new job.
    key: u64,
    len: f64,
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_all();
    }
}

impl Preview {
    pub fn new() -> Preview {
        let shared = Arc::new(Shared::default());
        // (Plays by itself, except in tests: their pictures must hold still.)
        shared.lock().playing = !cfg!(test);
        let s = shared.clone();
        std::thread::spawn(move || {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&s))).is_err() {
                let mut st = s.lock();
                (st.error, st.stop) = (Some("The preview stopped. The export itself isn't affected.".into()), true);
            }
        });
        Preview { shared, key: 0, len: 0.0 }
    }

    /// Shows `job()` when `key` says it is another one.
    pub fn show(&mut self, key: u64, job: impl FnOnce() -> Result<ExportJob, String>) {
        if self.key == key {
            return;
        }
        self.key = key;
        let mut st = self.shared.lock();
        match job() {
            Ok(j) => {
                self.len = j.range.1 - j.range.0;
                st.pos = if st.pos < self.len { st.pos } else { 0.0 };
                (st.job, st.error) = (Some(Arc::new(j)), None);
            }
            Err(e) => (st.job, st.picture, st.error) = (None, None, Some(e)),
        }
        st.turn += 1;
        st.jump = true;
        drop(st);
        self.shared.wake.notify_all();
    }

    pub fn pause(&self) {
        self.shared.lock().playing = false;
    }

    /// The picture of a `w` x `h` video at the top of `r`, its controls right
    /// below; returns the y under them.
    pub fn draw(&mut self, ui: &mut Ui, r: Rect, (w, h): (usize, usize)) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let area = Rect::new(r.x, r.y, r.w, (r.h - 30 * s).max(0));
        // The video's own shape, as big as fits.
        let k = (area.w as f64 / w.max(1) as f64).min(area.h as f64 / h.max(1) as f64);
        let (pw, ph) = (((w as f64 * k) as i32).max(1), ((h as f64 * k) as i32).max(1));
        let pic = Rect::new(area.x + (area.w - pw) / 2, area.y, pw, ph);
        let bar = Rect::new(r.x, pic.bottom() + 4 * s, r.w, 26 * s);
        let (picture, error, playing, pos) = {
            let st = self.shared.lock();
            (st.picture.clone(), st.error.clone(), st.playing, st.pos)
        };
        ui.c.fill_rect(pic, th.monitor_bg);
        match (&picture, &error) {
            (Some(p), None) => ui.c.blit_smooth(pic, &p.px, p.w, p.h),
            (_, Some(e)) => {
                ui.text_wrap(pic.shrink_xy(10 * s, 10 * s), &format!("Can't show it: {e}"), th.text_dim);
            }
            _ => {}
        }
        let pr = Rect::new(bar.x, bar.y, bar.h, bar.h);
        if ui.icon_button(id("exp-play"), pr, if playing { Icon::Pause } else { Icon::Play }, false) {
            let mut st = self.shared.lock();
            st.playing = !st.playing;
            drop(st);
            self.shared.wake.notify_all();
        }
        ui.tip(pr, "Play or pause the video as it will be written (the picture only, no sound here)");
        let clock = |t: f64| format!("{}:{:02}", t as u64 / 60, t as u64 % 60);
        let time = format!("{} / {}", clock(pos), clock(self.len));
        let tw = ui.measure(&time) + 4 * s;
        let sr = Rect::new(pr.right() + 8 * s, bar.y, (bar.w - bar.h - tw - 16 * s).max(20 * s), bar.h);
        let len = self.len;
        let label = |f: f32| clock(f as f64 * len);
        let at = if len > 0.0 { (pos / len) as f32 } else { 0.0 };
        if let Some(f) = ui.scrubber(id("exp-scrub"), sr, at, &ScrubLook { label: Some(&label), ..Default::default() }) {
            let mut st = self.shared.lock();
            (st.pos, st.jump) = ((f as f64 * len).clamp(0.0, len), true);
            drop(st);
            self.shared.wake.notify_all();
        }
        ui.text_left(Rect::new(sr.right() + 8 * s, bar.y, tw, bar.h), &time, th.text_dim);
        bar.bottom()
    }
}

/// Makes the pictures: the one asked for, or one after another while playing.
fn work(sh: &Shared) {
    let mut readers = Readers::default();
    loop {
        let (job, turn, pos) = {
            let mut st = sh.lock();
            while !st.stop && !(st.job.is_some() && (st.jump || st.playing)) {
                st = sh.wake.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if st.stop {
                return;
            }
            st.jump = false;
            let Some(job) = st.job.clone() else { continue };
            (job, st.turn, st.pos)
        };
        let t0 = Instant::now();
        let fps = job.settings.fps_num as f64 / job.settings.fps_den.max(1) as f64;
        let len = job.range.1 - job.range.0;
        let last = (len - 0.5 / fps).max(0.0);
        let at = job.range.0 + ((pos.min(last) * fps + 1e-6).floor() / fps);
        let made = job.small_picture(&mut readers, at);
        let step = (1.0 / fps).max(1.0 / 30.0);
        let mut st = sh.lock();
        if st.turn != turn {
            continue;
        }
        match made {
            Ok(p) => st.picture = Some(Arc::new(p)),
            Err(e) => (st.error, st.playing) = (Some(e), false),
        }
        if st.playing && !st.jump {
            let left = Duration::from_secs_f64(step).saturating_sub(t0.elapsed());
            if !left.is_zero() {
                st = sh.wake.wait_timeout(st, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            // (A slow PC plays slower instead of skipping most of it.)
            if !st.jump && st.turn == turn {
                st.pos += t0.elapsed().as_secs_f64().min(0.2);
                if st.pos >= len {
                    st.pos = 0.0;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::editor::Editor;

    fn wait(p: &Preview, ok: impl Fn(&State) -> bool) {
        for _ in 0..500 {
            if ok(&p.shared.lock()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no picture came");
    }

    /// The pictures have the export's shape, are the export's own pictures,
    /// and playing goes round.
    #[test]
    fn shows_the_exports_own_pictures() {
        let mut ed = Editor::default();
        (ed.width, ed.height, ed.fps) = (1280, 720, 30.0);
        let d = crate::app::design::builtin_presets()[0].clone();
        let len = d.len;
        ed.titles.push(crate::app::titles::Title { start: 0.0, end: len, design: d });
        let job = |out| ExportJob::preview(&ed, (0.0, len), out, true, false, false);
        let mut p = Preview::new();
        p.show(1, || job((1080, 1920)));
        wait(&p, |s| s.picture.is_some());
        let (w, h) = p.shared.lock().picture.as_ref().map(|i| (i.w, i.h)).unwrap();
        assert!(h <= 480 && (w as f64 / h as f64 - 9.0 / 16.0).abs() < 0.01, "{w}x{h}");
        {
            let mut s = p.shared.lock();
            (s.pos, s.jump, s.picture) = (len / 2.0, true, None);
        }
        p.shared.wake.notify_all();
        wait(&p, |s| s.picture.is_some());
        let direct = job((1080, 1920)).unwrap().small_picture(&mut Readers::default(), (len / 2.0 * 30.0 + 1e-6).floor() / 30.0).unwrap();
        assert!(p.shared.lock().picture.as_ref().unwrap().px == direct.px);
        assert!(direct.px.iter().any(|c| c & 0xff > 120), "the title is in it");
        {
            let mut s = p.shared.lock();
            (s.pos, s.playing) = (len - 0.05, true);
        }
        p.shared.wake.notify_all();
        wait(&p, |s| s.pos < 1.0);
        // Something that can't be shown says so.
        p.show(2, || Err("nothing to export".into()));
        assert_eq!(p.shared.lock().error.as_deref(), Some("nothing to export"));
    }
}
