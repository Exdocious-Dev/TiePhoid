// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What goes with a video on each platform: the user's own defaults
//! (Preferences > Socials) and how they are filled in for one video.
//!
//! Descriptions (as many as wanted, each offered on every platform; the
//! Export window picks one for each), and named lists of social links and of
//! contribution links. A list's name is its code: the list "Socials_YT" goes
//! where a description says {Socials_YT}, all its links in the user's order,
//! one a line (a different mix is a list of its own). Descriptions also take
//! {Title}, {Chapters} and the Offices' codes ({S#E#}, {Season}, {Episode}, ...).

use super::PLATFORMS;

/// Every platform ticked.
pub const ALL: u8 = (1 << PLATFORMS.len()) - 1;

/// The codes a description takes besides the lists' own, with what each gives.
pub const CODES: [(&str, &str); 9] = [
    ("Title", "the video's title"),
    ("Chapters", "the chapter list from the timeline's chapter markers (YouTube only; only where this code is)"),
    ("S#E#", "the episode's code from its office (S1E3, or E3 without seasons)"),
    ("Season", "the office season"),
    ("Episode", "the episode number"),
    ("Office", "the office's name"),
    ("Date", "today (2026-12-23)"),
    ("Year / {Month} / {Day} / {Hour} / {Minute} / {Time}", "parts of today's date and the time now"),
    ("Socials / {Contributions}", "every list of that kind, their links together"),
];

/// A description: its name and text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub text: String,
}

