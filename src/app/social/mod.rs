// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Uploading to social platforms straight from the Export window. YouTube
//! first; every other platform gets its own file beside `youtube.rs` and its
//! own rules in `check`.
//!
//! Nothing here runs by itself: Tiephoid goes online only when the user links
//! a channel, removes the link or uploads.

pub mod json;
pub mod link;
pub mod posts;
pub mod youtube;

/// Uploading straight from Tiephoid is set aside (the platforms restrict it,
/// and doing it safely needs servers with security checks): posting is by
/// hand with the post document. The upload code stays, switched off, unless
/// the program is built with TIEPHOID_UPLOADS=1 (build.rs).
pub const OPEN: bool = option_env!("TIEPHOID_UPLOADS_ON").is_some();

/// The platforms' buttons: (name, works yet).
pub const PLATFORMS: [(&str, bool); 4] = [("YouTube", true), ("TikTok", false), ("Instagram", false), ("Facebook", false)];

/// What kind of video it is meant to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Video,
    Short,
}

/// A finished (or planned) video, as a platform sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Facts {
    pub width: usize,
    pub height: usize,
    pub secs: f64,
    pub bytes: f64,
    pub fps: f64,
    /// The sequence's shape differs and isn't cropped: black bars.
    pub bars: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Good,
    /// Worth knowing; it still uploads.
    Note,
    /// It wouldn't work as meant: not started.
    Stop,
}

/// Longest Short: 3 minutes (YouTube, since 15 October 2024).
pub const SHORT_SECS: f64 = 180.0;
/// Longest without a verified phone number, and longest at all.
const UNVERIFIED_SECS: f64 = 15.0 * 60.0;
const LONGEST_SECS: f64 = 12.0 * 3600.0;
const LARGEST: f64 = 256.0 * (1u64 << 30) as f64;

/// How `f` fits YouTube's rules for `kind` (checked 2026-12-21).
pub fn check(kind: Kind, f: &Facts) -> Vec<(Level, String)> {
    let mut v = Vec::new();
    let tall = f.height >= f.width;
    // (A last frame past the end doesn't make it too long.)
    let short_enough = f.secs <= SHORT_SECS + 0.1;
    let len = |s: f64| format!("{}:{:02}", s.round() as u64 / 60, s.round() as u64 % 60);
    match kind {
        Kind::Short => {
            v.push(if tall { (Level::Good, format!("Shape {}x{}: vertical or square, as a Short needs.", f.width, f.height)) } else { (Level::Stop, format!("A Short has to be vertical or square; this is {}x{}.", f.width, f.height)) });
            v.push(if short_enough { (Level::Good, format!("Length {}: a Short can be up to 3:00.", len(f.secs))) } else { (Level::Stop, format!("A Short can be up to 3:00; this is {}. Shorten it or pick a Social range.", len(f.secs))) });
            if short_enough && f.secs > 60.0 {
                v.push((Level::Note, "Over 1:00: YouTube blocks a Short this long if someone else's music in it is claimed.".into()));
            }
        }
        Kind::Video => {
            if tall && short_enough {
                v.push((Level::Note, "Vertical or square and up to 3:00: YouTube will show this as a Short.".into()));
            }
            if f.secs > LONGEST_SECS {
                v.push((Level::Stop, "YouTube takes videos of up to 12 hours.".into()));
            } else if f.secs > UNVERIFIED_SECS {
                v.push((Level::Note, "Over 15 minutes: YouTube only takes it from channels with a verified phone number.".into()));
            } else {
                v.push((Level::Good, format!("Length {}.", len(f.secs))));
            }
        }
    }
    if f.bytes > LARGEST {
        v.push((Level::Stop, "YouTube takes files of up to 256 GB.".into()));
    }
    if f.width.min(f.height) < 720 {
        v.push((Level::Note, format!("{}x{} is small: it will look soft. 1080p or more looks better.", f.width, f.height)));
    }
    if f.bars {
        v.push((Level::Note, "Black bars will be part of the picture. Fill the frame in Exporting to crop instead.".into()));
    }
    if f.fps > 60.5 {
        v.push((Level::Note, "YouTube plays up to 60 pictures a second.".into()));
    }
    v
}

/// TikTok: uploads up to 60 minutes (some accounts still 10); Instagram
/// Reels up to 20 minutes (some accounts still 3, and over 3 only followers
/// see them); Facebook Reels: no length limit, 4 GB the usual file limit
/// (checked 2026-12-23).
const TIKTOK_SECS: f64 = 3600.0;
const TIKTOK_EVERYONE_SECS: f64 = 600.0;
const INSTAGRAM_SECS: f64 = 20.0 * 60.0;
const INSTAGRAM_REACH_SECS: f64 = 180.0;
const FACEBOOK_BYTES: f64 = 4.0 * (1u64 << 30) as f64;

