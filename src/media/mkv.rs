// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Matroska / WebM demuxer (EBML). Handles SimpleBlock and BlockGroup,
//! Xiph / EBML / fixed lacing, unknown-size clusters (live recordings), and
//! cue-based seeking with a cluster-scan fallback.

use super::pcm::{Format, Samples};
use super::{err, Codec, Container, Demuxer, MediaInfo, Packet, Result, StreamInfo, StreamKind};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

// Element IDs (with length marker bits, as written in the file).
const ID_EBML: u32 = 0x1A45DFA3;
const ID_DOCTYPE: u32 = 0x4282;
const ID_SEGMENT: u32 = 0x18538067;
const ID_SEEKHEAD: u32 = 0x114D9B74;
const ID_SEEK: u32 = 0x4DBB;
const ID_SEEKID: u32 = 0x53AB;
const ID_SEEKPOS: u32 = 0x53AC;
const ID_INFO: u32 = 0x1549A966;
const ID_TIMESCALE: u32 = 0x2AD7B1;
const ID_DURATION: u32 = 0x4489;
const ID_TITLE: u32 = 0x7BA9;
const ID_TRACKS: u32 = 0x1654AE6B;
const ID_TRACKENTRY: u32 = 0xAE;
const ID_TRACKNUMBER: u32 = 0xD7;
const ID_TRACKTYPE: u32 = 0x83;
const ID_FLAGDEFAULT: u32 = 0x88;
const ID_CODECID: u32 = 0x86;
const ID_CODECPRIVATE: u32 = 0x63A2;
const ID_NAME: u32 = 0x536E;
const ID_LANGUAGE: u32 = 0x22B59C;
const ID_LANGUAGE_BCP47: u32 = 0x22B59D;
const ID_DEFAULTDURATION: u32 = 0x23E383;
const ID_VIDEO: u32 = 0xE0;
const ID_PIXELWIDTH: u32 = 0xB0;
const ID_PIXELHEIGHT: u32 = 0xBA;
const ID_ALPHAMODE: u32 = 0x53C0;
const ID_BLOCKADDITIONS: u32 = 0x75A1;
const ID_BLOCKMORE: u32 = 0xA6;
const ID_BLOCKADDID: u32 = 0xEE;
const ID_BLOCKADDITIONAL: u32 = 0xA5;
const ID_AUDIO: u32 = 0xE1;
const ID_SAMPLINGFREQ: u32 = 0xB5;
const ID_CHANNELS: u32 = 0x9F;
const ID_BITDEPTH: u32 = 0x6264;
const ID_CUES: u32 = 0x1C53BB6B;
const ID_CUEPOINT: u32 = 0xBB;
const ID_CUETIME: u32 = 0xB3;
const ID_CUETRACKPOS: u32 = 0xB7;
const ID_CUETRACK: u32 = 0xF7;
const ID_CUECLUSTERPOS: u32 = 0xF1;
const ID_CLUSTER: u32 = 0x1F43B675;
const ID_TIMESTAMP: u32 = 0xE7;
const ID_SIMPLEBLOCK: u32 = 0xA3;
const ID_BLOCKGROUP: u32 = 0xA0;
const ID_BLOCK: u32 = 0xA1;
const ID_BLOCKDURATION: u32 = 0x9B;
const ID_REFERENCEBLOCK: u32 = 0xFB;

/// Level-1 elements: seeing one of these ends an unknown-size cluster.
const TOP_LEVEL: [u32; 9] =
    [ID_SEEKHEAD, ID_INFO, ID_TRACKS, ID_CUES, ID_CLUSTER, 0x1254C367, 0x1043A770, 0x1941A469, ID_SEGMENT];

const UNKNOWN: u64 = u64::MAX;

struct Reader {
    r: BufReader<super::Input>,
    pos: u64,
    len: u64,
}

