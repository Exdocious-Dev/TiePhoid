// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! User preferences and the key map, saved as a plain text file in the
//! user's settings folder (%APPDATA%\Tiephoid\preferences.tiepref on Windows,
//! $XDG_CONFIG_HOME/tiephoid or ~/.config/tiephoid on Linux):
//!
//! ```text
//! # Tiephoid preferences
//! timeline.invert_scroll_h = false
//! keys.split = S
//! keys.redo = Ctrl+Y, Ctrl+Shift+Z
//! ```
//!
//! Unknown or broken lines are ignored; anything missing takes its default.

use crate::platform::{Key, Mods};
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Commands and key combos

/// Everything a shortcut can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cmd {
    PlayPause,
    ShuttleBack,
    ShuttleForward,
    StepBack,
    StepForward,
    Back10,
    Forward10,
    Back30,
    Forward30,
    GoStart,
    GoEnd,
    PrevEdge,
    NextEdge,
    PrevMarker,
    NextMarker,
    MarkIn,
    MarkOut,
    ClearInOut,
    InsertRange,
    OverwriteRange,
    Loop,
    Mute,
    Split,
    Delete,
    RippleDelete,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Duplicate,
    SelectAll,
    Link,
    Unlink,
    AddMarker,
    AddChapter,
    /// Key the selected clip at the playhead (the Keyframe tool's job).
    KeyframeHere,
    ToolSelect,
    ToolRazor,
    ToolRipple,
    ToolSlip,
    ToolDuck,
    ToolHighlight,
    /// Social tool: mark a range for Shorts / Reels / vertical export.
    ToolSocial,
    Fullscreen,
    Highlight,
    ToolArea,
    ToolSuggest,
    ToolSpeed,
    ToolKeyframe,
    ToolCrop,
    ToolMarker,
    ToolChapter,
    QuietTimes,
    CutFillers,
    HoldLastFrame,
    DuckUnderVoices,
    MarkBeats,
    SaveTemplate,
    RampSlow,
    SpeedZone,
    RampNormal,
    RampFast,
    MatchColours,
    MakeMulticam,
    ReframeVertical,
    AdjustmentLayer,
    TrackShape,
    FollowUnder,
    /// Several subjects: what Drives says follows the picked subject from the playhead on.
    SwitchSubject,
    Angle1,
    Angle2,
    Angle3,
    Angle4,
    MulticamView,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ToggleSnapping,
    ToggleFollow,
    NewProject,
    OpenProject,
    Save,
    SaveAs,
    Import,
    Export,
    Preferences,
    Quit,
    ScaleUp,
    ScaleDown,
    About,
    Shortcuts,
    GoIn,
    GoOut,
    Back10Frames,
    Forward10Frames,
    /// Captions from speech (Transcribe speech; again: stop).
    Transcribe,
    /// The Finish dialog.
    Finish,
}

pub struct CmdInfo {
    pub cmd: Cmd,
    /// Name in the preferences file.
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub defaults: &'static [&'static str],
}

