// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! GPU compositor using OpenGL (2.0+ with GLSL 1.20), loaded at runtime from
//! the system driver - no third-party libraries. It:
//!  * uploads the CPU-drawn UI canvas as a texture each frame,
//!  * uploads decoded video planes (YUV, any bit depth) as textures, and
//!  * converts YUV -> RGB and scales on the GPU, then blends the UI on top.
//!
//! Context creation is platform specific (WGL / GLX); everything here works
//! from a function-pointer loader.

#![allow(non_snake_case, clippy::missing_safety_doc)]

use super::VideoOverlay;
use crate::gfx::Canvas;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};

type GLenum = u32;
type GLuint = u32;
type GLint = i32;
type GLsizei = i32;
type GLfloat = f32;

const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
const GL_CLAMP_TO_EDGE: GLint = 0x812F;
const GL_LINEAR: GLint = 0x2601;
const GL_NEAREST: GLint = 0x2600;
const GL_RGBA8: GLint = 0x8058;
const GL_BGRA: GLenum = 0x80E1;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_UNSIGNED_SHORT: GLenum = 0x1403;
const GL_LUMINANCE: GLenum = 0x1909;
const GL_LUMINANCE16: GLint = 0x8042;
const GL_UNPACK_ALIGNMENT: GLenum = 0x0CF5;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_BLEND: GLenum = 0x0BE2;
const GL_SRC_ALPHA: GLenum = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
const GL_QUADS: GLenum = 0x0007;
const GL_TEXTURE0: GLenum = 0x84C0;
const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_VENDOR: GLenum = 0x1F00;
const GL_RENDERER: GLenum = 0x1F01;
const GL_VERSION: GLenum = 0x1F02;

