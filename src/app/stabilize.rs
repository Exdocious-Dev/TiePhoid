// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Stabilization: a clip's camera shake measured (how the picture moves from
//! one frame to the next, on a small luma copy: its shift from 3 x 3 regions,
//! and from how they differ, its turn and zoom), the path smoothed, and the
//! difference applied per frame (shift, turn, zoom) with just enough zoom to
//! hide the edges (compose::xf_at), in the preview and the export alike.
//! Rolling shutter (the picture skewed while the camera pans, its rows taken
//! one after another): the readout time is found from how the skew changes
//! with the panning speed, and each frame's skew taken back out.

use super::editor::{Editor, TrackKind};
use crate::media::av1_decode::Frame;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

/// The analysis size: shifts are measured on a W x H luma copy.
const W: usize = 320;
const H: usize = 180;
/// The most zoom used to hide the moving edges.
const MAX_ZOOM: f32 = 1.12;

/// A clip's stabilization: from source time `start`, one sample per `step`
/// seconds, the shift that steadies the picture (share of the frame's width /
/// height), and the zoom that hides the edges.
#[derive(Debug, PartialEq)]
pub struct Stab {
    pub start: f64,
    pub step: f64,
    pub dx: Vec<f32>,
    pub dy: Vec<f32>,
    pub zoom: f32,
    /// Per sample: the turn (degrees, clockwise), the zoom (its log) and the
    /// rolling-shutter shear (share of the width per height); empty in older projects.
    pub rot: Vec<f32>,
    pub scl: Vec<f32>,
    pub shear: Vec<f32>,
}

/// The correction at one moment (see Stab).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Corr {
    pub dx: f32,
    pub dy: f32,
    pub rot: f32,
    pub scl: f32,
    pub shear: f32,
}

/// How the picture moved from one frame to the next: shift (W x H pixels),
/// turn (radians, clockwise), zoom (relative growth) and skew (the change of
/// the rows' sideways shift per height; both in true proportions).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub dx: f32,
    pub dy: f32,
    pub rot: f32,
    pub scl: f32,
    pub skew: f32,
}

impl Stab {
    /// The shift at source time `s` (between samples: in between).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn at(&self, s: f64) -> (f32, f32) {
        let k = self.at_all(s);
        (k.dx, k.dy)
    }

    /// The whole correction at source time `s` (between samples: in between).
    pub fn at_all(&self, s: f64) -> Corr {
        let n = self.dx.len();
        if n == 0 {
            return Corr::default();
        }
        let p = ((s - self.start) / self.step.max(1e-6)).clamp(0.0, (n - 1) as f64);
        let (i, f) = (p.floor() as usize, (p - p.floor()) as f32);
        let j = (i + 1).min(n - 1);
        let lerp = |v: &[f32]| if v.len() == n { v[i] + (v[j] - v[i]) * f } else { 0.0 };
        Corr { dx: lerp(&self.dx), dy: lerp(&self.dy), rot: lerp(&self.rot), scl: lerp(&self.scl), shear: lerp(&self.shear) }
    }

    /// For the project file: "start;step;zoom;dx,..;dy,..;rot,..;scl,..;shear,.."
    /// (the last three since 2026-11-28).
    pub fn to_text(&self) -> String {
        let list = |v: &[f32]| v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(",");
        format!("{};{};{:.4};{};{};{};{};{}", self.start, self.step, self.zoom, list(&self.dx), list(&self.dy), list(&self.rot), list(&self.scl), list(&self.shear))
    }

    pub fn from_text(s: &str) -> Option<Stab> {
        let p: Vec<&str> = s.split(';').collect();
        let list = |t: &str| -> Option<Vec<f32>> { t.split(',').filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect() };
        let opt = |k: usize| p.get(k).and_then(|t| list(t)).unwrap_or_default();
        let st = Stab { start: p.first()?.parse().ok()?, step: p.get(1)?.parse().ok()?, zoom: p.get(2)?.parse().ok()?, dx: list(p.get(3)?)?, dy: list(p.get(4)?)?, rot: opt(5), scl: opt(6), shear: opt(7) };
        let n = st.dx.len();
        let fits = |v: &Vec<f32>| v.is_empty() || v.len() == n;
        (st.dy.len() == n && fits(&st.rot) && fits(&st.scl) && fits(&st.shear) && st.step > 0.0 && st.zoom >= 1.0).then_some(st)
    }
}

