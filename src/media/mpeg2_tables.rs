// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The numbers MPEG-2 video (H.262) and MPEG-1 video are decoded with: its
//! variable-length codes (annex B), scans, default matrices and step sizes.
//! The codes are written as in the standard, "bits:value", and made into
//! lookup tables on first use.

use std::sync::OnceLock;

/// A code's value and its length in bits (0: no such code).
#[derive(Clone, Copy, Default)]
pub struct Entry {
    pub value: i16,
    pub len: u8,
}

/// Codes of up to `bits` bits, looked up by the next `bits` bits.
pub struct Vlc {
    pub bits: u32,
    pub t: Vec<Entry>,
}

impl Vlc {
    fn new(bits: u32, codes: impl Iterator<Item = (u32, u32, i16)>) -> Vlc {
        let mut t = vec![Entry::default(); 1 << bits];
        for (code, len, value) in codes {
            let first = (code as usize) << (bits - len);
            t[first..first + (1 << (bits - len))].fill(Entry { value, len: len as u8 });
        }
        Vlc { bits, t }
    }
}

fn parse(s: &str) -> impl Iterator<Item = (u32, u32, i16)> + '_ {
    s.split_whitespace().filter_map(|c| {
        let (bits, value) = c.split_once(':')?;
        Some((u32::from_str_radix(bits, 2).ok()?, bits.len() as u32, value.parse().ok()?))
    })
}

/// Macroblock address increment (B.1): 34 the escape (33 more), 35 MPEG-1's stuffing.
const ADDRESS: &str = "1:1 011:2 010:3 0011:4 0010:5 00011:6 00010:7 0000111:8 0000110:9 00001011:10 00001010:11 00001001:12 00001000:13
    00000111:14 00000110:15 0000010111:16 0000010110:17 0000010101:18 0000010100:19 0000010011:20 0000010010:21 00000100011:22
    00000100010:23 00000100001:24 00000100000:25 00000011111:26 00000011110:27 00000011101:28 00000011100:29 00000011011:30
    00000011010:31 00000011001:32 00000011000:33 00000001000:34 00000001111:35";

// Macroblock types (B.2 to B.4), as the sum of these.
pub const QUANT: i16 = 32;
pub const FORWARD: i16 = 16;
pub const BACKWARD: i16 = 8;
pub const PATTERN: i16 = 4;
pub const INTRA: i16 = 2;
const TYPE_I: &str = "1:2 01:34";
const TYPE_P: &str = "1:20 01:4 001:16 00011:2 00010:52 00001:36 000001:34";
const TYPE_B: &str = "10:24 11:28 010:8 011:12 0010:16 0011:20 00011:2 00010:60 000011:52 000010:44 000001:34";

/// Coded block pattern (B.9).
const PATTERNS: &str = "111:60 1101:4 1100:8 1011:16 1010:32 10011:12 10010:48 10001:20 10000:40 01111:28 01110:44 01101:52 01100:56 01011:1
    01010:61 01001:2 01000:62 001111:24 001110:36 001101:3 001100:63 0010111:5 0010110:9 0010101:17 0010100:33 0010011:6 0010010:10
    0010001:18 0010000:34 00011111:7 00011110:11 00011101:19 00011100:35 00011011:13 00011010:49 00011001:21 00011000:41 00010111:14
    00010110:50 00010101:22 00010100:42 00010011:15 00010010:51 00010001:23 00010000:43 00001111:25 00001110:37 00001101:26
    00001100:38 00001011:29 00001010:45 00001001:53 00001000:57 00000111:30 00000110:46 00000101:54 00000100:58 000000111:31
    000000110:47 000000101:55 000000100:59 000000011:27 000000010:39 000000001:0";

/// Motion code (B.10).
const MOTION: &str = "00000011001:-16 00000011011:-15 00000011101:-14 00000011111:-13 00000100001:-12 00000100011:-11 0000010011:-10
    0000010101:-9 0000010111:-8 00000111:-7 00001001:-6 00001011:-5 0000111:-4 00011:-3 0011:-2 011:-1 1:0 010:1 0010:2 00010:3
    0000110:4 00001010:5 00001000:6 00000110:7 0000010110:8 0000010100:9 0000010010:10 00000100010:11 00000100000:12
    00000011110:13 00000011100:14 00000011010:15 00000011000:16";

/// Size of a DC difference: brightness (B.12), colour (B.13).
const DC_LUMA: &str = "100:0 00:1 01:2 101:3 110:4 1110:5 11110:6 111110:7 1111110:8 11111110:9 111111110:10 111111111:11";
const DC_CHROMA: &str = "00:0 01:1 10:2 110:3 1110:4 11110:5 111110:6 1111110:7 11111110:8 111111110:9 1111111110:10 1111111111:11";

