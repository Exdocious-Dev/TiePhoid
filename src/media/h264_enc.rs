//! Tiephoid's own H.264 encoder (ITU-T H.264), so exports need nothing from
//! the operating system. Constrained Baseline: I and P pictures, CAVLC.
//!
//! - I pictures: Intra_16x16 (vertical, horizontal, DC) with DC chroma.
//! - P pictures: P_L0_16x16 with a quarter-sample motion search (whole
//!   samples, then half and quarter), P_Skip, and intra macroblocks where they
//!   cost less.
//! - Macroblocks are rebuilt with the decoder's own formulas (8.5) as they're
//!   coded (intra prediction needs them); the finished picture then goes through
//!   Tiephoid's own decoder, whose deblocked picture is the next reference, so
//!   the encoder predicts from exactly what any decoder shows.
//! - A bit rate target sets the quantiser picture by picture.
//!
//! Output: an avcC configuration record and, per picture, length-prefixed NAL
//! units (MP4 samples).

use super::h264_spec::{CBP_INTER, CBP_INTRA, CHROMA_QP, COEFF_TOKEN, RUN_BEFORE, TOTAL_ZEROS, TOTAL_ZEROS_CDC, ZIGZAG_8X8};

// ---------------------------------------------------------------------------
// Bits

struct BitWriter {
    out: Vec<u8>,
    cur: u64,
    n: u32,
}

impl BitWriter {
    fn new() -> Self {
        BitWriter { out: Vec::new(), cur: 0, n: 0 }
    }
    /// `len` bits of `v`, most significant first.
    fn u(&mut self, len: u32, v: u32) {
        if len == 0 {
            return;
        }
        self.cur = (self.cur << len) | (v as u64 & ((1u64 << len) - 1));
        self.n += len;
        while self.n >= 8 {
            self.n -= 8;
            self.out.push((self.cur >> self.n) as u8);
        }
        self.cur &= (1u64 << self.n) - 1;
    }
    /// Bits written so far.
    fn bits(&self) -> usize {
        self.out.len() * 8 + self.n as usize
    }
    /// Everything `o` holds, after what's here.
    fn append(&mut self, o: &BitWriter) {
        for b in &o.out {
            self.u(8, *b as u32);
        }
        self.u(o.n, o.cur as u32);
    }
    fn flag(&mut self, b: bool) {
        self.u(1, b as u32);
    }
    /// ue(v), Exp-Golomb (9.1).
    fn ue(&mut self, v: u32) {
        let x = v as u64 + 1;
        let bits = 64 - x.leading_zeros();
        self.u(bits - 1, 0);
        // Up to 33 bits: written in two parts.
        if bits > 32 {
            self.u(bits - 32, (x >> 32) as u32);
            self.u(32, x as u32);
        } else {
            self.u(bits, x as u32);
        }
    }
    /// se(v) (9.1.1).
    fn se(&mut self, v: i32) {
        self.ue(if v > 0 { (2 * v - 1) as u32 } else { (-2 * v) as u32 });
    }
    /// rbsp_trailing_bits.
    fn trailing(&mut self) {
        self.u(1, 1);
        if self.n > 0 {
            self.u(8 - self.n, 0);
        }
    }
    fn into_bytes(mut self) -> Vec<u8> {
        if self.n > 0 {
            let pad = 8 - self.n;
            self.u(pad, 0);
        }
        self.out
    }
}

/// A NAL unit from its RBSP: header byte, emulation prevention (7.4.1).
fn nal(ref_idc: u8, kind: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(rbsp.len() + 8);
    o.push((ref_idc << 5) | kind);
    let mut zeros = 0;
    for &b in rbsp {
        if zeros >= 2 && b <= 3 {
            o.push(3);
            zeros = 0;
        }
        o.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    o
}

// ---------------------------------------------------------------------------
// Transform and quantisation (the decoder's formulas for the way back)

const NORM4: [[i32; 3]; 6] = [[10, 16, 13], [11, 18, 14], [13, 20, 16], [14, 23, 18], [16, 25, 20], [18, 29, 23]];
/// Forward quantisation multipliers by qp % 6 and position class.
const MF: [[i32; 3]; 6] = [[13107, 5243, 8066], [11916, 4660, 7490], [10082, 4194, 6554], [9362, 3647, 5825], [8192, 3355, 5243], [7282, 2893, 4559]];
/// 4x4 zig-zag scan: scan position -> raster index.
const ZZ4: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];

fn class(idx: usize) -> usize {
    let (i, j) = (idx / 4, idx % 4);
    match (i & 1, j & 1) {
        (0, 0) => 0,
        (1, 1) => 1,
        _ => 2,
    }
}

/// The core forward transform of a 4x4 residual (raster).
fn fdct4(x: &[i32; 16]) -> [i32; 16] {
    let mut t = [0i32; 16];
    for i in 0..4 {
        let r = &x[i * 4..i * 4 + 4];
        let (s03, d03, s12, d12) = (r[0] + r[3], r[0] - r[3], r[1] + r[2], r[1] - r[2]);
        t[i * 4] = s03 + s12;
        t[i * 4 + 1] = 2 * d03 + d12;
        t[i * 4 + 2] = s03 - s12;
        t[i * 4 + 3] = d03 - 2 * d12;
    }
    let mut y = [0i32; 16];
    for j in 0..4 {
        let (a, b, c, d) = (t[j], t[4 + j], t[8 + j], t[12 + j]);
        let (s03, d03, s12, d12) = (a + d, a - d, b + c, b - c);
        y[j] = s03 + s12;
        y[4 + j] = 2 * d03 + d12;
        y[8 + j] = s03 - s12;
        y[12 + j] = d03 - 2 * d12;
    }
    y
}

/// Levels from transform coefficients; `skip_dc` leaves position 0 (DC coded apart).
fn quant4(y: &[i32; 16], qp: i32, intra: bool, skip_dc: bool) -> [i32; 16] {
    let (m, e) = ((qp % 6) as usize, qp / 6);
    let qbits = 15 + e;
    let f = (1i64 << qbits) / if intra { 3 } else { 6 };
    let mut l = [0i32; 16];
    for idx in 0..16 {
        if skip_dc && idx == 0 {
            continue;
        }
        let v = ((y[idx].unsigned_abs() as i64 * MF[m][class(idx)] as i64 + f) >> qbits) as i32;
        l[idx] = if y[idx] < 0 { -v } else { v }.clamp(-2047, 2047);
    }
    l
}

fn dequant4(blk: &mut [i32; 16], qp: i32, keep_dc: bool) {
    let (m, e) = ((qp % 6) as usize, qp / 6);
    for idx in 0..16 {
        if keep_dc && idx == 0 {
            continue;
        }
        let v = blk[idx] * 16 * NORM4[m][class(idx)];
        blk[idx] = if qp >= 24 { v << (e - 4) } else { (v + (1 << (3 - e))) >> (4 - e) };
    }
}

fn idct4(blk: &mut [i32; 16]) {
    for i in 0..4 {
        let d = &mut blk[i * 4..i * 4 + 4];
        let e0 = d[0] + d[2];
        let e1 = d[0] - d[2];
        let e2 = (d[1] >> 1) - d[3];
        let e3 = d[1] + (d[3] >> 1);
        d[0] = e0 + e3;
        d[1] = e1 + e2;
        d[2] = e1 - e2;
        d[3] = e0 - e3;
    }
    for j in 0..4 {
        let (f0, f1, f2, f3) = (blk[j], blk[4 + j], blk[8 + j], blk[12 + j]);
        let g0 = f0 + f2;
        let g1 = f0 - f2;
        let g2 = (f1 >> 1) - f3;
        let g3 = f1 + (f3 >> 1);
        blk[j] = (g0 + g3 + 32) >> 6;
        blk[4 + j] = (g1 + g2 + 32) >> 6;
        blk[8 + j] = (g1 - g2 + 32) >> 6;
        blk[12 + j] = (g0 - g3 + 32) >> 6;
    }
}

/// 4x4 Hadamard (the luma DC transform, both ways; raster).
fn hadamard4(c: &[i32; 16]) -> [i32; 16] {
    let mut f = [0i32; 16];
    for i in 0..4 {
        let (a, b, cc, d) = (c[i * 4], c[i * 4 + 1], c[i * 4 + 2], c[i * 4 + 3]);
        f[i * 4] = a + b + cc + d;
        f[i * 4 + 1] = a + b - cc - d;
        f[i * 4 + 2] = a - b - cc + d;
        f[i * 4 + 3] = a - b + cc - d;
    }
    let mut o = [0i32; 16];
    for j in 0..4 {
        let (a, b, cc, d) = (f[j], f[4 + j], f[8 + j], f[12 + j]);
        o[j] = a + b + cc + d;
        o[4 + j] = a + b - cc - d;
        o[8 + j] = a - b - cc + d;
        o[12 + j] = a - b + cc - d;
    }
    o
}

fn hadamard2(c: &[i32; 4]) -> [i32; 4] {
    [c[0] + c[1] + c[2] + c[3], c[0] - c[1] + c[2] - c[3], c[0] + c[1] - c[2] - c[3], c[0] - c[1] - c[2] + c[3]]
}

fn chroma_qp(qp: i32) -> i32 {
    CHROMA_QP[qp.clamp(0, 51) as usize] as i32
}

// ---------------------------------------------------------------------------
// CAVLC (9.2), the mirror of the decoder's reading

/// residual_block_cavlc for `coef` (scan order, `max` entries); returns TotalCoeff.
fn cavlc_block(w: &mut BitWriter, nc: i32, coef: &[i32]) -> u8 {
    let max = coef.len();
    let nz: Vec<(usize, i32)> = coef.iter().enumerate().filter(|(_, v)| **v != 0).map(|(i, v)| (i, *v)).collect();
    let tc = nz.len();
    // Trailing ones: up to three +-1 at the high-frequency end.
    let mut t1 = 0;
    for &(_, v) in nz.iter().rev() {
        if v.abs() == 1 && t1 < 3 {
            t1 += 1;
        } else {
            break;
        }
    }
    let ti = match nc {
        -1 => 4,
        0..=1 => 0,
        2..=3 => 1,
        4..=7 => 2,
        _ => 3,
    };
    let [code, len] = COEFF_TOKEN[ti][tc][t1];
    w.u(len as u32, code as u32);
    if tc == 0 {
        return 0;
    }
    // Levels, highest frequency first.
    let levels: Vec<i32> = nz.iter().rev().map(|(_, v)| *v).collect();
    for lv in levels.iter().take(t1) {
        w.flag(*lv < 0);
    }
    let mut sl: u32 = if tc > 10 && t1 < 3 { 1 } else { 0 };
    for (i, &lv) in levels.iter().enumerate().skip(t1) {
        let mut code = if lv > 0 { 2 * lv - 2 } else { -2 * lv - 1 };
        if i == t1 && t1 < 3 {
            code -= 2;
        }
        let code = code as u32;
        if sl == 0 {
            if code < 14 {
                w.u(code, 0);
                w.u(1, 1);
            } else if code < 30 {
                w.u(14, 0);
                w.u(1, 1);
                w.u(4, code - 14);
            } else {
                w.u(15, 0);
                w.u(1, 1);
                w.u(12, code - 30);
            }
        } else if code < (15 << sl) {
            w.u(code >> sl, 0);
            w.u(1, 1);
            w.u(sl, code & ((1 << sl) - 1));
        } else {
            w.u(15, 0);
            w.u(1, 1);
            w.u(12, code - (15 << sl));
        }
        if sl == 0 {
            sl = 1;
        }
        if lv.abs() > (3 << (sl - 1)) && sl < 6 {
            sl += 1;
        }
    }
    // total_zeros: zeros below the last coefficient.
    let last = nz[tc - 1].0;
    let mut zeros = last + 1 - tc;
    if tc < max {
        let [code, len] = if max == 4 { TOTAL_ZEROS_CDC[tc][zeros] } else { TOTAL_ZEROS[tc][zeros] };
        w.u(len as u32, code as u32);
    }
    // run_before, highest frequency first.
    for k in (1..tc).rev() {
        if zeros == 0 {
            break;
        }
        let run = nz[k].0 - nz[k - 1].0 - 1;
        let [code, len] = RUN_BEFORE[zeros.min(7)][run];
        w.u(len as u32, code as u32);
        zeros -= run;
    }
    tc as u8
}

/// coded_block_pattern codeNum for an inter macroblock (Table 9-4).
fn cbp_code_inter(cbp: u8) -> u32 {
    CBP_INTER.iter().position(|c| *c == cbp).unwrap_or(0) as u32
}

// ---------------------------------------------------------------------------
// The encoder

/// One plane with its size.
#[derive(Clone)]
struct Plane {
    d: Vec<u8>,
    w: usize,
    h: usize,
}

impl Plane {
    fn new(w: usize, h: usize, v: u8) -> Self {
        Plane { d: vec![v; w * h], w, h }
    }
    #[inline]
    fn at(&self, x: isize, y: isize) -> u8 {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.d[y * self.w + x]
    }
}

/// What later macroblocks need to know about one already coded.
#[derive(Clone, Copy, Default)]
struct MbInfo {
    intra: bool,
    /// Intra_4x4 prediction modes (raster 4x4 blocks); None: not an Intra_4x4 macroblock.
    modes: Option<[u8; 16]>,
    mv: (i32, i32),
    /// Coefficients per 4x4 block (luma raster 16, then Cb 4, Cr 4), for nC.
    nz: [u8; 24],
}

/// Encoder settings.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    /// Bits a second to aim for (0 = a fixed quantiser, `qp`).
    pub bitrate: u64,
    pub qp: i32,
    /// A key (IDR) picture at least this often, in pictures.
    pub gop: u32,
    /// CABAC entropy coding (Main profile; ~10-15% smaller) instead of CAVLC
    /// (Constrained Baseline).
    pub cabac: bool,
    /// A B picture between reference pictures (CABAC streams only).
    pub bframes: bool,
}

/// A coded picture: its access unit, in decoding order.
pub struct Coded {
    pub data: Vec<u8>,
    pub key: bool,
    /// Its place in display order (input order).
    pub display: u64,
    /// The picture as decoders show it (cropped Y, U, V), when asked for (`keep_rebuilt`).
    pub rebuilt: Option<[Vec<u8>; 3]>,
}

/// A B picture's macroblock motion (for its neighbours' predictions): reference
/// index (-1: list not used) and vector per list.
#[derive(Clone, Copy, Default)]
struct BInfo {
    r: [i8; 2],
    mv: [(i32, i32); 2],
}

pub struct Encoder {
    s: Settings,
    mbw: usize,
    mbh: usize,
    /// The rebuilt previous picture (the reference), padded to whole macroblocks.
    refp: [Plane; 3],
    cur: [Plane; 3],
    rec: [Plane; 3],
    info: Vec<MbInfo>,
    frame: u64,
    frame_num: u32,
    idr_id: u32,
    qp: i32,
    sps: Vec<u8>,
    pps: Vec<u8>,
    /// Our decoder: each coded picture through it gives the deblocked reference.
    dec: Option<super::h264::H264Decoder>,
    /// The next reference being made on its own thread (decoded, half samples),
    /// while the caller prepares the next picture.
    next_ref: Option<std::thread::JoinHandle<Option<RefWork>>>,
    /// The reference's luma with EXT samples of repeated edge round it, and its
    /// half-sample planes (8.4.2.2.1): [whole, b (across), h (down), j (centre)].
    ext: [Vec<u8>; 4],
    ext_w: usize,
    /// Motion searched for every macroblock first, on all cores: (vector, SAD).
    searched: Vec<((i32, i32), u32)>,
    /// Each macroblock's syntax, as decided (written with CABAC from here).
    syn: Vec<Syn>,
    /// B pictures: the previous reference (list 0; `refp` / `ext` is the last
    /// one, list 1), the last reference's macroblocks (co-located motion), the
    /// B picture's own motion, the picture held back to be coded as B.
    refp0: [Plane; 3],
    ext0: [Vec<u8>; 4],
    ext0_w: usize,
    anchor_info: Vec<MbInfo>,
    binfo: Vec<BInfo>,
    held: Option<(Vec<u8>, Vec<u8>, Vec<u8>, u64)>,
    /// Pictures pushed so far; the display index of the last IDR.
    display: u64,
    idr_display: u64,
    /// The picture being coded: a B picture, its pic_order_cnt_lsb.
    bpic: bool,
    poc_lsb: u32,
    keep: bool,
    /// Lambda for motion costs (SAD units per bit): sqrt of the mode lambda
    /// 0.85 * 2^((qp - 12) / 3), for the picture being coded.
    lm: u32,
}

// ---------------------------------------------------------------------------
// CABAC (9.3): the arithmetic coder, and the macroblock syntax from its record

const SYN_SKIP: u8 = 1;
const SYN_I16: u8 = 2;
const SYN_I4: u8 = 3;
const SYN_P16: u8 = 4;
const SYN_BSKIP: u8 = 5;
const SYN_BDIR: u8 = 6;
const SYN_BL0: u8 = 7;
const SYN_BL1: u8 = 8;
const SYN_BBI: u8 = 9;

/// A macroblock's syntax as decided (raster 4x4 blocks, raster coefficients).
#[derive(Clone, Copy)]
struct Syn {
    kind: u8,
    i16_pred: u8,
    /// intra_chroma_pred_mode (0 DC, 1 horizontal, 2 vertical, 3 plane).
    cmode: u8,
    /// Intra_4x4: per block in coding order, -1 = the predicted mode, else rem_intra4x4_pred_mode.
    rem: [i8; 16],
    mvd: (i32, i32),
    /// B pictures: the list 1 vector difference.
    mvd1: (i32, i32),
    cbp_l: u8,
    cbp_c: u8,
    /// Intra_16x16 luma DC levels (raster).
    dc: [i32; 16],
    /// Luma 4x4 levels (Intra_16x16: the AC; position 0 unused).
    luma: [[i32; 16]; 16],
    cdc: [[i32; 4]; 2],
    cac: [[[i32; 16]; 4]; 2],
    /// transform_size_8x8_flag (only with luma coefficients) and the 8x8 levels (raster).
    t8: bool,
    luma8: [[i32; 64]; 4],
}

