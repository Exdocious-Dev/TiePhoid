// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Whisper speech recognition, Tiephoid's own engine (no outside code): reads
//! a Whisper model file in the ggml layout (one file: sizes, the mel filters,
//! the token list, then every weight; f32 / f16 or 4, 5 and 8 bit blocks),
//! makes the 80 or 128-band log-mel picture of the sound, runs the encoder and
//! the decoder (pre-norm transformer layers), and decodes with timestamps the
//! way Whisper's paper and model card describe (30 s windows, timestamp pairs,
//! fallback to warmer sampling when the text repeats or is unsure).
//!
//! The model files are OpenAI's Whisper weights (MIT: large-v3-turbo; Apache
//! 2.0: base / small; ggml copies: MIT), downloaded by the user; their notices
//! are shown where they are offered. This file is the CPU path (the reference
//! and the fallback); `whisper_gpu.rs` runs the same maths on the GPU.

use super::speech::Word;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub const RATE: usize = 16_000;
const NFFT: usize = 400;
const HOP: usize = 160;
/// Mel frames in a 30 s window (10 ms each), and encoder positions (20 ms).
const FRAMES: usize = 3000;
/// Seconds per timestamp token step.
const TS_STEP: f64 = 0.02;
/// Most text tokens sampled in one window (Whisper: half the text context).
const MAX_TOKENS: usize = 224;

/// Whisper's languages in token order (code, name); the language token is
/// start-of-transcript + 1 + the index. v3 models add Cantonese (100th).
pub const LANGS: &[(&str, &str)] = &[
    ("en", "English"), ("zh", "Chinese"), ("de", "German"), ("es", "Spanish"), ("ru", "Russian"), ("ko", "Korean"),
    ("fr", "French"), ("ja", "Japanese"), ("pt", "Portuguese"), ("tr", "Turkish"), ("pl", "Polish"), ("ca", "Catalan"),
    ("nl", "Dutch"), ("ar", "Arabic"), ("sv", "Swedish"), ("it", "Italian"), ("id", "Indonesian"), ("hi", "Hindi"),
    ("fi", "Finnish"), ("vi", "Vietnamese"), ("he", "Hebrew"), ("uk", "Ukrainian"), ("el", "Greek"), ("ms", "Malay"),
    ("cs", "Czech"), ("ro", "Romanian"), ("da", "Danish"), ("hu", "Hungarian"), ("ta", "Tamil"), ("no", "Norwegian"),
    ("th", "Thai"), ("ur", "Urdu"), ("hr", "Croatian"), ("bg", "Bulgarian"), ("lt", "Lithuanian"), ("la", "Latin"),
    ("mi", "Maori"), ("ml", "Malayalam"), ("cy", "Welsh"), ("sk", "Slovak"), ("te", "Telugu"), ("fa", "Persian"),
    ("lv", "Latvian"), ("bn", "Bengali"), ("sr", "Serbian"), ("az", "Azerbaijani"), ("sl", "Slovenian"), ("kn", "Kannada"),
    ("et", "Estonian"), ("mk", "Macedonian"), ("br", "Breton"), ("eu", "Basque"), ("is", "Icelandic"), ("hy", "Armenian"),
    ("ne", "Nepali"), ("mn", "Mongolian"), ("bs", "Bosnian"), ("kk", "Kazakh"), ("sq", "Albanian"), ("sw", "Swahili"),
    ("gl", "Galician"), ("mr", "Marathi"), ("pa", "Punjabi"), ("si", "Sinhala"), ("km", "Khmer"), ("sn", "Shona"),
    ("yo", "Yoruba"), ("so", "Somali"), ("af", "Afrikaans"), ("oc", "Occitan"), ("ka", "Georgian"), ("be", "Belarusian"),
    ("tg", "Tajik"), ("sd", "Sindhi"), ("gu", "Gujarati"), ("am", "Amharic"), ("yi", "Yiddish"), ("lo", "Lao"),
    ("uz", "Uzbek"), ("fo", "Faroese"), ("ht", "Haitian Creole"), ("ps", "Pashto"), ("tk", "Turkmen"), ("nn", "Nynorsk"),
    ("mt", "Maltese"), ("sa", "Sanskrit"), ("lb", "Luxembourgish"), ("my", "Myanmar"), ("bo", "Tibetan"), ("tl", "Tagalog"),
    ("mg", "Malagasy"), ("as", "Assamese"), ("tt", "Tatar"), ("haw", "Hawaiian"), ("ln", "Lingala"), ("ha", "Hausa"),
    ("ba", "Bashkir"), ("jw", "Javanese"), ("su", "Sundanese"), ("yue", "Cantonese"),
];

// ---------------------------------------------------------------------------
// Weights

/// How a weight matrix is stored (ggml type numbers in brackets).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    F32,  // 0
    F16,  // 1
    Q4_0, // 2: f16 scale, 32 x 4 bit
    Q4_1, // 3: f16 scale + min, 32 x 4 bit
    Q5_0, // 6: f16 scale, 32 high bits, 32 x 4 bit
    Q5_1, // 7: f16 scale + min, 32 high bits, 32 x 4 bit
    Q8_0, // 8: f16 scale, 32 x i8
}

impl Kind {
    fn from(t: i32) -> Option<Kind> {
        Some(match t {
            0 => Kind::F32,
            1 => Kind::F16,
            2 => Kind::Q4_0,
            3 => Kind::Q4_1,
            6 => Kind::Q5_0,
            7 => Kind::Q5_1,
            8 => Kind::Q8_0,
            _ => return None,
        })
    }
    /// (values per block, bytes per block).
    pub fn block(self) -> (usize, usize) {
        match self {
            Kind::F32 => (1, 4),
            Kind::F16 => (1, 2),
            Kind::Q4_0 => (32, 18),
            Kind::Q4_1 => (32, 20),
            Kind::Q5_0 => (32, 22),
            Kind::Q5_1 => (32, 24),
            Kind::Q8_0 => (32, 34),
        }
    }
    /// The type number shaders and files use.
    pub fn code(self) -> i32 {
        match self {
            Kind::F32 => 0,
            Kind::F16 => 1,
            Kind::Q4_0 => 2,
            Kind::Q4_1 => 3,
            Kind::Q5_0 => 6,
            Kind::Q5_1 => 7,
            Kind::Q8_0 => 8,
        }
    }
}

fn h2f(b: &[u8]) -> f32 {
    super::speech::f16_to_f32(u16::from_le_bytes([b[0], b[1]]))
}

/// A matrix `rows x cols` (a row = one output's weights), kept as stored.
pub struct Mat {
    pub kind: Kind,
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<u8>,
}

impl Mat {
    pub fn row_bytes(&self) -> usize {
        let (n, b) = self.kind.block();
        self.cols / n * b
    }

    /// Row `r` as f32 into `out` (`cols` long).
    pub fn row(&self, r: usize, out: &mut [f32]) {
        let rb = self.row_bytes();
        let src = &self.data[r * rb..(r + 1) * rb];
        dequant(self.kind, src, out);
    }
}

/// Values of stored blocks into f32 (ggml's block layouts).
pub fn dequant(kind: Kind, src: &[u8], out: &mut [f32]) {
    match kind {
        Kind::F32 => {
            for (o, c) in out.iter_mut().zip(src.as_chunks::<4>().0) {
                *o = f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
            }
        }
        Kind::F16 => {
            for (o, c) in out.iter_mut().zip(src.as_chunks::<2>().0) {
                *o = h2f(c);
            }
        }
        Kind::Q4_0 | Kind::Q4_1 => {
            let bb = if kind == Kind::Q4_0 { 18 } else { 20 };
            for (o, b) in out.as_chunks_mut::<32>().0.iter_mut().zip(src.chunks_exact(bb)) {
                let d = h2f(&b[0..2]);
                let (m, qs, off) = if kind == Kind::Q4_0 { (0.0, &b[2..18], -8.0) } else { (h2f(&b[2..4]), &b[4..20], 0.0) };
                for j in 0..16 {
                    o[j] = ((qs[j] & 15) as f32 + off) * d + m;
                    o[j + 16] = ((qs[j] >> 4) as f32 + off) * d + m;
                }
            }
        }
        Kind::Q5_0 | Kind::Q5_1 => {
            let bb = if kind == Kind::Q5_0 { 22 } else { 24 };
            for (o, b) in out.as_chunks_mut::<32>().0.iter_mut().zip(src.chunks_exact(bb)) {
                let d = h2f(&b[0..2]);
                let (m, at, off) = if kind == Kind::Q5_0 { (0.0, 2, -16.0) } else { (h2f(&b[2..4]), 4, 0.0) };
                let qh = u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
                let qs = &b[at + 4..at + 20];
                for j in 0..16 {
                    let h0 = ((qh >> j) << 4) & 0x10;
                    let h1 = (qh >> (j + 12)) & 0x10;
                    o[j] = (((qs[j] & 15) as u32 | h0) as f32 + off) * d + m;
                    o[j + 16] = (((qs[j] >> 4) as u32 | h1) as f32 + off) * d + m;
                }
            }
        }
        Kind::Q8_0 => {
            for (o, b) in out.as_chunks_mut::<32>().0.iter_mut().zip(src.as_chunks::<34>().0) {
                let d = h2f(&b[0..2]);
                for j in 0..32 {
                    o[j] = b[2 + j] as i8 as f32 * d;
                }
            }
        }
    }
}

pub struct Layer {
    pub attn_ln: (Vec<f32>, Vec<f32>),
    pub q: (Mat, Vec<f32>),
    pub k: Mat,
    pub v: (Mat, Vec<f32>),
    pub o: (Mat, Vec<f32>),
    /// Decoder only: cross-attention to the encoder's output.
    pub cross: Option<Cross>,
    pub mlp_ln: (Vec<f32>, Vec<f32>),
    pub fc1: (Mat, Vec<f32>),
    pub fc2: (Mat, Vec<f32>),
}

pub struct Cross {
    pub ln: (Vec<f32>, Vec<f32>),
    pub q: (Mat, Vec<f32>),
    pub k: Mat,
    pub v: (Mat, Vec<f32>),
    pub o: (Mat, Vec<f32>),
}

/// Token numbers of the special tokens (they move with the model's vocabulary).
#[derive(Clone, Copy, Debug)]
pub struct Specials {
    pub eot: u32,
    pub sot: u32,
    pub transcribe: u32,
    pub nospeech: u32,
    pub ts_begin: u32,
    pub languages: usize,
}