// Coefficients: "bits:run/level", the sign bit left out.
/// The codes both tables share (from 12 bits on).
const COEF_SHARED: &str = "000000011100:3/3 000000010010:4/3 000000011110:6/2 000000010101:7/2 000000010001:8/2 000000011111:17/1
    000000011010:18/1 000000011001:19/1 000000010111:20/1 000000010110:21/1 0000000010110:1/6 0000000010101:1/7 0000000010100:2/5
    0000000010011:3/4 0000000010010:5/3 0000000010001:9/2 0000000010000:10/2 0000000011111:22/1 0000000011110:23/1
    0000000011101:24/1 0000000011100:25/1 0000000011011:26/1 00000000011111:0/16 00000000011110:0/17 00000000011101:0/18
    00000000011100:0/19 00000000011011:0/20 00000000011010:0/21 00000000011001:0/22 00000000011000:0/23 00000000010111:0/24
    00000000010110:0/25 00000000010101:0/26 00000000010100:0/27 00000000010011:0/28 00000000010010:0/29 00000000010001:0/30
    00000000010000:0/31 000000000011000:0/32 000000000010111:0/33 000000000010110:0/34 000000000010101:0/35 000000000010100:0/36
    000000000010011:0/37 000000000010010:0/38 000000000010001:0/39 000000000010000:0/40 000000000011111:1/8 000000000011110:1/9
    000000000011101:1/10 000000000011100:1/11 000000000011011:1/12 000000000011010:1/13 000000000011001:1/14
    0000000000010011:1/15 0000000000010010:1/16 0000000000010001:1/17 0000000000010000:1/18 0000000000010100:6/3
    0000000000011010:11/2 0000000000011001:12/2 0000000000011000:13/2 0000000000010111:14/2 0000000000010110:15/2
    0000000000010101:16/2 0000000000011111:27/1 0000000000011110:28/1 0000000000011101:29/1 0000000000011100:30/1
    0000000000011011:31/1";
/// Table zero (B.14); its first two codes are told apart by the caller.
const COEF_ZERO: &str = "11:0/1 011:1/1 0100:0/2 0101:2/1 00101:0/3 00111:3/1 00110:4/1 000110:1/2 000111:5/1 000101:6/1 000100:7/1
    0000110:0/4 0000100:2/2 0000111:8/1 0000101:9/1 00100110:0/5 00100001:0/6 00100101:1/3 00100100:3/2 00100111:10/1 00100011:11/1
    00100010:12/1 00100000:13/1 0000001010:0/7 0000001100:1/4 0000001011:2/3 0000001111:4/2 0000001001:5/2 0000001110:14/1
    0000001101:15/1 0000001000:16/1 000000011101:0/8 000000011000:0/9 000000010011:0/10 000000010000:0/11 000000011011:1/5
    000000010100:2/4 0000000011010:0/12 0000000011001:0/13 0000000011000:0/14 0000000010111:0/15";
/// Table one (B.15).
const COEF_ONE: &str = "10:0/1 010:1/1 110:0/2 00101:2/1 0111:0/3 00111:3/1 000110:4/1 00110:1/2 000111:5/1 0000110:6/1 0000100:7/1
    11100:0/4 0000111:2/2 0000101:8/1 1111000:9/1 11101:0/5 000101:0/6 1111001:1/3 00100110:3/2 1111010:10/1 00100001:11/1
    00100101:12/1 00100100:13/1 000100:0/7 00100111:1/4 11111100:2/3 11111101:4/2 000000100:5/2 000000101:14/1 000000111:15/1
    0000001101:16/1 1111011:0/8 1111100:0/9 00100011:0/10 00100010:0/11 00100000:1/5 0000001100:2/4 11111010:0/12 11111011:0/13
    11111110:0/14 11111111:0/15";

/// A coefficient code: the zeros before it, its size, the code's length
/// (0: no such code) without the sign.
#[derive(Clone, Copy, Default)]
pub struct Coef {
    pub run: u8,
    pub level: u8,
    pub len: u8,
}
/// `Coef::run` of the end of the block, and of the escape.
pub const END: u8 = 100;
pub const ESCAPE: u8 = 101;

/// Coefficient codes: the short ones by the next 10 bits, those that begin
/// with six zeros by the next 16 (then below 1024).
pub struct Coefs {
    pub short: [Coef; 1024],
    pub long: [Coef; 1024],
}

impl Coefs {
    fn new(table: &str, end: &str) -> Coefs {
        let mut c = Coefs { short: [Coef::default(); 1024], long: [Coef::default(); 1024] };
        let mut add = |bits: &str, run: u8, level: u8| {
            let (len, code) = (bits.len(), usize::from_str_radix(bits, 2).unwrap_or(0));
            let e = Coef { run, level, len: len as u8 };
            if len <= 10 {
                c.short[code << (10 - len)..(code + 1) << (10 - len)].fill(e);
            }
            if bits.starts_with("000000") {
                c.long[code << (16 - len)..(code + 1) << (16 - len)].fill(e);
            }
        };
        for s in table.split_whitespace().chain(COEF_SHARED.split_whitespace()) {
            let mut p = s.split([':', '/']);
            if let (Some(bits), Some(Ok(run)), Some(Ok(level))) = (p.next(), p.next().map(str::parse), p.next().map(str::parse)) {
                add(bits, run, level);
            }
        }
        add(end, END, 0);
        add("000001", ESCAPE, 0);
        c
    }
}

