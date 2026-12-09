//! D3D11-aware Media Foundation helpers: `IMFVideoSampleAllocatorEx` so NV12
//! samples can carry `IMFDXGIBuffer` (for paths that allocate their own output).
//!
//! The live decode path uses the Source Reader with `MF_SOURCE_READER_D3D_MANAGER`
//! once `IMFDXGIBuffer`'s real IID is wired (see `hwdec` / `dxgl`). This module
//! keeps the allocator foundation for a future direct-MFT decode path.

#![allow(non_snake_case, clippy::upper_case_acronyms, dead_code)]

use std::ffi::c_void;
use std::ptr::null_mut;

use super::mfcom::*;

/// Mfidl.idl `IMFVideoSampleAllocatorEx` uuid.
const IID_IMF_VIDEO_SAMPLE_ALLOCATOR_EX: GUID =
    guid(0x545b3a48, 0x3283, 0x4f62, [0x86, 0x6f, 0xa6, 0x2d, 0x8f, 0x59, 0x8f, 0x9f]);
/// Mfobjects.idl `IMFDXGIBuffer` uuid.
const IID_IMFDXGI_BUFFER: GUID =
    guid(0xe7174cfa, 0x1c9e, 0x48b1, [0x88, 0x66, 0x62, 0x62, 0x26, 0xbf, 0xc2, 0x58]);

/// `MF_SA_D3D11_AWARE`
const MF_SA_D3D11_AWARE: GUID = guid(0x206b4fc8, 0xfcf9, 0x4c51, [0xaf, 0xe3, 0x97, 0x64, 0x36, 0x9e, 0x33, 0xa0]);
/// `MF_SA_D3D11_BINDFLAGS`
const MF_SA_D3D11_BINDFLAGS: GUID =
    guid(0xeacf97ad, 0x065c, 0x4408, [0xbe, 0xe3, 0xfd, 0xcb, 0xfd, 0x12, 0x8b, 0xe4]);
/// `MF_SA_D3D11_USAGE`
const MF_SA_D3D11_USAGE: GUID =
    guid(0xe85fe442, 0x2ca3, 0x486e, [0xa9, 0xc7, 0x10, 0x9f, 0xda, 0xdc, 0x30, 0x7b]);
/// `MF_SA_BUFFERS_PER_SAMPLE`
const MF_SA_BUFFERS_PER_SAMPLE: GUID =
    guid(0x873c5171, 0x1e3d, 0x4e52, [0xa6, 0x90, 0x51, 0x7c, 0x42, 0x2f, 0xfd, 0xb9]);

const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;
const D3D11_BIND_RENDER_TARGET: u32 = 0x20;
const D3D11_USAGE_DEFAULT: u32 = 0;

const CAT_VIDEO_DECODER: GUID =
    guid(0xd6c02d4b, 0x6833, 0x45b4, [0x97, 0x1a, 0x05, 0xa4, 0xb0, 0x4b, 0xab, 0x91]);
const MFT_ENUM_FLAG_HARDWARE: u32 = 0x4;
const MFT_ENUM_FLAG_SYNC: u32 = 0x1;
const MFT_ENUM_FLAG_SORTANDFILTER: u32 = 0x40;
const MFT_FRIENDLY_NAME: GUID =
    guid(0x314ffbae, 0x5b41, 0x4c95, [0x9c, 0x19, 0x4e, 0x7d, 0x58, 0x6f, 0xac, 0xe3]);

