// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! H.264 / AVC decoder: I, P and B pictures with CABAC entropy coding
//! (Main/High profile, 4:2:0 8-bit, progressive). Covers intra 4x4 / 8x8 /
//! 16x16 + chroma prediction, I_PCM, inter prediction (all partition sizes,
//! quarter-sample motion compensation, spatial direct, explicit and implicit
//! weighted prediction), 4x4/8x8 transforms and the in-loop deblocking filter.
//!
//! Section numbers refer to ITU-T Rec. H.264.

use super::av1_decode::{Frame, Plane};
use super::bits::BitReader;
use super::h264_spec::*;
use std::collections::HashMap;
use std::sync::Arc;

#[path = "h264_field.rs"]
mod field;
/// Pictures described for a graphics card's decoder (Linux, VA-API).
#[cfg(any(target_os = "linux", test))]
#[path = "h264_plan.rs"]
pub mod plan;

pub type HResult<T> = Result<T, String>;

/// A sample: 16 bits for every stream (8-bit and High 10 alike), clipped to
/// the stream's own range (`maxv`).
pub(super) type Px = u16;

thread_local! {
    /// The largest sample value of the picture this thread decodes (255 for
    /// 8-bit, 1023 for 10-bit): set where a picture's slices and deblocking start.
    static MAXV: std::cell::Cell<i32> = const { std::cell::Cell::new(255) };
}

/// The current picture's largest sample value (see MAXV).
fn maxv() -> i32 {
    MAXV.with(|m| m.get())
}

fn set_maxv(bit_depth: u32) {
    MAXV.with(|m| m.set((1 << bit_depth.clamp(8, 14)) - 1));
}

/// Bits above 8 (0 for 8-bit): thresholds and offsets scale by 1 << this.
fn bd_shift() -> i32 {
    ((maxv() + 1) as u32).trailing_zeros() as i32 - 8
}

const ZIGZAG_4X4: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
/// normAdjust4x4 (8-315): v[m][0] for (even,even), v[m][1] (odd,odd), v[m][2] otherwise.
const NORM4: [[i32; 3]; 6] = [[10, 16, 13], [11, 18, 14], [13, 20, 16], [14, 23, 18], [16, 25, 20], [18, 29, 23]];

/// LevelScale4x4 (8-315) with the scaling matrix `w` (raster order).
fn level_scale4(m: usize, i: usize, j: usize, w: &[u8; 16]) -> i32 {
    let k = match (i & 1, j & 1) {
        (0, 0) => 0,
        (1, 1) => 1,
        _ => 2,
    };
    w[i * 4 + j] as i32 * NORM4[m][k]
}

const FLAT4: [u8; 16] = [16; 16];
const FLAT8: [u8; 64] = [16; 64];

/// The two 8x8 scaling matrices (intra, inter); flat by default.
#[derive(Clone, Copy, Debug)]
pub struct Matrix8(pub [[u8; 64]; 2]);

impl Default for Matrix8 {
    fn default() -> Self {
        Matrix8([FLAT8; 2])
    }
}
/// Default scaling matrices (Table 7-3/7-4), raster order: intra, inter.
const DEFAULT4: [[u8; 16]; 2] = [
    [6, 13, 20, 28, 13, 20, 28, 32, 20, 28, 32, 37, 28, 32, 37, 42],
    [10, 14, 20, 24, 14, 20, 24, 27, 20, 24, 27, 30, 24, 27, 30, 34],
];
const DEFAULT8: [[u8; 64]; 2] = [
    [
        6, 10, 13, 16, 18, 23, 25, 27, 10, 11, 16, 18, 23, 25, 27, 29, 13, 16, 18, 23, 25, 27, 29, 31, 16, 18, 23, 25, 27, 29, 31, 33, 18, 23, 25, 27, 29,
        31, 33, 36, 23, 25, 27, 29, 31, 33, 36, 38, 25, 27, 29, 31, 33, 36, 38, 40, 27, 29, 31, 33, 36, 38, 40, 42,
    ],
    [
        9, 13, 15, 17, 19, 21, 22, 24, 13, 13, 17, 19, 21, 22, 24, 25, 15, 17, 19, 21, 22, 24, 25, 27, 17, 19, 21, 22, 24, 25, 27, 28, 19, 21, 22, 24, 25,
        27, 28, 30, 21, 22, 24, 25, 27, 28, 30, 32, 22, 24, 25, 27, 28, 30, 32, 33, 24, 25, 27, 28, 30, 32, 33, 35,
    ],
];

/// scaling_list() (7.3.2.1.1.1) into raster order; None = "use default".
fn scaling_list(r: &mut BitReader, n: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; n];
    let (mut last, mut next) = (8i32, 8i32);
    for j in 0..n {
        if next != 0 {
            let delta = se(r);
            next = (last + delta + 256).rem_euclid(256);
            if j == 0 && next == 0 {
                return None;
            }
        }
        let v = if next == 0 { last } else { next };
        let pos = if n == 16 { ZIGZAG_4X4[j] } else { ZIGZAG_8X8[j] as usize };
        out[pos] = v as u8;
        last = v;
    }
    Some(out)
}

/// Scaling matrices of an SPS or PPS: six 4x4 (Y/Cb/Cr intra, Y/Cb/Cr inter)
/// and two 8x8 (Y intra, Y inter). `fallback` gives the matrices used when
/// list 0/3/6/7 is absent (fall-back rule A: defaults; rule B: the SPS's).
fn parse_scaling(r: &mut BitReader, n_lists: usize, fallback: Option<(&[[u8; 16]; 6], &[[u8; 64]; 2])>) -> ([[u8; 16]; 6], [[u8; 64]; 2]) {
    let mut s4 = [FLAT4; 6];
    let mut s8 = [FLAT8; 2];
    for i in 0..n_lists {
        let present = r.flag();
        if i < 6 {
            let inter = i / 3;
            s4[i] = if present {
                match scaling_list(r, 16) {
                    Some(v) => v.try_into().unwrap(),
                    None => DEFAULT4[inter],
                }
            } else if i % 3 == 0 {
                fallback.map(|f| f.0[i]).unwrap_or(DEFAULT4[inter])
            } else {
                s4[i - 1]
            };
        } else {
            let k = (i - 6) % 2;
            let list = if present { scaling_list(r, 64).map(|v| v.try_into().unwrap()).unwrap_or(DEFAULT8[k]) } else { fallback.map(|f| f.1[k]).unwrap_or(DEFAULT8[k]) };
            if i < 8 {
                s8[k] = list;
            }
        }
    }
    if n_lists <= 6 {
        if let Some(f) = fallback {
            s8 = *f.1;
        }
    }
    (s4, s8)
}

fn se(r: &mut BitReader) -> i32 {
    let k = r.ue() as i64;
    if k & 1 == 1 {
        ((k + 1) / 2) as i32
    } else {
        -((k / 2) as i32)
    }
}

/// Remove emulation prevention bytes (0x000003 -> 0x0000).
fn rbsp(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// Position (in bits) of the rbsp_stop_one_bit.
fn rbsp_stop_bit(d: &[u8]) -> usize {
    for i in (0..d.len()).rev() {
        if d[i] != 0 {
            return i * 8 + 7 - d[i].trailing_zeros() as usize;
        }
    }
    0
}

#[derive(Clone, Debug, Default)]
pub struct Sps {
    pub profile_idc: u8,
    /// The constraint_set flags, as sent (0x40: constraint_set1).
    pub constraints: u8,
    pub level_idc: u8,
    /// gaps_in_frame_num_value_allowed_flag
    pub gaps_allowed: bool,
    pub chroma_format_idc: u32,
    /// separate_colour_plane_flag (only when chroma_format_idc == 3).
    pub separate_colour_plane: bool,
    /// qpprime_y_zero_transform_bypass_flag: residual is lossless at QP′ = 0.
    pub transform_bypass: bool,
    pub bit_depth: u32,
    pub log2_max_frame_num: u32,
    pub poc_type: u32,
    pub log2_max_poc_lsb: u32,
    /// POC type 1 (8.2.1.2): delta_pic_order_always_zero_flag, the offsets.
    pub delta_poc_zero: bool,
    pub offset_non_ref: i32,
    pub offset_top_bottom: i32,
    pub offset_ref_frame: Vec<i32>,
    pub width_mbs: usize,
    pub height_mbs: usize,
    pub frame_mbs_only: bool,
    /// mb_adaptive_frame_field_flag
    pub mbaff: bool,
    pub max_num_ref_frames: u32,
    pub direct_8x8_inference: bool,
    pub crop: (usize, usize, usize, usize),
    pub full_range: bool,
    pub matrix_coefficients: u8,
    pub scale4: [[u8; 16]; 6],
    pub scale8: Matrix8,
    /// seq_scaling_matrix_present_flag
    pub has_scaling: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Pps {
    pub sps_id: u32,
    pub cabac: bool,
    pub bottom_field_pic_order: bool,
    pub num_ref_idx_l0: u32,
    pub num_ref_idx_l1: u32,
    pub weighted_pred: bool,
    pub weighted_bipred_idc: u32,
    pub pic_init_qp: i32,
    pub pic_init_qs: i32,
    pub chroma_qp_offset: [i32; 2],
    pub deblocking_control_present: bool,
    pub constrained_intra_pred: bool,
    pub redundant_pic_cnt_present: bool,
    pub transform_8x8_mode: bool,
    pub scale4: [[u8; 16]; 6],
    pub scale8: Matrix8,
}

fn parse_sps(d: &[u8]) -> HResult<(u32, Sps)> {
    let mut r = BitReader::new(d);
    let mut s = Sps { profile_idc: r.f(8) as u8, chroma_format_idc: 1, bit_depth: 8, scale4: [FLAT4; 6], ..Default::default() };
    s.constraints = r.f(8) as u8;
    s.level_idc = r.f(8) as u8;
    let id = r.ue();
    if matches!(s.profile_idc, 100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135) {
        s.chroma_format_idc = r.ue();
        if s.chroma_format_idc == 3 {
            s.separate_colour_plane = r.flag();
        }
        s.bit_depth = r.ue() + 8;
        let bd_c = r.ue() + 8;
        if bd_c != s.bit_depth {
            return Err("different luma/chroma bit depths are not supported".into());
        }
        s.transform_bypass = r.flag();
        // 4:4:4 transform-bypass is bit-exact (checked). Outside 4:4:4 the chroma
        // residual path still misses DC bypass / 8.5.15 and would decode silently
        // wrong — refuse rather than show wrong pictures (F2 / Claude round 2).
        if s.transform_bypass && s.chroma_format_idc != 3 {
            return Err("lossless (transform bypass) outside 4:4:4 is not supported yet".into());
        }
        if r.flag() {
            let n = if s.chroma_format_idc == 3 { 12 } else { 8 };
            let (a, b) = parse_scaling(&mut r, n, None);
            (s.scale4, s.scale8) = (a, Matrix8(b));
            s.has_scaling = true;
        }
    }
    s.log2_max_frame_num = r.ue() + 4;
    s.poc_type = r.ue();
    if s.poc_type == 0 {
        s.log2_max_poc_lsb = r.ue() + 4;
    } else if s.poc_type == 1 {
        s.delta_poc_zero = r.flag();
        s.offset_non_ref = se(&mut r);
        s.offset_top_bottom = se(&mut r);
        let n = r.ue();
        if n > 255 {
            return Err("H.264 sequence header out of range (damaged?)".into());
        }
        s.offset_ref_frame = (0..n).map(|_| se(&mut r)).collect();
    } else if s.poc_type > 2 {
        return Err("H.264 sequence header out of range (damaged?)".into());
    }
    s.max_num_ref_frames = r.ue();
    // The spec's ranges (7.4.2.1.1): more would overflow shifts or size the
    // picture buffer from a damaged number.
    if s.log2_max_frame_num > 16 || (s.poc_type == 0 && s.log2_max_poc_lsb > 16) || s.max_num_ref_frames > 16 || s.bit_depth > 14 {
        return Err("H.264 sequence header out of range (damaged?)".into());
    }
    s.gaps_allowed = r.flag();
    s.width_mbs = r.ue() as usize + 1;
    let height_map_units = r.ue() as usize + 1;
    s.frame_mbs_only = r.flag();
    if !s.frame_mbs_only {
        // Interlaced-capable stream: pictures coded as whole frames (without
        // MBAFF) decode like progressive ones; field/MBAFF pictures are
        // rejected per slice.
        s.mbaff = r.flag();
    }
    s.height_mbs = height_map_units * if s.frame_mbs_only { 1 } else { 2 };
    if !super::frame_size_ok(s.width_mbs.saturating_mul(16), s.height_mbs.saturating_mul(16)) {
        return Err(format!("H.264 picture size {}x{} is out of range (damaged?)", s.width_mbs.saturating_mul(16), s.height_mbs.saturating_mul(16)));
    }
    s.direct_8x8_inference = r.flag();
    if r.flag() {
        let (l, rr, t, b) = (r.ue() as usize, r.ue() as usize, r.ue() as usize, r.ue() as usize);
        let (cx, cy) = match s.chroma_format_idc {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        let cy = cy * if s.frame_mbs_only { 1 } else { 2 };
        s.crop = (l * cx, rr * cx, t * cy, b * cy);
    }
    s.matrix_coefficients = 2;
    if r.flag() {
        // vui_parameters (the parts we use)
        if r.flag() && r.f(8) == 255 {
            r.f(32);
        }
        if r.flag() {
            r.f(1);
        }
        if r.flag() {
            r.f(3);
            s.full_range = r.flag();
            if r.flag() {
                r.f(16);
                s.matrix_coefficients = r.f(8) as u8;
            }
        }
    }
    if s.chroma_format_idc == 0 {
        return Err("monochrome H.264 is not supported yet (4:2:0, 4:2:2 and 4:4:4 are)".into());
    }
    if s.chroma_format_idc > 3 {
        return Err(format!("chroma_format_idc {} is not supported", s.chroma_format_idc));
    }
    if s.separate_colour_plane {
        return Err("separate colour plane H.264 is not supported yet".into());
    }
    if s.bit_depth > 10 {
        return Err(format!("{}-bit H.264 is not supported yet (8 and 10-bit are)", s.bit_depth));
    }
    Ok((id, s))
}

fn parse_pps(d: &[u8], spss: &HashMap<u32, Sps>) -> HResult<(u32, Pps)> {
    let stop = rbsp_stop_bit(d);
    let mut r = BitReader::new(d);
    let id = r.ue();
    let mut p = Pps { sps_id: r.ue(), cabac: r.flag(), bottom_field_pic_order: r.flag(), ..Default::default() };
    let sps = spss.get(&p.sps_id);
    (p.scale4, p.scale8) = sps.map(|s| (s.scale4, s.scale8)).unwrap_or(([FLAT4; 6], Matrix8::default()));
    if r.ue() != 0 {
        return Err("slice groups (FMO) are not supported".into());
    }
    p.num_ref_idx_l0 = r.ue() + 1;
    p.num_ref_idx_l1 = r.ue() + 1;
    p.weighted_pred = r.flag();
    p.weighted_bipred_idc = r.f(2);
    p.pic_init_qp = 26 + se(&mut r);
    p.pic_init_qs = 26 + se(&mut r);
    let cqo = se(&mut r);
    p.chroma_qp_offset = [cqo, cqo];
    p.deblocking_control_present = r.flag();
    p.constrained_intra_pred = r.flag();
    p.redundant_pic_cnt_present = r.flag();
    if r.bit_pos() < stop {
        p.transform_8x8_mode = r.flag();
        if r.flag() {
            let chroma3 = sps.map(|s| s.chroma_format_idc == 3).unwrap_or(false);
            let n = 6 + if p.transform_8x8_mode { if chroma3 { 6 } else { 2 } } else { 0 };
            // fall-back rule B (the SPS lists) only if the SPS sent lists, else rule A (defaults)
            let fb = sps.filter(|s| s.has_scaling).map(|s| (s.scale4, s.scale8.0));
            let (a, b) = parse_scaling(&mut r, n, fb.as_ref().map(|f| (&f.0, &f.1)));
            (p.scale4, p.scale8) = (a, Matrix8(b));
        }
        p.chroma_qp_offset[1] = se(&mut r);
    }
    Ok((id, p))
}

/// Parse an `avcC` record: (NAL length size, SPS NALs, PPS NALs).
pub fn parse_avcc(d: &[u8]) -> HResult<(usize, Vec<Vec<u8>>, Vec<Vec<u8>>)> {
    if d.len() < 7 || d[0] != 1 {
        return Err("invalid avcC".into());
    }
    let nal_len = (d[4] & 3) as usize + 1;
    let mut p = 5;
    let mut sps = Vec::new();
    let mut pps = Vec::new();
    let n_sps = (d[p] & 0x1F) as usize;
    p += 1;
    for _ in 0..n_sps {
        let l = u16::from_be_bytes([*d.get(p).ok_or("avcC")?, *d.get(p + 1).ok_or("avcC")?]) as usize;
        sps.push(d.get(p + 2..p + 2 + l).ok_or("avcC")?.to_vec());
        p += 2 + l;
    }
    let n_pps = *d.get(p).ok_or("avcC")? as usize;
    p += 1;
    for _ in 0..n_pps {
        let l = u16::from_be_bytes([*d.get(p).ok_or("avcC")?, *d.get(p + 1).ok_or("avcC")?]) as usize;
        pps.push(d.get(p + 2..p + 2 + l).ok_or("avcC")?.to_vec());
        p += 2 + l;
    }
    Ok((nal_len, sps, pps))
}

// ---------------------------------------------------------------------------
// CABAC (9.3)

struct Cabac<'a> {
    r: BitReader<'a>,
    range: u32,
    offset: u32,
    ctx: [(u8, u8); 1024], // (pStateIdx, valMPS); 460..1023 for High 4:4:4
}

impl<'a> Cabac<'a> {
    fn init_engine(&mut self) {
        self.range = 510;
        self.offset = self.r.f(9);
    }

    fn init_contexts(&mut self, slice_qp: i32, model: usize) {
        let qp = slice_qp.clamp(0, 51);
        for i in 0..1024 {
            let (m, n) = (CABAC_INIT_MN[i][model][0] as i32, CABAC_INIT_MN[i][model][1] as i32);
            let pre = (((m * qp) >> 4) + n).clamp(1, 126);
            self.ctx[i] = if pre <= 63 { ((63 - pre) as u8, 0) } else { ((pre - 64) as u8, 1) };
        }
    }

    #[inline]
    fn decision(&mut self, ci: usize) -> u32 {
        let (state, mps) = self.ctx[ci];
        let lps = RANGE_TAB_LPS[state as usize][((self.range >> 6) & 3) as usize] as u32;
        self.range -= lps;
        let bin;
        if self.offset >= self.range {
            bin = 1 - mps as u32;
            self.offset -= self.range;
            self.range = lps;
            let mut mps = mps;
            if state == 0 {
                mps = 1 - mps;
            }
            self.ctx[ci] = (TRANS_IDX_LPS[state as usize], mps);
        } else {
            bin = mps as u32;
            self.ctx[ci] = (TRANS_IDX_MPS[state as usize], mps);
        }
        while self.range < 256 {
            self.range <<= 1;
            self.offset = (self.offset << 1) | self.r.bit();
        }
        bin
    }

    #[inline]
    fn bypass(&mut self) -> u32 {
        self.offset = (self.offset << 1) | self.r.bit();
        if self.offset >= self.range {
            self.offset -= self.range;
            1
        } else {
            0
        }
    }

    fn terminate(&mut self) -> u32 {
        self.range -= 2;
        if self.offset >= self.range {
            1
        } else {
            while self.range < 256 {
                self.range <<= 1;
                self.offset = (self.offset << 1) | self.r.bit();
            }
            0
        }
    }
}

// ---------------------------------------------------------------------------
// Macroblock state

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum MbKind {
    #[default]
    None,
    I4x4,
    I8x8,
    I16x16,
    Pcm,
    Inter,
}

fn is_intra(k: MbKind) -> bool {
    matches!(k, MbKind::I4x4 | MbKind::I8x8 | MbKind::I16x16 | MbKind::Pcm)
}

#[derive(Clone, Copy, Default)]
struct MbInfo {
    kind: MbKind,
    slice: u32,
    cbp_luma: u8,
    cbp_chroma: u8,
    t8x8: bool,
    qp: i32, // QPY used for deblocking (0 for I_PCM)
    chroma_pred: u8,
    cbf_luma: u16,      // per 4x4 block, raster order within the MB
    cbf_chroma: [u8; 2], // per chroma AC 4x4 block (2 wide, 2 or 4 high), raster order
    cbf_dc: u8,         // bit0 luma DC, bit1 Cb DC, bit2 Cr DC
    modes: [u8; 16],    // intra 4x4/8x8 modes per 4x4 (raster), 2 for others
    skip: bool,         // P_Skip / B_Skip
    direct16: bool,     // B_Skip / B_Direct_16x16
    direct8: u8,        // bit per 8x8 quadrant predicted in direct mode
    nzc: [u8; 16],      // CAVLC total_coeff per luma 4x4 (raster)
    nzc_c: [[u8; 8]; 2], // CAVLC total_coeff per chroma AC 4x4 (raster, 2 wide; 8 rows of them for 4:2:2)
    /// CAVLC total_coeff per Cb/Cr 4x4 when chroma_format_idc == 3 (luma-like).
    nzc_c444: [[u8; 16]; 2],
    /// coded_block_flag bits per Cb/Cr 4x4 when chroma_format_idc == 3.
    cbf_c444: [u16; 2],
    field: bool,        // MBAFF: a field macroblock (mb_field_decoding_flag of its pair)
    // deblocking parameters of the slice the MB belongs to
    disable_deblock: u8,
    alpha_off: i32,
    beta_off: i32,
}

/// A decoded reference picture (after deblocking) with the motion data
/// needed as a co-located picture for direct prediction.
/// A decoded (or still decoding) picture as later pictures see it. Its own
/// threads write the samples and motion while later pictures, decoding at the
/// same time, read only the rows `ready` says are final (frame threading).
pub struct RefPic {
    id: i32,
    poc: i32,
    frame_num: u32,
    /// 0 a frame, 1 a top field, 2 a bottom field.
    parity: u8,
    w_mbs: usize,
    h_mbs: usize,
    planes: [Buf<Px>; 3],
    mv: Buf<[[i16; 2]; 2]>,
    refi: Buf<[i8; 2]>,
    /// Picture ids the blocks referenced (for temporal direct).
    refid: Buf<[i32; 2]>,
    /// Macroblock rows parsed and rebuilt (usize::MAX: all, or given up).
    decoded: Progress,
    /// Luma rows that are final (deblocked; usize::MAX: the whole picture).
    ready: Progress,
    /// Where an interlaced stream's view came from (its motion lives there).
    src: ColSrc,
    /// An MBAFF frame (PicCodingStruct AFRM), and its field macroblocks (1 per slot).
    afrm: bool,
    mbf: Buf<u8>,
    /// Top and bottom field order counts (a frame's).
    pocs: [i32; 2],
}

/// How a reference picture was coded, for direct prediction (8.4.1.2.1):
/// as itself, or this is a view made from another coding (a field cut out of
/// a frame, or a frame woven from two fields), whose motion is the original's.
#[derive(Clone, Default)]
enum ColSrc {
    #[default]
    Own,
    Frame(Arc<RefPic>),
    Fields([Arc<RefPic>; 2]),
}

/// How the co-located picture relates to the current one (Table 8-6 / 8-8).
#[derive(Clone, Copy, PartialEq)]
enum ColKind {
    Same,
    /// The current picture is a field, the co-located one was coded as a frame.
    FrameToField,
    /// The current picture is a frame, the co-located one was coded as fields.
    FieldToFrame,
}

impl RefPic {
    fn y(&self) -> &[Px] {
        self.planes[0].get()
    }
    fn u(&self) -> &[Px] {
        self.planes[1].get()
    }
    fn v(&self) -> &[Px] {
        self.planes[2].get()
    }
    /// chroma_format_idc: 1 4:2:0, 2 4:2:2, 3 4:4:4 (from the chroma plane size).
    fn cf(&self) -> usize {
        let y = (self.w_mbs * 16 * self.h_mbs * 16).max(1);
        let c = self.planes[1].get().len();
        if c >= y {
            3
        } else if c >= y / 2 {
            2
        } else {
            1
        }
    }
    fn mv(&self) -> &[[[i16; 2]; 2]] {
        self.mv.get()
    }
    fn refi(&self) -> &[[i8; 2]] {
        self.refi.get()
    }
    fn mbf(&self) -> &[u8] {
        self.mbf.get()
    }
    fn refid(&self) -> &[[i32; 2]] {
        self.refid.get()
    }
}

/// A fixed-size buffer written by one picture's threads and read by others
/// behind its progress (see RefPic).
struct Buf<T> {
    p: *mut T,
    n: usize,
}
// SAFETY: the heap buffer is exclusively owned by this Buf; T: Send so moving the
// pointer between threads is sound; Sync needs T: Sync for shared reads of finished rows.
unsafe impl<T: Send> Send for Buf<T> {}
unsafe impl<T: Send + Sync> Sync for Buf<T> {}

impl<T> Buf<T> {
    fn new(v: Vec<T>) -> Buf<T> {
        let n = v.len();
        Buf { p: Box::into_raw(v.into_boxed_slice()) as *mut T, n }
    }
    fn get(&self) -> &[T] {
        // SAFETY: the buffer lives as long as self; readers only look at
        // parts the writing picture has published as finished.
        unsafe { std::slice::from_raw_parts(self.p, self.n) }
    }
    /// The writing side, for the picture's own `Pic` (which keeps the
    /// RefPic, and so the buffer, alive as long as the slice is used).
    ///
    /// # Safety
    /// Caller must not use the returned slice after `self` (or its owning Pic) is
    /// dropped, and must not alias it with another mutable view of the same Buf.
    unsafe fn slice_mut(&self) -> &'static mut [T] {
        // SAFETY: see method # Safety; buffer length is `n` from `new`.
        unsafe { std::slice::from_raw_parts_mut(self.p, self.n) }
    }
}

impl<T> Drop for Buf<T> {
    fn drop(&mut self) {
        // SAFETY: made by Box::into_raw in `new`, freed once here.
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.p, self.n))) }
    }
}

/// A counter that only grows, with waiting for it to reach a value.
struct Progress {
    v: std::sync::atomic::AtomicUsize,
    m: std::sync::Mutex<()>,
    cv: std::sync::Condvar,
}

