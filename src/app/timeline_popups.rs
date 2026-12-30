// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Timeline popups (drawn over everything): the audio track picker shown
//! when a multi-track recording goes onto the timeline, a track's options,
//! and the markers list.

use super::editor::{Editor, Follow, TrackKind};
use crate::gfx::{with_alpha, Rect};
use crate::platform::Key;
use crate::ui::{id, id_n, Ui};

/// The pin of a quick window (Quiet times, Captions), clicked round three ways:
/// off (it closes when you click elsewhere), pinned (it stays open but can go
/// behind Tiephoid's window), pinned on top (in front of every window).
/// Returns its left edge.
pub fn pin_chip3(ui: &mut Ui, wid: u64, title: Rect, close_x: i32, pin: &mut u8) -> i32 {
    let s = ui.s();
    let label = match *pin {
        0 => "Pin",
        1 => "Pinned",
        _ => "Pinned: on top",
    };
    let w = chip_w(ui, label);
    let r = Rect::new(close_x - w - 6 * s, title.y + 5 * s, w, title.h - 10 * s);
    if chip(ui, wid, r, label, *pin > 0) {
        *pin = (*pin + 1) % 3;
    }
    ui.tip(
        r,
        match *pin {
            0 => "Pin: it closes when you click elsewhere. Click once to keep it open, twice to keep it in front of everything.",
            1 => "Pinned: stays open, and can go behind Tiephoid's window (Alt+Tab or opening it again brings it back). Click to keep it in front of everything.",
            _ => "Pinned on top: stays open in front of every window. Click to unpin.",
        },
    );
    r.x
}

/// The pin of a window such as the Title designer, Preferences or Export: on,
/// it stays in front of every window; off, it can go behind Tiephoid's window
/// (Alt+Tab or opening it again brings it back). Returns its left edge.
pub fn pin_top_chip(ui: &mut Ui, wid: u64, title: Rect, close_x: i32, on_top: &mut bool) -> i32 {
    let s = ui.s();
    let label = if *on_top { "Pinned: on top" } else { "Pin on top" };
    let w = chip_w(ui, label);
    let r = Rect::new(close_x - w - 6 * s, title.y + (title.h - (ui.m.row_h)).max(0) / 2, w, ui.m.row_h.min(title.h));
    if chip(ui, wid, r, label, *on_top) {
        *on_top = !*on_top;
    }
    ui.tip(r, if *on_top { "Pinned: stays in front of every window. Click to let it go behind Tiephoid's window." } else { "Keep it in front of every window (off: it can go behind Tiephoid's window; Alt+Tab or opening it again brings it back)" });
    r.x
}

/// A pill-shaped on/off toggle; returns true when clicked.
pub fn chip(ui: &mut Ui, wid: u64, r: Rect, label: &str, on: bool) -> bool {
    let b = ui.behave(wid, r);
    #[cfg(test)]
    crate::ui::audit::label(wid, label);
    let col = ui.chip_face(r, r.h / 2, on, b.hovered);
    ui.text_center(r, label, col);
    b.clicked
}

/// Width a chip needs for its label.
pub fn chip_w(ui: &Ui, label: &str) -> i32 {
    ui.measure(label) + 18 * ui.s()
}

fn panel_box(ui: &mut Ui, b: Rect) {
    ui.popup_box(b);
}

/// What the picker did.
pub enum PickerResult {
    None,
    /// Place it (and remember "ask every time").
    Import { ask_again: bool },
    Cancel,
}

/// The audio track picker for `ed.pending_add`.
pub fn draw_picker(ui: &mut Ui, ed: &mut Editor, ask_again: &mut bool) -> PickerResult {
    let th = ui.th;
    let s = ui.s();
    let Some(mut p) = ed.pending_add.take() else { return PickerResult::None };
    let Some(item) = ed.media_item(p.media).cloned() else { return PickerResult::Cancel };
    let full = ui.c.bounds();
    ui.c.fill_rect(full, with_alpha(0, 140));
    let rh = ui.m.row_h + 4 * s;
    let n = p.plan.audio.len() as i32;
    let w = (700 * s).min(full.w - 20 * s);
    // Grows with the tracks up to the window; then the track list scrolls.
    let h = (120 * s + (n + 2) * rh + 3 * rh).min(full.h - 20 * s);
    let b = full.center_sized(w, h);
    panel_box(ui, b);
    ui.c.push_clip(b);
    let mut y = b.y + 14 * s;
    ui.c.text(b.x + 16 * s, y, "Audio tracks to bring in", 2 * s, th.text);
    y += 2 * ui.m.text_h() + 10 * s;
    ui.text_left(Rect::new(b.x + 16 * s, y, b.w - 32 * s, ui.m.text_h() + 4 * s), &item.info.file_name(), th.text_dim);
    y += rh;
    let audio_tracks = ed.tracks_of(TrackKind::Audio);
    let names: Vec<String> = audio_tracks.iter().map(|&t| ed.tracks[t].label.clone()).collect();
    let used: Vec<bool> = audio_tracks.iter().map(|&t| ed.clips.iter().any(|c| c.track == t)).collect();
    let streams: Vec<(usize, String)> = item.info.audio().enumerate().map(|(k, st)| (st.index, st.label(k))).collect();
    // Where each chosen row really lands (as placing will do it; Ctrl: free tracks there).
    let ctrl = p.place.new_track;
    let chosen_rows: Vec<usize> = (0..p.plan.audio.len()).filter(|i| p.plan.audio[*i].chosen).collect();
    let wants: Vec<usize> = chosen_rows.iter().map(|i| p.plan.audio[*i].dest).collect();
    let slots = ed.audio_slots(&wants, p.at, item.info.duration, ctrl);
    let slot_of = |i: usize| chosen_rows.iter().position(|r| *r == i).map(|k| slots[k]);
    // Column headers
    let cols = [b.x + 16 * s, b.x + 76 * s, b.x + 300 * s, b.x + 470 * s];
    let hr = Rect::new(cols[1], y, cols[2] - cols[1] - 12 * s, rh);
    ui.text_left(hr, "Channel name", th.text_faint);
    ui.tip(hr, "The name the channel gets, e.g. Exdocious, Game, Guests; captions use it for the speaker. The clips keep the file's own name.");
    ui.text_left(Rect::new(cols[2], y, 160 * s, rh), "Channel", th.text_faint);
    ui.text_left(Rect::new(cols[3], y, 160 * s, rh), "Flags", th.text_faint);
    // Every track in or out at once (files with many tracks).
    {
        let (aw, nw) = (chip_w(ui, "All"), chip_w(ui, "None"));
        let nx = b.right() - 16 * s - nw;
        let all_on = p.plan.audio.iter().all(|r| r.chosen);
        if chip(ui, id("pick-all"), Rect::new(nx - aw - 4 * s, y + 3 * s, aw, rh - 8 * s), "All", all_on) {
            p.plan.audio.iter_mut().for_each(|r| r.chosen = true);
        }
        if chip(ui, id("pick-none"), Rect::new(nx, y + 3 * s, nw, rh - 8 * s), "None", !p.plan.audio.iter().any(|r| r.chosen)) {
            p.plan.audio.iter_mut().for_each(|r| r.chosen = false);
        }
    }
    y += rh;
    // The rows scroll between the headers and the note / buttons.
    let list_bottom = b.bottom() - ui.m.row_h - 14 * s - rh - 8 * s;
    let list = Rect::new(b.x, y, b.w, (list_bottom - y).max(rh));
    let inner = ui.vscroll(id("pick-rows"), list, &mut p.scroll, n * rh, rh * 2);
    ui.c.push_clip(inner);
    y = inner.y - p.scroll;
    let mut start_edit = None;
    for i in 0..p.plan.audio.len() {
        if y + rh < inner.y || y > inner.bottom() {
            y += rh;
            continue;
        }
        let row_r = Rect::new(b.x + 10 * s, y, inner.w - 20 * s, rh - 2 * s);
        if i % 2 == 0 {
            ui.c.fill_rect(row_r, with_alpha(th.panel_alt, 160));
        }
        let (stream_label, on) = {
            let r = &p.plan.audio[i];
            (streams.iter().find(|(st, _)| *st == r.stream).map(|(_, l)| l.clone()).unwrap_or_default(), r.chosen)
        };
        // [A1] block: in / out
        let blk = Rect::new(cols[0], y + 2 * s, 48 * s, rh - 6 * s);
        let bb = ui.behave(id_n("pick-on", i), blk);
        ui.c.fill_round_rect(blk, 3 * s, if on { th.meter_low } else if bb.hovered { th.button_hover } else { with_alpha(th.meter_mid, 60) });
        ui.text_center(blk, &format!("A{}", i + 1), if on { th.on_accent } else { th.text_dim });
        if bb.clicked {
            p.plan.audio[i].chosen = !on;
        }
        // Onto a track that already has clips: its own name and flags, as they are.
        let lands = slot_of(i).unwrap_or(p.plan.audio[i].dest);
        let preset = on && used.get(lands).copied().unwrap_or(false);
        // Name (click to type)
        let nr = Rect::new(cols[1], y + 2 * s, cols[2] - cols[1] - 12 * s, rh - 6 * s);
        if preset {
            if p.editing == Some(i) {
                p.editing = None;
            }
            let tname = names.get(lands).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| ed.tracks[audio_tracks[lands]].name.clone());
            ui.c.fill_round_rect(nr, 3 * s, with_alpha(th.panel_alt, 120));
            ui.text_left(nr.shrink_xy(6 * s, 0), &tname, th.text_dim);
            ui.tip(nr, "This channel already has clips: it keeps its name and flags (change them on the channel)");
        } else if p.editing == Some(i) {
            p.field.focused = true;
            let ev = p.field.ui(ui, nr, &stream_label);
            p.plan.audio[i].name = p.field.text.clone();
            // Tab: on to the next track's name (Shift+Tab: back), its text selected.
            if let Some(back) = ev.tab {
                let n = p.plan.audio.len();
                let j = if back { (i + n - 1) % n } else { (i + 1) % n };
                start_edit = Some(j);
            }
        } else {
            let nb = ui.behave(id_n("pick-name", i), nr);
            ui.c.fill_round_rect(nr, 3 * s, th.panel_alt);
            if nb.hovered || !crate::ui::FLAT {
                ui.c.stroke_rect(nr, 1, if nb.hovered { th.text_faint } else { th.border });
            }
            let txt = if p.plan.audio[i].name.is_empty() { stream_label.clone() } else { p.plan.audio[i].name.clone() };
            ui.text_left(nr.shrink_xy(6 * s, 0), &txt, if on { th.text } else { th.text_faint });
            if nb.clicked {
                start_edit = Some(i);
            }
        }
        // Channel: - n +, n being the track it really lands on (blank when not
        // added); then what that track is.
        let mr = Rect::new(cols[2], y + 2 * s, rh - 6 * s, rh - 6 * s);
        if ui.button(id_n("pick-minus", i), mr, "-") && lands > 0 {
            p.plan.audio[i].dest = lands - 1;
        }
        let vr = Rect::new(mr.right() + 2 * s, mr.y, 30 * s, mr.h);
        ui.c.fill_round_rect(vr, 3 * s, th.panel_alt);
        if on {
            ui.text_center(vr, &format!("{}", lands + 1), th.text);
        }
        let pr = Rect::new(vr.right() + 2 * s, mr.y, mr.w, mr.h);
        if ui.button(id_n("pick-plus", i), pr, "+") && lands < 127 {
            p.plan.audio[i].dest = lands + 1;
        }
        let what = match (names.get(lands), on) {
            (_, false) => "(not added)".to_string(),
            (Some(n), _) if used[lands] => if n.is_empty() { "(has clips)".to_string() } else { format!("{n} (has clips)") },
            (Some(_), _) => "(empty channel)".to_string(),
            (None, _) => "(new channel)".to_string(),
        };
        ui.text_left(Rect::new(pr.right() + 6 * s, y, cols[3] - pr.right() - 10 * s, rh), &what, th.text_faint);
        // Flags (a track with clips: its own, shown, not changed here)
        let mut x = cols[3];
        let fw = chip_w(ui, "Voice");
        let cw = chip_w(ui, "CC");
        if preset {
            // Not shown: the track keeps its own.
        } else {
            if chip(ui, id_n("pick-voice", i), Rect::new(x, y + 3 * s, fw, rh - 8 * s), "Voice", p.plan.audio[i].voice) {
                p.plan.audio[i].voice = !p.plan.audio[i].voice;
            }
            x += fw + 6 * s;
            if chip(ui, id_n("pick-cc", i), Rect::new(x, y + 3 * s, cw, rh - 8 * s), "CC", p.plan.audio[i].cc) {
                p.plan.audio[i].cc = !p.plan.audio[i].cc;
            }
        }
        y += rh;
    }
    ui.c.pop_clip();
    y = list.bottom();
    if let Some(i) = start_edit {
        p.editing = Some(i);
        // Start from the name shown (the stream's own name when none was typed).
        let shown = if p.plan.audio[i].name.is_empty() {
            streams.iter().find(|(st, _)| *st == p.plan.audio[i].stream).map(|(_, l)| l.clone()).unwrap_or_default()
        } else {
            p.plan.audio[i].name.clone()
        };
        p.field.set(&shown);
        p.field.select_all();
        p.field.focused = true;
    }
    // Two streams on one channel: the second moves to the next free one (said here).
    let mut dests: Vec<usize> = p.plan.audio.iter().filter(|r| r.chosen).map(|r| r.dest).collect();
    dests.sort();
    let clash = dests.windows(2).any(|w| w[0] == w[1]);
    y += 4 * s;
    let note = if ctrl {
        "Ctrl: each goes on the first channel free here (the number shown); + moves it on to new channels."
    } else if clash {
        "Two tracks share a channel: the second goes to the next free channel."
    } else {
        "Each goes on its channel, linked to the video. New or empty channels take its name and flags."
    };
    ui.text_left(Rect::new(b.x + 16 * s, y, b.w - 32 * s, ui.m.row_h), note, if clash { th.meter_mid } else { th.text_faint });
    // Footer
    let by = b.bottom() - ui.m.row_h - 14 * s;
    let bw = 100 * s;
    let imp = Rect::new(b.right() - bw - 16 * s, by, bw, ui.m.row_h);
    let can = Rect::new(imp.x - bw - 8 * s, by, bw, ui.m.row_h);
    let ask_r = Rect::new(b.x + 16 * s, by, 260 * s, ui.m.row_h);
    let mut ask = *ask_again;
    ui.checkbox(id("pick-ask"), ask_r, "Ask every time", &mut ask);
    *ask_again = ask;
    let mut res = PickerResult::None;
    let any = p.plan.video || p.plan.audio.iter().any(|r| r.chosen);
    if ui.accent_button(id("pick-import"), imp, "Add") && any {
        res = PickerResult::Import { ask_again: *ask_again };
    }
    if ui.button(id("pick-cancel"), can, "Cancel") | ui.box_close(id("pick-x"), b) {
        res = PickerResult::Cancel;
    }
    ui.c.pop_clip();
    let typing = p.editing.is_some() && p.field.focused;
    for (k, _) in &ui.inp.keys {
        match k {
            Key::Enter if !typing && any => res = PickerResult::Import { ask_again: *ask_again },
            Key::Enter => p.editing = None,
            Key::Escape if typing => p.editing = None,
            Key::Escape => res = PickerResult::Cancel,
            _ => {}
        }
    }
    if p.editing.is_some() && !p.field.focused {
        p.editing = None;
    }
    if matches!(res, PickerResult::None) {
        ed.pending_add = Some(p);
    } else if let PickerResult::Import { .. } = res {
        ed.place = p.place;
        let ok = ed.insert_media_with(p.media, p.at, p.target, Some(&p.plan));
        ed.place = Default::default();
        if !ok {
            ed.pending_add = None;
        }
    }
    res
}

