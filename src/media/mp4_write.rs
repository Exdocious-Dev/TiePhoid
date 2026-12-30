// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid's own MP4 writer (ISO/IEC 14496-12 base media file format, with
//! the AVC / HEVC sample entries of 14496-15, the AV1 one of the AV1-in-ISOBMFF
//! binding and the AAC one of 14496-14).
//!
//! The file is written in one pass: `ftyp`, then the samples into one `mdat`
//! as they come (a 64-bit size, patched at the end), then the `moov` index.
//! Samples of one track that arrive one after another share a chunk.
//! Times are in each track's own time scale; the caller gives decode times,
//! composition offsets (0 without reordering) and durations.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// Video formats the writer knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoKind {
    H264,
    Hevc,
    Av1,
}

impl VideoKind {
    /// The sample entry and its configuration box.
    fn boxes(self) -> (&'static [u8; 4], &'static [u8; 4]) {
        match self {
            VideoKind::H264 => (b"avc1", b"avcC"),
            VideoKind::Hevc => (b"hvc1", b"hvcC"),
            VideoKind::Av1 => (b"av01", b"av1C"),
        }
    }
}

/// What a track carries.
#[derive(Clone, Debug)]
pub enum TrackSpec {
    /// Video: format, picture size and its configuration record (avcC /
    /// hvcC / av1C contents, as the demuxer gives them in `extradata`).
    Video { kind: VideoKind, width: u16, height: u16, config: Vec<u8>, timescale: u32 },
    /// AAC: sample rate, channels and the AudioSpecificConfig; `name` is
    /// the track's title players show ("" = none), e.g. "English".
    Aac { rate: u32, channels: u16, asc: Vec<u8>, bitrate: u32, name: String },
}

impl TrackSpec {
    fn timescale(&self) -> u32 {
        match self {
            TrackSpec::Video { timescale, .. } => *timescale,
            TrackSpec::Aac { rate, .. } => *rate,
        }
    }
    fn is_video(&self) -> bool {
        matches!(self, TrackSpec::Video { .. })
    }
    fn name(&self) -> &str {
        match self {
            TrackSpec::Aac { name, .. } => name,
            _ => "",
        }
    }
}

#[derive(Default)]
struct Track {
    sizes: Vec<u32>,
    durs: Vec<u32>,
    cts: Vec<u32>,
    keys: Vec<u32>,
    /// (file offset, samples in it).
    chunks: Vec<(u64, u32)>,
    max_size: u32,
    /// Media time not shown at the start (e.g. AAC encoder priming).
    skip: u32,
    /// The shown length when shorter than the samples (sound past the picture's end).
    shown: Option<u64>,
}

/// An MP4 file being written.
pub struct Mp4Mux {
    f: BufWriter<File>,
    specs: Vec<TrackSpec>,
    tracks: Vec<Track>,
    /// Where the mdat's 64-bit size goes, and where its payload starts.
    mdat_at: u64,
    pos: u64,
    last: Option<usize>,
    /// The movie time scale: milliseconds, or the existing file's when adding to one.
    movie_scale: u32,
    /// Tracks already in the file (when adding to one): their trak boxes as
    /// they were, their length (movie scale), and the first free track id.
    foreign: Vec<u8>,
    foreign_dur: u64,
    first_id: u32,
}

/// The movie time scale of new files (milliseconds).
const MOVIE_SCALE: u32 = 1000;

impl Mp4Mux {
    pub fn create(path: &Path, specs: &[TrackSpec]) -> std::io::Result<Mp4Mux> {
        let mut f = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let mut head = Vec::new();
        let b = open(&mut head, b"ftyp");
        head.extend_from_slice(b"isom");
        put32(&mut head, 0x200);
        for brand in [b"isom", b"iso2", b"avc1", b"mp41"] {
            head.extend_from_slice(brand);
        }
        close(&mut head, b);
        let mdat_at = head.len() as u64;
        // mdat with a 64-bit size (size field 1), filled in by finish().
        put32(&mut head, 1);
        head.extend_from_slice(b"mdat");
        put64(&mut head, 0);
        f.write_all(&head)?;
        let pos = head.len() as u64;
        Ok(Mp4Mux { f, specs: specs.to_vec(), tracks: specs.iter().map(|_| Track::default()).collect(), mdat_at, pos, last: None, movie_scale: MOVIE_SCALE, foreign: Vec::new(), foreign_dur: 0, first_id: 1 })
    }

