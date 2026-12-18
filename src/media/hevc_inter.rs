// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC inter prediction (H.265 8.5.3): merge and AMVP motion vector
//! prediction (spatial, temporal, combined bi-predictive, zero candidates),
//! MV scaling, and motion compensation (8-tap luma / 4-tap chroma
//! interpolation, default and explicit weighted prediction).


use super::hevc_ctu::Picture;
use std::sync::Arc;

/// Motion of one prediction block. `ref_idx` -1 = list unused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Motion {
    pub pred: [bool; 2],
    pub mv: [[i32; 2]; 2],
    pub ref_idx: [i32; 2],
}

impl Motion {
    pub const NONE: Motion = Motion { pred: [false; 2], mv: [[0; 2]; 2], ref_idx: [-1; 2] };
}

/// Motion as stored in a picture (per 4x4): with what each reference index
/// pointed at, so later pictures (temporal candidates) and deblocking can use it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stored {
    pub m: Motion,
    pub inter: bool,
    pub ref_poc: [i32; 2],
    pub ref_id: [u32; 2],
    pub ref_lt: [bool; 2],
}

/// A picture in a reference list.
/// A picture's samples, set once it has been finished (reconstructed and
/// filtered, possibly on another thread after its parsing).
#[derive(Default)]
pub struct PicSlot(std::sync::OnceLock<Arc<Picture>>);

impl PicSlot {
    pub fn ready(pic: Arc<Picture>) -> PicSlot {
        let s = PicSlot::default();
        let _ = s.0.set(pic); // set once; a second set keeps the first picture
        s
    }
    pub fn set(&self, pic: Arc<Picture>) {
        let _ = self.0.set(pic); // set once; a second set keeps the first picture
    }
    pub fn try_get(&self) -> Option<&Arc<Picture>> {
        self.0.get()
    }
    /// The samples (waits if the picture is still being finished; pictures
    /// are finished in decoding order, so a reference is normally done).
    pub fn get(&self) -> &Picture {
        let mut spins = 0u32;
        loop {
            if let Some(p) = self.0.get() {
                return p;
            }
            spins += 1;
            if spins < 64 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
        }
    }
    pub fn into_inner(self) -> Option<Arc<Picture>> {
        self.0.into_inner()
    }
}

#[derive(Clone)]
pub struct RefPic {
    pub pic: Arc<PicSlot>,
    pub poc: i32,
    /// Unique per decoded picture (identity for "same picture" tests).
    pub id: u32,
    pub long_term: bool,
    /// Its motion (per 4x4) for temporal candidates.
    pub motion: Arc<Vec<Stored>>,
    pub w4: usize,
}

/// What the motion vector derivations need from the slice and picture.
pub struct MvEnv<'a> {
    pub poc: i32,
    pub lists: [&'a [RefPic]; 2],
    pub is_b: bool,
    pub max_merge: u32,
    pub num_ref: [u32; 2],
    pub log2_ctb: u32,
    pub pic_w: usize,
    pub pic_h: usize,
    /// Temporal candidates: (collocated picture, collocated_from_l0).
    pub col: Option<(&'a RefPic, bool)>,
}

fn clip_mv(v: i64) -> i32 {
    v.clamp(-32768, 32767) as i32
}

/// MV scaling by POC distances (8-182 .. 8-186).
pub fn scale_mv(mv: [i32; 2], td: i32, tb: i32) -> [i32; 2] {
    let td = td.clamp(-128, 127);
    let tb = tb.clamp(-128, 127);
    if td == 0 {
        return mv;
    }
    let tx = (16384 + (td.abs() >> 1)) / td;
    let dsf = ((tb * tx + 32) >> 6).clamp(-4096, 4095) as i64;
    let s = |v: i32| {
        let p = dsf * v as i64;
        clip_mv(p.signum() * ((p.abs() + 127) >> 8))
    };
    [s(mv[0]), s(mv[1])]
}

impl MvEnv<'_> {
    fn ref_poc(&self, l: usize, idx: i32) -> i32 {
        self.lists[l].get(idx.max(0) as usize).map_or(self.poc, |r| r.poc)
    }
    fn ref_id(&self, l: usize, idx: i32) -> u32 {
        self.lists[l].get(idx.max(0) as usize).map_or(u32::MAX, |r| r.id)
    }
    fn ref_lt(&self, l: usize, idx: i32) -> bool {
        self.lists[l].get(idx.max(0) as usize).is_some_and(|r| r.long_term)
    }

    /// Temporal motion vector for list `x` with reference index `ref_idx` (8.5.3.2.8).
    pub fn temporal(&self, x_pb: usize, y_pb: usize, w: usize, h: usize, x: usize, ref_idx: i32) -> Option<[i32; 2]> {
        let (col, from_l0) = self.col?;
        let fetch = |xc: usize, yc: usize| -> Option<[i32; 2]> {
            let (xc, yc) = ((xc >> 4) << 4, (yc >> 4) << 4);
            let s = col.motion.get((yc >> 2) * col.w4 + (xc >> 2))?;
            if !s.inter {
                return None;
            }
            // Which of the collocated block's lists to use.
            let lc = if !s.m.pred[0] {
                1
            } else if !s.m.pred[1] {
                0
            } else {
                // Both: NoBackwardPredFlag -> list X, else list N = collocated_from_l0.
                let no_backward = self.lists.iter().all(|l| l.iter().all(|r| r.poc <= self.poc));
                if no_backward {
                    x
                } else {
                    from_l0 as usize
                }
            };
            let cur_lt = self.ref_lt(x, ref_idx);
            if cur_lt != s.ref_lt[lc] {
                return None;
            }
            let mv = s.m.mv[lc];
            let col_diff = col.poc - s.ref_poc[lc];
            let cur_diff = self.poc - self.ref_poc(x, ref_idx);
            if cur_lt || col_diff == cur_diff {
                Some(mv)
            } else {
                Some(scale_mv(mv, col_diff, cur_diff))
            }
        };
        // Bottom right (same CTB row, inside the picture), else the centre.
        let (xb, yb) = (x_pb + w, y_pb + h);
        if (y_pb >> self.log2_ctb) == (yb >> self.log2_ctb) && yb < self.pic_h && xb < self.pic_w {
            if let Some(v) = fetch(xb, yb) {
                return Some(v);
            }
        }
        fetch(x_pb + w / 2, y_pb + h / 2)
    }
}