impl Default for Syn {
    fn default() -> Syn {
        Syn { kind: 0, i16_pred: 0, cmode: 0, rem: [0; 16], mvd: (0, 0), mvd1: (0, 0), cbp_l: 0, cbp_c: 0, dc: [0; 16], luma: [[0; 16]; 16], cdc: [[0; 4]; 2], cac: [[[0; 16]; 4]; 2], t8: false, luma8: [[0; 64]; 4] }
    }
}

impl Syn {
    fn intra(&self) -> bool {
        self.kind == SYN_I16 || self.kind == SYN_I4
    }
    fn skip(&self) -> bool {
        self.kind == SYN_SKIP || self.kind == SYN_BSKIP
    }
    /// |mvd| of list l's component (0 where the list isn't used).
    fn abs_mvd(&self, l: usize, comp: usize) -> u32 {
        let d = match (self.kind, l) {
            (SYN_P16 | SYN_BL0 | SYN_BBI, 0) => self.mvd,
            (SYN_BL1 | SYN_BBI, 1) => self.mvd1,
            _ => return 0,
        };
        if comp == 0 { d.0 } else { d.1 }.unsigned_abs()
    }
    /// coded_block_flag of luma 4x4 block (bx, by).
    fn cbf_luma(&self, bx: usize, by: usize) -> bool {
        let b = &self.luma[by * 4 + bx];
        match self.kind {
            SYN_I16 => self.cbp_l == 15 && ZZ4[1..].iter().any(|&i| b[i] != 0),
            // (A block of an 8x8 transform counts as coded when its 8x8 is.)
            SYN_I4 | SYN_P16 | SYN_BDIR | SYN_BL0 | SYN_BL1 | SYN_BBI => (self.cbp_l >> ((by / 2) * 2 + bx / 2)) & 1 == 1 && (self.t8 || b.iter().any(|v| *v != 0)),
            _ => false,
        }
    }
    fn cbf_cdc(&self, c: usize) -> bool {
        self.cbp_c != 0 && self.cdc[c].iter().any(|v| *v != 0)
    }
    fn cbf_cac(&self, c: usize, b: usize) -> bool {
        self.cbp_c == 2 && ZZ4[1..].iter().any(|&i| self.cac[c][b][i] != 0)
    }
}

/// The CABAC arithmetic coder (9.3.4.2 - 9.3.4.6) and its contexts.
struct CabacW {
    w: BitWriter,
    low: u32,
    range: u32,
    outstanding: u32,
    first: bool,
    ctx: [(u8, u8); 460],
    /// An estimator (no output): the bits the bins would take, from the
    /// context states (which still adapt).
    est: Option<f64>,
}

/// -log2 of a bin's probability in each state: (as the MPS, as the LPS).
fn bin_cost(state: u8) -> (f64, f64) {
    static T: std::sync::OnceLock<[(f64, f64); 64]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        // pLPS of state s: 0.5 * a^s, a = (0.01875 / 0.5)^(1/63) (9.3.1.2).
        let a = (0.01875f64 / 0.5).powf(1.0 / 63.0);
        std::array::from_fn(|s| {
            let p = 0.5 * a.powi(s as i32);
            (-(1.0 - p).log2(), -p.log2())
        })
    })[state as usize]
}

impl CabacW {
    /// Contexts for the slice QP and model (0: I slices, 1: cabac_init_idc 0).
    fn new(qp: i32, model: usize) -> CabacW {
        use super::h264_spec::CABAC_INIT_MN;
        let qp = qp.clamp(0, 51);
        let ctx = std::array::from_fn(|i| {
            let (m, n) = (CABAC_INIT_MN[i][model][0] as i32, CABAC_INIT_MN[i][model][1] as i32);
            let pre = (((m * qp) >> 4) + n).clamp(1, 126);
            if pre <= 63 {
                ((63 - pre) as u8, 0)
            } else {
                ((pre - 64) as u8, 1)
            }
        });
        CabacW { w: BitWriter::new(), low: 0, range: 510, outstanding: 0, first: true, ctx, est: None }
    }

    /// An estimator starting from this coder's context states.
    fn estimator(&self) -> CabacW {
        CabacW { w: BitWriter::new(), low: 0, range: 510, outstanding: 0, first: true, ctx: self.ctx, est: Some(0.0) }
    }

    fn put_bit(&mut self, b: u32) {
        if self.first {
            self.first = false;
        } else {
            self.w.u(1, b);
        }
        while self.outstanding > 0 {
            self.w.u(1, 1 - b);
            self.outstanding -= 1;
        }
    }

    fn renorm(&mut self) {
        while self.range < 256 {
            if self.low < 256 {
                self.put_bit(0);
            } else if self.low >= 512 {
                self.low -= 512;
                self.put_bit(1);
            } else {
                self.low -= 256;
                self.outstanding += 1;
            }
            self.range <<= 1;
            self.low <<= 1;
        }
    }

    fn bin(&mut self, ci: usize, bin: u32) {
        use super::h264_spec::{RANGE_TAB_LPS, TRANS_IDX_LPS, TRANS_IDX_MPS};
        let (state, mps) = self.ctx[ci];
        if let Some(e) = self.est.as_mut() {
            let (cm, cl) = bin_cost(state);
            if bin != mps as u32 {
                *e += cl;
                let mps = if state == 0 { 1 - mps } else { mps };
                self.ctx[ci] = (TRANS_IDX_LPS[state as usize], mps);
            } else {
                *e += cm;
                self.ctx[ci] = (TRANS_IDX_MPS[state as usize], mps);
            }
            return;
        }
        let lps = RANGE_TAB_LPS[state as usize][((self.range >> 6) & 3) as usize] as u32;
        self.range -= lps;
        if bin != mps as u32 {
            self.low += self.range;
            self.range = lps;
            let mps = if state == 0 { 1 - mps } else { mps };
            self.ctx[ci] = (TRANS_IDX_LPS[state as usize], mps);
        } else {
            self.ctx[ci] = (TRANS_IDX_MPS[state as usize], mps);
        }
        self.renorm();
    }

    fn bypass(&mut self, bin: u32) {
        if let Some(e) = self.est.as_mut() {
            *e += 1.0;
            return;
        }
        self.low <<= 1;
        if bin != 0 {
            self.low += self.range;
        }
        if self.low >= 1024 {
            self.put_bit(1);
            self.low -= 1024;
        } else if self.low < 512 {
            self.put_bit(0);
        } else {
            self.low -= 512;
            self.outstanding += 1;
        }
    }

    /// A terminating bin (end_of_slice_flag, the I_PCM bin); 1 also flushes:
    /// its last bit is the RBSP stop bit.
    fn terminate(&mut self, last: bool) {
        if self.est.is_some() {
            return;
        }
        self.range -= 2;
        if last {
            self.low += self.range;
            self.range = 2;
            self.renorm();
            self.put_bit((self.low >> 9) & 1);
            self.w.u(2, ((self.low >> 7) & 3) | 1);
        } else {
            self.renorm();
        }
    }

    /// Exp-Golomb (k) suffix in bypass bins (UEGk, 9.3.2.3).
    fn exp_golomb(&mut self, mut v: u32, mut k: u32) {
        loop {
            if v >= 1 << k {
                self.bypass(1);
                v -= 1 << k;
                k += 1;
            } else {
                self.bypass(0);
                while k > 0 {
                    k -= 1;
                    self.bypass((v >> k) & 1);
                }
                break;
            }
        }
    }

    /// residual_block_cabac for one block: `coef` in scan order, `cat` the
    /// ctxBlockCat (0 DC, 1 AC, 2 luma 4x4, 3 chroma DC, 4 chroma AC).
    fn block(&mut self, cat: usize, cbf_inc: usize, coef: &[i32]) {
        use super::h264_spec::{LAST_CTX_8X8, SIG_CTX_8X8};
        const CBF_OFF: [usize; 5] = [0, 4, 8, 12, 16];
        const SIG_OFF: [usize; 5] = [0, 15, 29, 44, 47];
        const ABS_OFF: [usize; 5] = [0, 10, 20, 30, 39];
        let last = coef.iter().rposition(|v| *v != 0);
        // (8x8 blocks in 4:2:0 have no coded_block_flag: cbp says it.)
        if cat != 5 {
            self.bin(85 + CBF_OFF[cat] + cbf_inc, last.is_some() as u32);
        }
        let Some(last) = last else { return };
        let max = coef.len();
        let (sig_base, last_base) = if cat == 5 { (402, 417) } else { (105 + SIG_OFF[cat], 166 + SIG_OFF[cat]) };
        let sig_of = |i: usize| match cat {
            3 => i.min(2),
            5 => SIG_CTX_8X8[i] as usize,
            _ => i,
        };
        let last_of = |i: usize| match cat {
            3 => i.min(2),
            5 => LAST_CTX_8X8[i] as usize,
            _ => i,
        };
        for (i, v) in coef.iter().enumerate().take(max - 1) {
            let sig = *v != 0;
            self.bin(sig_base + sig_of(i), sig as u32);
            if sig {
                self.bin(last_base + last_of(i), (i == last) as u32);
                if i == last {
                    break;
                }
            }
        }
        let (mut gt1, mut eq1) = (0usize, 0usize);
        let abs_base = if cat == 5 { 426 } else { 227 + ABS_OFF[cat] };
        for &v in coef[..=last].iter().rev() {
            if v == 0 {
                continue;
            }
            let a = v.unsigned_abs() - 1;
            let inc0 = if gt1 != 0 { 0 } else { (1 + eq1).min(4) };
            self.bin(abs_base + inc0, (a > 0) as u32);
            if a > 0 {
                let inc = 5 + gt1.min(4 - (cat == 3) as usize);
                for k in 1..14 {
                    self.bin(abs_base + inc, (a > k) as u32);
                    if a <= k {
                        break;
                    }
                }
                if a >= 14 {
                    self.exp_golomb(a - 14, 0);
                }
                gt1 += 1;
            } else {
                eq1 += 1;
            }
            self.bypass((v < 0) as u32);
        }
    }
}

/// The decoder's 8x8 inverse transform basis (8.5.13: its butterflies without
/// the shifts' rounding), column k = the samples of coefficient k, and its norms.
fn basis8() -> &'static ([[f64; 8]; 8], [f64; 8]) {
    static B: std::sync::OnceLock<([[f64; 8]; 8], [f64; 8])> = std::sync::OnceLock::new();
    B.get_or_init(|| {
        let inv = |d: [f64; 8]| -> [f64; 8] {
            let (a0, a4, a2, a6) = (d[0] + d[4], d[0] - d[4], d[2] / 2.0 - d[6], d[2] + d[6] / 2.0);
            let (b0, b2, b4, b6) = (a0 + a6, a4 + a2, a4 - a2, a0 - a6);
            let a1 = -d[3] + d[5] - d[7] - d[7] / 2.0;
            let a3 = d[1] + d[7] - d[3] - d[3] / 2.0;
            let a5 = -d[1] + d[7] + d[5] + d[5] / 2.0;
            let a7 = d[3] + d[5] + d[1] + d[1] / 2.0;
            let (b1, b7, b3, b5) = (a1 + a7 / 4.0, a7 - a1 / 4.0, a3 + a5 / 4.0, a3 / 4.0 - a5);
            [b0 + b7, b2 + b5, b4 + b3, b6 + b1, b6 - b1, b4 - b3, b2 - b5, b0 - b7]
        };
        let cols: [[f64; 8]; 8] = std::array::from_fn(|k| inv(std::array::from_fn(|i| (i == k) as u8 as f64)));
        let norms = std::array::from_fn(|k| cols[k].iter().map(|v| v * v).sum());
        (cols, norms)
    })
}

/// An 8x8 residual's levels: projected onto the decoder's basis and scaled so
/// the decoder's dequantisation (flat weights) gives them back; inter dead zone.
fn quant8(res: &[i32; 64], qp: i32) -> [i32; 64] {
    use super::h264_spec::NORM_ADJUST_8X8;
    let (cols, n) = basis8();
    // Rows (horizontal frequencies j), then columns (vertical i).
    let mut t = [[0f64; 8]; 8];
    for y in 0..8 {
        for (j, c) in cols.iter().enumerate() {
            t[y][j] = (0..8).map(|x| c[x] * res[y * 8 + x] as f64).sum();
        }
    }
    let scale = 2f64.powi(qp / 6);
    let m = (qp % 6) as usize;
    std::array::from_fn(|idx| {
        let (i, j) = (idx / 8, idx % 8);
        let x: f64 = (0..8).map(|y| cols[i][y] * t[y][j]).sum();
        let l = 256.0 * x / (n[i] * n[j] * NORM_ADJUST_8X8[m][i][j] as f64 * scale);
        let a = (l.abs() + 1.0 / 6.0).floor() as i32;
        if l < 0.0 {
            -a.min(2047)
        } else {
            a.min(2047)
        }
    })
}

/// The decoder's 8x8 dequantisation (8.5.13.1, flat weights 16).
fn dequant8(blk: &mut [i32; 64], qp: i32) {
    use super::h264_spec::NORM_ADJUST_8X8;
    let (m, e) = ((qp % 6) as usize, qp / 6);
    for (idx, b) in blk.iter_mut().enumerate() {
        let v = *b * 16 * NORM_ADJUST_8X8[m][idx / 8][idx % 8] as i32;
        *b = if qp >= 36 { v << (e - 6) } else { (v + (1 << (5 - e))) >> (6 - e) };
    }
}

/// The decoder's 8x8 inverse transform (8.5.13.2), rows then columns.
fn idct8(blk: &mut [i32; 64]) {
    let one = |d: [i32; 8]| -> [i32; 8] {
        let (a0, a4, a2, a6) = (d[0] + d[4], d[0] - d[4], (d[2] >> 1) - d[6], d[2] + (d[6] >> 1));
        let (b0, b2, b4, b6) = (a0 + a6, a4 + a2, a4 - a2, a0 - a6);
        let a1 = -d[3] + d[5] - d[7] - (d[7] >> 1);
        let a3 = d[1] + d[7] - d[3] - (d[3] >> 1);
        let a5 = -d[1] + d[7] + d[5] + (d[5] >> 1);
        let a7 = d[3] + d[5] + d[1] + (d[1] >> 1);
        let (b1, b7, b3, b5) = (a1 + (a7 >> 2), a7 - (a1 >> 2), a3 + (a5 >> 2), (a3 >> 2) - a5);
        [b0 + b7, b2 + b5, b4 + b3, b6 + b1, b6 - b1, b4 - b3, b2 - b5, b0 - b7]
    };
    for i in 0..8 {
        let r = one(blk[i * 8..i * 8 + 8].try_into().unwrap_or([0; 8]));
        blk[i * 8..i * 8 + 8].copy_from_slice(&r);
    }
    for j in 0..8 {
        let o = one(std::array::from_fn(|i| blk[i * 8 + j]));
        for i in 0..8 {
            blk[i * 8 + j] = (o[i] + 32) >> 6;
        }
    }
}

/// A rough bit count of a block's levels in scan order (for choosing 4x4 / 8x8).
fn level_bits(scan: &[i32]) -> f64 {
    let Some(last) = scan.iter().rposition(|v| *v != 0) else { return 1.0 };
    let mut b = 2.0;
    for v in &scan[..=last] {
        b += if *v == 0 { 0.6 } else { 3.0 + 2.0 * (v.unsigned_abs() as f64).log2() };
    }
    b
}

/// The sum of absolute Hadamard-transformed differences of a 4x4 block,
/// halved (closer to the coded cost than the plain SAD).
fn satd4(d: &[i32; 16]) -> u32 {
    let mut t = [0i32; 16];
    for i in 0..4 {
        let (a, b, c, e) = (d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]);
        let (s0, s1, d0, d1) = (a + b, c + e, a - b, c - e);
        t[i * 4] = s0 + s1;
        t[i * 4 + 1] = s0 - s1;
        t[i * 4 + 2] = d0 + d1;
        t[i * 4 + 3] = d0 - d1;
    }
    let mut sum = 0u32;
    for j in 0..4 {
        let (a, b, c, e) = (t[j], t[4 + j], t[8 + j], t[12 + j]);
        let (s0, s1, d0, d1) = (a + b, c + e, a - b, c - e);
        sum += ((s0 + s1).unsigned_abs() + (s0 - s1).unsigned_abs() + (d0 + d1).unsigned_abs() + (d0 - d1).unsigned_abs()) as u32;
    }
    sum.div_ceil(2)
}

/// About the bits of a motion vector difference component (its Exp-Golomb length).
fn mvd_bits(d: i32) -> u32 {
    2 * (32 - (d.unsigned_abs() * 2 + 1).leading_zeros()) - 1
}

/// The motion lambda for a quantiser (TIEPHOID_ENC_LM scales it, for tuning).
fn motion_lambda(qp: i32) -> u32 {
    static MULT: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    let m = *MULT.get_or_init(|| std::env::var("TIEPHOID_ENC_LM").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0));
    ((0.85 * 2f64.powf((qp - 12) as f64 / 3.0)).sqrt() * m).round().max(1.0) as u32
}

/// ctxIdx increments of the mvd prefix bins after the first (Table 9-39).
const MVD_INC: [usize; 8] = [3, 4, 5, 6, 6, 6, 6, 6];

impl Encoder {
    /// The neighbour's record, if it's in the picture and in this slice.
    fn syn_at(&self, mbx: isize, mby: isize) -> Option<&Syn> {
        self.mb(mbx, mby)?;
        Some(&self.syn[mby as usize * self.mbw + mbx as usize])
    }

