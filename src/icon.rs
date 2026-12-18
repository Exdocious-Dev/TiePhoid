// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
// The Tiephoid icon, drawn in code: a dark rounded tile with the border fade
// (green on the left blending to orange on the right), an orange playhead line
// with a small head, and a green play triangle. Used by build.rs (the .exe
// icon resource) and by the app at run time (window / taskbar icon, logo in
// the menu bar).
//
// Only std, no crate paths: build.rs pulls this file in with include!().

const ICON_BG: [f32; 3] = [18.0, 20.0, 22.0];
const ICON_GREEN: [f32; 3] = [57.0, 255.0, 106.0];
const ICON_ORANGE: [f32; 3] = [255.0, 140.0, 26.0];

/// The icon as `n` x `n` pixels, 0xAARRGGBB (straight alpha), top row first.
pub fn icon_pixels(n: usize) -> Vec<u32> {
    icon_render(n, |x, y| icon_sample(x, y, n as f32))
}

/// `n` x `n` pixels from a sampler giving colour and coverage at a point.
fn icon_render(n: usize, sample: impl Fn(f32, f32) -> ([f32; 3], f32)) -> Vec<u32> {
    // 4 x 4 supersampling for smooth edges at every size.
    const SS: usize = 4;
    let mut out = vec![0u32; n * n];
    for py in 0..n {
        for px in 0..n {
            let (mut r, mut g, mut b, mut a) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    let (c, cov) = sample(x, y);
                    // Premultiplied sum, then back to straight alpha.
                    r += c[0] * cov;
                    g += c[1] * cov;
                    b += c[2] * cov;
                    a += cov;
                }
            }
            let k = (SS * SS) as f32;
            let alpha = a / k;
            if alpha <= 0.0 {
                continue;
            }
            let ch = |v: f32| ((v / a).round().clamp(0.0, 255.0)) as u32;
            out[py * n + px] = (((alpha * 255.0).round() as u32) << 24) | (ch(r) << 16) | (ch(g) << 8) | ch(b);
        }
    }
    out
}

fn icon_mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Signed distance to a rounded box centred at (cx, cy) (negative inside).
fn icon_box(x: f32, y: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (x - cx).abs() - (hw - r);
    let qy = (y - cy).abs() - (hh - r);
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r
}

/// Signed distance to a convex triangle (max of the edge distances; points clockwise, y down).
fn icon_triangle(x: f32, y: f32, p: [[f32; 2]; 3]) -> f32 {
    let mut d = f32::MIN;
    for i in 0..3 {
        let (a, b) = (p[i], p[(i + 1) % 3]);
        let (ex, ey) = (b[0] - a[0], b[1] - a[1]);
        let len = (ex * ex + ey * ey).sqrt();
        d = d.max((x - a[0]) * (ey / len) + (y - a[1]) * (-ex / len));
    }
    d
}

/// Colour and coverage (0 or 1: the supersampling smooths the edges) at a point.
fn icon_sample(x: f32, y: f32, n: f32) -> ([f32; 3], f32) {
    let c = n / 2.0;
    let (half, radius, ring) = (n / 2.0, n * 0.22, (n * 0.07).max(1.5));
    let inside = |d: f32| if d <= 0.0 { 1.0 } else { 0.0 };
    let d = icon_box(x, y, c, c, half, half, radius);
    if d > 0.0 {
        return ([0.0; 3], 0.0);
    }
    // Border: green on the left blending to orange on the right.
    let t = ((x / n - 0.45) / 0.5).clamp(0.0, 1.0);
    let border = icon_mix(ICON_GREEN, ICON_ORANGE, t * t * (3.0 - 2.0 * t));
    let in_ring = inside(d + ring);
    let mut col = icon_mix(border, ICON_BG, in_ring);
    // Orange playhead line with a small head.
    let line = icon_box(x, y, n * 0.27, n * 0.52, n * 0.035, n * 0.25, n * 0.03);
    let head = icon_box(x, y, n * 0.27, n * 0.26, n * 0.08, n * 0.045, n * 0.03);
    col = icon_mix(col, ICON_ORANGE, inside(line.min(head)) * in_ring);
    // Green play triangle.
    let tri = [[n * 0.40, n * 0.27], [n * 0.76, n * 0.50], [n * 0.40, n * 0.73]];
    col = icon_mix(col, ICON_GREEN, inside(icon_triangle(x, y, tri)));
    (col, 1.0)
}

