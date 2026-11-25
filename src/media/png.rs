//! PNG decoder (ISO/IEC 15948 / W3C PNG), written from the specification:
//! every colour type and bit depth, palettes with transparency, tRNS colour
//! keys, Adam7 interlacing. Pixels come out as straight-alpha 0xAARRGGBB.

use super::{err, Result};

pub struct Png {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

/// zlib data (RFC 1950): the deflate stream inside, decompressed.
fn zlib(d: &[u8]) -> Result<Vec<u8>> {
    if d.len() < 2 || (d[0] & 0x0F) != 8 || !((d[0] as u16) << 8 | d[1] as u16).is_multiple_of(31) {
        return err("PNG: bad zlib header");
    }
    // Wrapped as a gzip member (header + deflate + trailer) for our inflater.
    let mut g = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 0xFF];
    g.extend_from_slice(&d[2..d.len().saturating_sub(4).max(2)]); // without the Adler-32 at the end
    g.extend_from_slice(&[0; 8]);
    let mut out = Vec::new();
    super::inflate::gunzip(&g[..], &mut |p| {
        out.extend_from_slice(p);
        true
    })
    .map_err(|e| super::MediaError(format!("PNG: {e}")))?;
    Ok(out)
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = a as i16 + b as i16 - c as i16;
    let (pa, pb, pc) = ((p - a as i16).abs(), (p - b as i16).abs(), (p - c as i16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

pub fn decode(d: &[u8]) -> Result<Png> {
    if d.get(..8) != Some(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return err("not a PNG file");
    }
    let mut p = 8;
    let (mut w, mut h, mut depth, mut ctype, mut interlace) = (0usize, 0usize, 0u8, 0u8, 0u8);
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();
    while p + 8 <= d.len() {
        let len = u32::from_be_bytes(d[p..p + 4].try_into().unwrap()) as usize;
        let kind = &d[p + 4..p + 8];
        let Some(body) = d.get(p + 8..p + 8 + len) else { break };
        match kind {
            b"IHDR" if len >= 13 => {
                w = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                h = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                (depth, ctype, interlace) = (body[8], body[9], body[12]);
            }
            b"PLTE" => palette = body.as_chunks::<3>().0.iter().map(|c| [c[0], c[1], c[2]]).collect(),
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        p += 12 + len;
    }
    let chans = match ctype {
        0 => 1,
        2 => 3,
        3 => 1,
        4 => 2,
        6 => 4,
        _ => return err("PNG: unknown colour type"),
    };
    if w == 0 || h == 0 || w * h > 100_000_000 || ![1, 2, 4, 8, 16].contains(&depth) {
        return err("PNG: bad size or bit depth");
    }
    let raw = zlib(&idat)?;
    let bits_px = chans * depth as usize;
    let bpp = bits_px.div_ceil(8).max(1);
    let mut px = vec![0u32; w * h];
    let max = (1u32 << depth.min(8)) - 1;
    // One sample of a row (bit depths below 8 are packed, 16 keeps its high byte).
    let sample = |row: &[u8], i: usize| -> u32 {
        match depth {
            16 => ((u16::from_be_bytes([row[i * 2], row[i * 2 + 1]]) as u32) * 255 + 32767) / 65535,
            8 => row[i] as u32,
            _ => {
                let bit = i * depth as usize;
                ((row[bit / 8] >> (8 - depth as usize - bit % 8)) as u32) & max
            }
        }
    };
    let scale = |v: u32| -> u32 { if depth >= 8 { v } else { v * 255 / max } };
    let key16 = |k: usize| -> u32 { trns.get(k * 2..k * 2 + 2).map_or(u32::MAX, |b| if depth == 16 { b[0] as u32 } else { u16::from_be_bytes([b[0], b[1]]) as u32 }) };
    let passes: &[(usize, usize, usize, usize)] = if interlace == 1 { &[(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)] } else { &[(0, 0, 1, 1)] };
    let mut at = 0usize;
    for &(x0, y0, dx, dy) in passes {
        let pw = if w > x0 { (w - x0).div_ceil(dx) } else { 0 };
        let ph = if h > y0 { (h - y0).div_ceil(dy) } else { 0 };
        if pw == 0 || ph == 0 {
            continue;
        }
        let stride = (pw * bits_px).div_ceil(8);
        let mut prev = vec![0u8; stride];
        let mut cur = vec![0u8; stride];
        for ry in 0..ph {
            let Some(&ft) = raw.get(at) else { return err("PNG: image data cut short") };
            let Some(src) = raw.get(at + 1..at + 1 + stride) else { return err("PNG: image data cut short") };
            at += 1 + stride;
            for i in 0..stride {
                let a = if i >= bpp { cur[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                cur[i] = src[i].wrapping_add(match ft {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => ((a as u16 + b as u16) / 2) as u8,
                    4 => paeth(a, b, c),
                    _ => return err("PNG: bad filter type"),
                });
            }
            let y = y0 + ry * dy;
            for rx in 0..pw {
                let x = x0 + rx * dx;
                let s = |k: usize| sample(&cur, rx * chans + k);
                let raw_v = |k: usize| -> u32 {
                    if depth == 16 {
                        u16::from_be_bytes([cur[(rx * chans + k) * 2], cur[(rx * chans + k) * 2 + 1]]) as u32
                    } else {
                        sample(&cur, rx * chans + k)
                    }
                };
                let (r, g, b, a) = match ctype {
                    0 => {
                        let v = scale(s(0));
                        let a = if raw_v(0) == key16(0) { 0 } else { 255 };
                        (v, v, v, a)
                    }
                    2 => {
                        let a = if raw_v(0) == key16(0) && raw_v(1) == key16(1) && raw_v(2) == key16(2) { 0 } else { 255 };
                        (s(0), s(1), s(2), a)
                    }
                    3 => {
                        let i = s(0) as usize;
                        let c = palette.get(i).copied().unwrap_or([0, 0, 0]);
                        (c[0] as u32, c[1] as u32, c[2] as u32, trns.get(i).copied().unwrap_or(255) as u32)
                    }
                    4 => {
                        let v = scale(s(0));
                        (v, v, v, scale(s(1)))
                    }
                    _ => (s(0), s(1), s(2), s(3)),
                };
                px[y * w + x] = (a << 24) | (r << 16) | (g << 8) | b;
            }
            std::mem::swap(&mut prev, &mut cur);
        }
    }
    Ok(Png { w, h, px })
}

#[cfg(test)]
mod tests {
    /// Same pixels as ffmpeg when TIEPHOID_PNG_REF=<folder> holds <name>.png and <name>.rgba pairs.
    #[test]
    fn matches_reference_decoder() {
        let Ok(dir) = std::env::var("TIEPHOID_PNG_REF") else { return };
        let mut n = 0;
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            if p.extension().is_none_or(|x| x != "png") {
                continue;
            }
            let img = super::decode(&std::fs::read(&p).unwrap()).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let r = std::fs::read(p.with_extension("rgba")).unwrap();
            let mut bad = 0;
            for (i, px) in img.px.iter().enumerate() {
                let want = [r[i * 4], r[i * 4 + 1], r[i * 4 + 2], r[i * 4 + 3]];
                let got = [(px >> 16) as u8, (px >> 8) as u8, *px as u8, (px >> 24) as u8];
                // 16-bit files: the reference's own 16 -> 8 bit conversion may round differently.
                let tol = if p.to_string_lossy().contains("48") || p.to_string_lossy().contains("64") { 1 } else { 0 };
                if want.iter().zip(&got).any(|(a, b)| (*a as i32 - *b as i32).abs() > tol) {
                    bad += 1;
                }
            }
            assert_eq!(bad, 0, "{}: {bad} pixels differ", p.display());
            n += 1;
        }
        eprintln!("{n} PNG files identical to the reference");
        assert!(n > 0);
    }
}