    /// Macroblock (mbx, mby) from its record (7.3.5 with the CABAC
    /// binarisations and contexts of 9.3.2 / 9.3.3).
    /// (`slice`: 0 I, 1 P, 2 B.)
    fn cabac_mb(&self, c: &mut CabacW, mbx: usize, mby: usize, slice: u8) {
        let s = self.syn[mby * self.mbw + mbx];
        let (x, y) = (mbx as isize, mby as isize);
        let (a, b) = (self.syn_at(x - 1, y), self.syn_at(x, y - 1));
        let p_slice = slice != 0;
        if p_slice {
            let inc = a.is_some_and(|m| !m.skip()) as usize + b.is_some_and(|m| !m.skip()) as usize;
            c.bin(if slice == 2 { 24 } else { 11 } + inc, s.skip() as u32);
            if s.skip() {
                return;
            }
        }
        let is_b_inter = matches!(s.kind, SYN_BDIR | SYN_BL0 | SYN_BL1 | SYN_BBI);
        if slice == 2 {
            // B mb_type prefix (ctx 27..35): Direct "0", L0 "100", L1 "101", Bi "110000", intra "111101".
            let inc = a.is_some_and(|m| !matches!(m.kind, SYN_BSKIP | SYN_BDIR)) as usize + b.is_some_and(|m| !matches!(m.kind, SYN_BSKIP | SYN_BDIR)) as usize;
            let bins: &[u32] = match s.kind {
                SYN_BDIR => &[0],
                SYN_BL0 => &[1, 0, 0],
                SYN_BL1 => &[1, 0, 1],
                SYN_BBI => &[1, 1, 0, 0, 0, 0],
                _ => &[1, 1, 1, 1, 0, 1],
            };
            for (k, &bn) in bins.iter().enumerate() {
                let ci = match k {
                    0 => 27 + inc,
                    1 => 30,
                    2 => 27 + if bins[1] != 0 { 4 } else { 5 },
                    _ => 32,
                };
                c.bin(ci, bn);
            }
        }
        // mb_type (P_L0_16x16 "000"; intra in a P slice: prefix 1, then the I suffix at ctx 17; in B at 32).
        let sb = if slice == 2 { 32 } else { 17 };
        if is_b_inter {
        } else if s.kind == SYN_P16 {
            c.bin(14, 0);
            c.bin(15, 0);
            c.bin(16, 0);
        } else {
            if slice == 1 {
                c.bin(14, 1);
            }
            let b0 = if p_slice { sb } else { 3 + a.is_some_and(|m| m.kind != SYN_I4) as usize + b.is_some_and(|m| m.kind != SYN_I4) as usize };
            if s.kind == SYN_I4 {
                c.bin(b0, 0);
            } else {
                c.bin(b0, 1);
                c.terminate(false); // not I_PCM
                // (I slice ctx 3 + 3..7; P suffix 17 + 1..3.)
                let (luma, chroma, chroma2, pa, pb, pa2, pb2) = if p_slice { (sb + 1, sb + 2, sb + 2, sb + 3, sb + 3, sb + 3, sb + 3) } else { (6, 7, 8, 9, 10, 9, 10) };
                c.bin(luma, (s.cbp_l == 15) as u32);
                c.bin(chroma, (s.cbp_c != 0) as u32);
                let (p0, p1) = if s.cbp_c != 0 {
                    c.bin(chroma2, (s.cbp_c == 2) as u32);
                    (pa2, pb2)
                } else if p_slice {
                    (pa, pb)
                } else {
                    // binIdx 4 / 5 when b3 == 0: ctxIdxInc 6 / 7
                    (9, 10)
                };
                c.bin(p0, (s.i16_pred >> 1) as u32 & 1);
                c.bin(p1, s.i16_pred as u32 & 1);
            }
        }
        if s.kind == SYN_I4 {
            // transform_size_8x8_flag: 0 (the PPS allows 8x8; these use 4x4).
            let t = |m: Option<&Syn>| m.is_some_and(|m| m.t8) as usize;
            c.bin(399 + t(a) + t(b), 0);
            for &r in &s.rem {
                if r < 0 {
                    c.bin(68, 1);
                } else {
                    c.bin(68, 0);
                    for k in 0..3 {
                        c.bin(69, (r as u32 >> k) & 1);
                    }
                }
            }
        }
        if s.intra() {
            // intra_chroma_pred_mode: TU, cMax 3; bin 0 from the neighbours (9.3.3.1.1.8).
            let cond = |m: Option<&Syn>| m.is_some_and(|m| m.intra() && m.cmode != 0) as usize;
            let inc = cond(a) + cond(b);
            c.bin(64 + inc, (s.cmode > 0) as u32);
            if s.cmode > 0 {
                c.bin(67, (s.cmode > 1) as u32);
                if s.cmode > 1 {
                    c.bin(67, (s.cmode > 2) as u32);
                }
            }
        }
        // mvd_l0 then mvd_l1 (the lists used), x then y: UEG3, signed, uCoff 9.
        let lists: &[usize] = match s.kind {
            SYN_P16 | SYN_BL0 => &[0],
            SYN_BL1 => &[1],
            SYN_BBI => &[0, 1],
            _ => &[],
        };
        for &l in lists {
            for (comp, base) in [(0usize, 40usize), (1, 47)] {
                let absn = |m: Option<&Syn>| m.map_or(0, |m| m.abs_mvd(l, comp));
                let sum = absn(a) + absn(b);
                let inc0 = if sum < 3 { 0 } else if sum <= 32 { 1 } else { 2 };
                let d = if l == 0 { s.mvd } else { s.mvd1 };
                let v = if comp == 0 { d.0 } else { d.1 };
                let av = v.unsigned_abs();
                let ci = |k: u32| base + if k == 0 { inc0 } else { MVD_INC[(k as usize - 1).min(7)] };
                for k in 0..av.min(9) {
                    c.bin(ci(k), 1);
                }
                if av < 9 {
                    c.bin(ci(av), 0);
                } else {
                    c.exp_golomb(av - 9, 3);
                }
                if av != 0 {
                    c.bypass((v < 0) as u32);
                }
            }
        }
        if s.kind != SYN_I16 {
            // coded_block_pattern: four luma bits (ctx by the 8x8 blocks left
            // and above), then chroma (TU, cMax 2).
            // (condTermFlagN: 1 for a skipped neighbour or one whose 8x8 block has nothing.)
            let zero = |m: &Syn, b8: usize| m.skip() || (m.cbp_l >> b8) & 1 == 0;
            for b8 in 0..4usize {
                let (bx, by) = (b8 % 2, b8 / 2);
                let ca = if bx == 1 { (s.cbp_l >> (b8 - 1)) & 1 == 0 } else { a.is_some_and(|m| zero(m, b8 + 1)) } as usize;
                let cb = if by == 1 { (s.cbp_l >> (b8 - 2)) & 1 == 0 } else { b.is_some_and(|m| zero(m, b8 + 2)) } as usize;
                c.bin(73 + ca + 2 * cb, (s.cbp_l >> b8) as u32 & 1);
            }
            let cc = |m: Option<&Syn>, two: bool| m.is_some_and(|m| !m.skip() && if two { m.cbp_c == 2 } else { m.cbp_c != 0 }) as usize;
            c.bin(77 + cc(a, false) + 2 * cc(b, false), (s.cbp_c != 0) as u32);
            if s.cbp_c != 0 {
                c.bin(77 + 4 + cc(a, true) + 2 * cc(b, true), (s.cbp_c == 2) as u32);
            }
        }
        if s.kind != SYN_I16 && s.cbp_l == 0 && s.cbp_c == 0 {
            return;
        }
        if (s.kind == SYN_P16 || is_b_inter) && s.cbp_l != 0 {
            // transform_size_8x8_flag
            let t = |m: Option<&Syn>| m.is_some_and(|m| m.t8) as usize;
            c.bin(399 + t(a) + t(b), s.t8 as u32);
        }
        // mb_qp_delta: 0 (one QP a slice, so the last one was 0 too).
        c.bin(60, 0);
        let intra = s.intra();
        // coded_block_flag contexts from the blocks left of / above (bx, by).
        let luma_inc = |bx: usize, by: usize| -> usize {
            let side = |dx: isize, dy: isize| -> usize {
                let (xx, yy) = (bx as isize + dx, by as isize + dy);
                if (0..4).contains(&xx) && (0..4).contains(&yy) {
                    return s.cbf_luma(xx as usize, yy as usize) as usize;
                }
                match if dx < 0 { a } else { b } {
                    None => intra as usize,
                    Some(m) => m.cbf_luma(xx.rem_euclid(4) as usize, yy.rem_euclid(4) as usize) as usize,
                }
            };
            side(-1, 0) + 2 * side(0, -1)
        };
        if s.kind == SYN_I16 {
            let side = |m: Option<&Syn>| m.map_or(intra as usize, |m| (m.kind == SYN_I16 && m.dc.iter().any(|v| *v != 0)) as usize);
            let scan: Vec<i32> = ZZ4.iter().map(|&i| s.dc[i]).collect();
            c.block(0, side(a) + 2 * side(b), &scan);
            if s.cbp_l == 15 {
                for blk in 0..16 {
                    let (bx, by) = blk_pos(blk);
                    let scan: Vec<i32> = ZZ4[1..].iter().map(|&i| s.luma[by * 4 + bx][i]).collect();
                    c.block(1, luma_inc(bx, by), &scan);
                }
            }
        } else if s.t8 {
            for b8 in 0..4 {
                if (s.cbp_l >> b8) & 1 != 0 {
                    let scan: Vec<i32> = ZIGZAG_8X8.iter().map(|&i| s.luma8[b8][i as usize]).collect();
                    c.block(5, 0, &scan);
                }
            }
        } else {
            for blk in 0..16 {
                let (bx, by) = blk_pos(blk);
                if (s.cbp_l >> ((by / 2) * 2 + bx / 2)) & 1 == 0 {
                    continue;
                }
                let scan: Vec<i32> = ZZ4.iter().map(|&i| s.luma[by * 4 + bx][i]).collect();
                c.block(2, luma_inc(bx, by), &scan);
            }
        }
        if s.cbp_c != 0 {
            for ch in 0..2 {
                let side = |m: Option<&Syn>| m.map_or(intra as usize, |m| m.cbf_cdc(ch) as usize);
                c.block(3, side(a) + 2 * side(b), &s.cdc[ch]);
            }
        }
        if s.cbp_c == 2 {
            for ch in 0..2 {
                for blk in 0..4 {
                    let (bx, by) = (blk % 2, blk / 2);
                    let side = |dx: isize, dy: isize| -> usize {
                        let (xx, yy) = (bx as isize + dx, by as isize + dy);
                        if (0..2).contains(&xx) && (0..2).contains(&yy) {
                            return s.cbf_cac(ch, (yy * 2 + xx) as usize) as usize;
                        }
                        match if dx < 0 { a } else { b } {
                            None => intra as usize,
                            Some(m) => m.cbf_cac(ch, (yy.rem_euclid(2) * 2 + xx.rem_euclid(2)) as usize) as usize,
                        }
                    };
                    let scan: Vec<i32> = ZZ4[1..].iter().map(|&i| s.cac[ch][blk][i]).collect();
                    c.block(4, side(-1, 0) + 2 * side(0, -1), &scan);
                }
            }
        }
    }
}

thread_local! {
    /// The first macroblock row of the slice this thread is coding (rows above
    /// it are in another slice: not available for prediction).
    static SLICE_TOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The encoder shared by the slice threads (see `slices`).
struct SharedEnc(*mut Encoder);
unsafe impl Send for SharedEnc {}
unsafe impl Sync for SharedEnc {}

impl SharedEnc {
    fn get(&self) -> *mut Encoder {
        self.0
    }
}

/// One reference picture as the motion search and prediction read it: its
/// planes and its luma's half-sample planes.
struct RefSet<'a> {
    refp: &'a [Plane; 3],
    ext: &'a [Vec<u8>; 4],
    ext_w: usize,
}

/// Edge round the reference's luma for motion vectors pointing outside.
const EXT: usize = 64;
/// Whole-sample motion search range (EXT minus the filter's reach and the sub-sample steps).
const RANGE: i32 = 56;

