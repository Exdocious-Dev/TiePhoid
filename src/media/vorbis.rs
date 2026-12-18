// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Vorbis I audio decoder, written from the Xiph.Org "Vorbis I specification":
//! the three headers (identification, comment, setup: codebooks, floors,
//! residues, mappings, modes) and audio packets (floor 1, residues 0 / 1 / 2,
//! channel coupling, the inverse MDCT, windows and overlap-add). Floor 0 (an
//! old, very rare kind) is not decoded: such streams go to the system decoder.
//! Also an Ogg page reader for .ogg files.

use super::mdct::Imdct;

/// Vorbis reads its bits from the low end of each byte.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    /// Read past the end (the "end of packet" condition).
    eop: bool,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8]) -> Bits<'a> {
        Bits { d, pos: 0, eop: false }
    }
    /// The next `n` bits (n <= 32) without moving on; zeros past the end.
    fn peek(&self, n: u32) -> u32 {
        let mut v = 0u64;
        let byte = self.pos / 8;
        for k in 0..5 {
            v |= (*self.d.get(byte + k).unwrap_or(&0) as u64) << (8 * k);
        }
        ((v >> (self.pos % 8)) & ((1u64 << n) - 1)) as u32
    }
    fn skip(&mut self, n: u32) {
        self.pos += n as usize;
        if self.pos > self.d.len() * 8 {
            self.eop = true;
        }
    }
    fn read(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let v = self.peek(n);
        self.skip(n);
        v
    }
    fn flag(&mut self) -> bool {
        self.read(1) == 1
    }
}

fn ilog(x: u32) -> u32 {
    32 - x.leading_zeros()
}

fn float32_unpack(x: u32) -> f32 {
    let mantissa = (x & 0x1f_ffff) as f64;
    let exp = ((x & 0x7fe0_0000) >> 21) as i32;
    let m = if x & 0x8000_0000 != 0 { -mantissa } else { mantissa };
    (m * 2f64.powi(exp - 788)) as f32
}

/// The largest r with r^dims <= entries.
fn lookup1_values(entries: u32, dims: u32) -> u32 {
    let mut r = ((entries as f64).powf(1.0 / dims as f64)).floor() as u32;
    while (r + 1).checked_pow(dims).is_some_and(|p| p <= entries) {
        r += 1;
    }
    while r > 0 && r.checked_pow(dims).is_none_or(|p| p > entries) {
        r -= 1;
    }
    r
}

type R<T> = Result<T, String>;

struct Codebook {
    dims: usize,
    /// (codeword, bit-reversed so it can be compared with bits as read; length; entry).
    codes: Vec<(u32, u8, u32)>,
    /// Entry by the next FAST bits (entry, length), for codewords up to FAST long.
    fast: Vec<(u32, u8)>,
    /// The vector of each entry (lookup types 1 / 2), entries x dims.
    vq: Vec<f32>,
}

const FAST: u32 = 10;