impl Progress {
    fn new() -> Progress {
        Progress { v: std::sync::atomic::AtomicUsize::new(0), m: std::sync::Mutex::new(()), cv: std::sync::Condvar::new() }
    }
    fn get(&self) -> usize {
        self.v.load(std::sync::atomic::Ordering::Acquire)
    }
    fn set(&self, n: usize) {
        self.v.fetch_max(n, std::sync::atomic::Ordering::AcqRel);
        // Taken so a waiter between its check and its sleep can't miss this.
        drop(self.m.lock().unwrap_or_else(|e| e.into_inner()));
        self.cv.notify_all();
    }
    fn wait(&self, n: usize) {
        if self.get() >= n {
            return;
        }
        let mut g = self.m.lock().unwrap_or_else(|e| e.into_inner());
        while self.get() < n {
            g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

const MAX_REFS: usize = 32;

struct Slice {
    first_mb: usize,
    slice_type: u32, // 0 P, 1 B, 2 I
    qp: i32,
    disable_deblock: u32,
    alpha_off: i32,
    beta_off: i32,
    num_ref: [usize; 2],
    lists: [Vec<Arc<RefPic>>; 2],
    /// Which list entries are long-term references.
    long_term: [Vec<bool>; 2],
    direct_spatial: bool,
    direct_8x8_inference: bool,
    /// 0 default, 1 explicit, 2 implicit weighted prediction
    wmode: u8,
    luma_denom: i32,
    chroma_denom: i32,
    lw: [[[i32; 2]; MAX_REFS]; 2],
    cw: [[[[i32; 2]; 2]; MAX_REFS]; 2],
    cur_poc: i32,
    scale4: [[u8; 16]; 6],
    scale8: [[u8; 64]; 2],
    /// constrained_intra_pred_flag: inter MBs are no neighbours for intra prediction.
    constrained_intra: bool,
    /// The picture: 0 a frame, 1 a top field, 2 a bottom field.
    parity: u8,
    /// Interlaced streams: each reference view's picture id, frame store and
    /// parity (0 frame), to find "the same picture" as a field or a frame.
    ref_store: Vec<(i32, usize, u8)>,
    /// MBAFF: the fields of each frame in the lists (top, bottom), for field macroblocks.
    mfields: [Vec<[Arc<RefPic>; 2]>; 2],
    /// The current picture's top and bottom field order counts.
    field_poc: [i32; 2],
}

struct Pic {
    w_mbs: usize,
    h_mbs: usize,
    // Samples and motion live in `shared` (later pictures read them while
    // this one is still decoding); these are this picture's writing views.
    y: &'static mut [Px],
    u: &'static mut [Px],
    v: &'static mut [Px],
    mbs: Vec<MbInfo>,
    // per 4x4 block (raster over the picture), index [list]
    mv: &'static mut [[[i16; 2]; 2]],
    refi: &'static mut [[i8; 2]],
    refid: &'static mut [[i32; 2]],
    /// MBAFF: field macroblocks (1) per slot, as later pictures see them.
    mbf: &'static mut [u8],
    mvd: Vec<[[u8; 2]; 2]>,
    cqo: [i32; 2],
    /// A field picture (field scans, field CABAC contexts, field deblocking).
    field: bool,
    /// Sample bit depth (8, or 10 for High 10).
    bd: u32,
    /// Chroma format: 1 4:2:0, 2 4:2:2, 3 4:4:4.
    cf: usize,
    /// qpprime_y_zero_transform_bypass_flag from the SPS.
    transform_bypass: bool,
    /// An MBAFF frame (MbaffFrameFlag): macroblocks come in pairs, each pair
    /// coded as two frame or two field macroblocks. A pair (x, y) is stored in
    /// the macroblock slots (x, 2y) (top) and (x, 2y + 1) (bottom).
    mbaff: bool,
    /// The picture as later pictures see it (owns the buffers above).
    shared: Arc<RefPic>,
    /// Macroblocks finished in order so far.
    next_mb: usize,
    /// Slices decoded side by side: rows aren't finished in order, so the
    /// deblocking waits for the whole picture (see decode_picture).
    par: bool,
}

impl Pic {
    fn new(sps: &Sps, pps: &Pps, id: i32) -> Pic {
        Pic::with_height(sps, pps, id, sps.height_mbs)
    }

    fn with_height(sps: &Sps, pps: &Pps, id: i32, h_mbs: usize) -> Pic {
        let (w, h) = (sps.width_mbs, h_mbs);
        let n4 = w * h * 16;
        let cf = sps.chroma_format_idc as usize;
        let (cmw, cmh) = (if cf == 3 { 16 } else { 8 }, if cf == 1 { 8 } else { 16 });
        let shared = Arc::new(RefPic {
            id,
            poc: 0,
            frame_num: 0,
            parity: 0,
            w_mbs: w,
            h_mbs: h,
            planes: [Buf::new(vec![0; w * 16 * h * 16]), Buf::new(vec![128; w * cmw * h * cmh]), Buf::new(vec![128; w * cmw * h * cmh])],
            mv: Buf::new(vec![[[0; 2]; 2]; n4]),
            refi: Buf::new(vec![[-1; 2]; n4]),
            refid: Buf::new(vec![[-1; 2]; n4]),
            decoded: Progress::new(),
            ready: Progress::new(),
            src: ColSrc::Own,
            afrm: false,
            mbf: Buf::new(vec![0; w * h]),
            pocs: [0, 0],
        });
        // SAFETY: the buffers belong to `shared`, which the Pic keeps; only
        // this picture's threads write them.
        let (y, u, v, mv, refi, refid, mbf) = unsafe { (shared.planes[0].slice_mut(), shared.planes[1].slice_mut(), shared.planes[2].slice_mut(), shared.mv.slice_mut(), shared.refi.slice_mut(), shared.refid.slice_mut(), shared.mbf.slice_mut()) };
        Pic {
            w_mbs: w,
            h_mbs: h,
            y,
            u,
            v,
            mbs: vec![MbInfo::default(); w * h],
            mv,
            refi,
            refid,
            mbf,
            mvd: vec![[[0; 2]; 2]; n4],
            cqo: pps.chroma_qp_offset,
            field: false,
            bd: sps.bit_depth,
            cf,
            transform_bypass: sps.transform_bypass,
            mbaff: false,
            shared,
            next_mb: 0,
            par: false,
        }
    }

    /// Macroblock `addr` is rebuilt: tells the deblocking thread about whole rows.
    fn mb_done(&mut self, addr: usize) {
        if !self.par && addr == self.next_mb {
            self.next_mb += 1;
            if self.next_mb.is_multiple_of(self.w_mbs) {
                self.shared.decoded.set(self.next_mb / self.w_mbs);
            }
        }
    }
    fn ys(&self) -> usize {
        self.w_mbs * 16
    }
    fn cs(&self) -> usize {
        self.w_mbs * self.cmw()
    }
    fn w4(&self) -> usize {
        self.w_mbs * 4
    }
    /// Chroma columns of a macroblock (MbWidthC): 8, or 16 for 4:4:4.
    fn cmw(&self) -> usize {
        if self.cf == 3 { 16 } else { 8 }
    }
    /// Chroma rows of a macroblock (MbHeightC): 8 for 4:2:0, 16 for 4:2:2 / 4:4:4.
    fn cmh(&self) -> usize {
        if self.cf == 1 { 8 } else { 16 }
    }
    /// Where macroblock `addr` writes its samples: (luma offset, luma stride, x, y,
    /// chroma offset, chroma stride, x, y). A field macroblock of an MBAFF frame
    /// works in its field: every other row from its parity's first one.
    fn geo(&self, addr: usize) -> (usize, usize, usize, usize, usize, usize, usize, usize) {
        let (mbx, mby) = (addr % self.w_mbs, addr / self.w_mbs);
        let (cw, ch) = (self.cmw(), self.cmh());
        if self.mbaff && self.mbs[addr].field {
            let par = mby % 2;
            (par * self.ys(), 2 * self.ys(), mbx * 16, (mby / 2) * 16, par * self.cs(), 2 * self.cs(), mbx * cw, (mby / 2) * ch)
        } else {
            (0, self.ys(), mbx * 16, mby * 16, 0, self.cs(), mbx * cw, mby * ch)
        }
    }
    /// An MBAFF field macroblock's parity: 1 top, 2 bottom (0: not one).
    fn mb_par(&self, addr: usize) -> u8 {
        if self.mbaff && self.mbs[addr].field {
            (addr / self.w_mbs % 2) as u8 + 1
        } else {
            0
        }
    }
    /// Global 4x4 index of block (x4, y4) of macroblock `addr`.
    fn g4(&self, addr: usize, x4: usize, y4: usize) -> usize {
        let (mbx, mby) = (addr % self.w_mbs, addr / self.w_mbs);
        (mby * 4 + y4) * self.w4() + mbx * 4 + x4
    }
}

/// Parsed contents of one macroblock (before reconstruction).
struct MbData {
    kind: MbKind,
    i16_mode: u8,
    modes: [u8; 16], // raster 4x4 (for I8x8 replicated per 8x8)
    chroma_pred: u8,
    cbp_luma: u8,
    cbp_chroma: u8,
    t8x8: bool,
    qp: i32,
    luma_dc: [i32; 16],
    luma: [[i32; 16]; 16], // per 4x4 block (raster block index), raster coefficients
    luma8: [[i32; 64]; 4],
    /// Chroma DC levels as coded (4 for 4:2:0, 8 for 4:2:2) and the AC blocks (raster, 2 wide).
    chroma_dc: [[i32; 8]; 2],
    chroma_ac: [[[i32; 16]; 8]; 2],
    /// When chroma_format_idc == 3: Cb/Cr coded like luma (DC for I16x16, 4x4 or 8x8).
    chroma444_dc: [[i32; 16]; 2],
    chroma444: [[[i32; 16]; 16]; 2],
    chroma444_8: [[[i32; 64]; 4]; 2],
    pcm: Vec<Px>,
}

impl MbData {
    fn new(kind: MbKind, qp: i32) -> Self {
        MbData {
            kind,
            i16_mode: 0,
            modes: [2; 16],
            chroma_pred: 0,
            cbp_luma: 0,
            cbp_chroma: 0,
            t8x8: false,
            qp,
            luma_dc: [0; 16],
            luma: [[0; 16]; 16],
            luma8: [[0; 64]; 4],
            chroma_dc: [[0; 8]; 2],
            chroma_ac: [[[0; 16]; 8]; 2],
            chroma444_dc: [[0; 16]; 2],
            chroma444: [[[0; 16]; 16]; 2],
            chroma444_8: [[[0; 64]; 4]; 2],
            pcm: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Decoder

/// Per-picture state gathered from the first slice header.
struct CurPic {
    nal_ref_idc: u8,
    idr: bool,
    frame_num: u32,
    frame_num_offset: i32,
    poc: i32,
    poc_msb: i32,
    poc_lsb: i32,
    /// Memory management operations: (op, first value, second value).
    mmco: Vec<(u32, u32, u32)>,
    /// IDR: long_term_reference_flag.
    idr_long: bool,
    /// 0 a frame, 1 a top field, 2 a bottom field; the second field of a pair.
    field: u8,
    second: bool,
    /// Top and bottom field order counts.
    top_poc: i32,
    bot_poc: i32,
    sps: Sps,
}

pub struct H264Decoder {
    nal_len: usize,
    sps: HashMap<u32, Sps>,
    pps: HashMap<u32, Pps>,
    /// Short-term reference pictures.
    dpb: Vec<Arc<RefPic>>,
    /// Long-term reference pictures: (LongTermFrameIdx, picture).
    ltr: Vec<(u32, Arc<RefPic>)>,
    /// MaxLongTermFrameIdx + 1 (0: no long-term pictures allowed).
    max_lt: u32,
    /// Interlaced streams (frame_mbs_only_flag 0): frame stores of frames and fields.
    stores: Vec<field::Store>,
    /// A first field waiting for its second.
    half: Option<field::Half>,
    cur: Option<CurPic>,
    prev_ref_poc_msb: i32,
    prev_ref_poc_lsb: i32,
    prev_frame_num: u32,
    prev_frame_num_offset: i32,
    /// frame_num of the last reference picture (gaps in frame_num, 8.2.5.2).
    prev_ref_frame_num: u32,
    next_id: i32,
    /// Slices of the picture being decoded.
    jobs: Vec<SliceJob>,
    /// Pictures still decoding on their own threads (oldest first).
    active: std::collections::VecDeque<Arc<RefPic>>,
    /// Headers only (see `plan`): the pictures get no samples or motion, a
    /// graphics card decodes them.
    headers_only: bool,
    /// No picture yet since the start or a seek.
    fresh: bool,
    /// Decoding began in the middle: the ids standing in for the references
    /// from before it, and the order count of the first picture.
    stand_ins: Vec<i32>,
    start_poc: i32,
}

impl H264Decoder {
    pub fn new(avcc: &[u8]) -> HResult<Self> {
        let (nal_len, spss, ppss) = parse_avcc(avcc)?;
        let mut d = H264Decoder {
            nal_len,
            sps: HashMap::new(),
            pps: HashMap::new(),
            dpb: Vec::new(),
            ltr: Vec::new(),
            max_lt: 0,
            stores: Vec::new(),
            half: None,
            cur: None,
            prev_ref_poc_msb: 0,
            prev_ref_poc_lsb: 0,
            prev_frame_num: 0,
            prev_frame_num_offset: 0,
            prev_ref_frame_num: 0,
            next_id: 1,
            jobs: Vec::new(),
            active: Default::default(),
            headers_only: false,
            fresh: true,
            stand_ins: Vec::new(),
            start_poc: 0,
        };
        for s in spss {
            d.handle_nal(&s, &mut None)?;
        }
        for p in ppss {
            d.handle_nal(&p, &mut None)?;
        }
        Ok(d)
    }

    pub fn active_sps(&self) -> Option<&Sps> {
        self.sps.values().next()
    }

    /// Forget all reference pictures (call before decoding from a new random access point).
    pub fn reset(&mut self) {
        self.dpb.clear();
        self.ltr.clear();
        self.stores.clear();
        self.half = None;
        self.max_lt = 0;
        self.cur = None;
        self.prev_ref_poc_msb = 0;
        self.prev_ref_poc_lsb = 0;
        self.prev_frame_num = 0;
        self.prev_frame_num_offset = 0;
        self.prev_ref_frame_num = 0;
        self.fresh = true;
        self.stand_ins.clear();
    }

    /// Decode one access unit (an MP4/MKV sample) in decoding order.
    /// Returns the picture and its picture order count (display order key).
    pub fn decode(&mut self, data: &[u8]) -> HResult<Option<(Frame, i32)>> {
        match self.decode_parallel(data, true)? {
            Some((d, poc)) => Ok(Some((d.wait()?, poc))),
            None => Ok(None),
        }
    }

    /// Like [`decode`](Self::decode), but a non-reference picture (nothing
    /// predicts from it) is decoded on its own thread while the caller moves
    /// on to the next access unit. Callers keep a few results in flight and
    /// `wait()` for them in order. With `want_output` false, a non-reference
    /// picture is not decoded at all (it would only be shown): used when
    /// seeking past it.
    pub fn decode_parallel(&mut self, data: &[u8], want_output: bool) -> HResult<Option<(Decoded, i32)>> {
        let mut pic: Option<Pic> = None;
        self.cur = None;
        self.jobs.clear();
        let t0 = std::time::Instant::now();
        self.read_nals(data, &mut pic)?;
        let Some(mut pic) = pic else { return Ok(None) };
        let cur = self.cur.take().ok_or("picture without slice header")?;
        let jobs = std::mem::take(&mut self.jobs);
        let poc = cur.poc;
        if cur.nal_ref_idc == 0 && !want_output {
            self.prev_frame_num = cur.frame_num;
            self.prev_frame_num_offset = cur.frame_num_offset;
            return Ok(None);
        }
        let light = super::light_decode();
        let sps = cur.sps.clone();
        // The picture joins the references now; pictures after it decode
        // alongside it, each waiting for the rows of it they need.
        let (field, second, frame_num) = (cur.field, cur.second, cur.frame_num);
        if cur.sps.frame_mbs_only {
            self.finish_picture(&mut pic, cur);
        } else {
            self.finish_interlaced(&mut pic, cur);
        }
        // A field comes out whole in height (cropped once woven into its frame).
        let sps_dec = if field != 0 {
            let mut s2 = sps.clone();
            s2.crop.2 = 0;
            s2.crop.3 = 0;
            s2
        } else {
            sps.clone()
        };
        let dec = if prof::on() {
            let frame = decode_picture(pic, jobs, &sps_dec, light)?;
            prof::frame(t0.elapsed(), std::time::Duration::ZERO, std::time::Duration::ZERO);
            Decoded::Ready(frame)
        } else {
            // A few pictures at a time: wait for the oldest beyond that.
            let most = super::pool::threads().clamp(2, 8);
            self.active.retain(|p| p.ready.get() != usize::MAX);
            while self.active.len() >= most {
                if let Some(p) = self.active.pop_front() {
                    p.ready.wait(usize::MAX);
                }
            }
            self.active.push_back(pic.shared.clone());
            let slot = Arc::new(std::sync::Mutex::new(Some((pic, jobs))));
            let (job, sps2) = (slot.clone(), sps_dec.clone());
            let spawned = std::thread::Builder::new().name("tiephoid-h264".into()).spawn(move || -> HResult<Frame> {
                let (pic, jobs) = job.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("picture already decoded")?;
                decode_picture(pic, jobs, &sps2, light)
            });
            match spawned {
                Ok(h) => Decoded::Pending(h),
                Err(_) => {
                    // No thread: decoded here.
                    let (pic, jobs) = slot.lock().unwrap_or_else(|e| e.into_inner()).take().ok_or("picture lost")?;
                    Decoded::Ready(decode_picture(pic, jobs, &sps_dec, light)?)
                }
            }
        };
        if field == 0 {
            // (A first field left without its second is dropped.)
            self.half = None;
            return Ok(Some((dec, poc)));
        }
        if second {
            if let Some(h) = self.half.take() {
                let sps3 = sps.clone();
                let both = std::thread::Builder::new().name("tiephoid-h264-fields".into()).spawn(move || -> HResult<Frame> {
                    let a = h.dec.wait()?;
                    let b = dec.wait()?;
                    Ok(field::weave_output(a, b, h.parity, &sps3))
                });
                return match both {
                    Ok(j) => Ok(Some((Decoded::Pending(j), h.poc.min(poc)))),
                    Err(_) => Err("couldn't start a decoding thread".into()),
                };
            }
        }
        self.half = Some(field::Half { dec, poc, parity: field, frame_num });
        Ok(None)
    }

    /// Decode an access unit that starts a new random access point (preview of key frames).
    pub fn decode_key(&mut self, data: &[u8]) -> HResult<Frame> {
        self.decode(data)?.map(|f| f.0).ok_or_else(|| "access unit contains no picture".to_string())
    }

    /// Every NAL unit of an access unit (each with its length in front).
    fn read_nals(&mut self, data: &[u8], pic: &mut Option<Pic>) -> HResult<()> {
        let mut p = 0;
        while p + self.nal_len <= data.len() {
            let mut len = 0usize;
            for i in 0..self.nal_len {
                len = (len << 8) | data[p + i] as usize;
            }
            p += self.nal_len;
            if p + len > data.len() || len == 0 {
                break;
            }
            self.handle_nal(&data[p..p + len], pic)?;
            p += len;
        }
        Ok(())
    }

    fn handle_nal(&mut self, nal: &[u8], pic: &mut Option<Pic>) -> HResult<()> {
        if nal.is_empty() {
            return Ok(());
        }
        let nal_type = nal[0] & 0x1F;
        match nal_type {
            7 => {
                let (id, s) = parse_sps(&rbsp(&nal[1..]))?;
                self.sps.insert(id, s);
            }
            8 => {
                let (id, p) = parse_pps(&rbsp(&nal[1..]), &self.sps)?;
                self.pps.insert(id, p);
            }
            1 | 5 => self.decode_slice(nal, pic)?,
            _ => {}
        }
        Ok(())
    }

    /// Gaps in frame_num (8.2.5.2): each missing number becomes a
    /// "non-existing" short-term reference (sliding window), so the list
    /// order and the window stay as the encoder had them.
    fn fill_frame_num_gap(&mut self, sps: &Sps, frame_num: u32) {
        let max_fn = 1u32 << sps.log2_max_frame_num;
        let prev = self.prev_ref_frame_num;
        if frame_num == prev || frame_num == (prev + 1) % max_fn {
            return;
        }
        let count = (frame_num + max_fn - prev - 1) % max_fn;
        let max = sps.max_num_ref_frames.max(1);
        let mut f = (prev + 1) % max_fn;
        if count > max {
            // The earlier ones would only push each other (and every short-term picture) out.
            self.dpb.clear();
            let skip = count - max;
            for _ in 0..skip {
                if f < self.prev_frame_num {
                    self.prev_frame_num_offset += max_fn as i32;
                }
                self.prev_frame_num = f;
                f = (f + 1) % max_fn;
            }
        }
        while f != frame_num {
            let fnw = |r: &RefPic| if r.frame_num > f { r.frame_num as i32 - max_fn as i32 } else { r.frame_num as i32 };
            while self.dpb.len() + self.ltr.len() >= max as usize && !self.dpb.is_empty() {
                let (i, _) = self.dpb.iter().enumerate().min_by_key(|(_, r)| fnw(r)).unwrap();
                self.dpb.remove(i);
            }
            let (w, h) = (sps.width_mbs, if self.headers_only { 0 } else { sps.height_mbs });
            let n4 = w * h * 16;
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            let p = RefPic {
                id,
                poc: 0,
                frame_num: f,
                parity: 0,
                w_mbs: w,
                h_mbs: h,
                planes: {
                    let cf = sps.chroma_format_idc as usize;
                    let (cmw, cmh) = (if cf == 3 { 16 } else { 8 }, if cf == 1 { 8 } else { 16 });
                    [Buf::new(vec![0; w * 16 * h * 16]), Buf::new(vec![128; w * cmw * h * cmh]), Buf::new(vec![128; w * cmw * h * cmh])]
                },
                mv: Buf::new(vec![[[0; 2]; 2]; n4]),
                refi: Buf::new(vec![[-1; 2]; n4]),
                refid: Buf::new(vec![[-1; 2]; n4]),
                decoded: Progress::new(),
                ready: Progress::new(),
                src: ColSrc::Own,
                afrm: false,
                mbf: Buf::new(vec![0; w * h]),
                pocs: [0, 0],
            };
            p.decoded.set(usize::MAX);
            p.ready.set(usize::MAX);
            if self.fresh {
                self.stand_ins.push(id);
            }
            self.dpb.push(Arc::new(p));
            if f < self.prev_frame_num {
                self.prev_frame_num_offset += max_fn as i32;
            }
            self.prev_frame_num = f;
            f = (f + 1) % max_fn;
        }
        self.prev_ref_frame_num = (frame_num + max_fn - 1) % max_fn;
    }

    /// Whether the stand-ins left (frame numbers before and after a marking) go:
    /// after an open-GOP start the encoder drops every picture from before it
    /// by name, so stand-ins older than all those it named are for pictures it
    /// had already let go. Kept, they would shift the reference lists.
    fn stand_ins_let_go(&self, poc: i32, before: &[i32], left: &[i32]) -> bool {
        let named = before.iter().filter(|n| !left.contains(n)).min();
        poc > self.start_poc && named.is_some_and(|n| left.iter().all(|l| l < n))
    }

    /// Decoded reference picture marking (8.2.5) and POC state update.
    fn finish_picture(&mut self, pic: &mut Pic, cur: CurPic) {
        self.prev_frame_num = cur.frame_num;
        self.prev_frame_num_offset = cur.frame_num_offset;
        if cur.nal_ref_idc == 0 {
            return;
        }
        self.prev_ref_frame_num = cur.frame_num;
        let max_fn = 1i32 << cur.sps.log2_max_frame_num;
        let fnw = |r: &RefPic| if r.frame_num > cur.frame_num { r.frame_num as i32 - max_fn } else { r.frame_num as i32 };
        let mut mmco5 = false;
        // The current picture becomes long-term with this index (IDR flag, MMCO 6).
        let mut cur_long: Option<u32> = None;
        if cur.idr {
            self.dpb.clear();
            self.ltr.clear();
            if cur.idr_long {
                cur_long = Some(0);
                self.max_lt = 1;
            } else {
                self.max_lt = 0;
            }
        } else if !cur.mmco.is_empty() {
            let held = |d: &Self| -> Vec<i32> { d.dpb.iter().filter(|r| d.stand_ins.contains(&r.id)).map(|r| fnw(r)).collect() };
            let before = held(self);
            for &(op, a, b) in &cur.mmco {
                match op {
                    1 => {
                        let pic_num = cur.frame_num as i32 - (a as i32 + 1);
                        self.dpb.retain(|r| fnw(r) != pic_num);
                    }
                    2 => self.ltr.retain(|(i, _)| *i != a),
                    3 => {
                        let pic_num = cur.frame_num as i32 - (a as i32 + 1);
                        if let Some(k) = self.dpb.iter().position(|r| fnw(r) == pic_num) {
                            let p = self.dpb.remove(k);
                            self.ltr.retain(|(i, _)| *i != b);
                            self.ltr.push((b, p));
                        }
                    }
                    4 => {
                        self.max_lt = a;
                        self.ltr.retain(|(i, _)| *i < a);
                    }
                    5 => {
                        self.dpb.clear();
                        self.ltr.clear();
                        self.max_lt = 0;
                        mmco5 = true;
                    }
                    6 => {
                        self.ltr.retain(|(i, _)| *i != a);
                        cur_long = Some(a);
                    }
                    _ => {}
                }
            }
            if self.stand_ins_let_go(cur.poc, &before, &held(self)) {
                let gone = std::mem::take(&mut self.stand_ins);
                self.dpb.retain(|r| !gone.contains(&r.id));
            }
        } else {
            // Sliding window: the oldest short-term picture goes when the buffer is full.
            let max = cur.sps.max_num_ref_frames.max(1) as usize;
            while self.dpb.len() + self.ltr.len() >= max && !self.dpb.is_empty() {
                let (i, _) = self.dpb.iter().enumerate().min_by_key(|(_, r)| fnw(r)).unwrap();
                self.dpb.remove(i);
            }
        }
        let poc = if mmco5 { 0 } else { cur.poc };
        if mmco5 {
            self.prev_ref_poc_msb = 0;
            self.prev_ref_poc_lsb = 0;
            self.prev_frame_num = 0;
            self.prev_frame_num_offset = 0;
            self.prev_ref_frame_num = 0;
        } else {
            self.prev_ref_poc_msb = cur.poc_msb;
            self.prev_ref_poc_lsb = cur.poc_lsb;
        }
        // Nothing else holds the picture yet: its order and number are set here.
        if let Some(m) = Arc::get_mut(&mut pic.shared) {
            m.poc = poc;
            m.frame_num = if mmco5 { 0 } else { cur.frame_num };
        }
        match cur_long {
            Some(idx) => self.ltr.push((idx, pic.shared.clone())),
            None => self.dpb.push(pic.shared.clone()),
        }
    }

    /// Picture order count (8.2.1) for POC types 0, 1 and 2 (frames).
    #[allow(clippy::too_many_arguments)]
    fn picture_order(&self, sps: &Sps, idr: bool, nal_ref_idc: u8, frame_num: u32, lsb: i32, delta_bottom: i32, delta_poc: [i32; 2]) -> (i32, i32, i32, i32) {
        if sps.poc_type == 0 {
            let (pm, pl) = if idr { (0, 0) } else { (self.prev_ref_poc_msb, self.prev_ref_poc_lsb) };
            let max = 1i32 << sps.log2_max_poc_lsb;
            let msb = if lsb < pl && pl - lsb >= max / 2 {
                pm + max
            } else if lsb > pl && lsb - pl > max / 2 {
                pm - max
            } else {
                pm
            };
            let top = msb + lsb;
            (top.min(top + delta_bottom), msb, lsb, 0)
        } else {
            let max_fn = 1i32 << sps.log2_max_frame_num;
            let off = if idr {
                0
            } else if self.prev_frame_num > frame_num {
                self.prev_frame_num_offset + max_fn
            } else {
                self.prev_frame_num_offset
            };
            if sps.poc_type == 1 {
                // 8.2.1.2: the expected count from the cycle of reference offsets.
                let n = sps.offset_ref_frame.len() as i32;
                let mut abs = if n != 0 { off + frame_num as i32 } else { 0 };
                if nal_ref_idc == 0 && abs > 0 {
                    abs -= 1;
                }
                let mut expected = 0i32;
                if abs > 0 {
                    let cycle: i32 = sps.offset_ref_frame.iter().sum();
                    let (cnt, inc) = ((abs - 1) / n, (abs - 1) % n);
                    expected = cnt.wrapping_mul(cycle);
                    for o in &sps.offset_ref_frame[..=inc as usize] {
                        expected = expected.wrapping_add(*o);
                    }
                }
                if nal_ref_idc == 0 {
                    expected += sps.offset_non_ref;
                }
                let top = expected + delta_poc[0];
                let bottom = top + sps.offset_top_bottom + delta_poc[1];
                return (top.min(bottom), 0, 0, off);
            }
            let t = if idr {
                0
            } else if nal_ref_idc == 0 {
                2 * (off + frame_num as i32) - 1
            } else {
                2 * (off + frame_num as i32)
            };
            (t, 0, 0, off)
        }
    }

    /// Initial reference picture lists (8.2.4.2) plus modifications (8.2.4.3).
    fn build_lists(&self, cur: &CurPic, slice_type: u32, num_ref: [usize; 2], mods: &[Vec<(u32, u32)>; 2]) -> HResult<([Vec<Arc<RefPic>>; 2], [Vec<bool>; 2])> {
        let mut long: Vec<(u32, Arc<RefPic>)> = self.ltr.clone();
        long.sort_by_key(|(i, _)| *i);
        let long: Vec<Arc<RefPic>> = long.into_iter().map(|(_, p)| p).collect();
        let max_fn = 1i32 << cur.sps.log2_max_frame_num;
        let fnw = |r: &RefPic| if r.frame_num > cur.frame_num { r.frame_num as i32 - max_fn } else { r.frame_num as i32 };
        let mut lists: [Vec<Arc<RefPic>>; 2] = [Vec::new(), Vec::new()];
        if slice_type == 0 {
            let mut l0 = self.dpb.clone();
            l0.sort_by_key(|r| std::cmp::Reverse(fnw(r)));
            l0.extend(long.iter().cloned());
            lists[0] = l0;
        } else {
            let mut before: Vec<_> = self.dpb.iter().filter(|r| r.poc < cur.poc).cloned().collect();
            let mut after: Vec<_> = self.dpb.iter().filter(|r| r.poc > cur.poc).cloned().collect();
            before.sort_by_key(|r| std::cmp::Reverse(r.poc));
            after.sort_by_key(|r| r.poc);
            let mut l0 = before.clone();
            l0.extend(after.iter().cloned());
            l0.extend(long.iter().cloned());
            let mut l1 = after;
            l1.extend(before);
            l1.extend(long.iter().cloned());
            if l1.len() > 1 && l1.iter().zip(l0.iter()).all(|(a, b)| a.id == b.id) {
                l1.swap(0, 1);
            }
            lists = [l0, l1];
        }
        for list in 0..2 {
            let mut pred = cur.frame_num as i32;
            for (idx, &(op, v)) in mods[list].iter().enumerate() {
                let p = if op == 2 {
                    self.ltr.iter().find(|(i, _)| *i == v).map(|(_, p)| p.clone()).ok_or("reference list modification names a missing long-term picture")?
                } else {
                    let abs = v as i32 + 1;
                    let mut nw = if op == 0 { pred - abs } else { pred + abs };
                    if nw < 0 {
                        nw += max_fn;
                    } else if nw >= max_fn {
                        nw -= max_fn;
                    }
                    pred = nw;
                    let pic_num = if nw > cur.frame_num as i32 { nw - max_fn } else { nw };
                    self.dpb.iter().find(|r| fnw(r) == pic_num).ok_or("reference list modification names a missing picture")?.clone()
                };
                let l = &mut lists[list];
                l.insert(idx.min(l.len()), p.clone());
                let mut k = idx + 1;
                while k < l.len() {
                    if l[k].id == p.id {
                        l.remove(k);
                    } else {
                        k += 1;
                    }
                }
            }
            lists[list].truncate(num_ref[list]);
        }
        let is_long = |p: &Arc<RefPic>| self.ltr.iter().any(|(_, q)| q.id == p.id);
        let lt = [lists[0].iter().map(is_long).collect(), lists[1].iter().map(is_long).collect()];
        Ok((lists, lt))
    }

    fn decode_slice(&mut self, nal: &[u8], pic: &mut Option<Pic>) -> HResult<()> {
        let nal_ref_idc = (nal[0] >> 5) & 3;
        let idr = nal[0] & 0x1F == 5;
        // (Headers only: they end long before this; the rest stays as it came.)
        let d = rbsp(&nal[1..if self.headers_only { nal.len().min(8192) } else { nal.len() }]);
        let mut r = BitReader::new(&d);
        let first_mb = r.ue() as usize;
        let slice_type = match r.ue() % 5 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => return Err("SP/SI slices are not supported".into()),
        };
        let pps_id = r.ue();
        let pps = self.pps.get(&pps_id).cloned().ok_or("missing PPS")?;
        let sps = self.sps.get(&pps.sps_id).cloned().ok_or("missing SPS")?;
        let frame_num = r.f(sps.log2_max_frame_num);
        let mut field = 0u8;
        if !sps.frame_mbs_only
            && r.flag() {
                field = if r.flag() { 2 } else { 1 };
            }
        if idr {
            r.ue(); // idr_pic_id
        }
        let (mut poc_lsb, mut delta_bottom) = (0, 0);
        let mut delta_poc = [0i32; 2];
        if sps.poc_type == 0 {
            poc_lsb = r.f(sps.log2_max_poc_lsb) as i32;
            if pps.bottom_field_pic_order && field == 0 {
                delta_bottom = se(&mut r);
            }
        } else if sps.poc_type == 1 && !sps.delta_poc_zero {
            delta_poc[0] = se(&mut r);
            if pps.bottom_field_pic_order && field == 0 {
                delta_poc[1] = se(&mut r);
            }
        }
        if pps.redundant_pic_cnt_present && r.ue() != 0 {
            return Ok(()); // redundant slice: the primary one is enough
        }
        let mut direct_spatial = true;
        if slice_type == 1 {
            direct_spatial = r.flag();
        }
        let mut num_ref = [pps.num_ref_idx_l0 as usize, pps.num_ref_idx_l1 as usize];
        if slice_type != 2 && r.flag() {
            num_ref[0] = r.ue() as usize + 1;
            if slice_type == 1 {
                num_ref[1] = r.ue() as usize + 1;
            }
        }
        if slice_type != 1 {
            num_ref[1] = 0;
        }
        if slice_type == 2 {
            num_ref[0] = 0;
        }
        if num_ref[0] > MAX_REFS || num_ref[1] > MAX_REFS {
            return Err("too many reference indices".into());
        }
        let mut mods: [Vec<(u32, u32)>; 2] = [Vec::new(), Vec::new()];
        if slice_type != 2 {
            for list in 0..if slice_type == 1 { 2 } else { 1 } {
                if r.flag() {
                    loop {
                        let op = r.ue();
                        if op == 3 {
                            break;
                        }
                        if op > 5 || mods[list].len() > 64 || r.overrun() {
                            return Err("invalid reference list modification".into());
                        }
                        mods[list].push((op, r.ue()));
                    }
                }
            }
        }
        // pred_weight_table (7.3.3.2)
        let mut wmode = 0u8;
        let (mut luma_denom, mut chroma_denom) = (0, 0);
        let mut lw = [[[1, 0]; MAX_REFS]; 2];
        let mut cw = [[[[1, 0]; 2]; MAX_REFS]; 2];
        if (pps.weighted_pred && slice_type == 0) || (pps.weighted_bipred_idc == 1 && slice_type == 1) {
            wmode = 1;
            luma_denom = r.ue() as i32;
            chroma_denom = r.ue() as i32;
            if luma_denom > 7 || chroma_denom > 7 {
                return Err("invalid weight denominator".into());
            }
            for list in 0..if slice_type == 1 { 2 } else { 1 } {
                for i in 0..num_ref[list] {
                    lw[list][i] = [1 << luma_denom, 0];
                    if r.flag() {
                        lw[list][i] = [se(&mut r), se(&mut r)];
                    }
                    cw[list][i] = [[1 << chroma_denom, 0]; 2];
                    if r.flag() {
                        for j in 0..2 {
                            cw[list][i][j] = [se(&mut r), se(&mut r)];
                        }
                    }
                }
            }
        } else if pps.weighted_bipred_idc == 2 && slice_type == 1 {
            wmode = 2;
        }
        // dec_ref_pic_marking (7.3.3.3)
        let mut mmco = Vec::new();
        let mut idr_long = false;
        if nal_ref_idc != 0 {
            if idr {
                r.flag(); // no_output_of_prior_pics
                idr_long = r.flag();
            } else if r.flag() {
                loop {
                    let op = r.ue();
                    if op == 0 {
                        break;
                    }
                    // (1, 3: difference_of_pic_nums_minus1; 2: long_term_pic_num;
                    // 3, 6: long_term_frame_idx; 4: max_long_term_frame_idx_plus1.)
                    let a = if matches!(op, 1..=4 | 6) { r.ue() } else { 0 };
                    let b = if op == 3 { r.ue() } else { 0 };
                    if op > 6 || mmco.len() > 64 || r.overrun() {
                        return Err("invalid reference marking".into());
                    }
                    mmco.push((op, a, b));
                }
            }
        }
        let cabac_init_idc = if slice_type != 2 && pps.cabac { r.ue() } else { 0 };
        if cabac_init_idc > 2 {
            return Err("invalid cabac_init_idc".into());
        }
        let qp = pps.pic_init_qp + se(&mut r);
        let (mut disable, mut ao, mut bo) = (0, 0, 0);
        if pps.deblocking_control_present {
            disable = r.ue();
            if disable != 1 {
                ao = se(&mut r) * 2;
                bo = se(&mut r) * 2;
            }
        }
        if pic.is_none() {
            let interlaced = !sps.frame_mbs_only;
            // The second field of a pair: the first one (opposite parity, same frame_num) just came.
            let second = field != 0 && self.half.as_ref().is_some_and(|h| h.frame_num == frame_num && h.parity != field);
            if idr && !second {
                self.dpb.clear();
                self.stores.clear();
                self.prev_ref_frame_num = 0;
            } else if !idr && !second {
                if interlaced {
                    self.gap_interlaced(&sps, frame_num);
                } else {
                    self.fill_frame_num_gap(&sps, frame_num);
                }
            }
            let (poc, poc_msb, poc_lsb, frame_num_offset, top_poc, bot_poc) = if interlaced {
                let (t, b, msb, lsb, off) = self.poc_interlaced(&sps, idr, nal_ref_idc, frame_num, poc_lsb, delta_bottom, delta_poc, field);
                let poc = match field {
                    1 => t,
                    2 => b,
                    _ => t.min(b),
                };
                (poc, msb, lsb, off, t, b)
            } else {
                let (poc, msb, lsb, off) = self.picture_order(&sps, idr, nal_ref_idc, frame_num, poc_lsb, delta_bottom, delta_poc);
                (poc, msb, lsb, off, poc, poc)
            };
            if std::mem::take(&mut self.fresh) {
                self.start_poc = poc;
                // The stand-ins are for pictures shown long before this one.
                let long_ago = poc.saturating_sub(1 << 16);
                for p in self.dpb.iter_mut().filter_map(Arc::get_mut) {
                    p.poc = long_ago;
                }
                for s in self.stores.iter_mut() {
                    s.poc = [long_ago; 2];
                    if let Some(p) = s.frame.as_mut().and_then(Arc::get_mut) {
                        (p.poc, p.pocs) = (long_ago, [long_ago; 2]);
                    }
                }
            }
            let id = self.next_id;
            self.next_id = self.next_id.wrapping_add(1).max(1);
            self.cur = Some(CurPic { nal_ref_idc, idr, frame_num, frame_num_offset, poc, poc_msb, poc_lsb, mmco, idr_long, field, second, top_poc, bot_poc, sps: sps.clone() });
            let mut p = if self.headers_only { Pic::with_height(&sps, &pps, id, 0) } else if field != 0 { Pic::with_height(&sps, &pps, id, sps.height_mbs / 2) } else { Pic::new(&sps, &pps, id) };
            p.field = field != 0;
            p.mbaff = sps.mbaff && field == 0;
            if p.mbaff {
                p.par = true; // (rows aren't finished in order: no deblocking behind)
                if let Some(m) = Arc::get_mut(&mut p.shared) {
                    m.afrm = true;
                }
            }
            *pic = Some(p);
        }
        let cur = self.cur.take().ok_or("slice without picture")?;
        let built = if slice_type == 2 {
            Ok(([Vec::new(), Vec::new()], [Vec::new(), Vec::new()]))
        } else if cur.sps.frame_mbs_only {
            self.build_lists(&cur, slice_type, num_ref, &mods)
        } else {
            self.lists_interlaced(&cur, slice_type, num_ref, &mods)
        };
        self.cur = Some(cur);
        let (lists, long_term) = built?;
        let ref_store = if slice_type == 1 && !sps.frame_mbs_only { self.ref_store_map() } else { Vec::new() };
        let frame_pic = self.cur.as_ref().is_some_and(|c| c.field == 0);
        let mfields = if sps.mbaff && frame_pic && slice_type != 2 { self.mbaff_fields(&lists)? } else { [Vec::new(), Vec::new()] };
        let cur = self.cur.as_ref().ok_or("slice without picture")?;
        if slice_type == 1 && lists[1].is_empty() {
            return Err("B slice without a list 1 reference".into());
        }
        let slice = Slice {
            constrained_intra: pps.constrained_intra_pred,
            first_mb,
            slice_type,
            qp,
            disable_deblock: disable,
            alpha_off: ao,
            beta_off: bo,
            num_ref,
            lists,
            long_term,
            direct_spatial,
            direct_8x8_inference: sps.direct_8x8_inference,
            wmode,
            luma_denom,
            chroma_denom,
            lw,
            cw,
            cur_poc: cur.poc,
            parity: cur.field,
            ref_store,
            mfields,
            field_poc: [cur.top_poc, cur.bot_poc],
            scale4: pps.scale4,
            scale8: pps.scale8.0,
        };
        let bitpos = r.bit_pos();
        let model = if slice_type == 2 { 0 } else { cabac_init_idc as usize + 1 };
        #[cfg(any(target_os = "linux", test))]
        let pps_id = (pps_id, if self.headers_only { nal.to_vec() } else { Vec::new() });
        self.jobs.push(SliceJob {
            d,
            bitpos,
            model,
            slice,
            pps,
            #[cfg(any(target_os = "linux", test))]
            sent: pps_id,
        });
        Ok(())
    }
}

/// A parsed slice header whose slice data is still to be decoded.
struct SliceJob {
    d: Vec<u8>,
    /// Bit position of the slice data in `d`.
    bitpos: usize,
    /// CABAC context initialisation table (0 for I slices, cabac_init_idc + 1 otherwise).
    model: usize,
    slice: Slice,
    pps: Pps,
    /// The picture header's id, and with `headers_only` the slice as it came.
    #[cfg(any(target_os = "linux", test))]
    sent: (u32, Vec<u8>),
}

/// Decodes a picture: its slices on this thread, deblocking on another one
/// macroblock row behind (row r once row r + 1 is rebuilt, since intra
/// prediction reads the unfiltered samples above), which publishes the rows
/// that are final for later pictures.
fn decode_picture(mut pic: Pic, jobs: Vec<SliceJob>, sps: &Sps, light: bool) -> HResult<Frame> {
    let shared = pic.shared.clone();
    // However this ends (an error, a panic), pictures waiting on this one go on.
    struct Done<'a>(&'a RefPic);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.decoded.set(usize::MAX);
            self.0.ready.set(usize::MAX);
        }
    }
    let done = Done(&shared);
    let ptr = PicPtr(&pic as *const Pic);
    let res = std::thread::scope(|s| -> HResult<()> {
        let ptr = &ptr;
        let follower = std::thread::Builder::new().name("tiephoid-h264-deblock".into()).spawn_scoped(s, move || {
            // SAFETY: the deblocking reads macroblock rows the slices have
            // finished (r and r - 1 once r + 1 is done) and writes only their
            // samples; the slices touch later rows only.
            deblock_behind(unsafe { &*ptr.0 }, light)
        });
        // A panic in a slice must free the deblocking thread too, before the
        // scope waits for it (else the picture never finishes).
        struct Decoded<'a>(&'a RefPic);
        impl Drop for Decoded<'_> {
            fn drop(&mut self) {
                self.0.decoded.set(usize::MAX);
            }
        }
        let decoded = Decoded(&shared);
        let mut r = Ok(());
        // Several slices in order (each ends where the next starts): decoded
        // side by side, each on its own thread (nothing is predicted across
        // a slice's edge; the deblocking then runs over the whole picture).
        // (TIEPHOID_H264_SERIAL: one after another, for comparing.)
        static SERIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let side_by_side = !pic.mbaff
            && jobs.len() > 1
            && jobs.windows(2).all(|w| w[0].slice.first_mb < w[1].slice.first_mb)
            && super::pool::threads() > 1
            && !*SERIAL.get_or_init(|| std::env::var_os("TIEPHOID_H264_SERIAL").is_some());
        if side_by_side {
            pic.par = true;
            let ends: Vec<usize> = jobs.iter().skip(1).map(|j| j.slice.first_mb).chain(std::iter::once(usize::MAX)).collect();
            let pm = PicMut(&mut pic as *mut Pic);
            let pm = &pm;
            let errs: Vec<std::sync::Mutex<Option<String>>> = jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
            std::thread::scope(|s2| {
                for (k, j) in jobs.iter().enumerate() {
                    let (end, errs) = (ends[k], &errs);
                    let run = move || {
                        // SAFETY: each slice writes only its own macroblocks
                        // (it stops at the next slice's first one) and reads
                        // others only to find them unavailable (another slice).
                        let pic = unsafe { &mut *pm.0 };
                        if let Err(e) = run_slice(pic, j, end) {
                            *errs[k].lock().unwrap_or_else(|p| p.into_inner()) = Some(e.to_string());
                        }
                    };
                    if k + 1 == jobs.len() || std::thread::Builder::new().name("tiephoid-h264-slice".into()).spawn_scoped(s2, run).is_err() {
                        run();
                    }
                }
            });
            if let Some(e) = errs.into_iter().find_map(|m| m.into_inner().unwrap_or_else(|p| p.into_inner())) {
                r = Err(e);
            }
        } else {
            for j in &jobs {
                if let Err(e) = run_slice(&mut pic, j, usize::MAX) {
                    r = Err(e);
                    break;
                }
            }
        }
        drop(decoded);
        match follower {
            Ok(h) => {
                // A deblock panic used to be ignored after crash.log, so export
                // looked like a quiet failure with missing / broken pictures.
                if h.join().is_err() {
                    r = Err("video deblocking crashed".into());
                }
            }
            Err(_) => deblock_behind(&pic, light),
        }
        r
    });
    drop(done);
    res?;
    Ok(output(&pic, sps))
}