/// The merge candidate list (8.5.3.2.2 - 8.5.3.2.5) and the chosen one.
/// `nb(x, y)`: motion of the prediction block covering luma (x, y) if it is
/// available for this PB (6.4.2: z-scan, not intra, merge-level and same-CU rules
/// applied by the caller), else None.
pub fn merge(env: &MvEnv, nb: &dyn Fn(isize, isize) -> Option<Motion>, x_pb: usize, y_pb: usize, w: usize, h: usize, part_idx: usize, vertical_split: bool, horizontal_split: bool, merge_idx: u32, orig_wh: (usize, usize)) -> Motion {
    let (xp, yp, w_, h_) = (x_pb as isize, y_pb as isize, w as isize, h as isize);
    let mut list: Vec<Motion> = Vec::with_capacity(5);
    // A1: not for the second PB of a vertical split.
    let a1 = if part_idx == 1 && vertical_split { None } else { nb(xp - 1, yp + h_ - 1) };
    let b1 = if part_idx == 1 && horizontal_split { None } else { nb(xp + w_ - 1, yp - 1) };
    let b0 = nb(xp + w_, yp - 1);
    let a0 = nb(xp - 1, yp + h_);
    let b2 = nb(xp - 1, yp - 1);
    // Pruning compares with the neighbours' own motion (pruned or not): the
    // lists they use, their vectors and reference indices (a list a block
    // doesn't use may still hold an old vector, e.g. an 8x4 block's).
    let same = |m: &Motion, o: Option<Motion>| -> bool {
        o.is_some_and(|o| o.pred == m.pred && (0..2).all(|l| !m.pred[l] || (o.mv[l] == m.mv[l] && o.ref_idx[l] == m.ref_idx[l])))
    };
    if let Some(m) = a1 {
        list.push(m);
    }
    if let Some(m) = b1.filter(|m| !same(m, a1)) {
        list.push(m);
    }
    if let Some(m) = b0.filter(|m| !same(m, b1)) {
        list.push(m);
    }
    if let Some(m) = a0.filter(|m| !same(m, a1)) {
        list.push(m);
    }
    if list.len() < 4 {
        if let Some(m) = b2.filter(|m| !same(m, a1) && !same(m, b1)) {
            list.push(m);
        }
    }
    let max = env.max_merge as usize;
    if list.len() > merge_idx as usize {
        return finish_merge(list[merge_idx as usize], orig_wh);
    }
    // Temporal.
    if list.len() < max && env.col.is_some() {
        let l0 = env.temporal(x_pb, y_pb, w, h, 0, 0);
        let l1 = if env.is_b { env.temporal(x_pb, y_pb, w, h, 1, 0) } else { None };
        if l0.is_some() || l1.is_some() {
            list.push(Motion { pred: [l0.is_some(), l1.is_some()], mv: [l0.unwrap_or([0, 0]), l1.unwrap_or([0, 0])], ref_idx: [if l0.is_some() { 0 } else { -1 }, if l1.is_some() { 0 } else { -1 }] });
        }
    }
    // Combined bi-predictive (B slices).
    let orig = list.len();
    if env.is_b && orig > 1 && orig < max {
        const ORDER: [(usize, usize); 12] = [(0, 1), (1, 0), (0, 2), (2, 0), (1, 2), (2, 1), (0, 3), (3, 0), (1, 3), (3, 1), (2, 3), (3, 2)];
        for &(i0, i1) in ORDER.iter().take(orig * (orig - 1)) {
            if list.len() >= max {
                break;
            }
            let (c0, c1) = (list[i0], list[i1]);
            if c0.pred[0] && c1.pred[1] && (env.ref_id(0, c0.ref_idx[0]) != env.ref_id(1, c1.ref_idx[1]) || c0.mv[0] != c1.mv[1]) {
                list.push(Motion { pred: [true, true], mv: [c0.mv[0], c1.mv[1]], ref_idx: [c0.ref_idx[0], c1.ref_idx[1]] });
            }
        }
    }
    // Zero candidates.
    let num_ref = if env.is_b { env.num_ref[0].min(env.num_ref[1]) } else { env.num_ref[0] } as i32;
    let mut zero = 0;
    while list.len() < max {
        let r = if zero < num_ref { zero } else { 0 };
        list.push(Motion { pred: [true, env.is_b], mv: [[0, 0]; 2], ref_idx: [r, if env.is_b { r } else { -1 }] });
        zero += 1;
    }
    finish_merge(list.get(merge_idx as usize).copied().unwrap_or(list[0]), orig_wh)
}

