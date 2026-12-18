// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! The export's picture work on the graphics card: scaling the decoded
//! frames, every video effect and grade, masks, chroma key, blend modes,
//! placement and turning, transitions, fades, and titles / captions laid on,
//! as our own OpenGL compute shaders (through the driver, no libraries).
//!
//! Each shader does the CPU path's maths operation for operation, so a frame
//! comes out the same either way (checked by the tests below): divisions
//! and square roots are corrected to the exactly rounded result, rounding
//! matches Rust's (half away from zero), `precise` keeps the driver from
//! fusing or reordering, and steps that work value by value (tone, colour
//! sample pairs, the chroma key) use tables the CPU code fills in. The CPU
//! path stays: frames with nothing to do go straight through it, and it is
//! the fallback when there's no OpenGL 4.3.
//!
//! Frames on the card are planar 4:2:0 like the CPU's, one 32-bit word per
//! sample; they go up as the decoder's 16-bit samples and come back packed.

use super::compose::{key_table, ChromaKey, Mask, Transform};
use super::videofx::VideoFx;
use crate::media::av1_decode::Frame;
use crate::platform::glcompute::{Buf, Gl, Prog, ReadBuf, WriteBuf};

const HEAD: &str = r#"#version 430
layout(local_size_x = 256) in;
int gid() { return int(gl_GlobalInvocationID.y * gl_NumWorkGroups.x * 256u + gl_GlobalInvocationID.x); }
// Rust's f32::round (half away from zero).
float rnd(float x) { precise float t = trunc(x); precise float d = abs(x - t); if (d >= 0.5) t = t + sign(x); return t; }
// Exact products in plain floats (Dekker): the driver's fma isn't fused, but
// its float multiplies and adds are exactly rounded and `precise` keeps
// their order. Used to correct the driver's division and square root (a
// few ulp off) to the exactly rounded result.
void split(float a, out float hi, out float lo) {
    precise float c = 4097.0 * a;
    precise float big = c - a;
    precise float h = c - big;
    precise float l = a - h;
    hi = h;
    lo = l;
}
// a - q * b, exactly (q close to a / b).
float resid(float a, float q, float b) {
    float qh, ql, bh, bl;
    split(q, qh, ql);
    split(b, bh, bl);
    precise float p = q * b;
    precise float e = ((qh * bh - p) + qh * bl + ql * bh) + ql * bl;
    precise float r = (a - p) - e;
    return r;
}
float fdiv(float a, float b) {
    precise float q = a / b;
    if (isinf(q) || isnan(q) || q == 0.0 || isinf(a) || b == 0.0 || abs(q) > 1e30 || abs(q) < 1e-30) return q;
    precise float r = resid(a, q, b);
    precise float c = r / b;
    precise float q1 = q + c;
    return q1;
}
float fsqrt(float x) {
    if (x <= 0.0) return 0.0;
    precise float s = sqrt(x);
    precise float r = resid(x, s, s);
    precise float c = r / (2.0 * s);
    precise float s1 = s + c;
    return s1;
}
// Rust's `as u8` for 0..255 values.
uint u8s(float x) { return uint(clamp(trunc(x), 0.0, 255.0)); }
"#;

const K_BLACK: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
uniform int n, ysz;
void main() { int i = gid(); if (i >= n) return; a[i] = i < ysz ? 16u : 128u; }
"#;

const K_TAB8: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer T { uint t[]; };
uniform int off, n, toff;
void main() { int i = gid(); if (i >= n) return; a[off + i] = t[toff + int(a[off + i])]; }
"#;

// draw_fit: the frame's samples (16-bit, two to a word) into a plane, 1:1 or
// bilinear in 16.16 fixed point with the per-column / per-row taps from the CPU.
const K_FIT: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer S { uint s16[]; };
layout(std430, binding = 2) readonly buffer T { int tb[]; };
uniform int base, stride, x0, y0, pw, ph, soff, sstride, shift, same, tyoff;
uint s(int i) { uint w = s16[i >> 1]; return (i & 1) == 0 ? (w & 0xFFFFu) : (w >> 16); }
void main() {
    int id = gid();
    if (id >= pw * ph) return;
    int x = id % pw, y = id / pw;
    uint v;
    if (same != 0) {
        v = min(s(soff + y * sstride + x) >> uint(shift), 255u);
    } else {
        int x0s = tb[3 * x], x1s = tb[3 * x + 1];
        uint wx = uint(tb[3 * x + 2]);
        int yo = tyoff + 3 * y;
        int y0s = tb[yo], y1s = tb[yo + 1];
        uint wy = uint(tb[yo + 2]);
        uint sh = uint(shift);
        uint top = (s(soff + y0s * sstride + x0s) >> sh) * (65536u - wx) + (s(soff + y0s * sstride + x1s) >> sh) * wx;
        uint bot = (s(soff + y1s * sstride + x0s) >> sh) * (65536u - wx) + (s(soff + y1s * sstride + x1s) >> sh) * wx;
        v = min(((top >> 8) * (65536u - wy) + (bot >> 8) * wy + (1u << 23)) >> 24, 255u);
    }
    a[base + (y0 + y) * stride + x0 + x] = v;
}
"#;

// Saturation, vibrance and the qualifier on each colour sample pair (a table),
// with the qualifier's light change on its four luma samples.
const K_PAIR: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer T { uint t[]; };
uniform int ysz, csz, cw, w, h;
void main() {
    int i = gid();
    if (i >= csz) return;
    uint cb = a[ysz + i], cr = a[ysz + csz + i];
    int k = int(cb * 256u + cr);
    uint e = t[2 * k];
    a[ysz + i] = e & 255u;
    a[ysz + csz + i] = (e >> 8) & 255u;
    float dl = uintBitsToFloat(t[2 * k + 1]);
    if (dl != 0.0) {
        int cx = i % cw, cy = i / cw;
        for (int q = 0; q < 4; q++) {
            int x = min(cx * 2 + (q & 1), w - 1), y = min(cy * 2 + (q >> 1), h - 1);
            int j = y * w + x;
            precise float m = dl * 219.0;
            precise float v = float(a[j]) + m;
            a[j] = uint(clamp(rnd(v), 16.0, 235.0));
        }
    }
}
"#;

// Colour wheels (push by the light level, a table) and colour balance (tables).
const K_WW: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer T { uint t[]; };
uniform int ysz, csz, cw, w, h, wheels, warm;
void main() {
    int i = gid();
    if (i >= csz) return;
    uint cb = a[ysz + i], cr = a[ysz + csz + i];
    if (wheels != 0) {
        int cx = i % cw, cy = i / cw;
        uint l = a[min(cy * 2, h - 1) * w + min(cx * 2, w - 1)];
        precise float v1 = float(cb) + uintBitsToFloat(t[l]);
        cb = uint(clamp(rnd(v1), 16.0, 240.0));
        precise float v2 = float(cr) + uintBitsToFloat(t[256u + l]);
        cr = uint(clamp(rnd(v2), 16.0, 240.0));
    }
    if (warm != 0) { cb = t[512u + cb]; cr = t[768u + cr]; }
    a[ysz + i] = cb;
    a[ysz + csz + i] = cr;
}
"#;

// A .cube table on each 2x2 block with its colour sample (trilinear, as lut.rs).
const K_LUT: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer L { float d[]; };
uniform int ysz, csz, cw, ch, w, n, three;
uniform float mixv, mn0, mn1, mn2, mx0, mx1, mx2;
float dv(int i, int k) { return d[i * 3 + k]; }
vec3 samp(vec3 c) {
    float mn[3] = float[3](mn0, mn1, mn2);
    float mx[3] = float[3](mx0, mx1, mx2);
    float pos[3];
    for (int k = 0; k < 3; k++) {
        precise float num = c[k] - mn[k];
        precise float den = max(mx[k] - mn[k], 1e-6);
        precise float q = clamp(fdiv(num, den), 0.0, 1.0) * float(n - 1);
        pos[k] = q;
    }
    vec3 o;
    if (three == 0) {
        for (int k = 0; k < 3; k++) {
            int i = min(int(pos[k]), n - 2);
            precise float f = pos[k] - float(i);
            precise float v = dv(i, k) * (1.0 - f) + dv(i + 1, k) * f;
            o[k] = v;
        }
        return o;
    }
    int ii[3];
    float ff[3];
    for (int k = 0; k < 3; k++) { ii[k] = min(int(pos[k]), n - 2); precise float f = pos[k] - float(ii[k]); ff[k] = f; }
    precise float acc[3] = float[3](0.0, 0.0, 0.0);
    for (int dr = 0; dr < 2; dr++) {
        precise float wr = dr == 0 ? 1.0 - ff[0] : ff[0];
        for (int dg = 0; dg < 2; dg++) {
            precise float wg = dg == 0 ? 1.0 - ff[1] : ff[1];
            for (int db = 0; db < 2; db++) {
                precise float wb = db == 0 ? 1.0 - ff[2] : ff[2];
                precise float wt = wr * wg * wb;
                int idx = ((ii[2] + db) * n + (ii[1] + dg)) * n + (ii[0] + dr);
                for (int k = 0; k < 3; k++) { precise float t = acc[k] + dv(idx, k) * wt; acc[k] = t; }
            }
        }
    }
    return vec3(acc[0], acc[1], acc[2]);
}
void main() {
    int ci = gid();
    if (ci >= cw * ch) return;
    int cx = ci % cw, cy = ci / cw;
    precise float u = fdiv(float(a[ysz + ci]) - 128.0, 224.0);
    precise float v = fdiv(float(a[ysz + csz + ci]) - 128.0, 224.0);
    precise float su = 0.0, sv = 0.0;
    for (int q = 0; q < 4; q++) {
        int yi = (cy * 2 + (q >> 1)) * w + cx * 2 + (q & 1);
        precise float y = fdiv(float(a[yi]) - 16.0, 219.0);
        precise float r0 = y + 1.5748 * v;
        precise float g0 = (y - 0.1873 * u) - 0.4681 * v;
        precise float b0 = y + 1.8556 * u;
        vec3 rgb = vec3(clamp(r0, 0.0, 1.0), clamp(g0, 0.0, 1.0), clamp(b0, 0.0, 1.0));
        vec3 s = samp(rgb);
        precise float o0 = rgb.x + (s.x - rgb.x) * mixv;
        precise float o1 = rgb.y + (s.y - rgb.y) * mixv;
        precise float o2 = rgb.z + (s.z - rgb.z) * mixv;
        precise float y2 = (0.2126 * o0 + 0.7152 * o1) + 0.0722 * o2;
        precise float yo = 16.0 + y2 * 219.0;
        a[yi] = uint(clamp(rnd(yo), 0.0, 255.0));
        precise float tu = su + fdiv(o2 - y2, 1.8556);
        su = tu;
        precise float tv = sv + fdiv(o0 - y2, 1.5748);
        sv = tv;
    }
    precise float cbv = 128.0 + fdiv(su, 4.0) * 224.0;
    precise float crv = 128.0 + fdiv(sv, 4.0) * 224.0;
    a[ysz + ci] = uint(clamp(rnd(cbv), 16.0, 240.0));
    a[ysz + csz + ci] = uint(clamp(rnd(crv), 16.0, 240.0));
}
"#;

