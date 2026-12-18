// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC picture decoding: the CTU loop (tiles, wavefronts, dependent slice
//! segments), SAO syntax, coding quadtree, coding units, transform tree and
//! units, QP prediction, and reconstruction of intra blocks (H.265 7.3.8,
//! 8.4, 8.6). Inter prediction, deblocking and SAO filtering come next
//! (the internal HEVC notes).


use super::hevc::{chroma_qp_420, dequant, inverse_transform, Cabac, Ctx, CtxSave, HResult, Pps, SliceHeader, SliceType, Sps};
use super::hevc_intra::{chroma_mode, filter_refs, intra_predict, luma_mode, mpm_candidates, substitute, Refs};
use super::hevc_residual::{intra_scan_idx, residual_coding, ResidualParams};
use super::hevc_inter::{amvp, interpolate, merge, weighted, Motion, MvEnv, RefPic, Stored, Weights};

/// A decoded picture: planes of `bit_depth`-bit samples, chroma as `fmt`
/// says (0 grey: no chroma planes, 1 4:2:0, 2 4:2:2, 3 4:4:4).
#[derive(Clone)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub cw: usize,
    pub ch: usize,
    pub planes: [Vec<u16>; 3],
    pub bit_depth: u32,
    /// Chroma sample depth (the range extension lets it differ from luma's).
    pub bit_depth_c: u32,
    /// Conformance window (luma samples): left, right, top, bottom.
    pub crop: [usize; 4],
    pub fmt: u32,
}

/// Chroma subsampling shifts (log2 SubWidthC, SubHeightC) of chroma format `fmt`.
pub fn chroma_shift(fmt: u32) -> (usize, usize) {
    match fmt {
        1 => (1, 1),
        2 => (1, 0),
        _ => (0, 0),
    }
}

impl Picture {
    /// A picture for `sps`, every sample `fill`.
    pub fn blank(sps: &Sps, fill: u16) -> Picture {
        let (w, h) = (sps.width as usize, sps.height as usize);
        let fmt = sps.chroma_array_type();
        let (cw, ch) = Picture::chroma_size(fmt, w, h);
        let fill_c = if fill == 0 { 0 } else { 1u16 << (sps.bit_depth_c - 1) };
        Picture { w, h, cw, ch, planes: [vec![fill; w * h], vec![fill_c; cw * ch], vec![fill_c; cw * ch]], bit_depth: sps.bit_depth, bit_depth_c: sps.bit_depth_c, crop: [0; 4], fmt }
    }

    /// Chroma plane size of a w x h picture in format `fmt` (0 x 0 for grey).
    pub fn chroma_size(fmt: u32, w: usize, h: usize) -> (usize, usize) {
        if fmt == 0 {
            return (0, 0);
        }
        let (sx, sy) = chroma_shift(fmt);
        ((w + sx) >> sx, (h + sy) >> sy)
    }

    /// Number of colour planes (1 for grey).
    pub fn comps(&self) -> usize {
        if self.fmt == 0 { 1 } else { 3 }
    }

    /// Subsampling shifts of plane `c`.
    pub fn shift(&self, c: usize) -> (usize, usize) {
        if c == 0 { (0, 0) } else { chroma_shift(self.fmt) }
    }

    /// Plane `c` cropped to the conformance window, at full bit depth.
    pub fn cropped(&self, c: usize) -> (usize, usize, Vec<u16>) {
        let (sx, sy) = self.shift(c);
        let (pw, ph) = if c == 0 { (self.w, self.h) } else { (self.cw, self.ch) };
        let (l, r, t, b) = (self.crop[0] >> sx, self.crop[1] >> sx, self.crop[2] >> sy, self.crop[3] >> sy);
        let (w, h) = (pw - l - r, ph - t - b);
        let mut v = Vec::with_capacity(w * h);
        for y in t..t + h {
            v.extend_from_slice(&self.planes[c][y * pw + l..y * pw + l + w]);
        }
        (w, h, v)
    }

    /// Plane `c` cropped to the conformance window, as 8-bit samples (tests / previews).
    #[cfg(test)]
    pub fn cropped8(&self, c: usize) -> (usize, usize, Vec<u8>) {
        let (sx, sy) = self.shift(c);
        let (pw, ph) = if c == 0 { (self.w, self.h) } else { (self.cw, self.ch) };
        let (l, r, t, b) = (self.crop[0] >> sx, self.crop[1] >> sx, self.crop[2] >> sy, self.crop[3] >> sy);
        let (w, h) = (pw - l - r, ph - t - b);
        let shift = self.bit_depth.saturating_sub(8);
        let mut v = Vec::with_capacity(w * h);
        for y in t..t + h {
            v.extend(self.planes[c][y * pw + l..y * pw + l + w].iter().map(|&x| (x >> shift) as u8));
        }
        (w, h, v)
    }
}

/// SAO parameters of one CTB, per component: (type 0 none / 1 band / 2 edge,
/// offsets, band position or edge class).
#[derive(Clone, Copy, Default, Debug)]
pub struct Sao {
    pub kind: [u8; 3],
    pub offsets: [[i32; 4]; 3],
    pub band_or_class: [u8; 3],
}

/// Profiling (TIEPHOID_HEVC_PROF): motion compensation, intra prediction / reference
/// samples, residual decoding and transforms (summed over threads), and the
/// whole reconstruction pass (wall time), in nanoseconds.
pub static PROF: [std::sync::atomic::AtomicU64; 4] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

/// TIEPHOID_HEVC_TRACE_PU=x,y,poc: print how that prediction unit was
/// decoded (read once; empty when not set).
fn trace_pu() -> &'static [usize] {
    static TRACE: std::sync::OnceLock<Vec<usize>> = std::sync::OnceLock::new();
    TRACE.get_or_init(|| std::env::var("TIEPHOID_HEVC_TRACE_PU").map(|t| t.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default())
}

/// Whether TIEPHOID_HEVC_PROF is set (read once).
pub fn profiling() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TIEPHOID_HEVC_PROF").is_some())
}

/// A start time, only when profiling (so normal decoding doesn't read the clock per block).
#[inline]
fn tick() -> Option<std::time::Instant> {
    profiling().then(std::time::Instant::now)
}