/// The picture written by its slices side by side (see decode_picture).
struct PicMut(*mut Pic);
// SAFETY: the Pic outlives every slice thread (joined before drop); each slice
// only writes its own macroblocks / publishes progress before others read them.
unsafe impl Send for PicMut {}
unsafe impl Sync for PicMut {}

/// The picture shared with its deblocking thread (see decode_picture).
struct PicPtr(*const Pic);
// SAFETY: the Pic outlives the deblock thread; readers only see rows published finished.
unsafe impl Send for PicPtr {}
unsafe impl Sync for PicPtr {}

/// Deblocks the picture row by row behind its decoding and publishes the
/// final rows: after row r, luma rows up to 16 r + 13 (row r + 1's top edge
/// still changes the 3 rows above it; chroma 1).
fn deblock_behind(pic: &Pic, light: bool) {
    let (w, h) = (pic.w_mbs, pic.h_mbs);
    let sh = &pic.shared;
    let planes = DeblockPlanes { p: [0, 1, 2].map(|i| (sh.planes[i].p, sh.planes[i].n)) };
    set_maxv(pic.bd);
    if pic.mbaff {
        // MBAFF: after the whole picture, in decoding order (see deblock_mbaff).
        sh.decoded.wait(usize::MAX);
        if !light {
            deblock_mbaff(pic, &planes);
        }
        sh.ready.set(usize::MAX);
        return;
    }
    // Slices decoded side by side (all done before this goes on): the rows
    // on several threads as a wavefront, each macroblock once the row above
    // is two ahead (its left and top edges change the samples it reads).
    // (TIEPHOID_H264_SERIAL=1: one row after another, for comparing.)
    static SERIAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    sh.decoded.wait(1.min(h));
    let n = super::pool::threads().min(h);
    if pic.par && !light && n > 1 && !*SERIAL.get_or_init(|| std::env::var_os("TIEPHOID_H264_SERIAL").is_some()) {
        sh.decoded.wait(usize::MAX);
        use std::sync::atomic::{AtomicUsize, Ordering};
        let done: Vec<AtomicUsize> = (0..h).map(|_| AtomicUsize::new(0)).collect();
        let (planes, done) = (&planes, &done);
        std::thread::scope(|s| {
            for k in 0..n {
                let bd = pic.bd;
                let run = move || {
                    set_maxv(bd);
                    for r in (k..h).step_by(n) {
                        for c in 0..w {
                            if r > 0 {
                                let need = (c + 2).min(w);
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
                            deblock_mb(pic, planes, r * w + c);
                            done[r].store(c + 1, Ordering::Release);
                        }
                    }
                };
                if k + 1 == n || std::thread::Builder::new().name("tiephoid-h264-deblock-row".into()).spawn_scoped(s, run).is_err() {
                    run();
                }
            }
        });
        sh.ready.set(usize::MAX);
        return;
    }
    for r in 0..h {
        sh.decoded.wait((r + 2).min(h));
        if !light {
            for c in 0..w {
                deblock_mb(pic, &planes, r * w + c);
            }
        }
        sh.ready.set(if r + 1 == h { usize::MAX } else { 16 * r + 13 });
    }
}

fn run_slice(pic: &mut Pic, job: &SliceJob, end: usize) -> HResult<()> {
    set_maxv(pic.bd);
    let mut r = BitReader::new(&job.d);
    r.skip(job.bitpos);
    if !job.pps.cabac {
        let stop = rbsp_stop_bit(&job.d);
        let mut cv = Cavlc { r, stop };
        if pic.mbaff {
            return decode_slice_data_cavlc_mbaff(&mut cv, pic, &job.pps, &job.slice);
        }
        return decode_slice_data_cavlc(&mut cv, pic, &job.pps, &job.slice, end);
    }
    // cabac_alignment_one_bit
    r.byte_align();
    let mut cab = Cabac { r, range: 0, offset: 0, ctx: [(0, 0); 1024] };
    cab.init_contexts(job.slice.qp, job.model);
    cab.init_engine();
    if pic.mbaff {
        return decode_slice_data_mbaff(&mut cab, pic, &job.pps, &job.slice);
    }
    decode_slice_data(&mut cab, pic, &job.pps, &job.slice, end)
}

/// A picture handed back by [`H264Decoder::decode_parallel`].
pub enum Decoded {
    Ready(Frame),
    /// A non-reference picture still being decoded on its own thread.
    Pending(std::thread::JoinHandle<HResult<Frame>>),
}

impl Decoded {
    pub fn is_ready(&self) -> bool {
        match self {
            Decoded::Ready(_) => true,
            Decoded::Pending(h) => h.is_finished(),
        }
    }

    pub fn wait(self) -> HResult<Frame> {
        match self {
            Decoded::Ready(f) => Ok(f),
            Decoded::Pending(h) => h.join().unwrap_or_else(|_| Err("decoder thread failed".to_string())),
        }
    }
}

/// Optional stage timings (TIEPHOID_PROF=1), printed every 50 pictures.
mod prof {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::time::Duration;
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static T: [AtomicU64; 5] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
    pub fn on() -> bool {
        *ON.get_or_init(|| std::env::var("TIEPHOID_PROF").is_ok())
    }
    /// Add time spent in motion compensation (part of "slices").
    pub fn mc(d: Duration) {
        T[3].fetch_add(d.as_nanos() as u64, Relaxed);
    }
    pub fn frame(slices: Duration, deblock: Duration, out: Duration) {
        if !on() {
            return;
        }
        T[0].fetch_add(slices.as_nanos() as u64, Relaxed);
        T[1].fetch_add(deblock.as_nanos() as u64, Relaxed);
        T[2].fetch_add(out.as_nanos() as u64, Relaxed);
        let n = T[4].fetch_add(1, Relaxed) + 1;
        if n.is_multiple_of(50) {
            let ms = |i: usize| T[i].swap(0, Relaxed) as f64 / 50.0 / 1e6;
            let (s, d, o, m) = (ms(0), ms(1), ms(2), ms(3));
            eprintln!("h264 per picture: slices {s:.2} ms (of which MC {m:.2}), deblock {d:.2} ms, output {o:.2} ms");
        }
    }
}

fn output(pic: &Pic, sps: &Sps) -> Frame {
    let (cl, cr, ct, cb) = sps.crop;
    let w = pic.w_mbs * 16 - cl - cr;
    let h = pic.h_mbs * 16 - ct - cb;
    let (sx, sy) = (pic.cf != 3, pic.cf == 1);
    let mut planes = Vec::new();
    for (i, src) in [&pic.y, &pic.u, &pic.v].iter().enumerate() {
        let (ss, sh, ox, oy) = if i == 0 {
            (pic.ys(), pic.h_mbs * 16, cl, ct)
        } else {
            let (ox, oy) = if pic.cf == 3 { (cl, ct) } else { (cl / 2, ct * pic.cmh() / 16) };
            (pic.cs(), pic.h_mbs * pic.cmh(), ox, oy)
        };
        // Full-resolution luma (i == 0) and 4:4:4 chroma (cf == 3) use the same crop.
        let pw = ss - ox - if i == 0 || pic.cf == 3 { cr } else { cr / 2 };
        let ph = sh - oy - if i == 0 || pic.cf == 3 { cb } else { cb * pic.cmh() / 16 };
        let mut data = vec![0u16; pw * ph];
        for (y, row) in data.chunks_exact_mut(pw).enumerate() {
            let s = &src[(y + oy) * ss + ox..(y + oy) * ss + ox + pw];
            for (d, v) in row.iter_mut().zip(s) {
                *d = *v;
            }
        }
        planes.push(Plane { data, stride: pw, width: pw, height: ph });
    }
    Frame { planes, width: w, height: h, bit_depth: pic.bd as u8, sub_x: sx, sub_y: sy }
}

// ---------------------------------------------------------------------------
// Slice data (7.3.4 / 7.3.5), CABAC

fn decode_slice_data(c: &mut Cabac, pic: &mut Pic, pps: &Pps, sl: &Slice, end: usize) -> HResult<()> {
    // (`end`: where the next slice starts when slices run side by side.)
    let total = (pic.w_mbs * pic.h_mbs).min(end);
    let mut addr = sl.first_mb;
    let mut qp = sl.qp;
    let mut last_dqp = 0i32;
    let slice_id = sl.first_mb as u32 + 1;
    loop {
        if addr >= total {
            return Err("macroblock address past end of picture".into());
        }
        let skip = if sl.slice_type != 2 {
            let cond = |a: Option<usize>| a.map(|a| !pic.mbs[a].skip).unwrap_or(false) as usize;
            let inc = cond(nb(pic, addr, -1, 0, slice_id)) + cond(nb(pic, addr, 0, -1, slice_id));
            c.decision(if sl.slice_type == 0 { 11 } else { 24 } + inc) == 1
        } else {
            false
        };
        let mb = if skip {
            skip_mb(pic, sl, addr, slice_id)?;
            last_dqp = 0;
            pic.mbs[addr].qp = qp;
            MbData::new(MbKind::Inter, qp)
        } else {
            parse_mb(c, pic, pps, sl, addr, slice_id, &mut qp, &mut last_dqp)?
        };
        reconstruct_mb(pic, sl, addr, &mb)?;
        set_deblock_params(pic, sl, addr);
        if c.terminate() == 1 {
            break;
        }
        addr += 1;
    }
    Ok(())
}

/// MBAFF: mb_field_decoding_flag inferred for the pair whose top macroblock is
/// `top` (7.4.4): the left pair's in the same slice, else the upper pair's, else frame.
fn infer_field(pic: &Pic, top: usize, slice: u32) -> bool {
    let w = pic.w_mbs;
    let ok = |t: usize| pic.mbs[t].slice == slice && pic.mbs[t].kind != MbKind::None;
    if !top.is_multiple_of(w) && ok(top - 1) {
        return pic.mbs[top - 1].field;
    }
    if top >= 2 * w && ok(top - 2 * w) {
        return pic.mbs[top - 2 * w].field;
    }
    false
}

/// MBAFF: both macroblocks of the pair at `top` are frame / field macroblocks.
fn set_pair_field(pic: &mut Pic, top: usize, field: bool, slice: u32) {
    let w = pic.w_mbs;
    for a in [top, top + w] {
        pic.mbs[a].field = field;
        pic.mbf[a] = field as u8;
        let _ = slice;
    }
}

/// Slice data of an MBAFF frame with CABAC (7.3.4): macroblock pairs, each
/// with its mb_field_decoding_flag (read with the first coded macroblock of the
/// pair, else inferred); a skipped top macroblock waits for the bottom's flag.
fn decode_slice_data_mbaff(c: &mut Cabac, pic: &mut Pic, pps: &Pps, sl: &Slice) -> HResult<()> {
    let w = pic.w_mbs;
    let pairs = w * pic.h_mbs / 2;
    let mut k = sl.first_mb;
    let mut qp = sl.qp;
    let mut last_dqp = 0i32;
    let slice_id = sl.first_mb as u32 + 1;
    let skip_flag = |c: &mut Cabac, pic: &Pic, addr: usize| -> bool {
        let cond = |a: Option<usize>| a.map(|a| !pic.mbs[a].skip).unwrap_or(false) as usize;
        let inc = cond(nb(pic, addr, -1, 0, slice_id)) + cond(nb(pic, addr, 0, -1, slice_id));
        c.decision(if sl.slice_type == 0 { 11 } else { 24 } + inc) == 1
    };
    let field_flag = |c: &mut Cabac, pic: &Pic, top: usize| -> bool {
        let ok = |t: usize| pic.mbs[t].slice == slice_id && pic.mbs[t].kind != MbKind::None && pic.mbs[t].field;
        let a = !top.is_multiple_of(w) && ok(top - 1);
        let b = top >= 2 * w && ok(top - 2 * w);
        c.decision(70 + a as usize + b as usize) == 1
    };
    loop {
        if k >= pairs {
            return Err("macroblock address past end of picture".into());
        }
        let top = 2 * (k / w) * w + k % w;
        let bot = top + w;
        let inferred = infer_field(pic, top, slice_id);
        set_pair_field(pic, top, inferred, slice_id);
        let p_or_b = sl.slice_type != 2;
        let skip_t = p_or_b && skip_flag(c, pic, top);
        let mut skip_b = None;
        if skip_t {
            // The bottom's skip flag (and its field flag) come before the top is decoded.
            pic.mbs[top].slice = slice_id;
            pic.mbs[top].kind = MbKind::Inter;
            pic.mbs[top].skip = true;
            let sb = skip_flag(c, pic, bot);
            skip_b = Some(sb);
            let f = if sb { inferred } else { field_flag(c, pic, top) };
            set_pair_field(pic, top, f, slice_id);
            skip_mb(pic, sl, top, slice_id)?;
            last_dqp = 0;
            pic.mbs[top].qp = qp;
            reconstruct_mb(pic, sl, top, &MbData::new(MbKind::Inter, qp))?;
        } else {
            let f = field_flag(c, pic, top);
            set_pair_field(pic, top, f, slice_id);
            let mb = parse_mb(c, pic, pps, sl, top, slice_id, &mut qp, &mut last_dqp)?;
            reconstruct_mb(pic, sl, top, &mb)?;
        }
        set_deblock_params(pic, sl, top);
        let sb = match skip_b {
            Some(v) => v,
            None => p_or_b && skip_flag(c, pic, bot),
        };
        if sb {
            skip_mb(pic, sl, bot, slice_id)?;
            last_dqp = 0;
            pic.mbs[bot].qp = qp;
            reconstruct_mb(pic, sl, bot, &MbData::new(MbKind::Inter, qp))?;
        } else {
            let mb = parse_mb(c, pic, pps, sl, bot, slice_id, &mut qp, &mut last_dqp)?;
            reconstruct_mb(pic, sl, bot, &mb)?;
        }
        set_deblock_params(pic, sl, bot);
        if c.terminate() == 1 {
            break;
        }
        k += 1;
    }
    Ok(())
}

/// Slice data of an MBAFF frame with CAVLC (7.3.4): as `decode_slice_data_mbaff`,
/// with skip runs (a run ending on a top macroblock: the bottom's field flag
/// is read before the top is decoded).
fn decode_slice_data_cavlc_mbaff(c: &mut Cavlc, pic: &mut Pic, pps: &Pps, sl: &Slice) -> HResult<()> {
    let w = pic.w_mbs;
    let total = w * pic.h_mbs;
    let mut cur = 2 * sl.first_mb; // CurrMbAddr: 2 x pair + bottom
    let mut qp = sl.qp;
    let mut last_dqp = 0i32;
    let slice_id = sl.first_mb as u32 + 1;
    let slot = |a: usize| 2 * (a / 2 / w) * w + (a / 2) % w + (a % 2) * w;
    let mut pre_read: Option<bool> = None;
    loop {
        let mut prev_skipped = false;
        if sl.slice_type != 2 {
            let run = c.r.ue() as usize;
            if run > total {
                return Err("invalid mb_skip_run".into());
            }
            prev_skipped = run > 0;
            for i in 0..run {
                if cur >= total {
                    return Err("macroblock address past end of picture".into());
                }
                let addr = slot(cur);
                if cur.is_multiple_of(2) {
                    let inferred = infer_field(pic, addr, slice_id);
                    // The bottom coded next: its field flag is the next thing in the stream.
                    let f = if i + 1 == run && c.more_data() {
                        let f = c.r.flag();
                        pre_read = Some(f);
                        f
                    } else {
                        inferred
                    };
                    set_pair_field(pic, addr, f, slice_id);
                }
                skip_mb(pic, sl, addr, slice_id)?;
                pic.mbs[addr].qp = qp;
                reconstruct_mb(pic, sl, addr, &MbData::new(MbKind::Inter, qp))?;
                set_deblock_params(pic, sl, addr);
                cur += 1;
            }
            if run > 0 && !c.more_data() {
                break;
            }
        }
        if cur >= total {
            return Err("macroblock address past end of picture".into());
        }
        let addr = slot(cur);
        if cur.is_multiple_of(2) {
            let f = c.r.flag();
            set_pair_field(pic, addr, f, slice_id);
        } else if prev_skipped {
            let f = match pre_read.take() {
                Some(f) => f,
                None => c.r.flag(),
            };
            set_pair_field(pic, addr - w, f, slice_id);
        }
        pre_read = None;
        let mb = parse_mb(c, pic, pps, sl, addr, slice_id, &mut qp, &mut last_dqp)?;
        reconstruct_mb(pic, sl, addr, &mb)?;
        set_deblock_params(pic, sl, addr);
        cur += 1;
        if c.r.overrun() {
            return Err("slice data ended early".into());
        }
        if !c.more_data() {
            break;
        }
    }
    Ok(())
}

/// Neighbour MB address if available (inside the picture, same slice):
/// (dx, dy) = (-1, 0) A, (0, -1) B, (1, -1) C, (-1, -1) D (6.4.11.1).
fn nb(pic: &Pic, addr: usize, dx: isize, dy: isize, slice: u32) -> Option<usize> {
    if pic.mbaff {
        let xn = match dx {
            -1 => -1,
            0 => 0,
            _ => 16,
        };
        return nb_loc(pic, addr, slice, xn, dy.min(0), 16, 16).map(|n| n.0);
    }
    let w = pic.w_mbs as isize;
    let (x, y) = ((addr as isize) % w + dx, (addr as isize) / w + dy);
    if x < 0 || y < 0 || x >= w || y >= pic.h_mbs as isize {
        return None;
    }
    let a = (y * w + x) as usize;
    if pic.mbs[a].slice == slice && pic.mbs[a].kind != MbKind::None {
        Some(a)
    } else {
        None
    }
}

/// The macroblock holding location (xn, yn) relative to the top-left of
/// macroblock `addr` (luma: 16 x 16, chroma: `max_w` x `max_h`) and the
/// location inside it, if available (6.4.12; MBAFF frames: Table 6-4).
fn nb_loc(pic: &Pic, addr: usize, slice: u32, xn: isize, yn: isize, max_w: isize, max_h: isize) -> Option<(usize, isize, isize)> {
    if yn >= max_h || (xn >= max_w && yn >= 0) {
        return None;
    }
    if (0..max_w).contains(&xn) && (0..max_h).contains(&yn) {
        return Some((addr, xn, yn));
    }
    let xw = (xn + max_w) % max_w;
    if !pic.mbaff {
        let mdx = if xn < 0 { -1 } else if xn >= max_w { 1 } else { 0 };
        let a = nb(pic, addr, mdx, if yn < 0 { -1 } else { 0 }, slice)?;
        return Some((a, xw, (yn + max_h) % max_h));
    }
    let w = pic.w_mbs;
    let (mbx, row) = ((addr % w) as isize, addr / w);
    let top = row % 2 == 0;
    let py = (row / 2) as isize;
    // The pair to the left / above / above right / above left: its top macroblock.
    let pair = |px: isize, pyy: isize| -> Option<usize> {
        if px < 0 || pyy < 0 || px >= w as isize {
            return None;
        }
        let t = 2 * pyy as usize * w + px as usize;
        (pic.mbs[t].slice == slice && pic.mbs[t].kind != MbKind::None).then_some(t)
    };
    let frame = !pic.mbs[addr].field;
    let ffield = |x: usize| pic.mbs[x].field;
    let below = |x: usize| x + w; // "mbAddrX + 1": the bottom macroblock of the pair
    let h = max_h;
    let (n, ym) = if xn < 0 && yn < 0 {
        match (frame, top) {
            (true, true) => (below(pair(mbx - 1, py - 1)?), yn),
            (true, false) => {
                let a = pair(mbx - 1, py)?;
                if !ffield(a) { (a, yn) } else { (below(a), (yn + h) >> 1) }
            }
            (false, true) => {
                let d = pair(mbx - 1, py - 1)?;
                if !ffield(d) { (below(d), 2 * yn) } else { (d, yn) }
            }
            (false, false) => (below(pair(mbx - 1, py - 1)?), yn),
        }
    } else if xn < 0 {
        let a = pair(mbx - 1, py)?;
        match (frame, top, !ffield(a)) {
            (true, true, true) => (a, yn),
            (true, true, false) => (if yn % 2 == 0 { a } else { below(a) }, yn >> 1),
            (true, false, true) => (below(a), yn),
            (true, false, false) => (if yn % 2 == 0 { a } else { below(a) }, (yn + h) >> 1),
            (false, true, true) => {
                if yn < h / 2 { (a, yn << 1) } else { (below(a), (yn << 1) - h) }
            }
            (false, true, false) => (a, yn),
            (false, false, true) => {
                if yn < h / 2 { (a, (yn << 1) + 1) } else { (below(a), (yn << 1) + 1 - h) }
            }
            (false, false, false) => (below(a), yn),
        }
    } else {
        // Above (B) or above right (C).
        let px = if xn < max_w { mbx } else { mbx + 1 };
        match (frame, top) {
            (true, true) => (below(pair(px, py - 1)?), yn),
            (true, false) => {
                if xn >= max_w {
                    return None;
                }
                (addr - w, yn)
            }
            (false, true) => {
                let b = pair(px, py - 1)?;
                if !ffield(b) { (below(b), 2 * yn) } else { (b, yn) }
            }
            (false, false) => (below(pair(px, py - 1)?), yn),
        }
    };
    Some((n, xw, (ym + h) % h))
}

/// Neighbouring 4x4 block at (bx, by) (4x4 units relative to MB `addr`):
/// (global 4x4 index, its MB) if available. Blocks inside the current MB are
/// available when their bit is set in `mask` (decoded earlier). `up`: the
/// block is looked for from below (B, C, D: by the sample row y - 1, its
/// last row), else from the right (A: its first row); MBAFF frames tell them apart.
fn nb4(pic: &Pic, addr: usize, slice: u32, mask: u16, bx: isize, by: isize, up: bool) -> Option<(usize, usize)> {
    if (0..4).contains(&bx) && (0..4).contains(&by) {
        if (mask >> (by * 4 + bx)) & 1 == 0 {
            return None;
        }
        return Some((pic.g4(addr, bx as usize, by as usize), addr));
    }
    let yn = if up { 4 * by + 3 } else { loc4(by) };
    let (n, xw, yw) = nb_loc(pic, addr, slice, loc4(bx), yn, 16, 16)?;
    Some((pic.g4(n, (xw / 4) as usize, (yw / 4) as usize), n))
}

/// The sample location a neighbouring 4x4 block is found by: the block's first
/// sample, or the one just left of / above the macroblock (-1: in MBAFF frames
/// rows map between frame and field units, so it must be the adjacent sample).
fn loc4(b: isize) -> isize {
    if b < 0 { -1 } else { b * 4 }
}

/// MBAFF: neighbour motion seen from the current macroblock (8.4.1.3.1):
/// a frame neighbour of a field macroblock halves its vertical vector and
/// doubles its reference index, and the other way round.
fn nb_motion(pic: &Pic, addr: usize, n: usize, g: usize, list: usize) -> (i8, [i16; 2]) {
    let (r, mv) = (pic.refi[g][list], pic.mv[g][list]);
    if !pic.mbaff || r < 0 {
        return (r, mv);
    }
    match (pic.mbs[addr].field, pic.mbs[n].field) {
        (true, false) => (r * 2, [mv[0], mv[1] / 2]),
        (false, true) => (r >> 1, [mv[0], mv[1].wrapping_mul(2)]),
        _ => (r, mv),
    }
}

fn intra_suffix(c: &mut Cabac, base: usize) -> u32 {
    if c.decision(base) == 0 {
        return 0;
    }
    if c.terminate() == 1 {
        return 25;
    }
    let mut t = 1 + c.decision(base + 1) * 12;
    if c.decision(base + 2) != 0 {
        t += 4;
        if c.decision(base + 2) != 0 {
            t += 4;
        }
    }
    t += c.decision(base + 3) << 1;
    t += c.decision(base + 3);
    t
}

fn parse_mb<E: Entropy>(c: &mut E, pic: &mut Pic, pps: &Pps, sl: &Slice, addr: usize, slice: u32, qp: &mut i32, last_dqp: &mut i32) -> HResult<MbData> {
    let left = nb(pic, addr, -1, 0, slice);
    let top = nb(pic, addr, 0, -1, slice);
    match c.mb_type(sl.slice_type, pic, left, top)? {
        MbT::Intra(t) => parse_intra(c, pic, pps, addr, slice, t, qp, last_dqp, left, top),
        MbT::Inter(t) => parse_inter(c, pic, pps, sl, addr, slice, t, qp, last_dqp, left, top),
    }
}

/// Reset the motion data of a macroblock's 4x4 blocks (intra / not yet predicted).
fn clear_motion(pic: &mut Pic, addr: usize) {
    for y in 0..4 {
        for x in 0..4 {
            let g = pic.g4(addr, x, y);
            pic.mv[g] = [[0; 2]; 2];
            pic.refi[g] = [-1; 2];
            pic.refid[g] = [-1; 2];
            pic.mvd[g] = [[0; 2]; 2];
        }
    }
}

fn parse_intra<E: Entropy>(
    c: &mut E, pic: &mut Pic, pps: &Pps, addr: usize, slice: u32, mb_type: u32, qp: &mut i32, last_dqp: &mut i32, left: Option<usize>,
    top: Option<usize>,
) -> HResult<MbData> {
    let mut mb = MbData::new(MbKind::I4x4, *qp);
    clear_motion(pic, addr);
    // Register the MB early so in-MB neighbour lookups see its slice.
    pic.mbs[addr] = MbInfo { slice, kind: MbKind::I4x4, field: pic.mbs[addr].field, ..Default::default() };

    if mb_type == 25 {
        // I_PCM: byte-aligned raw samples, then re-initialise the engine.
        mb.kind = MbKind::Pcm;
        let n_chroma = if pic.cf == 3 { 512 } else { 128 * pic.cf };
        mb.pcm = c.pcm(256 + n_chroma);
        *last_dqp = 0;
        let info = &mut pic.mbs[addr];
        info.kind = MbKind::Pcm;
        info.qp = 0;
        info.cbp_luma = 15;
        info.cbp_chroma = 2;
        info.cbf_luma = 0xFFFF;
        info.cbf_chroma = [0xFF, 0xFF];
        info.cbf_dc = 7;
        info.cbf_c444 = [0xFFFF, 0xFFFF];
        info.modes = [2; 16];
        info.nzc = [16; 16];
        info.nzc_c = [[16; 8]; 2];
        // 4:4:4 CAVLC nC treats each chroma plane like luma (9.2.1); I_PCM ⇒ 16.
        info.nzc_c444 = [[16; 16]; 2];
        mb.qp = *qp;
        return Ok(mb);
    }

    if mb_type == 0 {
        // I_NxN
        if pps.transform_8x8_mode {
            mb.t8x8 = c.t8x8(pic, left, top);
        }
        mb.kind = if mb.t8x8 { MbKind::I8x8 } else { MbKind::I4x4 };
        pic.mbs[addr].kind = mb.kind;
        pic.mbs[addr].t8x8 = mb.t8x8;
        let n = if mb.t8x8 { 4 } else { 16 };
        for blk in 0..n {
            // block position (in 4x4 units within the MB), z-order
            let (bx, by) = if mb.t8x8 { ((blk % 2) * 2, (blk / 2) * 2) } else { blk4_pos(blk) };
            let (prev, rem) = c.intra_mode();
            let pred = pred_mode(pic, addr, slice, &mb.modes, bx, by, pps.constrained_intra_pred);
            let mode = if prev {
                pred
            } else if (rem as u8) < pred {
                rem as u8
            } else {
                rem as u8 + 1
            };
            if mb.t8x8 {
                for dy in 0..2 {
                    for dx in 0..2 {
                        mb.modes[(by + dy) * 4 + bx + dx] = mode;
                    }
                }
            } else {
                mb.modes[by * 4 + bx] = mode;
            }
        }
    } else {
        mb.kind = MbKind::I16x16;
        mb.i16_mode = ((mb_type - 1) % 4) as u8;
        mb.cbp_chroma = (((mb_type - 1) / 4) % 3) as u8;
        mb.cbp_luma = if mb_type >= 13 { 15 } else { 0 };
        pic.mbs[addr].kind = MbKind::I16x16;
    }

    // intra_chroma_pred_mode (absent when ChromaArrayType is 0 or 3)
    if pic.cf != 3 {
        mb.chroma_pred = c.chroma_pred(pic, left, top)?;
    }

    if mb.kind != MbKind::I16x16 {
        let (l, ch) = c.cbp(pic, addr, slice, left, top, true)?;
        mb.cbp_luma = l;
        mb.cbp_chroma = if pic.cf == 3 { 0 } else { ch };
    } else if pic.cf == 3 {
        // I_16x16 mb_type still encodes a chroma CBP; with ChromaArrayType 3 it is unused.
        mb.cbp_chroma = 0;
    }
    {
        let info = &mut pic.mbs[addr];
        info.cbp_luma = mb.cbp_luma;
        info.cbp_chroma = mb.cbp_chroma;
        info.chroma_pred = mb.chroma_pred;
        info.modes = mb.modes;
    }
    parse_dqp_residual(c, pic, addr, slice, &mut mb, qp, last_dqp)?;
    Ok(mb)
}

/// coded_block_pattern: luma prefix (4 bins), chroma suffix.
fn cabac_cbp(c: &mut Cabac, pic: &Pic, addr: usize, slice: u32, left: Option<usize>, top: Option<usize>) -> (u8, u8) {
    let mut cbp = 0u8;
    // The neighbouring 8x8 block (6.4.11.2) at luma location (xn, yn): its cbp bit is 0.
    let bitn = |xn: isize, yn: isize| -> usize {
        nb_loc(pic, addr, slice, xn, yn, 16, 16)
            .map(|(a, xw, yw)| {
                let m = &pic.mbs[a];
                let b = (yw / 8) * 2 + xw / 8;
                m.kind != MbKind::Pcm && (m.cbp_luma >> b) & 1 == 0
            })
            .unwrap_or(false) as usize
    };
    for b8 in 0..4u8 {
        let (bx, by) = (b8 % 2, b8 / 2);
        let a = if bx == 0 { bitn(-1, by as isize * 8) } else { ((cbp >> (b8 - 1)) & 1 == 0) as usize };
        let b = if by == 0 { bitn(bx as isize * 8, -1) } else { ((cbp >> (b8 - 2)) & 1 == 0) as usize };
        if c.decision(73 + a + 2 * b) == 1 {
            cbp |= 1 << b8;
        }
    }
    if pic.cf == 3 {
        return (cbp, 0);
    }
    let cn = |a: Option<usize>, two: bool| -> usize {
        a.map(|a| {
            let m = &pic.mbs[a];
            m.kind == MbKind::Pcm || if two { m.cbp_chroma == 2 } else { m.cbp_chroma != 0 }
        })
        .unwrap_or(false) as usize
    };
    let mut chroma = 0;
    if c.decision(77 + cn(left, false) + 2 * cn(top, false)) == 1 {
        chroma = 1 + c.decision(77 + 4 + cn(left, true) + 2 * cn(top, true)) as u8;
    }
    (cbp, chroma)
}

fn parse_dqp_residual<E: Entropy>(c: &mut E, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData, qp: &mut i32, last_dqp: &mut i32) -> HResult<()> {
    if mb.cbp_luma > 0 || mb.cbp_chroma > 0 || mb.kind == MbKind::I16x16 {
        let dqp = c.dqp(*last_dqp)?;
        *last_dqp = dqp;
        // (8.4.? QP_Y wraps over 52 + QpBdOffset values: -QpBdOffset..51.)
        let off = 6 * bd_shift();
        *qp = (*qp + dqp + 52 + 2 * off).rem_euclid(52 + off) - off;
        mb.qp = *qp;
        c.residual(pic, addr, slice, mb)?;
    } else {
        *last_dqp = 0;
        mb.qp = *qp;
    }
    pic.mbs[addr].qp = mb.qp;
    Ok(())
}

fn cabac_dqp(c: &mut Cabac, last_dqp: i32) -> HResult<i32> {
    let mut dqp = 0;
    if c.decision(60 + (last_dqp != 0) as usize) == 1 {
        let mut k = 1;
        let mut ctx = 60 + 2;
        while c.decision(ctx) == 1 {
            k += 1;
            ctx = 60 + 3;
            if k > 200 {
                return Err("invalid mb_qp_delta".into());
            }
        }
        dqp = if k & 1 == 1 { (k + 1) / 2 } else { -(k / 2) };
    }
    Ok(dqp)
}

// ---------------------------------------------------------------------------
// Inter macroblocks (P and B)

/// (shape, pred of partition 0, pred of partition 1); shape 0 16x16, 1 16x8,
/// 2 8x16; pred bit 0 = list 0, bit 1 = list 1.
const P_MB: [(u8, u8, u8); 3] = [(0, 1, 0), (1, 1, 1), (2, 1, 1)];
const B_MB: [(u8, u8, u8); 22] = [
    (0, 0, 0),
    (0, 1, 0),
    (0, 2, 0),
    (0, 3, 0),
    (1, 1, 1),
    (2, 1, 1),
    (1, 2, 2),
    (2, 2, 2),
    (1, 1, 2),
    (2, 1, 2),
    (1, 2, 1),
    (2, 2, 1),
    (1, 1, 3),
    (2, 1, 3),
    (1, 2, 3),
    (2, 2, 3),
    (1, 3, 1),
    (2, 3, 1),
    (1, 3, 2),
    (2, 3, 2),
    (1, 3, 3),
    (2, 3, 3),
];
/// Sub-macroblock types: (pred (0 = direct), width, height in 4x4 units, parts).
const P_SUB: [(u8, u8, u8, u8); 4] = [(1, 2, 2, 1), (1, 2, 1, 2), (1, 1, 2, 2), (1, 1, 1, 4)];
const B_SUB: [(u8, u8, u8, u8); 13] = [
    (0, 2, 2, 4),
    (1, 2, 2, 1),
    (2, 2, 2, 1),
    (3, 2, 2, 1),
    (1, 2, 1, 2),
    (1, 1, 2, 2),
    (2, 2, 1, 2),
    (2, 1, 2, 2),
    (3, 2, 1, 2),
    (3, 1, 2, 2),
    (1, 1, 1, 4),
    (2, 1, 1, 4),
    (3, 1, 1, 4),
];

fn region_mask(x4: usize, y4: usize, w4: usize, h4: usize) -> u16 {
    let mut m = 0u16;
    for y in y4..y4 + h4 {
        for x in x4..x4 + w4 {
            m |= 1 << (y * 4 + x);
        }
    }
    m
}

fn fill_ref(pic: &mut Pic, addr: usize, list: usize, x4: usize, y4: usize, w4: usize, h4: usize, r: i8) {
    for y in y4..y4 + h4 {
        for x in x4..x4 + w4 {
            let g = pic.g4(addr, x, y);
            pic.refi[g][list] = r;
        }
    }
}

fn fill_mv(pic: &mut Pic, addr: usize, list: usize, x4: usize, y4: usize, w4: usize, h4: usize, mv: [i16; 2], mvd: [u8; 2]) {
    for y in y4..y4 + h4 {
        for x in x4..x4 + w4 {
            let g = pic.g4(addr, x, y);
            pic.mv[g][list] = mv;
            pic.mvd[g][list] = mvd;
        }
    }
}

fn median3(a: i16, b: i16, c: i16) -> i16 {
    a.max(b).min(a.min(b).max(c))
}

/// Motion vector prediction (8.4.1.3). `shape`: 0 median, 1/2 16x8 upper /
/// lower, 3/4 8x16 left / right.
fn mv_pred(pic: &Pic, addr: usize, slice: u32, mask: u16, list: usize, x4: usize, y4: usize, w4: usize, r: i8, shape: u8) -> [i16; 2] {
    let get = |bx: isize, by: isize, up: bool| nb4(pic, addr, slice, mask, bx, by, up).map(|(g, n)| nb_motion(pic, addr, n, g, list));
    let (x, y) = (x4 as isize, y4 as isize);
    let a = get(x - 1, y, false);
    let b = get(x, y - 1, true);
    let c = get(x + w4 as isize, y - 1, true).or_else(|| get(x - 1, y - 1, true));
    let val = |n: Option<(i8, [i16; 2])>| n.unwrap_or((-1, [0, 0]));
    let dir = match shape {
        1 => Some(val(b)),
        2 | 3 => Some(val(a)),
        4 => Some(val(c)),
        _ => None,
    };
    if let Some((nr, nmv)) = dir {
        if nr == r {
            return nmv;
        }
    }
    let (a, b, c) = if b.is_none() && c.is_none() && a.is_some() { (a, a, a) } else { (a, b, c) };
    let (a, b, c) = (val(a), val(b), val(c));
    let matches = (a.0 == r) as u32 + (b.0 == r) as u32 + (c.0 == r) as u32;
    if matches == 1 {
        if a.0 == r {
            return a.1;
        }
        if b.0 == r {
            return b.1;
        }
        return c.1;
    }
    [median3(a.1[0], b.1[0], c.1[0]), median3(a.1[1], b.1[1], c.1[1])]
}

/// Motion vector of a P_Skip macroblock (8.4.1.1).
fn pskip_mv(pic: &Pic, addr: usize, slice: u32) -> [i16; 2] {
    let a = nb4(pic, addr, slice, 0, -1, 0, false);
    let b = nb4(pic, addr, slice, 0, 0, -1, true);
    match (a, b) {
        (Some((ga, na)), Some((gb, nbm))) => {
            let (ra, ma) = nb_motion(pic, addr, na, ga, 0);
            let (rb, mb) = nb_motion(pic, addr, nbm, gb, 0);
            let za = ra == 0 && ma == [0, 0];
            let zb = rb == 0 && mb == [0, 0];
            if za || zb {
                [0, 0]
            } else {
                mv_pred(pic, addr, slice, 0, 0, 0, 0, 4, 0, 0)
            }
        }
        _ => [0, 0],
    }
}

/// The co-located 4x4 block for 4x4 block (bx, by) of macroblock `addr`
/// (8.4.1.2.1): its reference index, motion vector and reference picture id
/// in list order (L0, else L1), as stored (vertical not rescaled), and how the
/// co-located picture relates to the current one. Field / frame mixing per
/// Table 8-8: a field reads the frame macroblock rows 2y + yCol / 8, a frame
/// reads field row y / 2 of the field closer in order.
fn col_block(pic: &Pic, addr: usize, sl: &Slice, bx: usize, by: usize) -> HResult<(i8, [i16; 2], i32, ColKind)> {
    let l1 = sl.lists[1].first().ok_or("B slice without a list 1 reference")?;
    let w = pic.w_mbs;
    let (mbx, mby) = (addr % w, addr / w);
    // (xCol, yCol): the block itself, or the outer corner of its 8x8 with 8x8 inference.
    let (xc, yc) = if sl.direct_8x8_inference { ((bx / 2) * 12, (by / 2) * 12) } else { (bx * 4, by * 4) };
    let cur_fld = sl.parity != 0;
    let cur_field_mb = pic.mbaff && pic.mbs[addr].field;
    let near_top = |t: i32, b: i32| (t as i64 - sl.cur_poc as i64).abs() < (b as i64 - sl.cur_poc as i64).abs();
    // colPic (Table 8-6) and how it was coded.
    let (col, col_fld): (&RefPic, bool) = match &l1.src {
        ColSrc::Frame(fr) if cur_fld => (fr, false),
        ColSrc::Fields([t, b]) if !cur_fld => {
            let top = if cur_field_mb { mby % 2 == 0 } else { near_top(t.poc, b.poc) };
            (if top { t } else { b }, true)
        }
        _ => (l1, cur_fld),
    };
    // mbAddrCol (as a macroblock slot of colPic), yM and vertMvScale (Table 8-8).
    let field_x = |slot: usize| col.afrm && col.mbf().get(slot).copied().unwrap_or(0) == 1;
    let (slot, y_m, kind) = if cur_fld {
        if col_fld {
            (addr, yc, ColKind::Same)
        } else if !col.afrm {
            ((2 * mby + yc / 8) * w + mbx, (2 * yc) % 16, ColKind::FrameToField)
        } else {
            let top = 2 * mby * w + mbx;
            if !field_x(top) {
                (top + w * (yc / 8), (2 * yc) % 16, ColKind::FrameToField)
            } else {
                (top + w * (sl.parity == 2) as usize, yc, ColKind::Same)
            }
        }
    } else if col_fld {
        let s = (mby / 2) * w + mbx;
        if cur_field_mb { (s, yc, ColKind::Same) } else { (s, 8 * (mby % 2) + 4 * (yc / 8), ColKind::FieldToFrame) }
    } else if !pic.mbaff {
        (addr, yc, ColKind::Same)
    } else {
        // Both MBAFF frames: by the co-located macroblock's own coding.
        let top = (mby / 2) * 2 * w + mbx;
        match (cur_field_mb, field_x(addr)) {
            (false, false) | (true, true) => (addr, yc, ColKind::Same),
            (false, true) => (top + w * (!near_top(col.pocs[0], col.pocs[1])) as usize, 8 * (mby % 2) + 4 * (yc / 8), ColKind::FieldToFrame),
            (true, false) => (top + w * (yc / 8), (2 * yc) % 16, ColKind::FrameToField),
        }
    };
    if col.w_mbs != w || slot >= col.w_mbs * col.h_mbs {
        return Err("reference picture size mismatch".into());
    }
    col.ready.wait(if kind == ColKind::Same && !pic.mbaff { (mby + 1) * 16 } else { usize::MAX });
    let g = ((slot / w) * 4 + y_m / 4) * w * 4 + mbx * 4 + xc / 4;
    let l = if col.refi()[g][0] >= 0 { 0 } else { 1 };
    Ok((col.refi()[g][l], col.mv()[g][l], col.refid()[g][l], kind))
}

/// Spatial direct prediction (8.4.1.2.2): per 4x4 block of the MB (raster),
/// reference indices and motion vectors for both lists.
fn spatial_direct(pic: &Pic, addr: usize, slice: u32, sl: &Slice) -> HResult<[([i8; 2], [[i16; 2]; 2]); 16]> {
    if !sl.direct_spatial {
        return temporal_direct(pic, addr, sl);
    }
    let minpos = |a: i8, b: i8| if a >= 0 && b >= 0 { a.min(b) } else { a.max(b) };
    let mut refs = [-1i8; 2];
    let mut mvp = [[0i16; 2]; 2];
    for list in 0..2 {
        let get = |bx: isize, by: isize| nb4(pic, addr, slice, 0, bx, by, by < 0).map(|(g, n)| nb_motion(pic, addr, n, g, list).0);
        let a = get(-1, 0).unwrap_or(-1);
        let b = get(0, -1).unwrap_or(-1);
        let c = get(4, -1).or_else(|| get(-1, -1)).unwrap_or(-1);
        refs[list] = minpos(a, minpos(b, c));
    }
    let zero = refs[0] < 0 && refs[1] < 0;
    if zero {
        refs = [0, 0];
    } else {
        for list in 0..2 {
            if refs[list] >= 0 {
                mvp[list] = mv_pred(pic, addr, slice, 0, list, 0, 0, 4, refs[list], 0);
            }
        }
    }
    let mut out = [([-1i8; 2], [[0i16; 2]; 2]); 16];
    for blk in 0..16 {
        let (bx, by) = (blk % 4, blk / 4);
        let mut mv = [[0i16; 2]; 2];
        if !zero {
            // (The co-located vector as stored: not rescaled between field and frame here.)
            let (cr, cm, _, _) = col_block(pic, addr, sl, bx, by)?;
            let col_zero = cr == 0 && cm[0].abs() <= 1 && cm[1].abs() <= 1 && !sl.long_term[1].first().copied().unwrap_or(false);
            for list in 0..2 {
                if refs[list] > 0 || (refs[list] == 0 && !col_zero) {
                    mv[list] = mvp[list];
                }
            }
        }
        out[blk] = (refs, mv);
    }
    Ok(out)
}

/// Temporal direct prediction (8.4.1.2.3): the co-located motion vector of
/// RefPicList1[0], scaled by the picture order distances.
fn temporal_direct(pic: &Pic, addr: usize, sl: &Slice) -> HResult<[([i8; 2], [[i16; 2]; 2]); 16]> {
    let col = sl.lists[1].first().ok_or("B slice without a list 1 reference")?;
    let mut out = [([0i8; 2], [[0i16; 2]; 2]); 16];
    // A reference view's frame store and parity (interlaced streams).
    let store_of = |id: i32| sl.ref_store.iter().find(|e| e.0 == id).map(|e| (e.1, e.2));
    for blk in 0..16 {
        let (bx, by) = (blk % 4, blk / 4);
        let (cr, cm, cid, kind) = col_block(pic, addr, sl, bx, by)?;
        let (mut mv_col, ref_pic) = if cr >= 0 { (cm, cid) } else { ([0i16; 2], -1) };
        // Vertical vectors between frame and field units (8.4.1.2.3).
        match kind {
            ColKind::FrameToField => mv_col[1] /= 2,
            ColKind::FieldToFrame => mv_col[1] = mv_col[1].wrapping_mul(2),
            ColKind::Same => {}
        }
        // refIdxL0 = MapColToList0(refIdxCol) (8.4.1.2.3): the co-located block's
        // picture found in list 0 as a field or a frame. An MBAFF field macroblock
        // indexes fields: 2 x the frame's index, + 1 for the other parity.
        let par = pic.mb_par(addr);
        let pos = |want: (usize, u8)| sl.lists[0].iter().position(|p| store_of(p.id) == Some(want));
        let r0 = if ref_pic < 0 {
            0
        } else {
            match store_of(ref_pic) {
                None => sl.lists[0].iter().position(|p| p.id == ref_pic).unwrap_or(0),
                Some((si, rpar)) => match kind {
                    ColKind::Same if par != 0 => pos((si, 0)).map(|i| (i << 1) + (rpar != par) as usize),
                    ColKind::Same => pos((si, rpar)),
                    ColKind::FrameToField if par != 0 => pos((si, 0)).map(|i| i << 1),
                    ColKind::FrameToField => pos((si, sl.parity)),
                    ColKind::FieldToFrame => pos((si, 0)),
                }
                .unwrap_or(0),
            }
        };
        // currPicOrField, pic0, pic1: fields of the same parity for an MBAFF field macroblock.
        let (cur_poc, p0, p1, long) = if par != 0 {
            let f1 = sl.mfields[1].first().ok_or("B slice without a list 1 reference")?;
            (sl.field_poc[par as usize - 1], ref_of(sl, 0, r0 as i8, par)?.poc, f1[par as usize - 1].poc, sl.long_term[0].get(r0 >> 1).copied().unwrap_or(false))
        } else {
            (sl.cur_poc, sl.lists[0].get(r0).ok_or("reference index out of range")?.poc, col.poc, sl.long_term[0].get(r0).copied().unwrap_or(false))
        };
        let tb = (cur_poc - p0).clamp(-128, 127);
        let td = (p1 - p0).clamp(-128, 127);
        let (mv0, mv1) = if td == 0 || long {
            (mv_col, [0, 0])
        } else {
            let tx = (16384 + (td / 2).abs()) / td;
            let dsf = ((tb * tx + 32) >> 6).clamp(-1024, 1023);
            let s = |v: i16| ((dsf * v as i32 + 128) >> 8) as i16;
            let mv0 = [s(mv_col[0]), s(mv_col[1])];
            (mv0, [mv0[0].wrapping_sub(mv_col[0]), mv0[1].wrapping_sub(mv_col[1])])
        };
        out[blk] = ([r0 as i8, 0], [mv0, mv1]);
    }
    Ok(out)
}

fn apply_direct(pic: &mut Pic, addr: usize, d: &[([i8; 2], [[i16; 2]; 2]); 16], quads: u8) {
    for blk in 0..16 {
        let (bx, by) = (blk % 4, blk / 4);
        if (quads >> ((by / 2) * 2 + bx / 2)) & 1 == 0 {
            continue;
        }
        let g = pic.g4(addr, bx, by);
        pic.refi[g] = d[blk].0;
        pic.mv[g] = d[blk].1;
        pic.mvd[g] = [[0; 2]; 2];
    }
}

/// Map reference indices to picture ids (for the deblocking filter).
fn set_refids(pic: &mut Pic, sl: &Slice, addr: usize) -> HResult<()> {
    for y in 0..4 {
        for x in 0..4 {
            let g = pic.g4(addr, x, y);
            for list in 0..2 {
                let r = pic.refi[g][list];
                pic.refid[g][list] = if r >= 0 { ref_of(sl, list, r, pic.mb_par(addr))?.id } else { -1 };
            }
        }
    }
    Ok(())
}

fn skip_mb(pic: &mut Pic, sl: &Slice, addr: usize, slice: u32) -> HResult<()> {
    clear_motion(pic, addr);
    pic.mbs[addr] = MbInfo { slice, kind: MbKind::Inter, skip: true, field: pic.mbs[addr].field, ..Default::default() };
    if sl.slice_type == 0 {
        let mv = pskip_mv(pic, addr, slice);
        fill_ref(pic, addr, 0, 0, 0, 4, 4, 0);
        fill_mv(pic, addr, 0, 0, 0, 4, 4, mv, [0, 0]);
    } else {
        pic.mbs[addr].direct16 = true;
        pic.mbs[addr].direct8 = 0xF;
        let d = spatial_direct(pic, addr, slice, sl)?;
        apply_direct(pic, addr, &d, 0xF);
    }
    set_refids(pic, sl, addr)
}

fn cabac_p_sub(c: &mut Cabac) -> usize {
    if c.decision(21) == 1 {
        0
    } else if c.decision(22) == 0 {
        1
    } else if c.decision(23) == 1 {
        2
    } else {
        3
    }
}

fn cabac_b_sub(c: &mut Cabac) -> usize {
    if c.decision(36) == 0 {
        return 0;
    }
    if c.decision(37) == 0 {
        return 1 + c.decision(39) as usize;
    }
    let mut t = 3;
    if c.decision(38) == 1 {
        if c.decision(39) == 1 {
            return 11 + c.decision(39) as usize;
        }
        t += 4;
    }
    t += 2 * c.decision(39) as usize;
    t += c.decision(39) as usize;
    t
}

/// ref_idx_lX (ctxIdxOffset 54).
fn cabac_ref(c: &mut Cabac, pic: &Pic, addr: usize, slice: u32, list: usize, x4: usize, y4: usize) -> HResult<i8> {
    let cond = |bx: isize, by: isize| -> usize {
        let Some((g, a)) = nb4(pic, addr, slice, 0xFFFF, bx, by, by < y4 as isize) else { return 0 };
        let m = &pic.mbs[a];
        if is_intra(m.kind) {
            return 0;
        }
        let w4 = pic.w4();
        let q = ((g / w4) % 4 / 2) * 2 + (g % w4) % 4 / 2;
        if (m.direct8 >> q) & 1 == 1 {
            return 0;
        }
        // (MBAFF: a field neighbour of a frame macroblock counts its index halved.)
        let lim = if pic.mbaff && !pic.mbs[addr].field && m.field { 1 } else { 0 };
        (pic.refi[g][list] > lim) as usize
    };
    let inc = cond(x4 as isize - 1, y4 as isize) + 2 * cond(x4 as isize, y4 as isize - 1);
    let mut r = 0i8;
    if c.decision(54 + inc) == 1 {
        r = 1;
        let mut ctx = 58;
        while c.decision(ctx) == 1 {
            r += 1;
            ctx = 59;
            if r as usize >= 2 * MAX_REFS {
                return Err("invalid ref_idx".into());
            }
        }
    }
    Ok(r)
}

/// mvd_lX (UEG3, ctxIdxOffset 40 / 47). Returns (mvd, clamped |mvd|).
fn cabac_mvd(c: &mut Cabac, pic: &Pic, addr: usize, slice: u32, mask: u16, list: usize, x4: usize, y4: usize) -> ([i16; 2], [u8; 2]) {
    let a = nb4(pic, addr, slice, mask, x4 as isize - 1, y4 as isize, false);
    let b = nb4(pic, addr, slice, mask, x4 as isize, y4 as isize - 1, true);
    let mut out = [0i16; 2];
    let mut abs = [0u8; 2];
    for comp in 0..2 {
        // (MBAFF: a vertical neighbour value in the other unit, field or frame, is rescaled.)
        let get = |n: Option<(usize, usize)>| {
            n.map_or(0, |(g, m)| {
                let v = pic.mvd[g][list][comp] as u32;
                match (comp == 1 && pic.mbaff, pic.mbs[addr].field, pic.mbs[m].field) {
                    (true, false, true) => v * 2,
                    (true, true, false) => v / 2,
                    _ => v,
                }
            })
        };
        let s = get(a) + get(b);
        let inc = if s < 3 {
            0
        } else if s > 32 {
            2
        } else {
            1
        };
        let base = if comp == 0 { 40 } else { 47 };
        let mut v = 0i32;
        if c.decision(base + inc) == 1 {
            v = 1;
            let mut ctx = base + 3;
            while v < 9 && c.decision(ctx) == 1 {
                v += 1;
                if ctx < base + 6 {
                    ctx += 1;
                }
            }
            if v >= 9 {
                let mut k = 3;
                while c.bypass() == 1 {
                    v += 1 << k;
                    k += 1;
                    if k > 24 {
                        break;
                    }
                }
                while k > 0 {
                    k -= 1;
                    v += (c.bypass() as i32) << k;
                }
            }
            if c.bypass() == 1 {
                v = -v;
            }
        }
        out[comp] = v as i16;
        abs[comp] = v.unsigned_abs().min(255) as u8; // (not 64: MBAFF halves a frame neighbour's for a field macroblock)
    }
    (out, abs)
}

fn add_mv(a: [i16; 2], b: [i16; 2]) -> [i16; 2] {
    [a[0].wrapping_add(b[0]), a[1].wrapping_add(b[1])]
}

fn parse_inter<E: Entropy>(
    c: &mut E, pic: &mut Pic, pps: &Pps, sl: &Slice, addr: usize, slice: u32, mbt: usize, qp: &mut i32, last_dqp: &mut i32,
    left: Option<usize>, top: Option<usize>,
) -> HResult<MbData> {
    let b = sl.slice_type == 1;
    let mut mb = MbData::new(MbKind::Inter, *qp);
    clear_motion(pic, addr);
    pic.mbs[addr] = MbInfo { slice, kind: MbKind::Inter, field: pic.mbs[addr].field, ..Default::default() };
    let mut no_sub_lt8 = true;
    let direct16 = b && mbt == 0;
    if direct16 {
        pic.mbs[addr].direct16 = true;
        pic.mbs[addr].direct8 = 0xF;
        let d = spatial_direct(pic, addr, slice, sl)?;
        apply_direct(pic, addr, &d, 0xF);
    } else if (!b && (mbt == 3 || mbt == 4)) || (b && mbt == 22) {
        // (P_8x8ref0, CAVLC only, has no ref_idx: all references are 0)
        let ref0 = !b && mbt == 4;
        // 8x8 sub-macroblocks
        let mut sub = [(0u8, 0u8, 0u8, 0u8); 4];
        let mut quads = 0u8;
        for i in 0..4 {
            sub[i] = if b { B_SUB[c.b_sub()?] } else { P_SUB[c.p_sub()?] };
            if sub[i].0 == 0 {
                quads |= 1 << i;
                if !sl.direct_8x8_inference {
                    no_sub_lt8 = false;
                }
            } else if sub[i].3 > 1 {
                no_sub_lt8 = false;
            }
        }
        pic.mbs[addr].direct8 = quads;
        if quads != 0 {
            let d = spatial_direct(pic, addr, slice, sl)?;
            apply_direct(pic, addr, &d, quads);
        }
        for list in 0..2 {
            for i in 0..4 {
                let (pred, ..) = sub[i];
                if pred == 0 || (pred >> list) & 1 == 0 {
                    continue;
                }
                let (qx, qy) = ((i % 2) * 2, (i / 2) * 2);
                let nref = sl.num_ref[list] << (pic.mbaff && pic.mbs[addr].field) as usize;
                let r = if nref > 1 && !ref0 { c.ref_idx(pic, addr, slice, list, qx, qy, nref)? } else { 0 };
                fill_ref(pic, addr, list, qx, qy, 2, 2, r);
            }
        }
        for list in 0..2 {
            let mut mask = 0u16;
            for i in 0..4 {
                let (pred, w4, h4, n) = sub[i];
                let (qx, qy) = ((i % 2) * 2, (i / 2) * 2);
                if pred == 0 || (pred >> list) & 1 == 0 {
                    mask |= region_mask(qx, qy, 2, 2);
                    continue;
                }
                let (w4, h4) = (w4 as usize, h4 as usize);
                for k in 0..n as usize {
                    let (sx, sy) = match (w4, h4) {
                        (2, 2) => (0, 0),
                        (2, 1) => (0, k),
                        (1, 2) => (k, 0),
                        _ => (k % 2, k / 2),
                    };
                    let (x4, y4) = (qx + sx, qy + sy);
                    let r = pic.refi[pic.g4(addr, x4, y4)][list];
                    let mvp = mv_pred(pic, addr, slice, mask, list, x4, y4, w4, r, 0);
                    let (mvd, abs) = c.mvd(pic, addr, slice, mask, list, x4, y4)?;
                    fill_mv(pic, addr, list, x4, y4, w4, h4, add_mv(mvp, mvd), abs);
                    mask |= region_mask(x4, y4, w4, h4);
                }
            }
        }
    } else {
        let (shape, p0, p1) = if b { *B_MB.get(mbt).ok_or("invalid mb_type")? } else { *P_MB.get(mbt).ok_or("invalid mb_type")? };
        // (x4, y4, w4, h4, pred, mv prediction shape)
        let parts: Vec<(usize, usize, usize, usize, u8, u8)> = match shape {
            0 => vec![(0, 0, 4, 4, p0, 0)],
            1 => vec![(0, 0, 4, 2, p0, 1), (0, 2, 4, 2, p1, 2)],
            _ => vec![(0, 0, 2, 4, p0, 3), (2, 0, 2, 4, p1, 4)],
        };
        for list in 0..2 {
            for &(x4, y4, w4, h4, pred, _) in &parts {
                if (pred >> list) & 1 == 0 {
                    continue;
                }
                let nref = sl.num_ref[list] << (pic.mbaff && pic.mbs[addr].field) as usize;
                let r = if nref > 1 { c.ref_idx(pic, addr, slice, list, x4, y4, nref)? } else { 0 };
                fill_ref(pic, addr, list, x4, y4, w4, h4, r);
            }
        }
        for list in 0..2 {
            let mut mask = 0u16;
            for &(x4, y4, w4, h4, pred, shp) in &parts {
                if (pred >> list) & 1 != 0 {
                    let r = pic.refi[pic.g4(addr, x4, y4)][list];
                    let mvp = mv_pred(pic, addr, slice, mask, list, x4, y4, w4, r, shp);
                    let (mvd, abs) = c.mvd(pic, addr, slice, mask, list, x4, y4)?;
                    fill_mv(pic, addr, list, x4, y4, w4, h4, add_mv(mvp, mvd), abs);
                }
                mask |= region_mask(x4, y4, w4, h4);
            }
        }
    }
    set_refids(pic, sl, addr)?;

    let (l, ch) = c.cbp(pic, addr, slice, left, top, false)?;
    mb.cbp_luma = l;
    mb.cbp_chroma = if pic.cf == 3 { 0 } else { ch };
    if l > 0 && pps.transform_8x8_mode && no_sub_lt8 && (!direct16 || sl.direct_8x8_inference) {
        mb.t8x8 = c.t8x8(pic, left, top);
    }
    {
        let info = &mut pic.mbs[addr];
        info.cbp_luma = mb.cbp_luma;
        info.cbp_chroma = mb.cbp_chroma;
        info.t8x8 = mb.t8x8;
    }
    parse_dqp_residual(c, pic, addr, slice, &mut mb, qp, last_dqp)?;
    Ok(mb)
}

/// Position of luma4x4BlkIdx (z-order) in 4x4 units within the MB.
fn blk4_pos(i: usize) -> (usize, usize) {
    let b8 = i / 4;
    let b4 = i % 4;
    ((b8 % 2) * 2 + (b4 % 2), (b8 / 2) * 2 + (b4 / 2))
}

/// predIntra4x4PredMode / predIntra8x8PredMode (8.3.1.1 / 8.3.2.1).
fn pred_mode(pic: &Pic, addr: usize, slice: u32, cur: &[u8; 16], bx: usize, by: usize, constrained: bool) -> u8 {
    let get = |dx: isize, dy: isize| -> Option<u8> {
        let (x, y) = (bx as isize + dx, by as isize + dy);
        if (0..4).contains(&x) && (0..4).contains(&y) {
            return Some(cur[(y * 4 + x) as usize]);
        }
        let (a, xw, yw) = nb_loc(pic, addr, slice, loc4(x), loc4(y), 16, 16)?;
        let m = &pic.mbs[a];
        if constrained && m.kind == MbKind::Inter {
            return None;
        }
        let (mut xx, mut yy) = ((xw / 4) as usize, (yw / 4) as usize);
        if pic.mbaff && pic.mbs[addr].t8x8 {
            // An 8x8 block takes its left neighbour's 8x8 top-right 4x4 (bottom right when
            // a frame MB's 8x8 2 looks at a field MB), its upper one's bottom left (8.3.2.1).
            let (b8x, b8y) = (xx / 2 * 2, yy / 2 * 2);
            (xx, yy) = if dx < 0 { (b8x + 1, b8y + (!pic.mbs[addr].field && m.field && by == 2) as usize) } else { (b8x, b8y + 1) };
        }
        Some(if matches!(m.kind, MbKind::I4x4 | MbKind::I8x8) { m.modes[yy * 4 + xx] } else { 2 })
    };
    match (get(-1, 0), get(0, -1)) {
        (Some(a), Some(b)) => a.min(b),
        _ => 2,
    }
}

/// coded_block_flag ctxIdxInc for a luma 4x4 block at (bx, by) in 4x4 units of the MB.
fn cbf_luma_inc(pic: &Pic, addr: usize, slice: u32, intra: bool, cur_cbf: u16, cur_cbp: u8, bx: usize, by: usize) -> usize {
    cbf_plane_inc(pic, addr, slice, intra, cur_cbf, cur_cbp, bx, by, None, false)
}

/// coded_block_flag neighbour increment for a 4x4 / 8x8 block.
/// `plane`: None = luma (`cbf_luma`); Some(0|1) = Cb/Cr (`cbf_c444`) for ChromaArrayType 3.
/// `cur_8x8`: current block is 8x8 (ChromaArrayType 3): a non-8x8 neighbour counts as 0 (x264 ≥ 151 / FFmpeg).
fn cbf_plane_inc(
    pic: &Pic, addr: usize, slice: u32, intra: bool, cur_cbf: u16, cur_cbp: u8, bx: usize, by: usize, plane: Option<usize>,
    cur_8x8: bool,
) -> usize {
    let cond = |dx: isize, dy: isize| -> usize {
        let (x, y) = (bx as isize + dx, by as isize + dy);
        if (0..4).contains(&x) && (0..4).contains(&y) {
            let b8 = (y / 2) * 2 + x / 2;
            if (cur_cbp >> b8) & 1 == 0 {
                return 0;
            }
            return ((cur_cbf >> (y * 4 + x)) & 1) as usize;
        }
        match nb_loc(pic, addr, slice, loc4(x), loc4(y), 16, 16) {
            None => intra as usize,
            Some((a, xw, yw)) => {
                let m = &pic.mbs[a];
                if m.kind == MbKind::Pcm {
                    return 1;
                }
                // 4:4:4 8x8 CBF: non-8x8 neighbours are treated as not coded (FFmpeg/x264 ≥ 151).
                if cur_8x8 && pic.cf == 3 && !m.t8x8 {
                    return 0;
                }
                let (xx, yy) = (xw / 4, yw / 4);
                let b8 = (yy / 2) * 2 + xx / 2;
                if (m.cbp_luma >> b8) & 1 == 0 {
                    return 0;
                }
                let bits = match plane {
                    Some(pl) => m.cbf_c444[pl],
                    None => m.cbf_luma,
                };
                // 8x8 on 4:2:x: no 8x8 CBF — CBP alone means coded.
                if m.t8x8 && pic.cf != 3 {
                    return 1;
                }
                ((bits >> (yy * 4 + xx)) & 1) as usize
            }
        }
    };
    cond(-1, 0) + 2 * cond(0, -1)
}

fn cbf_dc_inc(pic: &Pic, addr: usize, slice: u32, intra: bool, bit: u8) -> usize {
    let cond = |dx: isize, dy: isize| -> usize {
        match nb(pic, addr, dx, dy, slice) {
            None => intra as usize,
            Some(a) => {
                let m = &pic.mbs[a];
                (m.kind == MbKind::Pcm || (m.cbf_dc >> bit) & 1 == 1) as usize
            }
        }
    };
    cond(-1, 0) + 2 * cond(0, -1)
}

fn cbf_chroma_ac_inc(pic: &Pic, addr: usize, slice: u32, intra: bool, plane: usize, cur: u8, bx: usize, by: usize) -> usize {
    let mh = pic.cmh() as isize;
    let cond = |dx: isize, dy: isize| -> usize {
        let (x, y) = (bx as isize + dx, by as isize + dy);
        if (0..2).contains(&x) && (0..mh / 4).contains(&y) {
            return ((cur >> (y * 2 + x)) & 1) as usize;
        }
        match nb_loc(pic, addr, slice, loc4(x), loc4(y), 8, mh) {
            None => intra as usize,
            Some((a, xw, yw)) => {
                let m = &pic.mbs[a];
                if m.kind == MbKind::Pcm {
                    return 1;
                }
                if m.cbp_chroma != 2 {
                    return 0;
                }
                let (xx, yy) = (xw / 4, yw / 4);
                ((m.cbf_chroma[plane] >> (yy * 2 + xx)) & 1) as usize
            }
        }
    };
    cond(-1, 0) + 2 * cond(0, -1)
}

/// residual_block_cabac (7.3.5.3.3). `cat` is ctxBlockCat (0..=13 for High 4:4:4).
/// Returns coefficients in scan order.
fn residual_block(c: &mut Cabac, field: bool, cat: usize, cbf_inc: Option<usize>, max: usize, out: &mut [i32]) -> bool {
    // coded_block_flag bases (FFmpeg / Table 9-34 + FRExt).
    const CBF_BASE: [usize; 14] = [85, 89, 93, 97, 101, 1012, 460, 464, 468, 1016, 472, 476, 480, 1020];
    // significant / last / abs bases: [frame; field][cat]
    const SIG: [[usize; 14]; 2] = [
        [105, 120, 134, 149, 152, 402, 484, 499, 513, 660, 528, 543, 557, 718],
        [277, 292, 306, 321, 324, 436, 776, 791, 805, 675, 820, 835, 849, 733],
    ];
    const LAST: [[usize; 14]; 2] = [
        [166, 181, 195, 210, 213, 417, 572, 587, 601, 690, 616, 631, 645, 748],
        [338, 353, 367, 382, 385, 451, 864, 879, 893, 699, 908, 923, 937, 757],
    ];
    const ABS: [usize; 14] = [227, 237, 247, 257, 266, 426, 952, 962, 972, 708, 982, 992, 1002, 766];
    if let Some(inc) = cbf_inc {
        if c.decision(CBF_BASE[cat] + inc) == 0 {
            return false;
        }
    }
    let f = field as usize;
    let (sig_base, last_base, abs_base) = (SIG[f][cat], LAST[f][cat], ABS[cat]);
    let is8 = matches!(cat, 5 | 9 | 13);
    let sig8 = if field { &SIG_CTX_8X8_FIELD } else { &SIG_CTX_8X8 };
    let mut sig = [false; 64];
    let mut num = max;
    let mut i = 0;
    while i < num - 1 {
        let (si, li) = match cat {
            // Chroma DC: Min(levelListIdx / NumC8x8, 2) (9-22); NumC8x8 = max / 4.
            3 => ((i / (max / 4)).min(2), (i / (max / 4)).min(2)),
            5 | 9 | 13 => (sig8[i] as usize, LAST_CTX_8X8[i] as usize),
            _ => (i, i),
        };
        if c.decision(sig_base + si) == 1 {
            sig[i] = true;
            if c.decision(last_base + li) == 1 {
                num = i + 1;
                break;
            }
        }
        i += 1;
    }
    sig[num - 1] = true;
    let (mut gt1, mut eq1) = (0usize, 0usize);
    let gt1_cap = if cat == 3 { 3 } else { 4 };
    for i in (0..num).rev() {
        if !sig[i] {
            continue;
        }
        let inc0 = if gt1 != 0 { 0 } else { (1 + eq1).min(4) };
        let mut v = 0i32;
        if c.decision(abs_base + inc0) == 1 {
            let inc = 5 + gt1.min(gt1_cap);
            v = 1;
            while v < 14 && c.decision(abs_base + inc) == 1 {
                v += 1;
            }
            if v == 14 {
                // UEG0 suffix
                let mut k = 0;
                while c.bypass() == 1 {
                    v += 1 << k;
                    k += 1;
                    if k > 30 {
                        break;
                    }
                }
                while k > 0 {
                    k -= 1;
                    v += (c.bypass() as i32) << k;
                }
            }
        }
        let level = v + 1;
        if level == 1 {
            eq1 += 1;
        } else {
            gt1 += 1;
        }
        out[i] = if c.bypass() == 1 { -level } else { level };
        let _ = is8; // (scan uses the same 8x8 ctx tables for cats 5/9/13)
    }
    true
}

fn cabac_residual(c: &mut Cabac, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData) -> HResult<()> {
    // Field pictures (and MBAFF field macroblocks) read coefficients down the columns (8.5.6).
    let field = pic.field || (pic.mbaff && pic.mbs[addr].field);
    let (scan4, scan8): (&[usize; 16], &[u8; 64]) = if field { (&FIELD_SCAN_4X4, &FIELD_SCAN_8X8) } else { (&ZIGZAG_4X4, &ZIGZAG_8X8) };
    let mut cbf_luma = 0u16;
    let mut cbf_dc = 0u8;
    let intra = is_intra(mb.kind);
    if mb.kind == MbKind::I16x16 {
        let mut l = [0i32; 16];
        let inc = cbf_dc_inc(pic, addr, slice, intra, 0);
        if residual_block(c, field, 0, Some(inc), 16, &mut l) {
            cbf_dc |= 1;
            for k in 0..16 {
                mb.luma_dc[scan4[k]] = l[k];
            }
        }
        pic.mbs[addr].cbf_dc = cbf_dc;
    }
    for b8 in 0..4 {
        if mb.t8x8 {
            if (mb.cbp_luma >> b8) & 1 == 1 {
                let (bx, by) = ((b8 % 2) * 2, (b8 / 2) * 2);
                // 8x8 coded_block_flag is present when ChromaArrayType == 3 (7.3.5.3.3).
                let cbf = if pic.cf == 3 {
                    Some(cbf_plane_inc(pic, addr, slice, intra, cbf_luma, mb.cbp_luma, bx, by, None, true))
                } else {
                    None
                };
                let mut l = [0i32; 64];
                if residual_block(c, field, 5, cbf, 64, &mut l) {
                    for k in 0..64 {
                        mb.luma8[b8][scan8[k] as usize] = l[k];
                    }
                    for dy in 0..2 {
                        for dx in 0..2 {
                            cbf_luma |= 1 << ((by + dy) * 4 + bx + dx);
                        }
                    }
                }
            }
            continue;
        }
        for b4 in 0..4 {
            let (bx, by) = blk4_pos(b8 * 4 + b4);
            if (mb.cbp_luma >> b8) & 1 == 0 {
                continue;
            }
            let inc = cbf_luma_inc(pic, addr, slice, intra, cbf_luma, mb.cbp_luma, bx, by);
            let blk = by * 4 + bx;
            if mb.kind == MbKind::I16x16 {
                let mut l = [0i32; 15];
                if residual_block(c, field, 1, Some(inc), 15, &mut l) {
                    cbf_luma |= 1 << blk;
                    for k in 0..15 {
                        mb.luma[blk][scan4[k + 1]] = l[k];
                    }
                }
            } else {
                let mut l = [0i32; 16];
                if residual_block(c, field, 2, Some(inc), 16, &mut l) {
                    cbf_luma |= 1 << blk;
                    for k in 0..16 {
                        mb.luma[blk][scan4[k]] = l[k];
                    }
                }
            }
            pic.mbs[addr].cbf_luma = cbf_luma;
        }
    }
    pic.mbs[addr].cbf_luma = cbf_luma;
    pic.mbs[addr].t8x8 = mb.t8x8;
    if pic.cf == 3 {
        // ChromaArrayType 3: Cb and Cr residual like luma (cats 6..13).
        return cabac_residual_444(c, pic, addr, slice, mb, field, scan4, scan8, cbf_dc);
    }
    // Chroma DC: 4 levels (2x2) for 4:2:0, 8 (2x4) for 4:2:2.
    let ncd = 4 * pic.cf;
    if mb.cbp_chroma & 3 != 0 {
        for pl in 0..2 {
            let mut l = [0i32; 8];
            let inc = cbf_dc_inc(pic, addr, slice, intra, 1 + pl as u8);
            if residual_block(c, field, 3, Some(inc), ncd, &mut l) {
                cbf_dc |= 2 << pl;
                mb.chroma_dc[pl] = l;
            }
            pic.mbs[addr].cbf_dc = cbf_dc;
        }
    }
    if mb.cbp_chroma & 2 != 0 {
        for pl in 0..2 {
            let mut cur = 0u8;
            for b in 0..ncd {
                let (bx, by) = (b % 2, b / 2);
                let inc = cbf_chroma_ac_inc(pic, addr, slice, intra, pl, cur, bx, by);
                let mut l = [0i32; 15];
                if residual_block(c, field, 4, Some(inc), 15, &mut l) {
                    cur |= 1 << b;
                    for k in 0..15 {
                        mb.chroma_ac[pl][b][scan4[k + 1]] = l[k];
                    }
                }
            }
            pic.mbs[addr].cbf_chroma[pl] = cur;
        }
    }
    Ok(())
}

/// Residual for Cb/Cr when chroma_format_idc == 3 (same structure as luma).
fn cabac_residual_444(
    c: &mut Cabac, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData, field: bool, scan4: &[usize; 16], scan8: &[u8; 64], mut cbf_dc: u8,
) -> HResult<()> {
    let intra = is_intra(mb.kind);
    // ctx_cat[kind][plane]: plane 0=Y already done; 1=Cb, 2=Cr → cats +6 / +10 from luma cats.
    for pl in 0..2 {
        let (cat_dc, cat_ac, cat_4, cat_8) = (6 + pl * 4, 7 + pl * 4, 8 + pl * 4, 9 + pl * 4);
        let mut cbf = 0u16;
        if mb.kind == MbKind::I16x16 {
            let mut l = [0i32; 16];
            let inc = cbf_dc_inc(pic, addr, slice, intra, 1 + pl as u8);
            if residual_block(c, field, cat_dc, Some(inc), 16, &mut l) {
                cbf_dc |= 2 << pl;
                for k in 0..16 {
                    mb.chroma444_dc[pl][scan4[k]] = l[k];
                }
            }
            pic.mbs[addr].cbf_dc = cbf_dc;
        }
        for b8 in 0..4 {
            if mb.t8x8 {
                if (mb.cbp_luma >> b8) & 1 == 1 {
                    let (bx, by) = ((b8 % 2) * 2, (b8 / 2) * 2);
                    let inc = cbf_plane_inc(pic, addr, slice, intra, cbf, mb.cbp_luma, bx, by, Some(pl), true);
                    let mut l = [0i32; 64];
                    if residual_block(c, field, cat_8, Some(inc), 64, &mut l) {
                        for k in 0..64 {
                            mb.chroma444_8[pl][b8][scan8[k] as usize] = l[k];
                        }
                        for dy in 0..2 {
                            for dx in 0..2 {
                                cbf |= 1 << ((by + dy) * 4 + bx + dx);
                            }
                        }
                    }
                }
                continue;
            }
            for b4 in 0..4 {
                let (bx, by) = blk4_pos(b8 * 4 + b4);
                if (mb.cbp_luma >> b8) & 1 == 0 {
                    continue;
                }
                let inc = cbf_plane_inc(pic, addr, slice, intra, cbf, mb.cbp_luma, bx, by, Some(pl), false);
                let blk = by * 4 + bx;
                if mb.kind == MbKind::I16x16 {
                    let mut l = [0i32; 15];
                    if residual_block(c, field, cat_ac, Some(inc), 15, &mut l) {
                        cbf |= 1 << blk;
                        for k in 0..15 {
                            mb.chroma444[pl][blk][scan4[k + 1]] = l[k];
                        }
                    }
                } else {
                    let mut l = [0i32; 16];
                    if residual_block(c, field, cat_4, Some(inc), 16, &mut l) {
                        cbf |= 1 << blk;
                        for k in 0..16 {
                            mb.chroma444[pl][blk][scan4[k]] = l[k];
                        }
                    }
                }
            }
        }
        pic.mbs[addr].cbf_c444[pl] = cbf;
    }
    pic.mbs[addr].cbf_dc = cbf_dc;
    Ok(())
}

fn cabac_mb_type(c: &mut Cabac, slice_type: u32, pic: &Pic, left: Option<usize>, top: Option<usize>) -> MbT {
    let intra_type = match slice_type {
        2 => {
            // mb_type (I slice), ctxIdxOffset 3
            let not_nxn = |a: Option<usize>| a.map(|a| !matches!(pic.mbs[a].kind, MbKind::I4x4 | MbKind::I8x8)).unwrap_or(false) as usize;
            let inc = not_nxn(left) + not_nxn(top);
            if c.decision(3 + inc) == 0 {
                0
            } else if c.terminate() == 1 {
                25
            } else {
                let mut t = 1 + c.decision(3 + 3) * 12;
                if c.decision(3 + 4) != 0 {
                    t += 4;
                    if c.decision(3 + 5) != 0 {
                        t += 4;
                    }
                }
                t += c.decision(3 + 6) << 1;
                t += c.decision(3 + 7);
                t
            }
        }
        0 => {
            if c.decision(14) == 0 {
                let t = if c.decision(15) == 0 { 3 * c.decision(16) } else { 2 - c.decision(17) };
                return MbT::Inter(t as usize);
            }
            intra_suffix(c, 17)
        }
        _ => {
            let cond = |a: Option<usize>| a.map(|a| !pic.mbs[a].direct16).unwrap_or(false) as usize;
            let inc = cond(left) + cond(top);
            let t = if c.decision(27 + inc) == 0 {
                0
            } else if c.decision(30) == 0 {
                1 + c.decision(32)
            } else {
                let mut bits = c.decision(31) << 3;
                bits |= c.decision(32) << 2;
                bits |= c.decision(32) << 1;
                bits |= c.decision(32);
                match bits {
                    0..=7 => bits + 3,
                    13 => u32::MAX,
                    14 => 11,
                    15 => 22,
                    _ => ((bits << 1) | c.decision(32)) - 4,
                }
            };
            if t != u32::MAX {
                return MbT::Inter(t as usize);
            }
            intra_suffix(c, 32)
        }
    };
    MbT::Intra(intra_type)
}


// ---------------------------------------------------------------------------
// Entropy decoding interface: CABAC (9.3) and CAVLC (9.2) read the same
// syntax elements; the macroblock layer is shared.

enum MbT {
    Intra(u32),
    Inter(usize),
}

trait Entropy {
    fn mb_type(&mut self, slice_type: u32, pic: &Pic, left: Option<usize>, top: Option<usize>) -> HResult<MbT>;
    fn t8x8(&mut self, pic: &Pic, left: Option<usize>, top: Option<usize>) -> bool;
    /// pcm_sample_luma / _chroma: `n` samples.
    fn pcm(&mut self, n: usize) -> Vec<Px>;
    /// (prev_intra_pred_mode_flag, rem_intra_pred_mode)
    fn intra_mode(&mut self) -> (bool, u32);
    fn chroma_pred(&mut self, pic: &Pic, left: Option<usize>, top: Option<usize>) -> HResult<u8>;
    fn cbp(&mut self, pic: &Pic, addr: usize, slice: u32, left: Option<usize>, top: Option<usize>, intra: bool) -> HResult<(u8, u8)>;
    fn p_sub(&mut self) -> HResult<usize>;
    fn b_sub(&mut self) -> HResult<usize>;
    fn ref_idx(&mut self, pic: &Pic, addr: usize, slice: u32, list: usize, x4: usize, y4: usize, num_ref: usize) -> HResult<i8>;
    fn mvd(&mut self, pic: &Pic, addr: usize, slice: u32, mask: u16, list: usize, x4: usize, y4: usize) -> HResult<([i16; 2], [u8; 2])>;
    fn dqp(&mut self, last_dqp: i32) -> HResult<i32>;
    fn residual(&mut self, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData) -> HResult<()>;
}

impl Entropy for Cabac<'_> {
    fn mb_type(&mut self, slice_type: u32, pic: &Pic, left: Option<usize>, top: Option<usize>) -> HResult<MbT> {
        Ok(cabac_mb_type(self, slice_type, pic, left, top))
    }
    fn t8x8(&mut self, pic: &Pic, left: Option<usize>, top: Option<usize>) -> bool {
        let t8 = |a: Option<usize>| a.map(|a| pic.mbs[a].t8x8).unwrap_or(false) as usize;
        self.decision(399 + t8(left) + t8(top)) == 1
    }
    fn pcm(&mut self, n: usize) -> Vec<Px> {
        self.r.byte_align();
        let bits = bd_shift() as u32 + 8;
        let v = (0..n).map(|_| self.r.f(bits) as Px).collect();
        self.init_engine();
        v
    }
    fn intra_mode(&mut self) -> (bool, u32) {
        let prev = self.decision(68) == 1;
        let rem = if prev { 0 } else { self.decision(69) | (self.decision(69) << 1) | (self.decision(69) << 2) };
        (prev, rem)
    }
    fn chroma_pred(&mut self, pic: &Pic, left: Option<usize>, top: Option<usize>) -> HResult<u8> {
        let cond = |a: Option<usize>| {
            a.map(|a| {
                let m = &pic.mbs[a];
                is_intra(m.kind) && m.kind != MbKind::Pcm && m.chroma_pred != 0
            })
            .unwrap_or(false) as usize
        };
        let inc = cond(left) + cond(top);
        Ok(if self.decision(64 + inc) == 0 {
            0
        } else if self.decision(64 + 3) == 0 {
            1
        } else if self.decision(64 + 3) == 0 {
            2
        } else {
            3
        })
    }
    fn cbp(&mut self, pic: &Pic, addr: usize, slice: u32, left: Option<usize>, top: Option<usize>, _intra: bool) -> HResult<(u8, u8)> {
        Ok(cabac_cbp(self, pic, addr, slice, left, top))
    }
    fn p_sub(&mut self) -> HResult<usize> {
        Ok(cabac_p_sub(self))
    }
    fn b_sub(&mut self) -> HResult<usize> {
        Ok(cabac_b_sub(self))
    }
    fn ref_idx(&mut self, pic: &Pic, addr: usize, slice: u32, list: usize, x4: usize, y4: usize, _num_ref: usize) -> HResult<i8> {
        cabac_ref(self, pic, addr, slice, list, x4, y4)
    }
    fn mvd(&mut self, pic: &Pic, addr: usize, slice: u32, mask: u16, list: usize, x4: usize, y4: usize) -> HResult<([i16; 2], [u8; 2])> {
        Ok(cabac_mvd(self, pic, addr, slice, mask, list, x4, y4))
    }
    fn dqp(&mut self, last_dqp: i32) -> HResult<i32> {
        cabac_dqp(self, last_dqp)
    }
    fn residual(&mut self, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData) -> HResult<()> {
        cabac_residual(self, pic, addr, slice, mb)
    }
}

