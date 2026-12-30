// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Closed captions (CC): timed lines of text, all Tiephoid's own.
//!
//! * Typed and timed in the Captions window (CC on the toolbar), shown on the
//!   timeline (Titles bar) and over the preview.
//! * Saved with the project, part of undo, moved by Finish cuts like markers.
//! * Exported as SubRip (.srt) next to the video, or burned into the picture
//!   (drawn with the interface font into the exported frames).
//! * Automatic captions from speech come with Tiephoid's own recogniser (in
//!   development; no operating-system service is used).

use super::editor::Editor;
use super::timeline_popups::{chip, chip_w};
use crate::gfx::{with_alpha, Rect};
#[cfg(test)]
use crate::gfx::font;
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Ui};

#[derive(Clone, Debug, PartialEq)]
pub struct Caption {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// This line at the top of the frame (out of the way of something below).
    pub top: bool,
    /// This line's own text colour (0 = the style's), e.g. one per speaker.
    pub color: u32,
    /// The recogniser wasn't sure of a word in it: Check words stops here
    /// until the line is edited or confirmed.
    pub check: bool,
    /// A person agreed this line is right (typed it, pressed Enter as-is, or
    /// confirmed a whole import). Voice-training stage 1: only confirmed lines
    /// count as training material. `check == false` alone only means the
    /// recogniser was sure — not that a person agreed.
    pub confirmed: bool,
    /// The channel it was heard on (`Track::cid`; 0 = not known). Stays when the line is given a name.
    pub heard: u32,
    /// The channel whose name it carries (`Track::cid`): `who` follows that name.
    /// 0 with a `who` = a name of its own (a person), which no channel changes.
    pub chan: u32,
    /// Who says it, as shown: their channel's name or their own (empty = not known).
    pub who: String,
}

impl Caption {
    /// A new name for who says it; a "Name: " the text starts with follows.
    fn rename_who(&mut self, who: &str) {
        if !self.who.is_empty() && !who.is_empty() {
            if let Some(rest) = self.text.strip_prefix(self.who.as_str()).and_then(|r| r.strip_prefix(':')) {
                self.text = format!("{who}:{rest}");
            }
        }
        self.who = who.to_string();
    }
}

/// Trimmed speaker key for row / overlap grouping (empty = unassigned).
pub fn speaker_key(who: &str) -> &str {
    who.trim()
}

/// Same speaker keys (case-insensitive; empty matches empty).
pub fn same_speaker(a: &str, b: &str) -> bool {
    speaker_key(a).eq_ignore_ascii_case(speaker_key(b))
}

/// Stable Captions-bar rows: one per speaker, in order of first appearance.
pub fn caption_speaker_rows(caps: &[Caption]) -> Vec<String> {
    let mut order: Vec<usize> = (0..caps.len()).collect();
    order.sort_by(|&i, &j| caps[i].start.total_cmp(&caps[j].start).then(i.cmp(&j)));
    let mut rows: Vec<String> = Vec::new();
    for i in order {
        let key = speaker_key(&caps[i].who).to_string();
        if !rows.iter().any(|r| r.eq_ignore_ascii_case(&key)) {
            rows.push(key);
        }
    }
    rows
}

/// Row index of caption `i` within [`caption_speaker_rows`].
pub fn caption_row_of(caps: &[Caption], i: usize, rows: &[String]) -> usize {
    let Some(c) = caps.get(i) else {
        return 0;
    };
    let key = speaker_key(&c.who);
    rows.iter().position(|r| r.eq_ignore_ascii_case(key)).unwrap_or(0)
}

/// Neighbour bounds for dragging caption `i` (same speaker only — other
/// speakers may overlap): the end of the last one wholly before it and the
/// start of the first one wholly after. Ones it overlaps don't hold it (so
/// it can be dragged off them).
pub fn same_speaker_neighbors(caps: &[Caption], i: usize) -> (f64, f64) {
    let Some(c) = caps.get(i) else {
        return (0.0, f64::MAX);
    };
    let key = speaker_key(&c.who);
    let others = caps.iter().enumerate().filter(|(j, o)| *j != i && speaker_key(&o.who).eq_ignore_ascii_case(key)).map(|(_, o)| o);
    let (mut lo, mut hi) = (0.0f64, f64::MAX);
    for o in others {
        if o.end <= c.start + 1e-9 {
            lo = lo.max(o.end);
        } else if o.start >= c.end - 1e-9 {
            hi = hi.min(o.start);
        }
    }
    (lo, hi)
}

/// Captions active at `t` (non-empty text), oldest start first — last entry is primary (most recent start).
pub fn active_caption_indices(caps: &[Caption], t: f64) -> Vec<usize> {
    let mut v: Vec<usize> = caps
        .iter()
        .enumerate()
        .filter(|(_, c)| t >= c.start && t < c.end && !c.text.trim().is_empty())
        .map(|(i, _)| i)
        .collect();
    v.sort_by(|&i, &j| caps[i].start.total_cmp(&caps[j].start).then(i.cmp(&j)));
    v
}

/// A line to look at: it has "(inaudible)" (a word the recogniser couldn't
/// make out) or a word it wasn't sure of, not yet edited or confirmed.
pub fn needs_check(c: &Caption) -> bool {
    c.check || c.text.contains("(inaudible)")
}

/// Voice-training stage 1: a line a person has agreed is right enough to learn from.
pub fn is_training_material(c: &Caption) -> bool {
    c.confirmed && !c.text.trim().is_empty()
}

/// Confirmed captions only (future timeline/file training uses this filter).
pub fn training_material(caps: &[Caption]) -> Vec<&Caption> {
    caps.iter().filter(|c| is_training_material(c)).collect()
}

/// Mark every caption confirmed (choice for a whole imported transcription, or
/// "I checked them all"). One undo step. Returns how many newly confirmed.
pub fn confirm_all_captions(ed: &mut super::editor::Editor) -> usize {
    let n = ed.captions.iter().filter(|c| !c.confirmed).count();
    if n == 0 {
        return 0;
    }
    ed.record_edit("Confirm all captions");
    for c in &mut ed.captions {
        c.confirmed = true;
        c.check = false;
    }
    n
}

/// A line typed into is finished: the new text, and a person has confirmed it
/// (Enter on it as it is, or a retype). One undo step when anything changes.
pub fn commit_line(ed: &mut super::editor::Editor, i: usize, text: String) {
    let Some(c) = ed.captions.get(i) else { return };
    if c.text != text || c.check || !c.confirmed {
        ed.record_edit(if c.text != text {
            "Edit caption"
        } else if c.check {
            "Line checked"
        } else {
            "Confirm caption"
        });
        ed.captions[i].text = text;
        ed.captions[i].check = false;
        ed.captions[i].confirmed = true;
    }
}

