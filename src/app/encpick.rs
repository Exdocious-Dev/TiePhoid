// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The export format picked for this PC.
//!
//! Every start, Windows is asked which encoders the graphics card has (a
//! list only: nothing is encoded, it takes milliseconds). From it the export
//! format is picked when Preferences > Export > Format is Automatic:
//! AV1 where the card can make it (about half the size of H.264 at the same
//! look: Intel Arc, NVIDIA RTX 40 and later, AMD RX 7000 and later),
//! otherwise H.264 (the card's encoder, or Tiephoid's own: plays everywhere).
//! Socials are H.264 whatever the PC has (every app and phone takes it).
//! HEVC is never picked by itself: many PCs need an add-on to play it.
//!
//! A card can list an encoder that then fails or hangs, so the first time a
//! hardware format is used, the export first makes half a second of a small
//! picture with it. If that fails it goes on in H.264 and says so; the
//! result is kept (export-check.txt in the settings folder) for as long as
//! the card's encoders are the same, so the trial happens once per PC.

use crate::platform::hwenc::{EncodeSettings, Mp4Writer, VideoCodec};

/// The card's encoders (friendly names): what the checks are kept against.
fn fingerprint() -> String {
    let mut v: Vec<String> = crate::platform::hardware_codecs().into_iter().filter(|(w, _)| w.ends_with("encoder")).map(|(w, n)| format!("{w}: {n}")).collect();
    v.sort();
    v.join(" | ")
}

/// The card's encoder for `codec`, by its name (e.g. "Intel® Hardware AV1 Encoder MFT").
fn encoder_name(codec: VideoCodec) -> Option<String> {
    let want = match codec {
        VideoCodec::H264 => "H.264 encoder",
        VideoCodec::Hevc => "HEVC encoder",
        VideoCodec::Av1 => "AV1 encoder",
    };
    crate::platform::hardware_codecs().into_iter().find(|(w, _)| w == want).map(|(_, n)| n)
}

/// Whose card an encoder's name says it is.
fn maker(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.contains("intel") {
        "Intel"
    } else if n.contains("nvidia") {
        "NVIDIA"
    } else if n.contains("amd") || n.contains("radeon") || n.contains("ati ") {
        "AMD"
    } else if n.contains("qualcomm") {
        "Qualcomm"
    } else {
        "the graphics card's"
    }
}

/// The format Automatic picks: H.264 for socials; else AV1 where the card can
/// make it (and the trial, if one was made, worked), else H.264. `hw`: exports
/// may use the graphics card (Preferences > Performance).
pub fn auto_codec(social: bool, hw: bool) -> VideoCodec {
    if social || !hw {
        return VideoCodec::H264;
    }
    if VideoCodec::Av1.available() && checked(VideoCodec::Av1) != Some(false) {
        VideoCodec::Av1
    } else {
        VideoCodec::H264
    }
}

/// Why Automatic picks what it picks, in words (for Preferences and the Export window).
pub fn why(social: bool, hw: bool) -> String {
    match auto_codec(social, hw) {
        _ if social => "H.264 for Socials: every app and phone plays it".into(),
        _ if !hw => "H.264 by Tiephoid's own encoder (the graphics card isn't used for exports: Preferences > Performance)".into(),
        VideoCodec::Av1 => {
            let who = encoder_name(VideoCodec::Av1).map(|n| maker(&n)).unwrap_or("the graphics card's");
            format!("AV1 with the {who} encoder: about half the size of H.264 at the same look")
        }
        _ => match (encoder_name(VideoCodec::H264), checked(VideoCodec::Av1)) {
            (_, Some(false)) => "H.264: this PC lists an AV1 encoder but it didn't work in a trial".into(),
            (Some(n), _) => format!("H.264 with the {} encoder (this PC has no AV1 encoder)", maker(&n)),
            (None, _) => "H.264 by Tiephoid's own encoder (this PC has no video encoder on its graphics card)".into(),
        },
    }
}

fn check_file() -> Option<std::path::PathBuf> {
    super::prefs::config_dir().map(|d| d.join("export-check.txt"))
}

/// What the trials found, while the card's encoders are the same: (format, worked, why not).
fn read_checks() -> Vec<(String, bool, String)> {
    let Some(t) = check_file().and_then(|f| std::fs::read_to_string(f).ok()) else { return Vec::new() };
    let mut lines = t.lines();
    if lines.next() != Some(fingerprint().as_str()) {
        return Vec::new(); // another card or driver: try again
    }
    lines
        .filter_map(|l| {
            let mut p = l.splitn(3, '\t');
            let (c, ok, why) = (p.next()?, p.next()?, p.next().unwrap_or(""));
            Some((c.to_string(), ok == "ok", why.to_string()))
        })
        .collect()
}