const fn c(cmd: Cmd, id: &'static str, label: &'static str, group: &'static str, defaults: &'static [&'static str]) -> CmdInfo {
    CmdInfo { cmd, id, label, group, defaults }
}

/// Every command, grouped as the Keyboard page shows them.
pub const CMDS: &[CmdInfo] = &[
    c(Cmd::PlayPause, "play_pause", "Play / pause", "Playback", &["Space", "K"]),
    c(Cmd::ShuttleBack, "shuttle_back", "Play backwards (again: faster)", "Playback", &["J"]),
    c(Cmd::ShuttleForward, "shuttle_forward", "Play forwards (again: faster)", "Playback", &["L"]),
    c(Cmd::StepBack, "frame_back", "Previous frame", "Playback", &["Left"]),
    c(Cmd::StepForward, "frame_forward", "Next frame", "Playback", &["Right"]),
    c(Cmd::Back10, "back_10", "Back 10 seconds", "Playback", &["Shift+Left"]),
    c(Cmd::Forward10, "forward_10", "Forward 10 seconds", "Playback", &["Shift+Right"]),
    c(Cmd::Back30, "back_30", "Back 30 seconds", "Playback", &["Ctrl+Left"]),
    c(Cmd::Forward30, "forward_30", "Forward 30 seconds", "Playback", &["Ctrl+Right"]),
    c(Cmd::GoStart, "go_start", "Go to the start", "Playback", &["Home"]),
    c(Cmd::GoEnd, "go_end", "Go to the end", "Playback", &["End"]),
    c(Cmd::PrevEdge, "prev_edge", "Previous clip edge", "Playback", &["Down"]),
    c(Cmd::NextEdge, "next_edge", "Next clip edge", "Playback", &["Up"]),
    c(Cmd::PrevMarker, "prev_marker", "Previous marker", "Playback", &["Ctrl+Down"]),
    c(Cmd::NextMarker, "next_marker", "Next marker", "Playback", &["Ctrl+Up"]),
    c(Cmd::MarkIn, "mark_in", "Set In at the playhead", "Playback", &["I"]),
    c(Cmd::MarkOut, "mark_out", "Set Out at the playhead", "Playback", &["O"]),
    c(Cmd::ClearInOut, "clear_in_out", "Clear In / Out", "Playback", &["Alt+X"]),
    c(Cmd::InsertRange, "insert_range", "Insert the Media Preview's In to Out at the playhead", "Editing", &["Comma"]),
    c(Cmd::OverwriteRange, "overwrite_range", "Overwrite at the playhead with the Media Preview's In to Out", "Editing", &["."]),
    c(Cmd::Loop, "loop", "Loop playback on / off", "Playback", &["Alt+L"]),
    c(Cmd::Mute, "mute", "Mute / unmute", "Playback", &["M"]),
    c(Cmd::Split, "split", "Split at the playhead", "Editing", &[]),
    c(Cmd::Delete, "delete", "Delete", "Editing", &["Delete", "Backspace"]),
    c(Cmd::RippleDelete, "ripple_delete", "Ripple delete", "Editing", &["Shift+Delete", "Shift+Backspace"]),
    c(Cmd::Undo, "undo", "Undo", "Editing", &["Ctrl+Z"]),
    c(Cmd::Redo, "redo", "Redo", "Editing", &["Ctrl+Y", "Ctrl+Shift+Z"]),
    c(Cmd::Cut, "cut", "Cut", "Editing", &["Ctrl+X"]),
    c(Cmd::Copy, "copy", "Copy", "Editing", &["Ctrl+C"]),
    c(Cmd::Paste, "paste", "Paste at the playhead", "Editing", &["Ctrl+V"]),
    c(Cmd::Duplicate, "duplicate", "Duplicate", "Editing", &["Ctrl+D"]),
    c(Cmd::SelectAll, "select_all", "Select all", "Editing", &["Ctrl+A"]),
    c(Cmd::Link, "link", "Link clips", "Editing", &["Ctrl+L"]),
    c(Cmd::Unlink, "unlink", "Unlink clips", "Editing", &["Ctrl+Shift+L"]),
    c(Cmd::AddMarker, "add_marker", "Add / remove a marker", "Editing", &[]),
    c(Cmd::AddChapter, "add_chapter", "Chapter at the playhead", "Editing", &[]),
    c(Cmd::KeyframeHere, "keyframe_here", "Key the selected clip at the playhead", "Editing", &[]),
    c(Cmd::ToolSelect, "tool_select", "Select tool", "Tools", &["Q"]),
    c(Cmd::ToolRazor, "tool_razor", "Razor tool", "Tools", &["S"]),
    c(Cmd::ToolRipple, "tool_ripple", "Ripple edit (Select tool)", "Tools", &[]),
    c(Cmd::ToolSlip, "tool_slip", "Slip tool", "Tools", &["W"]),
    c(Cmd::ToolDuck, "tool_duck", "Volume tool", "Tools", &["T"]),
    c(Cmd::ToolHighlight, "tool_highlight", "Highlight tool", "Tools", &["H"]),
    c(Cmd::ToolSocial, "tool_social", "Social tool (Shorts / vertical ranges)", "Tools", &["E"]),
    c(Cmd::Highlight, "highlight", "Highlight 1 s each side of the playhead", "Editing", &["Shift+H"]),
    c(Cmd::Fullscreen, "fullscreen", "Full screen preview", "Playback", &["F11"]),
    c(Cmd::ToolArea, "tool_area", "Cut area tool", "Tools", &["A"]),
    c(Cmd::ToolSuggest, "tool_suggest", "Suggest cut (Shift variant)", "Tools", &["Shift+A"]),
    c(Cmd::ToolSpeed, "tool_speed", "Speed ramp tool", "Tools", &["R"]),
    c(Cmd::ToolKeyframe, "tool_keyframe", "Keyframe tool", "Tools", &["D"]),
    c(Cmd::ToolCrop, "tool_crop", "Crop / position tool", "Tools", &["F"]),
    c(Cmd::ToolMarker, "tool_marker", "Marker tool", "Tools", &["G"]),
    c(Cmd::ToolChapter, "tool_chapter", "Chapter (Shift variant)", "Tools", &["Shift+G"]),
    c(Cmd::QuietTimes, "quiet_times", "Quiet times window", "Editing", &["1"]),
    c(Cmd::Transcribe, "transcribe", "Transcribe speech (captions from the CC channels; again: stop)", "Editing", &["2"]),
    c(Cmd::Finish, "finish", "Finish (cut the flagged areas for good)", "Editing", &["4"]),
    c(Cmd::CutFillers, "cut_fillers", "Cut filler words (from the captions)", "Editing", &[]),
    c(Cmd::HoldLastFrame, "hold_last_frame", "Hold the last frame of the selected video clip", "Editing", &[]),
    c(Cmd::DuckUnderVoices, "duck_under_voices", "Lower the music under the voices", "Editing", &[]),
    c(Cmd::MarkBeats, "mark_beats", "Mark the beats of the selected music clip", "Editing", &[]),
    c(Cmd::SpeedZone, "speed_zone", "Add a speed zone at the playhead (drag it up for faster, down for slower)", "Editing", &[]),
    c(Cmd::RampSlow, "ramp_slow", "Speed ramp into slow motion at the playhead", "Editing", &[]),
    c(Cmd::RampNormal, "ramp_normal", "Speed ramp back to normal speed at the playhead", "Editing", &[]),
    c(Cmd::RampFast, "ramp_fast", "Speed ramp up to 2x at the playhead", "Editing", &[]),
    c(Cmd::FollowUnder, "follow_under", "The selected clip follows what is under it (from the playhead)", "Editing", &[]),
    c(Cmd::TrackShape, "track_shape", "Track the selected clip's shape (its blur / mask follows the subject)", "Editing", &[]),
    c(Cmd::SwitchSubject, "switch_subject", "Switch tracked subject here (from the playhead)", "Editing", &["3"]),
    c(Cmd::AdjustmentLayer, "adjustment_layer", "Add an adjustment layer (its look grades every clip under it)", "Editing", &[]),
    c(Cmd::ReframeVertical, "reframe_vertical", "Reframe the selected clip for vertical (follow the subject)", "Editing", &[]),
    c(Cmd::MakeMulticam, "make_multicam", "Make a multicam from the selected clips (one per camera)", "Multicam", &[]),
    c(Cmd::Angle1, "angle_1", "Multicam: cut to angle 1 at the playhead", "Multicam", &[]),
    c(Cmd::Angle2, "angle_2", "Multicam: cut to angle 2 at the playhead", "Multicam", &[]),
    c(Cmd::Angle3, "angle_3", "Multicam: cut to angle 3 at the playhead", "Multicam", &[]),
    c(Cmd::Angle4, "angle_4", "Multicam: cut to angle 4 at the playhead", "Multicam", &[]),
    c(Cmd::MulticamView, "multicam_view", "Multicam: every angle at once in the program monitor (on / off)", "Multicam", &[]),
    c(Cmd::MatchColours, "match_colours", "Match the selected clip's colours to the clip before (or the other selected one)", "Editing", &[]),
    c(Cmd::SaveTemplate, "save_template", "Save the selected clips as a template (intro / outro)", "Editing", &[]),
    c(Cmd::ZoomIn, "zoom_in", "Zoom the timeline in", "Timeline", &["Plus"]),
    c(Cmd::ZoomOut, "zoom_out", "Zoom the timeline out", "Timeline", &["Minus"]),
    c(Cmd::ZoomFit, "zoom_fit", "Fit the whole edit", "Timeline", &["Shift+Z"]),
    c(Cmd::ToggleSnapping, "snapping", "Snapping on / off", "Timeline", &["N"]),
    c(Cmd::ToggleFollow, "follow", "Follow playhead on / off", "Timeline", &["Shift+F"]),
    c(Cmd::NewProject, "new_project", "New project", "File", &["Ctrl+N"]),
    c(Cmd::OpenProject, "open_project", "Open project", "File", &["Ctrl+O"]),
    c(Cmd::Save, "save", "Save project", "File", &["Ctrl+S"]),
    c(Cmd::SaveAs, "save_as", "Save project as", "File", &["Ctrl+Shift+S"]),
    c(Cmd::Import, "import", "Import media", "File", &["Ctrl+I"]),
    c(Cmd::Export, "export", "Export", "File", &["Ctrl+E"]),
    c(Cmd::Preferences, "preferences", "Preferences", "File", &["Ctrl+,"]),
    c(Cmd::Quit, "quit", "Quit", "File", &["Ctrl+Q"]),
    c(Cmd::ScaleUp, "scale_up", "Bigger interface", "View", &["Ctrl+Plus"]),
    c(Cmd::ScaleDown, "scale_down", "Smaller interface", "View", &["Ctrl+Minus"]),
    c(Cmd::About, "about", "About Tiephoid", "View", &["F1"]),
    c(Cmd::Shortcuts, "shortcuts", "Keyboard shortcuts list", "View", &[]),
    c(Cmd::GoIn, "go_in", "Go to In", "Playback", &["Shift+I"]),
    c(Cmd::GoOut, "go_out", "Go to Out", "Playback", &["Shift+O"]),
    c(Cmd::Back10Frames, "back_10_frames", "Back 10 frames", "Playback", &["Alt+Left"]),
    c(Cmd::Forward10Frames, "forward_10_frames", "Forward 10 frames", "Playback", &["Alt+Right"]),
];

/// Keys that can be the common key (Preferences > Keyboard): ones no command
/// uses by default, and F13-F24 (pen buttons and macro pads send them).
pub const COMMON_KEYS: &[Key] = &[
    Key::Char('z'), Key::Char('x'), Key::Char('c'), Key::Char('v'), Key::Char('b'), Key::Char('`'), Key::Tab,
    Key::F(13), Key::F(14), Key::F(15), Key::F(16), Key::F(17), Key::F(18), Key::F(19), Key::F(20),
];

/// A key's name as Preferences shows it ("Z", "F13", "Tab").
pub fn key_label(k: Key) -> String {
    key_name(k)
}

/// How close (pixels) an edge comes before it snaps, at first; the choices.
pub const SNAP_DEFAULT: u8 = 16;
pub const SNAP_CHOICES: [u8; 8] = [4, 8, 12, 16, 24, 32, 48, 64];

/// The key layout these defaults are (saved as keys.layout).
/// (Layout 7, 2026-12-23: no key moved; the snap distance's old default 8 px became 16.)
const KEY_LAYOUT: u32 = 7;
/// Commands whose keys changed in layout 3 (besides every tool): saved keys
/// from before go back to the new defaults once.
const CHANGED_IN_LAYOUT_3: &[&str] = &["split", "add_marker", "quiet_times", "switch_subject", "transcribe", "finish"];
/// Layout 4: Razor on S (S twice splits at the playhead), Speed on R.
const CHANGED_IN_LAYOUT_4: &[&str] = &["tool_razor", "tool_speed"];
/// Layout 5: G and Shift+G pick the Marker tool; pressed again with it in hand,
/// G drops a marker at the playhead, Shift+G a chapter.
const CHANGED_IN_LAYOUT_5: &[&str] = &["add_marker"];
/// Layout 6 (2026-12-23): Shift+M is free (G twice does it), Shift+A picks
/// Suggest cut (the Cut area tool's Shift variant).
const CHANGED_IN_LAYOUT_6: &[&str] = &["add_marker", "tool_suggest"];

pub fn info(cmd: Cmd) -> &'static CmdInfo {
    CMDS.iter().find(|i| i.cmd == cmd).expect("every command is listed")
}

/// Modifiers + one key, e.g. "Ctrl+Shift+Z".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Combo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