/// Tiephoid's own file types: each one's icon is the Tiephoid tile with a
/// picture of what the file holds beside it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum FileArt {
    /// .tieproj: a small timeline (an editor in miniature).
    Project,
    /// .tietemplate: the timeline's clips as outlines, to be filled in.
    Template,
    /// .tielib / .tielibl: a shelf of coloured books.
    Library,
    /// .tieoff: an office building.
    Office,
    /// .tietitle: a title's T.
    Title,
    /// .tiework, .tietake, .tienotes, .tiesave: a note (team work on an episode).
    Team,
    /// .tiepref (the preferences): gears.
    Settings,
}

#[cfg_attr(not(test), allow(dead_code))]
pub const FILE_ARTS: [FileArt; 7] = [FileArt::Project, FileArt::Template, FileArt::Library, FileArt::Office, FileArt::Title, FileArt::Team, FileArt::Settings];

#[cfg_attr(not(test), allow(dead_code))]
impl FileArt {
    /// Its icon's resource number in the .exe (the app's own is 1).
    pub fn resource(self) -> u16 {
        2 + FILE_ARTS.iter().position(|a| *a == self).unwrap_or(0) as u16
    }

    /// The colour of its picture's frame.
    fn accent(self) -> [f32; 3] {
        match self {
            FileArt::Project => ICON_GREEN,
            FileArt::Template => [90.0, 210.0, 255.0],
            FileArt::Library => [235.0, 160.0, 70.0],
            FileArt::Office => [110.0, 150.0, 255.0],
            FileArt::Title => [255.0, 90.0, 170.0],
            FileArt::Team => [250.0, 215.0, 80.0],
            FileArt::Settings => [190.0, 196.0, 208.0],
        }
    }
}

/// A file type's icon as `n` x `n` pixels (as `icon_pixels`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn file_icon_pixels(art: FileArt, n: usize) -> Vec<u32> {
    icon_render(n, |x, y| file_sample(art, x, y, n as f32))
}

/// The Tiephoid tile at the top left, the file's picture on a plate at the
/// bottom right (a thin clear gap between them).
fn file_sample(art: FileArt, x: f32, y: f32, n: f32) -> ([f32; 3], f32) {
    let (c, h) = (n * 0.69, n * 0.31);
    let d = icon_box(x, y, c, c, h, h, n * 0.1);
    if d <= 0.0 {
        let ring = (n * 0.045).max(1.0);
        if d > -ring {
            return (art.accent(), 1.0);
        }
        // The picture in plate units: -1..1 across, y down.
        let (u, v) = ((x - c) / (h - ring), (y - c) / (h - ring));
        return (art_sample(art, u, v).unwrap_or([36.0, 39.0, 44.0]), 1.0);
    }
    let gap = (n * 0.035).max(0.75);
    let tile = n * 0.72;
    if d > gap && x < tile && y < tile {
        return icon_sample(x, y, tile);
    }
    ([0.0; 3], 0.0)
}

/// A gear of radius `r` with `teeth` teeth at (cx, cy): inside or not.
fn icon_gear(u: f32, v: f32, cx: f32, cy: f32, r: f32, teeth: f32, turn: f32) -> bool {
    let (dx, dy) = (u - cx, v - cy);
    let d = (dx * dx + dy * dy).sqrt();
    let a = dy.atan2(dx) + turn;
    d > r * 0.34 && (d < r * 0.74 || (d < r && (a * teeth).cos() > 0.25))
}

