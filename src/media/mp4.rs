// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! ISO-BMFF (MP4 / MOV) demuxer. Builds a per-track sample table from
//! stts/ctts/stsc/stsz/stco/co64/stss and interleaves packets by time.
//! Fragmented MP4 (moof / trun) is read too.
//!
//! Every size and count comes from the file and is checked before it is used:
//! boxes must fit in the file (a last box running past the end, as in a
//! recording cut short, ends the walk), and a track holds at most
//! `MAX_SAMPLES` samples.

use super::pcm::{Format, Samples};
use super::{err, Codec, Container, Demuxer, MediaInfo, Packet, Result, StreamInfo, StreamKind};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Copy)]
struct Sample {
    offset: u64,
    size: u32,
    dts: i64,
    cts: i32,
    key: bool,
}

struct Track {
    stream: usize,
    track_id: u32,
    timescale: u32,
    /// Edit-list media start (in timescale units): presentation time 0
    /// corresponds to this media time (e.g. AAC encoder priming).
    media_start: i64,
    samples: Vec<Sample>,
    cursor: usize,
}

pub struct Mp4Demuxer {
    f: BufReader<super::Input>,
    info: MediaInfo,
    tracks: Vec<Track>,
}

fn be16(b: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([b[o], b[o + 1]])
}
fn be32(b: &[u8], o: usize) -> u32 {
    u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
/// Samples per track at most (a day of 60 fps video is ~5 million): a
/// damaged table can't ask for more memory than this (~3 GB) holds.
const MAX_SAMPLES: usize = 100_000_000;

fn be64(b: &[u8], o: usize) -> u64 {
    ((be32(b, o) as u64) << 32) | be32(b, o + 4) as u64
}

/// Iterate child boxes of a box body: yields (type, body).
fn boxes(mut d: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while d.len() >= 8 {
        let mut size = be32(d, 0) as u64;
        let typ = [d[4], d[5], d[6], d[7]];
        let mut hdr = 8;
        if size == 1 {
            if d.len() < 16 {
                break;
            }
            size = be64(d, 8);
            hdr = 16;
        } else if size == 0 {
            size = d.len() as u64;
        }
        if size < hdr as u64 || size > d.len() as u64 {
            break;
        }
        out.push((typ, &d[hdr..size as usize]));
        d = &d[size as usize..];
    }
    out
}

fn find<'a>(d: &'a [u8], t: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(d).into_iter().find(|(ty, _)| ty == t).map(|(_, b)| b)
}

/// Check the slice has at least `n` bytes.
fn need(b: &[u8], n: usize) -> Result<()> {
    if b.len() < n {
        err("truncated MP4 box")
    } else {
        Ok(())
    }
}

impl Mp4Demuxer {
    pub fn open(path: &Path) -> Result<Self> {
        let f = File::open(path)?;
        let len = f.metadata()?.len();
        Self::open_input(Box::new(f), len, path)
    }