pub struct Model {
    pub n_vocab: usize,
    pub n_mels: usize,
    pub d: usize,
    pub heads: usize,
    pub text_ctx: usize,
    pub multilingual: bool,
    pub sp: Specials,
    /// Mel filters `[n_mels][201]` (from the file).
    pub filters: Vec<f32>,
    /// Token text (bytes; special tokens past the end).
    pub vocab: Vec<Vec<u8>>,
    pub conv1: (Mat, Vec<f32>),
    pub conv2: (Mat, Vec<f32>),
    pub enc_pos: Vec<f32>,
    pub enc: Vec<Layer>,
    pub enc_ln: (Vec<f32>, Vec<f32>),
    pub dec_pos: Vec<f32>,
    pub tok: Mat,
    pub dec: Vec<Layer>,
    pub dec_ln: (Vec<f32>, Vec<f32>),
    /// Text tokens never sampled (symbols Whisper leaves out, "♪", "[" ...).
    pub suppress: Vec<u32>,
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.at.checked_add(n).and_then(|e| self.b.get(self.at..e)).ok_or("the model file ends too soon")?;
        self.at += n;
        Ok(s)
    }
    fn i32(&mut self) -> Result<i32, String> {
        let s = self.bytes(4)?;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
}

/// The file's weights by name, taken out one by one.
struct Tensors<'a>(std::collections::HashMap<String, (Kind, Vec<usize>, &'a [u8])>);

impl<'a> Tensors<'a> {
    fn take(&mut self, name: &str) -> Result<(Kind, Vec<usize>, &'a [u8]), String> {
        self.0.remove(name).ok_or_else(|| format!("the model has no {name}"))
    }
    fn floats(&mut self, name: &str) -> Result<Vec<f32>, String> {
        let (kind, dims, data) = self.take(name)?;
        let mut v = vec![0f32; dims.iter().product()];
        dequant(kind, data, &mut v);
        Ok(v)
    }
    /// ggml dims: [0] the fastest (inputs), the rest outputs.
    fn mat(&mut self, name: &str) -> Result<Mat, String> {
        let (kind, dims, data) = self.take(name)?;
        let rows = dims[1..].iter().product::<usize>().max(1);
        Ok(Mat { kind, rows, cols: dims[0], data: data.to_vec() })
    }
    /// Conv weights [out][in][3]: a matrix out x (in * 3).
    fn conv(&mut self, name: &str) -> Result<Mat, String> {
        let (kind, dims, data) = self.take(name)?;
        let (k, i, o) = (dims[0], dims.get(1).copied().unwrap_or(1), dims.get(2).copied().unwrap_or(1));
        Ok(Mat { kind, rows: o, cols: i * k, data: data.to_vec() })
    }
    fn lin(&mut self, name: &str) -> Result<(Mat, Vec<f32>), String> {
        Ok((self.mat(&format!("{name}.weight"))?, self.floats(&format!("{name}.bias"))?))
    }
    fn ln(&mut self, name: &str) -> Result<(Vec<f32>, Vec<f32>), String> {
        Ok((self.floats(&format!("{name}.weight"))?, self.floats(&format!("{name}.bias"))?))
    }
    fn layer(&mut self, pre: &str, cross: bool) -> Result<Layer, String> {
        let p = |n: &str| format!("{pre}.{n}");
        let cross = if cross {
            Some(Cross { ln: self.ln(&p("cross_attn_ln"))?, q: self.lin(&p("cross_attn.query"))?, k: self.mat(&p("cross_attn.key.weight"))?, v: self.lin(&p("cross_attn.value"))?, o: self.lin(&p("cross_attn.out"))? })
        } else {
            None
        };
        Ok(Layer {
            attn_ln: self.ln(&p("attn_ln"))?,
            q: self.lin(&p("attn.query"))?,
            k: self.mat(&p("attn.key.weight"))?,
            v: self.lin(&p("attn.value"))?,
            o: self.lin(&p("attn.out"))?,
            cross,
            mlp_ln: self.ln(&p("mlp_ln"))?,
            fc1: self.lin(&p("mlp.0"))?,
            fc2: self.lin(&p("mlp.2"))?,
        })
    }
}

/// Whether `path` is a Whisper model file (ggml) Tiephoid can run: its width
/// (384 tiny .. 1280 large) and whether it knows many languages.
pub fn probe(path: &Path) -> Result<(usize, bool), String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut h = [0u8; 48];
    f.read_exact(&mut h).map_err(|_| "not a Whisper model file".to_string())?;
    let v = |i: usize| u32::from_le_bytes([h[i * 4], h[i * 4 + 1], h[i * 4 + 2], h[i * 4 + 3]]) as usize;
    if v(0) != 0x6767_6d6c || v(2) != 1500 || !(v(10) == 80 || v(10) == 128) {
        return Err("not a Whisper model file (ggml)".into());
    }
    Ok((v(3), v(1) >= 51865))
}

impl Model {
    pub fn load(path: &Path) -> Result<Model, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Model::parse(&bytes)
    }

    pub fn parse(bytes: &[u8]) -> Result<Model, String> {
        let mut r = Reader { b: bytes, at: 0 };
        if r.i32()? as u32 != 0x6767_6d6c {
            return Err("not a Whisper model file (ggml)".into());
        }
        let mut hp = [0usize; 11];
        for h in hp.iter_mut() {
            *h = r.i32()?.max(0) as usize;
        }
        let [n_vocab, audio_ctx, d, heads, enc_layers, text_ctx, text_d, text_heads, dec_layers, n_mels, _ftype] = hp;
        if audio_ctx != 1500 || d != text_d || heads != text_heads || d == 0 || heads == 0 || d % heads != 0 || !(n_mels == 80 || n_mels == 128) {
            return Err("this Whisper model's sizes are not supported".into());
        }
        let (fm, ff) = (r.i32()? as usize, r.i32()? as usize);
        if fm != n_mels || ff != NFFT / 2 + 1 {
            return Err("the model's mel filters are not the expected size".into());
        }
        let filters: Vec<f32> = r.bytes(fm * ff * 4)?.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let nw = r.i32()?.max(0) as usize;
        let mut vocab = Vec::with_capacity(nw.min(1 << 17));
        for _ in 0..nw {
            let l = r.i32()?.max(0) as usize;
            vocab.push(r.bytes(l)?.to_vec());
        }
        let mut tensors: std::collections::HashMap<String, (Kind, Vec<usize>, &[u8])> = std::collections::HashMap::new();
        while r.at < bytes.len() {
            let nd = r.i32()?;
            if !(1..=4).contains(&nd) {
                return Err("the model file is damaged".into());
            }
            let nl = r.i32()?.max(0) as usize;
            let kind = Kind::from(r.i32()?).ok_or("a weight type in the model is not supported")?;
            let mut dims = Vec::with_capacity(nd as usize);
            for _ in 0..nd {
                dims.push(r.i32()?.max(0) as usize);
            }
            let name = String::from_utf8_lossy(r.bytes(nl)?).into_owned();
            let count = dims.iter().try_fold(1usize, |a, &b| a.checked_mul(b)).ok_or("the model file is damaged")?;
            let (per, bb) = kind.block();
            if count == 0 || dims[0] % per != 0 {
                return Err(format!("weight {name} doesn't fill its blocks"));
            }
            let data = r.bytes((count / per).checked_mul(bb).ok_or("the model file is damaged")?)?;
            tensors.insert(name, (kind, dims, data));
        }
        let mut ts = Tensors(tensors);
        let enc: Vec<Layer> = (0..enc_layers).map(|i| ts.layer(&format!("encoder.blocks.{i}"), false)).collect::<Result<_, _>>()?;
        let dec: Vec<Layer> = (0..dec_layers).map(|i| ts.layer(&format!("decoder.blocks.{i}"), true)).collect::<Result<_, _>>()?;
        let conv1 = (ts.conv("encoder.conv1.weight")?, ts.floats("encoder.conv1.bias")?);
        let conv2 = (ts.conv("encoder.conv2.weight")?, ts.floats("encoder.conv2.bias")?);
        let enc_pos = ts.floats("encoder.positional_embedding")?;
        let enc_ln = ts.ln("encoder.ln_post")?;
        let dec_pos = ts.floats("decoder.positional_embedding")?;
        let tok = ts.mat("decoder.token_embedding.weight")?;
        let dec_ln = ts.ln("decoder.ln")?;
        let lin = |l: &(Mat, Vec<f32>), rows: usize, cols: usize| l.0.rows == rows && l.0.cols == cols && l.1.len() == rows;
        let norm = |l: &(Vec<f32>, Vec<f32>)| l.0.len() == d && l.1.len() == d;
        let layer_ok = |l: &Layer| {
            let f = l.fc1.0.rows;
            let own = norm(&l.attn_ln) && norm(&l.mlp_ln) && lin(&l.q, d, d) && lin(&l.v, d, d) && lin(&l.o, d, d) && l.k.rows == d && l.k.cols == d && lin(&l.fc1, f, d) && lin(&l.fc2, d, f);
            own && l.cross.as_ref().is_none_or(|c| norm(&c.ln) && lin(&c.q, d, d) && lin(&c.v, d, d) && lin(&c.o, d, d) && c.k.rows == d && c.k.cols == d)
        };
        let sizes = lin(&conv1, d, n_mels * 3) && lin(&conv2, d, d * 3) && enc_pos.len() == 1500 * d && dec_pos.len() >= text_ctx * d && tok.rows == n_vocab && tok.cols == d && norm(&enc_ln) && norm(&dec_ln);
        // (448 tokens of text, and room for every special token and timestamp.)
        if !sizes || text_ctx != 448 || !(51864..=51866).contains(&n_vocab) || enc.is_empty() || dec.is_empty() || !enc.iter().chain(&dec).all(layer_ok) {
            return Err("the model's weights don't match its sizes".into());
        }
        let multilingual = n_vocab >= 51865;
        let eot = if multilingual { 50257 } else { 50256 };
        let languages = n_vocab.saturating_sub(51765 + multilingual as usize);
        let sot = eot + 1;
        let translate = sot + 1 + languages as u32;
        let sp = Specials { eot, sot, transcribe: translate + 1, nospeech: translate + 4, ts_begin: translate + 6, languages };
        let mut m = Model { n_vocab, n_mels, d, heads, text_ctx, multilingual, sp, filters, vocab, conv1, conv2, enc_pos, enc, enc_ln, dec_pos, tok, dec, dec_ln, suppress: Vec::new() };
        m.suppress = m.symbol_tokens();
        Ok(m)
    }

    /// Tokens that are only symbols Whisper never writes (its "non-speech"
    /// list: brackets, music notes, quote marks ...); a lone "-" or "'" stays.
    fn symbol_tokens(&self) -> Vec<u32> {
        const SYMS: &str = "\"#()*+/:;<=>@[\\]^_`{|}~「」『』♩♪♫♬♭♮♯";
        let mut out = Vec::new();
        for (i, w) in self.vocab.iter().enumerate() {
            let Ok(s) = std::str::from_utf8(w) else { continue };
            let t = s.trim_start_matches(' ');
            if t.is_empty() {
                continue;
            }
            let all_syms = t.chars().all(|c| SYMS.contains(c));
            let dashes = ["--", "---", "-(", "-["].contains(&t);
            if all_syms || dashes {
                out.push(i as u32);
            }
        }
        out
    }

    /// The decoder layers whose cross-attention lines words up with the sound
    /// (the upper half: where the heads that follow the speech sit).
    pub fn align_layers(&self) -> std::ops::Range<usize> {
        self.dec.len() / 2..self.dec.len()
    }

    /// The token for a language code ("en"), if this model has it.
    pub fn lang_token(&self, code: &str) -> Option<u32> {
        let i = LANGS.iter().position(|l| l.0 == code)?;
        (i < self.sp.languages && self.multilingual).then(|| self.sp.sot + 1 + i as u32)
    }

    /// The text of tokens (special tokens left out).
    pub fn text(&self, toks: &[u32]) -> String {
        let mut b = Vec::new();
        for &t in toks {
            if let Some(w) = self.vocab.get(t as usize).filter(|_| t < self.sp.eot) {
                b.extend_from_slice(w);
            }
        }
        String::from_utf8_lossy(&b).into_owned()
    }
}

