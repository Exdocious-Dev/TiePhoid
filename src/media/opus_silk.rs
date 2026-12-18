// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The SILK layer of Opus (RFC 6716 4.2, with the RFC 8251 fixes): speech
//! frames and the low band of hybrid frames, in the reference decoder's
//! fixed-point arithmetic, resampled to 48 kHz the way libopus does it.

use super::opus::Ec;
use super::opus_silk_tables::*;

// ---------------------------------------------------------------------------
// Fixed-point helpers (the reference's macros, exactly)

#[inline]
fn smulwb(a: i32, b: i32) -> i32 {
    let b = b as i16 as i32;
    (a >> 16).wrapping_mul(b).wrapping_add(((a & 0xFFFF) * b) >> 16)
}
#[inline]
fn smlawb(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(smulwb(b, c))
}
#[inline]
fn smulbb(a: i32, b: i32) -> i32 {
    (a as i16 as i32) * (b as i16 as i32)
}
#[inline]
fn smlabb(a: i32, b: i32, c: i32) -> i32 {
    a.wrapping_add(smulbb(b, c))
}
#[inline]
fn rshift_round(a: i32, s: u32) -> i32 {
    if s == 1 {
        (a >> 1) + (a & 1)
    } else {
        ((a >> (s - 1)) + 1) >> 1
    }
}
#[inline]
fn rshift_round64(a: i64, s: u32) -> i64 {
    if s == 1 {
        (a >> 1) + (a & 1)
    } else {
        ((a >> (s - 1)) + 1) >> 1
    }
}
#[inline]
fn smulww(a: i32, b: i32) -> i32 {
    smulwb(a, b).wrapping_add(a.wrapping_mul(rshift_round(b, 16)))
}
#[inline]
fn smlaww(a: i32, b: i32, c: i32) -> i32 {
    smlawb(a, b, c).wrapping_add(b.wrapping_mul(rshift_round(c, 16)))
}
#[inline]
fn smmul(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64) >> 32) as i32
}
#[inline]
fn sat16(a: i32) -> i32 {
    a.clamp(-32768, 32767)
}
#[inline]
fn clz32(a: i32) -> i32 {
    (a as u32).leading_zeros() as i32
}
#[inline]
fn lshift(a: i32, s: u32) -> i32 {
    ((a as u32) << s) as i32
}
fn lshift_sat32(a: i32, s: u32) -> i32 {
    lshift(a.clamp(i32::MIN >> s, i32::MAX >> s), s)
}
fn ror32(a: i32, rot: i32) -> i32 {
    let x = a as u32;
    if rot == 0 {
        a
    } else if rot < 0 {
        let m = (-rot) as u32;
        x.rotate_left(m) as i32
    } else {
        let r = rot as u32;
        x.rotate_right(r) as i32
    }
}

fn clz_frac(x: i32) -> (i32, i32) {
    let lz = clz32(x);
    (lz, ror32(x, 24 - lz) & 0x7f)
}

fn sqrt_approx(x: i32) -> i32 {
    if x <= 0 {
        return 0;
    }
    let (lz, frac) = clz_frac(x);
    let mut y = if lz & 1 != 0 { 32768 } else { 46214 };
    y >>= lz >> 1;
    smlawb(y, y, smulbb(213, frac))
}

fn div32_varq(a32: i32, b32: i32, qres: i32) -> i32 {
    let a_headrm = clz32(a32.abs()) - 1;
    let mut a_nrm = lshift(a32, a_headrm as u32);
    let b_headrm = clz32(b32.abs()) - 1;
    let b_nrm = lshift(b32, b_headrm as u32);
    let b_inv = (i32::MAX >> 2) / (b_nrm >> 16);
    let mut result = smulwb(a_nrm, b_inv);
    a_nrm = a_nrm.wrapping_sub(lshift(smmul(b_nrm, result), 3));
    result = smlawb(result, a_nrm, b_inv);
    let ls = 29 + a_headrm - b_headrm - qres;
    if ls < 0 {
        lshift_sat32(result, (-ls) as u32)
    } else if ls < 32 {
        result >> ls
    } else {
        0
    }
}

fn inverse32_varq(b32: i32, qres: i32) -> i32 {
    let b_headrm = clz32(b32.abs()) - 1;
    let b_nrm = lshift(b32, b_headrm as u32);
    let b_inv = (i32::MAX >> 2) / (b_nrm >> 16);
    let mut result = lshift(b_inv, 16);
    let err = lshift((1 << 29) - smulwb(b_nrm, b_inv), 3);
    result = smlaww(result, err, b_inv);
    let ls = 61 - b_headrm - qres;
    if ls <= 0 {
        lshift_sat32(result, (-ls) as u32)
    } else if ls < 32 {
        result >> ls
    } else {
        0
    }
}

fn log2lin(in_log: i32) -> i32 {
    if in_log < 0 {
        return 0;
    }
    let mut out = 1i32 << (in_log >> 7);
    let frac = in_log & 0x7F;
    let t = smlawb(frac, smulbb(frac, 128 - frac), -174);
    if in_log < 2048 {
        out += (out * t) >> 7;
    } else {
        out = out.wrapping_add((out >> 7).wrapping_mul(t));
    }
    out
}

// ---------------------------------------------------------------------------
// Constants

const MAX_LPC_ORDER: usize = 16;
const LTP_ORDER: usize = 5;
const MAX_FRAME_LENGTH: usize = 320;
const MAX_SUB_FRAME_LENGTH: usize = 80;
const TYPE_NO_VOICE_ACTIVITY: i32 = 0;
const TYPE_VOICED: i32 = 2;
const CODE_INDEPENDENTLY: i32 = 0;
const CODE_INDEPENDENTLY_NO_LTP_SCALING: i32 = 1;
const CODE_CONDITIONALLY: i32 = 2;
const QUANT_LEVEL_ADJUST_Q10: i32 = 80;
const NLSF_QUANT_MAX_AMPLITUDE: i32 = 4;
const N_RATE_LEVELS: usize = 10;
const MAX_PULSES: i32 = 16;
const N_LEVELS_QGAIN: i32 = 64;
const MIN_DELTA_GAIN_QUANT: i32 = -4;
const MAX_DELTA_GAIN_QUANT: i32 = 36;
const GAIN_OFFSET: i32 = (2 * 128) / 6 + 16 * 128;
const INV_SCALE_Q16: i32 = (65536 * (((88 - 2) * 128) / 6)) / (N_LEVELS_QGAIN - 1);
const STEREO_INTERP_LEN_MS: i32 = 8;
/// Quantization offsets [signal type >> 1][offset type]: unvoiced (100, 240), voiced (32, 100).
const SILK_QUANTIZATION_OFFSETS_Q10: [i16; 4] = [100, 240, 32, 100];

struct NlsfCb {
    order: usize,
    step_q16: i32,
    cb1: &'static [u8],
    cb1_icdf: &'static [u8],
    pred: &'static [u8],
    ec_sel: &'static [u8],
    ec_icdf: &'static [u8],
    delta_min: &'static [i16],
}