/// The channel effects window for `ed.chan_fx`: the channel's level and pan,
/// then its own effects (each a tick to turn it on and a slider), applied to
/// everything on the channel. Changes are one undo step per showing.
pub fn draw_channel_fx(ui: &mut Ui, ed: &mut Editor) {
    use crate::app::audiofx::AudioFx;
    let th = ui.th;
    let s = ui.s();
    let Some((ti, ax, ay)) = ed.chan_fx else { return };
    if ti >= ed.tracks.len() || ed.tracks[ti].kind != TrackKind::Audio {
        ed.chan_fx = None;
        return;
    }
    let full = ui.c.bounds();
    let rh = ui.m.row_h + 4 * s;
    let w = 360 * s;
    let h = 13 * rh + 30 * s;
    let x = ax.min(full.right() - w - 4 * s).max(full.x);
    let y = ay.min(full.bottom() - ui.m.status_h - h - 4 * s).max(full.y + ui.m.menu_h);
    let b = Rect::new(x, y, w, h);
    panel_box(ui, b);
    ui.c.push_clip(b);
    let inner = b.shrink_xy(12 * s, 10 * s);
    let mut yy = inner.y;
    let t = &ed.tracks[ti];
    let title = if t.label.trim().is_empty() { format!("{}  channel effects", t.name) } else { format!("{} {}  channel effects", t.name, t.label.trim()) };
    ui.text_left(Rect::new(inner.x, yy, inner.w - 30 * s, rh), &title, th.text);
    let close = ui.close_button(id("cfx-close"), Rect::new(inner.right() - 22 * s, yy + 2 * s, 20 * s, 20 * s));
    yy += rh;
    ui.text_left(Rect::new(inner.x, yy, inner.w, rh), "On every clip of this channel. Alt+drop adds effects here.", th.text_faint);
    yy += rh;
    let (lw, cw) = (118 * s, 20 * s);
    let vw = 62 * s;
    let sx = inner.x + cw + lw;
    let sw = inner.right() - vw - sx - 6 * s;
    let mut vol = ed.tracks[ti].volume;
    let mut pan = ed.tracks[ti].pan;
    let mut fx: AudioFx = ed.tracks[ti].cfx.clone();
    let before = (vol, pan, fx.clone());
    // One row: an optional tick, the name, a slider over 0..1 and its value.
    let row = |ui: &mut Ui, yy: &mut i32, key: &str, on: Option<&mut bool>, name: &str, f: &mut f32, value: String, tip: &str| {
        let r = Rect::new(inner.x, *yy, inner.w, rh);
        let lit = match on {
            Some(o) => {
                ui.checkbox(id(&format!("cfx-on-{key}")), Rect::new(r.x, r.y, cw, rh), "", o);
                *o
            }
            None => true,
        };
        ui.text_left(Rect::new(r.x + cw, r.y, lw, rh), name, if lit { th.text } else { th.text_faint });
        ui.tip(Rect::new(r.x + cw, r.y, lw, rh), tip);
        let changed = lit && ui.slider(id(&format!("cfx-{key}")), Rect::new(sx, r.y + 4 * s, sw, rh - 8 * s), f);
        if !lit {
            ui.c.fill_rect(Rect::new(sx, r.cy() - s, sw, 2 * s), with_alpha(th.text_faint, 80));
        }
        ui.text_left(Rect::new(inner.right() - vw, r.y, vw, rh), &value, if lit { th.text_dim } else { th.text_faint });
        *yy += rh;
        changed
    };
    // Level (the fader) and pan.
    let db_of = |v: f32| 20.0 * v.max(1e-4).log10();
    let mut f = ((db_of(vol) + 40.0) / 52.0).clamp(0.0, 1.0);
    if row(ui, &mut yy, "vol", None, "Level", &mut f, format!("{:+.1} dB", db_of(vol)), "The channel's fader") {
        let db = (f * 52.0 - 40.0) * 2.0;
        let db = db.round() / 2.0;
        vol = if db <= -39.5 { 0.0 } else { 10f32.powf(db / 20.0) };
    }
    let mut f = (pan + 1.0) / 2.0;
    let pan_txt = if pan.abs() < 0.01 { "centre".to_string() } else if pan < 0.0 { format!("L {:.0}", -pan * 100.0) } else { format!("R {:.0}", pan * 100.0) };
    if row(ui, &mut yy, "pan", None, "Pan", &mut f, pan_txt, "Left / right") {
        pan = ((f * 2.0 - 1.0) * 20.0).round() / 20.0;
    }
    // The effects: each on or off, with its main setting.
    let lg = |v: f32, a: f32, b: f32| ((v / a).ln() / (b / a).ln()).clamp(0.0, 1.0);
    let ex = |f: f32, a: f32, b: f32| a * (b / a).powf(f);
    let lin = |v: f32, a: f32, b: f32| ((v - a) / (b - a)).clamp(0.0, 1.0);
    let un = |f: f32, a: f32, b: f32| a + f * (b - a);
    let mut on = fx.highpass.is_some();
    let v = fx.highpass.unwrap_or(80.0);
    let mut f = lg(v, 20.0, 400.0);
    let ch = row(ui, &mut yy, "hp", Some(&mut on), "Low cut", &mut f, format!("{v:.0} Hz"), "Takes away rumble and hum below this");
    fx.highpass = on.then(|| if ch { ex(f, 20.0, 400.0).round() } else { v });
    let mut on = fx.lowpass.is_some();
    let v = fx.lowpass.unwrap_or(10_000.0);
    let mut f = lg(v, 2000.0, 20_000.0);
    let ch = row(ui, &mut yy, "lp", Some(&mut on), "High cut", &mut f, format!("{:.1} kHz", v / 1000.0), "Takes away hiss above this");
    fx.lowpass = on.then(|| if ch { (ex(f, 2000.0, 20_000.0) / 100.0).round() * 100.0 } else { v });
    let mut on = fx.denoise.is_some();
    let v = fx.denoise.unwrap_or(0.5);
    let mut f = v;
    let ch = row(ui, &mut yy, "nr", Some(&mut on), "Noise reduction", &mut f, format!("{:.0}%", v * 100.0), "Turns down steady background noise (fans, hiss, room hum), measured from each clip");
    fx.denoise = on.then(|| if ch { (f * 20.0).round() / 20.0 } else { v });
    let mut on = fx.gate.is_some();
    let v = fx.gate.unwrap_or(-45.0);
    let mut f = lin(v, -80.0, -20.0);
    let ch = row(ui, &mut yy, "gate", Some(&mut on), "Noise gate", &mut f, format!("{v:.0} dB"), "Silences the channel below this level (between words)");
    fx.gate = on.then(|| if ch { un(f, -80.0, -20.0).round() } else { v });
    let mut on = fx.comp.is_some();
    let (v, ratio) = fx.comp.unwrap_or((-20.0, 3.0));
    let mut f = lin(v, -40.0, 0.0);
    let ch = row(ui, &mut yy, "comp", Some(&mut on), "Compressor", &mut f, format!("{v:.0} dB"), "Evens out loud and quiet parts above this level (ratio 3:1)");
    fx.comp = on.then(|| (if ch { un(f, -40.0, 0.0).round() } else { v }, ratio));
    let mut on = fx.deess.is_some();
    let v = fx.deess.unwrap_or(-30.0);
    let mut f = lin(v, -50.0, -10.0);
    let ch = row(ui, &mut yy, "deess", Some(&mut on), "De-esser", &mut f, format!("{v:.0} dB"), "Softens sharp \"s\" sounds above this level");
    fx.deess = on.then(|| if ch { un(f, -50.0, -10.0).round() } else { v });
    let mut on = fx.limiter.is_some();
    let v = fx.limiter.unwrap_or(-1.0);
    let mut f = lin(v, -12.0, 0.0);
    let ch = row(ui, &mut yy, "lim", Some(&mut on), "Limiter", &mut f, format!("{v:.1} dB"), "Never louder than this");
    fx.limiter = on.then(|| if ch { (un(f, -12.0, 0.0) * 2.0).round() / 2.0 } else { v });
    // Others put on by Alt+drop (fades, gain, space effects): shown, with a way to take them off.
    let extra = AudioFx { highpass: None, lowpass: None, denoise: None, gate: None, comp: None, deess: None, limiter: None, ..fx.clone() };
    if !extra.is_empty() {
        let txt = format!("Also: {}", extra.summary().join(", "));
        let bw = ui.measure("Remove") + 16 * s;
        ui.c.push_clip(Rect::new(inner.x, yy, inner.w - bw - 6 * s, rh));
        ui.text_left(Rect::new(inner.x, yy, inner.w - bw - 6 * s, rh), &txt, th.text_dim);
        ui.c.pop_clip();
        if ui.button(id("cfx-extra"), Rect::new(inner.right() - bw, yy + 2 * s, bw, rh - 4 * s), "Remove") {
            fx = AudioFx { gain_db: 0.0, fade_in: 0.0, fade_out: 0.0, fade_curve: 0, space: None, ..fx };
        }
    }
    yy += rh;
    let bw = ui.measure("Turn all off") + 20 * s;
    if ui.button(id("cfx-reset"), Rect::new(inner.x, b.bottom() - 10 * s - rh, bw, rh - 2 * s), "Turn all off") {
        fx = AudioFx::default();
    }
    let _ = yy;
    if (vol, pan, fx.clone()) != before {
        if !ed.chan_fx_rec {
            ed.record_edit(&format!("Channel effects {}", ed.tracks[ti].name));
            ed.chan_fx_rec = true;
        }
        let t = &mut ed.tracks[ti];
        (t.volume, t.pan, t.cfx) = (vol, pan, fx);
    }
    ui.c.pop_clip();
    // Closes with its button, Escape, or a click outside it.
    let outside = ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my);
    if close || outside || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape) {
        ed.chan_fx = None;
    }
}