// ---------------------------------------------------------------------------
// Maths (CPU)

/// Threads for the CPU path (a core left for playback and drawing).
fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1)).clamp(1, 16)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot4_avx(x: &[f32], w: &[f32], k: usize, out: &mut [f32; 4]) {
    // SAFETY: the caller checked AVX2 + FMA; every load stays inside x (k
    // long) and the four rows of w (4 * k long), stepping 8 at a time below k.
    use std::arch::x86_64::*;
    let (mut a0, mut a1, mut a2, mut a3) = (_mm256_setzero_ps(), _mm256_setzero_ps(), _mm256_setzero_ps(), _mm256_setzero_ps());
    let n8 = k / 8 * 8;
    let (xp, wp) = (x.as_ptr(), w.as_ptr());
    let mut i = 0;
    while i < n8 {
        let xv = _mm256_loadu_ps(xp.add(i));
        a0 = _mm256_fmadd_ps(xv, _mm256_loadu_ps(wp.add(i)), a0);
        a1 = _mm256_fmadd_ps(xv, _mm256_loadu_ps(wp.add(k + i)), a1);
        a2 = _mm256_fmadd_ps(xv, _mm256_loadu_ps(wp.add(2 * k + i)), a2);
        a3 = _mm256_fmadd_ps(xv, _mm256_loadu_ps(wp.add(3 * k + i)), a3);
        i += 8;
    }
    let mut s = [[0f32; 8]; 4];
    _mm256_storeu_ps(s[0].as_mut_ptr(), a0);
    _mm256_storeu_ps(s[1].as_mut_ptr(), a1);
    _mm256_storeu_ps(s[2].as_mut_ptr(), a2);
    _mm256_storeu_ps(s[3].as_mut_ptr(), a3);
    for r in 0..4 {
        let mut t: f32 = s[r].iter().sum();
        for j in n8..k {
            t += x[j] * w[r * k + j];
        }
        out[r] = t;
    }
}

/// Four dot products of `x` with four rows of `w` (each `k` long).
fn dot4(x: &[f32], w: &[f32], k: usize, out: &mut [f32; 4]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: the features were checked just above.
        unsafe { dot4_avx(x, w, k, out) };
        return;
    }
    for r in 0..4 {
        let row = &w[r * k..(r + 1) * k];
        let mut acc = [0f32; 8];
        let mut j = 0;
        while j + 8 <= k {
            for l in 0..8 {
                acc[l] += x[j + l] * row[j + l];
            }
            j += 8;
        }
        let mut t: f32 = acc.iter().sum();
        while j < k {
            t += x[j] * row[j];
            j += 1;
        }
        out[r] = t;
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 8];
    let n8 = a.len() / 8 * 8;
    for j in (0..n8).step_by(8) {
        for l in 0..8 {
            acc[l] += a[j + l] * b[j + l];
        }
    }
    let mut t: f32 = acc.iter().sum();
    for j in n8..a.len() {
        t += a[j] * b[j];
    }
    t
}

/// `y[n][rows] = x[n][cols] . W^T (+ bias)`, W's rows unpacked a few at a time.
pub fn matmul(x: &[f32], n: usize, w: &Mat, bias: Option<&[f32]>) -> Vec<f32> {
    let (k, m) = (w.cols, w.rows);
    debug_assert!(x.len() >= n * k);
    let mut y = vec![0f32; n * m];
    // Blocks of 16 rows per job; the result written by row block.
    const RB: usize = 16;
    let blocks = m.div_ceil(RB);
    let nt = threads().min(blocks).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let yp = SendPtr(y.as_mut_ptr());
    std::thread::scope(|sc| {
        for _ in 0..nt {
            let next = &next;
            let yp = &yp;
            sc.spawn(move || {
                let mut wb = vec![0f32; RB * k];
                loop {
                    let b = next.fetch_add(1, Ordering::Relaxed);
                    if b >= blocks {
                        break;
                    }
                    let r0 = b * RB;
                    let rn = RB.min(m - r0);
                    for r in 0..rn {
                        w.row(r0 + r, &mut wb[r * k..(r + 1) * k]);
                    }
                    for r in rn..RB {
                        wb[r * k..(r + 1) * k].fill(0.0);
                    }
                    let mut o = [0f32; 4];
                    for i in 0..n {
                        let xi = &x[i * k..(i + 1) * k];
                        for r in (0..RB).step_by(4) {
                            if r >= rn {
                                break;
                            }
                            dot4(xi, &wb[r * k..(r + 4) * k], k, &mut o);
                            for q in 0..4.min(rn - r) {
                                let row = r0 + r + q;
                                let v = o[q] + bias.map_or(0.0, |b| b[row]);
                                // SAFETY: each row block (r0..r0 + rn) is written by
                                // exactly one job, and i * m + row < n * m.
                                unsafe { *yp.0.add(i * m + row) = v };
                            }
                        }
                    }
                }
            });
        }
    });
    y
}

struct SendPtr(*mut f32);
// SAFETY: the pointer is only written at disjoint places by the jobs of one
// `std::thread::scope` (see `matmul`), which ends before the Vec is used again.
unsafe impl Sync for SendPtr {}
unsafe impl Send for SendPtr {}

fn layer_norm(x: &mut [f32], d: usize, ln: &(Vec<f32>, Vec<f32>)) {
    for row in x.chunks_exact_mut(d) {
        let mean = row.iter().sum::<f32>() / d as f32;
        let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / d as f32;
        let r = 1.0 / (var + 1e-5).sqrt();
        for (j, v) in row.iter_mut().enumerate() {
            *v = (*v - mean) * r * ln.0[j] + ln.1[j];
        }
    }
}

/// erf to within 1.5e-7 (Abramowitz & Stegun 7.1.26, in f64).
fn erf(x: f32) -> f32 {
    let x = x as f64;
    let s = x.signum();
    let a = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * a);
    let y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * (-a * a).exp();
    (s * y) as f32
}

/// GELU as Whisper uses it (the exact, erf form).
pub fn gelu(v: f32) -> f32 {
    0.5 * v * (1.0 + erf(v * std::f32::consts::FRAC_1_SQRT_2))
}

/// Softmax attention: `q [nq][d]`, `k / v [nk][d]`, heads split along d;
/// `causal` hides keys after each query (offset: the query's own position).
fn attention(q: &[f32], nq: usize, k: &[f32], v: &[f32], nk: usize, d: usize, heads: usize, causal_from: Option<usize>) -> Vec<f32> {
    let dh = d / heads;
    let scale = 1.0 / (dh as f32).sqrt();
    let mut out = vec![0f32; nq * d];
    let op = SendPtr(out.as_mut_ptr());
    let jobs = heads * nq.div_ceil(64);
    let nt = threads().min(jobs).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|sc| {
        for _ in 0..nt {
            let (next, op) = (&next, &op);
            sc.spawn(move || {
                let mut kh = vec![0f32; nk * dh];
                let mut vh = vec![0f32; nk * dh];
                let mut s = vec![0f32; nk];
                let mut last_head = usize::MAX;
                loop {
                    let j = next.fetch_add(1, Ordering::Relaxed);
                    if j >= jobs {
                        break;
                    }
                    let (h, qb) = (j % heads, j / heads);
                    if h != last_head {
                        for t in 0..nk {
                            kh[t * dh..(t + 1) * dh].copy_from_slice(&k[t * d + h * dh..t * d + (h + 1) * dh]);
                            vh[t * dh..(t + 1) * dh].copy_from_slice(&v[t * d + h * dh..t * d + (h + 1) * dh]);
                        }
                        last_head = h;
                    }
                    for i in qb * 64..(qb * 64 + 64).min(nq) {
                        let qi = &q[i * d + h * dh..i * d + (h + 1) * dh];
                        let lim = causal_from.map_or(nk, |o| (o + i + 1).min(nk));
                        let mut mx = f32::NEG_INFINITY;
                        for t in 0..lim {
                            s[t] = dot(qi, &kh[t * dh..(t + 1) * dh]) * scale;
                            mx = mx.max(s[t]);
                        }
                        let mut sum = 0.0;
                        for t in 0..lim {
                            s[t] = (s[t] - mx).exp();
                            sum += s[t];
                        }
                        let mut acc = vec![0f32; dh];
                        for t in 0..lim {
                            let p = s[t] / sum;
                            for (a, vv) in acc.iter_mut().zip(&vh[t * dh..(t + 1) * dh]) {
                                *a += p * vv;
                            }
                        }
                        for (c, a) in acc.iter().enumerate() {
                            // SAFETY: each (query, head) slot is written by one job only.
                            unsafe { *op.0.add(i * d + h * dh + c) = *a };
                        }
                    }
                }
            });
        }
    });
    out
}

