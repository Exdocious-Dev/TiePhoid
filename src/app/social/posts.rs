// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What goes with a video on each platform: the user's own defaults
//! (Preferences > Socials) and how they are filled in for one video.
//!
//! Descriptions (as many as wanted, each ticked for the platforms it is
//! offered on; the first ticked is a platform's default), and named lists of
//! social links and of contribution links. A list's name is its code: the
//! list "Socials_YT" goes where a description says {Socials_YT}, its links in
//! the user's order, one a line. A link can be optional (left out unless it is
//! ticked for a video in the Export window). Descriptions also take {Title},
//! {Chapters} and the Offices' codes ({S#E#}, {Season}, {Episode}, ...).

use std::collections::BTreeSet;

use super::PLATFORMS;

/// Every platform ticked.
pub const ALL: u8 = (1 << PLATFORMS.len()) - 1;

/// The codes a description takes besides the lists' own, with what each gives.
pub const CODES: [(&str, &str); 8] = [
    ("Title", "the video's title"),
    ("Chapters", "the chapter list from the timeline (YouTube only; added at the end on YouTube when the code isn't there)"),
    ("S#E#", "the episode's code from its office (S1E3, or E3 without seasons)"),
    ("Season", "the office season"),
    ("Episode", "the episode number"),
    ("Office", "the office's name"),
    ("Date", "today (2026-12-23)"),
    ("Socials / {Contributions}", "every list of that kind, its links that are in"),
];

/// A description: its name, text and the platforms it is offered on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub text: String,
    /// The platforms it is offered on (bit i: `PLATFORMS[i]`).
    pub on: u8,
}

/// A link in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    /// In by default (false: optional, ticked for a video when wanted).
    pub on: bool,
}

/// A named list of links ({its name} in a description).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Group {
    pub name: String,
    pub links: Vec<Link>,
}

impl Group {
    /// The code it is used by: its name, spaces as _.
    pub fn code(&self) -> String {
        code_of(&self.name)
    }
}

