// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! VP9 video, Tiephoid's own decoder, written from the VP9 Bitstream &
//! Decoding Process Specification (v0.7): superframes (Annex B), the
//! uncompressed and compressed headers, the boolean decoder, mode info with
//! motion vector prediction, coefficient tokens, intra and (scaled) inter
//! prediction, the DCT / ADST / WHT inverse transforms, the loop filter and
//! the backward probability adaptation. Profiles 0-3: 8, 10 and 12 bits,
//! 4:2:0, 4:2:2, 4:4:0 and 4:4:4.

use super::av1_decode::{Frame, Plane};
use super::vp9_tables::*;
use std::sync::Arc;

/// Pictures for a graphics card to decode (this decoder reads their headers).
#[cfg(any(target_os = "linux", test))]
#[path = "vp9_plan.rs"]
pub mod plan;

type Mv = [i32; 2];
const ZERO_MV: Mv = [0, 0];

const BLOCK_8X8: u8 = 3;
const BLOCK_16X16: u8 = 6;
const BLOCK_64X64: u8 = 12;
const BLOCK_INVALID: u8 = 14;

const PARTITION_NONE: usize = 0;
const PARTITION_HORZ: usize = 1;
const PARTITION_VERT: usize = 2;
const PARTITION_SPLIT: usize = 3;

const DC_PRED: u8 = 0;
const V_PRED: u8 = 1;
const H_PRED: u8 = 2;
const D45_PRED: u8 = 3;
const D135_PRED: u8 = 4;
const D117_PRED: u8 = 5;
const D153_PRED: u8 = 6;
const D207_PRED: u8 = 7;
const D63_PRED: u8 = 8;
const TM_PRED: u8 = 9;
const NEARESTMV: u8 = 10;
const NEARMV: u8 = 11;
const ZEROMV: u8 = 12;
const NEWMV: u8 = 13;

const INTRA_FRAME: i8 = 0;
const LAST_FRAME: i8 = 1;
const GOLDEN_FRAME: i8 = 2;
const ALTREF_FRAME: i8 = 3;
const NONE: i8 = -1;

const TX_MODE_SELECT: u8 = 4;
const ALLOW_32X32: u8 = 3;
const SWITCHABLE: u8 = 4;
const SINGLE_REFERENCE: u8 = 0;
const COMPOUND_REFERENCE: u8 = 1;
const REFERENCE_MODE_SELECT: u8 = 2;

const SEG_LVL_ALT_Q: usize = 0;
const SEG_LVL_ALT_L: usize = 1;
const SEG_LVL_REF_FRAME: usize = 2;
const SEG_LVL_SKIP: usize = 3;

const DCT_DCT: u8 = 0;
const ADST_DCT: u8 = 1;
const DCT_ADST: u8 = 2;

/// mode2txfm_map (section 10.4): the transform type for each y_mode.
const MODE2TXFM: [u8; 14] = [0, 1, 2, 0, 3, 1, 2, 2, 1, 3, 0, 0, 0, 0];
const SEG_FEATURE_BITS: [u32; 4] = [8, 6, 2, 0];
const SEG_FEATURE_SIGNED: [bool; 4] = [true, true, false, false];
const LITERAL_TO_TYPE: [u8; 4] = [1, 0, 2, 3];
const CAT_PROBS: [&[u8]; 7] = [
    &[0],
    &[159],
    &[165, 145],
    &[173, 148, 140],
    &[176, 155, 140, 135],
    &[180, 157, 141, 134, 130],
    &[254, 254, 254, 252, 249, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];

// Trees (section 9.3.1): a leaf -v holds the value v.
const TREE_PARTITION: [i16; 6] = [0, 2, -1, 4, -2, -3];
const TREE_INTRA_MODE: [i16; 18] = [0, 2, -9, 4, -1, 6, 8, 12, -2, 10, -4, -5, -3, 14, -8, 16, -6, -7];
const TREE_SEGMENT: [i16; 14] = [2, 4, 6, 8, 10, 12, 0, -1, -2, -3, -4, -5, -6, -7];
const TREE_TX32: [i16; 6] = [0, 2, -1, 4, -2, -3];
const TREE_TX16: [i16; 4] = [0, 2, -1, -2];
const TREE_TX8: [i16; 2] = [0, -1];
const TREE_INTER_MODE: [i16; 6] = [-2, 2, 0, 4, -1, -3];
const TREE_INTERP: [i16; 4] = [0, 2, -1, -2];
const TREE_MV_JOINT: [i16; 6] = [0, 2, -1, 4, -2, -3];
const TREE_MV_CLASS: [i16; 20] = [0, 2, -1, 4, 6, 8, -2, -3, 10, 12, -4, -5, -6, 14, 16, 18, -7, -8, -9, -10];
const TREE_MV_FR: [i16; 6] = [0, 2, -1, 4, -2, -3];
const TREE_TOKEN: [i16; 20] = [0, 2, -1, 4, 6, 10, -2, 8, -3, -4, 12, 14, -5, -6, 16, 18, -7, -8, -9, -10];
const TREE_SMALL_TOKEN: [i16; 6] = [0, 0, 0, 4, -1, -2];
const TREE_BINARY: [i16; 2] = [0, -1];

#[inline]
fn round2(x: i32, n: u32) -> i32 {
    if n == 0 {
        x
    } else {
        (x + (1 << (n - 1))) >> n
    }
}

#[inline]
fn round2_64(x: i64, n: u32) -> i32 {
    ((x + (1i64 << (n - 1))) >> n) as i32
}

#[inline]
fn clip3(lo: i32, hi: i32, v: i32) -> i32 {
    v.max(lo).min(hi)
}

// ---------------------------------------------------------------------------
// bit readers (9.1, 9.2)

/// f(n) reads of the uncompressed header.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn f(&mut self, n: u32) -> u32 {
        let mut x = 0;
        for _ in 0..n {
            let byte = self.d.get(self.pos >> 3).copied().unwrap_or(0);
            x = (x << 1) | ((byte >> (7 - (self.pos & 7))) & 1) as u32;
            self.pos += 1;
        }
        x
    }
    fn b(&mut self) -> bool {
        self.f(1) == 1
    }
    /// s(n): magnitude then sign.
    fn s(&mut self, n: u32) -> i32 {
        let v = self.f(n) as i32;
        if self.b() {
            -v
        } else {
            v
        }
    }
}

/// The boolean decoder (9.2), with the next bits held in a 64-bit window.
pub(crate) struct BoolDec<'a> {
    d: &'a [u8],
    pos: usize,
    value: u64,
    count: i32,
    range: u32,
}

impl<'a> BoolDec<'a> {
    fn new(d: &'a [u8]) -> Result<BoolDec<'a>, String> {
        if d.is_empty() {
            return Err("VP9: empty partition".into());
        }
        let mut b = BoolDec { d, pos: 0, value: 0, count: -8, range: 255 };
        b.fill();
        if b.read(128) {
            return Err("VP9: bad marker bit".into());
        }
        Ok(b)
    }

    fn fill(&mut self) {
        let mut shift = 64 - 8 - (self.count + 8);
        while shift >= 0 {
            if self.pos >= self.d.len() {
                // Past the end: zeros (a conformant stream never needs them).
                self.count = 0x4000;
                return;
            }
            self.value |= (self.d[self.pos] as u64) << shift;
            self.pos += 1;
            self.count += 8;
            shift -= 8;
        }
    }

    #[inline]
    fn read(&mut self, p: u8) -> bool {
        let split = 1 + (((self.range - 1) * p as u32) >> 8);
        if self.count < 0 {
            self.fill();
        }
        let big = (split as u64) << 56;
        let bit = if self.value >= big {
            self.range -= split;
            self.value -= big;
            true
        } else {
            self.range = split;
            false
        };
        let shift = (self.range as u8).leading_zeros();
        self.range <<= shift;
        self.value <<= shift;
        self.count -= shift as i32;
        bit
    }

    fn lit(&mut self, n: u32) -> u32 {
        let mut x = 0;
        for _ in 0..n {
            x = 2 * x + self.read(128) as u32;
        }
        x
    }
}

/// Tree decoding (9.3.3) with the node probabilities in `probs`.
#[inline]
fn read_tree(bd: &mut BoolDec, tree: &[i16], probs: &[u8]) -> usize {
    let mut n: i16 = 0;
    loop {
        n = tree[n as usize + bd.read(probs[n as usize >> 1]) as usize];
        if n <= 0 {
            return (-n) as usize;
        }
    }
}

// ---------------------------------------------------------------------------
// probabilities and counts

#[derive(Clone)]
struct Probs {
    tx: [[[u8; 3]; 2]; 4],
    coef: [[[[[[u8; 3]; 6]; 6]; 2]; 2]; 4],
    skip: [u8; 3],
    inter_mode: [[u8; 3]; 7],
    interp_filter: [[u8; 2]; 4],
    is_inter: [u8; 4],
    comp_mode: [u8; 5],
    single_ref: [[u8; 2]; 5],
    comp_ref: [u8; 5],
    y_mode: [[u8; 9]; 4],
    uv_mode: [[u8; 9]; 10],
    partition: [[u8; 3]; 16],
    mv_joint: [u8; 3],
    mv_sign: [u8; 2],
    mv_class: [[u8; 10]; 2],
    mv_class0_bit: [u8; 2],
    mv_bits: [[u8; 10]; 2],
    mv_class0_fr: [[[u8; 3]; 2]; 2],
    mv_fr: [[u8; 3]; 2],
    mv_class0_hp: [u8; 2],
    mv_hp: [u8; 2],
}

impl Probs {
    /// The default probabilities (10.5).
    fn defaults() -> Probs {
        Probs {
            tx: DEFAULT_TX_PROBS,
            coef: DEFAULT_COEF_PROBS,
            skip: DEFAULT_SKIP_PROB,
            inter_mode: DEFAULT_INTER_MODE_PROBS,
            interp_filter: DEFAULT_INTERP_FILTER_PROBS,
            is_inter: DEFAULT_IS_INTER_PROB,
            comp_mode: DEFAULT_COMP_MODE_PROB,
            single_ref: DEFAULT_SINGLE_REF_PROB,
            comp_ref: DEFAULT_COMP_REF_PROB,
            y_mode: DEFAULT_Y_MODE_PROBS,
            uv_mode: DEFAULT_UV_MODE_PROBS,
            partition: DEFAULT_PARTITION_PROBS,
            mv_joint: DEFAULT_MV_JOINT_PROBS,
            mv_sign: DEFAULT_MV_SIGN_PROB,
            mv_class: DEFAULT_MV_CLASS_PROBS,
            mv_class0_bit: DEFAULT_MV_CLASS0_BIT_PROB,
            mv_bits: DEFAULT_MV_BITS_PROB,
            mv_class0_fr: DEFAULT_MV_CLASS0_FR_PROBS,
            mv_fr: DEFAULT_MV_FR_PROBS,
            mv_class0_hp: DEFAULT_MV_CLASS0_HP_PROB,
            mv_hp: DEFAULT_MV_HP_PROB,
        }
    }

    /// load_probs( ctx ): everything except tx_probs and skip_prob.
    fn load_probs(&mut self, src: &Probs) {
        let (tx, skip) = (self.tx, self.skip);
        *self = src.clone();
        self.tx = tx;
        self.skip = skip;
    }

    /// load_probs2( ctx ): tx_probs and skip_prob.
    fn load_probs2(&mut self, src: &Probs) {
        self.tx = src.tx;
        self.skip = src.skip;
    }
}

#[derive(Clone, Default)]
#[repr(C)]
struct Counts {
    intra_mode: [[u32; 10]; 4],
    uv_mode: [[u32; 10]; 10],
    partition: [[u32; 4]; 16],
    interp_filter: [[u32; 3]; 4],
    inter_mode: [[u32; 4]; 7],
    tx: [[[u32; 4]; 2]; 4],
    is_inter: [[u32; 2]; 4],
    comp_mode: [[u32; 2]; 5],
    single_ref: [[[u32; 2]; 2]; 5],
    comp_ref: [[u32; 2]; 5],
    skip: [[u32; 2]; 3],
    mv_joint: [u32; 4],
    mv_sign: [[u32; 2]; 2],
    mv_class: [[u32; 11]; 2],
    mv_class0_bit: [[u32; 2]; 2],
    mv_class0_fr: [[[u32; 4]; 2]; 2],
    mv_class0_hp: [[u32; 2]; 2],
    mv_bits: [[[u32; 2]; 10]; 2],
    mv_fr: [[u32; 4]; 2],
    mv_hp: [[u32; 2]; 2],
    token: [[[[[[u32; 3]; 6]; 6]; 2]; 2]; 4],
    more_coefs: [[[[[[u32; 2]; 6]; 6]; 2]; 2]; 4],
}

impl Counts {
    /// Sum another tile's symbol counts into this one (probability adaptation).
    fn add_from(&mut self, other: &Counts) {
        let n = std::mem::size_of::<Counts>() / 4;
        // SAFETY: Counts is #[repr(C)] of only u32 fields; both are fully initialised.
        let d = unsafe { std::slice::from_raw_parts_mut(self as *mut Counts as *mut u32, n) };
        let s = unsafe { std::slice::from_raw_parts(other as *const Counts as *const u32, n) };
        for (a, b) in d.iter_mut().zip(s) {
            *a = a.wrapping_add(*b);
        }
    }
}

/// merge_prob (8.4.1).
fn merge_prob(pre: u8, ct0: u32, ct1: u32, count_sat: u32, max_update: u32) -> u8 {
    let den = ct0 + ct1;
    let prob = if den == 0 { 128 } else { ((ct0 as u64 * 256 + (den >> 1) as u64) / den as u64).clamp(1, 255) as u32 };
    let count = den.min(count_sat);
    let factor = max_update * count / count_sat;
    round2((pre as u32 * (256 - factor) + prob * factor) as i32, 8) as u8
}

/// merge_probs (8.4.2).
fn merge_probs(tree: &[i16], i: usize, probs: &mut [u8], counts: &[u32], count_sat: u32, max_update: u32) -> u32 {
    let s = tree[i];
    let left = if s <= 0 { counts[(-s) as usize] } else { merge_probs(tree, s as usize, probs, counts, count_sat, max_update) };
    let r = tree[i + 1];
    let right = if r <= 0 { counts[(-r) as usize] } else { merge_probs(tree, r as usize, probs, counts, count_sat, max_update) };
    probs[i >> 1] = merge_prob(probs[i >> 1], left, right, count_sat, max_update);
    left + right
}

fn adapt_probs(tree: &[i16], probs: &mut [u8], counts: &[u32]) {
    merge_probs(tree, 0, probs, counts, 20, 128);
}

fn adapt_prob(prob: &mut u8, counts: &[u32; 2]) {
    *prob = merge_prob(*prob, counts[0], counts[1], 20, 128);
}

// ---------------------------------------------------------------------------
// pictures

/// A decoded picture: planes padded to whole 64x64 superblocks.
#[derive(Clone)]
struct Pic {
    planes: [Vec<u16>; 3],
    stride: [usize; 3],
    width: usize,
    height: usize,
    ssx: u32,
    ssy: u32,
    bit_depth: u32,
}

impl Pic {
    fn new(width: usize, height: usize, ssx: u32, ssy: u32, bit_depth: u32) -> Pic {
        let aw = width.div_ceil(64) * 64;
        let ah = height.div_ceil(64) * 64;
        let mk = |w: usize, h: usize| vec![0u16; w * h];
        Pic {
            planes: [mk(aw, ah), mk(aw >> ssx, ah >> ssy), mk(aw >> ssx, ah >> ssy)],
            stride: [aw, aw >> ssx, aw >> ssx],
            width,
            height,
            ssx,
            ssy,
            bit_depth,
        }
    }

    /// The output picture (8.9), cropped to the frame size.
    fn to_frame(&self) -> Frame {
        let planes: Vec<Plane> = (0..3)
            .map(|p| {
                let (sx, sy) = if p == 0 { (0, 0) } else { (self.ssx, self.ssy) };
                let w = (self.width + sx as usize) >> sx;
                let h = (self.height + sy as usize) >> sy;
                let mut data = Vec::with_capacity(w * h);
                for y in 0..h {
                    let row = y * self.stride[p];
                    data.extend_from_slice(&self.planes[p][row..row + w]);
                }
                Plane { data, stride: w, width: w, height: h }
            })
            .collect();
        Frame { planes, width: self.width, height: self.height, bit_depth: self.bit_depth as u8, sub_x: self.ssx == 1, sub_y: self.ssy == 1 }
    }
}

// ---------------------------------------------------------------------------
// frame header

#[derive(Clone, Default)]
pub struct Hdr {
    pub frame_type: u32,
    pub last_frame_type: u32,
    pub show_frame: bool,
    pub error_res: bool,
    pub frame_is_intra: bool,
    pub refresh_flags: u8,
    pub reset_ctx: u32,
    pub ref_idx: [usize; 3],
    pub sign_bias: [u8; 4],
    pub allow_hp: bool,
    pub interp_filter: u8,
    pub refresh_ctx: bool,
    pub parallel: bool,
    pub ctx_idx: usize,
    pub width: usize,
    pub height: usize,
    pub bit_depth: u32,
    pub ssx: u32,
    pub ssy: u32,
    pub lf_level: i32,
    pub lf_sharpness: i32,
    pub lf_delta_enabled: bool,
    pub lf_ref_deltas: [i32; 4],
    pub lf_mode_deltas: [i32; 2],
    pub base_q: i32,
    pub dq_y_dc: i32,
    pub dq_uv_dc: i32,
    pub dq_uv_ac: i32,
    pub lossless: bool,
    pub seg_enabled: bool,
    pub seg_update_map: bool,
    pub seg_temporal: bool,
    pub seg_tree_probs: [u8; 7],
    pub seg_pred_probs: [u8; 3],
    pub seg_abs: bool,
    pub seg_feat_en: [[bool; 4]; 8],
    pub seg_feat: [[i32; 4]; 8],
    pub tile_cols_log2: u32,
    pub tile_rows_log2: u32,
    /// Bytes of the uncompressed header, and of the compressed one after it.
    pub head_len: usize,
    pub header_size: usize,
    pub tx_mode: u8,
    pub ref_mode: u8,
    pub comp_fixed: i8,
    pub comp_var: [i8; 2],
    pub use_prev_mvs: bool,
}

impl Hdr {
    /// (DC, AC) quantizers of a segment's luma and chroma (8.6.1).
    pub fn quantizers(&self, seg: usize) -> [(i32, i32); 2] {
        let bd = ((self.bit_depth - 8) >> 1) as usize;
        let qindex = if self.seg_enabled && self.seg_feat_en[seg][SEG_LVL_ALT_Q] {
            let d = self.seg_feat[seg][SEG_LVL_ALT_Q];
            clip3(0, 255, if self.seg_abs { d } else { self.base_q + d })
        } else {
            self.base_q
        };
        let dc = |b: i32| DC_QLOOKUP[bd][clip3(0, 255, b) as usize];
        let ac = |b: i32| AC_QLOOKUP[bd][clip3(0, 255, b) as usize];
        [(dc(qindex + self.dq_y_dc), ac(qindex)), (dc(qindex + self.dq_uv_dc), ac(qindex + self.dq_uv_ac))]
    }

    /// A segment's loop filter levels by reference and mode (8.8.1).
    pub fn filter_levels(&self, seg: usize) -> [[u8; 2]; 4] {
        if self.lf_level == 0 {
            return [[0; 2]; 4];
        }
        let n_shift = self.lf_level >> 5;
        let mut lvl_seg = self.lf_level;
        if self.seg_enabled && self.seg_feat_en[seg][SEG_LVL_ALT_L] {
            let d = self.seg_feat[seg][SEG_LVL_ALT_L];
            lvl_seg = clip3(0, 63, if self.seg_abs { d } else { d + self.lf_level });
        }
        if !self.lf_delta_enabled {
            return [[lvl_seg as u8; 2]; 4];
        }
        let level = |rf: usize, mode: i32| clip3(0, 63, lvl_seg + (self.lf_ref_deltas[rf] << n_shift) + (mode << n_shift)) as u8;
        // (Intra blocks have no mode of their own here.)
        std::array::from_fn(|rf| if rf == 0 { [level(0, 0); 2] } else { self.lf_mode_deltas.map(|m| level(rf, m)) })
    }
}

/// What a frame's uncompressed header says.
enum Head {
    /// Show the picture in this slot again.
    Show(usize),
    Frame(Box<Hdr>),
}

/// The VP9 decoder: frames in, shown pictures out.
pub struct Vp9Decoder {
    refs: [Option<Arc<Pic>>; 8],
    ctxs: Vec<Probs>,
    bit_depth: u32,
    ssx: u32,
    ssy: u32,
    lf_delta_enabled: bool,
    lf_ref_deltas: [i32; 4],
    lf_mode_deltas: [i32; 2],
    seg_abs: bool,
    seg_feat_en: [[bool; 4]; 8],
    seg_feat: [[i32; 4]; 8],
    last_frame_type: u32,
    sized: bool,
    last_w: usize,
    last_h: usize,
    last_show: bool,
    prev_seg_ids: Vec<u8>,
    prev_mvs: Vec<[Mv; 2]>,
    prev_refs: Vec<[i8; 2]>,
}

impl Default for Vp9Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Vp9Decoder {
    pub fn new() -> Vp9Decoder {
        Vp9Decoder {
            refs: Default::default(),
            ctxs: vec![Probs::defaults(); 4],
            bit_depth: 8,
            ssx: 1,
            ssy: 1,
            lf_delta_enabled: true,
            lf_ref_deltas: [1, 0, -1, -1],
            lf_mode_deltas: [0, 0],
            seg_abs: false,
            seg_feat_en: [[false; 4]; 8],
            seg_feat: [[0; 4]; 8],
            last_frame_type: 0,
            sized: false,
            last_w: 0,
            last_h: 0,
            last_show: false,
            prev_seg_ids: Vec::new(),
            prev_mvs: Vec::new(),
            prev_refs: Vec::new(),
        }
    }

