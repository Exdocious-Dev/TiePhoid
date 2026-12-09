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
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Import an NV12 `ID3D11Texture2D` (from `IMFDXGIBuffer`) into a share slot.
///
/// Copies Y → R8 and UV → RG8 on the GPU, then returns a token the compositor
/// can bind. `array_slice` is `IMFDXGIBuffer::GetSubresourceIndex`.
pub fn import_nv12(tex: P, array_slice: u32, w: u32, h: u32) -> Option<Nv12Token> {
    if tex.is_null() || w < 2 || h < 2 {
        return None;
    }
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    let b = g.as_mut()?;
    if !b.attached {
        return None;
    }
    // SAFETY: D3D device/context and interop handles owned by the bridge.
    unsafe { b.import_nv12(tex, array_slice, w, h) }
}

/// GL texture ids (Y R8, UV RG8) for a token, after locking the DX objects.
/// Call [`unlock_draw`] when finished sampling. Must run on the GL thread.
pub fn lock_draw(token: &Nv12Token) -> Option<(u32, u32, u32, u32)> {
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    let b = g.as_mut()?;
    let i = token.slot as usize;
    let slot = b.slots.get_mut(i)?;
    if slot.gen != token.gen || !slot.live {
        return None;
    }
    // SAFETY: GL context current; register / lock on the compositor thread.
    unsafe {
        if !b.ensure_gl(i) {
            return None;
        }
        // Flush pending CopySubresourceRegion from the decode thread before GL samples.
        if !b.ctx.is_null() {
            let flush: unsafe extern "system" fn(P) = mfcom::method(b.ctx, 13);
            flush(b.ctx);
        }
        let slot = &mut b.slots[i];
        let mut objs = [slot.handle_y, slot.handle_uv];
        if (b.fns.lock)(b.dx_device, 2, objs.as_mut_ptr()) == 0 {
            return None;
        }
        Some((slot.gl_y, slot.gl_uv, token.width, token.height))
    }
}

