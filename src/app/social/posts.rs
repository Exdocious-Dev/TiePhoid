// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What goes with a video on each platform: the user's own defaults
//! (Preferences > Socials) and how they are filled in for one video.
//!
//! Three lists, each entry ticked for the platforms it is meant for:
//! descriptions (one per platform), social links and contribution links (as
//! many as wanted, in the user's order). A description holds codes in { },
//! like the Offices' name patterns: {Title}, {Chapters}, {Socials} and
//! {Contributions} are filled in for the platform it goes to, so a TikTok
//! link never ends up in a TikTok description.

use super::PLATFORMS;

/// Every platform ticked.
pub const ALL: u8 = (1 << PLATFORMS.len()) - 1;

/// The codes a description takes, with what each gives.
pub const CODES: [(&str, &str); 4] = [
    ("Title", "the video's title"),
    ("Chapters", "the chapter list from the timeline (YouTube only; added at the end on YouTube when the code isn't there)"),
    ("Socials", "your social links ticked for this platform, one a line"),
    ("Contributions", "your support links ticked for this platform, one a line"),
];

/// A description, or a link (its name and address).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// The description, or the link's address.
    pub text: String,
    /// The platforms it goes to (bit i: `PLATFORMS[i]`).
    pub on: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Descriptions,
    Socials,
    Contributions,
}

impl List {
    pub const ALL: [List; 3] = [List::Descriptions, List::Socials, List::Contributions];