const CB_NB_MB: NlsfCb = NlsfCb { order: 10, step_q16: 11796, cb1: &SILK_NLSF_CB1_NB_MB_Q8, cb1_icdf: &SILK_NLSF_CB1_ICDF_NB_MB, pred: &SILK_NLSF_PRED_NB_MB_Q8, ec_sel: &SILK_NLSF_CB2_SELECT_NB_MB, ec_icdf: &SILK_NLSF_CB2_ICDF_NB_MB, delta_min: &SILK_NLSF_DELTA_MIN_NB_MB_Q15 };
const CB_WB: NlsfCb = NlsfCb { order: 16, step_q16: 9830, cb1: &SILK_NLSF_CB1_WB_Q8, cb1_icdf: &SILK_NLSF_CB1_ICDF_WB, pred: &SILK_NLSF_PRED_WB_Q8, ec_sel: &SILK_NLSF_CB2_SELECT_WB, ec_icdf: &SILK_NLSF_CB2_ICDF_WB, delta_min: &SILK_NLSF_DELTA_MIN_WB_Q15 };

fn icdf(ec: &mut Ec, t: &[u8]) -> i32 {
    ec.icdf(t, 8) as i32
}

// ---------------------------------------------------------------------------
// Resampler (fs_in 8 / 12 / 16 kHz up to 48 kHz: 2x all-pass IIR + FIR)

#[derive(Clone)]
struct Resampler {
    s_iir: [i32; 6],
    s_fir: [i16; 8],
    delay_buf: [i16; 48],
    input_delay: usize,
    fs_in_khz: usize,
    fs_out_khz: usize,
    batch: usize,
    inv_ratio_q16: i32,
}

impl Resampler {
    fn new(fs_in: i32, fs_out: i32) -> Resampler {
        let rate_id = |r: i32| ((((r >> 12) - (r > 16000) as i32) >> (r > 24000) as i32) - 1) as usize;
        let input_delay = DELAY_MATRIX_DEC[rate_id(fs_in) * 5 + rate_id(fs_out)] as usize;
        let up2x = 1;
        let mut inv = lshift((lshift(fs_in, 14 + up2x)) / fs_out, 2);
        while smulww(inv, fs_out) < lshift(fs_in, up2x) {
            inv += 1;
        }
        Resampler { s_iir: [0; 6], s_fir: [0; 8], delay_buf: [0; 48], input_delay, fs_in_khz: (fs_in / 1000) as usize, fs_out_khz: (fs_out / 1000) as usize, batch: (fs_in / 1000) as usize * 10, inv_ratio_q16: inv }
    }

    fn up2_hq(s: &mut [i32; 6], out: &mut [i16], inp: &[i16]) {
        let h0 = &SILK_RESAMPLER_UP2_HQ_0;
        let h1 = &SILK_RESAMPLER_UP2_HQ_1;
        for (k, &x) in inp.iter().enumerate() {
            let in32 = (x as i32) << 10;
            let y = in32 - s[0];
            let xx = smulwb(y, h0[0] as i32);
            let o1 = s[0] + xx;
            s[0] = in32 + xx;
            let y = o1 - s[1];
            let xx = smulwb(y, h0[1] as i32);
            let o2 = s[1] + xx;
            s[1] = o1 + xx;
            let y = o2 - s[2];
            let xx = smlawb(y, y, h0[2] as i32);
            let o1 = s[2] + xx;
            s[2] = o2 + xx;
            out[2 * k] = sat16(rshift_round(o1, 10)) as i16;
            let y = in32 - s[3];
            let xx = smulwb(y, h1[0] as i32);
            let o1 = s[3] + xx;
            s[3] = in32 + xx;
            let y = o1 - s[4];
            let xx = smulwb(y, h1[1] as i32);
            let o2 = s[4] + xx;
            s[4] = o1 + xx;
            let y = o2 - s[5];
            let xx = smlawb(y, y, h1[2] as i32);
            let o1 = s[5] + xx;
            s[5] = o2 + xx;
            out[2 * k + 1] = sat16(rshift_round(o1, 10)) as i16;
        }
    }

    fn iir_fir(&mut self, out: &mut Vec<i16>, inp: &[i16]) {
        let mut buf = vec![0i16; 2 * self.batch + 8];
        buf[..8].copy_from_slice(&self.s_fir);
        let inc = self.inv_ratio_q16;
        let fir = &SILK_RESAMPLER_FRAC_FIR_12;
        let mut inp = inp;
        let mut n_in;
        loop {
            n_in = inp.len().min(self.batch);
            Self::up2_hq(&mut self.s_iir, &mut buf[8..8 + 2 * n_in], &inp[..n_in]);
            let max_index = lshift(n_in as i32, 17);
            let mut idx = 0i32;
            while idx < max_index {
                let ti = smulwb(idx & 0xFFFF, 12) as usize;
                let b = &buf[(idx >> 16) as usize..];
                let c = |r: usize, k: usize| fir[r * 4 + k] as i32;
                let mut r = smulbb(b[0] as i32, c(ti, 0));
                r = smlabb(r, b[1] as i32, c(ti, 1));
                r = smlabb(r, b[2] as i32, c(ti, 2));
                r = smlabb(r, b[3] as i32, c(ti, 3));
                r = smlabb(r, b[4] as i32, c(11 - ti, 3));
                r = smlabb(r, b[5] as i32, c(11 - ti, 2));
                r = smlabb(r, b[6] as i32, c(11 - ti, 1));
                r = smlabb(r, b[7] as i32, c(11 - ti, 0));
                out.push(sat16(rshift_round(r, 15)) as i16);
                idx += inc;
            }
            inp = &inp[n_in..];
            if !inp.is_empty() {
                buf.copy_within(2 * n_in..2 * n_in + 8, 0);
            } else {
                break;
            }
        }
        self.s_fir.copy_from_slice(&buf[2 * n_in..2 * n_in + 8]);
    }

    fn run(&mut self, inp: &[i16]) -> Vec<i16> {
        let n_samples = self.fs_in_khz - self.input_delay;
        self.delay_buf[self.input_delay..self.fs_in_khz].copy_from_slice(&inp[..n_samples]);
        let mut out = Vec::with_capacity(inp.len() * self.fs_out_khz / self.fs_in_khz);
        let first: Vec<i16> = self.delay_buf[..self.fs_in_khz].to_vec();
        self.iir_fir(&mut out, &first);
        // (The last input_delay samples wait in delay_buf for the next call.)
        self.iir_fir(&mut out, &inp[n_samples..inp.len() - self.input_delay]);
        let d = self.input_delay;
        self.delay_buf[..d].copy_from_slice(&inp[inp.len() - d..]);
        out
    }
}

// ---------------------------------------------------------------------------
// Decoder state

#[derive(Clone, Default)]
struct Indices {
    signal_type: i32,
    quant_offset_type: i32,
    gains: [i32; 4],
    nlsf: [i32; 17],
    nlsf_interp_q2: i32,
    lag_index: i32,
    contour_index: i32,
    per_index: i32,
    ltp_index: [i32; 4],
    ltp_scale_index: i32,
    seed: i32,
}

#[derive(Clone)]
struct Chan {
    fs_khz: i32,
    fs_api: i32,
    nb_subfr: usize,
    subfr_length: usize,
    frame_length: usize,
    ltp_mem_length: usize,
    lpc_order: usize,
    prev_nlsf: [i32; 16],
    first_frame_after_reset: bool,
    lag_prev: i32,
    last_gain_index: i32,
    prev_signal_type: i32,
    out_buf: [i16; MAX_FRAME_LENGTH + 2 * MAX_SUB_FRAME_LENGTH],
    s_lpc_q14: [i32; MAX_LPC_ORDER],
    prev_gain_q16: i32,
    ec_prev_signal_type: i32,
    ec_prev_lag_index: i32,
    vad: [bool; 3],
    lbrr_flag: bool,
    lbrr: [bool; 3],
    frames_decoded: usize,
    frames_per_packet: usize,
    ind: Indices,
    resampler: Option<Resampler>,
}

