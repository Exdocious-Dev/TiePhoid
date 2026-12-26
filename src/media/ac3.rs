// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid's own AC-3 (Dolby Digital) decoder, written from ATSC A/52:2018
//! (sections 5 and 7): sync frames, exponents, the parametric bit allocation,
//! mantissas (grouped and plain), coupling, rematrixing, dynamic range
//! words, the 512 / 2x256 inverse transform with its window and overlap-add.
//! Output: interleaved float samples in WAV order (mono, stereo, or
//! L, R, C, LFE, Ls, Rs for surround programs).

/// Table 5.18: 16-bit words per sync frame at 32 kHz for each bit rate (the
/// other rates follow from it).
const KBPS: [u32; 19] = [32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640];

/// Bytes in the sync frame starting at `h` (fscod, frmsizecod), or None.
pub fn frame_bytes(fscod: u8, frmsizecod: u8) -> Option<usize> {
    let k = *KBPS.get((frmsizecod >> 1) as usize)?;
    let words = match fscod {
        0 => k * 2,
        1 => k * 1000 * 1536 / 44100 / 16 + (frmsizecod & 1) as u32,
        2 => k * 3,
        _ => return None,
    };
    Some(words as usize * 2)
}

const RATES: [u32; 3] = [48000, 44100, 32000];

// Section 7.2.3 tables.
const SLOWDEC: [i32; 4] = [0x0f, 0x11, 0x13, 0x15];
const FASTDEC: [i32; 4] = [0x3f, 0x53, 0x67, 0x7b];
const SLOWGAIN: [i32; 4] = [0x540, 0x4d8, 0x478, 0x410];
const DBPBTAB: [i32; 4] = [0x000, 0x700, 0x900, 0xb00];
const FLOORTAB: [i32; 8] = [0x2f0, 0x2b0, 0x270, 0x230, 0x1f0, 0x170, 0x0f0, -0x800];
const FASTGAIN: [i32; 8] = [0x080, 0x100, 0x180, 0x200, 0x280, 0x300, 0x380, 0x400];

/// Table 7.12: first bin and width of each of the 50 bands.
const BNDTAB: [usize; 50] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 31, 34, 37, 40, 43, 46, 49, 55, 61, 67, 73, 79, 85, 97, 109, 121, 133, 157, 181, 205, 229];
const BNDSZ: [usize; 50] = [1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 3, 3, 3, 3, 3, 3, 3, 6, 6, 6, 6, 6, 6, 12, 12, 12, 12, 24, 24, 24, 24, 24];

/// Table 7.14: the log-addition table (256 entries).
const LATAB: [i32; 256] = [
    0x40, 0x3f, 0x3e, 0x3d, 0x3c, 0x3b, 0x3a, 0x39, 0x38, 0x37, 0x36, 0x35, 0x34, 0x34, 0x33, 0x32,
    0x31, 0x30, 0x2f, 0x2f, 0x2e, 0x2d, 0x2c, 0x2c, 0x2b, 0x2a, 0x29, 0x29, 0x28, 0x27, 0x26, 0x26,
    0x25, 0x24, 0x24, 0x23, 0x23, 0x22, 0x21, 0x21, 0x20, 0x20, 0x1f, 0x1e, 0x1e, 0x1d, 0x1d, 0x1c,
    0x1c, 0x1b, 0x1b, 0x1a, 0x1a, 0x19, 0x19, 0x18, 0x18, 0x17, 0x17, 0x16, 0x16, 0x15, 0x15, 0x15,
    0x14, 0x14, 0x13, 0x13, 0x13, 0x12, 0x12, 0x12, 0x11, 0x11, 0x11, 0x10, 0x10, 0x10, 0x0f, 0x0f,
    0x0f, 0x0e, 0x0e, 0x0e, 0x0d, 0x0d, 0x0d, 0x0d, 0x0c, 0x0c, 0x0c, 0x0c, 0x0b, 0x0b, 0x0b, 0x0b,
    0x0a, 0x0a, 0x0a, 0x0a, 0x0a, 0x09, 0x09, 0x09, 0x09, 0x09, 0x08, 0x08, 0x08, 0x08, 0x08, 0x08,
    0x07, 0x07, 0x07, 0x07, 0x07, 0x07, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x06, 0x05, 0x05,
    0x05, 0x05, 0x05, 0x05, 0x05, 0x05, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04,
    0x04, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x03, 0x02,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// Table 7.15: hearing threshold per band, for 48, 44.1 and 32 kHz.
const HTH: [[i32; 50]; 3] = [
    [
        0x04d0, 0x04d0, 0x0440, 0x0400, 0x03e0, 0x03c0, 0x03b0, 0x03b0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x0390, 0x0390, 0x0390, 0x0380, 0x0380, 0x0370, 0x0370, 0x0360, 0x0360, 0x0350, 0x0350, 0x0340, 0x0340, 0x0330, 0x0320, 0x0310, 0x0300, 0x02f0, 0x02f0, 0x02f0, 0x02f0, 0x0300, 0x0310, 0x0340, 0x0390, 0x03e0, 0x0420, 0x0460, 0x0490, 0x04a0, 0x0460, 0x0440, 0x0440, 0x0520,
        0x0800, 0x0840, 0x0840,
    ],
    [
        0x04f0, 0x04f0, 0x0460, 0x0410, 0x03e0, 0x03d0, 0x03c0, 0x03b0, 0x03b0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x0390, 0x0390, 0x0390, 0x0380, 0x0380, 0x0380, 0x0370, 0x0370, 0x0360, 0x0360, 0x0350, 0x0350, 0x0340, 0x0340, 0x0320, 0x0310, 0x0300, 0x02f0, 0x02f0, 0x02f0, 0x02f0, 0x0300, 0x0320, 0x0350, 0x0390, 0x03e0, 0x0420, 0x0450, 0x04a0, 0x0490, 0x0460, 0x0440, 0x0480,
        0x0630, 0x0840, 0x0840,
    ],
    [
        0x0580, 0x0580, 0x04b0, 0x0450, 0x0420, 0x03f0, 0x03e0, 0x03d0, 0x03c0, 0x03b0, 0x03b0, 0x03b0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x03a0, 0x0390, 0x0390, 0x0390, 0x0390, 0x0380, 0x0380, 0x0380, 0x0370, 0x0360, 0x0350, 0x0340, 0x0330, 0x0320, 0x0310, 0x0300, 0x02f0, 0x02f0, 0x02f0, 0x0300, 0x0310, 0x0330, 0x0350, 0x03c0, 0x0410, 0x0470, 0x04a0, 0x0460,
        0x0440, 0x0450, 0x04e0,
    ],
];

/// Table 7.16: bit allocation pointer for each masked level.
const BAPTAB: [u8; 64] = [0, 1, 1, 1, 1, 1, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7, 8, 8, 8, 8, 9, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11, 12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 14, 14, 14, 14, 15, 15, 15, 15, 15, 15, 15, 15, 15];

/// Table 7.18: mantissa bits for the plain (asymmetric) quantizers.
/// E-AC-3 high efficiency bit allocation pointers (Annex E, Table E3.1).
const HEBAPTAB: [u8; 64] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 8, 8, 8, 9, 9, 9, 10, 10, 10, 10, 11, 11, 11, 11, 12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 15, 15, 15, 15, 16, 16, 16, 16, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 18, 18, 19, 19, 19, 19, 19, 19, 19, 19, 19];
/// Bits per VQ index (hebap 1-7) and per scalar mantissa (hebap 8-19) (Table E3.2).
const HEBAP_BITS: [u32; 20] = [0, 2, 3, 4, 5, 7, 8, 9, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16];
/// Large mantissa remapping (Table E3.6), 16-bit fractions: for hebap 8..19,
/// G = 1: a; G = 2 and 4: (a, b for x >= 0, b for x < 0).
const GAQ_A1: [i32; 12] = [0x1249, 0x0889, 0x0421, 0x0208, 0x0102, 0x0081, 0x0040, 0x0020, 0x0010, 0x0008, 0x0002, 0x0000];
const GAQ_24: [[(i32, i32, i32); 2]; 9] = [
    [(0xd555, 0x4000, 0xeaab), (0xedb7, 0x2000, 0xfb6e)],
    [(0xc925, 0x4000, 0xd249), (0xe666, 0x2000, 0xeccd)],
    [(0xc444, 0x4000, 0xc889), (0xe319, 0x2000, 0xe632)],
    [(0xc211, 0x4000, 0xc421), (0xe186, 0x2000, 0xe30c)],
    [(0xc104, 0x4000, 0xc208), (0xe0c2, 0x2000, 0xe183)],
    [(0xc081, 0x4000, 0xc102), (0xe060, 0x2000, 0xe0c1)],
    [(0xc040, 0x4000, 0xc081), (0xe030, 0x2000, 0xe060)],
    [(0xc020, 0x4000, 0xc040), (0xe018, 0x2000, 0xe030)],
    [(0xc010, 0x4000, 0xc020), (0xe00c, 0x2000, 0xe018)],
];
/// Frame exponent strategies (Table E2.10): 0 reuse, 1 D15, 2 D25, 3 D45.
const FRM_EXPSTR: [[u8; 6]; 32] = [
    [1, 0, 0, 0, 0, 0], [1, 0, 0, 0, 0, 3], [1, 0, 0, 0, 2, 0], [1, 0, 0, 0, 3, 3],
    [2, 0, 0, 2, 0, 0], [2, 0, 0, 2, 0, 3], [2, 0, 0, 3, 2, 0], [2, 0, 0, 3, 3, 3],
    [2, 0, 1, 0, 0, 0], [2, 0, 2, 0, 0, 3], [2, 0, 2, 0, 2, 0], [2, 0, 2, 0, 3, 3],
    [2, 0, 3, 2, 0, 0], [2, 0, 3, 2, 0, 3], [2, 0, 3, 3, 2, 0], [2, 0, 3, 3, 3, 3],
    [3, 1, 0, 0, 0, 0], [3, 1, 0, 0, 0, 3], [3, 2, 0, 0, 2, 0], [3, 2, 0, 0, 3, 3],
    [3, 2, 0, 2, 0, 0], [3, 2, 0, 2, 0, 3], [3, 2, 0, 3, 2, 0], [3, 2, 0, 3, 3, 3],
    [3, 3, 1, 0, 0, 0], [3, 3, 2, 0, 0, 3], [3, 3, 2, 0, 2, 0], [3, 3, 2, 0, 3, 3],
    [3, 3, 3, 2, 0, 0], [3, 3, 3, 2, 0, 3], [3, 3, 3, 3, 2, 0], [3, 3, 3, 3, 3, 3],
];
/// Default coupling and spectral extension band structures (Tables E2.12, E2.11).
const DEF_CPL_BNDSTRC: [bool; 18] = [false, false, false, false, false, false, false, false, true, false, true, true, false, true, true, true, true, true];
const DEF_SPX_BNDSTRC: [bool; 17] = [false, false, false, false, false, false, false, false, true, false, true, false, true, false, true, false, true];
/// Spectral extension notch filter gains (Table E3.14).
const SPX_ATTEN: [[f32; 3]; 32] = [
    [0.954_841_6, 0.911_722_5, 0.870_550_6], [0.911_722_5, 0.831_237_9, 0.757_858_3], [0.870_550_6, 0.757_858_3, 0.659_754], [0.831_237_9, 0.690_956_4, 0.574_349_16],
    [0.793_700_5, 0.629_960_54, 0.5], [0.757_858_3, 0.574_349_16, 0.435_275_3], [0.723_634_6, 0.523_647_07, 0.378_929_14], [0.690_956_4, 0.477_420_8, 0.329_877],
    [0.659_754, 0.435_275_3, 0.287_174_58], [0.629_960_54, 0.396_850_26, 0.25], [0.601_512_5, 0.361_817_3, 0.217_637_64], [0.574_349_16, 0.329_877, 0.189_464_57],
    [0.548_412_5, 0.300_756_25, 0.164_938_5], [0.523_647_07, 0.274_206_25, 0.143_587_29], [0.5, 0.25, 0.125], [0.477_420_8, 0.227_930_62, 0.108_818_82],
    [0.455_861_24, 0.207_809_48, 0.094732285], [0.435_275_3, 0.189_464_57, 0.082_469_25], [0.415_618_96, 0.172_739_1, 0.071793647], [0.396_850_26, 0.157_490_13, 0.062_5],
    [0.378_929_14, 0.143_587_29, 0.054_409_41], [0.361_817_3, 0.130_911_77, 0.047366143], [0.345_478_2, 0.119_355_2, 0.041234622], [0.329_877, 0.108_818_82, 0.035896824],
    [0.314_980_27, 0.099212566, 0.031_25], [0.300_756_25, 0.090454327, 0.027204705], [0.287_174_58, 0.082_469_25, 0.023683071], [0.274_206_25, 0.075_189_06, 0.020617311],
    [0.261_823_53, 0.068_551_56, 0.017948412], [0.25, 0.062_5, 0.015_625], [0.238_710_4, 0.056982656, 0.013602353], [0.227_930_62, 0.051_952_37, 0.011841536],
];

