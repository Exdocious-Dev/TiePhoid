// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Posting by hand: each platform has a page in Social uploading with its
//! title, description (from Preferences > Socials, codes filled in) and tags.
//! One button makes the video in each shape the ticked platforms need and a
//! post file beside it with everything to paste on each platform's own
//! upload page, which a button then opens. Nothing goes online by itself.

use super::*;
use crate::app::social::{self, posts::Defaults, Facts, Level, PLATFORMS};

mod post_doc;
use crate::platform::secrets::open_browser;

/// A setting chosen for a platform in Tiephoid (written into the post file).
pub(super) enum Field {
    /// One of a few choices; the first is where it starts.
    Pick(&'static str, &'static [&'static str]),
    /// On or off, and where it starts.
    Tick(&'static str, bool),
    /// Words (may stay empty), with a hint.
    Text(&'static str, &'static str),
}

/// A platform's own upload page, what is set for it in Tiephoid, and what
/// can only be done there.
pub(super) struct Site {
    pub url: &'static str,
    pub fields: &'static [Field],
    pub there: &'static [&'static str],
}

const SCHEDULE: Field = Field::Text("Schedule", "2027-01-05 18:00, or empty: post now");
const AI: Field = Field::Tick("AI-generated label", false);

pub(super) const SITES: [Site; 4] = [
    Site {
        url: "https://studio.youtube.com",
        fields: &[
            Field::Pick("Visibility", &["Private", "Unlisted", "Public", "Scheduled"]),
            SCHEDULE,
            Field::Pick("Audience", &["Answer on YouTube", "Made for kids", "Not made for kids"]),
            Field::Pick("Altered content", &["No", "Yes"]),
            Field::Pick("Category", &["YouTube's default", "Gaming", "Entertainment", "People & Blogs", "Education", "Howto & Style", "Music", "Comedy", "Film & Animation", "Science & Technology", "Sports", "Travel & Events", "Autos & Vehicles", "Pets & Animals", "News & Politics", "Nonprofits & Activism"]),
            Field::Text("Playlist", "A playlist's name (optional)"),
            Field::Pick("Comments", &["On", "Hold all for review", "Off"]),
        ],
        there: &["The thumbnail", "End screen and cards (optional)"],
    },
    Site {
        url: "https://www.tiktok.com/upload",
        fields: &[
            Field::Pick("Who can watch", &["Everyone", "Friends", "Only you"]),
            SCHEDULE,
            Field::Tick("Allow comments", true),
            Field::Tick("Allow Duet", true),
            Field::Tick("Allow Stitch", true),
            Field::Pick("Content disclosure", &["None", "Your brand", "Branded content (a paid partnership)"]),
            AI,
        ],
        there: &["The cover picture"],
    },
    Site {
        url: "https://www.instagram.com",
        fields: &[
            SCHEDULE,
            Field::Tick("Share to Facebook", false),
            Field::Text("Location", "A place (optional)"),
            Field::Text("Tag people", "@names (optional)"),
            AI,
        ],
        there: &["Post it as a Reel (the + button, then Reel)", "The cover picture"],
    },
    Site {
        url: "https://www.facebook.com",
        fields: &[
            Field::Pick("Post from", &["Your Page", "Your profile"]),
            Field::Pick("Who can see it", &["Public", "Friends", "Only me"]),
            SCHEDULE,
            AI,
        ],
        there: &["The cover picture (optional)"],
    },
];

/// A field's value.
#[allow(clippy::large_enum_variant)]
pub(super) enum Val {
    Pick(usize),
    Tick(bool),
    Text(TextField),
}

impl Val {
    fn of(f: &Field) -> Val {
        match f {
            Field::Pick(..) => Val::Pick(0),
            Field::Tick(_, on) => Val::Tick(*on),
            Field::Text(..) => Val::Text(TextField { max: 200, ..Default::default() }),
        }
    }

    /// As the post file says it.
    fn shown(&self, f: &Field) -> String {
        match (self, f) {
            (Val::Pick(i), Field::Pick(_, o)) => o.get(*i).unwrap_or(&o[0]).to_string(),
            (Val::Tick(on), _) => if *on { "Yes" } else { "No" }.into(),
            (Val::Text(t), _) => t.text.trim().to_string(),
            _ => String::new(),
        }
    }
}

/// The description picked is none: an empty one.
pub(super) const BLANK: usize = usize::MAX;

/// One platform's post.
pub(super) struct Post {
    /// Made and written into the post file.
    pub on: bool,
    /// Its page was opened (it is ticked the first time).
    seen: bool,
    pub title: TextField,
    /// The description with its codes ({Socials}, {Chapters}...): filled in
    /// when the post document is written, shown filled in below the box.
    pub text: TextField,
    /// The description as last picked from the defaults (followed while untouched).
    filled: String,
    /// How far the filled-in look below the box is scrolled.
    shown_scroll: i32,
    /// The description picked from Preferences > Socials (None: the first; BLANK: none).
    pub desc: Option<usize>,
    pub tags: TextField,
    /// Vertical 9:16 (Short, Reel) instead of 16:9 (the main video).
    pub tall: bool,
    /// The platform's settings (`SITES[p].fields`).
    pub vals: Vec<Val>,
}

impl Post {
    fn new(p: usize, title: &str, tall: bool) -> Post {
        let field = |text: &str, max: usize| {
            let mut f = TextField { max, ..Default::default() };
            f.set(text);
            f
        };
        Post {
            on: false,
            seen: false,
            title: field(title, 100),
            text: TextField { wrap: true, ..field("", 5000) },
            filled: String::new(),
            shown_scroll: 0,
            desc: None,
            tags: field("", 500),
            // (TikTok and Instagram are vertical.)
            tall: tall || p == 1 || p == 2,
            vals: SITES[p].fields.iter().map(Val::of).collect(),
        }
    }

    /// The tags as the platform takes them: YouTube a comma list, the others #words.
    fn tag_line(&self, p: usize) -> String {
        let words = self.tags.text.split([',', '\n']).map(|t| t.trim().trim_start_matches('#').trim()).filter(|t| !t.is_empty());
        if p == 0 {
            words.collect::<Vec<_>>().join(", ")
        } else {
            words.map(|w| format!("#{}", w.replace(' ', ""))).collect::<Vec<_>>().join(" ")
        }
    }

    /// What goes in the description box on the platform, for `text`.
    fn caption_of(&self, p: usize, text: &str) -> String {
        let (text, tags) = (text.trim(), self.tag_line(p));
        match (p, text.is_empty(), tags.is_empty()) {
            (0, ..) | (_, _, true) => text.to_string(),
            (_, true, false) => tags,
            _ => format!("{text}\n\n{tags}"),
        }
    }

}

/// A Social marked on the timeline, made as a Short of its own when ticked.
pub(super) struct Short {
    pub id: u64,
    pub on: bool,
    /// Its title on the platforms (starts as the Social's name).
    pub title: TextField,
}

/// The posts, their defaults, and what was made.
pub(super) struct Handover {
    pub posts: Vec<Post>,
    pub defaults: Defaults,
    /// The main video is made, and over which part of the timeline (all, or In to Out).
    pub main: bool,
    pub media: MediaSel,
    /// The Socials on the timeline, each ticked to be made as a Short.
    pub shorts: Vec<Short>,
    /// Being made or made: each video file with the platforms it is for, and the post file.
    pub made: Option<Made>,
    /// The project's office and episode (for {S#E#} and the other office codes).
    office: Option<(crate::app::office::Office, crate::app::office::EpisodeInfo)>,
    /// The post document (Preferences > Export): 0 PDF, 1 text, 2 both; the
    /// page size (0 A4, 1 Letter); a contents page.
    pub doc: (u8, u8, bool),
    /// The post document's name: the export's name without what is added for
    /// each video (Vertical, a Short's name): in an office its export name
    /// (the project, its season / episode, the office), else the project's.
    pub name: String,
    /// The timeline's YouTube chapter list now ({Chapters}; "" when none).
    pub chapters: String,
}

/// Which video: the main one, or the Short made from a Social (by its id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Item {
    Main,
    Short(u64),
}

pub(super) struct MadeVideo {
    pub path: PathBuf,
    pub item: Item,
    /// The platforms it is for (bit p).
    pub mask: u8,
    pub size: (usize, usize),
    pub secs: f64,
}

pub(super) struct Made {
    pub videos: Vec<MadeVideo>,
    /// The post document: as text, and as a PDF (written as Preferences >
    /// Export say), from the words as they are when it is written.
    pub post_file: PathBuf,
    pub pdf_file: PathBuf,
    /// Each Short's Social name (its title starts as that), the frame rate, when made.
    pub names: Vec<(u64, String)>,
    pub fps: f64,
    pub made_on: String,
    /// The main video's YouTube chapter list ("" when none), or why the
    /// timeline's chapter markers give none.
    pub chapters: String,
    pub chapters_note: String,
    /// It was written (or why not), and at what time.
    pub written: Option<Result<(), String>>,
    pub written_at: String,
}

impl Handover {
    pub fn new(ed: &Editor, defaults: Defaults, title: &str) -> Handover {
        let tall = ed.height > ed.width;
        let office = ed.episode.as_ref().and_then(|ep| crate::app::office::load(&ep.office).map(|o| (o, ep.clone())));
        let media = if ed.mark_in.is_some() || ed.mark_out.is_some() { MediaSel::InOut } else { MediaSel::Whole };
        let name = office.as_ref().map_or_else(|| title.trim().to_string(), |(o, ep)| crate::app::office::expand(&o.export_name, o, ep, false).trim().to_string());
        let mut h = Handover { posts: (0..PLATFORMS.len()).map(|p| Post::new(p, title, tall)).collect(), defaults, main: true, media, shorts: Vec::new(), made: None, office, doc: (0, 0, true), name, chapters: String::new() };
        h.sync_shorts(ed);
        h
    }

