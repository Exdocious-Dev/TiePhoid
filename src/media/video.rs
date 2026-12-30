// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Video frame access for the editor: a key-frame index per AV1 stream,
//! decoding via the in-house AV1 decoder and YUV -> RGB conversion.

use super::av1::SequenceHeader;
use super::av1_decode::{Av1Decoder, Frame};
use super::{err, Codec, Result};
use std::path::Path;

/// 0xFFRRGGBB pixels, matching the Canvas format.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Image {
    /// A smaller copy, `w` x `h` (each at most this size): every pixel the
    /// average of the ones it covers, so fine detail (small text) stays whole.
    pub fn shrunk(&self, w: usize, h: usize) -> Image {
        let (w, h) = (w.clamp(1, self.w.max(1)), h.clamp(1, self.h.max(1)));
        if (w, h) == (self.w, self.h) || self.px.len() < self.w * self.h || self.px.is_empty() {
            return Image { w: self.w, h: self.h, px: self.px.clone() };
        }
        let xs: Vec<usize> = (0..=w).map(|x| x * self.w / w).collect();
        let mut out = Vec::with_capacity(w * h);
        for y in 0..h {
            let (y0, y1) = (y * self.h / h, (y + 1) * self.h / h);
            for x in xs.windows(2) {
                let mut sum = [0u64; 4];
                for row in self.px[y0 * self.w..y1 * self.w].chunks_exact(self.w) {
                    for &p in &row[x[0]..x[1]] {
                        // (Weighted by its own transparency.)
                        let a = (p >> 24) as u64;
                        sum[0] += ((p >> 16) & 255) as u64 * a;
                        sum[1] += ((p >> 8) & 255) as u64 * a;
                        sum[2] += (p & 255) as u64 * a;
                        sum[3] += a;
                    }
                }
                let (a, n) = (sum[3].max(1), ((x[1] - x[0]) * (y1 - y0)) as u64);
                let c = |v: u64| ((v + a / 2) / a) as u32;
                out.push((((sum[3] + n / 2) / n) as u32) << 24 | c(sum[0]) << 16 | c(sum[1]) << 8 | c(sum[2]));
            }
        }
        Image { w, h, px: out }
    }
}

/// In place of a length: the packet is in pieces in the file (program and
/// transport streams) and is read by going to its time.
const BY_TIME: u32 = u32::MAX;

/// Every key frame of one stream (key frames decode independently).
pub struct KeyIndex {
    pub codec: Codec,
    /// AV1 sequence header (AV1 streams).
    pub seq: Option<SequenceHeader>,
    /// Codec configuration record (avcC for H.264).
    pub extradata: Vec<u8>,
    pub color: ColorParams,
    /// Display size of the stream.
    pub width: usize,
    pub height: usize,
    /// Nominal frame rate (0 if unknown).
    pub fps: f64,
    pub times: Vec<f64>,
    /// Each key frame's packet, where it can't be read from the file again
    /// (empty where `offsets` says where it is).
    pub data: Vec<Vec<u8>>,
    /// The file (codecs only the graphics card decodes, like HEVC, read it there).
    pub path: std::path::PathBuf,
    /// Where each frame's data is in the file (read when needed, not kept in
    /// `data`; a length of 0: it is in `data`; `BY_TIME`: found by its time).
    pub offsets: Vec<(u64, u32)>,
    /// The picture has its own transparency (decoded by Tiephoid, which reads it).
    pub alpha: bool,
}

