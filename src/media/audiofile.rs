// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio-only files: WAV, AIFF, CAF, MP3, FLAC, AC-3 and Ogg with Tiephoid's own
//! readers; WMA, .aac and others through the OS decoders (platform::hwaudio).
//! Either way the result is interleaved samples at the file's own rate,
//! which media::audio turns into a timeline-ready `Pcm`.

use super::{Codec, Container, MediaInfo, MediaError, Result, StreamInfo, StreamKind};
use std::path::Path;

/// Extensions offered for import as audio files.
pub const AUDIO_EXTENSIONS: [&str; 17] = ["wav", "wave", "mp3", "mp2", "mpa", "flac", "aac", "wma", "aif", "aiff", "ogg", "opus", "alac", "caf", "ac3", "eac3", "ec3"];

/// WAV header facts: (format code, channels, rate, bits, data offset, data length).
struct Wav {
    float: bool,
    /// AIFF stores samples big-endian.
    big_endian: bool,
    channels: u16,
    rate: u32,
    bits: u16,
    data: usize,
    len: usize,
}

fn parse_wav(d: &[u8]) -> Option<Wav> {
    if d.len() < 12 || &d[0..4] != b"RIFF" || &d[8..12] != b"WAVE" {
        return None;
    }
    let u16le = |o: usize| d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32le = |o: usize| d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let mut p = 12;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    while p + 8 <= d.len() {
        let id = &d[p..p + 4];
        let size = u32le(p + 4)? as usize;
        let body = p + 8;
        if id == b"fmt " {
            let mut code = u16le(body)?;
            let ch = u16le(body + 2)?;
            let rate = u32le(body + 4)?;
            let bits = u16le(body + 14)?;
            if code == 0xFFFE {
                // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes give the code
                code = u16le(body + 24).unwrap_or(1);
            }
            fmt = Some((code, ch, rate, bits));
        } else if id == b"data" {
            let (code, channels, rate, bits) = fmt?;
            let len = size.min(d.len() - body);
            return Some(Wav { float: code == 3, big_endian: false, channels, rate, bits, data: body, len });
        }
        p = body + size + (size & 1);
    }
    None
}

/// AIFF / AIFF-C (uncompressed or 'sowt' little-endian): same facts as WAV.
fn parse_aiff(d: &[u8]) -> Option<Wav> {
    if d.len() < 12 || &d[0..4] != b"FORM" || (&d[8..12] != b"AIFF" && &d[8..12] != b"AIFC") {
        return None;
    }
    let u16be = |o: usize| d.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]]));
    let u32be = |o: usize| d.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let mut p = 12;
    let mut comm: Option<(u16, u16, u32, bool, bool)> = None;
    while p + 8 <= d.len() {
        let id = &d[p..p + 4];
        let size = u32be(p + 4)? as usize;
        let body = p + 8;
        if id == b"COMM" {
            let ch = u16be(body)?;
            let bits = u16be(body + 6)?;
            // 80-bit extended float sample rate
            let e = d.get(body + 8..body + 18)?;
            let exp = (((e[0] as i32) & 0x7F) << 8 | e[1] as i32) - 16383;
            let mant = u64::from_be_bytes(e[2..10].try_into().ok()?);
            let rate = (mant as f64 * 2f64.powi(exp - 63)).round() as u32;
            let (le, float) = match d.get(body + 18..body + 22) {
                Some(b"sowt") => (true, false),
                Some(b"fl32") | Some(b"FL32") => (false, true),
                _ => (false, false),
            };
            comm = Some((ch, bits, rate, le, float));
        } else if id == b"SSND" {
            let (channels, bits, rate, le, float) = comm?;
            let offset = u32be(body)? as usize;
            let start = body + 8 + offset;
            let len = size.saturating_sub(8 + offset).min(d.len().saturating_sub(start));
            return Some(Wav { float, big_endian: !le, channels, rate, bits, data: start, len });
        }
        p = body + size + (size & 1);
    }
    None
}

/// A FLAC file's length, rate and channels from its STREAMINFO block (the
/// first metadata block, right after "fLaC").
fn flac_probe(head: &[u8]) -> Option<(f64, u32, u16)> {
    if !head.starts_with(b"fLaC") || head.get(4)? & 0x7F != 0 {
        return None;
    }
    let si = head.get(8..8 + 34)?;
    let v = u64::from_be_bytes(si[10..18].try_into().ok()?);
    let rate = (v >> 44) as u32 & 0xF_FFFF;
    let ch = ((v >> 41) & 7) as u16 + 1;
    let total = v & 0xF_FFFF_FFFF;
    if rate == 0 {
        return None;
    }
    Some((total as f64 / rate as f64, rate, ch))
}

