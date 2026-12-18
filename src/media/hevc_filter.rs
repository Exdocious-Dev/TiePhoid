// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC in-loop filters, applied to a whole decoded picture: deblocking
//! (H.265 8.7.2) then sample adaptive offset (8.7.3). 4:2:0.

use super::hevc::{chroma_qp_420, Pps, Sps};
use super::hevc_ctu::PicState;

/// β′ (table 8-12) for Q = 0..51.
const BETA: [u8; 52] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 20, 22, 24, 26, 28, 30, 32, 34, 36, 38, 40, 42, 44, 46, 48, 50, 52, 54, 56, 58, 60, 62, 64,
];
/// tC′ (table 8-12) for Q = 0..53.
const TC: [u8; 54] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 9, 10, 11, 13, 14, 16, 18, 20, 22, 24,
];

/// Whether the edge between luma units p and q (4x4 indices) is filtered at all
/// (picture / slice / tile rules, deblocking off in q's slice), and its boundary strength.
fn edge_bs(st: &PicState, sps: &Sps, pps: &Pps, p: (usize, usize), q: (usize, usize), tu_edge: bool, pu_edge: bool) -> u8 {
    if !tu_edge && !pu_edge {
        return 0;
    }
    let wc = sps.pic_w_ctb() as usize;
    let lc = sps.log2_ctb - 2;
    let (cp, cq) = ((p.1 >> lc) * wc + (p.0 >> lc), (q.1 >> lc) * wc + (q.0 >> lc));
    let sq = st.slices[st.ctb_sh[cq] as usize];
    if sq.deblocking_disabled {
        return 0;
    }
    if cp != cq {
        if st.ctb_slice[cp] != st.ctb_slice[cq] && !sq.across_slices {
            return 0;
        }
        if st.ctb_tile[cp] != st.ctb_tile[cq] && !pps.loop_filter_across_tiles {
            return 0;
        }
    }
    let (ip, iq) = (p.1 * st.w4 + p.0, q.1 * st.w4 + q.0);
    if st.intra[ip] || st.intra[iq] {
        2
    } else if tu_edge && (st.cbf_l[ip] || st.cbf_l[iq]) {
        1
    } else {
        motion_bs(&st.motion_all()[ip], &st.motion_all()[iq])
    }
}

/// Boundary strength 1 when the two sides' motion differs (8.7.2.4): other
/// reference pictures, another number of MVs, or MVs 4 quarter-samples apart.
fn motion_bs(p: &super::hevc_inter::Stored, q: &super::hevc_inter::Stored) -> u8 {
    let far = |a: [i32; 2], b: [i32; 2]| (a[0] - b[0]).abs() >= 4 || (a[1] - b[1]).abs() >= 4;
    // The MVs used, with their pictures (at most two), without allocating.
    let refs = |s: &super::hevc_inter::Stored| -> ([(u32, [i32; 2]); 2], usize) {
        let mut v = [(0u32, [0i32; 2]); 2];
        let mut n = 0;
        for l in 0..2 {
            if s.m.pred[l] {
                v[n] = (s.ref_id[l], s.m.mv[l]);
                n += 1;
            }
        }
        (v, n)
    };
    let ((rp, np), (rq, nq)) = (refs(p), refs(q));
    if np != nq {
        return 1;
    }
    match np {
        1 => (rp[0].0 != rq[0].0 || far(rp[0].1, rq[0].1)) as u8,
        2 => {
            let (mut ip, mut iq) = ([rp[0].0, rp[1].0], [rq[0].0, rq[1].0]);
            ip.sort_unstable();
            iq.sort_unstable();
            if ip != iq {
                return 1;
            }
            if rp[0].0 != rp[1].0 {
                // Two different pictures: compare the MVs pointing at the same one.
                let (a, b) = if rp[0].0 == rq[0].0 { (rq[0].1, rq[1].1) } else { (rq[1].1, rq[0].1) };
                (far(rp[0].1, a) || far(rp[1].1, b)) as u8
            } else {
                // Both MVs on the same picture: either pairing close enough is fine.
                ((far(rp[0].1, rq[0].1) || far(rp[1].1, rq[1].1)) && (far(rp[0].1, rq[1].1) || far(rp[1].1, rq[0].1))) as u8
            }
        }
        _ => 0,
    }
}

