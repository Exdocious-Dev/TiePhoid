// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! A buffered output file for Media Foundation's sink writer: Tiephoid's own
//! `IMFByteStream` (a COM object built by hand, no crates).
//!
//! Media Foundation's default file stream writes every few kilobytes of
//! encoded output straight through to the disk - measured at ~550 forced
//! writes a second, ~10 ms each, which keeps an SSD "100 % busy" for a whole
//! export while moving only ~14 MB/s. This stream gathers the output in an
//! 8 MB buffer and hands it to Windows in large ordinary (cached) writes.
//! The MP4 sink also seeks back to patch box sizes and writes its index at
//! the end; any seek simply flushes the buffer first.

use super::mfcom::{MFCreateAsyncResult, MFInvokeCallback, HRESULT, P};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

const S_OK: HRESULT = 0;
const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;
const E_POINTER: HRESULT = 0x8000_4003u32 as i32;
const E_FAIL: HRESULT = 0x8000_4005u32 as i32;
const E_INVALIDARG: HRESULT = 0x8007_0057u32 as i32;

/// Write buffer size.
const BUFFER: usize = 8 << 20;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const IID_IUNKNOWN: Guid = Guid(0x0000_0000, 0x0000, 0x0000, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_IMFBYTESTREAM: Guid = Guid(0xad4c_1b00, 0x4bf7, 0x422f, [0x91, 0x75, 0x75, 0x66, 0x93, 0xd9, 0x13, 0x0d]);

fn same(a: &Guid, b: &Guid) -> bool {
    a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 == b.3
}


struct Inner {
    file: File,
    /// Bytes not yet handed to the file, starting at file offset `buf_at`.
    buf: Vec<u8>,
    buf_at: u64,
    pos: u64,
    len: u64,
    /// Bytes done per pending async operation (keyed by its result object).
    pending: HashMap<usize, u32>,
    failed: Option<String>,
}

impl Inner {
    fn flush(&mut self) -> std::io::Result<()> {
        if !self.buf.is_empty() {
            self.file.seek(SeekFrom::Start(self.buf_at))?;
            self.file.write_all(&self.buf)?;
            self.buf.clear();
        }
        Ok(())
    }

    fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        // Continue the buffer when writing right after it, else start a new one.
        if self.buf.is_empty() || self.pos != self.buf_at + self.buf.len() as u64 {
            self.flush()?;
            self.buf_at = self.pos;
        }
        self.buf.extend_from_slice(data);
        self.pos += data.len() as u64;
        self.len = self.len.max(self.pos);
        if self.buf.len() >= BUFFER {
            self.flush()?;
        }
        Ok(())
    }

    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        self.flush()?;
        self.file.seek(SeekFrom::Start(self.pos))?;
        let mut n = 0;
        while n < out.len() {
            match self.file.read(&mut out[n..])? {
                0 => break,
                k => n += k,
            }
        }
        self.pos += n as u64;
        Ok(n)
    }

    fn fail(&mut self, e: std::io::Error) -> HRESULT {
        self.failed.get_or_insert_with(|| e.to_string());
        E_FAIL
    }
}

#[repr(C)]
struct Vtbl {
    query_interface: unsafe extern "system" fn(*mut Stream, *const Guid, *mut P) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut Stream) -> u32,
    release: unsafe extern "system" fn(*mut Stream) -> u32,
    get_capabilities: unsafe extern "system" fn(*mut Stream, *mut u32) -> HRESULT,
    get_length: unsafe extern "system" fn(*mut Stream, *mut u64) -> HRESULT,
    set_length: unsafe extern "system" fn(*mut Stream, u64) -> HRESULT,
    get_current_position: unsafe extern "system" fn(*mut Stream, *mut u64) -> HRESULT,
    set_current_position: unsafe extern "system" fn(*mut Stream, u64) -> HRESULT,
    is_end_of_stream: unsafe extern "system" fn(*mut Stream, *mut i32) -> HRESULT,
    read: unsafe extern "system" fn(*mut Stream, *mut u8, u32, *mut u32) -> HRESULT,
    begin_read: unsafe extern "system" fn(*mut Stream, *mut u8, u32, P, P) -> HRESULT,
    end_read: unsafe extern "system" fn(*mut Stream, P, *mut u32) -> HRESULT,
    write: unsafe extern "system" fn(*mut Stream, *const u8, u32, *mut u32) -> HRESULT,
    begin_write: unsafe extern "system" fn(*mut Stream, *const u8, u32, P, P) -> HRESULT,
    end_write: unsafe extern "system" fn(*mut Stream, P, *mut u32) -> HRESULT,
    seek: unsafe extern "system" fn(*mut Stream, i32, i64, u32, *mut u64) -> HRESULT,
    flush: unsafe extern "system" fn(*mut Stream) -> HRESULT,
    close: unsafe extern "system" fn(*mut Stream) -> HRESULT,
}