/// 8x4 / 4x8 blocks never use both lists (8-120).
fn finish_merge(mut m: Motion, (w, h): (usize, usize)) -> Motion {
    if m.pred[0] && m.pred[1] && w + h == 12 {
        m.pred[1] = false;
        m.ref_idx[1] = -1;
    }
    m
}

/// The AMVP predictor for list `x`, reference `ref_idx` (8.5.3.2.6 / 8.5.3.2.7).
pub fn amvp(env: &MvEnv, nb: &dyn Fn(isize, isize) -> Option<Motion>, x_pb: usize, y_pb: usize, w: usize, h: usize, x: usize, ref_idx: i32, flag: u32) -> [i32; 2] {
    let (xp, yp, w_, h_) = (x_pb as isize, y_pb as isize, w as isize, h as isize);
    let y = 1 - x;
    let target_id = env.ref_id(x, ref_idx);
    let target_poc = env.ref_poc(x, ref_idx);
    let target_lt = env.ref_lt(x, ref_idx);
    // Unscaled: a neighbour's MV pointing at the same picture (list X first, then Y).
    let same = |m: &Motion| -> Option<[i32; 2]> {
        if m.pred[x] && env.ref_id(x, m.ref_idx[x]) == target_id {
            Some(m.mv[x])
        } else if m.pred[y] && env.ref_id(y, m.ref_idx[y]) == target_id {
            Some(m.mv[y])
        } else {
            None
        }
    };
    // Scaled: the first usable MV, scaled by POC distance (short-term pictures).
    let scaled = |m: &Motion| -> Option<[i32; 2]> {
        for l in [x, y] {
            if m.pred[l] && env.ref_lt(l, m.ref_idx[l]) == target_lt {
                let mv = m.mv[l];
                let rp = env.ref_poc(l, m.ref_idx[l]);
                if target_lt || env.ref_lt(l, m.ref_idx[l]) || rp == target_poc {
                    return Some(mv);
                }
                return Some(scale_mv(mv, env.poc - rp, env.poc - target_poc));
            }
        }
        None
    };
    let a = [nb(xp - 1, yp + h_), nb(xp - 1, yp + h_ - 1)];
    let is_scaled = a.iter().any(|m| m.is_some());
    let mut mv_a = a.iter().flatten().find_map(same);
    if mv_a.is_none() {
        mv_a = a.iter().flatten().find_map(scaled);
    }
    let b = [nb(xp + w_, yp - 1), nb(xp + w_ - 1, yp - 1), nb(xp - 1, yp - 1)];
    let mut mv_b = b.iter().flatten().find_map(same);
    if !is_scaled && mv_b.is_some() && mv_a.is_none() {
        mv_a = mv_b;
    }
    if !is_scaled {
        mv_b = b.iter().flatten().find_map(scaled);
    }
    let mut cands: Vec<[i32; 2]> = Vec::with_capacity(3);
    if let Some(v) = mv_a {
        cands.push(v);
    }
    if let Some(v) = mv_b {
        if mv_a != Some(v) {
            cands.push(v);
        }
    }
    if cands.len() < 2 {
        if let Some(v) = env.temporal(x_pb, y_pb, w, h, x, ref_idx) {
            cands.push(v);
        }
    }
    while cands.len() < 2 {
        cands.push([0, 0]);
    }
    cands[flag as usize & 1]
}

// ---------------------------------------------------------------------------
// Motion compensation (8.5.3.3)

const LUMA_TAPS: [[i32; 8]; 4] = [[0, 0, 0, 64, 0, 0, 0, 0], [-1, 4, -10, 58, 17, -5, 1, 0], [-1, 4, -11, 40, 40, -11, 4, -1], [0, 1, -5, 17, 58, -10, 4, -1]];
const CHROMA_TAPS: [[i32; 4]; 8] = [[0, 64, 0, 0], [-2, 58, 10, -2], [-4, 54, 16, -2], [-6, 46, 28, -4], [-4, 36, 36, -4], [-4, 28, 46, -6], [-2, 16, 54, -4], [-2, 10, 58, -2]];