impl Reader {
    fn seek(&mut self, p: u64) -> Result<()> {
        if p != self.pos {
            self.r.seek(SeekFrom::Start(p))?;
            self.pos = p;
        }
        Ok(())
    }
    fn byte(&mut self) -> Result<u8> {
        let mut b = [0u8];
        self.r.read_exact(&mut b)?;
        self.pos += 1;
        Ok(b[0])
    }
    fn bytes(&mut self, n: u64) -> Result<Vec<u8>> {
        if n > 256 * 1024 * 1024 || self.pos + n > self.len {
            return err(format!("element size {n} exceeds file"));
        }
        let mut v = vec![0u8; n as usize];
        self.r.read_exact(&mut v)?;
        self.pos += n;
        Ok(v)
    }
    fn skip(&mut self, n: u64) -> Result<()> {
        let p = self.pos.saturating_add(n).min(self.len);
        self.r.seek_relative((p - self.pos) as i64)?;
        self.pos = p;
        Ok(())
    }
    /// Element ID (keeps marker bits). Returns None at EOF.
    fn id(&mut self) -> Result<Option<u32>> {
        if self.pos >= self.len {
            return Ok(None);
        }
        let b0 = self.byte()?;
        let len = b0.leading_zeros() + 1;
        if len > 4 {
            return err(format!("invalid element id at {}", self.pos - 1));
        }
        let mut v = b0 as u32;
        for _ in 1..len {
            v = (v << 8) | self.byte()? as u32;
        }
        Ok(Some(v))
    }
    /// Element data size (marker stripped). All-ones = UNKNOWN.
    fn size(&mut self) -> Result<u64> {
        let b0 = self.byte()?;
        let len = b0.leading_zeros() + 1;
        if len > 8 {
            return err("invalid element size");
        }
        let mut v = (b0 as u64) & (0xFF >> len);
        let mut all_ones = v == (0xFF >> len) as u64;
        for _ in 1..len {
            let b = self.byte()?;
            all_ones &= b == 0xFF;
            v = (v << 8) | b as u64;
        }
        Ok(if all_ones { UNKNOWN } else { v })
    }
    fn header(&mut self) -> Result<Option<(u32, u64)>> {
        match self.id()? {
            Some(id) => Ok(Some((id, self.size()?))),
            None => Ok(None),
        }
    }
    fn uint(&mut self, n: u64) -> Result<u64> {
        let b = self.bytes(n.min(8))?;
        Ok(b.iter().fold(0u64, |a, x| (a << 8) | *x as u64))
    }
    fn float(&mut self, n: u64) -> Result<f64> {
        let b = self.bytes(n)?;
        Ok(match n {
            4 => f32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64,
            8 => f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            _ => 0.0,
        })
    }
    fn string(&mut self, n: u64) -> Result<String> {
        let b = self.bytes(n)?;
        let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
        Ok(String::from_utf8_lossy(&b[..end]).into_owned())
    }
}

/// Parse a size-style vint from a byte slice (used inside blocks).
fn vint(d: &[u8]) -> Option<(u64, usize)> {
    let b0 = *d.first()?;
    let len = b0.leading_zeros() as usize + 1;
    if len > 8 || d.len() < len {
        return None;
    }
    let mut v = (b0 as u64) & (0xFF >> len);
    for b in &d[1..len] {
        v = (v << 8) | *b as u64;
    }
    Some((v, len))
}

#[derive(Clone, Copy)]
struct Cue {
    time: u64,
    track: u64,
    cluster_pos: u64,
}

struct TrackMap {
    stream: usize,
    default_duration_ns: u64,
}

pub struct MkvDemuxer {
    rd: Reader,
    info: MediaInfo,
    timescale: u64,
    segment_data: u64,
    first_cluster: u64,
    tracks: HashMap<u64, TrackMap>,
    cues: Vec<Cue>,
    cluster_ts: u64,
    queue: VecDeque<Packet>,
    /// A packet has been read (what goes wrong after that is a damaged patch or a cut-off end).
    started: bool,
}

fn codec_from_id(id: &str) -> (Codec, StreamKind) {
    let k = if id.starts_with("V_") {
        StreamKind::Video
    } else if id.starts_with("A_") {
        StreamKind::Audio
    } else if id.starts_with("S_") {
        StreamKind::Subtitle
    } else {
        StreamKind::Other
    };
    let c = match id {
        "V_AV1" => Codec::Av1,
        "V_MPEG4/ISO/AVC" => Codec::H264,
        "V_MPEGH/ISO/HEVC" => Codec::Hevc,
        "V_VP9" => Codec::Vp9,
        "V_VP8" => Codec::Vp8,
        "V_MJPEG" => Codec::Mjpeg,
        "V_MPEG2" | "V_MPEG1" => Codec::Mpeg2,
        "A_OPUS" => Codec::Opus,
        "A_VORBIS" => Codec::Vorbis,
        "A_FLAC" => Codec::Flac,
        "A_ALAC" => Codec::Alac,
        "A_MPEG/L3" | "A_MPEG/L2" => Codec::Mp3,
        "A_AC3" => Codec::Ac3,
        "A_EAC3" => Codec::Eac3,
        _ if id.starts_with("A_AAC") => Codec::Aac,
        _ if id.starts_with("A_PCM") => Codec::Pcm,
        _ if id.starts_with("S_TEXT") => Codec::Text,
        _ => Codec::Unknown,
    };
    (c, k)
}

impl MkvDemuxer {
    pub fn open(path: &Path) -> Result<Self> {
        let f = File::open(path)?;
        let len = f.metadata()?.len();
        Self::open_input(Box::new(f), len, path)
    }