impl Codebook {
    fn read(b: &mut Bits) -> R<Codebook> {
        if b.read(24) != 0x564342 {
            return Err("bad codebook sync".into());
        }
        let dims = b.read(16) as usize;
        let entries = b.read(24);
        if dims == 0 || entries as usize * dims > 1 << 22 {
            return Err("codebook too large".into());
        }
        let mut lengths = vec![0u8; entries as usize];
        if b.flag() {
            // ordered
            let mut cur = 0usize;
            let mut len = b.read(5) + 1;
            while cur < entries as usize {
                let n = b.read(ilog(entries - cur as u32)) as usize;
                if cur + n > entries as usize {
                    return Err("bad ordered codebook".into());
                }
                for l in &mut lengths[cur..cur + n] {
                    *l = len as u8;
                }
                cur += n;
                len += 1;
            }
        } else {
            let sparse = b.flag();
            for l in lengths.iter_mut() {
                if !sparse || b.flag() {
                    *l = (b.read(5) + 1) as u8;
                }
            }
        }
        let lookup = b.read(4);
        let mut vq = Vec::new();
        if lookup == 1 || lookup == 2 {
            let min = float32_unpack(b.read(32));
            let delta = float32_unpack(b.read(32));
            let value_bits = b.read(4) + 1;
            let seq = b.flag();
            let n = if lookup == 1 { lookup1_values(entries, dims as u32) } else { entries * dims as u32 } as usize;
            let mult: Vec<u32> = (0..n).map(|_| b.read(value_bits)).collect();
            vq = vec![0f32; entries as usize * dims];
            for e in 0..entries as usize {
                let mut last = 0f32;
                let mut div = 1usize;
                for i in 0..dims {
                    let off = if lookup == 1 { (e / div) % n.max(1) } else { e * dims + i };
                    let v = mult.get(off).copied().unwrap_or(0) as f32 * delta + min + last;
                    if seq {
                        last = v;
                    }
                    vq[e * dims + i] = v;
                    if lookup == 1 {
                        div *= n.max(1);
                    }
                }
            }
        } else if lookup != 0 {
            return Err("bad codebook lookup type".into());
        }
        if b.eop {
            return Err("setup header ended early".into());
        }
        // Codewords (the spec's assignment: each the lowest free one of its length).
        let mut codes = Vec::new();
        let mut avail = [0u32; 33];
        let mut first = true;
        for (e, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let l = l as usize;
            if first {
                first = false;
                codes.push((0, l as u8, e as u32));
                for (i, a) in avail.iter_mut().enumerate().take(l + 1).skip(1) {
                    *a = 1u32 << (32 - i);
                }
                continue;
            }
            let mut z = l;
            while z > 0 && avail[z] == 0 {
                z -= 1;
            }
            if z == 0 {
                return Err("overfull codebook".into());
            }
            let res = avail[z];
            avail[z] = 0;
            codes.push((res.reverse_bits(), l as u8, e as u32));
            for y in (z + 1..=l).rev() {
                avail[y] = res + (1u32 << (32 - y));
            }
        }
        let mut fast = vec![(u32::MAX, 0u8); 1 << FAST];
        for &(c, l, e) in &codes {
            if l as u32 <= FAST {
                let step = 1usize << l;
                let mut i = c as usize;
                while i < fast.len() {
                    fast[i] = (e, l);
                    i += step;
                }
            }
        }
        // (Longer codewords: searched, shortest first.)
        codes.retain(|c| c.1 as u32 > FAST);
        codes.sort_by_key(|c| c.1);
        Ok(Codebook { dims, codes, fast, vq })
    }

    /// The next entry (None at the end of the packet or on a codeword that isn't there).
    fn decode(&self, b: &mut Bits) -> Option<u32> {
        let p = b.peek(FAST);
        let (e, l) = self.fast[p as usize];
        if e != u32::MAX {
            b.skip(l as u32);
            return (!b.eop).then_some(e);
        }
        let p = b.peek(32);
        for &(c, l, e) in &self.codes {
            let mask = if l >= 32 { u32::MAX } else { (1u32 << l) - 1 };
            if p & mask == c {
                b.skip(l as u32);
                return (!b.eop).then_some(e);
            }
        }
        b.eop = true;
        None
    }

    fn vector(&self, e: u32) -> &[f32] {
        let s = e as usize * self.dims;
        self.vq.get(s..s + self.dims).unwrap_or(&[])
    }
}

struct Floor1 {
    partition_class: Vec<usize>,
    class_dims: Vec<usize>,
    class_sub: Vec<u32>,
    class_master: Vec<usize>,
    sub_books: Vec<Vec<i32>>,
    multiplier: u32,
    xs: Vec<u32>,
    /// Indices of `xs` in increasing x; each point's low / high neighbours.
    order: Vec<usize>,
    low: Vec<usize>,
    high: Vec<usize>,
}

impl Floor1 {
    fn read(b: &mut Bits) -> R<Floor1> {
        let parts = b.read(5) as usize;
        let partition_class: Vec<usize> = (0..parts).map(|_| b.read(4) as usize).collect();
        let classes = partition_class.iter().max().map_or(0, |m| m + 1);
        let (mut class_dims, mut class_sub, mut class_master, mut sub_books) = (vec![], vec![], vec![], vec![]);
        for _ in 0..classes {
            class_dims.push(b.read(3) as usize + 1);
            let sub = b.read(2);
            class_sub.push(sub);
            class_master.push(if sub > 0 { b.read(8) as usize } else { 0 });
            sub_books.push((0..1 << sub).map(|_| b.read(8) as i32 - 1).collect());
        }
        let multiplier = b.read(2) + 1;
        let rangebits = b.read(4);
        let mut xs = vec![0, 1u32 << rangebits];
        for &c in &partition_class {
            for _ in 0..class_dims[c] {
                xs.push(b.read(rangebits));
            }
        }
        let mut order: Vec<usize> = (0..xs.len()).collect();
        order.sort_by_key(|&i| xs[i]);
        let (mut low, mut high) = (vec![0; xs.len()], vec![0; xs.len()]);
        for i in 2..xs.len() {
            // low_neighbor / high_neighbor: the nearest x below / above among the earlier points.
            let (mut lo, mut hi) = (0usize, 1usize);
            let (mut lx, mut hx): (Option<u32>, Option<u32>) = (None, None);
            for j in 0..i {
                if xs[j] < xs[i] && lx.is_none_or(|l| xs[j] > l) {
                    lo = j;
                    lx = Some(xs[j]);
                }
                if xs[j] > xs[i] && hx.is_none_or(|h| xs[j] < h) {
                    hi = j;
                    hx = Some(xs[j]);
                }
            }
            low[i] = lo;
            high[i] = hi;
        }
        Ok(Floor1 { partition_class, class_dims, class_sub, class_master, sub_books, multiplier, xs, order, low, high })
    }