/// Track options popup for `ed.track_menu`. Returns true when it closes.
pub fn draw_track_menu(ui: &mut Ui, ed: &mut Editor, field: &mut crate::ui::textfield::TextField, armed_delete: &mut bool) -> bool {
    let th = ui.th;
    let s = ui.s();
    let Some((ti, ax, ay)) = ed.track_menu else { return true };
    if ti >= ed.tracks.len() {
        return true;
    }
    let kind = ed.tracks[ti].kind;
    let full = ui.c.bounds();
    let rh = ui.m.row_h + 2 * s;
    let w = 300 * s;
    let rows = if kind == TrackKind::Audio { 11 } else { 7 };
    let h = rows * rh + 24 * s;
    let x = ax.min(full.right() - w - 4 * s).max(full.x);
    let y = ay.min(full.bottom() - ui.m.status_h - h - 4 * s).max(full.y + ui.m.menu_h);
    let b = Rect::new(x, y, w, h);
    panel_box(ui, b);
    ui.c.push_clip(b);
    let inner = b.shrink_xy(12 * s, 10 * s);
    let mut yy = inner.y;
    let name = ed.tracks[ti].name.clone();
    ui.text_left(Rect::new(inner.x, yy, inner.w, rh), &format!("{name}  options"), th.text);
    yy += rh;
    // Label (rename)
    ui.text_left(Rect::new(inner.x, yy, 50 * s, rh), "Name", th.text_dim);
    let fr = Rect::new(inner.x + 50 * s, yy + 2 * s, inner.w - 50 * s, rh - 4 * s);
    let ev = field.ui(ui, fr, "Channel name");
    if ev.changed {
        ed.tracks[ti].label = field.text.clone();
    }
    yy += rh;
    // Chips
    let mut cx = inner.x;
    let mut row_chips: Vec<(&str, u64, bool)> = Vec::new();
    {
        let t = &ed.tracks[ti];
        if kind == TrackKind::Audio {
            row_chips.push(("Voice", id("tm-voice"), t.voice));
            row_chips.push(("Solo", id("tm-solo"), t.solo));
            row_chips.push(("CC Captions", id("tm-cc"), t.cc));
            row_chips.push(("Mute", id("tm-mute"), !t.enabled));
        } else {
            row_chips.push(("Hide", id("tm-hide"), !t.enabled));
            if !t.titles {
                row_chips.push(("Adjustment", id("tm-adjust"), t.adjust));
            }
        }
        row_chips.push(("Lock", id("tm-lock"), t.locked));
    }
    for (label, wid, on) in row_chips {
        let cw = chip_w(ui, label);
        if cx + cw > inner.right() {
            cx = inner.x;
            yy += rh;
        }
        if chip(ui, wid, Rect::new(cx, yy + 2 * s, cw, rh - 4 * s), label, on) {
            let t = &mut ed.tracks[ti];
            match label {
                "Voice" => t.voice = !t.voice,
                "Solo" => t.solo = !t.solo,
                "CC Captions" => t.cc = !t.cc,
                "Mute" | "Hide" => t.enabled = !t.enabled,
                // Adjustment track: its placed picture effects grade every clip under it.
                "Adjustment" => t.adjust = !t.adjust,
                _ => t.locked = !t.locked,
            }
        }
        cx += cw + 6 * s;
    }
    yy += rh;
    if kind == TrackKind::Audio {
        let label = "CC skips quiet areas";
        let on = ed.tracks[ti].cc_skip_quiet;
        let qw = chip_w(ui, label);
        if chip(ui, id("tm-ccq"), Rect::new(inner.x, yy + 2 * s, qw, rh - 4 * s), label, on) {
            ed.tracks[ti].cc_skip_quiet = !on;
        }
        // Music: lowered wherever someone on a Voice track talks.
        if !ed.tracks[ti].voice {
            let dl = "Lower under voices";
            let dw = ui.measure(dl) + 16 * s;
            if inner.w > qw + dw + 10 * s {
                let dr = Rect::new(inner.right() - dw, yy + 2 * s, dw, rh - 4 * s);
                ui.tip(dr, "Volume zones on this channel wherever someone on a Voice channel talks (no other channel changes); level: Preferences > volume zones. One undo removes them");
                if ui.button(id("tm-duck"), dr, dl) {
                    ed.notice = Some(ed.duck_under_voices_on(Some(ti)));
                }
            }
        }
        yy += rh;
        // Level and pan
        ui.text_left(Rect::new(inner.x, yy, 50 * s, rh), "Level", th.text_dim);
        let db = if ed.tracks[ti].volume <= 0.0 { -60.0 } else { (20.0 * ed.tracks[ti].volume.log10()).max(-60.0) };
        let mut v = ((db + 60.0) / 66.0).clamp(0.0, 1.0);
        let sr = Rect::new(inner.x + 50 * s, yy, inner.w - 120 * s, rh);
        if ui.slider(id("tm-level"), sr, &mut v) {
            let db = v * 66.0 - 60.0;
            ed.tracks[ti].volume = if db <= -59.5 { 0.0 } else { 10f32.powf(db / 20.0) };
        }
        let lbl = if ed.tracks[ti].volume <= 0.0 { "-inf dB".to_string() } else { format!("{:+.1} dB", 20.0 * ed.tracks[ti].volume.log10()) };
        ui.text_right(Rect::new(inner.x, yy, inner.w, rh), &lbl, th.text);
        yy += rh;
        ui.text_left(Rect::new(inner.x, yy, 50 * s, rh), "Pan", th.text_dim);
        let mut pv = (ed.tracks[ti].pan + 1.0) / 2.0;
        if ui.slider(id("tm-pan"), Rect::new(sr.x, yy, sr.w, sr.h), &mut pv) {
            let pn = pv * 2.0 - 1.0;
            ed.tracks[ti].pan = if pn.abs() < 0.04 { 0.0 } else { pn };
        }
        let pn = (ed.tracks[ti].pan * 100.0).round() as i32;
        let pl = if pn == 0 { "C".to_string() } else if pn < 0 { format!("L{}", -pn) } else { format!("R{pn}") };
        ui.text_right(Rect::new(inner.x, yy, inner.w, rh), &pl, th.text);
        yy += rh;
    }
    // Follow cuts: Linked (cut with the video, stays in sync) or Independent
    // (keeps flowing: music, ambience). Auto = linked when it holds audio
    // that came in with a video, or is a voice track.
    let cuts = ed.follows_cuts(ti);
    let mut cx = inner.x;
    for (k, label, on) in [(0, "Linked", cuts), (1, "Independent", !cuts)] {
        let cw = chip_w(ui, label);
        if chip(ui, id_n("tm-follow", k), Rect::new(cx, yy + 2 * s, cw, rh - 4 * s), label, on) && !on {
            ed.tracks[ti].follow = if k == 0 { Follow::Cuts } else { Follow::Never };
        }
        cx += cw + 6 * s;
    }
    let auto_r = Rect::new(cx + 2 * s, yy + 2 * s, inner.right() - cx - 2 * s, rh - 4 * s);
    if ed.tracks[ti].follow == Follow::Auto {
        ui.text_left(auto_r, "(auto)", th.text_faint);
    } else if ui.button(id("tm-auto"), Rect::new(auto_r.x, auto_r.y, 54 * s, auto_r.h), "Auto") {
        ed.tracks[ti].follow = Follow::Auto;
    }
    yy += rh;
    // Same as another track
    ui.text_left(Rect::new(inner.x, yy, 70 * s, rh), "Same as", th.text_dim);
    let mut cx = inner.x + 70 * s;
    let others: Vec<(usize, String)> = ed.tracks.iter().enumerate().filter(|(i, t)| *i != ti && t.kind == kind).map(|(i, t)| (i, t.name.clone())).collect();
    for (oi, oname) in others {
        let cw = chip_w(ui, &oname);
        if cx + cw > inner.right() {
            break;
        }
        let on = ed.tracks[ti].follow == Follow::Track(oname.clone());
        if chip(ui, id_n("tm-same", oi), Rect::new(cx, yy + 2 * s, cw, rh - 4 * s), &oname, on) {
            ed.tracks[ti].follow = if on { Follow::Auto } else { Follow::Track(oname) };
        }
        cx += cw + 4 * s;
    }
    yy += rh + 4 * s;
    // Delete track (asks for a second click)
    let n_clips = ed.clips.iter().filter(|c| c.track == ti).count();
    let can_delete = ed.tracks.iter().filter(|t| t.kind == kind).count() > 1;
    let dl = if *armed_delete { format!("Click again to delete ({n_clips} clips)") } else { "Delete channel".to_string() };
    let dr = Rect::new(inner.x, yy, inner.w, rh - 2 * s);
    let mut close = false;
    if can_delete && ui.button(id("tm-del"), dr, &dl) {
        if *armed_delete {
            ed.delete_track(ti);
            close = true;
        } else {
            *armed_delete = true;
        }
    } else if !can_delete {
        ui.text_left(dr, "Keep at least one channel of each kind", th.text_faint);
    }
    ui.c.pop_clip();
    if ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my) {
        close = true;
    }
    if ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) && !field.focused {
        close = true;
    }
    if close {
        ed.track_menu = None;
        *armed_delete = false;
        field.focused = false;
    }
    close
}

