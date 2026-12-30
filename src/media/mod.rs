// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid media engine: containers (demuxers) and codec bitstream parsers,
//! all written in-house. Pipeline:
//!
//!   file -> Demuxer (mkv / mp4) -> Packet -> Decoder (av1 / aac / ...) -> frames
//!
//! Every stream inside a file is exposed separately, so a recording with
//! five audio tracks yields five independent audio streams.


pub mod aac;
pub mod aac_tables;
pub mod alac;
pub mod aac_enc;
pub mod aac_ps;
pub mod aac_sbr;
pub mod aac_sbr_tables;
pub mod audio;
pub mod audiofile;
pub mod av1;
pub mod av1_decode;
pub mod av1_source;
pub mod av1_frame;
pub mod av1_grain;
pub mod avi;
pub mod caf;
pub mod bits;
#[cfg(any(target_os = "linux", test))]
pub mod enc_headers;
pub mod flac;
pub mod h264;
pub mod h264_enc;
pub mod hevc;
pub mod hevc_intra;
pub mod hevc_residual;
pub mod hevc_ctu;
pub mod hevc_filter;
pub mod hevc_inter;
pub mod hevc_dec;
pub mod hevc_source;
pub mod h264_spec;
pub mod inflate;
pub mod mdct;
pub mod mjpeg;
pub mod mkv;
pub mod fuzz;
pub mod mp3;
pub mod pcm;
pub mod png;
pub mod png_enc;
pub mod pool;
pub mod scancache;
pub mod vorbis;
pub mod jpeg;
pub mod jpeg_enc;
pub mod tiepx;
pub mod ts;
pub mod loudness;
pub mod mp3_tables;
pub mod mp4;
pub mod mp4_write;
pub mod speech;
pub mod speech_improve;
pub mod ac3;
pub mod eac3_tables;
pub mod opus;
pub mod opus_silk;
pub mod opus_silk_tables;
pub mod opus_tables;
pub mod speech_gpu;
pub mod whisper;
#[cfg(windows)]
pub mod whisper_gpu;
pub mod video;
pub mod mpeg2;
pub mod mpeg2_tables;
pub mod mpeg_ps;
pub mod vp8;
pub mod vp8_tables;
pub mod vp9;
pub mod vp9_source;
pub mod vp9_tables;

/// Light preview (Preferences > Performance, for older PCs): preview decoders
/// skip the in-loop smoothing filters (H.264 deblocking, AV1 loop filter and
/// CDEF): measured 6-10% less time per H.264 frame, about 17% per AV1 frame. Pictures get slightly blocky and
/// small errors can build up until the next key frame, so it only ever applies
/// on threads marked as preview threads - exports always decode in full.
pub static LIGHT_PREVIEW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    static PREVIEW_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks the current thread as a preview decoder (light preview may apply).
pub fn mark_preview_thread() {
    PREVIEW_THREAD.with(|c| c.set(true));
}

/// Whether decoding on this thread may skip the in-loop filters now.
pub fn light_decode() -> bool {
    PREVIEW_THREAD.with(|c| c.get()) && LIGHT_PREVIEW.load(std::sync::atomic::Ordering::Relaxed)
}

use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct MediaError(pub String);

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl From<std::io::Error> for MediaError {
    fn from(e: std::io::Error) -> Self {
        MediaError(e.to_string())
    }
}
pub type Result<T> = std::result::Result<T, MediaError>;

/// The largest picture any of Tiephoid's video decoders takes: 16384 a side
/// and 16384 x 8640 in all (well past 8K). A damaged or hostile stream that
/// declares more is refused before anything is allocated for it.
pub const MAX_SIDE: usize = 16384;
pub const MAX_PIXELS: usize = 16384 * 8640;

/// A w x h picture is within those limits (and not empty).
pub fn frame_size_ok(w: usize, h: usize) -> bool {
    w > 0 && h > 0 && w <= MAX_SIDE && h <= MAX_SIDE && w * h <= MAX_PIXELS
}

