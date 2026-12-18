// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! WGL_NV_DX_interop helpers: share D3D11 textures with OpenGL without a CPU
//! round-trip (Windows GPU path).
//!
//! * Smoke: register / lock a tiny R8 texture (tests).
//! * NV12 bridge: copy Media Foundation decoder surfaces into shared R8 + RG8
//!   textures that the compositor samples (Y and interleaved UV).
//!
//! When the driver has no interop, everything here stays unused and the
//! compositor keeps uploading planar YUV from CPU memory.

#![cfg(windows)]
#![allow(non_snake_case)]

use super::gl::dx_interop_entry_points;
use super::mfcom::{self, P};
use std::ffi::c_void;
#[cfg(test)]
use std::ffi::CString;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

/// Result of a one-shot register / lock / unlock / unregister smoke.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
enum Smoke {
    /// Driver has no WGL DX-interop entry points.
    NoInterop,
    /// Media Foundation / D3D11 device missing (TIEPHOID_NO_D3D or no GPU).
    NoD3d,
    /// Entry points present but `wglDXOpenDeviceNV` returned null.
    OpenFailed,
    /// Texture create / register / lock failed (message is short).
    Failed(String),
    /// Opened, registered a 64×64 R8 texture, locked, unlocked, cleaned up.
    Ok,
}

/// One live NV12 share slot for a decoded picture (Drop frees the slot).
#[derive(Debug)]
pub struct Nv12Token {
    pub slot: u8,
    pub gen: u64,
    pub width: u32,
    pub height: u32,
}

impl Drop for Nv12Token {
    fn drop(&mut self) {
        release_slot(self.slot, self.gen);
    }
}

impl Clone for Nv12Token {
    fn clone(&self) -> Self {
        retain_slot(self.slot, self.gen);
        Nv12Token { slot: self.slot, gen: self.gen, width: self.width, height: self.height }
    }
}

/// Whether the compositor attached a live DX↔GL device handle.
pub fn bridge_ready() -> bool {
    BRIDGE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|b| b.attached)
}

/// Attach the WGL DX device opened by the window compositor (call on the GL thread).
pub fn attach(dx_device: *mut c_void, load: &dyn Fn(&str) -> *const c_void) -> bool {
    if dx_device.is_null() || !dx_interop_entry_points(load) {
        detach();
        return false;
    }
    // SAFETY: load resolves WGL entry points on the current GL context.
    let fns = unsafe { InteropFns::load(load) };
    let Some(d3d) = mfcom::d3d11_device() else {
        detach();
        return false;
    };
    let ctx = unsafe { immediate_context(d3d) };
    if ctx.is_null() {
        detach();
        return false;
    }
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    *g = Some(Bridge {
        attached: true,
        dx_device,
        d3d,
        ctx,
        fns,
        slots: std::array::from_fn(|_| Slot::empty()),
        next: 0,
    });
    true
}

/// Detach / forget the bridge (window teardown). Does not close the DX device
/// (the compositor Drop owns that).
pub fn detach() {
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut b) = g.take() {
        // SAFETY: GL context still current while the window tears down.
        unsafe { b.destroy_slots() };
    }
}

/// GL texture ids (Y R8, UV RG8) for a token, after locking the DX objects.
/// Call [`unlock_draw`] when finished sampling. Must run on the GL thread.
///
/// Returns `None` until Y+UV have been uploaded at least once for this slot
/// generation — empty/zero UV through `FS_NV12` paints solid BT.709 green.
///
/// Never call WGL/D3D while holding `BRIDGE`: the decode thread takes that
/// mutex around slot setup and uses the same D3D device for copies — holding
/// both deadlocks the D3D11 multithread lock against interop register/lock.
pub fn lock_draw(token: &Nv12Token) -> Option<(u32, u32, u32, u32)> {
    let i = token.slot as usize;
    // Snapshot / register without holding BRIDGE across WGL.
    let need_reg = {
        let g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        let b = g.as_ref()?;
        let slot = b.slots.get(i)?;
        if slot.gen != token.gen || !slot.live {
            return None;
        }
        slot.handle_y.is_null() || slot.handle_uv.is_null() || slot.gl_y == 0 || slot.gl_uv == 0
    };
    if need_reg {
        // SAFETY: GL context current on this thread.
        unsafe {
            if !register_slot_gl(i, token.gen) {
                return None;
            }
        }
        if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
            eprintln!("dxgl: register_slot_gl done");
        }
    }
    let (dx_device, d3d, ctx, fns, mut objs, gl_y, gl_uv, pending_src, pending_slice, w, h, already_ready) = {
        let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        let b = g.as_mut()?;
        let slot = b.slots.get_mut(i)?;
        if slot.gen != token.gen || !slot.live || slot.handle_y.is_null() {
            return None;
        }
        let src = slot.pending_src;
        let slice = slot.pending_slice;
        slot.pending_src = ptr::null_mut();
        slot.pending_slice = 0;
        (
            b.dx_device,
            b.d3d,
            b.ctx,
            b.fns,
            [slot.handle_y, slot.handle_uv],
            slot.gl_y,
            slot.gl_uv,
            src,
            slice,
            slot.w,
            slot.h,
            slot.pixels_ready.load(Ordering::Acquire),
        )
    };
    // Nothing to show yet and no pending upload → skip (black hole, not green).
    if pending_src.is_null() && !already_ready {
        return None;
    }
    // SAFETY: lock empty registered textures (Arc hangs if D3D wrote them first),
    // then upload pending MF pixels with glTexSubImage2D while locked.
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: lock empty share…");
    }
    let uploaded = {
        let _dx = DX_GATE.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: WGL lock + optional MF→GL upload; DX_GATE serialises D3D/WGL.
        unsafe {
            if (fns.lock)(dx_device, 1, objs.as_mut_ptr()) == 0 {
                if !pending_src.is_null() {
                    mfcom::release(pending_src);
                }
                return None;
            }
            if (fns.lock)(dx_device, 1, objs[1..].as_mut_ptr()) == 0 {
                let _ = (fns.unlock)(dx_device, 1, objs.as_mut_ptr());
                if !pending_src.is_null() {
                    mfcom::release(pending_src);
                }
                return None;
            }
            if !pending_src.is_null() {
                if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
                    eprintln!("dxgl: GL upload while locked…");
                }
                if !gl_upload_from_mf(d3d, ctx, &fns, pending_src, pending_slice, gl_y, gl_uv, w, h) {
                    let _ = (fns.unlock)(dx_device, 1, objs.as_mut_ptr());
                    let _ = (fns.unlock)(dx_device, 1, objs[1..].as_mut_ptr());
                    mfcom::release(pending_src);
                    return None;
                }
                mfcom::release(pending_src);
                if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
                    eprintln!("dxgl: GL upload ok");
                }
                true
            } else {
                false
            }
        }
    }; // DX_GATE released; WGL objects stay locked until unlock_draw.
    if uploaded {
        let g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = g.as_ref() {
            if let Some(slot) = b.slots.get(i) {
                if slot.gen == token.gen {
                    slot.pixels_ready.store(true, Ordering::Release);
                }
            }
        }
    }
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: lock ok");
    }
    Some((gl_y, gl_uv, token.width, token.height))
}

