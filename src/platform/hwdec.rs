// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Hardware video decoding through the operating system (optional fast path).
//!
//! Windows: Media Foundation's source reader with hardware transforms enabled
//! (the GPU's own decoder, e.g. AV1 / H.264 on Intel Arc), called through raw
//! COM vtables - no crates. Frames come back decoded, in display order, as
//! NV12 and are converted to Tiephoid's planar `Frame`.
//!
//! H.264 outside 8-bit 4:2:0 is refused here: Media Foundation accepts the open
//! and can hang forever inside `ReadSample` on High 10 / High 4:2:2 / High 4:4:4
//! (observed on Hi422FREXT17 and x264 High 10 / 4:4:4 clips). Callers then use
//! Tiephoid's own decoder.
//!
//! Linux: VA-API (`vaapi`, `vadec`), with Tiephoid's own demuxers and header
//! reading; the card only turns the slice data into pictures.
//!
//! Elsewhere, and wherever the card doesn't take a stream, `HwReader::open`
//! gives an error and callers fall back to Tiephoid's own decoders.

use crate::media::av1_decode::{Frame, Plane};
use crate::media::h264::H264Decoder;
use crate::media::Codec;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Whether Media Foundation's H.264 path is safe for this `avcC`.
///
/// Only 8-bit 4:2:0 progressive/field-agnostic streams that MF can keep feeding
/// as NV12 without hanging. Anything else returns `Err` so the player uses our
/// own decoder (RULES: OS decode is optional with our fallback).
pub fn h264_hw_supported(avcc: &[u8]) -> Result<(), String> {
    let dec = H264Decoder::new(avcc).map_err(|e| e.to_string())?;
    let sps = dec.active_sps().ok_or_else(|| "H.264 has no SPS".to_string())?;
    if sps.chroma_format_idc != 1 {
        return Err(
            "hardware decoding skips H.264 outside 4:2:0 (Tiephoid's decoder is used instead)".into(),
        );
    }
    if sps.bit_depth > 8 {
        return Err(
            "hardware decoding skips 10-bit H.264 (Tiephoid's decoder is used instead)".into(),
        );
    }
    Ok(())
}

/// Refuse MF for H.264 streams that hang after open on this PC's drivers.
fn reject_unsafe_h264(path: &Path) -> Result<(), String> {
    let info = crate::media::probe(path).map_err(|e| e.to_string())?;
    let Some(v) = info.video() else {
        return Ok(());
    };
    if v.codec != Codec::H264 {
        return Ok(());
    }
    h264_hw_supported(&v.extradata)
}

/// Hardware decoding switch (Preferences > Performance).
static ENABLED: AtomicBool = AtomicBool::new(true);

/// When true, Media Foundation readers Release on the dropping thread instead of
/// the async closer queue. Set around proxy / preview flushes so a new reader is
/// never opened while an old COM pointer is still being torn down (~1 s later).
static SYNC_CLOSE: AtomicBool = AtomicBool::new(false);

/// Serialises HW open/close against the shared D3D manager (proxy switches used
/// to race a closer thread's Release with a new open → ACCESS_VIOLATION at 0x0).
static HW_GATE: Mutex<()> = Mutex::new(());

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Prefer synchronous MF Release while tearing players down for a proxy switch.
pub fn set_sync_close(on: bool) {
    SYNC_CLOSE.store(on, Ordering::SeqCst);
}

pub fn sync_close() -> bool {
    SYNC_CLOSE.load(Ordering::SeqCst)
}

/// A decoded picture kept on the graphics card (see `dxgl`); nothing elsewhere.
#[cfg(windows)]
pub type Share = crate::platform::dxgl::Nv12Token;
#[cfg(not(windows))]
pub type Share = ();

/// The system's reader, driven by `Ahead` on its own thread.
#[cfg(target_os = "linux")]
use super::vadec as sys;
#[cfg(windows)]
use win as sys;

pub struct HwReader {
    #[cfg(any(windows, target_os = "linux"))]
    inner: Ahead,
    /// Windows' time minus Tiephoid's for the same picture: Media Foundation
    /// ignores MP4 edit lists (an H.264 file with B-frames came out one frame
    /// late), so its times are moved onto the demuxer's (= ffmpeg's).
    shift: f64,
    /// A transport stream: Windows goes to the key frame *after* the time asked for.
    #[cfg(windows)]
    late: bool,
    /// The first frame, read at open to measure `shift`.
    pending: Option<(f64, Frame, Option<Share>)>,
    /// Shared with the player worker: set on Player drop so `next` unblocks.
    cancel: Arc<AtomicBool>,
}

#[cfg(windows)]
fn is_transport(path: &Path) -> bool {
    crate::media::probe(path).is_ok_and(|i| i.container == crate::media::Container::Ts)
}

/// The first presentation time of `path`'s first video stream as Tiephoid's
/// demuxer reports it (smallest time among the first packets: B-frames come
/// out of order).
#[cfg(windows)]
fn first_video_time(path: &Path) -> Option<f64> {
    let mut d = crate::media::open(path).ok()?;
    let v = d.info().video()?.index;
    let mut best: Option<f64> = None;
    let mut seen = 0;
    while seen < 32 {
        // (A short video ends before that many.)
        let Ok(Some(p)) = d.next_packet() else { break };
        if p.stream == v {
            best = Some(best.map_or(p.pts, |b: f64| b.min(p.pts)));
            seen += 1;
        }
    }
    best.or(Some(0.0))
}

/// What a reader's decoding thread sends: a frame (or the end, or an error),
/// or that a seek is done.
#[cfg(any(windows, target_os = "linux"))]
enum Msg {
    Frame(Result<Option<(f64, Frame, Option<Share>)>, String>),
    Seeked(Result<(), String>),
}

