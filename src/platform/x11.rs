//! Native Linux backend using Xlib directly via FFI (works on X11 and on
//! Wayland desktops through XWayland). Framebuffer is presented with XPutImage.

#![allow(non_upper_case_globals, non_camel_case_types)]

use super::{App, Cursor, Event, Key, Mods, MouseButton};
use crate::gfx::Canvas;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr, CString};
use std::ptr::null;

type Display = c_void;
type Window = c_ulong;
type Atom = c_ulong;
type XCursor = c_ulong;

/// A colour for XCreatePixmapCursor (the blank pointer never shows it).
#[repr(C)]
#[derive(Default)]
struct XColor {
    pixel: c_ulong,
    red: u16,
    green: u16,
    blue: u16,
    flags: c_char,
    pad: c_char,
}
type GC = *mut c_void;
type Visual = c_void;
type XImage = c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct XButtonEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    root: Window,
    subwindow: Window,
    time: c_ulong,
    x: c_int,
    y: c_int,
    x_root: c_int,
    y_root: c_int,
    state: c_uint,
    button: c_uint, // `keycode` for key events
    same_screen: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XConfigureEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    event: Window,
    window: Window,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    above: Window,
    override_redirect: c_int,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XClientMessageEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    message_type: Atom,
    format: c_int,
    data: [c_long; 5],
}

#[repr(C)]
union XEvent {
    type_: c_int,
    button: XButtonEvent,
    configure: XConfigureEvent,
    client: XClientMessageEvent,
    pad: [c_long; 24],
}

