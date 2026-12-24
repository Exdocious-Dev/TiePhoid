// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The post document as a PDF: a first page with how to post, the videos
//! and (when wanted) a contents list linking to each part; then a part for
//! each video and platform: its upload page (a link), numbered steps, and a
//! copy box for each thing to paste (click in it, Ctrl+A, Ctrl+C).

use super::{chapters_where, length, Chapters, Field, Handover, Item, MadeVideo, SITES};
use crate::app::pdf::{self, Doc, Rgb};
use crate::app::social::{self, Facts, Level, PLATFORMS};

/// Page margin (points).
const M: f32 = 50.0;
const INK: Rgb = Rgb(0.12, 0.12, 0.14);
const DIM: Rgb = Rgb(0.38, 0.38, 0.42);
const LINK: Rgb = Rgb(0.05, 0.33, 0.75);
const RULE: Rgb = Rgb(0.8, 0.8, 0.8);
const WARN: Rgb = Rgb(0.72, 0.1, 0.1);
const CAUTION: Rgb = Rgb(0.6, 0.38, 0.0);

/// Words flowing down the pages.
struct Flow {
    d: Doc,
    page: usize,
    y: f32,
    boxes: usize,
}

impl Flow {
    fn width(&self) -> f32 {
        self.d.w - 2.0 * M
    }

    /// The lowest place words go (the page number below it).
    fn bottom(&self) -> f32 {
        self.d.h - M - 10.0
    }

    /// Room for `h` more, or a new page.
    fn need(&mut self, h: f32) {
        if self.y + h > self.bottom() {
            self.page = self.d.add_page();
            self.y = M;
        }
    }

    fn gap(&mut self, h: f32) {
        self.y += h;
    }

    /// Wrapped words, `indent` in from the margin.
    fn para(&mut self, s: &str, size: f32, bold: bool, c: Rgb, indent: f32) {
        let lead = size * 1.4;
        for line in pdf::wrap(s, size, bold, self.width() - indent) {
            self.need(lead);
            self.d.text(self.page, M + indent, self.y + size, size, bold, c, &line);
            self.y += lead;
        }
    }

    /// `label` then `url` as a link (blue, underlined) on one line.
    fn link_line(&mut self, label: &str, url: &str, size: f32) {
        let lead = size * 1.5;
        self.need(lead);
        let lw = pdf::width(label, size, true);
        self.d.text(self.page, M, self.y + size, size, true, INK, label);
        let x = M + lw + 4.0;
        let uw = pdf::width(url, size, false);
        self.d.text(self.page, x, self.y + size, size, false, LINK, url);
        self.d.hline(self.page, x, x + uw, self.y + size + 1.5, 0.6, LINK);
        self.d.link_uri(self.page, x - 2.0, self.y - 1.0, uw + 4.0, size + 4.0, url);
        self.y += lead;
    }

    /// A heading over a copy box holding `value` (several lines tall when it
    /// has them, at least `min_lines`).
    fn copy_box(&mut self, label: &str, value: &str, min_lines: usize, multiline: bool) {
        let size = 10.0;
        let lead = size * 1.2;
        let w = self.width();
        let lines = if multiline { pdf::wrap(value, size, false, w - 6.0).len().max(min_lines) } else { 1 };
        // (A very long one scrolls in its box, which fits on a page.)
        let most = self.bottom() - M - 40.0;
        let h = (lines as f32 * lead + 8.0).min(most);
        self.need(16.0 + h + 12.0);
        self.d.text(self.page, M, self.y + 10.0, 10.0, true, INK, label);
        self.y += 15.0;
        let name = format!("box{}", self.boxes);
        self.boxes += 1;
        self.d.field(self.page, M, self.y, w, h, &name, value, size, multiline);
        self.y += h + 12.0;
    }

    /// "Open the folder": opens `dir` in the computer's file manager (the
    /// reader asks first).
    fn folder_link(&mut self, dir: &std::path::Path) {
        let (size, label) = (10.0, "Open the folder with the videos");
        self.need(size * 1.6);
        let w = pdf::width(label, size, false);
        self.d.text(self.page, M, self.y + size, size, false, LINK, label);
        self.d.hline(self.page, M, M + w, self.y + size + 1.5, 0.6, LINK);
        self.d.link_file(self.page, M - 2.0, self.y - 1.0, w + 4.0, size + 4.0, dir);
        self.y += size * 1.6;
    }

    /// A thin rule across the page.
    fn rule(&mut self) {
        self.need(12.0);
        self.y += 4.0;
        let (page, y) = (self.page, self.y);
        self.d.hline(page, M, self.d.w - M, y, 0.5, RULE);
        self.y += 8.0;
    }
}

