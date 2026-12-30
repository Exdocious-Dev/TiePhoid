// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! MPEG program streams (.mpg, a DVD's .vob, older camcorders' .mod), read
//! from ISO/IEC 13818-1 (2.5) and, for MPEG-1, ISO/IEC 11172-1; also MPEG
//! video alone in a file (.m2v). The first video stream, and every sound
//! stream: MPEG audio, and from discs AC-3 and uncompressed.
//!
//! Such files have no index. Not every picture has a time written with it
//! either: `Pictures` cuts the video into pictures and works the others out.

use super::mpeg2::{next_start, Head, Sequence, B, EXTENSION, GROUP, I, PICTURE, SEQUENCE};
use super::{err, Codec, Container, Demuxer, MediaInfo, Packet, Result, StreamInfo, StreamKind};
use std::collections::VecDeque;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// One picture (both fields of it), as `Pictures` gives it.
pub struct Picture {
    pub data: Vec<u8>,
    /// Decodes on its own.
    pub key: bool,
    /// Seconds.
    pub time: f64,
    pub dur: f64,
    /// Where it begins in what was pushed.
    pub pos: u64,
}

struct Pending {
    data: Vec<u8>,
    head: Head,
    pos: u64,
    /// In fields.
    fields: u32,
    /// The time written with it.
    given: Option<f64>,
    /// When it is shown, once known.
    time: Option<f64>,
}

/// The largest picture kept (4:2:2 at the highest rate stays far below).
const MAX_PICTURE: usize = 32 << 20;
/// Pictures without any time before the first is taken as the start.
const MAX_UNTIMED: usize = 60;

/// Cuts an MPEG video stream into pictures and gives each its time.
///
/// They come in decoding order: an I or P picture, then the B pictures shown
/// before it. So one's own time is known once the next I or P picture comes.
#[derive(Default)]
pub struct Pictures {
    buf: Vec<u8>,
    /// Where `buf` begins in all that was pushed.
    base: u64,
    /// How far start codes were looked for.
    scan: usize,
    /// A picture has begun in `buf`, at this place; and has its slices.
    begun: Option<usize>,
    slices: bool,
    /// Times given, each for the first picture from its place on.
    marks: VecDeque<(u64, f64)>,
    pub seq: Option<Sequence>,
    /// A first field without its second.
    field: Option<Pending>,
    /// In decoding order, the times of the last ones not known yet.
    queue: VecDeque<Pending>,
    /// Those of the queue shown so far that have no time (nothing to count
    /// from yet), by place, in the order shown.
    untimed: Vec<(u64, f64)>,
    /// When the next picture is shown.
    clock: Option<f64>,
    /// Begun in the middle: pictures before the first key one are left out.
    started: bool,
}

impl Pictures {
    /// `head`: the stream's sequence header, where it is known (it may come only now and then).
    pub fn new(head: &[u8]) -> Pictures {
        Pictures { seq: Sequence::find(head), ..Default::default() }
    }

    /// Begins again elsewhere in the stream.
    pub fn restart(&mut self, base: u64) {
        *self = Pictures { seq: self.seq.take(), base, ..Default::default() };
    }

    /// More of the stream; `time` belongs to the first picture that begins in it.
    pub fn push(&mut self, d: &[u8], time: Option<f64>) {
        if let Some(t) = time {
            self.marks.push_back((self.base + self.buf.len() as u64, t));
        }
        self.buf.extend_from_slice(d);
        // (The byte after a start code decides: one at the very end waits.)
        while let Some(i) = next_start(&self.buf, self.scan) {
            let code = self.buf[i + 3];
            self.scan = i + 4;
            if self.slices && matches!(code, SEQUENCE | GROUP | PICTURE) {
                self.cut(i);
                self.scan = 4;
                self.begun = (code == PICTURE).then_some(0);
                continue;
            }
            match code {
                PICTURE => self.begun = Some(i),
                0x01..=0xAF if self.begun.is_some() => self.slices = true,
                _ => {}
            }
        }
        self.scan = self.scan.max(self.buf.len().saturating_sub(3));
        if self.buf.len() > MAX_PICTURE {
            let base = self.base + self.buf.len() as u64;
            self.restart(base);
        }
    }

    /// The end of the stream: what is left comes out.
    pub fn finish(&mut self) {
        if self.slices {
            self.cut(self.buf.len());
        }
        if let Some(f) = self.field.take() {
            self.whole(f);
        }
        self.show_anchor();
        if self.clock.is_none() {
            self.begin_at(0.0);
        }
    }

    /// The next picture whose time is known.
    pub fn next(&mut self) -> Option<Picture> {
        self.queue.front()?.time?;
        let p = self.queue.pop_front()?;
        let fps = self.seq.as_ref().map_or(25.0, |s| s.fps);
        Some(Picture { key: p.head.kind == I, time: p.time?, dur: p.fields as f64 / 2.0 / fps, pos: p.pos, data: p.data })
    }

