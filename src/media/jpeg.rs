// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! JPEG decoder (ITU-T T.81 / JFIF), written from the specification:
//! baseline and extended sequential (Huffman) and progressive (spectral
//! selection and successive approximation), restart markers, greyscale and
//! YCbCr with any sampling factors, Adobe CMYK left out. Pixels come out as
//! 0xFFRRGGBB, or as a video frame's planes (`frame`, for Motion JPEG).

use super::av1_decode::{Frame, Plane};
use super::jpeg_enc::Spec;
use super::{err, Result};

pub struct Jpeg {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// Zigzag position -> place in a block kept by columns (the inverse
/// transform takes it that way round).
const ZIGZAG: [usize; 64] = [
    0, 8, 1, 2, 9, 16, 24, 17, 10, 3, 4, 11, 18, 25, 32, 40, 33, 26, 19, 12, 5, 6, 13, 20, 27, 34, 41, 48, 56, 49, 42, 35, 28, 21, 14, 7, 15, 22, 29, 36, 43, 50, 57, 58, 51, 44, 37, 30, 23, 31, 38, 45, 52, 59, 60, 53, 46, 39, 47, 54, 61, 62, 55, 63,
];

/// Codes up to this long are looked up at once.
const FAST: usize = 9;

#[derive(Clone)]
struct Huff {
    /// By the next `FAST` bits: code length << 8 | symbol (0: a longer code).
    fast: [u16; 1 << FAST],
    /// By length: the largest code (-1: none), the first code and its index.
    maxcode: [i32; 17],
    valptr: [i32; 17],
    mincode: [i32; 17],
    vals: Vec<u8>,
}

impl Huff {
    fn new(counts: &[u8; 16], vals: Vec<u8>) -> Huff {
        let mut h = Huff { fast: [0; 1 << FAST], maxcode: [-1; 17], valptr: [0; 17], mincode: [0; 17], vals };
        let mut code = 0i32;
        let mut k = 0i32;
        for l in 1..=16 {
            let n = counts[l - 1] as i32;
            if n > 0 {
                h.valptr[l] = k;
                h.mincode[l] = code;
                if l <= FAST {
                    for i in 0..n {
                        let Some(&v) = h.vals.get((k + i) as usize) else { break };
                        let from = ((code + i) as usize) << (FAST - l);
                        // (A damaged table can name more codes than there are.)
                        if let Some(t) = h.fast.get_mut(from..from + (1 << (FAST - l))) {
                            t.fill((l as u16) << 8 | v as u16);
                        }
                    }
                }
                code += n;
                k += n;
                h.maxcode[l] = code - 1;
            }
            code <<= 1;
        }
        h
    }