/// The PDF's bytes: for the videos made (`names` gives each Short's title).
#[allow(clippy::too_many_arguments)]
pub(super) fn pdf(h: &Handover, videos: &[MadeVideo], names: &dyn Fn(u64) -> String, made_on: &str, fps: f64, size: (f32, f32), contents: bool, (chapters, note): (&str, &str)) -> Vec<u8> {
    let name = &h.name;
    let mut d = Doc::new(size, &format!("Post document: {name}"));
    let first = d.add_page();
    let mut f = Flow { d, page: first, y: M, boxes: 0 };
    f.para(&format!("Post document: {name}"), 20.0, true, INK, 0.0);
    f.para(&format!("Made {made_on} with Tiephoid."), 10.0, false, DIM, 0.0);
    f.gap(8.0);
    f.para("How to post", 13.0, true, INK, 0.0);
    for step in [
        "1. Pick a platform below (or in your reader's bookmarks).",
        "2. Click its upload page link: it opens in your browser. Sign in there if it asks.",
        "3. Upload the video named on its page. Its full path is in a box: copy it into the browser's window for picking the file.",
        "4. Copy each box into the same field on the site: click in the box, press Ctrl+A (only that box's words are picked), then Ctrl+C, and paste on the site with Ctrl+V.",
        "5. Set what is listed, then schedule it or publish it.",
    ] {
        f.para(step, 10.0, false, INK, 8.0);
    }
    f.gap(4.0);
    f.para(
        "Why by hand: the platforms restrict posting from other programs, and doing it safely for you needs servers with security checks. Until Tiephoid has those, this document is the simplest and safest way to post.",
        9.0,
        false,
        DIM,
        0.0,
    );
    f.rule();
    f.para("Videos", 13.0, true, INK, 0.0);
    if let Some(dir) = videos.first().and_then(|v| v.path.parent()) {
        f.folder_link(dir);
        // (Web browsers don't open folders from a document: by hand there.)
        f.para("In a web browser that link only opens a tab. Then copy this box, press Windows+E, then Ctrl+L, Ctrl+V and Enter:", 9.0, false, DIM, 0.0);
        f.copy_box("Folder with the videos", &dir.display().to_string(), 1, false);
    }
    for v in videos {
        f.para(&format!("{}   ({} x {}, {})", super::file_name(&v.path), v.size.0, v.size.1, length(v.secs)), 10.0, false, INK, 8.0);
    }
    // What is posted where: each video once, each platform it is for.
    let mut items: Vec<Item> = Vec::new();
    for v in videos {
        if !items.contains(&v.item) {
            items.push(v.item);
        }
    }
    let parts: Vec<(Item, usize)> = items.iter().flat_map(|&it| h.posts.iter().enumerate().filter(|(_, x)| x.on).map(move |(p, _)| (it, p))).filter(|&(it, p)| videos.iter().any(|v| v.item == it && v.mask & (1 << p) != 0)).collect();
    let head_of = |it: Item| match it {
        Item::Main => "Main video".to_string(),
        Item::Short(id) => format!("Short: {}", names(id)),
    };
    // The contents: each part (its link is added once its page is known)
    // and its upload page.
    let mut entries: Vec<(usize, f32, f32)> = Vec::new();
    if contents {
        f.rule();
        f.para("Contents", 13.0, true, INK, 0.0);
        for &(it, p) in &parts {
            f.need(16.0);
            let label = format!("{} - {}", PLATFORMS[p].0, head_of(it));
            let lw = pdf::width(&label, 11.0, false);
            f.d.text(f.page, M + 8.0, f.y + 11.0, 11.0, false, LINK, &label);
            entries.push((f.page, f.y, lw));
            let open = "Open upload page";
            let ow = pdf::width(open, 10.0, false);
            let x = f.d.w - M - ow;
            f.d.text(f.page, x, f.y + 11.0, 10.0, false, LINK, open);
            f.d.hline(f.page, x, x + ow, f.y + 12.5, 0.6, LINK);
            f.d.link_uri(f.page, x - 2.0, f.y - 1.0, ow + 4.0, 15.0, SITES[p].url);
            f.y += 17.0;
        }
    }
    let mut starts: Vec<(usize, f32)> = Vec::new();
    for &(it, p) in &parts {
        let Some(v) = videos.iter().find(|v| v.item == it && v.mask & (1 << p) != 0) else { continue };
        let post = &h.posts[p];
        let (platform, site) = (PLATFORMS[p].0, &SITES[p]);
        f.page = f.d.add_page();
        f.y = M;
        starts.push((f.page, f.y));
        // The platform's colour along the top, its name and the video.
        let w = f.width();
        f.d.fill(f.page, M, M - 16.0, w, 5.0, Rgb::of(crate::ui::theme::PLATFORM_COLORS[p]));
        let head = format!("{platform} - {}", head_of(it));
        f.d.bookmark(&head, f.page, f.y);
        f.para(&head, 18.0, true, INK, 0.0);
        f.gap(4.0);
        f.link_line("1. Open the upload page:", site.url, 11.0);
        let tall = v.size.1 > v.size.0;
        let posted = match (p, tall) {
            (0, true) => ", posted as a Short",
            (3, true) | (2, _) => ", posted as a Reel",
            _ => "",
        };
        f.para(&format!("2. Upload this video ({} x {}, {}{posted}):", v.size.0, v.size.1, length(v.secs)), 11.0, true, INK, 0.0);
        f.copy_box("Video file", &v.path.display().to_string(), 1, false);
        if let Some(dir) = v.path.parent() {
            f.y -= 6.0;
            f.folder_link(dir);
            f.gap(4.0);
        }
        f.para(&format!("3. Copy each box into the same field on {platform} (click in it, Ctrl+A, Ctrl+C):"), 11.0, true, INK, 0.0);
        let (title, text) = match it {
            Item::Main => (post.title.text.trim().to_string(), h.caption(p)),
            Item::Short(id) => {
                let t = names(id);
                let text = h.short_caption(p, &t);
                (t, text)
            }
        };
        // (TikTok and Instagram have a caption and no title.)
        if p == 0 || p == 3 {
            f.copy_box("Title", &title, 1, true);
        }
        f.copy_box(if p == 0 || p == 3 { "Description" } else { "Caption" }, &text, 4, true);
        if p == 0 && !post.tag_line(0).is_empty() {
            f.copy_box("Tags", &post.tag_line(0), 1, true);
        }
        // YouTube makes chapters from the description.
        if p == 0 && it == Item::Main {
            match chapters_where(&post.text.text, chapters, note) {
                Chapters::In(n) => f.para(&format!("Chapters: {n}, in the description above (YouTube makes them from it)."), 10.0, false, DIM, 0.0),
                Chapters::Missing(_) => {
                    let list = chapters.trim();
                    f.copy_box("Chapters (not in the description, which has no {Chapters}: paste them at its end if you want them)", list, list.lines().count(), true);
                }
                Chapters::Note => f.para(&format!("Chapters: {note}"), 10.0, false, CAUTION, 0.0),
                Chapters::None => {}
            }
            f.gap(4.0);
        }
        f.para(&format!("4. Set on {platform}:"), 11.0, true, INK, 0.0);
        for (fd, val) in site.fields.iter().zip(&post.vals) {
            let label = match fd {
                Field::Pick(l, _) | Field::Tick(l, _) | Field::Text(l, _) => *l,
            };
            let shown = val.shown(fd);
            match fd {
                // (Words of your own: in a box to copy.)
                Field::Text(..) if !shown.is_empty() => f.copy_box(label, &shown, 1, false),
                Field::Text(..) => f.para(&format!("{label}: (nothing set)"), 10.0, false, DIM, 8.0),
                _ => f.para(&format!("{label}: {shown}"), 10.0, false, INK, 8.0),
            }
        }
        if !site.there.is_empty() {
            f.gap(4.0);
            f.para(&format!("Choose on {platform} itself:"), 10.0, true, INK, 0.0);
            for c in site.there {
                f.para(&format!("- {c}"), 10.0, false, INK, 8.0);
            }
        }
        // The platform's rules, for this video's shape and length.
        let bytes = std::fs::metadata(&v.path).map(|m| m.len() as f64).unwrap_or(12e6 * v.secs / 8.0);
        let facts = Facts { width: v.size.0, height: v.size.1, secs: v.secs, bytes, fps, bars: false };
        f.gap(4.0);
        f.para(&format!("{platform}'s rules for this video:"), 10.0, true, INK, 0.0);
        for (level, note) in social::check_on(p, tall, &facts) {
            let (tag, col) = match level {
                Level::Good => ("OK", INK),
                Level::Note => ("Note", CAUTION),
                Level::Stop => ("Problem", WARN),
            };
            f.para(&format!("{tag}: {note}"), 10.0, false, col, 8.0);
        }
        f.gap(4.0);
        f.para(&format!("5. Schedule it or publish it on {platform}."), 11.0, true, INK, 0.0);
        if contents {
            f.gap(6.0);
            f.need(16.0);
            let back = "Back to the contents";
            let bw = pdf::width(back, 10.0, false);
            f.d.text(f.page, M, f.y + 10.0, 10.0, false, LINK, back);
            f.d.link_to(f.page, M - 2.0, f.y - 1.0, bw + 4.0, 14.0, first, M);
            f.y += 16.0;
        }
    }
    // The contents lines lead to their parts.
    for (&(pg, y, lw), &(to, top)) in entries.iter().zip(&starts) {
        f.d.link_to(pg, M + 6.0, y - 1.0, lw + 4.0, 15.0, to, top);
    }
    let mut d = f.d;
    let n = d.page_count();
    for i in 0..n {
        let t = format!("Page {} of {n}", i + 1);
        let tw = pdf::width(&t, 8.0, false);
        let (w, h) = (d.w, d.h);
        d.text(i, w - M - tw, h - M + 14.0, 8.0, false, DIM, &t);
        d.text(i, M, h - M + 14.0, 8.0, false, DIM, &format!("Post document: {name}"));
    }
    d.finish()
}