impl Chan {
    fn new() -> Chan {
        Chan { fs_khz: 0, fs_api: 0, nb_subfr: 4, subfr_length: 0, frame_length: 0, ltp_mem_length: 0, lpc_order: 0, prev_nlsf: [0; 16], first_frame_after_reset: true, lag_prev: 0, last_gain_index: 0, prev_signal_type: 0, out_buf: [0; MAX_FRAME_LENGTH + 2 * MAX_SUB_FRAME_LENGTH], s_lpc_q14: [0; MAX_LPC_ORDER], prev_gain_q16: 65536, ec_prev_signal_type: 0, ec_prev_lag_index: 0, vad: [false; 3], lbrr_flag: false, lbrr: [false; 3], frames_decoded: 0, frames_per_packet: 0, ind: Indices::default(), resampler: None }
    }

    fn set_fs(&mut self, fs_khz: i32, fs_api: i32) {
        self.subfr_length = 5 * fs_khz as usize;
        let frame_length = self.nb_subfr * self.subfr_length;
        if self.fs_khz != fs_khz || self.fs_api != fs_api {
            self.resampler = Some(Resampler::new(fs_khz * 1000, fs_api));
            self.fs_api = fs_api;
        }
        if self.fs_khz != fs_khz || frame_length != self.frame_length {
            if self.fs_khz != fs_khz {
                self.ltp_mem_length = 20 * fs_khz as usize;
                self.lpc_order = if fs_khz == 16 { 16 } else { 10 };
                self.first_frame_after_reset = true;
                self.lag_prev = 100;
                self.last_gain_index = 10;
                self.prev_signal_type = TYPE_NO_VOICE_ACTIVITY;
                self.out_buf.fill(0);
                self.s_lpc_q14.fill(0);
            }
            self.fs_khz = fs_khz;
            self.frame_length = frame_length;
        }
    }

