// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Shared COM / Media Foundation helpers for the hardware decoder and encoder
//! (raw vtable calls, no crates).
#![allow(non_snake_case, clippy::upper_case_acronyms, dead_code)]

use std::ffi::c_void;

pub type HRESULT = i32;
pub type P = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GUID(pub u32, pub u16, pub u16, pub [u8; 8]);

pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> GUID {
    GUID(a, b, c, d)
}
pub const MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS: GUID = guid(0xa634a91c, 0x822b, 0x41b9, [0xa4, 0x94, 0x4d, 0xe4, 0x64, 0x36, 0x12, 0xb0]);
pub const MF_MT_MAJOR_TYPE: GUID = guid(0x48eba18e, 0xf8c9, 0x4687, [0xbf, 0x11, 0x0a, 0x74, 0xc9, 0xf9, 0x6a, 0x8f]);
pub const MF_MT_SUBTYPE: GUID = guid(0xf7e34c9a, 0x42e8, 0x4714, [0xb7, 0x4b, 0xcb, 0x29, 0xd7, 0x2c, 0x35, 0xe5]);
pub const MF_MT_FRAME_SIZE: GUID = guid(0x1652c33d, 0xd6b2, 0x4012, [0xb8, 0x34, 0x72, 0x03, 0x08, 0x49, 0xa3, 0x7d]);
pub const MF_MEDIA_TYPE_VIDEO: GUID = guid(0x73646976, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
pub const MF_VIDEO_FORMAT_NV12: GUID = guid(0x3231564e, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);


#[link(name = "ole32")]
extern "system" {
    pub fn CoInitializeEx(reserved: P, flags: u32) -> HRESULT;
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryW(name: *const u16) -> P;
    fn GetProcAddress(module: P, name: *const u8) -> *const c_void;
}

// Media Foundation is looked up when first used, not linked: Windows "N"
// editions ship without it, and Tiephoid must still start there (its own
// decoders take over; export reports that Windows has no encoder).

/// HRESULT for "Media Foundation is not on this PC" (ERROR_MOD_NOT_FOUND).
pub const MF_MISSING: HRESULT = 0x8007_007Eu32 as i32;

struct Mf {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    create_attributes: unsafe extern "system" fn(*mut P, u32) -> HRESULT,
    create_media_type: unsafe extern "system" fn(*mut P) -> HRESULT,
    create_sample: unsafe extern "system" fn(*mut P) -> HRESULT,
    create_memory_buffer: unsafe extern "system" fn(u32, *mut P) -> HRESULT,
    create_async_result: unsafe extern "system" fn(P, P, P, *mut P) -> HRESULT,
    invoke_callback: unsafe extern "system" fn(P) -> HRESULT,
    source_reader: unsafe extern "system" fn(*const u16, P, *mut P) -> HRESULT,
    sink_writer: unsafe extern "system" fn(*const u16, P, P, *mut P) -> HRESULT,
}

// SAFETY: the raw handle/pointer is exclusively owned by this type for its lifetime.
unsafe impl Send for Mf {}
// SAFETY: the raw handle/pointer is exclusively owned by this type for its lifetime.
unsafe impl Sync for Mf {}

#[allow(clippy::missing_transmute_annotations)] // each pointer becomes its field's function type
fn mf() -> Option<&'static Mf> {
    static MF: std::sync::OnceLock<Option<Mf>> = std::sync::OnceLock::new();
    // SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
    MF.get_or_init(|| unsafe {
        let load = |n: &str| {
            let w: Vec<u16> = n.encode_utf16().chain(Some(0)).collect();
            LoadLibraryW(w.as_ptr())
        };
        let (plat, rw) = (load("mfplat.dll"), load("mfreadwrite.dll"));
        if plat.is_null() || rw.is_null() {
            return None;
        }
        let f = |m: P, n: &[u8]| {
            let p = GetProcAddress(m, n.as_ptr()) as P;
            if p.is_null() {
                None
            } else {
                Some(p)
            }
        };
        // Each entry point becomes the function type of the field it fills.
        macro_rules! get {
            ($m:expr, $n:literal) => {
                std::mem::transmute::<P, _>(f($m, concat!($n, "\0").as_bytes())?)
            };
        }
        Some(Mf {
            startup: get!(plat, "MFStartup"),
            create_attributes: get!(plat, "MFCreateAttributes"),
            create_media_type: get!(plat, "MFCreateMediaType"),
            create_sample: get!(plat, "MFCreateSample"),
            create_memory_buffer: get!(plat, "MFCreateMemoryBuffer"),
            create_async_result: get!(plat, "MFCreateAsyncResult"),
            invoke_callback: get!(plat, "MFInvokeCallback"),
            source_reader: get!(rw, "MFCreateSourceReaderFromURL"),
            sink_writer: get!(rw, "MFCreateSinkWriterFromURL"),
        })
    })
    .as_ref()
}

