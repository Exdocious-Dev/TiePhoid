// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! DEFLATE (RFC 1951) / gzip (RFC 1952) decompression and a streaming tar
//! reader, written from the specifications. Streams: nothing is unpacked to disk.

use std::io::{self, Read};

struct Bits<R: Read> {
    r: R,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
    bits: u64,
    n: u32,
    eof: bool,
    /// Zero bytes handed out past the end (a damaged stream would otherwise decode forever).
    past_end: u32,
}

impl<R: Read> Bits<R> {
    fn new(r: R) -> Self {
        Bits { r, buf: vec![0; 1 << 20], pos: 0, len: 0, bits: 0, n: 0, eof: false, past_end: 0 }
    }
    fn byte(&mut self) -> io::Result<Option<u8>> {
        if self.pos == self.len {
            if self.eof {
                return Ok(None);
            }
            self.len = self.r.read(&mut self.buf)?;
            self.pos = 0;
            if self.len == 0 {
                self.eof = true;
                return Ok(None);
            }
        }
        self.pos += 1;
        Ok(Some(self.buf[self.pos - 1]))
    }
    #[inline]
    fn need(&mut self, k: u32) -> io::Result<()> {
        while self.n < k {
            // Past the end a few zero bytes are allowed (the last code may need
            // look-ahead); more means the data was cut short or damaged.
            let b = match self.byte()? {
                Some(b) => b,
                None => {
                    self.past_end += 1;
                    if self.past_end > 8 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "compressed data cut short"));
                    }
                    0
                }
            };
            self.bits |= (b as u64) << self.n;
            self.n += 8;
        }
        Ok(())
    }
    #[inline]
    fn get(&mut self, k: u32) -> io::Result<u32> {
        if k == 0 {
            return Ok(0);
        }
        self.need(k)?;
        let v = (self.bits & ((1u64 << k) - 1)) as u32;
        self.bits >>= k;
        self.n -= k;
        Ok(v)
    }
    fn align(&mut self) {
        let r = self.n % 8;
        self.bits >>= r;
        self.n -= r;
    }
    /// The next byte-aligned byte (after `align`).
    fn aligned_byte(&mut self) -> io::Result<Option<u8>> {
        if self.n >= 8 {
            let b = (self.bits & 0xFF) as u8;
            self.bits >>= 8;
            self.n -= 8;
            return Ok(Some(b));
        }
        self.byte()
    }
}

/// Canonical Huffman code as a lookup on the next 15 bits (LSB-first): (symbol, length).
struct Huff {
    table: Vec<(u16, u8)>,
}

impl Huff {
    fn new(lens: &[u8]) -> io::Result<Huff> {
        let mut count = [0u16; 16];
        for &l in lens {
            count[l as usize] += 1;
        }
        count[0] = 0;
        let mut next = [0u32; 16];
        let mut code = 0u32;
        for b in 1..16 {
            code = (code + count[b - 1] as u32) << 1;
            next[b] = code;
        }
        let mut table = vec![(0u16, 0u8); 1 << 15];
        for (sym, &l) in lens.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let c = next[l as usize];
            next[l as usize] += 1;
            if c >= 1 << l {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "bad Huffman lengths"));
            }
            // Reverse the code's bits: deflate stores Huffman codes MSB-first.
            let mut r = 0u32;
            for i in 0..l {
                r |= ((c >> i) & 1) << (l - 1 - i);
            }
            let mut idx = r as usize;
            while idx < 1 << 15 {
                table[idx] = (sym as u16, l);
                idx += 1 << l;
            }
        }
        Ok(Huff { table })
    }
    #[inline]
    fn decode<R: Read>(&self, b: &mut Bits<R>) -> io::Result<u16> {
        b.need(15)?;
        let (s, l) = self.table[(b.bits & 0x7FFF) as usize];
        if l == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad Huffman code"));
        }
        b.bits >>= l;
        b.n -= l as u32;
        Ok(s)
    }
}

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