fn codec_for(path: &Path) -> (Codec, &'static str) {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("mp3") => (Codec::Mp3, "MP3"),
        Some("mp2") | Some("mpa") => (Codec::Mp3, "MP2"),
        Some("flac") => (Codec::Flac, "FLAC"),
        Some("aac") => (Codec::Aac, "AAC"),
        Some("ogg") => (Codec::Vorbis, "Ogg"),
        Some("ac3") => (Codec::Ac3, "AC-3"),
        Some("eac3") | Some("ec3") => (Codec::Eac3, "E-AC-3"),
        Some("opus") => (Codec::Opus, "Opus"),
        Some("wma") => (Codec::Unknown, "WMA"),
        Some("aif") | Some("aiff") => (Codec::Pcm, "AIFF"),
        Some("alac") | Some("caf") => (Codec::Unknown, "ALAC"),
        _ => (Codec::Unknown, "Audio"),
    }
}

/// Probe an audio-only file.
pub fn probe(path: &Path) -> Result<MediaInfo> {
    let file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut head = vec![0u8; 4096];
    let n = {
        use std::io::Read;
        std::fs::File::open(path)?.read(&mut head)?
    };
    head.truncate(n);
    let mut st = StreamInfo::new(0, 1, StreamKind::Audio);
    let (container, duration) = if let Some(w) = parse_wav_header(path, &head) {
        st.codec = Codec::Pcm;
        st.codec_tag = if w.big_endian { "AIFF" } else { "WAV" }.into();
        st.sample_rate = w.rate;
        st.channels = w.channels;
        let frame_bytes = (w.bits as usize / 8).max(1) * w.channels.max(1) as usize;
        (Container::Wav, w.len as f64 / frame_bytes as f64 / w.rate.max(1) as f64)
    } else if let Some(c) = if super::caf::is_caf(&head) { super::caf::open(path)? } else { None } {
        (st.codec, st.codec_tag) = match &c.sound {
            super::caf::Sound::Alac(_) => (Codec::Unknown, "Apple Lossless".into()),
            super::caf::Sound::Pcm(_) => (Codec::Pcm, "CAF".into()),
        };
        (st.sample_rate, st.channels) = (c.rate, c.channels);
        (Container::AudioFile, c.frames as f64 / c.rate as f64)
    } else if let Some((dur, rate, ch)) = flac_probe(&head) {
        // FLAC: from its STREAMINFO (Tiephoid's own decoder plays it everywhere).
        st.codec = Codec::Flac;
        st.codec_tag = "FLAC".into();
        st.sample_rate = rate;
        st.channels = ch;
        (Container::AudioFile, dur)
    } else if let Some((dur, rate, ch)) = mp3_probe(path, &head, file_size) {
        st.codec = Codec::Unknown;
        st.codec_tag = "MP3".into();
        st.sample_rate = rate;
        st.channels = ch;
        (Container::AudioFile, dur)
    } else if let Some((rate, ch, len)) = super::ac3::probe(&head) {
        // Constant bit rate: the length from the file size.
        let (eac3, samples) = super::ac3::frame_kind(&head);
        st.codec = if eac3 { Codec::Eac3 } else { Codec::Ac3 };
        st.codec_tag = if eac3 { "E-AC-3" } else { "AC-3" }.into();
        st.sample_rate = rate;
        st.channels = ch;
        (Container::AudioFile, file_size as f64 / len.max(1) as f64 * samples as f64 / rate.max(1) as f64)
    } else if let Some((dur, rate, ch)) = ogg_vorbis_probe(path, &head, file_size) {
        let opus = head.get(27 + head[26] as usize..).is_some_and(|id| id.starts_with(b"OpusHead"));
        st.codec = if opus { Codec::Opus } else { Codec::Vorbis };
        st.codec_tag = if opus { "Opus" } else { "Ogg" }.into();
        st.sample_rate = rate;
        st.channels = ch;
        (Container::AudioFile, dur)
    } else {
        let (dur, rate, ch) = crate::platform::hwaudio::probe(path).map_err(MediaError)?;
        let (codec, tag) = codec_for(path);
        st.codec = codec;
        st.codec_tag = tag.into();
        st.sample_rate = rate;
        st.channels = ch;
        (Container::AudioFile, dur)
    };
    st.finalize();
    if st.codec == Codec::Unknown {
        st.detail = format!("{} {} kHz {}", st.codec_tag, st.sample_rate as f64 / 1000.0, super::channel_name(st.channels));
    }
    Ok(MediaInfo { path: path.to_path_buf(), container, file_size, duration, title: String::new(), streams: vec![st] })
}