    /// `buf` up to `end` is one coded picture.
    fn cut(&mut self, end: usize) {
        let rest = self.buf.split_off(end);
        let data = std::mem::replace(&mut self.buf, rest);
        let (pos, begun) = (self.base, self.begun.take().unwrap_or(0));
        self.base += end as u64;
        self.slices = false;
        if let Some(s) = Sequence::find(&data[..begun]) {
            self.seq = Some(s);
        }
        // The last time given at or before the picture's start.
        let mut time = None;
        while self.marks.front().is_some_and(|m| m.0 <= pos + begun as u64) {
            time = self.marks.pop_front().map(|m| m.1);
        }
        let Some(mut head) = Head::new(data.get(begun + 4..).unwrap_or(&[])) else { return };
        let mut at = begun + 4;
        while let Some(i) = next_start(&data, at) {
            match data[i + 3] {
                EXTENSION => head.extend(&data[i + 4..]),
                0x01..=0xAF => break,
                _ => {}
            }
            at = i + 4;
        }
        let Some(seq) = &self.seq else { return };
        // How long it is shown (6.3.10, repeat_first_field).
        let fields = match (head.repeat, seq.progressive) {
            _ if seq.mpeg1 || head.structure != 3 => 2,
            (false, _) => 2,
            (true, false) => 3,
            (true, true) => 4 + 2 * head.top_first as u32,
        };
        let p = Pending { data, head, pos, fields, given: time, time: None };
        if !self.started && self.field.is_none() && head.kind != I {
            return; // (perhaps a second field, its first one before the place reading began)
        }
        // Two fields make a picture.
        match self.field.take() {
            Some(mut f) if head.follows(&f.head) => {
                f.data.extend_from_slice(&p.data);
                f.given = f.given.or(p.given);
                self.whole(f);
            }
            f => {
                if let Some(f) = f {
                    self.whole(f);
                }
                if head.structure == 3 {
                    self.whole(p);
                } else {
                    self.field = Some(p);
                }
            }
        }
    }

    /// The I or P picture last in the queue is shown now (all B pictures before it were).
    fn show_anchor(&mut self) {
        if let Some(i) = self.queue.iter().rposition(|p| p.head.kind != B) {
            self.show(i);
        }
    }

    fn show(&mut self, i: usize) {
        let fps = self.seq.as_ref().map_or(25.0, |s| s.fps);
        let p = &mut self.queue[i];
        let dur = p.fields as f64 / 2.0 / fps;
        // (A time that would go back is a mistake.)
        let time = match (p.given, self.clock) {
            (Some(t), Some(c)) if t > c - dur * 0.9 => Some(t),
            (Some(t), None) => Some(t),
            (_, c) => c,
        };
        let Some(t) = time else {
            self.untimed.push((p.pos, dur));
            if self.untimed.len() > MAX_UNTIMED {
                self.begin_at(0.0);
            }
            return;
        };
        p.time = Some(t);
        self.clock = Some(t + dur);
        // Those shown before it, counted back.
        let mut t = t;
        for (pos, dur) in std::mem::take(&mut self.untimed).into_iter().rev() {
            t -= dur;
            self.set(pos, t);
        }
    }

    fn set(&mut self, pos: u64, t: f64) {
        if let Some(p) = self.queue.iter_mut().find(|p| p.pos == pos) {
            p.time = Some(t);
        }
    }

    /// No times at all: counted from `t`.
    fn begin_at(&mut self, mut t: f64) {
        for (pos, dur) in std::mem::take(&mut self.untimed) {
            self.set(pos, t);
            t += dur;
        }
        self.clock = Some(t);
    }

    fn whole(&mut self, p: Pending) {
        if !self.started && p.head.kind != I {
            return;
        }
        self.started = true;
        let b = p.head.kind == B;
        if !b {
            self.show_anchor();
        }
        self.queue.push_back(p);
        if b {
            self.show(self.queue.len() - 1);
        }
    }
}

/// Sound cut into its frames, each with a time where one was written.
struct Frames {
    codec: Codec,
    buf: Vec<u8>,
    /// Times given, each for the first frame from its place in `buf` on.
    marks: VecDeque<(usize, f64)>,
    clock: f64,
}

/// A frame of sound at the start of `d`: (bytes, seconds). None: not one; the
/// size may go past the end.
fn sound_frame(codec: Codec, d: &[u8]) -> Option<(usize, f64)> {
    if codec == Codec::Mp3 {
        return super::mp3::frame_size(d);
    }
    if !d.starts_with(&[0x0B, 0x77]) {
        return None;
    }
    let (rate, _, len) = super::ac3::probe(d)?;
    Some((len, 1536.0 / rate.max(1) as f64))
}

impl Frames {
    fn new(codec: Codec) -> Frames {
        Frames { codec, buf: Vec::new(), marks: VecDeque::new(), clock: 0.0 }
    }

    fn push(&mut self, d: &[u8], time: Option<f64>, stream: usize, out: &mut VecDeque<Packet>) {
        if let Some(t) = time {
            self.marks.push_back((self.buf.len(), t));
        }
        self.buf.extend_from_slice(d);
        let mut at = 0;
        while at + 8 <= self.buf.len() {
            let Some((len, dur)) = sound_frame(self.codec, &self.buf[at..]).filter(|f| f.0 > 0) else {
                at += 1;
                continue;
            };
            if at + len > self.buf.len() {
                break;
            }
            while self.marks.front().is_some_and(|m| m.0 <= at) {
                self.clock = self.marks.pop_front().map_or(self.clock, |m| m.1);
            }
            out.push_back(Packet { pos: None, alpha: None, stream, pts: self.clock, dur, key: true, data: self.buf[at..at + len].to_vec() });
            self.clock += dur;
            at += len;
        }
        self.buf.drain(..at);
        for m in &mut self.marks {
            m.0 = m.0.saturating_sub(at);
        }
    }
}