/// Decompress a gzip stream (all members), handing the output to `out` in
/// pieces; `out` returns false to stop early.
pub fn gunzip(r: impl Read, out: &mut dyn FnMut(&[u8]) -> bool) -> io::Result<()> {
    let mut b = Bits::new(r);
    let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
    let mut win: Vec<u8> = Vec::with_capacity(4 << 20);
    loop {
        // Member header.
        let mut h = [0u8; 10];
        for (i, v) in h.iter_mut().enumerate() {
            match b.aligned_byte()? {
                Some(x) => *v = x,
                None if i == 0 => {
                    if !win.is_empty() {
                        out(&win);
                    }
                    return Ok(());
                }
                None => return Err(bad("truncated gzip header")),
            }
        }
        if h[0] != 0x1F || h[1] != 0x8B || h[2] != 8 {
            return Err(bad("not a gzip file"));
        }
        let flg = h[3];
        if flg & 4 != 0 {
            let xlen = b.aligned_byte()?.unwrap_or(0) as usize | (b.aligned_byte()?.unwrap_or(0) as usize) << 8;
            for _ in 0..xlen {
                b.aligned_byte()?;
            }
        }
        for f in [8u8, 16] {
            if flg & f != 0 {
                while b.aligned_byte()?.unwrap_or(0) != 0 {}
            }
        }
        if flg & 2 != 0 {
            b.aligned_byte()?;
            b.aligned_byte()?;
        }
        // Blocks.
        loop {
            let last = b.get(1)? == 1;
            match b.get(2)? {
                0 => {
                    b.align();
                    let mut l4 = [0u8; 4];
                    for v in l4.iter_mut() {
                        *v = b.aligned_byte()?.ok_or_else(|| bad("truncated"))?;
                    }
                    let len = u16::from_le_bytes([l4[0], l4[1]]) as usize;
                    for _ in 0..len {
                        win.push(b.aligned_byte()?.ok_or_else(|| bad("truncated"))?);
                    }
                }
                t @ (1 | 2) => {
                    let (lit, dist) = if t == 1 {
                        let mut l = [8u8; 288];
                        l[144..256].iter_mut().for_each(|v| *v = 9);
                        l[256..280].iter_mut().for_each(|v| *v = 7);
                        (Huff::new(&l)?, Huff::new(&[5u8; 30])?)
                    } else {
                        let hlit = b.get(5)? as usize + 257;
                        let hdist = b.get(5)? as usize + 1;
                        let hclen = b.get(4)? as usize + 4;
                        const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                        let mut cl = [0u8; 19];
                        for &o in ORDER.iter().take(hclen) {
                            cl[o] = b.get(3)? as u8;
                        }
                        let ch = Huff::new(&cl)?;
                        let mut lens = vec![0u8; hlit + hdist];
                        let mut i = 0;
                        while i < lens.len() {
                            let s = ch.decode(&mut b)?;
                            let (v, rep) = match s {
                                0..=15 => (s as u8, 1),
                                16 => (*lens.get(i.wrapping_sub(1)).ok_or_else(|| bad("bad repeat"))?, 3 + b.get(2)? as usize),
                                17 => (0, 3 + b.get(3)? as usize),
                                _ => (0, 11 + b.get(7)? as usize),
                            };
                            for _ in 0..rep {
                                if i < lens.len() {
                                    lens[i] = v;
                                    i += 1;
                                }
                            }
                        }
                        (Huff::new(&lens[..hlit])?, Huff::new(&lens[hlit..])?)
                    };
                    loop {
                        let s = lit.decode(&mut b)? as usize;
                        if s < 256 {
                            win.push(s as u8);
                        } else if s == 256 {
                            break;
                        } else {
                            let li = s - 257;
                            if li >= 29 {
                                return Err(bad("bad length code"));
                            }
                            let len = LEN_BASE[li] as usize + b.get(LEN_EXTRA[li] as u32)? as usize;
                            let di = dist.decode(&mut b)? as usize;
                            if di >= 30 {
                                return Err(bad("bad distance code"));
                            }
                            let d = DIST_BASE[di] as usize + b.get(DIST_EXTRA[di] as u32)? as usize;
                            if d > win.len() {
                                return Err(bad("distance too far back"));
                            }
                            let start = win.len() - d;
                            for k in 0..len {
                                let v = win[start + k];
                                win.push(v);
                            }
                        }
                    }
                }
                _ => return Err(bad("bad block type")),
            }
            // Hand over everything but the last 32 KB (the window).
            if win.len() > (3 << 20) {
                let keep = 32768;
                let n = win.len() - keep;
                if !out(&win[..n]) {
                    return Ok(());
                }
                win.drain(..n);
            }
            if last {
                break;
            }
        }
        // Trailer (CRC32, size): skipped.
        b.align();
        for _ in 0..8 {
            b.aligned_byte()?;
        }
    }
}