/// Markers list (from the toolbar): Add at the top, then every marker (scrolls)
/// with rename and remove. Returns a time to jump to.
pub fn draw_markers_menu(ui: &mut Ui, ed: &mut Editor) -> Option<f64> {
    let th = ui.th;
    let s = ui.s();
    let (ax, ay) = ed.markers_menu?;
    let full = ui.c.bounds();
    let rh = ui.m.row_h + 2 * s;
    let n = ed.markers.len() as i32;
    let w = 340 * s;
    let list_h = (n.max(1) * rh).min(10 * rh);
    let h = rh + 8 * s + list_h + 20 * s;
    let b = Rect::new(ax.min(full.right() - w - 4 * s).max(full.x), ay.min(full.bottom() - ui.m.status_h - h - 4 * s).max(full.y + ui.m.menu_h), w, h);
    panel_box(ui, b);
    ui.c.push_clip(b);
    let inner = b.shrink_xy(8 * s, 10 * s);
    let mut jump = None;
    let mut close = false;
    // Add (always at the top)
    let add = Rect::new(inner.x, inner.y, inner.w / 2 - 2 * s, rh);
    let ab = ui.behave(id("mk-add"), add);
    if ab.hovered {
        ui.c.fill_round_rect(add, 3 * s, th.menu_hover);
    }
    ui.text_left(add.shrink_xy(8 * s, 0), "+ Marker here", th.accent_hover);
    ui.tip(add, "A marker at the playhead (marks a place; Finish can clear markers)");
    if ab.clicked {
        ed.toggle_marker(ed.program.position);
    }
    let addc = Rect::new(add.right() + 4 * s, inner.y, inner.w - add.w - 4 * s, rh);
    let cb = ui.behave(id("mk-add-ch"), addc);
    if cb.hovered {
        ui.c.fill_round_rect(addc, 3 * s, th.menu_hover);
    }
    ui.text_left(addc.shrink_xy(8 * s, 0), "+ Chapter here", super::editor::MarkerKind::Chapter.color());
    ui.tip(addc, "A YouTube chapter at the playhead (the first one adds Intro at 0:00). Exports write the chapter list beside the video.");
    if cb.clicked {
        if let Some(i) = ed.add_chapter(ed.program.position) {
            ed.name_marker(i, addc.x, addc.bottom() + 2 * s);
            ed.markers_menu = None;
        }
    }
    let list = Rect::new(inner.x, add.bottom() + 6 * s, inner.w, list_h);
    ui.c.fill_rect(list, with_alpha(th.panel_alt, 160));
    let list = ui.vscroll(id("markers-bar"), list, &mut ed.markers_scroll, n * rh, rh * 2);
    ui.c.push_clip(list);
    if n == 0 {
        ui.text_left(Rect::new(list.x + 8 * s, list.y, list.w, rh), "No markers yet (G adds one, Shift+G a chapter)", th.text_faint);
    }
    let fps = ed.fps;
    let mut rename: Option<(usize, String)> = None;
    let mut remove = None;
    let mut start_edit = None;
    for i in 0..ed.markers.len() {
        let r = Rect::new(list.x, list.y + i as i32 * rh - ed.markers_scroll, list.w, rh);
        if r.bottom() < list.y || r.y > list.bottom() {
            continue;
        }
        let tc = super::editor::timecode(ed.markers[i].t, fps);
        let tw = ui.measure(&tc) + 12 * s;
        let bw = 26 * s;
        let del_r = Rect::new(r.right() - bw - 10 * s, r.y + 2 * s, bw, rh - 4 * s);
        let ren_r = Rect::new(del_r.x - 64 * s, r.y + 2 * s, 60 * s, rh - 4 * s);
        let kind_r = Rect::new(ren_r.x - 66 * s, r.y + 2 * s, 62 * s, rh - 4 * s);
        if ed.marker_edit == Some(i) {
            ui.text_left(Rect::new(r.x + 6 * s, r.y, tw, rh), &tc, th.text_dim);
            let fr = Rect::new(r.x + 6 * s + tw, r.y + 2 * s, del_r.x - r.x - tw - 12 * s, rh - 4 * s);
            ed.marker_field.focused = true;
            let ev = ed.marker_field.ui(ui, fr, "Marker name");
            if ev.enter {
                rename = Some((i, ed.marker_field.text.clone()));
            }
            if !ed.marker_field.focused {
                ed.marker_edit = None;
            }
            continue;
        }
        // The buttons first: the row must not take their clicks.
        let over_btn = ui.hover(del_r) || ui.hover(ren_r) || ui.hover(kind_r);
        let bt = if over_btn { crate::ui::Btn { hovered: false, held: false, clicked: false } } else { ui.behave(id_n("mk-row", i), r) };
        if bt.hovered {
            ui.c.fill_round_rect(r, 3 * s, th.menu_hover);
        }
        let name = if ed.markers[i].name.is_empty() { "(no name)".to_string() } else { ed.markers[i].name.clone() };
        ui.text_left(Rect::new(r.x + 6 * s, r.y, tw, rh), &tc, th.text_dim);
        ui.text_left(Rect::new(r.x + 6 * s + tw, r.y, kind_r.x - r.x - tw - 10 * s, rh), &name, th.text);
        let kind = ed.markers[i].kind;
        ui.tip(kind_r, "Its kind: Marker (marks a place), Chapter (a YouTube chapter), Foul (a foul word). Click to change.");
        if ui.button(id_n("mk-kind", i), kind_r, kind.label()) {
            ed.set_marker_kind(i, kind.next());
        } else if ui.button(id_n("mk-ren", i), ren_r, "Rename") {
            start_edit = Some(i);
        } else if ui.button(id_n("mk-del", i), del_r, "x") {
            remove = Some(i);
        } else if bt.clicked && !over_btn {
            jump = Some(ed.markers[i].t);
        }
    }
    ui.c.pop_clip();
    ui.c.pop_clip();
    if let Some(i) = start_edit {
        ed.marker_edit = Some(i);
        let n = ed.markers[i].name.clone();
        ed.marker_field.set(&n);
        ed.marker_field.select_all();
    }
    if let Some((i, name)) = rename {
        ed.rename_marker(i, name.trim());
        ed.marker_edit = None;
    }
    if let Some(i) = remove {
        ed.remove_marker(i);
        ed.marker_edit = None;
    }
    let typing = ed.marker_edit.is_some();
    if jump.is_some() || (ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)) || (!typing && ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape)) {
        close = true;
    }
    if close {
        ed.markers_menu = None;
        ed.marker_edit = None;
    }
    jump
}

/// The ruler's right-click menu at `ed.ruler_menu` (time under the pointer):
/// markers, flagged areas (cut by hand, reviewer's cut), Quiet times, Finish.
pub fn draw_ruler_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::editor::areas::MarkKind;
    use super::menu::Action;
    let (ax, ay, t) = ed.ruler_menu?;
    let has_marks = ed.mark_in.is_some() || ed.mark_out.is_some();
    let n_flags = ed.areas.len();
    let items: Vec<(String, bool)> = vec![
        ("Add a marker here".into(), true),
        ("Add chapter here".into(), true),
        ("Add cut area".into(), true),
        ("Add cut area In to Out".into(), has_marks),
        ("Add editor's recommendation".into(), true),
        ("Add editor's recommendation In to Out".into(), has_marks),
        ("Add Social here".into(), true),
        ("Add Social In to Out".into(), has_marks),
        ("Quiet times...".into(), true),
        (match &ed.scenes {
            Some(j) => format!("Finding scene cuts ({} / {} clips)...", j.done.load(std::sync::atomic::Ordering::Relaxed), j.total),
            None => "Find scene cuts (markers)".into(),
        }, ed.scenes.is_none()),
        (format!("Finish all flags ({n_flags})"), n_flags > 0),
    ];
    let (picked, close) = menu_list(ui, "ruler-menu", ax, ay, &items);
    let mut act = None;
    if close {
        ed.ruler_menu = None;
    }
    if let Some(i) = picked {
        {
            let (a, bb) = ed.in_out();
            match i {
                0 => {
                    let t = ed.snap_frame(t);
                    ed.toggle_marker(t);
                }
                1 => {
                    let t = ed.snap_frame(t);
                    if let Some(i) = ed.add_chapter(t) {
                        ed.name_marker(i, ax, ay);
                    }
                    act = Some(Action::Notify("Chapter added (the first one also adds Intro at the start)".into()));
                }
                2 => {
                    ed.add_area((t - 1.0).max(0.0), t + 1.0, MarkKind::Cut, "", true);
                }
                3 => {
                    ed.add_area(a, bb, MarkKind::Cut, "", true);
                }
                4 => {
                    ed.add_area((t - 1.0).max(0.0), t + 1.0, MarkKind::Review, "", false);
                }
                5 => {
                    ed.add_area(a, bb, MarkKind::Review, "", false);
                }
                6 => {
                    ed.program.position = ed.snap_frame(t);
                    if let Some(id) = ed.add_shot_around_playhead() {
                        ed.shot_sel = Some(id);
                        act = Some(Action::Notify("Social added — Vertical / Zoom tracking writes blue keys for that Social's export".into()));
                    }
                }
                7 => {
                    if let Some(id) = ed.add_shot(a, bb) {
                        ed.shot_sel = Some(id);
                        act = Some(Action::Notify("Social from In to Out".into()));
                    } else if let Some(sid) = ed.shot_sel {
                        if ed.set_shot_span(sid, a, bb) {
                            act = Some(Action::Notify("Selected Social fitted to In to Out".into()));
                        }
                    }
                }
                8 => act = Some(Action::OpenQuiet),
                9 => {
                    act = Some(Action::Notify(match ed.start_scenes() {
                        Ok(m) | Err(m) => m,
                    }))
                }
                _ => act = Some(Action::Finish),
            }
        }
    }
    act
}

/// A clip's right-click menu at `ed.clip_menu`: editing, transitions, audio
/// effects, flagged areas and selection, for that clip (its linked group).
/// A marker's right-click menu (on the ruler): rename, change its kind, delete.
pub fn draw_marker_menu(ui: &mut Ui, ed: &mut Editor) {
    use super::editor::MarkerKind;
    let Some((ax, ay, i)) = ed.marker_menu else { return };
    let Some(m) = ed.markers.get(i).cloned() else {
        ed.marker_menu = None;
        return;
    };
    let kinds = [MarkerKind::Editor, MarkerKind::Chapter, MarkerKind::Foul, MarkerKind::Retake];
    let mut items: Vec<(String, bool)> = vec![("Rename...".into(), true), (String::new(), false)];
    for k in kinds {
        let here = k == m.kind;
        items.push((format!("{}{}", if here { "Is a " } else { "Make it a " }, k.label().to_lowercase()), !here));
    }
    items.push((String::new(), false));
    items.push(("Delete".into(), true));
    let (picked, close) = menu_list(ui, "marker-menu", ax, ay, &items);
    if close {
        ed.marker_menu = None;
    }
    match picked {
        Some(0) => ed.name_marker(i, ax, ay),
        Some(k @ 2..=5) => ed.set_marker_kind(i, kinds[k - 2]),
        Some(7) => {
            ed.remove_marker(i);
        }
        _ => {}
    }
}

/// The small box naming a Social (double-click its strip): Enter or OK keeps
/// the name; Escape or a click elsewhere leaves it as it was.
pub fn draw_shot_naming(ui: &mut Ui, ed: &mut Editor) {
    let s = ui.s();
    let Some((ax, ay, sid)) = ed.shot_naming else { return };
    if !ed.shots.iter().any(|sh| sh.id == sid) {
        ed.shot_naming = None;
        return;
    }
    let full = ui.c.bounds();
    let (w, rh) = (300 * s, ui.m.row_h + 4 * s);
    let h = rh * 2 + 22 * s;
    let b = Rect::new(ax.min(full.right() - w - 4 * s).max(full.x + 2 * s), ay.min(full.bottom() - ui.m.status_h - h - 4 * s).max(full.y + ui.m.menu_h), w, h);
    panel_box(ui, b);
    let inner = b.shrink_xy(10 * s, 8 * s);
    ui.text_left(Rect::new(inner.x, inner.y, inner.w, rh), "Name this Social", ui.th.keyframe_social);
    let fr = Rect::new(inner.x, inner.y + rh + 4 * s, inner.w - 64 * s, rh);
    ed.naming_field.focused = true;
    let ev = ed.naming_field.ui(ui, fr, "Its name");
    let ok = ui.button(id("shot-name-ok"), Rect::new(fr.right() + 6 * s, fr.y, 58 * s, rh), "OK");
    if ev.enter || ok {
        let name = ed.naming_field.text.trim().to_string();
        if !name.is_empty() {
            ed.rename_shot(sid, name);
        }
        ed.shot_naming = None;
    } else if ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) || (ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)) {
        ed.shot_naming = None;
    }
}

/// The small box naming a marker (a chapter just made, or Rename...): Enter
/// or OK keeps the name; Escape or a click elsewhere leaves it as it was.
pub fn draw_marker_naming(ui: &mut Ui, ed: &mut Editor) {
    let s = ui.s();
    let Some((ax, ay, i)) = ed.marker_naming else { return };
    // (The click that made the chapter is not a click elsewhere.)
    let fresh = std::mem::take(&mut ed.naming_fresh);
    let Some(kind) = ed.markers.get(i).map(|m| m.kind) else {
        ed.marker_naming = None;
        return;
    };
    let full = ui.c.bounds();
    let (w, rh) = (300 * s, ui.m.row_h + 4 * s);
    let h = rh * 2 + 22 * s;
    let b = Rect::new(ax.min(full.right() - w - 4 * s).max(full.x + 2 * s), ay.min(full.bottom() - ui.m.status_h - h - 4 * s).max(full.y + ui.m.menu_h), w, h);
    panel_box(ui, b);
    let inner = b.shrink_xy(10 * s, 8 * s);
    let title = format!("Name this {}", kind.label().to_lowercase());
    ui.text_left(Rect::new(inner.x, inner.y, inner.w, rh), &title, kind.color());
    let fr = Rect::new(inner.x, inner.y + rh + 4 * s, inner.w - 64 * s, rh);
    ed.naming_field.focused = true;
    let ev = ed.naming_field.ui(ui, fr, "Its name");
    let ok = ui.button(id("mk-name-ok"), Rect::new(fr.right() + 6 * s, fr.y, 58 * s, rh), "OK");
    if ev.enter || ok {
        let name = ed.naming_field.text.trim().to_string();
        if !name.is_empty() {
            ed.rename_marker(i, &name);
        }
        ed.marker_naming = None;
    } else if ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape) || (ui.inp.pressed[0] && !fresh && !b.contains(ui.inp.mx, ui.inp.my)) {
        ed.marker_naming = None;
    }
}

