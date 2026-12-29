// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC / H.265 decoder, written from ITU-T H.265 (in progress: see
//! the internal HEVC notes). Not used by the app yet; HEVC currently plays
//! through the graphics card (Windows) and this will be the fallback.
//!
//! Done so far: NAL units and the hvcC record, VPS / SPS / PPS, slice segment
//! headers with short-term reference picture sets and picture order counts,
//! the CABAC engine with every context's initial value (tables 9-5 to 9-37),
//! scan orders (6.5.3 - 6.5.5) and the inverse transforms (8.6.4: DCT 4..32,
//! DST 4x4) with dequantisation (8.6.2 - 8.6.3).


use super::bits::BitReader;
use std::collections::HashMap;

pub type HResult<T> = Result<T, String>;

// ---------------------------------------------------------------------------
// Bitstream helpers

fn ue(r: &mut BitReader) -> u32 {
    r.ue()
}

fn se(r: &mut BitReader) -> i32 {
    let k = r.ue() as i64;
    if k & 1 == 1 {
        ((k + 1) / 2) as i32
    } else {
        -((k / 2) as i32)
    }
}

/// NAL payload without emulation prevention bytes, and where each removed byte
/// was (in `nal`): entry points (wavefront rows, tiles) count those bytes.
pub fn rbsp_ep(nal: &[u8]) -> (Vec<u8>, Vec<usize>) {
    let mut out = Vec::with_capacity(nal.len());
    let mut ep = Vec::new();
    let mut zeros = 0;
    for (i, &b) in nal.iter().enumerate() {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            ep.push(i);
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    (out, ep)
}

/// NAL payload without emulation prevention bytes (0x000003 -> 0x0000).
pub fn rbsp(nal: &[u8]) -> Vec<u8> {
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

/// Bits needed for values 0..n-1 (Ceil(Log2(n))).
fn ceil_log2(n: u32) -> u32 {
    if n <= 1 {
        0
    } else {
        32 - (n - 1).leading_zeros()
    }
}

/// NAL unit types (table 7-1) used here.
pub mod nut {
    pub const RASL_R: u8 = 9;
    pub const BLA_W_LP: u8 = 16;
    pub const IDR_W_RADL: u8 = 19;
    pub const IDR_N_LP: u8 = 20;
    pub const RSV_IRAP_23: u8 = 23;
    pub const VPS: u8 = 32;
    pub const SPS: u8 = 33;
    pub const PPS: u8 = 34;
    pub const EOS: u8 = 36;
}

/// (nal_unit_type, nuh_layer_id, TemporalId) from the 2-byte NAL header.
pub fn nal_header(nal: &[u8]) -> Option<(u8, u8, u8)> {
    if nal.len() < 2 || nal[0] & 0x80 != 0 {
        return None;
    }
    let t = (nal[0] >> 1) & 0x3F;
    let layer = ((nal[0] & 1) << 5) | (nal[1] >> 3);
    let tid = (nal[1] & 7).checked_sub(1)?;
    Some((t, layer, tid))
}

/// The hvcC record (ISO/IEC 14496-15 8.3.3): (NAL length size, parameter-set NALs).
pub fn parse_hvcc(d: &[u8]) -> HResult<(usize, Vec<Vec<u8>>)> {
    if d.len() < 23 {
        return Err("hvcC too short".into());
    }
    let nal_len = (d[21] & 3) as usize + 1;
    let arrays = d[22] as usize;
    let mut p = 23;
    let mut nals = Vec::new();
    for _ in 0..arrays {
        if p + 3 > d.len() {
            return Err("hvcC truncated".into());
        }
        let n = u16::from_be_bytes([d[p + 1], d[p + 2]]) as usize;
        p += 3;
        for _ in 0..n {
            if p + 2 > d.len() {
                return Err("hvcC truncated".into());
            }
            let l = u16::from_be_bytes([d[p], d[p + 1]]) as usize;
            p += 2;
            let nal = d.get(p..p + l).ok_or("hvcC truncated")?;
            nals.push(nal.to_vec());
            p += l;
        }
    }
    Ok((nal_len, nals))
}

/// Length-prefixed NAL units of one sample.
pub fn split_nals(data: &[u8], nal_len: usize) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut p = 0;
    while p + nal_len <= data.len() {
        let mut l = 0usize;
        for i in 0..nal_len {
            l = (l << 8) | data[p + i] as usize;
        }
        p += nal_len;
        if l == 0 || p + l > data.len() {
            break;
        }
        out.push(&data[p..p + l]);
        p += l;
    }
    out
}

// ---------------------------------------------------------------------------
// Parameter sets

/// profile_tier_level (7.3.3): only skipped over.
fn skip_ptl(r: &mut BitReader, max_sub_layers_minus1: u32) {
    r.skip(2 + 1 + 5 + 32 + 4 + 43 + 1 + 8); // general profile ... general_level_idc
    let mut prof = [false; 8];
    let mut lvl = [false; 8];
    for i in 0..max_sub_layers_minus1 as usize {
        prof[i] = r.flag();
        lvl[i] = r.flag();
    }
    if max_sub_layers_minus1 > 0 {
        for _ in max_sub_layers_minus1..8 {
            r.skip(2);
        }
    }
    for i in 0..max_sub_layers_minus1 as usize {
        if prof[i] {
            r.skip(88);
        }
        if lvl[i] {
            r.skip(8);
        }
    }
}

/// A short-term reference picture set (7.3.7 / 7.4.8): POC deltas and use flags.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StRps {
    /// Negative deltas, closest first.
    pub s0: Vec<(i32, bool)>,
    /// Positive deltas, closest first.
    pub s1: Vec<(i32, bool)>,
}

impl StRps {
    fn num_delta(&self) -> usize {
        self.s0.len() + self.s1.len()
    }
}

/// st_ref_pic_set(idx); `sets` holds the SPS's sets before `idx`.
fn parse_st_rps(r: &mut BitReader, idx: usize, sets: &[StRps], in_slice: bool) -> HResult<StRps> {
    let inter = idx != 0 && r.flag();
    if inter {
        let delta_idx = if in_slice { ue(r) as usize + 1 } else { 1 };
        let ref_idx = idx.checked_sub(delta_idx).ok_or("bad delta_idx_minus1")?;
        let rf = sets.get(ref_idx).ok_or("bad RPS reference")?;
        let sign = r.flag();
        let abs = ue(r) as i32 + 1;
        let delta_rps = if sign { -abs } else { abs };
        let n = rf.num_delta();
        let mut used = vec![false; n + 1];
        let mut use_delta = vec![true; n + 1];
        for j in 0..=n {
            used[j] = r.flag();
            if !used[j] {
                use_delta[j] = r.flag();
            }
        }
        // (7-61) / (7-62): entries j < NumNegativePics are S0, then S1, then the reference itself.
        let nn = rf.s0.len();
        let mut s0 = Vec::new();
        for j in (0..rf.s1.len()).rev() {
            let d = rf.s1[j].0 + delta_rps;
            if d < 0 && use_delta[nn + j] {
                s0.push((d, used[nn + j]));
            }
        }
        if delta_rps < 0 && use_delta[n] {
            s0.push((delta_rps, used[n]));
        }
        for j in 0..nn {
            let d = rf.s0[j].0 + delta_rps;
            if d < 0 && use_delta[j] {
                s0.push((d, used[j]));
            }
        }
        let mut s1 = Vec::new();
        for j in (0..nn).rev() {
            let d = rf.s0[j].0 + delta_rps;
            if d > 0 && use_delta[j] {
                s1.push((d, used[j]));
            }
        }
        if delta_rps > 0 && use_delta[n] {
            s1.push((delta_rps, used[n]));
        }
        for j in 0..rf.s1.len() {
            let d = rf.s1[j].0 + delta_rps;
            if d > 0 && use_delta[nn + j] {
                s1.push((d, used[nn + j]));
            }
        }
        Ok(StRps { s0, s1 })
    } else {
        let nneg = ue(r) as usize;
        let npos = ue(r) as usize;
        if nneg > 16 || npos > 16 {
            return Err("too many reference pictures".into());
        }
        let mut s0 = Vec::with_capacity(nneg);
        let mut poc = 0;
        for _ in 0..nneg {
            poc -= ue(r) as i32 + 1;
            s0.push((poc, r.flag()));
        }
        let mut s1 = Vec::with_capacity(npos);
        poc = 0;
        for _ in 0..npos {
            poc += ue(r) as i32 + 1;
            s1.push((poc, r.flag()));
        }
        Ok(StRps { s0, s1 })
    }
}

/// Scaling lists (7.3.4): [sizeId 0..3][matrixId 0..5] -> coefficients in
/// raster order (4x4 or 8x8; 16/32 use the 8x8 upsampled) plus DC for 16/32.
#[derive(Clone, Debug)]
pub struct ScalingList {
    pub lists: [[[u8; 64]; 6]; 4],
    pub dc: [[u8; 6]; 4],
}

/// Table 7-6: default 8x8 intra / inter lists (diagonal scan order).
const DEFAULT_8X8_INTRA: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20, 21, 20, 19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31,
    29, 36, 41, 44, 41, 36, 47, 54, 54, 47, 65, 70, 65, 88, 88, 115,
];
const DEFAULT_8X8_INTER: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20, 20, 20, 20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28,
    28, 33, 33, 33, 33, 33, 41, 41, 41, 41, 54, 54, 54, 71, 71, 91,
];

impl Default for ScalingList {
    /// The default lists (flat 16 for 4x4, table 7-6 for the rest).
    fn default() -> Self {
        let mut s = ScalingList { lists: [[[16; 64]; 6]; 4], dc: [[16; 6]; 4] };
        let diag = diag_scan(8);
        for size in 1..4 {
            for m in 0..6 {
                let src = if m < 3 { &DEFAULT_8X8_INTRA } else { &DEFAULT_8X8_INTER };
                for (i, &(x, y)) in diag.iter().enumerate() {
                    s.lists[size][m][y * 8 + x] = src[i];
                }
            }
        }
        s
    }
}

