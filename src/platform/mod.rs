// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Platform abstraction layer.
//!
//! Each OS backend owns the native window and a [`Canvas`] framebuffer and
//! drives an [`App`]. The app never calls back into the platform directly;
//! instead it returns a [`FrameOutput`] describing what it wants (cursor,
//! quit, ...). This keeps the backends free of re-entrancy problems.


use crate::gfx::Canvas;

pub mod audio_out;
pub mod gl;
pub mod glcompute;
pub mod hwaudio;
pub mod hwdec;
pub mod hwenc;
pub mod https;
pub mod install;
pub mod secrets;
#[cfg(windows)]
pub mod dxgl;
#[cfg(windows)]
mod mfcom;
#[cfg(windows)]
mod mfstream;

#[cfg(windows)]
pub(crate) mod win32;
#[cfg(windows)]
pub use win32::run;

#[cfg(all(unix, not(target_os = "macos")))]
mod x11;
#[cfg(target_os = "linux")]
mod vaapi;
#[cfg(target_os = "linux")]
mod vaenc;
#[cfg(target_os = "linux")]
pub(crate) mod vadec;
#[cfg(all(unix, not(target_os = "macos")))]
pub use x11::run;

/// A message where the user sees it even without a terminal (started from a
/// file manager): the desktop's own dialog tools if there are any (zenity,
/// kdialog, notify-send; used only to report a problem), else stderr.
#[cfg(not(windows))]
pub fn tell_user(msg: &str, error: bool) {
    use std::process::{Command, Stdio};
    let quiet = |c: &mut Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let kind = if error { "--error" } else { "--info" };
    let shown = quiet(Command::new("zenity").args([kind, "--title=Tiephoid", "--text", msg]))
        || quiet(Command::new("kdialog").args(["--title", "Tiephoid", if error { "--error" } else { "--msgbox" }, msg]))
        || quiet(Command::new("notify-send").args(["Tiephoid", msg]));
    if !shown {
        eprintln!("Tiephoid: {msg}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    pub fn index(self) -> usize {
        match self {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Escape,
    Enter,
    Space,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Plus,
    Minus,
    Char(char),
    F(u8),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Debug)]
pub enum Event {
    /// Files dropped from the OS file manager (anywhere on the window).
    FilesDropped { paths: Vec<std::path::PathBuf> },
    MouseMove { x: i32, y: i32 },
    MouseDown { button: MouseButton, x: i32, y: i32, mods: Mods },
    MouseUp { button: MouseButton, x: i32, y: i32 },
    /// Vertical: positive = away from the user (scroll up).
    /// Horizontal: positive = scroll right.
    Wheel { delta: f32, horizontal: bool, mods: Mods },
    KeyDown { key: Key, mods: Mods },
    /// A key still held: the keyboard sends it again and again (text boxes and
    /// stepping use it; a command happens once a press).
    KeyRepeat { key: Key, mods: Mods },
    /// A key let go (the "common key" held like Shift needs it).
    KeyUp { key: Key },
    /// A typed character (keyboard layout and Shift applied), for text fields.
    Text(char),
    /// The window changed size (the next frame has the new size).
    Resize,
    MouseLeave,
    FocusLost,
    CloseRequested,
    /// The system is ending the session (logout / shutdown; SIGTERM on Linux):
    /// keep what's unsaved and quit without asking.
    SessionEnding,
    /// The window was maximized (true) or restored (false).
    Maximized(bool),
    /// Shift / Ctrl / Alt changed (pressed or released).
    Mods(Mods),
    /// Ctrl+V: the text on the system clipboard (sent after its key), for the
    /// text box with the caret.
    Paste(String),
}

/// A popup window: its own OS window, anywhere on screen. It can go behind the
/// main window (Alt+Tab or opening it again brings it back), unless `on_top`.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupSpec {
    pub id: u64,
    pub title: String,
    /// Where it first appears, in main-window pixels (it then stays where the user puts it).
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    /// The part (popup pixels) that drags the window: x, y, w, h.
    pub drag: (i32, i32, i32, i32),
    /// Stays in front of every other window (pinned on top).
    pub on_top: bool,
    /// Changes when the app wants it brought to the front (opened again).
    pub raise: u32,
}

/// Can the platform show popups as their own windows (else they are drawn
/// inside the main window)?
pub fn popup_windows() -> bool {
    (cfg!(windows) || cfg!(all(unix, not(target_os = "macos")))) && std::env::var_os("TIEPHOID_INLINE_POPUPS").is_none()
}

/// Window actions the app's own title bar asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCmd {
    Minimize,
    ToggleMaximize,
    Close,
    /// Fill the whole screen (no taskbar) or go back.
    Fullscreen(bool),
    /// A small window of this size (pixels), centred on the screen (the
    /// window Tiephoid starts with); None: back to how it was.
    Compact(Option<(i32, i32)>),
    /// Something finished: the taskbar button flashes until the window is used
    /// (Windows), the window asks for attention (Linux).
    Attention,
}

