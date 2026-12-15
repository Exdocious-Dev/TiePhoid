//! Interface text. Smooth: the system's UI font (Segoe UI on Windows, DejaVu /
//! Noto / Liberation Sans on Linux) drawn anti-aliased by Tiephoid's own
//! TrueType rasteriser (`ttf.rs`). Fallback (and Preferences > General >
//! Interface text: Pixel): the built-in bitmap font, 5x9 cells (7px cap
//! height, 2px descender) covering printable ASCII, hand-authored, scaled by
//! an integer factor for HiDPI. Both keep the same layout box: text is placed
//! by the top of its capitals, `line_height` tall.

use super::ttf::{Bitmap, Font};
use super::Canvas;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub const GLYPH_W: i32 = 5;
pub const GLYPH_H: i32 = 9;
pub const ADVANCE: i32 = 6;
/// Height of capital letters in font pixels (baseline is at row 7).
pub const CAP_H: i32 = 7;

const E: &str = ".....";

#[rustfmt::skip]
const GLYPHS: [&[&str]; 95] = [
    /*   */ &[],
    /* ! */ &["..#..","..#..","..#..","..#..","..#..",E,"..#.."],
    /* " */ &[".#.#.",".#.#."],
    /* # */ &[".#.#.",".#.#.","#####",".#.#.","#####",".#.#.",".#.#."],
    /* $ */ &["..#..",".####","#.#..",".###.","..#.#","####.","..#.."],
    /* % */ &["##...","##..#","...#.","..#..",".#...","#..##","...##"],
    /* & */ &[".##..","#..#.","#.#..",".#...","#.#.#","#..#.",".##.#"],
    /* ' */ &["..#..","..#.."],
    /* ( */ &["...#.","..#..",".#...",".#...",".#...","..#..","...#."],
    /* ) */ &[".#...","..#..","...#.","...#.","...#.","..#..",".#..."],
    /* * */ &[E,"..#..","#.#.#",".###.","#.#.#","..#..",E],
    /* + */ &[E,"..#..","..#..","#####","..#..","..#..",E],
    /* , */ &[E,E,E,E,E,"..#..","..#..",".#..."],
    /* - */ &[E,E,E,"#####"],
    /* . */ &[E,E,E,E,E,E,"..#.."],
    /* / */ &[E,"....#","...#.","..#..",".#...","#....",E],
    /* 0 */ &[".###.","#...#","#..##","#.#.#","##..#","#...#",".###."],
    /* 1 */ &["..#..",".##..","..#..","..#..","..#..","..#..",".###."],
    /* 2 */ &[".###.","#...#","....#","...#.","..#..",".#...","#####"],
    /* 3 */ &["#####","...#.","..#..","...#.","....#","#...#",".###."],
    /* 4 */ &["...#.","..##.",".#.#.","#..#.","#####","...#.","...#."],
    /* 5 */ &["#####","#....","####.","....#","....#","#...#",".###."],
    /* 6 */ &["..##.",".#...","#....","####.","#...#","#...#",".###."],
    /* 7 */ &["#####","....#","...#.","..#..",".#...",".#...",".#..."],
    /* 8 */ &[".###.","#...#","#...#",".###.","#...#","#...#",".###."],
    /* 9 */ &[".###.","#...#","#...#",".####","....#","...#.",".##.."],
    /* : */ &[E,E,"..#..",E,E,"..#..",E],
    /* ; */ &[E,E,"..#..",E,E,"..#..","..#..",".#..."],
    /* < */ &["...#.","..#..",".#...","#....",".#...","..#..","...#."],
    /* = */ &[E,E,"#####",E,"#####",E,E],
    /* > */ &[".#...","..#..","...#.","....#","...#.","..#..",".#..."],
    /* ? */ &[".###.","#...#","....#","...#.","..#..",E,"..#.."],
    /* @ */ &[".###.","#...#","....#",".##.#","#.#.#","#.#.#",".###."],
    /* A */ &[".###.","#...#","#...#","#####","#...#","#...#","#...#"],
    /* B */ &["####.","#...#","#...#","####.","#...#","#...#","####."],
    /* C */ &[".###.","#...#","#....","#....","#....","#...#",".###."],
    /* D */ &["###..","#..#.","#...#","#...#","#...#","#..#.","###.."],
    /* E */ &["#####","#....","#....","####.","#....","#....","#####"],
    /* F */ &["#####","#....","#....","####.","#....","#....","#...."],
    /* G */ &[".###.","#...#","#....","#.###","#...#","#...#",".####"],
    /* H */ &["#...#","#...#","#...#","#####","#...#","#...#","#...#"],
    /* I */ &[".###.","..#..","..#..","..#..","..#..","..#..",".###."],
    /* J */ &["..###","...#.","...#.","...#.","...#.","#..#.",".##.."],
    /* K */ &["#...#","#..#.","#.#..","##...","#.#..","#..#.","#...#"],
    /* L */ &["#....","#....","#....","#....","#....","#....","#####"],
    /* M */ &["#...#","##.##","#.#.#","#.#.#","#...#","#...#","#...#"],
    /* N */ &["#...#","#...#","##..#","#.#.#","#..##","#...#","#...#"],
    /* O */ &[".###.","#...#","#...#","#...#","#...#","#...#",".###."],
    /* P */ &["####.","#...#","#...#","####.","#....","#....","#...."],
    /* Q */ &[".###.","#...#","#...#","#...#","#.#.#","#..#.",".##.#"],
    /* R */ &["####.","#...#","#...#","####.","#.#..","#..#.","#...#"],
    /* S */ &[".####","#....","#....",".###.","....#","....#","####."],
    /* T */ &["#####","..#..","..#..","..#..","..#..","..#..","..#.."],
    /* U */ &["#...#","#...#","#...#","#...#","#...#","#...#",".###."],
    /* V */ &["#...#","#...#","#...#","#...#","#...#",".#.#.","..#.."],
    /* W */ &["#...#","#...#","#...#","#.#.#","#.#.#","#.#.#",".#.#."],
    /* X */ &["#...#","#...#",".#.#.","..#..",".#.#.","#...#","#...#"],
    /* Y */ &["#...#","#...#",".#.#.","..#..","..#..","..#..","..#.."],
    /* Z */ &["#####","....#","...#.","..#..",".#...","#....","#####"],
    /* [ */ &[".###.",".#...",".#...",".#...",".#...",".#...",".###."],
    /* \ */ &[E,"#....",".#...","..#..","...#.","....#",E],
    /* ] */ &[".###.","...#.","...#.","...#.","...#.","...#.",".###."],
    /* ^ */ &["..#..",".#.#.","#...#"],
    /* _ */ &[E,E,E,E,E,E,E,"#####"],
    /* ` */ &[".#...","..#.."],
    /* a */ &[E,E,".###.","....#",".####","#...#",".####"],
    /* b */ &["#....","#....","####.","#...#","#...#","#...#","####."],
    /* c */ &[E,E,".###.","#....","#....","#...#",".###."],
    /* d */ &["....#","....#",".####","#...#","#...#","#...#",".####"],
    /* e */ &[E,E,".###.","#...#","#####","#....",".###."],
    /* f */ &["..##.",".#..#",".#...","###..",".#...",".#...",".#..."],
    /* g */ &[E,E,".####","#...#","#...#","#...#",".####","....#",".###."],
    /* h */ &["#....","#....","#.##.","##..#","#...#","#...#","#...#"],
    /* i */ &["..#..",E,".##..","..#..","..#..","..#..",".###."],
    /* j */ &["...#.",E,"..##.","...#.","...#.","...#.","...#.","#..#.",".##.."],
    /* k */ &["#....","#....","#..#.","#.#..","##...","#.#..","#..#."],
    /* l */ &[".##..","..#..","..#..","..#..","..#..","..#..",".###."],
    /* m */ &[E,E,"##.#.","#.#.#","#.#.#","#.#.#","#.#.#"],
    /* n */ &[E,E,"#.##.","##..#","#...#","#...#","#...#"],
    /* o */ &[E,E,".###.","#...#","#...#","#...#",".###."],
    /* p */ &[E,E,"####.","#...#","#...#","#...#","####.","#....","#...."],
    /* q */ &[E,E,".####","#...#","#...#","#...#",".####","....#","....#"],
    /* r */ &[E,E,"#.##.","##..#","#....","#....","#...."],
    /* s */ &[E,E,".####","#....",".###.","....#","####."],
    /* t */ &[".#...",".#...","###..",".#...",".#...",".#..#","..##."],
    /* u */ &[E,E,"#...#","#...#","#...#","#..##",".##.#"],
    /* v */ &[E,E,"#...#","#...#","#...#",".#.#.","..#.."],
    /* w */ &[E,E,"#...#","#...#","#.#.#","#.#.#",".#.#."],
    /* x */ &[E,E,"#...#",".#.#.","..#..",".#.#.","#...#"],
    /* y */ &[E,E,"#...#","#...#","#...#","#...#",".####","....#",".###."],
    /* z */ &[E,E,"#####","...#.","..#..",".#...","#####"],
    /* { */ &["...#.","..#..","..#..",".#...","..#..","..#..","...#."],
    /* | */ &["..#..","..#..","..#..","..#..","..#..","..#..","..#..","..#.."],
    /* } */ &[".#...","..#..","..#..","...#.","..#..","..#..",".#..."],
    /* ~ */ &[E,E,".#...","#.#.#","...#."],
];

