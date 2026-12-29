// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AV1 decoder stage 4: inter frames (AV1 spec 5.11.7 - 5.11.30, 7.10.2,
//! 7.11.3). Mode info for inter frames, reference frame selection, motion
//! vector prediction (the "find MV stack" process), motion vector reading and
//! motion compensated prediction (8-tap sub-pixel filters, compound average).
//!
//! Like the intra stages, names follow the specification so each step can be
//! checked against it. Overlapped motion (OBMC), warped motion (local and
//! global, 7.10.4, 7.11.3.5 - 7.11.3.10) and temporal motion vector
//! projection (7.9, 7.10.2.5-6, 7.19-7.20) are decoded, as are masked /
//! distance compound, inter-intra and skip mode (checked against libaom
//! streams that force each tool on).

use super::*;
use std::sync::Arc;

/// Largest reference MV component that can be saved for temporal projection (3. Symbols).
const REFMVS_LIMIT: i32 = (1 << 12) - 1;

/// Saved motion vectors and reference frames for temporal MV projection
/// (7.19 motion field motion vector storage, 7.20 reference frame update),
/// kept per reference slot between frames.
#[derive(Clone)]
pub(crate) struct SavedMotionField {
    mi_rows: usize,
    mi_cols: usize,
    is_intra: bool,
    order_hints: [u32; 8],
    /// MfRefFrames, one per mi position (NONE where not saved).
    ref_frames: Vec<i8>,
    /// MfMvs, one per mi position.
    mvs: Vec<[i32; 2]>,
    /// SavedSegmentIds (7.20), one per mi position.
    segment_ids: Vec<u8>,
}

impl SavedMotionField {
    /// The saved segmentation map, if it was made at this size.
    pub(super) fn segment_ids_for(&self, mi_rows: usize, mi_cols: usize) -> Option<&[u8]> {
        (self.mi_rows == mi_rows && self.mi_cols == mi_cols && self.segment_ids.len() == mi_rows * mi_cols).then_some(&self.segment_ids[..])
    }
}

/// Get relative distance process (5.9.3): signed order-hint distance a - b.
fn get_relative_dist(seq: &SequenceHeader, a: u32, b: u32) -> i32 {
    if !seq.enable_order_hint {
        return 0;
    }
    let bits = seq.order_hint_bits as u32;
    let diff = a as i32 - b as i32;
    let m = 1i32 << (bits - 1);
    (diff & (m - 1)) - (diff & m)
}

/// Get MV projection process (7.9.3).
fn get_mv_projection(mv: [i32; 2], numerator: i32, denominator: i32) -> [i32; 2] {
    let clipped_denom = denominator.min(MAX_FRAME_DISTANCE);
    let clipped_num = numerator.clamp(-MAX_FRAME_DISTANCE, MAX_FRAME_DISTANCE);
    let mut out = [0i32; 2];
    for i in 0..2 {
        let scaled = round2signed(mv[i] as i64 * clipped_num as i64 * Div_Mult[clipped_denom as usize] as i64, 14);
        out[i] = scaled.clamp(-(1i64 << 14) + 1, (1i64 << 14) - 1) as i32;
    }
    out
}

/// project() helper used by the get block position process (7.9.4).
fn project(v8: i32, delta: i32, dst_sign: i32, max8: i32, max_off8: i32, pos_valid: &mut bool) -> i32 {
    let base8 = (v8 >> 3) << 3;
    let offset8 = if delta >= 0 { delta >> (3 + 1 + MI_SIZE_LOG2) } else { -((-delta) >> (3 + 1 + MI_SIZE_LOG2)) };
    let v8 = v8 + dst_sign * offset8;
    if v8 < 0 || v8 >= max8 || v8 < base8 - max_off8 || v8 >= base8 + 8 + max_off8 {
        *pos_valid = false;
    }
    v8
}

/// Get block position process (7.9.4).
fn get_block_position(x8: i32, y8: i32, dst_sign: i32, proj_mv: [i32; 2], h8: i32, w8: i32) -> (bool, i32, i32) {
    let mut pos_valid = true;
    let pos_y8 = project(y8, proj_mv[0], dst_sign, h8, MAX_OFFSET_HEIGHT, &mut pos_valid);
    let pos_x8 = project(x8, proj_mv[1], dst_sign, w8, MAX_OFFSET_WIDTH, &mut pos_valid);
    (pos_valid, pos_y8, pos_x8)
}

/// RefFrame value "none" (no second reference).
pub(super) const NONE: i8 = -1;
/// RefFrames entry not yet written in this frame.
pub(super) const UNWRITTEN: i8 = -2;
const INTRA: i8 = INTRA_FRAME as i8;

const NEAREST_MV: usize = NEARESTMV as usize;
const NEAR_MV: usize = NEARMV as usize;
const GLOBAL_MV: usize = GLOBALMV as usize;
const NEW_MV: usize = NEWMV as usize;
const NEAREST_NEAREST: usize = NEAREST_NEARESTMV as usize;
const NEAR_NEAR: usize = NEAR_NEARMV as usize;
const NEAREST_NEW: usize = NEAREST_NEWMV as usize;
const NEW_NEAREST: usize = NEW_NEARESTMV as usize;
const NEAR_NEW: usize = NEAR_NEWMV as usize;
const NEW_NEAR: usize = NEW_NEARMV as usize;
const GLOBAL_GLOBAL: usize = GLOBAL_GLOBALMV as usize;
const NEW_NEW: usize = NEW_NEWMV as usize;

const STACK: usize = MAX_REF_MV_STACK_SIZE as usize;

/// Inter state of the block being decoded.
#[derive(Clone, Default)]
pub(super) struct InterBlock {
    pub ref_frame: [i8; 2],
    pub mv: [[i32; 2]; 2],
    pred_mv: [[i32; 2]; 2],
    pub interp_filter: [u8; 2],
    // find_mv_stack outputs
    num_mv_found: usize,
    new_mv_count: usize,
    ref_stack_mv: [[[i32; 2]; 2]; STACK + 1],
    weight_stack: [u32; STACK + 1],
    global_mvs: [[i32; 2]; 2],
    found_match: bool,
    close_matches: u32,
    total_matches: u32,
    new_mv_ctx: usize,
    ref_mv_ctx: usize,
    zero_mv_ctx: usize,
    drl_ctx_stack: [u8; STACK + 1],
    ref_mv_idx: usize,
    // neighbours (contexts)
    left_ref: [i8; 2],
    above_ref: [i8; 2],
    left_intra: bool,
    above_intra: bool,
    left_single: bool,
    above_single: bool,
    // motion mode (SIMPLE, OBMC, LOCALWARP) and the warp samples / parameters
    pub motion_mode: u8,
    num_samples: usize,
    num_samples_scanned: usize,
    cand_list: [[i32; 4]; LEAST_SQUARES_SAMPLES_MAX as usize],
    local_warp: [i32; 6],
    local_valid: bool,
    // inter-intra and compound type (5.11.25, 5.11.28)
    pub interintra: bool,
    interintra_mode: usize,
    wedge_interintra: bool,
    wedge_index: usize,
    wedge_sign: usize,
    pub comp_group_idx: bool,
    pub compound_idx: bool,
    compound_type: u8,
    mask_type: bool,
}

fn has_newmv(mode: usize) -> bool {
    matches!(mode, NEW_MV | NEW_NEW | NEAR_NEW | NEW_NEAR | NEAREST_NEW | NEW_NEAREST)
}

fn check_backward(r: i8) -> bool {
    r >= BWDREF_FRAME as i8 && r <= ALTREF_FRAME as i8
}

fn ref_count_ctx(c0: u32, c1: u32) -> usize {
    match c0.cmp(&c1) {
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => 1,
        std::cmp::Ordering::Greater => 2,
    }
}

impl<'a> FrameDecoder<'a> {
    // ----- frame level -------------------------------------------------------

    /// Inter tools these stages do not decode yet: refuse the frame up front.
    pub(super) fn check_inter_support_if(&self, inter: bool) -> DResult<()> {
        if inter {
            self.check_inter_support()
        } else {
            Ok(())
        }
    }

    pub(super) fn check_inter_support(&self) -> DResult<()> {
        for r in LAST_FRAME as usize..=ALTREF_FRAME as usize {
            if self.refs[r].is_none() {
                return Err("an inter frame refers to a missing reference frame".into());
            }
        }
        Ok(())
    }

    /// Motion field motion vector storage process (7.19): MfRefFrames / MfMvs
    /// for this frame, saved so a future frame's temporal scan can project
    /// through it.
    pub(super) fn save_motion_field(&self) -> SavedMotionField {
        let fh = self.fh;
        let n = self.mi_rows * self.mi_cols;
        let mut ref_frames = vec![NONE; n];
        let mut mvs = vec![[0i32; 2]; n];
        for pos in 0..n {
            for list in 0..2 {
                let r = self.ref_frames[pos][list];
                if r > INTRA {
                    let dist = get_relative_dist(self.seq, fh.order_hints[r as usize], fh.order_hint);
                    if dist < 0 {
                        let mv = self.mvs[pos][list];
                        if mv[0].abs() <= REFMVS_LIMIT && mv[1].abs() <= REFMVS_LIMIT {
                            ref_frames[pos] = r;
                            mvs[pos] = mv;
                        }
                    }
                }
            }
        }
        SavedMotionField { mi_rows: self.mi_rows, mi_cols: self.mi_cols, is_intra: self.frame_is_intra, order_hints: fh.order_hints, ref_frames, mvs, segment_ids: self.segment_ids.clone() }
    }

    /// Motion field estimation process (7.9): MotionFieldMvs for this frame,
    /// projected from the saved motion vectors of its reference frames.
    pub(super) fn motion_field_estimation(&mut self, ref_mf: &[Option<Arc<SavedMotionField>>; 8]) {
        let fh = self.fh;
        let w8 = self.mi_cols >> 1;
        let h8 = self.mi_rows >> 1;
        for r in LAST_FRAME as usize..=ALTREF_FRAME as usize {
            self.motion_field_mvs[r] = vec![[-1 << 15; 2]; w8 * h8];
        }
        let use_last = ref_mf[LAST_FRAME as usize].as_ref().is_some_and(|m| m.order_hints[ALTREF_FRAME as usize] != fh.order_hints[GOLDEN_FRAME as usize]);
        if use_last {
            self.projection(ref_mf, LAST_FRAME as usize, -1);
        }
        let mut ref_stamp = MFMV_STACK_SIZE - 2;
        let use_bwd = get_relative_dist(self.seq, fh.order_hints[BWDREF_FRAME as usize], fh.order_hint) > 0;
        if use_bwd && self.projection(ref_mf, BWDREF_FRAME as usize, 1) {
            ref_stamp -= 1;
        }
        let use_alt2 = get_relative_dist(self.seq, fh.order_hints[ALTREF2_FRAME as usize], fh.order_hint) > 0;
        if use_alt2 && self.projection(ref_mf, ALTREF2_FRAME as usize, 1) {
            ref_stamp -= 1;
        }
        let use_alt = get_relative_dist(self.seq, fh.order_hints[ALTREF_FRAME as usize], fh.order_hint) > 0;
        if use_alt && ref_stamp >= 0 && self.projection(ref_mf, ALTREF_FRAME as usize, 1) {
            ref_stamp -= 1;
        }
        if ref_stamp >= 0 {
            self.projection(ref_mf, LAST2_FRAME as usize, -1);
        }
    }

    /// Projection process (7.9.2): projects `src`'s saved motion field onto
    /// this frame's MotionFieldMvs grid, for every reference frame type.
    fn projection(&mut self, ref_mf: &[Option<Arc<SavedMotionField>>; 8], src: usize, dst_sign: i32) -> bool {
        let fh = self.fh;
        let w8 = (self.mi_cols >> 1) as i32;
        let h8 = (self.mi_rows >> 1) as i32;
        let Some(mf) = ref_mf[src].clone() else { return false };
        if mf.mi_rows != self.mi_rows || mf.mi_cols != self.mi_cols || mf.is_intra {
            return false;
        }
        for y8 in 0..h8 {
            for x8 in 0..w8 {
                let row = (2 * y8 + 1) as usize;
                let col = (2 * x8 + 1) as usize;
                let pos = row * mf.mi_cols + col;
                let src_ref = mf.ref_frames[pos];
                if src_ref <= INTRA {
                    continue;
                }
                let ref_to_cur = get_relative_dist(self.seq, fh.order_hints[src], fh.order_hint);
                let ref_offset = get_relative_dist(self.seq, fh.order_hints[src], mf.order_hints[src_ref as usize]);
                let pos_valid = ref_to_cur.abs() <= MAX_FRAME_DISTANCE && ref_offset.abs() <= MAX_FRAME_DISTANCE && ref_offset > 0;
                if !pos_valid {
                    continue;
                }
                let mv = mf.mvs[pos];
                let proj_mv = get_mv_projection(mv, ref_to_cur * dst_sign, ref_offset);
                let (ok, pos_y8, pos_x8) = get_block_position(x8, y8, dst_sign, proj_mv, h8, w8);
                if !ok {
                    continue;
                }
                for dst in LAST_FRAME as usize..=ALTREF_FRAME as usize {
                    let ref_to_dst = get_relative_dist(self.seq, fh.order_hint, fh.order_hints[dst]);
                    let proj_mv2 = get_mv_projection(mv, ref_to_dst, ref_offset);
                    self.motion_field_mvs[dst][(pos_y8 * w8 + pos_x8) as usize] = proj_mv2;
                }
            }
        }
        true
    }

    // ----- mode info (5.11.18) -------------------------------------------------

    pub(super) fn inter_frame_mode_info(&mut self, sd: &mut SymbolDecoder) -> DResult<()> {
        let (r, c) = (self.mi_row, self.mi_col);
        let left = if self.avail_l { self.ref_frames[self.mi(r, c - 1)] } else { [INTRA, NONE] };
        let above = if self.avail_u { self.ref_frames[self.mi(r - 1, c)] } else { [INTRA, NONE] };
        {
            let ib = &mut self.ib;
            ib.left_ref = left;
            ib.above_ref = above;
            ib.left_intra = left[0] <= INTRA;
            ib.above_intra = above[0] <= INTRA;
            ib.left_single = left[1] <= INTRA;
            ib.above_single = above[1] <= INTRA;
        }
        self.use_intrabc = false;
        self.skip = false;
        self.inter_segment_id(sd, true);
        // read_skip_mode (5.11.21).
        self.skip_mode = false;
        let seg_blocks_skip_mode = self.seg_feature_active(SEG_LVL_SKIP as usize) || self.seg_feature_active(SEG_LVL_REF_FRAME as usize) || self.seg_feature_active(SEG_LVL_GLOBALMV as usize);
        if !seg_blocks_skip_mode && self.fh.skip_mode_present && block_width(self.mi_size) >= 8 && block_height(self.mi_size) >= 8 {
            let mut ctx = 0usize;
            if self.avail_u {
                ctx += self.skip_modes[self.mi(r - 1, c)] as usize;
            }
            if self.avail_l {
                ctx += self.skip_modes[self.mi(r, c - 1)] as usize;
            }
            self.skip_mode = sd.read_symbol(&mut self.cdf.skip_mode[ctx]) == 1;
        }
        if self.skip_mode || (self.fh.seg_id_pre_skip && self.seg_feature_active(SEG_LVL_SKIP as usize)) {
            self.skip = true;
        } else {
            let mut ctx = 0;
            if self.avail_u {
                ctx += self.skips[self.mi(r - 1, c)] as usize;
            }
            if self.avail_l {
                ctx += self.skips[self.mi(r, c - 1)] as usize;
            }
            self.skip = sd.read_symbol(&mut self.cdf.skip[ctx]) == 1;
        }
        if !self.fh.seg_id_pre_skip {
            self.inter_segment_id(sd, false);
        }
        self.lossless = self.fh.lossless[self.segment_id];
        self.read_cdef(sd);
        self.read_delta_qindex(sd);
        self.read_delta_lf(sd);
        self.read_deltas = false;
        // read_is_inter
        if self.skip_mode {
            self.is_inter = true;
        } else if self.seg_feature_active(SEG_LVL_REF_FRAME as usize) {
            self.is_inter = self.fh.feature_data[self.segment_id][SEG_LVL_REF_FRAME as usize] != INTRA_FRAME;
        } else if self.seg_feature_active(SEG_LVL_GLOBALMV as usize) {
            self.is_inter = true;
        } else {
            let ib = &self.ib;
            let ctx = if self.avail_u && self.avail_l {
                if ib.left_intra && ib.above_intra {
                    3
                } else {
                    (ib.left_intra || ib.above_intra) as usize
                }
            } else if self.avail_u || self.avail_l {
                2 * (if self.avail_u { ib.above_intra } else { ib.left_intra }) as usize
            } else {
                0
            };
            self.is_inter = sd.read_symbol(&mut self.cdf.is_inter[ctx]) == 1;
        }
        if self.is_inter {
            self.inter_block_mode_info(sd)
        } else {
            self.intra_block_mode_info(sd)
        }
    }

    fn intra_block_mode_info(&mut self, sd: &mut SymbolDecoder) -> DResult<()> {
        self.ib.ref_frame = [INTRA, NONE];
        self.ib.mv = [[0; 2]; 2];
        let ctx = Size_Group[self.mi_size] as usize;
        self.y_mode = sd.read_symbol(&mut self.cdf.y_mode[ctx]);
        self.read_intra_rest(sd)
    }

    // ----- reference frames (5.11.25) ------------------------------------------

    fn count_refs(&self, frame: i32) -> u32 {
        let f = frame as i8;
        let mut c = 0;
        if self.avail_u {
            c += (self.ib.above_ref[0] == f) as u32 + (self.ib.above_ref[1] == f) as u32;
        }
        if self.avail_l {
            c += (self.ib.left_ref[0] == f) as u32 + (self.ib.left_ref[1] == f) as u32;
        }
        c
    }

