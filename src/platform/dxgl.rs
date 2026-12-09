//! WGL_NV_DX_interop helpers: share a D3D11 texture with an OpenGL texture
//! without a CPU round-trip (Windows GPU path).
//!
//! Built only on Windows. Call sites probe entry points first; when the driver
//! has no interop (common on non-NVIDIA), everything here stays unused and
//! the compositor keeps uploading planar YUV from CPU memory.

#![cfg(windows)]
#![allow(non_snake_case, dead_code)] // smoke + helpers are called from tests today; compositor wiring next

use super::gl::dx_interop_entry_points;
use super::mfcom;
use std::ffi::{c_void, CString};
use std::ptr;

/// Result of a one-shot register / lock / unlock / unregister smoke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Smoke {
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

/// Hidden-window WGL + shared D3D11 device: prove DX↔GL texture share works.
///
/// Safe to call from tests; does not touch the live UI compositor.
pub fn smoke_share_r8() -> Smoke {
    // SAFETY: creates a private hidden window/context; all COM/GL objects are
    // released before return; no shared global GL state is mutated for the UI.
    unsafe { smoke_share_r8_inner() }
}

unsafe fn smoke_share_r8_inner() -> Smoke {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let title: Vec<u16> = "\0".encode_utf16().collect();
    let hwnd = CreateWindowExW(
        0,
        class.as_ptr(),
        title.as_ptr(),
        0x8000_0000,
        0,
        0,
        1,
        1,
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
        ptr::null_mut(),
    );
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

    // ID3D11Device::CreateTexture2D (vtable index 5).
    let create_tex: unsafe extern "system" fn(
        *mut c_void,
        *const D3d11Texture2dDesc,
        *const c_void,
        *mut *mut c_void,
    ) -> i32 = mfcom::method(d3d, 5);
    let desc = D3d11Texture2dDesc {
        width: 64,
        height: 64,
        mip_levels: 1,
        array_size: 1,
        format: 61, // DXGI_FORMAT_R8_UNORM
        sample_count: 1,
        sample_quality: 0,
        usage: 0, // DEFAULT
        bind_flags: 0x8 | 0x20, // SHADER_RESOURCE | RENDER_TARGET
        cpu_access: 0,
        // SHARED so older interop can import; interop2 tolerates this too.
        misc_flags: 0x2,
    };
    let mut tex: *mut c_void = ptr::null_mut();
    if create_tex(d3d, &desc, ptr::null(), &mut tex) < 0 || tex.is_null() {
        close(dx_dev);
        cleanup_gl(hwnd, dc, ctx);
        return Smoke::Failed("CreateTexture2D".into());
    }

    let gl_gen: unsafe extern "system" fn(i32, *mut u32) =
        std::mem::transmute(load("glGenTextures"));
    let gl_bind: unsafe extern "system" fn(u32, u32) =
        std::mem::transmute(load("glBindTexture"));
    let gl_tex_image: unsafe extern "system" fn(
        u32,
        i32,
        i32,
        i32,
        i32,
        i32,
        u32,
        u32,
        *const c_void,
    ) = std::mem::transmute(load("glTexImage2D"));
    let gl_del: unsafe extern "system" fn(i32, *const u32) =
        std::mem::transmute(load("glDeleteTextures"));
    let mut gl_tex = 0u32;
    gl_gen(1, &mut gl_tex);
    const GL_TEXTURE_2D: u32 = 0x0DE1;
    const GL_R8: i32 = 0x8229;
    const GL_RED: u32 = 0x1903;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    gl_bind(GL_TEXTURE_2D, gl_tex);
    gl_tex_image(
        GL_TEXTURE_2D,
        0,
        GL_R8,
        64,
        64,
        0,
        GL_RED,
        GL_UNSIGNED_BYTE,
        ptr::null(),
    );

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

unsafe fn cleanup_gl(hwnd: *mut c_void, dc: *mut c_void, ctx: *mut c_void) {
    wglMakeCurrent(ptr::null_mut(), ptr::null_mut());
    wglDeleteContext(ctx);
    ReleaseDC(hwnd, dc);
    DestroyWindow(hwnd);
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

#[link(name = "user32")]
extern "system" {
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: *mut c_void,
        menu: *mut c_void,
        inst: *mut c_void,
        param: *mut c_void,
    ) -> *mut c_void;
    fn GetDC(h: *mut c_void) -> *mut c_void;
    fn ReleaseDC(h: *mut c_void, dc: *mut c_void) -> i32;
    fn DestroyWindow(h: *mut c_void) -> i32;
}
#[allow(clashing_extern_declarations)]
#[link(name = "gdi32")]
extern "system" {
    fn ChoosePixelFormat(dc: *mut c_void, pfd: *const u8) -> i32;
    fn SetPixelFormat(dc: *mut c_void, format: i32, pfd: *const u8) -> i32;
}
#[link(name = "opengl32")]
extern "system" {
    fn wglCreateContext(dc: *mut c_void) -> *mut c_void;
    fn wglMakeCurrent(dc: *mut c_void, ctx: *mut c_void) -> i32;
    fn wglDeleteContext(ctx: *mut c_void) -> i32;
    fn wglGetProcAddress(name: *const u8) -> *const c_void;
}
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
}
