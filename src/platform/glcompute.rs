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
    #[cfg(test)]
    glFinish: fn();
}

/// A storage buffer of f32 (or i32) values.
pub struct Buf {
    pub id: GLuint,
    pub len: usize,
}

pub struct Prog {
    id: GLuint,
    locs: std::collections::HashMap<&'static str, GLint>,
}

pub struct Gl {
    pub f: Fns,
    pub renderer: String,
    #[cfg(windows)]
    _ctx: (*mut c_void, *mut c_void),
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        pub fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32, x: i32, y: i32, w: i32, h: i32, parent: *mut c_void, menu: *mut c_void, inst: *mut c_void, param: *mut c_void) -> *mut c_void;
        pub fn GetDC(h: *mut c_void) -> *mut c_void;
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
            let s = |e| {
                let p = (f.glGetString)(e);
                if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p as *const c_char).to_string_lossy().into_owned() }
            };
            let version = s(GL_VERSION);
            let renderer = format!("{} (OpenGL {version})", s(GL_RENDERER));
            let major: u32 = version.split('.').next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            let minor: u32 = version.split('.').nth(1).and_then(|v| v.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()).unwrap_or(0);
            if (major, minor) < (4, 3) {
                return Err(format!("OpenGL 4.3 compute shaders needed, the driver offers {version}"));
            }
            Ok(Gl { f, renderer, _ctx: (dc, ctx) })
        }
        #[cfg(not(windows))]
        Err("GPU compute is only available on Windows for now".into())
    }

    pub fn program(&self, src: &str, uniforms: &[&'static str]) -> Result<Prog, String> {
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
            let mut locs = std::collections::HashMap::new();
            for u in uniforms {
                let cu = CString::new(*u).unwrap();
                locs.insert(*u, (f.glGetUniformLocation)(id, cu.as_ptr()));
            }
            Ok(Prog { id, locs })
        }
    }

    pub fn buffer(&self, len: usize) -> Buf {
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
            unsafe { (self.f.glDeleteBuffers)(1, &b.id) };
            *b = self.buffer(len + len / 4);
        }
    }

    pub fn upload<T: Copy>(&self, b: &Buf, at: usize, data: &[T]) {
        unsafe {
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, b.id);
            (self.f.glBufferSubData)(GL_SHADER_STORAGE_BUFFER, (at * 4) as isize, std::mem::size_of_val(data) as isize, data.as_ptr() as *const c_void);
        }
    }

    pub fn download(&self, b: &Buf, at: usize, out: &mut [f32]) {
        unsafe {
            (self.f.glMemoryBarrier)(GL_ALL_BARRIER_BITS);
            (self.f.glBindBuffer)(GL_SHADER_STORAGE_BUFFER, b.id);
            (self.f.glGetBufferSubData)(GL_SHADER_STORAGE_BUFFER, (at * 4) as isize, (out.len() * 4) as isize, out.as_mut_ptr() as *mut c_void);
        }
    }

    /// Run `p` over `groups` work groups with buffers bound to 0.. in order.
    pub fn run(&self, p: &Prog, bufs: &[&Buf], ints: &[(&str, i32)], floats: &[(&str, f32)], groups: (u32, u32, u32)) {
        unsafe {
            let f = &self.f;
            (f.glUseProgram)(p.id);
            for (i, b) in bufs.iter().enumerate() {
                (f.glBindBufferBase)(GL_SHADER_STORAGE_BUFFER, i as u32, b.id);
            }
            for (n, v) in ints {
                if let Some(&l) = p.locs.get(n) {
                    (f.glUniform1i)(l, *v);
                }
            }
            for (n, v) in floats {
                if let Some(&l) = p.locs.get(n) {
                    (f.glUniform1f)(l, *v);
                }
            }
            (f.glDispatchCompute)(groups.0.max(1), groups.1.max(1), groups.2.max(1));
            (f.glMemoryBarrier)(GL_ALL_BARRIER_BITS);
        }
    }

    #[cfg(test)]
    pub fn finish(&self) {
        unsafe { (self.f.glFinish)() };
    }
}