    fn ctx_single_p1(&self) -> usize {
        let fwd = self.count_refs(LAST_FRAME) + self.count_refs(LAST2_FRAME) + self.count_refs(LAST3_FRAME) + self.count_refs(GOLDEN_FRAME);
        let bwd = self.count_refs(BWDREF_FRAME) + self.count_refs(ALTREF2_FRAME) + self.count_refs(ALTREF_FRAME);
        ref_count_ctx(fwd, bwd)
    }
    fn ctx_comp_ref(&self) -> usize {
        ref_count_ctx(self.count_refs(LAST_FRAME) + self.count_refs(LAST2_FRAME), self.count_refs(LAST3_FRAME) + self.count_refs(GOLDEN_FRAME))
    }
    fn ctx_comp_ref_p1(&self) -> usize {
        ref_count_ctx(self.count_refs(LAST_FRAME), self.count_refs(LAST2_FRAME))
    }
    fn ctx_comp_ref_p2(&self) -> usize {
        ref_count_ctx(self.count_refs(LAST3_FRAME), self.count_refs(GOLDEN_FRAME))
    }
    fn ctx_comp_bwdref(&self) -> usize {
        ref_count_ctx(self.count_refs(BWDREF_FRAME) + self.count_refs(ALTREF2_FRAME), self.count_refs(ALTREF_FRAME))
    }
    fn ctx_comp_bwdref_p1(&self) -> usize {
        ref_count_ctx(self.count_refs(BWDREF_FRAME), self.count_refs(ALTREF2_FRAME))
    }
    fn ctx_uni_comp_ref_p1(&self) -> usize {
        ref_count_ctx(self.count_refs(LAST2_FRAME), self.count_refs(LAST3_FRAME) + self.count_refs(GOLDEN_FRAME))
    }

    fn ctx_comp_mode(&self) -> usize {
        let ib = &self.ib;
        if self.avail_u && self.avail_l {
            if ib.above_single && ib.left_single {
                (check_backward(ib.above_ref[0]) ^ check_backward(ib.left_ref[0])) as usize
            } else if ib.above_single {
                2 + (check_backward(ib.above_ref[0]) || ib.above_intra) as usize
            } else if ib.left_single {
                2 + (check_backward(ib.left_ref[0]) || ib.left_intra) as usize
            } else {
                4
            }
        } else if self.avail_u {
            if ib.above_single {
                check_backward(ib.above_ref[0]) as usize
            } else {
                3
            }
        } else if self.avail_l {
            if ib.left_single {
                check_backward(ib.left_ref[0]) as usize
            } else {
                3
            }
        } else {
            1
        }
    }

    fn ctx_comp_ref_type(&self) -> usize {
        let ib = &self.ib;
        let samedir = |a: i8, b: i8| (a >= BWDREF_FRAME as i8) == (b >= BWDREF_FRAME as i8);
        let (above0, above1, left0, left1) = (ib.above_ref[0], ib.above_ref[1], ib.left_ref[0], ib.left_ref[1]);
        let above_comp = self.avail_u && !ib.above_intra && !ib.above_single;
        let left_comp = self.avail_l && !ib.left_intra && !ib.left_single;
        let above_uni = above_comp && samedir(above0, above1);
        let left_uni = left_comp && samedir(left0, left1);
        if self.avail_u && !ib.above_intra && self.avail_l && !ib.left_intra {
            let sd = samedir(above0, left0) as usize;
            if !above_comp && !left_comp {
                1 + 2 * sd
            } else if !above_comp {
                if !left_uni {
                    1
                } else {
                    3 + sd
                }
            } else if !left_comp {
                if !above_uni {
                    1
                } else {
                    3 + sd
                }
            } else if !above_uni && !left_uni {
                0
            } else if !above_uni || !left_uni {
                2
            } else {
                3 + ((above0 == BWDREF_FRAME as i8) == (left0 == BWDREF_FRAME as i8)) as usize
            }
        } else if self.avail_u && self.avail_l {
            if above_comp {
                1 + 2 * above_uni as usize
            } else if left_comp {
                1 + 2 * left_uni as usize
            } else {
                2
            }
        } else if above_comp {
            4 * above_uni as usize
        } else if left_comp {
            4 * left_uni as usize
        } else {
            2
        }
    }

    fn read_ref_frames(&mut self, sd: &mut SymbolDecoder) {
        if self.skip_mode {
            self.ib.ref_frame = [self.fh.skip_mode_frame[0] as i8, self.fh.skip_mode_frame[1] as i8];
            return;
        }
        if self.seg_feature_active(SEG_LVL_REF_FRAME as usize) {
            self.ib.ref_frame = [self.fh.feature_data[self.segment_id][SEG_LVL_REF_FRAME as usize] as i8, NONE];
            return;
        }
        if self.seg_feature_active(SEG_LVL_SKIP as usize) || self.seg_feature_active(SEG_LVL_GLOBALMV as usize) {
            self.ib.ref_frame = [LAST_FRAME as i8, NONE];
            return;
        }
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as usize;
        let comp_mode = if self.fh.reference_select && bw4.min(bh4) >= 2 {
            let ctx = self.ctx_comp_mode();
            sd.read_symbol(&mut self.cdf.comp_mode[ctx])
        } else {
            0
        };
        let f = |v: i32| v as i8;
        if comp_mode == COMPOUND_REFERENCE as usize {
            let ctx = self.ctx_comp_ref_type();
            let comp_ref_type = sd.read_symbol(&mut self.cdf.comp_ref_type[ctx]);
            if comp_ref_type == 0 {
                // UNIDIR_COMP_REFERENCE
                let ctx = self.ctx_single_p1();
                if sd.read_symbol(&mut self.cdf.uni_comp_ref[ctx][0]) == 1 {
                    self.ib.ref_frame = [f(BWDREF_FRAME), f(ALTREF_FRAME)];
                } else {
                    let ctx1 = self.ctx_uni_comp_ref_p1();
                    if sd.read_symbol(&mut self.cdf.uni_comp_ref[ctx1][1]) == 1 {
                        let ctx2 = self.ctx_comp_ref_p2();
                        if sd.read_symbol(&mut self.cdf.uni_comp_ref[ctx2][2]) == 1 {
                            self.ib.ref_frame = [f(LAST_FRAME), f(GOLDEN_FRAME)];
                        } else {
                            self.ib.ref_frame = [f(LAST_FRAME), f(LAST3_FRAME)];
                        }
                    } else {
                        self.ib.ref_frame = [f(LAST_FRAME), f(LAST2_FRAME)];
                    }
                }
            } else {
                let ctx = self.ctx_comp_ref();
                if sd.read_symbol(&mut self.cdf.comp_ref[ctx][0]) == 0 {
                    let ctx = self.ctx_comp_ref_p1();
                    let p1 = sd.read_symbol(&mut self.cdf.comp_ref[ctx][1]);
                    self.ib.ref_frame[0] = if p1 == 1 { f(LAST2_FRAME) } else { f(LAST_FRAME) };
                } else {
                    let ctx = self.ctx_comp_ref_p2();
                    let p2 = sd.read_symbol(&mut self.cdf.comp_ref[ctx][2]);
                    self.ib.ref_frame[0] = if p2 == 1 { f(GOLDEN_FRAME) } else { f(LAST3_FRAME) };
                }
                let ctx = self.ctx_comp_bwdref();
                if sd.read_symbol(&mut self.cdf.comp_bwd_ref[ctx][0]) == 0 {
                    let ctx = self.ctx_comp_bwdref_p1();
                    let p1 = sd.read_symbol(&mut self.cdf.comp_bwd_ref[ctx][1]);
                    self.ib.ref_frame[1] = if p1 == 1 { f(ALTREF2_FRAME) } else { f(BWDREF_FRAME) };
                } else {
                    self.ib.ref_frame[1] = f(ALTREF_FRAME);
                }
            }
        } else {
            let ctx = self.ctx_single_p1();
            if sd.read_symbol(&mut self.cdf.single_ref[ctx][0]) == 1 {
                let ctx = self.ctx_comp_bwdref();
                if sd.read_symbol(&mut self.cdf.single_ref[ctx][1]) == 0 {
                    let ctx = self.ctx_comp_bwdref_p1();
                    let p6 = sd.read_symbol(&mut self.cdf.single_ref[ctx][5]);
                    self.ib.ref_frame[0] = if p6 == 1 { f(ALTREF2_FRAME) } else { f(BWDREF_FRAME) };
                } else {
                    self.ib.ref_frame[0] = f(ALTREF_FRAME);
                }
            } else {
                let ctx = self.ctx_comp_ref();
                if sd.read_symbol(&mut self.cdf.single_ref[ctx][2]) == 1 {
                    let ctx = self.ctx_comp_ref_p2();
                    let p5 = sd.read_symbol(&mut self.cdf.single_ref[ctx][4]);
                    self.ib.ref_frame[0] = if p5 == 1 { f(GOLDEN_FRAME) } else { f(LAST3_FRAME) };
                } else {
                    let ctx = self.ctx_comp_ref_p1();
                    let p4 = sd.read_symbol(&mut self.cdf.single_ref[ctx][3]);
                    self.ib.ref_frame[0] = if p4 == 1 { f(LAST2_FRAME) } else { f(LAST_FRAME) };
                }
            }
            self.ib.ref_frame[1] = NONE;
        }
    }

    // ----- inter block mode info (5.11.23) ---------------------------------------

    fn inter_block_mode_info(&mut self, sd: &mut SymbolDecoder) -> DResult<()> {
        // Inter blocks have no palette (5.11.23).
        self.palette_size_y = 0;
        self.palette_size_uv = 0;
        self.read_ref_frames(sd);
        let is_compound = self.ib.ref_frame[1] > INTRA;
        self.find_mv_stack(is_compound);
        self.y_mode = if self.skip_mode {
            NEAREST_NEAREST
        } else if self.seg_feature_active(SEG_LVL_SKIP as usize) || self.seg_feature_active(SEG_LVL_GLOBALMV as usize) {
            GLOBAL_MV
        } else if is_compound {
            let ctx = Compound_Mode_Ctx_Map[self.ib.ref_mv_ctx >> 1][self.ib.new_mv_ctx.min(COMP_NEWMV_CTXS as usize - 1)] as usize;
            NEAREST_NEAREST + sd.read_symbol(&mut self.cdf.compound_mode[ctx])
        } else if sd.read_symbol(&mut self.cdf.new_mv[self.ib.new_mv_ctx]) == 0 {
            NEW_MV
        } else if sd.read_symbol(&mut self.cdf.zero_mv[self.ib.zero_mv_ctx]) == 0 {
            GLOBAL_MV
        } else if sd.read_symbol(&mut self.cdf.ref_mv[self.ib.ref_mv_ctx]) == 0 {
            NEAREST_MV
        } else {
            NEAR_MV
        };
        // drl
        self.ib.ref_mv_idx = 0;
        let has_nearmv = matches!(self.y_mode, NEAR_MV | NEAR_NEAR | NEAR_NEW | NEW_NEAR);
        if self.y_mode == NEW_MV || self.y_mode == NEW_NEW {
            for idx in 0..2 {
                if self.ib.num_mv_found > idx + 1 {
                    let ctx = self.ib.drl_ctx_stack[idx] as usize;
                    let drl = sd.read_symbol(&mut self.cdf.drl_mode[ctx]);
                    if drl == 0 {
                        self.ib.ref_mv_idx = idx;
                        break;
                    }
                    self.ib.ref_mv_idx = idx + 1;
                }
            }
        } else if has_nearmv {
            self.ib.ref_mv_idx = 1;
            for idx in 1..3 {
                if self.ib.num_mv_found > idx + 1 {
                    let ctx = self.ib.drl_ctx_stack[idx] as usize;
                    let drl = sd.read_symbol(&mut self.cdf.drl_mode[ctx]);
                    if drl == 0 {
                        self.ib.ref_mv_idx = idx;
                        break;
                    }
                    self.ib.ref_mv_idx = idx + 1;
                }
            }
        }
        self.assign_mv(sd, is_compound);
        self.read_interintra_mode(sd, is_compound);
        self.read_motion_mode(sd, is_compound);
        self.read_compound_type(sd, is_compound);
        // Interpolation filter.
        if self.fh.interpolation_filter == SWITCHABLE as u32 {
            let dirs = if self.seq.enable_dual_filter { 2 } else { 1 };
            for dir in 0..dirs {
                if self.needs_interp_filter() {
                    let ctx = self.interp_filter_ctx(dir);
                    self.ib.interp_filter[dir] = sd.read_symbol(&mut self.cdf.interp_filter[ctx]) as u8;
                } else {
                    self.ib.interp_filter[dir] = EIGHTTAP as u8;
                }
            }
            if !self.seq.enable_dual_filter {
                self.ib.interp_filter[1] = self.ib.interp_filter[0];
            }
        } else {
            self.ib.interp_filter = [self.fh.interpolation_filter as u8; 2];
        }
        Ok(())
    }

    /// read_interintra_mode (5.11.25).
    fn read_interintra_mode(&mut self, sd: &mut SymbolDecoder, is_compound: bool) {
        self.ib.interintra = false;
        if self.seq.enable_interintra_compound && !is_compound && ({ BLOCK_8X8 }..=BLOCK_32X32 as usize).contains(&self.mi_size) {
            let ctx = Size_Group[self.mi_size] as usize - 1;
            self.ib.interintra = sd.read_symbol(&mut self.cdf.inter_intra[ctx]) == 1;
            if self.ib.interintra {
                self.ib.interintra_mode = sd.read_symbol(&mut self.cdf.inter_intra_mode[ctx]);
                self.ib.ref_frame[1] = INTRA;
                self.angle_delta_y = 0;
                self.angle_delta_uv = 0;
                self.use_filter_intra = false;
                self.ib.wedge_interintra = sd.read_symbol(&mut self.cdf.wedge_inter_intra[self.mi_size]) == 1;
                if self.ib.wedge_interintra {
                    self.ib.wedge_index = sd.read_symbol(&mut self.cdf.wedge_index[self.mi_size]);
                    self.ib.wedge_sign = 0;
                }
            }
        }
    }

    /// read_motion_mode (5.11.27).
    fn read_motion_mode(&mut self, sd: &mut SymbolDecoder, is_compound: bool) {
        self.ib.motion_mode = SIMPLE as u8;
        if self.skip_mode {
            return;
        }
        let fh = self.fh;
        if !fh.is_motion_mode_switchable {
            return;
        }
        if block_width(self.mi_size).min(block_height(self.mi_size)) < 8 {
            return;
        }
        if !fh.force_integer_mv && (self.y_mode == GLOBAL_MV || self.y_mode == GLOBAL_GLOBAL) && fh.gm_type[self.ib.ref_frame[0] as usize] > TRANSLATION as u8 {
            return;
        }
        if is_compound || self.ib.ref_frame[1] == INTRA || !self.has_overlappable_candidates() {
            return;
        }
        self.find_warp_samples();
        if fh.force_integer_mv || self.ib.num_samples == 0 || !fh.allow_warped_motion || self.is_scaled(self.ib.ref_frame[0]) {
            if sd.read_symbol(&mut self.cdf.use_obmc[self.mi_size]) == 1 {
                self.ib.motion_mode = OBMC as u8;
            }
        } else {
            self.ib.motion_mode = sd.read_symbol(&mut self.cdf.motion_mode[self.mi_size]) as u8;
        }
    }

    /// is_scaled (5.11.27): the reference has another size than this frame.
    fn is_scaled(&self, rf: i8) -> bool {
        let (rw, rh) = self.ref_dims[rf as usize];
        let fw = self.fh.frame_width as i64;
        let fhh = self.fh.frame_height as i64;
        let xs = (((rw as i64) << REF_SCALE_SHIFT) + fw / 2) / fw;
        let ys = (((rh as i64) << REF_SCALE_SHIFT) + fhh / 2) / fhh;
        xs != 1 << REF_SCALE_SHIFT || ys != 1 << REF_SCALE_SHIFT
    }

    /// Has overlappable candidates process (7.10.3).
    fn has_overlappable_candidates(&self) -> bool {
        if self.avail_u {
            let w4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
            let mut x4 = self.mi_col;
            while x4 < self.mi_cols.min(self.mi_col + w4) {
                let x5 = (x4 | 1).min(self.mi_cols - 1);
                if self.ref_frames[self.mi(self.mi_row - 1, x5)][0] > INTRA {
                    return true;
                }
                x4 += 2;
            }
        }
        if self.avail_l {
            let h4 = Num_4x4_Blocks_High[self.mi_size] as usize;
            let mut y4 = self.mi_row;
            while y4 < self.mi_rows.min(self.mi_row + h4) {
                let y5 = (y4 | 1).min(self.mi_rows - 1);
                if self.ref_frames[self.mi(y5, self.mi_col - 1)][0] > INTRA {
                    return true;
                }
                y4 += 2;
            }
        }
        false
    }

    /// Find warp samples process (7.10.4).
    fn find_warp_samples(&mut self) {
        self.ib.num_samples = 0;
        self.ib.num_samples_scanned = 0;
        let w4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
        let h4 = Num_4x4_Blocks_High[self.mi_size] as usize;
        let mut do_top_left = true;
        let mut do_top_right = true;
        if self.avail_u {
            let src_w = Num_4x4_Blocks_Wide[self.mi_sizes[self.mi(self.mi_row - 1, self.mi_col)] as usize] as usize;
            if w4 <= src_w {
                let col_offset = -((self.mi_col & (src_w - 1)) as isize);
                if col_offset < 0 {
                    do_top_left = false;
                }
                if col_offset + src_w as isize > w4 as isize {
                    do_top_right = false;
                }
                self.add_sample(-1, 0);
            } else {
                let mut i = 0;
                while i < w4.min(self.mi_cols - self.mi_col) {
                    let src_w = Num_4x4_Blocks_Wide[self.mi_sizes[self.mi(self.mi_row - 1, self.mi_col + i)] as usize] as usize;
                    let step = w4.min(src_w);
                    self.add_sample(-1, i as isize);
                    i += step;
                }
            }
        }
        if self.avail_l {
            let src_h = Num_4x4_Blocks_High[self.mi_sizes[self.mi(self.mi_row, self.mi_col - 1)] as usize] as usize;
            if h4 <= src_h {
                let row_offset = -((self.mi_row & (src_h - 1)) as isize);
                if row_offset < 0 {
                    do_top_left = false;
                }
                self.add_sample(0, -1);
            } else {
                let mut i = 0;
                while i < h4.min(self.mi_rows - self.mi_row) {
                    let src_h = Num_4x4_Blocks_High[self.mi_sizes[self.mi(self.mi_row + i, self.mi_col - 1)] as usize] as usize;
                    let step = h4.min(src_h);
                    self.add_sample(i as isize, -1);
                    i += step;
                }
            }
        }
        if do_top_left {
            self.add_sample(-1, -1);
        }
        if do_top_right && w4.max(h4) <= 16 {
            self.add_sample(-1, w4 as isize);
        }
        if self.ib.num_samples == 0 && self.ib.num_samples_scanned > 0 {
            self.ib.num_samples = 1;
        }
    }

