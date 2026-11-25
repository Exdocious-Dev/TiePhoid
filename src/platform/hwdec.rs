//! Hardware video decoding through the operating system (optional fast path).
//!
//! Windows: Media Foundation's source reader with hardware transforms enabled
//! (the GPU's own decoder, e.g. AV1 / H.264 on Intel Arc), called through raw
//! COM vtables - no crates. Frames come back decoded, in display order, as
//! NV12 and are converted to Tiephoid's planar `Frame`.
//!
//! Elsewhere `HwReader::open` reports "not available" and callers fall back to
//! Tiephoid's own decoders.

use crate::media::av1_decode::{Frame, Plane};
use std::path::Path;

/// Hardware decoding switch (Preferences > Performance).
static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub struct HwReader {
    #[cfg(windows)]
    inner: win::Reader,
    /// Display size (cropped).
    pub width: usize,
    pub height: usize,
    /// Windows' time minus Tiephoid's for the same picture: Media Foundation
    /// ignores MP4 edit lists (an H.264 file with B-frames came out one frame
    /// late), so its times are moved onto the demuxer's (= ffmpeg's).
    shift: f64,
    /// The first frame, read at open to measure `shift`.
    pending: Option<(f64, Frame)>,
}

/// The first presentation time of `path`'s first video stream as Tiephoid's
/// demuxer reports it (smallest time among the first packets: B-frames come
/// out of order).
fn first_video_time(path: &Path) -> Option<f64> {
    let mut d = crate::media::open(path).ok()?;
    let v = d.info().video()?.index;
    let mut best: Option<f64> = None;
    let mut seen = 0;
    while seen < 32 {
        let p = d.next_packet().ok()??;
        if p.stream == v {
            best = Some(best.map_or(p.pts, |b: f64| b.min(p.pts)));
            seen += 1;
        }
    }
    best.or(Some(0.0))
}

impl HwReader {
    /// Open the first video stream of `path` for hardware decoding.
    pub fn open(path: &Path, width: usize, height: usize) -> Result<HwReader, String> {
        if !ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("hardware decoding is turned off in Preferences".into());
        }
        #[cfg(windows)]
        {
            let inner = win::Reader::open(path)?;
            let mut r = HwReader { inner, width, height, shift: 0.0, pending: None };
            if let (Ok(Some((t, f))), Some(ours)) = (r.inner.next(width, height), first_video_time(path)) {
                let d = t - ours;
                if d.abs() > 1e-4 && d.abs() < 2.0 {
                    r.shift = d;
                }
                r.pending = Some((t - r.shift, f));
            }
            Ok(r)
        }
        #[cfg(not(windows))]
        {
            let _ = (path, width, height);
            Err("hardware decoding is not available on this platform yet".into())
        }
    }

    /// Position so the next frames start at (or just before) `t` seconds
    /// (the nearest key frame before it; frames before `t` still come out).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        #[cfg(windows)]
        {
            self.pending = None;
            self.inner.seek(t + self.shift)
        }
        #[cfg(not(windows))]
        {
            let _ = t;
            Err("unavailable".into())
        }
    }

    /// The next decoded frame in display order: (presentation time, frame).
    /// None at the end of the stream.
    pub fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        #[cfg(windows)]
        {
            if let Some(f) = self.pending.take() {
                return Ok(Some(f));
            }
            let (w, h) = (self.width, self.height);
            Ok(self.inner.next(w, h)?.map(|(t, f)| (t - self.shift, f)))
        }
        #[cfg(not(windows))]
        {
            Err("unavailable".into())
        }
    }
}