    /// From any source (a file, or bytes in memory); `path` only names it.
    pub fn open_input(f: super::Input, len: u64, path: &Path) -> Result<Self> {
        let mut rd = Reader { r: BufReader::with_capacity(256 * 1024, f), pos: 0, len };

        let Some((id, sz)) = rd.header()? else { return err("empty file") };
        if id != ID_EBML {
            return err("not a Matroska file");
        }
        let ebml_end = rd.pos + sz;
        let mut doctype = String::new();
        while rd.pos < ebml_end {
            let Some((cid, csz)) = rd.header()? else { break };
            if cid == ID_DOCTYPE {
                doctype = rd.string(csz)?;
            } else {
                rd.skip(csz)?;
            }
        }
        if doctype != "matroska" && doctype != "webm" {
            return err(format!("unsupported EBML doctype '{doctype}'"));
        }
        rd.seek(ebml_end)?;

        // Find the Segment.
        let (seg_start, seg_end) = loop {
            let Some((id, sz)) = rd.header()? else { return err("no Segment element") };
            if id == ID_SEGMENT {
                let s = rd.pos;
                break (s, if sz == UNKNOWN { len } else { (s + sz).min(len) });
            }
            rd.skip(sz)?;
        };

        let mut d = MkvDemuxer {
            rd,
            info: MediaInfo {
                path: path.to_path_buf(),
                container: Container::Matroska,
                file_size: len,
                duration: 0.0,
                title: String::new(),
                streams: Vec::new(),
            },
            timescale: 1_000_000,
            segment_data: seg_start,
            first_cluster: 0,
            tracks: HashMap::new(),
            cues: Vec::new(),
            cluster_ts: 0,
            started: false,
            queue: VecDeque::new(),
        };

        // Walk level-1 elements until the first cluster.
        let mut duration_ticks = 0.0;
        let mut cues_pos = None;
        while d.rd.pos < seg_end {
            let start = d.rd.pos;
            let Some((id, sz)) = d.rd.header()? else { break };
            match id {
                ID_INFO => duration_ticks = d.parse_info(sz)?,
                ID_TRACKS => d.parse_tracks(sz)?,
                ID_SEEKHEAD => cues_pos = d.parse_seekhead(sz)?.or(cues_pos),
                ID_CUES => d.parse_cues(sz)?,
                ID_CLUSTER => {
                    d.first_cluster = start;
                    break;
                }
                _ => {
                    if sz == UNKNOWN {
                        return err("unknown-size element before clusters");
                    }
                    d.rd.skip(sz)?;
                }
            }
        }
        if d.first_cluster == 0 {
            return err("no clusters (file has no media data)");
        }
        if d.info.streams.is_empty() {
            return err("no tracks");
        }
        // Cues normally sit after the clusters; the SeekHead tells us where.
        if d.cues.is_empty() {
            if let Some(p) = cues_pos {
                let abs = seg_start + p;
                if abs < len {
                    d.rd.seek(abs)?;
                    if let Some((ID_CUES, sz)) = d.rd.header()? {
                        let _ = d.parse_cues(sz); // a broken index is not fatal
                    }
                }
            }
        }
        d.info.duration = duration_ticks * d.timescale as f64 / 1e9;
        if d.info.duration <= 0.0 {
            d.info.duration = d.scan_duration()?;
        }
        if d.info.streams.iter().any(|s| s.kind == StreamKind::Video && s.fps <= 0.0) {
            d.estimate_fps()?;
        }
        for s in &mut d.info.streams {
            s.finalize();
        }
        d.rd.seek(d.first_cluster)?;
        d.cluster_ts = 0;
        d.queue.clear();
        Ok(d)
    }

    /// Frame rate from packet timestamps when DefaultDuration is absent.
    fn estimate_fps(&mut self) -> Result<()> {
        self.rd.seek(self.first_cluster)?;
        self.cluster_ts = 0;
        let mut pts: HashMap<usize, Vec<f64>> = HashMap::new();
        for _ in 0..20_000 {
            let Some(p) = self.next_packet()? else { break };
            let s = &self.info.streams[p.stream];
            if s.kind == StreamKind::Video && s.fps <= 0.0 {
                pts.entry(p.stream).or_default().push(p.pts);
            }
            if !pts.is_empty() && pts.values().all(|v| v.len() >= 300) {
                break;
            }
        }
        self.queue.clear();
        for (si, mut v) in pts {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            if v.len() > 1 {
                let span = v[v.len() - 1] - v[0];
                if span > 0.0 {
                    self.info.streams[si].fps = super::mp4::snap_fps((v.len() - 1) as f64 / span);
                }
            }
        }
        Ok(())
    }

    fn children(&mut self, size: u64) -> Result<u64> {
        if size == UNKNOWN {
            return err("unexpected unknown-size master element");
        }
        Ok(self.rd.pos + size)
    }