/// What people call a key, lower case: its name and other names ("down
/// arrow", "page down", "esc"), for searching.
pub fn key_phrases(k: Key) -> Vec<String> {
    let mut v = vec![key_name(k).to_ascii_lowercase()];
    let more: &[&str] = match k {
        Key::Left => &["left arrow", "arrow left"],
        Key::Right => &["right arrow", "arrow right"],
        Key::Up => &["up arrow", "arrow up"],
        Key::Down => &["down arrow", "arrow down"],
        Key::PageUp => &["page up", "pgup"],
        Key::PageDown => &["page down", "pgdn"],
        Key::Escape => &["esc"],
        Key::Enter => &["return"],
        Key::Delete => &["del"],
        Key::Insert => &["ins"],
        Key::Backspace => &["back space"],
        Key::Plus => &["+", "="],
        Key::Minus => &["-"],
        Key::Space => &["space bar", "spacebar"],
        _ => &[],
    };
    v.extend(more.iter().map(|s| s.to_string()));
    v
}

/// Whether command `ci` (with `combos`) fits search `q`: ":d" finds the
/// commands on the D key (":down", ":page down", ":ctrl+z" alike); other
/// words must all be found in the command's name, group or keys.
pub fn key_search(q: &str, ci: &CmdInfo, combos: &[Combo]) -> bool {
    let q = q.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    if let Some(kq) = q.strip_prefix(':') {
        let kq = kq.trim();
        return !kq.is_empty() && combos.iter().any(|c| c.label().to_ascii_lowercase() == kq || key_phrases(c.key).iter().any(|p| p == kq));
    }
    let mut hay = format!("{} {}", ci.label, ci.group).to_ascii_lowercase();
    for c in combos {
        hay.push(' ');
        hay.push_str(&c.label().to_ascii_lowercase());
        for p in key_phrases(c.key) {
            hay.push(' ');
            hay.push_str(&p);
        }
    }
    q.split_whitespace().all(|w| hay.contains(w))
}

fn key_name(k: Key) -> String {
    match k {
        Key::Escape => "Escape".into(),
        Key::Enter => "Enter".into(),
        Key::Space => "Space".into(),
        Key::Tab => "Tab".into(),
        Key::Backspace => "Backspace".into(),
        Key::Delete => "Delete".into(),
        Key::Left => "Left".into(),
        Key::Right => "Right".into(),
        Key::Up => "Up".into(),
        Key::Down => "Down".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::Insert => "Insert".into(),
        Key::Plus => "Plus".into(),
        Key::Minus => "Minus".into(),
        Key::F(n) => format!("F{n}"),
        Key::Char(c) => c.to_ascii_uppercase().to_string(),
    }
}

fn key_from(name: &str) -> Option<Key> {
    let n = name.trim();
    Some(match n.to_ascii_lowercase().as_str() {
        "escape" | "esc" => Key::Escape,
        "enter" | "return" => Key::Enter,
        "space" => Key::Space,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "left" => Key::Left,
        "right" => Key::Right,
        "up" => Key::Up,
        "down" => Key::Down,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" | "page up" => Key::PageUp,
        "pagedown" | "pgdn" | "page down" => Key::PageDown,
        "insert" | "ins" => Key::Insert,
        "plus" | "=" => Key::Plus,
        "minus" | "-" => Key::Minus,
        "comma" => Key::Char(','),
        f if f.len() >= 2 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => Key::F(f[1..].parse().ok()?),
        s if s.chars().count() == 1 => Key::Char(s.chars().next()?.to_ascii_lowercase()),
        _ => return None,
    })
}

impl Combo {
    pub fn new(key: Key, m: Mods) -> Combo {
        Combo { ctrl: m.ctrl, shift: m.shift, alt: m.alt, key }
    }

    /// "Ctrl+Shift+Z" (case and spaces don't matter).
    pub fn parse(s: &str) -> Option<Combo> {
        let mut c = Combo { ctrl: false, shift: false, alt: false, key: Key::Escape };
        let parts: Vec<&str> = s.split('+').collect();
        // "Ctrl++" style is written as "Ctrl+Plus", so a trailing empty part is a '+'.
        let (mods, key) = parts.split_at(parts.len().saturating_sub(1));
        for m in mods {
            match m.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" => c.alt = true,
                _ => return None,
            }
        }
        c.key = key_from(key.first()?)?;
        Some(c)
    }

    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.ctrl {
            s.push_str("Ctrl+");
        }
        if self.shift {
            s.push_str("Shift+");
        }
        if self.alt {
            s.push_str("Alt+");
        }
        s.push_str(&key_name(self.key));
        s
    }

    /// As written in the preferences file, where ',' separates combos.
    fn file_label(&self) -> String {
        let l = self.label();
        if self.key == Key::Char(',') {
            format!("{}Comma", &l[..l.len() - 1])
        } else {
            l
        }
    }

    fn matches(&self, k: Key, m: Mods) -> bool {
        self.key == k && self.ctrl == m.ctrl && self.shift == m.shift && self.alt == m.alt
    }
}

/// Command -> its key combos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keymap {
    pub binds: Vec<(Cmd, Vec<Combo>)>,
}

impl Default for Keymap {
    fn default() -> Self {
        Keymap { binds: CMDS.iter().map(|i| (i.cmd, i.defaults.iter().filter_map(|d| Combo::parse(d)).collect())).collect() }
    }
}

impl Keymap {
    /// The command bound to this key press (exact modifiers).
    pub fn lookup(&self, k: Key, m: Mods) -> Option<Cmd> {
        self.binds.iter().find(|(_, cs)| cs.iter().any(|c| c.matches(k, m))).map(|(cmd, _)| *cmd)
    }

    pub fn combos(&self, cmd: Cmd) -> &[Combo] {
        self.binds.iter().find(|(c, _)| *c == cmd).map(|(_, v)| v.as_slice()).unwrap_or(&[])
    }

    /// First combo of a command, for menu hints ("" if none).
    pub fn hint(&self, cmd: Cmd) -> String {
        self.combos(cmd).first().map(|c| c.label()).unwrap_or_default()
    }

    /// Commands (other than `except`) already using `combo`.
    pub fn users(&self, combo: &Combo, except: Option<Cmd>) -> Vec<Cmd> {
        self.binds.iter().filter(|(c, cs)| Some(*c) != except && cs.contains(combo)).map(|(c, _)| *c).collect()
    }

    pub fn add(&mut self, cmd: Cmd, combo: Combo) {
        if let Some((_, v)) = self.binds.iter_mut().find(|(c, _)| *c == cmd) {
            if !v.contains(&combo) {
                v.push(combo);
            }
        }
    }

    pub fn remove(&mut self, cmd: Cmd, combo: &Combo) {
        if let Some((_, v)) = self.binds.iter_mut().find(|(c, _)| *c == cmd) {
            v.retain(|c| c != combo);
        }
    }
}

// ---------------------------------------------------------------------------
// Preferences

