// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AV1 decoder stage 3: tile decoding of intra frames (AV1 spec 5.11, 7.11.2,
//! 7.12, 7.13, 8.2, 8.3). Written to follow the specification closely; names
//! mirror the spec so each step can be checked against it.

#![allow(non_snake_case, clippy::needless_range_loop)]

use super::av1::SequenceHeader;
use super::av1_frame::FrameHeader;
use super::av1_tables::*;
use std::sync::Arc;

#[path = "av1_inter.rs"]
mod inter;
#[cfg(any(target_os = "linux", test))]
#[path = "av1_plan.rs"]
pub mod plan;
use inter::{InterBlock, SavedMotionField, NONE, UNWRITTEN};

pub type DResult<T> = Result<T, String>;

/// Profiling counters (nanoseconds), reported with TIEPHOID_PROF.
pub static PROF_RECON: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static PROF_PRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static PROF_MC: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether the per-block timers run (TIEPHOID_PROF): reading the clock for
/// every block costs time of its own, so only when asked.
fn prof_on() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var_os("TIEPHOID_PROF").is_some())
}

/// Adds the time since `t` (when timing) to `counter`.
#[inline]
fn prof_add(counter: &std::sync::atomic::AtomicU64, t: Option<std::time::Instant>) {
    if let Some(t) = t {
        counter.fetch_add(t.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Symbol decoder (8.2)

/// The symbol decoder (8.2), kept as a 64-bit window: `dif` holds the spec's
/// SymbolValue in its bits from `cnt` up and the next stream bits, inverted,
/// below them (the spec shifts SymbolValue left and appends the new bits
/// inverted; bits past the end of the data read as zero). Bytes are added only
/// when the window runs low, instead of reading bits for every symbol.
pub struct SymbolDecoder<'a> {
    data: &'a [u8],
    pos: usize,
    dif: u64,
    cnt: u32,
    range: u32,
    no_update: bool,
    /// Recording what is read, or playing it back instead of decoding (see Tape).
    tape: Option<Box<Tape>>,
}

/// A frame's decoding split in two (decode_frame): the parsing side reads
/// the symbols and records, per block, its mode state and its transform
/// blocks' coefficients, doing no pixel work; the rebuilding side runs the
/// block code at the same time from the record (partition and loop
/// restoration symbols played back, mode state and coefficients taken as
/// they are) and makes the pixels.
pub struct Tape {
    play: bool,
    buf: Vec<u32>,
    pos: usize,
    blocks: Vec<BlockState>,
    /// Playing: the chunk being read, and chunks / block states received but
    /// not reached yet.
    cur: Option<Arc<Chunk>>,
    later: std::collections::VecDeque<Arc<Chunk>>,
    states: std::collections::VecDeque<(Arc<Chunk>, usize)>,
    /// Recording: one channel per player.
    tx: Vec<std::sync::mpsc::Sender<Arc<Chunk>>>,
    /// (In a Mutex only so the decoder can be shared with the filter workers.)
    rx: Option<std::sync::Mutex<std::sync::mpsc::Receiver<Arc<Chunk>>>>,
}

/// A piece of the record: values and block states, in order.
struct Chunk {
    vals: Vec<u32>,
    blocks: Vec<BlockState>,
}

impl Tape {
    fn recorder(tx: Vec<std::sync::mpsc::Sender<Arc<Chunk>>>) -> Tape {
        Tape { play: false, buf: Vec::with_capacity(1 << 14), pos: 0, blocks: Vec::with_capacity(256), cur: None, later: Default::default(), states: Default::default(), tx, rx: None }
    }
    fn player(rx: std::sync::mpsc::Receiver<Arc<Chunk>>) -> Tape {
        Tape { play: true, buf: Vec::new(), pos: 0, blocks: Vec::new(), cur: None, later: Default::default(), states: Default::default(), tx: Vec::new(), rx: Some(std::sync::Mutex::new(rx)) }
    }
    #[inline(always)]
    fn push(&mut self, v: u32) {
        self.buf.push(v);
        if self.buf.len() >= 1 << 14 {
            self.flush();
        }
    }
    fn push_block(&mut self, b: BlockState) {
        self.blocks.push(b);
        if self.blocks.len() >= 256 {
            self.flush();
        }
    }
    fn flush(&mut self) {
        if self.play || (self.buf.is_empty() && self.blocks.is_empty()) {
            return;
        }
        let vals = std::mem::replace(&mut self.buf, Vec::with_capacity(1 << 14));
        let blocks = std::mem::replace(&mut self.blocks, Vec::with_capacity(256));
        let c = Arc::new(Chunk { vals, blocks });
        for tx in &self.tx {
            let _ = tx.send(c.clone());
        }
    }
    /// Playing: the next chunk from the recording side (false: there is none).
    fn receive(&mut self) -> bool {
        match self.rx.as_ref().and_then(|r| r.lock().ok()?.recv().ok()) {
            Some(c) => {
                for i in 0..c.blocks.len() {
                    self.states.push_back((c.clone(), i));
                }
                self.later.push_back(c);
                true
            }
            None => false,
        }
    }
    /// The next recorded value (0 once the recording side has stopped).
    #[inline(always)]
    fn next(&mut self) -> u32 {
        loop {
            if let Some(c) = &self.cur {
                if self.pos < c.vals.len() {
                    self.pos += 1;
                    return c.vals[self.pos - 1];
                }
            }
            if let Some(c) = self.later.pop_front() {
                self.cur = Some(c);
                self.pos = 0;
            } else if !self.receive() {
                return 0;
            }
        }
    }
    /// The next block's mode state.
    fn next_block(&mut self) -> Option<BlockState> {
        loop {
            if let Some((c, i)) = self.states.pop_front() {
                return Some(c.blocks[i].clone());
            }
            if !self.receive() {
                return None;
            }
        }
    }
}

/// A block's mode state after its mode info, palette and transform size are
/// read (the rebuilding side of a split frame takes it as it is).
#[derive(Clone)]
struct BlockState {
    is_inter: bool,
    ib: InterBlock,
    y_mode: usize,
    uv_mode: usize,
    angle_delta_y: i32,
    angle_delta_uv: i32,
    cfl_alpha_u: i32,
    cfl_alpha_v: i32,
    use_filter_intra: bool,
    filter_intra_mode: usize,
    palette_size_y: usize,
    palette_size_uv: usize,
    palette_colors_y: [u16; 8],
    palette_colors_u: [u16; 8],
    palette_colors_v: [u16; 8],
    color_map_y_stride: usize,
    color_map_uv_stride: usize,
    segment_id: usize,
    skip: bool,
    skip_mode: bool,
    lossless: bool,
    tx_size: usize,
    current_q_index: i32,
    delta_lf: [i32; 4],
    use_intrabc: bool,
    read_deltas: bool,
}

impl Drop for Tape {
    fn drop(&mut self) {
        self.flush();
    }
}

impl<'a> SymbolDecoder<'a> {
    pub fn new(data: &'a [u8], disable_cdf_update: bool) -> Self {
        // SymbolValue starts as the first 15 bits, inverted.
        let mut s = SymbolDecoder { data, pos: 0, dif: 0, cnt: 0, range: 1 << 15, no_update: disable_cdf_update, tape: None };
        for _ in 0..6 {
            s.push_byte();
        }
        // 48 bits in: SymbolValue is the top 15 of them.
        s.cnt = 48 - 15;
        s
    }

    /// The next byte of the stream, inverted, into the bottom of the window.
    #[inline(always)]
    fn push_byte(&mut self) {
        let b = self.data.get(self.pos).copied().unwrap_or(0);
        self.pos += 1;
        self.dif = (self.dif << 8) | (!b) as u64;
    }

    #[inline(always)]
    fn refill(&mut self) {
        // Keep at least 16 bits below SymbolValue (a renormalisation takes at most 15).
        while self.cnt <= 40 {
            self.push_byte();
            self.cnt += 8;
        }
    }

    pub fn read_symbol(&mut self, cdf: &mut [u16]) -> usize {
        if let Some(t) = self.tape.as_deref_mut() {
            if t.play {
                return t.next() as usize;
            }
        }
        let n = cdf.len() - 1;
        let value = (self.dif >> self.cnt) as u32;
        // Tiny alphabets (bools / ternary flags): unrolled compares.
        let (symbol, prev, cur) = if n == 2 {
            let f = (1u32 << 15) - cdf[0] as u32;
            let cur0 = (((self.range >> 8) * (f >> 6)) >> 1) + 4;
            if value >= cur0 {
                (0usize, self.range, cur0)
            } else {
                (1usize, cur0, 0u32)
            }
        } else if n == 3 {
            let f0 = (1u32 << 15) - cdf[0] as u32;
            let cur0 = (((self.range >> 8) * (f0 >> 6)) >> 1) + 8;
            if value >= cur0 {
                (0usize, self.range, cur0)
            } else {
                let f1 = (1u32 << 15) - cdf[1] as u32;
                let cur1 = (((self.range >> 8) * (f1 >> 6)) >> 1) + 4;
                if value >= cur1 {
                    (1usize, cur0, cur1)
                } else {
                    (2usize, cur1, 0u32)
                }
            }
        } else {
            let mut cur = self.range;
            let mut symbol = 0usize;
            let mut prev;
            loop {
                prev = cur;
                let f = (1u32 << 15) - cdf[symbol] as u32;
                cur = (((self.range >> 8) * (f >> 6)) >> 1) + 4 * (n - symbol - 1) as u32;
                if value >= cur {
                    break;
                }
                symbol += 1;
            }
            (symbol, prev, cur)
        };
        self.range = prev - cur;
        self.dif -= (cur as u64) << self.cnt;
        let bits = 15 - (31 - self.range.leading_zeros());
        self.range <<= bits;
        self.cnt -= bits;
        if self.cnt < 16 {
            self.refill();
        }
        if !self.no_update {
            let cnt = cdf[n];
            let rate = 3 + (cnt > 15) as u32 + (cnt > 31) as u32 + (31 - (n as u32).leading_zeros()).min(2);
            let mut tmp = 0u32;
            for i in 0..n - 1 {
                if i == symbol {
                    tmp = 1 << 15;
                }
                let c = cdf[i] as u32;
                cdf[i] = if tmp < c { c - ((c - tmp) >> rate) } else { c + ((tmp - c) >> rate) } as u16;
            }
            cdf[n] += (cnt < 32) as u16;
        }
        if let Some(t) = self.tape.as_deref_mut() {
            t.push(symbol as u32);
        }
        symbol
    }

    /// Playing a recording back (the rebuilding side of a split frame).
    fn playing(&self) -> bool {
        self.tape.as_ref().is_some_and(|t| t.play)
    }

    pub fn read_bool(&mut self) -> u32 {
        let mut cdf = [1u16 << 14, 1 << 15, 0];
        let save = self.no_update;
        self.no_update = true;
        let b = self.read_symbol(&mut cdf) as u32;
        self.no_update = save;
        b
    }

    pub fn read_literal(&mut self, n: u32) -> u32 {
        let mut x = 0;
        for _ in 0..n {
            x = 2 * x + self.read_bool();
        }
        x
    }
}

// ---------------------------------------------------------------------------
// CDF context (the subset needed for intra frames; inter CDFs come next)

#[derive(Clone)]
pub struct Cdfs {
    intra_frame_y_mode: [[[u16; 14]; 5]; 5],
    // ---- inter frames
    y_mode: [[u16; 14]; 4],
    is_inter: [[u16; 3]; 4],
    comp_mode: [[u16; 3]; 5],
    comp_ref_type: [[u16; 3]; 5],
    uni_comp_ref: [[[u16; 3]; 3]; 3],
    comp_ref: [[[u16; 3]; 3]; 3],
    comp_bwd_ref: [[[u16; 3]; 2]; 3],
    single_ref: [[[u16; 3]; 6]; 3],
    compound_mode: [[u16; 9]; 8],
    new_mv: [[u16; 3]; 6],
    zero_mv: [[u16; 3]; 2],
    ref_mv: [[u16; 3]; 6],
    drl_mode: [[u16; 3]; 3],
    txfm_split: [[u16; 3]; 21],
    inter_tx_type_set1: [[u16; 17]; 2],
    inter_tx_type_set2: [u16; 13],
    inter_tx_type_set3: [[u16; 3]; 4],
    interp_filter: [[u16; 4]; 16],
    motion_mode: [[u16; 4]; 22],
    use_obmc: [[u16; 3]; 22],
    skip_mode: [[u16; 3]; 3],
    compound_type: [[u16; 3]; 22],
    comp_group_idx: [[u16; 3]; 6],
    compound_idx: [[u16; 3]; 6],
    inter_intra: [[u16; 3]; 3],
    inter_intra_mode: [[u16; 5]; 3],
    wedge_index: [[u16; 17]; 22],
    wedge_inter_intra: [[u16; 3]; 22],
    // motion vectors: [MvCtx][comp]...
    mv_joint: [[u16; 5]; 2],
    mv_sign: [[[u16; 3]; 2]; 2],
    mv_class: [[[u16; 12]; 2]; 2],
    mv_class0_bit: [[[u16; 3]; 2]; 2],
    mv_class0_fr: [[[[u16; 5]; 2]; 2]; 2],
    mv_class0_hp: [[[u16; 3]; 2]; 2],
    mv_fr: [[[u16; 5]; 2]; 2],
    mv_hp: [[[u16; 3]; 2]; 2],
    mv_bit: [[[[u16; 3]; 10]; 2]; 2],
    // ---- all frames
    uv_mode_cfl_not_allowed: [[u16; 14]; 13],
    uv_mode_cfl_allowed: [[u16; 15]; 13],
    angle_delta: [[u16; 8]; 8],
    partition_w8: [[u16; 5]; 4],
    partition_w16: [[u16; 11]; 4],
    partition_w32: [[u16; 11]; 4],
    partition_w64: [[u16; 11]; 4],
    partition_w128: [[u16; 9]; 4],
    tx_8x8: [[u16; 3]; 3],
    tx_16x16: [[u16; 4]; 3],
    tx_32x32: [[u16; 4]; 3],
    tx_64x64: [[u16; 4]; 3],
    skip: [[u16; 3]; 3],
    filter_intra: [[u16; 3]; 22],
    filter_intra_mode: [u16; 6],
    delta_q: [u16; 5],
    delta_lf: [u16; 5],
    delta_lf_multi: [[u16; 5]; 4],
    intra_tx_type_set1: [[[u16; 8]; 13]; 2],
    intra_tx_type_set2: [[[u16; 6]; 13]; 3],
    cfl_sign: [u16; 9],
    cfl_alpha: [[u16; 17]; 6],
    txb_skip: [[[u16; 3]; 13]; 5],
    eob_pt_16: [[[u16; 6]; 2]; 2],
    eob_pt_32: [[[u16; 7]; 2]; 2],
    eob_pt_64: [[[u16; 8]; 2]; 2],
    eob_pt_128: [[[u16; 9]; 2]; 2],
    eob_pt_256: [[[u16; 10]; 2]; 2],
    eob_pt_512: [[u16; 11]; 2],
    eob_pt_1024: [[u16; 12]; 2],
    eob_extra: [[[[u16; 3]; 9]; 2]; 5],
    dc_sign: [[[u16; 3]; 3]; 2],
    coeff_base_eob: [[[[u16; 4]; 4]; 2]; 5],
    coeff_base: [[[[u16; 5]; 42]; 2]; 5],
    coeff_br: [[[[u16; 5]; 21]; 2]; 5],
    use_wiener: [u16; 3],
    use_sgrproj: [u16; 3],
    restoration_type: [u16; 4],
    palette_y_mode: [[[u16; 3]; 3]; 7],
    palette_uv_mode: [[u16; 3]; 2],
    palette_y_size: [[u16; 8]; 7],
    palette_uv_size: [[u16; 8]; 7],
    palette_size_2_y_color: [[u16; 3]; 5],
    palette_size_3_y_color: [[u16; 4]; 5],
    palette_size_4_y_color: [[u16; 5]; 5],
    palette_size_5_y_color: [[u16; 6]; 5],
    palette_size_6_y_color: [[u16; 7]; 5],
    palette_size_7_y_color: [[u16; 8]; 5],
    palette_size_8_y_color: [[u16; 9]; 5],
    palette_size_2_uv_color: [[u16; 3]; 5],
    palette_size_3_uv_color: [[u16; 4]; 5],
    palette_size_4_uv_color: [[u16; 5]; 5],
    palette_size_5_uv_color: [[u16; 6]; 5],
    palette_size_6_uv_color: [[u16; 7]; 5],
    palette_size_7_uv_color: [[u16; 8]; 5],
    palette_size_8_uv_color: [[u16; 9]; 5],
    segment_id: [[u16; 9]; 3],
    segment_id_predicted: [[u16; 3]; 3],
    intrabc: [u16; 3],
}

impl Cdfs {
    pub fn defaults(base_q_idx: u32) -> Box<Cdfs> {
        let q = if base_q_idx <= 20 {
            0
        } else if base_q_idx <= 60 {
            1
        } else if base_q_idx <= 120 {
            2
        } else {
            3
        };
        Box::new(Cdfs {
            intra_frame_y_mode: Default_Intra_Frame_Y_Mode_Cdf,
            y_mode: Default_Y_Mode_Cdf,
            is_inter: Default_Is_Inter_Cdf,
            comp_mode: Default_Comp_Mode_Cdf,
            comp_ref_type: Default_Comp_Ref_Type_Cdf,
            uni_comp_ref: Default_Uni_Comp_Ref_Cdf,
            comp_ref: Default_Comp_Ref_Cdf,
            comp_bwd_ref: Default_Comp_Bwd_Ref_Cdf,
            single_ref: Default_Single_Ref_Cdf,
            compound_mode: Default_Compound_Mode_Cdf,
            new_mv: Default_New_Mv_Cdf,
            zero_mv: Default_Zero_Mv_Cdf,
            ref_mv: Default_Ref_Mv_Cdf,
            drl_mode: Default_Drl_Mode_Cdf,
            txfm_split: Default_Txfm_Split_Cdf,
            inter_tx_type_set1: Default_Inter_Tx_Type_Set1_Cdf,
            inter_tx_type_set2: Default_Inter_Tx_Type_Set2_Cdf,
            inter_tx_type_set3: Default_Inter_Tx_Type_Set3_Cdf,
            interp_filter: Default_Interp_Filter_Cdf,
            motion_mode: Default_Motion_Mode_Cdf,
            use_obmc: Default_Use_Obmc_Cdf,
            skip_mode: Default_Skip_Mode_Cdf,
            compound_type: Default_Compound_Type_Cdf,
            comp_group_idx: Default_Comp_Group_Idx_Cdf,
            compound_idx: Default_Compound_Idx_Cdf,
            inter_intra: Default_Inter_Intra_Cdf,
            inter_intra_mode: Default_Inter_Intra_Mode_Cdf,
            wedge_index: Default_Wedge_Index_Cdf,
            wedge_inter_intra: Default_Wedge_Inter_Intra_Cdf,
            mv_joint: [Default_Mv_Joint_Cdf; 2],
            mv_sign: [[Default_Mv_Sign_Cdf; 2]; 2],
            mv_class: [Default_Mv_Class_Cdf; 2],
            mv_class0_bit: [[Default_Mv_Class0_Bit_Cdf; 2]; 2],
            mv_class0_fr: [Default_Mv_Class0_Fr_Cdf; 2],
            mv_class0_hp: [[Default_Mv_Class0_Hp_Cdf; 2]; 2],
            mv_fr: [Default_Mv_Fr_Cdf; 2],
            mv_hp: [[Default_Mv_Hp_Cdf; 2]; 2],
            mv_bit: [[Default_Mv_Bit_Cdf; 2]; 2],
            uv_mode_cfl_not_allowed: Default_Uv_Mode_Cfl_Not_Allowed_Cdf,
            uv_mode_cfl_allowed: Default_Uv_Mode_Cfl_Allowed_Cdf,
            angle_delta: Default_Angle_Delta_Cdf,
            partition_w8: Default_Partition_W8_Cdf,
            partition_w16: Default_Partition_W16_Cdf,
            partition_w32: Default_Partition_W32_Cdf,
            partition_w64: Default_Partition_W64_Cdf,
            partition_w128: Default_Partition_W128_Cdf,
            tx_8x8: Default_Tx_8x8_Cdf,
            tx_16x16: Default_Tx_16x16_Cdf,
            tx_32x32: Default_Tx_32x32_Cdf,
            tx_64x64: Default_Tx_64x64_Cdf,
            skip: Default_Skip_Cdf,
            filter_intra: Default_Filter_Intra_Cdf,
            filter_intra_mode: Default_Filter_Intra_Mode_Cdf,
            delta_q: Default_Delta_Q_Cdf,
            delta_lf: Default_Delta_Lf_Cdf,
            delta_lf_multi: [Default_Delta_Lf_Cdf; 4],
            intra_tx_type_set1: Default_Intra_Tx_Type_Set1_Cdf,
            intra_tx_type_set2: Default_Intra_Tx_Type_Set2_Cdf,
            cfl_sign: Default_Cfl_Sign_Cdf,
            cfl_alpha: Default_Cfl_Alpha_Cdf,
            txb_skip: Default_Txb_Skip_Cdf[q],
            eob_pt_16: Default_Eob_Pt_16_Cdf[q],
            eob_pt_32: Default_Eob_Pt_32_Cdf[q],
            eob_pt_64: Default_Eob_Pt_64_Cdf[q],
            eob_pt_128: Default_Eob_Pt_128_Cdf[q],
            eob_pt_256: Default_Eob_Pt_256_Cdf[q],
            eob_pt_512: Default_Eob_Pt_512_Cdf[q],
            eob_pt_1024: Default_Eob_Pt_1024_Cdf[q],
            eob_extra: Default_Eob_Extra_Cdf[q],
            dc_sign: Default_Dc_Sign_Cdf[q],
            coeff_base_eob: Default_Coeff_Base_Eob_Cdf[q],
            coeff_base: Default_Coeff_Base_Cdf[q],
            coeff_br: Default_Coeff_Br_Cdf[q],
            use_wiener: Default_Use_Wiener_Cdf,
            use_sgrproj: Default_Use_Sgrproj_Cdf,
            restoration_type: Default_Restoration_Type_Cdf,
            palette_y_mode: Default_Palette_Y_Mode_Cdf,
            palette_uv_mode: Default_Palette_Uv_Mode_Cdf,
            palette_y_size: Default_Palette_Y_Size_Cdf,
            palette_uv_size: Default_Palette_Uv_Size_Cdf,
            palette_size_2_y_color: Default_Palette_Size_2_Y_Color_Cdf,
            palette_size_3_y_color: Default_Palette_Size_3_Y_Color_Cdf,
            palette_size_4_y_color: Default_Palette_Size_4_Y_Color_Cdf,
            palette_size_5_y_color: Default_Palette_Size_5_Y_Color_Cdf,
            palette_size_6_y_color: Default_Palette_Size_6_Y_Color_Cdf,
            palette_size_7_y_color: Default_Palette_Size_7_Y_Color_Cdf,
            palette_size_8_y_color: Default_Palette_Size_8_Y_Color_Cdf,
            palette_size_2_uv_color: Default_Palette_Size_2_Uv_Color_Cdf,
            palette_size_3_uv_color: Default_Palette_Size_3_Uv_Color_Cdf,
            palette_size_4_uv_color: Default_Palette_Size_4_Uv_Color_Cdf,
            palette_size_5_uv_color: Default_Palette_Size_5_Uv_Color_Cdf,
            palette_size_6_uv_color: Default_Palette_Size_6_Uv_Color_Cdf,
            palette_size_7_uv_color: Default_Palette_Size_7_Uv_Color_Cdf,
            palette_size_8_uv_color: Default_Palette_Size_8_Uv_Color_Cdf,
            segment_id: Default_Segment_Id_Cdf,
            segment_id_predicted: Default_Segment_Id_Predicted_Cdf,
            intrabc: Default_Intrabc_Cdf,
        })
    }

    /// load_cdfs(): a saved frame context, with every symbol counter reset.
    /// (The intra frame y mode CDF is never saved: each tile starts from its default.)
    pub fn loaded(saved: &Cdfs) -> Box<Cdfs> {
        let mut c = Box::new(saved.clone());
        c.zero_counts();
        c.intra_frame_y_mode = Default_Intra_Frame_Y_Mode_Cdf;
        c
    }

    fn zero_counts(&mut self) {
        macro_rules! z {
            ($($f:ident),*) => { $( self.$f.zero_counts(); )* };
        }
        z!(
            intra_frame_y_mode, y_mode, is_inter, comp_mode, comp_ref_type, uni_comp_ref, comp_ref, comp_bwd_ref, single_ref,
            compound_mode, new_mv, zero_mv, ref_mv, drl_mode, txfm_split, inter_tx_type_set1, inter_tx_type_set2,
            inter_tx_type_set3, interp_filter, motion_mode, use_obmc, skip_mode, compound_type, comp_group_idx, compound_idx,
            inter_intra, inter_intra_mode, wedge_index, wedge_inter_intra, mv_joint, mv_sign, mv_class, mv_class0_bit,
            mv_class0_fr, mv_class0_hp, mv_fr, mv_hp, mv_bit, uv_mode_cfl_not_allowed, uv_mode_cfl_allowed, angle_delta,
            partition_w8, partition_w16, partition_w32, partition_w64, partition_w128, tx_8x8, tx_16x16, tx_32x32, tx_64x64,
            skip, filter_intra, filter_intra_mode, delta_q, delta_lf, delta_lf_multi, intra_tx_type_set1, intra_tx_type_set2,
            cfl_sign, cfl_alpha, txb_skip, eob_pt_16, eob_pt_32, eob_pt_64, eob_pt_128, eob_pt_256, eob_pt_512, eob_pt_1024,
            eob_extra, dc_sign, coeff_base_eob, coeff_base, coeff_br, use_wiener, use_sgrproj, restoration_type, palette_y_mode,
            palette_uv_mode, palette_y_size, palette_uv_size, palette_size_2_y_color, palette_size_3_y_color, palette_size_4_y_color,
            palette_size_5_y_color, palette_size_6_y_color, palette_size_7_y_color, palette_size_8_y_color, palette_size_2_uv_color,
            palette_size_3_uv_color, palette_size_4_uv_color, palette_size_5_uv_color, palette_size_6_uv_color, palette_size_7_uv_color,
            palette_size_8_uv_color, segment_id, segment_id_predicted, intrabc
        );
    }
}

/// CDF arrays keep a symbol counter in their last entry; nested arrays reset each.
trait CdfCounts {
    fn zero_counts(&mut self);
}
impl<const N: usize> CdfCounts for [u16; N] {
    fn zero_counts(&mut self) {
        self[N - 1] = 0;
    }
}
impl<const N: usize, const M: usize> CdfCounts for [[u16; N]; M] {
    fn zero_counts(&mut self) {
        self.iter_mut().for_each(|a| a.zero_counts());
    }
}
impl<const N: usize, const M: usize, const K: usize> CdfCounts for [[[u16; N]; M]; K] {
    fn zero_counts(&mut self) {
        self.iter_mut().for_each(|a| a.zero_counts());
    }
}
impl<const N: usize, const M: usize, const K: usize, const J: usize> CdfCounts for [[[[u16; N]; M]; K]; J] {
    fn zero_counts(&mut self) {
        self.iter_mut().for_each(|a| a.zero_counts());
    }
}

// ---------------------------------------------------------------------------
// Frame buffer

#[derive(Clone)]
pub struct Plane {
    pub data: Vec<u16>,
    pub stride: usize,
    pub width: usize,
    pub height: usize,
}

impl Plane {
    fn new(w: usize, h: usize) -> Plane {
        Plane { data: vec![0; w * h], stride: w, width: w, height: h }
    }
    #[inline]
    pub fn at(&self, x: usize, y: usize) -> u16 {
        self.data[y * self.stride + x]
    }
    #[inline]
    fn set(&mut self, x: usize, y: usize, v: u16) {
        self.data[y * self.stride + x] = v;
    }
}

/// A decoded frame (planes are padded to whole superblocks).
#[derive(Clone)]
pub struct Frame {
    pub planes: Vec<Plane>,
    pub width: usize,
    pub height: usize,
    pub bit_depth: u8,
    pub sub_x: bool,
    pub sub_y: bool,
}

// ---------------------------------------------------------------------------
// intra edge filter (7.11.2.9 - 7.11.2.12)

/// Intra edge filter strength selection (7.11.2.9).
fn edge_filter_strength(w: usize, h: usize, filter_type: u32, delta: i32) -> usize {
    let d = delta.abs();
    let blk_wh = w + h;
    let mut strength = 0;
    if filter_type == 0 {
        if blk_wh <= 8 {
            if d >= 56 {
                strength = 1;
            }
        } else if blk_wh <= 16 {
            if d >= 40 {
                strength = 1;
            }
        } else if blk_wh <= 24 {
            if d >= 8 {
                strength = 1;
            }
            if d >= 16 {
                strength = 2;
            }
            if d >= 32 {
                strength = 3;
            }
        } else if blk_wh <= 32 {
            if d >= 1 {
                strength = 1;
            }
            if d >= 4 {
                strength = 2;
            }
            if d >= 32 {
                strength = 3;
            }
        } else if d >= 1 {
            strength = 3;
        }
    } else if blk_wh <= 8 {
        if d >= 40 {
            strength = 1;
        }
        if d >= 64 {
            strength = 2;
        }
    } else if blk_wh <= 16 {
        if d >= 20 {
            strength = 1;
        }
        if d >= 48 {
            strength = 2;
        }
    } else if blk_wh <= 24 {
        if d >= 4 {
            strength = 3;
        }
    } else if d >= 1 {
        strength = 3;
    }
    strength
}

/// Intra edge upsample selection (7.11.2.10).
fn use_edge_upsample(w: usize, h: usize, filter_type: u32, delta: i32) -> bool {
    let d = delta.abs();
    let blk_wh = w + h;
    if d <= 0 || d >= 40 {
        return false;
    }
    if filter_type != 0 {
        blk_wh <= 8
    } else {
        blk_wh <= 16
    }
}

/// Intra edge filter process (7.11.2.12) on edge[off - 1 ..]: `sz` samples
/// starting at index -1.
fn edge_filter(edge_buf: &mut [i32], off: usize, sz: usize, strength: usize) {
    if strength == 0 || sz == 0 {
        return;
    }
    let mut edge = [0i32; 160];
    for i in 0..sz {
        edge[i] = edge_buf[off + i - 1];
    }
    for i in 1..sz {
        let mut s = 0i32;
        for j in 0..INTRA_EDGE_TAPS as usize {
            let k = (i as isize - 2 + j as isize).clamp(0, sz as isize - 1) as usize;
            s += Intra_Edge_Kernel[strength - 1][j] as i32 * edge[k];
        }
        edge_buf[off + i - 1] = (s + 8) >> 4;
    }
}

/// Intra edge upsample process (7.11.2.11): `num_px` samples from index -1
/// become twice as many (from index -2).
fn edge_upsample(buf: &mut [i32], off: usize, num_px: usize, bd: u32) {
    let mut dup = [0i32; 80];
    let at = |i: isize| (off as isize + i) as usize;
    dup[0] = buf[at(-1)];
    for i in -1..num_px as isize {
        dup[(i + 2) as usize] = buf[at(i)];
    }
    dup[num_px + 2] = buf[at(num_px as isize - 1)];
    buf[at(-2)] = dup[0];
    let max = (1i32 << bd) - 1;
    for i in 0..num_px {
        let s = -dup[i] + 9 * dup[i + 1] + 9 * dup[i + 2] - dup[i + 3];
        let s = ((s + 8) >> 4).clamp(0, max);
        buf[at(2 * i as isize - 1)] = s;
        buf[at(2 * i as isize)] = dup[i + 2];
    }
}

// ---------------------------------------------------------------------------
// helpers

#[inline]
fn round2(x: i64, n: u32) -> i64 {
    if n == 0 {
        x
    } else {
        (x + (1i64 << (n - 1))) >> n
    }
}
#[inline]
fn round2signed(x: i64, n: u32) -> i64 {
    if x >= 0 {
        round2(x, n)
    } else {
        -round2(-x, n)
    }
}

const DC_PRED: usize = 0;
const V_PRED: usize = 1;
const H_PRED: usize = 2;
const D67_PRED: usize = 8;
const SMOOTH_PRED: usize = 9;
const SMOOTH_V_PRED: usize = 10;
const SMOOTH_H_PRED: usize = 11;
const UV_CFL_PRED: usize = 13;

const PARTITION_NONE: usize = 0;
const PARTITION_HORZ: usize = 1;
const PARTITION_VERT: usize = 2;
const PARTITION_SPLIT: usize = 3;
const PARTITION_HORZ_A: usize = 4;
const PARTITION_HORZ_B: usize = 5;
const PARTITION_VERT_A: usize = 6;
const PARTITION_VERT_B: usize = 7;
const PARTITION_HORZ_4: usize = 8;
const PARTITION_VERT_4: usize = 9;

const BLOCK_4X4: usize = 0;
const BLOCK_8X8: usize = 3;
const BLOCK_64X64: usize = 12;
const BLOCK_128X128: usize = 15;
const BLOCK_INVALID: usize = 22;

const TX_4X4: usize = 0;
const TX_32X32: usize = 3;
const TX_64X64: usize = 4;
const TX_16X32: usize = 9;
const TX_32X16: usize = 10;
const TX_16X64: usize = 17;
const TX_64X16: usize = 18;
const TX_SIZES: usize = 5;

const DCT_DCT: u8 = 0;
const ADST_DCT: u8 = 1;
const DCT_ADST: u8 = 2;
const ADST_ADST: u8 = 3;
const FLIPADST_DCT: u8 = 4;
const DCT_FLIPADST: u8 = 5;
const FLIPADST_FLIPADST: u8 = 6;
const ADST_FLIPADST: u8 = 7;
const FLIPADST_ADST: u8 = 8;
const IDTX: u8 = 9;
const V_DCT: u8 = 10;
const H_DCT: u8 = 11;
const V_ADST: u8 = 12;
const H_ADST: u8 = 13;
const V_FLIPADST: u8 = 14;
const H_FLIPADST: u8 = 15;

const TX_SET_DCTONLY: usize = 0;
const TX_SET_INTRA_1: usize = 1;
const TX_SET_INTRA_2: usize = 2;

/// A loop restoration unit's parameters (5.11.58): kind (0 None, 1 Wiener, 2 Sgrproj).
#[derive(Clone, Default)]
struct LrUnit {
    kind: u8,
    wiener: [[i16; 3]; 2],
    sgr_set: usize,
    sgr_xqd: [i32; 2],
}

const RESTORE_NONE: u8 = 0;
const RESTORE_WIENER: u8 = 1;
const RESTORE_SGRPROJ: u8 = 2;

/// count_units_in_frame (5.11.57).
fn count_units_in_frame(unit_size: usize, frame_size: usize) -> usize {
    ((frame_size + (unit_size >> 1)) / unit_size).max(1)
}

/// Number of loop restoration units down / across the frame for `plane` (5.11.57 / 7.17.1).
fn lr_dims(fh: &FrameHeader, sub_x: usize, sub_y: usize, plane: usize) -> (usize, usize) {
    let (px, py) = if plane == 0 { (0, 0) } else { (sub_x, sub_y) };
    let unit_size = fh.restoration_size[plane] as usize;
    let rows = count_units_in_frame(unit_size, round2(fh.frame_height as i64, py as u32) as usize);
    let cols = count_units_in_frame(unit_size, round2(fh.upscaled_width as i64, px as u32) as usize);
    (rows, cols)
}

/// neg_deinterleave (5.11.9): a coded segment id relative to its prediction.
fn neg_deinterleave(diff: i32, r: i32, max: i32) -> i32 {
    if r == 0 {
        return diff;
    }
    if r >= max - 1 {
        return max - diff - 1;
    }
    if 2 * r < max {
        if diff <= 2 * r {
            return if diff & 1 == 1 { r + ((diff + 1) >> 1) } else { r - (diff >> 1) };
        }
        return diff;
    }
    if diff <= 2 * (max - r - 1) {
        return if diff & 1 == 1 { r + ((diff + 1) >> 1) } else { r - (diff >> 1) };
    }
    max - (diff + 1)
}

/// CeilLog2(x): smallest i such that 2^i >= x.
fn ceil_log2(x: i32) -> u32 {
    if x < 2 {
        return 0;
    }
    let (mut i, mut p) = (1u32, 2i32);
    while p < x {
        i += 1;
        p <<= 1;
    }
    i
}

/// Palette color context function (5.11.51): the context (via
/// Palette_Color_Context) and the neighbour-weighted colour order to map a
/// read symbol back to a colour index.
fn palette_color_context(map: &[u8], row: usize, col: usize, stride: usize, n: usize) -> (usize, [u8; 8]) {
    let mut scores = [0i32; 8];
    let mut order: [u8; 8] = std::array::from_fn(|i| i as u8);
    if col > 0 {
        scores[map[row * stride + col - 1] as usize] += 2;
    }
    if row > 0 && col > 0 {
        scores[map[(row - 1) * stride + col - 1] as usize] += 1;
    }
    if row > 0 {
        scores[map[(row - 1) * stride + col] as usize] += 2;
    }
    for i in 0..PALETTE_NUM_NEIGHBORS as usize {
        let mut max_score = scores[i];
        let mut max_idx = i;
        for j in i + 1..n {
            if scores[j] > max_score {
                max_score = scores[j];
                max_idx = j;
            }
        }
        if max_idx != i {
            let max_color_order = order[max_idx];
            for k in (i + 1..=max_idx).rev() {
                scores[k] = scores[k - 1];
                order[k] = order[k - 1];
            }
            scores[i] = max_score;
            order[i] = max_color_order;
        }
    }
    let mut hash = 0i32;
    for i in 0..PALETTE_NUM_NEIGHBORS as usize {
        hash += scores[i] * Palette_Color_Hash_Multipliers[i] as i32;
    }
    (Palette_Color_Context[hash as usize] as usize, order)
}

/// inverse_recenter (5.9.26), used by decode_unsigned_subexp_with_ref_bool.
fn inverse_recenter(r: i32, v: i32) -> i32 {
    if v > 2 * r {
        v
    } else if v & 1 != 0 {
        r - ((v + 1) >> 1)
    } else {
        r + (v >> 1)
    }
}

/// ns() (4.10.7), reading from the symbol decoder's literal bits instead of the header's bit reader.
fn ns_literal(sd: &mut SymbolDecoder, n: u32) -> u32 {
    if n <= 1 {
        return 0;
    }
    let w = 32 - n.leading_zeros();
    let m = (1 << w) - n;
    let v = sd.read_literal(w - 1);
    if v < m {
        return v;
    }
    let extra = sd.read_literal(1);
    (v << 1) - m + extra
}

/// decode_subexp_bool (5.11.58), used by Wiener tap and sgrproj Xqd delta coding.
fn decode_subexp_bool(sd: &mut SymbolDecoder, num_syms: i32, k: i32) -> i32 {
    let (mut i, mut mk) = (0i32, 0i32);
    loop {
        let b2 = if i > 0 { k + i - 1 } else { k };
        let a = 1i32 << b2;
        if num_syms <= mk + 3 * a {
            return ns_literal(sd, (num_syms - mk) as u32) as i32 + mk;
        }
        if sd.read_literal(1) == 1 {
            i += 1;
            mk += a;
        } else {
            return sd.read_literal(b2 as u32) as i32 + mk;
        }
    }
}

fn decode_unsigned_subexp_with_ref_bool(sd: &mut SymbolDecoder, mx: i32, k: i32, r: i32) -> i32 {
    let v = decode_subexp_bool(sd, mx, k);
    if (r << 1) <= mx {
        inverse_recenter(r, v)
    } else {
        mx - 1 - inverse_recenter(mx - 1 - r, v)
    }
}

/// decode_signed_subexp_with_ref_bool (5.11.58): a delta-coded value in [low, high).
fn decode_signed_subexp_with_ref_bool(sd: &mut SymbolDecoder, low: i32, high: i32, k: i32, r: i32) -> i32 {
    decode_unsigned_subexp_with_ref_bool(sd, high - low, k, r - low) + low
}

fn block_width(b: usize) -> usize {
    4 * Num_4x4_Blocks_Wide[b] as usize
}
fn block_height(b: usize) -> usize {
    4 * Num_4x4_Blocks_High[b] as usize
}

fn get_tx_class(t: u8) -> usize {
    match t {
        V_DCT | V_ADST | V_FLIPADST => 2, // TX_CLASS_VERT
        H_DCT | H_ADST | H_FLIPADST => 1, // TX_CLASS_HORIZ
        _ => 0,                           // TX_CLASS_2D
    }
}

fn is_directional(mode: usize) -> bool {
    (V_PRED..=D67_PRED).contains(&mode)
}

fn find_tx_size(w: usize, h: usize) -> usize {
    (0..19).find(|t| Tx_Width[*t] as usize == w && Tx_Height[*t] as usize == h).unwrap_or(0)
}

fn scan_for(tx_sz: usize, tx_type: u8) -> &'static [i16] {
    // Scans are emitted as u8 or i16 tables; normalise to i16 once.
    use std::sync::OnceLock;
    static SCANS: OnceLock<Vec<Vec<i16>>> = OnceLock::new();
    let s = SCANS.get_or_init(|| {
        let c = |v: &[u8]| v.iter().map(|x| *x as i16).collect::<Vec<i16>>();
        vec![
            // 0..12 default by tx size (index by tx), 19..: mrow, 38..: mcol
            c(&Default_Scan_4x4), c(&Default_Scan_8x8), c(&Default_Scan_16x16), Default_Scan_32x32.to_vec(), Default_Scan_32x32.to_vec(),
            c(&Default_Scan_4x8), c(&Default_Scan_8x4), c(&Default_Scan_8x16), c(&Default_Scan_16x8), Default_Scan_16x32.to_vec(),
            Default_Scan_32x16.to_vec(), Default_Scan_32x32.to_vec(), Default_Scan_32x32.to_vec(), c(&Default_Scan_4x16), c(&Default_Scan_16x4),
            c(&Default_Scan_8x32), c(&Default_Scan_32x8), Default_Scan_16x32.to_vec(), Default_Scan_32x16.to_vec(),
            // mrow (only small sizes used)
            c(&Mrow_Scan_4x4), c(&Mrow_Scan_8x8), c(&Mrow_Scan_16x16), vec![], vec![], c(&Mrow_Scan_4x8), c(&Mrow_Scan_8x4),
            c(&Mrow_Scan_8x16), c(&Mrow_Scan_16x8), vec![], vec![], vec![], vec![], c(&Mrow_Scan_4x16), c(&Mrow_Scan_16x4),
            vec![], vec![], vec![], vec![],
            // mcol
            c(&Mcol_Scan_4x4), c(&Mcol_Scan_8x8), c(&Mcol_Scan_16x16), vec![], vec![], c(&Mcol_Scan_4x8), c(&Mcol_Scan_8x4),
            c(&Mcol_Scan_8x16), c(&Mcol_Scan_16x8), vec![], vec![], vec![], vec![], c(&Mcol_Scan_4x16), c(&Mcol_Scan_16x4),
            vec![], vec![], vec![], vec![],
        ]
    });
    if tx_sz == TX_16X64 || tx_sz == TX_64X16 || Tx_Size_Sqr_Up[tx_sz] as usize == TX_64X64 {
        return &s[tx_sz];
    }
    if tx_type == IDTX {
        return &s[tx_sz];
    }
    let prefer_row = matches!(tx_type, V_DCT | V_ADST | V_FLIPADST);
    let prefer_col = matches!(tx_type, H_DCT | H_ADST | H_FLIPADST);
    if prefer_row {
        &s[19 + tx_sz]
    } else if prefer_col {
        &s[38 + tx_sz]
    } else {
        &s[tx_sz]
    }
}

// ---------------------------------------------------------------------------
// Inverse transforms (7.13)

struct Tx {
    t: [i64; 64],
    cos: &'static [i64; 256],
    /// Recording: butterflies are noted in `ops` instead of computed.
    rec: Option<Vec<TxOp>>,
}

/// One step of a 1D transform, recorded once per kind and size: a rotation
/// (B: a, b, cos, sin, swap after) or a Hadamard step (H: a, b already flipped).
#[derive(Clone, Copy)]
enum TxOp {
    B(u8, u8, i64, i64, bool),
    H(u8, u8),
}

/// The DCT (kind 0) / ADST (kind 1) butterflies of size 2^n, recorded once.
fn tx_ops(kind: usize, n: u32) -> &'static [TxOp] {
    static T: std::sync::OnceLock<Vec<Vec<TxOp>>> = std::sync::OnceLock::new();
    let all = T.get_or_init(|| {
        let mut v = Vec::new();
        for k in 0..2 {
            for n in 0..7u32 {
                let mut tx = Tx { t: [0; 64], cos: cos_table(), rec: Some(Vec::new()) };
                if k == 0 && (2..=6).contains(&n) {
                    tx.idct_steps(n, 16);
                } else if k == 1 && (3..=4).contains(&n) {
                    if n == 3 { tx.adst8_steps(16) } else { tx.adst16_steps(16) }
                }
                v.push(tx.rec.take().unwrap_or_default());
            }
        }
        v
    });
    &all[kind * 7 + n as usize]
}

