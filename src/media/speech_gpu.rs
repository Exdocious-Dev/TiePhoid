// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Speech-model training **and recognising** on the GPU with our own OpenGL
//! compute shaders. Same maths as the CPU path in `speech.rs` (checked by a
//! test): the batch is padded to its longest clip, and every activation past a
//! clip's own length is held at zero, which matches the CPU's per-clip "same"
//! padding exactly. CTC / beam decode run on the CPU (they are small); the
//! convolutional forward (and for train, backward + Adam) stay on the GPU.

use super::speech::{ctc, Model, VOCAB};
use crate::platform::glcompute::{Buf, Gl, Prog};

const HEAD: &str = "#version 430\n";

// y[b][o][t] = bias[o] + sum_i sum_j w[o][i][j] * x[b][i][t*S + j - pad]
// Tile: 64 outputs x 64 frames per work group, 4 x 4 per thread.
const CONV_FWD: &str = r#"
layout(local_size_x = 16, local_size_y = 16) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 1) readonly buffer W { float w[]; };
layout(std430, binding = 2) writeonly buffer Y { float y[]; };
uniform int cin, cout, K, S, Tin, Tout, pad, woff, boff, hasBias;
shared float xs[8][140];
shared float ws[8][11][64];
void main() {
    int b = int(gl_WorkGroupID.z);
    int o0 = int(gl_WorkGroupID.y) * 64, t0 = int(gl_WorkGroupID.x) * 64;
    int tx = int(gl_LocalInvocationID.x), ty = int(gl_LocalInvocationID.y);
    int lid = ty * 16 + tx;
    float acc[4][4];
    for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] = 0.0;
    int span = 63 * S + K;
    for (int i0 = 0; i0 < cin; i0 += 8) {
        for (int idx = lid; idx < 8 * span; idx += 256) {
            int ii = idx / span, s = idx - ii * span;
            int i = i0 + ii, tin = t0 * S - pad + s;
            xs[ii][s] = (i < cin && tin >= 0 && tin < Tin) ? x[(b * cin + i) * Tin + tin] : 0.0;
        }
        for (int idx = lid; idx < 8 * K * 64; idx += 256) {
            int oo = idx & 63, r = idx >> 6;
            int j = r % K, ii = r / K;
            int o = o0 + oo, i = i0 + ii;
            ws[ii][j][oo] = (o < cout && i < cin) ? w[woff + (o * cin + i) * K + j] : 0.0;
        }
        barrier();
        for (int ii = 0; ii < 8; ii++) {
            for (int j = 0; j < K; j++) {
                float xv[4], wv[4];
                for (int q = 0; q < 4; q++) xv[q] = xs[ii][(tx + 16 * q) * S + j];
                for (int p = 0; p < 4; p++) wv[p] = ws[ii][j][ty + 16 * p];
                for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] += wv[p] * xv[q];
            }
        }
        barrier();
    }
    for (int p = 0; p < 4; p++) {
        int o = o0 + ty + 16 * p;
        if (o >= cout) continue;
        float bv = hasBias != 0 ? w[boff + o] : 0.0;
        for (int q = 0; q < 4; q++) {
            int t = t0 + tx + 16 * q;
            if (t < Tout) y[(b * cout + o) * Tout + t] = acc[p][q] + bv;
        }
    }
}
"#;