/// Filters one 4-sample luma edge segment. `at(i, k)`: index of sample i
/// across the edge (i < 0: p side, -1 = p0; i >= 0: q side, 0 = q0) on line k.
fn luma_segment(pl: &mut [u16], at: &dyn Fn(i32, usize) -> usize, bs: u8, qp: i32, beta_off: i32, tc_off: i32, bd: u32, no_p: bool, no_q: bool) {
    let qb = (qp + beta_off).clamp(0, 51) as usize;
    let beta = (BETA[qb] as i32) << (bd - 8);
    let qt = (qp + 2 * (bs as i32 - 1) + tc_off).clamp(0, 53) as usize;
    let tc = (TC[qt] as i32) << (bd - 8);
    let v = |pl: &[u16], i: i32, k: usize| pl[at(i, k)] as i32;
    let (p0, p1, p2, p3) = (|pl: &[u16], k| v(pl, -1, k), |pl: &[u16], k| v(pl, -2, k), |pl: &[u16], k| v(pl, -3, k), |pl: &[u16], k| v(pl, -4, k));
    let (q0, q1, q2, q3) = (|pl: &[u16], k| v(pl, 0, k), |pl: &[u16], k| v(pl, 1, k), |pl: &[u16], k| v(pl, 2, k), |pl: &[u16], k| v(pl, 3, k));
    let dp0 = (p2(pl, 0) - 2 * p1(pl, 0) + p0(pl, 0)).abs();
    let dp3 = (p2(pl, 3) - 2 * p1(pl, 3) + p0(pl, 3)).abs();
    let dq0 = (q2(pl, 0) - 2 * q1(pl, 0) + q0(pl, 0)).abs();
    let dq3 = (q2(pl, 3) - 2 * q1(pl, 3) + q0(pl, 3)).abs();
    let (dpq0, dpq3) = (dp0 + dq0, dp3 + dq3);
    let (dp, dq) = (dp0 + dp3, dq0 + dq3);
    let d = dpq0 + dpq3;
    if d >= beta {
        return;
    }
    let strong_line = |pl: &[u16], k: usize, dpq: i32| -> bool {
        2 * dpq < (beta >> 2) && (p3(pl, k) - p0(pl, k)).abs() + (q0(pl, k) - q3(pl, k)).abs() < (beta >> 3) && (p0(pl, k) - q0(pl, k)).abs() < ((5 * tc + 1) >> 1)
    };
    let strong = strong_line(pl, 0, dpq0) && strong_line(pl, 3, dpq3);
    let dep = dp < ((beta + (beta >> 1)) >> 3);
    let deq = dq < ((beta + (beta >> 1)) >> 3);
    let max = (1i32 << bd) - 1;
    for k in 0..4 {
        let (sp0, sp1, sp2, sp3) = (p0(pl, k), p1(pl, k), p2(pl, k), p3(pl, k));
        let (sq0, sq1, sq2, sq3) = (q0(pl, k), q1(pl, k), q2(pl, k), q3(pl, k));
        if strong {
            let c2 = 2 * tc;
            if !no_p {
                pl[at(-1, k)] = ((sp2 + 2 * sp1 + 2 * sp0 + 2 * sq0 + sq1 + 4) >> 3).clamp(sp0 - c2, sp0 + c2) as u16;
                pl[at(-2, k)] = ((sp2 + sp1 + sp0 + sq0 + 2) >> 2).clamp(sp1 - c2, sp1 + c2) as u16;
                pl[at(-3, k)] = ((2 * sp3 + 3 * sp2 + sp1 + sp0 + sq0 + 4) >> 3).clamp(sp2 - c2, sp2 + c2) as u16;
            }
            if !no_q {
                pl[at(0, k)] = ((sp1 + 2 * sp0 + 2 * sq0 + 2 * sq1 + sq2 + 4) >> 3).clamp(sq0 - c2, sq0 + c2) as u16;
                pl[at(1, k)] = ((sp0 + sq0 + sq1 + sq2 + 2) >> 2).clamp(sq1 - c2, sq1 + c2) as u16;
                pl[at(2, k)] = ((sp0 + sq0 + sq1 + 3 * sq2 + 2 * sq3 + 4) >> 3).clamp(sq2 - c2, sq2 + c2) as u16;
            }
        } else {
            let mut delta = (9 * (sq0 - sp0) - 3 * (sq1 - sp1) + 8) >> 4;
            if delta.abs() >= tc * 10 {
                continue;
            }
            delta = delta.clamp(-tc, tc);
            if !no_p {
                pl[at(-1, k)] = (sp0 + delta).clamp(0, max) as u16;
            }
            if !no_q {
                pl[at(0, k)] = (sq0 - delta).clamp(0, max) as u16;
            }
            if dep && !no_p {
                let dp = ((((sp2 + sp0 + 1) >> 1) - sp1 + delta) >> 1).clamp(-(tc >> 1), tc >> 1);
                pl[at(-2, k)] = (sp1 + dp).clamp(0, max) as u16;
            }
            if deq && !no_q {
                let dq = ((((sq2 + sq0 + 1) >> 1) - sq1 - delta) >> 1).clamp(-(tc >> 1), tc >> 1);
                pl[at(1, k)] = (sq1 + dq).clamp(0, max) as u16;
            }
        }
    }
}