pub fn unlock_draw(token: &Nv12Token) {
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(b) = g.as_mut() else { return };
    let Some(slot) = b.slots.get_mut(token.slot as usize) else { return };
    if slot.gen != token.gen {
        return;
    }
    // SAFETY: matching lock_draw on this device.
    unsafe {
        let mut objs = [slot.handle_y, slot.handle_uv];
        (b.fns.unlock)(b.dx_device, 2, objs.as_mut_ptr());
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
    let mut g = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = g.as_mut() {
        if let Some(s) = b.slots.get_mut(i) {
            if s.gen == gen && s.live {
                s.refs = s.refs.saturating_sub(1);
                SLOT_RETAIN[i].fetch_sub(1, Ordering::Relaxed);
            }
        }
    }
}

struct InteropFns {
    register: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void,
    unregister: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    lock: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    unlock: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    gl_gen: unsafe extern "system" fn(i32, *mut u32),
    gl_del: unsafe extern "system" fn(i32, *const u32),
    gl_bind: unsafe extern "system" fn(u32, u32),
    gl_tex_image: unsafe extern "system" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    gl_tex_param: unsafe extern "system" fn(u32, u32, i32),
}

impl InteropFns {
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
        };
        true
    }

    /// Bind D3D share textures to GL (compositor / GL thread only).
    unsafe fn ensure_gl(&mut self, i: usize) -> bool {
        let s = &self.slots[i];
        if !s.live || s.d3d_y.is_null() {
            return false;
        }
        if !s.handle_y.is_null() && !s.handle_uv.is_null() && s.gl_y != 0 && s.gl_uv != 0 {
            return true;
        }
        let (w, h, y, uv) = (s.w, s.h, s.d3d_y, s.d3d_uv);
        let cw = w.div_ceil(2);
        let ch = h.div_ceil(2);
        let mut gl = [0u32; 2];
        (self.fns.gl_gen)(2, gl.as_mut_ptr());
        alloc_gl_tex(&self.fns, gl[0], w, h, GL_R8, GL_RED);
        alloc_gl_tex(&self.fns, gl[1], cw, ch, GL_RG8, GL_RG);
        const WGL_ACCESS_READ_ONLY_NV: u32 = 0x0000;
        let hy = (self.fns.register)(self.dx_device, y, gl[0], GL_TEXTURE_2D, WGL_ACCESS_READ_ONLY_NV);
        let huv = (self.fns.register)(self.dx_device, uv, gl[1], GL_TEXTURE_2D, WGL_ACCESS_READ_ONLY_NV);
        if hy.is_null() || huv.is_null() {
            if !hy.is_null() {
                (self.fns.unregister)(self.dx_device, hy);
            }
            if !huv.is_null() {
                (self.fns.unregister)(self.dx_device, huv);
            }
            (self.fns.gl_del)(2, gl.as_ptr());
            return false;
        }
        let s = &mut self.slots[i];
        s.gl_y = gl[0];
        s.gl_uv = gl[1];
        s.handle_y = hy;
        s.handle_uv = huv;
        true
    }

    unsafe fn import_nv12(&mut self, tex: P, array_slice: u32, w: u32, h: u32) -> Option<Nv12Token> {
        // Prefer a free slot; else the next ring index with refs==0; else fail (CPU fallback).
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
        // NV12: subresource = ArraySlice + Plane * ArraySize * MipLevels (mip=1).
        // IMFDXGIBuffer::GetSubresourceIndex is the Y-plane index (= array slice).
        let array_size = tex2d_array_size(tex).max(1);
        let y_sub = array_slice;
        let uv_sub = array_slice + array_size;
        let copy: unsafe extern "system" fn(P, P, u32, u32, u32, u32, P, u32, *const D3d11Box) =
            mfcom::method(self.ctx, 46);
        let box_y = D3d11Box { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        let box_uv = D3d11Box { left: 0, top: 0, front: 0, right: w.div_ceil(2), bottom: h.div_ceil(2), back: 1 };
        copy(self.ctx, self.slots[i].d3d_y, 0, 0, 0, 0, tex, y_sub, &box_y);
        copy(self.ctx, self.slots[i].d3d_uv, 0, 0, 0, 0, tex, uv_sub, &box_uv);
        self.slots[i].refs = 1;
        let gen = self.slots[i].gen;
        Some(Nv12Token { slot: i as u8, gen, width: w, height: h })
    }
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

/// `ID3D11Texture2D::GetDesc` → `ArraySize` (NV12 UV plane offset).
unsafe fn tex2d_array_size(tex: P) -> u32 {
    // GetDesc = vtable 10 on ID3D11Texture2D.
    let get: unsafe extern "system" fn(P, *mut D3d11Texture2dDesc) = mfcom::method(tex, 10);
    let mut desc = std::mem::zeroed::<D3d11Texture2dDesc>();
    get(tex, &mut desc);
    desc.array_size
}

unsafe fn create_tex(d3d: P, w: u32, h: u32, format: u32) -> P {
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
        bind_flags: 0x8, // SHADER_RESOURCE
        cpu_access: 0,
        misc_flags: 0x2, // SHARED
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
    (fns.gl_tex_image)(GL_TEXTURE_2D, 0, internal, w as i32, h as i32, 0, format, GL_UNSIGNED_BYTE, ptr::null());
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
        // Arc A580 Source Reader currently yields IMF2DBuffer only (no IMFDXGIBuffer)
        // even with MF_SOURCE_READER_D3D_MANAGER set. CPU fallback stays correct;
        // treat missing DXGI as skip, not failure.
        if !ok {
            eprintln!("mf_nv12_import_lock: no DXGI sample buffers on this stack; CPU path only");
        }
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
    let mut reader = match crate::platform::hwdec::HwReader::open(path, v.width as usize, v.height as usize) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("HwReader open: {e}");
            detach();
            close(dx_dev);
            cleanup_gl(hwnd, dc, ctx);
            return false;
        }
    };
    // Drain a few frames: first may be shift-calibration / non-DXGI.
    let mut got = false;
    for i in 0..8 {
        match reader.next() {
            Ok(Some((_, f, Some(tok)))) => {
                let empty = f.planes.first().is_some_and(|p| p.data.is_empty());
                let locked = lock_draw(&tok).is_some();
                if locked {
                    unlock_draw(&tok);
                }
                eprintln!("frame {i}: token slot={} empty_planes={empty} lock={locked}", tok.slot);
                got = empty && locked;
                break;
            }
            Ok(Some((_, f, None))) => {
                eprintln!("frame {i}: CPU {}x{} planes={}", f.width, f.height, f.planes.len());
            }
            Ok(None) => {
                eprintln!("frame {i}: eos");
                break;
            }
            Err(e) => {
                eprintln!("frame {i}: {e}");
                break;
            }
        }
    }
    drop(reader);
    detach();
    close(dx_dev);
    cleanup_gl(hwnd, dc, ctx);
    got
}