fn parse_scaling_list(r: &mut BitReader) -> HResult<ScalingList> {
    let mut s = ScalingList::default();
    for size in 0..4 {
        let step = if size == 3 { 3 } else { 1 };
        let n = if size == 0 { 16 } else { 64 };
        let w = if size == 0 { 4 } else { 8 };
        let scan = diag_scan(w);
        let mut m = 0usize;
        while m < 6 {
            if !r.flag() {
                // Predicted from a reference list (delta 0 = the default).
                let delta = ue(r) as usize * step;
                if delta > 0 {
                    let rm = m.checked_sub(delta).ok_or("bad scaling_list_pred_matrix_id_delta")?;
                    s.lists[size][m] = s.lists[size][rm];
                    s.dc[size][m] = s.dc[size][rm];
                } else {
                    let d = ScalingList::default();
                    s.lists[size][m] = d.lists[size][m];
                    s.dc[size][m] = 16;
                }
            } else {
                let mut next = 8i32;
                if size > 1 {
                    next = se(r) + 8;
                    s.dc[size][m] = next as u8;
                }
                for &(x, y) in scan.iter().take(n) {
                    next = (next + se(r) + 256) % 256;
                    s.lists[size][m][y * w + x] = next as u8;
                }
            }
            m += step;
        }
    }
    // 32x32 chroma lists (only luma ones are coded in version 1) copy 16x16 ones.
    for m in [1, 2, 4, 5] {
        s.lists[3][m] = s.lists[2][m];
        s.dc[3][m] = s.dc[2][m];
    }
    Ok(s)
}

#[derive(Clone, Debug)]
pub struct Sps {
    pub id: u32,
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub width: u32,
    pub height: u32,
    /// Conformance window (crop) in luma samples: left, right, top, bottom.
    pub crop: [u32; 4],
    pub bit_depth: u32,
    pub bit_depth_c: u32,
    pub log2_max_poc_lsb: u32,
    pub max_num_reorder: u32,
    /// sps_max_dec_pic_buffering_minus1 + 1 and sps_max_latency_increase_plus1
    /// (highest sub-layer): the output process's limits (C.5.2.2).
    pub max_dec_pic_buffering: u32,
    pub max_latency_increase_plus1: u32,
    pub log2_min_cb: u32,
    pub log2_ctb: u32,
    pub log2_min_tb: u32,
    pub log2_max_tb: u32,
    pub max_th_depth_inter: u32,
    pub max_th_depth_intra: u32,
    pub scaling_list: Option<ScalingList>,
    pub amp: bool,
    pub sao: bool,
    pub pcm: Option<Pcm>,
    pub st_rps: Vec<StRps>,
    pub long_term: Option<Vec<(u32, bool)>>,
    pub temporal_mvp: bool,
    pub strong_intra_smoothing: bool,
    /// sps_range_extension (7.3.2.2.2).
    pub rext: RangeExt,
}

/// The range extension tools of an SPS (7.3.2.2.2; all off without the extension).
#[derive(Clone, Copy, Debug, Default)]
pub struct RangeExt {
    pub ts_rotation: bool,
    pub ts_context: bool,
    pub implicit_rdpcm: bool,
    pub explicit_rdpcm: bool,
    pub extended_precision: bool,
    pub intra_smoothing_off: bool,
    pub high_precision_offsets: bool,
    pub persistent_rice: bool,
    pub bypass_alignment: bool,
}

impl Sps {
    /// log2TransformRange (8-300 / 8-304) of component `c`: 15, or more with extended precision.
    pub fn log2_range(&self, c: usize) -> u32 {
        let bd = if c == 0 { self.bit_depth } else { self.bit_depth_c };
        if self.rext.extended_precision { 15.max(bd + 6) } else { 15 }
    }
}

#[derive(Clone, Debug)]
pub struct Pcm {
    pub bit_depth: u32,
    pub bit_depth_c: u32,
    pub log2_min: u32,
    pub log2_max: u32,
    pub loop_filter_disabled: bool,
}

impl Sps {
    pub fn ctb_size(&self) -> u32 {
        1 << self.log2_ctb
    }
    pub fn pic_w_ctb(&self) -> u32 {
        self.width.div_ceil(self.ctb_size())
    }
    pub fn pic_h_ctb(&self) -> u32 {
        self.height.div_ceil(self.ctb_size())
    }
    /// ChromaArrayType.
    pub fn chroma_array_type(&self) -> u32 {
        if self.separate_colour_plane {
            0
        } else {
            self.chroma_format_idc
        }
    }
}

pub fn parse_sps(d: &[u8]) -> HResult<Sps> {
    let mut r = BitReader::new(d);
    r.skip(4); // sps_video_parameter_set_id
    let max_sub = r.f(3);
    r.skip(1);
    skip_ptl(&mut r, max_sub);
    let id = ue(&mut r);
    if id > 15 {
        return Err("bad sps id".into());
    }
    let chroma_format_idc = ue(&mut r);
    if chroma_format_idc > 3 {
        return Err("bad chroma_format_idc".into());
    }
    let separate_colour_plane = chroma_format_idc == 3 && r.flag();
    let width = ue(&mut r);
    let height = ue(&mut r);
    if width == 0 || height == 0 || width > 16384 || height > 16384 {
        return Err("bad picture size".into());
    }
    let mut crop = [0; 4];
    if r.flag() {
        let (sw, sh) = match chroma_format_idc {
            1 => (2, 2),
            2 => (2, 1),
            _ => (1, 1),
        };
        crop = [ue(&mut r) * sw, ue(&mut r) * sw, ue(&mut r) * sh, ue(&mut r) * sh];
    }
    let bit_depth = ue(&mut r) + 8;
    let bit_depth_c = ue(&mut r) + 8;
    if bit_depth > 16 || bit_depth_c > 16 {
        return Err("bad bit depth".into());
    }
    let log2_max_poc_lsb = ue(&mut r) + 4;
    if log2_max_poc_lsb > 16 {
        return Err("bad log2_max_pic_order_cnt_lsb".into());
    }
    let all = r.flag();
    let (mut max_num_reorder, mut max_dec_pic_buffering, mut max_latency_increase_plus1) = (0, 1, 0);
    for _ in (if all { 0 } else { max_sub })..=max_sub {
        max_dec_pic_buffering = ue(&mut r) + 1;
        max_num_reorder = ue(&mut r);
        max_latency_increase_plus1 = ue(&mut r);
    }
    let log2_min_cb = ue(&mut r) + 3;
    let log2_ctb = log2_min_cb + ue(&mut r);
    let log2_min_tb = ue(&mut r) + 2;
    let log2_max_tb = log2_min_tb + ue(&mut r);
    if !(4..=6).contains(&log2_ctb) || log2_min_cb > log2_ctb || log2_max_tb > 5 || log2_min_tb >= log2_min_cb {
        return Err("unsupported block sizes".into());
    }
    let max_th_depth_inter = ue(&mut r);
    let max_th_depth_intra = ue(&mut r);
    let scaling_list = if r.flag() { Some(if r.flag() { parse_scaling_list(&mut r)? } else { ScalingList::default() }) } else { None };
    let amp = r.flag();
    let sao = r.flag();
    let pcm = if r.flag() {
        let bd = r.f(4) + 1;
        let bdc = r.f(4) + 1;
        let lmin = ue(&mut r) + 3;
        let lmax = lmin + ue(&mut r);
        Some(Pcm { bit_depth: bd, bit_depth_c: bdc, log2_min: lmin, log2_max: lmax, loop_filter_disabled: r.flag() })
    } else {
        None
    };
    let n = ue(&mut r) as usize;
    if n > 64 {
        return Err("too many short-term RPS".into());
    }
    let mut st_rps = Vec::with_capacity(n);
    for i in 0..n {
        let s = parse_st_rps(&mut r, i, &st_rps, false)?;
        st_rps.push(s);
    }
    let long_term = if r.flag() {
        let n = ue(&mut r);
        if n > 32 {
            return Err("too many long-term pictures".into());
        }
        Some((0..n).map(|_| (r.f(log2_max_poc_lsb), r.flag())).collect())
    } else {
        None
    };
    let temporal_mvp = r.flag();
    let strong_intra_smoothing = r.flag();
    if r.overrun() {
        return Err("SPS cut short".into());
    }
    // VUI (nothing in it changes decoding), then the extensions: the range
    // extension's tools are noted. (A VUI we can't read leaves them unknown.)
    let mut rext = RangeExt::default();
    let vui = r.flag();
    let vui_ok = !vui || skip_vui(&mut r, max_sub);
    let ext = vui_ok && !r.overrun() && r.flag();
    if ext {
        let range = r.flag();
        r.skip(3 + 4); // multilayer, 3D, SCC extension flags, sps_extension_4bits
        if range {
            let mut f = [false; 9];
            for v in f.iter_mut() {
                *v = r.flag();
            }
            if r.overrun() {
                return Err("SPS range extension cut short".into());
            }
            rext = RangeExt {
                ts_rotation: f[0],
                ts_context: f[1],
                implicit_rdpcm: f[2],
                explicit_rdpcm: f[3],
                extended_precision: f[4],
                intra_smoothing_off: f[5],
                high_precision_offsets: f[6],
                persistent_rice: f[7],
                bypass_alignment: f[8],
            };
        }
    }
    Ok(Sps {
        id,
        chroma_format_idc,
        separate_colour_plane,
        width,
        height,
        crop,
        bit_depth,
        bit_depth_c,
        log2_max_poc_lsb,
        max_num_reorder,
        max_dec_pic_buffering,
        max_latency_increase_plus1,
        log2_min_cb,
        log2_ctb,
        log2_min_tb,
        log2_max_tb,
        max_th_depth_inter,
        max_th_depth_intra,
        scaling_list,
        amp,
        sao,
        pcm,
        st_rps,
        long_term,
        temporal_mvp,
        strong_intra_smoothing,
        rext,
    })
}

/// Skips vui_parameters() (E.2.1); false if it runs past the data.
fn skip_vui(r: &mut BitReader, max_sub: u32) -> bool {
    if r.flag() && r.f(8) == 255 {
        r.skip(32); // sar_width, sar_height
    }
    if r.flag() {
        r.skip(1); // overscan_appropriate_flag
    }
    if r.flag() {
        r.skip(4); // video_format, video_full_range_flag
        if r.flag() {
            r.skip(24); // colour description
        }
    }
    if r.flag() {
        ue(r);
        ue(r); // chroma sample locations
    }
    r.skip(3); // neutral_chroma_indication, field_seq, frame_field_info_present
    if r.flag() {
        for _ in 0..4 {
            ue(r); // default display window
        }
    }
    if r.flag() {
        r.skip(64); // num_units_in_tick, time_scale
        if r.flag() {
            ue(r); // num_ticks_poc_diff_one_minus1
        }
        if r.flag() {
            skip_hrd(r, true, max_sub);
        }
    }
    if r.flag() {
        r.skip(3);
        for _ in 0..5 {
            ue(r);
        }
    }
    !r.overrun()
}

