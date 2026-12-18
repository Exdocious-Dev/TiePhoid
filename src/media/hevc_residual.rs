// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC residual_coding (H.265 7.3.8.11) with its context selection
//! (9.3.4.2.4 - 9.3.4.2.7) and binarisations (9.3.3). Part of the HEVC
//! decoder; written, compiled and unit-checked, but NOT yet verified against
//! a real stream (that needs the coding tree: see the internal HEVC notes).


use super::hevc::{scan, Cabac, Ctx};

/// What residual_coding needs from the coding unit and parameter sets.
#[derive(Default)]
pub struct ResidualParams {
    pub log2_size: u32,
    /// 0 luma, 1 cb, 2 cr.
    pub c_idx: u32,
    /// 0 diagonal, 1 horizontal, 2 vertical (from the intra mode, 7.4.9.11).
    pub scan_idx: usize,
    pub transform_skip_enabled: bool,
    pub transquant_bypass: bool,
    pub sign_data_hiding: bool,
    // Range extension (all off in version 1 streams):
    /// Log2MaxTransformSkipSize (2 without the range extension).
    pub log2_max_ts: u32,
    /// transform_skip_context_enabled_flag.
    pub ts_context: bool,
    /// An inter CU with explicit_rdpcm_enabled_flag: the flags may follow.
    pub explicit_rdpcm: bool,
    /// An intra CU with implicit_rdpcm_enabled_flag and mode 10 or 26 (no sign
    /// hiding when its residual is transform-skipped or bypassed).
    pub implicit_rdpcm: bool,
    pub persistent_rice: bool,
    pub bypass_alignment: bool,
    /// log2TransformRange when extended precision is on (limited EGk), else 0.
    pub ext_range: u32,
}

/// What residual_coding found besides the levels.
#[derive(Clone, Copy, Default)]
pub struct Coded {
    pub transform_skip: bool,
    /// explicit_rdpcm_flag set: Some(explicit_rdpcm_dir_flag).
    pub explicit_rdpcm: Option<u8>,
}

/// scanIdx for an intra TU (7.4.9.11): modes 6..14 vertical, 22..30 horizontal,
/// for 4x4 blocks and 8x8 luma (4:2:0).
/// `full_chroma`: 4:4:4, where 8x8 chroma blocks follow the mode too.
pub fn intra_scan_idx(log2_size: u32, c_idx: u32, mode: u32, full_chroma: bool) -> usize {
    if log2_size == 2 || (log2_size == 3 && (c_idx == 0 || full_chroma)) {
        if (6..=14).contains(&mode) {
            return 2;
        }
        if (22..=30).contains(&mode) {
            return 1;
        }
    }
    0
}

/// ctxIdxMap for 4x4 sig_coeff_flag (9-50).
const CTX_IDX_MAP: [usize; 16] = [0, 1, 4, 5, 2, 3, 4, 5, 6, 6, 8, 8, 7, 7, 8, 8];

/// last_sig_coeff_{x,y}_prefix: TR, cMax = 2 * log2 - 1, contexts by bin (9.3.4.2.3).
fn last_prefix(c: &mut Cabac, base: usize, log2: u32, c_idx: u32) -> u32 {
    let (off, shift) = if c_idx == 0 { (3 * (log2 - 2) + ((log2 - 1) >> 2), (log2 + 1) >> 2) } else { (15, log2 - 2) };
    let max = (log2 << 1) - 1;
    let mut v = 0;
    while v < max && c.decision(base + (off + (v >> shift)) as usize) == 1 {
        v += 1;
    }
    v
}

/// The position from a last_sig_coeff prefix and its suffix (7-79).
fn last_pos(c: &mut Cabac, prefix: u32) -> u32 {
    if prefix > 3 {
        let len = (prefix >> 1) - 1;
        (1 << len) * (2 + (prefix & 1)) + c.bypass_bits(len)
    } else {
        prefix
    }
}

