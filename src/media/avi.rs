// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AVI demuxer (RIFF, with the OpenDML additions for files over 1 GB), for
//! the Motion JPEG of older cameras. Where the pictures and the sound are
//! comes from the OpenDML index, else the old one (`idx1`), else (a recording
//! cut short, a damaged index) from going through the file.
//!
//! Every size and count comes from the file and is checked before it is used.

use super::pcm::{self, Format, Samples};
use super::{err, Codec, Container, Demuxer, MediaInfo, Packet, Result, StreamInfo, StreamKind};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// Chunks per stream at most (a day of 60 fps video is ~5 million).
const MAX_CHUNKS: usize = 20_000_000;
/// The largest header or index read into memory.
const MAX_TABLE: u64 = 512 << 20;

#[derive(Clone, Copy)]
struct Chunk {
    offset: u64,
    size: u32,
    key: bool,
    /// Seconds.
    time: f64,
}

struct Track {
    kind: StreamKind,
    /// Units per second are `rate` / `scale`.
    scale: u32,
    rate: u32,
    /// First unit's number.
    start: u32,
    /// Bytes in a unit (0: a chunk is a unit).
    unit: u32,
    pcm: Option<Format>,
    sample_rate: u32,
    indx: Vec<u8>,
    chunks: Vec<Chunk>,
    /// Where the last chunk ends, in seconds.
    end: f64,
    cursor: usize,
}

pub struct AviDemuxer {
    f: BufReader<super::Input>,
    info: MediaInfo,
    tracks: Vec<Track>,
}