/// Interpolated (14-bit intermediate) prediction of a w x h block of plane `c`
/// at integer position (x, y) plus fractional mv (quarter samples for luma,
/// eighths for 4:2:0 chroma), into `out` (w x h).
pub fn interpolate(pic: &Picture, c: usize, x: i32, y: i32, mv: [i32; 2], w: usize, h: usize, out: &mut [i32]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is present (checked above).
        return unsafe { interpolate_avx2(pic, c, x, y, mv, w, h, out) };
    }
    interpolate_body(pic, c, x, y, mv, w, h, out)
}

/// AVX2: whole-sample copies at least; fractional filters still use the body.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn interpolate_avx2(pic: &Picture, c: usize, x: i32, y: i32, mv: [i32; 2], w: usize, h: usize, out: &mut [i32]) {
    use std::arch::x86_64::*;
    let (pw, ph) = if c == 0 { (pic.w as i32, pic.h as i32) } else { (pic.cw as i32, pic.ch as i32) };
    let plane = &pic.planes[c];
    let bd = if c == 0 { pic.bit_depth } else { pic.bit_depth_c } as i32;
    let shift3 = (14 - bd).max(2);
    let (fb, _ntaps) = if c == 0 { (2, 8usize) } else { (3, 4usize) };
    let mask = (1 << fb) - 1;
    let (fx, fy) = ((mv[0] & mask) as usize, (mv[1] & mask) as usize);
    let (ix, iy) = (x + (mv[0] >> fb), y + (mv[1] >> fb));
    // Whole-sample motion inside the picture: widen u16 → i32 << shift3.
    if fx == 0 && fy == 0 && ix >= 0 && iy >= 0 && ix + w as i32 <= pw && iy + h as i32 <= ph {
        let sh = _mm256_set1_epi32(shift3);
        for j in 0..h {
            let src = &plane[(iy as usize + j) * pw as usize + ix as usize..(iy as usize + j) * pw as usize + ix as usize + w];
            let dst = &mut out[j * w..(j + 1) * w];
            let mut i = 0;
            while i + 8 <= w {
                let v = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
                let wide = _mm256_cvtepu16_epi32(v);
                _mm256_storeu_si256(dst.as_mut_ptr().add(i) as *mut __m256i, _mm256_sllv_epi32(wide, sh));
                i += 8;
            }
            while i < w {
                dst[i] = (src[i] as i32) << shift3;
                i += 1;
            }
        }
        return;
    }
    interpolate_body(pic, c, x, y, mv, w, h, out)
}

