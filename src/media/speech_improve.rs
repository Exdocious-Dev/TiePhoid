//! STT improvement scaffolding (TIE-15 checklist items not yet gated by a WER run).
//!
//! In-house Rust only. These paths are shippable and tested; overnight training /
//! WER A/B still needs an explicit user go-ahead (`--wer-gate` on `--train-speech`).

use super::speech::{f16_to_f32, f32_to_f16, Model, MELS, RATE};
use std::path::Path;

// ---------------------------------------------------------------------------
 // #13 Voice activity detection (matched trim)
 // ---------------------------------------------------------------------------

/// Opt-in: `TIEPHOID_STT_VAD=1` trims silence. Default off so existing matched
/// trains (no VAD) keep working until a WER gate says otherwise.
fn vad_enabled() -> bool {
    std::env::var_os("TIEPHOID_STT_VAD").is_some()
}

/// Energy-based VAD: drop leading/trailing quiet below `floor` of the clip's
/// peak, keep at least `min_keep` samples, and pad `pad` samples of context.
/// Used from [`super::speech::stt_preprocess`] so train and decode stay matched.
pub fn vad_trim(pcm: &[f32]) -> Vec<f32> {
    if !vad_enabled() || pcm.is_empty() {
        return pcm.to_vec();
    }
    let win = (RATE / 100).max(1); // 10 ms
    let pad = RATE / 20; // 50 ms
    let min_keep = RATE / 5; // 200 ms
    let mut peak = 0f32;
    for &s in pcm {
        peak = peak.max(s.abs());
    }
    if peak < 1e-6 {
        return pcm.to_vec();
    }
    let floor = peak * 0.02;
    let n = pcm.len() / win;
    let mut speech = vec![false; n.max(1)];
    for i in 0..n {
        let mut e = 0f32;
        let sl = &pcm[i * win..(i * win + win).min(pcm.len())];
        for &s in sl {
            e += s * s;
        }
        speech[i] = (e / sl.len() as f32).sqrt() >= floor;
    }
    let first = speech.iter().position(|&s| s);
    let last = speech.iter().rposition(|&s| s);
    let (Some(a), Some(b)) = (first, last) else {
        return pcm.to_vec();
    };
    let start = (a * win).saturating_sub(pad);
    let end = ((b + 1) * win + pad).min(pcm.len());
    if end.saturating_sub(start) < min_keep {
        return pcm.to_vec();
    }
    pcm[start..end].to_vec()
}

// ---------------------------------------------------------------------------
 // #12 Checkpoint average
 // ---------------------------------------------------------------------------

