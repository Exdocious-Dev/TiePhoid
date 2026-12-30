// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! MPEG-2 video decoder (DVDs, HDV and XDCAM cameras, older television),
//! written from ITU-T H.262 | ISO/IEC 13818-2, and MPEG-1 video, which it
//! takes in with a few differences. Numbers in comments are its clauses.
//! 4:2:0, 4:2:2 and 4:4:4; progressive, interlaced and field pictures. Left
//! out: the scalable extensions, which no camera or disc uses.
//!
//! Rows of macroblocks are decoded side by side (their slices don't depend
//! on each other). A field picture is decoded on its own and put together
//! with the other field once both are there.

use super::av1_decode::{Frame, Plane};
use super::mpeg2_tables::*;
use std::sync::{Arc, Mutex};

type R<T> = Result<T, String>;

/// Start codes (the byte after 00 00 01).
pub const PICTURE: u8 = 0x00;
pub const SEQUENCE: u8 = 0xB3;
pub const EXTENSION: u8 = 0xB5;
pub const GROUP: u8 = 0xB8;

/// Bits, the highest first; zeros past the end.
#[derive(Clone)]
pub struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    pub fn new(d: &'a [u8]) -> Self {
        Bits { d, pos: 0 }
    }
    /// The next `n` bits (1 to 32), not taken.
    #[inline(always)]
    fn peek(&self, n: u32) -> u32 {
        let at = self.pos >> 3;
        let w = match self.d.get(at..at + 8) {
            Some(b) => u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            None => (0..8).fold(0, |w, i| w << 8 | self.d.get(at + i).copied().unwrap_or(0) as u64),
        };
        ((w << (self.pos & 7)) >> (64 - n)) as u32
    }
    #[inline(always)]
    fn skip(&mut self, n: u32) {
        self.pos += n as usize;
    }
    #[inline(always)]
    pub fn get(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.skip(n);
        v
    }
    #[inline(always)]
    pub fn flag(&mut self) -> bool {
        self.get(1) == 1
    }
    fn over(&self) -> bool {
        self.pos > self.d.len() * 8
    }
    #[inline(always)]
    fn vlc(&mut self, t: &Vlc) -> R<i16> {
        let e = t.t[self.peek(t.bits) as usize];
        if e.len == 0 {
            return Err("MPEG-2: damaged data".into());
        }
        self.skip(e.len as u32);
        Ok(e.value)
    }
}

/// The next start code at or after `i`: where it begins (its 00 00 01).
pub fn next_start(d: &[u8], mut i: usize) -> Option<usize> {
    while i + 3 < d.len() {
        match d[i + 2] {
            0 => i += 1,
            1 if d[i] == 0 && d[i + 1] == 0 => return Some(i),
            _ => i += 3,
        }
    }
    None
}

/// The units in `d`: (start code, what follows it up to the next one).
fn units(d: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    let mut at = next_start(d, 0);
    while let Some(i) = at {
        at = next_start(d, i + 3);
        out.push((d[i + 3], &d[i + 4..at.unwrap_or(d.len())]));
    }
    out
}

/// What the sequence header and its extensions say.
#[derive(Clone, Debug, PartialEq)]
pub struct Sequence {
    pub width: usize,
    pub height: usize,
    /// `aspect_ratio_information`.
    aspect: u8,
    /// Pictures per second.
    pub fps: f64,
    /// Without the sequence extension: MPEG-1.
    pub mpeg1: bool,
    profile: u8,
    pub progressive: bool,
    /// 1: 4:2:0, 2: 4:2:2, 3: 4:4:4.
    chroma: u8,
    /// The colours' matrix, if it says (0: no).
    pub matrix: u8,
    /// Intra and other blocks' matrices (row by row).
    quant: [[u8; 64]; 2],
}

fn read_matrix(b: &mut Bits) -> [u8; 64] {
    let mut m = [0; 64];
    for i in SCAN[0] {
        m[i as usize] = b.get(8) as u8;
    }
    m
}

impl Sequence {
    /// From the bytes after a sequence header's start code.
    fn header(d: &[u8]) -> Option<Sequence> {
        let mut b = Bits::new(d);
        let (width, height) = (b.get(12) as usize, b.get(12) as usize);
        let (aspect, rate) = (b.get(4) as u8, b.get(4) as usize);
        b.skip(18 + 1 + 10 + 1);
        let intra = if b.flag() { read_matrix(&mut b) } else { INTRA_MATRIX };
        let other = if b.flag() { read_matrix(&mut b) } else { [16; 64] };
        let (n, d) = *RATES.get(rate).filter(|r| r.0 > 0)?;
        (!b.over() && width > 0 && height > 0).then_some(Sequence {
            width,
            height,
            aspect,
            fps: n as f64 / d as f64,
            mpeg1: true,
            profile: 0,
            progressive: true,
            chroma: 1,
            matrix: 0,
            quant: [intra, other],
        })
    }

    /// The sequence extension (6.2.2.3) and the display extension (6.2.2.4).
    fn extend(&mut self, d: &[u8]) {
        let mut b = Bits::new(d);
        match b.get(4) {
            1 => {
                self.mpeg1 = false;
                self.profile = b.get(8) as u8;
                self.progressive = b.flag();
                self.chroma = b.get(2).max(1) as u8;
                self.width = self.width & 0xFFF | (b.get(2) as usize) << 12;
                self.height = self.height & 0xFFF | (b.get(2) as usize) << 12;
                b.skip(12 + 1 + 8 + 1);
                let (n, d) = (b.get(2) + 1, b.get(5) + 1);
                self.fps = self.fps * n as f64 / d as f64;
            }
            2 => {
                b.skip(3);
                if b.flag() {
                    b.skip(16);
                    self.matrix = b.get(8) as u8;
                }
            }
            _ => {}
        }
    }

    /// The first sequence header in `d`, with its extensions.
    pub fn find(d: &[u8]) -> Option<Sequence> {
        let mut seq: Option<Sequence> = None;
        for (code, body) in units(d) {
            match (code, &mut seq) {
                (SEQUENCE, None) => seq = Sequence::header(body),
                (EXTENSION, Some(s)) => s.extend(body),
                (PICTURE, Some(_)) => break,
                _ => {}
            }
        }
        seq.filter(|s| super::frame_size_ok(s.width, s.height))
    }