    /// From any source (a file, or bytes in memory); `path` only names it.
    pub fn open_input(mut f: super::Input, len: u64, path: &Path) -> Result<Self> {

        // Locate moov among top-level boxes (it may be at the end).
        let mut pos = 0u64;
        let mut moov = None;
        let mut moofs: Vec<(u64, u64, u64)> = Vec::new(); // (box start, header size, body size)
        while len.saturating_sub(pos) >= 8 {
            f.seek(SeekFrom::Start(pos))?;
            let mut h = [0u8; 16];
            f.read_exact(&mut h[..8])?;
            let mut size = be32(&h, 0) as u64;
            let typ = [h[4], h[5], h[6], h[7]];
            let mut hdr = 8;
            if size == 1 {
                if len - pos < 16 {
                    break; // a cut-off header at the very end
                }
                f.read_exact(&mut h[8..16])?;
                size = be64(&h, 8);
                hdr = 16;
            } else if size == 0 {
                size = len - pos;
            }
            if size < hdr {
                return err("corrupt MP4 box header");
            }
            if size > len - pos {
                // Runs past the end of the file: a damaged index box can't be
                // read; anything else (a cut-off mdat) ends the walk, and the
                // samples that are there still play.
                if &typ == b"moov" || &typ == b"moof" {
                    return err("truncated MP4 (the index box runs past the end of the file)");
                }
                break;
            }
            if &typ == b"moov" {
                if size > 512 * 1024 * 1024 {
                    return err("moov box too large");
                }
                let mut body = vec![0u8; (size - hdr) as usize];
                f.read_exact(&mut body)?;
                moov = Some(body);
            } else if &typ == b"moof" {
                moofs.push((pos, hdr, size - hdr));
            }
            pos += size; // (size <= len - pos: no overflow)
        }
        let Some(moov) = moov else { return err("no moov box (incomplete recording?)") };

        let mut info = MediaInfo {
            path: path.to_path_buf(),
            container: Container::Mp4,
            file_size: len,
            duration: 0.0,
            title: String::new(),
            streams: Vec::new(),
        };
        if let Some(mvhd) = find(&moov, b"mvhd") {
            need(mvhd, 20)?;
            let (ts, dur) = if mvhd[0] == 1 {
                need(mvhd, 32)?;
                (be32(mvhd, 20), be64(mvhd, 24))
            } else {
                (be32(mvhd, 12), be32(mvhd, 16) as u64)
            };
            if ts > 0 {
                info.duration = dur as f64 / ts as f64;
            }
        }

        let mut tracks = Vec::new();
        for (ty, trak) in boxes(&moov) {
            if &ty != b"trak" {
                continue;
            }
            if let Some(t) = parse_trak(trak, info.streams.len(), &mut info.streams)? {
                tracks.push(t);
            }
        }
        if info.streams.is_empty() {
            return err("MP4 contains no tracks");
        }
        if !moofs.is_empty() {
            let trex = find(&moov, b"mvex").map(parse_trex).unwrap_or_default();
            for (start, hdr, body) in moofs {
                if body > 64 * 1024 * 1024 {
                    return err("moof box too large");
                }
                f.seek(SeekFrom::Start(start + hdr))?;
                let mut buf = vec![0u8; body as usize];
                f.read_exact(&mut buf)?;
                parse_moof(&buf, start, &trex, &mut tracks)?;
            }
        }
        // Track durations may exceed mvhd (or mvhd may be zero).
        for t in &tracks {
            if let Some(last) = t.samples.last() {
                let end = (last.dts + last.cts as i64 - t.media_start) as f64 / t.timescale as f64;
                info.duration = info.duration.max(end);
            }
        }
        for s in &mut info.streams {
            s.finalize();
        }
        Ok(Mp4Demuxer { f: BufReader::with_capacity(256 * 1024, f), info, tracks })
    }
}

/// Per-track fragment defaults from `mvex/trex`: track_id -> (duration, size, flags).
fn parse_trex(mvex: &[u8]) -> Vec<(u32, u32, u32, u32)> {
    boxes(mvex)
        .into_iter()
        .filter(|(t, b)| t == b"trex" && b.len() >= 24)
        .map(|(_, b)| (be32(b, 4), be32(b, 12), be32(b, 16), be32(b, 20)))
        .collect()
}

/// Parse one `moof` (ISO/IEC 14496-12 8.8): append its samples to tracks.
/// `moof_start` is the file offset of the moof box (default data base).
fn parse_moof(moof: &[u8], moof_start: u64, trex: &[(u32, u32, u32, u32)], tracks: &mut [Track]) -> Result<()> {
    for (ty, traf) in boxes(moof) {
        if &ty != b"traf" {
            continue;
        }
        let Some(tfhd) = find(traf, b"tfhd") else { continue };
        need(tfhd, 8)?;
        let flags = be32(tfhd, 0) & 0xFF_FFFF;
        let track_id = be32(tfhd, 4);
        let Some(tr) = tracks.iter_mut().find(|t| t.track_id == track_id) else { continue };
        let defaults = trex.iter().find(|t| t.0 == track_id).copied().unwrap_or((track_id, 0, 0, 0));
        let mut o = 8;
        let mut base = moof_start;
        if flags & 0x1 != 0 {
            need(tfhd, o + 8)?;
            base = be64(tfhd, o);
            o += 8;
        }
        if flags & 0x2 != 0 {
            o += 4; // sample_description_index
        }
        let mut def_dur = defaults.1;
        let mut def_size = defaults.2;
        let mut def_flags = defaults.3;
        if flags & 0x8 != 0 {
            need(tfhd, o + 4)?;
            def_dur = be32(tfhd, o);
            o += 4;
        }
        if flags & 0x10 != 0 {
            need(tfhd, o + 4)?;
            def_size = be32(tfhd, o);
            o += 4;
        }
        if flags & 0x20 != 0 {
            need(tfhd, o + 4)?;
            def_flags = be32(tfhd, o);
        }
        // Decode time of the first sample in this fragment.
        let mut dts = match find(traf, b"tfdt") {
            Some(t) if t.len() >= 8 => {
                if t[0] == 1 && t.len() >= 12 {
                    be64(t, 4) as i64
                } else {
                    be32(t, 4) as i64
                }
            }
            _ => tr.samples.last().map(|s| s.dts + tr_last_dur(tr)).unwrap_or(0),
        };
        let mut next_data = base;
        for (ty, trun) in boxes(traf) {
            if &ty != b"trun" {
                continue;
            }
            need(trun, 8)?;
            let tf = be32(trun, 0) & 0xFF_FFFF;
            let count = be32(trun, 4) as usize;
            let mut o = 8;
            let mut data = next_data;
            if tf & 0x1 != 0 {
                need(trun, o + 4)?;
                data = (base as i64 + be32(trun, o) as i32 as i64) as u64;
                o += 4;
            }
            let mut first_flags = None;
            if tf & 0x4 != 0 {
                need(trun, o + 4)?;
                first_flags = Some(be32(trun, o));
                o += 4;
            }
            let per = 4 * ((tf & 0x100 != 0) as usize + (tf & 0x200 != 0) as usize + (tf & 0x400 != 0) as usize + (tf & 0x800 != 0) as usize);
            need(trun, o + per * count)?;
            if count > MAX_SAMPLES - tr.samples.len().min(MAX_SAMPLES) {
                return err("too many samples in an MP4 track");
            }
            for i in 0..count {
                let mut dur = def_dur;
                let mut size = def_size;
                let mut sflags = if i == 0 { first_flags.unwrap_or(def_flags) } else { def_flags };
                let mut cts = 0i32;
                if tf & 0x100 != 0 {
                    dur = be32(trun, o);
                    o += 4;
                }
                if tf & 0x200 != 0 {
                    size = be32(trun, o);
                    o += 4;
                }
                if tf & 0x400 != 0 {
                    sflags = be32(trun, o);
                    o += 4;
                }
                if tf & 0x800 != 0 {
                    let v = be32(trun, o);
                    // Unsigned in version 0, signed in 1: offsets never reach 2^31, so one reading serves both.
                    cts = v as i32;
                    o += 4;
                }
                // sample_is_non_sync_sample is bit 16 of the sample flags.
                tr.samples.push(Sample { offset: data, size, dts, cts, key: sflags & 0x1_0000 == 0 });
                // (Damaged offsets just fail to read later; never overflow here.)
                data = data.wrapping_add(size as u64);
                dts = dts.wrapping_add(dur as i64);
            }
            next_data = data;
        }
    }
    Ok(())
}