    /// Adds tracks to a finished MP4 whose index (moov) is its last box: the
    /// index is cut off, the new samples go after the existing data in a
    /// second mdat, and `finish` writes one index with the old tracks (kept
    /// byte for byte, their data unmoved) and the new ones.
    pub fn append_to(path: &Path, specs: &[TrackSpec]) -> std::io::Result<Mp4Mux> {
        use std::io::Read;
        let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
        let mut file = std::fs::OpenOptions::new().read(true).write(true).open(path)?;
        let len = file.metadata()?.len();
        // The top-level boxes: the last must be moov.
        let (mut at, mut moov_at) = (0u64, None);
        while at + 8 <= len {
            file.seek(SeekFrom::Start(at))?;
            let mut h = [0u8; 16];
            file.read_exact(&mut h[..8])?;
            let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
            if size == 1 {
                file.read_exact(&mut h[8..16])?;
                size = u64::from_be_bytes(h[8..16].try_into().unwrap_or([0; 8]));
            } else if size == 0 {
                size = len - at;
            }
            if size < 8 {
                return Err(bad("a damaged MP4 box"));
            }
            moov_at = (&h[4..8] == b"moov").then_some((at, size));
            at += size;
        }
        let Some((m_at, m_size)) = moov_at.filter(|(a, s)| a + s == len) else { return Err(bad("the MP4's index is not at its end")) };
        let mut moov = vec![0u8; m_size as usize];
        file.seek(SeekFrom::Start(m_at))?;
        file.read_exact(&mut moov)?;
        // Inside moov: mvhd (time scale, length, next track id) and the trak boxes.
        let (mut scale, mut dur, mut next, mut foreign) = (MOVIE_SCALE, 0u64, 1u32, Vec::new());
        let mut i = 8usize;
        while i + 8 <= moov.len() {
            let size = u32::from_be_bytes([moov[i], moov[i + 1], moov[i + 2], moov[i + 3]]) as usize;
            if size < 8 || i + size > moov.len() {
                return Err(bad("a damaged MP4 index"));
            }
            let b = &moov[i..i + size];
            match &b[4..8] {
                b"mvhd" if size >= 32 => {
                    let v1 = b[8] == 1;
                    let (ts, d) = if v1 { (28, 32) } else { (20, 24) };
                    scale = u32::from_be_bytes(b[ts..ts + 4].try_into().unwrap_or([0, 0, 3, 232]));
                    dur = if v1 { u64::from_be_bytes(b[d..d + 8].try_into().unwrap_or([0; 8])) } else { u32::from_be_bytes(b[d..d + 4].try_into().unwrap_or([0; 4])) as u64 };
                    next = u32::from_be_bytes(b[size - 4..size].try_into().unwrap_or([0, 0, 0, 2]));
                }
                b"trak" => foreign.extend_from_slice(b),
                _ => {} // iods, udta and the like are left out
            }
            i += size;
        }
        file.set_len(m_at)?;
        file.seek(SeekFrom::Start(m_at))?;
        let mut f = BufWriter::with_capacity(1 << 20, file);
        let mut head = Vec::new();
        put32(&mut head, 1);
        head.extend_from_slice(b"mdat");
        put64(&mut head, 0);
        f.write_all(&head)?;
        Ok(Mp4Mux {
            f,
            specs: specs.to_vec(),
            tracks: specs.iter().map(|_| Track::default()).collect(),
            mdat_at: m_at,
            pos: m_at + 16,
            last: None,
            movie_scale: scale.max(1),
            foreign,
            foreign_dur: dur,
            first_id: next.max(1),
        })
    }

    /// One sample of `track`: its duration and composition offset in the
    /// track's time scale, and whether it is a key (sync) sample.
    pub fn write(&mut self, track: usize, data: &[u8], dur: u32, cts_offset: u32, key: bool) -> std::io::Result<()> {
        let t = &mut self.tracks[track];
        if self.last != Some(track) || t.chunks.last().is_none_or(|c| c.1 >= 1024) {
            t.chunks.push((self.pos, 0));
        }
        if let Some(c) = t.chunks.last_mut() {
            c.1 += 1;
        }
        t.sizes.push(data.len() as u32);
        t.max_size = t.max_size.max(data.len() as u32);
        t.durs.push(dur);
        t.cts.push(cts_offset);
        if key {
            t.keys.push(t.sizes.len() as u32);
        }
        self.f.write_all(data)?;
        self.pos += data.len() as u64;
        self.last = Some(track);
        Ok(())
    }