fn clip1(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

const LOG2_MAX_FRAME_NUM: u32 = 16;

impl Encoder {
    pub fn new(s: Settings) -> Encoder {
        let (mbw, mbh) = (s.width.div_ceil(16), s.height.div_ceil(16));
        let (pw, ph) = (mbw * 16, mbh * 16);
        let planes = || [Plane::new(pw, ph, 0), Plane::new(pw / 2, ph / 2, 128), Plane::new(pw / 2, ph / 2, 128)];
        let mut e = Encoder {
            s,
            mbw,
            mbh,
            refp: planes(),
            cur: planes(),
            rec: planes(),
            info: vec![MbInfo::default(); mbw * mbh],
            frame: 0,
            frame_num: 0,
            idr_id: 0,
            qp: s.qp.clamp(10, 51),
            sps: Vec::new(),
            pps: Vec::new(),
            dec: None,
            next_ref: None,
            ext: Default::default(),
            ext_w: 0,
            searched: Vec::new(),
            syn: vec![Syn::default(); mbw * mbh],
            refp0: [Plane::new(1, 1, 0), Plane::new(1, 1, 0), Plane::new(1, 1, 0)],
            ext0: Default::default(),
            ext0_w: 0,
            anchor_info: vec![MbInfo::default(); mbw * mbh],
            binfo: vec![BInfo::default(); mbw * mbh],
            held: None,
            display: 0,
            idr_display: 0,
            bpic: false,
            poc_lsb: 0,
            keep: false,
            lm: 1,
        };
        e.s.bframes &= e.s.cabac;
        e.sps = e.make_sps();
        e.pps = e.make_pps();
        e.dec = super::h264::H264Decoder::new(&e.avcc()).ok();
        e
    }

    fn level_idc(&self) -> u8 {
        let mbs = (self.mbw * self.mbh) as f64 * self.s.fps.max(1.0);
        match mbs as u64 {
            0..=40_500 => 30,
            40_501..=108_000 => 31,
            108_001..=245_760 => 40,
            245_761..=522_240 => 42,
            522_241..=983_040 => 51,
            _ => 52,
        }
    }

    fn make_sps(&self) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.u(8, if self.s.cabac { 100 } else { 66 }); // profile_idc: High (CABAC, 8x8 transform) / Baseline
        w.u(8, 0b1100_0000); // constraint_set0 / set1: Constrained Baseline
        w.u(8, self.level_idc() as u32);
        w.ue(0); // seq_parameter_set_id
        if self.s.cabac {
            w.ue(1); // chroma_format_idc 4:2:0
            w.ue(0); // bit_depth_luma_minus8
            w.ue(0); // bit_depth_chroma_minus8
            w.flag(false); // qpprime_y_zero_transform_bypass_flag
            w.flag(false); // seq_scaling_matrix_present_flag
        }
        w.ue(LOG2_MAX_FRAME_NUM - 4);
        if self.s.bframes {
            w.ue(0); // pic_order_cnt_type 0: the order sent with each picture
            w.ue(16 - 4); // log2_max_pic_order_cnt_lsb_minus4
            w.ue(2); // max_num_ref_frames: the two references either side of a B picture
        } else {
            w.ue(2); // pic_order_cnt_type 2: order = decoding order
            w.ue(1); // max_num_ref_frames
        }
        w.flag(false); // gaps_in_frame_num_value_allowed_flag
        w.ue(self.mbw as u32 - 1);
        w.ue(self.mbh as u32 - 1);
        w.flag(true); // frame_mbs_only_flag
        w.flag(true); // direct_8x8_inference_flag
        let (cr, cb) = (self.mbw * 16 - self.s.width, self.mbh * 16 - self.s.height);
        w.flag(cr > 0 || cb > 0);
        if cr > 0 || cb > 0 {
            w.ue(0);
            w.ue((cr / 2) as u32);
            w.ue(0);
            w.ue((cb / 2) as u32);
        }
        w.flag(false); // vui_parameters_present_flag
        w.trailing();
        nal(3, 7, &w.into_bytes())
    }

    fn make_pps(&self) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.ue(0); // pic_parameter_set_id
        w.ue(0); // seq_parameter_set_id
        w.flag(self.s.cabac); // entropy_coding_mode_flag: CABAC / CAVLC
        w.flag(false); // bottom_field_pic_order_in_frame_present_flag
        w.ue(0); // num_slice_groups_minus1
        w.ue(0); // num_ref_idx_l0_default_active_minus1
        w.ue(0); // num_ref_idx_l1_default_active_minus1
        w.flag(false); // weighted_pred_flag
        w.u(2, 0); // weighted_bipred_idc
        w.se(0); // pic_init_qp_minus26
        w.se(0); // pic_init_qs_minus26
        w.se(0); // chroma_qp_index_offset
        w.flag(true); // deblocking_filter_control_present_flag
        w.flag(false); // constrained_intra_pred_flag
        w.flag(false); // redundant_pic_cnt_present_flag
        if self.s.cabac {
            w.flag(true); // transform_8x8_mode_flag
            w.flag(false); // pic_scaling_matrix_present_flag
            w.se(0); // second_chroma_qp_index_offset
        }
        w.trailing();
        nal(3, 8, &w.into_bytes())
    }

    pub fn width(&self) -> usize {
        self.s.width
    }

    pub fn height(&self) -> usize {
        self.s.height
    }

    /// The avcC configuration record (ISO/IEC 14496-15) for MP4 / the decoder.
    pub fn avcc(&self) -> Vec<u8> {
        let mut o = vec![1, self.sps[1], self.sps[2], self.sps[3], 0xFF, 0xE1];
        o.extend_from_slice(&(self.sps.len() as u16).to_be_bytes());
        o.extend_from_slice(&self.sps);
        o.push(1);
        o.extend_from_slice(&(self.pps.len() as u16).to_be_bytes());
        o.extend_from_slice(&self.pps);
        o
    }

    /// Encodes one picture (I420, 8-bit: Y w x h, U and V (w+1)/2 x (h+1)/2).
    /// Returns the MP4 sample (length-prefixed NAL units) and whether it's a key picture.
    /// Keep each coded picture's rebuilt planes in its `Coded` (checks only:
    /// waits for each reference).
    pub fn keep_rebuilt(&mut self, on: bool) {
        self.keep = on;
    }

    /// Pictures the output is behind the input (B pictures wait for the next reference).
    pub fn delay(&self) -> u64 {
        self.s.bframes as u64
    }

    /// The next picture (display order); the pictures that are coded now, in
    /// decoding order (none while one is held back to be a B picture).
    pub fn push(&mut self, y: &[u8], u: &[u8], v: &[u8]) -> Vec<Coded> {
        let n = self.display;
        self.display += 1;
        let key = n.is_multiple_of(self.s.gop.max(1) as u64);
        let mut out = Vec::new();
        if !self.s.bframes {
            out.push(self.code_anchor(y, u, v, n, key));
            return out;
        }
        if key {
            // (A held picture becomes a P picture before the key.)
            out.extend(self.flush());
            out.push(self.code_anchor(y, u, v, n, true));
            return out;
        }
        match self.held.take() {
            None => self.held = Some((y.to_vec(), u.to_vec(), v.to_vec(), n)),
            Some((hy, hu, hv, hn)) => {
                out.push(self.code_anchor(y, u, v, n, false));
                out.push(self.code_b(&hy, &hu, &hv, hn));
            }
        }
        out
    }

    /// The picture still held back (at the end of the stream), as a P picture.
    pub fn flush(&mut self) -> Vec<Coded> {
        match self.held.take() {
            Some((y, u, v, n)) => vec![self.code_anchor(&y, &u, &v, n, false)],
            None => Vec::new(),
        }
    }

    /// A B picture: list 0 the previous reference, list 1 the last one.
    fn code_b(&mut self, y: &[u8], u: &[u8], v: &[u8], display: u64) -> Coded {
        self.load(y, u, v);
        self.take_ref();
        self.bpic = true;
        self.poc_lsb = (2 * (display - self.idr_display)) as u32 & 0xFFFF;
        let qp = (self.qp + 2).min(51);
        self.lm = motion_lambda(qp);
        let mut sample = Vec::new();
        for rbsp in self.slices(false, qp) {
            let n = nal(0, 1, &rbsp);
            sample.extend_from_slice(&(n.len() as u32).to_be_bytes());
            sample.extend_from_slice(&n);
        }
        self.bpic = false;
        // (Not a reference: frame_num stays for the next reference picture.)
        let rebuilt = if self.keep {
            let (w, h) = (self.s.width, self.s.height);
            self.dec.as_mut().and_then(|d| d.decode(&sample).ok().flatten()).map(|(f, _)| {
                std::array::from_fn(|k| {
                    let p = &f.planes[k];
                    let (pw, ph) = if k == 0 { (w, h) } else { (w.div_ceil(2), h.div_ceil(2)) };
                    (0..ph).flat_map(|yy| p.data[yy * p.stride..yy * p.stride + pw].iter().map(|v| *v as u8).collect::<Vec<u8>>()).collect()
                })
            })
        } else {
            None
        };
        Coded { data: sample, key: false, display, rebuilt }
    }

    /// An I or P picture (a reference).
    fn code_anchor(&mut self, y: &[u8], u: &[u8], v: &[u8], display: u64, key: bool) -> Coded {
        self.load(y, u, v);
        self.take_ref();
        if key {
            self.frame_num = 0;
            self.idr_display = display;
        }
        self.poc_lsb = (2 * (display - self.idr_display)) as u32 & 0xFFFF;
        // Rate control: the quantiser of this picture from how the last ones did;
        // key pictures finer (everything after predicts from them).
        let ioff: i32 = std::env::var("TIEPHOID_ENC_IOFF").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        let qp = if key { (self.qp - ioff).max(10) } else { self.qp };
        self.lm = motion_lambda(qp);
        let t0 = std::time::Instant::now();
        let mut sample = Vec::new();
        for rbsp in self.slices(key, qp) {
            let n = nal(if key { 3 } else { 2 }, if key { 5 } else { 1 }, &rbsp);
            sample.extend_from_slice(&(n.len() as u32).to_be_bytes());
            sample.extend_from_slice(&n);
        }
        if self.s.bitrate > 0 {
            let target = self.s.bitrate as f64 / self.s.fps.max(1.0) * if key { 4.0 } else { 0.9 };
            let got = (sample.len() * 8) as f64;
            let r = got / target.max(1.0);
            let step = if r > 2.0 {
                3
            } else if r > 1.3 {
                1
            } else if r < 0.5 {
                -2
            } else if r < 0.8 {
                -1
            } else {
                0
            };
            self.qp = (self.qp + step).clamp(12, 48);
        }
        // B pictures: this one's macroblocks (co-located motion), and the last
        // reference becomes the previous one (its buffers are reused for the new).
        if self.s.bframes {
            self.anchor_info.copy_from_slice(&self.info);
            std::mem::swap(&mut self.refp0, &mut self.refp);
            std::mem::swap(&mut self.ext0, &mut self.ext);
            std::mem::swap(&mut self.ext0_w, &mut self.ext_w);
            if self.refp[0].w != self.refp0[0].w || self.refp[0].h != self.refp0[0].h {
                self.refp = self.refp0.clone();
            }
        }
        // The next reference (the picture as decoders show it, deblocked, and
        // its half samples) is made on its own thread; the next picture waits for it.
        let t1 = std::time::Instant::now();
        let work = RefWork { dec: self.dec.take(), sample: sample.clone(), planes: std::mem::replace(&mut self.refp, [Plane::new(1, 1, 0), Plane::new(1, 1, 0), Plane::new(1, 1, 0)]), rec: self.rec.clone(), ext: std::mem::take(&mut self.ext), ext_w: 0 };
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(work)));
        let theirs = slot.clone();
        match std::thread::Builder::new().name("tiephoid-h264-ref".into()).spawn(move || theirs.lock().ok().and_then(|mut g| g.take()).map(RefWork::run)) {
            Ok(h) => self.next_ref = Some(h),
            Err(_) => {
                // No thread: made here instead.
                if let Some(w) = slot.lock().ok().and_then(|mut g| g.take()) {
                    let w = w.run();
                    (self.dec, self.refp, self.ext, self.ext_w) = (w.dec, w.planes, w.ext, w.ext_w);
                }
            }
        }
        if std::env::var_os("TIEPHOID_PROF").is_some() {
            eprintln!("h264 enc: slices {:.1} ms (reference on its own thread)", (t1 - t0).as_secs_f64() * 1e3);
        }
        self.frame += 1;
        self.frame_num = (self.frame_num + 1) % (1 << LOG2_MAX_FRAME_NUM);
        if key {
            self.idr_id = (self.idr_id + 1) % 2;
        }
        let rebuilt = self.keep.then(|| self.rebuilt());
        Coded { data: sample, key, display, rebuilt }
    }

    /// The source picture into the padded planes (edges repeated).
    fn load(&mut self, y: &[u8], u: &[u8], v: &[u8]) {
        let (w, h) = (self.s.width, self.s.height);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        for (p, src, sw, sh) in [(0usize, y, w, h), (1, u, cw, ch), (2, v, cw, ch)] {
            let dst = &mut self.cur[p];
            for yy in 0..dst.h {
                let sy = yy.min(sh - 1);
                for xx in 0..dst.w {
                    dst.d[yy * dst.w + xx] = src[sy * sw + xx.min(sw - 1)];
                }
            }
        }
    }

    /// One slice (the whole picture); returns its RBSP.
    /// The picture's slices (bands of macroblock rows, one per core, coded at
    /// once: nothing is predicted across a slice's top edge); their RBSPs in order.
    fn slices(&mut self, key: bool, qp: i32) -> Vec<Vec<u8>> {
        if !key && !self.bpic {
            // The motion search reads only the pictures: every macroblock at once.
            let rows: Vec<std::sync::Mutex<Vec<((i32, i32), u32)>>> = (0..self.mbh).map(|_| std::sync::Mutex::new(Vec::new())).collect();
            let me = &*self;
            super::pool::run(self.mbh, &|r| {
                let v: Vec<_> = (0..me.mbw).map(|x| me.search(&me.rs_last(), x, r, (0, 0))).collect();
                *rows[r].lock().unwrap_or_else(|e| e.into_inner()) = v;
            });
            self.searched = rows.into_iter().flat_map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect();
        }
        // Bands of at least 4 rows (small pictures: one slice).
        let n = super::pool::threads().clamp(1, (self.mbh / 4).max(1));
        let per = self.mbh.div_ceil(n);
        let bands: Vec<(usize, usize)> = (0..self.mbh).step_by(per).map(|a| (a, (a + per).min(self.mbh))).collect();
        let out: Vec<std::sync::Mutex<Vec<u8>>> = bands.iter().map(|_| std::sync::Mutex::new(Vec::new())).collect();
        let me = SharedEnc(self as *mut Encoder);
        let me = &me;
        super::pool::run(bands.len(), &|k| {
            // SAFETY: each band writes only its own rows of the rebuilt planes
            // and of the macroblock info, and reads neighbours only inside its
            // band (SLICE_TOP); the rest is read-only while the bands run.
            let enc = unsafe { &mut *me.get() };
            let (a, b) = bands[k];
            SLICE_TOP.with(|t| t.set(a));
            let rbsp = enc.slice(key, qp, a, b);
            *out[k].lock().unwrap_or_else(|e| e.into_inner()) = rbsp;
        });
        SLICE_TOP.with(|t| t.set(0));
        out.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
    }

    /// One slice: macroblock rows `first..last`; returns its RBSP.
    fn slice(&mut self, key: bool, qp: i32, first: usize, last: usize) -> Vec<u8> {
        let mut w = BitWriter::new();
        w.ue((first * self.mbw) as u32); // first_mb_in_slice
        w.ue(if key { 7 } else if self.bpic { 6 } else { 5 }); // slice_type: all I / B / P
        w.ue(0); // pic_parameter_set_id
        w.u(LOG2_MAX_FRAME_NUM, self.frame_num);
        if key {
            w.ue(self.idr_id);
        }
        if self.s.bframes {
            w.u(16, self.poc_lsb); // pic_order_cnt_lsb
        }
        if self.bpic {
            w.flag(true); // direct_spatial_mv_pred_flag
        }
        if !key {
            w.flag(false); // num_ref_idx_active_override_flag
            w.flag(false); // ref_pic_list_modification_flag_l0
            if self.bpic {
                w.flag(false); // ref_pic_list_modification_flag_l1
            }
        }
        // dec_ref_pic_marking (B pictures aren't references: none)
        if key {
            w.flag(false); // no_output_of_prior_pics_flag
            w.flag(false); // long_term_reference_flag
        } else if !self.bpic {
            w.flag(false); // adaptive_ref_pic_marking_mode_flag
        }
        if self.s.cabac && !key {
            w.ue(0); // cabac_init_idc
        }
        w.se(qp - 26); // slice_qp_delta
        w.ue(0); // disable_deblocking_filter_idc: the filter on (across slices too)
        w.se(0); // slice_alpha_c0_offset_div2
        w.se(0); // slice_beta_offset_div2
        let mut skip_run = 0u32;
        let mut last_qp = qp;
        if self.s.cabac {
            // cabac_alignment_one_bit, then the macroblocks: each decided (its
            // CAVLC form only for the costs), then written from its record.
            while w.n != 0 {
                w.flag(true);
            }
            let mut cab = CabacW::new(qp, if key { 0 } else { 1 });
            for mby in first..last {
                for mbx in 0..self.mbw {
                    let mut scratch = BitWriter::new();
                    if key {
                        self.intra_mb(&mut scratch, mbx, mby, qp, &mut last_qp, false);
                    } else if self.bpic {
                        self.b_mb(&mut scratch, mbx, mby, qp, &mut last_qp);
                    } else {
                        self.p_mb(&mut scratch, mbx, mby, qp, &mut last_qp, &mut skip_run, Some(&cab));
                    }
                    self.cabac_mb(&mut cab, mbx, mby, if key { 0 } else if self.bpic { 2 } else { 1 });
                    cab.terminate(mby + 1 == last && mbx + 1 == self.mbw); // end_of_slice_flag
                }
            }
            w.append(&cab.w);
            return w.into_bytes();
        }
        for mby in first..last {
            for mbx in 0..self.mbw {
                if key {
                    self.intra_mb(&mut w, mbx, mby, qp, &mut last_qp, false);
                } else {
                    self.p_mb(&mut w, mbx, mby, qp, &mut last_qp, &mut skip_run, None);
                }
            }
        }
        if !key && skip_run > 0 {
            w.ue(skip_run);
        }
        w.trailing();
        w.into_bytes()
    }

    // ----- neighbours ---------------------------------------------------------

    /// A neighbouring macroblock, if it's in the picture and in this slice.
    fn mb(&self, mbx: isize, mby: isize) -> Option<&MbInfo> {
        let top = SLICE_TOP.with(|t| t.get()) as isize;
        (mbx >= 0 && mby >= top && (mbx as usize) < self.mbw && (mby as usize) < self.mbh).then(|| &self.info[mby as usize * self.mbw + mbx as usize])
    }

    /// nC (9.2.1) of a 4x4 block: `plane` 0 luma (bx, by in 0..4), 1 / 2 chroma (0..2).
    fn nc(&self, cur: &[u8; 24], mbx: usize, mby: usize, plane: usize, bx: usize, by: usize) -> i32 {
        let n = if plane == 0 { 4 } else { 2 };
        let base = if plane == 0 { 0 } else { 16 + (plane - 1) * 4 };
        let get = |dx: isize, dy: isize| -> Option<i32> {
            let (x, y) = (bx as isize + dx, by as isize + dy);
            if x >= 0 && y >= 0 {
                return Some(cur[base + y as usize * n + x as usize] as i32);
            }
            let m = self.mb(mbx as isize + if x < 0 { -1 } else { 0 }, mby as isize + if y < 0 { -1 } else { 0 })?;
            let (xx, yy) = (x.rem_euclid(n as isize) as usize, y.rem_euclid(n as isize) as usize);
            Some(m.nz[base + yy * n + xx] as i32)
        };
        match (get(-1, 0), get(0, -1)) {
            (Some(a), Some(b)) => (a + b + 1) >> 1,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => 0,
        }
    }

    // ----- intra ----------------------------------------------------------------

    /// 16x16 luma prediction mode `mode` (0 V, 1 H, 2 DC, 3 plane) from the rebuilt picture.
    fn pred16(&self, mbx: usize, mby: usize, mode: u8) -> [u8; 256] {
        let r = &self.rec[0];
        let (x0, y0) = (mbx * 16, mby * 16);
        let (has_t, has_l) = (mby > SLICE_TOP.with(|t| t.get()), mbx > 0);
        let mut p = [0u8; 256];
        match mode {
            0 => {
                for y in 0..16 {
                    for x in 0..16 {
                        p[y * 16 + x] = r.d[(y0 - 1) * r.w + x0 + x];
                    }
                }
            }
            1 => {
                for y in 0..16 {
                    let v = r.d[(y0 + y) * r.w + x0 - 1];
                    p[y * 16..y * 16 + 16].iter_mut().for_each(|o| *o = v);
                }
            }
            3 => {
                // Plane (8.3.3.4): needs the top, left and corner samples.
                let corner = r.d[(y0 - 1) * r.w + x0 - 1] as i32;
                let t = |x: isize| if x < 0 { corner } else { r.d[(y0 - 1) * r.w + x0 + x as usize] as i32 };
                let l = |y: isize| if y < 0 { corner } else { r.d[(y0 + y as usize) * r.w + x0 - 1] as i32 };
                let hh: i32 = (0..8).map(|k| (k + 1) * (t(8 + k as isize) - t(6 - k as isize))).sum();
                let vv: i32 = (0..8).map(|k| (k + 1) * (l(8 + k as isize) - l(6 - k as isize))).sum();
                let a = 16 * (l(15) + t(15));
                let b = (5 * hh + 32) >> 6;
                let c = (5 * vv + 32) >> 6;
                for y in 0..16i32 {
                    for x in 0..16i32 {
                        p[(y * 16 + x) as usize] = ((a + b * (x - 7) + c * (y - 7) + 16) >> 5).clamp(0, 255) as u8;
                    }
                }
            }
            _ => {
                let st: u32 = if has_t { (0..16).map(|x| r.d[(y0 - 1) * r.w + x0 + x] as u32).sum() } else { 0 };
                let sl: u32 = if has_l { (0..16).map(|y| r.d[(y0 + y) * r.w + x0 - 1] as u32).sum() } else { 0 };
                let dc = match (has_t, has_l) {
                    (true, true) => (st + sl + 16) >> 5,
                    (true, false) => (st + 8) >> 4,
                    (false, true) => (sl + 8) >> 4,
                    _ => 128,
                } as u8;
                p.iter_mut().for_each(|o| *o = dc);
            }
        }
        p
    }

    /// Chroma prediction (8.3.4) of plane `c` in mode `mode` (0 DC, 1
    /// horizontal, 2 vertical, 3 plane) for the 8x8 block.
    fn pred_chroma(&self, c: usize, mbx: usize, mby: usize, mode: u8) -> [u8; 64] {
        let r = &self.rec[c];
        let (x0, y0) = (mbx * 8, mby * 8);
        let top = |x: isize| r.d[(y0 - 1) * r.w + (x0 as isize + x) as usize] as i32;
        let left = |y: isize| r.d[(y0 as isize + y) as usize * r.w + x0 - 1] as i32;
        let mut p = [0u8; 64];
        match mode {
            1 => {
                for y in 0..8 {
                    let v = left(y as isize) as u8;
                    p[y * 8..y * 8 + 8].iter_mut().for_each(|o| *o = v);
                }
            }
            2 => {
                for y in 0..8 {
                    for x in 0..8 {
                        p[y * 8 + x] = top(x as isize) as u8;
                    }
                }
            }
            3 => {
                // p[-1, -1] is the corner (both neighbours are there in plane mode).
                let corner = r.d[(y0 - 1) * r.w + x0 - 1] as i32;
                let t = |x: isize| if x < 0 { corner } else { top(x) };
                let l = |y: isize| if y < 0 { corner } else { left(y) };
                let hh: i32 = (0..4).map(|k| (k + 1) * (t(4 + k as isize) - t(2 - k as isize))).sum();
                let vv: i32 = (0..4).map(|k| (k + 1) * (l(4 + k as isize) - l(2 - k as isize))).sum();
                let a = 16 * (l(7) + t(7));
                let b = (34 * hh + 32) >> 6;
                let cc = (34 * vv + 32) >> 6;
                for y in 0..8i32 {
                    for x in 0..8i32 {
                        p[(y * 8 + x) as usize] = ((a + b * (x - 3) + cc * (y - 3) + 16) >> 5).clamp(0, 255) as u8;
                    }
                }
            }
            _ => return self.pred_chroma_dc(c, mbx, mby),
        }
        p
    }

    /// The chroma mode (both planes) with the least SAD, among those available.
    fn best_chroma(&self, mbx: usize, mby: usize) -> u8 {
        let (has_t, has_l) = (mby > SLICE_TOP.with(|t| t.get()), mbx > 0);
        let mut best = (0u8, u32::MAX);
        for mode in 0..4u8 {
            if (mode == 1 && !has_l) || (mode == 2 && !has_t) || (mode == 3 && !(has_t && has_l)) {
                continue;
            }
            let mut sad = 0u32;
            for c in 1..3 {
                let p = self.pred_chroma(c, mbx, mby, mode);
                let src = &self.cur[c];
                for y in 0..8 {
                    for x in 0..8 {
                        sad += (src.d[(mby * 8 + y) * src.w + mbx * 8 + x] as i32 - p[y * 8 + x] as i32).unsigned_abs();
                    }
                }
            }
            // DC costs one bin, the others two or three.
            let sad = sad + if mode == 0 { 0 } else { 2 * self.lm };
            if sad < best.1 {
                best = (mode, sad);
            }
        }
        best.0
    }

    /// DC chroma prediction (8.3.4.1-3) of plane `c` for the 8x8 block.
    fn pred_chroma_dc(&self, c: usize, mbx: usize, mby: usize) -> [u8; 64] {
        let r = &self.rec[c];
        let (x0, y0) = (mbx * 8, mby * 8);
        let (has_t, has_l) = (mby > SLICE_TOP.with(|t| t.get()), mbx > 0);
        let mut p = [0u8; 64];
        for b in 0..4 {
            let (bx, by) = ((b % 2) * 4, (b / 2) * 4);
            let st: u32 = if has_t { (0..4).map(|x| r.d[(y0 - 1) * r.w + x0 + bx + x] as u32).sum() } else { 0 };
            let sl: u32 = if has_l { (0..4).map(|y| r.d[(y0 + by + y) * r.w + x0 - 1] as u32).sum() } else { 0 };
            let dc = if (bx == 0 && by == 0) || (bx > 0 && by > 0) {
                match (has_t, has_l) {
                    (true, true) => (st + sl + 4) >> 3,
                    (false, true) => (sl + 2) >> 2,
                    (true, false) => (st + 2) >> 2,
                    _ => 128,
                }
            } else if bx > 0 {
                if has_t {
                    (st + 2) >> 2
                } else if has_l {
                    (sl + 2) >> 2
                } else {
                    128
                }
            } else if has_l {
                (sl + 2) >> 2
            } else if has_t {
                (st + 2) >> 2
            } else {
                128
            } as u8;
            for y in 0..4 {
                for x in 0..4 {
                    p[(by + y) * 8 + bx + x] = dc;
                }
            }
        }
        p
    }

    fn sad16(&self, pred: &[u8; 256], mbx: usize, mby: usize) -> u32 {
        let c = &self.cur[0];
        let mut s = 0u32;
        for y in 0..16 {
            let row = &c.d[(mby * 16 + y) * c.w + mbx * 16..(mby * 16 + y) * c.w + mbx * 16 + 16];
            for (a, b) in row.iter().zip(&pred[y * 16..y * 16 + 16]) {
                s += (*a as i32 - *b as i32).unsigned_abs();
            }
        }
        s
    }

    /// The best Intra_16x16 mode by SATD (for coding it; `best_intra` is the
    /// SAD for comparing with inter prediction).
    fn best_intra_satd(&self, mbx: usize, mby: usize) -> u8 {
        let mut best = (2u8, u32::MAX);
        let has_t = mby > SLICE_TOP.with(|t| t.get());
        let c = &self.cur[0];
        for mode in 0..4u8 {
            if (mode == 0 && !has_t) || (mode == 1 && mbx == 0) || (mode == 3 && !(has_t && mbx > 0)) {
                continue;
            }
            let p = self.pred16(mbx, mby, mode);
            let mut cost = 0u32;
            for b in 0..16 {
                let (bx, by) = ((b % 4) * 4, (b / 4) * 4);
                let mut d = [0i32; 16];
                for y in 0..4 {
                    for x in 0..4 {
                        d[y * 4 + x] = c.d[(mby * 16 + by + y) * c.w + mbx * 16 + bx + x] as i32 - p[(by + y) * 16 + bx + x] as i32;
                    }
                }
                cost += satd4(&d);
            }
            if cost < best.1 {
                best = (mode, cost);
            }
        }
        best.0
    }

    /// The best Intra_16x16 mode and its SAD.
    fn best_intra(&self, mbx: usize, mby: usize) -> (u8, u32) {
        let mut best = (2u8, u32::MAX);
        let has_t = mby > SLICE_TOP.with(|t| t.get());
        for mode in 0..4u8 {
            if (mode == 0 && !has_t) || (mode == 1 && mbx == 0) || (mode == 3 && !(has_t && mbx > 0)) {
                continue;
            }
            let s = self.sad16(&self.pred16(mbx, mby, mode), mbx, mby);
            if s < best.1 {
                best = (mode, s);
            }
        }
        best
    }

    /// An intra macroblock: Intra_4x4 or Intra_16x16, whichever costs less
    /// (squared error + lambda x bits, each tried for real).
    fn intra_mb(&mut self, w: &mut BitWriter, mbx: usize, mby: usize, qp: i32, last_qp: &mut i32, in_p: bool) -> bool {
        let lambda = 0.85 * 2f64.powf((qp - 12) as f64 / 3.0);
        let mut q16 = *last_qp;
        let mut w16 = BitWriter::new();
        self.intra16_mb(&mut w16, mbx, mby, qp, &mut q16, in_p);
        let c16 = self.ssd_mb(mbx, mby) as f64 + lambda * w16.bits() as f64;
        let info16 = self.info[mby * self.mbw + mbx];
        let mut q4 = *last_qp;
        let mut w4 = BitWriter::new();
        self.intra4_mb(&mut w4, mbx, mby, qp, &mut q4, in_p);
        let c4 = self.ssd_mb(mbx, mby) as f64 + lambda * w4.bits() as f64;
        if c4 < c16 {
            w.append(&w4);
            *last_qp = q4;
        } else {
            // Rebuilt again as Intra_16x16 (the Intra_4x4 try wrote over it).
            let mut again = BitWriter::new();
            let mut q = *last_qp;
            self.intra16_mb(&mut again, mbx, mby, qp, &mut q, in_p);
            debug_assert_eq!(self.info[mby * self.mbw + mbx].nz, info16.nz);
            w.append(&again);
            *last_qp = q;
        }
        true
    }

    /// Squared chroma error (both planes) of the rebuilt macroblock.
    fn ssd_chroma(&self, mbx: usize, mby: usize) -> u64 {
        let mut e = 0u64;
        for c in 1..3 {
            let (s, r) = (&self.cur[c], &self.rec[c]);
            for y in mby * 8..mby * 8 + 8 {
                for x in mbx * 8..mbx * 8 + 8 {
                    let d = s.d[y * s.w + x] as i64 - r.d[y * r.w + x] as i64;
                    e += (d * d) as u64;
                }
            }
        }
        e
    }

    /// Squared luma error of the rebuilt macroblock.
    fn ssd_mb(&self, mbx: usize, mby: usize) -> u64 {
        let (c, r) = (&self.cur[0], &self.rec[0]);
        let mut e = 0u64;
        for y in mby * 16..mby * 16 + 16 {
            for x in mbx * 16..mbx * 16 + 16 {
                let d = c.d[y * c.w + x] as i64 - r.d[y * r.w + x] as i64;
                e += (d * d) as u64;
            }
        }
        e
    }

    /// The Intra_4x4 prediction (8.3.1.2) of the 4x4 block at (x0, y0) (luma
    /// samples) in `mode`, from the rebuilt picture; `avail` = (left, top,
    /// top-left). Only modes that need no samples above-right are used.
    fn pred4(&self, x0: usize, y0: usize, mode: u8, avail: (bool, bool, bool), has_tr: bool) -> [u8; 16] {
        let r = &self.rec[0];
        // p(x, -1) for x in -1..3 and p(-1, y) for y in -1..3.
        let t = |x: isize| r.d[(y0 - 1) * r.w + (x0 as isize + x) as usize] as i32;
        // p(x, -1) for x in 0..7: the top-right four repeat p(3, -1) when not yet decoded.
        let tr = |x: isize| if x < 4 || has_tr { t(x) } else { t(3) };
        let l = |y: isize| r.d[(y0 as isize + y) as usize * r.w + x0 - 1] as i32;
        let (has_l, has_t, _) = avail;
        let mut p = [0u8; 16];
        for y in 0..4isize {
            for x in 0..4isize {
                // The top row / left column, with index -1 the corner.
                let top = |k: isize| if k < 0 { t(-1) } else { t(k) };
                let left = |k: isize| if k < 0 { t(-1) } else { l(k) };
                let v = match mode {
                    0 => t(x),
                    1 => l(y),
                    3 => {
                        // diagonal down-left
                        if x == 3 && y == 3 {
                            (tr(6) + 3 * tr(7) + 2) >> 2
                        } else {
                            (tr(x + y) + 2 * tr(x + y + 1) + tr(x + y + 2) + 2) >> 2
                        }
                    }
                    7 => {
                        // vertical-left
                        let k = x + (y >> 1);
                        if y % 2 == 0 {
                            (tr(k) + tr(k + 1) + 1) >> 1
                        } else {
                            (tr(k) + 2 * tr(k + 1) + tr(k + 2) + 2) >> 2
                        }
                    }
                    2 => {
                        let st: i32 = if has_t { (0..4).map(t).sum() } else { 0 };
                        let sl: i32 = if has_l { (0..4).map(l).sum() } else { 0 };
                        match (has_t, has_l) {
                            (true, true) => (st + sl + 4) >> 3,
                            (true, false) => (st + 2) >> 2,
                            (false, true) => (sl + 2) >> 2,
                            _ => 128,
                        }
                    }
                    4 => {
                        if x > y {
                            (top(x - y - 2) + 2 * top(x - y - 1) + top(x - y) + 2) >> 2
                        } else if x < y {
                            (left(y - x - 2) + 2 * left(y - x - 1) + left(y - x) + 2) >> 2
                        } else {
                            (t(0) + 2 * t(-1) + l(0) + 2) >> 2
                        }
                    }
                    5 => {
                        let z = 2 * x - y;
                        if z >= 0 && z % 2 == 0 {
                            (top(x - (y >> 1) - 1) + top(x - (y >> 1)) + 1) >> 1
                        } else if z > 0 {
                            (top(x - (y >> 1) - 2) + 2 * top(x - (y >> 1) - 1) + top(x - (y >> 1)) + 2) >> 2
                        } else if z == -1 {
                            (l(0) + 2 * t(-1) + t(0) + 2) >> 2
                        } else {
                            (left(y - 1) + 2 * left(y - 2) + left(y - 3) + 2) >> 2
                        }
                    }
                    6 => {
                        let z = 2 * y - x;
                        if z >= 0 && z % 2 == 0 {
                            (left(y - (x >> 1) - 1) + left(y - (x >> 1)) + 1) >> 1
                        } else if z > 0 {
                            (left(y - (x >> 1) - 2) + 2 * left(y - (x >> 1) - 1) + left(y - (x >> 1)) + 2) >> 2
                        } else if z == -1 {
                            (l(0) + 2 * t(-1) + t(0) + 2) >> 2
                        } else {
                            (top(x - 1) + 2 * top(x - 2) + top(x - 3) + 2) >> 2
                        }
                    }
                    _ => {
                        // 8: horizontal-up.
                        let z = x + 2 * y;
                        if z < 5 && z % 2 == 0 {
                            (l(y + (x >> 1)) + l(y + (x >> 1) + 1) + 1) >> 1
                        } else if z < 5 {
                            (l(y + (x >> 1)) + 2 * l(y + (x >> 1) + 1) + l(y + (x >> 1) + 2) + 2) >> 2
                        } else if z == 5 {
                            (l(2) + 3 * l(3) + 2) >> 2
                        } else {
                            l(3)
                        }
                    }
                };
                p[(y * 4 + x) as usize] = v.clamp(0, 255) as u8;
            }
        }
        p
    }

    /// predIntra4x4PredMode (8.3.1.1) for block (bx, by) given the modes chosen so far in this macroblock.
    fn pred_mode4(&self, mbx: usize, mby: usize, cur: &[u8; 16], bx: usize, by: usize) -> u8 {
        let mode_at = |dx: isize, dy: isize| -> Option<u8> {
            let (x, y) = (bx as isize + dx, by as isize + dy);
            if x >= 0 && y >= 0 {
                return Some(cur[y as usize * 4 + x as usize]);
            }
            let m = self.mb(mbx as isize + if x < 0 { -1 } else { 0 }, mby as isize + if y < 0 { -1 } else { 0 })?;
            // Not Intra_4x4 (Intra_16x16, inter): DC.
            Some(m.modes.map_or(2, |ms| ms[(y.rem_euclid(4) * 4 + x.rem_euclid(4)) as usize]))
        };
        match (mode_at(-1, 0), mode_at(0, -1)) {
            (Some(a), Some(b)) => a.min(b),
            _ => 2,
        }
    }

    /// An Intra_4x4 macroblock: each block's mode by SAD (from the rebuilt
    /// neighbours), coded and rebuilt in decoding order.
    fn intra4_mb(&mut self, w: &mut BitWriter, mbx: usize, mby: usize, qp: i32, last_qp: &mut i32, in_p: bool) {
        let (x0, y0) = (mbx * 16, mby * 16);
        let top_row = SLICE_TOP.with(|t| t.get());
        let mut modes = [2u8; 16];
        let mut lv = [[0i32; 16]; 16]; // raster blocks
        let mut mode_bits = BitWriter::new();
        let mut rem: Vec<i8> = Vec::with_capacity(16);
        for blk in 0..16 {
            let (bx, by) = blk_pos(blk);
            let (px, py) = (x0 + bx * 4, y0 + by * 4);
            let has_l = bx > 0 || mbx > 0;
            let has_t = by > 0 || mby > top_row;
            let has_tl = (bx > 0 || mbx > 0) && (by > 0 || mby > top_row);
            // The 4x4 block above-right: decoded already? (Above the macroblock:
            // the one above / above-right; inside: earlier in coding order.)
            let has_tr = if by == 0 {
                mby > top_row && (bx < 3 || mbx + 1 < self.mbw)
            } else if bx == 3 {
                false
            } else {
                let (tx, ty) = (bx + 1, by - 1);
                ((ty / 2) * 2 + tx / 2) * 4 + (ty % 2) * 2 + tx % 2 < blk
            };
            // Each mode by its SATD and its bits (1 for the predicted mode, 4 for another).
            let pm = self.pred_mode4(mbx, mby, &modes, bx, by);
            let mut best = (2u8, u32::MAX, [0u8; 16]);
            for mode in [0u8, 1, 2, 3, 4, 5, 6, 7, 8] {
                let ok = match mode {
                    0 | 3 | 7 => has_t,
                    1 | 8 => has_l,
                    2 => true,
                    _ => has_l && has_t && has_tl,
                };
                if !ok {
                    continue;
                }
                let p = self.pred4(px, py, mode, (has_l, has_t, has_tl), has_tr);
                let mut d = [0i32; 16];
                for yy in 0..4 {
                    for xx in 0..4 {
                        d[yy * 4 + xx] = self.cur[0].d[(py + yy) * self.cur[0].w + px + xx] as i32 - p[yy * 4 + xx] as i32;
                    }
                }
                let sad = satd4(&d) + self.lm * if mode == pm { 1 } else { 4 };
                if sad < best.1 {
                    best = (mode, sad, p);
                }
            }
            let (mode, _, pred) = best;
            if mode == pm {
                mode_bits.flag(true);
                rem.push(-1);
            } else {
                mode_bits.flag(false);
                mode_bits.u(3, if mode < pm { mode } else { mode - 1 } as u32);
                rem.push(if mode < pm { mode } else { mode - 1 } as i8);
            }
            modes[by * 4 + bx] = mode;
            // Residual, quantised, and rebuilt now (the next blocks predict from it).
            let mut res = [0i32; 16];
            for yy in 0..4 {
                for xx in 0..4 {
                    res[yy * 4 + xx] = self.cur[0].d[(py + yy) * self.cur[0].w + px + xx] as i32 - pred[yy * 4 + xx] as i32;
                }
            }
            let l = quant4(&fdct4(&res), qp, true, false);
            lv[by * 4 + bx] = l;
            let mut blk_c = l;
            let rres = if blk_c.iter().any(|v| *v != 0) {
                dequant4(&mut blk_c, qp, false);
                idct4(&mut blk_c);
                blk_c
            } else {
                [0; 16]
            };
            let r = &mut self.rec[0];
            for yy in 0..4 {
                for xx in 0..4 {
                    r.d[(py + yy) * r.w + px + xx] = (pred[yy * 4 + xx] as i32 + rres[yy * 4 + xx]).clamp(0, 255) as u8;
                }
            }
        }
        let mut cbp_luma = 0u8;
        for b8 in 0..4 {
            let blocks = [0, 1, 4, 5].map(|k| (b8 % 2) * 2 + (b8 / 2) * 8 + k);
            if blocks.iter().any(|&b| lv[b].iter().any(|v| *v != 0)) {
                cbp_luma |= 1 << b8;
            }
        }
        let cmode = self.best_chroma(mbx, mby);
        let (cdc, cac, crec) = self.chroma_residual_mode(mbx, mby, qp, true, None, cmode);
        let cbp_chroma = Self::cbp_chroma(&cdc, &cac);
        let cbp = cbp_luma | (cbp_chroma << 4);
        w.ue(if in_p { 5 } else { 0 }); // mb_type I_NxN
        w.append(&mode_bits);
        w.ue(cmode as u32); // intra_chroma_pred_mode
        w.ue(CBP_INTRA.iter().position(|c| *c == cbp).unwrap_or(0) as u32);
        let mut nz = [0u8; 24];
        if cbp != 0 {
            w.se(qp - *last_qp);
            *last_qp = qp;
            for blk in 0..16 {
                let (bx, by) = blk_pos(blk);
                if cbp_luma & (1 << ((by / 2) * 2 + bx / 2)) == 0 {
                    continue;
                }
                let nc = self.nc(&nz, mbx, mby, 0, bx, by);
                let b = &lv[by * 4 + bx];
                let scan: Vec<i32> = ZZ4.iter().map(|&i| b[i]).collect();
                nz[by * 4 + bx] = cavlc_block(w, nc, &scan);
            }
            self.write_chroma(w, mbx, mby, &cdc, &cac, cbp_chroma, &mut nz);
        }
        self.put_chroma(mbx, mby, &crec);
        self.info[mby * self.mbw + mbx] = MbInfo { intra: true, modes: Some(modes), mv: (0, 0), nz };
        let mut sy = Syn { kind: SYN_I4, cmode, cbp_l: cbp_luma, cbp_c: cbp_chroma, luma: lv, cdc, cac, ..Default::default() };
        sy.rem.copy_from_slice(&rem[..16]);
        self.syn[mby * self.mbw + mbx] = sy;
    }

    /// An Intra_16x16 macroblock (in an I or a P slice).
    fn intra16_mb(&mut self, w: &mut BitWriter, mbx: usize, mby: usize, qp: i32, last_qp: &mut i32, in_p: bool) -> bool {
        let mode = self.best_intra_satd(mbx, mby);
        let pred = self.pred16(mbx, mby, mode);
        let (x0, y0) = (mbx * 16, mby * 16);
        // Luma: per 4x4 block, its transform; DC apart.
        let mut ac = [[0i32; 16]; 16]; // raster blocks, raster coefficients
        let mut dcs = [0i32; 16];
        for b in 0..16 {
            let (bx, by) = ((b % 4) * 4, (b / 4) * 4);
            let mut res = [0i32; 16];
            for yy in 0..4 {
                for xx in 0..4 {
                    let s = self.cur[0].d[(y0 + by + yy) * self.cur[0].w + x0 + bx + xx] as i32;
                    res[yy * 4 + xx] = s - pred[(by + yy) * 16 + bx + xx] as i32;
                }
            }
            let t = fdct4(&res);
            dcs[b] = t[0];
            ac[b] = quant4(&t, qp, true, true);
        }
        // DC: Hadamard, halved, quantised.
        let hd = hadamard4(&dcs);
        let (m, e) = ((qp % 6) as usize, qp / 6);
        let qbits = 16 + e;
        let f = (1i64 << qbits) / 3;
        let mut dc_lv = [0i32; 16];
        for i in 0..16 {
            let v = (((hd[i] >> 1).unsigned_abs() as i64 * MF[m][0] as i64 + f) >> qbits) as i32;
            dc_lv[i] = if hd[i] < 0 { -v } else { v }.clamp(-2047, 2047);
        }
        let cbp_luma = if ac.iter().any(|b| b.iter().any(|v| *v != 0)) { 15 } else { 0 };
        // Chroma (its best prediction mode).
        let cmode = self.best_chroma(mbx, mby);
        let (cdc, cac, crec) = self.chroma_residual_mode(mbx, mby, qp, true, None, cmode);
        let cbp_chroma = Self::cbp_chroma(&cdc, &cac);
        // Syntax.
        let mb_type = 1 + mode as u32 + 4 * cbp_chroma as u32 + if cbp_luma == 15 { 12 } else { 0 };
        w.ue(mb_type + if in_p { 5 } else { 0 });
        w.ue(cmode as u32); // intra_chroma_pred_mode
        w.se(qp - *last_qp);
        *last_qp = qp;
        let mut nz = [0u8; 24];
        // Luma DC (counts aren't kept for nC), in scan order.
        let nc0 = self.nc(&nz, mbx, mby, 0, 0, 0);
        let scan: Vec<i32> = ZZ4.iter().map(|&i| dc_lv[i]).collect();
        cavlc_block(w, nc0, &scan);
        if cbp_luma == 15 {
            for blk in 0..16 {
                let (bx, by) = blk_pos(blk);
                let nc = self.nc(&nz, mbx, mby, 0, bx, by);
                let b = &ac[by * 4 + bx];
                let scan: Vec<i32> = ZZ4[1..].iter().map(|&i| b[i]).collect();
                nz[by * 4 + bx] = cavlc_block(w, nc, &scan);
            }
        }
        self.write_chroma(w, mbx, mby, &cdc, &cac, cbp_chroma, &mut nz);
        // Rebuild luma: the decoder's way.
        let mut dc = hadamard4(&dc_lv);
        let ls = 16 * NORM4[m][0];
        for v in dc.iter_mut() {
            *v = if qp >= 36 { (*v * ls) << (qp / 6 - 6) } else { (*v * ls + (1 << (5 - qp / 6))) >> (6 - qp / 6) };
        }
        for b in 0..16 {
            let (bx, by) = ((b % 4) * 4, (b / 4) * 4);
            let mut blk = if cbp_luma == 15 { ac[b] } else { [0; 16] };
            blk[0] = dc[b];
            dequant4(&mut blk, qp, true);
            let res = if blk.iter().any(|v| *v != 0) {
                idct4(&mut blk);
                blk
            } else {
                [0; 16]
            };
            let r = &mut self.rec[0];
            for yy in 0..4 {
                for xx in 0..4 {
                    let p = pred[(by + yy) * 16 + bx + xx] as i32 + res[yy * 4 + xx];
                    r.d[(y0 + by + yy) * r.w + x0 + bx + xx] = p.clamp(0, 255) as u8;
                }
            }
        }
        self.put_chroma(mbx, mby, &crec);
        self.info[mby * self.mbw + mbx] = MbInfo { intra: true, modes: None, mv: (0, 0), nz };
        self.syn[mby * self.mbw + mbx] = Syn { kind: SYN_I16, i16_pred: mode, cmode, cbp_l: cbp_luma, cbp_c: cbp_chroma, dc: dc_lv, luma: ac, cdc, cac, ..Default::default() };
        true
    }

    fn cbp_chroma(cdc: &[[i32; 4]; 2], cac: &[[[i32; 16]; 4]; 2]) -> u8 {
        if cac.iter().any(|p| p.iter().any(|b| b.iter().any(|v| *v != 0))) {
            2
        } else if cdc.iter().any(|p| p.iter().any(|v| *v != 0)) {
            1
        } else {
            0
        }
    }

    /// Chroma of a macroblock: DC levels, AC levels (raster) and the rebuilt
    /// 8x8 blocks, from DC intra prediction or `inter` (the motion-compensated prediction).
    #[allow(clippy::type_complexity)]
    fn chroma_residual(&self, mbx: usize, mby: usize, qp: i32, intra: bool, inter: Option<&[[u8; 64]; 2]>) -> ([[i32; 4]; 2], [[[i32; 16]; 4]; 2], [[u8; 64]; 2]) {
        self.chroma_residual_mode(mbx, mby, qp, intra, inter, 0)
    }

    /// `chroma_residual` with intra prediction mode `cmode`.
    #[allow(clippy::type_complexity)]
    fn chroma_residual_mode(&self, mbx: usize, mby: usize, qp: i32, intra: bool, inter: Option<&[[u8; 64]; 2]>, cmode: u8) -> ([[i32; 4]; 2], [[[i32; 16]; 4]; 2], [[u8; 64]; 2]) {
        let qpc = chroma_qp(qp);
        let (m, e) = ((qpc % 6) as usize, qpc / 6);
        let mut cdc = [[0i32; 4]; 2];
        let mut cac = [[[0i32; 16]; 4]; 2];
        let mut crec = [[0u8; 64]; 2];
        for c in 0..2 {
            let pred = match inter {
                Some(p) => p[c],
                None => self.pred_chroma(1 + c, mbx, mby, cmode),
            };
            let src = &self.cur[1 + c];
            let (x0, y0) = (mbx * 8, mby * 8);
            let mut dcs = [0i32; 4];
            for b in 0..4 {
                let (bx, by) = ((b % 2) * 4, (b / 2) * 4);
                let mut res = [0i32; 16];
                for yy in 0..4 {
                    for xx in 0..4 {
                        res[yy * 4 + xx] = src.d[(y0 + by + yy) * src.w + x0 + bx + xx] as i32 - pred[(by + yy) * 8 + bx + xx] as i32;
                    }
                }
                let t = fdct4(&res);
                dcs[b] = t[0];
                cac[c][b] = quant4(&t, qpc, intra, true);
            }
            let h = hadamard2(&dcs);
            let qbits = 16 + e;
            let f = (1i64 << qbits) / if intra { 3 } else { 6 };
            for i in 0..4 {
                let v = ((h[i].unsigned_abs() as i64 * MF[m][0] as i64 + f) >> qbits) as i32;
                cdc[c][i] = if h[i] < 0 { -v } else { v }.clamp(-2047, 2047);
            }
            // The decoder's rebuild.
            let f2 = hadamard2(&cdc[c]);
            let ls = 16 * NORM4[m][0];
            let has_ac = cac[c].iter().any(|b| b.iter().any(|v| *v != 0));
            for b in 0..4 {
                let (bx, by) = ((b % 2) * 4, (b / 2) * 4);
                let mut blk = if has_ac { cac[c][b] } else { [0; 16] };
                blk[0] = ((f2[b] * ls) << e) >> 5;
                dequant4(&mut blk, qpc, true);
                let res = if blk.iter().any(|v| *v != 0) {
                    idct4(&mut blk);
                    blk
                } else {
                    [0; 16]
                };
                for yy in 0..4 {
                    for xx in 0..4 {
                        let p = pred[(by + yy) * 8 + bx + xx] as i32 + res[yy * 4 + xx];
                        crec[c][(by + yy) * 8 + bx + xx] = p.clamp(0, 255) as u8;
                    }
                }
            }
            if !has_ac {
                cac[c] = [[0; 16]; 4];
            }
        }
        (cdc, cac, crec)
    }

    fn write_chroma(&self, w: &mut BitWriter, mbx: usize, mby: usize, cdc: &[[i32; 4]; 2], cac: &[[[i32; 16]; 4]; 2], cbp_chroma: u8, nz: &mut [u8; 24]) {
        if cbp_chroma > 0 {
            for p in cdc {
                cavlc_block(w, -1, p);
            }
        }
        if cbp_chroma == 2 {
            for c in 0..2 {
                for b in 0..4 {
                    let (bx, by) = (b % 2, b / 2);
                    let nc = self.nc(nz, mbx, mby, 1 + c, bx, by);
                    let scan: Vec<i32> = ZZ4[1..].iter().map(|&i| cac[c][b][i]).collect();
                    nz[16 + c * 4 + b] = cavlc_block(w, nc, &scan);
                }
            }
        }
    }

    fn put_chroma(&mut self, mbx: usize, mby: usize, crec: &[[u8; 64]; 2]) {
        for c in 0..2 {
            let r = &mut self.rec[1 + c];
            for y in 0..8 {
                r.d[(mby * 8 + y) * r.w + mbx * 8..(mby * 8 + y) * r.w + mbx * 8 + 8].copy_from_slice(&crec[c][y * 8..y * 8 + 8]);
            }
        }
    }

    // ----- inter ------------------------------------------------------------------

    /// The motion vector predictor of a 16x16 partition (8.4.1.3), and the
    /// P_Skip vector (8.4.1.1), in quarter samples.
    fn mv_pred(&self, mbx: usize, mby: usize) -> ((i32, i32), (i32, i32)) {
        let (x, y) = (mbx as isize, mby as isize);
        let get = |m: Option<&MbInfo>| -> (bool, i32, (i32, i32)) {
            match m {
                None => (false, -1, (0, 0)),
                Some(i) if i.intra => (true, -1, (0, 0)),
                Some(i) => (true, 0, i.mv),
            }
        };
        let a = get(self.mb(x - 1, y));
        let b = get(self.mb(x, y - 1));
        let mut c = get(self.mb(x + 1, y - 1));
        if !c.0 {
            c = get(self.mb(x - 1, y - 1));
        }
        let pred = if !b.0 && !c.0 && a.0 {
            a.2
        } else {
            let zero_refs = [a, b, c].iter().filter(|n| n.1 == 0).count();
            if zero_refs == 1 {
                [a, b, c].iter().find(|n| n.1 == 0).map(|n| n.2).unwrap_or((0, 0))
            } else {
                let med = |p: i32, q: i32, r: i32| p.max(q).min(p.min(q).max(r));
                (med(a.2 .0, b.2 .0, c.2 .0), med(a.2 .1, b.2 .1, c.2 .1))
            }
        };
        let skip = if !a.0 || !b.0 || (a.1 == 0 && a.2 == (0, 0)) || (b.1 == 0 && b.2 == (0, 0)) { (0, 0) } else { pred };
        (pred, skip)
    }

    /// The prediction for motion vector `mv` (quarter samples; whole samples
    /// only here): 16x16 luma and two 8x8 chroma blocks.
    fn mc(&self, rs: &RefSet, mbx: usize, mby: usize, mv: (i32, i32)) -> ([u8; 256], [[u8; 64]; 2]) {
        let l = self.luma16(rs, mbx, mby, mv);
        // Chroma: eighth samples, bilinear (8.4.2.2.2).
        let mut c = [[0u8; 64]; 2];
        let (fx, fy) = ((mv.0 & 7) as u32, (mv.1 & 7) as u32);
        let (cx, cy) = ((mbx * 8) as isize + (mv.0 >> 3) as isize, (mby * 8) as isize + (mv.1 >> 3) as isize);
        for (k, out) in c.iter_mut().enumerate() {
            let r = &rs.refp[1 + k];
            for y in 0..8 {
                for x in 0..8 {
                    let (px, py) = (cx + x as isize, cy + y as isize);
                    let (a, b, cc, d) = (r.at(px, py) as u32, r.at(px + 1, py) as u32, r.at(px, py + 1) as u32, r.at(px + 1, py + 1) as u32);
                    out[y * 8 + x] = (((8 - fx) * (8 - fy) * a + fx * (8 - fy) * b + (8 - fx) * fy * cc + fx * fy * d + 32) >> 6) as u8;
                }
            }
        }
        (l, c)
    }

    /// The last reference picture (P pictures' reference; B pictures' list 1).
    fn rs_last(&self) -> RefSet<'_> {
        RefSet { refp: &self.refp, ext: &self.ext, ext_w: self.ext_w }
    }

    /// The reference before it (B pictures' list 0).
    fn rs_prev(&self) -> RefSet<'_> {
        RefSet { refp: &self.refp0, ext: &self.ext0, ext_w: self.ext0_w }
    }

    /// A B picture's macroblock: spatial direct (B_Skip without coefficients),
    /// list 0, list 1 or both (averaged), or intra; by SAD and vector bits.
    fn b_mb(&mut self, w: &mut BitWriter, mbx: usize, mby: usize, qp: i32, last_qp: &mut i32) {
        let idx = mby * self.mbw + mbx;
        let (x, y) = (mbx as isize, mby as isize);
        let nb = |dx: isize, dy: isize| -> Option<BInfo> { self.mb(x + dx, y + dy).map(|_| self.binfo[(y + dy) as usize * self.mbw + (x + dx) as usize]) };
        let (a, b) = (nb(-1, 0), nb(0, -1));
        let c = nb(1, -1).or_else(|| nb(-1, -1));
        // Vector prediction for list l, reference r (8.4.1.3, 16x16).
        let pred = |l: usize, r: i8| -> (i32, i32) {
            let get = |n: Option<BInfo>| n.map_or((false, -1i8, (0, 0)), |n| (true, n.r[l], if n.r[l] >= 0 { n.mv[l] } else { (0, 0) }));
            let (a, b, c) = (get(a), get(b), get(c));
            if !b.0 && !c.0 && a.0 {
                return a.2;
            }
            let same: Vec<_> = [a, b, c].into_iter().filter(|n| n.1 == r).collect();
            if same.len() == 1 {
                return same[0].2;
            }
            let med = |p: i32, q: i32, s: i32| p.max(q).min(p.min(q).max(s));
            (med(a.2 .0, b.2 .0, c.2 .0), med(a.2 .1, b.2 .1, c.2 .1))
        };
        // Spatial direct (8.4.1.2.2): the neighbours' smallest references,
        // vectors predicted; zero where the co-located block barely moves.
        let minpos = |p: i8, q: i8| if p >= 0 && q >= 0 { p.min(q) } else { p.max(q) };
        let rf = |n: Option<BInfo>, l: usize| n.map_or(-1, |n| n.r[l]);
        let mut dref = [minpos(rf(a, 0), minpos(rf(b, 0), rf(c, 0))), minpos(rf(a, 1), minpos(rf(b, 1), rf(c, 1)))];
        let mut dmv = [(0, 0); 2];
        if dref[0] < 0 && dref[1] < 0 {
            dref = [0, 0];
        } else {
            let col = self.anchor_info[idx];
            let col_zero = !col.intra && col.mv.0.abs() <= 1 && col.mv.1.abs() <= 1;
            for l in 0..2 {
                if dref[l] >= 0 {
                    dmv[l] = if dref[l] == 0 && col_zero { (0, 0) } else { pred(l, dref[l]) };
                }
            }
        }
        let avg = |p: &[u8], q: &[u8], out: &mut [u8]| {
            for ((o, a), b) in out.iter_mut().zip(p).zip(q) {
                *o = ((*a as u16 + *b as u16 + 1) >> 1) as u8;
            }
        };
        let (rs0, rs1) = (self.rs_prev(), self.rs_last());
        let both = |m0: (i32, i32), m1: (i32, i32)| -> ([u8; 256], [[u8; 64]; 2]) {
            let (l0, c0) = self.mc(&rs0, mbx, mby, m0);
            let (l1, c1) = self.mc(&rs1, mbx, mby, m1);
            let (mut l, mut cc) = ([0u8; 256], [[0u8; 64]; 2]);
            avg(&l0, &l1, &mut l);
            avg(&c0[0], &c1[0], &mut cc[0]);
            avg(&c0[1], &c1[1], &mut cc[1]);
            (l, cc)
        };
        let direct = match (dref[0] >= 0, dref[1] >= 0) {
            (true, true) => both(dmv[0], dmv[1]),
            (true, false) => self.mc(&rs0, mbx, mby, dmv[0]),
            _ => self.mc(&rs1, mbx, mby, dmv[1]),
        };
        let (p0, p1) = (pred(0, 0), pred(1, 0));
        let (mv0, sad0) = self.search(&rs0, mbx, mby, p0);
        let (mv1, sad1) = self.search(&rs1, mbx, mby, p1);
        let bi = both(mv0, mv1);
        let lm = self.lm;
        let bits = |d: i32| lm * mvd_bits(d);
        let vb = |m: (i32, i32), p: (i32, i32)| bits(m.0 - p.0) + bits(m.1 - p.1);
        let sad_d = self.sad16(&direct.0, mbx, mby);
        let sad_bi = self.sad16(&bi.0, mbx, mby) + vb(mv0, p0) + vb(mv1, p1) + 6;
        // (kind, cost): direct is favoured a little (it sends no vectors).
        // Sending a type and vectors costs bits: direct (none) wins unless
        // another is clearly better (about 20 bits' worth, lambda for SAD).
        let bias = (20.0 * 0.85 * 2f64.powf((qp - 12) as f64 / 6.0)) as u32;
        let cands = [(SYN_BDIR, sad_d), (SYN_BL0, sad0 + bias), (SYN_BL1, sad1 + bias), (SYN_BBI, sad_bi + bias)];
        let (kind, best) = cands.iter().copied().min_by_key(|c| c.1).unwrap_or((SYN_BDIR, sad_d));
        let (_, isad) = self.best_intra(mbx, mby);
        if isad + 300 < best {
            self.intra_mb(w, mbx, mby, qp, last_qp, true);
            self.binfo[idx] = BInfo { r: [-1, -1], mv: [(0, 0); 2] };
            return;
        }
        let (lp, cp, info) = match kind {
            SYN_BDIR => (direct.0, direct.1, BInfo { r: dref, mv: dmv }),
            SYN_BL0 => {
                let (l, c) = self.mc(&rs0, mbx, mby, mv0);
                (l, c, BInfo { r: [0, -1], mv: [mv0, (0, 0)] })
            }
            SYN_BL1 => {
                let (l, c) = self.mc(&rs1, mbx, mby, mv1);
                (l, c, BInfo { r: [-1, 0], mv: [(0, 0), mv1] })
            }
            _ => (bi.0, bi.1, BInfo { r: [0, 0], mv: [mv0, mv1] }),
        };
        // Residual (4x4), with stray small 8x8 blocks dropped as in P pictures.
        let (x0, y0) = (mbx * 16, mby * 16);
        let mut lv = [[0i32; 16]; 16];
        for bk in 0..16 {
            let (bx, by) = ((bk % 4) * 4, (bk / 4) * 4);
            let mut res = [0i32; 16];
            for yy in 0..4 {
                for xx in 0..4 {
                    res[yy * 4 + xx] = self.cur[0].d[(y0 + by + yy) * self.cur[0].w + x0 + bx + xx] as i32 - lp[(by + yy) * 16 + bx + xx] as i32;
                }
            }
            lv[bk] = quant4(&fdct4(&res), qp, false, false);
        }
        let mut cbp_luma = 0u8;
        for b8 in 0..4 {
            let blocks = [0, 1, 4, 5].map(|k| (b8 % 2) * 2 + (b8 / 2) * 8 + k);
            let energy: i32 = blocks.iter().map(|&bk| lv[bk].iter().map(|v| v.abs()).sum::<i32>()).sum();
            let ones = blocks.iter().all(|&bk| lv[bk].iter().all(|v| v.abs() <= 1));
            if energy > 0 && !(ones && energy <= 3) {
                cbp_luma |= 1 << b8;
            } else {
                for &bk in &blocks {
                    lv[bk] = [0; 16];
                }
            }
        }
        let (cdc, cac, crec) = self.chroma_residual(mbx, mby, qp, false, Some(&cp));
        let cbp_chroma = Self::cbp_chroma(&cdc, &cac);
        let kind = if kind == SYN_BDIR && cbp_luma == 0 && cbp_chroma == 0 { SYN_BSKIP } else { kind };
        let mvd = if info.r[0] >= 0 { (info.mv[0].0 - p0.0, info.mv[0].1 - p0.1) } else { (0, 0) };
        let mvd1 = if info.r[1] >= 0 { (info.mv[1].0 - p1.0, info.mv[1].1 - p1.1) } else { (0, 0) };
        let is_direct = kind == SYN_BDIR || kind == SYN_BSKIP;
        self.syn[idx] = Syn { kind, mvd: if is_direct { (0, 0) } else { mvd }, mvd1: if is_direct { (0, 0) } else { mvd1 }, cbp_l: cbp_luma, cbp_c: cbp_chroma, luma: lv, cdc, cac, ..Default::default() };
        self.binfo[idx] = info;
        // Rebuild (intra neighbours predict from it).
        for bk in 0..16 {
            let (bx, by) = ((bk % 4) * 4, (bk / 4) * 4);
            let mut blk = lv[bk];
            let res = if blk.iter().any(|v| *v != 0) {
                dequant4(&mut blk, qp, false);
                idct4(&mut blk);
                blk
            } else {
                [0; 16]
            };
            let rr = &mut self.rec[0];
            for yy in 0..4 {
                for xx in 0..4 {
                    let p = lp[(by + yy) * 16 + bx + xx] as i32 + res[yy * 4 + xx];
                    rr.d[(y0 + by + yy) * rr.w + x0 + bx + xx] = p.clamp(0, 255) as u8;
                }
            }
        }
        let crec = if cbp_chroma == 0 { cp } else { crec };
        self.put_chroma(mbx, mby, &crec);
        self.info[idx] = MbInfo { intra: false, modes: None, mv: (0, 0), nz: [0; 24] };
    }

    /// Waits for the reference being made for this picture (if any) and puts it in place.
    fn take_ref(&mut self) {
        if let Some(h) = self.next_ref.take() {
            if let Ok(Some(w)) = h.join() {
                self.dec = w.dec;
                self.refp = w.planes;
                self.ext = w.ext;
                self.ext_w = w.ext_w;
            }
        }
    }
}

