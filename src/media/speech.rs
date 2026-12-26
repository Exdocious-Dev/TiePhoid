// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid's own speech recogniser (no operating-system service, no outside
//! code): 16 kHz audio -> 80-band log-mel frames (own FFT) -> a convolutional
//! network giving letter probabilities every 20 ms -> CTC best-path decoding
//! into words with times.
//!
//! The network is trained by Tiephoid itself (`tiephoid --train-speech <data>
//! <model>`): CTC loss, back-propagation and Adam written here, on public
//! speech data laid out like LibriSpeech (`*.trans.txt` beside the audio).
//! The trained weights are a plain file (`speech.tiem`) that Tiephoid loads.

use super::inflate::Tar;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub const RATE: usize = 16_000;
const HOP: usize = 160; // 10 ms
const WIN: usize = 400; // 25 ms
const NFFT: usize = 512;
pub const MELS: usize = 80;
/// Output symbols: 0 = blank, then these.
pub const ALPHABET: &[u8] = b" abcdefghijklmnopqrstuvwxyz'";
pub const VOCAB: usize = 29;
/// Seconds per output frame (the first layer halves the 10 ms frame rate).
pub const FRAME: f64 = 0.02;

// ---------------------------------------------------------------------------
// Matched STT preprocess (train load + transcription must stay identical)
//
// 2026-12-05 OBS conditioning sweep: time-stretch ~0.90× (`speed_090`) was the
// best WER domain shift. Apply it on *every* path into features / CTC decode so
// train and recognition hear the same audio. Wall-clock times are recovered with
// `stt_time_to_source`. Stochastic augs (`augment`: SpecAugment + train noise)
// stay train-only — they must not run at decode.

/// Numerator / denominator of the matched speed (`from`/`to` for linear resample).
/// `10/11` ≈ 0.909× playback (longer, lower) — same ratio as edit-bench `speed_090`.
pub const STT_SPEED_FROM: u32 = 10;
pub const STT_SPEED_TO: u32 = 11;

fn stt_prep_enabled() -> bool {
    // Escape for old `.tiem` weights trained without this domain, or A/B tests.
    // When set, train *and* decode skip the stretch (still matched).
    std::env::var_os("TIEPHOID_STT_NOPREP").is_none()
}

/// Wall-clock seconds per one second of preprocessed audio (`FROM/TO`).
pub fn stt_time_to_source(t_preprocessed: f64) -> f64 {
    if !stt_prep_enabled() {
        return t_preprocessed;
    }
    t_preprocessed * (STT_SPEED_FROM as f64 / STT_SPEED_TO as f64)
}

/// Linear resample used by the matched STT domain (and edit-bench speed edits).
pub fn resample_linear(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let n = (x.len() as f64 * to as f64 / from as f64).round() as usize;
    if n == 0 {
        return Vec::new();
    }
    let mut out = vec![0f32; n];
    for (i, o) in out.iter_mut().enumerate() {
        let t = i as f64 * from as f64 / to as f64;
        let j = t.floor() as usize;
        let f = (t - j as f64) as f32;
        let a = x[j.min(x.len() - 1)];
        let b = x[(j + 1).min(x.len() - 1)];
        *o = a + (b - a) * f;
    }
    out
}

/// Shared preprocess before mel features / CTC: optional VAD trim, then
/// `speed_090` stretch. Call on wall-clock 16 kHz mono at every train and
/// transcription entry so both sides stay matched.
pub fn stt_preprocess(pcm_16k: &[f32]) -> Vec<f32> {
    let trimmed = super::speech_improve::vad_trim(pcm_16k);
    if !stt_prep_enabled() {
        return trimmed;
    }
    resample_linear(&trimmed, STT_SPEED_FROM, STT_SPEED_TO)
}

// ---------------------------------------------------------------------------
// Features

fn fft(re: &mut [f32], im: &mut [f32]) {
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
        let ang = -2.0 * std::f32::consts::PI / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (s, c) = (ang * k as f32).sin_cos();
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

fn mel_filters() -> &'static Vec<Vec<(usize, f32)>> {
    static F: std::sync::OnceLock<Vec<Vec<(usize, f32)>>> = std::sync::OnceLock::new();
    F.get_or_init(|| {
        let mel = |f: f32| 2595.0 * (1.0 + f / 700.0).log10();
        let hz = |m: f32| 700.0 * (10f32.powf(m / 2595.0) - 1.0);
        let (lo, hi) = (mel(20.0), mel(7600.0));
        let pts: Vec<f32> = (0..MELS + 2).map(|i| hz(lo + (hi - lo) * i as f32 / (MELS + 1) as f32) * NFFT as f32 / RATE as f32).collect();
        (0..MELS)
            .map(|m| {
                let (a, c, b) = (pts[m], pts[m + 1], pts[m + 2]);
                (a.floor() as usize..=b.ceil() as usize)
                    .filter(|&k| k <= NFFT / 2)
                    .filter_map(|k| {
                        let f = k as f32;
                        let w = if f < c { (f - a) / (c - a) } else { (b - f) / (b - c) };
                        (w > 0.0).then_some((k, w))
                    })
                    .collect()
            })
            .collect()
    })
}

/// Normalised log-mel features, channel-major ([MELS][T]), and T.
pub fn features(pcm: &[f32]) -> (Vec<f32>, usize) {
    if pcm.len() < WIN {
        return (Vec::new(), 0);
    }
    let t = (pcm.len() - WIN) / HOP + 1;
    let win: Vec<f32> = (0..WIN).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / WIN as f32).cos()).collect();
    let fb = mel_filters();
    let mut out = vec![0f32; MELS * t];
    let (mut re, mut im) = (vec![0f32; NFFT], vec![0f32; NFFT]);
    for f in 0..t {
        re.iter_mut().for_each(|v| *v = 0.0);
        im.iter_mut().for_each(|v| *v = 0.0);
        let s = &pcm[f * HOP..f * HOP + WIN];
        for i in 0..WIN {
            // Pre-emphasis, then the window.
            let prev = if i > 0 { s[i - 1] } else { 0.0 };
            re[i] = (s[i] - 0.97 * prev) * win[i];
        }
        fft(&mut re, &mut im);
        for (m, filt) in fb.iter().enumerate() {
            let e: f32 = filt.iter().map(|&(k, w)| (re[k] * re[k] + im[k] * im[k]) * w).sum();
            out[m * t + f] = (e + 1e-10).ln();
        }
    }
    // Each band to zero mean, unit variance over the utterance.
    for m in 0..MELS {
        let row = &mut out[m * t..(m + 1) * t];
        let mean = row.iter().sum::<f32>() / t as f32;
        let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / t as f32;
        let k = 1.0 / (var.sqrt() + 1e-5);
        row.iter_mut().for_each(|v| *v = (*v - mean) * k);
    }
    (out, t)
}

// ---------------------------------------------------------------------------
// The network: conv(80->C, k11, /2) ReLU, N x residual conv(C->C, k5) ReLU, conv(C->29, k1)

#[derive(Clone)]
pub struct Conv {
    pub cin: usize,
    pub cout: usize,
    pub k: usize,
    pub stride: usize,
    pub w: Vec<f32>,
    pub b: Vec<f32>,
}

impl Conv {
    fn new(cin: usize, cout: usize, k: usize, stride: usize, seed: &mut u64) -> Conv {
        let scale = (2.0 / (cin * k) as f32).sqrt();
        let w = (0..cin * cout * k)
            .map(|_| {
                *seed ^= *seed << 13;
                *seed ^= *seed >> 7;
                *seed ^= *seed << 17;
                ((*seed >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0) * scale * 1.7
            })
            .collect();
        Conv { cin, cout, k, stride, w, b: vec![0.0; cout] }
    }
    fn tout(&self, t: usize) -> usize {
        t.div_ceil(self.stride)
    }
    fn forward(&self, x: &[f32], t: usize) -> Vec<f32> {
        if self.stride == 1 {
            return conv_s1(&self.w, &self.b, self.cin, self.cout, self.k, x, t);
        }
        let to = self.tout(t);
        let pad = self.k / 2;
        let mut y = vec![0f32; self.cout * to];
        for o in 0..self.cout {
            let yo = &mut y[o * to..(o + 1) * to];
            yo.iter_mut().for_each(|v| *v = self.b[o]);
            for i in 0..self.cin {
                let xi = &x[i * t..(i + 1) * t];
                for j in 0..self.k {
                    let wv = self.w[(o * self.cin + i) * self.k + j];
                    // Output frames whose input index is inside 0..t.
                    let lo = (pad.saturating_sub(j)).div_ceil(self.stride);
                    let hi = ((t + pad).saturating_sub(j)).div_ceil(self.stride).min(to);
                    if self.stride == 1 {
                        let off = j as isize - pad as isize;
                        for (tt, yv) in yo.iter_mut().enumerate().take(hi).skip(lo) {
                            *yv += wv * xi[(tt as isize + off) as usize];
                        }
                    } else {
                        for (tt, yv) in yo.iter_mut().enumerate().take(hi).skip(lo) {
                            *yv += wv * xi[tt * self.stride + j - pad];
                        }
                    }
                }
            }
        }
        y
    }
    /// Gradients: adds into dw / db, returns dx (empty when `need_dx` is false).
    fn backward(&self, x: &[f32], t: usize, dy: &[f32], dw: &mut [f32], db: &mut [f32], need_dx: bool) -> Vec<f32> {
        if self.stride == 1 {
            let (k, pad) = (self.k, self.k / 2);
            for o in 0..self.cout {
                db[o] += dy[o * t..(o + 1) * t].iter().sum::<f32>();
            }
            // dW[o][i][j] = sum_t dy[o][t] * x[i][t + j - pad]
            let tp = t + k + 8;
            let mut xp = vec![0f32; self.cin * tp];
            for i in 0..self.cin {
                xp[i * tp + pad..i * tp + pad + t].copy_from_slice(&x[i * t..(i + 1) * t]);
            }
            let tc = t / 8;
            for o in 0..self.cout {
                let dyo = &dy[o * t..(o + 1) * t];
                for i in 0..self.cin {
                    let xi = &xp[i * tp..(i + 1) * tp];
                    let mut acc = [[0f32; 8]; 16];
                    for c in 0..tc {
                        let d: &[f32; 8] = dyo[c * 8..c * 8 + 8].try_into().unwrap();
                        for (j, a) in acc.iter_mut().enumerate().take(k) {
                            let xv: &[f32; 8] = xi[c * 8 + j..c * 8 + j + 8].try_into().unwrap();
                            for l in 0..8 {
                                a[l] += d[l] * xv[l];
                            }
                        }
                    }
                    let wi = (o * self.cin + i) * k;
                    for j in 0..k {
                        let mut g: f32 = acc[j].iter().sum();
                        for tt in tc * 8..t {
                            g += dyo[tt] * xi[tt + j];
                        }
                        dw[wi + j] += g;
                    }
                }
            }
            if !need_dx {
                return Vec::new();
            }
            // dx = transposed convolution: weights wT[i][o][k-1-j], input dy.
            let mut wt = vec![0f32; self.w.len()];
            for o in 0..self.cout {
                for i in 0..self.cin {
                    for j in 0..k {
                        wt[(i * self.cout + o) * k + (k - 1 - j)] = self.w[(o * self.cin + i) * k + j];
                    }
                }
            }
            return conv_s1(&wt, &vec![0.0; self.cin], self.cout, self.cin, k, dy, t);
        }
        let to = self.tout(t);
        let pad = self.k / 2;
        let mut dx = vec![0f32; self.cin * t];
        for o in 0..self.cout {
            let dyo = &dy[o * to..(o + 1) * to];
            db[o] += dyo.iter().sum::<f32>();
            for i in 0..self.cin {
                let xi = &x[i * t..(i + 1) * t];
                let dxi = &mut dx[i * t..(i + 1) * t];
                for j in 0..self.k {
                    let lo = (pad.saturating_sub(j)).div_ceil(self.stride);
                    let hi = ((t + pad).saturating_sub(j)).div_ceil(self.stride).min(to);
                    let wi = (o * self.cin + i) * self.k + j;
                    let wv = self.w[wi];
                    let mut g = 0f32;
                    for tt in lo..hi {
                        let xi_t = tt * self.stride + j - pad;
                        g += dyo[tt] * xi[xi_t];
                        dxi[xi_t] += wv * dyo[tt];
                    }
                    dw[wi] += g;
                }
            }
        }
        dx
    }
}

/// Stride-1 convolution with "same" padding: y[o][t] = b[o] + sum_i sum_j w[o][i][j] x[i][t + j - k/2].
/// Blocked over 4 outputs x 8 frames so the sums stay in registers.
fn conv_s1(w: &[f32], b: &[f32], cin: usize, cout: usize, k: usize, x: &[f32], t: usize) -> Vec<f32> {
    let pad = k / 2;
    let tp = t + k + 8;
    let mut xp = vec![0f32; cin * tp];
    for i in 0..cin {
        xp[i * tp + pad..i * tp + pad + t].copy_from_slice(&x[i * t..(i + 1) * t]);
    }
    let ob = cout.div_ceil(4);
    // Weights regrouped as [block][i][j][4].
    let mut wr = vec![0f32; ob * cin * k * 4];
    for o in 0..cout {
        for i in 0..cin {
            for j in 0..k {
                wr[(((o / 4) * cin + i) * k + j) * 4 + o % 4] = w[(o * cin + i) * k + j];
            }
        }
    }
    let mut y = vec![0f32; cout * t];
    let tc = t.div_ceil(8);
    for blk in 0..ob {
        let wb = &wr[blk * cin * k * 4..(blk + 1) * cin * k * 4];
        for c in 0..tc {
            let t0 = c * 8;
            let mut acc = [[0f32; 8]; 4];
            for i in 0..cin {
                let xr = &xp[i * tp + t0..i * tp + t0 + k + 8];
                let wi = &wb[i * k * 4..(i + 1) * k * 4];
                for j in 0..k {
                    let xv: &[f32; 8] = xr[j..j + 8].try_into().unwrap();
                    let w4: &[f32; 4] = wi[j * 4..j * 4 + 4].try_into().unwrap();
                    for oo in 0..4 {
                        for l in 0..8 {
                            acc[oo][l] += w4[oo] * xv[l];
                        }
                    }
                }
            }
            for (oo, a) in acc.iter().enumerate() {
                let o = blk * 4 + oo;
                if o >= cout {
                    break;
                }
                for l in 0..8.min(t - t0) {
                    y[o * t + t0 + l] = a[l] + b[o];
                }
            }
        }
    }
    y
}

#[derive(Clone)]
pub struct Model {
    pub layers: Vec<Conv>,
    /// Every layer after the first normalises its input per frame (across
    /// channels: zero mean, unit variance) before its convolution.
    pub norm: bool,
    /// What a one-file model carries besides the network (none in older files).
    pub pack: Option<std::sync::Arc<Pack>>,
}

/// A voice model is one file: `TPVOICE`, the format version, what the model is
/// (`key=value` lines), its own word list, then the network as before. Older files
/// are the network alone; they load the same and use the built-in word list.
#[derive(Debug, PartialEq)]
pub struct Pack {
    /// name, version, language, words_from (standard list number), sources,
    /// licence, kind (official / personal).
    pub info: Vec<(String, String)>,
    /// A word list file (`Lm`), as it was packed.
    words: Vec<u8>,
}

const PACK_MAGIC: &[u8] = b"TPVOICE";
const PACK_VERSION: u32 = 1;

/// The message for a model made for a later Tiephoid.
pub const NEEDS_UPDATE: &str = "This voice model needs a newer version of Tiephoid. Please update: https://tiephoid.com/downloads/";

impl Pack {
    /// `words`: a word list file's bytes (checked).
    pub fn new(info: Vec<(String, String)>, words: Vec<u8>) -> Result<Pack, String> {
        Lm::from_bytes(&words)?;
        // One line each, so a value can't pass for another key.
        let line = |s: &str| s.replace(['\n', '\r'], " ").trim().to_string();
        Ok(Pack { info: info.into_iter().map(|(k, v)| (line(&k).replace('=', " "), line(&v))).collect(), words })
    }