    /// Add sample process (7.10.4.2).
    fn add_sample(&mut self, delta_row: isize, delta_col: isize) {
        if self.ib.num_samples_scanned >= LEAST_SQUARES_SAMPLES_MAX as usize {
            return;
        }
        let mv_row = self.mi_row as isize + delta_row;
        let mv_col = self.mi_col as isize + delta_col;
        if !self.is_inside(mv_row, mv_col) {
            return;
        }
        let k = self.mi(mv_row as usize, mv_col as usize);
        let rf = self.ref_frames[k];
        if rf[0] == UNWRITTEN || rf[0] != self.ib.ref_frame[0] || rf[1] != NONE {
            return;
        }
        let cand_sz = self.mi_sizes[k] as usize;
        let cand_w4 = Num_4x4_Blocks_Wide[cand_sz] as isize;
        let cand_h4 = Num_4x4_Blocks_High[cand_sz] as isize;
        let cand_row = mv_row & !(cand_h4 - 1);
        let cand_col = mv_col & !(cand_w4 - 1);
        let mid_y = cand_row * 4 + cand_h4 * 2 - 1;
        let mid_x = cand_col * 4 + cand_w4 * 2 - 1;
        let threshold = block_width(self.mi_size).max(block_height(self.mi_size)).clamp(16, 112) as i32;
        let cmv = self.mvs[self.mi(cand_row as usize, cand_col as usize)][0];
        let mv_diff_row = (cmv[0] - self.ib.mv[0][0]).abs();
        let mv_diff_col = (cmv[1] - self.ib.mv[0][1]).abs();
        let valid = mv_diff_row + mv_diff_col <= threshold;
        let cand = [(mid_y * 8) as i32, (mid_x * 8) as i32, (mid_y * 8) as i32 + cmv[0], (mid_x * 8) as i32 + cmv[1]];
        self.ib.num_samples_scanned += 1;
        if !valid && self.ib.num_samples_scanned > 1 {
            return;
        }
        self.ib.cand_list[self.ib.num_samples] = cand;
        if valid {
            self.ib.num_samples += 1;
        }
    }

    /// read_compound_type (5.11.28).
    fn read_compound_type(&mut self, sd: &mut SymbolDecoder, is_compound: bool) {
        self.ib.comp_group_idx = false;
        self.ib.compound_idx = true;
        if self.skip_mode {
            self.ib.compound_type = COMPOUND_AVERAGE as u8;
            return;
        }
        if is_compound {
            let n = Wedge_Bits[self.mi_size];
            if self.seq.enable_masked_compound {
                let ctx = self.ctx_comp_group_idx();
                self.ib.comp_group_idx = sd.read_symbol(&mut self.cdf.comp_group_idx[ctx]) == 1;
            }
            self.ib.compound_type = if !self.ib.comp_group_idx {
                if self.seq.enable_jnt_comp {
                    let ctx = self.ctx_compound_idx();
                    self.ib.compound_idx = sd.read_symbol(&mut self.cdf.compound_idx[ctx]) == 1;
                    if self.ib.compound_idx { COMPOUND_AVERAGE as u8 } else { COMPOUND_DISTANCE as u8 }
                } else {
                    COMPOUND_AVERAGE as u8
                }
            } else if n == 0 {
                COMPOUND_DIFFWTD as u8
            } else {
                sd.read_symbol(&mut self.cdf.compound_type[self.mi_size]) as u8
            };
            if self.ib.compound_type == COMPOUND_WEDGE as u8 {
                self.ib.wedge_index = sd.read_symbol(&mut self.cdf.wedge_index[self.mi_size]);
                self.ib.wedge_sign = sd.read_literal(1) as usize;
            } else if self.ib.compound_type == COMPOUND_DIFFWTD as u8 {
                self.ib.mask_type = sd.read_literal(1) == 1;
            }
        } else if self.ib.interintra {
            self.ib.compound_type = if self.ib.wedge_interintra { COMPOUND_WEDGE as u8 } else { COMPOUND_INTRA as u8 };
        } else {
            self.ib.compound_type = COMPOUND_AVERAGE as u8;
        }
    }

    /// CDF selection for comp_group_idx (9. Parsing process).
    fn ctx_comp_group_idx(&self) -> usize {
        let mut ctx = 0usize;
        if self.avail_u {
            if !self.ib.above_single {
                ctx += self.comp_group_idxs[self.mi(self.mi_row - 1, self.mi_col)] as usize;
            } else if self.ib.above_ref[0] == ALTREF_FRAME as i8 {
                ctx += 3;
            }
        }
        if self.avail_l {
            if !self.ib.left_single {
                ctx += self.comp_group_idxs[self.mi(self.mi_row, self.mi_col - 1)] as usize;
            } else if self.ib.left_ref[0] == ALTREF_FRAME as i8 {
                ctx += 3;
            }
        }
        ctx.min(5)
    }

    /// CDF selection for compound_idx (9. Parsing process).
    fn ctx_compound_idx(&self) -> usize {
        let fwd = get_relative_dist(self.seq, self.fh.order_hints[self.ib.ref_frame[0] as usize], self.fh.order_hint).abs();
        let bck = get_relative_dist(self.seq, self.fh.order_hints[self.ib.ref_frame[1] as usize], self.fh.order_hint).abs();
        let mut ctx = if fwd == bck { 3usize } else { 0 };
        if self.avail_u {
            if !self.ib.above_single {
                ctx += self.compound_idxs[self.mi(self.mi_row - 1, self.mi_col)] as usize;
            } else if self.ib.above_ref[0] == ALTREF_FRAME as i8 {
                ctx += 1;
            }
        }
        if self.avail_l {
            if !self.ib.left_single {
                ctx += self.compound_idxs[self.mi(self.mi_row, self.mi_col - 1)] as usize;
            } else if self.ib.left_ref[0] == ALTREF_FRAME as i8 {
                ctx += 1;
            }
        }
        ctx
    }

    /// Warp estimation process (7.11.3.8): LocalWarpParams from the samples.
    fn warp_estimation(&mut self) {
        let mut a = [[0i64; 2]; 2];
        let mut bx = [0i64; 2];
        let mut by = [0i64; 2];
        let w4 = Num_4x4_Blocks_Wide[self.mi_size] as i64;
        let h4 = Num_4x4_Blocks_High[self.mi_size] as i64;
        let mid_y = self.mi_row as i64 * 4 + h4 * 2 - 1;
        let mid_x = self.mi_col as i64 * 4 + w4 * 2 - 1;
        let suy = mid_y * 8;
        let sux = mid_x * 8;
        let mv = self.ib.mv[0];
        let duy = suy + mv[0] as i64;
        let dux = sux + mv[1] as i64;
        let ls = |a: i64, b: i64| ((a * b) >> 2) + (a + b);
        for i in 0..self.ib.num_samples {
            let c = self.ib.cand_list[i];
            let sy = c[0] as i64 - suy;
            let sx = c[1] as i64 - sux;
            let dy = c[2] as i64 - duy;
            let dx = c[3] as i64 - dux;
            if (sx - dx).abs() < LS_MV_MAX as i64 && (sy - dy).abs() < LS_MV_MAX as i64 {
                a[0][0] += ls(sx, sx) + 8;
                a[0][1] += ls(sx, sy) + 4;
                a[1][1] += ls(sy, sy) + 8;
                bx[0] += ls(sx, dx) + 8;
                bx[1] += ls(sy, dx) + 4;
                by[0] += ls(sx, dy) + 4;
                by[1] += ls(sy, dy) + 8;
            }
        }
        let det = a[0][0] * a[1][1] - a[0][1] * a[0][1];
        self.ib.local_valid = det != 0;
        if det == 0 {
            return;
        }
        let (mut div_shift, mut div_factor) = resolve_divisor(det);
        div_shift -= WARPEDMODEL_PREC_BITS as i64;
        if div_shift < 0 {
            div_factor <<= -div_shift;
            div_shift = 0;
        }
        let rs = |v: i128| -> i64 {
            let p = v * div_factor as i128;
            let n = div_shift as u32;
            (if n == 0 { p } else if p >= 0 { (p + (1i128 << (n - 1))) >> n } else { -((-p + (1i128 << (n - 1))) >> n) }) as i64
        };
        let nondiag = |v: i128| rs(v).clamp(-(WARPEDMODEL_NONDIAGAFFINE_CLAMP as i64) + 1, WARPEDMODEL_NONDIAGAFFINE_CLAMP as i64 - 1);
        let diag = |v: i128| rs(v).clamp((1i64 << WARPEDMODEL_PREC_BITS) - WARPEDMODEL_NONDIAGAFFINE_CLAMP as i64 + 1, (1i64 << WARPEDMODEL_PREC_BITS) + WARPEDMODEL_NONDIAGAFFINE_CLAMP as i64 - 1);
        let (a00, a01, a11) = (a[0][0] as i128, a[0][1] as i128, a[1][1] as i128);
        let mut p = [0i64; 6];
        p[2] = diag(a11 * bx[0] as i128 - a01 * bx[1] as i128);
        p[3] = nondiag(-a01 * bx[0] as i128 + a00 * bx[1] as i128);
        p[4] = nondiag(a11 * by[0] as i128 - a01 * by[1] as i128);
        p[5] = diag(-a01 * by[0] as i128 + a00 * by[1] as i128);
        let mvx = mv[1] as i64;
        let mvy = mv[0] as i64;
        let vx = mvx * (1 << (WARPEDMODEL_PREC_BITS - 3)) - (mid_x * (p[2] - (1 << WARPEDMODEL_PREC_BITS)) + mid_y * p[3]);
        let vy = mvy * (1 << (WARPEDMODEL_PREC_BITS - 3)) - (mid_x * p[4] + mid_y * (p[5] - (1 << WARPEDMODEL_PREC_BITS)));
        let tc = WARPEDMODEL_TRANS_CLAMP as i64;
        p[0] = vx.clamp(-tc, tc - 1);
        p[1] = vy.clamp(-tc, tc - 1);
        for (d, s) in self.ib.local_warp.iter_mut().zip(p) {
            *d = s as i32;
        }
    }