    /// The floor curve for one channel (n = half the block), or None if unused.
    fn decode(&self, b: &mut Bits, books: &[Codebook], n: usize) -> Option<Vec<f32>> {
        if !b.flag() {
            return None;
        }
        let range = [256u32, 128, 86, 64][self.multiplier as usize - 1];
        let bits = ilog(range - 1);
        let mut y = vec![0i32; self.xs.len()];
        y[0] = b.read(bits) as i32;
        y[1] = b.read(bits) as i32;
        let mut off = 2;
        for &c in &self.partition_class {
            let cdim = self.class_dims[c];
            let cbits = self.class_sub[c];
            let csub = (1u32 << cbits) - 1;
            let mut cval = if cbits > 0 { books.get(self.class_master[c])?.decode(b)? } else { 0 };
            for j in 0..cdim {
                let book = self.sub_books[c][(cval & csub) as usize];
                cval >>= cbits;
                y[off + j] = if book >= 0 { books.get(book as usize)?.decode(b)? as i32 } else { 0 };
            }
            off += cdim;
        }
        if b.eop {
            return None;
        }
        // Amplitude values (7.2.4, step 1).
        let range = range as i32;
        let mut step2 = vec![false; self.xs.len()];
        step2[0] = true;
        step2[1] = true;
        let mut fy = y.clone();
        for i in 2..self.xs.len() {
            let (lo, hi) = (self.low[i], self.high[i]);
            let pred = render_point(self.xs[lo] as i32, fy[lo], self.xs[hi] as i32, fy[hi], self.xs[i] as i32);
            let val = y[i];
            let highroom = range - pred;
            let lowroom = pred;
            let room = if highroom < lowroom { highroom * 2 } else { lowroom * 2 };
            if val != 0 {
                step2[lo] = true;
                step2[hi] = true;
                step2[i] = true;
                fy[i] = if val >= room {
                    if highroom > lowroom {
                        val - lowroom + pred
                    } else {
                        pred - val + highroom - 1
                    }
                } else if val % 2 == 1 {
                    pred - (val + 1) / 2
                } else {
                    pred + val / 2
                };
            } else {
                fy[i] = pred;
            }
        }
        // Curve synthesis (step 2).
        let mut floor = vec![0i32; n];
        let m = self.multiplier as i32;
        let (mut lx, mut ly) = (0i32, fy[self.order[0]] * m);
        let mut hy = ly;
        let mut hx = 0i32;
        for &i in self.order.iter().skip(1) {
            if step2[i] {
                hy = fy[i] * m;
                hx = self.xs[i] as i32;
                render_line(lx, ly, hx, hy, &mut floor);
                lx = hx;
                ly = hy;
            }
        }
        if (hx as usize) < n {
            render_line(hx, hy, n as i32, hy, &mut floor);
        }
        let t = inverse_db();
        Some(floor.iter().map(|&v| t[v.clamp(0, 255) as usize]).collect())
    }
}

fn render_point(x0: i32, y0: i32, x1: i32, y1: i32, x: i32) -> i32 {
    let dy = y1 - y0;
    let adx = x1 - x0;
    if adx == 0 {
        return y0;
    }
    let err = dy.abs() * (x - x0);
    let off = err / adx;
    if dy < 0 {
        y0 - off
    } else {
        y0 + off
    }
}