    /// Decode one container packet (a frame or a superframe): the frames it
    /// shows, in order.
    pub fn decode(&mut self, data: &[u8]) -> Result<Vec<Frame>, String> {
        let mut out = Vec::new();
        for f in split_superframe(data) {
            if let Some(p) = self.decode_frame(f)? {
                out.push(p.to_frame());
            }
        }
        Ok(out)
    }

    /// Whether a packet starts with a key frame (for seeking).
    pub fn is_key_frame(data: &[u8]) -> bool {
        let f = split_superframe(data);
        let Some(d) = f.first() else { return false };
        let mut br = Bits { d, pos: 0 };
        if br.f(2) != 2 {
            return false;
        }
        let profile = br.f(1) | (br.f(1) << 1);
        if profile == 3 {
            br.f(1);
        }
        !br.b() && br.f(1) == 0
    }

    /// The colour of a stream from its first (key) frame: (color_space,
    /// full range, bit depth). color_space: 1 BT.601, 2 BT.709, 3 SMPTE 170,
    /// 4 SMPTE 240, 5 BT.2020, 7 sRGB, 0 unknown.
    pub fn color_info(data: &[u8]) -> Option<(u32, bool, u32)> {
        let f = split_superframe(data);
        let d = f.first()?;
        let mut br = Bits { d, pos: 0 };
        if br.f(2) != 2 {
            return None;
        }
        let profile = br.f(1) | (br.f(1) << 1);
        if profile == 3 {
            br.f(1);
        }
        if br.b() || br.f(1) != 0 {
            return None; // shows an earlier frame, or not a key frame
        }
        br.f(2); // show_frame, error_resilient_mode
        if Self::sync_code(&mut br).is_err() {
            return None;
        }
        let bit_depth = if profile >= 2 { if br.b() { 12 } else { 10 } } else { 8 };
        let cs = br.f(3);
        let full = if cs != 7 { br.b() } else { true };
        Some((cs, full, bit_depth))
    }

    fn color_config(&mut self, br: &mut Bits, profile: u32) -> Result<(), String> {
        self.bit_depth = if profile >= 2 { if br.b() { 12 } else { 10 } } else { 8 };
        let color_space = br.f(3);
        if color_space != 7 {
            br.f(1); // color_range
            if profile == 1 || profile == 3 {
                self.ssx = br.f(1);
                self.ssy = br.f(1);
                br.f(1);
            } else {
                self.ssx = 1;
                self.ssy = 1;
            }
        } else {
            if profile == 1 || profile == 3 {
                self.ssx = 0;
                self.ssy = 0;
                br.f(1);
            } else {
                return Err("VP9: RGB needs profile 1 or 3".into());
            }
        }
        Ok(())
    }

    /// compute_image_size (7.2.6).
    fn compute_image_size(&mut self, h: &mut Hdr) -> Result<(), String> {
        // (Checked before anything is sized from it: up to 65536 a side can be coded.)
        if !super::frame_size_ok(h.width, h.height) {
            return Err(format!("VP9 picture size {}x{} is out of range (damaged?)", h.width, h.height));
        }
        let same = self.sized && h.width == self.last_w && h.height == self.last_h;
        let mi = (h.width.div_ceil(64) * 8) * (h.height.div_ceil(64) * 8);
        if !same {
            self.prev_seg_ids = vec![0; mi];
            self.prev_mvs = vec![[ZERO_MV; 2]; mi];
            self.prev_refs = vec![[INTRA_FRAME, NONE]; mi];
        }
        h.use_prev_mvs = same && self.last_show && !h.error_res && !h.frame_is_intra;
        self.sized = true;
        self.last_w = h.width;
        self.last_h = h.height;
        self.last_show = h.show_frame;
        Ok(())
    }

    fn frame_size(&mut self, br: &mut Bits, h: &mut Hdr) -> Result<(), String> {
        h.width = br.f(16) as usize + 1;
        h.height = br.f(16) as usize + 1;
        self.compute_image_size(h)
    }

    fn render_size(br: &mut Bits) {
        if br.b() {
            br.f(16);
            br.f(16);
        }
    }

    fn sync_code(br: &mut Bits) -> Result<(), String> {
        if br.f(8) != 0x49 || br.f(8) != 0x83 || br.f(8) != 0x42 {
            return Err("VP9: bad frame sync code".into());
        }
        Ok(())
    }

    /// The uncompressed header (6.2), and what it changes in the decoder.
    fn read_header(&mut self, data: &[u8]) -> Result<Head, String> {
        let mut br = Bits { d: data, pos: 0 };
        let mut h = Hdr::default();
        if br.f(2) != 2 {
            return Err("VP9: bad frame marker".into());
        }
        let profile = br.f(1) | (br.f(1) << 1);
        if profile == 3 {
            br.f(1);
        }
        if br.b() {
            // show_existing_frame
            let idx = br.f(3) as usize;
            return Ok(Head::Show(idx));
        }
        h.last_frame_type = self.last_frame_type;
        h.frame_type = br.f(1);
        self.last_frame_type = h.frame_type;
        h.show_frame = br.b();
        h.error_res = br.b();
        if h.frame_type == 0 {
            Self::sync_code(&mut br)?;
            self.color_config(&mut br, profile)?;
            h.frame_is_intra = true;
            h.refresh_flags = 0xFF;
            self.frame_size(&mut br, &mut h)?;
            Self::render_size(&mut br);
        } else {
            let intra_only = if !h.show_frame { br.b() } else { false };
            h.frame_is_intra = intra_only;
            h.reset_ctx = if !h.error_res { br.f(2) } else { 0 };
            if intra_only {
                Self::sync_code(&mut br)?;
                if profile > 0 {
                    self.color_config(&mut br, profile)?;
                } else {
                    self.bit_depth = 8;
                    self.ssx = 1;
                    self.ssy = 1;
                }
                h.refresh_flags = br.f(8) as u8;
                self.frame_size(&mut br, &mut h)?;
                Self::render_size(&mut br);
            } else {
                h.refresh_flags = br.f(8) as u8;
                for i in 0..3 {
                    h.ref_idx[i] = br.f(3) as usize;
                    h.sign_bias[1 + i] = br.f(1) as u8;
                }
                // frame_size_with_refs
                let mut found = false;
                for i in 0..3 {
                    if br.b() {
                        let r = self.refs[h.ref_idx[i]].as_ref().ok_or("VP9: missing reference frame")?;
                        h.width = r.width;
                        h.height = r.height;
                        found = true;
                        break;
                    }
                }
                if found {
                    self.compute_image_size(&mut h)?;
                } else {
                    self.frame_size(&mut br, &mut h)?;
                }
                Self::render_size(&mut br);
                h.allow_hp = br.b();
                h.interp_filter = if br.b() { SWITCHABLE } else { LITERAL_TO_TYPE[br.f(2) as usize] };
            }
        }
        h.bit_depth = self.bit_depth;
        h.ssx = self.ssx;
        h.ssy = self.ssy;
        if !h.error_res {
            h.refresh_ctx = br.b();
            h.parallel = br.b();
        } else {
            h.refresh_ctx = false;
            h.parallel = true;
        }
        h.ctx_idx = br.f(2) as usize;
        if h.frame_is_intra || h.error_res {
            // setup_past_independence
            self.seg_feat_en = [[false; 4]; 8];
            self.seg_feat = [[0; 4]; 8];
            self.seg_abs = false;
            self.prev_seg_ids.iter_mut().for_each(|s| *s = 0);
            self.lf_delta_enabled = true;
            self.lf_ref_deltas = [1, 0, -1, -1];
            self.lf_mode_deltas = [0, 0];
            h.sign_bias = [0; 4];
            if h.frame_type == 0 || h.error_res || h.reset_ctx == 3 {
                for c in self.ctxs.iter_mut() {
                    *c = Probs::defaults();
                }
            } else if h.reset_ctx == 2 {
                self.ctxs[h.ctx_idx] = Probs::defaults();
            }
            h.ctx_idx = 0;
        }
        // loop_filter_params
        h.lf_level = br.f(6) as i32;
        h.lf_sharpness = br.f(3) as i32;
        self.lf_delta_enabled = br.b();
        if self.lf_delta_enabled && br.b() {
            for i in 0..4 {
                if br.b() {
                    self.lf_ref_deltas[i] = br.s(6);
                }
            }
            for i in 0..2 {
                if br.b() {
                    self.lf_mode_deltas[i] = br.s(6);
                }
            }
        }
        h.lf_delta_enabled = self.lf_delta_enabled;
        h.lf_ref_deltas = self.lf_ref_deltas;
        h.lf_mode_deltas = self.lf_mode_deltas;
        // quantization_params
        h.base_q = br.f(8) as i32;
        let mut delta_q = || if br.b() { br.s(4) } else { 0 };
        h.dq_y_dc = delta_q();
        h.dq_uv_dc = delta_q();
        h.dq_uv_ac = delta_q();
        h.lossless = h.base_q == 0 && h.dq_y_dc == 0 && h.dq_uv_dc == 0 && h.dq_uv_ac == 0;
        // segmentation_params
        h.seg_enabled = br.b();
        h.seg_tree_probs = [255; 7];
        h.seg_pred_probs = [255; 3];
        if h.seg_enabled {
            h.seg_update_map = br.b();
            if h.seg_update_map {
                let read_prob = |br: &mut Bits| if br.b() { br.f(8) as u8 } else { 255 };
                for i in 0..7 {
                    h.seg_tree_probs[i] = read_prob(&mut br);
                }
                h.seg_temporal = br.b();
                for i in 0..3 {
                    h.seg_pred_probs[i] = if h.seg_temporal { read_prob(&mut br) } else { 255 };
                }
            }
            if br.b() {
                self.seg_abs = br.b();
                for i in 0..8 {
                    for j in 0..4 {
                        let mut v = 0;
                        let en = br.b();
                        self.seg_feat_en[i][j] = en;
                        if en {
                            v = br.f(SEG_FEATURE_BITS[j]) as i32;
                            if SEG_FEATURE_SIGNED[j] && br.b() {
                                v = -v;
                            }
                        }
                        self.seg_feat[i][j] = v;
                    }
                }
            }
        }
        h.seg_abs = self.seg_abs;
        h.seg_feat_en = self.seg_feat_en;
        h.seg_feat = self.seg_feat;
        // tile_info
        let sb64_cols = h.width.div_ceil(64) as u32;
        let mut min_log2 = 0;
        while (64u32 << min_log2) < sb64_cols {
            min_log2 += 1;
        }
        let mut max_log2 = 1;
        while (sb64_cols >> max_log2) >= 4 {
            max_log2 += 1;
        }
        max_log2 -= 1;
        h.tile_cols_log2 = min_log2;
        while h.tile_cols_log2 < max_log2 {
            if br.b() {
                h.tile_cols_log2 += 1;
            } else {
                break;
            }
        }
        h.tile_rows_log2 = br.f(1);
        if h.tile_rows_log2 == 1 {
            h.tile_rows_log2 += br.f(1);
        }
        h.header_size = br.f(16) as usize;
        let start = br.pos.div_ceil(8);
        if start > data.len() {
            return Err("VP9: frame header cut short".into());
        }
        if h.header_size == 0 {
            return Err("VP9: no compressed header".into());
        }
        if start + h.header_size > data.len() {
            return Err("VP9: compressed header cut short".into());
        }
        if !h.frame_is_intra {
            for i in 0..3 {
                let r = self.refs[h.ref_idx[i]].as_ref().ok_or("VP9: missing reference frame")?;
                if 2 * h.width < r.width || 2 * h.height < r.height || h.width > 16 * r.width || h.height > 16 * r.height {
                    return Err("VP9: reference frame size out of range".into());
                }
                if r.bit_depth != h.bit_depth || r.ssx != h.ssx || r.ssy != h.ssy {
                    return Err("VP9: reference frame format differs".into());
                }
            }
        }

        h.head_len = start;
        Ok(Head::Frame(Box::new(h)))
    }