    /// The specification's example tables (K.3 to K.6): many cameras leave
    /// them out of Motion JPEG.
    fn standard(s: &Spec) -> Huff {
        Huff::new(&s.bits, s.vals.to_vec())
    }
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
    /// The next bits, from the top.
    acc: u64,
    n: u32,
    /// A marker or the end was reached: zeros are supplied from here, this many so far.
    zeros: u32,
    /// A code that is in no table (damaged data).
    bad: bool,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8], p: usize) -> Bits<'a> {
        Bits { d, p, acc: 0, n: 0, zeros: 0, bad: false }
    }

    /// At least 32 bits ready.
    #[inline]
    fn refill(&mut self) {
        if self.n >= 32 {
            return;
        }
        if let Some(b) = self.d.get(self.p..self.p + 4) {
            let w = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
            // No 0xFF among the four: taken as they are.
            if (!w).wrapping_sub(0x0101_0101) & w & 0x8080_8080 == 0 {
                self.acc |= (w as u64) << (32 - self.n);
                self.n += 32;
                self.p += 4;
                return;
            }
        }
        self.refill_slow();
    }

    #[cold]
    fn refill_slow(&mut self) {
        while self.n < 32 {
            let b = match self.d.get(self.p) {
                Some(0xFF) if self.d.get(self.p + 1) == Some(&0) => {
                    self.p += 2; // stuffed byte
                    0xFF
                }
                Some(&b) if b != 0xFF => {
                    self.p += 1;
                    b
                }
                _ => {
                    self.zeros += 8;
                    0
                }
            };
            self.acc |= (b as u64) << (56 - self.n);
            self.n += 8;
        }
    }

    /// Damaged, or read past the end.
    fn lost(&self) -> bool {
        self.bad || self.zeros > self.n
    }

    #[inline]
    fn bits(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        self.refill();
        let v = (self.acc >> (64 - k)) as u32;
        self.acc <<= k;
        self.n -= k;
        v
    }

    fn bit(&mut self) -> u32 {
        self.bits(1)
    }

    /// A value of `k` bits, sign-extended the JPEG way.
    #[inline]
    fn receive_extend(&mut self, k: u32) -> i32 {
        if k == 0 {
            return 0;
        }
        // (A category never goes past 16.)
        let k = k.min(16);
        let v = self.bits(k) as i32;
        if v < 1 << (k - 1) { v - (1 << k) + 1 } else { v }
    }

    /// The next symbol (0, and `bad`, for a code in no table).
    #[inline]
    fn decode(&mut self, h: &Huff) -> u8 {
        self.refill();
        let e = h.fast[(self.acc >> (64 - FAST)) as usize];
        if e != 0 {
            let l = (e >> 8) as u32;
            self.acc <<= l;
            self.n -= l;
            return e as u8;
        }
        let next = (self.acc >> 48) as i32;
        for l in 1..=16 {
            let code = next >> (16 - l);
            if code <= h.maxcode[l] {
                self.acc <<= l;
                self.n -= l as u32;
                if let Some(&v) = h.vals.get((h.valptr[l] + code - h.mincode[l]) as usize) {
                    return v;
                }
                break;
            }
        }
        self.bad = true;
        0
    }

    /// To just after the next restart marker; false when there is none left.
    fn restart(&mut self) -> bool {
        (self.acc, self.n, self.zeros, self.bad) = (0, 0, 0, false);
        while let Some(&[a, b]) = self.d.get(self.p..self.p + 2).and_then(|x| x.first_chunk::<2>()) {
            if a == 0xFF && (0xD0..=0xD7).contains(&b) {
                self.p += 2;
                return true;
            }
            if a == 0xFF && b != 0 && b != 0xFF {
                return false; // another marker: the scan is over
            }
            self.p += 1;
        }
        false
    }
}

struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    td: usize,
    ta: usize,
    /// Blocks across / down (whole MCUs).
    bw: usize,
    bh: usize,
    /// Its samples, `bw * 8` a row (grey where nothing was decoded).
    plane: Vec<u16>,
    /// Progressive: every block's coefficients, until the last scan.
    coefs: Vec<i32>,
    dc_pred: i32,
}

/// One pass of the inverse transform on eight lines at once, the equation's
/// even and odd halves (A.3.3).
#[inline(always)]
fn idct_pass(m: &[f32; 64]) -> [f32; 64] {
    // cos(k * pi / 16) / 2
    const C1: f32 = 0.490_392_64;
    const C2: f32 = 0.461_939_77;
    const C3: f32 = 0.415_734_8;
    const C4: f32 = 0.353_553_4;
    const C5: f32 = 0.277_785_12;
    const C6: f32 = 0.191_341_72;
    const C7: f32 = 0.097_545_16;
    let mut o = [0f32; 64];
    for i in 0..8 {
        let x = |k: usize| m[k * 8 + i];
        let (a0, a1) = ((x(0) + x(4)) * C4, (x(0) - x(4)) * C4);
        let (b0, b1) = (x(2) * C2 + x(6) * C6, x(2) * C6 - x(6) * C2);
        let e = [a0 + b0, a1 + b1, a1 - b1, a0 - b0];
        let d = [
            x(1) * C1 + x(3) * C3 + x(5) * C5 + x(7) * C7,
            x(1) * C3 - x(3) * C7 - x(5) * C1 - x(7) * C5,
            x(1) * C5 - x(3) * C1 + x(5) * C7 + x(7) * C3,
            x(1) * C7 - x(3) * C5 + x(5) * C3 - x(7) * C1,
        ];
        o[i] = e[0] + d[0];
        o[8 + i] = e[1] + d[1];
        o[16 + i] = e[2] + d[2];
        o[24 + i] = e[3] + d[3];
        o[32 + i] = e[3] - d[3];
        o[40 + i] = e[2] - d[2];
        o[48 + i] = e[1] - d[1];
        o[56 + i] = e[0] - d[0];
    }
    o
}

