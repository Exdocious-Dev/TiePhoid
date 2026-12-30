// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The headers of a video a graphics card encodes (Linux, `platform::vaenc`):
//! the card codes the blocks, the program says what the stream is and what
//! each picture is. Written from the published specifications (H.264 clause 7,
//! H.265 clause 7, AV1 clause 5).
//!
//! The stream is the plainest one: a key picture every two seconds, each
//! other picture predicted from the one before it, 8-bit 4:2:0 in
//! limited-range BT.709.

use super::h264_enc::BitWriter;

/// Picture size and speed, as every header needs them.
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub width: usize,
    pub height: usize,
    pub fps_num: u32,
    pub fps_den: u32,
    /// The highest bit rate asked for (bits per second): the level allows it.
    pub peak: u32,
}

impl Shape {
    /// The size in whole 16 x 16 blocks.
    pub fn padded(&self) -> (usize, usize) {
        (self.width.next_multiple_of(16), self.height.next_multiple_of(16))
    }
    fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den.max(1) as f64
    }
}

/// A NAL unit with its start code: header bytes, then the payload with
/// emulation prevention. Returns the bytes and their length in bits (a slice
/// header ends in the middle of a byte).
fn nal(head: &[u8], w: BitWriter) -> (Vec<u8>, usize) {
    let odd = w.bits() % 8;
    let mut o = vec![0, 0, 0, 1];
    o.extend_from_slice(head);
    let mut zeros = 0;
    for b in w.into_bytes() {
        if zeros >= 2 && b <= 3 {
            o.push(3);
            zeros = 0;
        }
        o.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    let bits = o.len() * 8 - if odd > 0 { 8 - odd } else { 0 };
    (o, bits)
}

/// "BT.709, limited range" as both VUIs write it.
fn colour(w: &mut BitWriter) {
    w.flag(true); // video_signal_type_present_flag
    w.u(3, 5); // video_format: unspecified
    w.flag(false); // video_full_range_flag
    w.flag(true); // colour_description_present_flag
    for _ in 0..3 {
        w.u(8, 1); // primaries, transfer, matrix: BT.709
    }
}

// ---------------------------------------------------------------------------
// H.264

pub const H264_FRAME_NUM_BITS: u32 = 8;
pub const H264_POC_BITS: u32 = 10;

/// The lowest level the size, speed and bit rate fit (Table A-1, High profile).
pub fn h264_level(s: &Shape) -> u8 {
    let (w, h) = s.padded();
    let mbs = (w / 16 * h / 16) as f64;
    let rate = mbs * s.fps();
    for (idc, per_second, size, bits) in [
        (30u8, 40_500f64, 1_620f64, 12_500_000f64),
        (31, 108_000., 3_600., 17_500_000.),
        (40, 245_760., 8_192., 25_000_000.),
        (41, 245_760., 8_192., 62_500_000.),
        (42, 522_240., 8_704., 62_500_000.),
        (50, 589_824., 22_080., 168_750_000.),
        (51, 983_040., 36_864., 300_000_000.),
        (52, 2_073_600., 36_864., 300_000_000.),
        (60, 4_177_920., 139_264., 300_000_000.),
        (61, 8_355_840., 139_264., 600_000_000.),
    ] {
        if rate <= per_second && mbs <= size && s.peak as f64 <= bits {
            return idc;
        }
    }
    62
}

pub fn h264_sps(s: &Shape) -> Vec<u8> {
    let (pw, ph) = s.padded();
    let mut w = BitWriter::new();
    w.u(8, 100); // High
    w.u(8, 0);
    w.u(8, h264_level(s) as u32);
    w.ue(0); // seq_parameter_set_id
    w.ue(1); // 4:2:0
    w.ue(0); // 8-bit
    w.ue(0);
    w.flag(false); // qpprime_y_zero_transform_bypass_flag
    w.flag(false); // seq_scaling_matrix_present_flag
    w.ue(H264_FRAME_NUM_BITS - 4);
    w.ue(0); // pic_order_cnt_type
    w.ue(H264_POC_BITS - 4);
    w.ue(1); // max_num_ref_frames
    w.flag(false); // gaps_in_frame_num_value_allowed_flag
    w.ue(pw as u32 / 16 - 1);
    w.ue(ph as u32 / 16 - 1);
    w.flag(true); // frame_mbs_only_flag
    w.flag(true); // direct_8x8_inference_flag
    let (cr, cb) = (pw - s.width, ph - s.height);
    w.flag(cr > 0 || cb > 0);
    if cr > 0 || cb > 0 {
        w.ue(0);
        w.ue(cr as u32 / 2);
        w.ue(0);
        w.ue(cb as u32 / 2);
    }
    w.flag(true); // vui_parameters_present_flag
    w.flag(false); // aspect_ratio_info_present_flag
    w.flag(false); // overscan_info_present_flag
    colour(&mut w);
    w.flag(false); // chroma_loc_info_present_flag
    w.flag(true); // timing_info_present_flag
    w.u(32, s.fps_den);
    w.u(32, s.fps_num.saturating_mul(2)); // (ticks are fields)
    w.flag(true); // fixed_frame_rate_flag
    w.flag(false); // nal_hrd_parameters_present_flag
    w.flag(false); // vcl_hrd_parameters_present_flag
    w.flag(false); // pic_struct_present_flag
    w.flag(false); // bitstream_restriction_flag
    w.trailing();
    nal(&[0x67], w).0
}

pub fn h264_pps() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.ue(0); // pic_parameter_set_id
    w.ue(0); // seq_parameter_set_id
    w.flag(true); // CABAC
    w.flag(false); // bottom_field_pic_order_in_frame_present_flag
    w.ue(0); // one slice group
    w.ue(0); // one reference
    w.ue(0);
    w.flag(false); // weighted_pred_flag
    w.u(2, 0); // weighted_bipred_idc
    w.se(0); // pic_init_qp_minus26
    w.se(0); // pic_init_qs_minus26
    w.se(0); // chroma_qp_index_offset
    w.flag(true); // deblocking_filter_control_present_flag
    w.flag(false); // constrained_intra_pred_flag
    w.flag(false); // redundant_pic_cnt_present_flag
    w.flag(true); // transform_8x8_mode_flag
    w.flag(false); // pic_scaling_matrix_present_flag
    w.se(0); // second_chroma_qp_index_offset
    w.trailing();
    nal(&[0x68], w).0
}