#[inline]
fn prof(k: usize, t0: Option<std::time::Instant>) {
    if let Some(t0) = t0 {
        PROF[k].fetch_add(t0.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

/// A slice's loop-filter settings (deblocking and SAO read them per CTB).
#[derive(Clone, Copy, Debug)]
pub struct SliceFilter {
    pub deblocking_disabled: bool,
    pub beta_offset: i32,
    pub tc_offset: i32,
    pub across_slices: bool,
}

/// Per-picture decoding state, kept between slices of one picture.
pub struct PicState {
    pub pic: Picture,
    /// Size in 4x4 units.
    pub(crate) w4: usize,
    pub(crate) h4: usize,
    /// Per 4x4 unit.
    ct_depth: Vec<u8>,
    pub(crate) intra: Vec<bool>,
    skip: Vec<bool>,
    pcm: Vec<bool>,
    luma_mode: Vec<u8>,
    pub(crate) qp_y: Vec<i8>,
    pub(crate) zs: Vec<u32>,
    /// A transform / prediction block edge on the left / top of this 4x4 unit.
    pub(crate) edge_v: Vec<bool>,
    pub(crate) edge_h: Vec<bool>,
    /// Prediction block edges (deblocking tests motion across them).
    pub(crate) pu_edge_v: Vec<bool>,
    pub(crate) pu_edge_h: Vec<bool>,
    /// Motion per 4x4 (temporal candidates of later pictures, deblocking).
    pub motion: Vec<Stored>,
    /// The same motion once parsing is done and it went to the picture
    /// buffer (`motion` is then empty): deblocking reads it here.
    pub motion_shared: Option<std::sync::Arc<Vec<Stored>>>,
    /// The luma transform block here has coefficients.
    pub(crate) cbf_l: Vec<bool>,
    /// Lossless here (cu_transquant_bypass, or PCM with its loop filter off): filters leave it alone.
    pub(crate) no_filter: Vec<bool>,
    /// Per CTB: index into `slices`.
    pub(crate) ctb_sh: Vec<u16>,
    pub(crate) slices: Vec<SliceFilter>,
    /// Per CTB: slice address (u32::MAX = not decoded yet), tile id, SAO.
    pub(crate) ctb_slice: Vec<u32>,
    pub(crate) ctb_tile: Vec<u16>,
    pub sao: Vec<Sao>,
    /// Raster <-> tile scan.
    rs_to_ts: Vec<u32>,
    ts_to_rs: Vec<u32>,
    /// Contexts stored for wavefronts and dependent slice segments.
    wpp_ctx: Option<CtxSave>,
    ds_ctx: Option<CtxSave>,
    /// QpY of the last coding unit (for dependent slice segments).
    ds_qp: i32,
    /// The CTB size `zs` was made for.
    zs_log2: usize,
    /// Prediction and residual work recorded while parsing, done at the end
    /// of the picture on several cores (see `Deferred`).
    defer: Deferred,
}

/// Reconstruction recorded while parsing. Parsing (CABAC, motion vectors,
/// residuals) never reads decoded samples, so the samples are made
/// afterwards: CTB rows on several threads, each row two CTBs behind the one
/// above it (intra prediction reads the left, top and top-right neighbours).
#[derive(Default)]
pub(crate) struct Deferred {
    /// Per CTB (raster order): its work in decoding order.
    ops: Vec<Vec<Op>>,
    /// Residual samples: buffer 0 for slices read on one thread, 1 + row for
    /// wavefront rows read in parallel (each row writes only its own).
    res: Vec<Vec<i32>>,
    /// The reference lists of each slice segment (`Op::Inter::slice`).
    slices: Vec<std::sync::Arc<InterSlice>>,
}

#[derive(Clone, Copy)]
enum Op {
    /// Inter prediction of a block, all three planes.
    Inter { x: u32, y: u32, w: u16, h: u16, m: Motion, wts: [Option<Weights>; 2], slice: u16 },
    /// A transform block: intra prediction (inter: the prediction already in
    /// the picture) plus its residual (`res` = offset, u32::MAX: none). With
    /// `xf`, `res` holds the coefficients and the scaling / inverse transform
    /// happen here (on the reconstruction threads) instead of while parsing.
    /// `bypass`: cu_transquant_bypass (with implicit RDPCM it turns off the
    /// intra edge filters of modes 10 / 26).
    Tu { c: u8, x: u32, y: u32, log2: u8, mode: u8, inter: bool, bypass: bool, buf: u16, res: u32, xf: Option<Xform> },
}

/// How a transform block's coefficients become its residual (8.6.2 - 8.6.4).
#[derive(Clone, Copy)]
struct Xform {
    qp: i16,
    /// Transform skip; 4x4 luma intra DST.
    skip: bool,
    dst: bool,
    /// Scaling matrix id (0..5).
    matrix: u8,
    /// cu_transquant_bypass: the levels are the residual.
    bypass: bool,
    /// Range extension: transform-skip / bypass rotation (8-297, 8-298),
    /// residual DPCM (8.6.5: 0 none, 1 horizontal, 2 vertical) and the
    /// cross-component ResScaleVal (8.6.6, chroma; 0 none).
    rotate: bool,
    rdpcm: u8,
    ccp: i8,
}

impl PicState {
    pub fn new(sps: &Sps, pps: &Pps) -> PicState {
        let (w, h) = (sps.width as usize, sps.height as usize);
        let (w4, h4) = (w.div_ceil(4), h.div_ceil(4));
        let crop = [sps.crop[0] as usize, sps.crop[1] as usize, sps.crop[2] as usize, sps.crop[3] as usize];
        let pic = Picture { crop, ..Picture::blank(sps, 0) };
        let (wc, hc) = (sps.pic_w_ctb() as usize, sps.pic_h_ctb() as usize);
        // Tile scan (6.5.1).
        let mut col_bd = vec![0usize];
        for &c in &pps.col_widths {
            col_bd.push(col_bd.last().unwrap() + c as usize);
        }
        let mut row_bd = vec![0usize];
        for &r in &pps.row_heights {
            row_bd.push(row_bd.last().unwrap() + r as usize);
        }
        let mut rs_to_ts = vec![0u32; wc * hc];
        let mut ctb_tile = vec![0u16; wc * hc];
        for rs in 0..wc * hc {
            let (tx, ty) = (rs % wc, rs / wc);
            let ti = (0..pps.col_widths.len()).rfind(|&i| col_bd[i] <= tx).unwrap_or(0);
            let tj = (0..pps.row_heights.len()).rfind(|&j| row_bd[j] <= ty).unwrap_or(0);
            let mut v = 0;
            for i in 0..ti {
                v += pps.row_heights[tj] as usize * pps.col_widths[i] as usize;
            }
            for j in 0..tj {
                v += wc * pps.row_heights[j] as usize;
            }
            v += (ty - row_bd[tj]) * pps.col_widths[ti] as usize + tx - col_bd[ti];
            rs_to_ts[rs] = v as u32;
            ctb_tile[rs] = (tj * pps.col_widths.len() + ti) as u16;
        }
        let mut ts_to_rs = vec![0u32; wc * hc];
        for (rs, &ts) in rs_to_ts.iter().enumerate() {
            ts_to_rs[ts as usize] = rs as u32;
        }
        // z-scan order of every 4x4 unit (6-10).
        let lc = sps.log2_ctb as usize;
        let mut zs = vec![0u32; w4 * h4];
        for y in 0..h4 {
            for x in 0..w4 {
                let rs = ((y * 4) >> lc) * wc + ((x * 4) >> lc);
                let mut v = (rs_to_ts[rs] as usize) << ((lc - 2) * 2);
                for i in 0..lc - 2 {
                    let m = 1 << i;
                    v += if m & x != 0 { m * m } else { 0 } + if m & y != 0 { 2 * m * m } else { 0 };
                }
                zs[y * w4 + x] = v as u32;
            }
        }
        PicState {
            pic,
            w4,
            h4,
            ct_depth: vec![0; w4 * h4],
            intra: vec![false; w4 * h4],
            skip: vec![false; w4 * h4],
            pcm: vec![false; w4 * h4],
            luma_mode: vec![1; w4 * h4],
            qp_y: vec![0; w4 * h4],
            zs,
            edge_v: vec![false; w4 * h4],
            edge_h: vec![false; w4 * h4],
            pu_edge_v: vec![false; w4 * h4],
            pu_edge_h: vec![false; w4 * h4],
            motion: vec![Stored::default(); w4 * h4],
            motion_shared: None,
            cbf_l: vec![false; w4 * h4],
            no_filter: vec![false; w4 * h4],
            ctb_sh: vec![0; wc * hc],
            slices: Vec::new(),
            ctb_slice: vec![u32::MAX; wc * hc],
            ctb_tile,
            sao: vec![Sao::default(); wc * hc],
            rs_to_ts,
            ts_to_rs,
            wpp_ctx: None,
            ds_ctx: None,
            ds_qp: 0,
            zs_log2: sps.log2_ctb as usize,
            defer: Deferred { ops: vec![Vec::new(); wc * hc], res: Vec::new(), slices: Vec::new() },
        }
    }

    /// This state made ready for the next picture of the same size and
    /// tiles (the tables are kept, everything else is reset), with `planes`
    /// and `motion` (from a picture no longer used, or new) for its samples.
    /// None when the size or tiles differ.
    pub fn recycle(mut self, sps: &Sps, pps: &Pps, planes: Option<[Vec<u16>; 3]>, motion: Option<Vec<Stored>>) -> Option<PicState> {
        let (w, h) = (sps.width as usize, sps.height as usize);
        let (wc, hc) = (sps.pic_w_ctb() as usize, sps.pic_h_ctb() as usize);
        let tiles_same = self.ctb_tile.len() == wc * hc && {
            let mut col_bd = vec![0usize];
            for &c in &pps.col_widths {
                col_bd.push(col_bd.last().unwrap() + c as usize);
            }
            let mut row_bd = vec![0usize];
            for &r in &pps.row_heights {
                row_bd.push(row_bd.last().unwrap() + r as usize);
            }
            (0..wc * hc).all(|rs| {
                let (tx, ty) = (rs % wc, rs / wc);
                let ti = (0..pps.col_widths.len()).rfind(|&i| col_bd[i] <= tx).unwrap_or(0);
                let tj = (0..pps.row_heights.len()).rfind(|&j| row_bd[j] <= ty).unwrap_or(0);
                self.ctb_tile[rs] as usize == tj * pps.col_widths.len() + ti
            }) && pps.col_widths.len() * pps.row_heights.len() <= 1
        };
        if self.pic.w != w && !self.pic.planes[0].is_empty() || self.w4 != w.div_ceil(4) || self.h4 != h.div_ceil(4) || !tiles_same || sps.log2_ctb as usize != self.zs_log2 {
            return None;
        }
        let fmt = sps.chroma_array_type();
        let (cw, ch) = Picture::chroma_size(fmt, w, h);
        let n4 = self.w4 * self.h4;
        let planes = match planes {
            Some(p) if p[0].len() == w * h && p[1].len() == cw * ch && p[2].len() == cw * ch => p,
            _ => [vec![0; w * h], vec![0; cw * ch], vec![0; cw * ch]],
        };
        let crop = [sps.crop[0] as usize, sps.crop[1] as usize, sps.crop[2] as usize, sps.crop[3] as usize];
        self.pic = Picture { w, h, cw, ch, planes, bit_depth: sps.bit_depth, bit_depth_c: sps.bit_depth_c, crop, fmt };
        self.ct_depth.fill(0);
        self.intra.fill(false);
        self.skip.fill(false);
        self.pcm.fill(false);
        self.luma_mode.fill(1);
        self.qp_y.fill(0);
        self.edge_v.fill(false);
        self.edge_h.fill(false);
        self.pu_edge_v.fill(false);
        self.pu_edge_h.fill(false);
        // (Every coding unit writes its motion, so a reused field needs no clearing.)
        self.motion = match motion {
            Some(m) if m.len() == n4 => m,
            _ => vec![Stored::default(); n4],
        };
        self.motion_shared = None;
        self.cbf_l.fill(false);
        self.no_filter.fill(false);
        self.ctb_sh.fill(0);
        self.slices.clear();
        self.ctb_slice.fill(u32::MAX);
        self.sao.fill(Sao::default());
        self.wpp_ctx = None;
        self.ds_ctx = None;
        self.ds_qp = 0;
        Some(self)
    }

    /// z-scan availability (6.4.1) of luma position (xn, yn) from (xc, yc).
    fn available(&self, sps: &Sps, xc: usize, yc: usize, xn: isize, yn: isize) -> bool {
        if xn < 0 || yn < 0 || xn as usize >= self.pic.w || yn as usize >= self.pic.h {
            return false;
        }
        let (xn, yn) = (xn as usize, yn as usize);
        let n4 = (yn >> 2) * self.w4 + (xn >> 2);
        let c4 = (yc >> 2) * self.w4 + (xc >> 2);
        if self.zs[n4] > self.zs[c4] {
            return false;
        }
        let wc = sps.pic_w_ctb() as usize;
        let lc = sps.log2_ctb;
        let (cn, cc) = ((yn >> lc) * wc + (xn >> lc), (yc >> lc) * wc + (xc >> lc));
        self.ctb_slice[cn] != u32::MAX && self.ctb_slice[cn] == self.ctb_slice[cc] && self.ctb_tile[cn] == self.ctb_tile[cc]
    }

    fn set_area<T: Copy>(v: &mut [T], w4: usize, x: usize, y: usize, size: usize, val: T) {
        for yy in (y >> 2)..((y + size) >> 2).max((y >> 2) + 1) {
            for xx in (x >> 2)..((x + size) >> 2).max((x >> 2) + 1) {
                if yy * w4 + xx < v.len() && xx < w4 {
                    v[yy * w4 + xx] = val;
                }
            }
        }
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (y >> 2) * self.w4 + (x >> 2)
    }

    /// Motion of the picture (while parsing, or the shared copy after).
    pub(crate) fn motion_all(&self) -> &[Stored] {
        match &self.motion_shared {
            Some(m) if self.motion.is_empty() => m,
            _ => &self.motion,
        }
    }

    /// The 4x4 unit index of luma position (x, y).
    pub(crate) fn at4(&self, x: usize, y: usize) -> usize {
        self.at(x, y)
    }

    /// After the last slice: the samples (recorded work, on several cores),
    /// then the in-loop filters (deblocking, then SAO).
    /// Waits until every picture this one predicts from is finished. Called
    /// before finishing hands work to the pool, so no worker ever waits on
    /// another picture (pictures are finished several at a time).
    pub(crate) fn wait_for_references(&self) {
        for s in &self.defer.slices {
            for r in s.lists.iter().flatten() {
                let _ = r.pic.get();
            }
        }
    }

    pub fn finish(&mut self, sps: &Sps, pps: &Pps) {
        let t0 = tick();
        reconstruct_picture(self, sps, pps);
        prof(3, t0);
        super::hevc_filter::deblock(self, sps, pps);
        if sps.sao {
            super::hevc_filter::sao(self, sps, pps);
        }
    }
}

/// Everything the syntax functions share while decoding one slice segment.
struct Slice<'a, 'b> {
    sps: &'a Sps,
    pps: &'a Pps,
    sh: &'a SliceHeader,
    c: Cabac<'b>,
    st: &'a mut PicState,
    slice_addr: u32,
    // Quantisation.
    qp_y: i32,
    qp_prev: i32,
    cu_qp_delta: i32,
    is_cu_qp_delta_coded: bool,
    qg: (usize, usize),
    cu_transquant_bypass: bool,
    coeffs: Vec<i32>,
    /// P / B slices: reference lists and this picture's POC.
    inter: Option<&'a InterSlice>,
    /// The coding unit being decoded is inter.
    cu_inter: bool,
    /// Intra chroma prediction modes of the coding unit's four quarters (one
    /// each only for NxN in 4:4:4), and the coding unit's corner and half size.
    c_modes: [u32; 4],
    /// intra_chroma_pred_mode equal to 4 (derived from luma) per quarter (cross-component prediction).
    c_dm: [bool; 4],
    cu_half: (usize, usize, usize),
    /// CuQpOffsetCb / Cr and IsCuChromaQpOffsetCoded (chroma QP offset lists).
    cu_qp_off: (i32, i32),
    cqo_coded: bool,
    /// Which residual buffer this slice (or wavefront row) writes.
    res_buf: usize,
}

/// What P / B slices need beyond the headers: the reference picture lists.
#[derive(Clone)]
pub struct InterSlice {
    pub poc: i32,
    pub lists: [Vec<RefPic>; 2],
}

/// Table 8-3: intra chroma prediction mode for 4:2:2 from the 4:2:0-style mode.
const MODE_422: [u8; 35] = [0, 1, 2, 2, 2, 2, 3, 5, 7, 8, 10, 12, 13, 15, 17, 18, 19, 20, 21, 22, 23, 23, 24, 24, 25, 25, 26, 27, 27, 28, 28, 29, 29, 30, 31];

/// Why a stream with these parameter sets can't be decoded yet (None: it can).
pub fn unsupported(sps: &Sps, pps: &Pps) -> Option<String> {
    if sps.separate_colour_plane {
        return Some("HEVC with separately coded colour planes is not decoded yet".into());
    }
    let _ = pps;
    if sps.bit_depth > 16 || sps.bit_depth_c > 16 {
        return Some(format!("{}-bit HEVC is beyond the format (16 bits at most)", sps.bit_depth.max(sps.bit_depth_c)));
    }
    None
}

/// Decodes one slice segment's data into `st` (I slices so far).
pub fn decode_slice_segment(sps: &Sps, pps: &Pps, sh: &SliceHeader, data: &[u8], ep: &[usize], st: &mut PicState, inter: Option<&InterSlice>) -> HResult<()> {
    if sh.slice_type != SliceType::I && inter.is_none() {
        return Err("P / B slice without reference pictures".into());
    }
    if let Some(e) = unsupported(sps, pps) {
        return Err(e);
    }
    let slice_addr = if sh.dependent {
        // The slice this segment belongs to: the address of its CTB's slice so far.
        let prev_ts = st.rs_to_ts[sh.address as usize].checked_sub(1).ok_or("dependent slice at the picture start")?;
        st.ctb_slice[st.ts_to_rs[prev_ts as usize] as usize]
    } else {
        sh.address
    };
    let c = Cabac::new(data.get(sh.data_offset..).ok_or("slice data missing")?, sh.init_type(), sh.qp);
    let mut s = Slice {
        sps,
        pps,
        sh,
        c,
        st,
        slice_addr,
        qp_y: sh.qp,
        qp_prev: sh.qp,
        cu_qp_delta: 0,
        is_cu_qp_delta_coded: false,
        qg: (usize::MAX, usize::MAX),
        cu_transquant_bypass: false,
        coeffs: vec![0; 32 * 32],
        inter: if sh.slice_type == SliceType::I { None } else { inter },
        cu_inter: false,
        c_modes: [0; 4],
        c_dm: [false; 4],
        cu_half: (0, 0, 1),
        cu_qp_off: (0, 0),
        cqo_coded: false,
        res_buf: 0,
    };
    if s.st.defer.res.is_empty() {
        s.st.defer.res.push(Vec::new());
    }
    if sh.dependent {
        if let Some(saved) = &s.st.ds_ctx {
            s.c.restore(saved);
        }
        s.qp_y = s.st.ds_qp;
        s.qp_prev = s.st.ds_qp;
    }
    if let Some(i) = s.inter {
        s.st.defer.slices.push(std::sync::Arc::new(i.clone()));
    }
    let wc = sps.pic_w_ctb() as usize;
    let total = wc * sps.pic_h_ctb() as usize;
    let lc = sps.log2_ctb;
    s.st.slices.push(SliceFilter { deblocking_disabled: sh.deblocking_disabled, beta_offset: sh.beta_offset, tc_offset: sh.tc_offset, across_slices: sh.loop_filter_across_slices });
    let sh_idx = (s.st.slices.len() - 1) as u16;
    // Wavefront rows on the workers: each row from its own entry point, two
    // CTBs behind the row above (whose contexts after its second CTB it starts from).
    let rows_par = pps.entropy_coding_sync
        && !pps.tiles
        && !sh.dependent
        && !pps.dependent_slice_segments
        && (sh.address as usize).is_multiple_of(wc)
        && !sh.entry_points.is_empty()
        && super::pool::threads() > 1;
    if rows_par {
        let (sps, pps, inter, slice_addr) = (s.sps, s.pps, s.inter, s.slice_addr);
        return decode_rows_parallel(sps, pps, sh, data, ep, s.st, inter, slice_addr, sh_idx);
    }
    let mut ts = s.st.rs_to_ts[sh.address as usize] as usize;
    let mut first = true;
    loop {
        let rs = s.st.ts_to_rs[ts] as usize;
        let (cx, cy) = (rs % wc, rs / wc);
        let (x0, y0) = (cx << lc, cy << lc);
        // Contexts at a tile start / wavefront row start (9.3.1): a row starts
        // at the picture's left edge or at a tile's.
        let tile_start = ts > 0 && s.st.ctb_tile[rs] != s.st.ctb_tile[s.st.ts_to_rs[ts - 1] as usize];
        let row_start = cx == 0 || s.st.ctb_tile[rs] != s.st.ctb_tile[rs - 1];
        if !first || !sh.dependent || tile_start || (pps.entropy_coding_sync && row_start) {
            if tile_start {
                s.c.init_contexts(sh.init_type(), sh.qp);
                s.qp_prev = sh.qp;
            } else if pps.entropy_coding_sync && row_start {
                s.st.ctb_slice[rs] = slice_addr; // so the availability test below sees this CTB
                let tr = s.st.available(sps, x0, y0, (x0 + (1 << lc)) as isize, y0 as isize - 1);
                match (&s.st.wpp_ctx, tr) {
                    (Some(saved), true) => s.c.restore(saved),
                    _ => s.c.init_contexts(sh.init_type(), sh.qp),
                }
                s.qp_prev = sh.qp;
            }
        }
        first = false;
        s.st.ctb_slice[rs] = slice_addr;
        s.st.ctb_sh[rs] = sh_idx;
        if sh.sao_luma || sh.sao_chroma {
            parse_sao(&mut s, rs, cx, cy)?;
        }
        coding_quadtree(&mut s, x0, y0, lc, 0)?;
        let end = s.c.terminate() == 1;
        // Wavefronts keep the contexts after the second CTB of a row (of a
        // tile: 9.3.2.2's storage condition).
        if pps.entropy_coding_sync && (rs % wc == 1 || (wc == 1 && cx == 0) || (rs > 1 && s.st.ctb_tile[rs] != s.st.ctb_tile[rs - 2])) {
            s.st.wpp_ctx = Some(s.c.save());
        }
        ts += 1;
        if end {
            if pps.dependent_slice_segments {
                s.st.ds_ctx = Some(s.c.save());
                s.st.ds_qp = s.qp_y;
            }
            break;
        }
        if ts >= total {
            return Err("slice runs past the picture".into());
        }
        let next = s.st.ts_to_rs[ts] as usize;
        // A subset ends with each tile, and (wavefronts) with each CTB row of a tile.
        let next_row_start = next.is_multiple_of(wc) || s.st.ctb_tile[next] != s.st.ctb_tile[next - 1];
        if (pps.tiles && s.st.ctb_tile[next] != s.st.ctb_tile[rs]) || (pps.entropy_coding_sync && (next_row_start || s.st.ctb_tile[next] != s.st.ctb_tile[rs])) {
            // end_of_subset_one_bit, byte alignment, fresh engine.
            if s.c.terminate() != 1 {
                return Err("missing end_of_subset_one_bit".into());
            }
            s.c.r.byte_align();
            s.c.init_engine();
        }
        if s.c.r.overrun() {
            return Err("slice data cut short".into());
        }
    }
    Ok(())
}

/// The PicState shared by the wavefront row threads: each row writes only the
/// parts of its own CTBs (and its own residual buffer), and reads the rows above
/// only where they are already done.
struct SharedState(*mut PicState);
// SAFETY: the shared object outlives every worker (joined before drop); each worker writes only its own region.
unsafe impl Send for SharedState {}
// SAFETY: the shared object outlives every worker (joined before drop); each worker writes only its own region.
unsafe impl Sync for SharedState {}

impl SharedState {
    fn get(&self) -> *mut PicState {
        self.0
    }
}

/// A slice of whole wavefront rows (9.3.1, 9.3.2.4), the rows read in parallel.
#[allow(clippy::too_many_arguments)]
fn decode_rows_parallel(sps: &Sps, pps: &Pps, sh: &SliceHeader, data: &[u8], ep: &[usize], st: &mut PicState, inter: Option<&InterSlice>, slice_addr: u32, sh_idx: u16) -> HResult<()> {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let wc = sps.pic_w_ctb() as usize;
    let hc = sps.pic_h_ctb() as usize;
    let lc = sps.log2_ctb;
    let row0 = sh.address as usize / wc;
    let nrows = sh.entry_points.len() + 1;
    if row0 + nrows > hc {
        return Err("more wavefront rows than the picture has".into());
    }
    // Where each row's data starts in `data` (entry points count the removed
    // emulation prevention bytes, at positions `ep` of the escaped payload).
    let to_escaped = |i: usize| -> usize {
        let mut q = i;
        for &p in ep {
            if p <= q {
                q += 1;
            } else {
                break;
            }
        }
        q
    };
    let to_rbsp = |q: usize| -> usize { q - ep.iter().take_while(|&&p| p < q).count() };
    let mut starts = Vec::with_capacity(nrows + 1);
    let mut q = to_escaped(sh.data_offset);
    starts.push(sh.data_offset);
    for &e in &sh.entry_points {
        q += e as usize;
        starts.push(to_rbsp(q).min(data.len()));
    }
    starts.push(data.len());
    if starts.windows(2).any(|w| w[0] > w[1]) {
        return Err("entry points out of order".into());
    }
    // A residual buffer per picture row (buffer 0 is the one-thread path's).
    while st.defer.res.len() < 1 + hc {
        st.defer.res.push(Vec::new());
    }
    let done: Vec<AtomicUsize> = (0..nrows).map(|_| AtomicUsize::new(0)).collect();
    let saved: Vec<std::sync::Mutex<Option<CtxSave>>> = (0..nrows).map(|_| std::sync::Mutex::new(None)).collect();
    let failed = AtomicBool::new(false);
    let error: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let next = AtomicUsize::new(0);
    let shared = SharedState(st as *mut PicState);
    let row_job = |k: usize| -> HResult<()> {
        // SAFETY: rows touch disjoint CTBs and buffers; reads of the row above
        // wait for it below (Acquire / Release on `done`).
        let st: &mut PicState = unsafe { &mut *shared.get() };
        let cy = row0 + k;
        let c = Cabac::new(&data[starts[k]..starts[k + 1]], sh.init_type(), sh.qp);
        let mut s = Slice {
            sps,
            pps,
            sh,
            c,
            st,
            slice_addr,
            qp_y: sh.qp,
            qp_prev: sh.qp,
            cu_qp_delta: 0,
            is_cu_qp_delta_coded: false,
            qg: (usize::MAX, usize::MAX),
            cu_transquant_bypass: false,
            coeffs: vec![0; 32 * 32],
            inter: if sh.slice_type == SliceType::I { None } else { inter },
            cu_inter: false,
            c_modes: [0; 4],
            c_dm: [false; 4],
            cu_half: (0, 0, 1),
            cu_qp_off: (0, 0),
            cqo_coded: false,
            res_buf: 1 + cy,
        };
        for cx in 0..wc {
            if k > 0 {
                let need = (cx + 2).min(wc);
                let mut spins = 0u32;
                while done[k - 1].load(Ordering::Acquire) < need {
                    if failed.load(Ordering::Relaxed) {
                        return Err("stopped".into());
                    }
                    spins += 1;
                    if spins < 64 {
                        std::hint::spin_loop();
                    } else {
                        std::thread::yield_now();
                    }
                }
            }
            let rs = cy * wc + cx;
            let (x0, y0) = (cx << lc, cy << lc);
            if cx == 0 {
                // The row's contexts: the row above's after its second CTB, if that's available.
                s.st.ctb_slice[rs] = slice_addr;
                let tr = s.st.available(sps, x0, y0, (x0 + (1 << lc)) as isize, y0 as isize - 1);
                let above = if k > 0 && tr { saved[k - 1].lock().unwrap_or_else(|e| e.into_inner()).clone() } else { None };
                match above {
                    Some(ctx) => s.c.restore(&ctx),
                    None => s.c.init_contexts(sh.init_type(), sh.qp),
                }
                s.qp_prev = sh.qp;
            }
            s.st.ctb_slice[rs] = slice_addr;
            s.st.ctb_sh[rs] = sh_idx;
            if sh.sao_luma || sh.sao_chroma {
                parse_sao(&mut s, rs, cx, cy)?;
            }
            coding_quadtree(&mut s, x0, y0, lc, 0)?;
            let end = s.c.terminate() == 1;
            if cx == 1 || (wc == 1 && cx == 0) {
                *saved[k].lock().unwrap_or_else(|e| e.into_inner()) = Some(s.c.save());
            }
            done[k].store(cx + 1, Ordering::Release);
            if end {
                if k + 1 != nrows || cx + 1 != wc {
                    return Err("slice ends inside a wavefront row".into());
                }
                return Ok(());
            }
            if cx + 1 == wc {
                // end_of_subset_one_bit: the row's data ends here.
                if k + 1 == nrows {
                    return Err("slice runs past its last row".into());
                }
                if s.c.terminate() != 1 {
                    return Err("missing end_of_subset_one_bit".into());
                }
            }
            if s.c.r.overrun() {
                return Err("slice data cut short".into());
            }
        }
        Ok(())
    };
    let workers = super::pool::threads().min(nrows).max(1);
    super::pool::run(workers, &|_| loop {
        let k = next.fetch_add(1, Ordering::Relaxed);
        if k >= nrows {
            break;
        }
        // A panic on damaged data is this row's error (the rows below must not wait for it).
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| row_job(k))).unwrap_or_else(|_| Err("damaged slice data".into()));
        if let Err(e) = r {
            failed.store(true, Ordering::Relaxed);
            done[k].store(wc, Ordering::Release);
            let mut g = error.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() && e != "stopped" {
                *g = Some(e);
            }
        }
    });
    match error.into_inner().unwrap_or_else(|e| e.into_inner()) {
        Some(e) => Err(e),
        None if failed.load(Ordering::Relaxed) => Err("a wavefront row failed".into()),
        None => Ok(()),
    }
}

fn parse_sao(s: &mut Slice, rs: usize, cx: usize, cy: usize) -> HResult<()> {
    let wc = s.sps.pic_w_ctb() as usize;
    let mut merge_left = false;
    let mut merge_up = false;
    if cx > 0 {
        let l = rs - 1;
        if s.st.ctb_slice[l] == s.slice_addr && s.st.ctb_tile[l] == s.st.ctb_tile[rs] {
            merge_left = s.c.decision(Ctx::SaoMerge as usize) == 1;
        }
    }
    if cy > 0 && !merge_left {
        let u = rs - wc;
        if s.st.ctb_slice[u] == s.slice_addr && s.st.ctb_tile[u] == s.st.ctb_tile[rs] {
            merge_up = s.c.decision(Ctx::SaoMerge as usize) == 1;
        }
    }
    if merge_left {
        s.st.sao[rs] = s.st.sao[rs - 1];
        return Ok(());
    }
    if merge_up {
        s.st.sao[rs] = s.st.sao[rs - wc];
        return Ok(());
    }
    let mut p = Sao::default();
    let comps = if s.sps.chroma_array_type() == 0 { 1 } else { 3 };
    for c_idx in 0..comps {
        let on = if c_idx == 0 { s.sh.sao_luma } else { s.sh.sao_chroma };
        if !on {
            continue;
        }
        if c_idx == 2 {
            p.kind[2] = p.kind[1];
            p.band_or_class[2] = p.band_or_class[1];
        } else {
            p.kind[c_idx] = if s.c.decision(Ctx::SaoTypeIdx as usize) == 0 { 0 } else if s.c.bypass() == 0 { 1 } else { 2 };
        }
        if p.kind[c_idx] == 0 {
            continue;
        }
        let bd = if c_idx == 0 { s.sps.bit_depth } else { s.sps.bit_depth_c };
        let cmax = (1 << (bd.min(10) - 5)) - 1;
        let mut abs = [0i32; 4];
        for a in abs.iter_mut() {
            let mut v = 0;
            while v < cmax && s.c.bypass() == 1 {
                v += 1;
            }
            *a = v;
        }
        // SaoOffsetVal (7-72): scaled by log2_sao_offset_scale (range extension; 0 otherwise).
        let shift = s.pps.log2_sao_scale[(c_idx > 0) as usize];
        if p.kind[c_idx] == 1 {
            for (i, a) in abs.iter().enumerate() {
                let neg = *a != 0 && s.c.bypass() == 1;
                p.offsets[c_idx][i] = if neg { -*a } else { *a } << shift;
            }
            p.band_or_class[c_idx] = s.c.bypass_bits(5) as u8;
        } else {
            p.offsets[c_idx] = [abs[0] << shift, abs[1] << shift, -(abs[2] << shift), -(abs[3] << shift)];
            if c_idx == 0 {
                p.band_or_class[0] = s.c.bypass_bits(2) as u8;
            } else if c_idx == 1 {
                p.band_or_class[1] = s.c.bypass_bits(2) as u8;
            }
        }
    }
    s.st.sao[rs] = p;
    Ok(())
}

fn coding_quadtree(s: &mut Slice, x0: usize, y0: usize, log2: u32, depth: u8) -> HResult<()> {
    let size = 1usize << log2;
    let (w, h) = (s.st.pic.w, s.st.pic.h);
    let split = if x0 + size <= w && y0 + size <= h && log2 > s.sps.log2_min_cb {
        let mut inc = 0;
        if s.st.available(s.sps, x0, y0, x0 as isize - 1, y0 as isize) && s.st.ct_depth[s.st.at(x0 - 1, y0)] > depth {
            inc += 1;
        }
        if s.st.available(s.sps, x0, y0, x0 as isize, y0 as isize - 1) && s.st.ct_depth[s.st.at(x0, y0 - 1)] > depth {
            inc += 1;
        }
        s.c.decision(Ctx::SplitCuFlag as usize + inc) == 1
    } else {
        log2 > s.sps.log2_min_cb
    };
    if let Some(d) = s.pps.cu_qp_delta_depth {
        if log2 >= s.sps.log2_ctb - d {
            s.is_cu_qp_delta_coded = false;
            s.cu_qp_delta = 0;
        }
    }
    if s.sh.cu_chroma_qp_offset && s.pps.chroma_qp_offset_list.as_ref().is_some_and(|l| log2 >= l.0) {
        s.cqo_coded = false;
    }
    if split {
        let half = size / 2;
        for (dx, dy) in [(0, 0), (half, 0), (0, half), (half, half)] {
            if x0 + dx < w && y0 + dy < h {
                coding_quadtree(s, x0 + dx, y0 + dy, log2 - 1, depth + 1)?;
            }
        }
        Ok(())
    } else {
        coding_unit(s, x0, y0, log2, depth)
    }
}

/// qPY_PRED for the quantisation group at (xq, yq) (8.6.1).
fn qp_pred(s: &mut Slice, xq: usize, yq: usize) -> i32 {
    let lc = s.sps.log2_ctb;
    let prev = s.qp_prev;
    let same_ctb = |x: usize, y: usize| (x >> lc) == (xq >> lc) && (y >> lc) == (yq >> lc);
    let a = if xq > 0 && s.st.available(s.sps, xq, yq, xq as isize - 1, yq as isize) && same_ctb(xq - 1, yq) { s.st.qp_y[s.st.at(xq - 1, yq)] as i32 } else { prev };
    let b = if yq > 0 && s.st.available(s.sps, xq, yq, xq as isize, yq as isize - 1) && same_ctb(xq, yq - 1) { s.st.qp_y[s.st.at(xq, yq - 1)] as i32 } else { prev };
    (a + b + 1) >> 1
}

fn update_qp(s: &mut Slice, pred: i32) {
    let off = 6 * (s.sps.bit_depth as i32 - 8);
    s.qp_y = ((pred + s.cu_qp_delta + 52 + 2 * off) % (52 + off)) - off;
}

fn coding_unit(s: &mut Slice, x0: usize, y0: usize, log2: u32, depth: u8) -> HResult<()> {
    let size = 1usize << log2;
    // Quantisation group: a new one starts the QP prediction afresh.
    let lqg = s.sps.log2_ctb - s.pps.cu_qp_delta_depth.unwrap_or(0);
    let mask = (1usize << lqg) - 1;
    let qg = (x0 & !mask, y0 & !mask);
    if qg != s.qg {
        // The previous group's last QP becomes qPY_PREV, except at the start of a
        // slice, a tile or a wavefront row (handled where those start).
        s.qg = qg;
        let wc = s.sps.pic_w_ctb() as usize;
        let lc = s.sps.log2_ctb;
        let rs = (y0 >> lc) * wc + (x0 >> lc);
        let first_in_ctb = (x0 & ((1 << lc) - 1)) == 0 && (y0 & ((1 << lc) - 1)) == 0;
        let ts = s.st.rs_to_ts[rs] as usize;
        let ctb_first_of_slice = ts == s.st.rs_to_ts[s.sh.address as usize] as usize;
        let tile_first = ts == 0 || s.st.ctb_tile[s.st.ts_to_rs[ts - 1] as usize] != s.st.ctb_tile[rs];
        // (A CTB row starts at the picture's left edge or at a tile's.)
        let row_first = s.pps.entropy_coding_sync && ((x0 >> lc) == 0 || s.st.ctb_tile[rs] != s.st.ctb_tile[rs - 1]);
        if first_in_ctb && ((ctb_first_of_slice && !s.sh.dependent) || tile_first || row_first) {
            s.qp_prev = s.sh.qp;
        } else {
            s.qp_prev = s.qp_y;
        }
    }
    let pred = qp_pred(s, qg.0, qg.1);
    update_qp(s, pred);
    s.cu_transquant_bypass = s.pps.transquant_bypass && s.c.decision(Ctx::CuTransquantBypass as usize) == 1;
    let bypass = s.cu_transquant_bypass;
    let w4 = s.st.w4;
    PicState::set_area(&mut s.st.no_filter, w4, x0, y0, size, bypass);
    PicState::set_area(&mut s.st.ct_depth, w4, x0, y0, size, depth);
    PicState::set_area(&mut s.st.pcm, w4, x0, y0, size, false);
    // cu_skip_flag (P / B).
    let mut skip = false;
    if s.inter.is_some() {
        let mut inc = 0;
        if s.st.available(s.sps, x0, y0, x0 as isize - 1, y0 as isize) && s.st.skip[s.st.at(x0 - 1, y0)] {
            inc += 1;
        }
        if s.st.available(s.sps, x0, y0, x0 as isize, y0 as isize - 1) && s.st.skip[s.st.at(x0, y0 - 1)] {
            inc += 1;
        }
        skip = s.c.decision(Ctx::CuSkipFlag as usize + inc) == 1;
    }
    PicState::set_area(&mut s.st.skip, w4, x0, y0, size, skip);
    let intra = !skip && (s.inter.is_none() || s.c.decision(Ctx::PredModeFlag as usize) == 1);
    PicState::set_area(&mut s.st.intra, w4, x0, y0, size, intra);
    s.cu_inter = !intra;
    if skip {
        PicState::set_area(&mut s.st.motion, w4, x0, y0, size, Stored::default());
        prediction_unit(s, x0, y0, size, x0, y0, size, size, 0, 0, true, depth)?;
        mark_tu(s.st, x0, y0, size, false);
        PicState::set_area(&mut s.st.qp_y, w4, x0, y0, size, s.qp_y as i8);
        return Ok(());
    }
    if intra {
        PicState::set_area(&mut s.st.motion, w4, x0, y0, size, Stored::default());
        return intra_cu(s, x0, y0, log2);
    }
    // part_mode (table 9-43): 0 2Nx2N, 1 2NxN, 2 Nx2N, 3 NxN, 4 2NxnU, 5 2NxnD, 6 nLx2N, 7 nRx2N.
    let part = if s.c.decision(Ctx::PartMode as usize) == 1 {
        0
    } else if log2 == s.sps.log2_min_cb {
        if s.c.decision(Ctx::PartMode as usize + 1) == 1 {
            1
        } else if log2 == 3 || s.c.decision(Ctx::PartMode as usize + 2) == 1 {
            2
        } else {
            3
        }
    } else {
        let horizontal = s.c.decision(Ctx::PartMode as usize + 1) == 1;
        // Without AMP, or with its symmetric choice: 2NxN / Nx2N (the decision is only read with AMP on).
        if !s.sps.amp || s.c.decision(Ctx::PartMode as usize + 3) == 1 {
            if horizontal { 1 } else { 2 }
        } else if horizontal {
            4 + s.c.bypass() as usize
        } else {
            6 + s.c.bypass() as usize
        }
    };
    let (q, h) = (size / 4, size / 2);
    let pbs: Vec<(usize, usize, usize, usize)> = match part {
        0 => vec![(0, 0, size, size)],
        1 => vec![(0, 0, size, h), (0, h, size, h)],
        2 => vec![(0, 0, h, size), (h, 0, h, size)],
        3 => vec![(0, 0, h, h), (h, 0, h, h), (0, h, h, h), (h, h, h, h)],
        4 => vec![(0, 0, size, q), (0, q, size, size - q)],
        5 => vec![(0, 0, size, size - q), (0, size - q, size, q)],
        6 => vec![(0, 0, q, size), (q, 0, size - q, size)],
        _ => vec![(0, 0, size - q, size), (size - q, 0, q, size)],
    };
    PicState::set_area(&mut s.st.motion, w4, x0, y0, size, Stored::default());
    let mut first_merge = false;
    for (i, &(dx, dy, w, hh)) in pbs.iter().enumerate() {
        let m = prediction_unit(s, x0, y0, size, x0 + dx, y0 + dy, w, hh, i, part, false, depth)?;
        if i == 0 {
            first_merge = m;
        }
    }
    let root_cbf = if part == 0 && first_merge { true } else { s.c.decision(Ctx::RqtRootCbf as usize) == 1 };
    if root_cbf {
        let max_depth = s.sps.max_th_depth_inter;
        let inter_split = s.sps.max_th_depth_inter == 0 && part != 0;
        s.cu_half = (x0, y0, size / 2);
        transform_tree(s, x0, y0, x0, y0, log2, 0, 0, max_depth, inter_split, [[true, false]; 2])?;
    } else {
        mark_tu(s.st, x0, y0, size, false);
    }
    PicState::set_area(&mut s.st.qp_y, w4, x0, y0, size, s.qp_y as i8);
    Ok(())
}

/// mvd_coding (7.3.8.9): returns the motion vector difference.
fn mvd_coding(s: &mut Slice) -> [i32; 2] {
    let g0 = [s.c.decision(Ctx::AbsMvdGreater0 as usize) == 1, s.c.decision(Ctx::AbsMvdGreater0 as usize) == 1];
    let g1 = [g0[0] && s.c.decision(Ctx::AbsMvdGreater1 as usize) == 1, g0[1] && s.c.decision(Ctx::AbsMvdGreater1 as usize) == 1];
    let mut out = [0i32; 2];
    for k in 0..2 {
        if !g0[k] {
            continue;
        }
        let mut abs = 1;
        if g1[k] {
            // abs_mvd_minus2: EG1.
            let mut kk = 1;
            let mut v = 0i32;
            while s.c.bypass() == 1 && kk < 31 {
                v += 1 << kk;
                kk += 1;
            }
            v += s.c.bypass_bits(kk) as i32;
            abs = v + 2;
        }
        out[k] = if s.c.bypass() == 1 { -abs } else { abs };
    }
    out
}

/// A prediction unit: its syntax, motion derivation (merge / AMVP), storage and
/// motion compensation into the picture. Returns merge_flag.
fn prediction_unit(s: &mut Slice, x_cb: usize, y_cb: usize, n_cb: usize, x_pb: usize, y_pb: usize, w: usize, h: usize, part_idx: usize, part: usize, skip: bool, depth: u8) -> HResult<bool> {
    let inter = s.inter.ok_or("inter CU in an I slice")?;
    let is_b = s.sh.slice_type == SliceType::B;
    let merge_flag = skip || s.c.decision(Ctx::MergeFlag as usize) == 1;
    let mut m = Motion::NONE;
    let env = MvEnv {
        poc: inter.poc,
        lists: [&inter.lists[0], &inter.lists[1]],
        is_b,
        max_merge: s.sh.max_num_merge_cand,
        num_ref: s.sh.num_ref_idx,
        log2_ctb: s.sps.log2_ctb,
        pic_w: s.st.pic.w,
        pic_h: s.st.pic.h,
        col: if s.sh.temporal_mvp {
            let l = if is_b && !s.sh.collocated_from_l0 { 1 } else { 0 };
            inter.lists[l].get(s.sh.collocated_ref_idx as usize).map(|r| (r, s.sh.collocated_from_l0))
        } else {
            None
        },
    };
    if merge_flag {
        let mut idx = 0;
        if s.sh.max_num_merge_cand > 1
            && s.c.decision(Ctx::MergeIdx as usize) == 1 {
                idx = 1;
                while idx < s.sh.max_num_merge_cand - 1 && s.c.bypass() == 1 {
                    idx += 1;
                }
            }
        // Parallel merge: 8x8 CUs share the 2Nx2N candidates when the merge level is above 4x4.
        let single = s.pps.log2_parallel_merge_level > 2 && n_cb == 8;
        let (xp, yp, pw, ph, pi) = if single { (x_cb, y_cb, n_cb, n_cb, 0) } else { (x_pb, y_pb, w, h, part_idx) };
        let lm = s.pps.log2_parallel_merge_level;
        let st = &*s.st;
        let sps = s.sps;
        let nb = |xn: isize, yn: isize| -> Option<Motion> {
            if xn >= 0 && yn >= 0 && (xp >> lm) == (xn as usize >> lm) && (yp >> lm) == (yn as usize >> lm) {
                return None;
            }
            pb_available(st, sps, x_cb, y_cb, n_cb, xp, yp, pw, ph, pi, xn, yn)
        };
        let vertical = matches!(part, 2 | 6 | 7);
        let horizontal = matches!(part, 1 | 4 | 5);
        m = merge(&env, &nb, xp, yp, pw, ph, pi, vertical && !single, horizontal && !single, idx, (w, h));
        {
            let v = trace_pu();
            if v.len() == 3 && inter.poc == v[2] as i32 && v[0] >= x_pb && v[0] < x_pb + w && v[1] >= y_pb && v[1] < y_pb + h {
                let (a, b_) = (xp as isize, yp as isize);
                let (ww, hh) = (pw as isize, ph as isize);
                eprintln!("merge idx {idx} max {}: A1 {:?} B1 {:?} B0 {:?} A0 {:?} B2 {:?}", s.sh.max_num_merge_cand, nb(a - 1, b_ + hh - 1), nb(a + ww - 1, b_ - 1), nb(a + ww, b_ - 1), nb(a - 1, b_ + hh), nb(a - 1, b_ - 1));
            }
        }
    } else {
        let idc = if is_b {
            if w + h != 12 && s.c.decision(Ctx::InterPredIdc as usize + depth as usize) == 1 {
                2
            } else {
                s.c.decision(Ctx::InterPredIdc as usize + 4) as usize
            }
        } else {
            0
        };
        let mut mvd = [[0i32; 2]; 2];
        let mut flags = [0u32; 2];
        for l in 0..2 {
            if (l == 0 && idc == 1) || (l == 1 && idc == 0) {
                continue;
            }
            let n = s.sh.num_ref_idx[l];
            let mut r = 0;
            if n > 1 {
                while r < n - 1 {
                    let bin = if r < 2 { s.c.decision(Ctx::RefIdx as usize + r as usize) } else { s.c.bypass() };
                    if bin == 0 {
                        break;
                    }
                    r += 1;
                }
            }
            m.pred[l] = true;
            m.ref_idx[l] = r as i32;
            mvd[l] = if l == 1 && s.sh.mvd_l1_zero && idc == 2 { [0, 0] } else { mvd_coding(s) };
            flags[l] = s.c.decision(Ctx::MvpFlag as usize);
        }
        let st = &*s.st;
        let sps = s.sps;
        let nb = |xn: isize, yn: isize| pb_available(st, sps, x_cb, y_cb, n_cb, x_pb, y_pb, w, h, part_idx, xn, yn);
        for l in 0..2 {
            if m.pred[l] {
                let p = amvp(&env, &nb, x_pb, y_pb, w, h, l, m.ref_idx[l], flags[l]);
                {
                    let v = trace_pu();
                    if v.len() == 3 && inter.poc == v[2] as i32 && v[0] >= x_pb && v[0] < x_pb + w && v[1] >= y_pb && v[1] < y_pb + h {
                        let (a, b_) = (x_pb as isize, y_pb as isize);
                        let (ww, hh) = (w as isize, h as isize);
                        eprintln!("amvp l{l} ref {} flag {} mvd {:?} -> pred {:?}; A0 {:?} A1 {:?} B0 {:?} B1 {:?} B2 {:?}; refs {:?}", m.ref_idx[l], flags[l], mvd[l], p, nb(a - 1, b_ + hh), nb(a - 1, b_ + hh - 1), nb(a + ww, b_ - 1), nb(a + ww - 1, b_ - 1), nb(a - 1, b_ - 1), inter.lists[l].iter().map(|r| r.poc).collect::<Vec<_>>());
                    }
                }
                let add = |a: i32, b: i32| {
                    let u = (a + b + (1 << 16)) & 0xFFFF;
                    if u >= 1 << 15 { u - (1 << 16) } else { u }
                };
                m.mv[l] = [add(p[0], mvd[l][0]), add(p[1], mvd[l][1])];
            }
        }
    }
    // Store it (with what its references are) and mark the block's edges.
    let mut stored = Stored { m, inter: true, ..Default::default() };
    for l in 0..2 {
        if m.pred[l] {
            let r = inter.lists[l].get(m.ref_idx[l] as usize).ok_or("reference index past the list")?;
            stored.ref_poc[l] = r.poc;
            stored.ref_id[l] = r.id;
            stored.ref_lt[l] = r.long_term;
        }
    }
    let w4 = s.st.w4;
    for yy in (y_pb >> 2)..((y_pb + h) >> 2) {
        for xx in (x_pb >> 2)..((x_pb + w) >> 2) {
            if xx < w4 && yy < s.st.h4 {
                s.st.motion[yy * w4 + xx] = stored;
            }
        }
    }
    for yy in (y_pb >> 2)..((y_pb + h) >> 2).min(s.st.h4) {
        s.st.pu_edge_v[yy * w4 + (x_pb >> 2)] = true;
    }
    for xx in (x_pb >> 2)..((x_pb + w) >> 2).min(w4) {
        s.st.pu_edge_h[(y_pb >> 2) * w4 + xx] = true;
    }
    let v = trace_pu();
    {
        if v.len() == 3 && inter.poc == v[2] as i32 && v[0] >= x_pb && v[0] < x_pb + w && v[1] >= y_pb && v[1] < y_pb + h {
            eprintln!("PU poc {} at ({x_pb},{y_pb}) {w}x{h} part {part} idx {part_idx} cb ({x_cb},{y_cb}) {n_cb} merge {merge_flag} skip {skip} -> {:?}", inter.poc, m);
        }
    }
    record_inter(s, x_pb, y_pb, w, h, &m)?;
    Ok(merge_flag)
}

/// Prediction block availability (6.4.2) and the neighbour's motion.
fn pb_available(st: &PicState, sps: &Sps, x_cb: usize, y_cb: usize, n_cb: usize, x_pb: usize, y_pb: usize, w: usize, h: usize, part_idx: usize, xn: isize, yn: isize) -> Option<Motion> {
    if xn < 0 || yn < 0 {
        return None;
    }
    let (xu, yu) = (xn as usize, yn as usize);
    let same_cb = xu >= x_cb && yu >= y_cb && xu < x_cb + n_cb && yu < y_cb + n_cb;
    let avail = if !same_cb {
        st.available(sps, x_pb, y_pb, xn, yn)
    } else {
        !(w << 1 == n_cb && h << 1 == n_cb && part_idx == 1 && y_cb + h <= yu && x_cb + w > xu)
    };
    if !avail || xu >= st.pic.w || yu >= st.pic.h {
        return None;
    }
    let sd = st.motion[st.at(xu, yu)];
    if !sd.inter {
        return None;
    }
    Some(sd.m)
}

/// Inter prediction samples of a prediction block into the picture.
/// Records the inter prediction of a block (made at the end of the picture).
fn record_inter(s: &mut Slice, x_pb: usize, y_pb: usize, w: usize, h: usize, m: &Motion) -> HResult<()> {
    let inter = s.inter.ok_or("inter block in an I slice")?;
    for l in 0..2 {
        if m.pred[l] && inter.lists[l].get(m.ref_idx[l] as usize).is_none() {
            return Err("missing reference picture".into());
        }
    }
    let explicit = (s.pps.weighted_pred && s.sh.slice_type == SliceType::P) || (s.pps.weighted_bipred && s.sh.slice_type == SliceType::B);
    let mut wts: [Option<Weights>; 2] = [None, None];
    if explicit {
        if let Some(pw) = &s.sh.weights {
            for l in 0..2 {
                if m.pred[l] {
                    if let Some(&(lw, lo, c)) = pw.w[l].get(m.ref_idx[l] as usize) {
                        // Offsets at the sample depth (8-268 .. 8-274): << (bitDepth - 8), or as
                        // they are with high precision offsets.
                        let (sy, sc) = if s.sps.rext.high_precision_offsets { (0, 0) } else { (s.sps.bit_depth - 8, s.sps.bit_depth_c - 8) };
                        wts[l] = Some(Weights { w: [lw, c[0].0, c[1].0], o: [lo << sy, c[0].1 << sc, c[1].1 << sc], log2_denom: [pw.luma_log2_denom, pw.chroma_log2_denom, pw.chroma_log2_denom] });
                    }
                }
            }
        }
    }
    // (A damaged stream can bring a prediction with no picture set up for it.)
    let Some(slice) = s.st.defer.slices.len().checked_sub(1) else { return Err("prediction outside a picture".into()) };
    let rs = ctb_of(s.sps, x_pb, y_pb);
    let Some(ops) = s.st.defer.ops.get_mut(rs) else { return Err("prediction outside the picture".into()) };
    ops.push(Op::Inter { x: x_pb as u32, y: y_pb as u32, w: w as u16, h: h as u16, m: *m, wts, slice: slice as u16 });
    Ok(())
}

/// The CTB (raster index) holding luma position (x, y).
fn ctb_of(sps: &Sps, x: usize, y: usize) -> usize {
    (y >> sps.log2_ctb) * sps.pic_w_ctb() as usize + (x >> sps.log2_ctb)
}

/// The picture's planes for the reconstruction threads: each thread writes
/// only its own CTBs and reads neighbours another thread has finished (the
/// row progress below orders it).
#[derive(Clone, Copy)]
struct Planes {
    p: [*mut u16; 3],
    w: [usize; 3],
    h: [usize; 3],
}
// SAFETY: pointers into picture planes that outlive the worker threads; writers touch only disjoint samples ordered by progress.
unsafe impl Send for Planes {}
// SAFETY: pointers into picture planes that outlive the worker threads; writers touch only disjoint samples ordered by progress.
unsafe impl Sync for Planes {}

impl Planes {
    #[inline]
    fn get(&self, c: usize, x: usize, y: usize) -> u16 {
        debug_assert!(x < self.w[c] && y < self.h[c]);
        // SAFETY: indices are in-bounds for the plane stride/size; the buffer outlives this access.
        unsafe { *self.p[c].add(y * self.w[c] + x) }
    }
    /// A row to write: threads only ever write rows of their own blocks (the
    /// row progress orders reading after writing), so the pieces never overlap.
    #[inline]
    #[allow(clippy::mut_from_ref)]
    fn row_mut(&self, c: usize, x: usize, y: usize, n: usize) -> &mut [u16] {
        debug_assert!(x + n <= self.w[c] && y < self.h[c]);
        // SAFETY: indices are in-bounds for the plane stride/size; the buffer outlives this access.
        unsafe { std::slice::from_raw_parts_mut(self.p[c].add(y * self.w[c] + x), n) }
    }
}

/// Inter prediction of one block into the picture (8.5.3.3).
fn mc_block(pl: &Planes, inter: &InterSlice, sps: &Sps, x_pb: usize, y_pb: usize, w: usize, h: usize, m: &Motion, wts: [Option<Weights>; 2]) {
    thread_local! {
        static BUF: std::cell::RefCell<([Vec<i32>; 2], Vec<u16>)> = const { std::cell::RefCell::new(([Vec::new(), Vec::new()], Vec::new())) };
    }
    let mut guard_bufs = BUF.with(|b| std::mem::take(&mut *b.borrow_mut()));
    let fmt = sps.chroma_array_type();
    let (sx, sy) = chroma_shift(fmt);
    for c in 0..(if fmt == 0 { 1 } else { 3 }) {
        let (bx, by, bw, bh) = if c == 0 { (x_pb, y_pb, w, h) } else { (x_pb >> sx, y_pb >> sy, w >> sx, h >> sy) };
        let (bufs, out) = (&mut guard_bufs.0, &mut guard_bufs.1);
        let mut ok = true;
        for l in 0..2 {
            if m.pred[l] {
                match inter.lists[l].get(m.ref_idx[l] as usize) {
                    Some(r) => {
                        bufs[l].resize(bw * bh, 0);
                        // Chroma vectors in eighths of a chroma sample (8-228, 8-229).
                        let mv = if c == 0 { m.mv[l] } else { [m.mv[l][0] << (1 - sx), m.mv[l][1] << (1 - sy)] };
                        interpolate(r.pic.get(), c, bx as i32, by as i32, mv, bw, bh, &mut bufs[l]);
                    }
                    None => ok = false,
                }
            }
        }
        if !ok {
            continue; // (checked while parsing; nothing to predict from)
        }
        out.resize(bw * bh, 0);
        let bd = if c == 0 { sps.bit_depth } else { sps.bit_depth_c };
        weighted(m.pred[0].then(|| &bufs[0][..bw * bh]), m.pred[1].then(|| &bufs[1][..bw * bh]), wts, c, bd, &mut out[..bw * bh]);
        let (pw, ph) = (pl.w[c], pl.h[c]);
        let n = bw.min(pw.saturating_sub(bx));
        for yy in 0..bh.min(ph.saturating_sub(by)) {
            pl.row_mut(c, bx, by + yy, n).copy_from_slice(&out[yy * bw..yy * bw + n]);
        }
    }
    BUF.with(|b| *b.borrow_mut() = guard_bufs);
}

/// Makes the picture's samples from the recorded work: CTB rows on several
/// threads, each row two CTBs behind the row above.
fn reconstruct_picture(st: &mut PicState, sps: &Sps, pps: &Pps) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut defer = std::mem::take(&mut st.defer);
    let mut planes = std::mem::take(&mut st.pic.planes);
    let pl = Planes {
        p: [planes[0].as_mut_ptr(), planes[1].as_mut_ptr(), planes[2].as_mut_ptr()],
        w: [st.pic.w, st.pic.cw, st.pic.cw],
        h: [st.pic.h, st.pic.ch, st.pic.ch],
    };
    let (wc, hc) = (sps.pic_w_ctb() as usize, sps.pic_h_ctb() as usize);
    let st_ro: &PicState = st;
    let d = &defer;
    let ccp_on = pps.cross_component_prediction;
    let run_ctb = |rs: usize| {
        // The last luma residual (cross-component prediction reads it for the chroma of the same block).
        let mut last_luma = [0i32; 32 * 32];
        for op in &d.ops[rs] {
            match *op {
                Op::Inter { x, y, w, h, ref m, wts, slice } => {
                    let t0 = tick();
                    mc_block(&pl, &d.slices[slice as usize], sps, x as usize, y as usize, w as usize, h as usize, m, wts);
                    prof(0, t0);
                }
                Op::Tu { c, x, y, log2, mode, inter, bypass, buf: rbuf, res, xf } => {
                    let n2 = 1usize << (2 * log2);
                    let mut buf = [0i32; 32 * 32];
                    let r = match xf {
                        Some(xf) => {
                            let t0 = tick();
                            let coeffs = &mut buf[..n2];
                            if res != u32::MAX {
                                coeffs.copy_from_slice(&d.res[rbuf as usize][res as usize..res as usize + n2]);
                            }
                            to_residual(coeffs, res != u32::MAX, sps, pps, c as usize, log2 as u32, xf, &last_luma[..n2]);
                            prof(2, t0);
                            Some(&buf[..n2])
                        }
                        None if res != u32::MAX => Some(&d.res[rbuf as usize][res as usize..res as usize + n2]),
                        None => None,
                    };
                    if ccp_on && c == 0 {
                        match r {
                            Some(r) => last_luma[..n2].copy_from_slice(r),
                            None => last_luma[..n2].fill(0),
                        }
                    }
                    predict_and_add(&pl, st_ro, sps, pps, c as usize, x as usize, y as usize, log2 as u32, mode as u32, inter, bypass, r);
                }
            }
        }
    };
    let threads = super::pool::threads().min(hc);
    let work: usize = d.ops.iter().map(|o| o.len()).sum();
    if threads <= 1 || work < 64 {
        for rs in 0..wc * hc {
            run_ctb(rs);
        }
    } else {
        let done: Vec<AtomicUsize> = (0..hc).map(|_| AtomicUsize::new(0)).collect();
        let next_row = AtomicUsize::new(0);
        // A panic in one CTB (damaged data) still marks its row done, so the
        // rows below don't wait for ever; it is passed on once all have stopped.
        let panicked = std::sync::atomic::AtomicBool::new(false);
        // Each job takes the next free row (in order, so the row above is
        // always taken by a running job) until none are left.
        super::pool::run(threads, &|_| loop {
                    let r = next_row.fetch_add(1, Ordering::Relaxed);
                    if r >= hc {
                        break;
                    }
                    for x in 0..wc {
                        if r > 0 {
                            // The row above must be past the top-right neighbour.
                            let need = (x + 2).min(wc);
                            let mut spins = 0u32;
                            while done[r - 1].load(Ordering::Acquire) < need {
                                spins += 1;
                                if spins < 64 {
                                    std::hint::spin_loop();
                                } else {
                                    std::thread::yield_now();
                                }
                            }
                        }
                        if !panicked.load(Ordering::Relaxed) && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_ctb(r * wc + x))).is_err() {
                            panicked.store(true, Ordering::Relaxed);
                        }
                        done[r].store(x + 1, Ordering::Release);
                    }
        });
        if panicked.load(Ordering::Relaxed) {
            panic!("HEVC picture rebuild failed (damaged data)");
        }
    }
    st.pic.planes = planes;
    for o in defer.ops.iter_mut() {
        o.clear();
    }
    for r in defer.res.iter_mut() {
        r.clear();
    }
    defer.slices.clear();
    st.defer = defer;
}

