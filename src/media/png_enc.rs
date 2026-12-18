// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! PNG encoder (W3C / ISO 15948): 8-bit RGBA, non-interlaced, filter None,
//! zlib with stored DEFLATE blocks. Used for still-frame export. Compression
//! is modest (stored); enough for small stills and a correct round-trip with
//! our decoder. Larger thumbnails prefer JPEG.

/// CRC-32 (ISO 3309 / PNG Annex D), reflected poly 0xEDB88320.
fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// Adler-32 (RFC 1950) of `data`.
fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &v in data {
        a = (a + v as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// zlib (RFC 1950) wrapping stored DEFLATE blocks of `raw`.
fn zlib_store(raw: &[u8]) -> Vec<u8> {
    let mut z = vec![0x78, 0x01]; // CMF/FLG: deflate, 32K window, check bits, fastest
    if raw.is_empty() {
        z.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        for (i, chunk) in raw.chunks(65535).enumerate() {
            let last = (i + 1) * 65535 >= raw.len();
            z.push(u8::from(last)); // BFINAL | BTYPE=00
            let len = chunk.len() as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(chunk);
        }
    }
    z.extend_from_slice(&adler32(raw).to_be_bytes());
    z
}

/// Encode `px` (0xAARRGGBB, row-major, length `w * h`) as a PNG file.
pub fn encode_rgba(px: &[u32], w: usize, h: usize) -> Vec<u8> {
    assert_eq!(px.len(), w.saturating_mul(h), "pixel count");
    let mut raw = Vec::with_capacity(h * (w * 4 + 1));
    for y in 0..h {
        raw.push(0); // filter None
        for x in 0..w {
            let p = px[y * w + x];
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8]);
        }
    }
    let z = zlib_store(&raw);
    let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut chunk = |ty: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = Vec::with_capacity(4 + data.len());
        body.extend_from_slice(ty);
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, no interlace
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &z);
    chunk(b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_what_our_decoder_reads_back() {
        let (w, h) = (5usize, 3usize);
        let px: Vec<u32> = (0..w * h)
            .map(|i| {
                let r = (40 + i * 17) as u32 & 255;
                let g = (80 + i * 13) as u32 & 255;
                let b = (120 + i * 11) as u32 & 255;
                let a = if i == 0 { 0 } else { 255 };
                (a << 24) | (r << 16) | (g << 8) | b
            })
            .collect();
        let png = encode_rgba(&px, w, h);
        assert_eq!(&png[1..4], b"PNG");
        let d = crate::media::png::decode(&png).expect("our decoder reads it");
        assert_eq!((d.w, d.h), (w, h));
        for i in 0..w * h {
            let want = px[i];
            let got = d.px[i];
            assert_eq!(got & 0x00FF_FFFF, want & 0x00FF_FFFF, "pixel {i} rgb");
            assert_eq!(got >> 24, want >> 24, "pixel {i} alpha");
        }
    }

    #[test]
    fn one_pixel_round_trips() {
        let p1 = encode_rgba(&[0xFF11_2233], 1, 1);
        let d = crate::media::png::decode(&p1).unwrap();
        assert_eq!((d.w, d.h), (1, 1));
        assert_eq!(d.px[0] & 0x00FF_FFFF, 0x0011_2233);
    }
}
