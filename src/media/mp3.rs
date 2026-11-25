//! MPEG-1 / MPEG-2 / MPEG-2.5 Layer III audio decoder (ISO/IEC 11172-3 and
//! 13818-3), written from the standards. Huffman tables are in `mp3_tables`.
//! The synthesis window is a Kaiser-designed pseudo-QMF prototype computed at
//! start-up (512 taps, cut-off tuned so neighbouring bands sum flat), so the
//! output matches other decoders closely but not bit for bit.

use super::bits::BitReader;
use super::mp3_tables as t;
use super::{err, Result};
use std::f64::consts::PI;
use std::sync::OnceLock;

const BITRATE_V1: [u32; 15] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
const BITRATE_V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

const SFB_LONG: [[u16; 23]; 9] = [
    [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342, 418, 576],
    [0, 4, 8, 12, 16, 20, 24, 30, 36, 42, 50, 60, 72, 88, 106, 128, 156, 190, 230, 276, 330, 384, 576],
    [0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 54, 66, 82, 102, 126, 156, 194, 240, 296, 364, 448, 550, 576],
    [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
    [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 114, 136, 162, 194, 232, 278, 332, 394, 464, 540, 576],
    [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
    [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
    [0, 6, 12, 18, 24, 30, 36, 44, 54, 66, 80, 96, 116, 140, 168, 200, 238, 284, 336, 396, 464, 522, 576],
    [0, 12, 24, 36, 48, 60, 72, 88, 108, 132, 160, 192, 232, 280, 336, 400, 476, 566, 568, 570, 572, 574, 576],
];
const SFB_SHORT: [[u16; 14]; 9] = [
    [0, 4, 8, 12, 16, 22, 30, 40, 52, 66, 84, 106, 136, 192],
    [0, 4, 8, 12, 16, 22, 28, 38, 50, 64, 80, 100, 126, 192],
    [0, 4, 8, 12, 16, 22, 30, 42, 58, 78, 104, 138, 180, 192],
    [0, 4, 8, 12, 18, 24, 32, 42, 56, 74, 100, 132, 174, 192],
    [0, 4, 8, 12, 18, 26, 36, 48, 62, 80, 104, 136, 180, 192],
    [0, 4, 8, 12, 18, 26, 36, 48, 62, 80, 104, 134, 174, 192],
    [0, 4, 8, 12, 18, 24, 32, 42, 56, 74, 100, 132, 174, 192],
    [0, 4, 8, 12, 18, 24, 32, 42, 56, 74, 100, 132, 174, 192],
    [0, 8, 16, 24, 36, 52, 72, 96, 124, 160, 162, 164, 166, 192],
];
const PRETAB: [u8; 22] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0];
const SLEN: [[u8; 16]; 2] = [[0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4], [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3]];
/// MPEG-2 scalefactor counts [table][long / short / mixed][part].
const NR_SFB: [[[u8; 4]; 3]; 6] = [
    [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
    [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
    [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
    [[7, 7, 7, 0], [12, 12, 12, 0], [6, 15, 12, 0]],
    [[6, 6, 6, 3], [12, 9, 9, 6], [6, 12, 9, 6]],
    [[8, 8, 5, 0], [15, 12, 9, 0], [6, 18, 9, 0]],
];

#[derive(Clone, Copy)]
struct Header {
    mpeg1: bool,
    sr_index: usize, // into the SFB tables
    rate: u32,
    crc: bool,
    mode: u8,
    mode_ext: u8,
    len: usize,
}

fn header(d: &[u8]) -> Option<Header> {
    if d.len() < 4 || d[0] != 0xFF || d[1] & 0xE0 != 0xE0 || (d[1] >> 1) & 3 != 1 {
        return None;
    }
    let ver = (d[1] >> 3) & 3;
    if ver == 1 {
        return None;
    }
    let bri = (d[2] >> 4) as usize;
    let sri = ((d[2] >> 2) & 3) as usize;
    if bri == 0 || bri == 15 || sri == 3 {
        return None;
    }
    let mpeg1 = ver == 3;
    let base = [44100, 48000, 32000][sri];
    let (rate, sr_index) = match ver {
        3 => (base, sri),
        2 => (base / 2, 3 + sri),
        _ => (base / 4, 6 + sri),
    };
    let pad = ((d[2] >> 1) & 1) as usize;
    let br = if mpeg1 { BITRATE_V1[bri] } else { BITRATE_V2[bri] } as usize * 1000;
    let len = if mpeg1 { 144 * br / rate as usize } else { 72 * br / rate as usize } + pad;
    Some(Header { mpeg1, sr_index, rate, crc: d[1] & 1 == 0, mode: d[3] >> 6, mode_ext: (d[3] >> 4) & 3, len })
}

#[derive(Clone, Copy, Default)]
struct Granule {
    part23: usize,
    big_values: usize,
    global_gain: i32,
    sf_compress: u32,
    block_type: u8,
    mixed: bool,
    table: [u8; 3],
    subblock_gain: [i32; 3],
    region0: usize,
    region1: usize,
    preflag: bool,
    sf_scale: bool,
    count1_table: bool,
}

/// Huffman trees: node = [child0, child1]; >= 0 is a node, < 0 is -(value + 1).
struct Tree {
    nodes: Vec<[i32; 2]>,
}

impl Tree {
    fn build(codes: &[(u16, u8)]) -> Tree {
        let mut nodes = vec![[0i32; 2]];
        for (v, &(code, len)) in codes.iter().enumerate() {
            let mut n = 0usize;
            for b in (0..len).rev() {
                let bit = ((code as u32 >> b) & 1) as usize;
                if b == 0 {
                    nodes[n][bit] = -(v as i32 + 1);
                } else {
                    if nodes[n][bit] <= 0 {
                        nodes.push([0, 0]);
                        nodes[n][bit] = nodes.len() as i32 - 1;
                    }
                    n = nodes[n][bit] as usize;
                }
            }
        }
        Tree { nodes }
    }

    #[inline]
    fn decode(&self, br: &mut BitReader) -> usize {
        let mut n = 0usize;
        loop {
            let c = self.nodes[n][br.bit() as usize];
            if c < 0 {
                return (-c - 1) as usize;
            }
            if c == 0 {
                return 0; // invalid code (corrupt data)
            }
            n = c as usize;
        }
    }
}

struct Tables {
    trees: Vec<Option<(Tree, usize)>>, // by table number 0..=24 (16 / 24 shared): (tree, y size)
    qa: Tree,
    pow43: Vec<f32>,
    window: [f32; 512],
    /// cos(j (2k + 1) pi / 64) for j < 32, k < 16: the folded DCT behind the matrix.
    dct: Vec<[f32; 16]>,
    imdct36: Vec<[f32; 18]>,
    imdct12: Vec<[f32; 6]>,
    win: [[f32; 36]; 4],
    cs: [f32; 8],
    ca: [f32; 8],
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut trees: Vec<Option<(Tree, usize)>> = (0..25).map(|_| None).collect();
        let list: [(usize, &[(u16, u8)], usize); 15] = [
            (1, &t::H1, 2), (2, &t::H2, 3), (3, &t::H3, 3), (5, &t::H5, 4), (6, &t::H6, 4), (7, &t::H7, 6), (8, &t::H8, 6),
            (9, &t::H9, 6), (10, &t::H10, 8), (11, &t::H11, 8), (12, &t::H12, 8), (13, &t::H13, 16), (15, &t::H15, 16),
            (16, &t::H16, 16), (24, &t::H24, 16),
        ];
        for (n, codes, ys) in list {
            trees[n] = Some((Tree::build(codes), ys));
        }
        let pow43 = (0..8207).map(|i| (i as f64).powf(4.0 / 3.0) as f32).collect();
        let dct = (0..32).map(|j| std::array::from_fn(|k| (j as f64 * (2 * k + 1) as f64 * PI / 64.0).cos() as f32)).collect();
        let imdct36 = (0..36).map(|i| std::array::from_fn(|k| (PI / 72.0 * (2 * i + 1 + 18) as f64 * (2 * k + 1) as f64).cos() as f32)).collect();
        let imdct12 = (0..12).map(|i| std::array::from_fn(|k| (PI / 24.0 * (2 * i + 1 + 6) as f64 * (2 * k + 1) as f64).cos() as f32)).collect();
        let mut win = [[0f32; 36]; 4];
        for i in 0..36 {
            let s36 = (PI / 36.0 * (i as f64 + 0.5)).sin() as f32;
            win[0][i] = s36;
            win[1][i] = match i {
                0..=17 => s36,
                18..=23 => 1.0,
                24..=29 => (PI / 12.0 * (i as f64 - 18.0 + 0.5)).sin() as f32,
                _ => 0.0,
            };
            win[3][i] = match i {
                0..=5 => 0.0,
                6..=11 => (PI / 12.0 * (i as f64 - 6.0 + 0.5)).sin() as f32,
                12..=17 => 1.0,
                _ => s36,
            };
            if i < 12 {
                win[2][i] = (PI / 12.0 * (i as f64 + 0.5)).sin() as f32;
            }
        }
        let ci = [-0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037f64];
        let cs = std::array::from_fn(|i| (1.0 / (1.0 + ci[i] * ci[i]).sqrt()) as f32);
        let ca = std::array::from_fn(|i| (ci[i] / (1.0 + ci[i] * ci[i]).sqrt()) as f32);
        Tables { trees, qa: Tree::build(&t::QA), pow43, window: synth_window(), dct, imdct36, imdct12, win, cs, ca }
    })
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    for k in 1..60 {
        term *= (x / 2.0) * (x / 2.0) / (k * k) as f64;
        sum += term;
    }
    sum
}

/// The synthesis window: a 512-tap low-pass prototype (Kaiser window, beta 9)
/// whose cut-off is chosen so |H(pi/64)|^2 = |H(0)|^2 / 2, the pseudo-QMF
/// condition for 32 bands; then folded as the standard's window D[] expects.
fn synth_window() -> [f32; 512] {
    let beta = 9.0;
    let proto = |wc: f64| -> Vec<f64> {
        (0..512)
            .map(|n| {
                let m = n as f64 - 256.0;
                if n == 0 {
                    return 0.0;
                }
                let sinc = if m == 0.0 { wc / PI } else { (wc * m).sin() / (PI * m) };
                let r = m / 256.0;
                sinc * bessel_i0(beta * (1.0 - r * r).max(0.0).sqrt()) / bessel_i0(beta)
            })
            .collect()
    };
    let gain = |h: &[f64], w: f64| -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, v) in h.iter().enumerate() {
            re += v * (w * n as f64).cos();
            im -= v * (w * n as f64).sin();
        }
        re * re + im * im
    };
    let (mut lo, mut hi) = (PI / 128.0, PI / 32.0);
    for _ in 0..60 {
        let mid = (lo + hi) / 2.0;
        let h = proto(mid);
        if gain(&h, PI / 64.0) / gain(&h, 0.0) < 0.5 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let h = proto((lo + hi) / 2.0);
    // Scale for unity overall gain (the standard's D[256] is about 1.145).
    let s = 64.0 / h.iter().sum::<f64>();
    // Every odd block of 64 is negated, matching the folding of V[] into U[].
    std::array::from_fn(|n| (h[n] * s * if (n / 64) % 2 == 1 { -1.0 } else { 1.0 }) as f32)
}

/// True if the data starts (after any ID3 tag) with two consecutive Layer III frames.
pub fn looks_like_mp3(d: &[u8]) -> bool {
    let mut p = 0;
    if d.len() > 10 && &d[0..3] == b"ID3" {
        let size = ((d[6] as usize & 0x7F) << 21) | ((d[7] as usize & 0x7F) << 14) | ((d[8] as usize & 0x7F) << 7) | (d[9] as usize & 0x7F);
        p = 10 + size + if d[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let Some(h) = d.get(p..).and_then(header) else { return false };
    d.get(p + h.len..).and_then(header).is_some()
}

/// (duration, rate, channels) from the start of the audio data (after ID3):
/// the frame count from a Xing / Info header, else the size and bit rate.
pub fn probe(d: &[u8], audio_bytes: u64) -> Option<(f64, u32, u16)> {
    let p = (0..d.len().saturating_sub(4)).find(|&p| header(&d[p..]).map(|h| header(d.get(p + h.len..).unwrap_or(&[])).is_some()).unwrap_or(false))?;
    let h = header(&d[p..])?;
    let ch: u16 = if h.mode == 3 { 1 } else { 2 };
    let spf = if h.mpeg1 { 1152 } else { 576 };
    let side = match (h.mpeg1, ch) {
        (true, 1) => 17,
        (true, _) => 32,
        (false, 1) => 9,
        (false, _) => 17,
    };
    let x = p + 4 + if h.crc { 2 } else { 0 } + side;
    if let Some(tag) = d.get(x..x + 12) {
        if (&tag[0..4] == b"Xing" || &tag[0..4] == b"Info") && tag[7] & 1 != 0 {
            let frames = u32::from_be_bytes(tag[8..12].try_into().ok()?) as f64;
            return Some((frames * spf as f64 / h.rate as f64, h.rate, ch));
        }
    }
    let bytes_per_sec = h.len as f64 * h.rate as f64 / spf as f64;
    Some((audio_bytes.saturating_sub(p as u64) as f64 / bytes_per_sec, h.rate, ch))
}

struct Channel {
    overlap: [[f32; 18]; 32],
    v: [f32; 1024],
    voff: usize,
}

/// Decode a whole MP3 file: (sample rate, channels, interleaved samples in -1..1).
/// Gapless trimming from a LAME Info / Xing header is applied as ffmpeg does.
pub fn decode(d: &[u8]) -> Result<(u32, u16, Vec<f32>)> {
    let tb = tables();
    let mut p = 0;
    if d.len() > 10 && &d[0..3] == b"ID3" {
        let size = ((d[6] as usize & 0x7F) << 21) | ((d[7] as usize & 0x7F) << 14) | ((d[8] as usize & 0x7F) << 7) | (d[9] as usize & 0x7F);
        p = 10 + size + if d[5] & 0x10 != 0 { 10 } else { 0 };
    }
    let mut out: Vec<f32> = Vec::new();
    let mut chans: Vec<Channel> = (0..2).map(|_| Channel { overlap: [[0.0; 18]; 32], v: [0.0; 1024], voff: 0 }).collect();
    let mut reservoir: Vec<u8> = Vec::with_capacity(8192);
    let (mut rate, mut nch) = (0u32, 0usize);
    let mut gapless: Option<(usize, usize)> = None;
    let mut first = true;
    while p + 4 <= d.len() {
        let Some(h) = header(&d[p..]) else {
            p += 1;
            continue;
        };
        if p + h.len > d.len() {
            break;
        }
        // Require the next frame to line up too (avoids false syncs), except at the end.
        if p + h.len + 4 <= d.len() && header(&d[p + h.len..]).is_none() && first {
            p += 1;
            continue;
        }
        let ch = if h.mode == 3 { 1 } else { 2 };
        if rate == 0 {
            rate = h.rate;
            nch = ch;
        }
        let frame = &d[p..p + h.len];
        p += h.len;
        if h.rate != rate || ch != nch {
            continue; // stream changes are not supported: skip such frames
        }
        let side_len = match (h.mpeg1, ch) {
            (true, 1) => 17,
            (true, _) => 32,
            (false, 1) => 9,
            (false, _) => 17,
        };
        let si_start = 4 + if h.crc { 2 } else { 0 };
        if frame.len() < si_start + side_len {
            continue;
        }
        if first {
            first = false;
            let tag = &frame[si_start + side_len..(si_start + side_len + 4).min(frame.len())];
            if tag == b"Xing" || tag == b"Info" {
                gapless = lame_gapless(frame, si_start + side_len);
                continue;
            }
        }
        let mut br = BitReader::new(&frame[si_start..si_start + side_len]);
        let ngr = if h.mpeg1 { 2 } else { 1 };
        let main_begin = br.f(if h.mpeg1 { 9 } else { 8 }) as usize;
        br.skip(if h.mpeg1 { if ch == 1 { 5 } else { 3 } } else if ch == 1 { 1 } else { 2 });
        let mut scfsi = [[false; 4]; 2];
        if h.mpeg1 {
            for c in scfsi.iter_mut().take(ch) {
                for b in c.iter_mut() {
                    *b = br.flag();
                }
            }
        }
        let mut gr = [[Granule::default(); 2]; 2];
        for g in gr.iter_mut().take(ngr) {
            for c in g.iter_mut().take(ch) {
                c.part23 = br.f(12) as usize;
                c.big_values = (br.f(9) as usize).min(288);
                c.global_gain = br.f(8) as i32;
                c.sf_compress = br.f(if h.mpeg1 { 4 } else { 9 });
                if br.flag() {
                    c.block_type = br.f(2) as u8;
                    c.mixed = br.flag();
                    c.table[0] = br.f(5) as u8;
                    c.table[1] = br.f(5) as u8;
                    for s in c.subblock_gain.iter_mut() {
                        *s = br.f(3) as i32;
                    }
                    c.region0 = if c.block_type == 2 && !c.mixed { 8 } else { 7 };
                    c.region1 = 36;
                } else {
                    for k in 0..3 {
                        c.table[k] = br.f(5) as u8;
                    }
                    c.region0 = br.f(4) as usize;
                    c.region1 = br.f(3) as usize;
                }
                if h.mpeg1 {
                    c.preflag = br.flag();
                }
                c.sf_scale = br.flag();
                c.count1_table = br.flag();
            }
        }
        let main = &frame[si_start + side_len..];
        if main_begin > reservoir.len() {
            reservoir.extend_from_slice(main);
            // Missing reservoir (stream start / damage): output silence for the frame.
            out.extend(std::iter::repeat_n(0.0, 576 * ngr * ch));
            continue;
        }
        let start = reservoir.len() - main_begin;
        reservoir.extend_from_slice(main);
        let data = reservoir[start..].to_vec();
        if reservoir.len() > 4096 {
            reservoir.drain(..reservoir.len() - 4096);
        }
        let mut br = BitReader::new(&data);
        let mut sf_prev = [[0u8; 22]; 2];
        for g in 0..ngr {
            let mut xr = [[0f32; 576]; 2];
            let mut nonzero = [0usize; 2];
            let mut sfl = [[0u8; 22]; 2];
            let mut sfs = [[[0u8; 3]; 13]; 2];
            for c in 0..ch {
                let gi = gr[g][c];
                let part_start = br.bit_pos();
                if h.mpeg1 {
                    read_sf_v1(&mut br, &gi, &scfsi[c], g, &mut sf_prev[c], &mut sfl[c], &mut sfs[c]);
                } else {
                    let is_right = c == 1 && h.mode == 1 && h.mode_ext & 1 != 0;
                    read_sf_v2(&mut br, &gi, is_right, &mut sfl[c], &mut sfs[c]);
                }
                let preflag = if h.mpeg1 { gi.preflag } else { gi.sf_compress >= 500 && !(c == 1 && h.mode == 1 && h.mode_ext & 1 != 0) };
                let mut is = [0i32; 576];
                nonzero[c] = huffman(&mut br, &gi, h.sr_index, part_start + gi.part23, &mut is, tb);
                let target = part_start + gi.part23;
                let cur = br.bit_pos();
                if cur < target {
                    br.skip(target - cur);
                } else if cur > target {
                    br = BitReader::new(&data);
                    br.skip(target);
                }
                requantize(&gi, preflag, h.sr_index, &is, nonzero[c], &sfl[c], &sfs[c], &mut xr[c], tb);
            }
            if ch == 2 && h.mode == 1 {
                stereo(&h, &gr[g], &mut xr, &mut nonzero, &sfl[1], &sfs[1]);
            }
            let mut pcm = [[0f32; 576]; 2];
            for c in 0..ch {
                let gi = gr[g][c];
                hybrid(&gi, h.sr_index, &mut xr[c], &mut chans[c], tb);
                synthesis(&xr[c], &mut chans[c], &mut pcm[c], tb);
            }
            for i in 0..576 {
                for c in pcm.iter().take(ch) {
                    out.push(c[i]);
                }
            }
        }
    }
    if rate == 0 {
        return err("no MPEG audio frames found");
    }
    if let Some((skip, pad)) = gapless {
        let skip = skip + 529;
        let pad = pad.saturating_sub(529);
        let end = (out.len() / nch).saturating_sub(pad) * nch;
        out.truncate(end);
        out.drain(..(skip * nch).min(out.len()));
    }
    Ok((rate, nch as u16, out))
}

/// LAME extension in the Xing / Info frame: (encoder delay, padding).
fn lame_gapless(frame: &[u8], at: usize) -> Option<(usize, usize)> {
    let flags = u32::from_be_bytes(frame.get(at + 4..at + 8)?.try_into().ok()?);
    let mut q = at + 8;
    for bit in [1, 2, 4] {
        if flags & bit != 0 {
            q += if bit == 4 { 100 } else { 4 };
        }
    }
    if flags & 8 != 0 {
        q += 4;
    }
    let l = frame.get(q..q + 24)?;
    if &l[0..4] != b"LAME" && &l[0..4] != b"Lavc" && &l[0..4] != b"Lavf" {
        return None;
    }
    let b = &l[21..24];
    Some((((b[0] as usize) << 4) | (b[1] as usize >> 4), ((b[1] as usize & 15) << 8) | b[2] as usize))
}

fn read_sf_v1(br: &mut BitReader, gi: &Granule, scfsi: &[bool; 4], g: usize, prev: &mut [u8; 22], sfl: &mut [u8; 22], sfs: &mut [[u8; 3]; 13]) {
    let (s1, s2) = (SLEN[0][gi.sf_compress as usize] as u32, SLEN[1][gi.sf_compress as usize] as u32);
    if gi.block_type == 2 {
        let mut sfb0 = 0;
        if gi.mixed {
            for v in sfl.iter_mut().take(8) {
                *v = br.f(s1) as u8;
            }
            sfb0 = 3;
        }
        for (sfb, w) in sfs.iter_mut().enumerate().take(12).skip(sfb0) {
            let n = if sfb < 6 { s1 } else { s2 };
            for v in w.iter_mut() {
                *v = br.f(n) as u8;
            }
        }
    } else {
        let groups = [(0, 6), (6, 11), (11, 16), (16, 21)];
        for (k, &(a, b)) in groups.iter().enumerate() {
            let n = if k < 2 { s1 } else { s2 };
            for sfb in a..b {
                sfl[sfb] = if g == 1 && scfsi[k] { prev[sfb] } else { br.f(n) as u8 };
            }
        }
        *prev = *sfl;
    }
}

fn read_sf_v2(br: &mut BitReader, gi: &Granule, is_right: bool, sfl: &mut [u8; 22], sfs: &mut [[u8; 3]; 13]) {
    let sfc = gi.sf_compress;
    let (slen, tab) = if !is_right {
        if sfc < 400 {
            ([(sfc >> 4) / 5, (sfc >> 4) % 5, (sfc & 15) >> 2, sfc & 3], 0)
        } else if sfc < 500 {
            let s = sfc - 400;
            ([(s >> 2) / 5, (s >> 2) % 5, s & 3, 0], 1)
        } else {
            let s = sfc - 500;
            ([s / 3, s % 3, 0, 0], 2)
        }
    } else {
        let s = sfc >> 1;
        if s < 180 {
            ([s / 36, (s % 36) / 6, s % 6, 0], 3)
        } else if s < 244 {
            let s = s - 180;
            ([(s & 63) >> 4, (s & 15) >> 2, s & 3, 0], 4)
        } else {
            let s = s - 244;
            ([s / 3, s % 3, 0, 0], 5)
        }
    };
    let kind = if gi.block_type == 2 { if gi.mixed { 2 } else { 1 } } else { 0 };
    let mut vals = Vec::with_capacity(40);
    for part in 0..4 {
        for _ in 0..NR_SFB[tab][kind][part] {
            vals.push(br.f(slen[part]) as u8);
        }
    }
    let mut it = vals.into_iter();
    match kind {
        0 => {
            for v in sfl.iter_mut().take(21) {
                *v = it.next().unwrap_or(0);
            }
        }
        1 => {
            for w in sfs.iter_mut().take(12) {
                for v in w.iter_mut() {
                    *v = it.next().unwrap_or(0);
                }
            }
        }
        _ => {
            for v in sfl.iter_mut().take(6) {
                *v = it.next().unwrap_or(0);
            }
            for w in sfs.iter_mut().take(12).skip(3) {
                for v in w.iter_mut() {
                    *v = it.next().unwrap_or(0);
                }
            }
        }
    }
}

/// Huffman-decode the spectrum into `is`; returns the count of decoded values.
fn huffman(br: &mut BitReader, gi: &Granule, sri: usize, end: usize, is: &mut [i32; 576], tb: &Tables) -> usize {
    let bv = gi.big_values * 2;
    let (r1, r2) = if gi.block_type == 2 {
        (36.min(bv), bv)
    } else {
        let l = &SFB_LONG[sri];
        let a = l[(gi.region0 + 1).min(22)] as usize;
        let b = l[(gi.region0 + gi.region1 + 2).min(22)] as usize;
        (a.min(bv), b.min(bv))
    };
    let mut i = 0;
    while i < bv {
        let tn = gi.table[if i < r1 { 0 } else if i < r2 { 1 } else { 2 }] as usize;
        let (tree_n, linbits) = match tn {
            16..=23 => (16, [1, 2, 3, 4, 6, 8, 10, 13][tn - 16]),
            24..=31 => (24, [4, 5, 6, 7, 8, 9, 11, 13][tn - 24]),
            n => (n, 0),
        };
        let Some((tree, ys)) = tb.trees.get(tree_n).and_then(|t| t.as_ref()) else {
            is[i] = 0;
            is[i + 1] = 0;
            i += 2;
            continue;
        };
        let v = tree.decode(br);
        let (mut x, mut y) = ((v / ys) as i32, (v % ys) as i32);
        if linbits > 0 && x == 15 {
            x += br.f(linbits) as i32;
        }
        if x != 0 && br.flag() {
            x = -x;
        }
        if linbits > 0 && y == 15 {
            y += br.f(linbits) as i32;
        }
        if y != 0 && br.flag() {
            y = -y;
        }
        is[i] = x;
        is[i + 1] = y;
        i += 2;
    }
    while i + 4 <= 576 && br.bit_pos() < end {
        let v = if gi.count1_table { 15 - br.f(4) as usize } else { tb.qa.decode(br) };
        let mut q = [((v >> 3) & 1) as i32, ((v >> 2) & 1) as i32, ((v >> 1) & 1) as i32, (v & 1) as i32];
        for x in q.iter_mut() {
            if *x != 0 && br.flag() {
                *x = -*x;
            }
        }
        if br.bit_pos() > end {
            break; // the last quadruple ran past the end: drop it
        }
        is[i..i + 4].copy_from_slice(&q);
        i += 4;
    }
    i
}

fn requantize(gi: &Granule, preflag: bool, sri: usize, is: &[i32; 576], n: usize, sfl: &[u8; 22], sfs: &[[u8; 3]; 13], xr: &mut [f32; 576], tb: &Tables) {
    let mult = if gi.sf_scale { 1.0 } else { 0.5 };
    let base = gi.global_gain - 210;
    let q = |v: i32, e: f32| -> f32 {
        let a = tb.pow43[(v.unsigned_abs() as usize).min(8206)] * e;
        if v < 0 { -a } else { a }
    };
    let long_end = if gi.block_type != 2 { 576 } else if gi.mixed { SFB_LONG[sri][if sri < 3 { 8 } else { 6 }] as usize } else { 0 };
    let l = &SFB_LONG[sri];
    for sfb in 0..22 {
        let (a, b) = (l[sfb] as usize, (l[sfb + 1] as usize).min(n).min(long_end));
        if a >= b {
            break;
        }
        let sf = if sfb < 21 { sfl[sfb] as f32 + if preflag { PRETAB[sfb] as f32 } else { 0.0 } } else { 0.0 };
        let e = 2f32.powf(0.25 * base as f32 - mult * sf);
        for i in a..b {
            xr[i] = q(is[i], e);
        }
    }
    if long_end < 576 {
        let s = &SFB_SHORT[sri];
        let mut sfb = if gi.mixed { 3 } else { 0 };
        while sfb < 13 {
            let w = (s[sfb + 1] - s[sfb]) as usize;
            for win in 0..3 {
                let a = s[sfb] as usize * 3 + win * w;
                if a >= n {
                    continue;
                }
                let sf = if sfb < 12 { sfs[sfb][win] as f32 } else { 0.0 };
                let e = 2f32.powf(0.25 * (base - 8 * gi.subblock_gain[win]) as f32 - mult * sf);
                for k in a..(a + w).min(n) {
                    xr[k] = q(is[k], e);
                }
            }
            sfb += 1;
        }
    }
}

fn stereo(h: &Header, gr: &[Granule; 2], xr: &mut [[f32; 576]; 2], nonzero: &mut [usize; 2], sfl_r: &[u8; 22], sfs_r: &[[u8; 3]; 13]) {
    let ms = h.mode_ext & 2 != 0;
    let intensity = h.mode_ext & 1 != 0 && h.mpeg1;
    let r2 = std::f32::consts::FRAC_1_SQRT_2;
    let mut is_from = 576; // first sample handled by intensity stereo
    let mut is_ratio = [None::<f32>; 576];
    if intensity {
        let gi = &gr[1];
        let nz = nonzero[1];
        if gi.block_type == 2 {
            let s = &SFB_SHORT[h.sr_index];
            for win in 0..3 {
                // Highest short band of this window with non-zero right values.
                let mut last = 0;
                for sfb in 0..13 {
                    let w = (s[sfb + 1] - s[sfb]) as usize;
                    let a = s[sfb] as usize * 3 + win * w;
                    if (a..a + w).any(|k| k < 576 && xr[1][k] != 0.0) {
                        last = sfb + 1;
                    }
                }
                for sfb in last.max(if gi.mixed { 3 } else { 0 })..13 {
                    let w = (s[sfb + 1] - s[sfb]) as usize;
                    let a = s[sfb] as usize * 3 + win * w;
                    let pos = if sfb < 12 { sfs_r[sfb][win] } else if sfb >= 1 { sfs_r[11][win] } else { 7 };
                    if pos < 7 {
                        for r in is_ratio.iter_mut().skip(a).take(w) {
                            *r = Some((pos as f32 * std::f32::consts::PI / 12.0).tan());
                        }
                    }
                }
            }
            is_from = 0;
        } else {
            let l = &SFB_LONG[h.sr_index];
            let mut sfb = 0;
            while sfb < 22 && (l[sfb + 1] as usize) <= nz {
                sfb += 1;
            }
            if nz > 0 && sfb < 22 && (l[sfb] as usize) < nz {
                sfb += 1;
            }
            is_from = l[sfb.min(22)] as usize;
            for b in sfb..22 {
                let pos = if b < 21 { sfl_r[b] } else { sfl_r[20] };
                if pos < 7 {
                    for r in is_ratio.iter_mut().take(l[b + 1] as usize).skip(l[b] as usize) {
                        *r = Some((pos as f32 * std::f32::consts::PI / 12.0).tan());
                    }
                }
            }
        }
    }
    let n = nonzero[0].max(nonzero[1]).max(if intensity { nonzero[0] } else { 0 });
    for i in 0..576 {
        if let Some(ratio) = is_ratio[i].filter(|_| intensity && i >= is_from) {
            let l = xr[0][i];
            xr[0][i] = l * ratio / (1.0 + ratio);
            xr[1][i] = l / (1.0 + ratio);
        } else if ms && i < n {
            let (m, s) = (xr[0][i], xr[1][i]);
            xr[0][i] = (m + s) * r2;
            xr[1][i] = (m - s) * r2;
        }
    }
    let m = if intensity { nonzero[0] } else { n };
    nonzero[0] = m.max(nonzero[0]);
    nonzero[1] = m.max(n);
}

/// Reorder (short blocks), alias reduction, IMDCT, overlap-add, frequency inversion.
fn hybrid(gi: &Granule, sri: usize, xr: &mut [f32; 576], ch: &mut Channel, tb: &Tables) {
    let short = gi.block_type == 2;
    if short {
        let s = &SFB_SHORT[sri];
        let mut tmp = *xr;
        let sfb0 = if gi.mixed { 3 } else { 0 };
        for sfb in sfb0..13 {
            let w = (s[sfb + 1] - s[sfb]) as usize;
            let a = s[sfb] as usize * 3;
            for win in 0..3 {
                for f in 0..w {
                    tmp[a + f * 3 + win] = xr[a + win * w + f];
                }
            }
        }
        *xr = tmp;
    }
    // Alias reduction between long-block sub-bands.
    let sb_lim = if short { if gi.mixed { 2 } else { 0 } } else { 32 };
    for sb in 1..sb_lim {
        for i in 0..8 {
            let (a, b) = (xr[18 * sb - 1 - i], xr[18 * sb + i]);
            xr[18 * sb - 1 - i] = a * tb.cs[i] - b * tb.ca[i];
            xr[18 * sb + i] = b * tb.cs[i] + a * tb.ca[i];
        }
    }
    for sb in 0..32 {
        let x = &xr[18 * sb..18 * sb + 18];
        let mut y = [0f32; 36];
        let long_here = !short || (gi.mixed && sb < 2);
        if long_here {
            let bt = if short { 0 } else { gi.block_type as usize };
            if x.iter().any(|v| *v != 0.0) {
                for (i, yv) in y.iter_mut().enumerate() {
                    let row = &tb.imdct36[i];
                    let mut sum = 0.0;
                    for k in 0..18 {
                        sum += x[k] * row[k];
                    }
                    *yv = sum * tb.win[bt][i];
                }
            }
        } else if x.iter().any(|v| *v != 0.0) {
            for w in 0..3 {
                for i in 0..12 {
                    let row = &tb.imdct12[i];
                    let mut sum = 0.0;
                    for k in 0..6 {
                        sum += x[3 * k + w] * row[k];
                    }
                    y[6 + 6 * w + i] += sum * tb.win[2][i];
                }
            }
        }
        let ov = &mut ch.overlap[sb];
        let out = &mut xr[18 * sb..18 * sb + 18];
        for i in 0..18 {
            out[i] = y[i] + ov[i];
            ov[i] = y[18 + i];
        }
        if sb % 2 == 1 {
            for i in (1..18).step_by(2) {
                out[i] = -out[i];
            }
        }
    }
}

/// V[i] = sum_k cos((16 + i)(2k + 1) pi / 64) s[k] for i < 64, from one
/// 32-point DCT X[j] = sum_k cos(j (2k + 1) pi / 64) s[k] (the 64 rows are
/// X[16..32], 0, -X[31..16], -X[15..0], -X[1..16] by the cosine's symmetries),
/// itself folded in half (k and 31 - k share a cosine up to sign):
/// 512 multiply-adds instead of 2048.
fn matrixing(s: &[f32; 32], v: &mut [f32], tb: &Tables) {
    let sum: [f32; 16] = std::array::from_fn(|k| s[k] + s[31 - k]);
    let dif: [f32; 16] = std::array::from_fn(|k| s[k] - s[31 - k]);
    let mut x = [0f32; 32];
    for (j, xj) in x.iter_mut().enumerate() {
        let row = &tb.dct[j];
        let src = if j % 2 == 0 { &sum } else { &dif };
        let mut acc = 0.0;
        for k in 0..16 {
            acc += row[k] * src[k];
        }
        *xj = acc;
    }
    v[..16].copy_from_slice(&x[16..32]);
    v[16] = 0.0;
    for i in 17..49 {
        v[i] = -x[48 - i];
    }
    for i in 49..64 {
        v[i] = -x[i - 48];
    }
}

/// Polyphase synthesis: 18 time slots of 32 sub-band samples -> 576 samples.
fn synthesis(xr: &[f32; 576], ch: &mut Channel, out: &mut [f32; 576], tb: &Tables) {
    for ts in 0..18 {
        ch.voff = (ch.voff + 1024 - 64) & 1023;
        let s: [f32; 32] = std::array::from_fn(|k| xr[18 * k + ts]);
        matrixing(&s, &mut ch.v[ch.voff..ch.voff + 64], tb);
        for j in 0..32 {
            let mut sum = 0.0;
            for i in 0..8 {
                sum += ch.v[(ch.voff + i * 128 + j) & 1023] * tb.window[i * 64 + j];
                sum += ch.v[(ch.voff + i * 128 + 96 + j) & 1023] * tb.window[i * 64 + 32 + j];
            }
            out[ts * 32 + j] = sum;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TIEPHOID_MP3_BENCH=<file.mp3>: decode speed (profiling).
    #[test]
    fn bench_decode() {
        let Ok(f) = std::env::var("TIEPHOID_MP3_BENCH") else { return };
        let d = std::fs::read(f).unwrap();
        let t0 = std::time::Instant::now();
        let (rate, ch, pcm) = decode(&d).unwrap();
        let secs = pcm.len() as f64 / ch as f64 / rate as f64;
        eprintln!("mp3: {secs:.0} s of audio in {:.0} ms ({:.0}x real time)", t0.elapsed().as_secs_f64() * 1e3, secs / t0.elapsed().as_secs_f64());
    }

    #[test]
    fn fast_matrixing_matches_the_matrix() {
        let tb = tables();
        let mut seed = 1u32;
        for _ in 0..50 {
            let s: [f32; 32] = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0
            });
            let mut v = [0f32; 64];
            matrixing(&s, &mut v, tb);
            for i in 0..64 {
                // The plain 64 x 32 matrixing of the standard.
                let want: f32 = (0..32).map(|k| ((16 + i) as f64 * (2 * k + 1) as f64 * std::f64::consts::PI / 64.0).cos() as f32 * s[k]).sum();
                assert!((v[i] - want).abs() < 1e-4, "row {i}: {} vs {want}", v[i]);
            }
        }
    }

    #[test]
    fn huffman_trees_decode_every_code() {
        for (codes, ys) in [(&t::H13[..], 16), (&t::H24[..], 16), (&t::H7[..], 6)] {
            let tree = Tree::build(codes);
            for (v, &(c, l)) in codes.iter().enumerate() {
                let bits = (c as u32) << (32 - l as u32);
                let b = bits.to_be_bytes();
                let mut br = BitReader::new(&b);
                assert_eq!(tree.decode(&mut br), v, "ys {ys}");
                assert_eq!(br.bit_pos(), l as usize, "ys {ys} v {v} code {c}");
            }
        }
    }

    /// Compare with ffmpeg's decode when TIEPHOID_MP3_REF=<file.mp3>|<ref.f32> is set.
    #[test]
    fn matches_reference_decoder() {
        let Ok(v) = std::env::var("TIEPHOID_MP3_REF") else { return };
        let (mp3, rf) = v.split_once('|').unwrap();
        let (_, _, ours) = decode(&std::fs::read(mp3).unwrap()).unwrap();
        let r = std::fs::read(rf).unwrap();
        let reff: Vec<f32> = r.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let mut best = (f64::MIN, 0i64);
        for off in -1200i64..=1200 {
            let (mut sig, mut noise) = (0f64, 0f64);
            for (i, &x) in reff.iter().enumerate().take(200_000) {
                let j = i as i64 + off;
                if j < 0 || j as usize >= ours.len() {
                    continue;
                }
                let y = ours[j as usize] as f64;
                sig += (x as f64) * (x as f64);
                noise += (x as f64 - y) * (x as f64 - y);
            }
            let snr = 10.0 * (sig / noise.max(1e-20)).log10();
            if snr > best.0 {
                best = (snr, off);
            }
        }
        let (mut xy, mut yy) = (0f64, 0f64);
        for (i, &x) in reff.iter().enumerate() {
            let j = i as i64 + best.1;
            if j >= 0 && (j as usize) < ours.len() {
                xy += x as f64 * ours[j as usize] as f64;
                yy += (ours[j as usize] as f64).powi(2);
            }
        }
        eprintln!("ours {} ref {} samples; best SNR {:.1} dB at offset {}; ref/ours gain {:.4}", ours.len(), reff.len(), best.0, best.1, xy / yy.max(1e-20));
        assert!(best.0 > 30.0);
    }
}