const QNTZTAB: [u32; 16] = [0, 0, 0, 3, 0, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16];

/// Table 7.13: band of each bin.
fn masktab(bin: usize) -> usize {
    // Bands 0..27 are one bin wide; then the widths of Table 7.12.
    if bin < 28 {
        return bin;
    }
    let mut b = 28;
    while b + 1 < 50 && BNDTAB[b + 1] <= bin {
        b += 1;
    }
    b
}

/// MSB-first bit reader that reads zeros (and notes it) past the end.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    over: bool,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8]) -> Self {
        Bits { d, pos: 0, over: false }
    }
    fn get(&mut self, n: u32) -> u32 {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = self.pos >> 3;
            let bit = if byte < self.d.len() {
                (self.d[byte] >> (7 - (self.pos & 7))) & 1
            } else {
                self.over = true;
                0
            };
            v = v << 1 | bit as u32;
            self.pos += 1;
        }
        v
    }
    fn flag(&mut self) -> bool {
        self.get(1) == 1
    }
    fn skip(&mut self, n: usize) {
        self.pos += n;
    }
}

/// The parametric bit allocation (7.2.2) for one exponent set: bap[start..end].
#[allow(clippy::too_many_arguments)]
fn bit_alloc(exp: &[u8; 256], start: usize, end: usize, fscod: usize, p: &BaParams, fgain: i32, snroffset: i32, cpl_leak: Option<(i32, i32)>, is_lfe: bool, dba: Option<&[(u8, u8, u8)]>, bap: &mut [u8; 256]) {
    bit_alloc_with(exp, start, end, fscod, p, fgain, snroffset, cpl_leak, is_lfe, dba, &BAPTAB, bap)
}

