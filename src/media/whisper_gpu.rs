// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Whisper on the GPU with our own OpenGL compute shaders: the same maths as
//! the CPU path in `whisper.rs` (checked against it by a test). Weights are
//! unpacked once to 16 bit in the card; without the memory for that they stay
//! as stored (4, 5, 8 bit blocks) and the shaders unpack them as they read
//! (about four times slower). The decoding rules run on the CPU.

use super::whisper::{Engine, Layer, Mat, Model};
use crate::platform::glcompute::{Buf, Gl, Prog, ReadBuf};

const HEAD: &str = "#version 430\n";

/// Reading one weight from a matrix stored as ggml lays it out.
const WVAL: &str = r#"
layout(std430, binding = 1) readonly buffer W { uint w[]; };
uniform int kind, rowBytes;
uint byteAt(uint o) { return (w[o >> 2] >> ((o & 3u) * 8u)) & 255u; }
float halfAt(uint o) { return unpackHalf2x16(byteAt(o) | (byteAt(o + 1u) << 8)).x; }
float wval(int r, int c) {
    uint base = uint(r) * uint(rowBytes);
    if (kind == 0) return uintBitsToFloat(w[(base >> 2) + uint(c)]);
    if (kind == 1) return halfAt(base + uint(c) * 2u);
    uint blk = uint(c) >> 5, j = uint(c) & 31u;
    if (kind == 8) {
        uint o = base + blk * 34u;
        int q = int(byteAt(o + 2u + j));
        if (q > 127) q -= 256;
        return float(q) * halfAt(o);
    }
    if (kind == 2 || kind == 3) {
        uint o = base + blk * (kind == 2 ? 18u : 20u);
        uint at = o + (kind == 2 ? 2u : 4u);
        uint b = byteAt(at + (j & 15u));
        uint q = j < 16u ? (b & 15u) : (b >> 4);
        return kind == 2 ? (float(q) - 8.0) * halfAt(o) : float(q) * halfAt(o) + halfAt(o + 2u);
    }
    uint o = base + blk * (kind == 6 ? 22u : 24u);
    uint at = o + (kind == 6 ? 2u : 4u);
    uint qh = byteAt(at) | (byteAt(at + 1u) << 8) | (byteAt(at + 2u) << 16) | (byteAt(at + 3u) << 24);
    uint b = byteAt(at + 4u + (j & 15u));
    uint q = j < 16u ? ((b & 15u) | (((qh >> j) << 4) & 16u)) : ((b >> 4) | ((qh >> (j - 4u)) & 16u));
    return kind == 6 ? (float(q) - 16.0) * halfAt(o) : float(q) * halfAt(o) + halfAt(o + 2u);
}
"#;

const GELU: &str = r#"
float erf_(float x) {
    float s = sign(x), a = abs(x);
    float t = 1.0 / (1.0 + 0.3275911 * a);
    float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
    return s * y;
}
float gelu(float v) { return 0.5 * v * (1.0 + erf_(v * 0.70710678118)); }
"#;

/// y[i][r] (+)= act(sum_c x[i][c] * W[r][c] + bias[r]); 64 x 64 tiles, 4 x 4 a thread.
const MATMUL: &str = r#"
layout(local_size_x = 16, local_size_y = 16) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 2) readonly buffer B { float bias[]; };
layout(std430, binding = 3) buffer Y { float y[]; };
uniform int n, m, k, hasBias, act, accum;
shared float xs[32][65];
shared float ws[32][65];
void main() {
    int n0 = int(gl_WorkGroupID.x) * 64, m0 = int(gl_WorkGroupID.y) * 64;
    int tx = int(gl_LocalInvocationID.x), ty = int(gl_LocalInvocationID.y);
    int lid = ty * 16 + tx;
    float acc[4][4];
    for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] = 0.0;
    for (int k0 = 0; k0 < k; k0 += 32) {
        for (int idx = lid; idx < 2048; idx += 256) {
            int rr = idx >> 5, kk = idx & 31;
            int i = n0 + rr, c = k0 + kk;
            xs[kk][rr] = (i < n && c < k) ? x[i * k + c] : 0.0;
            int r = m0 + rr;
            ws[kk][rr] = (r < m && c < k) ? wval(r, c) : 0.0;
        }
        barrier();
        for (int kk = 0; kk < 32; kk++) {
            float xv[4], wv[4];
            for (int q = 0; q < 4; q++) xv[q] = xs[kk][tx + 16 * q];
            for (int p = 0; p < 4; p++) wv[p] = ws[kk][ty + 16 * p];
            for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] += wv[p] * xv[q];
        }
        barrier();
    }
    for (int p = 0; p < 4; p++) {
        int r = m0 + ty + 16 * p;
        if (r >= m) continue;
        for (int q = 0; q < 4; q++) {
            int i = n0 + tx + 16 * q;
            if (i >= n) continue;
            float v = acc[p][q] + (hasBias != 0 ? bias[r] : 0.0);
            if (act == 1) v = gelu(v);
            if (accum != 0) y[i * m + r] += v; else y[i * m + r] = v;
        }
    }
}
"#;

/// A stored matrix to 16 bit floats, two of a row's values a word:
/// [rows][cols / 2], or turned [cols / 2][rows] for the lane kernels.
const UNPACK: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) writeonly buffer O { uint o[]; };
uniform int rows, cols, turned;
void main() {
    int i = int(gl_GlobalInvocationID.y * gl_NumWorkGroups.x * 256u + gl_GlobalInvocationID.x);
    int half_ = cols / 2;
    if (i >= rows * half_) return;
    int r = i / half_, c = (i - r * half_) * 2;
    if (turned != 0) { c = i / rows; r = i - c * rows; c *= 2; }
    o[i] = packHalf2x16(vec2(wval(r, c), wval(r, c + 1)));
}
"#;

/// MATMUL with 16 bit weights, four values at a time (k a multiple of 4).
/// The two tiles fill the 32 KB of shared memory every card has.
const MATMUL16: &str = r#"
layout(local_size_x = 16, local_size_y = 16) in;
layout(std430, binding = 0) readonly buffer X { vec4 x[]; };
layout(std430, binding = 1) readonly buffer W { uvec2 w[]; };
layout(std430, binding = 2) readonly buffer B { float bias[]; };
layout(std430, binding = 3) buffer Y { float y[]; };
uniform int n, m, k, hasBias, act, accum;
shared vec4 xs[64][16];
shared vec4 ws[64][16];
void main() {
    int n0 = int(gl_WorkGroupID.x) * 64, m0 = int(gl_WorkGroupID.y) * 64;
    int tx = int(gl_LocalInvocationID.x), ty = int(gl_LocalInvocationID.y);
    int lid = ty * 16 + tx, kv = k / 4;
    float acc[4][4];
    for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] = 0.0;
    for (int k0 = 0; k0 < kv; k0 += 16) {
        for (int idx = lid; idx < 1024; idx += 256) {
            int rr = idx >> 4, kk = idx & 15;
            int i = n0 + rr, r = m0 + rr, c = k0 + kk;
            xs[rr][kk] = (i < n && c < kv) ? x[i * kv + c] : vec4(0.0);
            vec4 v = vec4(0.0);
            if (r < m && c < kv) { uvec2 u = w[r * kv + c]; v = vec4(unpackHalf2x16(u.x), unpackHalf2x16(u.y)); }
            ws[rr][kk] = v;
        }
        barrier();
        for (int kk = 0; kk < 16; kk++) {
            vec4 xv[4], wv[4];
            for (int q = 0; q < 4; q++) { xv[q] = xs[tx + 16 * q][kk]; wv[q] = ws[ty + 16 * q][kk]; }
            for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] += dot(wv[p], xv[q]);
        }
        barrier();
    }
    for (int p = 0; p < 4; p++) {
        int r = m0 + ty + 16 * p;
        if (r >= m) continue;
        for (int q = 0; q < 4; q++) {
            int i = n0 + tx + 16 * q;
            if (i >= n) continue;
            float v = acc[p][q] + (hasBias != 0 ? bias[r] : 0.0);
            if (act == 1) v = gelu(v);
            if (accum != 0) y[i * m + r] += v; else y[i * m + r] = v;
        }
    }
}
"#;