fn write_check(codec: VideoCodec, res: &Result<(), String>) {
    let Some(f) = check_file() else { return };
    let mut v: Vec<(String, bool, String)> = read_checks().into_iter().filter(|c| c.0 != codec.label()).collect();
    v.push((codec.label().to_string(), res.is_ok(), res.as_ref().err().cloned().unwrap_or_default().replace(['\t', '\n'], " ")));
    let mut t = fingerprint();
    for (c, ok, why) in v {
        t += &format!("\n{c}\t{}\t{why}", if ok { "ok" } else { "fail" });
    }
    let _ = std::fs::write(f, t);
}

/// Whether `codec` worked in a trial on this PC (None: not tried yet).
pub fn checked(codec: VideoCodec) -> Option<bool> {
    read_checks().into_iter().find(|c| c.0 == codec.label()).map(|c| c.1)
}

/// Makes half a second of a small grey picture with the card's encoder for
/// `codec` (a file of a few kilobytes in the temp folder, deleted after).
/// Gives up after 20 seconds (a driver that hangs).
pub fn trial(codec: VideoCodec) -> Result<(), String> {
    let dir = std::env::temp_dir();
    let out = dir.join(format!("tiephoid-export-check-{}.mp4", std::process::id()));
    let (tx, rx) = std::sync::mpsc::channel();
    let path = out.clone();
    let started = std::thread::Builder::new().name("tiephoid-export-check".into()).spawn(move || {
        let r = (|| {
            let (w, h) = (640usize, 360usize);
            let s = EncodeSettings { width: w, height: h, fps_num: 30, fps_den: 1, video_bitrate: codec.bitrate_for(1_000_000), audio_bitrate: 128_000, audio: false, codec, own_encoder: false, sound_names: Vec::new() };
            let mut wr = Mp4Writer::create(&path, &s)?;
            if !wr.using_hardware() {
                return Err("the graphics card's encoder didn't start".to_string());
            }
            let mut frame = vec![128u8; w * h * 3 / 2];
            for n in 0..15u64 {
                // (A moving bar: an encoder that only copes with still pictures shows here.)
                for y in 0..h {
                    for x in 0..w {
                        frame[y * w + x] = if (x + n as usize * 16) % 160 < 40 { 220 } else { 60 };
                    }
                }
                wr.video(&frame, n)?;
            }
            wr.finish()?;
            let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if len < 200 {
                return Err("the encoder wrote nothing".into());
            }
            let info = crate::media::probe(&path).map_err(|e| format!("the trial file doesn't read back: {e}"))?;
            if info.video().is_none() {
                return Err("the trial file has no picture".into());
            }
            Ok(())
        })();
        let _ = tx.send(r);
    });
    if let Err(e) = started {
        return Err(e.to_string());
    }
    let r = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap_or_else(|_| Err("the encoder didn't answer (20 s)".into()));
    let _ = std::fs::remove_file(&out);
    r
}

/// Before an export in `codec` on the graphics card: Ok when it worked here
/// before (or now, in a trial made this once); Err(why) when it doesn't
/// work on this PC. H.264 is never tried (Tiephoid's own encoder is behind it).
pub fn ensure(codec: VideoCodec) -> Result<(), String> {
    if codec == VideoCodec::H264 {
        return Ok(());
    }
    if let Some(c) = read_checks().into_iter().find(|c| c.0 == codec.label()) {
        return if c.1 { Ok(()) } else { Err(c.2) };
    }
    // (Tests never use the graphics card unless asked.)
    if cfg!(test) && std::env::var_os("TIEPHOID_ENC_TRIAL").is_none() {
        return Ok(());
    }
    let r = trial(codec);
    write_check(codec, &r);
    r
}

/// A heavy video (above 1080p, or 1080p above 45 fps) in a format this PC's
/// graphics card can't decode (or with decoding by the card off) plays
/// through Tiephoid's own decoder: smooth for most files, but heavy ones
/// edit better from a proxy. What to say on importing it (None: nothing).
pub fn import_note(info: &crate::media::MediaInfo, hw_decode: bool) -> Option<String> {
    use crate::media::Codec;
    let v = info.video()?;
    let (what, dec) = match v.codec {
        Codec::H264 => ("H.264", "H.264 decoder"),
        Codec::Hevc => ("HEVC", "HEVC decoder"),
        Codec::Av1 => ("AV1", "AV1 decoder"),
        Codec::Vp9 => ("VP9", ""),
        Codec::Vp8 => ("VP8", ""),
        Codec::ProRes => ("ProRes", ""),
        _ => return None,
    };
    let px = v.width as u64 * v.height as u64;
    let heavy = px > 1920 * 1088 || (px >= 1920 * 1080 && v.fps > 45.0);
    if !heavy {
        return None;
    }
    let card = !dec.is_empty() && crate::platform::hardware_codecs().iter().any(|(w, _)| w == dec);
    if card && hw_decode {
        return None;
    }
    let why = if card { "decoding by the graphics card is off (Preferences > Performance)".to_string() } else { format!("this PC's graphics card has no {what} decoder") };
    Some(format!("{}x{} {what} and {why}: if it plays unevenly, right-click it in the Media Library > Make proxy", v.width, v.height))
}