/// Editing the video by its text: line `i` retyped as `text`; the words taken
/// out of it are cut from the timeline for good (the clips close up; neighbouring
/// words as one cut), its text becomes `text`. One undo step for both. The
/// words' places come from the recogniser's word times (matched to the line's
/// words even after fixes); a whole line taken out is cut from its start to its
/// end. Without word times for a part of a line the cuts are only suggestions
/// to look at. Returns the cuts made / flagged and whether they were cut (None:
/// nothing taken out, so the line was only retyped as usual).
pub fn cut_removed_words(ed: &mut super::editor::Editor, i: usize, text: String) -> Option<(usize, bool)> {
    use super::editor::areas::{Area, MarkKind};
    let c = ed.captions.get(i)?.clone();
    let norm = |w: &str| w.chars().filter(|c| c.is_alphanumeric() || *c == '\'').collect::<String>().to_lowercase();
    let old: Vec<&str> = c.text.split_whitespace().collect();
    let oldn: Vec<String> = old.iter().map(|w| norm(w)).collect();
    let new: Vec<String> = text.split_whitespace().map(norm).collect();
    let n = old.len();
    if n == 0 {
        return None;
    }
    let pairs = lcs_pairs(&oldn, &new);
    // Between matched words: old words with nothing typed in their place were
    // taken out; old words with new ones in their place were only retyped (a fix).
    let mut kept = vec![true; n];
    let mut prev = (0usize, 0usize);
    for &(pa, pb) in pairs.iter().chain(std::iter::once(&(n, new.len()))) {
        if pb == prev.1 {
            for k in kept.iter_mut().take(pa).skip(prev.0) {
                *k = false;
            }
        }
        prev = (pa + 1, pb + 1);
    }
    if kept.iter().all(|k| *k) {
        return None;
    }
    let whole = kept.iter().all(|k| !*k);
    // Each old word's time: the recogniser's word it matches (by its text, in
    // order), else shared out by length between the known neighbours.
    let rec: Vec<&crate::media::speech::Word> = ed.words.iter().filter(|w| w.start >= c.start - 0.05 && w.end <= c.end + 0.05).collect();
    let recn: Vec<String> = rec.iter().map(|w| norm(&w.text)).collect();
    let mut known: Vec<Option<(f64, f64)>> = vec![None; n];
    if rec.len() == n {
        for (k, w) in rec.iter().enumerate() {
            known[k] = Some((w.start, w.end));
        }
    } else {
        for (a, b) in lcs_pairs(&oldn, &recn) {
            known[a] = Some((rec[b].start, rec[b].end));
        }
    }
    let mut times: Vec<(f64, f64)> = Vec::with_capacity(n);
    for k in 0..n {
        times.push(match known[k] {
            Some(t) => t,
            None => {
                // Between the last known end before and the next known start after, by length.
                let prev = (0..k).rev().find(|&j| known[j].is_some());
                let (lo, t0) = prev.map_or((0, c.start), |j| (j + 1, known[j].map_or(c.start, |t| t.1)));
                let hi = (k..n).find(|&j| known[j].is_some()).unwrap_or(n);
                let t1 = if hi < n { known[hi].map_or(c.end, |t| t.0) } else { c.end };
                let len = |j: usize| old[j].chars().count() as f64 + 1.0;
                let total: f64 = (lo..hi).map(len).sum::<f64>().max(1.0);
                let before: f64 = (lo..k).map(len).sum();
                (t0 + (t1 - t0) * before / total, t0 + (t1 - t0) * (before + len(k)) / total)
            }
        });
    }
    let mut add = Vec::new();
    let mut all_known = true;
    let mut k = 0;
    while k < n {
        if kept[k] {
            k += 1;
            continue;
        }
        let first = k;
        while k < n && !kept[k] {
            k += 1;
        }
        let last = k - 1;
        all_known &= (first..=last).all(|j| known[j].is_some());
        // A little around the words, never into the kept neighbours.
        let lo = if first > 0 { times[first - 1].1.max(times[first].0 - 0.03) } else { (times[first].0 - 0.03).max(c.start - 0.05).max(0.0) };
        let hi = if k < n { times[k].0.min(times[last].1 + 0.03) } else { times[last].1 + 0.03 };
        let words = old[first..=last].join(" ");
        add.push((lo.min(times[first].0), hi.max(times[last].1), format!("Cut by text: \"{words}\"")));
    }
    // A whole line: its own start to end (exact either way).
    if whole {
        add = vec![(c.start, c.end, format!("Cut by text: \"{}\"", old.join(" ")))];
        all_known = true;
    }
    let count = add.len();
    let mk = |(a, b, label): (f64, f64, String), cut: bool| Area { id: 0, start: a, end: b, remove: cut, kind: if cut { MarkKind::Cut } else { MarkKind::Review }, label, edited: true, tr: None };
    ed.record_edit("Cut words by text");
    ed.captions[i].text = text;
    ed.captions[i].check = false;
    ed.captions[i].confirmed = true;
    if all_known {
        ed.cut_areas_now(add.into_iter().map(|q| mk(q, true)).collect());
    } else {
        ed.areas.extend(add.into_iter().map(|q| mk(q, false)));
        ed.areas.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    Some((count, all_known))
}

/// The longest common run of `a` and `b` (in order): the index pairs that match.
fn lcs_pairs(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let mut t = vec![0u16; (n + 1) * (m + 1)];
    for x in (0..n).rev() {
        for y in (0..m).rev() {
            t[x * (m + 1) + y] = if a[x] == b[y] { t[(x + 1) * (m + 1) + y + 1] + 1 } else { t[(x + 1) * (m + 1) + y].max(t[x * (m + 1) + y + 1]) };
        }
    }
    let mut pairs = Vec::new();
    let (mut x, mut y) = (0, 0);
    while x < n && y < m {
        if a[x] == b[y] {
            pairs.push((x, y));
            x += 1;
            y += 1;
        } else if t[(x + 1) * (m + 1) + y] >= t[x * (m + 1) + y + 1] {
            x += 1;
        } else {
            y += 1;
        }
    }
    pairs
}

/// The shortest a caption may be (seconds).
pub const MIN_LEN: f64 = 0.3;

/// "00:01:02,345" (SubRip time).
fn srt_time(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn parse_srt_time(s: &str) -> Option<f64> {
    let s = s.trim().replace('.', ",");
    let (hms, ms) = s.split_once(',').unwrap_or((&s, "0"));
    let p: Vec<f64> = hms.split(':').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().ok()?;
    let secs = match p.as_slice() {
        [h, m, s] => h * 3600.0 + m * 60.0 + s,
        [m, s] => m * 60.0 + s,
        _ => return None,
    };
    Some(secs + ms.trim().parse::<f64>().ok()? / 1000.0)
}

/// Captions as SubRip text.
pub fn to_srt(caps: &[Caption]) -> String {
    let mut out = String::new();
    for (i, c) in caps.iter().enumerate() {
        out.push_str(&format!("{}\r\n{} --> {}\r\n{}\r\n\r\n", i + 1, srt_time(c.start), srt_time(c.end), c.text.trim().replace('\n', "\r\n")));
    }
    out
}

/// Captions from SubRip text (numbers, times, text; blank line between).
pub fn from_srt(text: &str) -> Vec<Caption> {
    let mut out = Vec::new();
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let Some((a, b)) = lines[ti].split_once("-->") else { continue };
        let (Some(a), Some(b)) = (parse_srt_time(a), parse_srt_time(b.split_whitespace().next().unwrap_or(""))) else { continue };
        let body = lines[ti + 1..].join("\n");
        if b > a && !body.trim().is_empty() {
            out.push(Caption { start: a, end: b, text: body.trim().to_string(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() });
        }
    }
    out.sort_by(|x, y| x.start.total_cmp(&y.start));
    out
}

/// Captions from WebVTT text: as SubRip (the WEBVTT header, NOTE / STYLE
/// blocks and cue settings are skipped), with inline tags (<v Name>, <b>,
/// <00:01.000>, ...) removed and &amp; &lt; &gt; &nbsp; decoded.
pub fn from_vtt(text: &str) -> Vec<Caption> {
    let mut out = from_srt(text);
    for c in &mut out {
        let mut plain = String::with_capacity(c.text.len());
        let mut in_tag = false;
        for ch in c.text.chars() {
            match ch {
                '<' => in_tag = true,
                '>' if in_tag => in_tag = false,
                _ if !in_tag => plain.push(ch),
                _ => {}
            }
        }
        c.text = plain.replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&amp;", "&").trim().to_string();
    }
    out.retain(|c| !c.text.is_empty());
    out
}

impl Editor {
    /// Markers where a retake is asked for ("let's redo that") and at each
    /// foul word, on the word itself. Only places to look at: nothing is
    /// marked to cut. One undo step; returns the new (retakes, foul words).
    pub fn mark_retakes_and_foul(&mut self) -> (usize, usize) {
        self.mark_words(true)
    }

    /// The same for foul words only.
    pub fn mark_foul(&mut self) -> usize {
        self.mark_words(false).1
    }

    fn mark_words(&mut self, retakes: bool) -> (usize, usize) {
        use super::editor::{areas::MarkKind, MarkerKind};
        let lists = word_lists();
        let spoken = spoken_words(&self.captions, &self.words);
        let mut add: Vec<(f64, String, MarkerKind)> = Vec::new();
        for of_one in &spoken {
            if retakes {
                add.extend(find_phrases(of_one, &lists.retake, &lists.filler).into_iter().map(|(a, b)| {
                    let said: Vec<&str> = of_one[a..=b].iter().map(|w| w.text.as_str()).collect();
                    (of_one[a].start, format!("Retake: {}", said.join(" ")), MarkerKind::Retake)
                }));
            }
            add.extend(of_one.iter().filter(|w| is_foul_in(&lists, &w.text)).map(|w| (w.start, "Foul word".to_string(), MarkerKind::Foul)));
        }
        // Not twice (a line retimed a little keeps its marker).
        add.retain(|(t, _, k)| !self.markers.iter().any(|m| m.kind == *k && (m.t - t).abs() < 0.2));
        // The areas earlier versions made of whole lines, still open: markers take their place.
        let old = |q: &super::editor::areas::Area| retakes && !q.remove && q.kind == MarkKind::Review && (q.label.starts_with("Retake (said again at ") || q.label == "Retake (asked for again)" || q.label == "Foul word");
        if add.is_empty() && !self.areas.iter().any(old) {
            return (0, 0);
        }
        self.record_edit("Mark retakes and foul words");
        self.areas.retain(|q| !old(q));
        let count = |e: &Self, k: MarkerKind| e.markers.iter().filter(|m| m.kind == k).count();
        let before = (count(self, MarkerKind::Retake), count(self, MarkerKind::Foul));
        for (t, name, kind) in add {
            self.push_marker(t, &name, kind);
        }
        (count(self, MarkerKind::Retake) - before.0, count(self, MarkerKind::Foul) - before.1)
    }

    /// Cut fillers: filler words ("um") become cut areas (one undo step);
    /// only words, never silences (Quiet times does those). With
    /// the recogniser's word times they are cut exactly; with only caption
    /// lines (an imported .srt) a word's place is a guess, so they become
    /// suggestions to look at instead. Places already marked are skipped.
    /// Returns (fillers, exact).
    pub fn cut_fillers(&mut self) -> (usize, bool) {
        use super::editor::areas::{Area, MarkKind};
        let lists = word_lists();
        let exact = !self.words.is_empty();
        let mut add: Vec<Area> = Vec::new();
        let mk = |a: f64, b: f64, label: String| Area { id: 0, start: a, end: b, remove: exact, kind: if exact { MarkKind::Cut } else { MarkKind::Review }, label, edited: true, tr: None };
        // Each word's time: the recogniser's, else shared out over its line by length.
        let words: Vec<(f64, f64, String)> = if exact {
            self.words.iter().map(|w| (w.start, w.end, w.text.clone())).collect()
        } else {
            let mut v = Vec::new();
            for c in &self.captions {
                let ws: Vec<&str> = c.text.split_whitespace().collect();
                let total: usize = ws.iter().map(|w| w.chars().count() + 1).sum::<usize>().max(1);
                let mut at = 0usize;
                for w in ws {
                    let n = w.chars().count() + 1;
                    let a = c.start + (c.end - c.start) * at as f64 / total as f64;
                    at += n;
                    v.push((a, c.start + (c.end - c.start) * at as f64 / total as f64, w.to_string()));
                }
            }
            v
        };
        let mut n_fill = 0;
        for (i, (a, b, w)) in words.iter().enumerate() {
            if is_filler_in(&lists, w) {
                // A little around the word, never into its neighbours.
                let lo = if i > 0 { words[i - 1].1.max(a - 0.04) } else { (a - 0.04).max(0.0) };
                let hi = words.get(i + 1).map_or(b + 0.04, |n| n.0.min(b + 0.04));
                let clean: String = w.chars().filter(|c| c.is_alphabetic()).collect::<String>().to_lowercase();
                add.push(mk(lo.min(*a), hi.max(*b), format!("Filler: {clean}")));
                n_fill += 1;
            }
        }
        // Not where something is marked already (a second run adds nothing).
        add.retain(|q| !self.areas.iter().any(|o| o.start < q.end - 1e-3 && q.start < o.end - 1e-3));
        let n_fill = n_fill.min(add.len());
        if !add.is_empty() {
            self.areas_edit("Cut fillers");
            self.areas.extend(add);
            self.areas.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        (n_fill, exact)
    }

    /// Cut fillers, in words for the status bar.
    pub fn cut_fillers_msg(&mut self) -> String {
        if self.words.is_empty() && self.captions.is_empty() {
            return "No captions yet: Transcribe speech (Transcript panel) first, then Cut fillers".into();
        }
        match self.cut_fillers() {
            (0, _) => "No new filler words found (\"um\", \"uh\"...: the list is in Preferences > Captions)".into(),
            (f, true) => format!("Cut {f} filler word(s) (red areas: the Areas panel can keep any; one undo brings them all back)"),
            (f, false) => format!("Flagged {f} filler word(s) to look at (from the caption lines, so not exact; captions from speech give exact cuts)"),
        }
    }

    /// A new caption at `t` (2.5 s, shorter if the next same-speaker line starts sooner);
    /// never on top of a line of the same voice: inside one, it starts where that ends.
    /// Returns its index.
    pub fn add_caption(&mut self, t: f64, text: &str) -> usize {
        let mut t = self.snap_frame(t.max(0.0));
        // One channel with speech: it is theirs.
        let (chan, who) = self.only_channel().map_or((0, String::new()), |t| (self.tracks[t].cid, self.speaker_name(t)));
        while let Some(e) = self.captions.iter().filter(|c| same_speaker(&c.who, &who) && c.start <= t + 1e-9 && c.end > t + 1e-9).map(|c| c.end).reduce(f64::max) {
            t = e;
        }
        let next = self
            .captions
            .iter()
            .filter(|c| same_speaker(&c.who, &who))
            .map(|c| c.start)
            .filter(|s| *s > t + MIN_LEN)
            .fold(f64::MAX, f64::min);
        let end = (t + 2.5).min(next);
        self.record_edit("Add caption");
        self.captions.push(Caption { start: t, end: end.max(t + MIN_LEN), text: text.to_string(), top: false, color: 0, check: false, confirmed: false, heard: chan, chan, who });
        self.captions.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.captions.iter().position(|c| c.start == t).unwrap_or(0)
    }

    /// Captions in played time (closed flags left out; ones inside them dropped).
    pub fn played_captions(&self) -> Vec<Caption> {
        let cuts = self.cut_ranges();
        self.captions
            .iter()
            .filter_map(|c| {
                let (a, b) = (super::editor::areas::map_to_play(&cuts, c.start), super::editor::areas::map_to_play(&cuts, c.end));
                (b - a >= MIN_LEN * 0.5).then(|| Caption { start: a, end: b, text: c.text.clone(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: c.who.clone() })
            })
            .collect()
    }
}

/// There is a speech model to transcribe with: a Whisper one picked, or one of Tiephoid's own.
pub fn can_hear() -> bool {
    model_path().is_some() || super::whisper_models::parse(&super::voice_fit::pick()).is_some()
}

/// The message when there is no speech model on this PC.
pub fn no_model() -> String {
    "Captions from speech need a speech model: pick one in the Transcript panel's model list (none comes with the program)".into()
}

/// The model picked in Preferences, read; when it can't be (gone, damaged), the
/// speech.tiem instead. None is built in: models are separate downloads.
///
/// Captions → Transcribe does **not** call this on the UI thread (roadmap C8):
/// `start_speech` only checks [`model_path`] there and loads inside the worker.
pub fn load_model() -> Result<crate::media::speech::Model, String> {
    let Some(p) = model_path() else { return Err(no_model()) };
    match crate::media::speech::Model::load(&p) {
        Ok(m) => Ok(m),
        // Said plainly, not hidden behind another model.
        Err(e) if e == crate::media::speech::NEEDS_UPDATE => Err(e),
        Err(e) => match super::voice_fit::standard_model().filter(|s| *s != p) {
            Some(s) => crate::media::speech::Model::load(&s).map_err(|e2| format!("{}: {e}; speech.tiem: {e2}", p.display())),
            None => Err(format!("{}: {e}", p.display())),
        },
    }
}

/// The model in use: the one picked in Preferences (models folder), else speech.tiem.
pub fn model_path() -> Option<std::path::PathBuf> {
    super::voice_fit::model_in_use()
}

/// Letters of scripts written without spaces between words (Chinese,
/// Japanese, Thai, Lao, Khmer, Burmese) and their full-width punctuation.
pub fn no_spaces(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x3000..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// Words into caption lines: a new line after a pause (0.7 s), at about 42
/// characters, or after 5 s.
pub fn lines_from_words(words: &[crate::media::speech::Word]) -> Vec<Caption> {
    // Letters across (a Chinese or Japanese one is as wide as two).
    let wide = |t: &str| t.chars().map(|c| if (c as u32) >= 0x3000 && no_spaces(c) { 2 } else { 1 }).sum::<usize>();
    let mut out: Vec<Caption> = Vec::new();
    for w in words {
        match out.last_mut() {
            Some(c) if w.start - c.end < 0.7 && wide(&c.text) + wide(&w.text) < 42 && w.end - c.start < 5.0 => {
                if !(c.text.chars().last().is_some_and(no_spaces) && w.text.chars().next().is_some_and(no_spaces)) {
                    c.text.push(' ');
                }
                c.text.push_str(&w.text);
                c.end = w.end;
                c.check |= w.doubt;
            }
            _ => out.push(Caption { start: w.start, end: w.end.max(w.start + MIN_LEN), text: w.text.clone(), top: false, color: 0, check: w.doubt, confirmed: false, heard: 0, chan: 0, who: String::new() }),
        }
    }
    for c in &mut out {
        // A capital first letter reads better.
        let mut ch = c.text.chars();
        if let Some(f) = ch.next() {
            c.text = f.to_uppercase().collect::<String>() + ch.as_str();
        }
        c.end = c.end.max(c.start + 1.0);
    }
    out
}

/// Lines of several speakers (track, line) into one list by time; when more
/// than one speaker talks, a line starts with "Name: " whenever the speaker
/// changes from the line before.
pub fn label_speakers(mut lines: Vec<(usize, Caption)>, names: &[(usize, String)]) -> Vec<Caption> {
    lines.sort_by(|a, b| a.1.start.total_cmp(&b.1.start));
    let mut speakers: Vec<usize> = lines.iter().map(|l| l.0).collect();
    speakers.sort_unstable();
    speakers.dedup();
    let many = speakers.len() > 1;
    let mut prev = None;
    lines
        .into_iter()
        .map(|(t, mut c)| {
            if let Some((_, n)) = names.iter().find(|(i, _)| *i == t) {
                c.who = n.clone();
                if many && prev != Some(t) {
                    c.text = format!("{n}: {}", c.text);
                }
            }
            prev = Some(t);
            c
        })
        .collect()
}

/// Who says imported lines, from a "Name: " at the start of one that names a
/// speaker of this project; the lines after it are theirs until the next name
/// (how `label_speakers` writes them). The text stays as it is.
pub fn speakers_from_text(lines: &mut [Caption], names: &[String]) {
    let mut who = String::new();
    for c in lines {
        if let Some((a, _)) = c.text.split_once(':') {
            if let Some(n) = names.iter().find(|n| n.eq_ignore_ascii_case(a.trim())) {
                who = n.clone();
            }
        }
        c.who = who.clone();
    }
}

/// A running "captions from speech".
pub struct SpeechJob {
    pub rx: std::sync::mpsc::Receiver<Result<(Vec<Caption>, Vec<crate::media::speech::Word>, bool), String>>,
    /// Share done, in thousandths.
    pub progress: std::sync::Arc<std::sync::atomic::AtomicU32>,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Editor {
    /// Who talks on track `t`: its label, else its name ("A2").
    pub fn speaker_name(&self, t: usize) -> String {
        let tr = &self.tracks[t];
        let l = tr.label.trim();
        // Imported stream names look like "1-0 Microphone": keep the words.
        let l = l.split_once(' ').filter(|(a, _)| a.chars().all(|c| c.is_ascii_digit() || c == '-')).map(|(_, b)| b).unwrap_or(l);
        if l.is_empty() { tr.name.clone() } else { l.to_string() }
    }

    /// The channels someone may speak on: the speech channels, else every audio channel.
    fn speaker_channels(&self) -> Vec<usize> {
        let tracks = self.speech_tracks();
        if tracks.is_empty() { self.tracks_of(super::editor::TrackKind::Audio) } else { tracks }
    }

    fn only_channel(&self) -> Option<usize> {
        match self.speaker_channels()[..] {
            [t] => Some(t),
            _ => None,
        }
    }

    /// The speakers a line can be given to: Preferences people first, then the
    /// channels, then the names given to lines of this project.
    pub fn speaker_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.speaker_channels().into_iter().map(|t| self.speaker_name(t)).collect();
        for c in self.captions.iter().filter(|c| c.chan == 0) {
            if !c.who.trim().is_empty() && !names.iter().any(|n| same_speaker(n, &c.who)) {
                names.push(c.who.clone());
            }
        }
        super::voice_people::speaker_choices(&self.voice_people, &names)
    }

    /// The audio channel with this lasting number.
    pub fn channel_by_id(&self, cid: u32) -> Option<usize> {
        self.tracks.iter().position(|t| cid != 0 && t.cid == cid && t.kind == super::editor::TrackKind::Audio)
    }

    /// A lasting number for a new channel, above every one in use.
    pub fn next_channel_id(&self) -> u32 {
        self.tracks.iter().map(|t| t.cid).max().unwrap_or(0) + 1
    }

    /// The channel called `who`: the one numbered `first` when it is, else the first that is.
    fn channel_called(&self, who: &str, first: u32) -> u32 {
        let called = |t: &usize| self.tracks[*t].kind == super::editor::TrackKind::Audio && !speaker_key(who).is_empty() && same_speaker(&self.speaker_name(*t), who);
        self.channel_by_id(first).filter(called).or_else(|| (0..self.tracks.len()).find(called)).map_or(0, |t| self.tracks[t].cid)
    }

    /// Lines that only have a name (an import, a project from before lines knew
    /// their channel) linked to the channel of that name.
    pub fn link_lines(&self, lines: &mut [Caption]) {
        for c in lines {
            if c.chan == 0 {
                c.chan = self.channel_called(&c.who, c.heard);
                if c.heard == 0 {
                    c.heard = c.chan;
                }
            }
        }
    }

    /// Lines that carry a channel's name get the name it has now (called every
    /// frame: a rename, however it came about, reaches its lines). Names given to
    /// a line stay.
    pub fn follow_channel_names(&mut self) {
        if self.captions.iter().all(|c| c.chan == 0) {
            return;
        }
        let names: Vec<(u32, String)> = self.tracks_of(super::editor::TrackKind::Audio).into_iter().map(|t| (self.tracks[t].cid, self.speaker_name(t))).collect();
        for c in self.captions.iter_mut().filter(|c| c.chan != 0) {
            match names.iter().find(|n| n.0 == c.chan) {
                Some((_, n)) if *n != c.who => c.rename_who(n),
                Some(_) => {}
                None => c.chan = 0, // the channel is gone: the name stays
            }
        }
    }

    /// Who a confirmed line belongs to for training: person name when linked,
    /// else the line's `who` / channel label.
    pub fn training_person_for(&self, cap: &Caption) -> String {
        let audio = |t: usize| self.tracks[t].kind == super::editor::TrackKind::Audio;
        let t = if let Some(t) = self.channel_by_id(cap.chan) {
            Some(t)
        } else if !cap.who.is_empty() {
            (0..self.tracks.len()).find(|&t| audio(t) && self.speaker_name(t).eq_ignore_ascii_case(&cap.who))
        } else {
            self.speech_tracks().into_iter().next()
        };
        let (track_person, channel) = match t {
            Some(t) => (self.tracks[t].person.clone(), self.speaker_name(t)),
            None => (String::new(), String::new()),
        };
        super::voice_people::person_name_for(&cap.who, &track_person, &channel, &self.voice_people, &self.voice_channels)
    }

    /// Line `i` taken off the lines of the same voice it sits on: moved (its
    /// length kept) to just after them, one undo step. Its new place (the lines
    /// stay in time order), or None when nothing was under it.
    pub fn settle_caption(&mut self, i: usize) -> Option<usize> {
        let c = self.captions.get(i)?.clone();
        let len = c.end - c.start;
        let mut start = c.start;
        // (Each step starts later, past one it sat on: it ends.)
        while let Some(e) = self.captions.iter().enumerate().filter(|(j, o)| *j != i && same_speaker(&o.who, &c.who) && o.start < start + len - 1e-9 && o.end > start + 1e-9).map(|(_, o)| o.end).reduce(f64::max) {
            start = e;
        }
        if start == c.start {
            return None;
        }
        self.record_edit("Line moved off another");
        self.captions[i].start = start;
        self.captions[i].end = start + len;
        let moved = self.captions[i].clone();
        self.captions.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.captions.iter().position(|x| *x == moved)
    }

    /// Line `i` is said by `who` (empty = nobody): a channel's name follows that channel from
    /// then on, any other name is the line's own. Where it was heard stays. One undo step.
    pub fn name_line(&mut self, i: usize, who: &str) {
        let who = super::voice_people::clean_name(who);
        let Some(c) = self.captions.get(i) else { return };
        let chan = self.channel_called(&who, c.heard);
        if c.who == who && c.chan == chan {
            return;
        }
        self.record_edit("Who says the line");
        self.captions[i].rename_who(&who);
        self.captions[i].chan = chan;
    }

    /// With exactly one channel to speak on, unset lines are that channel's (no undo).
    pub fn default_speaker_when_alone(&mut self) {
        let Some(t) = self.only_channel() else { return };
        let (cid, name) = (self.tracks[t].cid, self.speaker_name(t));
        for c in self.captions.iter_mut().filter(|c| c.who.is_empty()) {
            c.who = name.clone();
            c.chan = cid;
            if c.heard == 0 {
                c.heard = cid;
            }
        }
    }

    /// Starts recognising the tracks marked CC Captions, and only those: with
    /// none marked, nothing runs (game sound and music are never transcribed).
    ///
    /// Roadmap C8: the UI thread only checks that a `speech.tiem` path exists and
    /// gathers clip PCM; the 24 MB model is read on the speech worker so Transcribe
    /// does not freeze the window. GPU-first recognise and matched preprocess stay
    /// inside `transcribe_with_device` / `transcribe_piece`.
    pub fn start_speech(&mut self) -> Result<String, String> {
        let tracks = self.cc_tracks();
        if tracks.is_empty() {
            return Err(NO_CC.into());
        }
        // Whisper picked: its file and language (checked here, read in the worker).
        let whisper = match super::whisper_models::resolve(&super::voice_fit::pick()) {
            Some(Ok(w)) => Some(w),
            Some(Err(e)) => return Err(e),
            None => None,
        };
        // Cheap existence check only — do not `Model::load` / `load_model` here (C8).
        if whisper.is_none() && model_path().is_none() {
            return Err(no_model());
        }
        let mut clips = Vec::new();
        // Freeze frames are silent; sped-up clips are heard at their natural pace;
        // backwards speech can't be understood.
        for c in self.clips.iter().filter(|c| tracks.contains(&c.track) && c.speed > 0.0 && !c.reverse) {
            let pcm = self.audio.pcm(c.media, c.stream).ok_or("The audio is still being read - try again in a moment.")?;
            clips.push((c.track, pcm, c.clone()));
        }
        // Who's talking: the track's label ("Microphone", or a name given to it), else "A2".
        let names: Vec<(usize, String)> = tracks
            .iter()
            .map(|&t| (t, self.speaker_name(t)))
            .collect();
        // Each line keeps the channel it was heard on.
        let cids: Vec<(usize, u32)> = tracks.iter().map(|&t| (t, self.tracks[t].cid)).collect();
        let heard_on = move |t: usize, c: Caption| {
            let cid = cids.iter().find(|x| x.0 == t).map_or(0, |x| x.1);
            (t, Caption { heard: cid, chan: cid, ..c })
        };
        if clips.is_empty() {
            return Err("No audio to listen to on the CC channels".into());
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let c2 = cancel.clone();
        let progress = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let p2 = progress.clone();
        let total: f64 = clips.iter().map(|c| c.2.dur).sum::<f64>().max(1e-6);
        let label = whisper.as_ref().map(|(p, l)| format!("Whisper ({}, {})", p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), super::whisper_models::lang_name(l)));
        std::thread::spawn(move || {
            if let Some((path, lang)) = whisper {
                let m = match crate::media::whisper::Model::load(&path) {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = tx.send(Err(format!("Could not load the Whisper model: {e}")));
                        return;
                    }
                };
                let mut run = super::whisper_models::Runner::new(&m);
                let mut done = 0.0;
                let mut words: Vec<(usize, crate::media::speech::Word)> = Vec::new();
                // Clips of a channel heard together (many short ones cost no more than a long one).
                let mut clips = clips;
                clips.sort_by(|a, b| a.0.cmp(&b.0).then(a.2.start.total_cmp(&b.2.start)));
                let lens: Vec<(usize, f64)> = clips.iter().map(|(t, _, c)| (*t, c.src_span(c.dur))).collect();
                for group in super::speech_join::groups(&lens) {
                    let part = &clips[group];
                    let dur: f64 = part.iter().map(|c| c.2.dur).sum();
                    let mut joined = super::speech_join::Joined::default();
                    for (i, (_, pcm, clip)) in part.iter().enumerate() {
                        let n = (clip.src_span(clip.dur) * 48_000.0) as usize;
                        let mut buf = vec![0i16; n * 2];
                        pcm.read((clip.in_point * 48_000.0) as i64, &mut buf);
                        // Only split, nothing taken out: the sound carries straight on.
                        let follows = i > 0 && {
                            let p = &part[i - 1].2;
                            (p.media, p.stream) == (clip.media, clip.stream) && (p.in_point + p.src_span(p.dur) - clip.in_point).abs() < 0.002 && (p.end() - clip.start).abs() < 0.002
                        };
                        joined.push(&crate::media::speech::from_48k_stereo(&buf), follows);
                    }
                    let report = |f: f64| p2.store((((done + f * dur) / total) * 1000.0) as u32, std::sync::atomic::Ordering::Relaxed);
                    let got = run.words(&joined.pcm, &lang, &c2, &report);
                    done += dur;
                    for w in got {
                        let Some((i, a, b)) = joined.place(&w) else { continue };
                        let (track, _, clip) = &part[i];
                        words.push((*track, crate::media::speech::Word { start: clip.t_at(clip.in_point + a), end: clip.t_at(clip.in_point + b), text: w.text, doubt: w.doubt }));
                    }
                    if c2.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                }
                let mut all: Vec<crate::media::speech::Word> = words.iter().map(|w| w.1.clone()).collect();
                all.sort_by(|a, b| a.start.total_cmp(&b.start));
                let mut lines = Vec::new();
                for &(t, _) in &names {
                    let mut mine: Vec<crate::media::speech::Word> = words.iter().filter(|w| w.0 == t).map(|w| w.1.clone()).collect();
                    mine.sort_by(|a, b| a.start.total_cmp(&b.start));
                    lines.extend(lines_from_words(&mine).into_iter().map(|c| heard_on(t, c)));
                }
                let _ = tx.send(Ok((label_speakers(lines, &names), all, run.on_gpu())));
                return;
            }
            // 24 MB `.tiem` read happens here, not on the UI thread (C8).
            let model = match load_model() {
                Ok(m) => m,
                Err(e) => {
                    let msg = if e == no_model() || e == crate::media::speech::NEEDS_UPDATE {
                        e
                    } else {
                        format!("Could not load the speech model: {e}")
                    };
                    let _ = tx.send(Err(msg));
                    return;
                }
            };
            let beside = model_path().and_then(|m| super::voice_fit::words_in_use(&m));
            let lm = model.words(beside.as_deref());
            let mut done = 0.0;
            let mut used_gpu = false;
            let mut words: Vec<(usize, crate::media::speech::Word)> = Vec::new();
            for (track, pcm, clip) in clips {
                // The footage the clip shows, at its own pace; times back through
                // the clip's speed (and speed zone).
                let (inp, dur) = (clip.in_point, clip.dur);
                let n = (clip.src_span(dur) * 48_000.0) as usize;
                let mut buf = vec![0i16; n * 2];
                pcm.read((inp * 48_000.0) as i64, &mut buf);
                let mono = crate::media::speech::from_48k_stereo(&buf);
                let report = |f: f64| p2.store((((done + f * dur) / total) * 1000.0) as u32, std::sync::atomic::Ordering::Relaxed);
                let (got, on_gpu) = crate::media::speech::transcribe_with_device(&model, lm.as_ref(), &mono, &c2, &report);
                if on_gpu {
                    used_gpu = true;
                }
                done += dur;
                for w in got {
                    words.push((track, crate::media::speech::Word { start: clip.t_at(inp + w.start), end: clip.t_at(inp + w.end), text: w.text, doubt: w.doubt }));
                }
            }
            // Every word with its time (Cut fillers, editing by the text), then
            // lines per speaker, together by time.
            let mut all: Vec<crate::media::speech::Word> = words.iter().map(|w| w.1.clone()).collect();
            all.sort_by(|a, b| a.start.total_cmp(&b.start));
            let mut lines = Vec::new();
            for &(t, _) in &names {
                let mut mine: Vec<crate::media::speech::Word> = words.iter().filter(|w| w.0 == t).map(|w| w.1.clone()).collect();
                mine.sort_by(|a, b| a.start.total_cmp(&b.start));
                lines.extend(lines_from_words(&mine).into_iter().map(|c| heard_on(t, c)));
            }
            let _ = tx.send(Ok((label_speakers(lines, &names), all, used_gpu)));
        });
        self.speech = Some(SpeechJob { rx, progress, cancel });
        Ok(match label {
            Some(l) => format!("Listening for speech with {l}; GPU when available..."),
            None => "Listening for speech (Tiephoid's own recogniser; GPU when available)...".into(),
        })
    }

    /// A finished recognition: its lines are added where there are no captions yet.
    pub fn poll_speech(&mut self) -> Option<String> {
        let Some(r) = super::job::finished(&self.speech.as_ref()?.rx)? else {
            self.speech = None;
            return Some(super::job::stopped("Listening for speech"));
        };
        self.speech = None;
        Some(match r {
            Ok((lines, words, on_gpu)) => {
                self.follow_channel_names();
                // Keep overlapping lines when they are different speakers; same-speaker overlap still drops.
                let new: Vec<Caption> = lines
                    .into_iter()
                    .filter(|l| {
                        !self.captions.iter().any(|c| c.start < l.end && l.start < c.end && (same_speaker(&c.who, &l.who) || (c.heard != 0 && c.heard == l.heard)))
                    })
                    .collect();
                let n = new.len();
                // The words' times are kept where there were none yet.
                let new_words: Vec<crate::media::speech::Word> = words.into_iter().filter(|w| !self.words.iter().any(|o| o.start < w.end && w.start < o.end)).collect();
                if n > 0 || !new_words.is_empty() {
                    self.record_edit("Captions from speech");
                    self.captions.extend(new);
                    self.captions.sort_by(|a, b| a.start.total_cmp(&b.start));
                    {
                        let words = self.words_mut();
                        words.extend(new_words);
                        words.sort_by(|a, b| a.start.total_cmp(&b.start));
                    }
                }
                let where_ = if on_gpu { " on the GPU" } else { " on the CPU" };
                format!("{n} caption line(s) from speech{where_}; check them in Captions")
            }
            Err(e) => e,
        })
    }
}

/// How burned-in captions look (the preview shows them as text under the picture).
#[derive(Clone, Debug, PartialEq)]
pub struct CaptionStyle {
    /// A .ttf file; empty = the interface font.
    pub font: String,
    /// Letter size as a share of the frame height.
    pub size: f32,
    pub color: u32,
    /// Background box (the top byte is its opacity; 0 = none).
    pub bg: u32,
    /// Outline colour (0 = none).
    pub outline: u32,
    pub bold: bool,
    /// At the top of the frame instead of the bottom.
    pub top: bool,
    /// Drop shadow behind the letters, and an inner shadow in them.
    pub shadow: super::design::Shadow,
    pub inner: super::design::Shadow,
    /// Box padding around the text (1 = normal, 0..3).
    pub pad: f32,
    /// Distance from the frame's edge (share of its height, 0..0.4).
    pub margin: f32,
    /// Longest line in characters (0 = as wide as fits).
    pub max_chars: u32,
    /// Karaoke: words light up in this colour as they are spoken (0 = off).
    pub karaoke: u32,
}

impl Default for CaptionStyle {
    fn default() -> Self {
        CaptionStyle { font: String::new(), size: 0.04, color: 0xFFFF_FFFF, bg: 0xA000_0000, outline: 0, bold: false, top: false, shadow: super::design::Shadow::DROP, inner: super::design::Shadow::INNER, pad: 1.0, margin: 0.05, max_chars: 0, karaoke: 0 }
    }
}

/// Ready-made caption styles: (name, style).
pub fn style_presets() -> Vec<(&'static str, CaptionStyle)> {
    let d = CaptionStyle::default();
    vec![
        ("Classic", d.clone()),
        ("Bold yellow", CaptionStyle { color: 0xFFFF_DD33, bg: 0, outline: 0xFF00_0000, bold: true, shadow: super::design::Shadow { on: true, ..d.shadow }, size: 0.05, ..d.clone() }),
        ("Clean shadow", CaptionStyle { bg: 0, shadow: super::design::Shadow { on: true, fade: 0.06, ..d.shadow }, ..d.clone() }),
        ("Big box", CaptionStyle { bg: 0xD000_0000, pad: 2.0, size: 0.05, ..d.clone() }),
        ("Short lines", CaptionStyle { max_chars: 24, size: 0.055, bold: true, bg: 0, outline: 0xFF00_0000, ..d.clone() }),
        ("Karaoke", CaptionStyle { karaoke: 0xFF33_CCFF, bg: 0, outline: 0xFF00_0000, bold: true, size: 0.05, ..d }),
    ]
}

impl CaptionStyle {
    pub fn to_text(&self) -> String {
        format!(
            "{}|{}|{:08X}|{:08X}|{:08X}|{}|{}|{}|{}|{}|{}|{:08X}|{}",
            self.font.replace('|', "/"),
            self.size,
            self.color,
            self.bg,
            self.outline,
            self.bold as u8,
            self.top as u8,
            self.shadow.to_text(),
            self.pad,
            self.margin,
            self.max_chars,
            self.karaoke,
            self.inner.to_text()
        )
    }
    pub fn from_text(s: &str) -> CaptionStyle {
        let v: Vec<&str> = s.split('|').collect();
        let d = CaptionStyle::default();
        let hex = |i: usize, def: u32| v.get(i).and_then(|x| u32::from_str_radix(x, 16).ok()).unwrap_or(def);
        CaptionStyle {
            font: v.first().map(|x| x.to_string()).unwrap_or_default(),
            size: v.get(1).and_then(|x| x.parse().ok()).unwrap_or(d.size).clamp(0.01, 0.2),
            color: hex(2, d.color),
            bg: hex(3, d.bg),
            outline: hex(4, 0),
            bold: v.get(5) == Some(&"1"),
            top: v.get(6) == Some(&"1"),
            shadow: super::design::Shadow::from_text(v.get(7).unwrap_or(&"0"), super::design::Shadow::DROP),
            inner: super::design::Shadow::from_text(v.get(12).unwrap_or(&"0"), super::design::Shadow::INNER),
            pad: v.get(8).and_then(|x| x.parse().ok()).unwrap_or(1.0f32).clamp(0.0, 3.0),
            margin: v.get(9).and_then(|x| x.parse().ok()).unwrap_or(0.05f32).clamp(0.0, 0.4),
            max_chars: v.get(10).and_then(|x| x.parse().ok()).unwrap_or(0u32).min(200),
            karaoke: hex(11, 0),
        }
    }
    /// The caption as a title layer (our own font rendering, outline and box).
    fn layer(&self, text: &str, color: u32) -> super::design::Layer {
        let mut l = super::design::Layer::text("Caption", text, self.size, color);
        if let super::design::Content::Text { font, outline, outline_w, boxed, bold, shadow, inner, .. } = &mut l.content {
            *font = self.font.clone();
            *outline = self.outline;
            *outline_w = 0.08;
            // The box is drawn by the caller (with its own padding).
            *boxed = 0;
            *bold = self.bold;
            *shadow = self.shadow;
            *inner = self.inner;
        }
        l
    }
}

/// Wraps caption text to lines that fit `room` pixels at this style (by
/// character count estimate), and no longer than the style's maximum.
fn wrap_for(text: &str, room: f32, h: usize, st: &CaptionStyle) -> String {
    let fits = (room / (st.size * h as f32 * 0.55)).max(8.0) as usize;
    let per_line = if st.max_chars > 0 { fits.min(st.max_chars as usize + 1) } else { fits };
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match lines.last_mut() {
            Some(l) if l.len() + word.len() < per_line => {
                l.push(' ');
                l.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines.join("\n")
}

/// Burns caption `c` into a planar 4:2:0 frame at time `t` with `st` (at the
/// top when `top`, the line or the style says so).
pub fn burn_styled(buf: &mut [u8], w: usize, h: usize, c: &Caption, t: f64, st: &CaptionStyle, top: bool) {
    for p in caption_patches(w, h, c, t, st, top) {
        super::design::blend_patch_i420(buf, w, h, &p);
    }
}

/// Burns every caption active at `t`, stacked so the most recently started speaker
/// sits at the home caption position and earlier still-active speakers step away
/// (up from the bottom, or down from the top). Single active caption = classic burn.
pub fn burn_active_stack(buf: &mut [u8], w: usize, h: usize, caps: &[Caption], t: f64, st: &CaptionStyle, top: bool) {
    let ids = active_caption_indices(caps, t);
    if ids.len() == 1 {
        burn_styled(buf, w, h, &caps[ids[0]], t, st, top);
        return;
    }
    for p in active_caption_patches(w, h, caps, t, st, top) {
        super::design::blend_patch_i420(buf, w, h, &p);
    }
}

/// Patches for every active caption at `t` (stacked). Empty when none.
pub fn active_caption_patches(w: usize, h: usize, caps: &[Caption], t: f64, st: &CaptionStyle, top: bool) -> Vec<super::design::Patch> {
    let ids = active_caption_indices(caps, t);
    if ids.is_empty() {
        return Vec::new();
    }
    let n = ids.len();
    // Step = one caption block + a small gap (from the primary / last entry).
    let home = caption_patches(w, h, &caps[ids[n - 1]], t, st, top);
    let block_h = home.iter().map(|p| p.h).max().unwrap_or((st.size * h as f32) as i32).max(1);
    let step = block_h + ((st.size * h as f32) * 0.25).round() as i32;
    let mut out = Vec::new();
    for (rank, &i) in ids.iter().enumerate() {
        // rank 0 = oldest → furthest from home; last = primary at home (shift 0).
        let from_home = (n - 1 - rank) as i32;
        let at_top = top || st.top || caps[i].top;
        let shift = if at_top { from_home * step } else { -from_home * step };
        let secondary = from_home > 0;
        for mut p in caption_patches(w, h, &caps[i], t, st, top) {
            p.y += shift;
            if secondary {
                // Soften overlapping speakers so the active (primary) line stays dominant.
                for px in &mut p.px {
                    let a = *px >> 24;
                    let na = ((a * 200) / 255).min(255);
                    *px = (*px & 0x00FF_FFFF) | (na << 24);
                }
            }
            out.push(p);
        }
    }
    out
}

/// A caption drawn for a w x h frame at time `t`: its box, its letters and
/// (karaoke) the part already spoken in the karaoke colour, as patches in drawing order.
/// In a vertical frame it is centred in the part Shorts, Reels and TikTok leave
/// free: clear of the text at their bottom and the buttons at their right.
pub fn caption_patches(w: usize, h: usize, c: &Caption, t: f64, st: &CaptionStyle, top: bool) -> Vec<super::design::Patch> {
    let text = c.text.trim();
    if text.is_empty() || w < 32 || h < 32 {
        return Vec::new();
    }
    let vertical = super::design::is_vertical(w, h);
    let (x0, y0, x1, y1) = super::design::text_area(w, h);
    let box_pad = |st: &CaptionStyle| if st.bg != 0 { (st.size * h as f32 * 0.15 * st.pad) as i32 } else { 0 };
    let pad = box_pad(st);
    let room = if vertical { x1 - x0 - 2.0 * pad as f32 } else { w as f32 * 0.86 };
    let wrapped = wrap_for(text, room, h, st);
    let color = if c.color != 0 { c.color } else { st.color };
    let Some(mut p) = super::design::render_layer(&st.layer(&wrapped, color), 0.0, w as i32, h as i32) else { return Vec::new() };
    // A long word or a wide font: smaller, so all of it shows.
    let most = if vertical { room } else { w as f32 * 0.96 };
    let smaller;
    let mut st = st;
    let k = (most / p.w as f32).min((y1 - y0) / p.h as f32);
    if k < 1.0 {
        smaller = CaptionStyle { size: st.size * k, ..st.clone() };
        st = &smaller;
        let Some(q) = super::design::render_layer(&st.layer(&wrapped, color), 0.0, w as i32, h as i32) else { return Vec::new() };
        p = q;
    }
    let pad = box_pad(st);
    let margin = (h as f32 * st.margin) as i32;
    let (above, below) = if vertical { (margin.max(y0 as i32 + pad / 2 + 1), margin.max(h as i32 - y1 as i32 + pad / 2 + 1)) } else { (margin, margin) };
    let y = if top || st.top || c.top { above } else { h as i32 - below - p.h };
    let dy = y - p.y;
    p.y = y;
    let dx = if vertical { ((x0 + x1 - w as f32) / 2.0) as i32 } else { 0 };
    p.x += dx;
    let mut out = Vec::new();
    // The box behind, padded.
    if st.bg != 0 {
        let (bx, by, bw, bh) = (p.x - pad, p.y - pad / 2, p.w + 2 * pad, p.h + pad);
        let a = st.bg >> 24;
        if bw > 0 && bh > 0 {
            out.push(super::design::Patch { x: bx, y: by, w: bw, h: bh, px: vec![(st.bg & 0xFF_FFFF) | (a << 24); (bw * bh) as usize] });
        }
    }
    // Karaoke: the spoken share of the words (by letters) drawn again in its colour, line by line.
    if st.karaoke != 0 && c.end > c.start {
        let f = ((t - c.start) / (c.end - c.start)).clamp(0.0, 1.0);
        let total: usize = wrapped.chars().filter(|ch| *ch != '\n').count().max(1);
        let mut spoken = (total as f64 * f).round() as usize;
        if let Some(mut hp) = super::design::render_layer(&st.layer(&wrapped, st.karaoke), 0.0, w as i32, h as i32) {
            hp.x += dx;
            hp.y += dy;
            let lines: Vec<&str> = wrapped.split('\n').collect();
            let lh = hp.h as f32 / lines.len().max(1) as f32;
            let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1).max(1);
            // Keep, per line, the spoken letters' share of that (centred) line.
            for (li, l) in lines.iter().enumerate() {
                let n = l.chars().count();
                let said = spoken.min(n);
                spoken -= said;
                let (y0, y1) = ((li as f32 * lh) as i32, (((li + 1) as f32) * lh) as i32);
                let line_w = hp.w as f32 * n as f32 / longest as f32;
                let x0 = (hp.w as f32 - line_w) / 2.0;
                let cut = (x0 + line_w * said as f32 / n.max(1) as f32) as i32;
                for yy in y0.max(0)..y1.min(hp.h) {
                    for xx in cut.max(0)..hp.w {
                        hp.px[(yy * hp.w + xx) as usize] = 0;
                    }
                }
            }
            out.push(p);
            out.push(hp);
            return out;
        }
    }
    out.push(p);
    out
}

/// Word stems Censor looks for (English and Afrikaans); a caption word that
/// starts with one of these (after lower-casing) is foul. Exact-only words are
/// in `FOUL_EXACT` (they're the start of ordinary words too).
pub const FOUL_STEMS: &[&str] = &[
    "fuck", "motherfuck", "shit", "bullshit", "bitch", "cunt", "asshole", "arsehole", "bastard", "dickhead", "wank", "twat", "prick", "pussy", "cock", "slut", "whore", "nigg", "fag",
    "fok", "kak", "poes", "doos", "moer", "bliksem",
];
pub const FOUL_EXACT: &[&str] = &["dick", "dicks", "ass", "arse", "piss", "pissed", "damn", "goddamn", "crap", "tit", "tits", "fokol"];

/// A word as compared: lower case, letters and digits only ("Let's," = "lets").
fn plain_word(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// One spoken word on the timeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Spoken {
    pub start: f64,
    pub end: f64,
    /// As written in its line.
    pub text: String,
}

/// Every word of the captions in the order spoken, a list for each speaker:
/// what is said runs on from line to line, so a phrase is found wherever its
/// lines break. The words are the lines' own (put right by hand or not), at
/// the time the recogniser heard them (`heard`), else shared out over the line.
pub fn spoken_words(caps: &[Caption], heard: &[crate::media::speech::Word]) -> Vec<Vec<Spoken>> {
    let mut out: Vec<((u32, String), Vec<Spoken>)> = Vec::new();
    let mut order: Vec<&Caption> = caps.iter().collect();
    order.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut times: Vec<(f64, f64, String)> = heard.iter().map(|w| (w.start, w.end, plain_word(&w.text))).collect();
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    for c in order {
        // (A name in front of the text isn't spoken.)
        let text = if c.who.is_empty() { None } else { c.text.strip_prefix(c.who.as_str()).and_then(|r| r.strip_prefix(':')) }.unwrap_or(&c.text);
        let words: Vec<&str> = text.split_whitespace().collect();
        let total = words.iter().map(|w| w.chars().count() + 1).sum::<usize>().max(1) as f64;
        let from = times.partition_point(|w| w.0 < c.start - 0.25);
        let to = times.partition_point(|w| w.0 < c.end + 0.05).max(from);
        let mut near = &times[from..to];
        let key = (c.heard, speaker_key(&c.who).to_lowercase());
        let k = out.iter().position(|o| o.0 == key).unwrap_or_else(|| {
            out.push((key, Vec::new()));
            out.len() - 1
        });
        let mut at = 0usize;
        for w in words {
            let share = |n: usize| c.start + (c.end - c.start) * n as f64 / total;
            let n = w.chars().count() + 1;
            let (mut a, mut b) = (share(at), share(at + n));
            at += n;
            let plain = plain_word(w);
            if plain.is_empty() {
                continue;
            }
            // The same word among the next few heard there.
            if let Some(i) = near.iter().take(6).position(|h| h.2 == plain) {
                (a, b) = (near[i].0, near[i].1);
                near = &near[i + 1..];
            }
            out[k].1.push(Spoken { start: a, end: b, text: w.to_string() });
        }
    }
    out.into_iter().map(|o| o.1).collect()
}

/// The longest pause inside a phrase dragged out ("let's... redo... that").
const PHRASE_PAUSE: f64 = 5.0;

/// Where `phrases` are said in one speaker's words: (first word, last word).
/// Fillers and a word said twice in between don't matter; the longest phrase
/// that fits is taken, and none is found inside another.
pub fn find_phrases(words: &[Spoken], phrases: &[String], fillers: &[String]) -> Vec<(usize, usize)> {
    let phrases: Vec<Vec<String>> = phrases.iter().map(|p| p.split_whitespace().map(plain_word).filter(|w| !w.is_empty()).collect::<Vec<_>>()).filter(|p| !p.is_empty()).collect();
    let plain: Vec<String> = words.iter().map(|w| plain_word(&w.text)).collect();
    let fits = |i: usize, p: &[String]| -> Option<usize> {
        let (mut last, mut k) = (i, 0);
        for j in i..words.len() {
            if j > i && words[j].start - words[j - 1].end > PHRASE_PAUSE {
                return None;
            }
            if plain[j] == p[k] {
                (last, k) = (j, k + 1);
                if k == p.len() {
                    return Some(last);
                }
            } else if k == 0 || !(plain[j] == plain[last] || matches_entry(fillers, &plain[j])) {
                return None;
            }
        }
        None
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        match phrases.iter().filter_map(|p| fits(i, p)).max() {
            Some(last) => {
                out.push((i, last));
                i = last + 1;
            }
            None => i += 1,
        }
    }
    out
}

/// Ordinary words that start like a foul one.
pub const FINE_STEMS: &[&str] = &["cocktail", "cockpit", "peacock", "shitake", "dokter", "kakao", "moerkoffie", "titan", "title", "assess", "asset", "assist", "assum", "assign", "assoc", "assur", "assembl", "fokus"];

/// Phrases that mean "that take was wrong, again": Find retakes puts a marker
/// where one is said.
pub const RETAKE_PHRASES: &[&str] = &[
    "let me try that again", "let me redo that", "let me do that again", "let me start over", "let me say that again", "take two", "one more time", "scratch that", "start again", "from the top",
    "let me redo", "let's redo", "let's try that again", "let's do that again", "let's say that again", "let's start over", "let's go again",
];

/// Those added in 1.0.3: a list saved by an earlier version gets them once.
pub const RETAKE_PHRASES_NEW: &[&str] = &["let me redo", "let's redo", "let's try that again", "let's do that again", "let's say that again", "let's start over", "let's go again"];

/// The word lists in use (Preferences > Captions & Words). Entries are lower
/// case; one ending in `*` matches every word starting with the rest.
#[derive(Clone, Debug, PartialEq)]
pub struct WordLists {
    pub foul: Vec<String>,
    /// Never foul, even when a foul entry matches.
    pub fine: Vec<String>,
    pub retake: Vec<String>,
    /// Filler words ("um", "uh") cut by Cut fillers.
    pub filler: Vec<String>,
}

/// Fillers found by default (word* for word starts).
pub const FILLERS: &[&str] = &["um", "umm", "uh", "uhh", "uhm", "erm", "er", "ah", "hmm", "mm", "mhm"];

impl Default for WordLists {
    fn default() -> Self {
        WordLists {
            foul: FOUL_STEMS.iter().map(|s| format!("{s}*")).chain(FOUL_EXACT.iter().map(|s| s.to_string())).collect(),
            fine: FINE_STEMS.iter().map(|s| format!("{s}*")).collect(),
            retake: RETAKE_PHRASES.iter().map(|s| s.to_string()).collect(),
            filler: FILLERS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

static WORDS: std::sync::RwLock<Option<WordLists>> = std::sync::RwLock::new(None);

/// Use these lists from now on (the preferences changed).
pub fn set_word_lists(w: WordLists) {
    if let Ok(mut g) = WORDS.write() {
        *g = Some(w);
    }
}

fn word_lists() -> WordLists {
    WORDS.read().ok().and_then(|g| g.clone()).unwrap_or_default()
}

/// A list entry (or the text typed for one) as kept: lower case, single
/// spaces, no commas.
pub fn word_entry(text: &str) -> String {
    text.replace(',', " ").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

fn matches_entry(list: &[String], w: &str) -> bool {
    list.iter().any(|e| match e.strip_suffix('*') {
        Some(stem) => !stem.is_empty() && w.starts_with(stem),
        None => e == w,
    })
}

/// `word` is foul by `lists`.
pub fn is_foul_in(lists: &WordLists, word: &str) -> bool {
    let w: String = word.chars().filter(|c| c.is_alphabetic() || *c == '\'').collect::<String>().to_lowercase();
    !w.is_empty() && !matches_entry(&lists.fine, &w) && matches_entry(&lists.foul, &w)
}

pub fn is_filler_in(lists: &WordLists, word: &str) -> bool {
    let w: String = word.chars().filter(|c| c.is_alphabetic() || *c == '\'').collect::<String>().to_lowercase();
    !w.is_empty() && matches_entry(&lists.filler, &w)
}

/// True for a foul word (any case, punctuation around it ignored).
pub fn is_foul(word: &str) -> bool {
    match WORDS.read() {
        Ok(g) => match &*g {
            Some(l) => is_foul_in(l, word),
            None => is_foul_in(&WordLists::default(), word),
        },
        Err(_) => false,
    }
}

/// "f***": the first letter kept, the rest starred (punctuation kept).
pub fn mask_word(word: &str) -> String {
    let mut seen = false;
    word.chars()
        .map(|c| {
            if c.is_alphabetic() {
                if seen {
                    return '*';
                }
                seen = true;
            }
            c
        })
        .collect()
}

impl Editor {
    /// Censor: every foul word in the captions is masked ("f***") and muted
    /// on the tracks marked CC Captions (none marked: only masked) by a short
    /// duck at -60 dB, placed by the word's share of its line. One undo step.
    pub fn censor(&mut self) -> String {
        let tracks = self.cc_tracks();
        let mut spans = Vec::new();
        let mut caps = self.captions.clone();
        for c in &mut caps {
            let total = c.text.chars().count().max(1) as f64;
            let len = c.end - c.start;
            let mut out = String::new();
            let mut pos = 0usize;
            for (i, part) in c.text.split(' ').enumerate() {
                if i > 0 {
                    out.push(' ');
                }
                let n = part.chars().count();
                if is_foul(part) {
                    out.push_str(&mask_word(part));
                    let a = c.start + len * pos as f64 / total;
                    let b = c.start + len * (pos + n) as f64 / total;
                    spans.push(((a - 0.08).max(c.start - 0.05).max(0.0), b + 0.08));
                } else {
                    out.push_str(part);
                }
                pos += n + 1;
            }
            c.text = out;
        }
        if spans.is_empty() {
            return if self.captions.is_empty() { "Censor works on captions: make them first (Transcribe speech in the Transcript panel)".into() } else { "Censor: no foul words in the captions".into() };
        }
        self.record_edit("Censor");
        self.captions = caps;
        for &t in &tracks {
            for &(a, b) in &spans {
                // Not twice over the same word.
                if self.tracks[t].ducks.iter().any(|d| d.start < b && a < d.end && d.db <= -59.0) {
                    continue;
                }
                let d = super::audio::Duck { start: a, end: b, db: -60.0, fade_in: 0.02, fade_out: 0.02 };
                self.tracks[t].ducks.push(d);
            }
            self.tracks[t].ducks.sort_by(|x, y| x.start.total_cmp(&y.start));
        }
        if tracks.is_empty() {
            return format!("Censored {} word(s) in the captions; no channel is marked CC Captions, so nothing was muted (undo to take it back)", spans.len());
        }
        format!("Censored {} word(s): masked in the captions and muted on the CC channels (adjust the mutes like any volume zone; undo to take it back)", spans.len())
    }
}

/// Why Transcribe doesn't run: no track is marked CC Captions.
pub const NO_CC: &str = "No channel is marked CC Captions: right-click the name of the audio channel with the speech (the microphone) and turn on CC Captions, then Transcribe";

impl Editor {
    /// The audio tracks marked CC Captions: the only ones transcribed (and
    /// muted by Censor).
    pub fn cc_tracks(&self) -> Vec<usize> {
        self.tracks.iter().enumerate().filter(|(_, t)| t.kind == super::editor::TrackKind::Audio && t.cc).map(|(i, _)| i).collect()
    }

    /// Tracks with speech for keeping captions with their clips: marked CC, else marked Voice
    /// (either flag is enough), else none (the callers then use every audio track).
    pub fn speech_tracks(&self) -> Vec<usize> {
        let audio = |t: &super::editor::Track| t.kind == super::editor::TrackKind::Audio;
        let cc: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| audio(t) && t.cc).map(|(i, _)| i).collect();
        if !cc.is_empty() {
            return cc;
        }
        let voice: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| audio(t) && t.voice).map(|(i, _)| i).collect();
        if !voice.is_empty() {
            return voice;
        }
        // Neither flag: tracks named like a microphone / voice (OBS labels its mic
        // "1-0 Microphone"), so game audio and music aren't transcribed into the captions.
        let named = |t: &super::editor::Track| {
            let n = format!("{} {}", t.name, t.label).to_lowercase();
            ["mic", "voice", "vocal", "narration", "commentary"].iter().any(|w| n.contains(w))
        };
        self.tracks.iter().enumerate().filter(|(_, t)| audio(t) && named(t)).map(|(i, _)| i).collect()
    }
}

/// Burns `text` into a planar 4:2:0 frame: white letters on a dark box,
/// centred near the bottom (wrapped to 80% of the width).
#[cfg(test)]
pub fn burn_i420(buf: &mut [u8], w: usize, h: usize, text: &str) {
    burn_i420_at(buf, w, h, text, false);
}

/// As `burn_i420`, at the top of the frame when `top` (a title is at the bottom).
#[cfg(test)]
pub fn burn_i420_at(buf: &mut [u8], w: usize, h: usize, text: &str, top: bool) {
    if text.trim().is_empty() || w < 64 || h < 64 {
        return;
    }
    // Letter size from the frame height (about 1/24 of it for capitals).
    let scale = ((h as f32 / 24.0) / 8.0).round().max(1.0) as i32;
    let lines = font::wrap(text.trim(), (w as f32 * 0.8) as i32, scale);
    let lh = font::line_height(scale) + 2 * scale;
    let pad = 3 * scale;
    let box_w = lines.iter().map(|l| font::measure(l, scale)).max().unwrap_or(0) + 4 * pad;
    let box_h = lines.len() as i32 * lh + 2 * pad;
    let (bx, by) = ((w as i32 - box_w) / 2, if top { h as i32 / 14 } else { h as i32 - box_h - (h as i32 / 14) });
    // The letters, white on black, in a canvas of the box's size.
    let mut c = crate::gfx::Canvas::new(box_w.max(1), box_h.max(1));
    for (i, l) in lines.iter().enumerate() {
        let lw = font::measure(l, scale);
        c.text((box_w - lw) / 2, pad + i as i32 * lh + scale, l, scale, 0xFFFF_FFFF);
    }
    let px = c.pixels();
    let ysz = w * h;
    let csz = (w / 2) * (h / 2);
    for y in 0..box_h {
        let fy = by + y;
        if fy < 0 || fy >= h as i32 {
            continue;
        }
        for x in 0..box_w {
            let fx = bx + x;
            if fx < 0 || fx >= w as i32 {
                continue;
            }
            let cov = ((px[(y * box_w + x) as usize] >> 8) & 255) as f32 / 255.0;
            let i = fy as usize * w + fx as usize;
            // The box darkens what's behind (to 35%), the letters go white.
            let dark = 16.0 + (buf[i] as f32 - 16.0) * 0.35;
            buf[i] = (dark + (235.0 - dark) * cov).round() as u8;
            if fx % 2 == 0 && fy % 2 == 0 {
                let ci = (fy as usize / 2) * (w / 2) + fx as usize / 2;
                for base in [ysz, ysz + csz] {
                    let v = buf[base + ci] as f32;
                    let d = 128.0 + (v - 128.0) * 0.35;
                    buf[base + ci] = (d + (128.0 - d) * cov).round() as u8;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The Captions window (beside the timeline; it doesn't block it)

pub struct CaptionsWindow {
    pub rect: Rect,
    content_h: i32,
    /// The content's height changed when last drawn (its window is resized).
    pub resized: bool,
    scroll: i32,
    grab: Option<(i32, i32)>,
    offset: (i32, i32),
    /// The line being typed into.
    editing: Option<usize>,
    field: TextField,
    /// Last click on a line (line, when): a second click soon after retypes it.
    last_click: Option<(usize, std::time::Instant)>,
    /// Stays open when clicked off.
    /// 0 closes when you click elsewhere, 1 stays open, 2 stays in front of every window.
    pub pin: u8,
    /// Drawn in its own popup window (filling it) instead of over the panels.
    pub detached: bool,
}

pub enum CaptionsUi {
    /// Captions from speech was clicked.
    Transcribe,
    None,
    Close,
    Notify(String),
}

impl Editor {
    /// Removes every caption (one undo step); returns how many there were.
    pub fn clear_captions(&mut self) -> usize {
        let n = self.captions.len();
        if n > 0 || !self.words.is_empty() {
            self.record_edit("Clear all captions");
            self.captions.clear();
            // The recogniser's word times go too (they'd come back as cuts by text).
            self.words_mut().clear();
            // Transcript selection / edit indices would otherwise point past the list.
            self.transcript.clear_lines_ui();
        }
        n
    }
}

impl CaptionsWindow {
    pub fn new() -> Self {
        CaptionsWindow { rect: Rect::default(), content_h: 0, resized: false, scroll: 0, grab: None, offset: (0, 0), editing: None, field: TextField::default(), last_click: None, pin: 0, detached: false }
    }

    /// Starts typing into line `i` (e.g. one just added).
    pub fn edit(&mut self, ed: &Editor, i: usize) {
        if let Some(c) = ed.captions.get(i) {
            self.editing = Some(i);
            self.field.set(&c.text);
            self.field.select_all();
            self.field.focused = true;
        }
    }

    /// Its size as a popup window (width, height) at UI scale `s`, and the
    /// strip that drags it (the title bar left of Pin and x).
    pub fn popup_size(&self, s: i32) -> (i32, i32, (i32, i32, i32, i32)) {
        let w = 520 * s;
        let h = if self.content_h > 0 { self.content_h } else { 420 * s };
        (w, h, (0, 0, w - 170 * s, 30 * s))
    }

    /// The window is typing (keys belong to it).
    pub fn typing(&self) -> bool {
        self.editing.is_some()
    }

    pub fn draw(&mut self, ui: &mut Ui, ed: &mut Editor) -> CaptionsUi {
        let th = ui.th;
        let s = ui.s();
        let rh = ui.m.row_h;
        let full = ui.c.bounds();
        let mut res = CaptionsUi::None;
        let w = (520 * s).min(full.w - 20 * s);
        let h = if self.content_h > 0 { self.content_h } else { 420 * s }.min(full.h - ui.m.menu_h - ui.m.status_h - 20 * s);
        let x = (full.right() - w - 30 * s + self.offset.0).clamp(full.x, full.right() - w);
        let y = (full.y + ui.m.menu_h + 50 * s + self.offset.1).clamp(full.y + ui.m.menu_h, (full.bottom() - ui.m.status_h - h).max(full.y));
        let b = if self.detached { full } else { Rect::new(x, y, w, h) };
        self.rect = if self.detached { Rect::default() } else { b };
        ui.popup_box_r(b, if self.detached { 0 } else { 8 * s }, !self.detached);
        ui.c.push_clip(b);
        let title = Rect::new(b.x, b.y, b.w, 30 * s);
        let pin_x = super::timeline_popups::pin_chip3(ui, id("cc-pin"), title, title.right() - 28 * s, &mut self.pin);
        let tb = ui.behave(id("cc-title"), Rect::new(title.x, title.y, pin_x - title.x - 4 * s, title.h));
        if tb.held && !self.detached {
            let g = *self.grab.get_or_insert((ui.inp.mx - self.offset.0, ui.inp.my - self.offset.1));
            self.offset = (ui.inp.mx - g.0, ui.inp.my - g.1);
        } else {
            self.grab = None;
        }
        ui.c.text(b.x + 14 * s, b.y + 9 * s, &format!("Captions ({})", ed.captions.len()), s, th.text);
        if ui.close_button(id("cc-x"), Rect::new(title.right() - 28 * s, title.y + 4 * s, 22 * s, 22 * s)) {
            res = CaptionsUi::Close;
        }
        let pad = 14 * s;
        let inner = Rect::new(b.x + pad, title.bottom(), b.w - 2 * pad, b.h - title.h - pad);
        let mut yy = inner.y;
        yy += ui.text_wrap(
            Rect::new(inner.x, yy, inner.w, 0),
            "Click a line to go there, double-click to retype it. Captions move with Finish cuts. Add lines with right click on the timeline or in the Transcript panel (which also imports and exports .srt files).",
            th.text_dim,
        );
        yy += 6 * s;
        // Switch.
        let label = "Show on the preview";
        let cw = chip_w(ui, label);
        if chip(ui, id_n("cc-sw", 0), Rect::new(inner.x, yy, cw, rh), label, ed.cap_show) {
            ed.cap_show = !ed.cap_show;
        }
        ui.tip(Rect::new(inner.x, yy, cw, rh), "The line under the playhead over the picture. Burning captions into the video is chosen when exporting.");
        yy += rh + 8 * s;

        // The lines.
        let n = ed.captions.len();
        let row_h = rh + 4 * s;
        let list = Rect::new(inner.x, yy, inner.w, (n.clamp(3, 9) as i32) * row_h);
        ui.c.fill_rect(list, th.panel_alt);
        let list_full = list;
        let list = ui.vscroll(id("cc-bar"), list, &mut self.scroll, n as i32 * row_h, row_h * 2);
        if n == 0 {
            ui.text_center(list, "No captions yet: Captions from speech (below), or add lines in the Transcript panel", th.text_faint);
        }
        ui.c.push_clip(list);
        let fps = ed.fps;
        let now = ed.program.position;
        let mut action: Option<(usize, u8)> = None;
        let mut commit: Option<(usize, String)> = None;
        for i in 0..n {
            let ry = list.y + i as i32 * row_h - self.scroll;
            if ry + row_h < list.y || ry > list.bottom() {
                continue;
            }
            let c = ed.captions[i].clone();
            let rr = Rect::new(list.x, ry, list.w, row_h);
            let on_now = now >= c.start && now < c.end;
            if on_now {
                ui.c.fill_rect(rr, with_alpha(th.accent, 40));
            }
            let tc = super::editor::timecode(c.start, fps).to_string();
            let tw = ui.measure("00:00:00:00") + 10 * s;
            let tr = Rect::new(rr.x + 6 * s, ry, tw, row_h);
            let tbh = ui.behave(id_n("cc-time", i), tr);
            ui.text_left(tr, &tc, if tbh.hovered { th.accent_hover } else { th.text_dim });
            ui.tip(tr, &format!("Go there ({:.1} s long); double-click to retype", c.end - c.start));
            if tbh.clicked {
                action = Some((i, 0));
            }
            let bw = 22 * s;
            let xr = Rect::new(rr.right() - bw - 4 * s, ry + 2 * s, bw, row_h - 4 * s);
            ui.tip(xr, "Delete this line");
            if ui.button(id_n("cc-b3", i), xr, "x") {
                action = Some((i, 3));
            }
            let text_r = Rect::new(tr.right() + 4 * s, ry + 2 * s, xr.x - tr.right() - 10 * s, row_h - 4 * s);
            if self.editing == Some(i) {
                self.field.focused = true;
                let ev = self.field.ui(ui, text_r, "Type the caption...");
                if ev.enter || ev.tab.is_some() || !self.field.focused {
                    commit = Some((i, self.field.text.clone()));
                }
            } else {
                let b2 = ui.behave(id_n("cc-text", i), text_r);
                if b2.hovered {
                    ui.c.fill_round_rect(text_r, 3 * s, th.button_hover);
                }
                let shown = if c.text.is_empty() { "(empty - double-click to type)".to_string() } else { c.text.replace('\n', " / ") };
                ui.text_left(text_r.shrink_xy(6 * s, 0), &shown, if c.text.is_empty() { th.text_faint } else { th.text });
                if b2.clicked {
                    action = Some((i, 0));
                }
            }
        }
        ui.c.pop_clip();
        if let Some((i, text)) = commit {
            commit_line(ed, i, text);
            self.editing = None;
        }
        if let Some((i, k)) = action {
            match k {
                0 => {
                    // One click: go there (playhead and timeline); a second soon after: retype it.
                    let at = std::time::Instant::now();
                    let again = self.last_click.is_some_and(|(j, t)| j == i && at.duration_since(t).as_millis() < 450);
                    ed.go_to_caption(i);
                    if again {
                        self.last_click = None;
                        self.edit(ed, i);
                    } else {
                        self.last_click = Some((i, at));
                    }
                }
                3 => {
                    ed.record_edit("Delete caption");
                    ed.captions.remove(i);
                    self.editing = None;
                }
                _ => {}
            }
        }
        yy = list_full.bottom() + 8 * s;
        ui.c.hline(inner.x, inner.right(), yy, 1, th.border);
        yy += 6 * s;
        // Tiephoid's own recogniser (needs its trained model, speech.tiem).
        let auto = Rect::new(inner.x, yy, 200 * s, rh);
        let have = can_hear();
        let clear = "Clear all";
        let cbw = ui.measure(clear) + 20 * s;
        let cr = Rect::new(inner.right() - cbw, yy, cbw, rh);
        if let Some(j) = &ed.speech {
            // Progress, as in the Transcript panel.
            let pct = (j.progress.load(std::sync::atomic::Ordering::Relaxed) / 10).min(100) as i32;
            ui.progress_bar(auto, pct as f32 / 100.0, false);
            ui.text_center(auto, &format!("Listening... {pct}%"), th.text);
            if ui.button(id("cc-speech-stop"), Rect::new(auto.right() + 6 * s, yy, 80 * s, rh), "Cancel") {
                j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        } else if ui.button(id("cc-speech"), auto, "Captions from speech") {
            res = CaptionsUi::Transcribe;
        }
        ui.tip(auto, if have { "Listens to the channels marked CC (or Voice, or named like a mic) and adds lines where there are none yet. Everything is heard on this PC. Check the lines." } else { "An optional extra. Needs a speech model: click to see how to get one." });
        if ed.captions.is_empty() {
            ui.c.fill_round_rect(cr, 4 * s, with_alpha(th.button, 110));
            ui.text_center(cr, clear, th.text_faint);
        } else {
            if ui.button(id("cc-clear"), cr, clear) {
                let n = ed.clear_captions();
                // List above already used the pre-clear count; drop edit state for next frame.
                self.editing = None;
                self.last_click = None;
                self.scroll = 0;
                res = CaptionsUi::Notify(format!("Cleared {n} caption line(s); Ctrl+Z brings them back"));
            }
            ui.tip(cr, "Remove every caption line (one undo step: Ctrl+Z brings them back)");
        }
        yy += rh;
        let h = yy - b.y + pad;
        self.resized = h != self.content_h;
        self.content_h = h;
        ui.c.pop_clip();
        for (k, _) in &ui.inp.keys {
            if *k == crate::platform::Key::Escape && self.editing.is_none() && ui.hover(b) {
                res = CaptionsUi::Close;
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::{active_caption_indices, caption_row_of, caption_speaker_rows, same_speaker, same_speaker_neighbors, Caption};

    fn cap(a: f64, b: f64, text: &str, who: &str) -> Caption {
        Caption { start: a, end: b, text: text.into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: who.into() }
    }

    #[test]
    fn speaker_rows_keep_one_lane_per_who() {
        let caps = vec![
            cap(0.0, 2.0, "hello", "Ann"),
            cap(1.0, 3.0, "hi", "Ben"),
            cap(4.0, 5.0, "again", "Ann"),
            cap(6.0, 7.0, "solo", ""),
        ];
        let rows = caption_speaker_rows(&caps);
        assert_eq!(rows, ["Ann", "Ben", ""]);
        assert_eq!(caption_row_of(&caps, 0, &rows), 0);
        assert_eq!(caption_row_of(&caps, 1, &rows), 1);
        assert_eq!(caption_row_of(&caps, 2, &rows), 0);
        assert_eq!(caption_row_of(&caps, 3, &rows), 2);
    }

    #[test]
    fn active_stack_orders_oldest_first_newest_primary() {
        let caps = vec![
            cap(0.0, 5.0, "Ann talking", "Ann"),
            cap(2.0, 4.0, "Ben overlaps", "Ben"),
            cap(10.0, 11.0, "later", "Ann"),
        ];
        let at = active_caption_indices(&caps, 3.0);
        assert_eq!(at, [0, 1], "both speakers active; Ann older, Ben primary (last)");
        assert!(active_caption_indices(&caps, 10.5) == [2]);
        assert!(active_caption_indices(&caps, 6.0).is_empty());
    }

    #[test]
    fn lines_of_one_voice_never_sit_on_each_other() {
        let mut ed = crate::app::editor::Editor::default();
        let a = ed.add_caption(0.0, "one");
        let (s, e) = (ed.captions[a].start, ed.captions[a].end);
        // Added inside it: starts where it ends.
        let b = ed.add_caption(1.0, "two");
        assert!((ed.captions[b].start - e).abs() < 1e-9 && s == 0.0, "{:?}", ed.captions);
        // Another voice may sit on it; given the first one's voice, it moves after both.
        ed.captions[b].who = "Someone else".into();
        ed.captions[b].start = 0.5;
        ed.captions[b].end = 1.5;
        assert_eq!(ed.settle_caption(b), None, "another voice: it stays");
        ed.captions[b].who = ed.captions[a].who.clone();
        let j = ed.settle_caption(b).expect("moved");
        assert!((ed.captions[j].start - e).abs() < 1e-9 && (ed.captions[j].end - ed.captions[j].start - 1.0).abs() < 1e-9, "{:?}", ed.captions);
    }

    #[test]
    fn same_speaker_neighbors_ignore_other_voices() {
        let caps = vec![
            cap(0.0, 2.0, "a", "Ann"),
            cap(1.0, 3.0, "b", "Ben"),
            cap(4.0, 6.0, "c", "Ann"),
        ];
        let (lo, hi) = same_speaker_neighbors(&caps, 0);
        assert!((lo - 0.0).abs() < 1e-9);
        assert!((hi - 4.0).abs() < 1e-9, "Ann's next is at 4, not Ben at 1: hi={hi}");
        let (lo2, hi2) = same_speaker_neighbors(&caps, 1);
        assert!((lo2 - 0.0).abs() < 1e-9 && hi2 == f64::MAX, "Ben alone on their lane: lo={lo2} hi={hi2}");
        assert!(same_speaker("Ann", "ann") && !same_speaker("Ann", "Ben"));
        // Two of the same voice on top of each other: neither holds the other.
        let over = vec![cap(0.0, 2.0, "a", ""), cap(0.0, 2.0, "b", ""), cap(5.0, 6.0, "c", "")];
        assert_eq!(same_speaker_neighbors(&over, 0), (0.0, 5.0));
        assert_eq!(same_speaker_neighbors(&over, 1), (0.0, 5.0));
    }

    #[test]
    fn single_speaker_rows_stay_one_lane() {
        let caps = vec![cap(0.0, 1.0, "one", "Mic"), cap(2.0, 3.0, "two", "Mic")];
        assert_eq!(caption_speaker_rows(&caps).len(), 1);
        assert_eq!(active_caption_indices(&caps, 0.5), [0]);
    }

    /// Voice-training stage 1: only lines a person confirmed count as material.
    #[test]
    fn confirmed_lines_are_training_material() {
        use super::{commit_line, confirm_all_captions, is_training_material, training_material, Caption};
        use crate::app::editor::Editor;

        let cap = |t: &str, conf: bool| Caption {
            start: 0.0,
            end: 1.0,
            text: t.into(),
            top: false,
            color: 0,
            check: false,
            confirmed: conf,
            heard: 0, chan: 0, who: String::new(),
        };
        assert!(!is_training_material(&cap("hello", false)));
        assert!(is_training_material(&cap("hello", true)));
        assert!(!is_training_material(&cap("   ", true)), "empty text is never material");

        let mut ed = Editor::default();
        ed.captions = vec![
            cap("guess from speech", false),
            cap("typed by hand", true),
            cap("", true),
        ];
        let mat: Vec<&str> = training_material(&ed.captions).iter().map(|c| c.text.as_str()).collect();
        assert_eq!(mat, ["typed by hand"]);

        // Enter as-is confirms one line (same path as the Transcript).
        commit_line(&mut ed, 0, "guess from speech".into());
        assert!(ed.captions[0].confirmed && !ed.captions[0].check);
        assert_eq!(training_material(&ed.captions).len(), 2);
        ed.undo();
        assert!(!ed.captions[0].confirmed);

        ed.captions[0].check = true;
        assert_eq!(confirm_all_captions(&mut ed), 1, "only the speech guess was still open");
        assert!(ed.captions.iter().all(|c| c.confirmed && !c.check));
        assert_eq!(training_material(&ed.captions).len(), 2, "empty line still excluded");
        assert_eq!(confirm_all_captions(&mut ed), 0);
        ed.undo();
        assert!(!ed.captions[0].confirmed && ed.captions[0].check);
        assert!(ed.captions[1].confirmed);
    }

    #[test]
    fn typing_or_enter_confirms_a_line() {
        use super::{commit_line, Caption};
        use crate::app::editor::Editor;

        let mut ed = Editor::default();
        ed.captions = vec![Caption {
            start: 0.0,
            end: 2.0,
            text: "from speech".into(),
            top: false,
            color: 0,
            check: true,
            confirmed: false,
            heard: 0, chan: 0, who: String::new(),
        }];
        // Enter as-is: person agrees the line is right.
        commit_line(&mut ed, 0, "from speech".into());
        assert!(ed.captions[0].confirmed && !ed.captions[0].check);
        ed.undo();
        assert!(!ed.captions[0].confirmed && ed.captions[0].check);

        // Retype: also confirms.
        commit_line(&mut ed, 0, "from speech fixed".into());
        assert_eq!(ed.captions[0].text, "from speech fixed");
        assert!(ed.captions[0].confirmed && !ed.captions[0].check);
    }

    #[test]
    fn confirmed_survives_project_save() {
        use super::Caption;
        use crate::app::editor::Editor;

        let mut ed = Editor::default();
        ed.captions = vec![
            Caption {
                start: 1.0,
                end: 2.0,
                text: "kept".into(),
                top: false,
                color: 0,
                check: false,
                confirmed: true,
                heard: 0, chan: 0, who: "Mic".into(),
            },
            Caption {
                start: 3.0,
                end: 4.0,
                text: "not yet".into(),
                top: false,
                color: 0,
                check: true,
                confirmed: false,
                heard: 0, chan: 0, who: String::new(),
            },
        ];
        let text = ed.project_text(None, false);
        let mut back = Editor::default();
        back.load_project_text(&text, None).unwrap();
        assert_eq!(back.captions.len(), 2);
        assert!(back.captions[0].confirmed && back.captions[0].who == "Mic");
        assert!(!back.captions[1].confirmed && back.captions[1].check);
    }

    #[test]
    fn srt_import_leaves_lines_unconfirmed() {
        use super::from_srt;
        let srt = "1\n00:00:01,000 --> 00:00:02,000\nHello\n\n";
        let caps = from_srt(srt);
        assert_eq!(caps.len(), 1);
        assert!(!caps[0].confirmed, "imports wait for Confirm all or Enter");
    }

    #[test]
    fn speech_tracks_prefer_flags_then_mic_names() {
        use crate::app::editor::{Editor, TrackKind};
        let mut ed = Editor::default();
        ed.add_track(TrackKind::Audio, "");
        let a: Vec<usize> = (0..ed.tracks.len()).filter(|&i| ed.tracks[i].kind == TrackKind::Audio).collect();
        ed.tracks[a[0]].label = "2-0 Game".into();
        ed.tracks[a[1]].label = "1-0 Microphone".into();
        assert_eq!(ed.speech_tracks(), vec![a[1]], "the mic by its name");
        ed.tracks[a[0]].voice = true;
        assert_eq!(ed.speech_tracks(), vec![a[0]], "a Voice flag wins over names");
        ed.tracks[a[1]].cc = true;
        assert_eq!(ed.speech_tracks(), vec![a[1]], "CC wins over Voice");
    }

    /// The tests that make or remove the settings folder's speech.tiem take turns.
    static MODEL_FILE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// (An app started by another test meanwhile moves it to the models folder.)
    fn no_model() {
        for d in [crate::app::prefs::config_dir(), crate::app::voice_fit::models_dir()].into_iter().flatten() {
            let _ = std::fs::remove_file(d.join("speech.tiem"));
        }
    }

    #[test]
    fn lines_without_spaces_stay_without() {
        let w = |t: &str, s: f64| crate::media::speech::Word { start: s, end: s + 0.2, text: t.into(), doubt: false };
        let l = lines_from_words(&[w("日", 0.0), w("本", 0.2), w("語。", 0.4), w("OK", 0.6), w("then", 0.8)]);
        assert_eq!(l[0].text, "日本語。 OK then");
        // Lines are as long in Greek as in English.
        let l = lines_from_words(&[w("καλημέρα", 0.0), w("σε", 0.2), w("όλους", 0.4), w("τους", 0.6), w("φίλους", 0.8)]);
        assert_eq!(l.len(), 1);
    }

    /// C8: without a speech.tiem the UI path fails before spawning (cheap check).
    #[test]
    fn start_speech_needs_a_model_file() {
        use crate::app::editor::{tests_support::add, Editor, TrackKind};
        use crate::media::audio::Pcm;
        let mut e = Editor::default();
        let mid = add(&mut e, 1, 2.0);
        e.insert_media(mid, 0.0, None);
        let mic = e.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().clone();
        e.tracks[mic.track].cc = true;
        e.audio.insert_pcm(mic.media, mic.stream, std::sync::Arc::new(Pcm::from_samples(48_000, vec![0i16; 48_000 * 2 * 2])));
        let _turn = MODEL_FILE.lock().unwrap_or_else(|e| e.into_inner());
        // Test config_dir has no speech.tiem.
        no_model();
        let err = e.start_speech().unwrap_err();
        assert!(err.contains("speech model") && err.contains("Transcript panel"), "{err}");
        assert!(e.speech.is_none());
    }

    /// Transcribe with Whisper on a cut-up timeline, as the editor does it: the
    /// words come out at their new places. TIEPHOID_WHISPER_MODEL=<ggml>
    /// TIEPHOID_WHISPER_AUDIO=<wav: three sentences, at 1.2, 8.9 and 13.5 s>.
    #[test]
    #[ignore]
    fn whisper_on_a_cut_up_timeline() {
        use crate::app::editor::{tests_support::add, Editor, TrackKind};
        let (Ok(mp), Ok(ap)) = (std::env::var("TIEPHOID_WHISPER_MODEL"), std::env::var("TIEPHOID_WHISPER_AUDIO")) else { return };
        let pcm = crate::media::audio::decode_stream(std::path::Path::new(&ap), 0, 48_000, &std::sync::atomic::AtomicU32::new(0), &std::sync::atomic::AtomicBool::new(false)).expect("audio");
        let mut e = Editor::default();
        let mid = add(&mut e, 1, 16.0);
        e.insert_media(mid, 0.0, None);
        let mic = e.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().clone();
        e.tracks[mic.track].cc = true;
        e.audio.insert_pcm(mic.media, mic.stream, std::sync::Arc::new(pcm));
        e.clips.clear();
        // (in, start, length, speed): split only at 3.0 (in "destroyed"); 7.2 - 8.5
        // cut out; the last sentence twice as fast.
        for (k, (inp, start, dur, speed)) in [(13.3, 11.7, 0.95, 2.0), (0.0, 0.0, 3.0, 1.0), (3.0, 3.0, 4.2, 1.0), (8.5, 7.2, 4.5, 1.0)].into_iter().enumerate() {
            let mut c = mic.clone();
            (c.id, c.in_point, c.start, c.dur, c.speed) = (900 + k as u64, inp, start, dur, speed);
            e.clips.push(c);
        }
        let _turn = MODEL_FILE.lock().unwrap_or_else(|e| e.into_inner());
        crate::app::voice_fit::set_pick(&crate::app::whisper_models::pick_file(std::path::Path::new(&mp), "en"));
        let started = e.start_speech();
        crate::app::voice_fit::set_pick("");
        started.expect("starts");
        let said = loop {
            if let Some(s) = e.poll_speech() {
                break s;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        eprintln!("{said}");
        for w in e.words.iter() {
            eprintln!("  {:6.2} - {:6.2}  {}", w.start, w.end, w.text);
        }
        for c in &e.captions {
            eprintln!("  [{:6.2} - {:6.2}] {}", c.start, c.end, c.text);
        }
        let at = |t: &str| e.words.iter().find(|w| w.text.to_lowercase().starts_with(t)).unwrap_or_else(|| panic!("no {t}")).start;
        assert!((at("company") - 1.7).abs() < 0.4 && (at("his") - 7.65).abs() < 0.4 && (at("dentist") - 12.05).abs() < 0.3);
        assert!(e.words.iter().all(|w| w.end > w.start && w.end <= 12.66));
        assert!(e.words.windows(2).all(|w| w[0].start <= w[1].start));
    }

    /// With no speech model on the PC, Transcribe and Cut fillers say one is needed
    /// and where to get it, and nothing starts. Captions that are there still work.
    #[test]
    fn speech_features_ask_for_a_voice_model() {
        use crate::app::menu::Action;
        let _turn = MODEL_FILE.lock().unwrap_or_else(|e| e.into_inner());
        no_model();
        assert!(model_path().is_none(), "no voice model comes with the program");
        for a in [Action::Transcribe, Action::CutFillers] {
            let mut app = crate::app::Tiephoid::new(Vec::new());
            app.apply(a);
            assert!(matches!(app.ask, Some(crate::app::project_ops::Ask::VoiceModel)));
            assert!(app.status.contains("speech model") && app.editor.speech.is_none(), "{}", app.status);
        }
        // Captions that are there (an .srt) work without a model.
        let mut app = crate::app::Tiephoid::new(Vec::new());
        app.editor.add_caption(0.0, "um hello there");
        app.apply(Action::CutFillers);
        assert!(app.ask.is_none() && app.status.contains("Flagged 1"), "{}", app.status);
    }

    /// C8: Transcribe returns at once; a bad .tiem is loaded on the worker and
    /// the failure arrives through poll_speech (not as a UI-thread freeze).
    #[test]
    fn start_speech_loads_model_on_the_worker() {
        use crate::app::editor::{tests_support::add, Editor, TrackKind};
        use crate::media::audio::Pcm;
        let mut e = Editor::default();
        let mid = add(&mut e, 1, 2.0);
        e.insert_media(mid, 0.0, None);
        let mic = e.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().clone();
        e.tracks[mic.track].cc = true;
        e.audio.insert_pcm(mic.media, mic.stream, std::sync::Arc::new(Pcm::from_samples(48_000, vec![0i16; 48_000 * 2 * 2])));
        let _turn = MODEL_FILE.lock().unwrap_or_else(|e| e.into_inner());
        let path = crate::app::prefs::config_dir().unwrap().join("speech.tiem");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"not-a-tiephoid-speech-model").unwrap();
        let msg = e.start_speech().expect("UI returns before Model::load");
        assert!(msg.contains("Listening"), "{msg}");
        assert!(e.speech.is_some());
        let mut got = None;
        for _ in 0..200 {
            if let Some(s) = e.poll_speech() {
                got = Some(s);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let got = got.expect("worker finishes");
        assert!(got.contains("Could not load") || got.contains("not a Tiephoid"), "{got}");
        let _ = std::fs::remove_file(path);
    }

    /// Captions stay with their speech: a move takes them along, a left trim
    /// leaves them where they were, a delete removes them, undo brings them back.
    /// Deleting the track the words were spoken on takes its captions too.
    /// The word lists from the preferences: added, removed and "never foul"
    /// words, and retake phrases.
    #[test]
    fn word_lists_decide_foul_words_and_retakes() {
        let d = WordLists::default();
        assert!(is_foul_in(&d, "Shit!") && !is_foul_in(&d, "cocktail") && !is_foul_in(&d, "hello"));
        let mut l = d.clone();
        l.foul.push(word_entry("Heck"));
        l.foul.push("frick*".into());
        l.foul.retain(|w| w != "damn");
        l.fine.push("shitty".into());
        assert!(is_foul_in(&l, "heck") && !is_foul_in(&l, "hecka"), "an exact entry");
        assert!(is_foul_in(&l, "fricking"), "a * entry matches word starts");
        assert!(!is_foul_in(&l, "damn"), "removed");
        assert!(!is_foul_in(&l, "shitty") && is_foul_in(&l, "shit"), "never foul wins");
        assert_eq!(word_entry("  Let me,  REDO "), "let me redo");
    }

    /// Caption styling: the box padding, the line length, a line at the top,
    /// and karaoke colouring only the spoken part.
    #[test]
    fn caption_styles_shape_the_burned_caption() {
        let cap = Caption { start: 0.0, end: 2.0, text: "one two three four five six seven eight nine ten".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() };
        let st = CaptionStyle::default();
        let (w, h) = (640usize, 360usize);
        let base = caption_patches(w, h, &cap, 1.0, &st, false);
        assert_eq!(base.len(), 2, "box and letters");
        let big = caption_patches(w, h, &cap, 1.0, &CaptionStyle { pad: 3.0, ..st.clone() }, false);
        assert!(big[0].w > base[0].w && big[0].h > base[0].h, "more padding, bigger box");
        let short = caption_patches(w, h, &cap, 1.0, &CaptionStyle { max_chars: 12, ..st.clone() }, false);
        assert!(short[1].h > base[1].h * 2, "short lines: more of them");
        let up = caption_patches(w, h, &Caption { top: true, ..cap.clone() }, 1.0, &st, false);
        assert!(up[1].y < (h / 2) as i32 && base[1].y > (h / 2) as i32, "this line at the top");
        let k = caption_patches(w, h, &cap, 0.5, &CaptionStyle { karaoke: 0xFF00_FFFF, bg: 0, ..st.clone() }, false);
        assert_eq!(k.len(), 2, "letters and the spoken part");
        let lit = |p: &crate::app::design::Patch| p.px.iter().filter(|v| **v >> 24 != 0).count();
        assert!(lit(&k[1]) > 0 && lit(&k[1]) < lit(&k[0]), "only part of it lit");
        // Saved and read back.
        let s2 = CaptionStyle { shadow: crate::app::design::Shadow { on: true, angle: 120.0, fade: 0.05, ..crate::app::design::Shadow::DROP }, inner: crate::app::design::Shadow { on: true, ..crate::app::design::Shadow::INNER }, pad: 2.0, margin: 0.1, max_chars: 20, karaoke: 0xFF11_2233, ..st };
        assert_eq!(CaptionStyle::from_text(&s2.to_text()), s2);
    }

    #[test]
    fn captions_go_with_their_deleted_track() {
        use crate::app::editor::{tests_support::add, TrackKind};
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        let mic = e.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().track;
        e.tracks[mic].cc = true;
        e.captions = vec![Caption { start: 2.0, end: 3.0, text: "spoken".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }, Caption { start: 30.0, end: 31.0, text: "typed after the clips".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        // A second audio track, so the mic track can be deleted.
        e.add_track(TrackKind::Audio, "");
        assert!(e.delete_track(mic));
        assert_eq!(e.captions.len(), 1, "the spoken line went with its track: {:?}", e.captions);
        assert_eq!(e.captions[0].text, "typed after the clips");
        e.undo();
        assert_eq!(e.captions.len(), 2, "undo brings it back");
    }

    #[test]
    fn captions_follow_their_clips() {
        use crate::app::editor::{tests_support::add, DragKind, TrackKind};
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        let b = add(&mut e, 1, 10.0);
        e.insert_media(a, 0.0, None);
        e.insert_media(b, 10.0, None);
        e.captions = vec![
            Caption { start: 2.0, end: 3.0, text: "first clip".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            Caption { start: 12.0, end: 13.0, text: "second clip".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
        ];
        let group_b: Vec<_> = e.clips.iter().filter(|c| c.media == b).cloned().collect();
        // Move the second clip 5 s later: its caption goes along.
        e.begin_drag(DragKind::Move { kind: TrackKind::Video }, group_b.clone(), (0, 0), None, 0);
        e.update_drag(5.0, 0, 0.0);
        e.end_drag();
        assert!((e.captions[1].start - 17.0).abs() < 0.02, "{:?}", e.captions);
        assert!((e.captions[0].start - 2.0).abs() < 1e-9, "the other one stays");
        // Trim the first clip's start to 1 s: the words stay where they are.
        let group_a: Vec<_> = e.clips.iter().filter(|c| c.media == a).cloned().collect();
        e.begin_drag(DragKind::Trim(crate::app::editor::Edge::Left), group_a.clone(), (0, 0), None, 0);
        e.update_drag(1.0, 0, 0.0);
        e.end_drag();
        assert!((e.captions[0].start - 2.0).abs() < 0.02, "{:?}", e.captions);
        // Trim it past its words: the caption goes.
        let group_a: Vec<_> = e.clips.iter().filter(|c| c.media == a).cloned().collect();
        e.begin_drag(DragKind::Trim(crate::app::editor::Edge::Left), group_a, (0, 0), None, 0);
        e.update_drag(3.0, 0, 0.0);
        e.end_drag();
        assert_eq!(e.captions.len(), 1, "trimmed off with its speech: {:?}", e.captions);
        e.undo();
        assert_eq!(e.captions.len(), 2);
        // Delete the second clip: its caption goes, undo brings both back.
        let ids: Vec<u64> = e.clips.iter().filter(|c| c.media == b).map(|c| c.id).collect();
        e.delete_clips(&ids);
        assert_eq!(e.captions.len(), 1);
        assert_eq!(e.captions[0].text, "first clip");
        e.undo();
        assert_eq!(e.captions.len(), 2);
    }

    #[test]
    fn clear_all_captions_is_one_undo_step() {
        let mut ed = crate::app::editor::Editor::default();
        ed.add_caption(1.0, "one");
        ed.add_caption(4.0, "two");
        assert_eq!(ed.clear_captions(), 2);
        assert!(ed.captions.is_empty());
        ed.undo();
        assert_eq!(ed.captions.len(), 2, "undo brings them back");
        assert_eq!(crate::app::editor::Editor::default().clear_captions(), 0);
    }

    /// Regression: Transcript "Clear all" used to keep the pre-clear line count and
    /// then index `ed.captions[i]` for `0..stale_n`, panicking and closing the app.
    #[test]
    fn clear_transcriptions_does_not_leave_stale_line_indices() {
        use crate::media::speech::Word;
        let mut ed = crate::app::editor::Editor::default();
        ed.add_caption(1.0, "one");
        ed.add_caption(4.0, "two");
        ed.words = std::sync::Arc::new(vec![
            Word { start: 1.0, end: 1.4, text: "one".into(), doubt: false },
            Word { start: 4.0, end: 4.5, text: "two".into(), doubt: false },
        ]);
        ed.transcript.focus(1);
        assert_eq!(crate::app::transcript::selected_line(&ed.transcript), Some(1));
        // UI pattern that crashed: capture count, clear, then only index 0..live_len.
        let stale = ed.captions.len();
        assert_eq!(stale, 2);
        assert_eq!(ed.clear_captions(), 2);
        assert!(ed.captions.is_empty() && ed.words.is_empty());
        assert_eq!(crate::app::transcript::selected_line(&ed.transcript), None);
        assert!(!ed.transcript.typing());
        let live = ed.captions.len();
        assert_eq!(live, 0);
        for i in 0..live {
            let _ = ed.captions[i].clone();
        }
        // A stale pre-clear count must not be used after clear (would panic).
        assert!(ed.captions.get(stale.saturating_sub(1)).is_none());
        ed.undo();
        assert_eq!(ed.captions.len(), 2);
        assert_eq!(ed.words.len(), 2);
    }

    use super::*;

    #[test]
    fn censor_masks_and_mutes_foul_words() {
        assert!(is_foul("Fucking") && is_foul("shit,") && is_foul("fok") && is_foul("Kak!") && is_foul("damn"));
        assert!(!is_foul("cocktail") && !is_foul("assess") && !is_foul("class") && !is_foul("hello") && !is_foul("fokus"));
        assert_eq!(mask_word("shit,"), "s***,");
        let mut e = Editor::default();
        if !e.tracks.iter().any(|t| t.kind == super::super::editor::TrackKind::Audio) {
            e.add_track(super::super::editor::TrackKind::Audio, "A");
        }
        e.captions = vec![Caption { start: 1.0, end: 3.0, text: "oh shit that hurt".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }, Caption { start: 4.0, end: 5.0, text: "all fine".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        // Muted only on tracks marked CC Captions.
        let a = e.tracks.iter().position(|t| t.kind == super::super::editor::TrackKind::Audio).unwrap();
        e.tracks[a].cc = true;
        let msg = e.censor();
        assert!(msg.starts_with("Censored 1"), "{msg}");
        assert_eq!(e.captions[0].text, "oh s*** that hurt");
        let d = e.tracks[a].ducks[0];
        // "shit" is characters 3..7 of 17 in a 2 s line: about 1.35 to 1.82 s.
        assert!(d.start < 1.35 && d.end > 1.82 && d.end < 2.0, "{d:?}");
        assert!(e.track_mixes(false)[a].level(1.6) < 0.01);
        // Again: nothing new to censor.
        assert_eq!(e.censor(), "Censor: no foul words in the captions");
        e.undo();
        assert_eq!(e.captions[0].text, "oh shit that hurt");
        assert!(e.tracks[a].ducks.is_empty());
    }

    #[test]
    fn speakers_are_named_when_they_change() {
        let c = |a: f64, t: &str| Caption { start: a, end: a + 1.0, text: t.into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() };
        let names = vec![(2, "Microphone".to_string()), (3, "Brother".to_string())];
        let out = label_speakers(vec![(2, c(0.0, "Hi")), (3, c(1.5, "Hey")), (3, c(3.0, "how are you")), (2, c(5.0, "Good"))], &names);
        let t: Vec<&str> = out.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(t, ["Microphone: Hi", "Brother: Hey", "how are you", "Microphone: Good"]);
        // Every line knows who says it, named in its text or not.
        let w: Vec<&str> = out.iter().map(|c| c.who.as_str()).collect();
        assert_eq!(w, ["Microphone", "Brother", "Brother", "Microphone"]);
        // Written to a file and read again: the same speakers.
        let mut back = from_srt(&to_srt(&out));
        speakers_from_text(&mut back, &["Microphone".to_string(), "Brother".to_string()]);
        assert_eq!(back.iter().map(|c| c.who.as_str()).collect::<Vec<_>>(), w);
        // Text with a colon that names nobody here stays without a speaker.
        let mut other = vec![c(0.0, "Note: hello")];
        speakers_from_text(&mut other, &["Brother".to_string()]);
        assert_eq!(other[0].who, "");
        // One speaker: no names in the text, but still known.
        let out = label_speakers(vec![(2, c(0.0, "Hi")), (2, c(2.0, "again"))], &names);
        assert_eq!((out[0].text.as_str(), out[1].who.as_str()), ("Hi", "Microphone"));
    }

    #[test]
    fn two_projects_channel_names_feed_the_same_person() {
        use crate::app::editor::TrackKind;
        use crate::app::prefs::VoicePerson;
        use crate::app::voice_people::apply_channel_people_to_tracks;
        let people = vec![VoicePerson { id: "p1".into(), name: "Alice".into(), language: "en".into() }];
        let aliases = vec![("Microphone".into(), "p1".into()), ("Mic 1".into(), "p1".into())];
        let mut a = Editor::default();
        let mut b = Editor::default();
        a.voice_people = people.clone();
        a.voice_channels = aliases.clone();
        b.voice_people = people.clone();
        b.voice_channels = aliases.clone();
        let ta = (0..a.tracks.len()).find(|&t| a.tracks[t].kind == TrackKind::Audio).unwrap();
        let tb = (0..b.tracks.len()).find(|&t| b.tracks[t].kind == TrackKind::Audio).unwrap();
        a.tracks[ta].label = "Microphone".into();
        a.tracks[ta].cc = true;
        b.tracks[tb].label = "Mic 1".into();
        b.tracks[tb].cc = true;
        apply_channel_people_to_tracks(&mut a.tracks, &people, &aliases);
        apply_channel_people_to_tracks(&mut b.tracks, &people, &aliases);
        assert_eq!(a.tracks[ta].person, "p1");
        assert_eq!(b.tracks[tb].person, "p1");
        // Rename project A's channel: person id stays.
        a.tracks[ta].label = "Studio mic".into();
        a.add_caption(0.0, "hello from A");
        a.captions[0].confirmed = true;
        a.captions[0].who.clear();
        b.add_caption(0.0, "hello from B");
        b.captions[0].confirmed = true;
        b.captions[0].who.clear();
        assert_eq!(a.training_person_for(&a.captions[0]), "Alice");
        assert_eq!(b.training_person_for(&b.captions[0]), "Alice");
        // Line who wins when another person speaks on Alice's channel.
        a.voice_people.push(VoicePerson { id: "p2".into(), name: "Bob".into(), language: "en".into() });
        a.captions[0].who = "Bob".into();
        assert_eq!(a.training_person_for(&a.captions[0]), "Bob");
    }

    #[test]
    fn a_line_is_given_to_a_speaker_and_saved() {
        use crate::app::editor::TrackKind;
        let mut e = Editor::default();
        e.add_track(TrackKind::Audio, "");
        let audio: Vec<usize> = (0..e.tracks.len()).filter(|&t| e.tracks[t].kind == TrackKind::Audio).collect();
        for (&t, n) in audio.iter().zip(["Ann", "Ben"]) {
            e.tracks[t].label = n.into();
            e.tracks[t].cc = true;
        }
        assert_eq!(e.speaker_names(), ["Ann", "Ben"]);
        e.add_caption(1.0, "hello there");
        assert_eq!(e.captions[0].who, "", "several speakers: leave unset until picked");
        for want in ["Ann", "Ben", ""] {
            e.name_line(0, want);
            assert_eq!(e.captions[0].who, want);
        }
        e.name_line(0, "Ben");
        assert_eq!(e.captions[0].who, "Ben");
        let mut again = Editor::default();
        again.load_project_text(&e.project_text(None, true), None).unwrap();
        assert_eq!(again.captions, e.captions, "saved with the project");
        e.undo();
        assert_eq!(e.captions[0].who, "");
    }

    /// A line keeps to the channel it was heard on: a channel's rename reaches the
    /// lines that carry its name, and leaves the names given to lines alone.
    #[test]
    fn lines_follow_their_channel_and_own_names_stay() {
        use crate::app::editor::TrackKind;
        let mut e = Editor::default();
        e.add_track(TrackKind::Audio, "");
        e.add_track(TrackKind::Audio, "");
        let a = e.tracks_of(TrackKind::Audio);
        for (&t, n) in a.iter().zip(["Main", "Game", "Coms"]) {
            e.tracks[t].label = n.into();
            e.tracks[t].cc = n != "Game";
        }
        let (main, coms) = (e.tracks[a[0]].cid, e.tracks[a[2]].cid);
        assert!(main != coms && main != 0 && coms != 0);
        let line = |t: f64, text: &str, cid: u32, who: &str| Caption { start: t, end: t + 1.0, text: text.into(), top: false, color: 0, check: false, confirmed: false, heard: cid, chan: cid, who: who.into() };
        e.captions = vec![line(0.0, "Main: hello", main, "Main"), line(2.0, "Coms: go left", coms, "Coms"), line(4.0, "on my way", coms, "Coms"), line(6.0, "nice", coms, "Coms")];
        let who = |e: &Editor| e.captions.iter().map(|c| c.who.clone()).collect::<Vec<_>>();
        // Typed letter by letter, through nothing at all.
        for l in ["", "E", "Exdocious"] {
            e.tracks[a[0]].label = l.into();
            e.follow_channel_names();
        }
        assert_eq!(who(&e), ["Exdocious", "Coms", "Coms", "Coms"]);
        assert_eq!(e.captions[0].text, "Exdocious: hello", "the name in the text too");
        // Two people on one channel get their own names; the third line stays the channel's.
        e.name_line(1, "Sam");
        e.name_line(2, "Jo");
        assert_eq!((e.captions[1].text.as_str(), e.captions[1].heard, e.captions[1].chan), ("Sam: go left", coms, 0));
        assert!(["Sam", "Jo", "Coms", "Exdocious"].iter().all(|n| e.speaker_names().iter().any(|x| x == n)), "names given are offered on");
        // Even through a moment where the channel is called the same as a person on it.
        for l in ["Sam", "Samples", "Discord"] {
            e.tracks[a[2]].label = l.into();
            e.follow_channel_names();
        }
        assert_eq!(who(&e), ["Exdocious", "Sam", "Jo", "Discord"]);
        // Moved channels keep their lines.
        assert!(e.move_track(a[2], true));
        e.follow_channel_names();
        assert_eq!(who(&e), ["Exdocious", "Sam", "Jo", "Discord"]);
        // Saved and opened: still linked, still own names (one the same as a channel's too).
        let mut back = Editor::default();
        back.load_project_text(&e.project_text(None, true), None).unwrap();
        assert_eq!(back.captions, e.captions);
        let t = back.channel_by_id(coms).unwrap();
        back.tracks[t].label = "Squad".into();
        back.follow_channel_names();
        assert_eq!(who(&back), ["Exdocious", "Sam", "Jo", "Squad"]);
        // Given back to the channel, it follows again; one undo per name.
        back.name_line(1, "Squad");
        assert_eq!(back.captions[1].chan, coms);
        back.name_line(1, " Alex ");
        assert_eq!(who(&back), ["Exdocious", "Alex", "Jo", "Squad"]);
        back.undo();
        assert_eq!(who(&back), ["Exdocious", "Squad", "Jo", "Squad"]);
        // The channel deleted: a new one with its number again doesn't take the lines.
        let t = back.channel_by_id(coms).unwrap();
        back.delete_track(t);
        assert!(back.captions.iter().all(|c| c.chan != coms && c.heard != coms));
    }

    /// Projects saved before lines knew their channel: found by its name as they open.
    #[test]
    fn older_lines_find_their_channel_by_name() {
        use crate::app::editor::TrackKind;
        let mut e = Editor::default();
        let t = e.tracks_of(TrackKind::Audio)[0];
        e.tracks[t].label = "Mic".into();
        for (at, who) in [(0.0, "Mic"), (3.0, "Old name"), (6.0, "")] {
            e.captions.push(Caption { start: at, end: at + 1.0, text: "x".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: who.into() });
        }
        let old: String = e.project_text(None, true).lines().map(|l| l.split('\t').filter(|f| !["cid=", "chan=", "heard="].iter().any(|k| f.starts_with(k))).collect::<Vec<_>>().join("\t") + "\n").collect();
        let mut b = Editor::default();
        b.load_project_text(&old, None).unwrap();
        let cid = b.tracks[t].cid;
        assert!(cid != 0);
        assert_eq!(b.captions.iter().map(|c| (c.chan, c.heard)).collect::<Vec<_>>(), [(cid, cid), (0, 0), (0, 0)]);
        b.tracks[t].label = "Exdocious".into();
        b.follow_channel_names();
        assert_eq!(b.captions.iter().map(|c| c.who.as_str()).collect::<Vec<_>>(), ["Exdocious", "Old name", ""]);
        // Opened by two people from an older save: the new numbers are no change of channels.
        let mine = b.project_text(None, true).replace("Exdocious", "Mic");
        assert!(crate::app::merge::merge(&old, &old, &mine).is_ok());
    }

    #[test]
    fn one_speaker_defaults_on_new_lines() {
        use crate::app::editor::TrackKind;
        let mut e = Editor::default();
        let audio: Vec<usize> = (0..e.tracks.len()).filter(|&t| e.tracks[t].kind == TrackKind::Audio).collect();
        e.tracks[audio[0]].label = "Mic".into();
        e.tracks[audio[0]].cc = true;
        assert_eq!(e.speaker_names(), ["Mic"]);
        e.add_caption(1.0, "alone");
        assert_eq!(e.captions[0].who, "Mic");
        e.captions[0].who.clear();
        e.default_speaker_when_alone();
        assert_eq!(e.captions[0].who, "Mic");
    }

    #[test]
    fn fillers_are_cut_exactly_with_word_times_and_pauses_are_left() {
        use crate::media::speech::Word;
        let w = |a: f64, b: f64, t: &str| Word { start: a, end: b, text: t.into(), doubt: false };
        let mut ed = Editor::default();
        // "so um this is it ... (3 s) ... right"
        ed.words = std::sync::Arc::new(vec![w(1.0, 1.3, "so"), w(1.5, 1.8, "Um,"), w(2.0, 2.3, "this"), w(2.4, 2.6, "is"), w(2.7, 3.0, "it"), w(6.0, 6.4, "right")]);
        let (f, exact) = ed.cut_fillers();
        assert_eq!((f, exact), (1, true));
        let fill = ed.areas.iter().find(|a| a.label == "Filler: um").expect("the filler");
        assert!(fill.remove && fill.start >= 1.3 && fill.start <= 1.5 && fill.end >= 1.8 && fill.end <= 2.0, "around the word, not into its neighbours: {fill:?}");
        assert_eq!(ed.areas.len(), 1, "the 3 s pause is left alone (Quiet times finds silences)");
        assert_eq!(ed.cut_fillers(), (0, true), "not twice");
        // One undo brings them back.
        ed.undo();
        assert!(ed.areas.is_empty());
        // Saved and opened again, the word times stay.
        let text = ed.project_text(None, false);
        let mut back = Editor::default();
        back.load_project_text(&text, None).unwrap();
        assert_eq!(back.words.len(), 6);
        assert_eq!(back.words[1].text, "Um,");
    }

    #[test]
    fn fillers_from_caption_lines_are_only_suggested() {
        let mut ed = Editor::default();
        ed.captions = vec![Caption { start: 0.0, end: 2.0, text: "well uh okay".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        let (f, exact) = ed.cut_fillers();
        assert_eq!((f, exact), (1, false));
        let a = &ed.areas[0];
        assert!(!a.remove && a.kind == super::super::editor::areas::MarkKind::Review && a.start > 0.4 && a.end < 1.6, "{a:?}");
    }

    #[test]
    fn deleting_words_from_a_line_cuts_them() {
        use crate::media::speech::Word;
        let w = |a: f64, b: f64, t: &str| Word { start: a, end: b, text: t.into(), doubt: false };
        let mut ed = Editor::default();
        let m = super::super::editor::tests_support::add(&mut ed, 1, 10.0);
        ed.insert_media(m, 0.0, None);
        let end = |e: &Editor| e.clips.iter().map(|c| c.end()).fold(0.0, f64::max);
        let len0 = end(&ed);
        ed.captions = vec![Caption { start: 1.0, end: 4.0, text: "so I went to teh shop yesterday".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() }];
        ed.words = std::sync::Arc::new(vec![w(1.0, 1.2, "so"), w(1.3, 1.4, "I"), w(1.5, 1.8, "went"), w(1.9, 2.0, "to"), w(2.1, 2.3, "teh"), w(2.4, 2.8, "shop"), w(3.0, 3.8, "yesterday")]);
        // "teh" fixed (not cut); "so I" and "yesterday" taken out: cut from the timeline at once.
        let r = cut_removed_words(&mut ed, 0, "went to the shop".into());
        assert_eq!(r, Some((2, true)));
        assert_eq!(ed.captions[0].text, "went to the shop");
        assert!(ed.areas.is_empty(), "cut for good, no areas left");
        assert!(end(&ed) < len0 - 1.2, "the clips closed up: {} -> {}", len0, end(&ed));
        // The word times moved with the cut ("went" now starts about where "so" did).
        let t: Vec<&str> = ed.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(t, ["went", "to", "teh", "shop"]);
        assert!((ed.words[0].start - 1.0).abs() < 0.1, "{:?}", ed.words[0]);
        // A fix only: nothing cut, the caller retypes the line as usual.
        assert_eq!(cut_removed_words(&mut ed, 0, "went to the shops".into()), None);
        // Words matched by their text even after a fix ("teh" -> "the" typed earlier).
        ed.captions[0].text = "went to the shop".into();
        assert_eq!(cut_removed_words(&mut ed, 0, "went shop".into()), Some((1, true)));
        assert_eq!(ed.words.len(), 2);
        // One undo each: the words, the line and the clips come back.
        ed.undo();
        ed.undo();
        assert!(ed.captions[0].text.starts_with("so I went") && (end(&ed) - len0).abs() < 1e-6);
        // A whole line taken out: its time, from start to end.
        assert_eq!(cut_removed_words(&mut ed, 0, String::new()), Some((1, true)));
        assert!(ed.captions.is_empty() && (end(&ed) - (len0 - 3.0)).abs() < 0.05, "{}", end(&ed));
        ed.undo();
        // Without word times: suggestions only.
        ed.words_mut().clear();
        assert_eq!(cut_removed_words(&mut ed, 0, "so I went to the shop".into()), Some((1, false)));
        assert!(!ed.areas[0].remove);
    }

    /// Retake phrases run over lines (two, three), through fillers and
    /// pauses, one speaker at a time; similar lines alone are no retake.
    #[test]
    fn retakes_and_foul_words_become_markers_on_the_word() {
        use super::Caption;
        use crate::app::editor::MarkerKind;
        use crate::media::speech::Word;
        let said = |who: &str, a: f64, b: f64, t: &str| Caption { start: a, end: b, text: t.into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: who.into() };
        let cap = |a: f64, b: f64, t: &str| said("", a, b, t);
        let marks = |caps: Vec<Caption>, words: Vec<Word>| {
            let mut ed = super::Editor::default();
            (ed.captions, ed.words) = (caps, std::sync::Arc::new(words));
            ed.mark_retakes_and_foul();
            ed.markers.iter().filter(|m| m.kind == MarkerKind::Retake).map(|m| ((m.t * 100.0).round() / 100.0, m.name.clone())).collect::<Vec<_>>()
        };
        // Over two lines, at the time the word was heard.
        let w = |a: f64, t: &str| Word { start: a, end: a + 0.2, text: t.into(), doubt: false };
        let two = vec![cap(0.0, 2.0, "this looks bad lets"), cap(2.0, 4.0, "redo that to improve it")];
        assert_eq!(marks(two.clone(), vec![w(0.1, "this"), w(0.5, "looks"), w(0.9, "bad"), w(1.6, "Let's"), w(2.2, "redo")]), [(1.6, "Retake: lets redo".to_string())]);
        assert_eq!(marks(two, Vec::new()).len(), 1, "without word times too");
        // Over three, dragged out, with an "um" and a word said twice.
        let three = vec![cap(0.0, 1.0, "Let\u{2019}s..."), cap(3.0, 4.0, "um, let's"), cap(6.0, 6.5, "re-do"), cap(7.0, 7.5, "that.")];
        assert_eq!(marks(three, Vec::new()), [(0.0, "Retake: Let\u{2019}s... um, let's re-do".to_string())]);
        assert!(marks(vec![cap(0.0, 1.0, "lets"), cap(20.0, 21.0, "redo that")], Vec::new()).is_empty(), "too far apart");
        // Somebody else's line in between doesn't break it; two people don't make one phrase.
        assert_eq!(marks(vec![said("Sam", 0.0, 1.0, "Sam: let me"), said("Alex", 0.8, 1.4, "Alex: yes"), said("Sam", 1.5, 2.5, "Sam: try that again")], Vec::new()).len(), 1);
        assert!(marks(vec![said("Sam", 0.0, 1.0, "lets"), said("Alex", 1.0, 2.0, "redo that")], Vec::new()).is_empty());
        // Said in much the same words: not a retake.
        assert!(marks(vec![cap(0.0, 2.0, "a bit of preamble"), cap(2.0, 4.0, "a bit of testing")], Vec::new()).is_empty());

        // Foul words: a marker each; the areas of earlier versions go; once; one undo step.
        let mut ed = super::Editor::default();
        ed.captions = vec![cap(9.0, 11.0, "what the fuck was that shit"), cap(12.0, 13.0, "one more time")];
        let area = |label: &str| crate::app::editor::areas::Area { id: 0, start: 9.0, end: 11.0, remove: false, kind: crate::app::editor::areas::MarkKind::Review, label: label.into(), edited: true, tr: None };
        ed.areas = vec![area("Foul word"), area("Look at this")];
        assert_eq!(ed.mark_retakes_and_foul(), (1, 2));
        assert_eq!(ed.areas.len(), 1, "your own area stays");
        assert!(ed.markers.iter().all(|m| m.t > 9.3), "on the words, not at the line's start: {:?}", ed.markers);
        assert_eq!(ed.mark_retakes_and_foul(), (0, 0), "not twice");
        ed.undo();
        assert!(ed.markers.is_empty() && ed.areas.len() == 2, "one undo step");
    }

    #[test]
    fn webvtt_imports_without_tags() {
        let vtt = "WEBVTT

NOTE made by hand

1
00:01.000 --> 00:03.500 align:start
<v Sam>Hello &amp; <b>welcome</b>

00:00:04.000 --> 00:00:06.000
Second <00:05.000>line
";
        let caps = super::from_vtt(vtt);
        assert_eq!(caps.len(), 2);
        assert_eq!(caps[0].text, "Hello & welcome");
        assert!((caps[0].start - 1.0).abs() < 1e-9 && (caps[0].end - 3.5).abs() < 1e-9);
        assert_eq!(caps[1].text, "Second line");
    }

    #[test]
    fn srt_round_trips() {
        let caps = vec![
            Caption { start: 1.5, end: 3.25, text: "Hello and welcome".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            Caption { start: 3661.001, end: 3662.5, text: "Two\nlines".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
        ];
        let s = to_srt(&caps);
        assert!(s.starts_with("1\r\n00:00:01,500 --> 00:00:03,250\r\nHello and welcome"), "{s}");
        assert!(s.contains("01:01:01,001 --> 01:01:02,500"));
        let back = from_srt(&s);
        assert_eq!(back.len(), 2);
        assert_eq!(back[1].text, "Two\nlines");
        assert!((back[1].start - 3661.001).abs() < 1e-6);
    }

    #[test]
    fn captions_follow_closed_flags() {
        let mut e = Editor::default();
        e.captions = vec![
            Caption { start: 1.0, end: 2.0, text: "a".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            Caption { start: 3.0, end: 3.5, text: "inside the cut".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
            Caption { start: 6.0, end: 7.0, text: "b".into(), top: false, color: 0, check: false, confirmed: false, heard: 0, chan: 0, who: String::new() },
        ];
        e.areas.push(super::super::editor::areas::Area { id: 0, start: 2.5, end: 4.5, remove: true, kind: super::super::editor::areas::MarkKind::Cut, label: String::new(), edited: true, tr: None });
        let p = e.played_captions();
        assert_eq!(p.len(), 2);
        assert_eq!((p[1].start, p[1].end), (4.0, 5.0));
    }

    #[test]
    fn burning_brightens_the_letters_and_darkens_the_box() {
        let (w, h) = (640, 360);
        let mut f = vec![128u8; w * h * 3 / 2];
        burn_i420(&mut f, w, h, "Hello");
        let rows = &f[(h - 60) * w..(h - 20) * w];
        assert!(rows.iter().any(|v| *v > 200), "white letters");
        assert!(rows.iter().any(|v| *v < 70), "dark box");
        assert!(f[10 * w + 10] == 128, "the top is untouched");
    }
}

impl Editor {
    /// Everything marked stays with the media it marks after an edit of the
    /// clips (`before`: the clips as they were): captions, titles, areas,
    /// markers, highlights, socials, and on each track placed effects, volume
    /// zones and level points. Each is pinned to its place in the source of the
    /// clip under it; it goes where that place now is (a move, ripple, slip,
    /// trim or split), and it goes away when that was deleted or trimmed off.
    /// Marks over no clip are left as they are. (The caller records the undo step.)
    pub fn follow_clips(&mut self, before: &[super::editor::Clip]) {
        self.follow_clips_with(before, None);
    }

    /// `follow_clips`, with `gap` for what is over no clip (or, timeline-wide,
    /// only over clips on independent tracks): a change to the whole edit's
    /// timing (a speed zone on the main video) moves those by it too. Placed
    /// effects, volume zones and level points over no clip move by it only on
    /// tracks that follow cuts.
    pub fn follow_clips_with(&mut self, before: &[super::editor::Clip], gap: Option<&dyn Fn(f64) -> f64>) {
        use super::editor::TrackKind;
        let follows: Vec<bool> = (0..self.tracks.len()).map(|t| self.follows_cuts(t)).collect();
        let free = |c: &super::editor::Clip| gap.is_some() && !follows.get(c.track).copied().unwrap_or(true);
        let by_gap = |t: f64| gap.map_or(0.0, |g| g(t) - t);
        let speech = self.speech_tracks();
        let is_speech = |c: &super::editor::Clip| c.kind == TrackKind::Audio && (speech.is_empty() || speech.contains(&c.track));
        let src_of = |c: &super::editor::Clip, t: f64| c.src_at(t);
        let t_of = |c: &super::editor::Clip, src: f64| c.t_at(src);
        let covers = |c: &super::editor::Clip, src: f64| c.speed > 0.0 && src >= c.in_point - 1e-6 && src <= c.src_end() + 1e-6;
        let mut out = Vec::with_capacity(self.captions.len());
        let mut changed = false;
        for cap in &self.captions {
            let mid = (cap.start + cap.end) / 2.0;
            let Some(old) = before.iter().find(|c| is_speech(c) && mid >= c.start && mid < c.end()) else {
                let mut n = cap.clone();
                let d = by_gap(mid);
                if d.abs() > 1e-9 {
                    changed = true;
                    n.start = (n.start + d).max(0.0);
                    n.end = (n.end + d).max(n.start + 0.05);
                }
                out.push(n);
                continue;
            };
            let src = src_of(old, mid);
            // The same clip if it still holds that moment, else another piece of
            // the same recording on the same track (a split's other half).
            let now = self.clips.iter().find(|c| c.id == old.id && covers(c, src)).or_else(|| self.clips.iter().find(|c| c.media == old.media && c.stream == old.stream && c.track == old.track && covers(c, src)));
            match now {
                Some(c) => {
                    let d = t_of(c, src) - mid;
                    if d.abs() > 1e-9 {
                        changed = true;
                    }
                    let mut n = cap.clone();
                    n.start = (n.start + d).max(0.0);
                    n.end = (n.end + d).max(n.start + 0.05);
                    out.push(n);
                }
                None => changed = true, // its speech is gone
            }
        }
        if changed {
            out.sort_by(|a, b| a.start.total_cmp(&b.start));
            self.captions = out;
        }
        // Things on a track (placed effects and colour floaters, volume zones,
        // level points) belong to the clip under their middle on that track:
        // they move with it (to its new track too). Effects and volume zones go
        // when it goes; level points then stay where they are.
        let on_track = |ti: usize, mid: f64| before.iter().find(|c| c.track == ti && mid >= c.start && mid < c.end());
        let n_tracks = self.tracks.len();
        let mut fx_moves: Vec<(usize, super::fxregion::FxRegion)> = Vec::new();
        let mut duck_moves: Vec<(usize, super::audio::Duck)> = Vec::new();
        let mut level_moves: Vec<(usize, (f64, f32))> = Vec::new();
        for ti in 0..n_tracks {
            let track_gap = |t: f64| if follows.get(ti).copied().unwrap_or(true) { by_gap(t) } else { 0.0 };
            for g in std::mem::take(&mut self.tracks[ti].fx) {
                let mid = (g.start + g.end) / 2.0;
                match on_track(ti, mid).map(|old| follow_shift(old, &self.clips, mid)) {
                    None => {
                        let d = track_gap(mid);
                        let mut n = g;
                        n.start = (n.start + d).max(0.0);
                        n.end = (n.end + d).max(n.start + 0.05);
                        fx_moves.push((ti, n));
                    }
                    Some(Some((d, to))) => {
                        let mut n = g;
                        n.start = (n.start + d).max(0.0);
                        n.end = (n.end + d).max(n.start + 0.05);
                        fx_moves.push((to, n));
                    }
                    Some(None) => {} // its clip is gone
                }
            }
            for du in std::mem::take(&mut self.tracks[ti].ducks) {
                let mid = (du.start + du.end) / 2.0;
                match on_track(ti, mid).map(|old| follow_shift(old, &self.clips, mid)) {
                    None => {
                        let d = track_gap(mid);
                        let mut n = du;
                        n.start = (n.start + d).max(0.0);
                        n.end = (n.end + d).max(n.start + 0.05);
                        duck_moves.push((ti, n));
                    }
                    Some(Some((d, to))) => {
                        let mut n = du;
                        n.start = (n.start + d).max(0.0);
                        n.end = (n.end + d).max(n.start + 0.05);
                        duck_moves.push((to, n));
                    }
                    Some(None) => {}
                }
            }
            for p in std::mem::take(&mut self.tracks[ti].levels) {
                match on_track(ti, p.0).and_then(|old| follow_shift(old, &self.clips, p.0)) {
                    Some((d, to)) => level_moves.push((to, ((p.0 + d).max(0.0), p.1))),
                    None if on_track(ti, p.0).is_none() => level_moves.push((ti, ((p.0 + track_gap(p.0)).max(0.0), p.1))),
                    None => level_moves.push((ti, p)),
                }
            }
        }
        // A move onto a track of the other kind can't happen; keep them where
        // they were if the track is gone.
        for (to, g) in fx_moves {
            if let Some(t) = self.tracks.get_mut(to.min(n_tracks.saturating_sub(1))) {
                t.fx.push(g);
            }
        }
        for (to, du) in duck_moves {
            if let Some(t) = self.tracks.get_mut(to.min(n_tracks.saturating_sub(1))) {
                t.ducks.push(du);
            }
        }
        for (to, p) in level_moves {
            if let Some(t) = self.tracks.get_mut(to.min(n_tracks.saturating_sub(1))) {
                t.levels.push(p);
            }
        }
        for t in &mut self.tracks {
            t.fx.sort_by(|a, b| a.start.total_cmp(&b.start));
            t.ducks.sort_by(|a, b| a.start.total_cmp(&b.start));
            t.levels.sort_by(|a, b| a.0.total_cmp(&b.0));
        }

        // Things on the whole timeline follow the clip they are about: quiet
        // areas the voice under them, foul markers the speech, the rest
        // (cut / review areas, markers, chapters, highlights) the main
        // picture (the lowest video track), else any clip there.
        let (voice, _) = self.voice_tracks();
        let titles: Vec<usize> = self.tracks.iter().enumerate().filter(|(_, t)| t.titles).map(|(i, _)| i).collect();
        // (With an edit-wide change, a mark over only independent clips follows the edit.)
        let pick = |t: f64, prefer: &[usize]| follow_anchor(before, &titles, t, prefer).filter(|c| !free(c));
        let mut areas_changed = false;
        let mut areas = Vec::with_capacity(self.areas.len());
        for q in std::mem::take(&mut self.areas) {
            let mid = (q.start + q.end) / 2.0;
            let prefer: &[usize] = if q.kind == super::editor::areas::MarkKind::Quiet { &voice } else { &[] };
            match pick(mid, prefer).map(|old| follow_shift(old, &self.clips, mid)) {
                None => {
                    let d = by_gap(mid);
                    areas_changed |= d.abs() > 1e-9;
                    let mut n = q;
                    n.start = (n.start + d).max(0.0);
                    n.end = (n.end + d).max(n.start + 0.05);
                    areas.push(n);
                }
                Some(Some((d, _))) => {
                    areas_changed |= d.abs() > 1e-9;
                    let mut n = q;
                    n.start = (n.start + d).max(0.0);
                    n.end = (n.end + d).max(n.start + 0.05);
                    areas.push(n);
                }
                Some(None) => areas_changed = true, // what it marked is gone
            }
        }
        if areas_changed {
            areas.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        self.areas = areas;
        let mut markers = Vec::with_capacity(self.markers.len());
        for m in std::mem::take(&mut self.markers) {
            use super::editor::MarkerKind;
            // The first chapter stays at the very start (it must, for chapters to work).
            if m.kind == MarkerKind::Chapter && m.t < 1e-6 {
                markers.push(m);
                continue;
            }
            let prefer: &[usize] = if m.kind == MarkerKind::Foul { &speech } else { &[] };
            match pick(m.t, prefer).map(|old| follow_shift(old, &self.clips, m.t)) {
                Some(Some((d, _))) => markers.push(super::editor::Marker { t: (m.t + d).max(0.0), ..m }),
                // A place marked on what was deleted goes; chapters stay.
                Some(None) if m.kind != MarkerKind::Chapter => {}
                None => markers.push(super::editor::Marker { t: (m.t + by_gap(m.t)).max(0.0), ..m }),
                _ => markers.push(m),
            }
        }
        markers.sort_by(|a, b| a.t.total_cmp(&b.t));
        self.markers = markers;
        for h in &mut self.highlights {
            // A highlight keeps its own copy; only where it's marked moves.
            let mid = (h.start + h.end) / 2.0;
            let d = match pick(mid, &[]) {
                Some(old) => follow_shift(old, &self.clips, mid).map(|x| x.0),
                None => Some(by_gap(mid)),
            };
            if let Some(d) = d {
                h.start = (h.start + d).max(0.0);
                h.end = (h.end + d).max(h.start + 0.05);
            }
        }
        // Socials (shots) follow the same way as highlights: stay relative to the clip under them.
        for sh in &mut self.shots {
            let mid = (sh.start + sh.end) / 2.0;
            let d = match pick(mid, &[]) {
                Some(old) => follow_shift(old, &self.clips, mid).map(|x| x.0),
                None => Some(by_gap(mid)),
            };
            if let Some(d) = d {
                sh.start = (sh.start + d).max(0.0);
                sh.end = (sh.end + d).max(sh.start + 0.05);
            }
        }
        // Titles follow the main picture (V1 / lowest video under them), same as
        // highlights: they move while and after that channel is edited.
        let mut titles_out = Vec::with_capacity(self.titles.len());
        let mut titles_changed = false;
        for t in std::mem::take(&mut self.titles) {
            let mid = (t.start + t.end) / 2.0;
            match pick(mid, &[]).map(|old| follow_shift(old, &self.clips, mid)) {
                None => {
                    let d = by_gap(mid);
                    titles_changed |= d.abs() > 1e-9;
                    let mut n = t;
                    n.start = (n.start + d).max(0.0);
                    n.end = (n.end + d).max(n.start + 0.05);
                    titles_out.push(n);
                }
                Some(Some((d, _))) => {
                    titles_changed |= d.abs() > 1e-9;
                    let mut n = t;
                    n.start = (n.start + d).max(0.0);
                    n.end = (n.end + d).max(n.start + 0.05);
                    titles_out.push(n);
                }
                Some(None) => titles_changed = true, // picture under it is gone
            }
        }
        if titles_changed {
            titles_out.sort_by(|a, b| a.start.total_cmp(&b.start));
        }
        self.titles = titles_out;

        // The measured quiet levels move with their voice clips too, so a
        // settings change re-marks the areas where the voice now is. If a voice
        // clip was trimmed or changed, they are out of date ("clips changed").
        let was_current = self.quiet.levels.as_ref().is_some_and(|(sig, _)| *sig == self.voice_sig_of(before));
        if was_current {
            let old_voice: Vec<&super::editor::Clip> = before.iter().filter(|c| c.kind == TrackKind::Audio && voice.contains(&c.track)).collect();
            let (_, levels) = self.quiet.levels.take().unwrap_or_default();
            let mut ok = levels.len() == old_voice.len();
            let mut moved = Vec::with_capacity(levels.len());
            for (lv, old) in levels.iter().zip(&old_voice) {
                match self.clips.iter().find(|c| c.id == old.id) {
                    Some(c) if c.in_point == old.in_point && c.dur == old.dur && c.speed == old.speed && c.reverse == old.reverse && c.media == old.media && c.stream == old.stream && voice.contains(&c.track) => {
                        moved.push(super::quiet::ClipLevels { start: c.start, levels: lv.levels.clone() });
                    }
                    Some(_) => ok = false,
                    None => {} // deleted: its voice is gone from the measure too
                }
            }
            self.quiet.levels = Some(if ok { (self.voice_sig(), moved) } else { (0, levels) });
        }
    }
}

/// The clip a timeline-wide mark at `t` belongs to (clips as they were): an
/// audio clip on one of the `prefer` tracks, else the main picture (the
/// lowest video track there), else any clip there; never a titles track.
fn follow_anchor<'a>(before: &'a [super::editor::Clip], titles: &[usize], t: f64, prefer: &[usize]) -> Option<&'a super::editor::Clip> {
    use super::editor::TrackKind;
    let here = || before.iter().filter(|c| !titles.contains(&c.track) && t >= c.start && t < c.end());
    here()
        .find(|c| c.kind == TrackKind::Audio && prefer.contains(&c.track))
        .or_else(|| here().filter(|c| c.kind == TrackKind::Video).max_by_key(|c| c.track))
        .or_else(|| here().next())
}

/// Where the moment `t` on clip `old` (as it was) is now: the time it moved by
/// and the track it is on, or None when that moment was deleted or trimmed
/// off. The same clip if it still holds that moment, else another piece of the
/// same recording on the same track (a split's other half).
fn follow_shift(old: &super::editor::Clip, clips: &[super::editor::Clip], t: f64) -> Option<(f64, usize)> {
    let covers = |c: &super::editor::Clip, src: f64| c.speed > 0.0 && src >= c.in_point - 1e-6 && src <= c.src_end() + 1e-6;
    let src = old.src_at(t);
    let now = clips.iter().find(|c| c.id == old.id && covers(c, src)).or_else(|| clips.iter().find(|c| c.media == old.media && c.stream == old.stream && c.track == old.track && covers(c, src)))?;
    Some((now.t_at(src) - t, now.track))
}

#[cfg(test)]
mod check_words_tests {
    use super::*;
    use crate::media::speech::Word;

    /// Lines with a doubtful word or "(inaudible)" are to check; typing into
    /// them or confirming them as they are clears it ("(inaudible)" stays
    /// until it's replaced); the flag is saved with the project.
    #[test]
    fn unsure_lines_are_found_and_cleared() {
        let w = |a: f64, t: &str, doubt: bool| Word { start: a, end: a + 0.3, text: t.into(), doubt };
        let lines = lines_from_words(&[w(0.0, "hello", false), w(0.4, "world", false), w(3.0, "this", false), w(3.4, "wird", true), w(8.0, "(inaudible)", true), w(8.4, "here", false)]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines.iter().map(needs_check).collect::<Vec<_>>(), vec![false, true, true]);
        let mut ed = crate::app::editor::Editor::default();
        ed.captions = lines;
        commit_line(&mut ed, 1, "This word".into());
        assert!(!needs_check(&ed.captions[1]), "retyped");
        let same = ed.captions[2].text.clone();
        commit_line(&mut ed, 2, same);
        assert!(needs_check(&ed.captions[2]), "\"(inaudible)\" stays until replaced");
        commit_line(&mut ed, 2, "Over here".into());
        assert!(!needs_check(&ed.captions[2]));
        // Three steps: the retype, the confirm, the second retype.
        ed.undo();
        ed.undo();
        ed.undo();
        assert!(ed.captions[1].check, "undo brings the flag back");
        // Saved and read back.
        let text = ed.project_text(None, false);
        let mut back = crate::app::editor::Editor::default();
        back.load_project_text(&text, None).unwrap();
        assert!(back.captions[1].check && !back.captions[0].check);
    }
}