    pub fn in_office(&self) -> bool {
        self.office.is_some()
    }

    /// The Socials as they are on the timeline (new ones unticked, deleted ones gone).
    pub fn sync_shorts(&mut self, ed: &Editor) {
        self.shorts.retain(|x| ed.shots.iter().any(|s| s.id == x.id));
        for sh in &ed.shots {
            if !self.shorts.iter().any(|x| x.id == sh.id) {
                let mut title = TextField { max: 100, ..Default::default() };
                title.set(&sh.name);
                self.shorts.push(Short { id: sh.id, on: false, title });
            }
        }
        // (In the timeline's order.)
        self.shorts.sort_by(|a, b| {
            let at = |id: u64| ed.shots.iter().find(|s| s.id == id).map_or(0.0, |s| s.start);
            at(a.id).total_cmp(&at(b.id))
        });
    }

    /// Platform `p`'s description filled in for a video titled `title`
    /// (`chapters`: YouTube only, where {Chapters} is).
    pub fn filled(&self, p: usize, title: &str, chapters: &str) -> String {
        let office = |code: &str| self.office_code(code);
        self.defaults.fill_text(&self.posts[p].text.text, title, if p == 0 { chapters } else { "" }, &office)
    }

    /// What goes in platform `p`'s description box for the main video.
    pub fn caption(&self, p: usize) -> String {
        let post = &self.posts[p];
        post.caption_of(p, &self.filled(p, &post.title.text, &self.chapters))
    }

    /// The same for a Short titled `title` (no chapters).
    pub fn short_caption(&self, p: usize, title: &str) -> String {
        self.posts[p].caption_of(p, &self.filled(p, title, ""))
    }

    /// Platform `p`'s main description as posted, line by line with the code
    /// each came from (the hashtags last, on the platforms that add them).
    pub fn shown(&self, p: usize) -> Vec<social::posts::Line> {
        let post = &self.posts[p];
        let office = |code: &str| self.office_code(code);
        let mut v = self.defaults.lines(&post.text.text, &post.title.text, if p == 0 { &self.chapters } else { "" }, &office);
        let tags = post.tag_line(p);
        if p != 0 && !tags.is_empty() {
            if v.last().is_some_and(|l| !l.text.is_empty() || l.empty) {
                v.push(social::posts::Line { text: String::new(), code: None, empty: false });
            }
            v.push(social::posts::Line { text: tags, code: Some("Hashtags (from the box below)".into()), empty: false });
        }
        v
    }

    /// An office code's value ({S#E#}, ...); the date and time codes also without an office.
    fn office_code(&self, code: &str) -> Option<String> {
        match &self.office {
            Some((o, ep)) => crate::app::office::code(code, o, ep),
            None => crate::app::office::date_code(code),
        }
    }

    /// The description picked for platform `p`, as Preferences > Socials have it.
    fn wanted(&self, p: usize) -> String {
        self.defaults.template(self.posts[p].desc)
    }

    /// The timeline's chapters now; each description follows the one picked
    /// in the defaults, unless the user changed it (or is typing in it).
    pub fn refresh(&mut self, chapters: &str) {
        self.chapters = chapters.to_string();
        for p in 0..self.posts.len() {
            let want = self.wanted(p);
            let post = &mut self.posts[p];
            if !post.text.focused && post.text.text == post.filled && want != post.filled {
                post.text.set(&want);
                post.filled = want;
            }
        }
    }

    /// Platform `p`'s description from the defaults again, even if it was changed.
    pub fn renew(&mut self, p: usize) {
        let want = self.wanted(p);
        let post = &mut self.posts[p];
        post.text.set(&want);
        post.filled = want;
    }

    /// Preferences > Socials changed while the window is open: the new
    /// defaults (descriptions nobody typed in follow them).
    pub fn set_defaults(&mut self, d: &Defaults) {
        if self.defaults != *d {
            self.defaults = d.clone();
            for post in &mut self.posts {
                if post.desc.is_some_and(|i| i != BLANK && i >= d.descriptions.len()) {
                    post.desc = None;
                }
            }
        }
    }

    /// A platform's page was opened.
    pub fn seen(&mut self, p: usize) {
        if let Some(post) = self.posts.get_mut(p).filter(|x| !x.seen) {
            (post.seen, post.on) = (true, true);
        }
    }

    /// A Short's title (its Social's name when left empty).
    fn short_title(&self, id: u64, ed_name: &str) -> String {
        self.shorts.iter().find(|x| x.id == id).map(|x| x.title.text.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| ed_name.to_string())
    }
}

/// Plain minutes and seconds.
fn length(secs: f64) -> String {
    let t = secs.round().max(0.0) as u64;
    if t >= 3600 {
        format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60)
    } else {
        format!("{}:{:02}", t / 60, t % 60)
    }
}

/// The post file: for each video, a part for each platform with its file,
/// upload page, words and settings. `names` gives each Short's title.
pub(super) fn post_text(h: &Handover, videos: &[MadeVideo], names: &dyn Fn(u64) -> String, made_on: &str, (chapters, note): (&str, &str)) -> String {
    let mut o = String::new();
    let name = &h.name;
    o.push_str(&format!("Tiephoid post document: {name}\nMade {made_on}. For each video and platform: open the upload page, upload the video named, copy the words below into it, and set what is listed.\n"));
    o.push_str("\nVideos:\n");
    for v in videos {
        o.push_str(&format!("- {} ({} x {}, {})\n", file_name(&v.path), v.size.0, v.size.1, length(v.secs)));
    }
    let mut items: Vec<Item> = Vec::new();
    for v in videos {
        if !items.contains(&v.item) {
            items.push(v.item);
        }
    }
    for item in items {
        let (head, title) = match item {
            Item::Main => ("Main video".to_string(), None),
            Item::Short(id) => {
                let t = names(id);
                (format!("Short: {t}"), Some(t))
            }
        };
        o.push_str(&format!("\n\n#################### {head} ####################\n"));
        for (p, post) in h.posts.iter().enumerate().filter(|(_, x)| x.on) {
            let Some(v) = videos.iter().find(|v| v.item == item && v.mask & (1 << p) != 0) else { continue };
            let (platform, site) = (PLATFORMS[p].0, &SITES[p]);
            o.push_str(&format!("\n==================== {platform} ====================\n\n"));
            o.push_str(&format!("Video: {} ({} x {}, {})\n", file_name(&v.path), v.size.0, v.size.1, length(v.secs)));
            o.push_str(&format!("Upload page: {}\n", site.url));
            let tall = v.size.1 > v.size.0;
            match (p, tall) {
                (0, true) => o.push_str("Posted as: a Short\n"),
                (3, t) => o.push_str(&format!("Post as: {}\n", if t { "a Reel" } else { "a video" })),
                _ => {}
            }
            let (t, text) = match &title {
                None => (post.title.text.trim().to_string(), h.caption(p)),
                Some(t) => (t.clone(), h.short_caption(p, t)),
            };
            // TikTok and Instagram have a caption and no title.
            if p == 0 || p == 3 {
                o.push_str(&format!("\n--- Title ---\n{t}\n"));
            }
            o.push_str(&format!("\n--- {} ---\n{}\n", if p == 0 || p == 3 { "Description" } else { "Caption" }, if text.is_empty() { "(none)" } else { &text }));
            if p == 0 && !post.tag_line(0).is_empty() {
                o.push_str(&format!("\n--- Tags ---\n{}\n", post.tag_line(0)));
            }
            if p == 0 && item == Item::Main {
                match chapters_where(&post.text.text, chapters, note) {
                    Chapters::In(n) => o.push_str(&format!("\nChapters: {n}, in the description above (YouTube makes them from it).\n")),
                    Chapters::Missing(_) => o.push_str(&format!("\n--- Chapters (not in the description: it has no {{Chapters}}; paste them at its end if you want them) ---\n{}\n", chapters.trim())),
                    Chapters::Note => o.push_str(&format!("\nChapters: {note}\n")),
                    Chapters::None => {}
                }
            }
            o.push_str(&format!("\n--- Set on {platform} ---\n"));
            for (f, val) in site.fields.iter().zip(&post.vals) {
                let label = match f {
                    Field::Pick(l, _) | Field::Tick(l, _) | Field::Text(l, _) => *l,
                };
                let shown = val.shown(f);
                if !shown.is_empty() {
                    o.push_str(&format!("{label}: {shown}\n"));
                }
            }
            for c in site.there {
                o.push_str(&format!("{c}: choose it there\n"));
            }
        }
    }
    o
}