    fn cb(&self) -> &'static NlsfCb {
        if self.fs_khz == 16 {
            &CB_WB
        } else {
            &CB_NB_MB
        }
    }

    fn decode_indices(&mut self, ec: &mut Ec, frame_index: usize, lbrr: bool, cond: i32) {
        let ix = if lbrr || self.vad[frame_index] { icdf(ec, &SILK_TYPE_OFFSET_VAD_ICDF) + 2 } else { icdf(ec, &SILK_TYPE_OFFSET_NO_VAD_ICDF) };
        let ind = &mut self.ind;
        ind.signal_type = ix >> 1;
        ind.quant_offset_type = ix & 1;
        if cond == CODE_CONDITIONALLY {
            ind.gains[0] = icdf(ec, &SILK_DELTA_GAIN_ICDF);
        } else {
            ind.gains[0] = icdf(ec, &SILK_GAIN_ICDF[ind.signal_type as usize * 8..]) << 3;
            ind.gains[0] += icdf(ec, &SILK_UNIFORM8_ICDF);
        }
        for i in 1..self.nb_subfr {
            ind.gains[i] = icdf(ec, &SILK_DELTA_GAIN_ICDF);
        }
        let cb = if self.fs_khz == 16 { &CB_WB } else { &CB_NB_MB };
        ind.nlsf[0] = icdf(ec, &cb.cb1_icdf[((ind.signal_type >> 1) * 32) as usize..]);
        let (ec_ix, _) = nlsf_unpack(cb, ind.nlsf[0] as usize);
        for i in 0..cb.order {
            let mut ixv = icdf(ec, &cb.ec_icdf[ec_ix[i] as usize..]);
            if ixv == 0 {
                ixv -= icdf(ec, &SILK_NLSF_EXT_ICDF);
            } else if ixv == 2 * NLSF_QUANT_MAX_AMPLITUDE {
                ixv += icdf(ec, &SILK_NLSF_EXT_ICDF);
            }
            ind.nlsf[i + 1] = ixv - NLSF_QUANT_MAX_AMPLITUDE;
        }
        ind.nlsf_interp_q2 = if self.nb_subfr == 4 { icdf(ec, &SILK_NLSF_INTERPOLATION_FACTOR_ICDF) } else { 4 };
        if ind.signal_type == TYPE_VOICED {
            let mut absolute = true;
            if cond == CODE_CONDITIONALLY && self.ec_prev_signal_type == TYPE_VOICED {
                let d = icdf(ec, &SILK_PITCH_DELTA_ICDF);
                if d > 0 {
                    ind.lag_index = self.ec_prev_lag_index + d - 9;
                    absolute = false;
                }
            }
            if absolute {
                ind.lag_index = icdf(ec, &SILK_PITCH_LAG_ICDF) * (self.fs_khz >> 1);
                let low: &[u8] = match self.fs_khz {
                    16 => &SILK_UNIFORM8_ICDF,
                    12 => &SILK_UNIFORM6_ICDF,
                    _ => &SILK_UNIFORM4_ICDF,
                };
                ind.lag_index += icdf(ec, low);
            }
            self.ec_prev_lag_index = ind.lag_index;
            let contour: &[u8] = match (self.fs_khz == 8, self.nb_subfr == 4) {
                (true, true) => &SILK_PITCH_CONTOUR_NB_ICDF,
                (true, false) => &SILK_PITCH_CONTOUR_10_MS_NB_ICDF,
                (false, true) => &SILK_PITCH_CONTOUR_ICDF,
                (false, false) => &SILK_PITCH_CONTOUR_10_MS_ICDF,
            };
            ind.contour_index = icdf(ec, contour);
            ind.per_index = icdf(ec, &SILK_LTP_PER_INDEX_ICDF);
            for k in 0..self.nb_subfr {
                let t: &[u8] = match ind.per_index {
                    0 => &SILK_LTP_GAIN_ICDF_0,
                    1 => &SILK_LTP_GAIN_ICDF_1,
                    _ => &SILK_LTP_GAIN_ICDF_2,
                };
                ind.ltp_index[k] = icdf(ec, t);
            }
            ind.ltp_scale_index = if cond == CODE_INDEPENDENTLY { icdf(ec, &SILK_LTPSCALE_ICDF) } else { 0 };
        }
        self.ec_prev_signal_type = ind.signal_type;
        ind.seed = icdf(ec, &SILK_UNIFORM4_ICDF);
    }

    /// One SILK frame into `out` (frame_length samples). Normal decoding only.
    fn decode_frame(&mut self, ec: &mut Ec, out: &mut [i16], cond: i32) {
        let fi = self.frames_decoded;
        self.decode_indices(ec, fi, false, cond);
        let mut pulses = [0i32; MAX_FRAME_LENGTH + 16];
        decode_pulses(ec, &mut pulses, self.ind.signal_type, self.ind.quant_offset_type, self.frame_length);
        let ctrl = self.decode_parameters(cond);
        self.decode_core(&ctrl, out, &pulses);
        self.prev_signal_type = self.ind.signal_type;
        self.first_frame_after_reset = false;
        let l = self.frame_length;
        let mv = self.ltp_mem_length - l;
        self.out_buf.copy_within(l..l + mv, 0);
        self.out_buf[mv..mv + l].copy_from_slice(&out[..l]);
        self.lag_prev = ctrl.pitch_l[self.nb_subfr - 1];
    }

    fn decode_parameters(&mut self, cond: i32) -> Ctrl {
        let mut c = Ctrl::default();
        // Gains.
        let mut prev = self.last_gain_index;
        for k in 0..self.nb_subfr {
            if k == 0 && cond != CODE_CONDITIONALLY {
                prev = self.ind.gains[k].max(prev - 16);
            } else {
                let ind_tmp = self.ind.gains[k] + MIN_DELTA_GAIN_QUANT;
                let thr = 2 * MAX_DELTA_GAIN_QUANT - N_LEVELS_QGAIN + prev;
                if ind_tmp > thr {
                    prev += lshift(ind_tmp, 1) - thr;
                } else {
                    prev += ind_tmp;
                }
            }
            prev = prev.clamp(0, N_LEVELS_QGAIN - 1);
            c.gains_q16[k] = log2lin((smulwb(INV_SCALE_Q16, prev) + GAIN_OFFSET).min(3967));
        }
        self.last_gain_index = prev;
        // NLSFs and the LPC filters.
        let cb = self.cb();
        let order = self.lpc_order;
        let nlsf = nlsf_decode(&self.ind.nlsf, cb);
        nlsf2a(&mut c.pred_coef_q12[1], &nlsf[..order], order);
        if self.first_frame_after_reset {
            self.ind.nlsf_interp_q2 = 4;
        }
        if self.ind.nlsf_interp_q2 < 4 {
            let mut n0 = [0i32; 16];
            for i in 0..order {
                n0[i] = self.prev_nlsf[i] + ((self.ind.nlsf_interp_q2 * (nlsf[i] - self.prev_nlsf[i])) >> 2);
            }
            let mut a0 = [0i16; 16];
            nlsf2a(&mut a0, &n0[..order], order);
            c.pred_coef_q12[0] = a0;
        } else {
            c.pred_coef_q12[0] = c.pred_coef_q12[1];
        }
        self.prev_nlsf[..order].copy_from_slice(&nlsf[..order]);
        if self.ind.signal_type == TYPE_VOICED {
            decode_pitch(self.ind.lag_index, self.ind.contour_index, &mut c.pitch_l, self.fs_khz, self.nb_subfr);
            let cbk: &[i8] = match self.ind.per_index {
                0 => &SILK_LTP_GAIN_VQ_0,
                1 => &SILK_LTP_GAIN_VQ_1,
                _ => &SILK_LTP_GAIN_VQ_2,
            };
            for k in 0..self.nb_subfr {
                let ix = self.ind.ltp_index[k] as usize;
                for i in 0..LTP_ORDER {
                    c.ltp_coef_q14[k * LTP_ORDER + i] = (cbk[ix * LTP_ORDER + i] as i32) << 7;
                }
            }
            c.ltp_scale_q14 = SILK_LTPSCALES_TABLE_Q14[self.ind.ltp_scale_index as usize] as i32;
        } else {
            self.ind.per_index = 0;
        }
        c
    }

    fn decode_core(&mut self, c: &Ctrl, xq: &mut [i16], pulses: &[i32]) {
        let offset_q10 = SILK_QUANTIZATION_OFFSETS_Q10[((self.ind.signal_type >> 1) * 2 + self.ind.quant_offset_type) as usize] as i32;
        let interp = self.ind.nlsf_interp_q2 < 4;
        let mut exc = [0i32; MAX_FRAME_LENGTH];
        let mut seed = self.ind.seed;
        for i in 0..self.frame_length {
            seed = 907633515i32.wrapping_add(seed.wrapping_mul(196314165));
            let mut e = pulses[i] << 14;
            if e > 0 {
                e -= QUANT_LEVEL_ADJUST_Q10 << 4;
            } else if e < 0 {
                e += QUANT_LEVEL_ADJUST_Q10 << 4;
            }
            e += offset_q10 << 4;
            if seed < 0 {
                e = -e;
            }
            exc[i] = e;
            seed = seed.wrapping_add(pulses[i]);
        }
        let order = self.lpc_order;
        let mut s_lpc = [0i32; MAX_SUB_FRAME_LENGTH + MAX_LPC_ORDER];
        s_lpc[..MAX_LPC_ORDER].copy_from_slice(&self.s_lpc_q14);
        let mut s_ltp = [0i16; MAX_FRAME_LENGTH];
        let mut s_ltp_q15 = [0i32; 2 * MAX_FRAME_LENGTH];
        let mut buf_idx = self.ltp_mem_length;
        let sl = self.subfr_length;
        let mut res = [0i32; MAX_SUB_FRAME_LENGTH];
        for k in 0..self.nb_subfr {
            let a = c.pred_coef_q12[k >> 1];
            let b = &c.ltp_coef_q14[k * LTP_ORDER..k * LTP_ORDER + LTP_ORDER];
            let signal_type = self.ind.signal_type;
            let gain_q10 = c.gains_q16[k] >> 6;
            let mut inv_gain_q31 = inverse32_varq(c.gains_q16[k], 47);
            let gain_adj_q16 = if c.gains_q16[k] != self.prev_gain_q16 {
                let g = div32_varq(self.prev_gain_q16, c.gains_q16[k], 16);
                for v in s_lpc.iter_mut().take(MAX_LPC_ORDER) {
                    *v = smulww(g, *v);
                }
                g
            } else {
                1 << 16
            };
            self.prev_gain_q16 = c.gains_q16[k];
            let exc_k = &exc[k * sl..(k + 1) * sl];
            
            let use_res = if signal_type == TYPE_VOICED {
                let lag = c.pitch_l[k] as usize;
                if k == 0 || (k == 2 && interp) {
                    let start = self.ltp_mem_length - lag - order - LTP_ORDER / 2;
                    if k == 2 {
                        self.out_buf[self.ltp_mem_length..self.ltp_mem_length + 2 * sl].copy_from_slice(&xq[..2 * sl]);
                    }
                    let input: Vec<i16> = self.out_buf[start + k * sl..start + k * sl + (self.ltp_mem_length - start)].to_vec();
                    lpc_analysis_filter(&mut s_ltp[start..self.ltp_mem_length], &input, &a, self.ltp_mem_length - start, order);
                    if k == 0 {
                        inv_gain_q31 = lshift(smulwb(inv_gain_q31, c.ltp_scale_q14), 2);
                    }
                    for i in 0..lag + LTP_ORDER / 2 {
                        s_ltp_q15[buf_idx - i - 1] = smulwb(inv_gain_q31, s_ltp[self.ltp_mem_length - i - 1] as i32);
                    }
                } else if gain_adj_q16 != 1 << 16 {
                    for i in 0..lag + LTP_ORDER / 2 {
                        s_ltp_q15[buf_idx - i - 1] = smulww(gain_adj_q16, s_ltp_q15[buf_idx - i - 1]);
                    }
                }
                let p0 = buf_idx - lag + LTP_ORDER / 2;
                for (i, p) in (0..sl).zip(p0..) {
                    let mut pred = 2i32;
                    pred = smlawb(pred, s_ltp_q15[p], b[0]);
                    pred = smlawb(pred, s_ltp_q15[p - 1], b[1]);
                    pred = smlawb(pred, s_ltp_q15[p - 2], b[2]);
                    pred = smlawb(pred, s_ltp_q15[p - 3], b[3]);
                    pred = smlawb(pred, s_ltp_q15[p - 4], b[4]);
                    res[i] = exc_k[i].wrapping_add(lshift(pred, 1));
                    s_ltp_q15[buf_idx] = lshift(res[i], 1);
                    buf_idx += 1;
                }
                true
            } else {
                false
            };
            for i in 0..sl {
                let r = if use_res { res[i] } else { exc_k[i] };
                let mut pred = (order >> 1) as i32;
                for j in 0..order {
                    pred = smlawb(pred, s_lpc[MAX_LPC_ORDER + i - 1 - j], a[j] as i32);
                }
                s_lpc[MAX_LPC_ORDER + i] = r.wrapping_add(lshift(pred, 4));
                xq[k * sl + i] = sat16(rshift_round(smulww(s_lpc[MAX_LPC_ORDER + i], gain_q10), 8)) as i16;
            }
            s_lpc.copy_within(sl..sl + MAX_LPC_ORDER, 0);
        }
        self.s_lpc_q14.copy_from_slice(&s_lpc[..MAX_LPC_ORDER]);
    }
}