/// brev(n, i) for n = 0..6, i < 2^n.
static BREV: std::sync::LazyLock<[[u8; 64]; 7]> = std::sync::LazyLock::new(|| {
    let mut t = [[0u8; 64]; 7];
    for (n, row) in t.iter_mut().enumerate() {
        for (i, v) in row.iter_mut().enumerate().take(1 << n) {
            *v = brev(n as u32, i) as u8;
        }
    }
    t
});

fn brev(num_bits: u32, x: usize) -> usize {
    let mut t = 0;
    for i in 0..num_bits {
        let bit = (x >> i) & 1;
        t += bit << (num_bits - 1 - i);
    }
    t
}

fn cos_table() -> &'static [i64; 256] {
    static T: std::sync::OnceLock<[i64; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0i64; 256];
        for (a, v) in t.iter_mut().enumerate() {
            *v = cos128_slow(a as i32);
        }
        t
    })
}

fn cos128_slow(angle: i32) -> i64 {
    let a = (angle & 255) as usize;
    (match a {
        0..=64 => Cos128_Lookup[a] as i32,
        65..=128 => -(Cos128_Lookup[128 - a] as i32),
        129..=192 => -(Cos128_Lookup[a - 128] as i32),
        _ => Cos128_Lookup[256 - a] as i32,
    }) as i64
}

impl Tx {
    #[inline]
    fn b(&mut self, a: usize, b: usize, angle: i32, flip: bool) {
        let c = self.cos[(angle & 255) as usize];
        let s = self.cos[((angle - 64) & 255) as usize];
        if let Some(ops) = &mut self.rec {
            ops.push(TxOp::B(a as u8, b as u8, c, s, flip));
            return;
        }
        let x = self.t[a] * c - self.t[b] * s;
        let y = self.t[a] * s + self.t[b] * c;
        self.t[a] = round2(x, 12);
        self.t[b] = round2(y, 12);
        if flip {
            self.t.swap(a, b);
        }
    }
    #[inline]
    fn h(&mut self, a: usize, b: usize, flip: bool, r: u32) {
        let (a, b) = if flip { (b, a) } else { (a, b) };
        if let Some(ops) = &mut self.rec {
            ops.push(TxOp::H(a as u8, b as u8));
            return;
        }
        let (x, y) = (self.t[a], self.t[b]);
        let lo = -(1i64 << (r - 1));
        let hi = (1i64 << (r - 1)) - 1;
        self.t[a] = (x + y).clamp(lo, hi);
        self.t[b] = (x - y).clamp(lo, hi);
    }

    /// Runs recorded butterflies (the same arithmetic as b / h).
    #[inline]
    fn replay(&mut self, ops: &[TxOp], r: u32) {
        let lo = -(1i64 << (r - 1));
        let hi = (1i64 << (r - 1)) - 1;
        let t = &mut self.t;
        for op in ops {
            match *op {
                TxOp::B(a, b, c, s, flip) => {
                    let (a, b) = (a as usize, b as usize);
                    let x = t[a] * c - t[b] * s;
                    let y = t[a] * s + t[b] * c;
                    let (x, y) = (round2(x, 12), round2(y, 12));
                    if flip {
                        t[a] = y;
                        t[b] = x;
                    } else {
                        t[a] = x;
                        t[b] = y;
                    }
                }
                TxOp::H(a, b) => {
                    let (a, b) = (a as usize, b as usize);
                    let (x, y) = (t[a], t[b]);
                    t[a] = (x + y).clamp(lo, hi);
                    t[b] = (x - y).clamp(lo, hi);
                }
            }
        }
    }

    fn idct(&mut self, n: u32, r: u32) {
        let n0 = 1usize << n;
        let mut copy = [0i64; 64];
        copy[..n0].copy_from_slice(&self.t[..n0]);
        for i in 0..n0 {
            self.t[i] = copy[BREV[n as usize][i] as usize];
        }
        self.replay(tx_ops(0, n), r);
    }

    /// The idct's butterflies (recorded by tx_ops; the input permutation is idct's).
    fn idct_steps(&mut self, n: u32, r: u32) {
        if n == 6 {
            for i in 0..16 {
                self.b(32 + i, 63 - i, 63 - 4 * brev(4, i) as i32, false);
            }
        }
        if n >= 5 {
            for i in 0..8 {
                self.b(16 + i, 31 - i, 6 + ((brev(3, 7 - i) as i32) << 3), false);
            }
        }
        if n == 6 {
            for i in 0..16 {
                self.h(32 + i * 2, 33 + i * 2, i & 1 == 1, r);
            }
        }
        if n >= 4 {
            for i in 0..4 {
                self.b(8 + i, 15 - i, 12 + ((brev(2, 3 - i) as i32) << 4), false);
            }
        }
        if n >= 5 {
            for i in 0..8 {
                self.h(16 + 2 * i, 17 + 2 * i, i & 1 == 1, r);
            }
        }
        if n == 6 {
            for i in 0..4 {
                for j in 0..2 {
                    self.b(62 - i * 4 - j, 33 + i * 4 + j, 60 - 16 * brev(2, i) as i32 + 64 * j as i32, true);
                }
            }
        }
        if n >= 3 {
            for i in 0..2 {
                self.b(4 + i, 7 - i, 56 - 32 * i as i32, false);
            }
        }
        if n >= 4 {
            for i in 0..4 {
                self.h(8 + 2 * i, 9 + 2 * i, i & 1 == 1, r);
            }
        }
        if n >= 5 {
            for i in 0..2 {
                for j in 0..2 {
                    self.b(30 - 4 * i - j, 17 + 4 * i + j, 24 + ((j as i32) << 6) + ((1 - i as i32) << 5), true);
                }
            }
        }
        if n == 6 {
            for i in 0..8 {
                for j in 0..2 {
                    self.h(32 + i * 4 + j, 35 + i * 4 - j, i & 1 == 1, r);
                }
            }
        }
        for i in 0..2 {
            self.b(2 * i, 2 * i + 1, 32 + 16 * i as i32, i == 0);
        }
        if n >= 3 {
            for i in 0..2 {
                self.h(4 + 2 * i, 5 + 2 * i, i == 1, r);
            }
        }
        if n >= 4 {
            for i in 0..2 {
                self.b(14 - i, 9 + i, 48 + 64 * i as i32, true);
            }
        }
        if n >= 5 {
            for i in 0..4 {
                for j in 0..2 {
                    self.h(16 + 4 * i + j, 19 + 4 * i - j, i & 1 == 1, r);
                }
            }
        }
        if n == 6 {
            for i in 0..2 {
                for j in 0..4 {
                    self.b(61 - i * 8 - j, 34 + i * 8 + j, 56 - i as i32 * 32 + (j as i32 >> 1) * 64, true);
                }
            }
        }
        for i in 0..2 {
            self.h(i, 3 - i, false, r);
        }
        if n >= 3 {
            self.b(6, 5, 32, true);
        }
        if n >= 4 {
            for i in 0..2 {
                for j in 0..2 {
                    self.h(8 + 4 * i + j, 11 + 4 * i - j, i == 1, r);
                }
            }
        }
        if n >= 5 {
            for i in 0..4 {
                self.b(29 - i, 18 + i, 48 + (i as i32 >> 1) * 64, true);
            }
        }
        if n == 6 {
            for i in 0..4 {
                for j in 0..4 {
                    self.h(32 + 8 * i + j, 39 + 8 * i - j, i & 1 == 1, r);
                }
            }
        }
        if n >= 3 {
            for i in 0..4 {
                self.h(i, 7 - i, false, r);
            }
        }
        if n >= 4 {
            for i in 0..2 {
                self.b(13 - i, 10 + i, 32, true);
            }
        }
        if n >= 5 {
            for i in 0..2 {
                for j in 0..4 {
                    self.h(16 + i * 8 + j, 23 + i * 8 - j, i == 1, r);
                }
            }
        }
        if n == 6 {
            for i in 0..8 {
                self.b(59 - i, 36 + i, if i < 4 { 48 } else { 112 }, true);
            }
        }
        if n >= 4 {
            for i in 0..8 {
                self.h(i, 15 - i, false, r);
            }
        }
        if n >= 5 {
            for i in 0..4 {
                self.b(27 - i, 20 + i, 32, true);
            }
        }
        if n == 6 {
            for i in 0..8 {
                self.h(32 + i, 47 - i, false, r);
                self.h(48 + i, 63 - i, true, r);
            }
        }
        if n >= 5 {
            for i in 0..16 {
                self.h(i, 31 - i, false, r);
            }
        }
        if n == 6 {
            for i in 0..8 {
                self.b(55 - i, 40 + i, 32, true);
            }
        }
        if n == 6 {
            for i in 0..32 {
                self.h(i, 63 - i, false, r);
            }
        }
    }

    fn adst_in_perm(&mut self, n: u32) {
        let n0 = 1usize << n;
        let mut copy = [0i64; 16];
        copy[..n0].copy_from_slice(&self.t[..n0]);
        for i in 0..n0 {
            let idx = if i & 1 == 1 { i - 1 } else { n0 - i - 1 };
            self.t[i] = copy[idx];
        }
    }
    fn adst_out_perm(&mut self, n: u32) {
        let n0 = 1usize << n;
        let mut copy = [0i64; 16];
        copy[..n0].copy_from_slice(&self.t[..n0]);
        for i in 0..n0 {
            let a = (i >> 3) & 1;
            let b = ((i >> 2) & 1) ^ ((i >> 3) & 1);
            let c = ((i >> 1) & 1) ^ ((i >> 2) & 1);
            let d = (i & 1) ^ ((i >> 1) & 1);
            let idx = ((d << 3) | (c << 2) | (b << 1) | a) >> (4 - n);
            self.t[i] = if i & 1 == 1 { -copy[idx] } else { copy[idx] };
        }
    }

    fn adst4(&mut self) {
        let t = &mut self.t;
        const S1: i64 = 1321;
        const S2: i64 = 2482;
        const S3: i64 = 3344;
        const S4: i64 = 3803;
        let mut s = [0i64; 7];
        s[0] = S1 * t[0];
        s[1] = S2 * t[0];
        s[2] = S3 * t[1];
        s[3] = S4 * t[2];
        s[4] = S1 * t[2];
        s[5] = S2 * t[3];
        s[6] = S4 * t[3];
        let a7 = t[0] - t[2];
        let b7 = a7 + t[3];
        s[0] += s[3];
        s[1] -= s[4];
        s[3] = s[2];
        s[2] = S3 * b7;
        s[0] += s[5];
        s[1] -= s[6];
        let x0 = s[0] + s[3];
        let x1 = s[1] + s[3];
        let x2 = s[2];
        let x3 = s[0] + s[1] - s[3];
        t[0] = round2(x0, 12);
        t[1] = round2(x1, 12);
        t[2] = round2(x2, 12);
        t[3] = round2(x3, 12);
    }

    fn adst8(&mut self, r: u32) {
        self.adst_in_perm(3);
        self.replay(tx_ops(1, 3), r);
        self.adst_out_perm(3);
    }

    fn adst8_steps(&mut self, r: u32) {
        for i in 0..4 {
            self.b(2 * i, 2 * i + 1, 60 - 16 * i as i32, true);
        }
        for i in 0..4 {
            self.h(i, 4 + i, false, r);
        }
        for i in 0..2 {
            self.b(4 + 3 * i, 5 + i, 48 - 32 * i as i32, true);
        }
        for i in 0..2 {
            for j in 0..2 {
                self.h(4 * j + i, 2 + 4 * j + i, false, r);
            }
        }
        for i in 0..2 {
            self.b(2 + 4 * i, 3 + 4 * i, 32, true);
        }
    }

    fn adst16(&mut self, r: u32) {
        self.adst_in_perm(4);
        self.replay(tx_ops(1, 4), r);
        self.adst_out_perm(4);
    }

    fn adst16_steps(&mut self, r: u32) {
        for i in 0..8 {
            self.b(2 * i, 2 * i + 1, 62 - 8 * i as i32, true);
        }
        for i in 0..8 {
            self.h(i, 8 + i, false, r);
        }
        for i in 0..2 {
            self.b(8 + 2 * i, 9 + 2 * i, 56 - 32 * i as i32, true);
            self.b(13 + 2 * i, 12 + 2 * i, 8 + 32 * i as i32, true);
        }
        for i in 0..4 {
            for j in 0..2 {
                self.h(8 * j + i, 4 + 8 * j + i, false, r);
            }
        }
        for i in 0..2 {
            for j in 0..2 {
                self.b(4 + 8 * j + 3 * i, 5 + 8 * j + i, 48 - 32 * i as i32, true);
            }
        }
        for i in 0..2 {
            for j in 0..4 {
                self.h(4 * j + i, 2 + 4 * j + i, false, r);
            }
        }
        for i in 0..4 {
            self.b(2 + 4 * i, 3 + 4 * i, 32, true);
        }
    }

    fn adst(&mut self, n: u32, r: u32) {
        match n {
            2 => self.adst4(),
            3 => self.adst8(r),
            _ => self.adst16(r),
        }
    }

    fn identity(&mut self, n: u32) {
        let n0 = 1usize << n;
        for i in 0..n0 {
            self.t[i] = match n {
                2 => round2(self.t[i] * 5793, 12),
                3 => self.t[i] * 2,
                4 => round2(self.t[i] * 11586, 12),
                _ => self.t[i] * 4,
            };
        }
    }

    fn wht(&mut self, shift: u32) {
        let t = &mut self.t;
        let mut a = t[0] >> shift;
        let mut c = t[1] >> shift;
        let mut d = t[2] >> shift;
        let mut b = t[3] >> shift;
        a += c;
        d -= b;
        let e = (a - d) >> 1;
        b = e - b;
        c = e - c;
        a -= b;
        d += c;
        t[0] = a;
        t[1] = b;
        t[2] = c;
        t[3] = d;
    }
}

/// The column DCTs of a w-wide block (rows of `residual`, stride 64) all at
/// once: the recorded butterflies applied to whole rows. Exactly the scalar
/// idct's arithmetic: inputs are clamped to `r` <= 16 bits (8 / 10-bit video)
/// and the cosines are 12 bits, so every product and sum fits in 32 bits.
fn idct_columns(residual: &mut [i32], w: usize, n: u32, r: u32, shift: u32) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU has AVX2.
        unsafe { idct_columns_avx2(residual, w, n, r, shift) };
        return;
    }
    idct_columns_body(residual, w, n, r, shift);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn idct_columns_avx2(residual: &mut [i32], w: usize, n: u32, r: u32, shift: u32) {
    // Lane work is in `butterflies_avx2` (via `butterflies`).
    idct_columns_body(residual, w, n, r, shift);
}

#[inline(always)]
fn idct_columns_body(residual: &mut [i32], w: usize, n: u32, r: u32, shift: u32) {
    let h = 1usize << n;
    let brev = &BREV[n as usize];
    let lo = -(1i32 << (r - 1));
    let hi = (1i32 << (r - 1)) - 1;
    thread_local! {
        static BUF: std::cell::RefCell<Box<[[i32; 64]; 64]>> = std::cell::RefCell::new(Box::new([[0; 64]; 64]));
    }
    BUF.with(|b| idct_columns_in(&mut b.borrow_mut(), residual, w, h, n, brev, lo, hi, shift));
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn idct_columns_in(buf: &mut [[i32; 64]; 64], residual: &mut [i32], w: usize, h: usize, n: u32, brev: &[u8; 64], lo: i32, hi: i32, shift: u32) {
    // Logical element i of every column is row brev[i] of the input (the
    // idct's input permutation), copied into a scratch block (every value used is written first).
    for (i, row) in buf.iter_mut().enumerate().take(h) {
        row[..w].copy_from_slice(&residual[brev[i] as usize * 64..brev[i] as usize * 64 + w]);
    }
    butterflies(buf, w, n, lo, hi);
    let rnd = if shift == 0 { 0 } else { 1 << (shift - 1) };
    for (i, row) in buf.iter().enumerate().take(h) {
        for (d, v) in residual[i * 64..i * 64 + w].iter_mut().zip(&row[..w]) {
            *d = (*v + rnd) >> shift;
        }
    }
}

/// The size 2^n DCT's butterflies on the first `w` entries of every row of
/// `buf` (row = logical element, after the input permutation), 32-bit.
#[inline(always)]
fn butterflies(buf: &mut [[i32; 64]; 64], w: usize, n: u32, lo: i32, hi: i32) {
    #[cfg(target_arch = "x86_64")]
    if w >= 8 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 is present (checked above).
        return unsafe { butterflies_avx2(buf, w, n, lo, hi) };
    }
    butterflies_body(buf, w, n, lo, hi)
}

#[inline(always)]
fn butterflies_body(buf: &mut [[i32; 64]; 64], w: usize, n: u32, lo: i32, hi: i32) {
    for op in tx_ops(0, n) {
        match *op {
            TxOp::B(a, b, c, s, flip) => {
                let (c, s) = (c as i32, s as i32);
                let (ra, rb) = two_rows(buf, a as usize, b as usize);
                for (x, y) in ra[..w].iter_mut().zip(rb[..w].iter_mut()) {
                    let (p, q) = (*x, *y);
                    let u = (p * c - q * s + 2048) >> 12;
                    let v = (p * s + q * c + 2048) >> 12;
                    if flip {
                        *x = v;
                        *y = u;
                    } else {
                        *x = u;
                        *y = v;
                    }
                }
            }
            TxOp::H(a, b) => {
                let (ra, rb) = two_rows(buf, a as usize, b as usize);
                for (x, y) in ra[..w].iter_mut().zip(rb[..w].iter_mut()) {
                    let (p, q) = (*x, *y);
                    *x = (p + q).clamp(lo, hi);
                    *y = (p - q).clamp(lo, hi);
                }
            }
        }
    }
}

