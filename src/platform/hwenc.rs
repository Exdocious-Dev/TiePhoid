// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Video export encoding through the operating system (hardware where the
//! GPU has an encoder, e.g. Intel Arc): H.264 / HEVC / AV1 pictures written to
//! an MP4 file by Windows Media Foundation's sink writer, called through raw
//! COM vtables (no crates). On Linux the graphics card's encoder is VA-API's
//! (`vaenc`), into Tiephoid's own MP4 writer.
//!
//! The rest of Tiephoid only sees `Mp4Writer`: open, push I420 frames and
//! interleaved 16-bit stereo audio, finish. Windows encodes and lays down
//! only the picture; the sound goes through Tiephoid's own AAC encoder and,
//! when the picture is finished, Tiephoid's MP4 writer adds it to the file
//! and writes the index for both (the picture data stays where it is).

use std::path::Path;

/// What to write.
#[derive(Clone, Debug)]
pub struct EncodeSettings {
    pub width: usize,
    pub height: usize,
    /// Frame rate as a fraction (e.g. 60000 / 1001).
    pub fps_num: u32,
    pub fps_den: u32,
    /// Video bit rate (bits per second).
    pub video_bitrate: u32,
    /// Audio: 48 kHz stereo; bit rate 96 000, 128 000, 160 000 or 192 000.
    pub audio_bitrate: u32,
    pub audio: bool,
    /// Video format: H.264 (plays everywhere), HEVC or AV1 (smaller; need a hardware encoder).
    pub codec: VideoCodec,
    /// H.264 by Tiephoid's own encoder instead of Windows' (also used where
    /// Windows has none, and on other systems).
    pub own_encoder: bool,
    /// Several sound tracks, by name (e.g. one per language; players offer
    /// them as choices). Empty: one sound track (the mix), unnamed.
    pub sound_names: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 3] = [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1];
    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC",
            VideoCodec::Av1 => "AV1",
        }
    }
    /// Bit rate for the same look as H.264 at `h264` bits per second.
    pub fn bitrate_for(self, h264: u32) -> u32 {
        match self {
            VideoCodec::H264 => h264,
            VideoCodec::Hevc => (h264 as f64 * 0.65) as u32,
            VideoCodec::Av1 => (h264 as f64 * 0.55) as u32,
        }
    }
    /// The H.264 bit rate a bit rate for this format stands for ([`VideoCodec::bitrate_for`] undone).
    pub fn h264_bitrate(self, own: u32) -> u32 {
        let k = self.bitrate_for(1_000_000) as f64 / 1_000_000.0;
        (own as f64 / k).round() as u32
    }
    /// Whether this PC has a hardware encoder for it (H.264 always works: Windows has a software one).
    pub fn available(self) -> bool {
        self == VideoCodec::H264 || self.on_card()
    }
    /// Whether the graphics card encodes it.
    fn on_card(self) -> bool {
        let want = match self {
            VideoCodec::H264 => "H.264 encoder",
            VideoCodec::Hevc => "HEVC encoder",
            VideoCodec::Av1 => "AV1 encoder",
        };
        super::hardware_codecs().iter().any(|(w, _)| w == want)
    }
}

/// The picture through Tiephoid's own H.264 encoder into Tiephoid's MP4 writer.
struct OwnVideo {
    enc: crate::media::h264_enc::Encoder,
    mux: crate::media::mp4_write::Mp4Mux,
    /// One frame's length in 90 kHz ticks.
    dur: u32,
    /// Pictures written so far (decoding order).
    written: u64,
}

impl OwnVideo {
    /// Coded pictures into the file, each shown at its display time (B pictures: reordered).
    fn put(&mut self, coded: Vec<crate::media::h264_enc::Coded>) -> Result<(), String> {
        for c in coded {
            let cts = (c.display + self.enc.delay()).saturating_sub(self.written) as u32 * self.dur;
            self.mux.write(0, &c.data, self.dur, cts, c.key).map_err(|e| format!("writing the picture: {e}"))?;
            self.written += 1;
        }
        Ok(())
    }
}