/// Making the next reference: the coded picture through our decoder (its
/// deblocked picture; the rebuilt one if that fails), then its half samples.
struct RefWork {
    dec: Option<super::h264::H264Decoder>,
    sample: Vec<u8>,
    planes: [Plane; 3],
    rec: [Plane; 3],
    ext: [Vec<u8>; 4],
    ext_w: usize,
}

impl RefWork {
    fn run(mut self) -> RefWork {
        self.planes = self.rec.clone();
        if let Some(Ok(Some((f, _)))) = self.dec.as_mut().map(|d| d.decode(&self.sample)) {
            for (k, p) in f.planes.iter().enumerate().take(3) {
                let r = &mut self.planes[k];
                for y in 0..r.h.min(p.height) {
                    for x in 0..r.w.min(p.width) {
                        r.d[y * r.w + x] = p.data[y * p.stride + x] as u8;
                    }
                }
            }
        }
        let (ext, w) = build_ext(&self.planes[0]);
        self.ext = ext;
        self.ext_w = w;
        self
    }
}

/// The reference's luma with EXT samples of edge round it, and its half-sample
/// planes (8.4.2.2.1): [whole, b (across), h (down), j (centre)], and their width.
fn build_ext(r: &Plane) -> ([Vec<u8>; 4], usize) {
    {
        let (w, h) = (r.w + 2 * EXT, r.h + 2 * EXT);
        let mut g = vec![0u8; w * h];
        for y in 0..h {
            let sy = (y as isize - EXT as isize).clamp(0, r.h as isize - 1) as usize;
            let src = &r.d[sy * r.w..sy * r.w + r.w];
            let row = &mut g[y * w..y * w + w];
            row[..EXT].iter_mut().for_each(|v| *v = src[0]);
            row[EXT..EXT + r.w].copy_from_slice(src);
            row[EXT + r.w..].iter_mut().for_each(|v| *v = src[r.w - 1]);
        }
        let tap = |a: i32, b: i32, c: i32, d: i32, e: i32, f: i32| a - 5 * b + 20 * c + 20 * d - 5 * e + f;
        // b1 (across, unrounded: j needs it), b and h; whole rows (on the
        // workers, in bands), clamped only at the ends.
        let mut b1 = vec![0i32; w * h];
        let mut bp = vec![0u8; w * h];
        let mut hp = vec![0u8; w * h];
        let band = h.div_ceil(super::pool::threads().max(1) * 2).max(1);
        let jobs: Vec<std::sync::Mutex<(usize, &mut [i32], &mut [u8], &mut [u8])>> = b1
            .chunks_mut(band * w)
            .zip(bp.chunks_mut(band * w))
            .zip(hp.chunks_mut(band * w))
            .enumerate()
            .map(|(k, ((a, b), c))| std::sync::Mutex::new((k * band, a, b, c)))
            .collect();
        let g_ref = &g;
        super::pool::run(jobs.len(), &|k| {
            let g = g_ref;
            let mut guard = jobs[k].lock().unwrap_or_else(|e| e.into_inner());
            let (y_start, b1, bp, hp) = &mut *guard;
            let rows_here = b1.len() / w;
            for ly in 0..rows_here {
            let y = *y_start + ly;
            let row = &g[y * w..y * w + w];
            let at = |x: isize| row[x.clamp(0, w as isize - 1) as usize] as i32;
            for x in 0..w {
                let v = if x >= 2 && x + 3 < w {
                    tap(row[x - 2] as i32, row[x - 1] as i32, row[x] as i32, row[x + 1] as i32, row[x + 2] as i32, row[x + 3] as i32)
                } else {
                    let x = x as isize;
                    tap(at(x - 2), at(x - 1), at(x), at(x + 1), at(x + 2), at(x + 3))
                };
                b1[ly * w + x] = v;
                bp[ly * w + x] = clip1((v + 16) >> 5);
            }
            let ry = |d: isize| ((y as isize + d).clamp(0, h as isize - 1) as usize) * w;
            let (r0, r1, r2, r3, r4, r5) = (ry(-2), ry(-1), ry(0), ry(1), ry(2), ry(3));
            for x in 0..w {
                let v = tap(g[r0 + x] as i32, g[r1 + x] as i32, g[r2 + x] as i32, g[r3 + x] as i32, g[r4 + x] as i32, g[r5 + x] as i32);
                hp[ly * w + x] = clip1((v + 16) >> 5);
            }
            }
        });
        drop(jobs);
        let mut jp = vec![0u8; w * h];
        {
            let b1 = &b1;
            let jobs: Vec<std::sync::Mutex<(usize, &mut [u8])>> = jp.chunks_mut(band * w).enumerate().map(|(k, c)| std::sync::Mutex::new((k * band, c))).collect();
            super::pool::run(jobs.len(), &|k| {
                let mut guard = jobs[k].lock().unwrap_or_else(|e| e.into_inner());
                let (y_start, out) = &mut *guard;
                for ly in 0..out.len() / w {
                    let y = *y_start + ly;
                    let ry = |d: isize| ((y as isize + d).clamp(0, h as isize - 1) as usize) * w;
                    let (r0, r1, r2, r3, r4, r5) = (ry(-2), ry(-1), ry(0), ry(1), ry(2), ry(3));
                    for x in 0..w {
                        let v = tap(b1[r0 + x], b1[r1 + x], b1[r2 + x], b1[r3 + x], b1[r4 + x], b1[r5 + x]);
                        out[ly * w + x] = clip1((v + 512) >> 10);
                    }
                }
            });
        }
        ([g, bp, hp, jp], w)
    }
}