fn le16(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}
/// (0 past the end: short headers read as if filled up with zeros.)
fn le32(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn le64(b: &[u8], o: usize) -> u64 {
    le32(b, o) as u64 | (le32(b, o + 4) as u64) << 32
}

/// The chunks in a list's body: (name, body); a last one cut short is given as far as it goes.
fn chunks(mut d: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while d.len() >= 8 {
        let size = le32(d, 4) as usize;
        let end = (8 + size).min(d.len());
        out.push(([d[0], d[1], d[2], d[3]], &d[8..end]));
        d = d.get(end + (size & 1)..).unwrap_or(&[]);
    }
    out
}

/// The stream a data chunk belongs to ("01wb": stream 1).
fn stream_of(id: &[u8]) -> Option<usize> {
    let digit = |b: u8| (b as char).to_digit(10).map(|v| v as usize);
    Some(digit(id[0])? * 10 + digit(id[1])?)
}

struct Src {
    f: BufReader<super::Input>,
    len: u64,
}

impl Src {
    /// `n` bytes from `at` (fewer at the end of the file).
    fn read(&mut self, at: u64, n: u64) -> Result<Vec<u8>> {
        let n = n.min(self.len.saturating_sub(at));
        if n > MAX_TABLE {
            return err("AVI: index too large");
        }
        self.f.seek(SeekFrom::Start(at))?;
        let mut b = vec![0u8; n as usize];
        self.f.read_exact(&mut b)?;
        Ok(b)
    }
}

impl AviDemuxer {
    pub fn open(path: &Path) -> Result<Self> {
        let f = File::open(path)?;
        let len = f.metadata()?.len();
        Self::open_input(Box::new(f), len, path)
    }

    /// From any source (a file, or bytes in memory); `path` only names it.
    pub fn open_input(f: super::Input, len: u64, path: &Path) -> Result<Self> {
        let mut f = Src { f: BufReader::with_capacity(256 * 1024, f), len };
        let head = f.read(0, 12)?;
        if !is_avi(&head) {
            return err("not an AVI file");
        }
        // The top of the file: headers, the data lists ("movi", one in each
        // RIFF part), the old index.
        let (mut hdrl, mut idx1) = (None, None);
        let mut movis: Vec<(u64, u64)> = Vec::new();
        let mut pos = 12u64;
        while pos + 8 <= len {
            let h = f.read(pos, 12)?;
            let (id, size) = (&h[..4], le32(&h, 4) as u64);
            let body = pos + 8;
            let end = body + size;
            match id {
                // (The next part of a large file: its chunks follow.)
                b"RIFF" => {
                    pos += 12;
                    continue;
                }
                b"LIST" if h.get(8..12) == Some(b"hdrl") && hdrl.is_none() => hdrl = Some(f.read(body + 4, size.saturating_sub(4))?),
                b"LIST" if h.get(8..12) == Some(b"movi") => {
                    // A recording cut short has no size here yet, or one past the end.
                    let end = if size < 4 || end > len { len } else { end };
                    movis.push((body + 4, end));
                    if end == len {
                        break;
                    }
                }
                b"idx1" if idx1.is_none() => idx1 = Some(f.read(body, size)?),
                _ => {}
            }
            pos = end + (size & 1);
        }
        let Some(hdrl) = hdrl else { return err("AVI: no headers") };
        if movis.is_empty() {
            return err("AVI: no pictures or sound in the file");
        }
        let mut info = MediaInfo { path: path.to_path_buf(), container: Container::Avi, file_size: len, duration: 0.0, title: String::new(), streams: Vec::new() };
        let mut tracks = Vec::new();
        let mut frame_us = 0;
        for (id, body) in chunks(&hdrl) {
            match &id {
                b"avih" => frame_us = le32(body, 0),
                b"LIST" if body.starts_with(b"strl") && tracks.len() < 100 => {
                    let (t, s) = parse_stream(&body[4..], tracks.len(), frame_us);
                    tracks.push(t);
                    info.streams.push(s);
                }
                _ => {}
            }
        }
        if tracks.is_empty() {
            return err("AVI: no streams");
        }

        // Where everything is.
        let mut found = open_dml(&mut f, &mut tracks);
        if !found && movis.len() == 1 {
            if let Some(i) = &idx1 {
                found = old_index(&mut f, i, movis[0].0, &mut tracks);
            }
        }
        if !found {
            tracks.iter_mut().for_each(|t| t.chunks.clear());
            for &(from, to) in &movis {
                walk(&mut f, from, to, &mut tracks)?;
            }
        }
        for (t, s) in tracks.iter_mut().zip(&mut info.streams) {
            let units = t.chunks.len();
            place(t, len);
            // (Some files count in ticks shorter than a picture, the ones between empty.)
            if s.kind == StreamKind::Video && t.chunks.len() < units {
                if let Some(gap) = usual_gap(&t.chunks).filter(|g| g * s.fps > 1.5) {
                    s.fps = super::mp4::snap_fps(1.0 / gap);
                }
            }
            info.duration = info.duration.max(t.end);
            s.finalize();
            if s.codec == Codec::Unknown {
                s.detail = s.codec_tag.clone();
            }
        }
        Ok(AviDemuxer { f: f.f, info, tracks })
    }
}

pub fn is_avi(head: &[u8]) -> bool {
    head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"AVI "
}

/// One stream's headers (`strl`).
fn parse_stream(strl: &[u8], index: usize, frame_us: u32) -> (Track, StreamInfo) {
    let (mut strh, mut strf, mut name, mut indx): (&[u8], &[u8], &[u8], &[u8]) = Default::default();
    for (id, body) in chunks(strl) {
        match &id {
            b"strh" => strh = body,
            b"strf" => strf = body,
            b"strn" => name = body,
            b"indx" => indx = body,
            _ => {}
        }
    }
    let kind = match strh.get(..4) {
        Some(b"vids") => StreamKind::Video,
        Some(b"auds") => StreamKind::Audio,
        Some(b"txts") => StreamKind::Subtitle,
        _ => StreamKind::Other,
    };
    let mut s = StreamInfo::new(index, index as u64, kind);
    s.default = true;
    s.name = String::from_utf8_lossy(name).trim_matches('\0').trim().to_string();
    let (mut scale, mut rate) = (le32(strh, 20), le32(strh, 24));
    if kind == StreamKind::Video && (scale == 0 || rate == 0) {
        (scale, rate) = (frame_us.max(1), 1_000_000);
    }
    let fourcc = |b: Option<&[u8]>| b.map(|b| b.iter().map(|c| if c.is_ascii_graphic() { *c as char } else { ' ' }).collect::<String>().trim().to_string()).unwrap_or_default();
    match kind {
        StreamKind::Video => {
            s.width = le32(strf, 4);
            s.height = (le32(strf, 8) as i32).unsigned_abs();
            // (What the picture data is; the stream header's own as a second try.)
            let (a, b) = (fourcc(strf.get(16..20)), fourcc(strh.get(4..8)));
            s.codec = if is_mjpeg(&a) || (a.is_empty() && is_mjpeg(&b)) { Codec::Mjpeg } else { Codec::Unknown };
            s.codec_tag = if a.is_empty() { b } else { a };
            // (Two fields in a packet: the lower lines first, as capture cards write them.)
            s.extradata = if s.codec == Codec::Mjpeg { vec![2, 6] } else { strf.get(40..).unwrap_or(&[]).to_vec() };
            s.fps = super::mp4::snap_fps(rate as f64 / scale as f64);
        }
        StreamKind::Audio => {
            let mut tag = le16(strf, 0);
            s.channels = le16(strf, 2);
            s.sample_rate = le32(strf, 4);
            let bits = le16(strf, 14);
            // "Extensible": the real format is in the sub-format.
            if tag == 0xFFFE {
                tag = le16(strf, 24);
            }
            s.codec_tag = format!("0x{tag:04X}");
            let as_pcm = |s, bits| Format::new(s, bits, false, le16(strf, 2));
            s.pcm = match tag {
                1 => as_pcm(if bits <= 8 { Samples::Unsigned } else { Samples::Signed }, bits.next_multiple_of(8)),
                3 => as_pcm(Samples::Float, bits),
                6 => as_pcm(Samples::ALaw, 8),
                7 => as_pcm(Samples::MuLaw, 8),
                _ => None,
            };
            s.codec = match tag {
                1 | 3 | 6 | 7 => Codec::Pcm,
                0x50 | 0x55 => Codec::Mp3,
                0x2000 => Codec::Ac3,
                0xFF => Codec::Aac,
                _ => Codec::Unknown,
            };
            if s.codec == Codec::Aac {
                s.extradata = strf.get(18..).unwrap_or(&[]).to_vec();
            }
        }
        _ => {}
    }
    let track = Track {
        kind,
        scale: scale.max(1),
        rate: rate.max(1),
        start: le32(strh, 28),
        unit: if kind == StreamKind::Audio { le32(strh, 44) } else { 0 },
        pcm: s.pcm.filter(|_| s.sample_rate > 0),
        sample_rate: s.sample_rate,
        indx: indx.to_vec(),
        chunks: Vec::new(),
        end: 0.0,
        cursor: 0,
    };
    (track, s)
}

/// The names Motion JPEG goes by.
fn is_mjpeg(fourcc: &str) -> bool {
    matches!(fourcc.to_ascii_uppercase().as_str(), "MJPG" | "JPEG" | "AVRN" | "AVDJ" | "ADJV" | "DMB1" | "MJPA" | "IJPG" | "JPGL")
}

/// The OpenDML index of every stream that has one; false when there is none,
/// or it doesn't fit the file.
fn open_dml(f: &mut Src, tracks: &mut [Track]) -> bool {
    for t in tracks.iter_mut() {
        let x = std::mem::take(&mut t.indx);
        // Its entries are either the chunks, or where more such tables are.
        let mut tables = Vec::new();
        match x.get(3) {
            Some(0) => {
                for e in x.get(24..).unwrap_or(&[]).as_chunks::<16>().0.iter().take(le32(&x, 4) as usize) {
                    let (at, size) = (le64(e, 0), le32(e, 8) as u64);
                    match f.read(at, size) {
                        Ok(b) if b.starts_with(b"ix") && b.len() > 8 => tables.push(b[8..].to_vec()),
                        _ => return false,
                    }
                }
            }
            Some(1) => tables.push(x),
            _ => {}
        }
        for x in tables {
            let (longs, sub, base) = (le16(&x, 0) as usize, x.get(2).copied().unwrap_or(0), le64(&x, 12));
            if x.get(3) != Some(&1) || longs != 2 + sub.min(1) as usize {
                return false;
            }
            for e in x.get(24..).unwrap_or(&[]).chunks_exact(4 * longs).take(le32(&x, 4) as usize) {
                let size = le32(e, 4);
                if t.chunks.len() >= MAX_CHUNKS {
                    return false;
                }
                t.chunks.push(Chunk { offset: base.wrapping_add(le32(e, 0) as u64), size: size & 0x7FFF_FFFF, key: size >> 31 == 0, time: 0.0 });
            }
        }
    }
    // Every picture and sound stream must be in it, and its places be right.
    tracks.iter().filter(|t| matches!(t.kind, StreamKind::Video | StreamKind::Audio)).all(|t| !t.chunks.is_empty()) && fits(f, tracks)
}

/// The index of the first AVI files (`idx1`), its places counted from the
/// data list or from the start of the file.
fn old_index(f: &mut Src, idx: &[u8], movi: u64, tracks: &mut [Track]) -> bool {
    tracks.iter_mut().for_each(|t| t.chunks.clear());
    let entries = || idx.as_chunks::<16>().0.iter().filter(|e| stream_of(&e[..4]).is_some_and(|s| s < tracks.len()));
    let Some(first) = entries().next() else { return false };
    let mut base = None;
    for b in [movi - 4, 0, movi] {
        let at = b + le32(first, 8) as u64;
        if f.read(at, 4).is_ok_and(|h| h == first[..4]) {
            base = Some(b);
            break;
        }
    }
    let Some(base) = base else { return false };
    let list: Vec<(usize, Chunk)> = entries().take(MAX_CHUNKS).map(|e| (stream_of(&e[..4]).unwrap_or(0), Chunk { offset: base + le32(e, 8) as u64 + 8, size: le32(e, 12), key: le32(e, 4) & 0x10 != 0, time: 0.0 })).collect();
    for (s, c) in list {
        tracks[s].chunks.push(c);
    }
    fits(f, tracks)
}

/// Whether an index's places are right: the first, middle and last chunk of
/// each stream that has any carry its number.
fn fits(f: &mut Src, tracks: &[Track]) -> bool {
    tracks.iter().enumerate().all(|(i, t)| {
        let n = t.chunks.len();
        // (Not the very last: a recording may have been cut off there.)
        n == 0 || [0, n / 2, n.saturating_sub(2)].iter().all(|&k| t.chunks[k].offset >= 8 && f.read(t.chunks[k].offset - 8, 4).is_ok_and(|h| h.len() == 4 && stream_of(&h) == Some(i)))
    })
}

/// Every chunk of a data list, found by going through it.
fn walk(f: &mut Src, from: u64, to: u64, tracks: &mut [Track]) -> Result<()> {
    let mut pos = from;
    let mut total = 0;
    f.f.seek(SeekFrom::Start(pos))?;
    while pos + 8 <= to && total < MAX_CHUNKS {
        let mut h = [0u8; 8];
        f.f.read_exact(&mut h)?;
        let size = le32(&h, 4) as u64;
        if &h[..4] == b"LIST" || &h[..4] == b"RIFF" {
            // (A "rec " list: its chunks follow.)
            f.f.seek_relative(4)?;
            pos += 12;
            continue;
        }
        let stream = stream_of(&h[..4]).filter(|s| *s < tracks.len() && h[2..4].iter().all(|b| b.is_ascii_alphanumeric()));
        if stream.is_none() && !h[..4].iter().all(|b| b.is_ascii_graphic() || *b == b' ') {
            break; // not a chunk: damaged, or the end of what was written
        }
        if let Some(s) = stream {
            tracks[s].chunks.push(Chunk { offset: pos + 8, size: size as u32, key: true, time: 0.0 });
            total += 1;
        }
        let step = size + (size & 1);
        f.f.seek_relative(step as i64)?;
        pos += 8 + step;
    }
    Ok(())
}

/// The chunks' times; empty ones and those past the end of the file go (an
/// empty picture is the one before shown on), long sound chunks are divided.
fn place(t: &mut Track, len: u64) {
    let per_unit = t.scale as f64 / t.rate as f64;
    let start = t.start as f64 * per_unit;
    let mut out = Vec::with_capacity(t.chunks.len());
    let (mut bytes, mut n) = (0u64, 0u64);
    for c in std::mem::take(&mut t.chunks) {
        if c.offset.saturating_add(c.size as u64) > len {
            break;
        }
        let whole = c.size as u64;
        if let Some(p) = t.pcm {
            let fb = p.frame_bytes() as u64;
            let mut o = 0;
            while whole - o >= fb && out.len() < MAX_CHUNKS {
                let part = (whole - o).min(pcm::PACKET * fb) / fb * fb;
                out.push(Chunk { offset: c.offset + o, size: part as u32, key: true, time: start + (bytes / fb) as f64 / t.sample_rate as f64 });
                bytes += part;
                o += part;
            }
            t.end = start + (bytes / fb) as f64 / t.sample_rate as f64;
            continue;
        }
        let units = |bytes: u64, n: u64| if t.unit > 0 { bytes as f64 / t.unit as f64 } else { n as f64 };
        let time = start + units(bytes, n) * per_unit;
        bytes += whole;
        n += 1;
        t.end = start + units(bytes, n) * per_unit;
        if whole > 0 {
            out.push(Chunk { time, ..c });
        }
    }
    t.chunks = out;
}

/// The time from one picture to the next, as it mostly is.
fn usual_gap(c: &[Chunk]) -> Option<f64> {
    let mut g: Vec<f64> = c.windows(2).map(|w| w[1].time - w[0].time).collect();
    g.sort_by(f64::total_cmp);
    g.get(g.len() / 2).copied()
}

impl Demuxer for AviDemuxer {
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn info_mut(&mut self) -> &mut MediaInfo {
        &mut self.info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        // The stream whose next chunk is earliest.
        let next = self.tracks.iter().enumerate().filter_map(|(i, t)| t.chunks.get(t.cursor).map(|c| (i, c.time))).min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((stream, _)) = next else { return Ok(None) };
        let t = &mut self.tracks[stream];
        let c = t.chunks[t.cursor];
        t.cursor += 1;
        let dur = t.chunks.get(t.cursor).map_or(t.end, |n| n.time) - c.time;
        self.f.seek(SeekFrom::Start(c.offset))?;
        let mut data = vec![0u8; c.size as usize];
        self.f.read_exact(&mut data)?;
        Ok(Some(Packet { stream, alpha: None, pts: c.time, dur, key: c.key || t.kind != StreamKind::Video || self.info.streams[stream].codec == Codec::Mjpeg, data, pos: Some(c.offset) }))
    }

    fn seek(&mut self, t: f64) -> Result<()> {
        for (tr, s) in self.tracks.iter_mut().zip(&self.info.streams) {
            // (A hair later: times that went through other sums.)
            let mut i = tr.chunks.partition_point(|c| c.time <= t.max(0.0) + 1e-6).saturating_sub(1);
            while i > 0 && !tr.chunks[i].key && tr.kind == StreamKind::Video && s.codec != Codec::Mjpeg {
                i -= 1;
            }
            tr.cursor = i;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = id.to_vec();
        v.extend_from_slice(&(body.len() as u32).to_le_bytes());
        v.extend_from_slice(body);
        if body.len() % 2 == 1 {
            v.push(0);
        }
        v
    }
    fn list(kind: &[u8], parts: &[Vec<u8>]) -> Vec<u8> {
        chunk(b"LIST", &[kind.to_vec(), parts.concat()].concat())
    }
    fn words(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// Ten pictures a second and 8 kHz mono sound: `n` seconds of a picture
    /// and its sound in turn. Picture 3 is empty (the one before shown on).
    fn file(with_index: bool, absolute: bool, cut: bool) -> Vec<u8> {
        let mut vh = b"vidsMJPG".to_vec();
        vh.extend(words(&[0, 0, 0, 1, 10, 0, 10, 0, 0, 0, 0, 0]));
        let mut vf = words(&[40, 32, 16, 0x18_0001]);
        vf.extend_from_slice(b"MJPG");
        vf.extend(words(&[0; 5]));
        let mut ah = b"auds\0\0\0\0".to_vec();
        ah.extend(words(&[0, 0, 0, 2, 16000, 0, 8000, 0, 0, 2, 0, 0]));
        let mut af = words(&[0x1_0001, 8000, 16000, 0x10_0002]);
        af.extend([0, 0]);
        let hdrl = list(b"hdrl", &[chunk(b"avih", &words(&[100_000; 14])), list(b"strl", &[chunk(b"strh", &vh), chunk(b"strf", &vf)]), list(b"strl", &[chunk(b"strh", &ah), chunk(b"strf", &af), chunk(b"strn", b"Mic\0")])]);
        let movi_at = 12 + hdrl.len() + 8; // of the word "movi"
        let (mut parts, mut idx, mut o) = (Vec::new(), Vec::new(), 4u32);
        for i in 0..10u8 {
            for (id, body) in [(b"00dc", vec![i; if i == 3 { 0 } else { 5 + i as usize }]), (b"01wb", vec![i; 1600])] {
                let c = chunk(id, &body);
                idx.extend_from_slice(id);
                idx.extend(words(&[0x10, o + if absolute { movi_at as u32 } else { 0 }, body.len() as u32]));
                o += c.len() as u32;
                parts.push(c);
            }
        }
        let mut v = [b"RIFF\0\0\0\0AVI ".to_vec(), hdrl, list(b"movi", &parts)].concat();
        if cut {
            v[movi_at - 4..movi_at].fill(0);
            v.truncate(v.len() - 700);
        }
        if with_index {
            v.extend(chunk(b"idx1", &idx));
        }
        v
    }

    /// A real one: TIEPHOID_MJPEG_WALK=<file>: every packet begins as a JPEG
    /// does, at even times, whichever index it has.
    #[test]
    fn a_large_file() {
        let Ok(p) = std::env::var("TIEPHOID_MJPEG_WALK") else { return };
        let t0 = std::time::Instant::now();
        let mut d = AviDemuxer::open(Path::new(&p)).unwrap();
        let opened = t0.elapsed();
        let (mut n, mut far) = (0, 0);
        while let Some(p) = d.next_packet().unwrap() {
            let want = n as f64 / d.info.streams[0].fps;
            assert!(p.data.starts_with(&[0xFF, 0xD8, 0xFF]) && (p.pts - want).abs() < 1e-3, "picture {n} at {} ({want}): {:02x?}, stream {}", p.pts, &p.data[..p.data.len().min(8)], p.stream);
            (n, far) = (n + 1, p.pos.unwrap());
        }
        eprintln!("large file: opened in {opened:?}, {n} pictures, the last at byte {far}, {} s", d.info.duration);
    }

    /// Files over 1 GB: a table of tables in the headers, the chunks in the
    /// tables (32 bits from a base), several data lists.
    #[test]
    fn open_dml_index() {
        let mut d = file(false, false, false);
        // The data as in the plain file; its chunks found by going through it.
        let plain = open(d.clone());
        let mut supers = Vec::new();
        for (t, id) in plain.tracks.iter().zip([b"00dc", b"01wb"]) {
            let mut tables = Vec::new();
            for part in t.chunks.chunks(4) {
                let base = part[0].offset - 100;
                let mut x = words(&[0x0100_0002, part.len() as u32]);
                x.extend_from_slice(id);
                x.extend(words(&[base as u32, 0, 0]));
                part.iter().for_each(|c| x.extend(words(&[(c.offset - base) as u32, c.size])));
                tables.extend(words(&[d.len() as u32, 0, x.len() as u32 + 8, part.len() as u32]));
                d.extend(chunk(if id == b"00dc" { b"ix00" } else { b"ix01" }, &x));
            }
            let mut s = words(&[4, tables.len() as u32 / 16]);
            s.extend_from_slice(id);
            s.extend(words(&[0; 3]));
            s.extend(tables);
            supers.push(s);
        }
        let n = d.len() as u64;
        let mut f = Src { f: BufReader::new(Box::new(std::io::Cursor::new(d)) as super::super::Input), len: n };
        let mut tracks = open(file(false, false, false)).tracks;
        for (t, s) in tracks.iter_mut().zip(&supers) {
            (t.chunks, t.indx) = (Vec::new(), s.clone());
        }
        assert!(open_dml(&mut f, &mut tracks));
        for (a, b) in tracks.iter().zip(&plain.tracks) {
            assert!(a.chunks.iter().map(|c| (c.offset, c.size)).eq(b.chunks.iter().map(|c| (c.offset, c.size))));
        }
        // Places that aren't right: not used.
        for (t, s) in tracks.iter_mut().zip(&supers) {
            (t.chunks, t.indx) = (Vec::new(), s.clone());
            t.indx[24] ^= 3;
        }
        assert!(!open_dml(&mut f, &mut tracks));
    }

    fn open(d: Vec<u8>) -> AviDemuxer {
        let n = d.len() as u64;
        AviDemuxer::open_input(Box::new(std::io::Cursor::new(d)), n, Path::new("x.avi")).unwrap()
    }

    /// Ten ticks to a picture (100 a second), the ones between empty.
    #[test]
    fn empty_ticks_do_not_count_as_pictures() {
        let mut vh = b"vidsMJPG".to_vec();
        vh.extend(words(&[0, 0, 0, 1, 100, 0, 100, 0, 0, 0, 0, 0]));
        let mut vf = words(&[40, 32, 16, 0x18_0001]);
        vf.extend_from_slice(b"MJPG");
        vf.extend(words(&[0; 5]));
        let hdrl = list(b"hdrl", &[chunk(b"avih", &words(&[10_000; 14])), list(b"strl", &[chunk(b"strh", &vh), chunk(b"strf", &vf)])]);
        let parts: Vec<_> = (0..100).map(|i| chunk(b"00dc", &vec![1; if i % 10 == 0 { 6 } else { 0 }])).collect();
        let d = open([b"RIFF\0\0\0\0AVI ".to_vec(), hdrl, list(b"movi", &parts)].concat());
        assert!((d.info.streams[0].fps - 10.0).abs() < 1e-6 && d.tracks[0].chunks.len() == 10);
        assert!((d.info.duration - 1.0).abs() < 1e-9);
    }

    #[test]
    fn index_kinds_and_none_at_all_give_the_same() {
        for (with_index, absolute, cut) in [(true, false, false), (true, true, false), (false, false, false), (false, false, true)] {
            let mut d = open(file(with_index, absolute, cut));
            let s = &d.info().streams;
            assert_eq!((s[0].codec, s[0].width, s[0].height, s[0].fps), (Codec::Mjpeg, 32, 16, 10.0));
            assert_eq!((s[1].codec, s[1].sample_rate, s[1].channels, s[1].name.as_str()), (Codec::Pcm, 8000, 1, "Mic"));
            assert!((d.info().duration - 1.0).abs() < 1e-9);
            let (mut pics, mut sound) = (Vec::new(), 0);
            while let Some(p) = d.next_packet().unwrap() {
                if p.stream == 0 {
                    pics.push(((p.pts * 10.0).round() as i32, p.data.len()));
                } else {
                    assert!((p.pts - sound as f64 / 16000.0).abs() < 1e-9);
                    sound += p.data.len();
                }
            }
            assert_eq!(pics, [0, 1, 2, 4, 5, 6, 7, 8, 9].map(|i| (i, 5 + i as usize)), "index {with_index} {absolute}, cut {cut}");
            assert_eq!(sound, if cut { 9 * 1600 } else { 16000 });
            d.seek(0.55).unwrap();
            assert_eq!(d.next_packet().unwrap().unwrap().pts, 0.5);
        }
    }
}
