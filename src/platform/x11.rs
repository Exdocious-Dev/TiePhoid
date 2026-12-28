// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
struct XSetWindowAttributes {
    background_pixmap: c_ulong,
    background_pixel: c_ulong,
    border_pixmap: c_ulong,
    border_pixel: c_ulong,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    colormap: c_ulong,
    cursor: c_ulong,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct XSelectionEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    requestor: Window,
    selection: Atom,
    target: Atom,
    property: Atom,
    time: c_ulong,
}

/// Another program asks for what we put on the clipboard.
#[repr(C)]
#[derive(Clone, Copy)]
struct XSelectionRequestEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    owner: Window,
    requestor: Window,
    selection: Atom,
    target: Atom,
    property: Atom,
    time: c_ulong,
}

/// Another program took the clipboard over.
#[repr(C)]
#[derive(Clone, Copy)]
struct XSelectionClearEvent {
    type_: c_int,
    serial: c_ulong,
    send_event: c_int,
    display: *mut Display,
    window: Window,
    selection: Atom,
    time: c_ulong,
}

#[repr(C)]
union XEvent {
    type_: c_int,
    button: XButtonEvent,
    configure: XConfigureEvent,
    client: XClientMessageEvent,
    selection: XSelectionEvent,
    request: XSelectionRequestEvent,
    clear: XSelectionClearEvent,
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
    /// Held keys come as presses without releases between them.
    XkbSetDetectableAutoRepeat: unsafe extern "C" fn(*mut Display, c_int, *mut c_int) -> c_int,
    XLookupKeysym: unsafe extern "C" fn(*mut XButtonEvent, c_int) -> c_ulong,
    XLookupString: unsafe extern "C" fn(*mut XButtonEvent, *mut c_char, c_int, *mut c_ulong, *mut c_void) -> c_int,
    XGetDefault: unsafe extern "C" fn(*mut Display, *const c_char, *const c_char) -> *mut c_char,
    // Files dropped in (XDND): the dropped data as a selection.
    XConvertSelection: unsafe extern "C" fn(*mut Display, Atom, Atom, Atom, Window, c_ulong) -> c_int,
    XGetWindowProperty: unsafe extern "C" fn(*mut Display, Window, Atom, c_long, c_long, c_int, Atom, *mut Atom, *mut c_int, *mut c_ulong, *mut c_ulong, *mut *mut u8) -> c_int,
    // The clipboard (CLIPBOARD selection): ours when text is copied.
    XSetSelectionOwner: unsafe extern "C" fn(*mut Display, Atom, Window, c_ulong) -> c_int,
    XTranslateCoordinates: unsafe extern "C" fn(*mut Display, Window, Window, c_int, c_int, *mut c_int, *mut c_int, *mut Window) -> c_int,
    XDisplayWidth: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    XDisplayHeight: unsafe extern "C" fn(*mut Display, c_int) -> c_int,
    XWarpPointer: unsafe extern "C" fn(*mut Display, Window, Window, c_int, c_int, c_uint, c_uint, c_int, c_int) -> c_int,
    // Popup windows.
    XResizeWindow: unsafe extern "C" fn(*mut Display, Window, c_uint, c_uint) -> c_int,
    XRaiseWindow: unsafe extern "C" fn(*mut Display, Window) -> c_int,
    XUngrabPointer: unsafe extern "C" fn(*mut Display, c_ulong) -> c_int,
    // A window with the OpenGL visual.
    XCreateWindow: unsafe extern "C" fn(*mut Display, Window, c_int, c_int, c_uint, c_uint, c_uint, c_int, c_uint, *mut Visual, c_ulong, *mut XSetWindowAttributes) -> Window,
    XCreateColormap: unsafe extern "C" fn(*mut Display, Window, *mut Visual, c_int) -> c_ulong,
}

thread_local! {
    /// The keys down now (by keycode): pressed again without a release, a key is held.
    static KEYS_DOWN: std::cell::RefCell<[bool; 256]> = const { std::cell::RefCell::new([false; 256]) };
}

/// Notes a key as down or up; whether it was down before.
fn note_key(code: c_uint, down: bool) -> bool {
    KEYS_DOWN.with_borrow_mut(|k| std::mem::replace(&mut k[(code & 255) as usize], down))
}

static XLIB: std::sync::OnceLock<Option<XLib>> = std::sync::OnceLock::new();

