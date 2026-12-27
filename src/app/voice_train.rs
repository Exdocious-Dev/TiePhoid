// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
            if same && (0.0..0.35).contains(&gap) && joined <= MAX_SECS {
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

/// Clip on track `tr` covering timeline `t`, usable for training (forward, moving).
fn clip_at(ed: &Editor, t: f64, tr: usize) -> Option<&Clip> {
    ed.clips.iter().find(|c| c.track == tr && c.kind == TrackKind::Audio && c.speed > 0.0 && !c.reverse && t >= c.start - 1e-9 && t < c.end() + 1e-9)
}

/// The channel a line's speaker is heard on: the one named after them or linked to them in
/// Preferences; with nobody named (or nothing matching) the speech channel, if there is only one.
fn track_for(ed: &Editor, cap: &Caption) -> Option<usize> {
    let audio = |t: &usize| ed.tracks[*t].kind == TrackKind::Audio;
    if let Some(t) = ed.channel_by_id(cap.chan).or_else(|| ed.channel_by_id(cap.heard)) {
        return Some(t);
    }
    if !cap.who.is_empty() {
        let id = ed.voice_people.iter().find(|p| p.name.eq_ignore_ascii_case(&cap.who)).map(|p| p.id.as_str());
        let named = (0..ed.tracks.len()).filter(audio).find(|&t| ed.speaker_name(t).eq_ignore_ascii_case(&cap.who));
        let linked = || (0..ed.tracks.len()).filter(audio).find(|&t| id.is_some_and(|id| ed.tracks[t].person == id));
        if let Some(t) = named.or_else(linked) {
            return Some(t);
        }
    }
    let mut tracks = ed.speech_tracks();
    if tracks.is_empty() {
        tracks = (0..ed.tracks.len()).filter(audio).filter(|t| ed.clips.iter().any(|c| c.track == *t)).collect();
    }
    if tracks.len() == 1 || cap.who.is_empty() { tracks.first().copied() } else { None }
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
        let Some(track) = track_for(ed, cap) else {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "don't know which channel the speaker is on (link it in Preferences)".into() });
            continue;
        };
        let Some(clip) = clip_at(ed, (cap.start + cap.end) * 0.5, track) else {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "no forward speech clip under the line".into() });
            continue;
        };
        // Ends: clamp to the clip; map through src_at (speed changes / cuts).
        let tl_a = cap.start.clamp(clip.start, clip.end());
        let tl_b = cap.end.clamp(clip.start, clip.end());
        if cap.start < clip.start - 0.3 || cap.end > clip.end() + 0.3 {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "the line runs past its clip".into() });
            continue;
        }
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
        if src_b - src_a > MAX_SECS {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "longer than 16 s (split the line)".into() });
            continue;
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
            // Both voices are in it: the other person's piece can't be used either.
            let path = media_path(ed, clip.media);
            let st = stream_index(clip.stream);
            raw.retain(|p| !(Some(&p.path) == path.as_ref() && p.stream == st && p.person != person && src_a < p.src_end && p.src_start < src_b));
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "another person on the same channel".into() });
            continue;
        }
        let Some(path) = media_path(ed, clip.media) else {
            skips.push(TrainSkip { start: cap.start, end: cap.end, reason: "media file path missing".into() });
            continue;
        };
        let stream = stream_index(clip.stream);
        claimed.push((clip.media, clip.stream, src_a, src_b, person.clone()));
        raw.push(TrainPiece { path, stream, src_start: src_a, src_end: src_b, holdout: false, text, person });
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