#[derive(Default)]
struct Ctrl {
    gains_q16: [i32; 4],
    pred_coef_q12: [[i16; 16]; 2],
    pitch_l: [i32; 4],
    ltp_coef_q14: [i32; 4 * LTP_ORDER],
    ltp_scale_q14: i32,
}

fn nlsf_unpack(cb: &NlsfCb, cb1_index: usize) -> ([i32; 16], [i32; 16]) {
    let mut ec_ix = [0i32; 16];
    let mut pred = [0i32; 16];
    let sel = &cb.ec_sel[cb1_index * cb.order / 2..];
    let o = cb.order;
    for i in (0..o).step_by(2) {
        let entry = sel[i / 2] as i32;
        ec_ix[i] = ((entry >> 1) & 7) * (2 * NLSF_QUANT_MAX_AMPLITUDE + 1);
        pred[i] = cb.pred[i + (entry & 1) as usize * (o - 1)] as i32;
        ec_ix[i + 1] = ((entry >> 5) & 7) * (2 * NLSF_QUANT_MAX_AMPLITUDE + 1);
        pred[i + 1] = cb.pred[i + ((entry >> 4) & 1) as usize * (o - 1) + 1] as i32;
    }
    (ec_ix, pred)
}

fn nlsf_decode(indices: &[i32; 17], cb: &NlsfCb) -> [i32; 16] {
    let o = cb.order;
    let mut nlsf = [0i32; 16];
    let base = indices[0] as usize * o;
    for i in 0..o {
        nlsf[i] = (cb.cb1[base + i] as i32) << 7;
    }
    let (_, pred) = nlsf_unpack(cb, indices[0] as usize);
    // Residual dequantizer.
    let mut res = [0i32; 16];
    let mut out_q10 = 0i32;
    for i in (0..o).rev() {
        let pred_q10 = smulbb(out_q10, pred[i]) >> 8;
        out_q10 = indices[i + 1] << 10;
        if out_q10 > 0 {
            out_q10 -= 102;
        } else if out_q10 < 0 {
            out_q10 += 102;
        }
        out_q10 = smlawb(pred_q10, out_q10, cb.step_q16);
        res[i] = out_q10 as i16 as i32;
    }
    // Laroia weights.
    let mut w = [0i32; 16];
    {
        let q = 1 << (15 + 2);
        let mut t1 = q / nlsf[0].max(1);
        let mut t2 = q / (nlsf[1] - nlsf[0]).max(1);
        w[0] = (t1 + t2).min(32767);
        let mut k = 1;
        while k < o - 1 {
            t1 = q / (nlsf[k + 1] - nlsf[k]).max(1);
            w[k] = (t1 + t2).min(32767);
            t2 = q / (nlsf[k + 2] - nlsf[k + 1]).max(1);
            w[k + 1] = (t1 + t2).min(32767);
            k += 2;
        }
        t1 = q / ((1 << 15) - nlsf[o - 1]).max(1);
        w[o - 1] = (t1 + t2).min(32767);
    }
    for i in 0..o {
        let wq9 = sqrt_approx(w[i] << (18 - 2));
        let v = nlsf[i] + (res[i] << 14) / wq9;
        nlsf[i] = v.clamp(0, 32767);
    }
    nlsf_stabilize(&mut nlsf[..o], cb.delta_min);
    nlsf
}

fn nlsf_stabilize(nlsf: &mut [i32], dmin: &[i16]) {
    let l = nlsf.len();
    let dm = |i: usize| dmin[i] as i32;
    let mut loops = 0;
    while loops < 20 {
        let mut min_diff = nlsf[0] - dm(0);
        let mut ii = 0;
        for i in 1..l {
            let d = nlsf[i] - (nlsf[i - 1] + dm(i));
            if d < min_diff {
                min_diff = d;
                ii = i;
            }
        }
        let d = (1 << 15) - (nlsf[l - 1] + dm(l));
        if d < min_diff {
            min_diff = d;
            ii = l;
        }
        if min_diff >= 0 {
            return;
        }
        if ii == 0 {
            nlsf[0] = dm(0);
        } else if ii == l {
            nlsf[l - 1] = (1 << 15) - dm(l);
        } else {
            let mut min_c = 0;
            for k in 0..ii {
                min_c += dm(k);
            }
            min_c += dm(ii) >> 1;
            let mut max_c = 1 << 15;
            for k in (ii + 1..=l).rev() {
                max_c -= dm(k);
            }
            max_c -= dm(ii) >> 1;
            let center = rshift_round(nlsf[ii - 1] + nlsf[ii], 1);
            let center = if min_c > max_c { center.clamp(max_c, min_c) } else { center.clamp(min_c, max_c) };
            nlsf[ii - 1] = center - (dm(ii) >> 1);
            nlsf[ii] = nlsf[ii - 1] + dm(ii);
        }
        loops += 1;
    }
    // Fall back.
    for i in 1..l {
        let v = nlsf[i];
        let mut j = i as isize - 1;
        while j >= 0 && v < nlsf[j as usize] {
            nlsf[j as usize + 1] = nlsf[j as usize];
            j -= 1;
        }
        nlsf[(j + 1) as usize] = v;
    }
    nlsf[0] = nlsf[0].max(dm(0));
    for i in 1..l {
        nlsf[i] = nlsf[i].max((nlsf[i - 1] + dm(i)).min(32767));
    }
    nlsf[l - 1] = nlsf[l - 1].min((1 << 15) - dm(l));
    for i in (0..l - 1).rev() {
        nlsf[i] = nlsf[i].min(nlsf[i + 1] - dm(i + 1));
    }
}

fn bwexpander_32(ar: &mut [i32], mut chirp: i32) {
    let d = ar.len();
    let cm1 = chirp - 65536;
    for v in ar.iter_mut().take(d - 1) {
        *v = smulww(chirp, *v);
        chirp += rshift_round(chirp.wrapping_mul(cm1), 16);
    }
    ar[d - 1] = smulww(chirp, ar[d - 1]);
}