/// MATVEC with 16 bit weights (x from its start, k a multiple of 4).
const MATVEC16: &str = r#"
layout(local_size_x = 64) in;
layout(std430, binding = 0) readonly buffer X { vec4 x[]; };
layout(std430, binding = 1) readonly buffer W { uvec2 w[]; };
layout(std430, binding = 2) readonly buffer B { float bias[]; };
layout(std430, binding = 3) buffer Y { float y[]; };
uniform int m, k, hasBias, act, accum, yOff;
shared float part[64];
void main() {
    int r = int(gl_WorkGroupID.y * gl_NumWorkGroups.x + gl_WorkGroupID.x);
    if (r >= m) return;
    int t = int(gl_LocalInvocationID.x), kv = k / 4;
    float s = 0.0;
    for (int c = t; c < kv; c += 64) {
        uvec2 u = w[r * kv + c];
        s += dot(x[c], vec4(unpackHalf2x16(u.x), unpackHalf2x16(u.y)));
    }
    part[t] = s;
    barrier();
    for (int h = 32; h > 0; h >>= 1) {
        if (t < h) part[t] += part[t + h];
        barrier();
    }
    if (t == 0) {
        float v = part[0] + (hasBias != 0 ? bias[r] : 0.0);
        if (act == 1) v = gelu(v);
        if (accum != 0) y[yOff + r] += v; else y[yOff + r] = v;
    }
}
"#;

/// One input vector: y[yOff + r] (+)= act(x[xOff..] . W[r] + bias[r]); a work group a row.
const MATVEC: &str = r#"
layout(local_size_x = 64) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 2) readonly buffer B { float bias[]; };
layout(std430, binding = 3) buffer Y { float y[]; };
uniform int m, k, hasBias, act, accum, xOff, yOff;
shared float part[64];
void main() {
    int r = int(gl_WorkGroupID.y * gl_NumWorkGroups.x + gl_WorkGroupID.x);
    if (r >= m) return;
    int t = int(gl_LocalInvocationID.x);
    float s = 0.0;
    for (int c = t; c < k; c += 64) s += x[xOff + c] * wval(r, c);
    part[t] = s;
    barrier();
    for (int h = 32; h > 0; h >>= 1) {
        if (t < h) part[t] += part[t + h];
        barrier();
    }
    if (t == 0) {
        float v = part[0] + (hasBias != 0 ? bias[r] : 0.0);
        if (act == 1) v = gelu(v);
        if (accum != 0) y[yOff + r] += v; else y[yOff + r] = v;
    }
}
"#;

/// Attention scores of several heads (a layer of work groups each):
/// s[head][i][j] = scale * q[i] . k[j], both [n][d] with the heads along d.
const SCORES: &str = r#"
layout(local_size_x = 16, local_size_y = 16) in;
layout(std430, binding = 0) readonly buffer Q { vec4 q4[]; };
layout(std430, binding = 1) readonly buffer K { vec4 k4[]; };
layout(std430, binding = 2) writeonly buffer S { float s[]; };
uniform int n, d, dh, head0;
uniform float scale;
shared vec4 qs[64][16];
shared vec4 ks[64][16];
void main() {
    int n0 = int(gl_WorkGroupID.x) * 64, m0 = int(gl_WorkGroupID.y) * 64, z = int(gl_WorkGroupID.z);
    int tx = int(gl_LocalInvocationID.x), ty = int(gl_LocalInvocationID.y);
    int lid = ty * 16 + tx, dv = d / 4, hv = dh / 4, off = (head0 + z) * hv;
    float acc[4][4];
    for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] = 0.0;
    for (int c0 = 0; c0 < hv; c0 += 16) {
        for (int idx = lid; idx < 1024; idx += 256) {
            int rr = idx >> 4, kk = idx & 15;
            int i = n0 + rr, j = m0 + rr, c = c0 + kk;
            qs[rr][kk] = (i < n && c < hv) ? q4[i * dv + off + c] : vec4(0.0);
            ks[rr][kk] = (j < n && c < hv) ? k4[j * dv + off + c] : vec4(0.0);
        }
        barrier();
        for (int kk = 0; kk < 16; kk++) {
            vec4 qv[4], kv[4];
            for (int q = 0; q < 4; q++) { qv[q] = qs[tx + 16 * q][kk]; kv[q] = ks[ty + 16 * q][kk]; }
            for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] += dot(kv[p], qv[q]);
        }
        barrier();
    }
    for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) {
        int j = m0 + ty + 16 * p, i = n0 + tx + 16 * q;
        if (i < n && j < n) s[(z * n + i) * n + j] = acc[p][q] * scale;
    }
}
"#;

/// The weighted values: a[i][head][..dh] = sum_t s[head][i][t] * v[t][head][..dh]
/// (n and dh multiples of 4; work groups: rows, 64 of the head's values, heads).
const BLEND: &str = r#"
layout(local_size_x = 16, local_size_y = 16) in;
layout(std430, binding = 0) readonly buffer S { vec4 s4[]; };
layout(std430, binding = 1) readonly buffer V { vec4 v4[]; };
layout(std430, binding = 2) writeonly buffer A { vec4 a4[]; };
uniform int n, d, dh, head0;
shared vec4 ss[64][16];
shared vec4 vs[64][16];
void main() {
    int n0 = int(gl_WorkGroupID.x) * 64, c0 = int(gl_WorkGroupID.y) * 16, z = int(gl_WorkGroupID.z);
    int tx = int(gl_LocalInvocationID.x), ty = int(gl_LocalInvocationID.y);
    int lid = ty * 16 + tx, dv = d / 4, hv = dh / 4, nv = n / 4, off = (head0 + z) * hv;
    vec4 acc[4];
    for (int q = 0; q < 4; q++) acc[q] = vec4(0.0);
    for (int t0 = 0; t0 < nv; t0 += 16) {
        for (int idx = lid; idx < 1024; idx += 256) {
            int rr = idx >> 4, kk = idx & 15;
            int i = n0 + rr, t = t0 * 4 + rr, c = c0 + kk;
            ss[rr][kk] = (i < n && t0 + kk < nv) ? s4[(z * n + i) * nv + t0 + kk] : vec4(0.0);
            vs[rr][kk] = (t < n && c < hv) ? v4[t * dv + off + c] : vec4(0.0);
        }
        barrier();
        for (int kk = 0; kk < 16; kk++) {
            mat4 b = mat4(vs[kk * 4][ty], vs[kk * 4 + 1][ty], vs[kk * 4 + 2][ty], vs[kk * 4 + 3][ty]);
            for (int q = 0; q < 4; q++) acc[q] += b * ss[tx + 16 * q][kk];
        }
        barrier();
    }
    int c = c0 + ty;
    if (c < hv) for (int q = 0; q < 4; q++) {
        int i = n0 + tx + 16 * q;
        if (i < n) a4[i * dv + off + c] = acc[q];
    }
}
"#;