impl Encoder {

    /// Where the samples of quarter offset (fx, fy) come from (Table 8-12):
    /// one plane (whole or half samples) or the average of two, each with its
    /// own offset (0 or one sample right / down) in the extended planes.
    fn qsrc(&self, rs: &RefSet, fx: i32, fy: i32) -> ((usize, usize), Option<(usize, usize)>) {
        let w = rs.ext_w;
        let (g, b, h, j) = ((0, 0), (1, 0), (2, 0), (3, 0));
        let right = |p: (usize, usize)| (p.0, p.1 + 1);
        let down = |p: (usize, usize)| (p.0, p.1 + w);
        match (fx, fy) {
            (0, 0) => (g, None),
            (1, 0) => (g, Some(b)),
            (2, 0) => (b, None),
            (3, 0) => (b, Some(right(g))),
            (0, 1) => (g, Some(h)),
            (0, 2) => (h, None),
            (0, 3) => (h, Some(down(g))),
            (1, 1) => (b, Some(h)),
            (3, 1) => (b, Some(right(h))),
            (1, 3) => (h, Some(down(b))),
            (3, 3) => (right(h), Some(down(b))),
            (2, 1) => (b, Some(j)),
            (2, 2) => (j, None),
            (2, 3) => (j, Some(down(b))),
            (1, 2) => (h, Some(j)),
            _ => (j, Some(right(h))),
        }
    }