/// The samples of one block (its coefficients by columns), written to `out`,
/// `stride` samples a row.
fn idct_block(c: &[i32; 64], q: &[f32; 64], dc_only: bool, out: &mut [u16], stride: usize) {
    // Rounded to whole numbers by adding 1.5 * 2^23 (the low bits are then the number).
    let sample = |v: f32| ((v + 128.0).clamp(0.0, 255.0) + 12_582_912.0).to_bits() as u16;
    if dc_only {
        let v = sample(c[0] as f32 * q[0] / 8.0);
        for row in out.chunks_mut(stride).take(8) {
            row[..8].fill(v);
        }
        return;
    }
    let mut f = [0f32; 64];
    for i in 0..64 {
        f[i] = c[i] as f32 * q[i];
    }
    let a = idct_pass(&f);
    let mut t = [0f32; 64];
    for y in 0..8 {
        for x in 0..8 {
            t[y * 8 + x] = a[x * 8 + y];
        }
    }
    let b = idct_pass(&t);
    for (row, s) in out.chunks_mut(stride).zip(b.as_chunks::<8>().0) {
        let row: &mut [u16; 8] = (&mut row[..8]).try_into().unwrap();
        for x in 0..8 {
            row[x] = sample(s[x]);
        }
    }
}

/// The decoded components before colour conversion.
struct Decoded {
    w: usize,
    h: usize,
    /// Per component: sampling factors (h, v), its plane and the plane's stride.
    comps: Vec<(usize, usize, Vec<u16>, usize)>,
    hmax: usize,
    vmax: usize,
    rgb: bool,
    /// Where the picture ends in the data.
    end: usize,
}

impl Decoded {
    /// Component `k` at picture position (x, y).
    #[inline]
    fn at(&self, k: usize, x: usize, y: usize) -> u16 {
        let (ch, cv, pl, pw) = &self.comps[k];
        pl[(y * cv / self.vmax) * pw + x * ch / self.hmax]
    }

