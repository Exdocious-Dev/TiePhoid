// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! JPEG encoder (ITU-T T.81 baseline sequential, Huffman), written from the
//! specification: YCbCr 4:2:0 in, a JFIF file out. Used for proxy frames
//! (every frame stands alone, so scrubbing never waits for a key frame).
//! Quantisation and Huffman tables are the standard's examples (Annex K).

/// Table K.1: luminance quantisation, row by row.
const Q_LUMA: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, //
    12, 12, 14, 19, 26, 58, 60, 55, //
    14, 13, 16, 24, 40, 57, 69, 56, //
    14, 17, 22, 29, 51, 87, 80, 62, //
    18, 22, 37, 56, 68, 109, 103, 77, //
    24, 35, 55, 64, 81, 104, 113, 92, //
    49, 64, 78, 87, 103, 121, 120, 101, //
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// Table K.2: chrominance quantisation, row by row.
const Q_CHROMA: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, //
    18, 21, 26, 66, 99, 99, 99, 99, //
    24, 26, 56, 99, 99, 99, 99, 99, //
    47, 66, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99,
];

/// Zig-zag order (Figure A.6): raster position of each coefficient in turn.
const ZIGZAG: [usize; 64] = {
    let mut t = [0usize; 64];
    let (mut k, mut d) = (0, 0);
    while d < 15 {
        let mut s = 0;
        while s < 8 {
            let row: i32 = if d % 2 == 0 { d - s } else { s };
            let col = d - row;
            if row >= 0 && row < 8 && col >= 0 && col < 8 {
                t[k] = (row * 8 + col) as usize;
                k += 1;
            }
            s += 1;
        }
        d += 1;
    }
    t
};

/// Huffman table specification: BITS (codes of each length 1..16) and HUFFVAL.
pub(super) struct Spec {
    pub(super) bits: [u8; 16],
    pub(super) vals: &'static [u8],
}

/// Table K.3: luminance DC.
pub(super) const DC_LUMA: Spec = Spec { bits: [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0], vals: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] };
/// Table K.4: chrominance DC.
pub(super) const DC_CHROMA: Spec = Spec { bits: [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0], vals: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] };
/// Table K.5: luminance AC.
pub(super) const AC_LUMA: Spec = Spec {
    bits: [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d],
    vals: &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42, 0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27,
        0x28, 0x29, 0x2a, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86,
        0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6,
        0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ],
};
/// Table K.6: chrominance AC.
pub(super) const AC_CHROMA: Spec = Spec {
    bits: [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 0x77],
    vals: &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xa1, 0xb1, 0xc1, 0x09, 0x23, 0x33, 0x52, 0xf0, 0x15, 0x62, 0x72, 0xd1, 0x0a, 0x16, 0x24, 0x34, 0xe1, 0x25, 0xf1, 0x17, 0x18, 0x19, 0x1a,
        0x26, 0x27, 0x28, 0x29, 0x2a, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x82, 0x83, 0x84,
        0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4,
        0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
    ],
};

/// Code and length for each symbol (Annex C: code sizes in order, codes counting up).
fn codes(sp: &Spec) -> [(u16, u8); 256] {
    let mut out = [(0u16, 0u8); 256];
    let (mut code, mut k) = (0u16, 0usize);
    for (li, &n) in sp.bits.iter().enumerate() {
        for _ in 0..n {
            out[sp.vals[k] as usize] = (code, li as u8 + 1);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    out
}

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, code: u32, len: u8) {
        self.acc = (self.acc << len) | (code & ((1 << len) - 1));
        self.n += len as u32;
        while self.n >= 8 {
            let b = (self.acc >> (self.n - 8)) as u8;
            self.out.push(b);
            // A 0xFF byte in entropy-coded data is followed by a stuffed 0 (F.1.2.3).
            if b == 0xFF {
                self.out.push(0);
            }
            self.n -= 8;
        }
        self.acc &= (1 << self.n) - 1;
    }
    fn flush(&mut self) {
        if self.n > 0 {
            let pad = 8 - self.n as u8;
            self.put((1 << pad) - 1, pad);
        }
    }
}

