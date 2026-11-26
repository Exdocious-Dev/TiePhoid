//! Stabilization: a clip's camera shake measured (the whole picture's shift
//! from one frame to the next, on a small luma copy), the path smoothed, and
//! the difference applied as a small shift per frame with just enough zoom to
//! hide the edges (compose::xf_at), in the preview and the export alike.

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
}

impl Stab {
    /// The shift at source time `s` (between samples: in between).
    pub fn at(&self, s: f64) -> (f32, f32) {
        let n = self.dx.len();
        if n == 0 {
            return (0.0, 0.0);
        }
        let p = ((s - self.start) / self.step.max(1e-6)).clamp(0.0, (n - 1) as f64);
        let (i, f) = (p.floor() as usize, (p - p.floor()) as f32);
        let j = (i + 1).min(n - 1);
        (self.dx[i] + (self.dx[j] - self.dx[i]) * f, self.dy[i] + (self.dy[j] - self.dy[i]) * f)
    }

    /// For the project file: "start;step;zoom;dx,dx,..;dy,dy,..".
    pub fn to_text(&self) -> String {
        let list = |v: &[f32]| v.iter().map(|x| format!("{x:.5}")).collect::<Vec<_>>().join(",");
        format!("{};{};{:.4};{};{}", self.start, self.step, self.zoom, list(&self.dx), list(&self.dy))
    }

    pub fn from_text(s: &str) -> Option<Stab> {
        let p: Vec<&str> = s.split(';').collect();
        let list = |t: &str| -> Option<Vec<f32>> { t.split(',').filter(|x| !x.is_empty()).map(|x| x.parse().ok()).collect() };
        let st = Stab { start: p.first()?.parse().ok()?, step: p.get(1)?.parse().ok()?, zoom: p.get(2)?.parse().ok()?, dx: list(p.get(3)?)?, dy: list(p.get(4)?)? };
        (st.dx.len() == st.dy.len() && st.step > 0.0 && st.zoom >= 1.0).then_some(st)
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
fn shift(a: &[u8], b: &[u8]) -> (f32, f32) {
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
    let mut vx = Vec::with_capacity(9);
    let mut vy = Vec::with_capacity(9);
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
        }
    }
    vx.sort_unstable();
    vy.sort_unstable();
    let (mx, my) = (vx[4], vy[4]);
    // Below a pixel: a parabola through the whole picture's costs either side.
    let sub = |m: i32, f: &dyn Fn(i32) -> u32| -> f32 {
        let (l, c, r) = (f(m - 1) as f32, f(m) as f32, f(m + 1) as f32);
        let d = l - 2.0 * c + r;
        if d > 0.0 {
            ((l - r) / (2.0 * d)).clamp(-0.5, 0.5)
        } else {
            0.0
        }
    };
    let fx = sub(mx, &|x| sad(a, b, W, H, x, my, margin, None));
    let fy = sub(my, &|y| sad(a, b, W, H, mx, y, margin, None));
    (mx as f32 + fx, my as f32 + fy)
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

/// Measures the shake of `path`'s video between source times `from` and `to`.
fn analyse(path: &std::path::Path, stream: usize, codec: crate::media::Codec, from: f64, to: f64, step: f64, cancel: &AtomicBool, done: &AtomicU32) -> Result<Stab, String> {
    let mut r = super::export::FrameReader::open(path, stream, codec)?;
    let mut moves = Vec::new();
    let mut prev: Option<Vec<u8>> = None;
    let mut t = from;
    let span = (to - from).max(1e-6);
    while t < to {
        if cancel.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        let Some(f) = r.frame_at(t)? else { break };
        let cur = small(f);
        if let Some(p) = &prev {
            moves.push(shift(p, &cur));
        }
        prev = Some(cur);
        t += step;
        done.store(((t - from) / span * 1000.0).min(1000.0) as u32, Ordering::Relaxed);
    }
    if moves.is_empty() {
        return Err("the clip is too short to steady".into());
    }
    let (dx, dy, zoom) = corrections(&moves, (0.5 / step) as f32);
    Ok(Stab { start: from, step, dx, dy, zoom })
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
        let (from, to) = (c.in_point, c.in_point + c.dur * c.speed);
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
        let r = self.stab_job.as_ref()?.rx.try_recv().ok()?;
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
        let shake = |i: usize| if i % 2 == 0 { 2.0 } else { -2.0 };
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
        let st = Stab { start: 1.5, step: 1.0 / 30.0, dx: cx.clone(), dy: cy, zoom };
        let back = Stab::from_text(&st.to_text()).unwrap();
        assert!((back.zoom - zoom).abs() < 1e-3 && back.dx.len() == cx.len());
        assert!((back.at(1.5 + 0.5 / 30.0).0 - (cx[0] + cx[1]) / 2.0).abs() < 1e-4);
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