/// Skips hrd_parameters() (E.2.2).
fn skip_hrd(r: &mut BitReader, common: bool, max_sub: u32) {
    let (mut nal, mut vcl, mut sub_pic) = (false, false, false);
    if common {
        nal = r.flag();
        vcl = r.flag();
        if nal || vcl {
            sub_pic = r.flag();
            if sub_pic {
                r.skip(8 + 5 + 1 + 5);
            }
            r.skip(8); // bit_rate_scale, cpb_size_scale
            if sub_pic {
                r.skip(4);
            }
            r.skip(15);
        }
    }
    for _ in 0..=max_sub {
        let general = r.flag();
        let within = general || r.flag();
        let mut low_delay = false;
        if within {
            ue(r);
        } else {
            low_delay = r.flag();
        }
        let cpb = if !low_delay { ue(r) } else { 0 };
        for present in [nal, vcl] {
            if present {
                for _ in 0..=cpb.min(31) {
                    ue(r);
                    ue(r);
                    if sub_pic {
                        ue(r);
                        ue(r);
                    }
                    r.skip(1);
                }
            }
        }
        if r.overrun() {
            return;
        }
    }
}

#[derive(Clone, Debug)]
pub struct Pps {
    pub id: u32,
    pub sps_id: u32,
    pub dependent_slice_segments: bool,
    pub output_flag_present: bool,
    pub num_extra_slice_header_bits: u32,
    pub sign_data_hiding: bool,
    pub cabac_init_present: bool,
    pub num_ref_idx_default: [u32; 2],
    pub init_qp: i32,
    pub constrained_intra_pred: bool,
    pub transform_skip: bool,
    /// Some(diff_cu_qp_delta_depth) when cu_qp_delta is on.
    pub cu_qp_delta_depth: Option<u32>,
    pub cb_qp_offset: i32,
    pub cr_qp_offset: i32,
    pub slice_chroma_qp_offsets_present: bool,
    pub weighted_pred: bool,
    pub weighted_bipred: bool,
    pub transquant_bypass: bool,
    pub tiles: bool,
    pub entropy_coding_sync: bool,
    /// Tile column widths / row heights in CTBs (one entry each without tiles).
    pub col_widths: Vec<u32>,
    pub row_heights: Vec<u32>,
    pub loop_filter_across_tiles: bool,
    pub loop_filter_across_slices: bool,
    pub deblocking_override_enabled: bool,
    pub deblocking_disabled: bool,
    pub beta_offset: i32,
    pub tc_offset: i32,
    pub scaling_list: Option<ScalingList>,
    pub lists_modification_present: bool,
    pub log2_parallel_merge_level: u32,
    pub slice_header_extension_present: bool,
    /// log2_sao_offset_scale_luma / _chroma (pps_range_extension).
    pub log2_sao_scale: [u32; 2],
    /// Log2MaxTransformSkipSize (2 without the range extension).
    pub log2_max_ts: u32,
    pub cross_component_prediction: bool,
    /// Chroma QP offset lists: Log2MinCuChromaQpOffsetSize and the (cb, cr) entries.
    pub chroma_qp_offset_list: Option<(u32, Vec<(i32, i32)>)>,
}

/// `spss` gives the picture size for uniformly spaced tiles.
pub fn parse_pps(d: &[u8], spss: &HashMap<u32, Sps>) -> HResult<Pps> {
    let mut r = BitReader::new(d);
    let id = ue(&mut r);
    let sps_id = ue(&mut r);
    if id > 63 || sps_id > 15 {
        return Err("bad pps id".into());
    }
    let sps = spss.get(&sps_id).ok_or("PPS refers to a missing SPS")?;
    let dependent_slice_segments = r.flag();
    let output_flag_present = r.flag();
    let num_extra_slice_header_bits = r.f(3);
    let sign_data_hiding = r.flag();
    let cabac_init_present = r.flag();
    let num_ref_idx_default = [ue(&mut r) + 1, ue(&mut r) + 1];
    let init_qp = 26 + se(&mut r);
    let constrained_intra_pred = r.flag();
    let transform_skip = r.flag();
    let cu_qp_delta_depth = if r.flag() { Some(ue(&mut r)) } else { None };
    let cb_qp_offset = se(&mut r);
    let cr_qp_offset = se(&mut r);
    let slice_chroma_qp_offsets_present = r.flag();
    let weighted_pred = r.flag();
    let weighted_bipred = r.flag();
    let transquant_bypass = r.flag();
    let tiles = r.flag();
    let entropy_coding_sync = r.flag();
    let (wc, hc) = (sps.pic_w_ctb(), sps.pic_h_ctb());
    let mut col_widths = vec![wc];
    let mut row_heights = vec![hc];
    let mut loop_filter_across_tiles = true;
    if tiles {
        let cols = ue(&mut r) + 1;
        let rows = ue(&mut r) + 1;
        if cols > wc || rows > hc {
            return Err("more tiles than CTBs".into());
        }
        if r.flag() {
            // Uniform spacing (6-3, 6-4).
            col_widths = (0..cols).map(|i| ((i + 1) * wc) / cols - (i * wc) / cols).collect();
            row_heights = (0..rows).map(|j| ((j + 1) * hc) / rows - (j * hc) / rows).collect();
        } else {
            col_widths = (0..cols - 1).map(|_| ue(&mut r) + 1).collect();
            let used: u32 = col_widths.iter().sum();
            col_widths.push(wc.checked_sub(used).filter(|v| *v > 0).ok_or("bad tile columns")?);
            row_heights = (0..rows - 1).map(|_| ue(&mut r) + 1).collect();
            let used: u32 = row_heights.iter().sum();
            row_heights.push(hc.checked_sub(used).filter(|v| *v > 0).ok_or("bad tile rows")?);
        }
        loop_filter_across_tiles = r.flag();
    }
    let loop_filter_across_slices = r.flag();
    let (mut deblocking_override_enabled, mut deblocking_disabled, mut beta_offset, mut tc_offset) = (false, false, 0, 0);
    if r.flag() {
        deblocking_override_enabled = r.flag();
        deblocking_disabled = r.flag();
        if !deblocking_disabled {
            beta_offset = se(&mut r) * 2;
            tc_offset = se(&mut r) * 2;
        }
    }
    let scaling_list = if r.flag() { Some(parse_scaling_list(&mut r)?) } else { None };
    let lists_modification_present = r.flag();
    let log2_parallel_merge_level = ue(&mut r) + 2;
    let slice_header_extension_present = r.flag();
    if r.overrun() {
        return Err("PPS cut short".into());
    }
    // pps_range_extension (7.3.2.3.2).
    let (mut log2_sao_scale, mut log2_max_ts, mut cross_component_prediction, mut chroma_qp_offset_list) = ([0, 0], 2, false, None);
    if r.flag() {
        let range = r.flag();
        r.skip(3 + 4);
        if range {
            if transform_skip {
                log2_max_ts = ue(&mut r) + 2;
            }
            cross_component_prediction = r.flag();
            if r.flag() {
                let depth = ue(&mut r);
                let n = ue(&mut r) + 1;
                if n > 6 || depth > sps.log2_ctb {
                    return Err("bad chroma QP offset list".into());
                }
                let list = (0..n).map(|_| (se(&mut r), se(&mut r))).collect();
                chroma_qp_offset_list = Some((sps.log2_ctb - depth, list));
            }
            log2_sao_scale = [ue(&mut r), ue(&mut r)];
            if r.overrun() || log2_sao_scale.iter().any(|&v| v > 10) || log2_max_ts > 5 {
                return Err("bad PPS range extension".into());
            }
        }
    }
    Ok(Pps {
        id,
        sps_id,
        dependent_slice_segments,
        output_flag_present,
        num_extra_slice_header_bits,
        sign_data_hiding,
        cabac_init_present,
        num_ref_idx_default,
        init_qp,
        constrained_intra_pred,
        transform_skip,
        cu_qp_delta_depth,
        cb_qp_offset,
        cr_qp_offset,
        slice_chroma_qp_offsets_present,
        weighted_pred,
        weighted_bipred,
        transquant_bypass,
        tiles,
        entropy_coding_sync,
        col_widths,
        row_heights,
        loop_filter_across_tiles,
        loop_filter_across_slices,
        deblocking_override_enabled,
        deblocking_disabled,
        beta_offset,
        tc_offset,
        scaling_list,
        lists_modification_present,
        log2_parallel_merge_level,
        slice_header_extension_present,
        log2_sao_scale,
        log2_max_ts,
        cross_component_prediction,
        chroma_qp_offset_list,
    })
}

// ---------------------------------------------------------------------------
// Slice segment header (7.3.6)

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceType {
    B = 0,
    P = 1,
    I = 2,
}

#[derive(Clone, Debug)]
pub struct PredWeight {
    pub luma_log2_denom: u32,
    pub chroma_log2_denom: u32,
    /// [list][ref] -> (luma weight, luma offset, [cb, cr] (weight, offset)).
    pub w: [Vec<(i32, i32, [(i32, i32); 2])>; 2],
}

#[derive(Clone, Debug)]
pub struct SliceHeader {
    pub nal_type: u8,
    pub first_in_pic: bool,
    pub pps_id: u32,
    pub dependent: bool,
    pub address: u32,
    pub slice_type: SliceType,
    pub pic_output: bool,
    /// no_output_of_prior_pics_flag (IRAP pictures).
    pub no_output_of_prior_pics: bool,
    pub poc_lsb: u32,
    pub rps: StRps,
    /// Bits its short-term reference set takes in the header (0: one of the SPS's).
    pub st_rps_bits: usize,
    /// Long-term pictures: (poc lsb or full POC when msb present, used, msb present).
    pub long_term: Vec<(i32, bool, bool)>,
    pub temporal_mvp: bool,
    pub sao_luma: bool,
    pub sao_chroma: bool,
    pub num_ref_idx: [u32; 2],
    pub list_entry: [Option<Vec<u32>>; 2],
    pub mvd_l1_zero: bool,
    pub cabac_init: bool,
    pub collocated_from_l0: bool,
    pub collocated_ref_idx: u32,
    pub weights: Option<PredWeight>,
    pub max_num_merge_cand: u32,
    pub qp: i32,
    pub cb_qp_offset: i32,
    pub cr_qp_offset: i32,
    /// cu_chroma_qp_offset_enabled_flag.
    pub cu_chroma_qp_offset: bool,
    pub deblocking_disabled: bool,
    pub beta_offset: i32,
    pub tc_offset: i32,
    pub loop_filter_across_slices: bool,
    pub entry_points: Vec<u32>,
    /// Byte offset of slice data in the RBSP.
    pub data_offset: usize,
}