fn render_line(x0: i32, y0: i32, x1: i32, y1: i32, v: &mut [i32]) {
    let dy = y1 - y0;
    let adx = x1 - x0;
    if adx <= 0 {
        return;
    }
    let base = dy / adx;
    let sy = if dy < 0 { base - 1 } else { base + 1 };
    let ady = dy.abs() - base.abs() * adx;
    let (mut y, mut err) = (y0, 0);
    if let Some(p) = v.get_mut(x0 as usize) {
        *p = y;
    }
    for x in x0 + 1..x1 {
        err += ady;
        if err >= adx {
            err -= adx;
            y += sy;
        } else {
            y += base;
        }
        if let Some(p) = v.get_mut(x as usize) {
            *p = y;
        }
    }
}

/// The floor's dB to linear table (the spec's 256 values: a fixed ratio
/// from 1.0649863e-07 up to 1.0).
fn inverse_db() -> &'static [f32; 256] {
    static T: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let k = (1.0649863e-07f64).ln() / 255.0;
        std::array::from_fn(|i| (k * (255 - i) as f64).exp() as f32)
    })
}

struct Residue {
    kind: u32,
    begin: usize,
    end: usize,
    part_size: usize,
    classes: usize,
    classbook: usize,
    books: Vec<[i32; 8]>,
}

impl Residue {
    fn read(b: &mut Bits, kind: u32) -> R<Residue> {
        let begin = b.read(24) as usize;
        let end = b.read(24) as usize;
        let part_size = b.read(24) as usize + 1;
        let classes = b.read(6) as usize + 1;
        let classbook = b.read(8) as usize;
        let cascade: Vec<u32> = (0..classes)
            .map(|_| {
                let low = b.read(3);
                let high = if b.flag() { b.read(5) } else { 0 };
                high * 8 + low
            })
            .collect();
        let books = cascade.iter().map(|&c| std::array::from_fn(|j| if c & (1 << j) != 0 { b.read(8) as i32 } else { -1 })).collect();
        Ok(Residue { kind, begin, end, part_size, classes, classbook, books })
    }

    /// Adds the residue into `v` (one vector per channel, `n` = half the block);
    /// channels with `skip` set are left alone.
    fn decode(&self, b: &mut Bits, books: &[Codebook], v: &mut [Vec<f32>], skip: &[bool], n: usize) {
        if self.kind == 2 {
            if skip.iter().all(|&s| s) {
                return;
            }
            let ch = v.len();
            let mut one = vec![vec![0f32; n * ch]];
            self.decode_format1(b, books, &mut one, &[false], n * ch, 1);
            for (i, s) in one[0].iter().enumerate() {
                v[i % ch][i / ch] += *s;
            }
            return;
        }
        self.decode_format1(b, books, v, skip, n, self.kind);
    }

    fn decode_format1(&self, b: &mut Bits, books: &[Codebook], v: &mut [Vec<f32>], skip: &[bool], size: usize, kind: u32) {
        let (begin, end) = (self.begin.min(size), self.end.min(size));
        if end <= begin {
            return;
        }
        let Some(cb) = books.get(self.classbook) else { return };
        let per = cb.dims.max(1);
        let parts = (end - begin) / self.part_size;
        let ch = v.len();
        let mut class = vec![vec![0usize; parts + per]; ch];
        for pass in 0..8 {
            let mut p = 0;
            while p < parts {
                if pass == 0 {
                    for j in 0..ch {
                        if skip[j] {
                            continue;
                        }
                        let Some(mut t) = cb.decode(b) else { return };
                        for i in (0..per).rev() {
                            class[j][i + p] = t as usize % self.classes;
                            t /= self.classes as u32;
                        }
                    }
                }
                let mut i = 0;
                while i < per && p < parts {
                    for j in 0..ch {
                        if skip[j] {
                            continue;
                        }
                        let book = self.books[class[j][p]][pass];
                        if book < 0 {
                            continue;
                        }
                        let Some(bk) = books.get(book as usize) else { return };
                        let off = begin + p * self.part_size;
                        let dims = bk.dims.max(1);
                        if kind == 0 {
                            let step = self.part_size / dims;
                            for k in 0..step {
                                let Some(e) = bk.decode(b) else { return };
                                for (jj, x) in bk.vector(e).iter().enumerate() {
                                    v[j][off + k + jj * step] += *x;
                                }
                            }
                        } else {
                            let mut k = 0;
                            while k < self.part_size {
                                let Some(e) = bk.decode(b) else { return };
                                for x in bk.vector(e) {
                                    if k < self.part_size {
                                        v[j][off + k] += *x;
                                    }
                                    k += 1;
                                }
                            }
                        }
                    }
                    i += 1;
                    p += 1;
                }
            }
        }
    }
}