/// Loads libX11 (once); None if it isn't on this system.
#[allow(clippy::missing_transmute_annotations)] // each symbol becomes its field's function type
fn load_xlib() -> Option<&'static XLib> {
    // SAFETY: pointers and handles used here are valid for this call and owned by this module.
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
            XkbSetDetectableAutoRepeat: std::mem::transmute(sym(c"XkbSetDetectableAutoRepeat")?),
            XLookupKeysym: std::mem::transmute(sym(c"XLookupKeysym")?),
            XLookupString: std::mem::transmute(sym(c"XLookupString")?),
            XGetDefault: std::mem::transmute(sym(c"XGetDefault")?),
            XConvertSelection: std::mem::transmute(sym(c"XConvertSelection")?),
            XGetWindowProperty: std::mem::transmute(sym(c"XGetWindowProperty")?),
            XSetSelectionOwner: std::mem::transmute(sym(c"XSetSelectionOwner")?),
            XTranslateCoordinates: std::mem::transmute(sym(c"XTranslateCoordinates")?),
            XDisplayWidth: std::mem::transmute(sym(c"XDisplayWidth")?),
            XDisplayHeight: std::mem::transmute(sym(c"XDisplayHeight")?),
            XWarpPointer: std::mem::transmute(sym(c"XWarpPointer")?),
            XResizeWindow: std::mem::transmute(sym(c"XResizeWindow")?),
            XRaiseWindow: std::mem::transmute(sym(c"XRaiseWindow")?),
            XUngrabPointer: std::mem::transmute(sym(c"XUngrabPointer")?),
            XCreateWindow: std::mem::transmute(sym(c"XCreateWindow")?),
            XCreateColormap: std::mem::transmute(sym(c"XCreateColormap")?),
        })
    })
    .as_ref()
}