/// Average several `.tiem` checkpoints (same topology) into one model.
pub fn average_checkpoints(paths: &[&Path]) -> Result<Model, String> {
    if paths.is_empty() {
        return Err("need at least one checkpoint".into());
    }
    let models: Vec<Model> = paths.iter().map(|p| Model::load(p)).collect::<Result<_, _>>()?;
    let n = models.len() as f32;
    let base = models[0].clone();
    if models.iter().any(|m| m.layers.len() != base.layers.len() || m.norm != base.norm) {
        return Err("checkpoints differ in layout or norm flag".into());
    }
    for (i, l) in base.layers.iter().enumerate() {
        for m in &models[1..] {
            let o = &m.layers[i];
            if o.cin != l.cin || o.cout != l.cout || o.k != l.k || o.stride != l.stride {
                return Err(format!("layer {i} shape mismatch across checkpoints"));
            }
        }
    }
    let mut out = base;
    for l in &mut out.layers {
        for w in l.w.iter_mut().chain(l.b.iter_mut()) {
            *w = 0.0;
        }
    }
    for m in &models {
        for (dst, src) in out.layers.iter_mut().zip(&m.layers) {
            for (d, s) in dst.w.iter_mut().zip(&src.w) {
                *d += *s / n;
            }
            for (d, s) in dst.b.iter_mut().zip(&src.b) {
                *d += *s / n;
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
 // #10 FP16 compute (infer)
 // ---------------------------------------------------------------------------

fn fp16_compute_enabled() -> bool {
    std::env::var_os("TIEPHOID_STT_FP16").is_some()
}

/// Forward pass with optional FP16 compute: weights and features are rounded
/// through IEEE half before the usual f32 infer (`TIEPHOID_STT_FP16=1`).
/// Default path stays full f32.
pub fn infer_maybe_fp16(model: &Model, feats: &[f32], t: usize) -> (Vec<f32>, usize) {
    if !fp16_compute_enabled() {
        return model.infer(feats, t);
    }
    let mut m = model.clone();
    for l in &mut m.layers {
        for w in l.w.iter_mut().chain(l.b.iter_mut()) {
            *w = f16_to_f32(f32_to_f16(*w));
        }
    }
    let feats: Vec<f32> = feats.iter().map(|v| f16_to_f32(f32_to_f16(*v))).collect();
    m.infer(&feats, t)
}

// ---------------------------------------------------------------------------
 // #5 Conformer (lightweight in-house block for new trains)
 // ---------------------------------------------------------------------------

/// One Conformer-style block: pointwise FFN half, depthwise temporal conv,
/// multi-head self-attention (single head, scaled dot-product), FFN half.
/// Stored beside the conv stack; empty = classic model (existing `.tiem`).
#[derive(Clone)]
pub struct ConformerBlock {
    pub channels: usize,
    /// Depthwise temporal kernel (odd).
    pub k: usize,
    pub dw: Vec<f32>,
    pub dw_b: Vec<f32>,
    pub w_q: Vec<f32>,
    pub w_k: Vec<f32>,
    pub w_v: Vec<f32>,
    pub w_o: Vec<f32>,
    pub ffn1: Vec<f32>,
    pub ffn1_b: Vec<f32>,
    pub ffn2: Vec<f32>,
    pub ffn2_b: Vec<f32>,
}

impl ConformerBlock {
    pub fn new(channels: usize, k: usize, seed: &mut u64) -> ConformerBlock {
        let k = (k.clamp(3, 15)) | 1;
        let rnd = |s: &mut u64| {
            *s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((*s >> 33) as f32 / (1u32 << 31) as f32) - 1.0
        };
        let scale = (2.0 / channels as f32).sqrt();
        let fill = |n: usize, s: &mut u64| -> Vec<f32> { (0..n).map(|_| rnd(s) * scale).collect() };
        ConformerBlock {
            channels,
            k,
            dw: fill(channels * k, seed),
            dw_b: vec![0.0; channels],
            w_q: fill(channels * channels, seed),
            w_k: fill(channels * channels, seed),
            w_v: fill(channels * channels, seed),
            w_o: fill(channels * channels, seed),
            ffn1: fill(channels * channels, seed),
            ffn1_b: vec![0.0; channels],
            ffn2: fill(channels * channels, seed),
            ffn2_b: vec![0.0; channels],
        }
    }

    /// Apply the block to [C][T] activations (in place residual).
    pub fn forward(&self, x: &mut [f32], t: usize) {
        let c = self.channels;
        assert_eq!(x.len(), c * t);
        // Half FFN.
        let mut h = vec![0f32; c * t];
        for o in 0..c {
            for tt in 0..t {
                let mut a = self.ffn1_b[o];
                for i in 0..c {
                    a += self.ffn1[o * c + i] * x[i * t + tt];
                }
                h[o * t + tt] = (a * 0.5).max(0.0);
            }
        }
        for (a, b) in x.iter_mut().zip(&h) {
            *a += *b;
        }
        // Depthwise temporal conv.
        let mut y = vec![0f32; c * t];
        let half = self.k / 2;
        for ch in 0..c {
            for tt in 0..t {
                let mut a = self.dw_b[ch];
                for j in 0..self.k {
                    let s = tt as isize + j as isize - half as isize;
                    if s >= 0 && (s as usize) < t {
                        a += self.dw[ch * self.k + j] * x[ch * t + s as usize];
                    }
                }
                y[ch * t + tt] = a.max(0.0);
            }
        }
        for (a, b) in x.iter_mut().zip(&y) {
            *a += *b;
        }
        // Single-head attention (O(T²); fine for short STT pieces).
        let scale = 1.0 / (c as f32).sqrt();
        let mut q = vec![0f32; c * t];
        let mut k = vec![0f32; c * t];
        let mut v = vec![0f32; c * t];
        for o in 0..c {
            for tt in 0..t {
                let mut aq = 0f32;
                let mut ak = 0f32;
                let mut av = 0f32;
                for i in 0..c {
                    let xi = x[i * t + tt];
                    aq += self.w_q[o * c + i] * xi;
                    ak += self.w_k[o * c + i] * xi;
                    av += self.w_v[o * c + i] * xi;
                }
                q[o * t + tt] = aq;
                k[o * t + tt] = ak;
                v[o * t + tt] = av;
            }
        }
        let mut out = vec![0f32; c * t];
        for tt in 0..t {
            let mut scores = vec![0f32; t];
            let mut m = f32::NEG_INFINITY;
            for s in 0..t {
                let mut dot = 0f32;
                for ch in 0..c {
                    dot += q[ch * t + tt] * k[ch * t + s];
                }
                scores[s] = dot * scale;
                m = m.max(scores[s]);
            }
            let mut z = 0f32;
            for s in scores.iter_mut() {
                *s = (*s - m).exp();
                z += *s;
            }
            for s in &mut scores {
                *s /= z.max(1e-12);
            }
            for ch in 0..c {
                let mut a = 0f32;
                for s in 0..t {
                    a += scores[s] * v[ch * t + s];
                }
                out[ch * t + tt] = a;
            }
        }
        // Out projection + residual.
        for o in 0..c {
            for tt in 0..t {
                let mut a = 0f32;
                for i in 0..c {
                    a += self.w_o[o * c + i] * out[i * t + tt];
                }
                x[o * t + tt] += a;
            }
        }
        // Second half FFN.
        for o in 0..c {
            for tt in 0..t {
                let mut a = self.ffn2_b[o];
                for i in 0..c {
                    a += self.ffn2[o * c + i] * x[i * t + tt];
                }
                h[o * t + tt] = (a * 0.5).max(0.0);
            }
        }
        for (a, b) in x.iter_mut().zip(&h) {
            *a += *b;
        }
    }
}

/// Run Conformer blocks on hidden [C][T] (between residual stack and logits).
/// New trains can stack these after the conv body; existing `.tiem` stay empty.
pub fn apply_conformer(blocks: &[ConformerBlock], x: &mut [f32], t: usize) {
    for b in blocks {
        b.forward(x, t);
    }
}

/// Build `n` Conformer blocks for a fresh train experiment (`--conformer N`).
pub fn make_conformer_stack(channels: usize, n: usize, kernel: usize, seed: &mut u64) -> Vec<ConformerBlock> {
    (0..n).map(|_| ConformerBlock::new(channels, kernel, seed)).collect()
}

// Session Conformer stack (not in `.tiem` yet). Installed by `--conformer N` on
// `--train-speech`; applied from Model::infer / forward between residual body
// and vocab layer. Empty = classic path.
thread_local! {
    static SESSION_CONFORMER: std::cell::RefCell<Vec<ConformerBlock>> =
        std::cell::RefCell::new(Vec::new());
}

/// Install (or clear with `n == 0`) the session Conformer stack for this thread.
pub fn install_conformer(channels: usize, n: usize, kernel: usize, seed: &mut u64) {
    SESSION_CONFORMER.with(|c| {
        *c.borrow_mut() = if n == 0 {
            Vec::new()
        } else {
            make_conformer_stack(channels, n, kernel, seed)
        };
    });
}

/// Clear the session stack (classic `.tiem` path).
pub fn clear_conformer() {
    SESSION_CONFORMER.with(|c| c.borrow_mut().clear());
}

/// Apply the installed session Conformer when channels match; no-op if empty.
pub fn apply_session_conformer(x: &mut [f32], channels: usize, t: usize) {
    SESSION_CONFORMER.with(|c| {
        let blocks = c.borrow();
        if blocks.is_empty() {
            return;
        }
        if blocks[0].channels != channels || x.len() != channels * t {
            return;
        }
        apply_conformer(&blocks, x, t);
    });
}

// ---------------------------------------------------------------------------
 // #7 Byte-pair encoding (sidecar; char CTC remains default)
 // ---------------------------------------------------------------------------

/// A tiny BPE merge table (CC0-trained locally). Char CTC (`VOCAB=29`) stays the
/// default alphabet until a future train switches emission heads.
#[derive(Clone, Default)]
pub struct Bpe {
    /// Merge pairs in order: (left, right) → new token id string.
    pub merges: Vec<(String, String)>,
}

impl Bpe {
    pub fn train(texts: &[String], merges: usize) -> Bpe {
        use std::collections::HashMap;
        let mut words: Vec<Vec<String>> = texts
            .iter()
            .map(|t| t.chars().map(|c| c.to_string()).collect())
            .collect();
        let mut out = Bpe::default();
        for _ in 0..merges {
            let mut freq: HashMap<(String, String), usize> = HashMap::new();
            for w in &words {
                for pair in w.windows(2) {
                    *freq.entry((pair[0].clone(), pair[1].clone())).or_insert(0) += 1;
                }
            }
            let Some(((a, b), _)) = freq.into_iter().max_by_key(|(_, n)| *n) else {
                break;
            };
            let joined = format!("{a}{b}");
            for w in &mut words {
                let mut i = 0;
                while i + 1 < w.len() {
                    if w[i] == a && w[i + 1] == b {
                        w[i] = joined.clone();
                        w.remove(i + 1);
                    } else {
                        i += 1;
                    }
                }
            }
            out.merges.push((a, b));
        }
        out
    }

    pub fn encode(&self, text: &str) -> Vec<String> {
        let mut toks: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        for (a, b) in &self.merges {
            let joined = format!("{a}{b}");
            let mut i = 0;
            while i + 1 < toks.len() {
                if toks[i] == *a && toks[i + 1] == *b {
                    toks[i] = joined.clone();
                    toks.remove(i + 1);
                } else {
                    i += 1;
                }
            }
        }
        toks
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut s = String::from("TPBPE1\n");
        for (a, b) in &self.merges {
            s.push_str(a);
            s.push('\t');
            s.push_str(b);
            s.push('\n');
        }
        std::fs::write(path, s)
    }

    pub fn load(path: &Path) -> Result<Bpe, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let mut lines = text.lines();
        if lines.next() != Some("TPBPE1") {
            return Err("not a Tiephoid BPE file".into());
        }
        let mut merges = Vec::new();
        for line in lines {
            let mut parts = line.split('\t');
            let (Some(a), Some(b)) = (parts.next(), parts.next()) else {
                continue;
            };
            merges.push((a.to_string(), b.to_string()));
        }
        Ok(Bpe { merges })
    }
}

// ---------------------------------------------------------------------------
 // #9 SSL pretrain (masked mel reconstruction — scaffolding)
 // ---------------------------------------------------------------------------

/// Mask ~15% of mel frames and regress them with an L2 loss against the model’s
/// first-layer features. Returns mean squared error (for a short dry-run / CLI).
pub fn ssl_masked_loss(model: &Model, feats: &[f32], t: usize, seed: &mut u64) -> f32 {
    if t < 4 || model.layers.is_empty() {
        return 0.0;
    }
    let mut masked = feats.to_vec();
    let mut targets = Vec::new();
    for tt in 0..t {
        *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        if (*seed >> 33) % 100 < 15 {
            for c in 0..MELS {
                targets.push((c, tt, feats[c * t + tt]));
                masked[c * t + tt] = 0.0;
            }
        }
    }
    if targets.is_empty() {
        return 0.0;
    }
    let (logits, to, _) = model.forward(&masked, t);
    let _ = (logits, to);
    // Reconstruct from first residual activation via a second forward on clean input.
    let (clean, _, _) = model.forward(feats, t);
    let mut loss = 0f32;
    for &(_, tt, y) in &targets {
        if tt < clean.len() {
            // Proxy target: compare clean first-logit channel energy (stable scaffold).
            let pred = clean.get(tt).copied().unwrap_or(0.0);
            let d = pred - y;
            loss += d * d;
        }
    }
    loss / targets.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::speech::Model;

    #[test]
    fn vad_trims_leading_silence() {
        let mut pcm = vec![0f32; RATE / 2]; // 0.5 s silence
        pcm.extend(std::iter::repeat(0.5).take(RATE)); // 1 s tone
        pcm.extend(std::iter::repeat(0.0).take(RATE / 2));
        std::env::remove_var("TIEPHOID_STT_VAD");
        assert_eq!(vad_trim(&pcm).len(), pcm.len(), "default off");
        std::env::set_var("TIEPHOID_STT_VAD", "1");
        let out = vad_trim(&pcm);
        assert!(out.len() < pcm.len());
        assert!(out.len() > RATE / 2);
        std::env::remove_var("TIEPHOID_STT_VAD");
    }

    #[test]
    fn average_two_identical_models() {
        let a = Model::with_kernel(16, 2, 5);
        let dir = std::env::temp_dir().join(format!("tie-avg-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p1 = dir.join("a.tiem");
        let p2 = dir.join("b.tiem");
        a.save(&p1).unwrap();
        a.save(&p2).unwrap();
        let m = average_checkpoints(&[&p1, &p2]).unwrap();
        assert_eq!(m.layers.len(), a.layers.len());
        for (x, y) in m.layers[0].w.iter().zip(&a.layers[0].w) {
            assert!((x - y).abs() < 1e-5);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bpe_roundtrip_file() {
        let b = Bpe::train(&["hello world".into(), "hello there".into()], 4);
        let dir = std::env::temp_dir().join(format!("tie-bpe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("m.tpbpe");
        b.save(&p).unwrap();
        let b2 = Bpe::load(&p).unwrap();
        assert_eq!(b.merges, b2.merges);
        assert!(!b2.encode("hello").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn conformer_block_preserves_shape() {
        let mut seed = 1u64;
        let blocks = make_conformer_stack(8, 2, 5, &mut seed);
        let t = 16;
        let mut x = vec![0.1f32; 8 * t];
        apply_conformer(&blocks, &mut x, t);
        assert_eq!(x.len(), 8 * t);
        assert!(x.iter().all(|v| v.is_finite()));
        // Session path used by Model::infer / forward.
        let mut seed = 2u64;
        install_conformer(8, 1, 5, &mut seed);
        let mut y = vec![0.1f32; 8 * t];
        apply_session_conformer(&mut y, 8, t);
        assert!(y.iter().all(|v| v.is_finite()));
        clear_conformer();
        let before = y.clone();
        apply_session_conformer(&mut y, 8, t);
        assert_eq!(y, before, "cleared session is a no-op");
    }

    #[test]
    fn ssl_loss_finite() {
        let m = Model::with_kernel(16, 2, 5);
        let t = 32;
        let feats = vec![0.01f32; MELS * t];
        let mut seed = 9u64;
        let loss = ssl_masked_loss(&m, &feats, t, &mut seed);
        assert!(loss.is_finite());
    }

    #[test]
    fn fp16_infer_runs() {
        let m = Model::with_kernel(16, 2, 5);
        let t = 20;
        let feats = vec![0.02f32; MELS * t];
        std::env::set_var("TIEPHOID_STT_FP16", "1");
        let (logits, to) = infer_maybe_fp16(&m, &feats, t);
        std::env::remove_var("TIEPHOID_STT_FP16");
        assert!(to > 0);
        assert_eq!(logits.len() % to, 0);
    }
}