struct Mapping {
    coupling: Vec<(usize, usize)>,
    mux: Vec<usize>,
    /// Per submap: (floor, residue).
    submaps: Vec<(usize, usize)>,
}

struct Mode {
    long: bool,
    mapping: usize,
}

/// A Vorbis stream's decoder: give it the three headers, then audio packets.
pub struct Decoder {
    pub channels: usize,
    pub rate: u32,
    bs: [usize; 2],
    books: Vec<Codebook>,
    floors: Vec<Floor1>,
    residues: Vec<Residue>,
    maps: Vec<Mapping>,
    modes: Vec<Mode>,
    imdct: [Imdct; 2],
    /// The last windowed block per channel (overlap-added with the next).
    prev: Option<Vec<Vec<f32>>>,
}

impl Decoder {
    pub fn new(id: &[u8], setup: &[u8]) -> R<Decoder> {
        if id.len() < 30 || id[0] != 1 || &id[1..7] != b"vorbis" {
            return Err("not a Vorbis identification header".into());
        }
        let channels = id[11] as usize;
        let rate = u32::from_le_bytes([id[12], id[13], id[14], id[15]]);
        let (b0, b1) = (1usize << (id[28] & 15), 1usize << (id[28] >> 4));
        if channels == 0 || rate == 0 || !(64..=8192).contains(&b0) || !(b0..=8192).contains(&b1) {
            return Err("bad Vorbis identification header".into());
        }
        if setup.len() < 7 || setup[0] != 5 || &setup[1..7] != b"vorbis" {
            return Err("not a Vorbis setup header".into());
        }
        let mut b = Bits::new(&setup[7..]);
        let books = (0..b.read(8) + 1).map(|_| Codebook::read(&mut b)).collect::<R<Vec<_>>>()?;
        for _ in 0..b.read(6) + 1 {
            if b.read(16) != 0 {
                return Err("bad time domain transform".into());
            }
        }
        let mut floors = Vec::new();
        for _ in 0..b.read(6) + 1 {
            match b.read(16) {
                1 => floors.push(Floor1::read(&mut b)?),
                0 => return Err("Vorbis floor 0 is not supported".into()),
                _ => return Err("bad floor type".into()),
            }
        }
        let mut residues = Vec::new();
        for _ in 0..b.read(6) + 1 {
            let kind = b.read(16);
            if kind > 2 {
                return Err("bad residue type".into());
            }
            residues.push(Residue::read(&mut b, kind)?);
        }
        let mut maps = Vec::new();
        for _ in 0..b.read(6) + 1 {
            if b.read(16) != 0 {
                return Err("bad mapping type".into());
            }
            let subs = if b.flag() { b.read(4) as usize + 1 } else { 1 };
            let mut coupling = Vec::new();
            if b.flag() {
                let bits = ilog(channels as u32 - 1);
                for _ in 0..b.read(8) + 1 {
                    let m = b.read(bits) as usize;
                    let a = b.read(bits) as usize;
                    if m >= channels || a >= channels || m == a {
                        return Err("bad channel coupling".into());
                    }
                    coupling.push((m, a));
                }
            }
            if b.read(2) != 0 {
                return Err("bad mapping".into());
            }
            let mux = if subs > 1 { (0..channels).map(|_| b.read(4) as usize).collect() } else { vec![0; channels] };
            let mut submaps = Vec::new();
            for _ in 0..subs {
                b.read(8);
                let f = b.read(8) as usize;
                let r = b.read(8) as usize;
                if f >= floors.len() || r >= residues.len() {
                    return Err("bad submap".into());
                }
                submaps.push((f, r));
            }
            if mux.iter().any(|&m| m >= subs) {
                return Err("bad mapping mux".into());
            }
            maps.push(Mapping { coupling, mux, submaps });
        }
        let mut modes = Vec::new();
        for _ in 0..b.read(6) + 1 {
            let long = b.flag();
            b.read(16);
            b.read(16);
            let mapping = b.read(8) as usize;
            if mapping >= maps.len() {
                return Err("bad mode".into());
            }
            modes.push(Mode { long, mapping });
        }
        if !b.flag() || b.eop {
            return Err("bad setup header end".into());
        }
        Ok(Decoder { channels, rate, bs: [b0, b1], books, floors, residues, maps, modes, imdct: [Imdct::new(b0), Imdct::new(b1)], prev: None })
    }