/// coeff_abs_level_remaining (9.3.3.11): Rice prefix up to 3, then Exp-Golomb
/// of order rice + 1 (limited, 9.3.3.4, when `ext_range` (extended precision) is set).
fn abs_level_remaining(c: &mut Cabac, rice: u32, ext_range: u32) -> u32 {
    // Ones: 4 for the TR prefix, then the EGk prefix extension (limited to
    // 28 - log2TransformRange with extended precision, where no 0 ends it).
    let max_ones = if ext_range > 0 { 4 + 28 - ext_range } else { 32 };
    let mut prefix = 0;
    while prefix < max_ones && c.bypass() == 1 {
        prefix += 1;
    }
    if prefix <= 3 {
        return (prefix << rice) + c.bypass_bits(rice);
    }
    let pel = prefix - 4;
    let k = rice + 1;
    let len = if ext_range > 0 && prefix == max_ones { ext_range } else { pel + k };
    let base = (4u64 << rice) + (((1u64 << pel) - 1) << k);
    (base + c.bypass_bits(len) as u64).min(u32::MAX as u64) as u32
}

/// Decodes one transform block's coefficient levels into `out` (raster,
/// n x n, n = 1 << log2_size). Returns transform_skip_flag.
pub fn residual_coding(c: &mut Cabac, p: &ResidualParams, out: &mut [i32]) -> Coded {
    let log2 = p.log2_size;
    let n = 1usize << log2;
    out[..n * n].iter_mut().for_each(|v| *v = 0);
    let chroma = p.c_idx > 0;
    let mut transform_skip = false;
    if p.transform_skip_enabled && !p.transquant_bypass && log2 <= p.log2_max_ts.max(2) {
        transform_skip = c.decision(if chroma { Ctx::TransformSkipChroma } else { Ctx::TransformSkipLuma } as usize) == 1;
    }
    // explicit_rdpcm_flag / _dir_flag (inter CUs, transform skip or bypass).
    let mut explicit_rdpcm = None;
    if p.explicit_rdpcm && (transform_skip || p.transquant_bypass) && c.decision(Ctx::ExplicitRdpcm as usize + chroma as usize) == 1 {
        explicit_rdpcm = Some(c.decision(Ctx::ExplicitRdpcmDir as usize + chroma as usize) as u8);
    }
    // Transform skip contexts: one sig_coeff_flag context for such blocks (9-40).
    let ts_ctx = p.ts_context && (transform_skip || p.transquant_bypass);
    // Rice state (persistent Rice adaptation): sbType (9-20, 9-21).
    let sb_type = 2 * (!chroma) as usize + (transform_skip || p.transquant_bypass) as usize;
    let no_hiding = p.transquant_bypass || (p.implicit_rdpcm && transform_skip) || explicit_rdpcm.is_some();
    // Last significant position.
    let px = last_prefix(c, Ctx::LastXPrefix as usize, log2, p.c_idx);
    let py = last_prefix(c, Ctx::LastYPrefix as usize, log2, p.c_idx);
    let mut last_x = last_pos(c, px) as usize;
    let mut last_y = last_pos(c, py) as usize;
    if p.scan_idx == 2 {
        std::mem::swap(&mut last_x, &mut last_y);
    }
    let sb_n = n >> 2; // sub-blocks per side
    let sb_scan = scan(sb_n, p.scan_idx);
    let pos_scan = scan(4, p.scan_idx);
    // Find the sub-block and position of the last coefficient.
    let mut last_sb = 0;
    let mut last_pos_in = 0;
    'find: for (i, &(xs, ys)) in sb_scan.iter().enumerate() {
        for (k, &(xp, yp)) in pos_scan.iter().enumerate() {
            if xs * 4 + xp == last_x && ys * 4 + yp == last_y {
                last_sb = i;
                last_pos_in = k;
                break 'find;
            }
        }
    }
    let mut csbf = vec![false; sb_n * sb_n];
    let mut greater1_ctx_state = 1u32; // c1 carried between sub-blocks (0 = a level > 1 was seen)
    let mut first_sb = true;
    for i in (0..=last_sb).rev() {
        let (xs, ys) = sb_scan[i];
        // coded_sub_block_flag (inferred 1 for the first and last sub-blocks).
        let mut infer_dc = false;
        if i < last_sb && i > 0 {
            let right = xs + 1 < sb_n && csbf[ys * sb_n + xs + 1];
            let below = ys + 1 < sb_n && csbf[(ys + 1) * sb_n + xs];
            let inc = (right || below) as usize + if chroma { 2 } else { 0 };
            csbf[ys * sb_n + xs] = c.decision(Ctx::CodedSubBlock as usize + inc) == 1;
            infer_dc = true;
        } else {
            csbf[ys * sb_n + xs] = true;
        }
        // sig_coeff_flag.
        let mut sig = [false; 16];
        let mut nsig = 0;
        let start = if i == last_sb {
            sig[last_pos_in] = true;
            nsig = 1;
            last_pos_in as i32 - 1
        } else {
            15
        };
        let prev_csbf = {
            let right = xs + 1 < sb_n && csbf[ys * sb_n + xs + 1];
            let below = ys + 1 < sb_n && csbf[(ys + 1) * sb_n + xs];
            right as usize | ((below as usize) << 1)
        };
        if csbf[ys * sb_n + xs] {
            let mut k = start;
            while k >= 0 {
                let ku = k as usize;
                let (xp, yp) = pos_scan[ku];
                let (xc, yc) = (xs * 4 + xp, ys * 4 + yp);
                if ku > 0 || !infer_dc {
                    let sig_ctx = if ts_ctx {
                        if chroma { 16 } else { 42 }
                    } else if log2 == 2 {
                        CTX_IDX_MAP[(yc << 2) + xc]
                    } else if xc + yc == 0 {
                        0
                    } else {
                        let mut s = match prev_csbf {
                            0 => {
                                if xp + yp == 0 {
                                    2
                                } else if xp + yp < 3 {
                                    1
                                } else {
                                    0
                                }
                            }
                            1 => [2, 1, 0, 0][yp],
                            2 => [2, 1, 0, 0][xp],
                            _ => 2,
                        };
                        if !chroma {
                            if (xs, ys) != (0, 0) {
                                s += 3;
                            }
                            s += if log2 == 3 { if p.scan_idx == 0 { 9 } else { 15 } } else { 21 };
                        } else {
                            s += if log2 == 3 { 9 } else { 12 };
                        }
                        s
                    };
                    let inc = if chroma { 27 + sig_ctx } else { sig_ctx };
                    if c.decision(Ctx::SigCoeff as usize + inc) == 1 {
                        sig[ku] = true;
                        nsig += 1;
                        infer_dc = false;
                    }
                } else {
                    // The DC of a coded sub-block with nothing else is inferred significant.
                    sig[0] = true;
                    nsig += 1;
                }
                k -= 1;
            }
        }
        if nsig == 0 {
            continue;
        }
        // Levels: greater1 (first 8), greater2 (first greater1), signs, remaining.
        let mut ctx_set = if i == 0 || chroma { 0 } else { 2 };
        if !first_sb && greater1_ctx_state == 0 {
            ctx_set += 1;
        }
        first_sb = false;
        let mut g1ctx = 1u32;
        let mut g1 = [false; 16];
        let mut g2 = [false; 16];
        let mut num_g1 = 0;
        let mut last_g1_pos: i32 = -1;
        // escapeDataPresent: a coeff_abs_level_remaining will follow (for bypass alignment).
        let mut escape = false;
        let (mut first_sig, mut last_sig) = (16i32, -1i32);
        for k in (0..16).rev() {
            if !sig[k] {
                continue;
            }
            if last_sig < 0 {
                last_sig = k as i32;
            }
            first_sig = k as i32;
            if num_g1 < 8 {
                let inc = ctx_set * 4 + g1ctx.min(3) + if chroma { 16 } else { 0 };
                g1[k] = c.decision(Ctx::Greater1 as usize + inc as usize) == 1;
                num_g1 += 1;
                if g1[k] {
                    g1ctx = 0;
                    if last_g1_pos < 0 {
                        last_g1_pos = k as i32;
                    } else {
                        escape = true;
                    }
                } else if g1ctx > 0 {
                    g1ctx += 1;
                }
            } else {
                escape = true;
            }
        }
        greater1_ctx_state = g1ctx;
        if last_g1_pos >= 0 {
            let inc = ctx_set + if chroma { 4 } else { 0 };
            g2[last_g1_pos as usize] = c.decision(Ctx::Greater2 as usize + inc as usize) == 1;
            escape |= g2[last_g1_pos as usize];
        }
        if p.bypass_alignment && escape {
            c.align();
        }
        let sign_hidden = p.sign_data_hiding && !no_hiding && last_sig - first_sig > 3;
        let mut signs = [false; 16];
        for k in (0..16).rev() {
            if sig[k] && (!sign_hidden || k as i32 != first_sig) {
                signs[k] = c.bypass() == 1;
            }
        }
        let mut num_sig = 0;
        let mut sum_abs = 0i64;
        let mut rice = if p.persistent_rice { (c.stat[sb_type] / 4).min(24) } else { 0 };
        let mut first_rem = true;
        for k in (0..16).rev() {
            if !sig[k] {
                continue;
            }
            let base = 1 + g1[k] as u32 + g2[k] as u32;
            let threshold = if num_sig < 8 { if k as i32 == last_g1_pos { 3 } else { 2 } } else { 1 };
            let mut abs = base;
            if base == threshold {
                let rem = abs_level_remaining(c, rice, p.ext_range);
                abs = base.saturating_add(rem);
                if p.persistent_rice && first_rem {
                    // StatCoeff update on the sub-block's first remaining level (9-23).
                    let st = &mut c.stat[sb_type];
                    if rem >= (3 << (*st / 4)) {
                        *st += 1;
                    } else if 2 * rem < (1 << (*st / 4)) && *st > 0 {
                        *st -= 1;
                    }
                }
                first_rem = false;
                if abs > 3 * (1u32 << rice) {
                    // (Unbounded with persistent Rice adaptation; levels stay below 2^22.)
                    rice = if p.persistent_rice { (rice + 1).min(24) } else { (rice + 1).min(4) };
                }
            }
            let (xp, yp) = pos_scan[k];
            let (xc, yc) = (xs * 4 + xp, ys * 4 + yp);
            let mut v = abs as i32;
            if signs[k] {
                v = -v;
            }
            sum_abs += abs as i64;
            if sign_hidden && k as i32 == first_sig && sum_abs % 2 == 1 {
                v = -v;
            }
            out[yc * n + xc] = v;
            num_sig += 1;
        }
    }
    Coded { transform_skip, explicit_rdpcm }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_index_rules() {
        assert_eq!(intra_scan_idx(2, 0, 10, false), 2, "horizontal-ish modes scan vertically");
        assert_eq!(intra_scan_idx(2, 0, 26, false), 1);
        assert_eq!(intra_scan_idx(3, 1, 10, false), 0, "8x8 chroma always diagonal (4:2:0)");
        assert_eq!(intra_scan_idx(4, 0, 10, false), 0);
    }

    #[test]
    fn decodes_without_panicking_on_any_input() {
        // Random bits: whatever comes out stays inside the block (fuzz-style check).
        let mut seed = 7u32;
        let data: Vec<u8> = (0..4096)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (seed >> 16) as u8
            })
            .collect();
        for log2 in 2..=5u32 {
            for c_idx in 0..2u32 {
                if c_idx > 0 && log2 == 5 {
                    continue;
                }
                let mut c = Cabac::new(&data, 0, 30);
                let mut out = vec![0; 1024];
                let p = ResidualParams { log2_size: log2, c_idx, scan_idx: 0, transform_skip_enabled: true, transquant_bypass: false, sign_data_hiding: true, ..Default::default() };
                residual_coding(&mut c, &p, &mut out);
                assert!(out[(1 << (2 * log2))..].iter().all(|&v| v == 0));
            }
        }
    }
}