/// The header of a picture's one slice: `n` pictures after its key picture
/// (0: the key picture itself), in the `gop`-th run. Bytes and bits.
pub fn h264_slice(n: u32, gop: u32) -> (Vec<u8>, usize) {
    let key = n == 0;
    let mut w = BitWriter::new();
    w.ue(0); // first_mb_in_slice
    w.ue(if key { 7 } else { 5 }); // slice_type: all I / all P
    w.ue(0); // pic_parameter_set_id
    w.u(H264_FRAME_NUM_BITS, n);
    if key {
        w.ue(gop & 1); // idr_pic_id: neighbours differ
    }
    w.u(H264_POC_BITS, n * 2);
    if key {
        w.flag(false); // no_output_of_prior_pics_flag
        w.flag(false); // long_term_reference_flag
    } else {
        w.flag(false); // num_ref_idx_active_override_flag
        w.flag(false); // ref_pic_list_modification_flag_l0
        w.flag(false); // adaptive_ref_pic_marking_mode_flag
        w.ue(0); // cabac_init_idc
    }
    w.se(0); // slice_qp_delta
    w.ue(0); // disable_deblocking_filter_idc
    w.se(0);
    w.se(0);
    nal(&[if key { 0x65 } else { 0x61 }], w)
}

// ---------------------------------------------------------------------------
// HEVC

pub const HEVC_POC_BITS: u32 = 8;

/// The coding tools the card's encoder uses: the stream's headers have to say the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HevcTools {
    /// Coding tree block and smallest coding block (log2).
    pub ctb: u32,
    pub min_cb: u32,
    /// Smallest and largest transform (log2).
    pub min_tb: u32,
    pub max_tb: u32,
    pub depth_inter: u32,
    pub depth_intra: u32,
    pub amp: bool,
    pub sao: bool,
    pub transform_skip: bool,
    pub cu_qp_delta: bool,
    /// Pictures that aren't key ones are B slices with the same reference in
    /// both lists (cards without P slices).
    pub low_delay_b: bool,
}