// One box-filter pass down every column (running sum, edges repeat; the
// samples just past the radius count by f / 256), as videofx::blur_plane.
const K_BOXCOL: &str = r#"
layout(std430, binding = 0) readonly buffer S { uint s[]; };
layout(std430, binding = 1) writeonly buffer D { uint d[]; };
uniform int soff, doff, w, h, r, f, seg;
uint at(int x, int y) { return s[soff + clamp(y, 0, h - 1) * w + x]; }
void main() {
    // Each thread runs one stretch of `seg` rows of one column.
    int id = gid();
    int x = id % w, y0 = (id / w) * seg;
    if (y0 >= h) return;
    uint sum = 0u;
    for (int k = -r; k <= r; k++) sum += at(x, y0 + k);
    uint div = 256u * uint(2 * r + 1) + 2u * uint(f);
    for (int y = y0; y < min(y0 + seg, h); y++) {
        uint edge = f > 0 ? at(x, y - r - 1) + at(x, y + r + 1) : 0u;
        d[doff + y * w + x] = (sum * 256u + edge * uint(f) + div / 2u) / div;
        sum = sum + at(x, y + r + 1) - at(x, y - r);
    }
}
"#;

const K_TRANSPOSE: &str = r#"
layout(std430, binding = 0) readonly buffer S { uint s[]; };
layout(std430, binding = 1) writeonly buffer D { uint d[]; };
uniform int soff, doff, w, h;
void main() { int i = gid(); if (i >= w * h) return; int x = i % w, y = i / w; d[doff + x * h + y] = s[soff + i]; }
"#;

const K_SHARP: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer S { uint s[]; };
uniform int n;
uniform float amt;
void main() {
    int i = gid();
    if (i >= n) return;
    precise float v = float(a[i]);
    precise float dd = v - float(s[i]);
    precise float o = v + dd * amt;
    a[i] = uint(clamp(rnd(o), 0.0, 255.0));
}
"#;

// The mask's coverage of picture point (u, v), as compose::Mask::alpha.
const MASK: &str = r#"
float alpha_one(int mo, bool ell, float cx, float cy, float mw, float mh, float fe, bool inv, int n, float u, float v) {
    precise float hw = max(mw / 2.0, 1e-4);
    precise float hh = max(mh / 2.0, 1e-4);
    precise float d;
    if (n >= 3) {
        bool inside = false;
        precise float best = 3.4028235e38;
        for (int i = 0; i < n; i++) {
            int j = (i + 1) % n;
            float ax = P[mo + 8 + 2 * i], ay = P[mo + 9 + 2 * i];
            float bx = P[mo + 8 + 2 * j], by = P[mo + 9 + 2 * j];
            if ((ay > v) != (by > v)) {
                precise float num = (v - ay) * (bx - ax);
                precise float xc = ax + fdiv(num, by - ay);
                if (u < xc) inside = !inside;
            }
            precise float ex = bx - ax;
            precise float ey = by - ay;
            precise float dot = (u - ax) * ex + (v - ay) * ey;
            precise float len = max(ex * ex + ey * ey, 1e-12);
            precise float t = clamp(fdiv(dot, len), 0.0, 1.0);
            precise float dx = (u - ax) - t * ex;
            precise float dy = (v - ay) - t * ey;
            precise float dist = fsqrt(dx * dx + dy * dy);
            best = min(best, dist);
        }
        d = inside ? -best : best;
    } else if (ell) {
        precise float x = fdiv(u - cx, hw);
        precise float y = fdiv(v - cy, hh);
        precise float q = (fsqrt(x * x + y * y) - 1.0) * min(hw, hh);
        d = q;
    } else {
        precise float q = max(abs(u - cx) - hw, abs(v - cy) - hh);
        d = q;
    }
    precise float a;
    if (fe > 0.0) { precise float q = clamp(0.5 - fdiv(d, fe), 0.0, 1.0); a = q; } else { a = d <= 0.0 ? 1.0 : 0.0; }
    return inv ? 1.0 - a : a;
}
float mask_alpha(int mo, float u, float v) {
    int op = int(P[mo + 24]);
    bool ell = P[mo] != 0.0, inv = P[mo + 6] != 0.0;
    int n = int(P[mo + 7]);
    if (op == 0) return alpha_one(mo, ell, P[mo + 1], P[mo + 2], P[mo + 3], P[mo + 4], P[mo + 5], inv, n, u, v);
    float a = alpha_one(mo, ell, P[mo + 1], P[mo + 2], P[mo + 3], P[mo + 4], P[mo + 5], false, n, u, v);
    float b = alpha_one(mo, P[mo + 29] != 0.0, P[mo + 25], P[mo + 26], P[mo + 27], P[mo + 28], P[mo + 5], false, 0, u, v);
    precise float m = op == 1 ? max(a, b) : (op == 2 ? a * (1.0 - b) : min(a, b));
    return inv ? 1.0 - m : m;
}
"#;

// A grade inside a mask: graded `a` blended with the original by the mask.
const K_MASKMIX: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer O { uint o[]; };
layout(std430, binding = 2) readonly buffer Pm { float P[]; };
uniform int w, h, ysz, csz, cw, ch;
MASKFN
void main() {
    int i = gid();
    if (i >= ysz + 2 * csz) return;
    float u, v;
    if (i < ysz) {
        u = fdiv(float(i % w) + 0.5, float(w));
        v = fdiv(float(i / w) + 0.5, float(h));
    } else {
        int j = (i - ysz) % csz;
        u = fdiv(float(j % cw) + 0.5, float(cw));
        v = fdiv(float(j / cw) + 0.5, float(ch));
    }
    float al = mask_alpha(0, u, v);
    precise float ov = float(o[i]);
    precise float m = ov + (float(a[i]) - ov) * al;
    a[i] = u8s(rnd(m));
}
"#;

// One layer drawn over another (compose::composite_i420): placement, turn,
// crop, mask, chroma key, bilinear sampling, blend mode and opacity.
const K_COMP: &str = r#"
layout(std430, binding = 0) buffer D { uint dst[]; };
layout(std430, binding = 1) readonly buffer S { uint src[]; };
layout(std430, binding = 2) readonly buffer K { uint kt[]; };
layout(std430, binding = 3) readonly buffer Pm { float P[]; };
uniform int base, pw, ph, x0, y0, nx, ny, alpha, masked, keyed, blend, cw, chh, ysz, csz, plane;
MASKFN
float blend_ch(int mode, float d, float s) {
    precise float r;
    if (mode == 1) r = 1.0 - (1.0 - d) * (1.0 - s);
    else if (mode == 2) r = min(d + s, 1.0);
    else if (mode == 3) r = d * s;
    else if (mode == 4) r = d < 0.5 ? 2.0 * d * s : 1.0 - 2.0 * (1.0 - d) * (1.0 - s);
    else if (mode == 5) r = min(d, s);
    else if (mode == 6) r = max(d, s);
    else r = s;
    return r;
}
uint keyword(int ci) { return kt[src[ysz + ci] * 256u + src[ysz + csz + ci]]; }
float px(int xx, int yy) {
    if (keyed != 0 && plane > 0) {
        uint k = keyword(yy * pw + xx);
        return float(plane == 1 ? (k >> 16) & 255u : k >> 24);
    }
    return float(src[base + yy * pw + xx]);
}
void main() {
    int id = gid();
    if (id >= nx * ny) return;
    int x = x0 + id % nx, y = y0 + id / nx;
    precise float v = fdiv(float(y) + 0.5, float(ph));
    precise float u = fdiv(float(x) + 0.5, float(pw));
    float X = P[0], Y = P[1], sc = P[2];
    if (P[7] != 0.0) {
        float sn = P[8], cs = P[9], asp = P[10];
        precise float cx = 0.5 + X;
        precise float cy = 0.5 + Y;
        precise float dx = (u - cx) * asp;
        precise float dy = v - cy;
        precise float nu = cx + fdiv(dx * cs + dy * sn, asp);
        precise float nv = cy + (-dx * sn + dy * cs);
        u = nu;
        v = nv;
    }
    precise float su = fdiv((u - 0.5) - X, sc) + 0.5;
    precise float sv = fdiv((v - 0.5) - Y, sc) + 0.5;
    if (P[11] != 0.0) su = su + P[11] * (sv - 0.5);
    precise float rr = 1.0 - P[5];
    precise float rb = 1.0 - P[6];
    if (!(su >= P[3] && su < rr && sv >= P[4] && sv < rb)) return;
    uint a = uint(alpha);
    if (masked != 0) {
        precise float m = mask_alpha(16, su, sv) * 256.0;
        a = (a * uint(max(trunc(m), 0.0))) >> 8;
    }
    if (a == 0u) return;
    precise float fx = max(su * float(pw) - 0.5, 0.0);
    precise float fy = max(sv * float(ph) - 0.5, 0.0);
    int ix = min(int(fx), pw - 1), iy = min(int(fy), ph - 1);
    int jx = min(ix + 1, pw - 1), jy = min(iy + 1, ph - 1);
    precise float wx = fx - float(ix);
    precise float wy = fy - float(iy);
    precise float s = (px(ix, iy) * (1.0 - wx) + px(jx, iy) * wx) * (1.0 - wy) + (px(ix, jy) * (1.0 - wx) + px(jx, jy) * wx) * wy;
    if (keyed != 0) {
        int kx, ky;
        if (plane == 0) { kx = min(int(fx) / 2, cw - 1); ky = min(int(fy) / 2, chh - 1); } else { kx = ix; ky = iy; }
        a = (a * (keyword(ky * cw + kx) & 0xFFFFu)) >> 8;
    }
    if (a == 0u) return;
    int di = base + y * pw + x;
    uint d = dst[di];
    if (blend > 0) {
        precise float dv = float(d);
        if (plane == 0) {
            precise float a1 = clamp(fdiv(dv - 16.0, 219.0), 0.0, 1.0);
            precise float b1 = clamp(fdiv(s - 16.0, 219.0), 0.0, 1.0);
            precise float bv = blend_ch(blend, a1, b1);
            precise float o = 16.0 + clamp(bv, 0.0, 1.0) * 219.0;
            s = o;
        } else {
            precise float o = 128.0 + clamp((dv - 128.0) + (s - 128.0), -112.0, 112.0);
            s = o;
        }
    }
    dst[di] = ((uint(max(trunc(s), 0.0)) * a + d * (256u - a)) >> 8) & 255u;
}
"#;

