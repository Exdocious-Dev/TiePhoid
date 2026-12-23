// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Posting by hand: each platform has a page in Social uploading with its
//! title, description (from Preferences > Socials, codes filled in) and tags.
//! One button makes the video in each shape the ticked platforms need and a
//! post file beside it with everything to paste on each platform's own
//! upload page, which a button then opens. Nothing goes online by itself.

use super::*;
use crate::app::social::{self, posts::{Defaults, Flipped}, Facts, Kind, Level, PLATFORMS};
use crate::platform::secrets::open_browser;

/// A platform's own upload page and what is chosen there.
struct Site {
    url: &'static str,
    choose: &'static [&'static str],
}

const SITES: [Site; 4] = [
    Site {
        url: "https://studio.youtube.com",
        choose: &[
            "Visibility: Private, Unlisted, Public, or Scheduled for later",
            "Audience: whether it is made for kids (YouTube has to know)",
            "Altered or synthetic content: say so if something realistic was changed or made with AI",
            "Thumbnail, playlists, end screen and cards (optional)",
        ],
    },
    Site {
        url: "https://www.tiktok.com/upload",
        choose: &["Who can watch it", "Whether comments, Duet and Stitch are allowed", "Content disclosure, if it promotes a brand, product or service", "The AI-generated label, if it applies", "The cover picture"],
    },
    Site {
        url: "https://www.instagram.com",
        choose: &["Post it as a Reel (the + button, then Reel)", "The cover picture", "Whether it is shared to Facebook too", "The AI label, if it applies", "People and a location (optional)"],
    },
    Site {
        url: "https://www.facebook.com",
        choose: &["Post it from your Page or your profile", "Who can see it", "As a Reel or a video", "The AI label, if it applies"],
    },
];

/// One platform's post.
pub(super) struct Post {
    /// Made and written into the post file.
    pub on: bool,
    /// Its page was opened (it is ticked the first time).
    seen: bool,
    pub title: TextField,
    pub text: TextField,
    /// The description as last filled in from the defaults (renewed while untouched).
    filled: String,
    /// The description picked from Preferences > Socials (None: the platform's default).
    pub desc: Option<usize>,
    /// Links ticked in or out for this video against their default.
    pub flipped: Flipped,
    pub tags: TextField,
    /// Vertical 9:16 (Short, Reel) instead of 16:9.
    pub tall: bool,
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
            desc: None,
            flipped: Flipped::new(),
            tags: field("", 500),
            // (TikTok and Instagram are vertical.)
            tall: tall || p == 1 || p == 2,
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

    /// What goes in the description box on the platform.
    fn caption(&self, p: usize) -> String {
        let (text, tags) = (self.text.text.trim(), self.tag_line(p));
        match (p, text.is_empty(), tags.is_empty()) {
            (0, ..) | (_, _, true) => text.to_string(),
            (_, true, false) => tags,
            _ => format!("{text}\n\n{tags}"),
        }
    }
}

/// The posts, their defaults, and what was made.
pub(super) struct Handover {
    pub posts: Vec<Post>,
    pub defaults: Defaults,
    /// Being made or made: each video file with the platforms it is for, and the post file.
    pub made: Option<Made>,
    /// The project's office and episode (for {S#E#} and the other office codes).
    office: Option<(crate::app::office::Office, crate::app::office::EpisodeInfo)>,
}

pub(super) struct Made {
    pub videos: Vec<(PathBuf, u8, (usize, usize))>,
    pub post_file: PathBuf,
    /// The post file's words, written once the videos are done.
    pub text: String,
    /// It was written (or why not).
    pub written: Option<Result<(), String>>,
}

impl Handover {
    pub fn new(ed: &Editor, defaults: Defaults, title: &str) -> Handover {
        let tall = ed.height > ed.width;
        let office = ed.episode.as_ref().and_then(|ep| crate::app::office::load(&ep.office).map(|o| (o, ep.clone())));
        Handover { posts: (0..PLATFORMS.len()).map(|p| Post::new(p, title, tall)).collect(), defaults, made: None, office }
    }