    fn parse_info(&mut self, size: u64) -> Result<f64> {
        let end = self.children(size)?;
        let mut dur = 0.0;
        while self.rd.pos < end {
            let Some((id, sz)) = self.rd.header()? else { break };
            match id {
                ID_TIMESCALE => self.timescale = self.rd.uint(sz)?.max(1),
                ID_DURATION => dur = self.rd.float(sz)?,
                ID_TITLE => self.info.title = self.rd.string(sz)?,
                _ => self.rd.skip(sz)?,
            }
        }
        Ok(dur)
    }

    fn parse_seekhead(&mut self, size: u64) -> Result<Option<u64>> {
        let end = self.children(size)?;
        let mut cues = None;
        while self.rd.pos < end {
            let Some((id, sz)) = self.rd.header()? else { break };
            if id != ID_SEEK {
                self.rd.skip(sz)?;
                continue;
            }
            let se = self.rd.pos + sz;
            let (mut sid, mut spos) = (0u64, None);
            while self.rd.pos < se {
                let Some((cid, csz)) = self.rd.header()? else { break };
                match cid {
                    ID_SEEKID => sid = self.rd.uint(csz)?,
                    ID_SEEKPOS => spos = Some(self.rd.uint(csz)?),
                    _ => self.rd.skip(csz)?,
                }
            }
            if sid == ID_CUES as u64 {
                cues = spos;
            }
        }
        Ok(cues)
    }

    fn parse_tracks(&mut self, size: u64) -> Result<()> {
        let end = self.children(size)?;
        while self.rd.pos < end {
            let Some((id, sz)) = self.rd.header()? else { break };
            if id != ID_TRACKENTRY {
                self.rd.skip(sz)?;
                continue;
            }
            let te = self.rd.pos + sz;
            let mut s = StreamInfo::new(self.info.streams.len(), 0, StreamKind::Other);
            s.default = true;
            let mut track_type = 0;
            let mut default_dur = 0u64;
            let mut bits = 0u16;
            while self.rd.pos < te {
                let Some((cid, csz)) = self.rd.header()? else { break };
                match cid {
                    ID_TRACKNUMBER => s.track_id = self.rd.uint(csz)?,
                    ID_TRACKTYPE => track_type = self.rd.uint(csz)?,
                    ID_FLAGDEFAULT => s.default = self.rd.uint(csz)? != 0,
                    ID_CODECID => s.codec_tag = self.rd.string(csz)?,
                    ID_CODECPRIVATE => s.extradata = self.rd.bytes(csz)?,
                    ID_NAME => s.name = self.rd.string(csz)?,
                    ID_LANGUAGE if s.language.is_empty() => s.language = self.rd.string(csz)?,
                    ID_LANGUAGE_BCP47 => s.language = self.rd.string(csz)?,
                    ID_DEFAULTDURATION => default_dur = self.rd.uint(csz)?,
                    ID_VIDEO => {
                        let ve = self.rd.pos + csz;
                        while self.rd.pos < ve {
                            let Some((vid, vsz)) = self.rd.header()? else { break };
                            match vid {
                                ID_PIXELWIDTH => s.width = self.rd.uint(vsz)? as u32,
                                ID_PIXELHEIGHT => s.height = self.rd.uint(vsz)? as u32,
                                ID_ALPHAMODE => s.alpha = self.rd.uint(vsz)? == 1,
                                _ => self.rd.skip(vsz)?,
                            }
                        }
                    }
                    ID_AUDIO => {
                        let ae = self.rd.pos + csz;
                        while self.rd.pos < ae {
                            let Some((aid, asz)) = self.rd.header()? else { break };
                            match aid {
                                ID_SAMPLINGFREQ => s.sample_rate = self.rd.float(asz)?.round() as u32,
                                ID_CHANNELS => s.channels = self.rd.uint(asz)? as u16,
                                ID_BITDEPTH => bits = self.rd.uint(asz)? as u16,
                                _ => self.rd.skip(asz)?,
                            }
                        }
                    }
                    _ => self.rd.skip(csz)?,
                }
            }
            self.rd.seek(te)?;
            let (codec, kind) = codec_from_id(&s.codec_tag);
            s.codec = codec;
            s.kind = match track_type {
                1 => StreamKind::Video,
                2 => StreamKind::Audio,
                17 => StreamKind::Subtitle,
                _ => kind,
            };
            if default_dur > 0 && s.kind == StreamKind::Video {
                s.fps = 1e9 / default_dur as f64;
            }
            if s.channels == 0 && s.kind == StreamKind::Audio {
                s.channels = 1; // Matroska default
            }
            if s.sample_rate == 0 && s.kind == StreamKind::Audio {
                s.sample_rate = 8000; // Matroska default
            }
            s.pcm = match s.codec_tag.as_str() {
                "A_PCM/INT/LIT" if bits == 8 => Format::new(Samples::Unsigned, 8, false, s.channels),
                "A_PCM/INT/LIT" => Format::new(Samples::Signed, bits, false, s.channels),
                "A_PCM/INT/BIG" => Format::new(Samples::Signed, bits, true, s.channels),
                "A_PCM/FLOAT/IEEE" => Format::new(Samples::Float, bits, false, s.channels),
                _ => None,
            };
            // Kept as in an AVI file: the codec's name is in the private data.
            if s.codec_tag == "V_MS/VFW/FOURCC" && s.extradata.get(16..20).is_some_and(|c| c.eq_ignore_ascii_case(b"MJPG")) {
                s.codec = Codec::Mjpeg;
            }
            if s.codec == Codec::Mjpeg {
                s.extradata.clear();
            }
            self.tracks.insert(s.track_id, TrackMap { stream: s.index, default_duration_ns: default_dur });
            self.info.streams.push(s);
        }
        Ok(())
    }