    /// Overlapped motion compensation (7.11.3.9 / 7.11.3.10) for `plane` of the
    /// current block (w x h samples).
    fn overlapped_mc(&mut self, plane: usize, w: usize, h: usize) -> DResult<()> {
        let (sx, sy) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
        let mask_of = |len: usize| -> &'static [u8] {
            match len {
                2 => &Obmc_Mask_2,
                4 => &Obmc_Mask_4,
                8 => &Obmc_Mask_8,
                16 => &Obmc_Mask_16,
                _ => &Obmc_Mask_32,
            }
        };
        if self.avail_u && self.get_plane_residual_size(self.mi_size, plane) >= BLOCK_8X8 {
            let w4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
            let mut x4 = self.mi_col;
            let y4 = self.mi_row;
            let mut n = 0;
            let limit = 4.min(Mi_Width_Log2[self.mi_size] as usize);
            while n < limit && x4 < self.mi_cols.min(self.mi_col + w4) {
                let cand_row = self.mi_row - 1;
                let cand_col = (x4 | 1).min(self.mi_cols - 1);
                let k = self.mi(cand_row, cand_col);
                let step4 = (Num_4x4_Blocks_Wide[self.mi_sizes[k] as usize] as usize).clamp(2, 16);
                if self.ref_frames[k][0] > INTRA {
                    n += 1;
                    let pw = w.min((step4 * 4) >> sx);
                    let ph = (h >> 1).min(32 >> sy);
                    self.predict_overlap(plane, cand_row, cand_col, x4, y4, pw, ph, 0, mask_of(ph))?;
                }
                x4 += step4;
            }
        }
        if self.avail_l {
            let h4 = Num_4x4_Blocks_High[self.mi_size] as usize;
            let x4 = self.mi_col;
            let mut y4 = self.mi_row;
            let mut n = 0;
            let limit = 4.min(Mi_Height_Log2[self.mi_size] as usize);
            while n < limit && y4 < self.mi_rows.min(self.mi_row + h4) {
                let cand_col = self.mi_col - 1;
                let cand_row = (y4 | 1).min(self.mi_rows - 1);
                let k = self.mi(cand_row, cand_col);
                let step4 = (Num_4x4_Blocks_High[self.mi_sizes[k] as usize] as usize).clamp(2, 16);
                if self.ref_frames[k][0] > INTRA {
                    n += 1;
                    let pw = (w >> 1).min(32 >> sx);
                    let ph = h.min((step4 * 4) >> sy);
                    self.predict_overlap(plane, cand_row, cand_col, x4, y4, pw, ph, 1, mask_of(pw))?;
                }
                y4 += step4;
            }
        }
        Ok(())
    }

    /// predict_overlap: a neighbour's motion over a strip of this block, blended in.
    fn predict_overlap(&mut self, plane: usize, cand_row: usize, cand_col: usize, x4: usize, y4: usize, pw: usize, ph: usize, pass: u8, mask: &[u8]) -> DResult<()> {
        let (sx, sy) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
        let k = self.mi(cand_row, cand_col);
        let mv = self.mvs[k][0];
        let rf = self.ref_frames[k][0];
        let pred_x = (x4 * 4) >> sx;
        let pred_y = (y4 * 4) >> sy;
        let refp = self.refs[rf as usize].clone().ok_or("missing reference frame")?;
        let (ref_w, ref_h) = self.ref_dims[rf as usize];
        let (start_x, start_y, step_x, step_y) = self.scale_mv(plane, ref_w, ref_h, pred_x, pred_y, mv);
        // Single prediction rounding (OBMC blocks are never compound).
        let mut round0 = 3u32;
        let mut round1 = 11u32;
        if self.bit_depth == 12 {
            round0 += 2;
            round1 -= 2;
        }
        let last_x = ((ref_w + sx) >> sx) as i64 - 1;
        let last_y = ((ref_h + sy) >> sy) as i64 - 1;
        let mut out = std::mem::take(&mut self.obmc_pred);
        block_inter_prediction(&refp.planes[plane], last_x, last_y, start_x, start_y, step_x, step_y, pw, ph, self.interp_filters[k], round0, round1, &mut self.mc_tmp, &mut out);
        let maxv = (1i32 << self.bit_depth) - 1;
        let p = &mut self.frame.planes[plane];
        let stride = p.stride;
        for i in 0..ph {
            if pred_y + i >= p.height {
                break;
            }
            for j in 0..pw {
                if pred_x + j >= p.width {
                    break;
                }
                let m = if pass == 0 { mask[i] } else { mask[j] } as i32;
                let o = out[i * pw + j].clamp(0, maxv);
                let cur = &mut p.data[(pred_y + i) * stride + pred_x + j];
                *cur = ((m * *cur as i32 + (64 - m) * o + 32) >> 6) as u16;
            }
        }
        self.obmc_pred = out;
        Ok(())
    }

    /// Motion vector scaling (7.11.3.3): start position and steps in 1/1024 samples.
    fn scale_mv(&self, plane: usize, ref_w: usize, ref_h: usize, x: usize, y: usize, mv: [i32; 2]) -> (i64, i64, i64, i64) {
        let (sx, sy) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
        let fw = self.fh.frame_width as i64;
        let fhh = self.fh.frame_height as i64;
        let x_scale = (((ref_w as i64) << 14) + fw / 2) / fw;
        let y_scale = (((ref_h as i64) << 14) + fhh / 2) / fhh;
        let half = 1i64 << 3;
        let orig_x = ((x as i64) << 4) + ((2 * mv[1] as i64) >> sx) + half;
        let orig_y = ((y as i64) << 4) + ((2 * mv[0] as i64) >> sy) + half;
        let base_x = orig_x * x_scale - (half << 14);
        let base_y = orig_y * y_scale - (half << 14);
        let off = (1i64 << (10 - 4)) / 2;
        (round2signed(base_x, 14 + 4 - 10) + off, round2signed(base_y, 14 + 4 - 10) + off, round2signed(x_scale, 14 - 10), round2signed(y_scale, 14 - 10))
    }

    fn needs_interp_filter(&self) -> bool {
        if self.skip_mode || self.ib.motion_mode == LOCALWARP as u8 {
            return false;
        }
        let large = block_width(self.mi_size).min(block_height(self.mi_size)) >= 8;
        let gm = |i: usize| self.fh.gm_type[self.ib.ref_frame[i].max(0) as usize] == TRANSLATION as u8;
        if large && self.y_mode == GLOBAL_MV {
            gm(0)
        } else if large && self.y_mode == GLOBAL_GLOBAL {
            gm(0) || gm(1)
        } else {
            true
        }
    }

    fn interp_filter_ctx(&self, dir: usize) -> usize {
        let mut ctx = ((dir & 1) * 2 + (self.ib.ref_frame[1] > INTRA) as usize) * 4;
        let (mut left_type, mut above_type) = (3usize, 3usize);
        let rf0 = self.ib.ref_frame[0];
        if self.avail_l {
            let k = self.mi(self.mi_row, self.mi_col - 1);
            if self.ref_frames[k][0] == rf0 || self.ref_frames[k][1] == rf0 {
                left_type = self.interp_filters[k][dir] as usize;
            }
        }
        if self.avail_u {
            let k = self.mi(self.mi_row - 1, self.mi_col);
            if self.ref_frames[k][0] == rf0 || self.ref_frames[k][1] == rf0 {
                above_type = self.interp_filters[k][dir] as usize;
            }
        }
        ctx += if left_type == above_type {
            left_type
        } else if left_type == 3 {
            above_type
        } else if above_type == 3 {
            left_type
        } else {
            3
        };
        ctx
    }

    fn get_mode(&self, ref_list: usize) -> usize {
        let y = self.y_mode;
        if ref_list == 0 {
            if y < NEAREST_NEAREST {
                y
            } else if matches!(y, NEW_NEW | NEW_NEAREST | NEW_NEAR) {
                NEW_MV
            } else if matches!(y, NEAREST_NEAREST | NEAREST_NEW) {
                NEAREST_MV
            } else if matches!(y, NEAR_NEAR | NEAR_NEW) {
                NEAR_MV
            } else {
                GLOBAL_MV
            }
        } else if matches!(y, NEW_NEW | NEAREST_NEW | NEAR_NEW) {
            NEW_MV
        } else if matches!(y, NEAREST_NEAREST | NEW_NEAREST) {
            NEAREST_MV
        } else if matches!(y, NEAR_NEAR | NEW_NEAR) {
            NEAR_MV
        } else {
            GLOBAL_MV
        }
    }

    fn assign_mv(&mut self, sd: &mut SymbolDecoder, is_compound: bool) {
        for i in 0..1 + is_compound as usize {
            let comp_mode = self.get_mode(i);
            self.ib.pred_mv[i] = if comp_mode == GLOBAL_MV {
                self.ib.global_mvs[i]
            } else {
                let mut pos = if comp_mode == NEAREST_MV { 0 } else { self.ib.ref_mv_idx };
                if comp_mode == NEW_MV && self.ib.num_mv_found <= 1 {
                    pos = 0;
                }
                self.ib.ref_stack_mv[pos][i]
            };
            if comp_mode == NEW_MV {
                self.read_mv(sd, i);
            } else {
                self.ib.mv[i] = self.ib.pred_mv[i];
            }
        }
    }

    /// Intra block copy motion (5.11.7 / assign_mv): find_mv_stack(0), the
    /// fallback displacement, then the coded difference.
    pub(super) fn intrabc_mv(&mut self, sd: &mut SymbolDecoder) {
        self.find_mv_stack(false);
        let mut pred = self.ib.ref_stack_mv[0][0];
        if pred == [0, 0] {
            pred = self.ib.ref_stack_mv[1][0];
        }
        if pred == [0, 0] {
            let sb_size = if self.seq.use_128x128_superblock { BLOCK_128X128 } else { BLOCK_64X64 };
            let sb4 = Num_4x4_Blocks_High[sb_size] as i32;
            if (self.mi_row as i32) - sb4 < self.mi_row_start as i32 {
                pred = [0, -(sb4 * 4 + INTRABC_DELAY_PIXELS) * 8];
            } else {
                pred = [-(sb4 * 4 * 8), 0];
            }
        }
        self.ib.pred_mv[0] = pred;
        self.read_mv(sd, 0);
    }

    fn read_mv(&mut self, sd: &mut SymbolDecoder, r: usize) {
        let mut diff = [0i32; 2];
        let ctx = if self.use_intrabc { MV_INTRABC_CONTEXT as usize } else { 0 };
        let joint = sd.read_symbol(&mut self.cdf.mv_joint[ctx]) as i32;
        if joint == MV_JOINT_HZVNZ || joint == MV_JOINT_HNZVNZ {
            diff[0] = self.read_mv_component(sd, 0);
        }
        if joint == MV_JOINT_HNZVZ || joint == MV_JOINT_HNZVNZ {
            diff[1] = self.read_mv_component(sd, 1);
        }
        self.ib.mv[r] = [self.ib.pred_mv[r][0] + diff[0], self.ib.pred_mv[r][1] + diff[1]];
    }

    fn read_mv_component(&mut self, sd: &mut SymbolDecoder, comp: usize) -> i32 {
        let fh = self.fh;
        let x = if self.use_intrabc { MV_INTRABC_CONTEXT as usize } else { 0 };
        let c = &mut self.cdf;
        let sign = sd.read_symbol(&mut c.mv_sign[x][comp]);
        let class = sd.read_symbol(&mut c.mv_class[x][comp]);
        // force_integer_mv: no fraction or high-precision bits (fr 3, hp 1).
        let mag = if class == 0 {
            let c0 = sd.read_symbol(&mut c.mv_class0_bit[x][comp]) as i32;
            let fr = if fh.force_integer_mv { 3 } else { sd.read_symbol(&mut c.mv_class0_fr[x][comp][c0 as usize]) as i32 };
            let hp = if !fh.force_integer_mv && fh.allow_high_precision_mv { sd.read_symbol(&mut c.mv_class0_hp[x][comp]) as i32 } else { 1 };
            ((c0 << 3) | (fr << 1) | hp) + 1
        } else {
            let mut d = 0i32;
            for i in 0..class {
                d |= (sd.read_symbol(&mut c.mv_bit[x][comp][i]) as i32) << i;
            }
            let mut mag = CLASS0_SIZE << (class + 2);
            let fr = if fh.force_integer_mv { 3 } else { sd.read_symbol(&mut c.mv_fr[x][comp]) as i32 };
            let hp = if !fh.force_integer_mv && fh.allow_high_precision_mv { sd.read_symbol(&mut c.mv_hp[x][comp]) as i32 } else { 1 };
            mag += ((d << 3) | (fr << 1) | hp) + 1;
            mag
        };
        if sign == 1 {
            -mag
        } else {
            mag
        }
    }

    // ----- motion vector prediction (7.10.2) -------------------------------------

    fn lower_mv_precision(&self, mv: &mut [i32; 2]) {
        let fh = self.fh;
        if fh.allow_high_precision_mv {
            return;
        }
        for v in mv.iter_mut() {
            if fh.force_integer_mv {
                let a = v.abs();
                let a_int = (a + 3) >> 3;
                *v = if *v > 0 { a_int << 3 } else { -(a_int << 3) };
            } else if *v & 1 != 0 {
                *v += if *v > 0 { -1 } else { 1 };
            }
        }
    }

    fn setup_global_mv(&self, ref_list: usize) -> [i32; 2] {
        let rf = self.ib.ref_frame[ref_list];
        let mut mv = [0i32; 2];
        if rf > INTRA {
            let typ = self.fh.gm_type[rf as usize] as i32;
            let gm = &self.fh.gm_params[rf as usize];
            if typ == TRANSLATION {
                mv = [gm[0] >> (WARPEDMODEL_PREC_BITS - 3), gm[1] >> (WARPEDMODEL_PREC_BITS - 3)];
            } else if typ != IDENTITY {
                let bw = block_width(self.mi_size) as i64;
                let bh = block_height(self.mi_size) as i64;
                let x = (self.mi_col * 4) as i64 + bw / 2 - 1;
                let y = (self.mi_row * 4) as i64 + bh / 2 - 1;
                let p = |i: usize| gm[i] as i64;
                let xc = (p(2) - (1 << WARPEDMODEL_PREC_BITS)) * x + p(3) * y + p(0);
                let yc = p(4) * x + (p(5) - (1 << WARPEDMODEL_PREC_BITS)) * y + p(1);
                if self.fh.allow_high_precision_mv {
                    mv = [round2signed(yc, WARPEDMODEL_PREC_BITS as u32 - 3) as i32, round2signed(xc, WARPEDMODEL_PREC_BITS as u32 - 3) as i32];
                } else {
                    mv = [
                        round2signed(yc, WARPEDMODEL_PREC_BITS as u32 - 2) as i32 * 2,
                        round2signed(xc, WARPEDMODEL_PREC_BITS as u32 - 2) as i32 * 2,
                    ];
                }
            }
        }
        self.lower_mv_precision(&mut mv);
        mv
    }

    fn find_mv_stack(&mut self, is_compound: bool) {
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as isize;
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as isize;
        self.ib.num_mv_found = 0;
        self.ib.new_mv_count = 0;
        self.ib.weight_stack = [0; STACK + 1];
        self.ib.global_mvs[0] = self.setup_global_mv(0);
        if is_compound {
            self.ib.global_mvs[1] = self.setup_global_mv(1);
        }
        self.ib.found_match = false;
        self.scan_row(-1, is_compound);
        let mut found_above = self.ib.found_match;
        self.ib.found_match = false;
        self.scan_col(-1, is_compound);
        let mut found_left = self.ib.found_match;
        self.ib.found_match = false;
        if bw4.max(bh4) <= 16 {
            self.scan_point(-1, bw4, is_compound);
        }
        if self.ib.found_match {
            found_above = true;
        }
        self.ib.close_matches = found_above as u32 + found_left as u32;
        let num_nearest = self.ib.num_mv_found;
        let num_new = self.ib.new_mv_count;
        for idx in 0..num_nearest {
            self.ib.weight_stack[idx] += REF_CAT_LEVEL as u32;
        }
        self.ib.zero_mv_ctx = 0;
        if self.fh.use_ref_frame_mvs {
            self.temporal_scan(is_compound);
        }
        self.ib.found_match = false;
        self.scan_point(-1, -1, is_compound);
        if self.ib.found_match {
            found_above = true;
        }
        self.ib.found_match = false;
        self.scan_row(-3, is_compound);
        if self.ib.found_match {
            found_above = true;
        }
        self.ib.found_match = false;
        self.scan_col(-3, is_compound);
        if self.ib.found_match {
            found_left = true;
        }
        self.ib.found_match = false;
        if bh4 > 1 {
            self.scan_row(-5, is_compound);
        }
        if self.ib.found_match {
            found_above = true;
        }
        self.ib.found_match = false;
        if bw4 > 1 {
            self.scan_col(-5, is_compound);
        }
        if self.ib.found_match {
            found_left = true;
        }
        self.ib.total_matches = found_above as u32 + found_left as u32;
        self.sort_stack(0, num_nearest, is_compound);
        let n = self.ib.num_mv_found;
        self.sort_stack(num_nearest, n, is_compound);
        if self.ib.num_mv_found < 2 {
            self.extra_search(is_compound);
        }
        self.context_and_clamping(is_compound, num_new);
    }

    /// Temporal scan process (7.10.2.5): candidates from the saved motion
    /// field of a previous frame, over the block and (for mid-sized blocks)
    /// a few positions around it within the same superblock.
    fn temporal_scan(&mut self, is_compound: bool) {
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as isize;
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as isize;
        let step_w4 = if bw4 >= 16 { 4 } else { 2 };
        let step_h4 = if bh4 >= 16 { 4 } else { 2 };
        let mut delta_row = 0isize;
        while delta_row < bh4.min(16) {
            let mut delta_col = 0isize;
            while delta_col < bw4.min(16) {
                self.add_tpl_ref_mv(delta_row, delta_col, is_compound);
                delta_col += step_w4;
            }
            delta_row += step_h4;
        }
        let allow_extension = bh4 >= Num_4x4_Blocks_High[BLOCK_8X8] as isize
            && bh4 < Num_4x4_Blocks_High[BLOCK_64X64] as isize
            && bw4 >= Num_4x4_Blocks_Wide[BLOCK_8X8] as isize
            && bw4 < Num_4x4_Blocks_Wide[BLOCK_64X64] as isize;
        if allow_extension {
            for (dr, dc) in [(bh4, -2isize), (bh4, bw4), (bh4 - 2, bw4)] {
                let row = (self.mi_row as isize & 15) + dr;
                let col = (self.mi_col as isize & 15) + dc;
                if (0..16).contains(&row) && (0..16).contains(&col) {
                    self.add_tpl_ref_mv(dr, dc, is_compound);
                }
            }
        }
    }

    /// Temporal sample process (7.10.2.6): one candidate from the motion
    /// field at (deltaRow, deltaCol), added into the MV stack.
    fn add_tpl_ref_mv(&mut self, delta_row: isize, delta_col: isize, is_compound: bool) {
        let mv_row = (self.mi_row as isize + delta_row) | 1;
        let mv_col = (self.mi_col as isize + delta_col) | 1;
        if !self.is_inside(mv_row, mv_col) {
            return;
        }
        let x8 = (mv_col >> 1) as usize;
        let y8 = (mv_row >> 1) as usize;
        let pos = y8 * (self.mi_cols >> 1) + x8;
        if delta_row == 0 && delta_col == 0 {
            self.ib.zero_mv_ctx = 1;
        }
        if !is_compound {
            let mut cand_mv = self.motion_field_mvs[self.ib.ref_frame[0] as usize][pos];
            if cand_mv[0] == -1 << 15 {
                return;
            }
            self.lower_mv_precision(&mut cand_mv);
            if delta_row == 0 && delta_col == 0 {
                self.ib.zero_mv_ctx = ((cand_mv[0] - self.ib.global_mvs[0][0]).abs() >= 16 || (cand_mv[1] - self.ib.global_mvs[0][1]).abs() >= 16) as usize;
            }
            let n = self.ib.num_mv_found;
            if let Some(idx) = (0..n).find(|&i| self.ib.ref_stack_mv[i][0] == cand_mv) {
                self.ib.weight_stack[idx] += 2;
            } else if n < STACK {
                self.ib.ref_stack_mv[n][0] = cand_mv;
                self.ib.weight_stack[n] = 2;
                self.ib.num_mv_found += 1;
            }
        } else {
            let mut cand_mv0 = self.motion_field_mvs[self.ib.ref_frame[0] as usize][pos];
            if cand_mv0[0] == -1 << 15 {
                return;
            }
            let mut cand_mv1 = self.motion_field_mvs[self.ib.ref_frame[1] as usize][pos];
            if cand_mv1[0] == -1 << 15 {
                return;
            }
            self.lower_mv_precision(&mut cand_mv0);
            self.lower_mv_precision(&mut cand_mv1);
            if delta_row == 0 && delta_col == 0 {
                self.ib.zero_mv_ctx = ((cand_mv0[0] - self.ib.global_mvs[0][0]).abs() >= 16
                    || (cand_mv0[1] - self.ib.global_mvs[0][1]).abs() >= 16
                    || (cand_mv1[0] - self.ib.global_mvs[1][0]).abs() >= 16
                    || (cand_mv1[1] - self.ib.global_mvs[1][1]).abs() >= 16) as usize;
            }
            let n = self.ib.num_mv_found;
            if let Some(idx) = (0..n).find(|&i| self.ib.ref_stack_mv[i][0] == cand_mv0 && self.ib.ref_stack_mv[i][1] == cand_mv1) {
                self.ib.weight_stack[idx] += 2;
            } else if n < STACK {
                self.ib.ref_stack_mv[n] = [cand_mv0, cand_mv1];
                self.ib.weight_stack[n] = 2;
                self.ib.num_mv_found += 1;
            }
        }
    }

    fn scan_row(&mut self, delta_row: isize, is_compound: bool) {
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as isize;
        let end4 = bw4.min(self.mi_cols as isize - self.mi_col as isize).min(16);
        let mut delta_col = 0isize;
        let use_step16 = bw4 >= 16;
        let mut delta_row = delta_row;
        if delta_row.abs() > 1 {
            delta_row += (self.mi_row & 1) as isize;
            delta_col = 1 - (self.mi_col & 1) as isize;
        }
        let mut i = 0isize;
        while i < end4 {
            let mv_row = self.mi_row as isize + delta_row;
            let mv_col = self.mi_col as isize + delta_col + i;
            if !self.is_inside(mv_row, mv_col) {
                break;
            }
            let k = self.mi(mv_row as usize, mv_col as usize);
            let mut len = bw4.min(Num_4x4_Blocks_Wide[self.mi_sizes[k] as usize] as isize);
            if delta_row.abs() > 1 {
                len = len.max(2);
            }
            if use_step16 {
                len = len.max(4);
            }
            self.add_ref_mv_candidate(k, is_compound, (len * 2) as u32);
            i += len;
        }
    }

    fn scan_col(&mut self, delta_col: isize, is_compound: bool) {
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as isize;
        let end4 = bh4.min(self.mi_rows as isize - self.mi_row as isize).min(16);
        let mut delta_row = 0isize;
        let use_step16 = bh4 >= 16;
        let mut delta_col = delta_col;
        if delta_col.abs() > 1 {
            delta_row = 1 - (self.mi_row & 1) as isize;
            delta_col += (self.mi_col & 1) as isize;
        }
        let mut i = 0isize;
        while i < end4 {
            let mv_row = self.mi_row as isize + delta_row + i;
            let mv_col = self.mi_col as isize + delta_col;
            if !self.is_inside(mv_row, mv_col) {
                break;
            }
            let k = self.mi(mv_row as usize, mv_col as usize);
            let mut len = bh4.min(Num_4x4_Blocks_High[self.mi_sizes[k] as usize] as isize);
            if delta_col.abs() > 1 {
                len = len.max(2);
            }
            if use_step16 {
                len = len.max(4);
            }
            self.add_ref_mv_candidate(k, is_compound, (len * 2) as u32);
            i += len;
        }
    }

    fn scan_point(&mut self, delta_row: isize, delta_col: isize, is_compound: bool) {
        let mv_row = self.mi_row as isize + delta_row;
        let mv_col = self.mi_col as isize + delta_col;
        if self.is_inside(mv_row, mv_col) {
            let k = self.mi(mv_row as usize, mv_col as usize);
            if self.ref_frames[k][0] != UNWRITTEN {
                self.add_ref_mv_candidate(k, is_compound, 4);
            }
        }
    }

    fn add_ref_mv_candidate(&mut self, k: usize, is_compound: bool, weight: u32) {
        if self.is_inters[k] == 0 {
            return;
        }
        let rf = self.ref_frames[k];
        if !is_compound {
            for cand_list in 0..2 {
                if rf[cand_list] == self.ib.ref_frame[0] {
                    self.search_stack(k, cand_list, weight);
                }
            }
        } else if rf[0] == self.ib.ref_frame[0] && rf[1] == self.ib.ref_frame[1] {
            self.compound_search_stack(k, weight);
        }
    }

    fn search_stack(&mut self, k: usize, cand_list: usize, weight: u32) {
        let cand_mode = self.y_modes[k] as usize;
        let cand_size = self.mi_sizes[k] as usize;
        let large = block_width(cand_size).min(block_height(cand_size)) >= 8;
        let gm_warp = self.fh.gm_type[self.ib.ref_frame[0].max(0) as usize] > TRANSLATION as u8;
        let mut cand = if (cand_mode == GLOBAL_MV || cand_mode == GLOBAL_GLOBAL) && gm_warp && large {
            self.ib.global_mvs[0]
        } else {
            self.mvs[k][cand_list]
        };
        self.lower_mv_precision(&mut cand);
        if has_newmv(cand_mode) {
            self.ib.new_mv_count += 1;
        }
        self.ib.found_match = true;
        let n = self.ib.num_mv_found;
        if let Some(idx) = (0..n).find(|&i| self.ib.ref_stack_mv[i][0] == cand) {
            self.ib.weight_stack[idx] += weight;
        } else if n < STACK {
            self.ib.ref_stack_mv[n][0] = cand;
            self.ib.weight_stack[n] = weight;
            self.ib.num_mv_found += 1;
        }
    }

    fn compound_search_stack(&mut self, k: usize, weight: u32) {
        let mut cands = self.mvs[k];
        let cand_mode = self.y_modes[k] as usize;
        if cand_mode == GLOBAL_GLOBAL {
            for rl in 0..2 {
                if self.fh.gm_type[self.ib.ref_frame[rl].max(0) as usize] > TRANSLATION as u8 {
                    cands[rl] = self.ib.global_mvs[rl];
                }
            }
        }
        for c in cands.iter_mut() {
            self.lower_mv_precision(c);
        }
        self.ib.found_match = true;
        let n = self.ib.num_mv_found;
        if let Some(idx) = (0..n).find(|&i| self.ib.ref_stack_mv[i][0] == cands[0] && self.ib.ref_stack_mv[i][1] == cands[1]) {
            self.ib.weight_stack[idx] += weight;
        } else if n < STACK {
            self.ib.ref_stack_mv[n] = cands;
            self.ib.weight_stack[n] = weight;
            self.ib.num_mv_found += 1;
        }
        if has_newmv(cand_mode) {
            self.ib.new_mv_count += 1;
        }
    }

    fn sort_stack(&mut self, start: usize, end: usize, _is_compound: bool) {
        let mut end = end;
        while end > start {
            let mut new_end = start;
            for idx in start + 1..end {
                if self.ib.weight_stack[idx - 1] < self.ib.weight_stack[idx] {
                    self.ib.weight_stack.swap(idx - 1, idx);
                    self.ib.ref_stack_mv.swap(idx - 1, idx);
                    new_end = idx;
                }
            }
            end = new_end;
        }
    }

    fn extra_search(&mut self, is_compound: bool) {
        let mut ref_id_count = [0usize; 2];
        let mut ref_diff_count = [0usize; 2];
        let mut ref_id_mvs = [[[0i32; 2]; 2]; 2];
        let mut ref_diff_mvs = [[[0i32; 2]; 2]; 2];
        let w4 = (Num_4x4_Blocks_Wide[self.mi_size] as usize).min(16).min(self.mi_cols - self.mi_col);
        let h4 = (Num_4x4_Blocks_High[self.mi_size] as usize).min(16).min(self.mi_rows - self.mi_row);
        let num4x4 = w4.min(h4);
        let bias = |r: i8| self.fh.ref_frame_sign_bias[r.max(0) as usize];
        for pass in 0..2 {
            let mut idx = 0usize;
            while idx < num4x4 && self.ib.num_mv_found < 2 {
                let (mv_row, mv_col) = if pass == 0 {
                    (self.mi_row as isize - 1, (self.mi_col + idx) as isize)
                } else {
                    ((self.mi_row + idx) as isize, self.mi_col as isize - 1)
                };
                if !self.is_inside(mv_row, mv_col) {
                    break;
                }
                let k = self.mi(mv_row as usize, mv_col as usize);
                // add_extra_mv_candidate
                if is_compound {
                    for cand_list in 0..2 {
                        let cand_ref = self.ref_frames[k][cand_list];
                        if cand_ref > INTRA {
                            for list in 0..2 {
                                let mut cand_mv = self.mvs[k][cand_list];
                                if cand_ref == self.ib.ref_frame[list] && ref_id_count[list] < 2 {
                                    ref_id_mvs[list][ref_id_count[list]] = cand_mv;
                                    ref_id_count[list] += 1;
                                } else if ref_diff_count[list] < 2 {
                                    if bias(cand_ref) != bias(self.ib.ref_frame[list]) {
                                        cand_mv = [-cand_mv[0], -cand_mv[1]];
                                    }
                                    ref_diff_mvs[list][ref_diff_count[list]] = cand_mv;
                                    ref_diff_count[list] += 1;
                                }
                            }
                        }
                    }
                } else {
                    for cand_list in 0..2 {
                        let cand_ref = self.ref_frames[k][cand_list];
                        if cand_ref > INTRA {
                            let mut cand_mv = self.mvs[k][cand_list];
                            if bias(cand_ref) != bias(self.ib.ref_frame[0]) {
                                cand_mv = [-cand_mv[0], -cand_mv[1]];
                            }
                            let n = self.ib.num_mv_found;
                            if !(0..n).any(|i| self.ib.ref_stack_mv[i][0] == cand_mv) {
                                self.ib.ref_stack_mv[n][0] = cand_mv;
                                self.ib.weight_stack[n] = 2;
                                self.ib.num_mv_found += 1;
                            }
                        }
                    }
                }
                idx += if pass == 0 { Num_4x4_Blocks_Wide[self.mi_sizes[k] as usize] as usize } else { Num_4x4_Blocks_High[self.mi_sizes[k] as usize] as usize };
            }
        }
        if is_compound {
            let mut combined = [[[0i32; 2]; 2]; 2];
            for list in 0..2 {
                let mut comp_count = 0;
                for idx in 0..ref_id_count[list] {
                    combined[comp_count][list] = ref_id_mvs[list][idx];
                    comp_count += 1;
                }
                let mut idx = 0;
                while idx < ref_diff_count[list] && comp_count < 2 {
                    combined[comp_count][list] = ref_diff_mvs[list][idx];
                    comp_count += 1;
                    idx += 1;
                }
                while comp_count < 2 {
                    combined[comp_count][list] = self.ib.global_mvs[list];
                    comp_count += 1;
                }
            }
            let n = self.ib.num_mv_found;
            if n == 1 {
                if combined[0][0] == self.ib.ref_stack_mv[0][0] && combined[0][1] == self.ib.ref_stack_mv[0][1] {
                    self.ib.ref_stack_mv[n] = combined[1];
                } else {
                    self.ib.ref_stack_mv[n] = combined[0];
                }
                self.ib.weight_stack[n] = 2;
                self.ib.num_mv_found += 1;
            } else {
                for c in combined {
                    let n = self.ib.num_mv_found;
                    self.ib.ref_stack_mv[n] = c;
                    self.ib.weight_stack[n] = 2;
                    self.ib.num_mv_found += 1;
                }
            }
        } else {
            for idx in self.ib.num_mv_found..2 {
                self.ib.ref_stack_mv[idx][0] = self.ib.global_mvs[0];
            }
        }
    }

    fn context_and_clamping(&mut self, is_compound: bool, num_new: usize) {
        let bw = block_width(self.mi_size) as i32;
        let bh = block_height(self.mi_size) as i32;
        let n = self.ib.num_mv_found;
        for idx in 0..n {
            let mut z = 0;
            if idx + 1 < n {
                let (w0, w1) = (self.ib.weight_stack[idx], self.ib.weight_stack[idx + 1]);
                if w0 >= REF_CAT_LEVEL as u32 {
                    if w1 < REF_CAT_LEVEL as u32 {
                        z = 1;
                    }
                } else {
                    z = 2;
                }
            }
            self.ib.drl_ctx_stack[idx] = z;
        }
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as i32;
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as i32;
        let to_top = -((self.mi_row as i32 * 4) * 8);
        let to_bottom = ((self.mi_rows as i32 - bh4 - self.mi_row as i32) * 4) * 8;
        let to_left = -((self.mi_col as i32 * 4) * 8);
        let to_right = ((self.mi_cols as i32 - bw4 - self.mi_col as i32) * 4) * 8;
        let (br, bc) = (MV_BORDER + bh * 8, MV_BORDER + bw * 8);
        for list in 0..1 + is_compound as usize {
            for idx in 0..n {
                let m = &mut self.ib.ref_stack_mv[idx][list];
                m[0] = m[0].clamp(to_top - br, to_bottom + br);
                m[1] = m[1].clamp(to_left - bc, to_right + bc);
            }
        }
        let num_new = num_new.min(1);
        let tm = self.ib.total_matches as usize;
        match self.ib.close_matches {
            0 => {
                self.ib.new_mv_ctx = tm.min(1);
                self.ib.ref_mv_ctx = tm;
            }
            1 => {
                self.ib.new_mv_ctx = 3 - num_new;
                self.ib.ref_mv_ctx = 2 + tm;
            }
            _ => {
                self.ib.new_mv_ctx = 5 - num_new;
                self.ib.ref_mv_ctx = 5;
            }
        }
    }

    // ----- prediction (5.11.33 compute_prediction, 7.11.3) -----------------------

    pub(super) fn compute_prediction(&mut self) -> DResult<()> {
        if !self.is_inter {
            return Ok(());
        }
        // 7.11.3.1 steps 2-3: the local warp (once per block, from the luma samples).
        if self.ib.motion_mode == LOCALWARP as u8 {
            self.warp_estimation();
            if self.ib.local_valid {
                self.ib.local_valid = setup_shear(&self.ib.local_warp).0;
            }
        }
        for plane in 0..1 + 2 * self.has_chroma as usize {
            let plane_sz = self.get_plane_residual_size(self.mi_size, plane);
            let num4x4w = Num_4x4_Blocks_Wide[plane_sz] as usize;
            let num4x4h = Num_4x4_Blocks_High[plane_sz] as usize;
            let (sx, sy) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
            let base_x = (self.mi_col >> sx) * 4;
            let base_y = (self.mi_row >> sy) * 4;
            if self.ib.interintra {
                // compute_prediction (6. syntax): the intra half of an inter-intra
                // block is predicted once per plane, over the whole plane region,
                // before predict_inter blends the inter half into it.
                let sb_mask = if self.seq.use_128x128_superblock { 31 } else { 15 };
                let sub_row = (self.mi_row & sb_mask) as isize;
                let sub_col = (self.mi_col & sb_mask) as isize;
                let mode = if self.ib.interintra_mode == II_DC_PRED as usize {
                    DC_PRED
                } else if self.ib.interintra_mode == II_V_PRED as usize {
                    V_PRED
                } else if self.ib.interintra_mode == II_H_PRED as usize {
                    H_PRED
                } else {
                    SMOOTH_PRED
                };
                let have_left = if plane == 0 { self.avail_l } else { self.avail_l_chroma };
                let have_above = if plane == 0 { self.avail_u } else { self.avail_u_chroma };
                let have_above_right = self.bd(plane, (sub_row >> sy) - 1, (sub_col >> sx) + num4x4w as isize);
                let have_below_left = self.bd(plane, (sub_row >> sy) + num4x4h as isize, (sub_col >> sx) - 1);
                let log2w = MI_SIZE_LOG2 as u32 + Mi_Width_Log2[plane_sz] as u32;
                let log2h = MI_SIZE_LOG2 as u32 + Mi_Height_Log2[plane_sz] as u32;
                self.predict_intra(plane, base_x, base_y, have_left, have_above, have_above_right, have_below_left, mode, log2w, log2h);
            }
            let mut cand_row = (self.mi_row >> sy) << sy;
            let mut cand_col = (self.mi_col >> sx) << sx;
            let mut pred_w = block_width(self.mi_size) >> sx;
            let mut pred_h = block_height(self.mi_size) >> sy;
            let mut some_use_intra = false;
            for r in 0..(num4x4h << sy) {
                for c in 0..(num4x4w << sx) {
                    let (rr, cc) = (cand_row + r, cand_col + c);
                    if rr < self.mi_rows && cc < self.mi_cols && self.ref_frames[self.mi(rr, cc)][0] == INTRA {
                        some_use_intra = true;
                    }
                }
            }
            if some_use_intra {
                pred_w = num4x4w * 4;
                pred_h = num4x4h * 4;
                cand_row = self.mi_row;
                cand_col = self.mi_col;
            }
            let mut r = 0;
            let mut y = 0;
            while y < num4x4h * 4 {
                let mut c = 0;
                let mut x = 0;
                while x < num4x4w * 4 {
                    self.predict_inter(plane, base_x + x, base_y + y, pred_w, pred_h, cand_row + r, cand_col + c)?;
                    x += pred_w;
                    c += 1;
                }
                y += pred_h;
                r += 1;
            }
        }
        Ok(())
    }

    /// 7.11.3.1: predict a w x h region of `plane` at (x, y) from the motion
    /// information stored at mi position (cand_row, cand_col).
    fn predict_inter(&mut self, plane: usize, x: usize, y: usize, w: usize, h: usize, cand_row: usize, cand_col: usize) -> DResult<()> {
        let k = self.mi(cand_row.min(self.mi_rows - 1), cand_col.min(self.mi_cols - 1));
        let rf = self.ref_frames[k];
        let is_compound = rf[1] > INTRA;
        // Rounding variables (7.11.3.2)
        let mut round0 = 3u32;
        let mut round1 = if is_compound { 7u32 } else { 11 };
        if self.bit_depth == 12 {
            round0 += 2;
            if !is_compound {
                round1 -= 2;
            }
        }
        let post_round = 2 * 7 - (round0 + round1);
        let filt = self.interp_filters[k];
        let mut preds = std::mem::take(&mut self.mc_pred);
        if self.use_intrabc {
            // 7.11.3.1 steps 9-11: from this frame (before filtering), no scaling,
            // its whole decoded area readable.
            let (sx, sy) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
            let mv = self.mvs[k][0];
            let (start_x, start_y, step_x, step_y) = self.scale_mv(plane, self.fh.frame_width as usize, self.fh.frame_height as usize, x, y, mv);
            let last_x = ((self.mi_cols * 4) >> sx) as i64 - 1;
            let last_y = ((self.mi_rows * 4) >> sy) as i64 - 1;
            block_inter_prediction(&self.frame.planes[plane], last_x, last_y, start_x, start_y, step_x, step_y, w, h, filt, round0, round1, &mut self.mc_tmp, &mut preds[0]);
            let maxv = (1i32 << self.bit_depth) - 1;
            let p = &mut self.frame.planes[plane];
            let stride = p.stride;
            for i in 0..h {
                let row = &mut p.data[(y + i) * stride + x..(y + i) * stride + x + w];
                for (j, v) in row.iter_mut().enumerate() {
                    *v = preds[0][i * w + j].clamp(0, maxv) as u16;
                }
            }
            self.mc_pred = preds;
            return Ok(());
        }
        for (list, pred) in preds.iter_mut().enumerate().take(1 + is_compound as usize) {
            let ref_frame = rf[list];
            if ref_frame <= INTRA {
                return Err("inter block without a reference frame".into());
            }
            let mv = self.mvs[k][list];
            let refp = self.refs[ref_frame as usize].clone().ok_or("missing reference frame")?;
            let (ref_w, ref_h) = self.ref_dims[ref_frame as usize];
            let (sx, sy) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
            let last_x = ((ref_w + sx) >> sx) as i64 - 1;
            let last_y = ((ref_h + sy) >> sy) as i64 - 1;
            // 7.11.3.1 steps 6-7: warped (local or global) or plain prediction.
            let global_mode = self.y_mode == GLOBAL_MV || self.y_mode == GLOBAL_GLOBAL;
            let gm_warp = global_mode && self.fh.gm_type[ref_frame as usize] > TRANSLATION as u8;
            let global_valid = gm_warp && setup_shear(&self.fh.gm_params[ref_frame as usize]).0;
            let use_warp = if w < 8 || h < 8 || self.fh.force_integer_mv {
                0
            } else if self.ib.motion_mode == LOCALWARP as u8 && self.ib.local_valid {
                1
            } else if gm_warp && !self.is_scaled(ref_frame) && global_valid {
                2
            } else {
                0
            };
            if use_warp != 0 {
                let params = if use_warp == 1 { self.ib.local_warp } else { self.fh.gm_params[ref_frame as usize] };
                pred.resize(w * h, 0);
                for i8 in 0..=((h - 1) >> 3) {
                    for j8 in 0..=((w - 1) >> 3) {
                        block_warp(&refp.planes[plane], &params, last_x, last_y, sx, sy, x, y, i8, j8, w, h, round0, round1, pred);
                    }
                }
                continue;
            }
            let (start_x, start_y, step_x, step_y) = self.scale_mv(plane, ref_w, ref_h, x, y, mv);
            block_inter_prediction(
                &refp.planes[plane],
                last_x,
                last_y,
                start_x,
                start_y,
                step_x,
                step_y,
                w,
                h,
                filt,
                round0,
                round1,
                &mut self.mc_tmp,
                pred,
            );
        }
        let maxv = (1i32 << self.bit_depth) - 1;
        if !is_compound && !self.ib.interintra {
            let p = &mut self.frame.planes[plane];
            let stride = p.stride;
            for i in 0..h {
                let row = &mut p.data[(y + i) * stride + x..(y + i) * stride + x + w];
                for (j, v) in row.iter_mut().enumerate() {
                    *v = preds[0][i * w + j].clamp(0, maxv) as u16;
                }
            }
        } else if self.ib.compound_type == COMPOUND_AVERAGE as u8 {
            let p = &mut self.frame.planes[plane];
            let stride = p.stride;
            #[cfg(target_arch = "x86_64")]
            let use_avx2 = w >= 8 && std::arch::is_x86_feature_detected!("avx2");
            #[cfg(not(target_arch = "x86_64"))]
            let use_avx2 = false;
            for i in 0..h {
                let row = &mut p.data[(y + i) * stride + x..(y + i) * stride + x + w];
                let a = &preds[0][i * w..i * w + w];
                let b = &preds[1][i * w..i * w + w];
                if use_avx2 {
                    // SAFETY: AVX2 checked; a/b/row length w.
                    unsafe {
                        compound_avg_row_avx2(a, b, row, post_round, maxv);
                    }
                } else {
                    for (j, v) in row.iter_mut().enumerate() {
                        let s = (a[j] + b[j]) as i64;
                        *v = round2(s, 1 + post_round).clamp(0, maxv as i64) as u16;
                    }
                }
            }
        } else if self.ib.compound_type == COMPOUND_DISTANCE as u8 {
            let (fwd, bck) = self.distance_weights(cand_row, cand_col);
            let p = &mut self.frame.planes[plane];
            let stride = p.stride;
            #[cfg(target_arch = "x86_64")]
            let use_avx2 = w >= 8 && std::arch::is_x86_feature_detected!("avx2");
            #[cfg(not(target_arch = "x86_64"))]
            let use_avx2 = false;
            for i in 0..h {
                let row = &mut p.data[(y + i) * stride + x..(y + i) * stride + x + w];
                let a = &preds[0][i * w..i * w + w];
                let b = &preds[1][i * w..i * w + w];
                if use_avx2 {
                    // SAFETY: AVX2 checked; a/b/row length w.
                    unsafe {
                        compound_distance_row_avx2(a, b, row, fwd, bck, post_round, maxv);
                    }
                } else {
                    for (j, v) in row.iter_mut().enumerate() {
                        let s = (fwd * a[j] + bck * b[j]) as i64;
                        *v = round2(s, 4 + post_round).clamp(0, maxv as i64) as u16;
                    }
                }
            }
        } else {
            // Wedge / difference-weighted / inter-intra mask blend (7.11.3.11-14).
            if plane == 0 || self.ib.compound_type == COMPOUND_INTRA as u8 {
                self.build_mask(w, h, post_round, &preds);
            }
            self.mask_blend(plane, x, y, w, h, post_round, &preds);
        }
        self.mc_pred = preds;
        if self.ib.motion_mode == OBMC as u8 {
            self.overlapped_mc(plane, w, h)?;
        }
        Ok(())
    }

    /// Builds `self.mask` (7.11.3.11-13) for the current block's compound type.
    fn build_mask(&mut self, w: usize, h: usize, post_round: u32, preds: &[Vec<i32>; 2]) {
        self.mask = if self.ib.compound_type == COMPOUND_WEDGE as u8 {
            wedge_mask(self.mi_size, self.ib.wedge_sign, self.ib.wedge_index).to_vec()
        } else if self.ib.compound_type == COMPOUND_DIFFWTD as u8 {
            diffwtd_mask(&preds[0], &preds[1], w, h, self.ib.mask_type, self.bit_depth, post_round)
        } else {
            intra_mode_variant_mask(self.ib.interintra_mode, w, h)
        };
    }

    /// Mask blend process (7.11.3.14): combines `preds` (or, for inter-intra,
    /// `preds[0]` and the intra prediction already in `CurrFrame`) using `self.mask`.
    fn mask_blend(&mut self, plane: usize, x: usize, y: usize, w: usize, h: usize, post_round: u32, preds: &[Vec<i32>; 2]) {
        let (sub_x, sub_y) = if plane > 0 { (self.sub_x, self.sub_y) } else { (0, 0) };
        let direct = (sub_x == 0 && sub_y == 0) || (self.ib.interintra && !self.ib.wedge_interintra);
        let mask_w = if direct { w } else { w << sub_x };
        let maxv = (1i32 << self.bit_depth) - 1;
        let interintra = self.ib.interintra;
        let mask = std::mem::take(&mut self.mask);
        let p = &mut self.frame.planes[plane];
        let stride = p.stride;
        for i in 0..h {
            for j in 0..w {
                let m = if direct {
                    mask[i * mask_w + j] as i64
                } else if sub_x != 0 && sub_y == 0 {
                    round2(mask[i * mask_w + 2 * j] as i64 + mask[i * mask_w + 2 * j + 1] as i64, 1)
                } else {
                    round2(
                        mask[2 * i * mask_w + 2 * j] as i64
                            + mask[2 * i * mask_w + 2 * j + 1] as i64
                            + mask[(2 * i + 1) * mask_w + 2 * j] as i64
                            + mask[(2 * i + 1) * mask_w + 2 * j + 1] as i64,
                        2,
                    )
                };
                let dst = &mut p.data[(y + i) * stride + x + j];
                if interintra {
                    let pred0 = round2(preds[0][i * w + j] as i64, post_round).clamp(0, maxv as i64);
                    let pred1 = *dst as i64;
                    *dst = round2(m * pred1 + (64 - m) * pred0, 6) as u16;
                } else {
                    let pred0 = preds[0][i * w + j] as i64;
                    let pred1 = preds[1][i * w + j] as i64;
                    *dst = round2(m * pred0 + (64 - m) * pred1, 6 + post_round).clamp(0, maxv as i64) as u16;
                }
            }
        }
        self.mask = mask;
    }

    /// Distance weights process (7.11.3.15): FwdWeight / BckWeight for COMPOUND_DISTANCE.
    fn distance_weights(&self, cand_row: usize, cand_col: usize) -> (i32, i32) {
        let k = self.mi(cand_row.min(self.mi_rows - 1), cand_col.min(self.mi_cols - 1));
        let rf = self.ref_frames[k];
        let mut dist = [0i32; 2];
        for (list, d) in dist.iter_mut().enumerate() {
            let h = self.fh.order_hints[rf[list] as usize];
            *d = get_relative_dist(self.seq, h, self.fh.order_hint).abs().clamp(0, MAX_FRAME_DISTANCE);
        }
        let (d0, d1) = (dist[1], dist[0]);
        let order = d0 <= d1;
        let oi = order as usize;
        if d0 == 0 || d1 == 0 {
            return (Quant_Dist_Lookup[3][oi] as i32, Quant_Dist_Lookup[3][1 - oi] as i32);
        }
        let mut idx = 3usize;
        for ii in 0..3 {
            let c0 = Quant_Dist_Weight[ii][oi] as i32;
            let c1 = Quant_Dist_Weight[ii][1 - oi] as i32;
            let brk = if order { d0 * c0 > d1 * c1 } else { d0 * c0 < d1 * c1 };
            if brk {
                idx = ii;
                break;
            }
        }
        (Quant_Dist_Lookup[idx][oi] as i32, Quant_Dist_Lookup[idx][1 - oi] as i32)
    }
}