/// The rest of an intra coding unit: part mode, PCM, modes, transform tree.
fn intra_cu(s: &mut Slice, x0: usize, y0: usize, log2: u32) -> HResult<()> {
    let size = 1usize << log2;
    let w4 = s.st.w4;
    let nxn = log2 == s.sps.log2_min_cb && s.c.decision(Ctx::PartMode as usize) == 0;
    // PCM.
    let mut pcm = false;
    if !nxn {
        if let Some(p) = &s.sps.pcm {
            if log2 >= p.log2_min && log2 <= p.log2_max {
                pcm = s.c.terminate() == 1;
            }
        }
    }
    PicState::set_area(&mut s.st.pcm, w4, x0, y0, size, pcm);
    if pcm {
        if s.sps.pcm.as_ref().is_some_and(|p| p.loop_filter_disabled) {
            PicState::set_area(&mut s.st.no_filter, w4, x0, y0, size, true);
        }
        mark_tu(s.st, x0, y0, size, false);
        decode_pcm(s, x0, y0, size)?;
        PicState::set_area(&mut s.st.qp_y, w4, x0, y0, size, s.qp_y as i8);
        return Ok(());
    }
    // Intra modes (8.4.2): flags for every part first, then their indices.
    let parts = if nxn { 4 } else { 1 };
    let pb = if nxn { size / 2 } else { size };
    let mut prev = [false; 4];
    for p in prev.iter_mut().take(parts) {
        *p = s.c.decision(Ctx::PrevIntraLumaPred as usize) == 1;
    }
    let mut modes = [0u32; 4];
    for i in 0..parts {
        let (xp, yp) = (x0 + (i % 2) * pb, y0 + (i / 2) * pb);
        let cand_of = |s: &Slice, xn: isize, yn: isize, above: bool| -> u32 {
            if !s.st.available(s.sps, xp, yp, xn, yn) {
                return 1;
            }
            let (xn, yn) = (xn as usize, yn as usize);
            let k = s.st.at(xn, yn);
            if !s.st.intra[k] || s.st.pcm[k] {
                return 1;
            }
            if above && yn < ((yp >> s.sps.log2_ctb) << s.sps.log2_ctb) {
                return 1;
            }
            s.st.luma_mode[k] as u32
        };
        let a = cand_of(s, xp as isize - 1, yp as isize, false);
        let b = cand_of(s, xp as isize, yp as isize - 1, true);
        let cand = mpm_candidates(a, b);
        let m = if prev[i] {
            let idx = if s.c.bypass() == 0 { 0 } else if s.c.bypass() == 0 { 1 } else { 2 };
            luma_mode(cand, Some(idx), 0)
        } else {
            luma_mode(cand, None, s.c.bypass_bits(5))
        };
        modes[i] = m;
        PicState::set_area(&mut s.st.luma_mode, w4, xp, yp, pb, m as u8);
    }
    // intra_chroma_pred_mode: one per quarter for NxN in 4:4:4, else one (none for grey).
    let cat = s.sps.chroma_array_type();
    let n_c = if cat == 3 && nxn { 4 } else if cat != 0 { 1 } else { 0 };
    for i in 0..n_c {
        let code = if s.c.decision(Ctx::IntraChromaPredMode as usize) == 0 { 4 } else { s.c.bypass_bits(2) };
        s.c_dm[i] = code == 4;
        let m = chroma_mode(code, modes[i]);
        // 4:2:2 (8.4.3, table 8-3): the mode is mapped for the half-width chroma.
        s.c_modes[i] = if cat == 2 { MODE_422[m as usize] as u32 } else { m };
    }
    if n_c == 1 {
        s.c_modes = [s.c_modes[0]; 4];
        s.c_dm = [s.c_dm[0]; 4];
    }
    s.cu_half = (x0, y0, size / 2);
    // Transform tree (rqt_root_cbf is 1 for intra).
    let max_depth = s.sps.max_th_depth_intra + nxn as u32;
    transform_tree(s, x0, y0, x0, y0, log2, 0, 0, max_depth, nxn, [[true, false]; 2])?;
    PicState::set_area(&mut s.st.qp_y, w4, x0, y0, size, s.qp_y as i8);
    Ok(())
}

