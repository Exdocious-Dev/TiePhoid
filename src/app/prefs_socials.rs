// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Preferences > Socials: the descriptions a video can start with on each
//! platform, and named lists of social links and of contribution links
//! (`social::posts`). A list's name is its code ({Socials_YT}); its links are
//! in the user's order, each in by default or optional (ticked for a video in
//! the Export window when wanted).

use super::social::posts::{Defaults, Group, Link, List, CODES};
use super::social::PLATFORMS;
use crate::gfx::Rect;
use crate::ui::textfield::TextField;
use crate::ui::{id_n, Icon, Ui};

/// A list's typing boxes.
#[derive(Default)]
struct GroupFields {
    name: TextField,
    open: bool,
    urls: Vec<TextField>,
}

/// The page's typing boxes and which entries are open.
#[derive(Default)]
pub struct SocialsPage {
    descs: Vec<(TextField, TextField, bool)>,
    groups: [Vec<GroupFields>; 2],
}

const EXAMPLE: &str = "Thanks for watching {Title}!\n\nIf you would like to watch more, consider subscribing and liking.\n\nFor more content from me, follow me on:\n{Socials_YT}\n\nTo support me:\n{Support}";

fn field(text: &str, max: usize, wrap: bool) -> TextField {
    let mut f = TextField { max, wrap, ..Default::default() };
    f.set(text);
    f
}

fn group_fields(g: &Group, open: bool) -> GroupFields {
    GroupFields { name: field(&g.name, 40, false), open, urls: g.links.iter().map(|k| field(&k.url, 500, false)).collect() }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Up,
    Down,
    Remove,
}

/// ^ v x at the right of `row`; the change clicked, and the x where they start.
fn row_buttons(ui: &mut Ui, base: usize, row: Rect, what: &str) -> (Option<Change>, i32) {
    let s = ui.s();
    let bw = 22 * s;
    let xr = Rect::new(row.right() - bw - 2 * s, row.y + 2 * s, bw, row.h - 4 * s);
    let dr = Rect::new(xr.x - bw - 4 * s, xr.y, bw, xr.h);
    let ur = Rect::new(dr.x - bw - 4 * s, xr.y, bw, xr.h);
    let mut change = None;
    for (j, (br, label, tip, c)) in [(ur, "^", "One place up", Change::Up), (dr, "v", "One place down", Change::Down), (xr, "x", "Remove", Change::Remove)].into_iter().enumerate() {
        if ui.button(id_n("ps-btn", base + j), br, label) {
            change = Some(c);
        }
        ui.tip(br, &format!("{tip}: {what}"));
    }
    (change, ur.x)
}