/// What is wrong before making, in a window over the Export window: what
/// must be put right first, and what is worth a look (made anyway if wanted).
pub(super) struct Warn {
    pub stop: Vec<String>,
    pub look: Vec<String>,
    /// What "anyway" goes on with: making the Social videos, or an export.
    pub then: Option<Go>,
}

impl ExportDialog {
    /// The warning window, when there is one (everything under it is blocked).
    pub(super) fn warn_box(&mut self, ui: &mut Ui, ed: &Editor) {
        let Some(wn) = &self.warn else { return };
        let (th, s) = (ui.th, ui.s());
        let full = ui.c.bounds();
        let w = (560 * s).min(full.w - 40 * s);
        let inner_w = w - 32 * s;
        let rh = 26 * s;
        let exporting = wn.then.is_some();
        let head = if !wn.stop.is_empty() { "Put these right first" } else if exporting { "Before exporting" } else { "Before making the videos" };
        let about = if exporting {
            "Something may not be right. You can go back and change it, or export as it is."
        } else if wn.stop.is_empty() {
            "Something may not suit the platforms you picked. You can go back and change it, or make the videos as they are."
        } else {
            "The videos can't be made yet:"
        };
        // (Each line with a dot in front, wrapped.)
        let lines: Vec<(String, u32)> = wn.stop.iter().map(|t| (format!("- {t}"), th.warn_text)).chain(wn.look.iter().map(|t| (format!("- {t}"), th.caution_text))).collect();
        let mut h = 16 * s + crate::gfx::font::line_height(2 * s) + 10 * s + ui.wrap_h(inner_w, about) + 10 * s;
        for (t, _) in &lines {
            h += ui.wrap_h(inner_w - 8 * s, t) + 6 * s;
        }
        h += 14 * s + rh + 16 * s;
        let h = h.min(full.h - 40 * s);
        ui.c.fill_rect(full, crate::gfx::with_alpha(0, 90));
        let b = full.center_sized(w, h);
        ui.popup_box(b);
        ui.c.push_clip(b);
        let x = b.x + 16 * s;
        let mut y = b.y + 16 * s;
        ui.c.text(x, y, head, 2 * s, th.text);
        y += crate::gfx::font::line_height(2 * s) + 10 * s;
        y += ui.text_wrap(Rect::new(x, y, inner_w, 6 * rh), about, th.text_dim) + 10 * s;
        for (t, col) in &lines {
            y += ui.text_wrap(Rect::new(x + 8 * s, y, inner_w - 8 * s, 10 * rh), t, *col) + 6 * s;
        }
        ui.c.pop_clip();
        let by = b.bottom() - rh - 16 * s;
        let can_make = wn.stop.is_empty();
        let back = if can_make { "Go back and change it" } else { "OK" };
        let bw = ui.measure(back) + 28 * s;
        let (mut make, mut right) = (false, b.right() - 16 * s);
        if can_make {
            let mk = if exporting { "Export anyway" } else { "Make them anyway" };
            let mw = ui.measure(mk) + 28 * s;
            let mr = Rect::new(right - mw, by, mw, rh);
            make = ui.button(id("exp-warn-make"), mr, mk);
            right = mr.x - 8 * s;
        }
        let go_back = ui.accent_button(id("exp-warn-back"), Rect::new(right - bw, by, bw, rh), back) || ui.inp.keys.iter().any(|(k, _)| *k == crate::platform::Key::Escape);
        if make {
            match self.warn.take().and_then(|w| w.then) {
                // (Then the question about muted channels, as before.)
                Some(go) => self.pending = self.ask_muted(ed, go),
                None => self.make_handover(ed),
            }
        } else if go_back {
            self.warn = None;
        }
    }
}

/// Where the main video's chapters stand in its YouTube description.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Chapters {
    /// {Chapters} is in it: how many.
    In(usize),
    /// The timeline has some, but the description has no {Chapters}: how many.
    Missing(usize),
    /// The timeline's markers give none (the note says why).
    Note,
    None,
}

/// For the description `template` (codes not filled in yet).
pub(super) fn chapters_where(template: &str, chapters: &str, note: &str) -> Chapters {
    let list = chapters.trim();
    if !list.is_empty() {
        // (The lines after "CHAPTERS:".)
        let n = list.lines().skip(1).count();
        if template.to_ascii_lowercase().contains("{chapters}") { Chapters::In(n) } else { Chapters::Missing(n) }
    } else if !note.is_empty() {
        Chapters::Note
    } else {
        Chapters::None
    }
}

impl Handover {
    /// A Short's title, by its Social's id (from what was made).
    fn made_name(&self, m: &Made, id: u64) -> String {
        self.short_title(id, &m.names.iter().find(|n| n.0 == id).map(|n| n.1.clone()).unwrap_or_default())
    }

    /// The post document as text, from the words as they are now.
    pub(super) fn text_of(&self, m: &Made) -> String {
        post_text(self, &m.videos, &|id| self.made_name(m, id), &m.made_on, (&m.chapters, &m.chapters_note))
    }

    /// The post document as a PDF, from the words as they are now.
    pub(super) fn pdf_of(&self, m: &Made) -> Vec<u8> {
        let size = if self.doc.1 == 1 { crate::app::pdf::LETTER } else { crate::app::pdf::A4 };
        post_doc::pdf(self, &m.videos, &|id| self.made_name(m, id), &m.made_on, m.fps, size, self.doc.2, (&m.chapters, &m.chapters_note))
    }
}

impl ExportDialog {
    /// Preferences > Socials as they are now (they may change while the window is open).
    pub fn socials_defaults(&mut self, p: &crate::app::prefs::Prefs) {
        self.hand.set_defaults(&p.socials);
        self.hand.doc = (p.post_doc, p.post_page, p.post_contents);
    }

    /// The big platform buttons were put away: a page for one platform shows.
    pub(super) fn ducked(&self) -> bool {
        self.tab == Tab::Social && self.up.chosen
    }

    /// A platform's page for posting by hand shows.
    pub(super) fn handing_over(&self) -> bool {
        self.tab == Tab::Social && self.up.chosen && !self.direct()
    }

    /// The shape the window plays and makes now: (size, fill).
    pub(super) fn shown_shape(&self, ed: &Editor) -> ((usize, usize), bool) {
        if self.handing_over() {
            let tall = self.hand.posts[self.up.platform].tall;
            return (if tall { (1080, 1920) } else { (1920, 1080) }, tall);
        }
        (self.out_size(ed), self.fill)
    }

    /// The main video's part of the timeline.
    pub(super) fn main_range(&self, ed: &Editor) -> (f64, f64) {
        match self.hand.media {
            MediaSel::InOut if ed.mark_in.is_some() || ed.mark_out.is_some() => ed.in_out(),
            _ => (0.0, ed.content_end()),
        }
    }

    /// What is made: the main video and the Socials ticked as Shorts (shared by every platform's page).
    fn videos_rows(&mut self, ui: &mut Ui, ed: &Editor, form: &FormCol, mut y: i32, rh: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let step = rh + 6 * s;
        let (ny, browse) = self.file_rows(ui, form, y, rh);
        self.browse_asked |= browse;
        y = ny;
        let stem = self.path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let r = form.label(ui, y, rh, "Videos");
        let cw = (ui.measure("Main video") + 30 * s).min(r.w);
        ui.checkbox(id("exp-ho-main"), Rect::new(r.x, y, cw, rh), "Main video", &mut self.hand.main);
        ui.tip(Rect::new(r.x, y, cw, rh), &format!("Make the main video ({stem}) for the platforms ticked"));
        // Its part of the timeline: all of it, or In to Out.
        let marks = ed.mark_in.is_some() || ed.mark_out.is_some();
        let whole = format!("Whole {}", timecode(ed.to_play(ed.content_end()), ed.fps));
        let rx = r.x + cw + 8 * s;
        if marks {
            let (a, b) = ed.in_out();
            let inout = format!("In–Out {}", timecode(ed.to_play(b) - ed.to_play(a), ed.fps));
            let labels = [whole.as_str(), inout.as_str()];
            let cur = usize::from(self.hand.media == MediaSel::InOut);
            let sr = Rect::new(rx, y, form::select_w(ui, labels[cur], (r.right() - rx).max(0)), rh);
            if let Some(i) = form::select(ui, id("exp-ho-range"), sr, &labels, cur) {
                self.hand.media = if i == 1 { MediaSel::InOut } else { MediaSel::Whole };
            }
            ui.tip(sr, "The main video: the whole edit, or only between the In and Out marks");
        } else {
            ui.text_left(Rect::new(rx, y, (r.right() - rx).max(0), rh), &whole, th.text_dim);
        }
        y += step;
        // The Socials, each a Short of its own when ticked.
        self.hand.sync_shorts(ed);
        let cx = r.x;
        if self.hand.shorts.is_empty() {
            let more = "Socials marked on the timeline (the Social tool, E) show here, to be made as Shorts too.";
            y += ui.text_wrap(Rect::new(cx, y, r.w, 3 * rh), more, th.text_faint) + 8 * s;
            return y;
        }
        for (k, short) in self.hand.shorts.iter_mut().enumerate() {
            let Some(sh) = ed.shots.iter().find(|x| x.id == short.id) else { continue };
            let label = format!("{} {}", sh.name, timecode(ed.to_play(sh.end) - ed.to_play(sh.start), ed.fps));
            let lw = (ui.measure(&label) + 30 * s).min(r.w / 2).max(90 * s.min(r.w));
            let cr = Rect::new(cx, y, lw, rh);
            ui.checkbox(id_n("exp-ho-short", k), cr, &label, &mut short.on);
            let file = format!("{stem} {}.mp4", safe_file_name(&sh.name));
            ui.tip(cr, &format!("Make this Social as a vertical Short of its own: {file}"));
            let tr = Rect::new(cx + lw + 8 * s, y, (r.right() - cx - lw - 8 * s).max(0), rh);
            field_edge(ui, tr);
            short.title.ui(ui, tr, "Its title on the platforms");
            ui.tip(tr, &format!("The Short's title on every platform; {{Title}} in its description. The file: {file}"));
            y += step;
        }
        y + 2 * s
    }

