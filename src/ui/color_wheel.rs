// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! A colour wheel with a triangle inside: the ring picks the hue; the
//! triangle (corners: the pure colour, white and black) picks how strong and
//! how light. Drawn per pixel into the canvas (no textures needed).

use super::Ui;
use crate::gfx::{rgb, Rect};

/// Hue (0..360), saturation and value (0..1) of a 0xRRGGBB colour.
pub fn to_hsv(c: u32) -> (f32, f32, f32) {
    let r = ((c >> 16) & 0xFF) as f32 / 255.0;
    let g = ((c >> 8) & 0xFF) as f32 / 255.0;
    let b = (c & 0xFF) as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 1e-6 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    (h, s, max)
}

/// 0xFFRRGGBB from hue (degrees), saturation and value.
pub fn from_hsv(h: f32, s: f32, v: f32) -> u32 {
    let h = h.rem_euclid(360.0) / 60.0;
    let c = v * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = match h as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    let to = |u: f32| ((u + m) * 255.0).round().clamp(0.0, 255.0) as u8;
    rgb(to(r), to(g), to(b))
}

/// Where the triangle's corners are for `hue` (pure colour, white, black),
/// around the centre `(cx, cy)` at radius `rad`.
fn corners(hue: f32, cx: f32, cy: f32, rad: f32) -> [(f32, f32); 3] {
    let at = |deg: f32| {
        let a = deg.to_radians();
        (cx + rad * a.cos(), cy - rad * a.sin())
    };
    [at(hue), at(hue + 120.0), at(hue + 240.0)]
}

/// Barycentric weights of `p` in the triangle `t`.
fn bary(t: &[(f32, f32); 3], p: (f32, f32)) -> (f32, f32, f32) {
    let ((x1, y1), (x2, y2), (x3, y3)) = (t[0], t[1], t[2]);
    let det = (y2 - y3) * (x1 - x3) + (x3 - x2) * (y1 - y3);
    let a = ((y2 - y3) * (p.0 - x3) + (x3 - x2) * (p.1 - y3)) / det;
    let b = ((y3 - y1) * (p.0 - x3) + (x1 - x3) * (p.1 - y3)) / det;
    (a, b, 1.0 - a - b)
}