/// Runs `f(first_row, rows)` over bands of `plane` (row starts in `bounds`,
/// ending with the plane height) on several threads; bands never overlap.
fn par_bands(plane: &mut [u16], w: usize, bounds: &[usize], parallel: bool, f: &(dyn Fn(usize, &mut [u16]) + Sync)) {
    let mut bands: Vec<(usize, &mut [u16])> = Vec::with_capacity(bounds.len());
    let mut rest = plane;
    let mut row = 0;
    for &b in bounds.iter().skip(1) {
        let (a, r) = rest.split_at_mut((b - row) * w);
        bands.push((row, a));
        rest = r;
        row = b;
    }
    let threads = if parallel { super::pool::threads().min(bands.len().max(1)) } else { 1 };
    if threads <= 1 {
        for (r0, b) in bands {
            f(r0, b);
        }
        return;
    }
    // Groups of neighbouring bands, one job each (the bands never overlap).
    let per = bands.len().div_ceil(threads);
    let mut groups: Vec<std::sync::Mutex<Vec<(usize, &mut [u16])>>> = Vec::new();
    let mut it = bands.into_iter().peekable();
    while it.peek().is_some() {
        groups.push(std::sync::Mutex::new(it.by_ref().take(per).collect()));
    }
    super::pool::run(groups.len(), &|i| {
        if let Ok(mut g) = groups[i].lock() {
            for (r0, b) in g.iter_mut() {
                f(*r0, b);
            }
        }
    });
}

/// Row starts every `step` rows from `first` (plus 0 and the end).
fn bounds_every(h: usize, first: usize, step: usize) -> Vec<usize> {
    let mut v = vec![0];
    let mut r = first;
    while r < h {
        if r > 0 {
            v.push(r);
        }
        r += step;
    }
    v.push(h);
    v.dedup();
    v
}