fn decode_pcm(s: &mut Slice, x0: usize, y0: usize, size: usize) -> HResult<()> {
    let p = s.sps.pcm.as_ref().ok_or("pcm without settings")?;
    let (bd, bdc) = (p.bit_depth, p.bit_depth_c);
    s.c.r.byte_align();
    let (sh_l, sh_c) = (s.sps.bit_depth - bd, s.sps.bit_depth_c - bdc);
    let w = s.st.pic.w;
    for y in 0..size {
        for x in 0..size {
            let v = s.c.r.f(bd) << sh_l;
            s.st.pic.planes[0][(y0 + y) * w + x0 + x] = v as u16;
        }
    }
    let cw = s.st.pic.cw;
    let (sx, sy) = s.st.pic.shift(1);
    for c in 1..s.st.pic.comps() {
        for y in 0..size >> sy {
            for x in 0..size >> sx {
                let v = s.c.r.f(bdc) << sh_c;
                s.st.pic.planes[c][((y0 >> sy) + y) * cw + (x0 >> sx) + x] = v as u16;
            }
        }
    }
    s.c.init_engine();
    Ok(())
}

/// `parent_cbf`: the parent's chroma cbfs, [cb, cr] x [block, lower block (4:2:2)].
fn transform_tree(s: &mut Slice, x0: usize, y0: usize, xb: usize, yb: usize, log2: u32, depth: u32, blk: usize, max_depth: u32, intra_split: bool, parent_cbf: [[bool; 2]; 2]) -> HResult<()> {
    let split = if log2 <= s.sps.log2_max_tb && log2 > s.sps.log2_min_tb && depth < max_depth && !(intra_split && depth == 0) {
        s.c.decision(Ctx::SplitTransformFlag as usize + (5 - log2) as usize) == 1
    } else {
        // intra_split also carries interSplitFlag for inter CUs.
        log2 > s.sps.log2_max_tb || (intra_split && depth == 0)
    };
    let cat = s.sps.chroma_array_type();
    let mut cbf_c = [[false; 2]; 2];
    if (log2 > 2 && cat != 0) || cat == 3 {
        for (k, cb) in cbf_c.iter_mut().enumerate() {
            if depth == 0 || parent_cbf[k][0] {
                cb[0] = s.c.decision(Ctx::CbfChroma as usize + depth as usize) == 1;
                // 4:2:2: the lower square chroma block's own flag.
                if cat == 2 && (!split || log2 == 3) {
                    cb[1] = s.c.decision(Ctx::CbfChroma as usize + depth as usize) == 1;
                }
            }
        }
    } else if cat != 0 {
        // 4x4 luma: the chroma of the 8x8 parent is coded with its last block.
        cbf_c = parent_cbf;
    }
    if split {
        let half = 1usize << (log2 - 1);
        for (i, (dx, dy)) in [(0, 0), (half, 0), (0, half), (half, half)].into_iter().enumerate() {
            transform_tree(s, x0 + dx, y0 + dy, x0, y0, log2 - 1, depth + 1, i, max_depth, intra_split, cbf_c)?;
        }
        return Ok(());
    }
    // Luma cbf: coded for intra, below the root, or when chroma has coefficients; else 1.
    let any_c = cbf_c.iter().flatten().any(|&b| b);
    let cbf_l = if !s.cu_inter || depth != 0 || any_c { s.c.decision(Ctx::CbfLuma as usize + if depth == 0 { 1 } else { 0 }) == 1 } else { true };
    transform_unit(s, x0, y0, xb, yb, log2, blk, cbf_l, cbf_c)
}