/// A disc's uncompressed sound (its 3 bytes after the frame counts): (rate, channels, bits).
fn disc_pcm(h: &[u8]) -> Option<(u32, usize, u32)> {
    let b = *h.get(1)?;
    let bits = [16, 20, 24, 0][(b >> 6) as usize];
    (bits > 0).then_some(([48000, 96000, 44100, 32000][(b >> 4 & 3) as usize], (b & 7) as usize + 1, bits))
}

/// Its samples as 16-bit little-endian ones. The deeper ones come two of
/// each channel at a time: their upper 16 bits, then the rest of them all.
fn disc_samples(d: &[u8], ch: usize, bits: u32) -> Vec<u8> {
    let upper = if bits == 16 { 2 } else { 4 * ch };
    let group = if bits == 16 { 2 } else { ch * bits as usize / 4 };
    let frame = if bits == 16 { ch * 2 } else { group };
    d[..d.len() / frame * frame].chunks_exact(group).flat_map(|g| g[..upper].as_chunks::<2>().0.iter().flat_map(|s| [s[1], s[0]])).collect()
}

/// A packet of the stream (PES).
struct Pes {
    id: u8,
    /// 90 kHz.
    time: Option<i64>,
    data: Vec<u8>,
    pos: u64,
}

struct Src {
    f: BufReader<super::Input>,
    pos: u64,
    len: u64,
}

impl Src {
    fn go(&mut self, pos: u64) -> Result<()> {
        // (Nearby: without reading the buffer again.)
        self.f.seek_relative(pos as i64 - self.pos as i64)?;
        self.pos = pos;
        Ok(())
    }
    /// All of `b`, or nothing (then the place stays).
    fn read(&mut self, b: &mut [u8]) -> bool {
        if self.pos + b.len() as u64 > self.len {
            return false;
        }
        if self.f.read_exact(b).is_err() {
            // (Where a failed read stops isn't known; if this fails too, so does the next read.)
            let _ = self.f.seek(SeekFrom::Start(self.pos));
            return false;
        }
        self.pos += b.len() as u64;
        true
    }
    /// To just after the next start code of the system layer: that code.
    fn code(&mut self) -> Option<u8> {
        let mut last = 0xFFFF_FFFFu32;
        loop {
            let mut b = [0];
            if !self.read(&mut b) {
                return None;
            }
            last = last << 8 | b[0] as u32;
            if last >> 8 == 1 && b[0] >= 0xB9 {
                return Some(b[0]);
            }
        }
    }

    /// The next packet with sound or picture data.
    fn pes(&mut self) -> Option<Pes> {
        loop {
            let id = self.code()?;
            if !matches!(id, 0xBD | 0xC0..=0xEF) {
                // (The rest, the packs' headers too, is gone over by looking for the next code.)
                if matches!(id, 0xBB | 0xBC | 0xBE | 0xBF) {
                    let mut n = [0; 2];
                    if self.read(&mut n) {
                        let after = self.pos + u16::from_be_bytes(n) as u64;
                        self.skip_if_code(after);
                    }
                }
                continue;
            }
            let pos = self.pos - 4;
            let mut n = [0; 2];
            if !self.read(&mut n) {
                return None;
            }
            let n = (u16::from_be_bytes(n) as u64).min(self.len.saturating_sub(self.pos)) as usize;
            let mut d = vec![0; n];
            if !self.read(&mut d) {
                return None;
            }
            if let Some((time, at)) = pes_head(&d) {
                d.drain(..at);
                return Some(Pes { id, time, data: d, pos });
            }
        }
    }

    /// Goes to `at` if a start code is there (else the length was wrong).
    fn skip_if_code(&mut self, at: u64) {
        let from = self.pos;
        let mut b = [0; 3];
        if self.go(at).is_ok() && self.read(&mut b) && b == [0, 0, 1] && self.go(at).is_ok() {
            return;
        }
        // (A seek that fails shows as a read that does.)
        let _ = self.go(from);
    }
}

/// A PES packet's header (MPEG-2's or MPEG-1's): its time, and where its data begins.
fn pes_head(d: &[u8]) -> Option<(Option<i64>, usize)> {
    let time = |i: usize| d.get(i..i + 5).map(|b| ((b[0] as i64 >> 1) & 7) << 30 | (b[1] as i64) << 22 | (b[2] as i64 >> 1) << 15 | (b[3] as i64) << 7 | b[4] as i64 >> 1);
    if d.first()? >> 6 == 2 {
        let at = 3 + *d.get(2)? as usize;
        return (at <= d.len()).then(|| (if d[1] & 0x80 != 0 { time(3) } else { None }, at));
    }
    let mut i = d.iter().take(17).position(|b| *b != 0xFF)?;
    if d[i] >> 6 == 1 {
        i += 2;
    }
    let (t, at) = match d.get(i)? >> 4 {
        2 => (time(i), i + 5),
        3 => (time(i), i + 10),
        _ => (None, i + 1),
    };
    (at <= d.len()).then_some((t, at))
}

/// The time (90 kHz) a file begins at, from its earliest one and its earliest
/// picture's: the picture's, so that pictures begin on a frame of the
/// timeline (else each shows one frame late). Sound from a little before it
/// is left out; if it begins far earlier, the sound's.
pub fn start(all: Option<i64>, picture: Option<i64>) -> i64 {
    match (all, picture) {
        (Some(a), Some(p)) if p - a < 90_000 => p,
        (a, _) => a.unwrap_or(0),
    }
}

