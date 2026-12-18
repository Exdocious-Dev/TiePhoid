// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio files through the operating system's decoders (Windows Media
//! Foundation): MP3, FLAC, WMA, ALAC, AIFF, AAC (.aac / .m4a) and whatever
//! else Windows can play. Decoded to 16-bit PCM at the file's own rate;
//! Tiephoid downmixes / resamples it. Raw COM, no crates.

use std::path::Path;

/// Duration (s), sample rate and channel count of the first audio stream.
pub fn probe(path: &Path) -> Result<(f64, u32, u16), String> {
    #[cfg(windows)]
    {
        win::probe(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("this audio format is not supported on this platform yet".into())
    }
}

/// Decode the `n`th audio stream (0 = the first) of a video file, for audio
/// formats Tiephoid has no decoder of its own for (Opus, Vorbis, AC-3 ...):
/// (rate, channels, interleaved i16).
pub fn decode_nth(path: &Path, n: usize, progress: &dyn Fn(f64)) -> Result<(u32, u16, Vec<i16>), String> {
    #[cfg(windows)]
    {
        win::decode_with(path, Some(n), progress)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, n, progress);
        Err("this audio format is not supported on this platform yet".into())
    }
}

/// Decode the whole first audio stream: (rate, channels, interleaved i16).
pub fn decode(path: &Path, progress: &dyn Fn(f64)) -> Result<(u32, u16, Vec<i16>), String> {
    #[cfg(windows)]
    {
        win::decode(path, progress)
    }
    #[cfg(not(windows))]
    {
        let _ = (path, progress);
        Err("this audio format is not supported on this platform yet".into())
    }
}

#[cfg(windows)]
mod win {
    use super::super::mfcom::*;
    use std::path::Path;
    use std::ptr::null_mut;

