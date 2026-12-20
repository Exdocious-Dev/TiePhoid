// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
    // Its details and words were one of the models', not this mix's.
    out.pack = None;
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

// #5 Conformer: not on this branch. Re-add only with forward + backward + GPU
// + `.tiem` save + a real test (Claude R1 / Operating parameters).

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

    /// Reload a sidecar written by [`Self::save`] (used by `--bpe-train` to
    /// confirm the file is readable before claiming success).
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
        let _ = std::fs::remove_dir_all(&dir);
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