/// Someone whose voice is trained / attributed (Preferences > Captions & Words).
/// Stage 2: name + language; channel aliases point here. Overnight: one shared
/// personal model still (see voice-training-plan.md) — per-person models later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoicePerson {
    /// Stable id (`p1`…); survives renames of the display name.
    pub id: String,
    pub name: String,
    /// Language tag (`en` today; stage 7 deferred).
    pub language: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    // General
    /// Colour theme id ("neon_dark" or "neon_light").
    pub theme: String,
    /// Where offices live (empty: Documents\Tiephoid\Offices); a shared drive
    /// lets a team work in the same offices.
    pub offices_dir: String,
    /// Your name: needed when the offices folder is on another computer, so
    /// the people sharing it see who added or changed what.
    pub user_name: String,
    /// Interface scale: 0 = automatic (DPI), else 1..=4.
    pub ui_scale: u8,
    /// Smooth interface text (the system font, anti-aliased) or the pixel font.
    pub smooth_text: bool,
    /// Panels follow their work: showing the Transcript turns the Captions
    /// lane on, the Areas panel the Areas bar; a panel that works on the
    /// picture (tracking, effects, captions, areas) gets a section of its own
    /// beside the Timeline Preview instead of covering it as a tab.
    pub smart_panels: bool,
    /// Ask GitHub once at each start whether a newer version is out (only tells).
    pub update_check: bool,
    /// The tools moved onto the timeline bar (2026-12-18): the Tools panel was
    /// hidden once in the layout from before (View brings it back).
    pub tools_on_bar: bool,
    /// The common key: held, it works as Shift (with clicks and with keys), so
    /// a pen's button or a macro pad can give the Shift actions. None: Shift only.
    pub common_key: Option<Key>,
    pub undo_steps: usize,
    /// Autosave interval in minutes (0 = off).
    pub autosave_min: u8,
    /// Recently opened / saved projects, newest first.
    pub recent: Vec<PathBuf>,
    /// Folders recently used in the file browser, newest first.
    pub recent_folders: Vec<PathBuf>,
    /// Projects opened / started / closed so far (autosave clean-up counts these).
    pub project_activity: u64,
    // Timeline
    pub invert_scroll_h: bool,
    pub invert_scroll_v: bool,
    /// 0 slow, 1 normal, 2 fast.
    pub scroll_speed: u8,
    pub snap_default: bool,
    /// Snap distance in pixels.
    pub snap_px: u8,
    /// Hold the last frame: how long (seconds).
    pub hold_secs: f64,
    /// Speed ramps: how long the change takes (seconds), and the slow-motion speed.
    pub ramp_secs: f64,
    pub ramp_slow: f64,
    pub follow_default: bool,
    /// While playing, holding the Cut area / Highlight / Social key marks what plays.
    pub hold_to_mark: bool,
    /// After a tool is used with the mouse: 0 back to Select (Alt held keeps
    /// it), 1 keep it (Alt held goes back).
    pub tool_keep: u8,
    /// A tool's key pressed while that tool is in hand: 0 does its job at the
    /// playhead (then Select), 1 nothing (the do-it-now keys are set apart).
    pub tool_twice: u8,
    pub filmstrips: bool,
    /// Tools panel layout: flow and wrap (true) or a row per group.
    pub tools_flow: bool,
    /// Default fades (the Fades box remembers them): in, out, curve.
    pub fade_in: f64,
    pub fade_out: f64,
    pub fade_curve: u8,
    pub waveforms: bool,
    /// Waveforms show the clips' effects (off: the file's sound as it is; lighter on slow PCs).
    pub wave_fx: bool,
    /// Track rows: 0 compact, 1 normal, 2 large.
    pub row_size: u8,
    /// Show "A1" / "V1" beside named tracks.
    pub track_ids: bool,
    // Playback
    /// 0..=100
    pub volume: u8,
    /// Audio output device by name ("" = the system default).
    pub audio_device: String,
    pub loop_default: bool,
    // Import
    /// Files with several audio streams: false = the listed ones (`import_tracks`), true = all.
    pub import_all_audio: bool,
    /// The audio tracks ticked at first: numbers (1 = the first audio track)
    /// and / or names ("Microphone"), separated by commas.
    pub import_tracks: String,
    /// Ask with the stream picker for files with several audio streams.
    pub import_ask: bool,
    // Export
    /// 0 High, 1 Medium, 2 Small.
    pub export_quality: u8,
    /// The video format a new export starts with: 0 Automatic (picked for
    /// this PC: see `encpick`), 1 H.264, 2 HEVC, 3 AV1.
    pub export_format: u8,
    /// Index into Export dialog sizes: Sequence, 1080p, 720p, 480p, 4K, Vertical 9:16, Square 1:1, Portrait 4:5.
    pub export_size: u8,
    /// Where a new export starts: 0 the Videos folder, 1 the user's own
    /// folder (`export_dir`: the one last picked with Change... outside an office).
    pub export_folder: u8,
    /// A long export finishing: a chime and the taskbar button flashes.
    pub export_notice: bool,
    /// The folder the last export went to.
    pub export_dir: PathBuf,
    /// Social uploading's post document: 0 PDF, 1 text, 2 both.
    pub post_doc: u8,
    /// Its page size: 0 A4, 1 US Letter.
    pub post_page: u8,
    /// A contents page (links to each platform's part) and bookmarks.
    pub post_contents: bool,
    // Performance
    pub hw_decode: bool,
    /// Exports through the graphics card's encoder (else Tiephoid's own).
    pub hw_encode: bool,
    /// Older PCs: previews skip the decoders' smoothing filters (exports never do).
    pub light_preview: bool,
    /// Draw the interface with the graphics card (OpenGL 2.1); off = on the CPU (next start).
    pub gpu_draw: bool,
    /// Export effects, transitions and layers with the graphics card's shaders (same picture, faster).
    pub gpu_effects: bool,
    /// Preview from proxies when a video has one.
    pub use_proxies: bool,
    /// Soft ceiling for all proxies on this PC (gigabytes). Generation stops before this or when the drive is nearly full.
    pub proxy_cap_gb: f32,
    /// What reading media files found out, kept so they open quickly again (gigabytes).
    pub cache_cap_gb: f32,
    // Quiet times (the active settings) and smooth cuts
    pub quiet_threshold: f32,
    pub quiet_keep: f64,
    pub quiet_min_speech: f64,
    pub quiet_min_quiet: f64,
    pub smooth_cuts: bool,
    /// Transition id, or "*" = a random favourite.
    pub smooth_kind: String,
    pub smooth_dur: f64,
    /// Sound on the cuts: "" none, "*" random favourite, or a file name.
    pub smooth_sound: String,
    /// Level new transition sounds start at (dB).
    pub tr_sound_db: f32,
    // Effects
    /// Starred effects / transitions (ids).
    pub fav_fx: Vec<String>,
    /// New transitions last this long (seconds).
    pub tr_dur: f64,
    // Defaults for new things
    /// New volume zones (menus, the Volume zone tool) start at this level (dB).
    pub zone_db: f32,
    /// Media Library tile size steps (Ctrl+wheel in the library changes it too).
    pub lib_zoom: i32,
    /// Captions over the preview / their lane on the timeline when Tiephoid starts.
    pub cap_show: bool,
    pub cap_timeline: bool,
    /// Areas bar (cut / quiet / review + highlights + socials) when Tiephoid opens.
    pub area_timeline: bool,
    /// Highlight / Social strips on the time ruler when Tiephoid starts (default on).
    pub hl_timeline: bool,
    pub shot_timeline: bool,
    // Captions & Words (see captions::WordLists)
    pub foul_words: Vec<String>,
    pub fine_words: Vec<String>,
    pub retake_phrases: Vec<String>,
    pub filler_words: Vec<String>,
    /// Voice people (stage 2): name + language; channel aliases map labels → id.
    pub voice_people: Vec<VoicePerson>,
    /// Channel label → person id (e.g. "Microphone" and "Mic 1" → same person).
    pub voice_channels: Vec<(String, String)>,
    /// Preferences > Socials: descriptions and links for each platform.
    pub socials: super::social::posts::Defaults,
    /// The speech model transcription uses: a file in the models folder (empty: Standard).
    pub speech_model: String,
    // Keyboard
    pub keys: Keymap,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            theme: "neon_dark".into(),
            offices_dir: String::new(),
            user_name: String::new(),
            ui_scale: 0,
            smooth_text: true,
            smart_panels: true,
            update_check: true,
            tools_on_bar: false,
            common_key: None,
            undo_steps: 200,
            autosave_min: 2,
            recent: Vec::new(),
            recent_folders: Vec::new(),
            project_activity: 0,
            invert_scroll_h: false,
            invert_scroll_v: false,
            scroll_speed: 1,
            snap_default: true,
            snap_px: SNAP_DEFAULT,
            hold_secs: 2.0,
            ramp_secs: 0.6,
            ramp_slow: 0.3,
            follow_default: true,
            hold_to_mark: false,
            tool_keep: 0,
            tool_twice: 0,
            filmstrips: true,
            tools_flow: false,
            fade_in: 0.5,
            fade_out: 0.5,
            fade_curve: 0,
            waveforms: true,
            wave_fx: true,
            row_size: 1,
            track_ids: false,
            volume: 80,
            audio_device: String::new(),
            loop_default: false,
            import_all_audio: false,
            import_tracks: "1".into(),
            import_ask: true,
            export_quality: 0,
            export_format: 0,
            export_size: 0,
            export_folder: 0,
            export_notice: true,
            export_dir: PathBuf::new(),
            post_doc: 0,
            post_page: 0,
            post_contents: true,
            hw_decode: true,
            hw_encode: true,
            light_preview: false,
            gpu_draw: true,
            gpu_effects: true,
            use_proxies: true,
            proxy_cap_gb: 20.0,
            cache_cap_gb: 2.0,
            quiet_threshold: -42.0,
            quiet_keep: 0.6,
            quiet_min_speech: 0.25,
            quiet_min_quiet: 1.0,
            smooth_cuts: false,
            smooth_kind: "*".into(),
            smooth_dur: 0.5,
            smooth_sound: String::new(),
            tr_sound_db: -6.0,
            fav_fx: vec!["dissolve".into(), "dip_black".into(), "a_fade_both".into()],
            tr_dur: 1.0,
            zone_db: -12.0,
            lib_zoom: 0,
            cap_show: true,
            cap_timeline: true,
            area_timeline: true,
            hl_timeline: true,
            shot_timeline: true,
            foul_words: super::captions::WordLists::default().foul,
            fine_words: super::captions::WordLists::default().fine,
            retake_phrases: super::captions::WordLists::default().retake,
            filler_words: super::captions::WordLists::default().filler,
            voice_people: Vec::new(),
            speech_model: String::new(),
            voice_channels: Vec::new(),
            socials: Default::default(),
            keys: Keymap::default(),
        }
    }
}

