// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! VA-API (Linux): the graphics card's video decoders. The render node
//! (/dev/dri/renderD128 ...) is opened through libva and libva-drm, loaded at
//! run time: nothing is linked, and a PC without them, or without a graphics
//! card, simply has none and Tiephoid's own decoders do the work.
//!
//! This file is the interface itself: the cards found, a decoding session on
//! one (its pictures live on the card), and reading a picture back. What to
//! hand the card for each picture is in `vadec`.
//!
//! Written from the VA-API headers' published interface (va.h, va_drm.h).

use crate::media::av1_decode::Frame;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::os::unix::io::AsRawFd;
use std::sync::OnceLock;

type VaDisplay = *mut c_void;
type Status = c_int;

#[link(name = "dl")]
extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
}

pub const H264_CONSTRAINED_BASELINE: i32 = 13;
pub const H264_MAIN: i32 = 6;
pub const H264_HIGH: i32 = 7;
pub const HEVC_MAIN: i32 = 17;
pub const HEVC_MAIN10: i32 = 18;
pub const VP9_PROFILE0: i32 = 19;
pub const VP9_PROFILE2: i32 = 21;
pub const AV1_PROFILE0: i32 = 32;

/// VAProfile values (va.h) of the formats Tiephoid reads, with the name shown.
const PROFILES: [(i32, &str); 8] = [
    (H264_CONSTRAINED_BASELINE, "H.264 decoder"),
    (H264_MAIN, "H.264 decoder"),
    (H264_HIGH, "H.264 decoder"),
    (HEVC_MAIN, "HEVC decoder"),
    (HEVC_MAIN10, "HEVC decoder"),
    (VP9_PROFILE0, "VP9 decoder"),
    (VP9_PROFILE2, "VP9 decoder"), // (10-bit)
    (AV1_PROFILE0, "AV1 decoder"), // (8 and 10-bit)
];
/// VAEntrypointVLD: full decoding (bitstream in, pictures out).
const ENTRYPOINT_VLD: i32 = 1;
const RT_FORMAT_YUV420: u32 = 1;
const RT_FORMAT_YUV420_10: u32 = 0x100;
const FOURCC_NV12: u32 = 0x3231_564E;
/// NV12's layout with 16 bits a sample, the 10 used at the top.
const FOURCC_P010: u32 = 0x3031_3050;
const INVALID_ID: u32 = u32::MAX;

/// VABufferType: what a buffer handed to the card holds.
pub const PICTURE_PARAMS: i32 = 0;
pub const IQ_MATRIX: i32 = 1;
const SLICE_PARAMS: i32 = 4;
const SLICE_DATA: i32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ImageFormat {
    fourcc: u32,
    byte_order: u32,
    bits_per_pixel: u32,
    depth: u32,
    masks: [u32; 4],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Image {
    id: u32,
    format: ImageFormat,
    buf: u32,
    width: u16,
    height: u16,
    data_size: u32,
    num_planes: u32,
    pitches: [u32; 3],
    offsets: [u32; 3],
    num_palette_entries: i32,
    entry_bytes: i32,
    component_order: [i8; 4],
    reserved: [u32; 4],
}

#[repr(C)]
struct ConfigAttrib {
    kind: i32,
    value: u32,
}

// The sizes a C compiler gives for va.h's own structures.
const _: () = assert!(std::mem::size_of::<ImageFormat>() == 48 && std::mem::size_of::<Image>() == 120 && std::mem::size_of::<ConfigAttrib>() == 8);

/// libva's functions, found at run time.
macro_rules! functions {
    ($($field:ident $name:literal ($($t:ty),*) -> $r:ty;)*) => {
        struct Lib { $($field: unsafe extern "C" fn($($t),*) -> $r,)* }
        impl Lib {
            /// None if a function is missing (a libva older than 2.0).
            // SAFETY: `va` is a loaded libva; each name's type is the one va.h declares.
            unsafe fn load(va: *mut c_void) -> Option<Lib> {
                $(let $field = dlsym(va, $name.as_ptr()); if $field.is_null() { return None; })*
                Some(Lib { $($field: std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($t),*) -> $r>($field),)* })
            }
        }
    };
}