/// general_level_idc: the lowest the size, speed and bit rate fit (Table A.8, Main tier).
pub fn hevc_level(s: &Shape) -> u8 {
    let (w, h) = s.padded();
    let px = (w * h) as f64;
    let rate = px * s.fps();
    for (idc, size, per_second, bits) in [
        (90u8, 552_960f64, 16_588_800f64, 6e6f64),
        (93, 983_040., 33_177_600., 10e6),
        (120, 2_228_224., 66_846_720., 12e6),
        (123, 2_228_224., 133_693_440., 20e6),
        (150, 8_912_896., 267_386_880., 25e6),
        (153, 8_912_896., 534_773_760., 40e6),
        (156, 8_912_896., 1_069_547_520., 60e6),
        (180, 35_651_584., 1_069_547_520., 60e6),
        (183, 35_651_584., 2_139_095_040., 120e6),
    ] {
        let side = (size * 8.0).sqrt();
        if px <= size && w as f64 <= side && h as f64 <= side && rate <= per_second && s.peak as f64 <= bits {
            return idc;
        }
    }
    186
}

fn hevc_profile(w: &mut BitWriter, s: &Shape) {
    w.u(2, 0); // general_profile_space
    w.flag(false); // Main tier
    w.u(5, 1); // Main profile
    w.u(32, 0x6000_0000); // compatible with Main and Main 10
    w.flag(true); // progressive source
    w.flag(false); // interlaced source
    w.flag(false); // non-packed constraint
    w.flag(true); // frames only
    w.u(32, 0); // 43 zero bits and general_inbld_flag
    w.u(12, 0);
    w.u(8, hevc_level(s) as u32);
}

pub fn hevc_vps(s: &Shape) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.u(4, 0); // vps_video_parameter_set_id
    w.u(2, 3); // base layer internal, available
    w.u(6, 0); // one layer
    w.u(3, 0); // one sub-layer
    w.flag(true); // vps_temporal_id_nesting_flag
    w.u(16, 0xFFFF);
    hevc_profile(&mut w, s);
    w.flag(true); // vps_sub_layer_ordering_info_present_flag
    w.ue(1); // two pictures held
    w.ue(0); // no reordering
    w.ue(0);
    w.u(6, 0); // vps_max_layer_id
    w.ue(0); // one layer set
    w.flag(false); // vps_timing_info_present_flag
    w.flag(false); // vps_extension_flag
    w.trailing();
    nal(&[32 << 1, 1], w).0
}

pub fn hevc_sps(s: &Shape, t: &HevcTools) -> Vec<u8> {
    let (pw, ph) = s.padded();
    let mut w = BitWriter::new();
    w.u(4, 0); // sps_video_parameter_set_id
    w.u(3, 0); // one sub-layer
    w.flag(true); // sps_temporal_id_nesting_flag
    hevc_profile(&mut w, s);
    w.ue(0); // sps_seq_parameter_set_id
    w.ue(1); // 4:2:0
    w.ue(pw as u32);
    w.ue(ph as u32);
    let (cr, cb) = (pw - s.width, ph - s.height);
    w.flag(cr > 0 || cb > 0);
    if cr > 0 || cb > 0 {
        w.ue(0);
        w.ue(cr as u32 / 2);
        w.ue(0);
        w.ue(cb as u32 / 2);
    }
    w.ue(0); // 8-bit
    w.ue(0);
    w.ue(HEVC_POC_BITS - 4);
    w.flag(true); // sps_sub_layer_ordering_info_present_flag
    w.ue(1);
    w.ue(0);
    w.ue(0);
    w.ue(t.min_cb - 3);
    w.ue(t.ctb - t.min_cb);
    w.ue(t.min_tb - 2);
    w.ue(t.max_tb - t.min_tb);
    w.ue(t.depth_inter);
    w.ue(t.depth_intra);
    w.flag(false); // scaling_list_enabled_flag
    w.flag(t.amp);
    w.flag(t.sao);
    w.flag(false); // pcm_enabled_flag
    w.ue(0); // no reference picture sets here: each slice says its own
    w.flag(false); // long_term_ref_pics_present_flag
    w.flag(false); // sps_temporal_mvp_enabled_flag
    w.flag(false); // strong_intra_smoothing_enabled_flag
    w.flag(true); // vui_parameters_present_flag
    w.flag(false); // aspect_ratio_info_present_flag
    w.flag(false); // overscan_info_present_flag
    colour(&mut w);
    w.flag(false); // chroma_loc_info_present_flag
    w.flag(false); // neutral_chroma_indication_flag
    w.flag(false); // field_seq_flag
    w.flag(false); // frame_field_info_present_flag
    w.flag(false); // default_display_window_flag
    w.flag(true); // vui_timing_info_present_flag
    w.u(32, s.fps_den);
    w.u(32, s.fps_num);
    w.flag(false); // vui_poc_proportional_to_timing_flag
    w.flag(false); // vui_hrd_parameters_present_flag
    w.flag(false); // bitstream_restriction_flag
    w.flag(false); // sps_extension_present_flag
    w.trailing();
    nal(&[33 << 1, 1], w).0
}