/// A name as a code: trimmed, spaces as _.
pub fn code_of(name: &str) -> String {
    name.trim().split_whitespace().collect::<Vec<_>>().join("_")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum List {
    Descriptions,
    Socials,
    Contributions,
}

impl List {
    pub const GROUPS: [List; 2] = [List::Socials, List::Contributions];
}

/// Links flipped from their default for one video: (list, list's place, link's place).
pub type Flipped = BTreeSet<(List, usize, usize)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Defaults {
    pub descriptions: Vec<Entry>,
    pub socials: Vec<Group>,
    pub contributions: Vec<Group>,
}

impl Defaults {
    pub fn groups(&self, l: List) -> &Vec<Group> {
        if l == List::Contributions { &self.contributions } else { &self.socials }
    }

    pub fn groups_mut(&mut self, l: List) -> &mut Vec<Group> {
        if l == List::Contributions { &mut self.contributions } else { &mut self.socials }
    }

    /// How many entries `l` has (descriptions, or lists).
    pub fn len(&self, l: List) -> usize {
        if l == List::Descriptions { self.descriptions.len() } else { self.groups(l).len() }
    }

    /// Platform `p`'s default description: the first one offered on it.
    pub fn default_description(&self, p: usize) -> Option<usize> {
        self.descriptions.iter().position(|e| e.on & (1 << p) != 0)
    }

    /// The descriptions offered on platform `p` first, then the others: (place, name).
    pub fn description_choices(&self, p: usize) -> Vec<(usize, String)> {
        let name = |i: usize, e: &Entry| if e.name.trim().is_empty() { format!("Description {}", i + 1) } else { e.name.trim().to_string() };
        let mine = self.descriptions.iter().enumerate().filter(|(_, e)| e.on & (1 << p) != 0);
        let others = self.descriptions.iter().enumerate().filter(|(_, e)| e.on & (1 << p) == 0);
        mine.chain(others).map(|(i, e)| (i, name(i, e))).collect()
    }

    /// Ticks or unticks platform `p` on description `i`.
    pub fn tick(&mut self, i: usize, p: usize, on: bool) {
        let bit = 1u8 << p;
        if let Some(e) = self.descriptions.get_mut(i) {
            e.on = if on { e.on | bit } else { e.on & !bit };
        }
    }

    /// Entry `i` of `l` one place up (`up`) or down.
    pub fn shift(&mut self, l: List, i: usize, up: bool) {
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        let n = self.len(l);
        let Some(j) = j.filter(|j| *j < n && i < n) else { return };
        if l == List::Descriptions {
            self.descriptions.swap(i, j);
        } else {
            self.groups_mut(l).swap(i, j);
        }
    }

    /// Link `k` of list `g` in `l` one place up or down.
    pub fn shift_link(&mut self, l: List, g: usize, k: usize, up: bool) {
        let Some(v) = self.groups_mut(l).get_mut(g).map(|g| &mut g.links) else { return };
        let j = if up { k.checked_sub(1) } else { Some(k + 1) };
        if let Some(j) = j.filter(|j| *j < v.len() && k < v.len()) {
            v.swap(k, j);
        }
    }

    /// A new entry at the end of `l` (a description for every platform that has
    /// none yet, or an empty list); its place.
    pub fn add(&mut self, l: List) -> usize {
        if l == List::Descriptions {
            let on = (0..PLATFORMS.len()).filter(|p| self.default_description(*p).is_none()).fold(0, |a, p| a | 1 << p);
            self.descriptions.push(Entry { name: String::new(), text: String::new(), on });
            return self.descriptions.len() - 1;
        }
        let v = self.groups_mut(l);
        v.push(Group::default());
        v.len() - 1
    }

    /// Lines for the preferences file: (key, value). A list's links follow its line.
    pub fn to_lines(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        for e in &self.descriptions {
            out.push(("social.description", format!("{}|{}|{}", e.on & ALL, escape(&e.name.replace('|', "/")), escape(&e.text))));
        }
        for l in List::GROUPS {
            for g in self.groups(l) {
                let kind = if l == List::Socials { "s" } else { "c" };
                out.push(("social.list", format!("{kind}|{}", escape(&g.name))));
                for k in &g.links {
                    out.push(("social.url", format!("{kind}|{}|{}", u8::from(k.on), escape(&k.url))));
                }
            }
        }
        out
    }

    /// A line of the preferences file; false when the key isn't one of these.
    /// (Files from before the lists: each old link joins a list named
    /// Socials or Contributions, so {Socials} still gives them.)
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        match key {
            "social.description" => {
                let mut parts = value.splitn(3, '|');
                if let (Some(on), Some(name), Some(text)) = (parts.next(), parts.next(), parts.next()) {
                    if let Ok(on) = on.trim().parse::<u8>() {
                        self.descriptions.push(Entry { name: unescape(name), text: unescape(text), on: on & ALL });
                    }
                }
            }
            "social.list" => {
                if let Some((kind, name)) = value.split_once('|') {
                    let l = if kind.trim() == "c" { List::Contributions } else { List::Socials };
                    self.groups_mut(l).push(Group { name: unescape(name), links: Vec::new() });
                }
            }
            "social.url" => {
                // (Into the last list of its kind read.)
                let mut parts = value.splitn(3, '|');
                if let (Some(kind), Some(on), Some(url)) = (parts.next(), parts.next(), parts.next()) {
                    let l = if kind.trim() == "c" { List::Contributions } else { List::Socials };
                    if let Some(g) = self.groups_mut(l).last_mut() {
                        g.links.push(Link { url: unescape(url), on: on.trim() != "0" });
                    }
                }
            }
            "social.link" | "social.contribution" => {
                let l = if key == "social.link" { List::Socials } else { List::Contributions };
                let mut parts = value.splitn(3, '|');
                if let (Some(_), Some(_), Some(url)) = (parts.next(), parts.next(), parts.next()) {
                    let name = if l == List::Socials { "Socials" } else { "Contributions" };
                    let v = self.groups_mut(l);
                    if !v.iter().any(|g| g.name == name) {
                        v.push(Group { name: name.into(), links: Vec::new() });
                    }
                    if let Some(g) = v.iter_mut().find(|g| g.name == name) {
                        g.links.push(Link { url: unescape(url), on: true });
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// The lists a template uses (by their codes), in the order they come.
    pub fn lists_in(&self, template: &str) -> Vec<(List, usize)> {
        let mut out = Vec::new();
        for code in codes_in(template) {
            for l in List::GROUPS {
                for (g, gr) in self.groups(l).iter().enumerate() {
                    let all = code.eq_ignore_ascii_case(if l == List::Socials { "Socials" } else { "Contributions" }) && !self.has_list(&code);
                    if (all || gr.code().eq_ignore_ascii_case(&code)) && !gr.name.trim().is_empty() && !out.contains(&(l, g)) {
                        out.push((l, g));
                    }
                }
            }
        }
        out
    }

    /// A list goes by this code.
    fn has_list(&self, code: &str) -> bool {
        List::GROUPS.iter().any(|l| self.groups(*l).iter().any(|g| !g.name.trim().is_empty() && g.code().eq_ignore_ascii_case(code)))
    }

    /// A list's links that are in for this video, one a line.
    fn list_text(&self, l: List, g: usize, flipped: &Flipped) -> Vec<String> {
        let Some(gr) = self.groups(l).get(g) else { return Vec::new() };
        gr.links.iter().enumerate().filter(|(k, x)| x.on != flipped.contains(&(l, g, *k)) && !x.url.trim().is_empty()).map(|(_, x)| x.url.trim().to_string()).collect()
    }

    /// A link is in for this video.
    pub fn link_in(&self, l: List, g: usize, k: usize, flipped: &Flipped) -> bool {
        self.groups(l).get(g).and_then(|gr| gr.links.get(k)).is_some_and(|x| x.on != flipped.contains(&(l, g, k)))
    }

    /// Description `desc` (None: platform `p`'s default) for a video, its codes
    /// filled in: `chapters` (used on YouTube only), the links flipped for it,
    /// and `other` for the rest (the Offices' codes); unknown codes stay.
    pub fn fill_from(&self, desc: Option<usize>, p: usize, title: &str, chapters: &str, flipped: &Flipped, other: &dyn Fn(&str) -> Option<String>) -> String {
        let chapters = if p == 0 { chapters.trim() } else { "" };
        let template = desc.or_else(|| self.default_description(p)).and_then(|i| self.descriptions.get(i)).map_or("", |d| d.text.as_str());
        let mut text = fill_codes(template, |code| {
            if code.eq_ignore_ascii_case("Title") {
                return Some(title.trim().to_string());
            }
            if code.eq_ignore_ascii_case("Chapters") {
                return Some(chapters.to_string());
            }
            // A list by its name; {Socials} / {Contributions} (when no list is
            // called that): every list of the kind.
            for l in List::GROUPS {
                if let Some(g) = self.groups(l).iter().position(|g| !g.name.trim().is_empty() && g.code().eq_ignore_ascii_case(code)) {
                    return Some(self.list_text(l, g, flipped).join("\n"));
                }
            }
            for l in List::GROUPS {
                if code.eq_ignore_ascii_case(if l == List::Socials { "Socials" } else { "Contributions" }) {
                    let mut lines: Vec<String> = Vec::new();
                    for g in 0..self.groups(l).len() {
                        for x in self.list_text(l, g, flipped) {
                            if !lines.contains(&x) {
                                lines.push(x);
                            }
                        }
                    }
                    return Some(lines.join("\n"));
                }
            }
            other(code)
        });
        // YouTube finds chapters only in the description: they go at the end
        // when the description has no place for them.
        if !chapters.is_empty() && !template.to_ascii_lowercase().contains("{chapters}") {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(chapters);
        }
        text
    }

    /// Platform `p`'s default description, codes filled in (no office codes).
    #[cfg(test)]
    pub fn fill(&self, p: usize, title: &str, chapters: &str) -> String {
        self.fill_from(None, p, title, chapters, &Flipped::new(), &|_| None)
    }
}

/// The codes in a template, in order.
pub fn codes_in(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        let Some(j) = rest[i..].find('}') else { break };
        out.push(rest[i + 1..i + j].trim().to_string());
        rest = &rest[i + j + 1..];
    }
    out
}

/// Fills the {codes} in `template` (`value` gives None for a code it doesn't
/// know, which stays as it is). A line that was only codes and came out empty
/// goes, and so does a run of more than one empty line that leaves.
pub fn fill_codes(template: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let mut out: Vec<String> = Vec::new();
    for line in template.replace("\r\n", "\n").split('\n') {
        let mut filled = String::new();
        let (mut rest, mut had_code, mut only_codes) = (line, false, true);
        while let Some(i) = rest.find('{') {
            let Some(j) = rest[i..].find('}') else { break };
            let before = &rest[..i];
            only_codes &= before.trim().is_empty();
            filled.push_str(before);
            let code = &rest[i + 1..i + j];
            match value(code) {
                Some(v) => {
                    had_code = true;
                    filled.push_str(&v);
                }
                None => {
                    only_codes = false;
                    filled.push_str(&rest[i..=i + j]);
                }
            }
            rest = &rest[i + j + 1..];
        }
        only_codes &= rest.trim().is_empty();
        filled.push_str(rest);
        if had_code && only_codes && filled.trim().is_empty() {
            continue;
        }
        out.push(filled.trim_end().to_string());
    }
    // No empty lines at either end, and at most one between paragraphs.
    let mut text = String::new();
    let mut blank = false;
    for l in out {
        if l.trim().is_empty() {
            blank = !text.is_empty();
            continue;
        }
        if blank {
            text.push('\n');
            blank = false;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&l);
    }
    text
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace("\r\n", "\n").replace('\n', "\\n")
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// The example in the screenshots and tests (the user's own, in Preferences > Socials, starts empty).
#[cfg(test)]
pub fn example() -> Defaults {
    let mut d = Defaults::default();
    d.descriptions.push(Entry {
        name: "Main".into(),
        text: "Thanks for watching {Title}!\n\nIf you would like to watch more, consider subscribing and liking.\n\nFor more content from me, follow me on:\n{Socials_YT}\n\nTo support me in a bigger way:\n{Support}\n\nNever stop!".into(),
        on: ALL,
    });
    let links = |v: &[(&str, bool)]| v.iter().map(|(u, on)| Link { url: (*u).into(), on: *on }).collect();
    d.socials.push(Group { name: "Socials_YT".into(), links: links(&[("https://tiktok.com/@weekendtrips", true), ("https://facebook.com/weekendtrips", true), ("https://instagram.com/weekendtrips", true), ("https://kick.com/weekendtrips", false)]) });
    d.socials.push(Group { name: "Socials_Shorts".into(), links: links(&[("https://youtube.com/@weekendtrips", true)]) });
    d.contributions.push(Group { name: "Support".into(), links: links(&[("https://ko-fi.com/weekendtrips", true), ("https://patreon.com/weekendtrips", false)]) });
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const YT: usize = 0;
    const TT: usize = 1;

    #[test]
    fn a_list_goes_where_its_code_is() {
        let d = example();
        let yt = d.fill(YT, "Beach day", "");
        assert!(yt.contains("Thanks for watching Beach day!"), "{yt}");
        assert!(yt.contains("follow me on:\nhttps://tiktok.com/@weekendtrips\nhttps://facebook.com/weekendtrips\nhttps://instagram.com/weekendtrips\n\n"), "{yt}");
        assert!(!yt.contains("kick.com") && !yt.contains("patreon"), "optional links stay out: {yt}");
        assert!(yt.contains("https://ko-fi.com/weekendtrips"), "{yt}");
        // Ticked for this video: an optional link goes in, a usual one can stay out.
        let flipped: Flipped = [(List::Socials, 0, 3), (List::Socials, 0, 1)].into_iter().collect();
        let t = d.fill_from(None, YT, "T", "", &flipped, &|_| None);
        assert!(t.contains("instagram.com/weekendtrips\nhttps://kick.com") && !t.contains("facebook"), "{t}");
        assert_eq!(d.lists_in(&d.descriptions[0].text), vec![(List::Socials, 0), (List::Contributions, 0)]);
    }

    #[test]
    fn office_codes_old_codes_and_the_description_picked() {
        let mut d = example();
        d.descriptions.push(Entry { name: "Short".into(), text: "{S#E#}: {Title}\n{Socials}\n{Nope}".into(), on: 1 << TT });
        let other = |c: &str| (c == "S#E#").then(|| "S1E3".to_string());
        let t = d.fill_from(Some(1), TT, "Swim", "", &Flipped::new(), &other);
        // {Socials}: every social list's links that are in, each once.
        assert!(t.starts_with("S1E3: Swim\nhttps://tiktok.com/@weekendtrips") && t.contains("youtube.com/@weekendtrips") && t.ends_with("{Nope}"), "{t}");
        assert_eq!(d.description_choices(TT).first().map(|c| c.0), Some(0), "the first offered on TikTok is its default");
        assert_eq!(d.description_choices(TT).len(), 2);
    }

    #[test]
    fn chapters_go_where_asked_or_at_the_end_on_youtube() {
        let mut d = example();
        let c = "CHAPTERS:\n00:00 Intro\n00:30 Swim";
        assert!(d.fill(YT, "T", c).ends_with(c));
        d.descriptions[0].text = "Chapters:\n{Chapters}\nThe end".into();
        assert_eq!(d.fill(YT, "T", c), format!("Chapters:\n{c}\nThe end"));
        let none = Defaults::default();
        assert_eq!(none.fill(YT, "T", c), c);
        assert_eq!(none.fill(TT, "T", c), "");
    }

    #[test]
    fn unknown_codes_and_text_stay() {
        assert_eq!(fill_codes("A {Nope} b\n  {Socials}  \n\n\nEnd", |c| (c == "Socials").then(String::new)), "A {Nope} b\n\nEnd");
        assert_eq!(fill_codes("Hi {Title}", |_| Some(String::new())), "Hi");
        assert_eq!(fill_codes("{unclosed", |_| Some("x".into())), "{unclosed");
    }

    #[test]
    fn they_last_in_the_preferences_file_and_old_links_join_a_list() {
        let mut d = example();
        d.descriptions[0].text.push_str("\nBack\\slash | pipe");
        d.descriptions[0].name = "A|B".into();
        let mut back = Defaults::default();
        for (k, v) in d.to_lines() {
            assert!(!v.contains('\n'));
            assert!(back.read(k, &v));
        }
        d.descriptions[0].name = "A/B".into();
        assert_eq!(back, d);
        assert!(!back.read("social.other", "1|a|b"));
        let mut old = Defaults::default();
        old.read("social.link", "15|TikTok|https://tiktok.com/@me");
        old.read("social.link", "15|Kick|https://kick.com/me");
        old.read("social.contribution", "1|Ko-fi|https://ko-fi.com/me");
        assert_eq!((old.socials.len(), old.socials[0].name.as_str(), old.socials[0].links.len()), (1, "Socials", 2));
        assert_eq!(old.contributions[0].name, "Contributions");
        old.descriptions.push(Entry { name: String::new(), text: "{Socials}".into(), on: ALL });
        assert_eq!(old.fill(TT, "", ""), "https://tiktok.com/@me\nhttps://kick.com/me");
        // Order: lists and links move.
        let mut e = example();
        e.shift_link(List::Socials, 0, 3, true);
        assert_eq!(e.socials[0].links[2].url, "https://kick.com/weekendtrips");
        e.shift(List::Socials, 1, true);
        assert_eq!(e.socials[0].name, "Socials_Shorts");
        e.shift(List::Socials, 9, false);
    }
}