    /// As a video frame: full-range YCbCr, 4:2:0, 4:2:2 or 4:4:4 (rarer
    /// layouts and RGB become 4:4:4; grey gets empty colour planes).
    fn into_frame(mut self) -> Frame {
        let (w, h) = (self.w, self.h);
        let ratio = |c: &(usize, usize, Vec<u16>, usize)| (self.hmax as f32 / c.0 as f32, self.vmax as f32 / c.1 as f32);
        let r: Vec<(f32, f32)> = self.comps.iter().map(ratio).collect();
        let sub = if self.rgb || r[0] != (1.0, 1.0) || r.last() != r.get(1) {
            None
        } else {
            [(true, true), (true, false), (false, false)].into_iter().find(|s| r[1] == (1.0 + s.0 as u8 as f32, 1.0 + s.1 as u8 as f32))
        };
        if self.comps.len() == 1 {
            let (_, _, y, stride) = self.comps.remove(0);
            let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
            let grey = Plane { data: vec![128; cw * ch], stride: cw, width: cw, height: ch };
            return Frame { planes: vec![Plane { data: y, stride, width: w, height: h }, grey.clone(), grey], width: w, height: h, bit_depth: 8, sub_x: true, sub_y: true };
        }
        if let Some((sx, sy)) = sub {
            let (cw, ch) = (if sx { w.div_ceil(2) } else { w }, if sy { h.div_ceil(2) } else { h });
            let planes = self.comps.into_iter().enumerate().map(|(i, (_, _, data, stride))| if i == 0 { Plane { data, stride, width: w, height: h } } else { Plane { data, stride, width: cw, height: ch } }).collect();
            return Frame { planes, width: w, height: h, bit_depth: 8, sub_x: sx, sub_y: sy };
        }
        let mut p: [Vec<u16>; 3] = std::array::from_fn(|_| Vec::with_capacity(w * h));
        for y in 0..h {
            for x in 0..w {
                let mut s: [u16; 3] = std::array::from_fn(|k| self.at(k, x, y));
                if self.rgb {
                    let [r, g, b] = s.map(|v| v as f32);
                    let c8 = |v: f32| (v + 0.5).clamp(0.0, 255.0) as u16;
                    s = [c8(0.299 * r + 0.587 * g + 0.114 * b), c8(128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b), c8(128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b)];
                }
                for (p, s) in p.iter_mut().zip(s) {
                    p.push(s);
                }
            }
        }
        Frame { planes: p.into_iter().map(|data| Plane { data, stride: w, width: w, height: h }).collect(), width: w, height: h, bit_depth: 8, sub_x: false, sub_y: false }
    }
}

pub fn decode(d: &[u8]) -> Result<Jpeg> {
    let dd = decode_planes(d)?;
    let (w, h) = (dd.w, dd.h);
    let mut px = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let s = |k: usize| dd.at(k, x, y) as f32;
            let (r, g, b) = if dd.comps.len() == 1 {
                let v = s(0);
                (v, v, v)
            } else if dd.rgb {
                (s(0), s(1), s(2))
            } else {
                let (yy, cb, cr) = (s(0), s(1) - 128.0, s(2) - 128.0);
                (yy + 1.402 * cr, yy - 0.344136 * cb - 0.714136 * cr, yy + 1.772 * cb)
            };
            let c8 = |v: f32| v.round().clamp(0.0, 255.0) as u32;
            px[y * w + x] = 0xFF00_0000 | c8(r) << 16 | c8(g) << 8 | c8(b);
        }
    }
    Ok(Jpeg { w, h, px })
}

/// A JPEG as a video frame, and where it ends in the data.
pub fn frame(d: &[u8]) -> Result<(Frame, usize)> {
    let dd = decode_planes(d)?;
    let end = dd.end;
    Ok((dd.into_frame(), end))
}