pub fn hevc_pps(t: &HevcTools) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.ue(0); // pps_pic_parameter_set_id
    w.ue(0); // pps_seq_parameter_set_id
    w.flag(false); // dependent_slice_segments_enabled_flag
    w.flag(false); // output_flag_present_flag
    w.u(3, 0); // num_extra_slice_header_bits
    w.flag(false); // sign_data_hiding_enabled_flag
    w.flag(false); // cabac_init_present_flag
    w.ue(0); // one reference in each list
    w.ue(0);
    w.se(0); // init_qp_minus26
    w.flag(false); // constrained_intra_pred_flag
    w.flag(t.transform_skip);
    w.flag(t.cu_qp_delta);
    if t.cu_qp_delta {
        w.ue(0); // diff_cu_qp_delta_depth
    }
    w.se(0); // chroma quantiser offsets
    w.se(0);
    w.flag(false); // pps_slice_chroma_qp_offsets_present_flag
    w.flag(false); // weighted_pred_flag
    w.flag(false); // weighted_bipred_flag
    w.flag(false); // transquant_bypass_enabled_flag
    w.flag(false); // tiles_enabled_flag
    w.flag(false); // entropy_coding_sync_enabled_flag
    w.flag(true); // pps_loop_filter_across_slices_enabled_flag
    w.flag(false); // deblocking_filter_control_present_flag
    w.flag(false); // pps_scaling_list_data_present_flag
    w.flag(false); // lists_modification_present_flag
    w.ue(0); // log2_parallel_merge_level_minus2
    w.flag(false); // slice_segment_header_extension_present_flag
    w.flag(false); // pps_extension_present_flag
    w.trailing();
    nal(&[34 << 1, 1], w).0
}

/// The header of a picture's one slice (without the alignment that ends it),
/// `n` pictures after its key picture. Bytes and bits.
pub fn hevc_slice(n: u32, t: &HevcTools) -> (Vec<u8>, usize) {
    let key = n == 0;
    let mut w = BitWriter::new();
    w.flag(true); // first_slice_segment_in_pic_flag
    if key {
        w.flag(false); // no_output_of_prior_pics_flag
    }
    w.ue(0); // slice_pic_parameter_set_id
    w.ue(if key { 2 } else { !t.low_delay_b as u32 }); // slice_type: I / P / B
    if !key {
        w.u(HEVC_POC_BITS, n);
        w.flag(false); // short_term_ref_pic_set_sps_flag
        w.ue(1); // one picture before this one,
        w.ue(0); // none after:
        w.ue(0); // the one just before
        w.flag(true); // used by this picture
    }
    if t.sao {
        w.flag(true); // slice_sao_luma_flag
        w.flag(true); // slice_sao_chroma_flag
    }
    if !key {
        w.flag(false); // num_ref_idx_active_override_flag
        if t.low_delay_b {
            w.flag(false); // mvd_l1_zero_flag
        }
        w.ue(0); // five_minus_max_num_merge_cand
    }
    w.se(0); // slice_qp_delta
    w.flag(true); // slice_loop_filter_across_slices_enabled_flag
    nal(&[if key { 19 << 1 } else { 1 << 1 }, 1], w)
}