impl SliceHeader {
    pub fn is_irap(&self) -> bool {
        (nut::BLA_W_LP..=nut::RSV_IRAP_23).contains(&self.nal_type)
    }
    pub fn is_idr(&self) -> bool {
        self.nal_type == nut::IDR_W_RADL || self.nal_type == nut::IDR_N_LP
    }
    /// initType for the CABAC contexts (9.3.2.2).
    pub fn init_type(&self) -> usize {
        match self.slice_type {
            SliceType::I => 0,
            SliceType::P => 1 + self.cabac_init as usize,
            SliceType::B => 2 - self.cabac_init as usize,
        }
    }
    /// NumPicTotalCurr (7-55).
    pub fn num_pic_total_curr(&self) -> u32 {
        (self.rps.s0.iter().chain(&self.rps.s1).filter(|x| x.1).count() + self.long_term.iter().filter(|x| x.1).count()) as u32
    }
}

fn parse_pred_weight(r: &mut BitReader, sh: &SliceHeader, sps: &Sps) -> HResult<PredWeight> {
    let chroma = sps.chroma_array_type() != 0;
    // WpOffsetHalfRangeC (7-34): 128, or half the chroma range with high precision offsets.
    let half_c = 1i32 << if sps.rext.high_precision_offsets { sps.bit_depth_c - 1 } else { 7 };
    let luma_log2_denom = ue(r);
    if luma_log2_denom > 7 {
        return Err("bad luma_log2_weight_denom".into());
    }
    let chroma_log2_denom = if chroma { (luma_log2_denom as i32 + se(r)).clamp(0, 7) as u32 } else { 0 };
    let mut w: [Vec<(i32, i32, [(i32, i32); 2])>; 2] = [Vec::new(), Vec::new()];
    let lists = if sh.slice_type == SliceType::B { 2 } else { 1 };
    for (l, wl) in w.iter_mut().enumerate().take(lists) {
        let n = sh.num_ref_idx[l] as usize;
        // (POC-equal-to-current pictures can't be referenced in version 1 streams, so every flag is present.)
        let lf: Vec<bool> = (0..n).map(|_| r.flag()).collect();
        let cf: Vec<bool> = (0..n).map(|_| chroma && r.flag()).collect();
        for i in 0..n {
            let (mut lw, mut lo) = (1 << luma_log2_denom, 0);
            if lf[i] {
                lw += se(r);
                lo = se(r);
            }
            let mut c = [(1 << chroma_log2_denom, 0); 2];
            if cf[i] {
                for cc in c.iter_mut() {
                    let dw = se(r);
                    let w = (1 << chroma_log2_denom) + dw;
                    let doff = se(r);
                    // (7-58): offset predicted from the weight.
                    let o = (half_c + doff - ((half_c * w) >> chroma_log2_denom)).clamp(-half_c, half_c - 1);
                    *cc = (w, o);
                }
            }
            wl.push((lw, lo, c));
        }
    }
    Ok(PredWeight { luma_log2_denom, chroma_log2_denom, w })
}

pub fn parse_slice_header(d: &[u8], nal_type: u8, spss: &HashMap<u32, Sps>, ppss: &HashMap<u32, Pps>, prev: Option<&SliceHeader>) -> HResult<SliceHeader> {
    let mut r = BitReader::new(d);
    let first_in_pic = r.flag();
    let no_output_of_prior_pics = (nut::BLA_W_LP..=nut::RSV_IRAP_23).contains(&nal_type) && r.flag();
    let pps_id = ue(&mut r);
    let pps = ppss.get(&pps_id).ok_or("slice refers to a missing PPS")?;
    let sps = spss.get(&pps.sps_id).ok_or("slice refers to a missing SPS")?;
    let mut dependent = false;
    let mut address = 0;
    if !first_in_pic {
        if pps.dependent_slice_segments {
            dependent = r.flag();
        }
        let n = sps.pic_w_ctb() * sps.pic_h_ctb();
        address = r.f(ceil_log2(n));
        if address >= n {
            return Err("slice address past the picture".into());
        }
    }
    let mut sh = if dependent {
        // A dependent slice segment takes the rest from the slice it continues.
        let mut s = prev.ok_or("dependent slice without its slice")?.clone();
        s.first_in_pic = first_in_pic;
        s.dependent = true;
        s.address = address;
        s.nal_type = nal_type;
        s
    } else {
        let mut s = SliceHeader {
            nal_type,
            first_in_pic,
            pps_id,
            dependent,
            address,
            slice_type: SliceType::I,
            pic_output: true,
            no_output_of_prior_pics,
            poc_lsb: 0,
            rps: StRps::default(),
            st_rps_bits: 0,
            long_term: Vec::new(),
            temporal_mvp: false,
            sao_luma: false,
            sao_chroma: false,
            num_ref_idx: [0, 0],
            list_entry: [None, None],
            mvd_l1_zero: false,
            cabac_init: false,
            collocated_from_l0: true,
            collocated_ref_idx: 0,
            weights: None,
            max_num_merge_cand: 5,
            qp: pps.init_qp,
            cb_qp_offset: 0,
            cr_qp_offset: 0,
            cu_chroma_qp_offset: false,
            deblocking_disabled: pps.deblocking_disabled,
            beta_offset: pps.beta_offset,
            tc_offset: pps.tc_offset,
            loop_filter_across_slices: pps.loop_filter_across_slices,
            entry_points: Vec::new(),
            data_offset: 0,
        };
        r.skip(pps.num_extra_slice_header_bits as usize);
        s.slice_type = match ue(&mut r) {
            0 => SliceType::B,
            1 => SliceType::P,
            2 => SliceType::I,
            _ => return Err("bad slice_type".into()),
        };
        if pps.output_flag_present {
            s.pic_output = r.flag();
        }
        if sps.separate_colour_plane {
            r.skip(2);
        }
        if !s.is_idr() {
            s.poc_lsb = r.f(sps.log2_max_poc_lsb);
            if !r.flag() {
                let n = sps.st_rps.len();
                let at = r.bit_pos();
                s.rps = parse_st_rps(&mut r, n, &sps.st_rps, true)?;
                s.st_rps_bits = r.bit_pos() - at;
            } else {
                let n = sps.st_rps.len() as u32;
                let idx = if n > 1 { r.f(ceil_log2(n)) } else { 0 };
                s.rps = sps.st_rps.get(idx as usize).cloned().ok_or("bad short_term_ref_pic_set_idx")?;
            }
            if let Some(lt_sps) = &sps.long_term {
                let num_sps = if !lt_sps.is_empty() { ue(&mut r) } else { 0 };
                let num_pics = ue(&mut r);
                if num_sps as usize > lt_sps.len() || num_sps + num_pics > 32 {
                    return Err("bad long-term picture count".into());
                }
                let mut msb_acc = 0i64;
                for i in 0..(num_sps + num_pics) {
                    let (lsb, used) = if i < num_sps {
                        let idx = if lt_sps.len() > 1 { r.f(ceil_log2(lt_sps.len() as u32)) } else { 0 };
                        *lt_sps.get(idx as usize).ok_or("bad lt_idx_sps")?
                    } else {
                        (r.f(sps.log2_max_poc_lsb), r.flag())
                    };
                    let msb_present = r.flag();
                    let mut v = lsb as i64;
                    if msb_present {
                        // (7-52): delta_poc_msb_cycle_lt accumulates within each group.
                        let cyc = ue(&mut r) as i64;
                        msb_acc = if i == 0 || i == num_sps { cyc } else { msb_acc + cyc };
                        v -= msb_acc << sps.log2_max_poc_lsb; // relative to the current POC's MSB: resolved later
                    }
                    s.long_term.push((v as i32, used, msb_present));
                }
            }
            if sps.temporal_mvp {
                s.temporal_mvp = r.flag();
            }
        }
        if sps.sao {
            s.sao_luma = r.flag();
            if sps.chroma_array_type() != 0 {
                s.sao_chroma = r.flag();
            }
        }
        if s.slice_type != SliceType::I {
            s.num_ref_idx = [pps.num_ref_idx_default[0], if s.slice_type == SliceType::B { pps.num_ref_idx_default[1] } else { 0 }];
            if r.flag() {
                s.num_ref_idx[0] = ue(&mut r) + 1;
                if s.slice_type == SliceType::B {
                    s.num_ref_idx[1] = ue(&mut r) + 1;
                }
            }
            if s.num_ref_idx[0] > 15 || s.num_ref_idx[1] > 15 {
                return Err("too many reference indices".into());
            }
            let total = s.num_pic_total_curr();
            if pps.lists_modification_present && total > 1 {
                let bits = ceil_log2(total);
                for l in 0..(if s.slice_type == SliceType::B { 2 } else { 1 }) {
                    if r.flag() {
                        s.list_entry[l] = Some((0..s.num_ref_idx[l]).map(|_| r.f(bits)).collect());
                    }
                }
            }
            if s.slice_type == SliceType::B {
                s.mvd_l1_zero = r.flag();
            }
            if pps.cabac_init_present {
                s.cabac_init = r.flag();
            }
            if s.temporal_mvp {
                if s.slice_type == SliceType::B {
                    s.collocated_from_l0 = r.flag();
                }
                if (s.collocated_from_l0 && s.num_ref_idx[0] > 1) || (!s.collocated_from_l0 && s.num_ref_idx[1] > 1) {
                    s.collocated_ref_idx = ue(&mut r);
                }
            }
            if (pps.weighted_pred && s.slice_type == SliceType::P) || (pps.weighted_bipred && s.slice_type == SliceType::B) {
                s.weights = Some(parse_pred_weight(&mut r, &s, sps)?);
            }
            s.max_num_merge_cand = 5u32.checked_sub(ue(&mut r)).filter(|v| *v >= 1).ok_or("bad five_minus_max_num_merge_cand")?;
        }
        s.qp = pps.init_qp + se(&mut r);
        if pps.slice_chroma_qp_offsets_present {
            s.cb_qp_offset = se(&mut r);
            s.cr_qp_offset = se(&mut r);
        }
        if pps.chroma_qp_offset_list.is_some() {
            s.cu_chroma_qp_offset = r.flag();
        }
        let mut override_ = false;
        if pps.deblocking_override_enabled {
            override_ = r.flag();
        }
        if override_ {
            s.deblocking_disabled = r.flag();
            if !s.deblocking_disabled {
                s.beta_offset = se(&mut r) * 2;
                s.tc_offset = se(&mut r) * 2;
            }
        }
        if pps.loop_filter_across_slices && (s.sao_luma || s.sao_chroma || !s.deblocking_disabled) {
            s.loop_filter_across_slices = r.flag();
        }
        s
    };
    sh.entry_points.clear();
    if pps.tiles || pps.entropy_coding_sync {
        let n = ue(&mut r);
        if n > sps.pic_w_ctb() * sps.pic_h_ctb() {
            return Err("too many entry points".into());
        }
        if n > 0 {
            let bits = ue(&mut r) + 1;
            if bits > 32 {
                return Err("bad offset_len_minus1".into());
            }
            sh.entry_points = (0..n).map(|_| r.f(bits) + 1).collect();
        }
    }
    if pps.slice_header_extension_present {
        let n = ue(&mut r) as usize;
        r.skip(n * 8);
    }
    // byte_alignment(): a 1, then zeros.
    if r.bit() != 1 {
        return Err("bad slice header alignment".into());
    }
    r.byte_align();
    if r.overrun() {
        return Err("slice header cut short".into());
    }
    sh.data_offset = r.bit_pos() / 8;
    Ok(sh)
}