    /// The block size of an audio packet (None for any other), from its mode
    /// alone. A packet completes a quarter of the last block's size plus a
    /// quarter of its own (nothing for the first).
    pub fn block_size(&self, packet: &[u8]) -> Option<usize> {
        let mut b = Bits::new(packet);
        if packet.is_empty() || b.flag() {
            return None;
        }
        let mode = &self.modes[(b.read(ilog(self.modes.len() as u32 - 1)) as usize).min(self.modes.len() - 1)];
        Some(self.bs[mode.long as usize])
    }

    /// One audio packet: the samples it completes, interleaved (none for the first).
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<f32>) -> R<()> {
        let mut b = Bits::new(packet);
        if packet.is_empty() || b.flag() {
            return Ok(()); // (not an audio packet)
        }
        let mode = &self.modes[(b.read(ilog(self.modes.len() as u32 - 1)) as usize).min(self.modes.len() - 1)];
        let long = mode.long;
        let n = self.bs[long as usize];
        let (prev_long, next_long) = if long { (b.flag(), b.flag()) } else { (false, false) };
        let map = &self.maps[mode.mapping];
        let half = n / 2;
        let ch = self.channels;
        // Floors.
        let mut floors: Vec<Option<Vec<f32>>> = Vec::with_capacity(ch);
        for c in 0..ch {
            let (f, _) = map.submaps[map.mux[c]];
            floors.push(self.floors[f].decode(&mut b, &self.books, half));
        }
        // Channels coupled with a used one are decoded too.
        let mut zero: Vec<bool> = floors.iter().map(|f| f.is_none()).collect();
        for &(m, a) in &map.coupling {
            if !zero[m] || !zero[a] {
                zero[m] = false;
                zero[a] = false;
            }
        }
        // Residues, per submap.
        let mut spec = vec![vec![0f32; half]; ch];
        for (s, &(_, r)) in map.submaps.iter().enumerate() {
            let chans: Vec<usize> = (0..ch).filter(|&c| map.mux[c] == s).collect();
            let mut v: Vec<Vec<f32>> = chans.iter().map(|_| vec![0f32; half]).collect();
            let skip: Vec<bool> = chans.iter().map(|&c| zero[c]).collect();
            self.residues[r].decode(&mut b, &self.books, &mut v, &skip, half);
            for (k, &c) in chans.iter().enumerate() {
                spec[c] = std::mem::take(&mut v[k]);
            }
        }
        // Inverse coupling.
        for &(m, a) in map.coupling.iter().rev() {
            for i in 0..half {
                let (mv, av) = (spec[m][i], spec[a][i]);
                let (nm, na) = if mv > 0.0 {
                    if av > 0.0 {
                        (mv, mv - av)
                    } else {
                        (mv + av, mv)
                    }
                } else if av > 0.0 {
                    (mv, mv + av)
                } else {
                    (mv - av, mv)
                };
                spec[m][i] = nm;
                spec[a][i] = na;
            }
        }
        // Floor x residue, inverse MDCT, window.
        let win = window(n, self.bs[0], long, prev_long, next_long);
        let mut blocks = Vec::with_capacity(ch);
        for c in 0..ch {
            let mut blk = vec![0f32; n];
            if let Some(f) = &floors[c] {
                for (s, f) in spec[c].iter_mut().zip(f) {
                    *s *= f;
                }
                self.imdct[long as usize].run(&spec[c], &mut blk);
                // (Imdct is scaled by 2 / n; Vorbis' inverse transform isn't.)
                let k = n as f32 / 2.0;
                for (x, w) in blk.iter_mut().zip(&win) {
                    *x *= w * k;
                }
            }
            blocks.push(blk);
        }
        // Overlap-add: from the centre of the last block to the centre of this one.
        if let Some(prev) = self.prev.take() {
            let pn = prev[0].len() as isize;
            // Where this block begins, in the last one's samples (before it,
            // for a long block after a short one).
            let start = pn * 3 / 4 - n as isize / 4;
            let (from, to) = (pn / 2, start + n as isize / 2);
            out.reserve((to - from).max(0) as usize * ch);
            for p in from..to {
                for c in 0..ch {
                    let mut s = if p < pn { prev[c][p as usize] } else { 0.0 };
                    if p >= start {
                        s += blocks[c][(p - start) as usize];
                    }
                    out.push(s);
                }
            }
        }
        self.prev = Some(blocks);
        Ok(())
    }
}