// ---------------------------------------------------------------------------
// AV1

pub const AV1_ORDER_BITS: u32 = 7;
/// The placeholder quantiser and filter levels in the frame headers: with a
/// bit rate to keep, the card writes its own over them.
pub const AV1_Q: u8 = 128;
pub const AV1_FILTER: u8 = 15;
pub const AV1_CDEF: u8 = 36; // (strength 9 << 2, no second filter)

/// The tools and field sizes the card's encoder uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Av1Tools {
    pub sb128: bool,
    pub cdef: bool,
    /// Transform sizes are chosen block by block (else always the largest).
    pub tx_select: bool,
    /// Bytes that write a tile's size, and an OBU's.
    pub tile_size_bytes: u32,
    pub obu_size_bytes: usize,
}

/// seq_level_idx: the lowest the size, speed and bit rate fit (Annex A.3).
pub fn av1_level(s: &Shape) -> u8 {
    let px = (s.width * s.height) as f64;
    let rate = px * s.fps();
    for (idx, size, w, h, per_second, bits) in [
        (4u8, 665_856f64, 2048usize, 1152usize, 19_975_680f64, 6e6f64),
        (5, 1_065_024., 2816, 1584, 31_950_720., 10e6),
        (8, 2_359_296., 4096, 2176, 70_778_880., 12e6),
        (9, 2_359_296., 4096, 2176, 141_557_760., 20e6),
        (12, 8_912_896., 8192, 4352, 267_386_880., 30e6),
        (13, 8_912_896., 8192, 4352, 534_773_760., 40e6),
        (14, 8_912_896., 8192, 4352, 1_069_547_520., 60e6),
        (16, 35_651_584., 16384, 8704, 1_069_547_520., 60e6),
        (17, 35_651_584., 16384, 8704, 2_139_095_040., 100e6),
    ] {
        if px <= size && s.width <= w && s.height <= h && rate <= per_second && s.peak as f64 <= bits {
            return idx;
        }
    }
    18
}

/// A complete OBU, its size written in `bytes` bytes.
fn obu(kind: u8, payload: Vec<u8>, bytes: usize) -> Vec<u8> {
    let mut o = vec![kind << 3 | 2];
    let mut n = payload.len();
    for i in 0..bytes {
        o.push((n & 0x7F) as u8 | if i + 1 < bytes { 0x80 } else { 0 });
        n >>= 7;
    }
    o.extend(payload);
    o
}

pub fn av1_sequence(s: &Shape, t: &Av1Tools) -> Vec<u8> {
    let mut w = BitWriter::new();
    let level = av1_level(s) as u32;
    w.u(3, 0); // Main profile
    w.flag(false); // still_picture
    w.flag(false); // reduced_still_picture_header
    w.flag(false); // timing_info_present_flag
    w.flag(false); // initial_display_delay_present_flag
    w.u(5, 0); // one operating point
    w.u(12, 0);
    w.u(5, level);
    if level > 7 {
        w.flag(false); // Main tier
    }
    w.u(4, 15); // sizes in 16 bits
    w.u(4, 15);
    w.u(16, s.width as u32 - 1);
    w.u(16, s.height as u32 - 1);
    w.flag(false); // frame_id_numbers_present_flag
    w.flag(t.sb128);
    w.flag(false); // enable_filter_intra
    w.flag(false); // enable_intra_edge_filter
    w.flag(false); // enable_interintra_compound
    w.flag(false); // enable_masked_compound
    w.flag(false); // enable_warped_motion
    w.flag(false); // enable_dual_filter
    w.flag(true); // enable_order_hint
    w.flag(false); // enable_jnt_comp
    w.flag(false); // enable_ref_frame_mvs
    w.flag(false); // seq_choose_screen_content_tools
    w.flag(false); // seq_force_screen_content_tools: none
    w.u(3, AV1_ORDER_BITS - 1);
    w.flag(false); // enable_superres
    w.flag(t.cdef);
    w.flag(false); // enable_restoration
    w.flag(false); // high_bitdepth
    w.flag(false); // mono_chrome
    w.flag(true); // color_description_present_flag
    for _ in 0..3 {
        w.u(8, 1); // BT.709
    }
    w.flag(false); // color_range: limited
    w.u(2, 0); // chroma_sample_position
    w.flag(false); // separate_uv_delta_q
    w.flag(false); // film_grain_params_present
    w.trailing();
    obu(1, w.into_bytes(), 1)
}