// Transitions (transitions::blend_i420 with its `pick`), sample by sample.
const K_TRANS: &str = r#"
layout(std430, binding = 0) writeonly buffer O { uint o[]; };
layout(std430, binding = 1) readonly buffer A { uint ia[]; };
layout(std430, binding = 2) readonly buffer B { uint ib[]; };
uniform int kind, w, h, ysz, csz;
uniform float p;
// pick: mode 0 Mix(m), 1 A(qx, qy), 2 B(qx, qy), 3 Dip(wa, wb, wl, dip_lv), 4 AMix(qx, qy, m)
// dip_lv: 0 black, 1 white, 2 brand Base Black
int mode, qx, qy, dip_lv; float m, wa, wb, wl;
float smooth3(float e0, float e1, float x) {
    precise float t = clamp(fdiv(x - e0, e1 - e0), 0.0, 1.0);
    precise float r = t * t * (3.0 - 2.0 * t);
    return r;
}
float noise(uint n) {
    uint x = (n * 0x9E3779B9u) ^ 0x85EBCA6Bu;
    x ^= x >> 15;
    x = x * 0x2C1B3C6Du;
    x ^= x >> 12;
    return float(x & 0xFFFFu) / 65536.0;
}
void hard(bool inside) { mode = 0; m = inside ? 1.0 : 0.0; }
void dip(float a, float b, float l, int lv) { mode = 3; wa = a; wb = b; wl = l; dip_lv = lv; }
void pick(float x, float y, float W, float H) {
    precise float hw = W / 2.0;
    precise float hh = H / 2.0;
    if (kind == 1 || kind == 2 || kind == 36) {
        int lv = kind == 2 ? 1 : (kind == 36 ? 2 : 0);
        if (p < 0.5) { precise float k = p * 2.0; dip(1.0 - k, 0.0, k, lv); }
        else { precise float k = (p - 0.5) * 2.0; dip(0.0, k, 1.0 - k, lv); }
    } else if (kind == 3) { mode = 0; m = smooth3(0.2, 0.8, p); }
    else if (kind == 4) { precise float e = W * (1.0 - p); hard(x >= e); }
    else if (kind == 5) { precise float e = W * p; hard(x < e); }
    else if (kind == 6) { precise float e = H * (1.0 - p); hard(y >= e); }
    else if (kind == 7) { precise float e = H * p; hard(y < e); }
    else if (kind == 8) { precise float e = (1.0 - p) * 1.2 - 0.1; mode = 0; m = smooth3(e - 0.1, e + 0.1, fdiv(x, W)); }
    else if (kind == 9) { precise float e = p * 1.2 - 0.1; mode = 0; precise float q = 1.0 - smooth3(e - 0.1, e + 0.1, fdiv(x, W)); m = q; }
    else if (kind == 10) {
        const float TAU = 6.2831855;
        precise float a = atan(x - hw, -(y - hh));
        precise float s = a + TAU;
        if (s >= TAU) s = s - TAU;
        hard(fdiv(s, TAU) < p);
    } else if (kind >= 11 && kind <= 14) {
        int xi = int(x), yi = int(y), wi = int(W), hi = int(H);
        if (kind == 11) { int off = int(p * W); if (xi + off < wi) { mode = 1; qx = xi + off; qy = yi; } else { mode = 2; qx = xi + off - wi; qy = yi; } }
        else if (kind == 12) { int off = int(p * W); if (xi >= off) { mode = 1; qx = xi - off; qy = yi; } else { mode = 2; qx = xi + wi - off; qy = yi; } }
        else if (kind == 13) { int off = int(p * H); if (yi + off < hi) { mode = 1; qx = xi; qy = yi + off; } else { mode = 2; qx = xi; qy = yi + off - hi; } }
        else { int off = int(p * H); if (yi >= off) { mode = 1; qx = xi; qy = yi - off; } else { mode = 2; qx = xi; qy = yi + hi - off; } }
    } else if (kind == 15 || kind == 16) {
        precise float dx = x - hw;
        precise float dy = y - hh;
        precise float r = fdiv(fsqrt(dx * dx + dy * dy), fsqrt(W * W + H * H)) * 2.0;
        if (kind == 15) hard(r < p); else { precise float e = 1.0 - p; hard(r > e); }
    } else if (kind == 17) { precise float e = p * W / 2.0; hard(abs(x - hw) < e); }
    else if (kind == 18) { precise float e = (1.0 - p) * W / 2.0; hard(abs(x - hw) > e); }
    else if (kind == 19) { precise float ex = p * W / 2.0; precise float ey = p * H / 2.0; hard(abs(x - hw) < ex && abs(y - hh) < ey); }
    else if (kind == 20) {
        precise float dx = x - hw;
        precise float dy = y - hh;
        precise float r = fdiv(fsqrt(dx * dx + dy * dy), fsqrt(W * W + H * H) / 2.0);
        if (p < 0.5) { precise float e = 1.0 - 2.0 * p; bool ins = r < e; dip(ins ? 1.0 : 0.0, 0.0, ins ? 0.0 : 1.0, 0); }
        else { precise float e = 2.0 * p - 1.0; bool ins = r < e; dip(0.0, ins ? 1.0 : 0.0, ins ? 0.0 : 1.0, 0); }
    } else if (kind == 21) { precise float q = (fdiv(x, W) + fdiv(y, H)) / 2.0; hard(q < p); }
    else if (kind == 22) { precise float q = ((2.0 - fdiv(x, W)) - fdiv(y, H)) / 2.0; hard(q < p); }
    else if (kind == 23 || kind == 24) {
        float along = kind == 23 ? fdiv(x, W) : fdiv(y, H);
        float across = kind == 23 ? fdiv(y, H) : fdiv(x, W);
        precise float k = min(floor(across * 10.0), 9.0);
        precise float pk = clamp(fdiv(p - fdiv(k, 9.0) * 0.4, 0.6), 0.0, 1.0);
        precise float e = 1.0 - pk;
        hard(along >= e && pk > 0.0);
    } else if (kind == 25) {
        int off = int((1.0 - p) * W), xi = int(x);
        if (xi >= off) { mode = 2; qx = xi - off; qy = int(y); } else { mode = 1; qx = xi; qy = int(y); }
    } else if (kind == 26) {
        int off = int(p * W), xi = int(x);
        if (xi + off < int(W)) { mode = 1; qx = xi + off; qy = int(y); } else { mode = 2; qx = xi; qy = int(y); }
    } else if (kind == 27) {
        precise float sc = 1.0 - p;
        precise float d = x - hw;
        precise float e = sc * W / 2.0;
        if (sc > 0.0 && abs(d) < e) { mode = 1; precise float q = hw + fdiv(d, sc); qx = int(q); qy = int(y); } else { mode = 2; qx = int(x); qy = int(y); }
    } else if (kind == 28) {
        precise float sc = 1.0 - p;
        precise float d = y - hh;
        precise float e = sc * H / 2.0;
        if (sc > 0.0 && abs(d) < e) { mode = 1; qx = int(x); precise float q = hh + fdiv(d, sc); qy = int(q); } else { mode = 2; qx = int(x); qy = int(y); }
    } else if (kind == 29 || kind == 30) {
        float r = noise(uint(y / 2.0));
        precise float u = kind == 29 ? fdiv(x, W) : 1.0 - fdiv(x, W);
        precise float spread = 0.6;
        precise float e = (1.0 - p * (1.0 + spread)) + spread * r;
        mode = 0;
        m = smooth3(e - 0.04, e + 0.04, u);
    } else if (kind == 31) {
        hard(noise((uint(y) * 7919u) ^ (uint(x) * 104729u)) < p);
    } else if (kind == 32) {
        precise float bs = max(floor(1.0 + fdiv((1.0 - abs(2.0 * p - 1.0)) * W, 12.0)), 1.0);
        precise float bx = (floor(fdiv(x, bs)) + 0.5) * bs;
        precise float by = (floor(fdiv(y, bs)) + 0.5) * bs;
        if (bs <= 1.0) { mode = p < 0.5 ? 1 : 2; qx = int(x); qy = int(y); }
        else { mode = p < 0.5 ? 1 : 2; qx = int(bx); qy = int(by); }
    } else if (kind == 33) {
        precise float z = 1.0 + p;
        precise float zx = hw + fdiv(x - hw, z);
        precise float zy = hh + fdiv(y - hh, z);
        mode = 4; qx = int(zx); qy = int(zy); m = smooth3(0.0, 1.0, p);
    } else if (kind == 34 || kind == 35) {
        // Brand wipe / soft brand wipe: 0.47 px sideways per 1 px of height.
        const float SLANT = 0.47;
        precise float along = x - SLANT * y;
        precise float min_a = -SLANT * H;
        precise float max_a = W;
        precise float t = fdiv(along - min_a, max(max_a - min_a, 1.0));
        if (kind == 34) hard(t < p);
        else { precise float e = p * 1.2 - 0.1; mode = 0; m = 1.0 - smooth3(e - 0.08, e + 0.08, t); }
    } else { mode = 0; m = p; }
}
void main() {
    int i = gid();
    if (i >= ysz + 2 * csz) return;
    bool chroma = i >= ysz;
    int base = !chroma ? 0 : (i < ysz + csz ? ysz : ysz + csz);
    int pw = chroma ? w / 2 : w, ph = chroma ? h / 2 : h;
    int px = (i - base) % pw, py = (i - base) / pw;
    float sc = chroma ? 2.0 : 1.0;
    mode = 0; qx = 0; qy = 0; dip_lv = 0; m = 0.0; wa = 0.0; wb = 0.0; wl = 0.0;
    precise float x = (float(px) + 0.5) * sc;
    precise float y = (float(py) + 0.5) * sc;
    pick(x, y, float(w), float(h));
    int ax = min(int(max(trunc(float(qx) / sc), 0.0)), pw - 1), ay = min(int(max(trunc(float(qy) / sc), 0.0)), ph - 1);
    int qi = base + ay * pw + ax;
    float lv = chroma ? 128.0 : (dip_lv == 1 ? 235.0 : (dip_lv == 2 ? 30.0 : 16.0));
    precise float v;
    if (mode == 0) v = float(ia[i]) * (1.0 - m) + float(ib[i]) * m;
    else if (mode == 1) v = float(ia[qi]);
    else if (mode == 2) v = float(ib[qi]);
    else if (mode == 3) v = float(ia[i]) * wa + float(ib[i]) * wb + lv * wl;
    else v = float(ia[qi]) * (1.0 - m) + float(ib[i]) * m;
    o[i] = uint(clamp(rnd(v), 0.0, 255.0));
}
"#;

