// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! JPEG decoder (ITU-T T.81 / JFIF), written from the specification:
//! baseline and extended sequential (Huffman) and progressive (spectral
//! selection and successive approximation), restart markers, greyscale and
//! YCbCr with any sampling factors, Adobe CMYK left out. Pixels come out as
//! 0xFFRRGGBB.

use super::{err, Result};

pub struct Jpeg {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Default)]
struct Huff {
    /// (code length, code) -> symbol, as a lookup by length: max code of each length and the first index.
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    vals: Vec<u8>,
}

impl Huff {
    fn new(counts: &[u8; 16], vals: Vec<u8>) -> Huff {
        let mut h = Huff { vals, ..Default::default() };
        let mut code = 0i32;
        let mut k = 0i32;
        for l in 1..=16 {
            let n = counts[l - 1] as i32;
            if n > 0 {
                h.valptr[l] = k;
                h.mincode[l] = code;
                code += n;
                k += n;
                h.maxcode[l] = code - 1;
            } else {
                h.maxcode[l] = -1;
            }
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        h
    }
}

struct Bits<'a> {
    d: &'a [u8],
    p: usize,
    acc: u32,
    n: u32,
    /// A marker was hit: zeros are supplied from here.
    marker: bool,
}

impl<'a> Bits<'a> {
    fn bit(&mut self) -> u32 {
        if self.n == 0 {
            let mut b = 0u32;
            if !self.marker && self.p < self.d.len() {
                b = self.d[self.p] as u32;
                if b == 0xFF {
                    let nx = self.d.get(self.p + 1).copied().unwrap_or(0);
                    if nx == 0 {
                        self.p += 2; // stuffed byte
                    } else {
                        self.marker = true;
                        b = 0;
                    }
                } else {
                    self.p += 1;
                }
            }
            self.acc = b;
            self.n = 8;
        }
        self.n -= 1;
        (self.acc >> self.n) & 1
    }
    fn bits(&mut self, k: u32) -> u32 {
        let mut v = 0;
        for _ in 0..k {
            v = (v << 1) | self.bit();
        }
        v
    }
    /// A value of `k` bits, sign-extended the JPEG way.
    fn receive_extend(&mut self, k: u32) -> i32 {
        if k == 0 {
            return 0;
        }
        let v = self.bits(k) as i32;
        if v < 1 << (k - 1) { v - (1 << k) + 1 } else { v }
    }
    fn decode(&mut self, h: &Huff) -> Option<u8> {
        let mut code = self.bit() as i32;
        let mut l = 1;
        while l <= 16 && code > h.maxcode[l] {
            code = (code << 1) | self.bit() as i32;
            l += 1;
        }
        if l > 16 {
            return None;
        }
        h.vals.get((h.valptr[l] + code - h.mincode[l]) as usize).copied()
    }
    /// After a restart marker: byte-align and step past it.
    fn restart(&mut self) {
        self.n = 0;
        self.marker = false;
        while self.p + 1 < self.d.len() && !(self.d[self.p] == 0xFF && (0xD0..=0xD7).contains(&self.d[self.p + 1])) {
            self.p += 1;
        }
        if self.p + 1 < self.d.len() {
            self.p += 2;
        }
    }
}

#[derive(Clone, Default)]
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
    coefs: Vec<i32>,
    dc_pred: i32,
}

