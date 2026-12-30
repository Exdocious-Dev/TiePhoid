// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! MPEG transport streams (.ts, and .m2ts / .mts from camcorders with their
//! 4-byte time prefix), read with Tiephoid's own code from ISO/IEC 13818-1:
//! the program tables (PAT, PMT), then each stream's PES packets put back
//! together. H.264 comes as an Annex B byte stream: it is handed on with
//! 4-byte lengths and an avcC record built from its SPS / PPS, as MP4 and MKV
//! give it; HEVC (stream type 0x24) likewise, with an hvcC record from its
//! VPS / SPS / PPS. AAC comes in ADTS frames: their headers become the
//! AudioSpecificConfig, each frame one packet. LPCM (camcorders, Blu-ray)
//! comes with a 4-byte header and big-endian samples: handed on as 16-bit
//! little-endian samples, the padding channel of odd layouts left out.

use super::mpeg_ps::Pictures;
use super::{err, Codec, Container, Demuxer, MediaInfo, Packet, Result, StreamInfo, StreamKind};
use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// One elementary stream of the program.
struct Es {
    pid: u16,
    codec: Codec,
    /// The PES being gathered.
    buf: Vec<u8>,
    /// The time (seconds) its next packet without a time stamp gets.
    next_t: f64,
    /// MPEG-2 video: cut into pictures here (a PES may hold several, or a part of one).
    pictures: Pictures,
}

/// One whole PES: (stream, its time stamp if it has one, its payload).
type RawPes = (usize, Option<i64>, Vec<u8>);

pub struct TsDemuxer {
    f: std::io::BufReader<std::fs::File>,
    /// 188 (.ts) or 192 (.m2ts: a 4-byte time code first).
    psize: usize,
    info: MediaInfo,
    es: Vec<Es>,
    /// The first time stamp (90 kHz), the file's zero.
    t0: i64,
    pending: VecDeque<Packet>,
    eof: bool,
    /// After a seek: video before the first key frame is left out (the
    /// reading starts a little before it).
    wait_key: bool,
}

/// The 33-bit time stamp in 5 PES header bytes.
fn ts90(b: &[u8]) -> i64 {
    (((b[0] as i64 >> 1) & 7) << 30) | ((b[1] as i64) << 22) | (((b[2] as i64) >> 1) << 15) | ((b[3] as i64) << 7) | ((b[4] as i64) >> 1)
}

/// A PES packet's payload and its PTS (if it has one).
fn pes_payload(p: &[u8]) -> Option<(Option<i64>, &[u8])> {
    if p.len() < 9 || p[0] != 0 || p[1] != 0 || p[2] != 1 {
        return None;
    }
    let flags = p[7];
    let hl = p[8] as usize;
    let pts = (flags & 0x80 != 0 && p.len() >= 14).then(|| ts90(&p[9..14]));
    p.get(9 + hl..).map(|d| (pts, d))
}