/// The picture of a file type at plate point (u, v), None where it is clear.
fn art_sample(art: FileArt, u: f32, v: f32) -> Option<[f32; 3]> {
    let inb = |cx: f32, cy: f32, hw: f32, hh: f32, r: f32| icon_box(u, v, cx, cy, hw, hh, r) <= 0.0;
    let blue = [80.0, 160.0, 255.0];
    let white = [238.0, 240.0, 244.0];
    match art {
        FileArt::Project | FileArt::Template => {
            // Three tracks of clips and a playhead.
            let clips: [(f32, f32, f32, [f32; 3]); 5] = [
                (-0.62, -0.5, 0.26, ICON_GREEN),
                (0.38, -0.5, 0.3, [150.0, 255.0, 170.0]),
                (-0.1, 0.0, 0.55, ICON_ORANGE),
                (-0.55, 0.5, 0.3, blue),
                (0.4, 0.5, 0.28, blue),
            ];
            if art == FileArt::Project {
                if inb(0.12, 0.0, 0.05, 0.85, 0.02) || inb(0.12, -0.8, 0.14, 0.09, 0.04) {
                    return Some(white);
                }
                clips.iter().find(|(cx, cy, hw, _)| inb(*cx, *cy, *hw, 0.17, 0.06)).map(|c| c.3)
            } else {
                // Outlines only, as places to fill.
                let edge = |cx: f32, cy: f32, hw: f32| inb(cx, cy, hw, 0.17, 0.06) && !inb(cx, cy, hw - 0.08, 0.09, 0.02);
                clips.iter().find(|(cx, cy, hw, _)| edge(*cx, *cy, *hw)).map(|_| [150.0, 225.0, 255.0])
            }
        }
        FileArt::Library => {
            // A shelf with books standing on it, the last one leaning.
            if inb(0.0, 0.76, 0.92, 0.09, 0.03) {
                return Some([160.0, 105.0, 60.0]);
            }
            let books: [(f32, f32, [f32; 3]); 4] = [(-0.68, 1.25, [230.0, 70.0, 60.0]), (-0.36, 1.45, [250.0, 200.0, 60.0]), (-0.04, 1.15, ICON_GREEN), (0.28, 1.35, blue)];
            for (bx, bh, col) in books {
                if inb(bx, 0.67 - bh / 2.0 - 0.01, 0.14, bh / 2.0, 0.03) {
                    // a light band across the spine
                    let band = inb(bx, 0.67 - bh * 0.78, 0.13, 0.04, 0.0);
                    return Some(if band { icon_mix(col, white, 0.55) } else { col });
                }
            }
            // leaning: turned about its foot
            let (fx, fy, t) = (0.84f32, 0.66f32, -0.42f32);
            let (s, c) = t.sin_cos();
            let (lx, ly) = ((u - fx) * c + (v - fy) * s, -(u - fx) * s + (v - fy) * c);
            let lean = icon_box(lx, ly, -0.14, -0.6, 0.14, 0.6, 0.03) <= 0.0;
            lean.then_some([200.0, 100.0, 255.0])
        }
        FileArt::Office => {
            if inb(0.0, 0.92, 0.9, 0.05, 0.02) {
                return Some([120.0, 128.0, 140.0]);
            }
            if !inb(0.0, 0.08, 0.62, 0.82, 0.06) {
                return None;
            }
            if inb(0.0, 0.7, 0.14, 0.2, 0.02) {
                return Some([40.0, 44.0, 52.0]);
            }
            for row in 0..3 {
                for col in 0..3 {
                    let (wx, wy) = (-0.36 + col as f32 * 0.36, -0.5 + row as f32 * 0.36);
                    if inb(wx, wy, 0.1, 0.1, 0.02) {
                        let lit = (row * 3 + col) % 4 != 1;
                        return Some(if lit { [255.0, 214.0, 100.0] } else { [60.0, 70.0, 90.0] });
                    }
                }
            }
            Some([95.0, 115.0, 150.0])
        }
        FileArt::Title => {
            if inb(0.0, -0.58, 0.72, 0.15, 0.04) || inb(0.0, 0.08, 0.16, 0.62, 0.04) {
                return Some(white);
            }
            inb(0.0, 0.86, 0.72, 0.07, 0.03).then_some([255.0, 90.0, 170.0])
        }
        FileArt::Team => {
            // A note with a folded corner and lines of writing.
            let corner = (u - 0.66) + (v - 0.8);
            if !inb(0.0, 0.0, 0.66, 0.8, 0.05) || corner > -0.36 {
                return None;
            }
            if corner > -0.52 {
                return Some([200.0, 165.0, 50.0]); // the fold
            }
            let line = (0..4).any(|i| inb(-0.05 - if i == 3 { 0.2 } else { 0.0 }, -0.45 + i as f32 * 0.3, if i == 3 { 0.4 } else { 0.48 }, 0.045, 0.02));
            Some(if line { [120.0, 95.0, 30.0] } else { [252.0, 226.0, 120.0] })
        }
        FileArt::Settings => {
            if icon_gear(u, v, -0.22, -0.2, 0.68, 8.0, 0.0) {
                return Some([200.0, 205.0, 215.0]);
            }
            icon_gear(u, v, 0.5, 0.52, 0.42, 6.0, 0.3).then_some(ICON_ORANGE)
        }
    }
}

