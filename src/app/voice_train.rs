//! Voice-training stage 3: confirmed timeline lines → training pieces (source times).
//!
//! Pieces are `.tielist` rows: media path, stream, source start/end, holdout, text.
//! Stage 5 wires the Preferences Training page; this module only builds the list.

use super::captions::{is_training_material, Caption};
use super::editor::{Clip, Editor, TrackKind};
use crate::media::speech::{self, Word};
use std::path::{Path, PathBuf};

/// One usable training segment cut from a source file.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainPiece {
    pub path: PathBuf,
    /// Audio stream index in a video, or `-1` for a standalone audio file.
    pub stream: i64,
    pub src_start: f64,
    pub src_end: f64,
    pub holdout: bool,
    pub text: String,
    pub person: String,
}

/// Why a confirmed line did not become a piece.
#[derive(Clone, Debug, PartialEq)]
pub struct TrainSkip {
    pub start: f64,
    pub end: f64,
    pub reason: String,
}

/// Min / max piece length in source seconds (matches `speech::load_list`).
pub const MIN_SECS: f64 = 0.5;
pub const MAX_SECS: f64 = 16.0;

/// Strip a leading "Name: " speaker tag from caption text (export style).
pub fn strip_speaker_prefix(text: &str, names: &[String]) -> String {
    let t = text.trim();
    if let Some((a, rest)) = t.split_once(':') {
        if names.iter().any(|n| n.eq_ignore_ascii_case(a.trim())) {
            return rest.trim_start().to_string();
        }
    }
    t.to_string()
}

/// Text ready to learn, or None with a skip reason.
pub fn train_text(raw: &str, names: &[String]) -> Result<String, &'static str> {
    let t = strip_speaker_prefix(raw, names);
    if t.contains("(inaudible)") {
        return Err("contains (inaudible)");
    }
    if t.split_whitespace().any(|w| w.contains('*') || w == "…" || w == "...") {
        return Err("censored or incomplete words");
    }
    if t.chars().any(|c| c.is_ascii_digit()) {
        return Err("numbers need spelling out");
    }
    match speech::clean_text(&t) {
        Some(c) if !c.is_empty() => Ok(c),
        Some(_) => Err("nothing left after cleaning"),
        None => Err("numbers need spelling out"),
    }
}

/// Word times that fall inside a caption (by mid-time), sorted.
fn words_in_range(words: &[Word], a: f64, b: f64) -> Vec<&Word> {
    let mut v: Vec<&Word> = words.iter().filter(|w| {
        let mid = (w.start + w.end) * 0.5;
        mid >= a - 1e-6 && mid <= b + 1e-6
    }).collect();
    v.sort_by(|x, y| x.start.total_cmp(&y.start));
    v
}

/// Split a long span into ≤ MAX_SECS pieces at the largest pause between words.
fn split_long(src_a: f64, src_b: f64, word_src: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut spans = vec![(src_a, src_b)];
    let mut out = Vec::new();
    while let Some((a, b)) = spans.pop() {
        if b - a <= MAX_SECS + 1e-9 {
            out.push((a, b));
            continue;
        }
        // Largest gap between word ends/starts inside (a, b).
        let inside: Vec<&(f64, f64)> = word_src.iter().filter(|(s, e)| *e > a && *s < b).collect();
        let mut best: Option<(f64, f64)> = None; // (gap, cut)
        for w in inside.windows(2) {
            let gap = w[1].0 - w[0].1;
            let cut = (w[0].1 + w[1].0) * 0.5;
            if cut > a + MIN_SECS && cut < b - MIN_SECS {
                if best.map_or(true, |(g, _)| gap > g) {
                    best = Some((gap, cut));
                }
            }
        }
        match best {
            Some((_, cut)) => {
                spans.push((cut, b));
                spans.push((a, cut));
            }
            None => {
                // No pause: hard split in the middle (still between ends).
                let cut = (a + b) * 0.5;
                spans.push((cut, b));
                spans.push((a, cut));
            }
        }
    }
    out.sort_by(|x, y| x.0.total_cmp(&y.0));
    out
}