impl SocialsPage {
    /// The boxes follow the lists (new ones for a list that changed size).
    fn sync(&mut self, d: &Defaults) {
        if self.descs.len() != d.descriptions.len() {
            self.descs = d.descriptions.iter().map(|e| (field(&e.name, 60, false), field(&e.text, 5000, true), false)).collect();
        }
        for (k, l) in List::GROUPS.into_iter().enumerate() {
            let v = d.groups(l);
            if self.groups[k].len() != v.len() {
                self.groups[k] = v.iter().map(|g| group_fields(g, false)).collect();
            }
            for (f, g) in self.groups[k].iter_mut().zip(v) {
                if f.urls.len() != g.links.len() {
                    f.urls = g.links.iter().map(|x| field(&x.url, 500, false)).collect();
                }
            }
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect, y: &mut i32, d: &mut Defaults) {
        self.sync(d);
        let (th, s) = (ui.th, ui.s());
        let w = r.w - 10 * s;
        let intro = "What every video can start with in Export > Social uploading: pick a description for each platform there, tick the optional links, and change anything for that video.";
        ui.text_wrap(Rect::new(r.x + 4 * s, *y, w - 8 * s, 4 * ui.m.text_h()), intro, th.text_faint);
        *y += ui.wrap_h(w - 8 * s, intro) + 10 * s;
        self.descriptions(ui, r, y, d);
        for (k, l) in List::GROUPS.into_iter().enumerate() {
            self.lists(ui, r, y, d, k, l);
        }
    }

    fn descriptions(&mut self, ui: &mut Ui, r: Rect, y: &mut i32, d: &mut Defaults) {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let w = r.w - 10 * s;
        super::prefs_dialog::heading(ui, r, y, &format!("Descriptions ({})", d.descriptions.len()));
        let about = "As many as you like. Tick the platforms each is offered on (the first ticked is that platform's default). Codes in { } are filled in for each video: your lists by their names, and the ones under Codes.";
        let aw = w - 68 * s;
        ui.text_wrap(Rect::new(r.x + 4 * s, *y, aw, 4 * rh), about, th.text_faint);
        let cr = Rect::new(r.x + w - 60 * s, *y, 60 * s, 18 * s);
        ui.text_center(cr, "Codes", th.accent_hover);
        let mut tip = String::from("Codes, filled in for each video and platform:\n");
        for l in List::GROUPS {
            for g in d.groups(l).iter().filter(|g| !g.name.trim().is_empty()) {
                tip.push_str(&format!("{{{}}}: your list's links that are in\n", g.code()));
            }
        }
        for (c, v) in CODES {
            tip.push_str(&format!("{{{c}}}: {v}\n"));
        }
        tip.push_str("A line that is only a code with nothing for it is left out.");
        ui.tip(cr, &tip);
        *y += ui.wrap_h(aw, about) + 8 * s;
        let mut change = None;
        for i in 0..d.descriptions.len() {
            let base = 10_000 + i * 16;
            let row = Rect::new(r.x, *y, w, rh);
            ui.c.fill_round_rect(row, 4 * s, th.panel_alt);
            let open = self.descs[i].2;
            let ch = Rect::new(row.x + 2 * s, row.y + 4 * s, 18 * s, rh - 8 * s);
            if ui.icon_button(id_n("ps-open", base), ch, if open { Icon::ChevronDown } else { Icon::ChevronRight }, false) {
                self.descs[i].2 = !open;
            }
            ui.tip(ch, if open { "Close" } else { "Open: its text and platforms" });
            let (c, bx) = row_buttons(ui, base + 1, row, "this description");
            if c.is_some() {
                change = c.map(|c| (i, c));
            }
            let on = d.descriptions[i].on;
            let names: Vec<&str> = PLATFORMS.iter().enumerate().filter(|(p, _)| on & (1 << p) != 0).map(|(_, p)| p.0).collect();
            let summary = if names.is_empty() { "No platform".to_string() } else if names.len() == PLATFORMS.len() { "Every platform".to_string() } else { names.join(", ") };
            let sw = (ui.measure(&summary) + 10 * s).min(row.w / 3);
            let sr = Rect::new(bx - sw - 6 * s, row.y, sw, rh);
            ui.text_left(sr, &summary, if names.is_empty() { th.caution_text } else { th.text_dim });
            let nr = Rect::new(ch.right() + 6 * s, row.y + 2 * s, (sr.x - ch.right() - 14 * s).max(40 * s), rh - 4 * s);
            self.descs[i].0.ui(ui, nr, "Name (e.g. Main, Shorts)");
            *y += rh + 4 * s;
            if open {
                let x = r.x + 26 * s;
                let tr = Rect::new(x, *y, w - 30 * s, 170 * s);
                self.descs[i].1.area(ui, tr, EXAMPLE);
                *y += tr.h + 6 * s;
                let mut px = x;
                for (p, (name, _)) in PLATFORMS.iter().enumerate() {
                    let cw = ui.measure(name) + 30 * s;
                    let mut v = on & (1 << p) != 0;
                    let cr = Rect::new(px, *y, cw, rh);
                    if ui.checkbox(id_n("ps-tick", base + 5 + p), cr, name, &mut v) {
                        d.tick(i, p, v);
                    }
                    ui.tip(cr, &format!("Offered for {name} videos"));
                    px += cw + 8 * s;
                }
                *y += rh + 8 * s;
            }
            let e = &mut d.descriptions[i];
            e.name = self.descs[i].0.text.clone();
            e.text = self.descs[i].1.text.clone();
        }
        if let Some((i, c)) = change {
            match c {
                Change::Up if i > 0 => self.descs.swap(i, i - 1),
                Change::Down if i + 1 < self.descs.len() => self.descs.swap(i, i + 1),
                Change::Remove => {
                    self.descs.remove(i);
                    d.descriptions.remove(i);
                }
                _ => {}
            }
            if c != Change::Remove {
                d.shift(List::Descriptions, i, c == Change::Up);
            }
        }
        let add = "+ Add description";
        let ar = Rect::new(r.x, *y, ui.measure(add) + 24 * s, rh);
        if ui.button(id_n("ps-add", 0), ar, add) && d.descriptions.len() < 40 {
            d.add(List::Descriptions);
            self.descs.push((field("", 60, false), field("", 5000, true), true));
            if let Some(f) = self.descs.last_mut() {
                f.0.focused = true;
            }
        }
        *y += rh + 16 * s;
    }

    fn lists(&mut self, ui: &mut Ui, r: Rect, y: &mut i32, d: &mut Defaults, k: usize, l: List) {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let w = r.w - 10 * s;
        let (head, about, hint, add) = if l == List::Socials {
            ("Social links", "Lists of your social links. A list goes where a description has its name in { }: Socials_YT for {Socials_YT}. Order the links as they should show; untick \"In\" for one that is only added when you tick it for a video (Kick, say).", "List name (e.g. Socials_YT)", "+ Add social list")
        } else {
            ("Contributions", "Lists of where people can support you, used the same way: Support for {Support}.", "List name (e.g. Support)", "+ Add contribution list")
        };
        super::prefs_dialog::heading(ui, r, y, &format!("{head} ({})", d.groups(l).len()));
        ui.text_wrap(Rect::new(r.x + 4 * s, *y, w - 8 * s, 5 * rh), about, th.text_faint);
        *y += ui.wrap_h(w - 8 * s, about) + 8 * s;
        let mut change: Option<(usize, Change)> = None;
        let mut link_change: Option<(usize, usize, Change)> = None;
        let mut add_link = None;
        for g in 0..d.groups(l).len() {
            let base = 20_000 + k * 40_000 + g * 400;
            let row = Rect::new(r.x, *y, w, rh);
            ui.c.fill_round_rect(row, 4 * s, th.panel_alt);
            let open = self.groups[k][g].open;
            let ch = Rect::new(row.x + 2 * s, row.y + 4 * s, 18 * s, rh - 8 * s);
            if ui.icon_button(id_n("ps-open", base), ch, if open { Icon::ChevronDown } else { Icon::ChevronRight }, false) {
                self.groups[k][g].open = !open;
            }
            ui.tip(ch, if open { "Close" } else { "Open: its links" });
            let (c, bx) = row_buttons(ui, base + 1, row, "this list");
            if c.is_some() {
                change = c.map(|c| (g, c));
            }
            let gr = &d.groups(l)[g];
            let n = gr.links.len();
            let (summary, col) = if gr.name.trim().is_empty() { ("Give it a name to use it".to_string(), th.caution_text) } else { (format!("{{{}}}  ·  {n} link{}", gr.code(), if n == 1 { "" } else { "s" }), th.text_dim) };
            let sw = (ui.measure(&summary) + 10 * s).min(row.w / 2);
            let sr = Rect::new(bx - sw - 6 * s, row.y, sw, rh);
            ui.text_left(sr, &summary, col);
            let nr = Rect::new(ch.right() + 6 * s, row.y + 2 * s, (sr.x - ch.right() - 14 * s).max(40 * s), rh - 4 * s);
            self.groups[k][g].name.ui(ui, nr, hint);
            *y += rh + 4 * s;
            if open {
                let x = r.x + 26 * s;
                for i in 0..n {
                    let lrow = Rect::new(x, *y, w - 26 * s, rh);
                    let lb = base + 10 + i * 8;
                    let mut v = d.groups(l)[g].links[i].on;
                    let cr = Rect::new(x, *y, 44 * s, rh);
                    if ui.checkbox(id_n("ps-in", lb), cr, "In", &mut v) {
                        d.groups_mut(l)[g].links[i].on = v;
                    }
                    ui.tip(cr, "Ticked: in by default. Unticked: optional, added only when you tick it for a video in the Export window");
                    let (c, lbx) = row_buttons(ui, lb + 1, lrow, "this link");
                    if let Some(c) = c {
                        link_change = Some((g, i, c));
                    }
                    let ur = Rect::new(cr.right() + 6 * s, *y + 2 * s, (lbx - cr.right() - 12 * s).max(40 * s), rh - 4 * s);
                    self.groups[k][g].urls[i].ui(ui, ur, "https://...");
                    d.groups_mut(l)[g].links[i].url = self.groups[k][g].urls[i].text.clone();
                    *y += rh + 4 * s;
                }
                let al = "+ Add link";
                let ar = Rect::new(x, *y, ui.measure(al) + 24 * s, rh);
                if ui.button(id_n("ps-addlink", base), ar, al) && n < 40 {
                    add_link = Some(g);
                }
                *y += rh + 8 * s;
            }
            d.groups_mut(l)[g].name = self.groups[k][g].name.text.clone();
        }
        if let Some(g) = add_link {
            d.groups_mut(l)[g].links.push(Link { url: String::new(), on: true });
            let mut f = field("", 500, false);
            f.focused = true;
            self.groups[k][g].urls.push(f);
        }
        if let Some((g, i, c)) = link_change {
            let v = &mut self.groups[k][g].urls;
            match c {
                Change::Up if i > 0 => v.swap(i, i - 1),
                Change::Down if i + 1 < v.len() => v.swap(i, i + 1),
                Change::Remove => {
                    v.remove(i);
                    d.groups_mut(l)[g].links.remove(i);
                }
                _ => {}
            }
            if c != Change::Remove {
                d.shift_link(l, g, i, c == Change::Up);
            }
        }
        if let Some((g, c)) = change {
            let v = &mut self.groups[k];
            match c {
                Change::Up if g > 0 => v.swap(g, g - 1),
                Change::Down if g + 1 < v.len() => v.swap(g, g + 1),
                Change::Remove => {
                    v.remove(g);
                    d.groups_mut(l).remove(g);
                }
                _ => {}
            }
            if c != Change::Remove {
                d.shift(l, g, c == Change::Up);
            }
        }
        let ar = Rect::new(r.x, *y, ui.measure(add) + 24 * s, rh);
        if ui.button(id_n("ps-add", 1 + k), ar, add) && d.groups(l).len() < 40 {
            d.add(l);
            let mut f = group_fields(&Group::default(), true);
            f.name.focused = true;
            self.groups[k].push(f);
        }
        *y += rh + 16 * s;
    }
}

#[cfg(test)]
impl SocialsPage {
    /// Screenshots: the first social list open (TIEPHOID_SHOT_SOCIALS=desc: the first description).
    pub fn shot_open(&mut self, d: &Defaults) {
        self.sync(d);
        if std::env::var("TIEPHOID_SHOT_SOCIALS").is_ok_and(|v| v == "desc") {
            if let Some(f) = self.descs.first_mut() {
                f.2 = true;
            }
        } else if let Some(f) = self.groups[0].first_mut() {
            f.open = true;
        }
    }
}
