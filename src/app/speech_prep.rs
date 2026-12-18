// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Speech train-prep helpers and edit-bench variants.
//!
//! Wall-clock 16 kHz mono for `.tielist` labeling. The **matched STT domain**
//! (`media::speech::stt_preprocess`, ~0.90× `speed_090`) is applied later at
//! every train-load and transcription entry — not baked into these WAVs — so
//! times stay wall-clock and train/decode stay identical.
//!
//! Optional editor FX (`audiofx`, `denoise`, `audiorepair`) remain available
//! for experiments (`mild_prep`, etc.); they are not the matched default.

use super::audiofx::{self, AudioFx, FxState};
use super::denoise;
use crate::media::speech::{self, RATE};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32};

/// Preset used for train prep: light voice clean-up.
/// Tuned for the recogniser (rumble out, mild denoise, even levels), not for
/// a polished mix. Aggressive noise gates chopped consonants on a 2026-12-05
/// own-voice trial and *hurt* the current `.tiem` — keep the gate off unless
/// a later model is trained on gated audio.
pub fn train_voice_fx() -> AudioFx {
    let mut fx = AudioFx::default();
    audiofx::apply("a_voice", &mut fx);
    // Milder than the first trial (0.75 + gate): match mic-trained weights.
    fx.denoise = Some(0.4);
    fx.declick = Some(0.5);
    fx.gate = None;
    // Hum filled in after measuring the clip (see `prep_file`).
    fx
}

/// 48 kHz interleaved stereo (-1..1) from a media file. `stream` picks an
/// audio stream index in a video; `None` = first / only audio file stream.
pub fn load_48k_stereo(path: &Path, stream: Option<usize>) -> Result<Vec<f32>, String> {
    if let Some(st) = stream {
        let p = AtomicU32::new(0);
        let pcm = crate::media::audio::decode_stream(path, st, 48_000, &p, &AtomicBool::new(false)).map_err(|e| e.to_string())?;
        let mut buf = vec![0i16; pcm.frames() * 2];
        pcm.read(0, &mut buf);
        return Ok(buf.iter().map(|v| *v as f32 * (1.0 / 32768.0)).collect());
    }
    let (rate, ch, s) = crate::media::audiofile::decode(path, &|_| {}).map_err(|e| e.to_string())?;
    let ch = ch.max(1) as usize;
    // Up / down to 48 kHz mono, then duplicate to stereo for the FX chain.
    let mono_src: Vec<f32> = s.chunks_exact(ch).map(|c| c.iter().sum::<f32>() / ch as f32).collect();
    let mono48 = if rate == 48_000 {
        mono_src
    } else {
        // Resample via 16 kHz helper is wrong rate; use linear for the rare
        // non-48k case, then the train path still gets a usable signal.
        resample_linear(&mono_src, rate, 48_000)
    };
    let mut st = Vec::with_capacity(mono48.len() * 2);
    for v in mono48 {
        st.push(v);
        st.push(v);
    }
    Ok(st)
}

fn resample_linear(x: &[f32], from: u32, to: u32) -> Vec<f32> {
    speech::resample_linear(x, from, to)
}

/// Noise profile from evenly spaced mono windows across interleaved stereo.
fn measure_noise(stereo: &[f32]) -> Vec<f32> {
    let n = denoise::N;
    let frames_total = stereo.len() / 2;
    if frames_total < n {
        return vec![0.0; n / 2 + 1];
    }
    let count = 80.min((frames_total / n).max(1));
    let frames: Vec<Vec<f32>> = (0..count)
        .map(|k| {
            let at = frames_total * k / count;
            let at = at.min(frames_total - n);
            (0..n).map(|i| (stereo[(at + i) * 2] + stereo[(at + i) * 2 + 1]) * 0.5).collect()
        })
        .collect();
    denoise::profile(&frames)
}