/// The picture through the graphics card's encoder (Linux, VA-API) into
/// Tiephoid's MP4 writer.
#[cfg(target_os = "linux")]
struct CardVideo {
    enc: super::vaenc::Encoder,
    mux: crate::media::mp4_write::Mp4Mux,
    dur: u32,
    size: (usize, usize),
}

#[cfg(target_os = "linux")]
impl CardVideo {
    fn create(path: &Path, s: &EncodeSettings) -> Result<CardVideo, String> {
        let start = || super::vaenc::Encoder::new(s.codec, s.width, s.height, (s.fps_num, s.fps_den), s.video_bitrate);
        // A few pictures first, each waited for, before there is a file: a card
        // that offers an encoder it can't run says so here, while another can
        // still take over. (WSL's driver makes HEVC key pictures and fails at
        // the ones predicted from them.)
        {
            let mut t = start()?;
            let c = vec![128u8; s.width / 2 * (s.height / 2)];
            for n in 0..3 {
                let y: Vec<u8> = (0..s.width * s.height).map(|i| 60 + ((i + n) % 64) as u8).collect();
                t.push(&y, &c, &c)?;
                t.next()?.ok_or("the graphics card gave no coded picture")?;
            }
            t.config()?;
        }
        let enc = start()?;
        use crate::media::mp4_write::VideoKind;
        let kind = match s.codec {
            VideoCodec::H264 => VideoKind::H264,
            VideoCodec::Hevc => VideoKind::Hevc,
            VideoCodec::Av1 => VideoKind::Av1,
        };
        let (mux, dur) = video_file(path, s, kind, Vec::new())?;
        Ok(CardVideo { enc, mux, dur, size: (s.width, s.height) })
    }

    fn put(&mut self, c: super::vaenc::Coded) -> Result<(), String> {
        self.mux.write(0, &c.data, self.dur, 0, c.key).map_err(|e| format!("writing the picture: {e}"))
    }

    fn video(&mut self, i420: &[u8]) -> Result<(), String> {
        let (y, u, v) = planes(i420, self.size)?;
        match self.enc.push(y, u, v)? {
            Some(c) => self.put(c),
            None => Ok(()),
        }
    }

    fn finish(mut self) -> Result<(), String> {
        while let Some(c) = self.enc.next()? {
            self.put(c)?;
        }
        self.mux.set_config(0, self.enc.config()?);
        self.mux.finish().map_err(|e| format!("finishing the file: {e}"))
    }
}

/// An I420 picture's three planes.
fn planes(i420: &[u8], (w, h): (usize, usize)) -> Result<(&[u8], &[u8], &[u8]), String> {
    let c = w.div_ceil(2) * h.div_ceil(2);
    if i420.len() < w * h + 2 * c {
        return Err("a picture of the wrong size".into());
    }
    let (y, rest) = i420.split_at(w * h);
    let (u, v) = rest.split_at(c);
    Ok((y, u, &v[..c]))
}

/// The MP4 file for a picture Tiephoid lays down itself, and one frame's
/// length in its time scale.
fn video_file(path: &Path, s: &EncodeSettings, kind: crate::media::mp4_write::VideoKind, config: Vec<u8>) -> Result<(crate::media::mp4_write::Mp4Mux, u32), String> {
    use crate::media::mp4_write::{Mp4Mux, TrackSpec};
    // A time scale the frame rate divides exactly (e.g. 24000/1001 fps:
    // 120 000 ticks a second, 5005 a frame), so the picture never drifts
    // from the sound; at least 90 000 ticks a second.
    let (num, den) = (s.fps_num.max(1) as u64, s.fps_den.max(1) as u64);
    let k = 90_000u64.div_ceil(num).max(1);
    let (timescale, frame_ticks) = if num * k <= u32::MAX as u64 && den * k <= u32::MAX as u64 { ((num * k) as u32, (den * k) as u32) } else { (90_000, (90_000.0 * den as f64 / num as f64).round() as u32) };
    let spec = TrackSpec::Video { kind, width: s.width as u16, height: s.height as u16, config, timescale };
    let mux = Mp4Mux::create(path, &[spec]).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((mux, frame_ticks))
}