    /// Row `y` (16 samples) of the prediction for `mv` (quarter samples) at block (x0, y0).
    #[inline]
    fn pred_row(&self, rs: &RefSet, x0: usize, y0: usize, mv: (i32, i32), y: usize, out: &mut [u8; 16]) {
        let w = rs.ext_w;
        let (bx, by) = (x0 as isize + (mv.0 >> 2) as isize + EXT as isize, y0 as isize + (mv.1 >> 2) as isize + EXT as isize);
        let base = (by as usize + y) * w + bx as usize;
        let (a, b) = self.qsrc(rs, mv.0 & 3, mv.1 & 3);
        let pa = &rs.ext[a.0][base + a.1..base + a.1 + 16];
        match b {
            None => out.copy_from_slice(pa),
            Some(b) => {
                let pb = &rs.ext[b.0][base + b.1..base + b.1 + 16];
                for ((o, p), q) in out.iter_mut().zip(pa).zip(pb) {
                    *o = ((*p as u32 + *q as u32 + 1) >> 1) as u8;
                }
            }
        }
    }

    /// The 16x16 luma prediction for `mv` (quarter samples).
    fn luma16(&self, rs: &RefSet, mbx: usize, mby: usize, mv: (i32, i32)) -> [u8; 256] {
        let mut l = [0u8; 256];
        let mut row = [0u8; 16];
        for y in 0..16 {
            self.pred_row(rs, mbx * 16, mby * 16, mv, y, &mut row);
            l[y * 16..y * 16 + 16].copy_from_slice(&row);
        }
        l
    }

    fn sad_q(&self, rs: &RefSet, mbx: usize, mby: usize, mv: (i32, i32), best: u32) -> u32 {
        let c = &self.cur[0];
        let (x0, y0) = (mbx * 16, mby * 16);
        let mut row = [0u8; 16];
        let mut s = 0u32;
        for y in 0..16 {
            self.pred_row(rs, x0, y0, mv, y, &mut row);
            let src = &c.d[(y0 + y) * c.w + x0..(y0 + y) * c.w + x0 + 16];
            for (a, b) in src.iter().zip(&row) {
                s += (*a as i32 - *b as i32).unsigned_abs();
            }
            if s >= best {
                return s;
            }
        }
        s
    }

    fn sad_ref(&self, rs: &RefSet, mbx: usize, mby: usize, dx: i32, dy: i32, best: u32) -> u32 {
        let c = &self.cur[0];
        let r = &rs.refp[0];
        let (x0, y0) = (mbx * 16, mby * 16);
        let (rx, ry) = (x0 as isize + dx as isize, y0 as isize + dy as isize);
        let inside = rx >= 0 && ry >= 0 && rx as usize + 16 <= r.w && ry as usize + 16 <= r.h;
        let mut s = 0u32;
        for y in 0..16 {
            let src = &c.d[(y0 + y) * c.w + x0..(y0 + y) * c.w + x0 + 16];
            if inside {
                let o = (ry as usize + y) * r.w + rx as usize;
                for (a, b) in src.iter().zip(&r.d[o..o + 16]) {
                    s += (*a as i32 - *b as i32).unsigned_abs();
                }
            } else {
                for (x, a) in src.iter().enumerate() {
                    s += (*a as i32 - r.at(rx + x as isize, ry + y as isize) as i32).unsigned_abs();
                }
            }
            if s >= best {
                return s;
            }
        }
        s
    }