// Partial weight gradients: part[split][o][c], c = i*K + j, summed over a
// slice of all (b, t): dy[b][o][t] * x[b][i][t*S + j - pad].
const CONV_DW: &str = r#"
layout(local_size_x = 16, local_size_y = 16) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 1) readonly buffer D { float dy[]; };
layout(std430, binding = 2) writeonly buffer P { float part[]; };
uniform int cin, cout, K, S, Tin, Tout, pad, B, nsplit;
shared float ds[16][64];
shared float xs[16][64];
void main() {
    int o0 = int(gl_WorkGroupID.y) * 64, c0 = int(gl_WorkGroupID.x) * 64, split = int(gl_WorkGroupID.z);
    int tx = int(gl_LocalInvocationID.x), ty = int(gl_LocalInvocationID.y);
    int lid = ty * 16 + tx;
    int CK = cin * K, N = B * Tout;
    int per = ((N + nsplit - 1) / nsplit + 15) / 16 * 16;
    int nA = split * per, nB = min(N, nA + per);
    float acc[4][4];
    for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] = 0.0;
    for (int n0 = nA; n0 < nB; n0 += 16) {
        for (int idx = lid; idx < 16 * 64; idx += 256) {
            int nn = idx >> 6, k = idx & 63;
            int n = n0 + nn;
            int b = n / Tout, t = n - b * Tout;
            int o = o0 + k;
            ds[nn][k] = (n < nB && o < cout) ? dy[(b * cout + o) * Tout + t] : 0.0;
            int c = c0 + k;
            float xv = 0.0;
            if (n < nB && c < CK) {
                int i = c / K, j = c - i * K;
                int tin = t * S + j - pad;
                if (tin >= 0 && tin < Tin) xv = x[(b * cin + i) * Tin + tin];
            }
            xs[nn][k] = xv;
        }
        barrier();
        for (int nn = 0; nn < 16; nn++) {
            float dv[4], xv[4];
            for (int p = 0; p < 4; p++) dv[p] = ds[nn][ty + 16 * p];
            for (int q = 0; q < 4; q++) xv[q] = xs[nn][tx + 16 * q];
            for (int p = 0; p < 4; p++) for (int q = 0; q < 4; q++) acc[p][q] += dv[p] * xv[q];
        }
        barrier();
    }
    for (int p = 0; p < 4; p++) {
        int o = o0 + ty + 16 * p;
        if (o >= cout) continue;
        for (int q = 0; q < 4; q++) {
            int c = c0 + tx + 16 * q;
            if (c < CK) part[(split * cout + o) * CK + c] = acc[p][q];
        }
    }
}
"#;

// g[off + i] = sum over splits of part[s][i]
const REDUCE: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer P { float part[]; };
layout(std430, binding = 1) buffer G { float g[]; };
uniform int len, nsplit, off;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= len) return;
    float s = 0.0;
    for (int k = 0; k < nsplit; k++) s += part[k * len + i];
    g[off + i] = s;
}
"#;

// g[off + o] = sum over b, t of dy[b][o][t]  (one work group per o)
const BIAS_GRAD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer D { float dy[]; };
layout(std430, binding = 1) buffer G { float g[]; };
uniform int cout, T, B, off;
shared float red[256];
void main() {
    int o = int(gl_WorkGroupID.x), lid = int(gl_LocalInvocationID.x);
    float s = 0.0;
    for (int n = lid; n < B * T; n += 256) {
        int b = n / T, t = n - b * T;
        s += dy[(b * cout + o) * T + t];
    }
    red[lid] = s;
    barrier();
    for (int k = 128; k > 0; k >>= 1) {
        if (lid < k) red[lid] += red[lid + k];
        barrier();
    }
    if (lid == 0) g[off + o] = red[0];
}
"#;

// Elementwise over [B][C][T] with per-clip lengths.
const ACT_FWD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer Z { float z[]; };
layout(std430, binding = 1) readonly buffer R { float r[]; };
layout(std430, binding = 2) writeonly buffer Y { float y[]; };
layout(std430, binding = 3) readonly buffer L { int lens[]; };
uniform int C, T, n, res;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= n) return;
    int t = i % T, b = i / (C * T);
    y[i] = t < lens[b] ? max(z[i], 0.0) + (res != 0 ? r[i] : 0.0) : 0.0;
}
"#;

const ACT_BWD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer D { float d[]; };
layout(std430, binding = 1) readonly buffer Z { float z[]; };
layout(std430, binding = 2) writeonly buffer O { float o[]; };
layout(std430, binding = 3) readonly buffer L { int lens[]; };
uniform int C, T, n;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= n) return;
    int t = i % T, b = i / (C * T);
    o[i] = (t < lens[b] && z[i] > 0.0) ? d[i] : 0.0;
}
"#;

// o = a + (res ? d : 0), zero past each clip's length (in place on a allowed)
const ADD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) buffer A { float a[]; };
layout(std430, binding = 1) readonly buffer D { float d[]; };
layout(std430, binding = 2) readonly buffer L { int lens[]; };
uniform int C, T, n, res;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= n) return;
    int t = i % T, b = i / (C * T);
    a[i] = t < lens[b] ? a[i] + (res != 0 ? d[i] : 0.0) : 0.0;
}
"#;

// wt[(i*cout + o)*K + K-1-j] = w[woff + (o*cin + i)*K + j]
const TRANSPOSE: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer W { float w[]; };
layout(std430, binding = 1) writeonly buffer T { float wt[]; };
uniform int cin, cout, K, woff;
void main() {
    int idx = int(gl_GlobalInvocationID.x);
    if (idx >= cin * cout * K) return;
    int j = idx % K, r = idx / K, i = r % cin, o = r / cin;
    wt[(i * cout + o) * K + (K - 1 - j)] = w[woff + idx];
}
"#;

