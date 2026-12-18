// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Software renderer: a 32-bit framebuffer plus primitive drawing.
//! Pixel format is 0xAARRGGBB in native u32, which matches both a Win32
//! 32-bpp DIB and an X11 24/32-bit TrueColor ZPixmap on little-endian.


pub mod font;
pub mod ttf;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Rect { x, y, w, h }
    }
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    pub fn cx(&self) -> i32 {
        self.x + self.w / 2
    }
    pub fn cy(&self) -> i32 {
        self.y + self.h / 2
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
    pub fn shrink(&self, d: i32) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2 * d).max(0), (self.h - 2 * d).max(0))
    }
    pub fn shrink_xy(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, (self.w - 2 * dx).max(0), (self.h - 2 * dy).max(0))
    }
    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = self.right().min(o.right());
        let y1 = self.bottom().min(o.bottom());
        Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
    }
    /// Split off `h` pixels from the top; returns (top, rest).
    pub fn take_top(&self, h: i32) -> (Rect, Rect) {
        let h = h.clamp(0, self.h.max(0));
        (Rect::new(self.x, self.y, self.w, h), Rect::new(self.x, self.y + h, self.w, self.h - h))
    }
    pub fn take_bottom(&self, h: i32) -> (Rect, Rect) {
        let h = h.clamp(0, self.h.max(0));
        (Rect::new(self.x, self.bottom() - h, self.w, h), Rect::new(self.x, self.y, self.w, self.h - h))
    }
    pub fn take_left(&self, w: i32) -> (Rect, Rect) {
        let w = w.clamp(0, self.w.max(0));
        (Rect::new(self.x, self.y, w, self.h), Rect::new(self.x + w, self.y, self.w - w, self.h))
    }
    pub fn take_right(&self, w: i32) -> (Rect, Rect) {
        let w = w.clamp(0, self.w.max(0));
        (Rect::new(self.right() - w, self.y, w, self.h), Rect::new(self.x, self.y, self.w - w, self.h))
    }
    /// A rect of size (w,h) centred inside self.
    pub fn center_sized(&self, w: i32, h: i32) -> Rect {
        Rect::new(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }
}

/// Colour helpers. Colours are 0xAARRGGBB.
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}
pub const fn with_alpha(c: u32, a: u8) -> u32 {
    (c & 0x00FF_FFFF) | ((a as u32) << 24)
}

/// Linear mix of two opaque colours: t = 0 gives `a`, t = 255 gives `b`.
pub fn mix(a: u32, b: u32, t: u32) -> u32 {
    blend(a, b, t.min(255))
}

/// The border fade's colour `k` (0..1) of the way from `a` to `b`: exactly
/// `a` and `b` at the ends.
fn fade_mix(a: u32, b: u32, k: f32) -> u32 {
    if k <= 0.0 {
        a | 0xFF00_0000
    } else if k >= 1.0 {
        b | 0xFF00_0000
    } else {
        mix(a, b, (k * 255.0).round() as u32)
    }
}

#[inline]
fn blend(dst: u32, src: u32, a: u32) -> u32 {
    // a in 0..=255
    let ia = 255 - a;
    let rb = ((src & 0x00FF_00FF) * a + (dst & 0x00FF_00FF) * ia + 0x0080_0080) >> 8;
    let g = ((src & 0x0000_FF00) * a + (dst & 0x0000_FF00) * ia + 0x0000_8000) >> 8;
    0xFF00_0000 | (rb & 0x00FF_00FF) | (g & 0x0000_FF00)
}

pub struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u32>,
    clip: Rect,
    clip_stack: Vec<Rect>,
}

