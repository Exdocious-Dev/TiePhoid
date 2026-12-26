// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! OpenGL 4.3 compute for number crunching (speech-model training), through
//! the system's OpenGL driver: an off-screen context on a hidden window, no
//! third-party libraries. Windows only for now; elsewhere `Gl::new` fails and
//! callers use their CPU path.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use std::ffi::{c_char, c_void, CString};

pub type GLuint = u32;
type GLenum = u32;
type GLint = i32;
type GLsizei = i32;
type GLsizeiptr = isize;
type GLintptr = isize;

const GL_COMPUTE_SHADER: GLenum = 0x91B9;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_SHADER_STORAGE_BUFFER: GLenum = 0x90D2;
const GL_DYNAMIC_COPY: GLenum = 0x88EA;
const GL_ALL_BARRIER_BITS: u32 = 0xFFFF_FFFF;
const GL_VERSION: GLenum = 0x1F02;
const GL_RENDERER: GLenum = 0x1F01;

macro_rules! gl_fns {
    ($($(#[$m:meta])* $name:ident : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Fns { $($(#[$m])* pub $name: unsafe extern "system" fn($($arg),*) $(-> $ret)?,)* }
        impl Fns {
            // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
            unsafe fn load(load: &dyn Fn(&str) -> *const c_void) -> Result<Fns, String> {
                Ok(Fns { $($(#[$m])* $name: {
                    let p = load(stringify!($name));
                    if p.is_null() { return Err(format!("OpenGL function {} unavailable", stringify!($name))); }
                    std::mem::transmute::<*const c_void, unsafe extern "system" fn($($arg),*) $(-> $ret)?>(p)
                },)* })
            }
        }
    };
}

gl_fns! {
    glGetString: fn(GLenum) -> *const u8;
    glCreateShader: fn(GLenum) -> GLuint;
    glShaderSource: fn(GLuint, GLsizei, *const *const c_char, *const GLint);
    glCompileShader: fn(GLuint);
    glGetShaderiv: fn(GLuint, GLenum, *mut GLint);
    glGetShaderInfoLog: fn(GLuint, GLsizei, *mut GLsizei, *mut c_char);
    glCreateProgram: fn() -> GLuint;
    glAttachShader: fn(GLuint, GLuint);
    glLinkProgram: fn(GLuint);
    glGetProgramiv: fn(GLuint, GLenum, *mut GLint);
    glGetProgramInfoLog: fn(GLuint, GLsizei, *mut GLsizei, *mut c_char);
    glUseProgram: fn(GLuint);
    glGetUniformLocation: fn(GLuint, *const c_char) -> GLint;
    glUniform1i: fn(GLint, GLint);
    glUniform1f: fn(GLint, f32);
    glGenBuffers: fn(GLsizei, *mut GLuint);
    glDeleteBuffers: fn(GLsizei, *const GLuint);
    glBindBuffer: fn(GLenum, GLuint);
    glBufferData: fn(GLenum, GLsizeiptr, *const c_void, GLenum);
    glBufferSubData: fn(GLenum, GLintptr, GLsizeiptr, *const c_void);
    glGetBufferSubData: fn(GLenum, GLintptr, GLsizeiptr, *mut c_void);
    glBindBufferBase: fn(GLenum, GLuint, GLuint);
    glDispatchCompute: fn(GLuint, GLuint, GLuint);
    glMemoryBarrier: fn(u32);
    glDeleteShader: fn(GLuint);
    glDeleteProgram: fn(GLuint);
    glFinish: fn();
    glGetError: fn() -> GLenum;
}

/// A storage buffer of f32 (or i32) values.
pub struct Buf {
    pub id: GLuint,
    pub len: usize,
}

pub struct Prog {
    id: GLuint,
    locs: std::collections::HashMap<String, GLint>,
}

/// GL 4.4 buffer storage (immutable buffers in the card's memory, mapped
/// read-back buffers); missing on older drivers.
pub struct Storage {
    glBufferStorage: unsafe extern "system" fn(GLenum, GLsizeiptr, *const c_void, u32),
    glMapBufferRange: unsafe extern "system" fn(GLenum, GLintptr, GLsizeiptr, u32) -> *mut c_void,
}

const GL_DYNAMIC_STORAGE_BIT: u32 = 0x0100;
const GL_MAP_READ_BIT: u32 = 0x0001;
const GL_MAP_PERSISTENT_BIT: u32 = 0x0040;
const GL_MAP_COHERENT_BIT: u32 = 0x0080;

/// Copies from mapped GPU memory (write-combined, uncached: ordinary loads
/// crawl through it) with streaming loads, 64 bytes at a time, on many cores.
fn copy_from_mapped(src: *const u8, out: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::arch::is_x86_feature_detected!("sse4.1") {
            let n = out.len();
            let threads = std::thread::available_parallelism().map_or(4, |t| t.get()).clamp(1, 8);
            let chunk = (n.div_ceil(threads) + 63) & !63;
            let base = src as usize;
            std::thread::scope(|sc| {
                for (k, part) in out.chunks_mut(chunk.max(64)).enumerate() {
                    // SAFETY: source and destination lengths match; regions do not overlap; mapping/buffers stay alive for the copy.
                    sc.spawn(move || unsafe { stream_copy((base + k * chunk) as *const u8, part) });
                }
            });
            return;
        }
    }
    // SAFETY: source and destination lengths match; regions do not overlap; mapping/buffers stay alive for the copy.
    unsafe { std::ptr::copy_nonoverlapping(src, out.as_mut_ptr(), out.len()) };
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.1")]
// SAFETY: source and destination lengths match; regions do not overlap; mapping/buffers stay alive for the copy.
unsafe fn stream_copy(src: *const u8, out: &mut [u8]) {
    use std::arch::x86_64::{__m128i, _mm_storeu_si128, _mm_stream_load_si128};
    let n = out.len();
    let mut i = 0;
    // (The mapping is page aligned and chunks start on 64 bytes.)
    while i + 64 <= n {
        let p = src.add(i) as *const __m128i;
        let (a, b, c, d) = (_mm_stream_load_si128(p as *mut __m128i), _mm_stream_load_si128(p.add(1) as *mut __m128i), _mm_stream_load_si128(p.add(2) as *mut __m128i), _mm_stream_load_si128(p.add(3) as *mut __m128i));
        let o = out.as_mut_ptr().add(i) as *mut __m128i;
        _mm_storeu_si128(o, a);
        _mm_storeu_si128(o.add(1), b);
        _mm_storeu_si128(o.add(2), c);
        _mm_storeu_si128(o.add(3), d);
        i += 64;
    }
    std::ptr::copy_nonoverlapping(src.add(i), out.as_mut_ptr().add(i), n - i);
}

/// A buffer the CPU writes straight into (persistently mapped; shaders read it).
pub struct WriteBuf {
    pub buf: Buf,
    pub ptr: *mut u8,
}

const GL_MAP_WRITE_BIT: u32 = 0x0002;

/// A buffer the CPU reads straight from (persistently mapped).
pub struct ReadBuf {
    pub buf: Buf,
    ptr: *const u8,
}

pub struct Gl {
    pub f: Fns,
    st: Option<Storage>,
    pub renderer: String,
    /// The hidden window, its device context and the GL context (freed on drop).
    #[cfg(windows)]
    ctx: (*mut c_void, *mut c_void, *mut c_void),
}

#[cfg(windows)]
impl Drop for Gl {
    fn drop(&mut self) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let (hwnd, dc, ctx) = self.ctx;
            win::wglMakeCurrent(std::ptr::null_mut(), std::ptr::null_mut());
            win::wglDeleteContext(ctx);
            win::ReleaseDC(hwnd, dc);
            win::DestroyWindow(hwnd);
        }
    }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        pub fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: *mut c_void, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> *mut c_void;
        pub fn GetDC(h: *mut c_void) -> *mut c_void;
        pub fn ReleaseDC(h: *mut c_void, dc: *mut c_void) -> i32;
        pub fn DestroyWindow(h: *mut c_void) -> i32;
    }
    // Same functions as win32.rs declares, with the descriptor passed as bytes.
    #[allow(clashing_extern_declarations)]
    #[link(name = "gdi32")]
    extern "system" {
        pub fn ChoosePixelFormat(dc: *mut c_void, pfd: *const u8) -> i32;
        pub fn SetPixelFormat(dc: *mut c_void, format: i32, pfd: *const u8) -> i32;
    }
    #[link(name = "opengl32")]
    extern "system" {
        pub fn wglCreateContext(dc: *mut c_void) -> *mut c_void;
        pub fn wglMakeCurrent(dc: *mut c_void, ctx: *mut c_void) -> i32;
        pub fn wglDeleteContext(ctx: *mut c_void) -> i32;
        pub fn wglGetProcAddress(name: *const u8) -> *const c_void;
    }
    #[link(name = "kernel32")]
    extern "system" {
        pub fn LoadLibraryA(name: *const u8) -> *mut c_void;
        pub fn GetProcAddress(module: *mut c_void, name: *const u8) -> *const c_void;
    }
}