#[repr(C)]
struct XSizeHints {
    flags: c_long,
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    min_width: c_int,
    min_height: c_int,
    max_width: c_int,
    max_height: c_int,
    width_inc: c_int,
    height_inc: c_int,
    min_aspect: [c_int; 2],
    max_aspect: [c_int; 2],
    base_width: c_int,
    base_height: c_int,
    win_gravity: c_int,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

/// libX11, loaded when the window opens rather than linked: a system without
/// it gets a message saying so instead of a program that won't start.
#[allow(non_snake_case)]
struct XLib {
    XOpenDisplay: unsafe extern "C" fn(*const c_char) -> *mut Display,
    XCloseDisplay: unsafe extern "C" fn(*mut Display) -> c_int,
    XDefaultScreen: unsafe extern "C" fn(*mut Display) -> c_int,
    XRootWindow: unsafe extern "C" fn(*mut Display, c_int) -> Window,
    XDefaultVisual: unsafe extern "C" fn(*mut Display, c_int) -> *mut Visual,
    XDefaultDepth: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    XDefaultGC: unsafe extern "C" fn(*mut Display, c_int) -> GC,
    XBlackPixel: unsafe extern "C" fn(*mut Display, c_int) -> c_ulong,
    XCreateSimpleWindow: unsafe extern "C" fn(*mut Display, Window, c_int, c_int, c_uint, c_uint, c_uint, c_ulong, c_ulong) -> Window,
    XDestroyWindow: unsafe extern "C" fn(*mut Display, Window) -> c_int,
    XSelectInput: unsafe extern "C" fn(*mut Display, Window, c_long) -> c_int,
    XMapWindow: unsafe extern "C" fn(*mut Display, Window) -> c_int,
    XStoreName: unsafe extern "C" fn(*mut Display, Window, *const c_char) -> c_int,
    XInternAtom: unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom,
    XSendEvent: unsafe extern "C" fn(*mut Display, Window, c_int, c_long, *mut XEvent) -> c_int,
    XSetWMProtocols: unsafe extern "C" fn(*mut Display, Window, *mut Atom, c_int) -> c_int,
    XChangeProperty: unsafe extern "C" fn(*mut Display, Window, Atom, Atom, c_int, c_int, *const u8, c_int) -> c_int,
    XSetWMNormalHints: unsafe extern "C" fn(*mut Display, Window, *mut XSizeHints),
    XNextEvent: unsafe extern "C" fn(*mut Display, *mut XEvent) -> c_int,
    XPending: unsafe extern "C" fn(*mut Display) -> c_int,
    XConnectionNumber: unsafe extern "C" fn(*mut Display) -> c_int,
    XCreateImage: unsafe extern "C" fn(*mut Display, *mut Visual, c_uint, c_int, c_int, *mut c_char, c_uint, c_uint, c_int, c_int) -> *mut XImage,
    XPutImage: unsafe extern "C" fn(*mut Display, Window, GC, *mut XImage, c_int, c_int, c_int, c_int, c_uint, c_uint) -> c_int,
    XFree: unsafe extern "C" fn(*mut c_void) -> c_int,
    XFlush: unsafe extern "C" fn(*mut Display) -> c_int,
    XCreateFontCursor: unsafe extern "C" fn(*mut Display, c_uint) -> XCursor,
    XCreateBitmapFromData: unsafe extern "C" fn(*mut Display, Window, *const c_char, c_uint, c_uint) -> c_ulong,
    XCreatePixmapCursor: unsafe extern "C" fn(*mut Display, c_ulong, c_ulong, *mut XColor, *mut XColor, c_uint, c_uint) -> XCursor,
    XDefineCursor: unsafe extern "C" fn(*mut Display, Window, XCursor) -> c_int,
    XLookupKeysym: unsafe extern "C" fn(*mut XButtonEvent, c_int) -> c_ulong,
    XLookupString: unsafe extern "C" fn(*mut XButtonEvent, *mut c_char, c_int, *mut c_ulong, *mut c_void) -> c_int,
    XGetDefault: unsafe extern "C" fn(*mut Display, *const c_char, *const c_char) -> *mut c_char,
}

static XLIB: std::sync::OnceLock<Option<XLib>> = std::sync::OnceLock::new();

/// Loads libX11 (once); None if it isn't on this system.
#[allow(clippy::missing_transmute_annotations)] // each symbol becomes its field's function type
fn load_xlib() -> Option<&'static XLib> {
    XLIB.get_or_init(|| unsafe {
        let h = dlopen(c"libX11.so.6".as_ptr(), 2 /* RTLD_NOW */);
        if h.is_null() {
            return None;
        }
        let sym = |n: &std::ffi::CStr| {
            let p = dlsym(h, n.as_ptr());
            (!p.is_null()).then_some(p)
        };
        Some(XLib {
            XOpenDisplay: std::mem::transmute(sym(c"XOpenDisplay")?),
            XCloseDisplay: std::mem::transmute(sym(c"XCloseDisplay")?),
            XDefaultScreen: std::mem::transmute(sym(c"XDefaultScreen")?),
            XRootWindow: std::mem::transmute(sym(c"XRootWindow")?),
            XDefaultVisual: std::mem::transmute(sym(c"XDefaultVisual")?),
            XDefaultDepth: std::mem::transmute(sym(c"XDefaultDepth")?),
            XDefaultGC: std::mem::transmute(sym(c"XDefaultGC")?),
            XBlackPixel: std::mem::transmute(sym(c"XBlackPixel")?),
            XCreateSimpleWindow: std::mem::transmute(sym(c"XCreateSimpleWindow")?),
            XDestroyWindow: std::mem::transmute(sym(c"XDestroyWindow")?),
            XSelectInput: std::mem::transmute(sym(c"XSelectInput")?),
            XMapWindow: std::mem::transmute(sym(c"XMapWindow")?),
            XStoreName: std::mem::transmute(sym(c"XStoreName")?),
            XInternAtom: std::mem::transmute(sym(c"XInternAtom")?),
            XSendEvent: std::mem::transmute(sym(c"XSendEvent")?),
            XSetWMProtocols: std::mem::transmute(sym(c"XSetWMProtocols")?),
            XChangeProperty: std::mem::transmute(sym(c"XChangeProperty")?),
            XSetWMNormalHints: std::mem::transmute(sym(c"XSetWMNormalHints")?),
            XNextEvent: std::mem::transmute(sym(c"XNextEvent")?),
            XPending: std::mem::transmute(sym(c"XPending")?),
            XConnectionNumber: std::mem::transmute(sym(c"XConnectionNumber")?),
            XCreateImage: std::mem::transmute(sym(c"XCreateImage")?),
            XPutImage: std::mem::transmute(sym(c"XPutImage")?),
            XFree: std::mem::transmute(sym(c"XFree")?),
            XFlush: std::mem::transmute(sym(c"XFlush")?),
            XCreateFontCursor: std::mem::transmute(sym(c"XCreateFontCursor")?),
            XCreateBitmapFromData: std::mem::transmute(sym(c"XCreateBitmapFromData")?),
            XCreatePixmapCursor: std::mem::transmute(sym(c"XCreatePixmapCursor")?),
            XDefineCursor: std::mem::transmute(sym(c"XDefineCursor")?),
            XLookupKeysym: std::mem::transmute(sym(c"XLookupKeysym")?),
            XLookupString: std::mem::transmute(sym(c"XLookupString")?),
            XGetDefault: std::mem::transmute(sym(c"XGetDefault")?),
        })
    })
    .as_ref()
}