    /// Decode one frame; returns the picture it shows (if any).
    fn decode_frame(&mut self, data: &[u8]) -> Result<Option<Arc<Pic>>, String> {
        let mut h = match self.read_header(data)? {
            Head::Show(idx) => return Ok(Some(self.refs[idx].clone().ok_or("VP9: missing frame to show")?)),
            Head::Frame(h) => *h,
        };
        let start = h.head_len;
        if cfg!(test) && std::env::var_os("TIEPHOID_VP9_DEBUG").is_some() {
            eprintln!(
                "frame type {} intra {} show {} {}x{} q {} lf {} sharp {} tiles {}x{} interp {} err {} par {}",
                h.frame_type, h.frame_is_intra, h.show_frame, h.width, h.height, h.base_q, h.lf_level, h.lf_sharpness, h.tile_cols_log2, h.tile_rows_log2, h.interp_filter, h.error_res, h.parallel
            );
        }

        // compressed header
        let mut probs = self.ctxs[h.ctx_idx].clone();
        {
            let mut bd = BoolDec::new(&data[start..start + h.header_size])?;
            compressed_header(&mut bd, &mut h, &mut probs);
        }
        if cfg!(test) && std::env::var_os("TIEPHOID_VP9_DEBUG").is_some() {
            eprintln!("  seg {} map {} temporal {} ref_mode {} tx_mode {} hp {}", h.seg_enabled, h.seg_update_map, h.seg_temporal, h.ref_mode, h.tx_mode, h.allow_hp);
        }

        // tiles
        let tiles = &data[start + h.header_size..];
        let (pic, counts, mi_refs, mi_mvs, seg_ids) = {
            let mut fd = Fd::new(&h, &probs, &self.refs, &self.prev_mvs, &self.prev_refs, &self.prev_seg_ids);
            let t0 = std::time::Instant::now();
            fd.decode_tiles(tiles)?;
            let t1 = std::time::Instant::now();
            fd.loop_filter();
            if cfg!(test) && std::env::var_os("TIEPHOID_VP9_PROF").is_some() {
                eprintln!("tiles {:.1} ms, loop filter {:.1} ms", (t1 - t0).as_secs_f64() * 1e3, t1.elapsed().as_secs_f64() * 1e3);
            }
            let mvs = fd.sub_mvs.iter().map(|m| [m[0][3], m[1][3]]).collect::<Vec<_>>();
            (fd.pic, fd.c, fd.ref_frames, mvs, fd.seg_ids)
        };

        // refresh_probs
        if !h.error_res && !h.parallel {
            let pre = &self.ctxs[h.ctx_idx];
            probs.load_probs(pre);
            adapt_coef_probs(&h, &mut probs, &counts);
            if !h.frame_is_intra {
                probs.load_probs2(pre);
                adapt_noncoef_probs(&h, &mut probs, &counts);
            }
        }
        if h.refresh_ctx {
            self.ctxs[h.ctx_idx] = probs;
        }

        if h.seg_enabled && h.seg_update_map {
            self.prev_seg_ids = seg_ids;
        }
        self.prev_mvs = mi_mvs;
        self.prev_refs = mi_refs;
        let pic = Arc::new(pic);
        for i in 0..8 {
            if (h.refresh_flags >> i) & 1 == 1 {
                self.refs[i] = Some(pic.clone());
            }
        }
        Ok(if h.show_frame { Some(pic) } else { None })
    }
}

/// The frames of a packet (Annex B): a superframe's, or the packet itself.
fn split_superframe(data: &[u8]) -> Vec<&[u8]> {
    let n = data.len();
    if n > 0 {
        let last = data[n - 1];
        if last & 0xe0 == 0xc0 {
            let frames = (last & 7) as usize + 1;
            let sz_bytes = ((last >> 3) & 3) as usize + 1;
            let index = 2 + frames * sz_bytes;
            if n >= index && data[n - index] == last {
                let mut out = Vec::with_capacity(frames);
                let mut pos = 0;
                let mut p = n - index + 1;
                for _ in 0..frames {
                    let mut sz = 0usize;
                    for b in 0..sz_bytes {
                        sz |= (data[p + b] as usize) << (8 * b);
                    }
                    p += sz_bytes;
                    if pos + sz > n - index {
                        break;
                    }
                    if sz > 0 {
                        out.push(&data[pos..pos + sz]);
                    }
                    pos += sz;
                }
                return out;
            }
        }
    }
    vec![data]
}

// ---------------------------------------------------------------------------
// compressed header (6.3)

fn inv_recenter_nonneg(v: u32, m: u32) -> u32 {
    if v > 2 * m {
        v
    } else if v & 1 == 1 {
        m - ((v + 1) >> 1)
    } else {
        m + (v >> 1)
    }
}

fn decode_term_subexp(bd: &mut BoolDec) -> u32 {
    if bd.lit(1) == 0 {
        return bd.lit(4);
    }
    if bd.lit(1) == 0 {
        return bd.lit(4) + 16;
    }
    if bd.lit(1) == 0 {
        return bd.lit(5) + 32;
    }
    let v = bd.lit(7);
    if v < 65 {
        return v + 64;
    }
    let bit = bd.lit(1);
    (v << 1) - 1 + bit
}

fn diff_update_prob(bd: &mut BoolDec, prob: &mut u8) {
    if bd.read(252) {
        let delta = decode_term_subexp(bd) as usize;
        let v = INV_MAP_TABLE[delta.min(254)] as u32;
        let m = *prob as u32 - 1;
        *prob = if (m << 1) <= 255 { 1 + inv_recenter_nonneg(v, m) } else { 255 - inv_recenter_nonneg(v, 255 - 1 - m) } as u8;
    }
}

fn update_mv_prob(bd: &mut BoolDec, prob: &mut u8) {
    if bd.read(252) {
        *prob = ((bd.lit(7) << 1) | 1) as u8;
    }
}

fn compressed_header(bd: &mut BoolDec, h: &mut Hdr, p: &mut Probs) {
    // read_tx_mode
    h.tx_mode = if h.lossless {
        0
    } else {
        let mut m = bd.lit(2) as u8;
        if m == ALLOW_32X32 {
            m += bd.lit(1) as u8;
        }
        m
    };
    if h.tx_mode == TX_MODE_SELECT {
        for i in 0..2 {
            for j in 0..1 {
                diff_update_prob(bd, &mut p.tx[1][i][j]);
            }
        }
        for i in 0..2 {
            for j in 0..2 {
                diff_update_prob(bd, &mut p.tx[2][i][j]);
            }
        }
        for i in 0..2 {
            for j in 0..3 {
                diff_update_prob(bd, &mut p.tx[3][i][j]);
            }
        }
    }
    // read_coef_probs
    let max_tx = TX_MODE_TO_BIGGEST_TX_SIZE[h.tx_mode as usize] as usize;
    for tx in 0..=max_tx {
        if bd.lit(1) == 1 {
            for i in 0..2 {
                for j in 0..2 {
                    for k in 0..6 {
                        let max_l = if k == 0 { 3 } else { 6 };
                        for l in 0..max_l {
                            for m in 0..3 {
                                diff_update_prob(bd, &mut p.coef[tx][i][j][k][l][m]);
                            }
                        }
                    }
                }
            }
        }
    }
    for i in 0..3 {
        diff_update_prob(bd, &mut p.skip[i]);
    }
    if !h.frame_is_intra {
        for i in 0..7 {
            for j in 0..3 {
                diff_update_prob(bd, &mut p.inter_mode[i][j]);
            }
        }
        if h.interp_filter == SWITCHABLE {
            for j in 0..4 {
                for i in 0..2 {
                    diff_update_prob(bd, &mut p.interp_filter[j][i]);
                }
            }
        }
        for i in 0..4 {
            diff_update_prob(bd, &mut p.is_inter[i]);
        }
        // frame_reference_mode
        let compound_allowed = (1..3).any(|i| h.sign_bias[i + 1] != h.sign_bias[1]);
        h.ref_mode = SINGLE_REFERENCE;
        if compound_allowed && bd.lit(1) == 1 {
            h.ref_mode = if bd.lit(1) == 0 { COMPOUND_REFERENCE } else { REFERENCE_MODE_SELECT };
            // setup_compound_reference_mode
            let sb = &h.sign_bias;
            if sb[1] == sb[2] {
                h.comp_fixed = ALTREF_FRAME;
                h.comp_var = [LAST_FRAME, GOLDEN_FRAME];
            } else if sb[1] == sb[3] {
                h.comp_fixed = GOLDEN_FRAME;
                h.comp_var = [LAST_FRAME, ALTREF_FRAME];
            } else {
                h.comp_fixed = LAST_FRAME;
                h.comp_var = [GOLDEN_FRAME, ALTREF_FRAME];
            }
        }
        // frame_reference_mode_probs
        if h.ref_mode == REFERENCE_MODE_SELECT {
            for i in 0..5 {
                diff_update_prob(bd, &mut p.comp_mode[i]);
            }
        }
        if h.ref_mode != COMPOUND_REFERENCE {
            for i in 0..5 {
                diff_update_prob(bd, &mut p.single_ref[i][0]);
                diff_update_prob(bd, &mut p.single_ref[i][1]);
            }
        }
        if h.ref_mode != SINGLE_REFERENCE {
            for i in 0..5 {
                diff_update_prob(bd, &mut p.comp_ref[i]);
            }
        }
        for i in 0..4 {
            for j in 0..9 {
                diff_update_prob(bd, &mut p.y_mode[i][j]);
            }
        }
        for i in 0..16 {
            for j in 0..3 {
                diff_update_prob(bd, &mut p.partition[i][j]);
            }
        }
        // mv_probs
        for j in 0..3 {
            update_mv_prob(bd, &mut p.mv_joint[j]);
        }
        for i in 0..2 {
            update_mv_prob(bd, &mut p.mv_sign[i]);
            for j in 0..10 {
                update_mv_prob(bd, &mut p.mv_class[i][j]);
            }
            update_mv_prob(bd, &mut p.mv_class0_bit[i]);
            for j in 0..10 {
                update_mv_prob(bd, &mut p.mv_bits[i][j]);
            }
        }
        for i in 0..2 {
            for j in 0..2 {
                for k in 0..3 {
                    update_mv_prob(bd, &mut p.mv_class0_fr[i][j][k]);
                }
            }
            for k in 0..3 {
                update_mv_prob(bd, &mut p.mv_fr[i][k]);
            }
        }
        if h.allow_hp {
            for i in 0..2 {
                update_mv_prob(bd, &mut p.mv_class0_hp[i]);
                update_mv_prob(bd, &mut p.mv_hp[i]);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// probability adaptation (8.4.3, 8.4.4)

fn adapt_coef_probs(h: &Hdr, p: &mut Probs, c: &Counts) {
    let update_factor = if h.frame_is_intra || h.last_frame_type != 0 { 112 } else { 128 };
    for t in 0..4 {
        for i in 0..2 {
            for j in 0..2 {
                for k in 0..6 {
                    let max_l = if k == 0 { 3 } else { 6 };
                    for l in 0..max_l {
                        merge_probs(&TREE_SMALL_TOKEN, 2, &mut p.coef[t][i][j][k][l], &c.token[t][i][j][k][l], 24, update_factor);
                        merge_probs(&TREE_BINARY, 0, &mut p.coef[t][i][j][k][l], &c.more_coefs[t][i][j][k][l], 24, update_factor);
                    }
                }
            }
        }
    }
}

fn adapt_noncoef_probs(h: &Hdr, p: &mut Probs, c: &Counts) {
    for i in 0..4 {
        adapt_prob(&mut p.is_inter[i], &c.is_inter[i]);
    }
    for i in 0..5 {
        adapt_prob(&mut p.comp_mode[i], &c.comp_mode[i]);
    }
    for i in 0..5 {
        adapt_prob(&mut p.comp_ref[i], &c.comp_ref[i]);
    }
    for i in 0..5 {
        for j in 0..2 {
            adapt_prob(&mut p.single_ref[i][j], &c.single_ref[i][j]);
        }
    }
    for i in 0..7 {
        adapt_probs(&TREE_INTER_MODE, &mut p.inter_mode[i], &c.inter_mode[i]);
    }
    for i in 0..4 {
        adapt_probs(&TREE_INTRA_MODE, &mut p.y_mode[i], &c.intra_mode[i]);
    }
    for i in 0..10 {
        adapt_probs(&TREE_INTRA_MODE, &mut p.uv_mode[i], &c.uv_mode[i]);
    }
    for i in 0..16 {
        adapt_probs(&TREE_PARTITION, &mut p.partition[i], &c.partition[i]);
    }
    for i in 0..3 {
        adapt_prob(&mut p.skip[i], &c.skip[i]);
    }
    if h.interp_filter == SWITCHABLE {
        for i in 0..4 {
            adapt_probs(&TREE_INTERP, &mut p.interp_filter[i], &c.interp_filter[i]);
        }
    }
    if h.tx_mode == TX_MODE_SELECT {
        for i in 0..2 {
            adapt_probs(&TREE_TX8, &mut p.tx[1][i], &c.tx[1][i]);
            adapt_probs(&TREE_TX16, &mut p.tx[2][i], &c.tx[2][i]);
            adapt_probs(&TREE_TX32, &mut p.tx[3][i], &c.tx[3][i]);
        }
    }
    adapt_probs(&TREE_MV_JOINT, &mut p.mv_joint, &c.mv_joint);
    for i in 0..2 {
        adapt_prob(&mut p.mv_sign[i], &c.mv_sign[i]);
        adapt_probs(&TREE_MV_CLASS, &mut p.mv_class[i], &c.mv_class[i]);
        adapt_prob(&mut p.mv_class0_bit[i], &c.mv_class0_bit[i]);
        for j in 0..10 {
            adapt_prob(&mut p.mv_bits[i][j], &c.mv_bits[i][j]);
        }
        for j in 0..2 {
            adapt_probs(&TREE_MV_FR, &mut p.mv_class0_fr[i][j], &c.mv_class0_fr[i][j]);
        }
        adapt_probs(&TREE_MV_FR, &mut p.mv_fr[i], &c.mv_fr[i]);
        if h.allow_hp {
            adapt_prob(&mut p.mv_class0_hp[i], &c.mv_class0_hp[i]);
            adapt_prob(&mut p.mv_hp[i], &c.mv_hp[i]);
        }
    }
}

// ---------------------------------------------------------------------------
// frame decoding

/// The block being decoded (mode info and motion vector prediction state).
#[derive(Clone, Default)]
struct Blk {
    mi_row: usize,
    mi_col: usize,
    mi_size: u8,
    avail_u: bool,
    avail_l: bool,
    segment_id: usize,
    skip: bool,
    tx_size: usize,
    is_inter: bool,
    y_mode: u8,
    sub_modes: [u8; 4],
    uv_mode: u8,
    ref_frame: [i8; 2],
    interp_filter: u8,
    block_mvs: [[Mv; 4]; 2],
    mv: [Mv; 2],
    left_ref: [i8; 2],
    above_ref: [i8; 2],
    left_intra: bool,
    above_intra: bool,
    left_single: bool,
    above_single: bool,
    nearest: [Mv; 2],
    near: [Mv; 2],
    best: [Mv; 2],
    mode_context: [u8; 4],
    ref_list: [Mv; 2],
    ref_count: usize,
}

struct Fd<'a> {
    h: &'a Hdr,
    p: &'a Probs,
    refs: &'a [Option<Arc<Pic>>; 8],
    prev_mvs: &'a [[Mv; 2]],
    prev_refs: &'a [[i8; 2]],
    prev_seg: &'a [u8],
    c: Box<Counts>,
    pic: Pic,
    mi_cols: usize,
    mi_rows: usize,
    stride: usize,
    mi_sizes: Vec<u8>,
    skips: Vec<u8>,
    tx_sizes: Vec<u8>,
    y_modes: Vec<u8>,
    seg_ids: Vec<u8>,
    ref_frames: Vec<[i8; 2]>,
    interp_filters: Vec<u8>,
    sub_mvs: Vec<[[Mv; 4]; 2]>,
    sub_modes: Vec<[u8; 4]>,
    above_nz: [Vec<u8>; 3],
    left_nz: [[u8; 16]; 3],
    above_part: Vec<u8>,
    left_part: [u8; 8],
    above_segp: Vec<u8>,
    left_segp: [u8; 8],
    col_start: usize,
    col_end: usize,
    b: Blk,
    coefs: Vec<i32>,
    tcache: Vec<u8>,
    /// Per segment: (dc, ac) quantizers for luma and chroma.
    quant: [[(i32, i32); 2]; 8],
}

impl<'a> Fd<'a> {
    fn new(h: &'a Hdr, p: &'a Probs, refs: &'a [Option<Arc<Pic>>; 8], prev_mvs: &'a [[Mv; 2]], prev_refs: &'a [[i8; 2]], prev_seg: &'a [u8]) -> Fd<'a> {
        let mi_cols = (h.width + 7) >> 3;
        let mi_rows = (h.height + 7) >> 3;
        let stride = h.width.div_ceil(64) * 8;
        let rows = h.height.div_ceil(64) * 8;
        let n = stride * rows;
        let quant = std::array::from_fn(|seg| h.quantizers(seg));
        Fd {
            h,
            p,
            refs,
            prev_mvs,
            prev_refs,
            prev_seg,
            c: Box::default(),
            pic: Pic::new(h.width, h.height, h.ssx, h.ssy, h.bit_depth),
            mi_cols,
            mi_rows,
            stride,
            mi_sizes: vec![0; n],
            skips: vec![0; n],
            tx_sizes: vec![0; n],
            y_modes: vec![0; n],
            seg_ids: vec![0; n],
            ref_frames: vec![[INTRA_FRAME, NONE]; n],
            interp_filters: vec![0; n],
            sub_mvs: vec![[[ZERO_MV; 4]; 2]; n],
            sub_modes: vec![[0; 4]; n],
            above_nz: [vec![0; stride * 2], vec![0; stride * 2], vec![0; stride * 2]],
            left_nz: [[0; 16]; 3],
            above_part: vec![0; stride],
            left_part: [0; 8],
            above_segp: vec![0; stride],
            left_segp: [0; 8],
            col_start: 0,
            col_end: 0,
            b: Blk::default(),
            coefs: vec![0; 1024],
            tcache: vec![0; 1024],
            quant,
        }
    }

    #[inline]
    fn subs(&self, plane: usize) -> (u32, u32) {
        if plane == 0 {
            (0, 0)
        } else {
            (self.h.ssx, self.h.ssy)
        }
    }

    #[inline]
    fn mi(&self, r: usize, c: usize) -> usize {
        r * self.stride + c
    }

    fn seg_feature_active(&self, feature: usize) -> bool {
        self.h.seg_enabled && self.h.seg_feat_en[self.b.segment_id][feature]
    }

    /// decode_tiles (6.4). Tile columns in a row run on their own threads when
    /// more than one column and the worker pool has room (disjoint plane / MI writes).
    fn decode_tiles(&mut self, data: &[u8]) -> Result<(), String> {
        let tile_cols = 1usize << self.h.tile_cols_log2;
        let tile_rows = 1usize << self.h.tile_rows_log2;
        let offset = |n: usize, mis: usize, log2: u32| (((n * mis.div_ceil(8)) >> log2) << 3).min(mis);
        // Gather every tile's payload and MI bounds first.
        let mut pos = 0;
        let mut tiles: Vec<(usize, usize, usize, usize, usize, usize)> = Vec::with_capacity(tile_cols * tile_rows);
        // (tr, tc, row_start, row_end, col_start, col_end) + byte range stored parallel
        let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(tile_cols * tile_rows);
        for tr in 0..tile_rows {
            for tc in 0..tile_cols {
                let last = tr == tile_rows - 1 && tc == tile_cols - 1;
                let size = if last {
                    data.len() - pos
                } else {
                    if pos + 4 > data.len() {
                        return Err("VP9: tile size cut short".into());
                    }
                    let s = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
                    pos += 4;
                    s
                };
                if pos + size > data.len() {
                    return Err("VP9: tile cut short".into());
                }
                let row_start = offset(tr, self.mi_rows, self.h.tile_rows_log2);
                let row_end = offset(tr + 1, self.mi_rows, self.h.tile_rows_log2);
                let col_start = offset(tc, self.mi_cols, self.h.tile_cols_log2);
                let col_end = offset(tc + 1, self.mi_cols, self.h.tile_cols_log2);
                tiles.push((tr, tc, row_start, row_end, col_start, col_end));
                ranges.push((pos, size));
                pos += size;
            }
        }
        let parallel = tile_cols > 1 && super::pool::threads() > 1;
        for tr in 0..tile_rows {
            let row: Vec<usize> = (0..tile_cols).map(|tc| tr * tile_cols + tc).collect();
            if !parallel || row.len() == 1 {
                for &i in &row {
                    let (_, _, row_start, row_end, col_start, col_end) = tiles[i];
                    let (p0, sz) = ranges[i];
                    self.decode_one_tile(&data[p0..p0 + sz], row_start, row_end, col_start, col_end)?;
                }
                continue;
            }
            self.decode_tile_row_parallel(data, &tiles, &ranges, &row)?;
        }
        Ok(())
    }

    /// One tile: reset left contexts each superblock row, decode its partitions.
    fn decode_one_tile(&mut self, data: &[u8], row_start: usize, row_end: usize, col_start: usize, col_end: usize) -> Result<(), String> {
        self.col_start = col_start;
        self.col_end = col_end;
        let mut bd = BoolDec::new(data)?;
        for r in (row_start..row_end).step_by(8) {
            self.left_nz = [[0; 16]; 3];
            self.left_part = [0; 8];
            self.left_segp = [0; 8];
            for c in (col_start..col_end).step_by(8) {
                self.decode_partition(&mut bd, r, c, BLOCK_64X64)?;
            }
        }
        Ok(())
    }

    /// Tile columns of one row on their own threads. Planes and MI/above buffers
    /// are shared (disjoint column writes); only symbol counts are merged after.
    fn decode_tile_row_parallel(&mut self, data: &[u8], tiles: &[(usize, usize, usize, usize, usize, usize)], ranges: &[(usize, usize)], row: &[usize]) -> Result<(), String> {
        /// Raw views of the parent frame buffers (one writer per tile column).
        struct Share {
            planes: [(*mut u16, usize, usize); 3],
            strides: [usize; 3],
            mi_sizes: (*mut u8, usize),
            skips: (*mut u8, usize),
            tx_sizes: (*mut u8, usize),
            y_modes: (*mut u8, usize),
            seg_ids: (*mut u8, usize),
            ref_frames: (*mut [i8; 2], usize),
            interp_filters: (*mut u8, usize),
            sub_mvs: (*mut [[Mv; 4]; 2], usize),
            sub_modes: (*mut [u8; 4], usize),
            above_nz: [(*mut u8, usize); 3],
            above_part: (*mut u8, usize),
            above_segp: (*mut u8, usize),
        }
        /// A tile's decoder working in the parent's buffers: they are taken out again, not freed.
        struct Lent<'a>(Fd<'a>);
        impl Drop for Lent<'_> {
            fn drop(&mut self) {
                use std::mem::{forget, take};
                let w = &mut self.0;
                for i in 0..3 {
                    forget(take(&mut w.pic.planes[i]));
                    forget(take(&mut w.above_nz[i]));
                }
                forget(take(&mut w.mi_sizes));
                forget(take(&mut w.skips));
                forget(take(&mut w.tx_sizes));
                forget(take(&mut w.y_modes));
                forget(take(&mut w.seg_ids));
                forget(take(&mut w.ref_frames));
                forget(take(&mut w.interp_filters));
                forget(take(&mut w.sub_mvs));
                forget(take(&mut w.sub_modes));
                forget(take(&mut w.above_part));
                forget(take(&mut w.above_segp));
            }
        }
        // SAFETY: each tile column writes only its own MI/x range; threads join before reuse.
        unsafe impl Send for Share {}
        unsafe impl Sync for Share {}
        let share = Share {
            planes: std::array::from_fn(|i| (self.pic.planes[i].as_mut_ptr(), self.pic.planes[i].len(), self.pic.planes[i].capacity())),
            strides: self.pic.stride,
            mi_sizes: (self.mi_sizes.as_mut_ptr(), self.mi_sizes.len()),
            skips: (self.skips.as_mut_ptr(), self.skips.len()),
            tx_sizes: (self.tx_sizes.as_mut_ptr(), self.tx_sizes.len()),
            y_modes: (self.y_modes.as_mut_ptr(), self.y_modes.len()),
            seg_ids: (self.seg_ids.as_mut_ptr(), self.seg_ids.len()),
            ref_frames: (self.ref_frames.as_mut_ptr(), self.ref_frames.len()),
            interp_filters: (self.interp_filters.as_mut_ptr(), self.interp_filters.len()),
            sub_mvs: (self.sub_mvs.as_mut_ptr(), self.sub_mvs.len()),
            sub_modes: (self.sub_modes.as_mut_ptr(), self.sub_modes.len()),
            above_nz: std::array::from_fn(|i| (self.above_nz[i].as_mut_ptr(), self.above_nz[i].len())),
            above_part: (self.above_part.as_mut_ptr(), self.above_part.len()),
            above_segp: (self.above_segp.as_mut_ptr(), self.above_segp.len()),
        };

        let h = self.h;
        let p = self.p;
        let refs = self.refs;
        let prev_mvs = self.prev_mvs;
        let prev_refs = self.prev_refs;
        let prev_seg = self.prev_seg;
        let pic_w = self.pic.width;
        let pic_h = self.pic.height;
        let ssx = self.pic.ssx;
        let ssy = self.pic.ssy;
        let bit_depth = self.pic.bit_depth;

        let mut outs: Vec<Result<Box<Counts>, String>> = Vec::with_capacity(row.len());
        std::thread::scope(|s| {
            let mut handles = Vec::with_capacity(row.len());
            for &idx in row {
                let (_, _, row_start, row_end, col_start, col_end) = tiles[idx];
                let (p0, sz) = ranges[idx];
                let tile_data = &data[p0..p0 + sz];
                let share = &share;
                handles.push(s.spawn(move || -> Result<Box<Counts>, String> {
                    // (Its Drop gives the parent's buffers back however the tile ends: a damaged
                    // tile's error or panic must not free them.)
                    let mut guard = Lent(Fd::new(h, p, refs, prev_mvs, prev_refs, prev_seg));
                    let w = &mut guard.0;
                    // Point every shared buffer at the parent frame; free the worker's copies.
                    for i in 0..3 {
                        let (ptr, len, cap) = share.planes[i];
                        let own = std::mem::replace(&mut w.pic.planes[i], unsafe { Vec::from_raw_parts(ptr, len, cap) });
                        drop(own);
                        w.pic.stride[i] = share.strides[i];
                    }
                    w.pic.width = pic_w;
                    w.pic.height = pic_h;
                    w.pic.ssx = ssx;
                    w.pic.ssy = ssy;
                    w.pic.bit_depth = bit_depth;
                    macro_rules! adopt {
                        ($field:ident) => {{
                            let (ptr, len) = share.$field;
                            let own = std::mem::replace(&mut w.$field, unsafe { Vec::from_raw_parts(ptr, len, len) });
                            drop(own);
                        }};
                    }
                    adopt!(mi_sizes);
                    adopt!(skips);
                    adopt!(tx_sizes);
                    adopt!(y_modes);
                    adopt!(seg_ids);
                    adopt!(ref_frames);
                    adopt!(interp_filters);
                    adopt!(sub_mvs);
                    adopt!(sub_modes);
                    adopt!(above_part);
                    adopt!(above_segp);
                    for i in 0..3 {
                        let (ptr, len) = share.above_nz[i];
                        let own = std::mem::replace(&mut w.above_nz[i], unsafe { Vec::from_raw_parts(ptr, len, len) });
                        drop(own);
                    }
                    w.decode_one_tile(tile_data, row_start, row_end, col_start, col_end)?;
                    Ok(std::mem::take(&mut w.c))
                }));
            }
            for h in handles {
                outs.push(h.join().unwrap_or_else(|_| Err("a VP9 tile thread failed".into())));
            }
        });
        for out in outs {
            self.c.add_from(&*out?);
        }
        Ok(())
    }

    fn decode_partition(&mut self, bd: &mut BoolDec, r: usize, c: usize, bsize: u8) -> Result<(), String> {
        if r >= self.mi_rows || c >= self.mi_cols {
            return Ok(());
        }
        let num8x8 = NUM_8X8_WIDE[bsize as usize] as usize;
        let half = num8x8 >> 1;
        let has_rows = (r + half) < self.mi_rows;
        let has_cols = (c + half) < self.mi_cols;
        // partition (9.3.1, 9.3.2)
        let bsl = MI_WIDTH_LOG2[bsize as usize] as usize;
        let boffset = MI_WIDTH_LOG2[BLOCK_64X64 as usize] as usize - bsl;
        let mut above = 0;
        let mut left = 0;
        for i in 0..num8x8 {
            above |= self.above_part[c + i];
            left |= self.left_part[(r + i) & 7];
        }
        let above = ((above >> boffset) & 1) as usize;
        let left = ((left >> boffset) & 1) as usize;
        let ctx = bsl * 4 + left * 2 + above;
        let probs = if self.h.frame_is_intra { &KF_PARTITION_PROBS[ctx] } else { &self.p.partition[ctx] };
        let partition = if has_rows && has_cols {
            read_tree(bd, &TREE_PARTITION, probs)
        } else if has_cols {
            if bd.read(probs[1]) {
                PARTITION_SPLIT
            } else {
                PARTITION_HORZ
            }
        } else if has_rows {
            if bd.read(probs[2]) {
                PARTITION_SPLIT
            } else {
                PARTITION_VERT
            }
        } else {
            PARTITION_SPLIT
        };
        self.c.partition[ctx][partition] += 1;
        let subsize = SUBSIZE_LOOKUP[partition][bsize as usize];
        if subsize == BLOCK_INVALID {
            return Err("VP9: invalid partition".into());
        }
        if subsize < BLOCK_8X8 || partition == PARTITION_NONE {
            self.decode_block(bd, r, c, subsize)?;
        } else if partition == PARTITION_HORZ {
            self.decode_block(bd, r, c, subsize)?;
            if has_rows {
                self.decode_block(bd, r + half, c, subsize)?;
            }
        } else if partition == PARTITION_VERT {
            self.decode_block(bd, r, c, subsize)?;
            if has_cols {
                self.decode_block(bd, r, c + half, subsize)?;
            }
        } else {
            self.decode_partition(bd, r, c, subsize)?;
            self.decode_partition(bd, r, c + half, subsize)?;
            self.decode_partition(bd, r + half, c, subsize)?;
            self.decode_partition(bd, r + half, c + half, subsize)?;
        }
        if bsize == BLOCK_8X8 || partition != PARTITION_SPLIT {
            let a = 15u8 >> B_WIDTH_LOG2[subsize as usize];
            let l = 15u8 >> B_HEIGHT_LOG2[subsize as usize];
            for i in 0..num8x8 {
                self.above_part[c + i] = a;
                self.left_part[(r + i) & 7] = l;
            }
        }
        Ok(())
    }

    fn decode_block(&mut self, bd: &mut BoolDec, r: usize, c: usize, subsize: u8) -> Result<(), String> {
        self.b.mi_row = r;
        self.b.mi_col = c;
        self.b.mi_size = subsize;
        self.b.avail_u = r > 0;
        self.b.avail_l = c > self.col_start;
        if self.h.frame_is_intra {
            self.intra_frame_mode_info(bd);
        } else {
            self.inter_frame_mode_info(bd);
        }
        let eob_total = self.residual(bd)?;
        if self.b.is_inter && subsize >= BLOCK_8X8 && eob_total == 0 {
            self.b.skip = true;
        }
        let bh = NUM_8X8_HIGH[subsize as usize] as usize;
        let bw = NUM_8X8_WIDE[subsize as usize] as usize;
        for y in 0..bh {
            for x in 0..bw {
                let i = self.mi(r + y, c + x);
                if c + x >= self.stride || r + y >= self.mi_sizes.len() / self.stride {
                    continue;
                }
                self.skips[i] = self.b.skip as u8;
                self.tx_sizes[i] = self.b.tx_size as u8;
                self.mi_sizes[i] = subsize;
                self.y_modes[i] = self.b.y_mode;
                self.seg_ids[i] = self.b.segment_id as u8;
                self.ref_frames[i] = self.b.ref_frame;
                if self.b.is_inter {
                    self.interp_filters[i] = self.b.interp_filter;
                    self.sub_mvs[i] = self.b.block_mvs;
                } else {
                    self.sub_modes[i] = self.b.sub_modes;
                }
            }
        }
        Ok(())
    }

    // -- mode info (6.4.5 - 6.4.20) -------------------------------------

    fn intra_frame_mode_info(&mut self, bd: &mut BoolDec) {
        // intra_segment_id
        self.b.segment_id = if self.h.seg_enabled && self.h.seg_update_map { read_tree(bd, &TREE_SEGMENT, &self.h.seg_tree_probs) } else { 0 };
        self.read_skip(bd);
        self.read_tx_size(bd, true);
        self.b.ref_frame = [INTRA_FRAME, NONE];
        self.b.is_inter = false;
        let (r, c) = (self.b.mi_row, self.b.mi_col);
        let above_modes = if self.b.avail_u { self.sub_modes[self.mi(r - 1, c)] } else { [DC_PRED; 4] };
        let left_modes = if self.b.avail_l { self.sub_modes[self.mi(r, c - 1)] } else { [DC_PRED; 4] };
        if self.b.mi_size >= BLOCK_8X8 {
            let m = read_tree(bd, &TREE_INTRA_MODE, &KF_Y_MODE_PROBS[above_modes[2] as usize][left_modes[1] as usize]) as u8;
            self.b.y_mode = m;
            self.b.sub_modes = [m; 4];
        } else {
            let n4w = NUM_4X4_WIDE[self.b.mi_size as usize] as usize;
            let n4h = NUM_4X4_HIGH[self.b.mi_size as usize] as usize;
            let mut m = 0;
            for idy in (0..2).step_by(n4h) {
                for idx in (0..2).step_by(n4w) {
                    let above = if idy > 0 { self.b.sub_modes[idx] } else { above_modes[2 + idx] };
                    let left = if idx > 0 { self.b.sub_modes[idy * 2] } else { left_modes[1 + idy * 2] };
                    m = read_tree(bd, &TREE_INTRA_MODE, &KF_Y_MODE_PROBS[above as usize][left as usize]) as u8;
                    for y2 in 0..n4h {
                        for x2 in 0..n4w {
                            self.b.sub_modes[(idy + y2) * 2 + idx + x2] = m;
                        }
                    }
                }
            }
            self.b.y_mode = m;
        }
        self.b.uv_mode = read_tree(bd, &TREE_INTRA_MODE, &KF_UV_MODE_PROBS[self.b.y_mode as usize]) as u8;
    }

    fn read_skip(&mut self, bd: &mut BoolDec) {
        if self.seg_feature_active(SEG_LVL_SKIP) {
            self.b.skip = true;
        } else {
            let (r, c) = (self.b.mi_row, self.b.mi_col);
            let mut ctx = 0;
            if self.b.avail_u {
                ctx += self.skips[self.mi(r - 1, c)] as usize;
            }
            if self.b.avail_l {
                ctx += self.skips[self.mi(r, c - 1)] as usize;
            }
            let s = bd.read(self.p.skip[ctx]);
            self.c.skip[ctx][s as usize] += 1;
            self.b.skip = s;
        }
    }

    fn read_tx_size(&mut self, bd: &mut BoolDec, allow_select: bool) {
        let max_tx = MAX_TXSIZE_LOOKUP[self.b.mi_size as usize] as usize;
        if allow_select && self.h.tx_mode == TX_MODE_SELECT && self.b.mi_size >= BLOCK_8X8 {
            let (r, c) = (self.b.mi_row, self.b.mi_col);
            let mut above = max_tx;
            let mut left = max_tx;
            if self.b.avail_u {
                let i = self.mi(r - 1, c);
                if self.skips[i] == 0 {
                    above = self.tx_sizes[i] as usize;
                }
            }
            if self.b.avail_l {
                let i = self.mi(r, c - 1);
                if self.skips[i] == 0 {
                    left = self.tx_sizes[i] as usize;
                }
            }
            if !self.b.avail_l {
                left = above;
            }
            if !self.b.avail_u {
                above = left;
            }
            let ctx = (above + left > max_tx) as usize;
            let probs = &self.p.tx[max_tx][ctx];
            let tree: &[i16] = match max_tx {
                3 => &TREE_TX32,
                2 => &TREE_TX16,
                _ => &TREE_TX8,
            };
            let t = read_tree(bd, tree, probs);
            self.c.tx[max_tx][ctx][t] += 1;
            self.b.tx_size = t;
        } else {
            self.b.tx_size = max_tx.min(TX_MODE_TO_BIGGEST_TX_SIZE[self.h.tx_mode as usize] as usize);
        }
    }

    fn inter_frame_mode_info(&mut self, bd: &mut BoolDec) {
        let (r, c) = (self.b.mi_row, self.b.mi_col);
        let l = if self.b.avail_l { self.ref_frames[self.mi(r, c - 1)] } else { [INTRA_FRAME, NONE] };
        let a = if self.b.avail_u { self.ref_frames[self.mi(r - 1, c)] } else { [INTRA_FRAME, NONE] };
        self.b.left_ref = l;
        self.b.above_ref = a;
        self.b.left_intra = l[0] <= INTRA_FRAME;
        self.b.above_intra = a[0] <= INTRA_FRAME;
        self.b.left_single = l[1] <= NONE;
        self.b.above_single = a[1] <= NONE;
        self.inter_segment_id(bd);
        self.read_skip(bd);
        // read_is_inter
        self.b.is_inter = if self.seg_feature_active(SEG_LVL_REF_FRAME) {
            self.h.seg_feat[self.b.segment_id][SEG_LVL_REF_FRAME] != INTRA_FRAME as i32
        } else {
            let b = &self.b;
            let ctx = if b.avail_u && b.avail_l {
                if b.left_intra && b.above_intra {
                    3
                } else {
                    (b.left_intra || b.above_intra) as usize
                }
            } else if b.avail_u || b.avail_l {
                2 * (if b.avail_u { b.above_intra } else { b.left_intra }) as usize
            } else {
                0
            };
            let v = bd.read(self.p.is_inter[ctx]);
            self.c.is_inter[ctx][v as usize] += 1;
            v
        };
        let allow = !self.b.skip || !self.b.is_inter;
        self.read_tx_size(bd, allow);
        if self.b.is_inter {
            self.inter_block_mode_info(bd);
        } else {
            self.intra_block_mode_info(bd);
        }
    }

    fn inter_segment_id(&mut self, bd: &mut BoolDec) {
        if !self.h.seg_enabled {
            self.b.segment_id = 0;
            return;
        }
        // get_segment_id: the smallest previous id under the block.
        let (r, c) = (self.b.mi_row, self.b.mi_col);
        let bw = NUM_8X8_WIDE[self.b.mi_size as usize] as usize;
        let bh = NUM_8X8_HIGH[self.b.mi_size as usize] as usize;
        let xmis = (self.mi_cols - c).min(bw);
        let ymis = (self.mi_rows - r).min(bh);
        let mut predicted = 7u8;
        for y in 0..ymis {
            for x in 0..xmis {
                predicted = predicted.min(self.prev_seg.get(self.mi(r + y, c + x)).copied().unwrap_or(0));
            }
        }
        if !self.h.seg_update_map {
            self.b.segment_id = predicted as usize;
            return;
        }
        if self.h.seg_temporal {
            let ctx = (self.left_segp[r & 7] + self.above_segp[c]) as usize;
            let pred = bd.read(self.h.seg_pred_probs[ctx]);
            self.b.segment_id = if pred { predicted as usize } else { read_tree(bd, &TREE_SEGMENT, &self.h.seg_tree_probs) };
            for i in 0..bw {
                if c + i < self.above_segp.len() {
                    self.above_segp[c + i] = pred as u8;
                }
            }
            for i in 0..bh {
                self.left_segp[(r + i) & 7] = pred as u8;
            }
        } else {
            self.b.segment_id = read_tree(bd, &TREE_SEGMENT, &self.h.seg_tree_probs);
        }
    }

    fn intra_block_mode_info(&mut self, bd: &mut BoolDec) {
        self.b.ref_frame = [INTRA_FRAME, NONE];
        if self.b.mi_size >= BLOCK_8X8 {
            let ctx = SIZE_GROUP[self.b.mi_size as usize] as usize;
            let m = read_tree(bd, &TREE_INTRA_MODE, &self.p.y_mode[ctx]);
            self.c.intra_mode[ctx][m] += 1;
            self.b.y_mode = m as u8;
            self.b.sub_modes = [m as u8; 4];
        } else {
            let n4w = NUM_4X4_WIDE[self.b.mi_size as usize] as usize;
            let n4h = NUM_4X4_HIGH[self.b.mi_size as usize] as usize;
            let mut m = 0;
            for idy in (0..2).step_by(n4h) {
                for idx in (0..2).step_by(n4w) {
                    m = read_tree(bd, &TREE_INTRA_MODE, &self.p.y_mode[0]);
                    self.c.intra_mode[0][m] += 1;
                    for y2 in 0..n4h {
                        for x2 in 0..n4w {
                            self.b.sub_modes[(idy + y2) * 2 + idx + x2] = m as u8;
                        }
                    }
                }
            }
            self.b.y_mode = m as u8;
        }
        let y = self.b.y_mode as usize;
        let uv = read_tree(bd, &TREE_INTRA_MODE, &self.p.uv_mode[y]);
        self.c.uv_mode[y][uv] += 1;
        self.b.uv_mode = uv as u8;
    }

    fn inter_block_mode_info(&mut self, bd: &mut BoolDec) {
        self.read_ref_frames(bd);
        for j in 0..2 {
            if self.b.ref_frame[j] > INTRA_FRAME {
                self.find_mv_refs(self.b.ref_frame[j], -1);
                self.find_best_ref_mvs(j);
            }
        }
        let is_compound = self.b.ref_frame[1] > INTRA_FRAME;
        if self.seg_feature_active(SEG_LVL_SKIP) {
            self.b.y_mode = ZEROMV;
        } else if self.b.mi_size >= BLOCK_8X8 {
            self.b.y_mode = NEARESTMV + self.read_inter_mode(bd);
        }
        self.b.interp_filter = if self.h.interp_filter == SWITCHABLE {
            let b = &self.b;
            let (r, c) = (b.mi_row, b.mi_col);
            let left = if b.avail_l && b.left_ref[0] > INTRA_FRAME { self.interp_filters[self.mi(r, c - 1)] } else { 3 };
            let above = if b.avail_u && b.above_ref[0] > INTRA_FRAME { self.interp_filters[self.mi(r - 1, c)] } else { 3 };
            let ctx = if left == above {
                left
            } else if left == 3 && above != 3 {
                above
            } else if left != 3 && above == 3 {
                left
            } else {
                3
            } as usize;
            let f = read_tree(bd, &TREE_INTERP, &self.p.interp_filter[ctx]);
            self.c.interp_filter[ctx][f] += 1;
            f as u8
        } else {
            self.h.interp_filter
        };
        self.b.block_mvs = [[ZERO_MV; 4]; 2];
        if self.b.mi_size < BLOCK_8X8 {
            let n4w = NUM_4X4_WIDE[self.b.mi_size as usize] as usize;
            let n4h = NUM_4X4_HIGH[self.b.mi_size as usize] as usize;
            for idy in (0..2).step_by(n4h) {
                for idx in (0..2).step_by(n4w) {
                    self.b.y_mode = NEARESTMV + self.read_inter_mode(bd);
                    if self.b.y_mode == NEARESTMV || self.b.y_mode == NEARMV {
                        for j in 0..1 + is_compound as usize {
                            self.append_sub8x8_mvs(idy * 2 + idx, j);
                        }
                    }
                    self.assign_mv(bd, is_compound);
                    for y2 in 0..n4h {
                        for x2 in 0..n4w {
                            let block = (idy + y2) * 2 + idx + x2;
                            for rl in 0..1 + is_compound as usize {
                                self.b.block_mvs[rl][block] = self.b.mv[rl];
                            }
                        }
                    }
                }
            }
        } else {
            self.assign_mv(bd, is_compound);
            for rl in 0..1 + is_compound as usize {
                self.b.block_mvs[rl] = [self.b.mv[rl]; 4];
            }
        }
    }

    fn read_inter_mode(&mut self, bd: &mut BoolDec) -> u8 {
        let ctx = self.b.mode_context[self.b.ref_frame[0] as usize] as usize;
        let m = read_tree(bd, &TREE_INTER_MODE, &self.p.inter_mode[ctx]);
        self.c.inter_mode[ctx][m] += 1;
        m as u8
    }

    fn read_ref_frames(&mut self, bd: &mut BoolDec) {
        if self.seg_feature_active(SEG_LVL_REF_FRAME) {
            self.b.ref_frame = [self.h.seg_feat[self.b.segment_id][SEG_LVL_REF_FRAME] as i8, NONE];
            return;
        }
        let comp_mode = if self.h.ref_mode == REFERENCE_MODE_SELECT {
            let ctx = self.comp_mode_ctx();
            let v = bd.read(self.p.comp_mode[ctx]);
            self.c.comp_mode[ctx][v as usize] += 1;
            v as u8
        } else {
            self.h.ref_mode
        };
        if comp_mode == COMPOUND_REFERENCE {
            let idx = self.h.sign_bias[self.h.comp_fixed as usize] as usize;
            let ctx = self.comp_ref_ctx();
            let v = bd.read(self.p.comp_ref[ctx]);
            self.c.comp_ref[ctx][v as usize] += 1;
            self.b.ref_frame[idx] = self.h.comp_fixed;
            self.b.ref_frame[1 - idx] = self.h.comp_var[v as usize];
        } else {
            let ctx = self.single_ref_p1_ctx();
            let p1 = bd.read(self.p.single_ref[ctx][0]);
            self.c.single_ref[ctx][0][p1 as usize] += 1;
            self.b.ref_frame[0] = if p1 {
                let ctx = self.single_ref_p2_ctx();
                let p2 = bd.read(self.p.single_ref[ctx][1]);
                self.c.single_ref[ctx][1][p2 as usize] += 1;
                if p2 {
                    ALTREF_FRAME
                } else {
                    GOLDEN_FRAME
                }
            } else {
                LAST_FRAME
            };
            self.b.ref_frame[1] = NONE;
        }
    }

    fn comp_mode_ctx(&self) -> usize {
        let b = &self.b;
        let cfr = self.h.comp_fixed;
        let (a, l) = (b.above_ref, b.left_ref);
        if b.avail_u && b.avail_l {
            if b.above_single && b.left_single {
                ((a[0] == cfr) ^ (l[0] == cfr)) as usize
            } else if b.above_single {
                2 + (a[0] == cfr || b.above_intra) as usize
            } else if b.left_single {
                2 + (l[0] == cfr || b.left_intra) as usize
            } else {
                4
            }
        } else if b.avail_u {
            if b.above_single {
                (a[0] == cfr) as usize
            } else {
                3
            }
        } else if b.avail_l {
            if b.left_single {
                (l[0] == cfr) as usize
            } else {
                3
            }
        } else {
            1
        }
    }

    fn comp_ref_ctx(&self) -> usize {
        let b = &self.b;
        let cfr = self.h.comp_fixed;
        let cvr = self.h.comp_var;
        let fix_ref_idx = self.h.sign_bias[cfr as usize] as usize;
        let var = 1 - fix_ref_idx;
        let (a, l) = (b.above_ref, b.left_ref);
        let ne = |x: i8| (x != cvr[1]) as usize;
        if b.avail_u && b.avail_l {
            if b.above_intra && b.left_intra {
                2
            } else if b.left_intra {
                if b.above_single {
                    1 + 2 * ne(a[0])
                } else {
                    1 + 2 * ne(a[var])
                }
            } else if b.above_intra {
                if b.left_single {
                    1 + 2 * ne(l[0])
                } else {
                    1 + 2 * ne(l[var])
                }
            } else {
                let vrfa = if b.above_single { a[0] } else { a[var] };
                let vrfl = if b.left_single { l[0] } else { l[var] };
                if vrfa == vrfl && cvr[1] == vrfa {
                    0
                } else if b.left_single && b.above_single {
                    if (vrfa == cfr && vrfl == cvr[0]) || (vrfl == cfr && vrfa == cvr[0]) {
                        4
                    } else if vrfa == vrfl {
                        3
                    } else {
                        1
                    }
                } else if b.left_single || b.above_single {
                    let vrfc = if b.left_single { vrfa } else { vrfl };
                    let rfs = if b.above_single { vrfa } else { vrfl };
                    if vrfc == cvr[1] && rfs != cvr[1] {
                        1
                    } else if rfs == cvr[1] && vrfc != cvr[1] {
                        2
                    } else {
                        4
                    }
                } else if vrfa == vrfl {
                    4
                } else {
                    2
                }
            }
        } else if b.avail_u {
            if b.above_intra {
                2
            } else if b.above_single {
                3 * ne(a[0])
            } else {
                4 * ne(a[var])
            }
        } else if b.avail_l {
            if b.left_intra {
                2
            } else if b.left_single {
                3 * ne(l[0])
            } else {
                4 * ne(l[var])
            }
        } else {
            2
        }
    }

    fn single_ref_p1_ctx(&self) -> usize {
        let b = &self.b;
        let (a, l) = (b.above_ref, b.left_ref);
        let is = |x: i8| (x == LAST_FRAME) as usize;
        let either = |r: [i8; 2]| (r[0] == LAST_FRAME || r[1] == LAST_FRAME) as usize;
        if b.avail_u && b.avail_l {
            if b.above_intra && b.left_intra {
                2
            } else if b.left_intra {
                if b.above_single {
                    4 * is(a[0])
                } else {
                    1 + either(a)
                }
            } else if b.above_intra {
                if b.left_single {
                    4 * is(l[0])
                } else {
                    1 + either(l)
                }
            } else if b.above_single && b.left_single {
                2 * is(a[0]) + 2 * is(l[0])
            } else if !b.above_single && !b.left_single {
                1 + (either(a) | either(l))
            } else {
                let rfs = if b.above_single { a[0] } else { l[0] };
                let crf1 = if b.above_single { l[0] } else { a[0] };
                let crf2 = if b.above_single { l[1] } else { a[1] };
                let c = (crf1 == LAST_FRAME || crf2 == LAST_FRAME) as usize;
                if rfs == LAST_FRAME {
                    3 + c
                } else {
                    c
                }
            }
        } else if b.avail_u {
            if b.above_intra {
                2
            } else if b.above_single {
                4 * is(a[0])
            } else {
                1 + either(a)
            }
        } else if b.avail_l {
            if b.left_intra {
                2
            } else if b.left_single {
                4 * is(l[0])
            } else {
                1 + either(l)
            }
        } else {
            2
        }
    }

    fn single_ref_p2_ctx(&self) -> usize {
        let b = &self.b;
        let (a, l) = (b.above_ref, b.left_ref);
        let g = |x: i8| (x == GOLDEN_FRAME) as usize;
        let eg = |r: [i8; 2]| (r[0] == GOLDEN_FRAME || r[1] == GOLDEN_FRAME) as usize;
        if b.avail_u && b.avail_l {
            if b.above_intra && b.left_intra {
                2
            } else if b.left_intra {
                if b.above_single {
                    if a[0] == LAST_FRAME {
                        3
                    } else {
                        4 * g(a[0])
                    }
                } else {
                    1 + 2 * eg(a)
                }
            } else if b.above_intra {
                if b.left_single {
                    if l[0] == LAST_FRAME {
                        3
                    } else {
                        4 * g(l[0])
                    }
                } else {
                    1 + 2 * eg(l)
                }
            } else if b.above_single && b.left_single {
                if a[0] == LAST_FRAME && l[0] == LAST_FRAME {
                    3
                } else if a[0] == LAST_FRAME {
                    4 * g(l[0])
                } else if l[0] == LAST_FRAME {
                    4 * g(a[0])
                } else {
                    2 * g(a[0]) + 2 * g(l[0])
                }
            } else if !b.above_single && !b.left_single {
                if a[0] == l[0] && a[1] == l[1] {
                    3 * eg(a)
                } else {
                    2
                }
            } else {
                let rfs = if b.above_single { a[0] } else { l[0] };
                let crf1 = if b.above_single { l[0] } else { a[0] };
                let crf2 = if b.above_single { l[1] } else { a[1] };
                let c = (crf1 == GOLDEN_FRAME || crf2 == GOLDEN_FRAME) as usize;
                if rfs == GOLDEN_FRAME {
                    3 + c
                } else if rfs == ALTREF_FRAME {
                    c
                } else {
                    1 + 2 * c
                }
            }
        } else if b.avail_u {
            if b.above_intra || (a[0] == LAST_FRAME && b.above_single) {
                2
            } else if b.above_single {
                4 * g(a[0])
            } else {
                3 * eg(a)
            }
        } else if b.avail_l {
            if b.left_intra || (l[0] == LAST_FRAME && b.left_single) {
                2
            } else if b.left_single {
                4 * g(l[0])
            } else {
                3 * eg(l)
            }
        } else {
            2
        }
    }

    fn assign_mv(&mut self, bd: &mut BoolDec, is_compound: bool) {
        self.b.mv[1] = ZERO_MV;
        for i in 0..1 + is_compound as usize {
            self.b.mv[i] = match self.b.y_mode {
                NEWMV => self.read_mv(bd, i),
                NEARESTMV => self.b.nearest[i],
                NEARMV => self.b.near[i],
                _ => ZERO_MV,
            };
        }
    }

    fn read_mv(&mut self, bd: &mut BoolDec, r: usize) -> Mv {
        let use_hp = self.h.allow_hp && use_mv_hp(self.b.best[r]);
        let mut diff = ZERO_MV;
        let joint = read_tree(bd, &TREE_MV_JOINT, &self.p.mv_joint);
        self.c.mv_joint[joint] += 1;
        if joint == 2 || joint == 3 {
            diff[0] = self.read_mv_component(bd, 0, use_hp);
        }
        if joint == 1 || joint == 3 {
            diff[1] = self.read_mv_component(bd, 1, use_hp);
        }
        [self.b.best[r][0] + diff[0], self.b.best[r][1] + diff[1]]
    }

    fn read_mv_component(&mut self, bd: &mut BoolDec, comp: usize, use_hp: bool) -> i32 {
        let sign = bd.read(self.p.mv_sign[comp]);
        self.c.mv_sign[comp][sign as usize] += 1;
        let class = read_tree(bd, &TREE_MV_CLASS, &self.p.mv_class[comp]);
        self.c.mv_class[comp][class] += 1;
        
        let mag = if class == 0 {
            let c0 = bd.read(self.p.mv_class0_bit[comp]) as usize;
            self.c.mv_class0_bit[comp][c0] += 1;
            let fr = read_tree(bd, &TREE_MV_FR, &self.p.mv_class0_fr[comp][c0]);
            self.c.mv_class0_fr[comp][c0][fr] += 1;
            let hp = if use_hp { bd.read(self.p.mv_class0_hp[comp]) as usize } else { 1 };
            self.c.mv_class0_hp[comp][hp] += 1;
            ((c0 << 3) | (fr << 1) | hp) as i32 + 1
        } else {
            let mut d = 0usize;
            for i in 0..class {
                let bit = bd.read(self.p.mv_bits[comp][i]) as usize;
                self.c.mv_bits[comp][i][bit] += 1;
                d |= bit << i;
            }
            let base = 2i32 << (class + 2);
            let fr = read_tree(bd, &TREE_MV_FR, &self.p.mv_fr[comp]);
            self.c.mv_fr[comp][fr] += 1;
            let hp = if use_hp { bd.read(self.p.mv_hp[comp]) as usize } else { 1 };
            self.c.mv_hp[comp][hp] += 1;
            base + ((d << 3) | (fr << 1) | hp) as i32 + 1
        };
        if sign {
            -mag
        } else {
            mag
        }
    }

    // -- motion vector prediction (6.5) --------------------------------

    #[inline]
    fn is_inside(&self, r: i32, c: i32) -> bool {
        r >= 0 && (r as usize) < self.mi_rows && c >= self.col_start as i32 && (c as usize) < self.col_end
    }

    fn add_mv_ref_list(&mut self, mv: Mv) {
        if self.b.ref_count >= 2 {
            return;
        }
        if self.b.ref_count > 0 && mv == self.b.ref_list[0] {
            return;
        }
        self.b.ref_list[self.b.ref_count] = mv;
        self.b.ref_count += 1;
    }

    fn block_mv(&self, r: usize, c: usize, list: usize, use_prev: bool) -> (Mv, i8) {
        let i = self.mi(r, c);
        if use_prev {
            (self.prev_mvs[i][list], self.prev_refs[i][list])
        } else {
            (self.sub_mvs[i][list][3], self.ref_frames[i][list])
        }
    }

    fn if_same_ref_frame_add_mv(&mut self, r: usize, c: usize, ref_frame: i8, use_prev: bool) {
        for j in 0..2 {
            let (mv, f) = self.block_mv(r, c, j, use_prev);
            if f == ref_frame {
                self.add_mv_ref_list(mv);
                return;
            }
        }
    }

    fn if_diff_ref_frame_add_mv(&mut self, r: usize, c: usize, ref_frame: i8, use_prev: bool) {
        let (mut mv0, f0) = self.block_mv(r, c, 0, use_prev);
        let (mut mv1, f1) = self.block_mv(r, c, 1, use_prev);
        let same = mv0 == mv1;
        let sb = &self.h.sign_bias;
        if f0 > INTRA_FRAME && f0 != ref_frame {
            if sb[f0 as usize] != sb[ref_frame as usize] {
                mv0 = [-mv0[0], -mv0[1]];
            }
            self.add_mv_ref_list(mv0);
        }
        if f1 > INTRA_FRAME && f1 != ref_frame && !same {
            if sb[f1 as usize] != sb[ref_frame as usize] {
                mv1 = [-mv1[0], -mv1[1]];
            }
            self.add_mv_ref_list(mv1);
        }
    }

    fn clamp_mv_row(&self, v: i32, border: i32) -> i32 {
        let bh = NUM_8X8_HIGH[self.b.mi_size as usize] as i32;
        let r = self.b.mi_row as i32;
        let to_top = -(r * 8 * 8);
        let to_bottom = (self.mi_rows as i32 - bh - r) * 8 * 8;
        clip3(to_top - border, to_bottom + border, v)
    }

    fn clamp_mv_col(&self, v: i32, border: i32) -> i32 {
        let bw = NUM_8X8_WIDE[self.b.mi_size as usize] as i32;
        let c = self.b.mi_col as i32;
        let to_left = -(c * 8 * 8);
        let to_right = (self.mi_cols as i32 - bw - c) * 8 * 8;
        clip3(to_left - border, to_right + border, v)
    }

    /// find_mv_refs (6.5.1); `block` -1 for the whole block.
    fn find_mv_refs(&mut self, ref_frame: i8, block: i32) {
        self.b.ref_count = 0;
        self.b.ref_list = [ZERO_MV; 2];
        let mut different_ref_found = false;
        let mut context_counter = 0usize;
        let search = &MV_REF_BLOCKS[self.b.mi_size as usize];
        let (mr, mc) = (self.b.mi_row as i32, self.b.mi_col as i32);
        for (i, s) in search.iter().enumerate().take(2) {
            let (cr, cc) = (mr + s[0], mc + s[1]);
            if self.is_inside(cr, cc) {
                let ci = self.mi(cr as usize, cc as usize);
                different_ref_found = true;
                context_counter += MODE_2_COUNTER[self.y_modes[ci] as usize] as usize;
                for j in 0..2 {
                    if self.ref_frames[ci][j] == ref_frame {
                        // get_sub_block_mv
                        let idx = if block >= 0 { IDX_N_COLUMN_TO_SUBBLOCK[block as usize][(search[i][1] == 0) as usize] } else { 3 };
                        let mv = self.sub_mvs[ci][j][idx];
                        self.add_mv_ref_list(mv);
                        break;
                    }
                }
            }
        }
        for s in search.iter().skip(2) {
            let (cr, cc) = (mr + s[0], mc + s[1]);
            if self.is_inside(cr, cc) {
                different_ref_found = true;
                self.if_same_ref_frame_add_mv(cr as usize, cc as usize, ref_frame, false);
            }
        }
        if self.h.use_prev_mvs {
            self.if_same_ref_frame_add_mv(mr as usize, mc as usize, ref_frame, true);
        }
        if different_ref_found {
            for s in search.iter() {
                let (cr, cc) = (mr + s[0], mc + s[1]);
                if self.is_inside(cr, cc) {
                    self.if_diff_ref_frame_add_mv(cr as usize, cc as usize, ref_frame, false);
                }
            }
        }
        if self.h.use_prev_mvs {
            self.if_diff_ref_frame_add_mv(mr as usize, mc as usize, ref_frame, true);
        }
        self.b.mode_context[ref_frame as usize] = COUNTER_TO_CONTEXT[context_counter];
        for i in 0..2 {
            let m = self.b.ref_list[i];
            self.b.ref_list[i] = [self.clamp_mv_row(m[0], 128), self.clamp_mv_col(m[1], 128)];
        }
    }

    fn find_best_ref_mvs(&mut self, rl: usize) {
        for i in 0..2 {
            let m = self.b.ref_list[i];
            let (mut dr, mut dc) = (m[0], m[1]);
            if !self.h.allow_hp || !use_mv_hp(m) {
                if dr & 1 != 0 {
                    dr += if dr > 0 { -1 } else { 1 };
                }
                if dc & 1 != 0 {
                    dc += if dc > 0 { -1 } else { 1 };
                }
            }
            let border = (160 - 4) << 3;
            self.b.ref_list[i] = [self.clamp_mv_row(dr, border), self.clamp_mv_col(dc, border)];
        }
        self.b.nearest[rl] = self.b.ref_list[0];
        self.b.near[rl] = self.b.ref_list[1];
        self.b.best[rl] = self.b.ref_list[0];
    }

    fn append_sub8x8_mvs(&mut self, block: usize, rl: usize) {
        self.find_mv_refs(self.b.ref_frame[rl], block as i32);
        let mut sub = [ZERO_MV; 2];
        let mut dst;
        let bm = self.b.block_mvs[rl];
        if block == 0 {
            sub = self.b.ref_list;
            dst = 2;
        } else if block <= 2 {
            sub[0] = bm[0];
            dst = 1;
        } else {
            sub[0] = bm[2];
            dst = 1;
            for idx in (0..2).rev() {
                if dst >= 2 {
                    break;
                }
                if bm[idx] != sub[0] {
                    sub[dst] = bm[idx];
                    dst += 1;
                }
            }
        }
        for n in 0..2 {
            if dst >= 2 {
                break;
            }
            if self.b.ref_list[n] != sub[0] {
                sub[dst] = self.b.ref_list[n];
                dst += 1;
            }
        }
        if dst < 2 {
            sub[dst] = ZERO_MV;
        }
        self.b.nearest[rl] = sub[0];
        self.b.near[rl] = sub[1];
    }

    // -- residual (6.4.21 - 6.4.26) ------------------------------------

    fn uv_tx_size(&self) -> usize {
        if self.b.mi_size < BLOCK_8X8 {
            return 0;
        }
        let uv = SS_SIZE_LOOKUP[self.b.mi_size as usize][self.h.ssx as usize][self.h.ssy as usize];
        self.b.tx_size.min(MAX_TXSIZE_LOOKUP[uv as usize] as usize)
    }

    /// residual(): prediction, tokens and reconstruction; returns EobTotal.
    fn residual(&mut self, bd: &mut BoolDec) -> Result<usize, String> {
        let bsize = self.b.mi_size.max(BLOCK_8X8) as usize;
        let mut eob_total = 0;
        for plane in 0..3 {
            let tx_sz = if plane > 0 { self.uv_tx_size() } else { self.b.tx_size };
            let step = 1usize << tx_sz;
            let (sx, sy) = self.subs(plane);
            let plane_sz = if plane == 0 { bsize as u8 } else { SS_SIZE_LOOKUP[bsize][sx as usize][sy as usize] };
            if plane_sz == BLOCK_INVALID {
                return Err("VP9: invalid chroma block size".into());
            }
            let n4w = NUM_4X4_WIDE[plane_sz as usize] as usize;
            let n4h = NUM_4X4_HIGH[plane_sz as usize] as usize;
            let base_x = (self.b.mi_col * 8) >> sx;
            let base_y = (self.b.mi_row * 8) >> sy;
            if self.b.is_inter {
                if self.b.mi_size < BLOCK_8X8 {
                    for y in 0..n4h {
                        for x in 0..n4w {
                            self.predict_inter(plane, base_x + 4 * x, base_y + 4 * y, 4, 4, y * n4w + x);
                        }
                    }
                } else {
                    self.predict_inter(plane, base_x, base_y, n4w * 4, n4h * 4, 0);
                }
            }
            let max_x = (self.mi_cols * 8) >> sx;
            let max_y = (self.mi_rows * 8) >> sy;
            let mut block_idx = 0;
            for y in (0..n4h).step_by(step) {
                for x in (0..n4w).step_by(step) {
                    let start_x = base_x + 4 * x;
                    let start_y = base_y + 4 * y;
                    let mut nonzero = false;
                    if start_x < max_x && start_y < max_y {
                        let tx_type = self.tx_type(plane, tx_sz, block_idx);
                        if !self.b.is_inter {
                            let mode = if plane > 0 {
                                self.b.uv_mode
                            } else if self.b.mi_size >= BLOCK_8X8 {
                                self.b.y_mode
                            } else {
                                self.b.sub_modes[block_idx]
                            };
                            self.predict_intra(plane, start_x, start_y, self.b.avail_l || x > 0, self.b.avail_u || y > 0, x + step < n4w, tx_sz, mode);
                        }
                        if !self.b.skip {
                            let eob = self.tokens(bd, plane, start_x, start_y, tx_sz, tx_type);
                            if cfg!(test) && plane == 0 && start_y == 0 && std::env::var_os("TIEPHOID_VP9_TRACE").is_some() {
                                eprintln!(
                                    "x {start_x} tx {tx_sz} type {tx_type} mode {} size {} eob {eob} inter {} coefs {:?}",
                                    self.b.y_mode,
                                    self.b.mi_size,
                                    self.b.is_inter,
                                    &self.coefs[..8]
                                );
                            }
                            nonzero = eob > 0;
                            eob_total += eob;
                            self.reconstruct(plane, start_x, start_y, tx_sz, tx_type, eob);
                        }
                    }
                    let an = &mut self.above_nz[plane];
                    for i in 0..step {
                        if (start_x >> 2) + i < an.len() {
                            an[(start_x >> 2) + i] = nonzero as u8;
                        }
                        self.left_nz[plane][((start_y >> 2) + i) & 15] = nonzero as u8;
                    }
                    block_idx += 1;
                }
            }
        }
        Ok(eob_total)
    }

    fn tx_type(&self, plane: usize, tx_sz: usize, block_idx: usize) -> u8 {
        if plane > 0 || tx_sz == 3 {
            DCT_DCT
        } else if tx_sz == 0 {
            if self.h.lossless || self.b.is_inter {
                DCT_DCT
            } else {
                MODE2TXFM[if self.b.mi_size < BLOCK_8X8 { self.b.sub_modes[block_idx] } else { self.b.y_mode } as usize]
            }
        } else {
            MODE2TXFM[self.b.y_mode as usize]
        }
    }

    /// tokens(): reads and dequantizes one transform block; returns the
    /// number of tokens read (0 when the first more_coefs is 0).
    fn tokens(&mut self, bd: &mut BoolDec, plane: usize, start_x: usize, start_y: usize, tx_sz: usize, tx_type: u8) -> usize {
        let seg_eob = 16usize << (tx_sz << 1);
        let scan: &[u16] = scan_for(tx_sz, tx_type);
        let ref_type = self.b.is_inter as usize;
        let ptype = (plane > 0) as usize;
        let (sx, sy) = self.subs(plane);
        let max_x4 = (2 * self.mi_cols) >> sx;
        let max_y4 = (2 * self.mi_rows) >> sy;
        let x4 = start_x >> 2;
        let y4 = start_y >> 2;
        let mut above = 0;
        let mut left = 0;
        for i in 0..(1usize << tx_sz) {
            if x4 + i < max_x4 {
                above |= self.above_nz[plane][x4 + i];
            }
            if y4 + i < max_y4 {
                left |= self.left_nz[plane][(y4 + i) & 15];
            }
        }
        let mut ctx = (above + left) as usize;
        let n_log2 = 2 + tx_sz;
        let n = 1usize << n_log2;
        let (dcq, acq) = self.quant[self.b.segment_id][ptype];
        let band_tab: &[u8] = if tx_sz == 0 { &COEFBAND_4X4 } else { &COEFBAND_8X8PLUS };
        let bit_depth = self.h.bit_depth;
        let probs = &self.p.coef[tx_sz][ptype][ref_type];
        let counts_tok = &mut self.c.token[tx_sz][ptype][ref_type];
        let mut check_eob = true;
        let mut c = 0;
        while c < seg_eob {
            let pos = scan[c] as usize;
            let band = band_tab[c] as usize;
            if c > 0 {
                let i = pos >> n_log2;
                let j = pos & (n - 1);
                let (a, b) = if i > 0 && j > 0 {
                    let a = (i - 1) * n + j;
                    let a2 = i * n + j - 1;
                    match tx_type {
                        DCT_ADST => (a, a),
                        ADST_DCT => (a2, a2),
                        _ => (a, a2),
                    }
                } else if i > 0 {
                    ((i - 1) * n + j, (i - 1) * n + j)
                } else {
                    (j - 1, j - 1)
                };
                ctx = (1 + self.tcache[a] as usize + self.tcache[b] as usize) >> 1;
            }
            let pr = &probs[band][ctx];
            if check_eob {
                let more = bd.read(pr[0]);
                self.c.more_coefs[tx_sz][ptype][ref_type][band][ctx][more as usize] += 1;
                if !more {
                    break;
                }
            }
            let token = if !bd.read(pr[1]) {
                0
            } else if !bd.read(pr[2]) {
                1
            } else {
                let mut nn: i16 = 4;
                loop {
                    let node = (nn >> 1) as usize;
                    let p = pareto(node, pr[2]);
                    nn = TREE_TOKEN[nn as usize + bd.read(p) as usize];
                    if nn <= 0 {
                        break (-nn) as usize;
                    }
                }
            };
            counts_tok[band][ctx][token.min(2)] += 1;
            self.tcache[pos] = ENERGY_CLASS[token];
            if token == 0 {
                self.coefs[pos] = 0;
                check_eob = false;
            } else {
                let coef = read_coef(bd, token, bit_depth);
                let sign = bd.read(128);
                let q = if c == 0 { dcq } else { acq };
                let mut v = coef * q;
                if tx_sz == 3 {
                    v /= 2;
                }
                self.coefs[pos] = if sign { -v } else { v };
                check_eob = true;
            }
            c += 1;
        }
        c
    }

    fn reconstruct(&mut self, plane: usize, x: usize, y: usize, tx_sz: usize, tx_type: u8, eob: usize) {
        if eob == 0 {
            return;
        }
        let n = 2 + tx_sz as u32;
        let n0 = 1usize << n;
        let bd = self.h.bit_depth;
        let maxv = (1i32 << bd) - 1;
        let stride = self.pic.stride[plane];
        let buf = &mut self.pic.planes[plane];
        if eob == 1 && tx_type == DCT_DCT && !self.h.lossless {
            // DC only: every 1-D DCT of (d, 0, ...) gives d * cos64(16) everywhere.
            let dc = self.coefs[0];
            let v = round2_64(dc as i64 * 11585, 14);
            let w = round2_64(v as i64 * 11585, 14);
            let add = round2(w, (n + 2).min(6));
            for i in 0..n0 {
                let row = (y + i) * stride + x;
                for px in &mut buf[row..row + n0] {
                    *px = clip3(0, maxv, *px as i32 + add) as u16;
                }
            }
            self.coefs[0] = 0;
            return;
        }
        let d = &mut self.coefs[..n0 * n0];
        inverse_transform_2d(d, n, tx_type, self.h.lossless);
        for i in 0..n0 {
            let row = (y + i) * stride + x;
            for j in 0..n0 {
                let px = &mut buf[row + j];
                *px = clip3(0, maxv, *px as i32 + d[i * n0 + j]) as u16;
            }
        }
        d.iter_mut().for_each(|v| *v = 0);
    }

    // -- prediction (8.5) -----------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn predict_intra(&mut self, plane: usize, x: usize, y: usize, have_left: bool, have_above: bool, not_on_right: bool, tx_sz: usize, mode: u8) {
        let size = 4usize << tx_sz;
        let bd = self.h.bit_depth;
        let base = 1i32 << (bd - 1);
        let maxv = (1i32 << bd) - 1;
        let (sx, sy) = self.subs(plane);
        let max_x = ((self.mi_cols * 8) >> sx) - 1;
        let max_y = ((self.mi_rows * 8) >> sy) - 1;
        let stride = self.pic.stride[plane];
        let buf = &mut self.pic.planes[plane];
        // above[0] is aboveRow[-1].
        let mut above = [0i32; 65];
        let mut left = [0i32; 32];
        if have_above {
            let row = (y - 1) * stride;
            for i in 0..size {
                above[1 + i] = buf[row + (x + i).min(max_x)] as i32;
            }
            if not_on_right && tx_sz == 0 {
                for i in size..2 * size {
                    above[1 + i] = buf[row + (x + i).min(max_x)] as i32;
                }
            } else {
                for i in size..2 * size {
                    above[1 + i] = above[size];
                }
            }
            above[0] = if have_left { buf[row + (x - 1).min(max_x)] as i32 } else { base + 1 };
        } else {
            for v in above.iter_mut().take(2 * size + 1) {
                *v = base - 1;
            }
        }
        if have_left {
            for (i, l) in left.iter_mut().enumerate().take(size) {
                *l = buf[(y + i).min(max_y) * stride + x - 1] as i32;
            }
        } else {
            for l in left.iter_mut().take(size) {
                *l = base + 1;
            }
        }
        let a = |i: isize| above[(i + 1) as usize];
        let mut pred = [0i32; 32 * 32];
        let p = &mut pred[..size * size];
        let s = size;
        match mode {
            V_PRED => {
                for i in 0..s {
                    for j in 0..s {
                        p[i * s + j] = a(j as isize);
                    }
                }
            }
            H_PRED => {
                for i in 0..s {
                    for j in 0..s {
                        p[i * s + j] = left[i];
                    }
                }
            }
            D207_PRED => {
                for j in 0..s {
                    p[(s - 1) * s + j] = left[s - 1];
                }
                for i in 0..s - 1 {
                    p[i * s] = round2(left[i] + left[i + 1], 1);
                }
                for i in 0..s - 2 {
                    p[i * s + 1] = round2(left[i] + 2 * left[i + 1] + left[i + 2], 2);
                }
                p[(s - 2) * s + 1] = round2(left[s - 2] + 3 * left[s - 1], 2);
                for i in (0..=s - 2).rev() {
                    for j in 2..s {
                        p[i * s + j] = p[(i + 1) * s + j - 2];
                    }
                }
            }
            D45_PRED => {
                for i in 0..s {
                    for j in 0..s {
                        let k = (i + j) as isize;
                        p[i * s + j] = if i + j + 2 < s * 2 { round2(a(k) + a(k + 1) * 2 + a(k + 2), 2) } else { a(2 * s as isize - 1) };
                    }
                }
            }
            D63_PRED => {
                for i in 0..s {
                    for j in 0..s {
                        let k = (i / 2 + j) as isize;
                        p[i * s + j] = if i & 1 == 1 { round2(a(k) + a(k + 1) * 2 + a(k + 2), 2) } else { round2(a(k) + a(k + 1), 1) };
                    }
                }
            }
            D117_PRED => {
                for j in 0..s {
                    let j = j as isize;
                    p[j as usize] = round2(a(j - 1) + a(j), 1);
                }
                p[s] = round2(left[0] + 2 * a(-1) + a(0), 2);
                for j in 1..s {
                    let jj = j as isize;
                    p[s + j] = round2(a(jj - 2) + 2 * a(jj - 1) + a(jj), 2);
                }
                p[2 * s] = round2(a(-1) + 2 * left[0] + left[1], 2);
                for i in 3..s {
                    p[i * s] = round2(left[i - 3] + 2 * left[i - 2] + left[i - 1], 2);
                }
                for i in 2..s {
                    for j in 1..s {
                        p[i * s + j] = p[(i - 2) * s + j - 1];
                    }
                }
            }
            D135_PRED => {
                p[0] = round2(left[0] + 2 * a(-1) + a(0), 2);
                for j in 1..s {
                    let jj = j as isize;
                    p[j] = round2(a(jj - 2) + 2 * a(jj - 1) + a(jj), 2);
                }
                p[s] = round2(a(-1) + 2 * left[0] + left[1], 2);
                for i in 2..s {
                    p[i * s] = round2(left[i - 2] + 2 * left[i - 1] + left[i], 2);
                }
                for i in 1..s {
                    for j in 1..s {
                        p[i * s + j] = p[(i - 1) * s + j - 1];
                    }
                }
            }
            D153_PRED => {
                p[0] = round2(left[0] + a(-1), 1);
                for i in 1..s {
                    p[i * s] = round2(left[i - 1] + left[i], 1);
                }
                p[1] = round2(left[0] + 2 * a(-1) + a(0), 2);
                p[s + 1] = round2(a(-1) + 2 * left[0] + left[1], 2);
                for i in 2..s {
                    p[i * s + 1] = round2(left[i - 2] + 2 * left[i - 1] + left[i], 2);
                }
                for j in 2..s {
                    let jj = j as isize;
                    p[j] = round2(a(jj - 3) + 2 * a(jj - 2) + a(jj - 1), 2);
                }
                for i in 1..s {
                    for j in 2..s {
                        p[i * s + j] = p[(i - 1) * s + j - 2];
                    }
                }
            }
            TM_PRED => {
                for i in 0..s {
                    for j in 0..s {
                        p[i * s + j] = clip3(0, maxv, a(j as isize) + left[i] - a(-1));
                    }
                }
            }
            _ => {
                let log2 = (tx_sz + 2) as u32;
                let v = if have_left && have_above {
                    let sum: i32 = left[..s].iter().sum::<i32>() + above[1..=s].iter().sum::<i32>();
                    (sum + s as i32) >> (log2 + 1)
                } else if have_left {
                    let sum: i32 = left[..s].iter().sum();
                    (sum + (1 << (log2 - 1))) >> log2
                } else if have_above {
                    let sum: i32 = above[1..=s].iter().sum();
                    (sum + (1 << (log2 - 1))) >> log2
                } else {
                    base
                };
                p.iter_mut().for_each(|e| *e = v);
            }
        }
        for i in 0..s {
            let row = (y + i) * stride + x;
            for j in 0..s {
                buf[row + j] = p[i * s + j] as u16;
            }
        }
    }

