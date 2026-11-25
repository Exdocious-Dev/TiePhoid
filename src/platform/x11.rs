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

#[link(name = "X11")]
extern "C" {
    fn XOpenDisplay(name: *const c_char) -> *mut Display;
    fn XCloseDisplay(d: *mut Display) -> c_int;
    fn XDefaultScreen(d: *mut Display) -> c_int;
    fn XRootWindow(d: *mut Display, screen: c_int) -> Window;
    fn XDefaultVisual(d: *mut Display, screen: c_int) -> *mut Visual;
    fn XDefaultDepth(d: *mut Display, screen: c_int) -> c_int;
    fn XDefaultGC(d: *mut Display, screen: c_int) -> GC;
    fn XBlackPixel(d: *mut Display, screen: c_int) -> c_ulong;
    fn XCreateSimpleWindow(
        d: *mut Display, parent: Window, x: c_int, y: c_int, w: c_uint, h: c_uint,
        border_w: c_uint, border: c_ulong, bg: c_ulong,
    ) -> Window;
    fn XDestroyWindow(d: *mut Display, w: Window) -> c_int;
    fn XSelectInput(d: *mut Display, w: Window, mask: c_long) -> c_int;
    fn XMapWindow(d: *mut Display, w: Window) -> c_int;
    fn XStoreName(d: *mut Display, w: Window, name: *const c_char) -> c_int;
    fn XInternAtom(d: *mut Display, name: *const c_char, only_if_exists: c_int) -> Atom;
    fn XSendEvent(d: *mut Display, w: Window, propagate: c_int, mask: c_long, ev: *mut XEvent) -> c_int;
    fn XSetWMProtocols(d: *mut Display, w: Window, atoms: *mut Atom, n: c_int) -> c_int;
    fn XChangeProperty(
        d: *mut Display, w: Window, property: Atom, ty: Atom, format: c_int, mode: c_int, data: *const u8, n: c_int,
    ) -> c_int;
    fn XSetWMNormalHints(d: *mut Display, w: Window, hints: *mut XSizeHints);
    fn XNextEvent(d: *mut Display, ev: *mut XEvent) -> c_int;
    fn XPending(d: *mut Display) -> c_int;
    fn XConnectionNumber(d: *mut Display) -> c_int;
    fn XCreateImage(
        d: *mut Display, v: *mut Visual, depth: c_uint, format: c_int, offset: c_int,
        data: *mut c_char, w: c_uint, h: c_uint, pad: c_int, bpl: c_int,
    ) -> *mut XImage;
    fn XPutImage(
        d: *mut Display, dr: Window, gc: GC, img: *mut XImage, sx: c_int, sy: c_int,
        dx: c_int, dy: c_int, w: c_uint, h: c_uint,
    ) -> c_int;
    fn XFree(p: *mut c_void) -> c_int;
    fn XFlush(d: *mut Display) -> c_int;
    fn XCreateFontCursor(d: *mut Display, shape: c_uint) -> XCursor;
    fn XCreateBitmapFromData(d: *mut Display, dr: Window, data: *const c_char, w: c_uint, h: c_uint) -> c_ulong;
    fn XCreatePixmapCursor(d: *mut Display, source: c_ulong, mask: c_ulong, fg: *mut XColor, bg: *mut XColor, x: c_uint, y: c_uint) -> XCursor;
    fn XDefineCursor(d: *mut Display, w: Window, c: XCursor) -> c_int;
    fn XLookupKeysym(ev: *mut XButtonEvent, index: c_int) -> c_ulong;
    fn XLookupString(ev: *mut XButtonEvent, buf: *mut c_char, len: c_int, ks: *mut c_ulong, status: *mut c_void) -> c_int;
    fn XGetDefault(d: *mut Display, program: *const c_char, option: *const c_char) -> *mut c_char;
}

extern "C" {
    fn poll(fds: *mut PollFd, n: c_ulong, timeout: c_int) -> c_int;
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
    unsafe {
        let d = XOpenDisplay(null());
        if d.is_null() {
            eprintln!("Tiephoid: cannot open X display (is DISPLAY set?)");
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

        while !quit {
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

            // Idle: block until the next event arrives (or a wake-up is due).
            if let Some(t) = wake {
                let ms = t.saturating_duration_since(std::time::Instant::now()).as_millis() as i32;
                let mut pfd = PollFd { fd, events: 1 /* POLLIN */, revents: 0 };
                if XPending(d) == 0 && poll(&mut pfd, 1, ms) == 0 {
                    wake = None;
                    need_redraw = true;
                    continue;
                }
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
