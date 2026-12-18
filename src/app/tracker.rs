// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The tracking engine: follows a subject (a box) or a point from picture to
//! picture. Each subject is followed at its own working size: a small or
//! far-away subject at the footage's full resolution, a big one on a smaller
//! copy (just as exact, faster). Each look predicts where the subject went
//! (from how it was moving), searches around there for the best match of the
//! subject's patch (its own brightness taken out, so light changes don't
//! throw it), refines it to a fraction of a pixel, and can follow the subject
//! getting bigger or smaller. A look that doesn't match well (the subject
//! hidden or gone) keeps the path going where it was heading, searches wider
//! next time, and picks the subject up again when it is back.

use crate::media::av1_decode::Frame;

/// A picture's brightness at full resolution, 8 bits.
pub struct Luma {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Luma {
    pub fn of(f: &Frame) -> Luma {
        let p = &f.planes[0];
        let shift = f.bit_depth.saturating_sub(8) as u32;
        let (w, h) = (f.width.min(p.width).max(1), f.height.min(p.height).max(1));
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            px.extend(p.data[y * p.stride..y * p.stride + w].iter().map(|&v| (v >> shift).min(255) as u8));
        }
        Luma { w, h, px }
    }

    /// The brightness at (x, y) in pixels, between pixels blended, clamped at the edges.
    #[inline]
    fn at(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let r0 = &self.px[y0 * self.w..];
        let r1 = &self.px[y1 * self.w..];
        let a = r0[x0] as f32 + (r0[x1] as f32 - r0[x0] as f32) * fx;
        let b = r1[x0] as f32 + (r1[x1] as f32 - r1[x0] as f32) * fx;
        a + (b - a) * fy
    }
}

/// One look of a track: source time, the subject's middle (shares of the
/// picture), how sure the tracker was (0..1) and its size (1 = as picked).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackPt {
    pub t: f64,
    pub x: f32,
    pub y: f32,
    pub sure: f32,
    pub size: f32,
    /// How far it has turned since it was picked (degrees, clockwise on screen).
    pub turn: f32,
}

/// Below this sureness a look counts as lost (the path coasts on).
pub const LOST: f32 = 0.3;

pub struct Tracker {
    /// Working pixels per footage pixel.
    k: f32,
    pw: usize,
    ph: usize,
    tpl: Vec<f32>,
    /// The template's contrast (mean distance from its mean).
    con: f32,
    /// The subject's middle (footage pixels), its motion per look.
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    size: f32,
    /// Turned (radians, clockwise on screen).
    turn: f32,
    lost: u32,
    /// Search reach (working pixels).
    reach: f32,
    follow_size: bool,
    follow_turn: bool,
    w: usize,
    h: usize,
}

impl Tracker {
    /// Starts on `img` at `at` (shares) with a box of `size` (shares; a point:
    /// a small one). `reach`: how far it may move between looks, in pixels of a
    /// 320-wide copy (the panel's Search setting).
    pub fn new(img: &Luma, at: (f32, f32), size: (f32, f32), reach: i32, follow_size: bool, follow_turn: bool) -> Tracker {
        let (w, h) = (img.w as f32, img.h as f32);
        let bw = (size.0 * w).max(6.0);
        let bh = (size.1 * h).max(6.0);
        // Small subjects at full resolution, big ones on a smaller copy (never below 320 wide).
        let k = (40.0 / bw.min(bh)).clamp((320.0 / w).min(1.0), 1.0);
        let pw = ((bw * k).round() as usize).clamp(8, 96);
        let ph = ((bh * k).round() as usize).clamp(8, 96);
        let mut t = Tracker {
            k,
            pw,
            ph,
            tpl: Vec::new(),
            con: 1.0,
            x: at.0 * w,
            y: at.1 * h,
            vx: 0.0,
            vy: 0.0,
            size: 1.0,
            turn: 0.0,
            lost: 0,
            reach: (reach as f32 * k * w / 320.0).max(4.0),
            follow_size,
            follow_turn,
            w: img.w,
            h: img.h,
        };
        t.tpl = t.sample(img, t.x, t.y, 1.0, 0.0);
        t.con = (t.tpl.iter().map(|v| v.abs()).sum::<f32>() / t.tpl.len() as f32).max(1.0);
        t
    }

    /// The first look (where it was picked).
    pub fn first(&self, t: f64) -> TrackPt {
        TrackPt { t, x: self.x / self.w as f32, y: self.y / self.h as f32, sure: 1.0, size: 1.0, turn: 0.0 }
    }

