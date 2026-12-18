// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! MSB-first bit reader used by the codec parsers (AV1, AAC, H.264).

#[derive(Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // in bits
}

impl<'a> BitReader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        BitReader { data, pos: 0 }
    }

    pub fn bit_pos(&self) -> usize {
        self.pos
    }

    /// True if more bits were read than the buffer holds.
    pub fn overrun(&self) -> bool {
        self.pos > self.data.len() * 8
    }

    pub fn bits_left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.pos)
    }

    /// Read one bit; reading past the end yields zeros (callers validate
    /// lengths separately), which keeps hot decode loops branch-light.
    #[inline]
    pub fn bit(&mut self) -> u32 {
        let byte = self.pos >> 3;
        let v = if byte < self.data.len() { (self.data[byte] >> (7 - (self.pos & 7))) & 1 } else { 0 };
        self.pos += 1;
        v as u32
    }

    /// The next `n` bits (n <= 32) without reading them; zeros past the end.
    #[inline]
    pub fn peek(&self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let byte = self.pos >> 3;
        let w = match self.data.get(byte..byte + 8) {
            Some(b) => u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            None => (0..8).fold(0u64, |w, i| (w << 8) | self.data.get(byte + i).copied().unwrap_or(0) as u64),
        };
        // At least 57 bits are left after the first (pos & 7).
        ((w << (self.pos & 7)) >> (64 - n)) as u32
    }

    /// f(n): read `n` bits (n <= 32) as an unsigned integer.
    #[inline]
    pub fn f(&mut self, n: u32) -> u32 {
        let v = self.peek(n);
        self.pos += n as usize;
        v
    }

    pub fn flag(&mut self) -> bool {
        self.bit() == 1
    }

    pub fn skip(&mut self, n: usize) {
        self.pos += n;
    }

    pub fn byte_align(&mut self) {
        self.pos = (self.pos + 7) & !7;
    }

    /// AV1 uvlc(): Exp-Golomb style variable length code.
    pub fn uvlc(&mut self) -> u32 {
        let mut leading = 0;
        while self.bits_left() > 0 && self.bit() == 0 {
            leading += 1;
        }
        if leading >= 32 {
            return u32::MAX;
        }
        let v = self.f(leading);
        ((1u64 << leading) - 1 + v as u64) as u32
    }

    /// H.264 ue(v)
    pub fn ue(&mut self) -> u32 {
        self.uvlc()
    }
}

/// AV1 / general leb128: returns (value, bytes consumed).
pub fn leb128(data: &[u8]) -> Option<(u64, usize)> {
    let mut v: u64 = 0;
    for i in 0..8 {
        let b = *data.get(i)?;
        v |= ((b & 0x7f) as u64) << (i * 7);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bits_msb_first() {
        let d = [0b1010_1100, 0xFF];
        let mut r = BitReader::new(&d);
        assert_eq!(r.f(1), 1);
        assert_eq!(r.f(3), 0b010);
        assert_eq!(r.f(4), 0b1100);
        assert_eq!(r.f(8), 0xFF);
    }

    #[test]
    fn leb128_multi_byte() {
        assert_eq!(leb128(&[0xE5, 0x8E, 0x26]), Some((624485, 3)));
        assert_eq!(leb128(&[0x05]), Some((5, 1)));
    }

    #[test]
    fn uvlc_values() {
        // 1 -> 0, 010 -> 1, 011 -> 2, 00100 -> 3
        let d = [0b1010_0110, 0b0100_0000];
        let mut r = BitReader::new(&d);
        assert_eq!(r.uvlc(), 0);
        assert_eq!(r.uvlc(), 1);
        assert_eq!(r.uvlc(), 2);
        assert_eq!(r.uvlc(), 3);
    }
}