/// A reader decoding ahead on its own thread (a few frames), so the
/// graphics card works on the next frames while the caller uses this one.
#[cfg(any(windows, target_os = "linux"))]
struct Ahead {
    seek: std::sync::mpsc::Sender<f64>,
    rx: std::sync::mpsc::Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    /// The decoding thread, waited for when the reader closes.
    #[cfg(target_os = "linux")]
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Linux drivers crash if the program ends while a thread is still inside
/// them, so closing waits for the picture in work (Windows' readers may take a
/// second to close, and close on their own thread).
#[cfg(target_os = "linux")]
impl Drop for Ahead {
    fn drop(&mut self) {
        // Hanging up ends the thread, wherever it waits. (Not `cancel`: that is
        // the player's own, which may carry on with another reader.)
        self.seek = std::sync::mpsc::channel().0;
        self.rx = std::sync::mpsc::channel().1;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl Ahead {
    fn open(path: &Path, w: usize, h: usize, cancel: Arc<AtomicBool>, share: bool) -> Result<Ahead, String> {
        let (seek_tx, seek_rx) = std::sync::mpsc::channel::<f64>();
        let (tx, rx) = std::sync::mpsc::sync_channel::<Msg>(3);
        let (open_tx, open_rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let path = path.to_path_buf();
        let cancel_w = cancel.clone();
        let _thread = std::thread::Builder::new()
            .name("tiephoid-hwdec".into())
            .spawn(move || {
                // Opened here: the reader lives on this thread (its COM apartment).
                let mut reader = match sys::Reader::open(&path, share) {
                    Ok(r) => {
                        let _ = open_tx.send(Ok(()));
                        r
                    }
                    Err(e) => {
                        let _ = open_tx.send(Err(e));
                        return;
                    }
                };
                let mut idle = false;
                loop {
                    if cancel_w.load(Ordering::Relaxed) {
                        return;
                    }
                    // A seek first (waiting for one at the end of the stream / after an error).
                    let cmd = if idle {
                        // Timed wait so Player cancel can stop a parked reader.
                        match seek_rx.recv_timeout(std::time::Duration::from_millis(5)) {
                            Ok(t) => Some(t),
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                if cancel_w.load(Ordering::Relaxed) {
                                    return;
                                }
                                continue;
                            }
                            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => None,
                        }
                    } else {
                        seek_rx.try_recv().ok()
                    };
                    if idle && cmd.is_none() {
                        return; // (the reader was dropped)
                    }
                    if let Some(t) = cmd {
                        let r = reader.seek(t);
                        idle = r.is_err();
                        if tx.send(Msg::Seeked(r)).is_err() {
                            return;
                        }
                        continue;
                    }
                    let f = reader.next(w, h);
                    idle = !matches!(f, Ok(Some(_)));
                    // try_send loop so Drop/cancel can unblock when the queue is full.
                    let mut msg = Msg::Frame(f);
                    loop {
                        if cancel_w.load(Ordering::Relaxed) {
                            return;
                        }
                        match tx.try_send(msg) {
                            Ok(()) => break,
                            Err(std::sync::mpsc::TrySendError::Full(m)) => {
                                msg = m;
                                std::thread::sleep(std::time::Duration::from_millis(5));
                            }
                            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return,
                        }
                    }
                }
            })
            .map_err(|e| format!("couldn't start a decoding thread: {e}"))?;
        open_rx.recv().map_err(|_| "the decoding thread stopped".to_string())??;
        Ok(Ahead {
            seek: seek_tx,
            rx,
            cancel,
            #[cfg(target_os = "linux")]
            thread: Some(_thread),
        })
    }

    fn next(&mut self) -> Result<Option<(f64, Frame, Option<Share>)>, String> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("hardware reader cancelled".into());
            }
            match self.rx.recv_timeout(std::time::Duration::from_millis(5)) {
                Ok(Msg::Frame(f)) => return f,
                Ok(Msg::Seeked(_)) => {} // (a seek nobody waits for any more)
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the decoding thread stopped".into())
                }
            }
        }
    }

    fn seek(&mut self, t: f64) -> Result<(), String> {
        self.seek.send(t).map_err(|_| "the decoding thread stopped".to_string())?;
        // Frames decoded before the seek are dropped on the way.
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("hardware reader cancelled".into());
            }
            match self.rx.recv_timeout(std::time::Duration::from_millis(5)) {
                Ok(Msg::Seeked(r)) => return r,
                Ok(Msg::Frame(_)) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the decoding thread stopped".into())
                }
            }
        }
    }
}

impl HwReader {
    /// Open the first video stream of `path` for hardware decoding. Every frame
    /// comes out with its picture in memory (exports, thumbnails, key frames).
    pub fn open(path: &Path, width: usize, height: usize) -> Result<HwReader, String> {
        Self::open_with(path, width, height, Arc::new(AtomicBool::new(false)), false)
    }

    /// Same as [`open`], with a cancel flag the player Drop can flip so `next`
    /// returns promptly during a proxy / preview flush.
    pub fn open_cancel(
        path: &Path,
        width: usize,
        height: usize,
        cancel: Arc<AtomicBool>,
    ) -> Result<HwReader, String> {
        Self::open_with(path, width, height, cancel, true)
    }

    /// `share`: frames may stay on the graphics card (empty planes + a `Share`).
    fn open_with(path: &Path, width: usize, height: usize, cancel: Arc<AtomicBool>, share: bool) -> Result<HwReader, String> {
        if !ENABLED.load(Ordering::Relaxed) {
            return Err("hardware decoding is turned off in Preferences".into());
        }
        // Before starting MF: High 10 / 4:2:2 / 4:4:4 open then hang in ReadSample.
        reject_unsafe_h264(path)?;
        #[cfg(windows)]
        {
            let inner = Ahead::open(path, width, height, cancel.clone(), share)?;
            let mut r = HwReader { inner, shift: 0.0, late: is_transport(path), pending: None, cancel };
            // (A file it finds no picture in is one for our own decoder.)
            let (t, f, g) = r.inner.next()?.ok_or("the graphics card's decoder found no picture")?;
            let d = first_video_time(path).map_or(0.0, |ours| t - ours);
            if d.abs() > 1e-4 && d.abs() < 2.0 {
                r.shift = d;
            }
            r.pending = Some((t - r.shift, f, g));
            Ok(r)
        }
        // (Tiephoid's own demuxer gives the times: nothing to shift.)
        #[cfg(target_os = "linux")]
        {
            let inner = Ahead::open(path, width, height, cancel.clone(), share)?;
            Ok(HwReader { inner, shift: 0.0, pending: None, cancel })
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (path, width, height);
            let _ = (cancel, share);
            Err("hardware decoding is not available on this platform yet".into())
        }
    }

