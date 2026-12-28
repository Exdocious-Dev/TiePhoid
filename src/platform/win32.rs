// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Native Win32 backend. Talks to user32/gdi32/kernel32 directly via FFI.
//! The framebuffer is blitted with `SetDIBitsToDevice` on WM_PAINT.

#![allow(non_snake_case, clippy::upper_case_acronyms)]

use super::{App, Cursor, Event, Key, Mods, MouseButton};
use crate::gfx::Canvas;
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

type HWND = *mut c_void;
type HANDLE = *mut c_void;
type HDC = *mut c_void;
type WPARAM = usize;
type LPARAM = isize;
type LRESULT = isize;
type WNDPROC = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

#[repr(C)]
struct WNDCLASSEXW {
    cbSize: u32,
    style: u32,
    lpfnWndProc: WNDPROC,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: HANDLE,
    hIcon: HANDLE,
    hCursor: HANDLE,
    hbrBackground: HANDLE,
    lpszMenuName: *const u16,
    lpszClassName: *const u16,
    hIconSm: HANDLE,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct POINT {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MSG {
    hwnd: HWND,
    message: u32,
    wParam: WPARAM,
    lParam: LPARAM,
    time: u32,
    pt: POINT,
    lPrivate: u32,
}

#[repr(C)]
struct PAINTSTRUCT {
    hdc: HDC,
    fErase: i32,
    rcPaint: RECT,
    fRestore: i32,
    fIncUpdate: i32,
    rgbReserved: [u8; 32],
}

#[repr(C)]
struct BITMAPINFOHEADER {
    biSize: u32,
    biWidth: i32,
    biHeight: i32,
    biPlanes: u16,
    biBitCount: u16,
    biCompression: u32,
    biSizeImage: u32,
    biXPelsPerMeter: i32,
    biYPelsPerMeter: i32,
    biClrUsed: u32,
    biClrImportant: u32,
}

#[repr(C)]
struct BITMAPINFO {
    bmiHeader: BITMAPINFOHEADER,
    bmiColors: [u32; 1],
}

#[repr(C)]
struct TRACKMOUSEEVENT {
    cbSize: u32,
    dwFlags: u32,
    hwndTrack: HWND,
    dwHoverTime: u32,
}

#[repr(C)]
struct FLASHWINFO {
    size: u32,
    hwnd: HWND,
    flags: u32,
    count: u32,
    timeout: u32,
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassExW(wc: *const WNDCLASSEXW) -> u16;
    fn CreateWindowExW(
        ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32,
        h: i32, parent: HWND, menu: HANDLE, inst: HANDLE, param: *mut c_void,
    ) -> HWND;
    fn DefWindowProcW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    fn ShowWindow(h: HWND, cmd: i32) -> i32;
    fn FlashWindowEx(info: *const FLASHWINFO) -> i32;
    fn SetForegroundWindow(h: HWND) -> i32;
    fn GetForegroundWindow() -> HWND;
    fn IsIconic(h: HWND) -> i32;
    fn GetMessageW(msg: *mut MSG, h: HWND, min: u32, max: u32) -> i32;
    fn PeekMessageW(msg: *mut MSG, h: HWND, min: u32, max: u32, remove: u32) -> i32;
    fn MsgWaitForMultipleObjectsEx(n: u32, handles: *const HANDLE, ms: u32, wake: u32, flags: u32) -> u32;
    fn TranslateMessage(msg: *const MSG) -> i32;
    fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    fn PostQuitMessage(code: i32);
    fn DestroyWindow(h: HWND) -> i32;
    fn LoadCursorW(inst: HANDLE, name: *const u16) -> HANDLE;
    fn LoadIconW(inst: HANDLE, name: *const u16) -> HANDLE;
    fn CreateIconFromResourceEx(bits: *const u8, size: u32, icon: i32, ver: u32, cx: i32, cy: i32, flags: u32) -> HANDLE;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SendMessageW(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT;
    fn SetCursor(c: HANDLE) -> HANDLE;
    fn SetCapture(h: HWND) -> HWND;
    fn ReleaseCapture() -> i32;
    fn BeginPaint(h: HWND, ps: *mut PAINTSTRUCT) -> HDC;
    fn EndPaint(h: HWND, ps: *const PAINTSTRUCT) -> i32;
    fn InvalidateRect(h: HWND, r: *const RECT, erase: i32) -> i32;
    fn GetClientRect(h: HWND, r: *mut RECT) -> i32;
    fn GetKeyState(vk: i32) -> i16;
    fn TrackMouseEvent(t: *mut TRACKMOUSEEVENT) -> i32;
    fn SetProcessDPIAware() -> i32;
    fn GetDC(h: HWND) -> HDC;
    fn ReleaseDC(h: HWND, dc: HDC) -> i32;
    fn AdjustWindowRectEx(r: *mut RECT, style: u32, menu: i32, ex: u32) -> i32;
    fn SetTimer(h: HWND, id: usize, ms: u32, f: *const c_void) -> usize;
    fn IsZoomed(h: HWND) -> i32;
    fn ScreenToClient(h: HWND, p: *mut POINT) -> i32;
    fn SetWindowPos(h: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn GetWindowRect(h: HWND, r: *mut RECT) -> i32;
    fn KillTimer(h: HWND, id: usize) -> i32;
    fn MonitorFromWindow(h: HWND, flags: u32) -> HANDLE;
    fn GetMonitorInfoW(m: HANDLE, info: *mut MONITORINFO) -> i32;
    fn ClientToScreen(h: HWND, p: *mut POINT) -> i32;
    fn SetCursorPos(x: i32, y: i32) -> i32;
    // The clipboard (text only: Ctrl+V / Ctrl+C in text boxes).
    fn OpenClipboard(owner: HWND) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn GetClipboardData(format: u32) -> HANDLE;
    fn SetClipboardData(format: u32, mem: HANDLE) -> HANDLE;
    fn SetWindowLongPtrW(h: HWND, index: i32, v: isize) -> isize;
    fn GetWindowLongPtrW(h: HWND, index: i32) -> isize;
}

#[repr(C)]
#[derive(Default)]
struct MONITORINFO {
    cb_size: u32,
    rc_monitor: RECT,
    rc_work: RECT,
    flags: u32,
}

#[link(name = "gdi32")]
extern "system" {
    fn SetDIBitsToDevice(
        dc: HDC, xd: i32, yd: i32, w: u32, h: u32, xs: i32, ys: i32, start: u32, lines: u32,
        bits: *const c_void, bmi: *const BITMAPINFO, usage: u32,
    ) -> i32;
    fn GetDeviceCaps(dc: HDC, index: i32) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn DragAcceptFiles(h: HWND, accept: i32);
    fn DragQueryFileW(drop: HANDLE, i: u32, buf: *mut u16, len: u32) -> u32;
    fn DragFinish(drop: HANDLE);
}

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> HANDLE;
    fn LoadLibraryA(name: *const u8) -> HANDLE;
    fn GetProcAddress(module: HANDLE, name: *const u8) -> *const c_void;
    fn GlobalAlloc(flags: u32, bytes: usize) -> HANDLE;
    fn GlobalLock(mem: HANDLE) -> *mut c_void;
    fn GlobalUnlock(mem: HANDLE) -> i32;
    fn GlobalFree(mem: HANDLE) -> HANDLE;
}

/// CF_UNICODETEXT: UTF-16 text ending in a 0.
const CF_UNICODETEXT: u32 = 13;

/// The text on the clipboard (None: none, or it is in use by another program).
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn clipboard_text(owner: HWND) -> Option<String> {
    if OpenClipboard(owner) == 0 {
        return None;
    }
    let mut out = None;
    let h = GetClipboardData(CF_UNICODETEXT);
    if !h.is_null() {
        let p = GlobalLock(h) as *const u16;
        if !p.is_null() {
            // (Up to its 0, at most 1M units: a broken one can't run on.)
            let mut n = 0;
            while n < 1 << 20 && *p.add(n) != 0 {
                n += 1;
            }
            out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
            GlobalUnlock(h);
        }
    }
    CloseClipboard();
    out
}

/// Puts `text` on the clipboard.
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn set_clipboard_text(owner: HWND, text: &str) {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let mem = GlobalAlloc(0x0002 /* GMEM_MOVEABLE */, units.len() * 2);
    if mem.is_null() {
        return;
    }
    let p = GlobalLock(mem) as *mut u16;
    if p.is_null() {
        GlobalFree(mem);
        return;
    }
    std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
    GlobalUnlock(mem);
    if OpenClipboard(owner) == 0 {
        GlobalFree(mem);
        return;
    }
    EmptyClipboard();
    // (Once set, the memory is the system's.)
    if SetClipboardData(CF_UNICODETEXT, mem).is_null() {
        GlobalFree(mem);
    }
    CloseClipboard();
}

/// Ctrl+V (not with Alt): the clipboard's text goes after the key.
fn is_paste(key: Key, ev: &Event) -> bool {
    let m = mods();
    matches!(key, Key::Char('v' | 'V')) && m.ctrl && !m.alt && matches!(ev, Event::KeyDown { .. })
}

#[repr(C)]
#[derive(Default)]
struct PIXELFORMATDESCRIPTOR {
    nSize: u16,
    nVersion: u16,
    dwFlags: u32,
    iPixelType: u8,
    cColorBits: u8,
    cRedBits: u8,
    cRedShift: u8,
    cGreenBits: u8,
    cGreenShift: u8,
    cBlueBits: u8,
    cBlueShift: u8,
    cAlphaBits: u8,
    cAlphaShift: u8,
    cAccumBits: u8,
    cAccumRedBits: u8,
    cAccumGreenBits: u8,
    cAccumBlueBits: u8,
    cAccumAlphaBits: u8,
    cDepthBits: u8,
    cStencilBits: u8,
    cAuxBuffers: u8,
    iLayerType: u8,
    bReserved: u8,
    dwLayerMask: u32,
    dwVisibleMask: u32,
    dwDamageMask: u32,
}

#[allow(clashing_extern_declarations)] // glcompute.rs declares these with the descriptor as bytes
#[link(name = "gdi32")]
extern "system" {
    fn ChoosePixelFormat(dc: HDC, pfd: *const PIXELFORMATDESCRIPTOR) -> i32;
    fn SetPixelFormat(dc: HDC, format: i32, pfd: *const PIXELFORMATDESCRIPTOR) -> i32;
    fn SwapBuffers(dc: HDC) -> i32;
}

#[link(name = "opengl32")]
extern "system" {
    fn wglCreateContext(dc: HDC) -> HANDLE;
    fn wglMakeCurrent(dc: HDC, ctx: HANDLE) -> i32;
    fn wglDeleteContext(ctx: HANDLE) -> i32;
    fn wglGetProcAddress(name: *const u8) -> *const c_void;
}

/// GPU presentation state (OpenGL via WGL).
struct Gpu {
    dc: HDC,
    renderer: super::gl::GlRenderer,
    /// HANDLE from `wglDXOpenDeviceNV` when DX↔GL interop opened; else null.
    dx_device: *mut c_void,
    close_dx: Option<unsafe extern "system" fn(*mut c_void) -> i32>,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        super::dxgl::detach();
        if !self.dx_device.is_null() {
            if let Some(close) = self.close_dx {
                // SAFETY: device was opened with wglDXOpenDeviceNV on this context.
                unsafe {
                    close(self.dx_device);
                }
            }
            self.dx_device = null_mut();
        }
    }
}

/// Create an OpenGL context on the window and the compositor on top of it.
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn init_gpu(hwnd: HWND) -> Result<Gpu, String> {
    if std::env::var_os("TIEPHOID_NO_GPU").is_some() {
        return Err("disabled by TIEPHOID_NO_GPU".into());
    }
    let dc = GetDC(hwnd);
    let pfd = PIXELFORMATDESCRIPTOR {
        nSize: std::mem::size_of::<PIXELFORMATDESCRIPTOR>() as u16,
        nVersion: 1,
        dwFlags: 0x4 | 0x20 | 0x1, // DRAW_TO_WINDOW | SUPPORT_OPENGL | DOUBLEBUFFER
        iPixelType: 0,             // RGBA
        cColorBits: 32,
        cAlphaBits: 8,
        ..Default::default()
    };
    let fmt = ChoosePixelFormat(dc, &pfd);
    if fmt == 0 || SetPixelFormat(dc, fmt, &pfd) == 0 {
        return Err("no suitable OpenGL pixel format".into());
    }
    let ctx = wglCreateContext(dc);
    if ctx.is_null() || wglMakeCurrent(dc, ctx) == 0 {
        return Err("wglCreateContext failed".into());
    }
    let gl_dll = LoadLibraryA(c"opengl32.dll".as_ptr() as *const u8);
    let load = |name: &str| -> *const c_void {
        let c = std::ffi::CString::new(name).unwrap();
        let p = wglGetProcAddress(c.as_ptr() as *const u8);
        // wglGetProcAddress returns 0/1/2/3/-1 for core 1.1 entry points.
        if (p as isize) > 3 || (p as isize) < -1 {
            p
        } else {
            GetProcAddress(gl_dll, c.as_ptr() as *const u8)
        }
    };
    match super::gl::GlRenderer::new(&load) {
        Ok(mut renderer) => {
            // Vsync for smooth playback.
            let swap = load("wglSwapIntervalEXT");
            if !swap.is_null() {
                let f: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(swap);
                f(1);
            }
            let (dx_device, close_dx) = open_dx_interop(&load, &mut renderer);
            if !dx_device.is_null() {
                // Wire MF NV12 share slots to this GL context.
                let _ = super::dxgl::attach(dx_device, &load);
            }
            Ok(Gpu {
                dc,
                renderer,
                dx_device,
                close_dx,
            })
        }
        Err(e) => {
            wglMakeCurrent(null_mut(), null_mut());
            wglDeleteContext(ctx);
            Err(e)
        }
    }
}

/// Open the shared D3D11 device into WGL when the driver exposes DX interop.
/// Updates `renderer.name` / `dx_interop` to say whether the device opened.
// SAFETY: an OpenGL context is current; `load` resolves WGL entry points.
unsafe fn open_dx_interop(
    load: &dyn Fn(&str) -> *const c_void,
    renderer: &mut super::gl::GlRenderer,
) -> (*mut c_void, Option<unsafe extern "system" fn(*mut c_void) -> i32>) {
    // Off unless asked for (TIEPHOID_DXGL=1): showing the decoder's own textures isn't safe
    // yet (frames may be reused before they are drawn). The preview uploads them instead.
    if std::env::var_os("TIEPHOID_DXGL").is_none() {
        renderer.dx_interop = false;
        renderer.name = renderer.name.replace(", DX interop", "");
    }
    if !renderer.dx_interop {
        return (null_mut(), None);
    }
    let open = load("wglDXOpenDeviceNV");
    let close = load("wglDXCloseDeviceNV");
    let ov = open as isize;
    let cv = close as isize;
    if (-1..=3).contains(&ov) || (-1..=3).contains(&cv) {
        renderer.dx_interop = false;
        renderer.name = renderer.name.replace("DX interop", "no DX interop");
        return (null_mut(), None);
    }
    let open: unsafe extern "system" fn(*mut c_void) -> *mut c_void = std::mem::transmute(open);
    let close: unsafe extern "system" fn(*mut c_void) -> i32 = std::mem::transmute(close);
    let Some(d3d) = super::mfcom::d3d11_device() else {
        renderer.dx_interop = false;
        renderer.name = renderer.name.replace("DX interop", "DX interop (no D3D)");
        return (null_mut(), None);
    };
    let handle = open(d3d);
    if handle.is_null() {
        renderer.dx_interop = false;
        renderer.name = renderer.name.replace("DX interop", "DX interop open failed");
        return (null_mut(), None);
    }
    renderer.name = renderer.name.replace("DX interop", "DX interop open");
    renderer.dx_interop = true;
    (handle, Some(close))
}

const WM_DESTROY: u32 = 0x0002;
const WM_SIZE: u32 = 0x0005;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_PAINT: u32 = 0x000F;
const WM_CLOSE: u32 = 0x0010;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SETCURSOR: u32 = 0x0020;
const WM_GETMINMAXINFO: u32 = 0x0024;
/// A key message as an event: bit 30 says the key was down already (held).
fn key_down(key: Key, lp: LPARAM) -> Event {
    if lp & (1 << 30) != 0 {
        Event::KeyRepeat { key, mods: mods() }
    } else {
        Event::KeyDown { key, mods: mods() }
    }
}

const WM_KEYDOWN: u32 = 0x0100;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_CHAR: u32 = 0x0102;
const WM_SYSKEYUP: u32 = 0x0105;
const WM_SYSCHAR: u32 = 0x0106;
const WM_SYSCOMMAND: u32 = 0x0112;
const SC_KEYMENU: usize = 0xF100;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const WM_RBUTTONUP: u32 = 0x0205;
const WM_MBUTTONDOWN: u32 = 0x0207;
const WM_MBUTTONUP: u32 = 0x0208;
const WM_MOUSEWHEEL: u32 = 0x020A;
const WM_MOUSEHWHEEL: u32 = 0x020E;
const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_DROPFILES: u32 = 0x0233;

const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
const WM_NCCALCSIZE: u32 = 0x0083;
const WM_NCHITTEST: u32 = 0x0084;
const HTCAPTION: isize = 2;

#[repr(C)]
struct Margins {
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
}

#[link(name = "dwmapi")]
extern "system" {
    fn DwmExtendFrameIntoClientArea(h: HWND, m: *const Margins) -> i32;
}
const CW_USEDEFAULT: i32 = 0x8000_0000u32 as i32;
const TME_LEAVE: u32 = 0x2;
const HTCLIENT: isize = 1;
const ANIM_TIMER: usize = 1;

/// Time between redraws while something moves (a 60 a second video needs under 16.7 ms).
const REDRAW: std::time::Duration = std::time::Duration::from_millis(14);

#[link(name = "kernel32")]
extern "system" {
    fn CloseHandle(h: HANDLE) -> i32;
    fn CreateWaitableTimerExW(attr: *const c_void, name: *const u16, flags: u32, access: u32) -> HANDLE;
    fn SetWaitableTimer(h: HANDLE, due: *const i64, period: i32, f: *const c_void, arg: *const c_void, resume: i32) -> i32;
}

/// What the event loop does next.
enum Next {
    Message,
    /// Time to redraw.
    Tick,
    Quit,
}

/// Redraws at even times. (`SetTimer` comes anywhere from 6 to 29 ms apart, which loses
/// pictures of a 60 a second video.) Without a fine timer (before Windows 10 1803) the
/// window's `ANIM_TIMER` does it alone.
struct Pacer {
    timer: HANDLE,
    due: Option<std::time::Instant>,
}

impl Pacer {
    fn new() -> Pacer {
        // SAFETY: no name or attributes; null when it isn't available.
        let timer = unsafe { CreateWaitableTimerExW(null(), null(), 0x2 /* HIGH_RESOLUTION */, 0x1F_0003 /* ALL_ACCESS */) };
        Pacer { timer, due: None }
    }

    fn on(&self) -> bool {
        !self.timer.is_null()
    }

    /// Waits for the next message or, while `animating`, the next redraw time. Messages
    /// go first (a waiting WM_PAINT too).
    // SAFETY: called on the thread that owns the windows.
    unsafe fn next(&mut self, msg: &mut MSG, animating: bool) -> Next {
        if !animating || !self.on() {
            self.due = None;
            return if GetMessageW(msg, null_mut(), 0, 0) > 0 { Next::Message } else { Next::Quit };
        }
        loop {
            if PeekMessageW(msg, null_mut(), 0, 0, 1 /* PM_REMOVE */) != 0 {
                return if msg.message == 0x0012 /* WM_QUIT */ { Next::Quit } else { Next::Message };
            }
            let now = std::time::Instant::now();
            let due = *self.due.get_or_insert(now + REDRAW);
            if now >= due {
                // The next one keeps to the beat, unless this one is late by more than that.
                self.due = Some((due + REDRAW).max(now));
                return Next::Tick;
            }
            let wait = -((due - now).as_nanos() as i64 / 100).max(1);
            SetWaitableTimer(self.timer, &wait, 0, null(), null(), 0);
            // QS_ALLINPUT, MWMO_INPUTAVAILABLE; the 50 ms only if the timer fails.
            MsgWaitForMultipleObjectsEx(1, &self.timer, 50, 0x04FF, 0x4);
        }
    }
}

impl Drop for Pacer {
    fn drop(&mut self) {
        if self.on() {
            // SAFETY: this pacer's own timer.
            unsafe { CloseHandle(self.timer) };
        }
    }
}
const WAKE_TIMER: usize = 2;

struct State {
    /// Full screen: the window's rect before, and whether it was maximized.
    fullscreen: Option<(RECT, bool)>,
    /// Compact (the first window): the window's rect before, and whether it was maximized.
    compact: Option<(RECT, bool)>,
    app: Box<dyn App>,
    canvas: Canvas,
    hwnd: HWND,
    cursor: Cursor,
    cursors: Vec<HANDLE>,
    buttons_down: u32,
    tracking_leave: bool,
    animating: bool,
    busy: bool,
    gpu: Option<Gpu>,
    /// The popup windows (see `PopupSpec`).
    popups: Vec<PopupWin>,
}

/// One popup window: the app's id, its OS window and its own canvas.
struct PopupWin {
    spec: super::PopupSpec,
    hwnd: HWND,
    canvas: Canvas,
    cursor: Cursor,
    buttons_down: u32,
}

const GWLP_USERDATA: i32 = -21;

thread_local! {
    static STATE: Cell<*mut State> = const { Cell::new(null_mut()) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn lo_word_i(l: LPARAM) -> i32 {
    (l & 0xFFFF) as u16 as i16 as i32
}
fn hi_word_i(l: LPARAM) -> i32 {
    ((l >> 16) & 0xFFFF) as u16 as i16 as i32
}

fn mods() -> Mods {
    // SAFETY: pointers and handles used here are valid for this call and owned by this module.
    unsafe {
        Mods {
            ctrl: GetKeyState(0x11) < 0,
            shift: GetKeyState(0x10) < 0,
            alt: GetKeyState(0x12) < 0,
        }
    }
}

fn map_vk(vk: usize) -> Option<Key> {
    Some(match vk {
        0x08 => Key::Backspace,
        0x09 => Key::Tab,
        0x0D => Key::Enter,
        0x1B => Key::Escape,
        0x20 => Key::Space,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x2D => Key::Insert,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x2E => Key::Delete,
        0x30..=0x39 => Key::Char((b'0' + (vk - 0x30) as u8) as char),
        0x41..=0x5A => Key::Char((b'a' + (vk - 0x41) as u8) as char),
        // F1-F24 (F13 and up: pen buttons, macro pads).
        0x70..=0x87 => Key::F((vk - 0x70 + 1) as u8),
        0xBB | 0x6B => Key::Plus,
        0xBD | 0x6D => Key::Minus,
        0xBC => Key::Char(','),
        0xBE => Key::Char('.'),
        0xBF => Key::Char('/'),
        0xBA => Key::Char(';'),
        0xDB => Key::Char('['),
        0xDD => Key::Char(']'),
        0xC0 => Key::Char('`'),
        _ => return None,
    })
}

/// Create the main window and run the message loop until the app quits.
pub fn run(title: &str, width: i32, height: i32, app: Box<dyn App>) {
    // SAFETY: pointers and handles used here are valid for this call and owned by this module.
    unsafe {
        SetProcessDPIAware();
        let inst = GetModuleHandleW(null());
        let class = wide("TiephoidMainWindow");
        let res = |id: usize| id as *const u16;

        let state = Box::new(State {
            fullscreen: None,
            compact: None,
            app,
            canvas: Canvas::new(width.max(1), height.max(1)),
            hwnd: null_mut(),
            cursor: Cursor::Arrow,
            cursors: {
                let mut v = vec![
                    LoadCursorW(null_mut(), res(32512)), // IDC_ARROW
                    LoadCursorW(null_mut(), res(32644)), // IDC_SIZEWE
                    LoadCursorW(null_mut(), res(32645)), // IDC_SIZENS
                    LoadCursorW(null_mut(), res(32646)), // IDC_SIZEALL
                    LoadCursorW(null_mut(), res(32649)), // IDC_HAND
                    null_mut(),                          // no pointer
                ];
                // The tool cursors: the arrow with a tool badge (our own art,
                // as a cursor resource: hotspot, then the image and its mask).
                for k in 0..crate::ui::cursor_count() as u8 {
                    let (px, n, (hx, hy)) = crate::ui::cursor_art(k);
                    let mut bits = Vec::new();
                    bits.extend_from_slice(&hx.to_le_bytes());
                    bits.extend_from_slice(&hy.to_le_bytes());
                    bits.extend_from_slice(&crate::icon::dib_of(&px, n));
                    let h = CreateIconFromResourceEx(bits.as_ptr(), bits.len() as u32, 0, 0x0003_0000, n as i32, n as i32, 0);
                    v.push(if h.is_null() { v[0] } else { h });
                }
                v
            },
            buttons_down: 0,
            tracking_leave: false,
            animating: false,
            busy: false,
            gpu: None,
            popups: Vec::new(),
        });
        let state_ptr = Box::into_raw(state);
        STATE.with(|s| s.set(state_ptr));

        // Window / taskbar icons drawn by src/icon.rs at the sizes Windows
        // asks for (DPI aware); the .exe also carries them as a resource.
        let make_icon = |n: i32| {
            let dib = crate::icon::icon_dib(n.max(16) as usize);
            let h = CreateIconFromResourceEx(dib.as_ptr(), dib.len() as u32, 1, 0x0003_0000, n.max(16), n.max(16), 0);
            if h.is_null() {
                LoadIconW(null_mut(), res(32512))
            } else {
                h
            }
        };
        let icon_big = make_icon(GetSystemMetrics(11 /* SM_CXICON */));
        let icon_small = make_icon(GetSystemMetrics(49 /* SM_CXSMICON */));
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0001 | 0x0002 | 0x0020, // CS_VREDRAW | CS_HREDRAW | CS_OWNDC (OpenGL)
            lpfnWndProc: wndproc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: icon_big,
            hCursor: null_mut(), // we manage the cursor ourselves
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: icon_small,
        };
        if RegisterClassExW(&wc) == 0 {
            panic!("RegisterClassExW failed");
        }
        // Popup windows: their own class (drop shadow, no taskbar entry).
        let pclass = wide("TiephoidPopup");
        let pwc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0001 | 0x0002 | 0x0002_0000, // CS_VREDRAW | CS_HREDRAW | CS_DROPSHADOW
            lpfnWndProc: popup_proc,
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: icon_big,
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: pclass.as_ptr(),
            hIconSm: icon_small,
        };
        RegisterClassExW(&pwc);

        // DPI scale (system-aware).
        let dc = GetDC(null_mut());
        let dpi = GetDeviceCaps(dc, 88 /* LOGPIXELSX */);
        ReleaseDC(null_mut(), dc);
        let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
        (*state_ptr).app.on_dpi(scale);

        let mut r = RECT {
            left: 0,
            top: 0,
            right: (width as f32 * scale) as i32,
            bottom: (height as f32 * scale) as i32,
        };
        AdjustWindowRectEx(&mut r, WS_OVERLAPPEDWINDOW, 0, 0);
        let title_w = wide(title);
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            title_w.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            r.right - r.left,
            r.bottom - r.top,
            null_mut(),
            null_mut(),
            inst,
            null_mut(),
        );
        if hwnd.is_null() {
            panic!("CreateWindowExW failed");
        }
        (*state_ptr).hwnd = hwnd;
        // Tiephoid draws its own title bar: the client area takes the whole
        // window (WM_NCCALCSIZE), the OS frame stays for snapping, resizing and
        // the shadow (one pixel of DWM frame keeps the shadow).
        DwmExtendFrameIntoClientArea(hwnd, &Margins { left: 0, right: 0, top: 1, bottom: 0 });
        SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0004 | 0x0020 /* NOSIZE|NOMOVE|NOZORDER|FRAMECHANGED */);
        // WM_SETICON: big (Alt+Tab, taskbar) and small (title bar).
        SendMessageW(hwnd, 0x0080, 1, icon_big as LPARAM);
        SendMessageW(hwnd, 0x0080, 0, icon_small as LPARAM);
        DragAcceptFiles(hwnd, 1);
        // TIEPHOID_NO_GPU=1: draw on the CPU (troubleshooting).
        let gpu = if std::env::var_os("TIEPHOID_NO_GPU").is_some() {
            Err("turned off by TIEPHOID_NO_GPU".to_string())
        } else if !(*state_ptr).app.wants_gpu() {
            Err("turned off in Preferences > Performance".to_string())
        } else {
            init_gpu(hwnd)
        };
        match gpu {
            Ok(g) => {
                (*state_ptr).app.on_gpu(Some(g.renderer.name.clone()));
                (*state_ptr).gpu = Some(g);
            }
            Err(e) => {
                eprintln!("Tiephoid: GPU compositing unavailable ({e}); using CPU");
                (*state_ptr).app.on_gpu(None);
            }
        }
        ShowWindow(hwnd, 5 /* SW_SHOW */);

        let mut msg: MSG = std::mem::zeroed();
        let mut pacer = Pacer::new();
        loop {
            match pacer.next(&mut msg, (*state_ptr).animating) {
                Next::Quit => break,
                Next::Tick => {
                    InvalidateRect((*state_ptr).hwnd, null(), 0);
                }
                // (The pacer's work; Windows' own loops, as while the window is dragged, use it.)
                Next::Message if pacer.on() && msg.message == WM_TIMER && msg.wParam == ANIM_TIMER && msg.hwnd == (*state_ptr).hwnd => {}
                Next::Message => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        STATE.with(|s| s.set(null_mut()));
        drop(Box::from_raw(state_ptr));
    }
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn send(st: &mut State, ev: Event) {
    if st.busy {
        return;
    }
    st.busy = true;
    let redraw = st.app.on_event(ev);
    st.busy = false;
    if st.app.should_quit() && !st.hwnd.is_null() {
        DestroyWindow(st.hwnd);
        return;
    }
    if redraw && !st.hwnd.is_null() {
        InvalidateRect(st.hwnd, null(), 0);
    }
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn paint(st: &mut State, hwnd: HWND) {
    let mut ps: PAINTSTRUCT = std::mem::zeroed();
    let dc = BeginPaint(hwnd, &mut ps);
    let mut rc = RECT::default();
    GetClientRect(hwnd, &mut rc);
    // Minimised: nothing to show (the client area is 0 x 0). Keep playback
    // and audio running, but don't lay out or render the UI.
    if IsIconic(hwnd) != 0 || rc.right <= rc.left || rc.bottom <= rc.top {
        EndPaint(hwnd, &ps);
        return;
    }
    let (w, h) = ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
    if st.canvas.width() != w || st.canvas.height() != h {
        st.canvas.resize(w, h);
    }

    // The screen it is on, from the window's corner (Preferences sizes to it;
    // drags go on past its edge).
    let mut mi = MONITORINFO { cb_size: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(MonitorFromWindow(hwnd, 2 /* MONITOR_DEFAULTTONEAREST */), &mut mi) != 0 {
        let mut o = POINT::default();
        ClientToScreen(hwnd, &mut o);
        let m = mi.rc_monitor;
        super::set_screen(Some(super::Screen { x: m.left - o.x, y: m.top - o.y, w: m.right - m.left, h: m.bottom - m.top }));
    }
    st.busy = true;
    let out = st.app.frame(&mut st.canvas);
    st.busy = false;

    if let Some(g) = st.gpu.as_mut() {
        g.renderer.render(&st.canvas, &out.video);
        SwapBuffers(g.dc);
        EndPaint(hwnd, &ps);
        after_present(st, hwnd, &out);
        return;
    }
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        },
        bmiColors: [0],
    };
    SetDIBitsToDevice(
        dc,
        0,
        0,
        w as u32,
        h as u32,
        0,
        0,
        0,
        h as u32,
        st.canvas.pixels().as_ptr() as *const c_void,
        &bmi,
        0,
    );
    EndPaint(hwnd, &ps);
    after_present(st, hwnd, &out);
}

/// Brings the popup windows in line with what the app wants: new ones are
/// created (their own windows, in the taskbar and Alt+Tab, so they can go
/// behind the main window), resized ones resized, pinned ones kept in front
/// of everything, ones opened again brought to the front, missing ones closed;
/// all are redrawn (they show the app's state).
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn sync_popups(st: &mut State, want: &[super::PopupSpec]) {
    let mut k = 0;
    while k < st.popups.len() {
        if want.iter().any(|w| w.id == st.popups[k].spec.id) {
            k += 1;
        } else {
            let p = st.popups.remove(k);
            // (The one being used goes away: on to the main window, never to another program's.)
            if GetForegroundWindow() == p.hwnd {
                SetForegroundWindow(st.hwnd);
            }
            DestroyWindow(p.hwnd);
        }
    }
    for w in want {
        match st.popups.iter_mut().find(|p| p.spec.id == w.id) {
            Some(p) => {
                if (p.spec.w, p.spec.h) != (w.w, w.h) {
                    SetWindowPos(p.hwnd, null_mut(), 0, 0, w.w.max(1), w.h.max(1), 0x0002 | 0x0004 | 0x0010 /* NOMOVE|NOZORDER|NOACTIVATE */);
                }
                if p.spec.on_top != w.on_top {
                    set_topmost(p.hwnd, w.on_top);
                }
                if p.spec.raise != w.raise {
                    SetWindowPos(p.hwnd, null_mut(), 0, 0, 0, 0, 0x0001 | 0x0002 /* NOSIZE|NOMOVE: to the top */);
                    SetForegroundWindow(p.hwnd);
                }
                p.spec = w.clone();
            }
            None => {
                let mut pt = POINT { x: w.x, y: w.y };
                ClientToScreen(st.hwnd, &mut pt);
                let class = wide("TiephoidPopup");
                let title = wide(&w.title);
                let h = CreateWindowExW(
                    0x0004_0000, // WS_EX_APPWINDOW: in the taskbar and Alt+Tab
                    class.as_ptr(),
                    title.as_ptr(),
                    0x8000_0000 | 0x1000_0000, // WS_POPUP | WS_VISIBLE
                    pt.x,
                    pt.y,
                    w.w.max(1),
                    w.h.max(1),
                    null_mut(), // no owner: it can go behind the main window
                    null_mut(),
                    GetModuleHandleW(null()),
                    null_mut(),
                );
                if !h.is_null() {
                    SetWindowLongPtrW(h, GWLP_USERDATA, w.id as isize);
                    if w.on_top {
                        set_topmost(h, true);
                    }
                    st.popups.push(PopupWin { spec: w.clone(), hwnd: h, canvas: Canvas::new(w.w.max(1), w.h.max(1)), cursor: Cursor::Arrow, buttons_down: 0 });
                }
            }
        }
    }
    for p in &st.popups {
        InvalidateRect(p.hwnd, null(), 0);
    }
}

/// Keeps a popup in front of every window (pinned on top), or lets it go behind.
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn set_topmost(h: HWND, on: bool) {
    let after = if on { -1isize } else { -2isize } as HWND; // HWND_TOPMOST / HWND_NOTOPMOST
    SetWindowPos(h, after, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010 /* NOSIZE|NOMOVE|NOACTIVATE */);
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn after_present(st: &mut State, hwnd: HWND, out: &super::FrameOutput) {
    sync_popups(st, &out.popups);
    if let Some(t) = super::take_copy() {
        set_clipboard_text(hwnd, &t);
    }
    if let Some((x, y)) = out.warp {
        let mut p = POINT { x, y };
        ClientToScreen(hwnd, &mut p);
        SetCursorPos(p.x, p.y);
    }
    if out.cursor != st.cursor {
        st.cursor = out.cursor;
        SetCursor(st.cursors[cursor_index(st.cursor)]);
    }
    match out.wake_ms {
        Some(ms) if !out.animate => {
            SetTimer(hwnd, WAKE_TIMER, ms.max(10), null());
        }
        _ => {
            KillTimer(hwnd, WAKE_TIMER);
        }
    }
    if out.animate != st.animating {
        st.animating = out.animate;
        if out.animate {
            SetTimer(hwnd, ANIM_TIMER, 15, null());
        } else {
            KillTimer(hwnd, ANIM_TIMER);
        }
    }
    if let Some(cmd) = out.window {
        match cmd {
            super::WindowCmd::Minimize => {
                ShowWindow(hwnd, 6 /* SW_MINIMIZE */);
            }
            super::WindowCmd::Attention => {
                // FLASHW_ALL | FLASHW_TIMERNOFG: until the window comes to the front.
                let info = FLASHWINFO { size: std::mem::size_of::<FLASHWINFO>() as u32, hwnd, flags: 0x3 | 0xC, count: 0, timeout: 0 };
                FlashWindowEx(&info);
            }
            super::WindowCmd::ToggleMaximize => {
                ShowWindow(hwnd, if IsZoomed(hwnd) != 0 { 9 /* SW_RESTORE */ } else { 3 /* SW_MAXIMIZE */ });
            }
            super::WindowCmd::Close => {
                send(st, Event::CloseRequested);
                InvalidateRect(hwnd, null(), 0);
            }
            super::WindowCmd::Compact(Some((w, h))) => {
                let zoomed = IsZoomed(hwnd) != 0;
                if st.compact.is_none() {
                    if zoomed {
                        ShowWindow(hwnd, 9 /* SW_RESTORE */);
                    }
                    let mut before = RECT::default();
                    GetWindowRect(hwnd, &mut before);
                    st.compact = Some((before, zoomed));
                }
                // Centred in the screen's work area (the taskbar left alone).
                let mut mi = MONITORINFO { cb_size: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                GetMonitorInfoW(MonitorFromWindow(hwnd, 2 /* MONITOR_DEFAULTTONEAREST */), &mut mi);
                let a = mi.rc_work;
                let (w, h) = (w.min(a.right - a.left), h.min(a.bottom - a.top));
                SetWindowPos(hwnd, null_mut(), a.left + (a.right - a.left - w) / 2, a.top + (a.bottom - a.top - h) / 2, w, h, 0x0004 | 0x0020);
                InvalidateRect(hwnd, null(), 0);
            }
            super::WindowCmd::Compact(None) => {
                if let Some((r, zoomed)) = st.compact.take() {
                    SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, 0x0004 | 0x0020);
                    if zoomed {
                        ShowWindow(hwnd, 3 /* SW_MAXIMIZE */);
                    }
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            super::WindowCmd::Fullscreen(on) => {
                if on && st.fullscreen.is_none() {
                    let zoomed = IsZoomed(hwnd) != 0;
                    if zoomed {
                        ShowWindow(hwnd, 9 /* SW_RESTORE */);
                    }
                    let mut before = RECT::default();
                    GetWindowRect(hwnd, &mut before);
                    let mut mi = MONITORINFO { cb_size: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                    GetMonitorInfoW(MonitorFromWindow(hwnd, 2 /* MONITOR_DEFAULTTONEAREST */), &mut mi);
                    let m = mi.rc_monitor;
                    st.fullscreen = Some((before, zoomed));
                    // The whole monitor (the window is all client area): the taskbar goes.
                    // One pixel taller than the screen: Windows keeps composing the window
                    // (an exact fit is taken over as "full screen", and captures and
                    // tooltips over it go stale).
                    SetWindowPos(hwnd, null_mut(), m.left, m.top, m.right - m.left, m.bottom - m.top + 1, 0x0004 | 0x0020 /* NOZORDER|FRAMECHANGED */);
                    // Draw again at the new size (nothing else may ask while paused).
                    InvalidateRect(hwnd, null(), 0);
                } else if !on {
                    if let Some((r, zoomed)) = st.fullscreen.take() {
                        SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, 0x0004 | 0x0020);
                        if zoomed {
                            ShowWindow(hwnd, 3 /* SW_MAXIMIZE */);
                        }
                        InvalidateRect(hwnd, null(), 0);
                    }
                }
            }
        }
    }
    if out.quit {
        DestroyWindow(hwnd);
    }
}

fn cursor_index(c: Cursor) -> usize {
    match c {
        Cursor::Arrow => 0,
        Cursor::ResizeH => 1,
        Cursor::ResizeV => 2,
        Cursor::Move => 3,
        Cursor::Hand => 4,
        Cursor::Hidden => 5,
        Cursor::Tool(k) => 6 + (k as usize).min(crate::ui::cursor_count() - 1),
    }
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn mouse_button(st: &mut State, hwnd: HWND, b: MouseButton, down: bool, l: LPARAM) {
    let (x, y) = (lo_word_i(l), hi_word_i(l));
    if down {
        if st.buttons_down == 0 {
            SetCapture(hwnd);
        }
        st.buttons_down |= 1 << b.index();
        send(st, Event::MouseDown { button: b, x, y, mods: mods() });
    } else {
        st.buttons_down &= !(1 << b.index());
        if st.buttons_down == 0 {
            ReleaseCapture();
        }
        send(st, Event::MouseUp { button: b, x, y });
    }
}

/// Input from a popup window goes to the app for that popup; both windows redraw.
// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
unsafe fn send_popup(st: &mut State, idx: usize, ev: Event) {
    if st.busy {
        return;
    }
    let id = st.popups[idx].spec.id;
    st.busy = true;
    st.app.popup_event(id, ev);
    st.busy = false;
    if let Some(p) = st.popups.get(idx) {
        InvalidateRect(p.hwnd, null(), 0);
    }
    InvalidateRect(st.hwnd, null(), 0);
}

// SAFETY: hwnd belongs to our window class; State lifetime outlives the window.
unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = STATE.with(|s| s.get());
    if ptr.is_null() || (*ptr).busy {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let st = &mut *ptr;
    let id = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u64;
    let Some(idx) = st.popups.iter().position(|p| p.hwnd == hwnd || (id != 0 && p.spec.id == id)) else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    let button = |st: &mut State, b: MouseButton, down: bool| {
        let (x, y) = (lo_word_i(lp), hi_word_i(lp));
        let p = &mut st.popups[idx];
        if down {
            if p.buttons_down == 0 {
                SetCapture(hwnd);
            }
            p.buttons_down |= 1 << b.index();
            send_popup(st, idx, Event::MouseDown { button: b, x, y, mods: mods() });
        } else {
            p.buttons_down &= !(1 << b.index());
            if p.buttons_down == 0 {
                ReleaseCapture();
            }
            send_popup(st, idx, Event::MouseUp { button: b, x, y });
        }
    };
    match msg {
        WM_NCHITTEST => {
            let mut pt = POINT { x: lo_word_i(lp), y: hi_word_i(lp) };
            ScreenToClient(hwnd, &mut pt);
            let (dx, dy, dw, dh) = st.popups[idx].spec.drag;
            if pt.x >= dx && pt.x < dx + dw && pt.y >= dy && pt.y < dy + dh {
                HTCAPTION
            } else {
                HTCLIENT
            }
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            let (w, h) = ((rc.right - rc.left).max(1), (rc.bottom - rc.top).max(1));
            let pid = st.popups[idx].spec.id;
            let mut canvas = std::mem::replace(&mut st.popups[idx].canvas, Canvas::new(1, 1));
            if canvas.width() != w || canvas.height() != h {
                canvas.resize(w, h);
            }
            st.busy = true;
            let cursor = st.app.popup_frame(pid, &mut canvas);
            let resized = st.app.popup_resized(pid);
            st.busy = false;
            if let Some(t) = super::take_copy() {
                set_clipboard_text(st.hwnd, &t);
            }
            if resized {
                InvalidateRect(st.hwnd, null(), 0);
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: 0,
                    biSizeImage: 0,
                    biXPelsPerMeter: 0,
                    biYPelsPerMeter: 0,
                    biClrUsed: 0,
                    biClrImportant: 0,
                },
                bmiColors: [0],
            };
            SetDIBitsToDevice(dc, 0, 0, w as u32, h as u32, 0, 0, 0, h as u32, canvas.pixels().as_ptr() as *const c_void, &bmi, 0);
            EndPaint(hwnd, &ps);
            if let Some(p) = st.popups.get_mut(idx) {
                p.canvas = canvas;
                if p.cursor != cursor {
                    p.cursor = cursor;
                    SetCursor(st.cursors[cursor_index(cursor)]);
                }
            }
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) == HTCLIENT {
                SetCursor(st.cursors[cursor_index(st.popups[idx].cursor)]);
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
            TrackMouseEvent(&mut t);
            send_popup(st, idx, Event::MouseMove { x: lo_word_i(lp), y: hi_word_i(lp) });
            0
        }
        WM_MOUSELEAVE => {
            send_popup(st, idx, Event::MouseLeave);
            0
        }
        WM_LBUTTONDOWN => { button(st, MouseButton::Left, true); 0 }
        WM_LBUTTONUP => { button(st, MouseButton::Left, false); 0 }
        WM_RBUTTONDOWN => { button(st, MouseButton::Right, true); 0 }
        WM_RBUTTONUP => { button(st, MouseButton::Right, false); 0 }
        WM_MBUTTONDOWN => { button(st, MouseButton::Middle, true); 0 }
        WM_MBUTTONUP => { button(st, MouseButton::Middle, false); 0 }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            send_popup(st, idx, Event::Wheel { delta, horizontal: msg == WM_MOUSEHWHEEL, mods: mods() });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | 0x0101 | WM_SYSKEYUP if matches!(wp, 0x10..=0x12) => {
            send_popup(st, idx, Event::Mods(mods()));
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if msg == WM_SYSKEYDOWN && wp == 0x73 {
                // Alt+F4 closes this popup (not Tiephoid).
                send_popup(st, idx, Event::CloseRequested);
                return 0;
            }
            if let Some(key) = map_vk(wp) {
                let ev = key_down(key, lp);
                let paste = is_paste(key, &ev);
                send_popup(st, idx, ev);
                if paste {
                    if let Some(t) = clipboard_text(hwnd) {
                        send_popup(st, idx, Event::Paste(t));
                    }
                }
            }
            0
        }
        WM_SYSCOMMAND if (wp & 0xFFF0) == SC_KEYMENU => 0,
        WM_CHAR => {
            if let Some(c) = char::from_u32(wp as u32).filter(|c| !c.is_control()) {
                send_popup(st, idx, Event::Text(c));
            }
            0
        }
        WM_SYSCHAR | WM_SYSKEYUP => 0,
        WM_KILLFOCUS => {
            send_popup(st, idx, Event::FocusLost);
            0
        }
        WM_CLOSE => {
            // Alt+F4 on a popup closes that popup (the app drops it, the next frame destroys it).
            send_popup(st, idx, Event::CloseRequested);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

// SAFETY: hwnd belongs to our window class; State lifetime outlives the window.
unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = STATE.with(|s| s.get());
    if ptr.is_null() || (*ptr).busy {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    let st = &mut *ptr;
    match msg {
        WM_NCCALCSIZE if wp != 0 => {
            // The whole window is client area; maximized windows hang past the
            // screen edge by the frame thickness, so pull that back in.
            if IsZoomed(hwnd) != 0 {
                let r = lp as *mut RECT;
                let fx = GetSystemMetrics(32 /* SM_CXFRAME */) + GetSystemMetrics(92 /* SM_CXPADDEDBORDER */);
                let fy = GetSystemMetrics(33 /* SM_CYFRAME */) + GetSystemMetrics(92);
                (*r).left += fx;
                (*r).top += fy;
                (*r).right -= fx;
                (*r).bottom -= fy;
            }
            0
        }
        WM_NCHITTEST => {
            let mut p = POINT { x: lo_word_i(lp), y: hi_word_i(lp) };
            ScreenToClient(hwnd, &mut p);
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc);
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            if st.fullscreen.is_some() {
                return HTCLIENT;
            }
            if IsZoomed(hwnd) == 0 {
                // Resize borders (inside the window, as the frame is ours).
                let b = (GetSystemMetrics(32) + GetSystemMetrics(92)).max(6);
                let (l, r, t, bt) = (p.x < b, p.x >= w - b, p.y < b, p.y >= h - b);
                let hit = match (l, r, t, bt) {
                    (true, _, true, _) => 13,  // HTTOPLEFT
                    (_, true, true, _) => 14,  // HTTOPRIGHT
                    (true, _, _, true) => 16,  // HTBOTTOMLEFT
                    (_, true, _, true) => 17,  // HTBOTTOMRIGHT
                    (true, _, _, _) => 10,     // HTLEFT
                    (_, true, _, _) => 11,     // HTRIGHT
                    (_, _, true, _) => 12,     // HTTOP
                    (_, _, _, true) => 15,     // HTBOTTOM
                    _ => 0,
                };
                if hit != 0 {
                    return hit;
                }
            }
            match st.app.hit_test(p.x, p.y) {
                super::HitArea::Caption => HTCAPTION,
                super::HitArea::Client => HTCLIENT,
            }
        }
        WM_GETMINMAXINFO => {
            let pts = lp as *mut [POINT; 5];
            (*pts)[3] = POINT { x: 800, y: 500 }; // ptMinTrackSize
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            paint(st, hwnd);
            0
        }
        WM_SIZE => {
            send(st, Event::Maximized(wp == 2 /* SIZE_MAXIMIZED */));
            send(st, Event::Resize);
            0
        }
        WM_SETCURSOR => {
            if (lp & 0xFFFF) == HTCLIENT {
                SetCursor(st.cursors[cursor_index(st.cursor)]);
                1
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_MOUSEMOVE => {
            if !st.tracking_leave {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut t);
                st.tracking_leave = true;
            }
            send(st, Event::MouseMove { x: lo_word_i(lp), y: hi_word_i(lp) });
            0
        }
        WM_MOUSELEAVE => {
            st.tracking_leave = false;
            send(st, Event::MouseLeave);
            0
        }
        WM_LBUTTONDOWN => { mouse_button(st, hwnd, MouseButton::Left, true, lp); 0 }
        WM_LBUTTONUP => { mouse_button(st, hwnd, MouseButton::Left, false, lp); 0 }
        WM_RBUTTONDOWN => { mouse_button(st, hwnd, MouseButton::Right, true, lp); 0 }
        WM_RBUTTONUP => { mouse_button(st, hwnd, MouseButton::Right, false, lp); 0 }
        WM_MBUTTONDOWN => { mouse_button(st, hwnd, MouseButton::Middle, true, lp); 0 }
        WM_MBUTTONUP => { mouse_button(st, hwnd, MouseButton::Middle, false, lp); 0 }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wp >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            send(st, Event::Wheel { delta, horizontal: msg == WM_MOUSEHWHEEL, mods: mods() });
            0
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | 0x0101 /* WM_KEYUP */ | WM_SYSKEYUP if matches!(wp, 0x10..=0x12) => {
            // Shift / Ctrl / Alt: their state, live (drop and drag modifiers).
            send(st, Event::Mods(mods()));
            if msg == WM_SYSKEYDOWN || msg == WM_SYSKEYUP {
                0
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(key) = map_vk(wp) {
                let ev = key_down(key, lp);
                let paste = is_paste(key, &ev);
                send(st, ev);
                if paste {
                    if let Some(t) = clipboard_text(hwnd) {
                        send(st, Event::Paste(t));
                    }
                }
            }
            if msg == WM_SYSKEYDOWN {
                DefWindowProcW(hwnd, msg, wp, lp) // keep Alt+F4 etc.
            } else {
                0
            }
        }
        // Alt is ours: no Windows menu-keyboard mode (it would swallow the next
        // key and beep). Alt+F4 still closes the window (sent on key down).
        WM_SYSCOMMAND if (wp & 0xFFF0) == SC_KEYMENU => 0,
        WM_CHAR => {
            // UTF-16 unit; surrogate pairs (emoji) are not needed by the font.
            if let Some(c) = char::from_u32(wp as u32).filter(|c| !c.is_control()) {
                send(st, Event::Text(c));
            }
            0
        }
        // (With Alt held it comes as WM_SYSKEYUP.)
        0x0101 /* WM_KEYUP */ | WM_SYSKEYUP => {
            if let Some(key) = map_vk(wp) {
                send(st, Event::KeyUp { key });
            }
            0
        }
        WM_SYSCHAR => 0,
        WM_DROPFILES => {
            use std::os::windows::ffi::OsStringExt;
            let hdrop = wp as HANDLE;
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, null_mut(), 0);
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, null_mut(), 0);
                let mut buf = vec![0u16; len as usize + 1];
                let got = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), len + 1);
                buf.truncate(got as usize);
                paths.push(std::path::PathBuf::from(std::ffi::OsString::from_wide(&buf)));
            }
            DragFinish(hdrop);
            send(st, Event::FilesDropped { paths });
            0
        }
        WM_KILLFOCUS => {
            send(st, Event::FocusLost);
            0
        }
        WM_TIMER => {
            if wp == WAKE_TIMER {
                KillTimer(hwnd, WAKE_TIMER);
            }
            InvalidateRect(hwnd, null(), 0);
            0
        }
        WM_CLOSE => {
            send(st, Event::CloseRequested);
            0
        }
        // WM_ENDSESSION (logoff / shutdown going ahead): Windows ends the
        // process after this returns, so the unsaved work is kept now.
        0x0016 if wp != 0 => {
            send(st, Event::SessionEnding);
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

/// Tests: a hidden window with the real compositor; draws a frame as `paint` does.
#[cfg(test)]
pub(crate) fn hidden_compositor(w: i32, h: i32) -> Result<impl FnMut(&Canvas, &[super::VideoOverlay]), String> {
    // SAFETY: a plain hidden STATIC window, its context current on this thread only.
    unsafe {
        let (class, title) = (wide("STATIC"), wide("tiephoid-test"));
        let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0x8000_0000, 0, 0, w, h, null_mut(), null_mut(), null_mut(), null_mut());
        let mut g = init_gpu(hwnd)?;
        Ok(move |c: &Canvas, v: &[super::VideoOverlay]| {
            g.renderer.render(c, v);
            SwapBuffers(g.dc);
        })
    }
}

/// Tests: calls `f` whenever the window would redraw while animating, until it says stop.
#[cfg(test)]
pub(crate) fn on_redraw_timer(mut f: impl FnMut() -> bool) {
    // SAFETY: a timer of this thread, its messages read here.
    unsafe {
        let mut pacer = Pacer::new();
        let mut msg: MSG = std::mem::zeroed();
        loop {
            match pacer.next(&mut msg, true) {
                Next::Tick if !f() => break,
                Next::Quit => break,
                _ => {}
            }
        }
    }
}