// A rendered title / caption patch (ARGB) laid on (design::blend_patch_i420).
const K_PATCH: &str = r#"
layout(std430, binding = 0) buffer A { uint a[]; };
layout(std430, binding = 1) readonly buffer Q { uint q[]; };
uniform int px0, py0, pw, ph, w, h, ysz, csz;
void main() {
    int id = gid();
    if (id >= pw * ph) return;
    int fx = px0 + id % pw, fy = py0 + id / pw;
    if (fx < 0 || fx >= w || fy < 0 || fy >= h) return;
    uint c = q[id];
    precise float al = fdiv(float(c >> 24), 255.0);
    if (al <= 0.0) return;
    float r = float((c >> 16) & 255u), g = float((c >> 8) & 255u), b = float(c & 255u);
    precise float yv = ((16.0 + 0.1826 * r) + 0.6142 * g) + 0.0620 * b;
    precise float uv = ((128.0 - 0.1006 * r) - 0.3386 * g) + 0.4392 * b;
    precise float vv = ((128.0 + 0.4392 * r) - 0.3989 * g) - 0.0403 * b;
    int i = fy * w + fx;
    precise float o = float(a[i]);
    precise float n = o + (yv - o) * al;
    a[i] = u8s(rnd(n));
    if (fx % 2 == 0 && fy % 2 == 0) {
        int ci = (fy / 2) * (w / 2) + fx / 2;
        precise float o1 = float(a[ysz + ci]);
        precise float n1 = o1 + (uv - o1) * al;
        a[ysz + ci] = u8s(rnd(n1));
        precise float o2 = float(a[ysz + csz + ci]);
        precise float n2 = o2 + (vv - o2) * al;
        a[ysz + csz + ci] = u8s(rnd(n2));
    }
}
"#;

const K_COPY: &str = r#"
layout(std430, binding = 0) readonly buffer S { uint s[]; };
layout(std430, binding = 1) writeonly buffer D { uint d[]; };
uniform int soff, doff, n;
void main() { int i = gid(); if (i >= n) return; d[doff + i] = s[soff + i]; }
"#;

const K_PACK: &str = r#"
layout(std430, binding = 0) readonly buffer A { uint a[]; };
layout(std430, binding = 1) writeonly buffer O { uint o[]; };
uniform int n;
void main() {
    int k = gid();
    if (k * 4 >= n) return;
    uint v = 0u;
    for (int j = 0; j < 4; j++) { int i = k * 4 + j; if (i < n) v |= (a[i] & 255u) << (8 * j); }
    o[k] = v;
}
"#;

static ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Preferences: whether exports use the card for their picture work.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether exports should try the card (the preference, and not TIEPHOID_NO_GPU_FX).
pub fn enabled() -> bool {
    ENABLED.load(std::sync::atomic::Ordering::Relaxed) && std::env::var_os("TIEPHOID_NO_GPU_FX").is_none()
}

/// The frames the export works on: the one being built, a layer for it, the
/// incoming side of a transition.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    Out,
    Layer,
    Incoming,
}

struct Progs {
    black: Prog,
    tab8: Prog,
    fit: Prog,
    pair: Prog,
    ww: Prog,
    lut: Prog,
    boxcol: Prog,
    transpose: Prog,
    sharp: Prog,
    maskmix: Prog,
    comp: Prog,
    trans: Prog,
    patch: Prog,
    pack: Prog,
    copy: Prog,
}

/// The uniform names a shader declares (`uniform int a, b;` lines).
fn uniforms(src: &str) -> Vec<String> {
    src.lines()
        .filter_map(|l| l.trim().strip_prefix("uniform "))
        .flat_map(|l| {
            let l = l.trim_end_matches(';');
            let names = l.split_once(' ').map_or("", |x| x.1);
            names.split(',').map(|n| n.trim().to_string()).collect::<Vec<_>>()
        })
        .collect()
}

/// A few tables kept on the card, newest last (pair tables are 512 KB).
struct Cache<K: PartialEq> {
    items: Vec<(K, Buf)>,
    cap: usize,
}

impl<K: PartialEq> Cache<K> {
    fn new(cap: usize) -> Self {
        Cache { items: Vec::new(), cap }
    }
    /// The buffer for `key`, made with `make` (uploaded) when it isn't held.
    fn get(&mut self, gl: &Gl, key: K, make: impl FnOnce() -> Vec<u32>) -> usize {
        if let Some(i) = self.items.iter().position(|x| x.0 == key) {
            return i;
        }
        let data = make();
        let b = gl.buffer(data.len());
        gl.upload(&b, 0, &data);
        if self.items.len() >= self.cap {
            let mut old = self.items.remove(0);
            gl.free(&mut old.1);
        }
        self.items.push((key, b));
        self.items.len() - 1
    }
}

pub struct GpuFx {
    gl: Gl,
    p: Progs,
    pub w: usize,
    pub h: usize,
    /// Out, Layer, Incoming (w * h * 3 / 2 words each).
    frames: [Buf; 3],
    /// A copy (the original under a mask, the outgoing side of a transition).
    scratch: Buf,
    /// Blur work planes and the sharpen copy (w * h words).
    t1: Buf,
    t2: Buf,
    soft: Buf,
    /// The decoded frame going up, the packed frame coming back.
    up: Buf,
    packed: Buf,
    /// Where the packed frame is read from (mapped), when the driver has it.
    rb: Option<ReadBuf>,
    /// Where decoded frames are written (mapped; a ring used from `ring_at`,
    /// emptied when a frame is read back).
    wb: Option<WriteBuf>,
    ring_at: usize,
    /// Small per-use tables / parameters, patches, the LUT.
    tab: Buf,
    params: Buf,
    patch: Buf,
    lut: Buf,
    lut_path: String,
    pairs: Cache<[u32; 8]>,
    keys: Cache<[u32; 5]>,
}

impl Drop for GpuFx {
    fn drop(&mut self) {
        let gl = &self.gl;
        for b in self.frames.iter_mut().chain([&mut self.scratch, &mut self.t1, &mut self.t2, &mut self.soft, &mut self.up, &mut self.packed, &mut self.tab, &mut self.params, &mut self.patch, &mut self.lut]) {
            gl.free(b);
        }
        if let Some(rb) = &mut self.rb {
            gl.free(&mut rb.buf);
        }
        if let Some(wb) = &mut self.wb {
            gl.free(&mut wb.buf);
        }
        for (_, b) in self.pairs.items.iter_mut() {
            gl.free(b);
        }
        for (_, b) in self.keys.items.iter_mut() {
            gl.free(b);
        }
    }
}

/// The mask's settings as the shader reads them (30 floats).
fn mask_params(m: &Mask) -> [f32; 30] {
    let mut p = [0f32; 30];
    p[0] = m.ellipse as u8 as f32;
    p[1] = m.cx;
    p[2] = m.cy;
    p[3] = m.w;
    p[4] = m.h;
    p[5] = m.feather;
    p[6] = m.invert as u8 as f32;
    p[7] = m.n.min(8) as f32;
    for (k, (x, y)) in m.pts.iter().enumerate() {
        p[8 + 2 * k] = *x;
        p[9 + 2 * k] = *y;
    }
    let (op, cx, cy, w, h, e) = m.second;
    p[24] = op as f32;
    p[25] = cx;
    p[26] = cy;
    p[27] = w;
    p[28] = h;
    p[29] = e as u8 as f32;
    p
}

