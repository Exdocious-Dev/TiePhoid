// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Editor (project / sequence) state shared by the panels: media pool,
//! tracks, clips, transport, tools, selection and undo history.

use crate::media::{MediaInfo, StreamKind};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

pub mod areas;
pub mod landing;
mod ops;
pub use ops::fmt_speed;
pub mod project;
pub use ops::{Copied, Edge, Marker, MarkerKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Select,
    Razor,
    Ripple,
    Slip,
    /// Drag to flag an area to cut.
    Area,
    /// Drag to suggest a cut (a reviewer's cut, open).
    Suggest,
    /// Drag across an audio channel for a volume zone there; click for a level point.
    Duck,
    /// Drag across the timeline to highlight that stretch.
    Highlight,
    /// Drag across the timeline to mark a Social (range for Shorts / Reels / vertical export).
    Shot,
    /// Drag across a clip for a speed ramp there; click to add one or a point on it.
    Speed,
    /// Click a clip to keyframe its picture as it is at that moment.
    Keyframe,
    /// Move, resize, crop and turn the selected clip on the program preview.
    Crop,
    /// Click the timeline for a marker there; Shift+click for a YouTube chapter
    /// (named as it lands).
    Marker,
}

impl Editor {
    /// The tool in hand as named on screen (its Shift variant's name when that is in hand).
    pub fn tool_name(&self) -> &'static str {
        match (self.tool, self.tool_alt) {
            (Tool::Area, true) => "Suggest cut",
            (Tool::Marker, true) => "Chapter",
            (t, _) => t.name(),
        }
    }
}

impl Tool {
    /// Has a Shift variant (picked with Shift, shown orange).
    pub fn has_alt(self) -> bool {
        matches!(self, Tool::Area | Tool::Marker)
    }

    pub fn name(self) -> &'static str {
        match self {
            Tool::Select => "Select",
            Tool::Razor => "Razor",
            Tool::Ripple => "Ripple trim",
            Tool::Slip => "Slip",
            Tool::Area => "Cut area",
            Tool::Suggest => "Suggest cut",
            Tool::Duck => "Volume zone",
            Tool::Highlight => "Highlight",
            Tool::Shot => "Social",
            Tool::Speed => "Speed ramp",
            Tool::Keyframe => "Keyframe",
            Tool::Crop => "Crop / position",
            Tool::Marker => "Marker",
        }
    }
    /// What it does, for its tooltip: short lines under its name (the key is
    /// shown beside the name).
    pub fn help(self) -> &'static str {
        match self {
            Tool::Select => "Select, move and trim clips\nDrag empty space to box-select\nCtrl adds to the selection · Alt+edge ripples",
            Tool::Razor => "Split clip at mouse position\nShift to ignore snapping\nDouble press: split at playhead, then Select",
            Tool::Ripple => "Drag a clip's end: everything after it follows\nAlt picks the nearer edge",
            Tool::Slip => "Drag inside a clip to change which part plays\nThe clip stays where it is",
            Tool::Area => "Drag across the timeline to flag an area to cut\nCtrl: suggest a cut instead · Shift to ignore snapping\nShift+A or Shift+click: the Suggest cut variant (orange)",
            Tool::Suggest => "Drag across the timeline to suggest a cut\nNothing changes until its flag is closed",
            Tool::Duck => "Drag across an audio channel for a volume zone\nClick for a level point\nShift to ignore snapping",
            Tool::Highlight => "Drag across the timeline to keep a highlight\nShift to ignore snapping\nDouble press for 1 s each side of the playhead",
            Tool::Shot => "Drag across the timeline to mark a Social\n(a range for Shorts / Reels / vertical export)\nShift to ignore snapping",
            Tool::Speed => "Drag across a clip for a speed ramp\nClick a ramp's line to add a point\nDouble press for a speed zone at the playhead",
            Tool::Keyframe => "Click a clip to keyframe its picture there\nClick a diamond to go there · Alt+click removes it\nDouble press: keyframe at the playhead, then Select",
            Tool::Crop => "On the preview: drag to move, corner to resize\nSide to crop · Alt+drag to turn\nShift: free shape",
            Tool::Marker => "Click the timeline for a marker there\nShift+G or Shift+click: the Chapter variant (orange)\nPressed again: a marker / chapter at the playhead",
        }
    }
    /// The default key (before Preferences are read; tests).
    pub fn key(self) -> char {
        match self {
            // Left hand on the keys (Q W E R T / A S D F G H), right hand on the mouse.
            Tool::Select => 'q',
            Tool::Slip => 'w',
            Tool::Shot => 'e',
            Tool::Razor => 's',
            Tool::Duck => 't',
            Tool::Area => 'a',
            Tool::Speed => 'r',
            Tool::Keyframe => 'd',
            Tool::Crop => 'f',
            Tool::Highlight => 'h',
            Tool::Marker => 'g',
            Tool::Ripple => ' ',
            Tool::Suggest => ' ',
        }
    }
}

/// Where the Crop tool's box and handles are on screen (see `Editor::crop_hit`).
#[derive(Clone, Copy, Debug)]
pub struct CropHit {
    pub spots: [(f32, f32); 8],
    pub hs: i32,
    pub bx: crate::gfx::Rect,
    pub area: crate::gfx::Rect,
    pub xf: super::compose::Transform,
}

impl CropHit {
    /// The part at a point: 1-4 corners, 5-8 sides (anywhere on screen: they may
    /// be past the preview), 0 inside the box (within the preview only).
    pub fn part_at(&self, mx: i32, my: i32, s: i32) -> Option<u8> {
        for (i, (hx, hy)) in self.spots.iter().enumerate() {
            if (mx - *hx as i32).abs() <= self.hs + s && (my - *hy as i32).abs() <= self.hs + s {
                return Some(i as u8 + 1);
            }
        }
        (self.bx.contains(mx, my) && self.area.contains(mx, my)).then_some(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, Debug)]
pub struct Track {
    /// A lasting number (1 up): stays with the channel when it is renamed or moved.
    pub cid: u32,
    /// Short id shown in the header: "V1", "A3".
    pub name: String,
    /// Optional descriptive label, e.g. the source stream name "Microphone".
    pub label: String,
    pub kind: TrackKind,
    pub enabled: bool, // eye (video) / speaker (audio)
    pub locked: bool,
    /// Solo (audio): while any track is soloed, only soloed tracks play.
    pub solo: bool,
    /// Track colour (0xFFRRGGBB): the header bar and every clip on the track.
    pub color: u32,
    /// Mixer fader (audio), linear gain: 1.0 = 0 dB.
    pub volume: f32,
    /// Mixer pan (audio): -1 = left, 0 = centre, 1 = right.
    pub pan: f32,
    /// Someone speaks on this track (quiet-time detection listens to these).
    pub voice: bool,
    /// Make closed captions from this track's speech.
    pub cc: bool,
    /// Voice person id from Preferences (stage 2); empty = unset. Survives label renames.
    pub person: String,
    /// No captions from this track inside quiet areas.
    pub cc_skip_quiet: bool,
    /// Whether the track is cut with the media (split of everything at the
    /// playhead now; flagged stretch removal later).
    pub follow: Follow,
    /// Legacy Titles video track flag (old projects). Titles live on the Titles
    /// banner bar now; these tracks are stripped on load and never drawn as V-rows.
    pub titles: bool,
    /// An adjustment track (video): its placed picture effects grade every
    /// clip on the video tracks below it.
    pub adjust: bool,
    /// Level points (audio): (timeline time, level; negative = back to the
    /// fader), by time. The mixer follows them while playing.
    pub levels: Vec<(f64, f32)>,
    /// Ducks (audio), by start time: the Duck tool's dips with their own fades.
    pub ducks: Vec<super::audio::Duck>,
    /// Audio: the channel's own effects, on everything on it (Fx button).
    pub cfx: super::audiofx::AudioFx,
    /// Effects placed over part of the track (sound effects on audio tracks,
    /// picture effects and colour floaters on video tracks), by start time.
    pub fx: Vec<super::fxregion::FxRegion>,
    /// Audio: the exported sound tracks this channel is in (Export > Several
    /// sound tracks): bit k = the k-th (`Editor::sound_tracks[k - 1]`); bit 0
    /// = the baseline (music, ambience, effects): ticked in every new track,
    /// and ticking / unticking it there does so in every track.
    pub out: u64,
}

/// How a drop places media (held keys while dropping).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// Ctrl: onto tracks that are free there (or new ones); nothing else moves.
    pub new_track: bool,
    /// Alt: cut what is at the drop point and make room there.
    pub split_insert: bool,
}

/// "Cut with media" choice of a track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Follow {
    /// Video tracks, voice tracks and audio linked to video are cut; others not.
    #[default]
    Auto,
    /// Always cut with the media.
    Cuts,
    /// Left alone: music, ambience keep running underneath.
    Never,
    /// Does what the named track (same kind) does.
    Track(String),
}

/// What to bring in when a file goes onto the timeline (the audio track picker).
#[derive(Clone, Debug, Default)]
pub struct AddPlan {
    pub video: bool,
    pub audio: Vec<AddRow>,
}

/// One audio stream of a file being placed.
#[derive(Clone, Debug)]
pub struct AddRow {
    pub stream: usize,
    pub chosen: bool,
    /// Destination: index among the audio tracks (A1 = 0); past the end = new tracks.
    pub dest: usize,
    /// Name a new or empty track gets ("" = the stream's own name).
    pub name: String,
    pub voice: bool,
    pub cc: bool,
}

/// A file waiting in the audio track picker before going onto the timeline.
#[derive(Clone, Debug)]
pub struct PendingAdd {
    pub media: u64,
    pub at: f64,
    pub target: Option<usize>,
    pub plan: AddPlan,
    pub place: Place,
    /// Text being edited in the picker: (row, field).
    pub editing: Option<usize>,
    pub field: crate::ui::textfield::TextField,
    /// How far the track list is scrolled (files with many tracks).
    pub scroll: i32,
}

/// Default colours for new tracks, in creation order.
pub const VIDEO_COLORS: [u32; 4] = [0xFF28_B4E6, 0xFF96_5AE6, 0xFF2E_C8B4, 0xFF5A_78F0];
pub const AUDIO_COLORS: [u32; 8] = [0xFF46_C85A, 0xFF3C_6EE6, 0xFFE6_4646, 0xFFF0_962A, 0xFFE6_D23C, 0xFFE6_5AB4, 0xFF8C_D23C, 0xFF3C_C8DC];

/// Open colour picker: (track index, anchor x, anchor y) in window pixels.
pub type ColorPicker = (usize, i32, i32);

/// A media file in the project pool.
#[derive(Clone, Debug)]
pub struct MediaItem {
    pub id: u64,
    pub info: MediaInfo,
    /// Which streams are used (chosen in the import dialog / inspector).
    pub enabled: Vec<bool>,
    /// Shown in the Media Library (false: removed from it, but clips on the
    /// timeline still use it).
    pub in_library: bool,
    /// The folder it came in with ("Root/Sub"): imported folders keep their
    /// structure in the library.
    pub folder: Option<String>,
}

impl MediaItem {
    pub fn is_enabled(&self, stream: usize) -> bool {
        self.enabled.get(stream).copied().unwrap_or(false)
    }
}

/// How the timeline looks and responds (from Preferences).
#[derive(Clone, Copy, Debug)]
pub struct ViewPrefs {
    pub invert_h: bool,
    pub invert_v: bool,
    /// Wheel step multiplier.
    pub scroll_speed: f64,
    /// Snap distance in pixels (at UI scale 1).
    pub snap_px: f64,
    pub filmstrips: bool,
    pub waveforms: bool,
    /// Waveforms show the clips' effects (level changes, and the rest rendered in the background).
    pub wave_fx: bool,
    /// Track row height multiplier.
    pub row_scale: f64,
    /// Show "A1" / "V1" beside named tracks.
    pub track_ids: bool,
}

impl Default for ViewPrefs {
    fn default() -> Self {
        ViewPrefs { invert_h: false, invert_v: false, scroll_speed: 1.0, snap_px: super::prefs::SNAP_DEFAULT as f64, filmstrips: true, waveforms: true, wave_fx: true, row_scale: 1.0, track_ids: false }
    }
}

/// Stream selection: video on, the first audio stream (or all audio) on, others off.
pub fn default_enabled_with(info: &MediaInfo, all_audio: bool) -> Vec<bool> {
    default_enabled_list(info, all_audio, "1")
}

/// Stream selection: video on; audio as listed (`list` as in `ticked_audio`),
/// or all of it; others off.
pub fn default_enabled_list(info: &MediaInfo, all_audio: bool, list: &str) -> Vec<bool> {
    let ticked = ticked_audio(info, list);
    let mut k = 0;
    info.streams
        .iter()
        .map(|s| match s.kind {
            StreamKind::Video => true,
            StreamKind::Audio => {
                k += 1;
                all_audio || ticked.get(k - 1).copied().unwrap_or(false)
            }
            _ => false,
        })
        .collect()
}

/// Which of a file's audio tracks (in order) start ticked, from a list like
/// "1", "5, 14, 38" or "Microphone, 2": a number is a track's place among the
/// audio tracks (1 = the first), a word picks the tracks whose name has it
/// (any case). Nothing matching: the first track.
pub fn ticked_audio(info: &MediaInfo, list: &str) -> Vec<bool> {
    let audio: Vec<&crate::media::StreamInfo> = info.audio().collect();
    let mut on = vec![false; audio.len()];
    for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match item.parse::<usize>() {
            Ok(n) if n >= 1 && n <= on.len() => on[n - 1] = true,
            Ok(_) => {}
            Err(_) => {
                let want = item.to_lowercase();
                for (k, st) in audio.iter().enumerate() {
                    if st.name.to_lowercase().contains(&want) {
                        on[k] = true;
                    }
                }
            }
        }
    }
    if !on.iter().any(|b| *b) {
        if let Some(f) = on.first_mut() {
            *f = true;
        }
    }
    on
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub id: u64,
    pub media: u64,
    /// Stream index inside the media file.
    pub stream: usize,
    /// Index into `Editor::tracks`.
    pub track: usize,
    /// Position on the timeline (seconds).
    pub start: f64,
    /// Source in-point (seconds).
    pub in_point: f64,
    pub dur: f64,
    /// Length of the source footage (limits trims and slips).
    pub src_len: f64,
    /// Clips sharing a link id (video + its audio streams) move/select together.
    pub link: u64,
    pub label: String,
    pub kind: TrackKind,
    /// Transition at the start (centred on the cut; from black with nothing before).
    pub tin: Option<super::transitions::Transition>,
    /// Transition at the end with nothing after it (to black).
    pub tout: Option<super::transitions::Transition>,
    /// Audio effects (audio clips).
    pub afx: super::audiofx::AudioFx,
    /// Video effects (video clips).
    pub vfx: super::videofx::VideoFx,
    /// Position, size, crop and opacity (video clips; layered over the tracks below).
    pub xf: super::compose::Transform,
    /// Playback speed (1 = normal, 0.25..4; 0 = a freeze frame of `in_point`).
    /// `dur` is time on the timeline; the clip uses `dur * speed` of footage.
    pub speed: f64,
    /// Played backwards: the same footage (from `in_point`, `dur * speed`
    /// long), its end first.
    pub reverse: bool,
    /// Sped up / slowed down sound keeps its pitch (time-stretched) instead
    /// of going higher / lower like tape.
    pub keep_pitch: bool,
    /// Placement keyframes (position, size, opacity, crop), on moments of the
    /// source, sorted; empty = the placement in `xf` all the way.
    pub keys: Vec<super::compose::XfKey>,
    /// Social (blue) placement keys: Vertical / Zoom tracking for short-form.
    /// Normal preview and export ignore these; a social/shot export compounds
    /// them with `keys` (orange) so the subject stays framed.
    pub social_keys: Vec<super::compose::XfKey>,
    /// A placed copy of a highlight: (highlight id, placement id, where the
    /// placement starts, the track this clip had in the highlight); id 0 = not one.
    pub hl: (u64, u64, f64, usize),
    /// Stabilization (video): the steadying shift per moment and its zoom.
    pub stab: Option<std::sync::Arc<super::stabilize::Stab>>,
    /// Speed zone: the speed over moments of the footage (empty = `speed`
    /// all the way). Only on clips playing forwards.
    pub ramp: Vec<super::ramp::RampKey>,
}

impl Clip {
    /// The clip has a speed zone in effect.
    pub fn has_ramp(&self) -> bool {
        !self.ramp.is_empty() && self.speed > 0.0 && !self.reverse
    }
    /// The speed map from the in-point on (with or without a zone).
    pub fn speed_map(&self) -> super::ramp::SpeedMap {
        if self.has_ramp() {
            super::ramp::SpeedMap::new(&self.ramp, self.speed, self.in_point)
        } else {
            super::ramp::SpeedMap::new(&[], self.speed.max(1e-6), self.in_point)
        }
    }
    /// The speed at timeline time `t` (the zone's, or the clip's own).
    pub fn speed_at(&self, t: f64) -> f64 {
        if self.has_ramp() {
            self.speed_map().speed_at(self.src_at(t))
        } else {
            self.speed
        }
    }
    /// The end of the footage the clip uses (source seconds).
    pub fn src_end(&self) -> f64 {
        self.in_point + self.src_span(self.dur)
    }
    /// Footage per timeline second over the whole clip (its speed, or the
    /// zone's average).
    pub fn mean_speed(&self) -> f64 {
        if self.has_ramp() && self.dur > 0.0 {
            self.src_span(self.dur) / self.dur
        } else {
            self.speed
        }
    }
    pub fn end(&self) -> f64 {
        self.start + self.dur
    }
    /// Source time at timeline time `t` (also past the clip's ends, e.g. for
    /// transitions). Reversed: from the footage's end back to `in_point`, a
    /// hair early so the first moment shows the last picture inside it.
    pub fn src_at(&self, t: f64) -> f64 {
        if self.has_ramp() {
            self.speed_map().src_at(t - self.start)
        } else if self.reverse {
            self.in_point + (self.end() - t) * self.speed - 1e-4
        } else {
            self.in_point + (t - self.start) * self.speed
        }
    }
    /// Timeline time showing source time `src` (the inverse of `src_at`).
    pub fn t_at(&self, src: f64) -> f64 {
        if self.has_ramp() {
            return self.start + self.speed_map().tau_at(src);
        }
        let sp = self.speed.max(1e-6);
        if self.reverse {
            self.end() - (src + 1e-4 - self.in_point) / sp
        } else {
            self.start + (src - self.in_point) / sp
        }
    }
    /// The in-point for the part [a, b] of the timeline, so every moment in it
    /// shows what it shows now (trims, splits, cuts). Reversed clips take their
    /// footage from the other end.
    pub fn piece_in(&self, a: f64, b: f64) -> f64 {
        let off = if self.reverse { self.end() - b } else { a - self.start };
        (self.in_point + self.src_span(off)).max(0.0)
    }
    /// Footage (seconds) behind `d` seconds of timeline.
    pub fn src_span(&self, d: f64) -> f64 {
        if self.has_ramp() {
            self.speed_map().src_at(d) - self.in_point
        } else {
            d * self.speed
        }
    }
    /// Timeline seconds the clip could grow at its start before running out of footage.
    pub fn room_before(&self) -> f64 {
        if self.speed <= 0.0 {
            f64::INFINITY
        } else if self.reverse {
            self.footage_after() / self.speed
        } else {
            self.in_point / self.speed_map().speed_at(self.in_point)
        }
    }
    /// Footage (seconds) after the part the clip uses.
    fn footage_after(&self) -> f64 {
        (self.src_len - self.src_end()).max(0.0)
    }
    /// Timeline seconds the clip could grow at its end before running out of footage.
    pub fn room_after(&self) -> f64 {
        if self.speed <= 0.0 {
            f64::INFINITY
        } else if self.reverse {
            self.in_point / self.speed
        } else {
            self.footage_after() / self.speed_map().speed_at(self.src_end())
        }
    }
}

#[derive(Clone, Debug)]
struct Snapshot {
    label: String,
    tracks: Vec<Track>,
    clips: Vec<Clip>,
    markers: Vec<Marker>,
    marks: (Option<f64>, Option<f64>),
    areas: Vec<areas::Area>,
    invalid: Vec<areas::Area>,
    captions: Vec<super::captions::Caption>,
    /// Shared across undo steps that did not change the word list (C7).
    words: Arc<Vec<crate::media::speech::Word>>,
    beats: Vec<f64>,
    multicam: Vec<u64>,
    titles: Vec<super::titles::Title>,
    highlights: Vec<super::highlights::Highlight>,
    shots: Vec<super::shots::Shot>,
    compounds: Vec<super::compound::Compound>,
    /// Auto transitions settings and the project seed (picks follow them).
    smooth: super::quiet::SmoothCuts,
    smooth_seed: u64,
    subjects: Vec<super::track::Subject>,
}

/// A transport (play head + play state) - used by both monitors.
#[derive(Clone, Debug)]
pub struct Transport {
    pub position: f64,
    pub playing: bool,
    pub looping: bool,
    /// Playing speed and direction: 1 normal; 2, 4, 8 fast forward (L);
    /// -1, -2, -4, -8 backwards (J). The sound plays only at 1.
    pub rate: f64,
}

impl Transport {
    fn new() -> Self {
        Transport { position: 0.0, playing: false, looping: false, rate: 1.0 }
    }
}

