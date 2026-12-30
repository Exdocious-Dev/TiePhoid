// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Motion JPEG video (older cameras, some webcams): every picture is a JPEG
//! of its own, or two (one for each field of an interlaced picture). Decoded
//! by Tiephoid itself, several pictures at once. Same shape as the other
//! sources: seek, then next frame.

use super::av1_decode::{Frame, Plane};
use super::{err, Codec, Result, StreamInfo};
use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;

/// What the container says about the pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub w: usize,
    pub h: usize,
    /// The first field in a packet holds the lower lines (QuickTime says so;
    /// AVI files as a rule. Their pictures can name the field, in the "AVI1"
    /// header, but recorders fill that in unreliably).
    pub lower_first: bool,
}

impl Shape {
    /// `extradata`: QuickTime's field description (number of fields, their order).
    pub fn new(w: usize, h: usize, extradata: &[u8]) -> Shape {
        Shape { w, h, lower_first: matches!(extradata, [2, 6 | 14, ..]) }
    }

    pub fn of(st: &StreamInfo) -> Shape {
        Shape::new(st.width as usize, st.height as usize, &st.extradata)
    }
}

/// One packet's picture.
pub fn decode(d: &[u8], shape: Shape) -> Result<Frame> {
    if let Some(parts) = format_b(d) {
        return pictures(&parts[0], parts.get(1).map(|p| &p[..]), shape);
    }
    // (Some recorders put a few bytes before the picture.)
    let start = d.windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]).unwrap_or(0);
    pictures(&d[start..], None, shape)
}

/// The picture in `d`, with its other field from `second`, or from after it in `d`.
fn pictures(d: &[u8], second: Option<&[u8]>, shape: Shape) -> Result<Frame> {
    let (first, end) = super::jpeg::frame(d)?;
    // Two fields: each about half as high as the video.
    let fields = shape.h > first.height && (2 * first.height).abs_diff(shape.h) <= 16;
    if !fields {
        return Ok(cropped(first, shape));
    }
    let second = second.or_else(|| {
        let rest = &d[end..];
        rest.windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]).map(|i| &rest[i..])
    });
    let other = second.and_then(|s| super::jpeg::frame(s).ok()).map(|x| x.0);
    // (A missing or different second field: the first one's lines twice.)
    let same = |o: &Frame| (o.width, o.height, o.sub_x, o.sub_y) == (first.width, first.height, first.sub_x, first.sub_y);
    let other = other.filter(same);
    let b = other.as_ref().unwrap_or(&first);
    let (upper, lower) = if shape.lower_first { (b, &first) } else { (&first, b) };
    let planes = upper
        .planes
        .iter()
        .zip(&lower.planes)
        .map(|(u, l)| {
            let mut data = Vec::with_capacity(u.width * u.height * 2);
            for y in 0..u.height {
                for p in [u, l] {
                    data.extend_from_slice(&p.data[y * p.stride..y * p.stride + p.width]);
                }
            }
            Plane { data, stride: u.width, width: u.width, height: u.height * 2 }
        })
        .collect();
    Ok(cropped(Frame { planes, height: first.height * 2, ..first }, shape))
}

/// Pictures coded a little larger than the video (whole blocks: 1088 lines
/// for 1080) without the extra.
fn cropped(mut f: Frame, shape: Shape) -> Frame {
    let cut = |have: usize, want: usize| if want > 0 && have > want && have - want < 16 { want } else { have };
    let (w, h) = (cut(f.width, shape.w), cut(f.height, shape.h));
    if (w, h) != (f.width, f.height) {
        for (i, p) in f.planes.iter_mut().enumerate() {
            p.width = if i > 0 && f.sub_x { w.div_ceil(2) } else { w };
            p.height = if i > 0 && f.sub_y { h.div_ceil(2) } else { h };
        }
        (f.width, f.height) = (w, h);
    }
    f
}