/// What a point of the window is, for the OS (dragging / snapping the window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitArea {
    Client,
    /// The title bar: drag moves the window, double-click maximizes.
    Caption,
}

/// Does the app draw its own title bar (with minimize / maximize / close)?
/// Windows: yes (the OS frame is kept for snapping and resizing). Linux: the
/// window manager's frame stays.
pub fn custom_title_bar() -> bool {
    cfg!(windows)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Arrow,
    ResizeH,
    ResizeV,
    Move,
    Hand,
    /// No pointer (the full-screen player while the mouse rests).
    Hidden,
    /// The arrow with the chosen tool's badge (`crate::ui::cursor_art`).
    Tool(u8),
}

/// A video picture to composite under the UI at `rect` (window pixels).
/// The UI canvas leaves those pixels transparent so anything drawn later
/// (text badges, menus, dialogs) still appears on top.
#[derive(Clone)]
pub struct VideoOverlay {
    pub rect: crate::gfx::Rect,
    pub frame: std::sync::Arc<crate::media::video::VideoFrame>,
}

#[derive(Clone, Default)]
pub struct FrameOutput {
    pub cursor: Cursor,
    pub quit: bool,
    /// Request another frame as soon as possible (animation / playback).
    pub animate: bool,
    /// Draw one more frame after this many milliseconds (a blinking caret).
    pub wake_ms: Option<u32>,
    /// The app's popup windows (separate OS windows above the main one) that
    /// should exist now; ones not listed any more are closed.
    pub popups: Vec<PopupSpec>,
    /// Video pictures for the GPU compositor (empty on the CPU path).
    pub video: Vec<VideoOverlay>,
    /// Minimize / maximize / close asked for by the app's title bar.
    pub window: Option<WindowCmd>,
    /// Put the pointer here (window pixels): a drag that goes on past the
    /// screen's edge (the app counts the jump into the drag).
    pub warp: Option<(i32, i32)>,
}

/// The screen the main window is on: where its top-left corner is from the
/// window's (pixels) and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Screen {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

static SCREEN: std::sync::Mutex<Option<Screen>> = std::sync::Mutex::new(None);

/// Text copied (Ctrl+C / Ctrl+X in a text box), waiting for the platform to
/// put it on the system clipboard after the frame.
static COPIED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Puts `text` on the system clipboard (after this frame). Tests never reach
/// the system: the platform's loop, which hands it on, doesn't run there.
pub fn copy_text(text: &str) {
    *COPIED.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.to_string());
}