/// A frame's luma as a W x H copy (box-averaged, 8-bit).
fn small(f: &Frame) -> Vec<u8> {
    let p = &f.planes[0];
    let shift = f.bit_depth.saturating_sub(8) as u32;
    let (fw, fh) = (f.width.min(p.width).max(1), f.height.min(p.height).max(1));
    let mut out = Vec::with_capacity(W * H);
    for y in 0..H {
        let (y0, y1) = (y * fh / H, ((y + 1) * fh / H).max(y * fh / H + 1).min(fh));
        for x in 0..W {
            let (x0, x1) = (x * fw / W, ((x + 1) * fw / W).max(x * fw / W + 1).min(fw));
            // (A 2 x 2 sample of each box: enough for motion, quick.)
            let (ym, xm) = ((y0 + y1) / 2, (x0 + x1) / 2);
            let s = [(y0, x0), (y0, xm), (ym, x0), (ym, xm)].iter().map(|&(yy, xx)| (p.data[yy * p.stride + xx] >> shift) as u32).sum::<u32>();
            out.push((s / 4) as u8);
        }
    }
    out
}

/// Sum of |a - b shifted by (dx, dy)| over the inside of region (rx, ry) of a 3 x 3 grid.
fn sad(a: &[u8], b: &[u8], w: usize, h: usize, dx: i32, dy: i32, margin: usize, region: Option<(usize, usize)>) -> u32 {
    let (xs, xe, ys, ye) = match region {
        Some((rx, ry)) => {
            let (cw, ch) = ((w - 2 * margin) / 3, (h - 2 * margin) / 3);
            (margin + rx * cw, margin + (rx + 1) * cw, margin + ry * ch, margin + (ry + 1) * ch)
        }
        None => (margin, w - margin, margin, h - margin),
    };
    let mut s = 0u32;
    for y in ys..ye {
        let by = (y as i32 + dy) as usize;
        let (ra, rb) = (&a[y * w..y * w + w], &b[by * w..by * w + w]);
        for x in xs..xe {
            s += (ra[x] as i32 - rb[(x as i32 + dx) as usize] as i32).unsigned_abs();
        }
    }
    s
}

/// How far the picture moved from `a` to `b` (b(x) ~ a(x - d)), in W x H pixels:
/// a coarse search at quarter size, then each of 3 x 3 regions at full size
/// (their median: moving people don't drag it), refined below a pixel.
#[cfg_attr(not(test), allow(dead_code))]
fn shift(a: &[u8], b: &[u8]) -> (f32, f32) {
    let m = motion(a, b, W as f32 / H as f32);
    (m.dx, m.dy)
}