functions! {
    init c"vaInitialize" (VaDisplay, *mut c_int, *mut c_int) -> Status;
    quiet c"vaSetInfoCallback" (VaDisplay, *const c_void, *mut c_void) -> *const c_void;
    quiet_errors c"vaSetErrorCallback" (VaDisplay, *const c_void, *mut c_void) -> *const c_void;
    terminate c"vaTerminate" (VaDisplay) -> Status;
    vendor c"vaQueryVendorString" (VaDisplay) -> *const c_char;
    error_text c"vaErrorStr" (Status) -> *const c_char;
    max_profiles c"vaMaxNumProfiles" (VaDisplay) -> c_int;
    query_profiles c"vaQueryConfigProfiles" (VaDisplay, *mut i32, *mut c_int) -> Status;
    max_entry c"vaMaxNumEntrypoints" (VaDisplay) -> c_int;
    query_entry c"vaQueryConfigEntrypoints" (VaDisplay, i32, *mut i32, *mut c_int) -> Status;
    create_config c"vaCreateConfig" (VaDisplay, i32, i32, *mut ConfigAttrib, c_int, *mut u32) -> Status;
    destroy_config c"vaDestroyConfig" (VaDisplay, u32) -> Status;
    create_surfaces c"vaCreateSurfaces" (VaDisplay, c_uint, c_uint, c_uint, *mut u32, c_uint, *mut c_void, c_uint) -> Status;
    destroy_surfaces c"vaDestroySurfaces" (VaDisplay, *mut u32, c_int) -> Status;
    create_context c"vaCreateContext" (VaDisplay, u32, c_int, c_int, c_int, *mut u32, c_int, *mut u32) -> Status;
    destroy_context c"vaDestroyContext" (VaDisplay, u32) -> Status;
    create_buffer c"vaCreateBuffer" (VaDisplay, u32, i32, c_uint, c_uint, *mut c_void, *mut u32) -> Status;
    destroy_buffer c"vaDestroyBuffer" (VaDisplay, u32) -> Status;
    begin c"vaBeginPicture" (VaDisplay, u32, u32) -> Status;
    render c"vaRenderPicture" (VaDisplay, u32, *mut u32, c_int) -> Status;
    end c"vaEndPicture" (VaDisplay, u32) -> Status;
    sync c"vaSyncSurface" (VaDisplay, u32) -> Status;
    max_formats c"vaMaxNumImageFormats" (VaDisplay) -> c_int;
    query_formats c"vaQueryImageFormats" (VaDisplay, *mut ImageFormat, *mut c_int) -> Status;
    create_image c"vaCreateImage" (VaDisplay, *mut ImageFormat, c_int, c_int, *mut Image) -> Status;
    get_image c"vaGetImage" (VaDisplay, u32, c_int, c_int, c_uint, c_uint, u32) -> Status;
    derive_image c"vaDeriveImage" (VaDisplay, u32, *mut Image) -> Status;
    destroy_image c"vaDestroyImage" (VaDisplay, u32) -> Status;
    map c"vaMapBuffer" (VaDisplay, u32, *mut *mut c_void) -> Status;
    unmap c"vaUnmapBuffer" (VaDisplay, u32) -> Status;
}

/// A graphics card with video decoders, open for as long as Tiephoid runs.
pub struct Card {
    lib: Lib,
    dpy: VaDisplay,
    name: String,
    /// The profiles it decodes.
    profiles: Vec<i32>,
    _node: std::fs::File,
}

// SAFETY: libva allows calls on one display from several threads; the rest is
// written once, before the card is shared.
unsafe impl Send for Card {}
// SAFETY: as above.
unsafe impl Sync for Card {}

impl Card {
    fn open(node: &str) -> Option<Card> {
        let file = std::fs::OpenOptions::new().read(true).write(true).open(node).ok()?;
        // SAFETY: libva's documented calls on a display made from an open
        // render node; every pointer passed is a live local of the size given.
        unsafe {
            let (va, drm) = (dlopen(c"libva.so.2".as_ptr(), 2 /* RTLD_NOW */), dlopen(c"libva-drm.so.2".as_ptr(), 2));
            if va.is_null() || drm.is_null() {
                return None;
            }
            let get_display = dlsym(drm, c"vaGetDisplayDRM".as_ptr());
            if get_display.is_null() {
                return None;
            }
            let get_display: unsafe extern "C" fn(c_int) -> VaDisplay = std::mem::transmute(get_display);
            let lib = Lib::load(va)?;
            let dpy = get_display(file.as_raw_fd());
            if dpy.is_null() {
                return None;
            }
            // (libva writes what it tries to the terminal otherwise.)
            if std::env::var_os("TIEPHOID_VA_TRACE").is_none() {
                (lib.quiet)(dpy, std::ptr::null(), std::ptr::null_mut());
                (lib.quiet_errors)(dpy, std::ptr::null(), std::ptr::null_mut());
            }
            let (mut major, mut minor) = (0, 0);
            if (lib.init)(dpy, &mut major, &mut minor) != 0 {
                (lib.terminate)(dpy);
                return None;
            }
            let v = (lib.vendor)(dpy);
            let name = if v.is_null() { "VA-API".to_string() } else { format!("VA-API: {}", CStr::from_ptr(v).to_string_lossy()) };
            let mut listed = vec![0i32; (lib.max_profiles)(dpy).clamp(0, 256) as usize];
            let mut n = 0;
            if listed.is_empty() || (lib.query_profiles)(dpy, listed.as_mut_ptr(), &mut n) != 0 {
                (lib.terminate)(dpy);
                return None;
            }
            listed.truncate(n.max(0) as usize);
            let mut entries = vec![0i32; (lib.max_entry)(dpy).clamp(1, 64) as usize];
            let mut decodes = |p: i32| {
                let mut n = 0;
                listed.contains(&p) && (lib.query_entry)(dpy, p, entries.as_mut_ptr(), &mut n) == 0 && entries.iter().take(n.max(0) as usize).any(|e| *e == ENTRYPOINT_VLD)
            };
            let profiles: Vec<i32> = PROFILES.iter().map(|(p, _)| *p).filter(|p| decodes(*p)).collect();
            if profiles.is_empty() {
                (lib.terminate)(dpy);
                return None;
            }
            Some(Card { lib, dpy, name, profiles, _node: file })
        }
    }