/// Draws the wheel into the square `r` and lets it be dragged. `grab` keeps
/// which part is held (1 ring, 2 triangle) between frames. Returns the new
/// colour when it changed.
pub fn color_wheel(ui: &mut Ui, wid: u64, r: Rect, hsv: &mut (f32, f32, f32), grab: &mut u8) -> Option<u32> {
    let n = r.w.min(r.h).max(8);
    let (cx, cy) = (r.x as f32 + n as f32 / 2.0, r.y as f32 + n as f32 / 2.0);
    let outer = n as f32 / 2.0 - 1.0;
    let inner = outer * 0.80;
    let tri_r = inner - 3.0;
    let b = ui.behave(wid, Rect::new(r.x, r.y, n, n));
    let (mx, my) = (ui.inp.mx as f32 + 0.5, ui.inp.my as f32 + 0.5);
    let before = *hsv;
    if b.held && ui.inp.pressed[0] {
        let d = ((mx - cx).powi(2) + (my - cy).powi(2)).sqrt();
        *grab = if d >= inner - 1.0 && d <= outer + 2.0 { 1 } else if d < inner { 2 } else { 0 };
    }
    if !ui.inp.down[0] {
        *grab = 0;
    }
    if b.held {
        match *grab {
            1 => hsv.0 = (-(my - cy)).atan2(mx - cx).to_degrees().rem_euclid(360.0),
            2 => {
                let t = corners(hsv.0, cx, cy, tri_r);
                let (mut a, mut w, mut k) = bary(&t, (mx, my));
                // Outside: back onto the triangle.
                a = a.max(0.0);
                w = w.max(0.0);
                k = k.max(0.0);
                let sum = (a + w + k).max(1e-6);
                let (a, w) = (a / sum, w / sum);
                let v = (a + w).clamp(0.0, 1.0);
                hsv.2 = v;
                hsv.1 = if v > 1e-4 { (a / v).clamp(0.0, 1.0) } else { hsv.1 };
            }
            _ => {}
        }
    }
    // Draw: ring and triangle, a pixel at a time (2x2 samples on the edges).
    let t = corners(hsv.0, cx, cy, tri_r);
    let hue_rgb = from_hsv(hsv.0, 1.0, 1.0);
    let ch = |c: u32, sh: u32| ((c >> sh) & 0xFF) as f32;
    let mut px = vec![0u32; (n * n) as usize];
    for y in 0..n {
        for x in 0..n {
            let mut acc = [0.0f32; 4];
            for (ox, oy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let (px_, py_) = (r.x as f32 + x as f32 + ox, r.y as f32 + y as f32 + oy);
                let d = ((px_ - cx).powi(2) + (py_ - cy).powi(2)).sqrt();
                let c = if d >= inner && d <= outer {
                    Some(from_hsv((-(py_ - cy)).atan2(px_ - cx).to_degrees(), 1.0, 1.0))
                } else {
                    let (a, w, k) = bary(&t, (px_, py_));
                    if a >= 0.0 && w >= 0.0 && k >= 0.0 {
                        let mix = |sh: u32| a * ch(hue_rgb, sh) + w * 255.0;
                        Some(rgb(mix(16) as u8, mix(8) as u8, mix(0) as u8))
                    } else {
                        None
                    }
                };
                if let Some(c) = c {
                    acc[0] += ch(c, 16);
                    acc[1] += ch(c, 8);
                    acc[2] += ch(c, 0);
                    acc[3] += 1.0;
                }
            }
            if acc[3] > 0.0 {
                let a = (acc[3] / 4.0 * 255.0) as u32;
                let k = 1.0 / acc[3];
                px[(y * n + x) as usize] = (a << 24) | (((acc[0] * k) as u32) << 16) | (((acc[1] * k) as u32) << 8) | (acc[2] * k) as u32;
            }
        }
    }
    ui.c.blit_argb_rect(r.x, r.y, n, n, &px);
    // Markers: the hue on the ring, the pick in the triangle.
    let a = hsv.0.to_radians();
    let mid = (outer + inner) / 2.0;
    let (hx, hy) = (cx + mid * a.cos(), cy - mid * a.sin());
    ui.c.circle(hx, hy, (outer - inner) / 2.0 + 1.0, 2.0, rgb(255, 255, 255));
    let (s, v) = (hsv.1, hsv.2);
    let (wa, ww) = (s * v, (1.0 - s) * v);
    let wk = 1.0 - wa - ww;
    let px_ = wa * t[0].0 + ww * t[1].0 + wk * t[2].0;
    let py_ = wa * t[0].1 + ww * t[1].1 + wk * t[2].1;
    ui.c.circle(px_, py_, 5.0, 2.0, if v > 0.6 && s < 0.5 { rgb(0, 0, 0) } else { rgb(255, 255, 255) });
    (*hsv != before).then(|| from_hsv(hsv.0, hsv.1, hsv.2))
}

/// A small square with the colours of the rainbow (the button that opens the wheel).
pub fn rainbow_block(ui: &mut Ui, r: Rect, hovered: bool) {
    for y in 0..r.h {
        for x in 0..r.w {
            let h = x as f32 / r.w.max(1) as f32 * 360.0;
            let v = 1.0 - 0.35 * (y as f32 / r.h.max(1) as f32);
            ui.c.fill_rect(Rect::new(r.x + x, r.y + y, 1, 1), from_hsv(h, 0.85, v));
        }
    }
    ui.c.stroke_rect(r, 1, if hovered { ui.th.text } else { crate::gfx::with_alpha(0, 150) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips() {
        for c in [0xFF0000u32, 0x00FF00, 0x0000FF, 0x808080, 0xFFD23C, 0x3CC8FF, 0x101014, 0xFFFFFF, 0] {
            let (h, s, v) = to_hsv(c);
            assert_eq!(from_hsv(h, s, v) & 0xFF_FFFF, c, "{c:06X}");
        }
    }
}