pub struct Mp4Writer {
    #[cfg(windows)]
    inner: Option<win::Writer>,
    #[cfg(target_os = "linux")]
    card: Option<CardVideo>,
    own: Option<OwnVideo>,
    path: std::path::PathBuf,
    /// Per sound track: Tiephoid's AAC encoder, the frames it made so far
    /// (about 1 MB a minute), its bit rate, and its name.
    sound: Vec<Sound>,
    /// Sound samples (per channel) given so far, per sound track.
    sound_len: Vec<u64>,
}

struct Sound {
    enc: crate::media::aac_enc::AacEncoder,
    frames: Vec<Vec<u8>>,
    bitrate: u32,
    name: String,
}

impl Mp4Writer {
    /// True when the picture is going through the graphics card's encoder
    /// (Windows MF, Linux VA-API), not Tiephoid's own H.264.
    pub fn using_hardware(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner.is_some()
        }
        #[cfg(target_os = "linux")]
        {
            self.card.is_some()
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            false
        }
    }

    pub fn create(path: &Path, s: &EncodeSettings) -> Result<Mp4Writer, String> {
        let names: Vec<String> = if !s.audio { Vec::new() } else if s.sound_names.is_empty() { vec![String::new()] } else { s.sound_names.clone() };
        let mut sound = Vec::new();
        for name in names {
            sound.push(Sound { enc: crate::media::aac_enc::AacEncoder::new(48000, 2, s.audio_bitrate)?, frames: Vec::new(), bitrate: s.audio_bitrate, name });
        }
        let sound_len = vec![0; sound.len()];
        // H.264: the graphics card's encoder when there is one (the fast path),
        // otherwise Tiephoid's own (not Windows' software encoder: about the
        // same quality, and nothing of the OS's needed). HEVC / AV1 need the card.
        // (TIEPHOID_WIN_SOFT=1: Windows' software encoder still, for comparing.)
        #[cfg(windows)]
        let card = s.codec != VideoCodec::H264
            || std::env::var_os("TIEPHOID_WIN_SOFT").is_some()
            || (super::hw_encode_enabled() && s.codec.on_card());
        #[cfg(windows)]
        if !s.own_encoder && card {
            // Windows writes the picture only; with no H.264 encoder there, our own takes over.
            let video_only = EncodeSettings { audio: false, ..s.clone() };
            match win::Writer::create(path, &video_only) {
                Ok(w) => return Ok(Mp4Writer { inner: Some(w), own: None, path: path.to_path_buf(), sound, sound_len }),
                Err(e) if s.codec != VideoCodec::H264 => return Err(e),
                Err(_) => {}
            }
        }
        #[cfg(target_os = "linux")]
        if !s.own_encoder && s.codec.on_card() && (s.codec != VideoCodec::H264 || super::hw_encode_enabled()) {
            match CardVideo::create(path, s) {
                Ok(c) => return Ok(Mp4Writer { card: Some(c), own: None, path: path.to_path_buf(), sound, sound_len }),
                Err(e) if s.codec != VideoCodec::H264 => return Err(e),
                Err(_) => {}
            }
        }
        if s.codec != VideoCodec::H264 {
            return Err("Tiephoid's own encoder makes H.264 only (HEVC and AV1 need the graphics card)".into());
        }
        let fps = s.fps_num as f64 / s.fps_den.max(1) as f64;
        let enc = crate::media::h264_enc::Encoder::new(crate::media::h264_enc::Settings {
            width: s.width,
            height: s.height,
            fps,
            // TIEPHOID_ENC_QP=n: a fixed quantiser instead of the bit rate (encoder tests).
            bitrate: if std::env::var_os("TIEPHOID_ENC_QP").is_some() { 0 } else { s.video_bitrate as u64 },
            qp: std::env::var("TIEPHOID_ENC_QP").ok().and_then(|v| v.parse().ok()).unwrap_or(24),
            gop: (fps * 2.0).round().max(1.0) as u32,
            cabac: true,
            bframes: true,
        });
        let (mux, dur) = video_file(path, s, crate::media::mp4_write::VideoKind::H264, enc.avcc())?;
        Ok(Mp4Writer {
            #[cfg(windows)]
            inner: None,
            #[cfg(target_os = "linux")]
            card: None,
            own: Some(OwnVideo { enc, mux, dur, written: 0 }),
            path: path.to_path_buf(),
            sound,
            sound_len,
        })
    }


    /// One video frame: I420 (Y, then U, then V, tightly packed), frame number `n`.
    pub fn video(&mut self, i420: &[u8], n: u64) -> Result<(), String> {
        if let Some(o) = self.own.as_mut() {
            let _ = n; // frames come in order; their times follow from the frame rate
            let (w, h) = (o.enc.width(), o.enc.height());
            let (y, u, v) = planes(i420, (w, h))?;
            let coded = o.enc.push(y, u, v);
            return o.put(coded);
        }
        #[cfg(windows)]
        if let Some(w) = self.inner.as_mut() {
            return w.video(i420, n);
        }
        #[cfg(target_os = "linux")]
        if let Some(c) = self.card.as_mut() {
            return c.video(i420);
        }
        let _ = (i420, n);
        Err("unavailable".into())
    }

    /// Interleaved stereo 16-bit audio at 48 kHz, following on from the last
    /// (`first` is where it starts, for checking).
    /// Sound track `k` (of `EncodeSettings::sound_names`; 0 when there is one).
    pub fn audio_track(&mut self, k: usize, pcm: &[i16], first: u64) -> Result<(), String> {
        let Some(snd) = self.sound.get_mut(k) else { return Ok(()) };
        if first != self.sound_len[k] {
            return Err(format!("sound out of order (at {first}, expected {})", self.sound_len[k]));
        }
        let f: Vec<f32> = pcm.iter().map(|s| *s as f32 / 32768.0).collect();
        snd.frames.extend(snd.enc.encode(&f));
        self.sound_len[k] += (pcm.len() / 2) as u64;
        Ok(())
    }

    /// Flush the encoders and close the file: the picture as Windows wrote
    /// it, then the sound added with Tiephoid's MP4 writer.
    pub fn finish(self) -> Result<(), String> {
        if let Some(mut o) = self.own {
            let rest = o.enc.flush();
            o.put(rest)?;
            o.mux.finish().map_err(|e| format!("finishing the file: {e}"))?;
        }
        #[cfg(windows)]
        if let Some(w) = self.inner {
            w.finish()?;
        }
        #[cfg(target_os = "linux")]
        if let Some(c) = self.card {
            c.finish()?;
        }
        if self.sound.is_empty() {
            return Ok(());
        }
        use crate::media::{aac_enc, mp4_write};
        let mut sound = self.sound;
        for snd in &mut sound {
            let rest = snd.enc.finish();
            snd.frames.extend(rest);
        }
        let specs: Vec<mp4_write::TrackSpec> = sound.iter().map(|snd| mp4_write::TrackSpec::Aac { rate: 48000, channels: 2, asc: snd.enc.asc(), bitrate: snd.bitrate, name: snd.name.clone() }).collect();
        let err = |e: std::io::Error| format!("adding the sound to the file: {e}");
        let mut mux = mp4_write::Mp4Mux::append_to(&self.path, &specs).map_err(err)?;
        // (Track after track: each its own run of chunks.)
        for (k, snd) in sound.iter().enumerate() {
            for f in &snd.frames {
                mux.write(k, f, aac_enc::FRAME as u32, 0, true).map_err(err)?;
            }
            mux.skip_start(k, aac_enc::PRIMING as u32);
            mux.show_for(k, self.sound_len[k]);
        }
        mux.finish().map_err(err)
    }
}