/// The loaded library (`run` loads it before any call).
fn xlib() -> &'static XLib {
    load_xlib().expect("libX11 is loaded before the window opens")
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XOpenDisplay(name: *const c_char) -> *mut Display {
    (xlib().XOpenDisplay)(name)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XCloseDisplay(d: *mut Display) -> c_int {
    (xlib().XCloseDisplay)(d)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XDefaultScreen(d: *mut Display) -> c_int {
    (xlib().XDefaultScreen)(d)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XRootWindow(d: *mut Display, screen: c_int) -> Window {
    (xlib().XRootWindow)(d, screen)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XDefaultVisual(d: *mut Display, screen: c_int) -> *mut Visual {
    (xlib().XDefaultVisual)(d, screen)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XDefaultDepth(d: *mut Display, screen: c_int) -> c_int {
    (xlib().XDefaultDepth)(d, screen)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XDefaultGC(d: *mut Display, screen: c_int) -> GC {
    (xlib().XDefaultGC)(d, screen)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XBlackPixel(d: *mut Display, screen: c_int) -> c_ulong {
    (xlib().XBlackPixel)(d, screen)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XCreateSimpleWindow(d: *mut Display, parent: Window, x: c_int, y: c_int, w: c_uint, h: c_uint, border_w: c_uint, border: c_ulong, bg: c_ulong) -> Window {
    (xlib().XCreateSimpleWindow)(d, parent, x, y, w, h, border_w, border, bg)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XDestroyWindow(d: *mut Display, w: Window) -> c_int {
    (xlib().XDestroyWindow)(d, w)
}

#[allow(non_snake_case)]
// SAFETY: indices are in-bounds for the plane stride/size; the buffer outlives this access.
unsafe fn XSelectInput(d: *mut Display, w: Window, mask: c_long) -> c_int {
    (xlib().XSelectInput)(d, w, mask)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XMapWindow(d: *mut Display, w: Window) -> c_int {
    (xlib().XMapWindow)(d, w)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XStoreName(d: *mut Display, w: Window, name: *const c_char) -> c_int {
    (xlib().XStoreName)(d, w, name)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XInternAtom(d: *mut Display, name: *const c_char, only_if_exists: c_int) -> Atom {
    (xlib().XInternAtom)(d, name, only_if_exists)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XSendEvent(d: *mut Display, w: Window, propagate: c_int, mask: c_long, ev: *mut XEvent) -> c_int {
    (xlib().XSendEvent)(d, w, propagate, mask, ev)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XSetWMProtocols(d: *mut Display, w: Window, atoms: *mut Atom, n: c_int) -> c_int {
    (xlib().XSetWMProtocols)(d, w, atoms, n)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XChangeProperty(d: *mut Display, w: Window, property: Atom, ty: Atom, format: c_int, mode: c_int, data: *const u8, n: c_int) -> c_int {
    (xlib().XChangeProperty)(d, w, property, ty, format, mode, data, n)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XSetWMNormalHints(d: *mut Display, w: Window, hints: *mut XSizeHints) {
    (xlib().XSetWMNormalHints)(d, w, hints)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XNextEvent(d: *mut Display, ev: *mut XEvent) -> c_int {
    (xlib().XNextEvent)(d, ev)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XPending(d: *mut Display) -> c_int {
    (xlib().XPending)(d)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XConnectionNumber(d: *mut Display) -> c_int {
    (xlib().XConnectionNumber)(d)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XCreateImage(d: *mut Display, v: *mut Visual, depth: c_uint, format: c_int, offset: c_int, data: *mut c_char, w: c_uint, h: c_uint, pad: c_int, bpl: c_int) -> *mut XImage {
    (xlib().XCreateImage)(d, v, depth, format, offset, data, w, h, pad, bpl)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XPutImage(d: *mut Display, dr: Window, gc: GC, img: *mut XImage, sx: c_int, sy: c_int, dx: c_int, dy: c_int, w: c_uint, h: c_uint) -> c_int {
    (xlib().XPutImage)(d, dr, gc, img, sx, sy, dx, dy, w, h)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XFree(p: *mut c_void) -> c_int {
    (xlib().XFree)(p)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XFlush(d: *mut Display) -> c_int {
    (xlib().XFlush)(d)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XCreateFontCursor(d: *mut Display, shape: c_uint) -> XCursor {
    (xlib().XCreateFontCursor)(d, shape)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XCreateBitmapFromData(d: *mut Display, dr: Window, data: *const c_char, w: c_uint, h: c_uint) -> c_ulong {
    (xlib().XCreateBitmapFromData)(d, dr, data, w, h)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XCreatePixmapCursor(d: *mut Display, source: c_ulong, mask: c_ulong, fg: *mut XColor, bg: *mut XColor, x: c_uint, y: c_uint) -> XCursor {
    (xlib().XCreatePixmapCursor)(d, source, mask, fg, bg, x, y)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XDefineCursor(d: *mut Display, w: Window, c: XCursor) -> c_int {
    (xlib().XDefineCursor)(d, w, c)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XLookupKeysym(ev: *mut XButtonEvent, index: c_int) -> c_ulong {
    (xlib().XLookupKeysym)(ev, index)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
unsafe fn XLookupString(ev: *mut XButtonEvent, buf: *mut c_char, len: c_int, ks: *mut c_ulong, status: *mut c_void) -> c_int {
    (xlib().XLookupString)(ev, buf, len, ks, status)
}

#[allow(non_snake_case)]
// SAFETY: Display/Window arguments come from successful Xlib calls; function pointer was loaded from libX11.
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
const KeyRelease: c_int = 3;
const ButtonPress: c_int = 4;
const ButtonRelease: c_int = 5;
const MotionNotify: c_int = 6;
const LeaveNotify: c_int = 8;
const FocusOut: c_int = 10;
const Expose: c_int = 12;
const ConfigureNotify: c_int = 22;
const ClientMessage: c_int = 33;
const SelectionNotify: c_int = 31;
const SelectionClear: c_int = 29;
const SelectionRequest: c_int = 30;
const XA_STRING_: Atom = 31;

/// Paths from a text/uri-list (file:// lines, %XX escapes); other lines and schemes left out.
fn uri_list_paths(text: &str) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("file://") else { continue };
        // file://host/path: the path starts at the first slash after the host.
        let path = match rest.find('/') {
            Some(i) => &rest[i..],
            None => continue,
        };
        let b = path.as_bytes();
        let mut bytes = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                if let Ok(v) = u8::from_str_radix(&path[i + 1..i + 3], 16) {
                    bytes.push(v);
                    i += 3;
                    continue;
                }
            }
            bytes.push(b[i]);
            i += 1;
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            out.push(std::path::PathBuf::from(std::ffi::OsString::from_vec(bytes)));
        }
        #[cfg(not(unix))]
        out.push(std::path::PathBuf::from(String::from_utf8_lossy(&bytes).into_owned()));
    }
    out
}

const EVENT_MASK: c_long = (1 << 0)   // KeyPress
    | (1 << 1)   // KeyRelease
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
        // F1-F24 (F13 and up: pen buttons, macro pads).
        0xffbe..=0xffd5 => Key::F((ks - 0xffbe + 1) as u8),
        0x30..=0x39 | 0x61..=0x7a => Key::Char(ks as u8 as char),
        0x41..=0x5a => Key::Char((ks as u8 as char).to_ascii_lowercase()),
        _ => return None,
    })
}

fn mods(state: c_uint) -> Mods {
    Mods { shift: state & 1 != 0, ctrl: state & 4 != 0, alt: state & 8 != 0 }
}

// SAFETY: caller upholds the documented invariants for this function (valid pointers, lifetimes, and feature checks).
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
/// Drawing on the graphics card (OpenGL through GLX, libGL loaded at run
/// time): the context on the window, and the compositor (gl.rs).
struct Glx {
    renderer: super::gl::GlRenderer,
    swap: unsafe extern "C" fn(*mut Display, Window),
}

/// The main window made with an OpenGL visual (w x h), its context and the
/// compositor; Err (the caller makes the plain window, drawing on the CPU)
/// where there is no GLX or no suitable visual, or anything fails (the window
/// made here is then destroyed).
// SAFETY: symbol was resolved from the loaded library and matches this signature; Display is open.
unsafe fn init_glx(d: *mut Display, screen: c_int, w: c_uint, h: c_uint) -> Result<(Window, Glx), String> {
    #[link(name = "dl")]
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    #[repr(C)]
    struct XVisualInfo {
        visual: *mut Visual,
        visualid: c_ulong,
        screen: c_int,
        depth: c_int,
        class: c_int,
        red_mask: c_ulong,
        green_mask: c_ulong,
        blue_mask: c_ulong,
        colormap_size: c_int,
        bits_per_rgb: c_int,
    }
    let lib = dlopen(c"libGL.so.1".as_ptr(), 2);
    if lib.is_null() {
        return Err("no libGL.so.1".into());
    }
    let sym = |n: &std::ffi::CStr| -> Result<*mut c_void, String> {
        let p = dlsym(lib, n.as_ptr());
        if p.is_null() {
            Err(format!("libGL: no {}", n.to_string_lossy()))
        } else {
            Ok(p)
        }
    };
    type ChooseFn = unsafe extern "C" fn(*mut Display, c_int, *mut c_int) -> *mut XVisualInfo;
    type CreateFn = unsafe extern "C" fn(*mut Display, *mut XVisualInfo, *mut c_void, c_int) -> *mut c_void;
    type MakeFn = unsafe extern "C" fn(*mut Display, Window, *mut c_void) -> c_int;
    type ProcFn = unsafe extern "C" fn(*const u8) -> *const c_void;
    let choose: ChooseFn = std::mem::transmute(sym(c"glXChooseVisual")?);
    let create: CreateFn = std::mem::transmute(sym(c"glXCreateContext")?);
    let make: MakeFn = std::mem::transmute(sym(c"glXMakeCurrent")?);
    let swap: unsafe extern "C" fn(*mut Display, Window) = std::mem::transmute(sym(c"glXSwapBuffers")?);
    let proc_: ProcFn = std::mem::transmute(sym(c"glXGetProcAddressARB")?);
    // GLX_RGBA, GLX_DOUBLEBUFFER, red / green / blue 8, end.
    let mut attrs = [4, 5, 8, 8, 9, 8, 10, 8, 0];
    let vi = choose(d, screen, attrs.as_mut_ptr());
    if vi.is_null() {
        return Err("no OpenGL visual".into());
    }
    // The window in that visual (its own colormap), black.
    let root = XRootWindow(d, screen);
    let cmap = (xlib().XCreateColormap)(d, root, (*vi).visual, 0 /* AllocNone */);
    let mut attrs: XSetWindowAttributes = std::mem::zeroed();
    attrs.colormap = cmap;
    attrs.border_pixel = 0;
    attrs.background_pixel = 0;
    let win = (xlib().XCreateWindow)(d, root, 0, 0, w.max(1), h.max(1), 0, (*vi).depth, 1 /* InputOutput */, (*vi).visual, (1 << 1) | (1 << 3) | (1 << 13) /* CWBackPixel | CWBorderPixel | CWColormap */, &mut attrs);
    if win == 0 {
        XFree(vi as *mut c_void);
        return Err("no window in the OpenGL visual".into());
    }
    let ctx = create(d, vi, std::ptr::null_mut(), 1);
    XFree(vi as *mut c_void);
    if ctx.is_null() || make(d, win, ctx) == 0 {
        XDestroyWindow(d, win);
        return Err("glXCreateContext / glXMakeCurrent failed".into());
    }
    let load = |name: &str| -> *const c_void {
        let c = CString::new(name).unwrap_or_default();
        let p = proc_(c.as_ptr() as *const u8);
        if p.is_null() {
            dlsym(lib, c.as_ptr()) as *const c_void
        } else {
            p
        }
    };
    let renderer = match super::gl::GlRenderer::new(&load) {
        Ok(r) => r,
        Err(e) => {
            make(d, 0, std::ptr::null_mut());
            XDestroyWindow(d, win);
            return Err(e);
        }
    };
    // Vsync where the driver offers it.
    let si = load("glXSwapIntervalMESA");
    if !si.is_null() {
        let f: unsafe extern "C" fn(c_uint) -> c_int = std::mem::transmute(si);
        f(1);
    }
    Ok((win, Glx { renderer, swap }))
}

pub fn run(title: &str, width: i32, height: i32, mut app: Box<dyn App>) {
    if load_xlib().is_none() {
        super::tell_user("X11 support (libX11) is missing, so the window can't open. Install your distribution's \"libX11\" package (libx11-6 on Debian / Ubuntu).", true);
        std::process::exit(1);
    }
    // SAFETY: pointers and handles used here are valid for this call and owned by this module.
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
        // TIEPHOID_NO_GPU=1 (or Preferences): drawing on the CPU.
        let glx_try = if std::env::var_os("TIEPHOID_NO_GPU").is_some() {
            Err("turned off by TIEPHOID_NO_GPU".to_string())
        } else if !app.wants_gpu() {
            Err("turned off in Preferences > Performance".to_string())
        } else {
            init_glx(d, screen, w as c_uint, h as c_uint)
        };
        let (win, mut glx) = match glx_try {
            Ok((gw, g)) => (gw, Ok(g)),
            Err(e) => {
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
                (win, Err(e))
            }
        };
        XSelectInput(d, win, EVENT_MASK);
        (xlib().XkbSetDetectableAutoRepeat)(d, 1, std::ptr::null_mut());
        let ctitle = CString::new(title).unwrap_or_default();
        XStoreName(d, win, ctitle.as_ptr());

        let mut hints: XSizeHints = std::mem::zeroed();
        hints.flags = 1 << 4; // PMinSize
        hints.min_width = 800;
        hints.min_height = 500;
        XSetWMNormalHints(d, win, &mut hints);

        // Files can be dropped on the window (XDND version 5).
        let atom = |n: &std::ffi::CStr| XInternAtom(d, n.as_ptr(), 0);
        let (xdnd_aware, xdnd_enter, xdnd_position, xdnd_status, xdnd_drop, xdnd_finished, xdnd_selection, xdnd_copy, uri_list, xdnd_data) = (
            atom(c"XdndAware"),
            atom(c"XdndEnter"),
            atom(c"XdndPosition"),
            atom(c"XdndStatus"),
            atom(c"XdndDrop"),
            atom(c"XdndFinished"),
            atom(c"XdndSelection"),
            atom(c"XdndActionCopy"),
            atom(c"text/uri-list"),
            atom(c"TIEPHOID_DROP"),
        );
        {
            const XA_ATOM: Atom = 4;
            let version: c_ulong = 5;
            XChangeProperty(d, win, xdnd_aware, XA_ATOM, 32, 0, &version as *const c_ulong as *const u8, 1);
        }
        // The clipboard: text pasted in (Ctrl+V asks for it into a property
        // of the window), and text copied (ours to give while we own it).
        let (clipboard, utf8, targets, clip_prop) = (atom(c"CLIPBOARD"), atom(c"UTF8_STRING"), atom(c"TARGETS"), atom(c"TIEPHOID_CLIP"));
        let clip_out: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        // The drag's source window.
        let mut dnd_source: Window = 0;
        let root = XRootWindow(d, screen);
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
            XCreateFontCursor(d, 34), // crosshair: the tool cursors (no tool art here yet)
        ];
        XDefineCursor(d, win, cursors[0]);
        XMapWindow(d, win);

        match &glx {
            Ok(g) => app.on_gpu(Some(g.renderer.name.clone())),
            Err(e) => {
                eprintln!("Tiephoid: GPU compositing unavailable ({e}); using CPU");
                app.on_gpu(None);
            }
        }
        if std::env::var_os("TIEPHOID_GPU_LOG").is_some() {
            if let Ok(g) = &glx {
                eprintln!("Tiephoid: drawing on the graphics card ({})", g.renderer.name);
            }
        }
        let mut canvas = Canvas::new(w.max(1), h.max(1));
        let mut cur_cursor = Cursor::Arrow;
        let mut need_redraw = true;
        let mut animating = false;
        let mut redraw_at = std::time::Instant::now();
        let mut wake: Option<std::time::Instant> = None;
        let mut quit = false;
        let fd = XConnectionNumber(d);
        let mut ev: XEvent = std::mem::zeroed();

        // The app's popups as windows of their own (see PopupSpec): their X
        // window and canvas. (Shared with the event handler: which window an
        // event is for.)
        struct XPopup {
            spec: super::PopupSpec,
            win: Window,
            canvas: Canvas,
            cursor: Cursor,
        }
        let popups: std::cell::RefCell<Vec<XPopup>> = std::cell::RefCell::new(Vec::new());
        let moveresize = XInternAtom(d, c"_NET_WM_MOVERESIZE".as_ptr(), 0);
        // Compact (the first window): the size before.
        let mut compact_before: Option<(i32, i32)> = None;
        let mut handle = |ev: &mut XEvent, app: &mut Box<dyn App>, w: &mut i32, h: &mut i32| -> bool {
            let ty = ev.type_;
            // (Every event kind handled here has its window where a button event has it.)
            let target = ev.button.window;
            let popup = popups.borrow().iter().find(|p| p.win == target).map(|p| (p.spec.id, p.spec.drag));
            let send = |app: &mut Box<dyn App>, e: Event| match popup {
                Some((id, _)) => app.popup_event(id, e),
                None => app.on_event(e),
            };
            if let Some((_, drag)) = popup {
                // A popup: resizes are the app's own; a press on its drag strip
                // moves it (the window manager does: _NET_WM_MOVERESIZE).
                if ty == ConfigureNotify {
                    return true;
                }
                if ty == ButtonPress && ev.button.button == 1 {
                    let b = ev.button;
                    let (dx, dy, dw, dh) = drag;
                    if b.x >= dx && b.x < dx + dw && b.y >= dy && b.y < dy + dh {
                        (xlib().XUngrabPointer)(d, b.time);
                        let mut m: XEvent = std::mem::zeroed();
                        m.client = XClientMessageEvent { type_: ClientMessage, serial: 0, send_event: 1, display: d, window: target, message_type: moveresize, format: 32, data: [b.x_root as c_long, b.y_root as c_long, 8 /* move */, 1, 1] };
                        XSendEvent(d, root, 0, 0x0018_0000, &mut m);
                        XFlush(d);
                        return false;
                    }
                }
            }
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
                    let held = note_key(k.button, true);
                    let ks = XLookupKeysym(&mut k, 0);
                    let mut redraw = match map_keysym(ks) {
                        Some(key) if held => send(app, Event::KeyRepeat { key, mods: mods(k.state) }),
                        Some(key) => send(app, Event::KeyDown { key, mods: mods(k.state) }),
                        None => false,
                    };
                    // Ctrl+V: the clipboard's text, asked for (it comes as SelectionNotify).
                    let m = mods(k.state);
                    if !held && m.ctrl && !m.alt && matches!(map_keysym(ks), Some(Key::Char('v' | 'V'))) {
                        (xlib().XConvertSelection)(d, clipboard, utf8, clip_prop, target, 0 /* CurrentTime */);
                        (xlib().XFlush)(d);
                    }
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
                KeyRelease => {
                    let mut k = ev.button;
                    note_key(k.button, false);
                    match map_keysym(XLookupKeysym(&mut k, 0)) {
                        Some(key) => send(app, Event::KeyUp { key }),
                        None => false,
                    }
                }
                LeaveNotify => send(app, Event::MouseLeave),
                FocusOut => {
                    KEYS_DOWN.with_borrow_mut(|k| *k = [false; 256]);
                    send(app, Event::FocusLost)
                }
                ClientMessage => {
                    let c = ev.client;
                    // A reply to the drag's source (XdndStatus / XdndFinished).
                    let reply = |to: Window, kind: Atom, data: [c_long; 5]| {
                        let mut r: XEvent = std::mem::zeroed();
                        r.client = XClientMessageEvent { type_: ClientMessage, serial: 0, send_event: 1, display: d, window: to, message_type: kind, format: 32, data };
                        XSendEvent(d, to, 0, 0, &mut r);
                        (xlib().XFlush)(d);
                    };
                    if c.message_type == xdnd_enter {
                        dnd_source = c.data[0] as Window;
                        false
                    } else if c.message_type == xdnd_position {
                        dnd_source = c.data[0] as Window;
                        // Accepted anywhere, as a copy.
                        reply(dnd_source, xdnd_status, [win as c_long, 1, 0, 0, xdnd_copy as c_long]);
                        false
                    } else if c.message_type == xdnd_drop {
                        dnd_source = c.data[0] as Window;
                        // The dropped files as a list of URIs, into a property of this window.
                        (xlib().XConvertSelection)(d, xdnd_selection, uri_list, xdnd_data, win, c.data[2] as c_ulong);
                        false
                    } else if c.data[0] as Atom == wm_delete {
                        send(app, Event::CloseRequested)
                    } else {
                        false
                    }
                }
                SelectionNotify if ev.selection.selection == clipboard => {
                    let sel = ev.selection;
                    if sel.property == 0 {
                        // No UTF-8 offered: plain Latin-1 text then.
                        if sel.target == utf8 {
                            (xlib().XConvertSelection)(d, clipboard, XA_STRING_, clip_prop, sel.requestor, 0);
                            (xlib().XFlush)(d);
                        }
                        return false;
                    }
                    let (mut ty, mut fmt, mut n, mut after, mut data) = (0 as Atom, 0 as c_int, 0 as c_ulong, 0 as c_ulong, std::ptr::null_mut::<u8>());
                    let mut text = None;
                    if (xlib().XGetWindowProperty)(d, sel.requestor, clip_prop, 0, 1 << 20, 1, 0, &mut ty, &mut fmt, &mut n, &mut after, &mut data) == 0 && !data.is_null() {
                        if fmt == 8 {
                            let bytes = std::slice::from_raw_parts(data, n as usize);
                            text = Some(if ty == XA_STRING_ { bytes.iter().map(|b| *b as char).collect() } else { String::from_utf8_lossy(bytes).into_owned() });
                        }
                        (xlib().XFree)(data as *mut c_void);
                    }
                    match text {
                        Some(t) => send(app, Event::Paste(t)),
                        None => false,
                    }
                }
                SelectionRequest => {
                    // Another program pastes what we copied.
                    let rq = ev.request;
                    let prop = if rq.property == 0 { rq.target } else { rq.property };
                    let mut ok = false;
                    if rq.selection == clipboard {
                        if let Some(t) = clip_out.borrow().as_ref() {
                            if rq.target == targets {
                                const XA_ATOM: Atom = 4;
                                let list = [targets, utf8, XA_STRING_];
                                XChangeProperty(d, rq.requestor, prop, XA_ATOM, 32, 0, list.as_ptr() as *const u8, list.len() as c_int);
                                ok = true;
                            } else if rq.target == utf8 || rq.target == XA_STRING_ {
                                let bytes: Vec<u8> = if rq.target == utf8 { t.as_bytes().to_vec() } else { t.chars().map(|c| if (c as u32) < 256 { c as u32 as u8 } else { b'?' }).collect() };
                                XChangeProperty(d, rq.requestor, prop, rq.target, 8, 0, bytes.as_ptr(), bytes.len() as c_int);
                                ok = true;
                            }
                        }
                    }
                    let mut r: XEvent = std::mem::zeroed();
                    r.selection = XSelectionEvent { type_: SelectionNotify, serial: 0, send_event: 1, display: d, requestor: rq.requestor, selection: rq.selection, target: rq.target, property: if ok { prop } else { 0 }, time: rq.time };
                    XSendEvent(d, rq.requestor, 0, 0, &mut r);
                    (xlib().XFlush)(d);
                    false
                }
                SelectionClear => {
                    if ev.clear.selection == clipboard {
                        *clip_out.borrow_mut() = None;
                    }
                    false
                }
                SelectionNotify => {
                    let sel = ev.selection;
                    if sel.selection != xdnd_selection {
                        return false;
                    }
                    let mut paths = Vec::new();
                    if sel.property != 0 {
                        let (mut ty, mut fmt, mut n, mut after, mut data) = (0 as Atom, 0 as c_int, 0 as c_ulong, 0 as c_ulong, std::ptr::null_mut::<u8>());
                        if (xlib().XGetWindowProperty)(d, win, xdnd_data, 0, 1 << 20, 1, 0, &mut ty, &mut fmt, &mut n, &mut after, &mut data) == 0 && !data.is_null() {
                            if fmt == 8 {
                                let text = String::from_utf8_lossy(std::slice::from_raw_parts(data, n as usize)).into_owned();
                                paths = uri_list_paths(&text);
                            }
                            (xlib().XFree)(data as *mut c_void);
                        }
                    }
                    if dnd_source != 0 {
                        let mut r: XEvent = std::mem::zeroed();
                        r.client = XClientMessageEvent { type_: ClientMessage, serial: 0, send_event: 1, display: d, window: dnd_source, message_type: xdnd_finished, format: 32, data: [win as c_long, (!paths.is_empty()) as c_long, xdnd_copy as c_long, 0, 0] };
                        XSendEvent(d, dnd_source, 0, 0, &mut r);
                        (xlib().XFlush)(d);
                        dnd_source = 0;
                    }
                    if paths.is_empty() {
                        false
                    } else {
                        send(app, Event::FilesDropped { paths })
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
                {
                    // The screen, from the window's corner (all of X's screen).
                    let (mut rx, mut ry, mut child) = (0, 0, 0);
                    (xlib().XTranslateCoordinates)(d, win, root, 0, 0, &mut rx, &mut ry, &mut child);
                    super::set_screen(Some(super::Screen { x: -rx, y: -ry, w: (xlib().XDisplayWidth)(d, screen), h: (xlib().XDisplayHeight)(d, screen) }));
                }
                let out = app.frame(&mut canvas);
                if let Some((x, y)) = out.warp {
                    (xlib().XWarpPointer)(d, 0, win, 0, 0, 0, 0, x, y);
                }
                if let Ok(g) = glx.as_mut() {
                    g.renderer.render(&canvas, &out.video);
                    (g.swap)(d, win);
                }
                let img = if glx.is_ok() { std::ptr::null_mut() } else { XCreateImage(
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
                ) };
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
                        Cursor::Tool(_) => 6,
                    };
                    XDefineCursor(d, win, cursors[i]);
                }
                // The popups: made, resized, raised, closed as the app wants, then drawn.
                {
                    let mut ps = popups.borrow_mut();
                    ps.retain(|p| {
                        let keep = out.popups.iter().any(|w| w.id == p.spec.id);
                        if !keep {
                            XDestroyWindow(d, p.win);
                        }
                        keep
                    });
                    for want in &out.popups {
                        match ps.iter_mut().find(|p| p.spec.id == want.id) {
                            Some(p) => {
                                if (p.spec.w, p.spec.h) != (want.w, want.h) {
                                    (xlib().XResizeWindow)(d, p.win, want.w.max(1) as c_uint, want.h.max(1) as c_uint);
                                }
                                if p.spec.raise != want.raise {
                                    (xlib().XRaiseWindow)(d, p.win);
                                }
                                p.spec = want.clone();
                            }
                            None => {
                                // Placed from the main window's corner on the screen.
                                let (mut rx, mut ry, mut child) = (0, 0, 0 as Window);
                                (xlib().XTranslateCoordinates)(d, win, root, want.x, want.y, &mut rx, &mut ry, &mut child);
                                let pw = XCreateSimpleWindow(d, root, rx, ry, want.w.max(1) as c_uint, want.h.max(1) as c_uint, 0, 0, 0);
                                if pw == 0 {
                                    continue;
                                }
                                XSelectInput(d, pw, EVENT_MASK);
                                let t = CString::new(want.title.as_str()).unwrap_or_default();
                                XStoreName(d, pw, t.as_ptr());
                                let mut del = wm_delete;
                                XSetWMProtocols(d, pw, &mut del, 1);
                                if want.on_top {
                                    // _NET_WM_STATE_ABOVE, set before it is shown.
                                    const XA_ATOM: Atom = 4;
                                    let state = XInternAtom(d, c"_NET_WM_STATE".as_ptr(), 0);
                                    let above: Atom = XInternAtom(d, c"_NET_WM_STATE_ABOVE".as_ptr(), 0);
                                    XChangeProperty(d, pw, state, XA_ATOM, 32, 0, &above as *const Atom as *const u8, 1);
                                }
                                XMapWindow(d, pw);
                                ps.push(XPopup { spec: want.clone(), win: pw, canvas: Canvas::new(want.w.max(1), want.h.max(1)), cursor: Cursor::Arrow });
                            }
                        }
                    }
                    for p in ps.iter_mut() {
                        let (pw, ph) = (p.spec.w.max(1), p.spec.h.max(1));
                        if p.canvas.width() != pw || p.canvas.height() != ph {
                            p.canvas.resize(pw, ph);
                        }
                        let cur = app.popup_frame(p.spec.id, &mut p.canvas);
                        need_redraw |= app.popup_resized(p.spec.id);
                        let img = XCreateImage(d, visual, depth as c_uint, 2, 0, p.canvas.pixels_mut().as_mut_ptr() as *mut c_char, p.canvas.width() as c_uint, p.canvas.height() as c_uint, 32, p.canvas.width() * 4);
                        if !img.is_null() {
                            XPutImage(d, p.win, gc, img, 0, 0, 0, 0, p.canvas.width() as c_uint, p.canvas.height() as c_uint);
                            XFree(img);
                        }
                        if cur != p.cursor {
                            p.cursor = cur;
                            let i = match cur {
                                Cursor::Arrow => 0,
                                Cursor::ResizeH => 1,
                                Cursor::ResizeV => 2,
                                Cursor::Move => 3,
                                Cursor::Hand => 4,
                                Cursor::Hidden => 5,
                                Cursor::Tool(_) => 6,
                            };
                            XDefineCursor(d, p.win, cursors[i]);
                        }
                    }
                }
                // The small first window (the window manager places it), and back.
                match out.window {
                    Some(super::WindowCmd::Compact(Some((cw, ch)))) => {
                        if compact_before.is_none() {
                            compact_before = Some((w, h));
                        }
                        (xlib().XResizeWindow)(d, win, cw.max(1) as c_uint, ch.max(1) as c_uint);
                    }
                    Some(super::WindowCmd::Compact(None)) => {
                        if let Some((bw, bh)) = compact_before.take() {
                            (xlib().XResizeWindow)(d, win, bw.max(1) as c_uint, bh.max(1) as c_uint);
                        }
                    }
                    _ => {}
                }
                if let Some(super::WindowCmd::Attention) = out.window {
                    // EWMH: _NET_WM_STATE_DEMANDS_ATTENTION (the window manager marks the window).
                    let state = XInternAtom(d, c"_NET_WM_STATE".as_ptr(), 0);
                    let att = XInternAtom(d, c"_NET_WM_STATE_DEMANDS_ATTENTION".as_ptr(), 0);
                    let mut ev: XEvent = std::mem::zeroed();
                    ev.client = XClientMessageEvent { type_: ClientMessage, serial: 0, send_event: 1, display: d, window: win, message_type: state, format: 32, data: [1, att as c_long, 0, 1, 0] };
                    XSendEvent(d, XRootWindow(d, screen), 0, 0x0018_0000, &mut ev);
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
                // Text copied this frame: the clipboard is ours to give.
                if let Some(t) = super::take_copy() {
                    *clip_out.borrow_mut() = Some(t);
                    (xlib().XSetSelectionOwner)(d, clipboard, win, 0);
                }
                XFlush(d);
                animating = out.animate;
                wake = out.wake_ms.map(|ms| std::time::Instant::now() + std::time::Duration::from_millis(ms as u64));
                if out.quit {
                    break;
                }
                if animating {
                    let mut pfd = PollFd { fd, events: 1 /* POLLIN */, revents: 0 };
                    // 14 ms from redraw to redraw, however long the drawing took.
                    let now = std::time::Instant::now();
                    let gap = std::time::Duration::from_millis(14);
                    redraw_at = (redraw_at + gap).clamp(now, now + gap);
                    poll(&mut pfd, 1, (redraw_at - now).as_secs_f64().mul_add(1000.0, 0.5) as c_int);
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

#[cfg(test)]
mod tests {
    #[test]
    fn dropped_uri_lists_become_paths() {
        let p = super::uri_list_paths("# comment\r\nfile:///home/me/My%20Clips/a.mp4\r\nfile://host/tmp/b%C3%A9.mkv\r\nhttp://example.com/x\r\n");
        let s: Vec<String> = p.iter().map(|x| x.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(s, vec!["/home/me/My Clips/a.mp4", "/tmp/bé.mkv"]);
    }
}
