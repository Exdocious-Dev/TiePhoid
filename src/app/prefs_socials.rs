// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Preferences > Socials: the descriptions, social links and contribution
//! links a video starts with on each platform (`social::posts`). Each list's
//! entries are in the user's order; an entry opens to show its text and the
//! platforms it is ticked for.

use super::social::posts::{Defaults, List, CODES};
use super::social::PLATFORMS;
use crate::gfx::Rect;
use crate::ui::textfield::TextField;
use crate::ui::{id_n, Icon, Ui};

/// The page's typing boxes and which entries are open, per list.
#[derive(Default)]
pub struct SocialsPage {
    fields: [Vec<(TextField, TextField, bool)>; 3],
}

const EXAMPLE: &str = "Thank you for watching! If you enjoyed it, please like, subscribe and follow me on my socials below.\n\n{Socials}\n\nTo support me in a bigger way:\n\n{Contributions}\n\nThank you for watching, and never stop!";

fn what(l: List) -> (&'static str, &'static str, &'static str, &'static str) {
    // (Heading, what it is, the new one's button, the name's hint.)
    match l {
        List::Descriptions => (
            "Descriptions",
            "The description a video starts with, one for each platform: tick where it goes. Codes in { } are filled in for each video and platform (hover Codes).",
            "+ Add description",
            "Name (e.g. Main, Shorts)",
        ),
        List::Socials => ("Socials", "Your social links, in this order, for {Socials}. Tick the platforms each one is shown on (your TikTok link isn't needed on TikTok).", "+ Add social link", "Name (e.g. Instagram)"),
        List::Contributions => ("Contributions", "Where people can support you, in this order, for {Contributions}. Tick the platforms each one is shown on.", "+ Add contribution link", "Name (e.g. Ko-fi)"),
    }
}

fn field(text: &str, max: usize, wrap: bool) -> TextField {
    let mut f = TextField { max, wrap, ..Default::default() };
    f.set(text);
    f
}