    /// The page for the picked platform, from `y`; the y below it.
    pub(super) fn handover_form(&mut self, ui: &mut Ui, ed: &Editor, x: i32, mut y: i32, w: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let step = rh + 6 * s;
        let p = self.up.platform;
        let name = PLATFORMS[p].0;
        let busy = self.is_running() || self.done.is_some();
        if busy && self.hand.made.is_none() {
            return self.handover_progress(ui, x, y, w);
        }
        let mut labels = vec!["File name", "Folder", "Videos", "Shape", "Title", "Description", "Hashtags"];
        labels.extend(SITES[p].fields.iter().map(|f| match f {
            Field::Pick(l, _) | Field::Tick(l, _) | Field::Text(l, _) => *l,
        }));
        let form = FormCol::new(ui, x, w, &labels);
        if busy {
            // Being made (or made): how it goes, then this platform's words
            // and settings, still to change until the post document is written.
            y = self.handover_progress(ui, x, y, w);
            if !self.hand.posts[p].on {
                return y;
            }
            ui.c.hline(x, x + w, y, s, th.border);
            y += 10 * s;
            ui.c.text(x, y, name, 2 * s, th.text);
            y += crate::gfx::font::line_height(2 * s) + 6 * s;
            let note = "These can still change while the videos are made. The post document is written when they are done; after that, Update the post document writes your changes in.";
            y += ui.text_wrap(Rect::new(x, y, w, 4 * rh), note, th.text_dim) + 10 * s;
        } else {
        self.hand.seen(p);
        let head = name.to_string();
        ui.c.text(x, y, &head, 2 * s, th.text);
        let cr = Rect::new(x + crate::gfx::font::measure(&head, 2 * s) + 16 * s, y + 4 * s, (ui.measure("Post here") + 30 * s).min(w), rh);
        ui.checkbox(id("exp-ho-on"), cr, "Post here", &mut self.hand.posts[p].on);
        ui.tip(cr, &format!("Make the videos for {name} and put its parts in the post document"));
        y += crate::gfx::font::line_height(2 * s) + 8 * s;
        let about = format!(
            "Tiephoid makes the videos ticked below and a post document with everything for {name}: a link to its upload page, the words to paste and the settings. Posting is done by hand on {name}: the platforms restrict posting from other programs, and doing it for you safely needs servers with security checks, so for now this is the simplest and safest way."
        );
        y += ui.text_wrap(Rect::new(x, y, w, 5 * rh), &about, th.text_dim) + 10 * s;
        y = self.videos_rows(ui, ed, &form, y, rh);
        // The main video's shape: YouTube and Facebook pick; TikTok and Instagram are vertical.
        let r = form.label(ui, y, rh, "Shape");
        if p == 0 || p == 3 {
            let (a, b) = if p == 0 { ("Video 16:9", "Short 9:16") } else { ("Video 16:9", "Reel 9:16") };
            if let Some(left) = form::pair(ui, id("exp-ho-shape"), r, a, b, !self.hand.posts[p].tall) {
                self.hand.posts[p].tall = !left;
            }
            ui.tip(r, "The main video's shape here (Shorts from Socials are always vertical)");
        } else {
            ui.text_left(r, "Vertical 1080 x 1920", th.text);
        }
        y += step;
        // This platform's own rules for the shape and length, from the
        // edited lengths (so they follow every change): the main video and
        // each Social ticked.
        {
            let cx = form.x + form.label_w + form.gap;
            for (level, text) in self.platform_notes(ed, p) {
                let col = match level {
                    Level::Good => th.text_dim,
                    Level::Note => th.caution_text,
                    Level::Stop => th.warn_text,
                };
                let tr = Rect::new(cx, y, x + w - cx, 5 * rh);
                y += ui.text_wrap(tr, &text, col) + 2 * s;
            }
            y += 6 * s;
        }
        }
        let r = form.label(ui, y, rh, "Title");
        field_edge(ui, r);
        self.hand.posts[p].title.ui(ui, r, "What people see first");
        ui.tip(r, if p == 1 || p == 2 { "The main video's title: {Title} in its description (Shorts have their own, above)" } else { "The main video's title, up to 100 characters (Shorts have their own, above)" });
        y += step;
        // The description from Preferences > Socials, codes filled in, renewed while nobody typed in it.
        let chapters = self.chapters(ed);
        let note = if p == 0 { self.chapters_note(ed) } else { String::new() };
        self.hand.refresh(&chapters);
        let _ = &chapters;
        let label = if p == 0 || p == 3 { "Description" } else { "Caption" };
        // Which of your descriptions (or none), and filling it in again.
        let mut choices = self.hand.defaults.description_choices();
        choices.push((BLANK, "Blank".into()));
        let r = form.label(ui, y, rh, label);
        let names: Vec<&str> = choices.iter().map(|c| c.1.as_str()).collect();
        let picked = self.hand.posts[p].desc.or_else(|| self.hand.defaults.default_description()).unwrap_or(BLANK);
        let cur = choices.iter().position(|c| c.0 == picked).unwrap_or(choices.len() - 1);
        let rb = ui.measure("Refresh") + 24 * s;
        let sr = Rect::new(r.x, r.y, (r.w - rb - 8 * s).clamp(0, 260 * s), rh);
        if let Some(k) = form::select(ui, id("exp-ho-desc"), sr, &names, cur) {
            if k != cur {
                self.hand.posts[p].desc = Some(choices[k].0);
                self.hand.renew(p);
            }
        }
        ui.tip(sr, "Which of your descriptions (Preferences > Socials) this video uses; it is filled in below as you pick");
        let br = Rect::new(sr.right() + 8 * s, r.y, rb, rh);
        if ui.button(id("exp-ho-renew"), br, "Refresh") {
            self.hand.renew(p);
        }
        ui.tip(br, "Take it again from Preferences > Socials as they are now (what you typed in it here goes)");
        if choices.len() == 1 {
            let hr = Rect::new(br.right() + 10 * s, r.y, (x + w - br.right() - 10 * s).max(0), rh);
            ui.c.push_clip(hr);
            ui.text_left(hr, "Make your own in Options > Preferences > Socials", th.text_faint);
            ui.c.pop_clip();
        }
        y += step;
        let post = &mut self.hand.posts[p];
        let r = Rect::new(form.x + form.label_w + form.gap, y, x + w - (form.x + form.label_w + form.gap), 120 * s);
        field_edge(ui, r);
        post.text.area(ui, r, "Pick one of your descriptions above, or write it here");
        ui.tip(r, "Your words and codes in { } ({Socials}, {Chapters}...): below, how it will show, the codes filled in. Shorts get the same, filled in for their own title.");
        y += r.h + 4 * s;
        let count = format!("{} characters{}", self.hand.caption(p).chars().count(), if p == 0 { " of 5000" } else { "" });
        // Insert code: puts a code in where the caret is; and what the codes are.
        let iw = form::select_w(ui, "Insert code", 200 * s);
        let ir = Rect::new(r.right() - iw, y, iw, rh);
        let cw = ui.measure("Codes") + 16 * s;
        let cr = Rect::new(ir.x - cw - 8 * s, y, cw, rh);
        ui.text_center(cr, "Codes", th.accent_hover);
        ui.tip(cr, &super::super::prefs_socials::codes_tip(&self.hand.defaults));
        let tr = Rect::new(r.x, y, (cr.x - r.x - 8 * s).max(0), rh);
        ui.c.push_clip(tr);
        ui.text_left(tr, &count, th.text_faint);
        ui.c.pop_clip();
        let mut f = std::mem::take(&mut self.hand.posts[p].text);
        super::super::prefs_socials::insert_code(ui, id("exp-ho-insert"), ir, &self.hand.defaults, &mut f, &|c| c.to_string());
        self.hand.posts[p].text = f;
        y += rh + 6 * s;
        // How it will show on the platform: your words, and what each code
        // gives (faint, under its code).
        y = self.shown_box(ui, p, Rect::new(r.x, y, r.w, 170 * s), &note);
        let post = &mut self.hand.posts[p];
        y += 8 * s;
        let r = form.label(ui, y, rh, if p == 0 { "Tags" } else { "Hashtags" });
        field_edge(ui, r);
        post.tags.ui(ui, r, "dogs, beach, road trip");
        ui.tip(r, if p == 0 { "Words people search for, a comma between them (500 characters in all)" } else { "Words with a comma between them; they become #hashtags at the end of the caption" });
        y += step + 6 * s;
        // The platform's own settings, set here and written into the post file.
        let head = format!("Settings for {name}");
        ui.text_left(Rect::new(x, y, w, 18 * s), &head, th.text_dim);
        ui.c.hline(x + ui.measure(&head) + 10 * s, x + w, y + 9 * s, s, th.border);
        y += 24 * s;
        for (k, (f, val)) in SITES[p].fields.iter().zip(post.vals.iter_mut()).enumerate() {
            let wid = (p * 100 + k) as u64;
            match (f, val) {
                (Field::Pick(l, opts), Val::Pick(i)) => {
                    let r = form.label(ui, y, rh, l);
                    let widest = opts.iter().copied().max_by_key(|o| ui.measure(o)).unwrap_or("");
                    let sw = form::select_w(ui, widest, r.w);
                    if let Some(n) = form::select(ui, id_n("exp-ho-pick", wid as usize), Rect::new(r.x, r.y, sw, rh), opts, *i) {
                        *i = n;
                    }
                }
                (Field::Tick(l, _), Val::Tick(on)) => {
                    let r = form.label(ui, y, rh, "");
                    let cr = Rect::new(r.x, r.y, (ui.measure(l) + 30 * s).min(r.w), rh);
                    ui.checkbox(id_n("exp-ho-tick", wid as usize), cr, l, on);
                }
                (Field::Text(l, hint), Val::Text(t)) => {
                    let r = form.label(ui, y, rh, l);
                    field_edge(ui, r);
                    t.ui(ui, r, hint);
                }
                _ => continue,
            }
            y += step;
        }
        y += 4 * s;
        let head = format!("Done on {name} itself");
        ui.text_left(Rect::new(x, y, w, 18 * s), &head, th.text_dim);
        ui.c.hline(x + ui.measure(&head) + 10 * s, x + w, y + 9 * s, s, th.border);
        y += 24 * s;
        for c in SITES[p].there {
            y += ui.text_wrap(Rect::new(x + 10 * s, y, w - 10 * s, 3 * rh), &format!("- {c}"), th.text) + 2 * s;
        }
        y + 10 * s
    }