pub fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(MediaError(msg.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    Matroska,
    Mp4,
    /// MPEG transport stream (.ts / .m2ts).
    Ts,
    /// MPEG program stream (.mpg, a DVD's .vob), or MPEG video alone (.m2v).
    Ps,
    /// AVI (older cameras).
    Avi,
    /// RIFF WAVE (read by Tiephoid).
    Wav,
    /// Any other audio file (decoded by the operating system).
    AudioFile,
}

impl Container {
    pub fn name(self) -> &'static str {
        match self {
            Container::Matroska => "Matroska",
            Container::Ts => "MPEG-TS",
            Container::Ps => "MPEG-PS",
            Container::Mp4 => "MP4",
            Container::Avi => "AVI",
            Container::Wav => "Uncompressed audio",
            Container::AudioFile => "Audio file",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamKind {
    Video,
    Audio,
    Subtitle,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Av1,
    H264,
    Hevc,
    Vp9,
    Vp8,
    /// Apple ProRes (QuickTime / MP4 sample entries `ap4h`, `ap4x`, `apch`, …).
    ProRes,
    /// MPEG-2 video, and MPEG-1's (DVDs, HDV and XDCAM cameras).
    Mpeg2,
    /// One JPEG per frame (older cameras, some webcams; Tiephoid's proxy files).
    Mjpeg,
    Aac,
    Opus,
    Vorbis,
    Flac,
    /// Apple Lossless.
    Alac,
    Mp3,
    Ac3,
    Eac3,
    Pcm,
    Text,
    Unknown,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::Av1 => "AV1",
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Vp9 => "VP9",
            Codec::Vp8 => "VP8",
            Codec::ProRes => "ProRes",
            Codec::Mpeg2 => "MPEG-2",
            Codec::Mjpeg => "Motion JPEG",
            Codec::Aac => "AAC",
            Codec::Opus => "Opus",
            Codec::Vorbis => "Vorbis",
            Codec::Flac => "FLAC",
            Codec::Alac => "Apple Lossless",
            Codec::Mp3 => "MP3",
            Codec::Ac3 => "AC-3",
            Codec::Eac3 => "E-AC-3",
            Codec::Pcm => "PCM",
            Codec::Text => "Text",
            Codec::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StreamInfo {
    /// Index within this file's stream list.
    pub index: usize,
    /// Container-level track id/number.
    pub track_id: u64,
    pub kind: StreamKind,
    pub codec: Codec,
    /// Raw codec identifier from the container (e.g. "V_AV1", "mp4a").
    pub codec_tag: String,
    /// Track title, e.g. "Microphone". May be empty.
    pub name: String,
    pub language: String,
    pub default: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub extradata: Vec<u8>,
    /// Human readable codec detail ("AV1 Main 8-bit 4:2:0 L4.0").
    pub detail: String,
    pub av1: Option<av1::SequenceHeader>,
    pub aac: Option<AudioSpecificConfig>,
    /// Uncompressed sound: how its samples are written.
    pub pcm: Option<pcm::Format>,
    /// The picture has its own transparency (WebM AlphaMode 1: a second VP9
    /// stream in the blocks' additions).
    pub alpha: bool,
}

impl StreamInfo {
    pub fn new(index: usize, track_id: u64, kind: StreamKind) -> Self {
        StreamInfo {
            index,
            track_id,
            kind,
            codec: Codec::Unknown,
            codec_tag: String::new(),
            name: String::new(),
            language: String::new(),
            default: false,
            width: 0,
            height: 0,
            fps: 0.0,
            sample_rate: 0,
            channels: 0,
            extradata: Vec::new(),
            detail: String::new(),
            av1: None,
            aac: None,
            pcm: None,
            alpha: false,
        }
    }

    /// Display label for an audio/video stream, e.g. "Microphone" or "Audio 2".
    pub fn label(&self, nth_of_kind: usize) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        match self.kind {
            StreamKind::Video => format!("Video {}", nth_of_kind + 1),
            StreamKind::Audio => format!("Audio {}", nth_of_kind + 1),
            _ => format!("Stream {}", self.index),
        }
    }

    /// Fill `detail` (and codec specific info) from codec / extradata.
    pub fn finalize(&mut self) {
        match self.codec {
            Codec::Av1 => {
                self.av1 = av1::parse_av1c(&self.extradata);
                self.detail = match &self.av1 {
                    Some(sh) => sh.describe(),
                    None => "AV1".into(),
                };
            }
            Codec::H264 => {
                self.detail = describe_avcc(&self.extradata);
            }
            Codec::Mpeg2 => {
                // (Its own header: containers may give another size, or none.)
                let seq = mpeg2::Sequence::find(&self.extradata);
                if let Some(s) = &seq {
                    (self.width, self.height) = (s.shown_width() as u32, s.height as u32);
                    if self.fps <= 0.0 {
                        self.fps = s.fps;
                    }
                }
                self.detail = seq.map_or("MPEG-2".into(), |s| s.describe());
            }
            Codec::ProRes => {
                self.detail = match self.codec_tag.as_bytes() {
                    b"apco" => "ProRes 422 Proxy".into(),
                    b"apcs" => "ProRes 422 LT".into(),
                    b"apcn" => "ProRes 422".into(),
                    b"apch" => "ProRes 422 HQ".into(),
                    b"ap4h" => "ProRes 4444".into(),
                    b"ap4x" => "ProRes 4444 XQ".into(),
                    _ => "ProRes".into(),
                };
                // Alpha in 4444 / 4444 XQ (art-pack transparent .mov).
                self.alpha = matches!(self.codec_tag.as_bytes(), b"ap4h" | b"ap4x");
            }
            Codec::Alac => {
                // (Its own details: the file's may not fit the rate or the size of the samples.)
                let c = alac::Config::parse(&self.extradata);
                if let Some(c) = c {
                    (self.sample_rate, self.channels) = (c.rate, c.channels as u16);
                }
                let bits = c.map_or(String::new(), |c| format!(" {}-bit", c.bits));
                self.detail = format!("Apple Lossless{bits} {} kHz {}", self.sample_rate as f64 / 1000.0, channel_name(self.channels));
            }
            Codec::Aac => {
                self.aac = AudioSpecificConfig::parse(&self.extradata);
                if let Some(a) = &self.aac {
                    if self.sample_rate == 0 {
                        self.sample_rate = a.sample_rate;
                    }
                    if self.channels == 0 {
                        self.channels = if a.channels == 7 { 8 } else { a.channels as u16 };
                    }
                    if a.sbr {
                        self.sample_rate = a.output_rate();
                    }
                    if a.ps {
                        self.channels = 2;
                    }
                }
                let prof = self.aac.as_ref().map(|a| a.profile_name()).unwrap_or("AAC");
                self.detail = format!("{prof} {} kHz {}", self.sample_rate as f64 / 1000.0, channel_name(self.channels));
            }
            _ => {
                self.detail = match self.kind {
                    StreamKind::Audio => {
                        let name = if self.codec == Codec::Mp3 && self.codec_tag.ends_with("mp2") { "MP2" } else { self.codec.name() };
                        format!("{name} {} kHz {}", self.sample_rate as f64 / 1000.0, channel_name(self.channels))
                    }
                    _ => self.codec.name().to_string(),
                }
            }
        }
    }
}

pub fn channel_name(ch: u16) -> String {
    match ch {
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{n} ch"),
    }
}

/// MPEG-4 AudioSpecificConfig (ISO 14496-3 1.6.2.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSpecificConfig {
    pub object_type: u8,
    pub sample_rate: u32,
    pub channels: u8,
    pub frame_length: u16,
    /// HE-AAC: the rate and channels above are the core's; spectral band
    /// replication doubles the rate, parametric stereo makes two of one channel.
    pub sbr: bool,
    pub ps: bool,
    /// The replication without the doubled rate (cores already at the full one).
    pub sbr_half: bool,
    /// The replication's header for each element, found in the stream
    /// (`aac::look_for_sbr`), and the packet they first came by: a decoder
    /// starting after it has them from the start.
    pub sbr_headers: Vec<Option<aac_sbr::Header>>,
    pub sbr_from: usize,
}

pub const AAC_RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

impl AudioSpecificConfig {
    pub fn parse(d: &[u8]) -> Option<Self> {
        let mut r = bits::BitReader::new(d);
        if d.len() < 2 {
            return None;
        }
        let kind = |r: &mut bits::BitReader| {
            let v = r.f(5) as u8;
            if v == 31 { 32 + r.f(6) as u8 } else { v }
        };
        let rate = |r: &mut bits::BitReader| {
            let idx = r.f(4) as usize;
            if idx == 15 { Some(r.f(24)) } else { AAC_RATES.get(idx).copied() }
        };
        let mut aot = kind(&mut r);
        let sample_rate = rate(&mut r).filter(|r| *r > 0)?;
        let mut channels = r.f(4) as u8;
        // HE-AAC said outright: the extension first, then the core's kind.
        let (mut sbr, mut ps) = (matches!(aot, 5 | 29), aot == 29);
        let mut sbr_half = false;
        if sbr {
            sbr_half = rate(&mut r)? == sample_rate;
            aot = kind(&mut r);
        }
        // GASpecificConfig: frameLengthFlag
        let general = matches!(aot, 1..=4 | 6 | 7 | 17 | 19..=23);
        let frame_length = if general && r.flag() { 960 } else { 1024 };
        if matches!(aot, 1..=4) {
            if r.flag() {
                r.skip(14); // coreCoderDelay
            }
            r.flag(); // extensionFlag
            if channels == 0 {
                channels = Self::count_channels(&mut r);
            }
        }
        // Or said after it, where older players don't look.
        if !sbr && aot == 2 && r.bits_left() >= 16 && r.f(11) == 0x2B7 && kind(&mut r) == 5 && r.flag() {
            sbr = true;
            sbr_half = rate(&mut r)? == sample_rate;
            ps = r.bits_left() >= 12 && r.f(11) == 0x548 && r.flag();
        }
        Some(AudioSpecificConfig { object_type: aot, sample_rate, channels, frame_length, sbr, ps, sbr_half, sbr_headers: Vec::new(), sbr_from: 0 })
    }

    /// The channels of a program_config_element (4.4.1.1), read to its end.
    /// (Eight are configuration 7's number.)
    fn count_channels(r: &mut bits::BitReader) -> u8 {
        r.skip(10); // tag, kind, rate
        let groups = [r.f(4), r.f(4), r.f(4)];
        let (lfe, data, coupled) = (r.f(2), r.f(3), r.f(4));
        for bits in [4, 4, 3] {
            if r.flag() {
                r.skip(bits); // how to mix it down
            }
        }
        let mut n = lfe;
        for _ in 0..groups.iter().sum() {
            n += 1 + r.flag() as u32;
            r.skip(4);
        }
        r.skip((4 * lfe + 4 * data + 5 * coupled) as usize);
        r.byte_align();
        let comment = r.f(8) as usize;
        r.skip(8 * comment);
        if n == 8 { 7 } else { n as u8 }
    }

    /// The rate it decodes to.
    pub fn output_rate(&self) -> u32 {
        self.sample_rate << (self.sbr && !self.sbr_half) as u32
    }

    pub fn profile_name(&self) -> &'static str {
        if self.ps {
            return "HE-AACv2";
        } else if self.sbr {
            return "HE-AAC";
        }
        match self.object_type {
            1 => "AAC Main",
            2 => "AAC-LC",
            3 => "AAC SSR",
            4 => "AAC LTP",
            23 => "AAC-LD",
            39 => "AAC-ELD",
            _ => "AAC",
        }
    }
}

fn describe_avcc(d: &[u8]) -> String {
    if d.len() < 4 || d[0] != 1 {
        return "H.264".into();
    }
    let prof = match d[1] {
        66 => "Baseline",
        77 => "Main",
        88 => "Extended",
        100 => "High",
        110 => "High 10",
        122 => "High 4:2:2",
        244 => "High 4:4:4",
        _ => "",
    };
    format!("H.264 {} L{}.{}", prof, d[3] / 10, d[3] % 10)
}

#[derive(Clone, Debug)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub container: Container,
    pub file_size: u64,
    /// Seconds.
    pub duration: f64,
    pub title: String,
    pub streams: Vec<StreamInfo>,
}

