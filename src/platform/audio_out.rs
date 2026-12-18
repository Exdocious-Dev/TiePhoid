// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Audio output device: 16-bit interleaved stereo PCM.
//!
//! * Windows: winmm `waveOut` with a small ring of buffers.
//! * Linux: ALSA (`libasound.so.2`, the system audio API also provided by
//!   PulseAudio / PipeWire) loaded at runtime with dlopen, so Tiephoid still
//!   starts on machines without it (playback is then silent).

pub struct AudioOut {
    inner: imp::Out,
}

static DEVICE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Output devices by name (the system default is not listed: it's "").
pub fn devices() -> Vec<String> {
    imp::devices()
}

/// The device playback opens from now on ("" = the system default; a name
/// that is no longer there falls back to the default).
pub fn set_device(name: &str) {
    if let Ok(mut d) = DEVICE.lock() {
        *d = name.to_string();
    }
}

fn chosen_device() -> String {
    DEVICE.lock().map(|d| d.clone()).unwrap_or_default()
}

impl AudioOut {
    pub fn open(rate: u32) -> Result<AudioOut, String> {
        Ok(AudioOut { inner: imp::Out::open(rate)? })
    }
    /// Write interleaved stereo frames; blocks until the device accepts them.
    pub fn write(&mut self, frames: &[i16]) -> Result<(), String> {
        self.inner.write(frames)
    }
    /// Frames queued in the device but not yet heard (for A/V sync).
    pub fn latency_frames(&self) -> usize {
        self.inner.latency_frames()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn devices_are_listed_by_name() {
        let d = super::devices();
        eprintln!("output devices: {d:?}");
        assert!(d.iter().all(|n| !n.is_empty() && n.chars().all(|c| !c.is_control())), "{d:?}");
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    #[repr(C)]
    struct WaveFormatEx {
        format_tag: u16,
        channels: u16,
        samples_per_sec: u32,
        avg_bytes_per_sec: u32,
        block_align: u16,
        bits_per_sample: u16,
        cb_size: u16,
    }

    #[repr(C)]
    struct WaveHdr {
        data: *mut u8,
        buffer_length: u32,
        bytes_recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut WaveHdr,
        reserved: usize,
    }

    #[link(name = "winmm")]
    extern "system" {
        fn waveOutOpen(h: *mut *mut c_void, dev: u32, fmt: *const WaveFormatEx, cb: usize, inst: usize, flags: u32) -> u32;
        fn waveOutPrepareHeader(h: *mut c_void, hdr: *mut WaveHdr, size: u32) -> u32;
        fn waveOutUnprepareHeader(h: *mut c_void, hdr: *mut WaveHdr, size: u32) -> u32;
        fn waveOutWrite(h: *mut c_void, hdr: *mut WaveHdr, size: u32) -> u32;
        fn waveOutReset(h: *mut c_void) -> u32;
        fn waveOutClose(h: *mut c_void) -> u32;
        fn waveOutGetNumDevs() -> u32;
        fn waveOutGetDevCapsW(dev: usize, caps: *mut u8, size: u32) -> u32;
    }

    /// WAVEOUTCAPSW: mid, pid (u16 each), driver version (u32), name (32 UTF-16), then formats etc.
    pub fn devices() -> Vec<String> {
        // SAFETY: the waveOut handle and prepared headers are valid for this Out; buffers stay alive until WHDR_DONE.
        let n = unsafe { waveOutGetNumDevs() };
        (0..n as usize)
            .filter_map(|i| {
                let mut caps = [0u8; 84];
                // SAFETY: the waveOut handle and prepared headers are valid for this Out; buffers stay alive until WHDR_DONE.
                if unsafe { waveOutGetDevCapsW(i, caps.as_mut_ptr(), 84) } != 0 {
                    return None;
                }
                let name: Vec<u16> = caps[8..72].as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).take_while(|c| *c != 0).collect();
                Some(String::from_utf16_lossy(&name))
            })
            .collect()
    }

    const NBUF: usize = 4;
    const WHDR_DONE: u32 = 1;

    pub struct Out {
        h: *mut c_void,
        bufs: Vec<Vec<i16>>,
        /// Boxed so each header keeps its address while Windows holds a pointer to it.
        #[allow(clippy::vec_box)]
        hdrs: Vec<Box<WaveHdr>>,
        next: usize,
        frames_per_buf: usize,
    }

    // The handle is only used from the audio thread that owns `Out`.
    // SAFETY: the audio device handle is exclusively owned by this Out; API calls stay on the owning thread after open.
    unsafe impl Send for Out {}

    impl Out {
        pub fn open(rate: u32) -> Result<Out, String> {
            let fmt = WaveFormatEx {
                format_tag: 1, // PCM
                channels: 2,
                samples_per_sec: rate,
                avg_bytes_per_sec: rate * 4,
                block_align: 4,
                bits_per_sample: 16,
                cb_size: 0,
            };
            let mut h = std::ptr::null_mut();
            let want = super::chosen_device();
            let dev = if want.is_empty() { None } else { devices().iter().position(|d| *d == want) };
            // SAFETY: the waveOut handle and prepared headers are valid for this Out; buffers stay alive until WHDR_DONE.
            let mut r = unsafe { waveOutOpen(&mut h, dev.map_or(0xFFFF_FFFF /* WAVE_MAPPER */, |d| d as u32), &fmt, 0, 0, 0) };
            if r != 0 && dev.is_some() {
                // SAFETY: the waveOut handle and prepared headers are valid for this Out; buffers stay alive until WHDR_DONE.
                r = unsafe { waveOutOpen(&mut h, 0xFFFF_FFFF, &fmt, 0, 0, 0) };
            }
            if r != 0 {
                return Err(format!("waveOutOpen failed ({r})"));
            }
            Ok(Out { h, bufs: Vec::new(), hdrs: Vec::new(), next: 0, frames_per_buf: 0 })
        }

        pub fn write(&mut self, frames: &[i16]) -> Result<(), String> {
            let size = std::mem::size_of::<WaveHdr>() as u32;
            if self.hdrs.len() < NBUF {
                // Fill the ring first.
                self.frames_per_buf = frames.len() / 2;
                let mut b = frames.to_vec();
                let mut hdr = Box::new(WaveHdr {
                    data: b.as_mut_ptr() as *mut u8,
                    buffer_length: (b.len() * 2) as u32,
                    bytes_recorded: 0,
                    user: 0,
                    flags: 0,
                    loops: 0,
                    next: std::ptr::null_mut(),
                    reserved: 0,
                });
                // SAFETY: pointers and handles used here are valid for this call and owned by this module.
                unsafe {
                    waveOutPrepareHeader(self.h, &mut *hdr, size);
                    waveOutWrite(self.h, &mut *hdr, size);
                }
                self.bufs.push(b);
                self.hdrs.push(hdr);
                return Ok(());
            }
            let i = self.next;
            // Wait for this buffer to finish playing.
            let t0 = std::time::Instant::now();
            // SAFETY: the waveOut handle and prepared headers are valid for this Out; buffers stay alive until WHDR_DONE.
            while unsafe { std::ptr::read_volatile(&self.hdrs[i].flags) } & WHDR_DONE == 0 {
                if t0.elapsed().as_secs() > 2 {
                    return Err("audio device stalled".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            // SAFETY: the waveOut handle and prepared headers are valid for this Out; buffers stay alive until WHDR_DONE.
            unsafe { waveOutUnprepareHeader(self.h, &mut *self.hdrs[i], size) };
            self.bufs[i].clear();
            self.bufs[i].extend_from_slice(frames);
            let hdr = &mut self.hdrs[i];
            hdr.data = self.bufs[i].as_mut_ptr() as *mut u8;
            hdr.buffer_length = (self.bufs[i].len() * 2) as u32;
            hdr.flags = 0;
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                waveOutPrepareHeader(self.h, &mut **hdr, size);
                waveOutWrite(self.h, &mut **hdr, size);
            }
            self.next = (i + 1) % NBUF;
            Ok(())
        }

        pub fn latency_frames(&self) -> usize {
            self.hdrs.len().saturating_sub(1) * self.frames_per_buf
        }
    }

    impl Drop for Out {
        fn drop(&mut self) {
            let size = std::mem::size_of::<WaveHdr>() as u32;
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                waveOutReset(self.h);
                for h in &mut self.hdrs {
                    waveOutUnprepareHeader(self.h, &mut **h, size);
                }
                waveOutClose(self.h);
            }
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    use std::ffi::{c_char, c_int, c_long, c_uint, c_void, CString};

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }

    type OpenFn = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
    type SetParamsFn = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
    type WriteiFn = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong_t) -> c_long;
    type RecoverFn = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
    type CloseFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    #[allow(non_camel_case_types)]
    type c_ulong_t = std::ffi::c_ulong;

    pub struct Out {
        pcm: *mut c_void,
        writei: WriteiFn,
        recover: RecoverFn,
        close: CloseFn,
    }

    // SAFETY: the audio device handle is exclusively owned by this Out; API calls stay on the owning thread after open.
    unsafe impl Send for Out {}

    // SAFETY: library and symbol names are nul-terminated; returned function pointers match the declared signatures.
    unsafe fn sym<T>(lib: *mut c_void, name: &str) -> Result<T, String> {
        let c = CString::new(name).unwrap();
        let p = dlsym(lib, c.as_ptr());
        if p.is_null() {
            return Err(format!("libasound: missing {name}"));
        }
        Ok(std::mem::transmute_copy(&p))
    }

    fn lib() -> Option<*mut c_void> {
        let name = CString::new("libasound.so.2").unwrap();
        // SAFETY: library and symbol names are nul-terminated; returned function pointers match the declared signatures.
        let lib = unsafe { dlopen(name.as_ptr(), 2 /* RTLD_NOW */) };
        (!lib.is_null()).then_some(lib)
    }

    /// Playback devices from ALSA's hints, as "description [name]" (the
    /// system's "default" is "", not listed; nor "null").
    pub fn devices() -> Vec<String> {
        type HintFn = unsafe extern "C" fn(c_int, *const c_char, *mut *mut *mut c_void) -> c_int;
        type GetFn = unsafe extern "C" fn(*const c_void, *const c_char) -> *mut c_char;
        type FreeHintFn = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
        #[link(name = "c")]
        extern "C" {
            fn free(p: *mut c_void);
        }
        let mut out = Vec::new();
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            let Some(lib) = lib() else { return out };
            let (Ok(hint), Ok(get), Ok(free_hint)) = (sym::<HintFn>(lib, "snd_device_name_hint"), sym::<GetFn>(lib, "snd_device_name_get_hint"), sym::<FreeHintFn>(lib, "snd_device_name_free_hint")) else { return out };
            let mut hints: *mut *mut c_void = std::ptr::null_mut();
            let pcm = CString::new("pcm").unwrap();
            if hint(-1, pcm.as_ptr(), &mut hints) < 0 || hints.is_null() {
                return out;
            }
            let take = |h: *const c_void, what: &str| -> Option<String> {
                let k = CString::new(what).ok()?;
                let p = get(h, k.as_ptr());
                if p.is_null() {
                    return None;
                }
                let v = std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned();
                free(p as *mut c_void);
                Some(v)
            };
            let mut i = 0;
            loop {
                let h = *hints.add(i);
                if h.is_null() {
                    break;
                }
                i += 1;
                let Some(name) = take(h, "NAME") else { continue };
                // (IOID: none = both ways, "Output", or "Input" = capture only.)
                if take(h, "IOID").is_some_and(|io| io == "Input") || name == "null" || name == "default" {
                    continue;
                }
                let desc = take(h, "DESC").map(|d| d.lines().next().unwrap_or("").trim().to_string()).unwrap_or_default();
                let shown = if desc.is_empty() { format!("[{name}]") } else { format!("{desc} [{name}]") };
                if !out.contains(&shown) {
                    out.push(shown);
                }
            }
            free_hint(hints);
        }
        out
    }

    /// The ALSA name in a listed device ("description [name]" -> name).
    pub(super) fn alsa_name(shown: &str) -> Option<&str> {
        let (a, b) = (shown.rfind('[')?, shown.rfind(']')?);
        (b > a + 1).then(|| &shown[a + 1..b])
    }

    impl Out {
        pub fn open(rate: u32) -> Result<Out, String> {
            let chosen = super::chosen_device();
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                let Some(lib) = lib() else { return Err("ALSA (libasound.so.2) not available".into()) };
                let open: OpenFn = sym(lib, "snd_pcm_open")?;
                let set: SetParamsFn = sym(lib, "snd_pcm_set_params")?;
                let mut pcm = std::ptr::null_mut();
                // The chosen device, else (gone, busy) the system's default.
                let want = alsa_name(&chosen).filter(|_| !chosen.is_empty());
                let opened = want.is_some_and(|n| {
                    let dev = CString::new(n).unwrap_or_default();
                    open(&mut pcm, dev.as_ptr(), 0 /* PLAYBACK */, 0) >= 0
                });
                if !opened {
                    let dev = CString::new("default").unwrap();
                    if open(&mut pcm, dev.as_ptr(), 0 /* PLAYBACK */, 0) < 0 {
                        return Err("snd_pcm_open failed".into());
                    }
                }
                // S16_LE = 2, RW_INTERLEAVED = 3, 2 channels, soft resample, 80 ms
                if set(pcm, 2, 3, 2, rate, 1, 80_000) < 0 {
                    return Err("snd_pcm_set_params failed".into());
                }
                Ok(Out { pcm, writei: sym(lib, "snd_pcm_writei")?, recover: sym(lib, "snd_pcm_recover")?, close: sym(lib, "snd_pcm_close")? })
            }
        }

        pub fn write(&mut self, frames: &[i16]) -> Result<(), String> {
            let mut off = 0;
            let total = frames.len() / 2;
            while off < total {
                // SAFETY: ALSA pcm handle is open; frame pointer/length describe valid interleaved samples.
                let n = unsafe { (self.writei)(self.pcm, frames[off * 2..].as_ptr() as *const c_void, (total - off) as c_ulong_t) };
                if n < 0 {
                    // SAFETY: ALSA pcm handle is open; frame pointer/length describe valid interleaved samples.
                    if unsafe { (self.recover)(self.pcm, n as c_int, 1) } < 0 {
                        return Err("ALSA write failed".into());
                    }
                } else {
                    off += n as usize;
                }
            }
            Ok(())
        }

        pub fn latency_frames(&self) -> usize {
            (80_000u64 * 48 / 1000) as usize // configured latency (approx.)
        }
    }

    impl Drop for Out {
        fn drop(&mut self) {
            // SAFETY: ALSA pcm handle is open; frame pointer/length describe valid interleaved samples.
            unsafe { (self.close)(self.pcm) };
        }
    }
}

#[cfg(all(test, unix, not(target_os = "macos")))]
mod alsa_tests {
    #[test]
    fn listed_devices_give_their_alsa_names() {
        assert_eq!(super::imp::alsa_name("HDA Intel PCH, ALC295 Analog [sysdefault:CARD=PCH]"), Some("sysdefault:CARD=PCH"));
        assert_eq!(super::imp::alsa_name("[pulse]"), Some("pulse"));
        assert_eq!(super::imp::alsa_name("Speakers"), None);
        // Whatever this machine has: each listed one names a device.
        for d in super::devices() {
            assert!(super::imp::alsa_name(&d).is_some(), "{d}");
        }
    }
}