/// How the picture moved from `a` to `b` (`aspect`: the frame's width /
/// height): the regions' shifts below a pixel, their median for the shift,
/// and an affine fit of how they differ (regions that disagree, like someone
/// walking, left out) for the turn, zoom and skew.
pub fn motion(a: &[u8], b: &[u8], aspect: f32) -> Motion {
    let quarter = |v: &[u8]| -> Vec<u8> {
        let (qw, qh) = (W / 4, H / 4);
        (0..qw * qh).map(|i| {
            let (x, y) = ((i % qw) * 4, (i / qw) * 4);
            let mut s = 0u32;
            for yy in 0..4 {
                for xx in 0..4 {
                    s += v[(y + yy) * W + x + xx] as u32;
                }
            }
            (s / 16) as u8
        }).collect()
    };
    let (qa, qb) = (quarter(a), quarter(b));
    let mut best = (u32::MAX, 0i32, 0i32);
    for dy in -8..=8 {
        for dx in -8..=8 {
            let s = sad(&qa, &qb, W / 4, H / 4, dx, dy, 9, None);
            if s < best.0 {
                best = (s, dx, dy);
            }
        }
    }
    let (cx, cy) = (best.1 * 4, best.2 * 4);
    // Full size, per region, around the coarse answer. (b(x + d) ~ a(x).)
    let margin = 40;
    // Below a pixel: a parabola through the costs either side.
    let sub = |m: i32, f: &dyn Fn(i32) -> u32| -> f32 {
        let (l, c, r) = (f(m - 1) as f32, f(m) as f32, f(m + 1) as f32);
        let d = l - 2.0 * c + r;
        if d > 0.0 {
            ((l - r) / (2.0 * d)).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    };
    let mut vx = Vec::with_capacity(9);
    let mut vy = Vec::with_capacity(9);
    // (Each region's shift below a pixel, and its centre from the picture's.)
    let mut regions: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(9);
    let (cw, ch) = ((W - 2 * margin) / 3, (H - 2 * margin) / 3);
    for ry in 0..3 {
        for rx in 0..3 {
            let mut b2 = (u32::MAX, cx, cy);
            for dy in cy - 4..=cy + 4 {
                for dx in cx - 4..=cx + 4 {
                    let s = sad(a, b, W, H, dx, dy, margin, Some((rx, ry)));
                    if s < b2.0 {
                        b2 = (s, dx, dy);
                    }
                }
            }
            vx.push(b2.1);
            vy.push(b2.2);
            let within = |d: i32| (1 - margin as i32..margin as i32).contains(&d);
            let (fx, fy) = if within(b2.1 - 1) && within(b2.1 + 1) && within(b2.2 - 1) && within(b2.2 + 1) {
                (sub(b2.1, &|x| sad(a, b, W, H, x, b2.2, margin, Some((rx, ry)))), sub(b2.2, &|y| sad(a, b, W, H, b2.1, y, margin, Some((rx, ry)))))
            } else {
                (0.0, 0.0)
            };
            let (px, py) = ((margin + rx * cw + cw / 2) as f32 - W as f32 / 2.0, (margin + ry * ch + ch / 2) as f32 - H as f32 / 2.0);
            regions.push((px, py, b2.1 as f32 + fx, b2.2 as f32 + fy));
        }
    }
    vx.sort_unstable();
    vy.sort_unstable();
    let (mx, my) = (vx[4], vy[4]);
    let fx = sub(mx, &|x| sad(a, b, W, H, x, my, margin, None));
    let fy = sub(my, &|y| sad(a, b, W, H, mx, y, margin, None));
    let (tx, ty) = (mx as f32 + fx, my as f32 + fy);
    // In true proportions (units of the frame's height): x scaled by the aspect.
    let (kx, ky) = (aspect / W as f32, 1.0 / H as f32);
    let pts: Vec<(f32, f32, f32, f32)> = regions.iter().map(|&(px, py, dx, dy)| (px * kx, py * ky, (dx - tx) * kx, (dy - ty) * ky)).collect();
    // dx = a1 x + a2 y, dy = a3 x + a4 y about the shift; twice, the second
    // time without the regions far off the first fit.
    let fit = |use_: &[bool]| -> (f32, f32, f32, f32) {
        let (mut sxx, mut syy, mut s1, mut s2, mut s3, mut s4) = (0f32, 0f32, 0f32, 0f32, 0f32, 0f32);
        for (k, &(x, y, dx, dy)) in pts.iter().enumerate() {
            if !use_[k] {
                continue;
            }
            sxx += x * x;
            syy += y * y;
            s1 += x * dx;
            s2 += y * dx;
            s3 += x * dy;
            s4 += y * dy;
        }
        let d = |n: f32, q: f32| if q > 1e-9 { n / q } else { 0.0 };
        (d(s1, sxx), d(s2, syy), d(s3, sxx), d(s4, syy))
    };
    let all = [true; 9];
    let first = fit(&all);
    let off = |&(x, y, dx, dy): &(f32, f32, f32, f32)| ((dx - first.0 * x - first.1 * y).powi(2) + (dy - first.2 * x - first.3 * y).powi(2)).sqrt();
    let tol = 1.5 * ky;
    let keep: Vec<bool> = pts.iter().map(|p| off(p) < tol).collect();
    let (a1, a2, a3, _a4) = if keep.iter().filter(|k| **k).count() >= 6 { fit(&keep) } else { first };
    // A turn moves the right side down (a3) and the top right (-a2); a skew
    // moves only the rows sideways (a2): turn from a3, skew what is left of a2.
    Motion { dx: tx, dy: ty, rot: a3, scl: a1, skew: a2 + a3 }
}

/// The corrections from the measured frame-to-frame shifts (W x H pixels):
/// the camera path, smoothed over about `smooth` samples either side, minus
/// the path; as shares of the frame, with the zoom that hides the edges.
pub fn corrections(moves: &[(f32, f32)], smooth: f32) -> (Vec<f32>, Vec<f32>, f32) {
    let n = moves.len() + 1;
    let (mut px, mut py) = (vec![0f32; n], vec![0f32; n]);
    for (i, m) in moves.iter().enumerate() {
        px[i + 1] = px[i] + m.0;
        py[i + 1] = py[i] + m.1;
    }
    let sigma = (smooth / 2.0).max(1.0);
    let reach = (3.0 * sigma) as isize;
    let gauss = |p: &[f32], i: usize| -> f32 {
        let (mut s, mut wsum) = (0f32, 0f32);
        for k in -reach..=reach {
            let j = i as isize + k;
            if j < 0 || j >= n as isize {
                continue;
            }
            let wt = (-(k * k) as f32 / (2.0 * sigma * sigma)).exp();
            s += wt * p[j as usize];
            wsum += wt;
        }
        s / wsum
    };
    let cx: Vec<f32> = (0..n).map(|i| (gauss(&px, i) - px[i]) / W as f32).collect();
    let cy: Vec<f32> = (0..n).map(|i| (gauss(&py, i) - py[i]) / H as f32).collect();
    // Zoom z hides a shift c when c * z <= (z - 1) / 2: z = 1 / (1 - 2 c).
    let most = cx.iter().chain(&cy).fold(0f32, |m, v| m.max(v.abs()));
    let zoom = (1.0 / (1.0 - 2.0 * most).max(0.01)).clamp(1.0, MAX_ZOOM);
    let lim = (zoom - 1.0) / (2.0 * zoom);
    let clamp = |v: Vec<f32>| v.into_iter().map(|x| x.clamp(-lim, lim)).collect();
    (clamp(cx), clamp(cy), zoom)
}

/// The zoom needed so the picture still covers the frame at every corner
/// with correction `c` (and a picture of width / height `aspect`).
fn zoom_needed(c: &Corr, aspect: f32) -> f32 {
    let covers = |z: f32| -> bool {
        let xf = super::compose::Transform { scale: z * c.scl.exp(), rot: c.rot, shear: c.shear, ..Default::default() };
        let xf = super::compose::Transform { x: c.dx * xf.scale, y: c.dy * xf.scale, ..xf };
        [(0.0f32, 0.0f32), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)].iter().all(|&(u, v)| xf.source(u.clamp(0.001, 0.999), v.clamp(0.001, 0.999), aspect).is_some())
    };
    let (mut lo, mut hi) = (1.0f32, 2.0f32);
    if covers(lo) {
        return lo;
    }
    for _ in 0..24 {
        let m = (lo + hi) / 2.0;
        if covers(m) {
            hi = m;
        } else {
            lo = m;
        }
    }
    hi
}