impl MediaInfo {
    pub fn file_name(&self) -> String {
        self.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    }
    pub fn video(&self) -> Option<&StreamInfo> {
        self.streams.iter().find(|s| s.kind == StreamKind::Video)
    }
    pub fn audio(&self) -> impl Iterator<Item = &StreamInfo> {
        self.streams.iter().filter(|s| s.kind == StreamKind::Audio)
    }
    /// Short one-line summary for lists.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(v) = self.video() {
            parts.push(format!("{} {}x{} {}fps", v.codec.name(), v.width, v.height, fmt_fps(v.fps)));
        }
        let na = self.audio().count();
        if na > 0 {
            parts.push(format!("{na} audio"));
        }
        parts.join("  ")
    }
}

pub fn fmt_fps(f: f64) -> String {
    if (f - f.round()).abs() < 0.005 {
        format!("{}", f.round() as i64)
    } else {
        format!("{:.3}", f)
    }
}

#[derive(Clone, Debug)]
pub struct Packet {
    pub stream: usize,
    /// The picture's transparency, where the container carries it beside the
    /// picture (Matroska BlockAdditions, ID 1: a second VP9 frame).
    pub alpha: Option<Vec<u8>>,
    /// Presentation time in seconds.
    pub pts: f64,
    /// Duration in seconds (0 if unknown).
    pub dur: f64,
    pub key: bool,
    pub data: Vec<u8>,
    /// Where `data` is in the file, as it is there (Matroska, MP4): it can be
    /// read again from there later instead of being kept.
    pub pos: Option<u64>,
}

