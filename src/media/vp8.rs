// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! VP8 video decoder (older WebM), written from RFC 6386. Numbers in comments
//! are its sections. A frame is decoded macroblock by macroblock (modes,
//! coefficients, prediction and residue together), then loop-filtered.

use super::av1_decode::{Frame, Plane};
use super::vp8_tables::*;
use std::sync::Arc;

// Macroblock modes; DC to TM also for colour.
const DC: u8 = 0;
const V: u8 = 1;
const H: u8 = 2;
const TM: u8 = 3;
const B: u8 = 4;
const NEAREST: u8 = 5;
const NEAR: u8 = 6;
const ZERO: u8 = 7;
const NEW: u8 = 8;
const SPLIT: u8 = 9;

// Subblock modes (11.2).
const B_DC: u8 = 0;
const B_TM: u8 = 1;
const B_VE: u8 = 2;
const B_HE: u8 = 3;
const B_LD: u8 = 4;
const B_RD: u8 = 5;
const B_VR: u8 = 6;
const B_VL: u8 = 7;
const B_HD: u8 = 8;
const B_HU: u8 = 9;

// Trees (8.1): positive: the next pair, else the value negated.
const KF_YMODE_TREE: [i8; 8] = [-(B as i8), 2, 4, 6, -(DC as i8), -(V as i8), -(H as i8), -(TM as i8)];
const YMODE_TREE: [i8; 8] = [-(DC as i8), 2, 4, 6, -(V as i8), -(H as i8), -(TM as i8), -(B as i8)];
const UV_TREE: [i8; 6] = [-(DC as i8), 2, -(V as i8), 4, -(H as i8), -(TM as i8)];
const BMODE_TREE: [i8; 18] =
    [-(B_DC as i8), 2, -(B_TM as i8), 4, -(B_VE as i8), 6, 8, 12, -(B_HE as i8), 10, -(B_RD as i8), -(B_VR as i8), -(B_LD as i8), 14, -(B_VL as i8), 16, -(B_HD as i8), -(B_HU as i8)];
const MV_REF_TREE: [i8; 8] = [-(ZERO as i8), 2, -(NEAREST as i8), 4, -(NEAR as i8), 6, -(NEW as i8), -(SPLIT as i8)];
const SMALL_MV_TREE: [i8; 14] = [2, 8, 4, 6, 0, -1, -2, -3, 10, 12, -4, -5, -6, -7];
/// 0 halves above each other, 1 beside, 2 quarters, 3 sixteenths.
const PART_TREE: [i8; 6] = [-3, 2, -2, 4, 0, -1];
/// 0 left, 1 above, 2 zero, 3 new.
const SUB_MV_TREE: [i8; 6] = [0, 2, -1, 4, -2, -3];

const KF_YMODE_PROB: [u8; 4] = [145, 156, 163, 128];
const KF_UV_PROB: [u8; 3] = [142, 114, 183];
const BMODE_PROB: [u8; 9] = [120, 90, 79, 133, 87, 85, 80, 111, 151];
const PART_PROB: [u8; 3] = [110, 111, 150];
const SUB_MV_PROB: [[u8; 3]; 5] = [[147, 136, 18], [106, 145, 1], [179, 121, 1], [223, 1, 34], [208, 1, 1]];
const MODE_CONTEXTS: [[u8; 4]; 6] = [[7, 1, 1, 143], [14, 18, 14, 107], [135, 64, 57, 68], [60, 56, 128, 65], [159, 134, 128, 34], [234, 188, 128, 28]];
const MV_UPDATE: [[u8; 19]; 2] = [
    [237, 246, 253, 253, 254, 254, 254, 254, 254, 254, 254, 254, 254, 254, 250, 250, 252, 254, 254],
    [231, 243, 245, 253, 254, 254, 254, 254, 254, 254, 254, 254, 254, 254, 251, 251, 254, 254, 254],
];
const MV_DEFAULT: [[u8; 19]; 2] = [
    [162, 128, 225, 146, 172, 147, 214, 39, 156, 128, 129, 132, 75, 145, 178, 206, 239, 254, 254],
    [164, 128, 204, 170, 119, 235, 140, 230, 228, 128, 130, 130, 74, 148, 180, 203, 236, 254, 254],
];
/// Which part of a split each subblock belongs to.
const PARTS: [[u8; 16]; 4] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1],
    [0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1, 0, 0, 1, 1],
    [0, 0, 1, 1, 0, 0, 1, 1, 2, 2, 3, 3, 2, 2, 3, 3],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
];

const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
const BANDS: [usize; 16] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7];
const CATS: [&[u8]; 4] = [&[173, 148, 140], &[176, 155, 140, 135], &[180, 157, 141, 134, 130], &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129]];

/// Interpolation taps by eighths of a pixel (18.3).
const SIX_TAP: [[i32; 6]; 8] =
    [[0, 0, 128, 0, 0, 0], [0, -6, 123, 12, -1, 0], [2, -11, 108, 36, -8, 1], [0, -9, 93, 50, -6, 0], [3, -16, 77, 77, -16, 3], [0, -6, 50, 93, -9, 0], [1, -8, 36, 108, -11, 2], [0, -1, 12, 123, -6, 0]];

/// More than this many pixels isn't a video but a damaged header.
const MAX_PIXELS: usize = 1 << 26;

/// The boolean decoder (7). Past the end it reads zeros.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    value: u64,
    range: u32,
    /// Bits in `value` beyond the eight a decision needs.
    count: i32,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8]) -> Self {
        Bits { d, pos: 0, value: 0, range: 255, count: -8 }
    }

    #[inline(always)]
    fn read(&mut self, p: u8) -> bool {
        if self.count < 0 {
            while self.count <= 40 {
                let b = self.d.get(self.pos).copied().unwrap_or(0);
                self.pos += 1;
                self.value |= (b as u64) << (48 - self.count);
                self.count += 8;
            }
        }
        let split = 1 + (((self.range - 1) * p as u32) >> 8);
        let big = (split as u64) << 56;
        let bit = self.value >= big;
        if bit {
            self.range -= split;
            self.value -= big;
        } else {
            self.range = split;
        }
        let shift = self.range.leading_zeros() - 24;
        self.range <<= shift;
        self.value <<= shift;
        self.count -= shift as i32;
        bit
    }

    fn flag(&mut self) -> bool {
        self.read(128)
    }

    fn lit(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, _| v << 1 | self.flag() as u32)
    }

    /// A magnitude of `n` bits, then its sign.
    fn signed(&mut self, n: u32) -> i32 {
        let v = self.lit(n) as i32;
        if self.flag() { -v } else { v }
    }

    #[inline]
    fn tree(&mut self, t: &[i8], p: &[u8]) -> u8 {
        let mut i = 0;
        loop {
            let v = t[i + self.read(p[i >> 1]) as usize];
            if v <= 0 {
                return -v as u8;
            }
            i = v as usize;
        }
    }
}