/// The whole part of a blur radius and the outer samples' weight out of 256
/// (as videofx::blur_plane); None = no blur.
fn blur_parts(r: f32) -> Option<(usize, u32)> {
    let r = r.max(0.0);
    let (mut r0, mut f) = (r.floor() as usize, ((r - r.floor()) * 256.0).round() as u32);
    if f >= 256 {
        (r0, f) = (r0 + 1, 0);
    }
    (r0 > 0 || f > 0).then_some((r0, f))
}

impl GpuFx {
    /// The shaders built for w x h frames (an OpenGL 4.3 context on this thread).
    pub fn new(w: usize, h: usize) -> Result<GpuFx, String> {
        if w < 2 || h < 2 {
            return Err("frame too small".into());
        }
        let gl = Gl::new()?;
        let mk = |k: &str| -> Result<Prog, String> {
            let src = format!("{HEAD}{}", k.replace("MASKFN", MASK));
            let names = uniforms(&src);
            let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
            gl.program(&src, &refs)
        };
        let p = Progs {
            black: mk(K_BLACK)?,
            tab8: mk(K_TAB8)?,
            fit: mk(K_FIT)?,
            pair: mk(K_PAIR)?,
            ww: mk(K_WW)?,
            lut: mk(K_LUT)?,
            boxcol: mk(K_BOXCOL)?,
            transpose: mk(K_TRANSPOSE)?,
            sharp: mk(K_SHARP)?,
            maskmix: mk(K_MASKMIX)?,
            comp: mk(K_COMP)?,
            trans: mk(K_TRANS)?,
            patch: mk(K_PATCH)?,
            pack: mk(K_PACK)?,
            copy: mk(K_COPY)?,
        };
        let n = w * h * 3 / 2;
        let frames = [gl.buffer_local(n), gl.buffer_local(n), gl.buffer_local(n)];
        let (scratch, t1, t2, soft) = (gl.buffer_local(n), gl.buffer_local(w * h), gl.buffer_local(w * h), gl.buffer_local(w * h));
        let (up, packed) = (gl.buffer(n), gl.buffer_local(n.div_ceil(4)));
        let rb = gl.read_buffer(n.div_ceil(4));
        // Room for a few decoded frames of 16-bit samples (with padding).
        let wb = gl.write_buffer(n * 2 + w * h);
        let (tab, params, patch, lut) = (gl.buffer(4096), gl.buffer(64), gl.buffer(1024), gl.buffer(3));
        Ok(GpuFx { gl, p, w, h, frames, scratch, t1, t2, soft, up, packed, rb, wb, ring_at: 0, tab, params, patch, lut, lut_path: String::new(), pairs: Cache::new(8), keys: Cache::new(4) })
    }

    /// What the card is (for the log).
    pub fn renderer(&self) -> &str {
        &self.gl.renderer
    }

    fn f(&self, s: Slot) -> &Buf {
        &self.frames[s as usize]
    }

    fn sizes(&self) -> (usize, usize, usize) {
        let (w, h) = (self.w, self.h);
        (w * h, (w / 2) * (h / 2), (w / 2).max(1))
    }

    fn run(&self, p: &Prog, bufs: &[&Buf], ints: &[(&str, i32)], floats: &[(&str, f32)], n: usize) {
        if n > 0 {
            self.gl.run(p, bufs, ints, floats, Gl::groups(n));
        }
    }

    /// `n` words from `src` to `dst` (a shader: the driver's buffer copy is slow).
    fn copy(&self, src: &Buf, soff: usize, dst: &Buf, doff: usize, n: usize) {
        self.run(&self.p.copy, &[src, dst], &[("soff", soff as i32), ("doff", doff as i32), ("n", n as i32)], &[], n);
    }

    fn table(&mut self, data: &[u32]) {
        self.gl.ensure(&mut self.tab, data.len());
        self.gl.upload(&self.tab, 0, data);
    }

    /// Fills slot `s` with black.
    pub fn black(&self, s: Slot) {
        let n = self.w * self.h * 3 / 2;
        self.run(&self.p.black, &[self.f(s)], &[("n", n as i32), ("ysz", (self.w * self.h) as i32)], &[], n);
    }

    /// A 256-entry table applied to `n` samples of slot `s` from `off`.
    fn tab8(&mut self, s: Slot, off: usize, n: usize, t: &[u8; 256]) {
        let words: Vec<u32> = t.iter().map(|v| *v as u32).collect();
        self.table(&words);
        self.run(&self.p.tab8, &[self.f(s), &self.tab], &[("off", off as i32), ("n", n as i32), ("toff", 0)], &[], n);
    }