/// Each glyph as 9 rows of 5-bit masks (bit 4 = leftmost pixel).
fn table() -> &'static [[u8; 9]; 95] {
    static T: OnceLock<[[u8; 9]; 95]> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = [[0u8; 9]; 95];
        for (gi, rows) in GLYPHS.iter().enumerate() {
            for (ri, row) in rows.iter().enumerate().take(9) {
                let mut m = 0u8;
                for (ci, ch) in row.bytes().enumerate().take(5) {
                    if ch == b'#' {
                        m |= 1 << (4 - ci);
                    }
                }
                t[gi][ri] = m;
            }
        }
        t
    })
}

fn glyph_index(c: char) -> usize {
    let c = c as u32;
    if (32..127).contains(&c) {
        (c - 32) as usize
    } else {
        ('?' as u32 - 32) as usize
    }
}

/// Extra horizontal stroke weight in screen pixels ("bold" thickening).
fn bold(scale: i32) -> i32 {
    (scale / 2).max(1)
}
/// Outline thickness in screen pixels.
fn outline(scale: i32) -> i32 {
    (scale / 2).max(1)
}
/// Horizontal advance per character in screen pixels (pixel font).
fn advance_px(scale: i32) -> i32 {
    ADVANCE * scale + 1
}
/// Ink width of one glyph cell (5 font pixels plus bold).
fn ink_w(scale: i32) -> i32 {
    GLYPH_W * scale + bold(scale)
}