/// A motion vector in eighths of a pixel (luma's are even).
#[derive(Clone, Copy, Default, PartialEq)]
struct Mv {
    y: i16,
    x: i16,
}

impl Mv {
    fn plus(self, o: Mv) -> Mv {
        Mv { y: self.y.wrapping_add(o.y), x: self.x.wrapping_add(o.x) }
    }
}

/// What a macroblock leaves for its neighbours and the loop filter.
#[derive(Clone, Copy, Default)]
struct Mb {
    mode: u8,
    uv: u8,
    /// 0 intra, 1 last, 2 golden, 3 alternate.
    refs: u8,
    seg: u8,
    /// No coefficients in it (whole-block modes only): its inner edges aren't filtered.
    plain: bool,
    bmodes: [u8; 16],
    mvs: [Mv; 16],
}

/// A decoded picture, whole macroblocks.
struct Pic {
    planes: [Vec<u8>; 3],
    mbw: usize,
    mbh: usize,
}

impl Pic {
    fn new(mbw: usize, mbh: usize) -> Pic {
        let n = mbw * mbh;
        Pic { planes: [vec![0; n * 256], vec![0; n * 64], vec![0; n * 64]], mbw, mbh }
    }
    fn stride(&self, k: usize) -> usize {
        self.mbw * if k == 0 { 16 } else { 8 }
    }
}

/// Probabilities that last from frame to frame, and that a frame may use for itself only.
#[derive(Clone)]
struct Probs {
    coef: CoefProbs,
    mv: [[u8; 19]; 2],
    ymode: [u8; 4],
    uv: [u8; 3],
}

impl Default for Probs {
    fn default() -> Self {
        Probs { coef: COEF_DEFAULT, mv: MV_DEFAULT, ymode: [112, 86, 140, 37], uv: [162, 101, 204] }
    }
}

/// Segment settings (9.3).
#[derive(Clone, Default)]
struct Segments {
    on: bool,
    absolute: bool,
    quant: [i32; 4],
    level: [i32; 4],
}

/// Steps for [luma, luma's DCs, colour], each [first, others].
type Quant = [[i32; 2]; 3];

#[derive(Default)]
pub struct Vp8Decoder {
    width: usize,
    height: usize,
    probs: Probs,
    seg: Segments,
    /// Loop filter changes by reference and by mode (9.4).
    ref_delta: [i32; 4],
    mode_delta: [i32; 4],
    sign_bias: [bool; 4],
    /// Last, golden and alternate pictures (by reference number; 0 unused).
    refs: [Option<Arc<Pic>>; 4],
    /// A row above and a column to the left are outside the picture.
    mbs: Vec<Mb>,
}

/// A frame's header, as far as its macroblocks need it.
struct Head {
    key: bool,
    version: u8,
    simple: bool,
    level: i32,
    sharp: i32,
    deltas: bool,
    seg_map: Option<[u8; 3]>,
    quant: [Quant; 4],
    skip: Option<u8>,
    inter: u8,
    last: u8,
    golden: u8,
}