/// Rough speech-onset times from 16 kHz mono: rising energy above a local floor.
pub fn speech_onsets(pcm16: &[f32], min_gap: f64) -> Vec<f64> {
    const WIN: usize = 400; // 25 ms
    const HOP: usize = 160; // 10 ms
    if pcm16.len() < WIN * 2 {
        return Vec::new();
    }
    let mut energy = Vec::new();
    let mut i = 0;
    while i + WIN <= pcm16.len() {
        let e: f32 = pcm16[i..i + WIN].iter().map(|x| x * x).sum::<f32>() / WIN as f32;
        energy.push(e.sqrt());
        i += HOP;
    }
    if energy.is_empty() {
        return Vec::new();
    }
    let mut sorted = energy.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let floor = sorted[sorted.len() / 10].max(1e-5);
    let thr = floor * 4.0;
    let mut onsets = Vec::new();
    let mut last = -min_gap;
    let mut was = false;
    for (k, &e) in energy.iter().enumerate() {
        let speak = e >= thr;
        let t = k as f64 * HOP as f64 / speech::RATE as f64;
        if speak && !was && t - last >= min_gap {
            onsets.push(t);
            last = t;
        }
        was = speak;
    }
    onsets
}

/// Best constant shift (caption time + offset ≈ onset) in about ±1.5 s.
/// Returns None when there is too little to judge.
pub fn estimate_caption_offset(pcm16: &[f32], caps: &[Caption]) -> Option<(f64, String)> {
    let starts: Vec<f64> = caps.iter().filter(|c| !c.text.trim().is_empty()).map(|c| c.start).collect();
    if starts.len() < 2 {
        return None;
    }
    let onsets = speech_onsets(pcm16, 0.25);
    if onsets.len() < 2 {
        return None;
    }
    let mut best = (0.0_f64, f64::INFINITY);
    let mut o = -1.5;
    while o <= 1.5 + 1e-9 {
        let mut cost = 0.0;
        for &s in &starts {
            let t = s + o;
            let d = onsets.iter().map(|u| (u - t).abs()).fold(f64::INFINITY, f64::min);
            cost += d.min(0.75);
        }
        if cost < best.1 {
            best = (o, cost);
        }
        o += 0.05;
    }
    let mean = best.1 / starts.len() as f64;
    if mean > 0.45 {
        return Some((0.0, format!("timing looks loose (mean {mean:.2} s), so it was left alone; check the transcription")));
    }
    if best.0.abs() >= 0.15 {
        Some((best.0, format!("transcription looks about {:+.2} s off; times will be shifted", best.0)))
    } else {
        Some((0.0, "timing looks close enough".into()))
    }
}

/// Apply a constant time shift to captions (for file imports that are early/late).
pub fn shift_captions(caps: &mut [Caption], offset: f64) {
    if offset.abs() < 1e-9 {
        return;
    }
    for c in caps {
        c.start = (c.start + offset).max(0.0);
        c.end = (c.end + offset).max(c.start + 0.05);
    }
}

/// Build pieces from a media file + its captions (already timed in file time).
/// `stream` is `-1` for a plain audio file.
pub fn pieces_from_file(path: &Path, stream: i64, caps: &[Caption], person: &str, names: &[String]) -> (Vec<TrainPiece>, Vec<TrainSkip>) {
    let mut pieces = Vec::new();
    let mut skips = Vec::new();
    for cap in caps.iter().filter(|c| is_training_material(c)) {
        let text = match train_text(&cap.text, names) {
            Ok(t) => t,
            Err(reason) => {
                skips.push(TrainSkip { start: cap.start, end: cap.end, reason: reason.into() });
                continue;
            }
        };
        let (a, b) = (cap.start, cap.end);
        if b - a < MIN_SECS {
            skips.push(TrainSkip { start: a, end: b, reason: "shorter than 0.5 s".into() });
            continue;
        }
        if b - a > MAX_SECS {
            skips.push(TrainSkip { start: a, end: b, reason: "longer than 16 s (split the line)".into() });
            continue;
        }
        pieces.push(TrainPiece { path: path.to_path_buf(), stream, src_start: a, src_end: b, holdout: false, text, person: person.to_string() });
    }
    (join_short(pieces), skips)
}

/// Load 16 kHz mono for timing checks (CPU only; no GPU).
pub fn load_16k_for_timing(path: &Path, stream: Option<usize>) -> Result<Vec<f32>, String> {
    speech::load_16k(path, stream)
}