/// Softmax of each row of s ([rows][len]); a work group a row.
const SOFTMAX: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) buffer S { float s[]; };
uniform int len;
shared float red[256];
void main() {
    int row = int(gl_WorkGroupID.y * gl_NumWorkGroups.x + gl_WorkGroupID.x);
    int t = int(gl_LocalInvocationID.x);
    int base = row * len;
    float mx = -3.4e38;
    for (int j = t; j < len; j += 256) mx = max(mx, s[base + j]);
    red[t] = mx;
    barrier();
    for (int h = 128; h > 0; h >>= 1) { if (t < h) red[t] = max(red[t], red[t + h]); barrier(); }
    mx = red[0];
    barrier();
    float sum = 0.0;
    for (int j = t; j < len; j += 256) { float e = exp(s[base + j] - mx); s[base + j] = e; sum += e; }
    red[t] = sum;
    barrier();
    for (int h = 128; h > 0; h >>= 1) { if (t < h) red[t] += red[t + h]; barrier(); }
    float inv = 1.0 / red[0];
    for (int j = t; j < len; j += 256) s[base + j] *= inv;
}
"#;

/// y[row] = layer norm of x[row] (d long) with weight / bias at pw / pb.
const LAYERNORM: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 1) readonly buffer P { float p[]; };
layout(std430, binding = 2) writeonly buffer Y { float y[]; };
uniform int d, pw, pb;
shared float red[256];
void main() {
    int row = int(gl_WorkGroupID.y * gl_NumWorkGroups.x + gl_WorkGroupID.x);
    int t = int(gl_LocalInvocationID.x);
    int base = row * d;
    float s = 0.0;
    for (int j = t; j < d; j += 256) s += x[base + j];
    red[t] = s;
    barrier();
    for (int h = 128; h > 0; h >>= 1) { if (t < h) red[t] += red[t + h]; barrier(); }
    float mean = red[0] / float(d);
    barrier();
    s = 0.0;
    for (int j = t; j < d; j += 256) { float v = x[base + j] - mean; s += v * v; }
    red[t] = s;
    barrier();
    for (int h = 128; h > 0; h >>= 1) { if (t < h) red[t] += red[t + h]; barrier(); }
    float r = inversesqrt(red[0] / float(d) + 1e-5);
    for (int j = t; j < d; j += 256) y[base + j] = (x[base + j] - mean) * r * p[pw + j] + p[pb + j];
}
"#;

/// x[i] += p[pOff + i] (the encoder's positions).
const ADD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) buffer X { float x[]; };
layout(std430, binding = 1) readonly buffer P { float p[]; };
uniform int len, pOff;
void main() {
    int i = int(gl_GlobalInvocationID.y * gl_NumWorkGroups.x * 256u + gl_GlobalInvocationID.x);
    if (i < len) x[i] += p[pOff + i];
}
"#;

/// Conv2's columns: y[t][c * 3 + j] = x[2t + j - 1][c] (zero outside).
const IM2COL: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 1) writeonly buffer Y { float y[]; };
uniform int d, tin, tout;
void main() {
    int i = int(gl_GlobalInvocationID.y * gl_NumWorkGroups.x * 256u + gl_GlobalInvocationID.x);
    if (i >= tout * d * 3) return;
    int t = i / (d * 3), r = i - t * d * 3;
    int c = r / 3, j = r - c * 3;
    int s = 2 * t + j - 1;
    y[i] = (s >= 0 && s < tin) ? x[s * d + c] : 0.0;
}
"#;

/// The decoder's input: y[c] = token row + position row.
const EMBED: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer P { float p[]; };
layout(std430, binding = 3) writeonly buffer Y { float y[]; };
uniform int d, tok, pOff;
void main() {
    int c = int(gl_GlobalInvocationID.x);
    if (c < d) y[c] = wval(tok, c) + p[pOff + c];
}
"#;

/// One query against nk keys / values ([nk][d], heads along d, at most 64
/// long); a work group a head.
const ATT1: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer Q { vec4 q[]; };
layout(std430, binding = 1) readonly buffer K { vec4 kk[]; };
layout(std430, binding = 2) readonly buffer V { vec4 vv[]; };
layout(std430, binding = 3) writeonly buffer O { vec4 o[]; };
layout(std430, binding = 4) writeonly buffer Wt { float wt[]; };
uniform int nk, d, dh, wOff;
uniform float scale;
shared float s[1536];
shared float red[256];
shared vec4 part[256];
void main() {
    int h = int(gl_WorkGroupID.x), t = int(gl_LocalInvocationID.x);
    int dv = d / 4, hv = dh / 4, off = h * hv;
    float mx = -3.4e38;
    for (int j = t; j < nk; j += 256) {
        float acc = 0.0;
        for (int c = 0; c < hv; c++) acc += dot(q[off + c], kk[j * dv + off + c]);
        s[j] = acc * scale;
        mx = max(mx, s[j]);
    }
    red[t] = mx;
    barrier();
    for (int w = 128; w > 0; w >>= 1) { if (t < w) red[t] = max(red[t], red[t + w]); barrier(); }
    mx = red[0];
    barrier();
    float sum = 0.0;
    for (int j = t; j < nk; j += 256) { s[j] = exp(s[j] - mx); sum += s[j]; }
    red[t] = sum;
    barrier();
    for (int w = 128; w > 0; w >>= 1) { if (t < w) red[t] += red[t + w]; barrier(); }
    float inv = 1.0 / red[0];
    // The weights themselves, for lining words up with the sound.
    if (wOff >= 0) for (int j = t; j < nk; j += 256) wt[wOff + h * nk + j] = s[j] * inv;
    // 16 threads share each four columns of the values.
    int c = t & 15;
    vec4 acc = vec4(0.0);
    if (c < hv) for (int j = t >> 4; j < nk; j += 16) acc += s[j] * vv[j * dv + off + c];
    part[t] = acc;
    barrier();
    for (int w = 128; w >= 16; w >>= 1) { if (t < w) part[t] += part[t + w]; barrier(); }
    if (t < hv) o[off + t] = part[t] * inv;
}
"#;

/// Marks an answer as written: r[at] = tag.
const MARK: &str = r#"
layout(local_size_x = 1) in;
layout(std430, binding = 0) buffer R { float r[]; };
uniform int at;
uniform float tag;
void main() { r[at] = tag; }
"#;

/// The mean of `slots` rows of n (cross-attention weights) into row rOff of r.
const MEANROWS: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer A { float a[]; };
layout(std430, binding = 1) writeonly buffer R { float r[]; };
uniform int n, slots, rOff;
void main() {
    int j = int(gl_GlobalInvocationID.x);
    if (j >= n) return;
    float acc = 0.0;
    for (int i = 0; i < slots; i++) acc += a[i * n + j];
    r[rOff + j] = acc / float(slots);
}
"#;

/// What a lane kernel multiplies.
#[derive(Clone, Copy, PartialEq)]
enum Lane {
    /// MATMUL with turned 16 bit weights; `turnY` writes y as [m][n].
    Matmul,
    /// SCORES with the keys as [d][n].
    Scores,
    Blend,
}