const MF_VIDEO_FORMAT_H264: GUID =
    guid(0x34363248, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
const MF_VIDEO_FORMAT_HEVC: GUID =
    guid(0x43564548, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);
const MF_VIDEO_FORMAT_AV1: GUID =
    guid(0x31305641, 0x0000, 0x0010, [0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71]);

const ALLOC_SET_DX_MANAGER: usize = 3;
const ALLOC_UNINIT: usize = 4;
const ALLOC_ALLOCATE: usize = 6;
const ALLOC_INIT_EX: usize = 7;

#[repr(C)]
struct TypeInfo {
    major: GUID,
    sub: GUID,
}

/// Result of probing whether DXGI NV12 samples are obtainable on this PC.
#[derive(Debug, Clone)]
pub struct DxgiProbe {
    pub allocator_dxgi: bool,
    pub allocator_note: String,
    pub mft_name: Option<String>,
}

fn load_proc(dll: &str, name: &str) -> Option<*const c_void> {
    // SAFETY: LoadLibrary / GetProcAddress for system DLLs.
    unsafe {
        #[link(name = "kernel32")]
        extern "system" {
            fn LoadLibraryW(n: *const u16) -> P;
            fn GetProcAddress(m: P, n: *const u8) -> *const c_void;
        }
        let w: Vec<u16> = dll.encode_utf16().chain(Some(0)).collect();
        let h = LoadLibraryW(w.as_ptr());
        if h.is_null() {
            return None;
        }
        let c = std::ffi::CString::new(name).ok()?;
        let p = GetProcAddress(h, c.as_ptr() as *const u8);
        if p.is_null() {
            None
        } else {
            Some(p)
        }
    }
}

/// Create `IMFVideoSampleAllocatorEx` via `MFCreateVideoSampleAllocatorEx`.
pub unsafe fn create_video_sample_allocator_ex() -> Result<P, String> {
    type Create = unsafe extern "system" fn(*const GUID, *mut P) -> HRESULT;
    let p = load_proc("mfplat.dll", "MFCreateVideoSampleAllocatorEx")
        .ok_or_else(|| "MFCreateVideoSampleAllocatorEx missing".to_string())?;
    let create: Create = std::mem::transmute(p);
    let mut alloc: P = null_mut();
    check(create(&IID_IMF_VIDEO_SAMPLE_ALLOCATOR_EX, &mut alloc), "MFCreateVideoSampleAllocatorEx")?;
    Ok(alloc)
}

/// Build an NV12 output media type for `w`×`h`.
pub unsafe fn make_nv12_type(w: u32, h: u32) -> Result<P, String> {
    let mut mt: P = null_mut();
    check(MFCreateMediaType(&mut mt), "MFCreateMediaType")?;
    set_guid(mt, &MF_MT_MAJOR_TYPE, &MF_MEDIA_TYPE_VIDEO);
    set_guid(mt, &MF_MT_SUBTYPE, &MF_VIDEO_FORMAT_NV12);
    let size = ((w as u64) << 32) | (h as u64);
    let set64: unsafe extern "system" fn(P, *const GUID, u64) -> HRESULT = method(mt, 22);
    check(set64(mt, &MF_MT_FRAME_SIZE, size), "MF_MT_FRAME_SIZE")?;
    Ok(mt)
}

/// Initialise allocator on the shared DXGI manager for NV12 `w`×`h`.
pub unsafe fn init_nv12_allocator(w: u32, h: u32) -> Result<P, String> {
    let mgr = dxgi_manager().ok_or_else(|| "no DXGI device manager".to_string())?;
    let alloc = create_video_sample_allocator_ex()?;
    let set_mgr: unsafe extern "system" fn(P, P) -> HRESULT = method(alloc, ALLOC_SET_DX_MANAGER);
    check(set_mgr(alloc, mgr), "SetDirectXManager")?;
    let mt = make_nv12_type(w, h)?;
    let mut attrs: P = null_mut();
    check(MFCreateAttributes(&mut attrs, 4), "allocator attrs")?;
    set_u32(attrs, &MF_SA_D3D11_AWARE, 1);
    set_u32(attrs, &MF_SA_D3D11_BINDFLAGS, D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET);
    set_u32(attrs, &MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT);
    set_u32(attrs, &MF_SA_BUFFERS_PER_SAMPLE, 1);
    let init_ex: unsafe extern "system" fn(P, u32, u32, P, P) -> HRESULT = method(alloc, ALLOC_INIT_EX);
    let hr = init_ex(alloc, 4, 8, attrs, mt);
    release(attrs);
    release(mt);
    check(hr, "InitializeSampleAllocatorEx")?;
    Ok(alloc)
}

/// Allocate one sample; returns whether its buffer QIs to `IMFDXGIBuffer`.
pub unsafe fn allocate_sample_is_dxgi(alloc: P) -> Result<(P, bool), String> {
    let allocate: unsafe extern "system" fn(P, *mut P) -> HRESULT = method(alloc, ALLOC_ALLOCATE);
    let mut sample: P = null_mut();
    check(allocate(alloc, &mut sample), "AllocateSample")?;
    let get_buf: unsafe extern "system" fn(P, u32, *mut P) -> HRESULT = method(sample, 40);
    let mut buf: P = null_mut();
    if get_buf(sample, 0, &mut buf) < 0 || buf.is_null() {
        return Ok((sample, false));
    }
    let qi: unsafe extern "system" fn(P, *const GUID, *mut P) -> HRESULT = method(buf, 0);
    let mut dxgi: P = null_mut();
    let ok = qi(buf, &IID_IMFDXGI_BUFFER, &mut dxgi) >= 0 && !dxgi.is_null();
    if ok {
        release(dxgi);
    }
    release(buf);
    Ok((sample, ok))
}

/// List decoder MFT friendly names (no ActivateObject — safer for probes).
pub unsafe fn list_decoder_mft_names(subtype: &GUID) -> Vec<String> {
    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(p: P);
    }
    type EnumEx = unsafe extern "system" fn(GUID, u32, *const TypeInfo, *const TypeInfo, *mut *mut P, *mut u32) -> HRESULT;
    let Some(p) = load_proc("mfplat.dll", "MFTEnumEx") else {
        return Vec::new();
    };
    let enum_ex: EnumEx = std::mem::transmute(p);
    let ti = TypeInfo {
        major: MF_MEDIA_TYPE_VIDEO,
        sub: *subtype,
    };
    let mut names = Vec::new();
    for flags in [
        MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
        MFT_ENUM_FLAG_SYNC | MFT_ENUM_FLAG_SORTANDFILTER,
    ] {
        let mut arr: *mut P = null_mut();
        let mut n = 0u32;
        if enum_ex(CAT_VIDEO_DECODER, flags, &ti, std::ptr::null(), &mut arr, &mut n) < 0 || arr.is_null() || n == 0 {
            if !arr.is_null() {
                CoTaskMemFree(arr as P);
            }
            continue;
        }
        for i in 0..n as usize {
            let activate = *arr.add(i);
            let get: unsafe extern "system" fn(P, *const GUID, *mut *mut u16, *mut u32) -> HRESULT = method(activate, 13);
            let mut s: *mut u16 = null_mut();
            let mut len = 0u32;
            if get(activate, &MFT_FRIENDLY_NAME, &mut s, &mut len) >= 0 && !s.is_null() {
                names.push(String::from_utf16_lossy(std::slice::from_raw_parts(s, len as usize)));
                CoTaskMemFree(s as P);
            }
            release(activate);
        }
        CoTaskMemFree(arr as P);
        if !names.is_empty() {
            break;
        }
    }
    names
}