/// Something a demuxer can read: a file, or bytes in memory.
pub trait ReadSeek: std::io::Read + std::io::Seek + Send {}
impl<T: std::io::Read + std::io::Seek + Send> ReadSeek for T {}
pub type Input = Box<dyn ReadSeek>;

pub trait Demuxer {
    fn info(&self) -> &MediaInfo;
    fn info_mut(&mut self) -> &mut MediaInfo;
    /// Next packet in file order, `None` at end of stream.
    fn next_packet(&mut self) -> Result<Option<Packet>>;
    /// Position so that the next packets start at (or just before) `t` seconds,
    /// at a video keyframe where possible.
    fn seek(&mut self, t: f64) -> Result<()>;
}

/// Open a media file with the matching demuxer (detected by content).
pub fn open(path: &Path) -> Result<Box<dyn Demuxer>> {
    let mut d = open_container(path)?;
    // MPEG-2 in MOV, MP4 and MKV files: what it is may be written only in the stream itself.
    let bare = |s: &StreamInfo| s.codec == Codec::Mpeg2 && mpeg2::Sequence::find(&s.extradata).is_none();
    if let Some(i) = d.info().streams.iter().position(bare) {
        let mut look = open_container(path)?;
        for _ in 0..1000 {
            let Some(p) = look.next_packet()? else { break };
            if p.stream == i && mpeg2::Sequence::find(&p.data).is_some() {
                let s = &mut d.info_mut().streams[i];
                s.extradata = mpeg2::sequence_bytes(&p.data);
                s.finalize();
                break;
            }
        }
    }
    Ok(d)
}