    #[cfg(test)]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.info.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(PACK_MAGIC);
        out.extend_from_slice(&PACK_VERSION.to_le_bytes());
        let info: String = self.info.iter().map(|(k, v)| format!("{k}={v}\n")).collect();
        for part in [info.as_bytes(), &self.words] {
            out.extend_from_slice(&(part.len() as u32).to_le_bytes());
            out.extend_from_slice(part);
        }
    }

    /// The pack at the start of `d` (after the magic), and the network after it.
    fn read(d: &[u8]) -> Result<(Pack, &[u8]), String> {
        let cut = || "model file cut short".to_string();
        let (v, mut d) = d.split_first_chunk::<4>().ok_or_else(cut)?;
        if u32::from_le_bytes(*v) > PACK_VERSION {
            return Err(NEEDS_UPDATE.into());
        }
        let mut part = || -> Result<&[u8], String> {
            let (n, rest) = d.split_first_chunk::<4>().ok_or_else(cut)?;
            let (p, rest) = rest.split_at_checked(u32::from_le_bytes(*n) as usize).ok_or_else(cut)?;
            d = rest;
            Ok(p)
        };
        let info = String::from_utf8_lossy(part()?).lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let words = part()?.to_vec();
        Ok((Pack::new(info, words)?, d))
    }
}

/// What a forward pass keeps for the backward pass.
pub struct Cache {
    /// Input of each layer's convolution (normalised when `norm`) and its frame count.
    xs: Vec<(Vec<f32>, usize)>,
    /// Each hidden layer's pre-activation (for the ReLU).
    zs: Vec<Vec<f32>>,
    /// 1 / standard deviation of each frame, per normalised layer.
    rs: Vec<Vec<f32>>,
}

/// IEEE half precision from f32 (round to nearest; tiny values flush to 0).
pub fn f32_to_f16(v: f32) -> u16 {
    let b = v.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xFF) as i32 - 127 + 15;
    let man = b & 0x7F_FFFF;
    if exp >= 31 {
        return sign | 0x7C00;
    }
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        let m = (man | 0x80_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    let h = ((exp as u32) << 10) | (man >> 13);
    // Round to nearest (a carry may move into the exponent, which is right).
    let h = h + ((man >> 12) & 1);
    sign | h.min(0x7BFF) as u16
}

pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1F) as u32;
    let man = (h & 0x3FF) as u32;
    let bits = match exp {
        0 if man == 0 => sign,
        0 => {
            // Subnormal: normalise.
            let mut e = 127 - 15 + 1;
            let mut m = man;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            sign | ((e as u32) << 23) | ((m & 0x3FF) << 13)
        }
        31 => sign | 0x7F80_0000 | (man << 13),
        _ => sign | ((exp + 127 - 15) << 23) | (man << 13),
    };
    f32::from_bits(bits)
}

/// How many weights a layer has; sizes no real model has are refused.
fn weights(cin: usize, cout: usize, k: usize) -> Result<usize, String> {
    if [cin, cout].iter().any(|c| !(1..=8192).contains(c)) || !(1..=255).contains(&k) {
        return Err("the voice model is damaged (impossible layer size)".into());
    }
    Ok(cin * cout * k)
}

/// A word list file, set up for decoding (light word scores: they help a little at
/// this model's accuracy; measured with --eval-speech).
pub fn load_words(path: &Path) -> Result<Lm, String> {
    Lm::load(path).map(for_decoding)
}

/// The word list built into the program, set up for decoding: plain words and how
/// often they follow each other, from Mozilla Common Voice sentences (CC0). Voice
/// models are never built in.
pub fn builtin_words() -> Option<Lm> {
    Lm::from_bytes(BUILTIN_WORDS).ok().map(for_decoding)
}

/// The built-in (standard) list's number: raise it when the list changes. A new
/// model gets a copy of the list and notes this number (`words_from`).
pub const STANDARD_WORDS: u32 = 1;

/// The standard list as a file's bytes, to pack into a model.
pub fn standard_words() -> Vec<u8> {
    BUILTIN_WORDS.to_vec()
}

static BUILTIN_WORDS: &[u8] = include_bytes!("../../assets/words.tielm");

fn for_decoding(mut l: Lm) -> Lm {
    // Measured on held-out clips: 0.15 beats 0.2 and higher; more weight turns
    // unclear words into wrong ones.
    l.alpha = 0.15;
    l.beta = 1.5;
    l
}

/// Per-frame normalisation of [C][T] across channels: (normalised, 1/std per frame).
pub fn frame_norm(x: &[f32], c: usize, t: usize) -> (Vec<f32>, Vec<f32>) {
    let mut mean = vec![0f32; t];
    for ch in 0..c {
        for (m, v) in mean.iter_mut().zip(&x[ch * t..(ch + 1) * t]) {
            *m += v;
        }
    }
    mean.iter_mut().for_each(|m| *m /= c as f32);
    let mut var = vec![0f32; t];
    for ch in 0..c {
        for ((s, v), m) in var.iter_mut().zip(&x[ch * t..(ch + 1) * t]).zip(&mean) {
            *s += (v - m) * (v - m);
        }
    }
    let rstd: Vec<f32> = var.iter().map(|s| 1.0 / (s / c as f32 + 1e-5).sqrt()).collect();
    let mut y = vec![0f32; c * t];
    for ch in 0..c {
        for tt in 0..t {
            y[ch * t + tt] = (x[ch * t + tt] - mean[tt]) * rstd[tt];
        }
    }
    (y, rstd)
}

/// Gradient through `frame_norm`: dx = rstd * (g - mean(g) - y * mean(g * y)), per frame.
pub fn frame_norm_back(g: &[f32], y: &[f32], rstd: &[f32], c: usize, t: usize) -> Vec<f32> {
    let (mut mg, mut mgy) = (vec![0f32; t], vec![0f32; t]);
    for ch in 0..c {
        for tt in 0..t {
            mg[tt] += g[ch * t + tt];
            mgy[tt] += g[ch * t + tt] * y[ch * t + tt];
        }
    }
    let mut dx = vec![0f32; c * t];
    for ch in 0..c {
        for tt in 0..t {
            let i = ch * t + tt;
            dx[i] = rstd[tt] * (g[i] - mg[tt] / c as f32 - y[i] * mgy[tt] / c as f32);
        }
    }
    dx
}

impl Model {
    #[cfg(test)]
    pub fn new(channels: usize, blocks: usize) -> Model {
        Model::with_kernel(channels, blocks, 5)
    }

    /// `kernel` (odd, 3..=11): frames each residual block sees (20 ms apart).
    pub fn with_kernel(channels: usize, blocks: usize, kernel: usize) -> Model {
        let kernel = (kernel.clamp(3, 11)) | 1;
        let mut seed = 0x2545_F491_4F6C_DD1D;
        let mut layers = vec![Conv::new(MELS, channels, 11, 2, &mut seed)];
        for _ in 0..blocks {
            layers.push(Conv::new(channels, channels, kernel, 1, &mut seed));
        }
        layers.push(Conv::new(channels, VOCAB, 1, 1, &mut seed));
        Model { layers, norm: true, pack: None }
    }

    pub fn params(&self) -> usize {
        self.layers.iter().map(|l| l.w.len() + l.b.len()).sum()
    }

