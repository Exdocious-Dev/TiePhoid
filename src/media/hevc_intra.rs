// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC intra prediction (ITU-T H.265 8.4.2, 8.4.4.2): reference sample
//! substitution and filtering, planar, DC and the 33 angular modes, and the
//! luma / chroma mode derivation. Part of the HEVC decoder (see hevc.rs).


/// intraPredAngle for modes 2..=34 (table 8-4).
const INTRA_ANGLE: [i32; 33] = [32, 26, 21, 17, 13, 9, 5, 2, 0, -2, -5, -9, -13, -17, -21, -26, -32, -26, -21, -17, -13, -9, -5, -2, 0, 2, 5, 9, 13, 17, 21, 26, 32];

/// invAngle for modes 11..=25 (table 8-5).
fn inv_angle(mode: u32) -> i32 {
    [-4096, -1638, -910, -630, -482, -390, -315, -256, -315, -390, -482, -630, -910, -1638, -4096][(mode - 11) as usize]
}

/// Reference samples of an n x n block: index 0 of both is p[-1][-1] (the
/// corner); `left[1 + y]` = p[-1][y] and `top[1 + x]` = p[x][-1] for 0..2n.
#[derive(Clone)]
pub struct Refs {
    pub left: Vec<i32>,
    pub top: Vec<i32>,
}

/// Substitution of unavailable references (8.4.4.2.2); inputs use the same layout (None = unavailable).
pub fn substitute(left: &[Option<i32>], top: &[Option<i32>], bit_depth: u32) -> Refs {
    let n2 = left.len() - 1;
    // Search order: p[-1][2n-1] up to p[-1][-1], then p[0][-1] .. p[2n-1][-1].
    let mut seq: Vec<Option<i32>> = Vec::with_capacity(2 * n2 + 1);
    for y in (0..n2).rev() {
        seq.push(left[1 + y]);
    }
    seq.push(left[0]);
    for x in 0..n2 {
        seq.push(top[1 + x]);
    }
    let out: Vec<i32> = match seq.iter().flatten().next() {
        None => vec![1 << (bit_depth - 1); seq.len()],
        Some(&first) => {
            let mut prev = first;
            seq.iter()
                .map(|v| {
                    if let Some(v) = v {
                        prev = *v;
                    }
                    prev
                })
                .collect()
        }
    };
    let mut l = vec![0; n2 + 1];
    let mut t = vec![0; n2 + 1];
    for y in 0..n2 {
        l[1 + y] = out[n2 - 1 - y];
    }
    l[0] = out[n2];
    t[0] = out[n2];
    for x in 0..n2 {
        t[1 + x] = out[n2 + 1 + x];
    }
    Refs { left: l, top: t }
}

/// Reference filtering (8.4.4.2.3) for luma (or 4:4:4 chroma) blocks.
pub fn filter_refs(r: &mut Refs, n: usize, mode: u32, strong: bool, bit_depth: u32) {
    if mode == 1 || n == 4 {
        return;
    }
    let min_dist = (mode as i32 - 26).abs().min((mode as i32 - 10).abs());
    let thres = match n {
        8 => 7,
        16 => 1,
        _ => 0,
    };
    if min_dist <= thres {
        return;
    }
    let c = r.left[0];
    let (l, t) = (r.left.clone(), r.top.clone());
    let thr = 1 << (bit_depth - 5);
    if strong && n == 32 && (c + t[2 * n] - 2 * t[n]).abs() < thr && (c + l[2 * n] - 2 * l[n]).abs() < thr {
        // Bi-linear (8-30 .. 8-34): corner and far ends kept.
        let (bl, tr) = (l[2 * n], t[2 * n]);
        for i in 0..63 {
            r.left[1 + i] = ((63 - i as i32) * c + (i as i32 + 1) * bl + 32) >> 6;
            r.top[1 + i] = ((63 - i as i32) * c + (i as i32 + 1) * tr + 32) >> 6;
        }
        return;
    }
    let corner = (l[1] + 2 * c + t[1] + 2) >> 2;
    r.left[0] = corner;
    r.top[0] = corner;
    for i in 0..2 * n - 1 {
        // Neighbours along the line: the corner sits before index 1.
        let (lp, tp) = if i == 0 { (c, c) } else { (l[i], t[i]) };
        r.left[1 + i] = (l[i + 2] + 2 * l[1 + i] + lp + 2) >> 2;
        r.top[1 + i] = (t[i + 2] + 2 * t[1 + i] + tp + 2) >> 2;
    }
}