impl KeyIndex {
    /// Key frame `i`'s packet: kept, or read from the file.
    pub fn key_data(&self, i: usize) -> Result<std::borrow::Cow<'_, [u8]>> {
        if let Some(d) = self.data.get(i).filter(|d| !d.is_empty()) {
            return Ok(std::borrow::Cow::Borrowed(d));
        }
        let (o, l) = self.offsets.get(i).copied().filter(|x| x.1 > 0).ok_or_else(|| super::MediaError("no such key frame".into()))?;
        if l == BY_TIME {
            let t = self.times[i];
            let mut dmx = super::open(&self.path)?;
            let stream = dmx.info().video().map(|v| v.index);
            dmx.seek(t)?;
            while let Some(p) = dmx.next_packet()? {
                if Some(p.stream) == stream && p.key && p.pts.max(0.0) > t - 1e-3 {
                    return Ok(std::borrow::Cow::Owned(p.data));
                }
            }
            return err("no such key frame");
        }
        super::scancache::read_at(&self.path, o, l).map(std::borrow::Cow::Owned).map_err(|e| super::MediaError(format!("{}: {e}", self.path.display())))
    }

    /// Index of the last key frame at or before `t`.
    pub fn key_at(&self, t: f64) -> Option<usize> {
        if self.times.is_empty() {
            return None;
        }
        let i = self.times.partition_point(|k| *k <= t + 1e-6);
        Some(i.saturating_sub(1))
    }
}

pub fn build_key_index(path: &Path, stream: usize) -> Result<KeyIndex> {
    if super::tiepx::is_proxy(path) {
        return proxy_index(path);
    }
    let mut dmx = super::open(path)?;
    let mut idx = empty_index(dmx.info(), stream)?;
    // Read before (and the file unchanged): where the key frames are. The
    // sound's pass over the file (started on import) finds them too.
    super::scancache::wait_for_reading(path);
    let what = format!("keys{stream}");
    if let Some((times, offsets)) = super::scancache::load(path, &what).and_then(|b| read_keys(&b)) {
        (idx.times, idx.offsets) = (times, offsets);
        return Ok(idx);
    }
    // Where the file says where a packet is, it is read from there when needed (not kept).
    while let Some(p) = dmx.next_packet()? {
        if p.stream == stream && p.key {
            idx.times.push(p.pts.max(0.0));
            match p.pos {
                Some(o) if !p.data.is_empty() => {
                    idx.offsets.push((o, p.data.len() as u32));
                    idx.data.push(Vec::new());
                }
                // (A disc's key frames are too many to keep.)
                None if idx.codec == Codec::Mpeg2 => {
                    idx.offsets.push((0, BY_TIME));
                    idx.data.push(Vec::new());
                }
                _ => {
                    idx.offsets.push((0, 0));
                    idx.data.push(p.data);
                }
            }
        }
    }
    if idx.data.iter().all(|d| d.is_empty()) {
        idx.data.clear();
        if !idx.times.is_empty() {
            super::scancache::store(path, &what, &keys_body(&idx.times, &idx.offsets));
        }
    } else {
        idx.offsets.clear();
    }
    Ok(idx)
}

/// Key frame times and places, as kept on disk.
pub(super) fn keys_body(times: &[f64], offsets: &[(u64, u32)]) -> Vec<u8> {
    let mut w = super::scancache::W::new();
    w.u(times.len() as u64);
    let mut next = 0u64;
    for (t, &(o, l)) in times.iter().zip(offsets) {
        w.f(*t);
        w.i(o as i64 - next as i64);
        w.u(l as u64);
        next = o + l as u64;
    }
    w.0
}

fn read_keys(b: &[u8]) -> Option<(Vec<f64>, Vec<(u64, u32)>)> {
    let mut r = super::scancache::R::new(b);
    let n = r.u()? as usize;
    let (mut times, mut offsets) = (Vec::with_capacity(n.min(1 << 20)), Vec::with_capacity(n.min(1 << 20)));
    let mut next = 0i64;
    for _ in 0..n {
        times.push(r.f()?);
        let o = next.checked_add(r.i()?)?;
        let l = u32::try_from(r.u()?).ok().filter(|l| *l > 0)?;
        offsets.push((u64::try_from(o).ok()?, l));
        next = o + l as i64;
    }
    (r.done() && n > 0).then_some((times, offsets))
}