const WEDGE_HORIZONTAL: usize = 0;
const WEDGE_VERTICAL: usize = 1;
const WEDGE_OBLIQUE27: usize = 2;
const WEDGE_OBLIQUE63: usize = 3;
const WEDGE_OBLIQUE117: usize = 4;
const WEDGE_OBLIQUE153: usize = 5;

/// block_shape (7.11.3.11).
fn block_shape(bsize: usize) -> usize {
    let (w4, h4) = (Num_4x4_Blocks_Wide[bsize], Num_4x4_Blocks_High[bsize]);
    if h4 > w4 {
        0
    } else if h4 < w4 {
        1
    } else {
        2
    }
}

/// Wedge_Codebook (7.11.3.11): [shape][wedge index] -> (direction, xoff, yoff in eighths).
static WEDGE_CODEBOOK: [[(usize, i32, i32); WEDGE_TYPES as usize]; 3] = [
    [
        (WEDGE_OBLIQUE27, 4, 4),
        (WEDGE_OBLIQUE63, 4, 4),
        (WEDGE_OBLIQUE117, 4, 4),
        (WEDGE_OBLIQUE153, 4, 4),
        (WEDGE_HORIZONTAL, 4, 2),
        (WEDGE_HORIZONTAL, 4, 4),
        (WEDGE_HORIZONTAL, 4, 6),
        (WEDGE_VERTICAL, 4, 4),
        (WEDGE_OBLIQUE27, 4, 2),
        (WEDGE_OBLIQUE27, 4, 6),
        (WEDGE_OBLIQUE153, 4, 2),
        (WEDGE_OBLIQUE153, 4, 6),
        (WEDGE_OBLIQUE63, 2, 4),
        (WEDGE_OBLIQUE63, 6, 4),
        (WEDGE_OBLIQUE117, 2, 4),
        (WEDGE_OBLIQUE117, 6, 4),
    ],
    [
        (WEDGE_OBLIQUE27, 4, 4),
        (WEDGE_OBLIQUE63, 4, 4),
        (WEDGE_OBLIQUE117, 4, 4),
        (WEDGE_OBLIQUE153, 4, 4),
        (WEDGE_VERTICAL, 2, 4),
        (WEDGE_VERTICAL, 4, 4),
        (WEDGE_VERTICAL, 6, 4),
        (WEDGE_HORIZONTAL, 4, 4),
        (WEDGE_OBLIQUE27, 4, 2),
        (WEDGE_OBLIQUE27, 4, 6),
        (WEDGE_OBLIQUE153, 4, 2),
        (WEDGE_OBLIQUE153, 4, 6),
        (WEDGE_OBLIQUE63, 2, 4),
        (WEDGE_OBLIQUE63, 6, 4),
        (WEDGE_OBLIQUE117, 2, 4),
        (WEDGE_OBLIQUE117, 6, 4),
    ],
    [
        (WEDGE_OBLIQUE27, 4, 4),
        (WEDGE_OBLIQUE63, 4, 4),
        (WEDGE_OBLIQUE117, 4, 4),
        (WEDGE_OBLIQUE153, 4, 4),
        (WEDGE_HORIZONTAL, 4, 2),
        (WEDGE_HORIZONTAL, 4, 6),
        (WEDGE_VERTICAL, 2, 4),
        (WEDGE_VERTICAL, 6, 4),
        (WEDGE_OBLIQUE27, 4, 2),
        (WEDGE_OBLIQUE27, 4, 6),
        (WEDGE_OBLIQUE153, 4, 2),
        (WEDGE_OBLIQUE153, 4, 6),
        (WEDGE_OBLIQUE63, 2, 4),
        (WEDGE_OBLIQUE63, 6, 4),
        (WEDGE_OBLIQUE117, 2, 4),
        (WEDGE_OBLIQUE117, 6, 4),
    ],
];

