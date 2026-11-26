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
pub mod install;
#[cfg(windows)]
mod mfcom;
#[cfg(windows)]
mod mfstream;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::run;

#[cfg(all(unix, not(target_os = "macos")))]
mod x11;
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
    /// Files dropped from the OS file manager at window position (x, y).
    FilesDropped { paths: Vec<std::path::PathBuf>, x: i32, y: i32 },
    MouseMove { x: i32, y: i32 },
    MouseDown { button: MouseButton, x: i32, y: i32, mods: Mods },
    MouseUp { button: MouseButton, x: i32, y: i32 },
    /// Vertical: positive = away from the user (scroll up).
    /// Horizontal: positive = scroll right.
    Wheel { delta: f32, horizontal: bool, mods: Mods },
    KeyDown { key: Key, mods: Mods },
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
    cfg!(windows) && std::env::var_os("TIEPHOID_INLINE_POPUPS").is_none()
}

/// Window actions the app's own title bar asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCmd {
    Minimize,
    ToggleMaximize,
    Close,
    /// Fill the whole screen (no taskbar) or go back.
    Fullscreen(bool),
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
}

/// The user's standard folders, for quick access in file browsers:
/// (label, path) for Home, Desktop, Documents, Downloads, Music, Pictures,
/// Videos - the ones that exist. Windows asks the shell (so folders moved to
/// OneDrive or another drive are found); Linux reads the XDG user dirs.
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
/// Foundation's hardware transforms (Intel, AMD, NVIDIA); elsewhere none yet.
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
    #[cfg(not(windows))]
    Vec::new()
}

static HW_ENCODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Exports use the hardware encoder (else Windows' software H.264 encoder).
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