    /// Position so the next frames start at (or just before) `t` seconds
    /// (the nearest key frame before it; frames before `t` still come out).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.pending = None;
            #[cfg(windows)]
            if self.late {
                return self.seek_before(t);
            }
            self.inner.seek(t + self.shift)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = t;
            Err("unavailable".into())
        }
    }

    /// `seek` where Windows would begin too late: further back until a frame at
    /// or before `t` comes (the start of the file at the latest).
    #[cfg(windows)]
    fn seek_before(&mut self, t: f64) -> Result<(), String> {
        let mut back = 0.0;
        loop {
            let at = t + self.shift - back;
            // (Near the end it refuses.)
            let went = self.inner.seek(at);
            if at <= 0.0 {
                return went;
            }
            if let Ok(Some((ft, f, g))) = went.and_then(|()| self.inner.next()) {
                if ft - self.shift <= t + 1e-3 {
                    self.pending = Some((ft - self.shift, f, g));
                    return Ok(());
                }
            }
            if self.cancel.load(Ordering::Relaxed) {
                return Err("hardware reader cancelled".into());
            }
            back = back * 2.0 + 0.5;
        }
    }

    /// The next decoded frame in display order: (presentation time, frame, optional DX↔GL token).
    /// None at the end of the stream.
    #[cfg(any(windows, target_os = "linux"))]
    pub fn next(&mut self) -> Result<Option<(f64, Frame, Option<Share>)>, String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("hardware reader cancelled".into());
        }
        if let Some(f) = self.pending.take() {
            return Ok(Some(f));
        }
        Ok(self.inner.next()?.map(|(t, f, g)| (t - self.shift, f, g)))
    }

    /// The same (no hardware decoding here yet).
    #[cfg(not(any(windows, target_os = "linux")))]
    pub fn next(&mut self) -> Result<Option<(f64, Frame, Option<Share>)>, String> {
        Err("unavailable".into())
    }
}

impl Drop for HwReader {
    fn drop(&mut self) {
        // Drop any held frame before the MF reader closer thread runs (null-call
        // AV on proxy switch coincided with compositor still holding last frame).
        self.pending = None;
        // (`cancel` is left alone: it is the player's, which may be opening
        // another reader in this one's place. This one's thread ends by itself
        // once nobody listens to it.)
    }
}

/// Widen a Y row (u8 → u16). AVX2 does 16 samples per step when available.
#[inline(always)]
fn widen_y_row(dst: &mut [u16], src: &[u8]) {
    debug_assert_eq!(dst.len(), src.len());
    let mut i = 0;
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked; loads/stores stay inside `src` / `dst`.
        unsafe {
            use std::arch::x86_64::*;
            while i + 16 <= src.len() {
                let v = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
                let wide = _mm256_cvtepu8_epi16(v);
                _mm256_storeu_si256(dst.as_mut_ptr().add(i) as *mut __m256i, wide);
                i += 16;
            }
        }
    }
    while i < src.len() {
        dst[i] = src[i] as u16;
        i += 1;
    }
}

/// Split an NV12 UV row (U V U V …) into planar U and V as u16.
#[inline(always)]
fn split_uv_row(u: &mut [u16], v: &mut [u16], src: &[u8]) {
    debug_assert_eq!(u.len(), v.len());
    debug_assert!(src.len() >= 2 * u.len());
    let mut c = 0;
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked; each step reads 32 bytes (16 UV pairs) and
        // writes 16 U + 16 V samples.
        unsafe {
            use std::arch::x86_64::*;
            while c + 16 <= u.len() {
                let uv = _mm256_loadu_si256(src.as_ptr().add(2 * c) as *const __m256i);
                let even = _mm256_and_si256(uv, _mm256_set1_epi16(0x00ff));
                let odd = _mm256_srli_epi16(uv, 8);
                // even/odd are already u16 lanes in [0,255].
                _mm256_storeu_si256(u.as_mut_ptr().add(c) as *mut __m256i, even);
                _mm256_storeu_si256(v.as_mut_ptr().add(c) as *mut __m256i, odd);
                c += 16;
            }
        }
    }
    while c < u.len() {
        u[c] = src[2 * c] as u16;
        v[c] = src[2 * c + 1] as u16;
        c += 1;
    }
}

/// NV12 (the Y plane and the interleaved UV plane, rows `pitch` bytes apart)
/// to Tiephoid's 3-plane frame of w x h.
pub(super) fn nv12_to_frame(luma: &[u8], chroma: &[u8], pitch: usize, w: usize, h: usize) -> Frame {
    semi_planar_to_frame(luma, chroma, pitch, w, h, 8, &widen_y_row, &split_uv_row)
}

/// P010 (NV12's layout, 16-bit samples with the 10 used at the top) to a 10-bit frame.
#[cfg(any(target_os = "linux", test))]
pub(super) fn p010_to_frame(luma: &[u8], chroma: &[u8], pitch: usize, w: usize, h: usize) -> Frame {
    let y_row = |d: &mut [u16], s: &[u8]| {
        for (d, s) in d.iter_mut().zip(s.as_chunks::<2>().0) {
            *d = u16::from_le_bytes(*s) >> 6;
        }
    };
    let uv_row = |du: &mut [u16], dv: &mut [u16], s: &[u8]| {
        for ((u, v), s) in du.iter_mut().zip(dv).zip(s.as_chunks::<4>().0) {
            (*u, *v) = (u16::from_le_bytes([s[0], s[1]]) >> 6, u16::from_le_bytes([s[2], s[3]]) >> 6);
        }
    };
    semi_planar_to_frame(luma, chroma, pitch, w, h, 10, &y_row, &uv_row)
}