    /// The configuration record of a video track, where it is only known once
    /// the first picture is coded (it is written with the index, at the end).
    #[cfg(target_os = "linux")]
    pub fn set_config(&mut self, track: usize, record: Vec<u8>) {
        if let TrackSpec::Video { config, .. } = &mut self.specs[track] {
            *config = record;
        }
    }

    /// The first `ticks` of `track` are not shown (an edit list starts it
    /// later): AAC priming, or samples before the cut.
    pub fn skip_start(&mut self, track: usize, ticks: u32) {
        self.tracks[track].skip = ticks;
    }

    /// Only `ticks` of `track` are shown (after the skipped start): sound
    /// that runs past the end of the picture stays in the file unheard.
    pub fn show_for(&mut self, track: usize, ticks: u64) {
        self.tracks[track].shown = Some(ticks);
    }

    /// Writes the index and closes the file.
    pub fn finish(mut self) -> std::io::Result<()> {
        let mdat_size = self.pos - self.mdat_at;
        let moov = self.moov();
        self.f.write_all(&moov)?;
        self.f.seek(SeekFrom::Start(self.mdat_at + 8))?;
        self.f.write_all(&mdat_size.to_be_bytes())?;
        self.f.flush()
    }

    fn moov(&self) -> Vec<u8> {
        let mut v = Vec::new();
        let moov = open(&mut v, b"moov");
        let movie_dur = (0..self.specs.len()).map(|i| self.movie_dur(i)).max().unwrap_or(0).max(self.foreign_dur);
        // mvhd
        let b = full(&mut v, b"mvhd", 0, 0);
        put32(&mut v, 0);
        put32(&mut v, 0);
        put32(&mut v, self.movie_scale);
        put32(&mut v, movie_dur.min(u32::MAX as u64) as u32);
        put32(&mut v, 0x0001_0000); // rate 1.0
        put16(&mut v, 0x0100); // volume 1.0
        v.extend_from_slice(&[0; 10]);
        matrix(&mut v);
        v.extend_from_slice(&[0; 24]);
        put32(&mut v, self.first_id + self.specs.len() as u32);
        close(&mut v, b);
        v.extend_from_slice(&self.foreign);
        for i in 0..self.specs.len() {
            self.trak(&mut v, i);
        }
        close(&mut v, moov);
        v
    }

    fn media_dur(&self, i: usize) -> u64 {
        self.tracks[i].durs.iter().map(|&d| d as u64).sum()
    }

    /// The shown length in the movie time scale (without the skipped start).
    fn movie_dur(&self, i: usize) -> u64 {
        let t = &self.tracks[i];
        let all = self.media_dur(i).saturating_sub(t.skip as u64);
        t.shown.map_or(all, |s| s.min(all)) * self.movie_scale as u64 / self.specs[i].timescale().max(1) as u64
    }