/// One picture for a thumbnail: the key frame at (or after) `t`, found by
/// seeking with the file's index, so only a little of the file is read.
pub fn poster_frame(path: &Path, stream: usize, t: f64) -> Result<VideoFrame> {
    let mut dmx = super::open(path)?;
    let mut idx = empty_index(dmx.info(), stream)?;
    dmx.seek(t.max(0.0))?;
    // A key frame is normally first after a seek; give up after a few seconds' worth.
    for _ in 0..2000 {
        match dmx.next_packet()? {
            Some(p) if p.stream == stream && p.key => {
                idx.times.push(p.pts.max(0.0));
                idx.data.push(p.data);
                return decode_key(&idx, 0);
            }
            Some(_) => {}
            None => break,
        }
    }
    if t > 0.0 {
        return poster_frame(path, stream, 0.0);
    }
    err("no key frame found")
}

/// A key frame index for `stream` with no frames yet.
fn empty_index(info: &super::MediaInfo, stream: usize) -> Result<KeyIndex> {
    let st = info.streams.get(stream).ok_or_else(|| super::MediaError("no such stream".into()))?;
    let (seq, color) = match st.codec {
        Codec::Av1 => {
            let seq = st.av1.clone().ok_or_else(|| super::MediaError("missing AV1 sequence header".into()))?;
            let color = ColorParams::new(&seq);
            (Some(seq), color)
        }
        Codec::H264 => {
            let d = super::h264::H264Decoder::new(&st.extradata).map_err(super::MediaError)?;
            let sps = d.active_sps().cloned().unwrap_or_default();
            // Unspecified matrix: BT.709 for HD, BT.601 for SD.
            let matrix = if sps.matrix_coefficients == 2 && st.height < 720 { 6 } else { sps.matrix_coefficients };
            (None, ColorParams::from_parts(matrix, sps.full_range, 8))
        }
        // VP9 (WebM from browsers and YouTube): the colour and bit depth from
        // the first frame's header.
        Codec::Vp9 => (None, vp9_color(info, stream, st.height)),
        // HEVC (iPhones, cameras) and VP8: unspecified colour as for H.264.
        Codec::Hevc | Codec::Vp8 => (None, ColorParams::from_parts(if st.height < 720 { 6 } else { 1 }, false, 8)),
        // MPEG-2: as it says, else BT.601 below HD.
        Codec::Mpeg2 => {
            let matrix = match super::mpeg2::Sequence::find(&st.extradata).map_or(0, |s| s.matrix) {
                1 | 7 => 1,
                4..=6 => 6,
                _ if st.height < 720 => 6,
                _ => 1,
            };
            (None, ColorParams::from_parts(matrix, false, 8))
        }
        // Motion JPEG: full-range BT.601, as JFIF says.
        Codec::Mjpeg => (None, ColorParams::from_parts(6, true, 8)),
        c => return err(format!("{} video decoding is not supported yet", c.name())),
    };
    let idx = KeyIndex {
        codec: st.codec,
        seq,
        extradata: st.extradata.clone(),
        color,
        width: st.width as usize,
        height: st.height as usize,
        fps: st.fps,
        times: Vec::new(),
        data: Vec::new(),
        path: info.path.clone(),
        offsets: Vec::new(),
        alpha: st.alpha,
    };
    Ok(idx)
}

/// A proxy file's index: every frame is a key frame (JPEG, in the exports' colours).
fn proxy_index(path: &Path) -> Result<KeyIndex> {
    let i = super::tiepx::read_info(path).map_err(|e| super::MediaError(e.to_string()))?;
    Ok(KeyIndex {
        codec: Codec::Mjpeg,
        seq: None,
        extradata: Vec::new(),
        color: export_color(),
        width: i.width,
        height: i.height,
        fps: i.fps,
        times: i.frames.iter().map(|f| f.2).collect(),
        data: Vec::new(),
        path: path.to_path_buf(),
        offsets: i.frames.iter().map(|f| (f.0, f.1)).collect(),
        alpha: false,
    })
}

