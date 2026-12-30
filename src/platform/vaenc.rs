// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Encoding on the graphics card (Linux, VA-API): H.264, HEVC and AV1. Each
//! picture is copied to the card with a description of it (this file) and the
//! stream's headers (`media::enc_headers`); the coded pictures come back as
//! MP4 samples.
//!
//! Drivers differ in who writes the headers: some use the ones given, some
//! write their own. So the parameter sets are taken from what comes back, and
//! ours are used only when none do.
//!
//! The structures are the VA-API headers' published interface (va.h,
//! va_enc_h264.h, va_enc_hevc.h, va_enc_av1.h).

use super::hwenc::VideoCodec;
use super::vaapi::{self, bytes_of, Encoding};
use crate::media::enc_headers::{self as hd, Av1Tools, HevcTools, Shape};
use std::collections::VecDeque;
use std::mem::{size_of, zeroed};

/// Pictures on their way at once: the card works on some while the next are made.
const INPUTS: usize = 4;
const NONE: u32 = u32::MAX;

const RC_CBR: u32 = 2;
const RC_VBR: u32 = 4;
const RC_CQP: u32 = 0x10;
/// Packed headers: sequence, picture, slice (as attribute bits; their types are 1, 2, 3).
const PACK_SEQUENCE: u32 = 1;
const PACK_PICTURE: u32 = 2;
const PACK_SLICE: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureH264 {
    id: u32,
    frame_idx: u32,
    flags: u32,
    top_poc: i32,
    bottom_poc: i32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SeqH264 {
    id: u8,
    level_idc: u8,
    intra_period: u32,
    intra_idr_period: u32,
    ip_period: u32,
    bits_per_second: u32,
    max_num_ref_frames: u32,
    width_mbs: u16,
    height_mbs: u16,
    seq_fields: u32,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    num_ref_frames_in_cycle: u8,
    offset_for_non_ref_pic: i32,
    offset_for_top_to_bottom_field: i32,
    offset_for_ref_frame: [i32; 256],
    cropping: u8,
    /// Left, right, top, bottom.
    crop: [u32; 4],
    vui_present: u8,
    vui_fields: u32,
    aspect_ratio_idc: u8,
    sar_width: u32,
    sar_height: u32,
    num_units_in_tick: u32,
    time_scale: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PicH264 {
    current: PictureH264,
    references: [PictureH264; 16],
    coded_buf: u32,
    pps_id: u8,
    sps_id: u8,
    last_picture: u8,
    frame_num: u16,
    pic_init_qp: u8,
    num_ref_idx_l0_minus1: u8,
    num_ref_idx_l1_minus1: u8,
    chroma_qp_index_offset: i8,
    second_chroma_qp_index_offset: i8,
    pic_fields: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SliceH264 {
    macroblock_address: u32,
    num_macroblocks: u32,
    macroblock_info: u32,
    slice_type: u8,
    pps_id: u8,
    idr_pic_id: u16,
    poc_lsb: u16,
    delta_poc_bottom: i32,
    delta_poc: [i32; 2],
    direct_spatial: u8,
    num_ref_idx_override: u8,
    num_ref_idx_l0_minus1: u8,
    num_ref_idx_l1_minus1: u8,
    list0: [PictureH264; 32],
    list1: [PictureH264; 32],
    luma_log2_denom: u8,
    chroma_log2_denom: u8,
    /// The weights of list 0 and list 1 (not used): flag, 32 weights, 32
    /// offsets, flag, 32 x 2 weights, 32 x 2 offsets.
    weights: [Weights; 2],
    cabac_init_idc: u8,
    slice_qp_delta: i8,
    disable_deblocking: u8,
    alpha_offset_div2: i8,
    beta_offset_div2: i8,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Weights {
    luma_flag: u8,
    luma: [i16; 64],
    chroma_flag: u8,
    chroma: [i16; 128],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureHevc {
    id: u32,
    poc: i32,
    flags: u32,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SeqHevc {
    profile_idc: u8,
    level_idc: u8,
    tier: u8,
    intra_period: u32,
    intra_idr_period: u32,
    ip_period: u32,
    bits_per_second: u32,
    width: u16,
    height: u16,
    seq_fields: u32,
    log2_min_cb_minus3: u8,
    log2_diff_cb: u8,
    log2_min_tb_minus2: u8,
    log2_diff_tb: u8,
    depth_inter: u8,
    depth_intra: u8,
    pcm: [u32; 4],
    vui_present: u8,
    vui_fields: u32,
    aspect_ratio_idc: u8,
    sar_width: u32,
    sar_height: u32,
    num_units_in_tick: u32,
    time_scale: u32,
    min_spatial_segmentation: u16,
    max_bytes_per_pic_denom: u8,
    max_bits_per_min_cu_denom: u8,
    scc_fields: u32,
    reserved: [u32; 7],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PicHevc {
    current: PictureHevc,
    references: [PictureHevc; 15],
    coded_buf: u32,
    collocated_ref: u8,
    last_picture: u8,
    pic_init_qp: u8,
    diff_cu_qp_delta_depth: u8,
    cb_qp_offset: i8,
    cr_qp_offset: i8,
    tile_columns_minus1: u8,
    tile_rows_minus1: u8,
    column_width_minus1: [u8; 19],
    row_height_minus1: [u8; 21],
    log2_parallel_merge_minus2: u8,
    ctu_max_bitsize: u8,
    num_ref_idx_l0_minus1: u8,
    num_ref_idx_l1_minus1: u8,
    pps_id: u8,
    nal_unit_type: u8,
    pic_fields: u32,
    hierarchical_level_plus1: u8,
    reserved_byte: u8,
    scc_fields: u16,
    reserved: [u32; 15],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SliceHevc {
    address: u32,
    num_ctu: u32,
    slice_type: u8,
    pps_id: u8,
    num_ref_idx_l0_minus1: u8,
    num_ref_idx_l1_minus1: u8,
    list0: [PictureHevc; 15],
    list1: [PictureHevc; 15],
    luma_log2_denom: u8,
    delta_chroma_log2_denom: i8,
    weights: [[i8; 90]; 2],
    max_num_merge_cand: u8,
    slice_qp_delta: i8,
    cb_qp_offset: i8,
    cr_qp_offset: i8,
    beta_offset_div2: i8,
    tc_offset_div2: i8,
    slice_fields: u32,
    pred_weight_bit_offset: u32,
    pred_weight_bit_length: u32,
    reserved: [u32; 6],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SeqAv1 {
    profile: u8,
    level_idx: u8,
    tier: u8,
    reserved8: u8,
    intra_period: u32,
    ip_period: u32,
    bits_per_second: u32,
    seq_fields: u32,
    order_hint_bits_minus1: u8,
    reserved: [u32; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SegmentsAv1 {
    flags: u8,
    number: u8,
    data: [[i16; 8]; 8],
    mask: [u8; 8],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct WarpAv1 {
    kind: i32,
    matrix: [i32; 8],
    invalid: u8,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PicAv1 {
    width_minus1: u16,
    height_minus1: u16,
    rebuilt: u32,
    coded_buf: u32,
    references: [u32; 8],
    ref_frame_idx: [u8; 7],
    reserved8: u8,
    primary_ref_frame: u8,
    order_hint: u8,
    reserved16: u16,
    ref_ctrl_l0: u32,
    ref_ctrl_l1: u32,
    picture_flags: u32,
    seg_id_block_size: u8,
    num_tile_groups_minus1: u8,
    temporal_id: u8,
    filter_level: [u8; 2],
    filter_level_u: u8,
    filter_level_v: u8,
    loop_filter_flags: u8,
    superres_denominator: u8,
    interpolation_filter: u8,
    ref_deltas: [i8; 8],
    mode_deltas: [i8; 2],
    base_qindex: u8,
    qindex_deltas: [i8; 5],
    min_base_qindex: u8,
    max_base_qindex: u8,
    qmatrix_flags: u16,
    reserved16b: u16,
    mode_control_flags: u32,
    segments: SegmentsAv1,
    tile_cols: u8,
    tile_rows: u8,
    reserved16c: u16,
    width_in_sbs_minus1: [u16; 63],
    height_in_sbs_minus1: [u16; 63],
    context_update_tile_id: u16,
    cdef_damping_minus3: u8,
    cdef_bits: u8,
    cdef_y: [u8; 8],
    cdef_uv: [u8; 8],
    restoration_flags: u16,
    warps: [WarpAv1; 7],
    bit_offset_qindex: u32,
    bit_offset_segmentation: u32,
    bit_offset_loop_filter: u32,
    bit_offset_cdef: u32,
    size_in_bits_cdef: u32,
    byte_offset_obu_size: u32,
    size_in_bits_header: u32,
    tile_group_obu: u8,
    skip_frames: u8,
    reserved16d: u16,
    skip_frames_reduced_size: i32,
    reserved: [u32; 16],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TileGroupAv1 {
    start: u8,
    end: u8,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PackedHeader {
    kind: u32,
    bit_length: u32,
    has_emulation_bytes: u8,
    reserved: [u32; 4],
}

/// VAEncMiscParameterRateControl behind its type.
#[repr(C)]
#[derive(Clone, Copy)]
struct RateControl {
    kind: u32,
    bits_per_second: u32,
    target_percentage: u32,
    window_size: u32,
    initial_qp: u32,
    min_qp: u32,
    basic_unit_size: u32,
    flags: u32,
    icq_quality: u32,
    max_qp: u32,
    quality_factor: u32,
    target_frame_size: u32,
    reserved: [u32; 4],
}

// The sizes a C compiler gives for the headers' own structures (checked with one).
const _: () = {
    assert!(size_of::<SeqH264>() == H264_SIZES[0] && size_of::<PicH264>() == H264_SIZES[1] && size_of::<SliceH264>() == H264_SIZES[2]);
    assert!(size_of::<SeqHevc>() == HEVC_SIZES[0] && size_of::<PicHevc>() == HEVC_SIZES[1] && size_of::<SliceHevc>() == HEVC_SIZES[2]);
    assert!(size_of::<SeqAv1>() == AV1_SIZES[0] && size_of::<PicAv1>() == AV1_SIZES[1] && size_of::<TileGroupAv1>() == AV1_SIZES[2]);
    assert!(size_of::<PackedHeader>() == 28 && size_of::<RateControl>() == 64);
};
const H264_SIZES: [usize; 3] = [1132, 648, 3140];
const HEVC_SIZES: [usize; 3] = [116, 576, 1076];
const AV1_SIZES: [usize; 3] = [88, 1032, 20];

/// What a format needs beyond the picture's shape.
enum Tools {
    H264,
    Hevc(HevcTools),
    Av1(Av1Tools),
}

/// One coded picture: an MP4 sample.
pub struct Coded {
    pub data: Vec<u8>,
    pub key: bool,
}

pub struct Encoder {
    shape: Shape,
    tools: Tools,
    card: Encoding,
    bitrate: u32,
    rate_control: u32,
    /// The headers the driver takes from us (`PACK_` bits).
    packed: u32,
    /// Pictures from one key picture to the next.
    gop: u32,
    /// The next picture: its place after its key picture, the key pictures so
    /// far, and its input on the card.
    n: u32,
    gops: u32,
    slot: usize,
    /// Pictures on the card, first in first out.
    waiting: VecDeque<(usize, bool)>,
    /// The parameter sets in the first key picture.
    params: Vec<Vec<u8>>,
}

/// A 2-bit "tool" field of an attribute: whether to use it (3 and 2: the card
/// demands it; 1: it can).
fn tool(v: u32, at: u32, wanted: bool) -> bool {
    match v >> at & 3 {
        0 => false,
        1 => wanted,
        _ => true,
    }
}

impl Encoder {
    pub fn new(codec: VideoCodec, width: usize, height: usize, (fps_num, fps_den): (u32, u32), bitrate: u32) -> Result<Encoder, String> {
        if !width.is_multiple_of(2) || !height.is_multiple_of(2) || width == 0 || height == 0 {
            return Err("the graphics card encodes even picture sizes only".into());
        }
        let mut card = Encoding::find(match codec {
            VideoCodec::H264 => vaapi::H264_HIGH,
            VideoCodec::Hevc => vaapi::HEVC_MAIN,
            VideoCodec::Av1 => vaapi::AV1_PROFILE0,
        })?;
        let (mw, mh) = (card.attribute(vaapi::ATTR_MAX_WIDTH), card.attribute(vaapi::ATTR_MAX_HEIGHT));
        if mw.is_some_and(|m| m > 0 && width > m as usize) || mh.is_some_and(|m| m > 0 && height > m as usize) {
            return Err(format!("the graphics card encodes {} up to {} x {}", codec.label(), mw.unwrap_or(0), mh.unwrap_or(0)));
        }
        // The bit rate asked for on average, half as much again where a picture needs it.
        let modes = card.attribute(vaapi::ATTR_RATE_CONTROL).unwrap_or(RC_CQP);
        let rate_control = [RC_VBR, RC_CBR, RC_CQP].into_iter().find(|m| modes & m != 0).ok_or("the graphics card's encoder keeps no bit rate")?;
        let peak = if rate_control == RC_VBR { bitrate.saturating_add(bitrate / 2) } else { bitrate };
        let shape = Shape { width, height, fps_num: fps_num.max(1), fps_den: fps_den.max(1), peak };
        let wanted = match codec {
            VideoCodec::Av1 => PACK_SEQUENCE | PACK_PICTURE,
            _ => PACK_SEQUENCE | PACK_PICTURE | PACK_SLICE,
        };
        let packed = card.attribute(vaapi::ATTR_PACKED_HEADERS).unwrap_or(0) & wanted;
        let tools = match codec {
            VideoCodec::H264 => Tools::H264,
            VideoCodec::Hevc => Tools::Hevc(hevc_tools(&card, rate_control)),
            VideoCodec::Av1 => Tools::Av1(av1_tools(&card)),
        };
        // (AV1 has no cropping: its pictures are the size given.)
        let size = if codec == VideoCodec::Av1 { (width, height) } else { shape.padded() };
        card.start(size, rate_control, packed, INPUTS, 2)?;
        let gop = (shape.fps_num as f64 / shape.fps_den as f64 * 2.0).round().clamp(1.0, 250.0) as u32;
        // (AV1's order hints and HEVC's picture numbers count to 127 / 255 within a run.)
        let gop = if codec == VideoCodec::Av1 { gop.min(120) } else { gop };
        Ok(Encoder { shape, tools, card, bitrate, rate_control, packed, gop, n: 0, gops: 0, slot: 0, waiting: VecDeque::new(), params: Vec::new() })
    }

    /// One picture (I420, tightly packed); the coded pictures that are ready, in order.
    pub fn push(&mut self, y: &[u8], u: &[u8], v: &[u8]) -> Result<Option<Coded>, String> {
        let done = if self.waiting.len() == INPUTS { self.next()? } else { None };
        let (slot, key) = (self.slot, self.n == 0);
        self.card.load(slot, (self.shape.width, self.shape.height), y, u, v)?;
        let params = match &self.tools {
            Tools::H264 => self.h264(),
            Tools::Hevc(t) => self.hevc(t),
            Tools::Av1(t) => self.av1(t),
        };
        self.card.encode(slot, &params)?;
        self.waiting.push_back((slot, key));
        self.slot = (slot + 1) % INPUTS;
        self.n += 1;
        if self.n == self.gop {
            self.n = 0;
            self.gops += 1;
        }
        Ok(done)
    }

    /// The oldest picture still on the card; None when there is none.
    pub fn next(&mut self) -> Result<Option<Coded>, String> {
        let Some((slot, key)) = self.waiting.pop_front() else { return Ok(None) };
        let raw = self.card.read(slot)?;
        let s = match self.tools {
            Tools::H264 => hd::nal_sample(&raw, false),
            Tools::Hevc(_) => hd::nal_sample(&raw, true),
            Tools::Av1(_) => hd::av1_sample(&raw)?,
        };
        if s.data.is_empty() {
            return Err("the graphics card gave no coded picture".into());
        }
        if key && self.params.is_empty() {
            self.params = s.params;
        }
        let mut data = s.data;
        // (Every key picture carries the sequence header: the driver's, which
        // some write into the first one only, or ours.)
        if let (true, Tools::Av1(t)) = (key && data[0] >> 3 & 15 != 1, &self.tools) {
            let mut whole = self.params.first().cloned().unwrap_or_else(|| hd::av1_sequence(&self.shape, t));
            whole.append(&mut data);
            data = whole;
        }
        Ok(Some(Coded { data, key }))
    }

    /// The MP4 configuration record, once the first picture is out: the
    /// driver's parameter sets, or ours where it gave none.
    pub fn config(&self) -> Result<Vec<u8>, String> {
        let s = &self.shape;
        let find = |kind: u8, hevc: bool| self.params.iter().find(|p| if hevc { p[0] >> 1 & 63 == kind } else { p[0] & 31 == kind }).cloned();
        Ok(match &self.tools {
            Tools::H264 => {
                let (sps, pps) = (find(7, false).unwrap_or_else(|| hd::h264_sps(s)[4..].to_vec()), find(8, false).unwrap_or_else(|| hd::h264_pps()[4..].to_vec()));
                crate::media::ts::avcc(&sps, &pps)
            }
            Tools::Hevc(t) => {
                let vps = find(32, true).unwrap_or_else(|| hd::hevc_vps(s)[4..].to_vec());
                let sps = find(33, true).unwrap_or_else(|| hd::hevc_sps(s, t)[4..].to_vec());
                let pps = find(34, true).unwrap_or_else(|| hd::hevc_pps(t)[4..].to_vec());
                crate::media::ts::hvcc(&vps, &sps, &pps).ok_or("the graphics card's HEVC headers can't be read")?
            }
            Tools::Av1(t) => {
                let seq = self.params.first().cloned().unwrap_or_else(|| hd::av1_sequence(s, t));
                hd::av1c(&seq, hd::av1_level(s))
            }
        })
    }

    /// The bit rate, frame rate and buffer, as every key picture says them.
    fn rate(&self, out: &mut Vec<(i32, Vec<u8>)>) {
        let s = &self.shape;
        // Frames a second as a fraction of 16-bit numbers.
        let fps = if s.fps_num <= 0xFFFF && s.fps_den <= 0xFFFF { s.fps_num | s.fps_den << 16 } else { (s.fps_num as f64 / s.fps_den as f64).round() as u32 | 1 << 16 };
        if self.rate_control != RC_CQP {
            let rc = RateControl {
                kind: 1,
                bits_per_second: s.peak,
                target_percentage: (self.bitrate as f64 * 100.0 / s.peak.max(1) as f64).round() as u32,
                window_size: 1000,
                initial_qp: 0,
                min_qp: 0,
                basic_unit_size: 0,
                flags: 0,
                icq_quality: 0,
                max_qp: 0,
                quality_factor: 0,
                target_frame_size: 0,
                reserved: [0; 4],
            };
            out.push((vaapi::ENC_MISC, bytes_of(&rc).to_vec()));
            // A second's worth of buffer, three quarters full to begin with.
            let hrd: [u32; 7] = [5, s.peak / 4 * 3, s.peak, 0, 0, 0, 0];
            out.push((vaapi::ENC_MISC, bytes_of(&hrd).to_vec()));
        }
        let rate: [u32; 7] = [0, fps, 0, 0, 0, 0, 0];
        out.push((vaapi::ENC_MISC, bytes_of(&rate).to_vec()));
    }

    /// A header we wrote, if the driver takes that kind.
    fn pack(&self, out: &mut Vec<(i32, Vec<u8>)>, kind: u32, data: Vec<u8>, bits: usize) {
        if self.packed & 1 << (kind - 1) == 0 {
            return;
        }
        let p = PackedHeader { kind, bit_length: bits as u32, has_emulation_bytes: 1, reserved: [0; 4] };
        out.push((vaapi::ENC_PACKED_PARAMS, bytes_of(&p).to_vec()));
        out.push((vaapi::ENC_PACKED_DATA, data));
    }

    fn h264(&self) -> Vec<(i32, Vec<u8>)> {
        let (s, n) = (&self.shape, self.n);
        let (pw, ph) = s.padded();
        let (mbw, mbh) = (pw / 16, ph / 16);
        let mut out = Vec::new();
        // SAFETY (each `zeroed` below): structures of plain numbers.
        if n == 0 {
            let mut q: SeqH264 = unsafe { zeroed() };
            q.level_idc = hd::h264_level(s);
            (q.intra_period, q.intra_idr_period, q.ip_period) = (self.gop, self.gop, 1);
            q.bits_per_second = self.bitrate;
            q.max_num_ref_frames = 1;
            (q.width_mbs, q.height_mbs) = (mbw as u16, mbh as u16);
            // 4:2:0, frames only, 8x8 direct inference, the counters' sizes.
            q.seq_fields = 1 | 1 << 2 | 1 << 5 | (hd::H264_FRAME_NUM_BITS - 4) << 6 | (hd::H264_POC_BITS - 4) << 12;
            let (cr, cb) = ((pw - s.width) as u32, (ph - s.height) as u32);
            q.cropping = (cr > 0 || cb > 0) as u8;
            q.crop = [0, cr / 2, 0, cb / 2];
            q.vui_present = 1;
            q.vui_fields = 1 << 1 | 1 << 13; // timing, at a fixed rate
            (q.num_units_in_tick, q.time_scale) = (s.fps_den, s.fps_num.saturating_mul(2));
            out.push((vaapi::ENC_SEQUENCE, bytes_of(&q).to_vec()));
            self.rate(&mut out);
        }
        let none = PictureH264 { id: NONE, frame_idx: 0, flags: 1 /* invalid */, top_poc: 0, bottom_poc: 0, reserved: [0; 4] };
        let picture = |n: u32| PictureH264 { id: self.card.kept(n as usize & 1), frame_idx: n, flags: 8 /* short-term reference */, top_poc: n as i32 * 2, bottom_poc: n as i32 * 2, reserved: [0; 4] };
        let before = if n > 0 { picture(n - 1) } else { none };
        // SAFETY: a structure of plain numbers.
        let mut p: PicH264 = unsafe { zeroed() };
        p.current = PictureH264 { flags: 0, ..picture(n) };
        p.references = [none; 16];
        p.references[0] = before;
        p.coded_buf = self.card.coded(self.slot);
        p.frame_num = n as u16;
        p.pic_init_qp = 26;
        // Key picture, kept, CABAC, 8x8 transform, deblocking control.
        p.pic_fields = (n == 0) as u32 | 1 << 1 | 1 << 3 | 1 << 8 | 1 << 9;
        out.push((vaapi::ENC_PICTURE, bytes_of(&p).to_vec()));
        if n == 0 {
            // (Both in one: drivers take the pair as the sequence's header.)
            let (sps, pps) = (hd::h264_sps(s), hd::h264_pps());
            let both = [sps, pps].concat();
            let bits = both.len() * 8;
            self.pack(&mut out, 1, both, bits);
        }
        let (header, bits) = hd::h264_slice(n, self.gops);
        self.pack(&mut out, 3, header, bits);
        // SAFETY: a structure of plain numbers.
        let mut l: SliceH264 = unsafe { zeroed() };
        l.num_macroblocks = (mbw * mbh) as u32;
        l.macroblock_info = NONE;
        l.slice_type = if n == 0 { 2 } else { 0 };
        l.idr_pic_id = (self.gops & 1) as u16;
        l.poc_lsb = (n * 2) as u16;
        l.direct_spatial = 1;
        (l.list0, l.list1) = ([none; 32], [none; 32]);
        l.list0[0] = before;
        out.push((vaapi::ENC_SLICE, bytes_of(&l).to_vec()));
        out
    }

    fn hevc(&self, t: &HevcTools) -> Vec<(i32, Vec<u8>)> {
        let (s, n) = (&self.shape, self.n);
        let key = n == 0;
        let (pw, ph) = s.padded();
        let mut out = Vec::new();
        if key {
            // SAFETY: a structure of plain numbers.
            let mut q: SeqHevc = unsafe { zeroed() };
            (q.profile_idc, q.level_idc) = (1, hd::hevc_level(s));
            (q.intra_period, q.intra_idr_period, q.ip_period) = (self.gop, self.gop, 1);
            q.bits_per_second = self.bitrate;
            (q.width, q.height) = (pw as u16, ph as u16);
            q.seq_fields = 1 | (t.amp as u32) << 11 | (t.sao as u32) << 12 | (t.low_delay_b as u32) << 16;
            q.log2_min_cb_minus3 = (t.min_cb - 3) as u8;
            q.log2_diff_cb = (t.ctb - t.min_cb) as u8;
            q.log2_min_tb_minus2 = (t.min_tb - 2) as u8;
            q.log2_diff_tb = (t.max_tb - t.min_tb) as u8;
            (q.depth_inter, q.depth_intra) = (t.depth_inter as u8, t.depth_intra as u8);
            q.vui_present = 1;
            q.vui_fields = 1 << 3; // timing
            (q.num_units_in_tick, q.time_scale) = (s.fps_den, s.fps_num);
            out.push((vaapi::ENC_SEQUENCE, bytes_of(&q).to_vec()));
            self.rate(&mut out);
        }
        let none = PictureHevc { id: NONE, poc: 0, flags: 1 /* invalid */, reserved: [0; 4] };
        let picture = |n: u32, flags: u32| PictureHevc { id: self.card.kept(n as usize & 1), poc: n as i32, flags, reserved: [0; 4] };
        let before = if key { none } else { picture(n - 1, 0x10 /* a current one, before */) };
        // SAFETY: a structure of plain numbers.
        let mut p: PicHevc = unsafe { zeroed() };
        p.current = picture(n, 0);
        p.references = [none; 15];
        p.references[0] = before;
        p.coded_buf = self.card.coded(self.slot);
        p.collocated_ref = 0xFF;
        p.pic_init_qp = 26;
        p.nal_unit_type = if key { 19 } else { 1 };
        // Key picture; intra / P (also where its slice is a B one predicted
        // from before only); kept; tools; filtering across slices.
        let kind = if key { 1 } else { 2 };
        p.pic_fields = key as u32 | kind << 1 | 1 << 4 | (t.transform_skip as u32) << 8 | (t.cu_qp_delta as u32) << 9 | 1 << 16;
        out.push((vaapi::ENC_PICTURE, bytes_of(&p).to_vec()));
        if key {
            let all = [hd::hevc_vps(s), hd::hevc_sps(s, t), hd::hevc_pps(t)].concat();
            let bits = all.len() * 8;
            self.pack(&mut out, 1, all, bits);
        }
        let (header, bits) = hd::hevc_slice(n, t);
        self.pack(&mut out, 3, header, bits);
        // SAFETY: a structure of plain numbers.
        let mut l: SliceHevc = unsafe { zeroed() };
        l.num_ctu = (pw.div_ceil(1 << t.ctb) * ph.div_ceil(1 << t.ctb)) as u32;
        l.slice_type = if key { 2 } else { !t.low_delay_b as u8 };
        (l.list0, l.list1) = ([none; 15], [none; 15]);
        l.list0[0] = before;
        if t.low_delay_b {
            l.list1[0] = before;
        }
        l.max_num_merge_cand = 5;
        // The only slice, sample adaptive offset, filtering across slices, collocated from list 0.
        l.slice_fields = 1 | (t.sao as u32) << 5 | (t.sao as u32) << 6 | 1 << 12 | 1 << 13;
        out.push((vaapi::ENC_SLICE, bytes_of(&l).to_vec()));
        out
    }

    fn av1(&self, t: &Av1Tools) -> Vec<(i32, Vec<u8>)> {
        let (s, n) = (&self.shape, self.n);
        let key = n == 0;
        let mut out = Vec::new();
        if key {
            // SAFETY: a structure of plain numbers.
            let mut q: SeqAv1 = unsafe { zeroed() };
            q.level_idx = hd::av1_level(s);
            (q.intra_period, q.ip_period) = (self.gop, 1);
            q.bits_per_second = self.bitrate;
            q.seq_fields = (t.sb128 as u32) << 1 | 1 << 8 /* order hints */ | (t.cdef as u32) << 12;
            q.order_hint_bits_minus1 = hd::AV1_ORDER_BITS as u8 - 1;
            out.push((vaapi::ENC_SEQUENCE, bytes_of(&q).to_vec()));
            self.rate(&mut out);
        }
        let (header, at) = hd::av1_frame(n, s, t);
        // SAFETY: a structure of plain numbers.
        let mut p: PicAv1 = unsafe { zeroed() };
        (p.width_minus1, p.height_minus1) = (s.width as u16 - 1, s.height as u16 - 1);
        p.rebuilt = self.card.kept(n as usize & 1);
        p.coded_buf = self.card.coded(self.slot);
        p.references = [NONE; 8];
        p.primary_ref_frame = 7; // none
        if !key {
            let from = (n - 1) as usize & 1;
            p.references[from] = self.card.kept(from);
            p.ref_frame_idx = [from as u8; 7];
            p.primary_ref_frame = 0;
            p.ref_ctrl_l0 = 1; // LAST, the picture before
        }
        p.order_hint = n as u8;
        p.picture_flags = if key { 1 << 2 /* error resilient */ } else { 1 /* inter */ };
        p.filter_level = [hd::AV1_FILTER; 2];
        (p.filter_level_u, p.filter_level_v) = (hd::AV1_FILTER, hd::AV1_FILTER);
        p.superres_denominator = 8;
        p.ref_deltas = [1, 0, 0, 0, -1, 0, -1, -1];
        p.base_qindex = hd::AV1_Q;
        (p.min_base_qindex, p.max_base_qindex) = (1, 255);
        p.mode_control_flags = if t.tx_select { 2 } else { 1 } << 7;
        let (cols, rows) = hd::av1_tiles(s, t.sb128);
        (p.tile_cols, p.tile_rows) = (cols.len() as u8, rows.len() as u8);
        for (d, v) in p.width_in_sbs_minus1.iter_mut().zip(&cols).chain(p.height_in_sbs_minus1.iter_mut().zip(&rows)) {
            *d = *v as u16 - 1;
        }
        if t.cdef {
            (p.cdef_y[0], p.cdef_uv[0]) = (hd::AV1_CDEF, hd::AV1_CDEF);
        }
        if self.rate_control != RC_CQP {
            (p.bit_offset_qindex, p.bit_offset_segmentation, p.bit_offset_loop_filter) = (at.qindex, at.segmentation, at.loop_filter);
            (p.bit_offset_cdef, p.size_in_bits_cdef) = (at.cdef, at.cdef_bits);
            (p.byte_offset_obu_size, p.size_in_bits_header) = (at.size_byte, at.bits);
        }
        p.tile_group_obu = 1 << 1; // with its size
        out.push((vaapi::ENC_PICTURE, bytes_of(&p).to_vec()));
        if key {
            let q = hd::av1_sequence(s, t);
            let bits = q.len() * 8;
            self.pack(&mut out, 1, q, bits);
        }
        self.pack(&mut out, 2, header, at.bits as usize);
        let g = TileGroupAv1 { start: 0, end: (cols.len() * rows.len() - 1) as u8, reserved: [0; 4] };
        out.push((vaapi::ENC_SLICE, bytes_of(&g).to_vec()));
        out
    }
}

/// The HEVC tools the card says it uses (its attributes), or a common set
/// where it doesn't say.
fn hevc_tools(card: &Encoding, rate_control: u32) -> HevcTools {
    let mut t = HevcTools { ctb: 5, min_cb: 3, min_tb: 2, max_tb: 5, depth_inter: 3, depth_intra: 3, amp: true, sao: false, transform_skip: false, cu_qp_delta: rate_control != RC_CQP, low_delay_b: false };
    if let Some(v) = card.attribute(vaapi::ATTR_HEVC_FEATURES) {
        (t.amp, t.sao, t.transform_skip, t.cu_qp_delta) = (tool(v, 4, true), tool(v, 6, true), tool(v, 20, true), tool(v, 22, t.cu_qp_delta));
    }
    if let Some(v) = card.attribute(vaapi::ATTR_HEVC_BLOCKS) {
        let f = |at: u32| v >> at & 3;
        (t.ctb, t.min_cb, t.max_tb, t.min_tb) = (f(0) + 3, f(4) + 3, f(6) + 2, f(8) + 2);
        (t.depth_inter, t.depth_intra) = (f(10), f(14));
    }
    // (4: pictures predicted from one side only aren't allowed.)
    t.low_delay_b = card.attribute(vaapi::ATTR_DIRECTIONS).is_some_and(|v| v & 4 != 0);
    t
}

fn av1_tools(card: &Encoding) -> Av1Tools {
    let v = card.attribute(vaapi::ATTR_AV1).unwrap_or(0);
    let ext = card.attribute(vaapi::ATTR_AV1_EXT2).unwrap_or(0b100_1111);
    Av1Tools { sb128: tool(v, 0, false), cdef: true, tx_select: ext >> 4 & 4 != 0, tile_size_bytes: (ext & 3) + 1, obu_size_bytes: (ext >> 2 & 3) as usize + 1 }
}