/// Picture order count (8.3.1) from the previous TemporalId-0 reference picture's POC.
pub fn pic_order_cnt(sh: &SliceHeader, log2_max_lsb: u32, prev_tid0_poc: i32) -> i32 {
    if sh.is_irap() && (sh.is_idr() || sh.nal_type <= 18) {
        // IDR / BLA: the MSB restarts (NoRaslOutputFlag pictures; CRA handled by the caller at stream start).
        return if sh.is_idr() { 0 } else { sh.poc_lsb as i32 };
    }
    let max = 1i32 << log2_max_lsb;
    let prev_lsb = prev_tid0_poc & (max - 1);
    let prev_msb = prev_tid0_poc - prev_lsb;
    let lsb = sh.poc_lsb as i32;
    let msb = if lsb < prev_lsb && prev_lsb - lsb >= max / 2 {
        prev_msb + max
    } else if lsb > prev_lsb && lsb - prev_lsb > max / 2 {
        prev_msb - max
    } else {
        prev_msb
    };
    msb + lsb
}

// ---------------------------------------------------------------------------
// CABAC (9.3)

/// Syntax elements with contexts, in the order of `INIT_VALUES` (one block per element).
#[derive(Clone, Copy, Debug)]
#[repr(usize)]
pub enum Ctx {
    SaoMerge = 0,
    SaoTypeIdx = 1,
    SplitCuFlag = 2,
    CuTransquantBypass = 5,
    CuSkipFlag = 6,
    PredModeFlag = 9,
    PartMode = 10,
    PrevIntraLumaPred = 14,
    IntraChromaPredMode = 15,
    RqtRootCbf = 16,
    MergeFlag = 17,
    MergeIdx = 18,
    InterPredIdc = 19,
    RefIdx = 24,
    MvpFlag = 26,
    SplitTransformFlag = 27,
    CbfLuma = 30,
    CbfChroma = 32,
    AbsMvdGreater0 = 37,
    AbsMvdGreater1 = 38,
    CuQpDeltaAbs = 39,
    TransformSkipLuma = 41,
    TransformSkipChroma = 42,
    LastXPrefix = 43,
    LastYPrefix = 61,
    CodedSubBlock = 79,
    SigCoeff = 83,
    Greater1 = 127,
    Greater2 = 151,
    /// Range extension: explicit_rdpcm_flag / _dir_flag (luma, chroma),
    /// log2_res_scale_abs_plus1 (4 * c + bin), res_scale_sign_flag (c),
    /// cu_chroma_qp_offset_flag / _idx (tables 9-32 .. 9-37).
    ExplicitRdpcm = 157,
    ExplicitRdpcmDir = 159,
    Log2ResScaleAbs = 161,
    ResScaleSign = 169,
    CuChromaQpOffsetFlag = 171,
    CuChromaQpOffsetIdx = 172,
    End = 173,
}

pub const NUM_CTX: usize = Ctx::End as usize;

/// initValue per context for initType 0, 1, 2 (tables 9-5 .. 9-37). initType 0
/// (I slices) has no values for inter-only elements; 154 (= state 0, MPS 1 at
/// any QP... used only as a placeholder) is never read there.
pub static INIT_VALUES: [[u8; NUM_CTX]; 3] = {
    const fn build(t: usize) -> [u8; NUM_CTX] {
        let mut v = [154u8; NUM_CTX];
        // sao_merge_left/up_flag, sao_type_idx
        v[0] = 153;
        v[1] = [200, 185, 160][t];
        // split_cu_flag
        let s = [[139, 141, 157], [107, 139, 126], [107, 139, 126]][t];
        v[2] = s[0];
        v[3] = s[1];
        v[4] = s[2];
        // cu_transquant_bypass_flag
        v[5] = 154;
        // cu_skip_flag
        let s = [[154, 154, 154], [197, 185, 201], [197, 185, 201]][t];
        v[6] = s[0];
        v[7] = s[1];
        v[8] = s[2];
        // pred_mode_flag
        v[9] = [154, 149, 134][t];
        // part_mode (4)
        let s = [[184, 154, 154, 154], [154, 139, 154, 154], [154, 139, 154, 154]][t];
        v[10] = s[0];
        v[11] = s[1];
        v[12] = s[2];
        v[13] = s[3];
        // prev_intra_luma_pred_flag, intra_chroma_pred_mode
        v[14] = [184, 154, 183][t];
        v[15] = [63, 152, 152][t];
        // rqt_root_cbf, merge_flag, merge_idx
        v[16] = 79;
        v[17] = [154, 110, 154][t];
        v[18] = [154, 122, 137][t];
        // inter_pred_idc (5)
        v[19] = 95;
        v[20] = 79;
        v[21] = 63;
        v[22] = 31;
        v[23] = 31;
        // ref_idx (2), mvp_flag
        v[24] = 153;
        v[25] = 153;
        v[26] = 168;
        // split_transform_flag (3)
        let s = [[153, 138, 138], [124, 138, 94], [224, 167, 122]][t];
        v[27] = s[0];
        v[28] = s[1];
        v[29] = s[2];
        // cbf_luma (2)
        let s = [[111, 141], [153, 111], [153, 111]][t];
        v[30] = s[0];
        v[31] = s[1];
        // cbf_cb / cbf_cr (5, shared)
        let s = [[94, 138, 182, 154, 154], [149, 107, 167, 154, 154], [149, 92, 167, 154, 154]][t];
        v[32] = s[0];
        v[33] = s[1];
        v[34] = s[2];
        v[35] = s[3];
        v[36] = s[4];
        // abs_mvd_greater0/1
        v[37] = [154, 140, 169][t];
        v[38] = [154, 198, 198][t];
        // cu_qp_delta_abs (2)
        v[39] = 154;
        v[40] = 154;
        // transform_skip_flag luma / chroma
        v[41] = 139;
        v[42] = 139;
        // last_sig_coeff_x/y_prefix (18 each)
        let s = [
            [110, 110, 124, 125, 140, 153, 125, 127, 140, 109, 111, 143, 127, 111, 79, 108, 123, 63],
            [125, 110, 94, 110, 95, 79, 125, 111, 110, 78, 110, 111, 111, 95, 94, 108, 123, 108],
            [125, 110, 124, 110, 95, 94, 125, 111, 111, 79, 125, 126, 111, 111, 79, 108, 123, 93],
        ][t];
        let mut i = 0;
        while i < 18 {
            v[43 + i] = s[i];
            v[61 + i] = s[i];
            i += 1;
        }
        // coded_sub_block_flag (4)
        let s = [[91, 171, 134, 141], [121, 140, 61, 154], [121, 140, 61, 154]][t];
        v[79] = s[0];
        v[80] = s[1];
        v[81] = s[2];
        v[82] = s[3];
        // sig_coeff_flag (42, then 2 for transform_skip_context: luma, chroma)
        let s = [
            [
                111, 111, 125, 110, 110, 94, 124, 108, 124, 107, 125, 141, 179, 153, 125, 107, 125, 141, 179, 153, 125, 107, 125, 141, 179, 153, 125, 140, 139, 182, 182, 152, 136, 152, 136, 153, 136, 139,
                111, 136, 139, 111, 141, 111,
            ],
            [
                155, 154, 139, 153, 139, 123, 123, 63, 153, 166, 183, 140, 136, 153, 154, 166, 183, 140, 136, 153, 154, 166, 183, 140, 136, 153, 154, 170, 153, 123, 123, 107, 121, 107, 121, 167, 151, 183,
                140, 151, 183, 140, 140, 140,
            ],
            [
                170, 154, 139, 153, 139, 123, 123, 63, 124, 166, 183, 140, 136, 153, 154, 166, 183, 140, 136, 153, 154, 166, 183, 140, 136, 153, 154, 170, 153, 138, 138, 122, 121, 122, 121, 167, 151, 183,
                140, 151, 183, 140, 140, 140,
            ],
        ][t];
        let mut i = 0;
        while i < 44 {
            v[83 + i] = s[i];
            i += 1;
        }
        // coeff_abs_level_greater1_flag (24)
        let s = [
            [140, 92, 137, 138, 140, 152, 138, 139, 153, 74, 149, 92, 139, 107, 122, 152, 140, 179, 166, 182, 140, 227, 122, 197],
            [154, 196, 196, 167, 154, 152, 167, 182, 182, 134, 149, 136, 153, 121, 136, 137, 169, 194, 166, 167, 154, 167, 137, 182],
            [154, 196, 167, 167, 154, 152, 167, 182, 182, 134, 149, 136, 153, 121, 136, 122, 169, 208, 166, 167, 154, 152, 167, 182],
        ][t];
        let mut i = 0;
        while i < 24 {
            v[127 + i] = s[i];
            i += 1;
        }
        // coeff_abs_level_greater2_flag (6)
        let s = [[138, 153, 136, 167, 152, 152], [107, 167, 91, 122, 107, 167], [107, 167, 91, 107, 107, 167]][t];
        let mut i = 0;
        while i < 6 {
            v[151 + i] = s[i];
            i += 1;
        }
        // explicit_rdpcm_flag / _dir_flag: 139 (the rest of the range extension's: 154)
        let mut i = 157;
        while i < 161 {
            v[i] = 139;
            i += 1;
        }
        v
    }
    [build(0), build(1), build(2)]
};

/// The probability state for initValue at slice QP (9.3.2.2): (pStateIdx, valMps).
pub fn init_state(init_value: u8, qp: i32) -> (u8, u8) {
    let slope = (init_value >> 4) as i32;
    let offset = (init_value & 15) as i32;
    let m = slope * 5 - 45;
    let n = (offset << 3) - 16;
    let pre = (((m * qp.clamp(0, 51)) >> 4) + n).clamp(1, 126);
    if pre <= 63 {
        ((63 - pre) as u8, 0)
    } else {
        ((pre - 64) as u8, 1)
    }
}