/// Forward DCT of one 8x8 block (A.3.3), level-shifted samples in, raster order out.
fn fdct(b: &[f32; 64]) -> [f32; 64] {
    static COS: std::sync::OnceLock<[[f32; 8]; 8]> = std::sync::OnceLock::new();
    let c = COS.get_or_init(|| {
        let mut c = [[0f32; 8]; 8];
        for (u, row) in c.iter_mut().enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                let cu = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                *v = 0.5 * cu * (((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI) / 16.0).cos();
            }
        }
        c
    });
    let mut tmp = [0f32; 64];
    for y in 0..8 {
        for u in 0..8 {
            tmp[y * 8 + u] = (0..8).map(|x| c[u][x] * b[y * 8 + x]).sum();
        }
    }
    let mut out = [0f32; 64];
    for v in 0..8 {
        for u in 0..8 {
            out[v * 8 + u] = (0..8).map(|y| c[v][y] * tmp[y * 8 + u]).sum();
        }
    }
    out
}

/// Number of bits of a coefficient's magnitude, and its bits (F.1.2.1).
fn category(v: i32) -> (u8, u32) {
    let a = v.unsigned_abs();
    let s = 32 - a.leading_zeros();
    let bits = if v < 0 { (v - 1) as u32 } else { v as u32 };
    (s as u8, bits & ((1u32 << s) - 1))
}