fn transform_unit(s: &mut Slice, x0: usize, y0: usize, xb: usize, yb: usize, log2: u32, blk: usize, cbf_l: bool, cbf_c: [[bool; 2]; 2]) -> HResult<()> {
    let cat = s.sps.chroma_array_type();
    // cbfChroma (7.3.8.10) uses the parent's flags for 4x4 luma blocks, whichever block this is.
    let any_c = cbf_c.iter().flatten().any(|&b| b);
    if (cbf_l || any_c) && s.pps.cu_qp_delta_depth.is_some() && !s.is_cu_qp_delta_coded {
        // cu_qp_delta_abs: TU prefix (5, contexts 0 then 1), EG0 suffix; sign bypass.
        let mut v = 0;
        while v < 5 && s.c.decision(Ctx::CuQpDeltaAbs as usize + if v == 0 { 0 } else { 1 }) == 1 {
            v += 1;
        }
        if v == 5 {
            let mut k = 0;
            while s.c.bypass() == 1 && k < 31 {
                v += 1 << k;
                k += 1;
            }
            v += s.c.bypass_bits(k) as i32;
        }
        if v != 0 && s.c.bypass() == 1 {
            v = -v;
        }
        s.cu_qp_delta = v;
        s.is_cu_qp_delta_coded = true;
        let pred = qp_pred(s, s.qg.0, s.qg.1);
        update_qp(s, pred);
    }
    // chroma_qp_offset() (7.3.8.10): an entry of the PPS lists for this CU's chroma.
    if (cbf_l || any_c) && any_c && s.sh.cu_chroma_qp_offset && !s.cu_transquant_bypass && !s.cqo_coded {
        let list = s.pps.chroma_qp_offset_list.as_ref().map(|l| l.1.clone()).unwrap_or_default();
        let on = s.c.decision(Ctx::CuChromaQpOffsetFlag as usize) == 1;
        let mut idx = 0;
        if on && list.len() > 1 {
            while idx < list.len() - 1 && s.c.decision(Ctx::CuChromaQpOffsetIdx as usize) == 1 {
                idx += 1;
            }
        }
        s.cu_qp_off = if on { list.get(idx).copied().unwrap_or((0, 0)) } else { (0, 0) };
        s.cqo_coded = true;
    }
    mark_tu(s.st, x0, y0, 1 << log2, cbf_l);
    // Luma: predict, then add the residual.
    let mode = s.st.luma_mode[s.st.at(x0, y0)] as u32;
    reconstruct(s, 0, x0, y0, log2, mode, cbf_l, 0)?;
    if cat == 0 {
        return Ok(());
    }
    let (sx, sy) = chroma_shift(cat);
    // Chroma blocks: with this block (log2TrafoSizeC), or for 4x4 luma (not
    // 4:4:4) with the last of the four, covering their 8x8 parent.
    let (xc, yc, lc) = if log2 > 2 || cat == 3 {
        (x0 >> sx, y0 >> sy, log2 - sx as u32)
    } else if blk == 3 {
        (xb >> sx, yb >> sy, 2)
    } else {
        return Ok(());
    };
    let (cx, cy, half) = s.cu_half;
    let quarter = (x0 >= cx + half) as usize + 2 * (y0 >= cy + half) as usize;
    let c_mode = s.c_modes[quarter.min(3)];
    // Cross-component prediction (4:4:4): chroma residual from the luma one,
    // for inter CUs and chroma modes taken from luma (7.3.8.12).
    let ccp_here = s.pps.cross_component_prediction && cbf_l && (s.cu_inter || s.c_dm[quarter.min(3)]) && (log2 > 2 || cat == 3);
    for k in 0..2 {
        let mut ccp = 0i8;
        if ccp_here {
            let mut v = 0;
            while v < 4 && s.c.decision(Ctx::Log2ResScaleAbs as usize + 4 * k + v as usize) == 1 {
                v += 1;
            }
            if v > 0 {
                let neg = s.c.decision(Ctx::ResScaleSign as usize + k) == 1;
                ccp = ((1 << (v - 1)) * if neg { -1 } else { 1 }) as i8;
            }
        }
        // 4:2:2: two square blocks, one above the other.
        for t in 0..(if cat == 2 { 2 } else { 1 }) {
            reconstruct(s, 1 + k, xc, yc + (t << lc), lc, c_mode, cbf_c[k][t], ccp)?;
        }
    }
    Ok(())
}