fn decode_planes(d: &[u8]) -> Result<Decoded> {
    if d.get(..2) != Some(&[0xFF, 0xD8]) {
        return err("not a JPEG file");
    }
    let mut p = 2;
    let mut qt = [[1f32; 64]; 4];
    let (dcl, dcc, acl, acc) = (Huff::standard(&super::jpeg_enc::DC_LUMA), Huff::standard(&super::jpeg_enc::DC_CHROMA), Huff::standard(&super::jpeg_enc::AC_LUMA), Huff::standard(&super::jpeg_enc::AC_CHROMA));
    let mut dc = [dcl.clone(), dcc.clone(), dcl, dcc];
    let mut ac = [acl.clone(), acc.clone(), acl, acc];
    let mut comps: Vec<Comp> = Vec::new();
    let (mut w, mut h) = (0usize, 0usize);
    let mut progressive = false;
    let mut restart = 0usize;
    let (mut hmax, mut vmax) = (1usize, 1usize);
    let (mut mcux, mut mcuy) = (0usize, 0usize);
    let mut rgb = false;
    let mut scans = 0;
    loop {
        // Next marker.
        while p < d.len() && d[p] != 0xFF {
            p += 1;
        }
        while p < d.len() && d[p] == 0xFF {
            p += 1;
        }
        if p >= d.len() {
            break;
        }
        let m = d[p];
        p += 1;
        if m == 0xD9 {
            break;
        }
        if m == 0xD8 && scans > 0 {
            p -= 2; // the next picture, this one's end left out
            break;
        }
        if (0xD0..=0xD8).contains(&m) || m <= 0x01 {
            continue;
        }
        let Some(l) = d.get(p..p + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) else { break };
        let Some(seg) = d.get(p + 2..p + l) else {
            if scans > 0 {
                break; // (junk after the picture)
            }
            return err("JPEG: cut short");
        };
        match m {
            0xDB => {
                let mut i = 0;
                while i < seg.len() {
                    let (pq, tq) = (seg[i] >> 4, (seg[i] & 15) as usize & 3);
                    i += 1;
                    for k in 0..64 {
                        let v = if pq == 0 {
                            seg.get(i + k).copied().unwrap_or(1) as u16
                        } else {
                            u16::from_be_bytes([seg.get(i + 2 * k).copied().unwrap_or(0), seg.get(i + 2 * k + 1).copied().unwrap_or(1)])
                        };
                        qt[tq][ZIGZAG[k]] = v as f32;
                    }
                    i += if pq == 0 { 64 } else { 128 };
                }
            }
            0xC4 => {
                let mut i = 0;
                while i + 17 <= seg.len() {
                    let (tc, th) = (seg[i] >> 4, (seg[i] & 15) as usize & 3);
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&seg[i + 1..i + 17]);
                    let n: usize = counts.iter().map(|c| *c as usize).sum();
                    let vals = seg.get(i + 17..i + 17 + n).unwrap_or(&[]).to_vec();
                    let t = Huff::new(&counts, vals);
                    if tc == 0 {
                        dc[th] = t;
                    } else {
                        ac[th] = t;
                    }
                    i += 17 + n;
                }
            }
            0xC0..=0xC2 => {
                if !comps.is_empty() {
                    return err("JPEG: more than one picture in one");
                }
                progressive = m == 0xC2;
                if seg.len() < 6 || seg[0] != 8 {
                    return err("JPEG: only 8-bit samples");
                }
                h = u16::from_be_bytes([seg[1], seg[2]]) as usize;
                w = u16::from_be_bytes([seg[3], seg[4]]) as usize;
                let n = seg[5] as usize;
                if w == 0 || h == 0 || w * h > 100_000_000 || !(n == 1 || n == 3) {
                    return err("JPEG: unsupported size or colour layout");
                }
                let part = |k: usize| seg.get(6 + 3 * k..9 + 3 * k).unwrap_or(&[1, 0x11, 0]);
                let factors: Vec<(usize, usize)> = (0..n).map(|k| (((part(k)[1] >> 4) as usize).clamp(1, 4), ((part(k)[1] & 15) as usize).clamp(1, 4))).collect();
                hmax = factors.iter().map(|c| c.0).max().unwrap_or(1);
                vmax = factors.iter().map(|c| c.1).max().unwrap_or(1);
                mcux = w.div_ceil(8 * hmax);
                mcuy = h.div_ceil(8 * vmax);
                for (k, &(ch, cv)) in factors.iter().enumerate() {
                    let (bw, bh) = (mcux * ch, mcuy * cv);
                    comps.push(Comp {
                        id: part(k)[0],
                        h: ch,
                        v: cv,
                        tq: (part(k)[2] & 3) as usize,
                        td: 0,
                        ta: 0,
                        bw,
                        bh,
                        plane: vec![128; bw * bh * 64],
                        coefs: if progressive { vec![0; bw * bh * 64] } else { Vec::new() },
                        dc_pred: 0,
                    });
                }
                rgb |= n == 3 && comps.iter().map(|c| c.id).eq(*b"RGB");
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return err("JPEG: lossless / arithmetic-coded files are not supported"),
            0xDD => restart = seg.get(..2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize),
            0xEE if seg.len() >= 12 && &seg[..5] == b"Adobe" => rgb = seg[11] == 0,
            0xDA => {
                let ns = seg.first().copied().unwrap_or(0) as usize;
                if ns == 0 || seg.len() < 4 + 2 * ns || comps.is_empty() {
                    return err("JPEG: damaged scan header");
                }
                let mut sc: Vec<usize> = Vec::new();
                for k in 0..ns {
                    let (cid, t) = (seg[1 + 2 * k], seg[2 + 2 * k]);
                    if let Some(ci) = comps.iter().position(|c| c.id == cid) {
                        comps[ci].td = (t >> 4) as usize & 3;
                        comps[ci].ta = (t & 15) as usize & 3;
                        sc.push(ci);
                    }
                }
                let o = 1 + 2 * ns;
                let (ss, se, ah, al) = (seg[o] as usize, seg[o + 1] as usize, (seg[o + 2] >> 4) as u32, (seg[o + 2] & 15) as u32);
                p += l;
                let mut b = Bits::new(d, p);
                scan(&mut b, &mut comps, &sc, (&dc, &ac, &qt), progressive, (ss, se.min(63), ah, al), restart, (mcux, mcuy), (w, h));
                scans += 1;
                // On to the marker after the scan's data.
                p = b.p;
                while p + 1 < d.len() && !(d[p] == 0xFF && !matches!(d[p + 1], 0 | 0xFF | 0xD0..=0xD7)) {
                    p += 1;
                }
                continue;
            }
            _ => {}
        }
        p += l;
    }
    if comps.is_empty() || scans == 0 {
        return err("JPEG: no image");
    }
    if progressive {
        for c in &mut comps {
            let stride = c.bw * 8;
            for (i, b) in c.coefs.as_chunks::<64>().0.iter().enumerate() {
                idct_block(b, &qt[c.tq], false, &mut c.plane[(i / c.bw) * 8 * stride + (i % c.bw) * 8..], stride);
            }
        }
    }
    Ok(Decoded { w, h, comps: comps.into_iter().map(|c| (c.h, c.v, c.plane, c.bw * 8)).collect(), hmax, vmax, rgb, end: p.min(d.len()) })
}