    /// export::draw_fit on the card: `f` scaled to fit (or fill) slot `s`.
    pub fn draw_fit(&mut self, f: &Frame, s: Slot, fill: bool) {
        let (w, h) = (self.w, self.h);
        let (fw, fh) = (f.width.max(1), f.height.max(1));
        let (cx, cy, cw, ch) = if !fill {
            (0, 0, fw, fh)
        } else if fw * h > fh * w {
            let cw = (fh * w / h).clamp(2, fw) & !1;
            (((fw - cw) / 2) & !1, 0, cw, fh)
        } else {
            let ch = (fw * h / w).clamp(2, fh) & !1;
            (0, ((fh - ch) / 2) & !1, fw, ch)
        };
        let (dw, dh) = if fill { (w, h) } else if fw * h > fh * w { (w, (w * fh / fw) & !1) } else { ((h * fw / fh) & !1, h) };
        let (ox, oy) = (((w - dw) / 2) & !1, ((h - dh) / 2) & !1);
        if dw != w || dh != h {
            self.black(s);
        }
        // The frame's planes go up as they are, each from an even sample:
        // into the mapped ring when it fits (shaders read it there), else
        // through a plain upload.
        let mut offs = [0usize; 3];
        let mut words = 0usize;
        for (k, pl) in f.planes.iter().take(3).enumerate() {
            offs[k] = words * 2;
            words += pl.data.len().div_ceil(2);
        }
        let ring = self.wb.as_ref().map_or(0, |b| b.buf.len);
        let mapped = words <= ring;
        if mapped {
            if self.ring_at + words > ring {
                // Full: wait for the card to finish with what's there.
                self.gl.finish();
                self.ring_at = 0;
            }
            let at = self.ring_at;
            for o in offs.iter_mut() {
                *o += at * 2;
            }
            let base = self.wb.as_ref().unwrap().ptr as usize;
            std::thread::scope(|sc| {
                for (pl, o) in f.planes.iter().take(3).zip(offs) {
                    // A few threads per plane (write-combined memory takes plain stores well).
                    let d = pl.data.as_slice();
                    let parts = (d.len() / (1 << 19)).clamp(1, 4);
                    let step = d.len().div_ceil(parts).max(1);
                    for (k, part) in d.chunks(step).enumerate() {
                        let dst = base + (o + k * step) * 2;
                        // SAFETY: source and destination lengths match; regions do not overlap; mapping/buffers stay alive for the copy.
                        sc.spawn(move || unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), dst as *mut u16, part.len()) });
                    }
                }
            });
            self.ring_at += words;
        } else {
            self.gl.ensure(&mut self.up, words);
            for (k, pl) in f.planes.iter().take(3).enumerate() {
                self.gl.upload(&self.up, offs[k] / 2, &pl.data);
            }
        }
        let shift = f.bit_depth.saturating_sub(8) as i32;
        let planes = [(0usize, w, ox, oy, dw, dh), (w * h, w / 2, ox / 2, oy / 2, dw / 2, dh / 2), (w * h + (w / 2) * (h / 2), w / 2, ox / 2, oy / 2, dw / 2, dh / 2)];
        for (pi, &(base, stride, x0, y0, pw, ph)) in planes.iter().enumerate() {
            let Some(src) = f.planes.get(pi) else { continue };
            if pw == 0 || ph == 0 {
                continue;
            }
            // Chroma planes as the frame has them: halved for 4:2:0, full width for 4:4:4 / 4:4:0, full height for 4:2:2 / 4:4:4.
            let (csx, csy) = (f.sub_x as usize, f.sub_y as usize);
            let (sw, sh) = if pi == 0 { (fw, fh) } else { ((fw + csx) >> csx, (fh + csy) >> csy) };
            let (sw, sh) = (sw.min(src.width).max(1), sh.min(src.height).max(1));
            let (ox_s, oy_s, sw, sh) = if pi == 0 { (cx, cy, cw.min(sw), ch.min(sh)) } else { (cx >> csx, cy >> csy, (cw >> csx).min(sw).max(1), (ch >> csy).min(sh).max(1)) };
            let same = sw == pw && sh == ph && ox_s == 0 && oy_s == 0;
            if !same {
                let mut t = Vec::with_capacity(3 * (pw + ph));
                for x in 0..pw {
                    let fx = (((x as u64 * 2 + 1) * sw as u64 * 65536) / (pw as u64 * 2)).saturating_sub(32768);
                    let x0s = ((fx >> 16) as usize).min(sw - 1) + ox_s;
                    t.extend([x0s as u32, (x0s + 1).min(ox_s + sw - 1) as u32, (fx & 0xFFFF) as u32]);
                }
                for y in 0..ph {
                    let fy = (((y as u64 * 2 + 1) * sh as u64 * 65536) / (ph as u64 * 2)).saturating_sub(32768);
                    let y0s = ((fy >> 16) as usize).min(sh - 1) + oy_s;
                    t.extend([y0s as u32, (y0s + 1).min(oy_s + sh - 1) as u32, (fy & 0xFFFF) as u32]);
                }
                self.table(&t);
            }
            let ints = [("base", base as i32), ("stride", stride as i32), ("x0", x0 as i32), ("y0", y0 as i32), ("pw", pw as i32), ("ph", ph as i32), ("soff", offs[pi] as i32), ("sstride", src.stride as i32), ("shift", shift), ("same", same as i32), ("tyoff", 3 * pw as i32)];
            let src_buf = if mapped { &self.wb.as_ref().unwrap().buf } else { &self.up };
            self.run(&self.p.fit, &[self.f(s), src_buf, &self.tab], &ints, &[], pw * ph);
        }
    }

    /// Box blur of a plane of `b` (at `base`, pw x ph), radius `r`, three
    /// passes of rows then columns (videofx::blur_plane).
    fn blur_plane(&self, b: &Buf, base: usize, pw: usize, ph: usize, r: f32) {
        let Some((r0, f)) = blur_parts(r) else { return };
        if pw == 0 || ph == 0 {
            return;
        }
        let (r0, f) = (r0 as i32, f as i32);
        let (pwi, phi) = (pw as i32, ph as i32);
        let tr = |src: &Buf, soff: usize, dst: &Buf, w: i32, h: i32| self.run(&self.p.transpose, &[src, dst], &[("soff", soff as i32), ("doff", 0), ("w", w), ("h", h)], &[], (w * h) as usize);
        // Stretches long against the radius (each starts with a 2r + 1 sum).
        let seg = (4 * r0 + 32).max(64);
        let bx = |src: &Buf, soff: usize, dst: &Buf, doff: usize, w: i32, h: i32| self.run(&self.p.boxcol, &[src, dst], &[("soff", soff as i32), ("doff", doff as i32), ("w", w), ("h", h), ("r", r0), ("f", f), ("seg", seg)], &[], (w * ((h + seg - 1) / seg)) as usize);
        for _ in 0..3 {
            tr(b, base, &self.t1, pwi, phi);
            bx(&self.t1, 0, &self.t2, 0, phi, pwi);
            tr(&self.t2, 0, &self.t1, phi, pwi);
            bx(&self.t1, 0, b, base, pwi, phi);
        }
    }

    /// videofx::apply_i420 on slot `s`.
    pub fn fx(&mut self, fx: &VideoFx, s: Slot) {
        if fx.is_empty() {
            return;
        }
        let (w, h) = (self.w, self.h);
        let (ysz, csz, cw) = self.sizes();
        let n = ysz + 2 * csz;
        if let Some(m) = fx.mask {
            self.copy(self.f(s), 0, &self.scratch, 0, n);
            self.fx(&VideoFx { mask: None, ..fx.clone() }, s);
            let mp = mask_params(&m);
            self.gl.upload(&self.params, 0, &mp);
            let ints = [("w", w as i32), ("h", h as i32), ("ysz", ysz as i32), ("csz", csz as i32), ("cw", (w / 2) as i32), ("ch", (h / 2) as i32)];
            self.run(&self.p.maskmix, &[self.f(s), &self.scratch, &self.params], &ints, &[], n);
            return;
        }
        let scale = w as f32 / 1920.0;
        if fx.blur > 0.0 {
            let r = fx.blur * scale;
            let b = self.f(s);
            self.blur_plane(b, 0, w, h, r);
            self.blur_plane(b, ysz, w / 2, h / 2, r / 2.0);
            self.blur_plane(b, ysz + csz, w / 2, h / 2, r / 2.0);
        }
        if fx.sharpen > 0.0 {
            self.copy(self.f(s), 0, &self.soft, 0, ysz);
            self.blur_plane(&self.soft, 0, w, h, (2.0 * scale).round().max(1.0));
            self.run(&self.p.sharp, &[self.f(s), &self.soft], &[("n", ysz as i32)], &[("amt", fx.sharpen)], ysz);
        }
        if super::videofx::tone_on(fx) {
            let t = super::videofx::tone_table(fx);
            self.tab8(s, 0, ysz, &t);
        }
        let dims = [("ysz", ysz as i32), ("csz", csz as i32), ("cw", cw as i32), ("w", w as i32), ("h", h as i32)];
        if super::videofx::pair_on(fx) {
            let q = fx.qual.map(f32::to_bits);
            let key = [fx.saturation.to_bits(), fx.vibrance.to_bits(), q[0], q[1], q[2], q[3], q[4], q[5]];
            let i = self.pairs.get(&self.gl, key, || super::videofx::pair_table(fx));
            self.run(&self.p.pair, &[self.f(s), &self.pairs.items[i].1], &dims, &[], csz);
        }
        let (t, wheels, warm) = super::videofx::wheel_warm_table(fx);
        if wheels || warm {
            self.table(&t);
            let mut ints = dims.to_vec();
            ints.extend([("wheels", wheels as i32), ("warm", warm as i32)]);
            self.run(&self.p.ww, &[self.f(s), &self.tab], &ints, &[], csz);
        }
        if let Some(lut) = (!fx.lut.is_empty() && fx.lut_mix > 0.0).then(|| super::lut::get(&fx.lut)).flatten() {
            let (size, three, data, mn, mx) = lut.raw();
            if self.lut_path != fx.lut {
                let flat: Vec<f32> = data.iter().flat_map(|c| c.iter().copied()).collect();
                self.gl.ensure(&mut self.lut, flat.len());
                self.gl.upload(&self.lut, 0, &flat);
                self.lut_path = fx.lut.clone();
            }
            let ints = [("ysz", ysz as i32), ("csz", csz as i32), ("cw", (w / 2) as i32), ("ch", (h / 2) as i32), ("w", w as i32), ("n", size as i32), ("three", three as i32)];
            let floats = [("mixv", fx.lut_mix.clamp(0.0, 1.0)), ("mn0", mn[0]), ("mn1", mn[1]), ("mn2", mn[2]), ("mx0", mx[0]), ("mx1", mx[1]), ("mx2", mx[2])];
            self.run(&self.p.lut, &[self.f(s), &self.lut], &ints, &floats, (w / 2) * (h / 2));
        }
    }

    /// transitions::fade_i420 on slot `s`.
    pub fn fade(&mut self, s: Slot, black: f32) {
        let (ysz, csz, _) = self.sizes();
        let (ly, lc) = super::transitions::fade_tables(black);
        self.tab8(s, 0, ysz, &ly);
        self.tab8(s, ysz, 2 * csz, &lc);
    }

    /// transitions::blend_i420: `a` becomes the transition `kind` at `p` toward `b`.
    pub fn transition(&mut self, kind: &str, p: f32, a: Slot, b: Slot) {
        let (ysz, csz, _) = self.sizes();
        let n = ysz + 2 * csz;
        self.copy(self.f(a), 0, &self.scratch, 0, n);
        let ints = [("kind", super::transitions::kind_index(kind)), ("w", self.w as i32), ("h", self.h as i32), ("ysz", ysz as i32), ("csz", csz as i32)];
        self.run(&self.p.trans, &[self.f(a), &self.scratch, self.f(b)], &ints, &[("p", p)], n);
    }

    /// compose::composite_i420: slot `src` drawn over `dst` with `xf`.
    pub fn composite(&mut self, dst: Slot, src: Slot, xf: &Transform) {
        if xf.opacity <= 0.0 {
            return;
        }
        let (w, h) = (self.w, self.h);
        let (ysz, csz, _) = self.sizes();
        let a = (xf.opacity.clamp(0.0, 1.0) * 256.0) as u32;
        let aspect = w as f32 / h.max(1) as f32;
        let r = xf.bounds(aspect);
        let mut prm = [0f32; 46];
        prm[0] = xf.x;
        prm[1] = xf.y;
        prm[2] = xf.scale;
        prm[3..7].copy_from_slice(&xf.crop);
        if xf.rot != 0.0 {
            let (sn, cs) = xf.rot.to_radians().sin_cos();
            prm[7] = 1.0;
            prm[8] = sn;
            prm[9] = cs;
        }
        prm[10] = aspect;
        prm[11] = xf.shear;
        if let Some(m) = &xf.mask {
            prm[16..46].copy_from_slice(&mask_params(m));
        }
        self.gl.upload(&self.params, 0, &prm);
        let ki = xf.key.map(|k: ChromaKey| {
            let key = [k.dir[0].to_bits(), k.dir[1].to_bits(), k.tol.to_bits(), k.soft.to_bits(), k.spill.to_bits()];
            self.keys.get(&self.gl, key, || key_table(&k))
        });
        let (cw, chh) = ((w / 2).max(1), (h / 2).max(1));
        for (plane, (base, pw, ph)) in [(0, w, h), (ysz, w / 2, h / 2), (ysz + csz, w / 2, h / 2)].into_iter().enumerate() {
            if pw == 0 || ph == 0 {
                continue;
            }
            let (x0, x1) = (((r[0] * pw as f32).floor().max(0.0)) as usize, ((r[2] * pw as f32).ceil().min(pw as f32)) as usize);
            let (y0, y1) = (((r[1] * ph as f32).floor().max(0.0)) as usize, ((r[3] * ph as f32).ceil().min(ph as f32)) as usize);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let (nx, ny) = (x1 - x0, y1 - y0);
            let ints = [
                ("base", base as i32),
                ("pw", pw as i32),
                ("ph", ph as i32),
                ("x0", x0 as i32),
                ("y0", y0 as i32),
                ("nx", nx as i32),
                ("ny", ny as i32),
                ("alpha", a as i32),
                ("masked", xf.mask.is_some() as i32),
                ("keyed", ki.is_some() as i32),
                ("blend", xf.blend as i32),
                ("cw", cw as i32),
                ("chh", chh as i32),
                ("ysz", ysz as i32),
                ("csz", csz as i32),
                ("plane", plane as i32),
            ];
            let kb = ki.map_or(&self.tab, |i| &self.keys.items[i].1);
            self.run(&self.p.comp, &[self.f(dst), self.f(src), kb, &self.params], &ints, &[], nx * ny);
        }
    }

    /// design::blend_patch_i420 on slot `s`.
    pub fn patch(&mut self, s: Slot, p: &super::design::Patch) {
        if p.w <= 0 || p.h <= 0 || p.px.is_empty() {
            return;
        }
        let (ysz, csz, _) = self.sizes();
        self.gl.ensure(&mut self.patch, p.px.len());
        self.gl.upload(&self.patch, 0, &p.px);
        let ints = [("px0", p.x), ("py0", p.y), ("pw", p.w), ("ph", p.h), ("w", self.w as i32), ("h", self.h as i32), ("ysz", ysz as i32), ("csz", csz as i32)];
        self.run(&self.p.patch, &[self.f(s), &self.patch], &ints, &[], (p.w * p.h) as usize);
    }

    /// Slot `s` back as bytes (w * h * 3 / 2, planar 4:2:0).
    pub fn read(&mut self, s: Slot, out: &mut [u8]) {
        let n = (self.w * self.h * 3 / 2).min(out.len());
        let dst = self.rb.as_ref().map_or(&self.packed, |r| &r.buf);
        self.run(&self.p.pack, &[self.f(s), dst], &[("n", n as i32)], &[], n.div_ceil(4));
        match &self.rb {
            Some(rb) => self.gl.read_mapped(rb, &mut out[..n]),
            None => self.gl.download_bytes(&self.packed, &mut out[..n]),
        }
        // (The card is done with everything uploaded so far.)
        self.ring_at = 0;
    }

    /// Puts bytes (planar 4:2:0) into slot `s` (tests).
    #[cfg(test)]
    fn write(&self, s: Slot, data: &[u8]) {
        let words: Vec<u32> = data.iter().map(|v| *v as u32).collect();
        self.gl.upload(self.f(s), 0, &words);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::compose::{composite_i420, Mask};
    use crate::app::videofx::apply_i420;

    /// A steady pseudo-random picture with soft areas and edges (so blurs,
    /// keys and masks all have something to do).
    fn picture(w: usize, h: usize, seed: u32) -> Vec<u8> {
        let mut s = seed.wrapping_mul(2654435761).max(1);
        let mut rnd = move || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let ysz = w * h;
        let (cw, ch) = (w / 2, h / 2);
        let mut v = vec![0u8; ysz + 2 * cw * ch];
        for y in 0..h {
            for x in 0..w {
                let base = ((x * 7 + y * 3) % 220) as u32 + 16;
                v[y * w + x] = (base + rnd() % 24).min(255) as u8;
            }
        }
        for i in 0..cw * ch {
            let (x, y) = (i % cw, i / cw);
            // Some green-screen colour on the left, warm on the right, noise.
            let (cb, cr) = if x < cw / 3 { (54, 34) } else if x > cw * 2 / 3 { (100, 170) } else { (128, 128) };
            v[ysz + i] = (cb + (rnd() % 30) as i32 - 15 + (y % 5) as i32).clamp(0, 255) as u8;
            v[ysz + cw * ch + i] = (cr + (rnd() % 30) as i32 - 15).clamp(0, 255) as u8;
        }
        v
    }

    /// (samples that differ, the largest difference).
    fn diff(a: &[u8], b: &[u8]) -> (usize, i32) {
        a.iter().zip(b).fold((0, 0), |(n, m), (x, y)| {
            let d = (*x as i32 - *y as i32).abs();
            (n + (d > 0) as usize, m.max(d))
        })
    }

    fn gpu(w: usize, h: usize) -> Option<GpuFx> {
        match GpuFx::new(w, h) {
            Ok(g) => Some(g),
            Err(e) => {
                eprintln!("no GPU effects here ({e}): skipped");
                None
            }
        }
    }

    fn check(name: &str, cpu: &[u8], gpu: &[u8], exact: bool) {
        let (n, m) = diff(cpu, gpu);
        eprintln!("{name}: {n} of {} samples differ (most {m})", cpu.len());
        if exact {
            assert_eq!(n, 0, "{name}: GPU must match the CPU exactly");
        } else {
            assert!(n * 200 <= cpu.len(), "{name}: {n} differ, most by {m}");
        }
    }

    /// Every grade setting, the blur and sharpen, a LUT and a masked grade:
    /// the card's frame is the CPU's.
    #[test]
    fn effects_match_the_cpu() {
        let (w, h) = (322, 182);
        let Some(mut g) = gpu(w, h) else { return };
        eprintln!("{}", g.renderer());
        let d = std::env::temp_dir().join(format!("tie-gpufx-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let cube = d.join("t.cube");
        let mut t = String::from("LUT_3D_SIZE 3\n");
        for b in 0..3 {
            for gg in 0..3 {
                for r in 0..3 {
                    t += &format!("{} {} {}\n", (r as f32 / 2.0).powf(0.8), gg as f32 / 2.0 * 0.9 + 0.05, 1.0 - (b as f32 / 2.0) * 0.7);
                }
            }
        }
        std::fs::write(&cube, t).unwrap();
        let base = VideoFx::default();
        let cases: Vec<(&str, VideoFx)> = vec![
            ("tone", VideoFx { brightness: 0.1, contrast: 1.3, shadows: 0.4, highlights: -0.3, blacks: 0.2, whites: -0.1, lift: 0.1, gamma: 1.3, gain: 0.9, curve: [0.0, 0.2, 0.5, 0.8, 1.0], ..base.clone() }),
            ("saturation", VideoFx { saturation: 1.6, ..base.clone() }),
            ("vibrance", VideoFx { vibrance: 0.7, saturation: 0.8, ..base.clone() }),
            ("qualifier", VideoFx { qual: [200.0, 60.0, 40.0, -0.5, 0.1, 0.1], ..base.clone() }),
            ("wheels+warmth", VideoFx { wheels: [0.5, -0.3, 0.2, 0.4, -0.6, 0.1], warmth: 0.4, tint: -0.2, ..base.clone() }),
            ("blur", VideoFx { blur: 9.37, ..base.clone() }),
            ("sharpen", VideoFx { sharpen: 1.2, ..base.clone() }),
            ("lut", VideoFx { lut: cube.to_string_lossy().into_owned(), lut_mix: 0.8, ..base.clone() }),
            ("masked grade", VideoFx { brightness: 0.2, saturation: 0.3, mask: Some(Mask { feather: 0.1, ..Mask::new(true) }), ..base.clone() }),
            ("path mask", VideoFx { blur: 4.0, mask: Some(Mask { feather: 0.05, ..Mask::path() }), ..base.clone() }),
            ("everything", VideoFx { brightness: -0.05, contrast: 1.1, saturation: 1.2, vibrance: 0.3, blur: 2.5, sharpen: 0.5, warmth: -0.3, qual: [30.0, 50.0, -20.0, 0.3, -0.05, 0.08], wheels: [0.2; 6], lut: cube.to_string_lossy().into_owned(), lut_mix: 0.5, ..base.clone() }),
        ];
        for (name, fx) in cases {
            let src = picture(w, h, 7);
            let mut cpu = src.clone();
            apply_i420(&fx, &mut cpu, w, h);
            g.write(Slot::Out, &src);
            g.fx(&fx, Slot::Out);
            let mut out = vec![0u8; src.len()];
            g.read(Slot::Out, &mut out);
            check(name, &cpu, &out, true);
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Placement, turning, crop, masks, keying and every blend mode.
    #[test]
    fn compositing_matches_the_cpu() {
        let (w, h) = (256, 144);
        let Some(mut g) = gpu(w, h) else { return };
        let base = Transform::default();
        let cases: Vec<(&str, Transform)> = vec![
            ("picture in picture", Transform { x: 0.25, y: -0.2, scale: 0.4, ..base }),
            ("turned and cropped", Transform { rot: 17.0, scale: 0.7, crop: [0.1, 0.05, 0.0, 0.2], opacity: 0.8, ..base }),
            ("masked", Transform { scale: 0.9, mask: Some(Mask { feather: 0.08, ..Mask::new(true) }), ..base }),
            ("second shape", Transform { mask: Some(Mask { second: (2, 0.5, 0.5, 0.2, 0.2, false), ..Mask::new(false) }), ..base }),
            ("green screen", Transform { key: Some(ChromaKey::green()), ..base }),
            ("screen", Transform { blend: 1, opacity: 0.7, ..base }),
            ("add", Transform { blend: 2, ..base }),
            ("multiply", Transform { blend: 3, ..base }),
            ("overlay", Transform { blend: 4, ..base }),
            ("darken", Transform { blend: 5, ..base }),
            ("lighten", Transform { blend: 6, x: 0.1, ..base }),
        ];
        for (name, xf) in cases {
            let (dst, src) = (picture(w, h, 3), picture(w, h, 11));
            let mut cpu = dst.clone();
            composite_i420(&mut cpu, &src, &xf, w, h);
            g.write(Slot::Out, &dst);
            g.write(Slot::Layer, &src);
            g.composite(Slot::Out, Slot::Layer, &xf);
            let mut out = vec![0u8; dst.len()];
            g.read(Slot::Out, &mut out);
            check(name, &cpu, &out, true);
        }
    }

    /// Every transition at a few points, and fades.
    #[test]
    fn transitions_match_the_cpu() {
        let (w, h) = (192, 108);
        let Some(mut g) = gpu(w, h) else { return };
        let kinds = ["dissolve", "dip_black", "dip_white", "dissolve_fast", "wipe_left", "wipe_right", "wipe_up", "wipe_down", "soft_left", "soft_right", "clock", "slide_left", "slide_right", "slide_up", "slide_down", "iris_open", "iris_close", "doors_open", "doors_close", "box", "circle_crop", "diag_tl", "diag_br", "slices_left", "slices_up", "cover_left", "reveal_left", "squeeze_h", "squeeze_v", "wind_left", "wind_right", "grain", "pixelize", "zoom_in", "wipe_slant", "soft_slant", "dip_brand"];
        for kind in kinds {
            for p in [0.13f32, 0.5, 0.77] {
                let (a, b) = (picture(w, h, 5), picture(w, h, 9));
                let mut cpu = a.clone();
                crate::app::transitions::blend_i420(kind, p, &mut cpu, &b, w, h);
                g.write(Slot::Out, &a);
                g.write(Slot::Incoming, &b);
                g.transition(kind, p, Slot::Out, Slot::Incoming);
                let mut out = vec![0u8; a.len()];
                g.read(Slot::Out, &mut out);
                // The clock's angle comes from the driver's atan: a few edge samples may differ.
                let (n, m) = diff(&cpu, &out);
                if kind == "clock" {
                    if n > 0 {
                        eprintln!("clock at {p}: {n} edge samples differ");
                    }
                    assert!(n * 200 <= cpu.len(), "{kind} {p}: {n} differ (most {m})");
                } else {
                    assert!(n == 0, "{kind} at {p}: {n} samples differ (most {m})");
                }
            }
        }
        let a = picture(w, h, 4);
        let mut cpu = a.clone();
        crate::app::transitions::fade_i420(&mut cpu, w, h, 0.37);
        g.write(Slot::Out, &a);
        g.fade(Slot::Out, 0.37);
        let mut out = vec![0u8; a.len()];
        g.read(Slot::Out, &mut out);
        check("fade", &cpu, &out, true);
    }

    /// Decoded frames scaled (fit with bars, fill with a crop, 1:1, 10-bit) and
    /// a title patch laid on.
    #[test]
    fn scaling_and_titles_match_the_cpu() {
        use crate::media::av1_decode::Plane;
        let (w, h) = (320, 180);
        let Some(mut g) = gpu(w, h) else { return };
        let frame = |fw: usize, fh: usize, bd: u8, seed: u32| -> Frame {
            let pic = picture(fw, fh, seed);
            let (cw, ch) = (fw / 2, fh / 2);
            let sh = bd - 8;
            let mk = |d: &[u8], pw: usize, ph: usize, stride: usize| {
                let mut data = vec![0u16; stride * ph];
                for y in 0..ph {
                    for x in 0..pw {
                        data[y * stride + x] = (d[y * pw + x] as u16) << sh | (x as u16 & ((1 << sh) - 1));
                    }
                }
                Plane { data, stride, width: pw, height: ph }
            };
            Frame { planes: vec![mk(&pic[..fw * fh], fw, fh, fw + 16), mk(&pic[fw * fh..fw * fh + cw * ch], cw, ch, cw + 8), mk(&pic[fw * fh + cw * ch..], cw, ch, cw + 8)], width: fw, height: fh, bit_depth: bd, sub_x: true, sub_y: true }
        };
        for (name, f, fill) in [("same size", frame(320, 180, 8, 1), false), ("fit (bars)", frame(400, 400, 8, 2), false), ("fill (crop)", frame(640, 480, 10, 3), true), ("up-scale", frame(128, 72, 8, 4), false)] {
            let mut cpu = vec![0u8; w * h * 3 / 2];
            crate::app::export::draw_fit(&f, &mut cpu, w, h, fill);
            g.draw_fit(&f, Slot::Layer, fill);
            let mut out = vec![0u8; cpu.len()];
            g.read(Slot::Layer, &mut out);
            check(name, &cpu, &out, true);
        }
        // A patch of soft-edged colours.
        let p = crate::app::design::Patch { x: 37, y: 101, w: 200, h: 60, px: (0..200 * 60).map(|i: u32| ((i * 37) % 256) << 24 | (i * 7919) & 0xFF_FFFF).collect() };
        let base = picture(w, h, 8);
        let mut cpu = base.clone();
        crate::app::design::blend_patch_i420(&mut cpu, w, h, &p);
        g.write(Slot::Out, &base);
        g.patch(Slot::Out, &p);
        let mut out = vec![0u8; cpu.len()];
        g.read(Slot::Out, &mut out);
        check("title patch", &cpu, &out, true);
    }

    /// TIEPHOID_GPUFX_BENCH=1: a 4K frame's blur + grade + LUT-free look on the
    /// CPU and on the card.
    #[test]
    fn time_effects_4k() {
        if std::env::var_os("TIEPHOID_GPUFX_BENCH").is_none() {
            return;
        }
        let (w, h) = (3840, 2160);
        let Some(mut g) = gpu(w, h) else { return };
        let fx = VideoFx { blur: 8.0, brightness: 0.05, contrast: 1.2, saturation: 1.3, warmth: 0.3, vibrance: 0.2, ..Default::default() };
        let src = picture(w, h, 1);
        let mut cpu = src.clone();
        let t0 = std::time::Instant::now();
        apply_i420(&fx, &mut cpu, w, h);
        let tc = t0.elapsed();
        let mut out = vec![0u8; src.len()];
        g.write(Slot::Out, &src);
        g.fx(&fx, Slot::Out);
        g.read(Slot::Out, &mut out);
        let t1 = std::time::Instant::now();
        for _ in 0..10 {
            g.write(Slot::Out, &src);
            g.fx(&fx, Slot::Out);
            g.read(Slot::Out, &mut out);
        }
        let tg = t1.elapsed() / 10;
        check("4K", &cpu, &out, true);
        let mut time = |name: &str, f: &mut dyn FnMut(&mut GpuFx)| {
            g.gl.finish();
            let t = std::time::Instant::now();
            for _ in 0..5 {
                f(&mut g);
            }
            g.gl.finish();
            eprintln!("  {name}: {:.2} ms", t.elapsed().as_secs_f64() * 200.0);
        };
        time("write (test upload)", &mut |g| g.write(Slot::Out, &src));
        time("black", &mut |g| g.black(Slot::Out));
        {
            use crate::media::av1_decode::Plane;
            let pl = |pw: usize, ph: usize| Plane { data: (0..pw * ph).map(|i| (i % 1000) as u16).collect(), stride: pw, width: pw, height: ph };
            let f = Frame { planes: vec![pl(w, h), pl(w / 2, h / 2), pl(w / 2, h / 2)], width: w, height: h, bit_depth: 10, sub_x: true, sub_y: true };
            time("decoded 4K 10-bit frame up, 1:1", &mut |g| {
                g.draw_fit(&f, Slot::Layer, false);
                g.ring_at = 0;
            });
            let f2 = Frame { planes: vec![pl(1920, 1080), pl(960, 540), pl(960, 540)], width: 1920, height: 1080, bit_depth: 8, sub_x: true, sub_y: true };
            time("decoded 1080p frame up, scaled to 4K", &mut |g| {
                g.draw_fit(&f2, Slot::Layer, false);
                g.ring_at = 0;
            });
        }
        time("fade (2 table passes)", &mut |g| g.fade(Slot::Out, 0.3));
        time("copy 50 MB", &mut |g| { let n = g.w * g.h * 3 / 2; g.copy(&g.frames[0], 0, &g.scratch, 0, n) });
        time("pack", &mut |g| { let n = g.w * g.h * 3 / 2; g.run(&g.p.pack, &[&g.frames[0], &g.packed], &[("n", n as i32)], &[], n.div_ceil(4)) });
        time("read back", &mut |g| g.read(Slot::Out, &mut out));
        time("blur 8", &mut |g| g.fx(&VideoFx { blur: 8.0, ..Default::default() }, Slot::Out));
        time("grade", &mut |g| g.fx(&VideoFx { blur: 0.0, ..fx.clone() }, Slot::Out));
        time("composite", &mut |g| g.composite(Slot::Out, Slot::Layer, &Transform { scale: 0.5, rot: 10.0, ..Default::default() }));
        time("dissolve", &mut |g| g.transition("dissolve", 0.4, Slot::Out, Slot::Incoming));
        eprintln!("4K blur + grade: CPU {:.1} ms, GPU {:.1} ms (with upload and read back)", tc.as_secs_f64() * 1e3, tg.as_secs_f64() * 1e3);
    }
}

#[cfg(test)]
mod probe {
    use crate::platform::glcompute::Gl;
    /// The shader helpers against Rust's f32 maths, bit for bit.
    #[test]
    fn helpers_round_like_rust() {
        let Ok(gl) = Gl::new() else { return };
        let src = format!(
            "{}{}",
            super::HEAD,
            r#"
layout(std430, binding = 0) readonly buffer I { float inp[]; };
layout(std430, binding = 1) writeonly buffer O { float o[]; };
uniform int n;
void main() { int i = gid(); if (i >= n) return; float a = inp[2 * i], b = inp[2 * i + 1];
  o[4 * i] = fdiv(a, b); o[4 * i + 1] = fsqrt(a); precise float m = a * b - 1.0; o[4 * i + 2] = m; o[4 * i + 3] = rnd(a * 7.3); }
"#
        );
        let p = gl.program(&src, &["n"]).unwrap();
        let mut inp = Vec::new();
        let mut s = 12345u32;
        for i in 0..20000 {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let a = (i % 700) as f32 + 0.5;
            let b = [256.0f32, 144.0, 219.0, 0.05, 0.37, 1.8556, (s % 1000) as f32 / 997.0 + 0.01][i % 7];
            inp.push(a / [1.0f32, 3.0, 640.0][i % 3]);
            inp.push(b);
        }
        let n = inp.len() / 2;
        let bi = gl.buffer(inp.len());
        gl.upload(&bi, 0, &inp);
        let bo = gl.buffer(n * 4);
        gl.run(&p, &[&bi, &bo], &[("n", n as i32)], &[], Gl::groups(n));
        let mut out = vec![0f32; n * 4];
        gl.download(&bo, 0, &mut out);
        let mut bad = [0usize; 4];
        for i in 0..n {
            let (a, b) = (inp[2 * i], inp[2 * i + 1]);
            let want = [a / b, a.sqrt(), a * b - 1.0, (a * 7.3).round()];
            for k in 0..4 {
                if want[k].to_bits() != out[4 * i + k].to_bits() {
                    if bad[k] < 3 {
                        eprintln!("op {k}: {a} {b}: rust {} gpu {}", want[k], out[4 * i + k]);
                    }
                    bad[k] += 1;
                }
            }
        }
        eprintln!("mismatches (div, sqrt, mul-add, round): {bad:?} of {n}");
        assert_eq!(bad, [0; 4]);
    }
}