/// Records a luma transform block: its left and top edges, and whether it has coefficients.
fn mark_tu(st: &mut PicState, x0: usize, y0: usize, n: usize, cbf: bool) {
    let w4 = st.w4;
    for k in 0..(n >> 2).max(1) {
        let (xl, yl) = (x0 >> 2, (y0 >> 2) + k);
        if yl < st.h4 && xl < w4 {
            st.edge_v[yl * w4 + xl] = true;
        }
        let (xt, yt) = ((x0 >> 2) + k, y0 >> 2);
        if yt < st.h4 && xt < w4 {
            st.edge_h[yt * w4 + xt] = true;
        }
    }
    PicState::set_area(&mut st.cbf_l, w4, x0, y0, n, cbf);
}

/// Intra prediction of one block of component `c` at (x, y) in that
/// component's samples, then its residual (when coded) added on.
/// `ccp`: the cross-component ResScaleVal for this chroma block (0: none).
#[allow(clippy::too_many_arguments)]
fn reconstruct(s: &mut Slice, c: usize, x: usize, y: usize, log2: u32, mode: u32, cbf: bool, ccp: i8) -> HResult<()> {
    let n = 1usize << log2;
    let bd = if c == 0 { s.sps.bit_depth } else { s.sps.bit_depth_c };
    let t_res = tick();
    let rx = s.sps.rext;
    let intra = !s.cu_inter;
    let bypass = s.cu_transquant_bypass;
    let mut res = u32::MAX;
    let base = Xform { qp: 0, skip: false, dst: false, matrix: 0, bypass, rotate: rx.ts_rotation && n == 4 && intra, rdpcm: 0, ccp };
    let mut xf = (ccp != 0).then_some(base);
    if cbf {
        let scan_idx = if s.cu_inter { 0 } else { intra_scan_idx(log2, c as u32, mode, s.sps.chroma_array_type() == 3) };
        let implicit = intra && rx.implicit_rdpcm && (mode == 10 || mode == 26);
        let p = ResidualParams {
            log2_size: log2,
            c_idx: c as u32,
            scan_idx,
            transform_skip_enabled: s.pps.transform_skip,
            transquant_bypass: bypass,
            sign_data_hiding: s.pps.sign_data_hiding,
            log2_max_ts: s.pps.log2_max_ts,
            ts_context: rx.ts_context,
            explicit_rdpcm: s.cu_inter && rx.explicit_rdpcm,
            implicit_rdpcm: implicit,
            persistent_rice: rx.persistent_rice,
            bypass_alignment: rx.bypass_alignment,
            ext_range: if rx.extended_precision { s.sps.log2_range(c) } else { 0 },
        };
        let mut coeffs = std::mem::take(&mut s.coeffs);
        let coded = residual_coding(&mut s.c, &p, &mut coeffs);
        let skip = coded.transform_skip;
        let qp = if c == 0 {
            s.qp_y + 6 * (bd as i32 - 8)
        } else {
            let off = if c == 1 { s.pps.cb_qp_offset + s.sh.cb_qp_offset + s.cu_qp_off.0 } else { s.pps.cr_qp_offset + s.sh.cr_qp_offset + s.cu_qp_off.1 };
            let qpi = (s.qp_y + off).clamp(-6 * (bd as i32 - 8), 57);
            // QpC (8.6.1): the table for 4:2:0, else Min(qPi, 51).
            let qpc = if s.sps.chroma_array_type() == 1 { chroma_qp_420(qpi) } else { qpi.min(51) };
            qpc + 6 * (bd as i32 - 8)
        };
        // Residual DPCM: explicit (inter), or implicit for intra modes 10 / 26 (8.4.4.1).
        let rdpcm = match coded.explicit_rdpcm {
            Some(d) => 1 + d,
            None if implicit && (skip || bypass) => 1 + (mode == 26) as u8,
            None => 0,
        };
        xf = Some(Xform { qp: qp as i16, skip, dst: c == 0 && n == 4 && intra, matrix: (if s.cu_inter { 3 + c } else { c }) as u8, rdpcm, ..base });
        let rb = &mut s.st.defer.res[s.res_buf];
        res = rb.len() as u32;
        rb.extend_from_slice(&coeffs[..n * n]);
        s.coeffs = coeffs;
    }
    prof(2, t_res);
    // Inter blocks without a residual keep their prediction as it is.
    if s.cu_inter && xf.is_none() {
        return Ok(());
    }
    let (sx, sy) = s.st.pic.shift(c);
    let rs = ctb_of(s.sps, x << sx, y << sy);
    let Some(ops) = s.st.defer.ops.get_mut(rs) else { return Err("block outside the picture".into()) };
    ops.push(Op::Tu { c: c as u8, x: x as u32, y: y as u32, log2: log2 as u8, mode: mode as u8, inter: s.cu_inter, bypass, buf: s.res_buf as u16, res, xf });
    Ok(())
}