/// The whole correction from the frame-to-frame motions (`aspect`: the
/// picture's width / height): shift (as before), turn and zoom smoothed the
/// same way, the rolling-shutter shear from the readout time found over the
/// clip; then scaled back where it would need more zoom than MAX_ZOOM.
pub fn corrections_all(moves: &[Motion], smooth: f32, aspect: f32) -> (Vec<Corr>, f32) {
    let shifts: Vec<(f32, f32)> = moves.iter().map(|m| (m.dx, m.dy)).collect();
    let (cx, cy, _) = corrections(&shifts, smooth);
    let n = moves.len() + 1;
    // Turn and zoom paths, smoothed (as the shift).
    let path = |f: &dyn Fn(&Motion) -> f32| {
        let mut p = vec![0f32; n];
        for (i, m) in moves.iter().enumerate() {
            p[i + 1] = p[i] + f(m);
        }
        p
    };
    let (pr, ps) = (path(&|m| m.rot), path(&|m| m.scl));
    let sigma = (smooth / 2.0).max(1.0);
    let reach = (3.0 * sigma) as isize;
    let gauss = |p: &[f32], i: usize| -> f32 {
        let (mut s, mut wsum) = (0f32, 0f32);
        for k in -reach..=reach {
            let j = i as isize + k;
            if j < 0 || j >= n as isize {
                continue;
            }
            let wt = (-(k * k) as f32 / (2.0 * sigma * sigma)).exp();
            s += wt * p[j as usize];
            wsum += wt;
        }
        s / wsum
    };
    // Rolling shutter: the skew changes by readout x (change of speed); speed
    // in heights per frame. A readout found only with enough change of speed.
    let speed: Vec<f32> = moves.iter().map(|m| m.dx * aspect / W as f32).collect();
    let (mut num, mut den) = (0f32, 0f32);
    for i in 1..moves.len() {
        let dv = speed[i] - speed[i - 1];
        num += moves[i].skew * dv;
        den += dv * dv;
    }
    let readout = if den > 1e-4 * moves.len() as f32 { (num / den).clamp(0.0, 1.0) } else { 0.0 };
    let mut out: Vec<Corr> = (0..n)
        .map(|i| {
            // The frame's own skew: readout x its speed (the moves either side).
            let v = match (i.checked_sub(1).map(|k| speed[k]), speed.get(i)) {
                (Some(a), Some(b)) => (a + b) / 2.0,
                (Some(a), None) => a,
                (None, Some(b)) => *b,
                _ => 0.0,
            };
            Corr { dx: cx[i], dy: cy[i], rot: (gauss(&pr, i) - pr[i]).to_degrees(), scl: gauss(&ps, i) - ps[i], shear: -readout * v / aspect }
        })
        .collect();
    // The zoom: enough at every sample; more than MAX_ZOOM scales the correction back.
    let need = |c: &[Corr]| c.iter().map(|k| zoom_needed(k, aspect)).fold(1.0f32, f32::max);
    let mut zoom = need(&out);
    if zoom > MAX_ZOOM {
        let (mut lo, mut hi) = (0f32, 1f32);
        for _ in 0..16 {
            let m = (lo + hi) / 2.0;
            let scaled: Vec<Corr> = out.iter().map(|k| Corr { dx: k.dx * m, dy: k.dy * m, rot: k.rot * m, scl: k.scl * m, shear: k.shear * m }).collect();
            if need(&scaled) <= MAX_ZOOM {
                lo = m;
            } else {
                hi = m;
            }
        }
        out.iter_mut().for_each(|k| *k = Corr { dx: k.dx * lo, dy: k.dy * lo, rot: k.rot * lo, scl: k.scl * lo, shear: k.shear * lo });
        zoom = need(&out).min(MAX_ZOOM);
    }
    (out, zoom)
}