/// A title's right-click menu.
pub fn draw_title_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::menu::Action;
    let (ax, ay, i) = ed.title_menu?;
    if i >= ed.titles.len() {
        ed.title_menu = None;
        return None;
    }
    let items: Vec<(String, bool)> = vec![
        ("Change it in the Title designer...".into(), true),
        ("Duplicate".into(), true),
        ("Save as a preset (for other projects)".into(), true),
        (String::new(), false),
        ("Delete".into(), true),
    ];
    let (picked, close) = menu_list(ui, "title-menu", ax, ay, &items);
    if close {
        ed.title_menu = None;
    }
    match picked? {
        0 => Some(Action::OpenTitleDesigner(Some(i))),
        1 => {
            ed.duplicate_title(i);
            Some(Action::Notify("Title duplicated (right after it)".into()))
        }
        2 => {
            let d = ed.titles[i].design.clone();
            let name = ed.titles[i].label();
            Some(Action::Notify(match super::design::save_preset(&d, &name) {
                Ok(_) => format!("Saved \"{name}\" as a preset: it's in the Title designer in every project"),
                Err(e) => format!("Could not save the preset: {e}"),
            }))
        }
        _ => {
            ed.delete_title(i);
            Some(Action::Notify("Title deleted (Ctrl+Z brings it back)".into()))
        }
    }
}


/// A menu row: its label, whether it can be used, and a submenu that pops out
/// on hover (empty = the row is an action itself). "" = a separator line.
pub struct MItem {
    pub label: String,
    pub enabled: bool,
    pub sub: Vec<(String, bool)>,
}

impl MItem {
    pub fn act(label: impl Into<String>, enabled: bool) -> MItem {
        MItem { label: label.into(), enabled, sub: Vec::new() }
    }
    pub fn sep() -> MItem {
        MItem { label: String::new(), enabled: false, sub: Vec::new() }
    }
    pub fn group(label: impl Into<String>, sub: Vec<(String, bool)>) -> MItem {
        MItem { label: label.into(), enabled: true, sub }
    }
}

thread_local! {
    /// The submenu open in each cascading menu (by key).
    static OPEN_SUB: std::cell::RefCell<std::collections::HashMap<String, usize>> = Default::default();
}

/// A menu whose groups open on hover (no extra click). Returns (row picked,
/// row in its submenu if any) and whether the menu should close.
pub fn menu_cascade(ui: &mut Ui, key: &str, ax: i32, ay: i32, items: &[MItem]) -> (Option<(usize, Option<usize>)>, bool) {
    let th = ui.th;
    let s = ui.s();
    let full = ui.c.bounds();
    let pad = 8 * s;
    let rh = ui.m.row_h + 2 * s;
    let sep_h = 7 * s;
    let (top, bottom) = (full.y + ui.m.menu_h, full.bottom() - ui.m.status_h - 4 * s);
    let extra = 2 * pad + 24 * s;
    let mw = (items.iter().map(|i| ui.measure(&i.label)).max().unwrap_or(0) + extra).max(160 * s);
    let sub_ws: Vec<i32> = items.iter().map(|i| (i.sub.iter().map(|x| ui.measure(&x.0)).max().unwrap_or(0) + extra).max(150 * s)).collect();
    let mh: i32 = items.iter().map(|i| if i.label.is_empty() { sep_h } else { rh }).sum::<i32>() + 2 * s;
    let mx = ax.min(full.right() - mw - 2 * s).max(full.x);
    let my = ay.min(bottom - mh).max(top);
    let main = Rect::new(mx, my, mw, mh);
    let (px, py) = (ui.inp.mx, ui.inp.my);
    let mut open = OPEN_SUB.with(|m| m.borrow().get(key).copied());
    // Row rectangles.
    let mut rows = Vec::new();
    let mut y = main.y + s;
    for it in items {
        let h = if it.label.is_empty() { sep_h } else { rh };
        rows.push(Rect::new(main.x + s, y, main.w - 2 * s, h));
        y += h;
    }
    // The submenu box of the open group.
    let sub_box = |i: usize| -> Option<Rect> {
        let it = items.get(i)?;
        if it.sub.is_empty() {
            return None;
        }
        let w = sub_ws[i];
        let h: i32 = it.sub.iter().map(|x| if x.0.is_empty() { sep_h } else { rh }).sum::<i32>() + 2 * s;
        let x = if main.right() + w <= full.right() { main.right() - 2 * s } else { main.x - w + 2 * s };
        let y = rows[i].y.min(bottom - h).max(top);
        Some(Rect::new(x, y, w, h))
    };
    // Hover opens / switches groups; over the open submenu keeps it.
    let over_sub = open.and_then(sub_box).is_some_and(|r| r.contains(px, py));
    if !over_sub {
        if let Some(i) = rows.iter().position(|r| r.contains(px, py)) {
            open = if items[i].sub.is_empty() || !items[i].enabled { None } else { Some(i) };
        }
    }
    OPEN_SUB.with(|m| {
        let mut m = m.borrow_mut();
        match open {
            Some(i) => {
                m.insert(key.to_string(), i);
            }
            None => {
                m.remove(key);
            }
        }
    });
    let draw_box = |ui: &mut Ui, b: Rect| {
        ui.popup_box(b);
    };
    draw_box(ui, main);
    let mut picked = None;
    for (i, it) in items.iter().enumerate() {
        let r = rows[i];
        if it.label.is_empty() {
            ui.c.hline(r.x + pad, r.right() - pad, r.cy(), 1, th.border);
            continue;
        }
        let hot = (r.contains(px, py) && it.enabled) || open == Some(i);
        if hot {
            ui.c.fill_round_rect(r, 3 * s, th.accent_dim);
        }
        ui.text_left(Rect::new(r.x + pad, r.y, r.w - 2 * pad, r.h), &it.label, if it.enabled { th.text } else { th.text_faint });
        if !it.sub.is_empty() {
            let (cx, cy) = (r.right() - pad, r.cy());
            ui.c.fill_triangle([(cx - 4 * s, cy - 4 * s), (cx, cy), (cx - 4 * s, cy + 4 * s)], th.text_dim);
        } else if it.enabled && r.contains(px, py) && ui.inp.pressed[0] {
            picked = Some((i, None));
        }
    }
    let mut sub_rect = None;
    if let Some(i) = open {
        if let Some(b) = sub_box(i) {
            sub_rect = Some(b);
            draw_box(ui, b);
            let mut yy = b.y + s;
            for (k, (label, en)) in items[i].sub.iter().enumerate() {
                if label.is_empty() {
                    ui.c.hline(b.x + pad, b.right() - pad, yy + sep_h / 2, 1, th.border);
                    yy += sep_h;
                    continue;
                }
                let r = Rect::new(b.x + s, yy, b.w - 2 * s, rh);
                if r.contains(px, py) && *en {
                    ui.c.fill_round_rect(r, 3 * s, th.accent_dim);
                    if ui.inp.pressed[0] {
                        picked = Some((i, Some(k)));
                    }
                }
                ui.text_left(Rect::new(r.x + pad, r.y, r.w - 2 * pad, r.h), label, if *en { th.text } else { th.text_faint });
                yy += rh;
            }
        }
    }
    let inside = main.contains(px, py) || sub_rect.is_some_and(|r| r.contains(px, py));
    let esc = ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape);
    let close = picked.is_some() || esc || ((ui.inp.pressed[0] || ui.inp.pressed[1]) && !inside);
    if close {
        OPEN_SUB.with(|m| m.borrow_mut().remove(key));
    }
    (picked, close)
}