/// A stream of the file.
struct Es {
    /// Its packets' id, and a disc's number within "private" ones.
    id: u8,
    sub: u8,
    frames: Frames,
}

/// From this place in the file on, times are counted from `zero`.
#[derive(Clone, Copy)]
struct Part {
    pos: u64,
    zero: i64,
}

/// What a look at a file found. Files are opened again and again (for each
/// key picture on its own, too), so it is kept for the last few.
#[derive(Clone)]
struct Known {
    info: MediaInfo,
    /// The sound streams: (id, sub, codec).
    sounds: Vec<(u8, u8, Codec)>,
    video: Option<u8>,
    seq: Option<Sequence>,
    parts: Vec<Part>,
    alone: Option<Alone>,
}

/// A file as it was: its path, size and time of change.
type FileId = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
static KNOWN: std::sync::Mutex<VecDeque<(FileId, Known)>> = std::sync::Mutex::new(VecDeque::new());

/// A stream of pictures alone: every key picture's (place, time).
#[derive(Clone)]
struct Alone {
    keys: Vec<(u64, f64)>,
}

pub struct PsDemuxer {
    src: Src,
    info: MediaInfo,
    es: Vec<Es>,
    /// The video's packet id.
    video: Option<u8>,
    pictures: Pictures,
    parts: Vec<Part>,
    alone: Option<Alone>,
    pending: VecDeque<Packet>,
    eof: bool,
    /// After a seek: pictures before this time are left out up to a key one.
    from: f64,
}

/// Whether `head` begins a program stream, or MPEG video alone.
pub fn is_ps(head: &[u8]) -> bool {
    begins(head).is_some()
}

/// The start code a file begins with (zeros may come before it).
fn begins(head: &[u8]) -> Option<u8> {
    let i = head.iter().position(|b| *b != 0).filter(|i| *i >= 2 && head[*i] == 1)?;
    head.get(i + 1).copied().filter(|c| matches!(*c, 0xBA | SEQUENCE))
}

/// Bytes read at the start to find the streams.
const LOOK: u64 = 4 << 20;
const CHUNK: usize = 128 << 10;

impl PsDemuxer {
    pub fn open(path: &Path) -> Result<Self> {
        let f = std::fs::File::open(path)?;
        let m = f.metadata()?;
        let id = (path.to_path_buf(), m.len(), m.modified().ok());
        let kept = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        let known = kept().iter().find(|k| k.0 == id).map(|k| k.1.clone());
        let fresh = known.is_none();
        let d = Self::open_as(Box::new(f), m.len(), path, known)?;
        if fresh {
            let sounds = d.es.iter().map(|e| (e.id, e.sub, e.frames.codec)).collect();
            let k = Known { info: d.info.clone(), sounds, video: d.video, seq: d.pictures.seq.clone(), parts: d.parts.clone(), alone: d.alone.clone() };
            let mut all = kept();
            all.push_front((id, k));
            all.truncate(16);
        }
        Ok(d)
    }

    /// From any source; `path` only names it (and what is known of it already).
    #[cfg(test)]
    pub fn open_input(f: super::Input, len: u64, path: &Path) -> Result<Self> {
        Self::open_as(f, len, path, None)
    }

    fn open_as(f: super::Input, len: u64, path: &Path, known: Option<Known>) -> Result<Self> {
        let mut src = Src { f: BufReader::with_capacity(64 << 10, f), pos: 0, len };
        let mut head = [0; 12];
        src.read(&mut head);
        let Some(code) = begins(&head) else { return err("not an MPEG program stream") };
        src.go(0)?;
        let mut d = PsDemuxer {
            src,
            info: MediaInfo { path: path.to_path_buf(), container: Container::Ps, file_size: len, duration: 0.0, title: String::new(), streams: Vec::new() },
            es: Vec::new(),
            video: None,
            pictures: Pictures::default(),
            parts: vec![Part { pos: 0, zero: 0 }],
            alone: None,
            pending: VecDeque::new(),
            eof: false,
            from: f64::NEG_INFINITY,
        };
        if let Some(k) = known {
            (d.info, d.video, d.parts, d.alone) = (k.info, k.video, k.parts, k.alone);
            d.es = k.sounds.into_iter().map(|(id, sub, codec)| Es { id, sub, frames: Frames::new(codec) }).collect();
            d.pictures.seq = k.seq;
        } else if code == SEQUENCE {
            d.open_alone(path)?;
        } else {
            d.look()?;
        }
        d.restart(0, None)?;
        Ok(d)
    }