/// The text copied since the last call (the platform hands it to the system).
pub(crate) fn take_copy() -> Option<String> {
    COPIED.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// The main window's screen, as the platform saw it before this frame (None:
/// not known, e.g. in tests).
pub fn screen() -> Option<Screen> {
    *SCREEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Set by the platform before each frame.
#[allow(dead_code)]
pub(crate) fn set_screen(s: Option<Screen>) {
    *SCREEN.lock().unwrap_or_else(|e| e.into_inner()) = s;
}

pub trait App {
    /// Feed an input event. Return `true` if the window should be redrawn.
    fn on_event(&mut self, event: Event) -> bool;
    /// Run logic and render into `canvas`.
    fn frame(&mut self, canvas: &mut Canvas) -> FrameOutput;
    /// Called once the native window exists, with its DPI scale (1.0 = 96 dpi).
    fn on_dpi(&mut self, _scale: f32) {}
    /// Called once at start-up: `Some(renderer name)` when GPU compositing is
    /// active, `None` when presenting with the CPU.
    fn on_gpu(&mut self, _renderer: Option<String>) {}
    /// Asked once before the window's drawing is set up: false = draw on the CPU.
    fn wants_gpu(&self) -> bool {
        true
    }
    /// Polled after every event; `true` closes the window immediately.
    fn should_quit(&self) -> bool {
        false
    }
    /// Which part of the window (x, y) is (window pixels), for custom title bars.
    fn hit_test(&self, _x: i32, _y: i32) -> HitArea {
        HitArea::Client
    }
    /// Input for popup window `id` (see `FrameOutput::popups`).
    fn popup_event(&mut self, _id: u64, _event: Event) -> bool {
        false
    }
    /// Draw popup window `id` into `canvas` (its size); returns its cursor.
    fn popup_frame(&mut self, _id: u64, _canvas: &mut Canvas) -> Cursor {
        Cursor::Arrow
    }
    /// Drawing popup `id` found its content needs another size (or closed it): the main
    /// window's next frame gives it (asked after each `popup_frame`).
    fn popup_resized(&self, _id: u64) -> bool {
        false
    }
}

/// The user's standard folders, for quick access in file browsers:
/// (label, path) for Home, Desktop, Documents, Downloads, Music, Pictures,
/// Videos - the ones that exist. Windows asks the shell (so folders moved to
/// OneDrive or another drive are found); Linux reads the XDG user dirs.
/// The folder is on another computer (a network share or a mapped network
/// drive; on Linux an NFS / SMB / SSHFS mount).
pub fn is_remote(path: &std::path::Path) -> bool {
    let t = path.to_string_lossy();
    if t.starts_with("\\\\") || t.starts_with("//") {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let Some(std::path::Component::Prefix(p)) = path.components().next() else { return false };
        // Drive root as "X:\" for GetDriveTypeW (prefix + backslash + NUL).
        let mut root: Vec<u16> = p.as_os_str().encode_wide().collect();
        root.push(b'\\' as u16);
        root.push(0);
        // SAFETY: a nul-terminated drive root.
        unsafe { GetDriveTypeW(root.as_ptr()) == 4 } // DRIVE_REMOTE
    }
    #[cfg(unix)]
    {
        let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let Ok(mounts) = std::fs::read_to_string("/proc/self/mounts") else { return false };
        // The mount the folder is in (the longest mount point holding it), and its type.
        let best = mounts
            .lines()
            .filter_map(|l| {
                let mut f = l.split_whitespace();
                let (_, at, ty) = (f.next()?, f.next()?, f.next()?);
                full.starts_with(at).then(|| (at.len(), ty.to_string()))
            })
            .max_by_key(|(n, _)| *n);
        best.is_some_and(|(_, ty)| matches!(ty.as_str(), "nfs" | "nfs4" | "cifs" | "smb3" | "smbfs" | "fuse.sshfs" | "9p" | "afs" | "ceph" | "glusterfs" | "fuse.rclone"))
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

/// Free space (bytes) on the drive holding `path` (a file there, or a
/// folder); None when it can't be told.
pub fn free_space(path: &std::path::Path) -> Option<u64> {
    // The nearest folder that exists (the file itself may not yet).
    let mut dir = if path.is_dir() { path.to_path_buf() } else { path.parent()?.to_path_buf() };
    while !dir.is_dir() {
        dir = dir.parent()?.to_path_buf();
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let w: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut avail = 0u64;
        // SAFETY: a nul-terminated path; the other outputs may be null.
        let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(avail)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        extern "C" {
            fn statvfs(path: *const std::ffi::c_char, buf: *mut u64) -> i32;
        }
        let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // struct statvfs (64-bit Linux): f_bsize, f_frsize, f_blocks, f_bfree, f_bavail, ...;
        // a roomy buffer of u64s holds it.
        let mut b = [0u64; 32];
        // SAFETY: a nul-terminated path and a buffer larger than the struct.
        let r = unsafe { statvfs(c.as_ptr(), b.as_mut_ptr()) };
        (r == 0).then(|| b[4].saturating_mul(if b[1] > 0 { b[1] } else { b[0] }))
    }
    #[cfg(not(any(windows, unix)))]
    {
        None
    }
}

pub fn user_folders() -> Vec<(&'static str, std::path::PathBuf)> {
    let mut out: Vec<(&'static str, std::path::PathBuf)> = Vec::new();
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        #[repr(C)]
        struct Guid(u32, u16, u16, [u8; 8]);
        #[link(name = "shell32")]
        extern "system" {
            fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: *mut std::ffi::c_void, path: *mut *mut u16) -> i32;
        }
        #[link(name = "ole32")]
        extern "system" {
            fn CoTaskMemFree(p: *mut std::ffi::c_void);
        }
        let ids: [(&'static str, Guid); 7] = [
            ("Home", Guid(0x5E6C858F, 0x0E22, 0x4760, [0x9A, 0xFE, 0xEA, 0x33, 0x17, 0xB6, 0x71, 0x73])),
            ("Desktop", Guid(0xB4BFCC3A, 0xDB2C, 0x424C, [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41])),
            ("Documents", Guid(0xFDD39AD0, 0x238F, 0x46AF, [0xAD, 0xB4, 0x6C, 0x85, 0x48, 0x03, 0x69, 0xC7])),
            ("Downloads", Guid(0x374DE290, 0x123F, 0x4565, [0x91, 0x64, 0x39, 0xC4, 0x92, 0x5E, 0x46, 0x7B])),
            ("Music", Guid(0x4BD8D571, 0x6D19, 0x48D3, [0xBE, 0x97, 0x42, 0x22, 0x20, 0x08, 0x0E, 0x43])),
            ("Pictures", Guid(0x33E28130, 0x4E1E, 0x4676, [0x83, 0x5A, 0x98, 0x39, 0x5C, 0x3B, 0xC3, 0xBB])),
            ("Videos", Guid(0x18989B1D, 0x99B5, 0x455B, [0x84, 0x1C, 0xAB, 0x7C, 0x74, 0xE4, 0xDD, 0xFC])),
        ];
        for (label, id) in &ids {
            // SAFETY: pointers and handles used here are valid for this call and owned by this module.
            unsafe {
                let mut p: *mut u16 = std::ptr::null_mut();
                if SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut p) >= 0 && !p.is_null() {
                    let mut n = 0;
                    while *p.add(n) != 0 {
                        n += 1;
                    }
                    let s = std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n));
                    out.push((label, std::path::PathBuf::from(s)));
                }
                if !p.is_null() {
                    CoTaskMemFree(p as *mut std::ffi::c_void);
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
            out.push(("Home", home.clone()));
            // ~/.config/user-dirs.dirs: XDG_DOCUMENTS_DIR="$HOME/Documents"
            let cfg = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".config"));
            let text = std::fs::read_to_string(cfg.join("user-dirs.dirs")).unwrap_or_default();
            let find = |key: &str, default: &str| {
                text.lines()
                    .find_map(|l| l.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
                    .map(|v| v.trim().trim_matches('"').replace("$HOME", &home.to_string_lossy()))
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| home.join(default))
            };
            for (label, key, default) in [
                ("Desktop", "XDG_DESKTOP_DIR", "Desktop"),
                ("Documents", "XDG_DOCUMENTS_DIR", "Documents"),
                ("Downloads", "XDG_DOWNLOAD_DIR", "Downloads"),
                ("Music", "XDG_MUSIC_DIR", "Music"),
                ("Pictures", "XDG_PICTURES_DIR", "Pictures"),
                ("Videos", "XDG_VIDEOS_DIR", "Videos"),
            ] {
                out.push((label, find(key, default)));
            }
        }
    }
    out.retain(|(_, p)| p.is_dir());
    out
}

/// Hardware video codecs the system offers: (what, name). Windows: Media
/// Foundation's hardware transforms (Intel, AMD, NVIDIA); Linux: VA-API.
pub fn hardware_codecs() -> Vec<(String, String)> {
    #[cfg(windows)]
    {
        static LIST: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        LIST.get_or_init(|| {
            let mut v = mfcom::hardware_codecs();
            v.dedup();
            v
        })
        .clone()
    }
    // Linux: the graphics card's VA-API decoders (`vadec` says which formats
    // are decoded through them; Tiephoid's own decoders do the rest), and its
    // encoders while they are being tested (TIEPHOID_VA=1; listed, they would
    // be picked for exports by themselves).
    #[cfg(target_os = "linux")]
    {
        static LIST: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        LIST.get_or_init(|| {
            let mut v = vaapi::decoders();
            if std::env::var_os("TIEPHOID_VA").is_some() {
                v.extend(vaapi::encoders());
            }
            v
        })
        .clone()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    Vec::new()
}

static HW_ENCODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Exports use the hardware encoder (else Tiephoid's own H.264 encoder).
pub fn set_hw_encode(on: bool) {
    HW_ENCODE.store(on, std::sync::atomic::Ordering::Relaxed);
}

pub fn hw_encode_enabled() -> bool {
    HW_ENCODE.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
mod hw_tests {
    #[test]
    fn lists_hardware_codecs() {
        let l = super::hardware_codecs();
        for (what, name) in &l {
            eprintln!("{what}: {name}");
        }
        assert!(l.iter().all(|(w, n)| !w.is_empty() && !n.is_empty()));
    }
}