/// A comma list from the settings file ("a, b*, let me redo that").
fn word_list(v: &str) -> Vec<String> {
    v.split(',').map(super::captions::word_entry).filter(|w| !w.is_empty()).collect()
}

/// The user's Tiephoid settings folder.
/// A test run's own folder (`kind`: config, offices) in the temp folder. The
/// first call of a run removes the folders earlier runs left behind (over
/// ten minutes old, so a run going on beside this one keeps its own).
#[cfg(test)]
pub fn test_dir(kind: &str) -> PathBuf {
    // (Pictures for the website: plain folder names, see content_kit.rs.)
    if let Some(h) = std::env::var_os("TIEPHOID_KIT_HOME") {
        let d = PathBuf::from(h).join(match kind {
            "offices" => "Offices",
            "models" => "Tiephoid\\models",
            _ => "Tiephoid",
        });
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    static SWEPT: std::sync::Once = std::sync::Once::new();
    let tmp = std::env::temp_dir();
    let pid = std::process::id().to_string();
    SWEPT.call_once(|| {
        let Ok(rd) = std::fs::read_dir(&tmp) else { return };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = ["tiephoid-test-config-", "tiephoid-test-offices-"].iter().any(|p| name.starts_with(p));
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 600);
            if ours && !name.ends_with(&format!("-{pid}")) && old {
                let _ = std::fs::remove_dir_all(e.path()); // another run's leftovers: best effort
            }
        }
    });
    tmp.join(format!("tiephoid-test-{kind}-{pid}"))
}

pub fn config_dir() -> Option<PathBuf> {
    // Tests never read or write the user's real settings or autosave.
    #[cfg(test)]
    {
        return Some(test_dir("config"));
    }
    // A portable install keeps them beside the program.
    #[cfg(not(test))]
    if let Some(d) = crate::platform::install::data_beside() {
        return Some(d);
    }
    #[cfg(all(windows, not(test)))]
    {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Tiephoid"))
    }
    #[cfg(all(not(windows), not(test)))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("tiephoid"))
    }
}

/// The settings file (its own type, shown with the gears icon).
pub const PREFS_FILE: &str = "preferences.tiepref";
/// What it was called before 2026-12-14.
pub const OLD_PREFS_FILE: &str = "preferences.cfg";

pub fn prefs_path() -> Option<PathBuf> {
    config_dir().map(|d| d.join(PREFS_FILE))
}

/// Recent folders kept for the file browser.
pub const RECENT_FOLDERS: usize = 8;

impl Prefs {
    /// A folder was used (opened from / saved to): first in the recent list.
    pub fn remember_folder(&mut self, dir: &std::path::Path) {
        let d = dir.to_path_buf();
        self.recent_folders.retain(|r| *r != d);
        self.recent_folders.insert(0, d);
        self.recent_folders.truncate(RECENT_FOLDERS);
    }

    /// Load from the settings file (defaults for anything missing).
    pub fn load() -> Prefs {
        config_dir().map_or_else(Prefs::default, |d| Prefs::load_from(&d))
    }

    /// From settings folder `dir`: preferences.tiepref, or else an earlier
    /// version's preferences.cfg, copied to the new name (the old file
    /// stays, for an older Tiephoid).
    fn load_from(dir: &std::path::Path) -> Prefs {
        let new = dir.join(PREFS_FILE);
        if let Ok(text) = std::fs::read_to_string(&new) {
            return Prefs::from_text(&text);
        }
        match std::fs::read_to_string(dir.join(OLD_PREFS_FILE)) {
            Ok(text) => {
                let _ = crate::app::safe_write::write_atomic(&new, &text); // (read from the old name again next time if this fails)
                Prefs::from_text(&text)
            }
            Err(_) => Prefs::default(),
        }
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let p = prefs_path().ok_or("no settings folder")?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        crate::app::safe_write::write_atomic(&p, self.to_text()).map_err(|e| e.to_string())?;
        Ok(p)
    }