/// Apply train-prep FX to 48 kHz interleaved stereo; return 16 kHz mono.
pub fn clean_48k_to_16k(stereo: &[f32], mut fx: AudioFx) -> Vec<f32> {
    let n = stereo.len() / 2;
    if n == 0 {
        return Vec::new();
    }
    // Auto hum when not set: only if it stands out.
    if fx.dehum.is_none() {
        let mono: Vec<f32> = (0..n).map(|i| (stereo[i * 2] + stereo[i * 2 + 1]) * 0.5).collect();
        let (hz, score) = super::audiorepair::detect_hum(&mono, 48_000);
        if score > 4.0 {
            fx.dehum = Some(hz);
        }
    }
    let pad = denoise::PAD;
    let mut wet = vec![0f32; n * 2];
    if let Some(strength) = fx.denoise {
        let noise = measure_noise(stereo);
        // One padded buffer: silence before/after so reduce() has PAD frames.
        let mut ext = vec![0f32; (n + 2 * pad) * 2];
        ext[pad * 2..pad * 2 + n * 2].copy_from_slice(stereo);
        denoise::reduce(&ext, &noise, strength, &mut wet);
    } else {
        wet.copy_from_slice(stereo);
    }
    let mut fx2 = fx;
    fx2.denoise = None; // already applied
    audiofx::process(&fx2, &mut FxState::default(), &mut wet, 0, n as i64, 48_000);
    let mono: Vec<f32> = (0..n).map(|i| (wet[i * 2] + wet[i * 2 + 1]) * 0.5).collect();
    speech::resample_16k(&mono, 48_000)
}

/// 16-bit mono WAV at 16 kHz (training lists and in-house STT prep).
pub fn write_wav_mono_16k(path: &Path, pcm: &[f32]) -> Result<(), String> {
    let n = pcm.len();
    let data_bytes = n * 2;
    let mut v = Vec::with_capacity(44 + data_bytes);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_bytes as u32).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // PCM
    v.extend_from_slice(&1u16.to_le_bytes()); // mono
    v.extend_from_slice(&(RATE as u32).to_le_bytes());
    v.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(data_bytes as u32).to_le_bytes());
    for s in pcm {
        let i = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        v.extend_from_slice(&i.to_le_bytes());
    }
    std::fs::write(path, v).map_err(|e| e.to_string())
}

/// Load → 16 kHz mono (optional mild FX) → write **wall-clock** WAV.
/// Matched `stt_preprocess` (`speed_090`) is *not* baked in: `--train-speech`
/// and `--transcribe` apply it at the model boundary so `.tielist` times stay
/// wall-clock and train/decode match. Returns seconds.
pub fn prep_file(input: &Path, output: &Path, stream: Option<usize>) -> Result<f64, String> {
    let stereo = load_48k_stereo(input, stream)?;
    // Wall-clock only. Mild FX left off by default (OBS sweep: heavy clean hurt;
    // matched domain is speed_090 at train/decode, not denoise/gate).
    let mono48: Vec<f32> = (0..stereo.len() / 2).map(|i| (stereo[i * 2] + stereo[i * 2 + 1]) * 0.5).collect();
    let pcm = speech::resample_16k(&mono48, 48_000);
    let secs = pcm.len() as f64 / RATE as f64;
    write_wav_mono_16k(output, &pcm)?;
    Ok(secs)
}

/// Waveform edits for train-prep experiments (human ear irrelevant).
#[derive(Clone, Copy, Debug)]
pub struct Edit {
    pub id: &'static str,
    pub note: &'static str,
}

/// Edits tried in `--speech-edit-bench` (own audio only).
pub const EDITS: &[Edit] = &[
    Edit { id: "raw", note: "unchanged mic" },
    Edit { id: "mild_prep", note: "train_voice_fx (no gate)" },
    Edit { id: "denoise_strong", note: "denoise 0.9 only" },
    Edit { id: "hp80_comp", note: "rumble cut + compressor + limiter" },
    Edit { id: "add_noise", note: "white noise ~12 dB SNR" },
    Edit { id: "speed_090", note: "time stretch 0.90 (pitch shifts with rate)" },
    Edit { id: "speed_110", note: "time stretch 1.10" },
    Edit { id: "gain_p6", note: "+6 dB then soft limit" },
    Edit { id: "band_speech", note: "high-pass 80 + low-pass 8 kHz" },
];