fn open_container(path: &Path) -> Result<Box<dyn Demuxer>> {
    let mut head = [0u8; 12];
    {
        use std::io::Read;
        let mut f = std::fs::File::open(path)?;
        let n = f.read(&mut head)?;
        if n < 8 {
            return err("file too small");
        }
    }
    if head[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        return Ok(Box::new(mkv::MkvDemuxer::open(path)?));
    }
    if &head[4..8] == b"ftyp" || &head[4..8] == b"moov" || &head[4..8] == b"mdat" || &head[4..8] == b"wide" || &head[4..8] == b"free" {
        return Ok(Box::new(mp4::Mp4Demuxer::open(path)?));
    }
    if avi::is_avi(&head) {
        return Ok(Box::new(avi::AviDemuxer::open(path)?));
    }
    if mpeg_ps::is_ps(&head) {
        return Ok(Box::new(mpeg_ps::PsDemuxer::open(path)?));
    }
    // Transport stream: a sync byte every 188 bytes (or 192 in .m2ts).
    if head[0] == 0x47 || head[4] == 0x47 {
        return Ok(Box::new(ts::TsDemuxer::open(path)?));
    }
    err("unsupported file format (supported: MKV/WebM, MP4/MOV, MPEG-TS, MPEG-PS, AVI)")
}

/// Read only the headers of a file (video containers, then audio files).
pub fn probe(path: &Path) -> Result<MediaInfo> {
    match open(path) {
        Ok(d) => Ok(d.info().clone()),
        Err(e) => audiofile::probe(path).map_err(|ae| {
            if is_audio_file(path) {
                ae
            } else {
                e
            }
        }),
    }
}

/// True for audio-only file extensions (MP3, WAV, FLAC, ...).
pub fn is_audio_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| audiofile::AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub const MEDIA_EXTENSIONS: [&str; 17] = ["mkv", "webm", "mp4", "mov", "m4v", "m4a", "ts", "m2ts", "mts", "avi", "mpg", "mpeg", "vob", "mod", "m2v", "m1v", "mpv"];

pub fn is_media_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| MEDIA_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
        || is_audio_file(p)
}

pub mod av1_tables;