/// The multiplication the way cards like it best: `lanes` threads that run
/// together each own a column of the answer and hand each other the row
/// values directly, so nothing goes through shared memory and nothing waits.
/// The answer is `rows` rows by `lanes` columns a subgroup. About five times
/// as fast as MATMUL16 on an Arc A580.
/// How many lanes run together is the driver's choice (what it reports is
/// not always what it does), so the shader counts them and answers NaN when
/// the number is not the one it was written for.
fn lane_kernel(what: Lane, lanes: usize, rows: usize) -> String {
    let each = |f: &dyn Fn(usize) -> String| -> String { (0..rows).map(f).collect() };
    let (bufs, unis, setup) = match what {
        Lane::Matmul => (
            "layout(std430, binding = 0) restrict readonly buffer X { float x[]; };
layout(std430, binding = 1) restrict readonly buffer W { uint w[]; };
layout(std430, binding = 2) restrict readonly buffer B { float bias[]; };
layout(std430, binding = 3) restrict buffer Y { float y[]; };",
            "uniform int n, m, k, hasBias, act, accum, turnY;",
            "int cols = m, len = k, base = 0;",
        ),
        Lane::Scores => (
            "layout(std430, binding = 0) restrict readonly buffer X { float x[]; };
layout(std430, binding = 1) restrict readonly buffer K { float w[]; };
layout(std430, binding = 2) restrict writeonly buffer Y { float y[]; };",
            "uniform int n, d, dh, head0; uniform float scale;",
            "int cols = n, len = dh, z = int(gl_WorkGroupID.z), base = (head0 + z) * dh;",
        ),
        Lane::Blend => (
            "layout(std430, binding = 0) restrict readonly buffer S { float x[]; };
layout(std430, binding = 1) restrict readonly buffer V { float w[]; };
layout(std430, binding = 2) restrict writeonly buffer Y { float y[]; };",
            "uniform int n, d, dh, head0;",
            "int cols = dh, len = n, z = int(gl_WorkGroupID.z), base = (head0 + z) * dh;",
        ),
    };
    // Row j of the left side: where it starts.
    let start = |j: usize| match what {
        Lane::Matmul => format!("min(i0 + {j}, n - 1) * k"),
        Lane::Scores => format!("min(i0 + {j}, n - 1) * d + base"),
        Lane::Blend => format!("(z * n + min(i0 + {j}, n - 1)) * n"),
    };
    let decl = each(&|j| format!("float a{j} = 0.0; int s{j} = {};\n", start(j)));
    // The sound's 1500 steps are no multiple of the lanes: the rest is zero.
    let load = each(&|j| match what {
        Lane::Blend => format!("float x{j} = c + l < n ? x[s{j} + c + l] : 0.0;\n"),
        _ => format!("float x{j} = x[s{j} + c + l];\n"),
    });
    let mut body = String::new();
    for t in 0..lanes {
        let v = match what {
            Lane::Matmul => {
                if t % 2 == 0 {
                    body += &format!("p = unpackHalf2x16(w[(c / 2 + {}) * m + rc]);\n", t / 2);
                }
                if t % 2 == 0 { "p.x" } else { "p.y" }
            }
            Lane::Scores => {
                body += &format!("v = w[(base + c + {t}) * n + rc];\n");
                "v"
            }
            Lane::Blend => {
                body += &format!("v = w[min(c + {t}, n - 1) * d + base + rc];\n");
                "v"
            }
        };
        body += &each(&|j| format!("a{j} += {v} * subgroupBroadcast(x{j}, {t}u);\n"));
    }
    let out = each(&|j| {
        let put = match what {
            Lane::Matmul => format!("float o = a{j} + b; if (act == 1) o = gelu(o); int at = turnY != 0 ? r * n + i0 + {j} : (i0 + {j}) * m + r; if (accum != 0) y[at] += o; else y[at] = o;"),
            Lane::Scores => format!("y[(z * n + i0 + {j}) * n + r] = a{j} * scale + bad;"),
            Lane::Blend => format!("y[(i0 + {j}) * d + base + r] = a{j} + bad;"),
        };
        format!("if (i0 + {j} < n) {{ {put} }}\n")
    });
    let bias = if what == Lane::Matmul { "float b = bad + (hasBias != 0 ? bias[r] : 0.0);" } else { "" };
    format!(
        "#version 430
#extension GL_KHR_shader_subgroup_ballot : require
layout(local_size_x = 64) in;
{bufs}
{unis}
{GELU}
void main() {{
{setup}
int l = int(gl_SubgroupInvocationID), i0 = int(gl_WorkGroupID.x) * {rows};
int r = int(gl_WorkGroupID.y) * 64 + int(gl_SubgroupID) * {lanes} + l;
int rc = min(r, cols - 1);
float bad = subgroupBallotBitCount(subgroupBallot(true)) == {lanes}u ? 0.0 : uintBitsToFloat(0x7fc00000u);
vec2 p; float v;
{decl}
for (int c = 0; c < len; c += {lanes}) {{
{load}{body}}}
if (r >= cols) return;
{bias}
{out}}}"
    )
}

/// The lane kernels that this card was seen to do right.
struct Lanes {
    lanes: usize,
    rows: usize,
    matmul: Prog,
    scores: Prog,
    blend: Prog,
}

impl Lanes {
    fn free(self, gl: &Gl) {
        for p in [self.matmul, self.scores, self.blend] {
            gl.free_program(p);
        }
    }

    /// The first shape that this card does right and faster than `plain`
    /// (MATMUL16); None: no such, or no subgroups here.
    fn find(gl: &Gl, plain: &Prog) -> Option<Lanes> {
        for (lanes, rows) in [(16, 16), (8, 24), (32, 12)] {
            let make = |w: Lane, u: &[&str]| gl.program(&lane_kernel(w, lanes, rows), u).ok();
            let matmul = make(Lane::Matmul, &["n", "m", "k", "hasBias", "act", "accum", "turnY"])?;
            let scores = make(Lane::Scores, &["n", "d", "dh", "head0", "scale"])?;
            let blend = make(Lane::Blend, &["n", "d", "dh", "head0"])?;
            let l = Lanes { lanes, rows, matmul, scores, blend };
            if l.right(gl) && l.faster(gl, plain) && !gl.failed() {
                return Some(l);
            }
            l.free(gl);
        }
        None
    }

    fn groups(&self, n: usize, cols: usize, heads: usize) -> (u32, u32, u32) {
        (n.div_ceil(self.rows) as u32, cols.div_ceil(64) as u32, heads as u32)
    }