    /// The patch centred at (cx, cy) footage pixels at `s` times the picked
    /// size, turned by `a` radians, its mean taken out.
    fn sample(&self, img: &Luma, cx: f32, cy: f32, s: f32, a: f32) -> Vec<f32> {
        let step = s / self.k;
        let (hw, hh) = ((self.pw as f32 - 1.0) * 0.5, (self.ph as f32 - 1.0) * 0.5);
        let mut v = Vec::with_capacity(self.pw * self.ph);
        if a == 0.0 {
            let (ox, oy) = (cx - hw * step, cy - hh * step);
            for j in 0..self.ph {
                let y = oy + j as f32 * step;
                for i in 0..self.pw {
                    v.push(img.at(ox + i as f32 * step, y));
                }
            }
        } else {
            let (sn, cs) = a.sin_cos();
            for j in 0..self.ph {
                let dy = (j as f32 - hh) * step;
                for i in 0..self.pw {
                    let dx = (i as f32 - hw) * step;
                    v.push(img.at(cx + dx * cs - dy * sn, cy + dx * sn + dy * cs));
                }
            }
        }
        let m = v.iter().sum::<f32>() / v.len() as f32;
        v.iter_mut().for_each(|p| *p -= m);
        v
    }

    fn sad(&self, img: &Luma, cx: f32, cy: f32, s: f32) -> f32 {
        self.sad_turned(img, cx, cy, s, self.turn)
    }

    fn sad_turned(&self, img: &Luma, cx: f32, cy: f32, s: f32, a: f32) -> f32 {
        self.sample(img, cx, cy, s, a).iter().zip(&self.tpl).map(|(a, b)| (a - b).abs()).sum::<f32>() / self.tpl.len() as f32
    }