fn tr_last_dur(t: &Track) -> i64 {
    let n = t.samples.len();
    if n >= 2 {
        t.samples[n - 1].dts - t.samples[n - 2].dts
    } else {
        0
    }
}

fn parse_trak(trak: &[u8], index: usize, streams: &mut Vec<StreamInfo>) -> Result<Option<Track>> {
    let track_id = match find(trak, b"tkhd") {
        Some(t) if t.len() >= 24 => {
            if t[0] == 1 {
                be32(t, 20) as u64
            } else {
                be32(t, 12) as u64
            }
        }
        _ => 0,
    };
    let Some(mdia) = find(trak, b"mdia") else { return Ok(None) };
    let Some(mdhd) = find(mdia, b"mdhd") else { return Ok(None) };
    need(mdhd, 24)?;
    let (timescale, lang_off) = if mdhd[0] == 1 { (be32(mdhd, 20), 32) } else { (be32(mdhd, 12), 20) };
    if timescale == 0 {
        return Ok(None);
    }
    let language = if mdhd.len() >= lang_off + 2 {
        let l = be16(mdhd, lang_off);
        let c = |s: u16| (((l >> s) & 0x1F) as u8 + 0x60) as char;
        let s: String = [c(10), c(5), c(0)].iter().collect();
        if s == "und" || l == 0 {
            String::new()
        } else {
            s
        }
    } else {
        String::new()
    };
    let handler = find(mdia, b"hdlr").filter(|h| h.len() >= 12).map(|h| [h[8], h[9], h[10], h[11]]);
    let kind = match handler.as_ref() {
        Some(b"vide") => StreamKind::Video,
        Some(b"soun") => StreamKind::Audio,
        Some(b"subt") | Some(b"text") | Some(b"sbtl") => StreamKind::Subtitle,
        _ => StreamKind::Other,
    };
    let Some(stbl) = find(mdia, b"minf").and_then(|m| find(m, b"stbl")) else { return Ok(None) };

    let mut s = StreamInfo::new(index, track_id, kind);
    s.language = language;
    s.default = true;
    // Track title from udta/name if present.
    if let Some(name) = find(trak, b"udta").and_then(|u| find(u, b"name")) {
        s.name = String::from_utf8_lossy(name).trim_matches('\0').to_string();
    }

    if let Some(stsd) = find(stbl, b"stsd") {
        need(stsd, 8)?;
        if let Some((fmt, entry)) = boxes(&stsd[8..]).into_iter().next() {
            s.codec_tag = String::from_utf8_lossy(&fmt).into_owned();
            parse_sample_entry(&mut s, &fmt, entry);
        }
    }

    // --- sample table --------------------------------------------------------
    let stts = find(stbl, b"stts");
    let stsz = find(stbl, b"stsz");
    let stsc = find(stbl, b"stsc");
    let (co, co64) = match (find(stbl, b"stco"), find(stbl, b"co64")) {
        (Some(c), _) => (Some(c), false),
        (None, Some(c)) => (Some(c), true),
        _ => (None, false),
    };
    let mut samples = Vec::new();
    if let (Some(stts), Some(stsz), Some(stsc), Some(co)) = (stts, stsz, stsc, co) {
        need(stsz, 12)?;
        let fixed = be32(stsz, 4);
        // Uncompressed sound in QuickTime files: the table counts single samples
        // (their size often as 1); they are read in packets of many.
        let frame = s.pcm.map_or(0, |p| p.frame_bytes() as u32);
        let single = frame > 0 && (fixed == 1 || fixed == frame) && stts.len() >= 16 && be32(stts, 12) == 1;
        let count = be32(stsz, 8) as usize;
        if count > MAX_SAMPLES && !single {
            return err("too many samples in an MP4 track");
        }
        if fixed == 0 {
            need(stsz, 12 + count * 4)?;
        }
        let size_of = |i: usize| if fixed != 0 { fixed } else { be32(stsz, 12 + i * 4) };

        need(co, 8)?;
        let nchunks = be32(co, 4) as usize;
        need(co, 8 + nchunks * if co64 { 8 } else { 4 })?;
        let chunk_off = |i: usize| if co64 { be64(co, 8 + i * 8) } else { be32(co, 8 + i * 4) as u64 };

        need(stsc, 8)?;
        let nstsc = be32(stsc, 4) as usize;
        need(stsc, 8 + nstsc * 12)?;
        let stsc_e: Vec<(usize, usize)> =
            (0..nstsc).map(|i| (be32(stsc, 8 + i * 12) as usize, be32(stsc, 12 + i * 12) as usize)).collect();

        // (Grown as samples are found; the count alone doesn't get memory up front.)
        samples.reserve(count.min(1 << 20));
        let mut si = 0usize;
        for (ei, (first, per)) in stsc_e.iter().enumerate() {
            let next_first = stsc_e.get(ei + 1).map(|e| e.0).unwrap_or(nchunks + 1);
            for chunk in *first..next_first {
                if chunk == 0 || chunk > nchunks {
                    break;
                }
                let mut off = chunk_off(chunk - 1);
                if single {
                    let mut left = (*per).min(count - si);
                    while left > 0 && samples.len() < MAX_SAMPLES {
                        let n = left.min(super::pcm::PACKET as usize);
                        let size = n as u32 * frame;
                        samples.push(Sample { offset: off, size, dts: si as i64, cts: 0, key: true });
                        off = off.wrapping_add(size as u64);
                        si += n;
                        left -= n;
                    }
                    continue;
                }
                for _ in 0..*per {
                    if si >= count {
                        break;
                    }
                    let sz = size_of(si);
                    samples.push(Sample { offset: off, size: sz, dts: 0, cts: 0, key: true });
                    off = off.wrapping_add(sz as u64);
                    si += 1;
                }
            }
        }

        // Decode timestamps
        need(stts, 8)?;
        let n = be32(stts, 4) as usize;
        need(stts, 8 + n * 8)?;
        let mut i = 0;
        let mut t: i64 = 0;
        // (Counts past the last sample are ignored: no looping over them.)
        for e in 0..if single { 0 } else { n } {
            if i >= samples.len() {
                break;
            }
            let (c, d) = (be32(stts, 8 + e * 8), be32(stts, 12 + e * 8));
            for _ in 0..(c as usize).min(samples.len() - i) {
                samples[i].dts = t;
                i += 1;
                t = t.wrapping_add(d as i64);
            }
        }
        // Composition offsets
        if let Some(ctts) = find(stbl, b"ctts") {
            if ctts.len() >= 8 {
                let n = be32(ctts, 4) as usize;
                let mut i = 0;
                for e in 0..n.min((ctts.len() - 8) / 8) {
                    if i >= samples.len() {
                        break;
                    }
                    let c = be32(ctts, 8 + e * 8);
                    let off = be32(ctts, 12 + e * 8) as i32; // v0 unsigned / v1 signed: same bits
                    for _ in 0..(c as usize).min(samples.len() - i) {
                        samples[i].cts = off;
                        i += 1;
                    }
                }
            }
        }
        // Sync samples
        if let Some(stss) = find(stbl, b"stss") {
            if stss.len() >= 8 {
                for smp in samples.iter_mut() {
                    smp.key = false;
                }
                let n = be32(stss, 4) as usize;
                for e in 0..n.min((stss.len() - 8) / 4) {
                    let k = be32(stss, 8 + e * 4) as usize;
                    if k >= 1 && k <= samples.len() {
                        samples[k - 1].key = true;
                    }
                }
            }
        }
    }

    if s.kind == StreamKind::Video && samples.len() > 1 {
        let span = (samples.last().unwrap().dts - samples[0].dts) as f64 / timescale as f64;
        if span > 0.0 {
            s.fps = (samples.len() - 1) as f64 / span;
            s.fps = snap_fps(s.fps);
        }
    }
    // Edit list: first non-empty edit gives the media time shown at t=0.
    let mut media_start = 0i64;
    if let Some(elst) = find(trak, b"edts").and_then(|e| find(e, b"elst")) {
        if elst.len() >= 8 {
            let v1 = elst[0] == 1;
            let n = be32(elst, 4) as usize;
            let es = if v1 { 20 } else { 12 };
            for i in 0..n {
                let o = 8 + i * es;
                if elst.len() < o + es {
                    break;
                }
                let mt = if v1 { be64(elst, o + 8) as i64 } else { be32(elst, o + 4) as i32 as i64 };
                if mt >= 0 {
                    media_start = mt;
                    break;
                }
            }
        }
    }
    streams.push(s);
    Ok(Some(Track { stream: index, track_id: track_id as u32, timescale, media_start, samples, cursor: 0 }))
}