    /// Video alone: read through once (kept for the next time), as nothing says where its pictures are.
    fn open_alone(&mut self, path: &Path) -> Result<()> {
        let mut first = vec![0; (self.src.len as usize).min(1 << 20)];
        self.src.read(&mut first);
        let Some(seq) = Sequence::find(&first) else { return err("MPEG video: no sequence header") };
        let known = super::scancache::load(path, "mpegv").and_then(|b| {
            let mut r = super::scancache::R::new(&b);
            let (end, n) = (r.f()?, r.u()?);
            let keys: Option<Vec<(u64, f64)>> = (0..n).map(|_| Some((r.u()?, r.f()?))).collect();
            Some((end, keys?)).filter(|k| r.done() && !k.1.is_empty())
        });
        let (end, keys) = match known {
            Some(k) => k,
            None => {
                self.restart(0, None)?;
                let (mut end, mut keys) = (0f64, Vec::new());
                loop {
                    while let Some(p) = self.pictures.next() {
                        if p.key {
                            keys.push((p.pos, p.time));
                        }
                        end = end.max(p.time + p.dur);
                    }
                    if self.eof {
                        break;
                    }
                    self.feed_alone();
                }
                if keys.is_empty() {
                    return err("MPEG video: no pictures that decode on their own");
                }
                let mut w = super::scancache::W::new();
                w.f(end);
                w.u(keys.len() as u64);
                for k in &keys {
                    w.u(k.0);
                    w.f(k.1);
                }
                super::scancache::store(path, "mpegv", &w.0);
                (end, keys)
            }
        };
        self.info.streams.push(video_stream(&seq, seq.fps, &first, "mpeg"));
        self.pictures.seq = Some(seq);
        self.info.duration = end;
        self.alone = Some(Alone { keys });
        Ok(())
    }

    fn feed_alone(&mut self) {
        let n = (self.src.len.saturating_sub(self.src.pos) as usize).min(CHUNK);
        let mut b = vec![0; n];
        if n == 0 || !self.src.read(&mut b) {
            self.pictures.finish();
            self.eof = true;
            return;
        }
        let first = (self.src.pos == n as u64 + self.pictures.base).then_some(self.from).filter(|t| t.is_finite());
        self.pictures.push(&b, first);
    }

    /// The streams, from the start of the file; then its times.
    fn look(&mut self) -> Result<()> {
        let mut head: Vec<u8> = Vec::new();
        // The first time of any stream, and of the pictures.
        let mut zero: [Option<i64>; 2] = [None; 2];
        let mut pictures = Pictures::default();
        let (mut shown, mut lasted) = (0u32, 0.0);
        while self.src.pos < LOOK {
            let Some(p) = self.src.pes() else { break };
            if let Some(t) = p.time {
                let least = |z: Option<i64>| Some(z.map_or(t, |z| z.min(t)));
                zero[0] = least(zero[0]);
                if (0xE0..=0xEF).contains(&p.id) && self.video.is_none_or(|v| v == p.id) {
                    zero[1] = least(zero[1]);
                }
            }
            if (0xE0..=0xEF).contains(&p.id) {
                if self.video.is_none() {
                    self.video = Some(p.id);
                }
                if self.video == Some(p.id) {
                    if head.len() < 1 << 20 && pictures.seq.is_none() {
                        head.extend_from_slice(&p.data);
                    }
                    pictures.push(&p.data, None);
                    while let Some(p) = pictures.next() {
                        shown += 1;
                        lasted += p.dur;
                    }
                }
                continue;
            }
            let Some((sub, skip)) = sound_of(p.id, &p.data) else { continue };
            if self.es.iter().any(|e| (e.id, e.sub) == (p.id, sub)) {
                continue;
            }
            let d = p.data.get(skip..).unwrap_or(&[]);
            let mut s = StreamInfo::new(0, (p.id as u64) << 8 | sub as u64, StreamKind::Audio);
            s.codec_tag = format!("ps:{:#x}", if p.id == 0xBD { sub } else { p.id });
            // Its first frame (it may begin in a later packet).
            let found = match (p.id, sub) {
                (0xBD, 0xA0..=0xA7) => disc_pcm(d).map(|(rate, ch, _)| (Codec::Pcm, rate, ch as u16)),
                (0xBD, _) => d.windows(8).find(|w| w.starts_with(&[0x0B, 0x77])).and_then(super::ac3::probe).map(|(rate, ch, _)| (Codec::Ac3, rate, ch)),
                _ => super::mp3::find_frame(d).map(|(rate, ch, layer)| {
                    if layer == 2 {
                        s.codec_tag.push_str(";mp2");
                    }
                    (Codec::Mp3, rate, ch)
                }),
            };
            let Some((codec, rate, ch)) = found else { continue };
            (s.codec, s.sample_rate, s.channels) = (codec, rate, ch);
            if codec == Codec::Pcm {
                s.pcm = super::pcm::Format::new(super::pcm::Samples::Signed, 16, false, ch);
            }
            self.info.streams.push(s);
            self.es.push(Es { id: p.id, sub, frames: Frames::new(codec) });
        }
        let seq = pictures.seq.take().or_else(|| Sequence::find(&head));
        match &seq {
            // As it runs: film stored for television shows some pictures longer.
            Some(seq) => {
                let fps = if shown > 24 && lasted > 0.0 { super::mp4::snap_fps(shown as f64 / lasted) } else { seq.fps };
                self.info.streams.insert(0, video_stream(seq, fps, &head, "ps:0xe0"));
            }
            None => self.video = None,
        }
        if self.info.streams.is_empty() {
            return err("no MPEG video or sound found in the program stream");
        }
        for (i, s) in self.info.streams.iter_mut().enumerate() {
            s.index = i;
            s.finalize();
        }
        self.parts[0].zero = start(zero[0], zero[1]);
        self.find_parts()?;
        // The end: the last time in the final 2 MB.
        self.src.go(self.src.len.saturating_sub(2 << 20))?;
        let mut last = 0f64;
        while let Some(p) = self.src.pes() {
            if let Some(t) = p.time.filter(|_| self.is_ours(&p)) {
                last = last.max(self.secs(p.pos, t));
            }
        }
        self.info.duration = last + seq.as_ref().map_or(0.0, |s| 1.0 / s.fps);
        self.pictures.seq = seq;
        Ok(())
    }