/// `--export-check`: what this PC has, what Automatic picks, and (with
/// `run`) a fresh trial of each hardware format. For checking by hand.
pub fn report(run: bool) -> String {
    let mut t = String::from("Encoders on the graphics card:\n");
    let list: Vec<(String, String)> = crate::platform::hardware_codecs().into_iter().filter(|(w, _)| w.ends_with("encoder")).collect();
    if list.is_empty() {
        t += "  (none)\n";
    }
    for (w, n) in &list {
        t += &format!("  {w}: {n}\n");
    }
    if run {
        for c in [VideoCodec::Av1, VideoCodec::Hevc] {
            if c.available() {
                let t0 = std::time::Instant::now();
                let r = trial(c);
                write_check(c, &r);
                t += &format!("Trial {}: {} ({:.2} s)\n", c.label(), r.as_ref().map(|_| "works".to_string()).unwrap_or_else(|e| format!("failed: {e}")), t0.elapsed().as_secs_f64());
            }
        }
    }
    t += &format!("Automatic picks: {}\n{}\n", why(false, true), why(true, true));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A heavy file the card can't decode gets a note; a light one never does.
    #[test]
    fn heavy_files_without_a_decoder_are_noted() {
        use crate::media::Codec;
        let file = |codec, w, h, fps| {
            let mut m = crate::app::editor::tests_support::fake_media(0, 5.0);
            let v = m.streams.iter_mut().find(|s| s.kind == crate::media::StreamKind::Video).unwrap();
            (v.codec, v.width, v.height, v.fps) = (codec, w, h, fps);
            m
        };
        assert_eq!(import_note(&file(Codec::Av1, 1280, 720, 30.0), false), None, "light: nothing to say");
        let n = import_note(&file(Codec::ProRes, 3840, 2160, 30.0), true).unwrap();
        assert!(n.starts_with("3840x2160 ProRes and this PC's graphics card has no ProRes decoder") && n.contains("Make proxy"), "{n}");
        assert!(import_note(&file(Codec::H264, 1920, 1080, 60.0), false).is_some(), "1080p60 with the card's decoding off");
        assert!(VideoCodec::Av1.h264_bitrate(VideoCodec::Av1.bitrate_for(8_000_000)).abs_diff(8_000_000) <= 2, "bit rates go back to H.264's");
    }

    /// Socials and exports without the card are always H.264; the reason says so.
    #[test]
    fn socials_and_own_encoder_are_h264() {
        assert_eq!(auto_codec(true, true), VideoCodec::H264);
        assert_eq!(auto_codec(false, false), VideoCodec::H264);
        assert!(why(true, true).starts_with("H.264 for Socials"));
        assert!(why(false, false).contains("own encoder"));
        let a = auto_codec(false, true);
        assert!(a == VideoCodec::H264 || (a == VideoCodec::Av1 && VideoCodec::Av1.available()), "AV1 only where the card has it");
        assert_ne!(a, VideoCodec::Hevc, "HEVC is never picked by itself");
    }

    /// A trial's result is kept for this card's encoders, and forgotten when they change.
    #[test]
    fn checks_are_kept_per_card() {
        let f = check_file().unwrap();
        let _ = std::fs::create_dir_all(f.parent().unwrap());
        let _ = std::fs::remove_file(&f);
        assert_eq!(checked(VideoCodec::Av1), None);
        write_check(VideoCodec::Av1, &Err("broken\tdriver".into()));
        write_check(VideoCodec::Hevc, &Ok(()));
        assert_eq!(checked(VideoCodec::Av1), Some(false));
        assert_eq!(checked(VideoCodec::Hevc), Some(true));
        assert_eq!(ensure(VideoCodec::Av1), Err("broken driver".into()), "a failed trial isn't made again");
        assert_eq!(auto_codec(false, true), VideoCodec::H264, "a format that failed here isn't picked");
        // Another card: everything is tried again.
        std::fs::write(&f, "another card\nAV1\tok\t").unwrap();
        assert_eq!(checked(VideoCodec::Av1), None);
        let _ = std::fs::remove_file(&f);
    }
}
