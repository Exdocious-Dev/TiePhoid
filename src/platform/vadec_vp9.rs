// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! VP9 pictures (profiles 0 and 2) handed to the graphics card through VA-API.

use super::super::vaapi::{self, bytes_of, Session, SliceBuffers};
use crate::media::vp9::plan::PicPlan;

// ---------------------------------------------------------------------------
// The structures (va_dec_vp9.h)

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureParams {
    width: u16,
    height: u16,
    references: [u32; 8],
    pic_fields: u32,
    filter_level: u8,
    sharpness_level: u8,
    log2_tile_rows: u8,
    log2_tile_columns: u8,
    header_bytes: u8,
    compressed_header_bytes: u16,
    segment_tree_probs: [u8; 7],
    segment_pred_probs: [u8; 3],
    profile: u8,
    bit_depth: u8,
    reserved: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Segment {
    flags: u16,
    filter_level: [[u8; 2]; 4],
    luma_ac: i16,
    luma_dc: i16,
    chroma_ac: i16,
    chroma_dc: i16,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SliceParams {
    data_size: u32,
    data_offset: u32,
    data_flag: u32,
    segments: [Segment; 8],
    reserved: [u32; 4],
}

// Sizes and places as a C compiler gives them for va_dec_vp9.h's own structures.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<PictureParams>() == 92);
    assert!(offset_of!(PictureParams, pic_fields) == 36);
    assert!(offset_of!(PictureParams, header_bytes) == 44);
    assert!(offset_of!(PictureParams, compressed_header_bytes) == 46);
    assert!(offset_of!(PictureParams, segment_tree_probs) == 48);
    assert!(offset_of!(PictureParams, profile) == 58);
    assert!(offset_of!(PictureParams, reserved) == 60);
    assert!(size_of::<Segment>() == 36);
    assert!(offset_of!(Segment, luma_ac) == 10);
    assert!(offset_of!(Segment, chroma_dc) == 16);
    assert!(offset_of!(Segment, reserved) == 20);
    assert!(size_of::<SliceParams>() == 316);
    assert!(offset_of!(SliceParams, segments) == 12);
    assert!(offset_of!(SliceParams, reserved) == 300);
};

// ---------------------------------------------------------------------------

/// Hand one frame to the card, into its picture `target`. `surface` gives the
/// card's name for a picture decoded before.
pub fn submit(s: &Session, pic: &PicPlan, target: usize, surface: &dyn Fn(i32) -> Option<u32>) -> Result<(), String> {
    let h = &pic.h;
    // SAFETY: plain numbers, for which all zero bytes are a value (and the padding is then set too).
    let mut pp: PictureParams = unsafe { std::mem::zeroed() };
    (pp.width, pp.height) = (h.width as u16, h.height as u16);
    pp.references = pic.refs.map(|r| r.and_then(surface).unwrap_or(u32::MAX));
    if !h.frame_is_intra && h.ref_idx.iter().any(|&i| pp.references[i] == u32::MAX) {
        return Err("VP9: missing reference frame".into());
    }
    let inter = h.frame_type == 1;
    pp.pic_fields = h.ssx
        | h.ssy << 1
        | h.frame_type << 2
        | (h.show_frame as u32) << 3
        | (h.error_res as u32) << 4
        | ((inter && h.frame_is_intra) as u32) << 5
        | (h.allow_hp as u32) << 6
        | (h.interp_filter as u32) << 7
        | (h.parallel as u32) << 10
        | h.reset_ctx << 11
        | (h.refresh_ctx as u32) << 13
        | (h.ctx_idx as u32) << 14
        | (h.seg_enabled as u32) << 16
        | (h.seg_temporal as u32) << 17
        | (h.seg_update_map as u32) << 18
        | (h.lossless as u32) << 31;
    for i in 0..3 {
        pp.pic_fields |= (h.ref_idx[i] as u32 | (h.sign_bias[1 + i] as u32) << 3) << (19 + 4 * i);
    }
    pp.filter_level = h.lf_level as u8;
    pp.sharpness_level = h.lf_sharpness as u8;
    pp.log2_tile_rows = h.tile_rows_log2 as u8;
    pp.log2_tile_columns = h.tile_cols_log2 as u8;
    // (The planner has checked that both fit.)
    pp.header_bytes = h.head_len as u8;
    pp.compressed_header_bytes = h.header_size as u16;
    pp.segment_tree_probs = h.seg_tree_probs;
    pp.segment_pred_probs = h.seg_pred_probs;
    pp.profile = pic.profile;
    pp.bit_depth = h.bit_depth as u8;

    // SAFETY: as above.
    let mut sp: SliceParams = unsafe { std::mem::zeroed() };
    sp.data_size = pic.data.len() as u32;
    for (i, seg) in sp.segments.iter_mut().enumerate().take(if h.seg_enabled { 8 } else { 1 }) {
        let [(luma_dc, luma_ac), (chroma_dc, chroma_ac)] = h.quantizers(i);
        // (Features 2 and 3: the reference blocks of the segment use, and that they are skipped.)
        let (on, value) = (h.seg_feat_en[i], h.seg_feat[i]);
        if h.seg_enabled {
            seg.flags = on[2] as u16 | (value[2] as u16 & 3) << 1 | (on[3] as u16) << 3;
        }
        seg.filter_level = h.filter_levels(i);
        (seg.luma_dc, seg.luma_ac) = (luma_dc as i16, luma_ac as i16);
        (seg.chroma_dc, seg.chroma_ac) = (chroma_dc as i16, chroma_ac as i16);
    }
    s.decode(target, &[(vaapi::PICTURE_PARAMS, bytes_of(&pp))], &[SliceBuffers { params: bytes_of(&sp), count: 1, data: &pic.data }])
}