fn set_deblock_params(pic: &mut Pic, sl: &Slice, addr: usize) {
    let info = &mut pic.mbs[addr];
    info.disable_deblock = sl.disable_deblock as u8;
    info.alpha_off = sl.alpha_off;
    info.beta_off = sl.beta_off;
    pic.mb_done(addr);
}

// ---------------------------------------------------------------------------
// CAVLC (9.2)

struct Cavlc<'a> {
    r: BitReader<'a>,
    /// Bit position of the rbsp_stop_one_bit.
    stop: usize,
}

impl Cavlc<'_> {
    fn more_data(&self) -> bool {
        self.r.bit_pos() < self.stop
    }
}

/// Prefix-free code lists, sorted by length: (code, length, value a, value b).
struct VlcTables {
    /// coeff_token by nC class: 0..3 (nC ranges), 4 (nC -1, 4:2:0 chroma DC), 5 (nC -2, 4:2:2 chroma DC).
    coeff: Vec<Vec<(u32, u8, u8, u8)>>,
    tz: Vec<Vec<(u32, u8, u8, u8)>>,
    tz_cdc: Vec<Vec<(u32, u8, u8, u8)>>,
    tz_cdc422: Vec<Vec<(u32, u8, u8, u8)>>,
    run: Vec<Vec<(u32, u8, u8, u8)>>,
}