/// Media being dragged out of the library (one or more files, in order).
#[derive(Clone, Debug)]
pub struct MediaDrag {
    pub media: Vec<u64>,
    /// One track of a file only (dragged from an opened "File:" entry).
    pub stream: Option<usize>,
    pub start: (i32, i32),
    pub active: bool,
}

/// What a timeline drag does.
#[derive(Clone, Debug)]
pub enum DragKind {
    /// Move clips (by time and, for clips of `kind`, by tracks).
    Move { kind: TrackKind },
    /// Trim one edge (linked mates sharing that edge trim too).
    Trim(Edge),
    /// Ripple trim: later clips follow the edge.
    Ripple(Edge),
    /// Roll the cut between `left` (ending there) and `right` (starting there).
    Roll { left: Vec<Clip>, right: Vec<Clip> },
    /// Slip the footage inside the clips.
    Slip,
    /// Slide the clips between their neighbours.
    Slide { left: Vec<Clip>, right: Vec<Clip> },
    /// Selection rectangle; `base` = selection kept (Ctrl).
    Box { base: Vec<u64> },
}

/// The timeline's optional lanes (View > Timeline lanes, the chips on the
/// timeline, and what a workspace turns on): name and what it shows.
pub const LANES: [(&str, &str); 4] = [
    ("Captions", "the captions lane between video and audio"),
    ("Areas", "the Areas bar under the ruler (cuts, quiet times, review)"),
    ("Highlights", "highlight strips in the Areas bar"),
    ("Socials", "social strips in the Areas bar"),
];

/// A keyframe diamond held on the timeline: its clip, which lane (social),
/// its source time at the press, the mouse x then, and whether it has moved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyDrag {
    pub clip: u64,
    pub social: bool,
    pub src: f64,
    pub mx0: i32,
    pub moved: bool,
}

/// A timeline drag in progress.
#[derive(Clone, Debug)]
pub struct EditDrag {
    pub kind: DragKind,
    /// Mouse position and track at the press.
    pub start: (i32, i32),
    pub start_track: Option<usize>,
    /// Mouse button holding the drag (0 left, 2 middle).
    pub button: usize,
    /// The clips being edited, as they were at the press.
    pub orig: Vec<Clip>,
    /// Every clip at the press (ripple trims rebuild from it).
    pub all: Vec<Clip>,
    pub moved: bool,
    before: Snapshot,
    /// Moving: the last offset (seconds, tracks) that could be placed.
    last_ok: Option<(f64, i64)>,
    /// Moving: where the placement shown put a new video track (the rows
    /// below it show one further down than at the press).
    pub added_at: Option<usize>,
}

impl EditDrag {
    /// Track `i`'s kind as the tracks were at the press.
    pub fn kind_at(&self, i: usize) -> Option<TrackKind> {
        self.before.tracks.get(i).map(|t| t.kind)
    }
    /// Legacy Titles video track index at the press (usually none — titles are a banner bar).
    pub fn titles_at(&self) -> Option<usize> {
        self.before.tracks.iter().position(|t| t.titles)
    }
}

pub struct Editor {
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    /// Shorts / Reels safe-zone guide on the program preview (never exported).
    pub safe_zone: bool,
    pub sample_rate: u32,
    /// Visible sequence length (seconds) - grows with content.
    pub duration: f64,
    pub program: Transport,
    pub source: Transport,
    pub source_duration: f64,
    pub tool: Tool,
    /// The tool's Shift variant is in hand (shown orange): Cut area suggests a
    /// cut, Marker drops chapters. Stays until another tool or Select.
    pub tool_alt: bool,
    /// Tools stay in hand after a mouse action (Preferences; Alt does the other).
    pub tool_keep: bool,
    /// A tool's key again (that tool in hand) does its job at the playhead.
    pub tool_twice: bool,
    /// Each tool's key as bound in Preferences (shown on the tool tiles).
    pub tool_keys: Vec<(Tool, String)>,
    /// Every command's key as bound now ("" for none), for tooltips.
    pub cmd_keys: Vec<(super::prefs::Cmd, String)>,
    pub snapping: bool,
    /// Timeline zoom in pixels per second at UI scale 1.
    pub zoom: f64,
    /// Timeline horizontal scroll in seconds.
    pub scroll: f64,
    /// Bring this time into view on the timeline at the next frame.
    pub reveal: Option<f64>,
    /// Timeline vertical scroll in pixels.
    /// Timeline vertical scroll per section (video, audio), in pixels.
    pub vscroll: [i32; 2],
    /// Timeline scroll bar being dragged: (bar id, mouse at press, value at press).
    pub bar_anchor: Option<(u64, i32, f64)>,
    /// Share of the timeline height given to the video section, once the
    /// divider has been dragged (None = automatic).
    pub tl_split: Option<f32>,
    /// The zoom corner's buttons are pinned open.
    pub zoom_pinned: bool,
    /// The zoom buttons are showing (the pointer went to the magnifier).
    pub zoom_open: bool,
    /// The timeline bar's Show menu (lanes, Follow, Loop): open now, kept open by a click.
    pub show_open: bool,
    pub show_pinned: bool,
    /// Timeline look and wheel behaviour (Preferences).
    pub view: ViewPrefs,
    /// Undo steps kept.
    pub undo_limit: usize,
    /// How long Hold the last frame holds (seconds; Preferences > Timeline).
    pub hold_secs: f64,
    /// Speed ramps: how long the change takes (seconds) and the slow-motion speed.
    pub ramp_secs: f64,
    pub ramp_slow: f64,
    /// Multicam: the angles' clips (angle 1 first); the cuts are on the Multicam track.
    pub multicam: Vec<u64>,
    /// Compound clips (clips folded into one block on the timeline).
    pub compounds: Vec<super::compound::Compound>,
    /// The program monitor shows every angle at once.
    pub multicam_view: bool,
    /// A clip's effect shape being tracked.
    pub tracking: Option<super::track::TrackJob>,
    /// Things picked to follow (boxes and points, each with its tracked path;
    /// kept in the project) and the one the tracking panel works on.
    pub subjects: Vec<super::track::Subject>,
    pub subject_sel: u64,
    /// The tracking panel: what it drives (0 overlay, 1 mask, 2 vertical crop,
    /// 3 title, 4 zoom), its settings and a box being drawn (or a path point
    /// being dragged: the panel's own state).
    pub track_drive: u8,
    pub track_set: super::track::TrackSettings,
    pub track_drag: Option<(f32, f32)>,
    /// A subject being dragged to correct its path (its id).
    pub track_fix: Option<u64>,
    /// The zoom where a Vertical / Zoom framing starts (1 = the whole height).
    pub track_zoom: f32,
    /// The zoom at the end of the tracked stretch (a push-in when larger).
    pub track_zoom_end: f32,
    /// A Zoom writes the edit's own (orange) keys instead of blue social ones.
    pub track_to_edit: bool,
    /// The tracking panel: fine-tune settings shown; changes to the framing
    /// written straight away (Apply as you change); the settings last frame
    /// (to see a change); an ease handle being dragged on its curve (0 in, 1 out).
    pub track_tune: bool,
    pub track_live: bool,
    pub track_seen: Option<(super::track::TrackSettings, f32, f32, u8, bool)>,
    pub track_ease_drag: Option<u8>,
    /// The range the next subject boxed keeps to (the panel's subject has its own).
    pub track_range: Option<super::track::TrackRange>,
    /// The panel's scrubber was taken past the range with Alt held: it goes
    /// back inside when Alt is let go.
    pub track_free: bool,
    /// The tracking panel's sizes (side column, picture: shares of the
    /// panel), kept for next time; changed by a drag not yet saved.
    pub track_sizes: (f32, f32),
    pub track_sizes_dirty: bool,
    /// Subject / tracking: its column of settings hides at the side, a strip
    /// showing where (on unless the user pinned it open).
    pub track_hide: bool,
    /// The hidden column is out (the mouse came to its strip): when the mouse
    /// was last over it.
    pub track_peek: Option<std::time::Instant>,
    /// A clip being reframed for vertical.
    pub reframe: Option<super::reframe::ReframeJob>,
    /// A colour match being worked out (Match colours).
    pub color_match: Option<super::colormatch::MatchJob>,
    /// Media marked as favourites in the library (good takes), kept in the project.
    pub favourites: std::collections::HashSet<u64>,
    /// Transcript: words deleted from a line are cut from the timeline (off:
    /// editing a line only fixes its text).
    pub edit_by_text: bool,
    /// Beats found in music (timeline seconds): ticks on the ruler that clips snap to.
    pub beats: Vec<f64>,
    /// Width of the timeline lanes last frame (for keyboard zoom).
    pub lanes_w: i32,
    pub tracks: Vec<Track>,
    pub media: Vec<MediaItem>,
    pub clips: Vec<Clip>,
    pub selected: Vec<u64>,
    /// The office episode this project is (saved with it), if any.
    pub episode: Option<super::office::EpisodeInfo>,
    /// A message from a panel for the status bar (taken each frame).
    pub notice: Option<String>,
    /// "Even out loudness" measuring in the background.
    pub loudness_job: Option<super::loudness::LoudnessJob>,
    pub selected_media: Option<u64>,
    /// In and Out on the Media Preview (its own time), for `src_marks_of`.
    pub src_in: Option<f64>,
    pub src_out: Option<f64>,
    pub src_marks_of: Option<u64>,
    /// The next `insert_media_with` puts only this stretch of the file (its own time).
    pub insert_range: Option<(f64, f64)>,
    pub media_drag: Option<MediaDrag>,
    /// A title preset dragged from the Titles panel: (design, press point, moved far enough).
    pub title_new_drag: Option<(Box<super::design::Design>, (i32, i32), bool)>,
    /// A title tile's right-click menu: where, the custom title's file (None:
    /// a built-in one), the title, and whether it opened this frame.
    pub titles_menu: Option<(i32, i32, Option<std::path::PathBuf>, Box<super::design::Design>, bool)>,
    pub drag: Option<EditDrag>,
    /// A keyframe diamond being dragged along its clip (Ctrl: a copy is put
    /// where it is let go, the original stays).
    pub key_drag: Option<KeyDrag>,
    /// Markers on the sequence (sorted by time).
    pub markers: Vec<Marker>,
    pub mark_in: Option<f64>,
    pub mark_out: Option<f64>,
    /// Keep the playhead in view while playing.
    pub follow: bool,
    /// Copied clips (whole linked groups).
    pub clipboard: Vec<Copied>,
    /// Library files dropped on the timeline this frame: (media ids, x, y).
    /// (Files dragged in from outside only go into the Media Library.)
    pub dropped: Option<(Vec<u64>, i32, i32)>,
    /// Where they were let go: time, channel and keys held (reading the files
    /// can take a while, the pointer has moved on by then).
    pub drop_spot: Option<landing::LandingKey>,
    /// Where the thing dragged over the timeline would land (kept between frames).
    pub landing: Option<(landing::LandingKey, Arc<landing::Landing>)>,
    /// A scratch copy a landing is worked out on: it reads no files.
    pub sketch: bool,
    pub history: Vec<String>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pub sections: [bool; 8],
    pub volume: f32,
    /// The playback level from Preferences (right-click on the Master fader goes back to it).
    pub volume_default: f32,
    pub muted: bool,
    /// Decoded audio per (media, stream).
    pub audio: super::audio::AudioCache,
    /// Waveforms through the clips' effects (made in the background).
    pub fx_waves: super::wavefx::FxWaves,
    /// When the media files were last checked for being missing.
    offline_checked: Option<std::time::Instant>,
    /// Decoded video key frames per (media, stream).
    pub video: super::video::VideoCache,
    /// GPU compositing active (video drawn by the GPU under the UI).
    pub gpu: bool,
    /// Video pictures queued for the GPU compositor this frame.
    pub overlays: Vec<crate::platform::VideoOverlay>,
    /// Track colour picker popup, when open.
    pub color_picker: Option<ColorPicker>,
    /// Output meter levels (linear, decaying) for the meters panel.
    pub meter: [f32; 2],
    /// Per-track meter levels [left, right] (index = track), decaying like `meter`.
    pub track_meter: Vec<[f32; 2]>,
    /// Mixer panel horizontal scroll (pixels).
    pub mixer_scroll: i32,
    /// Media Library view state (selection, folders, filter, thumbnails).
    pub lib: super::library::LibState,
    /// The project's file (for its local library), and who is working (libraries record it).
    pub project_file: Option<std::path::PathBuf>,
    pub user_name: String,
    /// Notes about moments on the timeline from everyone on this office
    /// episode: (time, who, text); drawn on the ruler.
    pub team_notes: Vec<(f64, String, String)>,
    /// Ask which audio tracks to bring in for files with several (Preferences).
    pub add_ask: bool,
    /// All audio tracks ticked by default in the picker (else the first).
    pub add_all_audio: bool,
    /// The file in the audio track picker, and files waiting behind it.
    pub pending_add: Option<PendingAdd>,
    pub add_queue: std::collections::VecDeque<(u64, f64, Option<usize>, Place)>,
    /// Track options popup: (track, x, y).
    pub track_menu: Option<(usize, i32, i32)>,
    /// The channel effects window: (track, x, y), and whether this showing of
    /// it has made its undo step yet.
    pub chan_fx: Option<(usize, i32, i32)>,
    pub chan_fx_rec: bool,
    /// How the media being dropped is placed (keys held while dropping).
    pub place: Place,
    /// Markers list popup position, its scroll, and the marker being renamed.
    pub markers_menu: Option<(i32, i32)>,
    pub markers_scroll: i32,
    pub marker_edit: Option<usize>,
    pub marker_field: crate::ui::textfield::TextField,
    /// A marker's right-click menu (where, which marker).
    pub marker_menu: Option<(i32, i32, usize)>,
    /// The small box naming a marker (a new chapter, or Rename...): where, which.
    pub marker_naming: Option<(i32, i32, usize)>,
    /// The name box was opened by this frame's click (which mustn't close it).
    pub naming_fresh: bool,
    /// A chapter just added from the keys: the timeline opens its name box at the playhead.
    pub name_at_playhead: Option<usize>,
    pub naming_field: crate::ui::textfield::TextField,
    /// Flagged areas (quiet times, cuts by hand, reviewer's cuts), by start.
    pub areas: Vec<areas::Area>,
    /// Detected areas deleted as not valid (finding again won't bring them back).
    pub invalid: Vec<areas::Area>,
    pub area_drag: Option<areas::AreaDrag>,
    /// Area / Duck tool drag: where it started (timeline time).
    pub area_new: Option<f64>,
    /// A tool's key held while playing (see holdmark.rs).
    pub hold: Option<super::holdmark::HoldMark>,
    /// Duck tool: the audio track being ducked.
    pub duck_track: Option<usize>,
    /// The Speed tool: the clip a press started on (the drag's start is `area_new`).
    pub speed_clip: Option<u64>,
    /// The program picture's place on screen (x, y, w, h), for the Crop tool.
    pub pgm_frame: Option<(i32, i32, i32, i32)>,
    /// The Crop tool's drag: part (0 move, 1-4 corners, 5-8 sides), where it began, the placement then.
    pub crop_drag: Option<(u8, (i32, i32), super::compose::Transform)>,
    /// The Crop tool's box as drawn this frame (for the next press and for
    /// drawing it over the panels round the preview): handles, their half size,
    /// the box, the preview's own area, the placement.
    pub crop_hit: Option<CropHit>,
    /// The Crop tool's drag past the screen's edge: how far the pointer was
    /// put back (added to where it is), and a jump asked for but not seen yet
    /// (where to, by how much, frames waited).
    pub crop_off: (i32, i32),
    pub crop_jump: Option<((i32, i32), (i32, i32), u8)>,
    /// The lines the Crop tool's box snapped to (screen x, screen y).
    pub crop_guides: [Option<i32>; 2],
    /// Put the pointer here (window pixels) after this frame.
    pub warp: Option<(i32, i32)>,
    /// Clip right-click menu: (x, y, clip, timeline time).
    pub clip_menu: Option<(i32, i32, u64, f64)>,
    /// Track right-click menu (empty part of a lane): (x, y, track, timeline time).
    pub lane_menu: Option<(i32, i32, usize, f64)>,
    /// A running "captions from speech".
    pub speech: Option<super::captions::SpeechJob>,
    /// A Whisper model downloading (Transcript panel's model list).
    pub whisper_dl: Option<super::whisper_models::Download>,
    /// The language a downloading Whisper size will be used for, and the one a
    /// picked Whisper file is for.
    pub whisper_lang: String,
    /// The Transcript panel's own state (not part of undo).
    pub transcript: super::transcript::TranscriptView,
    /// Closed captions (by start time).
    pub captions: Vec<super::captions::Caption>,
    /// The recogniser's words with their times (all speakers, by time): exact
    /// places for Cut fillers and editing by the text. Held in an `Arc` so
    /// undo snapshots that leave the list alone share the same buffer (C7).
    pub words: Arc<Vec<crate::media::speech::Word>>,
    /// Titles (by start time), the one being edited in the title builder, its
    /// text field, and the builder's scroll / content height.
    pub titles: Vec<super::titles::Title>,
    pub title_sel: Option<usize>,
    pub title_field: crate::ui::textfield::TextField,
    /// A title being moved / trimmed on the timeline: (index, part 0 start / 1 end / 2 body, grab offset).
    pub title_drag: Option<(usize, u8, f64)>,
    /// Last click on a title (for double-click), and its right-click menu (x, y, index).
    pub title_click: Option<(usize, std::time::Instant)>,
    pub title_menu: Option<(i32, i32, usize)>,
    /// Highlights; one being dragged from the library (id, press point, moved),
    /// and a strip end being dragged on the timeline (id, 0 = start / 1 = end).
    pub highlights: Vec<super::highlights::Highlight>,
    /// Social shot spans on the timeline (short-form ranges).
    pub shots: Vec<super::shots::Shot>,
    /// Shot selected in the export dialog / tracking source list (0 = none).
    pub shot_sel: Option<u64>,
    pub highlight_drag: Option<(u64, (i32, i32), bool)>,
    pub hl_edge: Option<(u64, u8)>,
    /// Shot strip end being dragged (id, 0 = start / 1 = end).
    pub shot_edge: Option<(u64, u8)>,
    /// Last click on a shot strip (for double-click rename).
    pub shot_click: Option<(u64, std::time::Instant)>,
    /// Naming box for a shot: (screen x, y, shot id).
    pub shot_naming: Option<(i32, i32, u64)>,
    pub hl_click: Option<(u64, std::time::Instant)>,
    /// Captions over the preview / burned into exports.
    pub cap_show: bool,
    /// Voice people from Preferences (stage 2); synced on Apply / startup.
    pub voice_people: Vec<super::prefs::VoicePerson>,
    /// Channel label → person id aliases from Preferences.
    pub voice_channels: Vec<(String, String)>,
    /// New volume zones start at this level (dB; Preferences).
    pub zone_db: f32,
    /// The program playhead is being dragged this frame (sound scrubs along).
    pub scrubbing: bool,
    /// The Colour tab's copied grade.
    pub grade_clipboard: Option<super::videofx::VideoFx>,
    /// Colour tab "Before": the preview shows clips without their grade.
    pub grade_bypass: bool,
    /// The Colour tab's picture: 0 the sample scene, 1 waveform, 2 vectorscope, 3 histogram.
    pub colour_view: u8,
    /// The Colour tab's settings: their scroll under the pinned picture, and how tall they were.
    pub colour_scroll: i32,
    pub colour_h: i32,
    /// Colour tab "Pick white": the next click on the preview samples a colour.
    pub pick_white: bool,
    /// The warmth / tint that make the picked colour neutral (the Colour tab takes it).
    pub picked_white: Option<(f32, f32)>,
    /// Proxies being made.
    pub proxy_jobs: Vec<super::proxy::Job>,
    /// Preview quality picked under the preview (0 = source) and its list open.
    pub preview_size: usize,
    pub preview_menu: bool,
    /// Non-blocking "busy" chip after a proxy quality switch / while making proxies:
    /// (label, when it started). Cleared once jobs and decode catch up.
    pub proxy_ui_busy: Option<(String, std::time::Instant)>,
    /// Make proxies with the graphics card's encoder when there is one (Preferences).
    pub proxy_hw: bool,
    /// Soft ceiling for all proxies on this PC (gigabytes; from Preferences).
    pub proxy_cap_gb: f32,
    pub cap_burn: bool,
    /// The last press on a clip's volume line (clip, when): a second one soon
    /// after puts it back to 0 dB.
    pub vol_click: Option<(u64, std::time::Instant)>,
    /// Export several sound tracks (named, e.g. one per language) instead of
    /// one mix; their names (see Track::out for what goes in each).
    pub multi_sound: bool,
    pub sound_tracks: Vec<String>,
    /// The Captions lane on the timeline, between video and audio (Transcript panel switch).
    pub cap_timeline: bool,
    /// The Areas bar under the ruler (cut / quiet / review, highlights, socials).
    pub area_timeline: bool,
    /// Areas banner strip expanded (far-left ▶); off = header-only minimize.
    pub areas_bar_exp: bool,
    /// Captions banner strip expanded (far-left ▶); off = header-only minimize.
    pub cap_bar_exp: bool,
    /// Titles banner strip expanded (far-left ▶); off = header-only minimize.
    pub titles_bar_exp: bool,
    /// Last click on an area banner (index, when): a second click soon after
    /// opens or closes the Areas dock field only.
    pub last_area_click: Option<(usize, Instant)>,
    /// Highlight strips inside the Areas bar (default on).
    pub hl_timeline: bool,
    /// Social (shot) strips inside the Areas bar (default on).
    pub shot_timeline: bool,
    /// A caption being dragged in the Captions lane: (index, part 0 start /
    /// 1 end / 2 whole, mouse time minus its start at the press, undo step made).
    pub cap_drag: Option<(usize, u8, f64, bool)>,
    /// How burned-in captions look.
    pub cap_style: super::captions::CaptionStyle,
    /// Full screen: Some(true) the timeline preview, Some(false) the media preview.
    pub fullscreen: Option<bool>,
    /// When the monitor picture was last clicked (double-click: full screen).
    pub last_pic_click: Option<Instant>,
    /// Full-screen player: when the pointer last moved and where it was;
    /// a frame-step button held (direction, since when).
    pub fs_moved: Option<Instant>,
    pub fs_mouse: (i32, i32),
    pub fs_hold: Option<(f64, Instant)>,
    /// The pointer was over the full-screen controls (last frame): the picture
    /// leaves clicks there to them (no double-click exit on a button).
    pub fs_over: bool,
    /// Area right-click menu: (x, y, area index).
    pub area_menu: Option<(i32, i32, usize)>,
    /// Transition right-click menu: (x, y, clip, at its start (else its end)).
    pub tr_menu: Option<(i32, i32, u64, bool)>,
    /// The transition menu's full list open: 0 = transitions, 1 = sounds.
    pub tr_sub: Option<u8>,
    /// The selected transition (clip, at its start) and a handle being dragged (0 = left, 1 = right).
    pub tr_sel: Option<(u64, bool)>,
    /// The area shown in the Inspector (Alt+click its banner): a time inside it,
    /// so it stays the same area when areas are re-sorted or merged.
    pub area_sel: Option<f64>,
    /// Keyframes selected with the Area tool marquee: (clip id, social lane, source time).
    pub key_sel: Vec<(u64, bool, f64)>,
    /// The selected placed effect (sound effect / picture effect / colour floater on a track).
    pub fx_sel: Option<u64>,
    /// A placed effect being dragged: (id, part 0 start / 1 end / 2 body / 3 fade in / 4 fade out, grab offset).
    /// (The last: an undo step was recorded for this drag.)
    pub fx_rdrag: Option<(u64, u8, f64, bool)>,
    /// A placed effect's right-click menu: (x, y, id).
    pub fx_menu: Option<(i32, i32, u64)>,
    /// A volume zone's right-click menu: (x, y, track, index).
    pub zone_menu: Option<(i32, i32, usize, usize)>,
    /// A speed zone handle being dragged.
    pub ramp_drag: Option<super::ramp::RampDrag>,
    /// The timeline's stretched time as it was when a clip drag began (held for the drag).
    pub warp_hold: Option<super::ramp::Warp>,
    /// A speed zone's right-click menu: (x, y, clip, point or part, 0 point / 1 part, timeline time).
    pub ramp_menu: Option<(i32, i32, u64, usize, u8, f64)>,
    pub tr_drag: Option<u8>,
    /// The clip menu's open group (Edit, Transitions, ...).
    pub clip_sub: Option<u8>,
    /// A Quiet times dropdown open: (0 = transition, 1 = sound, x, y).
    pub quiet_dd: Option<(u8, i32, i32)>,
    /// The Transitions panel's "every cut" dropdown open: (0 = transition, 1 = sound, x, y).
    pub cuts_dd: Option<(u8, i32, i32)>,
    /// The Transitions panel's Auto transitions section is open (closed by default).
    pub auto_tr_open: bool,
    /// The Transitions panel shows video transitions (0) or sounds (1).
    pub tr_tab: u8,
    /// A level point being dragged: (track, index).
    pub level_drag: Option<(usize, usize)>,
    /// A duck handle being dragged: (track, duck, part 0 start / 1 end / 2 level, fades with Ctrl).
    pub duck_drag: Option<(usize, usize, u8, bool)>,
    /// Where a press on an area banner began (a click toggles only if it stayed put).
    pub banner_press: Option<i32>,
    /// "Add transitions to the cuts" (Quiet times / Finish).
    pub smooth: super::quiet::SmoothCuts,
    /// Varies "random favourite" between sessions.
    pub smooth_seed: u64,
    /// Starred effects and transitions (Effects panel), by id.
    pub fav_fx: Vec<String>,
    /// Quiet-time detection: settings, the running listen, measured levels.
    pub quiet: super::quiet::QuietState,
    /// Scene cuts being looked for (see scenes.rs).
    pub scenes: Option<super::scenes::SceneJob>,
    /// A clip being steadied (see stabilize.rs).
    pub stab_job: Option<super::stabilize::StabJob>,
    /// A running audio sync.
    pub sync: Option<super::sync::SyncJob>,
    /// Effects panel: tab (0 video, 1 colour, 2 audio), closed sub-categories, scroll.
    pub fx_tab: u8,
    pub fx_closed: HashSet<String>,
    pub fx_scroll: i32,
    /// The Transitions panel's scroll and content height.
    pub tr_scroll: i32,
    pub tr_total: i32,
    /// The Titles panel's scroll.
    pub titles_scroll: i32,
    /// The Titles panel's content height last frame (for its scroll bar).
    pub titles_total: i32,
    /// The Areas panel's scroll.
    pub areas_scroll: i32,
    /// Areas panel tab: 0 areas, 1 Quiet times.
    pub areas_tab: u8,
    /// What Finish acts on: [quiet times, cut areas, editor's recommendations, markers (not chapters)].
    pub finish_kinds: [bool; 4],
    /// An editor's recommendation note being typed: (area, its text box).
    pub area_note: Option<(usize, crate::ui::textfield::TextField)>,
    /// Height of the Effects panel's content last frame (for scrolling).
    pub fx_total: i32,
    /// Tools panel: one wrapping flow (true) or each group on its own row; its scroll.
    pub tools_flow: bool,
    /// Fades: the open Fades box, the default fades, a bumper being dragged
    /// (clip, 0 = in / 1 = out), and where a Listen stops.
    pub fade_box: Option<super::fades::FadeBox>,
    pub fade_preset: super::fades::FadePreset,
    pub fade_drag: Option<(u64, u8)>,
    pub listen_stop: Option<f64>,
    /// Where the playhead was before a Listen (it goes back there after).
    pub listen_return: Option<f64>,
    pub tools_scroll: i32,
    /// An effect or transition being dragged from the Effects panel: (id, press point, active).
    pub fx_drag: Option<(String, (i32, i32), bool)>,
    /// Ruler right-click menu: (x, y, timeline time).
    pub ruler_menu: Option<(i32, i32, f64)>,
    /// New transitions last this long (seconds).
    pub tr_dur: f64,
    next_id: u64,
    adopted_format: bool,
    last_tick: Option<Instant>,
    /// The timeline plays only inside this stretch (Subject / tracking's
    /// range, while that panel is what is watched).
    pub play_window: Option<(f64, f64)>,
}