/// Smooth text on (the system font, when there is one).
static SMOOTH_ON: AtomicBool = AtomicBool::new(!cfg!(test));

/// Choose smooth (system font) or pixel (built-in) text.
pub fn set_smooth(on: bool) {
    SMOOTH_ON.store(on, Ordering::Relaxed);
}

fn system() -> Option<&'static Font> {
    static F: OnceLock<Option<Font>> = OnceLock::new();
    F.get_or_init(super::ttf::system_font).as_ref()
}

/// The smooth font in use now, if any.
fn smooth() -> Option<&'static Font> {
    if SMOOTH_ON.load(Ordering::Relaxed) {
        system()
    } else {
        None
    }
}

/// Is the system font available (Preferences shows the choice)?
pub fn smooth_available() -> bool {
    system().is_some()
}

/// Cap height in pixels for smooth text at a scale (a little larger than the
/// pixel font's 7, which reads small with anti-aliasing).
fn cap_px(s10: i32) -> f32 {
    (0.8 * s10 as f32).round()
}

/// A glyph at `s10` = the UI scale times ten (10 = scale 1, 13 = 1.3x).
fn glyph(f: &Font, c: char, scale: i32) -> Arc<Bitmap> {
    static CACHE: OnceLock<Mutex<HashMap<(char, i32), Arc<Bitmap>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut m = cache.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(g) = m.get(&(c, scale)) {
        return g.clone();
    }
    let c2 = if f.has(c) || c == ' ' { c } else { '?' };
    let px = cap_px(scale) * f.em() / f.cap.max(1.0);
    let mut g = f.render(c2, px, 0.0);
    // Thin strokes (apostrophes, the stems of small letters) spread over two
    // pixels at UI sizes; lift partial coverage so they don't fade out.
    for v in g.a.iter_mut() {
        *v = ((*v as f32 / 255.0).powf(0.7) * 255.0 + 0.5) as u8;
    }
    let g = Arc::new(g);
    m.insert((c, scale), g.clone());
    g
}

/// Pen positions of each character (smooth text), and the total width (`scale` in tenths).
fn layout(f: &Font, s: &str, scale: i32) -> (Vec<i32>, i32) {
    let mut pen = 0f32;
    let mut xs = Vec::with_capacity(s.len());
    let px = cap_px(scale) * f.em() / f.cap.max(1.0);
    let mut prev: Option<char> = None;
    for ch in s.chars() {
        if let Some(p) = prev {
            pen += f.kern_px(p, ch, px);
        }
        xs.push(pen.round() as i32);
        pen += glyph(f, ch, scale).adv;
        prev = Some(ch);
    }
    (xs, pen.ceil() as i32)
}