/// Same B / H butterflies as `butterflies_body`, 8 lanes at a time.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn butterflies_avx2(buf: &mut [[i32; 64]; 64], w: usize, n: u32, lo: i32, hi: i32) {
    use std::arch::x86_64::*;
    let round = _mm256_set1_epi32(2048);
    let vlo = _mm256_set1_epi32(lo);
    let vhi = _mm256_set1_epi32(hi);
    for op in tx_ops(0, n) {
        match *op {
            TxOp::B(a, b, c, s, flip) => {
                let (c, s) = (c as i32, s as i32);
                let vc = _mm256_set1_epi32(c);
                let vs = _mm256_set1_epi32(s);
                let (ra, rb) = two_rows(buf, a as usize, b as usize);
                let mut i = 0;
                while i + 8 <= w {
                    let p = _mm256_loadu_si256(ra.as_ptr().add(i) as *const __m256i);
                    let q = _mm256_loadu_si256(rb.as_ptr().add(i) as *const __m256i);
                    let pc = _mm256_mullo_epi32(p, vc);
                    let qs = _mm256_mullo_epi32(q, vs);
                    let ps = _mm256_mullo_epi32(p, vs);
                    let qc = _mm256_mullo_epi32(q, vc);
                    let u = _mm256_srai_epi32(_mm256_add_epi32(_mm256_sub_epi32(pc, qs), round), 12);
                    let v = _mm256_srai_epi32(_mm256_add_epi32(_mm256_add_epi32(ps, qc), round), 12);
                    if flip {
                        _mm256_storeu_si256(ra.as_mut_ptr().add(i) as *mut __m256i, v);
                        _mm256_storeu_si256(rb.as_mut_ptr().add(i) as *mut __m256i, u);
                    } else {
                        _mm256_storeu_si256(ra.as_mut_ptr().add(i) as *mut __m256i, u);
                        _mm256_storeu_si256(rb.as_mut_ptr().add(i) as *mut __m256i, v);
                    }
                    i += 8;
                }
                while i < w {
                    let (p, q) = (ra[i], rb[i]);
                    let u = (p * c - q * s + 2048) >> 12;
                    let v = (p * s + q * c + 2048) >> 12;
                    if flip {
                        ra[i] = v;
                        rb[i] = u;
                    } else {
                        ra[i] = u;
                        rb[i] = v;
                    }
                    i += 1;
                }
            }
            TxOp::H(a, b) => {
                let (ra, rb) = two_rows(buf, a as usize, b as usize);
                let mut i = 0;
                while i + 8 <= w {
                    let p = _mm256_loadu_si256(ra.as_ptr().add(i) as *const __m256i);
                    let q = _mm256_loadu_si256(rb.as_ptr().add(i) as *const __m256i);
                    let sum = _mm256_add_epi32(p, q);
                    let dif = _mm256_sub_epi32(p, q);
                    _mm256_storeu_si256(
                        ra.as_mut_ptr().add(i) as *mut __m256i,
                        _mm256_min_epi32(_mm256_max_epi32(sum, vlo), vhi),
                    );
                    _mm256_storeu_si256(
                        rb.as_mut_ptr().add(i) as *mut __m256i,
                        _mm256_min_epi32(_mm256_max_epi32(dif, vlo), vhi),
                    );
                    i += 8;
                }
                while i < w {
                    let (p, q) = (ra[i], rb[i]);
                    ra[i] = (p + q).clamp(lo, hi);
                    rb[i] = (p - q).clamp(lo, hi);
                    i += 1;
                }
            }
        }
    }
}

/// The row DCTs (8 and 10-bit) of rows 0..rows of `dequant` (stride 64) all at
/// once, transposed so each butterfly works on whole rows; the scalar path's
/// arithmetic (rectangular scaling, clamp to `r` bits, Round2 by `shift`, clamp
/// to the column range). Rows from `rows` on are zero (their result is zero).
#[allow(clippy::too_many_arguments)]
fn idct_rows(dequant: &[i32], residual: &mut [i32], rows: usize, w: usize, n: u32, rect: bool, r: u32, shift: u32, clo: i32, chi: i32) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the CPU has AVX2.
        unsafe { idct_rows_avx2(dequant, residual, rows, w, n, rect, r, shift, clo, chi) };
        return;
    }
    idct_rows_body(dequant, residual, rows, w, n, rect, r, shift, clo, chi);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
unsafe fn idct_rows_avx2(dequant: &[i32], residual: &mut [i32], rows: usize, w: usize, n: u32, rect: bool, r: u32, shift: u32, clo: i32, chi: i32) {
    // Lane work is in `butterflies_avx2` (via `butterflies`).
    idct_rows_body(dequant, residual, rows, w, n, rect, r, shift, clo, chi);
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn idct_rows_body(dequant: &[i32], residual: &mut [i32], rows: usize, w: usize, n: u32, rect: bool, r: u32, shift: u32, clo: i32, chi: i32) {
    thread_local! {
        static BUF: std::cell::RefCell<Box<[[i32; 64]; 64]>> = std::cell::RefCell::new(Box::new([[0; 64]; 64]));
    }
    let brev = &BREV[n as usize];
    let lo = -(1i32 << (r - 1));
    let hi = (1i32 << (r - 1)) - 1;
    BUF.with(|b| {
        let buf = &mut **b.borrow_mut();
        // buf[k][i] = element brev(k) of row i (coefficients past 32 are 0).
        for (k, line) in buf.iter_mut().enumerate().take(w) {
            let src = brev[k] as usize;
            for (i, v) in line.iter_mut().enumerate().take(rows) {
                let x = if src < 32 { dequant[i * 64 + src] } else { 0 };
                *v = if rect { (x * 2896 + 2048) >> 12 } else { x };
            }
        }
        butterflies(buf, rows, n, lo, hi);
        let rnd = if shift == 0 { 0 } else { 1 << (shift - 1) };
        for (k, line) in buf.iter().enumerate().take(w) {
            for (i, v) in line.iter().enumerate().take(rows) {
                residual[i * 64 + k] = ((*v + rnd) >> shift).clamp(clo, chi);
            }
        }
    });
}

/// Rows a and b (a != b) of `buf`, both writable.
#[inline(always)]
fn two_rows(buf: &mut [[i32; 64]; 64], a: usize, b: usize) -> (&mut [i32; 64], &mut [i32; 64]) {
    if a < b {
        let (x, y) = buf.split_at_mut(b);
        (&mut x[a], &mut y[0])
    } else {
        let (x, y) = buf.split_at_mut(a);
        (&mut y[0], &mut x[b])
    }
}

/// 2D inverse transform (7.13.3): Dequant (64x64, row-major) -> Residual.
fn inverse_transform_2d(dequant: &[i32], residual: &mut [i32], tx_sz: usize, tx_type: u8, lossless: bool, bit_depth: u32) {
    let log2w = Tx_Width_Log2[tx_sz] as u32;
    let log2h = Tx_Height_Log2[tx_sz] as u32;
    let (w, h) = (1usize << log2w, 1usize << log2h);
    let row_shift = if lossless { 0 } else { Transform_Row_Shift[tx_sz] as u32 };
    let col_shift = if lossless { 0 } else { 4 };
    let row_r = bit_depth + 8;
    let col_r = (bit_depth + 6).max(16);
    let mut tx = Tx { t: [0; 64], cos: cos_table(), rec: None };
    let row_dct = matches!(tx_type, DCT_DCT | ADST_DCT | FLIPADST_DCT | H_DCT);
    let row_adst = matches!(tx_type, DCT_ADST | ADST_ADST | DCT_FLIPADST | FLIPADST_FLIPADST | ADST_FLIPADST | FLIPADST_ADST | H_ADST | H_FLIPADST);
    let col_dct = matches!(tx_type, DCT_DCT | DCT_ADST | DCT_FLIPADST | V_DCT);
    let col_adst = matches!(tx_type, ADST_DCT | ADST_ADST | FLIPADST_DCT | FLIPADST_FLIPADST | ADST_FLIPADST | FLIPADST_ADST | V_ADST | V_FLIPADST);
    let clamp_lo = -(1i64 << (col_r - 1));
    let clamp_hi = (1i64 << (col_r - 1)) - 1;

    // DCT rows (8 and 10-bit): all rows that hold anything at once.
    let fast_rows = row_dct && !lossless && bit_depth <= 10 && w >= 4;
    if fast_rows {
        let tw = w.min(32);
        let rows = (0..h.min(32)).rev().find(|&i| dequant[i * 64..i * 64 + tw].iter().any(|v| *v != 0)).map_or(0, |i| i + 1);
        if rows > 0 {
            let rect = (log2w as i32 - log2h as i32).abs() == 1;
            idct_rows(dequant, residual, rows, w, log2w, rect, row_r, row_shift, clamp_lo as i32, clamp_hi as i32);
        }
        for i in rows..h {
            residual[i * 64..i * 64 + w].iter_mut().for_each(|v| *v = 0);
        }
    }
    for i in 0..if fast_rows { 0 } else { h } {
        if i >= 32 {
            for j in 0..w {
                residual[i * 64 + j] = 0;
            }
            continue;
        }
        let mut any = false;
        for j in 0..w {
            let v = if j < 32 { dequant[i * 64 + j] as i64 } else { 0 };
            any |= v != 0;
            tx.t[j] = v;
        }
        if !any && !lossless {
            for j in 0..w {
                residual[i * 64 + j] = 0;
            }
            continue;
        }
        if (log2w as i32 - log2h as i32).abs() == 1 {
            for j in 0..w {
                tx.t[j] = round2(tx.t[j] * 2896, 12);
            }
        }
        if lossless {
            tx.wht(2);
        } else if row_dct {
            tx.idct(log2w, row_r);
        } else if row_adst {
            tx.adst(log2w, row_r);
        } else {
            tx.identity(log2w);
        }
        for j in 0..w {
            residual[i * 64 + j] = round2(tx.t[j], row_shift).clamp(clamp_lo, clamp_hi) as i32;
        }
    }
    // DCT columns (8 and 10-bit): every column at once, a butterfly step on
    // whole rows (the rows are side by side in memory), in 32 bits.
    if col_dct && !lossless && bit_depth <= 10 && w >= 4 {
        idct_columns(residual, w, log2h, col_r, col_shift);
        return;
    }
    // A column the same as the one before (common: every column of a block
    // with only low frequencies in one row) gives the same result: copied.
    let mut prev_in = [0i64; 64];
    let mut prev_out = [0i32; 64];
    for j in 0..w {
        for i in 0..h {
            tx.t[i] = residual[i * 64 + j] as i64;
        }
        if j > 0 && tx.t[..h] == prev_in[..h] {
            for i in 0..h {
                residual[i * 64 + j] = prev_out[i];
            }
            continue;
        }
        prev_in[..h].copy_from_slice(&tx.t[..h]);
        if lossless {
            tx.wht(0);
        } else if col_dct {
            tx.idct(log2h, col_r);
        } else if col_adst {
            tx.adst(log2h, col_r);
        } else {
            tx.identity(log2h);
        }
        for i in 0..h {
            let v = round2(tx.t[i], col_shift) as i32;
            residual[i * 64 + j] = v;
            prev_out[i] = v;
        }
    }
}

// ---------------------------------------------------------------------------
// Frame / tile decoder state

pub struct FrameDecoder<'a> {
    seq: &'a SequenceHeader,
    fh: &'a FrameHeader,
    /// Tile CDFs (copied from frame_cdf at the start of each tile).
    pub cdf: Box<Cdfs>,
    /// Frame CDFs: defaults, or loaded from the primary reference frame.
    pub frame_cdf: Box<Cdfs>,
    /// Final CDFs of tile context_update_tile_id (the frame end update).
    pub saved_cdf: Option<Box<Cdfs>>,
    pub frame: Frame,
    frame_is_intra: bool,
    /// Reference frames by type (LAST_FRAME..ALTREF_FRAME = 1..7) and their
    /// (upscaled width, height).
    pub refs: [Option<Arc<Frame>>; 8],
    pub ref_dims: [(usize, usize); 8],
    // per-mi inter info
    ref_frames: Vec<[i8; 2]>,
    is_inters: Vec<u8>,
    mvs: Vec<[[i32; 2]; 2]>,
    interp_filters: Vec<[u8; 2]>,
    /// CompGroupIdxs / CompoundIdxs, for comp_group_idx / compound_idx context.
    comp_group_idxs: Vec<u8>,
    compound_idxs: Vec<u8>,
    // current block (inter)
    is_inter: bool,
    ib: InterBlock,
    mc_tmp: Vec<i32>,
    mc_pred: [Vec<i32>; 2],
    /// A neighbour's prediction for overlapped motion compensation.
    obmc_pred: Vec<i32>,
    /// The wedge / difference-weighted / inter-intra blend mask (7.11.3.11-13)
    /// for the current block: built for plane 0 and reused (subsampled) for
    /// chroma, except COMPOUND_INTRA which rebuilds it for every plane.
    mask: Vec<u8>,
    /// Loop restoration units (7.17), one Vec per plane, row-major (lr_unit_cols[plane] wide).
    lr_units: [Vec<LrUnit>; 3],
    lr_unit_cols: [usize; 3],
    /// RefLrWiener / RefSgrXqd (5.11.57): running reference for delta coding, reset each tile.
    ref_lr_wiener: [[[i16; 3]; 2]; 3],
    ref_sgr_xqd: [[i32; 2]; 3],
    /// MotionFieldMvs (7.9), one grid per reference frame type (index
    /// LAST_FRAME..ALTREF_FRAME), each mi_cols/2 x mi_rows/2.
    motion_field_mvs: [Vec<[i32; 2]>; 8],
    bit_depth: u32,
    sub_x: usize,
    sub_y: usize,
    num_planes: usize,
    mi_rows: usize,
    mi_cols: usize,
    // tile bounds
    mi_row_start: usize,
    mi_row_end: usize,
    mi_col_start: usize,
    mi_col_end: usize,
    // per-mi info
    y_modes: Vec<u8>,
    /// UVModes per mi (written for intra blocks with chroma; the intra edge filter reads them).
    uv_modes: Vec<u8>,
    mi_sizes: Vec<u8>,
    skips: Vec<u8>,
    skip_modes: Vec<u8>,
    inter_tx_sizes: Vec<u8>,
    tx_types: Vec<u8>,
    segment_ids: Vec<u8>,
    /// use_intrabc of the block being decoded (intra block copy: predicted from this frame).
    pub(super) use_intrabc: bool,
    /// PrevSegmentIds: the segmentation map of the primary reference frame (or zeros).
    prev_segment_ids: Vec<u8>,
    /// AboveSegPredContext / LeftSegPredContext (seg_id_predicted contexts).
    above_seg_pred: Vec<u8>,
    left_seg_pred: Vec<u8>,
    /// PaletteSizes / PaletteColors per mi (index 0 = Y, 1 = UV), for get_palette_cache.
    palette_sizes: [Vec<u8>; 2],
    palette_colors_mi: [Vec<[u16; 8]>; 2],
    pub lf_tx_sizes: [Vec<u8>; 3],
    pub mi_skip_tx: Vec<u8>, // skip && is_inter (for the loop filter)
    delta_lfs: Vec<[i8; 4]>,
    pub cdef_idx: Vec<i8>,
    cdef_stride: usize,
    // coefficient contexts
    above_level: [Vec<u8>; 3],
    above_dc: [Vec<u8>; 3],
    left_level: [Vec<u8>; 3],
    left_dc: [Vec<u8>; 3],
    block_decoded: [[[bool; 34]; 34]; 3],
    // current block
    mi_row: usize,
    mi_col: usize,
    mi_size: usize,
    has_chroma: bool,
    avail_u: bool,
    avail_l: bool,
    avail_u_chroma: bool,
    avail_l_chroma: bool,
    skip: bool,
    skip_mode: bool,
    segment_id: usize,
    lossless: bool,
    y_mode: usize,
    uv_mode: usize,
    angle_delta_y: i32,
    angle_delta_uv: i32,
    cfl_alpha_u: i32,
    cfl_alpha_v: i32,
    use_filter_intra: bool,
    filter_intra_mode: usize,
    // palette mode (5.11.46-50): this block's colors and its color index map.
    palette_size_y: usize,
    palette_size_uv: usize,
    palette_colors_y: [u16; 8],
    palette_colors_u: [u16; 8],
    palette_colors_v: [u16; 8],
    color_map_y: Vec<u8>,
    color_map_y_stride: usize,
    color_map_uv: Vec<u8>,
    color_map_uv_stride: usize,
    tx_size: usize,
    max_luma_w: usize,
    max_luma_h: usize,
    plane_tx_type: u8,
    current_q_index: i32,
    read_deltas: bool,
    delta_lf: [i32; 4],
    quant: Vec<i32>,
    dequant: Vec<i32>,
    residual: Vec<i32>,
    pred_buf: Vec<i32>,
    /// The coefficient level map of the transform block being read (read_coeffs).
    levels: Vec<u8>,
    /// Whether this decoder makes the pixels (false: the parsing side of a split frame).
    pixels: bool,
    /// The record between the two sides of a split frame (see Tape).
    tape: Option<Box<Tape>>,
    /// Split frames: this rebuilding side makes the pixels of superblock rows
    /// k, k + n, k + 2n, ... (n = 0: all), as (n, k), in step with the others
    /// through `wave`.
    rows: (usize, usize),
    wave: Option<Arc<Wave>>,
}

/// The superblock rows of a split frame's rebuilding sides: how many
/// superblocks of each row are done. A row starts a superblock once the row
/// above is two ahead (intra prediction reads up to the above-right one).
struct Wave {
    done: Vec<std::sync::atomic::AtomicUsize>,
    cols: usize,
}

impl Wave {
    fn wait(&self, row: usize, n: usize) {
        use std::sync::atomic::Ordering;
        let n = n.min(self.cols);
        let Some(d) = self.done.get(row) else { return };
        let mut spins = 0u32;
        while d.load(Ordering::Acquire) < n {
            spins += 1;
            if spins < 128 {
                std::hint::spin_loop();
            } else if spins < 2048 {
                std::thread::yield_now();
            } else {
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        }
    }
    fn set(&self, row: usize, n: usize) {
        if let Some(d) = self.done.get(row) {
            d.store(n, std::sync::atomic::Ordering::Release);
        }
    }
    /// A side stopped: nobody waits for it any more.
    fn abort(&self) {
        for d in &self.done {
            d.store(usize::MAX, std::sync::atomic::Ordering::Release);
        }
    }
}

impl<'a> FrameDecoder<'a> {
    pub fn new(seq: &'a SequenceHeader, fh: &'a FrameHeader) -> Self {
        let c = &seq.color;
        let (sx, sy) = (c.subsampling_x as usize, c.subsampling_y as usize);
        let mi_rows = fh.mi_rows as usize;
        let mi_cols = fh.mi_cols as usize;
        let sb = if seq.use_128x128_superblock { 128 } else { 64 };
        let pw = (mi_cols * 4).div_ceil(sb) * sb + sb;
        let ph = (mi_rows * 4).div_ceil(sb) * sb + sb;
        let num_planes = if c.mono_chrome { 1 } else { 3 };
        let mut planes = vec![Plane::new(pw, ph)];
        if num_planes > 1 {
            planes.push(Plane::new(pw >> sx, ph >> sy));
            planes.push(Plane::new(pw >> sx, ph >> sy));
        }
        let n = mi_rows * mi_cols;
        let cdef_stride = mi_cols.div_ceil(16);
        let cdf = Cdfs::defaults(fh.base_q_idx);
        let mut lr_units: [Vec<LrUnit>; 3] = Default::default();
        let mut lr_unit_cols = [1usize; 3];
        for plane in 0..3 {
            if fh.restoration_type[plane] != super::av1_frame::RestorationType::None {
                let (rows, cols) = lr_dims(fh, sx, sy, plane);
                lr_unit_cols[plane] = cols;
                lr_units[plane] = vec![LrUnit::default(); rows * cols];
            }
        }
        FrameDecoder {
            seq,
            fh,
            frame_cdf: cdf.clone(),
            cdf,
            saved_cdf: None,
            frame_is_intra: fh.frame_type.is_intra(),
            refs: Default::default(),
            ref_dims: [(0, 0); 8],
            ref_frames: vec![[UNWRITTEN, UNWRITTEN]; n],
            is_inters: vec![0; n],
            mvs: vec![[[0; 2]; 2]; n],
            interp_filters: vec![[0; 2]; n],
            comp_group_idxs: vec![0; n],
            compound_idxs: vec![0; n],
            is_inter: false,
            ib: InterBlock::default(),
            mc_tmp: Vec::with_capacity(135 * 128),
            mc_pred: [Vec::with_capacity(128 * 128), Vec::with_capacity(128 * 128)],
            obmc_pred: Vec::with_capacity(64 * 64),
            mask: Vec::with_capacity(64 * 64),
            lr_units,
            lr_unit_cols,
            ref_lr_wiener: Default::default(),
            ref_sgr_xqd: Default::default(),
            motion_field_mvs: Default::default(),
            frame: Frame {
                planes,
                width: fh.upscaled_width as usize,
                height: fh.frame_height as usize,
                bit_depth: c.bit_depth,
                sub_x: c.subsampling_x,
                sub_y: c.subsampling_y,
            },
            bit_depth: c.bit_depth as u32,
            sub_x: sx,
            sub_y: sy,
            num_planes,
            mi_rows,
            mi_cols,
            mi_row_start: 0,
            mi_row_end: 0,
            mi_col_start: 0,
            mi_col_end: 0,
            y_modes: vec![0; n],
            uv_modes: vec![0; n],
            mi_sizes: vec![0; n],
            skips: vec![0; n],
            skip_modes: vec![0; n],
            palette_sizes: [vec![0; n], vec![0; n]],
            palette_colors_mi: [vec![[0; 8]; n], vec![[0; 8]; n]],
            inter_tx_sizes: vec![0; n],
            tx_types: vec![0; n],
            segment_ids: vec![0; n],
            use_intrabc: false,
            prev_segment_ids: vec![0; n],
            above_seg_pred: vec![0; mi_cols + 32],
            left_seg_pred: vec![0; mi_rows + 32],
            lf_tx_sizes: [vec![0; n], vec![0; n], vec![0; n]],
            mi_skip_tx: vec![0; n],
            delta_lfs: vec![[0; 4]; n],
            cdef_idx: vec![-1; cdef_stride * mi_rows.div_ceil(16)],
            cdef_stride,
            above_level: [vec![0; mi_cols + 32], vec![0; mi_cols + 32], vec![0; mi_cols + 32]],
            above_dc: [vec![0; mi_cols + 32], vec![0; mi_cols + 32], vec![0; mi_cols + 32]],
            left_level: [vec![0; mi_rows + 32], vec![0; mi_rows + 32], vec![0; mi_rows + 32]],
            left_dc: [vec![0; mi_rows + 32], vec![0; mi_rows + 32], vec![0; mi_rows + 32]],
            block_decoded: [[[false; 34]; 34]; 3],
            mi_row: 0,
            mi_col: 0,
            mi_size: 0,
            has_chroma: false,
            avail_u: false,
            avail_l: false,
            avail_u_chroma: false,
            avail_l_chroma: false,
            skip: false,
            skip_mode: false,
            segment_id: 0,
            lossless: false,
            y_mode: 0,
            uv_mode: 0,
            angle_delta_y: 0,
            angle_delta_uv: 0,
            cfl_alpha_u: 0,
            cfl_alpha_v: 0,
            use_filter_intra: false,
            filter_intra_mode: 0,
            palette_size_y: 0,
            palette_size_uv: 0,
            palette_colors_y: [0; 8],
            palette_colors_u: [0; 8],
            palette_colors_v: [0; 8],
            color_map_y: Vec::new(),
            color_map_y_stride: 0,
            color_map_uv: Vec::new(),
            color_map_uv_stride: 0,
            tx_size: 0,
            max_luma_w: 0,
            max_luma_h: 0,
            plane_tx_type: 0,
            current_q_index: fh.base_q_idx as i32,
            read_deltas: false,
            delta_lf: [0; 4],
            quant: vec![0; 1024],
            dequant: vec![0; 64 * 64],
            residual: vec![0; 64 * 64],
            pred_buf: Vec::with_capacity(64 * 64),
            levels: Vec::with_capacity(36 * 36),
            pixels: true,
            tape: None,
            rows: (0, 0),
            wave: None,
        }
    }

    #[inline]
    fn mi(&self, r: usize, c: usize) -> usize {
        r * self.mi_cols + c
    }

    fn is_inside(&self, r: isize, c: isize) -> bool {
        c >= self.mi_col_start as isize && c < self.mi_col_end as isize && r >= self.mi_row_start as isize && r < self.mi_row_end as isize
    }

    /// Decode one tile (5.11.2). `data` is exactly the tile's bytes.
    pub fn decode_tile(&mut self, data: &[u8], tile_row: usize, tile_col: usize) -> DResult<()> {
        let t = &self.fh.tile;
        self.mi_row_start = t.mi_row_starts[tile_row] as usize;
        self.mi_row_end = t.mi_row_starts[tile_row + 1] as usize;
        self.mi_col_start = t.mi_col_starts[tile_col] as usize;
        self.mi_col_end = t.mi_col_starts[tile_col + 1] as usize;
        self.current_q_index = self.fh.base_q_idx as i32;
        // init_symbol: the tile starts from the frame CDFs.
        self.cdf = self.frame_cdf.clone();
        self.cdf.intra_frame_y_mode = Default_Intra_Frame_Y_Mode_Cdf;
        let mut sd = SymbolDecoder::new(data, self.fh.disable_cdf_update);
        sd.tape = self.tape.take();
        let res = self.decode_tile_symbols(&mut sd, tile_row, tile_col);
        self.tape = sd.tape.take();
        res
    }

    /// Whether this decoder makes the current block's pixels.
    fn rebuilds(&self) -> bool {
        let sb4 = if self.seq.use_128x128_superblock { 32 } else { 16 };
        self.pixels && self.owns_sb_row((self.mi_row - self.mi_row_start) / sb4)
    }

    fn owns_sb_row(&self, sb_row: usize) -> bool {
        self.rows.0 <= 1 || sb_row % self.rows.0 == self.rows.1
    }

    fn decode_tile_symbols(&mut self, sd: &mut SymbolDecoder, tile_row: usize, tile_col: usize) -> DResult<()> {
        // clear_above_context
        for p in 0..3 {
            self.above_level[p].iter_mut().for_each(|v| *v = 0);
            self.above_dc[p].iter_mut().for_each(|v| *v = 0);
        }
        self.above_seg_pred.iter_mut().for_each(|v| *v = 0);
        self.delta_lf = [0; 4];
        // decode_tile: RefLrWiener / RefSgrXqd start from the "mid" defaults each tile.
        for plane in 0..3 {
            for pass in 0..2 {
                self.ref_sgr_xqd[plane][pass] = Sgrproj_Xqd_Mid[pass] as i32;
                self.ref_lr_wiener[plane][pass] = Wiener_Taps_Mid;
            }
        }
        let sb_size = if self.seq.use_128x128_superblock { BLOCK_128X128 } else { BLOCK_64X64 };
        let sb4 = Num_4x4_Blocks_Wide[sb_size] as usize;
        let mut r = self.mi_row_start;
        while r < self.mi_row_end {
            // clear_left_context
            for p in 0..3 {
                self.left_level[p].iter_mut().for_each(|v| *v = 0);
                self.left_dc[p].iter_mut().for_each(|v| *v = 0);
            }
            self.left_seg_pred.iter_mut().for_each(|v| *v = 0);
            let mut c = self.mi_col_start;
            while c < self.mi_col_end {
                self.read_deltas = self.fh.delta_q_present;
                // clear_cdef
                self.cdef_idx[(r / 16) * self.cdef_stride + c / 16] = -1;
                if self.seq.use_128x128_superblock {
                    for (dr, dc) in [(0, 16), (16, 0), (16, 16)] {
                        let (rr, cc) = ((r + dr) / 16, (c + dc) / 16);
                        if rr * self.cdef_stride + cc < self.cdef_idx.len() && cc < self.cdef_stride {
                            self.cdef_idx[rr * self.cdef_stride + cc] = -1;
                        }
                    }
                }
                // Split frames: a superblock of this side's rows waits for the row above.
                let (sbr, sbc) = ((r - self.mi_row_start) / sb4, (c - self.mi_col_start) / sb4);
                let mine = self.pixels && self.owns_sb_row(sbr);
                if mine && sbr > 0 {
                    if let Some(w) = &self.wave {
                        w.wait(sbr - 1, sbc + 2);
                    }
                }
                self.clear_block_decoded_flags(r, c, sb4);
                self.read_lr(sd, r, c, sb_size);
                self.decode_partition(sd, r, c, sb_size)?;
                if mine {
                    if let Some(w) = &self.wave {
                        w.set(sbr, sbc + 1);
                    }
                }
                c += sb4;
            }
            r += sb4;
        }
        // exit_symbol: keep this tile's CDFs for the frame end update.
        let tile_num = tile_row * self.fh.tile.cols + tile_col;
        if !self.fh.disable_frame_end_update_cdf && tile_num == self.fh.tile.context_update_tile_id as usize {
            self.saved_cdf = Some(self.cdf.clone());
        }
        Ok(())
    }

    fn clear_block_decoded_flags(&mut self, r: usize, c: usize, sb4: usize) {
        for plane in 0..self.num_planes {
            let sx = if plane > 0 { self.sub_x } else { 0 };
            let sy = if plane > 0 { self.sub_y } else { 0 };
            let sbw4 = ((self.mi_col_end - c) >> sx) as isize;
            let sbh4 = ((self.mi_row_end - r) >> sy) as isize;
            let bd = &mut self.block_decoded[plane];
            for y in -1..=((sb4 >> sy) as isize) {
                for x in -1..=((sb4 >> sx) as isize) {
                    let v = if y < 0 && x < sbw4 {
                        true
                    } else {
                        x < 0 && y < sbh4
                    };
                    bd[(y + 1) as usize][(x + 1) as usize] = v;
                }
            }
            bd[(sb4 >> sy) + 1][0] = false;
        }
    }

    #[inline]
    fn bd(&self, plane: usize, y: isize, x: isize) -> bool {
        self.block_decoded[plane][(y + 1) as usize][(x + 1) as usize]
    }

    /// read_lr (5.11.57): the loop restoration units touched by this superblock.
    fn read_lr(&mut self, sd: &mut SymbolDecoder, r: usize, c: usize, b_size: usize) {
        if self.fh.allow_intrabc {
            return;
        }
        let w = Num_4x4_Blocks_Wide[b_size] as usize;
        let h = Num_4x4_Blocks_High[b_size] as usize;
        for plane in 0..self.num_planes {
            if self.fh.restoration_type[plane] == super::av1_frame::RestorationType::None {
                continue;
            }
            let (sub_x, sub_y) = if plane == 0 { (0, 0) } else { (self.sub_x, self.sub_y) };
            let unit_size = self.fh.restoration_size[plane] as usize;
            let (unit_rows, unit_cols) = lr_dims(self.fh, self.sub_x, self.sub_y, plane);
            let unit_row_start = (r * (4 >> sub_y)).div_ceil(unit_size);
            let unit_row_end = unit_rows.min(((r + h) * (4 >> sub_y)).div_ceil(unit_size));
            let (numerator, denominator) = if self.fh.use_superres {
                ((4 >> sub_x) * self.fh.superres_denom as usize, unit_size * SUPERRES_NUM as usize)
            } else {
                (4 >> sub_x, unit_size)
            };
            let unit_col_start = (c * numerator).div_ceil(denominator);
            let unit_col_end = unit_cols.min(((c + w) * numerator).div_ceil(denominator));
            for unit_row in unit_row_start..unit_row_end {
                for unit_col in unit_col_start..unit_col_end {
                    self.read_lr_unit(sd, plane, unit_row, unit_col);
                }
            }
        }
    }