    const MF_MEDIA_TYPE_AUDIO: GUID = guid(0x73647561, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
    const MF_AUDIO_FORMAT_PCM: GUID = guid(0x00000001, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
    const MF_MT_AUDIO_NUM_CHANNELS: GUID = guid(0x37e48bf5, 0x645e, 0x4c5b, [0x89, 0xde, 0xad, 0xa9, 0xe2, 0x9b, 0x69, 0x6a]);
    const MF_MT_AUDIO_SAMPLES_PER_SECOND: GUID = guid(0x5faeeae7, 0x0290, 0x4c31, [0x9e, 0x8a, 0xc5, 0x34, 0xf6, 0x8d, 0x9d, 0xba]);
    const MF_MT_AUDIO_BITS_PER_SAMPLE: GUID = guid(0xf2deb57f, 0x40fa, 0x4764, [0xaa, 0x33, 0xed, 0x4f, 0x2d, 0x1f, 0xf6, 0x69]);
    const MF_PD_DURATION: GUID = guid(0x6c990d33, 0xbb8e, 0x477a, [0x85, 0x98, 0x0d, 0x5d, 0x96, 0xfc, 0xd8, 0x8a]);

    const FIRST_AUDIO_STREAM: u32 = 0xFFFF_FFFD;
    const ALL_STREAMS: u32 = 0xFFFF_FFFE;
    const MEDIA_SOURCE: u32 = 0xFFFF_FFFF;
    const READERF_ERROR: u32 = 0x1;
    const READERF_ENDOFSTREAM: u32 = 0x2;

    // IMFSourceReader slots.
    const SR_SET_STREAM_SELECTION: usize = 4;
    const SR_GET_NATIVE_MEDIA_TYPE: usize = 5;
    const ATTR_GET_GUID: usize = 10;
    const ATTR_DELETE_ITEM: usize = 19;
    const SR_GET_CURRENT_MEDIA_TYPE: usize = 6;
    const SR_SET_CURRENT_MEDIA_TYPE: usize = 7;
    const SR_READ_SAMPLE: usize = 9;
    const SR_GET_PRESENTATION_ATTRIBUTE: usize = 12;
    const SAMPLE_CONVERT_TO_CONTIGUOUS: usize = 41;
    const BUF_LOCK: usize = 3;
    const BUF_UNLOCK: usize = 4;

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        r: [u16; 3],
        val: u64,
        pad: u64,
    }

    struct Reader {
        r: P,
        rate: u32,
        channels: u16,
        /// The source reader's stream index (or FIRST_AUDIO_STREAM).
        stream: u32,
    }

    /// The source reader's index of the `n`th audio stream.
    // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
    unsafe fn nth_audio(r: P, n: usize) -> Option<u32> {
        let native: unsafe extern "system" fn(P, u32, u32, *mut P) -> HRESULT = method(r, SR_GET_NATIVE_MEDIA_TYPE);
        let mut seen = 0;
        for i in 0..64u32 {
            let mut t: P = null_mut();
            if native(r, i, 0, &mut t) < 0 {
                break; // past the last stream
            }
            let getg: unsafe extern "system" fn(P, *const GUID, *mut GUID) -> HRESULT = method(t, ATTR_GET_GUID);
            let mut g = GUID(0, 0, 0, [0; 8]);
            let ok = getg(t, &MF_MT_MAJOR_TYPE, &mut g) >= 0;
            release(t);
            if ok && g.0 == MF_MEDIA_TYPE_AUDIO.0 && g.1 == MF_MEDIA_TYPE_AUDIO.1 && g.2 == MF_MEDIA_TYPE_AUDIO.2 && g.3 == MF_MEDIA_TYPE_AUDIO.3 {
                if seen == n {
                    return Some(i);
                }
                seen += 1;
            }
        }
        None
    }

    impl Drop for Reader {
        fn drop(&mut self) {
            // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
            unsafe { release(self.r) };
        }
    }

    // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
    unsafe fn open(path: &Path) -> Result<Reader, String> {
        open_nth(path, None)
    }

    // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
    unsafe fn open_nth(path: &Path, nth: Option<usize>) -> Result<Reader, String> {
        use std::os::windows::ffi::OsStrExt;
        CoInitializeEx(null_mut(), 0);
        check(MFStartup(0x0002_0070, 0), "MFStartup")?;
        let url: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut r: P = null_mut();
        check(MFCreateSourceReaderFromURL(url.as_ptr(), null_mut(), &mut r), "Windows could not open this file")?;
        // Owns `r` from here: dropping it releases the reader exactly once.
        let mut reader = Reader { r, rate: 0, channels: 0, stream: FIRST_AUDIO_STREAM };
        if let Some(n) = nth {
            reader.stream = nth_audio(r, n).ok_or("Windows doesn't see that audio stream")?;
        }
        let stream = reader.stream;
        let sel: unsafe extern "system" fn(P, u32, i32) -> HRESULT = method(r, SR_SET_STREAM_SELECTION);
        sel(r, ALL_STREAMS, 0);
        check(sel(r, stream, 1), "no audio in this file")?;
        let mut mt: P = null_mut();
        check(MFCreateMediaType(&mut mt), "MFCreateMediaType")?;
        set_guid(mt, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_AUDIO);
        set_guid(mt, &MF_MT_SUBTYPE, &MF_AUDIO_FORMAT_PCM);
        set_u32(mt, &MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        let setmt: unsafe extern "system" fn(P, u32, *mut u32, P) -> HRESULT = method(r, SR_SET_CURRENT_MEDIA_TYPE);
        // Stereo from the decoder when it can (its own downmix: Dolby decoders
        // otherwise hand out 5.1 even for a stereo stream); else its channels.
        set_u32(mt, &MF_MT_AUDIO_NUM_CHANNELS, 2);
        let mut hr = setmt(r, stream, null_mut(), mt);
        if hr < 0 {
            let del: unsafe extern "system" fn(P, *const GUID) -> HRESULT = method(mt, ATTR_DELETE_ITEM);
            del(mt, &MF_MT_AUDIO_NUM_CHANNELS);
            hr = setmt(r, stream, null_mut(), mt);
        }
        release(mt);
        if std::env::var_os("TIEPHOID_HWAUDIO_DEBUG").is_some() {
            eprintln!("hwaudio: stream {stream} set to stereo: {}", hr >= 0);
        }
        check(hr, "Windows has no decoder for this audio format")?;
        let get: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = method(r, SR_GET_CURRENT_MEDIA_TYPE);
        let mut cur: P = null_mut();
        check(get(r, stream, &mut cur), "GetCurrentMediaType")?;
        let rate = get_u32(cur, &MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(0);
        let channels = get_u32(cur, &MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(0) as u16;
        let bits = get_u32(cur, &MF_MT_AUDIO_BITS_PER_SAMPLE).unwrap_or(16);
        release(cur);
        if std::env::var_os("TIEPHOID_HWAUDIO_DEBUG").is_some() {
            eprintln!("hwaudio: {rate} Hz, {channels} ch, {bits} bit");
        }
        if rate == 0 || channels == 0 || bits != 16 {
            return Err("unexpected decoded audio format".into());
        }
        reader.rate = rate;
        reader.channels = channels;
        Ok(reader)
    }

    // SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
    unsafe fn duration(r: &Reader) -> f64 {
        let f: unsafe extern "system" fn(P, u32, *const GUID, *mut PropVariant) -> HRESULT = method(r.r, SR_GET_PRESENTATION_ATTRIBUTE);
        let mut pv = PropVariant { vt: 0, r: [0; 3], val: 0, pad: 0 };
        if f(r.r, MEDIA_SOURCE, &MF_PD_DURATION, &mut pv) >= 0 && pv.vt == 21 {
            pv.val as f64 / 1e7
        } else {
            0.0
        }
    }

    pub fn probe(path: &Path) -> Result<(f64, u32, u16), String> {
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            let r = open(path)?;
            Ok((duration(&r), r.rate, r.channels))
        }
    }

    pub fn decode(path: &Path, progress: &dyn Fn(f64)) -> Result<(u32, u16, Vec<i16>), String> {
        decode_with(path, None, progress)
    }

    pub fn decode_with(path: &Path, nth: Option<usize>, progress: &dyn Fn(f64)) -> Result<(u32, u16, Vec<i16>), String> {
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            let r = open_nth(path, nth)?;
            let dur = duration(&r).max(0.001);
            let ch = r.channels as usize;
            let mut out: Vec<i16> = Vec::with_capacity((dur * r.rate as f64) as usize * ch + 4096);
            let read: unsafe extern "system" fn(P, u32, u32, *mut u32, *mut u32, *mut i64, *mut P) -> HRESULT = method(r.r, SR_READ_SAMPLE);
            loop {
                let (mut idx, mut flags, mut ts, mut sample) = (0u32, 0u32, 0i64, null_mut());
                check(read(r.r, r.stream, 0, &mut idx, &mut flags, &mut ts, &mut sample), "decoding audio")?;
                if flags & READERF_ERROR != 0 {
                    release(sample);
                    return Err("the audio decoder reported an error".into());
                }
                if !sample.is_null() {
                    // Back to back; a timestamp only counts for a real gap (> 10 ms),
                    // so rounding in the 100 ns timestamps can't insert clicks.
                    let at = ((ts.max(0) as f64 / 1e7) * r.rate as f64).round() as usize * ch;
                    if at > out.len() + (r.rate as usize / 100) * ch {
                        out.resize(at, 0);
                    }
                    let conv: unsafe extern "system" fn(P, *mut P) -> HRESULT = method(sample, SAMPLE_CONVERT_TO_CONTIGUOUS);
                    let mut buf: P = null_mut();
                    if conv(sample, &mut buf) >= 0 {
                        let lock: unsafe extern "system" fn(P, *mut *mut u8, *mut u32, *mut u32) -> HRESULT = method(buf, BUF_LOCK);
                        let (mut p, mut max, mut cur) = (null_mut(), 0u32, 0u32);
                        if lock(buf, &mut p, &mut max, &mut cur) >= 0 && !p.is_null() {
                            let s = std::slice::from_raw_parts(p as *const i16, cur as usize / 2);
                            // Audio before time zero (pre-roll, e.g. WMA) is dropped.
                            let skip = if ts < 0 { ((-ts) as f64 / 1e7 * r.rate as f64).round() as usize * ch } else { 0 };
                            out.extend_from_slice(&s[skip.min(s.len())..]);
                            let unlock: unsafe extern "system" fn(P) -> HRESULT = method(buf, BUF_UNLOCK);
                            unlock(buf);
                        }
                        release(buf);
                    }
                    release(sample);
                    progress((ts as f64 / 1e7 / dur).clamp(0.0, 1.0));
                }
                if flags & READERF_ENDOFSTREAM != 0 {
                    break;
                }
            }
            Ok((r.rate, r.channels, out))
        }
    }
}