fn vlc_tables() -> &'static VlcTables {
    static T: std::sync::OnceLock<VlcTables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let sorted = |mut v: Vec<(u32, u8, u8, u8)>| {
            v.sort_by_key(|e| e.1);
            v
        };
        let coeff = (0..6)
            .map(|t| {
                let mut v = Vec::new();
                for tc in 0..17 {
                    for t1 in 0..4 {
                        let [code, len] = if t == 5 { super::h264_spec::COEFF_TOKEN_CDC422.get(tc).map_or([0, 0], |r| r[t1]) } else { COEFF_TOKEN[t][tc][t1] };
                        if len > 0 {
                            v.push((code as u32, len, tc as u8, t1 as u8));
                        }
                    }
                }
                sorted(v)
            })
            .collect();
        let list = |rows: &[[u8; 2]]| sorted(rows.iter().enumerate().filter(|(_, e)| e[1] > 0).map(|(i, e)| (e[0] as u32, e[1], i as u8, 0)).collect());
        VlcTables {
            coeff,
            tz: TOTAL_ZEROS.iter().map(|r| list(r)).collect(),
            tz_cdc: TOTAL_ZEROS_CDC.iter().map(|r| list(r)).collect(),
            tz_cdc422: super::h264_spec::TOTAL_ZEROS_CDC422.iter().map(|r| list(r)).collect(),
            run: RUN_BEFORE.iter().map(|r| list(r)).collect(),
        }
    })
}

fn read_vlc(r: &mut BitReader, list: &[(u32, u8, u8, u8)]) -> Option<(u8, u8)> {
    let (mut code, mut len) = (0u32, 0u8);
    for &(c, l, a, b) in list {
        while len < l {
            code = (code << 1) | r.bit();
            len += 1;
        }
        if c == code {
            return Some((a, b));
        }
    }
    None
}

/// residual_block_cavlc (7.3.5.3.2): coefficients in scan order; returns TotalCoeff.
fn cavlc_block(r: &mut BitReader, nc: i32, max: usize, out: &mut [i32]) -> HResult<u8> {
    let t = vlc_tables();
    let ti = match nc {
        -2 => 5,
        -1 => 4,
        0..=1 => 0,
        2..=3 => 1,
        4..=7 => 2,
        _ => 3,
    };
    let (tc, t1) = read_vlc(r, &t.coeff[ti]).ok_or("invalid coeff_token")?;
    let (tc, t1) = (tc as usize, t1 as usize);
    if tc == 0 {
        return Ok(0);
    }
    if tc > max {
        return Err("too many coefficients".into());
    }
    let mut level = [0i32; 16];
    let mut suffix_len: u32 = if tc > 10 && t1 < 3 { 1 } else { 0 };
    for i in 0..tc {
        if i < t1 {
            level[i] = if r.bit() == 1 { -1 } else { 1 };
            continue;
        }
        let mut prefix: u32 = 0;
        while r.bit() == 0 {
            prefix += 1;
            if prefix > 28 {
                return Err("invalid level_prefix".into());
            }
        }
        let mut code = (prefix.min(15) << suffix_len) as i32;
        if suffix_len > 0 || prefix >= 14 {
            let size = if prefix == 14 && suffix_len == 0 {
                4
            } else if prefix >= 15 {
                prefix - 3
            } else {
                suffix_len
            };
            if size > 0 {
                code += r.f(size) as i32;
            }
        }
        if prefix >= 15 && suffix_len == 0 {
            code += 15;
        }
        if prefix >= 16 {
            code += (1 << (prefix - 3)) - 4096;
        }
        if i == t1 && t1 < 3 {
            code += 2;
        }
        let lv = if code % 2 == 0 { (code + 2) >> 1 } else { (-code - 1) >> 1 };
        level[i] = lv;
        if suffix_len == 0 {
            suffix_len = 1;
        }
        if lv.abs() > (3 << (suffix_len - 1)) && suffix_len < 6 {
            suffix_len += 1;
        }
    }
    let mut zeros = if tc < max {
        let tabs = match max {
            4 => &t.tz_cdc[tc],
            8 => &t.tz_cdc422[tc],
            _ => &t.tz[tc],
        };
        read_vlc(r, tabs).ok_or("invalid total_zeros")?.0 as usize
    } else {
        0
    };
    if tc + zeros > max {
        return Err("invalid total_zeros".into());
    }
    let mut run = [0usize; 16];
    for i in 0..tc - 1 {
        if zeros > 0 {
            let rb = read_vlc(r, &t.run[zeros.min(7)]).ok_or("invalid run_before")?.0 as usize;
            if rb > zeros {
                return Err("invalid run_before".into());
            }
            run[i] = rb;
            zeros -= rb;
        }
    }
    run[tc - 1] = zeros;
    let mut pos: isize = -1;
    for i in (0..tc).rev() {
        pos += run[i] as isize + 1;
        out[pos as usize] = level[i];
    }
    Ok(tc as u8)
}

/// nC for a 4x4 block (9.2.1): `plane` 0 luma (4x4 grid), 1/2 chroma (2x2 grid);
/// `cur` holds the counts decoded so far in the current MB.
fn cavlc_nc(pic: &Pic, addr: usize, slice: u32, plane: usize, cur: &[u8], bx: usize, by: usize) -> i32 {
    let n = if plane == 0 { 4 } else { 2 };
    // (Chroma blocks are 2 wide, and 2 or 4 high.)
    let mh = if plane == 0 { 16 } else { pic.cmh() as isize };
    let get = |dx: isize, dy: isize| -> Option<i32> {
        let (x, y) = (bx as isize + dx, by as isize + dy);
        if x >= 0 && y >= 0 {
            return Some(cur[y as usize * n + x as usize] as i32);
        }
        let m4 = n as isize * 4;
        let (a, xw, yw) = nb_loc(pic, addr, slice, loc4(x), loc4(y), m4, if plane == 0 { m4 } else { mh })?;
        let m = &pic.mbs[a];
        let (xx, yy) = ((xw / 4) as usize, (yw / 4) as usize);
        Some(if plane == 0 { m.nzc[yy * 4 + xx] } else { m.nzc_c[plane - 1][yy * 2 + xx] } as i32)
    };
    match (get(-1, 0), get(0, -1)) {
        (Some(a), Some(b)) => (a + b + 1) >> 1,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        _ => 0,
    }
}