    /// Logits [VOCAB][T'] and T'.
    pub fn forward(&self, feats: &[f32], t: usize) -> (Vec<f32>, usize, Cache) {
        let mut cache = Cache { xs: Vec::new(), zs: Vec::new(), rs: Vec::new() };
        let mut x = feats.to_vec();
        let mut t = t;
        let n = self.layers.len();
        for (li, l) in self.layers.iter().enumerate() {
            let z = if self.norm && li > 0 {
                let (xn, r) = frame_norm(&x, l.cin, t);
                let z = l.forward(&xn, t);
                cache.xs.push((xn, t));
                cache.rs.push(r);
                z
            } else {
                cache.xs.push((x.clone(), t));
                l.forward(&x, t)
            };
            let to = l.tout(t);
            if li == n - 1 {
                return (z, to, cache);
            }
            let relu: Vec<f32> = z.iter().map(|v| v.max(0.0)).collect();
            cache.zs.push(z);
            // Residual blocks (same size in and out).
            x = if li > 0 { relu.iter().zip(&x).map(|(a, b)| a + b).collect() } else { relu };
            t = to;
        }
        unreachable!()
    }

    /// The forward pass for recognising (keeps nothing for training, so
    /// several pieces can be recognised at once without much memory).
    pub fn infer(&self, feats: &[f32], t: usize) -> (Vec<f32>, usize) {
        let mut x = feats.to_vec();
        let mut t = t;
        let n = self.layers.len();
        for (li, l) in self.layers.iter().enumerate() {
            let mut z = if self.norm && li > 0 { l.forward(&frame_norm(&x, l.cin, t).0, t) } else { l.forward(&x, t) };
            let to = l.tout(t);
            if li == n - 1 {
                return (z, to);
            }
            if li > 0 {
                z.iter_mut().zip(&x).for_each(|(a, b)| *a = a.max(0.0) + b);
            } else {
                z.iter_mut().for_each(|a| *a = a.max(0.0));
            }
            x = z;
            t = to;
        }
        unreachable!()
    }

    /// Back-propagates dlogits; adds into `grads` (same shape as the layers).
    pub fn backward(&self, cache: &Cache, dlogits: &[f32], grads: &mut [Conv]) {
        let n = self.layers.len();
        let (x, t) = &cache.xs[n - 1];
        let mut dx = self.layers[n - 1].backward(x, *t, dlogits, &mut grads[n - 1].w, &mut grads[n - 1].b, true);
        if self.norm {
            dx = frame_norm_back(&dx, x, &cache.rs[n - 2], self.layers[n - 1].cin, *t);
        }
        for li in (0..n - 1).rev() {
            let z = &cache.zs[li];
            // Through the ReLU (the residual path passes dx straight down too).
            let dz: Vec<f32> = dx.iter().zip(z).map(|(d, z)| if *z > 0.0 { *d } else { 0.0 }).collect();
            let (x, t) = &cache.xs[li];
            let g = &mut grads[li];
            let dxin = self.layers[li].backward(x, *t, &dz, &mut g.w, &mut g.b, li > 0);
            if li == 0 {
                break; // nothing needs the gradient of the input features
            }
            let dxin = if self.norm { frame_norm_back(&dxin, x, &cache.rs[li - 1], self.layers[li].cin, *t) } else { dxin };
            dx = dxin.iter().zip(&dx).map(|(a, b)| a + b).collect();
        }
    }

    pub fn zero_like(&self) -> Vec<Conv> {
        self.layers.iter().map(|l| Conv { w: vec![0.0; l.w.len()], b: vec![0.0; l.b.len()], ..l.clone() }).collect()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut b = Vec::new();
        if let Some(p) = &self.pack {
            p.write(&mut b);
        }
        b.extend_from_slice(if self.norm { b"TPSPEECH2" } else { b"TPSPEECH1" });
        b.extend_from_slice(&(self.layers.len() as u32).to_le_bytes());
        for l in &self.layers {
            for v in [l.cin, l.cout, l.k, l.stride] {
                b.extend_from_slice(&(v as u32).to_le_bytes());
            }
            for v in l.w.iter().chain(&l.b) {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        // Written beside, then moved over (a crash never leaves half a model).
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, b)?;
        std::fs::rename(tmp, path)
    }

    /// The model with its weights as 16-bit floats (half the size, for
    /// downloads). Loads like any other model file.
    pub fn save_half(&self, path: &Path) -> std::io::Result<()> {
        let mut b = Vec::new();
        if let Some(p) = &self.pack {
            p.write(&mut b);
        }
        b.extend_from_slice(b"TPSPEECH3");
        b.push(self.norm as u8);
        b.extend_from_slice(&(self.layers.len() as u32).to_le_bytes());
        for l in &self.layers {
            for v in [l.cin, l.cout, l.k, l.stride] {
                b.extend_from_slice(&(v as u32).to_le_bytes());
            }
            for v in l.w.iter().chain(&l.b) {
                b.extend_from_slice(&f32_to_f16(*v).to_le_bytes());
            }
        }
        std::fs::write(path, b)
    }

    pub fn load(path: &Path) -> Result<Model, String> {
        Model::from_bytes(&std::fs::read(path).map_err(|e| e.to_string())?)
    }

    /// For training on: what comes out is no longer the official model it started from.
    pub fn load_to_train(path: &Path) -> Result<Model, String> {
        let mut m = Model::load(path)?;
        if let Some(p) = &m.pack {
            let mut info = p.info.clone();
            info.retain(|(k, _)| k != "kind");
            info.push(("kind".into(), "personal".into()));
            m.pack = Some(std::sync::Arc::new(Pack { info, words: p.words.clone() }));
        }
        Ok(m)
    }

    /// The words to recognise with: the model's own list; for an older model without
    /// one, a word list file put with it (`beside`), else the built-in list.
    pub fn words(&self, beside: Option<&Path>) -> Option<Lm> {
        let own = self.pack.as_ref().and_then(|p| Lm::from_bytes(&p.words).ok()).map(for_decoding);
        own.or_else(|| beside.and_then(|p| load_words(p).ok())).or_else(builtin_words)
    }

    pub fn from_bytes(d: &[u8]) -> Result<Model, String> {
        let (pack, net) = match d.strip_prefix(PACK_MAGIC) {
            Some(rest) => {
                let (p, net) = Pack::read(rest)?;
                (Some(std::sync::Arc::new(p)), net)
            }
            None => (None, d),
        };
        let mut m = Model::network(net)?;
        m.check_shape()?;
        m.pack = pack;
        Ok(m)
    }

    /// The layers fit each other and this program (a damaged or foreign file is
    /// refused here, not found out while it runs).
    fn check_shape(&self) -> Result<(), String> {
        let n = self.layers.len();
        let mut c = MELS;
        for (i, l) in self.layers.iter().enumerate() {
            let hidden = i > 0 && i + 1 < n;
            if l.cin != c || (hidden && l.cout != l.cin) || l.k % 2 == 0 || l.stride != if i == 0 { 2 } else { 1 } {
                return Err("the voice model is damaged (its layers don't fit)".into());
            }
            c = l.cout;
        }
        if n < 2 || c != VOCAB {
            return Err("the voice model is damaged (its layers don't fit)".into());
        }
        Ok(())
    }

    fn network(d: &[u8]) -> Result<Model, String> {
        if d.get(..9) == Some(b"TPSPEECH3") {
            return Model::from_half(d);
        }
        let norm = match d.get(..9) {
            Some(b"TPSPEECH1") => false,
            Some(b"TPSPEECH2") => true,
            Some(m) if m.starts_with(b"TPSPEECH") && m[8].is_ascii_digit() && m[8] > b'3' => return Err(NEEDS_UPDATE.into()),
            _ => return Err("not a Tiephoid speech model".into()),
        };
        let mut p = 9;
        let mut u = || -> Result<usize, String> {
            let v = d.get(p..p + 4).ok_or("model file cut short")?;
            p += 4;
            Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize)
        };
        let n = u()?;
        let mut layers = Vec::new();
        for _ in 0..n {
            let (cin, cout, k, stride) = (u()?, u()?, u()?, u()?);
            let mut f = |count: usize| -> Result<Vec<f32>, String> {
                (0..count).map(|_| u().map(|b| f32::from_bits(b as u32))).collect()
            };
            let w = f(weights(cin, cout, k)?)?;
            let b = f(cout)?;
            layers.push(Conv { cin, cout, k, stride, w, b });
        }
        Ok(Model { layers, norm, pack: None })
    }

    fn from_half(d: &[u8]) -> Result<Model, String> {
        let norm = *d.get(9).ok_or("model file cut short")? != 0;
        let mut p = 10;
        let mut u = |n: usize| -> Result<&[u8], String> {
            let v = d.get(p..p + n).ok_or("model file cut short")?;
            p += n;
            Ok(v)
        };
        let n = u32::from_le_bytes(u(4)?.try_into().unwrap()) as usize;
        let mut layers = Vec::new();
        for _ in 0..n {
            let mut dims = [0usize; 4];
            for v in dims.iter_mut() {
                *v = u32::from_le_bytes(u(4)?.try_into().unwrap()) as usize;
            }
            let [cin, cout, k, stride] = dims;
            let mut f = |count: usize| -> Result<Vec<f32>, String> { Ok(u(count * 2)?.as_chunks::<2>().0.iter().map(|b| f16_to_f32(u16::from_le_bytes([b[0], b[1]]))).collect()) };
            let w = f(weights(cin, cout, k)?)?;
            let b = f(cout)?;
            layers.push(Conv { cin, cout, k, stride, w, b });
        }
        Ok(Model { layers, norm, pack: None })
    }
}

// ---------------------------------------------------------------------------
// CTC

fn log_softmax(logits: &[f32], t: usize) -> Vec<f32> {
    let mut out = vec![0f32; VOCAB * t];
    for tt in 0..t {
        let m = (0..VOCAB).map(|v| logits[v * t + tt]).fold(f32::MIN, f32::max);
        let s: f32 = (0..VOCAB).map(|v| (logits[v * t + tt] - m).exp()).sum();
        let ls = m + s.ln();
        for v in 0..VOCAB {
            out[v * t + tt] = logits[v * t + tt] - ls;
        }
    }
    out
}

fn lse(a: f32, b: f32) -> f32 {
    if a == f32::NEG_INFINITY {
        return b;
    }
    if b == f32::NEG_INFINITY {
        return a;
    }
    let m = a.max(b);
    m + ((a - m).exp() + (b - m).exp()).ln()
}

/// Text -> label indices (1..VOCAB-1); other characters are dropped.
pub fn labels(text: &str) -> Vec<usize> {
    text.to_lowercase().bytes().filter_map(|c| ALPHABET.iter().position(|a| *a == c).map(|i| i + 1)).collect()
}