fn subtype_for_codec(codec: crate::media::Codec) -> Option<GUID> {
    use crate::media::Codec;
    match codec {
        Codec::H264 => Some(MF_VIDEO_FORMAT_H264),
        Codec::Hevc => Some(MF_VIDEO_FORMAT_HEVC),
        Codec::Av1 => Some(MF_VIDEO_FORMAT_AV1),
        _ => None,
    }
}

/// Headless probe: allocator DXGI? decoder MFT names? (no GL, no ActivateObject).
pub fn probe_dxgi_stack(width: u32, height: u32, codec: crate::media::Codec) -> DxgiProbe {
    let mut out = DxgiProbe {
        allocator_dxgi: false,
        allocator_note: String::new(),
        mft_name: None,
    };
    // SAFETY: COM init + MF objects released before return.
    unsafe {
        CoInitializeEx(null_mut(), 0);
        let _ = MFStartup(0x0002_0070, 0);
        match init_nv12_allocator(width, height) {
            Ok(alloc) => match allocate_sample_is_dxgi(alloc) {
                Ok((sample, dxgi)) => {
                    out.allocator_dxgi = dxgi;
                    out.allocator_note = if dxgi {
                        "AllocateSample → IMFDXGIBuffer".into()
                    } else {
                        "AllocateSample ok but no IMFDXGIBuffer".into()
                    };
                    release(sample);
                    let un: unsafe extern "system" fn(P) -> HRESULT = method(alloc, ALLOC_UNINIT);
                    let _ = un(alloc);
                    release(alloc);
                }
                Err(e) => {
                    out.allocator_note = e;
                    release(alloc);
                }
            },
            Err(e) => out.allocator_note = e,
        }
        if let Some(sub) = subtype_for_codec(codec) {
            let names = list_decoder_mft_names(&sub);
            out.mft_name = names.into_iter().next();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_allocator_and_mft_h264() {
        let p = probe_dxgi_stack(1280, 720, crate::media::Codec::H264);
        eprintln!("dxalloc probe: {p:?}");
        assert!(p.allocator_dxgi, "allocator should yield IMFDXGIBuffer on this PC: {}", p.allocator_note);
    }
}