/// Ogg Vorbis duration, rate and channels: the identification header on the
/// first page, the length from the last page's granule position.
fn ogg_vorbis_probe(path: &Path, head: &[u8], file_size: u64) -> Option<(f64, u32, u16)> {
    if !head.starts_with(b"OggS") || head.len() < 28 {
        return None;
    }
    let id = head.get(27 + head[26] as usize..)?;
    // Opus (RFC 7845): always 48 kHz in time stamps; pre-skip off the length.
    let (opus_skip, ch, rate) = if id.starts_with(b"OpusHead") && id.len() >= 19 {
        (u16::from_le_bytes([id[10], id[11]]) as u64, id[9] as u16, 48000)
    } else if id.len() >= 16 && id.starts_with(b"vorbis") {
        (0, id[11] as u16, u32::from_le_bytes([id[12], id[13], id[14], id[15]]))
    } else {
        return None;
    };
    if ch == 0 || rate == 0 {
        return None;
    }
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let tail = file_size.min(65536);
    f.seek(SeekFrom::Start(file_size - tail)).ok()?;
    let mut t = Vec::new();
    f.read_to_end(&mut t).ok()?;
    let mut g = None;
    let mut i = 0;
    while let Some(k) = t[i..].windows(4).position(|w| w == b"OggS") {
        let at = i + k;
        if let Some(b) = t.get(at + 6..at + 14) {
            let v = u64::from_le_bytes(b.try_into().ok()?);
            if v != u64::MAX {
                g = Some(v);
            }
        }
        i = at + 4;
    }
    Some((g?.saturating_sub(opus_skip) as f64 / rate as f64, rate, ch))
}