/// Pixel width of `s` at the given integer scale.
pub fn measure(s: &str, scale: i32) -> i32 {
    measure_x10(s, scale * 10)
}

/// Pixel width of `s` at `s10` tenths of a scale (13 = 1.3x); the pixel font uses the nearest whole scale.
pub fn measure_x10(s: &str, s10: i32) -> i32 {
    if s.is_empty() {
        return 0;
    }
    if let Some(f) = smooth() {
        return layout(f, s, s10).1;
    }
    pixel_measure(s, ((s10 + 5) / 10).max(1))
}

/// Total glyph box height (cap + descender) at the given scale.
pub fn line_height(scale: i32) -> i32 {
    GLYPH_H * scale
}

/// Shorten `s` with a trailing "..." so it fits in `max_w` pixels.
pub fn ellipsize(s: &str, max_w: i32, scale: i32) -> String {
    if measure(s, scale) <= max_w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    // Longest prefix that fits with the dots.
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let t: String = chars[..mid].iter().collect::<String>() + "...";
        if measure(&t, scale) <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    let mut out: String = chars[..lo].iter().collect::<String>().trim_end().to_string();
    out.push_str("...");
    out
}

/// `s` broken into lines that fit `max_w` (at spaces; a word longer than a
/// line is broken where it must). Explicit newlines are kept.
pub fn wrap(s: &str, max_w: i32, scale: i32) -> Vec<String> {
    wrap_at(s, max_w, scale).into_iter().map(|l| l.1).collect()
}

/// `wrap`, each line with the place (in characters) its text starts in `s`.
pub fn wrap_at(s: &str, max_w: i32, scale: i32) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    let mut at = 0;
    for para in s.split('\n') {
        let (mut cur, mut cur_at) = (String::new(), at);
        for word in para.split(' ') {
            let word_at = at;
            at += word.chars().count() + 1;
            let cand = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if measure(&cand, scale) <= max_w {
                if cur.is_empty() {
                    cur_at = word_at;
                }
                cur = cand;
                continue;
            }
            if !cur.is_empty() {
                lines.push((cur_at, std::mem::take(&mut cur)));
            }
            (cur_at, cur) = broken(word, word_at, max_w, scale, &mut lines);
        }
        lines.push((cur_at, cur));
    }
    lines
}

/// Lines broken only where they are full, every space kept (program code).
pub fn wrap_exact(s: &str, max_w: i32, scale: i32) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    let mut at = 0;
    for para in s.split('\n') {
        let last = broken(para, at, max_w, scale, &mut lines);
        lines.push(last);
        at += para.chars().count() + 1;
    }
    lines
}

/// Breaks a word too long for a line; what is left for the next line comes back.
fn broken(word: &str, at: usize, max_w: i32, scale: i32, lines: &mut Vec<(usize, String)>) -> (usize, String) {
    let (mut w, mut w_at, mut n) = (String::new(), at, 0);
    for ch in word.chars() {
        w.push(ch);
        n += 1;
        if n > 1 && measure(&w, scale) > max_w {
            w.pop();
            lines.push((w_at, std::mem::take(&mut w)));
            w_at += n - 1;
            w.push(ch);
            n = 1;
        }
    }
    (w_at, w)
}

/// Average character advance (for rough "how many characters fit").
pub fn advance(scale: i32) -> i32 {
    if smooth().is_some() {
        return (measure("abcdefghijklmnopqrstuvwxyz", scale) / 26).max(1);
    }
    advance_px(scale)
}

/// Draw text with its capitals' top at `y`; returns the width.
pub fn draw(c: &mut Canvas, x: i32, y: i32, s: &str, scale: i32, color: u32) -> i32 {
    draw_x10(c, x, y, s, scale * 10, color)
}