/// The hardware video codecs Windows offers (Intel Quick Sync, AMD, NVIDIA ...):
/// (what, name), e.g. ("H.264 encoder", "Intel Quick Sync Video H.264 Encoder MFT").
pub fn hardware_codecs() -> Vec<(String, String)> {
    const CAT_ENC: GUID = guid(0xf79eac7d, 0xe545, 0x4387, [0xbd, 0xee, 0xd6, 0x47, 0xd7, 0xbd, 0xe4, 0x2a]);
    const CAT_DEC: GUID = guid(0xd6c02d4b, 0x6833, 0x45b4, [0x97, 0x1a, 0x05, 0xa4, 0xb0, 0x4b, 0xab, 0x91]);
    const FRIENDLY: GUID = guid(0x314ffbae, 0x5b41, 0x4c95, [0x9c, 0x19, 0x4e, 0x7d, 0x58, 0x6f, 0xac, 0xe3]);
    let sub = |fourcc: &[u8; 4]| guid(u32::from_le_bytes(*fourcc), 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
    #[repr(C)]
    struct TypeInfo {
        major: GUID,
        sub: GUID,
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(p: P);
    }
    type EnumEx = unsafe extern "system" fn(GUID, u32, *const TypeInfo, *const TypeInfo, *mut *mut P, *mut u32) -> HRESULT;
    let mut out = Vec::new();
    // SAFETY: pointers and handles used here are valid for this call and owned by this module.
    unsafe {
        let w: Vec<u16> = "mfplat.dll".encode_utf16().chain(Some(0)).collect();
        let plat = LoadLibraryW(w.as_ptr());
        if plat.is_null() {
            return out;
        }
        let f = GetProcAddress(plat, c"MFTEnumEx".as_ptr() as *const u8);
        if f.is_null() {
            return out;
        }
        let enum_ex: EnumEx = std::mem::transmute(f);
        CoInitializeEx(std::ptr::null_mut(), 0);
        if let Some(m) = mf() {
            (m.startup)(0x0002_0070, 0);
        }
        for (what, fourcc, encoder) in [("H.264 encoder", b"H264", true), ("HEVC encoder", b"HEVC", true), ("AV1 encoder", b"AV01", true), ("H.264 decoder", b"H264", false), ("HEVC decoder", b"HEVC", false), ("AV1 decoder", b"AV01", false)] {
            let ti = TypeInfo { major: MF_MEDIA_TYPE_VIDEO, sub: sub(fourcc) };
            let (inp, outp) = if encoder { (std::ptr::null(), &ti as *const TypeInfo) } else { (&ti as *const TypeInfo, std::ptr::null()) };
            let mut arr: *mut P = std::ptr::null_mut();
            let mut n = 0u32;
            // Hardware only, sorted best first.
            if enum_ex(if encoder { CAT_ENC } else { CAT_DEC }, 0x04 | 0x40, inp, outp, &mut arr, &mut n) < 0 || arr.is_null() {
                continue;
            }
            for i in 0..n as usize {
                let a = *arr.add(i);
                let get: unsafe extern "system" fn(P, *const GUID, *mut *mut u16, *mut u32) -> HRESULT = method(a, 13);
                let mut s: *mut u16 = std::ptr::null_mut();
                let mut len = 0u32;
                if get(a, &FRIENDLY, &mut s, &mut len) >= 0 && !s.is_null() {
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(s, len as usize));
                    out.push((what.to_string(), name));
                    CoTaskMemFree(s as P);
                }
                release(a);
            }
            CoTaskMemFree(arr as P);
        }
    }
    out
}