    fn check(&self, s: Status, what: &str) -> Result<(), String> {
        if s == 0 {
            return Ok(());
        }
        // SAFETY: vaErrorStr gives a constant string for any status.
        let why = unsafe {
            let t = (self.lib.error_text)(s);
            if t.is_null() { String::new() } else { CStr::from_ptr(t).to_string_lossy().into_owned() }
        };
        Err(format!("the graphics card's decoder: {what}: {why} ({s})"))
    }
}

/// Every graphics card that decodes video, found once.
fn cards() -> &'static [Card] {
    static CARDS: OnceLock<Vec<Card>> = OnceLock::new();
    CARDS.get_or_init(|| (128..136).filter_map(|n| Card::open(&format!("/dev/dri/renderD{n}"))).collect())
}

/// The cards' decoders: (what, "VA-API: <driver>"), one per format; empty
/// where there is no libva, no render node or no decoder.
pub fn decoders() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for c in cards() {
        for (p, what) in PROFILES {
            if c.profiles.contains(&p) && !out.iter().any(|(w, _)| w == what) {
                out.push((what.to_string(), c.name.clone()));
            }
        }
    }
    out
}

/// A slice for the card: its parameters and its data (AV1: a frame's tiles,
/// `count` equal structures of parameters one after the other).
pub struct SliceBuffers<'a> {
    pub params: &'a [u8],
    pub count: usize,
    pub data: &'a [u8],
}

/// The bytes of a parameter structure, as libva copies them.
///
/// Only for `repr(C)` structures of plain numbers made with `zeroed`-like
/// defaults: padding is part of what is copied.
pub fn bytes_of<T: Copy>(v: &T) -> &[u8] {
    // SAFETY: `v` is live for the borrow; the structures here start as all
    // zero bytes (`std::mem::zeroed`), so their padding is initialised.
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}

/// Decoding one stream on a card. Pictures stay on it until read back.
pub struct Session {
    card: &'static Card,
    config: u32,
    context: u32,
    surfaces: Vec<u32>,
    /// The size decoded (whole blocks).
    size: (usize, usize),
    ten_bit: bool,
    /// Where pictures are copied to be read, made at the first one.
    image: Option<Image>,
    /// Copying failed on this driver: its pictures are read where they are.
    derive: bool,
    /// Seconds spent handing pictures over, waiting, copying and converting,
    /// and how many were read (TIEPHOID_VA_TRACE prints them).
    spent: std::cell::Cell<[f64; 5]>,
}