    /// Motion vector selection (8.5.2.1).
    fn select_mv(&self, plane: usize, rl: usize, block_idx: usize) -> Mv {
        let bm = &self.b.block_mvs[rl];
        if plane == 0 || self.b.mi_size >= BLOCK_8X8 {
            return bm[block_idx];
        }
        let q2 = |v: i32| (if v < 0 { v - 1 } else { v + 1 }) / 2;
        let q4 = |v: i32| (if v < 0 { v - 2 } else { v + 2 }) / 4;
        match (self.h.ssx, self.h.ssy) {
            (0, 0) => bm[block_idx],
            (0, 1) => [q2(bm[block_idx][0] + bm[block_idx + 2][0]), q2(bm[block_idx][1] + bm[block_idx + 2][1])],
            (1, 0) => [q2(bm[block_idx][0] + bm[block_idx + 1][0]), q2(bm[block_idx][1] + bm[block_idx + 1][1])],
            _ => [q4(bm[0][0] + bm[1][0] + bm[2][0] + bm[3][0]), q4(bm[0][1] + bm[1][1] + bm[2][1] + bm[3][1])],
        }
    }

    /// The inter prediction process (8.5.2).
    fn predict_inter(&mut self, plane: usize, x: usize, y: usize, w: usize, h: usize, block_idx: usize) {
        let is_compound = self.b.ref_frame[1] > INTRA_FRAME;
        let (sx, sy) = self.subs(plane);
        let mut preds = [[0u16; 64 * 64]; 2];
        for rl in 0..1 + is_compound as usize {
            let mv = self.select_mv(plane, rl, block_idx);
            // Motion vector clamping (8.5.2.2).
            let bh = NUM_8X8_HIGH[self.b.mi_size as usize] as i32;
            let bw = NUM_8X8_WIDE[self.b.mi_size as usize] as i32;
            let (mr, mc) = (self.b.mi_row as i32, self.b.mi_col as i32);
            let to_top = (-(mr * 8 * 16)) >> sy;
            let to_bottom = (((self.mi_rows as i32 - bh - mr) * 8) * 16) >> sy;
            let to_left = (-(mc * 8 * 16)) >> sx;
            let to_right = (((self.mi_cols as i32 - bw - mc) * 8) * 16) >> sx;
            let spel_left = (4 + ((bw * 8) >> sx)) << 4;
            let spel_right = spel_left - 16;
            let spel_top = (4 + ((bh * 8) >> sy)) << 4;
            let spel_bottom = spel_top - 16;
            let cmv = [clip3(to_top - spel_top, to_bottom + spel_bottom, (2 * mv[0]) >> sy), clip3(to_left - spel_left, to_right + spel_right, (2 * mv[1]) >> sx)];
            // Motion vector scaling (8.5.2.3).
            let ref_idx = self.h.ref_idx[(self.b.ref_frame[rl] - 1) as usize];
            let Some(rp) = self.refs[ref_idx].as_ref() else { continue };
            let xs = ((rp.width as i64) << 14) / self.h.width as i64;
            let ys = ((rp.height as i64) << 14) / self.h.height as i64;
            let base_x = (x as i64 * xs) >> 14;
            let base_y = (y as i64 * ys) >> 14;
            let luma_x = (x << sx) as i64;
            let luma_y = (y << sy) as i64;
            let frac_x = ((16 * luma_x * xs) >> 14) & 15;
            let frac_y = ((16 * luma_y * ys) >> 14) & 15;
            let dx = ((cmv[1] as i64 * xs) >> 14) + frac_x;
            let dy = ((cmv[0] as i64 * ys) >> 14) + frac_y;
            let step_x = (16 * xs) >> 14;
            let step_y = (16 * ys) >> 14;
            let start_x = (base_x << 4) + dx;
            let start_y = (base_y << 4) + dy;
            block_inter(rp, plane, start_x, start_y, step_x, step_y, w, h, &SUBPEL_FILTERS[self.b.interp_filter as usize], self.h.bit_depth, &mut preds[rl]);
        }
        let stride = self.pic.stride[plane];
        let buf = &mut self.pic.planes[plane];
        for i in 0..h {
            let row = (y + i) * stride + x;
            if is_compound {
                for j in 0..w {
                    buf[row + j] = ((preds[0][i * w + j] as u32 + preds[1][i * w + j] as u32 + 1) >> 1) as u16;
                }
            } else {
                buf[row..row + w].copy_from_slice(&preds[0][i * w..i * w + w]);
            }
        }
    }