/// MP3 duration, rate and channels from the first frame (skipping any ID3 tag).
fn mp3_probe(path: &Path, head: &[u8], file_size: u64) -> Option<(f64, u32, u16)> {
    let mut off = 0u64;
    if head.len() > 10 && &head[0..3] == b"ID3" {
        off = 10 + (((head[6] as u64 & 0x7F) << 21) | ((head[7] as u64 & 0x7F) << 14) | ((head[8] as u64 & 0x7F) << 7) | (head[9] as u64 & 0x7F));
        off += if head[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let mut buf = vec![0u8; 8192];
    let n = {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path).ok()?;
        f.seek(SeekFrom::Start(off)).ok()?;
        f.read(&mut buf).ok()?
    };
    buf.truncate(n);
    super::mp3::probe(&buf, file_size.saturating_sub(off))
}

/// WAV header from the first bytes (the data chunk length comes from the file size if needed).
fn parse_wav_header(path: &Path, head: &[u8]) -> Option<Wav> {
    if head.starts_with(b"FORM") {
        // AIFF: chunks may come in any order, so read the whole header region.
        let d = std::fs::read(path).ok()?;
        return parse_aiff(&d);
    }
    let mut w = parse_wav(head)?;
    // The header read only covers the start: take the data length from the file size.
    let size = std::fs::metadata(path).ok()?.len() as usize;
    let declared = u32::from_le_bytes(head.get(w.data - 4..w.data)?.try_into().ok()?) as usize;
    w.len = declared.min(size.saturating_sub(w.data));
    Some(w)
}

/// Decode an audio file: (rate, channels, interleaved f32 samples).
pub fn decode(path: &Path, progress: &dyn Fn(f64)) -> Result<(u32, u16, Vec<f32>)> {
    let mut head = [0u8; 8];
    {
        use std::io::Read;
        let _ = std::fs::File::open(path)?.read(&mut head)?;
    }
    // CAF: uncompressed and Apple Lossless by Tiephoid itself.
    if super::caf::is_caf(&head) {
        if let Some(c) = super::caf::open(path)? {
            return Ok((c.rate, c.channels, c.decode(path, progress)?));
        }
    }
    let d = std::fs::read(path)?;
    if let Some(w) = parse_wav(&d).or_else(|| parse_aiff(&d)) {
        let body = &d[w.data..w.data + w.len];
        // Big-endian (AIFF) bytes are flipped to little-endian first.
        let flip = |b: &[u8]| -> Vec<u8> { if w.big_endian { b.iter().rev().copied().collect() } else { b.to_vec() } };
        let samples: Vec<f32> = match (w.float, w.bits) {
            (false, 8) if w.big_endian => body.iter().map(|b| *b as i8 as f32 / 128.0).collect(),
            (false, 8) => body.iter().map(|b| (*b as f32 - 128.0) / 128.0).collect(),
            (false, 16) => body.as_chunks::<2>().0.iter().map(|b| { let b = flip(b); i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0 }).collect(),
            (false, 24) => body.as_chunks::<3>().0.iter().map(|b| { let b = flip(b); (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8_388_608.0 }).collect(),
            (false, 32) => body.as_chunks::<4>().0.iter().map(|b| { let b = flip(b); i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0 }).collect(),
            (true, 32) => body.as_chunks::<4>().0.iter().map(|b| { let b = flip(b); f32::from_le_bytes([b[0], b[1], b[2], b[3]]) }).collect(),
            (true, 64) => body.as_chunks::<8>().0.iter().map(|b| { let b = flip(b); f64::from_le_bytes(b[..8].try_into().unwrap()) as f32 }).collect(),
            _ => return super::err(format!("{}-bit uncompressed audio is not supported", w.bits)),
        };
        progress(1.0);
        return Ok((w.rate, w.channels, samples));
    }
    // FLAC: Tiephoid's own decoder on every system.
    if d.starts_with(b"fLaC") || path.extension().map(|e| e.eq_ignore_ascii_case("flac")).unwrap_or(false) {
        if let Ok(r) = super::flac::decode(&d) {
            progress(1.0);
            return Ok(r);
        }
    }
    // MPEG audio (MP3): Tiephoid's own decoder on every system.
    // MPEG audio (MP3, and MP2: Layer II): Tiephoid's own decoder on every system.
    if path.extension().is_some_and(|e| ["mp3", "mp2", "mpa"].iter().any(|x| e.eq_ignore_ascii_case(x))) || super::mp3::looks_like_mp3(&d) {
        if let Ok(r) = super::mp3::decode(&d) {
            progress(1.0);
            return Ok(r);
        }
    }
    // AC-3 and E-AC-3: Tiephoid's own decoder.
    let mut ac3_note = None;
    if super::ac3::probe(&d).is_some() {
        match super::ac3::decode(&d) {
            Ok(r) => {
                progress(1.0);
                return Ok(r);
            }
            // Enhanced coupling: Windows' decoder below, and this notice if it can't.
            Err(e) if e == super::ac3::ENHANCED_COUPLING => ac3_note = Some(e),
            Err(_) => {}
        }
    }
    // Ogg Opus: Tiephoid's own decoder.
    if d.starts_with(b"OggS") && d.get(27 + d.get(26).copied().unwrap_or(0) as usize..).is_some_and(|id| id.starts_with(b"OpusHead")) {
        if let Ok(r) = super::opus::decode_ogg(&d) {
            progress(1.0);
            return Ok(r);
        }
    }
    // Ogg Vorbis: Tiephoid's own decoder.
    if d.starts_with(b"OggS") {
        if let Ok(r) = super::vorbis::decode_ogg(&d) {
            progress(1.0);
            return Ok(r);
        }
    }
    let gapless = mp3_gapless(&d);
    drop(d);
    let (rate, ch, mut s) = crate::platform::hwaudio::decode(path, progress).map_err(|e| MediaError(ac3_note.unwrap_or(e)))?;
    if let Some((skip, pad)) = gapless {
        // Encoder delay / padding from the LAME header (as ffmpeg does).
        let c = ch.max(1) as usize;
        let end = (s.len() / c).saturating_sub(pad) * c;
        s.truncate(end);
        s.drain(..(skip * c).min(s.len()));
    }
    Ok((rate, ch, s.iter().map(|v| *v as f32 / 32768.0).collect()))
}

/// MP3 gapless info: (frames to drop at the start, frames to drop at the end)
/// from the Xing / Info frame and its LAME extension. Windows' decoder outputs
/// the Xing frame as one frame of silence, followed by the encoder delay and
/// its own 529-sample decoder delay; the end loses the padding minus 529
/// (matches ffmpeg's gapless output).
fn mp3_gapless(d: &[u8]) -> Option<(usize, usize)> {
    let mut p = 0;
    if d.len() > 10 && &d[0..3] == b"ID3" {
        let size = ((d[6] as usize & 0x7F) << 21) | ((d[7] as usize & 0x7F) << 14) | ((d[8] as usize & 0x7F) << 7) | (d[9] as usize & 0x7F);
        p = 10 + size + if d[5] & 0x10 != 0 { 10 } else { 0 };
    }
    // First frame sync.
    while p + 4 < d.len() && !(d[p] == 0xFF && d[p + 1] & 0xE0 == 0xE0) {
        p += 1;
    }
    if p + 4 >= d.len() || (d[p + 1] >> 1) & 3 != 1 {
        return None; // not Layer III
    }
    let mpeg1 = (d[p + 1] >> 3) & 3 == 3;
    let mono = d[p + 3] >> 6 == 3;
    let side = match (mpeg1, mono) {
        (true, false) => 32,
        (true, true) => 17,
        (false, false) => 17,
        (false, true) => 9,
    };
    let spf = if mpeg1 { 1152 } else { 576 };
    let x = p + 4 + side;
    let tag = d.get(x..x + 4)?;
    if tag != b"Xing" && tag != b"Info" {
        return None;
    }
    let flags = u32::from_be_bytes(d.get(x + 4..x + 8)?.try_into().ok()?);
    let mut q = x + 8;
    for (bit, len) in [(1, 4), (2, 4), (4, 100), (8, 4)] {
        if flags & bit != 0 {
            q += len;
        }
    }
    // LAME extension: delay and padding (12 bits each) at offset 21.
    let (delay, pad) = match d.get(q..q + 24) {
        Some(l) if &l[0..4] == b"LAME" || &l[0..4] == b"Lavf" || &l[0..4] == b"Lavc" => {
            let v = ((l[21] as usize) << 16) | ((l[22] as usize) << 8) | l[23] as usize;
            (v >> 12, v & 0xFFF)
        }
        _ => (0, 0),
    };
    Some((spf + delay + 529, pad.saturating_sub(529)))
}

#[cfg(test)]
mod tests {
    /// FLAC is probed by Tiephoid itself (on every system): the fixture's
    /// 0.2 s of 48 kHz stereo.
    #[test]
    fn flac_is_probed_everywhere() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/flac.flac");
        let head = std::fs::read(&p).unwrap();
        let (dur, rate, ch) = super::flac_probe(&head).unwrap();
        assert_eq!((rate, ch), (48000, 2));
        assert!((dur - 0.2).abs() < 0.01, "{dur}");
        let info = super::probe(&p).unwrap();
        assert_eq!(info.streams[0].codec, super::Codec::Flac);
    }

    use super::*;

    fn wav(bits: u16, float: bool, ch: u16, rate: u32, samples: &[u8]) -> Vec<u8> {
        let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&(if float { 3u16 } else { 1u16 }).to_le_bytes());
        v.extend_from_slice(&ch.to_le_bytes());
        v.extend_from_slice(&rate.to_le_bytes());
        v.extend_from_slice(&(rate * ch as u32 * bits as u32 / 8).to_le_bytes());
        v.extend_from_slice(&(ch * bits / 8).to_le_bytes());
        v.extend_from_slice(&bits.to_le_bytes());
        v.extend_from_slice(b"LIST");
        v.extend_from_slice(&4u32.to_le_bytes());
        v.extend_from_slice(b"INFO");
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        v.extend_from_slice(samples);
        v
    }

    #[test]
    fn reads_wav_formats() {
        let dir = std::env::temp_dir();
        for (bits, float, bytes, expect) in [
            (16u16, false, 16384i16.to_le_bytes().to_vec(), 0.5f32),
            (24, false, vec![0, 0, 0x40], 0.5),
            (32, true, 0.25f32.to_le_bytes().to_vec(), 0.25),
        ] {
            let p = dir.join(format!("tiephoid_test_{bits}_{float}.wav"));
            std::fs::write(&p, wav(bits, float, 1, 44100, &bytes.repeat(441))).unwrap();
            let info = probe(&p).unwrap();
            assert_eq!(info.container, Container::Wav);
            assert!((info.duration - 0.01).abs() < 1e-6, "{}", info.duration);
            let (rate, ch, s) = decode(&p, &|_| {}).unwrap();
            assert_eq!((rate, ch, s.len()), (44100, 1, 441));
            assert!((s[0] - expect).abs() < 1e-6, "{bits}-bit: {}", s[0]);
            let _ = std::fs::remove_file(&p);
        }
    }
}