    /// read_lr_unit (5.11.58).
    fn read_lr_unit(&mut self, sd: &mut SymbolDecoder, plane: usize, unit_row: usize, unit_col: usize) {
        let rtype = match self.fh.restoration_type[plane] {
            super::av1_frame::RestorationType::Wiener => {
                if sd.read_symbol(&mut self.cdf.use_wiener) == 1 {
                    RESTORE_WIENER
                } else {
                    RESTORE_NONE
                }
            }
            super::av1_frame::RestorationType::Sgrproj => {
                if sd.read_symbol(&mut self.cdf.use_sgrproj) == 1 {
                    RESTORE_SGRPROJ
                } else {
                    RESTORE_NONE
                }
            }
            _ => sd.read_symbol(&mut self.cdf.restoration_type) as u8,
        };
        let idx = unit_row * self.lr_unit_cols[plane] + unit_col;
        self.lr_units[plane][idx].kind = rtype;
        if rtype == RESTORE_WIENER {
            for pass in 0..2 {
                let first_coeff = if plane != 0 {
                    self.lr_units[plane][idx].wiener[pass][0] = 0;
                    1
                } else {
                    0
                };
                for j in first_coeff..3 {
                    let (min, max, k) = (Wiener_Taps_Min[j] as i32, Wiener_Taps_Max[j] as i32, Wiener_Taps_K[j] as i32);
                    let v = decode_signed_subexp_with_ref_bool(sd, min, max + 1, k, self.ref_lr_wiener[plane][pass][j] as i32);
                    self.lr_units[plane][idx].wiener[pass][j] = v as i16;
                    self.ref_lr_wiener[plane][pass][j] = v as i16;
                }
            }
        } else if rtype == RESTORE_SGRPROJ {
            let set = sd.read_literal(SGRPROJ_PARAMS_BITS as u32) as usize;
            self.lr_units[plane][idx].sgr_set = set;
            for i in 0..2 {
                let radius = Sgr_Params[set][i * 2];
                let (min, max) = (Sgrproj_Xqd_Min[i] as i32, Sgrproj_Xqd_Max[i] as i32);
                let v = if radius != 0 {
                    decode_signed_subexp_with_ref_bool(sd, min, max + 1, SGRPROJ_PRJ_SUBEXP_K, self.ref_sgr_xqd[plane][i])
                } else if i == 1 {
                    ((1i32 << SGRPROJ_PRJ_BITS) - self.ref_sgr_xqd[plane][0]).clamp(min, max)
                } else {
                    0
                };
                self.lr_units[plane][idx].sgr_xqd[i] = v;
                self.ref_sgr_xqd[plane][i] = v;
            }
        }
    }