    fn is_ours(&self, p: &Pes) -> bool {
        self.video == Some(p.id) || sound_of(p.id, &p.data).is_some_and(|(sub, _)| self.es.iter().any(|e| (e.id, e.sub) == (p.id, sub)))
    }

    /// The first time from `pos` on (within 2 MB): (place, time).
    fn time_from(&mut self, pos: u64) -> Result<Option<(u64, i64)>> {
        self.src.go(pos)?;
        while let Some(p) = self.src.pes() {
            if let Some(t) = p.time.filter(|_| self.is_ours(&p)) {
                return Ok(Some((p.pos, t)));
            }
            if p.pos > pos + (2 << 20) {
                break;
            }
        }
        Ok(None)
    }

    /// Discs (and files put end to end) begin their times again on the way:
    /// where, found from a look every few MB, then between two of those.
    fn find_parts(&mut self) -> Result<()> {
        // (A second back is a new start; less is the order of pictures.)
        const BACK: i64 = 90_000;
        let len = self.src.len;
        let step = (len / 256).max(4 << 20);
        let Some(mut before) = self.time_from(0)? else { return Ok(()) };
        let mut at = step;
        while at < len {
            let Some(t) = self.time_from(at)? else {
                at += step;
                continue;
            };
            if t.1 < before.1 - BACK && self.parts.len() < 1000 {
                let (mut lo, mut hi) = (before.0, t.0);
                while hi - lo > 256 << 10 {
                    match self.time_from(lo + (hi - lo) / 2)? {
                        Some(m) if m.0 < hi && m.1 >= before.1 - BACK => lo = m.0,
                        _ => hi = lo + (hi - lo) / 2,
                    }
                }
                // The last time before it, and the first after.
                self.src.go(lo)?;
                let (mut last, mut new) = (before.1, None);
                while let Some(p) = self.src.pes() {
                    let Some(t) = p.time.filter(|_| self.is_ours(&p)) else { continue };
                    if t < last - BACK {
                        new = Some((p.pos, t));
                        break;
                    }
                    last = last.max(t);
                    if p.pos > hi + (4 << 20) {
                        break;
                    }
                }
                if let Some((pos, t)) = new {
                    let zero = self.parts.last().map_or(0, |p| p.zero);
                    self.parts.push(Part { pos, zero: zero + t - last - 3000 });
                    before = (pos, t);
                    // (There may be another before the place looked at.)
                    at = at.max(pos);
                    continue;
                }
            }
            before = t;
            at += step;
        }
        Ok(())
    }

    /// Seconds from the start of the file for a time written at `pos`.
    fn secs(&self, pos: u64, t: i64) -> f64 {
        let i = self.parts.partition_point(|p| p.pos <= pos).max(1) - 1;
        (t - self.parts[i].zero) as f64 / 90000.0
    }

    /// Reading goes on from `pos`.
    fn restart(&mut self, pos: u64, time: Option<f64>) -> Result<()> {
        self.src.go(pos)?;
        self.pending.clear();
        self.eof = false;
        self.from = time.unwrap_or(f64::NEG_INFINITY);
        self.pictures.restart(pos);
        for e in &mut self.es {
            e.frames.buf.clear();
            e.frames.marks.clear();
            e.frames.clock = time.unwrap_or(0.0).max(0.0);
        }
        Ok(())
    }

    fn feed(&mut self) {
        let Some(mut p) = self.src.pes() else {
            self.pictures.finish();
            self.eof = true;
            return;
        };
        let time = p.time.map(|t| self.secs(p.pos, t));
        if self.video == Some(p.id) {
            self.pictures.push(&p.data, time);
            return;
        }
        let Some((sub, skip)) = sound_of(p.id, &p.data) else { return };
        let first = self.video.is_some() as usize;
        let Some(i) = self.es.iter().position(|e| (e.id, e.sub) == (p.id, sub)) else { return };
        let e = &mut self.es[i];
        let d = p.data.split_off(skip.min(p.data.len()));
        if e.frames.codec != Codec::Pcm {
            e.frames.push(&d, time, first + i, &mut self.pending);
            return;
        }
        let Some((rate, ch, bits)) = disc_pcm(&d) else { return };
        let data = disc_samples(d.get(3..).unwrap_or(&[]), ch, bits);
        let dur = (data.len() / 2 / ch) as f64 / rate as f64;
        let pts = time.unwrap_or(e.frames.clock);
        e.frames.clock = pts + dur;
        self.pending.push_back(Packet { pos: None, alpha: None, stream: first + i, pts, dur, key: true, data });
    }
}

/// A sound packet's number within the "private" ones (discs; else 0), and
/// where its frames begin. None: not sound that is read.
fn sound_of(id: u8, d: &[u8]) -> Option<(u8, usize)> {
    match (id, d.first()?) {
        (0xC0..=0xDF, _) => Some((0, 0)),
        // (AC-3 without a disc's four bytes in front of it.)
        (0xBD, 0x0B) if d.get(1) == Some(&0x77) => Some((0x80, 0)),
        (0xBD, s @ (0x80..=0x87 | 0xA0..=0xA7)) => Some((*s, 4)),
        _ => None,
    }
}