/// Join neighbouring short pieces for the same person / file / stream when the gap is small.
fn join_short(mut pieces: Vec<TrainPiece>) -> Vec<TrainPiece> {
    pieces.sort_by(|a, b| {
        a.path.cmp(&b.path).then(a.stream.cmp(&b.stream)).then(a.person.cmp(&b.person)).then(a.src_start.total_cmp(&b.src_start))
    });
    let mut out: Vec<TrainPiece> = Vec::new();
    for p in pieces {
        if let Some(last) = out.last_mut() {
            let same = last.path == p.path && last.stream == p.stream && last.person == p.person && !last.holdout && !p.holdout;
            let gap = p.src_start - last.src_end;
            let joined = last.src_end.max(p.src_end) - last.src_start;
            if same && gap >= 0.0 && gap < 0.35 && joined <= MAX_SECS {
                last.src_end = last.src_end.max(p.src_end);
                if !p.text.is_empty() {
                    if !last.text.is_empty() {
                        last.text.push(' ');
                    }
                    last.text.push_str(&p.text);
                }
                continue;
            }
        }
        out.push(p);
    }
    out
}

fn media_path(ed: &Editor, media_id: u64) -> Option<PathBuf> {
    ed.media.iter().find(|m| m.id == media_id).map(|m| m.info.path.clone())
}

fn stream_index(stream: usize) -> i64 {
    stream as i64
}

/// Clip on a speech track covering timeline `t`, usable for training (forward, moving).
fn clip_at(ed: &Editor, t: f64, prefer_track: Option<usize>) -> Option<&Clip> {
    let speech = ed.speech_tracks();
    let ok = |c: &Clip| {
        c.kind == TrackKind::Audio
            && c.speed > 0.0
            && !c.reverse
            && t >= c.start - 1e-9
            && t < c.end() + 1e-9
            && (speech.is_empty() || speech.contains(&c.track))
    };
    if let Some(tr) = prefer_track {
        if let Some(c) = ed.clips.iter().find(|c| c.track == tr && ok(c)) {
            return Some(c);
        }
    }
    ed.clips.iter().find(|c| ok(c))
}

fn prefer_track_for(ed: &Editor, cap: &Caption) -> Option<usize> {
    if !cap.who.is_empty() {
        return (0..ed.tracks.len()).find(|&t| {
            ed.tracks[t].kind == TrackKind::Audio && ed.speaker_name(t).eq_ignore_ascii_case(&cap.who)
        });
    }
    ed.speech_tracks().into_iter().next()
}

/// Confirmed lines → training pieces + skip reasons (no file I/O).
pub fn pieces_from_timeline(ed: &Editor) -> (Vec<TrainPiece>, Vec<TrainSkip>) {
    let names = ed.speaker_names();
    let mut raw: Vec<TrainPiece> = Vec::new();
    let mut skips: Vec<TrainSkip> = Vec::new();
    // Source ranges already claimed per (media, stream), tagged with person — for cross-talk.
    let mut claimed: Vec<(u64, usize, f64, f64, String)> = Vec::new();

    for cap in ed.captions.iter().filter(|c| is_training_material(c)) {
        let person = ed.training_person_for(cap);
        let text = match train_text(&cap.text, &names) {
            Ok(t) => t,
            Err(reason) => {
                skips.push(TrainSkip { start: cap.start, end: cap.end, reason: reason.into() });
                continue;
            }
        };
        let prefer = prefer_track_for(ed, cap);
        let Some(clip) = clip_at(ed, (cap.start + cap.end) * 0.5, prefer) else {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "no forward speech clip under the line".into() });
            continue;
        };
        // Ends: clamp to the clip; map through src_at (speed changes / cuts).
        let tl_a = cap.start.clamp(clip.start, clip.end());
        let tl_b = cap.end.clamp(clip.start, clip.end());
        if tl_b - tl_a < 1e-3 {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "line falls outside its clip".into() });
            continue;
        }
        let mut src_a = clip.src_at(tl_a);
        let mut src_b = clip.src_at(tl_b);
        if src_b < src_a {
            std::mem::swap(&mut src_a, &mut src_b);
        }
        // Prefer word edges when word times exist for this span.
        let ws = words_in_range(&ed.words, tl_a, tl_b);
        let word_src: Vec<(f64, f64)> = ws
            .iter()
            .map(|w| {
                let sa = clip.src_at(w.start.clamp(clip.start, clip.end()));
                let sb = clip.src_at(w.end.clamp(clip.start, clip.end()));
                if sa <= sb { (sa, sb) } else { (sb, sa) }
            })
            .collect();
        if let (Some(first), Some(last)) = (word_src.first(), word_src.last()) {
            src_a = first.0;
            src_b = last.1;
        }
        if src_b - src_a < MIN_SECS {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "shorter than 0.5 s in the source".into() });
            continue;
        }
        // Cross-talk: another person's claimed source range overlaps.
        let overlap_other = claimed.iter().any(|(m, st, a, b, who)| {
            *m == clip.media && *st == clip.stream && who != &person && src_a < *b && *a < src_b
        });
        if overlap_other {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "another person on the same channel".into() });
            continue;
        }
        let Some(path) = media_path(ed, clip.media) else {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "media file path missing".into() });
            continue;
        };
        let stream = stream_index(clip.stream);
        for (a, b) in split_long(src_a, src_b, &word_src) {
            if b - a < MIN_SECS {
                continue;
            }
            claimed.push((clip.media, clip.stream, a, b, person.clone()));
            raw.push(TrainPiece {
                path: path.clone(),
                stream,
                src_start: a,
                src_end: b,
                holdout: false,
                text: text.clone(),
                person: person.clone(),
            });
        }
    }
    let pieces = join_short(raw).into_iter().filter(|p| p.src_end - p.src_start >= MIN_SECS && p.src_end - p.src_start <= MAX_SECS + 1e-6).collect();
    (pieces, skips)
}