fn idct_block(c: &[i32], q: &[u16; 64], out: &mut [u8; 64]) {
    // Separable float IDCT (straightforward, exact enough for 8-bit output).
    static COS: std::sync::OnceLock<[[f32; 8]; 8]> = std::sync::OnceLock::new();
    let cos = COS.get_or_init(|| {
        let mut t = [[0f32; 8]; 8];
        for (x, row) in t.iter_mut().enumerate() {
            for (u, v) in row.iter_mut().enumerate() {
                let cu = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
                *v = cu * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos() / 2.0;
            }
        }
        t
    });
    let mut f = [0f32; 64];
    for i in 0..64 {
        f[i] = (c[i] * q[i] as i32) as f32;
    }
    let mut tmp = [0f32; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut s = 0.0;
            for u in 0..8 {
                s += cos[x][u] * f[y * 8 + u];
            }
            tmp[y * 8 + x] = s;
        }
    }
    for x in 0..8 {
        for y in 0..8 {
            let mut s = 0.0;
            for v in 0..8 {
                s += cos[y][v] * tmp[v * 8 + x];
            }
            out[y * 8 + x] = (s + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// The decoded components before colour conversion.
struct Decoded {
    w: usize,
    h: usize,
    /// Per component: sampling factors (h, v), its plane and the plane's stride.
    comps: Vec<(usize, usize, Vec<u8>, usize)>,
    hmax: usize,
    vmax: usize,
    adobe_rgb: bool,
}

pub fn decode(d: &[u8]) -> Result<Jpeg> {
    let dd = decode_planes(d)?;
    let (w, h, hmax, vmax, adobe_rgb) = (dd.w, dd.h, dd.hmax, dd.vmax, dd.adobe_rgb);
    let mut px = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let s = |k: usize| -> f32 {
                let (ch, cv, pl, pw) = &dd.comps[k];
                pl[(y * cv / vmax) * pw + x * ch / hmax] as f32
            };
            let (r, g, b) = if dd.comps.len() == 1 {
                let v = s(0);
                (v, v, v)
            } else if adobe_rgb {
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

/// A YCbCr 4:2:0 JPEG (as Tiephoid's proxies are) as its planes, without
/// colour conversion: (width, height, [Y, Cb, Cr] each with its stride).
/// None for other layouts.
pub fn decode_420(d: &[u8]) -> Result<(usize, usize, Vec<(Vec<u8>, usize)>)> {
    let dd = decode_planes(d)?;
    let ok = dd.comps.len() == 3 && !dd.adobe_rgb && (dd.comps[0].0, dd.comps[0].1) == (2, 2) && dd.comps[1..].iter().all(|c| (c.0, c.1) == (1, 1));
    if !ok {
        return err("JPEG: not YCbCr 4:2:0");
    }
    Ok((dd.w, dd.h, dd.comps.into_iter().map(|(_, _, pl, pw)| (pl, pw)).collect()))
}

fn decode_planes(d: &[u8]) -> Result<Decoded> {
    if d.get(..2) != Some(&[0xFF, 0xD8]) {
        return err("not a JPEG file");
    }
    let mut p = 2;
    let mut qt = [[0u16; 64]; 4];
    let mut dc = vec![Huff::default(); 4];
    let mut ac = vec![Huff::default(); 4];
    let mut comps: Vec<Comp> = Vec::new();
    let (mut w, mut h) = (0usize, 0usize);
    let mut progressive = false;
    let mut restart = 0usize;
    let (mut hmax, mut vmax) = (1usize, 1usize);
    let (mut mcux, mut mcuy) = (0usize, 0usize);
    let mut adobe_rgb = false;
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
        if (0xD0..=0xD7).contains(&m) || m == 0x01 {
            continue;
        }
        let Some(l) = d.get(p..p + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize) else { break };
        let Some(seg) = d.get(p + 2..p + l) else { return err("JPEG: cut short") };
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
                        qt[tq][ZIGZAG[k]] = v;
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
                comps = (0..n)
                    .map(|k| {
                        let b = seg.get(6 + 3 * k..9 + 3 * k).unwrap_or(&[1, 0x11, 0]);
                        Comp { id: b[0], h: ((b[1] >> 4) as usize).clamp(1, 4), v: ((b[1] & 15) as usize).clamp(1, 4), tq: (b[2] & 3) as usize, ..Default::default() }
                    })
                    .collect();
                hmax = comps.iter().map(|c| c.h).max().unwrap_or(1);
                vmax = comps.iter().map(|c| c.v).max().unwrap_or(1);
                mcux = w.div_ceil(8 * hmax);
                mcuy = h.div_ceil(8 * vmax);
                for c in &mut comps {
                    c.bw = mcux * c.h;
                    c.bh = mcuy * c.v;
                    c.coefs = vec![0; c.bw * c.bh * 64];
                }
            }
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return err("JPEG: lossless / arithmetic-coded files are not supported"),
            0xDD => restart = seg.get(..2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]) as usize),
            0xEE => adobe_rgb = seg.len() >= 12 && &seg[..5] == b"Adobe" && seg[11] == 0,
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
                let mut b = Bits { d, p, acc: 0, n: 0, marker: false };
                scan(&mut b, &mut comps, &sc, &dc, &ac, progressive, (ss, se.min(63), ah, al), restart, (mcux, mcuy), (w, h));
                p = b.p;
                continue;
            }
            _ => {}
        }
        p += l;
    }
    if comps.is_empty() {
        return err("JPEG: no image");
    }
    // Pixels: IDCT every block, upsample, colour-convert.
    let planes: Vec<(Vec<u8>, usize)> = comps
        .iter()
        .map(|c| {
            let pw = c.bw * 8;
            let mut plane = vec![0u8; pw * c.bh * 8];
            let mut blk = [0u8; 64];
            for by in 0..c.bh {
                for bx in 0..c.bw {
                    let off = (by * c.bw + bx) * 64;
                    idct_block(&c.coefs[off..off + 64], &qt[c.tq], &mut blk);
                    for y in 0..8 {
                        plane[(by * 8 + y) * pw + bx * 8..(by * 8 + y) * pw + bx * 8 + 8].copy_from_slice(&blk[y * 8..y * 8 + 8]);
                    }
                }
            }
            (plane, pw)
        })
        .collect();
    Ok(Decoded { w, h, comps: comps.iter().zip(planes).map(|(c, (pl, pw))| (c.h, c.v, pl, pw)).collect(), hmax, vmax, adobe_rgb })
}