/// Measures the shake of `path`'s video between source times `from` and `to`.
fn analyse(path: &std::path::Path, stream: usize, codec: crate::media::Codec, from: f64, to: f64, step: f64, cancel: &AtomicBool, done: &AtomicU32) -> Result<Stab, String> {
    let mut r = super::export::FrameReader::open(path, stream, codec)?;
    let mut moves = Vec::new();
    let mut prev: Option<Vec<u8>> = None;
    let mut t = from;
    let span = (to - from).max(1e-6);
    let mut aspect = 16.0 / 9.0;
    while t < to {
        if cancel.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        let Some(f) = r.frame_at(t)? else { break };
        aspect = f.width.max(1) as f32 / f.height.max(1) as f32;
        let cur = small(f);
        if let Some(p) = &prev {
            moves.push(motion(p, &cur, aspect));
        }
        prev = Some(cur);
        t += step;
        done.store(((t - from) / span * 1000.0).min(1000.0) as u32, Ordering::Relaxed);
    }
    if moves.is_empty() {
        return Err("the clip is too short to steady".into());
    }
    let (cs, zoom) = corrections_all(&moves, (0.5 / step) as f32, aspect);
    Ok(Stab { start: from, step, dx: cs.iter().map(|c| c.dx).collect(), dy: cs.iter().map(|c| c.dy).collect(), zoom, rot: cs.iter().map(|c| c.rot).collect(), scl: cs.iter().map(|c| c.scl).collect(), shear: cs.iter().map(|c| c.shear).collect() })
}