/// WedgeMasks[MiSize][wedge_sign][wedge_index], a flat w*h mask per entry
/// (empty where Wedge_Bits[MiSize] is 0). Built once, from the 1-D master
/// masks and the codebook (7.11.3.11's initialise_wedge_mask_table).
static WEDGE_TABLE: std::sync::OnceLock<Vec<[[Vec<u8>; WEDGE_TYPES as usize]; 2]>> = std::sync::OnceLock::new();

fn wedge_mask(mi_size: usize, sign: usize, index: usize) -> &'static [u8] {
    &WEDGE_TABLE.get_or_init(build_wedge_table)[mi_size][sign][index]
}

fn build_wedge_table() -> Vec<[[Vec<u8>; WEDGE_TYPES as usize]; 2]> {
    const M: usize = MASK_MASTER_SIZE as usize;
    let mut master = vec![vec![vec![0u8; M]; M]; 6];
    for j in 0..M {
        let mut shift = (M / 4) as isize;
        let mut i = 0;
        while i < M {
            let idx_even = (j as isize - shift).clamp(0, M as isize - 1) as usize;
            master[WEDGE_OBLIQUE63][i][j] = Wedge_Master_Oblique_Even[idx_even];
            shift -= 1;
            let idx_odd = (j as isize - shift).clamp(0, M as isize - 1) as usize;
            master[WEDGE_OBLIQUE63][i + 1][j] = Wedge_Master_Oblique_Odd[idx_odd];
            master[WEDGE_VERTICAL][i][j] = Wedge_Master_Vertical[j];
            master[WEDGE_VERTICAL][i + 1][j] = Wedge_Master_Vertical[j];
            i += 2;
        }
    }
    for i in 0..M {
        for j in 0..M {
            let msk = master[WEDGE_OBLIQUE63][i][j];
            master[WEDGE_OBLIQUE27][j][i] = msk;
            master[WEDGE_OBLIQUE117][i][M - 1 - j] = 64 - msk;
            master[WEDGE_OBLIQUE153][M - 1 - j][i] = 64 - msk;
            let v = master[WEDGE_VERTICAL][i][j];
            master[WEDGE_HORIZONTAL][j][i] = v;
        }
    }
    let mut table: Vec<[[Vec<u8>; WEDGE_TYPES as usize]; 2]> =
        (0..BLOCK_SIZES as usize).map(|_| std::array::from_fn(|_| std::array::from_fn(|_| Vec::new()))).collect();
    for bsize in BLOCK_8X8..BLOCK_SIZES as usize {
        if Wedge_Bits[bsize] > 0 {
            let (w, h) = (block_width(bsize), block_height(bsize));
            let shape = block_shape(bsize);
            for (wedge, &(dir, xoff8, yoff8)) in WEDGE_CODEBOOK[shape].iter().enumerate() {
                let xoff = (M as isize / 2 - ((xoff8 * w as i32) >> 3) as isize) as usize;
                let yoff = (M as isize / 2 - ((yoff8 * h as i32) >> 3) as isize) as usize;
                let mut sum = 0i64;
                for i in 0..w {
                    sum += master[dir][yoff][xoff + i] as i64;
                }
                for i in 1..h {
                    sum += master[dir][yoff + i][xoff] as i64;
                }
                let avg = (sum + ((w + h - 1) / 2) as i64) / (w + h - 1) as i64;
                let flip_sign = avg < 32;
                let mut m0 = vec![0u8; w * h];
                let mut m1 = vec![0u8; w * h];
                for i in 0..h {
                    for j in 0..w {
                        let v = master[dir][yoff + i][xoff + j];
                        m0[i * w + j] = v;
                        m1[i * w + j] = 64 - v;
                    }
                }
                table[bsize][flip_sign as usize][wedge] = m0;
                table[bsize][!flip_sign as usize][wedge] = m1;
            }
        }
    }
    table
}

/// Difference weight mask process (7.11.3.12).
fn diffwtd_mask(p0: &[i32], p1: &[i32], w: usize, h: usize, mask_type: bool, bit_depth: u32, post_round: u32) -> Vec<u8> {
    let shift = (bit_depth - 8) + post_round;
    let mut mask = vec![0u8; w * h];
    for i in 0..w * h {
        let diff = round2((p0[i] - p1[i]).abs() as i64, shift);
        let m = (38 + diff / 16).clamp(0, 64) as u8;
        mask[i] = if mask_type { 64 - m } else { m };
    }
    mask
}

/// Compound average one row: `out[j] = round2(a[j]+b[j], 1+post_round)` clamped to `[0, maxv]`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn compound_avg_row_avx2(a: &[i32], b: &[i32], out: &mut [u16], post_round: u32, maxv: i32) {
    use std::arch::x86_64::*;
    let n = 1u32 + post_round;
    let bias = if n == 0 { 0i32 } else { 1i32 << (n - 1) };
    let bias_v = _mm256_set1_epi32(bias);
    let sh_v = _mm256_set1_epi32(n as i32);
    let zero = _mm256_setzero_si256();
    let mx = _mm256_set1_epi32(maxv);
    let w = out.len();
    let mut j = 0;
    while j + 8 <= w {
        let s = _mm256_add_epi32(
            _mm256_loadu_si256(a.as_ptr().add(j) as *const __m256i),
            _mm256_loadu_si256(b.as_ptr().add(j) as *const __m256i),
        );
        let r = if n == 0 { s } else { _mm256_srav_epi32(_mm256_add_epi32(s, bias_v), sh_v) };
        let c = _mm256_min_epi32(_mm256_max_epi32(r, zero), mx);
        // Store i32 then narrow — packs would saturate above 10-bit peak (maxv may be 16-bit).
        let mut tmp = [0i32; 8];
        _mm256_storeu_si256(tmp.as_mut_ptr() as *mut __m256i, c);
        for (k, v) in tmp.iter().enumerate() {
            *out.get_unchecked_mut(j + k) = *v as u16;
        }
        j += 8;
    }
    while j < w {
        out[j] = round2((a[j] + b[j]) as i64, n).clamp(0, maxv as i64) as u16;
        j += 1;
    }
}

/// Distance-weighted compound one row: `out[j] = round2(fwd*a[j]+bck*b[j], 4+post_round)` clamped.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn compound_distance_row_avx2(a: &[i32], b: &[i32], out: &mut [u16], fwd: i32, bck: i32, post_round: u32, maxv: i32) {
    use std::arch::x86_64::*;
    let n = 4u32 + post_round;
    let bias = if n == 0 { 0i32 } else { 1i32 << (n - 1) };
    let bias_v = _mm256_set1_epi32(bias);
    let sh_v = _mm256_set1_epi32(n as i32);
    let fwd_v = _mm256_set1_epi32(fwd);
    let bck_v = _mm256_set1_epi32(bck);
    let zero = _mm256_setzero_si256();
    let mx = _mm256_set1_epi32(maxv);
    let w = out.len();
    let mut j = 0;
    while j + 8 <= w {
        // Same wrapping i32 mul/add as the scalar path before the i64 round.
        let s = _mm256_add_epi32(
            _mm256_mullo_epi32(fwd_v, _mm256_loadu_si256(a.as_ptr().add(j) as *const __m256i)),
            _mm256_mullo_epi32(bck_v, _mm256_loadu_si256(b.as_ptr().add(j) as *const __m256i)),
        );
        let r = if n == 0 { s } else { _mm256_srav_epi32(_mm256_add_epi32(s, bias_v), sh_v) };
        let c = _mm256_min_epi32(_mm256_max_epi32(r, zero), mx);
        let mut tmp = [0i32; 8];
        _mm256_storeu_si256(tmp.as_mut_ptr() as *mut __m256i, c);
        for (k, v) in tmp.iter().enumerate() {
            *out.get_unchecked_mut(j + k) = *v as u16;
        }
        j += 8;
    }
    while j < w {
        out[j] = round2((fwd * a[j] + bck * b[j]) as i64, n).clamp(0, maxv as i64) as u16;
        j += 1;
    }
}

/// Intra mode variant mask process (7.11.3.13).
fn intra_mode_variant_mask(mode: usize, w: usize, h: usize) -> Vec<u8> {
    let size_scale = MAX_SB_SIZE as usize / w.max(h);
    let mut mask = vec![0u8; w * h];
    for i in 0..h {
        for j in 0..w {
            mask[i * w + j] = if mode == II_V_PRED as usize {
                Ii_Weights_1d[i * size_scale]
            } else if mode == II_H_PRED as usize {
                Ii_Weights_1d[j * size_scale]
            } else if mode == II_SMOOTH_PRED as usize {
                Ii_Weights_1d[i.min(j) * size_scale]
            } else {
                32
            };
        }
    }
    mask
}

/// Resolve divisor process (7.11.3.7): (divShift, divFactor) to divide by d.
fn resolve_divisor(d: i64) -> (i64, i64) {
    let ad = d.abs();
    let n = 63 - ad.leading_zeros() as i64;
    let e = ad - (1i64 << n);
    let f = if n > DIV_LUT_BITS as i64 { round2(e, (n - DIV_LUT_BITS as i64) as u32) } else { e << (DIV_LUT_BITS as i64 - n) };
    let shift = n + DIV_LUT_PREC_BITS as i64;
    let factor = if d < 0 { -(Div_Lut[f as usize] as i64) } else { Div_Lut[f as usize] as i64 };
    (shift, factor)
}