    // -- loop filter (8.8) ----------------------------------------------

    fn loop_filter(&mut self) {
        let h = self.h;
        if h.lf_level == 0 || (cfg!(test) && std::env::var_os("TIEPHOID_VP9_NOLF").is_some()) {
            return;
        }
        // 8.8.1
        let lvl: [_; 8] = std::array::from_fn(|seg| h.filter_levels(seg));
        // The planes don't touch each other: luma on one thread, chroma on
        // another, each in superblock raster order.
        let mut planes = std::mem::take(&mut self.pic.planes);
        let [p0, p1, p2] = &mut planes;
        let this = &*self;
        let run = |plane: usize, buf: &mut [u16]| {
            for row in (0..this.mi_rows).step_by(8) {
                for col in (0..this.mi_cols).step_by(8) {
                    for pass in 0..2 {
                        this.sb_loop_filter(plane, pass, row, col, &lvl, buf);
                    }
                }
            }
        };
        if super::pool::threads() > 1 {
            std::thread::scope(|s| {
                s.spawn(|| run(0, p0));
                run(1, p1);
                run(2, p2);
            });
        } else {
            run(0, p0);
            run(1, p1);
            run(2, p2);
        }
        self.pic.planes = planes;
    }

    /// The superblock loop filter process (8.8.2).
    #[allow(clippy::too_many_arguments)]
    fn sb_loop_filter(&self, plane: usize, pass: usize, row: usize, col: usize, lvl: &[[[u8; 2]; 4]; 8], buf: &mut [u16]) {
        let (sub_x, sub_y) = self.subs(plane);
        let (dx, dy, sub, edge_len) = if pass == 0 { (1usize, 0usize, sub_x, 64 >> sub_y) } else { (0, 1, sub_y, 64 >> sub_x) };
        let bd = self.h.bit_depth;
        let mi_cols = self.mi_cols;
        let mi_rows = self.mi_rows;
        let stride = self.pic.stride[plane];
        let sharp = self.h.lf_sharpness;
        let shift = if sharp > 4 {
            2
        } else if sharp > 0 {
            1
        } else {
            0
        };
        for edge in 0..(16usize >> sub) {
            let mut last_key = usize::MAX;
            let mut decision: Option<(usize, usize, i32, i32, i32, bool, bool, bool)> = None;
            for i in 0..edge_len {
                let (x, y) = if pass == 0 { (col * 8 + edge * (4 << sub_x), row * 8 + (i << sub_y)) } else { (col * 8 + (i << sub_x), row * 8 + edge * (4 << sub_y)) };
                // onScreen
                if x >= 8 * mi_cols || y >= 8 * mi_rows || (pass == 0 && x == 0) || (pass == 1 && y == 0) {
                    continue;
                }
                let loop_col = ((x >> 3) >> sub_x) << sub_x;
                let loop_row = ((y >> 3) >> sub_y) << sub_y;
                let mi = loop_row * self.stride + loop_col;
                // The per-block decision, except isTxEdge's x test for chroma rows.
                if mi != last_key {
                    last_key = mi;
                    let mi_size = self.mi_sizes[mi];
                    let tx_size = self.tx_sizes[mi] as usize;
                    let tx_sz = if plane > 0 {
                        if mi_size < BLOCK_8X8 {
                            0
                        } else {
                            let uv = SS_SIZE_LOOKUP[mi_size as usize][self.h.ssx as usize][self.h.ssy as usize];
                            tx_size.min(MAX_TXSIZE_LOOKUP[uv as usize] as usize)
                        }
                    } else {
                        tx_size
                    };
                    let sb_size = if sub == 0 { mi_size } else { mi_size.max(BLOCK_16X16) };
                    let skip = self.skips[mi] != 0;
                    let rf = self.ref_frames[mi][0];
                    let is_intra = rf <= INTRA_FRAME;
                    let is_block_edge = if pass == 0 { x % (8 * NUM_8X8_WIDE[sb_size as usize] as usize) == 0 } else { y % (8 * NUM_8X8_HIGH[sb_size as usize] as usize) == 0 };
                    let is32 = edge % 8 == 0;
                    // filter size (8.8.3): at a chroma-subsampled picture edge the wide
                    // filter (size 2) has no samples past the edge, so drop to size 1.
                    // Horizontal pass uses the last MI column; vertical pass the last row.
                    let base_size = if tx_sz == 0 && is32 { 1 } else { tx_sz.min(2) };
                    let at_chroma_edge = (pass == 0 && sub_x == 1 && (x >> 3) == mi_cols - 1)
                        || (pass == 1 && sub_y == 1 && (y >> 3) == mi_rows - 1);
                    let filter_size = if base_size == 2 && at_chroma_edge { 1 } else { base_size };
                    // adaptive filter strength (8.8.4)
                    let seg = self.seg_ids[mi] as usize;
                    let mode = self.y_modes[mi];
                    let mode_type = (mode == NEARESTMV || mode == NEARMV || mode == NEWMV) as usize;
                    let l = lvl[seg][rf.max(0) as usize][mode_type] as i32;
                    let limit = if sharp > 0 { clip3(1, 9 - sharp, l >> shift) } else { (l >> shift).max(1) };
                    let blimit = 2 * (l + 2) + limit;
                    decision = Some((tx_sz, filter_size, l, limit, blimit, is_block_edge, is_intra, skip));
                }
                let Some((tx_sz, filter_size, l, limit, blimit, is_block_edge, is_intra, skip)) = decision else { continue };
                let is_tx_edge = if pass == 1 && sub_x == 1 && mi_cols & 1 == 1 && edge & 1 == 1 && (x + 8) >= mi_cols * 8 {
                    false
                } else {
                    edge % (1 << tx_sz) == 0
                };
                let apply = is_block_edge || (is_tx_edge && (is_intra || !skip));
                if !apply || l == 0 {
                    continue;
                }
                let px = x >> sub_x;
                let py = y >> sub_y;
                let idx = py * stride + px;
                let step = if pass == 0 { dx } else { dy * stride };
                filter_sample(buf, idx, step, limit, blimit, l >> 4, filter_size, bd);
            }
        }
    }
}

