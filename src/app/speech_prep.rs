//! Training-only speech audio clean-up.
//!
//! Uses the same audio effects as the editor (`audiofx`, `denoise`,
//! `audiorepair`) to make speech clearer for ASR training. The cleaned
//! WAV is for `--train-speech` / `.tielist` only — it never writes into a
//! project, and export / the sequence stay untouched.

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
    if from == to || x.is_empty() {
        return x.to_vec();
    }
    let n = (x.len() as f64 * to as f64 / from as f64).round() as usize;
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

/// 16-bit mono WAV at 16 kHz (training / whisper.cpp friendly).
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

/// Load → clean with train preset → write 16 kHz mono WAV. Returns seconds.
pub fn prep_file(input: &Path, output: &Path, stream: Option<usize>) -> Result<f64, String> {
    let stereo = load_48k_stereo(input, stream)?;
    let fx = train_voice_fx();
    let pcm = clean_48k_to_16k(&stereo, fx);
    let secs = pcm.len() as f64 / RATE as f64;
    write_wav_mono_16k(output, &pcm)?;
    Ok(secs)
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