// ---------------------------------------------------------------------------
// Sound -> log-mel

/// The log-mel picture of 16 kHz mono sound, `[n_mels][frames]`, with Whisper's
/// scaling (log10, floored 8 below the loudest, then (x + 4) / 4). 30 s of
/// silence are added at the end so the last window is whole.
pub fn log_mel(model: &Model, pcm: &[f32]) -> (Vec<f32>, usize) {
    let mut a = pcm.to_vec();
    a.extend(std::iter::repeat_n(0.0, 30 * RATE));
    // Centred frames: the sound reflected 200 samples at each end.
    let pad = NFFT / 2;
    let n = a.len();
    let mut p = Vec::with_capacity(n + 2 * pad);
    for i in (1..=pad).rev() {
        p.push(a[i.min(n - 1)]);
    }
    p.extend_from_slice(&a);
    for i in 0..pad {
        p.push(a[n.saturating_sub(2 + i)]);
    }
    let frames = n / HOP; // (1 + n / HOP) frames, the last one dropped as Whisper does
    let bins = NFFT / 2 + 1;
    let win: Vec<f32> = (0..NFFT).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / NFFT as f64).cos()) as f32).collect();
    let (cs, sn): (Vec<f32>, Vec<f32>) = (0..bins * NFFT)
        .map(|j| {
            let (k, i) = (j / NFFT, j % NFFT);
            let ang = 2.0 * std::f64::consts::PI * ((k * i) % NFFT) as f64 / NFFT as f64;
            (ang.cos() as f32, -ang.sin() as f32)
        })
        .unzip();
    let nm = model.n_mels;
    let mut mel = vec![0f32; nm * frames];
    let mp = SendPtr(mel.as_mut_ptr());
    let nt = threads();
    let per = frames.div_ceil(nt).max(1);
    std::thread::scope(|sc| {
        for t0 in (0..frames).step_by(per) {
            let (p, win, cs, sn, mp) = (&p, &win, &cs, &sn, &mp);
            sc.spawn(move || {
                let mut fr = vec![0f32; NFFT];
                let mut pow = vec![0f32; bins];
                for t in t0..(t0 + per).min(frames) {
                    for i in 0..NFFT {
                        fr[i] = p[t * HOP + i] * win[i];
                    }
                    for k in 0..bins {
                        let re = dot(&fr, &cs[k * NFFT..(k + 1) * NFFT]);
                        let im = dot(&fr, &sn[k * NFFT..(k + 1) * NFFT]);
                        pow[k] = re * re + im * im;
                    }
                    for m in 0..nm {
                        let v = dot(&model.filters[m * bins..(m + 1) * bins], &pow);
                        // SAFETY: each frame column is written by one thread only.
                        unsafe { *mp.0.add(m * frames + t) = v.max(1e-10).log10() };
                    }
                }
            });
        }
    });
    let mx = mel.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    for v in mel.iter_mut() {
        *v = (v.max(mx - 8.0) + 4.0) / 4.0;
    }
    (mel, frames)
}

// ---------------------------------------------------------------------------
// Encoder / decoder (CPU)

/// One mel window (`[n_mels][3000]` taken from `mel` at frame `from`) through
/// the encoder: `[1500][d]`.
pub fn encode(m: &Model, mel: &[f32], frames: usize, from: usize) -> Vec<f32> {
    let nm = m.n_mels;
    let d = m.d;
    let at = |c: usize, t: isize| -> f32 {
        if t < 0 || t as usize >= FRAMES || from + t as usize >= frames {
            0.0
        } else {
            mel[c * frames + from + t as usize]
        }
    };
    // conv1 (k 3, pad 1) as a matrix product: x[t][c * 3 + j] = mel[c][t + j - 1].
    let mut x = vec![0f32; FRAMES * nm * 3];
    for t in 0..FRAMES {
        for c in 0..nm {
            for j in 0..3 {
                x[t * nm * 3 + c * 3 + j] = at(c, t as isize + j as isize - 1);
            }
        }
    }
    let mut h = matmul(&x, FRAMES, &m.conv1.0, Some(&m.conv1.1));
    h.iter_mut().for_each(|v| *v = gelu(*v));
    // conv2 (k 3, stride 2, pad 1): x[t][c * 3 + j] = h[2t + j - 1][c].
    let mut x = vec![0f32; 1500 * d * 3];
    for t in 0..1500 {
        for j in 0..3 {
            let s = 2 * t as isize + j as isize - 1;
            if s < 0 || s as usize >= FRAMES {
                continue;
            }
            let src = &h[s as usize * d..(s as usize + 1) * d];
            for c in 0..d {
                x[t * d * 3 + c * 3 + j] = src[c];
            }
        }
    }
    let mut x = matmul(&x, 1500, &m.conv2.0, Some(&m.conv2.1));
    for (i, v) in x.iter_mut().enumerate() {
        *v = gelu(*v) + m.enc_pos[i];
    }
    for l in &m.enc {
        block(m, l, &mut x, 1500, None, None, None);
    }
    layer_norm(&mut x, d, &m.enc_ln);
    x
}

/// A layer's self-attention + (decoder) cross-attention + MLP on `x [n][d]`.
/// `cache`: the decoder's keys / values so far (appended to); `cross`: the
/// encoder output's keys / values for this layer.
fn block(m: &Model, l: &Layer, x: &mut [f32], n: usize, cache: Option<(&mut Vec<f32>, &mut Vec<f32>)>, cross: Option<(&[f32], &[f32])>, grab: Option<&mut Vec<f32>>) {
    let d = m.d;
    let mut h = x.to_vec();
    layer_norm(&mut h, d, &l.attn_ln);
    let q = matmul(&h, n, &l.q.0, Some(&l.q.1));
    let k = matmul(&h, n, &l.k, None);
    let v = matmul(&h, n, &l.v.0, Some(&l.v.1));
    let a = match cache {
        Some((kc, vc)) => {
            let past = kc.len() / d;
            kc.extend_from_slice(&k);
            vc.extend_from_slice(&v);
            attention(&q, n, kc, vc, past + n, d, m.heads, Some(past))
        }
        None => attention(&q, n, &k, &v, n, d, m.heads, None),
    };
    let o = matmul(&a, n, &l.o.0, Some(&l.o.1));
    for (xv, ov) in x.iter_mut().zip(&o) {
        *xv += ov;
    }
    if let (Some(c), Some((ck, cv))) = (&l.cross, cross) {
        let mut h = x.to_vec();
        layer_norm(&mut h, d, &c.ln);
        let q = matmul(&h, n, &c.q.0, Some(&c.q.1));
        let a = attention(&q, n, ck, cv, ck.len() / d, d, m.heads, None);
        if let Some(g) = grab {
            g.clear();
            g.extend_from_slice(&q);
        }
        let o = matmul(&a, n, &c.o.0, Some(&c.o.1));
        for (xv, ov) in x.iter_mut().zip(&o) {
            *xv += ov;
        }
    }
    let mut h = x.to_vec();
    layer_norm(&mut h, d, &l.mlp_ln);
    let mut f = matmul(&h, n, &l.fc1.0, Some(&l.fc1.1));
    f.iter_mut().for_each(|v| *v = gelu(*v));
    let o = matmul(&f, n, &l.fc2.0, Some(&l.fc2.1));
    for (xv, ov) in x.iter_mut().zip(&o) {
        *xv += ov;
    }
}

/// What runs the networks: the CPU here, the GPU in `whisper_gpu.rs`.
pub trait Engine {
    /// A new window: the encoder on it, the decoder's caches emptied.
    fn begin(&mut self, mel: &[f32], frames: usize, from: usize);
    /// Feed tokens (positions continue from the last call); the logits after the last one.
    fn step(&mut self, toks: &[u32]) -> Vec<f32>;
    /// Back to just after the first `keep` tokens of this window (for a retry).
    fn rewind(&mut self, keep: usize);
    /// Where in the sound the decoder looked while reading each of the first
    /// `n` tokens of this window: `[n][1500]` (the alignment layers' cross-
    /// attention, heads averaged). Empty: not known (words get shared-out times).
    fn attention_rows(&mut self, _n: usize) -> Vec<f32> {
        Vec::new()
    }
    /// False once its answers can't be trusted (the graphics card ran out of
    /// memory or its driver reset): the sound is done again on the CPU.
    fn healthy(&self) -> bool {
        true
    }
}

/// The cross-attention weights of queries `q [n][d]` on keys `ck [1500][d]`,
/// every head, added into `acc [n][1500]`.
fn add_cross_weights(q: &[f32], n: usize, ck: &[f32], d: usize, heads: usize, acc: &mut [f32]) {
    let dh = d / heads;
    let scale = 1.0 / (dh as f32).sqrt();
    let nk = ck.len() / d;
    let mut s = vec![0f32; nk];
    for i in 0..n {
        for h in 0..heads {
            let qi = &q[i * d + h * dh..i * d + (h + 1) * dh];
            let mut mx = f32::NEG_INFINITY;
            for t in 0..nk {
                s[t] = dot(qi, &ck[t * d + h * dh..t * d + (h + 1) * dh]) * scale;
                mx = mx.max(s[t]);
            }
            let mut sum = 0.0;
            for v in s.iter_mut() {
                *v = (*v - mx).exp();
                sum += *v;
            }
            for (a, v) in acc[i * nk..(i + 1) * nk].iter_mut().zip(&s) {
                *a += v / sum;
            }
        }
    }
}

pub struct Cpu<'a> {
    m: &'a Model,
    cross: Vec<(Vec<f32>, Vec<f32>)>,
    cache: Vec<(Vec<f32>, Vec<f32>)>,
    /// attention_rows, per position.
    rows: Vec<Vec<f32>>,
}

impl<'a> Cpu<'a> {
    pub fn new(m: &'a Model) -> Cpu<'a> {
        Cpu { m, cross: Vec::new(), cache: Vec::new(), rows: Vec::new() }
    }
}

impl Engine for Cpu<'_> {
    fn begin(&mut self, mel: &[f32], frames: usize, from: usize) {
        let m = self.m;
        let e = encode(m, mel, frames, from);
        self.cross = m.dec.iter().map(|l| {
            let c = l.cross.as_ref().expect("decoder layers have cross-attention");
            (matmul(&e, 1500, &c.k, None), matmul(&e, 1500, &c.v.0, Some(&c.v.1)))
        }).collect();
        self.cache = m.dec.iter().map(|_| (Vec::new(), Vec::new())).collect();
        self.rows.clear();
    }