/// One icon image in the Windows icon-resource format (a 32-bit DIB with
/// double height + a 1-bit AND mask): the data of an RT_ICON resource, also
/// accepted by CreateIconFromResourceEx.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn icon_dib(n: usize) -> Vec<u8> {
    dib_of(&icon_pixels(n), n)
}

/// Pixels (`icon_pixels` layout) as an RT_ICON image.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn dib_of(px: &[u32], n: usize) -> Vec<u8> {
    let mask_row = n.div_ceil(32) * 4;
    let mut v = Vec::with_capacity(40 + n * n * 4 + mask_row * n);
    let u32le = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    u32le(&mut v, 40); // biSize
    u32le(&mut v, n as u32); // biWidth
    u32le(&mut v, (2 * n) as u32); // biHeight (image + mask)
    v.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    v.extend_from_slice(&32u16.to_le_bytes()); // biBitCount
    u32le(&mut v, 0); // BI_RGB
    u32le(&mut v, (n * n * 4 + mask_row * n) as u32);
    for _ in 0..4 {
        u32le(&mut v, 0);
    }
    // pixels, bottom-up, BGRA
    for y in (0..n).rev() {
        for x in 0..n {
            let p = px[y * n + x];
            v.extend_from_slice(&[(p & 0xFF) as u8, ((p >> 8) & 0xFF) as u8, ((p >> 16) & 0xFF) as u8, (p >> 24) as u8]);
        }
    }
    // AND mask, bottom-up: 1 = transparent
    for y in (0..n).rev() {
        let mut row = vec![0u8; mask_row];
        for x in 0..n {
            if px[y * n + x] >> 24 == 0 {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        v.extend_from_slice(&row);
    }
    v
}

/// Sizes in the .exe icon (Explorer, taskbar, Alt+Tab at every DPI).
// build.rs includes this file and writes these sizes into the .exe icon.
#[cfg_attr(not(test), allow(dead_code))]
pub const ICON_SIZES: [usize; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_images_are_well_formed() {
        for n in ICON_SIZES {
            let px = icon_pixels(n);
            assert_eq!(px.len(), n * n);
            assert_eq!(px[0] >> 24, 0, "corners are transparent (rounded tile)");
            assert_eq!(px[n / 2 * n + n / 2] >> 24, 255, "centre is opaque");
            let dib = icon_dib(n);
            assert_eq!(dib.len(), 40 + n * n * 4 + n.div_ceil(32) * 4 * n);
        }
        for art in FILE_ARTS {
            for n in [16, 32, 256] {
                let px = file_icon_pixels(art, n);
                assert_eq!(px[n - 1] >> 24, 0, "{art:?}: the top right corner is clear");
                assert_eq!(px[(n * 7 / 10) * n + n * 7 / 10] >> 24, 255, "{art:?}: its picture is opaque");
            }
        }
        // TIEPHOID_ICON_DUMP=dir writes raw RGBA previews (n x n, 4 bytes per pixel),
        // and sheet.rgba: every icon (app first, then the file types) at 256, 48, 32 and 16
        // in rows on a mid grey (1136 x 2048).
        if let Ok(dir) = std::env::var("TIEPHOID_ICON_DUMP") {
            let rgba = |px: &[u32]| -> Vec<u8> { px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect() };
            for n in [16, 32, 48, 256] {
                std::fs::write(format!("{dir}/icon{n}.rgba"), rgba(&icon_pixels(n))).unwrap();
            }
            let (w, h) = (256 + 48 + 32 + 16 + 5 * 16 + 700, 8 * 256);
            let mut sheet = vec![[70u8, 74, 80, 255]; w * h];
            for (row, px_of) in std::iter::once(None).chain(FILE_ARTS.iter().map(Some)).enumerate() {
                let mut x0 = 16;
                for n in [256usize, 48, 32, 16] {
                    let px = match px_of { None => icon_pixels(n), Some(a) => file_icon_pixels(*a, n) };
                    for y in 0..n {
                        for x in 0..n {
                            let p = px[y * n + x];
                            let a = (p >> 24) as f32 / 255.0;
                            let d = &mut sheet[(row * 256 + y) * w + x0 + x];
                            for (k, sh) in [16, 8, 0].iter().enumerate() {
                                d[k] = (((p >> sh) & 255) as f32 * a + d[k] as f32 * (1.0 - a)).round() as u8;
                            }
                        }
                    }
                    x0 += n + 16;
                }
            }
            std::fs::write(format!("{dir}/sheet.rgba"), sheet.concat()).unwrap();
            println!("sheet {w}x{h}");
        }
    }
}