    /// All three kernels against plain sums, on sizes that leave part-filled
    /// tiles.
    fn right(&self, gl: &Gl) -> bool {
        const N: usize = 100;
        const D: usize = 128;
        const DH: usize = 64;
        // Multiples of 1/8, exact in 16 bits.
        let val = |i: usize| ((i.wrapping_mul(7919) >> 3) % 15) as f32 / 8.0 - 0.875;
        let half = |v: f32| -> u32 {
            let a = (v.abs() * 8.0) as u32;
            if a == 0 {
                return 0;
            }
            let e = 31 - a.leading_zeros();
            (((v < 0.0) as u32) << 15) | ((e + 12) << 10) | ((a << (10 - e)) & 0x3ff)
        };
        let up = |v: &[f32]| {
            let b = gl.buffer(v.len());
            gl.upload(&b, 0, v);
            b
        };
        let x: Vec<f32> = (0..N * D).map(val).collect();
        let w = |r: usize, c: usize| val(r * D + c + 5);
        let mut packed = vec![0u32; D * D / 2];
        for r in 0..D {
            for c in 0..D / 2 {
                packed[c * D + r] = half(w(r, 2 * c)) | (half(w(r, 2 * c + 1)) << 16);
            }
        }
        let bias: Vec<f32> = (0..D).map(val).collect();
        let s: Vec<f32> = (0..2 * N * N).map(|i| val(i + 11)).collect();
        let turned: Vec<f32> = (0..D * N).map(|i| val((i % N) * D + i / N + 3)).collect();
        let (bx, bb, bs, bt) = (up(&x), up(&bias), up(&s), up(&turned));
        let bw = gl.buffer(packed.len());
        gl.upload(&bw, 0, &packed);
        let near = |y: &Buf, want: &dyn Fn(usize) -> f32, n: usize| -> bool {
            let mut got = vec![f32::NAN; n];
            gl.download(y, 0, &mut got);
            got.iter().enumerate().all(|(i, g)| (g - want(i)).abs() < 1e-2)
        };
        let y = gl.buffer(2 * N * N.max(D));
        let mut ok = true;
        for turn in [0usize, 1] {
            gl.run(&self.matmul, &[&bx, &bw, &bb, &y], &[("n", N as i32), ("m", D as i32), ("k", D as i32), ("hasBias", 1), ("act", 0), ("accum", 0), ("turnY", turn as i32)], &[], self.groups(N, D, 1));
            ok &= near(&y, &|at| {
                let (i, r) = if turn == 1 { (at % N, at / N) } else { (at / D, at % D) };
                (0..D).map(|c| x[i * D + c] * w(r, c)).sum::<f32>() + bias[r]
            }, N * D);
        }
        let ints = [("n", N as i32), ("d", D as i32), ("dh", DH as i32), ("head0", 0)];
        gl.run(&self.scores, &[&bx, &bt, &y], &ints, &[("scale", 0.5)], self.groups(N, N, 2));
        ok &= near(&y, &|at| {
            let (z, i, j) = (at / (N * N), at / N % N, at % N);
            (0..DH).map(|c| x[i * D + z * DH + c] * turned[(z * DH + c) * N + j]).sum::<f32>() * 0.5
        }, 2 * N * N);
        gl.run(&self.blend, &[&bs, &bx, &y], &ints, &[], self.groups(N, DH, 2));
        ok &= near(&y, &|at| {
            let (i, z, c) = (at / D, at % D / DH, at % DH);
            (0..N).map(|t| s[(z * N + i) * N + t] * x[t * D + z * DH + c]).sum::<f32>()
        }, N * D);
        for mut b in [bx, bb, bs, bt, bw, y] {
            gl.free(&mut b);
        }
        ok
    }

    fn faster(&self, gl: &Gl, plain: &Prog) -> bool {
        const N: usize = 768;
        let x = gl.buffer(N * N);
        let zero = vec![0f32; N * N];
        gl.upload(&x, 0, &zero);
        let w = gl.buffer_local(N * N / 2);
        gl.upload(&w, 0, &zero[..N * N / 2]);
        let y = gl.buffer(N * N);
        let n = N as i32;
        let ints = [("n", n), ("m", n), ("k", n), ("hasBias", 0), ("act", 0), ("accum", 0), ("turnY", 0)];
        let time = |p: &Prog, g: (u32, u32, u32)| {
            let go = |k: usize| {
                let t = std::time::Instant::now();
                for _ in 0..k {
                    gl.run(p, &[&x, &w, &x, &y], &ints, &[], g);
                }
                gl.finish();
                t.elapsed()
            };
            go(1);
            go(8).min(go(8))
        };
        let tiles = N.div_ceil(64) as u32;
        let ok = time(&self.matmul, self.groups(N, N, 1)) < time(plain, (tiles, tiles, 1));
        for mut b in [x, w, y] {
            gl.free(&mut b);
        }
        ok
    }
}

/// How a matrix lies in the card.
#[derive(Clone, Copy, PartialEq)]
enum Form {
    /// As in the file.
    Stored,
    /// 16 bit rows.
    Half,
    /// 16 bit, turned for the lane kernels.
    Turned,
}

/// Heads worked on at once in the encoder's attention (their scores take
/// 9 MB each).
const HEADS: usize = 4;

/// A matrix in the card: its stored bytes and how to read them.
struct GMat {
    buf: Buf,
    form: Form,
    kind: i32,
    row_bytes: i32,
    rows: usize,
    cols: usize,
}

struct GLin {
    w: GMat,
    b: Option<Buf>,
}

struct GLayer {
    ln1: (i32, i32),
    q: GLin,
    k: GLin,
    v: GLin,
    o: GLin,
    cross: Option<(i32, i32, GLin, GLin, GLin, GLin)>,
    ln2: (i32, i32),
    fc1: GLin,
    fc2: GLin,
}

pub struct Gpu<'a> {
    m: &'a Model,
    gl: Gl,
    p_matmul: Prog,
    p_matvec: Prog,
    p_matmul16: Prog,
    p_matvec16: Prog,
    p_scores: Prog,
    p_blend: Prog,
    p_mark: Prog,
    lanes: Option<Lanes>,
    p_softmax: Prog,
    p_ln: Prog,
    p_add: Prog,
    p_im2col: Prog,
    p_embed: Prog,
    p_att1: Prog,
    p_mean: Prog,
    /// Layer norm weights / biases, positions: one float buffer.
    params: Buf,
    enc_pos: i32,
    dec_pos: i32,
    enc_ln: (i32, i32),
    dec_ln: (i32, i32),
    conv1: GLin,
    conv2: GLin,
    tok: GMat,
    enc: Vec<GLayer>,
    dec: Vec<GLayer>,
    // Work buffers.
    x: Buf,
    h: Buf,
    q: Buf,
    k: Buf,
    v: Buf,
    a: Buf,
    f: Buf,
    s: Buf,
    cross: Vec<(Buf, Buf)>,
    cache: Vec<(Buf, Buf)>,
    past: usize,
    logits: Buf,
    /// The logits where the CPU reads them straight (reading an ordinary
    /// buffer back takes 12 ms), then the mark of the step they belong to.
    answer: Option<ReadBuf>,
    steps: u32,
    zero: Buf,
    /// The alignment layers' cross-attention weights for the token being read
    /// ([layer][head][1500]) and their mean per position ([text_ctx][1500]).
    aw: Buf,
    rows: Buf,
    /// An answer was wrong or missing (see Engine::healthy).
    bad: bool,
}

fn to_words(bytes: &[u8]) -> Vec<u32> {
    let mut v = vec![0u32; bytes.len().div_ceil(4)];
    for (i, c) in bytes.chunks(4).enumerate() {
        let mut b = [0u8; 4];
        b[..c.len()].copy_from_slice(c);
        v[i] = u32::from_le_bytes(b);
    }
    v
}