/// One proxy frame as a picture (YCbCr 4:2:0, 8-bit).
fn proxy_frame(idx: &KeyIndex, i: usize) -> Result<Frame> {
    let (o, l) = *idx.offsets.get(i).ok_or_else(|| super::MediaError("no such frame".into()))?;
    let jpg = super::tiepx::read_frame(&idx.path, o, l).map_err(|e| super::MediaError(e.to_string()))?;
    Ok(super::jpeg::frame(&jpg)?.0)
}

/// YUV -> RGB conversion parameters (shared by the CPU path and GPU shader).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorParams {
    /// Value subtracted from luma, then luma scale (to 0..1).
    pub y_off: f32,
    pub y_scale: f32,
    /// Chroma midpoint, and coefficients mapping (U, V) to RGB in 0..1 units.
    pub half: f32,
    pub cr_r: f32,
    pub cb_g: f32,
    pub cr_g: f32,
    pub cb_b: f32,
}

impl ColorParams {
    pub fn new(seq: &SequenceHeader) -> Self {
        let c = &seq.color;
        Self::from_parts(c.matrix_coefficients, c.full_range, c.bit_depth as u32)
    }

    /// From matrix_coefficients (ISO/IEC 23091-2), range and bit depth.
    pub fn from_parts(matrix: u8, full_range: bool, bit_depth: u32) -> Self {
        // (Kr, Kb) per matrix_coefficients; unspecified HD content is treated as BT.709.
        let (kr, kb) = match matrix {
            5 | 6 => (0.299f64, 0.114f64),
            9 | 10 => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        };
        let kg = 1.0 - kr - kb;
        let bd = bit_depth;
        let maxv = ((1u32 << bd) - 1) as f64;
        let (y_off, y_scale, c_scale) = if full_range {
            (0.0, 1.0 / maxv, 1.0 / maxv)
        } else {
            let s = (1u32 << (bd - 8)) as f64;
            (16.0 * s, 1.0 / (219.0 * s), 1.0 / (224.0 * s))
        };
        ColorParams {
            y_off: y_off as f32,
            y_scale: y_scale as f32,
            half: (1u32 << (bd - 1)) as f32,
            cr_r: (2.0 * (1.0 - kr) * c_scale) as f32,
            cb_g: (-2.0 * (1.0 - kb) * kb / kg * c_scale) as f32,
            cr_g: (-2.0 * (1.0 - kr) * kr / kg * c_scale) as f32,
            cb_b: (2.0 * (1.0 - kb) * c_scale) as f32,
        }
    }
}

/// The colours exports and proxies are written in: limited-range BT.709.
pub fn export_color() -> ColorParams {
    ColorParams::from_parts(1, false, 8)
}

/// The colours of a video stream's pictures.
pub fn stream_color(info: &super::MediaInfo, stream: usize) -> Result<ColorParams> {
    Ok(empty_index(info, stream)?.color)
}

fn colour_row(p: &super::av1_decode::Plane, y: usize) -> &[u16] {
    let at = y.min(p.height.max(1) - 1) * p.stride;
    &p.data[at..at + p.width]
}