// Per-frame normalisation across channels; one thread per (b, t).
const NORM_FWD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer X { float x[]; };
layout(std430, binding = 1) writeonly buffer Y { float y[]; };
layout(std430, binding = 2) writeonly buffer R { float rs[]; };
layout(std430, binding = 3) readonly buffer L { int lens[]; };
uniform int C, T, B;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= B * T) return;
    int b = i / T, t = i - b * T;
    int base = b * C * T + t;
    if (t >= lens[b]) {
        for (int c = 0; c < C; c++) y[base + c * T] = 0.0;
        rs[i] = 0.0;
        return;
    }
    float m = 0.0;
    for (int c = 0; c < C; c++) m += x[base + c * T];
    m /= float(C);
    float v = 0.0;
    for (int c = 0; c < C; c++) { float d = x[base + c * T] - m; v += d * d; }
    float r = 1.0 / sqrt(v / float(C) + 1e-5);
    for (int c = 0; c < C; c++) y[base + c * T] = (x[base + c * T] - m) * r;
    rs[i] = r;
}
"#;

// In place on g: g = rstd * (g - mean(g) - y * mean(g * y)) per frame.
const NORM_BWD: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) buffer G { float g[]; };
layout(std430, binding = 1) readonly buffer Y { float y[]; };
layout(std430, binding = 2) readonly buffer R { float rs[]; };
uniform int C, T, B;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= B * T) return;
    int b = i / T, t = i - b * T;
    int base = b * C * T + t;
    float mg = 0.0, mgy = 0.0;
    for (int c = 0; c < C; c++) { float gv = g[base + c * T]; mg += gv; mgy += gv * y[base + c * T]; }
    mg /= float(C);
    mgy /= float(C);
    float r = rs[i];
    for (int c = 0; c < C; c++) { int k = base + c * T; g[k] = r * (g[k] - mg - y[k] * mgy); }
}
"#;

const SUMSQ: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) readonly buffer G { float g[]; };
layout(std430, binding = 1) writeonly buffer P { float part[]; };
uniform int n;
shared float red[256];
void main() {
    int lid = int(gl_LocalInvocationID.x);
    float s = 0.0;
    for (int i = int(gl_WorkGroupID.x) * 256 + lid; i < n; i += 256 * 256) s += g[i] * g[i];
    red[lid] = s;
    barrier();
    for (int k = 128; k > 0; k >>= 1) {
        if (lid < k) red[lid] += red[lid + k];
        barrier();
    }
    if (lid == 0) part[gl_WorkGroupID.x] = red[0];
}
"#;

const ADAM: &str = r#"
layout(local_size_x = 256) in;
layout(std430, binding = 0) buffer P { float p[]; };
layout(std430, binding = 1) readonly buffer G { float g[]; };
layout(std430, binding = 2) buffer M { float m[]; };
layout(std430, binding = 3) buffer V { float v[]; };
uniform int n;
uniform float lr, c1, c2, scale;
void main() {
    int i = int(gl_GlobalInvocationID.x);
    if (i >= n) return;
    float gi = g[i] * scale;
    m[i] = 0.9 * m[i] + 0.1 * gi;
    v[i] = 0.999 * v[i] + 0.001 * gi * gi;
    p[i] -= lr * (m[i] / c1) / (sqrt(v[i] / c2) + 1e-8);
}
"#;

struct Layer {
    cin: usize,
    cout: usize,
    k: usize,
    stride: usize,
    woff: usize,
    boff: usize,
}

pub struct GpuTrainer {
    gl: Gl,
    p_fwd: Prog,
    p_dw: Prog,
    p_reduce: Prog,
    p_bias: Prog,
    p_act: Prog,
    p_actb: Prog,
    p_add: Prog,
    p_tr: Prog,
    p_sumsq: Prog,
    p_adam: Prog,
    p_nf: Prog,
    p_nb: Prog,
    norm: bool,
    ns: Vec<Buf>, // normalised input of each layer after the first
    rs: Vec<Buf>, // 1/std per frame of each normalised layer
    layers: Vec<Layer>,
    nparams: usize,
    params: Buf,
    grads: Buf,
    m: Buf,
    v: Buf,
    step: i32,
    xs: Vec<Buf>, // input of each layer
    zs: Vec<Buf>, // output (pre-activation) of each layer
    d1: Buf,
    d2: Buf,
    wt: Buf,
    part: Buf,
    sums: Buf,
    lens0: Buf,
    lens1: Buf,
}