impl<'a> Gpu<'a> {
    pub fn new(m: &'a Model) -> Result<Gpu<'a>, String> {
        // (Every Whisper model has heads of 64.)
        let dh = m.d / m.heads;
        if !m.d.is_multiple_of(m.heads) || !dh.is_multiple_of(4) || dh > 64 {
            return Err("this model's shape is only read on the processor".into());
        }
        Self::with(m, true, true).or_else(|_| Self::with(m, false, false))
    }

    /// With the weights unpacked to 16 bit, or as they are stored; `lane`:
    /// with the lane kernels where the card does them right.
    fn with(m: &'a Model, unpack: bool, lane: bool) -> Result<Gpu<'a>, String> {
        let gl = Gl::new()?;
        let wv = |s: &str| format!("{HEAD}{WVAL}{GELU}{s}");
        let plain = |s: &str| format!("{HEAD}{s}");
        let p_matmul = gl.program(&wv(MATMUL), &["kind", "rowBytes", "n", "m", "k", "hasBias", "act", "accum"])?;
        let p_matvec = gl.program(&wv(MATVEC), &["kind", "rowBytes", "m", "k", "hasBias", "act", "accum", "xOff", "yOff"])?;
        let act = |s: &str| format!("{HEAD}{GELU}{s}");
        let p_matmul16 = gl.program(&act(MATMUL16), &["n", "m", "k", "hasBias", "act", "accum"])?;
        let p_matvec16 = gl.program(&act(MATVEC16), &["m", "k", "hasBias", "act", "accum", "yOff"])?;
        let p_unpack = gl.program(&wv(UNPACK), &["kind", "rowBytes", "rows", "cols", "turned"])?;
        let p_scores = gl.program(&plain(SCORES), &["n", "d", "dh", "head0", "scale"])?;
        let p_blend = gl.program(&plain(BLEND), &["n", "d", "dh", "head0"])?;
        let p_softmax = gl.program(&plain(SOFTMAX), &["len"])?;
        let p_ln = gl.program(&plain(LAYERNORM), &["d", "pw", "pb"])?;
        let p_add = gl.program(&plain(ADD), &["len", "pOff"])?;
        let p_im2col = gl.program(&plain(IM2COL), &["d", "tin", "tout"])?;
        let p_embed = gl.program(&wv(EMBED), &["kind", "rowBytes", "d", "tok", "pOff"])?;
        let p_att1 = gl.program(&plain(ATT1), &["nk", "d", "dh", "wOff", "scale"])?;
        let p_mean = gl.program(&plain(MEANROWS), &["n", "slots", "rOff"])?;
        let p_mark = gl.program(&plain(MARK), &["at", "tag"])?;
        let lanes = if unpack && lane && m.d.is_multiple_of(64) && m.d / m.heads == 64 { Lanes::find(&gl, &p_matmul16) } else { None };
        let mut flat: Vec<f32> = Vec::new();
        let mut put = |v: &[f32]| -> i32 {
            let at = flat.len() as i32;
            flat.extend_from_slice(v);
            at
        };
        // `many`: used on many rows at once (the encoder), not one (the decoder).
        let gmat = |mt: &Mat, many: bool| -> GMat {
            let words = to_words(&mt.data);
            let buf = gl.buffer_local(words.len());
            gl.upload(&buf, 0, &words);
            let mut g = GMat { buf, form: Form::Stored, kind: mt.kind.code(), row_bytes: mt.row_bytes() as i32, rows: mt.rows, cols: mt.cols };
            if unpack && mt.cols.is_multiple_of(4) {
                let turn = many && mt.rows.is_multiple_of(64) && lanes.as_ref().is_some_and(|l| mt.cols.is_multiple_of(l.lanes));
                // (16 bit rows are stored just as the shaders want them.)
                if g.kind != 1 || turn {
                    let n = mt.rows * mt.cols / 2;
                    let out = gl.buffer_local(n);
                    gl.run(&p_unpack, &[&out, &g.buf], &[("kind", g.kind), ("rowBytes", g.row_bytes), ("rows", mt.rows as i32), ("cols", mt.cols as i32), ("turned", turn as i32)], &[], Gl::groups(n));
                    // Done before the stored copy goes, so the two are never
                    // both kept for long.
                    gl.finish();
                    gl.free(&mut g.buf);
                    g = GMat { buf: out, kind: 1, row_bytes: mt.cols as i32 * 2, ..g };
                }
                g.form = if turn { Form::Turned } else { Form::Half };
            }
            g
        };
        let fbuf = |v: &[f32]| -> Buf {
            let b = gl.buffer_local(v.len());
            gl.upload(&b, 0, v);
            b
        };
        let lin = |mt: &Mat, b: Option<&Vec<f32>>, many: bool| GLin { w: gmat(mt, many), b: b.map(|b| fbuf(b)) };
        let layer = |l: &Layer, put: &mut dyn FnMut(&[f32]) -> i32| -> GLayer {
            // Encoder layers have no cross-attention.
            let many = l.cross.is_none();
            let ln1 = (put(&l.attn_ln.0), put(&l.attn_ln.1));
            let ln2 = (put(&l.mlp_ln.0), put(&l.mlp_ln.1));
            let cross = l.cross.as_ref().map(|c| (put(&c.ln.0), put(&c.ln.1), lin(&c.q.0, Some(&c.q.1), false), lin(&c.k, None, true), lin(&c.v.0, Some(&c.v.1), true), lin(&c.o.0, Some(&c.o.1), false)));
            GLayer { ln1, q: lin(&l.q.0, Some(&l.q.1), many), k: lin(&l.k, None, many), v: lin(&l.v.0, Some(&l.v.1), many), o: lin(&l.o.0, Some(&l.o.1), many), cross, ln2, fc1: lin(&l.fc1.0, Some(&l.fc1.1), many), fc2: lin(&l.fc2.0, Some(&l.fc2.1), many) }
        };
        let enc: Vec<GLayer> = m.enc.iter().map(|l| layer(l, &mut put)).collect();
        let dec: Vec<GLayer> = m.dec.iter().map(|l| layer(l, &mut put)).collect();
        let enc_pos = put(&m.enc_pos);
        let dec_pos = put(&m.dec_pos);
        let enc_ln = (put(&m.enc_ln.0), put(&m.enc_ln.1));
        let dec_ln = (put(&m.dec_ln.0), put(&m.dec_ln.1));
        let conv1 = lin(&m.conv1.0, Some(&m.conv1.1), true);
        let conv2 = lin(&m.conv2.0, Some(&m.conv2.1), true);
        let tok = gmat(&m.tok, false);
        let params = fbuf(&flat);
        let d = m.d;
        let ffn = m.enc.first().map_or(4 * d, |l| l.fc1.0.rows);
        let b = |n: usize| gl.buffer(n);
        let x = b(3000 * d.max(m.n_mels * 3));
        let h = b(3000 * d);
        let (q, k, v, a) = (b(1500 * d), b(1500 * d), b(1500 * d), b(1500 * d));
        let f = b(1500 * (3 * d).max(ffn));
        let s = b(HEADS.min(m.heads) * 1500 * 1500);
        let cross = m.dec.iter().map(|_| (b(1500 * d), b(1500 * d))).collect();
        let cache = m.dec.iter().map(|_| (b(m.text_ctx * d), b(m.text_ctx * d))).collect();
        let logits = b(m.n_vocab);
        let answer = gl.read_buffer(m.n_vocab + 1);
        let zero = b(1);
        let aw = b((m.align_layers().len() * m.heads).max(1) * 1500);
        let rows = b(m.text_ctx * 1500);
        let g = Gpu { m, gl, p_matmul, p_matvec, p_matmul16, p_matvec16, p_scores, p_blend, p_mark, lanes, p_softmax, p_ln, p_add, p_im2col, p_embed, p_att1, p_mean, params, enc_pos, dec_pos, enc_ln, dec_ln, conv1, conv2, tok, enc, dec, x, h, q, k, v, a, f, s, cross, cache, past: 0, logits, answer, steps: 0, zero, aw, rows, bad: false };
        // A card without room for the model: the CPU does it instead (what
        // was made is freed with `g`).
        g.gl.finish();
        if g.gl.failed() {
            return Err("the graphics card has too little free memory for this model".into());
        }
        Ok(g)
    }

    #[cfg(test)]
    pub fn renderer(&self) -> &str {
        &self.gl.renderer
    }

    /// y (+)= act(x[n][cols] . W^T + b).
    fn matmul(&self, x: &Buf, n: usize, l: &GLin, y: &Buf, act: bool, accum: bool) {
        self.matmul_to(x, n, l, y, act, accum, false);
    }

    /// `turn` (lane kernels only): y as [rows][n].
    #[allow(clippy::too_many_arguments)]
    fn matmul_to(&self, x: &Buf, n: usize, l: &GLin, y: &Buf, act: bool, accum: bool, turn: bool) {
        let w = &l.w;
        let bias = l.b.as_ref().unwrap_or(&self.zero);
        let ints = [("kind", w.kind), ("rowBytes", w.row_bytes), ("n", n as i32), ("m", w.rows as i32), ("k", w.cols as i32), ("hasBias", l.b.is_some() as i32), ("act", act as i32), ("accum", accum as i32), ("turnY", turn as i32)];
        let tiles = (n.div_ceil(64) as u32, w.rows.div_ceil(64) as u32, 1);
        let (p, g) = match (w.form, &self.lanes) {
            (Form::Turned, Some(l)) => (&l.matmul, l.groups(n, w.rows, 1)),
            (Form::Half, _) => (&self.p_matmul16, tiles),
            _ => (&self.p_matmul, tiles),
        };
        self.gl.run(p, &[x, &w.buf, bias, y], &ints, &[], g);
    }

    fn matvec(&self, x: &Buf, x_off: usize, l: &GLin, y: &Buf, y_off: usize, act: bool, accum: bool) {
        self.matvec_m(x, x_off, &l.w, l.b.as_ref(), y, y_off, act, accum);
    }

    #[allow(clippy::too_many_arguments)]
    fn matvec_m(&self, x: &Buf, x_off: usize, w: &GMat, b: Option<&Buf>, y: &Buf, y_off: usize, act: bool, accum: bool) {
        let bias = b.unwrap_or(&self.zero);
        let ints = [("kind", w.kind), ("rowBytes", w.row_bytes), ("m", w.rows as i32), ("k", w.cols as i32), ("hasBias", b.is_some() as i32), ("act", act as i32), ("accum", accum as i32), ("xOff", x_off as i32), ("yOff", y_off as i32)];
        let g = (w.rows.min(65535) as u32, w.rows.div_ceil(65535) as u32, 1);
        let p = if w.form == Form::Half && x_off == 0 { &self.p_matvec16 } else { &self.p_matvec };
        self.gl.run(p, &[x, &w.buf, bias, y], &ints, &[], g);
    }

    fn ln(&self, x: &Buf, rows: usize, p: (i32, i32), y: &Buf) {
        let g = (rows.min(65535) as u32, rows.div_ceil(65535) as u32, 1);
        self.gl.run(&self.p_ln, &[x, &self.params, y], &[("d", self.m.d as i32), ("pw", p.0), ("pb", p.1)], &[], g);
    }

    /// The encoder layer on self.x ([1500][d]).
    fn enc_layer(&self, l: &GLayer) {
        let (d, heads) = (self.m.d, self.m.heads);
        let dh = d / heads;
        let n = 1500;
        self.ln(&self.x, n, l.ln1, &self.h);
        self.matmul(&self.h, n, &l.q, &self.q, false, false);
        self.matmul_to(&self.h, n, &l.k, &self.k, false, false, self.lanes.is_some());
        self.matmul(&self.h, n, &l.v, &self.v, false, false);
        let scale = 1.0 / (dh as f32).sqrt();
        let tiles = n.div_ceil(64) as u32;
        for h0 in (0..heads).step_by(HEADS) {
            let nh = HEADS.min(heads - h0);
            let ints = [("n", n as i32), ("d", d as i32), ("dh", dh as i32), ("head0", h0 as i32)];
            let (scores, gs, blend, gb) = match &self.lanes {
                Some(l) => (&l.scores, l.groups(n, n, nh), &l.blend, l.groups(n, dh, nh)),
                None => (&self.p_scores, (tiles, tiles, nh as u32), &self.p_blend, (tiles, dh.div_ceil(64) as u32, nh as u32)),
            };
            self.gl.run(scores, &[&self.q, &self.k, &self.s], &ints, &[("scale", scale)], gs);
            self.gl.run(&self.p_softmax, &[&self.s], &[("len", n as i32)], &[], ((n * nh) as u32, 1, 1));
            self.gl.run(blend, &[&self.s, &self.v, &self.a], &ints, &[], gb);
        }
        self.matmul(&self.a, n, &l.o, &self.x, false, true);
        self.ln(&self.x, n, l.ln2, &self.h);
        self.matmul(&self.h, n, &l.fc1, &self.f, true, false);
        self.matmul(&self.f, n, &l.fc2, &self.x, false, true);
    }

    /// The encoder's output (for checks): [1500][d].
    #[cfg(test)]
    pub fn encoder_output(&self) -> Vec<f32> {
        let mut out = vec![0f32; 1500 * self.m.d];
        self.gl.download(&self.h, 0, &mut out);
        out
    }
}

impl Engine for Gpu<'_> {
    fn begin(&mut self, mel: &[f32], frames: usize, from: usize) {
        let m = self.m;
        let (nm, d) = (m.n_mels, m.d);
        // conv1's columns on the CPU (small): x[t][c * 3 + j] = mel[c][t + j - 1].
        let mut cols = vec![0f32; 3000 * nm * 3];
        for c in 0..nm {
            let row = &mel[c * frames..(c + 1) * frames];
            for t in 0..3000usize {
                for j in 0..3usize {
                    let s = t as isize + j as isize - 1;
                    if s >= 0 && (s as usize) < 3000 && from + (s as usize) < frames {
                        cols[t * nm * 3 + c * 3 + j] = row[from + s as usize];
                    }
                }
            }
        }
        self.gl.upload(&self.x, 0, &cols);
        self.matmul(&self.x, 3000, &self.conv1, &self.h, true, false);
        let n = 1500 * d * 3;
        self.gl.run(&self.p_im2col, &[&self.h, &self.f], &[("d", d as i32), ("tin", 3000), ("tout", 1500)], &[], Gl::groups(n));
        self.matmul(&self.f, 1500, &self.conv2, &self.x, true, false);
        self.gl.run(&self.p_add, &[&self.x, &self.params], &[("len", (1500 * d) as i32), ("pOff", self.enc_pos)], &[], Gl::groups(1500 * d));
        for l in &self.enc {
            self.enc_layer(l);
        }
        // The output (layer-normed) in h; each decoder layer's cross keys / values.
        self.ln(&self.x, 1500, self.enc_ln, &self.h);
        for (l, (ck, cv)) in self.dec.iter().zip(&self.cross) {
            let c = l.cross.as_ref().expect("decoder layers have cross-attention");
            self.matmul(&self.h, 1500, &c.3, ck, false, false);
            self.matmul(&self.h, 1500, &c.4, cv, false, false);
        }
        self.past = 0;
    }

    fn step(&mut self, toks: &[u32]) -> Vec<f32> {
        let m = self.m;
        let (d, heads) = (m.d, m.heads);
        let dh = d / heads;
        let scale = 1.0 / (dh as f32).sqrt();
        let sel = m.align_layers();
        for &t in toks {
            let pos = self.past.min(m.text_ctx - 1);
            let tk = &self.tok;
            self.gl.run(&self.p_embed, &[&self.params, &tk.buf, &self.zero, &self.x], &[("kind", tk.kind), ("rowBytes", tk.row_bytes), ("d", d as i32), ("tok", t as i32), ("pOff", self.dec_pos + (pos * d) as i32)], &[], (d.div_ceil(256) as u32, 1, 1));
            for (li, l) in self.dec.iter().enumerate() {
                let (kc, vc) = &self.cache[li];
                self.ln(&self.x, 1, l.ln1, &self.h);
                self.matvec(&self.h, 0, &l.q, &self.q, 0, false, false);
                self.matvec(&self.h, 0, &l.k, kc, pos * d, false, false);
                self.matvec(&self.h, 0, &l.v, vc, pos * d, false, false);
                self.gl.run(&self.p_att1, &[&self.q, kc, vc, &self.a, &self.zero], &[("nk", (pos + 1) as i32), ("d", d as i32), ("dh", dh as i32), ("wOff", -1)], &[("scale", scale)], (heads as u32, 1, 1));
                self.matvec(&self.a, 0, &l.o, &self.x, 0, false, true);
                let c = l.cross.as_ref().expect("decoder layers have cross-attention");
                let (ck, cv) = &self.cross[li];
                self.ln(&self.x, 1, (c.0, c.1), &self.h);
                self.matvec(&self.h, 0, &c.2, &self.q, 0, false, false);
                let w_off = if sel.contains(&li) { ((li - sel.start) * heads * 1500) as i32 } else { -1 };
                self.gl.run(&self.p_att1, &[&self.q, ck, cv, &self.a, &self.aw], &[("nk", 1500), ("d", d as i32), ("dh", dh as i32), ("wOff", w_off)], &[("scale", scale)], (heads as u32, 1, 1));
                self.matvec(&self.a, 0, &c.5, &self.x, 0, false, true);
                self.ln(&self.x, 1, l.ln2, &self.h);
                self.matvec(&self.h, 0, &l.fc1, &self.f, 0, true, false);
                self.matvec(&self.f, 0, &l.fc2, &self.x, 0, false, true);
            }
            if !sel.is_empty() {
                self.gl.run(&self.p_mean, &[&self.aw, &self.rows], &[("n", 1500), ("slots", (sel.len() * heads) as i32), ("rOff", (pos * 1500) as i32)], &[], (1500u32.div_ceil(256), 1, 1));
            }
            self.past += 1;
        }
        self.ln(&self.x, 1, self.dec_ln, &self.h);
        // (NaN stays where the card wrote nothing back.)
        let mut out = vec![f32::NAN; m.n_vocab];
        let mut fresh = true;
        if let Some(rb) = &self.answer {
            self.steps = self.steps % 1_000_000 + 1;
            self.matvec_m(&self.h, 0, &self.tok, None, &rb.buf, 0, false, false);
            self.gl.run(&self.p_mark, &[&rb.buf], &[("at", m.n_vocab as i32)], &[("tag", self.steps as f32)], (1, 1, 1));
            let mut raw = vec![0u8; (m.n_vocab + 1) * 4];
            self.gl.read_mapped(rb, &mut raw);
            let mut vals = raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]));
            for (o, v) in out.iter_mut().zip(&mut vals) {
                *o = v;
            }
            // An answer left over from an earlier step is no answer.
            fresh = vals.next() == Some(self.steps as f32);
        } else {
            self.matvec_m(&self.h, 0, &self.tok, None, &self.logits, 0, false, false);
            self.gl.download(&self.logits, 0, &mut out);
        }
        if !fresh || self.gl.failed() || out.iter().any(|v| !v.is_finite()) {
            self.bad = true;
            out.fill(0.0);
        }
        out
    }

    fn healthy(&self) -> bool {
        !self.bad
    }

    fn rewind(&mut self, keep: usize) {
        self.past = keep;
    }

    fn attention_rows(&mut self, n: usize) -> Vec<f32> {
        let n = n.min(self.past).min(self.m.text_ctx);
        let mut out = vec![0f32; n * 1500];
        self.gl.download(&self.rows, 0, &mut out);
        out
    }
}

