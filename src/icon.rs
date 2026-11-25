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
                    let (c, cov) = icon_sample(x, y, n as f32);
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

/// One icon image in the Windows icon-resource format (a 32-bit DIB with
/// double height + a 1-bit AND mask): the data of an RT_ICON resource, also
/// accepted by CreateIconFromResourceEx.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn icon_dib(n: usize) -> Vec<u8> {
    let px = icon_pixels(n);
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
        // TIEPHOID_ICON_DUMP=dir writes raw RGBA previews (n x n, 4 bytes per pixel).
        if let Ok(dir) = std::env::var("TIEPHOID_ICON_DUMP") {
            for n in [16, 32, 48, 256] {
                let raw: Vec<u8> = icon_pixels(n).iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect();
                std::fs::write(format!("{dir}/icon{n}.rgba"), raw).unwrap();
            }
        }
    }
}
