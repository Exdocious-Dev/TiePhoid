// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AV1 pictures (Main profile) handed to the graphics card through VA-API.

use super::super::vaapi::{self, bytes_of, Session, SliceBuffers};
use crate::media::av1_decode::plan::PicPlan;

// ---------------------------------------------------------------------------
// The structures (va_dec_av1.h)

#[repr(C)]
#[derive(Clone, Copy)]
struct Segmentation {
    flags: u32,
    data: [[i16; 8]; 8],
    enabled: [u8; 8],
    reserved: [u32; 4],
}

/// Film grain (left at zero: Tiephoid puts it on itself).
#[repr(C)]
#[derive(Clone, Copy)]
struct FilmGrain {
    fields: u32,
    rest: [u8; 156],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct GlobalMotion {
    kind: u32,
    params: [i32; 8],
    invalid: u8,
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureParams {
    profile: u8,
    order_hint_bits_minus1: u8,
    bit_depth_idx: u8,
    matrix_coefficients: u8,
    seq_fields: u32,
    current: u32,
    /// Where the picture with film grain would go.
    shown: u32,
    anchor_frames_num: u8,
    anchor_frames: usize,
    width_minus1: u16,
    height_minus1: u16,
    output_tiles: [u16; 2],
    references: [u32; 8],
    ref_frame_idx: [u8; 7],
    primary_ref_frame: u8,
    order_hint: u8,
    segmentation: Segmentation,
    film_grain: FilmGrain,
    tile_cols: u8,
    tile_rows: u8,
    tile_widths_minus1: [u16; 63],
    tile_heights_minus1: [u16; 63],
    tile_count_minus1: u16,
    context_update_tile: u16,
    pic_fields: u32,
    superres_denom: u8,
    interp_filter: u8,
    filter_level: [u8; 2],
    filter_level_u: u8,
    filter_level_v: u8,
    loop_filter_fields: u8,
    ref_deltas: [i8; 8],
    mode_deltas: [i8; 2],
    base_q_idx: u8,
    y_dc_delta: i8,
    u_dc_delta: i8,
    u_ac_delta: i8,
    v_dc_delta: i8,
    v_ac_delta: i8,
    qmatrix_fields: u16,
    mode_fields: u32,
    cdef_damping_minus3: u8,
    cdef_bits: u8,
    cdef_y: [u8; 8],
    cdef_uv: [u8; 8],
    restoration_fields: u16,
    global_motion: [GlobalMotion; 7],
    reserved: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TileParams {
    data_size: u32,
    data_offset: u32,
    data_flag: u32,
    row: u16,
    column: u16,
    group_start: u16,
    group_end: u16,
    anchor_frame: u8,
    tile_in_list: u16,
    reserved: [u32; 4],
}

// Sizes and places as a C compiler gives them for va_dec_av1.h's own structures.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<Segmentation>() == 156 && offset_of!(Segmentation, enabled) == 132);
    assert!(size_of::<FilmGrain>() == 176);
    assert!(size_of::<GlobalMotion>() == 56 && offset_of!(GlobalMotion, invalid) == 36);
    assert!(size_of::<PictureParams>() == 1160);
    assert!(offset_of!(PictureParams, anchor_frames) == 24);
    assert!(offset_of!(PictureParams, references) == 40);
    assert!(offset_of!(PictureParams, order_hint) == 80);
    assert!(offset_of!(PictureParams, segmentation) == 84);
    assert!(offset_of!(PictureParams, film_grain) == 240);
    assert!(offset_of!(PictureParams, tile_cols) == 416);
    assert!(offset_of!(PictureParams, tile_heights_minus1) == 544);
    assert!(offset_of!(PictureParams, pic_fields) == 676);
    assert!(offset_of!(PictureParams, loop_filter_fields) == 686);
    assert!(offset_of!(PictureParams, base_q_idx) == 697);
    assert!(offset_of!(PictureParams, qmatrix_fields) == 704);
    assert!(offset_of!(PictureParams, mode_fields) == 708);
    assert!(offset_of!(PictureParams, cdef_uv) == 722);
    assert!(offset_of!(PictureParams, restoration_fields) == 730);
    assert!(offset_of!(PictureParams, global_motion) == 732);
    assert!(offset_of!(PictureParams, reserved) == 1124);
    assert!(size_of::<TileParams>() == 40);
    assert!(offset_of!(TileParams, row) == 12);
    assert!(offset_of!(TileParams, tile_in_list) == 22);
};

// ---------------------------------------------------------------------------

/// `flags` as a number, the first one the lowest bit.
fn bits(flags: &[bool]) -> u32 {
    flags.iter().enumerate().fold(0, |v, (i, f)| v | (*f as u32) << i)
}

/// Hand one frame to the card, into its picture `target`. `surface` gives the
/// card's name for a picture decoded before.
pub fn submit(s: &Session, pic: &PicPlan, target: usize, surface: &dyn Fn(i32) -> Option<u32>) -> Result<(), String> {
    let (h, seq) = (&pic.h, &pic.seq);
    let intra = h.frame_type.is_intra();
    // SAFETY: plain numbers, for which all zero bytes are a value (and the padding is then set too).
    let mut pp: PictureParams = unsafe { std::mem::zeroed() };
    pp.profile = seq.profile;
    pp.order_hint_bits_minus1 = seq.order_hint_bits.saturating_sub(1);
    pp.bit_depth_idx = (seq.color.bit_depth > 8) as u8;
    pp.matrix_coefficients = seq.color.matrix_coefficients;
    pp.seq_fields = bits(&[
        seq.still_picture,
        seq.use_128x128_superblock,
        seq.enable_filter_intra,
        seq.enable_intra_edge_filter,
        seq.enable_interintra_compound,
        seq.enable_masked_compound,
        seq.enable_dual_filter,
        seq.enable_order_hint,
        seq.enable_jnt_comp,
        seq.enable_cdef,
        seq.color.mono_chrome,
        seq.color.full_range,
        seq.color.subsampling_x,
        seq.color.subsampling_y,
        false, // (chroma_sample_position: no longer used)
        seq.film_grain_params_present,
    ]);
    (pp.current, pp.shown) = (s.surface(target), s.surface(target));
    (pp.width_minus1, pp.height_minus1) = ((h.upscaled_width - 1) as u16, (h.frame_height - 1) as u16);
    pp.references = pic.refs.map(|r| r.and_then(surface).unwrap_or(u32::MAX));
    if !intra && h.ref_frame_idx.iter().any(|&i| pp.references[i] == u32::MAX) {
        return Err("AV1: missing reference frame".into());
    }
    pp.ref_frame_idx = h.ref_frame_idx.map(|i| i as u8);
    pp.primary_ref_frame = h.primary_ref_frame as u8;
    pp.order_hint = h.order_hint as u8;

    if h.segmentation_enabled {
        pp.segmentation.flags = bits(&[true, h.segmentation_update_map, h.segmentation_temporal_update, h.segmentation_update_data]);
        pp.segmentation.data = h.feature_data.map(|seg| seg.map(|v| v as i16));
        pp.segmentation.enabled = h.feature_enabled.map(|seg| bits(&seg) as u8);
    }

    // Tiles, their sizes in superblocks.
    let sb = if seq.use_128x128_superblock { 32 } else { 16 };
    let sizes = |starts: &[u32], out: &mut [u16; 63]| {
        for (d, w) in out.iter_mut().zip(starts.windows(2)) {
            *d = ((w[1] - w[0]).div_ceil(sb).max(1) - 1) as u16;
        }
    };
    (pp.tile_cols, pp.tile_rows) = (h.tile.cols as u8, h.tile.rows as u8);
    sizes(&h.tile.mi_col_starts, &mut pp.tile_widths_minus1);
    sizes(&h.tile.mi_row_starts, &mut pp.tile_heights_minus1);
    pp.context_update_tile = h.tile.context_update_tile_id as u16;

    pp.pic_fields = h.frame_type as u32
        | bits(&[
            h.show_frame,
            h.showable_frame,
            h.error_resilient_mode,
            h.disable_cdf_update,
            h.allow_screen_content_tools,
            h.force_integer_mv,
            h.allow_intrabc,
            h.use_superres,
            h.allow_high_precision_mv,
            h.is_motion_mode_switchable,
            h.use_ref_frame_mvs,
            h.disable_frame_end_update_cdf,
            h.tile.uniform,
            h.allow_warped_motion,
        ]) << 2;
    pp.superres_denom = h.superres_denom as u8;
    pp.interp_filter = h.interpolation_filter as u8;

    let level = h.loop_filter_level.map(|l| l as u8);
    (pp.filter_level, pp.filter_level_u, pp.filter_level_v) = ([level[0], level[1]], level[2], level[3]);
    pp.loop_filter_fields = h.loop_filter_sharpness as u8 | (h.loop_filter_delta_enabled as u8) << 3 | (h.loop_filter_delta_update as u8) << 4;
    pp.ref_deltas = h.lf_ref_deltas.map(|v| v as i8);
    pp.mode_deltas = h.lf_mode_deltas.map(|v| v as i8);

    pp.base_q_idx = h.base_q_idx as u8;
    pp.y_dc_delta = h.delta_q_y_dc as i8;
    (pp.u_dc_delta, pp.u_ac_delta) = (h.delta_q_u_dc as i8, h.delta_q_u_ac as i8);
    (pp.v_dc_delta, pp.v_ac_delta) = (h.delta_q_v_dc as i8, h.delta_q_v_ac as i8);
    pp.qmatrix_fields = (h.using_qmatrix as u32 | h.qm_y << 1 | h.qm_u << 5 | h.qm_v << 9) as u16;
    // (Transform sizes: only 4x4, the largest that fits, or chosen for each block.)
    let tx_mode = if h.coded_lossless { 0 } else { 1 + h.tx_mode_select as u32 };
    pp.mode_fields = h.delta_q_present as u32
        | h.delta_q_res << 1
        | (h.delta_lf_present as u32) << 3
        | h.delta_lf_res << 4
        | (h.delta_lf_multi as u32) << 6
        | tx_mode << 7
        | bits(&[h.reference_select, h.reduced_tx_set, h.skip_mode_present]) << 9;

    pp.cdef_damping_minus3 = (h.cdef_damping - 3) as u8;
    pp.cdef_bits = h.cdef_bits as u8;
    // (The second strength as it is coded: 3 stands for 4.)
    let strengths = |from: &[(u32, u32)], to: &mut [u8; 8]| {
        for (d, (first, second)) in to.iter_mut().zip(from) {
            *d = (first << 2 | (*second).min(3)) as u8;
        }
    };
    strengths(&h.cdef_y_strengths, &mut pp.cdef_y);
    strengths(&h.cdef_uv_strengths, &mut pp.cdef_uv);
    let kinds = h.restoration_type.map(|t| t as u16);
    pp.restoration_fields = kinds[0] | kinds[1] << 2 | kinds[2] << 4;
    if h.restoration_size[0] >= 64 {
        pp.restoration_fields |= ((h.restoration_size[0].ilog2() - 6) as u16 | ((h.restoration_size[1] < h.restoration_size[0]) as u16) << 2) << 6;
    }
    for (i, g) in pp.global_motion.iter_mut().enumerate() {
        g.kind = h.gm_type[i + 1] as u32;
        g.params[..6].copy_from_slice(&h.gm_params[i + 1]);
        g.invalid = !pic.gm_valid[i + 1] as u8;
    }

    let mut tiles = Vec::with_capacity(pic.tiles.len() * std::mem::size_of::<TileParams>());
    for t in &pic.tiles {
        // SAFETY: as above.
        let mut tp: TileParams = unsafe { std::mem::zeroed() };
        (tp.data_size, tp.data_offset) = (t.len as u32, t.at as u32);
        (tp.row, tp.column) = (t.row as u16, t.col as u16);
        tiles.extend_from_slice(bytes_of(&tp));
    }
    s.decode(target, &[(vaapi::PICTURE_PARAMS, bytes_of(&pp))], &[SliceBuffers { params: &tiles, count: pic.tiles.len(), data: &pic.data }])
}
