// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! VA-API (Linux): the graphics card's video decoders, the first stage. The
//! render node (/dev/dri/renderD128 ...) is opened through libva and
//! libva-drm, loaded at run time (nothing is linked: a PC without them, or
//! without a graphics card, simply has none), and what the card decodes is
//! listed (Preferences shows it, as on Windows).
//!
//! Decoding itself through VA-API (handing the card each picture's parameter
//! and slice buffers) is the next stage: it needs a Linux PC with a card to
//! check against, so Tiephoid's own decoders do all decoding on Linux for now.
//!
//! Written from the VA-API headers' published interface (va.h, va_drm.h).

use std::ffi::{c_char, c_int, c_void, CStr};
use std::os::unix::io::AsRawFd;

type VaDisplay = *mut c_void;

#[link(name = "dl")]
extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// VAProfile values (va.h) Tiephoid can use, with the name shown.
const PROFILES: [(i32, &str); 8] = [
    (13, "H.264 decoder"), // VAProfileH264ConstrainedBaseline
    (6, "H.264 decoder"),  // VAProfileH264Main
    (7, "H.264 decoder"),  // VAProfileH264High
    (17, "HEVC decoder"),  // VAProfileHEVCMain
    (18, "HEVC decoder"),  // VAProfileHEVCMain10 (10-bit)
    (19, "VP9 decoder"),   // VAProfileVP9Profile0
    (21, "VP9 decoder"),   // VAProfileVP9Profile2 (10-bit)
    (32, "AV1 decoder"),   // VAProfileAV1Profile0
];
/// VAEntrypointVLD: full decoding (bitstream in, pictures out).
const ENTRYPOINT_VLD: i32 = 1;

/// The card's decoders: (what, "VA-API: <driver>"), one per format; empty
/// where there is no libva, no render node or no decoder.
pub fn decoders() -> Vec<(String, String)> {
    // SAFETY: libva's documented calls on a display made from an open render
    // node; every pointer passed is a live local buffer of the size given.
    unsafe {
        let open = |n: &CStr| {
            let h = dlopen(n.as_ptr(), 2 /* RTLD_NOW */);
            (!h.is_null()).then_some(h)
        };
        let (Some(va), Some(drm)) = (open(c"libva.so.2"), open(c"libva-drm.so.2")) else { return Vec::new() };
        let sym = |h: *mut c_void, n: &CStr| {
            let p = dlsym(h, n.as_ptr());
            (!p.is_null()).then_some(p)
        };
        let (Some(get_display), Some(init), Some(max_profiles), Some(query_profiles), Some(max_entry), Some(query_entry), Some(vendor), Some(term)) = (
            sym(drm, c"vaGetDisplayDRM"),
            sym(va, c"vaInitialize"),
            sym(va, c"vaMaxNumProfiles"),
            sym(va, c"vaQueryConfigProfiles"),
            sym(va, c"vaMaxNumEntrypoints"),
            sym(va, c"vaQueryConfigEntrypoints"),
            sym(va, c"vaQueryVendorString"),
            sym(va, c"vaTerminate"),
        ) else {
            return Vec::new();
        };
        let get_display: unsafe extern "C" fn(c_int) -> VaDisplay = std::mem::transmute(get_display);
        let init: unsafe extern "C" fn(VaDisplay, *mut c_int, *mut c_int) -> c_int = std::mem::transmute(init);
        let max_profiles: unsafe extern "C" fn(VaDisplay) -> c_int = std::mem::transmute(max_profiles);
        let query_profiles: unsafe extern "C" fn(VaDisplay, *mut i32, *mut c_int) -> c_int = std::mem::transmute(query_profiles);
        let max_entry: unsafe extern "C" fn(VaDisplay) -> c_int = std::mem::transmute(max_entry);
        let query_entry: unsafe extern "C" fn(VaDisplay, i32, *mut i32, *mut c_int) -> c_int = std::mem::transmute(query_entry);
        let vendor: unsafe extern "C" fn(VaDisplay) -> *const c_char = std::mem::transmute(vendor);
        let term: unsafe extern "C" fn(VaDisplay) -> c_int = std::mem::transmute(term);
        // The first render node that opens and initialises.
        for n in 128..136 {
            let Ok(f) = std::fs::OpenOptions::new().read(true).write(true).open(format!("/dev/dri/renderD{n}")) else { continue };
            let dpy = get_display(f.as_raw_fd());
            if dpy.is_null() {
                continue;
            }
            let (mut major, mut minor) = (0, 0);
            if init(dpy, &mut major, &mut minor) != 0 {
                continue;
            }
            let name = {
                let v = vendor(dpy);
                if v.is_null() { "VA-API".to_string() } else { format!("VA-API: {}", CStr::from_ptr(v).to_string_lossy()) }
            };
            let mut profiles = vec![0i32; max_profiles(dpy).clamp(0, 256) as usize];
            let mut np = 0;
            let mut out: Vec<(String, String)> = Vec::new();
            if !profiles.is_empty() && query_profiles(dpy, profiles.as_mut_ptr(), &mut np) == 0 {
                profiles.truncate(np.clamp(0, profiles.len() as c_int) as usize);
                let mut entries = vec![0i32; max_entry(dpy).clamp(1, 64) as usize];
                for (p, what) in PROFILES {
                    if !profiles.contains(&p) || out.iter().any(|(w, _)| w == what) {
                        continue;
                    }
                    let mut ne = 0;
                    if query_entry(dpy, p, entries.as_mut_ptr(), &mut ne) == 0 && entries[..ne.clamp(0, entries.len() as c_int) as usize].contains(&ENTRYPOINT_VLD) {
                        out.push((what.to_string(), name.clone()));
                    }
                }
            }
            term(dpy);
            drop(f);
            return out;
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    /// Without a graphics card (or libva) it finds nothing, quietly; with one,
    /// each decoder is listed once.
    #[test]
    fn probing_never_fails() {
        let v = super::decoders();
        let mut names: Vec<&str> = v.iter().map(|(w, _)| w.as_str()).collect();
        names.dedup();
        assert_eq!(names.len(), v.len());
    }
}