/// How the picture is cut into tiles: only as far as the format demands
/// (4096 samples wide, 4096 x 2304 in all). Superblocks in each column and row.
pub fn av1_tiles(s: &Shape, sb128: bool) -> (Vec<usize>, Vec<usize>) {
    let (cols, rows) = av1_tile_logs(s, sb128);
    let sb = if sb128 { 128 } else { 64 };
    let split = |n: usize, log: u32| {
        let each = (n + (1 << log) - 1) >> log;
        (0..n).step_by(each).map(|a| each.min(n - a)).collect::<Vec<_>>()
    };
    (split(s.width.div_ceil(sb), cols.0), split(s.height.div_ceil(sb), rows.0))
}

/// (log2 of the tile columns, the most allowed) and the same for the rows (5.9.15).
fn av1_tile_logs(s: &Shape, sb128: bool) -> ((u32, u32), (u32, u32)) {
    let sb = if sb128 { 128 } else { 64 };
    let (w, h) = (s.width.div_ceil(sb), s.height.div_ceil(sb));
    let log2 = |blk: usize, target: usize| (0u32..).find(|k| (blk << k) >= target).unwrap_or(0);
    let area = 4096 * 2304 / (sb * sb);
    let min_cols = log2(4096 / sb, w);
    let max_cols = log2(1, w.min(64));
    let min_all = min_cols.max(log2(area, w * h));
    let max_rows = log2(1, h.min(64));
    ((min_cols, max_cols), (min_all.saturating_sub(min_cols).min(max_rows), max_rows))
}

/// Where the parts the card may rewrite are in a frame header (bits from its start).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Av1Places {
    pub qindex: u32,
    pub segmentation: u32,
    pub loop_filter: u32,
    pub cdef: u32,
    pub cdef_bits: u32,
    pub size_byte: u32,
    pub bits: u32,
}

/// The frame header OBU of the picture `n` after its key picture. Every
/// picture replaces one of two kept ones in turn: `n` is predicted from slot
/// (n - 1) & 1 and goes into slot n & 1 (a key picture fills them all).
pub fn av1_frame(n: u32, s: &Shape, t: &Av1Tools) -> (Vec<u8>, Av1Places) {
    let key = n == 0;
    let mut at = Av1Places { size_byte: 1, ..Default::default() };
    let head = 8 * (1 + t.obu_size_bytes) as u32;
    let mut w = BitWriter::new();
    let here = |w: &BitWriter| head + w.bits() as u32;
    w.flag(false); // show_existing_frame
    w.u(2, if key { 0 } else { 1 }); // frame_type: key / inter
    w.flag(true); // show_frame
    if !key {
        w.flag(false); // error_resilient_mode
    }
    w.flag(false); // disable_cdf_update
    w.flag(false); // frame_size_override_flag
    w.u(AV1_ORDER_BITS, n);
    if !key {
        w.u(3, 0); // primary_ref_frame: carries on from the last picture
        w.u(8, 1 << (n & 1)); // refresh_frame_flags
        w.flag(false); // frame_refs_short_signaling
        for _ in 0..7 {
            w.u(3, (n - 1) & 1); // ref_frame_idx: all the last picture
        }
    }
    w.flag(false); // render_and_frame_size_different
    if !key {
        w.flag(false); // allow_high_precision_mv
        w.flag(false); // is_filter_switchable
        w.u(2, 0); // interpolation_filter: regular
        w.flag(false); // is_motion_mode_switchable
    }
    w.flag(false); // disable_frame_end_update_cdf
    // Tiles.
    let ((cols, max_cols), (rows, max_rows)) = av1_tile_logs(s, t.sb128);
    w.flag(true); // uniform_tile_spacing_flag
    if cols < max_cols {
        w.flag(false); // no more columns than needed
    }
    if rows < max_rows {
        w.flag(false);
    }
    if cols + rows > 0 {
        w.u(cols + rows, 0); // context_update_tile_id
        w.u(2, t.tile_size_bytes - 1);
    }
    // Quantiser.
    at.qindex = here(&w);
    w.u(8, AV1_Q as u32);
    w.flag(false); // no offsets for luma DC,
    w.flag(false); // chroma DC,
    w.flag(false); // chroma AC
    w.flag(false); // using_qmatrix
    at.segmentation = here(&w);
    w.flag(false); // segmentation_enabled
    w.flag(false); // delta_q_present
    at.loop_filter = here(&w);
    for _ in 0..4 {
        w.u(6, AV1_FILTER as u32);
    }
    w.u(3, 0); // loop_filter_sharpness
    w.flag(false); // loop_filter_delta_enabled
    if t.cdef {
        at.cdef = here(&w);
        w.u(2, 0); // cdef_damping_minus_3
        w.u(2, 0); // cdef_bits: one pair of strengths
        w.u(6, AV1_CDEF as u32);
        w.u(6, AV1_CDEF as u32);
        at.cdef_bits = here(&w) - at.cdef;
    }
    w.flag(t.tx_select);
    if !key {
        w.flag(false); // reference_select: one reference
    }
    w.flag(false); // reduced_tx_set
    if !key {
        w.u(7, 0); // no global motion
    }
    w.flag(true); // the trailing bit
    at.bits = here(&w);
    (obu(3, w.into_bytes(), t.obu_size_bytes), at)
}