    fn trak(&self, v: &mut Vec<u8>, i: usize) {
        let (spec, t) = (&self.specs[i], &self.tracks[i]);
        let trak = open(v, b"trak");
        // tkhd: enabled, in the movie.
        // tkhd flags: in the movie (2), enabled (1). Of several sound tracks
        // only the first is enabled: it plays until the viewer picks another.
        let sounds = (0..self.specs.len()).filter(|&k| !self.specs[k].is_video()).count();
        let first_sound = (0..self.specs.len()).find(|&k| !self.specs[k].is_video());
        let alternate = !spec.is_video() && sounds > 1 && first_sound != Some(i);
        let b = full(v, b"tkhd", 0, if alternate { 2 } else { 3 });
        put32(v, 0);
        put32(v, 0);
        put32(v, self.first_id + i as u32);
        put32(v, 0);
        put32(v, self.movie_dur(i) as u32);
        v.extend_from_slice(&[0; 8]);
        put16(v, 0); // layer
        // Several sound tracks are alternatives (group 1: one plays at a time).
        put16(v, if !spec.is_video() && sounds > 1 { 1 } else { 0 });
        put16(v, if spec.is_video() { 0 } else { 0x0100 });
        put16(v, 0);
        matrix(v);
        let (w, h) = match spec {
            TrackSpec::Video { width, height, .. } => (*width as u32, *height as u32),
            _ => (0, 0),
        };
        put32(v, w << 16);
        put32(v, h << 16);
        close(v, b);
        // With reordering the first picture shows at its composition offset:
        // an edit list starts the track there, so it plays from time 0.
        let first = t.cts.first().copied().unwrap_or(0) + t.skip;
        if first > 0 || t.shown.is_some() {
            let edts = open(v, b"edts");
            let b = full(v, b"elst", 0, 0);
            put32(v, 1);
            put32(v, self.movie_dur(i) as u32);
            put32(v, first);
            put32(v, 0x0001_0000);
            close(v, b);
            close(v, edts);
        }
        let mdia = open(v, b"mdia");
        let b = full(v, b"mdhd", 0, 0);
        put32(v, 0);
        put32(v, 0);
        put32(v, spec.timescale());
        put32(v, self.media_dur(i) as u32);
        put16(v, 0x55C4); // "und"
        put16(v, 0);
        close(v, b);
        let b = full(v, b"hdlr", 0, 0);
        put32(v, 0);
        v.extend_from_slice(if spec.is_video() { b"vide" } else { b"soun" });
        v.extend_from_slice(&[0; 12]);
        // The handler name: the track's title where it has one (players show it).
        match (spec.is_video(), spec.name()) {
            (true, _) => v.extend_from_slice(b"VideoHandler\0"),
            (false, "") => v.extend_from_slice(b"SoundHandler\0"),
            (false, n) => {
                v.extend_from_slice(n.as_bytes());
                v.push(0);
            }
        }
        close(v, b);
        let minf = open(v, b"minf");
        if spec.is_video() {
            let b = full(v, b"vmhd", 0, 1);
            v.extend_from_slice(&[0; 8]);
            close(v, b);
        } else {
            let b = full(v, b"smhd", 0, 0);
            put32(v, 0);
            close(v, b);
        }
        let dinf = open(v, b"dinf");
        let b = full(v, b"dref", 0, 0);
        put32(v, 1);
        let u = full(v, b"url ", 0, 1); // the media is in this file
        close(v, u);
        close(v, b);
        close(v, dinf);
        let stbl = open(v, b"stbl");
        self.stsd(v, spec, t);
        // stts: runs of equal durations.
        let b = full(v, b"stts", 0, 0);
        let dr = runs(&t.durs);
        put32(v, dr.len() as u32);
        for (n, d) in dr {
            put32(v, n);
            put32(v, d);
        }
        close(v, b);
        if t.cts.iter().any(|&c| c != 0) {
            let b = full(v, b"ctts", 0, 0);
            let runs = runs(&t.cts);
            put32(v, runs.len() as u32);
            for (n, c) in runs {
                put32(v, n);
                put32(v, c);
            }
            close(v, b);
        }
        // stss only when not every sample is a key.
        if t.keys.len() < t.sizes.len() {
            let b = full(v, b"stss", 0, 0);
            put32(v, t.keys.len() as u32);
            for &k in &t.keys {
                put32(v, k);
            }
            close(v, b);
        }
        // stsc: runs of chunks with the same sample count.
        let b = full(v, b"stsc", 0, 0);
        let mut entries: Vec<(u32, u32)> = Vec::new();
        for (ci, &(_, n)) in t.chunks.iter().enumerate() {
            if entries.last().is_none_or(|e| e.1 != n) {
                entries.push((ci as u32 + 1, n));
            }
        }
        put32(v, entries.len() as u32);
        for (first, n) in entries {
            put32(v, first);
            put32(v, n);
            put32(v, 1);
        }
        close(v, b);
        let b = full(v, b"stsz", 0, 0);
        put32(v, 0);
        put32(v, t.sizes.len() as u32);
        for &s in &t.sizes {
            put32(v, s);
        }
        close(v, b);
        // Chunk offsets: 32-bit while the file is small enough, else 64-bit.
        if self.pos <= u32::MAX as u64 {
            let b = full(v, b"stco", 0, 0);
            put32(v, t.chunks.len() as u32);
            for &(o, _) in &t.chunks {
                put32(v, o as u32);
            }
            close(v, b);
        } else {
            let b = full(v, b"co64", 0, 0);
            put32(v, t.chunks.len() as u32);
            for &(o, _) in &t.chunks {
                put64(v, o);
            }
            close(v, b);
        }
        close(v, stbl);
        close(v, minf);
        close(v, mdia);
        // The title also as udta/name (the track name other players read).
        if !spec.name().is_empty() {
            let u = open(v, b"udta");
            let n = open(v, b"name");
            v.extend_from_slice(spec.name().as_bytes());
            close(v, n);
            close(v, u);
        }
        close(v, trak);
    }