type YRow = dyn Fn(&mut [u16], &[u8]) + Sync;
type UvRow = dyn Fn(&mut [u16], &mut [u16], &[u8]) + Sync;

#[allow(clippy::too_many_arguments)]
fn semi_planar_to_frame(luma: &[u8], chroma: &[u8], pitch: usize, w: usize, h: usize, bit_depth: u8, y_row: &YRow, uv_row: &UvRow) -> Frame {
    let bytes = if bit_depth > 8 { 2 } else { 1 };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut y = vec![0u16; w * h];
    let (mut u, mut v) = (vec![0u16; cw * ch], vec![0u16; cw * ch]);
    // In bands of chroma rows (two luma rows each) on the workers: a 4K
    // frame is ~12 MB to widen.
    let band = ch.div_ceil(crate::media::pool::threads().max(1) * 2).max(1);
    let jobs: Vec<std::sync::Mutex<(usize, &mut [u16], &mut [u16], &mut [u16])>> = y
        .chunks_mut(2 * band * w)
        .zip(u.chunks_mut(band * cw).zip(v.chunks_mut(band * cw)))
        .enumerate()
        .map(|(k, (yy, (uu, vv)))| std::sync::Mutex::new((k * band, yy, uu, vv)))
        .collect();
    crate::media::pool::run(jobs.len(), &|k| {
        let mut g = jobs[k].lock().unwrap_or_else(|e| e.into_inner());
        let (r0, yy, uu, vv) = &mut *g;
        for (i, d) in yy.chunks_mut(w).enumerate() {
            let r = 2 * *r0 + i;
            y_row(d, &luma[r * pitch..r * pitch + w * bytes]);
        }
        for (i, (du, dv)) in uu.chunks_mut(cw).zip(vv.chunks_mut(cw)).enumerate() {
            let s = &chroma[(*r0 + i) * pitch..(*r0 + i) * pitch + 2 * cw * bytes];
            uv_row(du, dv, s);
        }
    });
    drop(jobs);
    Frame {
        planes: vec![
            Plane { data: y, stride: w, width: w, height: h },
            Plane { data: u, stride: cw, width: cw, height: ch },
            Plane { data: v, stride: cw, width: cw, height: ch },
        ],
        width: w,
        height: h,
        bit_depth,
        sub_x: true,
        sub_y: true,
    }
}

#[cfg(windows)]
mod win {
    #![allow(non_snake_case, clippy::upper_case_acronyms)]
    use std::path::Path;
    use std::ptr::null_mut;

    use super::super::mfcom::*;

    const GUID_NULL: GUID = guid(0, 0, 0, [0; 8]);
    const MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING: GUID = guid(0xfb394f3d, 0xccf1, 0x42ee, [0xbb, 0xb3, 0xf9, 0xb8, 0x45, 0xd5, 0x68, 0x1d]);
    const MF_SOURCE_READER_D3D_MANAGER: GUID = guid(0xec822da2, 0xe1e9, 0x4b29, [0xa0, 0xd8, 0x56, 0x3c, 0x71, 0x9f, 0x52, 0x69]);
    const MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING: GUID = guid(0x0f81da2c, 0xb537, 0x4672, [0xa8, 0xb2, 0xa6, 0x81, 0xb1, 0x73, 0x07, 0xa3]);
    const MF_MT_DEFAULT_STRIDE: GUID = guid(0x644b4e48, 0x1e02, 0x4516, [0xb0, 0xeb, 0xc0, 0x1c, 0xa9, 0xd4, 0x9a, 0xc6]);
    const IID_IMF2DBUFFER: GUID = guid(0x7dc9d5f9, 0x9ed9, 0x44ec, [0x9b, 0xbf, 0x06, 0x00, 0xbb, 0x58, 0x9f, 0xbb]);
    const FIRST_VIDEO_STREAM: u32 = 0xFFFF_FFFC;
    const ALL_STREAMS: u32 = 0xFFFF_FFFE;
    const READERF_ERROR: u32 = 0x1;
    const READERF_ENDOFSTREAM: u32 = 0x2;
    const READERF_CURRENTMEDIATYPECHANGED: u32 = 0x20;

    // IMFSourceReader slots.
    const SR_SET_STREAM_SELECTION: usize = 4;
    const SR_GET_CURRENT_MEDIA_TYPE: usize = 6;
    const SR_SET_CURRENT_MEDIA_TYPE: usize = 7;
    const SR_SET_CURRENT_POSITION: usize = 8;
    const SR_READ_SAMPLE: usize = 9;
    // IMFSample slots (after IMFAttributes' 33).
    const SAMPLE_GET_BUFFER_BY_INDEX: usize = 40;
    const SAMPLE_CONVERT_TO_CONTIGUOUS: usize = 41;
    // Mfobjects.idl: uuid(e7174cfa-1c9e-48b1-8866-626226bfc258) — not the
    // look-alike GUID that was previously wired (that QI always failed here).
    const IID_IMFDXGI_BUFFER: GUID = guid(0xe7174cfa, 0x1c9e, 0x48b1, [0x88, 0x66, 0x62, 0x62, 0x26, 0xbf, 0xc2, 0x58]);
    /// `MR_BUFFER_SERVICE` — alternate way to reach an `ID3D11Texture2D` from a sample buffer.
    const MR_BUFFER_SERVICE: GUID = guid(0xa562248c, 0x9ac6, 0x48d0, [0x9e, 0xe6, 0x3c, 0x27, 0x43, 0xcf, 0x4f, 0x0a]);
    // IMFDXGIBuffer after IUnknown: GetResource=3, GetSubresourceIndex=4.
    const DXGI_GET_RESOURCE: usize = 3;
    const DXGI_GET_SUBRESOURCE: usize = 4;