/// Encodes an I420 picture (`y` w x h, `u` / `v` (w+1)/2 x (h+1)/2) at
/// `quality` 1..=100 (the usual scaling of the Annex K tables).
pub fn encode_i420(y: &[u8], u: &[u8], v: &[u8], w: usize, h: usize, quality: u8) -> Vec<u8> {
    let q = quality.clamp(1, 100) as u32;
    let scale = if q < 50 { 5000 / q } else { 200 - 2 * q };
    let qt = |base: &[u8; 64]| -> [u8; 64] { std::array::from_fn(|i| ((base[i] as u32 * scale + 50) / 100).clamp(1, 255) as u8) };
    let (ql, qc) = (qt(&Q_LUMA), qt(&Q_CHROMA));
    let mut o: Vec<u8> = Vec::with_capacity(w * h / 4);
    // SOI, APP0 (JFIF 1.01, no thumbnail).
    o.extend_from_slice(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0]);
    // DQT: both tables, in zig-zag order.
    for (id, t) in [(0u8, &ql), (1, &qc)] {
        o.extend_from_slice(&[0xFF, 0xDB, 0, 67, id]);
        o.extend(ZIGZAG.iter().map(|&p| t[p]));
    }
    // SOF0: 8-bit, three components, Y 2x2, Cb and Cr 1x1.
    o.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8, (h >> 8) as u8, h as u8, (w >> 8) as u8, w as u8, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    // DHT: the four Annex K tables.
    for (class_id, sp) in [(0x00u8, &DC_LUMA), (0x10, &AC_LUMA), (0x01, &DC_CHROMA), (0x11, &AC_CHROMA)] {
        let len = 2 + 1 + 16 + sp.vals.len();
        o.extend_from_slice(&[0xFF, 0xC4, (len >> 8) as u8, len as u8, class_id]);
        o.extend_from_slice(&sp.bits);
        o.extend_from_slice(sp.vals);
    }
    // SOS: all three components, full spectral range.
    o.extend_from_slice(&[0xFF, 0xDA, 0, 12, 3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]);
    let (dcl, acl, dcc, acc) = (codes(&DC_LUMA), codes(&AC_LUMA), codes(&DC_CHROMA), codes(&AC_CHROMA));
    let mut bits = Bits { out: o, acc: 0, n: 0 };
    let mut pred = [0i32; 3];
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut block = |bits: &mut Bits, plane: &[u8], pw: usize, ph: usize, bx: usize, by: usize, comp: usize| {
        let mut s = [0f32; 64];
        for yy in 0..8 {
            let sy = (by + yy).min(ph - 1);
            for xx in 0..8 {
                let sx = (bx + xx).min(pw - 1);
                s[yy * 8 + xx] = plane[sy * pw + sx] as f32 - 128.0;
            }
        }
        let d = fdct(&s);
        let (qtab, dc, ac) = if comp == 0 { (&ql, &dcl, &acl) } else { (&qc, &dcc, &acc) };
        let coef: [i32; 64] = std::array::from_fn(|k| {
            let p = ZIGZAG[k];
            (d[p] / qtab[p] as f32).round() as i32
        });
        let diff = coef[0] - pred[comp];
        pred[comp] = coef[0];
        let (cat, b) = category(diff);
        let (c, l) = dc[cat as usize];
        bits.put(c as u32, l);
        if cat > 0 {
            bits.put(b, cat);
        }
        let mut run = 0;
        for &cv in &coef[1..] {
            if cv == 0 {
                run += 1;
                continue;
            }
            while run > 15 {
                let (c, l) = ac[0xF0];
                bits.put(c as u32, l);
                run -= 16;
            }
            let (cat, b) = category(cv);
            let (c, l) = ac[(run << 4) | cat as usize];
            bits.put(c as u32, l);
            bits.put(b, cat);
            run = 0;
        }
        if run > 0 {
            let (c, l) = ac[0x00];
            bits.put(c as u32, l);
        }
    };
    for my in (0..h).step_by(16) {
        for mx in (0..w).step_by(16) {
            for (dx, dy) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                block(&mut bits, y, w, h, mx + dx, my + dy, 0);
            }
            block(&mut bits, u, cw, ch, mx / 2, my / 2, 1);
            block(&mut bits, v, cw, ch, mx / 2, my / 2, 2);
        }
    }
    bits.flush();
    let mut o = bits.out;
    o.extend_from_slice(&[0xFF, 0xD9]);
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every symbol a baseline encoder can need is in the AC tables, and the
    /// code lengths fit (no code all ones).
    #[test]
    fn tables_are_complete() {
        for sp in [&AC_LUMA, &AC_CHROMA] {
            assert_eq!(sp.bits.iter().map(|&b| b as usize).sum::<usize>(), sp.vals.len());
            let mut need: Vec<u8> = vec![0x00, 0xF0];
            for run in 0..16u8 {
                for size in 1..=10u8 {
                    need.push(run << 4 | size);
                }
            }
            for s in need {
                assert!(sp.vals.contains(&s), "symbol {s:02X}");
            }
        }
    }

    /// Our encoder, then our decoder: the picture comes back close.
    #[test]
    fn encodes_what_the_decoder_reads_back() {
        let (w, h) = (70usize, 38usize);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let y: Vec<u8> = (0..w * h).map(|i| ((i % w) * 3 + (i / w) * 2) as u8).collect();
        let u: Vec<u8> = (0..cw * ch).map(|i| (100 + (i % cw)) as u8).collect();
        let v: Vec<u8> = (0..cw * ch).map(|i| (150 - (i / cw)) as u8).collect();
        let jpg = encode_i420(&y, &u, &v, w, h, 90);
        let d = crate::media::jpeg::decode(&jpg).expect("our decoder reads it");
        assert_eq!((d.w, d.h), (w, h));
        // Compare brightness (Y from the decoded RGB, full-range BT.601).
        let mut err = 0f64;
        for i in 0..w * h {
            let p = d.px[i];
            let (r, g, b) = (((p >> 16) & 255) as f64, ((p >> 8) & 255) as f64, (p & 255) as f64);
            let yy = 0.299 * r + 0.587 * g + 0.114 * b;
            err += (yy - y[i] as f64).abs();
        }
        assert!(err / ((w * h) as f64) < 3.0, "mean error {}", err / ((w * h) as f64));
    }
}