/// The loaded library (`run` loads it before any call).
fn xlib() -> &'static XLib {
    load_xlib().expect("libX11 is loaded before the window opens")
}

#[allow(non_snake_case)]
unsafe fn XOpenDisplay(name: *const c_char) -> *mut Display {
    (xlib().XOpenDisplay)(name)
}

#[allow(non_snake_case)]
unsafe fn XCloseDisplay(d: *mut Display) -> c_int {
    (xlib().XCloseDisplay)(d)
}

#[allow(non_snake_case)]
unsafe fn XDefaultScreen(d: *mut Display) -> c_int {
    (xlib().XDefaultScreen)(d)
}

#[allow(non_snake_case)]
unsafe fn XRootWindow(d: *mut Display, screen: c_int) -> Window {
    (xlib().XRootWindow)(d, screen)
}

#[allow(non_snake_case)]
unsafe fn XDefaultVisual(d: *mut Display, screen: c_int) -> *mut Visual {
    (xlib().XDefaultVisual)(d, screen)
}

#[allow(non_snake_case)]
unsafe fn XDefaultDepth(d: *mut Display, screen: c_int) -> c_int {
    (xlib().XDefaultDepth)(d, screen)
}

#[allow(non_snake_case)]
unsafe fn XDefaultGC(d: *mut Display, screen: c_int) -> GC {
    (xlib().XDefaultGC)(d, screen)
}

#[allow(non_snake_case)]
unsafe fn XBlackPixel(d: *mut Display, screen: c_int) -> c_ulong {
    (xlib().XBlackPixel)(d, screen)
}

#[allow(non_snake_case)]
unsafe fn XCreateSimpleWindow(d: *mut Display, parent: Window, x: c_int, y: c_int, w: c_uint, h: c_uint, border_w: c_uint, border: c_ulong, bg: c_ulong) -> Window {
    (xlib().XCreateSimpleWindow)(d, parent, x, y, w, h, border_w, border, bg)
}

#[allow(non_snake_case)]
unsafe fn XDestroyWindow(d: *mut Display, w: Window) -> c_int {
    (xlib().XDestroyWindow)(d, w)
}

#[allow(non_snake_case)]
unsafe fn XSelectInput(d: *mut Display, w: Window, mask: c_long) -> c_int {
    (xlib().XSelectInput)(d, w, mask)
}

#[allow(non_snake_case)]
unsafe fn XMapWindow(d: *mut Display, w: Window) -> c_int {
    (xlib().XMapWindow)(d, w)
}

#[allow(non_snake_case)]
unsafe fn XStoreName(d: *mut Display, w: Window, name: *const c_char) -> c_int {
    (xlib().XStoreName)(d, w, name)
}