#[inline(always)]
fn interpolate_body(pic: &Picture, c: usize, x: i32, y: i32, mv: [i32; 2], w: usize, h: usize, out: &mut [i32]) {
    thread_local! {
        static WIN: std::cell::RefCell<(Vec<i32>, Vec<i32>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    let (pw, ph) = if c == 0 { (pic.w as i32, pic.h as i32) } else { (pic.cw as i32, pic.ch as i32) };
    let plane = &pic.planes[c];
    let bd = if c == 0 { pic.bit_depth } else { pic.bit_depth_c } as i32;
    let shift1 = (bd - 8).min(4);
    let shift3 = (14 - bd).max(2);
    let (fb, ntaps) = if c == 0 { (2, 8usize) } else { (3, 4usize) };
    let mask = (1 << fb) - 1;
    let (fx, fy) = ((mv[0] & mask) as usize, (mv[1] & mask) as usize);
    let (ix, iy) = (x + (mv[0] >> fb), y + (mv[1] >> fb));
    let half = ntaps as i32 / 2 - 1;
    // Whole-sample motion inside the picture: straight from the reference plane.
    if fx == 0 && fy == 0 && ix >= 0 && iy >= 0 && ix + w as i32 <= pw && iy + h as i32 <= ph {
        for j in 0..h {
            let src = &plane[(iy as usize + j) * pw as usize + ix as usize..(iy as usize + j) * pw as usize + ix as usize + w];
            for (d, &v) in out[j * w..(j + 1) * w].iter_mut().zip(src) {
                *d = (v as i32) << shift3;
            }
        }
        return;
    }
    // The samples the filters read, copied once (clamped to the picture at its edges).
    let (wx, wy) = (ix - half, iy - half);
    let ww = w + ntaps;
    let wh = h + ntaps;
    WIN.with(|cell| {
        let mut cell = cell.borrow_mut();
        let (win, tmp) = &mut *cell;
        win.resize(ww * wh, 0);
        let inside = wx >= 0 && wy >= 0 && wx + ww as i32 <= pw && wy + wh as i32 <= ph;
        for r in 0..wh {
            let yy = (wy + r as i32).clamp(0, ph - 1) as usize;
            let dst = &mut win[r * ww..(r + 1) * ww];
            if inside {
                let src = &plane[yy * pw as usize + wx as usize..yy * pw as usize + wx as usize + ww];
                for (d, &v) in dst.iter_mut().zip(src) {
                    *d = v as i32;
                }
            } else {
                for (k, d) in dst.iter_mut().enumerate() {
                    *d = plane[yy * pw as usize + (wx + k as i32).clamp(0, pw - 1) as usize] as i32;
                }
            }
        }
        let o = half as usize; // window offset of the block's own samples
        if ntaps == 8 {
            let (tx8, ty8): ([i32; 8], [i32; 8]) = (LUMA_TAPS[fx], LUMA_TAPS[fy]);
            filter_block::<8>(win, tmp, ww, w, h, o, fx, fy, &tx8, &ty8, shift1, shift3, out);
        } else {
            let (tx4, ty4): ([i32; 4], [i32; 4]) = (CHROMA_TAPS[fx], CHROMA_TAPS[fy]);
            filter_block::<4>(win, tmp, ww, w, h, o, fx, fy, &tx4, &ty4, shift1, shift3, out);
        }
    });
}

/// Accumulate `tap * src[0..w]` into `dst` (wrapping i32, same as scalar).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn mac_row_avx2(dst: &mut [i32], src: &[i32], tap: i32, w: usize) {
    use std::arch::x86_64::*;
    let t = _mm256_set1_epi32(tap);
    let mut i = 0;
    while i + 8 <= w {
        let d = _mm256_loadu_si256(dst.as_ptr().add(i) as *const __m256i);
        let v = _mm256_loadu_si256(src.as_ptr().add(i) as *const __m256i);
        _mm256_storeu_si256(dst.as_mut_ptr().add(i) as *mut __m256i, _mm256_add_epi32(d, _mm256_mullo_epi32(v, t)));
        i += 8;
    }
    while i < w {
        dst[i] += tap * src[i];
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn shift_row_avx2(dst: &mut [i32], shift: i32, w: usize) {
    use std::arch::x86_64::*;
    let sh = _mm256_set1_epi32(shift);
    let mut i = 0;
    while i + 8 <= w {
        let d = _mm256_loadu_si256(dst.as_ptr().add(i) as *const __m256i);
        _mm256_storeu_si256(dst.as_mut_ptr().add(i) as *mut __m256i, _mm256_srav_epi32(d, sh));
        i += 8;
    }
    while i < w {
        dst[i] >>= shift;
        i += 1;
    }
}

/// The separable filter over the window, with the tap count known at compile time.
/// Each tap is applied across a whole row at once (contiguous; AVX2 when present).
#[inline(always)]
fn filter_block<const N: usize>(win: &[i32], tmp: &mut Vec<i32>, ww: usize, w: usize, h: usize, o: usize, fx: usize, fy: usize, tx: &[i32; N], ty: &[i32; N], shift1: i32, shift3: i32, out: &mut [i32]) {
    #[cfg(target_arch = "x86_64")]
    let use_avx2 = w >= 8 && std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let use_avx2 = false;

    // Horizontal pass of one window row into `dst` (w samples).
    let hpass = |row: &[i32], dst: &mut [i32]| {
        dst[..w].fill(0);
        if use_avx2 {
            #[cfg(target_arch = "x86_64")]
            // SAFETY: AVX2 checked above.
            unsafe {
                for k in 0..N {
                    mac_row_avx2(dst, &row[k..k + w], tx[k], w);
                }
                shift_row_avx2(dst, shift1, w);
            }
        } else {
            for k in 0..N {
                let t = tx[k];
                for (d, &v) in dst[..w].iter_mut().zip(&row[k..k + w]) {
                    *d += t * v;
                }
            }
            for d in dst[..w].iter_mut() {
                *d >>= shift1;
            }
        }
    };
    if fx == 0 && fy == 0 {
        for j in 0..h {
            let row = &win[(j + o) * ww + o..(j + o) * ww + o + w];
            for (d, &v) in out[j * w..(j + 1) * w].iter_mut().zip(row) {
                *d = v << shift3;
            }
        }
    } else if fy == 0 {
        for j in 0..h {
            hpass(&win[(j + o) * ww..(j + o) * ww + w + N - 1], &mut out[j * w..(j + 1) * w]);
        }
    } else {
        // Vertical input: the window rows (fx == 0) or their horizontal pass.
        let rows = h + N - 1;
        tmp.resize(rows * w, 0);
        for r in 0..rows {
            let dst = &mut tmp[r * w..(r + 1) * w];
            if fx == 0 {
                dst.copy_from_slice(&win[r * ww + o..r * ww + o + w]);
            } else {
                hpass(&win[r * ww..r * ww + w + N - 1], dst);
            }
        }
        let shift = if fx == 0 { shift1 } else { 6 };
        for j in 0..h {
            let dst = &mut out[j * w..(j + 1) * w];
            dst.fill(0);
            if use_avx2 {
                #[cfg(target_arch = "x86_64")]
                // SAFETY: AVX2 checked above.
                unsafe {
                    for k in 0..N {
                        mac_row_avx2(dst, &tmp[(j + k) * w..(j + k + 1) * w], ty[k], w);
                    }
                    shift_row_avx2(dst, shift, w);
                }
            } else {
                for k in 0..N {
                    let t = ty[k];
                    for (d, &v) in dst.iter_mut().zip(&tmp[(j + k) * w..(j + k + 1) * w]) {
                        *d += t * v;
                    }
                }
                for d in dst.iter_mut() {
                    *d >>= shift;
                }
            }
        }
    }
}

/// Explicit weights for one reference: (weight, offset) for luma, then cb, cr; log2 denominators.
#[derive(Clone, Copy)]
pub struct Weights {
    pub w: [i32; 3],
    pub o: [i32; 3],
    pub log2_denom: [u32; 3],
}

/// Final samples from one or two interpolated predictions (8.5.3.3.4).
pub fn weighted(p0: Option<&[i32]>, p1: Option<&[i32]>, wt: [Option<Weights>; 2], c: usize, bd: u32, out: &mut [u16]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is present (checked above).
        return unsafe { weighted_avx2(p0, p1, wt, c, bd, out) };
    }
    weighted_body(p0, p1, wt, c, bd, out)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn weighted_avx2(p0: Option<&[i32]>, p1: Option<&[i32]>, wt: [Option<Weights>; 2], c: usize, bd: u32, out: &mut [u16]) {
    use std::arch::x86_64::*;
    let max = (1i32 << bd) - 1;
    let shift1 = (14 - bd as i32).max(2);
    // Default bi-prediction (no explicit weights): (a + b + off) >> shift2.
    if let (Some(a), Some(b), None, None) = (p0, p1, wt[0], wt[1]) {
        let shift2 = (15 - bd as i32).max(3);
        let off = 1 << (shift2 - 1);
        let n = out.len();
        let max_v = _mm256_set1_epi32(max);
        let zero = _mm256_setzero_si256();
        let off_v = _mm256_set1_epi32(off);
        let sh = _mm256_set1_epi32(shift2);
        let mut i = 0;
        while i + 8 <= n {
            let va = _mm256_loadu_si256(a.as_ptr().add(i) as *const __m256i);
            let vb = _mm256_loadu_si256(b.as_ptr().add(i) as *const __m256i);
            let v = _mm256_srav_epi32(_mm256_add_epi32(_mm256_add_epi32(va, vb), off_v), sh);
            let clipped = _mm256_min_epi32(_mm256_max_epi32(v, zero), max_v);
            // Pack 8×i32 → 8×u16 in the low 128 bits of each lane pair.
            let lo = _mm256_castsi256_si128(clipped);
            let hi = _mm256_extracti128_si256::<1>(clipped);
            let packed = _mm_packus_epi32(lo, hi);
            _mm_storeu_si128(out.as_mut_ptr().add(i) as *mut __m128i, packed);
            i += 8;
        }
        if i < n {
            let off = 1 << (shift2 - 1);
            for j in i..n {
                out[j] = ((a[j] + b[j] + off) >> shift2).clamp(0, max) as u16;
            }
        }
        return;
    }
    // Default uni-prediction (no weights): (a + off) >> shift1.
    if let (Some(a), None) | (None, Some(a)) = (p0, p1) {
        let w = if p0.is_some() { wt[0] } else { wt[1] };
        if w.is_none() {
            let off = 1 << (shift1 - 1);
            let n = out.len();
            let max_v = _mm256_set1_epi32(max);
            let zero = _mm256_setzero_si256();
            let off_v = _mm256_set1_epi32(off);
            let sh = _mm256_set1_epi32(shift1);
            let mut i = 0;
            while i + 8 <= n {
                let va = _mm256_loadu_si256(a.as_ptr().add(i) as *const __m256i);
                let v = _mm256_srav_epi32(_mm256_add_epi32(va, off_v), sh);
                let clipped = _mm256_min_epi32(_mm256_max_epi32(v, zero), max_v);
                let lo = _mm256_castsi256_si128(clipped);
                let hi = _mm256_extracti128_si256::<1>(clipped);
                let packed = _mm_packus_epi32(lo, hi);
                _mm_storeu_si128(out.as_mut_ptr().add(i) as *mut __m128i, packed);
                i += 8;
            }
            if i < n {
                for j in i..n {
                    out[j] = ((a[j] + off) >> shift1).clamp(0, max) as u16;
                }
            }
            return;
        }
        // Explicit uni-prediction.
        if let Some(w) = w {
            let log2wd = w.log2_denom[c] as i32 + shift1;
            let o = w.o[c];
            let ww = w.w[c];
            let n = out.len();
            let max_v = _mm256_set1_epi32(max);
            let zero = _mm256_setzero_si256();
            let ov = _mm256_set1_epi32(o);
            let wv = _mm256_set1_epi32(ww);
            if log2wd >= 1 {
                let rnd = _mm256_set1_epi32(1 << (log2wd - 1));
                let sh = _mm256_set1_epi32(log2wd);
                let mut i = 0;
                while i + 8 <= n {
                    let va = _mm256_loadu_si256(a.as_ptr().add(i) as *const __m256i);
                    let v = _mm256_add_epi32(_mm256_srav_epi32(_mm256_add_epi32(_mm256_mullo_epi32(va, wv), rnd), sh), ov);
                    let clipped = _mm256_min_epi32(_mm256_max_epi32(v, zero), max_v);
                    let packed = _mm_packus_epi32(_mm256_castsi256_si128(clipped), _mm256_extracti128_si256::<1>(clipped));
                    _mm_storeu_si128(out.as_mut_ptr().add(i) as *mut __m128i, packed);
                    i += 8;
                }
                while i < n {
                    out[i] = (((a[i] * ww + (1 << (log2wd - 1))) >> log2wd) + o).clamp(0, max) as u16;
                    i += 1;
                }
            } else {
                let mut i = 0;
                while i + 8 <= n {
                    let va = _mm256_loadu_si256(a.as_ptr().add(i) as *const __m256i);
                    let v = _mm256_add_epi32(_mm256_mullo_epi32(va, wv), ov);
                    let clipped = _mm256_min_epi32(_mm256_max_epi32(v, zero), max_v);
                    let packed = _mm_packus_epi32(_mm256_castsi256_si128(clipped), _mm256_extracti128_si256::<1>(clipped));
                    _mm_storeu_si128(out.as_mut_ptr().add(i) as *mut __m128i, packed);
                    i += 8;
                }
                while i < n {
                    out[i] = (a[i] * ww + o).clamp(0, max) as u16;
                    i += 1;
                }
            }
            return;
        }
    }
    // Explicit bi-prediction.
    if let (Some(a), Some(b), Some(w0), Some(w1)) = (p0, p1, wt[0], wt[1]) {
        let log2wd = w0.log2_denom[c] as i32 + shift1;
        let (o0, o1) = (w0.o[c], w1.o[c]);
        let (ww0, ww1) = (w0.w[c], w1.w[c]);
        let n = out.len();
        let max_v = _mm256_set1_epi32(max);
        let zero = _mm256_setzero_si256();
        let off = _mm256_set1_epi32((o0 + o1 + 1) << log2wd);
        let sh = _mm256_set1_epi32(log2wd + 1);
        let v0 = _mm256_set1_epi32(ww0);
        let v1 = _mm256_set1_epi32(ww1);
        let mut i = 0;
        while i + 8 <= n {
            let va = _mm256_loadu_si256(a.as_ptr().add(i) as *const __m256i);
            let vb = _mm256_loadu_si256(b.as_ptr().add(i) as *const __m256i);
            let v = _mm256_srav_epi32(
                _mm256_add_epi32(_mm256_add_epi32(_mm256_mullo_epi32(va, v0), _mm256_mullo_epi32(vb, v1)), off),
                sh,
            );
            let clipped = _mm256_min_epi32(_mm256_max_epi32(v, zero), max_v);
            let packed = _mm_packus_epi32(_mm256_castsi256_si128(clipped), _mm256_extracti128_si256::<1>(clipped));
            _mm_storeu_si128(out.as_mut_ptr().add(i) as *mut __m128i, packed);
            i += 8;
        }
        while i < n {
            let v = (a[i] * ww0 + b[i] * ww1 + ((o0 + o1 + 1) << log2wd)) >> (log2wd + 1);
            out[i] = v.clamp(0, max) as u16;
            i += 1;
        }
        return;
    }
    weighted_body(p0, p1, wt, c, bd, out)
}

#[inline(always)]
fn weighted_body(p0: Option<&[i32]>, p1: Option<&[i32]>, wt: [Option<Weights>; 2], c: usize, bd: u32, out: &mut [u16]) {
    let max = (1i32 << bd) - 1;
    // shift1 / shift2 (8.5.3.3.4.2 / .3): Max(2, 14 - bitDepth), Max(3, 15 - bitDepth).
    let shift1 = (14 - bd as i32).max(2);
    match (p0, p1) {
        (Some(a), Some(b)) => match (wt[0], wt[1]) {
            (Some(w0), Some(w1)) => {
                let log2wd = w0.log2_denom[c] as i32 + shift1;
                let (o0, o1) = (w0.o[c], w1.o[c]);
                for i in 0..out.len() {
                    let v = (a[i] * w0.w[c] + b[i] * w1.w[c] + ((o0 + o1 + 1) << log2wd)) >> (log2wd + 1);
                    out[i] = v.clamp(0, max) as u16;
                }
            }
            _ => {
                let shift2 = (15 - bd as i32).max(3);
                let off = 1 << (shift2 - 1);
                for i in 0..out.len() {
                    out[i] = ((a[i] + b[i] + off) >> shift2).clamp(0, max) as u16;
                }
            }
        },
        (Some(a), None) | (None, Some(a)) => {
            let w = if p0.is_some() { wt[0] } else { wt[1] };
            match w {
                Some(w) => {
                    let log2wd = w.log2_denom[c] as i32 + shift1;
                    let o = w.o[c];
                    for i in 0..out.len() {
                        let v = if log2wd >= 1 { ((a[i] * w.w[c] + (1 << (log2wd - 1))) >> log2wd) + o } else { a[i] * w.w[c] + o };
                        out[i] = v.clamp(0, max) as u16;
                    }
                }
                None => {
                    let off = 1 << (shift1 - 1);
                    for i in 0..out.len() {
                        out[i] = ((a[i] + off) >> shift1).clamp(0, max) as u16;
                    }
                }
            }
        }
        (None, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mv_scaling_follows_the_formula() {
        // Same distance: unchanged; double distance: about double.
        assert_eq!(scale_mv([16, -8], 2, 2), [16, -8]);
        assert_eq!(scale_mv([16, -8], 1, 2), [32, -16]);
        assert_eq!(scale_mv([16, -8], 2, -2), [-16, 8]);
    }

    #[test]
    fn integer_mc_copy_matches_scalar() {
        let pic = Picture {
            w: 32,
            h: 32,
            cw: 16,
            ch: 16,
            planes: [vec![100; 1024], vec![60; 256], vec![60; 256]],
            bit_depth: 8,
            bit_depth_c: 8,
            crop: [0; 4],
            fmt: 1,
        };
        for (x, y, mv) in [(0i32, 0, [0, 0]), (4, 8, [16, -8]), (2, 2, [4, 0])] {
            let mut got = vec![0i32; 64];
            let mut want = vec![0i32; 64];
            interpolate(&pic, 0, x, y, mv, 8, 8, &mut got);
            interpolate_body(&pic, 0, x, y, mv, 8, 8, &mut want);
            assert_eq!(got, want, "x={x} y={y} mv={mv:?}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn frac_mac_row_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut seed = 11u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as i32
        };
        for w in [8usize, 16, 24] {
            let src: Vec<i32> = (0..w).map(|_| rnd() % 1024).collect();
            let mut a = vec![0i32; w];
            let mut b = vec![0i32; w];
            for tap in [-1i32, 4, -10, 58] {
                for i in 0..w {
                    a[i] += tap * src[i];
                }
                // SAFETY: AVX2 checked above.
                unsafe { mac_row_avx2(&mut b, &src, tap, w) };
            }
            assert_eq!(a, b, "w={w}");
            let mut sa = a.clone();
            let mut sb = b.clone();
            for d in &mut sa {
                *d >>= 2;
            }
            unsafe { shift_row_avx2(&mut sb, 2, w) };
            assert_eq!(sa, sb, "shift w={w}");
        }
    }

    #[test]
    fn default_bi_pred_matches_scalar() {
        let a: Vec<i32> = (0..64).map(|i| 40 + (i % 11) * 3).collect();
        let b: Vec<i32> = (0..64).map(|i| 80 + (i % 7) * 5).collect();
        let mut got = vec![0u16; 64];
        let mut want = vec![0u16; 64];
        weighted(Some(&a), Some(&b), [None, None], 0, 8, &mut got);
        weighted_body(Some(&a), Some(&b), [None, None], 0, 8, &mut want);
        assert_eq!(got, want);
        let mut got = vec![0u16; 64];
        let mut want = vec![0u16; 64];
        weighted(Some(&a), None, [None, None], 0, 10, &mut got);
        weighted_body(Some(&a), None, [None, None], 0, 10, &mut want);
        assert_eq!(got, want);
    }

    #[test]
    fn explicit_weighted_pred_matches_scalar() {
        let a: Vec<i32> = (0..64).map(|i| 100 + i as i32 * 2).collect();
        let b: Vec<i32> = (0..64).map(|i| 50 + i as i32).collect();
        let w0 = Weights { w: [3, 3, 3], o: [1, 1, 1], log2_denom: [1, 1, 1] };
        let w1 = Weights { w: [5, 5, 5], o: [-1, -1, -1], log2_denom: [1, 1, 1] };
        let mut got = vec![0u16; 64];
        let mut want = vec![0u16; 64];
        weighted(Some(&a), Some(&b), [Some(w0), Some(w1)], 0, 8, &mut got);
        weighted_body(Some(&a), Some(&b), [Some(w0), Some(w1)], 0, 8, &mut want);
        assert_eq!(got, want, "bi");
        let mut got = vec![0u16; 64];
        let mut want = vec![0u16; 64];
        weighted(Some(&a), None, [Some(w0), None], 0, 8, &mut got);
        weighted_body(Some(&a), None, [Some(w0), None], 0, 8, &mut want);
        assert_eq!(got, want, "uni");
    }

    #[test]
    fn interpolation_of_a_flat_picture_is_flat() {
        let pic = Picture { w: 32, h: 32, cw: 16, ch: 16, planes: [vec![100; 1024], vec![60; 256], vec![60; 256]], bit_depth: 8, bit_depth_c: 8, crop: [0; 4], fmt: 1 };
        let mut out = vec![0; 64];
        for mv in [[0, 0], [1, 0], [0, 3], [5, 7], [-9, 2]] {
            interpolate(&pic, 0, 4, 4, mv, 8, 8, &mut out);
            assert!(out.iter().all(|&v| v == 100 << 6), "luma {mv:?}");
            interpolate(&pic, 1, 2, 2, mv, 8, 8, &mut out);
            assert!(out.iter().all(|&v| v == 60 << 6), "chroma {mv:?}");
        }
        let mut px = vec![0u16; 64];
        weighted(Some(&out), None, [None, None], 1, 8, &mut px);
        assert!(px.iter().all(|&v| v == 60));
    }
}