impl Canvas {
    pub fn new(w: i32, h: i32) -> Self {
        Canvas {
            w,
            h,
            px: vec![0xFF00_0000; (w * h) as usize],
            clip: Rect::new(0, 0, w, h),
            clip_stack: Vec::new(),
        }
    }
    pub fn resize(&mut self, w: i32, h: i32) {
        self.w = w;
        self.h = h;
        self.px.clear();
        self.px.resize((w * h) as usize, 0xFF00_0000);
        self.clip = Rect::new(0, 0, w, h);
        self.clip_stack.clear();
    }
    pub fn width(&self) -> i32 {
        self.w
    }
    pub fn height(&self) -> i32 {
        self.h
    }
    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }
    pub fn pixels(&self) -> &[u32] {
        &self.px
    }
    /// (The Linux window hands it to X11; tests copy frames.)
    #[cfg(any(test, not(windows)))]
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        &mut self.px
    }
    pub fn push_clip(&mut self, r: Rect) {
        self.clip_stack.push(self.clip);
        self.clip = self.clip.intersect(&r);
    }
    pub fn pop_clip(&mut self) {
        if let Some(c) = self.clip_stack.pop() {
            self.clip = c;
        }
    }
    pub fn clip(&self) -> Rect {
        self.clip
    }

    /// Drop every clip so an overlay can draw in front; pair with [`restore_clips`].
    pub fn take_clips(&mut self) -> (Rect, Vec<Rect>) {
        let cur = self.clip;
        let stack = std::mem::take(&mut self.clip_stack);
        self.clip = self.bounds();
        (cur, stack)
    }

    /// Restore clips saved by [`take_clips`].
    pub fn restore_clips(&mut self, cur: Rect, stack: Vec<Rect>) {
        self.clip_stack = stack;
        self.clip = cur;
    }

    pub fn clear(&mut self, color: u32) {
        self.px.fill(color | 0xFF00_0000);
    }

    #[inline]
    fn put(&mut self, x: i32, y: i32, c: u32, a: u32) {
        if self.clip.contains(x, y) {
            let i = (y * self.w + x) as usize;
            self.px[i] = if a >= 255 { c } else { blend(self.px[i], c, a) };
        }
    }

    pub fn fill_rect(&mut self, r: Rect, color: u32) {
        let r = r.intersect(&self.clip);
        if r.is_empty() {
            return;
        }
        let a = color >> 24;
        if a == 0 {
            return;
        }
        let stride = self.w as usize;
        for y in r.y..r.bottom() {
            let row = &mut self.px[y as usize * stride + r.x as usize..y as usize * stride + r.right() as usize];
            if a >= 255 {
                row.fill(color);
            } else {
                for p in row.iter_mut() {
                    *p = blend(*p, color, a);
                }
            }
        }
    }

    pub fn stroke_rect(&mut self, r: Rect, t: i32, color: u32) {
        if r.is_empty() {
            return;
        }
        let t = t.min(r.w / 2).min(r.h / 2).max(1);
        self.fill_rect(Rect::new(r.x, r.y, r.w, t), color);
        self.fill_rect(Rect::new(r.x, r.bottom() - t, r.w, t), color);
        self.fill_rect(Rect::new(r.x, r.y + t, t, r.h - 2 * t), color);
        self.fill_rect(Rect::new(r.right() - t, r.y + t, t, r.h - 2 * t), color);
    }

    pub fn hline(&mut self, x0: i32, x1: i32, y: i32, t: i32, color: u32) {
        self.fill_rect(Rect::new(x0.min(x1), y, (x1 - x0).abs(), t), color);
    }
    pub fn vline(&mut self, x: i32, y0: i32, y1: i32, t: i32, color: u32) {
        self.fill_rect(Rect::new(x, y0.min(y1), t, (y1 - y0).abs()), color);
    }

    /// Filled rectangle with anti-aliased rounded corners.
    pub fn fill_round_rect(&mut self, r: Rect, radius: i32, color: u32) {
        let rad = radius.min(r.w / 2).min(r.h / 2);
        if rad <= 0 {
            self.fill_rect(r, color);
            return;
        }
        self.fill_rect(Rect::new(r.x, r.y + rad, r.w, r.h - 2 * rad), color);
        self.fill_rect(Rect::new(r.x + rad, r.y, r.w - 2 * rad, rad), color);
        self.fill_rect(Rect::new(r.x + rad, r.bottom() - rad, r.w - 2 * rad, rad), color);
        let a0 = color >> 24;
        let rf = rad as f32;
        for dy in 0..rad {
            for dx in 0..rad {
                // distance from the corner circle centre, sampled at pixel centre
                let fx = rf - dx as f32 - 0.5;
                let fy = rf - dy as f32 - 0.5;
                let d = (fx * fx + fy * fy).sqrt();
                let cov = (rf - d + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let a = (a0 as f32 * cov) as u32;
                self.put(r.x + dx, r.y + dy, color, a);
                self.put(r.right() - 1 - dx, r.y + dy, color, a);
                self.put(r.x + dx, r.bottom() - 1 - dy, color, a);
                self.put(r.right() - 1 - dx, r.bottom() - 1 - dy, color, a);
            }
        }
    }

    /// Outline of a rounded rectangle, `t` pixels wide, on the inside of its
    /// edge, coloured by position across the rectangle's own width: `left`
    /// up to 70%, a smooth blend to `right` by 90%, `right` after (the border
    /// fade). Anti-aliased; `alpha` (0..=255) dims the whole outline.
    pub fn outline_fade(&mut self, r: Rect, radius: f32, t: f32, left: u32, right: u32, alpha: u32) {
        if r.w <= 0 || r.h <= 0 || t <= 0.0 || alpha == 0 {
            return;
        }
        let rad = radius.min(r.w as f32 / 2.0).min(r.h as f32 / 2.0).max(0.0);
        let (x0, y0) = (r.x as f32, r.y as f32);
        let (hw, hh) = (r.w as f32 / 2.0, r.h as f32 / 2.0);
        let (cx, cy) = (x0 + hw, y0 + hh);
        // Colour per column (the fade runs across the width only).
        let cols: Vec<u32> = (0..r.w)
            .map(|i| {
                let u = (i as f32 + 0.5) / r.w as f32;
                let k = ((u - 0.7) / 0.2).clamp(0.0, 1.0);
                let k = k * k * (3.0 - 2.0 * k);
                fade_mix(left, right, k)
            })
            .collect();
        // Rows near the top and bottom are drawn whole; the rest only near the sides.
        let band = (rad + t).ceil() as i32 + 1;
        let side = t.ceil() as i32 + 1;
        for py in r.y..r.bottom() {
            let full = py < r.y + band || py >= r.bottom() - band;
            let spans: [(i32, i32); 2] = if full { [(r.x, r.right()), (0, 0)] } else { [(r.x, r.x + side), (r.right() - side, r.right())] };
            for (a, b) in spans {
                for px in a..b {
                    let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
                    // Signed distance to the rounded box (negative inside).
                    let qx = (x - cx).abs() - (hw - rad);
                    let qy = (y - cy).abs() - (hh - rad);
                    let d = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - rad;
                    // Coverage of the ring between the edge and t inside it.
                    let cov = (0.5 - d).clamp(0.0, 1.0) - (0.5 - (d + t)).clamp(0.0, 1.0);
                    if cov <= 0.0 {
                        continue;
                    }
                    let a = (cov * alpha as f32).round() as u32;
                    self.put(px, py, cols[(px - r.x) as usize], a.min(255));
                }
            }
        }
    }

    /// A horizontal line `t` pixels thick from x0 to x1 in the border fade
    /// (`left` up to 70% of its length, blending to `right` by 90%).
    pub fn hline_fade(&mut self, x0: i32, x1: i32, y: i32, t: i32, left: u32, right: u32, alpha: u32) {
        let w = (x1 - x0).max(0);
        for i in 0..w {
            let u = (i as f32 + 0.5) / w as f32;
            let k = ((u - 0.7) / 0.2).clamp(0.0, 1.0);
            let k = k * k * (3.0 - 2.0 * k);
            let c = fade_mix(left, right, k);
            for dy in 0..t.max(1) {
                self.put(x0 + i, y + dy, c, alpha.min(255));
            }
        }
    }

    /// Paints `bg` over the parts of `r` outside its rounded corners (so a
    /// panel's content never pokes out past its rounded edge). Anti-aliased.
    pub fn round_corners(&mut self, r: Rect, radius: i32, bg: u32) {
        let rad = radius.min(r.w / 2).min(r.h / 2);
        if rad <= 0 {
            return;
        }
        let rf = rad as f32;
        for dy in 0..rad {
            for dx in 0..rad {
                let fx = rf - dx as f32 - 0.5;
                let fy = rf - dy as f32 - 0.5;
                let d = (fx * fx + fy * fy).sqrt();
                let out = (d - rf + 0.5).clamp(0.0, 1.0);
                if out <= 0.0 {
                    continue;
                }
                let a = (out * 255.0) as u32;
                self.put(r.x + dx, r.y + dy, bg, a);
                self.put(r.right() - 1 - dx, r.y + dy, bg, a);
                self.put(r.x + dx, r.bottom() - 1 - dy, bg, a);
                self.put(r.right() - 1 - dx, r.bottom() - 1 - dy, bg, a);
            }
        }
    }

    /// Anti-aliased filled circle (or ring when `thickness` > 0).
    pub fn circle(&mut self, cx: f32, cy: f32, radius: f32, thickness: f32, color: u32) {
        let a0 = color >> 24;
        let x0 = (cx - radius - 1.0).floor() as i32;
        let x1 = (cx + radius + 1.0).ceil() as i32;
        let y0 = (cy - radius - 1.0).floor() as i32;
        let y1 = (cy + radius + 1.0).ceil() as i32;
        let inner = radius - thickness;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let d = (dx * dx + dy * dy).sqrt();
                let mut cov = (radius - d + 0.5).clamp(0.0, 1.0);
                if thickness > 0.0 {
                    cov = cov.min((d - inner + 0.5).clamp(0.0, 1.0));
                }
                if cov > 0.0 {
                    self.put(x, y, color, (a0 as f32 * cov) as u32);
                }
            }
        }
    }

    /// Anti-aliased fill of closed polygons (pixel coordinates). Overlapping
    /// shapes of the same direction add up; a reversed one cuts a hole.
    pub fn fill_polys(&mut self, polys: &[Vec<(f32, f32)>], color: u32) {
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in polys {
            for &(x, y) in p {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
        if x0 > x1 {
            return;
        }
        let (bx, by) = (x0.floor() as i32 - 1, y0.floor() as i32 - 1);
        let (w, h) = (x1.ceil() as i32 + 2 - bx, y1.ceil() as i32 + 2 - by);
        if Rect::new(bx, by, w, h).intersect(&self.clip).is_empty() || w <= 0 || h <= 0 {
            return;
        }
        let mut r = ttf::Raster::new(w as usize, h as usize);
        for p in polys {
            let n = p.len();
            for i in 0..n {
                let (a, b) = (p[i], p[(i + 1) % n]);
                r.line((a.0 - bx as f32, a.1 - by as f32), (b.0 - bx as f32, b.1 - by as f32));
            }
        }
        let cov = r.coverage();
        let a0 = color >> 24;
        for y in 0..h {
            for x in 0..w {
                let c = cov[(y * w + x) as usize] as u32;
                if c > 0 {
                    self.put(bx + x, by + y, color, c * a0 / 255);
                }
            }
        }
    }

    /// Filled triangle (scanline, no AA - used for small icons).
    pub fn fill_triangle(&mut self, p: [(i32, i32); 3], color: u32) {
        let mut v = p;
        v.sort_by_key(|q| q.1);
        let [(x0, y0), (x1, y1), (x2, y2)] = v;
        let a = color >> 24;
        let edge = |ya: i32, xa: i32, yb: i32, xb: i32, y: i32| -> f32 {
            if yb == ya {
                xa as f32
            } else {
                xa as f32 + (xb - xa) as f32 * (y as f32 + 0.5 - ya as f32) / (yb - ya) as f32
            }
        };
        for y in y0..y2 {
            let xa = edge(y0, x0, y2, x2, y);
            let xb = if y < y1 { edge(y0, x0, y1, x1, y) } else { edge(y1, x1, y2, x2, y) };
            let (l, r) = if xa < xb { (xa, xb) } else { (xb, xa) };
            for x in l.round() as i32..r.round() as i32 {
                self.put(x, y, color, a);
            }
        }
    }

    /// Bresenham line with integer thickness.
    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, t: i32, color: u32) {
        let (mut x, mut y) = (x0, y0);
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let t = t.max(1);
        loop {
            self.fill_rect(Rect::new(x - t / 2, y - t / 2, t, t), color);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Write a raw pixel value (including alpha) into a rect, no blending.
    /// Used to leave transparent "windows" for GPU-composited video.
    pub fn clear_rect(&mut self, r: Rect, value: u32) {
        let r = r.intersect(&self.clip);
        if r.is_empty() {
            return;
        }
        let stride = self.w as usize;
        for y in r.y..r.bottom() {
            self.px[y as usize * stride + r.x as usize..y as usize * stride + r.right() as usize].fill(value);
        }
    }

    /// `blit_scaled`, but enlarged smoothly (between pixels) instead of in blocks.
    pub fn blit_smooth(&mut self, dst: Rect, src: &[u32], sw: usize, sh: usize) {
        // (About the same size: nothing to smooth.)
        if sw < 2 || sh < 2 || dst.w <= sw as i32 + 2 || src.len() < sw * sh {
            return self.blit_scaled(dst, src, sw, sh);
        }
        let vis = dst.intersect(&self.clip);
        if vis.is_empty() {
            return;
        }
        // Source position (pixel, 0..256 toward the next) of each column / row.
        let at = |k: i32, n: i32, s: usize| {
            let p = ((2 * k as i64 + 1) * s as i64 * 128 / n as i64 - 128).clamp(0, (s as i64 - 1) * 256);
            let i = ((p >> 8) as usize).min(s - 2);
            (i, (p - ((i as i64) << 8)) as u32)
        };
        // Two channels at a time: f = 0..=256.
        let mix = |a: u32, b: u32, f: u32| {
            let g = 256 - f;
            let rb = ((a & 0xFF00FF) * g + (b & 0xFF00FF) * f + 0x800080) >> 8 & 0xFF00FF;
            let ag = ((a >> 8) & 0xFF00FF) * g + ((b >> 8) & 0xFF00FF) * f + 0x800080;
            (ag & 0xFF00FF00) | rb
        };
        let cols: Vec<(usize, u32)> = (vis.x..vis.right()).map(|x| at(x - dst.x, dst.w, sw)).collect();
        let stride = self.w as usize;
        for y in vis.y..vis.bottom() {
            let (j, fy) = at(y - dst.y, dst.h, sh);
            let (r0, r1) = (&src[j * sw..(j + 1) * sw], &src[(j + 1) * sw..(j + 2) * sw]);
            let start = y as usize * stride + vis.x as usize;
            for (d, &(i, fx)) in self.px[start..start + cols.len()].iter_mut().zip(&cols) {
                *d = mix(mix(r0[i], r0[i + 1], fx), mix(r1[i], r1[i + 1], fx), fy);
            }
        }
    }

    /// Draw an image (0xFFRRGGBB) scaled into `dst` (nearest neighbour).
    pub fn blit_scaled(&mut self, dst: Rect, src: &[u32], sw: usize, sh: usize) {
        let vis = dst.intersect(&self.clip);
        if vis.is_empty() || sw == 0 || sh == 0 {
            return;
        }
        let stride = self.w as usize;
        // 16.16 fixed-point source steps.
        let step_x = ((sw as u64) << 16) / dst.w as u64;
        let step_y = ((sh as u64) << 16) / dst.h as u64;
        for y in vis.y..vis.bottom() {
            let sy = ((((y - dst.y) as u64) * step_y) >> 16).min(sh as u64 - 1) as usize;
            let srow = &src[sy * sw..sy * sw + sw];
            let drow = &mut self.px[y as usize * stride..y as usize * stride + stride];
            let mut fx = ((vis.x - dst.x) as u64) * step_x;
            for x in vis.x..vis.right() {
                drow[x as usize] = srow[((fx >> 16) as usize).min(sw - 1)];
                fx += step_x;
            }
        }
    }

    /// Draw a `w` x `h` image with straight alpha (0xAARRGGBB) at (x, y).
    pub fn blit_argb_rect(&mut self, x: i32, y: i32, w: i32, h: i32, src: &[u32]) {
        let vis = Rect::new(x, y, w, h).intersect(&self.clip);
        let stride = self.w as usize;
        for yy in vis.y..vis.bottom() {
            let row = (yy - y) as usize * w as usize;
            for xx in vis.x..vis.right() {
                let p = src[row + (xx - x) as usize];
                let a = p >> 24;
                if a > 0 {
                    let d = &mut self.px[yy as usize * stride + xx as usize];
                    *d = blend(*d, p, a);
                }
            }
        }
    }

    /// Draw an `n` x `n` image with straight alpha (0xAARRGGBB) at (x, y).
    pub fn blit_argb(&mut self, x: i32, y: i32, n: usize, src: &[u32]) {
        let dst = Rect::new(x, y, n as i32, n as i32);
        let vis = dst.intersect(&self.clip);
        let stride = self.w as usize;
        for yy in vis.y..vis.bottom() {
            let srow = &src[(yy - y) as usize * n..(yy - y) as usize * n + n];
            for xx in vis.x..vis.right() {
                let p = srow[(xx - x) as usize];
                let a = p >> 24;
                if a > 0 {
                    let d = &mut self.px[yy as usize * stride + xx as usize];
                    *d = blend(*d, p, a);
                }
            }
        }
    }

    /// Draw text with the built-in bitmap font. Returns the advance width.
    pub fn text(&mut self, x: i32, y: i32, s: &str, scale: i32, color: u32) -> i32 {
        font::draw(self, x, y, s, scale, color)
    }

    /// Fill a small block (used by the font module). Opaque colours take a
    /// fast path; translucent ones blend.
    #[inline]
    pub(crate) fn solid(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        self.fill_rect(Rect::new(x, y, w, h), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pictures made smaller average what they cover (a thin line stays
    /// visible), made larger they blend between pixels; flat colour stays exact.
    #[test]
    fn pictures_scale_smoothly() {
        use crate::media::video::Image;
        let line = |x: usize| if x == 3 { 0xFFFF_FFFF } else { 0xFF00_0000u32 };
        let im = Image { w: 9, h: 6, px: (0..54).map(|i| line(i % 9)).collect() };
        let small = im.shrunk(3, 2);
        assert_eq!((small.w, small.h), (3, 2));
        assert_eq!(small.px[..3], [0xFF00_0000, 0xFF55_5555, 0xFF00_0000], "the line shows, a third as bright");
        assert_eq!(im.shrunk(50, 50).px, im.px, "never larger");
        let clear = Image { w: 2, h: 1, px: vec![0xFFFF_0000, 0x0000_00FF] };
        assert_eq!(clear.shrunk(1, 1).px, [0x80FF_0000], "see-through pixels don't tint it");
        let mut c = Canvas::new(40, 40);
        c.blit_smooth(Rect::new(0, 0, 40, 40), &[0xFFFF_FFFF; 16], 4, 4);
        assert!(c.pixels().iter().all(|&p| p == 0xFFFF_FFFF));
        c.blit_smooth(Rect::new(0, 0, 40, 40), &[0xFF00_0000, 0xFFFF_FFFF, 0xFF00_0000, 0xFFFF_FFFF], 2, 2);
        let row: Vec<u32> = (0..40).map(|x| c.pixels()[x] & 255).collect();
        assert!(row.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 20) && row[0] == 0 && row[39] == 255, "{row:?}");
    }

    /// The border fade: green on the left part of the outline, orange at its
    /// right end, nothing inside; round corners left clear.
    #[test]
    fn outline_fades_across_its_own_width() {
        let (green, orange, bg) = (rgb(0x39, 0xff, 0x6a), rgb(0xff, 0x8c, 0x1a), rgb(10, 10, 10));
        let mut c = Canvas::new(120, 40);
        c.clear(bg);
        let r = Rect::new(10, 5, 100, 30);
        c.outline_fade(r, 6.0, 2.0, green, orange, 255);
        let at = |c: &Canvas, x: i32, y: i32| c.px[(y * c.w + x) as usize] & 0x00FF_FFFF;
        assert_eq!(at(&c, 10, 20), green & 0x00FF_FFFF, "left edge green");
        assert_eq!(at(&c, 109, 20), orange & 0x00FF_FFFF, "right edge orange");
        assert_eq!(at(&c, 40, 5), green & 0x00FF_FFFF, "top edge at 30% still green");
        let mid = at(&c, 90, 5);
        assert!(mid != green & 0x00FF_FFFF && mid != orange & 0x00FF_FFFF, "blending at 80%");
        assert_eq!(at(&c, 60, 20), bg & 0x00FF_FFFF, "inside untouched");
        assert_eq!(at(&c, 10, 5), bg & 0x00FF_FFFF, "rounded corner clear");
        // The same fade on a box anywhere: it follows the box, not the window.
        let mut d = Canvas::new(400, 40);
        d.clear(bg);
        d.outline_fade(Rect::new(300, 5, 60, 30), 4.0, 2.0, green, orange, 255);
        assert_eq!(at(&d, 300, 20), green & 0x00FF_FFFF);
        assert_eq!(at(&d, 359, 20), orange & 0x00FF_FFFF);
    }
}