    fn parse_cues(&mut self, size: u64) -> Result<()> {
        let end = self.children(size)?;
        while self.rd.pos < end {
            let Some((id, sz)) = self.rd.header()? else { break };
            if id != ID_CUEPOINT {
                self.rd.skip(sz)?;
                continue;
            }
            let pe = self.rd.pos + sz;
            let mut time = 0;
            while self.rd.pos < pe {
                let Some((cid, csz)) = self.rd.header()? else { break };
                match cid {
                    ID_CUETIME => time = self.rd.uint(csz)?,
                    ID_CUETRACKPOS => {
                        let tpe = self.rd.pos + csz;
                        let (mut track, mut pos) = (0, None);
                        while self.rd.pos < tpe {
                            let Some((tid, tsz)) = self.rd.header()? else { break };
                            match tid {
                                ID_CUETRACK => track = self.rd.uint(tsz)?,
                                ID_CUECLUSTERPOS => pos = Some(self.rd.uint(tsz)?),
                                _ => self.rd.skip(tsz)?,
                            }
                        }
                        if let Some(p) = pos {
                            self.cues.push(Cue { time, track, cluster_pos: p });
                        }
                    }
                    _ => self.rd.skip(csz)?,
                }
            }
        }
        self.cues.sort_by_key(|c| c.time);
        Ok(())
    }

    /// Duration fallback: the last packet timestamp found by reading packets.
    fn scan_duration(&mut self) -> Result<f64> {
        self.rd.seek(self.first_cluster)?;
        let mut last: f64 = 0.0;
        while let Some(p) = self.next_packet()? {
            last = last.max(p.pts + p.dur);
        }
        self.queue.clear();
        Ok(last)
    }

    fn ticks_to_secs(&self, t: i64) -> f64 {
        t as f64 * self.timescale as f64 / 1e9
    }

    /// A block read from byte `at` of the file.
    fn parse_block(&mut self, data: Vec<u8>, at: u64, simple: bool, key_hint: bool, block_dur: Option<u64>) {
        let Some((track, n)) = vint(&data) else { return };
        let Some(tm) = self.tracks.get(&track) else { return };
        if data.len() < n + 3 {
            return;
        }
        let rel = i16::from_be_bytes([data[n], data[n + 1]]) as i64;
        let flags = data[n + 2];
        let key = if simple { flags & 0x80 != 0 } else { key_hint };
        let stream = tm.stream;
        let dd = tm.default_duration_ns;
        let payload = &data[n + 3..];
        let ts = self.cluster_ts as i64 + rel;
        let base = self.ticks_to_secs(ts);
        let frame_dur = if dd > 0 { dd as f64 / 1e9 } else { 0.0 };

        let frames: Vec<&[u8]> = match (flags >> 1) & 3 {
            0 => vec![payload],
            lacing => match split_lace(payload, lacing) {
                Some(f) => f,
                None => return,
            },
        };
        let count = frames.len();
        let total_dur = block_dur.map(|d| self.ticks_to_secs(d as i64));
        for (i, f) in frames.into_iter().enumerate() {
            let dur = if frame_dur > 0.0 {
                frame_dur
            } else {
                total_dur.map(|d| d / count as f64).unwrap_or(0.0)
            };
            self.queue.push_back(Packet {
                stream,
                alpha: None,
                pts: base + i as f64 * dur,
                dur,
                key: key && i == 0,
                pos: Some(at + (f.as_ptr() as usize - data.as_ptr() as usize) as u64),
                data: f.to_vec(),
            });
        }
    }
}