/// Snap measured rates to the standard ones (23.976, 29.97, 59.94, ...).
pub fn snap_fps(f: f64) -> f64 {
    const STD: [f64; 13] = [
        24000.0 / 1001.0, 24.0, 25.0, 30000.0 / 1001.0, 30.0, 48.0, 50.0,
        60000.0 / 1001.0, 60.0, 100.0, 120000.0 / 1001.0, 120.0, 144.0,
    ];
    let best = STD
        .iter()
        .copied()
        .min_by(|a, b| (f - a).abs().partial_cmp(&(f - b).abs()).unwrap())
        .unwrap_or(f);
    if (f - best).abs() / best < 0.004 {
        best
    } else {
        f
    }
}

fn parse_sample_entry(s: &mut StreamInfo, fmt: &[u8; 4], e: &[u8]) {
    match s.kind {
        StreamKind::Video => {
            if e.len() < 78 {
                return;
            }
            s.width = be16(e, 24) as u32;
            s.height = be16(e, 26) as u32;
            let kids = &e[78..];
            s.codec = match fmt {
                b"av01" => Codec::Av1,
                b"avc1" | b"avc3" => Codec::H264,
                b"hvc1" | b"hev1" => Codec::Hevc,
                b"vp09" => Codec::Vp9,
                b"vp08" => Codec::Vp8,
                // ProRes 422: apco/apcs/apcn/apch; 4444: ap4h/ap4x (art pack).
                b"apco" | b"apcs" | b"apcn" | b"apch" | b"ap4h" | b"ap4x" => Codec::ProRes,
                b"jpeg" | b"mjpa" | b"mjpb" | b"MJPG" | b"mjpg" | b"AVDJ" | b"dmb1" => Codec::Mjpeg,
                // MPEG-4's name for many codecs; its descriptor says which (0x6C: JPEG).
                b"mp4v" if find(kids, b"esds").and_then(parse_esds).is_some_and(|x| x.0 == 0x6C) => Codec::Mjpeg,
                // (0x60 to 0x65: MPEG-2's profiles, 0x6A: MPEG-1.)
                b"mp4v" if find(kids, b"esds").and_then(parse_esds).is_some_and(|x| matches!(x.0, 0x60..=0x65 | 0x6A)) => Codec::Mpeg2,
                // QuickTime has a name for each camera format: HDV, IMX, XDCAM.
                b"mp2v" | b"m2v1" | b"mpeg" | b"mpg1" | b"mpg2" | [b'h', b'd', b'v', _] | [b'm', b'x', b'3'..=b'5', b'n' | b'p'] | [b'x', b'd', b'v' | b'h' | b'5', _] => Codec::Mpeg2,
                _ => Codec::Unknown,
            };
            let cfg = match s.codec {
                Codec::Av1 => find(kids, b"av1C"),
                Codec::H264 => find(kids, b"avcC"),
                Codec::Hevc => find(kids, b"hvcC"),
                Codec::Vp9 | Codec::Vp8 => find(kids, b"vpcC"),
                // (Interlaced: which field comes first.)
                Codec::Mjpeg => find(kids, b"fiel"),
                _ => None,
            };
            if let Some(c) = cfg {
                s.extradata = c.to_vec();
            }
        }
        StreamKind::Audio => {
            if e.len() < 28 {
                return;
            }
            let version = be16(e, 8);
            s.channels = be16(e, 16);
            s.sample_rate = be32(e, 24) >> 16;
            let kids_at = match version {
                1 => 28 + 16,
                2 => 28 + 36,
                _ => 28,
            };
            let kids = e.get(kids_at..).unwrap_or(&[]);
            s.codec = match fmt {
                b"mp4a" => Codec::Aac,
                b"Opus" => Codec::Opus,
                b"fLaC" => Codec::Flac,
                b"alac" => Codec::Alac,
                b"ac-3" => Codec::Ac3,
                b"ec-3" => Codec::Eac3,
                b".mp3" => Codec::Mp3,
                b"lpcm" | b"sowt" | b"twos" | b"ipcm" | b"fpcm" | b"raw " | b"NONE" | b"in24" | b"in32" | b"fl32" | b"fl64" | b"ulaw" | b"alaw" => Codec::Pcm,
                _ => Codec::Unknown,
            };
            if version == 2 && e.len() >= 64 {
                // QuickTime's newer sound description: rate and channels are further on.
                s.sample_rate = f64::from_bits(be64(e, 32)).clamp(0.0, 1e6) as u32;
                s.channels = be32(e, 40).min(u16::MAX as u32) as u16;
            }
            if s.codec == Codec::Pcm {
                s.pcm = pcm_format(fmt, e, version, kids, s.channels);
            }
            if s.codec == Codec::Opus {
                // dOps (big-endian) -> the OpusHead form Ogg / Matroska use.
                if let Some(d) = find(kids, b"dOps") {
                    if d.len() >= 11 {
                        let mut h = b"OpusHead".to_vec();
                        h.push(1);
                        h.push(d[1]);
                        h.extend_from_slice(&u16::from_be_bytes([d[2], d[3]]).to_le_bytes());
                        h.extend_from_slice(&u32::from_be_bytes([d[4], d[5], d[6], d[7]]).to_le_bytes());
                        h.extend_from_slice(&i16::from_be_bytes([d[8], d[9]]).to_le_bytes());
                        h.extend_from_slice(&d[10..]);
                        s.extradata = h;
                    }
                }
            }
            // (Both after a version and flags; in QuickTime files one box further in.)
            let own = match s.codec {
                Codec::Flac => find(kids, b"dfLa"),
                Codec::Alac => find(kids, b"alac").or_else(|| find(kids, b"wave").and_then(|w| find(w, b"alac"))),
                _ => None,
            };
            if let Some(d) = own.and_then(|d| d.get(4..)) {
                s.extradata = d.to_vec();
            }
            if s.codec == Codec::Aac {
                // (QuickTime files have it one box further in.)
                if let Some(esds) = find(kids, b"esds").or_else(|| find(kids, b"wave").and_then(|w| find(w, b"esds"))) {
                    if let Some((oti, dsi)) = parse_esds(esds) {
                        if oti == 0x6B || oti == 0x69 {
                            s.codec = Codec::Mp3;
                        }
                        s.extradata = dsi;
                    }
                }
            }
        }
        _ => {
            s.codec = Codec::Text;
        }
    }
}