    fn decode_partition(&mut self, sd: &mut SymbolDecoder, r: usize, c: usize, b_size: usize) -> DResult<()> {
        if r >= self.mi_rows || c >= self.mi_cols {
            return Ok(());
        }
        let avail_u = self.is_inside(r as isize - 1, c as isize);
        let avail_l = self.is_inside(r as isize, c as isize - 1);
        let num4x4 = Num_4x4_Blocks_Wide[b_size] as usize;
        let half = num4x4 >> 1;
        let quarter = half >> 1;
        let has_rows = (r + half) < self.mi_rows;
        let has_cols = (c + half) < self.mi_cols;
        let partition = if b_size < BLOCK_8X8 {
            PARTITION_NONE
        } else {
            // context
            let bsl = Mi_Width_Log2[b_size];
            let above = avail_u && Mi_Width_Log2[self.mi_sizes[self.mi(r - 1, c)] as usize] < bsl;
            let left = avail_l && Mi_Height_Log2[self.mi_sizes[self.mi(r, c - 1)] as usize] < bsl;
            let ctx = left as usize * 2 + above as usize;
            if has_rows && has_cols {
                match bsl {
                    1 => sd.read_symbol(&mut self.cdf.partition_w8[ctx]),
                    2 => sd.read_symbol(&mut self.cdf.partition_w16[ctx]),
                    3 => sd.read_symbol(&mut self.cdf.partition_w32[ctx]),
                    4 => sd.read_symbol(&mut self.cdf.partition_w64[ctx]),
                    _ => sd.read_symbol(&mut self.cdf.partition_w128[ctx]),
                }
            } else if has_cols || has_rows {
                let pc: Vec<u16> = match bsl {
                    2 => self.cdf.partition_w16[ctx].to_vec(),
                    3 => self.cdf.partition_w32[ctx].to_vec(),
                    4 => self.cdf.partition_w64[ctx].to_vec(),
                    _ => self.cdf.partition_w128[ctx].to_vec(),
                };
                // The spec's CDFs are stored as 32768 - P(x <= i) ("inverse"); differences
                // between consecutive entries give the symbol probabilities.
                let p = |i: usize| -> i32 {
                    let hi = pc[i] as i32;
                    let lo = if i == 0 { 0 } else { pc[i - 1] as i32 };
                    hi - lo
                };
                let mut psum;
                if has_cols {
                    psum = p(PARTITION_VERT) + p(PARTITION_SPLIT) + p(PARTITION_HORZ_A) + p(PARTITION_VERT_A) + p(PARTITION_VERT_B);
                    if b_size != BLOCK_128X128 {
                        psum += p(PARTITION_VERT_4);
                    }
                } else {
                    psum = p(PARTITION_HORZ) + p(PARTITION_SPLIT) + p(PARTITION_HORZ_A) + p(PARTITION_HORZ_B) + p(PARTITION_VERT_A);
                    if b_size != BLOCK_128X128 {
                        psum += p(PARTITION_HORZ_4);
                    }
                }
                let mut cdf = [((1i32 << 15) - psum) as u16, 1 << 15, 0];
                let save = sd.no_update;
                sd.no_update = true;
                let v = sd.read_symbol(&mut cdf);
                sd.no_update = save;
                if has_cols {
                    if v == 1 {
                        PARTITION_SPLIT
                    } else {
                        PARTITION_HORZ
                    }
                } else if v == 1 {
                    PARTITION_SPLIT
                } else {
                    PARTITION_VERT
                }
            } else {
                PARTITION_SPLIT
            }
        };
        let sub_size = Partition_Subsize[partition][b_size] as usize;
        let split_size = Partition_Subsize[PARTITION_SPLIT][b_size] as usize;
        if sub_size == BLOCK_INVALID {
            return Err("invalid partition".into());
        }
        match partition {
            PARTITION_NONE => self.decode_block(sd, r, c, sub_size)?,
            PARTITION_HORZ => {
                self.decode_block(sd, r, c, sub_size)?;
                if has_rows {
                    self.decode_block(sd, r + half, c, sub_size)?;
                }
            }
            PARTITION_VERT => {
                self.decode_block(sd, r, c, sub_size)?;
                if has_cols {
                    self.decode_block(sd, r, c + half, sub_size)?;
                }
            }
            PARTITION_SPLIT => {
                self.decode_partition(sd, r, c, sub_size)?;
                self.decode_partition(sd, r, c + half, sub_size)?;
                self.decode_partition(sd, r + half, c, sub_size)?;
                self.decode_partition(sd, r + half, c + half, sub_size)?;
            }
            PARTITION_HORZ_A => {
                self.decode_block(sd, r, c, split_size)?;
                self.decode_block(sd, r, c + half, split_size)?;
                self.decode_block(sd, r + half, c, sub_size)?;
            }
            PARTITION_HORZ_B => {
                self.decode_block(sd, r, c, sub_size)?;
                self.decode_block(sd, r + half, c, split_size)?;
                self.decode_block(sd, r + half, c + half, split_size)?;
            }
            PARTITION_VERT_A => {
                self.decode_block(sd, r, c, split_size)?;
                self.decode_block(sd, r + half, c, split_size)?;
                self.decode_block(sd, r, c + half, sub_size)?;
            }
            PARTITION_VERT_B => {
                self.decode_block(sd, r, c, sub_size)?;
                self.decode_block(sd, r, c + half, split_size)?;
                self.decode_block(sd, r + half, c + half, split_size)?;
            }
            PARTITION_HORZ_4 => {
                for i in 0..4 {
                    if i < 3 || r + quarter * 3 < self.mi_rows {
                        self.decode_block(sd, r + quarter * i, c, sub_size)?;
                    }
                }
            }
            _ => {
                for i in 0..4 {
                    if i < 3 || c + quarter * 3 < self.mi_cols {
                        self.decode_block(sd, r, c + quarter * i, sub_size)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn decode_block(&mut self, sd: &mut SymbolDecoder, r: usize, c: usize, sub_size: usize) -> DResult<()> {
        // Split frames: each block's position is on the record, so the two
        // sides can't drift apart unnoticed.
        if let Some(t) = sd.tape.as_deref_mut() {
            let tag = 0x4000_0000 | ((r as u32) << 14) | c as u32;
            if !t.play {
                t.push(tag);
            } else if t.next() != tag {
                return Err(format!("the rebuilding side lost its place at block ({r}, {c})"));
            }
        }
        self.mi_row = r;
        self.mi_col = c;
        self.mi_size = sub_size;
        let bw4 = Num_4x4_Blocks_Wide[sub_size] as usize;
        let bh4 = Num_4x4_Blocks_High[sub_size] as usize;
        self.has_chroma = !(bh4 == 1 && self.sub_y == 1 && (r & 1) == 0) && !(bw4 == 1 && self.sub_x == 1 && (c & 1) == 0) && self.num_planes > 1;
        self.avail_u = self.is_inside(r as isize - 1, c as isize);
        self.avail_l = self.is_inside(r as isize, c as isize - 1);
        self.avail_u_chroma = self.avail_u;
        self.avail_l_chroma = self.avail_l;
        if self.has_chroma {
            if self.sub_y == 1 && bh4 == 1 {
                self.avail_u_chroma = self.is_inside(r as isize - 2, c as isize);
            }
            if self.sub_x == 1 && bw4 == 1 {
                self.avail_l_chroma = self.is_inside(r as isize, c as isize - 2);
            }
        } else {
            self.avail_u_chroma = false;
            self.avail_l_chroma = false;
        }
        if sd.playing() {
            self.take_block_state(sd, bw4, bh4)?;
        } else {
            // (Its symbols stay off a split frame's record: the state goes on it.)
            let tape = sd.tape.take();
            if self.frame_is_intra {
                self.is_inter = false;
                self.ib.ref_frame = [0, NONE];
                self.intra_frame_mode_info(sd)?;
            } else {
                self.inter_frame_mode_info(sd)?;
            }
            self.palette_tokens(sd);
            self.read_block_tx_size(sd);
            if self.skip {
                self.reset_block_context(bw4, bh4);
            }
            sd.tape = tape;
            if sd.tape.is_some() {
                self.record_block_state(sd, bw4, bh4);
            }
        }
        let is_compound = self.ib.ref_frame[1] > 0;
        for y in 0..bh4 {
            for x in 0..bw4 {
                if r + y < self.mi_rows && c + x < self.mi_cols {
                    let i = self.mi(r + y, c + x);
                    self.y_modes[i] = self.y_mode as u8;
                    if !self.is_inter && self.has_chroma {
                        self.uv_modes[i] = self.uv_mode as u8;
                    }
                    self.ref_frames[i] = self.ib.ref_frame;
                    self.comp_group_idxs[i] = self.ib.comp_group_idx as u8;
                    self.compound_idxs[i] = self.ib.compound_idx as u8;
                    if self.is_inter {
                        self.interp_filters[i] = self.ib.interp_filter;
                        self.mvs[i][0] = self.ib.mv[0];
                        if is_compound {
                            self.mvs[i][1] = self.ib.mv[1];
                        }
                    }
                }
            }
        }
        if self.rebuilds() {
            let tp = prof_on().then(std::time::Instant::now);
            self.compute_prediction()?;
            prof_add(&PROF_MC, tp);
        }
        self.residual(sd)?;
        for y in 0..bh4 {
            for x in 0..bw4 {
                if r + y < self.mi_rows && c + x < self.mi_cols {
                    let i = self.mi(r + y, c + x);
                    self.skips[i] = self.skip as u8;
                    self.skip_modes[i] = self.skip_mode as u8;
                    self.mi_sizes[i] = self.mi_size as u8;
                    self.segment_ids[i] = self.segment_id as u8;
                    self.is_inters[i] = self.is_inter as u8;
                    // skip && is_inter: inner transform edges are not loop filtered
                    self.mi_skip_tx[i] = (self.skip && self.is_inter) as u8;
                    self.delta_lfs[i] = [self.delta_lf[0] as i8, self.delta_lf[1] as i8, self.delta_lf[2] as i8, self.delta_lf[3] as i8];
                    self.palette_sizes[0][i] = self.palette_size_y as u8;
                    self.palette_sizes[1][i] = self.palette_size_uv as u8;
                    if self.palette_size_y > 0 {
                        self.palette_colors_mi[0][i] = self.palette_colors_y;
                    }
                    if self.palette_size_uv > 0 {
                        self.palette_colors_mi[1][i] = self.palette_colors_u;
                    }
                }
            }
        }
        Ok(())
    }

    /// Split frames, parsing side: this block's mode state (and its colour
    /// maps and transform sizes) onto the record.
    fn record_block_state(&self, sd: &mut SymbolDecoder, bw4: usize, bh4: usize) {
        let Some(t) = sd.tape.as_deref_mut() else { return };
        t.push_block(BlockState {
            is_inter: self.is_inter,
            ib: self.ib.clone(),
            y_mode: self.y_mode,
            uv_mode: self.uv_mode,
            angle_delta_y: self.angle_delta_y,
            angle_delta_uv: self.angle_delta_uv,
            cfl_alpha_u: self.cfl_alpha_u,
            cfl_alpha_v: self.cfl_alpha_v,
            use_filter_intra: self.use_filter_intra,
            filter_intra_mode: self.filter_intra_mode,
            palette_size_y: self.palette_size_y,
            palette_size_uv: self.palette_size_uv,
            palette_colors_y: self.palette_colors_y,
            palette_colors_u: self.palette_colors_u,
            palette_colors_v: self.palette_colors_v,
            color_map_y_stride: self.color_map_y_stride,
            color_map_uv_stride: self.color_map_uv_stride,
            segment_id: self.segment_id,
            skip: self.skip,
            skip_mode: self.skip_mode,
            lossless: self.lossless,
            tx_size: self.tx_size,
            current_q_index: self.current_q_index,
            delta_lf: self.delta_lf,
            use_intrabc: self.use_intrabc,
            read_deltas: self.read_deltas,
        });
        for (size, map) in [(self.palette_size_y, &self.color_map_y), (self.palette_size_uv, &self.color_map_uv)] {
            if size > 0 {
                t.push(map.len() as u32);
                for &v in map {
                    t.push(v as u32);
                }
            }
        }
        for y in 0..bh4 {
            for x in 0..bw4 {
                if self.mi_row + y < self.mi_rows && self.mi_col + x < self.mi_cols {
                    t.push(self.inter_tx_sizes[self.mi(self.mi_row + y, self.mi_col + x)] as u32);
                }
            }
        }
    }

    /// Split frames, rebuilding side: the block's mode state from the record.
    fn take_block_state(&mut self, sd: &mut SymbolDecoder, bw4: usize, bh4: usize) -> DResult<()> {
        let t = sd.tape.as_deref_mut().ok_or("no record")?;
        let b = t.next_block().ok_or("the record ended early")?;
        self.is_inter = b.is_inter;
        self.ib = b.ib;
        self.y_mode = b.y_mode;
        self.uv_mode = b.uv_mode;
        self.angle_delta_y = b.angle_delta_y;
        self.angle_delta_uv = b.angle_delta_uv;
        self.cfl_alpha_u = b.cfl_alpha_u;
        self.cfl_alpha_v = b.cfl_alpha_v;
        self.use_filter_intra = b.use_filter_intra;
        self.filter_intra_mode = b.filter_intra_mode;
        self.palette_size_y = b.palette_size_y;
        self.palette_size_uv = b.palette_size_uv;
        self.palette_colors_y = b.palette_colors_y;
        self.palette_colors_u = b.palette_colors_u;
        self.palette_colors_v = b.palette_colors_v;
        self.color_map_y_stride = b.color_map_y_stride;
        self.color_map_uv_stride = b.color_map_uv_stride;
        self.segment_id = b.segment_id;
        self.skip = b.skip;
        self.skip_mode = b.skip_mode;
        self.lossless = b.lossless;
        self.tx_size = b.tx_size;
        self.current_q_index = b.current_q_index;
        self.delta_lf = b.delta_lf;
        self.use_intrabc = b.use_intrabc;
        self.read_deltas = b.read_deltas;
        for (k, size) in [b.palette_size_y, b.palette_size_uv].into_iter().enumerate() {
            if size > 0 {
                let n = t.next() as usize;
                let map: Vec<u8> = (0..n).map(|_| t.next() as u8).collect();
                if k == 0 {
                    self.color_map_y = map;
                } else {
                    self.color_map_uv = map;
                }
            }
        }
        for y in 0..bh4 {
            for x in 0..bw4 {
                if self.mi_row + y < self.mi_rows && self.mi_col + x < self.mi_cols {
                    let i = self.mi(self.mi_row + y, self.mi_col + x);
                    self.inter_tx_sizes[i] = t.next() as u8;
                }
            }
        }
        Ok(())
    }

    fn reset_block_context(&mut self, bw4: usize, bh4: usize) {
        for plane in 0..(1 + 2 * self.has_chroma as usize) {
            let sx = if plane > 0 { self.sub_x } else { 0 };
            let sy = if plane > 0 { self.sub_y } else { 0 };
            for i in (self.mi_col >> sx)..((self.mi_col + bw4) >> sx) {
                self.above_level[plane][i] = 0;
                self.above_dc[plane][i] = 0;
            }
            for i in (self.mi_row >> sy)..((self.mi_row + bh4) >> sy) {
                self.left_level[plane][i] = 0;
                self.left_dc[plane][i] = 0;
            }
        }
    }

    fn intra_frame_mode_info(&mut self, sd: &mut SymbolDecoder) -> DResult<()> {
        let fh = self.fh;
        self.use_intrabc = false;
        self.skip = false;
        self.skip_mode = false;
        if fh.seg_id_pre_skip {
            self.intra_segment_id(sd);
        }
        // read_skip
        if fh.seg_id_pre_skip && fh.segmentation_enabled && fh.feature_enabled[self.segment_id][6] {
            self.skip = true;
        } else {
            let mut ctx = 0;
            if self.avail_u {
                ctx += self.skips[self.mi(self.mi_row - 1, self.mi_col)] as usize;
            }
            if self.avail_l {
                ctx += self.skips[self.mi(self.mi_row, self.mi_col - 1)] as usize;
            }
            self.skip = sd.read_symbol(&mut self.cdf.skip[ctx]) == 1;
        }
        if !fh.seg_id_pre_skip {
            self.intra_segment_id(sd);
        }
        self.read_cdef(sd);
        self.read_delta_qindex(sd);
        self.read_delta_lf(sd);
        self.read_deltas = false;
        self.use_intrabc = fh.allow_intrabc && sd.read_symbol(&mut self.cdf.intrabc) == 1;
        if self.use_intrabc {
            // Intra block copy (5.11.7): an "inter" block predicted from this frame.
            self.is_inter = true;
            self.y_mode = DC_PRED;
            self.uv_mode = DC_PRED;
            self.angle_delta_y = 0;
            self.angle_delta_uv = 0;
            self.use_filter_intra = false;
            self.palette_size_y = 0;
            self.palette_size_uv = 0;
            self.ib.motion_mode = SIMPLE as u8;
            self.ib.interp_filter = [BILINEAR as u8; 2];
            self.ib.ref_frame = [INTRA_FRAME as i8, inter::NONE];
            self.intrabc_mv(sd);
            return Ok(());
        }
        self.is_inter = false;
        // intra_frame_y_mode
        let above = if self.avail_u { self.y_modes[self.mi(self.mi_row - 1, self.mi_col)] as usize } else { DC_PRED };
        let left = if self.avail_l { self.y_modes[self.mi(self.mi_row, self.mi_col - 1)] as usize } else { DC_PRED };
        let actx = Intra_Mode_Context[above] as usize;
        let lctx = Intra_Mode_Context[left] as usize;
        self.y_mode = sd.read_symbol(&mut self.cdf.intra_frame_y_mode[actx][lctx]);
        self.read_intra_rest(sd)
    }

    /// Intra mode info after y_mode: angle deltas, uv mode, CFL, palette, filter intra.
    fn read_intra_rest(&mut self, sd: &mut SymbolDecoder) -> DResult<()> {
        let fh = self.fh;
        // intra_angle_info_y
        self.angle_delta_y = 0;
        if self.mi_size >= BLOCK_8X8 && is_directional(self.y_mode) {
            let v = sd.read_symbol(&mut self.cdf.angle_delta[self.y_mode - V_PRED]);
            self.angle_delta_y = v as i32 - 3;
        }
        self.angle_delta_uv = 0;
        self.cfl_alpha_u = 0;
        self.cfl_alpha_v = 0;
        if self.has_chroma {
            let cfl_allowed = if self.lossless && self.get_plane_residual_size(self.mi_size, 1) == BLOCK_4X4 {
                true
            } else {
                !self.lossless && block_width(self.mi_size).max(block_height(self.mi_size)) <= 32
            };
            self.uv_mode = if cfl_allowed {
                sd.read_symbol(&mut self.cdf.uv_mode_cfl_allowed[self.y_mode])
            } else {
                sd.read_symbol(&mut self.cdf.uv_mode_cfl_not_allowed[self.y_mode])
            };
            if self.uv_mode == UV_CFL_PRED {
                self.read_cfl_alphas(sd);
            }
            if self.mi_size >= BLOCK_8X8 && is_directional(self.uv_mode) {
                let v = sd.read_symbol(&mut self.cdf.angle_delta[self.uv_mode - V_PRED]);
                self.angle_delta_uv = v as i32 - 3;
            }
        } else {
            self.uv_mode = DC_PRED;
        }
        self.palette_size_y = 0;
        self.palette_size_uv = 0;
        if self.mi_size >= BLOCK_8X8 && block_width(self.mi_size) <= 64 && block_height(self.mi_size) <= 64 && fh.allow_screen_content_tools {
            self.palette_mode_info(sd);
        }
        // filter_intra_mode_info
        self.use_filter_intra = false;
        if self.seq.enable_filter_intra
            && self.y_mode == DC_PRED
            && self.palette_size_y == 0
            && block_width(self.mi_size).max(block_height(self.mi_size)) <= 32
        {
            self.use_filter_intra = sd.read_symbol(&mut self.cdf.filter_intra[self.mi_size]) == 1;
            if self.use_filter_intra {
                self.filter_intra_mode = sd.read_symbol(&mut self.cdf.filter_intra_mode);
            }
        }
        Ok(())
    }

    /// get_palette_cache (5.11.49): the above and left palettes merged and deduplicated.
    fn get_palette_cache(&self, plane: usize) -> Vec<u16> {
        let above_n = if !(self.mi_row * 4).is_multiple_of(64) && self.mi_row > 0 {
            self.palette_sizes[plane][self.mi(self.mi_row - 1, self.mi_col)] as usize
        } else {
            0
        };
        let left_n = if self.avail_l { self.palette_sizes[plane][self.mi(self.mi_row, self.mi_col - 1)] as usize } else { 0 };
        let above = if above_n > 0 { self.palette_colors_mi[plane][self.mi(self.mi_row - 1, self.mi_col)] } else { [0; 8] };
        let left = if left_n > 0 { self.palette_colors_mi[plane][self.mi(self.mi_row, self.mi_col - 1)] } else { [0; 8] };
        let mut cache = Vec::with_capacity(above_n + left_n);
        let (mut ai, mut li) = (0, 0);
        while ai < above_n && li < left_n {
            let (above_c, left_c) = (above[ai], left[li]);
            if left_c < above_c {
                if cache.last() != Some(&left_c) {
                    cache.push(left_c);
                }
                li += 1;
            } else {
                if cache.last() != Some(&above_c) {
                    cache.push(above_c);
                }
                ai += 1;
                if left_c == above_c {
                    li += 1;
                }
            }
        }
        while ai < above_n {
            let v = above[ai];
            ai += 1;
            if cache.last() != Some(&v) {
                cache.push(v);
            }
        }
        while li < left_n {
            let v = left[li];
            li += 1;
            if cache.last() != Some(&v) {
                cache.push(v);
            }
        }
        cache
    }

    /// palette_mode_info (5.11.46): reads PaletteSizeY / PaletteSizeUV and
    /// their colors, if this block has any palette mode on (DC-predicted and
    /// small enough; checked by the caller).
    fn palette_mode_info(&mut self, sd: &mut SymbolDecoder) {
        let bsize_ctx = Mi_Width_Log2[self.mi_size] as usize + Mi_Height_Log2[self.mi_size] as usize - 2;
        let bd = self.bit_depth;
        let maxv = (1i32 << bd) - 1;
        if self.y_mode == DC_PRED {
            let mut ctx = 0usize;
            if self.avail_u && self.palette_sizes[0][self.mi(self.mi_row - 1, self.mi_col)] > 0 {
                ctx += 1;
            }
            if self.avail_l && self.palette_sizes[0][self.mi(self.mi_row, self.mi_col - 1)] > 0 {
                ctx += 1;
            }
            if sd.read_symbol(&mut self.cdf.palette_y_mode[bsize_ctx][ctx]) == 1 {
                self.palette_size_y = 2 + sd.read_symbol(&mut self.cdf.palette_y_size[bsize_ctx]);
                let cache = self.get_palette_cache(0);
                let mut idx = 0;
                for &v in cache.iter() {
                    if idx >= self.palette_size_y {
                        break;
                    }
                    if sd.read_literal(1) == 1 {
                        self.palette_colors_y[idx] = v;
                        idx += 1;
                    }
                }
                if idx < self.palette_size_y {
                    self.palette_colors_y[idx] = sd.read_literal(bd) as u16;
                    idx += 1;
                }
                if idx < self.palette_size_y {
                    let mut palette_bits = (bd as i32 - 3) + sd.read_literal(2) as i32;
                    while idx < self.palette_size_y {
                        let delta = sd.read_literal(palette_bits as u32) as i32 + 1;
                        let v = (self.palette_colors_y[idx - 1] as i32 + delta).clamp(0, maxv);
                        self.palette_colors_y[idx] = v as u16;
                        let range = maxv - v;
                        palette_bits = palette_bits.min(ceil_log2(range) as i32);
                        idx += 1;
                    }
                }
                self.palette_colors_y[..self.palette_size_y].sort_unstable();
            }
        }
        if self.has_chroma && self.uv_mode == DC_PRED {
            let ctx = (self.palette_size_y > 0) as usize;
            if sd.read_symbol(&mut self.cdf.palette_uv_mode[ctx]) == 1 {
                self.palette_size_uv = 2 + sd.read_symbol(&mut self.cdf.palette_uv_size[bsize_ctx]);
                let cache = self.get_palette_cache(1);
                let mut idx = 0;
                for &v in cache.iter() {
                    if idx >= self.palette_size_uv {
                        break;
                    }
                    if sd.read_literal(1) == 1 {
                        self.palette_colors_u[idx] = v;
                        idx += 1;
                    }
                }
                if idx < self.palette_size_uv {
                    self.palette_colors_u[idx] = sd.read_literal(bd) as u16;
                    idx += 1;
                }
                if idx < self.palette_size_uv {
                    let mut palette_bits = (bd as i32 - 3) + sd.read_literal(2) as i32;
                    while idx < self.palette_size_uv {
                        // (No +1 here, unlike palette_delta_y.)
                        let delta = sd.read_literal(palette_bits as u32) as i32;
                        let v = (self.palette_colors_u[idx - 1] as i32 + delta).clamp(0, maxv);
                        self.palette_colors_u[idx] = v as u16;
                        let range = maxv + 1 - v;
                        palette_bits = palette_bits.min(ceil_log2(range) as i32);
                        idx += 1;
                    }
                }
                self.palette_colors_u[..self.palette_size_uv].sort_unstable();
                if sd.read_literal(1) == 1 {
                    let max_val = 1i32 << bd;
                    let palette_bits = (bd as i32 - 4) + sd.read_literal(2) as i32;
                    self.palette_colors_v[0] = sd.read_literal(bd) as u16;
                    for idx in 1..self.palette_size_uv {
                        let mut delta = sd.read_literal(palette_bits as u32) as i32;
                        if delta != 0 && sd.read_literal(1) == 1 {
                            delta = -delta;
                        }
                        let mut val = self.palette_colors_v[idx - 1] as i32 + delta;
                        if val < 0 {
                            val += max_val;
                        }
                        if val >= max_val {
                            val -= max_val;
                        }
                        self.palette_colors_v[idx] = val.clamp(0, maxv) as u16;
                    }
                } else {
                    for idx in 0..self.palette_size_uv {
                        self.palette_colors_v[idx] = sd.read_literal(bd) as u16;
                    }
                }
            }
        }
    }

    /// palette_tokens (5.11.50): the color index map(s) for this block, read
    /// in up-right diagonals so every map entry's above / above-left / left
    /// neighbours are already known.
    fn palette_tokens(&mut self, sd: &mut SymbolDecoder) {
        let block_h = block_height(self.mi_size);
        let block_w = block_width(self.mi_size);
        let onscreen_h = block_h.min((self.mi_rows - self.mi_row) * 4);
        let onscreen_w = block_w.min((self.mi_cols - self.mi_col) * 4);
        if self.palette_size_y > 0 {
            self.color_map_y = vec![0u8; block_w * block_h];
            self.color_map_y_stride = block_w;
            self.color_map_y[0] = ns_literal(sd, self.palette_size_y as u32) as u8;
            self.read_color_map(sd, true, onscreen_h, onscreen_w);
            let (bw, bh) = (block_w, block_h);
            for i in 0..onscreen_h {
                for j in onscreen_w..bw {
                    self.color_map_y[i * bw + j] = self.color_map_y[i * bw + onscreen_w - 1];
                }
            }
            for i in onscreen_h..bh {
                for j in 0..bw {
                    self.color_map_y[i * bw + j] = self.color_map_y[(onscreen_h - 1) * bw + j];
                }
            }
        }
        if self.palette_size_uv > 0 {
            let (sx, sy) = (self.sub_x, self.sub_y);
            let mut bw = block_w >> sx;
            let mut bh = block_h >> sy;
            let mut osw = onscreen_w >> sx;
            let mut osh = onscreen_h >> sy;
            if bw < 4 {
                bw += 2;
                osw += 2;
            }
            if bh < 4 {
                bh += 2;
                osh += 2;
            }
            self.color_map_uv = vec![0u8; bw * bh];
            self.color_map_uv_stride = bw;
            self.color_map_uv[0] = ns_literal(sd, self.palette_size_uv as u32) as u8;
            self.read_color_map(sd, false, osh, osw);
            for i in 0..osh {
                for j in osw..bw {
                    self.color_map_uv[i * bw + j] = self.color_map_uv[i * bw + osw - 1];
                }
            }
            for i in osh..bh {
                for j in 0..bw {
                    self.color_map_uv[i * bw + j] = self.color_map_uv[(osh - 1) * bw + j];
                }
            }
        }
    }

    /// The diagonal scan shared by the Y and UV color index maps in palette_tokens.
    fn read_color_map(&mut self, sd: &mut SymbolDecoder, luma: bool, onscreen_h: usize, onscreen_w: usize) {
        let n = if luma { self.palette_size_y } else { self.palette_size_uv };
        let stride = if luma { self.color_map_y_stride } else { self.color_map_uv_stride };
        for i in 1..onscreen_h + onscreen_w - 1 {
            let jmax = i.min(onscreen_w - 1);
            let jmin = (i + 1).saturating_sub(onscreen_h);
            for j in (jmin..=jmax).rev() {
                let (row, col) = (i - j, j);
                let map = if luma { &self.color_map_y } else { &self.color_map_uv };
                let (ctx, order) = palette_color_context(map, row, col, stride, n);
                let sym = match n {
                    2 => sd.read_symbol(if luma { &mut self.cdf.palette_size_2_y_color[ctx] } else { &mut self.cdf.palette_size_2_uv_color[ctx] }),
                    3 => sd.read_symbol(if luma { &mut self.cdf.palette_size_3_y_color[ctx] } else { &mut self.cdf.palette_size_3_uv_color[ctx] }),
                    4 => sd.read_symbol(if luma { &mut self.cdf.palette_size_4_y_color[ctx] } else { &mut self.cdf.palette_size_4_uv_color[ctx] }),
                    5 => sd.read_symbol(if luma { &mut self.cdf.palette_size_5_y_color[ctx] } else { &mut self.cdf.palette_size_5_uv_color[ctx] }),
                    6 => sd.read_symbol(if luma { &mut self.cdf.palette_size_6_y_color[ctx] } else { &mut self.cdf.palette_size_6_uv_color[ctx] }),
                    7 => sd.read_symbol(if luma { &mut self.cdf.palette_size_7_y_color[ctx] } else { &mut self.cdf.palette_size_7_uv_color[ctx] }),
                    _ => sd.read_symbol(if luma { &mut self.cdf.palette_size_8_y_color[ctx] } else { &mut self.cdf.palette_size_8_uv_color[ctx] }),
                };
                let v = order[sym];
                if luma {
                    self.color_map_y[row * stride + col] = v;
                } else {
                    self.color_map_uv[row * stride + col] = v;
                }
            }
        }
    }

    /// Palette prediction process (7.11.4): a transform block's samples from
    /// the color index map and this block's palette.
    fn predict_palette(&mut self, plane: usize, start_x: usize, start_y: usize, x4: usize, y4: usize, tx_sz: usize) {
        let w = Tx_Width[tx_sz] as usize;
        let h = Tx_Height[tx_sz] as usize;
        let mut out = vec![0u16; w * h];
        if plane == 0 {
            let palette = self.palette_colors_y;
            let stride = self.color_map_y_stride;
            for i in 0..h {
                for j in 0..w {
                    out[i * w + j] = palette[self.color_map_y[(y4 * 4 + i) * stride + x4 * 4 + j] as usize];
                }
            }
        } else {
            let palette = if plane == 1 { self.palette_colors_u } else { self.palette_colors_v };
            let stride = self.color_map_uv_stride;
            for i in 0..h {
                for j in 0..w {
                    out[i * w + j] = palette[self.color_map_uv[(y4 * 4 + i) * stride + x4 * 4 + j] as usize];
                }
            }
        }
        let p = &mut self.frame.planes[plane];
        let stride = p.stride;
        for i in 0..h {
            p.data[(start_y + i) * stride + start_x..(start_y + i) * stride + start_x + w].copy_from_slice(&out[i * w..i * w + w]);
        }
    }

    fn intra_segment_id(&mut self, sd: &mut SymbolDecoder) {
        if self.fh.segmentation_enabled {
            self.read_segment_id(sd);
        } else {
            self.segment_id = 0;
        }
        self.lossless = self.fh.lossless[self.segment_id];
    }

    /// seg_feature_active (5.11.14) for the current block's segment.
    pub(super) fn seg_feature_active(&self, feature: usize) -> bool {
        self.fh.segmentation_enabled && self.fh.feature_enabled[self.segment_id][feature]
    }

    /// get_segment_id (5.11.21): the smallest predicted id under the block.
    fn get_segment_id(&self) -> usize {
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as usize;
        let x_mis = (self.mi_cols - self.mi_col).min(bw4);
        let y_mis = (self.mi_rows - self.mi_row).min(bh4);
        let mut seg = 7u8;
        for y in 0..y_mis {
            for x in 0..x_mis {
                seg = seg.min(self.prev_segment_ids[self.mi(self.mi_row + y, self.mi_col + x)]);
            }
        }
        seg as usize
    }

    /// inter_segment_id (5.11.19), before (pre_skip) and after the skip flag.
    pub(super) fn inter_segment_id(&mut self, sd: &mut SymbolDecoder, pre_skip: bool) {
        let fh = self.fh;
        if !fh.segmentation_enabled {
            self.segment_id = 0;
            return;
        }
        let predicted = self.get_segment_id();
        if !fh.segmentation_update_map {
            self.segment_id = predicted;
            return;
        }
        if pre_skip && !fh.seg_id_pre_skip {
            self.segment_id = 0;
            return;
        }
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as usize;
        if !pre_skip && self.skip {
            for i in 0..bw4 {
                self.above_seg_pred[self.mi_col + i] = 0;
            }
            for i in 0..bh4 {
                self.left_seg_pred[self.mi_row + i] = 0;
            }
            self.read_segment_id(sd);
            return;
        }
        if fh.segmentation_temporal_update {
            let ctx = (self.left_seg_pred[self.mi_row] + self.above_seg_pred[self.mi_col]) as usize;
            let pred_flag = sd.read_symbol(&mut self.cdf.segment_id_predicted[ctx]) as u8;
            if pred_flag == 1 {
                self.segment_id = predicted;
            } else {
                self.read_segment_id(sd);
            }
            for i in 0..bw4 {
                self.above_seg_pred[self.mi_col + i] = pred_flag;
            }
            for i in 0..bh4 {
                self.left_seg_pred[self.mi_row + i] = pred_flag;
            }
        } else {
            self.read_segment_id(sd);
        }
    }

    /// read_segment_id (5.11.9).
    fn read_segment_id(&mut self, sd: &mut SymbolDecoder) {
        {
            let (r, c) = (self.mi_row, self.mi_col);
            let prev_ul = if self.avail_u && self.avail_l { self.segment_ids[self.mi(r - 1, c - 1)] as i32 } else { -1 };
            let prev_u = if self.avail_u { self.segment_ids[self.mi(r - 1, c)] as i32 } else { -1 };
            let prev_l = if self.avail_l { self.segment_ids[self.mi(r, c - 1)] as i32 } else { -1 };
            let pred = if prev_u == -1 {
                if prev_l == -1 {
                    0
                } else {
                    prev_l
                }
            } else if prev_l == -1 || prev_ul == prev_u {
                prev_u
            } else {
                prev_l
            };
            if self.skip {
                self.segment_id = pred as usize;
            } else {
                let ctx = if prev_ul < 0 {
                    0
                } else if prev_ul == prev_u && prev_ul == prev_l {
                    2
                } else if prev_ul == prev_u || prev_ul == prev_l || prev_u == prev_l {
                    1
                } else {
                    0
                };
                let v = sd.read_symbol(&mut self.cdf.segment_id[ctx]) as i32;
                let max = self.fh.last_active_seg_id as i32 + 1;
                self.segment_id = neg_deinterleave(v, pred, max).clamp(0, max - 1) as usize;
            }
        }
    }

    fn read_cdef(&mut self, sd: &mut SymbolDecoder) {
        let fh = self.fh;
        if self.skip || fh.coded_lossless || !self.seq.enable_cdef || fh.allow_intrabc {
            return;
        }
        let r = self.mi_row & !15;
        let c = self.mi_col & !15;
        let idx = (r / 16) * self.cdef_stride + c / 16;
        if self.cdef_idx[idx] == -1 {
            let v = sd.read_literal(fh.cdef_bits) as i8;
            self.cdef_idx[idx] = v;
            let w4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
            let h4 = Num_4x4_Blocks_High[self.mi_size] as usize;
            let mut i = r;
            while i < r + h4 {
                let mut j = c;
                while j < c + w4 {
                    let k = (i / 16) * self.cdef_stride + j / 16;
                    if k < self.cdef_idx.len() && j / 16 < self.cdef_stride {
                        self.cdef_idx[k] = v;
                    }
                    j += 16;
                }
                i += 16;
            }
        }
    }

    fn read_delta_qindex(&mut self, sd: &mut SymbolDecoder) {
        let sb_size = if self.seq.use_128x128_superblock { BLOCK_128X128 } else { BLOCK_64X64 };
        if self.mi_size == sb_size && self.skip {
            return;
        }
        if self.read_deltas {
            let mut abs = sd.read_symbol(&mut self.cdf.delta_q) as i32;
            if abs == 3 {
                let rem = sd.read_literal(3) + 1;
                abs = sd.read_literal(rem) as i32 + (1 << rem) + 1;
            }
            if abs != 0 {
                let sign = sd.read_literal(1);
                let reduced = if sign == 1 { -abs } else { abs };
                self.current_q_index = (self.current_q_index + (reduced << self.fh.delta_q_res)).clamp(1, 255);
            }
        }
    }

    fn read_delta_lf(&mut self, sd: &mut SymbolDecoder) {
        let sb_size = if self.seq.use_128x128_superblock { BLOCK_128X128 } else { BLOCK_64X64 };
        if self.mi_size == sb_size && self.skip {
            return;
        }
        if self.read_deltas && self.fh.delta_lf_present {
            let count = if self.fh.delta_lf_multi { if self.num_planes > 1 { 4 } else { 2 } } else { 1 };
            for i in 0..count {
                let mut abs = if self.fh.delta_lf_multi {
                    sd.read_symbol(&mut self.cdf.delta_lf_multi[i]) as i32
                } else {
                    sd.read_symbol(&mut self.cdf.delta_lf) as i32
                };
                if abs == 3 {
                    let n = sd.read_literal(3) + 1;
                    abs = sd.read_literal(n) as i32 + (1 << n) + 1;
                }
                if abs != 0 {
                    let sign = sd.read_literal(1);
                    let reduced = if sign == 1 { -abs } else { abs };
                    self.delta_lf[i] = (self.delta_lf[i] + (reduced << self.fh.delta_lf_res)).clamp(-63, 63);
                }
            }
        }
    }

    fn read_cfl_alphas(&mut self, sd: &mut SymbolDecoder) {
        let signs = sd.read_symbol(&mut self.cdf.cfl_sign);
        let sign_u = (signs + 1) / 3;
        let sign_v = (signs + 1) % 3;
        if sign_u != 0 {
            let ctx = (sign_u - 1) * 3 + sign_v;
            let a = sd.read_symbol(&mut self.cdf.cfl_alpha[ctx]) as i32 + 1;
            self.cfl_alpha_u = if sign_u == 1 { -a } else { a };
        }
        if sign_v != 0 {
            let ctx = (sign_v - 1) * 3 + sign_u;
            let a = sd.read_symbol(&mut self.cdf.cfl_alpha[ctx]) as i32 + 1;
            self.cfl_alpha_v = if sign_v == 1 { -a } else { a };
        }
    }

    fn get_above_tx_width(&self, row: usize, col: usize) -> usize {
        if row == self.mi_row {
            if !self.avail_u {
                return 64;
            }
            let k = self.mi(row - 1, col);
            if self.skips[k] == 1 && self.is_inters[k] == 1 {
                return block_width(self.mi_sizes[k] as usize);
            }
        }
        Tx_Width[self.inter_tx_sizes[self.mi(row - 1, col)] as usize] as usize
    }
    fn get_left_tx_height(&self, row: usize, col: usize) -> usize {
        if col == self.mi_col {
            if !self.avail_l {
                return 64;
            }
            let k = self.mi(row, col - 1);
            if self.skips[k] == 1 && self.is_inters[k] == 1 {
                return block_height(self.mi_sizes[k] as usize);
            }
        }
        Tx_Height[self.inter_tx_sizes[self.mi(row, col - 1)] as usize] as usize
    }

    /// read_var_tx_size (5.11.17): the transform size tree of an inter block.
    fn read_var_tx_size(&mut self, sd: &mut SymbolDecoder, row: usize, col: usize, tx_sz: usize, depth: usize) {
        if row >= self.mi_rows || col >= self.mi_cols {
            return;
        }
        let split = if tx_sz == TX_4X4 || depth == MAX_VARTX_DEPTH as usize {
            false
        } else {
            let above = (self.get_above_tx_width(row, col) < Tx_Width[tx_sz] as usize) as usize;
            let left = (self.get_left_tx_height(row, col) < Tx_Height[tx_sz] as usize) as usize;
            let size = block_width(self.mi_size).max(block_height(self.mi_size)).min(64);
            let max_tx_sz = find_tx_size(size, size);
            let sqr_up = Tx_Size_Sqr_Up[tx_sz] as usize;
            let ctx = (sqr_up != max_tx_sz) as usize * 3 + (TX_SIZES - 1 - max_tx_sz) * 6 + above + left;
            sd.read_symbol(&mut self.cdf.txfm_split[ctx]) == 1
        };
        let w4 = (Tx_Width[tx_sz] / 4) as usize;
        let h4 = (Tx_Height[tx_sz] / 4) as usize;
        if split {
            let sub = Split_Tx_Size[tx_sz] as usize;
            let step_w = (Tx_Width[sub] / 4) as usize;
            let step_h = (Tx_Height[sub] / 4) as usize;
            let mut i = 0;
            while i < h4 {
                let mut j = 0;
                while j < w4 {
                    self.read_var_tx_size(sd, row + i, col + j, sub, depth + 1);
                    j += step_w;
                }
                i += step_h;
            }
        } else {
            for i in 0..h4 {
                for j in 0..w4 {
                    if row + i < self.mi_rows && col + j < self.mi_cols {
                        let k = self.mi(row + i, col + j);
                        self.inter_tx_sizes[k] = tx_sz as u8;
                    }
                }
            }
            self.tx_size = tx_sz;
        }
    }

    fn read_block_tx_size(&mut self, sd: &mut SymbolDecoder) {
        let bw4 = Num_4x4_Blocks_Wide[self.mi_size] as usize;
        let bh4 = Num_4x4_Blocks_High[self.mi_size] as usize;
        if self.fh.tx_mode_select && self.mi_size > BLOCK_4X4 && self.is_inter && !self.skip && !self.lossless {
            let max_tx = Max_Tx_Size_Rect[self.mi_size] as usize;
            let tw4 = (Tx_Width[max_tx] / 4) as usize;
            let th4 = (Tx_Height[max_tx] / 4) as usize;
            let mut row = self.mi_row;
            while row < self.mi_row + bh4 {
                let mut col = self.mi_col;
                while col < self.mi_col + bw4 {
                    self.read_var_tx_size(sd, row, col, max_tx, 0);
                    col += tw4;
                }
                row += th4;
            }
            return;
        }
        let allow_select = !self.skip || !self.is_inter;
        if self.lossless {
            self.tx_size = TX_4X4;
        } else {
            let max_rect = Max_Tx_Size_Rect[self.mi_size] as usize;
            let max_depth = Max_Tx_Depth[self.mi_size] as usize;
            self.tx_size = max_rect;
            if self.mi_size > BLOCK_4X4 && allow_select && self.fh.tx_mode_select {
                let max_w = Tx_Width[max_rect] as usize;
                let max_h = Tx_Height[max_rect] as usize;
                let above_w = if !self.avail_u {
                    0
                } else {
                    let k = self.mi(self.mi_row - 1, self.mi_col);
                    if self.is_inters[k] == 1 { block_width(self.mi_sizes[k] as usize) } else { self.get_above_tx_width(self.mi_row, self.mi_col) }
                };
                let left_h = if !self.avail_l {
                    0
                } else {
                    let k = self.mi(self.mi_row, self.mi_col - 1);
                    if self.is_inters[k] == 1 { block_height(self.mi_sizes[k] as usize) } else { self.get_left_tx_height(self.mi_row, self.mi_col) }
                };
                let ctx = (above_w >= max_w) as usize + (left_h >= max_h) as usize;
                let depth = match max_depth {
                    4 => sd.read_symbol(&mut self.cdf.tx_64x64[ctx]),
                    3 => sd.read_symbol(&mut self.cdf.tx_32x32[ctx]),
                    2 => sd.read_symbol(&mut self.cdf.tx_16x16[ctx]),
                    _ => sd.read_symbol(&mut self.cdf.tx_8x8[ctx]),
                };
                for _ in 0..depth {
                    self.tx_size = Split_Tx_Size[self.tx_size] as usize;
                }
            }
        }
        for row in self.mi_row..(self.mi_row + bh4).min(self.mi_rows) {
            for col in self.mi_col..(self.mi_col + bw4).min(self.mi_cols) {
                let i = self.mi(row, col);
                self.inter_tx_sizes[i] = self.tx_size as u8;
            }
        }
    }

    fn get_plane_residual_size(&self, subsize: usize, plane: usize) -> usize {
        let sx = if plane > 0 { self.sub_x } else { 0 };
        let sy = if plane > 0 { self.sub_y } else { 0 };
        Subsampled_Size[subsize][sx][sy] as usize
    }

    fn get_tx_size(&self, plane: usize, tx_sz: usize) -> usize {
        if plane == 0 {
            return tx_sz;
        }
        let uv_tx = Max_Tx_Size_Rect[self.get_plane_residual_size(self.mi_size, plane)] as usize;
        if Tx_Width[uv_tx] == 64 || Tx_Height[uv_tx] == 64 {
            if Tx_Width[uv_tx] == 16 {
                return TX_16X32;
            }
            if Tx_Height[uv_tx] == 16 {
                return TX_32X16;
            }
            return TX_32X32;
        }
        uv_tx
    }

    fn residual(&mut self, sd: &mut SymbolDecoder) -> DResult<()> {
        let width_chunks = (block_width(self.mi_size) >> 6).max(1);
        let height_chunks = (block_height(self.mi_size) >> 6).max(1);
        let mi_size_chunk = if width_chunks > 1 || height_chunks > 1 { BLOCK_64X64 } else { self.mi_size };
        for chunk_y in 0..height_chunks {
            for chunk_x in 0..width_chunks {
                for plane in 0..(1 + 2 * self.has_chroma as usize) {
                    let tx_sz = if self.lossless { TX_4X4 } else { self.get_tx_size(plane, self.tx_size) };
                    let step_x = (Tx_Width[tx_sz] >> 2) as usize;
                    let step_y = (Tx_Height[tx_sz] >> 2) as usize;
                    let plane_sz = self.get_plane_residual_size(mi_size_chunk, plane);
                    let num4x4w = Num_4x4_Blocks_Wide[plane_sz] as usize;
                    let num4x4h = Num_4x4_Blocks_High[plane_sz] as usize;
                    let sx = if plane > 0 { self.sub_x } else { 0 };
                    let sy = if plane > 0 { self.sub_y } else { 0 };
                    if self.is_inter && !self.lossless && plane == 0 {
                        let mi_row_chunk = self.mi_row + (chunk_y << 4);
                        let mi_col_chunk = self.mi_col + (chunk_x << 4);
                        self.transform_tree(sd, mi_col_chunk * 4, mi_row_chunk * 4, num4x4w * 4, num4x4h * 4)?;
                        continue;
                    }
                    let base_x = (self.mi_col >> sx) * 4;
                    let base_y = (self.mi_row >> sy) * 4;
                    let mut y = 0;
                    while y < num4x4h {
                        let mut x = 0;
                        while x < num4x4w {
                            self.transform_block(
                                sd,
                                plane,
                                base_x,
                                base_y,
                                tx_sz,
                                x + ((chunk_x << 4) >> sx),
                                y + ((chunk_y << 4) >> sy),
                            )?;
                            x += step_x;
                        }
                        y += step_y;
                    }
                }
            }
        }
        Ok(())
    }

    /// transform_tree (5.11.36): an inter block's luma transform blocks.
    fn transform_tree(&mut self, sd: &mut SymbolDecoder, start_x: usize, start_y: usize, w: usize, h: usize) -> DResult<()> {
        if start_x >= self.mi_cols * 4 || start_y >= self.mi_rows * 4 {
            return Ok(());
        }
        let luma_tx = self.inter_tx_sizes[self.mi(start_y >> 2, start_x >> 2)] as usize;
        let (lw, lh) = (Tx_Width[luma_tx] as usize, Tx_Height[luma_tx] as usize);
        if w <= lw && h <= lh {
            let tx_sz = find_tx_size(w, h);
            return self.transform_block(sd, 0, start_x, start_y, tx_sz, 0, 0);
        }
        if w > h {
            self.transform_tree(sd, start_x, start_y, w / 2, h)?;
            self.transform_tree(sd, start_x + w / 2, start_y, w / 2, h)
        } else if w < h {
            self.transform_tree(sd, start_x, start_y, w, h / 2)?;
            self.transform_tree(sd, start_x, start_y + h / 2, w, h / 2)
        } else {
            self.transform_tree(sd, start_x, start_y, w / 2, h / 2)?;
            self.transform_tree(sd, start_x + w / 2, start_y, w / 2, h / 2)?;
            self.transform_tree(sd, start_x, start_y + h / 2, w / 2, h / 2)?;
            self.transform_tree(sd, start_x + w / 2, start_y + h / 2, w / 2, h / 2)
        }
    }

    fn transform_block(&mut self, sd: &mut SymbolDecoder, plane: usize, base_x: usize, base_y: usize, tx_sz: usize, x: usize, y: usize) -> DResult<()> {
        let start_x = base_x + 4 * x;
        let start_y = base_y + 4 * y;
        let sx = if plane > 0 { self.sub_x } else { 0 };
        let sy = if plane > 0 { self.sub_y } else { 0 };
        let row = (start_y << sy) >> 2;
        let col = (start_x << sx) >> 2;
        let sb_mask = if self.seq.use_128x128_superblock { 31 } else { 15 };
        let sub_row = (row & sb_mask) as isize;
        let sub_col = (col & sb_mask) as isize;
        let step_x = (Tx_Width[tx_sz] >> 2) as isize;
        let step_y = (Tx_Height[tx_sz] >> 2) as isize;
        let max_x = (self.mi_cols * 4) >> sx;
        let max_y = (self.mi_rows * 4) >> sy;
        if start_x >= max_x || start_y >= max_y {
            return Ok(());
        }
        let mine = self.rebuilds();
        if !self.is_inter && mine {
        if (plane == 0 && self.palette_size_y > 0) || (plane != 0 && self.palette_size_uv > 0) {
            self.predict_palette(plane, start_x, start_y, x, y, tx_sz);
        } else {
        let is_cfl = plane > 0 && self.uv_mode == UV_CFL_PRED;
        let mode = if plane == 0 {
            self.y_mode
        } else if is_cfl {
            DC_PRED
        } else {
            self.uv_mode
        };
        let log2w = Tx_Width_Log2[tx_sz] as u32;
        let log2h = Tx_Height_Log2[tx_sz] as u32;
        let have_left = (if plane == 0 { self.avail_l } else { self.avail_l_chroma }) || x > 0;
        let have_above = (if plane == 0 { self.avail_u } else { self.avail_u_chroma }) || y > 0;
        let have_above_right = self.bd(plane, (sub_row >> sy) - 1, (sub_col >> sx) + step_x);
        let have_below_left = self.bd(plane, (sub_row >> sy) + step_y, (sub_col >> sx) - 1);
        let t = prof_on().then(std::time::Instant::now);
        self.predict_intra(plane, start_x, start_y, have_left, have_above, have_above_right, have_below_left, mode, log2w, log2h);
        prof_add(&PROF_PRED, t);
        if is_cfl {
            self.predict_chroma_from_luma(plane, start_x, start_y, tx_sz);
        }
        }
        }
        if !self.is_inter && plane == 0 {
            self.max_luma_w = start_x + step_x as usize * 4;
            self.max_luma_h = start_y + step_y as usize * 4;
        }
        if !self.skip {
            let eob = self.coeffs(sd, plane, start_x, start_y, tx_sz);
            if eob > 0 && mine {
                let t = prof_on().then(std::time::Instant::now);
                self.reconstruct(plane, start_x, start_y, tx_sz);
                prof_add(&PROF_RECON, t);
            }
        }
        for i in 0..step_y as usize {
            for j in 0..step_x as usize {
                let (rr, cc) = ((row >> sy) + i, (col >> sx) + j);
                if rr < self.mi_rows && cc < self.mi_cols {
                    let k = rr * self.mi_cols + cc;
                    self.lf_tx_sizes[plane][k] = tx_sz as u8;
                }
                let (by, bx) = ((sub_row >> sy) as usize + i + 1, (sub_col >> sx) as usize + j + 1);
                if by < 34 && bx < 34 {
                    self.block_decoded[plane][by][bx] = true;
                }
            }
        }
        Ok(())
    }

    // ----- transform type / coefficients ------------------------------------

    fn get_tx_set(&self, tx_sz: usize) -> usize {
        let sqr = Tx_Size_Sqr[tx_sz] as usize;
        let sqr_up = Tx_Size_Sqr_Up[tx_sz] as usize;
        if sqr_up > TX_32X32 {
            return TX_SET_DCTONLY;
        }
        if self.is_inter {
            return if self.fh.reduced_tx_set || sqr_up == TX_32X32 {
                3 // TX_SET_INTER_3
            } else if sqr == 2 {
                2 // TX_SET_INTER_2
            } else {
                1 // TX_SET_INTER_1
            };
        }
        if sqr_up == TX_32X32 {
            return TX_SET_DCTONLY;
        }
        if self.fh.reduced_tx_set || sqr == 2 {
            return TX_SET_INTRA_2;
        }
        TX_SET_INTRA_1
    }

    fn compute_tx_type(&self, plane: usize, tx_sz: usize, block_x: usize, block_y: usize) -> u8 {
        let sqr_up = Tx_Size_Sqr_Up[tx_sz] as usize;
        if self.lossless || sqr_up > TX_32X32 {
            return DCT_DCT;
        }
        let set = self.get_tx_set(tx_sz);
        if plane == 0 {
            return self.tx_types[block_y * self.mi_cols + block_x];
        }
        if self.is_inter {
            let x4 = self.mi_col.max(block_x << self.sub_x);
            let y4 = self.mi_row.max(block_y << self.sub_y);
            let t = self.tx_types[y4 * self.mi_cols + x4];
            return if Tx_Type_In_Set_Inter[set][t as usize] == 0 { DCT_DCT } else { t };
        }
        let t = Mode_To_Txfm[self.uv_mode];
        if Tx_Type_In_Set_Intra[set][t as usize] == 0 {
            return DCT_DCT;
        }
        t
    }

    fn transform_type(&mut self, sd: &mut SymbolDecoder, x4: usize, y4: usize, tx_sz: usize) {
        let set = self.get_tx_set(tx_sz);
        let q = if self.fh.segmentation_enabled {
            let mut q = self.fh.base_q_idx as i32;
            if self.fh.feature_enabled[self.segment_id][0] {
                q = (q + self.fh.feature_data[self.segment_id][0]).clamp(0, 255);
            }
            q
        } else {
            self.fh.base_q_idx as i32
        };
        let tx_type = if set > 0 && q > 0 && self.is_inter {
            let sqr = Tx_Size_Sqr[tx_sz] as usize;
            match set {
                1 => Tx_Type_Inter_Inv_Set1[sd.read_symbol(&mut self.cdf.inter_tx_type_set1[sqr])],
                2 => Tx_Type_Inter_Inv_Set2[sd.read_symbol(&mut self.cdf.inter_tx_type_set2)],
                _ => Tx_Type_Inter_Inv_Set3[sd.read_symbol(&mut self.cdf.inter_tx_type_set3[sqr])],
            }
        } else if set > 0 && q > 0 {
            let intra_dir = if self.use_filter_intra { Filter_Intra_Mode_To_Intra_Dir[self.filter_intra_mode] as usize } else { self.y_mode };
            let sqr = Tx_Size_Sqr[tx_sz] as usize;
            if set == TX_SET_INTRA_1 {
                let v = sd.read_symbol(&mut self.cdf.intra_tx_type_set1[sqr][intra_dir]);
                Tx_Type_Intra_Inv_Set1[v]
            } else {
                let v = sd.read_symbol(&mut self.cdf.intra_tx_type_set2[sqr][intra_dir]);
                Tx_Type_Intra_Inv_Set2[v]
            }
        } else {
            DCT_DCT
        };
        for i in 0..(Tx_Width[tx_sz] >> 2) as usize {
            for j in 0..(Tx_Height[tx_sz] >> 2) as usize {
                if y4 + j < self.mi_rows && x4 + i < self.mi_cols {
                    self.tx_types[(y4 + j) * self.mi_cols + x4 + i] = tx_type;
                }
            }
        }
    }

    fn get_coeff_base_ctx(&self, tx_sz: usize, pos: usize, c: usize, is_eob: bool) -> usize {
        let adj = Adjusted_Tx_Size[tx_sz] as usize;
        let bwl = Tx_Width_Log2[adj] as usize;
        let width = 1usize << bwl;
        let height = Tx_Height[adj] as usize;
        if is_eob {
            if c == 0 {
                return 42 - 4;
            }
            if c <= (height << bwl) / 8 {
                return 42 - 3;
            }
            if c <= (height << bwl) / 4 {
                return 42 - 2;
            }
            return 42 - 1;
        }
        let tx_class = get_tx_class(self.plane_tx_type);
        let row = pos >> bwl;
        let col = pos - (row << bwl);
        let mut mag = 0i32;
        for idx in 0..5 {
            let rr = row + Sig_Ref_Diff_Offset[tx_class][idx][0] as usize;
            let cc = col + Sig_Ref_Diff_Offset[tx_class][idx][1] as usize;
            if rr < height && cc < width {
                mag += self.quant[(rr << bwl) + cc].abs().min(3);
            }
        }
        let ctx = ((mag + 1) >> 1).min(4) as usize;
        if tx_class == 0 {
            if row == 0 && col == 0 {
                return 0;
            }
            return ctx + Coeff_Base_Ctx_Offset[tx_sz][row.min(4)][col.min(4)] as usize;
        }
        let idx = if tx_class == 2 { row } else { col };
        ctx + Coeff_Base_Pos_Ctx_Offset[idx.min(2)] as usize
    }

    /// A transform block's coefficients (into `quant`) and type; returns the
    /// end of block. A split frame's rebuilding side gets them from the record.
    fn coeffs(&mut self, sd: &mut SymbolDecoder, plane: usize, start_x: usize, start_y: usize, tx_sz: usize) -> usize {
        let seg_eob = if tx_sz == TX_16X64 || tx_sz == TX_64X16 { 512 } else { (Tx_Width[tx_sz] as usize * Tx_Height[tx_sz] as usize).min(1024) };
        if sd.playing() {
            let t = sd.tape.as_deref_mut().expect("playing");
            let eob = t.next() as usize;
            self.plane_tx_type = t.next() as u8;
            let n = t.next();
            if !(self.pixels && self.owns_sb_row((self.mi_row - self.mi_row_start) / if self.seq.use_128x128_superblock { 32 } else { 16 })) {
                for _ in 0..2 * n {
                    t.next();
                }
                return eob;
            }
            self.quant[..seg_eob].iter_mut().for_each(|v| *v = 0);
            for _ in 0..n {
                let i = t.next() as usize;
                let v = t.next() as i32;
                if let Some(q) = self.quant.get_mut(i) {
                    *q = v;
                }
            }
            return eob;
        }
        // (Its symbols stay off the record: the results go on it instead.)
        let tape = sd.tape.take();
        let eob = self.read_coeffs(sd, plane, start_x, start_y, tx_sz);
        sd.tape = tape;
        if let Some(t) = sd.tape.as_deref_mut() {
            t.push(eob as u32);
            t.push(self.plane_tx_type as u32);
            let nz = self.quant[..seg_eob].iter().filter(|&&v| v != 0).count();
            t.push(nz as u32);
            for (i, &v) in self.quant[..seg_eob].iter().enumerate() {
                if v != 0 {
                    t.push(i as u32);
                    t.push(v as u32);
                }
            }
        }
        eob
    }

    fn read_coeffs(&mut self, sd: &mut SymbolDecoder, plane: usize, start_x: usize, start_y: usize, tx_sz: usize) -> usize {
        let x4 = start_x >> 2;
        let y4 = start_y >> 2;
        let w4 = (Tx_Width[tx_sz] >> 2) as usize;
        let h4 = (Tx_Height[tx_sz] >> 2) as usize;
        let tx_sz_ctx = ((Tx_Size_Sqr[tx_sz] + Tx_Size_Sqr_Up[tx_sz] + 1) >> 1) as usize;
        let ptype = (plane > 0) as usize;
        let seg_eob = if tx_sz == TX_16X64 || tx_sz == TX_64X16 {
            512
        } else {
            (Tx_Width[tx_sz] as usize * Tx_Height[tx_sz] as usize).min(1024)
        };
        for c in 0..seg_eob {
            self.quant[c] = 0;
        }
        let mut eob = 0usize;
        let mut cul_level = 0u32;
        let mut dc_category = 0u8;

        // all_zero context
        let mut max_x4 = self.mi_cols;
        let mut max_y4 = self.mi_rows;
        if plane > 0 {
            max_x4 >>= self.sub_x;
            max_y4 >>= self.sub_y;
        }
        let w = Tx_Width[tx_sz] as usize;
        let h = Tx_Height[tx_sz] as usize;
        let ctx = {
            let bsize = self.get_plane_residual_size(self.mi_size, plane);
            let bw = block_width(bsize);
            let bh = block_height(bsize);
            if plane == 0 {
                let mut top = 0u8;
                let mut left = 0u8;
                for k in 0..w4 {
                    if x4 + k < max_x4 {
                        top = top.max(self.above_level[plane][x4 + k]);
                    }
                }
                for k in 0..h4 {
                    if y4 + k < max_y4 {
                        left = left.max(self.left_level[plane][y4 + k]);
                    }
                }
                if bw == w && bh == h {
                    0
                } else if top == 0 && left == 0 {
                    1
                } else if top == 0 || left == 0 {
                    2 + (top.max(left) > 3) as usize
                } else if top.max(left) <= 3 {
                    4
                } else if top.min(left) <= 3 {
                    5
                } else {
                    6
                }
            } else {
                let mut above = 0u8;
                let mut left = 0u8;
                for i in 0..w4 {
                    if x4 + i < max_x4 {
                        above |= self.above_level[plane][x4 + i] | self.above_dc[plane][x4 + i];
                    }
                }
                for i in 0..h4 {
                    if y4 + i < max_y4 {
                        left |= self.left_level[plane][y4 + i] | self.left_dc[plane][y4 + i];
                    }
                }
                let mut ctx = (above != 0) as usize + (left != 0) as usize;
                ctx += 7;
                if bw * bh > w * h {
                    ctx += 3;
                }
                ctx
            }
        };
        let all_zero = sd.read_symbol(&mut self.cdf.txb_skip[tx_sz_ctx][ctx]) == 1;
        if all_zero {
            if plane == 0 {
                for i in 0..w4 {
                    for j in 0..h4 {
                        if y4 + j < self.mi_rows && x4 + i < self.mi_cols {
                            self.tx_types[(y4 + j) * self.mi_cols + x4 + i] = DCT_DCT;
                        }
                    }
                }
            }
        } else {
            if plane == 0 {
                self.transform_type(sd, x4, y4, tx_sz);
            }
            self.plane_tx_type = self.compute_tx_type(plane, tx_sz, x4, y4);
            let scan = scan_for(tx_sz, self.plane_tx_type);
            let eob_multisize = (Tx_Width_Log2[tx_sz] as usize).min(5) + (Tx_Height_Log2[tx_sz] as usize).min(5) - 4;
            let eob_ctx = if get_tx_class(self.plane_tx_type) == 0 { 0 } else { 1 };
            let eob_pt = 1 + match eob_multisize {
                0 => sd.read_symbol(&mut self.cdf.eob_pt_16[ptype][eob_ctx]),
                1 => sd.read_symbol(&mut self.cdf.eob_pt_32[ptype][eob_ctx]),
                2 => sd.read_symbol(&mut self.cdf.eob_pt_64[ptype][eob_ctx]),
                3 => sd.read_symbol(&mut self.cdf.eob_pt_128[ptype][eob_ctx]),
                4 => sd.read_symbol(&mut self.cdf.eob_pt_256[ptype][eob_ctx]),
                5 => sd.read_symbol(&mut self.cdf.eob_pt_512[ptype]),
                _ => sd.read_symbol(&mut self.cdf.eob_pt_1024[ptype]),
            };
            eob = if eob_pt < 2 { eob_pt } else { (1 << (eob_pt - 2)) + 1 };
            let eob_shift = eob_pt as i32 - 3;
            if eob_shift >= 0 {
                let extra = sd.read_symbol(&mut self.cdf.eob_extra[tx_sz_ctx][ptype][eob_pt - 3]);
                if extra == 1 {
                    eob += 1 << eob_shift;
                }
                let top = (eob_pt as i32 - 2).max(0);
                for i in 1..top {
                    let shift = top - 1 - i;
                    if sd.read_literal(1) == 1 {
                        eob += 1 << shift;
                    }
                }
            }
            // The levels so far (at most 15), in a map with 4 zero rows and
            // columns past the block: the context neighbours need no checks.
            let adj = Adjusted_Tx_Size[tx_sz] as usize;
            let bwl = Tx_Width_Log2[adj] as usize;
            let (width, height) = (1usize << bwl, Tx_Height[adj] as usize);
            let stride = width + 4;
            let tx_class = get_tx_class(self.plane_tx_type);
            let sig: [usize; 5] = std::array::from_fn(|k| Sig_Ref_Diff_Offset[tx_class][k][0] as usize * stride + Sig_Ref_Diff_Offset[tx_class][k][1] as usize);
            let magr: [usize; 3] = std::array::from_fn(|k| Mag_Ref_Offset_With_Tx_Class[tx_class][k][0] as usize * stride + Mag_Ref_Offset_With_Tx_Class[tx_class][k][1] as usize);
            let mut lv = std::mem::take(&mut self.levels);
            lv.clear();
            lv.resize((height + 4) * stride, 0);
            for c in (0..eob).rev() {
                let pos = scan[c] as usize;
                let (row, col) = (pos >> bwl, pos & (width - 1));
                let at = row * stride + col;
                let mut level = if c == eob - 1 {
                    // SIG_COEF_CONTEXTS - 4 .. SIG_COEF_CONTEXTS - 1  ->  0..3
                    let ctx = self.get_coeff_base_ctx(tx_sz, pos, c, true) + 4 - 42;
                    sd.read_symbol(&mut self.cdf.coeff_base_eob[tx_sz_ctx][ptype][ctx]) as i32 + 1
                } else {
                    // get_coeff_base_ctx, from the level map.
                    let mag: u32 = sig.iter().map(|&o| lv[at + o].min(3) as u32).sum();
                    let m = ((mag + 1) >> 1).min(4) as usize;
                    let ctx = if tx_class == 0 {
                        if pos == 0 {
                            0
                        } else {
                            m + Coeff_Base_Ctx_Offset[tx_sz][row.min(4)][col.min(4)] as usize
                        }
                    } else {
                        m + Coeff_Base_Pos_Ctx_Offset[if tx_class == 2 { row } else { col }.min(2)] as usize
                    };
                    sd.read_symbol(&mut self.cdf.coeff_base[tx_sz_ctx][ptype][ctx]) as i32
                };
                if level > 2 {
                    // coeff_br context
                    let mag: i32 = magr.iter().map(|&o| lv[at + o] as i32).sum();
                    let mag = ((mag + 1) >> 1).min(6) as usize;
                    let ctx = if pos == 0 {
                        mag
                    } else if tx_class == 0 {
                        if row < 2 && col < 2 {
                            mag + 7
                        } else {
                            mag + 14
                        }
                    } else if tx_class == 1 {
                        if col == 0 {
                            mag + 7
                        } else {
                            mag + 14
                        }
                    } else if row == 0 {
                        mag + 7
                    } else {
                        mag + 14
                    };
                    let br_sz = tx_sz_ctx.min(TX_32X32);
                    for _ in 0..4 {
                        let br = sd.read_symbol(&mut self.cdf.coeff_br[br_sz][ptype][ctx]) as i32;
                        level += br;
                        if br < 3 {
                            break;
                        }
                    }
                }
                self.quant[pos] = level;
                lv[at] = level.min(15) as u8;
            }
            self.levels = lv;
            for c in 0..eob {
                let pos = scan[c] as usize;
                let sign = if self.quant[pos] != 0 {
                    if c == 0 {
                        // dc_sign context
                        let mut dc_sign = 0i32;
                        for k in 0..w4 {
                            if x4 + k < max_x4 {
                                match self.above_dc[plane][x4 + k] {
                                    1 => dc_sign -= 1,
                                    2 => dc_sign += 1,
                                    _ => {}
                                }
                            }
                        }
                        for k in 0..h4 {
                            if y4 + k < max_y4 {
                                match self.left_dc[plane][y4 + k] {
                                    1 => dc_sign -= 1,
                                    2 => dc_sign += 1,
                                    _ => {}
                                }
                            }
                        }
                        let ctx = if dc_sign < 0 {
                            1
                        } else if dc_sign > 0 {
                            2
                        } else {
                            0
                        };
                        sd.read_symbol(&mut self.cdf.dc_sign[ptype][ctx]) as i32
                    } else {
                        sd.read_literal(1) as i32
                    }
                } else {
                    0
                };
                if self.quant[pos] > 14 {
                    let mut length = 0;
                    loop {
                        length += 1;
                        if sd.read_literal(1) == 1 {
                            break;
                        }
                        if length > 32 {
                            break;
                        }
                    }
                    let mut x = 1i64;
                    for _ in (0..length - 1).rev() {
                        x = (x << 1) | sd.read_literal(1) as i64;
                    }
                    self.quant[pos] = (x + 14) as i32;
                }
                if pos == 0 && self.quant[pos] > 0 {
                    dc_category = if sign == 1 { 1 } else { 2 };
                }
                self.quant[pos] &= 0xFFFFF;
                cul_level += self.quant[pos] as u32;
                if sign == 1 {
                    self.quant[pos] = -self.quant[pos];
                }
            }
            cul_level = cul_level.min(63);
        }
        for i in 0..w4 {
            self.above_level[plane][x4 + i] = cul_level as u8;
            self.above_dc[plane][x4 + i] = dc_category;
        }
        for i in 0..h4 {
            self.left_level[plane][y4 + i] = cul_level as u8;
            self.left_dc[plane][y4 + i] = dc_category;
        }
        eob
    }

    // ----- reconstruction ------------------------------------------------------

    fn get_qindex(&self) -> i32 {
        let fh = self.fh;
        if fh.segmentation_enabled && fh.feature_enabled[self.segment_id][0] {
            let data = fh.feature_data[self.segment_id][0];
            let mut q = fh.base_q_idx as i32 + data;
            if fh.delta_q_present {
                q = self.current_q_index + data;
            }
            return q.clamp(0, 255);
        }
        if fh.delta_q_present {
            return self.current_q_index;
        }
        fh.base_q_idx as i32
    }

    fn reconstruct(&mut self, plane: usize, x: usize, y: usize, tx_sz: usize) {
        let fh = self.fh;
        let bd_idx = ((self.bit_depth - 8) >> 1) as usize;
        let qidx = self.get_qindex();
        let (dc_delta, ac_delta) = match plane {
            0 => (fh.delta_q_y_dc, 0),
            1 => (fh.delta_q_u_dc, fh.delta_q_u_ac),
            _ => (fh.delta_q_v_dc, fh.delta_q_v_ac),
        };
        let dc_q = Dc_Qlookup[bd_idx][(qidx + dc_delta).clamp(0, 255) as usize] as i64;
        let ac_q = Ac_Qlookup[bd_idx][(qidx + ac_delta).clamp(0, 255) as usize] as i64;
        let dq_denom: i64 = match tx_sz {
            3 | 9 | 10 | 17 | 18 => 2,
            4 | 11 | 12 => 4,
            _ => 1,
        };
        let log2w = Tx_Width_Log2[tx_sz] as u32;
        let log2h = Tx_Height_Log2[tx_sz] as u32;
        let (w, h) = (1usize << log2w, 1usize << log2h);
        let tw = w.min(32);
        let th = h.min(32);
        let t = self.plane_tx_type;
        let flip_ud = matches!(t, FLIPADST_DCT | FLIPADST_ADST | V_FLIPADST | FLIPADST_FLIPADST);
        let flip_lr = matches!(t, DCT_FLIPADST | ADST_FLIPADST | H_FLIPADST | FLIPADST_FLIPADST);
        let lim = 1i64 << (7 + self.bit_depth);
        if fh.using_qmatrix {
            // Quantizer matrices are not used by these streams.
        }
        // dq_denom is 1, 2 or 4 and divides a value >= 0: a shift, exactly.
        let dq_shift = dq_denom.trailing_zeros();
        for i in 0..th {
            let qrow = &self.quant[i * tw..i * tw + tw];
            let drow = &mut self.dequant[i * 64..i * 64 + tw];
            for (j, (d, qv)) in drow.iter_mut().zip(qrow).enumerate() {
                if *qv == 0 {
                    continue; // dequant is left at 0 after every block
                }
                let q = if i == 0 && j == 0 { dc_q } else { ac_q };
                let dq = *qv as i64 * q;
                let mag = (dq.abs() & 0xFF_FFFF) >> dq_shift;
                let dq2 = if dq < 0 { -mag } else { mag };
                *d = dq2.clamp(-lim, lim - 1) as i32;
            }
        }
        let mut residual = std::mem::take(&mut self.residual);
        inverse_transform_2d(&self.dequant, &mut residual, tx_sz, t, self.lossless, self.bit_depth);
        // Leave the coefficient buffer clean for the next block (only the used region).
        for i in 0..th {
            for v in &mut self.dequant[i * 64..i * 64 + tw] {
                *v = 0;
            }
        }
        let maxv = (1i32 << self.bit_depth) - 1;
        let p = &mut self.frame.planes[plane];
        if !flip_lr && x + w <= p.width && y + h <= p.height {
            // Inside the plane: whole rows at a time (flipped vertically if asked).
            let stride = p.stride;
            for i in 0..h {
                let yy = if flip_ud { h - i - 1 } else { i };
                let row = &mut p.data[(y + yy) * stride + x..(y + yy) * stride + x + w];
                for (d, r) in row.iter_mut().zip(&residual[i * 64..i * 64 + w]) {
                    *d = (*d as i32 + *r).clamp(0, maxv) as u16;
                }
            }
            self.residual = residual;
            return;
        }
        for i in 0..h {
            for j in 0..w {
                let xx = if flip_lr { w - j - 1 } else { j };
                let yy = if flip_ud { h - i - 1 } else { i };
                let (px, py) = (x + xx, y + yy);
                if px < p.width && py < p.height {
                    let v = p.at(px, py) as i32 + residual[i * 64 + j];
                    p.set(px, py, v.clamp(0, maxv) as u16);
                }
            }
        }
        self.residual = residual;
    }

    // ----- intra prediction (7.11.2) ---------------------------------------------

    /// get_filter_type (7.11.2.8): whether a neighbouring block above or left
    /// uses a smooth mode (then the edges get the other filter strengths).
    fn edge_filter_type(&self, plane: usize) -> bool {
        let smooth = |m: u8| m as usize == SMOOTH_PRED || m as usize == SMOOTH_V_PRED || m as usize == SMOOTH_H_PRED;
        let is_smooth = |r: usize, c: usize| -> bool {
            let i = self.mi(r, c);
            if plane == 0 {
                smooth(self.y_modes[i])
            } else {
                self.ref_frames[i][0] <= INTRA_FRAME as i8 && smooth(self.uv_modes[i])
            }
        };
        let (row, col) = (self.mi_row, self.mi_col);
        let (ssx, ssy) = (self.sub_x != 0, self.sub_y != 0);
        let mut above = false;
        let mut left = false;
        if if plane == 0 { self.avail_u } else { self.avail_u_chroma } {
            let mut r = row - 1;
            let mut c = col;
            if plane > 0 {
                if ssx && col & 1 == 0 {
                    c += 1;
                }
                if ssy && row & 1 == 1 {
                    r -= 1;
                }
            }
            above = is_smooth(r, c);
        }
        if if plane == 0 { self.avail_l } else { self.avail_l_chroma } {
            let mut r = row;
            let mut c = col - 1;
            if plane > 0 {
                if ssx && col & 1 == 1 {
                    c -= 1;
                }
                if ssy && row & 1 == 0 {
                    r += 1;
                }
            }
            left = is_smooth(r, c);
        }
        above || left
    }

    fn predict_intra(
        &mut self, plane: usize, x: usize, y: usize, have_left: bool, have_above: bool, have_above_right: bool,
        have_below_left: bool, mode: usize, log2w: u32, log2h: u32,
    ) {
        let w = 1usize << log2w;
        let h = 1usize << log2h;
        let sx = if plane > 0 { self.sub_x } else { 0 };
        let sy = if plane > 0 { self.sub_y } else { 0 };
        let max_x = ((self.mi_cols * 4) >> sx) as isize - 1;
        let max_y = ((self.mi_rows * 4) >> sy) as isize - 1;
        let bd = self.bit_depth;
        let p = &self.frame.planes[plane];
        const OFF: usize = 16;
        let mut above = [0i32; 64 + 64 + 32];
        let mut left = [0i32; 64 + 64 + 32];
        let n = w + h;
        let (xi, yi) = (x as isize, y as isize);
        let get = |xx: isize, yy: isize| p.at(xx as usize, yy as usize) as i32;
        if !have_above && have_left {
            let v = get(xi - 1, yi);
            for i in 0..n {
                above[OFF + i] = v;
            }
        } else if !have_above && !have_left {
            for i in 0..n {
                above[OFF + i] = (1 << (bd - 1)) - 1;
            }
        } else {
            let lim = max_x.min(xi + if have_above_right { 2 * w as isize } else { w as isize } - 1);
            for i in 0..n {
                above[OFF + i] = get(lim.min(xi + i as isize), yi - 1);
            }
        }
        if !have_left && have_above {
            let v = get(xi, yi - 1);
            for i in 0..n {
                left[OFF + i] = v;
            }
        } else if !have_left && !have_above {
            for i in 0..n {
                left[OFF + i] = (1 << (bd - 1)) + 1;
            }
        } else {
            let lim = max_y.min(yi + if have_below_left { 2 * h as isize } else { h as isize } - 1);
            for i in 0..n {
                left[OFF + i] = get(xi - 1, lim.min(yi + i as isize));
            }
        }
        let corner = if have_above && have_left {
            get(xi - 1, yi - 1)
        } else if have_above {
            get(xi, yi - 1)
        } else if have_left {
            get(xi - 1, yi)
        } else {
            1 << (bd - 1)
        };
        above[OFF - 1] = corner;
        left[OFF - 1] = corner;
        let maxv = (1i32 << bd) - 1;
        // Intra edge filter and upsampling (7.11.2.4 step 3): directional modes only.
        let (mut up_a, mut up_l) = (0u32, 0u32);
        let directional = is_directional(mode) && !(plane == 0 && self.use_filter_intra);
        if directional && self.seq.enable_intra_edge_filter {
            let angle_delta = if plane == 0 { self.angle_delta_y } else { self.angle_delta_uv };
            let p_angle = Mode_To_Angle[mode] as i32 + angle_delta * 3;
            let filter_type = self.edge_filter_type(plane) as u32;
            if p_angle != 90 && p_angle != 180 {
                if p_angle > 90 && p_angle < 180 && w + h >= 24 {
                    // 7.11.2.7 filter corner
                    let s = left[OFF] * 5 + above[OFF - 1] * 6 + above[OFF] * 5;
                    let v = (s + 8) >> 4;
                    above[OFF - 1] = v;
                    left[OFF - 1] = v;
                }
                if have_above {
                    let strength = edge_filter_strength(w, h, filter_type, p_angle - 90);
                    let num_px = w.min((max_x - xi + 1).max(0) as usize) + if p_angle < 90 { h } else { 0 } + 1;
                    edge_filter(&mut above, OFF, num_px, strength);
                }
                if have_left {
                    let strength = edge_filter_strength(w, h, filter_type, p_angle - 180);
                    let num_px = h.min((max_y - yi + 1).max(0) as usize) + if p_angle > 180 { w } else { 0 } + 1;
                    edge_filter(&mut left, OFF, num_px, strength);
                }
            }
            if use_edge_upsample(w, h, filter_type, p_angle - 90) {
                let num_px = w + if p_angle < 90 { h } else { 0 };
                edge_upsample(&mut above, OFF, num_px, bd);
                up_a = 1;
            }
            if use_edge_upsample(w, h, filter_type, p_angle - 180) {
                let num_px = h + if p_angle > 180 { w } else { 0 };
                edge_upsample(&mut left, OFF, num_px, bd);
                up_l = 1;
            }
        }
        let a = |i: isize| above[(OFF as isize + i) as usize] as i64;
        let l = |i: isize| left[(OFF as isize + i) as usize] as i64;

        let mut pred = std::mem::take(&mut self.pred_buf);
        pred.clear();
        pred.resize(w * h, 0);
        if plane == 0 && self.use_filter_intra {
            // Recursive (filter) intra prediction 7.11.2.3
            let w4 = w >> 2;
            let h2 = h >> 1;
            for i2 in 0..h2 {
                for j4 in 0..w4 {
                    let mut pp = [0i64; 7];
                    for (i, pv) in pp.iter_mut().enumerate() {
                        *pv = if i < 5 {
                            if i2 == 0 {
                                a(((j4 << 2) + i) as isize - 1)
                            } else if j4 == 0 && i == 0 {
                                l(((i2 << 1) - 1) as isize)
                            } else {
                                pred[((i2 << 1) - 1) * w + (j4 << 2) + i - 1] as i64
                            }
                        } else if j4 == 0 {
                            l(((i2 << 1) + i - 5) as isize)
                        } else {
                            pred[((i2 << 1) + i - 5) * w + (j4 << 2) - 1] as i64
                        };
                    }
                    for i1 in 0..2 {
                        for j1 in 0..4 {
                            let mut pr = 0i64;
                            for i in 0..7 {
                                pr += Intra_Filter_Taps[self.filter_intra_mode][(i1 << 2) + j1][i] as i64 * pp[i];
                            }
                            pred[((i2 << 1) + i1) * w + (j4 << 2) + j1] = (round2signed(pr, 4) as i32).clamp(0, maxv);
                        }
                    }
                }
            }
        } else if is_directional(mode) {
            let angle_delta = if plane == 0 { self.angle_delta_y } else { self.angle_delta_uv };
            let p_angle = Mode_To_Angle[mode] as i32 + angle_delta * 3;
            if p_angle < 90 {
                let dx = Dr_Intra_Derivative[p_angle as usize] as i64;
                let max_base_x = ((w + h - 1) << up_a) as i64;
                for i in 0..h {
                    for j in 0..w {
                        let idx = (i as i64 + 1) * dx;
                        let base = (idx >> (6 - up_a)) + ((j as i64) << up_a);
                        let shift = ((idx << up_a) >> 1) & 0x1F;
                        pred[i * w + j] = if base < max_base_x {
                            round2(a(base as isize) * (32 - shift) + a(base as isize + 1) * shift, 5) as i32
                        } else {
                            a(max_base_x as isize) as i32
                        };
                    }
                }
            } else if p_angle > 90 && p_angle < 180 {
                let dx = Dr_Intra_Derivative[(180 - p_angle) as usize] as i64;
                let dy = Dr_Intra_Derivative[(p_angle - 90) as usize] as i64;
                for i in 0..h {
                    for j in 0..w {
                        let idx = ((j as i64) << 6) - (i as i64 + 1) * dx;
                        let base = idx >> (6 - up_a);
                        if base >= -(1 << up_a) {
                            let shift = ((idx << up_a) >> 1) & 0x1F;
                            pred[i * w + j] = round2(a(base as isize) * (32 - shift) + a(base as isize + 1) * shift, 5) as i32;
                        } else {
                            let idx = ((i as i64) << 6) - (j as i64 + 1) * dy;
                            let base = idx >> (6 - up_l);
                            let shift = ((idx << up_l) >> 1) & 0x1F;
                            pred[i * w + j] = round2(l(base as isize) * (32 - shift) + l(base as isize + 1) * shift, 5) as i32;
                        }
                    }
                }
            } else if p_angle > 180 {
                let dy = Dr_Intra_Derivative[(270 - p_angle) as usize] as i64;
                for i in 0..h {
                    for j in 0..w {
                        let idx = (j as i64 + 1) * dy;
                        let base = (idx >> (6 - up_l)) + ((i as i64) << up_l);
                        let shift = ((idx << up_l) >> 1) & 0x1F;
                        pred[i * w + j] = round2(l(base as isize) * (32 - shift) + l(base as isize + 1) * shift, 5) as i32;
                    }
                }
            } else if p_angle == 90 {
                for i in 0..h {
                    for j in 0..w {
                        pred[i * w + j] = a(j as isize) as i32;
                    }
                }
            } else {
                for i in 0..h {
                    for j in 0..w {
                        pred[i * w + j] = l(i as isize) as i32;
                    }
                }
            }
        } else if mode == SMOOTH_PRED || mode == SMOOTH_V_PRED || mode == SMOOTH_H_PRED {
            let weights = |log2: u32| -> &'static [u8] {
                match log2 {
                    2 => &Sm_Weights_Tx_4x4,
                    3 => &Sm_Weights_Tx_8x8,
                    4 => &Sm_Weights_Tx_16x16,
                    5 => &Sm_Weights_Tx_32x32,
                    _ => &Sm_Weights_Tx_64x64,
                }
            };
            let wx = weights(log2w);
            let wy = weights(log2h);
            for i in 0..h {
                for j in 0..w {
                    pred[i * w + j] = match mode {
                        SMOOTH_PRED => {
                            let s = wy[i] as i64 * a(j as isize)
                                + (256 - wy[i] as i64) * l(h as isize - 1)
                                + wx[j] as i64 * l(i as isize)
                                + (256 - wx[j] as i64) * a(w as isize - 1);
                            round2(s, 9) as i32
                        }
                        SMOOTH_V_PRED => {
                            let s = wy[i] as i64 * a(j as isize) + (256 - wy[i] as i64) * l(h as isize - 1);
                            round2(s, 8) as i32
                        }
                        _ => {
                            let s = wx[j] as i64 * l(i as isize) + (256 - wx[j] as i64) * a(w as isize - 1);
                            round2(s, 8) as i32
                        }
                    };
                }
            }
        } else if mode == DC_PRED {
            let v = if have_left && have_above {
                let mut sum = 0i64;
                for k in 0..h {
                    sum += l(k as isize);
                }
                for k in 0..w {
                    sum += a(k as isize);
                }
                sum += ((w + h) >> 1) as i64;
                (sum / (w + h) as i64) as i32
            } else if have_left {
                let mut sum = 0i64;
                for k in 0..h {
                    sum += l(k as isize);
                }
                (((sum + (h >> 1) as i64) >> log2h) as i32).clamp(0, maxv)
            } else if have_above {
                let mut sum = 0i64;
                for k in 0..w {
                    sum += a(k as isize);
                }
                (((sum + (w >> 1) as i64) >> log2w) as i32).clamp(0, maxv)
            } else {
                1 << (bd - 1)
            };
            pred.iter_mut().for_each(|p| *p = v);
        } else {
            // PAETH
            for i in 0..h {
                for j in 0..w {
                    let base = a(j as isize) + l(i as isize) - a(-1);
                    let p_left = (base - l(i as isize)).abs();
                    let p_top = (base - a(j as isize)).abs();
                    let p_top_left = (base - a(-1)).abs();
                    pred[i * w + j] = if p_left <= p_top && p_left <= p_top_left {
                        l(i as isize)
                    } else if p_top <= p_top_left {
                        a(j as isize)
                    } else {
                        a(-1)
                    } as i32;
                }
            }
        }
        let p = &mut self.frame.planes[plane];
        for i in 0..h.min(p.height.saturating_sub(y)) {
            let row = &mut p.data[(y + i) * p.stride + x..];
            let n = w.min(p.width.saturating_sub(x));
            for j in 0..n {
                row[j] = pred[i * w + j] as u16;
            }
        }
        self.pred_buf = pred;
    }

    fn predict_chroma_from_luma(&mut self, plane: usize, start_x: usize, start_y: usize, tx_sz: usize) {
        let w = Tx_Width[tx_sz] as usize;
        let h = Tx_Height[tx_sz] as usize;
        let (sx, sy) = (self.sub_x, self.sub_y);
        let alpha = if plane == 1 { self.cfl_alpha_u } else { self.cfl_alpha_v } as i64;
        let (ldata, lstride): (&[u16], usize) = (&self.frame.planes[0].data, self.frame.planes[0].stride);
        let mut lbuf = vec![0i64; w * h];
        let mut avg = 0i64;
        for i in 0..h {
            let ly = ((start_y + i) << sy).min(self.max_luma_h - (1 << sy));
            for j in 0..w {
                let lx = ((start_x + j) << sx).min(self.max_luma_w - (1 << sx));
                let mut t = 0i64;
                for dy in 0..=sy {
                    for dx in 0..=sx {
                        t += ldata[(ly + dy) * lstride + lx + dx] as i64;
                    }
                }
                let v = t << (3 - sx - sy);
                lbuf[i * w + j] = v;
                avg += v;
            }
        }
        let avg = round2(avg, (Tx_Width_Log2[tx_sz] + Tx_Height_Log2[tx_sz]) as u32);
        let maxv = (1i64 << self.bit_depth) - 1;
        let p = &mut self.frame.planes[plane];
        for i in 0..h {
            for j in 0..w {
                let dc = p.at(start_x + j, start_y + i) as i64;
                let scaled = round2signed(alpha * (lbuf[i * w + j] - avg), 6);
                p.set(start_x + j, start_y + i, (dc + scaled).clamp(0, maxv) as u16);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Post filters (7.14 loop filter, 7.15 CDEF) - multithreaded.
//
// Both filters are applied in bands on worker threads. Correctness relies on
// properties the specification guarantees:
//  * deblocking: within a pass, edges can be filtered in any order, and each
//    vertical edge only touches its own rows / each horizontal edge only its
//    own columns, so row bands (pass 0) and column bands (pass 1) are disjoint;
//  * CDEF reads only the deblocked frame and writes a separate output.

/// Raw plane pointer that can be shared by threads writing disjoint regions.
#[derive(Clone, Copy)]
struct PlanePtr {
    ptr: *mut u16,
    stride: isize,
}
// SAFETY: pointers into picture planes that outlive the worker threads; writers touch only disjoint samples ordered by progress.
unsafe impl Send for PlanePtr {}
// SAFETY: pointers into picture planes that outlive the worker threads; writers touch only disjoint samples ordered by progress.
unsafe impl Sync for PlanePtr {}

impl PlanePtr {
    #[inline]
    // SAFETY: indices are in-bounds for the plane stride/size; the buffer outlives this access.
    unsafe fn put(&self, x: isize, y: isize, v: i32) {
        *self.ptr.offset(y * self.stride + x) = v as u16;
    }
}

fn worker_count() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16)
}

/// Per-level filter parameters (limit, blimit, thresh) for lvl 0..=63.
fn lf_params(sharpness: i32) -> [(i32, i32, i32); 64] {
    let mut t = [(0, 0, 0); 64];
    let shift = if sharpness > 4 {
        2
    } else if sharpness > 0 {
        1
    } else {
        0
    };
    for (lvl, e) in t.iter_mut().enumerate() {
        let lvl = lvl as i32;
        let limit = if sharpness > 0 { (lvl >> shift).clamp(1, 9 - sharpness) } else { (lvl >> shift).max(1) };
        *e = (limit, 2 * (lvl + 2) + limit, lvl >> 4);
    }
    t
}

/// Everything an edge needs, gathered once per frame (read-only, shareable).
struct LfCtx<'a> {
    mi_rows: usize,
    mi_cols: usize,
    frame_w: usize,
    frame_h: usize,
    sub_x: usize,
    sub_y: usize,
    bit_depth: u32,
    mi_sizes: &'a [u8],
    /// skip && is_inter per mi.
    skip_tx: &'a [u8],
    lf_tx: &'a [Vec<u8>; 3],
    /// Filter level per (plane-pass index i = 0..3) per mi.
    lvl: [Vec<u8>; 4],
    params: [(i32, i32, i32); 64],
}

impl<'a> LfCtx<'a> {
    #[inline]
    fn edge(&self, p: PlanePtr, plane: usize, pass: usize, row: usize, col: usize) {
        let sx = if plane > 0 { self.sub_x } else { 0 };
        let sy = if plane > 0 { self.sub_y } else { 0 };
        let (dx, dy) = if pass == 0 { (1isize, 0isize) } else { (0, 1) };
        let x = col * 4;
        let y = row * 4;
        let row = row | sy;
        let col = col | sx;
        if x >= self.frame_w || y >= self.frame_h || (pass == 0 && x == 0) || (pass == 1 && y == 0) {
            return;
        }
        if row >= self.mi_rows || col >= self.mi_cols {
            return;
        }
        let xp = x >> sx;
        let yp = y >> sy;
        let prev_row = row - ((dy as usize) << sy);
        let prev_col = col - ((dx as usize) << sx);
        let tx = &self.lf_tx[plane];
        let tx_sz = tx[(row >> sy) * self.mi_cols + (col >> sx)] as usize;
        let is_tx_edge = if pass == 0 { xp.is_multiple_of(Tx_Width[tx_sz] as usize) } else { yp.is_multiple_of(Tx_Height[tx_sz] as usize) };
        if !is_tx_edge {
            return;
        }
        let k = row * self.mi_cols + col;
        if self.skip_tx[k] == 1 {
            // A skipped inter block: only its prediction block edges are filtered.
            let plane_size = Subsampled_Size[self.mi_sizes[k] as usize][sx][sy] as usize;
            let is_block_edge = if pass == 0 { xp.is_multiple_of(block_width(plane_size)) } else { yp.is_multiple_of(block_height(plane_size)) };
            if !is_block_edge {
                return;
            }
        }
        let prev_tx_sz = tx[(prev_row >> sy) * self.mi_cols + (prev_col >> sx)] as usize;
        let base_size = if pass == 0 {
            Tx_Width[prev_tx_sz].min(Tx_Width[tx_sz])
        } else {
            Tx_Height[prev_tx_sz].min(Tx_Height[tx_sz])
        } as usize;
        let filter_size = if plane == 0 { base_size.min(16) } else { base_size.min(8) };
        let li = if plane == 0 { pass } else { plane + 1 };
        let mut lvl = self.lvl[li][row * self.mi_cols + col];
        if lvl == 0 {
            lvl = self.lvl[li][prev_row * self.mi_cols + prev_col];
        }
        if lvl == 0 {
            return;
        }
        let (limit, blimit, thresh) = self.params[lvl as usize];
        for i in 0..4isize {
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                sample_filter(p, xp as isize + dy * i, yp as isize + dx * i, plane, limit, blimit, thresh, dx, dy, filter_size, self.bit_depth);
            }
        }
    }
}

#[inline]
// SAFETY: SIMD path only when the CPU feature is present; all loads/stores stay inside padded/checked buffers.
unsafe fn sample_filter(
    p: PlanePtr, x: isize, y: isize, plane: usize, limit: i32, blimit: i32, thresh: i32, dx: isize, dy: isize,
    filter_size: usize, bd: u32,
) {
    let step = dy * p.stride + dx;
    let base = p.ptr.offset(y * p.stride + x);
    let at = |k: isize| *base.offset(k * step) as i32;
    let q0 = at(0);
    let q1 = at(1);
    let p0 = at(-1);
    let p1 = at(-2);
    let sh = bd - 8;
    let (lb, bb) = (limit << sh, blimit << sh);
    if (p1 - p0).abs() > lb || (q1 - q0).abs() > lb || (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 > bb {
        return;
    }
    let filter_len = if filter_size == 4 {
        4
    } else if plane != 0 {
        6
    } else if filter_size == 8 {
        8
    } else {
        16
    };
    let (mut q2, mut q3, mut p2, mut p3) = (0, 0, 0, 0);
    if filter_len >= 6 {
        q2 = at(2);
        p2 = at(-3);
        if (p2 - p1).abs() > lb || (q2 - q1).abs() > lb {
            return;
        }
    }
    if filter_len >= 8 {
        q3 = at(3);
        p3 = at(-4);
        if (p3 - p2).abs() > lb || (q3 - q2).abs() > lb {
            return;
        }
    }
    let hev = (p1 - p0).abs() > (thresh << sh) || (q1 - q0).abs() > (thresh << sh);
    let t = 1 << sh;
    let mut flat = false;
    if filter_size >= 8 {
        let mut m = (p1 - p0).abs() > t || (q1 - q0).abs() > t || (p2 - p0).abs() > t || (q2 - q0).abs() > t;
        if filter_len >= 8 {
            m |= (p3 - p0).abs() > t || (q3 - q0).abs() > t;
        }
        flat = !m;
    }
    let put = |k: isize, v: i32| *base.offset(k * step) = v as u16;
    if filter_size == 4 || !flat {
        let lo = -(1i32 << (bd - 1));
        let hi = (1i32 << (bd - 1)) - 1;
        let c = |v: i32| v.clamp(lo, hi);
        let off = 0x80 << sh;
        let (ps1, ps0, qs0, qs1) = (p1 - off, p0 - off, q0 - off, q1 - off);
        let mut filter = if hev { c(ps1 - qs1) } else { 0 };
        filter = c(filter + 3 * (qs0 - ps0));
        let filter1 = c(filter + 4) >> 3;
        let filter2 = c(filter + 3) >> 3;
        put(0, c(qs0 - filter1) + off);
        put(-1, c(ps0 + filter2) + off);
        if !hev {
            let f = (filter1 + 1) >> 1;
            put(1, c(qs1 - f) + off);
            put(-2, c(ps1 + f) + off);
        }
        return;
    }
    let mut flat2 = false;
    if filter_size >= 16 {
        let (q4, q5, q6) = (at(4), at(5), at(6));
        let (p4, p5, p6) = (at(-5), at(-6), at(-7));
        flat2 = !((p6 - p0).abs() > t
            || (q6 - q0).abs() > t
            || (p5 - p0).abs() > t
            || (q5 - q0).abs() > t
            || (p4 - p0).abs() > t
            || (q4 - q0).abs() > t);
    }
    let log2 = if filter_size == 8 || !flat2 { 3 } else { 4 };
    let n: isize = if log2 == 4 {
        6
    } else if plane == 0 {
        3
    } else {
        2
    };
    let n2: isize = if log2 == 3 && plane == 0 { 0 } else { 1 };
    // The spec's sum over taps j = -n..=n of src[clamp(i + j)] (taps |j| <= n2
    // counted twice), as a running sum over the edge-extended samples: the
    // same integers, a few additions per sample instead of 2n + 1.
    // e[m] = src[clamp(m - 2n - 1, -(n + 1), n)], m = 0 ..= 4n + 1.
    let mut e = [0i32; 26];
    let len = (4 * n + 2) as usize;
    for (m, v) in e.iter_mut().enumerate().take(len) {
        *v = at((m as isize - 2 * n - 1).clamp(-(n + 1), n));
    }
    let mut f = [0i32; 12];
    // Window for i: e[i + n + 1 ..= i + 3n + 1] (i + j + 2n + 1, j = -n..=n).
    let mut win: i32 = e[1..=(2 * n + 1) as usize].iter().sum();
    for i in -n..n {
        let c = (i + 2 * n + 1) as usize; // index of src[i] in e
        let extra = if n2 == 0 { e[c] } else { e[c - 1] + e[c] + e[c + 1] };
        f[(i + n) as usize] = (win + extra + (1 << (log2 - 1))) >> log2;
        // Slide: drop i - n, add i + n + 1.
        win += e[c + n as usize + 1] - e[c - n as usize];
    }
    for i in -n..n {
        put(i, f[(i + n) as usize]);
    }
}

impl<'a> FrameDecoder<'a> {
    /// Filter level for a mi position (7.14.4 / 7.14.5), for intra frames.
    fn level(&self, k: usize, i: usize, pass: usize, plane: usize) -> u8 {
        let fh = self.fh;
        let segment = self.segment_ids[k] as usize;
        let delta_lf = if fh.delta_lf_multi {
            self.delta_lfs[k][if plane == 0 { pass } else { plane + 1 }] as i32
        } else {
            self.delta_lfs[k][0] as i32
        };
        let mut lvl = (delta_lf + fh.loop_filter_level[i] as i32).clamp(0, 63);
        let feature = 1 + i;
        if fh.segmentation_enabled && fh.feature_enabled[segment][feature] {
            lvl = (fh.feature_data[segment][feature] + lvl).clamp(0, 63);
        }
        if fh.loop_filter_delta_enabled {
            let n_shift = lvl >> 5;
            let rf = self.ref_frames[k][0];
            if rf <= 0 {
                lvl += fh.lf_ref_deltas[0] << n_shift;
            } else {
                let mode = self.y_modes[k] as i32;
                let mode_type = (mode >= NEARESTMV && mode != GLOBALMV && mode != GLOBAL_GLOBALMV) as usize;
                lvl += (fh.lf_ref_deltas[rf as usize] << n_shift) + (fh.lf_mode_deltas[mode_type] << n_shift);
            }
            lvl = lvl.clamp(0, 63);
        }
        lvl as u8
    }

    pub fn loop_filter(&mut self) {
        let fh = self.fh;
        if fh.loop_filter_level[0] == 0 && fh.loop_filter_level[1] == 0 {
            return;
        }
        let n = self.mi_rows * self.mi_cols;
        // The four level tables, filled in bands of rows on the workers.
        let mut lvl: [Vec<u8>; 4] = std::array::from_fn(|_| vec![0u8; n]);
        {
            let cols = self.mi_cols;
            let band = self.mi_rows.div_ceil(worker_count() * 2).max(1) * cols;
            let mut jobs: Vec<(usize, usize, &mut [u8])> = Vec::new();
            for (i, l) in lvl.iter_mut().enumerate() {
                for (b, part) in l.chunks_mut(band).enumerate() {
                    jobs.push((i, b * band, part));
                }
            }
            let jobs: Vec<std::sync::Mutex<(usize, usize, &mut [u8])>> = jobs.into_iter().map(std::sync::Mutex::new).collect();
            let me = &*self;
            super::pool::run(jobs.len(), &|j| {
                let mut g = jobs[j].lock().unwrap_or_else(|e| e.into_inner());
                let (i, start, ref mut part) = *g;
                let (plane, pass) = if i < 2 { (0, i) } else { (i - 1, 0) };
                for (o, v) in part.iter_mut().enumerate() {
                    *v = me.level(start + o, i, pass, plane);
                }
            });
        }
        let ctx = LfCtx {
            mi_rows: self.mi_rows,
            mi_cols: self.mi_cols,
            frame_w: fh.frame_width as usize,
            frame_h: fh.frame_height as usize,
            sub_x: self.sub_x,
            sub_y: self.sub_y,
            bit_depth: self.bit_depth,
            mi_sizes: &self.mi_sizes,
            skip_tx: &self.mi_skip_tx,
            lf_tx: &self.lf_tx_sizes,
            lvl,
            params: lf_params(fh.loop_filter_sharpness as i32),
        };
        let threads = worker_count();
        // Every plane's vertical edges in one batch on the workers, then every
        // plane's horizontal edges (a plane's horizontal pass needs only its own
        // vertical pass): bands of mi rows for pass 0, of mi columns for pass 1.
        // (Persistent workers: starting threads per pass cost more than the filtering.)
        let mut planes: Vec<(usize, PlanePtr, Vec<usize>, Vec<usize>)> = Vec::new();
        for plane in 0..self.num_planes {
            if plane > 0 && fh.loop_filter_level[1 + plane] == 0 {
                continue;
            }
            let pl = &mut self.frame.planes[plane];
            let p = PlanePtr { ptr: pl.data.as_mut_ptr(), stride: pl.stride as isize };
            let row_step = if plane == 0 { 1 } else { 1 << self.sub_y };
            let col_step = if plane == 0 { 1 } else { 1 << self.sub_x };
            let rows: Vec<usize> = (0..ctx.mi_rows).step_by(row_step).collect();
            let cols: Vec<usize> = (0..ctx.mi_cols).step_by(col_step).collect();
            planes.push((plane, p, rows, cols));
        }
        let ctx = &ctx;
        let planes = &planes;
        for pass in 0..2 {
            let mut jobs: Vec<(usize, &[usize])> = Vec::new();
            for (k, (plane, _, rows, cols)) in planes.iter().enumerate() {
                let along = if pass == 0 { rows } else { cols };
                // Luma is most of the work: more bands for it.
                let parts = if *plane == 0 { threads * 2 } else { threads.div_ceil(2) };
                for band in along.chunks(along.len().div_ceil(parts).max(1)) {
                    jobs.push((k, band));
                }
            }
            let jobs = &jobs;
            super::pool::run(jobs.len(), &|j| {
                let (k, band) = jobs[j];
                let (plane, p, rows, cols) = &planes[k];
                if pass == 0 {
                    for &r in band {
                        for &c in cols {
                            ctx.edge(*p, *plane, 0, r, c);
                        }
                    }
                } else {
                    for &r in rows {
                        for &c in band {
                            ctx.edge(*p, *plane, 1, r, c);
                        }
                    }
                }
            });
        }
    }

    pub fn cdef(&mut self) {
        let fh = self.fh;
        if !self.seq.enable_cdef || fh.coded_lossless || fh.allow_intrabc {
            return;
        }
        if self.cdef_idx.iter().all(|i| *i < 0) {
            return;
        }
        // Padded copies of the deblocked planes; samples outside the filter
        // region carry the sentinel value (unavailable).
        const PAD: usize = 4;
        const NA: u16 = u16::MAX;
        // (Filled on the workers, a band of rows each: one thread copying
        // whole planes was a large share of the time at 4K.)
        let mut src: Vec<(Vec<u16>, usize)> = Vec::new();
        for plane in 0..self.num_planes {
            let sx = if plane > 0 { self.sub_x } else { 0 };
            let sy = if plane > 0 { self.sub_y } else { 0 };
            let w = (self.mi_cols * 4) >> sx;
            let h = (self.mi_rows * 4) >> sy;
            let stride = w + 2 * PAD;
            let mut buf: Vec<u16> = Vec::with_capacity(stride * (h + 2 * PAD));
            // SAFETY: every element is written below before it is read (u16 has no invalid values).
            #[allow(clippy::uninit_vec)]
            unsafe {
                buf.set_len(stride * (h + 2 * PAD));
            }
            let p = &self.frame.planes[plane];
            let rows: Vec<&mut [u16]> = buf.chunks_mut(stride).collect();
            let rows: Vec<std::sync::Mutex<&mut [u16]>> = rows.into_iter().map(std::sync::Mutex::new).collect();
            let per = (h + 2 * PAD).div_ceil(worker_count() * 2).max(1);
            let jobs = (h + 2 * PAD).div_ceil(per);
            super::pool::run(jobs, &|j| {
                for (yy, row) in rows.iter().enumerate().skip(j * per).take(per) {
                    let mut row = row.lock().unwrap_or_else(|e| e.into_inner());
                    if yy < PAD || yy >= h + PAD {
                        row.iter_mut().for_each(|v| *v = NA);
                    } else {
                        let y = yy - PAD;
                        row[..PAD].iter_mut().for_each(|v| *v = NA);
                        row[PAD..PAD + w].copy_from_slice(&p.data[y * p.stride..y * p.stride + w]);
                        row[PAD + w..].iter_mut().for_each(|v| *v = NA);
                    }
                }
            });
            drop(rows);
            src.push((buf, stride));
        }
        let coeff_shift = self.bit_depth - 8;
        let threads = worker_count();
        let (mi_rows, mi_cols, sub_x, sub_y, bd, num_planes) =
            (self.mi_rows, self.mi_cols, self.sub_x, self.sub_y, self.bit_depth, self.num_planes);
        let skips = &self.skips;
        let cdef_idx = &self.cdef_idx;
        let cdef_stride = self.cdef_stride;
        let ptrs: Vec<PlanePtr> =
            self.frame.planes.iter_mut().map(|pl| PlanePtr { ptr: pl.data.as_mut_ptr(), stride: pl.stride as isize }).collect();
        let src = &src;
        let ptrs = &ptrs;
        // Jobs on the workers: 64-row bands cut into column pieces (whole
        // bands were too few to share out evenly at 1080p).
        let pieces = (threads / 2).max(1);
        let piece_w = (mi_cols.div_ceil(pieces) + 1) & !1; // even: 8x8 units
        let mut jobs: Vec<(usize, usize, usize)> = Vec::new();
        for band in (0..mi_rows).step_by(16) {
            let mut c0 = 0;
            while c0 < mi_cols {
                jobs.push((band, c0, (c0 + piece_w).min(mi_cols)));
                c0 += piece_w;
            }
        }
        let jobs = &jobs;
        super::pool::run(jobs.len(), &|ji| {
                    let (band, c_lo, c_hi) = jobs[ji];
                    {
                        for r in (band..(band + 16).min(mi_rows)).step_by(2) {
                            for c in (c_lo..c_hi).step_by(2) {
                                let idx = cdef_idx[(r / 16) * cdef_stride + c / 16];
                                if idx < 0 {
                                    continue;
                                }
                                let sk = |rr: usize, cc: usize| skips[rr.min(mi_rows - 1) * mi_cols + cc.min(mi_cols - 1)] != 0;
                                if sk(r, c) && sk(r + 1, c) && sk(r, c + 1) && sk(r + 1, c + 1) {
                                    continue;
                                }
                                let (ys, ystride) = (&src[0].0, src[0].1);
                                let (y_dir, var) = cdef_direction(ys, ystride, PAD, r, c, bd);
                                let (yp, ysec) = fh.cdef_y_strengths[idx as usize];
                                let mut pri = (yp as i32) << coeff_shift;
                                let sec = (ysec as i32) << coeff_shift;
                                let dir = if pri == 0 { 0 } else { y_dir };
                                let var_str = if (var >> 6) != 0 { (31 - ((var >> 6) as u32).leading_zeros()).min(12) as i32 } else { 0 };
                                pri = if var != 0 { (pri * (4 + var_str) + 8) >> 4 } else { 0 };
                                let damping = fh.cdef_damping as i32 + coeff_shift as i32;
                                cdef_filter(&src[0], ptrs[0], 0, 0, PAD, r, c, pri, sec, damping, dir, coeff_shift);
                                if num_planes == 1 {
                                    continue;
                                }
                                let (up, us) = fh.cdef_uv_strengths[idx as usize];
                                let pri = (up as i32) << coeff_shift;
                                let sec = (us as i32) << coeff_shift;
                                let dir = if pri == 0 { 0 } else { Cdef_Uv_Dir[sub_x][sub_y][y_dir] as usize };
                                let damping = fh.cdef_damping as i32 + coeff_shift as i32 - 1;
                                for pl in 1..3 {
                                    cdef_filter(&src[pl], ptrs[pl], sub_x, sub_y, PAD, r, c, pri, sec, damping, dir, coeff_shift);
                                }
                            }
                        }
                    }
        });
    }

    /// Loop restoration process (7.17): `cur` is the deblocked (pre-CDEF)
    /// frame, `cdef_frame` a snapshot of `self.frame` as CDEF left it. Writes
    /// the restored result in place into `self.frame`.
    pub fn loop_restoration(&mut self, cur: &[Plane], cdef_frame: &[Plane]) {
        for y in (0..self.fh.frame_height as usize).step_by(4) {
            for x in (0..self.fh.upscaled_width as usize).step_by(4) {
                for plane in 0..self.num_planes {
                    if self.fh.restoration_type[plane] != super::av1_frame::RestorationType::None {
                        self.loop_restore_block(plane, y >> 2, x >> 2, cur, cdef_frame);
                    }
                }
            }
        }
    }

    /// Loop restore block process (7.17.1).
    fn loop_restore_block(&mut self, plane: usize, row: usize, col: usize, cur: &[Plane], cdef_frame: &[Plane]) {
        let fh = self.fh;
        let luma_y = row * 4;
        let stripe_num = (luma_y + 8) / 64;
        let (sub_x, sub_y) = if plane == 0 { (0, 0) } else { (self.sub_x, self.sub_y) };
        let stripe_start_y = (-8i64 + stripe_num as i64 * 64) >> sub_y;
        let stripe_end_y = stripe_start_y + (64i64 >> sub_y) - 1;
        let unit_size = fh.restoration_size[plane] as usize;
        let (unit_rows, unit_cols) = lr_dims(fh, self.sub_x, self.sub_y, plane);
        let unit_row = (unit_rows - 1).min(((row * 4 + 8) >> sub_y) / unit_size);
        let unit_col = (unit_cols - 1).min(((col * 4) >> sub_x) / unit_size);
        let plane_end_x = round2(fh.upscaled_width as i64, sub_x as u32) - 1;
        let plane_end_y = round2(fh.frame_height as i64, sub_y as u32) - 1;
        let x = (col * 4) >> sub_x;
        let y = (row * 4) >> sub_y;
        let w = (4 >> sub_x).min((plane_end_x - x as i64 + 1) as usize);
        let h = (4 >> sub_y).min((plane_end_y - y as i64 + 1) as usize);
        let kind = self.lr_units[plane][unit_row * self.lr_unit_cols[plane] + unit_col].kind;
        match kind {
            RESTORE_WIENER => self.wiener_filter(plane, unit_row, unit_col, x, y, w, h, stripe_start_y, stripe_end_y, plane_end_x, plane_end_y, cur, cdef_frame),
            RESTORE_SGRPROJ => self.self_guided_filter(plane, unit_row, unit_col, x, y, w, h, stripe_start_y, stripe_end_y, plane_end_x, plane_end_y, cur, cdef_frame),
            _ => {}
        }
    }

    /// Wiener filter process (7.17.4).
    fn wiener_filter(
        &mut self, plane: usize, unit_row: usize, unit_col: usize, x: usize, y: usize, w: usize, h: usize, stripe_start_y: i64, stripe_end_y: i64,
        plane_end_x: i64, plane_end_y: i64, cur: &[Plane], cdef_frame: &[Plane],
    ) {
        let unit = &self.lr_units[plane][unit_row * self.lr_unit_cols[plane] + unit_col];
        let vfilter = wiener_coeffs(&unit.wiener[0]);
        let hfilter = wiener_coeffs(&unit.wiener[1]);
        let bd = self.bit_depth;
        let (round0, round1) = if bd == 12 { (5u32, 9u32) } else { (3u32, 11u32) };
        let offset = 1i64 << (bd as i64 + 7 - round0 as i64 - 1);
        let limit = (1i64 << (bd as i64 + 1 + 7 - round0 as i64)) - 1;
        let mut intermediate = vec![0i64; (h + 6) * w];
        for r in 0..h + 6 {
            for c in 0..w {
                let mut s = 0i64;
                for t in 0..7 {
                    let smp = get_source_sample(cur, cdef_frame, plane, x as i64 + c as i64 + t as i64 - 3, y as i64 + r as i64 - 3, stripe_start_y, stripe_end_y, plane_end_x, plane_end_y);
                    s += hfilter[t] as i64 * smp as i64;
                }
                intermediate[r * w + c] = round2signed(s, round0).clamp(-offset, limit - offset);
            }
        }
        let maxv = (1i64 << bd) - 1;
        let p = &mut self.frame.planes[plane];
        let stride = p.stride;
        for r in 0..h {
            for c in 0..w {
                let mut s = 0i64;
                for t in 0..7 {
                    s += vfilter[t] as i64 * intermediate[(r + t) * w + c];
                }
                p.data[(y + r) * stride + (x + c)] = round2signed(s, round1).clamp(0, maxv) as u16;
            }
        }
    }

    /// Self guided filter process (7.17.2).
    fn self_guided_filter(
        &mut self, plane: usize, unit_row: usize, unit_col: usize, x: usize, y: usize, w: usize, h: usize, stripe_start_y: i64, stripe_end_y: i64,
        plane_end_x: i64, plane_end_y: i64, cur: &[Plane], cdef_frame: &[Plane],
    ) {
        let unit = self.lr_units[plane][unit_row * self.lr_unit_cols[plane] + unit_col].clone();
        let set = unit.sgr_set;
        let flt0 = box_filter(plane, x, y, w, h, set, 0, self.bit_depth, stripe_start_y, stripe_end_y, plane_end_x, plane_end_y, cur, cdef_frame);
        let flt1 = box_filter(plane, x, y, w, h, set, 1, self.bit_depth, stripe_start_y, stripe_end_y, plane_end_x, plane_end_y, cur, cdef_frame);
        let w0 = unit.sgr_xqd[0] as i64;
        let w1 = unit.sgr_xqd[1] as i64;
        let w2 = (1i64 << SGRPROJ_PRJ_BITS) - w0 - w1;
        let (r0, r1) = (Sgr_Params[set][0], Sgr_Params[set][2]);
        let maxv = (1i64 << self.bit_depth) - 1;
        let p = &mut self.frame.planes[plane];
        let stride = p.stride;
        for i in 0..h {
            for j in 0..w {
                let u = (cdef_frame[plane].at(x + j, y + i) as i64) << SGRPROJ_RST_BITS;
                let mut v = w1 * u;
                v += if r0 != 0 { w0 * flt0.as_ref().unwrap()[i * w + j] as i64 } else { w0 * u };
                v += if r1 != 0 { w2 * flt1.as_ref().unwrap()[i * w + j] as i64 } else { w2 * u };
                let s = round2(v, (SGRPROJ_RST_BITS + SGRPROJ_PRJ_BITS) as u32);
                p.data[(y + i) * stride + (x + j)] = s.clamp(0, maxv) as u16;
            }
        }
    }
}

/// Wiener coefficient process (7.17.5): the symmetrical 7-tap filter from the 3 coded taps.
fn wiener_coeffs(coeff: &[i16; 3]) -> [i32; 7] {
    let mut filter = [0i32; 7];
    filter[3] = 128;
    for i in 0..3 {
        let c = coeff[i] as i32;
        filter[i] = c;
        filter[6 - i] = c;
        filter[3] -= 2 * c;
    }
    filter
}

/// Get source sample process (7.17.6): a plane sample, clamped to the frame
/// and taken from the deblocked (`cur`) or CDEF-filtered (`cdef_frame`) copy
/// depending on whether it falls within the current stripe.
fn get_source_sample(cur: &[Plane], cdef_frame: &[Plane], plane: usize, x: i64, y: i64, stripe_start_y: i64, stripe_end_y: i64, plane_end_x: i64, plane_end_y: i64) -> i32 {
    let x = x.clamp(0, plane_end_x) as usize;
    let mut y = y.clamp(0, plane_end_y);
    if y < stripe_start_y {
        y = y.max(stripe_start_y - 2);
        cur[plane].at(x, y as usize) as i32
    } else if y > stripe_end_y {
        y = y.min(stripe_end_y + 2);
        cur[plane].at(x, y as usize) as i32
    } else {
        cdef_frame[plane].at(x, y as usize) as i32
    }
}

/// Box filter process (7.17.3): the self-guided filter's one pass (`None` when
/// that pass's radius is 0, so the caller should use the unfiltered sample instead).
fn box_filter(
    plane: usize, x: usize, y: usize, w: usize, h: usize, set: usize, pass: usize, bit_depth: u32, stripe_start_y: i64, stripe_end_y: i64, plane_end_x: i64,
    plane_end_y: i64, cur: &[Plane], cdef_frame: &[Plane],
) -> Option<Vec<i32>> {
    let r = Sgr_Params[set][pass * 2] as i64;
    if r == 0 {
        return None;
    }
    let eps = Sgr_Params[set][pass * 2 + 1] as i64;
    let n = (2 * r + 1) * (2 * r + 1);
    let n2e = n * n * eps;
    let s_val = ((1i64 << SGRPROJ_MTABLE_BITS) + n2e / 2) / n2e;
    let aw = w + 2;
    let mut a_arr = vec![0i64; aw * (h + 2)];
    let mut b_arr = vec![0i64; aw * (h + 2)];
    for i in -1i64..=h as i64 {
        for j in -1i64..=w as i64 {
            let mut a = 0i64;
            let mut b = 0i64;
            for dy in -r..=r {
                for dx in -r..=r {
                    let c = get_source_sample(cur, cdef_frame, plane, x as i64 + j + dx, y as i64 + i + dy, stripe_start_y, stripe_end_y, plane_end_x, plane_end_y) as i64;
                    a += c * c;
                    b += c;
                }
            }
            let a_round = round2(a, 2 * (bit_depth - 8));
            let d = round2(b, bit_depth - 8);
            let p = (a_round * n - d * d).max(0);
            let z = round2(p * s_val, SGRPROJ_MTABLE_BITS as u32);
            let a2 = if z >= 255 {
                256
            } else if z == 0 {
                1
            } else {
                ((z << SGRPROJ_SGR_BITS) + z / 2) / (z + 1)
            };
            let one_over_n = ((1i64 << SGRPROJ_RECIP_BITS) + n / 2) / n;
            let b2 = ((1i64 << SGRPROJ_SGR_BITS) - a2) * b * one_over_n;
            let aidx = ((i + 1) * aw as i64 + (j + 1)) as usize;
            a_arr[aidx] = a2;
            b_arr[aidx] = round2(b2, SGRPROJ_RECIP_BITS as u32);
        }
    }
    let at = |arr: &[i64], i: i64, j: i64| arr[((i + 1) * aw as i64 + (j + 1)) as usize];
    let mut f = vec![0i32; w * h];
    for i in 0..h as i64 {
        let shift = if pass == 0 && (i & 1) != 0 { 4 } else { 5 };
        for j in 0..w as i64 {
            let mut a = 0i64;
            let mut b = 0i64;
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let weight = if pass == 0 {
                        if (i + dy) & 1 != 0 {
                            if dx == 0 {
                                6
                            } else {
                                5
                            }
                        } else {
                            0
                        }
                    } else if dx == 0 || dy == 0 {
                        4
                    } else {
                        3
                    };
                    a += weight * at(&a_arr, i + dy, j + dx);
                    b += weight * at(&b_arr, i + dy, j + dx);
                }
            }
            let cdef_sample = cdef_frame[plane].at((x as i64 + j) as usize, (y as i64 + i) as usize) as i64;
            let v = a * cdef_sample + b;
            f[(i * w as i64 + j) as usize] = round2(v, (SGRPROJ_SGR_BITS + shift - SGRPROJ_RST_BITS) as u32) as i32;
        }
    }
    Some(f)
}

#[inline]
fn cdef_filter(
    src: &(Vec<u16>, usize), dst: PlanePtr, sx: usize, sy: usize, pad: usize, r: usize, c: usize, pri: i32, sec: i32,
    damping: i32, dir: usize, coeff_shift: u32,
) {
    let (buf, stride) = (&src.0, src.1 as isize);
    let x0 = (c * 4) >> sx;
    let y0 = (r * 4) >> sy;
    let w = 8 >> sx;
    let h = 8 >> sy;
    // Precompute tap offsets and damping adjustments.
    let off = |d: usize, k: usize| Cdef_Directions[d][k][0] as isize * stride + Cdef_Directions[d][k][1] as isize;
    let pd = [off(dir, 0), off(dir, 1)];
    let s1 = (dir + 2) & 7;
    let s2 = (dir + 6) & 7;
    let sd = [[off(s1, 0), off(s2, 0)], [off(s1, 1), off(s2, 1)]];
    let pri_tap = ((pri >> coeff_shift) & 1) as usize;
    let adj = |t: i32| if t == 0 { 0 } else { (damping - (31 - (t as u32).leading_zeros()) as i32).max(0) };
    let (pri_adj, sec_adj) = (adj(pri), adj(sec));
    #[inline]
    fn constrain(diff: i32, t: i32, adj: i32) -> i32 {
        if t == 0 {
            return 0;
        }
        let a = diff.abs();
        let v = (t - (a >> adj)).clamp(0, a);
        if diff < 0 {
            -v
        } else {
            v
        }
    }
    const NA: i32 = u16::MAX as i32;
    #[cfg(target_arch = "x86_64")]
    if w == 8 && std::arch::is_x86_feature_detected!("avx2") {
        let taps = [
            Cdef_Pri_Taps[pri_tap][0] as i32,
            Cdef_Pri_Taps[pri_tap][1] as i32,
            Cdef_Sec_Taps[pri_tap][0] as i32,
            Cdef_Sec_Taps[pri_tap][1] as i32,
        ];
        for i in 0..h {
            let base = ((y0 + i + pad) as isize) * stride + (x0 + pad) as isize;
            // SAFETY: the CPU has AVX2; every read is inside the padded copy
            // (the same positions the scalar loop reads), the writes are this
            // block's own row.
            unsafe {
                cdef_row8_avx2(buf, base, pd, sd, pri, sec, pri_adj, sec_adj, taps, dst, x0, y0 + i);
            }
        }
        return;
    }
    for i in 0..h {
        let base = ((y0 + i + pad) as isize) * stride + (x0 + pad) as isize;
        for j in 0..w {
            let o = base + j as isize;
            let x = buf[o as usize] as i32;
            let (mut sum, mut max, mut min) = (0i32, x, x);
            for k in 0..2 {
                for sign in [-1isize, 1] {
                    let p = buf[(o + sign * pd[k]) as usize] as i32;
                    if p != NA {
                        sum += Cdef_Pri_Taps[pri_tap][k] as i32 * constrain(p - x, pri, pri_adj);
                        max = max.max(p);
                        min = min.min(p);
                    }
                    for &so in &sd[k] {
                        let s = buf[(o + sign * so) as usize] as i32;
                        if s != NA {
                            sum += Cdef_Sec_Taps[pri_tap][k] as i32 * constrain(s - x, sec, sec_adj);
                            max = max.max(s);
                            min = min.min(s);
                        }
                    }
                }
            }
            let v = (x + ((8 + sum - (sum < 0) as i32) >> 4)).clamp(min, max);
            // SAFETY: indices are in-bounds for the plane stride/size; the buffer outlives this access.
            unsafe { dst.put((x0 + j) as isize, (y0 + i) as isize, v) };
        }
    }
}

/// One row of 8 CDEF outputs (AVX2): the scalar loop's arithmetic in 8 lanes.
/// Taps marked unavailable (u16::MAX) add nothing and are left out of the
/// min / max, as there.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[allow(clippy::too_many_arguments)]
// SAFETY: only called when the CPU has AVX2; reads/writes stay inside the checked buffers.
unsafe fn cdef_row8_avx2(
    buf: &[u16], base: isize, pd: [isize; 2], sd: [[isize; 2]; 2], pri: i32, sec: i32, pri_adj: i32, sec_adj: i32,
    taps: [i32; 4], dst: PlanePtr, x0: usize, y: usize,
) {
    use std::arch::x86_64::*;
    let load = |o: isize| -> __m256i {
        debug_assert!(o >= 0 && o as usize + 8 <= buf.len());
        _mm256_cvtepu16_epi32(_mm_loadu_si128(buf.as_ptr().offset(o) as *const __m128i))
    };
    let x = load(base);
    let na = _mm256_set1_epi32(u16::MAX as i32);
    let mut sum = _mm256_setzero_si256();
    let mut mx = x;
    let mut mn = x;
    // constrain(p - x, t, adj) * tap, 0 where p is unavailable.
    let tap = |p: __m256i, t: i32, adj: i32, tapv: i32, sum: &mut __m256i, mx: &mut __m256i, mn: &mut __m256i| {
        let ok = _mm256_xor_si256(_mm256_cmpeq_epi32(p, na), _mm256_set1_epi32(-1));
        if t != 0 {
            let diff = _mm256_sub_epi32(p, x);
            let a = _mm256_abs_epi32(diff);
            let v = _mm256_sub_epi32(_mm256_set1_epi32(t), _mm256_srl_epi32(a, _mm_cvtsi32_si128(adj)));
            let v = _mm256_min_epi32(_mm256_max_epi32(v, _mm256_setzero_si256()), a);
            let v = _mm256_sign_epi32(v, diff);
            let v = _mm256_mullo_epi32(v, _mm256_set1_epi32(tapv));
            *sum = _mm256_add_epi32(*sum, _mm256_and_si256(v, ok));
        }
        // Unavailable taps: replaced by x, which changes neither min nor max.
        let pv = _mm256_blendv_epi8(x, p, ok);
        *mx = _mm256_max_epi32(*mx, pv);
        *mn = _mm256_min_epi32(*mn, pv);
    };
    for k in 0..2 {
        for sign in [-1isize, 1] {
            let p = load(base + sign * pd[k]);
            tap(p, pri, pri_adj, taps[k], &mut sum, &mut mx, &mut mn);
            for &so in &sd[k] {
                let q = load(base + sign * so);
                tap(q, sec, sec_adj, taps[2 + k], &mut sum, &mut mx, &mut mn);
            }
        }
    }
    // x + ((8 + sum - (sum < 0)) >> 4), clamped to [min, max].
    let neg = _mm256_srai_epi32(sum, 31);
    let d = _mm256_srai_epi32(_mm256_add_epi32(_mm256_add_epi32(sum, _mm256_set1_epi32(8)), neg), 4);
    let v = _mm256_min_epi32(_mm256_max_epi32(_mm256_add_epi32(x, d), mn), mx);
    let mut out = [0i32; 8];
    _mm256_storeu_si256(out.as_mut_ptr() as *mut __m256i, v);
    for (j, o) in out.iter().enumerate() {
        dst.put((x0 + j) as isize, y as isize, *o);
    }
}

fn cdef_direction(buf: &[u16], stride: usize, pad: usize, r: usize, c: usize, bit_depth: u32) -> (usize, i32) {
    let mut cost = [0i64; 8];
    let mut partial = [[0i64; 15]; 8];
    let x0 = (c << 2) + pad;
    let y0 = (r << 2) + pad;
    for i in 0..8 {
        for j in 0..8 {
            let x = (buf[(y0 + i) * stride + x0 + j] as i64 >> (bit_depth - 8)) - 128;
            partial[0][i + j] += x;
            partial[1][i + j / 2] += x;
            partial[2][i] += x;
            partial[3][3 + i - j / 2] += x;
            partial[4][7 + i - j] += x;
            partial[5][3 - i / 2 + j] += x;
            partial[6][j] += x;
            partial[7][i / 2 + j] += x;
        }
    }
    let dt = |i: usize| Div_Table[i] as i64;
    for i in 0..8 {
        cost[2] += partial[2][i] * partial[2][i];
        cost[6] += partial[6][i] * partial[6][i];
    }
    cost[2] *= dt(8);
    cost[6] *= dt(8);
    for i in 0..7 {
        cost[0] += (partial[0][i] * partial[0][i] + partial[0][14 - i] * partial[0][14 - i]) * dt(i + 1);
        cost[4] += (partial[4][i] * partial[4][i] + partial[4][14 - i] * partial[4][14 - i]) * dt(i + 1);
    }
    cost[0] += partial[0][7] * partial[0][7] * dt(8);
    cost[4] += partial[4][7] * partial[4][7] * dt(8);
    for i in (1..8).step_by(2) {
        for j in 0..5 {
            cost[i] += partial[i][3 + j] * partial[i][3 + j];
        }
        cost[i] *= dt(8);
        for j in 0..3 {
            cost[i] += (partial[i][j] * partial[i][j] + partial[i][10 - j] * partial[i][10 - j]) * dt(2 * j + 2);
        }
    }
    let (mut best, mut dir) = (0i64, 0usize);
    for (i, c) in cost.iter().enumerate() {
        if *c > best {
            best = *c;
            dir = i;
        }
    }
    let var = ((best - cost[(dir + 4) & 7]) >> 10) as i32;
    (dir, var)
}

/// A frame on its way: filled once it is rebuilt and filtered (or with the
/// reason it couldn't be).
#[derive(Clone, Default)]
pub struct FrameSlot(Arc<(std::sync::Mutex<Option<Result<Arc<Frame>, String>>>, std::sync::Condvar)>);

impl FrameSlot {
    fn set(&self, r: Result<Arc<Frame>, String>) {
        let (m, cv) = &*self.0;
        *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        cv.notify_all();
    }
    pub fn is_ready(&self) -> bool {
        self.0 .0.lock().map(|g| g.is_some()).unwrap_or(true)
    }
    /// The frame (waits for it).
    pub fn wait(&self) -> DResult<Arc<Frame>> {
        let (m, cv) = &*self.0;
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(r) = g.as_ref() {
                return r.clone();
            }
            g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Stream-level decoder: OBU handling, reference slots, show-existing frames.
/// Each frame is decoded on its own thread; the next frame starts once this
/// one is parsed (it needs only its CDFs and motion field), its rebuilding
/// waits for the reference frames it predicts from.
pub struct Av1Decoder {
    pub hp: super::av1_frame::HeaderParser,
    refs: [Option<FrameSlot>; 8],
    /// Saved CDFs per reference slot (save_cdfs / load_cdfs).
    ref_cdfs: [Option<Box<Cdfs>>; 8],
    /// Saved motion fields per reference slot, for temporal MV projection (7.19 / 7.20).
    ref_mf: [Option<Arc<SavedMotionField>>; 8],
    pending: Option<(FrameHeader, Vec<Vec<u8>>)>,
    /// Frames still being decoded (oldest first), to keep their number in bounds.
    in_flight: std::collections::VecDeque<FrameSlot>,
}

impl Av1Decoder {
    pub fn new(seq: SequenceHeader) -> Self {
        Av1Decoder { hp: super::av1_frame::HeaderParser::new(seq), refs: Default::default(), ref_cdfs: Default::default(), ref_mf: Default::default(), pending: None, in_flight: Default::default() }
    }

    /// Decode one temporal unit; returns the frames to display, in order.
    pub fn decode_tu(&mut self, data: &[u8]) -> DResult<Vec<std::sync::Arc<Frame>>> {
        self.decode_tu_async(data)?.into_iter().map(Shown::wait).collect()
    }

    /// Like `decode_tu`, but a shown frame no other frame refers to (about half
    /// of them in streams with hidden frames) is decoded on its own thread
    /// while the caller goes on with the next temporal units: nothing after it
    /// depends on it, so the result is the same, sooner.
    pub fn decode_tu_async(&mut self, data: &[u8]) -> DResult<Vec<Shown>> {
        use super::av1::{obus, ObuType};
        let mut out = Vec::new();
        for o in obus(data) {
            match o.kind {
                ObuType::SequenceHeader => {
                    if let Some(s) = SequenceHeader::parse(o.payload) {
                        self.hp.seq = s;
                    }
                }
                ObuType::FrameHeader | ObuType::Frame => {
                    let mut r = super::bits::BitReader::new(o.payload);
                    let h = self.hp.frame_header(&mut r)?;
                    if h.show_existing_frame {
                        let f = self.refs[h.frame_to_show_map_idx].clone().ok_or("show_existing_frame of empty slot")?;
                        if h.frame_type == super::av1_frame::FrameType::Key {
                            // Showing a key frame refreshes every slot (reference frame loading + update).
                            let c = self.ref_cdfs[h.frame_to_show_map_idx].clone();
                            let m = self.ref_mf[h.frame_to_show_map_idx].clone();
                            for i in 0..8 {
                                self.refs[i] = Some(f.clone());
                                self.ref_cdfs[i] = c.clone();
                                self.ref_mf[i] = m.clone();
                            }
                        }
                        out.push(Shown::with_grain(f, &h, &self.hp.seq));
                        continue;
                    }
                    if o.kind == ObuType::Frame {
                        r.byte_align();
                        let tg = o.payload[r.bit_pos() / 8..].to_vec();
                        self.finish(h, vec![tg], &mut out)?;
                    } else {
                        self.pending = Some((h, Vec::new()));
                    }
                }
                ObuType::TileGroup => {
                    // (A frame's tiles may come in several groups.)
                    let Some((h, mut tgs)) = self.pending.take() else { continue };
                    let (_, last) = super::av1_frame::tile_group(o.payload, &h)?;
                    tgs.push(o.payload.to_vec());
                    if last {
                        self.finish(h, tgs, &mut out)?;
                    } else {
                        self.pending = Some((h, tgs));
                    }
                }
                _ => {}
            }
        }
        // Each quality layer comes as a shown picture: only the best, the last one, counts.
        if self.hp.seq.spatial_layers() && out.len() > 1 {
            out.drain(..out.len() - 1);
        }
        Ok(out)
    }

    fn finish(&mut self, h: FrameHeader, tgs: Vec<Vec<u8>>, out: &mut Vec<Shown>) -> DResult<()> {
        let seq = self.hp.seq.clone();
        // Reference frames by type, with their sizes (from the header parser's slots).
        let mut refs: [Option<FrameSlot>; 8] = Default::default();
        let mut dims = [(0usize, 0usize); 8];
        let mut ref_mf: [Option<Arc<SavedMotionField>>; 8] = Default::default();
        if !h.frame_type.is_intra() {
            for i in 0..7 {
                let slot = h.ref_frame_idx[i];
                refs[i + 1] = self.refs[slot].clone();
                let rs = &self.hp.refs[slot];
                dims[i + 1] = (rs.upscaled_width as usize, rs.frame_height as usize);
                ref_mf[i + 1] = self.ref_mf[slot].clone();
            }
        }
        let cdf = if h.primary_ref_frame == super::av1_frame::PRIMARY_REF_NONE {
            None
        } else {
            let slot = h.ref_frame_idx[h.primary_ref_frame as usize];
            Some(Cdfs::loaded(self.ref_cdfs[slot].as_deref().ok_or("the primary reference frame has no saved CDFs")?))
        };
        // A few frames at a time: wait for the oldest beyond that.
        self.in_flight.retain(|f| !f.is_ready());
        while self.in_flight.len() >= 8 {
            if let Some(f) = self.in_flight.pop_front() {
                let _ = f.wait();
            }
        }
        let slot = FrameSlot::default();
        self.in_flight.push_back(slot.clone());
        let light = super::light_decode();
        let (tx, rx) = std::sync::mpsc::channel();
        let job = {
            let slot = slot.clone();
            let h = h.clone();
            move || {
                // A panic (damaged data the checks missed) is this frame's
                // error: its slot is always filled, so frames waiting on it go on.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    decode_frame(&seq, &h, &tgs, refs, dims, ref_mf, cdf, light, &mut |c, m| {
                        let _ = tx.send(Ok((c, m)));
                    })
                }))
                .unwrap_or_else(|_| Err("the AV1 frame could not be decoded (damaged data)".into()));
                match r {
                    Ok(f) => slot.set(Ok(Arc::new(f))),
                    Err(e) => {
                        let _ = tx.send(Err(e.clone()));
                        slot.set(Err(e));
                    }
                }
            }
        };
        // Its own thread (or this one, if none can be started).
        let job = std::sync::Mutex::new(Some(job));
        let job = Arc::new(job);
        let j2 = job.clone();
        let started = std::thread::Builder::new().name("tiephoid-av1-frame".into()).spawn(move || {
            if let Some(f) = j2.lock().unwrap_or_else(|e| e.into_inner()).take() {
                f();
            }
        });
        if started.is_err() {
            if let Some(f) = job.lock().unwrap_or_else(|e| e.into_inner()).take() {
                f();
            }
        }
        if h.refresh_frame_flags != 0 {
            // Later frames read its CDFs and motion field: wait until it is parsed.
            let (cdfs, mf) = rx.recv().map_err(|_| "an AV1 decoder thread failed".to_string())??;
            let mf = Arc::new(mf);
            for i in 0..8 {
                if h.refresh_frame_flags & (1 << i) != 0 {
                    self.refs[i] = Some(slot.clone());
                    self.ref_cdfs[i] = Some(cdfs.clone());
                    self.ref_mf[i] = Some(mf.clone());
                }
            }
        }
        self.hp.finish_frame(&h);
        if h.show_frame {
            out.push(Shown::with_grain(slot, &h, &self.hp.seq));
        }
        Ok(())
    }
}

/// A frame to show: decoded, or still being decoded on its own thread; with
/// the film grain to add to the shown picture (7.18.3), if any.
pub enum Shown {
    Pending(FrameSlot),
    Grain(FrameSlot, Box<super::av1_frame::FilmGrain>, bool),
}

impl Shown {
    /// `slot` shown with frame header `h`'s film grain (when the stream has grain
    /// and the frame applies it; light previews skip it).
    fn with_grain(slot: FrameSlot, h: &FrameHeader, seq: &SequenceHeader) -> Shown {
        if seq.film_grain_params_present && h.film_grain.apply_grain && !super::light_decode() {
            // MC_IDENTITY (matrix_coefficients 0) changes the restricted chroma range.
            Shown::Grain(slot, Box::new(h.film_grain.clone()), seq.color.matrix_coefficients == 0)
        } else {
            Shown::Pending(slot)
        }
    }