fn cavlc_residual(c: &mut Cavlc, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData) -> HResult<()> {
    // Field pictures (and MBAFF field macroblocks) read coefficients down the columns (8.5.6).
    let field = pic.field || (pic.mbaff && pic.mbs[addr].field);
    let (scan4, scan8): (&[usize; 16], &[u8; 64]) = if field { (&FIELD_SCAN_4X4, &FIELD_SCAN_8X8) } else { (&ZIGZAG_4X4, &ZIGZAG_8X8) };
    let mut nz = [0u8; 16];
    let mut cbf_luma = 0u16;
    let i16 = mb.kind == MbKind::I16x16;
    if i16 {
        let nc = cavlc_nc(pic, addr, slice, 0, &nz, 0, 0);
        let mut l = [0i32; 16];
        cavlc_block(&mut c.r, nc, 16, &mut l)?;
        for k in 0..16 {
            mb.luma_dc[scan4[k]] = l[k];
        }
    }
    for b8 in 0..4 {
        if (mb.cbp_luma >> b8) & 1 == 0 {
            continue;
        }
        let mut any = false;
        for b4 in 0..4 {
            let (bx, by) = blk4_pos(b8 * 4 + b4);
            let blk = by * 4 + bx;
            let nc = cavlc_nc(pic, addr, slice, 0, &nz, bx, by);
            let mut l = [0i32; 16];
            let tc = if i16 {
                let tc = cavlc_block(&mut c.r, nc, 15, &mut l)?;
                for k in 0..15 {
                    mb.luma[blk][scan4[k + 1]] = l[k];
                }
                tc
            } else if mb.t8x8 {
                // 8x8 blocks are sent as four interleaved 4x4 lists
                let tc = cavlc_block(&mut c.r, nc, 16, &mut l)?;
                for k in 0..16 {
                    mb.luma8[b8][scan8[4 * k + b4] as usize] = l[k];
                }
                tc
            } else {
                let tc = cavlc_block(&mut c.r, nc, 16, &mut l)?;
                for k in 0..16 {
                    mb.luma[blk][scan4[k]] = l[k];
                }
                tc
            };
            nz[blk] = tc;
            if tc > 0 {
                cbf_luma |= 1 << blk;
                any = true;
            }
        }
        if mb.t8x8 && any {
            // the deblocking filter looks at the whole 8x8 transform block
            let (bx, by) = ((b8 % 2) * 2, (b8 / 2) * 2);
            for dy in 0..2 {
                for dx in 0..2 {
                    cbf_luma |= 1 << ((by + dy) * 4 + bx + dx);
                }
            }
        }
    }
    {
        let info = &mut pic.mbs[addr];
        info.nzc = nz;
        info.cbf_luma = cbf_luma;
        info.t8x8 = mb.t8x8;
    }
    if pic.cf == 3 {
        return cavlc_residual_444(c, pic, addr, slice, mb, scan4, scan8);
    }
    // Chroma DC: 4 levels (2x2) for 4:2:0, 8 (2x4) for 4:2:2 (nC -1 / -2).
    let ncd = 4 * pic.cf;
    if mb.cbp_chroma & 3 != 0 {
        for pl in 0..2 {
            let mut l = [0i32; 8];
            cavlc_block(&mut c.r, if pic.cf == 2 { -2 } else { -1 }, ncd, &mut l)?;
            mb.chroma_dc[pl] = l;
        }
    }
    if mb.cbp_chroma & 2 != 0 {
        for pl in 0..2 {
            let mut cur = [0u8; 8];
            for b in 0..ncd {
                let nc = cavlc_nc(pic, addr, slice, 1 + pl, &cur, b % 2, b / 2);
                let mut l = [0i32; 16];
                cur[b] = cavlc_block(&mut c.r, nc, 15, &mut l)?;
                for k in 0..15 {
                    mb.chroma_ac[pl][b][scan4[k + 1]] = l[k];
                }
            }
            pic.mbs[addr].nzc_c[pl] = cur;
        }
    }
    Ok(())
}

/// CAVLC residual for Cb/Cr when chroma_format_idc == 3 (same structure as luma).
fn cavlc_residual_444(c: &mut Cavlc, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData, scan4: &[usize; 16], scan8: &[u8; 64]) -> HResult<()> {
    let i16 = mb.kind == MbKind::I16x16;
    for pl in 0..2 {
        let mut nz = [0u8; 16];
        let mut cbf = 0u16;
        if i16 {
            let nc = cavlc_nc_444(pic, addr, slice, pl, &nz, 0, 0);
            let mut l = [0i32; 16];
            cavlc_block(&mut c.r, nc, 16, &mut l)?;
            for k in 0..16 {
                mb.chroma444_dc[pl][scan4[k]] = l[k];
            }
        }
        for b8 in 0..4 {
            if (mb.cbp_luma >> b8) & 1 == 0 {
                continue;
            }
            for b4 in 0..4 {
                let (bx, by) = blk4_pos(b8 * 4 + b4);
                let blk = by * 4 + bx;
                let nc = cavlc_nc_444(pic, addr, slice, pl, &nz, bx, by);
                let mut l = [0i32; 16];
                let tc = if i16 {
                    let tc = cavlc_block(&mut c.r, nc, 15, &mut l)?;
                    for k in 0..15 {
                        mb.chroma444[pl][blk][scan4[k + 1]] = l[k];
                    }
                    tc
                } else if mb.t8x8 {
                    let tc = cavlc_block(&mut c.r, nc, 16, &mut l)?;
                    for k in 0..16 {
                        mb.chroma444_8[pl][b8][scan8[4 * k + b4] as usize] = l[k];
                    }
                    tc
                } else {
                    let tc = cavlc_block(&mut c.r, nc, 16, &mut l)?;
                    for k in 0..16 {
                        mb.chroma444[pl][blk][scan4[k]] = l[k];
                    }
                    tc
                };
                nz[blk] = tc;
                if tc > 0 {
                    cbf |= 1 << blk;
                }
            }
        }
        pic.mbs[addr].nzc_c444[pl] = nz;
        pic.mbs[addr].cbf_c444[pl] = cbf;
    }
    Ok(())
}

/// nC for a Cb/Cr 4x4 block when chroma_format_idc == 3 (4x4 neighbour grid like luma).
fn cavlc_nc_444(pic: &Pic, addr: usize, slice: u32, pl: usize, cur: &[u8; 16], bx: usize, by: usize) -> i32 {
    let get = |dx: isize, dy: isize| -> Option<i32> {
        let (x, y) = (bx as isize + dx, by as isize + dy);
        if x >= 0 && y >= 0 {
            return Some(cur[y as usize * 4 + x as usize] as i32);
        }
        let (a, xw, yw) = nb_loc(pic, addr, slice, loc4(x), loc4(y), 16, 16)?;
        let (xx, yy) = ((xw / 4) as usize, (yw / 4) as usize);
        Some(pic.mbs[a].nzc_c444[pl][yy * 4 + xx] as i32)
    };
    match (get(-1, 0), get(0, -1)) {
        (Some(a), Some(b)) => (a + b + 1) >> 1,
        (Some(a), None) => a,
        (None, Some(b)) => b,
        _ => 0,
    }
}

impl Entropy for Cavlc<'_> {
    fn mb_type(&mut self, slice_type: u32, _pic: &Pic, _left: Option<usize>, _top: Option<usize>) -> HResult<MbT> {
        let t = self.r.ue() as usize;
        match slice_type {
            2 if t <= 25 => Ok(MbT::Intra(t as u32)),
            0 if t < 5 => Ok(MbT::Inter(t)),
            0 if t <= 30 => Ok(MbT::Intra(t as u32 - 5)),
            1 if t < 23 => Ok(MbT::Inter(t)),
            1 if t <= 48 => Ok(MbT::Intra(t as u32 - 23)),
            _ => Err("invalid mb_type".into()),
        }
    }
    fn t8x8(&mut self, _pic: &Pic, _left: Option<usize>, _top: Option<usize>) -> bool {
        self.r.flag()
    }
    fn pcm(&mut self, n: usize) -> Vec<Px> {
        self.r.byte_align();
        let bits = bd_shift() as u32 + 8;
        (0..n).map(|_| self.r.f(bits) as Px).collect()
    }
    fn intra_mode(&mut self) -> (bool, u32) {
        let prev = self.r.flag();
        (prev, if prev { 0 } else { self.r.f(3) })
    }
    fn chroma_pred(&mut self, _pic: &Pic, _left: Option<usize>, _top: Option<usize>) -> HResult<u8> {
        match self.r.ue() {
            v @ 0..=3 => Ok(v as u8),
            _ => Err("invalid intra_chroma_pred_mode".into()),
        }
    }
    fn cbp(&mut self, pic: &Pic, _addr: usize, _slice: u32, _left: Option<usize>, _top: Option<usize>, intra: bool) -> HResult<(u8, u8)> {
        let v = self.r.ue() as usize;
        if pic.cf == 3 {
            // Table 9-4 for ChromaArrayType 0 or 3 (luma CBP only).
            const INTRA_GRAY: [u8; 16] = [15, 0, 7, 11, 13, 14, 3, 5, 10, 12, 1, 2, 4, 8, 6, 9];
            const INTER_GRAY: [u8; 16] = [0, 1, 2, 4, 8, 3, 5, 10, 12, 15, 7, 11, 13, 14, 6, 9];
            let m = *if intra { INTRA_GRAY.get(v) } else { INTER_GRAY.get(v) }.ok_or("invalid coded_block_pattern")?;
            return Ok((m, 0));
        }
        let m = *if intra { CBP_INTRA.get(v) } else { CBP_INTER.get(v) }.ok_or("invalid coded_block_pattern")?;
        Ok((m & 15, m >> 4))
    }
    fn p_sub(&mut self) -> HResult<usize> {
        match self.r.ue() {
            v @ 0..=3 => Ok(v as usize),
            _ => Err("invalid sub_mb_type".into()),
        }
    }
    fn b_sub(&mut self) -> HResult<usize> {
        match self.r.ue() {
            v @ 0..=12 => Ok(v as usize),
            _ => Err("invalid sub_mb_type".into()),
        }
    }
    fn ref_idx(&mut self, _pic: &Pic, _addr: usize, _slice: u32, _list: usize, _x4: usize, _y4: usize, num_ref: usize) -> HResult<i8> {
        // te(v): a single inverted bit when the range is 0..1
        let v = if num_ref == 2 { 1 - self.r.bit() } else { self.r.ue() };
        if v as usize >= num_ref {
            return Err("invalid ref_idx".into());
        }
        Ok(v as i8)
    }
    fn mvd(&mut self, _pic: &Pic, _addr: usize, _slice: u32, _mask: u16, _list: usize, _x4: usize, _y4: usize) -> HResult<([i16; 2], [u8; 2])> {
        let x = se(&mut self.r);
        let y = se(&mut self.r);
        if x.abs() > 32768 || y.abs() > 32768 {
            return Err("invalid mvd".into());
        }
        Ok(([x as i16, y as i16], [0, 0]))
    }
    fn dqp(&mut self, _last_dqp: i32) -> HResult<i32> {
        let v = se(&mut self.r);
        let h = 3 * bd_shift();
        if !(-26 - h..=25 + h).contains(&v) {
            return Err("invalid mb_qp_delta".into());
        }
        Ok(v)
    }
    fn residual(&mut self, pic: &mut Pic, addr: usize, slice: u32, mb: &mut MbData) -> HResult<()> {
        cavlc_residual(self, pic, addr, slice, mb)
    }
}