/// Setup shear process (7.11.3.6): (warpValid, alpha, beta, gamma, delta).
pub(super) fn setup_shear(p: &[i32; 6]) -> (bool, i32, i32, i32, i32) {
    let c16 = |v: i64| v.clamp(-32768, 32767);
    let alpha0 = c16(p[2] as i64 - (1 << WARPEDMODEL_PREC_BITS));
    let beta0 = c16(p[3] as i64);
    let (div_shift, div_factor) = resolve_divisor(p[2] as i64);
    let v = (p[4] as i64) << WARPEDMODEL_PREC_BITS;
    let gamma0 = c16(round2signed(v * div_factor, div_shift as u32));
    let w = p[3] as i64 * p[4] as i64;
    let delta0 = c16(p[5] as i64 - round2signed(w * div_factor, div_shift as u32) - (1 << WARPEDMODEL_PREC_BITS));
    let r = |x: i64| (round2signed(x, WARP_PARAM_REDUCE_BITS as u32) << WARP_PARAM_REDUCE_BITS) as i32;
    let (alpha, beta, gamma, delta) = (r(alpha0), r(beta0), r(gamma0), r(delta0));
    let one = 1i64 << WARPEDMODEL_PREC_BITS;
    let valid = !(4 * (alpha as i64).abs() + 7 * (beta as i64).abs() >= one || 4 * (gamma as i64).abs() + 4 * (delta as i64).abs() >= one);
    (valid, alpha, beta, gamma, delta)
}

/// Block warp process (7.11.3.5): one 8x8 piece (i8, j8) of the w x h prediction.
fn block_warp(refp: &Plane, params: &[i32; 6], last_x: i64, last_y: i64, sub_x: usize, sub_y: usize, x: usize, y: usize, i8: usize, j8: usize, w: usize, h: usize, round0: u32, round1: u32, pred: &mut [i32]) {
    let src_x = ((x + j8 * 8 + 4) << sub_x) as i64;
    let src_y = ((y + i8 * 8 + 4) << sub_y) as i64;
    let p = |i: usize| params[i] as i64;
    let dst_x = p(2) * src_x + p(3) * src_y + p(0);
    let dst_y = p(4) * src_x + p(5) * src_y + p(1);
    let (_, alpha, beta, gamma, delta) = setup_shear(params);
    let x4 = dst_x >> sub_x;
    let y4 = dst_y >> sub_y;
    let ix4 = x4 >> WARPEDMODEL_PREC_BITS;
    let sx4 = x4 & ((1 << WARPEDMODEL_PREC_BITS) - 1);
    let iy4 = y4 >> WARPEDMODEL_PREC_BITS;
    let sy4 = y4 & ((1 << WARPEDMODEL_PREC_BITS) - 1);
    let mut inter = [[0i32; 8]; 15];
    for i1 in -7i64..8 {
        let row = (iy4 + i1).clamp(0, last_y) as usize;
        for i2 in -4i64..4 {
            let sx = sx4 + alpha as i64 * i2 + beta as i64 * i1;
            let offs = (round2(sx, WARPEDDIFF_PREC_BITS as u32) + WARPEDPIXEL_PREC_SHIFTS as i64) as usize;
            let mut s = 0i64;
            for i3 in 0..8i64 {
                let col = (ix4 + i2 - 3 + i3).clamp(0, last_x) as usize;
                s += Warped_Filters[offs][i3 as usize] as i64 * refp.at(col, row) as i64;
            }
            inter[(i1 + 7) as usize][(i2 + 4) as usize] = round2(s, round0) as i32;
        }
    }
    let lim_i = 4i64.min(h as i64 - i8 as i64 * 8 - 4);
    let lim_j = 4i64.min(w as i64 - j8 as i64 * 8 - 4);
    for i1 in -4i64..lim_i {
        for i2 in -4i64..lim_j {
            let sy = sy4 + gamma as i64 * i2 + delta as i64 * i1;
            let offs = (round2(sy, WARPEDDIFF_PREC_BITS as u32) + WARPEDPIXEL_PREC_SHIFTS as i64) as usize;
            let mut s = 0i64;
            for i3 in 0..8i64 {
                s += Warped_Filters[offs][i3 as usize] as i64 * inter[(i1 + i3 + 4) as usize][(i2 + 4) as usize] as i64;
            }
            let (py, px) = ((i8 as i64 * 8 + i1 + 4) as usize, (j8 as i64 * 8 + i2 + 4) as usize);
            pred[py * w + px] = round2(s, round1) as i32;
        }
    }
}

/// 7.11.3.4: sub-pixel interpolation of a w x h block from `refp`, positions in
/// 1/1024 sample units. Output (before the final rounding) goes to `pred`.
/// Built twice: plain and for AVX2 (picked when the CPU has it); the same code,
/// so the same result bit for bit.
#[allow(clippy::too_many_arguments)]
fn block_inter_prediction(
    refp: &Plane, last_x: i64, last_y: i64, x: i64, y: i64, x_step: i64, y_step: i64, w: usize, h: usize, filt: [u8; 2],
    round0: u32, round1: u32, tmp: &mut Vec<i32>, pred: &mut Vec<i32>,
) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: only called when the CPU has AVX2.
        unsafe { block_inter_prediction_avx2(refp, last_x, last_y, x, y, x_step, y_step, w, h, filt, round0, round1, tmp, pred) };
        return;
    }
    block_inter_prediction_body(refp, last_x, last_y, x, y, x_step, y_step, w, h, filt, round0, round1, tmp, pred);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn block_inter_prediction_avx2(
    refp: &Plane, last_x: i64, last_y: i64, x: i64, y: i64, x_step: i64, y_step: i64, w: usize, h: usize, filt: [u8; 2],
    round0: u32, round1: u32, tmp: &mut Vec<i32>, pred: &mut Vec<i32>,
) {
    use std::arch::x86_64::*;
    if w < 8 {
        return block_inter_prediction_body(refp, last_x, last_y, x, y, x_step, y_step, w, h, filt, round0, round1, tmp, pred);
    }
    // Scaled refs: horizontal uses contiguous MAC when taps sit inside; vertical MAC is AVX2.
    if x_step != 1024 || y_step != 1024 {
        return block_inter_prediction_scaled_avx2(refp, last_x, last_y, x, y, x_step, y_step, w, h, filt, round0, round1, tmp, pred);
    }
    let inter_h = ((((h as i64 - 1) * y_step + (1 << 10) - 1) >> 10) + 8) as usize;
    let small = |f: u8| -> usize {
        match f as i32 {
            EIGHTTAP | EIGHTTAP_SHARP => 4,
            EIGHTTAP_SMOOTH => 5,
            v => v as usize,
        }
    };
    let fx_idx = if w <= 4 { small(filt[1]) } else { filt[1] as usize };
    let fy_idx = if h <= 4 { small(filt[0]) } else { filt[0] as usize };
    tmp.clear();
    tmp.resize(inter_h * w, 0);
    pred.clear();
    pred.resize(w * h, 0);
    let r0 = 1i32 << (round0 - 1);
    let r1 = 1i32 << (round1 - 1);
    let stride = refp.stride;
    let data = &refp.data;
    let y0 = (y >> 10) - 3;
    let fx = ((x >> 6) & 15) as usize;
    let fy = ((y >> 6) & 15) as usize;
    let x0 = (x >> 10) - 3;
    let inside = x0 >= 0 && x0 + w as i64 + 7 <= last_x + 1 && y0 >= 0 && y0 + h as i64 + 7 <= last_y + 1;
    if fx == 0 && fy == 0 {
        let sh = 14 - round0 - round1;
        let shv = _mm256_set1_epi32(sh as i32);
        for r in 0..h {
            let ry = (y0 + 3 + r as i64).clamp(0, last_y) as usize;
            let row = &data[ry * stride..];
            let out = &mut pred[r * w..r * w + w];
            if inside {
                let src = &row[(x0 + 3) as usize..(x0 + 3) as usize + w];
                let mut i = 0;
                while i + 8 <= w {
                    let v = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
                    let wide = _mm256_cvtepu16_epi32(v);
                    _mm256_storeu_si256(out.as_mut_ptr().add(i) as *mut __m256i, _mm256_sllv_epi32(wide, shv));
                    i += 8;
                }
                while i < w {
                    out[i] = (src[i] as i32) << sh;
                    i += 1;
                }
            } else {
                for (c, o) in out.iter_mut().enumerate() {
                    *o = (row[(x0 + 3 + c as i64).clamp(0, last_x) as usize] as i32) << sh;
                }
            }
        }
        return;
    }
    let hf = &SUBPEL_FILTERS[fx_idx][fx];
    let rows_needed = if fy == 0 { 3..3 + h } else { 0..inter_h };
    let mut line = [0u16; 136];
    for r in rows_needed {
        let ry = (y0 + r as i64).clamp(0, last_y) as usize;
        let row = &data[ry * stride..];
        let src: &[u16] = if inside {
            &row[x0 as usize..x0 as usize + w + 7]
        } else {
            for (k, v) in line.iter_mut().enumerate().take(w + 7) {
                *v = row[(x0 + k as i64).clamp(0, last_x) as usize];
            }
            &line[..w + 7]
        };
        let out = &mut tmp[r * w..r * w + w];
        if fx == 0 {
            let sh = 7 - round0;
            let shv = _mm256_set1_epi32(sh as i32);
            let mut i = 0;
            while i + 8 <= w {
                let v = _mm_loadu_si128(src.as_ptr().add(i + 3) as *const __m128i);
                let wide = _mm256_cvtepu16_epi32(v);
                _mm256_storeu_si256(out.as_mut_ptr().add(i) as *mut __m256i, _mm256_sllv_epi32(wide, shv));
                i += 8;
            }
            while i < w {
                out[i] = (src[i + 3] as i32) << sh;
                i += 1;
            }
        } else {
            hfilter_row(src, hf, r0, round0, out);
        }
    }
    let vf = &SUBPEL_FILTERS[fy_idx][fy];
    let r1v = _mm256_set1_epi32(r1);
    let r1sh = _mm256_set1_epi32(round1 as i32);
    for r in 0..h {
        let out = &mut pred[r * w..r * w + w];
        if fy == 0 {
            let sh = 7i32 - round1 as i32;
            let src = &tmp[(r + 3) * w..(r + 3) * w + w];
            if sh >= 0 {
                let shv = _mm256_set1_epi32(sh);
                let mut i = 0;
                while i + 8 <= w {
                    let v = _mm256_loadu_si256(src.as_ptr().add(i) as *const __m256i);
                    _mm256_storeu_si256(out.as_mut_ptr().add(i) as *mut __m256i, _mm256_sllv_epi32(v, shv));
                    i += 8;
                }
                while i < w {
                    out[i] = src[i] << sh;
                    i += 1;
                }
            } else {
                for (o, v) in out.iter_mut().zip(src) {
                    *o = (*v * 128 + r1) >> round1;
                }
            }
            continue;
        }
        let mut i = 0;
        while i + 8 <= w {
            let mut acc = r1v;
            for t in 0..8 {
                let f = vf[t] as i32;
                if f == 0 {
                    continue;
                }
                let src = _mm256_loadu_si256(tmp.as_ptr().add((r + t) * w + i) as *const __m256i);
                acc = _mm256_add_epi32(acc, _mm256_mullo_epi32(src, _mm256_set1_epi32(f)));
            }
            _mm256_storeu_si256(out.as_mut_ptr().add(i) as *mut __m256i, _mm256_srav_epi32(acc, r1sh));
            i += 8;
        }
        while i < w {
            let mut s = r1;
            for t in 0..8 {
                s += vf[t] as i32 * tmp[(r + t) * w + i];
            }
            out[i] = s >> round1;
            i += 1;
        }
    }
}

/// Scaled (or anisotropically stepped) inter: horizontal gathers eight columns
/// when every tap window sits inside the plane; vertical 8-tap uses AVX2 across `tmp`.
#[cfg(target_arch = "x86_64")]
/// Eight consecutive samples × 8-tap filter → one i32 sum (no round).
#[target_feature(enable = "avx2")]
unsafe fn scaled_h_mac8(row: &[u16], base: usize, filter: &[i16; 8]) -> i32 {
    use std::arch::x86_64::*;
    let a = _mm_loadu_si128(row.as_ptr().add(base) as *const __m128i);
    let f = _mm_loadu_si128(filter.as_ptr() as *const __m128i);
    let prod = _mm_madd_epi16(a, f); // four i32 partial sums of adjacent pairs
    let hi = _mm_shuffle_epi32(prod, 0b11_10_11_10);
    let s2 = _mm_add_epi32(prod, hi);
    let s1 = _mm_add_epi32(s2, _mm_shuffle_epi32(s2, 0b01_01_01_01));
    _mm_cvtsi128_si32(s1)
}

/// Eight independent columns: gather taps by column base, MAC with per-column filters.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scaled_h_cols8(row: &[u16], bases: [usize; 8], filters: [&[i16; 8]; 8], r0: i32, round0: u32, out: &mut [i32]) {
    use std::arch::x86_64::*;
    let mut acc = _mm256_set1_epi32(r0);
    for t in 0..8 {
        // set_epi32 is high→low; out[0] is the lowest lane.
        let samp = _mm256_set_epi32(
            row[bases[7] + t] as i32,
            row[bases[6] + t] as i32,
            row[bases[5] + t] as i32,
            row[bases[4] + t] as i32,
            row[bases[3] + t] as i32,
            row[bases[2] + t] as i32,
            row[bases[1] + t] as i32,
            row[bases[0] + t] as i32,
        );
        let f = _mm256_set_epi32(
            filters[7][t] as i32,
            filters[6][t] as i32,
            filters[5][t] as i32,
            filters[4][t] as i32,
            filters[3][t] as i32,
            filters[2][t] as i32,
            filters[1][t] as i32,
            filters[0][t] as i32,
        );
        acc = _mm256_add_epi32(acc, _mm256_mullo_epi32(samp, f));
    }
    let shifted = _mm256_srav_epi32(acc, _mm256_set1_epi32(round0 as i32));
    _mm256_storeu_si256(out.as_mut_ptr() as *mut __m256i, shifted);
}