/// Format pieces as `.tielist` text (TAB-separated).
pub fn to_tielist(pieces: &[TrainPiece]) -> String {
    let mut s = String::new();
    for p in pieces {
        s.push_str(&format!(
            "{}\t{}\t{:.6}\t{:.6}\t{}\t{}\n",
            p.path.display(),
            p.stream,
            p.src_start,
            p.src_end,
            if p.holdout { 1 } else { 0 },
            p.text
        ));
    }
    s
}

/// Write a `.tielist` beside `dir` (creates the folder). Returns path + skip summary.
pub fn write_timeline_list(ed: &Editor, dir: &Path, name: &str) -> Result<(PathBuf, usize, usize, String), String> {
    let (pieces, skips) = pieces_from_timeline(ed);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = dir.join(if name.ends_with(".tielist") { name.to_string() } else { format!("{name}.tielist") });
    crate::app::safe_write::write_atomic(&path, to_tielist(&pieces)).map_err(|e| e.to_string())?;
    let mut summary = format!("{} piece(s)", pieces.len());
    if !skips.is_empty() {
        summary.push_str(&format!(", {} skipped", skips.len()));
        let mut reasons: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for s in &skips {
            *reasons.entry(s.reason.as_str()).or_default() += 1;
        }
        for (r, n) in reasons {
            summary.push_str(&format!("; {n}× {r}"));
        }
    }
    Ok((path, pieces.len(), skips.len(), summary))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::captions::Caption;
    use crate::app::editor::{Editor, TrackKind};
    use crate::app::prefs::VoicePerson;

    fn audio_clip(ed: &mut Editor, track: usize, start: f64, dur: f64, in_point: f64, speed: f64) -> u64 {
        let media = ed.media.first().map(|m| m.id).unwrap_or(1);
        let id = ed.new_id();
        ed.clips.push(Clip {
            speed,
            reverse: false,
            keep_pitch: false,
            keys: Vec::new(),
            social_keys: Vec::new(),
            hl: (0, 0, 0.0, 0),
            stab: None,
            ramp: Vec::new(),
            id,
            media,
            stream: 0,
            track,
            start,
            in_point,
            dur,
            src_len: 600.0,
            link: 0,
            label: String::new(),
            kind: TrackKind::Audio,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf: Default::default(),
        });
        id
    }

    fn add_wav(ed: &mut Editor, id: u64, path: &str) {
        use crate::app::editor::MediaItem;
        use crate::media::{Container, MediaInfo};
        ed.media.push(MediaItem {
            id,
            info: MediaInfo {
                path: PathBuf::from(path),
                container: Container::Wav,
                file_size: 0,
                duration: 60.0,
                title: String::new(),
                streams: Vec::new(),
            },
            enabled: Vec::new(),
            in_library: true,
            folder: None,
        });
    }

    #[test]
    fn train_text_strips_name_and_rejects_digits_and_inaudible() {
        let names = vec!["Alice".into()];
        assert_eq!(train_text("Alice: hello there", &names).unwrap(), "hello there");
        assert!(train_text("see you at 5", &names).unwrap_err().contains("numbers"));
        assert!(train_text("say (inaudible) now", &names).unwrap_err().contains("inaudible"));
    }

    #[test]
    fn speed_change_maps_timeline_to_source() {
        let mut ed = Editor::default();
        let t = (0..ed.tracks.len()).find(|&i| ed.tracks[i].kind == TrackKind::Audio).unwrap();
        ed.tracks[t].cc = true;
        ed.tracks[t].label = "Mic".into();
        // 2× speed: 1 s on the timeline is 2 s of source from in_point 10.
        audio_clip(&mut ed, t, 0.0, 4.0, 10.0, 2.0);
        ed.voice_people = vec![VoicePerson { id: "p1".into(), name: "Alice".into(), language: "en".into() }];
        ed.voice_channels = vec![("Mic".into(), "p1".into())];
        crate::app::voice_people::apply_channel_people_to_tracks(&mut ed.tracks, &ed.voice_people.clone(), &ed.voice_channels.clone());
        ed.captions.push(Caption {
            start: 1.0,
            end: 2.0,
            text: "hello there".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: true,
            who: String::new(),
        });
        add_wav(&mut ed, 1, "C:/voices/alice.wav");
        if let Some(c) = ed.clips.last_mut() {
            c.media = 1;
        }
        let (pieces, skips) = pieces_from_timeline(&ed);
        assert!(skips.is_empty(), "{skips:?}");
        assert_eq!(pieces.len(), 1, "{pieces:?}");
        // Timeline 1..2 at 2× from in 10 → source 12..14.
        assert!((pieces[0].src_start - 12.0).abs() < 1e-6, "{:?}", pieces[0]);
        assert!((pieces[0].src_end - 14.0).abs() < 1e-6, "{:?}", pieces[0]);
        assert_eq!(pieces[0].person, "Alice");
        assert_eq!(pieces[0].text, "hello there");
    }

    #[test]
    fn cut_clip_still_maps_each_piece() {
        let mut ed = Editor::default();
        let t = (0..ed.tracks.len()).find(|&i| ed.tracks[i].kind == TrackKind::Audio).unwrap();
        ed.tracks[t].cc = true;
        // Two halves after a cut: same source continuity.
        audio_clip(&mut ed, t, 0.0, 2.0, 0.0, 1.0);
        audio_clip(&mut ed, t, 2.0, 2.0, 2.0, 1.0);
        add_wav(&mut ed, 1, "mic.wav");
        for c in &mut ed.clips {
            c.media = 1;
        }
        ed.captions.push(Caption {
            start: 0.5,
            end: 1.5,
            text: "first half".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: true,
            who: String::new(),
        });
        ed.captions.push(Caption {
            start: 2.5,
            end: 3.5,
            text: "second half".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: true,
            who: String::new(),
        });
        let (pieces, skips) = pieces_from_timeline(&ed);
        assert!(skips.is_empty(), "{skips:?}");
        assert_eq!(pieces.len(), 2);
        assert!((pieces[0].src_start - 0.5).abs() < 1e-6);
        assert!((pieces[1].src_start - 2.5).abs() < 1e-6);
    }

    #[test]
    fn reverse_and_unconfirmed_are_skipped() {
        let mut ed = Editor::default();
        let t = (0..ed.tracks.len()).find(|&i| ed.tracks[i].kind == TrackKind::Audio).unwrap();
        ed.tracks[t].cc = true;
        let id = audio_clip(&mut ed, t, 0.0, 3.0, 0.0, 1.0);
        ed.clips.iter_mut().find(|c| c.id == id).unwrap().reverse = true;
        add_wav(&mut ed, 1, "mic.wav");
        ed.clips[0].media = 1;
        ed.captions.push(Caption {
            start: 0.5,
            end: 1.5,
            text: "backwards".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: true,
            who: String::new(),
        });
        ed.captions.push(Caption {
            start: 0.5,
            end: 1.5,
            text: "not yet".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: false,
            who: String::new(),
        });
        let (pieces, skips) = pieces_from_timeline(&ed);
        assert!(pieces.is_empty());
        assert!(skips.iter().any(|s| s.reason.contains("forward")));
    }

    #[test]
    fn tielist_round_trips_columns() {
        let pieces = vec![TrainPiece {
            path: PathBuf::from("a.wav"),
            stream: -1,
            src_start: 1.25,
            src_end: 3.5,
            holdout: false,
            text: "hello world".into(),
            person: "Alice".into(),
        }];
        let text = to_tielist(&pieces);
        assert_eq!(text, "a.wav\t-1\t1.250000\t3.500000\t0\thello world\n");
    }
}
