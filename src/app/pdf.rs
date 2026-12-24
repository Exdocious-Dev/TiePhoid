// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! A small PDF writer (PDF 1.7, ISO 32000-1): pages of text in the standard
//! Helvetica fonts (every PDF reader has them, nothing is embedded), filled
//! boxes and lines, links (to web pages and to places in the document),
//! bookmarks, and copy boxes: text form fields, so a box's words can be
//! selected on their own (click in it, Ctrl+A) and copied whole, in any
//! script (their words are kept as Unicode).
//!
//! Places are given from the top of the page down (y grows downwards), in
//! points (1/72 inch).

/// A colour, 0.0 to 1.0 a channel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub f32, pub f32, pub f32);

impl Rgb {
    /// From 0xRRGGBB (the alpha byte, if any, is left out).
    pub fn of(c: u32) -> Rgb {
        Rgb(((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0)
    }
}

/// Where a link goes.
enum Target {
    Uri(String),
    /// A page and a place on it (from the top).
    Place(usize, f32),
}

struct Link {
    page: usize,
    rect: [f32; 4],
    to: Target,
}

struct Field {
    page: usize,
    rect: [f32; 4],
    name: String,
    value: String,
    size: f32,
    multiline: bool,
}

/// A document being made.
pub struct Doc {
    /// Page size in points.
    pub w: f32,
    pub h: f32,
    pages: Vec<String>,
    links: Vec<Link>,
    fields: Vec<Field>,
    marks: Vec<(String, usize, f32)>,
    title: String,
}

/// A4 and US Letter, in points.
pub const A4: (f32, f32) = (595.0, 842.0);
pub const LETTER: (f32, f32) = (612.0, 792.0);

impl Doc {
    pub fn new((w, h): (f32, f32), title: &str) -> Doc {
        Doc { w, h, pages: Vec::new(), links: Vec::new(), fields: Vec::new(), marks: Vec::new(), title: title.to_string() }
    }

    /// A new page at the end; its number (from 0).
    pub fn add_page(&mut self) -> usize {
        self.pages.push(String::new());
        self.pages.len() - 1
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    fn y(&self, top: f32) -> f32 {
        self.h - top
    }

    /// Text with its baseline `base` from the top; characters outside the
    /// fonts' set show as '?'.
    pub fn text(&mut self, page: usize, x: f32, base: f32, size: f32, bold: bool, c: Rgb, s: &str) {
        let y = self.y(base);
        let op = format!("BT /{} {} Tf {} {} {} rg {} {} Td {} Tj ET\n", if bold { "F2" } else { "F1" }, n(size), n(c.0), n(c.1), n(c.2), n(x), n(y), lit(s));
        self.pages[page].push_str(&op);
    }

    /// A filled box (`top` its top edge).
    pub fn fill(&mut self, page: usize, x: f32, top: f32, w: f32, h: f32, c: Rgb) {
        let y = self.y(top + h);
        let op = format!("{} {} {} rg {} {} {} {} re f\n", n(c.0), n(c.1), n(c.2), n(x), n(y), n(w), n(h));
        self.pages[page].push_str(&op);
    }

    /// A line across, `top` from the top.
    pub fn hline(&mut self, page: usize, x0: f32, x1: f32, top: f32, width: f32, c: Rgb) {
        let y = self.y(top);
        let op = format!("{} {} {} RG {} w {} {} m {} {} l S\n", n(c.0), n(c.1), n(c.2), n(width), n(x0), n(y), n(x1), n(y));
        self.pages[page].push_str(&op);
    }

    /// A box that opens `url` when clicked.
    pub fn link_uri(&mut self, page: usize, x: f32, top: f32, w: f32, h: f32, url: &str) {
        let rect = self.rect(x, top, w, h);
        self.links.push(Link { page, rect, to: Target::Uri(url.to_string()) });
    }

    /// A box that opens a folder (or file) on this computer when clicked
    /// (the reader asks first; some don't follow such links).
    pub fn link_file(&mut self, page: usize, x: f32, top: f32, w: f32, h: f32, path: &std::path::Path) {
        self.link_uri(page, x, top, w, h, &file_url(path));
    }

    /// A box that goes to `to_top` on page `to` when clicked.
    pub fn link_to(&mut self, page: usize, x: f32, top: f32, w: f32, h: f32, to: usize, to_top: f32) {
        let rect = self.rect(x, top, w, h);
        self.links.push(Link { page, rect, to: Target::Place(to, to_top) });
    }

    /// A bookmark (the reader's side list) to `top` on `page`.
    pub fn bookmark(&mut self, title: &str, page: usize, top: f32) {
        self.marks.push((title.to_string(), page, top));
    }

    /// A copy box holding `value`: its words selectable on their own.
    /// `name` must be unique in the document.
    #[allow(clippy::too_many_arguments)]
    pub fn field(&mut self, page: usize, x: f32, top: f32, w: f32, h: f32, name: &str, value: &str, size: f32, multiline: bool) {
        let rect = self.rect(x, top, w, h);
        // The box drawn on the page too (some readers draw only the words).
        let y = self.y(top + h);
        let op = format!("0.97 0.97 0.96 rg 0.62 0.62 0.6 RG 0.8 w {} {} {} {} re B\n", n(x), n(y), n(w), n(h));
        self.pages[page].push_str(&op);
        self.fields.push(Field { page, rect, name: name.to_string(), value: value.to_string(), size, multiline });
    }

    fn rect(&self, x: f32, top: f32, w: f32, h: f32) -> [f32; 4] {
        [x, self.y(top + h), x + w, self.y(top)]
    }

    /// The PDF file's bytes.
    pub fn finish(&self) -> Vec<u8> {
        // Object numbers: 1 catalog, 2 pages, 3 / 4 the fonts, 5 the information,
        // then each page and its content, the links, the fields and their
        // looks, the bookmarks.
        let np = self.pages.len().max(1);
        let page_id = |i: usize| 6 + 2 * i;
        let mut next = 6 + 2 * np;
        let link0 = next;
        next += self.links.len();
        let field0 = next;
        next += 2 * self.fields.len();
        let marks0 = next;
        let n_objs = next + if self.marks.is_empty() { 0 } else { 1 + self.marks.len() };
        let mut objs: Vec<Vec<u8>> = vec![Vec::new(); n_objs];
        let field_ids: Vec<usize> = (0..self.fields.len()).map(|k| field0 + 2 * k).collect();
        let refs = |ids: &[usize]| ids.iter().map(|i| format!("{i} 0 R")).collect::<Vec<_>>().join(" ");
        // The catalog: pages, the form (its boxes' look made by the reader
        // too, so every script shows), the bookmarks.
        let mut cat = String::from("<< /Type /Catalog /Pages 2 0 R");
        if !self.fields.is_empty() {
            cat += &format!(" /AcroForm << /Fields [{}] /NeedAppearances true /DA (/Helv 0 Tf 0 g) /DR << /Font << /Helv 3 0 R >> >> >>", refs(&field_ids));
        }
        if !self.marks.is_empty() {
            cat += &format!(" /Outlines {marks0} 0 R /PageMode /UseOutlines");
        }
        cat += " >>";
        objs[1] = cat.into_bytes();
        let kids: Vec<usize> = (0..np).map(page_id).collect();
        objs[2] = format!("<< /Type /Pages /Kids [{}] /Count {np} >>", refs(&kids)).into_bytes();
        objs[3] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec();
        objs[4] = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".to_vec();
        objs[5] = format!("<< /Title {} /Producer (Tiephoid) >>", utf16(&self.title)).into_bytes();
        let dest = |pg: usize, top: f32| format!("[{} 0 R /XYZ 0 {} null]", page_id(pg.min(np - 1)), n(self.h - top + 4.0));
        for i in 0..np {
            let mut annots: Vec<usize> = (0..self.links.len()).filter(|&k| self.links[k].page == i).map(|k| link0 + k).collect();
            annots.extend((0..self.fields.len()).filter(|&k| self.fields[k].page == i).map(|k| field_ids[k]));
            let an = if annots.is_empty() { String::new() } else { format!(" /Annots [{}]", refs(&annots)) };
            objs[page_id(i)] = format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R{an} >>",
                n(self.w),
                n(self.h),
                page_id(i) + 1
            )
            .into_bytes();
            objs[page_id(i) + 1] = stream("", self.pages.get(i).map_or("", |s| s.as_str()).as_bytes());
        }
        for (k, l) in self.links.iter().enumerate() {
            let to = match &l.to {
                Target::Uri(u) => format!("/A << /S /URI /URI {} >>", lit(u)),
                Target::Place(pg, top) => format!("/Dest {}", dest(*pg, *top)),
            };
            objs[link0 + k] = format!("<< /Type /Annot /Subtype /Link /Rect [{}] /Border [0 0 0] {to} >>", rect_s(&l.rect)).into_bytes();
        }
        for (k, f) in self.fields.iter().enumerate() {
            let id = field_ids[k];
            // Multiline (4096), no spell check (4194304).
            let flags = if f.multiline { 4096 } else { 0 } | 4194304;
            let da = format!("/Helv {} Tf 0 g", n(f.size));
            objs[id] = format!(
                "<< /Type /Annot /Subtype /Widget /FT /Tx /T {} /V {} /DA {} /Rect [{}] /F 4 /P {} 0 R /Ff {flags} /BS << /W 1 /S /S >> /MK << /BG [0.97 0.97 0.96] /BC [0.62 0.62 0.6] >> /AP << /N {} 0 R >> >>",
                lit(&f.name),
                utf16(&f.value),
                lit(&da),
                rect_s(&f.rect),
                page_id(f.page.min(np - 1)),
                id + 1
            )
            .into_bytes();
            // Its look for readers that don't make their own: the words in
            // Helvetica, wrapped to the box.
            let (bw, bh) = (f.rect[2] - f.rect[0], f.rect[3] - f.rect[1]);
            let lead = f.size * 1.2;
            let lines = if f.multiline { wrap(&f.value, f.size, false, bw - 6.0) } else { vec![f.value.replace('\n', " ")] };
            let mut c = format!("/Tx BMC q 1 1 {} {} re W n BT /Helv {} Tf 0 g {} TL 3 {} Td\n", n(bw - 2.0), n(bh - 2.0), n(f.size), n(lead), n(bh - 2.0 - f.size));
            for (i, line) in lines.iter().enumerate() {
                if (i as f32 + 1.0) * lead > bh + lead {
                    break;
                }
                c += &format!("{}{} Tj\n", if i > 0 { "T* " } else { "" }, lit(line));
            }
            c += "ET Q EMC\n";
            objs[id + 1] = stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 {} {}] /Resources << /Font << /Helv 3 0 R >> >>", n(bw), n(bh)), c.as_bytes());
        }
        if !self.marks.is_empty() {
            let m = self.marks.len();
            objs[marks0] = format!("<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {m} >>", marks0 + 1, marks0 + m).into_bytes();
            for (k, (t, pg, top)) in self.marks.iter().enumerate() {
                let mut o = format!("<< /Title {} /Parent {marks0} 0 R /Dest {}", utf16(t), dest(*pg, *top));
                if k > 0 {
                    o += &format!(" /Prev {} 0 R", marks0 + k);
                }
                if k + 1 < m {
                    o += &format!(" /Next {} 0 R", marks0 + k + 2);
                }
                o += " >>";
                objs[marks0 + 1 + k] = o.into_bytes();
            }
        }
        let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
        let mut offsets = vec![0usize; n_objs];
        for (i, o) in objs.iter().enumerate().skip(1) {
            offsets[i] = out.len();
            out.extend_from_slice(format!("{i} 0 obj\n").as_bytes());
            out.extend_from_slice(o);
            out.extend_from_slice(b"\nendobj\n");
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {n_objs}\n0000000000 65535 f \n").as_bytes());
        for off in offsets.iter().skip(1) {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {n_objs} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        out
    }
}

fn stream(dict: &str, body: &[u8]) -> Vec<u8> {
    let mut o = format!("<< {dict}{}/Length {} >>\nstream\n", if dict.is_empty() { "" } else { " " }, body.len()).into_bytes();
    o.extend_from_slice(body);
    o.extend_from_slice(b"\nendstream");
    o
}

fn rect_s(r: &[f32; 4]) -> String {
    r.iter().map(|v| n(*v)).collect::<Vec<_>>().join(" ")
}

/// A number as PDF writes it (at most two decimals, no exponent).
fn n(v: f32) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r == r.trunc() { format!("{}", r as i64) } else { format!("{r:.2}").trim_end_matches('0').to_string() }
}

/// The WinAnsi byte for `c` (the standard fonts' set), if it has one.
fn win_ansi(c: char) -> Option<u8> {
    let u = c as u32;
    match u {
        0x20..=0x7E | 0xA0..=0xFF => Some(u as u8),
        _ => Some(match c {
            '€' => 0x80,
            '‚' => 0x82,
            'ƒ' => 0x83,
            '„' => 0x84,
            '…' => 0x85,
            '†' => 0x86,
            '‡' => 0x87,
            'ˆ' => 0x88,
            '‰' => 0x89,
            'Š' => 0x8A,
            '‹' => 0x8B,
            'Œ' => 0x8C,
            'Ž' => 0x8E,
            '‘' => 0x91,
            '’' => 0x92,
            '“' => 0x93,
            '”' => 0x94,
            '•' => 0x95,
            '–' => 0x96,
            '—' => 0x97,
            '˜' => 0x98,
            '™' => 0x99,
            'š' => 0x9A,
            '›' => 0x9B,
            'œ' => 0x9C,
            'ž' => 0x9E,
            'Ÿ' => 0x9F,
            _ => return None,
        }),
    }
}

/// A literal string in the fonts' set: ( ) \ escaped, other bytes past
/// ASCII as octal, characters outside the set as '?'.
fn lit(s: &str) -> String {
    let mut o = String::from("(");
    for c in s.chars() {
        let b = if c == '\t' { b' ' } else { win_ansi(c).unwrap_or(b'?') };
        match b {
            b'(' | b')' | b'\\' => {
                o.push('\\');
                o.push(b as char);
            }
            0x20..=0x7E => o.push(b as char),
            b => o += &format!("\\{b:03o}"),
        }
    }
    o.push(')');
    o
}

/// Any text, kept whole: UTF-16 with its byte-order mark, as hex.
fn utf16(s: &str) -> String {
    let mut o = String::from("<FEFF");
    for u in s.encode_utf16() {
        o += &format!("{u:04X}");
    }
    o.push('>');
    o
}

/// Helvetica's advance widths (1/1000 of the size) for ' ' to '~', from
/// the font's published metrics; regular, then bold.
const HELV: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556, 333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
const HELV_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 238, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667, 611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 333, 278, 333, 584, 556, 333, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556, 278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];

/// How wide `s` is at `size` (letters past ASCII: about a lower-case letter's width).
pub fn width(s: &str, size: f32, bold: bool) -> f32 {
    let t = if bold { &HELV_BOLD } else { &HELV };
    s.chars()
        .map(|c| match c as u32 {
            0x20..=0x7E => t[c as usize - 0x20] as f32,
            _ if matches!(c, '—' | '…' | '‰') => 1000.0,
            _ if matches!(c, '‘' | '’' | '‚' | '•') => 350.0,
            _ => 556.0,
        })
        .sum::<f32>()
        * size
        / 1000.0
}

/// `s` in lines that fit `w` at `size`: its own line breaks kept, long
/// words broken where they must be.
pub fn wrap(s: &str, size: f32, bold: bool, w: f32) -> Vec<String> {
    let mut out = Vec::new();
    for para in s.split('\n') {
        let mut line = String::new();
        for word in para.split(' ') {
            let try_ = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if width(&try_, size, bold) <= w || line.is_empty() && word.is_empty() {
                line = try_;
                continue;
            }
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            // A word longer than the line: in pieces.
            let mut piece = String::new();
            for c in word.chars() {
                piece.push(c);
                if width(&piece, size, bold) > w && piece.chars().count() > 1 {
                    let last = piece.pop().unwrap_or(' ');
                    out.push(std::mem::take(&mut piece));
                    piece.push(last);
                }
            }
            line = piece;
        }
        out.push(line);
    }
    out
}

/// `path` as a file:/// address (forward slashes, anything else than letters,
/// digits and - . _ ~ / : as %XX of its UTF-8 bytes).
pub fn file_url(path: &std::path::Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !s.starts_with('/') {
        out.push('/');
    }
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document with a page, text, a link, a copy box and a bookmark: a
    /// well-formed file (every object where the table says, the counts right).
    #[test]
    fn a_document_is_well_formed() {
        let mut d = Doc::new(A4, "Trip (été) 🎬");
        let p = d.add_page();
        d.text(p, 50.0, 60.0, 18.0, true, Rgb(0.0, 0.0, 0.0), "Post document (x) \\ é – ok");
        d.link_uri(p, 50.0, 70.0, 100.0, 14.0, "https://studio.youtube.com");
        d.field(p, 50.0, 100.0, 300.0, 60.0, "yt_desc", "Line one\nLine two 🎬 日本", 10.0, true);
        let q = d.add_page();
        d.link_to(q, 50.0, 50.0, 100.0, 14.0, p, 100.0);
        d.bookmark("YouTube", p, 100.0);
        let pdf = d.finish();
        // (Byte for byte: the header's marker bytes past ASCII as '?'.)
        let s: String = pdf.iter().map(|&b| if b < 128 { b as char } else { '?' }).collect();
        assert!(s.starts_with("%PDF-1.7") && s.trim_end().ends_with("%%EOF"));
        // The cross-reference table: each object starts where it says.
        let xref_at: usize = s[s.rfind("startxref").unwrap() + 10..].lines().next().unwrap().trim().parse().unwrap();
        assert!(s[xref_at..].starts_with("xref"));
        let table = &s[xref_at..];
        let count: usize = table.lines().nth(1).unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        for (i, line) in table.lines().skip(3).take(count - 1).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(s[off..].starts_with(&format!("{} 0 obj", i + 1)), "object {}", i + 1);
        }
        // Streams have their right lengths.
        let mut at = 0;
        while let Some(k) = s[at..].find("/Length ") {
            let k = at + k + 8;
            let len: usize = s[k..].split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap();
            let body = s[k..].find("stream\n").unwrap() + k + 7;
            assert!(pdf[body + len..].starts_with(b"\nendstream"), "a stream's length");
            at = body + len;
        }
        // The box keeps every character (UTF-16), the page text escapes what it must.
        assert!(s.contains(&utf16("Line one\nLine two 🎬 日本")));
        assert!(s.contains("(Post document \\(x\\) \\\\ \\351 \\226 ok)"));
        assert!(s.contains("/URI (https://studio.youtube.com)") && s.contains("/Outlines") && s.contains("/NeedAppearances true"));
    }

    #[test]
    fn folders_become_file_addresses() {
        assert_eq!(file_url(std::path::Path::new("C:\\Videos\\My trip (2)")), "file:///C:/Videos/My%20trip%20%282%29");
        assert_eq!(file_url(std::path::Path::new("/home/me/Vid\u{e9}os")), "file:///home/me/Vid%C3%A9os");
    }

    #[test]
    fn words_wrap_to_the_width() {
        let w = width("The quick brown", 10.0, false);
        let lines = wrap("The quick brown fox jumps\n\nover", 10.0, false, w);
        assert_eq!(lines, vec!["The quick brown", "fox jumps", "", "over"]);
        // A word longer than the line is broken.
        let long = wrap("abcdefghijklmnopqrstuvwxyz", 10.0, false, width("abcdefgh", 10.0, false));
        assert!(long.len() > 2 && long.iter().all(|l| width(l, 10.0, false) <= width("abcdefgh", 10.0, false)));
        assert_eq!(n(12.0), "12");
        assert_eq!(n(0.5), "0.5");
    }
}