/// One scan: the blocks of `sc` (interleaved when more than one, else in
/// the component's own order), sequential or one progressive pass.
fn scan(b: &mut Bits, comps: &mut [Comp], sc: &[usize], dc: &[Huff], ac: &[Huff], progressive: bool, pass: (usize, usize, u32, u32), restart: usize, mcus: (usize, usize), size: (usize, usize)) {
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
    let single_w = if single { (size.0 * comps[sc[0]].h).div_ceil(hmax).div_ceil(8) } else { 0 };
    let single_h = if single { (size.1 * comps[sc[0]].v).div_ceil(vmax).div_ceil(8) } else { 0 };
    let units: usize = if single { single_w * single_h } else { mcus.0 * mcus.1 };
    for u in 0..units {
        if restart > 0 {
            if todo == 0 {
                b.restart();
                for &ci in sc {
                    comps[ci].dc_pred = 0;
                }
                eobrun = 0;
                todo = restart;
            }
            todo -= 1;
        }
        let blocks: Vec<(usize, usize)> = if single {
            vec![(sc[0], u)]
        } else {
            let (mx, my) = (u % mcus.0, u / mcus.0);
            let mut v = Vec::new();
            for &ci in sc {
                let c = &comps[ci];
                for yy in 0..c.v {
                    for xx in 0..c.h {
                        v.push((ci, (my * c.v + yy) * c.bw + mx * c.h + xx));
                    }
                }
            }
            v
        };
        for (ci, bi) in blocks {
            let bi = if single { (bi / single_w.max(1)) * comps[ci].bw + bi % single_w.max(1) } else { bi };
            let (td, ta) = (comps[ci].td, comps[ci].ta);
            let off = bi * 64;
            if off + 64 > comps[ci].coefs.len() {
                continue;
            }
            if !progressive {
                // Sequential: DC then AC.
                let t = b.decode(&dc[td]).unwrap_or(0) as u32;
                let diff = b.receive_extend(t);
                comps[ci].dc_pred += diff;
                let dcv = comps[ci].dc_pred;
                let blk = &mut comps[ci].coefs[off..off + 64];
                blk[0] = dcv;
                let mut k = 1;
                while k < 64 {
                    let rs = b.decode(&ac[ta]).unwrap_or(0);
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
                    k += 1;
                }
                continue;
            }
            if ss == 0 {
                // DC pass.
                if ah == 0 {
                    let t = b.decode(&dc[td]).unwrap_or(0) as u32;
                    let diff = b.receive_extend(t);
                    comps[ci].dc_pred += diff;
                    let v = comps[ci].dc_pred;
                    comps[ci].coefs[off] = v << al;
                } else if b.bit() == 1 {
                    comps[ci].coefs[off] |= 1 << al;
                }
                continue;
            }
            let blk = &mut comps[ci].coefs[off..off + 64];
            if ah == 0 {
                // AC first pass.
                if eobrun > 0 {
                    eobrun -= 1;
                    continue;
                }
                let mut k = ss;
                while k <= se {
                    let rs = b.decode(&ac[ta]).unwrap_or(0);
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
                    blk[ZIGZAG[k]] = b.receive_extend(s) * (1 << al);
                    k += 1;
                }
            } else {
                // AC refinement.
                let p1 = 1i32 << al;
                let m1 = -1i32 << al;
                let mut k = ss;
                if eobrun == 0 {
                    while k <= se {
                        let rs = b.decode(&ac[ta]).unwrap_or(0);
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
                                    blk[z] += if blk[z] >= 0 { p1 } else { m1 };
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
                            blk[z] += if blk[z] >= 0 { p1 } else { m1 };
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