#[allow(non_snake_case)]
unsafe fn XInternAtom(d: *mut Display, name: *const c_char, only_if_exists: c_int) -> Atom {
    (xlib().XInternAtom)(d, name, only_if_exists)
}

#[allow(non_snake_case)]
unsafe fn XSendEvent(d: *mut Display, w: Window, propagate: c_int, mask: c_long, ev: *mut XEvent) -> c_int {
    (xlib().XSendEvent)(d, w, propagate, mask, ev)
}

#[allow(non_snake_case)]
unsafe fn XSetWMProtocols(d: *mut Display, w: Window, atoms: *mut Atom, n: c_int) -> c_int {
    (xlib().XSetWMProtocols)(d, w, atoms, n)
}

#[allow(non_snake_case)]
unsafe fn XChangeProperty(d: *mut Display, w: Window, property: Atom, ty: Atom, format: c_int, mode: c_int, data: *const u8, n: c_int) -> c_int {
    (xlib().XChangeProperty)(d, w, property, ty, format, mode, data, n)
}

#[allow(non_snake_case)]
unsafe fn XSetWMNormalHints(d: *mut Display, w: Window, hints: *mut XSizeHints) {
    (xlib().XSetWMNormalHints)(d, w, hints)
}

#[allow(non_snake_case)]
unsafe fn XNextEvent(d: *mut Display, ev: *mut XEvent) -> c_int {
    (xlib().XNextEvent)(d, ev)
}

#[allow(non_snake_case)]
unsafe fn XPending(d: *mut Display) -> c_int {
    (xlib().XPending)(d)
}

#[allow(non_snake_case)]
unsafe fn XConnectionNumber(d: *mut Display) -> c_int {
    (xlib().XConnectionNumber)(d)
}

#[allow(non_snake_case)]
unsafe fn XCreateImage(d: *mut Display, v: *mut Visual, depth: c_uint, format: c_int, offset: c_int, data: *mut c_char, w: c_uint, h: c_uint, pad: c_int, bpl: c_int) -> *mut XImage {
    (xlib().XCreateImage)(d, v, depth, format, offset, data, w, h, pad, bpl)
}

#[allow(non_snake_case)]
unsafe fn XPutImage(d: *mut Display, dr: Window, gc: GC, img: *mut XImage, sx: c_int, sy: c_int, dx: c_int, dy: c_int, w: c_uint, h: c_uint) -> c_int {
    (xlib().XPutImage)(d, dr, gc, img, sx, sy, dx, dy, w, h)
}

#[allow(non_snake_case)]
unsafe fn XFree(p: *mut c_void) -> c_int {
    (xlib().XFree)(p)
}

#[allow(non_snake_case)]
unsafe fn XFlush(d: *mut Display) -> c_int {
    (xlib().XFlush)(d)
}

#[allow(non_snake_case)]
unsafe fn XCreateFontCursor(d: *mut Display, shape: c_uint) -> XCursor {
    (xlib().XCreateFontCursor)(d, shape)
}

#[allow(non_snake_case)]
unsafe fn XCreateBitmapFromData(d: *mut Display, dr: Window, data: *const c_char, w: c_uint, h: c_uint) -> c_ulong {
    (xlib().XCreateBitmapFromData)(d, dr, data, w, h)
}

#[allow(non_snake_case)]
unsafe fn XCreatePixmapCursor(d: *mut Display, source: c_ulong, mask: c_ulong, fg: *mut XColor, bg: *mut XColor, x: c_uint, y: c_uint) -> XCursor {
    (xlib().XCreatePixmapCursor)(d, source, mask, fg, bg, x, y)
}

#[allow(non_snake_case)]
unsafe fn XDefineCursor(d: *mut Display, w: Window, c: XCursor) -> c_int {
    (xlib().XDefineCursor)(d, w, c)
}

#[allow(non_snake_case)]
unsafe fn XLookupKeysym(ev: *mut XButtonEvent, index: c_int) -> c_ulong {
    (xlib().XLookupKeysym)(ev, index)
}