    pub fn is_ready(&self) -> bool {
        match self {
            Shown::Pending(s) | Shown::Grain(s, ..) => s.is_ready(),
        }
    }

    /// The frame (waits for it if it's still being decoded).
    pub fn wait(self) -> DResult<std::sync::Arc<Frame>> {
        match self {
            Shown::Pending(s) => s.wait(),
            Shown::Grain(s, fg, identity) => s.wait().map(|f| Arc::new(super::av1_grain::apply(&f, &fg, identity))),
        }
    }
}

impl Frame {
    /// Cropped planar YUV at full depth, two bytes a sample (little-endian, as
    /// ffmpeg's yuv420p10le) for comparing deeper streams.
    pub fn to_yuv16le(&self) -> Vec<u8> {
        let mut v = Vec::new();
        for (i, p) in self.planes.iter().enumerate() {
            let (w, h) = if i == 0 {
                (self.width, self.height)
            } else {
                ((self.width + self.sub_x as usize) >> self.sub_x as usize, (self.height + self.sub_y as usize) >> self.sub_y as usize)
            };
            for y in 0..h {
                for x in 0..w {
                    v.extend_from_slice(&p.at(x, y).to_le_bytes());
                }
            }
        }
        v
    }

    /// Cropped 8-bit planar YUV (I420 for 4:2:0) for output / comparison.
    pub fn to_yuv8(&self) -> Vec<u8> {
        let mut v = Vec::new();
        let shift = self.bit_depth as u32 - 8;
        for (i, p) in self.planes.iter().enumerate() {
            let (w, h) = if i == 0 {
                (self.width, self.height)
            } else {
                ((self.width + self.sub_x as usize) >> self.sub_x as usize, (self.height + self.sub_y as usize) >> self.sub_y as usize)
            };
            for y in 0..h {
                for x in 0..w {
                    v.push((p.at(x, y) >> shift) as u8);
                }
            }
        }
        v
    }
}

/// Decode all tiles of a frame given its tile-group payload(s), its reference
/// frames by type (inter frames; slots, filled once those are done), their
/// saved motion fields (temporal MV projection, 7.9), and the CDFs loaded from
/// the primary reference frame (None: defaults). `parsed` gets the CDFs to
/// save with it in the reference slots it refreshes and its own motion field
/// as soon as the frame is parsed (the next frame's parsing needs only
/// those); returns the frame. `light`: no in-loop filters (light preview).
#[allow(clippy::too_many_arguments)]
pub fn decode_frame(
    seq: &SequenceHeader, fh: &FrameHeader, tile_groups: &[Vec<u8>], refs: [Option<FrameSlot>; 8], ref_dims: [(usize, usize); 8],
    ref_mf: [Option<Arc<SavedMotionField>>; 8], cdf: Option<Box<Cdfs>>, light: bool, parsed: &mut dyn FnMut(Box<Cdfs>, SavedMotionField),
) -> DResult<Frame> {
    let prof = prof_on();
    let t0 = std::time::Instant::now();
    let mut d = FrameDecoder::new(seq, fh);
    if let Some(c) = cdf {
        d.frame_cdf = c;
    }
    // load_previous_segment_ids (7.20 semantics): the primary reference's map when sizes match.
    if fh.segmentation_enabled && fh.primary_ref_frame != super::av1_frame::PRIMARY_REF_NONE {
        if let Some(m) = &ref_mf[fh.primary_ref_frame as usize + 1] {
            if let Some(ids) = m.segment_ids_for(d.mi_rows, d.mi_cols) {
                d.prev_segment_ids.copy_from_slice(ids);
            }
        }
    }
    d.ref_dims = ref_dims;
    if !fh.frame_type.is_intra() {
        if (LAST_FRAME as usize..=ALTREF_FRAME as usize).any(|r| refs[r].is_none()) {
            return Err("an inter frame refers to a missing reference frame".into());
        }
        if fh.use_ref_frame_mvs {
            d.motion_field_estimation(&ref_mf);
        }
    }
    let t_alloc = t0.elapsed();
    // Parsing and rebuilding side by side (see Tape): this thread reads the
    // symbols, a copy of the decoder makes the pixels from its record.
    let split = !prof && super::pool::threads() > 1 && std::env::var_os("TIEPHOID_AV1_NOSPLIT").is_none();
    let mut done = false;
    if split {
        // Several rebuilding sides, each making every n-th superblock row of
        // one shared frame (one side for intra block copy or several tiles,
        // whose reads reach further than the row above).
        let sb4 = if seq.use_128x128_superblock { 32 } else { 16 };
        let (sb_rows, sb_cols) = (d.mi_rows.div_ceil(sb4), d.mi_cols.div_ceil(sb4));
        let one = fh.allow_intrabc || fh.tile.cols * fh.tile.rows > 1;
        let n = if one { 1 } else { (super::pool::threads() / 3).clamp(1, 4).min(sb_rows) };
        let wave = Arc::new(Wave { done: (0..sb_rows).map(|_| std::sync::atomic::AtomicUsize::new(0)).collect(), cols: sb_cols });
        // The frame the sides write (the parsing side never touches pixels).
        let empty = Frame { planes: Vec::new(), width: d.frame.width, height: d.frame.height, bit_depth: d.frame.bit_depth, sub_x: d.frame.sub_x, sub_y: d.frame.sub_y };
        let mut frame = std::mem::replace(&mut d.frame, empty);
        let raw: Vec<(usize, usize, usize)> = frame.planes.iter_mut().map(|p| (p.data.as_mut_ptr() as usize, p.data.len(), p.data.capacity())).collect();
        let dims = d.ref_dims;
        let res = std::thread::scope(|s| -> Option<DResult<()>> {
            let mut txs = Vec::new();
            let mut sides = Vec::new();
            for k in 0..n {
                let (tx, rx) = std::sync::mpsc::channel();
                let (refs, raw, wave) = (refs.clone(), raw.clone(), wave.clone());
                let h = std::thread::Builder::new().name(format!("tiephoid-av1-rebuild-{k}")).spawn_scoped(s, move || rebuild_side(seq, fh, tile_groups, refs, dims, rx, (n, k), &raw, wave));
                match h {
                    Ok(h) => {
                        txs.push(tx);
                        sides.push(h);
                    }
                    // (Sides already started stop at the end of their empty record.)
                    Err(_) => return None,
                }
            }
            d.pixels = false;
            d.tape = Some(Box::new(Tape::recorder(txs)));
            // A panic while parsing (damaged data) must still end the record, or
            // the rebuilding sides wait for it for ever (and the scope for them).
            let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_tiles(&mut d, fh, tile_groups))).unwrap_or_else(|_| Err("damaged AV1 tile data".into()));
            d.tape = None; // (the rest of the record goes out; the rebuilding sides see the end)
            d.pixels = true;
            if read.is_ok() {
                hand_out(&mut d, parsed);
            }
            let mut res = read;
            for h in sides {
                res = res.and(h.join().unwrap_or_else(|_| Err("an AV1 rebuilding thread failed".into())));
            }
            Some(res)
        });
        d.frame = frame;
        if let Some(r) = res {
            r?;
            done = true;
        }
    }
    if !done {
        d.pixels = true;
        d.refs = wait_refs(&refs)?;
        d.check_inter_support_if(!fh.frame_type.is_intra())?;
        run_tiles(&mut d, fh, tile_groups)?;
        hand_out(&mut d, parsed);
    }
    // decode_frame_wrapup (7.4): loop filter, CDEF, superres upscaling, loop restoration
    let t_tiles = t0.elapsed();
    if !light {
        d.loop_filter();
    }
    let t_lf = t0.elapsed();
    let uses_lr = !light && fh.restoration_type.iter().any(|t| *t != super::av1_frame::RestorationType::None);
    let pre_cdef = if uses_lr { Some(d.frame.planes.clone()) } else { None };
    if !light {
        d.cdef();
    }
    let t_cdef = t0.elapsed();
    // Superres (7.16): CdefFrame and CurrFrame widened to the upscaled width.
    let pre_cdef = if fh.use_superres {
        d.frame.planes = upscale(seq, fh, &d.frame.planes);
        pre_cdef.map(|p| upscale(seq, fh, &p))
    } else {
        pre_cdef
    };
    if let Some(pre_cdef) = pre_cdef {
        let cdef_frame = d.frame.planes.clone();
        d.loop_restoration(&pre_cdef, &cdef_frame);
    }
    // TIEPHOID_AV1_STAGES=1: the stage times alone (TIEPHOID_PROF also times
    // every block, which slows decoding and turns the split off).
    if prof || std::env::var_os("TIEPHOID_AV1_STAGES").is_some() {
        let rec = PROF_RECON.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
        let pre = PROF_PRED.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
        let mc = PROF_MC.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
        eprintln!("[av1] (motion comp. {mc:.1} ms, pred {pre:.1} ms, recon {rec:.1} ms) alloc {:.1} ms, tiles {:.1} ms, loopfilter {:.1} ms, cdef {:.1} ms", t_alloc.as_secs_f64() * 1e3, (t_tiles - t_alloc).as_secs_f64() * 1e3, (t_lf - t_tiles).as_secs_f64() * 1e3, (t_cdef - t_lf).as_secs_f64() * 1e3);
    }
    Ok(d.frame)
}