/// Register D3D share textures with GL for slot `i` (GL thread). WGL calls run
/// outside `BRIDGE`; only the final handle store takes the mutex.
unsafe fn register_slot_gl(i: usize, gen: u64) -> bool {
    let (dx_device, fns, w, h, y, uv) = {
        let g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(b) = g.as_ref() else { return false };
        let Some(s) = b.slots.get(i) else { return false };
        if s.gen != gen || !s.live || s.d3d_y.is_null() {
            return false;
        }
        if !s.handle_y.is_null() && !s.handle_uv.is_null() && s.gl_y != 0 {
            return true;
        }
        (b.dx_device, b.fns, s.w, s.h, s.d3d_y, s.d3d_uv)
    };
    let cw = w.div_ceil(2);
    let ch = h.div_ceil(2);
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: gen/alloc GL {w}x{h} + {cw}x{ch}");
    }
    let mut gl = [0u32; 2];
    (fns.gl_gen)(2, gl.as_mut_ptr());
    alloc_gl_tex(&fns, gl[0], w, h, GL_R8, GL_RED);
    alloc_gl_tex(&fns, gl[1], cw, ch, GL_RG8, GL_RG);
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: GL tex ids {} {}", gl[0], gl[1]);
    }
    // READ_WRITE matches smoke_share_r8 (READ_ONLY hung Lock after Copy on Arc).
    const WGL_ACCESS_READ_WRITE_NV: u32 = 0x0001;
    let _dx = DX_GATE.lock().unwrap_or_else(|e| e.into_inner());
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: register Y…");
    }
    let hy = (fns.register)(dx_device, y, gl[0], GL_TEXTURE_2D, WGL_ACCESS_READ_WRITE_NV);
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: register Y → {hy:?}; register UV…");
    }
    let huv = (fns.register)(dx_device, uv, gl[1], GL_TEXTURE_2D, WGL_ACCESS_READ_WRITE_NV);
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!("dxgl: register UV → {huv:?}");
    }
    if hy.is_null() || huv.is_null() {
        if !hy.is_null() {
            (fns.unregister)(dx_device, hy);
        }
        if !huv.is_null() {
            (fns.unregister)(dx_device, huv);
        }
        drop(_dx);
        (fns.gl_del)(2, gl.as_ptr());
        return false;
    }
    drop(_dx);
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(b) = g.as_mut() else { return false };
    let Some(s) = b.slots.get_mut(i) else { return false };
    if s.gen != gen || !s.live {
        (fns.unregister)(dx_device, hy);
        (fns.unregister)(dx_device, huv);
        (fns.gl_del)(2, gl.as_ptr());
        return false;
    }
    s.gl_y = gl[0];
    s.gl_uv = gl[1];
    s.handle_y = hy;
    s.handle_uv = huv;
    true
}