/// Predicted samples (raster n x n) for `mode` from (filtered) references.
/// `edge` = the luma boundary filters for DC and pure vertical / horizontal (cIdx 0, n < 32).
pub fn intra_predict(r: &Refs, n: usize, mode: u32, edge: bool, bit_depth: u32, out: &mut [i32]) {
    let (l, t) = (&r.left, &r.top);
    let max = (1 << bit_depth) - 1;
    let log2n = n.trailing_zeros();
    match mode {
        0 => {
            // Planar (8-35).
            for y in 0..n {
                for x in 0..n {
                    out[y * n + x] = (((n - 1 - x) as i32) * l[1 + y] + (x as i32 + 1) * t[1 + n] + ((n - 1 - y) as i32) * t[1 + x] + (y as i32 + 1) * l[1 + n] + n as i32) >> (log2n + 1);
                }
            }
        }
        1 => {
            // DC (8-36 .. 8-39).
            let sum: i32 = (0..n).map(|i| t[1 + i] + l[1 + i]).sum();
            let dc = (sum + n as i32) >> (log2n + 1);
            out[..n * n].iter_mut().for_each(|v| *v = dc);
            if edge {
                out[0] = (l[1] + 2 * dc + t[1] + 2) >> 2;
                for x in 1..n {
                    out[x] = (t[1 + x] + 3 * dc + 2) >> 2;
                }
                for y in 1..n {
                    out[y * n] = (l[1 + y] + 3 * dc + 2) >> 2;
                }
            }
        }
        _ => {
            let angle = INTRA_ANGLE[(mode - 2) as usize];
            let vertical = mode >= 18;
            let (main, side) = if vertical { (t, l) } else { (l, t) };
            // ref[k] (k = -n ..= 2n) lives at buf[k + n]; ref[0] is the corner.
            let mut buf = vec![0i32; 3 * n + 1];
            buf[n..=2 * n].copy_from_slice(&main[..=n]);
            if angle < 0 {
                let last = (n as i32 * angle) >> 5;
                if last < -1 {
                    let inv = inv_angle(mode);
                    for k in last..=-1 {
                        buf[(k + n as i32) as usize] = side[((k * inv + 128) >> 8) as usize];
                    }
                }
            } else {
                buf[2 * n + 1..=3 * n].copy_from_slice(&main[n + 1..=2 * n]);
            }
            for y in 0..n {
                for x in 0..n {
                    // Horizontal modes swap the roles of x and y (8-46, 8-47).
                    let (a, b) = if vertical { (x, y) } else { (y, x) };
                    let pos = (b as i32 + 1) * angle;
                    let (idx, fact) = (pos >> 5, pos & 31);
                    let base = (a as i32 + idx + 1 + n as i32) as usize;
                    out[y * n + x] = if fact != 0 { ((32 - fact) * buf[base] + fact * buf[base + 1] + 16) >> 5 } else { buf[base] };
                }
            }
            if edge && mode == 26 {
                for y in 0..n {
                    out[y * n] = (t[1] + ((l[1 + y] - l[0]) >> 1)).clamp(0, max);
                }
            }
            if edge && mode == 10 {
                for x in 0..n {
                    out[x] = (l[1] + ((t[1 + x] - t[0]) >> 1)).clamp(0, max);
                }
            }
        }
    }
}

/// Luma most-probable modes (8.4.2) from the left (`a`) and above (`b`) modes
/// (DC when unavailable, not intra, or above in another CTB row).
pub fn mpm_candidates(a: u32, b: u32) -> [u32; 3] {
    if a == b {
        if a < 2 {
            [0, 1, 26]
        } else {
            [a, 2 + ((a + 29) % 32), 2 + ((a - 2 + 1) % 32)]
        }
    } else {
        let c = if a != 0 && b != 0 {
            0
        } else if a != 1 && b != 1 {
            1
        } else {
            26
        };
        [a, b, c]
    }
}

/// The luma mode from mpm_idx (when prev_intra_luma_pred_flag) or rem_intra_luma_pred_mode.
pub fn luma_mode(cand: [u32; 3], mpm_idx: Option<u32>, rem: u32) -> u32 {
    if let Some(i) = mpm_idx {
        return cand[i as usize];
    }
    let mut c = cand;
    c.sort();
    let mut m = rem;
    for v in c {
        if m >= v {
            m += 1;
        }
    }
    m
}