fn split_lace(p: &[u8], lacing: u8) -> Option<Vec<&[u8]>> {
    let count = *p.first()? as usize + 1;
    let mut off = 1;
    let mut sizes = Vec::with_capacity(count);
    match lacing {
        1 => {
            // Xiph
            for _ in 0..count - 1 {
                let mut s = 0usize;
                loop {
                    let b = *p.get(off)?;
                    off += 1;
                    s += b as usize;
                    if b != 255 {
                        break;
                    }
                }
                sizes.push(s);
            }
        }
        3 => {
            // EBML: first size unsigned, then signed differences
            let (first, n) = vint(&p[off..])?;
            off += n;
            sizes.push(first as usize);
            let mut prev = first as i64;
            for _ in 1..count - 1 {
                let (raw, n) = vint(&p[off..])?;
                off += n;
                let bias = (1i64 << (7 * n - 1)) - 1;
                prev += raw as i64 - bias;
                if prev < 0 {
                    return None;
                }
                sizes.push(prev as usize);
            }
        }
        2 => {
            // Fixed
            let each = (p.len() - off) / count;
            sizes = vec![each; count - 1];
        }
        _ => return None,
    }
    let used: usize = sizes.iter().sum();
    if off + used > p.len() {
        return None;
    }
    sizes.push(p.len() - off - used);
    let mut out = Vec::with_capacity(count);
    for s in sizes {
        out.push(&p[off..off + s]);
        off += s;
    }
    Some(out)
}

impl Demuxer for MkvDemuxer {
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn info_mut(&mut self) -> &mut MediaInfo {
        &mut self.info
    }

    /// A recording cut off part way (a crash, a full disk) plays up to there; a
    /// damaged patch is passed over to the next cluster.
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            match self.read_packet() {
                Ok(p) => {
                    self.started |= p.is_some();
                    return Ok(p);
                }
                Err(e) if !self.next_cluster()? => return if self.started { Ok(None) } else { Err(e) },
                Err(_) => {}
            }
        }
    }

    fn seek(&mut self, t: f64) -> Result<()> {
        self.queue.clear();
        let ticks = (t.max(0.0) * 1e9 / self.timescale as f64) as u64;
        let video_track = self
            .info
            .streams
            .iter()
            .find(|s| s.kind == StreamKind::Video)
            .map(|s| s.track_id);
        let mut target = self.first_cluster;
        if self.cues.is_empty() {
            target = self.seek_unindexed(t, ticks)?;
        } else {
            for c in &self.cues {
                if c.time > ticks {
                    break;
                }
                if video_track.is_none_or(|v| v == c.track) {
                    target = self.segment_data + c.cluster_pos;
                }
            }
        }
        self.go(target)
    }
}

impl MkvDemuxer {
    /// Reading goes on at `pos` (moved there for real: after a failed read the
    /// file may not be where `rd.pos` says).
    fn go(&mut self, pos: u64) -> Result<()> {
        self.rd.r.seek(SeekFrom::Start(pos))?;
        self.rd.pos = pos;
        self.queue.clear();
        self.cluster_ts = 0;
        Ok(())
    }

    /// No index: the cluster to read from for `t` (`ticks`), early enough to
    /// hold a key frame of the video at or before it.
    fn seek_unindexed(&mut self, t: f64, ticks: u64) -> Result<u64> {
        // (Past the end: from its end.)
        let end = self.info.duration;
        let (t, ticks) = if end > 0.0 && t > end { (end, (end * 1e9 / self.timescale.max(1) as f64) as u64) } else { (t, ticks) };
        let video = self.info.streams.iter().find(|s| s.kind == StreamKind::Video).map(|s| s.index);
        let sec = (1e9 / self.timescale.max(1) as f64) as u64;
        let mut target = self.cluster_before(ticks)?;
        let Some(video) = video else { return Ok(target) };
        for back in [0, 4, 12, 40] {
            if back > 0 {
                target = self.cluster_before(ticks.saturating_sub(back * sec))?;
            }
            self.go(target)?;
            while let Ok(Some(p)) = self.read_packet() {
                if p.stream != video {
                    continue;
                }
                if p.key && p.pts <= t + 1e-3 {
                    return Ok(target);
                }
                if p.pts > t + 1.0 {
                    break;
                }
            }
            if target == self.first_cluster {
                break;
            }
        }
        Ok(target)
    }

    /// The last cluster starting at or before `ticks` (the first, when none
    /// does): from header to header, or, in a recording whose clusters don't
    /// say how long they are, by halving the file.
    fn cluster_before(&mut self, ticks: u64) -> Result<u64> {
        let mut target = self.first_cluster;
        let mut pos = self.first_cluster;
        loop {
            self.go(pos)?;
            // (A cut-off end: the last whole cluster.)
            let Ok(Some((id, sz))) = self.rd.header() else { return Ok(target) };
            if id != ID_CLUSTER {
                return Ok(target);
            }
            let body = self.rd.pos;
            let mut ts = None;
            if let Ok(Some((ID_TIMESTAMP, tsz))) = self.rd.header() {
                ts = self.rd.uint(tsz).ok();
            }
            match ts {
                Some(ts) if ts <= ticks => target = pos,
                _ => return Ok(target),
            }
            if sz == UNKNOWN {
                break;
            }
            pos = body.saturating_add(sz);
        }
        let (mut lo, mut hi) = (target, self.rd.len);
        while hi - lo > 1 << 20 {
            let mid = lo + (hi - lo) / 2;
            match self.cluster_from(mid)? {
                Some((p, ts)) if ts <= ticks => lo = p,
                _ => hi = mid,
            }
        }
        while let Some((p, ts)) = self.cluster_from(lo + 4)? {
            if ts > ticks {
                break;
            }
            lo = p;
        }
        Ok(lo)
    }