/// The window of a block of `n` (short blocks `bs0`), by the sizes of its neighbours (4.3.1).
fn window(n: usize, bs0: usize, long: bool, prev_long: bool, next_long: bool) -> Vec<f32> {
    let (lws, lwe, ln) = if long && !prev_long { (n / 4 - bs0 / 4, n / 4 + bs0 / 4, bs0 / 2) } else { (0, n / 2, n / 2) };
    let (rws, rwe, rn) = if long && !next_long { (n * 3 / 4 - bs0 / 4, n * 3 / 4 + bs0 / 4, bs0 / 2) } else { (n / 2, n, n / 2) };
    let h = std::f64::consts::FRAC_PI_2;
    (0..n)
        .map(|i| {
            if i < lws {
                0.0
            } else if i < lwe {
                let s = (((i - lws) as f64 + 0.5) / ln as f64 * h).sin();
                (h * s * s).sin() as f32
            } else if i < rws {
                1.0
            } else if i < rwe {
                let s = (((i - rws) as f64 + 0.5) / rn as f64 * h + h).sin();
                (h * s * s).sin() as f32
            } else {
                0.0
            }
        })
        .collect()
}

/// The three header packets from Matroska's CodecPrivate (Xiph lacing).
pub fn split_xiph(d: &[u8]) -> Option<[&[u8]; 3]> {
    let count = *d.first()? as usize + 1;
    if count != 3 {
        return None;
    }
    let mut pos = 1;
    let mut sizes = [0usize; 2];
    for s in &mut sizes {
        loop {
            let b = *d.get(pos)? as usize;
            pos += 1;
            *s += b;
            if b < 255 {
                break;
            }
        }
    }
    let a = d.get(pos..pos + sizes[0])?;
    let b = d.get(pos + sizes[0]..pos + sizes[0] + sizes[1])?;
    let c = d.get(pos + sizes[0] + sizes[1]..)?;
    Some([a, b, c])
}

/// The packets of the first logical stream of an Ogg file, in order, and the
/// last granule position seen (its length in samples, for audio).
pub fn ogg_packets(d: &[u8]) -> (Vec<Vec<u8>>, Option<u64>) {
    let mut granule = None;
    let mut out = Vec::new();
    let mut cur = Vec::new();
    let mut serial = None;
    let mut pos = 0;
    while pos + 27 <= d.len() {
        if &d[pos..pos + 4] != b"OggS" {
            // Resync on the next capture pattern.
            match d[pos + 1..].windows(4).position(|w| w == b"OggS") {
                Some(k) => {
                    pos += 1 + k;
                    continue;
                }
                None => break,
            }
        }
        let s = u32::from_le_bytes([d[pos + 14], d[pos + 15], d[pos + 16], d[pos + 17]]);
        let nseg = d[pos + 26] as usize;
        let Some(lacing) = d.get(pos + 27..pos + 27 + nseg) else { break };
        let mut body = pos + 27 + nseg;
        let mine = *serial.get_or_insert(s) == s;
        let g = u64::from_le_bytes(d[pos + 6..pos + 14].try_into().unwrap_or([0xFF; 8]));
        if mine && g != u64::MAX {
            granule = Some(g);
        }
        for &l in lacing {
            let Some(seg) = d.get(body..body + l as usize) else { break };
            body += l as usize;
            if mine {
                cur.extend_from_slice(seg);
                if l < 255 {
                    out.push(std::mem::take(&mut cur));
                }
            }
        }
        pos = body;
    }
    (out, granule)
}

/// A whole Vorbis stream (its three headers, then the audio packets) to
/// interleaved samples: (rate, channels in WAV order, samples).
pub fn decode_packets<'a>(headers: [&[u8]; 3], packets: impl Iterator<Item = &'a [u8]>) -> R<(u32, u16, Vec<f32>)> {
    let mut d = Decoder::new(headers[0], headers[2])?;
    let mut out = Vec::new();
    for p in packets {
        d.decode(p, &mut out)?;
    }
    let ch = d.channels;
    // Vorbis' channel order to WAV's (L R C LFE Ls Rs).
    let order: Option<&[usize]> = match ch {
        3 => Some(&[0, 2, 1]),
        5 => Some(&[0, 2, 1, 3, 4]),
        6 => Some(&[0, 2, 1, 5, 3, 4]),
        _ => None,
    };
    if let Some(o) = order {
        for f in out.chunks_exact_mut(ch) {
            let g: Vec<f32> = o.iter().map(|&i| f[i]).collect();
            f.copy_from_slice(&g);
        }
    }
    Ok((d.rate, ch as u16, out))
}

