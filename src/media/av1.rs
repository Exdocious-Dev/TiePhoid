// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AV1 bitstream layer (AV1 spec section 5): OBU framing and the sequence
//! header. This is stage 1 of the Tiephoid AV1 decoder; frame header and
//! tile decoding build on these structures.

use super::bits::{leb128, BitReader};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObuType {
    SequenceHeader,
    TemporalDelimiter,
    FrameHeader,
    TileGroup,
    Metadata,
    Frame,
    RedundantFrameHeader,
    TileList,
    Padding,
    Reserved(u8),
}

impl ObuType {
    fn from(v: u8) -> Self {
        match v {
            1 => ObuType::SequenceHeader,
            2 => ObuType::TemporalDelimiter,
            3 => ObuType::FrameHeader,
            4 => ObuType::TileGroup,
            5 => ObuType::Metadata,
            6 => ObuType::Frame,
            7 => ObuType::RedundantFrameHeader,
            8 => ObuType::TileList,
            15 => ObuType::Padding,
            o => ObuType::Reserved(o),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Obu<'a> {
    pub kind: ObuType,
    pub temporal_id: u8,
    pub spatial_id: u8,
    pub payload: &'a [u8],
}

/// Split a buffer (a "temporal unit" in low-overhead format, as stored in
/// MKV/MP4) into OBUs.
pub fn obus(mut data: &[u8]) -> Vec<Obu<'_>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let h = data[0];
        if h & 0x80 != 0 {
            break; // forbidden bit set: corrupt
        }
        let kind = ObuType::from((h >> 3) & 0xF);
        let has_ext = h & 0x04 != 0;
        let has_size = h & 0x02 != 0;
        let mut off = 1;
        let (mut tid, mut sid) = (0, 0);
        if has_ext {
            let Some(e) = data.get(1) else { break };
            tid = e >> 5;
            sid = (e >> 3) & 3;
            off += 1;
        }
        let size = if has_size {
            let Some((sz, n)) = leb128(&data[off..]) else { break };
            off += n;
            sz as usize
        } else {
            data.len() - off
        };
        if off + size > data.len() {
            break;
        }
        out.push(Obu { kind, temporal_id: tid, spatial_id: sid, payload: &data[off..off + size] });
        data = &data[off + size..];
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColorConfig {
    pub bit_depth: u8,
    pub mono_chrome: bool,
    pub color_primaries: u8,
    pub transfer_characteristics: u8,
    pub matrix_coefficients: u8,
    pub full_range: bool,
    pub subsampling_x: bool,
    pub subsampling_y: bool,
    pub chroma_sample_position: u8,
    pub separate_uv_delta_q: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SequenceHeader {
    pub profile: u8,
    pub still_picture: bool,
    pub reduced_still_picture_header: bool,
    pub timing_info_present: bool,
    pub num_units_in_display_tick: u32,
    pub time_scale: u32,
    pub equal_picture_interval: bool,
    pub decoder_model_info_present: bool,
    pub buffer_delay_length: u8,
    pub buffer_removal_time_length: u8,
    pub frame_presentation_time_length: u8,
    pub operating_points: Vec<OperatingPoint>,
    pub frame_width_bits: u8,
    pub frame_height_bits: u8,
    pub max_frame_width: u32,
    pub max_frame_height: u32,
    pub frame_id_numbers_present: bool,
    pub delta_frame_id_length: u8,
    pub additional_frame_id_length: u8,
    pub use_128x128_superblock: bool,
    pub enable_filter_intra: bool,
    pub enable_intra_edge_filter: bool,
    pub enable_interintra_compound: bool,
    pub enable_masked_compound: bool,
    pub enable_warped_motion: bool,
    pub enable_dual_filter: bool,
    pub enable_order_hint: bool,
    pub enable_jnt_comp: bool,
    pub enable_ref_frame_mvs: bool,
    /// 0, 1, or 2 (= SELECT_SCREEN_CONTENT_TOOLS)
    pub seq_force_screen_content_tools: u8,
    /// 0, 1, or 2 (= SELECT_INTEGER_MV)
    pub seq_force_integer_mv: u8,
    pub order_hint_bits: u8,
    pub enable_superres: bool,
    pub enable_cdef: bool,
    pub enable_restoration: bool,
    pub color: ColorConfig,
    pub film_grain_params_present: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OperatingPoint {
    pub idc: u16,
    pub seq_level_idx: u8,
    pub seq_tier: u8,
    pub decoder_model_present: bool,
    pub initial_display_delay_present: bool,
    pub initial_display_delay: u8,
}

const SELECT: u8 = 2;

impl SequenceHeader {
    pub fn parse(p: &[u8]) -> Option<SequenceHeader> {
        let mut r = BitReader::new(p);
        let mut s = SequenceHeader { profile: r.f(3) as u8, ..Default::default() };
        if s.profile > 2 {
            return None;
        }
        s.still_picture = r.flag();
        s.reduced_still_picture_header = r.flag();
        if s.reduced_still_picture_header {
            s.operating_points.push(OperatingPoint { seq_level_idx: r.f(5) as u8, ..Default::default() });
        } else {
            s.timing_info_present = r.flag();
            if s.timing_info_present {
                s.num_units_in_display_tick = r.f(32);
                s.time_scale = r.f(32);
                s.equal_picture_interval = r.flag();
                if s.equal_picture_interval {
                    r.uvlc(); // num_ticks_per_picture_minus_1
                }
                s.decoder_model_info_present = r.flag();
                if s.decoder_model_info_present {
                    s.buffer_delay_length = r.f(5) as u8 + 1;
                    r.f(32); // num_units_in_decoding_tick
                    s.buffer_removal_time_length = r.f(5) as u8 + 1;
                    s.frame_presentation_time_length = r.f(5) as u8 + 1;
                }
            }
            let initial_display_delay_present = r.flag();
            let cnt = r.f(5) + 1;
            for _ in 0..cnt {
                let mut op = OperatingPoint { idc: r.f(12) as u16, seq_level_idx: r.f(5) as u8, ..Default::default() };
                if op.seq_level_idx > 7 {
                    op.seq_tier = r.f(1) as u8;
                }
                if s.decoder_model_info_present {
                    op.decoder_model_present = r.flag();
                    if op.decoder_model_present {
                        let n = s.buffer_delay_length as u32;
                        r.f(n); // decoder_buffer_delay
                        r.f(n); // encoder_buffer_delay
                        r.f(1); // low_delay_mode_flag
                    }
                }
                if initial_display_delay_present {
                    op.initial_display_delay_present = r.flag();
                    if op.initial_display_delay_present {
                        op.initial_display_delay = r.f(4) as u8 + 1;
                    }
                }
                s.operating_points.push(op);
            }
        }
        s.frame_width_bits = r.f(4) as u8 + 1;
        s.frame_height_bits = r.f(4) as u8 + 1;
        s.max_frame_width = r.f(s.frame_width_bits as u32) + 1;
        s.max_frame_height = r.f(s.frame_height_bits as u32) + 1;
        if !s.reduced_still_picture_header {
            s.frame_id_numbers_present = r.flag();
        }
        if s.frame_id_numbers_present {
            s.delta_frame_id_length = r.f(4) as u8 + 2;
            s.additional_frame_id_length = r.f(3) as u8 + 1;
        }
        s.use_128x128_superblock = r.flag();
        s.enable_filter_intra = r.flag();
        s.enable_intra_edge_filter = r.flag();
        if s.reduced_still_picture_header {
            s.seq_force_screen_content_tools = SELECT;
            s.seq_force_integer_mv = SELECT;
        } else {
            s.enable_interintra_compound = r.flag();
            s.enable_masked_compound = r.flag();
            s.enable_warped_motion = r.flag();
            s.enable_dual_filter = r.flag();
            s.enable_order_hint = r.flag();
            if s.enable_order_hint {
                s.enable_jnt_comp = r.flag();
                s.enable_ref_frame_mvs = r.flag();
            }
            s.seq_force_screen_content_tools = if r.flag() { SELECT } else { r.f(1) as u8 };
            s.seq_force_integer_mv = if s.seq_force_screen_content_tools > 0 {
                if r.flag() {
                    SELECT
                } else {
                    r.f(1) as u8
                }
            } else {
                SELECT
            };
            if s.enable_order_hint {
                s.order_hint_bits = r.f(3) as u8 + 1;
            }
        }
        s.enable_superres = r.flag();
        s.enable_cdef = r.flag();
        s.enable_restoration = r.flag();
        s.color = color_config(&mut r, s.profile);
        s.film_grain_params_present = r.flag();
        if r.bits_left() == 0 && r.bit_pos() > p.len() * 8 {
            return None; // ran off the end: truncated header
        }
        Some(s)
    }

    /// The stream holds the same pictures in several qualities (sizes).
    pub fn spatial_layers(&self) -> bool {
        self.operating_points.first().is_some_and(|o| (o.idc >> 8 & 0xF).count_ones() > 1)
    }

    pub fn chroma_name(&self) -> &'static str {
        let c = &self.color;
        if c.mono_chrome {
            "4:0:0"
        } else {
            match (c.subsampling_x, c.subsampling_y) {
                (true, true) => "4:2:0",
                (true, false) => "4:2:2",
                _ => "4:4:4",
            }
        }
    }

    pub fn profile_name(&self) -> &'static str {
        match self.profile {
            0 => "Main",
            1 => "High",
            _ => "Professional",
        }
    }

    /// e.g. "AV1 Main 8-bit 4:2:0 L4.0"
    pub fn describe(&self) -> String {
        let lvl = self.operating_points.first().map(|o| o.seq_level_idx).unwrap_or(31);
        let level = if lvl == 31 { "Lmax".to_string() } else { format!("L{}.{}", 2 + (lvl >> 2), lvl & 3) };
        format!("AV1 {} {}-bit {} {}", self.profile_name(), self.color.bit_depth, self.chroma_name(), level)
    }
}

fn color_config(r: &mut BitReader, profile: u8) -> ColorConfig {
    let mut c = ColorConfig::default();
    let high = r.flag();
    c.bit_depth = if profile == 2 && high {
        if r.flag() {
            12
        } else {
            10
        }
    } else if high {
        10
    } else {
        8
    };
    c.mono_chrome = if profile == 1 { false } else { r.flag() };
    if r.flag() {
        c.color_primaries = r.f(8) as u8;
        c.transfer_characteristics = r.f(8) as u8;
        c.matrix_coefficients = r.f(8) as u8;
    } else {
        c.color_primaries = 2;
        c.transfer_characteristics = 2;
        c.matrix_coefficients = 2;
    }
    if c.mono_chrome {
        c.full_range = r.flag();
        c.subsampling_x = true;
        c.subsampling_y = true;
        return c;
    }
    if c.color_primaries == 1 && c.transfer_characteristics == 13 && c.matrix_coefficients == 0 {
        c.full_range = true;
    } else {
        c.full_range = r.flag();
        match profile {
            0 => {
                c.subsampling_x = true;
                c.subsampling_y = true;
            }
            1 => {}
            _ => {
                if c.bit_depth == 12 {
                    c.subsampling_x = r.flag();
                    c.subsampling_y = if c.subsampling_x { r.flag() } else { false };
                } else {
                    c.subsampling_x = true;
                }
            }
        }
        if c.subsampling_x && c.subsampling_y {
            c.chroma_sample_position = r.f(2) as u8;
        }
    }
    c.separate_uv_delta_q = r.flag();
    c
}

/// Parse an `av1C` configuration record (MKV CodecPrivate / MP4 av1C box)
/// and return the sequence header it carries, if any.
pub fn parse_av1c(data: &[u8]) -> Option<SequenceHeader> {
    if data.len() < 4 || data[0] & 0x7F != 1 {
        return None; // marker + version 1 required
    }
    find_sequence_header(&data[4..])
}

/// Find and parse the first sequence header OBU in a buffer.
pub fn find_sequence_header(data: &[u8]) -> Option<SequenceHeader> {
    obus(data)
        .into_iter()
        .find(|o| o.kind == ObuType::SequenceHeader)
        .and_then(|o| SequenceHeader::parse(o.payload))
}