/// A decoded picture's samples from its own colours `c` to `export_color`
/// (cameras' full range, SD video's BT.601), at its own bit depth.
pub fn to_export_color(f: &mut Frame, c: &ColorParams) {
    if *c == export_color() || f.planes.is_empty() || f.planes[0].data.is_empty() {
        return;
    }
    const KR: f32 = 0.2126;
    const KG: f32 = 0.7152;
    const KB: f32 = 0.0722;
    let s = (1u32 << f.bit_depth.saturating_sub(8)) as f32;
    // (Colours given for 8 bits, samples deeper.)
    let k = if c.half == 128.0 { s } else { 1.0 };
    let max = 256.0 * s - 1.0;
    let half = c.half * k;
    // Brightness from Y, Cb and Cr; the colour planes from Cb and Cr alone (grey stays grey).
    let (lu, lv) = (KG * c.cb_g + KB * c.cb_b, KR * c.cr_r + KG * c.cr_g);
    let y = [c.y_scale / k * 219.0 * s, lu / k * 219.0 * s, lv / k * 219.0 * s];
    let y0 = 16.0 * s + 0.5 - c.y_off * k * y[0] - half * (y[1] + y[2]);
    let (cb, cr) = (224.0 * s / k / (2.0 * (1.0 - KB)), 224.0 * s / k / (2.0 * (1.0 - KR)));
    let m = [[(c.cb_b - lu) * cb, -lv * cb], [-lu * cr, (c.cr_r - lv) * cr]];
    let (sx, sy) = (f.sub_x as usize, f.sub_y as usize);
    let (first, rest) = f.planes.split_at_mut(1);
    let (luma, colour) = (&mut first[0], rest.len() >= 2);
    const ROWS: usize = 64;
    let part = |d: &mut [u16], stride: usize, f: &(dyn Fn(usize, &mut [u16]) + Sync)| {
        let parts: Vec<std::sync::Mutex<&mut [u16]>> = d.chunks_mut(stride * ROWS).map(std::sync::Mutex::new).collect();
        super::pool::run(parts.len(), &|i| {
            let mut p = parts[i].lock().unwrap_or_else(|e| e.into_inner());
            for (k, row) in p.chunks_mut(stride).enumerate() {
                f(i * ROWS + k, row);
            }
        });
    };
    {
        let (u, v) = if colour { (Some(&rest[0]), Some(&rest[1])) } else { (None, None) };
        let (w, h) = (luma.width, luma.height);
        part(&mut luma.data, luma.stride, &|r, row| {
            if r >= h {
                return;
            }
            let (u, v) = (u.map(|p| colour_row(p, r >> sy)), v.map(|p| colour_row(p, r >> sy)));
            for (x, o) in row[..w].iter_mut().enumerate() {
                let at = |l: Option<&[u16]>| l.and_then(|l| l.get(x >> sx)).map_or(half, |v| *v as f32);
                *o = (y0 + *o as f32 * y[0] + at(u) * y[1] + at(v) * y[2]).clamp(0.0, max) as u16;
            }
        });
    }
    if colour {
        let (a, b) = rest.split_at_mut(1);
        for (u, v) in a[0].data.iter_mut().zip(b[0].data.iter_mut()) {
            let (cu, cv) = (*u as f32 - half, *v as f32 - half);
            let to = |m: [f32; 2]| (128.0 * s + 0.5 + cu * m[0] + cv * m[1]).clamp(0.0, max) as u16;
            (*u, *v) = (to(m[0]), to(m[1]));
        }
    }
}

/// A decoded picture kept in YUV (GPU path) with a lazily built RGB copy
/// (CPU fallback path).
pub struct VideoFrame {
    /// Unique id (lets the GPU renderer cache its textures).
    pub id: u64,
    pub frame: Frame,
    pub color: ColorParams,
    rgb: std::sync::OnceLock<Image>,
    /// Windows: DX↔GL NV12 share token (preview samples without CPU widen).
    #[cfg(windows)]
    pub gpu_nv12: Option<crate::platform::dxgl::Nv12Token>,
}

impl VideoFrame {
    pub fn new(id: u64, frame: Frame, color: ColorParams) -> Self {
        Self::new_gpu(id, frame, color, None)
    }

    #[cfg(windows)]
    pub fn new_gpu(id: u64, frame: Frame, color: ColorParams, gpu_nv12: Option<crate::platform::dxgl::Nv12Token>) -> Self {
        VideoFrame { id, frame, color, rgb: std::sync::OnceLock::new(), gpu_nv12 }
    }

    #[cfg(not(windows))]
    pub fn new_gpu(id: u64, frame: Frame, color: ColorParams, _gpu: Option<()>) -> Self {
        VideoFrame { id, frame, color, rgb: std::sync::OnceLock::new() }
    }