    /// The first cluster at or after byte `at`: where it starts, and its time.
    fn cluster_from(&mut self, mut at: u64) -> Result<Option<(u64, u64)>> {
        loop {
            self.rd.pos = at;
            if !self.next_cluster()? {
                return Ok(None);
            }
            let p = self.rd.pos;
            // (The same four bytes inside a picture are not followed by a time.)
            if let Ok(Some(_)) = self.rd.header() {
                if let Ok(Some((ID_TIMESTAMP, n @ 1..=8))) = self.rd.header() {
                    if let Ok(ts) = self.rd.uint(n) {
                        return Ok(Some((p, ts)));
                    }
                }
            }
            at = p + 4;
        }
    }

    /// To the next cluster after a place that can't be read; false: there is none.
    fn next_cluster(&mut self) -> Result<bool> {
        let mut at = self.rd.pos;
        self.rd.r.seek(SeekFrom::Start(at))?;
        let mut last = [0u8; 4];
        loop {
            let buf = self.rd.r.fill_buf()?;
            let n = buf.len();
            if n == 0 {
                self.rd.pos = at;
                return Ok(false);
            }
            for (i, &b) in buf.iter().enumerate() {
                last = [last[1], last[2], last[3], b];
                if u32::from_be_bytes(last) == ID_CLUSTER {
                    let p = at + i as u64 - 3;
                    self.rd.r.seek(SeekFrom::Start(p))?;
                    self.rd.pos = p;
                    return Ok(true);
                }
            }
            self.rd.r.consume(n);
            at += n as u64;
        }
    }

