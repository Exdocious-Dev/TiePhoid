// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC pictures (Main and Main 10) handed to the graphics card through VA-API.

use super::super::vaapi::{self, bytes_of, Session, SliceBuffers};
use crate::media::hevc::{ScalingList, SliceType};
use crate::media::hevc_dec::plan::PicPlan;

// ---------------------------------------------------------------------------
// The structures (va.h, va_dec_hevc.h)

const PIC_INVALID: u32 = 1;
const PIC_LONG: u32 = 8;
const SET_BEFORE: u32 = 0x10;
const SET_AFTER: u32 = 0x20;
const SET_LONG: u32 = 0x40;

#[repr(C)]
#[derive(Clone, Copy)]
struct Picture {
    picture_id: u32,
    poc: i32,
    flags: u32,
    reserved: [u32; 4],
}

const NO_PICTURE: Picture = Picture { picture_id: u32::MAX, poc: 0, flags: PIC_INVALID, reserved: [0; 4] };

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureParams {
    current: Picture,
    references: [Picture; 15],
    width: u16,
    height: u16,
    pic_fields: u32,
    max_dec_pic_buffering_minus1: u8,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    pcm_bit_depth_luma_minus1: u8,
    pcm_bit_depth_chroma_minus1: u8,
    log2_min_cb_minus3: u8,
    log2_diff_max_min_cb: u8,
    log2_min_tb_minus2: u8,
    log2_diff_max_min_tb: u8,
    log2_min_pcm_minus3: u8,
    log2_diff_max_min_pcm: u8,
    max_th_depth_intra: u8,
    max_th_depth_inter: u8,
    init_qp_minus26: i8,
    diff_cu_qp_delta_depth: u8,
    cb_qp_offset: i8,
    cr_qp_offset: i8,
    log2_parallel_merge_level_minus2: u8,
    tile_columns_minus1: u8,
    tile_rows_minus1: u8,
    column_width_minus1: [u16; 19],
    row_height_minus1: [u16; 21],
    slice_parsing_fields: u32,
    log2_max_poc_lsb_minus4: u8,
    num_short_term_sets: u8,
    num_long_term_sps: u8,
    num_ref_idx_l0_default_minus1: u8,
    num_ref_idx_l1_default_minus1: u8,
    beta_offset_div2: i8,
    tc_offset_div2: i8,
    num_extra_slice_header_bits: u8,
    st_rps_bits: u32,
    reserved: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IqMatrix {
    list4: [[u8; 16]; 6],
    list8: [[u8; 64]; 6],
    list16: [[u8; 64]; 6],
    list32: [[u8; 64]; 2],
    dc16: [u8; 6],
    dc32: [u8; 2],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SliceParams {
    data_size: u32,
    data_offset: u32,
    data_flag: u32,
    data_byte_offset: u32,
    segment_address: u32,
    lists: [[u8; 15]; 2],
    flags: u32,
    collocated_ref_idx: u8,
    num_ref_idx_minus1: [u8; 2],
    qp_delta: i8,
    cb_qp_offset: i8,
    cr_qp_offset: i8,
    beta_offset_div2: i8,
    tc_offset_div2: i8,
    luma_log2_denom: u8,
    delta_chroma_log2_denom: i8,
    weights: [Weights; 2],
    five_minus_max_num_merge_cand: u8,
    num_entry_points: u16,
    entry_offset_to_subset_array: u16,
    num_emulation_bytes: u16,
    reserved: [u32; 2],
}

/// One list's explicit weights (in va.h: delta_luma_weight_l0 ... ChromaOffsetL0).
#[repr(C)]
#[derive(Clone, Copy)]
struct Weights {
    delta_luma_weight: [i8; 15],
    luma_offset: [i8; 15],
    delta_chroma_weight: [[i8; 2]; 15],
    chroma_offset: [[i8; 2]; 15],
}

// Sizes and places as a C compiler gives them for va.h's own structures.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<Picture>() == 28);
    assert!(size_of::<PictureParams>() == 604);
    assert!(offset_of!(PictureParams, width) == 448);
    assert!(offset_of!(PictureParams, pic_fields) == 452);
    assert!(offset_of!(PictureParams, init_qp_minus26) == 469);
    assert!(offset_of!(PictureParams, column_width_minus1) == 476);
    assert!(offset_of!(PictureParams, row_height_minus1) == 514);
    assert!(offset_of!(PictureParams, slice_parsing_fields) == 556);
    assert!(offset_of!(PictureParams, num_extra_slice_header_bits) == 567);
    assert!(offset_of!(PictureParams, st_rps_bits) == 568);
    assert!(size_of::<IqMatrix>() == 1016);
    assert!(offset_of!(IqMatrix, list32) == 864);
    assert!(offset_of!(IqMatrix, dc16) == 992);
    assert!(size_of::<SliceParams>() == 264);
    assert!(offset_of!(SliceParams, lists) == 20);
    assert!(offset_of!(SliceParams, flags) == 52);
    assert!(offset_of!(SliceParams, luma_log2_denom) == 64);
    assert!(offset_of!(SliceParams, weights) == 66);
    assert!(offset_of!(SliceParams, weights) + size_of::<Weights>() == 156);
    assert!(offset_of!(SliceParams, five_minus_max_num_merge_cand) == 246);
    assert!(offset_of!(SliceParams, num_entry_points) == 248);
    assert!(offset_of!(SliceParams, num_emulation_bytes) == 252);
};

/// Flags packed from bit 0 up.
fn bits(flags: &[bool]) -> u32 {
    flags.iter().enumerate().map(|(i, f)| (*f as u32) << i).sum()
}

/// The lists row by row, as va_dec_hevc.h asks (the card's driver puts them in its own order).
fn iq_matrix(s: &ScalingList) -> IqMatrix {
    let mut list4 = [[0; 16]; 6];
    for (d, l) in list4.iter_mut().zip(&s.lists[0]) {
        d.copy_from_slice(&l[..16]);
    }
    IqMatrix { list4, list8: s.lists[1], list16: s.lists[2], list32: [s.lists[3][0], s.lists[3][3]], dc16: s.dc[2], dc32: [s.dc[3][0], s.dc[3][3]], reserved: [0; 4] }
}

/// Hands `pic` to the card, decoded into `target`; `surface` names the
/// picture on the card holding a reference (None: it is missing), `stand_in`
/// one to use for a missing reference the picture does need.
pub fn submit(s: &Session, pic: &PicPlan, target: usize, surface: &dyn Fn(i32) -> Option<u32>, stand_in: u32) -> Result<(), String> {
    let (sps, pps) = (&pic.sps, &pic.pps);
    let first = &pic.slices.first().ok_or("HEVC picture without slices")?.sh;
    // SAFETY: plain numbers, for which all zero bytes are a value (and the padding is then set too).
    let mut pp: PictureParams = unsafe { std::mem::zeroed() };
    pp.current = Picture { picture_id: s.surface(target), poc: pic.poc, flags: 0, reserved: [0; 4] };
    pp.references = [NO_PICTURE; 15];
    // (References kept only for later pictures and missing are left out.)
    let mut place = [0xFF; 16];
    let used = pic.refs.iter().enumerate().filter_map(|(i, r)| Some((i, r, surface(r.id).or((r.before || r.after || r.long_now).then_some(stand_in))?)));
    for (k, (d, (i, r, surface))) in pp.references.iter_mut().zip(used).enumerate() {
        place[i] = k as u8;
        let sets = [(r.long, PIC_LONG), (r.before, SET_BEFORE), (r.after, SET_AFTER), (r.long_now, SET_LONG)];
        *d = Picture { picture_id: surface, poc: r.poc, flags: sets.iter().filter(|x| x.0).map(|x| x.1).sum(), reserved: [0; 4] };
    }
    (pp.width, pp.height) = (sps.width as u16, sps.height as u16);
    pp.pic_fields = sps.chroma_format_idc
        | bits(&[
            sps.separate_colour_plane,
            sps.pcm.is_some(),
            sps.scaling_list.is_some(),
            pps.transform_skip,
            sps.amp,
            sps.strong_intra_smoothing,
            pps.sign_data_hiding,
            pps.constrained_intra_pred,
            pps.cu_qp_delta_depth.is_some(),
            pps.weighted_pred,
            pps.weighted_bipred,
            pps.transquant_bypass,
            pps.tiles,
            pps.entropy_coding_sync,
            pps.loop_filter_across_slices,
            pps.loop_filter_across_tiles,
            sps.pcm.as_ref().is_some_and(|p| p.loop_filter_disabled),
        ]) << 2;
    pp.max_dec_pic_buffering_minus1 = (sps.max_dec_pic_buffering - 1) as u8;
    pp.bit_depth_luma_minus8 = (sps.bit_depth - 8) as u8;
    pp.bit_depth_chroma_minus8 = (sps.bit_depth_c - 8) as u8;
    if let Some(p) = &sps.pcm {
        pp.pcm_bit_depth_luma_minus1 = (p.bit_depth - 1) as u8;
        pp.pcm_bit_depth_chroma_minus1 = (p.bit_depth_c - 1) as u8;
        pp.log2_min_pcm_minus3 = (p.log2_min - 3) as u8;
        pp.log2_diff_max_min_pcm = (p.log2_max - p.log2_min) as u8;
    }
    pp.log2_min_cb_minus3 = (sps.log2_min_cb - 3) as u8;
    pp.log2_diff_max_min_cb = (sps.log2_ctb - sps.log2_min_cb) as u8;
    pp.log2_min_tb_minus2 = (sps.log2_min_tb - 2) as u8;
    pp.log2_diff_max_min_tb = (sps.log2_max_tb - sps.log2_min_tb) as u8;
    pp.max_th_depth_intra = sps.max_th_depth_intra as u8;
    pp.max_th_depth_inter = sps.max_th_depth_inter as u8;
    pp.init_qp_minus26 = (pps.init_qp - 26) as i8;
    pp.diff_cu_qp_delta_depth = pps.cu_qp_delta_depth.unwrap_or(0) as u8;
    pp.cb_qp_offset = pps.cb_qp_offset as i8;
    pp.cr_qp_offset = pps.cr_qp_offset as i8;
    pp.log2_parallel_merge_level_minus2 = (pps.log2_parallel_merge_level - 2) as u8;
    pp.tile_columns_minus1 = (pps.col_widths.len() - 1) as u8;
    pp.tile_rows_minus1 = (pps.row_heights.len() - 1) as u8;
    for (d, v) in pp.column_width_minus1.iter_mut().zip(&pps.col_widths) {
        *d = (v - 1) as u16;
    }
    for (d, v) in pp.row_height_minus1.iter_mut().zip(&pps.row_heights) {
        *d = (v - 1) as u16;
    }
    pp.slice_parsing_fields = bits(&[
        pps.lists_modification_present,
        sps.long_term.is_some(),
        sps.temporal_mvp,
        pps.cabac_init_present,
        pps.output_flag_present,
        pps.dependent_slice_segments,
        pps.slice_chroma_qp_offsets_present,
        sps.sao,
        pps.deblocking_override_enabled,
        pps.deblocking_disabled,
        pps.slice_header_extension_present,
        first.is_irap(),
        first.is_idr(),
        pic.slices.iter().all(|s| s.sh.slice_type == SliceType::I),
    ]);
    pp.log2_max_poc_lsb_minus4 = (sps.log2_max_poc_lsb - 4) as u8;
    pp.num_short_term_sets = sps.st_rps.len() as u8;
    pp.num_long_term_sps = sps.long_term.as_ref().map_or(0, Vec::len) as u8;
    pp.num_ref_idx_l0_default_minus1 = (pps.num_ref_idx_default[0] - 1) as u8;
    pp.num_ref_idx_l1_default_minus1 = (pps.num_ref_idx_default[1] - 1) as u8;
    pp.beta_offset_div2 = (pps.beta_offset / 2) as i8;
    pp.tc_offset_div2 = (pps.tc_offset / 2) as i8;
    pp.num_extra_slice_header_bits = pps.num_extra_slice_header_bits as u8;
    pp.st_rps_bits = first.st_rps_bits as u32;

    let last = pic.slices.len() - 1;
    let params: Vec<SliceParams> = pic
        .slices
        .iter()
        .enumerate()
        .map(|(i, sl)| {
            let sh = &sl.sh;
            // SAFETY: as above.
            let mut p: SliceParams = unsafe { std::mem::zeroed() };
            p.data_size = sl.nal.len() as u32;
            p.data_byte_offset = sl.data_offset as u32;
            p.segment_address = sh.address;
            p.lists = [[0xFF; 15]; 2];
            for (d, l) in p.lists.iter_mut().zip(&sl.lists) {
                for (d, i) in d.iter_mut().zip(l) {
                    *d = place[*i as usize];
                }
            }
            p.flags = bits(&[i == last, sh.dependent])
                | (sh.slice_type as u32) << 2
                | bits(&[
                    sh.sao_luma,
                    sh.sao_chroma,
                    sh.mvd_l1_zero,
                    sh.cabac_init,
                    sh.temporal_mvp,
                    sh.deblocking_disabled,
                    sh.collocated_from_l0,
                    sh.loop_filter_across_slices,
                ]) << 6;
            p.collocated_ref_idx = if sh.temporal_mvp { sh.collocated_ref_idx as u8 } else { 0xFF };
            p.num_ref_idx_minus1 = sh.num_ref_idx.map(|n| n.saturating_sub(1) as u8);
            p.qp_delta = (sh.qp - pps.init_qp) as i8;
            p.cb_qp_offset = sh.cb_qp_offset as i8;
            p.cr_qp_offset = sh.cr_qp_offset as i8;
            p.beta_offset_div2 = (sh.beta_offset / 2) as i8;
            p.tc_offset_div2 = (sh.tc_offset / 2) as i8;
            if let Some(w) = &sh.weights {
                p.luma_log2_denom = w.luma_log2_denom as u8;
                p.delta_chroma_log2_denom = (w.chroma_log2_denom as i32 - w.luma_log2_denom as i32) as i8;
                for (d, list) in p.weights.iter_mut().zip(&w.w) {
                    for (k, (lw, lo, c)) in list.iter().enumerate() {
                        d.delta_luma_weight[k] = (lw - (1 << w.luma_log2_denom)) as i8;
                        d.luma_offset[k] = *lo as i8;
                        d.delta_chroma_weight[k] = c.map(|c| (c.0 - (1 << w.chroma_log2_denom)) as i8);
                        d.chroma_offset[k] = c.map(|c| c.1 as i8);
                    }
                }
            }
            p.five_minus_max_num_merge_cand = (5 - sh.max_num_merge_cand) as u8;
            p.num_entry_points = sh.entry_points.len() as u16;
            p.num_emulation_bytes = sl.removed as u16;
            p
        })
        .collect();
    let slices: Vec<SliceBuffers> = params.iter().zip(&pic.slices).map(|(p, sl)| SliceBuffers { params: bytes_of(p), count: 1, data: &sl.nal }).collect();
    let iq = sps.scaling_list.as_ref().map(|s| iq_matrix(pps.scaling_list.as_ref().unwrap_or(s)));
    let mut buffers = vec![(vaapi::PICTURE_PARAMS, bytes_of(&pp))];
    if let Some(iq) = &iq {
        buffers.push((vaapi::IQ_MATRIX, bytes_of(iq)));
    }
    s.decode(target, &buffers, &slices)
}