/// How a sound track's uncompressed samples are written (QuickTime File
/// Format; ISO/IEC 23003-5 for `ipcm` / `fpcm`).
fn pcm_format(fmt: &[u8; 4], e: &[u8], version: u16, kids: &[u8], channels: u16) -> Option<Format> {
    let bits = be16(e, 18);
    // An "enda" box (inside "wave" as a rule) with 1: little-endian.
    let enda = find(kids, b"enda").or_else(|| find(kids, b"wave").and_then(|w| find(w, b"enda")));
    let big = enda.is_none_or(|b| b.len() < 2 || be16(b, 0) == 0);
    let (samples, bits, big) = match fmt {
        b"sowt" => (Samples::Signed, bits, false),
        b"twos" => (Samples::Signed, bits, true),
        b"NONE" if bits == 16 => (Samples::Signed, 16, true),
        b"raw " | b"NONE" => (Samples::Unsigned, 8, true),
        b"in24" => (Samples::Signed, 24, big),
        b"in32" => (Samples::Signed, 32, big),
        b"fl32" => (Samples::Float, 32, big),
        b"fl64" => (Samples::Float, 64, big),
        b"ulaw" => (Samples::MuLaw, 8, true),
        b"alaw" => (Samples::ALaw, 8, true),
        b"lpcm" if version == 2 && e.len() >= 64 => {
            // Flags: 1 floating point, 2 big-endian, 4 signed.
            let (bits, flags) = (be32(e, 48).min(255) as u16, be32(e, 52));
            let kind = if flags & 1 != 0 { Samples::Float } else if flags & 4 != 0 { Samples::Signed } else { Samples::Unsigned };
            (kind, bits, flags & 2 != 0)
        }
        b"ipcm" | b"fpcm" => {
            let c = find(kids, b"pcmC").filter(|c| c.len() >= 6)?;
            (if fmt == b"fpcm" { Samples::Float } else { Samples::Signed }, c[5] as u16, c[4] & 1 == 0)
        }
        _ => return None,
    };
    Format::new(samples, bits, big, channels)
}