/// MF NV12 → staging Map → `glTexSubImage2D` into locked WGL share textures.
/// Arc hangs `wglDXLockObjectsNV` after any D3D write into a registered share tex,
/// so pixels enter through GL while the objects are locked.
///
/// UV must be real (or neutral 128): empty UV + dim Y through `FS_NV12` is solid green.
unsafe fn gl_upload_from_mf(
    d3d: P,
    ctx: P,
    fns: &InteropFns,
    src: P,
    slice: u32,
    gl_y: u32,
    gl_uv: u32,
    w: u32,
    h: u32,
) -> bool {
    let create: unsafe extern "system" fn(P, *const D3d11Texture2dDesc, *const c_void, *mut P) -> i32 = mfcom::method(d3d, 5);
    let copy: unsafe extern "system" fn(P, P, u32, u32, u32, u32, P, u32, *const D3d11Box) = mfcom::method(ctx, 46);
    let map: unsafe extern "system" fn(P, P, u32, u32, u32, *mut MappedSub) -> i32 = mfcom::method(ctx, 14);
    let unmap: unsafe extern "system" fn(P, P, u32) = mfcom::method(ctx, 15);
    let desc = tex2d_desc(src);
    let mips = desc.mip_levels.max(1);
    let arrays = desc.array_size.max(1);
    // Y = D3D11CalcSubresource(0, slice, mips); UV plane is + ArraySize*MipLevels.
    let y_sub = slice.saturating_mul(mips);
    let uv_sub = y_sub.saturating_add(arrays.saturating_mul(mips));
    if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        eprintln!(
            "dxgl: upload src {}x{} fmt={} arr={} mips={} slice={} y_sub={} uv_sub={} dest {}x{}",
            desc.width, desc.height, desc.format, arrays, mips, slice, y_sub, uv_sub, w, h
        );
    }
    let staging = |width: u32, height: u32, format: u32| -> P {
        let d = D3d11Texture2dDesc {
            width,
            height,
            mip_levels: 1,
            array_size: 1,
            format,
            sample_count: 1,
            sample_quality: 0,
            usage: 3, // D3D11_USAGE_STAGING
            bind_flags: 0,
            cpu_access: 0x20000, // D3D11_CPU_ACCESS_READ
            misc_flags: 0,
        };
        let mut t: P = ptr::null_mut();
        if create(d3d, &d, ptr::null(), &mut t) < 0 {
            ptr::null_mut()
        } else {
            t
        }
    };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    // Path A: NV12 staging, Map Y (sub 0); UV follows in the same map on some drivers,
    // else Map subresource 1. Path B: R8 + RG8 plane copies.
    let tw = desc.width.max(w).max(2);
    let th = desc.height.max(h).max(2);
    let from_nv12 = (|| -> Option<(Vec<u8>, Vec<u8>)> {
        let sn = staging(tw, th, DXGI_FORMAT_NV12);
        if sn.is_null() {
            return None;
        }
        // Copy the whole array-slice NV12 into staging (Y subresource + UV subresource).
        copy(ctx, sn, 0, 0, 0, 0, src, y_sub, ptr::null());
        copy(ctx, sn, 1, 0, 0, 0, src, uv_sub, ptr::null());
        let mut my = MappedSub { p: ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
        if map(ctx, sn, 0, 1, 0, &mut my) < 0 || my.p.is_null() || my.row_pitch == 0 {
            mfcom::release(sn);
            return None;
        }
        let mut ybuf = vec![0u8; (w * h) as usize];
        for r in 0..h as usize {
            let src_row = std::slice::from_raw_parts(my.p.add(r * my.row_pitch as usize), w as usize);
            ybuf[r * w as usize..(r + 1) * w as usize].copy_from_slice(src_row);
        }
        // Contiguous NV12: UV starts after coded height rows of Y.
        let uv_from_y_map = {
            let uv0 = (my.row_pitch as usize).saturating_mul(th as usize);
            let need = (my.row_pitch as usize).saturating_mul(ch as usize);
            // DepthPitch often spans Y+UV; if not, fall through to Map(1).
            let ok = !my.p.is_null() && (my.depth_pitch as usize >= uv0 + need || need == 0);
            if ok {
                let mut uvbuf = vec![0u8; (cw * ch * 2) as usize];
                for r in 0..ch as usize {
                    let row = std::slice::from_raw_parts(my.p.add(uv0 + r * my.row_pitch as usize), (cw * 2) as usize);
                    uvbuf[r * (cw as usize) * 2..(r + 1) * (cw as usize) * 2].copy_from_slice(row);
                }
                Some(uvbuf)
            } else {
                None
            }
        };
        unmap(ctx, sn, 0);
        let uvbuf = if let Some(u) = uv_from_y_map {
            u
        } else {
            let mut muv = MappedSub { p: ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
            if map(ctx, sn, 1, 1, 0, &mut muv) < 0 || muv.p.is_null() {
                mfcom::release(sn);
                return None;
            }
            let mut uvbuf = vec![0u8; (cw * ch * 2) as usize];
            for r in 0..ch as usize {
                let src_row = std::slice::from_raw_parts(muv.p.add(r * muv.row_pitch as usize), (cw * 2) as usize);
                uvbuf[r * (cw as usize) * 2..(r + 1) * (cw as usize) * 2].copy_from_slice(src_row);
            }
            unmap(ctx, sn, 1);
            uvbuf
        };
        mfcom::release(sn);
        Some((ybuf, uvbuf))
    })();
    let (ybuf, mut uvbuf) = if let Some(v) = from_nv12 {
        if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
            eprintln!("dxgl: upload via NV12 staging");
        }
        v
    } else {
        let sy = staging(w, h, DXGI_FORMAT_R8_UNORM);
        let suv = staging(cw, ch, DXGI_FORMAT_R8G8_UNORM);
        if sy.is_null() || suv.is_null() {
            if !sy.is_null() {
                mfcom::release(sy);
            }
            if !suv.is_null() {
                mfcom::release(suv);
            }
            return false;
        }
        let box_y = D3d11Box { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        let box_uv = D3d11Box { left: 0, top: 0, front: 0, right: cw, bottom: ch, back: 1 };
        copy(ctx, sy, 0, 0, 0, 0, src, y_sub, &box_y);
        copy(ctx, suv, 0, 0, 0, 0, src, uv_sub, &box_uv);
        let mut my = MappedSub { p: ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
        if map(ctx, sy, 0, 1, 0, &mut my) < 0 || my.p.is_null() {
            mfcom::release(sy);
            mfcom::release(suv);
            return false;
        }
        let mut ybuf = vec![0u8; (w * h) as usize];
        for r in 0..h as usize {
            let src_row = std::slice::from_raw_parts(my.p.add(r * my.row_pitch as usize), w as usize);
            ybuf[r * w as usize..(r + 1) * w as usize].copy_from_slice(src_row);
        }
        unmap(ctx, sy, 0);
        let mut muv = MappedSub { p: ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
        if map(ctx, suv, 0, 1, 0, &mut muv) < 0 || muv.p.is_null() {
            mfcom::release(sy);
            mfcom::release(suv);
            return false;
        }
        let mut uvbuf = vec![0u8; (cw * ch * 2) as usize];
        for r in 0..ch as usize {
            let src_row = std::slice::from_raw_parts(muv.p.add(r * muv.row_pitch as usize), (cw * 2) as usize);
            uvbuf[r * (cw as usize) * 2..(r + 1) * (cw as usize) * 2].copy_from_slice(src_row);
        }
        unmap(ctx, suv, 0);
        mfcom::release(sy);
        mfcom::release(suv);
        if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
            eprintln!("dxgl: upload via R8/RG8 staging");
        }
        (ybuf, uvbuf)
    };
    // Guard: zero UV + non-trivial Y is the green-wash signature — use neutral chroma.
    let y_mean = ybuf.iter().map(|&b| b as u64).sum::<u64>() / ybuf.len().max(1) as u64;
    let uv_sum: u64 = uvbuf.iter().map(|&b| b as u64).sum();
    if y_mean > 8 && uv_sum == 0 {
        if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
            eprintln!("dxgl: UV plane empty (y_mean={y_mean}); neutral chroma");
        }
        uvbuf.fill(128);
    } else if std::env::var_os("TIEPHOID_DXGL_TRACE").is_some() {
        let uv_mean = uv_sum / uvbuf.len().max(1) as u64;
        eprintln!("dxgl: y_mean={y_mean} uv_mean={uv_mean}");
    }
    (fns.gl_bind)(GL_TEXTURE_2D, gl_y);
    (fns.gl_tex_sub)(GL_TEXTURE_2D, 0, 0, 0, w as i32, h as i32, GL_RED, GL_UNSIGNED_BYTE, ybuf.as_ptr() as *const c_void);
    (fns.gl_bind)(GL_TEXTURE_2D, gl_uv);
    (fns.gl_tex_sub)(GL_TEXTURE_2D, 0, 0, 0, cw as i32, ch as i32, GL_RG, GL_UNSIGNED_BYTE, uvbuf.as_ptr() as *const c_void);
    true
}

pub fn unlock_draw(token: &Nv12Token) {
    let i = token.slot as usize;
    let (dx_device, unlock, mut objs) = {
        let g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(b) = g.as_ref() else { return };
        let Some(slot) = b.slots.get(i) else { return };
        if slot.gen != token.gen {
            return;
        }
        (b.dx_device, b.fns.unlock, [slot.handle_y, slot.handle_uv])
    };
    // SAFETY: matching lock_draw on this device; unlock outside BRIDGE, under DX_GATE.
    let _dx = DX_GATE.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        let _ = unlock(dx_device, 1, objs.as_mut_ptr());
        let _ = unlock(dx_device, 1, objs[1..].as_mut_ptr());
    }
}