/// Is Media Foundation available on this PC?
pub fn available() -> bool {
    mf().is_some()
}

// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFStartup(version: u32, flags: u32) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.startup)(version, flags))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateAttributes(attrs: *mut P, size: u32) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.create_attributes)(attrs, size))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateMediaType(t: *mut P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.create_media_type)(t))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateSample(s: *mut P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.create_sample)(s))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateMemoryBuffer(len: u32, b: *mut P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.create_memory_buffer)(len, b))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateAsyncResult(object: P, callback: P, state: P, result: *mut P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.create_async_result)(object, callback, state, result))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFInvokeCallback(result: P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.invoke_callback)(result))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateSourceReaderFromURL(url: *const u16, attrs: P, reader: *mut P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.source_reader)(url, attrs, reader))
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn MFCreateSinkWriterFromURL(url: *const u16, stream: P, attrs: P, w: *mut P) -> HRESULT {
    mf().map_or(MF_MISSING, |m| (m.sink_writer)(url, stream, attrs, w))
}

/// Method `idx` of a COM object's vtable.
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
pub unsafe fn method<F: Copy>(obj: P, idx: usize) -> F {
    let vtbl = *(obj as *const *const usize);
    let f = *vtbl.add(idx);
    std::mem::transmute_copy::<usize, F>(&f)
}
// SAFETY: COM pointers follow Media Foundation ownership rules; released exactly once on Drop or after the call returns.
pub unsafe fn release(obj: P) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(P) -> u32 = method(obj, 2);
        f(obj);
    }
}
pub fn check(hr: HRESULT, what: &str) -> Result<(), String> {
    if hr < 0 {
        Err(format!("{what} failed (0x{:08X})", hr as u32))
    } else {
        Ok(())
    }
}

// IMFAttributes vtable slots (after IUnknown's 3).
pub const GET_UINT32: usize = 7;
pub const GET_UINT64: usize = 8;
pub const SET_UINT32: usize = 21;
pub const SET_GUID: usize = 24;

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
pub unsafe fn set_u32(a: P, key: &GUID, v: u32) -> HRESULT {
    let f: unsafe extern "system" fn(P, *const GUID, u32) -> HRESULT = method(a, SET_UINT32);
    f(a, key, v)
}
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
pub unsafe fn set_guid(a: P, key: &GUID, v: &GUID) -> HRESULT {
    let f: unsafe extern "system" fn(P, *const GUID, *const GUID) -> HRESULT = method(a, SET_GUID);
    f(a, key, v)
}
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
pub unsafe fn get_u32(a: P, key: &GUID) -> Option<u32> {
    let f: unsafe extern "system" fn(P, *const GUID, *mut u32) -> HRESULT = method(a, GET_UINT32);
    let mut v = 0;
    (f(a, key, &mut v) >= 0).then_some(v)
}
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
pub unsafe fn get_u64(a: P, key: &GUID) -> Option<u64> {
    let f: unsafe extern "system" fn(P, *const GUID, *mut u64) -> HRESULT = method(a, GET_UINT64);
    let mut v = 0;
    (f(a, key, &mut v) >= 0).then_some(v)
}

pub const SET_UNKNOWN: usize = 27;

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
pub unsafe fn set_unknown(a: P, key: &GUID, v: P) -> HRESULT {
    let f: unsafe extern "system" fn(P, *const GUID, P) -> HRESULT = method(a, SET_UNKNOWN);
    f(a, key, v)
}

/// Shared D3D11 device + DXGI manager, made once.
struct DxShared {
    mgr: usize,
    /// Extra reference kept so WGL_NV_DX_interop can open the same device.
    device: usize,
}

static DX: std::sync::OnceLock<Option<DxShared>> = std::sync::OnceLock::new();