    /// How wide the picture is shown: discs and cameras store it narrower or
    /// wider than that (720 x 576 for a 4:3 or a 16:9 screen). Even, and the
    /// stored width where the two are within 2 %.
    pub fn shown_width(&self) -> usize {
        let (w, h) = (self.width as f64, self.height as f64);
        // MPEG-1 gives a pixel's height by its width (its table of 14), MPEG-2 the screen's shape.
        const PIXELS: [f64; 15] = [1.0, 1.0, 0.6735, 0.7031, 0.7615, 0.8055, 0.8437, 0.8935, 0.9157, 0.9815, 1.0255, 1.0695, 1.0950, 1.1575, 1.2015];
        let shown = match self.aspect {
            a if self.mpeg1 => w / PIXELS.get(a as usize).copied().unwrap_or(1.0),
            2 => h * 4.0 / 3.0,
            3 => h * 16.0 / 9.0,
            4 => h * 2.21,
            _ => w,
        };
        let even = (shown / 2.0).round() as usize * 2;
        // (A strip of a picture isn't what the screen's shape was meant for.)
        if (shown / w - 1.0).abs() < 0.02 || !(0.5..=2.5).contains(&(shown / w)) || !super::frame_size_ok(even, self.height) {
            self.width
        } else {
            even
        }
    }

    pub fn describe(&self) -> String {
        if self.mpeg1 {
            return format!("MPEG-1 {}x{}", self.width, self.height);
        }
        let profile = match (self.profile >> 7, self.profile >> 4 & 7) {
            (1, _) => "4:2:2",
            (_, 5) => "Simple",
            (_, 4) => "Main",
            (_, 1) => "High",
            _ => "",
        };
        let chroma = ["4:2:0", "4:2:0", "4:2:2", "4:4:4"][self.chroma as usize & 3];
        let name = if profile.is_empty() || profile == chroma { String::new() } else { format!(" {profile}") };
        format!("MPEG-2{name} {chroma} {}x{}{}", self.width, self.height, if self.progressive { "" } else { " interlaced" })
    }

    /// Macroblocks across and down (a whole number of field pairs if interlaced).
    fn macroblocks(&self) -> (usize, usize) {
        let down = if self.progressive || self.mpeg1 { self.height.div_ceil(16) } else { self.height.div_ceil(32) * 2 };
        (self.width.div_ceil(16), down)
    }

    /// Colour planes: halvings across and down.
    fn shifts(&self) -> (usize, usize) {
        ((self.chroma < 3) as usize, (self.chroma < 2) as usize)
    }
}

// Picture types.
pub const I: u8 = 1;
pub const P: u8 = 2;
pub const B: u8 = 3;

/// A picture's header and its coding extension.
#[derive(Clone, Copy, Debug)]
pub struct Head {
    pub kind: u8,
    /// Bits of a motion vector's remainder plus one: [forward / backward][across / down].
    f_code: [[u8; 2]; 2],
    /// MPEG-1: vectors in whole pixels.
    whole: [bool; 2],
    dc_bits: u8,
    /// 1 the upper field, 2 the lower one, 3 a frame.
    pub structure: u8,
    pub top_first: bool,
    frame_only: bool,
    conceal: bool,
    steps: bool,
    table_one: bool,
    alternate: bool,
    pub repeat: bool,
    pub progressive: bool,
}

impl Head {
    /// From the bytes after a picture's start code.
    pub fn new(d: &[u8]) -> Option<Head> {
        let mut b = Bits::new(d);
        b.skip(10);
        let kind = b.get(3) as u8;
        b.skip(16);
        let mut h = Head {
            kind,
            f_code: [[1; 2]; 2],
            whole: [false; 2],
            dc_bits: 0,
            structure: 3,
            top_first: false,
            frame_only: true,
            conceal: false,
            steps: false,
            table_one: false,
            alternate: false,
            repeat: false,
            progressive: true,
        };
        for s in 0..(kind as usize).clamp(1, 3) - 1 {
            h.whole[s] = b.flag();
            h.f_code[s] = [b.get(3).max(1) as u8; 2];
        }
        (!b.over() && (I..=B).contains(&kind)).then_some(h)
    }

    /// Whether it is the second field of the frame `first` began (an I field
    /// follows only another I field).
    pub fn follows(&self, first: &Head) -> bool {
        self.structure != 3 && self.structure + first.structure == 3 && (self.kind == B) == (first.kind == B) && (self.kind != I || first.kind == I)
    }

    /// The picture coding extension (6.2.3.1), if `d` is one.
    pub fn extend(&mut self, d: &[u8]) {
        let mut b = Bits::new(d);
        if b.get(4) != 8 {
            return;
        }
        self.whole = [false; 2];
        // (15: not used in this picture.)
        self.f_code = [0; 2].map(|_| [0; 2].map(|_| (b.get(4) as u8).clamp(1, 9)));
        self.dc_bits = b.get(2) as u8;
        self.structure = match b.get(2) as u8 {
            0 => 3,
            s => s,
        };
        self.top_first = b.flag();
        self.frame_only = b.flag();
        self.conceal = b.flag();
        self.steps = b.flag();
        self.table_one = b.flag();
        self.alternate = b.flag();
        self.repeat = b.flag();
        b.skip(1);
        self.progressive = b.flag();
    }
}

/// A picture's samples: whole macroblocks, brightness and the two colours.
#[derive(Clone)]
struct Pic {
    d: [Vec<u8>; 3],
    stride: [usize; 3],
}

/// A picture to predict from: a frame, or one field of it.
#[derive(Clone, Copy)]
struct View<'a> {
    d: [&'a [u8]; 3],
    /// Bytes from a line to the next.
    step: [usize; 3],
    width: [usize; 3],
}