impl Session {
    /// The first card that decodes one of `profiles` (in order of preference).
    pub fn new(profiles: &[i32], width: usize, height: usize, ten_bit: bool, pictures: usize) -> Result<Session, String> {
        let (card, profile) = profiles
            .iter()
            .find_map(|p| cards().iter().find(|c| c.profiles.contains(p)).map(|c| (c, *p)))
            .ok_or("no graphics card decodes this format")?;
        let mut s = Session { card, config: INVALID_ID, context: INVALID_ID, surfaces: Vec::new(), size: (width, height), ten_bit, image: None, derive: false, spent: Default::default() };
        let l = &card.lib;
        let format = if ten_bit { RT_FORMAT_YUV420_10 } else { RT_FORMAT_YUV420 };
        let mut attrib = ConfigAttrib { kind: 0 /* VAConfigAttribRTFormat */, value: format };
        let mut surfaces = vec![INVALID_ID; pictures];
        // SAFETY: every pointer is a live local of the size given; what is made
        // is kept in `s` and destroyed on drop (also when a later step fails).
        unsafe {
            card.check((l.create_config)(card.dpy, profile, ENTRYPOINT_VLD, &mut attrib, 1, &mut s.config), "opening it")?;
            card.check((l.create_surfaces)(card.dpy, format, width as c_uint, height as c_uint, surfaces.as_mut_ptr(), pictures as c_uint, std::ptr::null_mut(), 0), "making its pictures")?;
            s.surfaces = surfaces;
            let r = (l.create_context)(card.dpy, s.config, width as c_int, height as c_int, 1 /* VA_PROGRESSIVE */, s.surfaces.as_mut_ptr(), pictures as c_int, &mut s.context);
            card.check(r, "starting it")?;
        }
        Ok(s)
    }

    fn took(&self, what: usize, since: std::time::Instant) {
        let mut s = self.spent.get();
        s[what] += since.elapsed().as_secs_f64();
        self.spent.set(s);
    }

    pub fn pictures(&self) -> usize {
        self.surfaces.len()
    }

    /// The card's name for picture `i`.
    pub fn surface(&self, i: usize) -> u32 {
        self.surfaces[i]
    }

    /// Hand one picture to the card, to be decoded into picture `target`. It
    /// works on it while the caller goes on.
    pub fn decode(&self, target: usize, params: &[(i32, &[u8])], slices: &[SliceBuffers]) -> Result<(), String> {
        let t0 = std::time::Instant::now();
        let l = &self.card.lib;
        let mut bufs = Vec::with_capacity(params.len() + 2 * slices.len());
        let r = (|| {
            let mut add = |kind: i32, data: &[u8], count: usize| {
                let mut id = INVALID_ID;
                // SAFETY: libva copies `data` (it only reads it) before returning.
                let r = unsafe { (l.create_buffer)(self.card.dpy, self.context, kind, (data.len() / count) as c_uint, count as c_uint, data.as_ptr() as *mut c_void, &mut id) };
                self.card.check(r, "taking a picture's data").map(|_| bufs.push(id))
            };
            for (kind, data) in params {
                add(*kind, data, 1)?;
            }
            for s in slices {
                add(SLICE_PARAMS, s.params, s.count)?;
                add(SLICE_DATA, s.data, 1)?;
            }
            // SAFETY: this session's own context, picture and buffers.
            unsafe {
                self.card.check((l.begin)(self.card.dpy, self.context, self.surfaces[target]), "starting a picture")?;
                let sent = self.card.check((l.render)(self.card.dpy, self.context, bufs.as_mut_ptr(), bufs.len() as c_int), "reading a picture's data");
                // (A picture that was started is always ended.)
                let ended = self.card.check((l.end)(self.card.dpy, self.context), "decoding a picture");
                sent.and(ended)
            }
        })();
        for b in bufs {
            // SAFETY: made above; the card has what it needs of them by now.
            unsafe { (l.destroy_buffer)(self.card.dpy, b) };
        }
        self.took(0, t0);
        r
    }

    /// Wait until the card is done with picture `i`.
    pub fn wait(&self, i: usize) -> Result<(), String> {
        // SAFETY: this session's own picture.
        self.card.check(unsafe { (self.card.lib.sync)(self.card.dpy, self.surfaces[i]) }, "waiting for a picture")
    }

    /// Wait for picture `i` and copy it into memory: `w` x `h` samples from
    /// (`x`, `y`), which are even.
    pub fn read(&mut self, i: usize, x: usize, y: usize, w: usize, h: usize) -> Result<Frame, String> {
        let (card, l, surface) = (self.card, &self.card.lib, self.surfaces[i]);
        let t0 = std::time::Instant::now();
        self.wait(i)?;
        self.took(1, t0);
        if !self.derive {
            let t0 = std::time::Instant::now();
            let image = self.copied(surface);
            self.took(2, t0);
            match image {
                Ok(image) => return self.image_to_frame(&image, x, y, w, h),
                Err(_) => self.derive = true,
            }
        }
        let mut image = Image::default();
        // SAFETY: a live local for the result; destroyed below.
        card.check(unsafe { (l.derive_image)(card.dpy, surface, &mut image) }, "reading a picture")?;
        let f = self.image_to_frame(&image, x, y, w, h);
        // SAFETY: made just above, no longer mapped.
        unsafe { (l.destroy_image)(card.dpy, image.id) };
        f
    }

