// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Colour themes: Neon Dark (the default) and Neon Light. Both follow the same
//! rules: every outline at rest fades green -> orange across its own width
//! (see `Canvas::outline_fade`); hovered, pressed and selected outlines are the
//! fade inverted (orange -> green); main actions are solid green with dark
//! text; toggles that are on are solid green, off ones faint orange.

use crate::gfx::rgb;
use std::sync::atomic::{AtomicU8, Ordering};

pub struct Theme {
    /// Shown in Preferences and saved in the settings.
    pub name: &'static str,
    pub id: &'static str,
    pub dark: bool,
    /// Behind the panels (the gaps between them).
    pub app_bg: u32,
    pub panel: u32,
    /// Lists, text boxes and wells inside a panel.
    pub panel_alt: u32,
    pub panel_header: u32,
    /// Plain dividing lines.
    pub border: u32,
    pub tab_hover: u32,
    pub tab_active: u32,
    pub menu_bar: u32,
    pub menu_bg: u32,
    pub menu_hover: u32,
    pub text: u32,
    pub text_dim: u32,
    pub text_faint: u32,
    /// The neon green: outlines at rest, main actions, things that are on.
    pub accent: u32,
    pub accent_hover: u32,
    /// Deep green: selected rows and pressed main actions.
    pub accent_dim: u32,
    /// The neon orange: the other end of the fade, hovered / pressed outlines.
    pub orange: u32,
    /// Text and icons on solid green.
    pub on_accent: u32,
    pub button: u32,
    pub button_hover: u32,
    pub button_press: u32,
    pub splitter_hover: u32,
    pub playhead: u32,
    pub monitor_bg: u32,
    pub video_clip: u32,
    /// Timeline lanes (alternating) and the ruler.
    pub lane: u32,
    pub lane_alt: u32,
    pub meter_low: u32,
    pub meter_mid: u32,
    pub meter_high: u32,
    /// Missing media: the red hatch on its clips and the X in the library.
    pub offline: u32,
    pub drop_zone: u32,
    /// Strength (alpha) of drop shadows under menus and windows.
    pub shadow: u8,
    // Timeline marks and messages. On clips they keep the same colour in both
    // themes (clips look alike); text on panels gets deeper tones on white.
    /// Messages that something failed (on a panel).
    pub warn_text: u32,
    /// Messages to take care (unsaved changes, already used).
    pub caution_text: u32,
    /// Messages that something worked.
    pub ok_text: u32,
    /// Hovered buttons that close or delete (window close, x).
    pub danger: u32,
    /// Close boxes at rest: a soft red, clear without shouting (hovered: `danger`).
    pub close: u32,
    /// Dark text on light marks (captions, solo).
    pub dark_ink: u32,
    /// Light ink over clips and marks: hot handles, selected outlines.
    pub clip_ink: u32,
    /// Volume zone line and points.
    pub zone_volume: u32,
    /// Speed zone line and points.
    pub zone_speed: u32,
    /// Keyframe diamonds and fade handles (orange / normal lane).
    pub keyframe: u32,
    /// Social (blue) keyframe diamonds — Vertical / Zoom tracking for shots.
    pub keyframe_social: u32,
    /// Areas to cut.
    pub mark_area: u32,
    /// An area mark under the pointer.
    pub mark_area_hot: u32,
    /// Highlights.
    pub mark_highlight: u32,
    /// Dark edge / resting trash face on a highlight strip (sits on the yellow).
    pub mark_highlight_edge: u32,
    /// Ducking.
    pub mark_duck: u32,
    /// Recommended cut (pink; open / not yet confirmed).
    pub mark_suggest: u32,
    /// Confirmed cut (red).
    pub mark_should_cut: u32,
    /// Quiet times.
    pub mark_quiet: u32,
    /// Title clips.
    pub title_clip: u32,
    /// Caption blocks (the one playing: caption_now).
    pub caption_clip: u32,
    pub caption_now: u32,
    /// Solo on.
    pub solo: u32,
    /// Mute on.
    pub mute: u32,
    /// Track header tags: voice, captions, linked, independent.
    pub tag_voice: u32,
    pub tag_captions: u32,
    pub tag_linked: u32,
    pub tag_free: u32,
    /// Corner "fx" tag on a video clip that has effects / transform / keys.
    pub tag_fx_video: u32,
    /// Corner "fx" tag on an audio clip that has audio effects.
    pub tag_fx_audio: u32,
    /// Multicam / sync groups: sound and picture.
    pub group_audio: u32,
    pub group_video: u32,
    /// Ruler markers: editor notes, fouls, retakes, chapters.
    pub marker_editor: u32,
    pub marker_foul: u32,
    pub marker_retake: u32,
    pub marker_chapter: u32,
}