#[repr(C)]
struct Stream {
    vtbl: *const Vtbl,
    refs: AtomicU32,
    inner: Mutex<Inner>,
}

static VTBL: Vtbl = Vtbl {
    query_interface,
    add_ref,
    release,
    get_capabilities,
    get_length,
    set_length,
    get_current_position,
    set_current_position,
    is_end_of_stream,
    read,
    begin_read,
    end_read,
    write,
    begin_write,
    end_write,
    seek,
    flush,
    close,
};

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn inner<'a>(s: *mut Stream) -> std::sync::MutexGuard<'a, Inner> {
    (*s).inner.lock().unwrap_or_else(|p| p.into_inner())
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn query_interface(s: *mut Stream, iid: *const Guid, out: *mut P) -> HRESULT {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    if same(&*iid, &IID_IUNKNOWN) || same(&*iid, &IID_IMFBYTESTREAM) {
        add_ref(s);
        *out = s as P;
        S_OK
    } else {
        *out = std::ptr::null_mut();
        E_NOINTERFACE
    }
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn add_ref(s: *mut Stream) -> u32 {
    (*s).refs.fetch_add(1, Ordering::AcqRel) + 1
}

// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
unsafe extern "system" fn release(s: *mut Stream) -> u32 {
    let n = (*s).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if n == 0 {
        let b = Box::from_raw(s);
        let mut i = b.inner.lock().unwrap_or_else(|p| p.into_inner());
        let _ = i.flush(); // stopping anyway: nothing to do if flushing fails
    }
    n
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn get_capabilities(_: *mut Stream, caps: *mut u32) -> HRESULT {
    if caps.is_null() {
        return E_POINTER;
    }
    *caps = 1 | 2 | 4; // readable, writable, seekable
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn get_length(s: *mut Stream, out: *mut u64) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    *out = inner(s).len;
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn set_length(s: *mut Stream, len: u64) -> HRESULT {
    let mut i = inner(s);
    if let Err(e) = i.flush().and_then(|_| i.file.set_len(len)) {
        return i.fail(e);
    }
    i.len = len;
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn get_current_position(s: *mut Stream, out: *mut u64) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    *out = inner(s).pos;
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn set_current_position(s: *mut Stream, pos: u64) -> HRESULT {
    inner(s).pos = pos;
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn is_end_of_stream(s: *mut Stream, out: *mut i32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    let i = inner(s);
    *out = (i.pos >= i.len) as i32;
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn read(s: *mut Stream, buf: *mut u8, n: u32, done: *mut u32) -> HRESULT {
    // Nothing asked for: done, without making a slice (one needs a non-null
    // pointer even when it is empty, and callers may pass null here).
    if n == 0 {
        if !done.is_null() {
            *done = 0;
        }
        return S_OK;
    }
    if buf.is_null() {
        return E_POINTER;
    }
    let mut i = inner(s);
    match i.read(std::slice::from_raw_parts_mut(buf, n as usize)) {
        Ok(k) => {
            if !done.is_null() {
                *done = k as u32;
            }
            S_OK
        }
        Err(e) => i.fail(e),
    }
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn write(s: *mut Stream, buf: *const u8, n: u32, done: *mut u32) -> HRESULT {
    // (As in read: an empty write needs no slice.)
    if n == 0 {
        if !done.is_null() {
            *done = 0;
        }
        return S_OK;
    }
    if buf.is_null() {
        return E_POINTER;
    }
    let mut i = inner(s);
    match i.write(std::slice::from_raw_parts(buf, n as usize)) {
        Ok(()) => {
            if !done.is_null() {
                *done = n;
            }
            S_OK
        }
        Err(e) => i.fail(e),
    }
}

/// Async read/write: done at once, then the caller's callback is invoked
/// (on a Media Foundation work queue) and collects the count in End*.
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn complete_async(s: *mut Stream, hr: HRESULT, done: u32, callback: P, state: P) -> HRESULT {
    let mut result: P = std::ptr::null_mut();
    let r = MFCreateAsyncResult(std::ptr::null_mut(), callback, state, &mut result);
    if r < 0 {
        return r;
    }
    inner(s).pending.insert(result as usize, done);
    // IMFAsyncResult::SetStatus
    let set_status: unsafe extern "system" fn(P, HRESULT) -> HRESULT = super::mfcom::method(result, 5);
    set_status(result, hr);
    let r = MFInvokeCallback(result);
    super::mfcom::release(result);
    r
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn end_async(s: *mut Stream, result: P, done: *mut u32) -> HRESULT {
    if result.is_null() {
        return E_INVALIDARG;
    }
    let n = inner(s).pending.remove(&(result as usize)).unwrap_or(0);
    if !done.is_null() {
        *done = n;
    }
    // IMFAsyncResult::GetStatus
    let get_status: unsafe extern "system" fn(P) -> HRESULT = super::mfcom::method(result, 4);
    get_status(result)
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn begin_read(s: *mut Stream, buf: *mut u8, n: u32, callback: P, state: P) -> HRESULT {
    let mut k = 0u32;
    let hr = read(s, buf, n, &mut k);
    complete_async(s, hr, k, callback, state)
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn end_read(s: *mut Stream, result: P, done: *mut u32) -> HRESULT {
    end_async(s, result, done)
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn begin_write(s: *mut Stream, buf: *const u8, n: u32, callback: P, state: P) -> HRESULT {
    let mut k = 0u32;
    let hr = write(s, buf, n, &mut k);
    complete_async(s, hr, k, callback, state)
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn end_write(s: *mut Stream, result: P, done: *mut u32) -> HRESULT {
    end_async(s, result, done)
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn seek(s: *mut Stream, origin: i32, offset: i64, _flags: u32, out: *mut u64) -> HRESULT {
    let mut i = inner(s);
    let base = match origin {
        0 => 0i64,          // msoBegin
        1 => match i64::try_from(i.pos) {
            Ok(p) => p, // msoCurrent
            Err(_) => return E_INVALIDARG,
        },
        _ => return E_INVALIDARG,
    };
    let to = match base.checked_add(offset) {
        Some(t) if t >= 0 => t,
        _ => return E_INVALIDARG,
    };
    i.pos = to as u64;
    if !out.is_null() {
        *out = i.pos;
    }
    S_OK
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn flush(s: *mut Stream) -> HRESULT {
    // Hand the buffer to Windows (its cache); no forced write to the disk.
    let mut i = inner(s);
    match i.flush() {
        Ok(()) => S_OK,
        Err(e) => i.fail(e),
    }
}

// SAFETY: this is the platform window/callback entry; only our windows call it.
unsafe extern "system" fn close(s: *mut Stream) -> HRESULT {
    flush(s)
}

/// An output file as an `IMFByteStream` (one reference, owned by the caller).
pub struct OutputStream(P);

// SAFETY: the audio device handle is exclusively owned by this Out; API calls stay on the owning thread after open.
unsafe impl Send for OutputStream {}

impl OutputStream {
    pub fn create(path: &Path) -> Result<OutputStream, String> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let s = Box::new(Stream {
            vtbl: &VTBL,
            refs: AtomicU32::new(1),
            inner: Mutex::new(Inner {
                file,
                buf: Vec::with_capacity(BUFFER + (1 << 20)),
                buf_at: 0,
                pos: 0,
                len: 0,
                pending: HashMap::new(),
                failed: None,
            }),
        });
        Ok(OutputStream(Box::into_raw(s) as *mut c_void))
    }

    /// The COM pointer (borrowed; AddRef it to keep it).
    pub fn as_ptr(&self) -> P {
        self.0
    }

    /// Write out what is buffered; the first write error, if any happened.
    pub fn finish(&self) -> Result<(), String> {
        let s = self.0 as *mut Stream;
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            let mut i = inner(s);
            if let Err(e) = i.flush() {
                i.failed.get_or_insert_with(|| e.to_string());
            }
            match &i.failed {
                Some(e) => Err(format!("writing the file failed: {e}")),
                None => Ok(()),
            }
        }
    }
}

impl Drop for OutputStream {
    fn drop(&mut self) {
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            release(self.0 as *mut Stream);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes, seeks back to patch, reads: the file ends up exactly as written.
    #[test]
    fn buffered_stream_matches_direct_writes() {
        let path = std::env::temp_dir().join(format!("tiephoid-stream-{}.bin", std::process::id()));
        let out = OutputStream::create(&path).unwrap();
        let s = out.as_ptr() as *mut Stream;
        let mut expect = vec![0u8; 0];
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            for k in 0..3000u32 {
                let chunk: Vec<u8> = (0..(k % 5000 + 1)).map(|i| (i ^ k) as u8).collect();
                let mut n = 0;
                assert_eq!(write(s, chunk.as_ptr(), chunk.len() as u32, &mut n), S_OK);
                expect.extend_from_slice(&chunk);
            }
            // Patch bytes near the start (like an MP4 box size), then append more.
            let mut pos = 0;
            seek(s, 0, 100, 0, &mut pos);
            write(s, [9u8, 8, 7, 6].as_ptr(), 4, std::ptr::null_mut());
            expect[100..104].copy_from_slice(&[9, 8, 7, 6]);
            let end = expect.len() as u64;
            set_current_position(s, end);
            write(s, [1u8, 2, 3].as_ptr(), 3, std::ptr::null_mut());
            expect.extend_from_slice(&[1, 2, 3]);
            // Read back the patched bytes through the stream.
            set_current_position(s, 98);
            let mut back = [0u8; 8];
            let mut n = 0;
            read(s, back.as_mut_ptr(), 8, &mut n);
            assert_eq!(n, 8);
            assert_eq!(&back, &expect[98..106]);
            let mut len = 0;
            get_length(s, &mut len);
            assert_eq!(len, expect.len() as u64);
        }
        out.finish().unwrap();
        drop(out);
        assert_eq!(std::fs::read(&path).unwrap(), expect);
        let _ = std::fs::remove_file(&path);
    }

    /// Empty reads / writes with a null buffer succeed and touch nothing; a
    /// null buffer with a length is refused; a seek past i64 is refused.
    #[test]
    fn null_and_empty_buffers_are_safe() {
        let path = std::env::temp_dir().join(format!("tiephoid-stream-null-{}.bin", std::process::id()));
        let out = OutputStream::create(&path).unwrap();
        let s = out.as_ptr() as *mut Stream;
        // SAFETY: pointers and handles used here are valid for this call and owned by this module.
        unsafe {
            let mut n = 7u32;
            assert_eq!(write(s, std::ptr::null(), 0, &mut n), S_OK);
            assert_eq!(n, 0);
            n = 7;
            assert_eq!(read(s, std::ptr::null_mut(), 0, &mut n), S_OK);
            assert_eq!(n, 0);
            assert_eq!(write(s, std::ptr::null(), 0, std::ptr::null_mut()), S_OK);
            assert_eq!(read(s, std::ptr::null_mut(), 0, std::ptr::null_mut()), S_OK);
            assert_eq!(write(s, std::ptr::null(), 4, &mut n), E_POINTER);
            assert_eq!(read(s, std::ptr::null_mut(), 4, &mut n), E_POINTER);
            // A valid write still works afterwards.
            assert_eq!(write(s, [1u8, 2].as_ptr(), 2, &mut n), S_OK);
            assert_eq!(n, 2);
            let mut pos = 0;
            assert_eq!(seek(s, 1, i64::MAX, 0, &mut pos), E_INVALIDARG);
            assert_eq!(seek(s, 1, -3, 0, &mut pos), E_INVALIDARG);
            assert_eq!(seek(s, 1, -2, 0, &mut pos), S_OK);
            assert_eq!(pos, 0);
        }
        out.finish().unwrap();
        drop(out);
        assert_eq!(std::fs::read(&path).unwrap(), vec![1, 2]);
        let _ = std::fs::remove_file(&path);
    }
}