/// NAL units of an Annex B byte stream (start codes removed).
pub(crate) fn nals(d: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut start = None;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            if let Some(s) = start {
                let mut e = i;
                while e > s && d[e - 1] == 0 {
                    e -= 1;
                }
                out.push(&d[s..e]);
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    if let Some(s) = start {
        out.push(&d[s..]);
    }
    out.into_iter().filter(|n| !n.is_empty()).collect()
}

/// An avcC record from one SPS and one PPS.
pub(crate) fn avcc(sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut v = vec![1, sps.get(1).copied().unwrap_or(100), sps.get(2).copied().unwrap_or(0), sps.get(3).copied().unwrap_or(40), 0xFF, 0xE1];
    v.extend_from_slice(&(sps.len() as u16).to_be_bytes());
    v.extend_from_slice(sps);
    v.push(1);
    v.extend_from_slice(&(pps.len() as u16).to_be_bytes());
    v.extend_from_slice(pps);
    v
}

/// An hvcC record (ISO/IEC 14496-15 8.3.3) from the parameter sets: the
/// profile, tier and level from the SPS's profile_tier_level, its chroma
/// format and bit depths, 4-byte NAL lengths.
pub(crate) fn hvcc(vps: &[u8], sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    let r = super::hevc::rbsp(sps.get(2..)?);
    // After the SPS's first byte (VPS id, sub-layers, nesting): 12 bytes of
    // general profile / tier / level.
    let ptl = r.get(1..13)?;
    let s = super::hevc::parse_sps(&r).ok()?;
    let mut v = vec![1];
    v.extend_from_slice(ptl); // profile byte, 4 compatibility, 6 constraint, level
    v.extend_from_slice(&[0xF0, 0x00, 0xFC, 0xFC | (s.chroma_format_idc as u8 & 3), 0xF8 | (s.bit_depth.saturating_sub(8) as u8 & 7), 0xF8 | (s.bit_depth_c.saturating_sub(8) as u8 & 7), 0, 0]);
    // Not constant rate, 1 temporal layer, nested, 4-byte lengths.
    v.push(0x0F | (1 << 3));
    v.push(3);
    for (ty, nal) in [(32u8, vps), (33, sps), (34, pps)] {
        v.push(0x80 | ty);
        v.extend_from_slice(&1u16.to_be_bytes());
        v.extend_from_slice(&(nal.len() as u16).to_be_bytes());
        v.extend_from_slice(nal);
    }
    Some(v)
}

/// The HEVC NAL type of a NAL unit.
fn hevc_type(n: &[u8]) -> u8 {
    (n[0] >> 1) & 0x3F
}

/// ADTS frames in `d`: (header length, frame length) at each.
fn adts_frames(d: &[u8]) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 7 <= d.len() {
        if d[i] != 0xFF || d[i + 1] & 0xF6 != 0xF0 {
            i += 1;
            continue;
        }
        let hl = if d[i + 1] & 1 == 0 { 9 } else { 7 };
        let len = (((d[i + 3] & 3) as usize) << 11) | ((d[i + 4] as usize) << 3) | ((d[i + 5] as usize) >> 5);
        if len < hl || i + len > d.len() {
            break;
        }
        out.push((i, hl, len));
        i += len;
    }
    out
}

const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

/// An LPCM header (4 bytes): (sample rate, channels, bits per sample).
fn lpcm_header(h: &[u8]) -> Option<(u32, u16, u32)> {
    if h.len() < 4 {
        return None;
    }
    // Channel layouts by assignment: mono, stereo, 3/0, 2/1, 3/1, 2/2, 3/2, 3/2+LFE, 3/4, 3/4+LFE.
    const CH: [u16; 12] = [0, 1, 0, 2, 3, 3, 4, 4, 5, 6, 7, 8];
    let ch = *CH.get((h[2] >> 4) as usize)?;
    let rate = match h[2] & 15 {
        1 => 48000,
        4 => 96000,
        5 => 192000,
        _ => return None,
    };
    let bits = match h[3] >> 6 {
        1 => 16,
        2 => 20,
        3 => 24,
        _ => return None,
    };
    (ch > 0).then_some((rate, ch, bits))
}

/// LPCM samples (big-endian, an even number of channels stored) as 16-bit
/// little-endian interleaved samples of the `ch` real channels.
fn lpcm_to_s16(d: &[u8], ch: usize, bits: u32) -> Vec<u8> {
    let bytes = if bits == 16 { 2 } else { 3 };
    let stored = (ch + 1) & !1;
    let frame = stored * bytes;
    let mut out = Vec::with_capacity(d.len() / frame.max(1) * ch * 2);
    for f in d.chunks_exact(frame.max(1)) {
        for c in 0..ch {
            let s = &f[c * bytes..];
            // The top 16 bits (20 / 24-bit samples are cut to 16).
            out.extend_from_slice(&[s[1], s[0]]);
        }
    }
    out
}

impl TsDemuxer {
    pub fn open(path: &Path) -> Result<TsDemuxer> {
        let mut f = std::fs::File::open(path)?;
        let size = f.metadata()?.len();
        let mut head = vec![0u8; (192 * 8).min(size as usize)];
        f.read_exact(&mut head)?;
        // Packet size: sync bytes 188 or 192 apart.
        let psize = if (0..5).all(|k| head.get(k * 188) == Some(&0x47)) {
            188
        } else if (0..5).all(|k| head.get(4 + k * 192) == Some(&0x47)) {
            192
        } else {
            return err("not an MPEG transport stream");
        };
        f.seek(SeekFrom::Start(0))?;
        let mut d = TsDemuxer {
            f: std::io::BufReader::new(f),
            psize,
            info: MediaInfo { path: path.to_path_buf(), container: Container::Ts, file_size: size, duration: 0.0, title: String::new(), streams: Vec::new() },
            es: Vec::new(),
            t0: 0,
            pending: VecDeque::new(),
            eof: false,
            wait_key: false,
        };
        d.read_tables()?;
        d.probe_streams(size)?;
        d.rewind()?;
        Ok(d)
    }