/// The social platforms' buttons (as in `social::PLATFORMS`): each platform's
/// own colour, the same in both themes, dark enough for white words on it.
pub const PLATFORM_COLORS: [u32; 4] = [rgb(0xd9, 0x00, 0x00), rgb(0x10, 0x10, 0x12), rgb(0xc1, 0x35, 0x84), rgb(0x16, 0x68, 0xd6)];
/// The words and icon on them.
pub const PLATFORM_INK: u32 = rgb(0xff, 0xff, 0xff);

pub static NEON_DARK: Theme = Theme {
    name: "Neon Dark",
    id: "neon_dark",
    dark: true,
    app_bg: rgb(0x0a, 0x0b, 0x0c),
    panel: rgb(0x12, 0x14, 0x16),
    panel_alt: rgb(0x0c, 0x0e, 0x0f),
    panel_header: rgb(0x18, 0x1b, 0x1e),
    border: rgb(0x2a, 0x30, 0x33),
    tab_hover: rgb(0x1f, 0x3a, 0x2a),
    tab_active: rgb(0x26, 0x2b, 0x2f),
    menu_bar: rgb(0x0a, 0x0b, 0x0c),
    menu_bg: rgb(0x18, 0x1b, 0x1e),
    menu_hover: rgb(0x1f, 0x3a, 0x2a),
    text: rgb(0xf2, 0xf5, 0xf2),
    text_dim: rgb(0xc2, 0xca, 0xc4),
    text_faint: rgb(0x8b, 0x94, 0x8e),
    accent: rgb(0x39, 0xff, 0x6a),
    accent_hover: rgb(0x8a, 0xff, 0xa8),
    accent_dim: rgb(0x1f, 0x6b, 0x3a),
    orange: rgb(0xff, 0x8c, 0x1a),
    on_accent: rgb(0x08, 0x1a, 0x0e),
    button: rgb(0x26, 0x2b, 0x2f),
    button_hover: rgb(0x1f, 0x3a, 0x2a),
    button_press: rgb(0x2e, 0x5a, 0x3e),
    splitter_hover: rgb(0x39, 0xff, 0x6a),
    playhead: rgb(0xc0, 0x4d, 0xff),
    monitor_bg: rgb(0x12, 0x14, 0x16),
    video_clip: rgb(0x5a, 0x9b, 0xff),
    lane: rgb(0x10, 0x12, 0x14),
    lane_alt: rgb(0x15, 0x18, 0x1a),
    meter_low: rgb(0x39, 0xd8, 0x64),
    meter_mid: rgb(0xe6, 0xc8, 0x3c),
    meter_high: rgb(0xeb, 0x46, 0x3c),
    offline: rgb(0xff, 0x30, 0x30),
    drop_zone: rgb(0x39, 0xff, 0x6a),
    shadow: 160,
    warn_text: rgb(240, 110, 110),
    caution_text: rgb(240, 170, 80),
    ok_text: rgb(120, 220, 140),
    danger: rgb(196, 43, 28),
    close: rgb(146, 54, 48),
    dark_ink: rgb(20, 20, 24),
    clip_ink: rgb(255, 255, 255),
    zone_volume: rgb(110, 200, 255),
    zone_speed: rgb(255, 170, 60),
    keyframe: rgb(255, 210, 80),
    keyframe_social: rgb(70, 160, 255),
    mark_area: rgb(230, 70, 80),
    mark_area_hot: rgb(255, 90, 90),
    mark_highlight: rgb(250, 210, 60),
    mark_highlight_edge: rgb(120, 90, 0),
    mark_duck: rgb(255, 200, 70),
    // Pink recommended cut — distinct from socials light blue.
    mark_suggest: rgb(255, 120, 180),
    // Red confirmed cut — distinct from quiet orange and socials blue.
    mark_should_cut: rgb(230, 55, 55),
    mark_quiet: rgb(245, 140, 50),
    title_clip: rgb(150, 110, 230),
    caption_clip: rgb(235, 235, 245),
    caption_now: rgb(255, 236, 160),
    solo: rgb(240, 180, 40),
    mute: rgb(210, 70, 60),
    tag_voice: rgb(90, 200, 120),
    tag_captions: rgb(110, 160, 240),
    tag_linked: rgb(150, 150, 160),
    tag_free: rgb(230, 170, 60),
    tag_fx_video: rgb(40, 150, 200),
    tag_fx_audio: rgb(150, 90, 220),
    group_audio: rgb(255, 165, 60),
    group_video: rgb(200, 120, 255),
    marker_editor: rgb(240, 180, 40),
    marker_foul: rgb(235, 70, 70),
    marker_retake: rgb(40, 205, 225),
    marker_chapter: rgb(90, 200, 120),
};