    /// The key in the preferences file.
    fn key(self) -> &'static str {
        match self {
            List::Descriptions => "social.description",
            List::Socials => "social.link",
            List::Contributions => "social.contribution",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Defaults {
    pub descriptions: Vec<Entry>,
    pub socials: Vec<Entry>,
    pub contributions: Vec<Entry>,
}

impl Defaults {
    pub fn list(&self, l: List) -> &Vec<Entry> {
        match l {
            List::Descriptions => &self.descriptions,
            List::Socials => &self.socials,
            List::Contributions => &self.contributions,
        }
    }

    pub fn list_mut(&mut self, l: List) -> &mut Vec<Entry> {
        match l {
            List::Descriptions => &mut self.descriptions,
            List::Socials => &mut self.socials,
            List::Contributions => &mut self.contributions,
        }
    }

    /// Platform `p`'s description (there is at most one).
    pub fn description(&self, p: usize) -> Option<&Entry> {
        self.descriptions.iter().find(|e| e.on & (1 << p) != 0)
    }

    /// Ticks or unticks platform `p` on entry `i` of `l`. A platform has one
    /// description: ticking it on one takes it off the others.
    pub fn tick(&mut self, l: List, i: usize, p: usize, on: bool) {
        let bit = 1u8 << p;
        if l == List::Descriptions && on {
            for e in &mut self.descriptions {
                e.on &= !bit;
            }
        }
        if let Some(e) = self.list_mut(l).get_mut(i) {
            e.on = if on { e.on | bit } else { e.on & !bit };
        }
    }

    /// Entry `i` of `l` one place up (`up`) or down.
    pub fn shift(&mut self, l: List, i: usize, up: bool) {
        let v = self.list_mut(l);
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        if let Some(j) = j.filter(|j| *j < v.len() && i < v.len()) {
            v.swap(i, j);
        }
    }

    /// A new entry at the end of `l`, for the platforms that have none yet
    /// (descriptions) or for all of them (links); its index.
    pub fn add(&mut self, l: List) -> usize {
        let on = match l {
            List::Descriptions => (0..PLATFORMS.len()).filter(|p| self.description(*p).is_none()).fold(0, |a, p| a | 1 << p),
            _ => ALL,
        };
        let v = self.list_mut(l);
        v.push(Entry { name: String::new(), text: String::new(), on });
        v.len() - 1
    }

    /// Lines for the preferences file: (key, value).
    pub fn to_lines(&self) -> Vec<(&'static str, String)> {
        let mut out = Vec::new();
        for l in List::ALL {
            for e in self.list(l) {
                out.push((l.key(), format!("{}|{}|{}", e.on & ALL, escape(&e.name.replace('|', "/")), escape(&e.text))));
            }
        }
        out
    }

    /// A line of the preferences file; false when the key isn't one of these.
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        let Some(l) = List::ALL.into_iter().find(|l| l.key() == key) else { return false };
        let mut parts = value.splitn(3, '|');
        let (Some(on), Some(name), Some(text)) = (parts.next(), parts.next(), parts.next()) else { return true };
        let Ok(on) = on.trim().parse::<u8>() else { return true };
        let e = Entry { name: unescape(name), text: unescape(text), on: on & ALL };
        if l == List::Descriptions {
            // (One description a platform, also in a file changed by hand.)
            let taken = self.descriptions.iter().fold(0, |a, d| a | d.on);
            self.descriptions.push(Entry { on: e.on & !taken, ..e });
        } else {
            self.list_mut(l).push(e);
        }
        true
    }

    /// The links of `l` for platform `p`, one a line ("Name: address").
    pub fn links(&self, l: List, p: usize) -> String {
        let lines: Vec<String> = self
            .list(l)
            .iter()
            .filter(|e| e.on & (1 << p) != 0 && !e.text.trim().is_empty())
            .map(|e| if e.name.trim().is_empty() { e.text.trim().to_string() } else { format!("{}: {}", e.name.trim(), e.text.trim()) })
            .collect();
        lines.join("\n")
    }

    /// Platform `p`'s description for a video: its default with the codes
    /// filled in; `chapters` is the chapter list (used on YouTube only).
    pub fn fill(&self, p: usize, title: &str, chapters: &str) -> String {
        let chapters = if p == 0 { chapters.trim() } else { "" };
        let template = self.description(p).map_or("", |d| d.text.as_str());
        let mut text = fill_codes(template, |code| match code {
            "Title" => Some(title.trim().to_string()),
            "Chapters" => Some(chapters.to_string()),
            "Socials" => Some(self.links(List::Socials, p)),
            "Contributions" => Some(self.links(List::Contributions, p)),
            _ => None,
        });
        // YouTube finds chapters only in the description: they go at the end
        // when the description has no place for them.
        if !chapters.is_empty() && !template.contains("{Chapters}") {
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(chapters);
        }
        text
    }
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
        text: "Thank you for watching {Title}! If you enjoyed it, please like, subscribe and follow me on my socials below.\n\n{Socials}\n\nTo support me in a bigger way:\n\n{Contributions}\n\nThank you for watching, and never stop!".into(),
        on: ALL,
    });
    for (name, url, not) in [("YouTube", "https://youtube.com/@weekendtrips", 0), ("TikTok", "https://tiktok.com/@weekendtrips", 1), ("Instagram", "https://instagram.com/weekendtrips", 2)] {
        d.socials.push(Entry { name: name.into(), text: url.into(), on: ALL & !(1 << not) });
    }
    d.contributions.push(Entry { name: "Ko-fi".into(), text: "https://ko-fi.com/weekendtrips".into(), on: 1 | 1 << 3 });
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const YT: usize = 0;
    const TT: usize = 1;

    fn sample() -> Defaults {
        let mut d = Defaults::default();
        d.descriptions.push(Entry {
            name: "Main".into(),
            text: "Thanks for watching {Title}!\n\nFollow me:\n{Socials}\n\nSupport me here:\n{Contributions}\n\nNever stop".into(),
            on: ALL,
        });
        d.socials.push(Entry { name: "YouTube".into(), text: "https://youtube.com/@me".into(), on: ALL & !(1 << YT) });
        d.socials.push(Entry { name: "TikTok".into(), text: "https://tiktok.com/@me".into(), on: ALL & !(1 << TT) });
        d.contributions.push(Entry { name: "Ko-fi".into(), text: "https://ko-fi.com/me".into(), on: 1 << YT });
        d
    }

    #[test]
    fn each_platform_gets_only_its_own_links() {
        let d = sample();
        let yt = d.fill(YT, "Beach day", "");
        assert!(yt.contains("Thanks for watching Beach day!"), "{yt}");
        assert!(yt.contains("TikTok: https://tiktok.com/@me") && !yt.contains("youtube.com/@me"), "{yt}");
        assert!(yt.contains("Ko-fi: https://ko-fi.com/me"), "{yt}");
        let tt = d.fill(TT, "Beach day", "0:00 Intro\n0:30 Swim");
        assert!(tt.contains("YouTube: https://youtube.com/@me") && !tt.contains("tiktok.com/@me"), "{tt}");
        // No contributions for TikTok: the code's line goes, and no chapters there.
        assert!(!tt.contains("Ko-fi") && !tt.contains("Intro") && !tt.contains("{"), "{tt}");
        assert!(!tt.contains("\n\n\n"), "{tt}");
    }

    #[test]
    fn chapters_go_where_asked_or_at_the_end_on_youtube() {
        let mut d = sample();
        let c = "CHAPTERS:\n00:00 Intro\n00:30 Swim";
        assert!(d.fill(YT, "T", c).ends_with(c));
        d.descriptions[0].text = "Chapters:\n{Chapters}\nThe end".into();
        assert_eq!(d.fill(YT, "T", c), format!("Chapters:\n{c}\nThe end"));
        // Without a description, YouTube still gets its chapters.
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
    fn one_description_a_platform() {
        let mut d = sample();
        let i = d.add(List::Descriptions);
        assert_eq!(d.descriptions[i].on, 0, "every platform already has one");
        d.tick(List::Descriptions, i, TT, true);
        assert_eq!(d.description(TT).map(|e| e.text.as_str()), Some(""));
        assert_eq!(d.descriptions[0].on, ALL & !(1 << TT));
        // Links: as many a platform as wanted.
        let j = d.add(List::Socials);
        assert_eq!(d.socials[j].on, ALL);
        d.shift(List::Socials, j, true);
        assert_eq!(d.socials[1].on, ALL);
        d.shift(List::Socials, 0, true);
        d.shift(List::Socials, 9, false);
    }

    #[test]
    fn they_last_in_the_preferences_file() {
        let mut d = sample();
        d.descriptions[0].text.push_str("\nBack\\slash | pipe");
        d.socials[0].name = "A|B".into();
        let mut back = Defaults::default();
        for (k, v) in d.to_lines() {
            assert!(!v.contains('\n'));
            assert!(back.read(k, &v));
        }
        d.socials[0].name = "A/B".into();
        assert_eq!(back, d);
        assert!(!back.read("social.other", "1|a|b"));
        // A second description for a platform that has one keeps no platforms.
        assert!(back.read("social.description", &format!("{ALL}|Two|x")));
        assert_eq!(back.descriptions[1].on, 0);
    }
}