/// QuickTime's "Motion-JPEG B": the same data without markers, the places of
/// its parts in a header. As ordinary JPEGs, one for each field.
fn format_b(d: &[u8]) -> Option<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while out.len() < 2 {
        let f = d.get(at..)?;
        if f.get(4..8) != Some(b"mjpg") {
            break;
        }
        let word = |k: usize| f.get(8 + 4 * k..12 + 4 * k).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
        let (size, next) = (word(0)?, word(2)?);
        let f = &f[..size.min(f.len())];
        let mut j = vec![0xFF, 0xD8];
        // Quantization tables, Huffman tables, frame header, scan header: each with its length.
        for (k, marker) in [(3, 0xDB), (4, 0xC4), (5, 0xC0), (6, 0xDA)] {
            let o = word(k)?;
            if o == 0 && k < 5 {
                continue;
            }
            let len = u16::from_be_bytes([*f.get(o)?, *f.get(o + 1)?]) as usize;
            j.extend([0xFF, marker]);
            j.extend_from_slice(f.get(o..o + len)?);
        }
        for &b in f.get(word(7)?..)? {
            j.push(b);
            if b == 0xFF {
                j.push(0);
            }
        }
        j.extend([0xFF, 0xD9]);
        out.push(j);
        if next == 0 {
            break;
        }
        at = at.checked_add(next)?;
    }
    (!out.is_empty()).then_some(out)
}

pub struct MjpegSource {
    dmx: Box<dyn super::Demuxer>,
    stream: usize,
    shape: Shape,
    /// Decoded pictures waiting to be handed out, with their times.
    ready: VecDeque<(f64, Frame)>,
    /// Pictures decoded at once.
    at_once: usize,
    /// Damaged pictures since the last good one.
    failed: usize,
    eof: bool,
}

impl MjpegSource {
    pub fn open(path: &Path, stream: usize) -> std::result::Result<MjpegSource, String> {
        let dmx = super::open(path).map_err(|e| e.to_string())?;
        let st = dmx.info().streams.get(stream).ok_or("no such stream")?;
        if st.codec != Codec::Mjpeg {
            return Err("not a Motion JPEG stream".into());
        }
        let shape = Shape::of(st);
        // (4K pictures are large: fewer of them.)
        let most = if shape.w * shape.h > 4_000_000 { 4 } else { 8 };
        let at_once = super::pool::threads().clamp(1, most);
        Ok(MjpegSource { stream, shape, ready: VecDeque::new(), at_once, failed: 0, eof: false, dmx })
    }