/// Deeper tones so the green and orange still stand out on white.
pub static NEON_LIGHT: Theme = Theme {
    name: "Neon Light",
    id: "neon_light",
    dark: false,
    app_bg: rgb(0xdd, 0xe1, 0xde),
    panel: rgb(0xf4, 0xf5, 0xf4),
    panel_alt: rgb(0xff, 0xff, 0xff),
    panel_header: rgb(0xe8, 0xeb, 0xe9),
    border: rgb(0xc8, 0xcf, 0xca),
    tab_hover: rgb(0xe3, 0xf7, 0xe9),
    tab_active: rgb(0xff, 0xff, 0xff),
    menu_bar: rgb(0xdd, 0xe1, 0xde),
    menu_bg: rgb(0xff, 0xff, 0xff),
    menu_hover: rgb(0xd6, 0xf2, 0xdf),
    text: rgb(0x10, 0x12, 0x10),
    text_dim: rgb(0x3a, 0x42, 0x3c),
    text_faint: rgb(0x6c, 0x75, 0x6f),
    accent: rgb(0x00, 0xa8, 0x3a),
    accent_hover: rgb(0x00, 0xc4, 0x45),
    accent_dim: rgb(0xa8, 0xe6, 0xbd),
    orange: rgb(0xe0, 0x62, 0x00),
    on_accent: rgb(0x04, 0x14, 0x08),
    // Flat look: a light grey, so buttons stand apart from the panels without an outline.
    button: if crate::ui::FLAT { rgb(0xe4, 0xe8, 0xe5) } else { rgb(0xff, 0xff, 0xff) },
    button_hover: rgb(0xe3, 0xf7, 0xe9),
    button_press: rgb(0xc6, 0xee, 0xd2),
    splitter_hover: rgb(0x00, 0xa8, 0x3a),
    playhead: rgb(0xa0, 0x20, 0xe0),
    monitor_bg: rgb(0xf4, 0xf5, 0xf4),
    video_clip: rgb(0x3a, 0x7b, 0xe0),
    lane: rgb(0xec, 0xee, 0xec),
    lane_alt: rgb(0xe4, 0xe7, 0xe5),
    meter_low: rgb(0x1f, 0xb0, 0x4c),
    meter_mid: rgb(0xd0, 0xa8, 0x1c),
    meter_high: rgb(0xd8, 0x34, 0x2c),
    offline: rgb(0xe0, 0x18, 0x18),
    drop_zone: rgb(0x00, 0xa8, 0x3a),
    shadow: 60,
    warn_text: rgb(200, 42, 42),
    caution_text: rgb(176, 98, 0),
    ok_text: rgb(26, 138, 60),
    danger: rgb(196, 43, 28),
    close: rgb(216, 98, 88),
    dark_ink: rgb(20, 20, 24),
    clip_ink: rgb(255, 255, 255),
    zone_volume: rgb(110, 200, 255),
    zone_speed: rgb(255, 170, 60),
    keyframe: rgb(255, 210, 80),
    keyframe_social: rgb(40, 120, 220),
    mark_area: rgb(230, 70, 80),
    mark_area_hot: rgb(255, 90, 90),
    mark_highlight: rgb(250, 210, 60),
    mark_highlight_edge: rgb(120, 90, 0),
    mark_duck: rgb(255, 200, 70),
    // Pink recommended cut — distinct from socials light blue.
    mark_suggest: rgb(220, 70, 140),
    // Red confirmed cut — distinct from quiet orange and socials blue.
    mark_should_cut: rgb(200, 36, 36),
    mark_quiet: rgb(245, 140, 50),
    title_clip: rgb(150, 110, 230),
    caption_clip: rgb(235, 235, 245),
    caption_now: rgb(255, 236, 160),
    solo: rgb(240, 180, 40),
    mute: rgb(210, 70, 60),
    tag_voice: rgb(31, 154, 74),
    tag_captions: rgb(42, 106, 208),
    tag_linked: rgb(112, 116, 128),
    tag_free: rgb(192, 122, 0),
    tag_fx_video: rgb(40, 150, 200),
    tag_fx_audio: rgb(150, 90, 220),
    group_audio: rgb(255, 165, 60),
    group_video: rgb(200, 120, 255),
    marker_editor: rgb(240, 180, 40),
    marker_foul: rgb(235, 70, 70),
    marker_retake: rgb(40, 205, 225),
    marker_chapter: rgb(90, 200, 120),
};

pub static THEMES: [&Theme; 2] = [&NEON_DARK, &NEON_LIGHT];

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// The theme in use.
pub fn current() -> &'static Theme {
    THEMES[(CURRENT.load(Ordering::Relaxed) as usize).min(THEMES.len() - 1)]
}

/// Use the theme with this id (unknown ids: Neon Dark).
pub fn set(id: &str) {
    let i = THEMES.iter().position(|t| t.id == id).unwrap_or(0);
    CURRENT.store(i as u8, Ordering::Relaxed);
}

/// The default theme under its short name (tests draw with it).
#[cfg(test)]
pub use self::NEON_DARK as DARK;