impl Vp8Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_key_frame(d: &[u8]) -> bool {
        d.len() >= 10 && d[0] & 1 == 0 && d[3..6] == [0x9D, 0x01, 0x2A]
    }

    /// Decodes one frame; its picture if it is to be shown.
    pub fn decode(&mut self, d: &[u8]) -> Result<Option<Frame>, String> {
        if d.is_empty() {
            return Ok(None); // (dropped by the encoder: the one before stays)
        }
        if d.len() < 3 {
            return Err("VP8: frame cut short".into());
        }
        let tag = d[0] as u32 | (d[1] as u32) << 8 | (d[2] as u32) << 16;
        let (key, version, show, first) = (tag & 1 == 0, (tag >> 1 & 7) as u8, tag >> 4 & 1 == 1, (tag >> 5) as usize);
        let mut d = &d[3..];
        if key {
            if d.len() < 7 || d[..3] != [0x9D, 0x01, 0x2A] {
                return Err("VP8: not a key frame".into());
            }
            let size = |i: usize| (d[i] as usize | (d[i + 1] as usize) << 8) & 0x3FFF;
            let (w, h) = (size(3), size(5));
            if w == 0 || h == 0 || w * h > MAX_PIXELS {
                return Err(format!("VP8: picture size {w} x {h}"));
            }
            d = &d[7..];
            let n = (w.div_ceil(16) + 1) * (h.div_ceil(16) + 1);
            if self.mbs.len() != n || (self.width, self.height) != (w, h) {
                self.mbs = vec![Mb::default(); n];
                self.refs = Default::default();
            }
            (self.width, self.height) = (w, h);
            self.probs = Probs::default();
            self.seg = Segments::default();
            (self.ref_delta, self.mode_delta, self.sign_bias) = Default::default();
        } else if self.refs[1..].iter().any(|r| r.is_none()) {
            return Err("VP8: no key frame before this one".into());
        }
        let (head, rest) = d.split_at(first.min(d.len()));
        let mut b = Bits::new(head);

        // The header (9.2 to 9.11, 19.2).
        if key {
            b.lit(2); // colour space, and whether clamping is needed (doing it always is the same)
        }
        self.seg.on = b.flag();
        let mut seg_map = None;
        if self.seg.on {
            let (map, data) = (b.flag(), b.flag());
            if data {
                self.seg.absolute = b.flag();
                self.seg.quant = [0; 4].map(|_| if b.flag() { b.signed(7) } else { 0 });
                self.seg.level = [0; 4].map(|_| if b.flag() { b.signed(6) } else { 0 });
            }
            if map {
                seg_map = Some([0; 3].map(|_| if b.flag() { b.lit(8) as u8 } else { 255 }));
            }
        }
        let (simple, level, sharp) = (b.flag(), b.lit(6) as i32, b.lit(3) as i32);
        let deltas = b.flag();
        if deltas && b.flag() {
            for v in self.ref_delta.iter_mut().chain(&mut self.mode_delta) {
                if b.flag() {
                    *v = b.signed(6);
                }
            }
        }
        let parts = 1usize << b.lit(2);
        let q = b.lit(7) as i32;
        let [ydc, y2dc, y2ac, uvdc, uvac] = [0; 5].map(|_| if b.flag() { b.signed(4) } else { 0 });
        let quant = std::array::from_fn(|i| {
            let q = match (self.seg.on, self.seg.absolute) {
                (false, _) => q,
                (_, true) => self.seg.quant[i],
                _ => q + self.seg.quant[i],
            }
            .clamp(0, 127);
            let at = |t: &[i32; 128], d: i32| t[(q + d).clamp(0, 127) as usize];
            [[at(&DC_Q, ydc), at(&AC_Q, 0)], [at(&DC_Q, y2dc) * 2, (at(&AC_Q, y2ac) * 155 / 100).max(8)], [at(&DC_Q, uvdc).min(132), at(&AC_Q, uvac)]]
        });
        let (mut new_golden, mut new_alt, mut to_golden, mut to_alt) = (true, true, 0, 0);
        if !key {
            (new_golden, new_alt) = (b.flag(), b.flag());
            if !new_golden {
                to_golden = b.lit(2);
            }
            if !new_alt {
                to_alt = b.lit(2);
            }
            self.sign_bias = [false, false, b.flag(), b.flag()];
        }
        let saved = (!b.flag()).then(|| self.probs.clone());
        let new_last = key || b.flag();
        for (p, u) in self.probs.coef.as_flattened_mut().as_flattened_mut().as_flattened_mut().iter_mut().zip(COEF_UPDATE.as_flattened().as_flattened().as_flattened()) {
            if b.read(*u) {
                *p = b.lit(8) as u8;
            }
        }
        let skip = b.flag().then(|| b.lit(8) as u8);
        let (mut inter, mut last, mut golden) = (0, 0, 0);
        if !key {
            [inter, last, golden] = [0; 3].map(|_| b.lit(8) as u8);
            if b.flag() {
                self.probs.ymode = [0; 4].map(|_| b.lit(8) as u8);
            }
            if b.flag() {
                self.probs.uv = [0; 3].map(|_| b.lit(8) as u8);
            }
            for (p, u) in self.probs.mv.as_flattened_mut().iter_mut().zip(MV_UPDATE.as_flattened()) {
                if b.read(*u) {
                    *p = (b.lit(7) as u8 * 2).max(1);
                }
            }
        }
        let h = Head { key, version, simple, level, sharp, deltas, seg_map, quant, skip, inter, last, golden };

        // The coefficients' partitions (9.5): the sizes of all but the last come first.
        let sizes = 3 * (parts - 1);
        let mut data = rest.get(sizes..).unwrap_or(&[]);
        let mut tokens: Vec<Bits> = (0..parts)
            .map(|i| {
                let n = match rest.get(3 * i..3 * i + 3) {
                    Some(s) if i + 1 < parts => s[0] as usize | (s[1] as usize) << 8 | (s[2] as usize) << 16,
                    _ => data.len(),
                };
                let (a, r) = data.split_at(n.min(data.len()));
                data = r;
                Bits::new(a)
            })
            .collect();

        let mut pic = Pic::new(self.width.div_ceil(16), self.height.div_ceil(16));
        self.macroblocks(&h, &mut b, &mut tokens, &mut pic);
        if h.level > 0 {
            self.loop_filter(&h, &mut pic);
        }
        if let Some(p) = saved {
            self.probs = p;
        }

        // The references (9.7), the copies before the new picture goes in.
        let pic = Arc::new(pic);
        match to_alt {
            1 => self.refs[3] = self.refs[1].clone(),
            2 => self.refs[3] = self.refs[2].clone(),
            _ => {}
        }
        match to_golden {
            1 => self.refs[2] = self.refs[1].clone(),
            2 => self.refs[2] = self.refs[3].clone(),
            _ => {}
        }
        for (i, new) in [(1, new_last), (2, new_golden), (3, new_alt)] {
            if new {
                self.refs[i] = Some(pic.clone());
            }
        }
        Ok(show.then(|| self.frame(&pic)))
    }

    /// The visible part of a picture.
    fn frame(&self, p: &Pic) -> Frame {
        let planes = (0..3)
            .map(|k| {
                let (w, h) = if k == 0 { (self.width, self.height) } else { (self.width.div_ceil(2), self.height.div_ceil(2)) };
                let mut data = Vec::with_capacity(w * h);
                for r in p.planes[k].chunks_exact(p.stride(k)).take(h) {
                    data.extend(r[..w].iter().map(|v| *v as u16));
                }
                Plane { data, stride: w, width: w, height: h }
            })
            .collect();
        Frame { planes, width: self.width, height: self.height, bit_depth: 8, sub_x: true, sub_y: true }
    }

    fn macroblocks(&mut self, h: &Head, b: &mut Bits, tokens: &mut [Bits], pic: &mut Pic) {
        let (mbw, mbh) = (pic.mbw, pic.mbh);
        let row = mbw + 1;
        // Which neighbouring blocks have coefficients: 4 luma, 2 + 2 colour, luma's DCs.
        let mut above = vec![[0u8; 9]; mbw];
        let mut coef = [[0i16; 16]; 25];
        let n = tokens.len();
        for my in 0..mbh {
            let mut left = [0u8; 9];
            let t = &mut tokens[my % n];
            for mx in 0..mbw {
                let at = (my + 1) * row + mx + 1;
                let mut mb = Mb { seg: self.mbs[at].seg, ..Mb::default() };
                match &h.seg_map {
                    Some(p) => mb.seg = if b.read(p[0]) { 2 + b.read(p[2]) as u8 } else { b.read(p[1]) as u8 },
                    None if h.key => mb.seg = 0,
                    None => {}
                }
                let skip = h.skip.is_some_and(|p| b.read(p));
                if h.key {
                    self.key_modes(b, &mut mb, at, row);
                } else if b.read(h.inter) {
                    mb.refs = if b.read(h.last) { 2 + b.read(h.golden) as u8 } else { 1 };
                    self.motion(b, &mut mb, at, row, (mx as i32, my as i32, mbw as i32, mbh as i32));
                } else {
                    mb.mode = b.tree(&YMODE_TREE, &self.probs.ymode);
                    if mb.mode == B {
                        mb.bmodes = [0; 16].map(|_| b.tree(&BMODE_TREE, &BMODE_PROB));
                    }
                    mb.uv = b.tree(&UV_TREE, &self.probs.uv);
                }
                let whole = mb.mode != B && mb.mode != SPLIT;
                let mut ends = [0u8; 25];
                if skip {
                    // (Without DCs of its own, the block before's still count.)
                    let n = if whole { 9 } else { 8 };
                    above[mx][..n].fill(0);
                    left[..n].fill(0);
                } else {
                    let q = &h.quant[if self.seg.on { mb.seg as usize } else { 0 }];
                    coefficients(t, &self.probs.coef, whole, q, &mut above[mx], &mut left, &mut coef, &mut ends);
                }
                mb.plain = whole && ends.iter().all(|e| *e == 0);
                let refs = if mb.refs > 0 { self.refs[mb.refs as usize].as_deref() } else { None };
                rebuild(pic, &mb, mx, my, h.version, refs, &mut coef, &ends);
                for (c, e) in coef.iter_mut().zip(ends) {
                    if e > 0 {
                        *c = [0; 16];
                    }
                }
                self.mbs[at] = mb;
            }
        }
    }

    /// Key frames: subblock modes by those above and to the left (11.3).
    fn key_modes(&self, b: &mut Bits, mb: &mut Mb, at: usize, row: usize) {
        mb.mode = b.tree(&KF_YMODE_TREE, &KF_YMODE_PROB);
        if mb.mode == B {
            let (up, left) = (&self.mbs[at - row].bmodes, &self.mbs[at - 1].bmodes);
            for i in 0..16 {
                let a = if i < 4 { up[i + 12] } else { mb.bmodes[i - 4] };
                let l = if i & 3 == 0 { left[i + 3] } else { mb.bmodes[i - 1] };
                mb.bmodes[i] = b.tree(&BMODE_TREE, &KF_BMODE[a as usize][l as usize]);
            }
        } else {
            mb.bmodes = [[B_DC, B_VE, B_HE, B_TM][mb.mode as usize]; 16];
        }
        mb.uv = b.tree(&UV_TREE, &KF_UV_PROB);
    }

    /// The mode and vectors of a macroblock taken from another picture (16.2 to 17).
    fn motion(&self, b: &mut Bits, mb: &mut Mb, at: usize, row: usize, (mx, my, mbw, mbh): (i32, i32, i32, i32)) {
        let near = [&self.mbs[at - row], &self.mbs[at - 1], &self.mbs[at - row - 1]];
        // The neighbours' vectors by how often they come up: none, nearest, near.
        let (mut mvs, mut cnt, mut k) = ([Mv::default(); 4], [0usize; 4], 0);
        for (o, weight) in near.iter().zip([2, 2, 1]) {
            if o.refs == 0 {
                continue;
            }
            let mut v = o.mvs[15];
            if v == Mv::default() {
                cnt[0] += weight;
                continue;
            }
            if self.sign_bias[o.refs as usize] != self.sign_bias[mb.refs as usize] {
                v = Mv { y: v.y.wrapping_neg(), x: v.x.wrapping_neg() };
            }
            if k == 0 || v != mvs[k] {
                k += 1;
                mvs[k] = v;
            }
            cnt[k] += weight;
        }
        if cnt[3] > 0 && mvs[3] == mvs[1] {
            cnt[1] += 1;
        }
        cnt[3] = near.iter().zip([2, 2, 1]).map(|(o, w)| if o.mode == SPLIT { w } else { 0 }).sum();
        if cnt[2] > cnt[1] {
            cnt.swap(1, 2);
            mvs.swap(1, 2);
        }
        if cnt[1] >= cnt[0] {
            mvs[0] = mvs[1];
        }
        let clamp = |v: Mv| Mv {
            y: (v.y as i32).clamp(-(my + 1) * 128, (mbh - my) * 128) as i16,
            x: (v.x as i32).clamp(-(mx + 1) * 128, (mbw - mx) * 128) as i16,
        };
        let best = clamp(mvs[0]);
        let p: [u8; 4] = std::array::from_fn(|i| MODE_CONTEXTS[cnt[i]][i]);
        mb.mode = b.tree(&MV_REF_TREE, &p);
        match mb.mode {
            NEAREST => mb.mvs = [clamp(mvs[1]); 16],
            NEAR => mb.mvs = [clamp(mvs[2]); 16],
            NEW => mb.mvs = [best.plus(self.vector(b)); 16],
            SPLIT => {
                let parts = &PARTS[b.tree(&PART_TREE, &PART_PROB) as usize];
                for part in 0..=parts[15] {
                    let i = parts.iter().position(|p| *p == part).unwrap_or(0);
                    let l = if i & 3 == 0 { near[1].mvs[i + 3] } else { mb.mvs[i - 1] };
                    let a = if i < 4 { near[0].mvs[i + 12] } else { mb.mvs[i - 4] };
                    let none = Mv::default();
                    let c = match () {
                        _ if l == a => 3 + (l == none) as usize,
                        _ if a == none => 2,
                        _ => (l == none) as usize,
                    };
                    let v = match b.tree(&SUB_MV_TREE, &SUB_MV_PROB[c]) {
                        0 => l,
                        1 => a,
                        2 => none,
                        _ => best.plus(self.vector(b)),
                    };
                    for (m, p) in mb.mvs.iter_mut().zip(parts) {
                        if *p == part {
                            *m = v;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// A coded vector (17.1).
    fn vector(&self, b: &mut Bits) -> Mv {
        let mut part = |p: &[u8; 19]| {
            let mut a = 0i16;
            if b.read(p[0]) {
                for i in [0, 1, 2, 9, 8, 7, 6, 5, 4] {
                    a += (b.read(p[9 + i]) as i16) << i;
                }
                // (Bit 3 is known to be set when nothing above it is.)
                if a & !15 == 0 || b.read(p[12]) {
                    a += 8;
                }
            } else {
                a = b.tree(&SMALL_MV_TREE, &p[2..9]) as i16;
            }
            if a != 0 && b.read(p[1]) { -a * 2 } else { a * 2 }
        };
        let y = part(&self.probs.mv[0]);
        Mv { y, x: part(&self.probs.mv[1]) }
    }

    /// The loop filter over the whole picture (15).
    fn loop_filter(&self, h: &Head, pic: &mut Pic) {
        let (ys, cs) = (pic.stride(0), pic.stride(1));
        for my in 0..pic.mbh {
            for mx in 0..pic.mbw {
                let mb = &self.mbs[(my + 1) * (pic.mbw + 1) + mx + 1];
                let mut l = h.level;
                if self.seg.on {
                    let s = self.seg.level[mb.seg as usize];
                    l = if self.seg.absolute { s } else { l + s }.clamp(0, 63);
                }
                if h.deltas {
                    l += self.ref_delta[mb.refs as usize];
                    l += match mb.mode {
                        B => self.mode_delta[0],
                        ZERO => self.mode_delta[1],
                        NEAREST | NEAR | NEW => self.mode_delta[2],
                        SPLIT => self.mode_delta[3],
                        _ => 0,
                    };
                    l = l.clamp(0, 63);
                }
                if l == 0 {
                    continue;
                }
                // The limits (15.4).
                let mut inside = l;
                if h.sharp > 0 {
                    inside = (inside >> if h.sharp > 4 { 2 } else { 1 }).min(9 - h.sharp);
                }
                let inside = inside.max(1);
                let hev = match l {
                    40.. => 2 + !h.key as i32,
                    20..=39 => 1 + !h.key as i32,
                    15..=19 => 1,
                    _ => 0,
                };
                let (outer, inner) = ((l + 2) * 2 + inside, l * 2 + inside);
                let [y, u, v] = &mut pic.planes;
                let (yo, co) = (my * 16 * ys + mx * 16, my * 8 * cs + mx * 8);
                let inner_too = !mb.plain;
                if h.simple {
                    if mx > 0 {
                        simple_edge(y, yo, 1, ys, outer);
                    }
                    if inner_too {
                        (1..4).for_each(|i| simple_edge(y, yo + i * 4, 1, ys, inner));
                    }
                    if my > 0 {
                        simple_edge(y, yo, ys, 1, outer);
                    }
                    if inner_too {
                        (1..4).for_each(|i| simple_edge(y, yo + i * 4 * ys, ys, 1, inner));
                    }
                    continue;
                }
                // (`across` steps over the edge, `along` follows it.)
                for (dir, there) in [(0, mx > 0), (1, my > 0)] {
                    let step = |s: usize| if dir == 0 { (1, s) } else { (s, 1) };
                    if there {
                        edge::<true>(y, yo, step(ys), 16, outer, inside, hev);
                        edge::<true>(u, co, step(cs), 8, outer, inside, hev);
                        edge::<true>(v, co, step(cs), 8, outer, inside, hev);
                    }
                    if inner_too {
                        for i in 1..4 {
                            edge::<false>(y, yo + i * 4 * step(ys).0, step(ys), 16, inner, inside, hev);
                        }
                        edge::<false>(u, co + 4 * step(cs).0, step(cs), 8, inner, inside, hev);
                        edge::<false>(v, co + 4 * step(cs).0, step(cs), 8, inner, inside, hev);
                    }
                }
            }
        }
    }
}

/// A macroblock's coefficients, already multiplied by their steps (13, 14.1).
/// `ends`: how far each block's go (0: none).
#[allow(clippy::too_many_arguments)]
fn coefficients(t: &mut Bits, probs: &CoefProbs, whole: bool, q: &Quant, above: &mut [u8; 9], left: &mut [u8; 9], coef: &mut [[i16; 16]; 25], ends: &mut [u8; 25]) {
    let mut block = |i: usize, plane: usize, a: usize, l: usize, first: usize, q: &[i32; 2]| {
        let end = tokens(t, &probs[plane], (above[a] + left[l]) as usize, first, q, &mut coef[i]);
        let any = (end > first) as u8;
        (above[a], left[l]) = (any, any);
        ends[i] = if any > 0 { end as u8 } else { 0 };
    };
    if whole {
        block(24, 1, 8, 8, 0, &q[1]);
    }
    let (plane, first) = if whole { (0, 1) } else { (3, 0) };
    for i in 0..16 {
        block(i, plane, i & 3, i >> 2, first, &q[0]);
    }
    for i in 0..8 {
        let c = 4 + (i >> 2) * 2;
        block(16 + i, 2, c + (i & 1), c + (i >> 1 & 1), 0, &q[2]);
    }
}

/// One block's coefficients; where they end.
fn tokens(b: &mut Bits, probs: &[[[u8; 11]; 3]; 8], ctx: usize, first: usize, q: &[i32; 2], out: &mut [i16; 16]) -> usize {
    let mut i = first;
    let mut p = &probs[BANDS[i]][ctx];
    if !b.read(p[0]) {
        return i;
    }
    loop {
        if !b.read(p[1]) {
            // A zero: no end can follow it.
            i += 1;
            if i == 16 {
                return 16;
            }
            p = &probs[BANDS[i]][0];
            continue;
        }
        let (v, next) = if !b.read(p[2]) {
            (1, 1)
        } else if !b.read(p[3]) {
            (if !b.read(p[4]) { 2 } else { 3 + b.read(p[5]) as i32 }, 2)
        } else if !b.read(p[6]) {
            (if !b.read(p[7]) { 5 + b.read(159) as i32 } else { 7 + 2 * b.read(165) as i32 + b.read(145) as i32 }, 2)
        } else {
            let hi = b.read(p[8]) as usize;
            let cat = 2 * hi + b.read(p[9 + hi]) as usize;
            (3 + (8 << cat) + CATS[cat].iter().fold(0, |v, p| v << 1 | b.read(*p) as i32), 2)
        };
        let v = if b.flag() { -v } else { v };
        out[ZIGZAG[i]] = (v * q[(i > 0) as usize]) as i16;
        i += 1;
        if i == 16 {
            return 16;
        }
        p = &probs[BANDS[i]][next];
        if !b.read(p[0]) {
            return i;
        }
    }
}

/// Prediction and residue of one macroblock into the picture.
#[allow(clippy::too_many_arguments)]
fn rebuild(pic: &mut Pic, mb: &Mb, mx: usize, my: usize, version: u8, refs: Option<&Pic>, coef: &mut [[i16; 16]; 25], ends: &[u8; 25]) {
    let (ys, cs, mbw) = (pic.stride(0), pic.stride(1), pic.mbw);
    let (yo, co) = (my * 16 * ys + mx * 16, my * 8 * cs + mx * 8);
    let mut dcs = false;
    if ends[24] > 0 {
        let dc = walsh(&coef[24]);
        for (c, v) in coef.iter_mut().zip(dc) {
            c[0] = v;
        }
        dcs = true;
    }
    match refs {
        Some(r) => inter(pic, r, mb, mx, my, version),
        None => {
            for (k, n, o) in [(1, 8, co), (2, 8, co), (0, 16, yo)] {
                if k > 0 || mb.mode != B {
                    let s = if k == 0 { ys } else { cs };
                    intra(&mut pic.planes[k], s, o, n, if k == 0 { mb.mode } else { mb.uv }, mx > 0, my > 0);
                }
            }
        }
    }
    if refs.is_none() && mb.mode == B {
        let y = &mut pic.planes[0];
        // The four pixels past the top right corner serve the whole right column (12.3).
        let mut right = [127u8; 4];
        if my > 0 {
            right = if mx + 1 < mbw { std::array::from_fn(|i| y[yo - ys + 16 + i]) } else { [y[yo - ys + 15]; 4] };
        }
        for i in 0..16 {
            let (bx, by) = (i & 3, i >> 2);
            let o = yo + by * 4 * ys + bx * 4;
            let (up, side) = (my > 0 || by > 0, mx > 0 || bx > 0);
            // E: from the bottom of the left column over the corner to the right of the row above.
            let mut e = [0u8; 13];
            for r in 0..4 {
                e[3 - r] = if side { y[o + r * ys - 1] } else { 129 };
            }
            e[4] = if !up { 127 } else if side { y[o - ys - 1] } else { 129 };
            if up {
                e[5..9].copy_from_slice(&y[o - ys..o - ys + 4]);
            } else {
                e[5..9].fill(127);
            }
            if bx == 3 {
                e[9..].copy_from_slice(&right);
            } else if up {
                e[9..].copy_from_slice(&y[o - ys + 4..o - ys + 8]);
            } else {
                e[9..].fill(127);
            }
            sub_intra(y, ys, o, mb.bmodes[i], &e);
            if ends[i] > 0 {
                add_residue(&coef[i], ends[i] == 1, y, ys, o);
            }
        }
    } else {
        for i in 0..16 {
            if ends[i] > 0 || dcs {
                add_residue(&coef[i], ends[i] <= 1, &mut pic.planes[0], ys, yo + (i >> 2) * 4 * ys + (i & 3) * 4);
                if dcs {
                    coef[i][0] = 0;
                }
            }
        }
    }
    for i in 0..8 {
        if ends[16 + i] > 0 {
            add_residue(&coef[16 + i], ends[16 + i] == 1, &mut pic.planes[1 + (i >> 2)], cs, co + (i >> 1 & 1) * 4 * cs + (i & 1) * 4);
        }
    }
}

/// The luma DCs' transform (14.3).
fn walsh(c: &[i16; 16]) -> [i16; 16] {
    let mut t = [0i32; 16];
    for i in 0..4 {
        let [a, b, d, e] = [0, 4, 8, 12].map(|k| c[i + k] as i32);
        let (a1, b1, c1, d1) = (a + e, b + d, b - d, a - e);
        (t[i], t[4 + i], t[8 + i], t[12 + i]) = (a1 + b1, c1 + d1, a1 - b1, d1 - c1);
    }
    let mut o = [0i16; 16];
    for i in 0..4 {
        let [a, b, d, e] = [0, 1, 2, 3].map(|k| t[4 * i + k]);
        let (a1, b1, c1, d1) = (a + e, b + d, b - d, a - e);
        for (k, v) in [a1 + b1, c1 + d1, a1 - b1, d1 - c1].into_iter().enumerate() {
            o[4 * i + k] = ((v + 3) >> 3) as i16;
        }
    }
    o
}

#[inline]
fn byte(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// The inverse transform (14.4), added to the prediction at `o`.
fn add_residue(c: &[i16; 16], dc_only: bool, d: &mut [u8], s: usize, o: usize) {
    if dc_only {
        let v = (c[0] as i32 + 4) >> 3;
        for r in 0..4 {
            for p in &mut d[o + r * s..o + r * s + 4] {
                *p = byte(*p as i32 + v);
            }
        }
        return;
    }
    let pass = |a: i32, b: i32, c: i32, d: i32| {
        let (a1, b1) = (a + c, a - c);
        let c1 = ((b * 35468) >> 16) - (d + ((d * 20091) >> 16));
        let d1 = (b + ((b * 20091) >> 16)) + ((d * 35468) >> 16);
        [a1 + d1, b1 + c1, b1 - c1, a1 - d1]
    };
    let mut t = [[0i32; 4]; 4];
    for i in 0..4 {
        let v = pass(c[i] as i32, c[4 + i] as i32, c[8 + i] as i32, c[12 + i] as i32);
        for (r, v) in t.iter_mut().zip(v) {
            r[i] = v;
        }
    }
    for (r, t) in t.iter().enumerate() {
        let v = pass(t[0], t[1], t[2], t[3]);
        for (p, v) in d[o + r * s..o + r * s + 4].iter_mut().zip(v) {
            *p = byte(*p as i32 + ((v + 4) >> 3));
        }
    }
}

/// A whole block from the row above and the column to its left (12.2).
fn intra(d: &mut [u8], s: usize, o: usize, n: usize, mode: u8, left: bool, up: bool) {
    let (mut a, mut l) = ([127u8; 16], [129u8; 16]);
    if up {
        a[..n].copy_from_slice(&d[o - s..o - s + n]);
    }
    if left {
        for r in 0..n {
            l[r] = d[o + r * s - 1];
        }
    }
    let corner = if !up { 127 } else if left { d[o - s - 1] } else { 129 } as i32;
    let dc = {
        let sum = |e: &[u8; 16], on: bool| if on { e[..n].iter().map(|v| *v as usize).sum() } else { 0 };
        match n * (up as usize + left as usize) {
            0 => 128,
            c => ((sum(&a, up) + sum(&l, left) + c / 2) / c) as u8,
        }
    };
    for r in 0..n {
        let row = &mut d[o + r * s..o + r * s + n];
        match mode {
            DC => row.fill(dc),
            V => row.copy_from_slice(&a[..n]),
            H => row.fill(l[r]),
            _ => {
                let k = l[r] as i32 - corner;
                for (p, a) in row.iter_mut().zip(&a) {
                    *p = byte(*a as i32 + k);
                }
            }
        }
    }
}

/// A 4 x 4 block from its edge `e` (12.3): left column from the bottom up,
/// corner (4), the eight above.
fn sub_intra(d: &mut [u8], s: usize, o: usize, mode: u8, e: &[u8; 13]) {
    let two = |i: usize| ((e[i] as u32 + e[i + 1] as u32 + 1) >> 1) as u8;
    // (Around `i`; past either end the last pixel again.)
    let three = |i: usize| ((e[i.max(1) - 1] as u32 + 2 * e[i] as u32 + e[(i + 1).min(12)] as u32 + 2) >> 2) as u8;
    let mut put = |f: &dyn Fn(usize, usize) -> u8| {
        for r in 0..4 {
            for c in 0..4 {
                d[o + r * s + c] = f(r, c);
            }
        }
    };
    match mode {
        B_DC => {
            let v = (e[..4].iter().chain(&e[5..9]).map(|v| *v as u32).sum::<u32>() + 4) >> 3;
            put(&|_, _| v as u8)
        }
        B_TM => put(&|r, c| byte(e[3 - r] as i32 + e[5 + c] as i32 - e[4] as i32)),
        B_VE => put(&|_, c| three(5 + c)),
        B_HE => put(&|r, _| three(3 - r)),
        B_LD => put(&|r, c| three(6 + r + c)),
        B_RD => put(&|r, c| three(4 + c - r)),
        B_VR => put(&|r, c| match (2 * c + 1).wrapping_sub(r) as isize {
            // Rows 2 and 3 begin with pixels from the left column.
            -2 => three(2),
            -1 => three(3),
            0 => three(4),
            k if k & 1 == 1 => two(4 + k as usize / 2),
            k => three(4 + k as usize / 2),
        }),
        B_VL => put(&|r, c| match (r, c) {
            (2, 3) => three(10),
            (3, 3) => three(11),
            (r, c) if r & 1 == 0 => two(5 + r / 2 + c),
            (r, c) => three(6 + r / 2 + c),
        }),
        B_HD => put(&|r, c| match 2 * (3 - r) + c {
            7.. => three(2 * (3 - r) + c - 3),
            k if k & 1 == 0 => two(k / 2),
            k => three(k / 2 + 1),
        }),
        _ => put(&|r, c| match 2 * r + c {
            k @ 0..=4 if k & 1 == 0 => two(2 - k / 2),
            k @ (1 | 3) => three(2 - k / 2),
            5 => three(0),
            _ => e[0],
        }),
    }
}

/// A macroblock from another picture (18).
fn inter(pic: &mut Pic, r: &Pic, mb: &Mb, mx: usize, my: usize, version: u8) {
    let (x, y) = (mx as i32 * 16, my as i32 * 16);
    let linear = version != 0;
    let fine = if version == 3 { !7 } else { !0 };
    let mut take = |k: usize, x: i32, y: i32, v: (i32, i32), n: usize| {
        let s = r.stride(k);
        let h = r.planes[k].len() / s;
        let o = y as usize * s + x as usize;
        let from = Source { d: &r.planes[k], s, h, x: x + (v.0 >> 3), y: y + (v.1 >> 3), fx: (v.0 & 7) as usize, fy: (v.1 & 7) as usize, linear };
        let d = &mut pic.planes[k][o..];
        match n {
            16 => predict::<16>(&from, d, s),
            8 => predict::<8>(&from, d, s),
            _ => predict::<4>(&from, d, s),
        }
    };
    if mb.mode != SPLIT {
        let v = (mb.mvs[0].x as i32, mb.mvs[0].y as i32);
        take(0, x, y, v, 16);
        // (Colour planes are half the size: rounded away from zero.)
        let half = |v: i32| ((v + if v < 0 { -1 } else { 1 }) / 2) & fine;
        let c = (half(v.0), half(v.1));
        take(1, x / 2, y / 2, c, 8);
        take(2, x / 2, y / 2, c, 8);
        return;
    }
    for q in 0..4 {
        let (qx, qy) = ((q & 1) as i32, (q >> 1) as i32);
        let at = |i: usize| mb.mvs[(q >> 1) * 8 + (q & 1) * 2 + (i >> 1) * 4 + (i & 1)];
        let v: [Mv; 4] = std::array::from_fn(at);
        if v.iter().all(|m| *m == v[0]) {
            take(0, x + qx * 8, y + qy * 8, (v[0].x as i32, v[0].y as i32), 8);
        } else {
            for (i, v) in v.iter().enumerate() {
                take(0, x + qx * 8 + (i as i32 & 1) * 4, y + qy * 8 + (i as i32 >> 1) * 4, (v.x as i32, v.y as i32), 4);
            }
        }
        let mean = |f: &dyn Fn(&Mv) -> i16| {
            let t: i32 = v.iter().map(|m| f(m) as i32).sum();
            ((t + if t < 0 { -4 } else { 4 }) / 8) & fine
        };
        let c = (mean(&|m| m.x), mean(&|m| m.y));
        take(1, x / 2 + qx * 4, y / 2 + qy * 4, c, 4);
        take(2, x / 2 + qx * 4, y / 2 + qy * 4, c, 4);
    }
}

/// Where a prediction comes from: whole pixels and eighths.
struct Source<'a> {
    d: &'a [u8],
    s: usize,
    h: usize,
    x: i32,
    y: i32,
    fx: usize,
    fy: usize,
    linear: bool,
}

fn predict<const N: usize>(f: &Source, d: &mut [u8], ds: usize) {
    // Two pixels before and three after are needed for the taps.
    let mut edge = [0u8; 21 * 21];
    let inside = f.x >= 2 && f.y >= 2 && f.x as usize + N + 3 <= f.s && f.y as usize + N + 3 <= f.h;
    let (p, s) = if inside {
        (&f.d[(f.y as usize - 2) * f.s + f.x as usize - 2..], f.s)
    } else {
        // Outside the picture its edge goes on.
        for r in 0..N + 5 {
            let y = (f.y + r as i32 - 2).clamp(0, f.h as i32 - 1) as usize;
            let line = &f.d[y * f.s..(y + 1) * f.s];
            for c in 0..N + 5 {
                edge[r * 21 + c] = line[(f.x + c as i32 - 2).clamp(0, f.s as i32 - 1) as usize];
            }
        }
        (&edge[..], 21)
    };
    let taps = |n: usize| if f.linear { [0, 0, 128 - 16 * n as i32, 16 * n as i32, 0, 0] } else { SIX_TAP[n] };
    if f.fx == 0 && f.fy == 0 {
        for r in 0..N {
            d[r * ds..r * ds + N].copy_from_slice(&p[(r + 2) * s + 2..(r + 2) * s + 2 + N]);
        }
        return;
    }
    // Across, then down; each rounded.
    let mut t = [[0u8; N]; 21];
    let k = taps(f.fx);
    for (r, t) in t[..N + 5].iter_mut().enumerate() {
        let l = &p[r * s..r * s + N + 5];
        if f.fx == 0 {
            t.copy_from_slice(&l[2..2 + N]);
        } else {
            for (c, o) in t.iter_mut().enumerate() {
                let w = &l[c..c + 6];
                *o = byte((w[0] as i32 * k[0] + w[1] as i32 * k[1] + w[2] as i32 * k[2] + w[3] as i32 * k[3] + w[4] as i32 * k[4] + w[5] as i32 * k[5] + 64) >> 7);
            }
        }
    }
    let k = taps(f.fy);
    for r in 0..N {
        let o = &mut d[r * ds..r * ds + N];
        if f.fy == 0 {
            o.copy_from_slice(&t[r + 2]);
        } else {
            for (c, o) in o.iter_mut().enumerate() {
                let at = |i: usize| t[r + i][c] as i32 * k[i];
                *o = byte((at(0) + at(1) + at(2) + at(3) + at(4) + at(5) + 64) >> 7);
            }
        }
    }
}

#[inline(always)]
fn c8(v: i32) -> i32 {
    v.clamp(-128, 127)
}
#[inline(always)]
fn signed(v: u8) -> i32 {
    (v ^ 0x80) as i8 as i32
}
#[inline(always)]
fn unsigned(v: i32) -> u8 {
    c8(v) as i8 as u8 ^ 0x80
}

/// The change all filters make to the two pixels at the edge (15.2).
#[inline(always)]
fn adjust(outer: bool, d: &mut [u8], o: usize, a: usize) -> i32 {
    let [p1, p0, q0, q1] = [o - 2 * a, o - a, o, o + a].map(|i| signed(d[i]));
    let v = c8(if outer { c8(p1 - q1) } else { 0 } + 3 * (q0 - p0));
    let b = c8(v + 3) >> 3;
    let v = c8(v + 4) >> 3;
    d[o] = unsigned(q0 - v);
    d[o - a] = unsigned(p0 + b);
    v
}

/// Luma's edge of 16 with the simple filter; `a` steps across, `s` along it.
fn simple_edge(d: &mut [u8], o: usize, a: usize, s: usize, limit: i32) {
    for i in 0..16 {
        let o = o + i * s;
        let [p1, p0, q0, q1] = [o - 2 * a, o - a, o, o + a].map(|i| d[i] as i32);
        if (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 <= limit {
            adjust(true, d, o, a);
        }
    }
}

/// The normal filter along an edge of `n` (15.3); `MB`: between macroblocks.
fn edge<const MB: bool>(d: &mut [u8], o: usize, (a, s): (usize, usize), n: usize, limit: i32, inside: i32, hev: i32) {
    for i in 0..n {
        let o = o + i * s;
        let [p3, p2, p1, p0, q0, q1, q2, q3] = [o - 4 * a, o - 3 * a, o - 2 * a, o - a, o, o + a, o + 2 * a, o + 3 * a].map(|i| d[i] as i32);
        if (p0 - q0).abs() * 2 + (p1 - q1).abs() / 2 > limit
            || (p3 - p2).abs() > inside
            || (p2 - p1).abs() > inside
            || (p1 - p0).abs() > inside
            || (q3 - q2).abs() > inside
            || (q2 - q1).abs() > inside
            || (q1 - q0).abs() > inside
        {
            continue;
        }
        let sharp = (p1 - p0).abs() > hev || (q1 - q0).abs() > hev;
        if sharp {
            adjust(true, d, o, a);
        } else if MB {
            let [p2, p1, p0, q0, q1, q2] = [p2, p1, p0, q0, q1, q2].map(|v| v - 128);
            let w = c8(c8(p1 - q1) + 3 * (q0 - p0));
            for (k, p, q, j) in [(27, p0, q0, 0), (18, p1, q1, 1), (9, p2, q2, 2)] {
                let v = c8((k * w + 63) >> 7);
                d[o + j * a] = unsigned(q - v);
                d[o - (j + 1) * a] = unsigned(p + v);
            }
        } else {
            let v = (adjust(false, d, o, a) + 1) >> 1;
            d[o + a] = unsigned(q1 - 128 - v);
            d[o - 2 * a] = unsigned(p1 - 128 + v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TIEPHOID_VP8_REF=<folder>: each name.mkv against name.yuv (4:2:0, the
    /// reference decoder's pictures, of one size).
    #[test]
    fn matches_the_reference() {
        let Ok(dir) = std::env::var("TIEPHOID_VP8_REF") else { return };
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "mkv") && p.with_extension("yuv").exists()).collect();
        files.sort();
        let mut bad = 0;
        for p in &files {
            let want = std::fs::read(p.with_extension("yuv")).unwrap();
            let mut dmx = crate::media::open(p).unwrap();
            let v = dmx.info().video().unwrap().index;
            let (mut d, mut o, mut n, mut wrong, mut time) = (Vp8Decoder::new(), 0, 0, None, std::time::Duration::ZERO);
            while let Some(k) = dmx.next_packet().unwrap() {
                if k.stream != v {
                    continue;
                }
                let t = std::time::Instant::now();
                let f = d.decode(&k.data);
                time += t.elapsed();
                let Ok(f) = f else {
                    wrong = wrong.or(Some((n, f.err().unwrap())));
                    break;
                };
                let Some(f) = f else { continue };
                for (i, pl) in f.planes.iter().enumerate() {
                    let e = (o + pl.data.len()).min(want.len());
                    let miss = want[o.min(e)..e].iter().zip(&pl.data).filter(|(a, b)| **a as u16 != **b).count() + pl.data.len() - (e - o.min(e));
                    if miss > 0 && wrong.is_none() {
                        wrong = Some((n, format!("plane {i}: {miss} differ")));
                    }
                    o += pl.data.len();
                }
                n += 1;
            }
            if wrong.is_none() && o != want.len() {
                wrong = Some((n, format!("{o} bytes, not {}", want.len())));
            }
            bad += wrong.is_some() as i32;
            eprintln!("{:<40} {} x {}, {n} pictures, {:.2} ms each: {}", p.file_name().unwrap().to_string_lossy(), d.width, d.height, time.as_secs_f64() * 1e3 / n.max(1) as f64, wrong.map_or("exact".into(), |w| format!("WRONG at {}: {}", w.0, w.1)));
        }
        assert!(!files.is_empty() && bad == 0, "{bad} of {} differ", files.len());
    }
}