type Tables<'a> = (&'a [Huff; 4], &'a [Huff; 4], &'a [[f32; 64]; 4]);

/// One scan: the blocks of `sc` (interleaved when more than one, else in
/// the component's own order), sequential (its samples made at once) or one
/// progressive pass. Damaged data: on at the next restart marker, or the rest
/// stays as it was.
#[allow(clippy::too_many_arguments)]
fn scan(b: &mut Bits, comps: &mut [Comp], sc: &[usize], (dc, ac, qt): Tables, progressive: bool, pass: (usize, usize, u32, u32), restart: usize, mcus: (usize, usize), size: (usize, usize)) {
    let (ss, se, ah, al) = pass;
    for &ci in sc {
        comps[ci].dc_pred = 0;
    }
    let mut eobrun = 0u32;
    let mut todo = restart;
    // Blocks to visit: interleaved MCUs, or one component's blocks covering the picture.
    let single = sc.len() == 1;
    // Non-interleaved: only the blocks covering this component's part of the picture.
    let (hmax, vmax) = (comps.iter().map(|c| c.h).max().unwrap_or(1), comps.iter().map(|c| c.v).max().unwrap_or(1));
    let (across, down) = match sc {
        [] => return,
        [c] => ((size.0 * comps[*c].h).div_ceil(hmax).div_ceil(8), (size.1 * comps[*c].v).div_ceil(vmax).div_ceil(8)),
        _ => mcus,
    };
    // An MCU's blocks: component, and place within the MCU.
    let mut blocks: Vec<(usize, usize, usize)> = Vec::new();
    for &ci in sc {
        let (ch, cv) = if single { (1, 1) } else { (comps[ci].h, comps[ci].v) };
        blocks.extend((0..cv).flat_map(|y| (0..ch).map(move |x| (ci, x, y))));
    }
    let mut lost = false;
    for u in 0..across * down {
        if restart > 0 {
            if todo == 0 {
                if !b.restart() {
                    return;
                }
                for &ci in sc {
                    comps[ci].dc_pred = 0;
                }
                eobrun = 0;
                todo = restart;
                lost = false;
            }
            todo -= 1;
        }
        lost |= b.lost();
        if lost {
            if restart > 0 {
                continue;
            }
            return;
        }
        let (mx, my) = (u % across, u / across);
        for &(ci, xx, yy) in &blocks {
            let c = &mut comps[ci];
            let (bx, by) = if single { (mx, my) } else { (mx * c.h + xx, my * c.v + yy) };
            let (td, ta) = (c.td, c.ta);
            if bx >= c.bw || by >= c.bh {
                continue;
            }
            if !progressive {
                // Sequential: DC then AC.
                let t = b.decode(&dc[td]) as u32;
                c.dc_pred = c.dc_pred.wrapping_add(b.receive_extend(t));
                let mut blk = [0i32; 64];
                blk[0] = c.dc_pred;
                let mut dc_only = true;
                let mut k = 1;
                while k < 64 {
                    let rs = b.decode(&ac[ta]);
                    let (r, s) = ((rs >> 4) as usize, (rs & 15) as u32);
                    if s == 0 {
                        if r == 15 {
                            k += 16;
                            continue;
                        }
                        break;
                    }
                    k += r;
                    if k > 63 {
                        break;
                    }
                    blk[ZIGZAG[k]] = b.receive_extend(s);
                    dc_only = false;
                    k += 1;
                }
                let stride = c.bw * 8;
                idct_block(&blk, &qt[c.tq], dc_only, &mut c.plane[by * 8 * stride + bx * 8..], stride);
                continue;
            }
            let off = (by * c.bw + bx) * 64;
            if ss == 0 {
                // DC pass.
                if ah == 0 {
                    let t = b.decode(&dc[td]) as u32;
                    let diff = b.receive_extend(t);
                    c.dc_pred = c.dc_pred.wrapping_add(diff);
                    let v = c.dc_pred;
                    c.coefs[off] = v << al;
                } else if b.bit() == 1 {
                    c.coefs[off] |= 1 << al;
                }
                continue;
            }
            let blk = &mut c.coefs[off..off + 64];
            if ah == 0 {
                // AC first pass.
                if eobrun > 0 {
                    eobrun -= 1;
                    continue;
                }
                let mut k = ss;
                while k <= se {
                    let rs = b.decode(&ac[ta]);
                    let (r, s) = ((rs >> 4) as u32, (rs & 15) as u32);
                    if s == 0 {
                        if r < 15 {
                            eobrun = (1 << r) - 1;
                            if r > 0 {
                                eobrun += b.bits(r);
                            }
                            break;
                        }
                        k += 16;
                        continue;
                    }
                    k += r as usize;
                    if k > 63 {
                        break;
                    }
                    blk[ZIGZAG[k]] = b.receive_extend(s).wrapping_mul(1 << al);
                    k += 1;
                }
            } else {
                // AC refinement.
                let p1 = 1i32 << al;
                let m1 = -1i32 << al;
                let mut k = ss;
                if eobrun == 0 {
                    while k <= se {
                        let rs = b.decode(&ac[ta]);
                        let (mut r, s) = ((rs >> 4) as i32, (rs & 15) as u32);
                        let mut val = 0;
                        if s == 0 {
                            if r < 15 {
                                eobrun = (1 << r) as u32;
                                if r > 0 {
                                    eobrun += b.bits(r as u32);
                                }
                                break;
                            }
                        } else {
                            val = if b.bit() == 1 { p1 } else { m1 };
                        }
                        while k <= se {
                            let z = ZIGZAG[k];
                            if blk[z] != 0 {
                                if b.bit() == 1 && (blk[z] & p1) == 0 {
                                    blk[z] = blk[z].wrapping_add(if blk[z] >= 0 { p1 } else { m1 });
                                }
                            } else {
                                if r == 0 {
                                    if val != 0 {
                                        blk[z] = val;
                                    }
                                    k += 1;
                                    break;
                                }
                                r -= 1;
                            }
                            k += 1;
                        }
                    }
                }
                if eobrun > 0 {
                    while k <= se {
                        let z = ZIGZAG[k];
                        if blk[z] != 0 && b.bit() == 1 && (blk[z] & p1) == 0 {
                            blk[z] = blk[z].wrapping_add(if blk[z] >= 0 { p1 } else { m1 });
                        }
                        k += 1;
                    }
                    eobrun -= 1;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// A grey picture of one block with no Huffman tables of its own (cameras
    /// leave the standard ones out): every sample 128 + 72.
    #[test]
    fn standard_tables_and_grey() {
        let mut d = vec![0xFF, 0xD8, 0xFF, 0xDB, 0, 67, 0];
        d.extend([8; 64]);
        d.extend([0xFF, 0xC0, 0, 11, 8, 0, 8, 0, 8, 1, 1, 0x11, 0]);
        // Category 7 (11110), 72 (1001000), end of block (1010).
        d.extend([0xFF, 0xDA, 0, 8, 1, 1, 0, 0, 63, 0, 0xF4, 0x8A, 0xFF, 0xD9, 9, 9]);
        let (f, end) = super::frame(&d).unwrap();
        assert_eq!((f.width, f.height, f.planes.len(), end), (8, 8, 3, d.len() - 2));
        assert!(f.planes[0].data.iter().all(|v| *v == 200) && f.planes[1].data.iter().all(|v| *v == 128));
        assert_eq!(super::decode(&d).unwrap().px, [0xFFC8_C8C8; 64]);
        // Cut short anywhere: an error or grey, never a crash.
        for n in 0..d.len() {
            let _ = super::frame(&d[..n]);
        }
    }

    /// Close to ffmpeg when TIEPHOID_JPEG_REF=<folder> holds <name>.jpg and <name>.rgba pairs.
    #[test]
    fn matches_reference_decoder() {
        let Ok(dir) = std::env::var("TIEPHOID_JPEG_REF") else { return };
        let mut n = 0;
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "jpg") {
                continue;
            }
            let img = super::decode(&std::fs::read(&p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let r = std::fs::read(p.with_extension("rgba")).unwrap();
            let (mut se, mut maxd) = (0f64, 0i32);
            for (i, px) in img.px.iter().enumerate() {
                for (k, sh) in [16u32, 8, 0].iter().enumerate() {
                    let d = ((px >> sh) & 255) as i32 - r[i * 4 + k] as i32;
                    se += (d * d) as f64;
                    maxd = maxd.max(d.abs());
                }
            }
            let psnr = 10.0 * (255.0f64 * 255.0 / (se / (img.px.len() * 3) as f64).max(1e-9)).log10();
            eprintln!("{}: {}x{}, PSNR {psnr:.1} dB against the reference, largest difference {maxd}", p.display(), img.w, img.h);
            assert!(psnr > 35.0);
            n += 1;
        }
        assert!(n > 0);
    }
}

#[cfg(test)]
mod repro {
    #[test]
    fn decode_file_from_env() {
        let Ok(p) = std::env::var("TIEPHOID_JPEG_ONE") else { return };
        let _ = super::decode(&std::fs::read(p).unwrap());
    }
}