fn lpc_inverse_pred_gain(a_q12: &[i16]) -> i32 {
    const QA: u32 = 24;
    let a_limit: i32 = ((0.99975f64 * (1u64 << QA) as f64) + 0.5) as i32;
    let order = a_q12.len();
    let mut a = [[0i32; 16]; 2];
    let mut dc = 0i32;
    let cur0 = order & 1;
    for k in 0..order {
        dc += a_q12[k] as i32;
        a[cur0][k] = (a_q12[k] as i32) << (QA - 12);
    }
    if dc >= 4096 {
        return 0;
    }
    let mut inv_gain: i32 = 1 << 30;
    let mut cur = cur0;
    for k in (1..order).rev() {
        if a[cur][k] > a_limit || a[cur][k] < -a_limit {
            return 0;
        }
        let rc_q31 = -lshift(a[cur][k], 31 - QA);
        let rc_mult1 = (1i32 << 30) - smmul(rc_q31, rc_q31);
        let mult2q = 32 - clz32(rc_mult1.abs());
        let rc_mult2 = inverse32_varq(rc_mult1, mult2q + 30);
        inv_gain = lshift(smmul(inv_gain, rc_mult1), 2);
        let old = cur;
        let new = k & 1;
        let aold = a[old];
        for n in 0..k {
            let t = (aold[n] as i64 - rshift_round64(aold[k - n - 1] as i64 * rc_q31 as i64, 31)).clamp(i32::MIN as i64, i32::MAX as i64);
            let t64 = rshift_round64(t * rc_mult2 as i64, mult2q as u32);
            if t64 > i32::MAX as i64 || t64 < i32::MIN as i64 {
                return 0;
            }
            a[new][n] = t64 as i32;
        }
        cur = new;
    }
    if a[cur][0] > a_limit || a[cur][0] < -a_limit {
        return 0;
    }
    let rc_q31 = -lshift(a[cur][0], 31 - QA);
    let rc_mult1 = (1i32 << 30) - smmul(rc_q31, rc_q31);
    lshift(smmul(inv_gain, rc_mult1), 2)
}

fn nlsf2a(a_q12: &mut [i16; 16], nlsf: &[i32], d: usize) {
    const QA: u32 = 16;
    const ORD16: [usize; 16] = [0, 15, 8, 7, 4, 11, 12, 3, 2, 13, 10, 5, 6, 9, 14, 1];
    const ORD10: [usize; 10] = [0, 9, 6, 3, 4, 5, 8, 1, 2, 7];
    let ordering: &[usize] = if d == 16 { &ORD16 } else { &ORD10 };
    let mut cos_lsf = [0i32; 16];
    for k in 0..d {
        let f_int = nlsf[k] >> 8;
        let f_frac = nlsf[k] - (f_int << 8);
        let cv = SILK_LSFCOSTAB_FIX_Q12[f_int as usize] as i32;
        let delta = SILK_LSFCOSTAB_FIX_Q12[f_int as usize + 1] as i32 - cv;
        cos_lsf[ordering[k]] = rshift_round((cv << 8) + delta * f_frac, 20 - QA);
    }
    let dd = d / 2;
    let find_poly = |out: &mut [i32; 9], c: &[i32], off: usize| {
        out[0] = 1 << QA;
        out[1] = -c[off];
        for k in 1..dd {
            let ftmp = c[off + 2 * k];
            out[k + 1] = lshift(out[k - 1], 1) - rshift_round64(ftmp as i64 * out[k] as i64, QA) as i32;
            let mut n = k;
            while n > 1 {
                out[n] += out[n - 2] - rshift_round64(ftmp as i64 * out[n - 1] as i64, QA) as i32;
                n -= 1;
            }
            out[1] -= ftmp;
        }
    };
    let mut p = [0i32; 9];
    let mut q = [0i32; 9];
    find_poly(&mut p, &cos_lsf, 0);
    find_poly(&mut q, &cos_lsf, 1);
    let mut a32 = [0i32; 16];
    for k in 0..dd {
        let pt = p[k + 1] + p[k];
        let qt = q[k + 1] - q[k];
        a32[k] = -qt - pt;
        a32[d - k - 1] = qt - pt;
    }
    let mut i = 0;
    while i < 10 {
        let (mut maxabs, mut idx) = (0i32, 0usize);
        for (k, v) in a32.iter().enumerate().take(d) {
            let av = v.abs();
            if av > maxabs {
                maxabs = av;
                idx = k;
            }
        }
        let maxabs = rshift_round(maxabs, QA + 1 - 12);
        if maxabs > 32767 {
            let maxabs = maxabs.min(163838);
            let sc = 65470 - lshift(maxabs - 32767, 14) / ((maxabs * (idx as i32 + 1)) >> 2);
            bwexpander_32(&mut a32[..d], sc);
        } else {
            break;
        }
        i += 1;
    }
    if i == 10 {
        for k in 0..d {
            a_q12[k] = sat16(rshift_round(a32[k], QA + 1 - 12)) as i16;
            a32[k] = (a_q12[k] as i32) << (QA + 1 - 12);
        }
    } else {
        for k in 0..d {
            a_q12[k] = rshift_round(a32[k], QA + 1 - 12) as i16;
        }
    }
    for i in 0..16 {
        // 1 / MAX_PREDICTION_POWER_GAIN (1e4) in Q30.
        if lpc_inverse_pred_gain(&a_q12[..d]) < 107374 {
            bwexpander_32(&mut a32[..d], 65536 - lshift(2, i));
            for k in 0..d {
                a_q12[k] = rshift_round(a32[k], QA + 1 - 12) as i16;
            }
        } else {
            break;
        }
    }
}

fn lpc_analysis_filter(out: &mut [i16], input: &[i16], b: &[i16; 16], len: usize, d: usize) {
    for ix in d..len {
        let base = ix - 1;
        let mut o = smulbb(input[base] as i32, b[0] as i32);
        for j in 1..d {
            o = o.wrapping_add(smulbb(input[base - j] as i32, b[j] as i32));
        }
        o = lshift(input[base + 1] as i32, 12).wrapping_sub(o);
        out[ix] = sat16(rshift_round(o, 12)) as i16;
    }
    for v in out.iter_mut().take(d) {
        *v = 0;
    }
}

fn decode_pitch(lag_index: i32, contour: i32, out: &mut [i32; 4], fs_khz: i32, nb_subfr: usize) {
    let (cb, size): (&[i8], usize) = if fs_khz == 8 {
        if nb_subfr == 4 {
            (&SILK_CB_LAGS_STAGE2, 11)
        } else {
            (&SILK_CB_LAGS_STAGE2_10_MS, 3)
        }
    } else if nb_subfr == 4 {
        (&SILK_CB_LAGS_STAGE3, 34)
    } else {
        (&SILK_CB_LAGS_STAGE3_10_MS, 12)
    };
    let min_lag = 2 * fs_khz;
    let max_lag = 18 * fs_khz;
    let lag = min_lag + lag_index;
    for k in 0..nb_subfr {
        out[k] = (lag + cb[k * size + contour as usize] as i32).clamp(min_lag, max_lag);
    }
}