/// A clip being analysed on a thread.
pub struct StabJob {
    pub clip: u64,
    rx: Receiver<Result<Stab, String>>,
    /// Progress, 0..1000.
    pub done: Arc<AtomicU32>,
    cancel: Arc<AtomicBool>,
}

impl Drop for StabJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Editor {
    /// Starts measuring video clip `cid`'s shake. Err: why it can't start.
    pub fn start_stabilize(&mut self, cid: u64) -> Result<String, String> {
        if self.stab_job.is_some() {
            return Err("Already steadying a clip".into());
        }
        let c = self.clips.iter().find(|c| c.id == cid && c.kind == TrackKind::Video).ok_or("Only video clips can be steadied")?;
        if c.speed == 0.0 {
            return Err("A freeze frame doesn't shake".into());
        }
        let m = self.media.iter().find(|m| m.id == c.media).ok_or("The clip's media is missing")?;
        let v = m.info.video().ok_or("The clip has no picture")?;
        let (path, stream, codec) = (m.info.path.clone(), v.index, v.codec);
        let (from, to) = (c.in_point, c.src_end());
        let step = 1.0 / if v.fps > 0.0 { v.fps } else { self.fps.max(1.0) };
        let done = Arc::new(AtomicU32::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (d, k) = (done.clone(), cancel.clone());
        std::thread::Builder::new()
            .name("tiephoid-stabilize".into())
            .spawn(move || {
                let _ = tx.send(analyse(&path, stream, codec, from, to, step, &k, &d));
            })
            .map_err(|e| format!("couldn't start: {e}"))?;
        self.stab_job = Some(StabJob { clip: cid, rx, done, cancel });
        Ok("Steadying the clip...".into())
    }

    /// A finished analysis: the clip gets its stabilization (one undo step).
    pub fn poll_stabilize(&mut self) -> Option<String> {
        let Some(r) = super::job::finished(&self.stab_job.as_ref()?.rx)? else {
            self.stab_job = None;
            return Some(super::job::stopped("Stabilizing"));
        };
        let cid = self.stab_job.take().map(|j| j.clip)?;
        Some(match r {
            Err(e) => format!("Couldn't steady the clip: {e}"),
            Ok(st) => {
                let zoom = st.zoom;
                self.begin_edit("Stabilize");
                let st = Arc::new(st);
                // (Its linked copies show the same picture: they get it too.)
                for c in self.clips.iter_mut().filter(|c| c.id == cid) {
                    c.stab = Some(st.clone());
                }
                format!("Clip steadied (zoomed in {:.0}% to hide the edges).", (zoom - 1.0) * 100.0)
            }
        })
    }

    /// Takes the clip's stabilization off (undoable).
    pub fn remove_stabilize(&mut self, cid: u64) -> String {
        self.begin_edit("Remove stabilization");
        for c in self.clips.iter_mut().filter(|c| c.id == cid) {
            c.stab = None;
        }
        "Stabilization removed.".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A textured picture moved by (ox, oy) pixels.
    fn picture(ox: f32, oy: f32) -> Vec<u8> {
        (0..W * H)
            .map(|i| {
                let (x, y) = ((i % W) as f32 - ox, (i / W) as f32 - oy);
                (128.0 + 50.0 * (x * 0.21).sin() * (y * 0.17).cos() + 40.0 * ((x * 0.05 + y * 0.07).sin())) as u8
            })
            .collect()
    }

    #[test]
    fn measures_a_known_shake_and_steadies_it() {
        for &(dx, dy) in &[(3.0f32, -2.0f32), (-7.0, 5.0), (0.5, 0.0), (12.0, -9.0)] {
            let (mx, my) = shift(&picture(0.0, 0.0), &picture(dx, dy));
            assert!((mx - dx).abs() < 0.35 && (my - dy).abs() < 0.35, "moved ({dx}, {dy}), measured ({mx:.2}, {my:.2})");
        }
        // A steady pan with shake on top: the corrections cancel the shake, not the pan.
        let shake = |i: usize| if i.is_multiple_of(2) { 2.0 } else { -2.0 };
        let moves: Vec<(f32, f32)> = (0..60).map(|i| (1.0 + shake(i), 0.0)).collect();
        let (cx, cy, zoom) = corrections(&moves, 15.0);
        assert!(zoom > 1.0 && zoom <= MAX_ZOOM);
        assert!(cy.iter().all(|v| v.abs() < 1e-6));
        // The steadied path (path + correction) moves about evenly.
        let mut p = 0f32;
        let mut steps = Vec::new();
        for (i, m) in moves.iter().enumerate() {
            let before = p + cx[i] * W as f32;
            p += m.0;
            steps.push(p + cx[i + 1] * W as f32 - before);
        }
        let mid = &steps[15..45];
        assert!(mid.iter().all(|s| (s - 1.0).abs() < 0.3), "{mid:?}");
        // The project text keeps it.
        let st = Stab { start: 1.5, step: 1.0 / 30.0, dx: cx.clone(), dy: cy, zoom, rot: Vec::new(), scl: Vec::new(), shear: Vec::new() };
        let back = Stab::from_text(&st.to_text()).unwrap();
        assert!((back.zoom - zoom).abs() < 1e-3 && back.dx.len() == cx.len());
        assert!((back.at(1.5 + 0.5 / 30.0).0 - (cx[0] + cx[1]) / 2.0).abs() < 1e-4);
    }

    /// A textured picture: point (x, y) of the frame shows the texture at
    /// `map(x, y)` (the camera's motion, in W x H pixels).
    fn picture_with(map: &dyn Fn(f32, f32) -> (f32, f32)) -> Vec<u8> {
        (0..W * H)
            .map(|i| {
                let (x, y) = map((i % W) as f32, (i / W) as f32);
                (128.0 + 50.0 * (x * 0.21).sin() * (y * 0.17).cos() + 40.0 * ((x * 0.05 + y * 0.07).sin())) as u8
            })
            .collect()
    }

    /// A turn and a zoom between two frames are measured (as well as the shift).
    #[test]
    fn measures_turn_and_zoom() {
        let aspect = W as f32 / H as f32;
        let (cx, cy) = (W as f32 / 2.0, H as f32 / 2.0);
        for &(deg, zoom, sx) in &[(1.5f32, 1.0f32, 0.0f32), (-2.0, 1.0, 3.0), (0.0, 1.03, 0.0), (1.0, 0.98, -2.0)] {
            let th = deg.to_radians();
            let a = picture_with(&|x, y| (x, y));
            // The content turned clockwise by th and grown by zoom about the centre, then shifted.
            let b = picture_with(&|x, y| {
                let (dx, dy) = ((x - sx - cx) / zoom, (y - cy) / zoom);
                let (s, c) = th.sin_cos();
                (cx + dx * c + dy * s, cy - dx * s + dy * c)
            });
            let m = motion(&a, &b, aspect);
            assert!((m.rot - th).abs() < 0.004, "turn {deg}: measured {:.2} degrees", m.rot.to_degrees());
            assert!((m.scl - (zoom - 1.0)).abs() < 0.006, "zoom {zoom}: measured {:.3}", 1.0 + m.scl);
            assert!((m.dx - sx).abs() < 0.5, "shift {sx}: measured {:.2}", m.dx);
        }
    }

    /// Rolling shutter: a pan whose speed changes, each frame's rows skewed by
    /// readout x speed. The readout is found and the skew taken out.
    #[test]
    fn finds_the_rolling_shutter_readout() {
        let aspect = W as f32 / H as f32;
        let readout = 0.6f32;
        // Speeds (pixels a frame) that change: 0, 6, -4, 8 ... and the positions.
        let speeds: Vec<f32> = (0..24).map(|i| [0.0, 6.0, -4.0, 8.0, 2.0, -6.0][i % 6]).collect();
        let mut pos = 0f32;
        let mut frames = Vec::new();
        for &v in &speeds {
            pos += v;
            let p = pos;
            // Row y is taken readout x (its share of the height) later: moved that much further.
            frames.push(picture_with(&|x, y| (x - p - v * readout * (y - H as f32 / 2.0) / H as f32, y)));
        }
        let moves: Vec<Motion> = frames.windows(2).map(|w| motion(&w[0], &w[1], aspect)).collect();
        let (cs, zoom) = corrections_all(&moves, 6.0, aspect);
        assert!(zoom <= MAX_ZOOM);
        // Each frame's shear undoes its skew: the skew there is readout x speed (heights).
        let k = 8; // (a frame inside, with moves either side)
        let v = (moves[k - 1].dx + moves[k].dx) / 2.0 / H as f32;
        let want = -readout * v / aspect;
        assert!((cs[k].shear - want).abs() < 0.25 * want.abs().max(0.002), "shear {} want {}", cs[k].shear, want);
        // A steady pan alone: nothing to tell the readout by, no shear.
        let steady: Vec<Motion> = (0..20).map(|_| Motion { dx: 5.0, ..Default::default() }).collect();
        let (cs2, _) = corrections_all(&steady, 6.0, aspect);
        assert!(cs2.iter().all(|c| c.shear == 0.0));
    }

    /// The correction's turn, zoom and shear go into the project text and back.
    #[test]
    fn keeps_turn_zoom_and_shear() {
        let st = Stab { start: 0.0, step: 0.5, dx: vec![0.01, 0.0], dy: vec![0.0, 0.02], zoom: 1.05, rot: vec![0.5, -0.25], scl: vec![0.01, 0.0], shear: vec![0.0, 0.003] };
        let back = Stab::from_text(&st.to_text()).unwrap();
        assert_eq!(back.rot, st.rot);
        assert!((back.at_all(0.25).rot - 0.125).abs() < 1e-5);
        // An older project (shift only) still reads.
        let old = Stab::from_text("0;0.5;1.05;0.01,0;0,0.02").unwrap();
        assert!(old.rot.is_empty() && old.at_all(0.0).rot == 0.0);
    }

    /// TIEPHOID_STAB_FILE=<shaky video>: the measured shake, and how much the
    /// steadied path still jumps from frame to frame (vs. before).
    #[test]
    fn steadies_a_real_shaky_clip() {
        let Ok(f) = std::env::var("TIEPHOID_STAB_FILE") else { return };
        let info = crate::media::probe(std::path::Path::new(&f)).unwrap();
        let v = info.video().unwrap();
        let mut r = crate::app::export::FrameReader::open(std::path::Path::new(&f), v.index, v.codec).unwrap();
        let step = 1.0 / v.fps.max(1.0);
        let (mut moves, mut prev, mut t) = (Vec::new(), None::<Vec<u8>>, 0.0);
        while t < info.duration.min(8.0) {
            let Some(fr) = r.frame_at(t).unwrap() else { break };
            let cur = small(fr);
            if let Some(p) = &prev {
                moves.push(shift(p, &cur));
            }
            prev = Some(cur);
            t += step;
        }
        let (cx, _, zoom) = corrections(&moves, (0.5 / step) as f32);
        // Frame-to-frame jumps of the path, before and after (W pixels).
        let jerk = |m: &[f32]| (m.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f32>() / m.len() as f32).sqrt();
        let before: Vec<f32> = moves.iter().map(|m| m.0).collect();
        let after: Vec<f32> = (0..moves.len()).map(|i| moves[i].0 + (cx[i + 1] - cx[i]) * W as f32).collect();
        eprintln!("frames {}, zoom {zoom:.3}, first moves {:?}, jerk before {:.2} after {:.2}", moves.len() + 1, &before[..6.min(before.len())], jerk(&before), jerk(&after));
        for (i, v) in moves.iter().enumerate().take(8) {
            eprintln!("move {i}: ({:.2}, {:.2})", v.0, v.1);
        }
    }
}