#[cfg(windows)]
mod win {
    use super::super::mfcom::*;
    use super::EncodeSettings;
    use std::path::Path;
    use std::ptr::null_mut;

    const MF_VIDEO_FORMAT_H264: GUID = guid(0x34363248, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
    const MF_MT_AVG_BITRATE: GUID = guid(0x20332624, 0xfb0d, 0x4d9e, [0xbd, 0x0d, 0xcb, 0xf6, 0x78, 0x6c, 0x10, 0x2e]);
    const MF_MT_INTERLACE_MODE: GUID = guid(0xe2724bb8, 0xe676, 0x4806, [0xb4, 0xb2, 0xa8, 0xd6, 0xef, 0xb4, 0x4c, 0xcd]);
    const MF_MT_FRAME_RATE: GUID = guid(0xc459a2e8, 0x3d2c, 0x4e44, [0xb1, 0x32, 0xfe, 0xe5, 0x15, 0x6c, 0x7b, 0xb0]);
    const MF_MT_PIXEL_ASPECT_RATIO: GUID = guid(0xc6376a1e, 0x8d0a, 0x4027, [0xbe, 0x45, 0x6d, 0x9a, 0x0a, 0xd3, 0x9b, 0xb6]);
    const MF_MT_MPEG2_PROFILE: GUID = guid(0xad76a80b, 0x2d5c, 0x4e0b, [0xb3, 0x75, 0x64, 0xe5, 0x20, 0x13, 0x70, 0x36]);


    /// What the pictures' colours are, for the file to say: BT.709, limited range.
    const COLOURS: [(GUID, u32); 4] = [
        (guid(0xdbfbe4d7, 0x0740, 0x4ee0, [0x81, 0x92, 0x85, 0x0a, 0xb0, 0xe2, 0x19, 0x35]), 2), // MF_MT_VIDEO_PRIMARIES
        (guid(0x5fb0fce9, 0xbe5c, 0x4935, [0xa8, 0x11, 0xec, 0x83, 0x8f, 0x8e, 0xed, 0x93]), 5), // MF_MT_TRANSFER_FUNCTION
        (guid(0x3e23d450, 0x2c75, 0x4d25, [0xa0, 0x0e, 0xb9, 0x16, 0x70, 0xd1, 0x23, 0x27]), 1), // MF_MT_YUV_MATRIX
        (guid(0xc21b8ee5, 0xb956, 0x4071, [0x8d, 0xaf, 0x32, 0x5e, 0xdf, 0x5c, 0xab, 0x11]), 2), // MF_MT_VIDEO_NOMINAL_RANGE
    ];

    // IMFAttributes::SetUINT64
    const SET_UINT64: usize = 22;
    // IMFSinkWriter slots.
    const SW_ADD_STREAM: usize = 3;
    const SW_SET_INPUT_MEDIA_TYPE: usize = 4;
    const SW_BEGIN_WRITING: usize = 5;
    const SW_WRITE_SAMPLE: usize = 6;
    const SW_FINALIZE: usize = 11;
    // IMFSample slots (after IMFAttributes' 33).
    const SAMPLE_SET_TIME: usize = 36;
    const SAMPLE_SET_DURATION: usize = 38;
    const SAMPLE_ADD_BUFFER: usize = 42;
    // IMFMediaBuffer slots.
    const BUF_LOCK: usize = 3;
    const BUF_UNLOCK: usize = 4;
    const BUF_SET_CURRENT_LENGTH: usize = 6;

    // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
    unsafe fn set_u64(a: P, key: &GUID, v: u64) -> HRESULT {
        let f: unsafe extern "system" fn(P, *const GUID, u64) -> HRESULT = method(a, SET_UINT64);
        f(a, key, v)
    }

    pub struct Writer {
        w: P,
        /// Tiephoid's buffered output file (Media Foundation's own writes
        /// through to the disk in tiny pieces). Dropped after `w`.
        out: super::super::mfstream::OutputStream,
        video: u32,
        width: usize,
        height: usize,
        /// Frame duration in 100 ns units (fractional, accumulated exactly).
        fps: (u32, u32),
        nv12: Vec<u8>,
    }

    // SAFETY: the raw handle/pointer is exclusively owned by this type for its lifetime.
    unsafe impl Send for Writer {}

    impl Drop for Writer {
        fn drop(&mut self) {
            // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
            unsafe { release(self.w) };
        }
    }

    // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
    unsafe fn media_type() -> Result<P, String> {
        let mut t: P = null_mut();
        check(MFCreateMediaType(&mut t), "MFCreateMediaType")?;
        Ok(t)
    }

    impl Writer {
        pub fn create(path: &Path, s: &EncodeSettings) -> Result<Writer, String> {
            use std::os::windows::ffi::OsStrExt;
            if !s.width.is_multiple_of(2) || !s.height.is_multiple_of(2) || s.width == 0 || s.height == 0 {
                return Err("the export size must be even".into());
            }
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                CoInitializeEx(null_mut(), 0);
                check(MFStartup(0x0002_0070, 0), "MFStartup")?;
                let mut attrs: P = null_mut();
                check(MFCreateAttributes(&mut attrs, 2), "MFCreateAttributes")?;
                set_u32(attrs, &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, super::super::hw_encode_enabled() as u32);
                // The graphics card's device (the one the decoders use), if there is one.
                if super::super::hw_encode_enabled() && std::env::var_os("TIEPHOID_ENC_NO_D3D").is_none() {
                    if let Some(mgr) = dxgi_manager() {
                        // MF_SINK_WRITER_D3D_MANAGER
                        const D3D_MANAGER: GUID = guid(0xec822da2, 0xe1e9, 0x4b29, [0xa0, 0xd8, 0x56, 0x3c, 0x71, 0x9f, 0x52, 0x69]);
                        set_unknown(attrs, &D3D_MANAGER, mgr);
                    }
                }
                let url: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                // The URL only picks the container (.mp4); the bytes go through `out`.
                let out = super::super::mfstream::OutputStream::create(path)?;
                let mut w: P = null_mut();
                let hr = MFCreateSinkWriterFromURL(url.as_ptr(), out.as_ptr(), attrs, &mut w);
                release(attrs);
                check(hr, "creating the output file")?;
                let mut wr = Writer { w, out, video: 0, width: s.width, height: s.height, fps: (s.fps_num, s.fps_den.max(1)), nv12: Vec::new() };
                let add: unsafe extern "system" fn(P, P, *mut u32) -> HRESULT = method(w, SW_ADD_STREAM);
                let input: unsafe extern "system" fn(P, u32, P, P) -> HRESULT = method(w, SW_SET_INPUT_MEDIA_TYPE);
                let size = ((s.width as u64) << 32) | s.height as u64;
                let rate = ((s.fps_num as u64) << 32) | s.fps_den.max(1) as u64;

                // Video: H.264 High / HEVC Main / AV1 out, NV12 in.
                let out = media_type()?;
                set_guid(out, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_VIDEO);
                let fourcc = |f: &[u8; 4]| guid(u32::from_le_bytes(*f), 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
                let (subtype, name) = match s.codec {
                    super::VideoCodec::H264 => (MF_VIDEO_FORMAT_H264, "H.264"),
                    super::VideoCodec::Hevc => (fourcc(b"HEVC"), "HEVC"),
                    super::VideoCodec::Av1 => (fourcc(b"AV01"), "AV1"),
                };
                set_guid(out, &MF_MT_SUBTYPE, &subtype);
                set_u32(out, &MF_MT_AVG_BITRATE, s.video_bitrate);
                set_u32(out, &MF_MT_INTERLACE_MODE, 2); // progressive
                set_u64(out, &MF_MT_FRAME_SIZE, size);
                set_u64(out, &MF_MT_FRAME_RATE, rate);
                set_u64(out, &MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1);
                for (key, v) in &COLOURS {
                    set_u32(out, key, *v);
                }
                match s.codec {
                    super::VideoCodec::H264 => {
                        set_u32(out, &MF_MT_MPEG2_PROFILE, 100); // High
                    }
                    super::VideoCodec::Hevc => {
                        set_u32(out, &MF_MT_MPEG2_PROFILE, 1); // Main
                    }
                    super::VideoCodec::Av1 => {}
                }
                let mut idx = 0u32;
                let hr = add(w, out, &mut idx);
                release(out);
                check(hr, &format!("setting up the {name} encoder"))?;
                wr.video = idx;
                let inp = media_type()?;
                set_guid(inp, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_VIDEO);
                set_guid(inp, &MF_MT_SUBTYPE, &MF_VIDEO_FORMAT_NV12);
                set_u32(inp, &MF_MT_INTERLACE_MODE, 2);
                set_u64(inp, &MF_MT_FRAME_SIZE, size);
                set_u64(inp, &MF_MT_FRAME_RATE, rate);
                set_u64(inp, &MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1);
                for (key, v) in &COLOURS {
                    set_u32(inp, key, *v);
                }
                let hr = input(w, idx, inp, null_mut());
                release(inp);
                check(hr, &format!("feeding pictures to the {name} encoder"))?;

                let begin: unsafe extern "system" fn(P) -> HRESULT = method(w, SW_BEGIN_WRITING);
                check(begin(w), "starting the export")?;
                Ok(wr)
            }
        }

        /// A sample holding `bytes`, at time `t` for `d` (100 ns units).
        // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
        unsafe fn write(&mut self, stream: u32, bytes: &[u8], t: i64, d: i64) -> Result<(), String> {
            let mut buf: P = null_mut();
            check(MFCreateMemoryBuffer(bytes.len() as u32, &mut buf), "MFCreateMemoryBuffer")?;
            let lock: unsafe extern "system" fn(P, *mut *mut u8, *mut u32, *mut u32) -> HRESULT = method(buf, BUF_LOCK);
            let mut p = null_mut();
            if lock(buf, &mut p, null_mut(), null_mut()) < 0 {
                release(buf);
                return Err("could not lock an output buffer".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let unlock: unsafe extern "system" fn(P) -> HRESULT = method(buf, BUF_UNLOCK);
            unlock(buf);
            let setlen: unsafe extern "system" fn(P, u32) -> HRESULT = method(buf, BUF_SET_CURRENT_LENGTH);
            setlen(buf, bytes.len() as u32);
            let mut sample: P = null_mut();
            let hr = MFCreateSample(&mut sample);
            if hr < 0 {
                release(buf);
                return check(hr, "MFCreateSample");
            }
            let addb: unsafe extern "system" fn(P, P) -> HRESULT = method(sample, SAMPLE_ADD_BUFFER);
            addb(sample, buf);
            release(buf);
            let st: unsafe extern "system" fn(P, i64) -> HRESULT = method(sample, SAMPLE_SET_TIME);
            st(sample, t);
            let sd: unsafe extern "system" fn(P, i64) -> HRESULT = method(sample, SAMPLE_SET_DURATION);
            sd(sample, d);
            let ws: unsafe extern "system" fn(P, u32, P) -> HRESULT = method(self.w, SW_WRITE_SAMPLE);
            let hr = ws(self.w, stream, sample);
            release(sample);
            check(hr, "encoding")
        }

        fn frame_time(&self, n: u64) -> i64 {
            // n * 1e7 * den / num, exact in integers
            ((n as u128 * 10_000_000u128 * self.fps.1 as u128) / self.fps.0.max(1) as u128) as i64
        }

        pub fn video(&mut self, i420: &[u8], n: u64) -> Result<(), String> {
            let (w, h) = (self.width, self.height);
            let (cw, ch) = (w / 2, h / 2);
            if i420.len() < w * h + 2 * cw * ch {
                return Err("frame too small".into());
            }
            // I420 -> NV12 (Y as is, U and V interleaved).
            self.nv12.resize(w * h + 2 * cw * ch, 0);
            self.nv12[..w * h].copy_from_slice(&i420[..w * h]);
            let (u, v) = (&i420[w * h..w * h + cw * ch], &i420[w * h + cw * ch..w * h + 2 * cw * ch]);
            for (i, (a, b)) in u.iter().zip(v).enumerate() {
                self.nv12[w * h + 2 * i] = *a;
                self.nv12[w * h + 2 * i + 1] = *b;
            }
            let (t, t1) = (self.frame_time(n), self.frame_time(n + 1));
            let data = std::mem::take(&mut self.nv12);
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            let r = unsafe { self.write(self.video, &data, t, t1 - t) };
            self.nv12 = data;
            r
        }

        pub fn finish(self) -> Result<(), String> {
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                let fin: unsafe extern "system" fn(P) -> HRESULT = method(self.w, SW_FINALIZE);
                check(fin(self.w), "finishing the file")?;
            }
            self.out.finish()
        }
    }
}