fn decode_pulses(ec: &mut Ec, pulses: &mut [i32], signal_type: i32, quant_offset_type: i32, frame_length: usize) {
    let rate = icdf(ec, &SILK_RATE_LEVELS_ICDF[(signal_type >> 1) as usize * 9..]) as usize;
    let mut iter = frame_length >> 4;
    if iter * 16 < frame_length {
        iter += 1;
    }
    let mut sum = [0i32; 21];
    let mut nls = [0i32; 21];
    for i in 0..iter {
        sum[i] = icdf(ec, &SILK_PULSES_PER_BLOCK_ICDF[rate * 18..]);
        while sum[i] == MAX_PULSES + 1 {
            nls[i] += 1;
            let off = (N_RATE_LEVELS - 1) * 18 + (nls[i] == 10) as usize;
            sum[i] = icdf(ec, &SILK_PULSES_PER_BLOCK_ICDF[off..]);
        }
    }
    for i in 0..iter {
        let p = &mut pulses[i * 16..i * 16 + 16];
        if sum[i] > 0 {
            shell_decoder(p, ec, sum[i]);
        } else {
            p.fill(0);
        }
    }
    for i in 0..iter {
        if nls[i] > 0 {
            let p = &mut pulses[i * 16..i * 16 + 16];
            for v in p.iter_mut() {
                let mut q = *v;
                for _ in 0..nls[i] {
                    q = (q << 1) + icdf(ec, &SILK_LSB_ICDF);
                }
                *v = q;
            }
            sum[i] |= nls[i] << 5;
        }
    }
    // Signs.
    let base = 7 * (quant_offset_type + (signal_type << 1)) as usize;
    let len = (frame_length + 8) >> 4;
    for i in 0..len {
        let p = sum[i];
        if p > 0 {
            let t = [SILK_SIGN_ICDF[base + (p & 0x1F).min(6) as usize], 0];
            for v in pulses[i * 16..i * 16 + 16].iter_mut() {
                if *v > 0 {
                    *v *= (ec.icdf(&t, 8) as i32) * 2 - 1;
                }
            }
        }
    }
}

fn shell_decoder(p0: &mut [i32], ec: &mut Ec, pulses4: i32) {
    let off = &SILK_SHELL_CODE_TABLE_OFFSETS;
    let split = |ec: &mut Ec, p: i32, table: &[u8]| -> (i32, i32) {
        if p > 0 {
            let c1 = ec.icdf(&table[off[p as usize] as usize..], 8) as i32;
            (c1, p - c1)
        } else {
            (0, 0)
        }
    };
    let (t0, t1, t2, t3): (&[u8], &[u8], &[u8], &[u8]) = (&SILK_SHELL_CODE_TABLE0, &SILK_SHELL_CODE_TABLE1, &SILK_SHELL_CODE_TABLE2, &SILK_SHELL_CODE_TABLE3);
    let mut p3 = [0i32; 2];
    let mut p2 = [0i32; 4];
    let mut p1 = [0i32; 8];
    (p3[0], p3[1]) = split(ec, pulses4, t3);
    (p2[0], p2[1]) = split(ec, p3[0], t2);
    (p1[0], p1[1]) = split(ec, p2[0], t1);
    (p0[0], p0[1]) = split(ec, p1[0], t0);
    (p0[2], p0[3]) = split(ec, p1[1], t0);
    (p1[2], p1[3]) = split(ec, p2[1], t1);
    (p0[4], p0[5]) = split(ec, p1[2], t0);
    (p0[6], p0[7]) = split(ec, p1[3], t0);
    (p2[2], p2[3]) = split(ec, p3[1], t2);
    (p1[4], p1[5]) = split(ec, p2[2], t1);
    (p0[8], p0[9]) = split(ec, p1[4], t0);
    (p0[10], p0[11]) = split(ec, p1[5], t0);
    (p1[6], p1[7]) = split(ec, p2[3], t1);
    (p0[12], p0[13]) = split(ec, p1[6], t0);
    (p0[14], p0[15]) = split(ec, p1[7], t0);
}

fn stereo_decode_pred(ec: &mut Ec) -> [i32; 2] {
    let n = icdf(ec, &SILK_STEREO_PRED_JOINT_ICDF);
    let mut ix = [[0i32; 3]; 2];
    ix[0][2] = n / 5;
    ix[1][2] = n - 5 * ix[0][2];
    for v in ix.iter_mut() {
        v[0] = icdf(ec, &SILK_UNIFORM3_ICDF);
        v[1] = icdf(ec, &SILK_UNIFORM5_ICDF);
    }
    let mut pred = [0i32; 2];
    for n in 0..2 {
        ix[n][0] += 3 * ix[n][2];
        let low = SILK_STEREO_PRED_QUANT_Q13[ix[n][0] as usize] as i32;
        let step = smulwb(SILK_STEREO_PRED_QUANT_Q13[ix[n][0] as usize + 1] as i32 - low, 6554);
        pred[n] = smlabb(low, step, 2 * ix[n][1] + 1);
    }
    pred[0] -= pred[1];
    pred
}

#[derive(Default, Clone)]
struct Stereo {
    pred_prev_q13: [i32; 2],
    s_mid: [i16; 2],
    s_side: [i16; 2],
}

fn ms_to_lr(st: &mut Stereo, x1: &mut [i16], x2: &mut [i16], pred: [i32; 2], fs_khz: i32, len: usize) {
    x1[..2].copy_from_slice(&st.s_mid);
    x2[..2].copy_from_slice(&st.s_side);
    st.s_mid.copy_from_slice(&x1[len..len + 2]);
    st.s_side.copy_from_slice(&x2[len..len + 2]);
    let mut p0 = st.pred_prev_q13[0];
    let mut p1 = st.pred_prev_q13[1];
    let denom = (1 << 16) / (STEREO_INTERP_LEN_MS * fs_khz);
    let d0 = rshift_round(smulbb(pred[0] - st.pred_prev_q13[0], denom), 16);
    let d1 = rshift_round(smulbb(pred[1] - st.pred_prev_q13[1], denom), 16);
    let interp = (STEREO_INTERP_LEN_MS * fs_khz) as usize;
    for n in 0..len {
        if n < interp {
            p0 += d0;
            p1 += d1;
        } else if n == interp {
            p0 = pred[0];
            p1 = pred[1];
        }
        let sum = lshift((x1[n] as i32 + x1[n + 2] as i32) + ((x1[n + 1] as i32) << 1), 9);
        let sum = smlawb((x2[n + 1] as i32) << 8, sum, p0);
        let sum = smlawb(sum, (x1[n + 1] as i32) << 11, p1);
        x2[n + 1] = sat16(rshift_round(sum, 8)) as i16;
    }
    st.pred_prev_q13 = pred;
    for n in 0..len {
        let s = x1[n + 1] as i32 + x2[n + 1] as i32;
        let d = x1[n + 1] as i32 - x2[n + 1] as i32;
        x1[n + 1] = sat16(s) as i16;
        x2[n + 1] = sat16(d) as i16;
    }
}

// ---------------------------------------------------------------------------
// The SILK decoder (silk_Decode)

pub struct Silk {
    channels: usize,
    ch: [Chan; 2],
    stereo: Stereo,
    n_api: usize,
    n_internal: usize,
    prev_decode_only_middle: bool,
}

impl Silk {
    pub fn new(channels: usize) -> Silk {
        Silk { channels, ch: [Chan::new(), Chan::new()], stereo: Stereo::default(), n_api: 0, n_internal: 0, prev_decode_only_middle: false }
    }