    fn stsd(&self, v: &mut Vec<u8>, spec: &TrackSpec, t: &Track) {
        let b = full(v, b"stsd", 0, 0);
        put32(v, 1);
        match spec {
            TrackSpec::Video { kind, width, height, config, .. } => {
                let (entry, cfg) = kind.boxes();
                let e = open(v, entry);
                v.extend_from_slice(&[0; 6]);
                put16(v, 1); // data reference index
                v.extend_from_slice(&[0; 16]);
                put16(v, *width);
                put16(v, *height);
                put32(v, 0x0048_0000); // 72 dpi
                put32(v, 0x0048_0000);
                put32(v, 0);
                put16(v, 1); // frames per sample
                v.extend_from_slice(&[0; 32]); // compressor name
                put16(v, 0x18); // depth
                put16(v, 0xFFFF);
                let c = open(v, cfg);
                v.extend_from_slice(config);
                close(v, c);
                // Limited-range BT.709 (same as the H.264 SPS VUI colour tags).
                let colr = open(v, b"colr");
                v.extend_from_slice(b"nclx");
                put16(v, 1); // colour_primaries = BT.709
                put16(v, 1); // transfer_characteristics = BT.709
                put16(v, 1); // matrix_coefficients = BT.709
                v.push(0); // full_range_flag = 0 (limited), 7 reserved bits
                close(v, colr);
                close(v, e);
            }
            TrackSpec::Aac { rate, channels, asc, bitrate, .. } => {
                let e = open(v, b"mp4a");
                v.extend_from_slice(&[0; 6]);
                put16(v, 1);
                v.extend_from_slice(&[0; 8]);
                put16(v, *channels);
                put16(v, 16);
                put32(v, 0);
                put32(v, rate.min(&65535) << 16);
                // esds: ES_Descriptor > DecoderConfigDescriptor > DecoderSpecificInfo, SLConfig.
                let es = full(v, b"esds", 0, 0);
                let mut dsi = Vec::new();
                descr(&mut dsi, 5, asc);
                let mut dcd = vec![0x40, 0x15]; // MPEG-4 audio, audio stream
                let buf = t.max_size.max(1);
                dcd.extend_from_slice(&buf.to_be_bytes()[1..]);
                dcd.extend_from_slice(&bitrate.to_be_bytes());
                dcd.extend_from_slice(&bitrate.to_be_bytes());
                dcd.extend_from_slice(&dsi);
                let mut esd = vec![0, 0, 0]; // ES_ID 0, no flags
                descr(&mut esd, 4, &dcd);
                descr(&mut esd, 6, &[2]);
                descr(v, 3, &esd);
                close(v, es);
                close(v, e);
            }
        }
        close(v, b);
    }
}

/// Runs of equal values: (count, value).
fn runs(v: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &x in v {
        match out.last_mut() {
            Some(r) if r.1 == x => r.0 += 1,
            _ => out.push((1, x)),
        }
    }
    out
}

/// An MPEG-4 descriptor: tag, length (4-byte form), body.
fn descr(v: &mut Vec<u8>, tag: u8, body: &[u8]) {
    let n = body.len() as u32;
    v.extend_from_slice(&[tag, 0x80 | (n >> 21) as u8 & 0x7F, 0x80 | (n >> 14) as u8 & 0x7F, 0x80 | (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
    v.extend_from_slice(body);
}

fn matrix(v: &mut Vec<u8>) {
    for x in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        put32(v, x);
    }
}

fn put16(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_be_bytes());
}
fn put32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}
fn put64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_be_bytes());
}