/// NV12 (Y plane, then interleaved UV) to Tiephoid's 3-plane frame, cropped to w x h.
fn nv12_to_frame(src: &[u8], pitch: usize, rows: usize, w: usize, h: usize) -> Frame {
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let mut y = vec![0u16; w * h];
    for r in 0..h {
        let s = &src[r * pitch..r * pitch + w];
        for (d, v) in y[r * w..r * w + w].iter_mut().zip(s) {
            *d = *v as u16;
        }
    }
    let uv0 = pitch * rows;
    let (mut u, mut v) = (vec![0u16; cw * ch], vec![0u16; cw * ch]);
    for r in 0..ch {
        let s = &src[uv0 + r * pitch..uv0 + r * pitch + 2 * cw];
        for c in 0..cw {
            u[r * cw + c] = s[2 * c] as u16;
            v[r * cw + c] = s[2 * c + 1] as u16;
        }
    }
    Frame {
        planes: vec![
            Plane { data: y, stride: w, width: w, height: h },
            Plane { data: u, stride: cw, width: cw, height: ch },
            Plane { data: v, stride: cw, width: cw, height: ch },
        ],
        width: w,
        height: h,
        bit_depth: 8,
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
    const SAMPLE_CONVERT_TO_CONTIGUOUS: usize = 41;
    // IMFMediaBuffer / IMF2DBuffer slots.
    const BUF_LOCK: usize = 3;
    const BUF_UNLOCK: usize = 4;
    const BUF2D_LOCK2D: usize = 3;
    const BUF2D_UNLOCK2D: usize = 4;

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
    }

    // The reader is created and used on one worker thread at a time.
    unsafe impl Send for Reader {}

    impl Drop for Reader {
        /// Shutting a reader down takes Windows about a second (measured with
        /// HEVC and H.264), so it's done on a closer thread: thumbnails, clip
        /// changes and exports don't wait for it.
        fn drop(&mut self) {
            use std::sync::mpsc::{channel, Sender};
            use std::sync::{Mutex, OnceLock};
            static CLOSER: OnceLock<Mutex<Sender<usize>>> = OnceLock::new();
            let tx = CLOSER.get_or_init(|| {
                let (tx, rx) = channel::<usize>();
                std::thread::spawn(move || {
                    // The same (multithreaded) COM apartment the readers were made in.
                    unsafe { CoInitializeEx(null_mut(), 0) };
                    for p in rx {
                        unsafe { release(p as P) };
                    }
                });
                Mutex::new(tx)
            });
            let p = std::mem::replace(&mut self.reader, null_mut()) as usize;
            if p != 0 {
                let sent = tx.lock().map(|t| t.send(p).is_ok()).unwrap_or(false);
                if !sent {
                    unsafe { release(p as P) };
                }
            }
        }
    }

    impl Reader {
        pub fn open(path: &Path) -> Result<Reader, String> {
            use std::os::windows::ffi::OsStrExt;
            unsafe {
                // COM on this thread (S_FALSE / RPC_E_CHANGED_MODE are fine).
                CoInitializeEx(null_mut(), 0);
                check(MFStartup(0x0002_0070, 0), "MFStartup")?;
                let mut attrs: P = null_mut();
                check(MFCreateAttributes(&mut attrs, 2), "MFCreateAttributes")?;
                set_u32(attrs, &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
                // Lets the reader convert to NV12 when the decoder outputs something else.
                set_u32(attrs, &MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);
                let url: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                let mut reader: P = null_mut();
                let hr = MFCreateSourceReaderFromURL(url.as_ptr(), attrs, &mut reader);
                release(attrs);
                check(hr, "opening the file with Media Foundation")?;
                let mut r = Reader { reader, coded: (0, 0), stride: None };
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
            unsafe {
                let pv = PropVariant { vt: 20 /* VT_I8 */, r: [0; 3], val: (t.max(0.0) * 1e7) as i64, pad: 0 };
                let f: unsafe extern "system" fn(P, *const GUID, *const PropVariant) -> HRESULT = method(self.reader, SR_SET_CURRENT_POSITION);
                check(f(self.reader, &GUID_NULL, &pv), "seeking")
            }
        }

        pub fn next(&mut self, w: usize, h: usize) -> Result<Option<(f64, super::Frame)>, String> {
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
                    return frame.map(|f| Some((ts as f64 / 1e7, f)));
                }
            }
        }

        unsafe fn sample_to_frame(&self, sample: P, w: usize, h: usize) -> Result<super::Frame, String> {
            let conv: unsafe extern "system" fn(P, *mut P) -> HRESULT = method(sample, SAMPLE_CONVERT_TO_CONTIGUOUS);
            let mut buf: P = null_mut();
            check(conv(sample, &mut buf), "reading the frame buffer")?;
            let (cw, ch) = (self.coded.0.max(w), self.coded.1.max(h));
            // Prefer the 2D buffer: it reports the real row pitch.
            let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = method(buf, 0);
            let mut b2d: P = null_mut();
            let out = if qi(buf, &IID_IMF2DBUFFER, &mut b2d) >= 0 && !b2d.is_null() {
                let lock: unsafe extern "system" fn(P, *mut *mut u8, *mut i32) -> HRESULT = method(b2d, BUF2D_LOCK2D);
                let (mut p, mut pitch) = (null_mut(), 0i32);
                let r = if lock(b2d, &mut p, &mut pitch) >= 0 && pitch > 0 {
                    let pitch = pitch as usize;
                    let data = std::slice::from_raw_parts(p, pitch * ch * 3 / 2);
                    let f = super::nv12_to_frame(data, pitch, ch, w.min(cw), h.min(ch));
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
                let r = if lock(buf, &mut p, &mut max, &mut cur) >= 0 {
                    let pitch = self.stride.unwrap_or(cw);
                    let rows = (cur as usize / pitch * 2 / 3).max(h);
                    let data = std::slice::from_raw_parts(p, cur as usize);
                    let r = if data.len() >= pitch * rows * 3 / 2 {
                        Ok(super::nv12_to_frame(data, pitch, rows, w.min(cw), h.min(rows)))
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
            out
        }
    }
}