    fn rewind(&mut self) -> Result<()> {
        self.f.seek(SeekFrom::Start(0))?;
        self.pending.clear();
        self.eof = false;
        self.wait_key = false;
        self.forget();
        Ok(())
    }

    /// What was gathered of each stream, dropped.
    fn forget(&mut self) {
        for e in &mut self.es {
            e.buf.clear();
            e.next_t = 0.0;
            e.pictures.restart(0);
        }
    }

    /// The next transport packet (188 bytes, the m2ts prefix dropped).
    fn read_tp(&mut self) -> Option<[u8; 188]> {
        let mut b = [0u8; 192];
        let n = self.psize;
        loop {
            if self.f.read_exact(&mut b[..n]).is_err() {
                return None;
            }
            let p = &b[n - 188..n];
            if p[0] == 0x47 {
                let mut o = [0u8; 188];
                o.copy_from_slice(p);
                return Some(o);
            }
            // Lost sync: step a byte and look again.
            let _ = self.f.seek(SeekFrom::Current(1 - n as i64)); // a failed seek shows up as a read error next
        }
    }

    /// The payload of a transport packet: (pid, payload unit start, payload).
    fn split(p: &[u8; 188]) -> (u16, bool, &[u8]) {
        let pid = (((p[1] & 0x1F) as u16) << 8) | p[2] as u16;
        let pusi = p[1] & 0x40 != 0;
        let afc = (p[3] >> 4) & 3;
        let mut off = 4;
        if afc & 2 != 0 {
            off += 1 + p[4] as usize;
        }
        if afc & 1 == 0 || off >= 188 {
            return (pid, pusi, &[]);
        }
        (pid, pusi, &p[off..])
    }