/// The upscaling process (7.16): each plane widened from FrameWidth to
/// UpscaledWidth with the 8-tap superres filter (new planes, padded like the
/// decoded ones but to the upscaled width).
fn upscale(seq: &SequenceHeader, fh: &FrameHeader, planes: &[Plane]) -> Vec<Plane> {
    let c = &seq.color;
    let max = (1i32 << c.bit_depth) - 1;
    let sb = if seq.use_128x128_superblock { 128 } else { 64 };
    planes
        .iter()
        .enumerate()
        .map(|(plane, src)| {
            let sub_x = if plane > 0 { c.subsampling_x as u32 } else { 0 };
            let down_w = round2(fh.frame_width as i64, sub_x);
            let up_w = round2(fh.upscaled_width as i64, sub_x);
            let step = ((down_w << SUPERRES_SCALE_BITS) + up_w / 2) / up_w;
            let err = up_w * step - (down_w << SUPERRES_SCALE_BITS);
            let initial = ((-((up_w - down_w) << (SUPERRES_SCALE_BITS - 1)) + up_w / 2) / up_w + (1 << (SUPERRES_EXTRA_BITS - 1)) - err / 2) & ((1 << SUPERRES_SCALE_BITS) - 1);
            let max_x = ((fh.mi_cols as i64 >> sub_x) * 4 - 1).min(src.width as i64 - 1);
            let pw = ((fh.upscaled_width as usize).div_ceil(sb) * sb + sb) >> sub_x;
            let mut out = Plane::new(pw.max(src.width), src.height);
            for y in 0..src.height {
                let row = &src.data[y * src.stride..y * src.stride + src.width];
                for x in 0..up_w {
                    let sx = -(1i64 << SUPERRES_SCALE_BITS) + initial + x * step;
                    let px = sx >> SUPERRES_SCALE_BITS;
                    let sub = ((sx & ((1 << SUPERRES_SCALE_BITS) - 1)) >> SUPERRES_EXTRA_BITS) as usize;
                    let mut sum = 0i32;
                    for (k, &f) in Upscale_Filter[sub].iter().enumerate() {
                        let xx = (px + k as i64 - SUPERRES_FILTER_OFFSET as i64).clamp(0, max_x) as usize;
                        sum += row[xx] as i32 * f as i32;
                    }
                    out.set(x as usize, y, ((sum + 64) >> 7).clamp(0, max) as u16);
                }
            }
            out
        })
        .collect()
}