/// `bit_alloc` with the pointer table: BAPTAB, or HEBAPTAB for E-AC-3's AHT channels.
#[allow(clippy::too_many_arguments)]
fn bit_alloc_with(exp: &[u8; 256], start: usize, end: usize, fscod: usize, p: &BaParams, fgain: i32, snroffset: i32, cpl_leak: Option<(i32, i32)>, is_lfe: bool, dba: Option<&[(u8, u8, u8)]>, table: &[u8; 64], bap: &mut [u8; 256]) {
    if start >= end {
        return;
    }
    let mut psd = [0i32; 256];
    for bin in start..end {
        psd[bin] = 3072 - ((exp[bin].min(24) as i32) << 7);
    }
    // Integrate the PSD over the bands (log addition).
    let logadd = |a: i32, b: i32| {
        let c = a - b;
        let addr = ((c.abs() >> 1) as usize).min(255);
        if c >= 0 {
            a + LATAB[addr]
        } else {
            b + LATAB[addr]
        }
    };
    let mut bndpsd = [0i32; 50];
    let mut j = start;
    let mut k = masktab(start);
    loop {
        let lastbin = (BNDTAB[k] + BNDSZ[k]).min(end);
        bndpsd[k] = psd[j];
        j += 1;
        while j < lastbin {
            bndpsd[k] = logadd(bndpsd[k], psd[j]);
            j += 1;
        }
        k += 1;
        if end <= lastbin || k >= 50 {
            break;
        }
    }
    // The excitation function.
    let bndstrt = masktab(start);
    let bndend = masktab(end - 1) + 1;
    let mut excite = [0i32; 50];
    let calc_lowcomp = |a: i32, b0: i32, b1: i32, bin: usize| -> i32 {
        if bin < 7 {
            if b0 + 256 == b1 {
                384
            } else if b0 > b1 {
                (a - 64).max(0)
            } else {
                a
            }
        } else if bin < 20 {
            if b0 + 256 == b1 {
                320
            } else if b0 > b1 {
                (a - 64).max(0)
            } else {
                a
            }
        } else {
            (a - 128).max(0)
        }
    };
    let (sgain, fdecay, sdecay) = (p.sgain, p.fdecay, p.sdecay);
    let (mut fastleak, mut slowleak);
    let begin;
    if bndstrt == 0 {
        let lfe_last = |bin: usize| is_lfe && bndend == 7 && bin == 6;
        let mut lowcomp = 0;
        lowcomp = calc_lowcomp(lowcomp, bndpsd[0], bndpsd[1], 0);
        excite[0] = bndpsd[0] - fgain - lowcomp;
        lowcomp = calc_lowcomp(lowcomp, bndpsd[1], bndpsd[2], 1);
        excite[1] = bndpsd[1] - fgain - lowcomp;
        let mut b = 7;
        fastleak = 0;
        slowleak = 0;
        for bin in 2..7 {
            if !lfe_last(bin) {
                lowcomp = calc_lowcomp(lowcomp, bndpsd[bin], bndpsd[bin + 1], bin);
            }
            fastleak = bndpsd[bin] - fgain;
            slowleak = bndpsd[bin] - sgain;
            excite[bin] = fastleak - lowcomp;
            if !lfe_last(bin) && bndpsd[bin] <= bndpsd[bin + 1] {
                b = bin + 1;
                break;
            }
        }
        for bin in b..bndend.min(22) {
            if !lfe_last(bin) {
                lowcomp = calc_lowcomp(lowcomp, bndpsd[bin], bndpsd[(bin + 1).min(49)], bin);
            }
            fastleak -= fdecay;
            fastleak = fastleak.max(bndpsd[bin] - fgain);
            slowleak -= sdecay;
            slowleak = slowleak.max(bndpsd[bin] - sgain);
            excite[bin] = (fastleak - lowcomp).max(slowleak);
        }
        begin = 22;
    } else {
        let (f, s) = cpl_leak.unwrap_or((0, 0));
        fastleak = f;
        slowleak = s;
        begin = bndstrt;
    }
    for bin in begin..bndend {
        fastleak -= fdecay;
        fastleak = fastleak.max(bndpsd[bin] - fgain);
        slowleak -= sdecay;
        slowleak = slowleak.max(bndpsd[bin] - sgain);
        excite[bin] = fastleak.max(slowleak);
    }
    // The masking curve.
    let mut mask = [0i32; 50];
    for bin in bndstrt..bndend {
        if bndpsd[bin] < p.dbknee {
            excite[bin] += (p.dbknee - bndpsd[bin]) >> 2;
        }
        mask[bin] = excite[bin].max(HTH[fscod][bin]);
    }
    // Delta bit allocation.
    if let Some(segs) = dba {
        let mut band = 0usize;
        for &(off, len, ba) in segs {
            band += off as usize;
            let delta = if ba >= 4 { (ba as i32 - 3) << 7 } else { (ba as i32 - 4) << 7 };
            for _ in 0..len {
                if band < 50 {
                    mask[band] += delta;
                }
                band += 1;
            }
        }
    }
    // The allocation.
    let mut i = start;
    let mut j = masktab(start);
    loop {
        let lastbin = (BNDTAB[j] + BNDSZ[j]).min(end);
        let mut m = mask[j] - snroffset - p.floor;
        if m < 0 {
            m = 0;
        }
        m &= 0x1fe0;
        m += p.floor;
        while i < lastbin {
            let addr = ((psd[i] - m) >> 5).clamp(0, 63);
            bap[i] = table[addr as usize];
            i += 1;
        }
        j += 1;
        if end <= lastbin || j >= 50 {
            break;
        }
    }
}

#[derive(Clone, Copy, Default)]
struct BaParams {
    sdecay: i32,
    fdecay: i32,
    sgain: i32,
    dbknee: i32,
    floor: i32,
}

/// Grouped mantissas being handed out (3-, 5- and 11-level groups).
#[derive(Default)]
struct Groups {
    q: [[f32; 3]; 3],
    left: [usize; 3],
}

/// The inverse transform's tables: window, pre / post twiddles, FFT twiddles.
struct Imdct {
    win: [f64; 256],
    c1: Vec<(f64, f64)>,
    c2: Vec<(f64, f64)>,
}

impl Imdct {
    fn new() -> Imdct {
        Imdct { win: kbd_window(), c1: (0..128).map(|k| twiddle(k, 4096.0)).collect(), c2: (0..64).map(|k| twiddle(k, 2048.0)).collect() }
    }
}

/// (xcos, xsin) = (-cos, -sin) of 2 pi (8k + 1) / d.
fn twiddle(k: usize, d: f64) -> (f64, f64) {
    let a = 2.0 * std::f64::consts::PI * (8 * k + 1) as f64 / d;
    (-a.cos(), -a.sin())
}

/// The AC-3 window (Table 7.33): Kaiser-Bessel derived, alpha 5, the first
/// half of 512 (Table 7.33 lists it to 5 decimals).
fn kbd_window() -> [f64; 256] {
    let n = 256usize;
    let alpha2 = 4.0 * (5.0 * std::f64::consts::PI / n as f64).powi(2);
    let i0 = |x: f64| {
        // Bessel I0 by its series.
        let (mut s, mut t) = (1.0, 1.0);
        for k in 1..60 {
            t *= (x / (2.0 * k as f64)).powi(2);
            s += t;
            if t < 1e-20 * s {
                break;
            }
        }
        s
    };
    let mut cum = [0f64; 256];
    let mut sum = 0.0;
    for (i, c) in cum.iter_mut().enumerate() {
        sum += i0((i as f64 * (n - i) as f64 * alpha2).sqrt());
        *c = sum;
    }
    sum += 1.0;
    std::array::from_fn(|i| (cum[i] / sum).sqrt())
}