    /// Platform `p`'s description as its picks fill it in now.
    fn wanted(&self, p: usize, chapters: &str) -> String {
        let post = &self.posts[p];
        let office = |code: &str| self.office.as_ref().and_then(|(o, ep)| crate::app::office::code(code, o, ep));
        self.defaults.fill_from(post.desc, p, &post.title.text, chapters, &post.flipped, &office)
    }

    /// Each description from the defaults, codes filled in, unless the user
    /// changed it (or is typing in it).
    pub fn refresh(&mut self, chapters: &str) {
        for p in 0..self.posts.len() {
            let want = self.wanted(p, chapters);
            let post = &mut self.posts[p];
            if !post.text.focused && post.text.text == post.filled && want != post.filled {
                post.text.set(&want);
                post.filled = want;
            }
        }
    }

    /// Platform `p`'s description filled in again from the defaults, even if it was changed.
    pub fn renew(&mut self, p: usize, chapters: &str) {
        let want = self.wanted(p, chapters);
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
                if post.desc.is_some_and(|i| i >= d.descriptions.len()) {
                    post.desc = None;
                }
                post.flipped.clear();
            }
        }
    }

    /// A platform's page was opened.
    pub fn seen(&mut self, p: usize) {
        if let Some(post) = self.posts.get_mut(p).filter(|x| !x.seen) {
            (post.seen, post.on) = (true, true);
        }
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

/// The post file: a part for each platform with its file, upload page, words and choices.
pub(super) fn post_text(h: &Handover, videos: &[(PathBuf, u8, (usize, usize))], secs: f64, made_on: &str) -> String {
    let mut o = String::new();
    let name = h.posts.iter().find(|p| p.on).map_or(String::new(), |p| p.title.text.trim().to_string());
    o.push_str(&format!("Tiephoid post file: {name}\nMade {made_on}. For each platform: open its upload page, upload the video named, copy the words below into it, and choose the settings listed.\n"));
    for (p, post) in h.posts.iter().enumerate().filter(|(_, x)| x.on) {
        let (platform, site) = (PLATFORMS[p].0, &SITES[p]);
        let video = videos.iter().find(|v| v.1 & (1 << p) != 0);
        o.push_str(&format!("\n\n==================== {platform} ====================\n\n"));
        if let Some((path, _, (w, h))) = video {
            o.push_str(&format!("Video: {} ({w} x {h}, {})\n", file_name(path), length(secs)));
        }
        o.push_str(&format!("Upload page: {}\n", site.url));
        // TikTok and Instagram have a caption and no title.
        if p == 0 || p == 3 {
            o.push_str(&format!("\n--- Title ---\n{}\n", post.title.text.trim()));
        }
        let caption = post.caption(p);
        o.push_str(&format!("\n--- {} ---\n{}\n", if p == 0 || p == 3 { "Description" } else { "Caption" }, if caption.is_empty() { "(none)" } else { &caption }));
        if p == 0 && !post.tag_line(0).is_empty() {
            o.push_str(&format!("\n--- Tags ---\n{}\n", post.tag_line(0)));
        }
        o.push_str(&format!("\n--- Choose on {platform} ---\n"));
        for c in site.choose {
            o.push_str(&format!("- {c}\n"));
        }
    }
    o
}

impl ExportDialog {
    /// Preferences > Socials as they are now (they may change while the window is open).
    pub fn socials_defaults(&mut self, d: &Defaults) {
        self.hand.set_defaults(d);
    }

    /// The big platform buttons were put away: a page for one platform shows.
    pub(super) fn ducked(&self) -> bool {
        self.tab == Tab::Social && self.up.chosen
    }

    /// The shape the window plays and makes now: (size, fill).
    pub(super) fn shown_shape(&self, ed: &Editor) -> ((usize, usize), bool) {
        if self.tab == Tab::Social && self.up.chosen && !self.direct() {
            let tall = self.exporting_shot() || self.hand.posts[self.up.platform].tall;
            return (if tall { (1080, 1920) } else { (1920, 1080) }, tall);
        }
        (self.out_size(ed), self.fill)
    }

    /// The page for the picked platform, from `y`; the y below it.
    pub(super) fn handover_form(&mut self, ui: &mut Ui, ed: &Editor, x: i32, mut y: i32, w: i32) -> i32 {
        let (th, s) = (ui.th, ui.s());
        let rh = 24 * s;
        let step = rh + 6 * s;
        let p = self.up.platform;
        let name = PLATFORMS[p].0;
        if self.is_running() || self.done.is_some() {
            return self.handover_progress(ui, x, y, w);
        }
        self.hand.seen(p);
        let head = format!("{name}");
        ui.c.text(x, y, &head, 2 * s, th.text);
        let cr = Rect::new(x + crate::gfx::font::measure(&head, 2 * s) + 16 * s, y + 4 * s, (ui.measure("Post here") + 30 * s).min(w), rh);
        ui.checkbox(id("exp-ho-on"), cr, "Post here", &mut self.hand.posts[p].on);
        ui.tip(cr, &format!("Make the video for {name} and put its part in the post file"));
        y += crate::gfx::font::line_height(2 * s) + 8 * s;
        let later = if p == 0 { format!(" Uploading straight to YouTube from Tiephoid is work in progress, being finalised for ease of use and security (by {}).", social::EXPECTED) } else { String::new() };
        let about = format!("Tiephoid makes the video for {name} and a post file with everything below. Then open {name}'s upload page and copy it in.{later}");
        y += ui.text_wrap(Rect::new(x, y, w, 4 * rh), &about, th.text_dim) + 10 * s;

        let form = FormCol::new(ui, x, w, &["Shape", "Range", "Title", "Description", "Hashtags"]);
        // The shape: YouTube and Facebook pick; TikTok and Instagram are vertical.
        let r = form.label(ui, y, rh, "Shape");
        if self.exporting_shot() {
            ui.text_left(r, "Vertical 1080 x 1920 (a Social is always vertical)", th.text);
        } else if p == 0 || p == 3 {
            let (a, b) = if p == 0 { ("Video 16:9", "Short 9:16") } else { ("Video 16:9", "Reel 9:16") };
            if let Some(left) = form::pair(ui, id("exp-ho-shape"), r, a, b, !self.hand.posts[p].tall) {
                self.hand.posts[p].tall = !left;
            }
        } else {
            ui.text_left(r, "Vertical 1080 x 1920", th.text);
        }
        y += step;
        self.range_row(ui, ed, &form, y, rh);
        y += step;
        // YouTube's own rules for the shape and length.
        if p == 0 {
            let cx = form.x + form.label_w + form.gap;
            let kind = if self.hand.posts[0].tall || self.exporting_shot() { Kind::Short } else { Kind::Video };
            for (level, text) in social::check(kind, &self.post_facts(ed, kind == Kind::Short)) {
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
        let r = form.label(ui, y, rh, "Title");
        field_edge(ui, r);
        self.hand.posts[p].title.ui(ui, r, "What people see first");
        ui.tip(r, if p == 1 || p == 2 { "Used for {Title} in the description and the file names" } else { "Up to 100 characters" });
        y += step;
        // The description from Preferences > Socials, codes filled in, renewed while nobody typed in it.
        let chapters = self.chapters(ed);
        self.hand.refresh(&chapters);
        let label = if p == 0 || p == 3 { "Description" } else { "Caption" };
        // Which of your descriptions, and filling it in again.
        let choices = self.hand.defaults.description_choices(p);
        let r = form.label(ui, y, rh, label);
        if choices.is_empty() {
            ui.text_left(r, "Make your own in Options > Preferences > Socials", th.text_faint);
        } else {
            let names: Vec<&str> = choices.iter().map(|c| c.1.as_str()).collect();
            let cur = self.hand.posts[p].desc.or_else(|| self.hand.defaults.default_description(p)).and_then(|i| choices.iter().position(|c| c.0 == i)).unwrap_or(0);
            let rb = ui.measure("Refresh") + 24 * s;
            let sr = Rect::new(r.x, r.y, (r.w - rb - 8 * s).min(260 * s), rh);
            if let Some(k) = form::select(ui, id("exp-ho-desc"), sr, &names, cur) {
                if k != cur {
                    self.hand.posts[p].desc = Some(choices[k].0);
                    self.hand.posts[p].flipped.clear();
                    self.hand.renew(p, &chapters);
                }
            }
            ui.tip(sr, "Which of your descriptions (Preferences > Socials) this video starts with");
            let br = Rect::new(sr.right() + 8 * s, r.y, rb, rh);
            if ui.button(id("exp-ho-renew"), br, "Refresh") {
                self.hand.renew(p, &chapters);
            }
            ui.tip(br, "Fill it in again from Preferences > Socials as they are now (what you typed in it here goes)");
        }
        y += step;
        // The links of the lists it uses: in or out for this video.
        let template = self.hand.posts[p].desc.or_else(|| self.hand.defaults.default_description(p)).and_then(|i| self.hand.defaults.descriptions.get(i)).map(|d| d.text.clone()).unwrap_or_default();
        let lists = self.hand.defaults.lists_in(&template);
        if !lists.is_empty() {
            let cx = form.x + form.label_w + form.gap;
            let cw = x + w - cx;
            let mut changed = false;
            for (l, g) in lists {
                let gr = self.hand.defaults.groups(l)[g].clone();
                ui.text_left(Rect::new(cx, y, cw, 18 * s), &format!("{{{}}}", gr.code()), th.text_dim);
                y += 20 * s;
                let mut px = cx;
                for (k, link) in gr.links.iter().enumerate().filter(|(_, k)| !k.url.trim().is_empty()) {
                    let shown = link.url.trim().trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
                    let bw = (ui.measure(shown) + 30 * s).min(cw);
                    if px > cx && px + bw > cx + cw {
                        px = cx;
                        y += rh + 2 * s;
                    }
                    let mut v = self.hand.defaults.link_in(l, g, k, &self.hand.posts[p].flipped);
                    let cr = Rect::new(px, y, bw, rh);
                    if ui.checkbox(id_n("exp-ho-link", (l as usize) * 100_000 + g * 100 + k), cr, shown, &mut v) {
                        let f = &mut self.hand.posts[p].flipped;
                        if !f.remove(&(l, g, k)) {
                            f.insert((l, g, k));
                        }
                        changed = true;
                    }
                    ui.tip(cr, if link.on { "In by default: untick to leave it out of this video" } else { "Optional: tick to add it to this video" });
                    px += bw + 8 * s;
                }
                y += rh + 6 * s;
            }
            if changed {
                self.hand.renew(p, &chapters);
            }
        }
        let post = &mut self.hand.posts[p];
        let r = Rect::new(form.x + form.label_w + form.gap, y, x + w - (form.x + form.label_w + form.gap), 130 * s);
        field_edge(ui, r);
        post.text.area(ui, r, "Set your own starting descriptions in Options > Preferences > Socials");
        ui.tip(r, if p == 0 { "Chapters on the timeline are added for YouTube. Your own starting text: Preferences > Socials." } else { "Your own starting text: Preferences > Socials" });
        y += r.h + 2 * s;
        let count = format!("{} characters{}", post.caption(p).chars().count(), if p == 0 { " of 5000" } else { "" });
        ui.text_left(Rect::new(r.x, y, r.w, 16 * s), &count, th.text_faint);
        y += 22 * s;
        let r = form.label(ui, y, rh, if p == 0 { "Tags" } else { "Hashtags" });
        field_edge(ui, r);
        post.tags.ui(ui, r, "dogs, beach, road trip");
        ui.tip(r, if p == 0 { "Words people search for, a comma between them (500 characters in all)" } else { "Words with a comma between them; they become #hashtags at the end of the caption" });
        y += step + 6 * s;
        // What is chosen on the platform itself.
        let head = format!("Chosen on {name} when you post");
        ui.text_left(Rect::new(x, y, w, 18 * s), &head, th.text_dim);
        ui.c.hline(x + ui.measure(&head) + 10 * s, x + w, y + 9 * s, s, th.border);
        y += 24 * s;
        for c in SITES[p].choose {
            y += ui.text_wrap(Rect::new(x + 10 * s, y, w - 10 * s, 3 * rh), &format!("- {c}"), th.text) + 2 * s;
        }
        y + 10 * s
    }

    /// The timeline's chapter list for the range (YouTube's form).
    fn chapters(&self, ed: &Editor) -> String {
        let (a, b) = self.range(ed);
        crate::app::chapters::youtube_chapters(&ed.played_markers(), (ed.to_play(a), ed.to_play(b))).unwrap_or_default()
    }

    /// The planned video for one platform.
    fn post_facts(&self, ed: &Editor, tall: bool) -> Facts {
        let (a, b) = self.range(ed);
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
            (None, _) => ("Making the video...".to_string(), th.text),
            (Some(Err(e)), _) => (format!("It couldn't be made: {e}"), th.warn_text),
            (_, Some(Err(e))) => (format!("The videos are made, but the post file couldn't be written: {e}"), th.warn_text),
            _ => ("Ready to post.".to_string(), th.ok_text),
        };
        y += ui.text_wrap(Rect::new(x, y, w, 6 * rh), &head, col) + 8 * s;
        let dir = m.post_file.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let mut files = vec![format!("In {}:", dir.display())];
        files.extend(m.videos.iter().map(|v| format!("  {}", file_name(&v.0))));
        files.push(format!("  {} (everything to paste, for each platform)", file_name(&m.post_file)));
        for f in &files {
            y += ui.text_wrap(Rect::new(x, y, w, 3 * rh), f, th.text_dim) + 2 * s;
        }
        if self.done.is_none() || failed {
            return y + 6 * s;
        }
        y += 10 * s;
        let fr = Rect::new(x, y, ui.measure("Show the folder") + 24 * s, rh);
        if ui.button(id("exp-ho-folder"), fr, "Show the folder") {
            if let Err(e) = crate::app::office::open_folder(&dir) {
                self.error = Some(e);
            }
        }
        y += rh + 12 * s;
        let mut opened = None;
        for (p, post) in self.hand.posts.iter().enumerate().filter(|(_, x)| x.on) {
            let label = format!("Open {}'s upload page", PLATFORMS[p].0);
            let r = Rect::new(x, y, (ui.measure(&label) + 24 * s).min(w), rh);
            if ui.button(id_n("exp-ho-site", p), r, &label) {
                opened = Some(SITES[p].url);
            }
            ui.tip(r, &format!("Opens {} in your browser. The words for \"{}\" are in the post file.", SITES[p].url, post.title.text.trim()));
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
        for (p, post) in self.hand.posts.iter().enumerate().filter(|(_, x)| x.on) {
            let name = PLATFORMS[p].0;
            if (p == 0 || p == 3) && post.title.text.trim().is_empty() {
                v.push(format!("Give the {name} video a title."));
            }
            if p == 0 && post.title.text.trim().chars().count() > 100 {
                v.push("The YouTube title is longer than 100 characters.".into());
            }
            if p == 0 && post.caption(0).len() > 5000 {
                v.push("The YouTube description is longer than 5000 characters.".into());
            }
            if p == 0 && post.tag_line(0).len() > 500 {
                v.push("The YouTube tags are longer than 500 characters.".into());
            }
        }
        v
    }

    /// The videos to make (one a shape) and the post file's place; the export settings stay as they were.
    pub(super) fn handover_jobs(&mut self, ed: &Editor) -> Result<(Vec<ExportJob>, Made), String> {
        self.hand.refresh(&self.chapters(ed));
        let shot = self.exporting_shot();
        let keep = (self.size, self.fill, self.codec, self.quality, self.loudness, self.wav, self.path.clone());
        let dir = self.path.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let stem = self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Tiephoid".into());
        let mut jobs = Vec::new();
        let mut videos = Vec::new();
        let mut taken: Vec<PathBuf> = Vec::new();
        for tall in [false, true] {
            let on: Vec<usize> = (0..PLATFORMS.len()).filter(|&p| self.hand.posts[p].on && (self.hand.posts[p].tall || shot) == tall).collect();
            if on.is_empty() {
                continue;
            }
            let names: Vec<&str> = on.iter().map(|&p| PLATFORMS[p].0).collect();
            (self.size, self.fill) = if tall { (5, true) } else { (1, false) };
            (self.codec, self.quality, self.loudness, self.wav) = (VideoCodec::H264, Quality::High, Some(-14.0), false);
            let refs: Vec<&Path> = taken.iter().map(|p| p.as_path()).collect();
            self.path = free_variant(&dir.join(format!("{stem} - {}.mp4", names.join(" + "))), &refs);
            let (ow, oh) = self.out_size(ed);
            let job = self.job(ed, self.range(ed), ow, oh);
            taken.push(self.path.clone());
            videos.push((self.path.clone(), on.iter().fold(0u8, |a, p| a | 1 << p), (ow, oh)));
            match job {
                Ok(j) => jobs.push(j),
                Err(e) => {
                    (self.size, self.fill, self.codec, self.quality, self.loudness, self.wav, self.path) = keep;
                    return Err(e);
                }
            }
        }
        (self.size, self.fill, self.codec, self.quality, self.loudness, self.wav, self.path) = keep;
        let refs: Vec<&Path> = taken.iter().map(|p| p.as_path()).collect();
        let post_file = free_variant(&dir.join(format!("{stem} - post.txt")), &refs);
        let (a, b) = self.range(ed);
        let secs = (ed.to_play(b) - ed.to_play(a)).max(0.0);
        let (yr, mo, d) = crate::app::office::today();
        let (h, mi) = crate::app::office::now_hm();
        let text = post_text(&self.hand, &videos, secs, &format!("{yr:04}-{mo:02}-{d:02} {h:02}:{mi:02}"));
        Ok((jobs, Made { videos, post_file, text, written: None }))
    }

    /// The button: says what is missing, or starts making.
    pub(super) fn start_handover(&mut self, ed: &Editor) {
        self.up.told = self.handover_problems();
        if !self.up.told.is_empty() {
            return;
        }
        match self.handover_jobs(ed) {
            Err(e) => self.up.told.push(e),
            Ok((jobs, made)) => {
                self.hand.made = Some(made);
                self.done = None;
                self.run(jobs.into());
            }
        }
    }

    /// The videos are done: the post file goes beside them.
    pub(super) fn after_handover(&mut self) {
        let Some(m) = self.hand.made.as_mut().filter(|m| m.written.is_none()) else { return };
        if matches!(self.done, Some(Ok(_))) {
            m.written = Some(crate::app::safe_write::write_atomic(&m.post_file, m.text.replace('\n', if cfg!(windows) { "\r\n" } else { "\n" })).map_err(|e| e.to_string()));
        }
    }

    /// Back to the pages, the posts as they were.
    pub(super) fn start_over(&mut self) {
        self.hand.made = None;
        self.done = None;
        self.running = None;
        self.error = None;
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
        let n = self.hand.posts.iter().filter(|p| p.on).count();
        let shapes = [false, true].iter().filter(|&&t| self.hand.posts.iter().any(|p| p.on && (p.tall || self.exporting_shot()) == t)).count();
        let label = if shapes > 1 { "Make the videos and post file" } else { "Make the video and post file" };
        let r = place(ui, label);
        if ui.accent_button(id("exp-ho-make"), r, label) {
            self.start_handover(ed);
        }
        let names: Vec<&str> = self.hand.posts.iter().enumerate().filter(|(_, p)| p.on).map(|(i, _)| PLATFORMS[i].0).collect();
        ui.tip(r, &if n == 0 { "Tick \"Post here\" on a platform's page first".to_string() } else { format!("For {}: one video for each shape, and one post file with everything to paste", names.join(", ")) });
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
        assert_eq!((m.videos[0].1, m.videos[0].2), (1, (1920, 1080)));
        assert_eq!((m.videos[1].1, m.videos[1].2), (0b110, (1080, 1920)));
        assert!(file_name(&m.videos[1].0).ends_with(" - TikTok + Instagram.mp4"), "{:?}", m.videos);
        assert!(jobs[1].fill && jobs[1].settings.codec == VideoCodec::H264);
        assert_eq!(before, (d.size, d.fill, d.path.clone()), "the Exporting half's settings stay");
        let t = &m.text;
        assert!(t.contains("==== YouTube ====") && t.contains("==== TikTok ====") && !t.contains("==== Facebook"), "{t}");
        assert!(t.contains("Tags ---\nbeach, road trip") && t.contains("#beach #roadtrip"), "{t}");
        assert!(t.contains("https://www.tiktok.com/upload"), "{t}");
        // The list's links that are in; an optional one only when ticked.
        let yt = &t[t.find("==== YouTube").unwrap()..t.find("==== TikTok").unwrap()];
        assert!(yt.contains("https://tiktok.com/@weekendtrips\nhttps://facebook.com/weekendtrips") && !yt.contains("kick.com"), "{yt}");
        d.hand.posts[0].flipped.insert((social::posts::List::Socials, 0, 3));
        d.hand.renew(0, "");
        assert!(d.hand.posts[0].text.text.contains("https://kick.com/weekendtrips"));
    }

    /// The whole way: both videos made, then the post file beside them.
    #[test]
    fn making_writes_the_videos_then_the_post_file() {
        let (mut ed, mut d) = dialog();
        ed.mark_out = Some(0.5);
        d.media = MediaSel::InOut;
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
        let (videos, post) = (made.videos.iter().map(|v| v.0.clone()).collect::<Vec<_>>(), made.post_file.clone());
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

    #[test]
    fn nothing_is_made_until_it_is_right() {
        let (ed, mut d) = dialog();
        d.start_handover(&ed);
        assert!(d.up.told[0].contains("Post here") && d.running.is_none());
        d.hand.seen(3);
        d.hand.posts[3].title.set("");
        d.start_handover(&ed);
        assert!(d.up.told.iter().any(|t| t.contains("Facebook video a title")), "{:?}", d.up.told);
    }

    #[test]
    fn the_post_file_is_written_when_the_videos_are_done() {
        let (ed, mut d) = dialog();
        d.hand.seen(1);
        let dir = std::env::temp_dir().join(format!("tie-post-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        d.path = dir.join("Trip.mp4");
        let (_, m) = d.handover_jobs(&ed).unwrap();
        let file = m.post_file.clone();
        d.hand.made = Some(m);
        d.after_handover();
        assert!(!file.exists(), "not before the videos are done");
        d.done = Some(Ok("done".into()));
        d.after_handover();
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(text.contains("TikTok") && file_name(&file) == "Trip - post.txt", "{text}");
    }
}