impl Default for Editor {
    fn default() -> Self {
        let mut e = Editor {
            fps: 30.0,
            width: 1920,
            height: 1080,
            safe_zone: false,
            sample_rate: 48_000,
            duration: 60.0,
            program: Transport::new(),
            source: Transport::new(),
            source_duration: 0.0,
            tool: Tool::Select,
            tool_alt: false,
            tool_keep: false,
            tool_twice: true,
            tool_keys: Vec::new(),
            cmd_keys: Vec::new(),
            snapping: true,
            zoom: 20.0,
            scroll: 0.0,
            vscroll: [0, 0],
            bar_anchor: None,
            tl_split: None,
            zoom_pinned: false,
            zoom_open: false,
            show_open: false,
            show_pinned: false,
            view: ViewPrefs::default(),
            undo_limit: 200,
            hold_secs: 2.0,
            ramp_secs: 0.6,
            ramp_slow: 0.3,
            color_match: None,
            reframe: None,
            tracking: None,
            subjects: Vec::new(),
            subject_sel: 0,
            track_drive: 2, // Vertical: lock onto someone in the clip (Overlay needs a sticker above)
            track_set: Default::default(),
            track_drag: None,
            track_fix: None,
            track_zoom: 1.0,
            track_zoom_end: 1.0,
            track_to_edit: false,
            track_tune: false,
            track_live: true,
            track_seen: None,
            track_ease_drag: None,
            track_range: None,
            track_free: false,
            track_sizes: super::tracking_panel::load_sizes(),
            track_sizes_dirty: false,
            track_hide: super::tracking_panel::load_hide(),
            track_peek: None,
            multicam: Vec::new(),
            compounds: Vec::new(),
            multicam_view: false,
            favourites: Default::default(),
            edit_by_text: false,
            beats: Vec::new(),
            lanes_w: 800,
            reveal: None,
            tracks: Vec::new(),
            media: Vec::new(),
            clips: Vec::new(),
            selected: Vec::new(),
            loudness_job: None,
            notice: None,
            episode: None,
            selected_media: None,
            src_in: None,
            src_out: None,
            src_marks_of: None,
            insert_range: None,
            media_drag: None,
            title_new_drag: None,
            titles_menu: None,
            drag: None,
            key_drag: None,
            markers: Vec::new(),
            mark_in: None,
            mark_out: None,
            follow: true,
            clipboard: Vec::new(),
            dropped: None,
            history: vec!["New Project".into()],
            undo: Vec::new(),
            redo: Vec::new(),
            sections: [true; 8],
            volume: 0.8,
            volume_default: 0.8,
            muted: false,
            audio: Default::default(),
            fx_waves: Default::default(),
            offline_checked: None,
            video: Default::default(),
            gpu: false,
            overlays: Vec::new(),
            color_picker: None,
            meter: [0.0; 2],
            track_meter: Vec::new(),
            mixer_scroll: 0,
            lib: Default::default(),
            project_file: None,
            user_name: String::new(),
            team_notes: Vec::new(),
            add_ask: true,
            drop_spot: None,
            landing: None,
            sketch: false,
            add_all_audio: false,
            pending_add: None,
            add_queue: Default::default(),
            track_menu: None,
            chan_fx: None,
            chan_fx_rec: false,
            place: Place::default(),
            markers_menu: None,
            markers_scroll: 0,
            marker_edit: None,
            marker_field: Default::default(),
            marker_menu: None,
            marker_naming: None,
            naming_fresh: false,
            name_at_playhead: None,
            naming_field: Default::default(),
            areas: Vec::new(),
            invalid: Vec::new(),
            area_drag: None,
            area_new: None,
            hold: None,
            duck_track: None,
            speed_clip: None,
            pgm_frame: None,
            crop_drag: None,
            crop_hit: None,
            crop_off: (0, 0),
            crop_jump: None,
            crop_guides: [None, None],
            warp: None,
            clip_menu: None,
            lane_menu: None,
            level_drag: None,
            duck_drag: None,
            banner_press: None,
            area_menu: None,
            fullscreen: None,
            captions: Vec::new(),
            words: Arc::new(Vec::new()),
            titles: Vec::new(),
            title_sel: None,
            title_field: Default::default(),
            title_drag: None,
            title_click: None,
            title_menu: None,
            highlights: Vec::new(),
            shots: Vec::new(),
            shot_sel: None,
            highlight_drag: None,
            hl_edge: None,
            shot_edge: None,
            shot_click: None,
            shot_naming: None,
            hl_click: None,
            speech: None,
            whisper_dl: None,
            whisper_lang: String::new(),
            transcript: Default::default(),
            cap_show: true,
            voice_people: Vec::new(),
            voice_channels: Vec::new(),
            zone_db: -12.0,
            scrubbing: false,
            grade_clipboard: None,
            grade_bypass: false,
            colour_view: 0,
            colour_scroll: 0,
            colour_h: 0,
            pick_white: false,
            picked_white: None,
            proxy_jobs: Vec::new(),
            preview_size: 0,
            preview_menu: false,
            proxy_ui_busy: None,
            proxy_hw: true,
            proxy_cap_gb: 20.0,
            cap_burn: false,
            vol_click: None,
            multi_sound: false,
            sound_tracks: Vec::new(),
            cap_timeline: true,
            area_timeline: true,
            areas_bar_exp: true,
            cap_bar_exp: true,
            titles_bar_exp: true,
            last_area_click: None,
            hl_timeline: true,
            shot_timeline: true,
            cap_drag: None,
            cap_style: Default::default(),
            last_pic_click: None,
            fs_moved: None,
            fs_mouse: (0, 0),
            fs_hold: None,
            fs_over: false,
            tr_menu: None,
            tr_sub: None,
            tr_sel: None,
            area_sel: None,
            key_sel: Vec::new(),
            fx_sel: None,
            fx_rdrag: None,
            fx_menu: None,
            zone_menu: None,
            ramp_drag: None,
            warp_hold: None,
            ramp_menu: None,
            tr_drag: None,
            clip_sub: None,
            quiet_dd: None,
            cuts_dd: None,
            auto_tr_open: false,
            tr_tab: 0,
            smooth: Default::default(),
            smooth_seed: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            fav_fx: Vec::new(),
            quiet: Default::default(),
            scenes: None,
            stab_job: None,
            sync: None,
            fx_tab: 0,
            fx_closed: HashSet::new(),
            fx_scroll: 0,
            tr_scroll: 0,
            tr_total: 0,
            titles_scroll: 0,
            titles_total: 0,
            areas_scroll: 0,
            areas_tab: 0,
            finish_kinds: [true, true, true, false],
            area_note: None,
            fx_total: 0,
            tools_flow: false,
            fade_box: None,
            fade_preset: Default::default(),
            fade_drag: None,
            listen_stop: None,
            listen_return: None,
            tools_scroll: 0,
            fx_drag: None,
            ruler_menu: None,
            tr_dur: 1.0,
            next_id: 1,
            adopted_format: false,
            last_tick: None,
            play_window: None,
        };
        // Video Main only (titles live on the Titles banner bar, not a V-track) and one audio Main; importing makes the others.
        e.add_track(TrackKind::Video, "Main");
        e.add_track(TrackKind::Audio, "Main");
        e
    }
}

impl Editor {
    /// A right-click menu or dropdown of the timeline / library is open: it
    /// takes every click and key first, nothing under it reacts (every such
    /// menu belongs here).
    pub fn menu_open(&self) -> bool {
        self.track_menu.is_some()
            || self.markers_menu.is_some()
            || self.ruler_menu.is_some()
            || self.clip_menu.is_some()
            || self.lane_menu.is_some()
            || self.title_menu.is_some()
            || self.marker_menu.is_some()
            || self.marker_naming.is_some()
            || self.shot_naming.is_some()
            || self.area_menu.is_some()
            || self.tr_menu.is_some()
            || self.fx_menu.is_some()
            || self.zone_menu.is_some()
            || self.ramp_menu.is_some()
            || self.cuts_dd.is_some()
            || self.lib.menu.is_some()
            || self.lib.hl_menu.is_some()
            || self.lib.shelf_ui.menu_open()
            || self.titles_menu.is_some()
    }

    /// The key shown for `tool`: as bound in Preferences, else its default.
    /// A command's key as bound now (its first one), or the default before
    /// Preferences are read.
    pub fn key_hint(&self, cmd: super::prefs::Cmd) -> String {
        match self.cmd_keys.iter().find(|(c, _)| *c == cmd) {
            Some((_, k)) => k.clone(),
            None => super::prefs::info(cmd).defaults.first().map(|d| d.to_string()).unwrap_or_default(),
        }
    }

    pub fn tool_key(&self, tool: Tool) -> String {
        match self.tool_keys.iter().find(|(t, _)| *t == tool) {
            Some((_, k)) => k.clone(),
            None => tool.key().to_ascii_uppercase().to_string(),
        }
    }