    pub fn rgb(&self) -> &Image {
        self.rgb.get_or_init(|| {
            #[cfg(windows)]
            if self.frame.planes.first().is_some_and(|p| p.data.is_empty()) {
                if let Some(tok) = &self.gpu_nv12 {
                    if let Some(f) = crate::platform::dxgl::materialize(tok) {
                        return to_rgb(&f, &self.color);
                    }
                }
                // Share gone / readback failed: black placeholder (FX rare without planes).
                let n = self.frame.width.max(1) * self.frame.height.max(1);
                return Image { w: self.frame.width.max(1), h: self.frame.height.max(1), px: vec![0xFF00_0000; n] };
            }
            to_rgb(&self.frame, &self.color)
        })
    }
}

/// HEVC key frame `i` with Tiephoid's own decoder.
fn hevc_key(idx: &KeyIndex, i: usize) -> Result<Frame> {
    let (nal_len, params) = super::hevc::parse_hvcc(&idx.extradata).map_err(super::MediaError)?;
    let mut d = super::hevc_dec::HevcDecoder::default();
    for n in &params {
        d.decode_nal(n).map_err(super::MediaError)?;
    }
    let mut pic = None;
    let data = idx.key_data(i)?;
    for n in super::hevc::split_nals(&data, nal_len) {
        if let Some(p) = d.decode_nal(n).map_err(super::MediaError)? {
            pic = Some(p);
        }
    }
    let p = d.flush().pop().or(pic).ok_or_else(|| super::MediaError("no picture in the key frame".into()))?;
    Ok(super::hevc_source::to_frame(&p.pic))
}

/// A VP9 stream's colour, read from its first frame (BT.601 below 720 lines
/// and BT.709 above when the stream doesn't say).
fn vp9_color(info: &super::MediaInfo, stream: usize, height: u32) -> ColorParams {
    let guess = if height < 720 { 6 } else { 1 };
    let first = super::open(&info.path).ok().and_then(|mut dmx| {
        for _ in 0..64 {
            match dmx.next_packet() {
                Ok(Some(p)) if p.stream == stream => return super::vp9::Vp9Decoder::color_info(&p.data),
                Ok(Some(_)) => {}
                _ => return None,
            }
        }
        None
    });
    match first {
        Some((cs, full, bd)) => {
            let matrix = match cs {
                1 | 3 => 6,
                2 => 1,
                4 => 7,
                5 => 9,
                _ => guess,
            };
            ColorParams::from_parts(matrix, full, bd)
        }
        None => ColorParams::from_parts(guess, false, 8),
    }
}

/// VP9 key frame `i` with Tiephoid's own decoder.
fn vp9_key(idx: &KeyIndex, i: usize) -> Result<Frame> {
    let mut d = super::vp9::Vp9Decoder::new();
    let frames = d.decode(&idx.key_data(i)?).map_err(super::MediaError)?;
    match frames.into_iter().next() {
        Some(f) => Ok(f),
        // A key frame that is shown later: the graphics card's decoder handles that.
        None => hw_key(idx, i),
    }
}

/// Key frame `i` through the graphics card's decoder (codecs we can't decode ourselves).
fn hw_key(idx: &KeyIndex, i: usize) -> Result<Frame> {
    let t = idx.times[i];
    let t0 = std::time::Instant::now();
    let mut r = crate::platform::hwdec::HwReader::open(&idx.path, idx.width, idx.height)
        .map_err(|e| super::MediaError(format!("{} needs the graphics card's decoder ({e})", idx.codec.name())))?;
    let t1 = t0.elapsed();
    r.seek(t).map_err(super::MediaError)?;
    if std::env::var_os("TIEPHOID_HWKEY_PROF").is_some() {
        eprintln!("hw_key: open {:?}, seek {:?}", t1, t0.elapsed() - t1);
    }
    let prof = std::env::var_os("TIEPHOID_HWKEY_PROF").is_some();
    let mut last = None;
    let mut got = None;
    let mut n = 0;
    for _ in 0..600 {
        n += 1;
        match r.next().map_err(super::MediaError)? {
            Some((pts, f, _)) => {
                if pts >= t - 1e-3 {
                    got = Some(f);
                    break;
                }
                last = Some(f);
            }
            None => break,
        }
    }
    let t2 = t0.elapsed();
    drop(r);
    if prof {
        eprintln!("hw_key: {n} reads by {:?}, closed by {:?}", t2, t0.elapsed());
    }
    got.or(last).ok_or_else(|| super::MediaError("no picture there".into()))
}