const NSPLIT: usize = 8;

impl GpuTrainer {
    pub fn new(model: &Model) -> Result<GpuTrainer, String> {
        let gl = Gl::new()?;
        let u = |s: &str| format!("{HEAD}{s}");
        let conv_u = ["cin", "cout", "K", "S", "Tin", "Tout", "pad", "woff", "boff", "hasBias", "B", "nsplit"];
        let el = ["C", "T", "n", "res"];
        let p_fwd = gl.program(&u(CONV_FWD), &conv_u)?;
        let p_dw = gl.program(&u(CONV_DW), &conv_u)?;
        let p_reduce = gl.program(&u(REDUCE), &["len", "nsplit", "off"])?;
        let p_bias = gl.program(&u(BIAS_GRAD), &["cout", "T", "B", "off"])?;
        let p_act = gl.program(&u(ACT_FWD), &el)?;
        let p_actb = gl.program(&u(ACT_BWD), &el)?;
        let p_add = gl.program(&u(ADD), &el)?;
        let p_tr = gl.program(&u(TRANSPOSE), &["cin", "cout", "K", "woff"])?;
        let p_sumsq = gl.program(&u(SUMSQ), &["n"])?;
        let p_adam = gl.program(&u(ADAM), &["n", "lr", "c1", "c2", "scale"])?;
        let p_nf = gl.program(&u(NORM_FWD), &["C", "T", "B"])?;
        let p_nb = gl.program(&u(NORM_BWD), &["C", "T", "B"])?;
        let mut layers = Vec::new();
        let mut flat = Vec::new();
        for l in &model.layers {
            if l.k > 11 || l.stride > 2 {
                return Err("layer shape not supported on the GPU".into());
            }
            let woff = flat.len();
            flat.extend_from_slice(&l.w);
            let boff = flat.len();
            flat.extend_from_slice(&l.b);
            layers.push(Layer { cin: l.cin, cout: l.cout, k: l.k, stride: l.stride, woff, boff });
        }
        let n = flat.len();
        let params = gl.buffer(n);
        gl.upload(&params, 0, &flat);
        let grads = gl.buffer(n);
        let (m, v) = (gl.buffer(n), gl.buffer(n));
        let zeros = vec![0f32; n];
        gl.upload(&m, 0, &zeros);
        gl.upload(&v, 0, &zeros);
        let nl = layers.len();
        let xs = (0..nl).map(|_| gl.buffer(1)).collect();
        let zs = (0..nl).map(|_| gl.buffer(1)).collect();
        let ns = (0..nl).map(|_| gl.buffer(1)).collect();
        let rs = (0..nl).map(|_| gl.buffer(1)).collect();
        let (d1, d2, wt, part, sums) = (gl.buffer(1), gl.buffer(1), gl.buffer(1), gl.buffer(1), gl.buffer(256));
        let (lens0, lens1) = (gl.buffer(256), gl.buffer(256));
        Ok(GpuTrainer { gl, p_fwd, p_dw, p_reduce, p_bias, p_act, p_actb, p_add, p_tr, p_sumsq, p_adam, p_nf, p_nb, norm: model.norm, ns, rs, layers, nparams: n, params, grads, m, v, step: 0, xs, zs, d1, d2, wt, part, sums, lens0, lens1 })
    }

    pub fn renderer(&self) -> &str {
        &self.gl.renderer
    }

    /// Copy the GPU's weights into `model`.
    pub fn download(&self, model: &mut Model) {
        let mut flat = vec![0f32; self.nparams];
        self.gl.download(&self.params, 0, &mut flat);
        for (l, m) in self.layers.iter().zip(model.layers.iter_mut()) {
            let wl = m.w.len();
            m.w.copy_from_slice(&flat[l.woff..l.woff + wl]);
            let bl = m.b.len();
            m.b.copy_from_slice(&flat[l.boff..l.boff + bl]);
        }
    }