/// Apply one named edit to 16 kHz mono PCM.
pub fn edit_mono_16k(pcm: &[f32], id: &str) -> Vec<f32> {
    match id {
        "raw" => pcm.to_vec(),
        "mild_prep" => {
            let st = mono_to_stereo48(pcm);
            clean_48k_to_16k(&st, train_voice_fx())
        }
        "denoise_strong" => {
            let fx = AudioFx { denoise: Some(0.9), ..AudioFx::default() };
            let st = mono_to_stereo48(pcm);
            clean_48k_to_16k(&st, fx)
        }
        "hp80_comp" => {
            let fx = AudioFx {
                highpass: Some(80.0),
                comp: Some((-20.0, 3.0)),
                limiter: Some(-1.0),
                ..AudioFx::default()
            };
            let st = mono_to_stereo48(pcm);
            clean_48k_to_16k(&st, fx)
        }
        "add_noise" => {
            let mut seed = 0x00C0_FFEE_u64;
            let rms = (pcm.iter().map(|v| v * v).sum::<f32>() / pcm.len().max(1) as f32).sqrt().max(1e-6);
            let noise_rms = rms / 4.0; // ~12 dB SNR
            let mut out = Vec::with_capacity(pcm.len());
            for &v in pcm {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let n = ((seed >> 11) as f32 / (1u64 << 53) as f32) * 2.0 - 1.0;
                out.push((v + n * noise_rms * 1.732).clamp(-1.0, 1.0));
            }
            out
        }
        // Same ratios as `speech::stt_preprocess` / STT_SPEED_* (pitch shifts with rate).
        "speed_090" => speech::stt_preprocess(pcm),
        "speed_110" => resample_linear(pcm, speech::STT_SPEED_TO, speech::STT_SPEED_FROM),

        "gain_p6" => pcm
            .iter()
            .map(|v| {
                let x = v * 2.0;
                let a = x.abs();
                if a > 0.8 {
                    x.signum() * (0.8 + 0.2 * ((a - 0.8) / 0.2).tanh())
                } else {
                    x
                }
            })
            .collect(),
        "band_speech" => {
            let fx = AudioFx {
                highpass: Some(80.0),
                lowpass: Some(8_000.0),
                ..AudioFx::default()
            };
            let st = mono_to_stereo48(pcm);
            clean_48k_to_16k(&st, fx)
        }
        _ => pcm.to_vec(),
    }
}

fn mono_to_stereo48(pcm16: &[f32]) -> Vec<f32> {
    // Upsample 16 kHz → 48 kHz by repeating triples, then stereo.
    let mut m48 = Vec::with_capacity(pcm16.len() * 3);
    for &v in pcm16 {
        m48.push(v);
        m48.push(v);
        m48.push(v);
    }
    let mut st = Vec::with_capacity(m48.len() * 2);
    for v in m48 {
        st.push(v);
        st.push(v);
    }
    st
}

/// One clip line for edit benches: times on a shared 16 kHz mono file.
#[derive(Clone)]
pub struct Seg {
    pub start: f64,
    pub end: f64,
    pub holdout: bool,
    pub text: String,
}

/// Parse a `.tielist` (same columns as speech training).
pub fn read_tielist(path: &Path) -> Result<Vec<Seg>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            continue;
        }
        let (Ok(a), Ok(b)) = (f[2].parse::<f64>(), f[3].parse::<f64>()) else { continue };
        let Some(clean) = speech::clean_text(f[5]) else { continue };
        out.push(Seg { start: a, end: b, holdout: f[4] == "1", text: clean });
    }
    if out.is_empty() {
        Err("no usable lines in tielist".into())
    } else {
        Ok(out)
    }
}