impl Pic {
    fn new(seq: &Sequence, rows: usize) -> Pic {
        let (sx, sy) = seq.shifts();
        let w = seq.macroblocks().0 * 16;
        let h = rows * 16;
        let c = (w >> sx) * (h >> sy);
        Pic { d: [vec![16; w * h], vec![128; c], vec![128; c]], stride: [w, w >> sx, w >> sx] }
    }
    fn fits(&self, seq: &Sequence, rows: usize) -> bool {
        let (sx, sy) = seq.shifts();
        let (w, h) = (seq.macroblocks().0 * 16, rows * 16);
        self.stride[..2] == [w, w >> sx] && self.d[0].len() == w * h && self.d[1].len() == (w >> sx) * (h >> sy)
    }
    fn view(&self) -> View<'_> {
        View { d: [&self.d[0], &self.d[1], &self.d[2]], step: self.stride, width: self.stride }
    }
    /// Its upper (0) or lower (1) lines.
    fn field(&self, parity: usize) -> View<'_> {
        View { d: std::array::from_fn(|k| self.d[k].get(parity * self.stride[k]..).unwrap_or(&[])), step: self.stride.map(|s| s * 2), width: self.stride }
    }
    /// One field put in.
    fn weave(&mut self, field: &Pic, parity: usize) {
        for k in 0..3 {
            let s = self.stride[k];
            for (to, from) in self.d[k].chunks_exact_mut(s).skip(parity).step_by(2).zip(field.d[k].chunks_exact(s)) {
                to.copy_from_slice(from);
            }
        }
    }
    /// One field on its own.
    fn split(&self, parity: usize) -> Pic {
        let d = std::array::from_fn(|k| self.d[k].chunks_exact(self.stride[k]).skip(parity).step_by(2).flatten().copied().collect());
        Pic { d, stride: self.stride }
    }
}