/// Deblocks the whole picture: vertical edges first, then horizontal ones
/// (each stage in parallel bands of rows that don't touch each other).
pub fn deblock(stm: &mut PicState, sps: &Sps, pps: &Pps) {
    let mut planes = std::mem::take(&mut stm.pic.planes);
    let st: &PicState = stm;
    let (w, h) = (st.pic.w, st.pic.h);
    let (cw, ch) = (st.pic.cw, st.pic.ch);
    let (bd, bdc) = (sps.bit_depth, sps.bit_depth_c);
    let w4 = st.w4;
    let lc = sps.log2_ctb - 2;
    let wc = sps.pic_w_ctb() as usize;
    let slice_of = |x4: usize, y4: usize| st.slices[st.ctb_sh[(y4 >> lc) * wc + (x4 >> lc)] as usize];
    let t_bs = std::time::Instant::now();
    // Boundary strengths of every 4-sample segment on the 8x8 grid (they don't depend on samples).
    let mut bs = [vec![0u8; st.w4 * st.h4], vec![0u8; st.w4 * st.h4]];
    {
        // Rows of 4x4 units in chunks, on the workers (each chunk is its own slice).
        let per = 16usize;
        let mut chunks: Vec<std::sync::Mutex<(usize, usize, &mut [u8])>> = Vec::new();
        for (dir, b) in bs.iter_mut().enumerate() {
            for (k, ch) in b.chunks_mut(w4 * per).enumerate() {
                chunks.push(std::sync::Mutex::new((dir, k * per, ch)));
            }
        }
        super::pool::run(chunks.len(), &|i| {
            let Ok(mut g) = chunks[i].lock() else { return };
            let (dir, y0, ref mut b) = *g;
            let vertical = dir == 0;
            for y4 in y0..(y0 + per).min(st.h4) {
                for x4 in 0..st.w4 {
                    let on_grid = if vertical { x4 % 2 == 0 && x4 > 0 } else { y4 % 2 == 0 && y4 > 0 };
                    if !on_grid {
                        continue;
                    }
                    let p = if vertical { (x4 - 1, y4) } else { (x4, y4 - 1) };
                    let (tu, pu) = if vertical { (st.edge_v[y4 * w4 + x4], st.pu_edge_v[y4 * w4 + x4]) } else { (st.edge_h[y4 * w4 + x4], st.pu_edge_h[y4 * w4 + x4]) };
                    b[(y4 - y0) * w4 + x4] = edge_bs(st, sps, pps, p, (x4, y4), tu, pu);
                }
            }
        });
    }
    if super::hevc_ctu::profiling() { FPROF[0].fetch_add(t_bs.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed); }
    let t_f = std::time::Instant::now();
    for dir in 0..2 {
        let vertical = dir == 0;
        let bs = &bs[dir];
        // Luma: vertical edges in 32-row bands; horizontal edges in bands
        // [8k - 4, 8k + 4) around each edge row.
        let luma = |r0: usize, band: &mut [u16]| {
            let rows = band.len() / w;
            let (y4a, y4b) = (r0 / 4, (r0 + rows) / 4);
            for y4 in y4a..y4b.min(st.h4) {
                if !vertical && (y4 * 4 < r0 + 4 || y4 % 2 == 1 || y4 == 0) {
                    continue;
                }
                for x4 in 0..st.w4 {
                    let b = bs[y4 * w4 + x4];
                    if b == 0 {
                        continue;
                    }
                    let (pu, qu) = if vertical { (y4 * w4 + x4 - 1, y4 * w4 + x4) } else { ((y4 - 1) * w4 + x4, y4 * w4 + x4) };
                    let qp = (st.qp_y[pu] as i32 + st.qp_y[qu] as i32 + 1) >> 1;
                    let sf = slice_of(x4, y4);
                    let (x, y) = (x4 * 4, y4 * 4 - r0);
                    let at = |i: i32, k: usize| -> usize {
                        if vertical {
                            (y + k) * w + (x as i32 + i) as usize
                        } else {
                            ((y as i32 + i) as usize) * w + x + k
                        }
                    };
                    luma_segment(band, &at, b, qp, sf.beta_offset, sf.tc_offset, bd, st.no_filter[pu], st.no_filter[qu]);
                }
            }
        };
        let lb = if vertical { bounds_every(h, 32, 32) } else { bounds_every(h, 4, 8) };
        par_bands(&mut planes[0], w, &lb, true, &luma);
        // Chroma: strength-2 edges on the 8x8 chroma-sample grid (16 luma for 4:2:0).
        let fmt = st.pic.fmt;
        let (sx, sy) = st.pic.shift(1);
        for c in 1..st.pic.comps() {
            let off = if c == 1 { pps.cb_qp_offset } else { pps.cr_qp_offset };
            let chroma = |r0: usize, band: &mut [u16]| {
                let rows = band.len() / cw;
                let max = (1i32 << bdc) - 1;
                // (edge position, line) pairs inside this band.
                let mut one = |pos: usize, line: usize| {
                    // The strength of each 4-line segment is the one at its first line.
                    let seg = (line >> 2) << 2;
                    let (lx, ly) = if vertical { (pos << sx, seg << sy) } else { (seg << sx, pos << sy) };
                    if lx >= w || ly >= h {
                        return;
                    }
                    let (x4, y4) = (lx >> 2, ly >> 2);
                    if bs[y4 * w4 + x4] != 2 {
                        return;
                    }
                    // This line's p and q blocks (luma 4x4 units).
                    let (lu_x, lu_y) = if vertical { (x4, (line << sy) >> 2) } else { ((line << sx) >> 2, y4) };
                    let (ql, pl_) = if vertical { (lu_y * w4 + lu_x, lu_y * w4 + lu_x - 1) } else { (lu_y * w4 + lu_x, (lu_y - 1) * w4 + lu_x) };
                    let qpi = ((st.qp_y[ql] as i32 + st.qp_y[pl_] as i32 + 1) >> 1) + off;
                    let sf = slice_of(lu_x, lu_y);
                    let qpc = if fmt == 1 { chroma_qp_420(qpi) } else { qpi.clamp(0, 51) };
                    let qt = (qpc + 2 + sf.tc_offset).clamp(0, 53) as usize;
                    let tc = (TC[qt] as i32) << (bdc - 8);
                    let idx = |i: i32| -> usize {
                        if vertical {
                            (line - r0) * cw + (pos as i32 + i) as usize
                        } else {
                            ((pos as i32 + i) as usize - r0) * cw + line
                        }
                    };
                    let (p0, p1, q0, q1) = (band[idx(-1)] as i32, band[idx(-2)] as i32, band[idx(0)] as i32, band[idx(1)] as i32);
                    let delta = ((((q0 - p0) << 2) + p1 - q1 + 4) >> 3).clamp(-tc, tc);
                    if !st.no_filter[pl_] {
                        band[idx(-1)] = (p0 + delta).clamp(0, max) as u16;
                    }
                    if !st.no_filter[ql] {
                        band[idx(0)] = (q0 - delta).clamp(0, max) as u16;
                    }
                };
                if vertical {
                    for line in r0..r0 + rows {
                        let mut pos = 8;
                        while pos < cw {
                            one(pos, line);
                            pos += 8;
                        }
                    }
                } else {
                    // The edge row of this band (at r0 + 4), across every column.
                    let pos = r0 + 4;
                    if r0 > 0 && pos.is_multiple_of(8) && pos < ch {
                        for line in 0..cw {
                            one(pos, line);
                        }
                    }
                }
            };
            let cb = if vertical { bounds_every(ch, 16, 16) } else { bounds_every(ch, 4, 8) };
            par_bands(&mut planes[c], cw, &cb, true, &chroma);
        }
    }
    if super::hevc_ctu::profiling() { FPROF[1].fetch_add(t_f.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed); }
    stm.pic.planes = planes;
}