    fn read_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            if let Some(p) = self.queue.pop_front() {
                return Ok(Some(p));
            }
            let Some((id, sz)) = self.rd.header()? else { return Ok(None) };
            match id {
                // Enter clusters / block groups: their children follow inline.
                ID_CLUSTER => {}
                ID_TIMESTAMP => self.cluster_ts = self.rd.uint(sz)?,
                ID_SIMPLEBLOCK => {
                    let at = self.rd.pos;
                    let d = self.rd.bytes(sz)?;
                    self.parse_block(d, at, true, false, None);
                }
                ID_BLOCKGROUP => {
                    if sz == UNKNOWN {
                        return err("unknown-size BlockGroup");
                    }
                    let end = self.rd.pos + sz;
                    let (mut block, mut dur, mut has_ref) = (None, None, false);
                    let mut block_at = 0;
                    let mut alpha = None;
                    while self.rd.pos < end {
                        let Some((cid, csz)) = self.rd.header()? else { break };
                        match cid {
                            ID_BLOCK => {
                                block_at = self.rd.pos;
                                block = Some(self.rd.bytes(csz)?);
                            }
                            // BlockAdditions > BlockMore: BlockAddID (default 1), BlockAdditional.
                            ID_BLOCKADDITIONS => {
                                let ae = self.rd.pos + csz;
                                while self.rd.pos < ae {
                                    let Some((mid, msz)) = self.rd.header()? else { break };
                                    if mid != ID_BLOCKMORE {
                                        self.rd.skip(msz)?;
                                        continue;
                                    }
                                    let me = self.rd.pos + msz;
                                    let (mut add_id, mut data) = (1u64, None);
                                    while self.rd.pos < me {
                                        let Some((fid, fsz)) = self.rd.header()? else { break };
                                        match fid {
                                            ID_BLOCKADDID => add_id = self.rd.uint(fsz)?,
                                            ID_BLOCKADDITIONAL => data = Some(self.rd.bytes(fsz)?),
                                            _ => self.rd.skip(fsz)?,
                                        }
                                    }
                                    if add_id == 1 && data.is_some() {
                                        alpha = data;
                                    }
                                }
                            }
                            ID_BLOCKDURATION => dur = Some(self.rd.uint(csz)?),
                            ID_REFERENCEBLOCK => {
                                has_ref = true;
                                self.rd.skip(csz)?;
                            }
                            _ => self.rd.skip(csz)?,
                        }
                    }
                    if let Some(b) = block {
                        let before = self.queue.len();
                        self.parse_block(b, block_at, false, !has_ref, dur);
                        // (The addition belongs to the block's frame; laced blocks carry none.)
                        if self.queue.len() == before + 1 {
                            if let Some(p) = self.queue.back_mut() {
                                p.alpha = alpha;
                            }
                        }
                    }
                }
                _ => {
                    if sz == UNKNOWN {
                        if TOP_LEVEL.contains(&id) {
                            continue; // unknown-size level-1 element: descend
                        }
                        return err("unknown-size element in cluster");
                    }
                    if sz > self.rd.len.saturating_sub(self.rd.pos) {
                        return err("element runs past the end of the file");
                    }
                    self.rd.skip(sz)?;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recording cut off mid-frame plays up to there; a damaged patch is
    /// passed over to the next cluster.
    #[test]
    fn damaged_files_play_what_is_there() {
        fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
            let mut v = id.to_vec();
            v.extend_from_slice(&(0x0100_0000_0000_0000u64 | body.len() as u64).to_be_bytes());
            v.extend_from_slice(body);
            v
        }
        let cluster = |ts: u8| {
            let blocks: Vec<u8> = (0..4u8).flat_map(|k| el(&[0xA3], &[&[0x81, 0, k, 0x80][..], &[7; 50]].concat())).collect();
            el(&[0x1F, 0x43, 0xB6, 0x75], &[el(&[0xE7], &[ts]), blocks].concat())
        };
        let track = [el(&[0xD7], &[1]), el(&[0x83], &[2]), el(&[0x86], b"A_PCM/INT/LIT")].concat();
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &el(&[0xAE], &track));
        let head = [el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska")), vec![0x18, 0x53, 0x80, 0x67, 0x01, 255, 255, 255, 255, 255, 255, 255], tracks].concat();
        let [a, b, c] = [cluster(10), cluster(20), cluster(30)];
        let path = std::env::temp_dir().join(format!("tie-mkv-damage-{}.mkv", std::process::id()));
        let count = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            let mut d = MkvDemuxer::open(&path).unwrap();
            let mut n = 0;
            while let Some(p) = d.next_packet().unwrap() {
                n += (p.data.len() == 50) as usize;
            }
            assert!(d.seek(0.015).is_ok());
            n
        };
        let whole = [head.clone(), a.clone(), b.clone(), c.clone()].concat();
        assert_eq!(count(&whole), 12);
        assert_eq!(count(&whole[..whole.len() - 20]), 11, "cut off in the last block");
        let mut hole = whole.clone();
        let at = head.len() + a.len() + 30;
        hole[at..at + 120].fill(0);
        let n = count(&hole);
        assert!((8..12).contains(&n), "{n}");
        // Clusters that don't say how long they are (a live recording): still
        // found by time, back to one that holds a key frame.
        let track = [el(&[0xD7], &[1]), el(&[0x83], &[1]), el(&[0x86], b"V_MPEG4/ISO/AVC")].concat();
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &el(&[0xAE], &track));
        let mut file = [el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska")), vec![0x18, 0x53, 0x80, 0x67, 0x01, 255, 255, 255, 255, 255, 255, 255], tracks].concat();
        for n in 0..40u32 {
            file.extend([0x1F, 0x43, 0xB6, 0x75, 0x01, 255, 255, 255, 255, 255, 255, 255]);
            file.extend(el(&[0xE7], &(n * 1000).to_be_bytes()));
            for k in 0..4u32 {
                let key = if n % 4 == 0 && k == 0 { 0x80 } else { 0 };
                file.extend(el(&[0xA3], &[&[0x81][..], &((k * 250) as u16).to_be_bytes()[..], &[key], &vec![7; 30_000][..]].concat()));
            }
        }
        std::fs::write(&path, &file).unwrap();
        let mut d = MkvDemuxer::open(&path).unwrap();
        for t in [0.0f64, 3.9, 4.0, 18.3, 27.75, 39.9, 100.0] {
            d.seek(t).unwrap();
            let mut first = None;
            while let Some(p) = d.next_packet().unwrap() {
                if p.key {
                    first = Some(p.pts);
                    break;
                }
            }
            let (f, t) = (first.unwrap(), t.min(39.75));
            assert!(f <= t && t - f < 17.0 && (t < 16.0 || f > 0.0), "{t}: {f}");
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn xiph_lacing() {
        // 3 frames: sizes 2, 256 (255+1), rest=1
        let mut p = vec![2u8, 2, 255, 1];
        p.extend_from_slice(&[0xAA; 2]);
        p.extend_from_slice(&[0xBB; 256]);
        p.extend_from_slice(&[0xCC; 1]);
        let f = split_lace(&p, 1).unwrap();
        assert_eq!(f.iter().map(|x| x.len()).collect::<Vec<_>>(), vec![2, 256, 1]);
    }

    #[test]
    fn ebml_lacing() {
        // 3 frames: first size 4 (0x84), second diff +1 (0xC0 = 64 -> 64-63 = +1 -> 5), rest
        let mut p = vec![2u8, 0x84, 0xC0];
        p.extend_from_slice(&[1; 4]);
        p.extend_from_slice(&[2; 5]);
        p.extend_from_slice(&[3; 3]);
        let f = split_lace(&p, 3).unwrap();
        assert_eq!(f.iter().map(|x| x.len()).collect::<Vec<_>>(), vec![4, 5, 3]);
    }
}