/// rangeTabLps (table 9-46), indexed [pStateIdx][qRangeIdx].
static RANGE_TAB_LPS: [[u8; 4]; 64] = [
    [128, 176, 208, 240],
    [128, 167, 197, 227],
    [128, 158, 187, 216],
    [123, 150, 178, 205],
    [116, 142, 169, 195],
    [111, 135, 160, 185],
    [105, 128, 152, 175],
    [100, 122, 144, 166],
    [95, 116, 137, 158],
    [90, 110, 130, 150],
    [85, 104, 123, 142],
    [81, 99, 117, 135],
    [77, 94, 111, 128],
    [73, 89, 105, 122],
    [69, 85, 100, 116],
    [66, 80, 95, 110],
    [62, 76, 90, 104],
    [59, 72, 86, 99],
    [56, 69, 81, 94],
    [53, 65, 77, 89],
    [51, 62, 73, 85],
    [48, 59, 69, 80],
    [46, 56, 66, 76],
    [43, 53, 63, 72],
    [41, 50, 59, 69],
    [39, 48, 56, 65],
    [37, 45, 54, 62],
    [35, 43, 51, 59],
    [33, 41, 48, 56],
    [32, 39, 46, 53],
    [30, 37, 43, 50],
    [29, 35, 41, 48],
    [27, 33, 39, 45],
    [26, 31, 37, 43],
    [24, 30, 35, 41],
    [23, 28, 33, 39],
    [22, 27, 32, 37],
    [21, 26, 30, 35],
    [20, 24, 29, 33],
    [19, 23, 27, 31],
    [18, 22, 26, 30],
    [17, 21, 25, 28],
    [16, 20, 23, 27],
    [15, 19, 22, 25],
    [14, 18, 21, 24],
    [14, 17, 20, 23],
    [13, 16, 19, 22],
    [12, 15, 18, 21],
    [12, 14, 17, 20],
    [11, 14, 16, 19],
    [11, 13, 15, 18],
    [10, 12, 15, 17],
    [10, 12, 14, 16],
    [9, 11, 13, 15],
    [9, 11, 12, 14],
    [8, 10, 12, 14],
    [8, 9, 11, 13],
    [7, 9, 11, 12],
    [7, 9, 10, 12],
    [7, 8, 10, 11],
    [6, 8, 9, 11],
    [6, 7, 9, 10],
    [6, 7, 8, 9],
    [2, 2, 2, 2],
];

/// transIdxLps (table 9-47); transIdxMps is min(state + 1, 62).
static TRANS_IDX_LPS: [u8; 64] = [
    0, 0, 1, 2, 2, 4, 4, 5, 6, 7, 8, 9, 9, 11, 11, 12, 13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21, 21, 22, 22, 23, 24, 24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33, 33, 33, 34, 34,
    35, 35, 35, 36, 36, 36, 37, 37, 37, 38, 38, 63,
];

pub struct Cabac<'a> {
    pub r: BitReader<'a>,
    range: u32,
    offset: u32,
    pub ctx: [(u8, u8); NUM_CTX],
    /// StatCoeff[0..3]: the Rice parameter initialization states (9.3.3.11).
    pub stat: [u32; 4],
}

/// Contexts and Rice states saved for wavefronts / dependent slice segments (9.3.2.4).
pub type CtxSave = (Vec<(u8, u8)>, [u32; 4]);

impl<'a> Cabac<'a> {
    /// Engine at the start of `data` (9.3.2.5) with contexts for `init_type` at `qp`.
    pub fn new(data: &'a [u8], init_type: usize, qp: i32) -> Cabac<'a> {
        let mut c = Cabac { r: BitReader::new(data), range: 510, offset: 0, ctx: [(0, 0); NUM_CTX], stat: [0; 4] };
        c.init_contexts(init_type, qp);
        c.init_engine();
        c
    }

    pub fn init_contexts(&mut self, init_type: usize, qp: i32) {
        for i in 0..NUM_CTX {
            self.ctx[i] = init_state(INIT_VALUES[init_type][i], qp);
        }
        self.stat = [0; 4];
    }

    pub fn save(&self) -> CtxSave {
        (self.ctx.to_vec(), self.stat)
    }

    pub fn restore(&mut self, s: &CtxSave) {
        self.ctx.copy_from_slice(&s.0);
        self.stat = s.1;
    }

    /// The alignment before aligned bypass decoding (9.3.4.3.6).
    pub fn align(&mut self) {
        self.range = 256;
    }

    pub fn init_engine(&mut self) {
        self.range = 510;
        self.offset = self.r.f(9);
    }

    #[inline]
    pub fn decision(&mut self, ci: usize) -> u32 {
        let (state, mps) = self.ctx[ci];
        let lps = RANGE_TAB_LPS[state as usize][((self.range >> 6) & 3) as usize] as u32;
        self.range -= lps;
        let bin;
        if self.offset >= self.range {
            bin = 1 - mps as u32;
            self.offset -= self.range;
            self.range = lps;
            let mps = if state == 0 { 1 - mps } else { mps };
            self.ctx[ci] = (TRANS_IDX_LPS[state as usize], mps);
        } else {
            bin = mps as u32;
            self.ctx[ci] = ((state + 1).min(62), mps);
        }
        while self.range < 256 {
            self.range <<= 1;
            self.offset = (self.offset << 1) | self.r.bit();
        }
        bin
    }

    #[inline]
    pub fn bypass(&mut self) -> u32 {
        self.offset = (self.offset << 1) | self.r.bit();
        if self.offset >= self.range {
            self.offset -= self.range;
            1
        } else {
            0
        }
    }

    pub fn bypass_bits(&mut self, n: u32) -> u32 {
        let mut v = 0;
        for _ in 0..n {
            v = (v << 1) | self.bypass();
        }
        v
    }

    pub fn terminate(&mut self) -> u32 {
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
// Scans (6.5.3 - 6.5.5)

/// Up-right diagonal scan of a size x size block: (x, y) per scan position.
pub fn diag_scan(size: usize) -> Vec<(usize, usize)> {
    let mut v = Vec::with_capacity(size * size);
    let (mut x, mut y) = (0i32, 0i32);
    while v.len() < size * size {
        while y >= 0 {
            if (x as usize) < size && (y as usize) < size {
                v.push((x as usize, y as usize));
            }
            y -= 1;
            x += 1;
        }
        y = x;
        x = 0;
    }
    v
}

/// Scan `idx` (0 diagonal, 1 horizontal, 2 vertical) of a size x size block.
pub fn scan(size: usize, idx: usize) -> Vec<(usize, usize)> {
    match idx {
        1 => (0..size * size).map(|i| (i % size, i / size)).collect(),
        2 => (0..size * size).map(|i| (i / size, i % size)).collect(),
        _ => diag_scan(size),
    }
}

// ---------------------------------------------------------------------------
// Dequantisation and inverse transforms (8.6)

/// cos(a * pi / 64) as HEVC's integer basis values (a = 0..32).
const COS64: [i32; 33] = [64, 90, 90, 90, 89, 88, 87, 85, 83, 82, 80, 78, 75, 73, 70, 67, 64, 61, 57, 54, 50, 46, 43, 38, 36, 31, 25, 22, 18, 13, 9, 4, 0];

/// transMatrix (8-319..8-321) entry [row k][column n] of the 32-point DCT.
pub fn dct_coef(k: usize, n: usize) -> i32 {
    if k == 0 {
        return 64;
    }
    let mut m = ((2 * n + 1) * k) % 128;
    if m > 64 {
        m = 128 - m;
    }
    if m <= 32 {
        COS64[m]
    } else {
        -COS64[64 - m]
    }
}

/// The 4x4 DST for intra luma (8-317).
pub const DST4: [[i32; 4]; 4] = [[29, 55, 74, 84], [74, 74, 0, -74], [84, -29, -74, 55], [55, -84, 74, -29]];

/// levelScale (8-288).
pub const LEVEL_SCALE: [i32; 6] = [40, 45, 51, 57, 64, 72];

/// Chroma QP from qPi for 4:2:0 (table 8-10).
pub fn chroma_qp_420(qpi: i32) -> i32 {
    if qpi < 30 {
        qpi
    } else if qpi > 43 {
        qpi - 6
    } else {
        [29, 30, 31, 32, 33, 33, 34, 34, 35, 35, 36, 36, 37, 37][(qpi - 30) as usize]
    }
}

/// Scales coefficient levels (raster, n x n) to transform input (8.6.3);
/// `m` gives the scaling factor at (x, y) (16 when lists are off).
/// `log2_range`: log2TransformRange (15, or more with extended precision).
pub fn dequant(levels: &mut [i32], log2n: u32, qp: i32, bit_depth: u32, log2_range: u32, m: &dyn Fn(usize, usize) -> i32) {
    let n = 1usize << log2n;
    let bd_shift = bit_depth as i32 + log2n as i32 + 10 - log2_range as i32;
    let (lo, hi) = (-(1i64 << log2_range), (1i64 << log2_range) - 1);
    // (Damaged quantiser deltas can push it out of range: kept within it.
    // QP' reaches 51 + 6 * (bit depth - 8): 75 at 12 bits.)
    let qp = qp.clamp(0, 51 + 48);
    let ls = LEVEL_SCALE[(qp % 6) as usize] << (qp / 6);
    let add = 1i64 << (bd_shift - 1);
    for y in 0..n {
        for x in 0..n {
            let v = levels[y * n + x];
            if v != 0 {
                let s = (v as i64 * m(x, y) as i64 * ls as i64 + add) >> bd_shift;
                levels[y * n + x] = s.clamp(lo, hi) as i32;
            }
        }
    }
}

/// The plain matrix form of one inverse DCT column / row (checks idct_fast).
#[cfg(test)]
fn idct_1d(src: &[i32], stride: usize, n: usize, out: &mut [i32]) {
    let step = 32 / n;
    for (i, o) in out.iter_mut().enumerate().take(n) {
        let mut s = 0i64;
        for j in 0..n {
            let c = src[j * stride];
            if c != 0 {
                s += c as i64 * dct_coef(j * step, i) as i64;
            }
        }
        *o = s.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
    }
}

/// The 32-point DCT matrix (rows = basis functions), built once.
fn dct_table() -> &'static [[i32; 32]; 32] {
    static T: std::sync::OnceLock<[[i32; 32]; 32]> = std::sync::OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|k| std::array::from_fn(|n| dct_coef(k, n))))
}