    #[link(name = "mf")]
    extern "system" {
        fn MFGetService(obj: P, guid_service: *const GUID, riid: *const GUID, ppv: *mut P) -> HRESULT;
    }
    // IMFMediaBuffer / IMF2DBuffer slots.
    const BUF_LOCK: usize = 3;
    const BUF_UNLOCK: usize = 4;
    const BUF2D_LOCK2D: usize = 3;
    const BUF2D_UNLOCK2D: usize = 4;
    // IMF2DBuffer2 (Windows 8+): IMF2DBuffer's seven methods after IUnknown's three, then Lock2DSize.
    const IID_IMF2DBUFFER2: GUID = guid(0x33ae5ea6, 0x4316, 0x436f, [0x8d, 0xdd, 0xd7, 0x3d, 0x22, 0xf8, 0x29, 0xec]);
    const BUF2D2_LOCK2DSIZE: usize = 10;

    /// PROPVARIANT (24 bytes on 64-bit): vt, reserved, value.
    #[repr(C)]
    struct PropVariant {
        vt: u16,
        r: [u16; 3],
        val: i64,
        pad: u64,
    }

    pub struct Reader {
        reader: P,
        /// Decoded surface size (may be padded beyond the display size).
        coded: (usize, usize),
        stride: Option<usize>,
        /// Frames may stay on the graphics card.
        share: bool,
    }

    // The reader is created and used on one worker thread at a time.
    // SAFETY: the COM reader pointer is exclusively owned here and released on Drop.
    unsafe impl Send for Reader {}

    impl Drop for Reader {
        /// Shutting a reader down takes Windows about a second (measured with
        /// HEVC and H.264). Outside a proxy flush that is done on a closer
        /// thread so thumbnails / clip changes don't wait. During
        /// [`super::set_sync_close`] the Release runs here (under HW_GATE) so a
        /// new open cannot race a deferred Release → ACCESS_VIOLATION at 0x0.
        fn drop(&mut self) {
            use std::sync::mpsc::{channel, Sender};
            use std::sync::{Mutex, OnceLock};
            let p = std::mem::replace(&mut self.reader, null_mut()) as usize;
            if p == 0 {
                return;
            }
            if super::sync_close() {
                let _gate = super::HW_GATE.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
                unsafe { release(p as P) };
                return;
            }
            static CLOSER: OnceLock<Mutex<Sender<usize>>> = OnceLock::new();
            let tx = CLOSER.get_or_init(|| {
                let (tx, rx) = channel::<usize>();
                std::thread::spawn(move || {
                    // The same (multithreaded) COM apartment the readers were made in.
                    // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
                    unsafe { CoInitializeEx(null_mut(), 0) };
                    for p in rx {
                        let _gate = super::HW_GATE.lock().unwrap_or_else(|e| e.into_inner());
                        // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
                        unsafe { release(p as P) };
                    }
                });
                Mutex::new(tx)
            });
            let sent = tx.lock().map(|t| t.send(p).is_ok()).unwrap_or(false);
            if !sent {
                let _gate = super::HW_GATE.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
                unsafe { release(p as P) };
            }
        }
    }