impl Gl {
    /// An OpenGL context current on this thread (all calls must stay on it).
    pub fn new() -> Result<Gl, String> {
        #[cfg(windows)]
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            use win::*;
            let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
            let title: Vec<u16> = "\0".encode_utf16().collect();
            // Never shown: no WS_VISIBLE.
            let hwnd = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0x8000_0000, 0, 0, 1, 1, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            if hwnd.is_null() {
                return Err("could not create a hidden window for OpenGL".into());
            }
            let dc = GetDC(hwnd);
            let mut pfd = [0u8; 40];
            pfd[0] = 40;
            pfd[2] = 1;
            pfd[4..8].copy_from_slice(&(0x20u32 | 0x4).to_le_bytes()); // SUPPORT_OPENGL | DRAW_TO_WINDOW
            pfd[9] = 32;
            let fmt = ChoosePixelFormat(dc, pfd.as_ptr());
            if fmt == 0 || SetPixelFormat(dc, fmt, pfd.as_ptr()) == 0 {
                return Err("no OpenGL pixel format".into());
            }
            let ctx = wglCreateContext(dc);
            if ctx.is_null() || wglMakeCurrent(dc, ctx) == 0 {
                return Err("wglCreateContext failed".into());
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
            let f = Fns::load(&load)?;
            let st = {
                let (a, b) = (load("glBufferStorage"), load("glMapBufferRange"));
                (!a.is_null() && !b.is_null()).then(|| Storage { glBufferStorage: std::mem::transmute::<*const c_void, unsafe extern "system" fn(GLenum, GLsizeiptr, *const c_void, u32)>(a), glMapBufferRange: std::mem::transmute::<*const c_void, unsafe extern "system" fn(GLenum, GLintptr, GLsizeiptr, u32) -> *mut c_void>(b) })
            };
            let s = |e| {
                let p = (f.glGetString)(e);
                if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p as *const c_char).to_string_lossy().into_owned() }
            };
            let version = s(GL_VERSION);
            let renderer = format!("{} (OpenGL {version})", s(GL_RENDERER));
            let major: u32 = version.split('.').next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            let minor: u32 = version.split('.').nth(1).and_then(|v| v.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()).unwrap_or(0);
            let gl = Gl { f, st, renderer, ctx: (hwnd, dc, ctx) };
            if (major, minor) < (4, 3) {
                return Err(format!("OpenGL 4.3 compute shaders needed, the driver offers {version}"));
            }
            Ok(gl)
        }
        #[cfg(not(windows))]
        Err("GPU compute is only available on Windows for now".into())
    }

    pub fn program(&self, src: &str, uniforms: &[&str]) -> Result<Prog, String> {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let f = &self.f;
            let sh = (f.glCreateShader)(GL_COMPUTE_SHADER);
            let c = CString::new(src).unwrap();
            let p = c.as_ptr();
            (f.glShaderSource)(sh, 1, &p, std::ptr::null());
            (f.glCompileShader)(sh);
            let mut ok = 0;
            (f.glGetShaderiv)(sh, GL_COMPILE_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 4096];
                let mut n = 0;
                (f.glGetShaderInfoLog)(sh, 4096, &mut n, log.as_mut_ptr() as *mut c_char);
                return Err(format!("compute shader: {}", String::from_utf8_lossy(&log[..n.max(0) as usize])));
            }
            let id = (f.glCreateProgram)();
            (f.glAttachShader)(id, sh);
            (f.glLinkProgram)(id);
            (f.glGetProgramiv)(id, GL_LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 4096];
                let mut n = 0;
                (f.glGetProgramInfoLog)(id, 4096, &mut n, log.as_mut_ptr() as *mut c_char);
                return Err(format!("compute link: {}", String::from_utf8_lossy(&log[..n.max(0) as usize])));
            }
            (f.glDeleteShader)(sh);
            let mut locs = std::collections::HashMap::new();
            for u in uniforms {
                let cu = CString::new(*u).unwrap();
                locs.insert(u.to_string(), (f.glGetUniformLocation)(id, cu.as_ptr()));
            }
            Ok(Prog { id, locs })
        }
    }

    pub fn buffer(&self, len: usize) -> Buf {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let mut id = 0;
            (self.f.glGenBuffers)(1, &mut id);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, id);
            (self.f.glBufferData)(GL_SHADER_STORAGE_BUFFER, (len.max(1) * 4) as isize, std::ptr::null(), GL_DYNAMIC_COPY);
            Buf { id, len }
        }
    }

    /// Make sure `b` holds at least `len` values (contents are lost when it grows).
    pub fn ensure(&self, b: &mut Buf, len: usize) {
        if b.len < len {
            // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
            unsafe { (self.f.glDeleteBuffers)(1, &b.id) };
            *b = self.buffer(len + len / 4);
        }
    }

    /// A buffer kept in the card's own memory (immutable storage where the
    /// driver has it; plain buffers can end up in system memory).
    pub fn buffer_local(&self, len: usize) -> Buf {
        let Some(st) = &self.st else { return self.buffer(len) };
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let mut id = 0;
            (self.f.glGenBuffers)(1, &mut id);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, id);
            (st.glBufferStorage)(GL_SHADER_STORAGE_BUFFER, (len.max(1) * 4) as isize, std::ptr::null(), GL_DYNAMIC_STORAGE_BIT);
            Buf { id, len }
        }
    }

    /// A buffer the CPU writes directly (mapped once); None without GL 4.4.
    pub fn write_buffer(&self, len: usize) -> Option<WriteBuf> {
        let st = self.st.as_ref()?;
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let mut id = 0;
            (self.f.glGenBuffers)(1, &mut id);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, id);
            let flags = GL_MAP_WRITE_BIT | GL_MAP_PERSISTENT_BIT | GL_MAP_COHERENT_BIT;
            (st.glBufferStorage)(GL_SHADER_STORAGE_BUFFER, (len.max(1) * 4) as isize, std::ptr::null(), flags);
            let ptr = (st.glMapBufferRange)(GL_SHADER_STORAGE_BUFFER, 0, (len.max(1) * 4) as isize, flags) as *mut u8;
            if ptr.is_null() {
                (self.f.glDeleteBuffers)(1, &id);
                return None;
            }
            Some(WriteBuf { buf: Buf { id, len }, ptr })
        }
    }

    /// A buffer the CPU reads directly (mapped once); None without GL 4.4.
    pub fn read_buffer(&self, len: usize) -> Option<ReadBuf> {
        let st = self.st.as_ref()?;
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let mut id = 0;
            (self.f.glGenBuffers)(1, &mut id);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, id);
            let flags = GL_MAP_READ_BIT | GL_MAP_PERSISTENT_BIT | GL_MAP_COHERENT_BIT;
            (st.glBufferStorage)(GL_SHADER_STORAGE_BUFFER, (len.max(1) * 4) as isize, std::ptr::null(), flags);
            let ptr = (st.glMapBufferRange)(GL_SHADER_STORAGE_BUFFER, 0, (len.max(1) * 4) as isize, flags) as *const u8;
            if ptr.is_null() {
                (self.f.glDeleteBuffers)(1, &id);
                return None;
            }
            Some(ReadBuf { buf: Buf { id, len }, ptr })
        }
    }

    /// Waits for the card and reads `out.len()` bytes that shaders wrote into `rb`.
    pub fn read_mapped(&self, rb: &ReadBuf, out: &mut [u8]) {
        let n = out.len().min(rb.buf.len * 4);
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            (self.f.glMemoryBarrier)(GL_ALL_BARRIER_BITS);
            (self.f.glFinish)();
            copy_from_mapped(rb.ptr, &mut out[..n]);
        }
    }

    pub fn upload<T: Copy>(&self, b: &Buf, at: usize, data: &[T]) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, b.id);
            (self.f.glBufferSubData)(GL_SHADER_STORAGE_BUFFER, (at * 4) as isize, std::mem::size_of_val(data) as isize, data.as_ptr() as *const c_void);
        }
    }

    pub fn download(&self, b: &Buf, at: usize, out: &mut [f32]) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            (self.f.glMemoryBarrier)(GL_ALL_BARRIER_BITS);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, b.id);
            (self.f.glGetBufferSubData)(GL_SHADER_STORAGE_BUFFER, (at * 4) as isize, (out.len() * 4) as isize, out.as_mut_ptr() as *mut c_void);
        }
    }

    /// Run `p` over `groups` work groups with buffers bound to 0.. in order.
    pub fn run(&self, p: &Prog, bufs: &[&Buf], ints: &[(&str, i32)], floats: &[(&str, f32)], groups: (u32, u32, u32)) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            let f = &self.f;
            (f.glUseProgram)(p.id);
            for (i, b) in bufs.iter().enumerate() {
                (f.glBindBufferBase)(GL_SHADER_STORAGE_BUFFER, i as u32, b.id);
            }
            for (n, v) in ints {
                if let Some(&l) = p.locs.get(*n) {
                    (f.glUniform1i)(l, *v);
                }
            }
            for (n, v) in floats {
                if let Some(&l) = p.locs.get(*n) {
                    (f.glUniform1f)(l, *v);
                }
            }
            (f.glDispatchCompute)(groups.0.max(1), groups.1.max(1), groups.2.max(1));
            (f.glMemoryBarrier)(GL_ALL_BARRIER_BITS);
        }
    }

    /// Whether anything went wrong since the last call (out of the card's
    /// memory, a driver reset). Clears it.
    pub fn failed(&self) -> bool {
        let mut bad = false;
        // (A lost context can answer with an error for ever.)
        for _ in 0..16 {
            // SAFETY: an OpenGL context is current for this thread.
            if unsafe { (self.f.glGetError)() } == 0 {
                break;
            }
            bad = true;
        }
        bad
    }

    pub fn finish(&self) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe { (self.f.glFinish)() };
    }

    pub fn free_program(&self, p: Prog) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe { (self.f.glDeleteProgram)(p.id) };
    }

    /// Frees a buffer.
    pub fn free(&self, b: &mut Buf) {
        if b.id != 0 {
            // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
            unsafe { (self.f.glDeleteBuffers)(1, &b.id) };
            b.id = 0;
            b.len = 0;
        }
    }

    /// Reads `out.len()` bytes from the start of `b`.
    pub fn download_bytes(&self, b: &Buf, out: &mut [u8]) {
        // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
        unsafe {
            (self.f.glMemoryBarrier)(GL_ALL_BARRIER_BITS);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, b.id);
            (self.f.glGetBufferSubData)(GL_SHADER_STORAGE_BUFFER, 0, out.len() as isize, out.as_mut_ptr() as *mut c_void);
        }
    }

    /// Work groups for `n` invocations of a 256-wide group, in two dimensions
    /// when one would pass the 65535 limit (shaders take their index from
    /// `gl_GlobalInvocationID.y * gl_NumWorkGroups.x * 256 + .x`).
    pub fn groups(n: usize) -> (u32, u32, u32) {
        let g = n.div_ceil(256).max(1);
        if g <= 65535 {
            (g as u32, 1, 1)
        } else {
            (65535, g.div_ceil(65535) as u32, 1)
        }
    }
}