/// Slice data with CAVLC: skipped macroblocks come as runs (mb_skip_run).
fn decode_slice_data_cavlc(c: &mut Cavlc, pic: &mut Pic, pps: &Pps, sl: &Slice, end: usize) -> HResult<()> {
    let total = (pic.w_mbs * pic.h_mbs).min(end);
    let mut addr = sl.first_mb;
    let mut qp = sl.qp;
    let mut last_dqp = 0i32;
    let slice_id = sl.first_mb as u32 + 1;
    loop {
        if sl.slice_type != 2 {
            let run = c.r.ue() as usize;
            if run > total {
                return Err("invalid mb_skip_run".into());
            }
            for _ in 0..run {
                if addr >= total {
                    return Err("macroblock address past end of picture".into());
                }
                skip_mb(pic, sl, addr, slice_id)?;
                pic.mbs[addr].qp = qp;
                reconstruct_mb(pic, sl, addr, &MbData::new(MbKind::Inter, qp))?;
                set_deblock_params(pic, sl, addr);
                addr += 1;
            }
            if run > 0 && !c.more_data() {
                break;
            }
        }
        if addr >= total {
            return Err("macroblock address past end of picture".into());
        }
        let mb = parse_mb(c, pic, pps, sl, addr, slice_id, &mut qp, &mut last_dqp)?;
        reconstruct_mb(pic, sl, addr, &mb)?;
        set_deblock_params(pic, sl, addr);
        addr += 1;
        if c.r.overrun() {
            return Err("slice data ended early".into());
        }
        if !c.more_data() {
            break;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reconstruction

fn idct4(blk: &mut [i32; 16]) {
    for i in 0..4 {
        let d = &mut blk[i * 4..i * 4 + 4];
        let e0 = d[0] + d[2];
        let e1 = d[0] - d[2];
        let e2 = (d[1] >> 1) - d[3];
        let e3 = d[1] + (d[3] >> 1);
        d[0] = e0 + e3;
        d[1] = e1 + e2;
        d[2] = e1 - e2;
        d[3] = e0 - e3;
    }
    for j in 0..4 {
        let (f0, f1, f2, f3) = (blk[j], blk[4 + j], blk[8 + j], blk[12 + j]);
        let g0 = f0 + f2;
        let g1 = f0 - f2;
        let g2 = (f1 >> 1) - f3;
        let g3 = f1 + (f3 >> 1);
        blk[j] = (g0 + g3 + 32) >> 6;
        blk[4 + j] = (g1 + g2 + 32) >> 6;
        blk[8 + j] = (g1 - g2 + 32) >> 6;
        blk[12 + j] = (g0 - g3 + 32) >> 6;
    }
}

fn idct8_1d(d: [i32; 8]) -> [i32; 8] {
    let a0 = d[0] + d[4];
    let a4 = d[0] - d[4];
    let a2 = (d[2] >> 1) - d[6];
    let a6 = d[2] + (d[6] >> 1);
    let b0 = a0 + a6;
    let b2 = a4 + a2;
    let b4 = a4 - a2;
    let b6 = a0 - a6;
    let a1 = -d[3] + d[5] - d[7] - (d[7] >> 1);
    let a3 = d[1] + d[7] - d[3] - (d[3] >> 1);
    let a5 = -d[1] + d[7] + d[5] + (d[5] >> 1);
    let a7 = d[3] + d[5] + d[1] + (d[1] >> 1);
    let b1 = a1 + (a7 >> 2);
    let b7 = a7 - (a1 >> 2);
    let b3 = a3 + (a5 >> 2);
    let b5 = (a3 >> 2) - a5;
    [b0 + b7, b2 + b5, b4 + b3, b6 + b1, b6 - b1, b4 - b3, b2 - b5, b0 - b7]
}

fn idct8(blk: &mut [i32; 64]) {
    for i in 0..8 {
        let mut r = [0; 8];
        r.copy_from_slice(&blk[i * 8..i * 8 + 8]);
        blk[i * 8..i * 8 + 8].copy_from_slice(&idct8_1d(r));
    }
    for j in 0..8 {
        let mut col = [0; 8];
        for i in 0..8 {
            col[i] = blk[i * 8 + j];
        }
        let o = idct8_1d(col);
        for i in 0..8 {
            blk[i * 8 + j] = (o[i] + 32) >> 6;
        }
    }
}

/// Scale a 4x4 block (8.5.12.1); `has_dc` keeps position 0 as-is.
fn dequant4(blk: &mut [i32; 16], qp: i32, keep_dc: bool, w: &[u8; 16]) {
    let (m, e) = ((qp % 6) as usize, qp / 6);
    for idx in 0..16 {
        if keep_dc && idx == 0 {
            continue;
        }
        let (i, j) = (idx / 4, idx % 4);
        let v = blk[idx] * level_scale4(m, i, j, w);
        blk[idx] = if qp >= 24 { v << (e - 4) } else { (v + (1 << (3 - e))) >> (4 - e) };
    }
}

fn dequant8(blk: &mut [i32; 64], qp: i32, w: &[u8; 64]) {
    let (m, e) = ((qp % 6) as usize, qp / 6);
    for idx in 0..64 {
        let v = blk[idx] * w[idx] as i32 * NORM_ADJUST_8X8[m][idx / 8][idx % 8] as i32;
        blk[idx] = if qp >= 36 { v << (e - 6) } else { (v + (1 << (5 - e))) >> (6 - e) };
    }
}

/// QP_C (8.5.8) of luma QP_Y with the chroma offset `off` (not yet + QpBdOffset_C):
/// below 0 only with high bit depth, then as it is.
fn chroma_qp(qp: i32, off: i32) -> i32 {
    let qpi = (qp + off).clamp(-6 * bd_shift(), 51);
    if qpi < 0 { qpi } else { CHROMA_QP[qpi as usize] as i32 }
}

/// TransformBypassModeFlag: SPS `qpprime_y_zero_transform_bypass_flag` and
/// QP′Y == 0 (QPY + QpBdOffsetY). The text of 7.4.5 says "QPY"; High 10
/// lossless streams set QPY = −QpBdOffsetY so QP′Y is 0.
fn transform_bypass_mb(pic: &Pic, mb: &MbData) -> bool {
    pic.transform_bypass && mb.qp + 6 * bd_shift() == 0
}

/// 8.5.15 Intra residual transform-bypass: prefix-sum down columns (`hor` false)
/// or along rows (`hor` true). `r` is row-major `nh` × `nw`.
fn intra_bypass_accum(r: &mut [i32], nw: usize, nh: usize, hor: bool) {
    if hor {
        for i in 0..nh {
            let mut s = 0i32;
            for j in 0..nw {
                s += r[i * nw + j];
                r[i * nw + j] = s;
            }
        }
    } else {
        for j in 0..nw {
            let mut s = 0i32;
            for i in 0..nh {
                s += r[i * nw + j];
                r[i * nw + j] = s;
            }
        }
    }
}

/// Copy a raster `n`×`n` residual block into a larger row-major plane at (`bx`,`by`).
fn put_res_block(dst: &mut [i32], stride: usize, bx: usize, by: usize, blk: &[i32], n: usize) {
    for i in 0..n {
        for j in 0..n {
            dst[(by + i) * stride + bx + j] = blk[i * n + j];
        }
    }
}

/// Add a row-major `nh`×`nw` residual plane onto `dst` at (`x`,`y`).
fn add_res_plane(dst: &mut [Px], stride: usize, x: usize, y: usize, r: &[i32], nw: usize, nh: usize) {
    let mx = maxv();
    for i in 0..nh {
        for j in 0..nw {
            let p = &mut dst[(y + i) * stride + x + j];
            *p = (*p as i32 + r[i * nw + j]).clamp(0, mx) as Px;
        }
    }
}

fn reconstruct_mb(pic: &mut Pic, sl: &Slice, addr: usize, mb: &MbData) -> HResult<()> {
    let (yo, ys, px, py, co, cs, cx, cy) = pic.geo(addr);
    if mb.kind == MbKind::Pcm {
        for y in 0..16 {
            for x in 0..16 {
                pic.y[yo + (py + y) * ys + px + x] = mb.pcm[y * 16 + x];
            }
        }
        let (cw, ch) = (pic.cmw(), pic.cmh());
        for pl in 0..2 {
            let dst = if pl == 0 { &mut pic.u[co..] } else { &mut pic.v[co..] };
            let base = 256 + pl * cw * ch;
            for y in 0..ch {
                for x in 0..cw {
                    dst[(cy + y) * cs + cx + x] = mb.pcm[base + y * cw + x];
                }
            }
        }
        return Ok(());
    }
    let slice = pic.mbs[addr].slice;
    let ci = sl.constrained_intra;
    let ok = |a: usize| !(ci && pic.mbs[a].kind == MbKind::Inter);
    let avail = |dx: isize, dy: isize| {
        if pic.mbaff && dx < 0 && dy == 0 {
            // MBAFF: the left column can come from two macroblocks (field rows of a
            // pair, or both halves of a frame pair); all of them must be usable.
            return [0, 1, 8, 9].iter().all(|&y| nb_loc(pic, addr, slice, -1, y, 16, 16).is_some_and(|(a, _, _)| ok(a)));
        }
        nb(pic, addr, dx, dy, slice).is_some_and(ok)
    };
    let (has_l, has_t, has_tl) = (avail(-1, 0), avail(0, -1), avail(-1, -1));
    // MBAFF: the left chroma rows 0-3 and 4-7 can come from different
    // macroblocks (a field macroblock beside a frame pair), and chroma DC
    // prediction asks per 4x4 block (8.3.4.1-3), so each half counts alone.
    let cmh = pic.cmh();
    let has_l_c = if pic.mbaff && mb.kind != MbKind::Inter {
        let rows = |y0: isize| (y0..y0 + 4).all(|y| nb_loc(pic, addr, slice, -1, y, 8, cmh as isize).is_some_and(|(a, _, _)| ok(a)));
        let mut v = [false; 4];
        for (r, o) in v.iter_mut().enumerate().take(cmh / 4) {
            *o = rows(4 * r as isize);
        }
        v
    } else {
        [has_l; 4]
    };
    // Scaling uses QP' = QP + QpBdOffset (6 per bit above 8).
    let qp = mb.qp + 6 * bd_shift();
    let bypass = transform_bypass_mb(pic, mb);
    // scaling matrices for this MB: intra lists 0..2 / 6, inter lists 3..5 / 7
    let inter = (mb.kind == MbKind::Inter) as usize;
    let (w4y, w8y) = (sl.scale4[inter * 3], sl.scale8[inter]);

    match mb.kind {
        MbKind::Inter => {
            if prof::on() {
                let t = std::time::Instant::now();
                mc_mb(pic, sl, addr)?;
                prof::mc(t.elapsed());
            } else {
                mc_mb(pic, sl, addr)?;
            }
            if mb.t8x8 {
                for b8 in 0..4 {
                    let mut b = mb.luma8[b8];
                    if b.iter().any(|v| *v != 0) {
                        if !bypass {
                            dequant8(&mut b, qp, &w8y);
                            idct8(&mut b);
                        }
                        add_block(&mut pic.y[yo..], ys, px + (b8 % 2) * 8, py + (b8 / 2) * 8, &b, 8);
                    }
                }
            } else {
                for blk in 0..16 {
                    let mut b = mb.luma[blk];
                    if b.iter().any(|v| *v != 0) {
                        if !bypass {
                            dequant4(&mut b, qp, false, &w4y);
                            idct4(&mut b);
                        }
                        add_block(&mut pic.y[yo..], ys, px + (blk % 4) * 4, py + (blk / 4) * 4, &b, 4);
                    }
                }
            }
        }
        MbKind::I16x16 => {
            inside(px, py, mb.i16_mode == 1, mb.i16_mode == 0, mb.i16_mode > 2)?;
            pred16(&mut pic.y[yo..], ys, px, py, mb.i16_mode, has_l, has_t, has_tl);
            let mut dc = [0i32; 16];
            let c = &mb.luma_dc;
            if bypass {
                dc = *c;
            } else {
                // DC: inverse Hadamard + scaling (8.5.10)
                let mut f = [0i32; 16];
                for i in 0..4 {
                    let (a, b, cc, d) = (c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]);
                    f[i * 4] = a + b + cc + d;
                    f[i * 4 + 1] = a + b - cc - d;
                    f[i * 4 + 2] = a - b - cc + d;
                    f[i * 4 + 3] = a - b + cc - d;
                }
                for j in 0..4 {
                    let (a, b, cc, d) = (f[j], f[4 + j], f[8 + j], f[12 + j]);
                    dc[j] = a + b + cc + d;
                    dc[4 + j] = a + b - cc - d;
                    dc[8 + j] = a - b - cc + d;
                    dc[12 + j] = a - b + cc - d;
                }
                let ls = level_scale4((qp % 6) as usize, 0, 0, &w4y);
                for v in dc.iter_mut() {
                    *v = if qp >= 36 { (*v * ls) << (qp / 6 - 6) } else { (*v * ls + (1 << (5 - qp / 6))) >> (6 - qp / 6) };
                }
            }
            if bypass && mb.i16_mode <= 1 {
                // 8.5.15 over the whole 16×16 residual (Intra_16x16 vertical / horizontal).
                let mut rmb = [0i32; 256];
                for blk in 0..16 {
                    let mut b = mb.luma[blk];
                    b[0] = dc[blk];
                    put_res_block(&mut rmb, 16, (blk % 4) * 4, (blk / 4) * 4, &b, 4);
                }
                intra_bypass_accum(&mut rmb, 16, 16, mb.i16_mode == 1);
                add_res_plane(&mut pic.y[yo..], ys, px, py, &rmb, 16, 16);
            } else {
                for blk in 0..16 {
                    let mut b = mb.luma[blk];
                    b[0] = dc[blk];
                    if bypass {
                        if b.iter().any(|v| *v != 0) {
                            add_block(&mut pic.y[yo..], ys, px + (blk % 4) * 4, py + (blk / 4) * 4, &b, 4);
                        }
                    } else {
                        dequant4(&mut b, qp, true, &w4y);
                        if b.iter().any(|v| *v != 0) {
                            idct4(&mut b);
                            add_block(&mut pic.y[yo..], ys, px + (blk % 4) * 4, py + (blk / 4) * 4, &b, 4);
                        }
                    }
                }
            }
        }
        MbKind::I4x4 => {
            for i in 0..16 {
                let (bx, by) = blk4_pos(i);
                let (x, y) = (px + bx * 4, py + by * 4);
                let n = |dx: isize, dy: isize| block_avail(pic, addr, slice, bx as isize + dx, by as isize + dy, i, ci);
                let (al, at, atl, atr) = (n(-1, 0), n(0, -1), n(-1, -1), n(1, -1));
                let mode = mb.modes[by * 4 + bx];
                pred_nxn(&mut pic.y[yo..], ys, x, y, 4, mode, al, at, atl, atr);
                let mut b = mb.luma[by * 4 + bx];
                if b.iter().any(|v| *v != 0) {
                    if bypass {
                        if mode <= 1 {
                            intra_bypass_accum(&mut b, 4, 4, mode == 1);
                        }
                    } else {
                        dequant4(&mut b, qp, false, &w4y);
                        idct4(&mut b);
                    }
                    add_block(&mut pic.y[yo..], ys, x, y, &b, 4);
                }
            }
        }
        _ => {
            for b8 in 0..4 {
                let (bx, by) = ((b8 % 2) * 2, (b8 / 2) * 2);
                let (x, y) = (px + bx * 4, py + by * 4);
                let n = |dx: isize, dy: isize| block_avail(pic, addr, slice, bx as isize + dx, by as isize + dy, b8 * 4, ci);
                let (al, at, atl, atr) = (n(-1, 0), n(0, -1), n(-1, -1), n(2, -1));
                let mode = mb.modes[by * 4 + bx];
                pred_nxn(&mut pic.y[yo..], ys, x, y, 8, mode, al, at, atl, atr);
                let mut b = mb.luma8[b8];
                if b.iter().any(|v| *v != 0) {
                    if bypass {
                        if mode <= 1 {
                            intra_bypass_accum(&mut b, 8, 8, mode == 1);
                        }
                    } else {
                        dequant8(&mut b, qp, &w8y);
                        idct8(&mut b);
                    }
                    add_block(&mut pic.y[yo..], ys, x, y, &b, 8);
                }
            }
        }
    }

    // Chroma
    if pic.cf == 3 {
        reconstruct_chroma_444(pic, sl, addr, mb, (yo, ys, px, py, co, cs, cx, cy), (has_l, has_t, has_tl), qp, inter)?;
        return Ok(());
    }
    for pl in 0..2 {
        let qpc = chroma_qp(mb.qp, pic.cqo[pl]) + 6 * bd_shift();
        let dst = if pl == 0 { &mut pic.u[co..] } else { &mut pic.v[co..] };
        if mb.kind != MbKind::Inter {
            inside(cx, cy, mb.chroma_pred == 1, mb.chroma_pred == 2, mb.chroma_pred > 2)?;
            pred_chroma(dst, cs, cx, cy, mb.chroma_pred, cmh, has_l_c, has_t, has_tl);
        }
        let c = &mb.chroma_dc[pl];
        let wc = sl.scale4[inter * 3 + 1 + pl];
        // DC values per 4x4 block (raster, 2 wide): 2x2 transform (8.5.11, 4:2:0)
        // or 2x4 with the qP + 3 scaling (4:2:2).
        let mut dc = [0i32; 8];
        if pic.cf == 1 {
            let f = [c[0] + c[1] + c[2] + c[3], c[0] - c[1] + c[2] - c[3], c[0] + c[1] - c[2] - c[3], c[0] - c[1] - c[2] + c[3]];
            let ls = level_scale4((qpc % 6) as usize, 0, 0, &wc);
            for b in 0..4 {
                dc[b] = ((f[b] * ls) << (qpc / 6)) >> 5;
            }
        } else {
            // c (8-305): rows of the 2x4 array from the coded order.
            let cm = [[c[0], c[2]], [c[1], c[5]], [c[3], c[6]], [c[4], c[7]]];
            const A4: [[i32; 4]; 4] = [[1, 1, 1, 1], [1, 1, -1, -1], [1, -1, -1, 1], [1, -1, 1, -1]];
            let qdc = qpc + 3;
            let ls = level_scale4((qdc % 6) as usize, 0, 0, &wc);
            for i in 0..4 {
                let g = [0, 1].map(|j| (0..4).map(|k| A4[i][k] * cm[k][j]).sum::<i32>());
                for (j, f) in [g[0] + g[1], g[0] - g[1]].into_iter().enumerate() {
                    dc[i * 2 + j] = if qdc >= 36 { (f * ls) << (qdc / 6 - 6) } else { (f * ls + (1 << (5 - qdc / 6))) >> (6 - qdc / 6) };
                }
            }
        }
        for b in 0..cmh / 2 {
            let mut blk = mb.chroma_ac[pl][b];
            blk[0] = dc[b];
            dequant4(&mut blk, qpc, true, &wc);
            if blk.iter().any(|v| *v != 0) {
                idct4(&mut blk);
                add_block(dst, cs, cx + (b % 2) * 4, cy + (b / 2) * 4, &blk, 4);
            }
        }
    }
    Ok(())
}

/// Reconstruct Cb/Cr for chroma_format_idc == 3 (prediction and residual like luma).
fn reconstruct_chroma_444(
    pic: &mut Pic, sl: &Slice, addr: usize, mb: &MbData, geo: (usize, usize, usize, usize, usize, usize, usize, usize), neigh: (bool, bool, bool), _qp: i32, inter: usize,
) -> HResult<()> {
    let (_, _, _px, _py, co, cs, cx, cy) = geo;
    let (has_l, has_t, has_tl) = neigh;
    let slice = pic.mbs[addr].slice;
    let ci = sl.constrained_intra;
    // TransformBypassModeFlag uses QPY == 0 (7.4.5). Dequant QP for lossy 4:4:4
    // chroma: FFmpeg/x264 use chroma_qp + PPS offsets (spec 8.5.8 says QPc=QPy).
    let bypass = transform_bypass_mb(pic, mb);
    // Neighbour flags for Intra 4x4 / 8x8 (computed before borrowing a chroma plane).
    let avail4: [[bool; 4]; 16] = std::array::from_fn(|i| {
        let (bx, by) = blk4_pos(i);
        let n = |dx: isize, dy: isize| block_avail(pic, addr, slice, bx as isize + dx, by as isize + dy, i, ci);
        [n(-1, 0), n(0, -1), n(-1, -1), n(1, -1)]
    });
    let avail8: [[bool; 4]; 4] = std::array::from_fn(|b8| {
        let (bx, by) = ((b8 % 2) * 2, (b8 / 2) * 2);
        let n = |dx: isize, dy: isize| block_avail(pic, addr, slice, bx as isize + dx, by as isize + dy, b8 * 4, ci);
        [n(-1, 0), n(0, -1), n(-1, -1), n(2, -1)]
    });
    for pl in 0..2 {
        let qpc = if bypass { 0 } else { chroma_qp(mb.qp, pic.cqo[pl]) + 6 * bd_shift() };
        let wc = sl.scale4[inter * 3 + 1 + pl];
        let w8 = sl.scale8[inter];
        let dst = if pl == 0 { &mut pic.u[co..] } else { &mut pic.v[co..] };
        // Intra prediction and residual are interleaved per block (neighbours need the residual).
        // 4:4:4 Cb/Cr use the luma prediction modes, so 8.5.15 follows those modes too.
        match mb.kind {
            MbKind::I16x16 => {
                pred16(dst, cs, cx, cy, mb.i16_mode, has_l, has_t, has_tl);
                // DC: inverse Hadamard + scaling (same as luma, 8.5.10)
                let mut dc = [0i32; 16];
                let c = &mb.chroma444_dc[pl];
                if !bypass {
                    let mut f = [0i32; 16];
                    for i in 0..4 {
                        let (a, b, cc, d) = (c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]);
                        f[i * 4] = a + b + cc + d;
                        f[i * 4 + 1] = a + b - cc - d;
                        f[i * 4 + 2] = a - b - cc + d;
                        f[i * 4 + 3] = a - b + cc - d;
                    }
                    for j in 0..4 {
                        let (a, b, cc, d) = (f[j], f[4 + j], f[8 + j], f[12 + j]);
                        dc[j] = a + b + cc + d;
                        dc[4 + j] = a + b - cc - d;
                        dc[8 + j] = a - b - cc + d;
                        dc[12 + j] = a - b + cc - d;
                    }
                    let ls = level_scale4((qpc % 6) as usize, 0, 0, &wc);
                    for v in dc.iter_mut() {
                        *v = if qpc >= 36 { (*v * ls) << (qpc / 6 - 6) } else { (*v * ls + (1 << (5 - qpc / 6))) >> (6 - qpc / 6) };
                    }
                } else {
                    dc = *c;
                }
                if bypass && mb.i16_mode <= 1 {
                    let mut rmb = [0i32; 256];
                    for blk in 0..16 {
                        let mut b = mb.chroma444[pl][blk];
                        b[0] = dc[blk];
                        put_res_block(&mut rmb, 16, (blk % 4) * 4, (blk / 4) * 4, &b, 4);
                    }
                    intra_bypass_accum(&mut rmb, 16, 16, mb.i16_mode == 1);
                    add_res_plane(dst, cs, cx, cy, &rmb, 16, 16);
                } else {
                    for blk in 0..16 {
                        let mut b = mb.chroma444[pl][blk];
                        b[0] = dc[blk];
                        if bypass {
                            if b.iter().any(|v| *v != 0) {
                                add_block(dst, cs, cx + (blk % 4) * 4, cy + (blk / 4) * 4, &b, 4);
                            }
                        } else {
                            dequant4(&mut b, qpc, true, &wc);
                            if b.iter().any(|v| *v != 0) {
                                idct4(&mut b);
                                add_block(dst, cs, cx + (blk % 4) * 4, cy + (blk / 4) * 4, &b, 4);
                            }
                        }
                    }
                }
            }
            MbKind::I4x4 => {
                for i in 0..16 {
                    let (bx, by) = blk4_pos(i);
                    let [al, at, atl, atr] = avail4[i];
                    let (x, y) = (cx + bx * 4, cy + by * 4);
                    let mode = mb.modes[by * 4 + bx];
                    pred_nxn(dst, cs, x, y, 4, mode, al, at, atl, atr);
                    let mut b = mb.chroma444[pl][by * 4 + bx];
                    if b.iter().any(|v| *v != 0) {
                        if bypass {
                            if mode <= 1 {
                                intra_bypass_accum(&mut b, 4, 4, mode == 1);
                            }
                        } else {
                            dequant4(&mut b, qpc, false, &wc);
                            idct4(&mut b);
                        }
                        add_block(dst, cs, x, y, &b, 4);
                    }
                }
            }
            MbKind::I8x8 => {
                for b8 in 0..4 {
                    let (bx, by) = ((b8 % 2) * 2, (b8 / 2) * 2);
                    let [al, at, atl, atr] = avail8[b8];
                    let (x, y) = (cx + bx * 4, cy + by * 4);
                    let mode = mb.modes[by * 4 + bx];
                    pred_nxn(dst, cs, x, y, 8, mode, al, at, atl, atr);
                    let mut b = mb.chroma444_8[pl][b8];
                    if b.iter().any(|v| *v != 0) {
                        if bypass {
                            if mode <= 1 {
                                intra_bypass_accum(&mut b, 8, 8, mode == 1);
                            }
                        } else {
                            dequant8(&mut b, qpc, &w8);
                            idct8(&mut b);
                        }
                        add_block(dst, cs, x, y, &b, 8);
                    }
                }
            }
            MbKind::Inter if !mb.t8x8 => {
                for blk in 0..16 {
                    let mut b = mb.chroma444[pl][blk];
                    if b.iter().any(|v| *v != 0) {
                        if !bypass {
                            dequant4(&mut b, qpc, false, &wc);
                            idct4(&mut b);
                        }
                        add_block(dst, cs, cx + (blk % 4) * 4, cy + (blk / 4) * 4, &b, 4);
                    }
                }
            }
            _ => {
                for b8 in 0..4 {
                    let mut b = mb.chroma444_8[pl][b8];
                    if b.iter().any(|v| *v != 0) {
                        if !bypass {
                            dequant8(&mut b, qpc, &w8);
                            idct8(&mut b);
                        }
                        add_block(dst, cs, cx + (b8 % 2) * 8, cy + (b8 / 2) * 8, &b, 8);
                    }
                }
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Inter prediction (8.4.2)

/// Motion-compensate every partition of an inter MB into the picture.
/// Neighbouring 4x4 blocks with identical motion are predicted together.
fn mc_mb(pic: &mut Pic, sl: &Slice, addr: usize) -> HResult<()> {
    let (yo, ys, mx, my, co, cs, _, _) = pic.geo(addr);
    let pos = (yo, ys, co, cs, pic.mb_par(addr));
    let key = |pic: &Pic, x: usize, y: usize| {
        let g = pic.g4(addr, x, y);
        (pic.refi[g], pic.mv[g])
    };
    let same = |pic: &Pic, x4: usize, y4: usize, n: usize| {
        let k = key(pic, x4, y4);
        (y4..y4 + n).all(|y| (x4..x4 + n).all(|x| key(pic, x, y) == k))
    };
    if same(pic, 0, 0, 4) {
        let g = pic.g4(addr, 0, 0);
        return mc_block(pic, sl, pos, mx, my, 16, g);
    }
    for q in 0..4 {
        let (qx, qy) = ((q % 2) * 2, (q / 2) * 2);
        if same(pic, qx, qy, 2) {
            let g = pic.g4(addr, qx, qy);
            mc_block(pic, sl, pos, mx + qx * 4, my + qy * 4, 8, g)?;
        } else {
            for k in 0..4 {
                let (x, y) = (qx + k % 2, qy + k / 2);
                let g = pic.g4(addr, x, y);
                mc_block(pic, sl, pos, mx + x * 4, my + y * 4, 4, g)?;
            }
        }
    }
    Ok(())
}

/// The picture reference index `r` of list `list` names: a frame / field of
/// the list, or for an MBAFF field macroblock of parity `par` (1 top, 2
/// bottom) a field of frame r / 2: the same parity for even r, the other for odd.
fn ref_of(sl: &Slice, list: usize, r: i8, par: u8) -> HResult<&Arc<RefPic>> {
    if par == 0 {
        return sl.lists[list].get(r as usize).ok_or_else(|| format!("reference index {r} out of range (list {list} has {})", sl.lists[list].len()));
    }
    let f = sl.mfields[list].get(r as usize >> 1).ok_or_else(|| format!("field reference index {r} out of range (list {list} has {} frames)", sl.mfields[list].len()))?;
    let p = if r % 2 == 0 { par - 1 } else { 2 - par };
    Ok(&f[p as usize])
}

/// Weighted sample prediction parameters for a plane (0 Y, 1 Cb, 2 Cr):
/// (logWD, w0, w1, o0, o1), or None for the default (average) prediction.
fn weights(sl: &Slice, refi: [i8; 2], plane: usize, par: u8) -> Option<(i32, i32, i32, i32, i32)> {
    let (r0, r1) = (refi[0].max(0) as usize, refi[1].max(0) as usize);
    // (MBAFF field macroblocks: explicit weights of frame r / 2, implicit ones by field order.)
    let (w0, w1) = if par != 0 { (r0 >> 1, r1 >> 1) } else { (r0, r1) };
    match sl.wmode {
        1 => {
            let get = |list: usize, r: usize| if plane == 0 { sl.lw[list][r] } else { sl.cw[list][r][plane - 1] };
            let (a, b) = (get(0, w0), get(1, w1));
            let lwd = if plane == 0 { sl.luma_denom } else { sl.chroma_denom };
            // (Offsets are given for 8 bits: scaled to the stream's depth.)
            let sh = bd_shift();
            Some((lwd, a[0], b[0], a[1] << sh, b[1] << sh))
        }
        2 if refi[0] >= 0 && refi[1] >= 0 => {
            let (p0, p1) = match (ref_of(sl, 0, refi[0], par), ref_of(sl, 1, refi[1], par)) {
                (Ok(a), Ok(b)) => (a.poc, b.poc),
                _ => return None,
            };
            let cur = if par != 0 { sl.field_poc[par as usize - 1] } else { sl.cur_poc };
            let tb = (cur - p0).clamp(-128, 127);
            let td = (p1 - p0).clamp(-128, 127);
            if td == 0 || sl.long_term[0].get(w0).copied().unwrap_or(false) || sl.long_term[1].get(w1).copied().unwrap_or(false) {
                return Some((5, 32, 32, 0, 0));
            }
            let tx = (16384 + (td / 2).abs()) / td;
            let dsf = ((tb * tx + 32) >> 6).clamp(-1024, 1023);
            if (dsf >> 2) < -64 || (dsf >> 2) > 128 {
                Some((5, 32, 32, 0, 0))
            } else {
                Some((5, 64 - (dsf >> 2), dsf >> 2, 0, 0))
            }
        }
        _ => None,
    }
}

/// Predict a square block of `n` luma samples at (px, py) using the motion of 4x4 block `g`.
/// `pos`: where the macroblock writes (luma offset, stride, chroma offset, stride)
/// and its MBAFF field parity (0 frame macroblock: see `Pic::geo`).
fn mc_block(pic: &mut Pic, sl: &Slice, pos: (usize, usize, usize, usize, u8), px: usize, py: usize, n: usize, g: usize) -> HResult<()> {
    let par = pos.4;
    let refi = pic.refi[g];
    let mv = pic.mv[g];
    let mut luma = [[0 as Px; 256]; 2];
    // 4:4:4 chroma matches luma size (n×n up to 16); 4:2:x fits in 128.
    let mut chroma = [[[0 as Px; 256]; 2]; 2];
    let mx = maxv();
    let mut used = [false; 2];
    // Chroma block: full size for 4:4:4; else n/2 wide, n/2 (4:2:0) or n (4:2:2) high.
    let cf = pic.cf;
    let (cn, cnh, cyb, cx0) = if cf == 3 {
        (n, n, py, px)
    } else {
        (n / 2, n / 2 * cf, py * cf / 2, px / 2)
    };
    for list in 0..2 {
        if refi[list] < 0 {
            continue;
        }
        let r = ref_of(sl, list, refi[list], par)?;
        if r.w_mbs != pic.w_mbs || r.h_mbs * (1 + (par != 0) as usize) != pic.h_mbs {
            return Err("reference picture size mismatch".into());
        }
        // The reference may still be decoding: wait for the rows read here
        // (luma 6-tap: 3 below the block; chroma: 1 below, in luma rows).
        let luma_rows = py as i32 + (mv[list][1] as i32 >> 2) + n as i32 + 3;
        r.ready.wait(luma_rows.max(1) as usize);
        mc_luma(r.y(), r.w_mbs * 16, r.h_mbs * 16, px as i32, py as i32, n, mv[list], &mut luma[list]);
        if cf == 3 {
            // ChromaArrayType 3: same 6-tap luma filter on full-res Cb/Cr (8.4.2.2.1 / 8.4.2.2.2).
            let (cw, ch) = (r.w_mbs * 16, r.h_mbs * 16);
            mc_luma(r.u(), cw, ch, px as i32, py as i32, n, mv[list], &mut chroma[list][0]);
            mc_luma(r.v(), cw, ch, px as i32, py as i32, n, mv[list], &mut chroma[list][1]);
        } else {
            // (Chroma vectors in eighths of a chroma sample: 4:2:2's vertical
            // quarter-sample luma vector is already in chroma samples, 8-232.)
            let mut cmv = mv[list];
            if cf == 2 {
                cmv[1] = cmv[1].wrapping_mul(2);
            } else {
                // Fields of opposite parity: the chroma vector moves a quarter sample (Table 8-10).
                match (if par != 0 { par } else { sl.parity }, r.parity) {
                    (1, 2) => cmv[1] -= 2,
                    (2, 1) => cmv[1] += 2,
                    _ => {}
                }
            }
            let chroma_rows = cyb as i32 + (cmv[1] as i32 >> 3) + cnh as i32 + 1;
            r.ready.wait((chroma_rows * 2 / cf as i32).max(1) as usize);
            let (cw, ch) = (r.w_mbs * 8, r.h_mbs * 8 * cf);
            mc_chroma(r.u(), cw, ch, cx0, cyb, cn, cnh, cmv, &mut chroma[list][0]);
            mc_chroma(r.v(), cw, ch, cx0, cyb, cn, cnh, cmv, &mut chroma[list][1]);
        }
        used[list] = true;
    }
    if !used[0] && !used[1] {
        return Err("inter block without prediction".into());
    }
    let (yo, ys, co, cs, _) = pos;
    for plane in 0..3 {
        let (size, rows, stride, x0, y0, off) = if plane == 0 {
            (n, n, ys, px, py, yo)
        } else {
            (cn, cnh, cs, cx0, cyb, co)
        };
        let srcs: [&[Px]; 2] = if plane == 0 { [&luma[0], &luma[1]] } else { [&chroma[0][plane - 1], &chroma[1][plane - 1]] };
        let w = weights(sl, refi, plane, par);
        let dst = match plane {
            0 => &mut pic.y,
            1 => &mut pic.u,
            _ => &mut pic.v,
        };
        for i in 0..rows {
            for j in 0..size {
                let k = i * size + j;
                let v = if used[0] && used[1] {
                    let (a, b) = (srcs[0][k] as i32, srcs[1][k] as i32);
                    match w {
                        Some((lwd, w0, w1, o0, o1)) => ((a * w0 + b * w1 + (1 << lwd)) >> (lwd + 1)) + ((o0 + o1 + 1) >> 1),
                        None => (a + b + 1) >> 1,
                    }
                } else {
                    let list = if used[0] { 0 } else { 1 };
                    let a = srcs[list][k] as i32;
                    match w {
                        Some((lwd, w0, w1, o0, o1)) if sl.wmode == 1 => {
                            let (ww, o) = if list == 0 { (w0, o0) } else { (w1, o1) };
                            if lwd >= 1 {
                                ((a * ww + (1 << (lwd - 1))) >> lwd) + o
                            } else {
                                a * ww + o
                            }
                        }
                        _ => a,
                    }
                };
                dst[off + (y0 + i) * stride + x0 + j] = v.clamp(0, mx) as Px;
            }
        }
    }
    Ok(())
}

/// Luma-style sample interpolation (8.4.2.2.1): 6-tap half samples, bilinear quarter samples.
/// Also used for Cb/Cr when ChromaArrayType is 3 (8.4.2.2.2).
fn mc_luma(src: &[Px], pw: usize, ph: usize, px: i32, py: i32, n: usize, mv: [i16; 2], out: &mut [Px]) {
    let (pw, ph) = (pw as i32, ph as i32);
    let xi = px + (mv[0] as i32 >> 2);
    let yi = py + (mv[1] as i32 >> 2);
    let (fx, fy) = ((mv[0] & 3) as u8, (mv[1] & 3) as u8);
    let stride = pw as usize;
    // Window of reference samples around the block: (n + 5)^2, origin (xi - 2, yi - 2).
    let ww = n + 5;
    let mut win = [0 as Px; 21 * 21];
    let (x0, y0) = (xi - 2, yi - 2);
    if x0 >= 0 && y0 >= 0 && x0 + ww as i32 <= pw && y0 + ww as i32 <= ph {
        for rr in 0..ww {
            let s = (y0 as usize + rr) * stride + x0 as usize;
            win[rr * ww..rr * ww + ww].copy_from_slice(&src[s..s + ww]);
        }
    } else {
        for rr in 0..ww {
            let y = (y0 + rr as i32).clamp(0, ph - 1) as usize * stride;
            for cc in 0..ww {
                win[rr * ww + cc] = src[y + (x0 + cc as i32).clamp(0, pw - 1) as usize];
            }
        }
    }
    let w = |rr: usize, cc: usize| win[rr * ww + cc] as i32;
    if fx == 0 && fy == 0 {
        for i in 0..n {
            out[i * n..i * n + n].copy_from_slice(&win[(i + 2) * ww + 2..(i + 2) * ww + 2 + n]);
        }
        return;
    }
    let tap = |a: i32, b: i32, c: i32, d: i32, e: i32, f: i32| a - 5 * b + 20 * c + 20 * d - 5 * e + f;
    let mx = maxv();
    let clip = |v: i32| v.clamp(0, mx);
    // Horizontal-only and vertical-only positions need a single 6-tap pass.
    if fy == 0 {
        for i in 0..n {
            let rr = i + 2;
            for j in 0..n {
                let b = clip((tap(w(rr, j), w(rr, j + 1), w(rr, j + 2), w(rr, j + 3), w(rr, j + 4), w(rr, j + 5)) + 16) >> 5);
                out[i * n + j] = match fx {
                    1 => (w(rr, j + 2) + b + 1) >> 1,
                    2 => b,
                    _ => (b + w(rr, j + 3) + 1) >> 1,
                } as Px;
            }
        }
        return;
    }
    if fx == 0 {
        for i in 0..n {
            for j in 0..n {
                let cc = j + 2;
                let h = clip((tap(w(i, cc), w(i + 1, cc), w(i + 2, cc), w(i + 3, cc), w(i + 4, cc), w(i + 5, cc)) + 16) >> 5);
                out[i * n + j] = match fy {
                    1 => (w(i + 2, cc) + h + 1) >> 1,
                    2 => h,
                    _ => (w(i + 3, cc) + h + 1) >> 1,
                } as Px;
            }
        }
        return;
    }
    // Remaining positions: diagonal quarter samples (b/s with h/m) and the
    // positions using the centre half sample j.
    let need_j = fx == 2 || fy == 2;
    // b1: horizontal half samples between columns j+2 and j+3, per window row
    let mut b1 = [0i32; 21 * 16];
    let rows = if need_j { 0..ww } else { 2..n + 4 };
    for rr in rows {
        for j in 0..n {
            b1[rr * n + j] = tap(w(rr, j), w(rr, j + 1), w(rr, j + 2), w(rr, j + 3), w(rr, j + 4), w(rr, j + 5));
        }
    }
    // h1: vertical half samples between rows i+2 and i+3, columns j+2 and j+3
    let mut h1 = [0i32; 16 * 17];
    let need_h = fx != 2;
    if need_h {
        for i in 0..n {
            for k in 0..n + 1 {
                let cc = k + 2;
                h1[i * (n + 1) + k] = tap(w(i, cc), w(i + 1, cc), w(i + 2, cc), w(i + 3, cc), w(i + 4, cc), w(i + 5, cc));
            }
        }
    }
    for i in 0..n {
        for j in 0..n {
            let b = clip((b1[(i + 2) * n + j] + 16) >> 5);
            let sv = clip((b1[(i + 3) * n + j] + 16) >> 5);
            let h = clip((h1[i * (n + 1) + j] + 16) >> 5);
            let m = clip((h1[i * (n + 1) + j + 1] + 16) >> 5);
            let jj = || {
                let t = |k: usize| b1[(i + k) * n + j];
                clip((tap(t(0), t(1), t(2), t(3), t(4), t(5)) + 512) >> 10)
            };
            let v = match (fx, fy) {
                (1, 1) => (b + h + 1) >> 1,
                (3, 1) => (b + m + 1) >> 1,
                (1, 3) => (h + sv + 1) >> 1,
                (3, 3) => (m + sv + 1) >> 1,
                (2, 1) => (b + jj() + 1) >> 1,
                (2, 2) => jj(),
                (2, 3) => (jj() + sv + 1) >> 1,
                (1, 2) => (h + jj() + 1) >> 1,
                _ => (jj() + m + 1) >> 1, // (3, 2)
            };
            out[i * n + j] = v as Px;
        }
    }
}

/// Chroma sample interpolation (8.4.2.2.2): 1/8-sample bilinear.
/// Chroma sample interpolation (8.4.2.2.2) of an n x h block, `mv` in eighths.
#[allow(clippy::too_many_arguments)]
fn mc_chroma(src: &[Px], pw: usize, ph: usize, cx: usize, cy: usize, n: usize, h: usize, mv: [i16; 2], out: &mut [Px]) {
    let xi = cx as i32 + (mv[0] as i32 >> 3);
    let yi = cy as i32 + (mv[1] as i32 >> 3);
    let (fx, fy) = ((mv[0] & 7) as i32, (mv[1] & 7) as i32);
    // (n + 1) x (h + 1) window, edge-clamped only when it leaves the picture
    let (ww, wh) = (n + 1, h + 1);
    let mut win = [0 as Px; 9 * 17];
    if xi >= 0 && yi >= 0 && xi as usize + ww <= pw && yi as usize + wh <= ph {
        for r in 0..wh {
            let s = (yi as usize + r) * pw + xi as usize;
            win[r * ww..r * ww + ww].copy_from_slice(&src[s..s + ww]);
        }
    } else {
        let (pwi, phi) = (pw as i32, ph as i32);
        for r in 0..wh {
            let y = (yi + r as i32).clamp(0, phi - 1) as usize * pw;
            for c in 0..ww {
                win[r * ww + c] = src[y + (xi + c as i32).clamp(0, pwi - 1) as usize];
            }
        }
    }
    if fx == 0 && fy == 0 {
        for i in 0..h {
            out[i * n..i * n + n].copy_from_slice(&win[i * ww..i * ww + n]);
        }
        return;
    }
    let (w00, w01, w10, w11) = ((8 - fx) * (8 - fy), fx * (8 - fy), (8 - fx) * fy, fx * fy);
    for i in 0..h {
        for j in 0..n {
            let o = i * ww + j;
            let v = w00 * win[o] as i32 + w01 * win[o + 1] as i32 + w10 * win[o + ww] as i32 + w11 * win[o + ww + 1] as i32;
            out[i * n + j] = ((v + 32) >> 6) as Px;
        }
    }
}

fn add_block(dst: &mut [Px], stride: usize, x: usize, y: usize, r: &[i32], n: usize) {
    let mx = maxv();
    for i in 0..n {
        for j in 0..n {
            let p = &mut dst[(y + i) * stride + x + j];
            *p = (*p as i32 + r[i * n + j]).clamp(0, mx) as Px;
        }
    }
}

/// Whether the 4x4 block at (bx, by) (4x4 units relative to the MB, may be
/// outside it) has been decoded before the current block `cur` (z-index of
/// the current 4x4 block's first 4x4) of size `n` (4 or 8).
fn block_avail(pic: &Pic, addr: usize, slice: u32, bx: isize, by: isize, cur: usize, constrained: bool) -> bool {
    if (0..4).contains(&bx) && (0..4).contains(&by) {
        // inside the current MB: decoded if its z-index is smaller
        let z = zindex(bx as usize, by as usize);
        return z < cur;
    }
    // (The MB to the right, or below: not decoded yet.) MBAFF: a left column of
    // a frame macroblock beside a field pair alternates between its two macroblocks.
    let ok = |yn: isize| nb_loc(pic, addr, slice, loc4(bx), yn, 16, 16).is_some_and(|(a, _, _)| !(constrained && pic.mbs[a].kind == MbKind::Inter));
    ok(loc4(by)) && (!(pic.mbaff && bx < 0 && by >= 0) || ok(loc4(by) + 1))
}

fn zindex(bx: usize, by: usize) -> usize {
    (by / 2) * 8 + (bx / 2) * 4 + (by % 2) * 2 + (bx % 2)
}

/// Intra 4x4 / 8x8 prediction (8.3.1.2 / 8.3.2.2). `n` = 4 or 8.
fn pred_nxn(dst: &mut [Px], stride: usize, x: usize, y: usize, n: usize, mode: u8, has_l: bool, has_t: bool, has_tl: bool, has_tr: bool) {
    let mx = maxv();
    // top[0] = p[-1,-1], top[1 + i] = p[i,-1]; left[0] = p[-1,-1], left[1 + i] = p[-1,i]
    let mut top = [0i32; 17];
    let mut left = [0i32; 17];
    if has_t {
        for i in 0..n {
            top[1 + i] = dst[(y - 1) * stride + x + i] as i32;
        }
        for i in n..2 * n {
            top[1 + i] = if has_tr { dst[(y - 1) * stride + x + i] as i32 } else { top[n] };
        }
    }
    if has_l {
        for i in 0..n {
            left[1 + i] = dst[(y + i) * stride + x - 1] as i32;
        }
    }
    if has_tl {
        top[0] = dst[(y - 1) * stride + x - 1] as i32;
        left[0] = top[0];
    }
    if n == 8 {
        // reference sample filtering (8.3.2.2.1)
        let (t, l) = (top, left);
        if has_tl {
            let v = if has_t && has_l {
                (t[1] + 2 * t[0] + l[1] + 2) >> 2
            } else if has_t {
                (3 * t[0] + t[1] + 2) >> 2
            } else if has_l {
                (3 * t[0] + l[1] + 2) >> 2
            } else {
                t[0]
            };
            top[0] = v;
            left[0] = v;
        }
        if has_t {
            top[1] = if has_tl { (t[0] + 2 * t[1] + t[2] + 2) >> 2 } else { (3 * t[1] + t[2] + 2) >> 2 };
            for i in 1..15 {
                top[1 + i] = (t[i] + 2 * t[1 + i] + t[2 + i] + 2) >> 2;
            }
            top[16] = (t[15] + 3 * t[16] + 2) >> 2;
        }
        if has_l {
            left[1] = if has_tl { (l[0] + 2 * l[1] + l[2] + 2) >> 2 } else { (3 * l[1] + l[2] + 2) >> 2 };
            for i in 1..7 {
                left[1 + i] = (l[i] + 2 * l[1 + i] + l[2 + i] + 2) >> 2;
            }
            left[8] = (l[7] + 3 * l[8] + 2) >> 2;
        }
    }
    let p_t = |i: isize| top[(i + 1) as usize]; // p[i,-1], i >= -1
    let p_l = |i: isize| left[(i + 1) as usize]; // p[-1,i], i >= -1
    let ni = n as isize;
    for yy in 0..ni {
        for xx in 0..ni {
            let v = match mode {
                0 => p_t(xx),
                1 => p_l(yy),
                2 => {
                    let st: i32 = (0..ni).map(p_t).sum();
                    let sl: i32 = (0..ni).map(p_l).sum();
                    let sh = if n == 4 { 3 } else { 4 };
                    if has_t && has_l {
                        (st + sl + (1 << (sh - 1))) >> sh
                    } else if has_l {
                        (sl + (1 << (sh - 2))) >> (sh - 1)
                    } else if has_t {
                        (st + (1 << (sh - 2))) >> (sh - 1)
                    } else {
                        (mx + 1) / 2
                    }
                }
                3 => {
                    if xx == ni - 1 && yy == ni - 1 {
                        (p_t(2 * ni - 2) + 3 * p_t(2 * ni - 1) + 2) >> 2
                    } else {
                        (p_t(xx + yy) + 2 * p_t(xx + yy + 1) + p_t(xx + yy + 2) + 2) >> 2
                    }
                }
                4 => {
                    if xx > yy {
                        (p_t(xx - yy - 2) + 2 * p_t(xx - yy - 1) + p_t(xx - yy) + 2) >> 2
                    } else if xx < yy {
                        (p_l(yy - xx - 2) + 2 * p_l(yy - xx - 1) + p_l(yy - xx) + 2) >> 2
                    } else {
                        (p_t(0) + 2 * p_t(-1) + p_l(0) + 2) >> 2
                    }
                }
                5 => {
                    let z = 2 * xx - yy;
                    if z >= 0 && z & 1 == 0 {
                        (p_t(xx - (yy >> 1) - 1) + p_t(xx - (yy >> 1)) + 1) >> 1
                    } else if z >= 0 {
                        (p_t(xx - (yy >> 1) - 2) + 2 * p_t(xx - (yy >> 1) - 1) + p_t(xx - (yy >> 1)) + 2) >> 2
                    } else if z == -1 {
                        (p_l(0) + 2 * p_l(-1) + p_t(0) + 2) >> 2
                    } else {
                        (p_l(yy - 2 * xx - 1) + 2 * p_l(yy - 2 * xx - 2) + p_l(yy - 2 * xx - 3) + 2) >> 2
                    }
                }
                6 => {
                    let z = 2 * yy - xx;
                    if z >= 0 && z & 1 == 0 {
                        (p_l(yy - (xx >> 1) - 1) + p_l(yy - (xx >> 1)) + 1) >> 1
                    } else if z >= 0 {
                        (p_l(yy - (xx >> 1) - 2) + 2 * p_l(yy - (xx >> 1) - 1) + p_l(yy - (xx >> 1)) + 2) >> 2
                    } else if z == -1 {
                        (p_l(0) + 2 * p_l(-1) + p_t(0) + 2) >> 2
                    } else {
                        (p_t(xx - 2 * yy - 1) + 2 * p_t(xx - 2 * yy - 2) + p_t(xx - 2 * yy - 3) + 2) >> 2
                    }
                }
                7 => {
                    if yy & 1 == 0 {
                        (p_t(xx + (yy >> 1)) + p_t(xx + (yy >> 1) + 1) + 1) >> 1
                    } else {
                        (p_t(xx + (yy >> 1)) + 2 * p_t(xx + (yy >> 1) + 1) + p_t(xx + (yy >> 1) + 2) + 2) >> 2
                    }
                }
                _ => {
                    let z = xx + 2 * yy;
                    let lim = 2 * ni - 3;
                    if z < lim && z & 1 == 0 {
                        (p_l(yy + (xx >> 1)) + p_l(yy + (xx >> 1) + 1) + 1) >> 1
                    } else if z < lim {
                        (p_l(yy + (xx >> 1)) + 2 * p_l(yy + (xx >> 1) + 1) + p_l(yy + (xx >> 1) + 2) + 2) >> 2
                    } else if z == lim {
                        (p_l(ni - 2) + 3 * p_l(ni - 1) + 2) >> 2
                    } else {
                        p_l(ni - 1)
                    }
                }
            };
            dst[(y + yy as usize) * stride + x + xx as usize] = v.clamp(0, mx) as Px;
        }
    }
}

/// Intra prediction from the left, from above, or both: refused where there is
/// no picture on that side (only a damaged stream asks for it).
fn inside(x: usize, y: usize, left: bool, top: bool, both: bool) -> HResult<()> {
    if (x == 0 && (left || both)) || (y == 0 && (top || both)) {
        return Err("H.264: a block predicted from outside the picture (damaged?)".into());
    }
    Ok(())
}

fn pred16(dst: &mut [Px], stride: usize, x: usize, y: usize, mode: u8, has_l: bool, has_t: bool, has_tl: bool) {
    let mx = maxv();
    let t = |i: usize| dst[(y - 1) * stride + x + i] as i32;
    let l = |i: usize| dst[(y + i) * stride + x - 1] as i32;
    let mut out = [0 as Px; 256];
    match mode {
        0 => {
            for i in 0..16 {
                for j in 0..16 {
                    out[i * 16 + j] = t(j) as Px;
                }
            }
        }
        1 => {
            for i in 0..16 {
                for j in 0..16 {
                    out[i * 16 + j] = l(i) as Px;
                }
            }
        }
        2 => {
            let st: i32 = if has_t { (0..16).map(t).sum() } else { 0 };
            let sl: i32 = if has_l { (0..16).map(l).sum() } else { 0 };
            let v = if has_t && has_l {
                (st + sl + 16) >> 5
            } else if has_l {
                (sl + 8) >> 4
            } else if has_t {
                (st + 8) >> 4
            } else {
                (mx + 1) / 2
            };
            out.fill(v as Px);
        }
        _ => {
            let tl = if has_tl { dst[(y - 1) * stride + x - 1] as i32 } else { 0 };
            let tt = |i: isize| if i < 0 { tl } else { t(i as usize) };
            let ll = |i: isize| if i < 0 { tl } else { l(i as usize) };
            let mut h = 0;
            let mut v = 0;
            for k in 0..8isize {
                h += (k + 1) as i32 * (tt(8 + k) - tt(6 - k));
                v += (k + 1) as i32 * (ll(8 + k) - ll(6 - k));
            }
            let a = 16 * (l(15) + t(15));
            let b = (5 * h + 32) >> 6;
            let c = (5 * v + 32) >> 6;
            for i in 0..16i32 {
                for j in 0..16i32 {
                    out[(i * 16 + j) as usize] = ((a + b * (j - 7) + c * (i - 7) + 16) >> 5).clamp(0, mx) as Px;
                }
            }
        }
    }
    for i in 0..16 {
        dst[(y + i) * stride + x..(y + i) * stride + x + 16].copy_from_slice(&out[i * 16..i * 16 + 16]);
    }
}

/// `has_lh`: the left samples of chroma rows 0-3 / 4-7 can be used (they differ
/// only in MBAFF); DC prediction asks per 4x4 block (the other modes are only
/// coded where their neighbours exist).
fn pred_chroma(dst: &mut [Px], stride: usize, x: usize, y: usize, mode: u8, ch: usize, has_lh: [bool; 4], has_t: bool, has_tl: bool) {
    let mx = maxv();
    let t = |i: usize| dst[(y - 1) * stride + x + i] as i32;
    let l = |i: usize| dst[(y + i) * stride + x - 1] as i32;
    let mut out = [0 as Px; 128];
    match mode {
        0 => {
            for b in 0..ch / 2 {
                let (xo, yo) = ((b % 2) * 4, (b / 2) * 4);
                let has_l = has_lh[b / 2];
                let st: i32 = if has_t { (0..4).map(|i| t(xo + i)).sum() } else { 0 };
                let sl: i32 = if has_l { (0..4).map(|i| l(yo + i)).sum() } else { 0 };
                let v = if (xo == 0 && yo == 0) || (xo > 0 && yo > 0) {
                    if has_t && has_l {
                        (st + sl + 4) >> 3
                    } else if has_l {
                        (sl + 2) >> 2
                    } else if has_t {
                        (st + 2) >> 2
                    } else {
                        (mx + 1) / 2
                    }
                } else if xo > 0 {
                    if has_t {
                        (st + 2) >> 2
                    } else if has_l {
                        (sl + 2) >> 2
                    } else {
                        (mx + 1) / 2
                    }
                } else if has_l {
                    (sl + 2) >> 2
                } else if has_t {
                    (st + 2) >> 2
                } else {
                    (mx + 1) / 2
                };
                for i in 0..4 {
                    for j in 0..4 {
                        out[(yo + i) * 8 + xo + j] = v as Px;
                    }
                }
            }
        }
        1 => {
            for i in 0..ch {
                for j in 0..8 {
                    out[i * 8 + j] = l(i) as Px;
                }
            }
        }
        2 => {
            for i in 0..ch {
                for j in 0..8 {
                    out[i * 8 + j] = t(j) as Px;
                }
            }
        }
        _ => {
            let tl = if has_tl { dst[(y - 1) * stride + x - 1] as i32 } else { 0 };
            let tt = |i: isize| if i < 0 { tl } else { t(i as usize) };
            let ll = |i: isize| if i < 0 { tl } else { l(i as usize) };
            // 8.3.4.4: yCF = 4 for 4:2:2 (16 rows).
            let ycf = if ch == 16 { 4isize } else { 0 };
            let mut h = 0;
            let mut v = 0;
            for k in 0..4isize {
                h += (k + 1) as i32 * (tt(4 + k) - tt(2 - k));
            }
            for k in 0..4 + ycf {
                v += (k + 1) as i32 * (ll(4 + ycf + k) - ll(2 + ycf - k));
            }
            let a = 16 * (l(ch - 1) + t(7));
            let b = (34 * h + 32) >> 6;
            let c = ((34 - 29 * (ch == 16) as i32) * v + 32) >> 6;
            for i in 0..ch as i32 {
                for j in 0..8i32 {
                    out[(i * 8 + j) as usize] = ((a + b * (j - 3) + c * (i - 3 - ycf as i32) + 16) >> 5).clamp(0, mx) as Px;
                }
            }
        }
    }
    for i in 0..ch {
        dst[(y + i) * stride + x..(y + i) * stride + x + 8].copy_from_slice(&out[i * 8..i * 8 + 8]);
    }
}

// ---------------------------------------------------------------------------
// Deblocking (8.7)

/// Whether the 4x4 luma block `g` (of MB `mb`) has non-zero coefficients.
fn has_coeffs(pic: &Pic, mb: usize, g: usize) -> bool {
    let w4 = pic.w4();
    let (x, y) = ((g % w4) % 4, (g / w4) % 4);
    (pic.mbs[mb].cbf_luma >> (y * 4 + x)) & 1 == 1
}

/// Boundary strength (8.7.2.1) between 4x4 blocks gp (in MB pm) and gq (in MB qm).
fn boundary_strength(pic: &Pic, pm: usize, qm: usize, gp: usize, gq: usize, mb_edge: bool, vertical: bool) -> i32 {
    if is_intra(pic.mbs[pm].kind) || is_intra(pic.mbs[qm].kind) {
        // Field pictures: horizontal macroblock edges get 3 (8.7.2.1).
        return if mb_edge && (!pic.field || vertical) { 4 } else { 3 };
    }
    // Field motion: a vertical difference of 2 quarter field samples is 4 frame ones.
    let lim = if pic.field { 2 } else { 4 };
    if has_coeffs(pic, pm, gp) || has_coeffs(pic, qm, gq) {
        return 2;
    }
    let (rp, rq) = (pic.refid[gp], pic.refid[gq]);
    let (mp, mq) = (pic.mv[gp], pic.mv[gq]);
    let far = |a: [i16; 2], b: [i16; 2]| (a[0] as i32 - b[0] as i32).abs() >= 4 || (a[1] as i32 - b[1] as i32).abs() >= lim;
    let mut v = rp[0] != rq[0];
    if !v && rp[0] != -1 {
        v = far(mp[0], mq[0]);
    }
    if !v {
        v = rp[1] != rq[1] || far(mp[1], mq[1]);
    }
    if v {
        if rp[0] != rq[1] || rp[1] != rq[0] {
            return 1;
        }
        return (far(mp[0], mq[1]) || far(mp[1], mq[0])) as i32;
    }
    0
}

/// The picture's three sample planes, shared by the deblocking threads (each
/// macroblock writes only its own samples and the edges of its left and top
/// neighbours; the wavefront order keeps those apart).
struct DeblockPlanes {
    p: [(*mut Px, usize); 3],
}
// SAFETY: pointers into the picture's plane buffers that outlive deblocking;
// wavefront order keeps concurrent writers on disjoint samples (see get()).
unsafe impl Send for DeblockPlanes {}
unsafe impl Sync for DeblockPlanes {}

impl DeblockPlanes {
    #[allow(clippy::mut_from_ref)]
    fn get(&self, i: usize) -> &mut [Px] {
        // SAFETY: the planes outlive the deblocking; threads touch disjoint
        // samples at any one time (see deblock).
        unsafe { std::slice::from_raw_parts_mut(self.p[i].0, self.p[i].1) }
    }
}

/// Deblocking (8.7) in the spec's raster order: macroblock (r, c) changes
/// its own samples and the edges of (r, c - 1) and (r - 1, c), and reads no
/// further (run row by row behind the decoding: deblock_behind).
/// One macroblock's deblocking (its left and top edges and inner edges).
fn deblock_mb(pic: &Pic, planes: &DeblockPlanes, addr: usize) {
    let w = pic.w_mbs;
    let w4 = pic.w4();
    let m = pic.mbs[addr];
    if m.disable_deblock == 1 {
        return;
    }
    let (mbx, mby) = (addr % w, addr / w);
    let left = if mbx > 0 { Some(addr - 1) } else { None };
    let top = if mby > 0 { Some(addr - w) } else { None };
    let ok = |n: Option<usize>| n.filter(|&a| m.disable_deblock != 2 || pic.mbs[a].slice == m.slice);
    let (left, top) = (ok(left), ok(top));
    for dir in 0..2 {
        // dir 0: vertical edges, 1: horizontal edges
        let nbr = if dir == 0 { left } else { top };
        let mut bss = [[0i32; 4]; 4];
        // Luma. (4:2:2 chroma uses the strengths of horizontal luma edges 4 and
        // 12 too, so those are found even where an 8x8 transform skips them.)
        let chroma_only = |e: usize| e % 2 == 1 && m.t8x8;
        for e in 0..4 {
            if e > 0 && chroma_only(e) && !(pic.cf == 2 && dir == 1) {
                continue;
            }
            let p_mb = if e == 0 {
                match nbr {
                    Some(a) => a,
                    None => continue,
                }
            } else {
                addr
            };
            let mut bs = [0i32; 4];
            for k in 0..4 {
                let (qx, qy) = if dir == 0 { (mbx * 4 + e, mby * 4 + k) } else { (mbx * 4 + k, mby * 4 + e) };
                let (px, py) = if dir == 0 { (qx - 1, qy) } else { (qx, qy - 1) };
                bs[k] = boundary_strength(pic, p_mb, addr, py * w4 + px, qy * w4 + qx, e == 0, dir == 0);
            }
            bss[e] = bs;
            if bs == [0; 4] || (e > 0 && chroma_only(e)) {
                continue;
            }
            let qpav = (pic.mbs[p_mb].qp + m.qp + 1) >> 1;
            let ys = pic.ys();
            filter_edge(planes.get(0), ys, mbx * 16, mby * 16, dir, e * 4, 16, bs, qpav, m.alpha_off, m.beta_off, false);
        }
        // Chroma: edge k (every 4 chroma samples) uses the strengths of the luma
        // edge holding luma sample (2x, y) (4:2:2) or (2x, 2y) (4:2:0); for 4:4:4
        // chroma edges match luma edges 0..3.
        let (cw, ch) = (pic.cmw(), pic.cmh());
        let n_edges = if pic.cf == 3 || (dir == 1 && pic.cf == 2) { 4 } else { 2 };
        for e in 0..n_edges {
            let le = if n_edges == 4 { e } else { e * 2 };
            let bs = bss[le];
            if bs == [0; 4] {
                continue;
            }
            let p_mb = if e == 0 { nbr.unwrap() } else { addr };
            let cs = pic.cs();
            for pl in 0..2 {
                // ChromaArrayType 3: luma-style filter (8.7.2.3); QPav uses chroma_qp like FFmpeg/x264.
                let qpp = chroma_qp(pic.mbs[p_mb].qp, pic.cqo[pl]);
                let qpq = chroma_qp(m.qp, pic.cqo[pl]);
                let qpav = (qpp + qpq + 1) >> 1;
                let chroma_f = pic.cf != 3;
                let len = if dir == 0 { ch } else { cw };
                filter_edge(planes.get(1 + pl), cs, mbx * cw, mby * ch, dir, e * 4, len, bs, qpav, m.alpha_off, m.beta_off, chroma_f);
            }
        }
    }
}

/// MBAFF: the macroblock slot holding luma (or chroma, `chroma`) row `yy` of
/// pair column `px`, and the row inside that macroblock.
fn mbaff_mb_at(pic: &Pic, px: usize, yy: usize, chroma: bool) -> (usize, usize) {
    let (h, w) = (if chroma { 2 * pic.cmh() } else { 32 }, pic.w_mbs);
    let (py, local) = (yy / h, yy % h);
    let top = 2 * py * w + px;
    if pic.mbs[top].field {
        (top + w * (local % 2), local / 2)
    } else {
        (top + w * (local >= h / 2) as usize, local % (h / 2))
    }
}

/// MBAFF boundary strength (8.7.2.1) between 4x4 blocks gp (in MB pm) and gq (in MB qm).
fn bs_mbaff(pic: &Pic, pm: usize, qm: usize, gp: usize, gq: usize, mb_edge: bool, vertical: bool) -> i32 {
    let w = pic.w_mbs;
    let pair = |a: usize| (a / w / 2, a % w);
    let (fp, fq) = (pic.mbs[pm].field, pic.mbs[qm].field);
    let mixed = pair(pm) != pair(qm) && fp != fq;
    if is_intra(pic.mbs[pm].kind) || is_intra(pic.mbs[qm].kind) {
        return if mb_edge && ((!fp && !fq) || vertical) { 4 } else { 3 };
    }
    if has_coeffs(pic, pm, gp) || has_coeffs(pic, qm, gq) {
        return 2;
    }
    if mixed {
        return 1;
    }
    // Field macroblocks: a vertical difference of 2 quarter field samples is 4 frame ones.
    let lim = if fp { 2 } else { 4 };
    let (rp, rq) = (pic.refid[gp], pic.refid[gq]);
    let (mp, mq) = (pic.mv[gp], pic.mv[gq]);
    let far = |a: [i16; 2], b: [i16; 2]| (a[0] as i32 - b[0] as i32).abs() >= 4 || (a[1] as i32 - b[1] as i32).abs() >= lim;
    let mut v = rp[0] != rq[0];
    if !v && rp[0] != -1 {
        v = far(mp[0], mq[0]);
    }
    if !v {
        v = rp[1] != rq[1] || far(mp[1], mq[1]);
    }
    if v {
        if rp[0] != rq[1] || rp[1] != rq[0] {
            return 1;
        }
        return (far(mp[0], mq[1]) || far(mp[1], mq[0])) as i32;
    }
    0
}

/// Deblocking of an MBAFF frame (8.7): macroblocks in decoding order (pairs,
/// top then bottom), every edge sample filtered across the macroblocks that
/// hold p0 and q0, in frame or field rows as the macroblocks are coded.
fn deblock_mbaff(pic: &Pic, planes: &DeblockPlanes) {
    let w = pic.w_mbs;
    for k in 0..w * pic.h_mbs / 2 {
        for half in 0..2 {
            deblock_mb_mbaff(pic, planes, 2 * (k / w) * w + k % w + half * w);
        }
    }
}

fn deblock_mb_mbaff(pic: &Pic, planes: &DeblockPlanes, addr: usize) {
    let w = pic.w_mbs;
    let m = pic.mbs[addr];
    if m.disable_deblock == 1 || m.kind == MbKind::None {
        return;
    }
    let (px, srow) = (addr % w, addr / w);
    let (py, bot) = (srow / 2, srow % 2);
    let f = m.field;
    let y_i = py * 32 + if f { bot } else { 16 * bot };
    let x_i = px * 16;
    let dy = 1 + f as usize;
    let left_ok = px > 0 && (m.disable_deblock != 2 || nb(pic, addr, -1, 0, m.slice).is_some());
    let first_row = py == 0 && (f || bot == 0);
    let top_ok = !first_row && (m.disable_deblock != 2 || nb(pic, addr, 0, -1, m.slice).is_some());
    let (ys, cs) = (pic.ys(), pic.cs());
    let params = |qpav: i32| -> (usize, i32, i32) {
        let ia = (qpav + m.alpha_off).clamp(0, 51) as usize;
        let ib = (qpav + m.beta_off).clamp(0, 51) as usize;
        (ia, (ALPHA[ia] as i32) << bd_shift(), (BETA[ib] as i32) << bd_shift())
    };
    let qp_of = |a: usize, plane: usize| if plane == 0 { pic.mbs[a].qp } else { chroma_qp(pic.mbs[a].qp, pic.cqo[plane - 1]) };
    // (MB, row in it) of luma row yy in this pair column; for the current MB, row kk.
    // Vertical edges: luma, then chroma with the luma strengths of the same field rows.
    let mut vbs = [[0i32; 16]; 4];
    for (ei, xe) in [0usize, 4, 8, 12].into_iter().enumerate() {
        if (xe == 0 && !left_ok) || (xe > 0 && m.disable_deblock == 1) || (m.t8x8 && xe % 8 == 4) {
            continue;
        }
        for k in 0..16 {
            let yq = y_i + dy * k;
            let (pm, prow) = if xe == 0 { mbaff_mb_at(pic, px - 1, yq, false) } else { (addr, k) };
            let gp = pic.g4(pm, if xe == 0 { 3 } else { xe / 4 - 1 }, prow / 4);
            let gq = pic.g4(addr, xe / 4, k / 4);
            let bs = bs_mbaff(pic, pm, addr, gp, gq, xe == 0, true);
            vbs[ei][k] = bs;
            if bs > 0 {
                let (ia, a, b) = params((qp_of(pm, 0) + m.qp + 1) >> 1);
                if a > 0 && b > 0 {
                    filter_samples(planes.get(0), yq * ys + x_i + xe, 1, bs, ia, a, b, false);
                }
            }
        }
    }
    // Chroma rows: (yI + SubHeightC - 1) / SubHeightC; chroma row c takes the
    // strength of the luma row of the same field holding (2x, SubHeightC * y).
    // ChromaArrayType 3 only: SubHeightC = 1 — luma-style edges (ea07071).
    // 4:2:0 / 4:2:2 keep the v0.2.1 edge map (Hi422 interlaced was bit-exact there;
    // applying the 4:4:4 map to them wronged FREXT17/19 chroma — F2).
    let cf = pic.cf;
    let (cmw, cmh) = (pic.cmw(), pic.cmh());
    if cf == 3 {
        let yc_i = y_i;
        let v_chroma_edges: &[(usize, usize)] = &[(0, 0), (1, 4), (2, 8), (3, 12)];
        for &(ei, xe) in v_chroma_edges {
            if (xe == 0 && !left_ok) || (xe > 0 && m.disable_deblock == 1) || (m.t8x8 && xe % 8 == 4) {
                continue;
            }
            for c in 0..cmh {
                let bs = vbs[ei].get(c).copied().unwrap_or(0);
                if bs == 0 {
                    continue;
                }
                let yq = yc_i + dy * c;
                let pm = if xe == 0 { mbaff_mb_at(pic, px - 1, yq, false).0 } else { addr };
                for pl in 0..2 {
                    let (ia, a, b) = params((qp_of(pm, pl + 1) + qp_of(addr, pl + 1) + 1) >> 1);
                    if a > 0 && b > 0 {
                        filter_samples(planes.get(1 + pl), yq * cs + px * cmw + xe, 1, bs, ia, a, b, false);
                    }
                }
            }
        }
    } else {
        // Exact v0.2.1 vertical chroma edges (do not gate on t8x8 here: chroma
        // edge xe=4 uses luma strength ei=2 / luma x=8, which 8x8 still filters).
        let yc_i = if cf == 2 { y_i } else { y_i.div_ceil(2) };
        for (ei, xe) in [(0usize, 0usize), (2, 4)] {
            for c in 0..cmh {
                let k = if cf == 2 { c } else if f { 2 * c } else { 4 * (c / 2) + c % 2 };
                // Bounds-safe: never panic mid-export if a damaged map overshoots.
                let bs = vbs[ei].get(k).copied().unwrap_or(0);
                if bs == 0 {
                    continue;
                }
                let yq = yc_i + dy * c;
                let pm = if xe == 0 { mbaff_mb_at(pic, px - 1, yq, true).0 } else { addr };
                for pl in 0..2 {
                    let (ia, a, b) = params((qp_of(pm, pl + 1) + qp_of(addr, pl + 1) + 1) >> 1);
                    if a > 0 && b > 0 {
                        filter_samples(planes.get(1 + pl), yq * cs + px * 8 + xe, 1, bs, ia, a, b, true);
                    }
                }
            }
        }
    }
    // Horizontal edges: the top edge (a frame macroblock under a field pair:
    // twice, once per field), then the inner ones.
    // (edge row, field filtering, luma filtered too: 4:2:2 / 4:4:4 chroma also need
    // the strengths of luma rows 4 and 12 where an 8x8 transform skips them).
    let mut edges: Vec<(usize, bool, bool)> = Vec::new();
    if top_ok {
        if !f && bot == 0 && pic.mbs[(2 * py - 1) * w + px].field {
            edges.extend([(0, true, true), (1, true, true)]);
        } else {
            edges.push((0, f, true));
        }
    }
    if m.disable_deblock != 1 {
        for ye in [4usize, 8, 12] {
            // 8x8 transform skips luma edges at 4 and 12. ChromaArrayType 3 matches
            // luma (same mid edges skipped). 4:2:2 still filters those for chroma
            // (progressive deblock_mb keeps bss for cf==2 horizontal mid edges).
            let luma = !(m.t8x8 && ye % 8 == 4);
            if luma || cf == 2 {
                edges.push((ye, f, luma));
            }
        }
    }
    let yc_i = if cf >= 2 { y_i } else { y_i.div_ceil(2) };
    for (ye, fm, luma) in edges {
        let d = 1 + fm as usize;
        let mb_edge = ye <= 1;
        let yq0 = y_i + d * ye - ye % 2;
        let yp0 = y_i + d * ye - d - ye % 2;
        let (pm, prow) = if mb_edge { mbaff_mb_at(pic, px, yp0, false) } else { (addr, ye - 1) };
        let qrow = if mb_edge { 0 } else { ye };
        let mut hbs = [0i32; 16];
        for (k, hb) in hbs.iter_mut().enumerate() {
            let gp = pic.g4(pm, k / 4, prow / 4);
            let gq = pic.g4(addr, k / 4, qrow / 4);
            let bs = bs_mbaff(pic, pm, addr, gp, gq, mb_edge, false);
            *hb = bs;
            if bs > 0 && luma {
                let (ia, a, b) = params((qp_of(pm, 0) + m.qp + 1) >> 1);
                if a > 0 && b > 0 {
                    filter_samples(planes.get(0), yq0 * ys + x_i + k, (d * ys) as isize, bs, ia, a, b, false);
                }
            }
        }
        // Chroma: the top edge(s), and the inner ones: chroma row 4 (luma row 8)
        // for 4:2:0, rows 4 / 8 / 12 for 4:2:2 / 4:4:4.
        let ce = match ye {
            0 | 1 => Some(ye),
            _ if cf >= 2 => Some(ye),
            8 => Some(4),
            _ => None,
        };
        if let Some(ce) = ce {
            let cq0 = yc_i + d * ce - ce % 2;
            let cp0 = yc_i + d * ce - d - ce % 2;
            let pmc = if mb_edge { mbaff_mb_at(pic, px, cp0, true).0 } else { addr };
            if cf == 3 {
                for c in 0..cmw {
                    let bs = hbs[c];
                    if bs == 0 {
                        continue;
                    }
                    for pl in 0..2 {
                        let (ia, a, b) = params((qp_of(pmc, pl + 1) + qp_of(addr, pl + 1) + 1) >> 1);
                        if a > 0 && b > 0 {
                            filter_samples(planes.get(1 + pl), cq0 * cs + px * cmw + c, (d * cs) as isize, bs, ia, a, b, false);
                        }
                    }
                }
            } else {
                // v0.2.1: eight chroma columns, strengths from every other luma sample.
                for c in 0..8 {
                    let bs = hbs[2 * c];
                    if bs == 0 {
                        continue;
                    }
                    for pl in 0..2 {
                        let (ia, a, b) = params((qp_of(pmc, pl + 1) + qp_of(addr, pl + 1) + 1) >> 1);
                        if a > 0 && b > 0 {
                            filter_samples(planes.get(1 + pl), cq0 * cs + px * 8 + c, (d * cs) as isize, bs, ia, a, b, true);
                        }
                    }
                }
            }
        }
    }
}

fn filter_edge(
    dst: &mut [Px], stride: usize, x0: usize, y0: usize, dir: usize, edge: usize, len: usize, bsa: [i32; 4], qpav: i32, ao: i32, bo: i32,
    chroma: bool,
) {
    let index_a = (qpav + ao).clamp(0, 51) as usize;
    let index_b = (qpav + bo).clamp(0, 51) as usize;
    let alpha = (ALPHA[index_a] as i32) << bd_shift();
    let beta = (BETA[index_b] as i32) << bd_shift();
    if alpha == 0 || beta == 0 {
        return;
    }
    let seg = len / 4;
    for k in 0..len {
        let bs = bsa[k / seg];
        if bs == 0 {
            continue;
        }
        // sample at q0 and step towards q1
        let (q0i, step) = if dir == 0 { ((y0 + k) * stride + x0 + edge, 1isize) } else { ((y0 + edge) * stride + x0 + k, stride as isize) };
        filter_samples(dst, q0i, step, bs, index_a, alpha, beta, chroma);
    }
}

/// Filters one set of samples across an edge (8.7.2.3 / 8.7.2.4): q0 at
/// `q0i`, q1 at `q0i + step`, p0 at `q0i - step`.
#[allow(clippy::too_many_arguments)]
fn filter_samples(dst: &mut [Px], q0i: usize, step: isize, bs: i32, index_a: usize, alpha: i32, beta: i32, chroma: bool) {
    let mx = maxv();
    {
        let tc0 = if bs < 4 { (TC0[index_a][(bs - 1) as usize] as i32) << bd_shift() } else { 0 };
        let at = |d: &[Px], o: isize| d[(q0i as isize + o * step) as usize] as i32;
        let (p0, p1, q0, q1) = (at(dst, -1), at(dst, -2), at(dst, 0), at(dst, 1));
        if !((p0 - q0).abs() < alpha && (p1 - p0).abs() < beta && (q1 - q0).abs() < beta) {
            return;
        }
        let idx = |o: isize| (q0i as isize + o * step) as usize;
        if chroma {
            if bs == 4 {
                dst[idx(-1)] = ((2 * p1 + p0 + q1 + 2) >> 2) as Px;
                dst[idx(0)] = ((2 * q1 + q0 + p1 + 2) >> 2) as Px;
            } else {
                let tc = tc0 + 1;
                let delta = ((((q0 - p0) << 2) + (p1 - q1) + 4) >> 3).clamp(-tc, tc);
                dst[idx(-1)] = (p0 + delta).clamp(0, mx) as Px;
                dst[idx(0)] = (q0 - delta).clamp(0, mx) as Px;
            }
            return;
        }
        let (p2, q2) = (at(dst, -3), at(dst, 2));
        let ap = (p2 - p0).abs();
        let aq = (q2 - q0).abs();
        if bs == 4 {
            let (p3, q3) = (at(dst, -4), at(dst, 3));
            if ap < beta && (p0 - q0).abs() < ((alpha >> 2) + 2) {
                dst[idx(-1)] = ((p2 + 2 * p1 + 2 * p0 + 2 * q0 + q1 + 4) >> 3) as Px;
                dst[idx(-2)] = ((p2 + p1 + p0 + q0 + 2) >> 2) as Px;
                dst[idx(-3)] = ((2 * p3 + 3 * p2 + p1 + p0 + q0 + 4) >> 3) as Px;
            } else {
                dst[idx(-1)] = ((2 * p1 + p0 + q1 + 2) >> 2) as Px;
            }
            if aq < beta && (p0 - q0).abs() < ((alpha >> 2) + 2) {
                dst[idx(0)] = ((p1 + 2 * p0 + 2 * q0 + 2 * q1 + q2 + 4) >> 3) as Px;
                dst[idx(1)] = ((p0 + q0 + q1 + q2 + 2) >> 2) as Px;
                dst[idx(2)] = ((2 * q3 + 3 * q2 + q1 + q0 + p0 + 4) >> 3) as Px;
            } else {
                dst[idx(0)] = ((2 * q1 + q0 + p1 + 2) >> 2) as Px;
            }
        } else {
            let tc = tc0 + (ap < beta) as i32 + (aq < beta) as i32;
            let delta = ((((q0 - p0) << 2) + (p1 - q1) + 4) >> 3).clamp(-tc, tc);
            dst[idx(-1)] = (p0 + delta).clamp(0, mx) as Px;
            dst[idx(0)] = (q0 - delta).clamp(0, mx) as Px;
            if ap < beta {
                dst[idx(-2)] = (p1 + ((p2 + ((p0 + q0 + 1) >> 1) - (p1 << 1)) >> 1).clamp(-tc0, tc0)) as Px;
            }
            if aq < beta {
                dst[idx(1)] = (q1 + ((q2 + ((p0 + q0 + 1) >> 1) - (q1 << 1)) >> 1).clamp(-tc0, tc0)) as Px;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// TIEPHOID_OPEN_GOP=<files, ';' between them>: decoded from each key frame, the
    /// pictures shown from it on are those of the whole file (pictures shown
    /// before it need the group before, and can't be).
    #[test]
    fn starting_at_an_open_gop_gives_the_same_pictures() {
        let Ok(files) = std::env::var("TIEPHOID_OPEN_GOP") else { return };
        for file in files.split(';') {
            let mut d = crate::media::open(std::path::Path::new(file)).unwrap();
            let v = d.info().video().unwrap();
            let (extra, stream) = (v.extradata.clone(), v.index);
            let mut packets = Vec::new();
            while let Some(p) = d.next_packet().unwrap() {
                if p.stream == stream {
                    packets.push(p);
                }
            }
            let run = |from: usize, to: usize| -> Vec<Option<Vec<u8>>> {
                let mut dec = super::H264Decoder::new(&extra).unwrap();
                packets[from..to].iter().map(|p| dec.decode(&p.data).ok().flatten().map(|(f, _)| f.to_yuv8())).collect()
            };
            let n = packets.len();
            let whole = run(0, n);
            let mut wrong = Vec::new();
            for k in (1..n).filter(|&k| packets[k].key) {
                let to = n.min(k + 70);
                for (i, got) in (k..to).zip(run(k, to)) {
                    if packets[i].pts >= packets[k].pts && got != whole[i] {
                        wrong.push((packets[k].pts, packets[i].pts));
                    }
                }
            }
            eprintln!("{file}: {n} pictures, wrong (key frame, picture): {} {:.2?}", wrong.len(), &wrong[..wrong.len().min(6)]);
            assert!(wrong.is_empty() || std::env::var_os("TIEPHOID_OPEN_GOP_LIST").is_some());
        }
    }

    /// A Baseline sequence header: (width_mbs, height_mbs, log2_max_frame_num - 4, refs).
    fn sps_bytes(wm: u32, hm: u32, fnum: u32, refs: u32) -> Vec<u8> {
        let mut bits: Vec<bool> = Vec::new();
        let u = |b: &mut Vec<bool>, n: u32, v: u32| (0..n).rev().for_each(|k| b.push(v >> k & 1 == 1));
        let ue = |b: &mut Vec<bool>, v: u32| {
            let x = v as u64 + 1;
            let n = 64 - x.leading_zeros();
            (0..n - 1).for_each(|_| b.push(false));
            (0..n).rev().for_each(|k| b.push(x >> k & 1 == 1));
        };
        u(&mut bits, 8, 66);
        u(&mut bits, 16, 0x001e);
        ue(&mut bits, 0); // id
        ue(&mut bits, fnum);
        ue(&mut bits, 2); // poc type 2
        ue(&mut bits, refs);
        bits.push(false); // gaps
        ue(&mut bits, wm - 1);
        ue(&mut bits, hm - 1);
        bits.push(true); // frame_mbs_only
        bits.push(true); // direct_8x8
        bits.push(false); // crop
        bits.push(false); // vui
        bits.push(true); // trailing
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        bits.chunks(8).map(|c| c.iter().fold(0u8, |a, &b| a << 1 | b as u8)).collect()
    }

    /// Prediction from beyond the picture's left or top edge is refused.
    #[test]
    fn prediction_from_outside_is_refused() {
        assert!(inside(0, 0, false, false, false).is_ok());
        assert!(inside(0, 16, false, true, false).is_ok() && inside(16, 0, true, false, false).is_ok() && inside(16, 16, false, false, true).is_ok());
        assert!(inside(0, 16, true, false, false).is_err() && inside(16, 0, false, true, false).is_err());
        assert!(inside(0, 16, false, false, true).is_err() && inside(16, 0, false, false, true).is_err());
    }

    /// Sizes and counts in a damaged sequence header are refused before they
    /// can size anything (a huge picture, a shift past 31 bits).
    #[test]
    fn out_of_range_sequence_headers_are_refused() {
        assert!(super::parse_sps(&sps_bytes(120, 68, 0, 1)).is_ok(), "1080p");
        assert!(super::parse_sps(&sps_bytes(1024, 540, 0, 1)).is_ok(), "16384 x 8640");
        assert!(super::parse_sps(&sps_bytes(100_000, 100_000, 0, 1)).is_err(), "1.6 million pixels a side");
        assert!(super::parse_sps(&sps_bytes(1025, 68, 0, 1)).is_err(), "over 16384 wide");
        assert!(super::parse_sps(&sps_bytes(120, 68, 40, 1)).is_err(), "frame_num of 44 bits");
        assert!(super::parse_sps(&sps_bytes(120, 68, 0, 1000)).is_err(), "1000 references");
    }

    use super::*;

    #[test]
    fn emulation_prevention_removed() {
        assert_eq!(rbsp(&[0, 0, 3, 1, 0, 0, 3, 0]), vec![0, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn z_order_matches_luma4x4_blk_idx() {
        for i in 0..16 {
            let (x, y) = blk4_pos(i);
            assert_eq!(zindex(x, y), i);
        }
    }

    #[test]
    fn inverse_4x4_dc_only() {
        // A lone DC coefficient of 64 spreads evenly: (64 + 32) >> 6 = 1 per sample.
        let mut b = [0i32; 16];
        b[0] = 64;
        idct4(&mut b);
        assert!(b.iter().all(|v| *v == 1));
    }

    #[test]
    fn intra_bypass_accum_vertical_and_horizontal() {
        // Vertical (horPredFlag = 0): each column is a prefix sum down the rows.
        let mut v = [1i32, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
        intra_bypass_accum(&mut v, 4, 4, false);
        assert_eq!(&v[..], &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4, 0, 0, 0]);
        // Horizontal (horPredFlag = 1): each row is a prefix sum along the columns.
        let mut h = [1i32, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        intra_bypass_accum(&mut h, 4, 4, true);
        assert_eq!(&h[..], &[1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