    pub(crate) fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Gives every marker and area a number of its own: new ones (made with
    /// 0), ones from older projects, and copies that share one. Tracking
    /// ranges refer to them by it. Cheap when nothing needs a number.
    pub fn ensure_mark_ids(&mut self) {
        let mut ids: Vec<u64> = self.markers.iter().map(|m| m.id).chain(self.areas.iter().chain(&self.invalid).map(|a| a.id)).collect();
        ids.sort_unstable();
        let n = ids.len();
        ids.dedup();
        if ids.len() == n && ids.first().is_none_or(|&f| f != 0) {
            return;
        }
        let mut seen = std::collections::HashSet::new();
        let mut fresh = Vec::new();
        for (k, id) in self.markers.iter().map(|m| m.id).chain(self.areas.iter().chain(&self.invalid).map(|a| a.id)).enumerate() {
            if id == 0 || !seen.insert(id) {
                fresh.push(k);
            }
        }
        let nm = self.markers.len();
        let na = self.areas.len();
        for k in fresh {
            let id = self.new_id();
            if k < nm {
                self.markers[k].id = id;
            } else if k < nm + na {
                self.areas[k - nm].id = id;
            } else {
                self.invalid[k - nm - na].id = id;
            }
        }
    }

    // ----- transport -------------------------------------------------------

    /// Advance playback. `audio_clock` names the transport whose position is
    /// driven by the audio device (Some(true) = program, Some(false) = source);
    /// that one is not advanced by wall-clock time. Returns true while playing.
    pub fn tick(&mut self, audio_clock: Option<bool>) -> bool {
        let now = Instant::now();
        let dt = self.last_tick.map(|t| (now - t).as_secs_f64()).unwrap_or(0.0).min(0.25);
        let any = self.program.playing || self.source.playing;
        let first = self.last_tick.is_none();
        self.last_tick = if any { Some(now) } else { None };
        let (window, frame) = (self.play_window, 1.0 / self.fps.max(1.0));
        let (dur, sdur) = (self.program_duration(), self.source_duration);
        // The program loops between In and Out (the whole edit without marks).
        let (lo, hi) = self.in_out();
        let cuts = if self.program.playing { self.cut_ranges() } else { Vec::new() };
        for (is_prog, tr, d) in [(true, &mut self.program, dur), (false, &mut self.source, sdur)] {
            if !tr.playing {
                continue;
            }
            // Kept to a stretch: started outside it (or at its end), it plays from the start.
            let window = window.filter(|_| is_prog);
            if let Some((a, z)) = window {
                let far = z + tr.rate.abs().max(1.0) * 0.5;
                if tr.rate > 0.0 && (tr.position < a - 1e-6 || tr.position > far || first && tr.position > z - 1.5 * frame) {
                    tr.position = a;
                } else if tr.rate < 0.0 && first && (tr.position <= a + 1e-6 || tr.position > z) {
                    tr.position = z - 1e-3;
                }
            }
            if audio_clock != Some(is_prog) || tr.rate != 1.0 {
                tr.position += dt * tr.rate;
            }
            if let Some((a, _)) = window.filter(|w| tr.rate < 0.0 && tr.position <= w.0) {
                tr.position = a;
                tr.playing = false;
                tr.rate = 1.0;
                continue;
            }
            if tr.rate < 0.0 {
                // Backwards: closed flags are skipped the other way; it stops at the start.
                if is_prog {
                    if let Some(&(a, _)) = cuts.iter().find(|(a, b)| tr.position > *a + 1e-6 && tr.position <= *b + 1e-6) {
                        tr.position = a;
                    }
                }
                if tr.position <= 0.0 {
                    tr.position = 0.0;
                    tr.playing = false;
                    tr.rate = 1.0;
                }
                continue;
            }
            // Closed flags are skipped while playing (they're cut on export too).
            if is_prog {
                if let Some(&(_, b)) = cuts.iter().find(|(a, b)| tr.position >= *a - 1e-6 && tr.position < *b - 1e-6) {
                    tr.position = b;
                }
            }
            if let Some((a, z)) = window {
                if tr.position >= z - 1e-3 {
                    if tr.looping {
                        tr.position = a;
                    } else {
                        // (On its last frame, not on what comes after it.)
                        tr.position = (z - frame).max(a);
                        tr.playing = false;
                        tr.rate = 1.0;
                    }
                }
                continue;
            }
            if is_prog && tr.looping && hi > lo && tr.position >= hi {
                tr.position = lo;
                continue;
            }
            if tr.position >= d {
                if tr.looping && d > 0.0 {
                    tr.position %= d;
                } else {
                    tr.position = d.max(0.0);
                    tr.playing = false;
                    tr.rate = 1.0;
                }
            }
        }
        if !self.program.playing && !self.source.playing {
            self.last_tick = None; // (played again at once: that is a new start)
        }
        any
    }

    pub fn toggle_play(tr: &mut Transport, duration: f64) {
        if duration <= 0.0 {
            return;
        }
        if !tr.playing && tr.position >= duration {
            tr.position = 0.0;
        }
        tr.playing = !tr.playing;
        tr.rate = 1.0;
    }

    /// Shuttle: play forwards (`dir` 1) or backwards (-1); again in the same
    /// direction doubles the speed, up to 8x. Returns a status message.
    pub fn shuttle(tr: &mut Transport, dir: f64, duration: f64) -> String {
        if duration <= 0.0 {
            return String::new();
        }
        if tr.playing && tr.rate * dir > 0.0 {
            tr.rate = (tr.rate * 2.0).clamp(-8.0, 8.0);
        } else {
            if dir > 0.0 && tr.position >= duration {
                tr.position = 0.0;
            }
            if dir < 0.0 && tr.position <= 0.0 {
                return "At the start".into();
            }
            tr.playing = true;
            tr.rate = dir;
        }
        match tr.rate {
            1.0 => "Playing".into(),
            r if r > 0.0 => format!("Fast forward {r}x (sound off; L faster, K stops)"),
            r => format!("Playing backwards {}x (sound off; J faster, K stops)", -r),
        }
    }

    pub fn step(tr: &mut Transport, frames: f64, fps: f64, duration: f64) {
        tr.playing = false;
        tr.rate = 1.0;
        let f = (tr.position * fps).round() + frames;
        tr.position = (f / fps).clamp(0.0, duration.max(0.0));
    }

    pub fn timecode(&self, t: f64) -> String {
        timecode(t, self.fps)
    }

    /// End of the last clip (0 when empty).
    pub fn content_end(&self) -> f64 {
        self.clips.iter().map(|c| c.end()).fold(0.0, f64::max)
    }

    /// Playable length of the sequence.
    pub fn program_duration(&self) -> f64 {
        let e = self.content_end();
        if e > 0.0 {
            e
        } else {
            self.duration
        }
    }

    /// The visible length grows with the content (for edits made outside this module).
    pub fn update_duration_pub(&mut self) {
        self.update_duration();
    }

    fn update_duration(&mut self) {
        self.duration = (self.content_end() * 1.25).max(60.0);
    }

    pub fn snap_frame(&self, t: f64) -> f64 {
        (t * self.fps).round() / self.fps
    }

    // ----- history ---------------------------------------------------------

    pub fn push_history(&mut self, s: impl Into<String>) {
        self.history.push(s.into());
        if self.history.len() > 200 {
            self.history.remove(0);
        }
    }

    fn snapshot(&self, label: &str) -> Snapshot {
        Snapshot {
            label: label.into(),
            tracks: self.tracks.clone(),
            clips: self.clips.clone(),
            markers: self.markers.clone(),
            marks: (self.mark_in, self.mark_out),
            areas: self.areas.clone(),
            invalid: self.invalid.clone(),
            captions: self.captions.clone(),
            words: Arc::clone(&self.words),
            beats: self.beats.clone(),
            multicam: self.multicam.clone(),
            compounds: self.compounds.clone(),
            titles: self.titles.clone(),
            highlights: self.highlights.clone(),
            shots: self.shots.clone(),
            smooth: self.smooth.clone(),
            smooth_seed: self.smooth_seed,
            subjects: self.subjects.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.tracks = s.tracks;
        self.clips = s.clips;
        self.markers = s.markers;
        (self.mark_in, self.mark_out) = s.marks;
        self.areas = s.areas;
        self.invalid = s.invalid;
        self.captions = s.captions;
        self.words = s.words;
        self.beats = s.beats;
        self.multicam = s.multicam;
        self.compounds = s.compounds;
        self.titles = s.titles;
        self.highlights = s.highlights;
        self.shots = s.shots;
        if self.shot_sel.is_some_and(|id| !self.shots.iter().any(|s| s.id == id)) {
            self.shot_sel = None;
        }
        self.smooth = s.smooth;
        self.smooth_seed = s.smooth_seed;
        self.subjects = s.subjects;
        if !self.subjects.iter().any(|x| x.id == self.subject_sel) {
            self.subject_sel = self.subjects.last().map_or(0, |x| x.id);
        }
    }

    /// Exclusive access to the word list (clones only when undo still shares it).
    pub fn words_mut(&mut self) -> &mut Vec<crate::media::speech::Word> {
        Arc::make_mut(&mut self.words)
    }

    /// An undo step for an edit made by the caller (panels, effects).
    /// The last edits made (for tests).
    #[cfg(test)]
    pub fn last_edit(&self) -> Vec<String> {
        self.undo.iter().rev().take(4).map(|s| s.label.to_string()).collect()
    }

    pub fn record_edit(&mut self, label: &str) {
        self.begin_edit(label);
    }

    /// The last recorded edit becomes part of the one before it (one undo
    /// step for an edit that calls another that records itself).
    pub fn fold_last_edit(&mut self) {
        if self.undo.len() >= 2 {
            self.undo.pop();
            self.history.pop();
        }
    }

    /// Record the current state before an edit.
    pub(crate) fn begin_edit(&mut self, label: &str) {
        let s = self.snapshot(label);
        self.commit(s);
    }

    fn commit(&mut self, before: Snapshot) {
        self.push_history(before.label.clone());
        self.undo.push(before);
        while self.undo.len() > self.undo_limit.max(10) {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> Option<String> {
        let s = self.undo.pop()?;
        let cur = self.snapshot(&s.label);
        self.redo.push(cur);
        let label = s.label.clone();
        self.restore(s);
        self.after_restore();
        self.history.pop();
        Some(label)
    }

    pub fn redo(&mut self) -> Option<String> {
        let s = self.redo.pop()?;
        let cur = self.snapshot(&s.label);
        self.undo.push(cur);
        let label = s.label.clone();
        self.restore(s);
        self.after_restore();
        self.push_history(label.clone());
        Some(label)
    }

    fn after_restore(&mut self) {
        let ids: Vec<u64> = self.clips.iter().map(|c| c.id).collect();
        self.selected.retain(|s| ids.contains(s));
        self.update_duration();
    }

    // ----- media pool ------------------------------------------------------

    /// Add a file to the pool with the given stream selection (re-importing
    /// a file updates its selection) and start decoding its enabled audio.
    pub fn add_media(&mut self, info: MediaInfo, enabled: Vec<bool>) -> u64 {
        let id = match self.media.iter_mut().find(|m| m.info.path == info.path) {
            Some(m) => {
                m.enabled = enabled;
                m.in_library = true;
                m.id
            }
            None => {
                let id = self.new_id();
                let name = info.file_name();
                self.media.push(MediaItem { id, info, enabled, in_library: true, folder: None });
                self.push_history(format!("Import {name}"));
                id
            }
        };
        self.request_audio(id);
        id
    }

    /// Queue background decoding for every enabled audio stream of a media item.
    pub fn request_audio(&mut self, id: u64) {
        if self.sketch {
            return;
        }
        let Some(m) = self.media.iter().find(|m| m.id == id) else { return };
        let path = m.info.path.clone();
        let streams: Vec<usize> =
            m.info.streams.iter().filter(|s| s.kind == StreamKind::Audio && m.is_enabled(s.index)).map(|s| s.index).collect();
        // All of a file's streams in one read of the file.
        self.audio.request_streams(id, &streams, path);
    }

    pub fn set_stream_enabled(&mut self, media: u64, stream: usize, on: bool) {
        if let Some(m) = self.media.iter_mut().find(|m| m.id == media) {
            if let Some(e) = m.enabled.get_mut(stream) {
                *e = on;
            }
        }
        if on {
            self.request_audio(media);
        }
    }

    /// Fingerprint of everything that affects audio playback.
    pub fn audio_signature(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0100_0000_01b3);
        };
        for c in &self.clips {
            mix(c.id);
            mix(c.start.to_bits());
            mix(c.in_point.to_bits());
            mix(c.speed.to_bits());
            for k in &c.ramp {
                mix(k.at.to_bits() ^ k.speed.to_bits().rotate_left(17));
            }
            mix(c.reverse as u64 | (c.keep_pitch as u64) << 1);
            mix(c.dur.to_bits());
            mix(c.track as u64);
            for tr in [&c.tin, &c.tout].into_iter().flatten() {
                if let Some(n) = &tr.sound {
                    for b in n.bytes() {
                        mix(b as u64);
                    }
                    mix(tr.sound_db.to_bits() as u64);
                }
            }
            if !c.afx.is_empty() {
                for v in c.afx.summary() {
                    for b in v.bytes() {
                        mix(b as u64);
                    }
                }
            }
        }
        for (i, t) in self.tracks.iter().enumerate() {
            mix(t.enabled as u64 | (t.solo as u64) << 1 | (self.follows_cuts(i) as u64) << 2);
            for b in t.cfx.summary().concat().bytes() {
                mix(b as u64);
            }
            // Placed sound effects (where, how long, which effect).
            for g in t.fx.iter().filter(|g| g.is_audio()) {
                for v in [g.start, g.end, g.fade_in, g.fade_out] {
                    mix(v.to_bits());
                }
                if let super::fxregion::RegionFx::Audio(a) = &g.fx {
                    for b in a.summary().concat().bytes() {
                        mix(b as u64);
                    }
                }
            }
        }
        // Sounds placed in titles (the title's place and each sound's file, time
        // and level): a title placed, moved or given a sound plays it at once.
        for t in &self.titles {
            if t.design.sounds.is_empty() {
                continue;
            }
            mix(t.start.to_bits());
            mix(t.end.to_bits());
            for snd in &t.design.sounds {
                mix(snd.t.to_bits());
                mix(snd.db.to_bits() as u64);
                for b in snd.name.bytes() {
                    mix(b as u64);
                }
            }
        }
        // Closed flags are left out of what plays.
        for (a, b) in self.cut_ranges() {
            mix(a.to_bits());
            mix(b.to_bits());
        }
        h
    }

    /// Every track's fader, pan and level points, in played time (`played`:
    /// closed flags left out) or timeline time.
    /// The sound tracks an export writes when several are asked for: per
    /// track its name and, per timeline track, whether it is in it (the
    /// baseline channels and its own). Empty: one mix of everything.
    pub fn sound_sets(&self) -> Vec<(String, Vec<bool>)> {
        let outs: Vec<u64> = self.tracks.iter().map(|t| t.out).collect();
        self.sound_sets_with(self.multi_sound, &self.sound_tracks, &outs)
    }

    /// `sound_sets` for these choices: on, the tracks' names, and per
    /// timeline track its `Track::out`.
    pub fn sound_sets_with(&self, on: bool, names: &[String], outs: &[u64]) -> Vec<(String, Vec<bool>)> {
        if !on || names.is_empty() {
            return Vec::new();
        }
        names
            .iter()
            .enumerate()
            .map(|(k, n)| {
                let name = if n.trim().is_empty() { format!("Sound {}", k + 1) } else { n.trim().to_string() };
                let ins = self.tracks.iter().enumerate().map(|(i, t)| {
                    let out = outs.get(i).copied().unwrap_or(t.out);
                    t.kind != TrackKind::Audio || (out >> (k + 1)) & 1 != 0
                });
                (name, ins.collect())
            })
            .collect()
    }

    /// Audio channels muted, and soloed (their names), e.g. to ask before an export.
    pub fn muted_and_soloed(&self) -> (Vec<String>, Vec<String>) {
        let name = |t: &Track| if t.label.trim().is_empty() { t.name.clone() } else { format!("{} {}", t.name, t.label.trim()) };
        let audio = || self.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
        (audio().filter(|t| !t.enabled).map(name).collect(), audio().filter(|t| t.solo).map(name).collect())
    }

    /// Every audio channel heard again: mutes and solos off. Undoable.
    pub fn unmute_all(&mut self) {
        self.begin_edit("Unmute all channels");
        for t in self.tracks.iter_mut().filter(|t| t.kind == TrackKind::Audio) {
            t.enabled = true;
            t.solo = false;
        }
    }

    pub fn track_mixes(&self, played: bool) -> Vec<super::audio::TrackMix> {
        let cuts = if played { self.cut_ranges() } else { Vec::new() };
        self.tracks
            .iter()
            .map(|t| super::audio::TrackMix {
                vol: t.volume,
                pan: t.pan,
                points: t.levels.iter().map(|&(tt, g)| (areas::map_to_play(&cuts, tt), g)).collect(),
                ducks: t.ducks.iter().map(|d| super::audio::Duck { start: areas::map_to_play(&cuts, d.start), end: areas::map_to_play(&cuts, d.end), ..*d }).filter(|d| d.end - d.start > 0.02).collect(),
            })
            .collect()
    }

    /// A track's level (linear) at timeline time t.
    pub fn level_at(&self, track: usize, t: f64) -> f32 {
        self.track_mixes(false).get(track).map_or(1.0, |m| m.level(t))
    }

    /// The level point in effect on `track` at t (one with its own level), if any.
    pub fn level_point_at(&self, track: usize, t: f64) -> Option<usize> {
        let tr = self.tracks.get(track)?;
        let i = tr.levels.partition_point(|p| p.0 <= t);
        (i > 0 && tr.levels[i - 1].1 >= 0.0).then(|| i - 1)
    }

    /// Adds a level point (replacing one at the same frame). Undoable.
    pub fn add_level_point(&mut self, track: usize, t: f64, level: f32, label: &str) {
        if track >= self.tracks.len() {
            return;
        }
        self.begin_edit(label);
        self.put_level_point(track, t, level);
    }

    fn put_level_point(&mut self, track: usize, t: f64, level: f32) {
        let t = self.snap_frame(t.max(0.0));
        let half = 0.5 / self.fps.max(1.0);
        let l = &mut self.tracks[track].levels;
        l.retain(|p| (p.0 - t).abs() > half);
        l.push((t, level));
        l.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    /// Lowers the track by `db` for `dur` seconds from t, then back to what it was.
    pub fn duck_level(&mut self, track: usize, t: f64, dur: f64, db: f32) {
        if track >= self.tracks.len() {
            return;
        }
        let before = self.level_at(track, t);
        let after_point = self.level_point_at(track, t + dur).map(|i| self.tracks[track].levels[i].1).unwrap_or(-1.0);
        self.begin_edit("Add volume zone");
        self.put_level_point(track, t, before * 10f32.powf(db / 20.0));
        self.put_level_point(track, t + dur, after_point);
    }

    /// Adds a duck from a to b on an audio track (default fades). Undoable.
    pub fn add_duck(&mut self, track: usize, a: f64, b: f64, db: f32) {
        self.add_ducks(&[track], a, b, db);
    }

    /// A volume zone on each of `tracks` from `a` to `b` at `db` (one undo step).
    pub fn add_ducks(&mut self, tracks: &[usize], a: f64, b: f64, db: f32) {
        let tracks: Vec<usize> = tracks.iter().copied().filter(|t| *t < self.tracks.len()).collect();
        if tracks.is_empty() || b - a < 0.1 {
            return;
        }
        self.begin_edit(if tracks.len() > 1 { "Add volume zones" } else { "Add volume zone" });
        for track in tracks {
            self.push_duck(track, a, b, db);
        }
    }

    pub(crate) fn push_duck_pub(&mut self, track: usize, a: f64, b: f64, db: f32) {
        self.push_duck(track, a, b, db);
    }

    fn push_duck(&mut self, track: usize, a: f64, b: f64, db: f32) {
        let len = b - a;
        let d = super::audio::Duck { start: self.snap_frame(a), end: self.snap_frame(b), db, fade_in: (0.15f64).min(len / 3.0), fade_out: (0.3f64).min(len / 3.0) };
        let ducks = &mut self.tracks[track].ducks;
        ducks.push(d);
        ducks.sort_by(|x, y| x.start.total_cmp(&y.start));
    }

    /// Moves a track up / down past its neighbour of the same kind (Titles stays on top). Undoable.
    pub fn move_track(&mut self, i: usize, up: bool) -> bool {
        let Some(kind) = self.tracks.get(i).map(|t| t.kind) else { return false };
        let j = if up { i.checked_sub(1) } else { Some(i + 1) };
        let Some(j) = j.filter(|j| self.tracks.get(*j).is_some_and(|t| t.kind == kind && !t.titles) && !self.tracks[i].titles) else { return false };
        self.begin_edit(if up { "Move channel up" } else { "Move channel down" });
        self.tracks.swap(i, j);
        for c in &mut self.clips {
            if c.track == i {
                c.track = j;
            } else if c.track == j {
                c.track = i;
            }
        }
        true
    }

    /// Removes a track's level points.
    pub fn clear_levels(&mut self, track: usize) {
        if self.tracks.get(track).is_some_and(|t| !t.levels.is_empty()) {
            self.begin_edit("Remove level points");
            self.tracks[track].levels.clear();
        }
    }

    /// Live [left, right] gain of every track (index = track), from fader and pan.
    #[cfg(test)]
    pub fn track_gains(&self) -> Vec<[f32; 2]> {
        self.tracks.iter().map(|t| super::audio::track_gains(t.volume, t.pan)).collect()
    }

    /// Mixer sources for the sequence as it plays (closed flags left out;
    /// enabled audio tracks, decoded clips). Positions are in played time.
    pub fn program_sources(&self) -> Vec<super::audio::Source> {
        self.sources_for(&self.played_clips())
    }

    /// Mixer sources for these clips.
    pub fn sources_for(&self, clips: &[Clip]) -> Vec<super::audio::Source> {
        let r = super::audio::RATE as f64;
        let any_solo = self.tracks.iter().any(|t| t.kind == TrackKind::Audio && t.solo);
        // `clips` are as played (closed flags left out): the regions follow.
        let regions = self.played_regions();
        clips
            .iter()
            .filter(|c| c.kind == TrackKind::Audio && self.tracks[c.track].enabled && (!any_solo || self.tracks[c.track].solo))
            .filter_map(|c| {
                Some(super::audio::Source {
                    ramp: c.has_ramp().then(|| std::sync::Arc::new(c.speed_map())),
                    pcm: self.audio.pcm(c.media, c.stream)?,
                    start: (c.start * r).round() as i64,
                    src_in: (c.in_point * r).round() as i64,
                    len: (c.dur * r).round() as i64,
                    track: c.track,
                    fx: c.afx.clone(),
                    st: Default::default(),
                    speed: c.speed,
                    reverse: c.reverse,
                    keep_pitch: c.keep_pitch,
                    grains: Vec::new(),
                    regions: {
                        let mut v: Vec<super::fxregion::AudioRegion> = regions.get(c.track).map_or(Vec::new(), |rs| rs.iter().filter(|g| g.end > c.start && g.start < c.end()).filter_map(super::fxregion::AudioRegion::new).collect());
                        // The channel's own effects: over the whole clip, no fades.
                        let cfx = &self.tracks[c.track].cfx;
                        if !cfx.is_empty() {
                            let g = super::fxregion::FxRegion { id: 0, start: c.start, end: c.end(), fade_in: 0.0, fade_out: 0.0, label: "Channel".into(), fx: super::fxregion::RegionFx::Audio(cfx.clone()) };
                            v.extend(super::fxregion::AudioRegion::new(&g));
                        }
                        v
                    },
                    env: super::compose::sound_envelope(c),
                    noise: None,
                })
            })
            .chain(super::sounds::sources(clips, self.fps))
            .chain(super::sounds::title_sources(&self.played_titles()))
            .collect()
    }

    /// For the waveform with effects: a fingerprint of what changes audio clip
    /// `c`'s sound beyond its level (its own effects but gain and fades,
    /// effects placed over it, the channel's), and None when there is nothing
    /// (the file's waveform, scaled, is right then).
    pub fn wave_fx_sig(&self, c: &Clip) -> Option<u64> {
        let own = super::audiofx::AudioFx { gain_db: 0.0, fade_in: 0.0, fade_out: 0.0, fade_curve: 0, ..c.afx.clone() };
        let tr = self.tracks.get(c.track)?;
        let placed: Vec<&super::fxregion::FxRegion> = tr.fx.iter().filter(|g| g.is_audio() && g.end > c.start && g.start < c.end()).collect();
        if own.is_empty() && placed.is_empty() && tr.cfx.is_empty() {
            return None;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        format!("{own:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{:?}", tr.cfx, c.media, c.stream, c.start, c.in_point, c.dur, c.speed, c.reverse as u8 | (c.keep_pitch as u8) << 1, c.ramp).hash(&mut h);
        for g in placed {
            format!("{}|{}|{}|{}|{:?}", g.start, g.end, g.fade_in, g.fade_out, g.fx).hash(&mut h);
        }
        Some(h.finish())
    }

    /// Audio clip `c`'s sound for the waveform with effects: as the mixer
    /// plays it (timeline time), without its gain, fades and keyframes (those
    /// are drawn onto the peaks, so dragging them redraws at once).
    pub fn wave_source(&self, c: &Clip) -> Option<super::audio::Source> {
        let r = super::audio::RATE as f64;
        let tr = self.tracks.get(c.track)?;
        let mut regions: Vec<super::fxregion::AudioRegion> = tr.fx.iter().filter(|g| g.end > c.start && g.start < c.end()).filter_map(super::fxregion::AudioRegion::new).collect();
        if !tr.cfx.is_empty() {
            let g = super::fxregion::FxRegion { id: 0, start: c.start, end: c.end(), fade_in: 0.0, fade_out: 0.0, label: "Channel".into(), fx: super::fxregion::RegionFx::Audio(tr.cfx.clone()) };
            regions.extend(super::fxregion::AudioRegion::new(&g));
        }
        Some(super::audio::Source {
            ramp: c.has_ramp().then(|| std::sync::Arc::new(c.speed_map())),
            pcm: self.audio.pcm(c.media, c.stream)?,
            start: (c.start * r).round() as i64,
            src_in: (c.in_point * r).round() as i64,
            len: (c.dur * r).round() as i64,
            track: c.track,
            fx: super::audiofx::AudioFx { gain_db: 0.0, fade_in: 0.0, fade_out: 0.0, fade_curve: 0, ..c.afx.clone() },
            st: Default::default(),
            speed: c.speed,
            reverse: c.reverse,
            keep_pitch: c.keep_pitch,
            grains: Vec::new(),
            regions,
            env: Vec::new(),
            noise: None,
        })
    }

    /// Mixer sources for previewing a media item (its enabled audio streams).
    pub fn media_sources(&self, media: u64) -> Vec<super::audio::Source> {
        let Some(m) = self.media_item(media) else { return Vec::new() };
        m.info
            .streams
            .iter()
            .filter(|s| s.kind == StreamKind::Audio && m.is_enabled(s.index))
            .filter_map(|s| {
                let pcm = self.audio.pcm(media, s.index)?;
                let len = pcm.frames() as i64;
                Some(super::audio::Source { ramp: None, speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), pcm, start: 0, src_in: 0, len, track: usize::MAX, fx: Default::default(), st: Default::default(), regions: Vec::new(), env: Vec::new(), noise: None })
            })
            .collect()
    }

    pub fn media_item(&self, id: u64) -> Option<&MediaItem> {
        self.media.iter().find(|m| m.id == id)
    }

    /// Whether `media`'s file is missing (moved, renamed or deleted): its clips
    /// are hatched red, the library crosses it out, and nothing of it plays.
    pub fn is_offline(&self, media: u64) -> bool {
        self.video.is_offline(media)
    }

    /// Marks `media` offline or back online (nothing of it decodes or plays
    /// while offline).
    pub fn set_offline(&mut self, media: u64, off: bool) {
        self.video.set_offline(media, off);
        self.audio.set_offline(media, off);
    }

    /// Find moved files: every media file that is missing is looked for in
    /// `dir` and the folders inside it (by name, the same size first) and used
    /// from there. Returns (found, still missing).
    pub fn relink_in(&mut self, dir: &std::path::Path) -> (usize, usize) {
        let missing: Vec<(u64, String, u64)> = self
            .media
            .iter()
            .filter(|m| !m.info.path.is_file())
            .filter_map(|m| Some((m.id, m.info.path.file_name()?.to_string_lossy().to_lowercase(), m.info.file_size)))
            .collect();
        if missing.is_empty() {
            return (0, 0);
        }
        // The folder's files by name (8 folders deep, 200 000 files at most).
        let mut by_name: std::collections::HashMap<String, Vec<std::path::PathBuf>> = std::collections::HashMap::new();
        let mut stack = vec![(dir.to_path_buf(), 0)];
        let mut seen = 0usize;
        while let Some((d, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                seen += 1;
                if seen > 200_000 {
                    break;
                }
                let p = e.path();
                match e.file_type() {
                    Ok(t) if t.is_dir() && depth < 8 => stack.push((p, depth + 1)),
                    Ok(t) if t.is_file() => {
                        if let Some(n) = p.file_name() {
                            by_name.entry(n.to_string_lossy().to_lowercase()).or_default().push(p);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut found = 0;
        for (id, name, size) in &missing {
            let Some(cands) = by_name.get(name) else { continue };
            let best = cands.iter().find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() == *size)).or(cands.first());
            let Some(info) = best.and_then(|p| crate::media::probe(p).ok()) else { continue };
            if let Some(m) = self.media.iter_mut().find(|m| m.id == *id) {
                let mut enabled = std::mem::take(&mut m.enabled);
                enabled.resize(info.streams.len(), false);
                m.enabled = enabled;
                m.info = info;
            }
            self.set_offline(*id, false);
            self.request_audio(*id);
            found += 1;
        }
        (found, missing.len() - found)
    }

    /// Looks again (every 2 s) whether each media file is still there.
    /// Returns true when something went offline or came back.
    pub fn refresh_offline(&mut self) -> bool {
        // Tests use made-up media paths: they would all look missing.
        if cfg!(test) {
            return false;
        }
        let now = std::time::Instant::now();
        if self.offline_checked.is_some_and(|t| now.duration_since(t).as_secs_f32() < 2.0) {
            return false;
        }
        self.offline_checked = Some(now);
        let found: Vec<(u64, bool)> = self.media.iter().map(|m| (m.id, !m.info.path.is_file())).collect();
        let mut changed = false;
        for (id, off) in found {
            if off != self.is_offline(id) {
                self.set_offline(id, off);
                changed = true;
            }
        }
        changed
    }

    pub fn select_media(&mut self, id: u64) {
        self.selected_media = Some(id);
        // In / Out belong to the file they were set on.
        if self.src_marks_of != Some(id) {
            (self.src_in, self.src_out, self.src_marks_of) = (None, None, Some(id));
        }
        let d = self.media_item(id).map(|m| m.info.duration).unwrap_or(0.0);
        if (self.source_duration - d).abs() > 1e-9 {
            self.source_duration = d;
            self.source.position = 0.0;
            self.source.playing = false;
        }
    }

    // ----- tracks ----------------------------------------------------------

    /// Drop legacy Titles video tracks (titles are a banner bar). Remap clip tracks.
    pub fn strip_titles_video_tracks(&mut self) {
        let mut i = 0;
        while i < self.tracks.len() {
            if self.tracks[i].kind == TrackKind::Video && self.tracks[i].titles {
                self.tracks.remove(i);
                let fallback = self.tracks.iter().position(|t| t.kind == TrackKind::Video).unwrap_or(0);
                for c in &mut self.clips {
                    if c.track == i {
                        c.track = fallback;
                    } else if c.track > i {
                        c.track -= 1;
                    }
                }
            } else {
                i += 1;
            }
        }
    }

    pub fn add_track(&mut self, kind: TrackKind, label: &str) -> usize {
        let n = self.tracks.iter().filter(|t| t.kind == kind && !t.titles).count() + 1;
        let color = match kind {
            TrackKind::Video => VIDEO_COLORS[(n - 1) % VIDEO_COLORS.len()],
            TrackKind::Audio => AUDIO_COLORS[(n - 1) % AUDIO_COLORS.len()],
        };
        let t = Track {
            cid: self.next_channel_id(),
            color,
            name: format!("{}{}", if kind == TrackKind::Video { "V" } else { "A" }, n),
            label: label.into(),
            kind,
            enabled: true,
            locked: false,
            solo: false,
            volume: 1.0,
            pan: 0.0,
            voice: false,
            cc: false,
            person: String::new(),
            cc_skip_quiet: true,
            follow: Follow::Auto,
            titles: false,
            adjust: false,
            levels: Vec::new(),
            ducks: Vec::new(),
            fx: Vec::new(),
            out: 1,
            cfx: Default::default(),
        };
        match kind {
            // New video tracks go on top (V1 stays the bottom-most video track).
            TrackKind::Video => {
                let at = self.tracks.iter().take_while(|t| t.kind == TrackKind::Video && t.titles).count();
                self.tracks.insert(at, t);
                for c in &mut self.clips {
                    if c.track >= at {
                        c.track += 1;
                    }
                }
                at
            }
            TrackKind::Audio => {
                self.tracks.push(t);
                self.tracks.len() - 1
            }
        }
    }

    /// Track indices of one kind in V1..Vn / A1..An order.
    pub fn tracks_of(&self, kind: TrackKind) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.tracks.len()).filter(|i| self.tracks[*i].kind == kind).collect();
        if kind == TrackKind::Video {
            v.reverse(); // display order is top-down, V1 is the lowest
        }
        v
    }

    // ----- clip editing ----------------------------------------------------

    pub fn clip(&self, id: u64) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }

    /// Place every stream of a media item at time `at`. The video stream goes
    /// to `target` (if it is a video track) or V1; audio stream N goes to the
    /// Nth audio track counting from `target` (if audio) or A1, creating
    /// tracks as needed - so each recorded audio source keeps its own track.
    ///
    /// Dropped onto a clip, the file goes to that clip's nearer edge. If
    /// anything is in the way, room is made: everything from that point on
    /// moves along by the file's length (linked clips stay together). Nothing
    /// is ever overwritten.
    /// Put a file on the timeline, through the audio track picker when it is a
    /// video with sound (and the picker is on), so its channels, voice and CC are
    /// set as it comes in. Sound files, titles and silent videos go straight on.
    /// Files asked for while the picker is open wait their turn.
    pub fn request_add(&mut self, media: u64, at: f64, target: Option<usize>) -> bool {
        if self.pending_add.is_some() {
            self.add_queue.push_back((media, at, target, self.place));
            return true;
        }
        let Some(item) = self.media_item(media).cloned() else { return false };
        let n_audio = item.info.audio().count();
        if !self.add_ask || item.info.video().is_none() || n_audio == 0 {
            return self.insert_media(media, at, target);
        }
        let plan = self.default_plan(media, target);
        self.pending_add = Some(PendingAdd { media, at, target, plan, place: self.place, editing: None, field: Default::default(), scroll: 0 });
        true
    }

    /// The next waiting file, after the picker closed.
    pub fn next_add(&mut self) {
        while self.pending_add.is_none() {
            let Some((m, at, t, place)) = self.add_queue.pop_front() else { break };
            self.place = place;
            self.request_add(m, at, t);
            self.place = Place::default();
        }
    }

    /// Default picker rows: the ticked streams onto the aimed audio tracks in order.
    pub fn default_plan(&self, media: u64, target: Option<usize>) -> AddPlan {
        let Some(item) = self.media_item(media) else { return AddPlan::default() };
        let first = match target {
            Some(t) => self.tracks_of(TrackKind::Audio).iter().position(|a| *a == t).unwrap_or(0),
            None => 0,
        };
        let audio: Vec<&crate::media::StreamInfo> = item.info.audio().collect();
        let mut rows = Vec::new();
        let mut first_ticked = true;
        for st in &audio {
            let chosen = self.add_all_audio || item.is_enabled(st.index);
            // The Voice flag on the first ticked track (the usual microphone).
            let voice = chosen && std::mem::replace(&mut first_ticked, false);
            rows.push(AddRow { stream: st.index, chosen, dest: 0, name: String::new(), voice, cc: false });
        }
        // Chosen rows first onto consecutive tracks, then the others after them.
        let order: Vec<usize> = (0..rows.len()).filter(|&i| rows[i].chosen).chain((0..rows.len()).filter(|&i| !rows[i].chosen)).collect();
        for (k, i) in order.into_iter().enumerate() {
            rows[i].dest = first + k;
        }
        AddPlan { video: item.info.video().is_some(), audio: rows }
    }

    /// The audio slots (A1 = 0) streams wanting `wants` really go to, placed
    /// at `at` for `dur`: two never share one (the later takes the next);
    /// with Ctrl (`ctrl`) each takes the first slot from its own that is free
    /// there. Slots past the last track are new tracks. The track picker shows
    /// these, so it says where things end up.
    pub fn audio_slots(&self, wants: &[usize], at: f64, dur: f64, ctrl: bool) -> Vec<usize> {
        let atr = self.tracks_of(TrackKind::Audio);
        let free = |k: usize| atr.get(k).is_none_or(|t| !self.clips.iter().any(|c| c.track == *t && c.start < at + dur - 1e-6 && c.end() > at + 1e-6));
        let mut taken: Vec<usize> = Vec::new();
        wants
            .iter()
            .map(|&w| {
                let slot = (w..).find(|k| !taken.contains(k) && (!ctrl || free(*k))).unwrap_or(w);
                taken.push(slot);
                slot
            })
            .collect()
    }

    pub fn insert_media(&mut self, media: u64, at: f64, target: Option<usize>) -> bool {
        self.insert_media_with(media, at, target, None)
    }

    /// Put a file on the timeline; `plan` says which streams go where (None:
    /// its enabled streams onto consecutive tracks).
    pub fn insert_media_with(&mut self, media: u64, at: f64, target: Option<usize>, plan: Option<&AddPlan>) -> bool {
        let Some(item) = self.media_item(media).cloned() else { return false };
        let info = &item.info;
        let full = info.duration;
        if full <= 0.0 {
            return false;
        }
        // Only a stretch of it (Insert / Overwrite from the Media Preview's In to Out).
        let (in0, dur) = match self.insert_range.take() {
            Some((a, b)) => {
                let a = a.clamp(0.0, full);
                (a, (b.min(full) - a).max(0.0))
            }
            None => (0.0, full),
        };
        if dur <= 0.0 {
            return false;
        }
        let place = self.place;
        // Alt: cut everything at the drop point first (room is made below).
        if place.split_insert {
            let t = self.snap_frame(at.max(0.0));
            self.split_all(t, None);
        }
        let before = self.snapshot(&format!("Insert {}", info.file_name()));
        let free = |e: &Editor, track: usize, a: f64, b: f64| !e.clips.iter().any(|c| c.track == track && c.start < b - 1e-6 && c.end() > a + 1e-6);
        let at0 = self.snap_frame(at.max(0.0));

        // Tracks for each stream (created first, so indices stay valid).
        let video = info.video().filter(|v| plan.map_or(item.is_enabled(v.index), |p| p.video)).map(|v| v.index);
        let media_tracks = |e: &Editor| -> Vec<usize> { e.tracks_of(TrackKind::Video).into_iter().filter(|t| !e.tracks[*t].titles).collect() };
        if video.is_some() && media_tracks(self).is_empty() {
            self.add_track(TrackKind::Video, "");
        }
        let vtrack = if video.is_some() && place.new_track {
            // Ctrl: a video track free there (bottom up), else a new one.
            match media_tracks(self).into_iter().rev().find(|t| free(self, *t, at0, at0 + dur)) {
                Some(t) => t,
                None => self.add_track(TrackKind::Video, ""),
            }
        } else {
            match target {
                Some(t) if self.tracks.get(t).is_some_and(|t| t.kind == TrackKind::Video && !t.titles) => t,
                // Titles only take titles: media aimed there gets a video track of its own.
                Some(t) if self.tracks.get(t).is_some_and(|t| t.titles) => self.add_track(TrackKind::Video, ""),
                _ => media_tracks(self).last().copied().unwrap_or(0),
            }
        };
        let first = match target {
            Some(t) => self.tracks_of(TrackKind::Audio).iter().position(|a| *a == t).unwrap_or(0),
            None => 0,
        };
        // (stream, channel name, audio slot, plan row): the name typed in the
        // picker names the channel (track) the stream goes to; the clip keeps
        // its source's own name (see clip_name).
        let mut audio: Vec<(usize, String, usize, Option<AddRow>)> = Vec::new();
        let streams: Vec<(usize, &crate::media::StreamInfo)> = info.streams.iter().filter(|s| s.kind == StreamKind::Audio).enumerate().collect();
        // A clip's name: the file's, and the stream's own name when the file has
        // several sound tracks (e.g. "2026-11-20 14-03.mkv - Microphone").
        let clip_name = |stream: usize| -> String {
            let file = info.file_name();
            match streams.iter().find(|(_, st)| st.index == stream) {
                Some((n, st)) if streams.len() > 1 => format!("{file} - {}", st.label(*n)),
                _ => file,
            }
        };
        match plan {
            Some(p) => {
                for row in p.audio.iter().filter(|r| r.chosen) {
                    let Some((n, st)) = streams.iter().find(|(_, st)| st.index == row.stream) else { continue };
                    let label = if row.name.trim().is_empty() { st.label(*n) } else { row.name.trim().to_string() };
                    audio.push((st.index, label, row.dest, Some(row.clone())));
                }
            }
            None => {
                for (k, (n, st)) in streams.iter().filter(|(_, s)| item.is_enabled(s.index)).enumerate() {
                    audio.push((st.index, st.label(*n), first + k, None));
                }
            }
        }
        // Where each really goes (no sharing; Ctrl: free there, or new tracks).
        let wants: Vec<usize> = audio.iter().map(|a| a.2).collect();
        for (a, slot) in audio.iter_mut().zip(self.audio_slots(&wants, at0, dur, place.new_track)) {
            a.2 = slot;
        }
        // Missing tracks are made (named after what goes on them).
        for (_, label, slot, _) in &audio {
            while self.tracks_of(TrackKind::Audio).len() <= *slot {
                let l = if self.tracks_of(TrackKind::Audio).len() == *slot { label.clone() } else { String::new() };
                self.add_track(TrackKind::Audio, &l);
            }
        }
        let atracks: Vec<usize> = audio.iter().map(|(_, _, slot, _)| self.tracks_of(TrackKind::Audio)[*slot]).collect();
        let mut targets: Vec<usize> = atracks.clone();
        if video.is_some() {
            targets.insert(0, vtrack);
        }
        if targets.iter().any(|t| self.tracks[*t].locked) {
            self.restore(before);
            return false;
        }

        // Only onto free-running tracks (music, ambience): heard at the moment it
        // was put on, also after closed areas.
        let mut at = at0;
        if targets.iter().all(|t| !self.follows_cuts(*t)) {
            at = targets.first().map_or(at0, |t| self.snap_frame(self.fold(*t).play(at0)));
        }
        // Onto a clip: its nearer edge (Alt already cut there; Ctrl chose free tracks).
        if !place.new_track {
            if let Some(c) = targets.iter().find_map(|t| self.clips.iter().find(|c| c.track == *t && at > c.start + 1e-6 && at < c.end() - 1e-6)) {
                at = if at - c.start < c.end() - at { c.start } else { c.end() };
            }
        }
        // Make room if anything is in the way on those tracks.
        let none = HashSet::new();
        if targets.iter().any(|t| self.conflict(*t, at, at + dur, &none).is_some()) {
            self.make_room(at, dur);
            if targets.iter().any(|t| self.conflict(*t, at, at + dur, &none).is_some()) {
                // a locked clip is in the way
                self.restore(before);
                return false;
            }
        }
        self.commit(before);

        if !self.adopted_format && self.clips.is_empty() {
            if let Some(v) = info.video() {
                if v.width > 0 && v.fps > 0.0 {
                    self.width = v.width;
                    self.height = v.height;
                    self.fps = v.fps;
                }
            }
            if let Some(a) = info.audio().next() {
                self.sample_rate = a.sample_rate;
            }
            self.adopted_format = true;
        }

        let link = self.new_id();
        let mut new_ids = Vec::new();
        let base = Clip { speed: 1.0, reverse: false, keep_pitch: false, keys: Vec::new(), social_keys: Vec::new(), hl: (0, 0, 0.0, 0), stab: None, ramp: Vec::new(),
            id: 0,
            media,
            stream: 0,
            track: 0,
            start: at,
            in_point: in0,
            dur,
            src_len: full,
            link,
            label: info.file_name(),
            kind: TrackKind::Video,
            tin: None,
            tout: None,
            afx: Default::default(),
            vfx: Default::default(),
            xf: Default::default(),
        };
        if let Some(stream) = video {
            let id = self.new_id();
            self.clips.push(Clip { id, stream, track: vtrack, ..base.clone() });
            new_ids.push(id);
        }
        for ((stream, label, _, row), track) in audio.into_iter().zip(atracks) {
            // A new or empty track takes the stream's name (and the picker's flags);
            // a track that already has clips keeps its own.
            let empty = !self.clips.iter().any(|c| c.track == track);
            if empty || self.tracks[track].label.is_empty() {
                self.tracks[track].label = label.clone();
                if let Some(r) = &row {
                    self.tracks[track].voice = r.voice;
                    self.tracks[track].cc = r.cc;
                }
            }
            if let Some(m) = self.media.iter_mut().find(|m| m.id == media) {
                if let Some(e) = m.enabled.get_mut(stream) {
                    if !*e {
                        *e = true;
                    }
                }
            }
            let id = self.new_id();
            self.clips.push(Clip { id, stream, track, label: clip_name(stream), kind: TrackKind::Audio, ..base.clone() });
            new_ids.push(id);
        }
        self.selected = new_ids;
        self.update_duration();
        self.request_audio(media);
        true
    }

    /// Put one stream of a file on the timeline (from an opened "File:" entry):
    /// video onto the aimed / first video track, audio onto the aimed audio track.
    pub fn add_stream(&mut self, media: u64, stream: usize, at: f64, target: Option<usize>) -> bool {
        let Some(item) = self.media_item(media).cloned() else { return false };
        let Some(st) = item.info.streams.get(stream) else { return false };
        let plan = if st.kind == StreamKind::Video {
            AddPlan { video: true, audio: Vec::new() }
        } else {
            let slot = match target {
                Some(t) => self.tracks_of(TrackKind::Audio).iter().position(|a| *a == t).unwrap_or(0),
                None => 0,
            };
            AddPlan { video: false, audio: vec![AddRow { stream, chosen: true, dest: slot, name: String::new(), voice: false, cc: false }] }
        };
        let vt = if st.kind == StreamKind::Video { target } else { None };
        self.insert_media_with(media, at, vt.or(target), Some(&plan))
    }

    /// Is this track cut with the media (7 levels of "Same as" at most)?
    pub fn follows_cuts(&self, track: usize) -> bool {
        let mut t = track;
        for _ in 0..=self.tracks.len() {
            let Some(tr) = self.tracks.get(t) else { return true };
            match &tr.follow {
                Follow::Cuts => return true,
                Follow::Never => return false,
                Follow::Track(name) => match self.tracks.iter().position(|o| o.kind == tr.kind && (o.name == *name || o.label == *name)) {
                    Some(n) if n != t => t = n,
                    _ => return self.auto_cuts(t),
                },
                Follow::Auto => return self.auto_cuts(t),
            }
        }
        true
    }

    /// A track on Auto: cut when it is video, a voice track, or holds audio linked to video.
    pub fn auto_cuts(&self, track: usize) -> bool {
        let Some(tr) = self.tracks.get(track) else { return true };
        if tr.kind == TrackKind::Video || tr.voice {
            return true;
        }
        let video_links: HashSet<u64> = self.clips.iter().filter(|c| c.kind == TrackKind::Video).map(|c| c.link).collect();
        self.clips.iter().any(|c| c.track == track && video_links.contains(&c.link))
    }

    /// Remove a track and its clips (at least one track of each kind stays).
    pub fn delete_track(&mut self, track: usize) -> bool {
        let Some(kind) = self.tracks.get(track).map(|t| t.kind) else { return false };
        if self.tracks_of(kind).len() <= 1 {
            return false;
        }
        self.begin_edit(&format!("Delete channel {}", self.tracks[track].name));
        // Captions spoken on this track go with it (unless another speech
        // track holds that moment too).
        let speech = self.speech_tracks();
        let is_speech = |t: usize| self.tracks[t].kind == TrackKind::Audio && (speech.is_empty() || speech.contains(&t));
        if is_speech(track) {
            let on = |c: &Clip, t: f64| t >= c.start && t < c.end();
            let gone: Vec<&Clip> = self.clips.iter().filter(|c| c.track == track).collect();
            let kept: Vec<&Clip> = self.clips.iter().filter(|c| c.track != track && c.kind == TrackKind::Audio && is_speech(c.track)).collect();
            let drop: Vec<bool> = self
                .captions
                .iter()
                .map(|cap| {
                    let mid = (cap.start + cap.end) / 2.0;
                    gone.iter().any(|c| on(c, mid)) && !kept.iter().any(|c| on(c, mid))
                })
                .collect();
            let mut it = drop.into_iter();
            self.captions.retain(|_| !it.next().unwrap_or(false));
        }
        self.clips.retain(|c| c.track != track);
        for c in self.clips.iter_mut() {
            if c.track > track {
                c.track -= 1;
            }
        }
        let gone = self.tracks.remove(track).cid;
        // Its lines that stay keep their name; the number may be given out again.
        for c in &mut self.captions {
            if c.heard == gone {
                c.heard = 0;
            }
            if c.chan == gone {
                c.chan = 0;
            }
        }
        // Names follow the order again: V1.., A1..
        let mut nv = 0;
        let mut na = 0;
        let nvid = self.tracks_of(TrackKind::Video).len();
        for t in self.tracks.iter_mut() {
            match t.kind {
                TrackKind::Video => {
                    t.name = format!("V{}", nvid - nv);
                    nv += 1;
                }
                TrackKind::Audio => {
                    na += 1;
                    t.name = format!("A{na}");
                }
            }
        }
        self.selected.retain(|id| self.clips.iter().any(|c| c.id == *id));
        self.update_duration();
        true
    }

    /// Everything (unlocked, whole linked groups) starting at or after `at`
    /// moves later by `d`; so does everything marked from there on (areas,
    /// markers, captions, titles, highlights, In / Out, and on unlocked tracks
    /// level points, volume zones and placed effects).
    fn make_room(&mut self, at: f64, d: f64) {
        let mut group_start: std::collections::HashMap<u64, f64> = std::collections::HashMap::new();
        let mut locked: HashSet<u64> = HashSet::new();
        for c in &self.clips {
            let e = group_start.entry(c.link).or_insert(c.start);
            *e = e.min(c.start);
            if self.tracks[c.track].locked {
                locked.insert(c.link);
            }
        }
        for c in self.clips.iter_mut() {
            if group_start[&c.link] >= at - 1e-6 && !locked.contains(&c.link) {
                c.start += d;
            }
        }
        let mv = |t: f64| if t >= at - 1e-6 { t + d } else { t };
        for m in self.markers.iter_mut() {
            m.t = mv(m.t);
        }
        for m in [&mut self.mark_in, &mut self.mark_out].into_iter().flatten() {
            *m = mv(*m);
        }
        for c in &mut self.captions {
            if c.start >= at - 1e-6 {
                (c.start, c.end) = (c.start + d, c.end + d);
            }
        }
        for t in &mut self.titles {
            if t.start >= at - 1e-6 {
                (t.start, t.end) = (t.start + d, t.end + d);
            }
        }
        for h in &mut self.highlights {
            if h.start >= at - 1e-6 {
                (h.start, h.end) = (h.start + d, h.end + d);
            }
        }
        for q in &mut self.areas {
            if q.start >= at - 1e-6 {
                (q.start, q.end) = (q.start + d, q.end + d);
            }
        }
        for t in self.tracks.iter_mut().filter(|t| !t.locked) {
            for p in &mut t.levels {
                p.0 = mv(p.0);
            }
            for du in t.ducks.iter_mut().filter(|du| du.start >= at - 1e-6) {
                (du.start, du.end) = (du.start + d, du.end + d);
            }
            for g in t.fx.iter_mut().filter(|g| g.start >= at - 1e-6) {
                (g.start, g.end) = (g.start + d, g.end + d);
            }
        }
    }

    /// Linked group of a clip (itself when unlinked).
    pub fn group_of(&self, id: u64) -> Vec<u64> {
        match self.clip(id) {
            Some(c) => self.clips.iter().filter(|o| o.link == c.link).map(|o| o.id).collect(),
            None => Vec::new(),
        }
    }

    pub fn delete_selected(&mut self) -> usize {
        let sel = self.selected.clone();
        self.delete_clips(&sel)
    }

    /// The timeline's optional lanes, in `LANES` order: captions, areas,
    /// highlights, socials (shown or not).
    pub fn lanes(&self) -> [bool; 4] {
        [self.cap_timeline, self.area_timeline, self.hl_timeline, self.shot_timeline]
    }

    /// Shows or hides optional lane `i` (`LANES` order).
    pub fn set_lane(&mut self, i: usize, on: bool) {
        match i {
            0 => self.cap_timeline = on,
            1 => self.area_timeline = on,
            2 => self.hl_timeline = on,
            _ => self.shot_timeline = on,
        }
    }

    /// Moves keyframe `(clip, social, from)` (its source time) to timeline
    /// time `to` (kept on the clip, on a frame), or with `copy` puts a copy of
    /// it there and leaves it. A key already at that frame is replaced. The
    /// key's new source time, or None (no such key / clip).
    pub fn move_key(&mut self, clip: u64, social: bool, from: f64, to: f64, copy: bool) -> Option<f64> {
        let half = 0.5 / self.fps.max(1.0);
        let t = self.snap_frame(to);
        let c = self.clips.iter_mut().find(|c| c.id == clip)?;
        let t = t.clamp(c.start, c.end());
        let dst = c.src_at(t);
        let keys = if social { &mut c.social_keys } else { &mut c.keys };
        let i = keys.iter().position(|k| (k.src - from).abs() <= half)?;
        if (dst - keys[i].src).abs() <= half {
            return Some(keys[i].src); // the same frame: nothing changes
        }
        let mut k = keys[i].clone();
        k.src = dst;
        if !copy {
            keys.remove(i);
        }
        keys.retain(|o| (o.src - dst).abs() > half);
        keys.push(k);
        keys.sort_by(|a, b| a.src.total_cmp(&b.src));
        Some(dst)
    }

    /// Whether keyframe `(clip, social, src)` is in the Area-tool selection.
    pub fn key_is_selected(&self, clip: u64, social: bool, src: f64) -> bool {
        let half = 0.5 / self.fps.max(1.0);
        self.key_sel.iter().any(|&(c, s, t)| c == clip && s == social && (t - src).abs() <= half)
    }

    /// Keyframes whose timeline time falls in `[a, b]` (inclusive), normal and social.
    pub fn keys_in_span(&self, a: f64, b: f64) -> Vec<(u64, bool, f64)> {
        let (lo, hi) = (a.min(b), a.max(b));
        let mut out = Vec::new();
        for c in &self.clips {
            if c.kind != TrackKind::Video || self.is_locked(c) {
                continue;
            }
            for k in &c.keys {
                let t = c.t_at(k.src);
                if t >= lo - 1e-9 && t <= hi + 1e-9 {
                    out.push((c.id, false, k.src));
                }
            }
            for k in &c.social_keys {
                let t = c.t_at(k.src);
                if t >= lo - 1e-9 && t <= hi + 1e-9 {
                    out.push((c.id, true, k.src));
                }
            }
        }
        out
    }

    /// Replace or (with `add`) extend the keyframe selection.
    pub fn select_keys(&mut self, keys: Vec<(u64, bool, f64)>, add: bool) {
        if !add {
            self.key_sel = keys;
            return;
        }
        for k in keys {
            if !self.key_is_selected(k.0, k.1, k.2) {
                self.key_sel.push(k);
            }
        }
    }

    /// Remove one keyframe by clip / social / source time. Undoable. Returns true if removed.
    pub fn remove_key_at(&mut self, clip: u64, social: bool, src: f64) -> bool {
        let half = 0.5 / self.fps.max(1.0);
        let Some(ci) = self.clips.iter().position(|c| c.id == clip) else { return false };
        let c = self.clips[ci].clone();
        let keys = if social { &c.social_keys } else { &c.keys };
        let Some(i) = keys.iter().position(|k| (k.src - src).abs() <= half) else { return false };
        self.record_edit(if social { "Remove social keyframe" } else { "Remove keyframe" });
        if social {
            self.clips[ci].social_keys.remove(i);
        } else {
            let now = c.t_at(c.keys[i].src);
            let (nx, nf) = (super::compose::keyed(&c, now), super::compose::keyed_fx(&c, now));
            self.clips[ci].keys.remove(i);
            if self.clips[ci].keys.is_empty() {
                self.clips[ci].xf = nx;
                self.clips[ci].vfx = nf;
            }
        }
        self.key_sel.retain(|&(id, s, t)| !(id == clip && s == social && (t - src).abs() <= half));
        true
    }

    /// Delete every keyframe in `key_sel`. Undoable. Returns how many were removed.
    pub fn delete_selected_keys(&mut self) -> usize {
        if self.key_sel.is_empty() {
            return 0;
        }
        let sel = std::mem::take(&mut self.key_sel);
        self.record_edit("Delete keyframes");
        let half = 0.5 / self.fps.max(1.0);
        let mut n = 0;
        let mut by_clip: std::collections::BTreeMap<u64, Vec<(bool, f64)>> = std::collections::BTreeMap::new();
        for (id, social, src) in sel {
            by_clip.entry(id).or_default().push((social, src));
        }
        for (id, keys) in by_clip {
            let Some(ci) = self.clips.iter().position(|c| c.id == id) else { continue };
            let before = self.clips[ci].clone();
            for &(_, src) in keys.iter().filter(|(s, _)| *s) {
                if let Some(i) = self.clips[ci].social_keys.iter().position(|k| (k.src - src).abs() <= half) {
                    self.clips[ci].social_keys.remove(i);
                    n += 1;
                }
            }
            let drop_n: Vec<f64> = keys.iter().filter(|(s, _)| !*s).map(|(_, t)| *t).collect();
            if drop_n.is_empty() {
                continue;
            }
            let before_len = self.clips[ci].keys.len();
            self.clips[ci].keys.retain(|k| !drop_n.iter().any(|t| (k.src - t).abs() <= half));
            let removed = before_len - self.clips[ci].keys.len();
            n += removed;
            if removed > 0 && self.clips[ci].keys.is_empty() && !before.keys.is_empty() {
                let now = before.t_at(before.keys[0].src);
                let (nx, nf) = (super::compose::keyed(&before, now), super::compose::keyed_fx(&before, now));
                self.clips[ci].xf = nx;
                self.clips[ci].vfx = nf;
            }
        }
        n
    }

    /// The Razor tool's cut: `split_at`, plus the Razor's auto transition when that is on.
    pub fn razor_at(&mut self, clip: u64, t: f64) -> bool {
        if !self.split_at(clip, t) {
            return false;
        }
        let t = self.snap_frame(t);
        self.auto_at(crate::app::transitions::src::RAZOR, &[t]);
        true
    }

    /// Split the clip group under `clip` at time `t`.
    pub fn split_at(&mut self, clip: u64, t: f64) -> bool {
        // (`t` is a timeline moment: a free-running track's clips are cut where they are heard then.)
        let folds = self.folds();
        let time = |e: &Editor, track: usize| e.snap_frame(folds.get(track).map_or(t, |f| f.play(t)));
        let group = self.group_of(clip);
        let targets: Vec<u64> = group
            .into_iter()
            .filter(|id| {
                self.clip(*id)
                    .map(|c| {
                        let t = time(self, c.track);
                        t > c.start + 1e-6 && t < c.end() - 1e-6 && !self.tracks[c.track].locked
                    })
                    .unwrap_or(false)
            })
            .collect();
        if targets.is_empty() {
            return false;
        }
        self.begin_edit("Split");
        // (Inside a compound clip the pieces stay in it: they keep its link.)
        let in_compound = self.compound_of(clip).is_some();
        let new_link = if in_compound { self.clip(clip).map_or(0, |c| c.link) } else { self.new_id() };
        let mut new_clips = Vec::new();
        let mut subject_pairs = Vec::new();
        let mut social_pairs: Vec<(u64, u64, Vec<super::compose::XfKey>)> = Vec::new();
        for id in targets {
            let nid = self.new_id();
            let Some(t) = self.clip(id).map(|c| time(self, c.track)) else { continue };
            if let Some(c) = self.clips.iter_mut().find(|c| c.id == id) {
                // S6: remember the full blue list before the cut (clone would
                // also copy it; we re-apply so a later orange-key trim cannot
                // silently time-filter social keys on either piece).
                let social_whole = c.social_keys.clone();
                let mut r = c.clone();
                r.id = nid;
                r.link = new_link;
                r.in_point = c.piece_in(t, c.end());
                r.dur = c.end() - t;
                r.start = t;
                // The pieces keep only their own ends' transitions: the cut itself has none.
                r.tin = None;
                c.in_point = c.piece_in(c.start, t);
                c.dur = t - c.start;
                c.tout = None;
                subject_pairs.push((id, nid));
                if !social_whole.is_empty() {
                    social_pairs.push((id, nid, social_whole));
                }
                new_clips.push(r);
            }
        }
        self.clips.extend(new_clips);
        // Tracked subjects stay with the clip id: the right piece gets its own copies.
        for (left, right) in subject_pairs {
            self.carry_subjects_across_split(left, right);
        }
        for (left, right, whole) in social_pairs {
            self.keep_social_keys_whole_across_split(left, right, &whole);
        }
        true
    }

    pub fn select_all(&mut self) {
        self.selected = self.clips.iter().map(|c| c.id).collect();
    }

    // ----- timeline drags -------------------------------------------------

    /// Start a drag on the timeline. `orig` = the clips it edits (locked
    /// ones are left out).
    pub fn begin_drag(&mut self, kind: DragKind, orig: Vec<Clip>, start: (i32, i32), start_track: Option<usize>, button: usize) {
        let orig: Vec<Clip> = orig.into_iter().filter(|c| !self.is_locked(c)).collect();
        let label = match &kind {
            DragKind::Move { .. } => "Move clips",
            DragKind::Trim(_) => "Trim",
            DragKind::Ripple(_) => "Ripple trim",
            DragKind::Roll { .. } => "Roll edit",
            DragKind::Slip => "Slip",
            DragKind::Slide { .. } => "Slide",
            DragKind::Box { .. } => "Select",
        };
        let before = self.snapshot(label);
        let all = self.clips.clone();
        self.drag = Some(EditDrag { kind, start, start_track, button, orig, all, moved: false, before, last_ok: None, added_at: None });
    }

    /// Apply the drag for a pointer `dt` seconds and `dtrack` tracks from
    /// where it started. Returns the time change actually applied.
    pub fn update_drag(&mut self, dt: f64, dtrack: i64, snap_tol: f64) -> f64 {
        let Some(d) = self.drag.clone() else { return 0.0 };
        let dt = self.snap_frame(dt);
        let applied = match &d.kind {
            DragKind::Move { kind } => {
                // Placed afresh each time from the timeline as it was at the
                // press (snapping to it too), the way a dropped file is.
                self.restore(d.before.clone());
                let min_start = d.orig.iter().map(|c| c.start).fold(f64::MAX, f64::min);
                let dt = self.snap_frame(self.snap_move(&d.orig, dt, snap_tol).max(-min_start));
                let placed = if self.move_place(&d, dt, *kind, dtrack) {
                    if let Some(dr) = self.drag.as_mut() {
                        dr.last_ok = Some((dt, dtrack));
                    }
                    Some(dt)
                } else {
                    // Nowhere to go there: where it last could go.
                    self.restore(d.before.clone());
                    match d.last_ok {
                        Some((ldt, ltr)) if self.move_place(&d, ldt, *kind, ltr) => Some(ldt),
                        _ => {
                            self.restore(d.before.clone());
                            None
                        }
                    }
                };
                // Titles, partial placed effects and the other marks follow the
                // clips live while they are dragged (same re-pin as on drop).
                if placed.is_some() {
                    self.follow_clips(&d.before.clips);
                }
                placed.unwrap_or(0.0)
            }
            DragKind::Trim(edge) => {
                let at = if *edge == Edge::Left {
                    d.orig.iter().map(|c| c.start).fold(f64::MAX, f64::min)
                } else {
                    d.orig.iter().map(|c| c.end()).fold(0.0, f64::max)
                };
                let skip: HashSet<u64> = d.orig.iter().map(|c| c.id).collect();
                let f = d.orig.first().map(|c| self.fold(c.track)).unwrap_or_default();
                let seen = if *edge == Edge::Left { f.edit(at + dt) } else { f.edit_end(at + dt) };
                let dt = f.play(self.snap_point(seen, &skip, snap_tol)) - at;
                self.apply_trim(&d.orig, *edge, self.snap_frame(dt))
            }
            DragKind::Ripple(edge) => self.apply_ripple_trim(&d.all, &d.orig, *edge, dt),
            DragKind::Roll { left, right } => self.apply_roll(left, right, dt),
            DragKind::Slip => self.apply_slip(&d.orig, dt),
            DragKind::Slide { left, right } => self.apply_slide(left, &d.orig, right, dt),
            DragKind::Box { .. } => 0.0,
        };
        if let Some(dr) = self.drag.as_mut() {
            dr.moved = true;
        }
        applied
    }

    /// Moved clips put back into the timeline (as it was at the press, the
    /// dragged clips taken out) `dt` later and, those of `kind`, `dtrack`
    /// tracks over, the way a dropped file is placed (`self.place`, the keys
    /// held): onto the Titles track they go to a new video track instead;
    /// with Ctrl (`new_track`) a track that is busy there is swapped for a
    /// free one of its kind, else a new one; with Alt (`split_insert`)
    /// everything is cut at the drop point and room is made; otherwise, where
    /// they would overlap, they go in at the nearer edge of the clip under
    /// them and what follows moves later. Where they came from closes up
    /// first (what followed moves back into the space). False (state left to the caller to
    /// put back) where that can't be done (a locked track, still overlapping).
    fn move_place(&mut self, d: &EditDrag, dt: f64, kind: TrackKind, dtrack: i64) -> bool {
        if let Some(dr) = self.drag.as_mut() {
            dr.added_at = None;
        }
        let moving: HashSet<u64> = d.orig.iter().map(|c| c.id).collect();
        let order: std::collections::HashMap<u64, usize> = d.all.iter().enumerate().map(|(i, c)| (c.id, i)).collect();
        let mut placed: Vec<Clip> = Vec::with_capacity(d.orig.len());
        for c in &d.orig {
            let mut n = c.clone();
            n.start = c.start + dt;
            if c.kind == kind && dtrack != 0 {
                let t = c.track as i64 + dtrack;
                if t < 0 || t >= self.tracks.len() as i64 || self.tracks[t as usize].kind != c.kind {
                    return false;
                }
                n.track = t as usize;
            }
            if n.start < -1e-6 {
                return false;
            }
            n.start = n.start.max(0.0);
            placed.push(n);
        }
        self.clips.retain(|c| !moving.contains(&c.id));
        // What followed the moved clips closes up behind them (as a ripple
        // delete), so a small move doesn't push its neighbours along.
        // Clips only: marks (titles, partial placed effects, …) stay at their
        // press places and are re-pinned by `follow_clips` — closing the gap
        // must not delete what sat on the vacated span (that is for real deletes).
        let spans: Vec<(f64, f64)> = d.orig.iter().map(|c| (c.start, c.end())).collect();
        self.close_spans_clips(spans);
        // A new video track inserted at `at`: the placed clips' tracks follow.
        let shift_for = |placed: &mut Vec<Clip>, at: usize| {
            for n in placed.iter_mut() {
                if n.track >= at {
                    n.track += 1;
                }
            }
        };
        // The Titles track takes titles only: media aimed there gets a track of its own.
        if placed.iter().any(|n| self.tracks[n.track].titles) {
            let titled: Vec<bool> = placed.iter().map(|n| self.tracks[n.track].titles).collect();
            let at = self.add_track(TrackKind::Video, "");
            if let Some(dr) = self.drag.as_mut() {
                dr.added_at = Some(at);
            }
            shift_for(&mut placed, at);
            for (n, t) in placed.iter_mut().zip(titled) {
                if t {
                    n.track = at;
                }
            }
        }
        let none = HashSet::new();
        let busy = |e: &Editor, placed: &[Clip], track: usize| placed.iter().filter(|n| n.track == track).any(|n| e.conflict(track, n.start, n.end(), &none).is_some());
        let (a, b) = placed.iter().fold((f64::MAX, 0f64), |(a, b), n| (a.min(n.start), b.max(n.end())));
        if self.place.new_track {
            // Ctrl: each busy target track swapped for a free one, or a new one
            // (clips that aim at one track stay together).
            let grp: Vec<usize> = placed.iter().map(|n| n.track).collect();
            let mut keys = grp.clone();
            keys.sort_unstable();
            keys.dedup();
            let mut taken: Vec<usize> = Vec::new();
            for key in keys {
                let idx: Vec<usize> = (0..placed.len()).filter(|&i| grp[i] == key).collect();
                let fits = |e: &Editor, placed: &[Clip], o: usize| idx.iter().all(|&i| e.conflict(o, placed[i].start, placed[i].end(), &none).is_none());
                // Where the other moved clips are going isn't free.
                let aimed = |placed: &[Clip], o: usize| placed.iter().enumerate().any(|(i, n)| n.track == o && !idx.contains(&i));
                let t = placed[idx[0]].track;
                if fits(self, &placed, t) && !self.tracks[t].locked {
                    taken.push(t);
                    continue;
                }
                let k = self.tracks[t].kind;
                let free = self.tracks_of(k).into_iter().find(|&o| !self.tracks[o].titles && !self.tracks[o].locked && !taken.contains(&o) && !aimed(&placed, o) && fits(self, &placed, o));
                let to = match free {
                    Some(o) => o,
                    None => {
                        let at = self.add_track(k, "");
                        if k == TrackKind::Video {
                            if let Some(dr) = self.drag.as_mut() {
                                dr.added_at = Some(at);
                            }
                            shift_for(&mut placed, at);
                            for x in taken.iter_mut().filter(|x| **x >= at) {
                                *x += 1;
                            }
                        }
                        at
                    }
                };
                for &i in &idx {
                    placed[i].track = to;
                }
                taken.push(to);
            }
        } else if self.place.split_insert {
            // Alt: cut at the drop point and make room there.
            let at = self.snap_frame(a);
            self.split_all_inner(at, None, false);
            if placed.iter().any(|n| busy(self, std::slice::from_ref(n), n.track)) {
                self.make_room(at, b - a);
            }
        } else if placed.iter().any(|n| busy(self, std::slice::from_ref(n), n.track)) {
            // In between: at the nearer edge of the clip under the drop, the rest later.
            let under = placed.iter().find_map(|n| self.clips.iter().find(|c| c.track == n.track && a > c.start + 1e-6 && a < c.end() - 1e-6)).map(|c| (c.start, c.end()));
            let at = match under {
                Some((s, e)) => {
                    if a - s < e - a {
                        s
                    } else {
                        e
                    }
                }
                None => a,
            };
            for n in placed.iter_mut() {
                n.start += at - a;
            }
            self.make_room(at, b - a);
        }
        let on_each_other = placed.iter().enumerate().any(|(i, a)| placed[i + 1..].iter().any(|b| a.track == b.track && a.start < b.end() - 1e-6 && b.start < a.end() - 1e-6));
        if on_each_other {
            return false;
        }
        if placed.iter().any(|n| self.tracks[n.track].locked || n.start < -1e-6 || self.conflict(n.track, n.start, n.end(), &none).is_some()) {
            return false;
        }
        self.clips.extend(placed);
        // (The clips' order as before: an undo step only for a real change.)
        self.clips.sort_by_key(|c| order.get(&c.id).copied().unwrap_or(usize::MAX));
        true
    }

    /// Finish the drag; returns the history label if it changed anything.
    pub fn end_drag(&mut self) -> Option<String> {
        let d = self.drag.take()?;
        self.place = Place::default();
        if matches!(d.kind, DragKind::Box { .. }) || !d.moved {
            return None;
        }
        let changed = self.clips.len() != d.before.clips.len()
            || self.clips.iter().zip(&d.before.clips).any(|(a, b)| a.id != b.id || a.start != b.start || a.dur != b.dur || a.in_point != b.in_point || a.track != b.track);
        if !changed {
            return None;
        }
        let label = d.before.label.clone();
        // Captions, titles, partial effects and the rest follow their media
        // (moved, trimmed, slipped...). Reset marks to the press first so a
        // live Move preview that already called `follow_clips` is not applied
        // twice, and so a new video track from the drop keeps the right fx.
        let old = d.before.clips.clone();
        self.reset_marks_for_follow(&d.before, d.added_at);
        self.commit(d.before);
        self.follow_clips(&old);
        self.update_duration();
        Some(label)
    }

    /// Put timeline marks back as they were in `before` (accounting for a
    /// video track inserted at `added_at` during a move), so `follow_clips`
    /// can re-pin them from a known placement.
    fn reset_marks_for_follow(&mut self, before: &Snapshot, added_at: Option<usize>) {
        self.titles = before.titles.clone();
        self.captions = before.captions.clone();
        self.markers = before.markers.clone();
        (self.mark_in, self.mark_out) = before.marks;
        self.areas = before.areas.clone();
        self.invalid = before.invalid.clone();
        self.words = Arc::clone(&before.words);
        self.beats = before.beats.clone();
        self.highlights = before.highlights.clone();
        self.shots = before.shots.clone();
        let cur = |bi: usize| match added_at {
            Some(at) if bi >= at => bi + 1,
            _ => bi,
        };
        for t in &mut self.tracks {
            t.fx.clear();
            t.ducks.clear();
            t.levels.clear();
        }
        for (bi, bt) in before.tracks.iter().enumerate() {
            if let Some(t) = self.tracks.get_mut(cur(bi)) {
                t.fx = bt.fx.clone();
                t.ducks = bt.ducks.clone();
                t.levels = bt.levels.clone();
            }
        }
    }

    /// Cancel the drag (Escape): everything goes back.
    pub fn cancel_drag(&mut self) {
        if let Some(d) = self.drag.take() {
            if !matches!(d.kind, DragKind::Box { .. }) {
                self.restore(d.before);
            }
        }
    }

}

/// HH:MM:SS:FF
pub fn timecode(t: f64, fps: f64) -> String {
    let fps_i = fps.round().max(1.0) as u64;
    let total_frames = (t.max(0.0) * fps).round() as u64;
    let f = total_frames % fps_i;
    let secs = total_frames / fps_i;
    format!("{:02}:{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60, f)
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use crate::media::{Container, MediaInfo, StreamInfo};

    pub fn fake_media(audio: usize, dur: f64) -> MediaInfo {
        let mut streams = vec![{
            let mut s = StreamInfo::new(0, 1, StreamKind::Video);
            s.width = 1920;
            s.height = 1080;
            s.fps = 60.0;
            s
        }];
        for i in 0..audio {
            let mut s = StreamInfo::new(i + 1, i as u64 + 2, StreamKind::Audio);
            s.name = format!("Src {i}");
            s.sample_rate = 48000;
            streams.push(s);
        }
        MediaInfo {
            path: format!("clip{audio}.mkv").into(),
            container: Container::Matroska,
            file_size: 0,
            duration: dur,
            title: String::new(),
            streams,
        }
    }

    /// Adds a fake file (unique path) with every stream enabled.
    pub fn add(e: &mut Editor, audio: usize, dur: f64) -> u64 {
        let mut i = fake_media(audio, dur);
        i.path = format!("clip{}-{}.mkv", e.media.len(), audio).into();
        let en = vec![true; i.streams.len()];
        e.add_media(i, en)
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;

    /// Three-point editing: the Media Preview's In to Out goes in at the
    /// playhead (Insert pushes what follows along; Overwrite takes its place),
    /// one undo step each.
    #[test]
    fn insert_and_overwrite_place_the_media_previews_in_to_out() {
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        let b = add(&mut e, 1, 30.0);
        e.insert_media(a, 0.0, None);
        e.fps = 60.0;
        e.select_media(b);
        (e.src_in, e.src_out) = (Some(12.0), Some(14.0));
        assert_eq!(e.src_range(), Some((b, 12.0, 14.0)));
        // Picking another file forgets the marks; back to it, none.
        e.select_media(a);
        e.select_media(b);
        assert_eq!(e.src_range(), Some((b, 0.0, 30.0)));
        (e.src_in, e.src_out) = (Some(12.0), Some(14.0));
        let undo_before = e.undo.len();
        assert!(e.place_range(b, 12.0, 14.0, 4.0, false));
        assert_eq!(e.undo.len(), undo_before + 1, "one undo step");
        let new: Vec<&Clip> = e.clips.iter().filter(|c| c.media == b).collect();
        assert_eq!(new.len(), 2, "video and its sound");
        assert!(new.iter().all(|c| (c.start - 4.0).abs() < 1e-6 && (c.in_point - 12.0).abs() < 1e-6 && (c.dur - 2.0).abs() < 1e-6 && (c.src_len - 30.0).abs() < 1e-6), "{new:?}");
        // The rest of the first file moved along: it ends 2 s later.
        let end_a = e.clips.iter().filter(|c| c.media == a).map(|c| c.end()).fold(0.0, f64::max);
        assert!((end_a - 12.0).abs() < 1e-6, "{end_a}");
        e.undo();
        assert!(e.clips.iter().all(|c| c.media == a) && (e.program_duration() - 10.0).abs() < 1e-6);
        // Overwrite: same length after, the stretch replaced.
        assert!(e.place_range(b, 12.0, 14.0, 4.0, true));
        let end_a = e.clips.iter().filter(|c| c.media == a).map(|c| c.end()).fold(0.0, f64::max);
        assert!((end_a - 10.0).abs() < 1e-6, "{end_a}");
        assert!(!e.clips.iter().any(|c| c.media == a && c.start < 6.0 - 1e-6 && c.end() > 4.0 + 1e-6), "nothing of the first file left under it");
    }

    #[test]
    fn shuttle_plays_backwards_and_faster() {
        let mut e = Editor::default();
        let m = add(&mut e, 1, 10.0);
        e.insert_media(m, 0.0, None);
        let d = e.program_duration();
        e.program.position = 5.0;
        // J: backwards at 1x, again 2x; the sound doesn't play meanwhile.
        Editor::shuttle(&mut e.program, -1.0, d);
        assert_eq!((e.program.playing, e.program.rate), (true, -1.0));
        let msg = Editor::shuttle(&mut e.program, -1.0, d);
        assert!(msg.contains("backwards 2x"), "{msg}");
        let run = |e: &mut Editor, ms: u64| {
            e.last_tick = Some(Instant::now() - std::time::Duration::from_millis(ms));
            e.tick(None);
        };
        run(&mut e, 200);
        assert!((e.program.position - 4.6).abs() < 0.05, "2x back for 0.2 s: {}", e.program.position);
        // Faster up to 8x, then L turns round to 1x forwards.
        for _ in 0..4 {
            Editor::shuttle(&mut e.program, -1.0, d);
        }
        assert_eq!(e.program.rate, -8.0);
        Editor::shuttle(&mut e.program, 1.0, d);
        assert_eq!(e.program.rate, 1.0);
        Editor::shuttle(&mut e.program, 1.0, d);
        assert_eq!(e.program.rate, 2.0);
        // Space / K: back to normal speed.
        Editor::toggle_play(&mut e.program, d);
        assert_eq!((e.program.playing, e.program.rate), (false, 1.0));
        // Backwards stops at the start.
        e.program.position = 0.1;
        Editor::shuttle(&mut e.program, -1.0, d);
        Editor::shuttle(&mut e.program, -1.0, d);
        run(&mut e, 200);
        assert_eq!((e.program.position, e.program.playing, e.program.rate), (0.0, false, 1.0));
        assert_eq!(Editor::shuttle(&mut e.program, -1.0, d), "At the start");
    }

    /// Drops: never onto Titles; Ctrl = a free / new track, nothing moves;
    /// Ctrl with A1 and A2 busy where the file goes: it lands on A3 and A4,
    /// and the picker is told so (the same `audio_slots`).
    /// Every video with sound asks (channels, voice, CC); sound files and
    /// silent videos go straight on, and so does everything with asking off.
    #[test]
    fn videos_with_sound_always_ask() {
        let mut e = Editor::default();
        let one = add(&mut e, 1, 5.0);
        assert!(e.request_add(one, 0.0, None));
        assert!(e.pending_add.is_some() && e.clips.is_empty(), "one audio track: asked");
        e.pending_add = None;
        let silent = add(&mut e, 0, 5.0);
        e.request_add(silent, 0.0, None);
        assert!(e.pending_add.is_none() && e.clips.len() == 1, "no sound: straight on");
        let mut song = fake_media(0, 5.0);
        song.streams = vec![{
            let mut s = crate::media::StreamInfo::new(0, 1, StreamKind::Audio);
            s.sample_rate = 48000;
            s
        }];
        song.path = "song.mp3".into();
        let song = e.add_media(song, vec![true]);
        e.request_add(song, 10.0, None);
        assert!(e.pending_add.is_none() && e.clips.len() == 2, "sound file: straight on ({} clips, asked {})", e.clips.len(), e.pending_add.is_some());
        e.add_ask = false;
        e.request_add(one, 20.0, None);
        assert!(e.pending_add.is_none() && e.clips.len() == 4, "asking off: straight on");
    }

    #[test]
    fn ctrl_drop_lands_on_the_free_tracks_the_picker_shows() {
        let mut e = Editor::default();
        let a = super::tests_support::add(&mut e, 2, 10.0);
        let b = super::tests_support::add(&mut e, 2, 4.0);
        assert!(e.insert_media(a, 0.0, None));
        assert_eq!(e.audio_slots(&[0, 1], 2.0, 4.0, true), vec![2, 3]);
        assert_eq!(e.audio_slots(&[0, 0], 2.0, 4.0, false), vec![0, 1], "no sharing without Ctrl");
        e.place = Place { new_track: true, split_insert: false };
        assert!(e.insert_media(b, 2.0, None));
        let atr = e.tracks_of(TrackKind::Audio);
        let landed: Vec<usize> = e.clips.iter().filter(|c| c.media == b && c.kind == TrackKind::Audio).map(|c| atr.iter().position(|t| *t == c.track).unwrap()).collect();
        assert_eq!(landed, vec![2, 3]);
    }

    /// Names typed in the track picker name the channels; the clips keep
    /// their source's names.
    #[test]
    fn picker_names_go_to_channels_not_clips() {
        let mut e = Editor::default();
        let a = super::tests_support::add(&mut e, 2, 10.0);
        let mut plan = e.default_plan(a, None);
        plan.audio.iter_mut().for_each(|r| r.chosen = true);
        plan.audio[0].name = "Exdocious".into();
        plan.audio[1].name = "Game".into();
        assert!(e.insert_media_with(a, 0.0, None, Some(&plan)));
        let file = e.media_item(a).unwrap().info.file_name();
        let audio: Vec<&Clip> = e.clips.iter().filter(|c| c.kind == TrackKind::Audio).collect();
        assert_eq!(audio.len(), 2);
        for (c, want) in audio.iter().zip(["Exdocious", "Game"]) {
            assert_eq!(e.tracks[c.track].label, want, "the channel takes the typed name");
            assert!(c.label.starts_with(&file), "the clip keeps the file's name: {}", c.label);
        }
    }

    /// Area-tool marquee selection covers normal + social keys; Delete clears the set.
    #[test]
    fn area_tool_key_sel_delete() {
        let mut e = Editor::default();
        let m = super::tests_support::add(&mut e, 1, 10.0);
        assert!(e.insert_media(m, 0.0, None));
        let id = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        let ci = e.clips.iter().position(|c| c.id == id).unwrap();
        let xf = e.clips[ci].xf;
        let fx = e.clips[ci].vfx.clone();
        e.clips[ci].keys.push(crate::app::compose::XfKey::of(1.0, &xf, &fx));
        e.clips[ci].keys.push(crate::app::compose::XfKey::of(3.0, &xf, &fx));
        e.clips[ci].social_keys.push(crate::app::compose::XfKey::of(2.0, &xf, &fx));
        let hit = e.keys_in_span(0.5, 3.5);
        assert_eq!(hit.len(), 3, "{hit:?}");
        assert!(hit.iter().any(|k| !k.1 && (k.2 - 1.0).abs() < 1e-9));
        assert!(hit.iter().any(|k| !k.1 && (k.2 - 3.0).abs() < 1e-9));
        assert!(hit.iter().any(|k| k.1 && (k.2 - 2.0).abs() < 1e-9));
        e.select_keys(hit, false);
        assert_eq!(e.key_sel.len(), 3);
        assert!(e.key_is_selected(id, false, 1.0));
        assert_eq!(e.delete_selected_keys(), 3);
        assert!(e.key_sel.is_empty());
        assert!(e.clips[ci].keys.is_empty());
        assert!(e.clips[ci].social_keys.is_empty());
        // Alt-style single remove still works.
        e.clips[ci].keys.push(crate::app::compose::XfKey::of(1.5, &xf, &fx));
        assert!(e.remove_key_at(id, false, 1.5));
        assert!(e.clips[ci].keys.is_empty());
    }

    /// A keyframe dragged along its clip moves (onto a frame, kept on the
    /// clip); Ctrl+drag leaves it and puts a copy with the same look there,
    /// replacing a key already at that frame.
    #[test]
    fn keyframes_move_and_copy_along_their_clip() {
        let mut e = Editor::default();
        let m = super::tests_support::add(&mut e, 1, 10.0);
        assert!(e.insert_media(m, 0.0, None));
        let ci = e.clips.iter().position(|c| c.kind == TrackKind::Video).unwrap();
        let id = e.clips[ci].id;
        let mut xf = e.clips[ci].xf;
        let fx = e.clips[ci].vfx.clone();
        xf.scale = 1.7;
        e.clips[ci].keys.push(crate::app::compose::XfKey::of(1.0, &xf, &fx));
        xf.scale = 1.0;
        e.clips[ci].keys.push(crate::app::compose::XfKey::of(5.0, &xf, &fx));
        // Copy the 1 s key to 3 s: both there, the copy with its look.
        let to = e.move_key(id, false, 1.0, 3.0, true).unwrap();
        let k = &e.clips[ci].keys;
        assert_eq!(k.len(), 3);
        assert!((to - 3.0).abs() < 1e-6 && (k[1].src - 3.0).abs() < 1e-6 && (k[1].scale - 1.7).abs() < 1e-6);
        // Move it on to 5 s: it replaces the key there.
        e.move_key(id, false, 3.0, 5.0, false).unwrap();
        let k = &e.clips[ci].keys;
        assert_eq!(k.len(), 2);
        assert!((k[1].src - 5.0).abs() < 1e-6 && (k[1].scale - 1.7).abs() < 1e-6);
        // Past the clip's end: kept on the clip, on a frame.
        let to = e.move_key(id, false, 5.0, 50.0, false).unwrap();
        assert!(to <= 10.0 + 1e-6 && ((to * e.fps).round() / e.fps - to).abs() < 1e-6);
        assert!(e.move_key(id, false, 7.7, 2.0, false).is_none(), "no key there");
    }

    /// Alt = cut at the drop point and make room; Ctrl = free / new track.
    #[test]
    fn drop_modes() {
        let mut e = Editor::default();
        assert_eq!(e.tracks.iter().filter(|t| t.kind == TrackKind::Video).count(), 1, "Main video only");
        assert!(!e.tracks.iter().any(|t| t.titles), "no Titles video track");
        let a = super::tests_support::add(&mut e, 1, 10.0);
        let b = super::tests_support::add(&mut e, 1, 4.0);
        assert!(e.insert_media(a, 0.0, None));
        let ca = e.clips.iter().find(|c| c.media == a && c.kind == TrackKind::Video).unwrap().clone();
        assert_eq!(e.tracks[ca.track].label, "Main");
        // Ctrl at 3 s: onto a free video track, the first clip untouched.
        e.place = Place { new_track: true, split_insert: false };
        assert!(e.insert_media(b, 3.0, None));
        e.place = Place::default();
        let cb = e.clips.iter().find(|c| c.media == b && c.kind == TrackKind::Video).unwrap().clone();
        let ca_now = e.clips.iter().find(|c| c.media == a && c.kind == TrackKind::Video).unwrap().track;
        assert_ne!(cb.track, ca_now, "a track of its own");
        assert!(!e.tracks[cb.track].titles);
        assert!((cb.start - 3.0).abs() < 1e-6);
        assert_eq!(e.clips.iter().filter(|c| c.media == a).count(), 2, "nothing of the first file was cut");
        // Alt at 5 s onto the first clip: it is cut there and the rest moves later.
        let mut e2 = Editor::default();
        let a = super::tests_support::add(&mut e2, 1, 10.0);
        let b = super::tests_support::add(&mut e2, 1, 4.0);
        e2.insert_media(a, 0.0, None);
        e2.place = Place { new_track: false, split_insert: true };
        assert!(e2.insert_media(b, 5.0, None));
        let mut parts: Vec<(f64, f64)> = e2.clips.iter().filter(|c| c.media == a && c.kind == TrackKind::Video).map(|c| (c.start, c.dur)).collect();
        parts.sort_by(|x, y| x.0.total_cmp(&y.0));
        assert_eq!(parts.len(), 2);
        assert!((parts[0].1 - 5.0).abs() < 1e-6 && (parts[1].0 - 9.0).abs() < 1e-6, "{parts:?}");
    }

    #[test]
    fn each_audio_stream_gets_its_own_track() {
        let mut e = Editor::default();
        let m = add(&mut e, 5, 10.0);
        assert!(e.insert_media(m, 0.0, None));
        assert_eq!(e.tracks_of(TrackKind::Audio).len(), 5);
        let mut tracks: Vec<usize> = e.clips.iter().filter(|c| c.kind == TrackKind::Audio).map(|c| c.track).collect();
        tracks.sort();
        tracks.dedup();
        assert_eq!(tracks.len(), 5, "five distinct audio tracks");
        assert_eq!(e.fps, 60.0, "sequence adopts the first clip's format");
    }

    #[test]
    fn default_selection_and_disabled_streams_are_skipped() {
        let info = fake_media(5, 10.0);
        let en = default_enabled_with(&info, false);
        assert_eq!(en, vec![true, true, false, false, false, false], "video + first audio only");
        let mut e = Editor::default();
        let mut en2 = en.clone();
        en2[3] = true; // also pick the 3rd audio stream
        let m = e.add_media(info, en2);
        e.insert_media(m, 0.0, None);
        let audio: Vec<usize> = e.clips.iter().filter(|c| c.kind == TrackKind::Audio).map(|c| c.stream).collect();
        assert_eq!(audio, vec![1, 3]);
        assert_eq!(e.clips.len(), 3);
    }

    #[test]
    fn drop_onto_a_clip_makes_room_and_undo() {
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        let b = add(&mut e, 2, 2.0);
        e.insert_media(a, 0.0, None);
        e.insert_media(b, 7.0, None);
        // dropped at 7 s onto a[0..10]: the nearer edge is 10 s, nothing moves
        let a1 = e.tracks_of(TrackKind::Audio)[0];
        let on = |e: &Editor| {
            let mut v: Vec<(f64, f64)> = e.clips.iter().filter(|c| c.track == a1).map(|c| (c.start, c.end())).collect();
            v.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
            v
        };
        assert_eq!(on(&e), vec![(0.0, 10.0), (10.0, 12.0)]);
        // dropped at 3 s: the nearer edge is 0 s, everything after moves along by 2 s
        e.insert_media(b, 3.0, None);
        assert_eq!(on(&e), vec![(0.0, 2.0), (2.0, 12.0), (12.0, 14.0)]);
        let n = e.clips.len();
        assert!(e.undo().is_some());
        assert!(e.clips.len() < n);
        assert!(e.redo().is_some());
        assert_eq!(e.clips.len(), n);
    }

    #[test]
    fn split_keeps_source_continuity() {
        let mut e = Editor::default();
        let a = add(&mut e, 1, 10.0);
        e.insert_media(a, 1.0, None);
        let v = e.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        assert!(e.split_at(v, 4.0));
        let mut vs: Vec<&Clip> = e.clips.iter().filter(|c| c.kind == TrackKind::Video).collect();
        vs.sort_by(|x, y| x.start.partial_cmp(&y.start).unwrap());
        assert_eq!(vs.len(), 2);
        assert!((vs[1].in_point - 3.0).abs() < 1e-9);
        assert_eq!(e.clips.len(), 4, "linked audio split too");
    }
}

impl Editor {
    /// Preview quality: 0 = the source files; else proxies `h` lines tall for
    /// every video on the timeline (made in the background at that height,
    /// then used by the preview; exports always use the originals).
    pub fn set_preview_size(&mut self, h: usize) -> String {
        // Cancel in-flight jobs: a finished file for another height must not
        // install over the size just picked.
        for j in &self.proxy_jobs {
            j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.proxy_jobs.clear();
        // Drop GPU overlays before tearing down decoders (stale frames held the
        // compositor across a proxy switch and coincided with a null-call AV).
        self.overlays.clear();
        self.preview_size = h;
        let mut ids: Vec<u64> = self.clips.iter().filter(|c| c.kind == TrackKind::Video).map(|c| c.media).collect();
        ids.sort_unstable();
        ids.dedup();
        if h == 0 {
            self.video.use_proxies = false;
            self.video.forget_proxies();
            for id in &ids {
                self.video.flush_media(*id);
            }
            self.proxy_ui_busy = Some(("Loading source preview…".into(), std::time::Instant::now()));
            return "Preview: the source files".into();
        }
        super::proxy::set_height(h);
        self.video.use_proxies = true;
        self.video.forget_proxies();
        let mut making = 0usize;
        let mut ready = 0usize;
        let mut blocked = None;
        let mut warn = None;
        for id in ids {
            match self.ensure_proxy_at(id, h) {
                EnsureProxy::Making { warn: w } => {
                    making += 1;
                    if warn.is_none() {
                        warn = w;
                    }
                }
                EnsureProxy::Ready => ready += 1,
                EnsureProxy::Skip => {}
                EnsureProxy::Blocked(e) => {
                    if blocked.is_none() {
                        blocked = Some(e);
                    }
                }
            }
            self.video.flush_media(id);
        }
        let msg = if making > 0 {
            let mut m = format!("Preview at {h}p: re-proxying {making} clip(s) on the timeline (exports stay at source)");
            if let Some(w) = warn {
                m.push_str(" — ");
                m.push_str(&w);
            }
            m
        } else if let Some(e) = blocked {
            format!("Preview at {h}p: stopped — {e}")
        } else if ready > 0 {
            format!("Preview at {h}p: using {ready} proxy file(s) for the timeline")
        } else {
            format!("Preview at {h}p")
        };
        self.proxy_ui_busy = Some((
            if making > 0 { format!("Making {h}p proxies…") } else { format!("Buffering {h}p preview…") },
            std::time::Instant::now(),
        ));
        msg
    }

    /// Label for the non-blocking proxy busy chip, if any (generation or switch).
    pub fn proxy_busy_label(&mut self) -> Option<String> {
        if !self.proxy_jobs.is_empty() {
            let n = self.proxy_jobs.len();
            let f = self.proxy_jobs.iter().map(|j| j.fraction()).sum::<f32>() / n as f32;
            let h = self.proxy_jobs[0].height;
            return Some(format!("Making {h}p proxy… {:.0}% ({n})", f * 100.0));
        }
        if self.video.busy() {
            if let Some((label, _)) = &self.proxy_ui_busy {
                return Some(label.clone());
            }
        }
        if let Some((label, t)) = &self.proxy_ui_busy {
            if t.elapsed() < std::time::Duration::from_millis(500) || self.video.busy() {
                return Some(label.clone());
            }
            self.proxy_ui_busy = None;
        }
        None
    }

    /// Starts making a proxy for media `id` (its first video stream) at the
    /// current preview height. `Ok((started, optional 80%-cap warning))`;
    /// `Err` when the disk cap (100%) or free space blocks it.
    pub fn make_proxy(&mut self, id: u64) -> Result<(bool, Option<String>), String> {
        let h = super::proxy::height();
        match self.ensure_proxy_at(id, h) {
            EnsureProxy::Making { warn } => {
                self.proxy_ui_busy = Some((format!("Making {h}p proxies…"), std::time::Instant::now()));
                Ok((true, warn))
            }
            EnsureProxy::Ready | EnsureProxy::Skip => Ok((false, None)),
            EnsureProxy::Blocked(e) => Err(e),
        }
    }

    /// Ensure media `id` has a proxy at `h` lines: reuse one on disk, or start a job.
    fn ensure_proxy_at(&mut self, id: u64, h: usize) -> EnsureProxy {
        let Some(m) = self.media_item(id) else { return EnsureProxy::Skip };
        let Some(st) = m.info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video) else { return EnsureProxy::Skip };
        let (path, stream, codec, dur) = (m.info.path.clone(), st.index, st.codec, m.info.duration);
        if self.proxy_jobs.iter().any(|j| j.media == id && j.height == h) {
            return EnsureProxy::Making { warn: None };
        }
        if let Some((p, st)) = super::proxy::find_at(&path, h) {
            self.video.set_proxy(id, Some((p, st)));
            return EnsureProxy::Ready;
        }
        let need = super::proxy::estimate_bytes(dur, h);
        let warn = match super::proxy::assess_room(need, self.proxy_cap_gb, 0) {
            super::proxy::Room::Full(e) => return EnsureProxy::Blocked(e),
            super::proxy::Room::Warn(w) => Some(w),
            super::proxy::Room::Ok => None,
        };
        self.proxy_jobs.push(super::proxy::start_at(id, path, stream, codec, dur, self.proxy_hw, h, self.proxy_cap_gb));
        EnsureProxy::Making { warn }
    }

    /// Deletes media `id`'s proxy (the preview goes back to the file). Stops one being made.
    pub fn delete_proxy(&mut self, id: u64) -> bool {
        if let Some(j) = self.proxy_jobs.iter().find(|j| j.media == id) {
            j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let Some(path) = self.media_item(id).map(|m| m.info.path.clone()) else { return false };
        let gone = super::proxy::delete(&path);
        self.video.set_proxy(id, None);
        gone
    }

    /// The share made of media `id`'s proxy, while one is being made.
    pub fn proxy_progress(&self, id: u64) -> Option<f32> {
        self.proxy_jobs.iter().find(|j| j.media == id).map(|j| j.fraction())
    }

    /// Finished proxies go into use; a message for the status bar.
    pub fn poll_proxies(&mut self) -> Option<String> {
        let mut msg = None;
        let mut i = 0;
        while i < self.proxy_jobs.len() {
            match self.proxy_jobs[i].finished() {
                Some(r) => {
                    let j = self.proxy_jobs.remove(i);
                    match r {
                        Ok(p) => {
                            // Only install when this job matches the preview size still picked
                            // (a late finish after switching Source / another height stays on disk).
                            if self.preview_size != 0 && j.height == self.preview_size && j.height == super::proxy::height() {
                                let st = self.media_item(j.media).and_then(|m| m.info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video).map(|s| s.index)).unwrap_or(0);
                                self.video.set_proxy(j.media, Some((p, st)));
                                self.video.flush_media(j.media);
                                msg = Some(format!("Proxy ready for {}: the preview uses it (exports use the original)", j.name));
                            }
                        }
                        Err(e) if e == "cancelled" => {}
                        Err(e) => msg = Some(format!("Could not make a proxy for {}: {e}", j.name)),
                    }
                }
                None => i += 1,
            }
        }
        msg
    }
}

/// Result of ensuring a timeline clip has a proxy at a given height.
enum EnsureProxy {
    Making { warn: Option<String> },
    Ready,
    Skip,
    /// Cap at 100% or free space would be exceeded (message for the status bar).
    Blocked(String),
}

impl Editor {
    /// Puts colour table `path` ("" = none) on the selected video clips (and
    /// their keys); how many. One undo step.
    pub fn set_lut(&mut self, path: &str) -> usize {
        let ids: Vec<u64> = self.clips.iter().filter(|c| c.kind == TrackKind::Video && self.selected.contains(&c.id)).map(|c| c.id).collect();
        if ids.is_empty() {
            return 0;
        }
        self.record_edit(if path.is_empty() { "Remove colour table" } else { "Colour table" });
        for c in self.clips.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.vfx.lut = path.to_string();
            for k in c.keys.iter_mut() {
                k.fx.lut = path.to_string();
            }
        }
        ids.len()
    }
}

#[cfg(test)]
mod preview_proxy_tests {
    use super::*;

    #[test]
    fn source_preview_disables_proxies() {
        let mut ed = Editor::default();
        ed.video.use_proxies = true;
        ed.preview_size = 360;
        let msg = ed.set_preview_size(0);
        assert!(msg.contains("source"), "{msg}");
        assert_eq!(ed.preview_size, 0);
        assert!(!ed.video.use_proxies);
    }

    #[test]
    fn picking_height_enables_proxies_and_sets_height() {
        let mut ed = Editor::default();
        ed.video.use_proxies = false;
        let _ = ed.set_preview_size(360);
        assert_eq!(ed.preview_size, 360);
        assert!(ed.video.use_proxies);
        assert_eq!(crate::app::proxy::height(), 360);
        let _ = ed.set_preview_size(540);
        assert_eq!(ed.preview_size, 540);
        assert_eq!(crate::app::proxy::height(), 540);
        let _ = ed.set_preview_size(0);
        crate::app::proxy::set_height(crate::app::proxy::HEIGHT);
    }
}

#[cfg(test)]
mod default_tracks_tests {
    use super::*;

    /// "1", "5, 14, 38", names, numbers out of range and nothing matching.
    #[test]
    fn listed_audio_tracks_start_ticked() {
        let mut info = tests_support::fake_media(40, 5.0);
        let names = ["Microphone", "Game", "Discord", "Music"];
        for (k, st) in info.streams.iter_mut().filter(|s| s.kind == StreamKind::Audio).enumerate() {
            st.name = names.get(k).map_or(format!("Track {}", k + 1), |n| n.to_string());
        }
        let on = |list: &str| -> Vec<usize> { ticked_audio(&info, list).iter().enumerate().filter(|(_, b)| **b).map(|(k, _)| k + 1).collect() };
        assert_eq!(on("1"), vec![1]);
        assert_eq!(on("5, 14,38"), vec![5, 14, 38]);
        assert_eq!(on("discord, 2"), vec![2, 3], "names in any case, with numbers");
        assert_eq!(on("99"), vec![1], "nothing matching: the first track");
        assert_eq!(on(""), vec![1]);
        // In the picker: exactly the listed tracks, Voice on the first of them.
        let mut ed = Editor::default();
        let id = ed.add_media(info.clone(), default_enabled_list(&info, false, "5, 14, 38"));
        let plan = ed.default_plan(id, None);
        let ticked: Vec<usize> = plan.audio.iter().enumerate().filter(|(_, r)| r.chosen).map(|(k, _)| k + 1).collect();
        assert_eq!(ticked, vec![5, 14, 38]);
        assert_eq!(plan.audio.iter().filter(|r| r.voice).count(), 1);
        assert!(plan.audio[4].voice);
    }

    /// A new project: one video and one audio channel. A file with more sounds
    /// makes the channels it needs, named after them.
    #[test]
    fn a_new_project_has_one_channel_of_each() {
        let mut ed = Editor::default();
        let names = |ed: &Editor| ed.tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&ed), ["V1", "A1"]);
        let m = tests_support::add(&mut ed, 1, 3.0);
        assert!(ed.insert_media(m, 0.0, None));
        assert_eq!(names(&ed), ["V1", "A1"], "one sound: nothing more");
        let m = tests_support::add(&mut ed, 3, 3.0);
        assert!(ed.insert_media(m, 3.0, None));
        assert_eq!(names(&ed), ["V1", "A1", "A2", "A3"]);
        assert_eq!(ed.tracks[3].label, "Src 2");
    }

    /// 128 tracks can all come in, each on its own channel.
    #[test]
    fn a_file_with_128_audio_tracks_comes_in_whole() {
        let mut ed = Editor::default();
        let info = tests_support::fake_media(128, 3.0);
        let id = ed.add_media(info.clone(), default_enabled_list(&info, true, "1"));
        assert!(ed.insert_media(id, 0.0, None));
        let tracks: std::collections::BTreeSet<usize> = ed.clips.iter().filter(|c| c.kind == TrackKind::Audio).map(|c| c.track).collect();
        assert_eq!(tracks.len(), 128);
    }
}


#[cfg(test)]
mod relink_tests {
    use super::*;

    /// A media file moved into another folder is found there by Find moved
    /// files (the folders inside searched too) and plays from its new place;
    /// the proxy switch is kept in the project.
    #[test]
    fn moved_files_are_found_in_a_folder() {
        let root = std::env::temp_dir().join(format!("tie-relink-{}", std::process::id()));
        let (old, new) = (root.join("old"), root.join("new").join("deep"));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        let src = old.join("song.flac");
        std::fs::copy("tests/fixtures/codecs/flac.flac", &src).unwrap();
        let mut ed = Editor::default();
        let info = crate::media::probe(&src).unwrap();
        let n = info.streams.len();
        let id = ed.add_media(info, vec![true; n]);
        ed.video.set_proxy_off(id, true);
        assert_eq!(ed.relink_in(&root), (0, 0), "nothing missing yet");
        std::fs::rename(&src, new.join("song.flac")).unwrap();
        assert_eq!(ed.relink_in(&root.join("elsewhere")), (0, 1));
        assert_eq!(ed.relink_in(&root), (1, 0));
        assert_eq!(ed.media_item(id).unwrap().info.path, new.join("song.flac"));
        // Saved and opened again: still from the original, not the proxy.
        let text = ed.project_text(None, false);
        let mut back = Editor::default();
        back.load_project_text(&text, None).unwrap();
        assert!(back.video.no_proxy.contains(&id));
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    #[test]
    fn holding_the_last_frame_moves_the_rest_along() {
        let mut ed = Editor::default();
        let a = tests_support::add(&mut ed, 1, 10.0);
        ed.insert_media(a, 0.0, None);
        let b = tests_support::add(&mut ed, 2, 5.0);
        ed.insert_media(b, 10.0, None);
        ed.push_marker(12.0, "after", MarkerKind::default());
        ed.words = Arc::new(vec![crate::media::speech::Word { start: 11.0, end: 11.4, text: "hi".into(), doubt: false }]);
        let first = ed.clips.iter().find(|c| c.media == a && c.kind == TrackKind::Video).unwrap().id;
        let n = ed.clips.len();
        let msg = ed.hold_last_frame(first, 2.0);
        assert!(msg.starts_with("Held"), "{msg}");
        assert_eq!(ed.clips.len(), n + 1);
        let hold = ed.clips.iter().find(|c| c.speed == 0.0).expect("the still");
        assert!((hold.start - 10.0).abs() < 1e-9 && (hold.dur - 2.0).abs() < 1e-9 && hold.link == 0);
        assert!(hold.in_point > 9.9 && hold.in_point < 10.0, "the last picture: {}", hold.in_point);
        assert!(ed.clips.iter().filter(|c| c.media == b).all(|c| (c.start - 12.0).abs() < 1e-9), "the next clip moved along (video and sound)");
        assert!((ed.markers.iter().find(|m| m.name == "after").unwrap().t - 14.0).abs() < 1e-9);
        assert!((ed.words[0].start - 13.0).abs() < 1e-9, "word times follow");
        ed.undo();
        assert_eq!(ed.clips.len(), n);
        assert!((ed.words[0].start - 11.0).abs() < 1e-9);
    }

    #[test]
    fn undo_shares_the_word_list_until_it_changes() {
        let mut ed = Editor::default();
        ed.words = Arc::new(vec![crate::media::speech::Word {
            start: 0.0,
            end: 0.2,
            text: "hi".into(),
            doubt: false,
        }]);
        let ptr0 = Arc::as_ptr(&ed.words);
        ed.record_edit("before a caption");
        ed.captions.push(crate::app::captions::Caption {
            start: 0.0,
            end: 1.0,
            text: "hi".into(),
            top: false,
            color: 0,
            check: false,
            confirmed: false,
            heard: 0, chan: 0, who: String::new(),
        });
        assert_eq!(Arc::as_ptr(&ed.words), ptr0, "caption edit must share the word Arc");
        assert_eq!(Arc::as_ptr(&ed.undo.last().unwrap().words), ptr0);
        ed.words_mut()[0].text = "hey".into();
        assert_ne!(Arc::as_ptr(&ed.words), ptr0, "first mutate clones");
        assert_eq!(Arc::as_ptr(&ed.undo.last().unwrap().words), ptr0);
        ed.undo();
        assert_eq!(ed.words[0].text, "hi");
        assert_eq!(Arc::as_ptr(&ed.words), ptr0);
    }
}

#[cfg(test)]
mod favourite_tests {
    use super::*;

    #[test]
    fn favourites_are_kept_in_the_project() {
        let mut ed = Editor::default();
        let a = tests_support::add(&mut ed, 1, 3.0);
        let b = tests_support::add(&mut ed, 2, 3.0);
        ed.favourites.insert(b);
        let mut back = Editor::default();
        back.load_project_text(&ed.project_text(None, false), None).unwrap();
        assert!(back.favourites.contains(&b) && !back.favourites.contains(&a));
    }
}

#[cfg(test)]
mod beat_tests {
    use super::*;

    #[test]
    fn beats_of_a_music_clip_become_snap_ticks() {
        let mut ed = Editor::default();
        let m = tests_support::add(&mut ed, 1, 8.0);
        ed.insert_media(m, 2.0, None);
        // A click every 0.5 s (from 0.25 s into the footage).
        let d: Vec<i16> = (0..48_000 * 8).flat_map(|i| {
            let since = (i as f64 / 48_000.0 + 0.25) % 0.5;
            let v = if since < 0.02 { ((i as f64 * 0.4).sin() * 20000.0 * (1.0 - since / 0.02)) as i16 } else { ((i * 7919 % 97) as i16 - 48) * 3 };
            [v, v]
        }).collect();
        ed.audio.insert_pcm(m, 1, std::sync::Arc::new(crate::media::audio::Pcm::from_samples(48_000, d)));
        let a = ed.clips.iter().find(|c| c.kind == TrackKind::Audio).unwrap().id;
        let msg = ed.mark_beats(a);
        assert!(msg.starts_with("Marked"), "{msg}");
        assert!(ed.beats.len() >= 13, "{:?}", ed.beats);
        assert!(ed.beats.iter().all(|t| *t >= 2.0 && *t <= 10.0), "over the clip (it starts at 2 s)");
        assert!(ed.beats.windows(2).all(|w| (w[1] - w[0] - 0.5).abs() < 0.04), "{:?}", ed.beats);
        assert!(ed.snap_targets(&Default::default()).contains(&ed.beats[3]));
        let mut back = Editor::default();
        back.load_project_text(&ed.project_text(None, false), None).unwrap();
        assert_eq!(back.beats.len(), ed.beats.len());
        assert!(ed.clear_beats(a).starts_with("Removed") && ed.beats.is_empty());
        ed.undo();
        assert!(!ed.beats.is_empty());
    }
}
