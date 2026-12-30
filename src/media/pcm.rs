// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Uncompressed sound inside video files (cameras, recorders): whole numbers
//! of 8 to 32 bits, floating point, and the A-law / mu-law bytes of ITU-T G.711.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Samples {
    Signed,
    Unsigned,
    Float,
    ALaw,
    MuLaw,
}

/// How the samples are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub samples: Samples,
    pub bits: u16,
    pub big_endian: bool,
    pub channels: u16,
}

/// Samples (per channel) in a packet at most, where the reader makes the packets.
pub const PACKET: u64 = 4096;

impl Format {
    /// None for what can't be read.
    pub fn new(samples: Samples, bits: u16, big_endian: bool, channels: u16) -> Option<Format> {
        let known = match samples {
            Samples::Signed => matches!(bits, 8 | 16 | 24 | 32),
            Samples::Float => matches!(bits, 32 | 64),
            _ => bits == 8,
        };
        (known && (1..=64).contains(&channels)).then_some(Format { samples, bits, big_endian, channels })
    }

    /// Bytes for one sample of every channel.
    pub fn frame_bytes(&self) -> usize {
        self.bits as usize / 8 * self.channels as usize
    }

    /// The samples in `d` (channels side by side) appended to `out`.
    pub fn decode(&self, d: &[u8], out: &mut Vec<f32>) {
        let d = &d[..d.len() - d.len() % self.frame_bytes()];
        // The bytes as a whole number, the first one read at the top.
        let int = |b: &[u8]| -> i32 {
            let mut w = [0u8; 4];
            for (i, v) in b.iter().enumerate() {
                w[if self.big_endian { i } else { b.len() - 1 - i }] = *v;
            }
            i32::from_be_bytes(w)
        };
        match self.samples {
            Samples::Signed => out.extend(d.chunks_exact(self.bits as usize / 8).map(|b| int(b) as f32 / 2_147_483_648.0)),
            Samples::Unsigned => out.extend(d.iter().map(|b| (*b as f32 - 128.0) / 128.0)),
            Samples::Float if self.bits == 32 => out.extend(d.as_chunks::<4>().0.iter().map(|b| finite(if self.big_endian { f32::from_be_bytes(*b) } else { f32::from_le_bytes(*b) }))),
            Samples::Float => out.extend(d.as_chunks::<8>().0.iter().map(|b| finite(if self.big_endian { f64::from_be_bytes(*b) } else { f64::from_le_bytes(*b) } as f32))),
            Samples::ALaw => out.extend(d.iter().map(|b| alaw(*b) as f32 / 32768.0)),
            Samples::MuLaw => out.extend(d.iter().map(|b| mulaw(*b) as f32 / 32768.0)),
        }
    }
}

fn finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// G.711 A-law, as 16 bits.
fn alaw(b: u8) -> i16 {
    let b = b ^ 0x55;
    let (e, m) = ((b >> 4) & 7, (b & 15) as i16);
    let v = if e == 0 { (m << 4) + 8 } else { ((m << 4) + 0x108) << (e - 1) };
    if b & 0x80 != 0 { v } else { -v }
}

/// G.711 mu-law, as 16 bits.
fn mulaw(b: u8) -> i16 {
    let b = !b;
    let v = ((((b & 15) as i16) << 3) + 0x84) << ((b >> 4) & 7);
    if b & 0x80 != 0 { 0x84 - v } else { v - 0x84 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_way_of_writing_samples() {
        let get = |s, bits, be, d: &[u8]| {
            let mut out = Vec::new();
            Format::new(s, bits, be, 1).unwrap().decode(d, &mut out);
            out
        };
        assert_eq!(get(Samples::Signed, 16, false, &[0, 0x40, 0, 0x80, 9]), [0.5, -1.0]);
        assert_eq!(get(Samples::Signed, 16, true, &[0x40, 0, 0x80, 0]), [0.5, -1.0]);
        assert_eq!(get(Samples::Signed, 24, false, &[0, 0, 0x40]), [0.5]);
        assert_eq!(get(Samples::Signed, 24, true, &[0xC0, 0, 0]), [-0.5]);
        assert_eq!(get(Samples::Signed, 32, true, &[0x40, 0, 0, 0]), [0.5]);
        assert_eq!(get(Samples::Signed, 8, false, &[0x40]), [0.5]);
        assert_eq!(get(Samples::Unsigned, 8, false, &[128, 0, 192]), [0.0, -1.0, 0.5]);
        assert_eq!(get(Samples::Float, 32, true, &0.25f32.to_be_bytes()), [0.25]);
        assert_eq!(get(Samples::Float, 64, false, &0.25f64.to_le_bytes()), [0.25]);
        // The ends of the G.711 scales and their quietest values.
        assert_eq!((alaw(0xAA), alaw(0x2A), alaw(0xD5), alaw(0x55)), (32256, -32256, 8, -8));
        assert_eq!((mulaw(0x80), mulaw(0x00), mulaw(0xFF), mulaw(0x7F)), (32124, -32124, 0, 0));
        assert!(Format::new(Samples::Signed, 12, false, 2).is_none() && Format::new(Samples::Signed, 16, false, 0).is_none());
    }
}