    /// Forward only for recognising: logits channel-major `[VOCAB][to]`, same
    /// layout as [`Model::infer`]. GPU-first path for Captions → Transcribe.
    pub fn infer(&mut self, feats: &[f32], t: usize) -> (Vec<f32>, usize) {
        let mels = self.layers[0].cin;
        assert!(t > 0 && feats.len() >= mels * t, "features length");
        let tin = t;
        let t1 = tin.div_ceil(2);
        let to = t1; // first layer stride 2; later layers stride 1
        let b = 1usize;
        let nl = self.layers.len();
        let gl = &self.gl;
        let mut x0 = vec![0f32; b * mels * tin];
        for m in 0..mels {
            x0[m * tin..m * tin + t].copy_from_slice(&feats[m * t..(m + 1) * t]);
        }
        let l0 = [tin as i32];
        let l1 = [to as i32];
        gl.ensure(&mut self.lens0, b);
        gl.ensure(&mut self.lens1, b);
        gl.upload(&self.lens0, 0, &l0);
        gl.upload(&self.lens1, 0, &l1);
        gl.ensure(&mut self.xs[0], x0.len());
        gl.upload(&self.xs[0], 0, &x0);
        for li in 0..nl {
            let c = self.layers[li].cout;
            gl.ensure(&mut self.zs[li], b * c * t1);
            if li > 0 {
                gl.ensure(&mut self.ns[li], b * self.layers[li].cin * t1);
                gl.ensure(&mut self.rs[li], b * t1);
            }
            if li + 1 < nl {
                gl.ensure(&mut self.xs[li + 1], b * c * t1);
            }
        }
        for li in 0..nl {
            let l = &self.layers[li];
            let lt = if li == 0 { tin } else { t1 };
            if self.norm && li > 0 {
                let ints = [("C", l.cin as i32), ("T", t1 as i32), ("B", b as i32)];
                gl.run(&self.p_nf, &[&self.xs[li], &self.ns[li], &self.rs[li], &self.lens1], &ints, &[], ((b * t1).div_ceil(256) as u32, 1, 1));
            }
            let cin_buf = if self.norm && li > 0 { &self.ns[li] } else { &self.xs[li] };
            self.conv(l, cin_buf, &self.zs[li], b, lt, None);
            if li + 1 < nl {
                let n = b * l.cout * t1;
                let ints = [("C", l.cout as i32), ("T", t1 as i32), ("n", n as i32), ("res", (li > 0) as i32)];
                gl.run(&self.p_act, &[&self.zs[li], &self.xs[li], &self.xs[li + 1], &self.lens1], &ints, &[], (n.div_ceil(256) as u32, 1, 1));
            }
        }
        let mut logits = vec![0f32; VOCAB * t1];
        gl.download(&self.zs[nl - 1], 0, &mut logits);
        // Trim padded frames (tin may be even; to matches real length).
        if to < t1 {
            let mut slim = vec![0f32; VOCAB * to];
            for v in 0..VOCAB {
                slim[v * to..(v + 1) * to].copy_from_slice(&logits[v * t1..v * t1 + to]);
            }
            (slim, to)
        } else {
            (logits, to)
        }
    }

    fn conv(&self, l: &Layer, x: &Buf, y: &Buf, b: usize, tin: usize, w: Option<(&Buf, usize, usize, usize, usize)>) {
        // w: (buffer, woff, boff, cin, cout) when not the layer's own weights
        let (wb, woff, boff, cin, cout, s, has_bias) = match w {
            Some((wb, wo, bo, ci, co)) => (wb, wo, bo, ci, co, 1, 0),
            None => (&self.params, l.woff, l.boff, l.cin, l.cout, l.stride, 1),
        };
        let tout = tin.div_ceil(s);
        let ints = [("cin", cin as i32), ("cout", cout as i32), ("K", l.k as i32), ("S", s as i32), ("Tin", tin as i32), ("Tout", tout as i32), ("pad", (l.k / 2) as i32), ("woff", woff as i32), ("boff", boff as i32), ("hasBias", has_bias)];
        self.gl.run(&self.p_fwd, &[x, wb, y], &ints, &[], (tout.div_ceil(64) as u32, cout.div_ceil(64) as u32, b as u32));
    }