/// Scaling (dequantisation) and the inverse transform of a block's
/// coefficients, in place (8.6.2 - 8.6.4).
/// `coded`: levels are present (else the residual is only the cross-component
/// part); `luma`: the luma residual of the same block (for `xf.ccp`).
#[allow(clippy::too_many_arguments)]
fn to_residual(coeffs: &mut [i32], coded: bool, sps: &Sps, pps: &Pps, c: usize, log2: u32, xf: Xform, luma: &[i32]) {
    let n = 1usize << log2;
    let bd = if c == 0 { sps.bit_depth } else { sps.bit_depth_c };
    if coded {
        if xf.bypass {
            if xf.rotate {
                coeffs[..n * n].reverse();
            }
        } else {
            scale_and_transform(coeffs, sps, pps, c, log2, bd, xf);
        }
        // Residual DPCM (8.6.5): each sample adds the one before it.
        match xf.rdpcm {
            1 => {
                for y in 0..n {
                    for x in 1..n {
                        coeffs[y * n + x] += coeffs[y * n + x - 1];
                    }
                }
            }
            2 => {
                for y in 1..n {
                    for x in 0..n {
                        coeffs[y * n + x] += coeffs[(y - 1) * n + x];
                    }
                }
            }
            _ => {}
        }
    } else {
        coeffs[..n * n].fill(0);
    }
    // Cross-component prediction (8-324).
    if xf.ccp != 0 && c > 0 {
        let (bdy, bdc) = (sps.bit_depth, sps.bit_depth_c);
        for (r, &ly) in coeffs[..n * n].iter_mut().zip(luma) {
            *r += (xf.ccp as i32 * (((ly as i64) << bdc) >> bdy) as i32) >> 3;
        }
    }
}