    pub fn reset(&mut self) {
        self.ch = [Chan::new(), Chan::new()];
        // (RFC 8251: the stereo state too.)
        self.stereo = Stereo::default();
        self.prev_decode_only_middle = false;
    }

    /// Decodes `frame` 48 kHz samples' worth of SILK from `ec` (internal rate
    /// `rate`) into `pcm` (interleaved, the decoder's channels).
    pub fn decode(&mut self, ec: &mut Ec, stream: usize, rate: u32, frame: usize, pcm: &mut [f32]) -> Result<(), String> {
        let payload_ms = (frame / 48).max(10);
        let mut done = 0;
        let mut first = true;
        while done < frame {
            let out = self.decode_one(ec, stream, rate as i32, payload_ms, first)?;
            let n = out.len() / self.channels;
            for (i, v) in out.iter().enumerate() {
                let at = done * self.channels + i;
                if at < pcm.len() {
                    pcm[at] = *v as f32 * (1.0 / 32768.0);
                }
            }
            done += n.max(1);
            first = false;
        }
        Ok(())
    }

    fn decode_one(&mut self, ec: &mut Ec, n_internal: usize, internal_rate: i32, payload_ms: usize, new_packet: bool) -> Result<Vec<i16>, String> {
        let n_api = self.channels;
        if new_packet {
            for c in self.ch.iter_mut().take(n_internal) {
                c.frames_decoded = 0;
            }
        }
        if n_internal > self.n_internal {
            self.ch[1] = Chan::new();
        }
        let stereo_to_mono = n_internal == 1 && self.n_internal == 2 && internal_rate == 1000 * self.ch[0].fs_khz;
        if self.ch[0].frames_decoded == 0 {
            for c in self.ch.iter_mut().take(n_internal) {
                let (fpp, nb) = match payload_ms {
                    10 => (1, 2),
                    20 => (1, 4),
                    40 => (2, 4),
                    60 => (3, 4),
                    _ => return Err("bad SILK frame size".into()),
                };
                c.frames_per_packet = fpp;
                c.nb_subfr = nb;
                let fs_khz = (internal_rate >> 10) + 1;
                c.set_fs(fs_khz, 48000);
            }
        }
        if n_api == 2 && n_internal == 2 && (self.n_api == 1 || self.n_internal == 1) {
            self.stereo.pred_prev_q13 = [0; 2];
            self.stereo.s_side = [0; 2];
            self.ch[1].resampler = self.ch[0].resampler.clone();
        }
        self.n_api = n_api;
        self.n_internal = n_internal;
        if self.ch[0].frames_decoded == 0 {
            for c in self.ch.iter_mut().take(n_internal) {
                for i in 0..c.frames_per_packet {
                    c.vad[i] = ec.bit_logp(1);
                }
                c.lbrr_flag = ec.bit_logp(1);
            }
            for c in self.ch.iter_mut().take(n_internal) {
                c.lbrr = [false; 3];
                if c.lbrr_flag {
                    if c.frames_per_packet == 1 {
                        c.lbrr[0] = true;
                    } else {
                        let t: &[u8] = if c.frames_per_packet == 2 { &SILK_LBRR_FLAGS_2_ICDF } else { &SILK_LBRR_FLAGS_3_ICDF };
                        let sym = icdf(ec, t) + 1;
                        for i in 0..c.frames_per_packet {
                            c.lbrr[i] = (sym >> i) & 1 == 1;
                        }
                    }
                }
            }
            // Skip the redundant (LBRR) data.
            for i in 0..self.ch[0].frames_per_packet {
                for n in 0..n_internal {
                    if self.ch[n].lbrr[i] {
                        if n_internal == 2 && n == 0 {
                            stereo_decode_pred(ec);
                            if !self.ch[1].lbrr[i] {
                                icdf(ec, &SILK_STEREO_ONLY_CODE_MID_ICDF);
                            }
                        }
                        let cond = if i > 0 && self.ch[n].lbrr[i - 1] { CODE_CONDITIONALLY } else { CODE_INDEPENDENTLY };
                        self.ch[n].decode_indices(ec, i, true, cond);
                        let mut pulses = [0i32; MAX_FRAME_LENGTH + 16];
                        let (st, qo, fl) = (self.ch[n].ind.signal_type, self.ch[n].ind.quant_offset_type, self.ch[n].frame_length);
                        decode_pulses(ec, &mut pulses, st, qo, fl);
                    }
                }
            }
        }
        let mut ms_pred = [0i32; 2];
        let mut decode_only_middle = false;
        if n_internal == 2 {
            ms_pred = stereo_decode_pred(ec);
            let fd = self.ch[0].frames_decoded;
            decode_only_middle = if !self.ch[1].vad[fd] { icdf(ec, &SILK_STEREO_ONLY_CODE_MID_ICDF) == 1 } else { false };
        }
        if n_internal == 2 && !decode_only_middle && self.prev_decode_only_middle {
            let c = &mut self.ch[1];
            c.out_buf.fill(0);
            c.s_lpc_q14.fill(0);
            c.lag_prev = 100;
            c.last_gain_index = 10;
            c.prev_signal_type = TYPE_NO_VOICE_ACTIVITY;
            c.first_frame_after_reset = true;
        }
        let has_side = !decode_only_middle;
        let flen = self.ch[0].frame_length;
        let mut tmp = [vec![0i16; flen + 2], vec![0i16; flen + 2]];
        for n in 0..n_internal {
            if n == 0 || has_side {
                let frame_index = self.ch[0].frames_decoded as isize - n as isize;
                let cond = if frame_index <= 0 {
                    CODE_INDEPENDENTLY
                } else if n > 0 && self.prev_decode_only_middle {
                    CODE_INDEPENDENTLY_NO_LTP_SCALING
                } else {
                    CODE_CONDITIONALLY
                };
                let c = &mut self.ch[n];
                let mut out = vec![0i16; c.frame_length];
                c.decode_frame(ec, &mut out, cond);
                tmp[n][2..2 + out.len()].copy_from_slice(&out);
            }
            self.ch[n].frames_decoded += 1;
        }
        if n_api == 2 && n_internal == 2 {
            let (a, b) = tmp.split_at_mut(1);
            ms_to_lr(&mut self.stereo, &mut a[0], &mut b[0], ms_pred, self.ch[0].fs_khz, flen);
        } else {
            tmp[0][..2].copy_from_slice(&self.stereo.s_mid);
            self.stereo.s_mid.copy_from_slice(&tmp[0][flen..flen + 2]);
        }
        let mut outs: Vec<Vec<i16>> = Vec::new();
        for n in 0..n_api.min(n_internal) {
            let r = self.ch[n].resampler.as_mut().ok_or("SILK resampler missing")?;
            outs.push(r.run(&tmp[n][1..1 + flen]));
        }
        if n_api == 2 && n_internal == 1 {
            if stereo_to_mono {
                let r = self.ch[1].resampler.as_mut().ok_or("SILK resampler missing")?;
                outs.push(r.run(&tmp[0][1..1 + flen]));
            } else {
                outs.push(outs[0].clone());
            }
        }
        self.prev_decode_only_middle = decode_only_middle;
        let n = outs[0].len();
        let mut inter = vec![0i16; n * n_api];
        for (c, o) in outs.iter().enumerate().take(n_api) {
            for i in 0..n {
                inter[i * n_api + c] = o[i];
            }
        }
        Ok(inter)
    }
}