/// Returns (objectTypeIndication, DecoderSpecificInfo).
fn parse_esds(d: &[u8]) -> Option<(u8, Vec<u8>)> {
    let mut p = 4; // version + flags
    let read_desc = |p: &mut usize| -> Option<(u8, usize)> {
        let tag = *d.get(*p)?;
        *p += 1;
        let mut len = 0usize;
        for _ in 0..4 {
            let b = *d.get(*p)?;
            *p += 1;
            len = (len << 7) | (b & 0x7F) as usize;
            if b & 0x80 == 0 {
                break;
            }
        }
        Some((tag, len))
    };
    let (tag, _) = read_desc(&mut p)?;
    if tag != 0x03 {
        return None;
    }
    p += 2; // ES_ID
    let flags = *d.get(p)?;
    p += 1;
    if flags & 0x80 != 0 {
        p += 2;
    }
    if flags & 0x40 != 0 {
        p += 1 + *d.get(p)? as usize;
    }
    if flags & 0x20 != 0 {
        p += 2;
    }
    let (tag, _) = read_desc(&mut p)?;
    if tag != 0x04 {
        return None;
    }
    let oti = *d.get(p)?;
    p += 13;
    let (tag, len) = read_desc(&mut p)?;
    if tag != 0x05 {
        return Some((oti, Vec::new()));
    }
    Some((oti, d.get(p..p + len)?.to_vec()))
}