    /// Platform `p`'s description as it will show, in `r` (scrolls): your
    /// words as they are, each code's part faint under the code's name; a code
    /// with nothing for it says so (and is left out when posted). The y below.
    fn shown_box(&mut self, ui: &mut Ui, p: usize, r: Rect, note: &str) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let head = format!("How it will show on {}", PLATFORMS[p].0);
        ui.text_left(Rect::new(r.x, r.y, r.w, 18 * s), &head, th.text_dim);
        let b = Rect::new(r.x, r.y + 20 * s, r.w, r.h - 20 * s);
        ui.c.fill_round_rect(b, 4 * s, th.panel_alt);
        ui.outline(b, 4 * s, false);
        let lines = self.hand.shown(p);
        // (Each row: its words, colour and indent; a code's name heads its part.)
        let mut rows: Vec<(String, u32, i32)> = Vec::new();
        let mut last: Option<&str> = None;
        for l in &lines {
            match &l.code {
                Some(c) => {
                    if last != Some(c.as_str()) || l.empty {
                        rows.push((c.clone(), th.accent_hover, 0));
                    }
                    if l.empty {
                        let why = if c.eq_ignore_ascii_case("{chapters}") {
                            if p != 0 { "nothing here: chapters are for YouTube".to_string() } else if note.is_empty() { "nothing yet: no chapter markers on the timeline (Shift+G)".to_string() } else { format!("nothing: {note}") }
                        } else {
                            "nothing for it: left out".to_string()
                        };
                        rows.push((why, th.text_faint, 12 * s));
                    } else {
                        rows.push((l.text.clone(), th.text_faint, 12 * s));
                    }
                    last = Some(c.as_str());
                }
                None => {
                    rows.push((l.text.clone(), th.text, 0));
                    last = None;
                }
            }
        }
        let inner = b.shrink_xy(8 * s, 6 * s);
        let lh = ui.m.text_h() + 2 * s;
        let height = |ui: &Ui, t: &str, ind: i32, w: i32| if t.is_empty() { lh } else { ui.wrap_h(w - ind, t).max(lh) };
        let content: i32 = rows.iter().map(|(t, _, ind)| height(ui, t, *ind, inner.w - ui.bar_w())).sum::<i32>() + 12 * s;
        let mut scroll = self.hand.posts[p].shown_scroll;
        let view = ui.vscroll(id_n("exp-ho-shown", p), b, &mut scroll, content, 3 * lh);
        self.hand.posts[p].shown_scroll = scroll;
        let tw = view.w - 16 * s;
        ui.c.push_clip(view);
        let mut yy = inner.y - scroll;
        for (t, col, ind) in &rows {
            let hgt = height(ui, t, *ind, tw);
            if yy + hgt > view.y && yy < view.bottom() && !t.is_empty() {
                if *ind > 0 {
                    ui.c.fill_rect(Rect::new(inner.x + 4 * s, yy + 2 * s, s.max(1), hgt - 4 * s), crate::gfx::with_alpha(th.accent, 90));
                }
                ui.text_wrap(Rect::new(inner.x + ind, yy, tw - ind, hgt), t, *col);
            }
            yy += hgt;
        }
        if rows.is_empty() {
            ui.text_left(Rect::new(inner.x, inner.y, inner.w, lh), "(empty)", th.text_faint);
        }
        ui.c.pop_clip();
        ui.tip(b, "What will be pasted on the platform: your words as typed, and faint under each code's name what it fills in. Change it in the box above.");
        b.bottom()
    }

    /// The timeline's chapter list for the main video (YouTube's form).
    fn chapters(&self, ed: &Editor) -> String {
        let (a, b) = self.main_range(ed);
        crate::app::chapters::youtube_chapters(&ed.played_markers(), (ed.to_play(a), ed.to_play(b))).unwrap_or_default()
    }

    /// Why the timeline's chapter markers give the main video no chapters ("" when they do, or there are none).
    fn chapters_note(&self, ed: &Editor) -> String {
        let (a, b) = self.main_range(ed);
        crate::app::chapters::chapters_note(&ed.played_markers(), (ed.to_play(a), ed.to_play(b))).unwrap_or_default()
    }

    /// Platform `p`'s rules for the videos planned (the main one and each
    /// Social ticked), from their edited lengths.
    fn platform_notes(&self, ed: &Editor, p: usize) -> Vec<(Level, String)> {
        let tall = self.hand.posts[p].tall || p == 1 || p == 2;
        let mut notes = if self.hand.main { social::check_on(p, tall, &self.post_facts(ed, self.main_range(ed), tall)) } else { Vec::new() };
        for short in self.hand.shorts.iter().filter(|x| x.on) {
            if let Some(sh) = ed.shots.iter().find(|x| x.id == short.id) {
                let secs = ed.to_play(sh.end) - ed.to_play(sh.start);
                if p == 0 && secs > 180.0 {
                    notes.push((Level::Note, format!("{} is longer than 3 minutes: YouTube takes it as a normal video, not a Short.", sh.name)));
                } else if p != 0 {
                    let facts = self.post_facts(ed, (sh.start, sh.end), true);
                    notes.extend(social::check_on(p, true, &facts).into_iter().filter(|c| c.0 != Level::Good).map(|(l, t)| (l, format!("{}: {t}", sh.name))));
                }
            }
        }
        notes
    }

    /// What is wrong for the platforms ticked, before making: (must be put
    /// right, worth a look). Shown in a window over the Export window.
    pub(super) fn handover_warnings(&self, ed: &Editor) -> (Vec<String>, Vec<String>) {
        let stop = self.handover_problems();
        let mut look: Vec<String> = Vec::new();
        for p in (0..PLATFORMS.len()).filter(|&p| self.hand.posts[p].on) {
            for (level, text) in self.platform_notes(ed, p) {
                let line = format!("{}: {text}", PLATFORMS[p].0);
                if level != Level::Good && !look.contains(&line) {
                    look.push(line);
                }
            }
        }
        if self.hand.main && self.hand.posts[0].on {
            let (chapters, note) = (self.chapters(ed), self.chapters_note(ed));
            match chapters_where(&self.hand.posts[0].text.text, &chapters, &note) {
                Chapters::Note => look.push(format!("YouTube chapters: {note}")),
                Chapters::Missing(n) => look.push(format!("YouTube chapters: the timeline has {n}, but the description has no {{Chapters}}, so they won't show (Insert code puts it in). The post document lists them to paste.")),
                _ => {}
            }
        }
        (stop, look)
    }

    /// A planned video for one platform.
    fn post_facts(&self, ed: &Editor, (a, b): (f64, f64), tall: bool) -> Facts {
        let secs = (ed.to_play(b) - ed.to_play(a)).max(0.0);
        let (w, h) = if tall { (1080, 1920) } else { (1920, 1080) };
        Facts { width: w, height: h, secs, bytes: 12e6 * secs / 8.0, fps: ed.fps, bars: false }
    }

    /// Being made, or made: the files and a button for each platform's upload page.
    fn handover_progress(&mut self, ui: &mut Ui, x: i32, mut y: i32, w: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let Some(m) = &self.hand.made else {
            // (An export of the Exporting half.)
            let more = "An export from Exporting is being made. Social uploading is free again when it is done.";
            return y + ui.text_wrap(Rect::new(x, y, w, 4 * rh), more, th.text_dim);
        };
        let failed = matches!(&self.done, Some(Err(_))) || matches!(m.written, Some(Err(_)));
        let (head, col) = match (&self.done, &m.written) {
            (None, _) => (if m.videos.len() > 1 { "Making the videos..." } else { "Making the video..." }.to_string(), th.text),
            (Some(Err(e)), _) => (format!("It couldn't be made: {e}"), th.warn_text),
            (_, Some(Err(e))) => (format!("The videos are made, but the post document couldn't be written: {e}"), th.warn_text),
            _ => (format!("Ready to post. Post document written at {}.", m.written_at), th.ok_text),
        };
        y += ui.text_wrap(Rect::new(x, y, w, 6 * rh), &head, col) + 8 * s;
        let dir = m.post_file.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let mut files = vec![format!("In {}:", dir.display())];
        files.extend(m.videos.iter().map(|v| format!("  {}", file_name(&v.path))));
        for f in self.post_files() {
            files.push(format!("  {} (links to each upload page and everything to paste)", file_name(&f)));
        }
        for f in &files {
            y += ui.text_wrap(Rect::new(x, y, w, 3 * rh), f, th.text_dim) + 2 * s;
        }
        if self.done.is_none() || matches!(&self.done, Some(Err(_))) {
            return y + 6 * s;
        }
        y += 10 * s;
        let fr = Rect::new(x, y, ui.measure("Show the folder") + 24 * s, rh);
        if ui.button(id("exp-ho-folder"), fr, "Show the folder") {
            if let Err(e) = crate::app::office::open_folder(&dir) {
                self.error = Some(e);
            }
        }
        // Your words as they are now, into the post document.
        let ul = "Update the post document";
        let ur = Rect::new(fr.right() + 8 * s, y, ui.measure(ul) + 24 * s, rh);
        if ui.button(id("exp-ho-update"), ur, ul) {
            self.write_post();
        }
        ui.tip(ur, "Writes the post document again with the words and settings as they are now");
        if failed {
            return y + rh + 6 * s;
        }
        y += rh + 12 * s;
        let mut opened = None;
        for (p, post) in self.hand.posts.iter().enumerate().filter(|(_, x)| x.on) {
            let label = format!("Open {}'s upload page", PLATFORMS[p].0);
            let r = Rect::new(x, y, (ui.measure(&label) + 24 * s).min(w), rh);
            if ui.button(id_n("exp-ho-site", p), r, &label) {
                opened = Some(SITES[p].url);
            }
            ui.tip(r, &format!("Opens {} in your browser. The words for \"{}\" are in the post document.", SITES[p].url, post.title.text.trim()));
            y += rh + 6 * s;
        }
        if let Some(url) = opened {
            if let Err(e) = open_browser(url) {
                self.error = Some(e);
            }
        }
        if let Some(e) = &self.error {
            y += ui.text_wrap(Rect::new(x, y, w, 3 * rh), e, th.warn_text) + 4 * s;
        }
        y + 6 * s
    }

    /// What must be put right before making (empty: ready).
    pub(super) fn handover_problems(&self) -> Vec<String> {
        let mut v = Vec::new();
        if !self.hand.posts.iter().any(|p| p.on) {
            v.push("Tick \"Post here\" on at least one platform's page.".to_string());
        }
        if !self.hand.main && !self.hand.shorts.iter().any(|x| x.on) {
            v.push("Tick the main video or a Social under Videos.".to_string());
        }
        for (p, post) in self.hand.posts.iter().enumerate().filter(|(_, x)| x.on) {
            let name = PLATFORMS[p].0;
            if self.hand.main && (p == 0 || p == 3) && post.title.text.trim().is_empty() {
                v.push(format!("Give the {name} video a title."));
            }
            if p == 0 && post.title.text.trim().chars().count() > 100 {
                v.push("The YouTube title is longer than 100 characters.".into());
            }
            if p == 0 && self.hand.caption(0).len() > 5000 {
                v.push("The YouTube description is longer than 5000 characters.".into());
            }
            if p == 0 && post.tag_line(0).len() > 500 {
                v.push("The YouTube tags are longer than 500 characters.".into());
            }
        }
        v
    }

    /// The videos to make (the main one in each shape the platforms need, and
    /// each Short ticked) and the post file's place; the export settings stay as they were.
    pub(super) fn handover_jobs(&mut self, ed: &Editor) -> Result<(Vec<ExportJob>, Made), String> {
        self.hand.sync_shorts(ed);
        self.hand.refresh(&self.chapters(ed));
        let keep = (self.size, self.fill, self.codec, self.quality, self.loudness, self.wav, self.path.clone(), self.media);
        let dir = self.path.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Tiephoid".into());
        let platforms = (0..PLATFORMS.len()).filter(|&p| self.hand.posts[p].on).fold(0u8, |a, p| a | 1 << p);
        // (What to make: the item, its range, the platforms, vertical, the file's name.)
        let mut plan: Vec<(Item, MediaSel, (f64, f64), u8, bool, String)> = Vec::new();
        if self.hand.main {
            let shapes: Vec<bool> = [false, true].into_iter().filter(|&t| (0..PLATFORMS.len()).any(|p| platforms & (1 << p) != 0 && self.hand.posts[p].tall == t)).collect();
            for &tall in &shapes {
                let mask = (0..PLATFORMS.len()).filter(|&p| platforms & (1 << p) != 0 && self.hand.posts[p].tall == tall).fold(0u8, |a, p| a | 1 << p);
                // (The main video keeps its name; a second, vertical one says so.)
                let name = if tall && shapes.len() > 1 { format!("{stem} Vertical") } else { stem.clone() };
                plan.push((Item::Main, MediaSel::Whole, self.main_range(ed), mask, tall, name));
            }
        }
        for short in self.hand.shorts.iter().filter(|x| x.on) {
            if let Some(sh) = ed.shots.iter().find(|x| x.id == short.id) {
                plan.push((Item::Short(sh.id), MediaSel::Shot(sh.id), (sh.start, sh.end), platforms, true, format!("{stem} {}", safe_file_name(&sh.name))));
            }
        }
        let mut jobs = Vec::new();
        let mut videos = Vec::new();
        let mut taken: Vec<PathBuf> = Vec::new();
        let mut failed = None;
        for (item, media, range, mask, tall, name) in plan {
            self.media = media;
            (self.size, self.fill) = if tall { (5, true) } else { (1, false) };
            (self.codec, self.quality, self.loudness, self.wav) = (VideoCodec::H264, Quality::High, Some(-14.0), false);
            let refs: Vec<&Path> = taken.iter().map(|p| p.as_path()).collect();
            self.path = free_variant(&dir.join(format!("{name}.mp4")), &refs);
            let (ow, oh) = self.out_size(ed);
            match self.job(ed, range, ow, oh) {
                Ok(j) => jobs.push(j),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
            taken.push(self.path.clone());
            let secs = (ed.to_play(range.1) - ed.to_play(range.0)).max(0.0);
            videos.push(MadeVideo { path: self.path.clone(), item, mask, size: (ow, oh), secs });
        }
        (self.size, self.fill, self.codec, self.quality, self.loudness, self.wav, self.path, self.media) = keep;
        if let Some(e) = failed {
            return Err(e);
        }
        let refs: Vec<&Path> = taken.iter().map(|p| p.as_path()).collect();
        let post_file = free_variant(&dir.join(format!("{stem} - post.txt")), &refs);
        let pdf_file = free_variant(&dir.join(format!("{stem} - post.pdf")), &refs);
        let (yr, mo, d) = crate::app::office::today();
        let (h, mi) = crate::app::office::now_hm();
        let names = ed.shots.iter().map(|x| (x.id, x.name.clone())).collect();
        let made_on = format!("{yr:04}-{mo:02}-{d:02} {h:02}:{mi:02}");
        let (chapters, chapters_note) = (self.chapters(ed), self.chapters_note(ed));
        Ok((jobs, Made { videos, post_file, pdf_file, names, fps: ed.fps, made_on, chapters, chapters_note, written: None, written_at: String::new() }))
    }

    /// The button: a window saying what is wrong for the platforms ticked
    /// (to put right, or to make anyway), else starts making.
    pub(super) fn start_handover(&mut self, ed: &Editor) {
        let (stop, look) = self.handover_warnings(ed);
        self.up.told = stop.clone();
        if !stop.is_empty() || !look.is_empty() {
            self.warn = Some(Warn { stop, look, then: None });
            return;
        }
        self.make_handover(ed);
    }

    /// Makes the videos (and then the post document).
    pub(super) fn make_handover(&mut self, ed: &Editor) {
        self.warn = None;
        match self.handover_jobs(ed) {
            Err(e) => self.up.told.push(e),
            Ok((jobs, made)) => {
                self.hand.made = Some(made);
                self.done = None;
                self.run(jobs.into());
            }
        }
    }

    /// The videos are done: the post document goes beside them.
    pub(super) fn after_handover(&mut self) {
        if self.hand.made.as_ref().is_some_and(|m| m.written.is_none()) && matches!(self.done, Some(Ok(_))) {
            self.write_post();
        }
    }

    /// (Re)writes the post document from the words as they are now: the PDF,
    /// the text or both (Preferences > Export).
    pub(super) fn write_post(&mut self) {
        let Some(m) = self.hand.made.as_ref() else { return };
        let fmt = self.hand.doc.0;
        let mut res: Result<(), String> = Ok(());
        if fmt != 0 {
            let text = self.hand.text_of(m).replace('\n', if cfg!(windows) { "\r\n" } else { "\n" });
            res = res.and(crate::app::safe_write::write_atomic(&m.post_file, text).map_err(|e| e.to_string()));
        }
        if fmt != 1 {
            let pdf = self.hand.pdf_of(m);
            res = res.and(crate::app::safe_write::write_atomic(&m.pdf_file, pdf).map_err(|e| e.to_string()));
        }
        let (h, mi) = crate::app::office::now_hm();
        if let Some(m) = self.hand.made.as_mut() {
            m.written = Some(res);
            m.written_at = format!("{h:02}:{mi:02}");
        }
    }

    /// The post document's files, as Preferences > Export say.
    pub(super) fn post_files(&self) -> Vec<PathBuf> {
        let Some(m) = &self.hand.made else { return Vec::new() };
        match self.hand.doc.0 {
            1 => vec![m.post_file.clone()],
            2 => vec![m.pdf_file.clone(), m.post_file.clone()],
            _ => vec![m.pdf_file.clone()],
        }
    }

    /// Back to the pages, the posts as they were.
    pub(super) fn start_over(&mut self) {
        self.hand.made = None;
        self.done = None;
        self.running = None;
        self.error = None;
    }

    /// How many video files the button makes now.
    fn videos_planned(&self) -> usize {
        let on: Vec<&Post> = self.hand.posts.iter().filter(|p| p.on).collect();
        let shapes = [false, true].iter().filter(|&&t| on.iter().any(|p| p.tall == t)).count();
        (if self.hand.main { shapes } else { 0 }) + if on.is_empty() { 0 } else { self.hand.shorts.iter().filter(|x| x.on).count() }
    }

    /// The buttons under a platform's page.
    pub(super) fn handover_footer(&mut self, ui: &mut Ui, ed: &Editor, footer: Rect) -> ExportUi {
        let s = ui.s();
        let rh = 24 * s;
        let mut right = footer.right();
        let mut place = |ui: &Ui, label: &str| {
            let w = (ui.measure(label) + 24 * s).max(84 * s);
            right -= w + 8 * s;
            Rect::new(right + 8 * s, footer.bottom() - rh, w, rh)
        };
        let mut result = ExportUi::None;
        if self.done.is_some() && self.hand.made.is_some() {
            let r = place(ui, "Close");
            if ui.accent_button(id("exp-close"), r, "Close") {
                result = ExportUi::Close;
            }
            let r = place(ui, "Start over");
            if ui.button(id("exp-ho-again"), r, "Start over") {
                self.start_over();
            }
            ui.tip(r, "Back to the pages, to change something and make it again");
            return result;
        }
        let n = self.videos_planned();
        let label = match n {
            0 | 1 => "Make the video and post document".to_string(),
            n => format!("Make {n} videos and the post document"),
        };
        let r = place(ui, &label);
        if ui.accent_button(id("exp-ho-make"), r, &label) {
            self.start_handover(ed);
        }
        let names: Vec<&str> = self.hand.posts.iter().enumerate().filter(|(_, p)| p.on).map(|(i, _)| PLATFORMS[i].0).collect();
        ui.tip(r, &if names.is_empty() { "Tick \"Post here\" on a platform's page first".to_string() } else { format!("For {}: the videos ticked, and one post document with everything to paste", names.join(", ")) });
        let r = place(ui, "Cancel");
        if ui.button(id("exp-cancel0"), r, "Cancel") {
            result = ExportUi::Close;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog() -> (Editor, ExportDialog) {
        let mut ed = Editor::default();
        (ed.width, ed.height, ed.fps) = (1920, 1080, 30.0);
        // (A title: nothing to wait for.)
        let design = crate::app::design::builtin_presets()[0].clone();
        ed.titles.push(crate::app::titles::Title { start: 0.0, end: 5.0, design });
        (ed.mark_in, ed.mark_out) = (Some(0.0), Some(5.0));
        let mut p = crate::app::prefs::Prefs::default();
        p.socials = crate::app::social::posts::example();
        let d = ExportDialog::new(&ed, &p);
        (ed, d)
    }

    /// YouTube wide, TikTok and Instagram vertical: two videos, each for its platforms.
    #[test]
    fn one_video_a_shape_and_one_post_file() {
        let (ed, mut d) = dialog();
        let before = (d.size, d.fill, d.path.clone());
        for p in [0, 1, 2] {
            d.hand.seen(p);
        }
        d.hand.posts[0].tags.set("beach, road trip");
        d.hand.posts[1].tags.set("beach, road trip");
        let (jobs, m) = d.handover_jobs(&ed).unwrap();
        assert_eq!(jobs.len(), 2);
        assert_eq!((m.videos[0].mask, m.videos[0].size), (1, (1920, 1080)));
        assert_eq!((m.videos[1].mask, m.videos[1].size), (0b110, (1080, 1920)));
        let stem = d.path.file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(file_name(&m.videos[0].path), format!("{stem}.mp4"));
        assert_eq!(file_name(&m.videos[1].path), format!("{stem} Vertical.mp4"));
        assert!(jobs[1].fill && jobs[1].settings.codec == VideoCodec::H264);
        assert_eq!(before, (d.size, d.fill, d.path.clone()), "the Exporting half's settings stay");
        // The PDF: an upload-page link and a copy box for each part, a bookmark each.
        let pdf: String = d.hand.pdf_of(&m).iter().map(|&b| if b < 128 { b as char } else { '?' }).collect();
        assert!(pdf.contains("/URI (https://studio.youtube.com)") && pdf.contains("/URI (https://www.tiktok.com/upload)") && !pdf.contains("facebook.com)"));
        assert!(pdf.matches("/FT /Tx").count() >= 8 && pdf.matches("/Parent").count() >= 3, "boxes and bookmarks");
        let t = &d.hand.text_of(&m);
        assert!(t.contains("==== YouTube ====") && t.contains("==== TikTok ====") && !t.contains("==== Facebook"), "{t}");
        assert!(t.contains("Tags ---\nbeach, road trip") && t.contains("#beach #roadtrip"), "{t}");
        assert!(t.contains("https://www.tiktok.com/upload"), "{t}");
        // The settings chosen in Tiephoid.
        assert!(t.contains("Visibility: Private") && t.contains("Allow Duet: Yes") && t.contains("Share to Facebook: No"), "{t}");
        // The list it names, all its links (only that list).
        let yt = &t[t.find("==== YouTube").unwrap()..t.find("==== TikTok").unwrap()];
        assert!(yt.contains("https://tiktok.com/@weekendtrips\nhttps://facebook.com/weekendtrips") && !yt.contains("kick.com"), "{yt}");
        // The box keeps the codes; what is posted has them filled in, and the
        // look below the box says which code gave which lines.
        assert!(d.hand.posts[0].text.text.contains("{Socials_YT}") && !d.hand.caption(0).contains("{Socials_YT}"));
        let shown = d.hand.shown(0);
        assert!(shown.iter().any(|l| l.code.as_deref() == Some("{Socials_YT}") && l.text == "https://tiktok.com/@weekendtrips"), "{shown:?}");
    }

    /// Named for the project (not the first post's title); YouTube's chapters
    /// in the description, or what to add, or why there are none.
    #[test]
    fn the_post_document_is_named_for_the_project_and_lists_chapters() {
        let (mut ed, mut d) = dialog();
        // (No clips: the timeline's length is its duration.)
        (ed.duration, ed.mark_out) = (100.0, Some(100.0));
        d.suggest_title("Beach trip");
        d.hand.posts[0].title.set("Something else");
        assert_eq!(d.hand.name, "Beach trip");
        d.hand.seen(0);
        ed.add_chapter(30.0);
        let (_, m) = d.handover_jobs(&ed).unwrap();
        assert!(m.chapters.is_empty() && m.chapters_note.contains("at least 3"), "{}", m.chapters_note);
        let t = d.hand.text_of(&m);
        assert!(t.starts_with("Tiephoid post document: Beach trip\n") && t.contains("Chapters: 2 chapters marked"), "{t}");
        ed.add_chapter(60.0);
        let (_, m) = d.handover_jobs(&ed).unwrap();
        assert!(m.chapters.contains("00:30") && m.chapters_note.is_empty(), "{} / {:?}", m.chapters_note, d.main_range(&ed));
        // Not added by themselves: without {Chapters} the list is there to paste.
        let t = d.hand.text_of(&m);
        assert!(t.contains("--- Chapters (not in the description") && t.contains("01:00"), "{t}");
        // With {Chapters}: in the description.
        d.hand.posts[0].text.set("My own words\n\n{Chapters}");
        let t = d.hand.text_of(&m);
        assert!(t.contains("My own words\n\nCHAPTERS:\n00:00 Intro") && t.contains("Chapters: 3, in the description above"), "{t}");
        let pdf: String = d.hand.pdf_of(&m).iter().map(|&b| if b < 128 { b as char } else { '?' }).collect();
        assert!(pdf.contains("(Post document: Beach trip)") && pdf.contains("/URI (file:///"), "the name and the folder link");
    }

    /// Exporting: chapter markers YouTube won't take open the window first;
    /// Export anyway goes on.
    #[test]
    fn exporting_asks_about_chapters_youtube_wont_take() {
        let (mut ed, mut d) = dialog();
        (ed.duration, ed.mark_out) = (100.0, Some(100.0));
        assert_eq!(d.ask_first(&ed, Go::Export), Some(Go::Export), "no chapters: straight on");
        ed.add_chapter(30.0);
        assert_eq!(d.ask_first(&ed, Go::Export), None);
        let w = d.warn.as_ref().expect("the window");
        assert!(w.then == Some(Go::Export) && w.look[0].contains("YouTube chapters"), "{:?}", w.look);
    }

    /// The whole way: both videos made, then the post file beside them.
    #[test]
    fn making_writes_the_videos_then_the_post_file() {
        let (mut ed, mut d) = dialog();
        ed.mark_out = Some(0.5);
        d.hand.media = MediaSel::InOut;
        d.hand.seen(0);
        d.hand.seen(1);
        let dir = std::env::temp_dir().join(format!("tie-make-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        d.path = dir.join("Trip.mp4");
        let (mut jobs, made) = d.handover_jobs(&ed).unwrap();
        for j in &mut jobs {
            // (Tiephoid's own encoder: the same on every PC, no graphics card.)
            j.settings.own_encoder = true;
        }
        let (videos, post) = (made.videos.iter().map(|v| v.path.clone()).collect::<Vec<_>>(), made.pdf_file.clone());
        d.hand.made = Some(made);
        d.run(jobs.into());
        let t0 = Instant::now();
        while d.is_running() && t0.elapsed().as_secs() < 120 {
            d.step();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let ok = videos.iter().all(|v| std::fs::metadata(v).is_ok_and(|m| m.len() > 1000)) && post.is_file();
        let done = format!("{:?}", d.done);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "{done} {videos:?}");
        assert!(matches!(d.hand.made.as_ref().and_then(|m| m.written.as_ref()), Some(Ok(()))));
    }

    /// "All Cobble Finite E3" with the Socials Bonk and Dunk ticked: a Short
    /// each, named after the main video, in the post file with their own titles.
    #[test]
    fn socials_ticked_become_shorts_named_after_the_main_video() {
        let (mut ed, mut d) = dialog();
        for (id, name, a) in [(7, "Bonk", 1.0), (8, "Dunk", 2.0), (9, "Skip", 3.0)] {
            ed.shots.push(crate::app::shots::Shot { id, name: name.into(), start: a, end: a + 0.5 });
        }
        d.path = std::env::temp_dir().join("no-such-dir-tie").join("All Cobble Finite E3.mp4");
        d.hand.seen(0);
        d.hand.seen(1);
        d.hand.sync_shorts(&ed);
        for x in d.hand.shorts.iter_mut().filter(|x| x.id != 9) {
            x.on = true;
        }
        d.hand.shorts[1].title.set("The dunk");
        let (jobs, m) = d.handover_jobs(&ed).unwrap();
        let names: Vec<String> = m.videos.iter().map(|v| file_name(&v.path)).collect();
        assert_eq!(names, ["All Cobble Finite E3.mp4", "All Cobble Finite E3 Vertical.mp4", "All Cobble Finite E3 Bonk.mp4", "All Cobble Finite E3 Dunk.mp4"]);
        assert_eq!(jobs.len(), 4);
        assert!(jobs[2].social && jobs[2].fill, "a Short uses the Social's framing");
        assert_eq!((m.videos[2].mask, m.videos[2].size), (0b11, (1080, 1920)));
        let t = &d.hand.text_of(&m);
        assert!(t.contains("#### Short: Bonk ####") && t.contains("#### Short: The dunk ####"), "{t}");
        let dunk = &t[t.find("Short: The dunk").unwrap()..];
        assert!(dunk.contains("--- Title ---\nThe dunk") && dunk.contains("Posted as: a Short"), "{dunk}");
        // Only the Shorts: no main video.
        d.hand.main = false;
        let (jobs, _) = d.handover_jobs(&ed).unwrap();
        assert_eq!(jobs.len(), 2);
        d.hand.shorts.iter_mut().for_each(|x| x.on = false);
        d.start_handover(&ed);
        assert!(d.up.told.iter().any(|t| t.contains("main video or a Social")), "{:?}", d.up.told);
    }

    #[test]
    fn nothing_is_made_until_it_is_right() {
        let (ed, mut d) = dialog();
        d.start_handover(&ed);
        assert!(d.up.told[0].contains("Post here") && d.running.is_none());
        assert!(d.warn.as_ref().is_some_and(|w| w.stop[0].contains("Post here")), "a window says so");
        d.hand.seen(3);
        d.hand.posts[3].title.set("");
        d.start_handover(&ed);
        assert!(d.up.told.iter().any(|t| t.contains("Facebook video a title")), "{:?}", d.up.told);
        // Put right, but a chapter too few for YouTube: worth a look, made anyway if wanted.
        d.hand.posts[3].title.set("Beach");
        let mut ed = ed;
        (ed.duration, ed.mark_out) = (100.0, Some(100.0));
        d.hand.seen(0);
        ed.add_chapter(30.0);
        d.warn = None;
        d.start_handover(&ed);
        let w = d.warn.as_ref().expect("a window");
        assert!(w.stop.is_empty() && w.look.iter().any(|t| t.starts_with("YouTube chapters:")), "{:?}", w.look);
        assert!(d.running.is_none(), "nothing made until Make them anyway");
    }

    /// A sample post document to look at: TIEPHOID_POST_PDF=<out.pdf>
    /// [TIEPHOID_POST_LETTER=1] cargo test post_doc_sample -- --ignored
    #[test]
    #[ignore]
    fn post_doc_sample() {
        let Ok(out) = std::env::var("TIEPHOID_POST_PDF") else { return };
        let (mut ed, mut d) = dialog();
        ed.shots.push(crate::app::shots::Shot { id: 7, name: "The dunk".into(), start: 1.0, end: 2.5 });
        d.path = std::env::temp_dir().join("Beach trip.mp4");
        for p in 0..4 {
            d.hand.seen(p);
            d.hand.posts[p].title.set("Beach trip: sunset run");
            d.hand.posts[p].tags.set("beach, road trip, sunset");
        }
        d.hand.sync_shorts(&ed);
        d.hand.shorts.iter_mut().for_each(|x| x.on = true);
        d.hand.doc.1 = std::env::var("TIEPHOID_POST_LETTER").map_or(0, |_| 1);
        let (_, m) = d.handover_jobs(&ed).unwrap();
        std::fs::write(out, d.hand.pdf_of(&m)).unwrap();
    }

    /// Written when the videos are done (the PDF and the text, as Preferences
    /// say), from the words as they are then; Update writes later changes in.
    #[test]
    fn the_post_file_is_written_when_the_videos_are_done() {
        let (ed, mut d) = dialog();
        d.hand.seen(1);
        d.hand.doc.0 = 2;
        let dir = std::env::temp_dir().join(format!("tie-post-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        d.path = dir.join("Trip.mp4");
        let (_, m) = d.handover_jobs(&ed).unwrap();
        let (file, pdf) = (m.post_file.clone(), m.pdf_file.clone());
        d.hand.made = Some(m);
        d.after_handover();
        assert!(!file.exists() && !pdf.exists(), "not before the videos are done");
        // Typed while the videos were being made: in the document.
        d.hand.posts[1].tags.set("sunset");
        d.done = Some(Ok("done".into()));
        d.after_handover();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let pdf_ok = std::fs::read(&pdf).is_ok_and(|b| b.starts_with(b"%PDF-1.7"));
        // Changed after: Update writes it in.
        d.hand.posts[1].tags.set("sunrise");
        d.write_post();
        let again = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("TikTok") && text.contains("#sunset") && file_name(&file) == "Trip - post.txt", "{text}");
        assert!(pdf_ok && file_name(&pdf) == "Trip - post.pdf");
        assert!(again.contains("#sunrise") && !again.contains("#sunset"), "{again}");
    }
}