/// How `f` fits platform `p`'s rules (`PLATFORMS` order); `tall` on YouTube
/// makes it a Short.
pub fn check_on(p: usize, tall: bool, f: &Facts) -> Vec<(Level, String)> {
    if p == 0 {
        return check(if tall { Kind::Short } else { Kind::Video }, f);
    }
    let len = |s: f64| {
        let s = s.round() as u64;
        if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
    };
    let mut v = Vec::new();
    match p {
        1 => {
            if f.secs > TIKTOK_SECS + 0.1 {
                v.push((Level::Stop, format!("TikTok takes uploads of up to 60 minutes; this is {}.", len(f.secs))));
            } else if f.secs > TIKTOK_EVERYONE_SECS + 0.1 {
                v.push((Level::Note, format!("Length {}: over 10 minutes, which some TikTok accounts can't upload yet.", len(f.secs))));
            } else {
                v.push((Level::Good, format!("Length {}: TikTok takes it.", len(f.secs))));
            }
        }
        2 => {
            if f.secs > INSTAGRAM_SECS + 0.1 {
                v.push((Level::Stop, format!("An Instagram Reel can be up to 20 minutes; this is {}.", len(f.secs))));
            } else if f.secs > INSTAGRAM_REACH_SECS + 0.1 {
                v.push((Level::Note, format!("Length {}: over 3:00 Instagram shows the Reel only to your followers, and some accounts can't post it yet.", len(f.secs))));
            } else {
                v.push((Level::Good, format!("Length {}: Instagram takes it as a Reel.", len(f.secs))));
            }
        }
        _ => {
            v.push((Level::Good, format!("Length {}: Facebook takes it.", len(f.secs))));
            if f.bytes > FACEBOOK_BYTES {
                v.push((Level::Note, "Over 4 GB: Facebook may refuse a file this large. Pick a lower quality.".into()));
            }
        }
    }
    if f.width.min(f.height) < 720 {
        v.push((Level::Note, format!("{}x{} is small: it will look soft. 1080p or more looks better.", f.width, f.height)));
    }
    if f.bars {
        v.push((Level::Note, "Black bars will be part of the picture. Fill the frame in Exporting to crop instead.".into()));
    }
    if f.fps > 60.5 {
        v.push((Level::Note, "Phones and these sites play up to 60 pictures a second.".into()));
    }
    v
}

/// Text from outside as one plain line of at most `max` characters: no tags,
/// line breaks or control characters.
pub fn clean_line(s: &str, max: usize) -> String {
    let mut tag = false;
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            _ if tag => {}
            // (Also the marks that turn text round and could make it read as something else.)
            c if c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') => o.push(' '),
            c => o.push(c),
        }
    }
    let o = o.split_whitespace().collect::<Vec<_>>().join(" ");
    if o.chars().count() > max {
        return o.chars().take(max.saturating_sub(3)).collect::<String>() + "...";
    }
    o
}

/// A title to start from, out of a project's or file's name: "beach_trip-final
/// v2_export" gives "Beach trip final v2".
pub fn title_from(name: &str) -> String {
    let mut n = name.trim();
    for tail in ["_export", " export"] {
        n = n.strip_suffix(tail).unwrap_or(n);
    }
    let t = clean_line(&n.replace(['_', '-'], " "), youtube::MAX_TITLE);
    let mut c = t.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: Facts = Facts { width: 1920, height: 1080, secs: 100.0, bytes: 1e8, fps: 30.0, bars: false };

    #[test]
    fn shorts_and_videos_follow_youtubes_rules() {
        let worst = |k, f: Facts| check(k, &f).iter().map(|c| c.0).max_by_key(|l| *l as u8).unwrap();
        let tall = Facts { width: 1080, height: 1920, secs: 45.0, ..HD };
        assert_eq!(worst(Kind::Short, tall), Level::Good);
        assert_eq!(worst(Kind::Short, Facts { width: 1080, height: 1080, ..tall }), Level::Good);
        assert_eq!(worst(Kind::Short, Facts { secs: 180.0, ..tall }), Level::Note);
        assert_eq!(worst(Kind::Short, Facts { secs: 181.0, ..tall }), Level::Stop);
        assert_eq!(worst(Kind::Short, HD), Level::Stop);
        assert_eq!(worst(Kind::Video, HD), Level::Good);
        assert_eq!(worst(Kind::Video, tall), Level::Note);
        assert_eq!(worst(Kind::Video, Facts { secs: 1000.0, ..HD }), Level::Note);
        assert_eq!(worst(Kind::Video, Facts { secs: 43_300.0, ..HD }), Level::Stop);
        assert_eq!(worst(Kind::Video, Facts { bytes: 3e11, ..HD }), Level::Stop);
        assert_eq!(worst(Kind::Video, Facts { bars: true, ..HD }), Level::Note);
    }

    #[test]
    fn every_platform_checks_its_own_length() {
        use super::{check_on, Facts, Level};
        let f = |secs: f64| Facts { width: 1080, height: 1920, secs, bytes: 1e6, fps: 30.0, bars: false };
        let worst = |p: usize, tall: bool, secs: f64| check_on(p, tall, &f(secs)).iter().map(|c| c.0).max_by_key(|l| *l as u8).unwrap();
        // Three minutes and a few frames: a YouTube Short is too long, a vertical video is fine.
        assert_eq!(worst(0, true, 180.4), Level::Stop);
        assert_ne!(worst(0, false, 180.4), Level::Stop);
        // TikTok: fine to 10 minutes, a note to 60, then too long.
        assert_eq!(worst(1, true, 180.4), Level::Good);
        assert_eq!(worst(1, true, 900.0), Level::Note);
        assert_eq!(worst(1, true, 3700.0), Level::Stop);
        // Instagram: a note past 3:00, too long past 20 minutes.
        assert_eq!(worst(2, true, 180.0), Level::Good);
        assert_eq!(worst(2, true, 181.0), Level::Note);
        assert_eq!(worst(2, true, 1300.0), Level::Stop);
        // Facebook: no length limit.
        assert_eq!(worst(3, false, 5.0 * 3600.0), Level::Good);
    }

    #[test]
    fn names_become_titles_and_outside_text_is_plain() {
        assert_eq!(title_from("beach_trip-final v2_export"), "Beach trip final v2");
        assert_eq!(title_from(""), "");
        assert_eq!(clean_line("The <code>part</code>\nis\u{202e} wrong", 80), "The part is wrong");
        assert_eq!(clean_line(&"x".repeat(50), 10).chars().count(), 10);
    }
}