fn skip_summary(skips: &[TrainSkip]) -> String {
    if skips.is_empty() {
        return String::new();
    }
    let mut reasons: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for s in skips {
        *reasons.entry(s.reason.as_str()).or_default() += 1;
    }
    let mut out = format!(", {} skipped", skips.len());
    for (r, n) in reasons {
        out.push_str(&format!("; {n}× {r}"));
    }
    out
}

/// Add pieces to a `.tielist` (made if it isn't there). A line already in it for the same
/// stretch of the same sound is replaced; everything else (other projects') is kept.
pub fn append_pieces(path: &Path, pieces: &[TrainPiece]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let old = if path.exists() { std::fs::read_to_string(path).map_err(|e| e.to_string())? } else { String::new() };
    let mut body = lines_not_in(&old, pieces);
    body.push_str(&to_tielist(pieces));
    crate::app::safe_write::write_atomic(path, body).map_err(|e| e.to_string())
}

/// The rows of a `.tielist` text that are not for a stretch of sound one of `pieces` covers.
fn lines_not_in(old: &str, pieces: &[TrainPiece]) -> String {
    let mut body = String::new();
    for line in old.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let again = f.len() >= 4
            && pieces.iter().any(|p| {
                let (Ok(a), Ok(b)) = (f[2].parse::<f64>(), f[3].parse::<f64>()) else { return false };
                f[0] == p.path.display().to_string() && f[1] == p.stream.to_string() && a < p.src_end - 0.05 && p.src_start < b - 0.05
            });
        if !again {
            body.push_str(line);
            body.push('\n');
        }
    }
    body
}

/// The training list of one project: `project-<16 hex digits of its path>.tielist`.
pub fn project_list_name(project: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in project.display().to_string().to_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("project-{h:016x}.tielist")
}

/// Keep a project's training list the same as its confirmed lines: the whole file is
/// made again from them (a line no longer confirmed leaves it), written only when it
/// changed, and removed when nothing is confirmed. The same stretches leave the older
/// `from-timeline.tielist`, so nothing counts twice. Returns how many pieces it holds and
/// whether anything on disk changed.
pub fn sync_project_list(ed: &Editor, dir: &Path, project: &Path) -> Result<(usize, bool), String> {
    let (pieces, _) = pieces_from_timeline(ed);
    let path = dir.join(project_list_name(project));
    let body = to_tielist(&pieces);
    let old = std::fs::read_to_string(&path).ok();
    let mut changed = false;
    if pieces.is_empty() {
        if old.is_some() {
            std::fs::remove_file(&path).map_err(|e| e.to_string())?;
            changed = true;
        }
    } else if old.as_deref() != Some(body.as_str()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        crate::app::safe_write::write_atomic(&path, body).map_err(|e| e.to_string())?;
        changed = true;
    }
    let older = dir.join("from-timeline.tielist");
    if !pieces.is_empty() {
        if let Ok(text) = std::fs::read_to_string(&older) {
            let kept = lines_not_in(&text, &pieces);
            if kept.lines().count() != text.lines().count() {
                if kept.trim().is_empty() {
                    std::fs::remove_file(&older).map_err(|e| e.to_string())?;
                } else {
                    crate::app::safe_write::write_atomic(&older, kept).map_err(|e| e.to_string())?;
                }
                changed = true;
            }
        }
    }
    Ok((pieces.len(), changed))
}

/// Total minutes of source audio listed under `dir` (`*.tielist`).
pub fn training_minutes(dir: &Path) -> f64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0.0 };
    let mut secs = 0.0;
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("tielist") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        for line in text.lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 6 {
                continue;
            }
            let (Ok(a), Ok(b)) = (f[2].parse::<f64>(), f[3].parse::<f64>()) else { continue };
            if b > a {
                secs += b - a;
            }
        }
    }
    secs / 60.0
}

/// Usual training folder beside preferences.
pub fn training_dir() -> Option<PathBuf> {
    super::prefs::config_dir().map(|d| d.join("training"))
}