macro_rules! gl_fns {
    ($($name:ident : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Fns { $($name: unsafe extern "system" fn($($arg),*) $(-> $ret)?,)* }
        impl Fns {
            // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
            unsafe fn load(load: &dyn Fn(&str) -> *const c_void) -> Result<Fns, String> {
                Ok(Fns { $($name: {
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
    glViewport: fn(GLint, GLint, GLsizei, GLsizei);
    glClearColor: fn(GLfloat, GLfloat, GLfloat, GLfloat);
    glClear: fn(u32);
    glEnable: fn(GLenum);
    glDisable: fn(GLenum);
    glBlendFunc: fn(GLenum, GLenum);
    glGenTextures: fn(GLsizei, *mut GLuint);
    glDeleteTextures: fn(GLsizei, *const GLuint);
    glBindTexture: fn(GLenum, GLuint);
    glTexParameteri: fn(GLenum, GLenum, GLint);
    glTexImage2D: fn(GLenum, GLint, GLint, GLsizei, GLsizei, GLint, GLenum, GLenum, *const c_void);
    glTexSubImage2D: fn(GLenum, GLint, GLint, GLint, GLsizei, GLsizei, GLenum, GLenum, *const c_void);
    glPixelStorei: fn(GLenum, GLint);
    glBegin: fn(GLenum);
    glEnd: fn();
    glVertex2f: fn(GLfloat, GLfloat);
    glTexCoord2f: fn(GLfloat, GLfloat);
    glActiveTexture: fn(GLenum);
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
    glUniform4f: fn(GLint, GLfloat, GLfloat, GLfloat, GLfloat);
}

const VS: &str = "#version 120
void main() { gl_TexCoord[0] = gl_MultiTexCoord0; gl_Position = gl_Vertex; }";

const FS_UI: &str = "#version 120
uniform sampler2D tex;
void main() { gl_FragColor = texture2D(tex, gl_TexCoord[0].st); }";

// Planes are uploaded as 16-bit luminance holding raw sample values.
const FS_YUV: &str = "#version 120
uniform sampler2D ty;
uniform sampler2D tu;
uniform sampler2D tv;
uniform vec4 p; // y_off, y_scale, chroma half, unused
uniform vec4 m; // cr_r, cb_g, cr_g, cb_b
void main() {
    vec2 st = gl_TexCoord[0].st;
    float Y = texture2D(ty, st).r * 65535.0;
    float U = texture2D(tu, st).r * 65535.0 - p.z;
    float V = texture2D(tv, st).r * 65535.0 - p.z;
    float y = (Y - p.x) * p.y;
    vec3 rgb = vec3(y + m.x * V, y + m.y * U + m.z * V, y + m.w * U);
    gl_FragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}";

// NV12 share: Y as R8, UV as RG8 (8-bit samples, full range before matrix).
const FS_NV12: &str = "#version 120
uniform sampler2D ty;
uniform sampler2D tuv;
uniform vec4 p; // y_off, y_scale, chroma half, unused
uniform vec4 m; // cr_r, cb_g, cr_g, cb_b
void main() {
    vec2 st = gl_TexCoord[0].st;
    float Y = texture2D(ty, st).r * 255.0;
    vec2 uv = texture2D(tuv, st).rg * 255.0;
    float U = uv.x - p.z;
    float V = uv.y - p.z;
    float y = (Y - p.x) * p.y;
    vec3 rgb = vec3(y + m.x * V, y + m.y * U + m.z * V, y + m.w * U);
    gl_FragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}";

struct VideoTex {
    tex: [GLuint; 3],
    /// Texture coordinate extent of the visible picture (planes are padded).
    s_max: f32,
    t_max: f32,
    used: bool,
    /// Bound from DX↔GL NV12 share (do not delete the GL ids — bridge owns them).
    nv12_share: bool,
}

pub struct GlRenderer {
    f: Fns,
    ui_tex: GLuint,
    ui_size: (i32, i32),
    prog_ui: GLuint,
    prog_yuv: GLuint,
    prog_nv12: GLuint,
    u_ui_tex: GLint,
    u_y: GLint,
    u_u: GLint,
    u_v: GLint,
    u_p: GLint,
    u_m: GLint,
    u_nv_y: GLint,
    u_nv_uv: GLint,
    u_nv_p: GLint,
    u_nv_m: GLint,
    videos: HashMap<u64, VideoTex>,
    pub name: String,
    /// WGL_NV_DX_interop / interop2 entry points resolved (Windows GPU path to
    /// share Media Foundation D3D textures into OpenGL without a CPU copy).
    pub dx_interop: bool,
}

/// True when every WGL DX-interop entry point we need resolves through `load`.
///
/// Used at GL init and in unit tests (no live context required for the name check).
pub fn dx_interop_entry_points(load: &dyn Fn(&str) -> *const c_void) -> bool {
    const NEED: &[&str] = &[
        "wglDXOpenDeviceNV",
        "wglDXCloseDeviceNV",
        "wglDXRegisterObjectNV",
        "wglDXUnregisterObjectNV",
        "wglDXLockObjectsNV",
        "wglDXUnlockObjectsNV",
    ];
    NEED.iter().all(|n| {
        let p = load(n);
        // Same validity window as win32::init_gpu: wglGetProcAddress returns
        // 0/1/2/3/-1 for missing or core-1.1 stubs.
        let v = p as isize;
        !(-1..=3).contains(&v)
    })
}

// SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
unsafe fn cstr(p: *const u8) -> String {
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p as *const c_char).to_string_lossy().into_owned()
    }
}

impl GlRenderer {
    /// Create the renderer on the current context.
    // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
    pub unsafe fn new(load: &dyn Fn(&str) -> *const c_void) -> Result<GlRenderer, String> {
        let f = Fns::load(load)?;
        let vendor = cstr((f.glGetString)(GL_VENDOR));
        let renderer = cstr((f.glGetString)(GL_RENDERER));
        let version = cstr((f.glGetString)(GL_VERSION));
        let dx_interop = dx_interop_entry_points(load);
        let prog_ui = link(&f, VS, FS_UI)?;
        let prog_yuv = link(&f, VS, FS_YUV)?;
        let prog_nv12 = link(&f, VS, FS_NV12)?;
        let u = |p: GLuint, n: &str| {
            let c = CString::new(n).unwrap();
            (f.glGetUniformLocation)(p, c.as_ptr())
        };
        let (u_ui_tex, u_y, u_u, u_v, u_p, u_m) =
            (u(prog_ui, "tex"), u(prog_yuv, "ty"), u(prog_yuv, "tu"), u(prog_yuv, "tv"), u(prog_yuv, "p"), u(prog_yuv, "m"));
        let (u_nv_y, u_nv_uv, u_nv_p, u_nv_m) =
            (u(prog_nv12, "ty"), u(prog_nv12, "tuv"), u(prog_nv12, "p"), u(prog_nv12, "m"));
        let mut ui_tex = 0;
        (f.glGenTextures)(1, &mut ui_tex);
        let interop = if dx_interop {
            "DX interop"
        } else {
            "no DX interop"
        };
        let r = GlRenderer {
            f,
            ui_tex,
            ui_size: (0, 0),
            prog_ui,
            prog_yuv,
            prog_nv12,
            u_ui_tex,
            u_y,
            u_u,
            u_v,
            u_p,
            u_m,
            u_nv_y,
            u_nv_uv,
            u_nv_p,
            u_nv_m,
            videos: HashMap::new(),
            name: format!("{renderer} ({vendor}, OpenGL {version}, {interop})"),
            dx_interop,
        };
        Ok(r)
    }

    // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
    unsafe fn tex_params(&self, filter: GLint) {
        let f = &self.f;
        (f.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, filter);
        (f.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, filter);
        (f.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        (f.glTexParameteri)(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }

    // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
    unsafe fn upload_video(&mut self, o: &VideoOverlay) {
        let id = o.frame.id;
        if let Some(v) = self.videos.get_mut(&id) {
            v.used = true;
            return;
        }
        #[cfg(windows)]
        if o.frame.gpu_nv12.is_some() {
            // Shared R8 + RG8 textures; GL ids come from lock_draw at draw time.
            self.videos.insert(
                id,
                VideoTex { tex: [0; 3], s_max: 1.0, t_max: 1.0, used: true, nv12_share: true },
            );
            return;
        }
        let fr = &o.frame.frame;
        if fr.planes.first().is_none_or(|p| p.data.is_empty()) {
            return;
        }
        let mut tex = [0u32; 3];
        (self.f.glGenTextures)(3, tex.as_mut_ptr());
        (self.f.glPixelStorei)(GL_UNPACK_ALIGNMENT, 2);
        for (i, p) in fr.planes.iter().enumerate().take(3) {
            (self.f.glBindTexture)(GL_TEXTURE_2D, tex[i]);
            self.tex_params(GL_LINEAR);
            (self.f.glTexImage2D)(
                GL_TEXTURE_2D,
                0,
                GL_LUMINANCE16,
                p.stride as GLsizei,
                p.height as GLsizei,
                0,
                GL_LUMINANCE,
                GL_UNSIGNED_SHORT,
                p.data.as_ptr() as *const c_void,
            );
        }
        let p0 = &fr.planes[0];
        self.videos.insert(
            id,
            VideoTex {
                tex,
                s_max: fr.width as f32 / p0.stride as f32,
                t_max: fr.height as f32 / p0.height as f32,
                used: true,
                nv12_share: false,
            },
        );
    }

    /// Composite one frame: video quads first, then the UI with alpha.
    // SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
    pub unsafe fn render(&mut self, canvas: &Canvas, video: &[VideoOverlay]) {
        let (w, h) = (canvas.width(), canvas.height());
        let f = &self.f;
        (f.glViewport)(0, 0, w, h);
        (f.glClearColor)(0.0, 0.0, 0.0, 1.0);
        (f.glClear)(GL_COLOR_BUFFER_BIT);
        let to_clip = |x: i32, y: i32| (2.0 * x as f32 / w as f32 - 1.0, 1.0 - 2.0 * y as f32 / h as f32);

        // --- video ----------------------------------------------------------
        for v in self.videos.values_mut() {
            v.used = false;
        }
        for o in video {
            self.upload_video(o);
        }
        let f = &self.f;
        (f.glDisable)(GL_BLEND);
        for o in video {
            let Some(vt) = self.videos.get(&o.frame.id) else { continue };
            let c = &o.frame.color;
            let r = o.rect;
            let (x0, y0) = to_clip(r.x, r.y);
            let (x1, y1) = to_clip(r.right(), r.bottom());
            let draw_quad = |f: &Fns, s_max: f32, t_max: f32| {
                (f.glBegin)(GL_QUADS);
                (f.glTexCoord2f)(0.0, 0.0);
                (f.glVertex2f)(x0, y0);
                (f.glTexCoord2f)(s_max, 0.0);
                (f.glVertex2f)(x1, y0);
                (f.glTexCoord2f)(s_max, t_max);
                (f.glVertex2f)(x1, y1);
                (f.glTexCoord2f)(0.0, t_max);
                (f.glVertex2f)(x0, y1);
                (f.glEnd)();
            };
            #[cfg(windows)]
            if vt.nv12_share {
                let Some(tok) = &o.frame.gpu_nv12 else { continue };
                let Some((gy, guv, _, _)) = super::dxgl::lock_draw(tok) else { continue };
                (f.glUseProgram)(self.prog_nv12);
                (f.glUniform1i)(self.u_nv_y, 0);
                (f.glUniform1i)(self.u_nv_uv, 1);
                (f.glUniform4f)(self.u_nv_p, c.y_off, c.y_scale, c.half, 0.0);
                (f.glUniform4f)(self.u_nv_m, c.cr_r, c.cb_g, c.cr_g, c.cb_b);
                (f.glActiveTexture)(GL_TEXTURE0);
                (f.glBindTexture)(GL_TEXTURE_2D, gy);
                (f.glActiveTexture)(GL_TEXTURE0 + 1);
                (f.glBindTexture)(GL_TEXTURE_2D, guv);
                (f.glActiveTexture)(GL_TEXTURE0);
                draw_quad(f, vt.s_max, vt.t_max);
                super::dxgl::unlock_draw(tok);
                continue;
            }
            (f.glUseProgram)(self.prog_yuv);
            (f.glUniform1i)(self.u_y, 0);
            (f.glUniform1i)(self.u_u, 1);
            (f.glUniform1i)(self.u_v, 2);
            (f.glUniform4f)(self.u_p, c.y_off, c.y_scale, c.half, 0.0);
            (f.glUniform4f)(self.u_m, c.cr_r, c.cb_g, c.cr_g, c.cb_b);
            let nplanes = o.frame.frame.planes.len().max(1);
            for i in 0..3 {
                (f.glActiveTexture)(GL_TEXTURE0 + i as u32);
                (f.glBindTexture)(GL_TEXTURE_2D, vt.tex[i.min(nplanes - 1)]);
            }
            (f.glActiveTexture)(GL_TEXTURE0);
            draw_quad(f, vt.s_max, vt.t_max);
        }
        // Free textures of pictures no longer on screen (CPU uploads only).
        let stale: Vec<u64> = self.videos.iter().filter(|(_, v)| !v.used).map(|(k, _)| *k).collect();
        for k in stale {
            if let Some(v) = self.videos.remove(&k) {
                if !v.nv12_share {
                    (self.f.glDeleteTextures)(3, v.tex.as_ptr());
                }
            }
        }

        // --- UI on top -------------------------------------------------------
        let f = &self.f;
        (f.glBindTexture)(GL_TEXTURE_2D, self.ui_tex);
        (f.glPixelStorei)(GL_UNPACK_ALIGNMENT, 4);
        if self.ui_size != (w, h) {
            self.tex_params(GL_NEAREST);
            (f.glTexImage2D)(GL_TEXTURE_2D, 0, GL_RGBA8, w, h, 0, GL_BGRA, GL_UNSIGNED_BYTE, canvas.pixels().as_ptr() as *const c_void);
            self.ui_size = (w, h);
        } else {
            (f.glTexSubImage2D)(GL_TEXTURE_2D, 0, 0, 0, w, h, GL_BGRA, GL_UNSIGNED_BYTE, canvas.pixels().as_ptr() as *const c_void);
        }
        (f.glEnable)(GL_BLEND);
        (f.glBlendFunc)(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
        (f.glUseProgram)(self.prog_ui);
        (f.glUniform1i)(self.u_ui_tex, 0);
        (f.glBegin)(GL_QUADS);
        (f.glTexCoord2f)(0.0, 0.0);
        (f.glVertex2f)(-1.0, 1.0);
        (f.glTexCoord2f)(1.0, 0.0);
        (f.glVertex2f)(1.0, 1.0);
        (f.glTexCoord2f)(1.0, 1.0);
        (f.glVertex2f)(1.0, -1.0);
        (f.glTexCoord2f)(0.0, 1.0);
        (f.glVertex2f)(-1.0, -1.0);
        (f.glEnd)();
        (f.glUseProgram)(0);
    }
}

// SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
unsafe fn compile(f: &Fns, kind: GLenum, src: &str) -> Result<GLuint, String> {
    let s = (f.glCreateShader)(kind);
    let c = CString::new(src).unwrap();
    let ptr = c.as_ptr();
    (f.glShaderSource)(s, 1, &ptr, std::ptr::null());
    (f.glCompileShader)(s);
    let mut ok = 0;
    (f.glGetShaderiv)(s, GL_COMPILE_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = vec![0 as c_char; 2048];
        let mut n = 0;
        (f.glGetShaderInfoLog)(s, 2048, &mut n, buf.as_mut_ptr());
        return Err(format!("shader compile failed: {}", CStr::from_ptr(buf.as_ptr()).to_string_lossy()));
    }
    Ok(s)
}

// SAFETY: an OpenGL context is current for this thread; object ids were created on that context.
unsafe fn link(f: &Fns, vs: &str, fs: &str) -> Result<GLuint, String> {
    let p = (f.glCreateProgram)();
    (f.glAttachShader)(p, compile(f, GL_VERTEX_SHADER, vs)?);
    (f.glAttachShader)(p, compile(f, GL_FRAGMENT_SHADER, fs)?);
    (f.glLinkProgram)(p);
    let mut ok = 0;
    (f.glGetProgramiv)(p, GL_LINK_STATUS, &mut ok);
    if ok == 0 {
        let mut buf = vec![0 as c_char; 2048];
        let mut n = 0;
        (f.glGetProgramInfoLog)(p, 2048, &mut n, buf.as_mut_ptr());
        return Err(format!("shader link failed: {}", CStr::from_ptr(buf.as_ptr()).to_string_lossy()));
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dx_interop_needs_every_entry_point() {
        let none = |_: &str| -> *const c_void { std::ptr::null() };
        assert!(!dx_interop_entry_points(&none));

        let partial = |n: &str| -> *const c_void {
            if n == "wglDXOpenDeviceNV" {
                0x1000 as *const c_void
            } else {
                std::ptr::null()
            }
        };
        assert!(!dx_interop_entry_points(&partial));

        let all = |n: &str| -> *const c_void {
            match n {
                "wglDXOpenDeviceNV"
                | "wglDXCloseDeviceNV"
                | "wglDXRegisterObjectNV"
                | "wglDXUnregisterObjectNV"
                | "wglDXLockObjectsNV"
                | "wglDXUnlockObjectsNV" => 0x1000 as *const c_void,
                _ => std::ptr::null(),
            }
        };
        assert!(dx_interop_entry_points(&all));
    }

    #[test]
    fn dx_interop_rejects_wgl_stub_pointers() {
        // 0/1/2/3/-1 are the documented "missing" window for wglGetProcAddress.
        let stubs = |_: &str| -> *const c_void { std::ptr::dangling::<c_void>() };
        assert!(!dx_interop_entry_points(&stubs));
    }
}