    fn step(&mut self, toks: &[u32]) -> Vec<f32> {
        let m = self.m;
        let d = m.d;
        let past = self.cache.first().map_or(0, |c| c.0.len() / d);
        let n = toks.len();
        let mut x = vec![0f32; n * d];
        let mut row = vec![0f32; d];
        for (i, &t) in toks.iter().enumerate() {
            m.tok.row(t as usize, &mut row);
            let pos = (past + i).min(m.text_ctx - 1);
            for c in 0..d {
                x[i * d + c] = row[c] + m.dec_pos[pos * d + c];
            }
        }
        let sel = m.align_layers();
        let mut acc = vec![0f32; n * 1500];
        let mut q = Vec::new();
        for (li, l) in m.dec.iter().enumerate() {
            let (kc, vc) = &mut self.cache[li];
            let (ck, cv) = &self.cross[li];
            let on = sel.contains(&li);
            block(m, l, &mut x, n, Some((kc, vc)), Some((ck, cv)), if on { Some(&mut q) } else { None });
            if on {
                add_cross_weights(&q, n, ck, d, m.heads, &mut acc);
            }
        }
        let k = (sel.len() * m.heads).max(1) as f32;
        self.rows.truncate(past);
        for i in 0..n {
            self.rows.push(acc[i * 1500..(i + 1) * 1500].iter().map(|v| v / k).collect());
        }
        let mut last = x[(n - 1) * d..n * d].to_vec();
        layer_norm(&mut last, d, &m.dec_ln);
        matmul(&last, 1, &m.tok, None)
    }

    fn rewind(&mut self, keep: usize) {
        let d = self.m.d;
        for (k, v) in self.cache.iter_mut() {
            k.truncate(keep * d);
            v.truncate(keep * d);
        }
        self.rows.truncate(keep);
    }

    fn attention_rows(&mut self, n: usize) -> Vec<f32> {
        self.rows.iter().take(n).flatten().copied().collect()
    }
}

// ---------------------------------------------------------------------------
// Decoding

fn log_softmax(l: &[f32]) -> Vec<f32> {
    let mx = l.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let lse = l.iter().map(|v| (v - mx).exp()).sum::<f32>().ln() + mx;
    l.iter().map(|v| v - lse).collect()
}

/// Whisper's rules on the next token's logits: special tokens and symbols
/// out, timestamps in pairs and never going back, a timestamp first (at most
/// 1 s in), and a timestamp whenever all of them together beat every word.
fn apply_rules(m: &Model, logits: &mut [f32], sampled: &[u32]) {
    let sp = m.sp;
    let tb = sp.ts_begin as usize;
    let ninf = f32::NEG_INFINITY;
    let nl = logits.len();
    for t in sp.sot as usize..tb {
        logits[t] = ninf;
    }
    for &t in &m.suppress {
        logits[t as usize] = ninf;
    }
    let is_ts = |t: u32| t >= sp.ts_begin;
    let last_ts = sampled.last().is_some_and(|&t| is_ts(t));
    let pen_ts = sampled.len() < 2 || is_ts(sampled[sampled.len() - 2]);
    if last_ts {
        if pen_ts {
            logits[tb..].iter_mut().for_each(|v| *v = ninf);
        } else {
            logits[..sp.eot as usize].iter_mut().for_each(|v| *v = ninf);
        }
    }
    if let Some(&lt) = sampled.iter().rev().find(|&&t| is_ts(t)) {
        let upto = if last_ts && !pen_ts { lt } else { lt + 1 } as usize;
        logits[tb..upto.min(nl)].iter_mut().for_each(|v| *v = ninf);
    }
    if sampled.is_empty() {
        logits[..tb].iter_mut().for_each(|v| *v = ninf);
        // The first timestamp at most 1 s into the window.
        logits[(tb + 51).min(nl)..].iter_mut().for_each(|v| *v = ninf);
    }
    let lp = log_softmax(logits);
    let mx = lp[tb..].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let ts_lp = lp[tb..].iter().map(|v| (v - mx).exp()).sum::<f32>().ln() + mx;
    let text_max = lp[..tb].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    if ts_lp > text_max {
        logits[..tb].iter_mut().for_each(|v| *v = ninf);
    }
}