    /// The next look.
    pub fn step(&mut self, img: &Luma, t: f64) -> TrackPt {
        let (px, py) = (self.x + self.vx, self.y + self.vy);
        let r = self.reach * (1.0 + self.lost.min(3) as f32);
        let inside = |x: f32, y: f32| (x.clamp(0.0, self.w as f32 - 1.0), y.clamp(0.0, self.h as f32 - 1.0));
        // Coarse: every working pixel for small patches (their detail is fine),
        // every 2 for bigger ones, wider steps only when the search widens a
        // lot; then the neighbours of the best.
        let small = self.pw.min(self.ph) < 32;
        let mut stride = if small { 1.0 } else { 2.0 };
        // (Small patches: every pixel within 48, wider only when lost.)
        let r = if small && self.lost == 0 { r.min(48.0) } else { r };
        if r / stride > 48.0 {
            stride = (r / 48.0).ceil();
        }
        let n = (r / stride).ceil() as i32;
        // Coarse search on several cores when the window is large (each look is
        // independent of the others; the next look still waits on this one).
        let rows: Vec<i32> = (-n..=n).collect();
        let workers = std::thread::available_parallelism().map(|p| p.get()).unwrap_or(1).clamp(1, 8);
        let use_par = workers > 1 && rows.len() >= 8;
        let (mut best, mut all) = if use_par {
            let chunk = rows.len().div_ceil(workers);
            let mut parts = Vec::with_capacity(workers);
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers);
                for chunk_rows in rows.chunks(chunk) {
                    let chunk_rows = chunk_rows.to_vec();
                    handles.push(scope.spawn(|| {
                        let mut local_best = (px, py, f32::MAX);
                        let mut local_all = Vec::with_capacity(chunk_rows.len() * (2 * n as usize + 1));
                        for j in chunk_rows {
                            for i in -n..=n {
                                let (cx, cy) = inside(px + i as f32 * stride / self.k, py + j as f32 * stride / self.k);
                                let s = self.sad(img, cx, cy, self.size);
                                local_all.push(s);
                                if s < local_best.2 {
                                    local_best = (cx, cy, s);
                                }
                            }
                        }
                        (local_best, local_all)
                    }));
                }
                for h in handles {
                    parts.push(h.join().unwrap());
                }
            });
            let mut best = (px, py, f32::MAX);
            let mut all = Vec::new();
            for (b, a) in parts {
                if b.2 < best.2 {
                    best = b;
                }
                all.extend(a);
            }
            (best, all)
        } else {
            let mut best = (px, py, f32::MAX);
            let mut all = Vec::with_capacity(((2 * n + 1) * (2 * n + 1)) as usize);
            for j in -n..=n {
                for i in -n..=n {
                    let (cx, cy) = inside(px + i as f32 * stride / self.k, py + j as f32 * stride / self.k);
                    let s = self.sad(img, cx, cy, self.size);
                    all.push(s);
                    if s < best.2 {
                        best = (cx, cy, s);
                    }
                }
            }
            (best, all)
        };
        // How well things around match in general (the median): a real match is far better.
        let mid = all.len() / 2;
        let typical = *all.select_nth_unstable_by(mid, f32::total_cmp).1;
        let unit = 1.0 / self.k;
        let (bx, by) = (best.0, best.1);
        let m = (stride as i32 - 1).max(1);
        for j in -m..=m {
            for i in -m..=m {
                if i == 0 && j == 0 {
                    continue;
                }
                let (cx, cy) = inside(bx + i as f32 * unit, by + j as f32 * unit);
                let s = self.sad(img, cx, cy, self.size);
                if s < best.2 {
                    best = (cx, cy, s);
                }
            }
        }
        // A fraction of a pixel: a parabola through the best and its neighbours, each way.
        let (bx, by, b0) = best;
        let frac = |m: f32, p: f32| -> f32 {
            let d = m - 2.0 * b0 + p;
            if d > 1e-6 { ((m - p) / (2.0 * d)).clamp(-0.5, 0.5) } else { 0.0 }
        };
        let fx = frac(self.sad(img, bx - unit, by, self.size), self.sad(img, bx + unit, by, self.size));
        let fy = frac(self.sad(img, bx, by - unit, self.size), self.sad(img, bx, by + unit, self.size));
        let (nx, ny) = inside(bx + fx * unit, by + fy * unit);
        let mut sad = b0;
        // Bigger or smaller.
        if self.follow_size && b0 < self.con * 1.2 {
            for s in [self.size * 0.95, self.size * 1.05] {
                let v = self.sad(img, nx, ny, s);
                if v < sad {
                    sad = v;
                    self.size = s.clamp(0.2, 5.0);
                }
            }
        }
        // Turning (a few degrees a look at most).
        if self.follow_turn && sad < self.con * 1.2 {
            let d = 3f32.to_radians();
            for a in [self.turn - d, self.turn + d] {
                let v = self.sad_turned(img, nx, ny, self.size, a);
                if v < sad {
                    sad = v;
                    self.turn = a;
                }
            }
        }
        // Sure: much better than the typical match around, and close to the subject's own patch.
        let rel = 1.0 - sad / typical.max(1e-3);
        let abs = 1.0 - sad / (self.con * 1.5 + 6.0);
        let sure = (rel.min(abs) * 1.25).clamp(0.0, 1.0);
        // After being lost, only a good match counts as found again.
        if sure < LOST || (self.lost > 0 && sure < 0.5) {
            // Hidden or gone: coast where it was heading, slowing; search wider next time.
            self.lost += 1;
            self.vx *= 0.8;
            self.vy *= 0.8;
            let (cx, cy) = inside(px, py);
            self.x = cx;
            self.y = cy;
        } else {
            self.vx = self.vx * 0.5 + (nx - self.x) * 0.5;
            self.vy = self.vy * 0.5 + (ny - self.y) * 0.5;
            self.x = nx;
            self.y = ny;
            self.lost = 0;
            // The look changes slowly (turning, light): the patch follows a little, when sure.
            if sure > 0.6 {
                let now = self.sample(img, nx, ny, self.size, self.turn);
                for (a, b) in self.tpl.iter_mut().zip(&now) {
                    *a = *a * 0.85 + b * 0.15;
                }
            }
        }
        TrackPt { t, x: self.x / self.w as f32, y: self.y / self.h as f32, sure, size: self.size, turn: self.turn.to_degrees() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash(x: usize, y: usize) -> u32 {
        let mut v = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2C1B_3C6D);
        v ^= v >> 12;
        v
    }

    /// A picture: a busy background with a textured square of side `side` at (sx, sy).
    fn scene(w: usize, h: usize, sx: f32, sy: f32, side: f32, lift: u8, hide: bool) -> Luma {
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                if !hide && x >= sx && x < sx + side && y >= sy && y < sy + side {
                    // Detail in cells of at least 2 pixels (a real subject, not noise).
                    let cells = (side / 2.0).min(16.0);
                    let (u, v) = (((x - sx) / side * cells) as usize, ((y - sy) / side * cells) as usize);
                    (hash(u, v) % 90) as u8 + 120 + lift
                } else {
                    (hash(i % w / 3, i / w / 3 + 1000) % 40) as u8 + 60
                }
            })
            .collect();
        Luma { w, h, px }
    }

    /// A square moving (and getting brighter) is followed to a fraction of a pixel.
    #[test]
    fn a_moving_square_is_followed_closely() {
        let (w, h) = (640, 360);
        let first = scene(w, h, 80.0, 120.0, 40.0, 0, false);
        let mut tr = Tracker::new(&first, (100.0 / w as f32, 140.0 / h as f32), (40.0 / w as f32, 40.0 / h as f32), 14, false, false);
        for k in 1..30 {
            let (sx, sy) = (80.0 + k as f32 * 9.3, 120.0 + k as f32 * 2.7);
            let p = tr.step(&scene(w, h, sx, sy, 40.0, k as u8, false), k as f64);
            let (ex, ey) = ((p.x * w as f32) - (sx + 20.0), (p.y * h as f32) - (sy + 20.0));
            assert!(ex.abs() < 1.0 && ey.abs() < 1.0 && p.sure > 0.5, "look {k}: off by {ex:.2}, {ey:.2}, sure {}", p.sure);
        }
    }

    /// A small far-away subject (12 pixels) in a 1920-wide picture: tracked at full resolution.
    #[test]
    fn a_small_distant_subject_is_followed() {
        let (w, h) = (1920, 1080);
        let mut tr = Tracker::new(&scene(w, h, 900.0, 500.0, 12.0, 0, false), (906.0 / w as f32, 506.0 / h as f32), (12.0 / w as f32, 12.0 / h as f32), 14, false, false);
        assert!((tr.k - 1.0).abs() < 1e-6, "full resolution for a small subject");
        for k in 1..12 {
            let (sx, sy) = (900.0 + k as f32 * 5.5, 500.0 - k as f32 * 3.0);
            let p = tr.step(&scene(w, h, sx, sy, 12.0, 0, false), k as f64);
            assert!(((p.x * w as f32) - (sx + 6.0)).abs() < 1.0 && ((p.y * h as f32) - (sy + 6.0)).abs() < 1.0, "look {k}: {p:?}");
        }
    }

    /// Hidden for a few looks: the path coasts (marked unsure), then picks the subject up again.
    #[test]
    fn a_hidden_subject_is_found_again() {
        let (w, h) = (640, 360);
        let mut tr = Tracker::new(&scene(w, h, 100.0, 150.0, 36.0, 0, false), (118.0 / w as f32, 168.0 / h as f32), (36.0 / w as f32, 36.0 / h as f32), 14, false, false);
        let mut lost = 0;
        for k in 1..30 {
            let sx = 100.0 + k as f32 * 6.0;
            let hide = (10..14).contains(&k);
            let p = tr.step(&scene(w, h, sx, 150.0, 36.0, 0, hide), k as f64);
            if hide {
                lost += (p.sure < LOST) as usize;
            } else if k > 16 {
                assert!(((p.x * w as f32) - (sx + 18.0)).abs() < 1.5 && p.sure > 0.5, "look {k}: picked up again {p:?}");
            }
        }
        assert!(lost >= 3, "hidden looks marked unsure");
    }

    /// Coming closer: its size is followed.
    #[test]
    fn a_growing_subject_is_followed_in_size() {
        let (w, h) = (640, 360);
        let mut tr = Tracker::new(&scene(w, h, 300.0, 160.0, 40.0, 0, false), (320.0 / w as f32, 180.0 / h as f32), (40.0 / w as f32, 40.0 / h as f32), 14, true, false);
        let mut last = tr.first(0.0);
        for k in 1..20 {
            let side = 40.0 * (1.0 + k as f32 * 0.02);
            last = tr.step(&scene(w, h, 320.0 - side / 2.0, 180.0 - side / 2.0, side, 0, false), k as f64);
        }
        assert!((last.size - 1.38).abs() < 0.12, "size {}", last.size);
    }

    /// A picture with the textured square turned by `deg` degrees about its middle (cx, cy).
    fn turned(w: usize, h: usize, cx: f32, cy: f32, side: f32, deg: f32) -> Luma {
        let (sn, cs) = deg.to_radians().sin_cos();
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 - cx, (i / w) as f32 - cy);
                // Back into the square's own frame.
                let (u, v) = (x * cs + y * sn + side / 2.0, -x * sn + y * cs + side / 2.0);
                if (0.0..side).contains(&u) && (0.0..side).contains(&v) {
                    let cells = (side / 3.0).min(12.0);
                    (hash((u / side * cells) as usize, (v / side * cells) as usize) % 90) as u8 + 120
                } else {
                    (hash(i % w / 3, i / w / 3 + 1000) % 40) as u8 + 60
                }
            })
            .collect();
        Luma { w, h, px }
    }

    /// Turning while moving: the turn is followed (and the place stays exact).
    #[test]
    fn a_turning_subject_is_followed() {
        let (w, h) = (640, 360);
        let mut tr = Tracker::new(&turned(w, h, 200.0, 180.0, 48.0, 0.0), (200.0 / w as f32, 180.0 / h as f32), (48.0 / w as f32, 48.0 / h as f32), 14, false, true);
        let mut last = tr.first(0.0);
        for k in 1..25 {
            let cx = 200.0 + k as f32 * 4.0;
            last = tr.step(&turned(w, h, cx, 180.0, 48.0, k as f32 * 2.0), k as f64);
            assert!(((last.x * w as f32) - cx).abs() < 1.5, "look {k}: {last:?}");
        }
        assert!((last.turn - 48.0).abs() < 6.0, "turn {}", last.turn);
    }
}