    impl Reader {
        /// Decoding on the graphics card (a Direct3D device for the decoder)
        /// when there is one; otherwise, or if that fails, as Windows can.
        pub fn open(path: &Path, share: bool) -> Result<Reader, String> {
            let _gate = super::HW_GATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(mgr) = dxgi_manager() {
                match Self::open_with(path, Some(mgr), share) {
                    Ok(r) => return Ok(r),
                    Err(e) => {
                        if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
                            eprintln!("dxgl: DXGI reader open failed ({e}); CPU fallback");
                        }
                    }
                }
            } else if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
                eprintln!("dxgl: no DXGI manager");
            }
            Self::open_with(path, None, share)
        }

        fn open_with(path: &Path, d3d: Option<P>, share: bool) -> Result<Reader, String> {
            use std::os::windows::ffi::OsStrExt;
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                // COM on this thread (S_FALSE / RPC_E_CHANGED_MODE are fine).
                CoInitializeEx(null_mut(), 0);
                check(MFStartup(0x0002_0070, 0), "MFStartup")?;
                let mut attrs: P = null_mut();
                check(MFCreateAttributes(&mut attrs, 3), "MFCreateAttributes")?;
                set_u32(attrs, &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                match d3d {
                    Some(mgr) => {
                        let hr_mgr = set_unknown(attrs, &MF_SOURCE_READER_D3D_MANAGER, mgr);
                        // Advanced VP is usually required with a D3D manager (MSDN). On some
                        // stacks (Intel Arc Source Reader) it still yields CPU IMF2DBuffer;
                        // TIEPHOID_DXGL_NO_ADV_VP=1 skips it so we can probe DXGI textures.
                        let skip_adv = std::env::var_os("TIEPHOID_DXGL_NO_ADV_VP").is_some();
                        let hr_adv = if skip_adv {
                            set_u32(attrs, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                        } else {
                            set_u32(attrs, &MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
                        };
                        if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
                            eprintln!(
                                "dxgl: set D3D_MANAGER hr={hr_mgr:#x} VP hr={hr_adv:#x} (advanced={})",
                                !skip_adv
                            );
                        }
                    }
                    // Lets the reader convert to NV12 when the decoder outputs something else.
                    None => {
                        set_u32(attrs, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
                    }
                }
                let url: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                let mut reader: P = null_mut();
                let hr = MFCreateSourceReaderFromURL(url.as_ptr(), attrs, &mut reader);
                release(attrs);
                check(hr, "opening the file with Media Foundation")?;
                let mut r = Reader { reader, coded: (0, 0), stride: None, share };
                let sel: unsafe extern "system" fn(P, u32, i32) -> HRESULT = method(reader, SR_SET_STREAM_SELECTION);
                sel(reader, ALL_STREAMS, 0);
                check(sel(reader, FIRST_VIDEO_STREAM, 1), "selecting the video stream")?;
                let mut mt: P = null_mut();
                check(MFCreateMediaType(&mut mt), "MFCreateMediaType")?;
                set_guid(mt, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_VIDEO);
                set_guid(mt, &MF_MT_SUBTYPE, &MF_VIDEO_FORMAT_NV12);
                let setmt: unsafe extern "system" fn(P, u32, *mut u32, P) -> HRESULT = method(reader, SR_SET_CURRENT_MEDIA_TYPE);
                let hr = setmt(reader, FIRST_VIDEO_STREAM, null_mut(), mt);
                release(mt);
                check(hr, "no decoder for this video (hardware or Windows)")?;
                r.refresh_type()?;
                Ok(r)
            }
        }

        // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
        unsafe fn refresh_type(&mut self) -> Result<(), String> {
            let get: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = method(self.reader, SR_GET_CURRENT_MEDIA_TYPE);
            let mut mt: P = null_mut();
            check(get(self.reader, FIRST_VIDEO_STREAM, &mut mt), "GetCurrentMediaType")?;
            let size = get_u64(mt, &MF_MT_FRAME_SIZE).unwrap_or(0);
            self.coded = ((size >> 32) as usize, (size & 0xFFFF_FFFF) as usize);
            self.stride = get_u32(mt, &MF_MT_DEFAULT_STRIDE).map(|s| s as i32).filter(|s| *s > 0).map(|s| s as usize);
            release(mt);
            Ok(())
        }

        pub fn seek(&mut self, t: f64) -> Result<(), String> {
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                let pv = PropVariant { vt: 20 /* VT_I8 */, r: [0; 3], val: (t.max(0.0) * 1e7) as i64, pad: 0 };
                let f: unsafe extern "system" fn(P, *const GUID, *const PropVariant) -> HRESULT = method(self.reader, SR_SET_CURRENT_POSITION);
                check(f(self.reader, &GUID_NULL, &pv), "seeking")
            }
        }

        pub fn next(&mut self, w: usize, h: usize) -> Result<Option<(f64, super::Frame, Option<super::super::dxgl::Nv12Token>)>, String> {
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                loop {
                    let read: unsafe extern "system" fn(P, u32, u32, *mut u32, *mut u32, *mut i64, *mut P) -> HRESULT =
                        method(self.reader, SR_READ_SAMPLE);
                    let (mut idx, mut flags, mut ts, mut sample) = (0u32, 0u32, 0i64, null_mut());
                    check(read(self.reader, FIRST_VIDEO_STREAM, 0, &mut idx, &mut flags, &mut ts, &mut sample), "reading a frame")?;
                    if flags & READERF_ERROR != 0 {
                        release(sample);
                        return Err("the decoder reported an error".into());
                    }
                    if flags & READERF_CURRENTMEDIATYPECHANGED != 0 {
                        self.refresh_type()?;
                    }
                    if sample.is_null() {
                        if flags & READERF_ENDOFSTREAM != 0 {
                            return Ok(None);
                        }
                        continue; // a gap / stream tick
                    }
                    let frame = self.sample_to_frame(sample, w, h);
                    release(sample);
                    return frame.map(|(f, g)| Some((ts as f64 / 1e7, f, g)));
                }
            }
        }

        /// Try Media Foundation DXGI buffer → DX↔GL share (no CPU widen). None = use CPU path.
        // SAFETY: sample is a live IMFSample on this thread.
        unsafe fn try_dxgi_gl(&self, sample: P, w: usize, h: usize) -> Option<(super::Frame, super::super::dxgl::Nv12Token)> {
            let trace = std::env::var_os("TIEPHOID_DXGL_TRACE").is_some();
            if !super::super::dxgl::bridge_ready() {
                if trace {
                    eprintln!("dxgl: bridge not ready");
                }
                return None;
            }
            let get_buf: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = method(sample, SAMPLE_GET_BUFFER_BY_INDEX);
            let mut buf: P = null_mut();
            if get_buf(sample, 0, &mut buf) < 0 || buf.is_null() {
                if trace {
                    eprintln!("dxgl: no sample buffer");
                }
                return None;
            }
            let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = method(buf, 0);
            let mut dxgi: P = null_mut();
            let qihr = qi(buf, &IID_IMFDXGI_BUFFER, &mut dxgi);
            let mut tex: P = null_mut();
            let mut slice = 0u32;
            let ok = if qihr >= 0 && !dxgi.is_null() {
                let get_res: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = method(dxgi, DXGI_GET_RESOURCE);
                let get_sub: unsafe extern "system" fn(P, *mut u32) -> HRESULT = method(dxgi, DXGI_GET_SUBRESOURCE);
                let ok = get_res(dxgi, &super::super::dxgl::iid_texture2d(), &mut tex) >= 0 && !tex.is_null();
                let _ = get_sub(dxgi, &mut slice);
                release(dxgi);
                ok
            } else {
                // Some stacks (seen on Arc with Source Reader) expose the texture via MFGetService
                // instead of IMFDXGIBuffer.
                let mut svc: P = null_mut();
                let hr_svc = MFGetService(buf, &MR_BUFFER_SERVICE, &super::super::dxgl::iid_texture2d(), &mut svc);
                if hr_svc >= 0 && !svc.is_null() {
                    if trace {
                        eprintln!("dxgl: texture via MFGetService(MR_BUFFER_SERVICE)");
                    }
                    tex = svc;
                    true
                } else {
                    if trace {
                        let mut b2d: P = null_mut();
                        let b2 = qi(buf, &IID_IMF2DBUFFER, &mut b2d);
                        if b2 >= 0 && !b2d.is_null() {
                            release(b2d);
                        }
                        eprintln!("dxgl: no DXGI texture (QI hr={qihr:#x}, MFGetService hr={hr_svc:#x}, IMF2DBuffer hr={b2:#x})");
                    }
                    false
                }
            };
            release(buf);
            if !ok {
                if !tex.is_null() {
                    release(tex);
                }
                return None;
            }
            let (cw, ch) = (self.coded.0.max(w), self.coded.1.max(h));
            let (dw, dh) = (w.min(cw) as u32, h.min(ch) as u32);
            let token = super::super::dxgl::import_nv12(tex, slice, dw, dh);
            release(tex);
            let Some(token) = token else {
                if trace {
                    eprintln!("dxgl: import_nv12 failed ({dw}x{dh} slice={slice})");
                }
                return None;
            };
            if trace {
                eprintln!("dxgl: share ok slot={} {dw}x{dh}", token.slot);
            }
            // Shell frame: dimensions only; `rgb()` materialises from the share when needed.
            let (ww, hh) = (dw as usize, dh as usize);
            let (uw, uh) = (ww.div_ceil(2), hh.div_ceil(2));
            let frame = super::Frame {
                planes: vec![
                    super::Plane { data: Vec::new(), stride: ww, width: ww, height: hh },
                    super::Plane { data: Vec::new(), stride: uw, width: uw, height: uh },
                    super::Plane { data: Vec::new(), stride: uw, width: uw, height: uh },
                ],
                width: ww,
                height: hh,
                bit_depth: 8,
                sub_x: true,
                sub_y: true,
            };
            Some((frame, token))
        }

        // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
        unsafe fn sample_to_frame(&self, sample: P, w: usize, h: usize) -> Result<(super::Frame, Option<super::super::dxgl::Nv12Token>), String> {
            if self.share {
                if let Some((f, t)) = self.try_dxgi_gl(sample, w, h) {
                    return Ok((f, Some(t)));
                }
            }
            let conv: unsafe extern "system" fn(P, *mut P) -> HRESULT = method(sample, SAMPLE_CONVERT_TO_CONTIGUOUS);
            let mut buf: P = null_mut();
            check(conv(sample, &mut buf), "reading the frame buffer")?;
            let (cw, ch) = (self.coded.0.max(w), self.coded.1.max(h));
            // Prefer the 2D buffer: it reports the real row pitch.
            let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = method(buf, 0);
            let mut b2d: P = null_mut();
            // Windows 8 and later: Lock2DSize also says where the buffer ends,
            // so the frame is read only if all of it is really there.
            let mut b2d2: P = null_mut();
            let out = if qi(buf, &IID_IMF2DBUFFER2, &mut b2d2) >= 0 && !b2d2.is_null() {
                let lock: unsafe extern "system" fn(P, u32, *mut *mut u8, *mut i32, *mut *mut u8, *mut u32) -> HRESULT = method(b2d2, BUF2D2_LOCK2DSIZE);
                let (mut p, mut pitch, mut start, mut len) = (null_mut(), 0i32, null_mut(), 0u32);
                let r = if lock(b2d2, 1 /* MF2DBuffer_LockFlags_Read */, &mut p, &mut pitch, &mut start, &mut len) >= 0 {
                    let pitch_u = pitch.max(0) as usize;
                    let need = pitch_u * ch * 3 / 2;
                    // From the first line to the buffer's end (lines going down: pitch > 0).
                    let avail = if p.is_null() || start.is_null() || pitch <= 0 || (p as usize) < (start as usize) { 0 } else { (start as usize + len as usize).saturating_sub(p as usize) };
                    let r = if need > 0 && need <= avail {
                        let data = std::slice::from_raw_parts(p, need);
                        Ok(super::nv12_to_frame(data, &data[pitch_u * ch..], pitch_u, w.min(cw), h.min(ch)))
                    } else {
                        Err(format!("the decoder's frame buffer is smaller than the frame ({avail} of {need} bytes)"))
                    };
                    let unlock: unsafe extern "system" fn(P) -> HRESULT = method(b2d2, BUF2D_UNLOCK2D);
                    unlock(b2d2);
                    r
                } else {
                    Err("could not lock the frame".to_string())
                };
                release(b2d2);
                r
            } else if qi(buf, &IID_IMF2DBUFFER, &mut b2d) >= 0 && !b2d.is_null() {
                let lock: unsafe extern "system" fn(P, *mut *mut u8, *mut i32) -> HRESULT = method(b2d, BUF2D_LOCK2D);
                let (mut p, mut pitch) = (null_mut(), 0i32);
                let r = if lock(b2d, &mut p, &mut pitch) >= 0 && pitch > 0 && !p.is_null() {
                    let pitch = pitch as usize;
                    let data = std::slice::from_raw_parts(p, pitch * ch * 3 / 2);
                    let f = super::nv12_to_frame(data, &data[pitch * ch..], pitch, w.min(cw), h.min(ch));
                    let unlock: unsafe extern "system" fn(P) -> HRESULT = method(b2d, BUF2D_UNLOCK2D);
                    unlock(b2d);
                    Ok(f)
                } else {
                    Err("could not lock the frame".to_string())
                };
                release(b2d);
                r
            } else {
                let lock: unsafe extern "system" fn(P, *mut *mut u8, *mut u32, *mut u32) -> HRESULT = method(buf, BUF_LOCK);
                let (mut p, mut max, mut cur) = (null_mut(), 0u32, 0u32);
                let r = if lock(buf, &mut p, &mut max, &mut cur) >= 0 && !p.is_null() {
                    let pitch = self.stride.unwrap_or(cw);
                    let rows = (cur as usize / pitch * 2 / 3).max(h);
                    let data = std::slice::from_raw_parts(p, cur as usize);
                    let r = if data.len() >= pitch * rows * 3 / 2 {
                        Ok(super::nv12_to_frame(data, &data[pitch * rows..], pitch, w.min(cw), h.min(rows)))
                    } else {
                        Err("frame buffer too small".to_string())
                    };
                    let unlock: unsafe extern "system" fn(P) -> HRESULT = method(buf, BUF_UNLOCK);
                    unlock(buf);
                    r
                } else {
                    Err("could not lock the frame".to_string())
                };
                r
            };
            release(buf);
            out.map(|f| (f, None))
        }
    }
}