/// Profiling: boundary strengths, deblocking filters, SAO (ns).
pub static FPROF: [std::sync::atomic::AtomicU64; 3] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

thread_local! {
    /// SAO's copy of the deblocked plane, reused from picture to picture.
    static SAO_SRC: std::cell::RefCell<Vec<u16>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Edge offsets along one row inside a CTB (both neighbours in it, no
/// lossless samples): `out` is the row from sample `base` of `src` on;
/// neighbours at `oa` / `ob` samples away. AVX2 when samples fit in i16.
fn eo_row(src: &[u16], base: usize, oa: isize, ob: isize, eo: [i32; 5], max: i32, out: &mut [u16]) {
    #[cfg(target_arch = "x86_64")]
    if max <= 0x7FFF && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is present; samples and max fit signed 16-bit compares.
        return unsafe { eo_row_avx2(src, base, oa, ob, eo, max, out) };
    }
    eo_row_body(src, base, oa, ob, eo, max, out)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn eo_row_avx2(src: &[u16], base: usize, oa: isize, ob: isize, eo: [i32; 5], max: i32, out: &mut [u16]) {
    use std::arch::x86_64::*;
    let n = out.len();
    let (ia, ib) = ((base as isize + oa) as usize, (base as isize + ob) as usize);
    let max_v = _mm256_set1_epi16(max as i16);
    let zero = _mm256_setzero_si256();
    let eo_m2 = _mm256_set1_epi16(eo[0] as i16);
    let eo_m1 = _mm256_set1_epi16(eo[1] as i16);
    let eo_p1 = _mm256_set1_epi16(eo[3] as i16);
    let eo_p2 = _mm256_set1_epi16(eo[4] as i16);
    let c_m2 = _mm256_set1_epi16(-2);
    let c_m1 = _mm256_set1_epi16(-1);
    let c_p1 = _mm256_set1_epi16(1);
    let c_p2 = _mm256_set1_epi16(2);
    let mut i = 0;
    while i + 16 <= n {
        let v = _mm256_loadu_si256(src.as_ptr().add(base + i) as *const __m256i);
        let x = _mm256_loadu_si256(src.as_ptr().add(ia + i) as *const __m256i);
        let y = _mm256_loadu_si256(src.as_ptr().add(ib + i) as *const __m256i);
        // cmpgt → 0xFFFF / 0; logical >> 15 → 1 / 0.
        let px = _mm256_srli_epi16::<15>(_mm256_cmpgt_epi16(v, x));
        let nx = _mm256_srli_epi16::<15>(_mm256_cmpgt_epi16(x, v));
        let py = _mm256_srli_epi16::<15>(_mm256_cmpgt_epi16(v, y));
        let ny = _mm256_srli_epi16::<15>(_mm256_cmpgt_epi16(y, v));
        let e = _mm256_sub_epi16(_mm256_add_epi16(px, py), _mm256_add_epi16(nx, ny));
        let o = _mm256_or_si256(
            _mm256_or_si256(_mm256_and_si256(_mm256_cmpeq_epi16(e, c_m2), eo_m2), _mm256_and_si256(_mm256_cmpeq_epi16(e, c_m1), eo_m1)),
            _mm256_or_si256(_mm256_and_si256(_mm256_cmpeq_epi16(e, c_p1), eo_p1), _mm256_and_si256(_mm256_cmpeq_epi16(e, c_p2), eo_p2)),
        );
        // Saturating add so a negative offset on 0 does not wrap before the clamp.
        let sum = _mm256_adds_epi16(v, o);
        let clipped = _mm256_min_epi16(_mm256_max_epi16(sum, zero), max_v);
        _mm256_storeu_si256(out.as_mut_ptr().add(i) as *mut __m256i, clipped);
        i += 16;
    }
    if i < n {
        eo_row_body(src, base + i, oa, ob, eo, max, &mut out[i..]);
    }
}

#[inline(always)]
fn eo_row_body(src: &[u16], base: usize, oa: isize, ob: isize, eo: [i32; 5], max: i32, out: &mut [u16]) {
    let n = out.len();
    let (ia, ib) = ((base as isize + oa) as usize, (base as isize + ob) as usize);
    let (s, a, b) = (&src[base..base + n], &src[ia..ia + n], &src[ib..ib + n]);
    for i in 0..n {
        let (v, x, y) = (s[i] as i32, a[i] as i32, b[i] as i32);
        // edgeIdx - 2: -2 (a valley) .. 2 (a peak).
        let e = (v > x) as i32 - (v < x) as i32 + (v > y) as i32 - (v < y) as i32;
        let o = if e == -2 {
            eo[0]
        } else if e == -1 {
            eo[1]
        } else if e == 1 {
            eo[3]
        } else if e == 2 {
            eo[4]
        } else {
            0
        };
        out[i] = (v + o).clamp(0, max) as u16;
    }
}

/// Band-offset one row (no lossless skips): table[(v >> shift) & 31] added then clamped.
fn band_row(src: &[u16], table: &[i32; 32], shift: u32, max: i32, out: &mut [u16]) {
    #[cfg(target_arch = "x86_64")]
    if max <= 0x7FFF && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 present; samples and max fit signed 16-bit; table indices 0..31.
        return unsafe { band_row_avx2(src, table, shift, max, out) };
    }
    band_row_body(src, table, shift, max, out)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn band_row_avx2(src: &[u16], table: &[i32; 32], shift: u32, max: i32, out: &mut [u16]) {
    use std::arch::x86_64::*;
    let n = out.len();
    let zero = _mm256_setzero_si256();
    let max32 = _mm256_set1_epi32(max);
    let mask31 = _mm256_set1_epi32(31);
    let sh = _mm_cvtsi32_si128(shift as i32);
    let mut i = 0;
    while i + 8 <= n {
        let v16 = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
        let v = _mm256_cvtepu16_epi32(v16);
        let idx = _mm256_and_si256(_mm256_srl_epi32(v, sh), mask31);
        let off = _mm256_i32gather_epi32::<4>(table.as_ptr(), idx);
        let sum = _mm256_add_epi32(v, off);
        let clipped = _mm256_min_epi32(_mm256_max_epi32(sum, zero), max32);
        // packus per 128-bit lane then gather the eight u16s contiguously.
        let packed = _mm256_packus_epi32(clipped, zero);
        let packed = _mm256_permute4x64_epi64::<0b11011000>(packed);
        _mm_storeu_si128(out.as_mut_ptr().add(i) as *mut __m128i, _mm256_castsi256_si128(packed));
        i += 8;
    }
    if i < n {
        band_row_body(&src[i..], table, shift, max, &mut out[i..]);
    }
}

#[inline(always)]
fn band_row_body(src: &[u16], table: &[i32; 32], shift: u32, max: i32, out: &mut [u16]) {
    for (d, &v) in out.iter_mut().zip(src.iter()) {
        let v = v as i32;
        *d = (v + table[(v >> shift) as usize & 31]).clamp(0, max) as u16;
    }
}

/// Sample adaptive offset over the whole (deblocked) picture, CTB rows in parallel.
pub fn sao(st: &mut PicState, sps: &Sps, pps: &Pps) {
    let t_s = std::time::Instant::now();
    let wc = sps.pic_w_ctb() as usize;
    let mut planes = std::mem::take(&mut st.pic.planes);
    let st_ref: &PicState = st;
    for (c, plane) in planes.iter_mut().enumerate() {
        if st_ref.sao.iter().all(|s| s.kind[c] == 0) {
            continue;
        }
        let (pw, ph) = if c == 0 { (st_ref.pic.w, st_ref.pic.h) } else { (st_ref.pic.cw, st_ref.pic.ch) };
        let (sx, sy) = st_ref.pic.shift(c);
        let (ctbw, ctb) = ((1usize << sps.log2_ctb) >> sx, (1usize << sps.log2_ctb) >> sy);
        let bd = if c == 0 { sps.bit_depth } else { sps.bit_depth_c };
        let max = (1i32 << bd) - 1;
        // The deblocked picture (neighbours come from here): copied into a buffer kept
        // between pictures, in parallel pieces.
        let mut src = SAO_SRC.with(|b| std::mem::take(&mut *b.borrow_mut()));
        src.resize(plane.len(), 0);
        {
            let n = plane.len();
            let pieces = super::pool::threads().max(1) * 2;
            let step = n.div_ceil(pieces).max(1);
            let chunks: Vec<std::sync::Mutex<(&mut [u16], &[u16])>> = src.chunks_mut(step).zip(plane.chunks(step)).map(std::sync::Mutex::new).collect();
            super::pool::run(chunks.len(), &|i| {
                if let Ok(mut g) = chunks[i].lock() {
                    let (d, s) = &mut *g;
                    d.copy_from_slice(s);
                }
            });
        }
        let src = src;
        let st = st_ref;
        let rows = |r0: usize, band: &mut [u16]| {
            let cy = r0 / ctb;
            for cx in 0..wc {
                let rs = cy * wc + cx;
                let p = st.sao[rs];
                let kind = p.kind[c];
                if kind == 0 {
                    continue;
                }
                let (x0, y0) = (cx * ctbw, cy * ctb);
                let (x1, y1) = ((x0 + ctbw).min(pw), (y0 + ctb).min(ph));
                let offs = p.offsets[c];
                let this_slice = st.ctb_slice[rs];
                let this_flag = st.slices[st.ctb_sh[rs] as usize].across_slices;
                // Any lossless (bypass / PCM) samples in this CTB? Then check each one.
                let (lx0, ly0) = (x0 << sx, y0 << sy);
                let (lx1, ly1) = ((x1 << sx).min(st.pic.w), (y1 << sy).min(st.pic.h));
                let mut lossless = false;
                'scan: for yy in (ly0..ly1).step_by(4) {
                    for xx in (lx0..lx1).step_by(4) {
                        if st.no_filter[st.at4(xx, yy)] {
                            lossless = true;
                            break 'scan;
                        }
                    }
                }
                let skip = |x: usize, y: usize| lossless && st.no_filter[st.at4(x << sx, y << sy)];
                if kind == 1 {
                    let shift = bd - 5;
                    let pos = p.band_or_class[c];
                    // Offset per band (32 bands; the four coded ones get theirs).
                    let mut table = [0i32; 32];
                    for (k, o) in offs.iter().enumerate() {
                        table[((pos as usize) + k) & 31] = *o;
                    }
                    for y in y0..y1 {
                        let row = &src[y * pw..y * pw + pw];
                        let dst = &mut band[(y - r0) * pw..(y - r0) * pw + pw];
                        if !lossless {
                            // (An offset of 0 leaves the sample as it is.)
                            band_row(&row[x0..x1], &table, shift, max, &mut dst[x0..x1]);
                            continue;
                        }
                        for x in x0..x1 {
                            if skip(x, y) {
                                continue;
                            }
                            let v = row[x] as i32;
                            let o = table[(v >> shift) as usize & 31];
                            if o != 0 {
                                dst[x] = (v + o).clamp(0, max) as u16;
                            }
                        }
                    }
                    continue;
                }
                let (dx, dy): ([i32; 2], [i32; 2]) = match p.band_or_class[c] {
                    0 => ([-1, 1], [0, 0]),
                    1 => ([0, 0], [-1, 1]),
                    2 => ([-1, 1], [-1, 1]),
                    _ => ([1, -1], [-1, 1]),
                };
                // Offsets by edgeIdx 2 + sum (0, 1, -, 3, 4).
                let eo = [offs[0], offs[1], 0, offs[2], offs[3]];
                // Whether the neighbour at (nx, ny) can be used (picture, slice and tile rules).
                let usable = |x: usize, y: usize, nx: i32, ny: i32| -> bool {
                    if nx < 0 || ny < 0 || nx as usize >= pw || ny as usize >= ph {
                        return false;
                    }
                    let (nx, ny) = (nx as usize, ny as usize);
                    let nrs = ((ny << sy) >> sps.log2_ctb) * wc + ((nx << sx) >> sps.log2_ctb);
                    if nrs == rs {
                        return true;
                    }
                    if st.ctb_slice[nrs] != this_slice {
                        // Across a slice boundary: the later slice's flag decides.
                        let n_first = st.zs[st.at4(nx << sx, ny << sy)] < st.zs[st.at4(x << sx, y << sy)];
                        let flag = if n_first { this_flag } else { st.slices[st.ctb_sh[nrs] as usize].across_slices };
                        if !flag {
                            return false;
                        }
                    }
                    !(st.ctb_tile[nrs] != st.ctb_tile[rs] && !pps.loop_filter_across_tiles)
                };
                // Neighbour offsets (in samples) of the two compared ones.
                let oa = dy[0] as isize * pw as isize + dx[0] as isize;
                let ob = dy[1] as isize * pw as isize + dx[1] as isize;
                for y in y0..y1 {
                    let border_row = y == y0 || y + 1 == y1;
                    // Samples between the CTB's first and last columns, with no
                    // lossless samples: a tight loop. Their neighbours are in this
                    // CTB, or (top / bottom rows) all in the same one above or
                    // below, so one check covers the row. The first and last
                    // samples go the careful way below.
                    let inner_done = !lossless && x1 > x0 + 2;
                    if inner_done && (!border_row || (0..2).all(|k| usable(x0 + 1, y, (x0 + 1) as i32 + dx[k], y as i32 + dy[k]))) {
                        let o0 = (y - r0) * pw;
                        eo_row(&src, y * pw + x0 + 1, oa, ob, eo, max, &mut band[o0 + x0 + 1..o0 + x1 - 1]);
                    }
                    for x in x0..x1 {
                        if inner_done && x > x0 && x + 1 < x1 {
                            continue;
                        }
                        if skip(x, y) {
                            continue;
                        }
                        // Only samples on the CTB's border can have neighbours outside it.
                        if border_row || x == x0 || x + 1 == x1 {
                            let ok = (0..2).all(|k| usable(x, y, x as i32 + dx[k], y as i32 + dy[k]));
                            if !ok {
                                continue;
                            }
                        }
                        let v = src[y * pw + x] as i32;
                        let a = src[(y as i32 + dy[0]) as usize * pw + (x as i32 + dx[0]) as usize] as i32;
                        let b = src[(y as i32 + dy[1]) as usize * pw + (x as i32 + dx[1]) as usize] as i32;
                        let e = (2 + (v - a).signum() + (v - b).signum()) as usize;
                        if e != 2 && eo[e] != 0 {
                            band[(y - r0) * pw + x] = (v + eo[e]).clamp(0, max) as u16;
                        }
                    }
                }
            }
        };
        par_bands(plane, pw, &bounds_every(ph, ctb, ctb), true, &rows);
        SAO_SRC.with(|b| *b.borrow_mut() = src);
    }
    st.pic.planes = planes;
    if super::hevc_ctu::profiling() { FPROF[2].fetch_add(t_s.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed); }
}

#[cfg(test)]
mod eo_row_tests {
    use super::{eo_row, eo_row_body};

    #[test]
    fn avx2_edge_offsets_match_scalar() {
        // Three rows of 64: neighbours above / below the middle row.
        let mut src = vec![40u16; 64 * 3];
        for i in 0..64 {
            src[64 + i] = (20 + (i % 17) * 7) as u16;
            src[i] = src[64 + i].saturating_sub(5);
            src[128 + i] = (src[64 + i] + 9).min(255);
        }
        let eo = [-4, -1, 0, 2, 6];
        let mut got = vec![0u16; 48];
        let mut want = vec![0u16; 48];
        // Horizontal neighbours (oa=-1, ob=1) along the middle row.
        eo_row_body(&src, 64 + 4, -1, 1, eo, 255, &mut want);
        eo_row(&src, 64 + 4, -1, 1, eo, 255, &mut got);
        assert_eq!(got, want);
        // Vertical neighbours; length not a multiple of 16.
        let mut got = vec![0u16; 20];
        let mut want = vec![0u16; 20];
        eo_row_body(&src, 64 + 8, -64, 64, eo, 255, &mut want);
        eo_row(&src, 64 + 8, -64, 64, eo, 255, &mut got);
        assert_eq!(got, want);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod band_row_tests {
    use super::{band_row, band_row_body};

    #[test]
    fn band_row_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut src = vec![0u16; 40];
        for (i, v) in src.iter_mut().enumerate() {
            *v = ((i * 17 + 3) % 256) as u16;
        }
        let mut table = [0i32; 32];
        for k in 0..4 {
            table[k] = [2, -1, 3, -2][k];
        }
        let shift = 3u32;
        let max = 255i32;
        let mut want = vec![0u16; src.len()];
        let mut got = vec![0u16; src.len()];
        band_row_body(&src, &table, shift, max, &mut want);
        band_row(&src, &table, shift, max, &mut got);
        assert_eq!(want, got);
        // Odd length leftover tail after 8-wide AVX2 chunks.
        let n = 19;
        band_row_body(&src[..n], &table, shift, max, &mut want[..n]);
        band_row(&src[..n], &table, shift, max, &mut got[..n]);
        assert_eq!(&want[..n], &got[..n]);
    }
}