/// How well text squeezes (bytes / LZ77 cost): Whisper calls a window with a
/// ratio over 2.4 repeating itself and tries again warmer.
pub fn squeeze_ratio(s: &str) -> f64 {
    let b = s.as_bytes();
    if b.is_empty() {
        return 0.0;
    }
    let (mut i, mut cost) = (0usize, 0usize);
    while i < b.len() {
        let mut best = 0;
        for j in i.saturating_sub(4096)..i {
            let mut l = 0;
            while i + l < b.len() && b[j + l] == b[i + l] && l < 258 {
                l += 1;
            }
            best = best.max(l);
        }
        if best >= 3 {
            cost += 3;
            i += best;
        } else {
            cost += 1;
            i += 1;
        }
    }
    b.len() as f64 / cost as f64
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

struct Pass {
    toks: Vec<u32>,
    /// Each sampled token's probability.
    probs: Vec<f32>,
    avg_lp: f64,
    nospeech: f32,
}

fn decode_window(m: &Model, e: &mut dyn Engine, prompt: &[u32], temp: f32, rng: &mut Rng, cancel: &AtomicBool) -> Pass {
    e.rewind(0);
    // The prompt; the no-speech chance is read from the logits at start-of-transcript.
    let sot_at = prompt.iter().position(|&t| t == m.sp.sot).unwrap_or(0);
    let first = e.step(&prompt[..=sot_at]);
    let nospeech = {
        let lp = log_softmax(&first);
        lp[m.sp.nospeech as usize].exp()
    };
    let mut logits = if sot_at + 1 < prompt.len() { e.step(&prompt[sot_at + 1..]) } else { first };
    let mut toks = Vec::new();
    let mut probs = Vec::new();
    let mut sum_lp = 0.0f64;
    while toks.len() < MAX_TOKENS && !cancel.load(Ordering::Relaxed) && e.healthy() {
        apply_rules(m, &mut logits, &toks);
        let lp = log_softmax(&logits);
        let t = if temp <= 0.0 {
            lp.iter().enumerate().fold((0, f32::NEG_INFINITY), |b, (i, &v)| if v > b.1 { (i, v) } else { b }).0
        } else {
            let mx = lp.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
            let w: Vec<f64> = lp.iter().map(|&v| (((v - mx) / temp) as f64).exp()).collect();
            let mut r = rng.next() * w.iter().sum::<f64>();
            let mut pick = 0;
            for (i, wi) in w.iter().enumerate() {
                r -= wi;
                if r <= 0.0 {
                    pick = i;
                    break;
                }
            }
            pick
        } as u32;
        sum_lp += lp[t as usize] as f64;
        probs.push(lp[t as usize].exp());
        if t == m.sp.eot {
            break;
        }
        toks.push(t);
        if prompt.len() + toks.len() >= m.text_ctx {
            break;
        }
        logits = e.step(&[t]);
    }
    let avg_lp = sum_lp / (probs.len().max(1)) as f64;
    Pass { toks, probs, avg_lp, nospeech }
}

/// Which 10 ms frames of 16 kHz sound have anything in them, widened by
/// 0.3 s each way so word edges stay in: the rest is silence, skipped. Only
/// real silence: speech under a fan, a game or music must reach Whisper.
pub fn loud_frames(pcm: &[f32]) -> Vec<bool> {
    widen(&sound_frames(pcm))
}

/// Lines Whisper is known to make up when nobody speaks (it learnt from
/// subtitles).
fn often_made_up(text: &str) -> bool {
    let t: String = text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    matches!(t.as_str(), "you" | "bye" | "bye bye" | "thank you" | "thank you very much" | "thank you so much" | "thank you for watching" | "thank you so much for watching" | "thanks for watching" | "please subscribe" | "gracias" | "gracias por ver el video" | "merci" | "vielen dank" | "obrigado")
}

/// Whether a line is one of Whisper's inventions: on pure silence, or one of
/// its usual ones where the sound stays level (a fan, a hum). Anything else is
/// kept: a line too many is easier to delete than a missing one to notice.
fn made_up(text: &str, start: f64, end: f64, loud: &[bool], rise: &[bool]) -> bool {
    let a = ((start * 100.0) as usize).min(loud.len());
    let b = ((end * 100.0).ceil() as usize).max(a + 1).min(loud.len());
    if a >= b {
        return false;
    }
    let share = |v: &[bool]| v[a..b].iter().filter(|&&l| l).count() * 100 / (b - a);
    !loud[a..b].contains(&true) || (often_made_up(text) && share(rise) < 15)
}

fn widen(raw: &[bool]) -> Vec<bool> {
    const WIDEN: usize = 30;
    let n = raw.len();
    let mut out = vec![false; n];
    let mut last_loud: Option<usize> = None;
    for i in 0..n {
        if raw[i] {
            let from = last_loud.map_or(i.saturating_sub(WIDEN), |l| (l + 1).max(i.saturating_sub(WIDEN)));
            out[from..=i].iter_mut().for_each(|v| *v = true);
            last_loud = Some(i);
        } else if last_loud.is_some_and(|l| i - l <= WIDEN) {
            out[i] = true;
        }
    }
    out
}

/// Frames that stand out from the sound around them: speech comes and goes
/// (syllables, gaps), a fan or hum stays level. The level with the rumble
/// taken off (x[n] - 0.95 x[n-1]), 50 ms mean, at least 10 dB over the
/// quietest within 1.5 s either side.
fn rising_frames(pcm: &[f32]) -> Vec<bool> {
    let n = pcm.len() / HOP;
    let db: Vec<f32> = (0..n).map(|i| {
        let mut e = 0.0f32;
        for j in i * HOP..(i + 1) * HOP {
            let y = pcm[j] - 0.95 * if j > 0 { pcm[j - 1] } else { 0.0 };
            e += y * y;
        }
        10.0 * (e / HOP as f32 + 1e-12).log10()
    }).collect();
    let sm: Vec<f32> = (0..n).map(|i| {
        let (a, b) = (i.saturating_sub(2), (i + 3).min(n));
        // (Digital silence, as between joined clips, says nothing about the
        // level of what is around it.)
        let v: Vec<f32> = db[a..b].iter().copied().filter(|&v| v > NOTHING).collect();
        if v.is_empty() { f32::INFINITY } else { v.iter().sum::<f32>() / v.len() as f32 }
    }).collect();
    // The quietest within 150 frames: minima of 150-frame blocks, then of the blocks around.
    const R: usize = 150;
    let blocks: Vec<f32> = sm.chunks(R).map(|c| c.iter().cloned().fold(f32::INFINITY, f32::min)).collect();
    (0..n).map(|i| {
        let (b0, b1) = (i.saturating_sub(R) / R, ((i + R) / R).min(blocks.len().saturating_sub(1)));
        let low = blocks[b0..=b1].iter().cloned().fold(f32::INFINITY, f32::min);
        sm[i].is_finite() && sm[i] > low + 10.0
    }).collect()
}

/// Under this (dB) a frame is digital silence: no recording at all.
const NOTHING: f32 = -100.0;

fn frame_db(pcm: &[f32]) -> Vec<f32> {
    (0..pcm.len() / HOP).map(|i| {
        let fr = &pcm[i * HOP..(i + 1) * HOP];
        10.0 * (fr.iter().map(|v| v * v).sum::<f32>() / HOP as f32 + 1e-12).log10()
    }).collect()
}

/// Frames with sound against the speech around them: the level (50 ms
/// mean) within `drop` dB of the loudest in the second either side, and
/// above the recording's quiet. Finds pauses between words in a room's hum.
fn near_sound_frames(pcm: &[f32], drop: f32) -> Vec<bool> {
    let db = frame_db(pcm);
    let n = db.len();
    let glob = sound_frames(pcm);
    let sm: Vec<f32> = (0..n).map(|i| {
        let (a, b) = (i.saturating_sub(2), (i + 3).min(n));
        db[a..b].iter().sum::<f32>() / (b - a) as f32
    }).collect();
    (0..n).map(|i| {
        let peak = sm[i.saturating_sub(100)..(i + 101).min(n)].iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        glob[i] && sm[i] > peak - drop
    }).collect()
}

/// The 10 ms frames above the recording's quiet (not widened).
fn sound_frames(pcm: &[f32]) -> Vec<bool> {
    let db = frame_db(pcm);
    let n = db.len();
    if n == 0 {
        return Vec::new();
    }
    let mut sorted: Vec<f32> = db.iter().copied().filter(|&v| v > NOTHING).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    if sorted.is_empty() {
        return vec![false; n];
    }
    let floor = sorted[sorted.len() / 10];
    let top = sorted[sorted.len() * 99 / 100];
    if top < -70.0 {
        return vec![false; n];
    }
    if top - floor < 6.0 {
        return db.iter().map(|&v| v > NOTHING).collect();
    }
    // (At most -50 dB: where the quietest tenth is a fan or a game, that is
    // not silence, and speech may be hardly above it.)
    let thr = (floor + 6.0).max(top - 50.0).clamp(-70.0, -50.0);
    db.iter().map(|&v| v > thr).collect()
}

/// Words pulled in off quiet: a word with a pause of 0.25 s or more inside
/// ends where the pause starts (and the next word, if it starts soon after,
/// moves up to where the sound comes back); a word that starts or ends on
/// 0.15 s or more of quiet starts at the sound / ends where it stops. At
/// least 0.1 s is kept.
pub fn tighten(words: &mut [Word], pcm: &[f32]) {
    let snd = near_sound_frames(pcm, 20.0);
    let n = snd.len();
    if n == 0 || snd.iter().all(|&v| v) || snd.iter().all(|&v| !v) {
        return;
    }
    for i in 0..words.len() {
        let (a, b) = (((words[i].start * 100.0) as usize).min(n), ((words[i].end * 100.0).ceil() as usize).min(n));
        let Some(first) = (a..b).find(|&j| snd[j]) else { continue };
        // The first pause of 25 frames or more after some sound.
        let mut run = 0;
        let mut pause = None;
        for j in first..b {
            if snd[j] {
                if run >= 25 {
                    pause = Some((j - run, j));
                    break;
                }
                run = 0;
            } else {
                run += 1;
            }
        }
        if let Some((p0, p1)) = pause {
            if p0 as f64 / 100.0 - words[i].start >= 0.1 {
                words[i].end = p0 as f64 / 100.0;
                if let Some(nx) = words.get_mut(i + 1) {
                    let back = p1 as f64 / 100.0;
                    if nx.start > back && nx.start - back < 0.4 {
                        nx.start = back;
                    }
                }
            }
        }
    }
    // Edges: softer (a trailing "s" is well under a vowel).
    let snd = near_sound_frames(pcm, 30.0);
    for w in words.iter_mut() {
        let (a, b) = (((w.start * 100.0) as usize).min(n), ((w.end * 100.0).ceil() as usize).min(n));
        if b <= a + 10 {
            continue;
        }
        let Some(first) = (a..b).find(|&i| snd[i]) else { continue };
        let last = (a..b).rev().find(|&i| snd[i]).unwrap_or(first);
        let (mut s, mut e) = (w.start, w.end);
        if first - a >= 15 {
            s = first as f64 / 100.0;
        }
        if b - 1 - last >= 15 {
            e = (last + 1) as f64 / 100.0;
        }
        if e - s >= 0.1 {
            (w.start, w.end) = (s, e);
        }
    }
}

/// Lines the tokens of a window up with its encoder frames (20 ms each):
/// `m [k][f]` how strongly token i looked at frame j. Each frame is
/// standardised over the tokens, smoothed along time (median of 7), and the
/// cheapest path that never goes back (dynamic time warping) gives the
/// first frame of each token.
pub fn dtw_starts(m: &[f32], k: usize, f: usize) -> Vec<usize> {
    if k == 0 || f == 0 {
        return Vec::new();
    }
    let mut w = m[..k * f].to_vec();
    if k > 1 {
        for j in 0..f {
            let mean = (0..k).map(|i| w[i * f + j]).sum::<f32>() / k as f32;
            let var = (0..k).map(|i| (w[i * f + j] - mean).powi(2)).sum::<f32>() / k as f32;
            let sd = var.sqrt().max(1e-6);
            for i in 0..k {
                w[i * f + j] = (w[i * f + j] - mean) / sd;
            }
        }
    }
    // Median of 7 along time (edges reflected).
    let mut sm = vec![0f32; k * f];
    let mut win = [0f32; 7];
    for i in 0..k {
        let row = &w[i * f..(i + 1) * f];
        for j in 0..f {
            for (o, slot) in win.iter_mut().enumerate() {
                let mut x = j as isize + o as isize - 3;
                if x < 0 {
                    x = -x;
                }
                if x >= f as isize {
                    x = 2 * (f as isize - 1) - x;
                }
                *slot = row[x.clamp(0, f as isize - 1) as usize];
            }
            win.sort_by(|a, b| a.total_cmp(b));
            sm[i * f + j] = win[3];
        }
    }
    // Cost -sm; steps: diagonal, down (next token, same frame), right (next frame).
    let inf = f32::INFINITY;
    let mut dp = vec![inf; (k + 1) * (f + 1)];
    let mut tr = vec![0u8; (k + 1) * (f + 1)];
    let at = |i: usize, j: usize| i * (f + 1) + j;
    dp[0] = 0.0;
    for i in 1..=k {
        for j in 1..=f {
            let (c0, c1, c2) = (dp[at(i - 1, j - 1)], dp[at(i - 1, j)], dp[at(i, j - 1)]);
            let (best, t) = if c0 <= c1 && c0 <= c2 { (c0, 0) } else if c1 <= c2 { (c1, 1) } else { (c2, 2) };
            dp[at(i, j)] = best - sm[(i - 1) * f + j - 1];
            tr[at(i, j)] = t;
        }
    }
    let mut start = vec![0usize; k];
    let (mut i, mut j) = (k, f);
    while i > 0 && j > 0 {
        start[i - 1] = j - 1;
        match tr[at(i, j)] {
            0 => {
                i -= 1;
                j -= 1;
            }
            1 => i -= 1,
            _ => j -= 1,
        }
    }
    start
}

/// One line Whisper wrote, with its time (seconds from the start of the sound).
#[derive(Clone, Debug)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub toks: Vec<u32>,
    pub probs: Vec<f32>,
    /// Where each token starts (seconds), from the attention; empty: not known.
    pub times: Vec<f64>,
}