/// In-place complex inverse DFT (no scaling): z[n] = sum Z[k] e^{+j 2 pi k n / len}.
fn ifft(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let ang = 2.0 * std::f64::consts::PI / len as f64;
        for s in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (wi, wr) = (ang * k as f64).sin_cos();
                let (a, b) = (s + k, s + k + len / 2);
                let tr = re[b] * wr - im[b] * wi;
                let ti = re[b] * wi + im[b] * wr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

impl Imdct {
    /// 256 coefficients -> 512 windowed samples (7.9.4.1 / 7.9.4.2).
    fn run(&self, x: &[f32; 256], short: bool, out: &mut [f64; 512]) {
        let w = &self.win;
        if !short {
            let (mut zr, mut zi) = ([0f64; 128], [0f64; 128]);
            for k in 0..128 {
                let (c, s) = self.c1[k];
                let (a, b) = (x[255 - 2 * k] as f64, x[2 * k] as f64);
                zr[k] = a * c - b * s;
                zi[k] = b * c + a * s;
            }
            ifft(&mut zr, &mut zi);
            let (mut yr, mut yi) = ([0f64; 128], [0f64; 128]);
            for n in 0..128 {
                let (c, s) = self.c1[n];
                yr[n] = zr[n] * c - zi[n] * s;
                yi[n] = zi[n] * c + zr[n] * s;
            }
            for n in 0..64 {
                out[2 * n] = -yi[64 + n] * w[2 * n];
                out[2 * n + 1] = yr[63 - n] * w[2 * n + 1];
                out[128 + 2 * n] = -yr[n] * w[128 + 2 * n];
                out[128 + 2 * n + 1] = yi[127 - n] * w[128 + 2 * n + 1];
                out[256 + 2 * n] = -yr[64 + n] * w[255 - 2 * n];
                out[256 + 2 * n + 1] = yi[63 - n] * w[254 - 2 * n];
                out[384 + 2 * n] = yi[n] * w[127 - 2 * n];
                out[384 + 2 * n + 1] = -yr[127 - n] * w[126 - 2 * n];
            }
        } else {
            let mut y = [[(0f64, 0f64); 64]; 2];
            for (h, yh) in y.iter_mut().enumerate() {
                let (mut zr, mut zi) = ([0f64; 64], [0f64; 64]);
                for k in 0..64 {
                    let (c, s) = self.c2[k];
                    let (a, b) = (x[2 * (127 - 2 * k) + h] as f64, x[2 * (2 * k) + h] as f64);
                    zr[k] = a * c - b * s;
                    zi[k] = b * c + a * s;
                }
                ifft(&mut zr, &mut zi);
                for n in 0..64 {
                    let (c, s) = self.c2[n];
                    yh[n] = (zr[n] * c - zi[n] * s, zi[n] * c + zr[n] * s);
                }
            }
            let (y1, y2) = (&y[0], &y[1]);
            for n in 0..64 {
                out[2 * n] = -y1[n].1 * w[2 * n];
                out[2 * n + 1] = y1[63 - n].0 * w[2 * n + 1];
                out[128 + 2 * n] = -y1[n].0 * w[128 + 2 * n];
                out[128 + 2 * n + 1] = y1[63 - n].1 * w[128 + 2 * n + 1];
                out[256 + 2 * n] = -y2[n].0 * w[255 - 2 * n];
                out[256 + 2 * n + 1] = y2[63 - n].1 * w[254 - 2 * n];
                out[384 + 2 * n] = y2[n].1 * w[127 - 2 * n];
                out[384 + 2 * n + 1] = -y2[63 - n].0 * w[126 - 2 * n];
            }
        }
    }
}

#[path = "eac3.rs"]
mod eac3;

/// What the user is told when E-AC-3 sound uses enhanced coupling (an
/// optional tool, rarely used, that Tiephoid's decoder doesn't have).
pub const ENHANCED_COUPLING: &str = "This E-AC-3 (Dolby Digital Plus) sound uses enhanced coupling, which Tiephoid's own decoder doesn't support yet (it is rarely used). If you need it, please send it in as a feature request: it will be added if enough people use it.";

#[cfg(test)]
thread_local! {
    /// The dither flags' bit positions in the frame being decoded (tests).
    static DITH_BITS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Channels: 0..5 full bandwidth (in the stream's order), 5 the LFE, 6 coupling.
const LFE: usize = 5;
const CPL: usize = 6;

/// The decoder: what carries from one block (and frame) to the next.
pub struct Ac3Decoder {
    imdct: Imdct,
    delay: [[f64; 256]; 6],
    dither: u32,
    /// The output layout of the last frame (acmod, lfe).
    layout: Option<(u8, bool)>,
}

impl Default for Ac3Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Per frame state shared by its six blocks.
struct Frame {
    acmod: u8,
    nfchans: usize,
    lfeon: bool,
    fscod: usize,
    exp: [[u8; 256]; 7],
    bap: [[u8; 256]; 7],
    endmant: [usize; 7],
    strategy: [u8; 7],
    chincpl: [bool; 5],
    cplinu: bool,
    phsflginu: bool,
    cplbegf: usize,
    cplendf: usize,
    cplbndstrc: [bool; 18],
    cplco: [[f32; 18]; 5],
    phsflg: [bool; 18],
    rematflg: [bool; 4],
    ba: BaParams,
    csnroffst: i32,
    fsnroffst: [i32; 7],
    fgaincod: [usize; 7],
    cplleak: (i32, i32),
    dba: [Option<Vec<(u8, u8, u8)>>; 7],
    dynrng: [f32; 2],
}

/// dynrng (7.7.1.2) as a gain.
fn dynrng_gain(v: u32) -> f32 {
    let x = ((v as i32) >> 5) as i8;
    let x = if x >= 4 { x - 8 } else { x } as i32;
    let y = (32 + (v & 31)) as f32 / 64.0;
    y * 2f32.powi(x + 1)
}

impl Ac3Decoder {
    pub fn new() -> Ac3Decoder {
        Ac3Decoder { imdct: Imdct::new(), delay: [[0.0; 256]; 6], dither: 0x1234_5678, layout: None }
    }

    fn next_dither(&mut self) -> f32 {
        // xorshift32, uniform in -0.707..0.707
        let mut x = self.dither;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.dither = x;
        ((x >> 8) as f32 / 16_777_216.0 * 2.0 - 1.0) * 0.707
    }

    /// Output channels for (acmod, lfe) in WAV order.
    pub fn out_channels(acmod: u8, lfe: bool) -> u16 {
        match acmod {
            0 | 2 if !lfe => 2,
            1 if !lfe => 1,
            _ => 6,
        }
    }

    /// Decodes one sync frame (starting with 0x0B77) and appends 1536 sample
    /// frames to `out`. Returns (sample rate, channels).
    pub fn decode_frame(&mut self, d: &[u8], out: &mut Vec<f32>) -> Result<(u32, u16), String> {
        if d.len() < 7 || d[0] != 0x0B || d[1] != 0x77 {
            return Err("no AC-3 sync word".into());
        }
        if d[5] >> 3 > 10 {
            return self.decode_eframe(d, out);
        }
        let mut b = Bits::new(d);
        b.skip(32); // syncword, crc1
        let fscod = b.get(2) as usize;
        let frmsizecod = b.get(6) as u8;
        let len = frame_bytes(fscod as u8, frmsizecod).ok_or("bad AC-3 frame size")?;
        if d.len() < len {
            return Err("AC-3 frame cut short".into());
        }
        let d = &d[..len];
        let bsid = b.get(5);
        if bsid > 10 {
            return Err(format!("E-AC-3 (bsid {bsid}) is not AC-3"));
        }
        // bsid 9 / 10: half / quarter sample rate (the same syntax).
        let rate = RATES[fscod] >> bsid.saturating_sub(8);
        let _bsmod = b.get(3);
        let acmod = b.get(3) as u8;
        if (acmod & 1) != 0 && acmod != 1 {
            b.get(2); // cmixlev
        }
        if acmod & 4 != 0 {
            b.get(2); // surmixlev
        }
        if acmod == 2 {
            b.get(2); // dsurmod
        }
        let lfeon = b.flag();
        for _ in 0..(if acmod == 0 { 2 } else { 1 }) {
            b.get(5); // dialnorm
            if b.flag() {
                b.get(8); // compr
            }
            if b.flag() {
                b.get(8); // langcod
            }
            if b.flag() {
                b.get(7); // mixlevel, roomtyp
            }
        }
        b.get(2); // copyrightb, origbs
        if b.flag() {
            b.get(14);
        }
        if b.flag() {
            b.get(14);
        }
        if b.flag() {
            let l = b.get(6) as usize;
            b.skip((l + 1) * 8);
        }
        let nfchans = [2, 1, 2, 3, 3, 4, 4, 5][acmod as usize];
        let mut f = Frame {
            acmod,
            nfchans,
            lfeon,
            fscod,
            exp: [[0; 256]; 7],
            bap: [[0; 256]; 7],
            endmant: [0; 7],
            strategy: [0; 7],
            chincpl: [false; 5],
            cplinu: false,
            phsflginu: false,
            cplbegf: 0,
            cplendf: 0,
            cplbndstrc: [false; 18],
            cplco: [[0.0; 18]; 5],
            phsflg: [false; 18],
            rematflg: [false; 4],
            ba: BaParams::default(),
            csnroffst: 0,
            fsnroffst: [0; 7],
            fgaincod: [0; 7],
            cplleak: (0, 0),
            dba: Default::default(),
            dynrng: [1.0; 2],
        };
        let mut b = Bits { d, pos: b.pos, over: false };
        let och = Self::out_channels(acmod, lfeon) as usize;
        if self.layout != Some((acmod, lfeon)) {
            self.delay = [[0.0; 256]; 6];
            self.layout = Some((acmod, lfeon));
        }
        let start = out.len();
        out.resize(start + 1536 * och, 0.0);
        for blk in 0..6 {
            let mut coef = [[0f32; 256]; 6];
            let short = self.block(&mut b, &mut f, blk, &mut coef)?;
            if b.over {
                return Err("AC-3 block runs past the frame".into());
            }
            // Inverse transform, overlap-add, into the output in WAV order.
            let order = wav_slots(acmod, lfeon);
            let mut buf = [0f64; 512];
            for (ch, slot) in order.iter().enumerate() {
                let Some(slot) = *slot else { continue };
                let src = if ch < nfchans { ch } else { LFE };
                if src == LFE && !lfeon {
                    continue;
                }
                self.imdct.run(&coef[src], src != LFE && short[src], &mut buf);
                let dl = &mut self.delay[src];
                for n in 0..256 {
                    let v = 2.0 * (buf[n] + dl[n]);
                    dl[n] = buf[256 + n];
                    for &(s, g) in slot {
                        out[start + (blk * 256 + n) * och + s] += (v * g) as f32;
                    }
                }
            }
        }
        Ok((rate, och as u16))
    }

    /// One audio block (5.3.3 / section 7): its coefficients per channel
    /// (fbw in stream order, LFE at 5). Returns the block switch flags.
    fn block(&mut self, b: &mut Bits, f: &mut Frame, blk: usize, coef: &mut [[f32; 256]; 6]) -> Result<[bool; 5], String> {
        let n = f.nfchans;
        let mut blksw = [false; 5];
        let mut dith = [false; 5];
        for s in blksw.iter_mut().take(n) {
            *s = b.flag();
        }
        #[cfg(test)]
        let dith_at = b.pos;
        for s in dith.iter_mut().take(n) {
            *s = b.flag();
        }
        #[cfg(test)]
        DITH_BITS.with(|v| v.borrow_mut().extend((0..n).map(|k| dith_at + k)));
        #[cfg(test)]
        if std::env::var_os("TIEPHOID_AC3_NODITHER").is_some() {
            dith = [false; 5];
        }
        for k in 0..(if f.acmod == 0 { 2 } else { 1 }) {
            if b.flag() {
                f.dynrng[k] = dynrng_gain(b.get(8));
            } else if blk == 0 {
                f.dynrng[k] = 1.0;
            }
        }
        // Coupling strategy.
        if b.flag() {
            f.cplinu = b.flag();
            if f.cplinu {
                for c in f.chincpl.iter_mut().take(n) {
                    *c = b.flag();
                }
                if f.acmod == 2 {
                    f.phsflginu = b.flag();
                }
                f.cplbegf = b.get(4) as usize;
                f.cplendf = b.get(4) as usize;
                if f.cplbegf > f.cplendf + 2 {
                    return Err("bad AC-3 coupling range".into());
                }
                let nsub = 3 + f.cplendf - f.cplbegf;
                f.cplbndstrc = [false; 18];
                for s in 1..nsub {
                    f.cplbndstrc[s] = b.flag();
                }
            } else {
                f.chincpl = [false; 5];
            }
        } else if blk == 0 {
            return Err("AC-3 block 0 without coupling strategy".into());
        }
        let nsub = 3 + f.cplendf - f.cplbegf;
        let ncplbnd = if f.cplinu { (1..nsub).filter(|s| !f.cplbndstrc[*s]).count() + 1 } else { 0 };
        let (cplstrt, cplend) = (37 + 12 * f.cplbegf, 37 + 12 * (f.cplendf + 3));
        // Coupling coordinates and phase flags.
        if f.cplinu {
            let mut any = false;
            for ch in 0..n {
                if f.chincpl[ch] && b.flag() {
                    any = true;
                    let mstr = b.get(2) as i32;
                    let mut bnd_co = [0f32; 18];
                    for co in bnd_co.iter_mut().take(ncplbnd) {
                        let e = b.get(4) as i32;
                        let m = b.get(4) as f32;
                        let t = if e == 15 { m / 16.0 } else { (m + 16.0) / 32.0 };
                        *co = t * 2f32.powi(-(e + 3 * mstr));
                    }
                    // Bands -> sub-bands.
                    let mut bnd = 0;
                    for s in 0..nsub {
                        if s > 0 && !f.cplbndstrc[s] {
                            bnd += 1;
                        }
                        f.cplco[ch][s] = bnd_co[bnd.min(17)];
                    }
                }
            }
            if f.acmod == 2 && f.phsflginu && any {
                let mut flags = [false; 18];
                for fl in flags.iter_mut().take(ncplbnd) {
                    *fl = b.flag();
                }
                let mut bnd = 0;
                for s in 0..nsub {
                    if s > 0 && !f.cplbndstrc[s] {
                        bnd += 1;
                    }
                    f.phsflg[s] = flags[bnd.min(17)];
                }
            }
        }
        // Rematrixing.
        let nremat = if !f.cplinu || f.cplbegf > 2 { 4 } else if f.cplbegf > 0 { 3 } else { 2 };
        if f.acmod == 2 && b.flag() {
            f.rematflg = [false; 4];
            for r in f.rematflg.iter_mut().take(nremat) {
                *r = b.flag();
            }
        }
        // Exponent strategies and bandwidths.
        let mut strat = [0u8; 7];
        if f.cplinu {
            strat[CPL] = b.get(2) as u8;
        }
        for s in strat.iter_mut().take(n) {
            *s = b.get(2) as u8;
        }
        if f.lfeon {
            strat[LFE] = b.get(1) as u8;
        }
        for ch in 0..n {
            if strat[ch] != 0 {
                if f.chincpl[ch] {
                    f.endmant[ch] = cplstrt;
                } else {
                    let bw = b.get(6) as usize;
                    if bw > 60 {
                        return Err("bad AC-3 bandwidth code".into());
                    }
                    f.endmant[ch] = (bw + 12) * 3 + 37;
                }
            }
        }
        if blk == 0 && (0..n).any(|c| strat[c] == 0) {
            return Err("AC-3 block 0 reuses exponents".into());
        }
        // Exponents.
        let exps = |b: &mut Bits, absexp: i32, ngrps: usize, gs: usize, out: &mut [u8; 256], first: usize| {
            let mut prev = absexp;
            let mut i = first;
            for _ in 0..ngrps {
                let g = b.get(7) as i32;
                for m in [g / 25, (g % 25) / 5, g % 5] {
                    prev = (prev + m - 2).clamp(0, 24);
                    for _ in 0..gs {
                        if i < 256 {
                            out[i] = prev as u8;
                        }
                        i += 1;
                    }
                }
            }
        };
        if f.cplinu && strat[CPL] != 0 {
            let gs = [0, 1, 2, 4][strat[CPL] as usize];
            let abs = (b.get(4) << 1) as i32;
            let ngrps = (cplend - cplstrt) / (3 * gs);
            exps(b, abs, ngrps, gs, &mut f.exp[CPL], cplstrt);
            f.endmant[CPL] = cplend;
            f.strategy[CPL] = strat[CPL];
        }
        for ch in 0..n {
            if strat[ch] != 0 {
                let gs = [0, 1, 2, 4][strat[ch] as usize];
                let end = f.endmant[ch];
                let ngrps = match gs {
                    1 => (end - 1) / 3,
                    2 => (end - 1 + 3) / 6,
                    _ => (end - 1 + 9) / 12,
                };
                let abs = b.get(4) as i32;
                f.exp[ch][0] = abs as u8;
                exps(b, abs, ngrps, gs, &mut f.exp[ch], 1);
                b.get(2); // gainrng
                f.strategy[ch] = strat[ch];
            }
        }
        if f.lfeon && strat[LFE] != 0 {
            let abs = b.get(4) as i32;
            f.exp[LFE][0] = abs as u8;
            exps(b, abs, 2, 1, &mut f.exp[LFE], 1);
            f.endmant[LFE] = 7;
        }
        // Bit allocation parameters.
        if b.flag() {
            f.ba = BaParams { sdecay: SLOWDEC[b.get(2) as usize], fdecay: FASTDEC[b.get(2) as usize], sgain: SLOWGAIN[b.get(2) as usize], dbknee: DBPBTAB[b.get(2) as usize], floor: FLOORTAB[b.get(3) as usize] };
        } else if blk == 0 {
            return Err("AC-3 block 0 without bit allocation".into());
        }
        if b.flag() {
            f.csnroffst = b.get(6) as i32;
            if f.cplinu {
                f.fsnroffst[CPL] = b.get(4) as i32;
                f.fgaincod[CPL] = b.get(3) as usize;
            }
            for ch in 0..n {
                f.fsnroffst[ch] = b.get(4) as i32;
                f.fgaincod[ch] = b.get(3) as usize;
            }
            if f.lfeon {
                f.fsnroffst[LFE] = b.get(4) as i32;
                f.fgaincod[LFE] = b.get(3) as usize;
            }
        } else if blk == 0 {
            return Err("AC-3 block 0 without SNR offsets".into());
        }
        if f.cplinu && b.flag() {
            let fl = b.get(3) as i32;
            let sl = b.get(3) as i32;
            f.cplleak = ((fl << 8) + 768, (sl << 8) + 768);
        }
        // Delta bit allocation.
        if b.flag() {
            let mut how = [0u32; 7];
            if f.cplinu {
                how[CPL] = b.get(2);
            }
            for h in how.iter_mut().take(n) {
                *h = b.get(2);
            }
            let read = |b: &mut Bits| {
                let nseg = b.get(3) as usize + 1;
                (0..nseg).map(|_| (b.get(5) as u8, b.get(4) as u8, b.get(3) as u8)).collect::<Vec<_>>()
            };
            let chans: Vec<usize> = if f.cplinu { std::iter::once(CPL).chain(0..n).collect() } else { (0..n).collect() };
            for ch in chans {
                match how[ch] {
                    1 => f.dba[ch] = Some(read(b)),
                    2 => f.dba[ch] = None,
                    3 => return Err("reserved AC-3 delta bit allocation".into()),
                    _ => {}
                }
            }
        } else if blk == 0 {
            f.dba = Default::default();
        }
        if b.flag() {
            let l = b.get(9) as usize;
            b.skip(l * 8);
        }
        // Bit allocation for every exponent set in use.
        let all_zero = f.csnroffst == 0 && (0..n).all(|c| f.fsnroffst[c] == 0) && (!f.cplinu || f.fsnroffst[CPL] == 0) && (!f.lfeon || f.fsnroffst[LFE] == 0);
        let snr = |fs: i32| (((f.csnroffst - 15) << 4) + fs) << 2;
        for ch in (0..n).chain(f.lfeon.then_some(LFE)).chain(f.cplinu.then_some(CPL)) {
            f.bap[ch] = [0; 256];
            if all_zero {
                continue;
            }
            let (start, end) = if ch == CPL { (cplstrt, cplend) } else { (0, f.endmant[ch]) };
            let leak = (ch == CPL).then_some(f.cplleak);
            let mut bap = [0u8; 256];
            bit_alloc(&f.exp[ch], start, end, f.fscod, &f.ba, FASTGAIN[f.fgaincod[ch]], snr(f.fsnroffst[ch]), leak, ch == LFE, if ch == LFE { None } else { f.dba[ch].as_deref() }, &mut bap);
            f.bap[ch] = bap;
        }
        // Mantissas.
        let mut g = Groups::default();
        let mut cplm = [0f32; 256];
        let mut cplzero = [false; 256];
        let mut got_cpl = false;
        for ch in 0..n {
            for bin in 0..f.endmant[ch] {
                let bap = f.bap[ch][bin];
                let m = if bap == 0 { if dith[ch] { self.next_dither() } else { 0.0 } } else { mantissa(b, &mut g, bap) };
                coef[ch][bin] = m * 2f32.powi(-(f.exp[ch][bin] as i32));
            }
            if f.cplinu && f.chincpl[ch] && !got_cpl {
                got_cpl = true;
                for bin in cplstrt..cplend {
                    let bap = f.bap[CPL][bin];
                    if bap == 0 {
                        cplzero[bin] = true;
                    } else {
                        cplm[bin] = mantissa(b, &mut g, bap);
                    }
                }
            }
        }
        if f.lfeon {
            for bin in 0..7 {
                let bap = f.bap[LFE][bin];
                let m = if bap == 0 { 0.0 } else { mantissa(b, &mut g, bap) };
                coef[LFE][bin] = m * 2f32.powi(-(f.exp[LFE][bin] as i32));
            }
        }
        // Decoupling (each channel's own dither where the coupling channel has none).
        if f.cplinu {
            for ch in 0..n {
                if !f.chincpl[ch] {
                    continue;
                }
                for bin in cplstrt..cplend {
                    let s = (bin - 37) / 12 - f.cplbegf;
                    let m = if cplzero[bin] { if dith[ch] { self.next_dither() } else { 0.0 } } else { cplm[bin] };
                    let mut v = m * 2f32.powi(-(f.exp[CPL][bin] as i32)) * f.cplco[ch][s] * 8.0;
                    if f.acmod == 2 && ch == 1 && f.phsflginu && f.phsflg[s] {
                        v = -v;
                    }
                    coef[ch][bin] = v;
                }
            }
        }
        // Rematrixing.
        if f.acmod == 2 {
            let top = if f.cplinu { cplstrt } else { f.endmant[0].min(f.endmant[1]) };
            let edges = [13usize, 25, 37, 61, 253];
            for (r, on) in f.rematflg.iter().enumerate().take(nremat) {
                if !on {
                    continue;
                }
                let (lo, hi) = (edges[r], if r + 1 == nremat { top } else { edges[r + 1].min(top) });
                for bin in lo..hi {
                    let (l, rr) = (coef[0][bin], coef[1][bin]);
                    coef[0][bin] = l + rr;
                    coef[1][bin] = l - rr;
                }
            }
        }
        // Dynamic range (dual mono: one word per channel).
        for (ch, c) in coef.iter_mut().enumerate() {
            let g = if f.acmod == 0 && ch == 1 { f.dynrng[1] } else { f.dynrng[0] };
            if g != 1.0 {
                for v in c.iter_mut() {
                    *v *= g;
                }
            }
        }
        Ok(blksw)
    }
}

/// One mantissa (7.3) for `bap` > 0.
fn mantissa(b: &mut Bits, g: &mut Groups, bap: u8) -> f32 {
    match bap {
        1 | 2 | 4 => {
            let k = [0, 0, 1, 0, 2][bap as usize];
            if g.left[k] == 0 {
                let (bits, levels, n) = match bap {
                    1 => (5, 3, 3),
                    2 => (7, 5, 3),
                    _ => (7, 11, 2),
                };
                let mut code = b.get(bits) as i32;
                let mut vals = [0f32; 3];
                for (j, v) in vals.iter_mut().enumerate().take(n) {
                    let d = if n == 3 { [levels * levels, levels, 1][j] } else { [levels, 1][j] };
                    let m = (code / d).min(levels - 1);
                    code -= m * d;
                    *v = (2 * m - (levels - 1)) as f32 / levels as f32;
                }
                // Handed out first to last.
                g.q[k] = vals;
                g.left[k] = n;
            }
            let n = if bap == 4 { 2 } else { 3 };
            let v = g.q[k][n - g.left[k]];
            g.left[k] -= 1;
            v
        }
        3 => (2 * (b.get(3) as i32).min(6) - 6) as f32 / 7.0,
        5 => (2 * (b.get(4) as i32).min(14) - 14) as f32 / 15.0,
        _ => {
            let bits = QNTZTAB[bap as usize];
            let v = b.get(bits) as i32;
            let v = (v << (32 - bits)) >> (32 - bits);
            v as f32 / (1u32 << (bits - 1)) as f32
        }
    }
}

/// Where each decoded channel (stream order, then the LFE) goes in the WAV
/// order output: (slot, gain) pairs.
fn wav_slots(acmod: u8, lfe: bool) -> Vec<Option<&'static [(usize, f64)]>> {
    const L: &[(usize, f64)] = &[(0, 1.0)];
    const R: &[(usize, f64)] = &[(1, 1.0)];
    const C: &[(usize, f64)] = &[(2, 1.0)];
    const LF: &[(usize, f64)] = &[(3, 1.0)];
    const LS: &[(usize, f64)] = &[(4, 1.0)];
    const RS: &[(usize, f64)] = &[(5, 1.0)];
    // A single surround channel goes to both, 3 dB down (7.8.1).
    const S: &[(usize, f64)] = &[(4, std::f64::consts::FRAC_1_SQRT_2), (5, std::f64::consts::FRAC_1_SQRT_2)];
    const MONO: &[(usize, f64)] = &[(0, 1.0)];
    const MONO6: &[(usize, f64)] = &[(2, 1.0)];
    let six = Ac3Decoder::out_channels(acmod, lfe) == 6;
    let mut v: Vec<Option<&'static [(usize, f64)]>> = match (acmod, six) {
        (0, false) => vec![Some(L), Some(R)],
        (0, true) => vec![Some(L), Some(R)],
        (1, false) => vec![Some(MONO)],
        (1, true) => vec![Some(MONO6)],
        (2, _) => vec![Some(L), Some(R)],
        (3, _) => vec![Some(L), Some(C), Some(R)],
        (4, _) => vec![Some(L), Some(R), Some(S)],
        (5, _) => vec![Some(L), Some(C), Some(R), Some(S)],
        (6, _) => vec![Some(L), Some(R), Some(LS), Some(RS)],
        _ => vec![Some(L), Some(C), Some(R), Some(LS), Some(RS)],
    };
    while v.len() < 5 {
        v.push(None);
    }
    v.truncate(5);
    v.push(if lfe { Some(LF) } else { None });
    v
}

/// The first sync frame's (rate, channels, bytes per frame) in `d`, if `d`
/// starts with AC-3 (a few junk bytes before the sync word are skipped).
pub fn probe(d: &[u8]) -> Option<(u32, u16, usize)> {
    let i = d.windows(2).take(64).position(|w| w == [0x0B, 0x77])?;
    let h = d.get(i..i + 8)?;
    if h[5] >> 3 > 10 {
        return eac3::probe_frame(h);
    }
    let len = frame_bytes(h[4] >> 6, h[4] & 63)?;
    let bsid = h[5] >> 3;
    if bsid > 10 {
        return None;
    }
    let acmod = h[6] >> 5;
    // lfeon sits after the optional mix level fields.
    let mut bit = 3 + 2 * (((acmod & 1) != 0 && acmod != 1) as usize) + 2 * ((acmod & 4 != 0) as usize) + 2 * ((acmod == 2) as usize);
    let word = u16::from_be_bytes([h[6], h[7]]);
    bit = 15 - bit;
    let lfe = (word >> bit) & 1 == 1;
    Some((RATES[(h[4] >> 6) as usize] >> bsid.saturating_sub(8), Ac3Decoder::out_channels(acmod, lfe), len))
}

/// Whether the first sync frame in `d` is E-AC-3, and the sample frames it
/// holds (1536 for AC-3; 256 per block for E-AC-3).
pub fn frame_kind(d: &[u8]) -> (bool, usize) {
    let Some(i) = d.windows(2).take(64).position(|w| w == [0x0B, 0x77]) else { return (false, 1536) };
    match d.get(i..i + 6) {
        Some(h) if h[5] >> 3 > 10 => (true, 256 * if h[4] >> 6 == 3 { 6 } else { [1, 2, 3, 6][((h[4] >> 4) & 3) as usize] }),
        _ => (false, 1536),
    }
}

/// The sync frames in a packet of a video file's AC-3 / E-AC-3 stream that
/// are decoded (E-AC-3: independent substream 0 only): (start, length,
/// sample frames).
fn packet_frames(d: &[u8]) -> Vec<(usize, usize, usize)> {
    let mut v = Vec::new();
    let mut i = 0;
    while i + 7 <= d.len() {
        if d[i] != 0x0B || d[i + 1] != 0x77 {
            i += 1;
            continue;
        }
        let e = d[i + 5] >> 3 > 10;
        let Some((len, decode_it)) = (if e { eac3::frame_info(&d[i..]) } else { frame_bytes(d[i + 4] >> 6, d[i + 4] & 63).map(|l| (l, true)) }) else {
            i += 1;
            continue;
        };
        if i + len > d.len() {
            break;
        }
        if decode_it {
            let blocks = if e && d[i + 4] >> 6 != 3 { [1, 2, 3, 6][((d[i + 4] >> 4) & 3) as usize] } else { 6 };
            v.push((i, len, 256 * blocks));
        }
        i += len.max(1);
    }
    v
}

/// The sample frames a packet holds (see `packet_frames`).
pub fn packet_samples(d: &[u8]) -> usize {
    packet_frames(d).iter().map(|f| f.2).sum()
}

impl Ac3Decoder {
    /// Every frame of a packet, interleaved samples (WAV order) appended to
    /// `out`, silence for one that fails. The channel count, or the first
    /// error (ENHANCED_COUPLING among them).
    pub fn decode_packet(&mut self, d: &[u8], out: &mut Vec<f32>) -> Result<u16, String> {
        let mut ch: Option<u16> = None;
        let mut failed = None;
        for (i, len, n) in packet_frames(d) {
            let before = out.len();
            match self.decode_frame(&d[i..i + len], out) {
                Ok((_, c)) => ch = Some(c),
                Err(e) if e == ENHANCED_COUPLING => return Err(e),
                Err(e) => {
                    out.truncate(before);
                    out.resize(before + n * ch.unwrap_or(2) as usize, 0.0);
                    failed = Some(e);
                }
            }
        }
        ch.ok_or_else(|| failed.unwrap_or_else(|| "no AC-3 frames".into()))
    }
}

/// Decodes a whole AC-3 or E-AC-3 elementary stream (sync frames back to back, any
/// junk between them skipped). Returns (rate, channels, interleaved samples).
pub fn decode(d: &[u8]) -> Result<(u32, u16, Vec<f32>), String> {
    let mut dec = Ac3Decoder::new();
    let mut out = Vec::new();
    let mut fmt: Option<(u32, u16)> = None;
    let mut enhanced = false;
    let mut i = 0;
    while i + 7 <= d.len() {
        if d[i] != 0x0B || d[i + 1] != 0x77 {
            i += 1;
            continue;
        }
        // E-AC-3: only independent substream 0 is decoded (3.8.2).
        let (len, decode_it) = if d[i + 5] >> 3 > 10 {
            match eac3::frame_info(&d[i..]) {
                Some(x) => x,
                None => {
                    i += 1;
                    continue;
                }
            }
        } else {
            match frame_bytes(d[i + 4] >> 6, d[i + 4] & 63) {
                Some(l) => (l, true),
                None => {
                    i += 1;
                    continue;
                }
            }
        };
        if i + len > d.len() {
            break;
        }
        if !decode_it {
            i += len;
            continue;
        }
        let before = out.len();
        match dec.decode_frame(&d[i..i + len], &mut out) {
            Ok((rate, ch)) => {
                match fmt {
                    None => fmt = Some((rate, ch)),
                    // A change of layout mid-stream: keep the first one's shape.
                    Some((_, c)) if c != ch => {
                        let frame: Vec<f32> = out[before..].to_vec();
                        out.truncate(before);
                        out.extend(refold(&frame, ch as usize, c as usize));
                    }
                    _ => {}
                }
                i += len;
            }
            Err(e) => {
                enhanced |= e == ENHANCED_COUPLING;
                out.truncate(before);
                // Lost frame: keep the time line with silence.
                if let Some((_, c)) = fmt {
                    // (E-AC-3 frames can be shorter; their block count is in the header.)
                    let blocks = if d[i + 5] >> 3 > 10 && d[i + 4] >> 6 != 3 { [1, 2, 3, 6][((d[i + 4] >> 4) & 3) as usize] } else { 6 };
                    out.resize(before + 256 * blocks * c as usize, 0.0);
                }
                i += len.max(1);
            }
        }
    }
    // Enhanced coupling anywhere: the whole stream goes to another decoder
    // (Windows' Dolby decoder may have it), else the user is told.
    if enhanced {
        return Err(ENHANCED_COUPLING.into());
    }
    let (rate, ch) = fmt.ok_or("no AC-3 frames")?;
    Ok((rate, ch, out))
}

/// Samples of `from` channels (WAV order) as `to` channels.
fn refold(s: &[f32], from: usize, to: usize) -> Vec<f32> {
    let mut o = Vec::with_capacity(s.len() / from.max(1) * to);
    for f in s.chunks_exact(from.max(1)) {
        let (l, r) = match from {
            1 => (f[0], f[0]),
            2 => (f[0], f[1]),
            _ => (f[0] + 0.707 * f[2] + 0.707 * f[4], f[1] + 0.707 * f[2] + 0.707 * f[5]),
        };
        match to {
            1 => o.push((l + r) * 0.5),
            2 => o.extend([l, r]),
            _ => o.extend([l, r, 0.0, 0.0, 0.0, 0.0]),
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The computed window is Table 7.33's (to its 5 decimals).
    #[test]
    fn the_window_is_the_standards() {
        let w = kbd_window();
        // A few entries of Table 7.33.
        for (i, v) in [(0, 0.00014), (1, 0.00024), (50, 0.07261), (100, 0.44030), (128, 0.71150), (130, 0.72877), (200, 0.99558), (255, 1.00000)] {
            assert!((w[i] - v).abs() < 6e-6, "w[{i}] = {} not {v}", w[i]);
        }
        // Princen-Bradley: w[n]^2 + w[255 - n]^2 = 1.
        for n in 0..256 {
            assert!((w[n] * w[n] + w[255 - n] * w[255 - n] - 1.0).abs() < 1e-9);
        }
    }

    /// The forward transform of 8.2.3.2 (long and the two short halves)
    /// followed by our inverse, window and overlap-add gives the input back.
    #[test]
    fn the_transform_reconstructs() {
        let im = Imdct::new();
        let w512: Vec<f64> = (0..512).map(|n| if n < 256 { im.win[n] } else { im.win[511 - n] }).collect();
        let sig: Vec<f64> = (0..256 * 8).map(|n| ((n as f64 * 0.031).sin() * 0.4 + (n as f64 * 0.27).cos() * 0.2) * if n % 97 == 0 { 2.0 } else { 1.0 }).collect();
        for pattern in [[false; 7], [true; 7], [false, true, false, true, true, false, false]] {
            let mut delay = [0f64; 256];
            let mut out = Vec::new();
            for blk in 0..7 {
                let x: Vec<f64> = (0..512).map(|n| sig[blk * 256 + n] * w512[n]).collect();
                let mut c = [0f32; 256];
                if !pattern[blk] {
                    let nn = 512.0;
                    for (k, ck) in c.iter_mut().enumerate() {
                        let mut s = 0.0;
                        for (n, xv) in x.iter().enumerate() {
                            s += xv * (2.0 * std::f64::consts::PI / (4.0 * nn) * (2 * n + 1) as f64 * (2 * k + 1) as f64 + std::f64::consts::PI / 4.0 * (2 * k + 1) as f64).cos();
                        }
                        *ck = (-2.0 / nn * s) as f32;
                    }
                } else {
                    // Two 256 transforms of the halves, interleaved (alpha -1, +1).
                    let nn = 256.0;
                    for (half, alpha) in [(0usize, -1.0f64), (1, 1.0)] {
                        for k in 0..128 {
                            let mut s = 0.0;
                            for n in 0..256 {
                                s += x[half * 256 + n] * (2.0 * std::f64::consts::PI / (4.0 * nn) * (2 * n + 1) as f64 * (2 * k + 1) as f64 + std::f64::consts::PI / 4.0 * (2 * k + 1) as f64 * (1.0 + alpha)).cos();
                            }
                            c[2 * k + half] = (-2.0 / nn * s) as f32;
                        }
                    }
                }
                let mut buf = [0f64; 512];
                im.run(&c, pattern[blk], &mut buf);
                for n in 0..256 {
                    out.push(2.0 * (buf[n] + delay[n]));
                    delay[n] = buf[256 + n];
                }
            }
            // Output block b is input samples 256 * b .. (the first is half made).
            let mut worst = 0f64;
            for blk in 1..7 {
                for n in 0..256 {
                    worst = worst.max((out[blk * 256 + n] - sig[blk * 256 + n]).abs());
                }
            }
            assert!(worst < 1e-4, "{pattern:?}: off by {worst}");
        }
    }

    /// TIEPHOID_AC3_FILE=<raw .ac3>, TIEPHOID_AC3_NODITH_OUT=<file>: the same
    /// stream with every dither flag cleared (so two decoders can be compared
    /// sample for sample: dither is random by design).
    #[test]
    fn writes_a_stream_without_dither() {
        let (Ok(p), Ok(o)) = (std::env::var("TIEPHOID_AC3_FILE"), std::env::var("TIEPHOID_AC3_NODITH_OUT")) else { return };
        let mut d = std::fs::read(&p).unwrap();
        let mut dec = Ac3Decoder::new();
        let mut i = 0;
        let mut out = Vec::new();
        while i + 7 <= d.len() {
            if d[i] != 0x0B || d[i + 1] != 0x77 {
                i += 1;
                continue;
            }
            let len = frame_bytes(d[i + 4] >> 6, d[i + 4] & 63).unwrap();
            DITH_BITS.with(|v| v.borrow_mut().clear());
            dec.decode_frame(&d[i..i + len], &mut out).unwrap();
            for bit in DITH_BITS.with(|v| v.borrow().clone()) {
                d[i + bit / 8] &= !(0x80 >> (bit % 8));
            }
            i += len;
        }
        std::fs::write(o, d).unwrap();
    }

    /// TIEPHOID_AC3_FILE=<raw .ac3>, TIEPHOID_AC3_REF=<f32le from ffmpeg>: the
    /// decode against the reference (signal to difference, dB).
    #[test]
    fn matches_the_reference_decoder() {
        let Ok(p) = std::env::var("TIEPHOID_AC3_FILE") else { return };
        let d = std::fs::read(&p).unwrap();
        let t0 = std::time::Instant::now();
        let (rate, ch, s) = decode(&d).unwrap();
        let secs = s.len() as f64 / ch as f64 / rate as f64;
        eprintln!("{rate} Hz, {ch} channels, {secs:.1} s in {:.0} ms", t0.elapsed().as_secs_f64() * 1e3);
        if let Ok(o) = std::env::var("TIEPHOID_AC3_OUT") {
            std::fs::write(o, s.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        let Ok(r) = std::env::var("TIEPHOID_AC3_REF") else { return };
        let rb = std::fs::read(r).unwrap();
        let refs: Vec<f32> = rb.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let rch: usize = std::env::var("TIEPHOID_AC3_REF_CH").ok().and_then(|v| v.parse().ok()).unwrap_or(ch as usize);
        assert_eq!(rch, ch as usize, "channel count");
        let n = s.len().min(refs.len());
        let (mut sig, mut err) = (0f64, 0f64);
        let mut worst = 0f32;
        for i in 0..n {
            sig += (refs[i] as f64).powi(2);
            err += ((s[i] - refs[i]) as f64).powi(2);
            worst = worst.max((s[i] - refs[i]).abs());
        }
        let snr = 10.0 * (sig / err.max(1e-30)).log10();
        eprintln!("{n} samples (ours {}, ref {}): {snr:.1} dB, largest difference {worst:.2e}", s.len(), refs.len());
        assert!(snr > 60.0);
    }
}

#[cfg(test)]
mod in_files {
    /// TIEPHOID_AC3_IN=<video or .ac3 file>, TIEPHOID_AC3_IN_REF=<stereo f32le at
    /// 48 kHz from ffmpeg>: Tiephoid's whole audio path (container, our AC-3
    /// decoder, the fold to stereo) on a file, against the reference.
    #[test]
    fn decodes_ac3_inside_files() {
        let Ok(f) = std::env::var("TIEPHOID_AC3_IN") else { return };
        let p = std::path::Path::new(&f);
        let info = crate::media::probe(p).unwrap();
        let st = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Audio).unwrap();
        eprintln!("{:?} {:?} {} Hz {} ch, {:.2} s", info.container, st.codec, st.sample_rate, st.channels, info.duration);
        let prog = std::sync::atomic::AtomicU32::new(0);
        let pcm = crate::media::audio::decode_stream(p, st.index, 48000, &prog, &std::sync::atomic::AtomicBool::new(false)).unwrap();
        let mut s = vec![0i16; pcm.frames() * 2];
        pcm.read(0, &mut s);
        eprintln!("{} stereo frames at {} Hz", s.len() / 2, pcm.rate);
        let Ok(r) = std::env::var("TIEPHOID_AC3_IN_REF") else { return };
        let rb = std::fs::read(r).unwrap();
        let refs: Vec<f32> = rb.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        // Best alignment within a few ms (containers' first time stamps differ).
        let mut best = (f64::MAX, 0i64);
        for lag in -400i64..=400 {
            let mut e = 0f64;
            for i in (20000..120000).step_by(7) {
                let j = i as i64 + lag * 2;
                if j < 0 || j as usize >= s.len() || i >= refs.len() {
                    continue;
                }
                e += ((s[j as usize] as f64 / 32768.0) - refs[i] as f64).powi(2);
            }
            if e < best.0 {
                best = (e, lag);
            }
        }
        let (mut sig, mut err) = (0f64, 0f64);
        for i in 0..refs.len().min(s.len()) {
            let j = i as i64 + best.1 * 2;
            if j < 0 || j as usize >= s.len() {
                continue;
            }
            sig += (refs[i] as f64).powi(2);
            err += ((s[j as usize] as f64 / 32768.0) - refs[i] as f64).powi(2);
        }
        eprintln!("offset {} frames, {:.1} dB", best.1, 10.0 * (sig / err.max(1e-30)).log10());
    }
}