/// CTC loss and its gradient with respect to the logits (None if the audio
/// is too short for the text).
pub fn ctc(logits: &[f32], t: usize, lab: &[usize]) -> Option<(f32, Vec<f32>)> {
    let lp = log_softmax(logits, t);
    let mut ext = vec![0usize; 2 * lab.len() + 1];
    for (i, l) in lab.iter().enumerate() {
        ext[2 * i + 1] = *l;
    }
    let s = ext.len();
    let ninf = f32::NEG_INFINITY;
    let mut a = vec![ninf; s * t];
    let mut b = vec![ninf; s * t];
    a[0] = lp[ext[0] * t];
    if s > 1 {
        a[1] = lp[ext[1] * t];
    }
    for tt in 1..t {
        for k in 0..s {
            let mut v = a[k * t + tt - 1];
            if k >= 1 {
                v = lse(v, a[(k - 1) * t + tt - 1]);
            }
            if k >= 2 && ext[k] != 0 && ext[k] != ext[k - 2] {
                v = lse(v, a[(k - 2) * t + tt - 1]);
            }
            a[k * t + tt] = v + lp[ext[k] * t + tt];
        }
    }
    b[(s - 1) * t + t - 1] = lp[ext[s - 1] * t + t - 1];
    if s > 1 {
        b[(s - 2) * t + t - 1] = lp[ext[s - 2] * t + t - 1];
    }
    for tt in (0..t - 1).rev() {
        for k in 0..s {
            let mut v = b[k * t + tt + 1];
            if k + 1 < s {
                v = lse(v, b[(k + 1) * t + tt + 1]);
            }
            if k + 2 < s && ext[k] != 0 && ext[k] != ext[k + 2] {
                v = lse(v, b[(k + 2) * t + tt + 1]);
            }
            b[k * t + tt] = v + lp[ext[k] * t + tt];
        }
    }
    let ll = lse(a[(s - 1) * t + t - 1], if s > 1 { a[(s - 2) * t + t - 1] } else { ninf });
    if !ll.is_finite() {
        return None;
    }
    // d(-log p)/d logit = softmax - occupancy.
    let mut g: Vec<f32> = lp.iter().map(|v| v.exp()).collect();
    for tt in 0..t {
        for k in 0..s {
            let ab = a[k * t + tt] + b[k * t + tt] - lp[ext[k] * t + tt];
            if ab > ninf {
                g[ext[k] * t + tt] -= (ab - ll).exp();
            }
        }
    }
    Some((-ll, g))
}

/// A recognised word with its time (seconds into the audio).
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// The recogniser wasn't sure of it (worth a look; "(inaudible)" always is).
    pub doubt: bool,
}

/// How sure the model is of a word (0..1): over the word's frames, the mean
/// probability of the likeliest letter (blank left out).
pub fn word_confidence(logits: &[f32], t: usize, w: &Word) -> f32 {
    let (a, b) = (((w.start / FRAME) as usize).min(t), ((w.end / FRAME).ceil() as usize).min(t));
    if b <= a {
        return 1.0;
    }
    let mut sum = 0f32;
    for tt in a..b {
        let mx = (0..VOCAB).map(|c| logits[c * t + tt]).fold(f32::MIN, f32::max);
        let z: f32 = (0..VOCAB).map(|c| (logits[c * t + tt] - mx).exp()).sum();
        let best = (1..VOCAB).map(|c| (logits[c * t + tt] - mx).exp()).fold(0f32, f32::max);
        sum += best / z.max(1e-12);
    }
    sum / (b - a) as f32
}

/// Below this, a word is not given (it reads "(inaudible)" instead). Measured
/// on your recordings: about 1 word in 20 falls under it, nearly all of them
/// made-up letter runs (higher marks too many real words at this accuracy).
pub const UNSURE: f32 = 0.15;

/// Under this a word is given but flagged as doubtful, for checking in the
/// Transcript (Check words). Measured on the scripted recording: about half of
/// the words under 0.25 are wrong (a third overall); above it the flag tells
/// little more. About 6% of words in a casual recording, 11% in a read one.
pub const DOUBT: f32 = 0.25;

/// Unsure words (confidence under `UNSURE`) become "(inaudible)", runs of them
/// one; doubtful ones (under `DOUBT`) stay, flagged.
pub fn mark_unsure(words: Vec<Word>, logits: &[f32], t: usize) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::with_capacity(words.len());
    for w in words {
        let conf = word_confidence(logits, t, &w);
        if conf >= UNSURE {
            out.push(Word { doubt: conf < DOUBT, ..w });
            continue;
        }
        match out.last_mut() {
            Some(l) if l.text == "(inaudible)" => l.end = w.end,
            _ => out.push(Word { text: "(inaudible)".into(), doubt: true, ..w }),
        }
    }
    out
}

/// Best-path decoding: the likeliest symbol per frame, repeats and blanks
/// collapsed, split into words at spaces.
pub fn greedy(logits: &[f32], t: usize) -> Vec<Word> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let (mut ws, mut we) = (0usize, 0usize);
    let mut prev = 0usize;
    for tt in 0..t {
        let best = (0..VOCAB).max_by(|x, y| logits[x * t + tt].total_cmp(&logits[y * t + tt])).unwrap_or(0);
        if best != prev && best != 0 {
            let c = ALPHABET[best - 1];
            if c == b' ' {
                if !cur.is_empty() {
                    words.push(Word { start: ws as f64 * FRAME, end: (we + 1) as f64 * FRAME, text: std::mem::take(&mut cur), doubt: false });
                }
            } else {
                if cur.is_empty() {
                    ws = tt;
                }
                cur.push(c as char);
                we = tt;
            }
        } else if best == prev && best != 0 && ALPHABET[best - 1] != b' ' {
            we = tt;
        }
        prev = best;
    }
    if !cur.is_empty() {
        words.push(Word { start: ws as f64 * FRAME, end: (we + 1) as f64 * FRAME, text: cur, doubt: false });
    }
    words
}

/// Words in 16 kHz mono audio (in 30 s pieces).
/// Where to end a piece near `want`: the quietest 20 ms in the 6 s before it
/// (so words aren't cut in two), or the end of the audio.
fn quiet_cut(pcm: &[f32], want: usize) -> usize {
    if want >= pcm.len() {
        return pcm.len();
    }
    let step = RATE / 50;
    let from = want.saturating_sub(6 * RATE);
    (from..want.saturating_sub(step))
        .step_by(step)
        .min_by(|&a, &b| {
            let e = |i: usize| pcm[i..i + step].iter().map(|v| v * v).sum::<f32>();
            e(a).total_cmp(&e(b))
        })
        .map(|i| i + step / 2)
        .unwrap_or(want)
}

/// Decode logits into words (beam / greedy + unsure + wall-clock times).
fn words_from_logits(logits: &[f32], to: usize, lm: Option<&Lm>) -> Vec<Word> {
    let words = match lm {
        Some(lm) => beam_decode(logits, to, lm, 24),
        None => greedy(logits, to),
    };
    if std::env::var_os("TIEPHOID_SPEECH_CONF").is_some() {
        for w in &words {
            eprintln!("conf {:.3} {}", word_confidence(logits, to, w), w.text);
        }
    }
    mark_unsure(words, logits, to)
        .into_iter()
        .map(|w| Word {
            start: stt_time_to_source(w.start),
            end: stt_time_to_source(w.end),
            ..w
        })
        .collect()
}

/// One piece's words (times from the piece's start, **wall-clock**).
/// Applies `stt_preprocess` so decode matches the train domain. CPU forward.
fn transcribe_piece(model: &Model, lm: Option<&Lm>, pcm: &[f32]) -> Vec<Word> {
    let pcm = stt_preprocess(pcm);
    let (f, t) = features(&pcm);
    if t <= 10 {
        return Vec::new();
    }
    let (logits, to) = super::speech_improve::infer_maybe_fp16(model, &f, t);
    words_from_logits(&logits, to, lm)
}

/// Quiet-cut piece ranges for a PCM buffer (same cuts GPU and CPU use).
fn transcribe_pieces(pcm: &[f32]) -> Vec<(usize, usize)> {
    let piece = 30 * RATE;
    let mut cuts = vec![0];
    while *cuts.last().unwrap() < pcm.len() {
        let at = *cuts.last().unwrap();
        cuts.push(quiet_cut(pcm, at + piece).max(at + 1));
    }
    cuts.windows(2).map(|w| (w[0], w[1])).collect()
}

/// GPU-first recognising (standing rule): OpenGL compute forward when a
/// compute context opens; else several CPU cores. Force CPU with `TIEPHOID_STT_CPU=1`.
/// `lm`: the word list, when there is one. Returns (words, used_gpu).
pub fn transcribe_with_device(model: &Model, lm: Option<&Lm>, pcm: &[f32], cancel: &AtomicBool, progress: &dyn Fn(f64)) -> (Vec<Word>, bool) {
    if std::env::var_os("TIEPHOID_STT_CPU").is_none() {
        if let Ok(mut gpu) = super::speech_gpu::GpuTrainer::new(model) {
            return (transcribe_with_gpu(&mut gpu, lm, pcm, cancel, progress), true);
        }
    }
    (transcribe_with_cpu(model, lm, pcm, cancel, progress), false)
}

fn transcribe_with_gpu(gpu: &mut super::speech_gpu::GpuTrainer, lm: Option<&Lm>, pcm: &[f32], cancel: &AtomicBool, progress: &dyn Fn(f64)) -> Vec<Word> {
    let pieces = transcribe_pieces(pcm);
    let mut out = Vec::new();
    let mut done = 0usize;
    for (i, &(a, b)) in pieces.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let piece_pcm = stt_preprocess(&pcm[a..b]);
        let (f, t) = features(&piece_pcm);
        let words = if t <= 10 {
            Vec::new()
        } else {
            let (logits, to) = gpu.infer(&f, t);
            words_from_logits(&logits, to, lm)
        };
        let off = a as f64 / RATE as f64;
        for w in words {
            out.push(Word { start: w.start + off, end: w.end + off, text: w.text, doubt: w.doubt });
        }
        done += b - a;
        progress(done as f64 / pcm.len().max(1) as f64);
        let _ = i;
    }
    out
}

/// CPU path: pieces recognised on several cores at once.
fn transcribe_with_cpu(model: &Model, lm: Option<&Lm>, pcm: &[f32], cancel: &AtomicBool, progress: &dyn Fn(f64)) -> Vec<Word> {
    let pieces = transcribe_pieces(pcm);
    // A core is left for playback and drawing.
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1)).clamp(1, 8).min(pieces.len().max(1));
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut got: Vec<Option<Vec<Word>>> = vec![None; pieces.len()];
    std::thread::scope(|sc| {
        let (tx, rx) = std::sync::mpsc::channel::<(usize, Vec<Word>)>();
        for _ in 0..threads {
            let (tx, next, pieces) = (tx.clone(), &next, &pieces);
            sc.spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= pieces.len() || cancel.load(Ordering::Relaxed) {
                    break;
                }
                let (a, b) = pieces[i];
                if tx.send((i, transcribe_piece(model, lm, &pcm[a..b]))).is_err() {
                    break;
                }
            });
        }
        drop(tx);
        let mut done = 0;
        for (i, words) in rx {
            done += pieces[i].1 - pieces[i].0;
            got[i] = Some(words);
            progress(done as f64 / pcm.len().max(1) as f64);
        }
    });
    let mut out = Vec::new();
    for (i, words) in got.into_iter().enumerate() {
        // Cancelled: only the pieces up to the first one not done.
        let Some(words) = words else { break };
        let off = pieces[i].0 as f64 / RATE as f64;
        out.extend(words.into_iter().map(|w| Word { start: w.start + off, end: w.end + off, ..w }));
    }
    out
}

/// 48 kHz stereo i16 (Tiephoid's mixer format) -> 16 kHz mono f32.
pub fn from_48k_stereo(s: &[i16]) -> Vec<f32> {
    let mono: Vec<f32> = s.as_chunks::<2>().0.iter().map(|c| (c[0] as f32 + c[1] as f32) / (2.0 * 32768.0)).collect();
    resample_16k(&mono, 48_000)
}