/// Recognise 16 kHz mono sound in `lang` ("en", ...; English-only models
/// ignore it). `progress` gets 0..1.
pub fn transcribe(m: &Model, e: &mut dyn Engine, pcm: &[f32], lang: &str, cancel: &AtomicBool, progress: &dyn Fn(f64)) -> Vec<Segment> {
    let (mel, frames_padded) = log_mel(m, pcm);
    let content = pcm.len() / HOP;
    let _ = frames_padded;
    let mut prompt = vec![m.sp.sot];
    if m.multilingual {
        prompt.push(m.lang_token(lang).unwrap_or(m.sp.sot + 1));
        prompt.push(m.sp.transcribe);
    }
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out: Vec<Segment> = Vec::new();
    let loud = loud_frames(pcm);
    let rise = widen(&rising_frames(pcm));
    let debug = std::env::var_os("TIEPHOID_WHISPER_DEBUG").is_some();
    let mut seek = 0usize;
    while seek < content && !cancel.load(Ordering::Relaxed) && e.healthy() {
        // Quiet ahead: on to the next sound (nothing left: done).
        match loud[seek.min(loud.len())..content.min(loud.len())].iter().position(|&l| l) {
            None => break,
            Some(p) if p >= 100 => seek += p,
            _ => {}
        }
        let size = FRAMES.min(content - seek);
        let offset = seek as f64 * HOP as f64 / RATE as f64;
        e.begin(&mel, frames_padded, seek);
        let mut pass = None;
        for temp in [0.0f32, 0.2, 0.4, 0.6, 0.8, 1.0] {
            let p = decode_window(m, e, &prompt, temp, &mut rng, cancel);
            let ratio = squeeze_ratio(&m.text(&p.toks));
            let good = ratio <= 2.4 && p.avg_lp >= -1.0;
            let silent = p.nospeech > 0.6 && p.avg_lp < -1.0;
            pass = Some(p);
            if good || silent || !e.healthy() {
                break;
            }
        }
        let p = pass.expect("one pass at least");
        if debug {
            eprintln!("window at {offset:.2} s ({size} frames): nospeech {:.2}, avg {:.2}, {:?}", p.nospeech, p.avg_lp, p.toks.iter().map(|&t| if t >= m.sp.ts_begin { format!("<{:.2}>", (t - m.sp.ts_begin) as f64 * TS_STEP) } else { m.text(&[t]) }).collect::<Vec<_>>());
        }
        if p.nospeech > 0.6 && p.avg_lp < -1.0 {
            seek += size;
            progress(seek as f64 / content.max(1) as f64);
            continue;
        }
        let tb = m.sp.ts_begin;
        let is_ts = |t: u32| t >= tb;
        let toks = &p.toks;
        // Each text token's start, from where the decoder looked.
        let mut times: Vec<Option<f64>> = vec![None; toks.len()];
        {
            let rows = e.attention_rows(prompt.len() + toks.len());
            let have = rows.len() / 1500;
            let idx: Vec<usize> = (0..toks.len()).filter(|&j| !is_ts(toks[j]) && prompt.len() + j < have).collect();
            let f = (size / 2).clamp(1, 1500);
            if !idx.is_empty() {
                let mut mat = Vec::with_capacity(idx.len() * f);
                for &j in &idx {
                    let r0 = (prompt.len() + j) * 1500;
                    mat.extend_from_slice(&rows[r0..r0 + f]);
                }
                for (&j, s) in idx.iter().zip(dtw_starts(&mat, idx.len(), f)) {
                    times[j] = Some(offset + s as f64 * TS_STEP);
                }
            }
        }
        let text_times = |range: std::ops::Range<usize>| -> Vec<f64> {
            let v: Vec<Option<f64>> = range.filter(|&j| !is_ts(toks[j])).map(|j| times[j]).collect();
            if v.iter().all(|t| t.is_some()) { v.into_iter().flatten().collect() } else { Vec::new() }
        };
        let single_end = toks.len() >= 2 && !is_ts(toks[toks.len() - 2]) && is_ts(toks[toks.len() - 1]);
        let mut cuts: Vec<usize> = (1..toks.len()).filter(|&i| is_ts(toks[i]) && is_ts(toks[i - 1])).collect();
        let window_end = offset + size as f64 * HOP as f64 / RATE as f64;
        let ts_time = |t: u32| offset + (t - tb) as f64 * TS_STEP;
        if !cuts.is_empty() {
            if single_end {
                cuts.push(toks.len());
            }
            let mut last = 0;
            for &c in &cuts {
                let piece = &toks[last..c];
                if piece.len() >= 2 {
                    let text: Vec<u32> = piece.iter().copied().filter(|&t| !is_ts(t)).collect();
                    let probs: Vec<f32> = piece.iter().zip(&p.probs[last..c]).filter(|(t, _)| !is_ts(**t)).map(|(_, &q)| q).collect();
                    let (s, en) = (ts_time(piece[0]), ts_time(piece[piece.len() - 1]).min(window_end));
                    if !text.is_empty() {
                        out.push(Segment { start: s, end: en.max(s), toks: text, probs, times: text_times(last..c) });
                    }
                }
                last = c;
            }
            if single_end {
                seek += size;
            } else {
                let last_ts = toks[last - 1];
                seek += ((last_ts - tb) as usize * 2).max(1);
            }
        } else {
            let text: Vec<u32> = toks.iter().copied().filter(|&t| !is_ts(t)).collect();
            let probs: Vec<f32> = toks.iter().zip(&p.probs).filter(|(t, _)| !is_ts(**t)).map(|(_, &q)| q).collect();
            let mut end = window_end;
            if let Some(&lt) = toks.iter().rev().find(|&&t| is_ts(t)) {
                if lt != tb {
                    end = ts_time(lt).min(window_end);
                }
            }
            let start = toks.first().filter(|&&t| is_ts(t)).map_or(offset, |&t| ts_time(t));
            if !text.is_empty() {
                out.push(Segment { start, end: end.max(start), toks: text, probs, times: text_times(0..toks.len()) });
            }
            seek += size;
        }
        out.retain(|s| {
            let keep = !made_up(&m.text(&s.toks), s.start, s.end, &loud, &rise);
            if !keep && debug {
                eprintln!("dropped (made up): [{:.2} - {:.2}] {}", s.start, s.end, m.text(&s.toks));
            }
            keep
        });
        progress((seek.min(content)) as f64 / content.max(1) as f64);
    }
    out
}

/// Segments into words. A word starts where its first token does (from the
/// attention); without that, a line's time is shared out by word length. A
/// word with a token the model gave under 30 % is marked doubtful.
pub fn words(m: &Model, segs: &[Segment]) -> Vec<Word> {
    let mut out = Vec::new();
    for s in segs {
        // Words: token runs, a new one at each token starting with a space.
        let timed = s.times.len() == s.toks.len();
        let toks = s.toks.iter().zip(&s.probs).enumerate().map(|(i, (&t, &p))| {
            let b: &[u8] = m.vocab.get(t as usize).filter(|_| t < m.sp.eot).map_or(&[], |b| b);
            (b, p, if timed { s.times[i] } else { 0.0 })
        });
        let ws = split_words(toks);
        let ws: Vec<(String, f32, f64)> = ws.into_iter().map(|(w, p, t)| (w.trim().to_string(), p, t)).filter(|(w, _, _)| !w.is_empty()).collect();
        if ws.is_empty() {
            continue;
        }
        if timed {
            out.extend(timed_words(&ws, s.start, s.end));
            continue;
        }
        let total: usize = ws.iter().map(|(w, _, _)| w.chars().count() + 1).sum();
        let span = s.end - s.start;
        let mut at = s.start;
        for (w, p, _) in ws {
            let len = (w.chars().count() + 1) as f64 / total.max(1) as f64 * span;
            out.push(Word { start: at, end: at + len, text: w, doubt: p < 0.3 });
            at += len;
        }
    }
    out
}

/// Tokens (bytes, chance, start) into words. A new word starts at a space;
/// in scripts written without spaces, at each letter. A letter's bytes can be
/// spread over several tokens, so text is only read once they are all there.
fn split_words<'a>(toks: impl Iterator<Item = (&'a [u8], f32, f64)>) -> Vec<(String, f32, f64)> {
    let mut out: Vec<(String, f32, f64)> = Vec::new();
    let mut held: (Vec<u8>, f32, f64) = (Vec::new(), 1.0, 0.0);
    let mut toks = toks.peekable();
    while let Some((b, p, t)) = toks.next() {
        if held.0.is_empty() {
            held = (Vec::new(), 1.0, t);
        }
        held.0.extend_from_slice(b);
        held.1 = held.1.min(p);
        // A letter begun and not finished waits for the next token.
        let cut = std::str::from_utf8(&held.0).is_err_and(|e| e.error_len().is_none());
        if cut && toks.peek().is_some() {
            continue;
        }
        let txt = String::from_utf8_lossy(&held.0).into_owned();
        let new = match (out.last().and_then(|w| w.0.chars().last()), txt.chars().next()) {
            (Some(a), Some(c)) => c == ' ' || (c.is_alphanumeric() && (crate::app::captions::no_spaces(a) || crate::app::captions::no_spaces(c))),
            _ => true,
        };
        if new {
            out.push((txt, held.1, held.2));
        } else if let Some(w) = out.last_mut() {
            w.0.push_str(&txt);
            w.1 = w.1.min(held.1);
        }
        held.0.clear();
    }
    out
}