/// get_scan (6.4.25).
fn scan_for(tx_sz: usize, tx_type: u8) -> &'static [u16] {
    match (tx_sz, tx_type) {
        (0, ADST_DCT) => &ROW_SCAN_4X4,
        (0, DCT_ADST) => &COL_SCAN_4X4,
        (0, _) => &DEFAULT_SCAN_4X4,
        (1, ADST_DCT) => &ROW_SCAN_8X8,
        (1, DCT_ADST) => &COL_SCAN_8X8,
        (1, _) => &DEFAULT_SCAN_8X8,
        (2, ADST_DCT) => &ROW_SCAN_16X16,
        (2, DCT_ADST) => &COL_SCAN_16X16,
        (2, _) => &DEFAULT_SCAN_16X16,
        _ => &DEFAULT_SCAN_32X32,
    }
}

#[inline]
fn pareto(node: usize, prob: u8) -> u8 {
    let x = (prob as usize - 1) / 2;
    if prob & 1 == 1 {
        PARETO[x][node - 2]
    } else {
        ((PARETO[x][node - 2] as u32 + PARETO[x + 1][node - 2] as u32) >> 1) as u8
    }
}

fn read_coef(bd: &mut BoolDec, token: usize, bit_depth: u32) -> i32 {
    let cat = EXTRA_BITS[token][0] as usize;
    let num_extra = EXTRA_BITS[token][1] as u32;
    let mut coef = EXTRA_BITS[token][2] as i32;
    if token == 10 {
        for e in 0..bit_depth - 8 {
            if bd.read(255) {
                coef += 1 << (5 + bit_depth - e);
            }
        }
    }
    for e in 0..num_extra {
        if bd.read(CAT_PROBS[cat][e as usize]) {
            coef += 1 << (num_extra - 1 - e);
        }
    }
    coef
}