/// Chroma mode from intra_chroma_pred_mode (0..4) and the luma mode (table 8-2, 4:2:0).
pub fn chroma_mode(code: u32, luma: u32) -> u32 {
    let m = match code {
        0 => 0,
        1 => 26,
        2 => 10,
        3 => 1,
        _ => return luma,
    };
    if m == luma {
        34
    } else {
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intra_prediction_basics() {
        let n = 8;
        // Flat references: every mode predicts the same flat value.
        let flat = Refs { left: vec![100; 2 * n + 1], top: vec![100; 2 * n + 1] };
        let mut out = vec![0; n * n];
        for mode in 0..35 {
            intra_predict(&flat, n, mode, true, 8, &mut out);
            assert!(out.iter().all(|&v| v == 100), "mode {mode}");
        }
        // Pure vertical (26) without the edge filter copies the row above.
        let mut r = Refs { left: vec![50; 2 * n + 1], top: (0..=2 * n as i32).map(|i| i * 10).collect() };
        r.left[0] = r.top[0];
        intra_predict(&r, n, 26, false, 8, &mut out);
        for y in 0..n {
            for x in 0..n {
                assert_eq!(out[y * n + x], r.top[1 + x]);
            }
        }
        // Pure horizontal (10) copies the left column.
        let r2 = Refs { left: (0..=2 * n as i32).map(|i| i * 7).collect(), top: vec![0; 2 * n + 1] };
        intra_predict(&r2, n, 10, false, 8, &mut out);
        for y in 0..n {
            assert!(out[y * n..y * n + n].iter().all(|&v| v == r2.left[1 + y]));
        }
        // Mode 2 (45 degrees down-left) reads p[-1][x + y + 1].
        intra_predict(&r2, n, 2, false, 8, &mut out);
        assert_eq!(out[0], r2.left[2]);
        assert_eq!(out[3 * n + 2], r2.left[1 + 2 + 3 + 1]);
        // Mode 34 (45 degrees up-right) reads p[x + y + 1][-1].
        intra_predict(&r, n, 34, false, 8, &mut out);
        assert_eq!(out[3 * n + 2], r.top[1 + 2 + 3 + 1]);
        // Mode 18 (diagonal down-right) reads p[x - y - 1][-1] (corner on the diagonal).
        let r3 = Refs { left: (0..=2 * n as i32).map(|i| 1000 + i).collect(), top: (0..=2 * n as i32).map(|i| if i == 0 { 1000 } else { 2000 + i }).collect() };
        intra_predict(&r3, n, 18, false, 8, &mut out);
        assert_eq!(out[0], 1000, "corner on the diagonal");
        assert_eq!(out[1], r3.top[1], "one right of the diagonal");
        assert_eq!(out[n], r3.left[1], "one below the diagonal");
        // Substitution: nothing available -> mid grey; one sample -> copied everywhere.
        let none = vec![None; 2 * n + 1];
        assert!(substitute(&none, &none, 8).left.iter().all(|&v| v == 128));
        let mut top = none.clone();
        top[5] = Some(77);
        let s = substitute(&none, &top, 8);
        assert!(s.left.iter().chain(&s.top).all(|&v| v == 77));
        // MPM and mode rules.
        assert_eq!(mpm_candidates(0, 0), [0, 1, 26]);
        assert_eq!(mpm_candidates(10, 10), [10, 9, 11]);
        assert_eq!(mpm_candidates(0, 26), [0, 26, 1]);
        assert_eq!(luma_mode([0, 1, 26], None, 0), 2);
        assert_eq!(luma_mode([0, 1, 26], None, 24), 27);
        assert_eq!(chroma_mode(1, 26), 34);
        assert_eq!(chroma_mode(4, 7), 7);
    }

    #[test]
    fn reference_filter_smooths_and_keeps_flat() {
        let n = 16;
        let mut flat = Refs { left: vec![90; 2 * n + 1], top: vec![90; 2 * n + 1] };
        filter_refs(&mut flat, n, 0, true, 8);
        assert!(flat.left.iter().chain(&flat.top).all(|&v| v == 90));
        // A spike is spread [1 2 1].
        let mut r = Refs { left: vec![0; 2 * n + 1], top: vec![0; 2 * n + 1] };
        r.top[5] = 400;
        filter_refs(&mut r, n, 0, false, 8);
        assert_eq!((r.top[4], r.top[5], r.top[6]), (100, 200, 100));
        // Near-vertical modes on 16x16 aren't filtered (distance 1 <= threshold 1).
        let mut r2 = Refs { left: vec![0; 2 * n + 1], top: vec![0; 2 * n + 1] };
        r2.top[5] = 400;
        filter_refs(&mut r2, n, 27, false, 8);
        assert_eq!(r2.top[5], 400);
    }
}