/// Check a file + .srt for timing, optionally shift, append pieces for `person`.
/// Confirms every imported line first (file imports start unconfirmed).
pub fn add_file_material(media: &Path, stream: i64, srt: &Path, person: &str, apply_shift: bool) -> Result<String, String> {
    let text = std::fs::read_to_string(srt).map_err(|e| format!("{}: {e}", srt.display()))?;
    let vtt = srt.extension().is_some_and(|e| e.eq_ignore_ascii_case("vtt"));
    let mut caps = if vtt { super::captions::from_vtt(&text) } else { super::captions::from_srt(&text) };
    // A video: its first sound.
    let stream = match crate::media::probe(media) {
        Ok(i) if stream < 0 && i.video().is_some() => i.audio().next().map(|s| s.index as i64).ok_or("that video has no sound")?,
        _ => stream,
    };
    if caps.is_empty() {
        return Err("no lines in that transcription".into());
    }
    for c in &mut caps {
        c.confirmed = true;
        if c.who.is_empty() {
            c.who = person.to_string();
        }
    }
    let st = if stream >= 0 { Some(stream as usize) } else { None };
    let pcm = load_16k_for_timing(media, st)?;
    let mut note = String::new();
    if let Some((off, msg)) = estimate_caption_offset(&pcm, &caps) {
        note = msg;
        if apply_shift && off.abs() >= 0.15 {
            shift_captions(&mut caps, off);
        }
    }
    let (pieces, skips) = pieces_from_file(media, stream, &caps, person, &[person.to_string()]);
    let dir = training_dir().ok_or("no settings folder")?;
    let list = dir.join("from-files.tielist");
    append_pieces(&list, &pieces)?;
    Ok(format!(
        "{} piece(s) from {}{}\n{}",
        pieces.len(),
        media.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        skip_summary(&skips),
        if note.is_empty() { "Timing not judged (need more lines)".into() } else { note }
    ))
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
            heard: 0, chan: 0, who: String::new(),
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
            heard: 0, chan: 0, who: String::new(),
        });
        ed.captions.push(Caption {
            start: 2.5,
            end: 3.5,
            text: "second half".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: true,
            heard: 0, chan: 0, who: String::new(),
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
            heard: 0, chan: 0, who: String::new(),
        });
        ed.captions.push(Caption {
            start: 0.5,
            end: 1.5,
            text: "not yet".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: false,
            heard: 0, chan: 0, who: String::new(),
        });
        let (pieces, skips) = pieces_from_timeline(&ed);
        assert!(pieces.is_empty());
        assert!(skips.iter().any(|s| s.reason.contains("forward")));
    }

    #[test]
    fn lists_keep_other_projects_and_replace_repeats() {
        let dir = std::env::temp_dir().join(format!("tie-list-{}", std::process::id()));
        let list = dir.join("a.tielist");
        let p = |path: &str, a: f64, b: f64, text: &str| TrainPiece { path: path.into(), stream: 0, src_start: a, src_end: b, holdout: false, text: text.into(), person: "Al".into() };
        append_pieces(&list, &[p("one.wav", 1.0, 2.0, "first"), p("one.wav", 2.0, 3.0, "second")]).unwrap();
        append_pieces(&list, &[p("two.wav", 1.0, 2.0, "other project")]).unwrap();
        append_pieces(&list, &[p("one.wav", 1.1, 2.0, "put right")]).unwrap();
        let t = std::fs::read_to_string(&list).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(t.contains("other project") && t.contains("second") && t.contains("put right") && !t.contains("first"), "{t}");
    }

    #[test]
    fn a_projects_list_follows_its_confirmed_lines() {
        let dir = std::env::temp_dir().join(format!("tie-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut ed = Editor::default();
        let t = (0..ed.tracks.len()).find(|&i| ed.tracks[i].kind == TrackKind::Audio).unwrap();
        ed.tracks[t].cc = true;
        audio_clip(&mut ed, t, 0.0, 8.0, 0.0, 1.0);
        add_wav(&mut ed, 1, "mic.wav");
        ed.clips[0].media = 1;
        let cap = |a: f64, text: &str| Caption { start: a, end: a + 1.5, text: text.into(), top: false, color: 0, check: false, confirmed: true, heard: 0, chan: 0, who: String::new() };
        ed.captions = vec![cap(0.5, "first line"), cap(4.0, "second line")];
        // An older list from "Add to training list": the same stretch goes, another stays.
        std::fs::create_dir_all(&dir).unwrap();
        let older = dir.join("from-timeline.tielist");
        std::fs::write(&older, "mic.wav\t0\t0.5\t2\t0\tfirst line\nother.wav\t0\t1\t2\t0\tkept\n").unwrap();
        let project = Path::new("C:/Projects/Talk.tie");
        let list = dir.join(project_list_name(project));
        assert_eq!(sync_project_list(&ed, &dir, project).unwrap(), (2, true));
        assert_eq!(std::fs::read_to_string(&list).unwrap().lines().count(), 2);
        let old_left = std::fs::read_to_string(&older).unwrap();
        assert!(old_left.contains("kept") && !old_left.contains("first line"), "{old_left}");
        // Nothing changed: nothing written.
        assert_eq!(sync_project_list(&ed, &dir, project).unwrap(), (2, false));
        // A line taken back leaves the list; none left removes it.
        ed.captions[1].confirmed = false;
        assert_eq!(sync_project_list(&ed, &dir, project).unwrap(), (1, true));
        assert!(!std::fs::read_to_string(&list).unwrap().contains("second line"));
        ed.captions[0].confirmed = false;
        assert_eq!(sync_project_list(&ed, &dir, project).unwrap(), (0, true));
        assert!(!list.exists());
        assert_ne!(project_list_name(project), project_list_name(Path::new("C:/Projects/Other.tie")));
        assert_eq!(project_list_name(project), project_list_name(Path::new("c:/projects/talk.tie")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_line_is_left_out_not_taught_twice() {
        let cap = |a: f64, b: f64| Caption { start: a, end: b, text: "one two three".into(), top: false, color: 0, check: false, confirmed: true, heard: 0, chan: 0, who: String::new() };
        let (pieces, skips) = pieces_from_file(Path::new("a.wav"), -1, &[cap(0.0, 20.0), cap(21.0, 24.0)], "Al", &[]);
        assert_eq!((pieces.len(), skips.len()), (1, 1));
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

    #[test]
    fn half_second_shift_is_noticed_and_corrected() {
        // Synthetic speech bursts at 1.0, 3.0, 5.0 s; captions written 0.5 s late.
        let rate = speech::RATE;
        let mut pcm = vec![0.0f32; rate * 7];
        for &t in &[1.0, 3.0, 5.0] {
            let i0 = (t * rate as f64) as usize;
            for i in i0..i0 + rate / 5 {
                pcm[i] = 0.4;
            }
        }
        let caps = vec![
            Caption { start: 1.5, end: 2.2, text: "one".into(), top: false, color: 0, check: false, confirmed: true, heard: 0, chan: 0, who: String::new() },
            Caption { start: 3.5, end: 4.2, text: "two".into(), top: false, color: 0, check: false, confirmed: true, heard: 0, chan: 0, who: String::new() },
            Caption { start: 5.5, end: 6.2, text: "three".into(), top: false, color: 0, check: false, confirmed: true, heard: 0, chan: 0, who: String::new() },
        ];
        let (off, note) = estimate_caption_offset(&pcm, &caps).expect("offset");
        assert!(off < -0.25 && off > -0.75, "off={off} note={note}");
        let mut fixed = caps.clone();
        shift_captions(&mut fixed, off);
        assert!((fixed[0].start - 1.0).abs() < 0.2, "{:?}", fixed[0]);
        let (pieces, skips) = pieces_from_file(Path::new("talk.wav"), -1, &fixed, "Alice", &[]);
        assert!(skips.is_empty(), "{skips:?}");
        assert_eq!(pieces.len(), 3);
        assert_eq!(pieces[0].person, "Alice");
    }
}