fn use_mv_hp(d: Mv) -> bool {
    (d[0].abs() >> 3) < 8 && (d[1].abs() >> 3) < 8
}

/// Block inter prediction (8.5.2.4) into `out` (w x h). Positions in 1/16
/// samples.
#[allow(clippy::too_many_arguments)]
/// One horizontal 8-tap row into `out` (src needs `out.len() + 7` samples).
fn vp9_hfilter_row(src: &[u16], f: &[i32; 8], maxv: i32, out: &mut [u16]) {
    let w = out.len();
    let mut c = 0;
    #[cfg(target_arch = "x86_64")]
    if w >= 8 && std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked; reads stay inside src (caller guarantees +7).
        unsafe {
            c = vp9_hfilter_row_avx2(src, f, maxv, out);
        }
    }
    while c < w {
        let mut sum = 0i32;
        for t in 0..8 {
            sum += f[t] * src[c + t] as i32;
        }
        out[c] = clip3(0, maxv, (sum + 64) >> 7) as u16;
        c += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn vp9_hfilter_row_avx2(src: &[u16], f: &[i32; 8], maxv: i32, out: &mut [u16]) -> usize {
    use std::arch::x86_64::*;
    let w = out.len() & !7;
    let pair = |t: usize| _mm256_set1_epi32(((f[t + 1] as i16 as u16 as u32) << 16 | (f[t] as i16 as u16 as u32)) as i32);
    let k = [pair(0), pair(2), pair(4), pair(6)];
    let rnd = _mm256_set1_epi32(64);
    let zero = _mm256_setzero_si256();
    let vmax = _mm256_set1_epi32(maxv);
    let p = src.as_ptr();
    let mut c = 0;
    while c < w {
        let mut acc = rnd;
        for (j, kj) in k.iter().enumerate() {
            let t = 2 * j;
            let a = _mm_loadu_si128(p.add(c + t) as *const __m128i);
            let b = _mm_loadu_si128(p.add(c + t + 1) as *const __m128i);
            let lo = _mm_unpacklo_epi16(a, b);
            let hi = _mm_unpackhi_epi16(a, b);
            let ab = _mm256_set_m128i(hi, lo);
            acc = _mm256_add_epi32(acc, _mm256_madd_epi16(ab, *kj));
        }
        // (sum + 64) >> 7, then clamp to [0, maxv].
        let shifted = _mm256_srai_epi32(acc, 7);
        let clipped = _mm256_min_epi32(_mm256_max_epi32(shifted, zero), vmax);
        let lo32 = _mm256_castsi256_si128(clipped);
        let hi32 = _mm256_extracti128_si256(clipped, 1);
        let p16 = _mm_packs_epi32(lo32, hi32);
        _mm_storeu_si128(out.as_mut_ptr().add(c) as *mut __m128i, p16);
        c += 8;
    }
    c
}

/// Vertical 8-tap for one output row: 8 columns at a time. Returns columns written.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn vp9_vfilter_row_avx2(inter: &[u16], w: usize, r: usize, f: &[i32; 8], maxv: i32, out: &mut [u16]) -> usize {
    use std::arch::x86_64::*;
    let n = out.len() & !7;
    let fv: [__m256i; 8] = std::array::from_fn(|t| _mm256_set1_epi32(f[t]));
    let rnd = _mm256_set1_epi32(64);
    let zero = _mm256_setzero_si256();
    let vmax = _mm256_set1_epi32(maxv);
    let mut c = 0;
    while c < n {
        let mut acc = rnd;
        for t in 0..8 {
            // Load 8 u16 → 8 i32.
            let v = _mm_loadu_si128(inter.as_ptr().add((r + t) * w + c) as *const __m128i);
            let wide = _mm256_cvtepu16_epi32(v);
            acc = _mm256_add_epi32(acc, _mm256_mullo_epi32(wide, fv[t]));
        }
        let shifted = _mm256_srai_epi32(acc, 7);
        let clipped = _mm256_min_epi32(_mm256_max_epi32(shifted, zero), vmax);
        let lo32 = _mm256_castsi256_si128(clipped);
        let hi32 = _mm256_extracti128_si256(clipped, 1);
        let p16 = _mm_packs_epi32(lo32, hi32);
        _mm_storeu_si128(out.as_mut_ptr().add(c) as *mut __m128i, p16);
        c += 8;
    }
    c
}

/// Vertical-only filter from a strided plane window (`base` points at the
/// first tap row's first output column).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn vp9_vfilter_from_plane_avx2(
    s: &[u16],
    ss: usize,
    base: usize,
    r: usize,
    f: &[i32; 8],
    maxv: i32,
    out: &mut [u16],
) -> usize {
    use std::arch::x86_64::*;
    let n = out.len() & !7;
    let fv: [__m256i; 8] = std::array::from_fn(|t| _mm256_set1_epi32(f[t]));
    let rnd = _mm256_set1_epi32(64);
    let zero = _mm256_setzero_si256();
    let vmax = _mm256_set1_epi32(maxv);
    let mut c = 0;
    while c < n {
        let mut acc = rnd;
        for t in 0..8 {
            let v = _mm_loadu_si128(s.as_ptr().add(base + (r + t) * ss + c) as *const __m128i);
            let wide = _mm256_cvtepu16_epi32(v);
            acc = _mm256_add_epi32(acc, _mm256_mullo_epi32(wide, fv[t]));
        }
        let shifted = _mm256_srai_epi32(acc, 7);
        let clipped = _mm256_min_epi32(_mm256_max_epi32(shifted, zero), vmax);
        let lo32 = _mm256_castsi256_si128(clipped);
        let hi32 = _mm256_extracti128_si256(clipped, 1);
        let p16 = _mm_packs_epi32(lo32, hi32);
        _mm_storeu_si128(out.as_mut_ptr().add(c) as *mut __m128i, p16);
        c += 8;
    }
    c
}

fn block_inter(rp: &Pic, plane: usize, x: i64, y: i64, xs: i64, ys: i64, w: usize, h: usize, filt: &[[i32; 8]; 16], bd: u32, out: &mut [u16]) {
    let (psx, psy) = if plane == 0 { (0, 0) } else { (rp.ssx, rp.ssy) };
    let last_x = (((rp.width as i64) + psx as i64) >> psx) - 1;
    let last_y = (((rp.height as i64) + psy as i64) >> psy) - 1;
    let stride = rp.stride[plane];
    let src = &rp.planes[plane];
    let maxv = (1i32 << bd) - 1;
    let clip = |s: i32| clip3(0, maxv, (s + 64) >> 7) as u16;
    if xs == 16 && ys == 16 {
        let x0 = (x >> 4) - 3;
        let y0 = (y >> 4) - 3;
        let fx = (x & 15) as usize;
        let fy = (y & 15) as usize;
        let (bw, bh) = (w + 7, h + 7);
        let mut tmp = [0u16; 71 * 71];
        let (s, ss, off): (&[u16], usize, usize) = if x0 >= 0 && y0 >= 0 && x0 + bw as i64 - 1 <= last_x && y0 + bh as i64 - 1 <= last_y {
            (src, stride, y0 as usize * stride + x0 as usize)
        } else {
            for r in 0..bh {
                let ry = (y0 + r as i64).clamp(0, last_y) as usize * stride;
                for c in 0..bw {
                    tmp[r * bw + c] = src[ry + (x0 + c as i64).clamp(0, last_x) as usize];
                }
            }
            (&tmp, bw, 0)
        };
        if fx == 0 && fy == 0 {
            for r in 0..h {
                let o = off + (r + 3) * ss + 3;
                out[r * w..r * w + w].copy_from_slice(&s[o..o + w]);
            }
        } else if fy == 0 {
            let f = &filt[fx];
            for r in 0..h {
                let o = off + (r + 3) * ss;
                vp9_hfilter_row(&s[o..], f, maxv, &mut out[r * w..r * w + w]);
            }
        } else if fx == 0 {
            let f = &filt[fy];
            #[cfg(target_arch = "x86_64")]
            let use_avx2 = w >= 8 && std::arch::is_x86_feature_detected!("avx2");
            #[cfg(not(target_arch = "x86_64"))]
            let use_avx2 = false;
            for r in 0..h {
                let mut c = 0;
                if use_avx2 {
                    #[cfg(target_arch = "x86_64")]
                    // SAFETY: AVX2 checked; vertical taps stay inside the padded window.
                    unsafe {
                        c = vp9_vfilter_from_plane_avx2(s, ss, off + 3, r, f, maxv, &mut out[r * w..r * w + w]);
                    }
                }
                while c < w {
                    let mut sum = 0;
                    for t in 0..8 {
                        sum += f[t] * s[off + (r + t) * ss + c + 3] as i32;
                    }
                    out[r * w + c] = clip(sum);
                    c += 1;
                }
            }
        } else {
            let mut inter = [0u16; 71 * 64];
            let f = &filt[fx];
            for r in 0..bh {
                let o = off + r * ss;
                vp9_hfilter_row(&s[o..], f, maxv, &mut inter[r * w..r * w + w]);
            }
            let f = &filt[fy];
            #[cfg(target_arch = "x86_64")]
            let use_avx2 = w >= 8 && std::arch::is_x86_feature_detected!("avx2");
            #[cfg(not(target_arch = "x86_64"))]
            let use_avx2 = false;
            for r in 0..h {
                let mut c = 0;
                if use_avx2 {
                    #[cfg(target_arch = "x86_64")]
                    // SAFETY: AVX2 checked; vertical taps stay inside `inter`.
                    unsafe {
                        c = vp9_vfilter_row_avx2(&inter, w, r, f, maxv, &mut out[r * w..r * w + w]);
                    }
                }
                while c < w {
                    let mut sum = 0;
                    for t in 0..8 {
                        sum += f[t] * inter[(r + t) * w + c] as i32;
                    }
                    out[r * w + c] = clip(sum);
                    c += 1;
                }
            }
        }
        return;
    }
    // Scaled reference: horizontal per-column (inside taps → contiguous MAC);
    // vertical across the intermediate uses the same AVX2 row path as unscaled HV.
    let ih = ((((h as i64 - 1) * ys + 15) >> 4) + 8) as usize;
    let mut inter = vec![0u16; ih * w];
    let h_inside = |p: i64| {
        let b = (p >> 4) - 3;
        b >= 0 && b + 7 <= last_x
    };
    #[cfg(target_arch = "x86_64")]
    let use_h_avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let use_h_avx2 = false;
    for r in 0..ih {
        let ry = ((y >> 4) + r as i64 - 3).clamp(0, last_y) as usize * stride;
        let row = &src[ry..];
        for c in 0..w {
            let p = x + xs * c as i64;
            let f = &filt[(p & 15) as usize];
            inter[r * w + c] = if use_h_avx2 && h_inside(p) {
                #[cfg(target_arch = "x86_64")]
                // SAFETY: AVX2 checked; eight taps sit inside `row`.
                unsafe {
                    vp9_scaled_h_mac8(row, ((p >> 4) - 3) as usize, f, maxv)
                }
                #[cfg(not(target_arch = "x86_64"))]
                {
                    let mut sum = 0;
                    for t in 0..8 {
                        sum += f[t] * row[((p >> 4) + t as i64 - 3) as usize] as i32;
                    }
                    clip(sum)
                }
            } else {
                let mut sum = 0;
                for t in 0..8 {
                    sum += f[t] * row[((p >> 4) + t as i64 - 3).clamp(0, last_x) as usize] as i32;
                }
                clip(sum)
            };
        }
    }
    #[cfg(target_arch = "x86_64")]
    let use_v_avx2 = w >= 8 && std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let use_v_avx2 = false;
    for r in 0..h {
        let p = (y & 15) + ys * r as i64;
        let f = &filt[(p & 15) as usize];
        let base = (p >> 4) as usize;
        let mut c = 0;
        if use_v_avx2 {
            #[cfg(target_arch = "x86_64")]
            // SAFETY: AVX2 checked; vertical taps stay inside `inter`.
            unsafe {
                c = vp9_vfilter_row_avx2(&inter, w, base, f, maxv, &mut out[r * w..r * w + w]);
            }
        }
        while c < w {
            let mut sum = 0;
            for t in 0..8 {
                sum += f[t] * inter[(base + t) * w + c] as i32;
            }
            out[r * w + c] = clip(sum);
            c += 1;
        }
    }
}

/// Scaled horizontal: eight contiguous taps × 8-tap filter → clipped u16.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn vp9_scaled_h_mac8(row: &[u16], base: usize, f: &[i32; 8], maxv: i32) -> u16 {
    use std::arch::x86_64::*;
    let a = _mm_loadu_si128(row.as_ptr().add(base) as *const __m128i);
    // Filter coeffs fit i16 (−24…128); samples are ≤12-bit.
    let fi = [
        f[0] as i16, f[1] as i16, f[2] as i16, f[3] as i16, f[4] as i16, f[5] as i16, f[6] as i16, f[7] as i16,
    ];
    let fv = _mm_loadu_si128(fi.as_ptr() as *const __m128i);
    let prod = _mm_madd_epi16(a, fv);
    let hi = _mm_shuffle_epi32(prod, 0b11_10_11_10);
    let s2 = _mm_add_epi32(prod, hi);
    let s1 = _mm_add_epi32(s2, _mm_shuffle_epi32(s2, 0b01_01_01_01));
    let sum = _mm_cvtsi128_si32(s1);
    clip3(0, maxv, (sum + 64) >> 7) as u16
}

// ---------------------------------------------------------------------------
// inverse transforms (8.7)

#[inline]
fn cos64(angle: i32) -> i64 {
    let a = angle & 127;
    (if a <= 32 {
        COS64[a as usize]
    } else if a <= 64 {
        -COS64[(64 - a) as usize]
    } else if a <= 96 {
        -COS64[(a - 64) as usize]
    } else {
        COS64[(128 - a) as usize]
    }) as i64
}

#[inline]
fn sin64(angle: i32) -> i64 {
    cos64(angle - 32)
}

fn brev(bits: u32, x: usize) -> usize {
    let mut t = 0;
    for i in 0..bits {
        t |= ((x >> i) & 1) << (bits - 1 - i);
    }
    t
}

/// B( a, b, angle, flip ).
#[inline]
fn bf(t: &mut [i32], a: usize, b: usize, angle: i32, flip: bool) {
    let x = t[a] as i64 * cos64(angle) - t[b] as i64 * sin64(angle);
    let y = t[a] as i64 * sin64(angle) + t[b] as i64 * cos64(angle);
    t[a] = round2_64(x, 14);
    t[b] = round2_64(y, 14);
    if flip {
        t.swap(a, b);
    }
}

/// H( a, b, flip ).
#[inline]
fn hd(t: &mut [i32], a: usize, b: usize, flip: bool) {
    let (a, b) = if flip { (b, a) } else { (a, b) };
    let x = t[a];
    let y = t[b];
    t[a] = x + y;
    t[b] = x - y;
}

/// The inverse DCT process (8.7.1.3) on a permuted array.
fn idct_core(t: &mut [i32], n: usize) {
    let n0 = 1usize << n;
    let n1 = n0 >> 1;
    let n2 = n0 >> 2;
    let n3 = n0 >> 3;
    if n == 2 {
        bf(t, 0, 1, 16, true);
    } else {
        idct_core(t, n - 1);
    }
    for i in 0..n2 {
        bf(t, n1 + i, n0 - 1 - i, 32 - brev(5, n1 + i) as i32, false);
    }
    if n >= 3 {
        for i in 0..n3 {
            for j in 0..2 {
                hd(t, n1 + 4 * i + 2 * j, n1 + 1 + 4 * i + 2 * j, j == 1);
            }
        }
    }
    if n == 5 {
        for i in 0..2 {
            for j in 0..2 {
                bf(t, n0 - n + 3 - n2 * j - 4 * i, n1 + n - 4 + n2 * j + 4 * i, 28 - 16 * i as i32 + 56 * j as i32, true);
            }
        }
        for i in 0..2 {
            for j in 0..4 {
                hd(t, n1 + n3 * j + i, n1 + n2 - 5 + n3 * j - i, j & 1 == 1);
            }
        }
    }
    if n >= 4 {
        for i in 0..=(n == 5) as usize {
            for j in 0..2 {
                bf(t, n0 - n + 2 - i - n2 * j, n1 + n - 3 + i + n2 * j, 24 + 48 * j as i32, true);
            }
        }
        for i in 0..=(2 * n - 7) {
            for j in 0..2 {
                hd(t, n1 + n2 * j + i, n1 + n2 - 1 + n2 * j - i, j & 1 == 1);
            }
        }
    }
    if n >= 3 {
        for i in 0..n3 {
            bf(t, n0 - n3 - 1 - i, n1 + n3 + i, 16, true);
        }
    }
    for i in 0..n1 {
        hd(t, i, n0 - 1 - i, false);
    }
}

fn idct(t: &mut [i32], n: usize) {
    let n0 = 1usize << n;
    let mut copy = [0i32; 32];
    copy[..n0].copy_from_slice(&t[..n0]);
    for i in 0..n0 {
        t[i] = copy[brev(n as u32, i)];
    }
    idct_core(t, n);
}

fn adst_in_perm(t: &mut [i32], n: usize) {
    let n0 = 1usize << n;
    let n1 = n0 >> 1;
    let mut copy = [0i32; 16];
    copy[..n0].copy_from_slice(&t[..n0]);
    for i in 0..n1 {
        t[2 * i] = copy[n0 - 1 - 2 * i];
        t[2 * i + 1] = copy[2 * i];
    }
}

fn adst_out_perm(t: &mut [i32], n: usize) {
    let mut copy = [0i32; 16];
    copy[..1 << n].copy_from_slice(&t[..1 << n]);
    if n == 4 {
        for a in 0..2 {
            for b in 0..2 {
                for c in 0..2 {
                    for d in 0..2 {
                        t[8 * a + 4 * b + 2 * c + d] = copy[8 * (d ^ c) + 4 * (c ^ b) + 2 * (b ^ a) + a];
                    }
                }
            }
        }
    } else {
        for a in 0..2 {
            for b in 0..2 {
                for c in 0..2 {
                    t[4 * a + 2 * b + c] = copy[4 * (c ^ b) + 2 * (b ^ a) + a];
                }
            }
        }
    }
}

/// SB( a, b, angle, flip ).
#[inline]
fn sbf(t: &[i32], s: &mut [i64], a: usize, b: usize, angle: i32, flip: bool) {
    s[a] = t[a] as i64 * cos64(angle) - t[b] as i64 * sin64(angle);
    s[b] = t[a] as i64 * sin64(angle) + t[b] as i64 * cos64(angle);
    if flip {
        s.swap(a, b);
    }
}

/// SH( a, b ).
#[inline]
fn shd(t: &mut [i32], s: &[i64], a: usize, b: usize) {
    t[a] = round2_64(s[a] + s[b], 14);
    t[b] = round2_64(s[a] - s[b], 14);
}