pub fn decode_key(idx: &KeyIndex, i: usize) -> Result<VideoFrame> {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let frame = match idx.codec {
        Codec::H264 => {
            let mut d = super::h264::H264Decoder::new(&idx.extradata).map_err(super::MediaError)?;
            d.decode_key(&idx.key_data(i)?).map_err(super::MediaError)?
        }
        // HEVC: Tiephoid's own decoder (the key frame's packet alone is a whole picture).
        Codec::Hevc => hevc_key(idx, i)?,
        // VP9: Tiephoid's own decoder (a key frame decodes on its own).
        Codec::Vp9 => vp9_key(idx, i)?,
        Codec::Vp8 => super::vp8::Vp8Decoder::new().decode(&idx.key_data(i)?).map_err(super::MediaError)?.ok_or_else(|| super::MediaError("key frame produced no picture".into()))?,
        Codec::Mpeg2 => {
            let mut d = super::mpeg2::Mpeg2Decoder::new(&idx.extradata);
            let mut frames = d.decode(&idx.key_data(i)?, 0.0).map_err(super::MediaError)?;
            frames.extend(d.flush());
            frames.pop().ok_or_else(|| super::MediaError("key frame produced no picture".into()))?.1
        }
        Codec::Mjpeg if super::tiepx::is_proxy(&idx.path) => proxy_frame(idx, i)?,
        Codec::Mjpeg => super::mjpeg::decode(&idx.key_data(i)?, super::mjpeg::Shape::new(idx.width, idx.height, &idx.extradata))?,
        _ => {
            let seq = idx.seq.clone().ok_or_else(|| super::MediaError("missing sequence header".into()))?;
            let mut d = Av1Decoder::new(seq);
            let frames = d.decode_tu(&idx.key_data(i)?).map_err(super::MediaError)?;
            match frames.last() {
                Some(f) => (**f).clone(),
                None => return err("key frame produced no picture"),
            }
        }
    };
    Ok(VideoFrame::new(NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed), frame, idx.color))
}

/// YUV -> RGB on the CPU (fallback when no GPU), split across threads.
pub fn to_rgb(f: &Frame, cp: &ColorParams) -> Image {
    let fx = |v: f32| (v as f64 * 255.0 * 65536.0).round() as i64;
    let (cr_r, cb_g, cr_g, cb_b) = (fx(cp.cr_r), fx(cp.cb_g), fx(cp.cr_g), fx(cp.cb_b));
    let ys = fx(cp.y_scale);
    let (y_off, half) = (cp.y_off as i64, cp.half as i64);
    let (w, h) = (f.width, f.height);
    let mut px = vec![0u32; w * h];
    let sx = f.sub_x as usize;
    let sy = f.sub_y as usize;
    let mono = f.planes.len() < 3;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 16);
    let rows_per = h.div_ceil(threads).max(1);
    std::thread::scope(|s| {
        for (ci, chunk) in px.chunks_mut(rows_per * w).enumerate() {
            s.spawn(move || {
                let y0 = ci * rows_per;
                for (ry, row) in chunk.chunks_mut(w).enumerate() {
                    let y = y0 + ry;
                    for (x, out) in row.iter_mut().enumerate() {
                        let yv = (f.planes[0].at(x, y) as i64 - y_off) * ys;
                        let (u, v) = if mono {
                            (0, 0)
                        } else {
                            (f.planes[1].at(x >> sx, y >> sy) as i64 - half, f.planes[2].at(x >> sx, y >> sy) as i64 - half)
                        };
                        let r = ((yv + cr_r * v) >> 16).clamp(0, 255) as u32;
                        let g = ((yv + cb_g * u + cr_g * v) >> 16).clamp(0, 255) as u32;
                        let b = ((yv + cb_b * u) >> 16).clamp(0, 255) as u32;
                        let a = match f.planes.get(3) {
                            Some(ap) => ((ap.at(x, y) as u32) >> f.bit_depth.saturating_sub(8)).min(255),
                            None => 255,
                        };
                        *out = (a << 24) | (r << 16) | (g << 8) | b;
                    }
                }
            });
        }
    });
    Image { w, h, px }
}