    /// PAT, then the first program's PMT: its streams.
    fn read_tables(&mut self) -> Result<()> {
        let mut pmt_pid = None;
        // (Program maps that came before the table that says which is the first.)
        let mut early: Vec<(u16, [u8; 188])> = Vec::new();
        for _ in 0..60000 {
            let kept = pmt_pid.and_then(|pid| early.iter().position(|e| e.0 == pid)).map(|i| early.swap_remove(i).1);
            let Some(p) = kept.or_else(|| self.read_tp()) else { break };
            let (pid, pusi, pl) = Self::split(&p);
            if !pusi || pl.is_empty() {
                continue;
            }
            // (A pointer past the packet: damaged, skipped.)
            let Some(sec) = pl.get(1 + pl[0] as usize..) else { continue };
            if pid == 0 && pmt_pid.is_none() && sec.len() >= 12 && sec[0] == 0 {
                let len = ((((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize).min(sec.len() - 3);
                let mut i = 8;
                while i + 8 <= 3 + len {
                    let prog = ((sec[i] as u16) << 8) | sec[i + 1] as u16;
                    if prog != 0 {
                        pmt_pid = Some((((sec[i + 2] & 0x1F) as u16) << 8) | sec[i + 3] as u16);
                        break;
                    }
                    i += 4;
                }
            } else if pmt_pid.is_none() && sec.first() == Some(&2) && early.len() < 64 && early.iter().all(|e| e.0 != pid) {
                early.push((pid, p));
            } else if Some(pid) == pmt_pid && sec.len() >= 12 && sec[0] == 2 {
                let len = ((((sec[1] & 0x0F) as usize) << 8) | sec[2] as usize).min(sec.len() - 3);
                let pil = ((((sec[10] & 0x0F) as usize) << 8) | sec[11] as usize).min(len);
                let mut i = 12 + pil;
                while i + 9 <= 3 + len {
                    let st = sec[i];
                    let epid = (((sec[i + 1] & 0x1F) as u16) << 8) | sec[i + 2] as u16;
                    let il = (((sec[i + 3] & 0x0F) as usize) << 8) | sec[i + 4] as usize;
                    let codec = match st {
                        0x1B => Some(Codec::H264),
                        0x24 => Some(Codec::Hevc),
                        0x01 | 0x02 => Some(Codec::Mpeg2),
                        0x0F => Some(Codec::Aac),
                        0x81 => Some(Codec::Ac3),
                        0x87 => Some(Codec::Eac3),
                        0x80 => Some(Codec::Pcm),
                        0x03 | 0x04 => Some(Codec::Mp3),
                        // Private data (.m2ts audio): told by its first packet.
                        0x06 => Some(Codec::Unknown),
                        _ => None,
                    };
                    if let Some(codec) = codec {
                        self.es.push(Es { pid: epid, codec, buf: Vec::new(), next_t: 0.0, pictures: Pictures::default() });
                    }
                    i += 5 + il;
                }
                break;
            }
        }
        if self.es.is_empty() {
            return err("no H.264 / HEVC / MPEG-2 / AAC / AC-3 / MP2 streams found in the transport stream");
        }
        Ok(())
    }

    /// Each stream's details from its first packets; the first and last time stamps.
    fn probe_streams(&mut self, size: u64) -> Result<()> {
        self.rewind()?;
        let n = self.es.len();
        let mut infos: Vec<StreamInfo> = (0..n)
            .map(|i| {
                let kind = if matches!(self.es[i].codec, Codec::H264 | Codec::Hevc | Codec::Mpeg2) { StreamKind::Video } else { StreamKind::Audio };
                let mut s = StreamInfo::new(i, self.es[i].pid as u64, kind);
                s.codec = self.es[i].codec;
                s.codec_tag = format!("ts:{:#x}", self.es[i].pid);
                s
            })
            .collect();
        let mut first: Option<i64> = None;
        let mut done = vec![false; n];
        let mut video_pts: Vec<i64> = Vec::new();
        // MPEG-2: how many pictures, and how long they are shown.
        let mut shown = (0u32, 0.0);
        // Read the start (up to ~8 MB): until every stream is known and the
        // video has enough time stamps for its frame rate.
        let mut read = 0usize;
        while read < 8 << 20 && (done.iter().any(|d| !d) || video_pts.len() < 30) {
            let Some(pk) = self.next_raw()? else { break };
            read += pk.2.len() + 188;
            let (i, pts, data) = pk;
            if let Some(p) = pts {
                first = Some(first.map_or(p, |f: i64| f.min(p)));
            }
            let s = &mut infos[i];
            // (0x80 is LPCM on Blu-ray, and MPEG-2 video in some American broadcasts.)
            if s.codec == Codec::Pcm && !done[i] && data.starts_with(&[0, 0, 1]) {
                (s.codec, s.kind) = (Codec::Mpeg2, StreamKind::Video);
                self.es[i].codec = s.codec;
            }
            if s.codec == Codec::Unknown && !done[i] {
                // Private data: ADTS (AAC) or an AC-3 sync word, by its bytes.
                s.codec = if !adts_frames(&data).is_empty() {
                    Codec::Aac
                } else if data.starts_with(&[0x0B, 0x77]) {
                    Codec::Ac3
                } else {
                    Codec::Unknown
                };
                self.es[i].codec = s.codec;
                if s.codec == Codec::Unknown {
                    done[i] = true;
                    continue;
                }
            }
            match s.codec {
                Codec::Pcm => {
                    if !done[i] {
                        if let Some((rate, ch, bits)) = lpcm_header(&data) {
                            s.sample_rate = rate;
                            s.channels = ch;
                            s.codec_tag = format!("lpcm:{bits}");
                            done[i] = true;
                        }
                    }
                }
                Codec::H264 => {
                    if let Some(p) = pts {
                        video_pts.push(p);
                    }
                    if !done[i] {
                        let ns = nals(&data);
                        let sps = ns.iter().find(|x| x[0] & 0x1F == 7);
                        let pps = ns.iter().find(|x| x[0] & 0x1F == 8);
                        if let (Some(sps), Some(pps)) = (sps, pps) {
                            s.extradata = avcc(sps, pps);
                            if let Ok(dec) = super::h264::H264Decoder::new(&s.extradata) {
                                if let Some(sp) = dec.active_sps() {
                                    let (cl, cr, ct, cb) = sp.crop;
                                    s.width = (sp.width_mbs * 16 - cl - cr) as u32;
                                    s.height = (sp.height_mbs * 16 - ct - cb) as u32;
                                }
                            }
                            done[i] = true;
                        }
                    }
                }
                Codec::Mpeg2 => {
                    if let Some(p) = pts {
                        video_pts.push(p);
                    }
                    let pictures = &mut self.es[i].pictures;
                    pictures.push(&data, None);
                    while let Some(p) = pictures.next() {
                        shown = (shown.0 + 1, shown.1 + p.dur);
                    }
                    if !done[i] {
                        s.extradata = super::mpeg2::sequence_bytes(&data);
                        if let Some(seq) = super::mpeg2::Sequence::find(&data) {
                            s.fps = seq.fps;
                            done[i] = true;
                        }
                    }
                }
                Codec::Hevc => {
                    if let Some(p) = pts {
                        video_pts.push(p);
                    }
                    if !done[i] {
                        let ns = nals(&data);
                        let find = |t: u8| ns.iter().find(|x| x.len() > 2 && hevc_type(x) == t);
                        if let (Some(vps), Some(sps), Some(pps)) = (find(32), find(33), find(34)) {
                            if let Some(h) = hvcc(vps, sps, pps) {
                                if let Ok(sp) = super::hevc::parse_sps(&super::hevc::rbsp(&sps[2..])) {
                                    s.width = sp.width.saturating_sub(sp.crop[0]).saturating_sub(sp.crop[1]);
                                    s.height = sp.height.saturating_sub(sp.crop[2]).saturating_sub(sp.crop[3]);
                                }
                                s.extradata = h;
                                done[i] = true;
                            }
                        }
                    }
                }
                Codec::Aac => {
                    if !done[i] {
                        if let Some(&(o, _, _)) = adts_frames(&data).first() {
                            let h = &data[o..];
                            let prof = ((h[2] >> 6) & 3) + 1;
                            let sfi = (h[2] >> 2) & 15;
                            let ch = ((h[2] & 1) << 2) | (h[3] >> 6);
                            s.extradata = vec![(prof << 3) | (sfi >> 1), ((sfi & 1) << 7) | (ch << 3)];
                            s.sample_rate = RATES.get(sfi as usize).copied().unwrap_or(48000);
                            s.channels = ch.max(1) as u16;
                            done[i] = true;
                        }
                    }
                }
                Codec::Mp3 => {
                    // MPEG audio: rate, channels and layer from the first frame header.
                    if !done[i] {
                        if let Some(h) = data.windows(4).find(|w| w[0] == 0xFF && w[1] & 0xE0 == 0xE0 && (w[2] >> 2) & 3 != 3 && w[2] >> 4 != 15) {
                            let base = [44100, 48000, 32000][((h[2] >> 2) & 3) as usize];
                            s.sample_rate = match (h[1] >> 3) & 3 {
                                3 => base,
                                2 => base / 2,
                                _ => base / 4,
                            };
                            s.channels = if h[3] >> 6 == 3 { 1 } else { 2 };
                            if (h[1] >> 1) & 3 == 2 {
                                s.codec_tag.push_str(";mp2");
                            }
                            done[i] = true;
                        }
                    }
                }
                _ => {
                    if !done[i] {
                        s.sample_rate = 48000;
                        s.channels = 2;
                        done[i] = true;
                    }
                }
            }
        }
        // Frame rate from the video's time stamps (display order: sorted).
        video_pts.sort();
        self.t0 = super::mpeg_ps::start(first, video_pts.first().copied());
        let steps: Vec<i64> = video_pts.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0).collect();
        if let Some(&d) = steps.iter().min() {
            for s in infos.iter_mut().filter(|s| s.kind == StreamKind::Video && s.codec != Codec::Mpeg2) {
                s.fps = (90000.0 / d as f64 * 1000.0).round() / 1000.0;
            }
        }
        if shown.0 > 24 && shown.1 > 0.0 {
            infos.iter_mut().filter(|s| s.codec == Codec::Mpeg2).for_each(|s| s.fps = super::mp4::snap_fps(shown.0 as f64 / shown.1));
        }
        // The end: the last time stamp in the final ~4 MB.
        let tail = size.saturating_sub(4 << 20);
        let tail = tail - tail % self.psize as u64;
        self.f.seek(SeekFrom::Start(tail))?;
        // (The last picture is shown for as long as the others.)
        let shown: Vec<(u16, i64)> = (0..n).filter(|i| infos[*i].kind == StreamKind::Video && infos[*i].fps > 0.0).map(|i| (self.es[i].pid, (90000.0 / infos[i].fps).round() as i64)).collect();
        let mut last = self.t0;
        while let Some(p) = self.read_tp() {
            let (pid, pusi, pl) = Self::split(&p);
            if pusi {
                if let Some((Some(t), _)) = pes_payload(pl) {
                    last = last.max(t + shown.iter().find(|s| s.0 == pid).map_or(0, |s| s.1));
                }
            }
        }
        self.info.duration = ((last - self.t0).rem_euclid(1 << 33)) as f64 / 90000.0;
        // Streams that turned out to be neither: left out (their packets skipped).
        let keep: Vec<usize> = (0..n).filter(|i| infos[*i].codec != Codec::Unknown).collect();
        self.es = keep.iter().map(|&i| Es { pid: self.es[i].pid, codec: self.es[i].codec, buf: Vec::new(), next_t: 0.0, pictures: if self.es[i].codec == Codec::Mpeg2 { Pictures::new(&infos[i].extradata) } else { Pictures::default() } }).collect();
        let mut infos: Vec<StreamInfo> = keep.into_iter().map(|i| infos[i].clone()).collect();
        for (k, s) in infos.iter_mut().enumerate() {
            s.index = k;
            s.finalize();
        }
        self.info.streams = infos;
        Ok(())
    }

    /// The next whole PES of any stream: (stream, pts, payload).
    fn next_raw(&mut self) -> Result<Option<RawPes>> {
        loop {
            let Some(p) = self.read_tp() else {
                // The end: what is still gathered, stream by stream.
                for (i, e) in self.es.iter_mut().enumerate() {
                    if !e.buf.is_empty() {
                        let buf = std::mem::take(&mut e.buf);
                        if let Some((pts, d)) = pes_payload(&buf) {
                            return Ok(Some((i, pts, d.to_vec())));
                        }
                    }
                }
                return Ok(None);
            };
            let (pid, pusi, pl) = Self::split(&p);
            let Some(i) = self.es.iter().position(|e| e.pid == pid) else { continue };
            let e = &mut self.es[i];
            if pusi && !e.buf.is_empty() {
                let buf = std::mem::replace(&mut e.buf, pl.to_vec());
                if let Some((pts, d)) = pes_payload(&buf) {
                    return Ok(Some((i, pts, d.to_vec())));
                }
                continue;
            }
            if pusi || !e.buf.is_empty() {
                e.buf.extend_from_slice(pl);
            }
        }
    }

    /// Stream `i`'s pictures that are whole, handed on.
    fn pictures(&mut self, i: usize) {
        while let Some(p) = self.es[i].pictures.next() {
            self.pending.push_back(Packet { pos: None, alpha: None, stream: i, pts: p.time, dur: p.dur, key: p.key, data: p.data });
        }
    }

    fn secs(&self, t: i64) -> f64 {
        // (The clock starts over every 26.5 hours; a time shortly before the start is one.)
        let d = (t - self.t0).rem_euclid(1 << 33);
        (if d > (1 << 33) - 90_000 * 60 { d - (1 << 33) } else { d }) as f64 / 90000.0
    }
}

impl Demuxer for TsDemuxer {
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn info_mut(&mut self) -> &mut MediaInfo {
        &mut self.info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            if let Some(p) = self.pending.pop_front() {
                return Ok(Some(p));
            }
            if self.eof {
                return Ok(None);
            }
            let Some((i, pts, data)) = self.next_raw()? else {
                self.eof = true;
                for i in 0..self.es.len() {
                    if self.es[i].codec == Codec::Mpeg2 {
                        self.es[i].pictures.finish();
                        self.pictures(i);
                    }
                }
                continue;
            };
            if self.es[i].codec == Codec::Mpeg2 {
                let t = pts.map(|p| self.secs(p));
                self.es[i].pictures.push(&data, t);
                self.pictures(i);
                continue;
            }
            // A PES without a time stamp follows on from the one before.
            let t = pts.map(|p| self.secs(p)).unwrap_or(self.es[i].next_t);
            let step = match self.info.streams[i].codec {
                Codec::H264 | Codec::Hevc => 1.0 / self.info.streams[i].fps.max(1.0),
                Codec::Aac => adts_frames(&data).len() as f64 * 1024.0 / self.info.streams[i].sample_rate.max(1) as f64,
                _ => 0.0,
            };
            self.es[i].next_t = t + step;
            match self.info.streams[i].codec {
                Codec::H264 => {
                    // Annex B -> 4-byte lengths (access unit delimiters left out).
                    let mut out = Vec::with_capacity(data.len() + 16);
                    let mut key = false;
                    for n in nals(&data) {
                        let ty = n[0] & 0x1F;
                        if ty == 9 {
                            continue;
                        }
                        key |= ty == 5;
                        out.extend_from_slice(&(n.len() as u32).to_be_bytes());
                        out.extend_from_slice(n);
                    }
                    if self.wait_key && key {
                        self.wait_key = false;
                    }
                    if !out.is_empty() && !self.wait_key {
                        self.pending.push_back(Packet { pos: None, alpha: None, stream: i, pts: t, dur: 0.0, key, data: out });
                    }
                }
                Codec::Hevc => {
                    // Annex B -> 4-byte lengths (access unit delimiters left out); key: IRAP pictures (types 16-23).
                    let mut out = Vec::with_capacity(data.len() + 16);
                    let mut key = false;
                    for n in nals(&data) {
                        if n.len() < 2 {
                            continue;
                        }
                        let ty = hevc_type(n);
                        if ty == 35 {
                            continue;
                        }
                        key |= (16..=23).contains(&ty);
                        out.extend_from_slice(&(n.len() as u32).to_be_bytes());
                        out.extend_from_slice(n);
                    }
                    if self.wait_key && key {
                        self.wait_key = false;
                    }
                    if !out.is_empty() && !self.wait_key {
                        self.pending.push_back(Packet { pos: None, alpha: None, stream: i, pts: t, dur: 0.0, key, data: out });
                    }
                }
                Codec::Aac => {
                    let sr = self.info.streams[i].sample_rate.max(1) as f64;
                    for (k, (o, hl, len)) in adts_frames(&data).into_iter().enumerate() {
                        let fd = 1024.0 / sr;
                        self.pending.push_back(Packet { pos: None, alpha: None, stream: i, pts: t + k as f64 * fd, dur: fd, key: true, data: data[o + hl..o + len].to_vec() });
                    }
                }
                Codec::Pcm => {
                    // Header off; 16-bit little-endian samples of the real channels.
                    if let Some((rate, ch, bits)) = lpcm_header(&data) {
                        let pcm = lpcm_to_s16(&data[4..], ch as usize, bits);
                        let dur = (pcm.len() / 2 / ch as usize) as f64 / rate as f64;
                        self.es[i].next_t = t + dur;
                        self.pending.push_back(Packet { pos: None, alpha: None, stream: i, pts: t, dur, key: true, data: pcm });
                    }
                }
                _ => self.pending.push_back(Packet { pos: None, alpha: None, stream: i, pts: t, dur: 0.0, key: true, data }),
            }
        }
    }

    fn seek(&mut self, t: f64) -> Result<()> {
        // A guess by position, stepped back until the first video key frame found is at or before t.
        let size = self.info.file_size.max(1);
        let dur = self.info.duration.max(0.001);
        let video = self.info.streams.iter().position(|s| s.kind == StreamKind::Video);
        let mut back = 1.0;
        self.wait_key = false;
        for _ in 0..10 {
            let frac = ((t - back) / dur).clamp(0.0, 1.0);
            let mut pos = (size as f64 * frac) as u64;
            pos -= pos % self.psize as u64;
            self.f.seek(SeekFrom::Start(pos))?;
            self.pending.clear();
            self.eof = false;
            self.forget();
            if pos == 0 {
                return Ok(());
            }
            let Some(v) = video else { return Ok(()) };
            // Look ahead for a key frame; if it's past t, step further back.
            let start = pos;
            let mut found = None;
            for _ in 0..4000 {
                let Some((i, pts, data)) = self.next_raw()? else { break };
                let codec = self.info.streams[v].codec;
                let key = |n: &&[u8]| if codec == Codec::Hevc { n.len() > 1 && (16..=23).contains(&hevc_type(n)) } else { n[0] & 0x1F == 5 };
                if i == v && if codec == Codec::Mpeg2 { super::mpeg2::Mpeg2Decoder::is_key_frame(&data) } else { nals(&data).iter().any(key) } {
                    found = pts.map(|p| self.secs(p));
                    break;
                }
            }
            match found {
                Some(kt) if kt <= t + 1e-3 => {
                    // Start again from where this run began: the key frame comes in order.
                    self.f.seek(SeekFrom::Start(start))?;
                    self.wait_key = true;
                    self.pending.clear();
                    self.forget();
                    return Ok(());
                }
                _ => back = back * 2.0 + 1.0,
            }
        }
        self.rewind()
    }
}

#[cfg(test)]
mod tests {
    /// LPCM: the header read, samples turned into 16-bit little-endian, the
    /// padding channel of a 3-channel layout left out.
    #[test]
    fn lpcm_samples() {
        // Stereo, 48 kHz, 16-bit: assignment 3, rate 1, bits 1.
        assert_eq!(super::lpcm_header(&[0, 8, 0x31, 0x40]), Some((48000, 2, 16)));
        assert_eq!(super::lpcm_header(&[0, 8, 0x91, 0xC0]), Some((48000, 6, 24)));
        assert_eq!(super::lpcm_to_s16(&[0x12, 0x34, 0xAB, 0xCD], 2, 16), vec![0x34, 0x12, 0xCD, 0xAB]);
        // 3 channels stored as 4, 24-bit: the fourth (padding) is dropped, the low byte cut.
        let d = [1, 2, 3, 4, 5, 6, 7, 8, 9, 0xEE, 0xEE, 0xEE];
        assert_eq!(super::lpcm_to_s16(&d, 3, 24), vec![2, 1, 5, 4, 8, 7]);
    }