// ---------------------------------------------------------------------------
// From the card's stream to MP4 samples

/// What the card made of one picture, as an MP4 sample, and any parameter
/// sets in it (they go into the file's index).
pub struct Sample {
    pub data: Vec<u8>,
    pub params: Vec<Vec<u8>>,
}

/// An Annex B picture (H.264, or HEVC with `hevc`): length-prefixed NAL
/// units, without delimiters, fillers and parameter sets.
pub fn nal_sample(d: &[u8], hevc: bool) -> Sample {
    let mut s = Sample { data: Vec::with_capacity(d.len()), params: Vec::new() };
    for n in super::ts::nals(d) {
        let mut n = n;
        while let [rest @ .., 0] = n {
            n = rest;
        }
        let Some(&b) = n.first() else { continue };
        let kind = if hevc { b >> 1 & 63 } else { b & 31 };
        match (hevc, kind) {
            (false, 7 | 8) | (true, 32..=34) => s.params.push(n.to_vec()),
            (false, 9..=12) | (true, 35..=38) => {}
            _ => {
                s.data.extend((n.len() as u32).to_be_bytes());
                s.data.extend_from_slice(n);
            }
        }
    }
    s
}

/// An AV1 picture: its OBUs without temporal delimiters and padding; the
/// sequence header stays in key pictures and is given as a parameter set too.
pub fn av1_sample(d: &[u8]) -> Result<Sample, String> {
    let mut s = Sample { data: Vec::with_capacity(d.len()), params: Vec::new() };
    let mut at = 0;
    while at < d.len() {
        let head = d[at];
        let mut p = at + 1 + (head >> 2 & 1) as usize;
        if head & 2 == 0 {
            return Err("the card's AV1 stream has a part without a size".into());
        }
        let mut size = 0usize;
        for i in 0..8 {
            let b = *d.get(p).ok_or("the card's AV1 stream is cut off")?;
            p += 1;
            size |= ((b & 0x7F) as usize) << (7 * i);
            if b & 0x80 == 0 {
                break;
            }
        }
        let end = p.checked_add(size).filter(|e| *e <= d.len()).ok_or("the card's AV1 stream is cut off")?;
        match head >> 3 & 15 {
            2 | 15 => {}
            1 => {
                s.data.extend_from_slice(&d[at..end]);
                s.params.push(d[at..end].to_vec());
            }
            _ => s.data.extend_from_slice(&d[at..end]),
        }
        at = end;
    }
    Ok(s)
}