/// Draw text at `s10` tenths of a scale (13 = 1.3x), capitals' top at `y`.
pub fn draw_x10(c: &mut Canvas, x: i32, y: i32, s: &str, s10: i32, color: u32) -> i32 {
    let Some(f) = smooth() else { return draw_pixel(c, x, y, s, ((s10 + 5) / 10).max(1), color) };
    let scale = ((s10 + 5) / 10).max(1);
    let clip = c.clip();
    if s.is_empty() || y - 4 * scale >= clip.bottom() || y + line_height(scale) * 2 <= clip.y || x >= clip.right() {
        return measure_x10(s, s10);
    }
    let cap = cap_px(s10);
    let cap_h = CAP_H as f32 * s10 as f32 / 10.0;
    let base = y + (cap_h + (cap - cap_h) / 2.0).round() as i32;
    let alpha = color >> 24;
    let rgb = color & 0x00FF_FFFF;
    let shadow_a = alpha * 150 / 255;
    let off = ((scale + 1) / 2).max(1);
    let (xs, w) = layout(f, s, s10);
    // The soft dark shadow helps light text on dark or busy backgrounds; under
    // dark text (light theme) it would only thicken the letters.
    let (r8, g8, b8) = ((rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255);
    let light = r8 * 2126 + g8 * 7152 + b8 * 722 > 150 * 10_000;
    for pass in (if light { 0 } else { 1 })..2 {
        for (ch, px) in s.chars().zip(&xs) {
            if ch == ' ' {
                continue;
            }
            let g = glyph(f, ch, s10);
            let (gx, gy) = (x + px + g.ox, base + g.oy);
            let (gx, gy, col, a_mul) = if pass == 0 { (gx + off, gy + off, 0x0006_0608, shadow_a) } else { (gx, gy, rgb, alpha) };
            if gx >= clip.right() || gx + g.w <= clip.x || gy >= clip.bottom() || gy + g.h <= clip.y {
                continue;
            }
            for yy in 0..g.h {
                let py = gy + yy;
                if py < clip.y || py >= clip.bottom() {
                    continue;
                }
                let row = &g.a[(yy * g.w) as usize..((yy + 1) * g.w) as usize];
                for (xx, &cov) in row.iter().enumerate() {
                    if cov == 0 {
                        continue;
                    }
                    let a = cov as u32 * a_mul / 255;
                    c.put(gx + xx as i32, py, col | 0xFF00_0000, a);
                }
            }
        }
    }
    w
}

/// Draw text: thickened glyphs with a dark outline so it stays readable on
/// any background (panels, accent buttons, video frames).
fn draw_pixel(c: &mut Canvas, x: i32, y: i32, s: &str, scale: i32, color: u32) -> i32 {
    let t = table();
    let clip = c.clip();
    let h = GLYPH_H * scale;
    let o = outline(scale);
    if y - o >= clip.bottom() || y + h + o <= clip.y || s.is_empty() {
        return pixel_measure(s, scale);
    }
    let b = bold(scale);
    let adv = advance_px(scale);
    let alpha = color >> 24;
    // Outline is faded with the text so dim/faint text keeps its hierarchy.
    let shadow = ((alpha * 235 / 255) << 24) | 0x0006_0608;
    for pass in 0..2 {
        let mut cx = x;
        for ch in s.chars() {
            if cx - o >= clip.right() {
                break;
            }
            if ch != ' ' && cx + ink_w(scale) + o > clip.x {
                let g = &t[glyph_index(ch)];
                for (ry, mask) in g.iter().enumerate() {
                    if *mask == 0 {
                        continue;
                    }
                    let py = y + ry as i32 * scale;
                    for bx in 0..5 {
                        if mask & (1 << (4 - bx)) == 0 {
                            continue;
                        }
                        let px = cx + bx * scale;
                        if pass == 0 {
                            c.solid(px - o, py - o, scale + b + 2 * o, scale + 2 * o, shadow);
                        } else {
                            c.solid(px, py, scale + b, scale, color);
                        }
                    }
                }
            }
            cx += adv;
        }
    }
    pixel_measure(s, scale)
}

fn pixel_measure(s: &str, scale: i32) -> i32 {
    let n = s.chars().count() as i32;
    if n == 0 {
        0
    } else {
        (n - 1) * advance_px(scale) + ink_w(scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_keeps_every_word_and_fits() {
        let text = "Quiet stretches shorter than this stay (the very start may be shorter).";
        let lines = wrap(text, 120, 1);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|l| measure(l, 1) <= 120), "{lines:?}");
        assert_eq!(lines.join(" "), text);
        // A word longer than a line is broken, nothing lost.
        let long = wrap("abcdefghijklmnopqrstuvwxyz", 40, 1);
        assert_eq!(long.concat(), "abcdefghijklmnopqrstuvwxyz");
        assert!(ellipsize(text, 80, 1).ends_with("..."));
        assert!(measure(&ellipsize(text, 80, 1), 1) <= 80);
    }
}