pub struct Tables {
    pub address: Vlc,
    /// By picture type: I, P, B.
    pub types: [Vlc; 3],
    pub pattern: Vlc,
    pub motion: Vlc,
    /// Brightness, colour.
    pub dc: [Vlc; 2],
    pub coefs: [Coefs; 2],
}

pub fn tables() -> &'static Tables {
    static T: OnceLock<Box<Tables>> = OnceLock::new();
    T.get_or_init(|| {
        Box::new(Tables {
            address: Vlc::new(11, parse(ADDRESS)),
            types: [TYPE_I, TYPE_P, TYPE_B].map(|t| Vlc::new(6, parse(t))),
            pattern: Vlc::new(9, parse(PATTERNS)),
            motion: Vlc::new(11, parse(MOTION)),
            dc: [DC_LUMA, DC_CHROMA].map(|t| Vlc::new(10, parse(t))),
            coefs: [Coefs::new(COEF_ZERO, "10"), Coefs::new(COEF_ONE, "0110")],
        })
    })
}

/// Where the n-th coefficient goes (row by row): the zigzag scan, and the
/// alternate one for interlaced pictures (figures 7-2 and 7-3, the other way round).
pub const SCAN: [[u8; 64]; 2] = [
    [
        0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46,
        53, 60, 61, 54, 47, 55, 62, 63,
    ],
    [
        0, 8, 16, 24, 1, 9, 2, 10, 17, 25, 32, 40, 48, 56, 57, 49, 41, 33, 26, 18, 3, 11, 4, 12, 19, 27, 34, 42, 50, 58, 35, 43, 51, 59, 20, 28, 5, 13, 6, 14, 21, 29, 36, 44, 52, 60, 37, 45, 53, 61, 22, 30, 7, 15, 23, 31,
        38, 46, 54, 62, 39, 47, 55, 63,
    ],
];

/// The default matrix for intra blocks (6.3.11), row by row.
pub const INTRA_MATRIX: [u8; 64] = [
    8, 16, 19, 22, 26, 27, 29, 34, 16, 16, 22, 24, 27, 29, 34, 37, 19, 22, 26, 27, 29, 34, 34, 38, 22, 22, 26, 27, 29, 34, 37, 40, 22, 26, 27, 29, 32, 35, 40, 48, 26, 27, 29, 32, 35, 40, 48, 58, 26, 27, 29, 34, 38, 46,
    56, 69, 27, 29, 35, 38, 46, 56, 69, 83,
];

/// Step sizes when `q_scale_type` is 1 (table 7-6).
pub const STEPS: [u8; 32] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 18, 20, 22, 24, 28, 32, 36, 40, 44, 48, 52, 56, 64, 72, 80, 88, 96, 104, 112];

/// Pictures per second by `frame_rate_code` (table 6-4).
pub const RATES: [(u32, u32); 9] = [(0, 1), (24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1)];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every code is there once, none is the start of another, and what the
    /// scans and tables must hold is held.
    #[test]
    fn the_codes_are_whole() {
        for (table, n) in [(ADDRESS, 35), (TYPE_I, 2), (TYPE_P, 7), (TYPE_B, 11), (PATTERNS, 64), (MOTION, 33), (DC_LUMA, 12), (DC_CHROMA, 12)] {
            assert_eq!(parse(table).count(), n);
            no_prefixes(table.split_whitespace().map(|c| c.split(':').next().unwrap()).collect());
        }
        for (table, end) in [(COEF_ZERO, "10"), (COEF_ONE, "0110")] {
            let all: Vec<&str> = table.split_whitespace().chain(COEF_SHARED.split_whitespace()).collect();
            assert_eq!(all.len(), 111);
            let mut pairs: Vec<&str> = all.iter().map(|c| c.split(':').nth(1).unwrap()).collect();
            pairs.sort();
            pairs.dedup();
            assert_eq!(pairs.len(), 111, "each run and level once");
            let mut codes: Vec<&str> = all.iter().map(|c| c.split(':').next().unwrap()).collect();
            codes.extend([end, "000001"]);
            no_prefixes(codes);
        }
        for s in SCAN {
            let mut s = s.to_vec();
            s.sort();
            assert!(s.iter().enumerate().all(|(i, v)| i == *v as usize));
        }
    }

    fn no_prefixes(codes: Vec<&str>) {
        for (i, a) in codes.iter().enumerate() {
            for (j, b) in codes.iter().enumerate() {
                assert!(i == j || !b.starts_with(a), "{a} begins {b}");
            }
        }
    }
}