/// Push-style tar (ustar / GNU) reader: feed bytes, get (name, contents) for
/// files whose name `want` accepts; other files are skipped without copying.
pub struct Tar<F: FnMut(&str) -> bool> {
    want: F,
    head: Vec<u8>,
    name: String,
    long_name: Option<String>,
    left: u64,
    pad: u64,
    keep: bool,
    is_longname: bool,
    data: Vec<u8>,
}

impl<F: FnMut(&str) -> bool> Tar<F> {
    pub fn new(want: F) -> Self {
        Tar { want, head: Vec::with_capacity(512), name: String::new(), long_name: None, left: 0, pad: 0, keep: false, is_longname: false, data: Vec::new() }
    }

    /// Feed a piece of the archive; `got` receives each wanted file.
    pub fn feed(&mut self, mut d: &[u8], got: &mut dyn FnMut(&str, Vec<u8>)) {
        while !d.is_empty() {
            if self.left > 0 {
                let n = (self.left as usize).min(d.len());
                if self.keep || self.is_longname {
                    self.data.extend_from_slice(&d[..n]);
                }
                self.left -= n as u64;
                d = &d[n..];
                if self.left == 0 {
                    let data = std::mem::take(&mut self.data);
                    if self.is_longname {
                        self.long_name = Some(String::from_utf8_lossy(&data).trim_end_matches('\0').to_string());
                    } else if self.keep {
                        got(&self.name, data);
                    }
                }
                continue;
            }
            if self.pad > 0 {
                let n = (self.pad as usize).min(d.len());
                self.pad -= n as u64;
                d = &d[n..];
                continue;
            }
            let n = (512 - self.head.len()).min(d.len());
            self.head.extend_from_slice(&d[..n]);
            d = &d[n..];
            if self.head.len() < 512 {
                continue;
            }
            let h = std::mem::take(&mut self.head);
            if h.iter().all(|b| *b == 0) {
                continue; // end-of-archive blocks
            }
            let field = |a: usize, b: usize| String::from_utf8_lossy(&h[a..b]).trim_end_matches('\0').to_string();
            let size = u64::from_str_radix(field(124, 136).trim(), 8).unwrap_or(0);
            let kind = h[156];
            let mut name = field(0, 100);
            if &h[257..262] == b"ustar" {
                let prefix = field(345, 500);
                if !prefix.is_empty() {
                    name = format!("{prefix}/{name}");
                }
            }
            if let Some(l) = self.long_name.take() {
                name = l;
            }
            self.is_longname = kind == b'L';
            self.keep = !self.is_longname && (kind == b'0' || kind == 0) && (self.want)(&name);
            self.name = name;
            self.left = size;
            self.pad = (512 - size % 512) % 512;
            if size == 0 && self.keep {
                got(&self.name, Vec::new());
            }
        }
    }
}