    /// The layout its pictures are read in.
    fn fourcc(&self) -> u32 {
        if self.ten_bit { FOURCC_P010 } else { FOURCC_NV12 }
    }

    /// The picture copied to memory the processor reads fast.
    fn copied(&mut self, surface: u32) -> Result<Image, String> {
        let (card, l) = (self.card, &self.card.lib);
        let image = match self.image {
            Some(i) => i,
            None => {
                let mut i = Image::default();
                // SAFETY: `formats` has the room libva asks for; the image is
                // kept in `self` and destroyed on drop.
                unsafe {
                    let mut formats = vec![ImageFormat::default(); (l.max_formats)(card.dpy).clamp(1, 512) as usize];
                    let mut n = 0;
                    card.check((l.query_formats)(card.dpy, formats.as_mut_ptr(), &mut n), "listing picture formats")?;
                    let mut format = *formats.iter().take(n.max(0) as usize).find(|f| f.fourcc == self.fourcc()).ok_or("the graphics card doesn't give NV12 / P010 pictures")?;
                    card.check((l.create_image)(card.dpy, &mut format, self.size.0 as c_int, self.size.1 as c_int, &mut i), "making a picture to read")?;
                }
                *self.image.insert(i)
            }
        };
        // SAFETY: the whole picture into an image of the same size.
        card.check(unsafe { (l.get_image)(card.dpy, surface, 0, 0, self.size.0 as c_uint, self.size.1 as c_uint, image.id) }, "reading a picture")?;
        Ok(image)
    }

    fn image_to_frame(&self, image: &Image, x: usize, y: usize, w: usize, h: usize) -> Result<Frame, String> {
        let t0 = std::time::Instant::now();
        let (card, l) = (self.card, &self.card.lib);
        if image.format.fourcc != self.fourcc() || image.num_planes < 2 || image.pitches[0] != image.pitches[1] {
            return Err("the graphics card's picture isn't NV12 / P010".into());
        }
        let pitch = image.pitches[0] as usize;
        let bytes = 1 + self.ten_bit as usize;
        let luma = image.offsets[0] as usize + y * pitch + x * bytes;
        let chroma = image.offsets[1] as usize + y / 2 * pitch + x * bytes;
        let size = image.data_size as usize;
        // The last row of each plane has to be inside the buffer.
        let (rows, crows) = (h.max(1) - 1, h.div_ceil(2).max(1) - 1);
        let row = 2 * w.div_ceil(2) * bytes;
        if x * bytes + row > pitch || luma + rows * pitch + w * bytes > size || chroma + crows * pitch + row > size {
            return Err("the graphics card's picture is smaller than the video".into());
        }
        let mut p = std::ptr::null_mut();
        // SAFETY: the image's own buffer; `p` is a live local.
        card.check(unsafe { (l.map)(card.dpy, image.buf, &mut p) }, "opening a picture")?;
        let f = if p.is_null() {
            Err("the graphics card gave no picture".to_string())
        } else {
            // SAFETY: libva maps `data_size` bytes, readable until unmapped.
            let data = unsafe { std::slice::from_raw_parts(p as *const u8, size) };
            let to_frame = if self.ten_bit { super::hwdec::p010_to_frame } else { super::hwdec::nv12_to_frame };
            Ok(to_frame(&data[luma..], &data[chroma..], pitch, w, h))
        };
        // SAFETY: mapped just above; `data` is no longer used.
        unsafe { (l.unmap)(card.dpy, image.buf) };
        self.took(3, t0);
        let mut s = self.spent.get();
        s[4] += 1.0;
        self.spent.set(s);
        f
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if std::env::var_os("TIEPHOID_VA_TRACE").is_some() {
            let s = self.spent.get();
            let ms = |i: usize| s[i] * 1000.0 / s[4].max(1.0);
            eprintln!("va-api: {:.0} pictures; each: handing over {:.2} ms, waiting {:.2} ms, copying {:.2} ms, converting {:.2} ms", s[4], ms(0), ms(1), ms(2), ms(3));
        }
        let (l, dpy) = (&self.card.lib, self.card.dpy);
        // SAFETY: each was made by this session and is destroyed once.
        unsafe {
            if let Some(i) = &self.image {
                (l.destroy_image)(dpy, i.id);
            }
            if self.context != INVALID_ID {
                (l.destroy_context)(dpy, self.context);
            }
            if !self.surfaces.is_empty() {
                (l.destroy_surfaces)(dpy, self.surfaces.as_mut_ptr(), self.surfaces.len() as c_int);
            }
            if self.config != INVALID_ID {
                (l.destroy_config)(dpy, self.config);
            }
        }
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
