// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AV1 decoder stage 2: frame header parsing (AV1 spec 5.9 / 6.8) with the
//! reference-frame state that persists between frames (7.20 / 7.21), plus
//! tile-group framing (5.11.1). Coefficient/symbol decoding builds on this.

use super::av1::{obus, ObuType, SequenceHeader};
use super::bits::BitReader;

pub const NUM_REF_FRAMES: usize = 8;
pub const REFS_PER_FRAME: usize = 7;
pub const PRIMARY_REF_NONE: u32 = 7;
const LAST_FRAME: usize = 1;
const GOLDEN_FRAME: usize = 4;
const BWDREF_FRAME: usize = 5;
const ALTREF2_FRAME: usize = 6;
const ALTREF_FRAME: usize = 7;
const WARPEDMODEL_PREC_BITS: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FrameType {
    #[default]
    Key,
    Inter,
    IntraOnly,
    Switch,
}

impl FrameType {
    fn from(v: u32) -> Self {
        match v {
            0 => FrameType::Key,
            1 => FrameType::Inter,
            2 => FrameType::IntraOnly,
            _ => FrameType::Switch,
        }
    }
    pub fn is_intra(self) -> bool {
        matches!(self, FrameType::Key | FrameType::IntraOnly)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RestorationType {
    #[default]
    None,
    Wiener,
    Sgrproj,
    Switchable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilmGrain {
    pub apply_grain: bool,
    pub grain_seed: u16,
    pub update_grain: bool,
    pub num_y_points: u8,
    pub point_y: Vec<(u8, u8)>,
    pub chroma_scaling_from_luma: bool,
    pub point_cb: Vec<(u8, u8)>,
    pub point_cr: Vec<(u8, u8)>,
    pub grain_scaling_minus_8: u8,
    pub ar_coeff_lag: u8,
    pub ar_coeffs_y: Vec<i16>,
    pub ar_coeffs_cb: Vec<i16>,
    pub ar_coeffs_cr: Vec<i16>,
    pub ar_coeff_shift_minus_6: u8,
    pub grain_scale_shift: u8,
    pub cb_mult: u8,
    pub cb_luma_mult: u8,
    pub cb_offset: u16,
    pub cr_mult: u8,
    pub cr_luma_mult: u8,
    pub cr_offset: u16,
    pub overlap_flag: bool,
    pub clip_to_restricted_range: bool,
}

/// State that a frame saves into each reference slot it refreshes.
#[derive(Clone, Debug, Default)]
pub struct RefSlot {
    pub valid: bool,
    pub frame_id: u32,
    pub upscaled_width: u32,
    pub frame_width: u32,
    pub frame_height: u32,
    pub render_width: u32,
    pub render_height: u32,
    pub mi_cols: u32,
    pub mi_rows: u32,
    pub frame_type: FrameType,
    pub order_hint: u32,
    pub gm_params: [[i32; 6]; 8],
    pub lf_ref_deltas: [i32; 8],
    pub lf_mode_deltas: [i32; 2],
    pub feature_enabled: [[bool; 8]; 8],
    pub feature_data: [[i32; 8]; 8],
    pub film_grain: FilmGrain,
}

#[derive(Clone, Debug, Default)]
pub struct TileInfo {
    pub cols: usize,
    pub rows: usize,
    pub cols_log2: u32,
    pub rows_log2: u32,
    pub mi_col_starts: Vec<u32>,
    pub mi_row_starts: Vec<u32>,
    pub context_update_tile_id: u32,
    pub tile_size_bytes: u32,
    /// The tiles were given as a number of equal ones.
    pub uniform: bool,
}

#[derive(Clone, Debug, Default)]
pub struct FrameHeader {
    pub show_existing_frame: bool,
    pub frame_to_show_map_idx: usize,
    pub frame_type: FrameType,
    pub show_frame: bool,
    pub showable_frame: bool,
    pub error_resilient_mode: bool,
    pub disable_cdf_update: bool,
    pub allow_screen_content_tools: bool,
    pub force_integer_mv: bool,
    pub current_frame_id: u32,
    pub frame_size_override_flag: bool,
    pub order_hint: u32,
    pub primary_ref_frame: u32,
    pub refresh_frame_flags: u8,
    pub ref_frame_idx: [usize; REFS_PER_FRAME],
    pub frame_width: u32,
    pub frame_height: u32,
    pub upscaled_width: u32,
    pub render_width: u32,
    pub render_height: u32,
    pub use_superres: bool,
    pub superres_denom: u32,
    pub mi_cols: u32,
    pub mi_rows: u32,
    pub allow_intrabc: bool,
    pub allow_high_precision_mv: bool,
    pub interpolation_filter: u32,
    pub is_motion_mode_switchable: bool,
    pub use_ref_frame_mvs: bool,
    pub order_hints: [u32; 8],
    pub ref_frame_sign_bias: [bool; 8],
    pub disable_frame_end_update_cdf: bool,
    pub tile: TileInfo,
    pub base_q_idx: u32,
    pub delta_q_y_dc: i32,
    pub delta_q_u_dc: i32,
    pub delta_q_u_ac: i32,
    pub delta_q_v_dc: i32,
    pub delta_q_v_ac: i32,
    pub using_qmatrix: bool,
    pub qm_y: u32,
    pub qm_u: u32,
    pub qm_v: u32,
    pub segmentation_enabled: bool,
    pub segmentation_update_map: bool,
    pub segmentation_temporal_update: bool,
    pub segmentation_update_data: bool,
    pub feature_enabled: [[bool; 8]; 8],
    pub feature_data: [[i32; 8]; 8],
    pub seg_id_pre_skip: bool,
    pub last_active_seg_id: u32,
    pub delta_q_present: bool,
    pub delta_q_res: u32,
    pub delta_lf_present: bool,
    pub delta_lf_res: u32,
    pub delta_lf_multi: bool,
    pub coded_lossless: bool,
    pub all_lossless: bool,
    pub lossless: [bool; 8],
    pub loop_filter_level: [u32; 4],
    pub loop_filter_sharpness: u32,
    pub loop_filter_delta_enabled: bool,
    pub loop_filter_delta_update: bool,
    pub lf_ref_deltas: [i32; 8],
    pub lf_mode_deltas: [i32; 2],
    pub cdef_damping: u32,
    pub cdef_bits: u32,
    pub cdef_y_strengths: Vec<(u32, u32)>,
    pub cdef_uv_strengths: Vec<(u32, u32)>,
    pub restoration_type: [RestorationType; 3],
    pub restoration_size: [u32; 3],
    pub tx_mode_select: bool,
    pub reference_select: bool,
    pub skip_mode_present: bool,
    pub skip_mode_frame: [usize; 2],
    pub allow_warped_motion: bool,
    pub reduced_tx_set: bool,
    pub gm_type: [u8; 8],
    pub gm_params: [[i32; 6]; 8],
    pub film_grain: FilmGrain,
    /// Size of the uncompressed header in bits (for verification).
    pub header_bits: usize,
}

/// Header-level AV1 decoder state across a stream.
pub struct HeaderParser {
    pub seq: SequenceHeader,
    pub refs: [RefSlot; NUM_REF_FRAMES],
    temporal_id: u8,
    spatial_id: u8,
    /// Current frame header, valid after a frame header OBU.
    pub frame: Option<FrameHeader>,
    seen_frame_header: bool,
}

pub type HResult<T> = Result<T, String>;

fn su(r: &mut BitReader, n: u32) -> i32 {
    let v = r.f(n) as i32;
    let sign = 1 << (n - 1);
    if v & sign != 0 {
        v - 2 * sign
    } else {
        v
    }
}

fn ns(r: &mut BitReader, n: u32) -> u32 {
    if n <= 1 {
        return 0;
    }
    let w = 32 - n.leading_zeros(); // FloorLog2(n) + 1
    let m = (1 << w) - n;
    let v = r.f(w - 1);
    if v < m {
        return v;
    }
    let extra = r.f(1);
    (v << 1) - m + extra
}

fn tile_log2(blk: u32, target: u32) -> u32 {
    let mut k = 0;
    while (blk << k) < target {
        k += 1;
    }
    k
}

fn inverse_recenter(r: i32, v: i32) -> i32 {
    if v > 2 * r {
        v
    } else if v & 1 != 0 {
        r - ((v + 1) >> 1)
    } else {
        r + (v >> 1)
    }
}

fn decode_subexp(r: &mut BitReader, num_syms: i32) -> i32 {
    let (mut i, mut mk, k) = (0, 0, 3);
    loop {
        let b2 = if i > 0 { k + i - 1 } else { k };
        let a = 1 << b2;
        if num_syms <= mk + 3 * a {
            return ns(r, (num_syms - mk) as u32) as i32 + mk;
        }
        if r.flag() {
            i += 1;
            mk += a;
        } else {
            return r.f(b2 as u32) as i32 + mk;
        }
    }
}

fn decode_unsigned_subexp_with_ref(r: &mut BitReader, mx: i32, rf: i32) -> i32 {
    let v = decode_subexp(r, mx);
    if (rf << 1) <= mx {
        inverse_recenter(rf, v)
    } else {
        mx - 1 - inverse_recenter(mx - 1 - rf, v)
    }
}

fn decode_signed_subexp_with_ref(r: &mut BitReader, low: i32, high: i32, rf: i32) -> i32 {
    decode_unsigned_subexp_with_ref(r, high - low, rf - low) + low
}

const DEFAULT_LF_REF_DELTAS: [i32; 8] = [1, 0, 0, 0, -1, 0, -1, -1];
const SEG_FEATURE_BITS: [u32; 8] = [8, 6, 6, 6, 6, 3, 0, 0];
const SEG_FEATURE_SIGNED: [bool; 8] = [true, true, true, true, true, false, false, false];
const SEG_FEATURE_MAX: [i32; 8] = [255, 63, 63, 63, 63, 7, 0, 0];

fn default_gm() -> [[i32; 6]; 8] {
    let mut g = [[0i32; 6]; 8];
    for p in g.iter_mut() {
        p[2] = 1 << WARPEDMODEL_PREC_BITS;
        p[5] = 1 << WARPEDMODEL_PREC_BITS;
    }
    g
}

/// Summary of one parsed OBU sequence (temporal unit).
#[derive(Debug, Default)]
pub struct TuReport {
    pub headers: Vec<FrameHeader>,
    /// Problems found by the self-checks (trailing bits, tile sizes).
    pub errors: Vec<String>,
    pub tiles: usize,
}

impl HeaderParser {
    pub fn new(seq: SequenceHeader) -> Self {
        HeaderParser { seq, refs: Default::default(), temporal_id: 0, spatial_id: 0, frame: None, seen_frame_header: false }
    }

    fn get_relative_dist(&self, a: u32, b: u32) -> i32 {
        if !self.seq.enable_order_hint {
            return 0;
        }
        let bits = self.seq.order_hint_bits as u32;
        let diff = a as i32 - b as i32;
        let m = 1i32 << (bits - 1);
        (diff & (m - 1)) - (diff & m)
    }

    /// Parse every OBU in a temporal unit.
    pub fn parse_tu(&mut self, data: &[u8]) -> TuReport {
        let mut rep = TuReport::default();
        for o in obus(data) {
            self.temporal_id = o.temporal_id;
            self.spatial_id = o.spatial_id;
            match o.kind {
                ObuType::SequenceHeader => {
                    if let Some(s) = SequenceHeader::parse(o.payload) {
                        self.seq = s;
                    }
                }
                ObuType::TemporalDelimiter => self.seen_frame_header = false,
                ObuType::FrameHeader | ObuType::RedundantFrameHeader | ObuType::Frame => {
                    if o.kind == ObuType::RedundantFrameHeader && self.seen_frame_header {
                        continue;
                    }
                    let mut r = BitReader::new(o.payload);
                    match self.frame_header(&mut r) {
                        Ok(h) => {
                            let show_existing = h.show_existing_frame;
                            if o.kind == ObuType::Frame {
                                r.byte_align();
                                let off = r.bit_pos() / 8;
                                match tile_group(&o.payload[off..], &h) {
                                    Ok((t, _)) => rep.tiles += t.len(),
                                    Err(e) => rep.errors.push(e),
                                }
                            } else if !check_trailing(o.payload, r.bit_pos()) {
                                rep.errors.push(format!("frame header trailing bits mismatch at bit {}", r.bit_pos()));
                            }
                            if show_existing {
                                self.seen_frame_header = false;
                            } else {
                                self.seen_frame_header = true;
                                if o.kind == ObuType::Frame {
                                    self.finish_frame(&h);
                                }
                            }
                            self.frame = Some(h.clone());
                            rep.headers.push(h);
                        }
                        Err(e) => rep.errors.push(e),
                    }
                }
                ObuType::TileGroup => {
                    if let Some(h) = self.frame.clone() {
                        match tile_group(o.payload, &h) {
                            Ok((t, last)) => {
                                rep.tiles += t.len();
                                // The last tile group of a frame ends the frame.
                                if last {
                                    self.finish_frame(&h);
                                    self.seen_frame_header = false;
                                }
                            }
                            Err(e) => rep.errors.push(e),
                        }
                    }
                }
                _ => {}
            }
        }
        rep
    }

    /// Reference update process (7.20).
    pub fn finish_frame(&mut self, h: &FrameHeader) {
        for i in 0..NUM_REF_FRAMES {
            if h.refresh_frame_flags & (1 << i) != 0 {
                self.refs[i] = RefSlot {
                    valid: true,
                    frame_id: h.current_frame_id,
                    upscaled_width: h.upscaled_width,
                    frame_width: h.frame_width,
                    frame_height: h.frame_height,
                    render_width: h.render_width,
                    render_height: h.render_height,
                    mi_cols: h.mi_cols,
                    mi_rows: h.mi_rows,
                    frame_type: h.frame_type,
                    order_hint: h.order_hint,
                    gm_params: h.gm_params,
                    lf_ref_deltas: h.lf_ref_deltas,
                    lf_mode_deltas: h.lf_mode_deltas,
                    feature_enabled: h.feature_enabled,
                    feature_data: h.feature_data,
                    film_grain: h.film_grain.clone(),
                };
            }
        }
    }

    fn frame_size(&self, r: &mut BitReader, h: &mut FrameHeader) -> HResult<()> {
        if h.frame_size_override_flag {
            h.frame_width = r.f(self.seq.frame_width_bits as u32) + 1;
            h.frame_height = r.f(self.seq.frame_height_bits as u32) + 1;
        } else {
            h.frame_width = self.seq.max_frame_width;
            h.frame_height = self.seq.max_frame_height;
        }
        // (Up to 65536 a side can be coded: checked before anything is sized from it.)
        if !super::frame_size_ok(h.frame_width as usize, h.frame_height as usize) {
            return Err(format!("AV1 picture size {}x{} is out of range (damaged?)", h.frame_width, h.frame_height));
        }
        self.superres_params(r, h);
        Ok(())
    }

    fn superres_params(&self, r: &mut BitReader, h: &mut FrameHeader) {
        h.use_superres = self.seq.enable_superres && r.flag();
        h.superres_denom = if h.use_superres { r.f(3) + 9 } else { 8 };
        h.upscaled_width = h.frame_width;
        h.frame_width = (h.upscaled_width * 8 + h.superres_denom / 2) / h.superres_denom;
        h.mi_cols = 2 * ((h.frame_width + 7) >> 3);
        h.mi_rows = 2 * ((h.frame_height + 7) >> 3);
    }

    fn render_size(&self, r: &mut BitReader, h: &mut FrameHeader) {
        if r.flag() {
            h.render_width = r.f(16) + 1;
            h.render_height = r.f(16) + 1;
        } else {
            h.render_width = h.upscaled_width;
            h.render_height = h.frame_height;
        }
    }

    fn set_frame_refs(&self, h: &mut FrameHeader, last_idx: usize, gold_idx: usize) {
        let mut idx = [-1i32; REFS_PER_FRAME];
        idx[0] = last_idx as i32; // LAST_FRAME - LAST_FRAME
        idx[GOLDEN_FRAME - LAST_FRAME] = gold_idx as i32;
        let mut used = [false; NUM_REF_FRAMES];
        used[last_idx] = true;
        used[gold_idx] = true;
        let cur = 1i32 << (self.seq.order_hint_bits - 1);
        let shifted: Vec<i32> =
            (0..NUM_REF_FRAMES).map(|i| cur + self.get_relative_dist(self.refs[i].order_hint, h.order_hint)).collect();
        let find_latest_backward = |used: &[bool; 8]| {
            let (mut r, mut best) = (-1i32, 0);
            for i in 0..8 {
                let hnt = shifted[i];
                if !used[i] && hnt >= cur && (r < 0 || hnt >= best) {
                    r = i as i32;
                    best = hnt;
                }
            }
            r
        };
        let find_earliest_backward = |used: &[bool; 8]| {
            let (mut r, mut best) = (-1i32, 0);
            for i in 0..8 {
                let hnt = shifted[i];
                if !used[i] && hnt >= cur && (r < 0 || hnt < best) {
                    r = i as i32;
                    best = hnt;
                }
            }
            r
        };
        let find_latest_forward = |used: &[bool; 8]| {
            let (mut r, mut best) = (-1i32, 0);
            for i in 0..8 {
                let hnt = shifted[i];
                if !used[i] && hnt < cur && (r < 0 || hnt >= best) {
                    r = i as i32;
                    best = hnt;
                }
            }
            r
        };
        let rf = find_latest_backward(&used);
        if rf >= 0 {
            idx[ALTREF_FRAME - LAST_FRAME] = rf;
            used[rf as usize] = true;
        }
        let rf = find_earliest_backward(&used);
        if rf >= 0 {
            idx[BWDREF_FRAME - LAST_FRAME] = rf;
            used[rf as usize] = true;
        }
        let rf = find_earliest_backward(&used);
        if rf >= 0 {
            idx[ALTREF2_FRAME - LAST_FRAME] = rf;
            used[rf as usize] = true;
        }
        for refr in [2usize, 3, BWDREF_FRAME, ALTREF2_FRAME, ALTREF_FRAME] {
            if idx[refr - LAST_FRAME] < 0 {
                let rf = find_latest_forward(&used);
                if rf >= 0 {
                    idx[refr - LAST_FRAME] = rf;
                    used[rf as usize] = true;
                }
            }
        }
        let (mut rf, mut earliest) = (-1i32, 0);
        for i in 0..8 {
            let hnt = shifted[i];
            if rf < 0 || hnt < earliest {
                rf = i as i32;
                earliest = hnt;
            }
        }
        for (i, v) in idx.iter().enumerate() {
            h.ref_frame_idx[i] = if *v < 0 { rf as usize } else { *v as usize };
        }
    }

    /// uncompressed_header() - AV1 spec 5.9.2.
    pub fn frame_header(&mut self, r: &mut BitReader) -> HResult<FrameHeader> {
        let seq = self.seq.clone();
        let mut h = FrameHeader { lf_ref_deltas: DEFAULT_LF_REF_DELTAS, gm_params: default_gm(), ..Default::default() };
        let id_len = if seq.frame_id_numbers_present {
            seq.additional_frame_id_length as u32 + seq.delta_frame_id_length as u32
        } else {
            0
        };
        let all_frames = 0xFFu8;
        let num_planes = if seq.color.mono_chrome { 1 } else { 3 };
        let frame_is_intra;

        if seq.reduced_still_picture_header {
            h.frame_type = FrameType::Key;
            frame_is_intra = true;
            h.show_frame = true;
            h.showable_frame = false;
            h.error_resilient_mode = true;
        } else {
            h.show_existing_frame = r.flag();
            if h.show_existing_frame {
                h.frame_to_show_map_idx = r.f(3) as usize;
                if seq.decoder_model_info_present && !seq.equal_picture_interval {
                    r.f(seq.frame_presentation_time_length as u32);
                }
                if seq.frame_id_numbers_present {
                    r.f(id_len);
                }
                let slot = self.refs[h.frame_to_show_map_idx].clone();
                if !slot.valid {
                    return Err(format!("show_existing_frame of empty slot {}", h.frame_to_show_map_idx));
                }
                h.frame_type = slot.frame_type;
                h.show_frame = true;
                h.frame_width = slot.frame_width;
                h.frame_height = slot.frame_height;
                h.upscaled_width = slot.upscaled_width;
                h.render_width = slot.render_width;
                h.render_height = slot.render_height;
                h.order_hint = slot.order_hint;
                h.film_grain = slot.film_grain.clone();
                if h.frame_type == FrameType::Key {
                    // Reference frame loading process + refresh all slots.
                    h.refresh_frame_flags = all_frames;
                    h.gm_params = slot.gm_params;
                    h.lf_ref_deltas = slot.lf_ref_deltas;
                    h.lf_mode_deltas = slot.lf_mode_deltas;
                    h.feature_enabled = slot.feature_enabled;
                    h.feature_data = slot.feature_data;
                    h.mi_cols = slot.mi_cols;
                    h.mi_rows = slot.mi_rows;
                    h.current_frame_id = slot.frame_id;
                    self.finish_frame(&h);
                }
                h.header_bits = r.bit_pos();
                return Ok(h);
            }
            h.frame_type = FrameType::from(r.f(2));
            frame_is_intra = h.frame_type.is_intra();
            h.show_frame = r.flag();
            if h.show_frame && seq.decoder_model_info_present && !seq.equal_picture_interval {
                r.f(seq.frame_presentation_time_length as u32);
            }
            h.showable_frame = if h.show_frame { h.frame_type != FrameType::Key } else { r.flag() };
            h.error_resilient_mode =
                if h.frame_type == FrameType::Switch || (h.frame_type == FrameType::Key && h.show_frame) { true } else { r.flag() };
        }
        if h.frame_type == FrameType::Key && h.show_frame {
            for s in self.refs.iter_mut() {
                s.valid = false;
                s.order_hint = 0;
            }
        }
        h.disable_cdf_update = r.flag();
        h.allow_screen_content_tools = if seq.seq_force_screen_content_tools == 2 { r.flag() } else { seq.seq_force_screen_content_tools == 1 };
        h.force_integer_mv = if h.allow_screen_content_tools {
            if seq.seq_force_integer_mv == 2 {
                r.flag()
            } else {
                seq.seq_force_integer_mv == 1
            }
        } else {
            false
        };
        if frame_is_intra {
            h.force_integer_mv = true;
        }
        if seq.frame_id_numbers_present {
            h.current_frame_id = r.f(id_len);
        }
        h.frame_size_override_flag = if h.frame_type == FrameType::Switch {
            true
        } else if seq.reduced_still_picture_header {
            false
        } else {
            r.flag()
        };
        h.order_hint = r.f(seq.order_hint_bits as u32);
        h.primary_ref_frame = if frame_is_intra || h.error_resilient_mode { PRIMARY_REF_NONE } else { r.f(3) };
        if seq.decoder_model_info_present
            && r.flag() {
                for op in &seq.operating_points {
                    if op.decoder_model_present {
                        let idc = op.idc as u32;
                        let in_t = (idc >> self.temporal_id) & 1;
                        let in_s = (idc >> (self.spatial_id + 8)) & 1;
                        if idc == 0 || (in_t == 1 && in_s == 1) {
                            r.f(seq.buffer_removal_time_length as u32);
                        }
                    }
                }
            }
        h.refresh_frame_flags =
            if h.frame_type == FrameType::Switch || (h.frame_type == FrameType::Key && h.show_frame) { all_frames } else { r.f(8) as u8 };
        if (!frame_is_intra || h.refresh_frame_flags != all_frames) && h.error_resilient_mode && seq.enable_order_hint {
            for i in 0..NUM_REF_FRAMES {
                let roh = r.f(seq.order_hint_bits as u32);
                if roh != self.refs[i].order_hint || !self.refs[i].valid {
                    self.refs[i] = RefSlot { order_hint: roh, valid: false, ..Default::default() };
                }
            }
        }

        if frame_is_intra {
            self.frame_size(r, &mut h)?;
            self.render_size(r, &mut h);
            if h.allow_screen_content_tools && h.upscaled_width == h.frame_width {
                h.allow_intrabc = r.flag();
            }
        } else {
            let short_signaling = seq.enable_order_hint && r.flag();
            if short_signaling {
                let last = r.f(3) as usize;
                let gold = r.f(3) as usize;
                self.set_frame_refs(&mut h, last, gold);
            }
            for i in 0..REFS_PER_FRAME {
                if !short_signaling {
                    h.ref_frame_idx[i] = r.f(3) as usize;
                }
                if seq.frame_id_numbers_present {
                    r.f(seq.delta_frame_id_length as u32);
                }
            }
            if h.frame_size_override_flag && !h.error_resilient_mode {
                // frame_size_with_refs()
                let mut found = false;
                for i in 0..REFS_PER_FRAME {
                    if r.flag() {
                        let s = &self.refs[h.ref_frame_idx[i]];
                        h.upscaled_width = s.upscaled_width;
                        h.frame_width = h.upscaled_width;
                        h.frame_height = s.frame_height;
                        h.render_width = s.render_width;
                        h.render_height = s.render_height;
                        found = true;
                        break;
                    }
                }
                if !found {
                    self.frame_size(r, &mut h)?;
                    self.render_size(r, &mut h);
                } else {
                    self.superres_params(r, &mut h);
                }
            } else {
                self.frame_size(r, &mut h)?;
                self.render_size(r, &mut h);
            }
            h.allow_high_precision_mv = if h.force_integer_mv { false } else { r.flag() };
            h.interpolation_filter = if r.flag() { 4 } else { r.f(2) };
            h.is_motion_mode_switchable = r.flag();
            h.use_ref_frame_mvs = if h.error_resilient_mode || !seq.enable_ref_frame_mvs { false } else { r.flag() };
            for i in 0..REFS_PER_FRAME {
                let rf = LAST_FRAME + i;
                let hint = self.refs[h.ref_frame_idx[i]].order_hint;
                h.order_hints[rf] = hint;
                h.ref_frame_sign_bias[rf] = seq.enable_order_hint && self.get_relative_dist(hint, h.order_hint) > 0;
            }
        }
        h.disable_frame_end_update_cdf = if seq.reduced_still_picture_header || h.disable_cdf_update { true } else { r.flag() };

        // load_previous(): state inherited from the primary reference frame.
        let prev = if h.primary_ref_frame == PRIMARY_REF_NONE {
            None
        } else {
            Some(self.refs[h.ref_frame_idx[h.primary_ref_frame as usize]].clone())
        };
        let prev_gm = match &prev {
            Some(p) if !h.error_resilient_mode => p.gm_params,
            _ => default_gm(),
        };
        if let Some(p) = &prev {
            h.lf_ref_deltas = p.lf_ref_deltas;
            h.lf_mode_deltas = p.lf_mode_deltas;
            h.feature_enabled = p.feature_enabled;
            h.feature_data = p.feature_data;
        }

        self.tile_info(r, &mut h);

        // quantization_params()
        h.base_q_idx = r.f(8);
        let read_delta_q = |r: &mut BitReader| if r.flag() { su(r, 7) } else { 0 };
        h.delta_q_y_dc = read_delta_q(r);
        if num_planes > 1 {
            let diff_uv = seq.color.separate_uv_delta_q && r.flag();
            h.delta_q_u_dc = read_delta_q(r);
            h.delta_q_u_ac = read_delta_q(r);
            if diff_uv {
                h.delta_q_v_dc = read_delta_q(r);
                h.delta_q_v_ac = read_delta_q(r);
            } else {
                h.delta_q_v_dc = h.delta_q_u_dc;
                h.delta_q_v_ac = h.delta_q_u_ac;
            }
        }
        h.using_qmatrix = r.flag();
        if h.using_qmatrix {
            h.qm_y = r.f(4);
            h.qm_u = r.f(4);
            h.qm_v = if !seq.color.separate_uv_delta_q { h.qm_u } else { r.f(4) };
        }

        // segmentation_params()
        h.segmentation_enabled = r.flag();
        if h.segmentation_enabled {
            
            let update_data = if h.primary_ref_frame == PRIMARY_REF_NONE {
                h.segmentation_update_map = true;
                h.segmentation_temporal_update = false;
                true
            } else {
                h.segmentation_update_map = r.flag();
                if h.segmentation_update_map {
                    h.segmentation_temporal_update = r.flag();
                }
                r.flag()
            };
            h.segmentation_update_data = update_data;
            if update_data {
                for i in 0..8 {
                    for j in 0..8 {
                        let en = r.flag();
                        h.feature_enabled[i][j] = en;
                        let mut v = 0;
                        if en {
                            let bits = SEG_FEATURE_BITS[j];
                            let lim = SEG_FEATURE_MAX[j];
                            v = if SEG_FEATURE_SIGNED[j] { su(r, 1 + bits).clamp(-lim, lim) } else { (r.f(bits) as i32).clamp(0, lim) };
                        }
                        h.feature_data[i][j] = v;
                    }
                }
            }
        } else {
            h.feature_enabled = [[false; 8]; 8];
            h.feature_data = [[0; 8]; 8];
        }
        for i in 0..8 {
            for j in 0..8 {
                if h.feature_enabled[i][j] {
                    h.last_active_seg_id = i as u32;
                    if j >= 5 {
                        h.seg_id_pre_skip = true;
                    }
                }
            }
        }

        // delta_q_params() / delta_lf_params()
        if h.base_q_idx > 0 {
            h.delta_q_present = r.flag();
        }
        if h.delta_q_present {
            h.delta_q_res = r.f(2);
            if !h.allow_intrabc {
                h.delta_lf_present = r.flag();
            }
            if h.delta_lf_present {
                h.delta_lf_res = r.f(2);
                h.delta_lf_multi = r.flag();
            }
        }

        h.coded_lossless = true;
        for seg in 0..8 {
            let mut q = h.base_q_idx as i32;
            if h.segmentation_enabled && h.feature_enabled[seg][0] {
                q = (q + h.feature_data[seg][0]).clamp(0, 255);
            }
            let l = q == 0
                && h.delta_q_y_dc == 0
                && h.delta_q_u_ac == 0
                && h.delta_q_u_dc == 0
                && h.delta_q_v_ac == 0
                && h.delta_q_v_dc == 0;
            h.lossless[seg] = l;
            if !l {
                h.coded_lossless = false;
            }
        }
        h.all_lossless = h.coded_lossless && h.frame_width == h.upscaled_width;

        // loop_filter_params()
        if h.coded_lossless || h.allow_intrabc {
            h.lf_ref_deltas = DEFAULT_LF_REF_DELTAS;
            h.lf_mode_deltas = [0, 0];
        } else {
            h.loop_filter_level[0] = r.f(6);
            h.loop_filter_level[1] = r.f(6);
            if num_planes > 1 && (h.loop_filter_level[0] != 0 || h.loop_filter_level[1] != 0) {
                h.loop_filter_level[2] = r.f(6);
                h.loop_filter_level[3] = r.f(6);
            }
            h.loop_filter_sharpness = r.f(3);
            h.loop_filter_delta_enabled = r.flag();
            h.loop_filter_delta_update = h.loop_filter_delta_enabled && r.flag();
            if h.loop_filter_delta_update {
                for i in 0..8 {
                    if r.flag() {
                        h.lf_ref_deltas[i] = su(r, 7);
                    }
                }
                for i in 0..2 {
                    if r.flag() {
                        h.lf_mode_deltas[i] = su(r, 7);
                    }
                }
            }
        }

        // cdef_params()
        if h.coded_lossless || h.allow_intrabc || !seq.enable_cdef {
            h.cdef_damping = 3;
        } else {
            h.cdef_damping = r.f(2) + 3;
            h.cdef_bits = r.f(2);
            for _ in 0..(1 << h.cdef_bits) {
                let yp = r.f(4);
                let mut ys = r.f(2);
                if ys == 3 {
                    ys = 4;
                }
                h.cdef_y_strengths.push((yp, ys));
                if num_planes > 1 {
                    let up = r.f(4);
                    let mut us = r.f(2);
                    if us == 3 {
                        us = 4;
                    }
                    h.cdef_uv_strengths.push((up, us));
                }
            }
        }

        // lr_params()
        if !(h.all_lossless || h.allow_intrabc || !seq.enable_restoration) {
            let mut uses_lr = false;
            let mut uses_chroma = false;
            for i in 0..num_planes {
                let t = match r.f(2) {
                    0 => RestorationType::None,
                    1 => RestorationType::Switchable,
                    2 => RestorationType::Wiener,
                    _ => RestorationType::Sgrproj,
                };
                h.restoration_type[i] = t;
                if t != RestorationType::None {
                    uses_lr = true;
                    if i > 0 {
                        uses_chroma = true;
                    }
                }
            }
            if uses_lr {
                let mut shift = r.f(1);
                if seq.use_128x128_superblock {
                    shift += 1;
                } else if shift != 0 {
                    shift += r.f(1);
                }
                h.restoration_size[0] = 256 >> (2 - shift);
                let uv_shift = if seq.color.subsampling_x && seq.color.subsampling_y && uses_chroma { r.f(1) } else { 0 };
                h.restoration_size[1] = h.restoration_size[0] >> uv_shift;
                h.restoration_size[2] = h.restoration_size[0] >> uv_shift;
            }
        }

        // read_tx_mode(), frame_reference_mode()
        if !h.coded_lossless {
            h.tx_mode_select = r.flag();
        }
        h.reference_select = if frame_is_intra { false } else { r.flag() };

        // skip_mode_params()
        let mut skip_allowed = false;
        if !frame_is_intra && h.reference_select && seq.enable_order_hint {
            let (mut fwd, mut bwd) = (-1i32, -1i32);
            let (mut fwd_hint, mut bwd_hint) = (0u32, 0u32);
            for i in 0..REFS_PER_FRAME {
                let rh = self.refs[h.ref_frame_idx[i]].order_hint;
                let d = self.get_relative_dist(rh, h.order_hint);
                if d < 0 {
                    if fwd < 0 || self.get_relative_dist(rh, fwd_hint) > 0 {
                        fwd = i as i32;
                        fwd_hint = rh;
                    }
                } else if d > 0 && (bwd < 0 || self.get_relative_dist(rh, bwd_hint) < 0) {
                    bwd = i as i32;
                    bwd_hint = rh;
                }
            }
            if fwd < 0 {
                skip_allowed = false;
            } else if bwd >= 0 {
                skip_allowed = true;
                h.skip_mode_frame = [LAST_FRAME + fwd.min(bwd) as usize, LAST_FRAME + fwd.max(bwd) as usize];
            } else {
                let mut second = -1i32;
                let mut second_hint = 0u32;
                for i in 0..REFS_PER_FRAME {
                    let rh = self.refs[h.ref_frame_idx[i]].order_hint;
                    if self.get_relative_dist(rh, fwd_hint) < 0 && (second < 0 || self.get_relative_dist(rh, second_hint) > 0) {
                        second = i as i32;
                        second_hint = rh;
                    }
                }
                skip_allowed = second >= 0;
                if skip_allowed {
                    h.skip_mode_frame = [LAST_FRAME + fwd.min(second) as usize, LAST_FRAME + fwd.max(second) as usize];
                }
            }
        }
        h.skip_mode_present = skip_allowed && r.flag();

        h.allow_warped_motion = if frame_is_intra || h.error_resilient_mode || !seq.enable_warped_motion { false } else { r.flag() };
        h.reduced_tx_set = r.flag();

        // global_motion_params()
        h.gm_params = default_gm();
        if !frame_is_intra {
            for rf in LAST_FRAME..=ALTREF_FRAME {
                let ty = if r.flag() {
                    if r.flag() {
                        2
                    } else if r.flag() {
                        1
                    } else {
                        3
                    }
                } else {
                    0
                };
                h.gm_type[rf] = ty;
                let read_param = |r: &mut BitReader, h: &mut FrameHeader, idx: usize| {
                    let (mut abs_bits, mut prec_bits) = (12u32, 15u32);
                    if idx < 2 {
                        if ty == 1 {
                            let hp = !h.allow_high_precision_mv as u32;
                            abs_bits = 9 - hp;
                            prec_bits = 3 - hp;
                        } else {
                            abs_bits = 12;
                            prec_bits = 6;
                        }
                    }
                    let prec_diff = WARPEDMODEL_PREC_BITS - prec_bits;
                    let round = if idx % 3 == 2 { 1 << WARPEDMODEL_PREC_BITS } else { 0 };
                    let sub = if idx % 3 == 2 { 1 << prec_bits } else { 0 };
                    let mx = 1i32 << abs_bits;
                    let rr = (prev_gm[rf][idx] >> prec_diff) - sub;
                    h.gm_params[rf][idx] = (decode_signed_subexp_with_ref(r, -mx, mx + 1, rr) << prec_diff) + round;
                };
                if ty >= 2 {
                    read_param(r, &mut h, 2);
                    read_param(r, &mut h, 3);
                    if ty == 3 {
                        read_param(r, &mut h, 4);
                        read_param(r, &mut h, 5);
                    } else {
                        h.gm_params[rf][4] = -h.gm_params[rf][3];
                        h.gm_params[rf][5] = h.gm_params[rf][2];
                    }
                }
                if ty >= 1 {
                    read_param(r, &mut h, 0);
                    read_param(r, &mut h, 1);
                }
            }
        }

        // film_grain_params()
        if seq.film_grain_params_present && (h.show_frame || h.showable_frame) {
            let mut fg = FilmGrain { apply_grain: r.flag(), ..Default::default() };
            if fg.apply_grain {
                fg.grain_seed = r.f(16) as u16;
                fg.update_grain = if h.frame_type == FrameType::Inter { r.flag() } else { true };
                if !fg.update_grain {
                    let idx = r.f(3) as usize;
                    let seed = fg.grain_seed;
                    fg = self.refs[idx].film_grain.clone();
                    fg.grain_seed = seed;
                } else {
                    let ny = r.f(4) as usize;
                    fg.num_y_points = ny as u8;
                    fg.point_y = (0..ny).map(|_| (r.f(8) as u8, r.f(8) as u8)).collect();
                    let c = &seq.color;
                    fg.chroma_scaling_from_luma = if c.mono_chrome { false } else { r.flag() };
                    let (ncb, ncr) = if c.mono_chrome || fg.chroma_scaling_from_luma || (c.subsampling_x && c.subsampling_y && ny == 0) {
                        (0, 0)
                    } else {
                        let ncb = r.f(4) as usize;
                        fg.point_cb = (0..ncb).map(|_| (r.f(8) as u8, r.f(8) as u8)).collect();
                        let ncr = r.f(4) as usize;
                        fg.point_cr = (0..ncr).map(|_| (r.f(8) as u8, r.f(8) as u8)).collect();
                        (ncb, ncr)
                    };
                    fg.grain_scaling_minus_8 = r.f(2) as u8;
                    fg.ar_coeff_lag = r.f(2) as u8;
                    let lag = fg.ar_coeff_lag as usize;
                    let num_pos_luma = 2 * lag * (lag + 1);
                    let num_pos_chroma = if ny > 0 {
                        fg.ar_coeffs_y = (0..num_pos_luma).map(|_| r.f(8) as i16 - 128).collect();
                        num_pos_luma + 1
                    } else {
                        num_pos_luma
                    };
                    if fg.chroma_scaling_from_luma || ncb > 0 {
                        fg.ar_coeffs_cb = (0..num_pos_chroma).map(|_| r.f(8) as i16 - 128).collect();
                    }
                    if fg.chroma_scaling_from_luma || ncr > 0 {
                        fg.ar_coeffs_cr = (0..num_pos_chroma).map(|_| r.f(8) as i16 - 128).collect();
                    }
                    fg.ar_coeff_shift_minus_6 = r.f(2) as u8;
                    fg.grain_scale_shift = r.f(2) as u8;
                    if ncb > 0 {
                        fg.cb_mult = r.f(8) as u8;
                        fg.cb_luma_mult = r.f(8) as u8;
                        fg.cb_offset = r.f(9) as u16;
                    }
                    if ncr > 0 {
                        fg.cr_mult = r.f(8) as u8;
                        fg.cr_luma_mult = r.f(8) as u8;
                        fg.cr_offset = r.f(9) as u16;
                    }
                    fg.overlap_flag = r.flag();
                    fg.clip_to_restricted_range = r.flag();
                }
            }
            h.film_grain = fg;
        }
        h.header_bits = r.bit_pos();
        if r.overrun() {
            return Err("frame header ran past end of OBU".into());
        }
        Ok(h)
    }

    fn tile_info(&self, r: &mut BitReader, h: &mut FrameHeader) {
        let sb128 = self.seq.use_128x128_superblock;
        let sb_cols = if sb128 { (h.mi_cols + 31) >> 5 } else { (h.mi_cols + 15) >> 4 };
        let sb_rows = if sb128 { (h.mi_rows + 31) >> 5 } else { (h.mi_rows + 15) >> 4 };
        let sb_shift = if sb128 { 5 } else { 4 };
        let sb_size = sb_shift + 2;
        let max_tile_width_sb = 4096 >> sb_size;
        let mut max_tile_area_sb = (4096 * 2304) >> (2 * sb_size);
        let min_log2_tile_cols = tile_log2(max_tile_width_sb, sb_cols);
        let max_log2_tile_cols = tile_log2(1, sb_cols.min(64));
        let max_log2_tile_rows = tile_log2(1, sb_rows.min(64));
        let min_log2_tiles = min_log2_tile_cols.max(tile_log2(max_tile_area_sb, sb_rows * sb_cols));
        let t = &mut h.tile;
        t.mi_col_starts.clear();
        t.mi_row_starts.clear();
        t.uniform = r.flag();
        if t.uniform {
            t.cols_log2 = min_log2_tile_cols;
            while t.cols_log2 < max_log2_tile_cols && r.flag() {
                t.cols_log2 += 1;
            }
            let tile_w = (sb_cols + (1 << t.cols_log2) - 1) >> t.cols_log2;
            let mut s = 0;
            while s < sb_cols {
                t.mi_col_starts.push(s << sb_shift);
                s += tile_w;
            }
            t.cols = t.mi_col_starts.len();
            t.mi_col_starts.push(h.mi_cols);
            let min_log2_tile_rows = min_log2_tiles.saturating_sub(t.cols_log2);
            t.rows_log2 = min_log2_tile_rows;
            while t.rows_log2 < max_log2_tile_rows && r.flag() {
                t.rows_log2 += 1;
            }
            let tile_h = (sb_rows + (1 << t.rows_log2) - 1) >> t.rows_log2;
            let mut s = 0;
            while s < sb_rows {
                t.mi_row_starts.push(s << sb_shift);
                s += tile_h;
            }
            t.rows = t.mi_row_starts.len();
            t.mi_row_starts.push(h.mi_rows);
        } else {
            let mut widest = 0;
            let mut s = 0;
            while s < sb_cols {
                t.mi_col_starts.push(s << sb_shift);
                let max_w = (sb_cols - s).min(max_tile_width_sb);
                let size = ns(r, max_w) + 1;
                widest = widest.max(size);
                s += size;
            }
            t.cols = t.mi_col_starts.len();
            t.mi_col_starts.push(h.mi_cols);
            t.cols_log2 = tile_log2(1, t.cols as u32);
            max_tile_area_sb = if min_log2_tiles > 0 { (sb_rows * sb_cols) >> (min_log2_tiles + 1) } else { sb_rows * sb_cols };
            let max_tile_h = (max_tile_area_sb / widest.max(1)).max(1);
            let mut s = 0;
            while s < sb_rows {
                t.mi_row_starts.push(s << sb_shift);
                let max_h = (sb_rows - s).min(max_tile_h);
                s += ns(r, max_h) + 1;
            }
            t.rows = t.mi_row_starts.len();
            t.mi_row_starts.push(h.mi_rows);
            t.rows_log2 = tile_log2(1, t.rows as u32);
        }
        if t.cols_log2 > 0 || t.rows_log2 > 0 {
            t.context_update_tile_id = r.f(t.rows_log2 + t.cols_log2);
            t.tile_size_bytes = r.f(2) + 1;
        } else {
            t.context_update_tile_id = 0;
            t.tile_size_bytes = 4;
        }
    }
}

/// 5.11.1 tile_group_obu framing: the number of each tile in payload `p` and
/// where its data is, and whether this is the frame's last tile group.
pub fn tile_group(p: &[u8], h: &FrameHeader) -> HResult<(Vec<(usize, std::ops::Range<usize>)>, bool)> {
    let num_tiles = h.tile.cols * h.tile.rows;
    let mut r = BitReader::new(p);
    let (mut tg_start, mut tg_end) = (0, num_tiles.saturating_sub(1));
    if num_tiles > 1 && r.flag() {
        let bits = h.tile.cols_log2 + h.tile.rows_log2;
        tg_start = r.f(bits) as usize;
        tg_end = r.f(bits) as usize;
    }
    if tg_start > tg_end || tg_end >= num_tiles {
        return Err("tile group out of range".into());
    }
    r.byte_align();
    let mut pos = r.bit_pos() / 8;
    let mut tiles = Vec::with_capacity(tg_end - tg_start + 1);
    for tile_num in tg_start..=tg_end {
        let size = if tile_num == tg_end {
            p.len().checked_sub(pos).ok_or("tile group overrun")?
        } else {
            let n = h.tile.tile_size_bytes as usize;
            let field = p.get(pos..pos + n).ok_or("tile size field past end")?;
            pos += n;
            field.iter().rev().fold(0, |v, b| v << 8 | *b as usize) + 1
        };
        if pos + size > p.len() {
            return Err(format!("tile {tile_num} size {size} exceeds tile group ({} bytes left)", p.len() - pos));
        }
        tiles.push((tile_num, pos..pos + size));
        pos += size;
    }
    Ok((tiles, tg_end == num_tiles - 1))
}

/// trailing_bits(): a single 1 bit followed by zeros to the end of the OBU.
fn check_trailing(payload: &[u8], bit_pos: usize) -> bool {
    let total = payload.len() * 8;
    if bit_pos >= total {
        return false;
    }
    let bit = |i: usize| (payload[i / 8] >> (7 - (i % 8))) & 1;
    if bit(bit_pos) != 1 {
        return false;
    }
    ((bit_pos + 1)..total).all(|i| bit(i) == 0)
}