pub fn draw_clip_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::editor::areas::MarkKind;
    use super::menu::Action;
    let (ax, ay, cid, t) = ed.clip_menu?;
    let Some(c) = ed.clip(cid).cloned() else {
        ed.clip_menu = None;
        return None;
    };
    let group = ed.group_of(cid);
    let fav_tr = super::transitions::KINDS.iter().find(|k| ed.fav_fx.iter().any(|f| f == k.id)).unwrap_or(&super::transitions::KINDS[0]);
    let (gs, ge) = ed.clips.iter().filter(|o| group.contains(&o.id)).fold((f64::MAX, 0.0f64), |(a, b), o| (a.min(o.start), b.max(o.end())));
    let n_flags = ed.areas.iter().filter(|q| q.start < ge && gs < q.end).count();
    // The first level: what's used most; Edit pops out on hover.
    let n_sel = ed.selected.len();
    let linked = group.len() > 1;
    let edit_ids = ["cut", "copy", "dup", "delete"];
    let edit_sub = vec![("Cut".to_string(), true), ("Copy".to_string(), true), ("Duplicate".to_string(), true), ("Delete".to_string(), true)];
    let mut rows: Vec<(MItem, &'static str)> = vec![
        (MItem::group("Edit", edit_sub), "edit"),
        (MItem::act("Ripple Delete", true), "ripple"),
    ];
    if n_sel > 1 && !linked {
        rows.push((MItem::act("Group the selected clips", true), "link"));
    }
    if linked {
        rows.push((MItem::act("Ungroup", true), "link"));
    }
    if c.speed != 0.0 {
        rows.push((MItem::act(if c.reverse { "Play forwards" } else { "Reverse" }, true), "reverse"));
    }
    rows.push((MItem::act("Save as template (intro / outro)...", true), "tpl"));
    let nvid = ed.clips.iter().filter(|o| o.kind == TrackKind::Video && ed.selected.contains(&o.id) && ed.multicam_track() != Some(o.track)).count();
    if nvid >= 2 {
        rows.push((MItem::act(format!("Make multicam ({nvid} angles)"), true), "mcam"));
    }
    if c.kind == TrackKind::Video && c.speed > 0.0 && !c.reverse && (c.vfx.mask.is_some() || c.keys.iter().any(|k| k.fx.mask.is_some())) {
        match &ed.tracking {
            Some(j) if j.clip == cid => rows.push((MItem::act(format!("Tracking... {}%", j.done.load(std::sync::atomic::Ordering::Relaxed) * 100 / j.total.max(1)), false), "")),
            _ => {
                rows.push((MItem::act("Track the shape from here (it follows the subject)", ed.tracking.is_none()), "track"));
                rows.push((MItem::act("Track the shape back to the clip's start", ed.tracking.is_none()), "track_back"));
            }
        }
    }
    // An overlay over another video clip: follow something in it.
    let over = c.kind == TrackKind::Video && ed.clips.iter().any(|o| o.kind == TrackKind::Video && o.track > c.track && o.start < c.end() && c.start < o.end());
    if over {
        match &ed.tracking {
            Some(j) if j.clip == cid => {}
            _ => {
                rows.push((MItem::act("Follow what's under it (from here)", ed.tracking.is_none()), "follow"));
                rows.push((MItem::act("Follow what's under it (back to its start)", ed.tracking.is_none()), "follow_back"));
            }
        }
    }
    if c.kind == TrackKind::Video && c.speed > 0.0 {
        if ed.reframe.as_ref().is_some_and(|j| j.clip == cid) {
            rows.push((MItem::act("Reframing...", false), ""));
        } else {
            rows.push((MItem::act("Reframe for vertical (follow the subject)", ed.reframe.is_none()), "reframe"));
        }
    }
    if c.kind == TrackKind::Video {
        if ed.color_match.is_some() {
            rows.push((MItem::act("Matching colours...", false), ""));
        } else if let Some(r) = ed.match_reference(cid) {
            let what = if ed.selected.contains(&r) { "the selected clip" } else { "the clip before" };
            rows.push((MItem::act(format!("Match colours to {what}"), true), "cmatch"));
        }
    }
    // Compound clips.
    match ed.compound_of(cid) {
        Some(k) => {
            rows.push((MItem::act(if ed.compounds[k].open { "Close the compound clip" } else { "Open the compound clip" }, true), "cmp_toggle"));
            rows.push((MItem::act("Break apart the compound clip", true), "cmp_break"));
        }
        None if ed.selected.len() >= 2 => rows.push((MItem::act("Make a compound clip of the selected clips", true), "cmp_make")),
        None => {}
    }
    if c.speed > 0.0 && !c.reverse {
        if c.has_ramp() || ed.clips.iter().any(|o| o.link == c.link && c.link != 0 && o.has_ramp()) {
            rows.push((MItem::act("Add speed point here", true), "sz_point"));
            rows.push((MItem::act("Remove the speed ramp", true), "sz_remove"));
        } else {
            rows.push((MItem::act("Add speed ramp (drag up: faster, down: slower)", true), "sz_add"));
        }
    }
    if group.iter().any(|g| ed.clip(*g).is_some_and(|o| o.kind == TrackKind::Video)) {
        rows.push((MItem::act(format!("Hold the last frame ({:.1} s)", ed.hold_secs), true), "hold"));
    }
    if c.kind == TrackKind::Video && c.speed != 0.0 {
        match &ed.stab_job {
            Some(j) => rows.push((MItem::act(format!("Steadying... {}%", j.done.load(std::sync::atomic::Ordering::Relaxed) / 10), false), "")),
            None if c.stab.is_some() => rows.push((MItem::act("Remove stabilization", true), "unstab")),
            None => rows.push((MItem::act("Stabilize (steady a shaky shot)", true), "stab")),
        }
    }
    if c.kind == TrackKind::Video && !c.social_keys.is_empty() {
        rows.push((MItem::act(format!("Remove vertical / zoom tracking ({} blue keys)", c.social_keys.len()), true), "unsocial"));
    }
    rows.push((MItem::sep(), ""));
    // Volume zones: on the audio track right-clicked; with more audio tracks
    // selected, on all of them.
    let sel_tracks: Vec<usize> = {
        let mut v: Vec<usize> = ed.clips.iter().filter(|o| ed.selected.contains(&o.id) && o.kind == TrackKind::Audio).map(|o| o.track).collect();
        v.sort();
        v.dedup();
        v
    };
    if group.iter().any(|g| ed.clip(*g).is_some_and(|o| o.kind == TrackKind::Audio)) {
        rows.push((MItem::act("Mark the beats (cuts snap to them)", true), "beats"));
        if ed.beats.iter().any(|t| *t >= gs - 1e-6 && *t <= ge + 1e-6) {
            rows.push((MItem::act("Remove the beats", true), "unbeats"));
        }
    }
    if c.kind == TrackKind::Audio {
        rows.push((MItem::act("Add volume zone here", true), "duck"));
        if sel_tracks.len() > 1 {
            rows.push((MItem::act(format!("Add volume zones on the {} selected channels", sel_tracks.len()), true), "duck_all"));
        }
    }
    rows.push((MItem::act("Add cut area", true), "flag"));
    rows.push((MItem::act("Add editor's recommendation", true), "suggest"));
    if n_flags > 0 {
        rows.push((MItem::act(format!("Finish the areas on this clip ({n_flags})"), true), "finish"));
    }
    rows.push((MItem::sep(), ""));
    // Replace media: another file in the library, or one to import.
    let cands: Vec<u64> = ed.replace_candidates(cid).into_iter().take(15).collect();
    let mut rep_sub: Vec<(String, bool)> = cands.iter().map(|m| (ed.media_item(*m).map(|i| i.info.file_name()).unwrap_or_default(), true)).collect();
    rep_sub.push(("Choose a file...".to_string(), true));
    rows.push((MItem::group("Replace media", rep_sub), "replace"));
    rows.push((MItem::act("Show in the Media Library", true), "reveal"));
    if c.hl.1 != 0 {
        rows.push((MItem::act("Stop following the highlight", true), "hl_unlink"));
    }
    let mitems: Vec<MItem> = rows.iter().map(|(m, _)| MItem { label: m.label.clone(), enabled: m.enabled, sub: m.sub.clone() }).collect();
    let (picked, close) = menu_cascade(ui, "clip-menu", ax, ay, &mitems);
    if close {
        ed.clip_menu = None;
        ed.clip_sub = None;
    }
    if let Some((i, Some(k))) = picked {
        if rows[i].1 == "replace" {
            ed.clip_menu = None;
            ed.clip_sub = None;
            return match cands.get(k) {
                Some(m) => Some(Action::Notify(ed.replace_media(cid, *m).unwrap_or_else(|e| e))),
                None => Some(Action::ReplaceFromFile(cid)),
            };
        }
    }
    let what: Option<&str> = picked.map(|(i, sub)| match sub {
        Some(k) => edit_ids.get(k).copied().unwrap_or(""),
        None => rows[i].1,
    });
    let what = what?;
    // The menu works on this clip's linked group.
    ed.selected = group.clone();
    let note = |m: String| Some(Action::Notify(m));
    match what {
        "split_ph" => Some(Action::Split),
        "sz_add" => note(ed.add_speed_zone(cid, t)),
        "cmp_make" => {
            let ids = ed.selected.clone();
            note(ed.make_compound(&ids))
        }
        "cmp_toggle" => match ed.compound_of(cid) {
            Some(k) => note(ed.toggle_compound(k)),
            None => None,
        },
        "cmp_break" => match ed.compound_of(cid) {
            Some(k) => note(ed.break_compound(k)),
            None => None,
        },
        "sz_point" => note(ed.ramp_add_point(cid, t)),
        "sz_remove" => note(ed.remove_speed_zone(cid)),
        "ramp_slow" | "ramp_normal" | "ramp_fast" => {
            let to = match what {
                "ramp_slow" => ed.ramp_slow,
                "ramp_normal" => 1.0,
                _ => 2.0,
            };
            let len = ed.ramp_secs;
            note(ed.speed_ramp(cid, t, to, len))
        }
        "cmatch" => match ed.match_reference(cid) {
            Some(r) => note(ed.start_color_match(cid, r)),
            None => None,
        },
        "mcam" => Some(Action::MakeMulticam),
        "reframe" => note(ed.start_reframe(cid)),
        "track" => note(ed.start_track(cid, t)),
        "track_back" => note(ed.start_track_dir(cid, t, true)),
        "follow" => note(ed.start_follow(cid, t, false)),
        "follow_back" => note(ed.start_follow(cid, t, true)),
        "tpl" => {
            if !ed.selected.contains(&cid) {
                ed.selected = group.clone();
            }
            Some(Action::SaveTemplate)
        }
        "beats" => note(ed.mark_beats(cid)),
        "unbeats" => note(ed.clear_beats(cid)),
        "hold" => {
            let secs = ed.hold_secs;
            note(ed.hold_last_frame(cid, secs))
        }
        "split_here" => {
            let tt = ed.snap_frame(t);
            if ed.split_all(tt, Some(&group)) { note(format!("Split at {}", ed.timecode(tt))) } else { None }
        }
        "cut" => Some(Action::Cut),
        "copy" => Some(Action::Copy),
        "dup" => Some(Action::Duplicate),
        "delete" => Some(Action::Delete),
        "ripple" => Some(Action::RippleDelete),
        "reverse" => note(ed.set_reverse(cid, !c.reverse)),
        "stab" => note(match ed.start_stabilize(cid) {
            Ok(m) | Err(m) => m,
        }),
        "unstab" => note(ed.remove_stabilize(cid)),
        "unsocial" => note(ed.clear_social_keys(cid)),
        "link" => Some(if group.len() > 1 { Action::Unlink } else { Action::Link }),
        "tr_in" => note(match ed.drop_effect(fav_tr.id, cid, c.start) {
            Ok(m) | Err(m) => m,
        }),
        "tr_out" => note(match ed.drop_effect(fav_tr.id, cid, c.end()) {
            Ok(m) | Err(m) => m,
        }),
        "tr_rm" => {
            ed.record_edit("Remove transitions");
            if let Some(x) = ed.clips.iter_mut().find(|x| x.id == cid) {
                x.tin = None;
                x.tout = None;
            }
            note("Transitions removed".into())
        }
        "a_fade_both" | "a_voice" | "a_reset" | "v_bw" | "v_reset" => Some(Action::ApplyFx(what.to_string())),
        "tr_all" => {
            ed.selected.clear();
            Some(Action::TransitionCuts)
        }
        "lvl_down" => {
            let now = ed.level_at(c.track, t);
            ed.add_level_point(c.track, t, now * 10f32.powf(-12.0 / 20.0), "Lower the level");
            note("Channel level lowered from here (-12 dB); the mixer follows it".into())
        }
        "lvl_duck" => {
            let db = ed.zone_db;
            ed.duck_level(c.track, t, 2.0, db);
            note(format!("Volume zone added ({db:+} dB)"))
        }
        "duck" => {
            let db = ed.zone_db;
            ed.add_duck(c.track, t, t + 2.0, db);
            note(format!("Volume zone added ({db:+} dB): drag its middle up or down (up to +12 dB), its ends for the length (Ctrl: the fades)"))
        }
        "duck_all" => {
            let db = ed.zone_db;
            ed.add_ducks(&sel_tracks, t, t + 2.0, db);
            note(format!("Volume zones on {} channels ({db:+} dB)", sel_tracks.len()))
        }
        "lane" => {
            ed.lane_menu = Some((ax, ay, c.track, t));
            None
        }
        "flag" => {
            // Around the clicked moment, inside the clip.
            ed.add_area((t - 1.0).max(gs), (t + 1.0).min(ge), MarkKind::Cut, "", true);
            note("Cut area added (left out when playing; Finish cuts it)".into())
        }
        "suggest" => {
            // Around the clicked moment, inside the clip.
            ed.add_area((t - 1.0).max(gs), (t + 1.0).min(ge), MarkKind::Review, "", false);
            note("Editor's recommendation added (open)".into())
        }
        "finish" => {
            let f = ed.finish_areas(Some((gs, ge)));
            note(format!("Finished this clip: {} cut, {} dismissed. Ctrl+Z to undo.", f.cuts, f.dismissed))
        }
        "sel_track" => {
            ed.selected = ed.clips.iter().filter(|o| o.track == c.track).map(|o| o.id).collect();
            note(format!("{} clip(s) selected", ed.selected.len()))
        }
        "hl_unlink" => {
            let n = ed.unlink_placed(c.hl.1);
            note(format!("{n} clip(s) no longer follow their highlight"))
        }
        "reveal" => {
            ed.select_media(c.media);
            ed.lib.selection = vec![c.media];
            note("Selected in the Media Library".into())
        }
        _ => None,
    }
}