/// One-shot DXGI frame on this thread (no Ahead worker) — for interop probes.
#[cfg(all(windows, test))]
pub fn decode_one_nv12_token(
    path: &Path,
    w: usize,
    h: usize,
) -> Result<Option<(Frame, crate::platform::dxgl::Nv12Token)>, String> {
    reject_unsafe_h264(path)?;
    let mut r = win::Reader::open(path, true)?;
    match r.next(w, h)? {
        Some((_t, f, Some(tok))) => Ok(Some((f, tok))),
        Some(_) => Ok(None),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn h264_hw_gate_allows_high_8bit_420() {
        // bench8.mp4 avcC (High 8-bit 4:2:0).
        let avcc = hex("01640028ffe1001b67640028acd940780227e5c044000003000400000300f03c60c65801000668eae08cb22cfdf8f800");
        assert!(super::h264_hw_supported(&avcc).is_ok());
    }

    #[test]
    fn h264_hw_gate_refuses_high10_and_hi422() {
        // h10_cabac.mp4 (High 10) and Hi422FREXT17 (High 4:2:2).
        let h10 = hex("016e000dffe10019676e000da6cd9416096c0440000003004000000c83c50a658001000668ebe1b2c8b0fdfafa00");
        let hi422 = hex("017a0028ffe10051677a0028b6d9464763b8ac4444a323b1dc5622225191d8ee2b11114222b373669a844566e6cd35088acdcd9a69444cd1b9bc57c9f93f9bf27c9e4e4cd251a4689c9ebe4fd7f27ebe4f5c9a9390078044c801004c68f98c38e5191d8ee2b111128c8ec771588889464763b8ac4445088acdcd9a6a11159b9b34d4222b373669a5113346e6f15f27e4fe6fc9f2793933494691a2727af93f5fc9faf93d726a4c00fefafa00");
        assert!(super::h264_hw_supported(&h10).unwrap_err().contains("10-bit"));
        assert!(super::h264_hw_supported(&hi422).unwrap_err().contains("4:2:0"));
    }

    /// Closing a reader must not stop the player it belongs to (one that
    /// failed is replaced by another).
    #[test]
    fn closing_a_reader_leaves_the_player_running() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/h264.mp4");
        let v = crate::media::probe(&path).unwrap().video().unwrap().clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // (Nothing to close on a PC without a decoder.)
        for _ in 0..2 {
            if let Ok(mut r) = super::HwReader::open_cancel(&path, v.width as usize, v.height as usize, cancel.clone()) {
                assert!(r.next().unwrap().is_some());
            }
            assert!(!cancel.load(std::sync::atomic::Ordering::SeqCst));
        }
    }

    /// A cut in a transport stream begins at the key frame before it, not
    /// after (Windows' own reader goes to the next one).
    #[cfg(windows)]
    #[test]
    fn transport_streams_begin_before_the_time_asked_for() {
        // (Key frames at 0 and 1 s.) tests/fixtures/codecs/HOW.md.
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/h264.ts");
        let v = crate::media::probe(&p).unwrap().video().unwrap().clone();
        // (No card, no reader: nothing to check.)
        let Ok(mut r) = super::HwReader::open(&p, v.width as usize, v.height as usize) else { return };
        for t in [0.0, 0.3, 0.75, 1.1, 0.5, 1.9] {
            r.seek(t).unwrap();
            let first = r.next().unwrap().map(|f| f.0);
            assert!(first.is_some_and(|f| f <= t + 1e-3 && f > t - 1.05), "{t}: {first:?}");
        }
    }

    /// Videos of a few pictures begin with their first one, at its time
    /// (Windows counts from elsewhere). Without a decoder: nothing to check.
    #[test]
    #[cfg(windows)]
    fn a_short_video_keeps_its_first_picture() {
        use super::*;
        for (name, codec) in [("h264.mp4", crate::media::Codec::H264), ("hevc.mp4", crate::media::Codec::Hevc)] {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs").join(name);
            let info = crate::media::probe(&p).unwrap();
            assert_eq!(info.streams[0].codec, codec);
            let Ok(mut r) = HwReader::open(&p, info.streams[0].width as usize, info.streams[0].height as usize) else { continue };
            let first = first_video_time(&p).unwrap();
            let got = r.next().unwrap().map(|f| f.0);
            assert!(got.is_some_and(|t| (t - first).abs() < 1e-3), "{name}: {got:?}, not {first}");
        }
    }

    #[test]
    fn p010_is_unpacked_to_ten_bits() {
        // 4 x 2, rows 12 bytes apart; samples 0.. shifted up as P010 holds them.
        let row = |v: [u16; 4]| [v.map(|x| (x << 6).to_le_bytes()).concat(), vec![0xFF; 4]].concat();
        let luma = [row([0, 1, 512, 1023]), row([4, 5, 6, 7])].concat();
        let f = super::p010_to_frame(&luma, &row([10, 900, 11, 901]), 12, 4, 2);
        assert_eq!((f.width, f.height, f.bit_depth), (4, 2, 10));
        assert_eq!(f.planes[0].data, [0, 1, 512, 1023, 4, 5, 6, 7]);
        assert_eq!((&f.planes[1].data[..], &f.planes[2].data[..]), (&[10, 11][..], &[900, 901][..]));
    }

    #[test]
    fn nv12_widen_matches_scalar() {
        let (w, h) = (33usize, 17usize);
        let pitch = 48;
        let rows = h;
        let mut src = vec![0u8; pitch * rows + pitch * h.div_ceil(2)];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i * 17 + 3) as u8;
        }
        let f = super::nv12_to_frame(&src, &src[pitch * rows..], pitch, w, h);
        assert_eq!(f.width, w);
        assert_eq!(f.height, h);
        assert_eq!(f.planes[0].data.len(), w * h);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(f.planes[0].data[y * w + x], src[y * pitch + x] as u16);
            }
        }
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let uv0 = pitch * rows;
        for r in 0..ch {
            for c in 0..cw {
                assert_eq!(f.planes[1].data[r * cw + c], src[uv0 + r * pitch + 2 * c] as u16);
                assert_eq!(f.planes[2].data[r * cw + c], src[uv0 + r * pitch + 2 * c + 1] as u16);
            }
        }
    }
}