/// Build training utterances by editing each segment's PCM, then featurising.
///
/// Edit-bench is an *experiment* path: it does **not** also run `stt_preprocess`
/// (that would double-apply when `edit_id` is `speed_090`). Production
/// `--train-speech` always preprocesses at load instead.
pub fn utts_for_edit(pcm16: &[f32], segs: &[Seg], edit_id: &str) -> Vec<crate::media::speech::Utt> {
    let mut all = Vec::new();
    for s in segs {
        let i0 = ((s.start * RATE as f64) as usize).min(pcm16.len());
        let i1 = ((s.end * RATE as f64) as usize).min(pcm16.len());
        if i1 <= i0 || i1 - i0 < RATE / 2 {
            continue;
        }
        let edited = edit_mono_16k(&pcm16[i0..i1], edit_id);
        if edited.len() < RATE / 2 || edited.len() > 16 * RATE {
            continue;
        }
        let (feat, t) = speech::features(&edited);
        let labels = speech::labels(&s.text);
        if t / 2 < labels.len() + 4 {
            continue;
        }
        let feats = feat.iter().map(|v| (v * 1000.0).round().clamp(-32767.0, 32767.0) as i16).collect();
        all.push(crate::media::speech::Utt {
            feats,
            t,
            labels,
            text: s.text.clone(),
            holdout: s.holdout,
            own: true,
        });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn train_preset_turns_on_voice_cleanup() {
        let fx = train_voice_fx();
        assert!(fx.highpass.is_some());
        assert!(fx.denoise.is_some());
        assert!(fx.comp.is_some());
        assert!(fx.gate.is_none(), "gate off until models train on gated audio");
        assert!(fx.declick.is_some());
        assert!(fx.space.is_none(), "train prep must not add space/fun FX");
    }

    #[test]
    fn speed_090_edit_matches_shared_stt_preprocess() {
        let pcm: Vec<f32> = (0..RATE).map(|i| (i as f32 * 0.02).sin() * 0.3).collect();
        let a = speech::stt_preprocess(&pcm);
        let edited = edit_mono_16k(&pcm, "speed_090");
        assert_eq!(edited, a);
        // ~0.9× → longer by 11/10.
        assert!((a.len() as f64 / pcm.len() as f64 - 1.1).abs() < 0.02);
    }

    #[test]
    fn clean_path_keeps_length_near_input() {
        // 1 s of 440 Hz at 48 kHz stereo + a little noise floor.
        let n = 48_000;
        let mut st = vec![0f32; n * 2];
        for i in 0..n {
            let t = i as f32 / 48_000.0;
            let v = (std::f32::consts::TAU * 440.0 * t).sin() * 0.2 + ((i % 97) as f32 / 97.0 - 0.5) * 0.01;
            st[i * 2] = v;
            st[i * 2 + 1] = v;
        }
        let out = clean_48k_to_16k(&st, train_voice_fx());
        assert!((out.len() as i32 - RATE as i32).abs() < 64, "got {} samples", out.len());
        assert!(out.iter().any(|v| v.abs() > 0.01), "signal should survive");
    }

    #[test]
    fn wav_round_trip_header() {
        let dir = std::env::temp_dir();
        let p = dir.join(format!("tie-prep-{}.wav", std::process::id()));
        let pcm = vec![0.0f32, 0.25, -0.25, 0.5];
        write_wav_mono_16k(&p, &pcm).unwrap();
        let (rate, ch, s) = crate::media::audiofile::decode(&p, &|_| {}).unwrap();
        assert_eq!((rate, ch), (16_000, 1));
        assert_eq!(s.len(), 4);
        assert!((s[1] - 0.25).abs() < 0.01);
        let _ = std::fs::remove_file(&p);
    }
}