/// A right-click menu that always fits the window: placed at (ax, ay), moved
/// up / left when it would run off, and laid out in more columns when the
/// window is too short for one. `items`: (label, enabled); "" = separator.
/// Returns the clicked item and whether the menu should close.
pub fn menu_list(ui: &mut Ui, key: &str, ax: i32, ay: i32, items: &[(String, bool)]) -> (Option<usize>, bool) {
    let th = ui.th;
    let s = ui.s();
    let full = ui.c.bounds();
    let pad = 8 * s;
    // Between the menu bar and the status bar (it's drawn over popups).
    let (top, bottom) = (full.y + ui.m.menu_h, full.bottom() - ui.m.status_h - 4 * s);
    let avail = (bottom - top - 2 * pad).max(60 * s);
    // Rows get tighter before the menu splits into columns.
    let mut rh = ui.m.row_h + 2 * s;
    let sep_h = 7 * s;
    let total = |rh: i32| items.iter().map(|(l, _)| if l.is_empty() { sep_h } else { rh }).sum::<i32>();
    if total(rh) > avail {
        rh = ui.m.row_h;
    }
    // Columns: break before an item that would overflow (a separator at a break is dropped).
    let mut cols: Vec<Vec<usize>> = vec![Vec::new()];
    let mut ch = 0;
    for (i, (l, _)) in items.iter().enumerate() {
        let h = if l.is_empty() { sep_h } else { rh };
        if ch + h > avail && !cols.last().unwrap().is_empty() {
            cols.push(Vec::new());
            ch = 0;
        }
        if l.is_empty() && cols.last().unwrap().is_empty() {
            continue;
        }
        cols.last_mut().unwrap().push(i);
        ch += h;
    }
    let col_w = items.iter().map(|(l, _)| ui.measure(l)).max().unwrap_or(100) + 40 * s;
    let w = col_w * cols.len() as i32;
    let h = cols.iter().map(|c| c.iter().map(|&i| if items[i].0.is_empty() { sep_h } else { rh }).sum::<i32>()).max().unwrap_or(0) + 2 * pad;
    let x = ax.min(full.right() - w - 4 * s).max(full.x + 2 * s);
    let y = if ay + h > bottom { (bottom - h).max(top) } else { ay.max(top) };
    let b = Rect::new(x, y, w, h);
    panel_box(ui, b);
    ui.c.push_clip(b);
    let mut picked = None;
    for (ci, col) in cols.iter().enumerate() {
        let cx = b.x + ci as i32 * col_w;
        if ci > 0 {
            ui.c.vline(cx, b.y + pad, b.bottom() - pad, 1, th.border);
        }
        let mut yy = b.y + pad;
        for &i in col {
            let (label, enabled) = &items[i];
            if label.is_empty() {
                ui.c.hline(cx + 10 * s, cx + col_w - 10 * s, yy + sep_h / 2, 1, th.border);
                yy += sep_h;
                continue;
            }
            let r = Rect::new(cx + 6 * s, yy, col_w - 12 * s, rh);
            yy += rh;
            let bh = ui.behave(id_n(key, i), r);
            if bh.hovered && *enabled {
                ui.c.fill_round_rect(r, 3 * s, th.menu_hover);
            }
            ui.text_left(r.shrink_xy(10 * s, 0), label, if *enabled { th.text } else { th.text_faint });
            if bh.clicked && *enabled {
                picked = Some(i);
            }
        }
    }
    ui.c.pop_clip();
    let close = picked.is_some() || (ui.inp.pressed[0] && !b.contains(ui.inp.mx, ui.inp.my)) || ui.inp.keys.iter().any(|(k, _)| *k == Key::Escape);
    (picked, close)
}

/// A track's right-click menu (an empty part of its lane) at `ed.lane_menu`:
/// level points at the mouse (audio), the track's options, selection, flags.
pub fn draw_lane_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::editor::areas::MarkKind;
    use super::menu::Action;
    let (ax, ay, tr, t) = ed.lane_menu?;
    let Some(track) = ed.tracks.get(tr).cloned() else {
        ed.lane_menu = None;
        return None;
    };
    let audio = track.kind == TrackKind::Audio;
    let name = if track.label.is_empty() { track.name.clone() } else { track.label.clone() };
    let tc = ed.timecode(ed.snap_frame(t));
    let mut items: Vec<(String, bool, &str)> = Vec::new();
    if audio {
        items.push(("Add volume zone here".into(), true, "lvl_duck"));
        if !track.levels.is_empty() {
            items.push((format!("Remove level points ({})", track.levels.len()), true, "lvl_clear"));
        }
        items.push((String::new(), false, ""));
    }
    items.push((format!("Channel options: {name}..."), true, "options"));
    items.push(("Move this channel up".into(), true, "up"));
    items.push(("Move this channel down".into(), true, "down"));
    items.push(("Select everything on this channel".into(), true, "sel_track"));
    items.push(("Close the gaps on this channel".into(), true, "close_gaps"));
    items.push((format!("Paste here ({tc})"), !ed.clipboard.is_empty(), "paste"));
    items.push((String::new(), false, ""));
    items.push(("Add cut area".into(), true, "flag"));
    items.push(("Add editor's recommendation".into(), true, "suggest"));
    let shown: Vec<(String, bool)> = items.iter().map(|(l, e, _)| (l.clone(), *e)).collect();
    let (picked, close) = menu_list(ui, "lane-menu", ax, ay, &shown);
    if close {
        ed.lane_menu = None;
    }
    let what = items[picked?].2;
    let note = |m: &str| Some(Action::Notify(m.to_string()));
    let now = ed.level_at(tr, t);
    match what {
        "lvl_keep" => {
            ed.add_level_point(tr, t, now, "Add level point");
            note("Level point added: the mixer follows it while playing (drag it to change the level)")
        }
        "lvl_down" => {
            ed.add_level_point(tr, t, now * 10f32.powf(-12.0 / 20.0), "Lower the level");
            note("Level lowered from here (-12 dB). Drag the point to adjust, or move the fader while the playhead is past it.")
        }
        "lvl_up" => {
            ed.add_level_point(tr, t, (now * 10f32.powf(6.0 / 20.0)).min(4.0), "Raise the level");
            note("Level raised from here (+6 dB)")
        }
        "lvl_duck" => {
            let db = ed.zone_db;
            ed.add_duck(tr, t, t + 2.0, db);
            note(&format!("Volume zone added ({db:+} dB): drag its middle up or down (up to +12 dB), its ends for the length (Ctrl: the fades)"))
        }
        "lvl_back" => {
            ed.add_level_point(tr, t, -1.0, "Back to the fader level");
            note("From here the channel follows its fader again")
        }
        "lvl_clear" => {
            ed.clear_levels(tr);
            note("Level points removed")
        }
        "options" => {
            ed.track_menu = Some((tr, ax, ay));
            None
        }
        "up" | "down" => {
            if ed.move_track(tr, what == "up") {
                note("Channel moved")
            } else {
                note("It can't go further that way (Titles stays on top; video and audio channels keep their own sections)")
            }
        }
        "close_gaps" => {
            let n = ed.close_gaps(tr);
            let m = if n > 0 { format!("Closed {n} gap(s): what came after moved back (Ctrl+Z undoes it)") } else { "No gap there can close (other channels or locked clips hold it)".to_string() };
            note(&m)
        }
        "sel_track" => {
            ed.selected = ed.clips.iter().filter(|c| c.track == tr).map(|c| c.id).collect();
            note("Selected everything on the channel")
        }
        "paste" => {
            ed.program.playing = false;
            ed.program.position = ed.snap_frame(t);
            Some(Action::Paste)
        }
        "flag" => {
            ed.add_area((t - 1.0).max(0.0), t + 1.0, MarkKind::Cut, "", true);
            note("Cut area added")
        }
        "suggest" => {
            ed.add_area((t - 1.0).max(0.0), t + 1.0, MarkKind::Review, "", false);
            note("Editor's recommendation added (open)")
        }
        _ => None,
    }
}

/// The options for a transition, shared by the area and transition menus:
/// A pick list with favourites on top: `top` (fixed choices), then a
/// "Favourites" section, then every choice under `all_title`. Each entry is
/// (id, label); the current one is marked. Returns (rows for `menu_list`, the id of each row).
pub fn fav_first_list(top: &[(String, String)], favs: &[(String, String)], all: &[(String, String)], cur: &str, all_title: &str) -> (Vec<(String, bool)>, Vec<Option<String>>) {
    let mut rows = Vec::new();
    let mut ids = Vec::new();
    let add = |rows: &mut Vec<(String, bool)>, ids: &mut Vec<Option<String>>, list: &[(String, String)]| {
        for (id, label) in list {
            let on = id == cur;
            rows.push((format!("{}{label}", if on { "> " } else { "   " }), !on));
            ids.push(Some(id.clone()));
        }
    };
    add(&mut rows, &mut ids, top);
    if !favs.is_empty() {
        if !top.is_empty() {
            rows.push((String::new(), false));
            ids.push(None);
        }
        rows.push(("Favourites".into(), false));
        ids.push(None);
        add(&mut rows, &mut ids, favs);
    }
    rows.push((String::new(), false));
    ids.push(None);
    rows.push((all_title.to_string(), false));
    ids.push(None);
    add(&mut rows, &mut ids, all);
    (rows, ids)
}

/// Every transition kind as (id, label), and the starred ones.
pub fn transition_choices(ed: &Editor) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let all: Vec<(String, String)> = super::transitions::KINDS.iter().map(|k| (k.id.to_string(), k.label.to_string())).collect();
    let favs = all.iter().filter(|(id, _)| ed.fav_fx.iter().any(|f| f == id)).cloned().collect();
    (all, favs)
}

/// Every transition sound as (file, name), and the starred ones.
pub fn sound_choices(ed: &Editor) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let all: Vec<(String, String)> = super::sounds::list_cached().into_iter().map(|n| (n.clone(), n.rsplit_once('.').map_or(n.as_str(), |(a, _)| a).to_string())).collect();
    let favs = all.iter().filter(|(id, _)| ed.fav_fx.iter().any(|f| f.strip_prefix("snd:") == Some(id.as_str()))).cloned().collect();
    (all, favs)
}

/// (label, enabled, action). Actions: "kind:<id>", "len:<s>", "snd:<file>",
/// "nosnd", "db:<dB>", "rm", and "pick:kind" / "pick:snd" (open the full lists).
fn tr_items(cur: &super::transitions::Transition) -> Vec<(String, bool, String)> {
    let mut v: Vec<(String, bool, String)> = Vec::new();
    v.push((format!("Change transition ({})  >", cur.label()), true, "pick:kind".into()));
    v.push((String::new(), false, String::new()));
    for secs in [0.25, 0.5, 1.0, 2.0] {
        let on = (cur.dur - secs).abs() < 1e-6;
        v.push((format!("{}Length {secs} s", if on { "> " } else { "" }), !on, format!("len:{secs}")));
    }
    v.push((String::new(), false, String::new()));
    let snd = cur.sound.as_deref().map(|n| n.rsplit_once('.').map_or(n, |(a, _)| a).to_string()).unwrap_or_else(|| "none".into());
    v.push((format!("Sound ({snd})  >"), true, "pick:snd".into()));
    if cur.sound.is_some() {
        for db in [-12.0f32, -6.0, 0.0] {
            let on = (cur.sound_db - db).abs() < 0.01;
            v.push((format!("{}Sound level {db:+.0} dB", if on { "> " } else { "" }), !on, format!("db:{db}")));
        }
    }
    v.push((String::new(), false, String::new()));
    v.push(("Remove the transition".into(), true, "rm".into()));
    v
}

/// Applies a transition action; None = removed.
fn tr_apply(mut t: super::transitions::Transition, action: &str) -> Option<super::transitions::Transition> {
    if action == "rm" {
        return None;
    }
    if action == "nosnd" {
        t.sound = None;
    } else if let Some(k) = action.strip_prefix("kind:") {
        t.kind = k.to_string();
    } else if let Some(s) = action.strip_prefix("len:") {
        t.dur = s.parse().unwrap_or(t.dur);
    } else if let Some(n) = action.strip_prefix("snd:") {
        t.sound = Some(n.to_string());
    } else if let Some(d) = action.strip_prefix("db:") {
        t.sound_db = d.parse().unwrap_or(t.sound_db);
    }
    Some(t)
}