/// Starts a box; `close` fills in its size.
fn open(v: &mut Vec<u8>, kind: &[u8; 4]) -> usize {
    let at = v.len();
    put32(v, 0);
    v.extend_from_slice(kind);
    at
}
fn full(v: &mut Vec<u8>, kind: &[u8; 4], version: u8, flags: u32) -> usize {
    let at = open(v, kind);
    put32(v, (version as u32) << 24 | flags);
    at
}
fn close(v: &mut [u8], at: usize) {
    let n = (v.len() - at) as u32;
    v[at..at + 4].copy_from_slice(&n.to_be_bytes());
}

/// Rewrites a file's H.264 and AAC streams into a new MP4 with this writer
/// (to check it: the packets must come out the same). Decode times are the
/// presentation times in order; composition offsets make up the difference.
pub fn remux(input: &Path, output: &Path) -> Result<(usize, usize), String> {
    let mut d = super::open(input).map_err(|e| e.to_string())?;
    let info = d.info().clone();
    let mut specs = Vec::new();
    let mut map = vec![None; info.streams.len()];
    for s in &info.streams {
        let spec = match s.codec {
            super::Codec::H264 | super::Codec::Hevc | super::Codec::Av1 => {
                let kind = match s.codec {
                    super::Codec::H264 => VideoKind::H264,
                    super::Codec::Hevc => VideoKind::Hevc,
                    _ => VideoKind::Av1,
                };
                TrackSpec::Video { kind, width: s.width as u16, height: s.height as u16, config: s.extradata.clone(), timescale: 90000 }
            }
            super::Codec::Aac => TrackSpec::Aac { rate: s.sample_rate, channels: s.channels, asc: s.extradata.clone(), bitrate: 128_000, name: s.name.clone() },
            _ => continue,
        };
        map[s.index] = Some(specs.len());
        specs.push(spec);
    }
    if specs.is_empty() {
        return Err("no H.264, HEVC, AV1 or AAC stream".into());
    }
    // All packets first (decode order), to know each track's decode times.
    let mut pk: Vec<Vec<super::Packet>> = specs.iter().map(|_| Vec::new()).collect();
    while let Some(p) = d.next_packet().map_err(|e| e.to_string())? {
        if let Some(t) = map[p.stream] {
            pk[t].push(p);
        }
    }
    let mut mux = Mp4Mux::create(output, &specs).map_err(|e| e.to_string())?;
    // Samples before time 0 (AAC priming) stay in the file but aren't shown;
    // nor is sound past the end of the picture.
    let video_end = pk.iter().zip(&specs).filter(|(_, s)| s.is_video()).filter_map(|(ps, _)| {
        let mut t: Vec<f64> = ps.iter().map(|p| p.pts).collect();
        t.sort_by(f64::total_cmp);
        let step = t.windows(2).last().map_or(0.0, |w| w[1] - w[0]);
        t.last().map(|l| l + step)
    }).fold(None, |a: Option<f64>, e| Some(a.map_or(e, |a| a.max(e))));
    for (t, ps) in pk.iter().enumerate() {
        let ts = specs[t].timescale() as f64;
        let lead = ps.iter().map(|p| p.pts).fold(0.0f64, f64::min);
        if lead < 0.0 {
            mux.skip_start(t, (-lead * ts).round() as u32);
        }
        if let (Some(end), false) = (video_end, specs[t].is_video()) {
            mux.show_for(t, (end * ts).round() as u64);
        }
    }
    // Per track: (time in seconds, size order) for interleaving by decode time.
    let mut plan: Vec<(f64, usize, usize, u32, u32)> = Vec::new();
    for (t, ps) in pk.iter().enumerate() {
        let ts = specs[t].timescale() as f64;
        let tick = |s: f64| (s * ts).round() as i64;
        let mut sorted: Vec<i64> = ps.iter().map(|p| tick(p.pts)).collect();
        sorted.sort_unstable();
        // Decode times: the sorted presentation times, moved back by the
        // largest reordering so no composition offset is negative.
        let shift = ps.iter().zip(&sorted).map(|(p, &d)| d - tick(p.pts)).max().unwrap_or(0).max(0);
        for (i, p) in ps.iter().enumerate() {
            let dts = sorted[i] - shift;
            let next = if i + 1 < ps.len() { sorted[i + 1] - shift } else { dts + sorted.windows(2).last().map_or(tick(p.dur.max(1.0 / ts)), |w| w[1] - w[0]) };
            let cts = (tick(p.pts) - dts).max(0) as u32;
            plan.push((dts as f64 / ts, t, i, (next - dts).max(0) as u32, cts));
        }
    }
    plan.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for &(_, t, i, dur, cts) in &plan {
        let p = &pk[t][i];
        mux.write(t, &p.data, dur, cts, p.key).map_err(|e| e.to_string())?;
    }
    mux.finish().map_err(|e| e.to_string())?;
    Ok((pk.iter().map(|p| p.len()).sum(), specs.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny file: two video and three audio samples; read back by our own
    /// demuxer with the same bytes, keys and times.
    #[test]
    fn written_file_reads_back() {
        let dir = std::env::temp_dir().join(format!("tiephoid-mp4w-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.mp4");
        // avcC for 64x64 High profile with one SPS / PPS (minimal but well-formed).
        let sps = [0x67, 0x64, 0x00, 0x0A, 0xAC, 0xD9, 0x42, 0x7E, 0xC0, 0x44, 0x00, 0x00, 0x03, 0x00, 0x04, 0x00, 0x00, 0x03, 0x00, 0xC8, 0x3C, 0x48, 0x96, 0x58];
        let pps = [0x68, 0xEB, 0xE3, 0xCB, 0x22, 0xC0];
        let mut avcc = vec![1, 0x64, 0x00, 0x0A, 0xFF, 0xE1];
        avcc.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(&sps);
        avcc.push(1);
        avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(&pps);
        let specs = [
            TrackSpec::Video { kind: VideoKind::H264, width: 64, height: 64, config: avcc, timescale: 30 },
            TrackSpec::Aac { rate: 48000, channels: 2, asc: vec![0x11, 0x90], bitrate: 128_000, name: String::new() },
        ];
        let mut m = Mp4Mux::create(&p, &specs).unwrap();
        m.write(0, &[0, 0, 0, 2, 0x65, 0x88], 1, 0, true).unwrap();
        for k in 0..3u8 {
            m.write(1, &[0x21, k, k], 1024, 0, true).unwrap();
        }
        m.write(0, &[0, 0, 0, 2, 0x41, 0x9A], 1, 0, false).unwrap();
        m.finish().unwrap();
        let mut d = crate::media::open(&p).unwrap();
        let info = d.info().clone();
        assert_eq!(info.streams.len(), 2);
        assert_eq!((info.streams[0].width, info.streams[0].height), (64, 64));
        assert_eq!((info.streams[1].sample_rate, info.streams[1].channels), (48000, 2));
        let mut got = Vec::new();
        while let Some(pk) = d.next_packet().unwrap() {
            got.push((pk.stream, pk.data.clone(), pk.key, (pk.pts * 1000.0).round() as i64));
        }
        let video: Vec<_> = got.iter().filter(|g| g.0 == 0).collect();
        let audio: Vec<_> = got.iter().filter(|g| g.0 == 1).collect();
        assert_eq!(video.len(), 2);
        assert_eq!(video[0].1, vec![0, 0, 0, 2, 0x65, 0x88]);
        assert!(video[0].2 && !video[1].2, "keys kept");
        assert_eq!(video[1].3, 33, "second picture at 1/30 s");
        assert_eq!(audio.len(), 3);
        assert_eq!(audio[2].1, vec![0x21, 2, 2]);
        assert_eq!(audio[1].3, 21, "1024 samples at 48 kHz");
        // Video sample entry carries a limited-range BT.709 `colr` / `nclx` box.
        let bytes = std::fs::read(&p).unwrap();
        let colr = bytes.windows(4).position(|w| w == b"colr").expect("colr box");
        assert_eq!(&bytes[colr + 4..colr + 8], b"nclx");
        assert_eq!(&bytes[colr + 8..colr + 14], &[0, 1, 0, 1, 0, 1], "BT.709 primaries/transfer/matrix");
        assert_eq!(bytes[colr + 14] & 0x80, 0, "limited range");
        let _ = std::fs::remove_dir_all(&dir); // temporary folder
    }

    /// A sound track added to a finished file: both read back, the picture's
    /// samples untouched.
    #[test]
    fn a_track_added_to_a_finished_file() {
        let dir = std::env::temp_dir().join(format!("tiephoid-mp4a-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.mp4");
        let avcc = vec![1, 0x64, 0x00, 0x0A, 0xFF, 0xE0, 0];
        let mut m = Mp4Mux::create(&p, &[TrackSpec::Video { kind: VideoKind::H264, width: 64, height: 64, config: avcc, timescale: 30 }]).unwrap();
        for k in 0..30u8 {
            m.write(0, &[0, 0, 0, 2, 0x65, k], 1, 0, k % 10 == 0).unwrap();
        }
        m.finish().unwrap();
        let mut a = Mp4Mux::append_to(&p, &[TrackSpec::Aac { rate: 48000, channels: 2, asc: vec![0x11, 0x90], bitrate: 128_000, name: String::new() }]).unwrap();
        for k in 0..47u8 {
            a.write(0, &[0x21, k, k, k], 1024, 0, true).unwrap();
        }
        a.skip_start(0, 1024);
        a.show_for(0, 48000);
        a.finish().unwrap();
        let mut d = crate::media::open(&p).unwrap();
        let info = d.info().clone();
        assert_eq!(info.streams.len(), 2, "picture and sound");
        let (mut v, mut s) = (Vec::new(), Vec::new());
        while let Some(pk) = d.next_packet().unwrap() {
            if pk.stream == 0 { v.push(pk) } else { s.push(pk) }
        }
        assert_eq!(v.len(), 30);
        assert!(v.iter().enumerate().all(|(k, pk)| pk.data == [0, 0, 0, 2, 0x65, k as u8] && pk.key == (k % 10 == 0)));
        assert_eq!(s.len(), 47);
        assert_eq!(s[5].data, vec![0x21, 5, 5, 5]);
        assert!((s[1].pts - 0.0).abs() < 1e-3, "priming skipped: the second frame starts at 0 ({})", s[1].pts);
        let _ = std::fs::remove_dir_all(&dir); // temporary folder
    }

    /// TIEPHOID_REMUX_FILE=<file with H.264 / HEVC / AV1 and AAC>: rewritten by this writer and
    /// read back, every packet's bytes, key flag and time are the same.
    #[test]
    fn remux_keeps_every_packet() {
        let Ok(f) = std::env::var("TIEPHOID_REMUX_FILE") else { return };
        let out = std::env::temp_dir().join(format!("tiephoid-remux-{}.mp4", std::process::id()));
        remux(Path::new(&f), &out).unwrap();
        let read = |p: &Path| {
            let mut d = crate::media::open(p).unwrap();
            let info = d.info().clone();
            let keep: Vec<usize> = info.streams.iter().filter(|s| matches!(s.codec, crate::media::Codec::H264 | crate::media::Codec::Hevc | crate::media::Codec::Av1 | crate::media::Codec::Aac)).map(|s| s.index).collect();
            let mut v = Vec::new();
            while let Some(pk) = d.next_packet().unwrap() {
                if let Some(t) = keep.iter().position(|&i| i == pk.stream) {
                    v.push((t, pk.data, pk.key, pk.pts));
                }
            }
            v
        };
        let (a, b) = (read(Path::new(&f)), read(&out));
        let _ = std::fs::remove_file(&out); // temporary file
        assert_eq!(a.len(), b.len());
        let by = |v: &Vec<(usize, Vec<u8>, bool, f64)>, t: usize| v.iter().filter(|x| x.0 == t).map(|x| (x.1.clone(), x.2, (x.3 * 1000.0).round() as i64)).collect::<Vec<_>>();
        for t in 0..2 {
            let (x, y) = (by(&a, t), by(&b, t));
            assert_eq!(x.len(), y.len());
            for (i, (p, q)) in x.iter().zip(&y).enumerate() {
                assert_eq!(p.0, q.0, "track {t} packet {i} bytes");
                assert_eq!(p.1, q.1, "track {t} packet {i} key");
                assert!((p.2 - q.2).abs() <= 1, "track {t} packet {i} time {} vs {}", p.2, q.2);
            }
        }
    }
}