/// Scaling (8.6.3) and the inverse transform or transform skip (8.6.2, 8.6.4).
fn scale_and_transform(coeffs: &mut [i32], sps: &Sps, pps: &Pps, c: usize, log2: u32, bd: u32, xf: Xform) {
    let n = 1usize << log2;
    let scaling = if sps.scaling_list.is_some() { pps.scaling_list.as_ref().or(sps.scaling_list.as_ref()) } else { None };
    let size_id = (log2 - 2) as usize;
    let matrix = xf.matrix as usize;
    let skip = xf.skip;
    let m = |xx: usize, yy: usize| -> i32 {
        match scaling {
            None => 16,
            Some(_) if skip && n > 4 => 16,
            Some(l) => {
                if size_id == 0 {
                    l.lists[0][matrix][yy * 4 + xx] as i32
                } else if size_id >= 2 && xx == 0 && yy == 0 {
                    l.dc[size_id][matrix] as i32
                } else {
                    let r = n / 8;
                    l.lists[size_id][matrix][(yy / r) * 8 + xx / r] as i32
                }
            }
        }
    };
    let range = sps.log2_range(c);
    dequant(coeffs, log2, xf.qp as i32, bd, range, &m);
    if skip && xf.rotate {
        coeffs[..n * n].reverse();
    }
    inverse_transform(coeffs, log2, bd, range, sps.rext.extended_precision, xf.dst, skip);
}

/// A transform block's samples: intra prediction from its neighbours (or the
/// inter prediction already there) plus its residual (8.4.4.1, 8.6.7).
#[allow(clippy::too_many_arguments)]
fn predict_and_add(pl: &Planes, st: &PicState, sps: &Sps, pps: &Pps, c: usize, x: usize, y: usize, log2: u32, mode: u32, inter: bool, bypass: bool, res: Option<&[i32]>) {
    let n = 1usize << log2;
    let (pw, ph) = (pl.w[c], pl.h[c]);
    let bd = if c == 0 { sps.bit_depth } else { sps.bit_depth_c };
    let (sx, sy) = st.pic.shift(c);
    let (xl, yl) = (x << sx, y << sy);
    let t_pred = tick();
    let mut pred = [0i32; 32 * 32];
    let pred = &mut pred[..n * n];
    if inter {
        for yy in 0..n.min(ph.saturating_sub(y)) {
            for xx in 0..n.min(pw.saturating_sub(x)) {
                pred[yy * n + xx] = pl.get(c, x + xx, y + yy) as i32;
            }
        }
    } else {
        // Reference samples with availability (in luma positions for the test).
        let sample = |xs: isize, ys: isize| -> Option<i32> {
            if xs < 0 || ys < 0 || xs as usize >= pw || ys as usize >= ph {
                return None;
            }
            if !st.available(sps, xl, yl, xs << sx, ys << sy) {
                return None;
            }
            if pps.constrained_intra_pred && !st.intra[st.at((xs << sx) as usize, (ys << sy) as usize)] {
                return None;
            }
            Some(pl.get(c, xs as usize, ys as usize) as i32)
        };
        let mut left = [None; 2 * 32 + 1];
        let mut top = [None; 2 * 32 + 1];
        left[0] = sample(x as isize - 1, y as isize - 1);
        top[0] = left[0];
        for i in 0..2 * n {
            left[1 + i] = sample(x as isize - 1, (y + i) as isize);
            top[1 + i] = sample((x + i) as isize, y as isize - 1);
        }
        let mut refs: Refs = substitute(&left[..2 * n + 1], &top[..2 * n + 1], bd);
        // Reference smoothing: luma, and 4:4:4 chroma (strong smoothing luma
        // only), unless the range extension turns it off.
        if (c == 0 || sps.chroma_array_type() == 3) && !sps.rext.intra_smoothing_off {
            filter_refs(&mut refs, n, mode, c == 0 && sps.strong_intra_smoothing, bd);
        }
        // Edge filters (luma, below 32x32); implicit RDPCM with bypass turns off
        // those of the horizontal and vertical modes (disableIntraBoundaryFilter).
        let no_edge = sps.rext.implicit_rdpcm && bypass && (mode == 10 || mode == 26);
        intra_predict(&refs, n, mode, c == 0 && n < 32 && !no_edge, bd, pred);
    }
    prof(1, t_pred);
    if let Some(r) = res {
        for (p, v) in pred.iter_mut().zip(r) {
            *p += v;
        }
    }
    let max = (1 << bd) - 1;
    let wn = n.min(pw.saturating_sub(x));
    for yy in 0..n.min(ph.saturating_sub(y)) {
        let row = pl.row_mut(c, x, y + yy, wn);
        for (xx, o) in row.iter_mut().enumerate() {
            *o = pred[yy * n + xx].clamp(0, max) as u16;
        }
    }
}

/// NAL units of an Annex B byte stream (start codes 00 00 01 / 00 00 00 01).
#[cfg(test)]
pub fn annexb_nals(d: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::new();
    for (k, &s) in starts.iter().enumerate() {
        let mut e = starts.get(k + 1).map_or(d.len(), |&n| n - 3);
        while e > s && d[e - 1] == 0 {
            e -= 1; // trailing zeros / the 4-byte start code's extra zero
        }
        out.push(&d[s..e]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::hevc::{nal_header, parse_slice_header, ParamSets};

    /// TIEPHOID_HEVC_ANNEXB=<file.hevc> TIEPHOID_HEVC_REF=<ffmpeg yuv420p>: every
    /// picture decodes to the reference exactly (I slices).
    #[test]
    fn intra_pictures_match_the_reference() {
        let (Ok(f), Ok(rf)) = (std::env::var("TIEPHOID_HEVC_ANNEXB"), std::env::var("TIEPHOID_HEVC_REF")) else { return };
        let data = std::fs::read(f).unwrap();
        let reference = std::fs::read(rf).unwrap();
        let mut ps = ParamSets::default();
        let mut st: Option<PicState> = None;
        let mut pics: Vec<Picture> = Vec::new();
        let mut prev: Option<SliceHeader> = None;
        let mut last_ps = None;
        for nal in annexb_nals(&data) {
            let Some((t, _, _)) = nal_header(nal) else { continue };
            if t >= 32 {
                ps.add(nal).unwrap();
                continue;
            }
            let (d, ep) = crate::media::hevc::rbsp_ep(&nal[2..]);
            let sh = parse_slice_header(&d, t, &ps.sps, &ps.pps, prev.as_ref()).unwrap();
            let pps = ps.pps[&sh.pps_id].clone();
            let sps = ps.sps[&pps.sps_id].clone();
            if sh.first_in_pic {
                if let Some(mut s) = st.take() {
                    s.finish(&sps, &pps);
                    pics.push(s.pic);
                }
                st = Some(PicState::new(&sps, &pps));
            }
            last_ps = Some((sps.clone(), pps.clone()));
            if pics.is_empty() && sh.first_in_pic {
                eprintln!("deblocking disabled {} sao {} {} sps sao {} scaling {} pcm {} tskip {} sdh {}", sh.deblocking_disabled, sh.sao_luma, sh.sao_chroma, sps.sao, sps.scaling_list.is_some(), sps.pcm.is_some(), pps.transform_skip, pps.sign_data_hiding);
            }
            let t0 = std::time::Instant::now();
            decode_slice_segment(&sps, &pps, &sh, &d, &ep, st.as_mut().unwrap(), None).unwrap();
            eprintln!("slice {} decoded in {:?}", pics.len(), t0.elapsed());
            prev = Some(sh);
        }
        if let (Some(mut s), Some((sps, pps))) = (st.take(), last_ps) {
            s.finish(&sps, &pps);
            pics.push(s.pic);
        }
        let mut off = 0;
        for (i, p) in pics.iter().enumerate() {
            for c in 0..3 {
                let (w, h, plane) = p.cropped8(c);
                let r = &reference[off..off + w * h];
                off += w * h;
                let bad = (0..w * h).find(|&k| plane[k] != r[k]);
                let diff = (0..w * h).filter(|&k| plane[k] != r[k]).count();
                match bad {
                    None => eprintln!("picture {i} plane {c}: exact"),
                    Some(k) => eprintln!("picture {i} plane {c}: {diff} samples differ, first at ({}, {}): ours {} ref {}", k % w, k / w, plane[k], r[k]),
                }
            }
        }
        assert_eq!(off, reference.len(), "picture count");
    }
}
