// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Waveforms with the clip's effects (Preferences > Timeline > Effects in
//! waveforms), for the look only. Level changes (gain, fades, keyframes, the
//! channel's fader and level points) are drawn straight onto the file's
//! peaks; effects that change the sound itself (filters, noise reduction,
//! compressor, placed effects, the channel's effects) are rendered once per
//! change on a background thread, the clip run through them as the mixer
//! does, and their peaks drawn instead.

use super::audio::{Source, RATE};
use crate::media::audio::PEAK_BLOCK;
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

struct Job {
    clip: u64,
    sig: u64,
    src: Source,
}

/// Rendered peaks per clip, and the work that makes them.
#[derive(Default)]
pub struct FxWaves {
    /// Clip -> (signature it was made for, peaks per PEAK_BLOCK frames of the clip).
    done: HashMap<u64, (u64, Arc<Vec<u8>>)>,
    /// The newest signature asked for per clip (older jobs stop early).
    latest: Arc<Mutex<HashMap<u64, u64>>>,
    tx: Option<Sender<Job>>,
    rx: Option<Receiver<(u64, u64, Vec<u8>)>>,
}


impl FxWaves {
    /// Finished renders in. True if any came (draw again).
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        if let Some(rx) = &self.rx {
            while let Ok((clip, sig, peaks)) = rx.try_recv() {
                self.done.insert(clip, (sig, Arc::new(peaks)));
                any = true;
            }
        }
        any
    }

    /// Whether renders are still running (keep polling).
    pub fn busy(&self) -> bool {
        let latest = self.latest.lock().unwrap_or_else(|e| e.into_inner());
        latest.iter().any(|(c, s)| self.done.get(c).is_none_or(|d| d.0 != *s))
    }

    /// The rendered peaks for `clip` with effects `sig` (the last ones made
    /// stand in while a new render runs); `make` gives the clip's sound to
    /// render when it hasn't been asked for yet.
    pub fn get(&mut self, clip: u64, sig: u64, make: impl FnOnce() -> Option<Source>) -> Option<Arc<Vec<u8>>> {
        let asked = self.latest.lock().unwrap_or_else(|e| e.into_inner()).get(&clip).copied();
        if asked != Some(sig) && self.done.get(&clip).is_none_or(|d| d.0 != sig) {
            if let Some(src) = make() {
                self.latest.lock().unwrap_or_else(|e| e.into_inner()).insert(clip, sig);
                self.send(Job { clip, sig, src });
            }
        }
        self.done.get(&clip).map(|d| d.1.clone()).filter(|p| !p.is_empty())
    }

    fn send(&mut self, job: Job) {
        if self.tx.is_none() {
            let (tx, rx_jobs) = channel::<Job>();
            let (tx_done, rx) = channel();
            let latest = self.latest.clone();
            let ok = std::thread::Builder::new().name("tiephoid-wavefx".into()).spawn(move || {
                while let Ok(job) = rx_jobs.recv() {
                    if let Some(p) = render(job.src, &|| latest.lock().map(|l| l.get(&job.clip) == Some(&job.sig)).unwrap_or(false)) {
                        if tx_done.send((job.clip, job.sig, p)).is_err() {
                            return;
                        }
                    }
                }
            });
            if ok.is_err() {
                return;
            }
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }
}

/// The clip's sound through its effects, as peaks (None: given up, a newer
/// render is wanted).
fn render(mut src: Source, wanted: &dyn Fn() -> bool) -> Option<Vec<u8>> {
    const BLOCK: usize = PEAK_BLOCK * 19;
    let len = src.len.max(0) as usize;
    let mut peaks = Vec::with_capacity(len / PEAK_BLOCK + 1);
    let mut out = vec![0f32; BLOCK * 2];
    let mut tmp = vec![0i16; BLOCK * 2];
    let mut at = 0usize;
    while at < len {
        // (A panic in an effect, which shouldn't happen, leaves the plain waveform.)
        let n = (len - at).min(BLOCK);
        let o = &mut out[..n * 2];
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| src.read_fx(src.start + at as i64, &mut tmp, o))).is_err() {
            return Some(Vec::new()); // (done, nothing to show: the plain waveform)
        }
        for c in o.chunks(PEAK_BLOCK * 2) {
            let m = c.iter().fold(0f32, |m, v| m.max(v.abs()));
            peaks.push((m * 255.0).round().min(255.0) as u8);
        }
        at += n;
        // Every few seconds: still wanted?
        if (at / BLOCK).is_multiple_of(50) && !wanted() {
            return None;
        }
    }
    let _ = RATE;
    Some(peaks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::audio::Pcm;

    fn tone_source(fx: crate::app::audiofx::AudioFx) -> Source {
        let n = RATE as usize;
        let d: Vec<i16> = (0..n).flat_map(|i| {
            let v = ((std::f64::consts::TAU * 1000.0 * i as f64 / RATE as f64).sin() * 16000.0) as i16;
            [v, v]
        }).collect();
        Source { ramp: None, pcm: Arc::new(Pcm::from_samples(RATE, d)), start: 0, src_in: 0, len: n as i64, track: 0, fx, st: Default::default(), speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), regions: Vec::new(), env: Vec::new(), noise: None }
    }

    /// The rendered waveform is the sound after the effects: a high cut well
    /// below a 1 kHz tone flattens it; the plain tone keeps its height.
    #[test]
    fn rendered_waveform_follows_the_effects() {
        let wait = |w: &mut FxWaves, clip: u64, sig: u64, src: Source| -> Vec<u8> {
            let mut src = Some(src);
            let t0 = std::time::Instant::now();
            loop {
                w.poll();
                if let Some(p) = w.get(clip, sig, || src.take()).filter(|_| w.done.get(&clip).is_some_and(|d| d.0 == sig)) {
                    return p.to_vec();
                }
                assert!(t0.elapsed().as_secs() < 20, "no render");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        let mut w = FxWaves::default();
        let plain = wait(&mut w, 1, 11, tone_source(crate::app::audiofx::AudioFx { highpass: Some(20.0), ..Default::default() }));
        let cut = wait(&mut w, 2, 22, tone_source(crate::app::audiofx::AudioFx { lowpass: Some(200.0), ..Default::default() }));
        let mid = |p: &[u8]| p[p.len() / 2] as f32;
        assert!((mid(&plain) - 124.0).abs() < 8.0, "plain tone: {}", mid(&plain));
        assert!(mid(&cut) < mid(&plain) * 0.35, "high cut: {} vs {}", mid(&cut), mid(&plain));
        assert_eq!(plain.len(), RATE as usize / PEAK_BLOCK + 1);
    }
}