/// Inverse DCT of an n x n block in place (the same sums as the matrix form):
/// only the rows / columns up to the last nonzero coefficient are used; each
/// pass works on whole rows at once (even / odd split, AVX2 where there is).
fn idct_fast(d: &mut [i32], n: usize, bd_shift: i32) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is present (checked above).
        return unsafe { idct_fast_avx2(d, n, bd_shift) };
    }
    idct_fast_body(d, n, bd_shift)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn idct_fast_avx2(d: &mut [i32], n: usize, bd_shift: i32) {
    idct_fast_run(d, n, bd_shift, |inp, s, nn, used, w, out| unsafe { idct_pass_avx2(inp, s, nn, used, w, out) })
}

#[inline(always)]
fn idct_fast_body(d: &mut [i32], n: usize, bd_shift: i32) {
    idct_fast_run(d, n, bd_shift, idct_pass)
}

#[inline(always)]
fn idct_fast_run(
    d: &mut [i32],
    n: usize,
    bd_shift: i32,
    pass: impl Fn(&[i32], usize, usize, usize, usize, &mut [[i32; 32]; 32]),
) {
    let (mut max_r, mut max_c) = (0usize, 0usize);
    let mut any = false;
    for r in 0..n {
        for c in 0..n {
            if d[r * n + c] != 0 {
                any = true;
                max_r = max_r.max(r);
                max_c = max_c.max(c);
            }
        }
    }
    if !any {
        d[..n * n].iter_mut().for_each(|v| *v = 0);
        return;
    }
    // Stage 1 (columns, all coded columns at once): e[y][x].
    let cols = max_c + 1;
    let mut e = [[0i32; 32]; 32];
    pass(d, n, n, max_r + 1, cols, &mut e);
    // Clipped to 16 bits and transposed for stage 2 (rows, all rows at once).
    let mut mid = [[0i32; 32]; 32];
    for (y, row) in e.iter().enumerate().take(n) {
        for x in 0..cols {
            mid[x][y] = ((row[x] + 64) >> 7).clamp(-32768, 32767);
        }
    }
    let mut r = [[0i32; 32]; 32];
    pass(mid.as_flattened(), 32, n, cols, n, &mut r);
    for y in 0..n {
        for x in 0..n {
            d[y * n + x] = (r[x][y] + (1 << (bd_shift - 1))) >> bd_shift;
        }
    }
}

/// One n-point inverse DCT over `w` lanes: coefficient row j is
/// inp[j * s..][..w] (rows from `used` on are zero), output row i is out[i].
/// Built up from 1 point: E_m[k] = E_m/2[k] + O_m[k], E_m[m - 1 - k] =
/// E_m/2[k] - O_m[k], O_m from the odd rows of the m-point sub-transform.
#[inline(always)]
fn idct_pass(inp: &[i32], s: usize, n: usize, used: usize, w: usize, out: &mut [[i32; 32]; 32]) {
    let t = dct_table();
    for x in 0..w {
        out[0][x] = inp[x] * 64;
    }
    let mut o = [[0i32; 32]; 16];
    let mut m = 2;
    while m <= n {
        let (h, stride) = (m / 2, n / m);
        let mut odd = false;
        for q in (1..m).step_by(2) {
            let j = q * stride;
            if j >= used {
                break;
            }
            let row = &inp[j * s..j * s + w];
            if row.iter().all(|&v| v == 0) {
                continue;
            }
            if !odd {
                for ok in o.iter_mut().take(h) {
                    ok[..w].iter_mut().for_each(|v| *v = 0);
                }
                odd = true;
            }
            let tq = &t[q * 32 / m];
            for (k, ok) in o.iter_mut().enumerate().take(h) {
                let c = tq[k];
                for (v, &a) in ok[..w].iter_mut().zip(row) {
                    *v += a * c;
                }
            }
        }
        for k in 0..h {
            let (lo, hi) = out.split_at_mut(m - 1 - k);
            let (ek, em) = (&mut lo[k], &mut hi[0]);
            if odd {
                for x in 0..w {
                    let (a, b) = (ek[x], o[k][x]);
                    ek[x] = a + b;
                    em[x] = a - b;
                }
            } else {
                em[..w].copy_from_slice(&ek[..w]);
            }
        }
        m *= 2;
    }
}

/// Same arithmetic as `idct_pass`, with 8-wide AVX2 lane MACs and butterflies.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn idct_pass_avx2(inp: &[i32], s: usize, n: usize, used: usize, w: usize, out: &mut [[i32; 32]; 32]) {
    use std::arch::x86_64::*;
    let t = dct_table();
    let mut x = 0;
    while x + 8 <= w {
        let v = _mm256_loadu_si256(inp.as_ptr().add(x) as *const __m256i);
        _mm256_storeu_si256(out[0].as_mut_ptr().add(x) as *mut __m256i, _mm256_slli_epi32(v, 6));
        x += 8;
    }
    while x < w {
        out[0][x] = inp[x] * 64;
        x += 1;
    }
    let mut o = [[0i32; 32]; 16];
    let mut m = 2;
    while m <= n {
        let (h, stride) = (m / 2, n / m);
        let mut odd = false;
        for q in (1..m).step_by(2) {
            let j = q * stride;
            if j >= used {
                break;
            }
            let row = &inp[j * s..j * s + w];
            if row.iter().all(|&v| v == 0) {
                continue;
            }
            if !odd {
                for ok in o.iter_mut().take(h) {
                    let mut i = 0;
                    while i + 8 <= w {
                        _mm256_storeu_si256(ok.as_mut_ptr().add(i) as *mut __m256i, _mm256_setzero_si256());
                        i += 8;
                    }
                    while i < w {
                        ok[i] = 0;
                        i += 1;
                    }
                }
                odd = true;
            }
            let tq = &t[q * 32 / m];
            for (k, ok) in o.iter_mut().enumerate().take(h) {
                let c = _mm256_set1_epi32(tq[k]);
                let mut i = 0;
                while i + 8 <= w {
                    let a = _mm256_loadu_si256(row.as_ptr().add(i) as *const __m256i);
                    let v = _mm256_loadu_si256(ok.as_ptr().add(i) as *const __m256i);
                    // Same wrapping i32 mul/add as the scalar pass.
                    _mm256_storeu_si256(
                        ok.as_mut_ptr().add(i) as *mut __m256i,
                        _mm256_add_epi32(v, _mm256_mullo_epi32(a, c)),
                    );
                    i += 8;
                }
                while i < w {
                    ok[i] += row[i] * tq[k];
                    i += 1;
                }
            }
        }
        for k in 0..h {
            let (lo, hi) = out.split_at_mut(m - 1 - k);
            let (ek, em) = (&mut lo[k], &mut hi[0]);
            if odd {
                let mut i = 0;
                while i + 8 <= w {
                    let a = _mm256_loadu_si256(ek.as_ptr().add(i) as *const __m256i);
                    let b = _mm256_loadu_si256(o[k].as_ptr().add(i) as *const __m256i);
                    _mm256_storeu_si256(ek.as_mut_ptr().add(i) as *mut __m256i, _mm256_add_epi32(a, b));
                    _mm256_storeu_si256(em.as_mut_ptr().add(i) as *mut __m256i, _mm256_sub_epi32(a, b));
                    i += 8;
                }
                while i < w {
                    let (a, b) = (ek[i], o[k][i]);
                    ek[i] = a + b;
                    em[i] = a - b;
                    i += 1;
                }
            } else {
                em[..w].copy_from_slice(&ek[..w]);
            }
        }
        m *= 2;
    }
}

/// The inverse transform (8.6.4) in 64-bit sums, for extended precision
/// (coefficients wider than 16 bits): columns, clip to the transform range, rows.
fn transform_wide(d: &mut [i32], n: usize, dst: bool, log2_range: u32, bd_shift: i32) {
    let (lo, hi) = (-(1i64 << log2_range), (1i64 << log2_range) - 1);
    let step = 32 / n;
    let coef = |k: usize, i: usize| -> i64 { if dst { DST4[k][i] as i64 } else { dct_coef(k * step, i) as i64 } };
    let mut mid = vec![0i64; n * n];
    for x in 0..n {
        for y in 0..n {
            let s: i64 = (0..n).map(|j| d[j * n + x] as i64 * coef(j, y)).sum();
            mid[y * n + x] = ((s + 64) >> 7).clamp(lo, hi);
        }
    }
    for y in 0..n {
        for x in 0..n {
            let s: i64 = (0..n).map(|j| mid[y * n + j] * coef(j, x)).sum();
            d[y * n + x] = ((s + (1i64 << (bd_shift - 1))) >> bd_shift) as i32;
        }
    }
}

fn idst_1d(src: &[i32], stride: usize, out: &mut [i32]) {
    for (i, o) in out.iter_mut().enumerate().take(4) {
        let mut s = 0i64;
        for j in 0..4 {
            s += src[j * stride] as i64 * DST4[j][i] as i64;
        }
        *o = s as i32;
    }
}

/// Scaled coefficients (raster n x n) to residual samples (8.6.4.2), in place.
/// `dst` = the 4x4 DST (intra luma 4x4); `skip` = transform skip.
/// `log2_range` / `ext`: log2TransformRange and extended_precision_processing_flag.
pub fn inverse_transform(d: &mut [i32], log2n: u32, bit_depth: u32, log2_range: u32, ext: bool, dst: bool, skip: bool) {
    let n = 1usize << log2n;
    // bdShift (8-295) and tsShift (8-296).
    let bd_shift = (20 - bit_depth as i32).max(if ext { 11 } else { 0 });
    let rnd = 1i64 << (bd_shift - 1);
    if skip {
        let ts = 5 + log2n;
        for v in d.iter_mut().take(n * n) {
            *v = ((((*v as i64) << ts) + rnd) >> bd_shift) as i32;
        }
        return;
    }
    if log2_range > 15 {
        return transform_wide(d, n, dst, log2_range, bd_shift);
    }
    if !dst {
        return idct_fast(d, n, bd_shift);
    }
    // The 4x4 DST: columns first, clipped to 16 bits after the shift by 7.
    let mut tmp = [0i32; 16];
    let mut col = [0i32; 4];
    for x in 0..4 {
        idst_1d(&d[x..], 4, &mut col);
        for y in 0..4 {
            tmp[y * 4 + x] = ((col[y] as i64 + 64) >> 7).clamp(-32768, 32767) as i32;
        }
    }
    let mut row = [0i32; 4];
    for y in 0..4 {
        idst_1d(&tmp[y * 4..], 1, &mut row);
        for x in 0..4 {
            d[y * 4 + x] = ((row[x] as i64 + rnd) >> bd_shift) as i32;
        }
    }
}