    pub fn from_text(text: &str) -> Prefs {
        let mut p = Prefs::default();
        // Settings from before a key layout change go back to its new defaults once:
        // layout 2 (2026-12-04, left-hand tools), layout 3 (2026-12-18, QWERT / ASDFG / 1234).
        let layout: u32 = text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == "keys.layout").and_then(|(_, v)| v.trim().parse().ok()).unwrap_or(1);
        let kept = |id: &str| {
            layout >= 6
                || (layout == 5 && !CHANGED_IN_LAYOUT_6.contains(&id))
                || (layout == 4 && !CHANGED_IN_LAYOUT_5.contains(&id) && !CHANGED_IN_LAYOUT_6.contains(&id))
                || (layout == 3 && !CHANGED_IN_LAYOUT_4.contains(&id) && !CHANGED_IN_LAYOUT_5.contains(&id) && !CHANGED_IN_LAYOUT_6.contains(&id))
                || (layout < 3 && !(id.starts_with("tool_") || CHANGED_IN_LAYOUT_3.contains(&id)))
        };
        // A phrase list saved before set 2 (1.0.3) gets the phrases that are new since, once.
        let old_words = !text.lines().filter_map(|l| l.split_once('=')).any(|(k, _)| k.trim() == "words.set");
        let b = |v: &str| matches!(v, "true" | "on" | "yes" | "1");
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let num = |max: u64| v.parse::<u64>().ok().filter(|n| *n <= max);
            match k {
                "general.theme" => p.theme = v.to_string(),
                "general.offices_dir" => p.offices_dir = v.to_string(),
                "general.user_name" => p.user_name = v.to_string(),
                "general.ui_scale" => p.ui_scale = num(4).map(|n| n as u8).unwrap_or(p.ui_scale),
                // (The status bar can't be hidden any more: an old setting is ignored.)
                "general.status_bar" => {}
                "general.smooth_text" => p.smooth_text = b(v),
                "general.smart_panels" => p.smart_panels = b(v),
                "general.update_check" => p.update_check = b(v),
                "general.tools_on_bar" => p.tools_on_bar = b(v),
                "keys.common" => p.common_key = key_from(v).filter(|k| COMMON_KEYS.contains(k)),
                "general.undo_steps" => p.undo_steps = num(10_000).map(|n| (n as usize).max(10)).unwrap_or(p.undo_steps),
                "general.autosave_min" => p.autosave_min = num(60).map(|n| n as u8).unwrap_or(p.autosave_min),
                "recent" => {
                    if p.recent.len() < super::project_ops::RECENT_KEEP && !v.is_empty() {
                        p.recent.push(PathBuf::from(v));
                    }
                }
                "recent_folder" => {
                    if p.recent_folders.len() < RECENT_FOLDERS && !v.is_empty() {
                        p.recent_folders.push(PathBuf::from(v));
                    }
                }
                "project_activity" => p.project_activity = v.parse().unwrap_or(0),
                "timeline.invert_scroll_h" => p.invert_scroll_h = b(v),
                "timeline.invert_scroll_v" => p.invert_scroll_v = b(v),
                "timeline.scroll_speed" => p.scroll_speed = num(2).map(|n| n as u8).unwrap_or(p.scroll_speed),
                "timeline.snap_default" => p.snap_default = b(v),
                "timeline.snap_px" => p.snap_px = num(64).map(|n| n as u8).unwrap_or(p.snap_px),
                "timeline.ramp_secs" => p.ramp_secs = v.parse::<f64>().ok().filter(|x| (0.1..=5.0).contains(x)).unwrap_or(p.ramp_secs),
                "timeline.ramp_slow" => p.ramp_slow = v.parse::<f64>().ok().filter(|x| (0.1..=0.9).contains(x)).unwrap_or(p.ramp_slow),
                "timeline.hold_secs" => p.hold_secs = v.parse::<f64>().ok().filter(|x| (0.1..=60.0).contains(x)).unwrap_or(p.hold_secs),
                "timeline.follow_default" => p.follow_default = b(v),
                "timeline.hold_to_mark" => p.hold_to_mark = b(v),
                "timeline.tool_keep" => p.tool_keep = num(1).map(|n| n as u8).unwrap_or(p.tool_keep),
                "keys.tool_twice" => p.tool_twice = num(1).map(|n| n as u8).unwrap_or(p.tool_twice),
                "timeline.filmstrips" => p.filmstrips = b(v),
                // (timeline.tools_flow: the old setting, when Flow was the default: ignored.)
                "timeline.tools_wrap" => p.tools_flow = b(v),
                "audio.fade_in" => p.fade_in = v.parse::<f64>().map(|x| x.clamp(0.0, 30.0)).unwrap_or(p.fade_in),
                "audio.fade_out" => p.fade_out = v.parse::<f64>().map(|x| x.clamp(0.0, 30.0)).unwrap_or(p.fade_out),
                "audio.fade_curve" => p.fade_curve = v.parse::<u8>().map(|x| x.min(3)).unwrap_or(p.fade_curve),
                "timeline.waveforms" => p.waveforms = b(v),
                "timeline.wave_fx" => p.wave_fx = b(v),
                "timeline.row_size" => p.row_size = num(2).map(|n| n as u8).unwrap_or(p.row_size),
                "timeline.track_ids" => p.track_ids = b(v),
                "playback.volume" => p.volume = num(100).map(|n| n as u8).unwrap_or(p.volume),
                "playback.device" => p.audio_device = v.to_string(),
                "playback.loop_default" => p.loop_default = b(v),
                "import.all_audio" => p.import_all_audio = b(v),
                "import.tracks" => p.import_tracks = v.to_string(),
                "import.ask" => p.import_ask = b(v),
                "export.quality" => p.export_quality = num(2).map(|n| n as u8).unwrap_or(p.export_quality),
                "export.format" => p.export_format = num(3).map(|n| n as u8).unwrap_or(p.export_format),
                "export.size" => p.export_size = num(7).map(|n| n as u8).unwrap_or(p.export_size),
                // (older settings files)
                // (The older "export.folder" / "export.to_videos" choices,
                // next to the clip and the last folder used, are gone: Videos.)
                "export.dest" => p.export_folder = num(1).map(|n| n as u8).unwrap_or(p.export_folder),
                "export.notice" => p.export_notice = b(v),
                "export.dir" => p.export_dir = PathBuf::from(v),
                "export.post_doc" => p.post_doc = num(2).map(|n| n as u8).unwrap_or(p.post_doc),
                "export.post_page" => p.post_page = num(1).map(|n| n as u8).unwrap_or(p.post_page),
                "export.post_contents" => p.post_contents = b(v),
                "performance.hw_decode" => p.hw_decode = b(v),
                "performance.hw_encode" => p.hw_encode = b(v),
                "performance.light_preview" => p.light_preview = b(v),
                "performance.gpu_draw" => p.gpu_draw = b(v),
                "performance.gpu_effects" => p.gpu_effects = b(v),
                "performance.use_proxies" => p.use_proxies = b(v),
                "performance.cache_cap_gb" => p.cache_cap_gb = v.parse::<f32>().ok().filter(|x| (0.25..=100.0).contains(x)).unwrap_or(p.cache_cap_gb),
                "performance.proxy_cap_gb" => p.proxy_cap_gb = v.parse::<f32>().ok().filter(|x| (1.0..=500.0).contains(x)).unwrap_or(p.proxy_cap_gb),
                "quiet.threshold_db" => p.quiet_threshold = v.parse::<f32>().ok().filter(|x| (-90.0..=0.0).contains(x)).unwrap_or(p.quiet_threshold),
                "quiet.keep_around" => p.quiet_keep = v.parse::<f64>().ok().filter(|x| (0.0..=5.0).contains(x)).unwrap_or(p.quiet_keep),
                "quiet.min_speech" => p.quiet_min_speech = v.parse::<f64>().ok().filter(|x| (0.0..=5.0).contains(x)).unwrap_or(p.quiet_min_speech),
                "quiet.min_quiet" => p.quiet_min_quiet = v.parse::<f64>().ok().filter(|x| (0.1..=30.0).contains(x)).unwrap_or(p.quiet_min_quiet),
                "quiet.smooth_cuts" => p.smooth_cuts = b(v),
                "quiet.smooth_kind" => p.smooth_kind = if v.is_empty() { "*".into() } else { v.to_string() },
                "quiet.smooth_sound" => p.smooth_sound = v.to_string(),
                "quiet.sound_db" => p.tr_sound_db = v.parse::<f32>().map(|x| x.clamp(-30.0, 6.0)).unwrap_or(p.tr_sound_db),
                "quiet.smooth_dur" => p.smooth_dur = v.parse::<f64>().ok().filter(|x| (0.1..=4.0).contains(x)).unwrap_or(p.smooth_dur),
                "effects.favourites" => p.fav_fx = v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
                "effects.transition_length" => p.tr_dur = v.parse::<f64>().ok().filter(|x| (0.1..=10.0).contains(x)).unwrap_or(p.tr_dur),
                "timeline.zone_db" => p.zone_db = v.parse::<f32>().ok().filter(|x| (-48.0..=12.0).contains(x)).unwrap_or(p.zone_db),
                "library.zoom" => p.lib_zoom = v.parse::<i32>().map(|x| x.clamp(-2, 6)).unwrap_or(p.lib_zoom),
                "captions.show_preview" => p.cap_show = b(v),
                "captions.show_timeline" => p.cap_timeline = b(v),
                "timeline.show_areas" => p.area_timeline = b(v),
                "timeline.show_highlights" => p.hl_timeline = b(v),
                "timeline.show_socials" => p.shot_timeline = b(v),
                "words.foul" => p.foul_words = word_list(v),
                "words.fine" => p.fine_words = word_list(v),
                "words.retake" => {
                    p.retake_phrases = word_list(v);
                    if old_words && !p.retake_phrases.is_empty() {
                        let new: Vec<String> = super::captions::RETAKE_PHRASES_NEW.iter().filter(|w| !p.retake_phrases.iter().any(|o| o == *w)).map(|w| w.to_string()).collect();
                        p.retake_phrases.extend(new);
                    }
                }
                "words.filler" => p.filler_words = word_list(v),
                // (Cut fillers no longer cuts pauses: an old setting is ignored.)
                "words.pause" => {}
                "voice.model" => p.speech_model = v.to_string(),
                k if k.starts_with("social.") => {
                    p.socials.read(k, v);
                }
                "voice.person" => {
                    // id|name|language
                    let parts: Vec<&str> = v.splitn(3, '|').collect();
                    if parts.len() >= 2 {
                        let id = parts[0].trim();
                        let name = parts[1].trim();
                        let language = parts.get(2).map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or("en");
                        if !id.is_empty() && !name.is_empty() && !p.voice_people.iter().any(|x| x.id == id) {
                            p.voice_people.push(VoicePerson {
                                id: id.to_string(),
                                name: name.to_string(),
                                language: language.to_ascii_lowercase(),
                            });
                        }
                    }
                }
                "voice.channel" => {
                    // channel|person_id
                    if let Some((c, id)) = v.split_once('|') {
                        let (c, id) = (c.trim(), id.trim());
                        if !c.is_empty() && !id.is_empty() {
                            p.voice_channels.retain(|(x, _)| !x.eq_ignore_ascii_case(c));
                            p.voice_channels.push((c.to_string(), id.to_string()));
                        }
                    }
                }
                _ => {
                    if let Some(id) = k.strip_prefix("keys.") {
                        if let Some(ci) = CMDS.iter().find(|i| i.id == id && kept(i.id)) {
                            let combos: Vec<Combo> = v.split(',').filter(|s| !s.trim().is_empty()).filter_map(Combo::parse).collect();
                            if let Some((_, cs)) = p.keys.binds.iter_mut().find(|(c, _)| *c == ci.cmd) {
                                *cs = combos;
                            }
                        }
                    }
                }
            }
        }
        // The snap distance's default doubled (layout 7): a saved old default follows.
        if layout < 7 && p.snap_px == 8 {
            p.snap_px = SNAP_DEFAULT;
        }
        p
    }

    pub fn to_text(&self) -> String {
        let mut s = String::from("# Tiephoid preferences (edit in Tiephoid: Options > Preferences)\n");
        let mut kv = |k: &str, v: String| {
            s.push_str(k);
            s.push_str(" = ");
            s.push_str(&v);
            s.push('\n');
        };
        kv("general.theme", self.theme.clone());
        kv("general.offices_dir", self.offices_dir.clone());
        kv("general.user_name", self.user_name.clone());
        kv("general.ui_scale", self.ui_scale.to_string());
        kv("general.smooth_text", self.smooth_text.to_string());
        kv("general.smart_panels", self.smart_panels.to_string());
        kv("general.update_check", self.update_check.to_string());
        kv("general.tools_on_bar", self.tools_on_bar.to_string());
        kv("general.undo_steps", self.undo_steps.to_string());
        kv("general.autosave_min", self.autosave_min.to_string());
        for r in &self.recent {
            kv("recent", r.to_string_lossy().into_owned());
        }
        for r in &self.recent_folders {
            kv("recent_folder", r.to_string_lossy().into_owned());
        }
        kv("project_activity", self.project_activity.to_string());
        kv("timeline.invert_scroll_h", self.invert_scroll_h.to_string());
        kv("timeline.invert_scroll_v", self.invert_scroll_v.to_string());
        kv("timeline.scroll_speed", self.scroll_speed.to_string());
        kv("timeline.snap_default", self.snap_default.to_string());
        kv("timeline.snap_px", self.snap_px.to_string());
        kv("timeline.hold_secs", self.hold_secs.to_string());
        kv("timeline.ramp_secs", self.ramp_secs.to_string());
        kv("timeline.ramp_slow", self.ramp_slow.to_string());
        kv("timeline.follow_default", self.follow_default.to_string());
        kv("timeline.hold_to_mark", self.hold_to_mark.to_string());
        kv("timeline.tool_keep", self.tool_keep.to_string());
        kv("keys.tool_twice", self.tool_twice.to_string());
        kv("timeline.filmstrips", self.filmstrips.to_string());
        kv("timeline.tools_wrap", self.tools_flow.to_string());
        kv("audio.fade_in", self.fade_in.to_string());
        kv("audio.fade_out", self.fade_out.to_string());
        kv("audio.fade_curve", self.fade_curve.to_string());
        kv("timeline.waveforms", self.waveforms.to_string());
        kv("timeline.wave_fx", self.wave_fx.to_string());
        kv("timeline.row_size", self.row_size.to_string());
        kv("timeline.track_ids", self.track_ids.to_string());
        kv("playback.volume", self.volume.to_string());
        kv("playback.device", self.audio_device.clone());
        kv("playback.loop_default", self.loop_default.to_string());
        kv("import.all_audio", self.import_all_audio.to_string());
        kv("import.tracks", self.import_tracks.clone());
        kv("import.ask", self.import_ask.to_string());
        kv("export.quality", self.export_quality.to_string());
        kv("export.format", self.export_format.to_string());
        kv("export.size", self.export_size.to_string());
        kv("export.dest", self.export_folder.to_string());
        kv("export.notice", self.export_notice.to_string());
        kv("export.dir", self.export_dir.to_string_lossy().into_owned());
        kv("export.post_doc", self.post_doc.to_string());
        kv("export.post_page", self.post_page.to_string());
        kv("export.post_contents", self.post_contents.to_string());
        kv("performance.hw_decode", self.hw_decode.to_string());
        kv("performance.hw_encode", self.hw_encode.to_string());
        kv("performance.light_preview", self.light_preview.to_string());
        kv("performance.gpu_draw", self.gpu_draw.to_string());
        kv("performance.gpu_effects", self.gpu_effects.to_string());
        kv("performance.use_proxies", self.use_proxies.to_string());
        kv("performance.proxy_cap_gb", format!("{:.0}", self.proxy_cap_gb));
        kv("performance.cache_cap_gb", format!("{}", self.cache_cap_gb));
        kv("quiet.threshold_db", self.quiet_threshold.to_string());
        kv("quiet.keep_around", self.quiet_keep.to_string());
        kv("quiet.min_speech", self.quiet_min_speech.to_string());
        kv("quiet.min_quiet", self.quiet_min_quiet.to_string());
        kv("quiet.smooth_cuts", self.smooth_cuts.to_string());
        kv("quiet.smooth_kind", self.smooth_kind.clone());
        kv("quiet.smooth_dur", self.smooth_dur.to_string());
        kv("quiet.smooth_sound", self.smooth_sound.clone());
        kv("quiet.sound_db", self.tr_sound_db.to_string());
        kv("effects.favourites", self.fav_fx.join(","));
        kv("effects.transition_length", self.tr_dur.to_string());
        kv("timeline.zone_db", self.zone_db.to_string());
        kv("library.zoom", self.lib_zoom.to_string());
        kv("captions.show_preview", self.cap_show.to_string());
        kv("captions.show_timeline", self.cap_timeline.to_string());
        kv("timeline.show_areas", self.area_timeline.to_string());
        kv("timeline.show_highlights", self.hl_timeline.to_string());
        kv("timeline.show_socials", self.shot_timeline.to_string());
        kv("words.foul", self.foul_words.join(", "));
        kv("words.fine", self.fine_words.join(", "));
        kv("words.retake", self.retake_phrases.join(", "));
        kv("words.set", "2".into());
        kv("words.filler", self.filler_words.join(", "));
        for p in &self.voice_people {
            kv("voice.person", format!("{}|{}|{}", p.id, p.name, p.language));
        }
        for (k, v) in self.socials.to_lines() {
            kv(k, v);
        }
        for (c, id) in &self.voice_channels {
            kv("voice.channel", format!("{c}|{id}"));
        }
        kv("voice.model", self.speech_model.clone());
        kv("keys.layout", KEY_LAYOUT.to_string());
        kv("keys.common", self.common_key.map(key_name).unwrap_or_else(|| "None".into()));
        for (cmd, combos) in &self.keys.binds {
            let list: Vec<String> = combos.iter().map(|c| c.file_label()).collect();
            kv(&format!("keys.{}", info(*cmd).id), list.join(", "));
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_settings_move_to_the_new_file() {
        let dir = std::env::temp_dir().join(format!("tiephoid-test-prefmove-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Prefs::load_from(&dir).theme, Prefs::default().theme, "nothing there: defaults");
        let mut p = Prefs::default();
        p.theme = if p.theme == "neon_light" { "neon_dark".into() } else { "neon_light".into() };
        std::fs::write(dir.join(OLD_PREFS_FILE), p.to_text()).unwrap();
        assert_eq!(Prefs::load_from(&dir).theme, p.theme);
        assert_eq!(std::fs::read_to_string(dir.join(PREFS_FILE)).unwrap(), p.to_text(), "copied to the new name");
        assert!(dir.join(OLD_PREFS_FILE).is_file(), "the old file stays");
        // From now on the new file is read.
        std::fs::write(dir.join(OLD_PREFS_FILE), "theme = something else").unwrap();
        assert_eq!(Prefs::load_from(&dir).theme, p.theme);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn combos_parse_and_print() {
        for s in ["Ctrl+Shift+Z", "Space", "Alt+X", "F1", "Ctrl+,", "Shift+Delete", "Ctrl+Plus"] {
            let c = Combo::parse(s).unwrap_or_else(|| panic!("{s}"));
            assert_eq!(c.label(), s);
        }
        assert!(Combo::parse("Hyper+Q").is_none());
    }

    #[test]
    fn every_default_parses_and_nothing_clashes() {
        let k = Keymap::default();
        for i in CMDS {
            assert_eq!(k.combos(i.cmd).len(), i.defaults.len(), "{}", i.id);
            for c in k.combos(i.cmd) {
                assert_eq!(k.users(c, Some(i.cmd)), Vec::<Cmd>::new(), "{} clashes on {}", i.id, c.label());
            }
        }
    }

    /// Layout 3: Q W E R T / A S D F G H / 1 2 3 4; settings from an older layout
    /// get the new keys for what moved, and keep their other choices.
    #[test]
    fn the_qwert_layout_and_its_move_from_before() {
        let km = Keymap::default();
        let key = |c: Cmd| km.hint(c);
        for (c, k) in [
            (Cmd::ToolSelect, "Q"), (Cmd::ToolSlip, "W"), (Cmd::ToolSocial, "E"), (Cmd::ToolRazor, "S"), (Cmd::ToolDuck, "T"),
            (Cmd::ToolArea, "A"), (Cmd::ToolSpeed, "R"), (Cmd::ToolKeyframe, "D"), (Cmd::ToolCrop, "F"), (Cmd::ToolMarker, "G"), (Cmd::ToolChapter, "Shift+G"), (Cmd::ToolSuggest, "Shift+A"), (Cmd::ToolHighlight, "H"),
            (Cmd::QuietTimes, "1"), (Cmd::Transcribe, "2"), (Cmd::SwitchSubject, "3"), (Cmd::Finish, "4"),
        ] {
            assert_eq!(key(c), k, "{}", info(c).id);
        }
        assert_eq!(key(Cmd::Split), "", "split at the playhead is S twice");
        // Layout 2 settings: the moved keys come back to the new ones, the rest stays.
        let old = Prefs::from_text("keys.layout = 2\nkeys.tool_select = A\nkeys.quiet_times = Q\nkeys.mute = Ctrl+M\n");
        assert_eq!(old.keys.hint(Cmd::ToolSelect), "Q");
        assert_eq!(old.keys.hint(Cmd::QuietTimes), "1");
        assert_eq!(old.keys.hint(Cmd::Mute), "Ctrl+M");
        // Saved as layout 3, read back as it is; the common key too.
        // Layout 3 settings: Razor and Speed swap, the rest stays.
        let l3 = Prefs::from_text("keys.layout = 3\nkeys.tool_razor = R\nkeys.tool_speed = S\nkeys.tool_select = A\n");
        assert_eq!((l3.keys.hint(Cmd::ToolRazor), l3.keys.hint(Cmd::ToolSpeed), l3.keys.hint(Cmd::ToolSelect)), ("S".into(), "R".into(), "A".into()));
        // Layout 4 settings: G moves from Add marker to the Marker tool, Shift+G is the Chapter tool.
        let l4 = Prefs::from_text("keys.layout = 4\nkeys.add_marker = G, Shift+M\nkeys.tool_select = A\n");
        assert_eq!((l4.keys.hint(Cmd::ToolMarker), l4.keys.hint(Cmd::ToolChapter), l4.keys.hint(Cmd::AddMarker)), ("G".into(), "Shift+G".into(), "".into()));
        // Layout 5 settings: Shift+M lets go, Shift+A is Suggest cut; the rest stays.
        let l5 = Prefs::from_text("keys.layout = 5\nkeys.add_marker = Shift+M\nkeys.tool_suggest = \nkeys.tool_select = A\n");
        assert_eq!((l5.keys.hint(Cmd::AddMarker), l5.keys.hint(Cmd::ToolSuggest), l5.keys.hint(Cmd::ToolSelect)), ("".into(), "Shift+A".into(), "A".into()));
        assert_eq!(l4.keys.hint(Cmd::ToolSelect), "A");
        let mut p = Prefs::from_text("keys.layout = 6\nkeys.tool_select = A\n");
        assert_eq!(p.keys.hint(Cmd::ToolSelect), "A");
        p.common_key = Some(Key::F(13));
        let back = Prefs::from_text(&p.to_text());
        assert_eq!(back.keys.hint(Cmd::ToolSelect), "A");
        assert_eq!(back.common_key, Some(Key::F(13)));
        assert_eq!(Prefs::from_text("keys.common = Q\n").common_key, None, "only the offered keys");
        // A tool's key twice: does its job (0) or nothing (1), kept; S for Split kept too.
        p.tool_twice = 1;
        p.keys.add(Cmd::Split, Combo::parse("S").unwrap());
        p.keys.remove(Cmd::ToolRazor, &Combo::parse("S").unwrap());
        p.keys.add(Cmd::ToolRazor, Combo::parse("R").unwrap());
        let back = Prefs::from_text(&p.to_text());
        assert_eq!((back.tool_twice, back.keys.hint(Cmd::Split), back.keys.hint(Cmd::ToolRazor)), (1, "S".into(), "R".into()));
        assert_eq!(Prefs::default().tool_twice, 0);
    }

    #[test]
    fn shortcuts_are_found_by_action_or_key() {
        let km = Keymap::default();
        let found = |q: &str| -> Vec<&str> { CMDS.iter().filter(|ci| key_search(q, ci, km.combos(ci.cmd))).map(|ci| ci.id).collect() };
        // The D key with any modifier (Ctrl+D duplicates, D the Keyframe tool), not Delete or Down.
        assert_eq!(found(":d"), vec!["duplicate", "tool_keyframe"]);
        assert!(found(":down").contains(&"prev_edge") && found(":down").contains(&"prev_marker"));
        assert_eq!(found(":ctrl+down"), vec!["prev_marker"], "one exact combo");
        assert!(found("down arrow").contains(&"prev_edge"), "what people call it");
        assert!(found("arrow").contains(&"frame_back"));
        assert!(found("split").contains(&"split"));
        assert!(found("marker ctrl").contains(&"next_marker"), "every word must fit");
        assert_eq!(found(""), CMDS.iter().map(|c| c.id).collect::<Vec<_>>());
        assert_eq!(Combo::parse("Shift+PageDown").map(|c| c.label()), Some("Shift+PageDown".into()));
    }

    #[test]
    fn word_lists_and_new_defaults_round_trip() {
        let mut p = Prefs::default();
        p.foul_words = vec!["heck".into(), "frick*".into()];
        p.fine_words.clear();
        p.retake_phrases.push("let me redo".into());
        p.zone_db = -6.0;
        p.lib_zoom = 3;
        p.cap_timeline = false;
        let back = Prefs::from_text(&p.to_text());
        assert_eq!(back, p);
        assert!(back.fine_words.is_empty(), "an emptied list stays empty");
        // A phrase list from before: the new phrases once, yours kept.
        let old = Prefs::from_text("words.retake = take two, my own");
        assert!(old.retake_phrases.starts_with(&["take two".into(), "my own".into()]) && old.retake_phrases.contains(&"let's redo".to_string()));
        assert_eq!(Prefs::from_text("words.set = 2\nwords.retake = my own").retake_phrases, ["my own"]);
        // An older settings file (no lists): the built-in ones.
        assert_eq!(Prefs::from_text("general.status_bar = true").foul_words, Prefs::default().foul_words);
    }

    #[test]
    fn voice_people_and_channels_round_trip() {
        let mut p = Prefs::default();
        p.voice_people.push(VoicePerson { id: "p1".into(), name: "Alice".into(), language: "en".into() });
        p.voice_people.push(VoicePerson { id: "p2".into(), name: "Bob".into(), language: "en".into() });
        p.voice_channels.push(("Microphone".into(), "p1".into()));
        p.voice_channels.push(("Mic 1".into(), "p1".into()));
        p.speech_model = "My voice v2.tiem".into();
        let back = Prefs::from_text(&p.to_text());
        assert_eq!(back.voice_people, p.voice_people);
        assert_eq!(back.voice_channels, p.voice_channels);
        assert_eq!(back.speech_model, p.speech_model);
    }

    #[test]
    fn prefs_round_trip_through_text() {
        let mut p = Prefs::default();
        p.invert_scroll_h = true;
        p.snap_px = 12;
        p.audio_device = "Headphones (Arctis 7 Game)".into();
        p.theme = "neon_light".into();
        p.keys.add(Cmd::Split, Combo::parse("Ctrl+K").unwrap());
        p.keys.remove(Cmd::PlayPause, &Combo::parse("K").unwrap());
        let q = Prefs::from_text(&p.to_text());
        assert_eq!(p, q);
        assert_eq!(q.keys.lookup(Key::Char('k'), Mods { ctrl: true, ..Default::default() }), Some(Cmd::Split));
        assert_eq!(q.keys.lookup(Key::Char('k'), Mods::default()), None);
        // broken lines and unknown keys are ignored
        let r = Prefs::from_text("timeline.snap_px = lots\nnonsense\nkeys.nothing = Q\n");
        assert_eq!(r, Prefs::default());
    }
}