#[cfg(test)]
mod hevc_tests {
    /// TIEPHOID_HEVC_FILE=<file>: an HEVC file indexes and gives thumbnails
    /// through the graphics card's decoder.
    #[test]
    fn hevc_through_the_graphics_card() {
        let Ok(f) = std::env::var("TIEPHOID_HEVC_FILE") else { return };
        let p = std::path::Path::new(&f);
        let info = crate::media::probe(p).unwrap();
        let v = info.video().unwrap().index;
        let idx = super::build_key_index(p, v).unwrap();
        assert!(!idx.times.is_empty());
        let t0 = std::time::Instant::now();
        let fr = super::decode_key(&idx, 0).unwrap();
        assert_eq!((fr.frame.width, fr.frame.height), (idx.width, idx.height));
        let img = fr.rgb();
        let mean = img.px.iter().map(|p| (p & 0xFF) as u64).sum::<u64>() / img.px.len() as u64;
        eprintln!("HEVC key frame {}x{} in {:?}, mean blue {mean}", idx.width, idx.height, t0.elapsed());
        assert!(mean > 5, "not a black picture");
        let t1 = std::time::Instant::now();
        let _ = super::decode_key(&idx, 0).unwrap();
        eprintln!("again: {:?}", t1.elapsed());
        let poster = super::poster_frame(p, v, 1.0).unwrap();
        assert_eq!(poster.frame.width, idx.width);
    }
}

#[cfg(test)]
mod colour_tests {
    use super::*;

    /// Whatever a video's own colours are, its pictures look the same once
    /// they are in the exports' colours: as RGB, to a rounding step or two.
    #[test]
    fn the_exports_colours_look_the_same() {
        use super::super::av1_decode::Plane;
        for (matrix, full, depth, sub) in [(6, true, 8, true), (6, false, 8, true), (1, true, 8, false), (9, false, 10, false), (6, true, 10, true)] {
            let own = ColorParams::from_parts(matrix, full, depth as u32);
            let s = 1u16 << (depth - 8);
            // Flat patches of 8 x 8, mild enough to exist in every range.
            let patch = |k: usize, x: usize, y: usize| match k {
                0 => 80 + 20 * (x % 5),
                1 => 108 + 10 * (y % 5),
                _ => 108 + 10 * ((x / 5 + y) % 5),
            };
            let (w, h) = (200, 80);
            let planes = (0..3)
                .map(|k| {
                    let d = if k > 0 && sub { 2 } else { 1 };
                    let (pw, ph) = (w / d, h / d);
                    Plane { data: (0..pw * ph).map(|i| patch(k, i % pw * d / 8, i / pw * d / 8) as u16 * s).collect(), stride: pw, width: pw, height: ph }
                })
                .collect();
            let mut f = Frame { planes, width: w, height: h, bit_depth: depth, sub_x: sub, sub_y: sub };
            let before = to_rgb(&f, &own);
            to_export_color(&mut f, &own);
            let after = to_rgb(&f, &ColorParams::from_parts(1, false, depth as u32));
            let worst = before.px.iter().zip(&after.px).flat_map(|(a, b)| [16, 8, 0].map(|k| ((a >> k & 255) as i32 - (b >> k & 255) as i32).abs())).max().unwrap();
            assert!(worst <= 3, "matrix {matrix}, full {full}, {depth} bits: {worst}");
        }
    }
}