    /// Go to the picture at or before `t`.
    pub fn seek(&mut self, t: f64) -> std::result::Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.ready.clear();
        self.failed = 0;
        self.eof = false;
        Ok(())
    }

    /// The next picture and its time, None at the end. Damaged ones are left
    /// out (the one before stays); many in a row are an error.
    pub fn next(&mut self) -> std::result::Result<Option<(f64, Frame)>, String> {
        loop {
            if let Some(f) = self.ready.pop_front() {
                return Ok(Some(f));
            }
            if self.eof {
                return Ok(None);
            }
            let mut packets = Vec::new();
            while packets.len() < self.at_once {
                match self.dmx.next_packet().map_err(|e| e.to_string())? {
                    Some(p) if p.stream == self.stream && !p.data.is_empty() => packets.push((p.pts, p.data)),
                    Some(_) => {}
                    None => {
                        self.eof = true;
                        break;
                    }
                }
            }
            let done: Vec<Mutex<Result<Frame>>> = packets.iter().map(|_| Mutex::new(err("not decoded"))).collect();
            super::pool::run(packets.len(), &|i| {
                let f = decode(&packets[i].1, self.shape);
                *done[i].lock().unwrap_or_else(|p| p.into_inner()) = f;
            });
            for ((t, _), f) in packets.iter().zip(done) {
                match f.into_inner().unwrap_or_else(|p| p.into_inner()) {
                    Ok(f) => {
                        self.ready.push_back((*t, f));
                        self.failed = 0;
                    }
                    Err(e) => {
                        self.failed += 1;
                        if self.failed >= 100 {
                            return Err(e.to_string());
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two fields in one packet: their lines in turn, in the order the file
    /// says; with the second one missing, the first one's lines twice.
    #[test]
    fn fields_are_put_together() {
        let field = |y: u8| super::super::jpeg_enc::encode_i420(&[y; 32 * 16], &[128; 16 * 8], &[128; 16 * 8], 32, 16, 95);
        let (a, b) = (field(60), field(180));
        let both = [&a[..], &[0, 0], &b].concat();
        for (d, extra, want) in [(&both, [2, 1], [60, 180]), (&both, [2, 6], [180, 60]), (&a, [2, 1], [60, 60])] {
            let f = decode(d, Shape::new(32, 32, &extra)).unwrap();
            assert_eq!((f.width, f.height, f.planes[1].height), (32, 32, 16));
            for y in 0..32 {
                assert!((f.planes[0].at(5, y) as i32 - want[y % 2]).abs() <= 1, "line {y}");
            }
        }
        // As high as the video: a whole picture; a few lines more are cut off.
        assert_eq!(decode(&both, Shape::new(32, 16, &[])).unwrap().height, 16);
        let f = decode(&a, Shape::new(30, 9, &[])).unwrap();
        assert_eq!((f.width, f.height, f.planes[1].width, f.planes[1].height), (30, 9, 15, 5));
    }

    /// An AVI and a QuickTime file (tests/fixtures/codecs): every picture at
    /// its time, the key frame index, a thumbnail, and the sound.
    #[test]
    fn the_fixtures_play() {
        use crate::media::{audio, video, Container};
        let mut both = Vec::new();
        for (name, container) in [("mjpeg.avi", Container::Avi), ("mjpeg.mov", Container::Mp4)] {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs").join(name);
            let info = crate::media::probe(&p).unwrap();
            let (v, a) = (info.video().unwrap(), info.audio().next().unwrap());
            assert_eq!((info.container, v.codec, v.width, v.height, v.fps), (container, Codec::Mjpeg, 128, 72, 25.0));
            assert!((info.duration - 0.4).abs() < 0.01, "{}", info.duration);
            let mut src = MjpegSource::open(&p, v.index).unwrap();
            let mut pics = Vec::new();
            while let Some((t, f)) = src.next().unwrap() {
                assert!((t - pics.len() as f64 / 25.0).abs() < 1e-6);
                assert_eq!((f.width, f.height, f.sub_x, f.sub_y), (128, 72, true, false));
                pics.push(f);
            }
            assert_eq!(pics.len(), 10);
            let idx = video::build_key_index(&p, v.index).unwrap();
            assert_eq!(idx.times.len(), 10);
            assert!(video::decode_key(&idx, 7).unwrap().frame.planes[0].data == pics[7].planes[0].data);
            assert!(video::poster_frame(&p, v.index, 0.2).unwrap().frame.planes[0].data == pics[5].planes[0].data);
            let zero = std::sync::atomic::AtomicU32::new(0);
            let pcm = audio::decode_stream(&p, a.index, 48000, &zero, &std::sync::atomic::AtomicBool::new(false)).unwrap();
            assert_eq!((pcm.frames(), pcm.reads_from_file()), (19200, true));
            let mut s = vec![0i16; 19200 * 2];
            pcm.read(0, &mut s);
            let peak = s.iter().map(|v| v.unsigned_abs()).max().unwrap();
            assert!((2800..4200).contains(&peak), "{name}: {peak}");
            both.push((pics.swap_remove(9).planes[1].data.clone(), s));
        }
        assert!(both[0] == both[1], "the same in both");
    }

    /// Time per picture: TIEPHOID_MJPEG_SPEED=<file>.
    #[test]
    fn speed() {
        let Ok(p) = std::env::var("TIEPHOID_MJPEG_SPEED") else { return };
        let p = Path::new(&p);
        let info = crate::media::probe(p).unwrap();
        let v = info.video().unwrap();
        let mut dmx = crate::media::open(p).unwrap();
        let first = loop {
            let k = dmx.next_packet().unwrap().unwrap();
            if k.stream == v.index {
                break k.data;
            }
        };
        let t = std::time::Instant::now();
        for _ in 0..10 {
            decode(&first, Shape::of(v)).unwrap();
        }
        let one = t.elapsed().as_secs_f64() * 100.0;
        let mut src = MjpegSource::open(p, v.index).unwrap();
        let t = std::time::Instant::now();
        let mut n = 0;
        while src.next().unwrap().is_some() {
            n += 1;
        }
        eprintln!("{}x{}, {} KB a picture: one alone {one:.1} ms; {n} in a row {:.1} ms each", v.width, v.height, first.len() / 1024, t.elapsed().as_secs_f64() * 1000.0 / n as f64);
    }

    /// Against the reference decoder: TIEPHOID_MJPEG_REF=<folder> with videos
    /// and, beside each, `<name>.yuv` (ffmpeg -f rawvideo, its own pixel
    /// format) and, where it has sound, `<name>.s16` (48 kHz stereo). The
    /// inverse transform may round differently: a step or two.
    #[test]
    fn matches_the_reference() {
        let Ok(dir) = std::env::var("TIEPHOID_MJPEG_REF") else { return };
        let mut n = 0;
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Ok(want) = std::fs::read(dir.clone() + "/" + &name + ".yuv") else { continue };
            let info = crate::media::probe(&p).unwrap();
            let v = info.video().unwrap().clone();
            let mut src = MjpegSource::open(&p, v.index).unwrap();
            let (mut at, mut frames, mut largest, mut sum) = (0, 0, 0, 0u64);
            let mut times = Vec::new();
            while let Some((t, f)) = src.next().unwrap() {
                times.push(t);
                frames += 1;
                for pl in &f.planes {
                    for y in 0..pl.height {
                        for x in 0..pl.width {
                            let d = (pl.at(x, y) as i32 - want[at] as i32).abs();
                            largest = largest.max(d);
                            sum += d as u64;
                            at += 1;
                        }
                    }
                }
            }
            eprintln!("{name}: {:?} {}x{} {} fps, {frames} pictures, largest difference {largest}, mean {:.4}", info.container, v.width, v.height, v.fps, sum as f64 / at.max(1) as f64);
            assert_eq!(at, want.len(), "{name}: as many samples");
            assert!(largest <= 3, "{name}");
            // Every picture is found again by its time.
            for k in [frames / 2, frames - 1, 0] {
                src.seek(times[k]).unwrap();
                assert_eq!(src.next().unwrap().unwrap().0, times[k], "{name}: seek");
            }
            if let (Ok(want), Some(a)) = (std::fs::read(dir.clone() + "/" + &name + ".s16"), info.audio().next()) {
                let zero = std::sync::atomic::AtomicU32::new(0);
                let pcm = crate::media::audio::decode_stream(&p, a.index, 48000, &zero, &std::sync::atomic::AtomicBool::new(false)).unwrap();
                let mut got = vec![0i16; want.len() / 2];
                pcm.read(0, &mut got);
                let worst = got.iter().zip(want.as_chunks::<2>().0).map(|(g, w)| (*g as i32 - i16::from_le_bytes(*w) as i32).abs()).max().unwrap();
                eprintln!("    sound {:?}: {} samples (reference {}), largest difference {worst}", a.pcm, pcm.frames(), want.len() / 4);
                assert!(worst <= 2 || a.pcm.is_none(), "{name}: sound");
            }
            n += 1;
        }
        assert!(n > 0);
    }
}