/// A link in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub url: String,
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

    /// The description a platform starts with: the first one.
    pub fn default_description(&self) -> Option<usize> {
        (!self.descriptions.is_empty()).then_some(0)
    }

    /// Every description, in order: (place, name).
    pub fn description_choices(&self) -> Vec<(usize, String)> {
        let name = |i: usize, e: &Entry| if e.name.trim().is_empty() { format!("Description {}", i + 1) } else { e.name.trim().to_string() };
        self.descriptions.iter().enumerate().map(|(i, e)| (i, name(i, e))).collect()
    }

    /// The codes offered for putting in a description: the lists' own
    /// ({Socials_YT}), then the others ({Title}, ...).
    pub fn insert_codes(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for l in List::GROUPS {
            for g in self.groups(l).iter().filter(|g| !g.name.trim().is_empty()) {
                let c = format!("{{{}}}", g.code());
                if !v.contains(&c) {
                    v.push(c);
                }
            }
        }
        v.extend(CODES.iter().filter(|(c, _)| !c.contains('/')).map(|(c, _)| format!("{{{c}}}")));
        v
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

    /// A new entry at the end of `l` (a description, or an empty list); its place.
    pub fn add(&mut self, l: List) -> usize {
        if l == List::Descriptions {
            self.descriptions.push(Entry::default());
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
            // (The first number was the platforms it was ticked for: kept so
            // older copies still read the file.)
            out.push(("social.description", format!("{ALL}|{}|{}", escape(&e.name.replace('|', "/")), escape(&e.text))));
        }
        for l in List::GROUPS {
            for g in self.groups(l) {
                let kind = if l == List::Socials { "s" } else { "c" };
                out.push(("social.list", format!("{kind}|{}", escape(&g.name))));
                for k in &g.links {
                    out.push(("social.url", format!("{kind}|1|{}", escape(&k.url))));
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
                    if on.trim().parse::<u8>().is_ok() {
                        self.descriptions.push(Entry { name: unescape(name), text: unescape(text) });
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
                if let (Some(kind), Some(_), Some(url)) = (parts.next(), parts.next(), parts.next()) {
                    let l = if kind.trim() == "c" { List::Contributions } else { List::Socials };
                    if let Some(g) = self.groups_mut(l).last_mut() {
                        g.links.push(Link { url: unescape(url) });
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
                        g.links.push(Link { url: unescape(url) });
                    }
                }
            }
            _ => return false,
        }
        true
    }

    /// A list's links, one a line.
    fn list_text(&self, l: List, g: usize) -> Vec<String> {
        let Some(gr) = self.groups(l).get(g) else { return Vec::new() };
        gr.links.iter().filter(|x| !x.url.trim().is_empty()).map(|x| x.url.trim().to_string()).collect()
    }

    /// Description `desc`'s text (None: the first; one that isn't there: empty).
    pub fn template(&self, desc: Option<usize>) -> String {
        desc.or_else(|| self.default_description()).and_then(|i| self.descriptions.get(i)).map_or(String::new(), |d| d.text.clone())
    }

    /// Description `desc` (None: the first) for a video on platform `p`, its
    /// codes filled in: `chapters` (YouTube only, where {Chapters} is), and
    /// `other` for the rest (the Offices' codes); unknown codes stay.
    #[cfg(test)]
    pub fn fill_from(&self, desc: Option<usize>, p: usize, title: &str, chapters: &str, other: &dyn Fn(&str) -> Option<String>) -> String {
        let chapters = if p == 0 { chapters.trim() } else { "" };
        self.fill_text(&self.template(desc), title, chapters, other)
    }

    /// A code's value for a video titled `title` (None: not a code).
    pub fn value(&self, code: &str, title: &str, chapters: &str, other: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        if code.eq_ignore_ascii_case("Title") {
            return Some(title.trim().to_string());
        }
        if code.eq_ignore_ascii_case("Chapters") {
            return Some(chapters.trim().to_string());
        }
        // A list by its name; {Socials} / {Contributions} (when no list is
        // called that): every list of the kind.
        for l in List::GROUPS {
            if let Some(g) = self.groups(l).iter().position(|g| !g.name.trim().is_empty() && g.code().eq_ignore_ascii_case(code)) {
                return Some(self.list_text(l, g).join("\n"));
            }
        }
        for l in List::GROUPS {
            if code.eq_ignore_ascii_case(if l == List::Socials { "Socials" } else { "Contributions" }) {
                let mut lines: Vec<String> = Vec::new();
                for g in 0..self.groups(l).len() {
                    for x in self.list_text(l, g) {
                        if !lines.contains(&x) {
                            lines.push(x);
                        }
                    }
                }
                return Some(lines.join("\n"));
            }
        }
        other(code)
    }

    /// `template`'s codes filled in (see `fill_from`).
    pub fn fill_text(&self, template: &str, title: &str, chapters: &str, other: &dyn Fn(&str) -> Option<String>) -> String {
        fill_codes(template, |code| self.value(code, title, chapters, other))
    }

    /// `template` filled in line by line, each line with the code it came
    /// from (for showing what goes where).
    pub fn lines(&self, template: &str, title: &str, chapters: &str, other: &dyn Fn(&str) -> Option<String>) -> Vec<Line> {
        collapse(fill_lines(template, |code| self.value(code, title, chapters, other)))
    }

    /// Platform `p`'s default description, codes filled in (no office codes).
    #[cfg(test)]
    pub fn fill(&self, p: usize, title: &str, chapters: &str) -> String {
        self.fill_from(None, p, title, chapters, &|_| None)
    }
}

/// A line of a filled-in description: its words, and the codes it came from
/// when it was a line of only codes (None: words typed, any code in them
/// filled in). `empty`: such a line with nothing for it (left out when posted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub code: Option<String>,
    pub empty: bool,
}

/// `template` filled in line by line (`value` gives None for a code it
/// doesn't know, which stays as it is).
pub fn fill_lines(template: &str, value: impl Fn(&str) -> Option<String>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    for line in template.replace("\r\n", "\n").split('\n') {
        let mut filled = String::new();
        let mut codes: Vec<String> = Vec::new();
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
                    codes.push(format!("{{{code}}}"));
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
        let code = (had_code && only_codes).then(|| codes.join(" "));
        if code.is_some() && filled.trim().is_empty() {
            out.push(Line { text: String::new(), code, empty: true });
            continue;
        }
        for l in filled.split('\n') {
            out.push(Line { text: l.trim_end().to_string(), code: code.clone(), empty: false });
        }
    }
    out
}

/// No empty lines at either end, and at most one between paragraphs (a line
/// with nothing for its code is not an empty line here).
pub fn collapse(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut blank = false;
    for l in lines {
        if !l.empty && l.text.trim().is_empty() {
            blank = !out.is_empty();
            continue;
        }
        if blank {
            out.push(Line { text: String::new(), code: None, empty: false });
            blank = false;
        }
        out.push(l);
    }
    out
}

/// Fills the {codes} in `template` (`value` gives None for a code it doesn't
/// know, which stays as it is). A line that was only codes and came out empty
/// goes, and so does a run of more than one empty line that leaves.
pub fn fill_codes(template: &str, value: impl Fn(&str) -> Option<String>) -> String {
    let lines: Vec<Line> = fill_lines(template, value).into_iter().filter(|l| !l.empty).collect();
    collapse(lines).into_iter().map(|l| l.text).collect::<Vec<_>>().join("\n")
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
    });
    let links = |v: &[&str]| v.iter().map(|u| Link { url: (*u).into() }).collect();
    d.socials.push(Group { name: "Socials_YT".into(), links: links(&["https://tiktok.com/@weekendtrips", "https://facebook.com/weekendtrips", "https://instagram.com/weekendtrips"]) });
    d.socials.push(Group { name: "Socials_Shorts".into(), links: links(&["https://youtube.com/@weekendtrips", "https://kick.com/weekendtrips"]) });
    d.contributions.push(Group { name: "Support".into(), links: links(&["https://ko-fi.com/weekendtrips"]) });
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
        assert!(!yt.contains("kick.com"), "only the list it names: {yt}");
        assert!(yt.contains("https://ko-fi.com/weekendtrips"), "{yt}");
        assert_eq!(d.insert_codes()[..3], ["{Socials_YT}".to_string(), "{Socials_Shorts}".into(), "{Support}".into()]);
        assert!(d.insert_codes().contains(&"{Title}".to_string()));
    }

    #[test]
    fn office_codes_old_codes_and_the_description_picked() {
        let mut d = example();
        d.descriptions.push(Entry { name: "Short".into(), text: "{S#E#}: {Title}\n{Socials}\n{Nope}".into() });
        let other = |c: &str| (c == "S#E#").then(|| "S1E3".to_string());
        let t = d.fill_from(Some(1), TT, "Swim", "", &other);
        // {Socials}: every social list's links, each once.
        assert!(t.starts_with("S1E3: Swim\nhttps://tiktok.com/@weekendtrips") && t.contains("youtube.com/@weekendtrips") && t.ends_with("{Nope}"), "{t}");
        assert_eq!(d.default_description(), Some(0), "the first is where each platform starts");
        assert_eq!(d.description_choices().len(), 2);
    }

    #[test]
    fn chapters_go_only_where_asked() {
        let mut d = example();
        let c = "CHAPTERS:\n00:00 Intro\n00:30 Swim";
        assert!(!d.fill(YT, "T", c).contains("CHAPTERS"), "not added by themselves");
        d.descriptions[0].text = "Chapters:\n{Chapters}\nThe end".into();
        assert_eq!(d.fill(YT, "T", c), format!("Chapters:\n{c}\nThe end"));
        assert_eq!(d.fill(TT, "T", c), "Chapters:\nThe end", "YouTube only");
        assert_eq!(Defaults::default().fill(YT, "T", c), "");
    }

    #[test]
    fn each_line_says_which_code_it_came_from() {
        let d = example();
        let lines = d.lines("Hi {Title}\n\n\n{Socials_YT}\n{Chapters}\nBye", "Swim", "", &|_| None);
        let shown: Vec<(&str, Option<&str>, bool)> = lines.iter().map(|l| (l.text.as_str(), l.code.as_deref(), l.empty)).collect();
        assert_eq!(shown[0], ("Hi Swim", None, false));
        assert_eq!(shown[1], ("", None, false), "one empty line kept");
        assert_eq!(shown[2], ("https://tiktok.com/@weekendtrips", Some("{Socials_YT}"), false));
        assert_eq!(shown[5], ("", Some("{Chapters}"), true), "nothing for it: shown, not posted");
        assert_eq!(shown[6], ("Bye", None, false));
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
        // (A link once optional, from a file of before: an ordinary one now.)
        let mut opt = Defaults::default();
        assert!(opt.read("social.list", "s|A") && opt.read("social.url", "s|0|https://kick.com/me"));
        assert_eq!(opt.socials[0].links[0].url, "https://kick.com/me");
        assert_eq!((old.socials.len(), old.socials[0].name.as_str(), old.socials[0].links.len()), (1, "Socials", 2));
        assert_eq!(old.contributions[0].name, "Contributions");
        old.descriptions.push(Entry { name: String::new(), text: "{Socials}".into() });
        assert_eq!(old.fill(TT, "", ""), "https://tiktok.com/@me\nhttps://kick.com/me");
        // Order: lists and links move.
        let mut e = example();
        e.shift_link(List::Socials, 0, 2, true);
        assert_eq!(e.socials[0].links[1].url, "https://instagram.com/weekendtrips");
        e.shift(List::Socials, 1, true);
        assert_eq!(e.socials[0].name, "Socials_Shorts");
        e.shift(List::Socials, 9, false);
    }
}