/// The av1C record (AV1 in ISOBMFF 2.3) of a sequence header OBU for 8-bit 4:2:0.
pub fn av1c(sequence: &[u8], level: u8) -> Vec<u8> {
    let mut v = vec![0x81, level & 31, 0b0000_1100, 0];
    v.extend_from_slice(sequence);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Shape = Shape { width: 1920, height: 1080, fps_num: 60, fps_den: 1, peak: 18_000_000 };
    const TOOLS: HevcTools = HevcTools { ctb: 6, min_cb: 3, min_tb: 2, max_tb: 5, depth_inter: 2, depth_intra: 2, amp: true, sao: true, transform_skip: true, cu_qp_delta: true, low_delay_b: true };

    /// Our own readers understand what is written: size, cropping, references.
    #[test]
    fn hevc_headers_read_back() {
        use crate::media::hevc;
        let sps = hevc::parse_sps(&hevc::rbsp(&hevc_sps(&HD, &TOOLS)[6..])).unwrap();
        assert_eq!((sps.width, sps.height, sps.bit_depth, sps.chroma_format_idc), (1920, 1088, 8, 1));
        let (vps, s, p) = (hevc_vps(&HD), hevc_sps(&HD, &TOOLS), hevc_pps(&TOOLS));
        let record = crate::media::ts::hvcc(&vps[4..], &s[4..], &p[4..]).unwrap();
        assert_eq!(hevc::parse_hvcc(&record).unwrap().1.len(), 3);
        assert_eq!(record[12], 123, "1080p60 below 20 Mbit/s: level 4.1");
        // Slice headers end where the bits say; only key pictures are key ones.
        for n in 0..3 {
            let (b, bits) = hevc_slice(n, &TOOLS);
            assert!(bits <= b.len() * 8 && bits > b.len() * 8 - 8);
            assert_eq!(b[4] >> 1 & 63, if n == 0 { 19 } else { 1 });
        }
    }

    #[test]
    fn av1_headers_read_back() {
        let t = Av1Tools { sb128: false, cdef: true, tx_select: true, tile_size_bytes: 4, obu_size_bytes: 4 };
        let seq = av1_sequence(&HD, &t);
        let h = crate::media::av1::parse_av1c(&av1c(&seq, av1_level(&HD))).expect("a sequence header");
        assert_eq!((h.max_frame_width, h.max_frame_height), (1920, 1080));
        for n in 0..3 {
            let (d, at) = av1_frame(n, &HD, &t);
            assert_eq!(d.len() * 8, (at.bits as usize).next_multiple_of(8));
            let get = |bit: u32, len: u32| (bit..bit + len).fold(0u32, |v, b| v << 1 | (d[b as usize / 8] >> (7 - b % 8) & 1) as u32);
            assert_eq!(get(at.qindex, 8), AV1_Q as u32);
            assert_eq!(get(at.loop_filter, 6), AV1_FILTER as u32);
            assert_eq!(at.cdef_bits, 16);
        }
        // A delimiter goes, the rest stays.
        let mut d = vec![0x12, 0];
        d.extend_from_slice(&seq);
        let s = av1_sample(&d).unwrap();
        assert_eq!((s.data, s.params.len()), (seq, 1));
        assert!(av1_sample(&[0x0A, 200]).is_err());
    }

    /// Tiles only where the format demands them.
    #[test]
    fn av1_tiles_as_needed() {
        let of = |width, height| av1_tiles(&Shape { width, height, ..HD }, false);
        assert_eq!(of(1920, 1080), (vec![30], vec![17]));
        assert_eq!(of(3840, 2160), (vec![60], vec![34]));
        assert_eq!(of(7680, 4320), (vec![60, 60], vec![34, 34]));
    }

    #[test]
    fn h264_samples_drop_what_mp4_keeps_elsewhere() {
        let mut d = vec![0, 0, 0, 1, 9, 0xF0];
        d.extend(h264_sps(&HD));
        d.extend(h264_pps());
        d.extend([0, 0, 1, 0x65, 0x88, 0x80, 0, 0]);
        let s = nal_sample(&d, false);
        assert_eq!(s.data, [0, 0, 0, 3, 0x65, 0x88, 0x80]);
        assert_eq!(s.params.len(), 2);
        assert_eq!(h264_level(&HD), 42);
        // A slice header ends inside a byte; the bits say where.
        let (b, bits) = h264_slice(3, 0);
        assert!(bits <= b.len() * 8 && bits > b.len() * 8 - 8);
    }
}