    /// Forward + backward on the GPU; fills `self.grads`. Returns (loss sum, clips used).
    fn gradients(&mut self, batch: &[(Vec<f32>, usize, Vec<usize>)]) -> (f32, usize) {
        let gl = &self.gl;
        let b = batch.len();
        let tin = batch.iter().map(|x| x.1).max().unwrap_or(1);
        let t1 = tin.div_ceil(2);
        let nl = self.layers.len();
        let mels = self.layers[0].cin;
        // Inputs, zero-padded to the longest clip.
        let mut x0 = vec![0f32; b * mels * tin];
        for (bi, (f, t, _)) in batch.iter().enumerate() {
            for m in 0..mels {
                x0[(bi * mels + m) * tin..(bi * mels + m) * tin + t].copy_from_slice(&f[m * t..(m + 1) * t]);
            }
        }
        let l0: Vec<i32> = batch.iter().map(|x| x.1 as i32).collect();
        let l1: Vec<i32> = batch.iter().map(|x| x.1.div_ceil(2) as i32).collect();
        gl.ensure(&mut self.lens0, b);
        gl.ensure(&mut self.lens1, b);
        gl.upload(&self.lens0, 0, &l0);
        gl.upload(&self.lens1, 0, &l1);
        gl.ensure(&mut self.xs[0], x0.len());
        gl.upload(&self.xs[0], 0, &x0);
        let cmax = self.layers.iter().map(|l| l.cout.max(l.cin)).max().unwrap_or(1);
        for li in 0..nl {
            let c = self.layers[li].cout;
            gl.ensure(&mut self.zs[li], b * c * t1);
            if li > 0 {
                gl.ensure(&mut self.ns[li], b * self.layers[li].cin * t1);
                gl.ensure(&mut self.rs[li], b * t1);
            }
            if li + 1 < nl {
                gl.ensure(&mut self.xs[li + 1], b * c * t1);
            }
        }
        gl.ensure(&mut self.d1, b * cmax * t1);
        gl.ensure(&mut self.d2, b * cmax * t1);
        let wmax = self.layers.iter().map(|l| l.cin * l.cout * l.k).max().unwrap_or(1);
        gl.ensure(&mut self.wt, wmax);
        gl.ensure(&mut self.part, NSPLIT * wmax);
        // Forward.
        for li in 0..nl {
            let l = &self.layers[li];
            let lt = if li == 0 { tin } else { t1 };
            if self.norm && li > 0 {
                let ints = [("C", l.cin as i32), ("T", t1 as i32), ("B", b as i32)];
                gl.run(&self.p_nf, &[&self.xs[li], &self.ns[li], &self.rs[li], &self.lens1], &ints, &[], ((b * t1).div_ceil(256) as u32, 1, 1));
            }
            let cin_buf = if self.norm && li > 0 { &self.ns[li] } else { &self.xs[li] };
            self.conv(l, cin_buf, &self.zs[li], b, lt, None);
            if li + 1 < nl {
                let n = b * l.cout * t1;
                let ints = [("C", l.cout as i32), ("T", t1 as i32), ("n", n as i32), ("res", (li > 0) as i32)];
                gl.run(&self.p_act, &[&self.zs[li], &self.xs[li], &self.xs[li + 1], &self.lens1], &ints, &[], (n.div_ceil(256) as u32, 1, 1));
            }
        }
        // CTC on the CPU, in parallel.
        let mut logits = vec![0f32; b * VOCAB * t1];
        gl.download(&self.zs[nl - 1], 0, &mut logits);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let per = b.div_ceil(threads).max(1);
        let res: Vec<Option<(f32, Vec<f32>)>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..b)
                .collect::<Vec<_>>()
                .chunks(per)
                .map(|ch| {
                    let ch = ch.to_vec();
                    let logits = &logits;
                    sc.spawn(move || {
                        ch.iter()
                            .map(|&bi| {
                                let to = batch[bi].1.div_ceil(2);
                                let mut lg = vec![0f32; VOCAB * to];
                                for v in 0..VOCAB {
                                    lg[v * to..(v + 1) * to].copy_from_slice(&logits[(bi * VOCAB + v) * t1..(bi * VOCAB + v) * t1 + to]);
                                }
                                ctc(&lg, to, &batch[bi].2)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
        });
        let mut dl = vec![0f32; b * VOCAB * t1];
        let (mut loss, mut used) = (0f32, 0usize);
        for (bi, r) in res.into_iter().enumerate() {
            if let Some((l, g)) = r {
                let to = batch[bi].1.div_ceil(2);
                for v in 0..VOCAB {
                    dl[(bi * VOCAB + v) * t1..(bi * VOCAB + v) * t1 + to].copy_from_slice(&g[v * to..(v + 1) * to]);
                }
                loss += l;
                used += 1;
            }
        }
        gl.upload(&self.d1, 0, &dl);
        // Backward: d1 holds the gradient of the current layer's output.
        for li in (0..nl).rev() {
            let l = &self.layers[li];
            let lt = if li == 0 { tin } else { t1 };
            let n_out = b * l.cout * t1;
            let el = |c: usize, n: usize, res: bool| [("C", c as i32), ("T", t1 as i32), ("n", n as i32), ("res", res as i32)];
            // dz (into d2) through the ReLU; the last layer has none.
            let dz = if li + 1 < nl {
                gl.run(&self.p_actb, &[&self.d1, &self.zs[li], &self.d2, &self.lens1], &el(l.cout, n_out, false), &[], (n_out.div_ceil(256) as u32, 1, 1));
                &self.d2
            } else {
                &self.d1
            };
            // Weight and bias gradients.
            let ck = l.cin * l.k;
            let ints = [("cin", l.cin as i32), ("cout", l.cout as i32), ("K", l.k as i32), ("S", l.stride as i32), ("Tin", lt as i32), ("Tout", t1 as i32), ("pad", (l.k / 2) as i32), ("B", b as i32), ("nsplit", NSPLIT as i32)];
            let cin_buf = if self.norm && li > 0 { &self.ns[li] } else { &self.xs[li] };
            gl.run(&self.p_dw, &[cin_buf, dz, &self.part], &ints, &[], (ck.div_ceil(64) as u32, l.cout.div_ceil(64) as u32, NSPLIT as u32));
            let len = l.cout * ck;
            gl.run(&self.p_reduce, &[&self.part, &self.grads], &[("len", len as i32), ("nsplit", NSPLIT as i32), ("off", l.woff as i32)], &[], (len.div_ceil(256) as u32, 1, 1));
            gl.run(&self.p_bias, &[dz, &self.grads], &[("cout", l.cout as i32), ("T", t1 as i32), ("B", b as i32), ("off", l.boff as i32)], &[], (l.cout as u32, 1, 1));
            if li == 0 {
                break;
            }
            // dx = transposed convolution of dz; plus the residual path.
            let wn = l.cin * l.cout * l.k;
            gl.run(&self.p_tr, &[&self.params, &self.wt], &[("cin", l.cin as i32), ("cout", l.cout as i32), ("K", l.k as i32), ("woff", l.woff as i32)], &[], (wn.div_ceil(256) as u32, 1, 1));
            let dz_is_d1 = li + 1 == nl;
            if dz_is_d1 {
                self.conv(l, &self.d1, &self.d2, b, t1, Some((&self.wt, 0, 0, l.cout, l.cin)));
                if self.norm {
                    gl.run(&self.p_nb, &[&self.d2, &self.ns[li], &self.rs[li]], &[("C", l.cin as i32), ("T", t1 as i32), ("B", b as i32)], &[], ((b * t1).div_ceil(256) as u32, 1, 1));
                }
                let n_in = b * l.cin * t1;
                gl.run(&self.p_add, &[&self.d2, &self.d1, &self.lens1], &el(l.cin, n_in, false), &[], (n_in.div_ceil(256) as u32, 1, 1));
                std::mem::swap(&mut self.d1, &mut self.d2);
            } else {
                // dz in d2, incoming gradient in d1: dx = conv(d2) + d1 -> written into zs[li] (no longer needed), then swapped into d1.
                let n_in = b * l.cin * t1;
                self.conv(l, &self.d2, &self.zs[li], b, t1, Some((&self.wt, 0, 0, l.cout, l.cin)));
                if self.norm {
                    gl.run(&self.p_nb, &[&self.zs[li], &self.ns[li], &self.rs[li]], &[("C", l.cin as i32), ("T", t1 as i32), ("B", b as i32)], &[], ((b * t1).div_ceil(256) as u32, 1, 1));
                }
                gl.run(&self.p_add, &[&self.zs[li], &self.d1, &self.lens1], &el(l.cin, n_in, true), &[], (n_in.div_ceil(256) as u32, 1, 1));
                std::mem::swap(&mut self.d1, &mut self.zs[li]);
            }
        }
        (loss, used)
    }

    /// One training step: returns the mean loss.
    pub fn train_batch(&mut self, batch: &[(Vec<f32>, usize, Vec<usize>)], lr: f32) -> f32 {
        let (loss, used) = self.gradients(batch);
        if used == 0 {
            return f32::NAN;
        }
        let scale = 1.0 / used as f32;
        // Clip by global norm 5, as the CPU path.
        let gl = &self.gl;
        gl.run(&self.p_sumsq, &[&self.grads, &self.sums], &[("n", self.nparams as i32)], &[], (256, 1, 1));
        let mut parts = [0f32; 256];
        gl.download(&self.sums, 0, &mut parts);
        let norm = parts.iter().map(|v| *v as f64).sum::<f64>().sqrt() as f32 * scale;
        let clip = if norm > 5.0 { 5.0 / norm } else { 1.0 };
        self.step += 1;
        let (c1, c2) = (1.0 - 0.9f32.powi(self.step), 1.0 - 0.999f32.powi(self.step));
        gl.run(&self.p_adam, &[&self.params, &self.grads, &self.m, &self.v], &[("n", self.nparams as i32)], &[("lr", lr), ("c1", c1), ("c2", c2), ("scale", scale * clip)], (self.nparams.div_ceil(256) as u32, 1, 1));
        loss / used as f32
    }

    /// The gradients of one batch as per-layer (w, b) - for checking against the CPU.
    #[cfg(test)]
    pub fn debug_gradients(&mut self, batch: &[(Vec<f32>, usize, Vec<usize>)]) -> Vec<(Vec<f32>, Vec<f32>)> {
        self.gradients(batch);
        let mut flat = vec![0f32; self.nparams];
        self.gl.download(&self.grads, 0, &mut flat);
        self.layers.iter().map(|l| (flat[l.woff..l.woff + l.cin * l.cout * l.k].to_vec(), flat[l.boff..l.boff + l.cout].to_vec())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::speech::{labels, MELS};

    /// GPU gradients equal the CPU's for clips of different lengths.
    #[test]
    fn gpu_matches_cpu() {
        for k in [5, 9] {
            gpu_matches_cpu_with(Model::with_kernel(32, 2, k));
        }
    }

    /// GPU infer matches CPU `Model::infer` on the same features.
    #[test]
    fn gpu_infer_matches_cpu() {
        let model = Model::with_kernel(32, 2, 5);
        let Ok(mut g) = GpuTrainer::new(&model) else {
            eprintln!("no GPU compute: skipped");
            return;
        };
        let t = 120usize;
        let feats: Vec<f32> = (0..MELS * t).map(|k| ((k * 37) % 23) as f32 / 11.0 - 1.0).collect();
        let (cg, ct) = model.infer(&feats, t);
        let (gg, gt) = g.infer(&feats, t);
        assert_eq!(ct, gt, "output length");
        assert_eq!(cg.len(), gg.len());
        let err = cg.iter().zip(&gg).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(err < 1e-3, "max abs logit err {err}");
    }

    fn gpu_matches_cpu_with(model: Model) {
        let Ok(mut g) = GpuTrainer::new(&model) else {
            eprintln!("no GPU compute: skipped");
            return;
        };
        let mk = |t: usize, s: usize| -> (Vec<f32>, usize, Vec<usize>) { ((0..MELS * t).map(|k| ((k * 37 + s * 11) % 23) as f32 / 11.0 - 1.0).collect(), t, labels("hi there")) };
        let batch = vec![mk(150, 1), mk(97, 2), mk(120, 3)];
        let gg = g.debug_gradients(&batch);
        let mut cg = model.zero_like();
        for (f, t, lab) in &batch {
            let (lg, to, cache) = model.forward(f, *t);
            let (_, dl) = ctc(&lg, to, lab).unwrap();
            model.backward(&cache, &dl, &mut cg);
        }
        for (li, (c, (gw, gb))) in cg.iter().zip(&gg).enumerate() {
            let scale = c.w.iter().map(|v| v.abs()).fold(0f32, f32::max).max(1e-6);
            let err = c.w.iter().zip(gw).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max) / scale;
            let errb = c.b.iter().zip(gb).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max) / c.b.iter().map(|v| v.abs()).fold(1e-6f32, f32::max);
            eprintln!("layer {li}: max relative error w {err:.2e} b {errb:.2e}");
            assert!(err < 1e-3 && errb < 1e-3, "layer {li}");
        }
        eprintln!("GPU: {}", g.renderer());
    }

    /// GPU training speed: cargo test --release bench_gpu -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_gpu() {
        let model = Model::new(256, 8);
        let mut g = GpuTrainer::new(&model).unwrap();
        let nb: usize = std::env::var("TIEPHOID_N").ok().and_then(|v| v.parse().ok()).unwrap_or(24);
        let batch: Vec<(Vec<f32>, usize, Vec<usize>)> = (0..nb).map(|i| ((0..MELS * 500).map(|k| ((k * 7 + i) % 13) as f32 / 6.0 - 1.0).collect(), 500, labels("the quick brown fox jumps over the lazy dog"))).collect();
        g.train_batch(&batch, 1e-4);
        let t0 = std::time::Instant::now();
        for _ in 0..5 {
            g.train_batch(&batch, 1e-4);
        }
        g.gl.finish();
        let per = t0.elapsed().as_secs_f64() / 5.0;
        eprintln!("GPU C256 B8: {per:.3} s per batch of {nb} x 5 s = {:.0}x real time", nb as f64 * 5.0 / per);
    }
}