fn adst4(t: &mut [i32]) {
    const S1: i64 = 5283;
    const S2: i64 = 9929;
    const S3: i64 = 13377;
    const S4: i64 = 15212;
    let (t0, t1, t2, t3) = (t[0] as i64, t[1] as i64, t[2] as i64, t[3] as i64);
    let s0 = S1 * t0;
    let s1 = S2 * t0;
    let s2 = S3 * t1;
    let s3 = S4 * t2;
    let s4 = S1 * t2;
    let s5 = S2 * t3;
    let s6 = S4 * t3;
    let v = t0 - t2 + t3;
    let s7 = S3 * v;
    let x0 = s0 + s3 + s5;
    let x1 = s1 - s4 - s6;
    let x2 = s7;
    let x3 = s2;
    t[0] = round2_64(x0 + x3, 14);
    t[1] = round2_64(x1 + x3, 14);
    t[2] = round2_64(x2, 14);
    t[3] = round2_64(x0 + x1 - x3, 14);
}

fn adst8(t: &mut [i32]) {
    let mut s = [0i64; 8];
    adst_in_perm(t, 3);
    for i in 0..4 {
        sbf(t, &mut s, 2 * i, 1 + 2 * i, 30 - 8 * i as i32, true);
    }
    for i in 0..4 {
        shd(t, &s, i, 4 + i);
    }
    for i in 0..2 {
        sbf(t, &mut s, 4 + 3 * i, 5 + i, 24 - 16 * i as i32, true);
    }
    for i in 0..2 {
        shd(t, &s, 4 + i, 6 + i);
    }
    for i in 0..2 {
        hd(t, i, 2 + i, false);
    }
    for i in 0..2 {
        bf(t, 2 + 4 * i, 3 + 4 * i, 16, true);
    }
    adst_out_perm(t, 3);
    for i in 0..4 {
        t[1 + 2 * i] = -t[1 + 2 * i];
    }
}

fn adst16(t: &mut [i32]) {
    let mut s = [0i64; 16];
    adst_in_perm(t, 4);
    for i in 0..8 {
        sbf(t, &mut s, 2 * i, 1 + 2 * i, 31 - 4 * i as i32, true);
    }
    for i in 0..8 {
        shd(t, &s, i, 8 + i);
    }
    for i in 0..4 {
        sbf(t, &mut s, 8 + 2 * i, 9 + 2 * i, 28 - 16 * i as i32, true);
    }
    for i in 0..4 {
        shd(t, &s, 8 + i, 12 + i);
    }
    for i in 0..4 {
        hd(t, i, 4 + i, false);
    }
    for i in 0..2 {
        for j in 0..2 {
            sbf(t, &mut s, 4 + 8 * i + 3 * j, 5 + 8 * i + j, 24 - 16 * j as i32, true);
        }
    }
    for i in 0..2 {
        for j in 0..2 {
            shd(t, &s, 4 + 8 * j + i, 6 + 8 * j + i);
        }
    }
    for i in 0..2 {
        for j in 0..2 {
            hd(t, 8 * j + i, 2 + 8 * j + i, false);
        }
    }
    for i in 0..2 {
        for j in 0..2 {
            bf(t, 2 + 4 * j + 8 * i, 3 + 4 * j + 8 * i, 48 + 64 * (i ^ j) as i32, false);
        }
    }
    adst_out_perm(t, 4);
    for i in 0..2 {
        for j in 0..2 {
            t[1 + 12 * j + 2 * i] = -t[1 + 12 * j + 2 * i];
        }
    }
}

fn adst(t: &mut [i32], n: usize) {
    match n {
        2 => adst4(t),
        3 => adst8(t),
        _ => adst16(t),
    }
}

fn wht(t: &mut [i32], shift: u32) {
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

/// The 2D inverse transform (8.7.2), in place on the n0 x n0 block `d`.
fn inverse_transform_2d(d: &mut [i32], n: u32, tx_type: u8, lossless: bool) {
    let n = n as usize;
    let n0 = 1usize << n;
    let mut t = [0i32; 32];
    // rows
    let row_dct = tx_type == DCT_DCT || tx_type == ADST_DCT;
    for i in 0..n0 {
        let row = &mut d[i * n0..i * n0 + n0];
        if row.iter().all(|&v| v == 0) {
            continue;
        }
        t[..n0].copy_from_slice(row);
        if lossless {
            wht(&mut t, 2);
        } else if row_dct {
            idct(&mut t, n);
        } else {
            adst(&mut t, n);
        }
        row.copy_from_slice(&t[..n0]);
    }
    // columns
    let col_dct = tx_type == DCT_DCT || tx_type == DCT_ADST;
    let shift = (n as u32 + 2).min(6);
    for j in 0..n0 {
        for i in 0..n0 {
            t[i] = d[i * n0 + j];
        }
        if lossless {
            wht(&mut t, 0);
        } else if col_dct {
            idct(&mut t, n);
        } else {
            adst(&mut t, n);
        }
        for i in 0..n0 {
            d[i * n0 + j] = if lossless { t[i] } else { round2(t[i], shift) };
        }
    }
}

// ---------------------------------------------------------------------------
// loop filter samples (8.8.5)

#[allow(clippy::too_many_arguments)]
#[inline]
fn filter_sample(buf: &mut [u16], idx: usize, step: usize, limit: i32, blimit: i32, thresh: i32, filter_size: usize, bd: u32) {
    // v[8 + k] is the sample k steps past the edge (q0 at k = 0, p0 at -1).
    let reach = if filter_size >= 2 { 8 } else { 4 };
    let mut v = [0i32; 16];
    for k in 0..reach {
        v[8 + k] = buf[idx + k * step] as i32;
        v[7 - k] = buf[idx - (k + 1) * step] as i32;
    }
    let (q0, q1, q2, q3) = (v[8], v[9], v[10], v[11]);
    let (p0, p1, p2, p3) = (v[7], v[6], v[5], v[4]);
    let sh = bd - 8;
    // filter mask (8.8.5.1)
    let thresh_bd = thresh << sh;
    let hev = (p1 - p0).abs() > thresh_bd || (q1 - q0).abs() > thresh_bd;
    let limit_bd = limit << sh;
    let blimit_bd = blimit << sh;
    let mask = (p3 - p2).abs() > limit_bd
        || (p2 - p1).abs() > limit_bd
        || (p1 - p0).abs() > limit_bd
        || (q1 - q0).abs() > limit_bd
        || (q2 - q1).abs() > limit_bd
        || (q3 - q2).abs() > limit_bd
        || (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 > blimit_bd;
    if mask {
        return;
    }
    let one = 1 << sh;
    let flat = filter_size >= 1 && !((p1 - p0).abs() > one || (q1 - q0).abs() > one || (p2 - p0).abs() > one || (q2 - q0).abs() > one || (p3 - p0).abs() > one || (q3 - q0).abs() > one);
    let flat2 = filter_size >= 2 && flat && (0..4).all(|k| (v[k] - p0).abs() <= one && (v[12 + k] - q0).abs() <= one);
    if filter_size == 0 || !flat {
        // narrow filter (8.8.5.2)
        let lo = -(1 << (bd - 1));
        let hi = (1 << (bd - 1)) - 1;
        let c4 = |v: i32| clip3(lo, hi, v);
        let off = 0x80 << sh;
        let ps1 = p1 - off;
        let ps0 = p0 - off;
        let qs0 = q0 - off;
        let qs1 = q1 - off;
        let mut filter = if hev { c4(ps1 - qs1) } else { 0 };
        filter = c4(filter + 3 * (qs0 - ps0));
        let filter1 = c4(filter + 4) >> 3;
        let filter2 = c4(filter + 3) >> 3;
        buf[idx] = (c4(qs0 - filter1) + off) as u16;
        buf[idx - step] = (c4(ps0 + filter2) + off) as u16;
        if !hev {
            let f = round2(filter1, 1);
            buf[idx + step] = (c4(qs1 - f) + off) as u16;
            buf[idx - 2 * step] = (c4(ps1 + f) + off) as u16;
        }
    } else {
        // wide filter (8.8.5.3)
        let log2 = if filter_size == 1 || !flat2 { 3 } else { 4 };
        let n = (1isize << (log2 - 1)) - 1;
        let at = |k: isize| v[(8 + k) as usize];
        let mut f = [0i32; 16];
        for i in -n..n {
            let mut t = at(i);
            for j in -n..=n {
                t += at((i + j).clamp(-(n + 1), n));
            }
            f[(i + n) as usize] = round2(t, log2);
        }
        for i in -n..n {
            let pos = (idx as isize + i * step as isize) as usize;
            buf[pos] = f[(i + n) as usize] as u16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A damaged picture cut into tiles (each on a thread of its own) is an error or noise,
    /// never a crash. (tests/fixtures/vp9_tiles.webm: ffmpeg -f lavfi -i testsrc2=s=512x64:r=10
    /// -frames:v 2 -pix_fmt yuv420p -c:v libvpx-vp9 -tile-columns 1 -b:v 200k.)
    #[test]
    fn damaged_tiles_never_crash() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vp9_tiles.webm");
        let mut dmx = crate::media::open(&p).unwrap();
        let mut packets = Vec::new();
        while let Ok(Some(p)) = dmx.next_packet() {
            packets.push(p.data.to_vec());
        }
        assert_eq!(packets.len(), 2);
        let mut d = Vp9Decoder::new();
        assert_eq!(d.decode(&packets[0]).unwrap().len(), 1);
        let mut tile_errors = 0;
        for i in 0..packets[0].len() {
            let mut bad = packets[0].clone();
            bad[i] ^= 0x80;
            let mut d = Vp9Decoder::new();
            if d.decode(&bad).is_err_and(|e| e.contains("marker bit")) {
                tile_errors += 1;
            }
        }
        // The compressed header's marker bit, and each tile's.
        assert_eq!(tile_errors, 3, "the file has two tiles");
    }

    #[test]
    fn dct_matches_its_definition_for_a_dc_block() {
        // A DC-only block gives a flat result through the full transform.
        for n in 2..=5u32 {
            let n0 = 1usize << n;
            let mut d = vec![0i32; n0 * n0];
            d[0] = 1000;
            inverse_transform_2d(&mut d, n, DCT_DCT, false);
            let v = round2_64(1000 * 11585, 14);
            let w = round2_64(v as i64 * 11585, 14);
            let want = round2(w, (n + 2).min(6));
            assert!(d.iter().all(|&x| x == want), "n {n}: {:?} vs {want}", &d[..4]);
        }
    }

    #[test]
    fn transforms_follow_their_basis_functions() {
        // Each 1-D transform of a unit coefficient k (scaled by 2^14) is a
        // sampled basis function: cos(pi (2i+1) k / 2N) for the DCT (k = 0 at
        // 1/sqrt 2), sin(pi (2i+1)(2k+1) / 4N) for the 8 and 16 point ADST.
        use std::f64::consts::PI;
        for n in 2..=5usize {
            let n0 = 1 << n;
            for k in 0..n0 {
                let mut t = [0i32; 32];
                t[k] = 16384;
                idct(&mut t, n);
                for i in 0..n0 {
                    let want = 16384.0 * (PI * (2 * i + 1) as f64 * k as f64 / (2 * n0) as f64).cos() * if k == 0 { 0.5f64.sqrt() } else { 1.0 };
                    assert!((t[i] as f64 - want).abs() < 4.0, "dct{n0} k {k} i {i}: {} vs {want:.1}", t[i]);
                }
            }
        }
        for n in 3..=4usize {
            let n0 = 1 << n;
            for k in 0..n0 {
                let mut t = [0i32; 32];
                t[k] = 16384;
                adst(&mut t, n);
                for i in 0..n0 {
                    let want = 16384.0 * (PI * (2 * i + 1) as f64 * (2 * k + 1) as f64 / (4 * n0) as f64).sin();
                    assert!((t[i] as f64 - want).abs() < 4.0, "adst{n0} k {k} i {i}: {} vs {want:.1}", t[i]);
                }
            }
        }
    }

    #[test]
    fn superframe_index_splits_frames() {
        // Two frames of 3 and 2 bytes, 1-byte sizes: marker 0b110_00_001.
        let m = 0xc1u8;
        let data = [1, 2, 3, 4, 5, m, 3, 2, m];
        let f = split_superframe(&data);
        assert_eq!(f, vec![&[1u8, 2, 3][..], &[4u8, 5][..]]);
        assert_eq!(split_superframe(&[9, 8, 7]), vec![&[9u8, 8, 7][..]]);
    }

    /// Decodes TIEPHOID_VP9_FILE and compares every shown frame with the raw
    /// planar output of ffmpeg's decoder in TIEPHOID_VP9_REF (8-bit: one byte
    /// per sample; more: two, little-endian).
    #[test]
    fn matches_the_reference_decoder() {
        let Some(path) = std::env::var_os("TIEPHOID_VP9_FILE") else { return };
        // Without a reference: decode only, for the speed.
        let Some(refp) = std::env::var_os("TIEPHOID_VP9_REF") else {
            let mut dmx = super::super::open(std::path::Path::new(&path)).unwrap();
            let stream = dmx.info().streams.iter().position(|s| s.codec == super::super::Codec::Vp9).expect("a VP9 stream");
            let mut dec = Vp9Decoder::new();
            let t0 = std::time::Instant::now();
            let mut n = 0;
            while let Some(p) = dmx.next_packet().unwrap() {
                if p.stream == stream {
                    n += dec.decode(&p.data).unwrap().len();
                }
            }
            eprintln!("{n} frames decoded ({:.1} ms/frame)", t0.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64);
            return;
        };
        let reference = std::fs::read(&refp).unwrap();
        let mut dmx = super::super::open(std::path::Path::new(&path)).unwrap();
        let stream = dmx.info().streams.iter().position(|s| s.codec == super::super::Codec::Vp9).expect("a VP9 stream");
        let mut dec = Vp9Decoder::new();
        let mut pos = 0;
        let mut n = 0;
        let t0 = std::time::Instant::now();
        // TIEPHOID_VP9_OUT: our own output, same layout as the reference.
        let mut dump = std::env::var_os("TIEPHOID_VP9_OUT").map(|o| std::fs::File::create(o).unwrap());
        while let Some(p) = dmx.next_packet().unwrap() {
            if p.stream != stream {
                continue;
            }
            for f in dec.decode(&p.data).unwrap() {
                if let Some(d) = dump.as_mut() {
                    use std::io::Write;
                    for pl in &f.planes {
                        let bytes: Vec<u8> = if f.bit_depth > 8 { pl.data.iter().flat_map(|v| v.to_le_bytes()).collect() } else { pl.data.iter().map(|&v| v as u8).collect() };
                        d.write_all(&bytes).unwrap();
                    }
                }
                // A map of the 8x8 blocks that differ, for the first bad plane.
                let mut o = pos;
                for (pi, pl) in f.planes.iter().enumerate() {
                    let bpp = if f.bit_depth > 8 { 2 } else { 1 };
                    let get = |x: usize, y: usize| {
                        let i = o + bpp * (y * pl.width + x);
                        if bpp == 2 {
                            reference[i] as u16 | (reference[i + 1] as u16) << 8
                        } else {
                            reference[i] as u16
                        }
                    };
                    let bad = (0..pl.height).any(|y| (0..pl.width).any(|x| pl.data[y * pl.stride + x] != get(x, y)));
                    if bad {
                        eprintln!("frame {n} plane {pi}: 8x8 blocks that differ");
                        for by in 0..pl.height.div_ceil(8) {
                            let row: String = (0..pl.width.div_ceil(8))
                                .map(|bx| {
                                    let d = (by * 8..(by * 8 + 8).min(pl.height)).any(|y| (bx * 8..(bx * 8 + 8).min(pl.width)).any(|x| pl.data[y * pl.stride + x] != get(x, y)));
                                    if d {
                                        'X'
                                    } else {
                                        '.'
                                    }
                                })
                                .collect();
                            eprintln!("{row}");
                        }
                        break;
                    }
                    o += pl.width * pl.height * bpp;
                }
                for (pi, pl) in f.planes.iter().enumerate() {
                    for y in 0..pl.height {
                        for x in 0..pl.width {
                            let v = pl.data[y * pl.stride + x];
                            let r = if f.bit_depth > 8 {
                                let o = pos + 2 * (y * pl.width + x);
                                reference[o] as u16 | (reference[o + 1] as u16) << 8
                            } else {
                                reference[pos + y * pl.width + x] as u16
                            };
                            assert_eq!(v, r, "frame {n} plane {pi} at {x},{y}");
                        }
                    }
                    pos += pl.width * pl.height * if f.bit_depth > 8 { 2 } else { 1 };
                }
                n += 1;
            }
        }
        assert_eq!(pos, reference.len(), "frame count ({n} decoded)");
        eprintln!("{n} frames match ({:.1} ms/frame)", t0.elapsed().as_secs_f64() * 1000.0 / n.max(1) as f64);
    }

    #[test]
    fn vp9_hfilter_row_matches_scalar() {
        let f = &crate::media::vp9_tables::SUBPEL_FILTERS[0][5];
        let mut src = [0u16; 32];
        for (i, v) in src.iter_mut().enumerate() {
            *v = ((i * 13 + 7) % 256) as u16;
        }
        let mut a = [0u16; 16];
        let mut b = [0u16; 16];
        for c in 0..16 {
            let mut sum = 0i32;
            for t in 0..8 {
                sum += f[t] * src[c + t] as i32;
            }
            a[c] = super::clip3(0, 255, (sum + 64) >> 7) as u16;
        }
        super::vp9_hfilter_row(&src, f, 255, &mut b);
        assert_eq!(a, b);
    }

    /// Scaled inter AVX2 (inside H MAC + V row) matches the scalar formula.
    #[test]
    fn vp9_scaled_inter_matches_scalar() {
        let filt = &crate::media::vp9_tables::SUBPEL_FILTERS[0];
        let mut pic = super::Pic::new(64, 64, 0, 0, 8);
        for y in 0..64 {
            for x in 0..64 {
                pic.planes[0][y * pic.stride[0] + x] = ((x * 17 + y * 29 + 11) % 256) as u16;
            }
        }
        let (w, h) = (16usize, 8usize);
        let (x, y, xs, ys) = (5i64 * 16 + 7, 4i64 * 16 + 3, 20i64, 18i64);
        let last_x = 63i64;
        let last_y = 63i64;
        let maxv = 255i32;
        let clip = |s: i32| super::clip3(0, maxv, (s + 64) >> 7) as u16;
        let ih = ((((h as i64 - 1) * ys + 15) >> 4) + 8) as usize;
        let mut inter = vec![0u16; ih * w];
        let src = &pic.planes[0];
        let stride = pic.stride[0];
        for r in 0..ih {
            let ry = ((y >> 4) + r as i64 - 3).clamp(0, last_y) as usize * stride;
            for c in 0..w {
                let p = x + xs * c as i64;
                let f = &filt[(p & 15) as usize];
                let mut sum = 0;
                for t in 0..8 {
                    sum += f[t] * src[ry + ((p >> 4) + t as i64 - 3).clamp(0, last_x) as usize] as i32;
                }
                inter[r * w + c] = clip(sum);
            }
        }
        let mut expect = vec![0u16; w * h];
        for r in 0..h {
            let p = (y & 15) + ys * r as i64;
            let f = &filt[(p & 15) as usize];
            let base = (p >> 4) as usize;
            for c in 0..w {
                let mut sum = 0;
                for t in 0..8 {
                    sum += f[t] * inter[(base + t) * w + c] as i32;
                }
                expect[r * w + c] = clip(sum);
            }
        }
        let mut got = vec![0u16; w * h];
        super::block_inter(&pic, 0, x, y, xs, ys, w, h, filt, 8, &mut got);
        assert_eq!(expect, got);

        // Edge clamps (near left) stay scalar for H; V still AVX2 when w≥8.
        let mut got_edge = vec![0u16; w * h];
        let (xe, ye) = (2i64, 3i64 * 16 + 5);
        super::block_inter(&pic, 0, xe, ye, xs, ys, w, h, filt, 8, &mut got_edge);
        let ih_e = ((((h as i64 - 1) * ys + 15) >> 4) + 8) as usize;
        let mut inter_e = vec![0u16; ih_e * w];
        for r in 0..ih_e {
            let ry = ((ye >> 4) + r as i64 - 3).clamp(0, last_y) as usize * stride;
            for c in 0..w {
                let p = xe + xs * c as i64;
                let f = &filt[(p & 15) as usize];
                let mut sum = 0;
                for t in 0..8 {
                    sum += f[t] * src[ry + ((p >> 4) + t as i64 - 3).clamp(0, last_x) as usize] as i32;
                }
                inter_e[r * w + c] = clip(sum);
            }
        }
        let mut expect_e = vec![0u16; w * h];
        for r in 0..h {
            let p = (ye & 15) + ys * r as i64;
            let f = &filt[(p & 15) as usize];
            let base = (p >> 4) as usize;
            for c in 0..w {
                let mut sum = 0;
                for t in 0..8 {
                    sum += f[t] * inter_e[(base + t) * w + c] as i32;
                }
                expect_e[r * w + c] = clip(sum);
            }
        }
        assert_eq!(expect_e, got_edge);
    }
}