// ---------------------------------------------------------------------------
// Stream reading: parameter sets and slice headers of a whole file (step 1).

/// Parameter sets seen so far.
#[derive(Default)]
pub struct ParamSets {
    pub sps: HashMap<u32, Sps>,
    pub pps: HashMap<u32, Pps>,
    /// Each PPS as it came (its SPS id, RBSP): parsed again when its SPS
    /// arrives or changes (a PPS may come before its SPS; tile spacing needs it).
    pps_raw: HashMap<u32, (u32, Vec<u8>)>,
}

impl ParamSets {
    /// Takes a parameter-set NAL (others are ignored); Err on a broken one.
    pub fn add(&mut self, nal: &[u8]) -> HResult<()> {
        let Some((t, _, _)) = nal_header(nal) else { return Err("bad NAL header".into()) };
        let d = rbsp(&nal[2..]);
        match t {
            nut::SPS => {
                let s = parse_sps(&d)?;
                let id = s.id;
                self.sps.insert(id, s);
                for (pid, (sid, raw)) in &self.pps_raw {
                    if *sid == id {
                        if let Ok(p) = parse_pps(raw, &self.sps) {
                            self.pps.insert(*pid, p);
                        }
                    }
                }
            }
            nut::PPS => {
                let mut r = BitReader::new(&d);
                let (id, sps_id) = (ue(&mut r), ue(&mut r));
                if id > 63 || sps_id > 15 {
                    return Err("bad pps id".into());
                }
                self.pps_raw.insert(id, (sps_id, d.clone()));
                if self.sps.contains_key(&sps_id) {
                    let p = parse_pps(&d, &self.sps)?;
                    self.pps.insert(p.id, p);
                } else {
                    // (Parsed once its SPS comes.)
                    self.pps.remove(&id);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn idct_avx2_matches_scalar_pass() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as i32
        };
        for log2 in 2..=5u32 {
            let n = 1usize << log2;
            for _ in 0..80 {
                let mut d = vec![0i32; n * n];
                for y in 0..(1 + rnd() as usize % n) {
                    for x in 0..(1 + rnd() as usize % n) {
                        d[y * n + x] = rnd() % 1024 - 512;
                    }
                }
                let mut a = d.clone();
                let mut b = d.clone();
                super::idct_fast_body(&mut a, n, 12);
                // SAFETY: AVX2 checked above.
                unsafe { super::idct_fast_avx2(&mut b, n, 12) };
                assert_eq!(a, b, "{n}x{n}");
            }
        }
    }

    #[test]
    fn butterfly_idct_matches_the_matrix_form() {
        let mut seed = 12345u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as i32
        };
        for log2 in 2..=5u32 {
            let n = 1usize << log2;
            for case in 0..200 {
                // Sparse and dense blocks, big and small values.
                let mut d = vec![0i32; n * n];
                let (rows, cols) = (1 + rnd() as usize % n, 1 + rnd() as usize % n);
                for y in 0..rows {
                    for x in 0..cols {
                        if case % 3 == 0 || rnd() % 4 == 0 {
                            d[y * n + x] = rnd() % if case % 2 == 0 { 65536 } else { 64 } - if case % 2 == 0 { 32768 } else { 32 };
                        }
                    }
                }
                let mut want = vec![0i32; n * n];
                let mut col = vec![0i32; n];
                for x in 0..n {
                    super::idct_1d(&d[x..], n, n, &mut col);
                    for y in 0..n {
                        want[y * n + x] = ((col[y] as i64 + 64) >> 7).clamp(-32768, 32767) as i32;
                    }
                }
                let tmp = want.clone();
                for y in 0..n {
                    super::idct_1d(&tmp[y * n..], 1, n, &mut col);
                    for x in 0..n {
                        want[y * n + x] = ((col[x] as i64 + (1 << 11)) >> 12) as i32;
                    }
                }
                super::idct_fast(&mut d, n, 12);
                assert_eq!(d, want, "{n}x{n} case {case}");
            }
        }
    }

    use super::*;

    #[test]
    fn dct_matrix_matches_the_spec_rows() {
        // 4-point (rows 0, 8, 16, 24 of the 32-point matrix, first 4 columns).
        let rows: Vec<Vec<i32>> = [0, 8, 16, 24].iter().map(|&k| (0..4).map(|n| dct_coef(k, n)).collect()).collect();
        assert_eq!(rows, vec![vec![64, 64, 64, 64], vec![83, 36, -36, -83], vec![64, -64, -64, 64], vec![36, -83, 83, -36]]);
        // 8-point odd row: 89 75 50 18 -18 -50 -75 -89.
        assert_eq!((0..8).map(|n| dct_coef(4, n)).collect::<Vec<_>>(), vec![89, 75, 50, 18, -18, -50, -75, -89]);
        // 32-point row 1 starts 90 90 88 85 and ends -85 -88 -90 -90.
        let r1: Vec<i32> = (0..32).map(|n| dct_coef(1, n)).collect();
        assert_eq!(&r1[..4], &[90, 90, 88, 85]);
        assert_eq!(&r1[28..], &[-85, -88, -90, -90]);
        // Rows are nearly orthogonal (exact HEVC property: |dot| small vs 64*64*32).
        for a in 0..32 {
            for b in 0..32 {
                let dot: i64 = (0..32).map(|n| dct_coef(a, n) as i64 * dct_coef(b, n) as i64).sum();
                if a == b {
                    assert!((dot - 131072).abs() < 400, "row {a}: {dot}");
                } else {
                    assert!(dot.abs() < 400, "rows {a},{b}: {dot}");
                }
            }
        }
    }

    #[test]
    fn dc_coefficient_gives_a_flat_residual() {
        // A lone DC level through dequant + inverse DCT gives a flat block.
        for log2n in 2..=5u32 {
            let n = 1 << log2n;
            let mut d = vec![0i32; n * n];
            d[0] = 10;
            dequant(&mut d, log2n, 22, 8, 15, &|_, _| 16);
            inverse_transform(&mut d, log2n, 8, 15, false, false, false);
            assert!(d.iter().all(|&v| v == d[0]), "size {n}");
            assert!(d[0] > 0);
        }
    }

    #[test]
    fn scans_cover_every_position() {
        assert_eq!(diag_scan(4)[..6], [(0, 0), (0, 1), (1, 0), (0, 2), (1, 1), (2, 0)]);
        for idx in 0..3 {
            let mut s = scan(8, idx);
            s.sort();
            s.dedup();
            assert_eq!(s.len(), 64);
        }
    }

    #[test]
    fn context_init_follows_the_formula() {
        // initValue 154: slope 9, offset 10 -> m 0, n 64 -> state 0, MPS 1 at any QP.
        assert_eq!(init_state(154, 0), (0, 1));
        assert_eq!(init_state(154, 51), (0, 1));
        // initValue 139 (slope 8, offset 11: m -5, n 72) at QP 26: pre = (-130 >> 4) + 72 = 63 -> state 0, MPS 0.
        assert_eq!(init_state(139, 26), (0, 0));
        assert_eq!(NUM_CTX, 173);
    }

    #[test]
    fn st_rps_inter_prediction() {
        // Set 0: -1 (used), -3 (used). Set 1 predicted with deltaRps -1, all used.
        let s0 = StRps { s0: vec![(-1, true), (-3, true)], s1: vec![] };
        // Bits: inter=1, sign=1, abs_delta_rps_minus1=0 ('1'), then used flags 1,1,1.
        let bits = [0b1111_1100u8, 0];
        let mut r = BitReader::new(&bits);
        let s1 = parse_st_rps(&mut r, 1, &[s0], false).unwrap();
        assert_eq!(s1.s0, vec![(-1, true), (-2, true), (-4, true)]);
        assert!(s1.s1.is_empty());
    }

    /// TIEPHOID_HEVC_FILE=<mp4/mkv>: every parameter set and slice header of a real stream parses.
    #[test]
    fn real_stream_headers() {
        let Ok(f) = std::env::var("TIEPHOID_HEVC_FILE") else { return };
        let mut dmx = crate::media::open(std::path::Path::new(&f)).unwrap();
        let st = dmx.info().video().unwrap().clone();
        let (nal_len, nals) = parse_hvcc(&st.extradata).unwrap();
        let mut ps = ParamSets::default();
        for n in &nals {
            ps.add(n).unwrap();
        }
        let sps = ps.sps.values().next().unwrap().clone();
        eprintln!(
            "SPS {}x{} ctb {} min cb {} tb {}..{} sao {} amp {} rps {} sis {}",
            sps.width,
            sps.height,
            sps.ctb_size(),
            1 << sps.log2_min_cb,
            1 << sps.log2_min_tb,
            1 << sps.log2_max_tb,
            sps.sao,
            sps.amp,
            sps.st_rps.len(),
            sps.strong_intra_smoothing
        );
        let pps = ps.pps.values().next().unwrap();
        eprintln!("PPS qp {} sdh {} wpp {} tiles {} cuqpd {:?} tskip {}", pps.init_qp, pps.sign_data_hiding, pps.entropy_coding_sync, pps.tiles, pps.cu_qp_delta_depth, pps.transform_skip);
        let (mut slices, mut prev_poc, mut prev) = (0, 0, None::<SliceHeader>);
        let mut types = [0; 3];
        while let Some(p) = dmx.next_packet().unwrap() {
            if p.stream != st.index {
                continue;
            }
            for nal in split_nals(&p.data, nal_len) {
                let (t, _, tid) = nal_header(nal).unwrap();
                if t >= 32 {
                    ps.add(nal).unwrap();
                    continue;
                }
                let d = rbsp(&nal[2..]);
                let sh = parse_slice_header(&d, t, &ps.sps, &ps.pps, prev.as_ref()).unwrap();
                let poc = pic_order_cnt(&sh, sps.log2_max_poc_lsb, prev_poc);
                if tid == 0 && !matches!(t, 0 | 2 | 4 | 6 | 8 | 10 | 12 | 14) {
                    prev_poc = poc;
                }
                types[sh.slice_type as usize] += 1;
                slices += 1;
                // The first slice data byte is the CABAC start: never the alignment.
                assert!(sh.data_offset < d.len());
                prev = Some(sh);
            }
        }
        eprintln!("{slices} slices: {} B, {} P, {} I", types[0], types[1], types[2]);
        assert!(slices > 0);
    }
}