/// Build a CPU planar frame from a live share slot (for `rgb()` / FX).
pub fn materialize(token: &Nv12Token) -> Option<crate::media::av1_decode::Frame> {
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    let b = g.as_mut()?;
    let slot = b.slots.get(token.slot as usize)?;
    if slot.gen != token.gen || !slot.live || slot.d3d_y.is_null() {
        return None;
    }
    let (w, h) = (token.width as usize, token.height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    // SAFETY: staging copies from bridge-owned shared textures.
    unsafe { materialize_planes(b.d3d, b.ctx, slot.d3d_y, slot.d3d_uv, w, h, cw, ch) }
}

static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);
/// Serialises D3D copies and WGL interop on the shared device (decode vs GL threads).
static DX_GATE: Mutex<()> = Mutex::new(());
static SLOT_RETAIN: [AtomicU64; SLOT_N] = [const { AtomicU64::new(0) }; SLOT_N];
const SLOT_N: usize = 8;

fn retain_slot(slot: u8, gen: u64) {
    let i = slot as usize;
    if i >= SLOT_N {
        return;
    }
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = g.as_mut() {
        if let Some(s) = b.slots.get_mut(i) {
            if s.gen == gen && s.live {
                s.refs = s.refs.saturating_add(1);
                SLOT_RETAIN[i].fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn release_slot(slot: u8, gen: u64) {
    let i = slot as usize;
    if i >= SLOT_N {
        return;
    }
    // try_lock: Drop may run while the decode thread briefly holds BRIDGE; never block Drop.
    let Ok(mut g) = BRIDGE.try_lock() else {
        SLOT_RETAIN[i].fetch_sub(1, Ordering::Relaxed);
        return;
    };
    if let Some(b) = g.as_mut() {
        if let Some(s) = b.slots.get_mut(i) {
            if s.gen == gen && s.live {
                s.refs = s.refs.saturating_sub(1);
                SLOT_RETAIN[i].fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct InteropFns {
    register: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void,
    unregister: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    lock: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    unlock: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    gl_gen: unsafe extern "system" fn(i32, *mut u32),
    gl_del: unsafe extern "system" fn(i32, *const u32),
    gl_bind: unsafe extern "system" fn(u32, u32),
    gl_tex_image: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    gl_tex_sub: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    gl_tex_param: unsafe extern "system" fn(u32, u32, i32),
}

impl InteropFns {
    // (Each field's type says what its pointer is.)
    #[allow(clippy::missing_transmute_annotations)]
    unsafe fn load(load: &dyn Fn(&str) -> *const c_void) -> Self {
        Self {
            register: std::mem::transmute(load("wglDXRegisterObjectNV")),
            unregister: std::mem::transmute(load("wglDXUnregisterObjectNV")),
            lock: std::mem::transmute(load("wglDXLockObjectsNV")),
            unlock: std::mem::transmute(load("wglDXUnlockObjectsNV")),
            gl_gen: std::mem::transmute(load("glGenTextures")),
            gl_del: std::mem::transmute(load("glDeleteTextures")),
            gl_bind: std::mem::transmute(load("glBindTexture")),
            gl_tex_image: std::mem::transmute(load("glTexImage2D")),
            gl_tex_sub: std::mem::transmute(load("glTexSubImage2D")),
            gl_tex_param: std::mem::transmute(load("glTexParameteri")),
        }
    }
}

struct Slot {
    live: bool,
    refs: u32,
    gen: u64,
    w: u32,
    h: u32,
    d3d_y: P,
    d3d_uv: P,
    gl_y: u32,
    gl_uv: u32,
    handle_y: *mut c_void,
    handle_uv: *mut c_void,
    /// MF NV12 texture held until after WGL register (copy-before-register hangs Lock on Arc).
    pending_src: P,
    pending_slice: u32,
    /// True after a successful Y+UV `gl_upload_from_mf` for this generation.
    pixels_ready: std::sync::atomic::AtomicBool,
}

impl Slot {
    fn empty() -> Self {
        Self {
            live: false,
            refs: 0,
            gen: 0,
            w: 0,
            h: 0,
            d3d_y: ptr::null_mut(),
            d3d_uv: ptr::null_mut(),
            gl_y: 0,
            gl_uv: 0,
            handle_y: ptr::null_mut(),
            handle_uv: ptr::null_mut(),
            pending_src: ptr::null_mut(),
            pending_slice: 0,
            pixels_ready: AtomicBool::new(false),
        }
    }
}

struct Bridge {
    attached: bool,
    dx_device: *mut c_void,
    d3d: P,
    ctx: P,
    fns: InteropFns,
    slots: [Slot; SLOT_N],
    next: usize,
}

// SAFETY: Bridge is only used behind a Mutex; D3D device is multithread-protected.
unsafe impl Send for Bridge {}

impl Bridge {
    unsafe fn destroy_slots(&mut self) {
        for i in 0..SLOT_N {
            self.teardown_slot(i);
        }
        if !self.ctx.is_null() {
            mfcom::release(self.ctx);
            self.ctx = ptr::null_mut();
        }
        self.attached = false;
    }

    unsafe fn teardown_slot(&mut self, i: usize) {
        let s = &mut self.slots[i];
        if !s.handle_y.is_null() {
            (self.fns.unregister)(self.dx_device, s.handle_y);
            s.handle_y = ptr::null_mut();
        }
        if !s.handle_uv.is_null() {
            (self.fns.unregister)(self.dx_device, s.handle_uv);
            s.handle_uv = ptr::null_mut();
        }
        if s.gl_y != 0 || s.gl_uv != 0 {
            let t = [s.gl_y, s.gl_uv];
            (self.fns.gl_del)(2, t.as_ptr());
            s.gl_y = 0;
            s.gl_uv = 0;
        }
        if !s.d3d_y.is_null() {
            mfcom::release(s.d3d_y);
            s.d3d_y = ptr::null_mut();
        }
        if !s.d3d_uv.is_null() {
            mfcom::release(s.d3d_uv);
            s.d3d_uv = ptr::null_mut();
        }
        if !s.pending_src.is_null() {
            mfcom::release(s.pending_src);
            s.pending_src = ptr::null_mut();
            s.pending_slice = 0;
        }
        s.pixels_ready.store(false, Ordering::Release);
        s.live = false;
        s.refs = 0;
        s.w = 0;
        s.h = 0;
    }

    /// D3D share textures only (safe from the decode thread). GL register is deferred to [`ensure_gl`].
    unsafe fn ensure_d3d(&mut self, i: usize, w: u32, h: u32) -> bool {
        let need = {
            let s = &self.slots[i];
            !s.live || s.w != w || s.h != h || s.d3d_y.is_null()
        };
        if !need {
            return true;
        }
        self.teardown_slot(i);
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        let y = create_tex(self.d3d, w, h, DXGI_FORMAT_R8_UNORM);
        let uv = create_tex(self.d3d, cw, ch, DXGI_FORMAT_R8G8_UNORM);
        if y.is_null() || uv.is_null() {
            if !y.is_null() {
                mfcom::release(y);
            }
            if !uv.is_null() {
                mfcom::release(uv);
            }
            return false;
        }
        static GEN: AtomicU64 = AtomicU64::new(1);
        let gen = GEN.fetch_add(1, Ordering::Relaxed);
        self.slots[i] = Slot {
            live: true,
            refs: 0,
            gen,
            w,
            h,
            d3d_y: y,
            d3d_uv: uv,
            gl_y: 0,
            gl_uv: 0,
            handle_y: ptr::null_mut(),
            handle_uv: ptr::null_mut(),
            pending_src: ptr::null_mut(),
            pending_slice: 0,
            pixels_ready: AtomicBool::new(false),
        };
        true
    }

    /// Prepare a ring slot; GPU copy is deferred until after WGL register on the GL thread.
    unsafe fn prepare_import(&mut self, w: u32, h: u32, src: P, slice: u32) -> Option<(usize, u64)> {
        let mut idx = None;
        for k in 0..SLOT_N {
            let i = (self.next + k) % SLOT_N;
            if !self.slots[i].live || self.slots[i].refs == 0 {
                idx = Some(i);
                break;
            }
        }
        let i = idx?;
        self.next = (i + 1) % SLOT_N;
        if !self.ensure_d3d(i, w, h) {
            return None;
        }
        let s = &mut self.slots[i];
        if !s.pending_src.is_null() {
            mfcom::release(s.pending_src);
        }
        // AddRef source so the MF sample can be released after import returns.
        let addref: unsafe extern "system" fn(P) -> u32 = mfcom::method(src, 1);
        addref(src);
        s.pending_src = src;
        s.pending_slice = slice;
        s.pixels_ready.store(false, Ordering::Release);
        s.refs = 1;
        Some((i, s.gen))
    }
}

/// Import an NV12 `ID3D11Texture2D`: keep a pending source until the GL thread
/// registers the share textures, then copy (register-before-copy; Lock hangs on
/// Arc if we copy first).
pub fn import_nv12(tex: P, array_slice: u32, w: u32, h: u32) -> Option<Nv12Token> {
    if tex.is_null() || w < 2 || h < 2 {
        return None;
    }
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    let b = g.as_mut()?;
    if !b.attached {
        return None;
    }
    // SAFETY: bridge owns slots; AddRef on `tex` inside prepare_import.
    let (i, gen) = unsafe { b.prepare_import(w, h, tex, array_slice)? };
    Some(Nv12Token { slot: i as u8, gen, width: w, height: h })
}

#[repr(C)]
struct D3d11Box {
    left: u32,
    top: u32,
    front: u32,
    right: u32,
    bottom: u32,
    back: u32,
}

#[repr(C)]
struct D3d11Texture2dDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    bind_flags: u32,
    cpu_access: u32,
    misc_flags: u32,
}

const DXGI_FORMAT_R8_UNORM: u32 = 61;
const DXGI_FORMAT_R8G8_UNORM: u32 = 49;
const DXGI_FORMAT_NV12: u32 = 103;
const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_R8: i32 = 0x8229;
const GL_RG8: i32 = 0x822B;
const GL_RED: u32 = 0x1903;
const GL_RG: u32 = 0x8227;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_LINEAR: i32 = 0x2601;
const GL_CLAMP_TO_EDGE: i32 = 0x812F;
const GL_TEXTURE_WRAP_S: u32 = 0x2802;
const GL_TEXTURE_WRAP_T: u32 = 0x2803;
const IID_ID3D11TEXTURE2D: mfcom::GUID = mfcom::guid(0x6f15aaf2, 0xd208, 0x4e89, [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c]);

unsafe fn immediate_context(d3d: P) -> P {
    // ID3D11Device::GetImmediateContext = vtable 40.
    let get: unsafe extern "system" fn(P, *mut P) = mfcom::method(d3d, 40);
    let mut ctx: P = ptr::null_mut();
    get(d3d, &mut ctx);
    ctx
}

/// `ID3D11Texture2D::GetDesc`.
unsafe fn tex2d_desc(tex: P) -> D3d11Texture2dDesc {
    // GetDesc = vtable 10 on ID3D11Texture2D.
    let get: unsafe extern "system" fn(P, *mut D3d11Texture2dDesc) = mfcom::method(tex, 10);
    let mut desc = std::mem::zeroed::<D3d11Texture2dDesc>();
    get(tex, &mut desc);
    desc
}

unsafe fn create_tex(d3d: P, w: u32, h: u32, format: u32) -> P {
    // SRV+RTV + SHARED (same as smoke_share_r8). If RTV is refused for this
    // format (some drivers reject RG8 RTV), fall back to SRV-only.
    let t = create_tex_flags(d3d, w, h, format, 0x2, 0x8 | 0x20);
    if !t.is_null() {
        t
    } else {
        create_tex_flags(d3d, w, h, format, 0x2, 0x8)
    }
}

unsafe fn create_tex_flags(d3d: P, w: u32, h: u32, format: u32, misc: u32, bind: u32) -> P {
    let create: unsafe extern "system" fn(P, *const D3d11Texture2dDesc, *const c_void, *mut P) -> i32 = mfcom::method(d3d, 5);
    let desc = D3d11Texture2dDesc {
        width: w,
        height: h,
        mip_levels: 1,
        array_size: 1,
        format,
        sample_count: 1,
        sample_quality: 0,
        usage: 0,
        bind_flags: bind,
        cpu_access: 0,
        misc_flags: misc,
    };
    let mut tex: P = ptr::null_mut();
    if create(d3d, &desc, ptr::null(), &mut tex) < 0 {
        ptr::null_mut()
    } else {
        tex
    }
}

unsafe fn alloc_gl_tex(fns: &InteropFns, id: u32, w: u32, h: u32, internal: i32, format: u32) {
    (fns.gl_bind)(GL_TEXTURE_2D, id);
    (fns.gl_tex_param)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    (fns.gl_tex_param)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    (fns.gl_tex_param)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    (fns.gl_tex_param)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    // UV (RG8): seed neutral chroma (128,128) so a missed upload cannot paint BT.709 green.
    if format == GL_RG {
        let n = (w as usize).saturating_mul(h as usize).saturating_mul(2);
        let neutral = vec![128u8; n];
        (fns.gl_tex_image)(GL_TEXTURE_2D, 0, internal, w as i32, h as i32, 0, format, GL_UNSIGNED_BYTE, neutral.as_ptr() as *const c_void);
    } else {
        (fns.gl_tex_image)(GL_TEXTURE_2D, 0, internal, w as i32, h as i32, 0, format, GL_UNSIGNED_BYTE, ptr::null());
    }
}

#[repr(C)]
struct MappedSub {
    p: *mut u8,
    row_pitch: u32,
    depth_pitch: u32,
}

unsafe fn materialize_planes(
    d3d: P,
    ctx: P,
    y_tex: P,
    uv_tex: P,
    w: usize,
    h: usize,
    cw: usize,
    ch: usize,
) -> Option<crate::media::av1_decode::Frame> {
    if ctx.is_null() {
        return None;
    }
    let create: unsafe extern "system" fn(P, *const D3d11Texture2dDesc, *const c_void, *mut P) -> i32 = mfcom::method(d3d, 5);
    let copy: unsafe extern "system" fn(P, P, u32, u32, u32, u32, P, u32, *const D3d11Box) = mfcom::method(ctx, 46);
    let map: unsafe extern "system" fn(P, P, u32, u32, u32, *mut MappedSub) -> i32 = mfcom::method(ctx, 14);
    let unmap: unsafe extern "system" fn(P, P, u32) = mfcom::method(ctx, 15);
    let staging = |w: u32, h: u32, format: u32| -> P {
        let desc = D3d11Texture2dDesc {
            width: w,
            height: h,
            mip_levels: 1,
            array_size: 1,
            format,
            sample_count: 1,
            sample_quality: 0,
            usage: 3,
            bind_flags: 0,
            cpu_access: 0x20000,
            misc_flags: 0,
        };
        let mut t: P = ptr::null_mut();
        if create(d3d, &desc, ptr::null(), &mut t) < 0 {
            ptr::null_mut()
        } else {
            t
        }
    };
    let sy = staging(w as u32, h as u32, DXGI_FORMAT_R8_UNORM);
    let suv = staging(cw as u32, ch as u32, DXGI_FORMAT_R8G8_UNORM);
    if sy.is_null() || suv.is_null() {
        if !sy.is_null() {
            mfcom::release(sy);
        }
        if !suv.is_null() {
            mfcom::release(suv);
        }
        return None;
    }
    let box_y = D3d11Box { left: 0, top: 0, front: 0, right: w as u32, bottom: h as u32, back: 1 };
    let box_uv = D3d11Box { left: 0, top: 0, front: 0, right: cw as u32, bottom: ch as u32, back: 1 };
    copy(ctx, sy, 0, 0, 0, 0, y_tex, 0, &box_y);
    copy(ctx, suv, 0, 0, 0, 0, uv_tex, 0, &box_uv);
    let mut my = MappedSub { p: ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
    if map(ctx, sy, 0, 1, 0, &mut my) < 0 || my.p.is_null() {
        mfcom::release(sy);
        mfcom::release(suv);
        return None;
    }
    let pitch = my.row_pitch as usize;
    let mut y = vec![0u16; w * h];
    for r in 0..h {
        let src = std::slice::from_raw_parts(my.p.add(r * pitch), w);
        for (x, &b) in src.iter().enumerate() {
            y[r * w + x] = b as u16;
        }
    }
    unmap(ctx, sy, 0);
    let mut muv = MappedSub { p: ptr::null_mut(), row_pitch: 0, depth_pitch: 0 };
    let (mut u, mut v) = (vec![0u16; cw * ch], vec![0u16; cw * ch]);
    if map(ctx, suv, 0, 1, 0, &mut muv) >= 0 && !muv.p.is_null() {
        let up = muv.row_pitch as usize;
        for r in 0..ch {
            let src = std::slice::from_raw_parts(muv.p.add(r * up), cw * 2);
            for c in 0..cw {
                u[r * cw + c] = src[2 * c] as u16;
                v[r * cw + c] = src[2 * c + 1] as u16;
            }
        }
        unmap(ctx, suv, 0);
    }
    mfcom::release(sy);
    mfcom::release(suv);
    Some(crate::media::av1_decode::Frame {
        planes: vec![
            crate::media::av1_decode::Plane { data: y, stride: w, width: w, height: h },
            crate::media::av1_decode::Plane { data: u, stride: cw, width: cw, height: ch },
            crate::media::av1_decode::Plane { data: v, stride: cw, width: cw, height: ch },
        ],
        width: w,
        height: h,
        bit_depth: 8,
        sub_x: true,
        sub_y: true,
    })
}

/// Hidden-window WGL + shared D3D11 device: prove DX↔GL texture share works.
#[cfg(test)]
fn smoke_share_r8() -> Smoke {
    // SAFETY: creates a private hidden window/context; all COM/GL objects are
    // released before return; no shared global GL state is mutated for the UI.
    unsafe { smoke_share_r8_inner() }
}

#[cfg(test)]
unsafe fn smoke_share_r8_inner() -> Smoke {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "\0".encode_utf16().collect();
    let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0x8000_0000, 0, 0, 1, 1, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    if hwnd.is_null() {
        return Smoke::Failed("no hidden window".into());
    }
    let dc = GetDC(hwnd);
    let mut pfd = [0u8; 40];
    pfd[0] = 40;
    pfd[2] = 1;
    pfd[4..8].copy_from_slice(&(0x20u32 | 0x4).to_le_bytes());
    pfd[9] = 32;
    let fmt = ChoosePixelFormat(dc, pfd.as_ptr());
    if fmt == 0 || SetPixelFormat(dc, fmt, pfd.as_ptr()) == 0 {
        ReleaseDC(hwnd, dc);
        DestroyWindow(hwnd);
        return Smoke::Failed("no pixel format".into());
    }
    let ctx = wglCreateContext(dc);
    if ctx.is_null() || wglMakeCurrent(dc, ctx) == 0 {
        ReleaseDC(hwnd, dc);
        DestroyWindow(hwnd);
        return Smoke::Failed("no WGL context".into());
    }
    let dll = LoadLibraryA(c"opengl32.dll".as_ptr() as *const u8);
    let load = |name: &str| -> *const c_void {
        let c = CString::new(name).unwrap();
        let p = wglGetProcAddress(c.as_ptr() as *const u8);
        if (p as isize) > 3 || (p as isize) < -1 {
            p
        } else {
            GetProcAddress(dll, c.as_ptr() as *const u8)
        }
    };
    if !dx_interop_entry_points(&load) {
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::NoInterop;
    }
    let Some(d3d) = mfcom::d3d11_device() else {
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::NoD3d;
    };

    type Open = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
    type Close = unsafe extern "system" fn(*mut c_void) -> i32;
    type Register = unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void;
    type Unregister = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
    type Lock = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    type Unlock = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;
    let open: Open = std::mem::transmute(load("wglDXOpenDeviceNV"));
    let close: Close = std::mem::transmute(load("wglDXCloseDeviceNV"));
    let register: Register = std::mem::transmute(load("wglDXRegisterObjectNV"));
    let unregister: Unregister = std::mem::transmute(load("wglDXUnregisterObjectNV"));
    let lock: Lock = std::mem::transmute(load("wglDXLockObjectsNV"));
    let unlock: Unlock = std::mem::transmute(load("wglDXUnlockObjectsNV"));

    let dx_dev = open(d3d);
    if dx_dev.is_null() {
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::OpenFailed;
    }

    let create_tex: unsafe extern "system" fn(P, *const D3d11Texture2dDesc, *const c_void, *mut P) -> i32 = mfcom::method(d3d, 5);
    let desc = D3d11Texture2dDesc {
        width: 64,
        height: 64,
        mip_levels: 1,
        array_size: 1,
        format: DXGI_FORMAT_R8_UNORM,
        sample_count: 1,
        sample_quality: 0,
        usage: 0,
        bind_flags: 0x8 | 0x20,
        cpu_access: 0,
        misc_flags: 0x2,
    };
    let mut tex: P = ptr::null_mut();
    if create_tex(d3d, &desc, ptr::null(), &mut tex) < 0 || tex.is_null() {
        close(dx_dev);
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::Failed("CreateTexture2D".into());
    }

    let gl_gen: unsafe extern "system" fn(i32, *mut u32) = std::mem::transmute(load("glGenTextures"));
    let gl_bind: unsafe extern "system" fn(u32, u32) = std::mem::transmute(load("glBindTexture"));
    let gl_tex_image: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void) = std::mem::transmute(load("glTexImage2D"));
    let gl_del: unsafe extern "system" fn(i32, *const u32) = std::mem::transmute(load("glDeleteTextures"));
    let mut gl_tex = 0u32;
    gl_gen(1, &mut gl_tex);
    gl_bind(GL_TEXTURE_2D, gl_tex);
    gl_tex_image(GL_TEXTURE_2D, 0, GL_R8, 64, 64, 0, GL_RED, GL_UNSIGNED_BYTE, ptr::null());

    const WGL_ACCESS_READ_WRITE_NV: u32 = 0x0001;
    let handle = register(dx_dev, tex, gl_tex, GL_TEXTURE_2D, WGL_ACCESS_READ_WRITE_NV);
    if handle.is_null() {
        gl_del(1, &gl_tex);
        mfcom::release(tex);
        close(dx_dev);
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::Failed("wglDXRegisterObjectNV".into());
    }
    let mut objs = [handle];
    if lock(dx_dev, 1, objs.as_mut_ptr()) == 0 {
        unregister(dx_dev, handle);
        gl_del(1, &gl_tex);
        mfcom::release(tex);
        close(dx_dev);
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::Failed("wglDXLockObjectsNV".into());
    }
    unlock(dx_dev, 1, objs.as_mut_ptr());
    unregister(dx_dev, handle);
    gl_del(1, &gl_tex);
    mfcom::release(tex);
    close(dx_dev);
    cleanup_gl(hwnd, dc, ctx);
    Smoke::Ok
}

/// IID for QI of decoder surfaces.
pub const fn iid_texture2d() -> mfcom::GUID {
    IID_ID3D11TEXTURE2D
}

#[cfg(test)]
unsafe fn cleanup_gl(hwnd: *mut c_void, dc: *mut c_void, ctx: *mut c_void) {
    wglMakeCurrent(ptr::null_mut(), ptr::null_mut());
    wglDeleteContext(ctx);
    ReleaseDC(hwnd, dc);
    DestroyWindow(hwnd);
}

#[cfg(test)]
#[link(name = "user32")]
extern "system" {
    fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: *mut c_void, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> *mut c_void;
    fn GetDC(h: *mut c_void) -> *mut c_void;
    fn ReleaseDC(h: *mut c_void, dc: *mut c_void) -> i32;
    fn DestroyWindow(h: *mut c_void) -> i32;
}
#[cfg(test)]
#[allow(clashing_extern_declarations)]
#[link(name = "gdi32")]
extern "system" {
    fn ChoosePixelFormat(dc: *mut c_void, pfd: *const u8) -> i32;
    fn SetPixelFormat(dc: *mut c_void, format: i32, pfd: *const u8) -> i32;
}
#[cfg(test)]
#[link(name = "opengl32")]
extern "system" {
    fn wglCreateContext(dc: *mut c_void) -> *mut c_void;
    fn wglMakeCurrent(dc: *mut c_void, ctx: *mut c_void) -> i32;
    fn wglDeleteContext(ctx: *mut c_void) -> i32;
    fn wglGetProcAddress(name: *const u8) -> *const c_void;
}
#[cfg(test)]
#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryA(name: *const u8) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *const c_void;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dx_gl_share_smoke() {
        let r = smoke_share_r8();
        eprintln!("dxgl smoke: {r:?}");
        match r {
            Smoke::Ok | Smoke::NoInterop | Smoke::NoD3d | Smoke::OpenFailed => {}
            Smoke::Failed(msg) => panic!("unexpected DX↔GL smoke failure: {msg}"),
        }
    }

    /// Hidden WGL + bridge + one Media Foundation frame → NV12 share token + lock.
    #[test]
    #[ignore = "run alone: it shares the graphics bridge with the other tests (the feature is off)"]
    fn mf_nv12_import_lock() {
        let candidates = [
            std::path::Path::new("../samples/Cinestudy Project 1 Shot 01.mp4"),
            std::path::Path::new("../samples/Sample_1.mkv"),
        ];
        let Some(sample) = candidates.iter().find(|p| p.exists()) else {
            eprintln!("mf_nv12_import_lock: no sample, skip");
            return;
        };
        // SAFETY: private hidden context; attach/detach cleaned before return.
        let ok = unsafe { mf_nv12_import_lock_inner(sample) };
        eprintln!("mf_nv12_import_lock ({}): {ok}", sample.display());
        assert!(ok, "expected DXGI NV12 share + GL lock on this Arc stack");
    }
}

#[cfg(test)]
unsafe fn mf_nv12_import_lock_inner(path: &std::path::Path) -> bool {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "\0".encode_utf16().collect();
    let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0x8000_0000, 0, 0, 1, 1, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    if hwnd.is_null() {
        return false;
    }
    let dc = GetDC(hwnd);
    let mut pfd = [0u8; 40];
    pfd[0] = 40;
    pfd[2] = 1;
    pfd[4..8].copy_from_slice(&(0x20u32 | 0x4).to_le_bytes());
    pfd[9] = 32;
    let fmt = ChoosePixelFormat(dc, pfd.as_ptr());
    if fmt == 0 || SetPixelFormat(dc, fmt, pfd.as_ptr()) == 0 {
        ReleaseDC(hwnd, dc);
        DestroyWindow(hwnd);
        return false;
    }
    let ctx = wglCreateContext(dc);
    if ctx.is_null() || wglMakeCurrent(dc, ctx) == 0 {
        ReleaseDC(hwnd, dc);
        DestroyWindow(hwnd);
        return false;
    }
    let dll = LoadLibraryA(c"opengl32.dll".as_ptr() as *const u8);
    let load = |name: &str| -> *const c_void {
        let c = CString::new(name).unwrap();
        let p = wglGetProcAddress(c.as_ptr() as *const u8);
        if (p as isize) > 3 || (p as isize) < -1 {
            p
        } else {
            GetProcAddress(dll, c.as_ptr() as *const u8)
        }
    };
    if !dx_interop_entry_points(&load) {
        cleanup_gl(hwnd, dc, ctx);
        return false;
    }
    let Some(d3d) = mfcom::d3d11_device() else {
        cleanup_gl(hwnd, dc, ctx);
        return false;
    };
    type Open = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
    type Close = unsafe extern "system" fn(*mut c_void) -> i32;
    let open: Open = std::mem::transmute(load("wglDXOpenDeviceNV"));
    let close: Close = std::mem::transmute(load("wglDXCloseDeviceNV"));
    let dx_dev = open(d3d);
    if dx_dev.is_null() {
        cleanup_gl(hwnd, dc, ctx);
        return false;
    }
    let info = match crate::media::probe(path) {
        Ok(i) => i,
        Err(_) => {
            close(dx_dev);
            cleanup_gl(hwnd, dc, ctx);
            return false;
        }
    };
    let Some(v) = info.video() else {
        close(dx_dev);
        cleanup_gl(hwnd, dc, ctx);
        return false;
    };
    // Attach before open so decode-thread try_dxgi_gl sees the bridge.
    if !attach(dx_dev, &load) {
        close(dx_dev);
        cleanup_gl(hwnd, dc, ctx);
        return false;
    }
    eprintln!("bridge_ready={}", bridge_ready());
    // Same-thread MF reader (no Ahead) so WGL lock is not racing a decode worker.
    crate::platform::hwdec::set_sync_close(true);
    let got = match crate::platform::hwdec::decode_one_nv12_token(path, v.width as usize, v.height as usize) {
        Ok(Some((f, tok))) => {
            let empty = f.planes.first().is_some_and(|p| p.data.is_empty());
            eprintln!("DXGI token slot={} empty_planes={empty}", tok.slot);
            eprintln!("locking share slot={}", tok.slot);
            let locked = lock_draw(&tok).is_some();
            if locked {
                unlock_draw(&tok);
            }
            eprintln!("lock: {locked}");
            empty && locked
        }
        Ok(None) => {
            eprintln!("decode_one: CPU path / no token");
            false
        }
        Err(e) => {
            eprintln!("decode_one: {e}");
            false
        }
    };
    crate::platform::hwdec::set_sync_close(false);
    detach();
    close(dx_dev);
    cleanup_gl(hwnd, dc, ctx);
    got
}