/// The picture being decoded, for its slices.
struct Ctx<'a> {
    h: Head,
    mpeg1: bool,
    chroma: u8,
    sx: usize,
    sy: usize,
    across: usize,
    /// Intra and other, for brightness and for colour.
    quant: &'a [[[u8; 64]; 2]; 2],
    /// Forward and backward: the frame, its upper and its lower field.
    refs: [Option<[View<'a>; 3]>; 2],
    t: &'static Tables,
}

/// The rows of macroblocks a task writes.
struct Out<'a> {
    first: usize,
    rows: usize,
    d: [&'a mut [u8]; 3],
    stride: [usize; 3],
}

/// `n` x `m` samples at half-sample position (`x2`, `y2`) of a plane, put
/// into `dst` or averaged with what is there (7.6.4, 7.6.7).
#[allow(clippy::too_many_arguments)]
fn predict<const N: usize>(dst: &mut [u8], ds: usize, src: &[u8], ss: usize, width: usize, x2: i32, y2: i32, m: usize, average: bool) {
    let (x, y, hx, hy) = (x2 >> 1, y2 >> 1, (x2 & 1) as usize, (y2 & 1) as usize);
    // Lines of the plane: the last one may be shorter than a step (a field's).
    let height = (src.len() + ss - width) / ss;
    let inside = x >= 0 && y >= 0 && x as usize + N + hx <= width && y as usize + m + hy <= height;
    let mut edge = [0u8; 17 * 17];
    let (s, ss) = if inside {
        (&src[y as usize * ss + x as usize..], ss)
    } else {
        // Past the edge (only damaged or careless streams): the edge's samples.
        if height == 0 {
            return;
        }
        for (j, line) in edge.as_chunks_mut::<17>().0.iter_mut().take(m + hy).enumerate() {
            let from = (y + j as i32).clamp(0, height as i32 - 1) as usize * ss;
            for (i, v) in line.iter_mut().take(N + hx).enumerate() {
                *v = src[from + (x + i as i32).clamp(0, width as i32 - 1) as usize];
            }
        }
        (&edge[..], 17)
    };
    for (j, to) in dst.chunks_mut(ds).take(m).enumerate() {
        let to: &mut [u8; N] = match to.first_chunk_mut() {
            Some(t) => t,
            None => return,
        };
        let line = |j: usize, i: usize| -> &[u8; N] { s[j * ss + i..].first_chunk().unwrap_or(&[0; N]) };
        let a = line(j, 0);
        let mut v = *a;
        match (hx, hy) {
            (0, 0) => {}
            (1, 1) => {
                let (b, c, d) = (line(j, 1), line(j + 1, 0), line(j + 1, 1));
                for i in 0..N {
                    v[i] = ((a[i] as u16 + b[i] as u16 + c[i] as u16 + d[i] as u16 + 2) >> 2) as u8;
                }
            }
            _ => {
                let b = line(j + hy, hx);
                for i in 0..N {
                    v[i] = ((a[i] as u16 + b[i] as u16 + 1) >> 1) as u8;
                }
            }
        }
        if average {
            for i in 0..N {
                v[i] = ((v[i] as u16 + to[i] as u16 + 1) >> 1) as u8;
            }
        }
        *to = v;
    }
}

/// cos(k pi / 16) / 2.
const COS: [f32; 8] = [0.5, 0.490_392_63, 0.461_939_77, 0.415_734_8, 0.353_553_38, 0.277_785_12, 0.191_341_71, 0.097_545_16];

/// One pass of the inverse transform, over the eight columns at once.
#[inline(always)]
fn pass(r: &[[f32; 8]; 8]) -> [[f32; 8]; 8] {
    let mut o = [[0f32; 8]; 8];
    let [_, c1, c2, c3, c4, c5, c6, c7] = COS;
    for i in 0..8 {
        let (a, b) = ((r[0][i] + r[4][i]) * c4, (r[0][i] - r[4][i]) * c4);
        let (c, d) = (r[2][i] * c2 + r[6][i] * c6, r[2][i] * c6 - r[6][i] * c2);
        let e = [a + c, b + d, b - d, a - c];
        let (p, q, s, t) = (r[1][i], r[3][i], r[5][i], r[7][i]);
        let f = [p * c1 + q * c3 + s * c5 + t * c7, p * c3 - q * c7 - s * c1 - t * c5, p * c5 - q * c1 + s * c7 + t * c3, p * c7 - q * c5 + s * c3 - t * c1];
        for k in 0..4 {
            o[k][i] = e[k] + f[k];
            o[7 - k][i] = e[k] - f[k];
        }
    }
    o
}

#[inline(always)]
fn turned(r: &[[f32; 8]; 8]) -> [[f32; 8]; 8] {
    std::array::from_fn(|y| std::array::from_fn(|x| r[x][y]))
}

/// The inverse transform (annex A), to whole numbers.
fn idct(c: &[i32; 64]) -> [[i32; 8]; 8] {
    if c[1..].iter().all(|v| *v == 0) {
        return [[(c[0] + 4) >> 3; 8]; 8];
    }
    let rows: [[f32; 8]; 8] = std::array::from_fn(|y| std::array::from_fn(|x| c[y * 8 + x] as f32));
    let s = turned(&pass(&turned(&pass(&rows))));
    // (Rounded to the nearest; the 8192 keeps it above zero.)
    s.map(|r| r.map(|v| (v + 8192.5) as i32 - 8192))
}

/// The residue of a block put (intra) or added.
fn put(dst: &mut [u8], stride: usize, c: &[i32; 64], add: bool) {
    let r = idct(c);
    for (to, r) in dst.chunks_mut(stride).zip(&r) {
        let Some(to) = to.first_chunk_mut::<8>() else { return };
        for (t, v) in to.iter_mut().zip(r) {
            *t = (if add { *t as i32 } else { 0 } + v).clamp(0, 255) as u8;
        }
    }
}

/// A slice's running state.
struct Slice<'a, 'c> {
    c: &'c Ctx<'c>,
    b: Bits<'a>,
    /// Quantiser step.
    q: i32,
    dc: [i32; 3],
    /// Predicted vectors: [first / second][forward / backward][across / down].
    pmv: [[[i32; 2]; 2]; 2],
    /// Fields the last vectors point to.
    select: [[usize; 2]; 2],
}

/// How a macroblock is predicted.
#[derive(Clone, Copy, PartialEq)]
enum Motion {
    /// One vector for the picture's own kind (a frame, or a field picture's 16 x 16).
    One,
    /// Two: a frame picture's two fields, a field picture's two halves.
    Two,
    /// One and a small difference, both parities averaged.
    Dual([i32; 2]),
}

impl Slice<'_, '_> {
    fn reset_dc(&mut self) {
        self.dc = [1 << (7 + self.c.h.dc_bits); 3];
    }

    /// The step after a `quantiser_scale_code`.
    fn step(&mut self) {
        let code = self.b.get(5);
        self.q = if self.c.h.steps { STEPS[code as usize] as i32 } else { code as i32 * 2 };
    }

    /// One vector (7.6.3): `field` in a frame picture counts lines of a field.
    fn vector(&mut self, r: usize, s: usize, dual: bool, field: bool) -> R<[i32; 2]> {
        let mut diff = [0; 2];
        for t in 0..2 {
            let bits = self.c.h.f_code[s][t] as u32 - 1;
            let code = self.b.vlc(&self.c.t.motion)? as i32;
            let mut delta = code;
            if bits > 0 && code != 0 {
                let rest = self.b.get(bits) as i32;
                delta = ((code.abs() - 1) << bits) + rest + 1;
                if code < 0 {
                    delta = -delta;
                }
            }
            if dual && self.b.flag() {
                diff[t] = if self.b.flag() { -1 } else { 1 };
            }
            let halved = field && t == 1;
            let p = &mut self.pmv[r][s][t];
            let mut v = (if halved { *p >> 1 } else { *p }) + delta;
            // Around in a circle of 32 << bits.
            let high = 16 << bits;
            if v >= high {
                v -= 2 * high;
            } else if v < -high {
                v += 2 * high;
            }
            *p = if halved { v * 2 } else { v };
        }
        Ok(diff)
    }

    /// The vectors of one direction (6.2.5.2).
    fn vectors(&mut self, s: usize, m: u8, frame: bool) -> R<Motion> {
        // In a frame picture: 1 by fields, 2 by frame, 3 dual; in a field picture: 1 one, 2 two halves, 3 dual.
        match (frame, m) {
            (true, 1) | (false, 2) => {
                for r in 0..2 {
                    self.select[r][s] = self.b.get(1) as usize;
                    self.vector(r, s, false, frame)?;
                }
                Ok(Motion::Two)
            }
            (_, 3) => {
                let d = self.vector(0, s, true, frame)?;
                self.pmv[1][s] = self.pmv[0][s];
                Ok(Motion::Dual(d))
            }
            _ => {
                if !frame {
                    self.select[0][s] = self.b.get(1) as usize;
                }
                self.vector(0, s, false, false)?;
                self.pmv[1][s] = self.pmv[0][s];
                Ok(Motion::One)
            }
        }
    }

    /// `lines` lines of a macroblock's prediction, all three planes: from
    /// `view` at (`x`, `y`) by vector `v`, to `out` from its line `line`,
    /// every `every`th one.
    #[allow(clippy::too_many_arguments)]
    fn block(&self, out: &mut Out, view: &View, x: usize, y: usize, v: [i32; 2], line: usize, every: usize, lines: usize, average: bool) {
        let c = self.c;
        let st = out.stride[0];
        predict::<16>(&mut out.d[0][line * st + x..], st * every, view.d[0], view.step[0], view.width[0], 2 * x as i32 + v[0], 2 * y as i32 + v[1], lines, average);
        // (Halved towards zero.)
        let cv = [if c.sx == 1 { v[0] / 2 } else { v[0] }, if c.sy == 1 { v[1] / 2 } else { v[1] }];
        // A field's first line is line 0 or 1 of the colour planes too.
        let to = if every == 2 { (line & !1) >> c.sy | line & 1 } else { line >> c.sy };
        for k in 1..3 {
            let st = out.stride[k];
            let dst = &mut out.d[k][to * st + (x >> c.sx)..];
            let (cx, cy) = (2 * (x >> c.sx) as i32 + cv[0], 2 * (y >> c.sy) as i32 + cv[1]);
            if c.sx == 1 {
                predict::<8>(dst, st * every, view.d[k], view.step[k], view.width[k], cx, cy, lines >> c.sy, average);
            } else {
                predict::<16>(dst, st * every, view.d[k], view.step[k], view.width[k], cx, cy, lines >> c.sy, average);
            }
        }
    }

    /// The prediction of the macroblock at (`mx`, `my`) (7.6).
    fn motion(&self, out: &mut Out, mx: usize, my: usize, m: Motion, dirs: [bool; 2]) -> R<()> {
        let frame = self.c.h.structure == 3;
        let (x, top) = (mx * 16, (my - out.first) * 16);
        let mut average = false;
        for s in 0..2 {
            if !dirs[s] {
                continue;
            }
            let views = self.c.refs[s].as_ref().ok_or("MPEG-2: a picture this one needs is missing")?;
            let field = |parity: usize| &views[1 + parity];
            let v = [self.pmv[0][s], self.pmv[1][s]].map(|v| if self.c.h.whole[s] { v.map(|c| c * 2) } else { v });
            match (m, frame) {
                (Motion::One, true) => self.block(out, &views[0], x, my * 16, v[0], top, 1, 16, average),
                (Motion::One, false) => self.block(out, field(self.select[0][s]), x, my * 16, v[0], top, 1, 16, average),
                (Motion::Two, true) => {
                    for r in 0..2 {
                        self.block(out, field(self.select[r][s]), x, my * 8, [v[r][0], v[r][1] >> 1], top + r, 2, 8, average);
                    }
                }
                (Motion::Two, false) => {
                    for r in 0..2 {
                        self.block(out, field(self.select[r][s]), x, my * 16 + r * 8, v[r], top + r * 8, 1, 8, average);
                    }
                }
                // Dual prime (7.6.3.6): the same parity by the vector, the
                // other by the vector scaled to its distance.
                (Motion::Dual(d), _) => {
                    let near = |v: i32, m: i32| (v * m + (v > 0) as i32) >> 1;
                    let other = |v: [i32; 2], parity: usize, m: i32| [near(v[0], m) + d[0], near(v[1], m) + d[1] + if parity == 0 { -1 } else { 1 }];
                    if frame {
                        let v = [v[0][0], v[0][1] >> 1];
                        for parity in 0..2 {
                            // The lower field is farther from the upper one if that is shown first.
                            let m = if (parity == 1) == self.c.h.top_first { 3 } else { 1 };
                            self.block(out, field(parity), x, my * 8, v, top + parity, 2, 8, false);
                            self.block(out, field(1 - parity), x, my * 8, other(v, parity, m), top + parity, 2, 8, true);
                        }
                    } else {
                        let parity = (self.c.h.structure == 2) as usize;
                        self.block(out, field(parity), x, my * 16, v[0], top, 1, 16, false);
                        self.block(out, field(1 - parity), x, my * 16, other(v[0], parity, 1), top, 1, 16, true);
                    }
                }
            }
            average = true;
        }
        Ok(())
    }

    /// A block's coefficients (7.2 to 7.4) into `c`.
    fn coefs(&mut self, c: &mut [i32; 64], plane: usize, intra: bool) -> R<()> {
        let x = self.c;
        let w = &x.quant[(plane > 0) as usize][!intra as usize];
        let scan = &SCAN[x.h.alternate as usize];
        let table = &x.t.coefs[(intra && x.h.table_one) as usize];
        let mut n = 0usize;
        let mut sum = 0;
        if intra {
            let size = self.b.vlc(&x.t.dc[(plane > 0) as usize])? as u32;
            if size > 0 {
                let v = self.b.get(size) as i32;
                self.dc[plane] += if v >> (size - 1) == 1 { v } else { v + 1 - (1 << size) };
            }
            c[0] = (self.dc[plane] << (3 - x.h.dc_bits)).clamp(-2048, 2047);
            sum = c[0];
            n = 1;
        } else if self.b.peek(1) == 1 {
            // (The first code: a single 1 is a size of one, not the end.)
            self.b.skip(1);
            let v = (3 * w[0] as i32 * self.q) >> 5;
            c[0] = self.finish(v, self.b.peek(1) == 1);
            self.b.skip(1);
            sum = c[0];
            n = 1;
        }
        loop {
            let p = self.b.peek(16) as usize;
            let e = if p < 1024 { table.long[p] } else { table.short[p >> 6] };
            if e.len == 0 {
                return Err("MPEG-2: damaged data".into());
            }
            self.b.skip(e.len as u32);
            let (run, level, negative) = match e.run {
                END => break,
                ESCAPE => {
                    let run = self.b.get(6) as usize;
                    let v = if x.mpeg1 {
                        match self.b.get(8) as i32 {
                            0 => self.b.get(8) as i32,
                            128 => self.b.get(8) as i32 - 256,
                            v => (v as u8 as i8) as i32,
                        }
                    } else {
                        ((self.b.get(12) << 20) as i32) >> 20
                    };
                    (run, v.abs(), v < 0)
                }
                run => (run as usize, e.level as i32, self.b.flag()),
            };
            n += run;
            if n > 63 {
                return Err("MPEG-2: damaged data".into());
            }
            let at = scan[n] as usize & 63;
            let v = ((2 * level + !intra as i32) * w[at] as i32 * self.q) >> 5;
            c[at] = self.finish(v, negative);
            sum += c[at];
            n += 1;
        }
        // Mismatch control (7.4.4).
        if !x.mpeg1 && sum & 1 == 0 {
            c[63] ^= 1;
        }
        Ok(())
    }

    /// A coefficient's sign and limits; MPEG-1 keeps them odd.
    #[inline(always)]
    fn finish(&self, mut v: i32, negative: bool) -> i32 {
        if self.c.mpeg1 && v & 1 == 0 && v > 0 {
            v -= 1;
        }
        if negative {
            (-v).max(-2048)
        } else {
            v.min(2047)
        }
    }

    /// The slice's macroblocks (6.2.4, 6.2.5), from row `row` on.
    fn run(&mut self, out: &mut Out, row: usize) -> R<()> {
        let c = self.c;
        let frame = c.h.structure == 3;
        let parity = (c.h.structure == 2) as usize;
        self.step();
        while self.b.flag() {
            self.b.skip(8);
        }
        self.reset_dc();
        let mut at = row * c.across;
        let end = (out.first + out.rows) * c.across;
        let mut first = true;
        // The last macroblock's directions, for skipped ones in B pictures.
        let mut dirs = [false; 2];
        loop {
            let mut step = 0;
            loop {
                match self.b.vlc(&c.t.address)? {
                    34 => step += 33,
                    35 => {}
                    n => {
                        step += n as usize;
                        break;
                    }
                }
                if self.b.over() {
                    return Err("MPEG-2: slice cut short".into());
                }
            }
            if first {
                at += step - 1;
            } else {
                // The ones left out: predicted as they are (7.6.6).
                for skipped in at + 1..at + step {
                    if skipped >= end {
                        return Err("MPEG-2: damaged data".into());
                    }
                    self.reset_dc();
                    if c.h.kind == P {
                        self.pmv = Default::default();
                        dirs = [true, false];
                    } else if c.h.kind == I {
                        return Err("MPEG-2: damaged data".into());
                    }
                    self.select = [[parity; 2]; 2];
                    self.motion(out, skipped % c.across, skipped / c.across, Motion::One, dirs)?;
                }
                at += step;
            }
            first = false;
            if at >= end {
                return Err("MPEG-2: damaged data".into());
            }
            let (mx, my) = (at % c.across, at / c.across);

            let kind = self.b.vlc(&c.t.types[c.h.kind as usize - 1])?;
            let is = |f: i16| kind & f != 0;
            let intra = is(INTRA);
            dirs = [is(FORWARD), is(BACKWARD)];
            // How it is predicted, and whether its blocks are by fields.
            let mut m = if frame { 2 } else { 1 };
            if (dirs[0] || dirs[1]) && !(frame && c.h.frame_only) {
                m = self.b.get(2) as u8;
                if m == 0 {
                    return Err("MPEG-2: damaged data".into());
                }
            }
            let by_field = frame && !c.h.frame_only && (intra || is(PATTERN)) && self.b.flag();
            if is(QUANT) {
                self.step();
            }
            let conceal = intra && c.h.conceal;
            let mut motion = Motion::One;
            if dirs[0] || conceal {
                motion = self.vectors(0, m, frame)?;
            }
            if dirs[1] {
                motion = self.vectors(1, m, frame)?;
            }
            if conceal {
                self.b.skip(1);
            }
            if intra {
                if !conceal {
                    self.pmv = Default::default();
                }
            } else {
                self.reset_dc();
                if !dirs[0] && !dirs[1] {
                    // No vector (P pictures): from the same place.
                    self.pmv = Default::default();
                    self.select = [[parity; 2]; 2];
                    dirs = [true, false];
                }
                self.motion(out, mx, my, motion, dirs)?;
            }

            let blocks = [0, 6, 8, 12][c.chroma as usize & 3];
            let mut coded: u32 = 0;
            if intra {
                coded = 0xFFF;
            } else if is(PATTERN) {
                coded = (self.b.vlc(&c.t.pattern)? as u32) << 6;
                match c.chroma {
                    2 => coded |= self.b.get(2) << 4,
                    3 => coded |= self.b.get(6),
                    _ => {}
                }
            }
            let top = (my - out.first) * 16;
            for i in 0..blocks {
                if coded >> (11 - i) & 1 == 0 {
                    continue;
                }
                let mut co = [0i32; 64];
                let plane = if i < 4 { 0 } else { 1 + (i & 1) };
                self.coefs(&mut co, plane, intra)?;
                // Where in the macroblock: the column and the row of blocks.
                let (bx, by) = if i < 4 { (i & 1, i >> 1) } else { ((i - 4) >> 2, (i - 4) >> 1 & 1) };
                let (x, y, tall) = if plane == 0 { (mx * 16, top, true) } else { ((mx * 16) >> c.sx, top >> c.sy, c.sy == 0) };
                let st = out.stride[plane];
                let (line, every) = if by_field && tall { (y + by, 2) } else { (y + by * 8, 1) };
                put(&mut out.d[plane][line * st + x + bx * 8..], st * every, &co, !intra);
            }
            // The end: 23 zeros before the next start code.
            if self.b.peek(23) == 0 {
                return Ok(());
            }
            if self.b.over() {
                return Err("MPEG-2: slice cut short".into());
            }
        }
    }
}

/// A picture as it goes to be shown.
struct Shown {
    pic: Arc<Pic>,
    seq: Arc<Sequence>,
    time: f64,
}

pub struct Mpeg2Decoder {
    seq: Option<Arc<Sequence>>,
    /// As in `Ctx`.
    quant: [[[u8; 64]; 2]; 2],
    /// The two last I or P pictures, the newer one second.
    refs: [Option<Arc<Pic>>; 2],
    /// The newer one, until its turn to be shown comes.
    waiting: Option<Shown>,
    /// A frame's first field, waiting for its second: (picture, its header, time).
    field: Option<(Pic, Head, f64)>,
    /// B pictures at the start that need one from before it are left out,
    /// unless the group says it is closed.
    closed: bool,
    /// Pictures come out as they are stored (not widened to the shape shown).
    pub as_stored: bool,
}

impl Mpeg2Decoder {
    /// `head`: the stream's sequence header, where the container has it.
    pub fn new(head: &[u8]) -> Mpeg2Decoder {
        let mut d = Mpeg2Decoder { seq: None, quant: [[INTRA_MATRIX, [16; 64]]; 2], refs: Default::default(), waiting: None, field: None, closed: false, as_stored: false };
        for (code, body) in units(head) {
            d.header(code, body);
        }
        d
    }

    /// Whether `d` holds a picture that decodes on its own.
    pub fn is_key_frame(d: &[u8]) -> bool {
        units(d).iter().find(|u| u.0 == PICTURE).and_then(|u| Head::new(u.1)).is_some_and(|h| h.kind == I)
    }

    /// Anything but pictures and their slices.
    fn header(&mut self, code: u8, body: &[u8]) {
        match code {
            SEQUENCE => {
                if let Some(s) = Sequence::header(body).filter(|s| super::frame_size_ok(s.width, s.height)) {
                    self.quant = [s.quant; 2];
                    self.seq = Some(Arc::new(s));
                }
            }
            EXTENSION => match body.first().map_or(0, |b| b >> 4) {
                1 | 2 => {
                    if let Some(mut s) = self.seq.as_deref().cloned() {
                        s.extend(body);
                        if super::frame_size_ok(s.width, s.height) {
                            self.seq = Some(Arc::new(s));
                        }
                    }
                }
                // Other matrices from here on (6.2.3.2).
                3 => {
                    let mut b = Bits::new(body);
                    b.skip(4);
                    for i in 0..4 {
                        if b.flag() {
                            let m = read_matrix(&mut b);
                            if i < 2 {
                                self.quant[0][i] = m;
                            }
                            self.quant[1][i & 1] = m;
                        }
                    }
                }
                _ => {}
            },
            GROUP => self.closed = body.get(3).is_some_and(|b| b >> 6 & 1 == 1),
            _ => {}
        }
    }

    /// Decodes a packet (one picture, or the two fields of one); the pictures
    /// to be shown next, with their times.
    pub fn decode(&mut self, d: &[u8], time: f64) -> R<Vec<(f64, Frame)>> {
        let mut out = Vec::new();
        let mut head: Option<Head> = None;
        let mut slices: Vec<(u8, &[u8])> = Vec::new();
        for (code, body) in units(d) {
            match code {
                0x01..=0xAF => slices.push((code, body)),
                _ => {
                    if !slices.is_empty() {
                        self.picture(head.take(), std::mem::take(&mut slices), time, &mut out)?;
                    }
                    match (code, &mut head) {
                        (PICTURE, h) => *h = Head::new(body),
                        (EXTENSION, Some(h)) if body.first().is_some_and(|b| b >> 4 == 8) => h.extend(body),
                        _ => self.header(code, body),
                    }
                }
            }
        }
        if !slices.is_empty() {
            self.picture(head, slices, time, &mut out)?;
        }
        Ok(out)
    }

    /// The last picture, at the end.
    pub fn flush(&mut self) -> Option<(f64, Frame)> {
        let s = self.waiting.take()?;
        Some(self.shown(s))
    }

    fn shown(&self, s: Shown) -> (f64, Frame) {
        let f = frame(&s.seq, &s.pic);
        (s.time, if self.as_stored { f } else { widened(f, s.seq.shown_width()) })
    }

    fn picture(&mut self, head: Option<Head>, slices: Vec<(u8, &[u8])>, time: f64, out: &mut Vec<(f64, Frame)>) -> R<()> {
        let (Some(h), Some(seq)) = (head, self.seq.clone()) else { return Ok(()) };
        let (across, down) = seq.macroblocks();
        // Another size from here on: the pictures before it are of no use.
        let rows = if h.structure == 3 { down } else { down.div_ceil(2) };
        if self.refs.iter().flatten().any(|p| !p.fits(&seq, down)) {
            self.refs = Default::default();
            out.extend(self.flush());
        }
        let second = self.field.take().filter(|f| h.follows(&f.1) && f.0.fits(&seq, rows));
        let enough = match h.kind {
            I => true,
            P => self.refs[1].is_some() || second.is_some(),
            _ => self.refs[1].is_some() && (self.refs[0].is_some() || self.closed),
        };
        if !enough {
            return Ok(()); // (what it needs was before the place reading began)
        }

        // Where nothing is decoded (damage), the picture before shows through.
        let mut pic = match (&self.refs[1], h.structure) {
            (Some(p), 3) => (**p).clone(),
            (Some(p), s) => p.split(s as usize - 1),
            _ => Pic::new(&seq, rows),
        };
        {
            fn whole(p: &Arc<Pic>) -> [View<'_>; 3] {
                [p.view(), p.field(0), p.field(1)]
            }
            let (old, new) = (self.refs[0].as_ref(), self.refs[1].as_ref());
            let mut refs = match h.kind {
                B => [old.or(new).map(whole), new.map(whole)],
                _ => [new.map(whole), None],
            };
            // The second field of an I or P frame is predicted from its first too.
            if let (Some((f, fh, _)), true) = (&second, h.kind != B) {
                let v = f.view();
                let r = refs[0].get_or_insert([v; 3]);
                r[fh.structure as usize] = v;
            }
            let (sx, sy) = seq.shifts();
            // (4:2:0: one pair of matrices for all three planes.)
            let quant = [self.quant[0], self.quant[(seq.chroma > 1) as usize]];
            let ctx = Ctx { h, mpeg1: seq.mpeg1, chroma: seq.chroma, sx, sy, across, quant: &quant, refs, t: tables() };
            let stride = pic.stride;
            // MPEG-1's slices may go on over several rows: those one after the other.
            let per = if seq.mpeg1 { rows } else { 1 };
            let mut work: Vec<Vec<(usize, &[u8])>> = vec![Vec::new(); rows.div_ceil(per)];
            for (code, body) in slices {
                // (Tall pictures have three more bits of the row first.)
                let more = !seq.mpeg1 && seq.height > 2800;
                let row = code as usize - 1 + if more { (body.first().map_or(0, |b| b >> 5) as usize) << 7 } else { 0 };
                if row < rows {
                    work[row / per].push((row, body));
                }
            }
            let [a, b, c] = &mut pic.d;
            let lines = [16 * per * stride[0], (16 >> sy) * per * stride[1]];
            type Part<'p> = Mutex<(&'p mut [u8], &'p mut [u8], &'p mut [u8])>;
            let parts: Vec<Part> = a.chunks_mut(lines[0]).zip(b.chunks_mut(lines[1])).zip(c.chunks_mut(lines[1])).map(|((a, b), c)| Mutex::new((a, b, c))).collect();
            super::pool::run(parts.len(), &|i| {
                let mut p = parts[i].lock().unwrap_or_else(|e| e.into_inner());
                let p = &mut *p;
                let mut out = Out { first: i * per, rows: per, d: [&mut *p.0, &mut *p.1, &mut *p.2], stride };
                for (row, body) in &work[i] {
                    let mut b = Bits::new(body);
                    if !seq.mpeg1 && seq.height > 2800 {
                        b.skip(3);
                    }
                    let mut s = Slice { c: &ctx, b, q: 0, dc: [0; 3], pmv: Default::default(), select: Default::default() };
                    // (A damaged slice: what came before the damage stays.)
                    let _ = s.run(&mut out, *row);
                }
            });
        }

        // A field waits for the other one.
        let (pic, h, time) = match (h.structure, second) {
            (3, _) => (pic, h, time),
            (_, None) => {
                self.field = Some((pic, h, time));
                return Ok(());
            }
            (s, Some((first, fh, t))) => {
                let mut whole = Pic::new(&seq, down);
                whole.weave(&first, 2 - s as usize);
                whole.weave(&pic, s as usize - 1);
                (whole, fh, t)
            }
        };
        let s = Shown { pic: Arc::new(pic), seq, time };
        if h.kind == B {
            out.push(self.shown(s));
            return Ok(());
        }
        self.refs.swap(0, 1);
        self.refs[1] = Some(s.pic.clone());
        if let Some(w) = self.waiting.replace(s) {
            out.push(self.shown(w));
        }
        Ok(())
    }
}