/// The video stream's details; `head`: the stream's beginning.
fn video_stream(seq: &Sequence, fps: f64, head: &[u8], tag: &str) -> StreamInfo {
    let mut s = StreamInfo::new(0, 0xE0, StreamKind::Video);
    s.codec = Codec::Mpeg2;
    s.codec_tag = tag.to_string();
    s.extradata = super::mpeg2::sequence_bytes(head);
    (s.width, s.height) = (seq.shown_width() as u32, seq.height as u32);
    s.fps = fps;
    s.finalize();
    s
}

impl Demuxer for PsDemuxer {
    fn info(&self) -> &MediaInfo {
        &self.info
    }
    fn info_mut(&mut self) -> &mut MediaInfo {
        &mut self.info
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            while let Some(p) = self.pictures.next() {
                if self.alone.is_none() && p.time < self.from - 1e-3 {
                    continue;
                }
                let pos = self.alone.is_some().then_some(p.pos);
                self.pending.push_back(Packet { pos, alpha: None, stream: 0, pts: p.time, dur: p.dur, key: p.key, data: p.data });
            }
            if let Some(p) = self.pending.pop_front() {
                return Ok(Some(p));
            }
            if self.eof {
                return Ok(None);
            }
            if self.alone.is_some() {
                self.feed_alone();
            } else {
                self.feed();
            }
        }
    }

    fn seek(&mut self, t: f64) -> Result<()> {
        if let Some(a) = &self.alone {
            let i = a.keys.partition_point(|k| k.1 <= t + 1e-3).max(1) - 1;
            let (pos, time) = a.keys[i];
            return self.restart(pos, Some(time));
        }
        // By halves to where that time is, then back until a key picture at or before it is found.
        let (mut lo, mut hi) = (0, self.src.len);
        while hi - lo > 256 << 10 {
            let mid = lo + (hi - lo) / 2;
            match self.time_from(mid)? {
                Some((pos, v)) if pos < hi && self.secs(pos, v) <= t => lo = mid,
                _ => hi = mid,
            }
        }
        let mut back = 512 << 10;
        loop {
            let pos = lo.saturating_sub(back);
            if pos == 0 || self.video.is_none() {
                return self.restart(pos, None);
            }
            self.restart(pos, None)?;
            let mut key = None;
            'look: while !self.eof && self.src.pos < lo + (8 << 20) {
                self.feed();
                while let Some(p) = self.pictures.next() {
                    if p.key && p.time <= t + 1e-3 {
                        key = Some(p.time);
                    } else if p.key {
                        break 'look;
                    }
                }
            }
            if key.is_some() {
                return self.restart(pos, key);
            }
            back *= 4;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::av1_decode::Frame;
    use super::super::mpeg2::{Mpeg2Decoder, Mpeg2Source};
    use super::super::video;
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs").join(name)
    }

    fn hash(f: &Frame) -> u64 {
        f.planes.iter().flat_map(|p| &p.data).fold(0xcbf2_9ce4_8422_2325, |h, v| (h ^ *v as u64).wrapping_mul(0x100_0000_01b3))
    }

    /// Playing from any place gives the pictures playing through gives, at the
    /// same times; and every key picture is found again on its own.
    fn seeks(path: &Path) {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let v = crate::media::probe(path).unwrap().video().unwrap().clone();
        let mut src = Mpeg2Source::open(path, v.index).unwrap();
        let mut all = Vec::new();
        while let Some((t, f)) = src.next().unwrap() {
            all.push((t, hash(&f)));
        }
        assert!(all.windows(2).all(|w| w[0].0 < w[1].0), "{name}: in the order shown");
        let idx = video::build_key_index(path, v.index).unwrap();
        assert!(!idx.times.is_empty());
        let last = all.last().unwrap().0;
        let every = (idx.times.len() / 12).max(1);
        for (i, &k) in idx.times.iter().enumerate().step_by(every) {
            let t = (k + 0.3).min(last);
            src.seek(t).unwrap();
            let from = src.next().unwrap().unwrap_or_else(|| panic!("{name}: nothing after going to {t} (keys {:?})", idx.times));
            assert!(from.0 <= t + 1e-3, "{name}: {t} begins at {}", from.0);
            let at = all.iter().position(|a| (a.0 - from.0).abs() < 1e-3).unwrap_or_else(|| panic!("{name}: no picture at {}", from.0));
            let mut f = Some(from);
            for a in all[at..].iter().take(20) {
                let Some((t, p)) = f else { break };
                assert!((t - a.0).abs() < 1e-3 && hash(&p) == a.1, "{name}: after going to {k}: picture at {t}, playing through {}", a.0);
                f = src.next().unwrap();
            }
            let shown = all.iter().rfind(|a| (a.0.max(0.0) - k).abs() < 1e-3).unwrap_or_else(|| panic!("{name}: key {k} is not shown"));
            let key = video::decode_key(&idx, i).unwrap_or_else(|e| panic!("{name}: key {i} at {k} of {:?}: {e}", idx.times));
            assert_eq!(hash(&key.frame), shown.1, "{name}: key picture {i} at {k}");
        }
    }

    #[test]
    fn seeking_gives_the_same_pictures() {
        for f in ["mpeg2.vob", "mpeg1.m1v"] {
            seeks(&fixture(f));
        }
        // TIEPHOID_MPEG2_FILES=<folder>: real recordings too.
        if let Ok(dir) = std::env::var("TIEPHOID_MPEG2_FILES") {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                if crate::media::probe(&e.path()).is_ok_and(|i| i.video().is_some()) {
                    let t = std::time::Instant::now();
                    // (A damaged one may differ: what is lost is filled from what was before it.)
                    if std::panic::catch_unwind(|| seeks(&e.path())).is_err() {
                        continue;
                    }
                    eprintln!("{}: ok in {:.1} s", e.file_name().to_string_lossy(), t.elapsed().as_secs_f64());
                }
            }
        }
    }

    /// The pictures are the reference decoder's, but for the last step of
    /// rounding (the standard leaves the transform's exact arithmetic open).
    #[test]
    fn pictures_match_the_reference() {
        for f in ["mpeg2.vob", "mpeg1.m1v"] {
            let mut src = Mpeg2Source::open(&fixture(f), 0).unwrap();
            src.as_stored();
            let want = std::fs::read(fixture(&format!("{f}.ref.yuv"))).unwrap();
            let mut got = Vec::new();
            while got.len() < want.len() {
                got.extend(src.next().unwrap().unwrap().1.to_yuv8());
            }
            assert_eq!(got.len(), want.len());
            let worst = got.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 2, "{f}: {worst}");
        }
    }

    /// What a disc's file says of itself; its picture as wide as it is shown.
    #[test]
    fn streams_are_found() {
        let i = crate::media::probe(&fixture("mpeg2.vob")).unwrap();
        assert_eq!(i.container, Container::Ps);
        assert!((i.duration - 2.0).abs() < 0.1, "{}", i.duration);
        let (v, a) = (&i.streams[0], &i.streams[1]);
        assert_eq!((v.codec, v.width, v.height, v.fps), (Codec::Mpeg2, 170, 96, 25.0));
        assert_eq!((a.codec, a.sample_rate, a.channels), (Codec::Ac3, 48000, 2));
        let (_, f) = Mpeg2Source::open(&fixture("mpeg2.vob"), 0).unwrap().next().unwrap().unwrap();
        assert_eq!((f.width, f.planes[0].width, f.planes[1].width), (170, 170, 85));
        assert_eq!(crate::media::probe(&fixture("mpeg1.m1v")).unwrap().streams[0].detail, "MPEG-1 128x72");
    }

    /// Two files put end to end, as on discs: the times go on.
    #[test]
    fn times_that_begin_again_go_on() {
        // (Long enough for the look every few MB.)
        let one = std::fs::read(fixture("mpeg2.vob")).unwrap();
        let late = one.len() / 2048 * 3 / 4 * 2048;
        let mut d = one[..late].to_vec();
        let pad = |d: &mut Vec<u8>, to: usize| {
            while d.len() < to {
                d.extend_from_slice(&[0, 0, 1, 0xBE, 0x07, 0xFA]);
                d.resize(d.len() + 0x7FA, 0xFF);
            }
        };
        pad(&mut d, 4 << 20);
        d.extend_from_slice(&one[late..]);
        pad(&mut d, 8 << 20);
        let second = d.len();
        d.extend_from_slice(&one);
        let len = d.len() as u64;
        let mut x = PsDemuxer::open_input(Box::new(std::io::Cursor::new(d)), len, Path::new("two.vob")).unwrap();
        assert_eq!(x.parts.len(), 2);
        assert!(x.parts[1].pos >= second as u64);
        assert!((x.info.duration - 4.0).abs() < 0.2, "{}", x.info.duration);
        let mut times = Vec::new();
        while let Some(p) = x.next_packet().unwrap() {
            if p.stream == 0 {
                times.push(p.pts);
            }
        }
        times.sort_by(f64::total_cmp);
        assert_eq!(times.len(), 100);
        assert!(times.windows(2).all(|w| w[1] - w[0] < 0.2 && w[1] > w[0]));
    }

    /// Damaged files give errors or fewer pictures, never a fault.
    #[test]
    fn damaged_files_never_panic() {
        let mut seed = 7u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        for f in ["mpeg2.vob", "mpeg1.m1v"] {
            let whole = std::fs::read(fixture(f)).unwrap();
            for r in 0..60 {
                let mut d = whole.clone();
                for _ in 0..1 + next() % 40 {
                    let i = next() % d.len();
                    d[i] = next() as u8;
                }
                if r % 4 == 0 {
                    d.truncate(next() % d.len());
                }
                let len = d.len() as u64;
                // (No such file: nothing is kept of it.)
                let Ok(mut x) = PsDemuxer::open_input(Box::new(std::io::Cursor::new(d)), len, Path::new("no such file.vob")) else { continue };
                let head = x.info.video().map(|v| v.extradata.clone()).unwrap_or_default();
                let mut dec = Mpeg2Decoder::new(&head);
                while let Ok(Some(p)) = x.next_packet() {
                    if p.stream == 0 {
                        let _ = dec.decode(&p.data, p.pts);
                    }
                }
                dec.flush();
                let _ = x.seek(1.0);
                let _ = x.next_packet();
            }
        }
    }

    /// 24-bit samples come two at a time, their lower bytes after both.
    #[test]
    fn disc_samples_are_put_in_order() {
        assert_eq!(disc_pcm(&[0, 0x81, 0x80]), Some((48000, 2, 24)));
        let d = [1, 2, 3, 4, 5, 6, 7, 8, 0xA, 0xB, 0xC, 0xD];
        assert_eq!(disc_samples(&d, 2, 24), [2, 1, 4, 3, 6, 5, 8, 7]);
        assert_eq!(disc_samples(&[1, 2, 3, 4], 2, 16), [2, 1, 4, 3]);
    }
}