/// The parse results the next frames need: frame_end_update_cdf (the saved
/// tile CDFs, else the frame's starting CDFs) and the motion field.
fn hand_out(d: &mut FrameDecoder, parsed: &mut dyn FnMut(Box<Cdfs>, SavedMotionField)) {
    let cdfs = d.saved_cdf.take().unwrap_or_else(|| d.frame_cdf.clone());
    parsed(cdfs, d.save_motion_field());
}

/// The reference frames, once they're done.
fn wait_refs(refs: &[Option<FrameSlot>; 8]) -> DResult<[Option<Arc<Frame>>; 8]> {
    let mut out: [Option<Arc<Frame>>; 8] = Default::default();
    for (o, r) in out.iter_mut().zip(refs) {
        if let Some(r) = r {
            *o = Some(r.wait().map_err(|e| format!("a reference frame failed: {e}"))?);
        }
    }
    Ok(out)
}

/// Every tile of the frame's tile groups through `d`.
fn run_tiles(d: &mut FrameDecoder, fh: &FrameHeader, tile_groups: &[Vec<u8>]) -> DResult<()> {
    let num_tiles = fh.tile.cols * fh.tile.rows;
    for tg in tile_groups {
        let mut r = super::bits::BitReader::new(tg);
        let (mut tg_start, mut tg_end) = (0, num_tiles - 1);
        if num_tiles > 1 && r.flag() {
            let bits = fh.tile.cols_log2 + fh.tile.rows_log2;
            tg_start = r.f(bits) as usize;
            tg_end = r.f(bits) as usize;
        }
        r.byte_align();
        let mut pos = r.bit_pos() / 8;
        for tile_num in tg_start..=tg_end {
            let size = if tile_num == tg_end {
                tg.len() - pos
            } else {
                let n = fh.tile.tile_size_bytes as usize;
                let mut v = 0usize;
                for i in 0..n {
                    v |= (tg[pos + i] as usize) << (8 * i);
                }
                pos += n;
                v + 1
            };
            let (tr, tc) = (tile_num / fh.tile.cols, tile_num % fh.tile.cols);
            d.decode_tile(&tg[pos..pos + size], tr, tc)?;
            pos += size;
        }
    }
    Ok(())
}

/// One rebuilding side of a split frame: superblock rows (n, k) (see
/// FrameDecoder::rows) of the frame whose planes are `raw` (pointer, length,
/// capacity), from the record coming in on `rx`.
#[allow(clippy::too_many_arguments)]
fn rebuild_side(
    seq: &SequenceHeader, fh: &FrameHeader, tile_groups: &[Vec<u8>], refs: [Option<FrameSlot>; 8], dims: [(usize, usize); 8], rx: std::sync::mpsc::Receiver<Arc<Chunk>>, rows: (usize, usize), raw: &[(usize, usize, usize)], wave: Arc<Wave>,
) -> DResult<()> {
    /// However this side ends, the others don't wait for it.
    struct Ends(Arc<Wave>, bool);
    impl Drop for Ends {
        fn drop(&mut self) {
            if !self.1 {
                self.0.abort();
            }
        }
    }
    let mut ends = Ends(wave.clone(), false);
    let refs = wait_refs(&refs)?;
    // Never dropped as it is: its planes are the shared frame's (handed back
    // below; if this side panics they leak rather than being freed twice).
    let mut d = std::mem::ManuallyDrop::new(FrameDecoder::new(seq, fh));
    d.refs = refs;
    d.ref_dims = dims;
    d.tape = Some(Box::new(Tape::player(rx)));
    d.rows = rows;
    // One side makes every row in order and waits for nobody (its waits,
    // counted per tile, could never be met in a frame of several tiles).
    d.wave = (rows.0 > 1).then_some(wave);
    for (p, &(ptr, len, cap)) in d.frame.planes.iter_mut().zip(raw) {
        // SAFETY: the shared frame outlives every side (they're joined before
        // it is used); the sides write only their own superblock rows.
        let own = std::mem::replace(&mut p.data, unsafe { Vec::from_raw_parts(ptr as *mut u16, len, cap) });
        drop(own);
    }
    let r = run_tiles(&mut d, fh, tile_groups);
    ends.1 = r.is_ok();
    drop(ends);
    for p in d.frame.planes.iter_mut() {
        std::mem::forget(std::mem::take(&mut p.data));
    }
    drop(std::mem::ManuallyDrop::into_inner(d));
    r
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn butterflies_avx2_matches_scalar() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let mut seed = 99u64;
        let mut rnd = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as i32
        };
        for n in 2..=6u32 {
            let h = 1usize << n;
            for w in [8usize, 16, 24, 32] {
                let lo = -(1i32 << 15);
                let hi = (1i32 << 15) - 1;
                let mut a = Box::new([[0i32; 64]; 64]);
                for row in a.iter_mut().take(h) {
                    for v in row.iter_mut().take(w) {
                        *v = rnd() % 4096 - 2048;
                    }
                }
                let mut b = a.clone();
                super::butterflies_body(&mut a, w, n, lo, hi);
                // SAFETY: AVX2 checked above.
                unsafe { super::butterflies_avx2(&mut b, w, n, lo, hi) };
                for r in 0..h {
                    assert_eq!(&a[r][..w], &b[r][..w], "n={n} w={w} row={r}");
                }
            }
        }
    }
}
