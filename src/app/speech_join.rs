// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Many short clips listened to as one sound. Whisper always works through
//! 30 seconds at a time, however little is in them, so clips one by one cost
//! a whole window each. Here the clips of a channel are put one after the
//! other (a short silence between, none where a clip was only split), heard
//! together, and every word is given back to the clip it was said in.

use crate::media::speech::Word;

const RATE: usize = 16_000;
/// Silence between two clips, so a word isn't run into the next clip's.
const GAP: f64 = 0.5;
/// Clips are joined up to about this long (seconds): memory stays small.
const MAX: f64 = 600.0;

/// Groups of clips to join, as index ranges: the same channel, up to `MAX`
/// (a longer clip is alone). `clips`: channel and length in seconds, in order.
pub fn groups(clips: &[(usize, f64)]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut len = 0.0;
    for (i, c) in clips.iter().enumerate() {
        match out.last_mut() {
            Some(g) if clips[g.start].0 == c.0 && len + GAP + c.1 <= MAX => {
                g.end = i + 1;
                len += GAP + c.1;
            }
            _ => {
                out.push(i..i + 1);
                len = c.1;
            }
        }
    }
    out
}

/// Clips joined into one sound (16 kHz mono).
#[derive(Default)]
pub struct Joined {
    pub pcm: Vec<f32>,
    /// Each clip's first sample and length.
    spans: Vec<(usize, usize)>,
}

impl Joined {
    /// Adds a clip; `follows`: it carries straight on from the last one (a
    /// clip split in two), so a word across the split stays whole.
    pub fn push(&mut self, pcm: &[f32], follows: bool) {
        if !follows && !self.spans.is_empty() {
            self.pcm.resize(self.pcm.len() + (GAP * RATE as f64) as usize, 0.0);
        }
        self.spans.push((self.pcm.len(), pcm.len()));
        self.pcm.extend_from_slice(pcm);
    }

    /// Which clip a word (seconds into `pcm`) was said in, and its start and
    /// end in that clip: the clip under its middle, or the nearest one.
    pub fn place(&self, w: &Word) -> Option<(usize, f64, f64)> {
        let mid = (w.start + w.end) / 2.0 * RATE as f64;
        let away = |s: &(usize, usize)| (s.0 as f64 - mid).max(mid - (s.0 + s.1) as f64).max(0.0);
        let (i, s) = self.spans.iter().enumerate().filter(|s| s.1 .1 > 0).min_by(|a, b| away(a.1).total_cmp(&away(b.1)))?;
        let (from, len) = (s.0 as f64 / RATE as f64, s.1 as f64 / RATE as f64);
        let a = (w.start - from).clamp(0.0, (len - 0.02).max(0.0));
        let b = (w.end - from).clamp(a, len);
        Some((i, a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(start: f64, end: f64) -> Word {
        Word { start, end, text: "w".into(), doubt: false }
    }

    #[test]
    fn clips_join_by_channel_up_to_ten_minutes() {
        assert_eq!(groups(&[(1, 2.0), (1, 3.0), (2, 1.0), (2, 599.0), (2, 1.0)]), [0..2, 2..3, 3..4, 4..5]);
        assert_eq!(groups(&[(1, 9000.0), (1, 1.0)]), [0..1, 1..2]);
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn words_go_back_to_their_clip() {
        let mut j = Joined::default();
        j.push(&vec![0.1; 2 * RATE], false); // 0 - 2
        j.push(&vec![0.1; RATE], false); // 2.5 - 3.5
        j.push(&vec![0.1; RATE], true); // 3.5 - 4.5 (split only)
        assert_eq!(j.pcm.len(), 4 * RATE + RATE / 2);
        let near = |w: Word, i: usize, a: f64, b: f64| {
            let g = j.place(&w).unwrap();
            assert!(g.0 == i && (g.1 - a).abs() < 1e-9 && (g.2 - b).abs() < 1e-9, "{g:?}");
        };
        near(word(0.5, 1.0), 0, 0.5, 1.0);
        near(word(1.8, 2.1), 0, 1.8, 2.0); // run over the end: cut there
        near(word(2.3, 2.9), 1, 0.0, 0.4);
        near(word(3.6, 4.0), 2, 0.1, 0.5);
        near(word(2.05, 2.15), 0, 1.98, 2.0); // in the silence: the nearest clip
        assert!(Joined::default().place(&word(0.0, 1.0)).is_none());
    }

    /// Real clips one by one against joined: TIEPHOID_WHISPER_MODEL=<ggml>
    /// TIEPHOID_WHISPER_CLIPS=<folder of wav + list.txt (name TAB text)>.
    #[test]
    #[ignore]
    fn joined_clips_against_one_by_one() {
        let (Some(mp), Some(dir)) = (std::env::var_os("TIEPHOID_WHISPER_MODEL"), std::env::var_os("TIEPHOID_WHISPER_CLIPS")) else { return };
        let dir = std::path::PathBuf::from(dir);
        let list = std::fs::read_to_string(dir.join("list.txt")).expect("list.txt");
        let clips: Vec<(Vec<f32>, String)> = list.lines().filter_map(|l| l.split_once('\t')).map(|(n, t)| (crate::media::speech::load_16k(&dir.join(format!("{n}.wav")), None).expect("wav"), t.to_string())).collect();
        let m = crate::media::whisper::Model::load(std::path::Path::new(&mp)).expect("model");
        let mut run = crate::app::whisper_models::Runner::new(&m);
        let no = std::sync::atomic::AtomicBool::new(false);
        let plain = |t: &str| -> Vec<String> { t.to_lowercase().replace('-', " ").split_whitespace().map(|w| w.chars().filter(|c| c.is_alphanumeric()).collect::<String>()).filter(|w| !w.is_empty()).collect() };
        // Word edits between what was said and what was heard.
        let edits = |a: &[String], b: &[String]| {
            let mut d: Vec<usize> = (0..=b.len()).collect();
            for i in 1..=a.len() {
                let mut prev = d[0];
                d[0] = i;
                for j in 1..=b.len() {
                    let v = (prev + (a[i - 1] != b[j - 1]) as usize).min(d[j] + 1).min(d[j - 1] + 1);
                    prev = std::mem::replace(&mut d[j], v);
                }
            }
            d[b.len()]
        };
        let total: usize = clips.iter().map(|c| plain(&c.1).len()).sum();
        for joined in [false, true] {
            let t0 = std::time::Instant::now();
            let mut heard = vec![String::new(); clips.len()];
            let per = if joined { clips.len() } else { 1 };
            for (g, part) in clips.chunks(per).enumerate() {
                let mut j = Joined::default();
                part.iter().for_each(|c| j.push(&c.0, false));
                for w in run.words(&j.pcm, "en", &no, &|_| {}) {
                    let (i, _, _) = j.place(&w).unwrap();
                    heard[g * per + i] += &format!("{} ", w.text);
                }
            }
            let e: usize = clips.iter().zip(&heard).map(|(c, h)| edits(&plain(&c.1), &plain(h))).sum();
            eprintln!("joined {joined}: {:.1} s, {e} of {total} words wrong ({:.1} %)", t0.elapsed().as_secs_f64(), e as f64 * 100.0 / total as f64);
            for (c, h) in clips.iter().zip(&heard).filter(|(c, h)| plain(&c.1) != plain(h)) {
                eprintln!("   said {:?}\n  heard {:?}", c.1, h.trim());
            }
        }
    }
}