unsafe fn block_inter_prediction_scaled_avx2(
    refp: &Plane, last_x: i64, last_y: i64, x: i64, y: i64, x_step: i64, y_step: i64, w: usize, h: usize, filt: [u8; 2],
    round0: u32, round1: u32, tmp: &mut Vec<i32>, pred: &mut Vec<i32>,
) {
    use std::arch::x86_64::*;
    let inter_h = ((((h as i64 - 1) * y_step + (1 << 10) - 1) >> 10) + 8) as usize;
    let small = |f: u8| -> usize {
        match f as i32 {
            EIGHTTAP | EIGHTTAP_SHARP => 4,
            EIGHTTAP_SMOOTH => 5,
            v => v as usize,
        }
    };
    let fx_idx = if w <= 4 { small(filt[1]) } else { filt[1] as usize };
    let fy_idx = if h <= 4 { small(filt[0]) } else { filt[0] as usize };
    tmp.clear();
    tmp.resize(inter_h * w, 0);
    pred.clear();
    pred.resize(w * h, 0);
    let r0 = 1i32 << (round0 - 1);
    let r1 = 1i32 << (round1 - 1);
    let stride = refp.stride;
    let data = &refp.data;
    let y0 = (y >> 10) - 3;
    // Horizontal: when the 8 taps for a sample sit inside the plane, one
    // contiguous u16 load + madd replaces eight scalar clamps.
    let h_inside = |p: i64| {
        let b = (p >> 10) - 3;
        b >= 0 && b + 7 <= last_x
    };
    for r in 0..inter_h {
        let ry = (y0 + r as i64).clamp(0, last_y) as usize;
        let row = &data[ry * stride..];
        let mut c = 0;
        while c < w {
            if c + 8 <= w {
                let mut bases = [0usize; 8];
                let mut filters: [&[i16; 8]; 8] = [&SUBPEL_FILTERS[0][0]; 8];
                let mut all_in = true;
                for i in 0..8 {
                    let p = x + x_step * (c + i) as i64;
                    filters[i] = &SUBPEL_FILTERS[fx_idx][((p >> 6) & 15) as usize];
                    if h_inside(p) {
                        bases[i] = ((p >> 10) - 3) as usize;
                    } else {
                        all_in = false;
                        break;
                    }
                }
                if all_in {
                    scaled_h_cols8(row, bases, filters, r0, round0, &mut tmp[r * w + c..r * w + c + 8]);
                    c += 8;
                    continue;
                }
            }
            let p = x + x_step * c as i64;
            let filter = &SUBPEL_FILTERS[fx_idx][((p >> 6) & 15) as usize];
            let s = if h_inside(p) {
                let base = ((p >> 10) - 3) as usize;
                scaled_h_mac8(row, base, filter)
            } else {
                let mut s = 0i32;
                for t in 0..8 {
                    let xx = ((p >> 10) + t as i64 - 3).clamp(0, last_x) as usize;
                    s += filter[t] as i32 * row[xx] as i32;
                }
                s
            };
            tmp[r * w + c] = (s + r0) >> round0;
            c += 1;
        }
    }
    let r1v = _mm256_set1_epi32(r1);
    let r1sh = _mm256_set1_epi32(round1 as i32);
    for r in 0..h {
        let p = (y & 1023) + y_step * r as i64;
        let filter = &SUBPEL_FILTERS[fy_idx][((p >> 6) & 15) as usize];
        let base = (p >> 10) as usize;
        let out = &mut pred[r * w..r * w + w];
        let mut i = 0;
        while i + 8 <= w {
            let mut acc = r1v;
            for t in 0..8 {
                let f = filter[t] as i32;
                if f == 0 {
                    continue;
                }
                let src = _mm256_loadu_si256(tmp.as_ptr().add((base + t) * w + i) as *const __m256i);
                acc = _mm256_add_epi32(acc, _mm256_mullo_epi32(src, _mm256_set1_epi32(f)));
            }
            _mm256_storeu_si256(out.as_mut_ptr().add(i) as *mut __m256i, _mm256_srav_epi32(acc, r1sh));
            i += 8;
        }
        while i < w {
            let mut s = r1;
            for t in 0..8 {
                s += filter[t] as i32 * tmp[(base + t) * w + i];
            }
            out[i] = s >> round1;
            i += 1;
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn block_inter_prediction_body(
    refp: &Plane, last_x: i64, last_y: i64, x: i64, y: i64, x_step: i64, y_step: i64, w: usize, h: usize, filt: [u8; 2],
    round0: u32, round1: u32, tmp: &mut Vec<i32>, pred: &mut Vec<i32>,
) {
    let inter_h = ((((h as i64 - 1) * y_step + (1 << 10) - 1) >> 10) + 8) as usize;
    let small = |f: u8| -> usize {
        match f as i32 {
            EIGHTTAP | EIGHTTAP_SHARP => 4,
            EIGHTTAP_SMOOTH => 5,
            v => v as usize,
        }
    };
    let fx_idx = if w <= 4 { small(filt[1]) } else { filt[1] as usize };
    let fy_idx = if h <= 4 { small(filt[0]) } else { filt[0] as usize };
    tmp.clear();
    tmp.resize(inter_h * w, 0);
    pred.clear();
    pred.resize(w * h, 0);
    let r0 = 1i32 << (round0 - 1);
    let r1 = 1i32 << (round1 - 1);
    let stride = refp.stride;
    let data = &refp.data;
    let y0 = (y >> 10) - 3;
    if x_step == 1024 && y_step == 1024 {
        // Unscaled (the usual case): one filter phase for the whole block.
        let fx = ((x >> 6) & 15) as usize;
        let fy = ((y >> 6) & 15) as usize;
        let x0 = (x >> 10) - 3;
        let inside = x0 >= 0 && x0 + w as i64 + 7 <= last_x + 1 && y0 >= 0 && y0 + h as i64 + 7 <= last_y + 1;
        // Whole-sample position: the filters are a plain copy (phase 0 is
        // 128 at the centre tap), so pred = sample << (14 - round0 - round1).
        if fx == 0 && fy == 0 {
            let sh = 14 - round0 - round1;
            for r in 0..h {
                let ry = (y0 + 3 + r as i64).clamp(0, last_y) as usize;
                let row = &data[ry * stride..];
                let out = &mut pred[r * w..r * w + w];
                if inside {
                    let src = &row[(x0 + 3) as usize..(x0 + 3) as usize + w];
                    for (o, v) in out.iter_mut().zip(src) {
                        *o = (*v as i32) << sh;
                    }
                } else {
                    for (c, o) in out.iter_mut().enumerate() {
                        *o = (row[(x0 + 3 + c as i64).clamp(0, last_x) as usize] as i32) << sh;
                    }
                }
            }
            return;
        }
        // Horizontal pass into tmp (rows y0 .. y0 + h + 7); phase 0 = copy.
        let hf = &SUBPEL_FILTERS[fx_idx][fx];
        let rows_needed = if fy == 0 { 3..3 + h } else { 0..inter_h };
        // Edge-extended row for blocks that reach past the picture (w <= 128).
        let mut line = [0u16; 136];
        for r in rows_needed {
            let ry = (y0 + r as i64).clamp(0, last_y) as usize;
            let row = &data[ry * stride..];
            let src: &[u16] = if inside {
                &row[x0 as usize..x0 as usize + w + 7]
            } else {
                for (k, v) in line.iter_mut().enumerate().take(w + 7) {
                    *v = row[(x0 + k as i64).clamp(0, last_x) as usize];
                }
                &line[..w + 7]
            };
            let out = &mut tmp[r * w..r * w + w];
            if fx == 0 {
                let sh = 7 - round0;
                for (o, v) in out.iter_mut().zip(&src[3..3 + w]) {
                    *o = (*v as i32) << sh;
                }
            } else {
                hfilter_row(src, hf, r0, round0, out);
            }
        }
        // Vertical pass; phase 0 = copy.
        let vf = &SUBPEL_FILTERS[fy_idx][fy];
        for r in 0..h {
            let out = &mut pred[r * w..r * w + w];
            if fy == 0 {
                let sh = 7i32 - round1 as i32;
                let src = &tmp[(r + 3) * w..(r + 3) * w + w];
                for (o, v) in out.iter_mut().zip(src) {
                    // (128 * v + r1) >> round1, exactly.
                    *o = if sh >= 0 { *v << sh } else { (*v * 128 + r1) >> round1 };
                }
                continue;
            }
            out.iter_mut().for_each(|o| *o = r1);
            for t in 0..8 {
                let f = vf[t] as i32;
                if f == 0 {
                    continue;
                }
                let src = &tmp[(r + t) * w..(r + t) * w + w];
                for (o, v) in out.iter_mut().zip(src) {
                    *o += f * *v;
                }
            }
            for o in out.iter_mut() {
                *o >>= round1;
            }
        }
        return;
    }
    // Scaled references (general case, per spec).
    for r in 0..inter_h {
        let ry = (y0 + r as i64).clamp(0, last_y) as usize;
        let row = &data[ry * stride..];
        for c in 0..w {
            let p = x + x_step * c as i64;
            let filter = &SUBPEL_FILTERS[fx_idx][((p >> 6) & 15) as usize];
            let mut s = 0i32;
            for t in 0..8 {
                let xx = ((p >> 10) + t as i64 - 3).clamp(0, last_x) as usize;
                s += filter[t] as i32 * row[xx] as i32;
            }
            tmp[r * w + c] = (s + r0) >> round0;
        }
    }
    for r in 0..h {
        let p = (y & 1023) + y_step * r as i64;
        let filter = &SUBPEL_FILTERS[fy_idx][((p >> 6) & 15) as usize];
        let base = (p >> 10) as usize;
        for c in 0..w {
            let mut s = 0i32;
            for t in 0..8 {
                s += filter[t] as i32 * tmp[(base + t) * w + c];
            }
            pred[r * w + c] = (s + r1) >> round1;
        }
    }
}

/// One row of the horizontal sub-pixel pass: out[c] = (r0 + sum of
/// hf[t] * src[c + t]) >> round0, for c < out.len() (src has out.len() + 7).
#[inline(always)]
fn hfilter_row(src: &[u16], hf: &[i16; 8], r0: i32, round0: u32, out: &mut [i32]) {
    let w = out.len();
    let mut done = 0;
    #[cfg(target_arch = "x86_64")]
    if w >= 8 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU has AVX2; reads stay inside src (checked there).
        done = unsafe { hfilter_row_avx2(src, hf, r0, round0, out) };
    }
    for c in done..w {
        let mut s = r0;
        for t in 0..8 {
            s += hf[t] as i32 * src[c + t] as i32;
        }
        out[c] = s >> round0;
    }
}

/// AVX2: 8 outputs at a time, taps in pairs (16-bit sample x 16-bit tap,
/// summed in pairs into 32 bits: the same integers as the plain loop, since
/// samples are at most 12 bits and taps at most 128). Returns how many
/// outputs it wrote (a multiple of 8).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
// SAFETY: only called when the CPU has AVX2; reads/writes stay inside the checked buffers.
unsafe fn hfilter_row_avx2(src: &[u16], hf: &[i16; 8], r0: i32, round0: u32, out: &mut [i32]) -> usize {
    use std::arch::x86_64::*;
    let w = out.len() & !7;
    assert!(src.len() >= w + 7);
    let pair = |t: usize| _mm256_set1_epi32(((hf[t + 1] as u16 as u32) << 16 | hf[t] as u16 as u32) as i32);
    let k = [pair(0), pair(2), pair(4), pair(6)];
    let rnd = _mm256_set1_epi32(r0);
    let sh = _mm_cvtsi32_si128(round0 as i32);
    let p = src.as_ptr();
    let mut c = 0;
    while c < w {
        let mut acc = rnd;
        for (j, kj) in k.iter().enumerate() {
            let t = 2 * j;
            // src[c + t + 0..8] and src[c + t + 1..9]: the last read ends at
            // index c + 7 + 8 <= w + 7 (inside src).
            let a = _mm_loadu_si128(p.add(c + t) as *const __m128i);
            let b = _mm_loadu_si128(p.add(c + t + 1) as *const __m128i);
            let lo = _mm_unpacklo_epi16(a, b);
            let hi = _mm_unpackhi_epi16(a, b);
            let ab = _mm256_set_m128i(hi, lo);
            acc = _mm256_add_epi32(acc, _mm256_madd_epi16(ab, *kj));
        }
        _mm256_storeu_si256(out.as_mut_ptr().add(c) as *mut __m256i, _mm256_sra_epi32(acc, sh));
        c += 8;
    }
    w
}

/// Subpel_Filters[ 6 ][ 16 ][ 8 ] (7.11.3.4).
static SUBPEL_FILTERS: [[[i16; 8]; 16]; 6] = [
    [
        [0, 0, 0, 128, 0, 0, 0, 0],
        [0, 2, -6, 126, 8, -2, 0, 0],
        [0, 2, -10, 122, 18, -4, 0, 0],
        [0, 2, -12, 116, 28, -8, 2, 0],
        [0, 2, -14, 110, 38, -10, 2, 0],
        [0, 2, -14, 102, 48, -12, 2, 0],
        [0, 2, -16, 94, 58, -12, 2, 0],
        [0, 2, -14, 84, 66, -12, 2, 0],
        [0, 2, -14, 76, 76, -14, 2, 0],
        [0, 2, -12, 66, 84, -14, 2, 0],
        [0, 2, -12, 58, 94, -16, 2, 0],
        [0, 2, -12, 48, 102, -14, 2, 0],
        [0, 2, -10, 38, 110, -14, 2, 0],
        [0, 2, -8, 28, 116, -12, 2, 0],
        [0, 0, -4, 18, 122, -10, 2, 0],
        [0, 0, -2, 8, 126, -6, 2, 0],
    ],
    [
        [0, 0, 0, 128, 0, 0, 0, 0],
        [0, 2, 28, 62, 34, 2, 0, 0],
        [0, 0, 26, 62, 36, 4, 0, 0],
        [0, 0, 22, 62, 40, 4, 0, 0],
        [0, 0, 20, 60, 42, 6, 0, 0],
        [0, 0, 18, 58, 44, 8, 0, 0],
        [0, 0, 16, 56, 46, 10, 0, 0],
        [0, -2, 16, 54, 48, 12, 0, 0],
        [0, -2, 14, 52, 52, 14, -2, 0],
        [0, 0, 12, 48, 54, 16, -2, 0],
        [0, 0, 10, 46, 56, 16, 0, 0],
        [0, 0, 8, 44, 58, 18, 0, 0],
        [0, 0, 6, 42, 60, 20, 0, 0],
        [0, 0, 4, 40, 62, 22, 0, 0],
        [0, 0, 4, 36, 62, 26, 0, 0],
        [0, 0, 2, 34, 62, 28, 2, 0],
    ],
    [
        [0, 0, 0, 128, 0, 0, 0, 0],
        [-2, 2, -6, 126, 8, -2, 2, 0],
        [-2, 6, -12, 124, 16, -6, 4, -2],
        [-2, 8, -18, 120, 26, -10, 6, -2],
        [-4, 10, -22, 116, 38, -14, 6, -2],
        [-4, 10, -22, 108, 48, -18, 8, -2],
        [-4, 10, -24, 100, 60, -20, 8, -2],
        [-4, 10, -24, 90, 70, -22, 10, -2],
        [-4, 12, -24, 80, 80, -24, 12, -4],
        [-2, 10, -22, 70, 90, -24, 10, -4],
        [-2, 8, -20, 60, 100, -24, 10, -4],
        [-2, 8, -18, 48, 108, -22, 10, -4],
        [-2, 6, -14, 38, 116, -22, 10, -4],
        [-2, 6, -10, 26, 120, -18, 8, -2],
        [-2, 4, -6, 16, 124, -12, 6, -2],
        [0, 2, -2, 8, 126, -6, 2, -2],
    ],
    [
        [0, 0, 0, 128, 0, 0, 0, 0],
        [0, 0, 0, 120, 8, 0, 0, 0],
        [0, 0, 0, 112, 16, 0, 0, 0],
        [0, 0, 0, 104, 24, 0, 0, 0],
        [0, 0, 0, 96, 32, 0, 0, 0],
        [0, 0, 0, 88, 40, 0, 0, 0],
        [0, 0, 0, 80, 48, 0, 0, 0],
        [0, 0, 0, 72, 56, 0, 0, 0],
        [0, 0, 0, 64, 64, 0, 0, 0],
        [0, 0, 0, 56, 72, 0, 0, 0],
        [0, 0, 0, 48, 80, 0, 0, 0],
        [0, 0, 0, 40, 88, 0, 0, 0],
        [0, 0, 0, 32, 96, 0, 0, 0],
        [0, 0, 0, 24, 104, 0, 0, 0],
        [0, 0, 0, 16, 112, 0, 0, 0],
        [0, 0, 0, 8, 120, 0, 0, 0],
    ],
    [
        [0, 0, 0, 128, 0, 0, 0, 0],
        [0, 0, -4, 126, 8, -2, 0, 0],
        [0, 0, -8, 122, 18, -4, 0, 0],
        [0, 0, -10, 116, 28, -6, 0, 0],
        [0, 0, -12, 110, 38, -8, 0, 0],
        [0, 0, -12, 102, 48, -10, 0, 0],
        [0, 0, -14, 94, 58, -10, 0, 0],
        [0, 0, -12, 84, 66, -10, 0, 0],
        [0, 0, -12, 76, 76, -12, 0, 0],
        [0, 0, -10, 66, 84, -12, 0, 0],
        [0, 0, -10, 58, 94, -14, 0, 0],
        [0, 0, -10, 48, 102, -12, 0, 0],
        [0, 0, -8, 38, 110, -12, 0, 0],
        [0, 0, -6, 28, 116, -10, 0, 0],
        [0, 0, -4, 18, 122, -8, 0, 0],
        [0, 0, -2, 8, 126, -4, 0, 0],
    ],
    [
        [0, 0, 0, 128, 0, 0, 0, 0],
        [0, 0, 30, 62, 34, 2, 0, 0],
        [0, 0, 26, 62, 36, 4, 0, 0],
        [0, 0, 22, 62, 40, 4, 0, 0],
        [0, 0, 20, 60, 42, 6, 0, 0],
        [0, 0, 18, 58, 44, 8, 0, 0],
        [0, 0, 16, 56, 46, 10, 0, 0],
        [0, 0, 14, 54, 48, 12, 0, 0],
        [0, 0, 12, 52, 52, 12, 0, 0],
        [0, 0, 12, 48, 54, 14, 0, 0],
        [0, 0, 10, 46, 56, 16, 0, 0],
        [0, 0, 8, 44, 58, 18, 0, 0],
        [0, 0, 6, 42, 60, 20, 0, 0],
        [0, 0, 4, 40, 62, 22, 0, 0],
        [0, 0, 4, 36, 62, 26, 0, 0],
        [0, 0, 2, 34, 62, 30, 0, 0],
    ],
];

#[cfg(test)]
mod scaled_tests {
    use super::*;
    use crate::media::av1_decode::Plane;

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn compound_avg_row_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        for (w, post_round, maxv) in [(8usize, 0u32, 255i32), (16, 1, 255), (12, 3, 1023), (9, 0, 255)] {
            let a: Vec<i32> = (0..w).map(|i| ((i * 37 + 3) % (maxv as usize + 1)) as i32 - 20).collect();
            let b: Vec<i32> = (0..w).map(|i| ((i * 19 + 11) % (maxv as usize + 1)) as i32 + 5).collect();
            let mut want = vec![0u16; w];
            for j in 0..w {
                want[j] = round2((a[j] + b[j]) as i64, 1 + post_round).clamp(0, maxv as i64) as u16;
            }
            let mut got = vec![0u16; w];
            // SAFETY: AVX2 checked; buffers length w.
            unsafe {
                compound_avg_row_avx2(&a, &b, &mut got, post_round, maxv);
            }
            assert_eq!(want, got, "w={w} post_round={post_round} maxv={maxv}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn compound_distance_row_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        for (w, fwd, bck, post_round, maxv) in [
            (8usize, 9i32, 7i32, 0u32, 255i32),
            (16, 12, 4, 1, 255),
            (12, 5, 11, 3, 1023),
            (9, 16, 0, 0, 255),
            (8, 0, 16, 2, 255),
        ] {
            let a: Vec<i32> = (0..w).map(|i| ((i * 37 + 3) % (maxv as usize + 1)) as i32 - 20).collect();
            let b: Vec<i32> = (0..w).map(|i| ((i * 19 + 11) % (maxv as usize + 1)) as i32 + 5).collect();
            let mut want = vec![0u16; w];
            for j in 0..w {
                want[j] = round2((fwd * a[j] + bck * b[j]) as i64, 4 + post_round).clamp(0, maxv as i64) as u16;
            }
            let mut got = vec![0u16; w];
            // SAFETY: AVX2 checked; buffers length w.
            unsafe {
                compound_distance_row_avx2(&a, &b, &mut got, fwd, bck, post_round, maxv);
            }
            assert_eq!(want, got, "w={w} fwd={fwd} bck={bck} post_round={post_round}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn scaled_vertical_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut data = vec![0u16; 64 * 64];
        for (i, v) in data.iter_mut().enumerate() {
            *v = ((i * 37) % 1024) as u16;
        }
        let plane = Plane { data, stride: 64, width: 64, height: 64 };
        let filt = [EIGHTTAP as u8, EIGHTTAP as u8];
        let mut tmp_a = Vec::new();
        let mut pred_a = Vec::new();
        let mut tmp_b = Vec::new();
        let mut pred_b = Vec::new();
        // Mild scale (not 1:1).
        let (x, y, x_step, y_step) = (3i64 << 10, 2i64 << 10, 1100i64, 900i64);
        block_inter_prediction_body(&plane, 63, 63, x, y, x_step, y_step, 16, 8, filt, 3, 3, &mut tmp_a, &mut pred_a);
        // SAFETY: AVX2 checked above.
        unsafe {
            block_inter_prediction_scaled_avx2(&plane, 63, 63, x, y, x_step, y_step, 16, 8, filt, 3, 3, &mut tmp_b, &mut pred_b);
        }
        assert_eq!(pred_a, pred_b);
        assert_eq!(tmp_a, tmp_b);
        // Near the left edge so horizontal clamps fire (MAC path skipped).
        let (x2, y2) = (64i64, 2i64 << 10);
        block_inter_prediction_body(&plane, 63, 63, x2, y2, x_step, y_step, 16, 8, filt, 3, 3, &mut tmp_a, &mut pred_a);
        unsafe {
            block_inter_prediction_scaled_avx2(&plane, 63, 63, x2, y2, x_step, y_step, 16, 8, filt, 3, 3, &mut tmp_b, &mut pred_b);
        }
        assert_eq!(pred_a, pred_b);
    }
}