/// Mono audio resampled to 16 kHz through a windowed-sinc low-pass (cut-off
/// just under the new Nyquist), using a table of 512 fractional phases.
pub fn resample_16k(x: &[f32], rate: u32) -> Vec<f32> {
    if rate as usize == RATE || x.is_empty() {
        return x.to_vec();
    }
    let r = RATE as f64 / rate as f64; // output samples per input sample
    let scale = r.min(1.0);
    let fc = 0.5 * 0.94 * scale; // cycles per input sample
    let half = (16.0 / scale).ceil() as i64;
    let taps = (2 * half) as usize;
    const PH: usize = 512;
    let mut table = vec![0f32; (PH + 1) * taps];
    for ph in 0..=PH {
        let frac = ph as f64 / PH as f64;
        for k in 0..taps {
            let d = (k as i64 - half + 1) as f64 - frac; // input index minus centre
            let sinc = if d.abs() < 1e-9 { 2.0 * fc } else { (2.0 * std::f64::consts::PI * fc * d).sin() / (std::f64::consts::PI * d) };
            let w = 0.5 + 0.5 * (std::f64::consts::PI * d / half as f64).cos();
            table[ph * taps + k] = (sinc * if d.abs() <= half as f64 { w } else { 0.0 }) as f32;
        }
    }
    let n_out = (x.len() as f64 * r) as usize;
    let mut out = Vec::with_capacity(n_out);
    for i in 0..n_out {
        let c = i as f64 / r;
        let base = c.floor() as i64;
        let ph = ((c - base as f64) * PH as f64).round() as usize;
        let row = &table[ph * taps..(ph + 1) * taps];
        let first = base - half + 1;
        let mut acc = 0f32;
        if first >= 0 && first + taps as i64 <= x.len() as i64 {
            let xs = &x[first as usize..first as usize + taps];
            for k in 0..taps {
                acc += xs[k] * row[k];
            }
        } else {
            for (k, w) in row.iter().enumerate() {
                let n = first + k as i64;
                if n >= 0 && (n as usize) < x.len() {
                    acc += x[n as usize] * w;
                }
            }
        }
        out.push(acc);
    }
    out
}

/// 16 kHz mono samples of an audio file, or of audio stream `stream` of a video file.
pub fn load_16k(path: &Path, stream: Option<usize>) -> Result<Vec<f32>, String> {
    if let Some(st) = stream {
        let p = std::sync::atomic::AtomicU32::new(0);
        let pcm = super::audio::decode_stream(path, st, 48_000, &p, &AtomicBool::new(false)).map_err(|e| e.to_string())?;
        let mut buf = vec![0i16; pcm.frames() * 2];
        pcm.read(0, &mut buf);
        return Ok(from_48k_stereo(&buf));
    }
    let (rate, ch, s) = super::audiofile::decode(path, &|_| {}).map_err(|e| e.to_string())?;
    let ch = ch.max(1) as usize;
    let mono: Vec<f32> = s.chunks_exact(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect();
    Ok(resample_16k(&mono, rate))
}

// ---------------------------------------------------------------------------
// Training data: Common Voice style archives (.tar.gz with a CSV / TSV of
// transcripts and MP3 clips), read in place with our own gzip, tar and MP3 code.

/// Transcript text reduced to the alphabet: lower case, accents folded,
/// bracketed tags such as "[disfluency]" removed, punctuation dropped.
/// None for text with digits (their spoken form is unknown) or nothing left.
pub fn clean_text(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '[' | '(' | '{' | '<' => depth += 1,
            ']' | ')' | '}' | '>' => depth = (depth - 1).max(0),
            _ if depth > 0 => {}
            '0'..='9' => return None,
            '\'' | '\u{2019}' | '\u{2018}' | '`' => out.push('\''),
            '-' | '\u{2013}' | '\u{2014}' | '/' | '_' | ' ' | '\t' => out.push(' '),
            c => {
                for l in c.to_lowercase() {
                    let f = match l {
                        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
                        'ç' | 'č' => 'c',
                        'è' | 'é' | 'ê' | 'ë' | 'ē' => 'e',
                        'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
                        'ñ' | 'ń' => 'n',
                        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
                        'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
                        'ý' | 'ÿ' => 'y',
                        'š' => 's',
                        'ž' => 'z',
                        x => x,
                    };
                    if f.is_ascii_lowercase() {
                        out.push(f);
                    }
                }
            }
        }
    }
    let words: Vec<&str> = out.split(' ').map(|w| w.trim_matches('\'')).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        None
    } else {
        Some(words.join(" "))
    }
}

/// Rows of a CSV (quoted fields, "" escapes, newlines inside quotes) or TSV.
fn table_rows(text: &str, sep: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
        } else if c == '"' && field.is_empty() && sep == ',' {
            quoted = true;
        } else if c == sep {
            row.push(std::mem::take(&mut field));
        } else if c == '\n' {
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else if c != '\r' {
            field.push(c);
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

/// One training utterance: features stored as i16 (value x 1000).
pub struct Utt {
    pub feats: Vec<i16>,
    pub t: usize,
    pub labels: Vec<usize>,
    pub text: String,
    pub holdout: bool,
    /// From the user's own recordings (a `.tielist`), not a public set.
    pub own: bool,
}

impl Utt {
    pub fn features(&self) -> Vec<f32> {
        self.feats.iter().map(|v| *v as f32 / 1000.0).collect()
    }
}

fn base_name(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

type Texts = std::collections::HashMap<String, (String, bool)>;

/// Decode and featurise a batch of clips on every core.
fn featurise(work: Vec<(String, Vec<u8>)>, texts: &Texts, all: &mut Vec<Utt>) -> usize {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let per = work.len().div_ceil(threads).max(1);
    let got: Vec<Vec<Option<Utt>>> = std::thread::scope(|sc| {
        let hs: Vec<_> = work
            .chunks(per)
            .map(|ch| {
                sc.spawn(move || {
                    ch.iter()
                        .map(|(name, bytes)| {
                            let (text, holdout) = texts.get(name)?.clone();
                            let (rate, chn, s) = if name.ends_with(".flac") { super::flac::decode(bytes).ok()? } else { super::mp3::decode(bytes).ok()? };
                            let c = chn.max(1) as usize;
                            let mono: Vec<f32> = s.chunks_exact(c).map(|v| v.iter().sum::<f32>() / c as f32).collect();
                            let pcm = resample_16k(&mono, rate);
                            // Length gate on wall-clock audio; stretch happens next.
                            if pcm.len() > 16 * RATE || pcm.len() < RATE / 2 {
                                return None;
                            }
                            let pcm = stt_preprocess(&pcm);
                            let (f, t) = features(&pcm);
                            let labels = labels(&text);
                            if t / 2 < labels.len() + 4 {
                                return None;
                            }
                            let feats = f.iter().map(|v| (v * 1000.0).round().clamp(-32767.0, 32767.0) as i16).collect();
                            Some(Utt { feats, t, labels, text, holdout, own: false })
                        })
                        .collect()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_default()).collect()
    });
    let mut skipped = 0;
    for u in got.into_iter().flatten() {
        match u {
            Some(u) => all.push(u),
            None => skipped += 1,
        }
    }
    skipped
}

/// Read every archive: transcripts first (the CSV / TSV comes before the clips
/// in Common Voice archives), then each transcribed clip is decoded and turned
/// into features, many at a time.
pub fn load_corpus(archives: &[PathBuf], log: &dyn Fn(&str)) -> Vec<Utt> {
    let mut all: Vec<Utt> = Vec::new();
    for a in archives {
        if a.extension().map(|e| e == "tielist").unwrap_or(false) {
            load_list(a, &mut all, log);
            continue;
        }
        let Ok(f) = std::fs::File::open(a) else {
            log(&format!("cannot open {}", a.display()));
            continue;
        };
        let short = a.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        let mut texts = Texts::new();
        let mut pending: Vec<(String, Vec<u8>)> = Vec::new();
        let mut tar = Tar::new(|n: &str| [".csv", ".tsv", ".mp3", ".flac", ".txt"].iter().any(|e| n.ends_with(e)) && !n.contains("reported"));
        // Clips with a transcript in a .txt of the same name, in either order.
        let mut waiting: std::collections::HashMap<String, (String, Vec<u8>)> = std::collections::HashMap::new();
        let mut lone_text: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        let before = all.len();
        let mut skipped = 0usize;
        let r = super::inflate::gunzip(std::io::BufReader::new(f), &mut |piece| {
            tar.feed(piece, &mut |name, data| {
                if name.ends_with(".csv") || name.ends_with(".tsv") {
                    let text = String::from_utf8_lossy(&data);
                    let rows = table_rows(&text, if name.ends_with(".tsv") { '\t' } else { ',' });
                    let Some(head) = rows.first() else { return };
                    let col = |names: &[&str]| head.iter().position(|h| names.contains(&h.trim()));
                    let (Some(pc), Some(tc)) = (col(&["path", "audio_file"]), col(&["sentence", "transcription"])) else { return };
                    let sc = col(&["split"]);
                    let mut n = 0;
                    for row in rows.iter().skip(1) {
                        let (Some(p), Some(t)) = (row.get(pc), row.get(tc)) else { continue };
                        let Some(clean) = clean_text(t) else { continue };
                        let p = base_name(p).to_string();
                        let h = p.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
                        let holdout = match sc.and_then(|c| row.get(c)) {
                            Some(s) if !s.is_empty() => s == "test",
                            _ => h % 100 == 0,
                        };
                        texts.insert(p, (clean, holdout));
                        n += 1;
                    }
                    log(&format!("{short}: {n} transcripts in {}", base_name(name)));
                } else if name.ends_with(".txt") || name.ends_with(".flac") {
                    let base = base_name(name);
                    let stem = base.rsplit_once('.').map(|s| s.0).unwrap_or(base).to_string();
                    let holdout = stem.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32)) % 100 == 0;
                    let pair = if name.ends_with(".txt") {
                        match clean_text(&String::from_utf8_lossy(&data)) {
                            Some(t) => match waiting.remove(&stem) {
                                Some((n, d)) => Some((n, d, t)),
                                None => {
                                    lone_text.insert(stem.clone(), t);
                                    None
                                }
                            },
                            None => None,
                        }
                    } else {
                        match lone_text.remove(&stem) {
                            Some(t) => Some((base.to_string(), data, t)),
                            None => {
                                waiting.insert(stem.clone(), (base.to_string(), data));
                                None
                            }
                        }
                    };
                    if let Some((n, d, t)) = pair {
                        texts.insert(n.clone(), (t, holdout));
                        pending.push((n, d));
                        if pending.len() >= 480 {
                            skipped += featurise(std::mem::take(&mut pending), &texts, &mut all);
                        }
                    }
                } else if texts.contains_key(base_name(name)) {
                    pending.push((base_name(name).to_string(), data));
                    if pending.len() >= 480 {
                        skipped += featurise(std::mem::take(&mut pending), &texts, &mut all);
                        if (all.len() - before) % 4800 < 480 {
                            log(&format!("  {short}: {} clips ready", all.len() - before));
                        }
                    }
                }
            });
            true
        });
        skipped += featurise(pending, &texts, &mut all);
        if let Err(e) = r {
            log(&format!("{short}: stopped early: {e}"));
        }
        let secs: f64 = all[before..].iter().map(|u| u.t as f64 / 100.0).sum();
        log(&format!("{short}: {} clips, {:.1} hours ({skipped} skipped)", all.len() - before, secs / 3600.0));
    }
    all
}

/// A list of the user's own transcribed recordings, one clip per line:
/// `audio <TAB> stream (-1: audio file) <TAB> start s <TAB> end s <TAB> held out (0/1) <TAB> text`.
fn load_list(path: &Path, all: &mut Vec<Utt>, log: &dyn Fn(&str)) {
    let Ok(text) = std::fs::read_to_string(path) else {
        log(&format!("cannot read {}", path.display()));
        return;
    };
    let mut audio: std::collections::HashMap<(String, i64), Vec<f32>> = std::collections::HashMap::new();
    let (mut n, mut secs) = (0, 0.0);
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            continue;
        }
        let (Ok(st), Ok(a), Ok(b)) = (f[1].parse::<i64>(), f[2].parse::<f64>(), f[3].parse::<f64>()) else { continue };
        let Some(clean) = clean_text(f[5]) else { continue };
        let key = (f[0].to_string(), st);
        if !audio.contains_key(&key) {
            match load_16k(Path::new(f[0]), if st >= 0 { Some(st as usize) } else { None }) {
                Ok(p) => {
                    audio.insert(key.clone(), p);
                }
                Err(e) => {
                    log(&format!("{}: {e}", f[0]));
                    continue;
                }
            }
        }
        let pcm = &audio[&key];
        let (i0, i1) = (((a * RATE as f64) as usize).min(pcm.len()), ((b * RATE as f64) as usize).min(pcm.len()));
        // `.tielist` times are wall-clock on the source WAV; stretch after the cut.
        if i1 <= i0 || i1 - i0 > 16 * RATE || i1 - i0 < RATE / 2 {
            continue;
        }
        let pcm = stt_preprocess(&pcm[i0..i1]);
        let (feat, t) = features(&pcm);
        let labels = labels(&clean);
        if t / 2 < labels.len() + 4 {
            continue;
        }
        let feats = feat.iter().map(|v| (v * 1000.0).round().clamp(-32767.0, 32767.0) as i16).collect();
        all.push(Utt { feats, t, labels, text: clean, holdout: f[4] == "1", own: true });
        n += 1;
        secs += t as f64 / 100.0;
    }
    log(&format!("{}: {n} clips of your own recordings, {:.1} minutes", path.display(), secs / 60.0));
}

/// The training transcripts of these archives / lists (held-out ones left
/// out, by the same rules as `load_corpus`), cleaned: for building an `Lm`.
/// Common Voice archives are read only up to their transcript table.
pub fn corpus_texts(archives: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for a in archives {
        if a.extension().map(|e| e == "tielist").unwrap_or(false) {
            for line in std::fs::read_to_string(a).unwrap_or_default().lines() {
                let f: Vec<&str> = line.split('\t').collect();
                if f.len() >= 6 && f[4] != "1" {
                    out.extend(clean_text(f[5]));
                }
            }
            continue;
        }
        let Ok(file) = std::fs::File::open(a) else { continue };
        let mut tar = Tar::new(|n: &str| [".csv", ".tsv", ".txt"].iter().any(|e| n.ends_with(e)) && !n.contains("reported"));
        let mut tables = false;
        let mut audio_after_table = false;
        // A damaged archive gives the clips read before the damage.
        let _ = super::inflate::gunzip(std::io::BufReader::new(file), &mut |piece| {
            tar.feed(piece, &mut |name, data| {
                if name.ends_with(".txt") {
                    let base = base_name(name);
                    let stem = base.rsplit_once('.').map(|s| s.0).unwrap_or(base);
                    if stem.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32)) % 100 != 0 {
                        out.extend(clean_text(&String::from_utf8_lossy(&data)));
                    }
                    return;
                }
                let text = String::from_utf8_lossy(&data);
                let rows = table_rows(&text, if name.ends_with(".tsv") { '\t' } else { ',' });
                let Some(head) = rows.first() else { return };
                let col = |names: &[&str]| head.iter().position(|h| names.contains(&h.trim()));
                let (Some(pc), Some(tc)) = (col(&["path", "audio_file"]), col(&["sentence", "transcription"])) else { return };
                let sc = col(&["split"]);
                for row in rows.iter().skip(1) {
                    let (Some(p), Some(t)) = (row.get(pc), row.get(tc)) else { continue };
                    let p = base_name(p);
                    let h = p.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
                    let holdout = match sc.and_then(|c| row.get(c)) {
                        Some(s) if !s.is_empty() => s == "test",
                        _ => h % 100 == 0,
                    };
                    if !holdout {
                        out.extend(clean_text(t));
                    }
                }
                tables = true;
            });
            // Past the transcript table the rest is audio: stop reading.
            if tables {
                audio_after_table = true;
            }
            !audio_after_table
        });
    }
    out
}