impl SocialsPage {
    /// The boxes follow the lists (new ones for a list that changed size).
    fn sync(&mut self, d: &Defaults) {
        for (k, l) in List::ALL.into_iter().enumerate() {
            let v = d.list(l);
            if self.fields[k].len() != v.len() {
                let desc = l == List::Descriptions;
                self.fields[k] = v.iter().map(|e| (field(&e.name, 60, false), field(&e.text, if desc { 5000 } else { 500 }, desc), false)).collect();
            }
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect, y: &mut i32, d: &mut Defaults) {
        self.sync(d);
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let w = r.w - 10 * s;
        ui.text_wrap(
            Rect::new(r.x + 4 * s, *y, w - 8 * s, 3 * ui.m.text_h() + 4 * s),
            "What every video starts with in Export > Social uploading. You can still change it there for each video.",
            th.text_faint,
        );
        *y += ui.wrap_h(w - 8 * s, "What every video starts with in Export > Social uploading. You can still change it there for each video.") + 10 * s;
        for (k, l) in List::ALL.into_iter().enumerate() {
            let (head, about, add, hint) = what(l);
            super::prefs_dialog::heading(ui, r, y, &format!("{head} ({})", d.list(l).len()));
            let aw = w - 8 * s - if l == List::Descriptions { 60 * s } else { 0 };
            ui.text_wrap(Rect::new(r.x + 4 * s, *y, aw, 4 * rh), about, th.text_faint);
            if l == List::Descriptions {
                let cr = Rect::new(r.x + w - 54 * s, *y, 54 * s, 18 * s);
                ui.text_center(cr, "Codes", th.accent_hover);
                let mut tip = String::from("Codes, filled in for each video and platform:\n");
                for (c, v) in CODES {
                    tip.push_str(&format!("{{{c}}}: {v}\n"));
                }
                tip.push_str("A line that is only a code with nothing for it is left out.");
                ui.tip(cr, &tip);
            }
            *y += ui.wrap_h(aw, about) + 8 * s;
            let mut change: Option<(usize, Change)> = None;
            let n = d.list(l).len();
            for i in 0..n {
                let base = (k * 1000 + i) * 16;
                let row = Rect::new(r.x, *y, w, rh);
                ui.c.fill_round_rect(row, 4 * s, th.panel_alt);
                let open = self.fields[k][i].2;
                let ch = Rect::new(row.x + 2 * s, row.y + 4 * s, 18 * s, rh - 8 * s);
                if ui.icon_button(id_n("ps-open", base), ch, if open { Icon::ChevronDown } else { Icon::ChevronRight }, false) {
                    self.fields[k][i].2 = !open;
                }
                ui.tip(ch, if open { "Close" } else { "Open: its text and platforms" });
                // Up, down, remove at the right; the platforms it goes to before them.
                let bw = 22 * s;
                let xr = Rect::new(row.right() - bw - 2 * s, row.y + 2 * s, bw, rh - 4 * s);
                let dr = Rect::new(xr.x - bw - 4 * s, xr.y, bw, xr.h);
                let ur = Rect::new(dr.x - bw - 4 * s, xr.y, bw, xr.h);
                for (j, (br, label, tip, c)) in [(ur, "^", "One place up", Change::Up), (dr, "v", "One place down", Change::Down), (xr, "x", "Remove it", Change::Remove)].into_iter().enumerate() {
                    if ui.button(id_n("ps-btn", base + 1 + j), br, label) {
                        change = Some((i, c));
                    }
                    ui.tip(br, tip);
                }
                let on = d.list(l)[i].on;
                let names: Vec<&str> = PLATFORMS.iter().enumerate().filter(|(p, _)| on & (1 << p) != 0).map(|(_, p)| p.0).collect();
                let summary = if names.is_empty() { "No platform".to_string() } else if names.len() == PLATFORMS.len() { "Every platform".to_string() } else { names.join(", ") };
                let sw = (ui.measure(&summary) + 10 * s).min(row.w / 3);
                let sr = Rect::new(ur.x - sw - 6 * s, row.y, sw, rh);
                ui.text_left(sr, &summary, if names.is_empty() { th.caution_text } else { th.text_dim });
                let nr = Rect::new(ch.right() + 6 * s, row.y + 2 * s, (sr.x - ch.right() - 14 * s).max(40 * s), rh - 4 * s);
                self.fields[k][i].0.ui(ui, nr, hint);
                *y += rh + 4 * s;
                if open {
                    let x = r.x + 26 * s;
                    let fw = w - 30 * s;
                    let tr = if l == List::Descriptions { Rect::new(x, *y, fw, 150 * s) } else { Rect::new(x, *y, fw, rh) };
                    let f = &mut self.fields[k][i].1;
                    if l == List::Descriptions {
                        f.area(ui, tr, EXAMPLE);
                    } else {
                        f.ui(ui, tr, "https://...");
                    }
                    *y += tr.h + 6 * s;
                    // Where it goes: a tick a platform.
                    let mut px = x;
                    for (p, (name, _)) in PLATFORMS.iter().enumerate() {
                        let cw = ui.measure(name) + 30 * s;
                        let mut v = on & (1 << p) != 0;
                        let cr = Rect::new(px, *y, cw, rh);
                        if ui.checkbox(id_n("ps-tick", base + 4 + p), cr, name, &mut v) {
                            d.tick(l, i, p, v);
                        }
                        if l == List::Descriptions {
                            ui.tip(cr, &format!("The description {name} videos start with (a platform has one: ticking it here takes it off the others)"));
                        }
                        px += cw + 8 * s;
                    }
                    *y += rh + 8 * s;
                }
                // What was typed goes into the list.
                let e = &mut d.list_mut(l)[i];
                e.name = self.fields[k][i].0.text.clone();
                e.text = self.fields[k][i].1.text.clone();
            }
            if let Some((i, c)) = change {
                let v = &mut self.fields[k];
                match c {
                    Change::Up if i > 0 => v.swap(i, i - 1),
                    Change::Down if i + 1 < v.len() => v.swap(i, i + 1),
                    Change::Remove => {
                        v.remove(i);
                    }
                    _ => {}
                }
                match c {
                    Change::Remove => {
                        d.list_mut(l).remove(i);
                    }
                    c => d.shift(l, i, c == Change::Up),
                }
            }
            let ar = Rect::new(r.x, *y, ui.measure(add) + 24 * s, rh);
            if ui.button(id_n("ps-add", k), ar, add) && d.list(l).len() < 40 {
                let i = d.add(l);
                let desc = l == List::Descriptions;
                self.fields[k].push((field("", 60, false), field("", if desc { 5000 } else { 500 }, desc), true));
                self.fields[k][i].0.focused = true;
            }
            *y += rh + 16 * s;
        }
    }
}

#[cfg(test)]
impl SocialsPage {
    /// Screenshots: the first description and social link open.
    pub fn shot_open(&mut self, d: &Defaults) {
        self.sync(d);
        for k in 0..2 {
            if let Some(f) = self.fields[k].first_mut() {
                f.2 = true;
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Up,
    Down,
    Remove,
}