    /// Whole-sample motion search: the predictor, zero, then a small diamond
    /// walk from the best (and a wider first step). Returns (mv in quarter samples, SAD).
    fn search(&self, rs: &RefSet, mbx: usize, mby: usize, pred: (i32, i32)) -> ((i32, i32), u32) {
        let range = RANGE;
        // The vector's bits weigh in a little (lambda ~ the quantiser).
        let lm = self.lm;
        let bits = |d: i32| lm * mvd_bits(d);
        let cost = |dx: i32, dy: i32| -> u32 { bits(dx * 4 - pred.0) + bits(dy * 4 - pred.1) };
        let mut best = ((0i32, 0i32), u32::MAX);
        let try_at = |dx: i32, dy: i32, best: &mut ((i32, i32), u32)| {
            if dx.abs() > range || dy.abs() > range {
                return;
            }
            let s = self.sad_ref(rs, mbx, mby, dx, dy, best.1).saturating_add(cost(dx, dy));
            if s < best.1 {
                *best = ((dx, dy), s);
            }
        };
        try_at(0, 0, &mut best);
        try_at(pred.0 >> 2, pred.1 >> 2, &mut best);
        for step in [8, 4, 2, 1] {
            loop {
                let (cx, cy) = best.0;
                let before = best.1;
                for (dx, dy) in [(step, 0), (-step, 0), (0, step), (0, -step)] {
                    try_at(cx + dx, cy + dy, &mut best);
                }
                if best.1 >= before {
                    break;
                }
            }
        }
        // The diagonals around the final point.
        let (cx, cy) = best.0;
        for (dx, dy) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            try_at(cx + dx, cy + dy, &mut best);
        }
        // Then half and quarter samples round it.
        let mut q = ((best.0 .0 * 4, best.0 .1 * 4), best.1);
        for step in [2, 1] {
            let (cx, cy) = q.0;
            for (dx, dy) in [(step, 0), (-step, 0), (0, step), (0, -step), (step, step), (step, -step), (-step, step), (-step, -step)] {
                let mv = (cx + dx, cy + dy);
                let s = self.sad_q(rs, mbx, mby, mv, q.1).saturating_add(bits(mv.0 - pred.0) + bits(mv.1 - pred.1));
                if s < q.1 {
                    q = (mv, s);
                }
            }
        }
        q
    }

    /// A macroblock of a P slice: skipped, P_L0_16x16 or intra.
    fn p_mb(&mut self, w: &mut BitWriter, mbx: usize, mby: usize, qp: i32, last_qp: &mut i32, skip_run: &mut u32, cab: Option<&CabacW>) -> bool {
        let (pred, skip_mv) = self.mv_pred(mbx, mby);
        // The searched vector, or the skip vector when it's (almost) as good: skipping costs nothing.
        let (mut mv, mut sad) = self.searched.get(mby * self.mbw + mbx).copied().unwrap_or_else(|| self.search(&self.rs_last(), mbx, mby, pred));
        let lm = self.lm;
        let bits = |d: i32| lm * mvd_bits(d);
        sad = sad.saturating_sub(bits(mv.0) + bits(mv.1)) + bits(mv.0 - pred.0) + bits(mv.1 - pred.1);
        // (TIEPHOID_ENC_RESEARCH: searched again from the real predictor, for comparing.)
        static RESEARCH: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *RESEARCH.get_or_init(|| std::env::var_os("TIEPHOID_ENC_RESEARCH").is_some()) {
            let (m2, s2) = self.search(&self.rs_last(), mbx, mby, pred);
            if s2 < sad {
                (mv, sad) = (m2, s2);
            }
        }
        // Rate-distortion choice (squared error + lambda x bits, each candidate
        // coded for real): the searched vector, the skip vector, and intra
        // where its prediction is anywhere near.
        let lambda = 0.85 * 2f64.powf((qp - 12) as f64 / 3.0);
        let (_, isad) = self.best_intra(mbx, mby);
        #[derive(Clone, Copy, PartialEq)]
        enum Pick {
            Inter((i32, i32)),
            Intra,
        }
        let mut cands = vec![Pick::Inter(mv)];
        if mv != skip_mv {
            cands.push(Pick::Inter(skip_mv));
        }
        if isad < sad + sad / 2 {
            cands.push(Pick::Intra);
        }
        let mut best = (f64::INFINITY, cands[0]);
        if cands.len() > 1 {
            for &c in &cands {
                let mut tw = BitWriter::new();
                let (mut tq, mut tsr) = (*last_qp, *skip_run);
                match c {
                    Pick::Inter(m) => {
                        self.p_inter(&mut tw, mbx, mby, qp, &mut tq, &mut tsr, m, pred, skip_mv);
                    }
                    Pick::Intra => {
                        tw.ue(tsr);
                        self.intra_mb(&mut tw, mbx, mby, qp, &mut tq, true);
                    }
                }
                // Bits: CABAC's own estimate where it codes the stream, else CAVLC's count.
                let bits = match cab {
                    Some(cab) => {
                        let mut e = cab.estimator();
                        self.cabac_mb(&mut e, mbx, mby, 1);
                        e.est.unwrap_or(0.0)
                    }
                    None => {
                        let skipped = self.syn[mby * self.mbw + mbx].kind == SYN_SKIP;
                        if skipped {
                            1.0
                        } else {
                            tw.bits().max(1) as f64
                        }
                    }
                };
                let j = self.ssd_mb(mbx, mby) as f64 + self.ssd_chroma(mbx, mby) as f64 + lambda * bits;
                if j < best.0 {
                    best = (j, c);
                }
            }
        }
        match best.1 {
            Pick::Intra => {
                w.ue(*skip_run);
                *skip_run = 0;
                self.intra_mb(w, mbx, mby, qp, last_qp, true)
            }
            Pick::Inter(m) => self.p_inter(w, mbx, mby, qp, last_qp, skip_run, m, pred, skip_mv),
        }
    }

    /// A P macroblock coded with vector `mv`: P_Skip when it is the skip
    /// vector and no coefficients are left, else P_L0_16x16.
    #[allow(clippy::too_many_arguments)]
    fn p_inter(&mut self, w: &mut BitWriter, mbx: usize, mby: usize, qp: i32, last_qp: &mut i32, skip_run: &mut u32, mv: (i32, i32), pred: (i32, i32), skip_mv: (i32, i32)) -> bool {
        let (lp, cp) = self.mc(&self.rs_last(), mbx, mby, mv);
        let (x0, y0) = (mbx * 16, mby * 16);
        let mut lv = [[0i32; 16]; 16]; // raster blocks
        for b in 0..16 {
            let (bx, by) = ((b % 4) * 4, (b / 4) * 4);
            let mut res = [0i32; 16];
            for yy in 0..4 {
                for xx in 0..4 {
                    let s = self.cur[0].d[(y0 + by + yy) * self.cur[0].w + x0 + bx + xx] as i32;
                    res[yy * 4 + xx] = s - lp[(by + yy) * 16 + bx + xx] as i32;
                }
            }
            lv[b] = quant4(&fdct4(&res), qp, false, false);
        }
        // 8x8 blocks with only a stray small coefficient aren't worth coding.
        let mut cbp_luma = 0u8;
        for b8 in 0..4 {
            let blocks = [0, 1, 4, 5].map(|k| (b8 % 2) * 2 + (b8 / 2) * 8 + k);
            let energy: i32 = blocks.iter().map(|&b| lv[b].iter().map(|v| v.abs()).sum::<i32>()).sum();
            let ones = blocks.iter().all(|&b| lv[b].iter().all(|v| v.abs() <= 1));
            static NODECIM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let nodecim = *NODECIM.get_or_init(|| std::env::var_os("TIEPHOID_ENC_NODECIM").is_some());
            if energy > 0 && (nodecim || !(ones && energy <= 3)) {
                cbp_luma |= 1 << b8;
            } else {
                for &b in &blocks {
                    lv[b] = [0; 16];
                }
            }
        }
        // The 8x8 transform instead (CABAC streams), when it costs less.
        let mut t8: Option<[[i32; 64]; 4]> = None;
        // (TIEPHOID_NO_8X8: 4x4 only, for comparing.)
        static NO_8X8: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if self.s.cabac && !*NO_8X8.get_or_init(|| std::env::var_os("TIEPHOID_NO_8X8").is_some()) {
            let lambda = 0.85 * 2f64.powf((qp - 12) as f64 / 3.0);
            let src = |x: usize, y: usize| self.cur[0].d[(y0 + y) * self.cur[0].w + x0 + x] as i32;
            let (mut ssd4, mut ssd8, mut bits4, mut bits8) = (0f64, 0f64, 0f64, 0f64);
            let mut l8 = [[0i32; 64]; 4];
            let mut cbp8 = 0u8;
            for b8 in 0..4 {
                let (ox, oy) = ((b8 % 2) * 8, (b8 / 2) * 8);
                let mut res = [0i32; 64];
                for y in 0..8 {
                    for x in 0..8 {
                        res[y * 8 + x] = src(ox + x, oy + y) - lp[(oy + y) * 16 + ox + x] as i32;
                    }
                }
                let mut l = quant8(&res, qp);
                let energy: i32 = l.iter().map(|v| v.abs()).sum();
                if energy == 0 || (l.iter().all(|v| v.abs() <= 1) && energy <= 3) {
                    l = [0; 64];
                } else {
                    cbp8 |= 1 << b8;
                }
                bits8 += level_bits(&ZIGZAG_8X8.map(|i| l[i as usize]));
                let mut d = l;
                let rec8 = if l.iter().any(|v| *v != 0) {
                    dequant8(&mut d, qp);
                    idct8(&mut d);
                    d
                } else {
                    [0; 64]
                };
                for i in 0..64 {
                    ssd8 += ((res[i] - rec8[i]) as f64).powi(2);
                }
                l8[b8] = l;
            }
            for b in 0..16 {
                let (bx, by) = ((b % 4) * 4, (b / 4) * 4);
                bits4 += level_bits(&ZZ4.map(|i| lv[b][i]));
                let mut d = lv[b];
                let rr = if d.iter().any(|v| *v != 0) {
                    dequant4(&mut d, qp, false);
                    idct4(&mut d);
                    d
                } else {
                    [0; 16]
                };
                for yy in 0..4 {
                    for xx in 0..4 {
                        let e = src(bx + xx, by + yy) - lp[(by + yy) * 16 + bx + xx] as i32 - rr[yy * 4 + xx];
                        ssd4 += (e as f64).powi(2);
                    }
                }
            }
            if cbp8 != 0 && ssd8 + lambda * bits8 < ssd4 + lambda * bits4 {
                cbp_luma = cbp8;
                t8 = Some(l8);
            }
        }
        let (cdc, cac, crec) = self.chroma_residual(mbx, mby, qp, false, Some(&cp));
        let cbp_chroma = Self::cbp_chroma(&cdc, &cac);
        let cbp = cbp_luma | (cbp_chroma << 4);
        self.syn[mby * self.mbw + mbx] = if cbp == 0 && mv == skip_mv {
            Syn { kind: SYN_SKIP, ..Default::default() }
        } else {
            Syn { kind: SYN_P16, mvd: (mv.0 - pred.0, mv.1 - pred.1), cbp_l: cbp_luma, cbp_c: cbp_chroma, luma: lv, cdc, cac, t8: t8.is_some(), luma8: t8.unwrap_or([[0; 64]; 4]), ..Default::default() }
        };
        if cbp == 0 && mv == skip_mv {
            *skip_run += 1;
        } else {
            w.ue(*skip_run);
            *skip_run = 0;
            w.ue(0); // mb_type P_L0_16x16
            w.se(mv.0 - pred.0);
            w.se(mv.1 - pred.1);
            w.ue(cbp_code_inter(cbp));
        }
        let mut nz = [0u8; 24];
        // (CABAC streams: the record is written instead; nothing reads this.)
        if cbp != 0 && !self.s.cabac {
            w.se(qp - *last_qp);
            *last_qp = qp;
            for blk in 0..16 {
                let (bx, by) = blk_pos(blk);
                if cbp_luma & (1 << ((by / 2) * 2 + bx / 2)) == 0 {
                    continue;
                }
                let nc = self.nc(&nz, mbx, mby, 0, bx, by);
                let b = &lv[by * 4 + bx];
                let scan: Vec<i32> = ZZ4.iter().map(|&i| b[i]).collect();
                nz[by * 4 + bx] = cavlc_block(w, nc, &scan);
            }
            self.write_chroma(w, mbx, mby, &cdc, &cac, cbp_chroma, &mut nz);
        }
        // Rebuild.
        if let Some(l8) = &t8 {
            for (b8, l) in l8.iter().enumerate() {
                let (ox, oy) = ((b8 % 2) * 8, (b8 / 2) * 8);
                let mut d = *l;
                let res = if d.iter().any(|v| *v != 0) {
                    dequant8(&mut d, qp);
                    idct8(&mut d);
                    d
                } else {
                    [0; 64]
                };
                let r = &mut self.rec[0];
                for y in 0..8 {
                    for x in 0..8 {
                        let p = lp[(oy + y) * 16 + ox + x] as i32 + res[y * 8 + x];
                        r.d[(y0 + oy + y) * r.w + x0 + ox + x] = p.clamp(0, 255) as u8;
                    }
                }
            }
        }
        for b in 0..16 {
            if t8.is_some() {
                break;
            }
            let (bx, by) = ((b % 4) * 4, (b / 4) * 4);
            let mut blk = lv[b];
            let res = if blk.iter().any(|v| *v != 0) {
                dequant4(&mut blk, qp, false);
                idct4(&mut blk);
                blk
            } else {
                [0; 16]
            };
            let r = &mut self.rec[0];
            for yy in 0..4 {
                for xx in 0..4 {
                    let p = lp[(by + yy) * 16 + bx + xx] as i32 + res[yy * 4 + xx];
                    r.d[(y0 + by + yy) * r.w + x0 + bx + xx] = p.clamp(0, 255) as u8;
                }
            }
        }
        // Chroma without coded coefficients is the prediction itself.
        let crec = if cbp_chroma == 0 { cp } else { crec };
        self.put_chroma(mbx, mby, &crec);
        self.info[mby * self.mbw + mbx] = MbInfo { intra: false, modes: None, mv, nz };
        true
    }

    /// The rebuilt picture (what a decoder shows), cropped: Y, U, V.
    pub fn rebuilt(&mut self) -> [Vec<u8>; 3] {
        self.take_ref();
        let (w, h) = (self.s.width, self.s.height);
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let crop = |p: &Plane, pw: usize, ph: usize| -> Vec<u8> { (0..ph).flat_map(|y| p.d[y * p.w..y * p.w + pw].to_vec()).collect() };
        // After `encode`, the rebuilt picture is the reference.
        [crop(&self.refp[0], w, h), crop(&self.refp[1], cw, ch), crop(&self.refp[2], cw, ch)]
    }
}

/// Position (x, y in 4x4 blocks) of luma4x4BlkIdx `i` (6.4.3).
fn blk_pos(i: usize) -> (usize, usize) {
    let (b8, s) = (i / 4, i % 4);
    ((b8 % 2) * 2 + s % 2, (b8 / 2) * 2 + s / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A moving test picture: gradients, a square that moves, some texture.
    fn picture(w: usize, h: usize, t: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut y = vec![0u8; w * h];
        for yy in 0..h {
            for xx in 0..w {
                let mut v = ((xx * 255 / w) as i32 + ((yy * 7 + xx * 3) % 23) as i32) as i32;
                let (sx, sy) = (10 + t * 3, 12 + t * 2);
                if xx >= sx && xx < sx + 24 && yy >= sy && yy < sy + 20 {
                    v = 230 - ((xx + yy) % 9) as i32 * 4;
                }
                y[yy * w + xx] = v.clamp(0, 255) as u8;
            }
        }
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let u: Vec<u8> = (0..cw * ch).map(|i| (100 + (i % cw) * 60 / cw) as u8).collect();
        let v: Vec<u8> = (0..cw * ch).map(|i| (150 - (i / cw) * 50 / ch) as u8).collect();
        (y, u, v)
    }

    fn psnr(a: &[u8], b: &[u8]) -> f64 {
        let mse: f64 = a.iter().zip(b).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum::<f64>() / a.len() as f64;
        if mse == 0.0 {
            99.0
        } else {
            10.0 * (255.0 * 255.0 / mse).log10()
        }
    }

    /// Our decoder reads what the encoder writes, and shows exactly the
    /// encoder's rebuilt pictures; those are close to the source.
    #[test]
    fn our_decoder_shows_what_the_encoder_rebuilt() {
        for (w, h, cabac, bframes) in [(64usize, 48usize, false, false), (70, 38, false, false), (64, 48, true, false), (70, 38, true, false), (160, 96, true, false), (64, 48, true, true), (70, 38, true, true), (160, 96, true, true)] {
            let mut enc = Encoder::new(Settings { width: w, height: h, fps: 30.0, bitrate: 0, qp: 26, gop: 5, cabac, bframes });
            enc.keep_rebuilt(true);
            let mut dec = crate::media::h264::H264Decoder::new(&enc.avcc()).expect("our decoder takes the avcC");
            let mut sizes = vec![0usize; 12];
            let mut seen = 0;
            for k in 0..=12 {
                let coded = if k < 12 {
                    let (y, u, v) = picture(w, h, k);
                    enc.push(&y, &u, &v)
                } else {
                    enc.flush()
                };
                for c in coded {
                let t = c.display as usize;
                seen += 1;
                let (y, _, _) = picture(w, h, t);
                assert_eq!(c.key, t % 5 == 0, "{w}x{h} picture {t}");
                sizes[t] = c.data.len();
                let (f, _) = dec.decode(&c.data).expect("decodes").expect("a picture");
                let rec = c.rebuilt.expect("kept");
                assert_eq!((f.width, f.height), (w, h));
                for (k, plane) in rec.iter().enumerate() {
                    let p = &f.planes[k];
                    // (The decoder's planes keep the padding; the picture's size is cropped.)
                    let (vw, vh) = if k == 0 { (w, h) } else { (w.div_ceil(2), h.div_ceil(2)) };
                    let got: Vec<u8> = (0..vh).flat_map(|yy| (0..vw).map(move |xx| (yy, xx))).map(|(yy, xx)| p.data[yy * p.stride + xx] as u8).collect();
                    if let Some(i) = got.iter().zip(plane.iter()).position(|(a, b)| a != b) {
                        panic!("{w}x{h} picture {t} plane {k}: differs first at ({}, {}): decoder {} encoder {} (sizes {} {})", i % vw, i / vw, got[i], plane[i], got.len(), plane.len());
                    }
                    assert_eq!(got.len(), plane.len());
                }
                let q = psnr(&rec[0], &y);
                assert!(q > 30.0, "{w}x{h} picture {t}: PSNR {q:.1} dB");
                }
            }
            assert_eq!(seen, 12);
            // P / B pictures are much smaller than key pictures.
            assert!(sizes[2] * 2 < sizes[0], "P {} vs I {}", sizes[2], sizes[0]);
        }
    }

    #[test]
    fn bits_and_golomb() {
        let mut w = BitWriter::new();
        w.ue(0);
        w.ue(1);
        w.ue(2);
        w.se(-1);
        w.u(3, 0b101);
        w.trailing();
        // 1 010 011 011 101 1 + padding
        assert_eq!(w.into_bytes(), vec![0b1010_0110, 0b1110_1100]);
        assert_eq!(nal(3, 5, &[0, 0, 1, 0, 0, 0]), vec![0x65, 0, 0, 3, 1, 0, 0, 3, 0]);
    }
}
