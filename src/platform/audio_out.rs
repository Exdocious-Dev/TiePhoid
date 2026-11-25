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
        let n = unsafe { waveOutGetNumDevs() };
        (0..n as usize)
            .filter_map(|i| {
                let mut caps = [0u8; 84];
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
            let mut r = unsafe { waveOutOpen(&mut h, dev.map_or(0xFFFF_FFFF /* WAVE_MAPPER */, |d| d as u32), &fmt, 0, 0, 0) };
            if r != 0 && dev.is_some() {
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
            while unsafe { std::ptr::read_volatile(&self.hdrs[i].flags) } & WHDR_DONE == 0 {
                if t0.elapsed().as_secs() > 2 {
                    return Err("audio device stalled".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            unsafe { waveOutUnprepareHeader(self.h, &mut *self.hdrs[i], size) };
            self.bufs[i].clear();
            self.bufs[i].extend_from_slice(frames);
            let hdr = &mut self.hdrs[i];
            hdr.data = self.bufs[i].as_mut_ptr() as *mut u8;
            hdr.buffer_length = (self.bufs[i].len() * 2) as u32;
            hdr.flags = 0;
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

    unsafe impl Send for Out {}

    unsafe fn sym<T>(lib: *mut c_void, name: &str) -> Result<T, String> {
        let c = CString::new(name).unwrap();
        let p = dlsym(lib, c.as_ptr());
        if p.is_null() {
            return Err(format!("libasound: missing {name}"));
        }
        Ok(std::mem::transmute_copy(&p))
    }

    /// ALSA's own "default" is the system's choice; listing named devices comes later.
    pub fn devices() -> Vec<String> {
        Vec::new()
    }

    impl Out {
        pub fn open(rate: u32) -> Result<Out, String> {
            let _ = super::chosen_device(); // read for its side effect of loading the device choice
            unsafe {
                let name = CString::new("libasound.so.2").unwrap();
                let lib = dlopen(name.as_ptr(), 2 /* RTLD_NOW */);
                if lib.is_null() {
                    return Err("ALSA (libasound.so.2) not available".into());
                }
                let open: OpenFn = sym(lib, "snd_pcm_open")?;
                let set: SetParamsFn = sym(lib, "snd_pcm_set_params")?;
                let mut pcm = std::ptr::null_mut();
                let dev = CString::new("default").unwrap();
                if open(&mut pcm, dev.as_ptr(), 0 /* PLAYBACK */, 0) < 0 {
                    return Err("snd_pcm_open failed".into());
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
                let n = unsafe { (self.writei)(self.pcm, frames[off * 2..].as_ptr() as *const c_void, (total - off) as c_ulong_t) };
                if n < 0 {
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
            unsafe { (self.close)(self.pcm) };
        }
    }
}