/// The visible part of a picture.
fn frame(seq: &Sequence, p: &Pic) -> Frame {
    let (sx, sy) = seq.shifts();
    let planes = (0..3)
        .map(|k| {
            let (w, h) = if k == 0 { (seq.width, seq.height) } else { (seq.width.div_ceil(1 << sx), seq.height.div_ceil(1 << sy)) };
            let mut data = Vec::with_capacity(w * h);
            for line in p.d[k].chunks_exact(p.stride[k]).take(h) {
                data.extend(line[..w].iter().map(|v| *v as u16));
            }
            Plane { data, stride: w, width: w, height: h }
        })
        .collect();
    Frame { planes, width: seq.width, height: seq.height, bit_depth: 8, sub_x: sx == 1, sub_y: sy == 1 }
}

/// A picture made `to` samples wide (a windowed sinc over three samples to
/// each side), so its pixels are square as everywhere else in the program.
fn widened(f: Frame, to: usize) -> Frame {
    if f.width == to {
        return f;
    }
    let sub = f.sub_x as usize;
    let planes = f
        .planes
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let w = if k == 0 { to } else { to.div_ceil(1 << sub) };
            let r = p.width as f64 / w as f64;
            let wide = r.max(1.0) * 3.0;
            let sinc = |x: f64| if x == 0.0 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
            // Colour samples sit on every second brightness sample, not between two (H.262 6.1.1.8).
            let shift = if k > 0 && sub == 1 { 0.25 } else { 0.5 };
            let taps = (wide * 2.0).ceil() as usize + 1;
            let weights: Vec<(usize, Vec<i32>)> = (0..w)
                .map(|x| {
                    let mid = (x as f64 + shift) * r - shift;
                    let first = (mid - wide).ceil();
                    let v: Vec<f64> = (0..taps).map(|i| (first + i as f64 - mid) / r.max(1.0)).map(|d| if d.abs() < 3.0 { sinc(d) * sinc(d / 3.0) } else { 0.0 }).collect();
                    let sum: f64 = v.iter().sum();
                    // (Taps past the edges are counted to the edge sample.)
                    let from = (first.max(0.0) as usize).min(p.width.saturating_sub(taps));
                    let mut o = vec![0i32; taps];
                    for (i, v) in v.iter().enumerate() {
                        let at = (first + i as f64).clamp(0.0, p.width as f64 - 1.0) as usize;
                        o[(at - from).min(taps - 1)] += (v / sum * 16384.0).round() as i32;
                    }
                    (from, o)
                })
                .collect();
            let mut data = vec![0u16; w * p.height];
            const ROWS: usize = 32;
            let parts: Vec<Mutex<&mut [u16]>> = data.chunks_mut(w * ROWS).map(Mutex::new).collect();
            super::pool::run(parts.len(), &|i| {
                let mut part = parts[i].lock().unwrap_or_else(|e| e.into_inner());
                for (y, line) in part.chunks_mut(w).enumerate() {
                    let src = &p.data[(i * ROWS + y) * p.stride..][..p.width];
                    for (o, (from, ws)) in line.iter_mut().zip(&weights) {
                        let s: i32 = src[*from..].iter().zip(ws).map(|(s, w)| *s as i32 * w).sum();
                        *o = ((s + 8192) >> 14).clamp(0, 255) as u16;
                    }
                }
            });
            drop(parts);
            Plane { data, stride: w, width: w, height: p.height }
        })
        .collect();
    Frame { planes, width: to, ..f }
}