/// Words with their starts: each ends where the next starts (the last at the
/// line's end), kept inside the line and in order; a first or last word
/// stretched over a pause (longer than twice the line's middle word length,
/// at least 0.4 s) is cut back to that.
fn timed_words(ws: &[(String, f32, f64)], start: f64, end: f64) -> Vec<Word> {
    let end = end.max(start + 0.02 * ws.len() as f64);
    let mut st: Vec<f64> = Vec::with_capacity(ws.len());
    for (i, w) in ws.iter().enumerate() {
        let lo = st.last().map_or(start, |&p| p + 0.02);
        let hi = end - 0.02 * (ws.len() - i) as f64;
        st.push(w.2.clamp(lo.min(hi), hi.max(lo)));
    }
    let mut v: Vec<(f64, f64)> = (0..ws.len()).map(|i| (st[i], if i + 1 < ws.len() { st[i + 1] } else { end })).collect();
    let mut durs: Vec<f64> = v.iter().map(|(a, b)| b - a).collect();
    durs.sort_by(|a, b| a.total_cmp(b));
    let max = (durs[durs.len() / 2] * 2.0).max(0.4);
    if let Some(f) = v.first_mut() {
        if f.1 - f.0 > max {
            f.0 = f.1 - max;
        }
    }
    if let Some(l) = v.last_mut() {
        if l.1 - l.0 > max {
            l.1 = l.0 + max;
        }
    }
    ws.iter().zip(v).map(|((t, p, _), (a, b))| Word { start: a, end: b, text: t.clone(), doubt: *p < 0.3 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_unpack_as_ggml_lays_them_out() {
        // q8_0: scale 0.5 (f16 0x3800), values -2..29.
        let mut b = vec![0x00, 0x38];
        b.extend((0..32).map(|i| (i as i8 - 2) as u8));
        let mut o = [0f32; 32];
        dequant(Kind::Q8_0, &b, &mut o);
        assert_eq!((o[0], o[31]), (-1.0, 14.5));
        // q5_0: scale 1, the low nibble 3 everywhere, high bit set for value 0
        // and value 16 (bit 0 and bit 16 of qh): 3 + 16 - 16 = 3, else 3 - 16.
        let mut b = vec![0x00, 0x3c];
        b.extend(1u32.to_le_bytes().iter().zip((1u32 << 16).to_le_bytes()).map(|(a, c)| a | c));
        b.extend(std::iter::repeat_n(0x33, 16));
        dequant(Kind::Q5_0, &b, &mut o);
        assert_eq!((o[0], o[1], o[16], o[17]), (3.0, -13.0, 3.0, -13.0));
        // q4_0: scale 2, nibbles 9 (low) and 7 (high): (9 - 8) * 2, (7 - 8) * 2.
        let mut b = vec![0x00, 0x40];
        b.extend(std::iter::repeat_n(0x79, 16));
        dequant(Kind::Q4_0, &b, &mut o);
        assert_eq!((o[0], o[16]), (2.0, -2.0));
    }

    #[test]
    fn matmul_matches_plain_sums() {
        let (n, k, m) = (5, 37, 23);
        let x: Vec<f32> = (0..n * k).map(|i| ((i * 7) % 11) as f32 - 5.0).collect();
        let wv: Vec<f32> = (0..m * k).map(|i| ((i * 3) % 13) as f32 * 0.25 - 1.5).collect();
        let w = Mat { kind: Kind::F32, rows: m, cols: k, data: wv.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let bias: Vec<f32> = (0..m).map(|i| i as f32).collect();
        let y = matmul(&x, n, &w, Some(&bias));
        for i in 0..n {
            for r in 0..m {
                let want: f32 = (0..k).map(|j| x[i * k + j] * wv[r * k + j]).sum::<f32>() + bias[r];
                assert!((y[i * m + r] - want).abs() < 1e-3, "{i} {r}");
            }
        }
    }

    #[test]
    fn gelu_and_erf_are_close() {
        for (x, want) in [(0.0f32, 0.0f32), (0.5, 0.5204999), (1.0, 0.8427008), (-2.0, -0.9953223)] {
            assert!((erf(x) - want).abs() < 2e-7, "erf {x}");
        }
        assert!((gelu(1.0) - 0.8413447).abs() < 1e-6);
    }

    #[test]
    fn quiet_is_found_and_edges_kept() {
        // 2 s of faint hiss, 1 s of a tone, 2 s of hiss.
        let mut r = Rng(7);
        let mut pcm: Vec<f32> = (0..5 * RATE).map(|_| (r.next() as f32 - 0.5) * 2e-4).collect();
        for (i, v) in pcm[2 * RATE..3 * RATE].iter_mut().enumerate() {
            *v += 0.1 * (i as f32 * 0.07).sin();
        }
        let l = loud_frames(&pcm);
        assert_eq!(l.len(), 500);
        assert!(!l[100] && !l[400], "hiss is quiet");
        assert!(l[250] && l[175] && l[325], "the tone, widened 0.3 s");
        assert!(!l[160] && !l[340]);
        assert!(loud_frames(&vec![0.0; RATE]).iter().all(|&v| !v), "digital silence");
        // A loud steady noise (a fan) is listened to (someone may speak under
        // it), but doesn't rise; bursts over it do.
        let mut fan: Vec<f32> = (0..6 * RATE).map(|_| (r.next() as f32 - 0.5) * 0.2).collect();
        assert!(loud_frames(&fan).iter().all(|&v| v), "not silence");
        assert!(rising_frames(&fan).iter().all(|&v| !v), "steady noise");
        for k in 0..6 {
            for (i, v) in fan[3 * RATE + k * RATE / 4..3 * RATE + k * RATE / 4 + RATE / 8].iter_mut().enumerate() {
                *v += 0.8 * (i as f32 * 1.0).sin();
            }
        }
        let l = widen(&rising_frames(&fan));
        assert!(l[310] && l[400] && !l[100], "bursts over the fan");
        // A word the attention ran 1 s over the hiss is pulled back to the tone.
        let mut w = vec![Word { start: 1.5, end: 3.9, text: "tone".into(), doubt: false }];
        tighten(&mut w, &pcm);
        assert!((w[0].start - 2.0).abs() < 0.02 && (w[0].end - 3.0).abs() < 0.02, "{:?}", (w[0].start, w[0].end));
        // A word run over a pause into the next one: ends at the pause; the next starts at the sound.
        let mut tone2 = pcm.clone();
        for (i, v) in tone2[RATE * 7 / 2..4 * RATE].iter_mut().enumerate() {
            *v += 0.1 * (i as f32 * 0.05).sin();
        }
        let mut w = vec![Word { start: 2.0, end: 3.7, text: "a".into(), doubt: false }, Word { start: 3.7, end: 4.0, text: "b".into(), doubt: false }];
        tighten(&mut w, &tone2);
        assert!((w[0].end - 3.0).abs() < 0.02 && (w[1].start - 3.5).abs() < 0.02, "{:?}", (w[0].end, w[1].start));
    }

    /// Speech Whisper heard under steady noise is never thrown away.
    #[test]
    fn only_inventions_are_dropped() {
        let (on, off) = (vec![true; 1000], vec![false; 1000]);
        assert!(!made_up(" Your dentist called yesterday.", 1.0, 3.0, &on, &off), "speech in noise");
        assert!(made_up(" Thank you.", 0.0, 9.9, &on, &off), "a fan's thank you");
        assert!(!made_up(" Thank you.", 1.0, 2.0, &on, &on), "a real thank you");
        assert!(made_up(" Your dentist called.", 1.0, 3.0, &off, &off), "silence");
        assert!(!made_up(" Late.", 10.0, 11.0, &on, &on), "past the end");
    }

    #[test]
    fn letters_spread_over_tokens_come_out_whole() {
        let ja = "日本".as_bytes();
        let gr = " Καλ".as_bytes();
        let toks: Vec<(&[u8], f32, f64)> = vec![(&ja[..2], 0.9, 1.0), (&ja[2..4], 0.2, 1.1), (&ja[4..], 0.9, 1.2), ("。".as_bytes(), 0.9, 1.3), (&gr[..2], 0.9, 2.0), (&gr[2..], 0.9, 2.1), (b"!", 0.9, 2.2), (b" ok", 0.9, 2.5)];
        let w = split_words(toks.into_iter());
        let t: Vec<&str> = w.iter().map(|w| w.0.as_str()).collect();
        assert!(!t.concat().contains('\u{fffd}'), "{t:?}");
        assert_eq!(t.concat(), "日本。 Καλ! ok");
        assert_eq!(&t[t.len() - 2..], [" Καλ!", " ok"]);
        assert_eq!(w[0].2, 1.0);
    }

    /// A damaged or cut model file is refused, never a crash.
    #[test]
    fn damaged_models_are_refused() {
        let i = |v: &[i32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let mut head = i(&[0x6767_6d6c, 51864, 1500, 384, 6, 4, 448, 384, 6, 4, 80, 1, 80, 201]);
        head.extend(vec![0u8; 80 * 201 * 4]);
        assert!(Model::parse(&head[..100]).is_err());
        for tail in [i(&[i32::MAX]), i(&[1, i32::MAX]), i(&[0, 0, 4, 0]), i(&[0, 3, 1, 0, i32::MAX, i32::MAX, i32::MAX]), i(&[0, 1, 1, 0, 0]), i(&[0, 1, 1, 2, 64])] {
            let mut f = head.clone();
            f.extend(tail);
            assert!(Model::parse(&f).is_err());
        }
    }

    #[test]
    fn tokens_line_up_along_their_frames() {
        // Three tokens looking at frames 10-19, 40-49 and 80-89 of 100.
        let (k, f) = (3, 100);
        let mut m = vec![0.001f32; k * f];
        for (i, a) in [10usize, 40, 80].iter().enumerate() {
            for j in *a..a + 10 {
                m[i * f + j] = 0.05;
            }
        }
        let s = dtw_starts(&m, k, f);
        assert_eq!(s.len(), 3);
        assert!(s[0] < 12 && (36..44).contains(&s[1]) && (76..84).contains(&s[2]), "{s:?}");
    }

    #[test]
    fn timed_words_stay_in_their_line() {
        let ws = vec![("Hello".to_string(), 0.9, 0.5), ("there".to_string(), 0.2, 0.9), ("friend".to_string(), 0.9, 1.3)];
        let w = timed_words(&ws, 0.0, 5.0);
        assert_eq!((w[0].start, w[1].start, w[2].start), (0.5, 0.9, 1.3));
        assert!(w[1].doubt && !w[0].doubt);
        // The last word would run to 5 s over a pause: cut to twice the middle length.
        assert!((w[2].end - 2.1).abs() < 1e-9, "{}", w[2].end);
        // Starts out of order or outside the line are put back in it.
        let ws = vec![("a".to_string(), 0.9, 3.0), ("b".to_string(), 0.9, 1.0)];
        let w = timed_words(&ws, 2.0, 4.0);
        assert!(w[0].start >= 2.0 && w[1].start > w[0].start && w[1].end <= 4.0);
    }

    #[test]
    fn repeating_text_squeezes_well() {
        assert!(squeeze_ratio("I went to the shop to buy some bread and milk for breakfast.") < 1.6);
        assert!(squeeze_ratio(&"thank you. ".repeat(20)) > 2.4);
    }

    /// The real thing: TIEPHOID_WHISPER_MODEL=<ggml file> TIEPHOID_WHISPER_AUDIO=<media> [TIEPHOID_WHISPER_LANG=en].
    #[test]
    #[ignore]
    fn whisper_on_a_real_file() {
        let (Some(mp), Some(ap)) = (std::env::var_os("TIEPHOID_WHISPER_MODEL"), std::env::var_os("TIEPHOID_WHISPER_AUDIO")) else { return };
        let lang = std::env::var("TIEPHOID_WHISPER_LANG").unwrap_or_else(|_| "en".into());
        let t0 = std::time::Instant::now();
        let m = Model::load(Path::new(&mp)).expect("model");
        eprintln!("loaded in {:?}: d {} mels {} vocab {} multi {}", t0.elapsed(), m.d, m.n_mels, m.n_vocab, m.multilingual);
        let pcm = super::super::speech::load_16k(Path::new(&ap), None).expect("audio");
        let pcm = &pcm[..pcm.len().min(RATE * std::env::var("TIEPHOID_WHISPER_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60))];
        let t1 = std::time::Instant::now();
        #[cfg(windows)]
        let mut gpu = if std::env::var_os("TIEPHOID_WHISPER_CPU").is_none() { super::super::whisper_gpu::Gpu::new(&m).ok() } else { None };
        #[cfg(not(windows))]
        let mut gpu: Option<Cpu> = None;
        let mut cpu = Cpu::new(&m);
        let e: &mut dyn Engine = match gpu {
            Some(ref mut g) => {
                eprintln!("on the GPU");
                g
            }
            None => &mut cpu,
        };
        let segs = transcribe(&m, e, pcm, &lang, &AtomicBool::new(false), &|_| {});
        eprintln!("{:.1} s of sound in {:?}", pcm.len() as f64 / RATE as f64, t1.elapsed());
        for s in &segs {
            eprintln!("[{:6.2} - {:6.2}] {}", s.start, s.end, m.text(&s.toks));
        }
        if std::env::var_os("TIEPHOID_WHISPER_WORDS").is_some() {
            let mut ws = words(&m, &segs);
            tighten(&mut ws, pcm);
            for w in ws {
                eprintln!("  {:6.2} - {:6.2}  {}{}", w.start, w.end, w.text, if w.doubt { " (?)" } else { "" });
            }
        }
        if segs.is_empty() {
            eprintln!("nothing heard");
        }
    }
}