/// A flagged area's right-click menu (on its banner): the flag, its own
/// transition (default / with a sound / kind / length / sound / remove), play
/// across it, delete it.
pub fn draw_area_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::menu::Action;
    let (ax, ay, i) = ed.area_menu?;
    let Some(q) = ed.areas.get(i).cloned() else {
        ed.area_menu = None;
        return None;
    };
    let def = ed.default_transition(i, false);
    let def_label = super::transitions::info(&def.kind).map_or("Cross dissolve", |k| k.label);
    let rec = !q.remove && q.kind != super::editor::areas::MarkKind::Quiet;
    let mark = |on: bool| if on { "> " } else { "   " };
    let mut items: Vec<(String, bool, String)> = vec![
        (format!("{}Recommendation (blue: suggested, not cut)", mark(rec)), !rec, "rec".into()),
        (format!("{}Should cut (purple: left out, cut by Finish)", mark(q.remove)), !q.remove, "cut".into()),
        ("   Highlight this (yellow: kept for previews and replays)".into(), true, "hl".into()),
        (String::new(), false, String::new()),
        ("Play across it (from 2 s before)".into(), true, "play".into()),
        (String::new(), false, String::new()),
    ];
    match &q.tr {
        None => {
            items.push((format!("Add a transition ({def_label})"), true, "add".into()));
            items.push(("Add a transition with a sound".into(), true, "add_snd".into()));
        }
        Some(t) => {
            let snd = t.sound.as_deref().map_or(String::new(), |s| format!(" + {}", s.rsplit_once('.').map_or(s, |(a, _)| a)));
            items.push((format!("Transition: {}{snd}", t.label()), false, String::new()));
            items.extend(tr_items(t));
        }
    }
    items.push((String::new(), false, String::new()));
    items.push(("Delete this area".into(), true, "delete".into()));
    let shown: Vec<(String, bool)> = items.iter().map(|(l, e, _)| (l.clone(), *e)).collect();
    let (picked, close) = menu_list(ui, "area-menu", ax, ay, &shown);
    if close {
        ed.area_menu = None;
    }
    let what = items[picked?].2.clone();
    let note = |m: &str| Some(Action::Notify(m.to_string()));
    match what.as_str() {
        "toggle" => {
            ed.toggle_area(i);
            None
        }
        "rec" | "cut" => {
            ed.set_area_state(i, what == "cut");
            None
        }
        "hl" => {
            if ed.area_to_highlight(i) {
                note("Now a highlight: a yellow strip on the ruler, and a tile in the Media Library")
            } else {
                note("Nothing to highlight there (no clips under it)")
            }
        }
        "play" => {
            ed.program.position = (q.start - 2.0).max(0.0);
            ed.program.playing = true;
            None
        }
        "add" | "add_snd" => {
            let t = ed.default_transition(i, what == "add_snd");
            let msg = format!("{} on this cut{}", t.label(), t.sound.as_deref().map_or(String::new(), |s| format!(" with {s}")));
            ed.set_area_transition(i, Some(t));
            Some(Action::Notify(msg))
        }
        "delete" => {
            ed.delete_area(i);
            note("Area deleted")
        }
        a => {
            let t = q.tr.clone().unwrap_or_else(|| ed.default_transition(i, false));
            let new = tr_apply(t, a);
            if let Some(n) = new.as_ref().and_then(|t| t.sound.clone()).filter(|_| a.starts_with("snd:")) {
                return Some(Action::PlaySound(n)).inspect(|_| ed.set_area_transition(i, new.clone()));
            }
            ed.set_area_transition(i, new);
            None
        }
    }
}

/// A transition's right-click menu (its mark on a clip): kind, length, sound,
/// sound level, remove.
pub fn draw_tr_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::menu::Action;
    let (ax, ay, cid, at_start) = ed.tr_menu?;
    let cur = ed.clip(cid).and_then(|c| if at_start { c.tin.clone() } else { c.tout.clone() });
    let Some(cur) = cur else {
        ed.tr_menu = None;
        return None;
    };
    // A full list (all transitions / all sounds, favourites on top) opened from the menu.
    if let Some(sub) = ed.tr_sub {
        let (rows, ids) = if sub == 0 {
            let (all, favs) = transition_choices(ed);
            fav_first_list(&[], &favs, &all, &cur.kind, "All transitions")
        } else {
            let (all, favs) = sound_choices(ed);
            fav_first_list(&[("".into(), "No sound".into())], &favs, &all, cur.sound.as_deref().unwrap_or(""), "All sounds")
        };
        let (picked, close) = menu_list(ui, &format!("tr-sub-{sub}"), ax, ay, &rows);
        if close {
            ed.tr_sub = None;
            ed.tr_menu = None;
        }
        let id = ids.get(picked?).cloned().flatten()?;
        let what = if sub == 0 { format!("kind:{id}") } else if id.is_empty() { "nosnd".to_string() } else { format!("snd:{id}") };
        ed.tr_sub = None;
        ed.tr_menu = None;
        let had_sound = cur.sound.is_some();
        let mut new = tr_apply(cur, &what);
        if let Some(t) = new.as_mut().filter(|_| !had_sound && what.starts_with("snd:")) {
            t.sound_db = ed.smooth.sound_db;
        }
        ed.record_edit("Change transition");
        if let Some(c) = ed.clips.iter_mut().find(|c| c.id == cid) {
            if at_start {
                c.tin = new.clone();
            } else {
                c.tout = new.clone();
            }
        }
        return new.and_then(|t| t.sound.map(|n| (n, t.sound_db))).filter(|_| what.starts_with("snd:")).map(|(n, db)| Action::PlaySoundDb(n, db));
    }
    let mut items: Vec<(String, bool, String)> = vec![(format!("Transition: {}", cur.label()), false, String::new())];
    items.extend(tr_items(&cur));
    let shown: Vec<(String, bool)> = items.iter().map(|(l, e, _)| (l.clone(), *e)).collect();
    let (picked, close) = menu_list(ui, "tr-menu", ax, ay, &shown);
    let what = items.get(picked.unwrap_or(usize::MAX)).map(|i| i.2.clone());
    if let Some(p) = what.as_deref().and_then(|w| w.strip_prefix("pick:")) {
        ed.tr_sub = Some(if p == "kind" { 0 } else { 1 });
        return None;
    }
    if close {
        ed.tr_menu = None;
    }
    let what = what?;
    let new = tr_apply(cur, &what);
    ed.record_edit(if new.is_none() { "Remove transition" } else { "Change transition" });
    if let Some(c) = ed.clips.iter_mut().find(|c| c.id == cid) {
        if at_start {
            c.tin = new.clone();
        } else {
            c.tout = new.clone();
        }
    }
    new.and_then(|t| t.sound).filter(|_| what.starts_with("snd:")).map(Action::PlaySound)
}

#[cfg(test)]
mod fav_list_tests {
    use super::fav_first_list;

    #[test]
    fn favourites_come_first_then_everything() {
        let p = |a: &str, b: &str| (a.to_string(), b.to_string());
        let all = vec![p("dissolve", "Cross dissolve"), p("wipe", "Wipe"), p("zoom", "Zoom")];
        let favs = vec![p("zoom", "Zoom")];
        let (rows, ids) = fav_first_list(&[p("*", "Random favourite")], &favs, &all, "wipe", "All transitions");
        let labels: Vec<&str> = rows.iter().map(|r| r.0.trim()).collect();
        assert_eq!(labels, ["Random favourite", "", "Favourites", "Zoom", "", "All transitions", "Cross dissolve", "> Wipe", "Zoom"]);
        // Headers and separators can't be picked; the current choice is marked and not re-pickable.
        assert_eq!(ids[2], None);
        assert_eq!(ids[3].as_deref(), Some("zoom"));
        assert!(!rows[7].1 && rows[8].1);
    }
}

/// The Transitions panel's "every cut" dropdown list, drawn over everything
/// (after the panels, so no panel covers it or cuts it off).
pub fn draw_cuts_dropdown(ui: &mut Ui, ed: &mut Editor, out: &mut Vec<super::menu::Action>) {
    use super::menu::Action;
    let Some((k, ax, ay)) = ed.cuts_dd else { return };
    let (rows, ids) = if k == 0 {
        let (all, favs) = transition_choices(ed);
        let top = vec![("*".to_string(), if favs.is_empty() { "Random favourite (none starred: cross dissolve)".to_string() } else { "Random favourite".to_string() })];
        fav_first_list(&top, &favs, &all, &ed.smooth.kind, "All transitions")
    } else {
        let (all, favs) = sound_choices(ed);
        let top = vec![(String::new(), "No sound".to_string()), ("*".to_string(), "Random favourite sound".to_string())];
        fav_first_list(&top, &favs, &all, &ed.smooth.sound, "All sounds")
    };
    let (picked, close) = menu_list(ui, &format!("fx-cuts-list-{k}"), ax, ay, &rows);
    if let Some(id) = picked.and_then(|i| ids.get(i).cloned().flatten()) {
        if k == 0 {
            ed.smooth.kind = id;
        } else {
            ed.smooth.sound = id.clone();
            if !id.is_empty() && id != "*" {
                out.push(Action::PlaySoundDb(id, ed.smooth.sound_db));
            }
        }
        out.push(Action::FxPrefsChanged);
        ed.cuts_dd = None;
    } else if close {
        ed.cuts_dd = None;
    }
}

/// A placed effect's right-click menu: edit it, fill the clip, remove it.
pub fn draw_fx_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    use super::menu::Action;
    use super::panels::PanelId;
    let (ax, ay, gid) = ed.fx_menu?;
    let Some(g) = ed.region(gid).cloned() else {
        ed.fx_menu = None;
        return None;
    };
    let edit = if g.is_audio() { "Settings (Inspector)" } else { "Edit its colour (Effects > Colour)" };
    let items: Vec<(String, bool)> = vec![
        (format!("{}  {:.1} s", g.label, g.len()), false),
        (String::new(), false),
        (edit.to_string(), true),
        ("Fill the clip under it".to_string(), true),
        (String::new(), false),
        ("Remove".to_string(), true),
    ];
    let (picked, close) = menu_list(ui, "fx-menu", ax, ay, &items);
    if close {
        ed.fx_menu = None;
    }
    let k = picked?;
    ed.fx_menu = None;
    match k {
        2 => {
            ed.select_region(gid);
            if g.is_audio() {
                Some(Action::ShowPanel(PanelId::Inspector))
            } else {
                ed.fx_tab = 1;
                Some(Action::ShowPanel(PanelId::Effects))
            }
        }
        3 => {
            ed.fill_region(gid);
            Some(Action::Notify(format!("{} fills the clip", g.label)))
        }
        5 => {
            ed.remove_region(gid);
            Some(Action::Notify(format!("{} removed (Ctrl+Z brings it back)", g.label)))
        }
        _ => None,
    }
}

/// A volume zone's right-click menu: what it is, how to change it, Delete.
/// A speed zone's right-click menu: add a point or a step where it was
/// clicked, remove the point or the zone, fine control in the Inspector.
pub fn draw_ramp_menu(ui: &mut Ui, ed: &mut Editor) -> Option<super::menu::Action> {
    let (ax, ay, id, k, part, t) = ed.ramp_menu?;
    let Some(c) = ed.clip(id).cloned().filter(|c| c.has_ramp()) else {
        ed.ramp_menu = None;
        return None;
    };
    let here = c.speed_at(t);
    let _ = (k, part);
    // Only adding a point here: exact moments, speeds and removing are in the Inspector (Alt+click a point).
    let items: Vec<(String, bool)> = vec![
        (format!("Speed ramp: {} points, {}x here", c.ramp.len(), super::editor::fmt_speed(here)), false),
        (String::new(), false),
        ("Add speed point here".into(), true),
        (String::new(), false),
        ("Alt+click a point: its moment and speed in the Inspector".into(), false),
    ];
    let (picked, close) = menu_list(ui, "ramp-menu", ax, ay, &items);
    if close {
        ed.ramp_menu = None;
    }
    let msg = match picked? {
        2 => ed.ramp_add_point(id, t),
        _ => return None,
    };
    ed.ramp_menu = None;
    Some(super::menu::Action::Notify(msg))
}

pub fn draw_zone_menu(ui: &mut Ui, ed: &mut Editor) {
    let Some((ax, ay, ti, k)) = ed.zone_menu else { return };
    let Some(d) = ed.tracks.get(ti).and_then(|t| t.ducks.get(k)).copied() else {
        ed.zone_menu = None;
        return;
    };
    let items: Vec<(String, bool)> = vec![
        (format!("Volume zone {:+.1} dB, {:.2} s", d.db, d.end - d.start), false),
        (String::new(), false),
        ("Drag the middle: level (-40 to +12 dB)".into(), false),
        ("Drag the top corners: start and end".into(), false),
        ("Ctrl + drag the corners: fade in / out".into(), false),
        (format!("Fades: in {:.2} s, out {:.2} s", d.fade_in, d.fade_out), false),
        (String::new(), false),
        ("Delete".into(), true),
    ];
    let (picked, close) = menu_list(ui, "zone-menu", ax, ay, &items);
    if close {
        ed.zone_menu = None;
    }
    if picked == Some(7) {
        ed.zone_menu = None;
        ed.record_edit("Delete volume zone");
        if let Some(t) = ed.tracks.get_mut(ti) {
            if k < t.ducks.len() {
                t.ducks.remove(k);
            }
        }
    }
}