/// The sequence header in `d` with its extensions, as containers keep it
/// (empty: none there).
pub fn sequence_bytes(d: &[u8]) -> Vec<u8> {
    let mut from = None;
    let mut at = next_start(d, 0);
    while let Some(i) = at {
        match (d[i + 3], from) {
            (SEQUENCE, None) => from = Some(i),
            (SEQUENCE | GROUP | PICTURE, Some(f)) => return d[f..i].to_vec(),
            _ => {}
        }
        at = next_start(d, i + 3);
    }
    from.map_or(Vec::new(), |f| d[f..].to_vec())
}

/// MPEG-2 video, frame by frame in display order. Same shape as the hardware
/// reader and the other decoders' sources: seek, then next frame.
pub struct Mpeg2Source {
    dmx: Box<dyn super::Demuxer>,
    stream: usize,
    head: Vec<u8>,
    dec: Mpeg2Decoder,
    ready: std::collections::VecDeque<(f64, Frame)>,
    eof: bool,
}

impl Mpeg2Source {
    pub fn open(path: &std::path::Path, stream: usize) -> R<Mpeg2Source> {
        let dmx = super::open(path).map_err(|e| e.to_string())?;
        let st = dmx.info().streams.get(stream).filter(|s| s.codec == super::Codec::Mpeg2).ok_or("not an MPEG-2 stream")?;
        let head = st.extradata.clone();
        Ok(Mpeg2Source { dmx, stream, dec: Mpeg2Decoder::new(&head), head, ready: Default::default(), eof: false })
    }

    /// Go to the key frame at or before `t` (decoding restarts there).
    pub fn seek(&mut self, t: f64) -> R<()> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.dec = Mpeg2Decoder { as_stored: self.dec.as_stored, ..Mpeg2Decoder::new(&self.head) };
        self.ready.clear();
        self.eof = false;
        Ok(())
    }

    /// Pictures as they are stored, not widened (for comparing decoders).
    pub fn as_stored(&mut self) {
        self.dec.as_stored = true;
    }

    /// The next frame and its time, None at the end.
    pub fn next(&mut self) -> R<Option<(f64, Frame)>> {
        loop {
            if let Some(f) = self.ready.pop_front() {
                return Ok(Some(f));
            }
            if self.eof {
                return Ok(None);
            }
            match self.dmx.next_packet().map_err(|e| e.to_string())? {
                Some(p) if p.stream == self.stream => self.ready.extend(self.dec.decode(&p.data, p.pts)?),
                Some(_) => {}
                None => {
                    self.ready.extend(self.dec.flush());
                    self.eof = true;
                }
            }
        }
    }
}