impl Drop for Gpu<'_> {
    fn drop(&mut self) {
        let gl = &self.gl;
        let free = |b: &mut Buf| gl.free(b);
        for l in self.enc.iter_mut().chain(self.dec.iter_mut()) {
            for g in [&mut l.q, &mut l.k, &mut l.v, &mut l.o, &mut l.fc1, &mut l.fc2] {
                free(&mut g.w.buf);
                if let Some(b) = g.b.as_mut() {
                    free(b);
                }
            }
            if let Some(c) = l.cross.as_mut() {
                for g in [&mut c.2, &mut c.3, &mut c.4, &mut c.5] {
                    free(&mut g.w.buf);
                    if let Some(b) = g.b.as_mut() {
                        free(b);
                    }
                }
            }
        }
        for g in [&mut self.conv1, &mut self.conv2] {
            free(&mut g.w.buf);
            if let Some(b) = g.b.as_mut() {
                free(b);
            }
        }
        free(&mut self.tok.buf);
        if let Some(rb) = self.answer.as_mut() {
            free(&mut rb.buf);
        }
        for b in [&mut self.params, &mut self.x, &mut self.h, &mut self.q, &mut self.k, &mut self.v, &mut self.a, &mut self.f, &mut self.s, &mut self.logits, &mut self.zero, &mut self.aw, &mut self.rows] {
            free(b);
        }
        for (a, b) in self.cross.iter_mut().chain(self.cache.iter_mut()) {
            free(a);
            free(b);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::whisper::{encode, log_mel, Cpu};
    use std::path::Path;

    /// GPU vs CPU on a real model: TIEPHOID_WHISPER_MODEL=<ggml file> (needs a GPU).
    #[test]
    #[ignore]
    fn gpu_matches_cpu() {
        let Some(mp) = std::env::var_os("TIEPHOID_WHISPER_MODEL") else { return };
        let m = Model::load(Path::new(&mp)).expect("model");
        // A tone sweep as the sound.
        let pcm: Vec<f32> = (0..16_000 * 5).map(|i| (i as f32 * 0.02 + (i as f32 * 1e-5).powi(2)).sin() * 0.3).collect();
        let (mel, frames) = log_mel(&m, &pcm);
        let t0 = std::time::Instant::now();
        let want = encode(&m, &mel, frames, 0);
        eprintln!("CPU encoder {:?}", t0.elapsed());
        let mut c = Cpu::new(&m);
        c.begin(&mel, frames, 0);
        let prompt = [m.sp.sot];
        let lc = c.step(&prompt);
        let arg = |v: &[f32]| v.iter().enumerate().fold((0, f32::NEG_INFINITY), |b, (i, &x)| if x > b.1 { (i, x) } else { b }).0;
        // The lane kernels, the plain 16 bit ones, then weights as stored (a
        // card short of memory).
        for (unpack, lane) in [(true, true), (true, false), (false, false)] {
            let t = std::time::Instant::now();
            let mut g = match Gpu::with(&m, unpack, lane) {
                Ok(g) => g,
                Err(e) => {
                    eprintln!("no GPU: {e}");
                    return;
                }
            };
            eprintln!("GPU: {}, unpacked {unpack}, lanes {:?}, ready in {:?}", g.renderer(), g.lanes.as_ref().map(|l| (l.lanes, l.rows)), t.elapsed());
            g.begin(&mel, frames, 0);
            let got = g.encoder_output();
            let t1 = std::time::Instant::now();
            for _ in 0..3 {
                g.begin(&mel, frames, 0);
            }
            g.gl.finish();
            eprintln!("GPU encoder {:?}", t1.elapsed() / 3);
            let max_diff = want.iter().zip(&got).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            let scale = want.iter().map(|a| a.abs()).fold(0f32, f32::max);
            eprintln!("encoder: largest difference {max_diff} (values up to {scale})");
            assert!(max_diff < 0.02 * scale.max(1.0), "encoder differs: {max_diff}");
            let lg = g.step(&prompt);
            let md = lc.iter().zip(&lg).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            eprintln!("logits: largest difference {md}, best token CPU {} GPU {}", arg(&lc), arg(&lg));
            assert_eq!(arg(&lc), arg(&lg));
            let t2 = std::time::Instant::now();
            for _ in 0..50 {
                g.step(&prompt);
            }
            eprintln!("a token {:?}", t2.elapsed() / 50);
            assert!(g.healthy());
        }
    }
}