impl Demuxer for Mp4Demuxer {
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn info_mut(&mut self) -> &mut MediaInfo {
        &mut self.info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            // Pick the track whose next sample is earliest in time.
            let mut best: Option<(usize, f64)> = None;
            for (ti, t) in self.tracks.iter().enumerate() {
                if let Some(smp) = t.samples.get(t.cursor) {
                    let ts = smp.dts as f64 / t.timescale as f64;
                    if best.is_none_or(|(_, b)| ts < b) {
                        best = Some((ti, ts));
                    }
                }
            }
            let Some((ti, _)) = best else { return Ok(None) };
            let t = &mut self.tracks[ti];
            let smp = t.samples[t.cursor];
            let dur = t
                .samples
                .get(t.cursor + 1)
                .map(|n| (n.dts - smp.dts) as f64 / t.timescale as f64)
                .unwrap_or(0.0);
            t.cursor += 1;
            let (stream, ts, ms) = (t.stream, t.timescale, t.media_start);
            if smp.size as u64 > 256 * 1024 * 1024 {
                return err("sample too large");
            }
            self.f.seek(SeekFrom::Start(smp.offset))?;
            let mut data = vec![0u8; smp.size as usize];
            if let Err(e) = self.f.read_exact(&mut data) {
                // A file cut off part way plays up to there.
                if e.kind() == std::io::ErrorKind::UnexpectedEof {
                    let t = &mut self.tracks[ti];
                    t.cursor = t.samples.len();
                    continue;
                }
                return Err(e.into());
            }
            return Ok(Some(Packet {
                stream,
                alpha: None,
                pts: (smp.dts + smp.cts as i64 - ms) as f64 / ts as f64,
                dur,
                key: smp.key,
                data,
                pos: Some(smp.offset),
            }));
        }
    }

    fn seek(&mut self, t: f64) -> Result<()> {
        for tr in &mut self.tracks {
            let target = (t.max(0.0) * tr.timescale as f64) as i64 + tr.media_start;
            let mut i = tr.samples.partition_point(|s| s.dts <= target).saturating_sub(1);
            while i > 0 && !tr.samples[i].key {
                i -= 1;
            }
            tr.cursor = i;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Mp4Demuxer;
    use crate::media::Demuxer;

    fn bx(t: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(t);
        v.extend_from_slice(body);
        v
    }
    fn words(w: &[u32]) -> Vec<u8> {
        w.iter().flat_map(|x| x.to_be_bytes()).collect()
    }

    /// A small sound track of `n` 4-byte samples: ftyp, moov, mdat. `stts` /
    /// `stsz` / extra bytes after the mdat as given.
    fn file(n: u32, stts: Vec<u8>, stsz_count: u32, tail: &[u8]) -> Vec<u8> {
        let ftyp = bx(b"ftyp", b"isom\0\0\0\0isom");
        let build = |mdat_at: u32| {
            let mdhd = bx(b"mdhd", &words(&[0, 0, 0, 1000, n, 0]));
            let hdlr = bx(b"hdlr", &[words(&[0, 0]), b"soun".to_vec(), vec![0; 13]].concat());
            let stbl = bx(
                b"stbl",
                &[
                    bx(b"stts", &stts),
                    bx(b"stsz", &words(&[0, 4, stsz_count])),
                    bx(b"stsc", &words(&[0, 1, 1, n.max(1), 1])),
                    bx(b"stco", &words(&[0, 1, mdat_at])),
                ]
                .concat(),
            );
            let mdia = bx(b"mdia", &[mdhd, hdlr, bx(b"minf", &stbl)].concat());
            bx(b"moov", &bx(b"trak", &mdia))
        };
        let moov_len = build(0).len() as u32;
        let moov = build(ftyp.len() as u32 + moov_len + 8);
        let mdat = bx(b"mdat", &vec![7u8; n as usize * 4]);
        [ftyp, moov, mdat, tail.to_vec()].concat()
    }
    fn open(d: Vec<u8>) -> crate::media::Result<Mp4Demuxer> {
        let len = d.len() as u64;
        Mp4Demuxer::open_input(Box::new(std::io::Cursor::new(d)), len, std::path::Path::new("t.mp4"))
    }
    fn packets(m: &mut Mp4Demuxer) -> usize {
        let mut k = 0;
        while let Ok(Some(_)) = m.next_packet() {
            k += 1;
        }
        k
    }

    #[test]
    fn well_formed_file_reads_every_sample() {
        let mut m = open(file(10, words(&[0, 1, 10, 1]), 10, &[])).unwrap();
        assert_eq!(packets(&mut m), 10);
    }

    /// Damaged or cut-off box sizes: a bounded error or the readable part,
    /// never an overflow, a hang or a huge allocation.
    #[test]
    fn damaged_box_sizes_are_bounded() {
        let ok = || words(&[0, 1, 10, 1]);
        // A last box claiming more than the file holds (a recording cut short):
        // what is there still opens.
        let mut cut = file(10, ok(), 10, &[]);
        let at = cut.len() - 40 - 8;
        cut[at..at + 4].copy_from_slice(&1_000_000u32.to_be_bytes());
        assert!(open(cut).is_ok());
        // An extended size of u64::MAX after the index (cursor overflow before).
        let huge = [&1u32.to_be_bytes()[..], b"free", &u64::MAX.to_be_bytes()].concat();
        assert_eq!(packets(&mut open(file(10, ok(), 10, &huge)).unwrap()), 10);
        // An extended header cut off at the end of the file.
        let half = [&1u32.to_be_bytes()[..], b"free", &[0, 0][..]].concat();
        assert!(open(file(10, ok(), 10, &half)).is_ok());
        // Sizes smaller than the header.
        let small = [&4u32.to_be_bytes()[..], b"free"].concat();
        assert!(open(file(10, ok(), 10, &small)).is_err());
        let small16 = [&1u32.to_be_bytes()[..], b"free", &8u64.to_be_bytes()].concat();
        assert!(open(file(10, ok(), 10, &small16)).is_err());
        // A size-0 box (to the end of the file) after the index.
        let to_end = [&0u32.to_be_bytes()[..], b"free", &[1, 2, 3][..]].concat();
        assert!(open(file(10, ok(), 10, &to_end)).is_ok());
        // An index box running past the end: refused (no 512 MB buffer first).
        let ftyp = bx(b"ftyp", b"isom\0\0\0\0isom");
        let moov = [&400_000_000u32.to_be_bytes()[..], b"moov", &[0u8; 64][..]].concat();
        assert!(open([ftyp, moov].concat()).is_err());
    }

    /// Sample counts from the file can't ask for unbounded memory or work.
    #[test]
    fn damaged_sample_counts_are_bounded() {
        // 4 billion fixed-size samples declared by a tiny file.
        assert!(open(file(10, words(&[0, 1, 10, 1]), u32::MAX, &[])).is_err());
        // Time entries claiming billions of samples each: ignored past the
        // last one (this looped for minutes before).
        let mut stts = words(&[0, 50]);
        for _ in 0..50 {
            stts.extend(words(&[u32::MAX, 1]));
        }
        let t = std::time::Instant::now();
        let mut m = open(file(10, stts, 10, &[])).unwrap();
        assert!(t.elapsed().as_secs() < 2);
        assert_eq!(packets(&mut m), 10);
    }
}