#[allow(non_snake_case)]
unsafe fn XLookupString(ev: *mut XButtonEvent, buf: *mut c_char, len: c_int, ks: *mut c_ulong, status: *mut c_void) -> c_int {
    (xlib().XLookupString)(ev, buf, len, ks, status)
}

#[allow(non_snake_case)]
unsafe fn XGetDefault(d: *mut Display, program: *const c_char, option: *const c_char) -> *mut c_char {
    (xlib().XGetDefault)(d, program, option)
}

extern "C" {
    fn poll(fds: *mut PollFd, n: c_ulong, timeout: c_int) -> c_int;
    fn signal(sig: c_int, handler: usize) -> usize;
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Set by SIGTERM (logout / shutdown asks programs to end with it); the event
/// loop then lets the app keep its unsaved work and quit.
static TERM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_term(_: c_int) {
    // (Only an atomic store: all a signal handler may safely do here.)
    TERM.store(true, std::sync::atomic::Ordering::Relaxed);
}

const KeyPress: c_int = 2;
const ButtonPress: c_int = 4;
const ButtonRelease: c_int = 5;
const MotionNotify: c_int = 6;
const LeaveNotify: c_int = 8;
const FocusOut: c_int = 10;
const Expose: c_int = 12;
const ConfigureNotify: c_int = 22;
const ClientMessage: c_int = 33;

const EVENT_MASK: c_long = (1 << 0)   // KeyPress
    | (1 << 2)   // ButtonPress
    | (1 << 3)   // ButtonRelease
    | (1 << 5)   // LeaveWindow
    | (1 << 6)   // PointerMotion
    | (1 << 15)  // Exposure
    | (1 << 17)  // StructureNotify
    | (1 << 21); // FocusChange

fn map_keysym(ks: c_ulong) -> Option<Key> {
    Some(match ks {
        0xff1b => Key::Escape,
        0xff0d | 0xff8d => Key::Enter,
        0x20 => Key::Space,
        0xff09 => Key::Tab,
        0xff08 => Key::Backspace,
        0xffff => Key::Delete,
        0xff51 => Key::Left,
        0xff52 => Key::Up,
        0xff53 => Key::Right,
        0xff54 => Key::Down,
        0xff50 => Key::Home,
        0xff57 => Key::End,
        0xff55 => Key::PageUp,
        0xff56 => Key::PageDown,
        0xff63 => Key::Insert,
        0x2b | 0x3d | 0xffab => Key::Plus,
        0x2d | 0xffad => Key::Minus,
        0x2c => Key::Char(','),
        0x2e => Key::Char('.'),
        0x2f => Key::Char('/'),
        0x3b => Key::Char(';'),
        0x5b => Key::Char('['),
        0x5d => Key::Char(']'),
        0x60 => Key::Char('`'),
        0xffbe..=0xffc9 => Key::F((ks - 0xffbe + 1) as u8),
        0x30..=0x39 | 0x61..=0x7a => Key::Char(ks as u8 as char),
        0x41..=0x5a => Key::Char((ks as u8 as char).to_ascii_lowercase()),
        _ => return None,
    })
}

fn mods(state: c_uint) -> Mods {
    Mods { shift: state & 1 != 0, ctrl: state & 4 != 0, alt: state & 8 != 0 }
}

unsafe fn detect_scale(d: *mut Display) -> f32 {
    if let Ok(v) = std::env::var("TIEPHOID_SCALE") {
        if let Ok(s) = v.parse::<f32>() {
            return s.clamp(0.5, 4.0);
        }
    }
    let prog = CString::new("Xft").unwrap();
    let opt = CString::new("dpi").unwrap();
    let p = XGetDefault(d, prog.as_ptr(), opt.as_ptr());
    if !p.is_null() {
        if let Ok(s) = CStr::from_ptr(p).to_str() {
            if let Ok(dpi) = s.trim().parse::<f32>() {
                return (dpi / 96.0).clamp(0.5, 4.0);
            }
        }
    }
    1.0
}

/// Create the main window and run the event loop until the app quits.
pub fn run(title: &str, width: i32, height: i32, mut app: Box<dyn App>) {
    if load_xlib().is_none() {
        super::tell_user("X11 support (libX11) is missing, so the window can't open. Install your distribution's \"libX11\" package (libx11-6 on Debian / Ubuntu).", true);
        std::process::exit(1);
    }
    unsafe {
        let d = XOpenDisplay(null());
        if d.is_null() {
            super::tell_user("no X11 display was found, so the window can't open (is DISPLAY set? On Wayland, XWayland is needed for now).", true);
            std::process::exit(1);
        }
        let screen = XDefaultScreen(d);
        let depth = XDefaultDepth(d, screen);
        if depth != 24 && depth != 32 {
            eprintln!("Tiephoid: unsupported display depth {depth} (need 24/32-bit TrueColor)");
            std::process::exit(1);
        }
        let visual = XDefaultVisual(d, screen);
        let gc = XDefaultGC(d, screen);
        let scale = detect_scale(d);
        app.on_dpi(scale);

        let (mut w, mut h) = ((width as f32 * scale) as i32, (height as f32 * scale) as i32);
        let win = XCreateSimpleWindow(
            d,
            XRootWindow(d, screen),
            0,
            0,
            w as c_uint,
            h as c_uint,
            0,
            XBlackPixel(d, screen),
            XBlackPixel(d, screen),
        );
        XSelectInput(d, win, EVENT_MASK);
        let ctitle = CString::new(title).unwrap_or_default();
        XStoreName(d, win, ctitle.as_ptr());

        let mut hints: XSizeHints = std::mem::zeroed();
        hints.flags = 1 << 4; // PMinSize
        hints.min_width = 800;
        hints.min_height = 500;
        XSetWMNormalHints(d, win, &mut hints);

        let del_name = CString::new("WM_DELETE_WINDOW").unwrap();
        let mut wm_delete = XInternAtom(d, del_name.as_ptr(), 0);
        XSetWMProtocols(d, win, &mut wm_delete, 1);

        // Window icon (_NET_WM_ICON): [width, height, ARGB pixels...] per
        // size, drawn by src/icon.rs. Format-32 data is passed as C longs.
        let icon_name = CString::new("_NET_WM_ICON").unwrap();
        let net_wm_icon = XInternAtom(d, icon_name.as_ptr(), 0);
        let mut data: Vec<c_ulong> = Vec::new();
        for n in [16usize, 32, 48, 64, 128] {
            data.push(n as c_ulong);
            data.push(n as c_ulong);
            data.extend(crate::icon::icon_pixels(n).into_iter().map(|p| p as c_ulong));
        }
        const XA_CARDINAL: Atom = 6;
        XChangeProperty(d, win, net_wm_icon, XA_CARDINAL, 32, 0 /* PropModeReplace */, data.as_ptr() as *const u8, data.len() as c_int);
        // _NET_WM_PID and WM_CLIENT_MACHINE: window managers group windows and
        // offer "force quit" by them (EWMH; ICCCM).
        let pid_name = CString::new("_NET_WM_PID").unwrap();
        let net_wm_pid = XInternAtom(d, pid_name.as_ptr(), 0);
        let pid: c_ulong = std::process::id() as c_ulong;
        XChangeProperty(d, win, net_wm_pid, XA_CARDINAL, 32, 0, &pid as *const c_ulong as *const u8, 1);
        if let Ok(host) = std::fs::read_to_string("/proc/sys/kernel/hostname") {
            const XA_STRING: Atom = 31;
            const XA_WM_CLIENT_MACHINE: Atom = 36;
            let host = host.trim();
            XChangeProperty(d, win, XA_WM_CLIENT_MACHINE, XA_STRING, 8, 0, host.as_ptr(), host.len() as c_int);
        }

        let cursors = [
            XCreateFontCursor(d, 68),  // left_ptr
            XCreateFontCursor(d, 108), // sb_h_double_arrow
            XCreateFontCursor(d, 116), // sb_v_double_arrow
            XCreateFontCursor(d, 52),  // fleur
            XCreateFontCursor(d, 60),  // hand2
            {
                // No pointer: a 1 x 1 cursor whose mask shows nothing.
                let bits: [c_char; 1] = [0];
                let blank = XCreateBitmapFromData(d, win, bits.as_ptr(), 1, 1);
                let (mut fg, mut bg) = (XColor::default(), XColor::default());
                XCreatePixmapCursor(d, blank, blank, &mut fg, &mut bg, 0, 0)
            },
        ];
        XDefineCursor(d, win, cursors[0]);
        XMapWindow(d, win);

        let mut canvas = Canvas::new(w.max(1), h.max(1));
        let mut cur_cursor = Cursor::Arrow;
        let mut need_redraw = true;
        let mut animating = false;
        let mut wake: Option<std::time::Instant> = None;
        let mut quit = false;
        let fd = XConnectionNumber(d);
        let mut ev: XEvent = std::mem::zeroed();

        let handle = |ev: &mut XEvent, app: &mut Box<dyn App>, w: &mut i32, h: &mut i32| -> bool {
            let ty = ev.type_;
            let send = |app: &mut Box<dyn App>, e: Event| app.on_event(e);
            // (X11 file drop via XDND is a later milestone; use File > Import.)
            match ty {
                Expose => true,
                ConfigureNotify => {
                    let c = ev.configure;
                    if c.width != *w || c.height != *h {
                        *w = c.width;
                        *h = c.height;
                        send(app, Event::Resize)
                    } else {
                        false
                    }
                }
                MotionNotify => {
                    let b = ev.button;
                    // Shift / Ctrl / Alt as they are now (drop and drag modifiers):
                    // XMotionEvent has the same layout up to `state`.
                    let m = send(app, Event::Mods(mods(b.state)));
                    send(app, Event::MouseMove { x: b.x, y: b.y }) || m
                }
                ButtonPress | ButtonRelease => {
                    let b = ev.button;
                    let down = ty == ButtonPress;
                    let button = match b.button {
                        1 => MouseButton::Left,
                        2 => MouseButton::Middle,
                        3 => MouseButton::Right,
                        4 | 5 | 6 | 7 => {
                            if !down {
                                return false;
                            }
                            let (delta, horizontal) = match b.button {
                                4 => (1.0, false),
                                5 => (-1.0, false),
                                6 => (-1.0, true), // scroll left
                                _ => (1.0, true),  // scroll right
                            };
                            return send(app, Event::Wheel { delta, horizontal, mods: mods(b.state) });
                        }
                        _ => return false,
                    };
                    if down {
                        send(app, Event::MouseDown { button, x: b.x, y: b.y, mods: mods(b.state) })
                    } else {
                        send(app, Event::MouseUp { button, x: b.x, y: b.y })
                    }
                }
                KeyPress => {
                    let mut k = ev.button;
                    let ks = XLookupKeysym(&mut k, 0);
                    let mut redraw = match map_keysym(ks) {
                        Some(key) => send(app, Event::KeyDown { key, mods: mods(k.state) }),
                        None => false,
                    };
                    // Typed text (Latin-1 from the keyboard layout).
                    let mut buf = [0 as c_char; 16];
                    let mut sym: c_ulong = 0;
                    let n = XLookupString(&mut k, buf.as_mut_ptr(), buf.len() as c_int, &mut sym, std::ptr::null_mut());
                    for &b in &buf[..n.clamp(0, 16) as usize] {
                        let c = b as u8 as char;
                        if !c.is_control() {
                            redraw |= send(app, Event::Text(c));
                        }
                    }
                    redraw
                }
                LeaveNotify => send(app, Event::MouseLeave),
                FocusOut => send(app, Event::FocusLost),
                ClientMessage => {
                    let c = ev.client;
                    if c.data[0] as Atom == wm_delete {
                        send(app, Event::CloseRequested)
                    } else {
                        false
                    }
                }
                _ => false,
            }
        };

        const SIGTERM: c_int = 15;
        signal(SIGTERM, on_term as extern "C" fn(c_int) as usize);
        while !quit {
            if TERM.swap(false, std::sync::atomic::Ordering::Relaxed) {
                app.on_event(Event::SessionEnding);
                if app.should_quit() {
                    break;
                }
            }
            while XPending(d) > 0 {
                XNextEvent(d, &mut ev);
                need_redraw |= handle(&mut ev, &mut app, &mut w, &mut h);
                if app.should_quit() {
                    quit = true;
                    break;
                }
            }
            if quit {
                break;
            }

            if need_redraw || animating {
                need_redraw = false;
                if canvas.width() != w.max(1) || canvas.height() != h.max(1) {
                    canvas.resize(w.max(1), h.max(1));
                }
                let out = app.frame(&mut canvas);
                let img = XCreateImage(
                    d,
                    visual,
                    depth as c_uint,
                    2, // ZPixmap
                    0,
                    canvas.pixels_mut().as_mut_ptr() as *mut c_char,
                    canvas.width() as c_uint,
                    canvas.height() as c_uint,
                    32,
                    canvas.width() * 4,
                );
                if !img.is_null() {
                    XPutImage(d, win, gc, img, 0, 0, 0, 0, canvas.width() as c_uint, canvas.height() as c_uint);
                    XFree(img); // frees the struct only; pixel data is ours
                }
                if out.cursor != cur_cursor {
                    cur_cursor = out.cursor;
                    let i = match cur_cursor {
                        Cursor::Arrow => 0,
                        Cursor::ResizeH => 1,
                        Cursor::ResizeV => 2,
                        Cursor::Move => 3,
                        Cursor::Hand => 4,
                        Cursor::Hidden => 5,
                    };
                    XDefineCursor(d, win, cursors[i]);
                }
                if let Some(super::WindowCmd::Fullscreen(on)) = out.window {
                    // Ask the window manager (EWMH _NET_WM_STATE_FULLSCREEN).
                    let state = XInternAtom(d, c"_NET_WM_STATE".as_ptr(), 0);
                    let full = XInternAtom(d, c"_NET_WM_STATE_FULLSCREEN".as_ptr(), 0);
                    let mut ev: XEvent = std::mem::zeroed();
                    ev.client = XClientMessageEvent {
                        type_: ClientMessage,
                        serial: 0,
                        send_event: 1,
                        display: d,
                        window: win,
                        message_type: state,
                        format: 32,
                        data: [on as c_long, full as c_long, 0, 1, 0],
                    };
                    XSendEvent(d, XRootWindow(d, screen), 0, 0x0018_0000 /* SubstructureRedirect|Notify */, &mut ev);
                }
                XFlush(d);
                animating = out.animate;
                wake = out.wake_ms.map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms as u64));
                if out.quit {
                    break;
                }
                if animating {
                    let mut pfd = PollFd { fd, events: 1 /* POLLIN */, revents: 0 };
                    poll(&mut pfd, 1, 15);
                }
                continue;
            }

            // Idle: block until the next event arrives (or a wake-up is due),
            // looking up at least every 250 ms for a SIGTERM.
            let ms = wake.map_or(250, |t| (t.saturating_duration_since(std::time::Instant::now()).as_millis() as i32).min(250));
            let mut pfd = PollFd { fd, events: 1 /* POLLIN */, revents: 0 };
            // (-1: a signal interrupted the wait; look round again.)
            if XPending(d) == 0 && poll(&mut pfd, 1, ms) <= 0 {
                if wake.is_some_and(|t| std::time::Instant::now() >= t) {
                    wake = None;
                    need_redraw = true;
                }
                continue;
            }
            XNextEvent(d, &mut ev);
            need_redraw |= handle(&mut ev, &mut app, &mut w, &mut h);
            if app.should_quit() {
                quit = true;
            }
        }

        XDestroyWindow(d, win);
        XCloseDisplay(d);
    }
}