/// Edit distance between two sequences.
pub fn edit_distance<T: PartialEq>(a: &[T], b: &[T]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// (character error rate, word error rate) of greedy decoding over `utts`.
pub fn error_rates(model: &Model, utts: &[&Utt]) -> (f64, f64) {
    error_rates_with(model, utts, None)
}

/// As `error_rates`, with word-aware beam decoding when `lm` is given.
pub fn error_rates_with(model: &Model, utts: &[&Utt], lm: Option<&Lm>) -> (f64, f64) {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let per = utts.len().div_ceil(threads).max(1);
    let parts: Vec<(usize, usize, usize, usize)> = std::thread::scope(|sc| {
        let hs: Vec<_> = utts
            .chunks(per)
            .map(|ch| {
                sc.spawn(move || {
                    let (mut ce, mut cn, mut we, mut wn) = (0, 0, 0, 0);
                    for u in ch {
                        let (lg, to, _) = model.forward(&u.features(), u.t);
                        let words = match lm {
                            Some(lm) => beam_decode(&lg, to, lm, 24),
                            None => greedy(&lg, to),
                        };
                        let got: Vec<String> = words.into_iter().map(|w| w.text).collect();
                        let want: Vec<&str> = u.text.split(' ').collect();
                        let gs = got.join(" ");
                        ce += edit_distance(gs.as_bytes(), u.text.as_bytes());
                        cn += u.text.len();
                        let gw: Vec<&str> = got.iter().map(|s| s.as_str()).collect();
                        we += edit_distance(&gw, &want);
                        wn += want.len();
                    }
                    (ce, cn, we, wn)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or((0, 0, 0, 0))).collect()
    });
    let s = parts.iter().fold((0, 0, 0, 0), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2, a.3 + b.3));
    (s.0 as f64 / s.1.max(1) as f64, s.2 as f64 / s.3.max(1) as f64)
}

/// Train-only stochastic augs (SpecAugment + optional CC0 noise mix). Never call
/// at decode — clean audio must stay the recognition domain (`stt_preprocess` only).
///
/// Noise: ~50% of clips get **CC0 synthetic** white-noise mix on log-mel at ~12 dB
/// SNR (same ratio as edit-bench `add_noise`; no third-party noise corpus). Disable
/// with `TIEPHOID_STT_NO_TRAIN_NOISE=1` for A/B WER gates. Matched `speed_090` stays
/// in `stt_preprocess`, not here.
pub fn augment(f: &mut [f32], t: usize, seed: &mut u64) {
    let mut rnd = |n: usize| -> usize {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed % n.max(1) as u64) as usize
    };
    for _ in 0..2 {
        let w = rnd(13);
        let m0 = rnd(MELS - w);
        for m in m0..m0 + w {
            f[m * t..(m + 1) * t].iter_mut().for_each(|v| *v = 0.0);
        }
    }
    for _ in 0..2 {
        let w = rnd((t / 10).min(40));
        let t0 = rnd(t.saturating_sub(w));
        for m in 0..MELS {
            f[m * t + t0..m * t + t0 + w].iter_mut().for_each(|v| *v = 0.0);
        }
    }
    if train_noise_enabled() && rnd(2) == 0 && t > 0 {
        train_noise(f, t, seed);
    }
}

fn train_noise_enabled() -> bool {
    std::env::var_os("TIEPHOID_STT_NO_TRAIN_NOISE").is_none()
}

/// CC0 synthetic white-noise mix on log-mel frames (~12 dB SNR vs feature RMS).
/// Train only — never call from `transcribe` / `error_rates`.
pub fn train_noise(f: &mut [f32], t: usize, seed: &mut u64) {
    let n = MELS * t;
    if n == 0 || f.len() < n {
        return;
    }
    let rms = (f[..n].iter().map(|v| v * v).sum::<f32>() / n as f32).sqrt().max(1e-6);
    let noise_rms = rms / 4.0; // ~12 dB
    let amp = noise_rms * 1.732;
    for v in &mut f[..n] {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        let n01 = ((*seed >> 11) as f32 / (1u64 << 53) as f32) * 2.0 - 1.0;
        *v += n01 * amp;
    }
}

/// One line for WER-gate before/after files (`--wer-gate` / `--eval-speech --out`).
/// Format: `tag\tCER%\tWER%\tnote` (tab-separated; CER/WER as percent ×100).
pub fn format_wer_gate_line(tag: &str, cer: f64, wer: f64, note: &str) -> String {
    format!("{tag}\t{:.2}\t{:.2}\t{note}", cer * 100.0, wer * 100.0)
}

/// Write a small WER-gate snapshot (before or after a train change). Creates parent dirs.
pub fn write_wer_gate_file(path: &Path, lines: &[String]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let mut body = String::from("# Tiephoid STT WER gate (CER% WER% are percent wrong)\n# tag\tCER%\tWER%\tnote\n");
    for line in lines {
        body.push_str(line);
        body.push('\n');
    }
    std::fs::write(path, body)
}

/// Adam optimiser state.
pub struct Adam {
    m: Vec<Conv>,
    v: Vec<Conv>,
    step: i32,
}

impl Adam {
    pub fn new(model: &Model) -> Adam {
        Adam { m: model.zero_like(), v: model.zero_like(), step: 0 }
    }
    pub fn update(&mut self, model: &mut Model, grads: &[Conv], lr: f32, scale: f32) {
        self.step += 1;
        let (b1, b2) = (0.9f32, 0.999f32);
        let (c1, c2) = (1.0 - b1.powi(self.step), 1.0 - b2.powi(self.step));
        // Gradient clipping by global norm (5).
        let norm: f32 = grads.iter().flat_map(|g| g.w.iter().chain(&g.b)).map(|v| (v * scale) * (v * scale)).sum::<f32>().sqrt();
        let clip = if norm > 5.0 { 5.0 / norm } else { 1.0 };
        for (li, l) in model.layers.iter_mut().enumerate() {
            let (ml, vl) = (&mut self.m[li], &mut self.v[li]);
            for (p, g, m, v) in [(&mut l.w, &grads[li].w, &mut ml.w, &mut vl.w), (&mut l.b, &grads[li].b, &mut ml.b, &mut vl.b)] {
                for i in 0..p.len() {
                    let gi = g[i] * scale * clip;
                    m[i] = b1 * m[i] + (1.0 - b1) * gi;
                    v[i] = b2 * v[i] + (1.0 - b2) * gi * gi;
                    p[i] -= lr * (m[i] / c1) / ((v[i] / c2).sqrt() + 1e-8);
                }
            }
        }
    }
}

/// One training step on a batch (in parallel): returns the mean loss.
pub fn train_batch(model: &mut Model, adam: &mut Adam, batch: &[(Vec<f32>, usize, Vec<usize>)], lr: f32) -> f32 {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(batch.len().max(1));
    let chunks: Vec<&[(Vec<f32>, usize, Vec<usize>)]> = batch.chunks(batch.len().div_ceil(threads)).collect();
    let m: &Model = model;
    let results: Vec<(Vec<Conv>, f32, usize)> = std::thread::scope(|sc| {
        let hs: Vec<_> = chunks
            .iter()
            .map(|ch| {
                sc.spawn(move || {
                    let mut g = m.zero_like();
                    let (mut loss, mut n) = (0f32, 0usize);
                    for (f, t, lab) in ch.iter() {
                        let (logits, to, cache) = m.forward(f, *t);
                        if let Some((l, dl)) = ctc(&logits, to, lab) {
                            m.backward(&cache, &dl, &mut g);
                            loss += l;
                            n += 1;
                        }
                    }
                    (g, loss, n)
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut total = model.zero_like();
    let (mut loss, mut n) = (0f32, 0usize);
    for (g, l, k) in results {
        for (a, b) in total.iter_mut().zip(&g) {
            a.w.iter_mut().zip(&b.w).for_each(|(x, y)| *x += y);
            a.b.iter_mut().zip(&b.b).for_each(|(x, y)| *x += y);
        }
        loss += l;
        n += k;
    }
    if n > 0 {
        adam.update(model, &total, lr, 1.0 / n as f32);
    }
    loss / n.max(1) as f32
}

#[cfg(test)]
mod unsure_tests {
    use super::*;

    /// A word the model is sure of stays; unsure ones in a row become one "(inaudible)".
    #[test]
    fn unsure_words_read_inaudible() {
        // Frames x classes, class-major: frames 0-4 sure ('a' strongly), frames 5-14 flat (unsure).
        let t = 15;
        let mut l = vec![0f32; VOCAB * t];
        for tt in 0..5 {
            l[t + tt] = 12.0;
        }
        let w = |a: f64, b: f64, s: &str| Word { start: a, end: b, text: s.into(), doubt: false };
        let words = vec![w(0.0, 0.1, "a"), w(0.1, 0.2, "xq"), w(0.2, 0.3, "zv")];
        assert!(word_confidence(&l, t, &words[0]) > 0.9);
        let out = mark_unsure(words, &l, t);
        assert_eq!(out.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), vec!["a", "(inaudible)"]);
        assert!((out[1].end - 0.3).abs() < 1e-9, "one marker over both");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients_match_finite_differences() {
        // A tiny network on random features; d(loss)/d(weight) both ways.
        let mut m = Model::new(6, 1);
        m.layers[0].cin = MELS;
        let t = 40;
        let mut seed = 7u64;
        let feats: Vec<f32> = (0..MELS * t)
            .map(|_| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
            })
            .collect();
        let lab = labels("ab");
        let loss = |m: &Model| {
            let (lg, to, _) = m.forward(&feats, t);
            ctc(&lg, to, &lab).unwrap().0
        };
        let (lg, to, cache) = m.forward(&feats, t);
        let (_, dl) = ctc(&lg, to, &lab).unwrap();
        let mut g = m.zero_like();
        m.backward(&cache, &dl, &mut g);
        for (li, wi) in [(0usize, 5usize), (1, 17), (2, 3)] {
            let eps = 1e-2;
            let mut p = m.clone();
            p.layers[li].w[wi] += eps;
            let mut q = m.clone();
            q.layers[li].w[wi] -= eps;
            let num = (loss(&p) - loss(&q)) / (2.0 * eps);
            let ana = g[li].w[wi];
            assert!((num - ana).abs() < 2e-2 + 0.05 * ana.abs(), "layer {li} w{wi}: numeric {num} analytic {ana}");
        }
    }

    #[test]
    fn learns_to_spell_one_utterance() {
        // Overfitting one "utterance" shows forward, CTC, backward and Adam agree.
        let t = 60;
        let feats: Vec<f32> = (0..MELS * t).map(|i| (((i % 37) as f32) * 0.37).sin()).collect();
        let mut m = Model::new(32, 1);
        let mut adam = Adam::new(&m);
        let batch = vec![(feats.clone(), t, labels("hi there"))];
        let first = train_batch(&mut m, &mut adam, &batch, 3e-3);
        let mut last = first;
        for _ in 0..300 {
            last = train_batch(&mut m, &mut adam, &batch, 3e-3);
        }
        assert!(last < first * 0.1, "loss {first} -> {last}");
        let (lg, to, _) = m.forward(&feats, t);
        let w: Vec<String> = greedy(&lg, to).into_iter().map(|w| w.text).collect();
        assert_eq!(w.join(" "), "hi there");
    }

    #[test]
    fn features_have_the_right_shape_and_saves_load() {
        let pcm: Vec<f32> = (0..RATE).map(|i| (i as f32 * 0.1).sin()).collect();
        let (f, t) = features(&pcm);
        assert_eq!(t, (RATE - WIN) / HOP + 1);
        assert_eq!(f.len(), MELS * t);
        let m = Model::new(8, 2);
        let p = std::env::temp_dir().join(format!("tie-speech-{}.tiem", std::process::id()));
        m.save(&p).unwrap();
        let back = Model::load(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!(back.params(), m.params());
        assert_eq!(back.layers[1].w[3], m.layers[1].w[3]);
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    /// Training speed: `cargo test --release bench_train -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn bench_train() {
        let c = std::env::var("TIE_C").ok().and_then(|v| v.parse().ok()).unwrap_or(192);
        let b = std::env::var("TIE_B").ok().and_then(|v| v.parse().ok()).unwrap_or(6);
        let mut model = Model::new(c, b);
        let mut adam = Adam::new(&model);
        let t = 500; // 5 s
        let nb = std::env::var("TIE_N").ok().and_then(|v| v.parse().ok()).unwrap_or(16usize);
        let batch: Vec<(Vec<f32>, usize, Vec<usize>)> = (0..nb).map(|i| ((0..MELS * t).map(|k| ((k * 7 + i) % 13) as f32 / 6.0 - 1.0).collect(), t, labels("the quick brown fox jumps over the lazy dog"))).collect();
        train_batch(&mut model, &mut adam, &batch, 1e-4);
        let t0 = std::time::Instant::now();
        for _ in 0..3 {
            train_batch(&mut model, &mut adam, &batch, 1e-4);
        }
        let per = t0.elapsed().as_secs_f64() / 3.0;
        eprintln!("C {c} B {b}: {} params, {:.2} s per batch of {nb} x 5 s = {:.0}x real time", model.params(), per, nb as f64 * 5.0 / per);
    }
}

// ---------------------------------------------------------------------------
// Word-aware decoding: a word list with unigram / bigram counts (built from
// training transcripts) and a CTC prefix beam search that scores whole words.

/// Word statistics for decoding.
#[derive(Default)]
pub struct Lm {
    ids: std::collections::HashMap<String, u32>,
    words: Vec<String>,
    uni: Vec<u32>,
    total: u64,
    bi: std::collections::HashMap<u64, u32>,
    /// Weight of the word score, and the bonus per word (against dropping words).
    pub alpha: f32,
    pub beta: f32,
}

impl Lm {
    /// Counts words and word pairs of `texts` (already cleaned); pairs seen once are dropped.
    pub fn build(texts: &[String]) -> Lm {
        let mut lm = Lm { alpha: 0.6, beta: 1.5, ..Default::default() };
        let mut bi: std::collections::HashMap<u64, u32> = std::collections::HashMap::new();
        for t in texts {
            let mut prev = u32::MAX;
            for w in t.split(' ').filter(|w| !w.is_empty()) {
                let id = lm.id_or_add(w);
                lm.uni[id as usize] += 1;
                lm.total += 1;
                if prev != u32::MAX {
                    *bi.entry(((prev as u64) << 32) | id as u64).or_insert(0) += 1;
                }
                prev = id;
            }
        }
        bi.retain(|_, c| *c >= 2);
        lm.bi = bi;
        lm
    }

    fn id_or_add(&mut self, w: &str) -> u32 {
        if let Some(&i) = self.ids.get(w) {
            return i;
        }
        let i = self.words.len() as u32;
        self.ids.insert(w.to_string(), i);
        self.words.push(w.to_string());
        self.uni.push(0);
        i
    }

    pub fn len(&self) -> usize {
        self.words.len()
    }

    /// ln P(word | prev): bigram interpolated with the unigram; unknown words get a small floor.
    pub fn score(&self, prev: Option<&str>, word: &str) -> f32 {
        let n = self.total.max(1) as f32;
        let v = self.words.len() as f32 + 1.0;
        let Some(&w) = self.ids.get(word) else {
            return (0.5 / (n + v)).ln() - 4.0;
        };
        let pu = (self.uni[w as usize] as f32 + 0.5) / (n + 0.5 * v);
        let pb = prev.and_then(|p| self.ids.get(p)).map(|&p| {
            let c = self.bi.get(&(((p as u64) << 32) | w as u64)).copied().unwrap_or(0) as f32;
            c / self.uni[p as usize].max(1) as f32
        });
        match pb {
            Some(b) => (0.6 * b + 0.4 * pu).ln(),
            None => pu.ln(),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.bytes())
    }

    fn bytes(&self) -> Vec<u8> {
        let mut b = b"TPLM1".to_vec();
        b.extend_from_slice(&(self.words.len() as u32).to_le_bytes());
        for (w, c) in self.words.iter().zip(&self.uni) {
            b.push(w.len().min(255) as u8);
            b.extend_from_slice(&w.as_bytes()[..w.len().min(255)]);
            b.extend_from_slice(&c.to_le_bytes());
        }
        b.extend_from_slice(&(self.bi.len() as u32).to_le_bytes());
        for (k, c) in &self.bi {
            b.extend_from_slice(&k.to_le_bytes());
            b.extend_from_slice(&c.to_le_bytes());
        }
        b
    }

    pub fn load(path: &Path) -> Result<Lm, String> {
        Lm::from_bytes(&std::fs::read(path).map_err(|e| e.to_string())?)
    }

    pub fn from_bytes(d: &[u8]) -> Result<Lm, String> {
        if d.get(..5) != Some(b"TPLM1") {
            return Err("not a Tiephoid word list".into());
        }
        let mut p = 5;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let s = d.get(p..p + n).ok_or("word list cut short")?;
            p += n;
            Ok(s)
        };
        let mut lm = Lm { alpha: 0.6, beta: 1.5, ..Default::default() };
        let n = u32::from_le_bytes(take(4)?.try_into().unwrap());
        for _ in 0..n {
            let l = take(1)?[0] as usize;
            let w = String::from_utf8_lossy(take(l)?).into_owned();
            let c = u32::from_le_bytes(take(4)?.try_into().unwrap());
            let id = lm.id_or_add(&w);
            lm.uni[id as usize] = c;
            lm.total += c as u64;
        }
        let nb = u32::from_le_bytes(take(4)?.try_into().unwrap());
        for _ in 0..nb {
            let k = u64::from_le_bytes(take(8)?.try_into().unwrap());
            let c = u32::from_le_bytes(take(4)?.try_into().unwrap());
            lm.bi.insert(k, c);
        }
        Ok(lm)
    }
}

fn log_add(a: f32, b: f32) -> f32 {
    if a == f32::NEG_INFINITY {
        return b;
    }
    if b == f32::NEG_INFINITY {
        return a;
    }
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    hi + (lo - hi).exp().ln_1p()
}

#[derive(Clone)]
struct Beam {
    pb: f32,  // ends in blank
    pnb: f32, // ends in a letter
    lm: f32,  // word scores so far
    text: Vec<u8>,
    /// (start frame, end frame) of each word.
    times: Vec<(usize, usize)>,
}

impl Beam {
    fn total(&self) -> f32 {
        log_add(self.pb, self.pnb) + self.lm
    }
    fn last_word(&self) -> (&str, Option<&str>) {
        let s = std::str::from_utf8(&self.text).unwrap_or("");
        let mut it = s.split(' ').filter(|w| !w.is_empty()).rev();
        let w = it.next().unwrap_or("");
        (w, it.next())
    }
}

/// CTC prefix beam search with word scores; words with times like `greedy`.
pub fn beam_decode(logits: &[f32], t: usize, lm: &Lm, width: usize) -> Vec<Word> {
    let lp = log_softmax(logits, t);
    let space = 1 + ALPHABET.iter().position(|c| *c == b' ').unwrap_or(0);
    let mut beams: Vec<Beam> = vec![Beam { pb: 0.0, pnb: f32::NEG_INFINITY, lm: 0.0, text: Vec::new(), times: Vec::new() }];
    let word_score = |b: &Beam| -> f32 {
        let (w, prev) = b.last_word();
        if w.is_empty() {
            0.0
        } else {
            lm.alpha * lm.score(prev, w) + lm.beta
        }
    };
    for tt in 0..t {
        let mut next: std::collections::HashMap<Vec<u8>, Beam> = std::collections::HashMap::new();
        let best_p = (0..VOCAB).map(|v| lp[v * t + tt]).fold(f32::NEG_INFINITY, f32::max);
        for b in &beams {
            let total = log_add(b.pb, b.pnb);
            let last = b.text.last().copied();
            for v in 0..VOCAB {
                let p = lp[v * t + tt];
                if p < best_p - 9.0 {
                    continue; // far less likely than the best symbol here
                }
                if v == 0 {
                    let e = next.entry(b.text.clone()).or_insert_with(|| Beam { pb: f32::NEG_INFINITY, pnb: f32::NEG_INFINITY, ..b.clone() });
                    e.pb = log_add(e.pb, total + p);
                    continue;
                }
                let c = ALPHABET[v - 1];
                if v == space && (b.text.is_empty() || last == Some(b' ')) {
                    // A space at the start or after a space changes nothing.
                    let e = next.entry(b.text.clone()).or_insert_with(|| Beam { pb: f32::NEG_INFINITY, pnb: f32::NEG_INFINITY, ..b.clone() });
                    e.pnb = log_add(e.pnb, total + p);
                    continue;
                }
                if Some(c) == last {
                    // The same letter again: collapsed unless a blank came between.
                    let e = next.entry(b.text.clone()).or_insert_with(|| Beam { pb: f32::NEG_INFINITY, pnb: f32::NEG_INFINITY, ..b.clone() });
                    e.pnb = log_add(e.pnb, b.pnb + p);
                    if let Some(w) = e.times.last_mut() {
                        if c != b' ' {
                            w.1 = tt;
                        }
                    }
                    if b.pb == f32::NEG_INFINITY {
                        continue;
                    }
                }
                let mut text = b.text.clone();
                text.push(c);
                let from = if Some(c) == last { b.pb } else { total };
                let e = next.entry(text.clone()).or_insert_with(|| {
                    let mut nb = Beam { pb: f32::NEG_INFINITY, pnb: f32::NEG_INFINITY, lm: b.lm, text: text.clone(), times: b.times.clone() };
                    if v == space {
                        nb.lm += word_score(b);
                    } else if last.is_none() || last == Some(b' ') {
                        nb.times.push((tt, tt));
                    } else if let Some(w) = nb.times.last_mut() {
                        w.1 = tt;
                    }
                    nb
                });
                e.pnb = log_add(e.pnb, from + p);
            }
        }
        let mut v: Vec<Beam> = next.into_values().collect();
        v.sort_by(|a, b| b.total().total_cmp(&a.total()));
        v.truncate(width);
        beams = v;
    }
    // The last word still needs its score.
    let best = beams
        .into_iter()
        .map(|b| {
            let end = if b.text.last() == Some(&b' ') { 0.0 } else { word_score(&b) };
            (b.total() + end, b)
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|x| x.1);
    let Some(b) = best else { return Vec::new() };
    let s = String::from_utf8_lossy(&b.text).into_owned();
    s.split(' ')
        .filter(|w| !w.is_empty())
        .zip(b.times.iter())
        .map(|(w, &(a, e))| Word { start: a as f64 * FRAME, end: (e + 1) as f64 * FRAME, text: w.to_string(), doubt: false })
        .collect()
}

/// The model named by TIEPHOID_SPEECH_MODEL. No model comes with the source, so
/// tests that need a real one skip themselves without it.
#[cfg(test)]
fn test_model() -> Option<Model> {
    let p = std::env::var_os("TIEPHOID_SPEECH_MODEL")?;
    Some(Model::load(Path::new(&p)).expect("TIEPHOID_SPEECH_MODEL is a speech model"))
}

#[cfg(test)]
mod half_tests {
    use super::*;

    /// The built-in word list loads; a word list file is read and set up for decoding;
    /// a damaged or missing one is refused.
    #[test]
    fn word_lists_load_or_are_refused() {
        let b = builtin_words().expect("built-in word list");
        assert!(b.len() > 1000 && b.alpha == 0.15);
        let dir = std::env::temp_dir().join(format!("tie-words-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("words.tielm");
        Lm::build(&["cut the clip".to_string(), "cut the sound".to_string()]).save(&p).unwrap();
        let l = load_words(&p).unwrap();
        assert_eq!((l.len(), l.alpha, l.beta), (4, 0.15, 1.5));
        assert!(l.score(Some("cut"), "the") > l.score(Some("cut"), "sound"));
        std::fs::write(&p, b"not a word list").unwrap();
        assert!(load_words(&p).is_err());
        assert!(load_words(&dir.join("none.tielm")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A one-file model keeps its word list and details through both ways of saving,
    /// and its own words come before a file beside it and the built-in list.
    #[test]
    fn a_model_carries_its_own_words() {
        let dir = std::env::temp_dir().join(format!("tie-pack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (w, p) = (dir.join("w.tielm"), dir.join("m.tiem"));
        Lm::build(&["zorblax hello".to_string()]).save(&w).unwrap();
        let mut m = Model::new(8, 2);
        // An older model: the file beside it, else the built-in list.
        assert_eq!(m.words(Some(&w)).unwrap().len(), 2);
        assert!(m.words(None).unwrap().len() > 1000);
        let info = vec![("name".to_string(), "Test\nkind=x".to_string()), ("kind".to_string(), "official".to_string())];
        m.pack = Some(std::sync::Arc::new(Pack::new(info, std::fs::read(&w).unwrap()).unwrap()));
        std::fs::remove_file(&w).unwrap();
        for half in [false, true] {
            if half { m.save_half(&p) } else { m.save(&p) }.unwrap();
            let back = Model::load(&p).unwrap();
            assert_eq!(back.pack, m.pack);
            assert_eq!(back.params(), m.params());
            assert_eq!(back.words(None).unwrap().len(), 2);
            assert_eq!(back.pack.as_ref().unwrap().get("kind"), Some("official"));
        }
        // Trained on, it is a personal model with the same words.
        let t = Model::load_to_train(&p).unwrap();
        assert_eq!(t.pack.as_ref().unwrap().get("kind"), Some("personal"));
        assert_eq!(t.words(None).unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Newer formats ask for an update; damaged files are refused, never a crash.
    #[test]
    fn newer_and_damaged_models_are_refused() {
        let dir = std::env::temp_dir().join(format!("tie-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("m.tiem");
        let mut m = Model::new(8, 2);
        m.save_half(&p).unwrap();
        let mut old = std::fs::read(&p).unwrap();
        assert!(Model::from_bytes(&old).is_ok());
        old[8] = b'4';
        assert_eq!(Model::from_bytes(&old).err().as_deref(), Some(NEEDS_UPDATE));
        m.pack = Some(std::sync::Arc::new(Pack::new(Vec::new(), Lm::build(&["a b".to_string()]).bytes()).unwrap()));
        m.save_half(&p).unwrap();
        let good = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        let mut newer = good.clone();
        newer[PACK_MAGIC.len()] = 2;
        assert_eq!(Model::from_bytes(&newer).err().as_deref(), Some(NEEDS_UPDATE));
        for n in 0..good.len().min(400) {
            assert!(Model::from_bytes(&good[..n]).is_err());
        }
        // Any byte of the headers broken: an error or a model that still runs.
        let feats = vec![0.1f32; MELS * 20];
        for i in 0..160 {
            for v in [0u8, 1, 0x7f, 0xff] {
                let mut d = good.clone();
                d[i] = v;
                if let Ok(m) = Model::from_bytes(&d) {
                    m.forward(&feats, 20);
                }
            }
        }
    }

    #[test]
    fn half_floats_round_trip_and_a_model_loads() {
        for v in [0.0f32, 1.0, -2.5, 0.333_333, 65504.0, 1e-5, -7.25e-3, 1e-9] {
            let back = f16_to_f32(f32_to_f16(v));
            assert!((back - v).abs() <= v.abs() * 1e-3 + 1e-7, "{v} -> {back}");
        }
        // A real model, when there is one on this PC.
        if let Some(m) = test_model() {
            assert!(m.params() > 0 && m.norm);
        }
    }
}

#[cfg(test)]
mod stt_prep_tests {
    use super::*;

    #[test]
    fn train_noise_changes_features_deterministically() {
        let t = 40;
        let mut a = vec![0.5f32; MELS * t];
        let mut b = a.clone();
        let mut s1 = 0x00C0_FFEE_u64;
        let mut s2 = 0x00C0_FFEE_u64;
        train_noise(&mut a, t, &mut s1);
        train_noise(&mut b, t, &mut s2);
        assert_eq!(a, b, "same seed → same noise");
        assert!(a.iter().zip(vec![0.5f32; MELS * t].iter()).any(|(x, y)| (x - y).abs() > 1e-4));
        std::env::set_var("TIEPHOID_STT_NO_TRAIN_NOISE", "1");
        assert!(!train_noise_enabled());
        std::env::remove_var("TIEPHOID_STT_NO_TRAIN_NOISE");
        assert!(train_noise_enabled());
    }

    #[test]
    fn speed_090_length_and_time_map() {
        let pcm: Vec<f32> = (0..RATE).map(|i| (i as f32 * 0.03).sin() * 0.25).collect();
        let out = stt_preprocess(&pcm);
        let ratio = out.len() as f64 / pcm.len() as f64;
        assert!((ratio - STT_SPEED_TO as f64 / STT_SPEED_FROM as f64).abs() < 0.02, "ratio {ratio}");
        assert!((stt_time_to_source(1.1) - 1.0).abs() < 0.02);
        // Round-trip length: stretch then map duration back ≈ source.
        let dur_out = out.len() as f64 / RATE as f64;
        assert!((stt_time_to_source(dur_out) - 1.0).abs() < 0.02);
    }

    #[test]
    fn edit_bench_speed_090_uses_same_ratio() {
        let pcm: Vec<f32> = (0..8000).map(|i| (i as f32 * 0.01).sin()).collect();
        let a = stt_preprocess(&pcm);
        let b = resample_linear(&pcm, 10, 11);
        assert_eq!(a, b);
    }
}

#[cfg(test)]
mod speed_tests {
    use super::*;

    fn noise(secs: usize, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..secs * RATE)
            .map(|i| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                let tone = ((i as f32 * 0.07).sin() * ((i / 4000) % 3) as f32) * 0.2;
                tone + ((s >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.05
            })
            .collect()
    }

    /// The lean recognising pass gives exactly the training pass's letters.
    #[test]
    fn recognising_pass_matches_the_training_pass() {
        let mut m = Model::new(32, 2);
        m.norm = true;
        let (f, t) = features(&noise(3, 7));
        let (a, ta, _) = m.forward(&f, t);
        let (b, tb) = m.infer(&f, t);
        assert_eq!((ta, &a), (tb, &b));
    }

    /// Pieces recognised side by side give the words of one after another.
    #[test]
    fn pieces_side_by_side_give_the_same_words() {
        let Some(m) = super::test_model() else { return };
        let pcm = noise(75, 3);
        let together = transcribe_with_device(&m, None, &pcm, &AtomicBool::new(false), &|_| {}).0;
        let mut alone = Vec::new();
        let mut at = 0;
        while at < pcm.len() {
            let end = quiet_cut(&pcm, at + 30 * RATE).max(at + 1);
            let off = at as f64 / RATE as f64;
            alone.extend(transcribe_piece(&m, None, &pcm[at..end]).into_iter().map(|w| (w.text, w.start + off)));
            at = end;
        }
        let together: Vec<(String, f64)> = together.into_iter().map(|w| (w.text, w.start)).collect();
        assert_eq!(together, alone);
    }
}