fn dx_shared() -> Option<&'static DxShared> {
    // SAFETY: pointers and handles used here are valid for this call and owned by this module.
    DX.get_or_init(|| unsafe { make_dx_shared() }).as_ref()
}

/// The graphics card for Media Foundation: a Direct3D 11 device (video
/// support, safe from several threads) in a DXGI device manager, made once and
/// shared by every reader / writer. Given to a source reader, its decoder runs
/// on the graphics card (without one, Windows decodes in software). None if
/// there is no such device (or TIEPHOID_NO_D3D is set): callers go on without.
pub fn dxgi_manager() -> Option<P> {
    dx_shared().map(|d| d.mgr as P)
}

/// The same ID3D11Device the DXGI manager owns (AddRef'd once at create).
/// For WGL_NV_DX_interop `wglDXOpenDeviceNV` so decoded textures can stay on
/// the GPU. None when there is no D3D device.
pub fn d3d11_device() -> Option<P> {
    dx_shared().map(|d| d.device as P)
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn make_dx_shared() -> Option<DxShared> {
    if std::env::var_os("TIEPHOID_NO_D3D").is_some() {
        return None;
    }
    let load = |n: &str| {
        let w: Vec<u16> = n.encode_utf16().chain(Some(0)).collect();
        LoadLibraryW(w.as_ptr())
    };
    let (d3d, plat) = (load("d3d11.dll"), load("mfplat.dll"));
    if d3d.is_null() || plat.is_null() {
        return None;
    }
    let create = GetProcAddress(d3d, c"D3D11CreateDevice".as_ptr() as *const u8);
    let make_mgr = GetProcAddress(plat, c"MFCreateDXGIDeviceManager".as_ptr() as *const u8);
    if create.is_null() || make_mgr.is_null() {
        return None;
    }
    type Create = unsafe extern "system" fn(P, u32, P, u32, *const u32, u32, u32, *mut P, *mut u32, *mut P) -> HRESULT;
    type MakeMgr = unsafe extern "system" fn(*mut u32, *mut P) -> HRESULT;
    let create: Create = std::mem::transmute(create);
    let make_mgr: MakeMgr = std::mem::transmute(make_mgr);
    const DRIVER_HARDWARE: u32 = 1;
    const VIDEO_SUPPORT: u32 = 0x800;
    const BGRA_SUPPORT: u32 = 0x20;
    const SDK_VERSION: u32 = 7;
    let (mut dev, mut ctx, mut level) = (std::ptr::null_mut(), std::ptr::null_mut(), 0u32);
    if create(std::ptr::null_mut(), DRIVER_HARDWARE, std::ptr::null_mut(), VIDEO_SUPPORT | BGRA_SUPPORT, std::ptr::null(), 0, SDK_VERSION, &mut dev, &mut level, &mut ctx) < 0 || dev.is_null() {
        return None;
    }
    release(ctx);
    // ID3D10Multithread::SetMultithreadProtected(TRUE): readers on several threads share it.
    const IID_MULTITHREAD: GUID = guid(0x9b7e4e00, 0x342c, 0x4106, [0xa1, 0x9f, 0x4f, 0x27, 0x04, 0xf6, 0x89, 0xf0]);
    let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = method(dev, 0);
    let mut mt: P = std::ptr::null_mut();
    if qi(dev, &IID_MULTITHREAD, &mut mt) >= 0 && !mt.is_null() {
        let protect: unsafe extern "system" fn(P, i32) -> i32 = method(mt, 5);
        protect(mt, 1);
        release(mt);
    }
    let (mut token, mut mgr) = (0u32, std::ptr::null_mut());
    if make_mgr(&mut token, &mut mgr) < 0 || mgr.is_null() {
        release(dev);
        return None;
    }
    // IMFDXGIDeviceManager::ResetDevice
    let reset: unsafe extern "system" fn(P, P, u32) -> HRESULT = method(mgr, 7);
    let ok = reset(mgr, dev, token) >= 0;
    if !ok {
        release(dev);
        release(mgr);
        return None;
    }
    // Keep `dev` alive for DX↔GL interop (manager also holds a reference).
    Some(DxShared {
        mgr: mgr as usize,
        device: dev as usize,
    })
}