    /// Damaged tables (a pointer past the packet, a length of nothing) are
    /// passed over; the file is refused, not a fault.
    #[test]
    fn damaged_tables_are_refused() {
        let dir = std::env::temp_dir().join(format!("tiephoid-ts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (k, head) in [[255u8, 0, 0xB0, 13], [0, 0, 0xB0, 0], [0, 0, 0xBF, 0xFF]].iter().enumerate() {
            let mut packet = [0xFFu8; 188];
            packet[..4].copy_from_slice(&[0x47, 0x40, 0, 0x10]);
            packet[4..8].copy_from_slice(head);
            let p = dir.join(format!("{k}.ts"));
            std::fs::write(&p, packet.repeat(8)).unwrap();
            assert!(crate::media::open(&p).is_err(), "{k}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A .m2ts with LPCM sound: TIEPHOID_LPCM_FILE=<file> and TIEPHOID_LPCM_REF=<the same
    /// stream as raw s16le from the reference decoder>: our samples match it.
    #[test]
    fn lpcm_file_matches_the_reference() {
        let (Ok(f), Ok(r)) = (std::env::var("TIEPHOID_LPCM_FILE"), std::env::var("TIEPHOID_LPCM_REF")) else { return };
        let mut d = crate::media::open(std::path::Path::new(&f)).unwrap();
        let a = d.info().streams.iter().find(|s| s.codec == crate::media::Codec::Pcm).expect("LPCM stream").index;
        let mut ours = Vec::new();
        while let Some(p) = d.next_packet().unwrap() {
            if p.stream == a {
                ours.extend(p.data);
            }
        }
        let want = std::fs::read(r).unwrap();
        let n = ours.len().min(want.len()) / 2;
        assert!(n > 1000 && ours.len().abs_diff(want.len()) < 64, "{} vs {} bytes", ours.len(), want.len());
        let s = |b: &[u8], i: usize| i16::from_le_bytes([b[i * 2], b[i * 2 + 1]]) as i32;
        let worst = (0..n).map(|i| (s(&ours, i) - s(&want, i)).abs()).max().unwrap_or(0);
        assert!(worst <= 1, "worst sample difference {worst}");
    }

    /// A camcorder-style file: TIEPHOID_TS_FILE=<.ts or .m2ts> cargo test --release
    /// ts_file -- --nocapture (made with ffmpeg as a test oracle).
    #[test]
    fn ts_file() {
        let Ok(f) = std::env::var("TIEPHOID_TS_FILE") else { return };
        let path = std::path::Path::new(&f);
        let info = crate::media::probe(path).expect("probe");
        println!("{:?} {:.2} s", info.container, info.duration);
        for s in &info.streams {
            println!("  {} {:?} {} {}x{} {:.2} fps {} Hz {} ch", s.index, s.codec, s.detail, s.width, s.height, s.fps, s.sample_rate, s.channels);
        }
        let v = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video).expect("video");
        let idx = crate::media::video::build_key_index(path, v.index).expect("key index");
        assert!(!idx.times.is_empty(), "key frames found");
        let fr = crate::media::video::decode_key(&idx, 0).expect("a key frame decodes");
        assert_eq!((fr.frame.width, fr.frame.height), (v.width as usize, v.height as usize));
        // Seeking lands at or before the time asked for.
        let mut d = crate::media::open(path).unwrap();
        d.seek(info.duration / 2.0).unwrap();
        let first = std::iter::from_fn(|| d.next_packet().ok().flatten()).find(|p| p.stream == v.index && p.key).expect("a key after seeking");
        assert!(first.pts <= info.duration / 2.0 + 0.05, "{} vs {}", first.pts, info.duration / 2.0);
    }
}