/// An Ogg Vorbis file.
pub fn decode_ogg(d: &[u8]) -> R<(u32, u16, Vec<f32>)> {
    let (p, granule) = ogg_packets(d);
    if p.len() < 3 || !p[0].starts_with(b"vorbis") {
        return Err("not an Ogg Vorbis file".into());
    }
    let (rate, ch, mut s) = decode_packets([&p[0], &p[1], &p[2]], p[3..].iter().map(|v| v.as_slice()))?;
    // The last page says how long the stream really is (the last block is padded).
    if let Some(g) = granule {
        s.truncate(s.len().min(g as usize * ch.max(1) as usize));
    }
    Ok((rate, ch, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_helpers_follow_the_spec() {
        assert_eq!(ilog(0), 0);
        assert_eq!(ilog(1), 1);
        assert_eq!(ilog(7), 3);
        assert_eq!(ilog(8), 4);
        assert_eq!(lookup1_values(81, 4), 3);
        assert_eq!(lookup1_values(80, 4), 2);
        assert_eq!(lookup1_values(256, 2), 16);
        let t = inverse_db();
        assert!((t[0] - 1.0649863e-07).abs() < 1e-12 && (t[255] - 1.0).abs() < 1e-6);
        let mut v = vec![0; 8];
        render_line(0, 0, 8, 4, &mut v);
        assert_eq!(v, [0, 0, 1, 1, 2, 2, 3, 3]);
    }

    /// TIEPHOID_VORBIS_FILE=<.ogg> TIEPHOID_VORBIS_REF=<ffmpeg -f f32le of it>:
    /// the same samples (to float rounding).
    #[test]
    fn decodes_like_the_reference() {
        let (Ok(f), Ok(r)) = (std::env::var("TIEPHOID_VORBIS_FILE"), std::env::var("TIEPHOID_VORBIS_REF")) else { return };
        let (rate, ch, s) = decode_ogg(&std::fs::read(&f).unwrap()).unwrap();
        // The probe reads the same rate, channels and length.
        let info = crate::media::audiofile::probe(std::path::Path::new(&f)).unwrap();
        let st = &info.streams[0];
        assert_eq!((st.sample_rate, st.channels, st.codec), (rate, ch, crate::media::Codec::Vorbis));
        assert!((info.duration - s.len() as f64 / ch as f64 / rate as f64).abs() < 1e-3, "{}", info.duration);
        if let Ok(o) = std::env::var("TIEPHOID_VORBIS_OUT") {
            std::fs::write(o, s.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        let r: Vec<f32> = std::fs::read(r).unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let n = s.len().min(r.len());
        let (mut err, mut sig, mut worst) = (0f64, 0f64, 0f32);
        for i in 0..n {
            let d = s[i] - r[i];
            err += (d * d) as f64;
            sig += (r[i] * r[i]) as f64;
            worst = worst.max(d.abs());
        }
        let snr = 10.0 * (sig / err.max(1e-30)).log10();
        eprintln!("{rate} Hz, {ch} ch: ours {} ref {} samples, SNR {snr:.1} dB, worst {worst:.2e}", s.len(), r.len());
        assert!(n > 0 && (s.len() as i64 - r.len() as i64).abs() <= 8192 * ch as i64);
        assert!(snr > 90.0, "SNR {snr:.1} dB");
        // Damaged packets: errors or odd sound, never a panic.
        let (p, _) = ogg_packets(&std::fs::read(&f).unwrap());
        let mut seed = 7u64;
        for round in 0..40 {
            let mut d = Decoder::new(&p[0], &p[2]).unwrap();
            let mut out = Vec::new();
            for pk in p[3..].iter().take(200) {
                let mut pk = pk.clone();
                for _ in 0..1 + round % 4 {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    if !pk.is_empty() {
                        let i = (seed >> 33) as usize % pk.len();
                        pk[i] ^= (seed >> 20) as u8 | 1;
                    }
                }
                let _ = d.decode(&pk, &mut out);
            }
        }
    }
}
