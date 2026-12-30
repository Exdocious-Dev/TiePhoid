// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Core Audio Format files (.caf), from Apple's published description of the
//! format: uncompressed and Apple Lossless sound.

use super::{alac, err, pcm, Result};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub enum Sound {
    Pcm(pcm::Format),
    Alac(alac::Config),
}

pub struct Caf {
    pub rate: u32,
    pub channels: u16,
    /// Samples a channel.
    pub frames: u64,
    pub sound: Sound,
    /// Where the sound's bytes are, and how many.
    data: (u64, u64),
    /// Each packet's bytes (Apple Lossless).
    packets: Vec<u32>,
    /// Samples to leave out at the start.
    skip: u64,
}

pub fn is_caf(head: &[u8]) -> bool {
    head.starts_with(b"caff\0\x01")
}

/// The file's description; None where it holds another kind of sound.
pub fn open(path: &Path) -> Result<Option<Caf>> {
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut at = 8;
    let (mut desc, mut cookie, mut table, mut data) = (None, Vec::new(), Vec::new(), None);
    while at + 12 <= len {
        f.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 12];
        f.read_exact(&mut h)?;
        let size = i64::from_be_bytes([h[4], h[5], h[6], h[7], h[8], h[9], h[10], h[11]]);
        let left = len - at - 12;
        // (-1: the sound goes on to the end of the file.)
        let size = if size < 0 { left } else { (size as u64).min(left) };
        let mut body = |most: u64| -> Result<Vec<u8>> {
            let mut b = vec![0; size.min(most) as usize];
            f.read_exact(&mut b)?;
            Ok(b)
        };
        match &h[..4] {
            b"desc" => desc = Some(body(32)?).filter(|b| b.len() == 32),
            b"kuki" => cookie = body(1 << 16)?,
            b"pakt" => table = body(1 << 28)?,
            b"data" if size > 4 => data = Some((at + 16, size - 4)),
            _ => {}
        }
        at += 12 + size;
    }
    let (Some(d), Some(data)) = (desc, data) else { return err("CAF: no sound in it") };
    let word = |o: usize| u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
    let rate = f64::from_be_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]);
    if !(1.0..=1e6).contains(&rate) {
        return err("CAF: a wrong sample rate");
    }
    let (flags, channels, bits) = (word(12), word(24).min(255) as u16, word(28).min(255) as u16);
    let mut c = Caf { rate: rate as u32, channels, frames: 0, sound: Sound::Pcm(pcm::Format { samples: pcm::Samples::Signed, bits: 16, big_endian: true, channels }), data, packets: Vec::new(), skip: 0 };
    let kind = match &d[8..12] {
        b"lpcm" => pcm::Format::new(if flags & 1 != 0 { pcm::Samples::Float } else { pcm::Samples::Signed }, bits, flags & 2 == 0, channels),
        b"ulaw" => pcm::Format::new(pcm::Samples::MuLaw, 8, true, channels),
        b"alaw" => pcm::Format::new(pcm::Samples::ALaw, 8, true, channels),
        b"alac" => {
            let Some(a) = alac::Config::parse(&cookie).filter(|a| a.channels as u16 == channels) else { return err("CAF: Apple Lossless without its details") };
            c.sound = Sound::Alac(a);
            let field = |o: usize| table.get(o..o + 8).map_or(0, |b| i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]).max(0) as u64);
            let count = field(0);
            c.frames = field(8);
            c.skip = table.get(16..20).map_or(0, |b| i32::from_be_bytes([b[0], b[1], b[2], b[3]]).max(0) as u64);
            // Sizes seven bits a byte, the top bit set on all but the last.
            let (mut v, mut left) = (0u32, data.1);
            for b in table.iter().skip(24) {
                v = v << 7 | (b & 0x7F) as u32;
                if b & 0x80 == 0 {
                    if c.packets.len() as u64 == count || v as u64 > left {
                        break;
                    }
                    left -= v as u64;
                    c.packets.push(v);
                    v = 0;
                }
            }
            if c.packets.is_empty() {
                return err("CAF: no list of packets");
            }
            c.frames = c.frames.min(c.packets.len() as u64 * a.frame_length as u64);
            return Ok(Some(c));
        }
        _ => return Ok(None),
    };
    let Some(k) = kind else { return Ok(None) };
    c.frames = data.1 / k.frame_bytes().max(1) as u64;
    c.sound = Sound::Pcm(k);
    Ok(Some(c))
}

impl Caf {
    /// All of it: interleaved samples.
    pub fn decode(&self, path: &Path, progress: &dyn Fn(f64)) -> Result<Vec<f32>> {
        let mut f = std::io::BufReader::with_capacity(1 << 18, std::fs::File::open(path)?);
        f.seek(SeekFrom::Start(self.data.0))?;
        let mut out = Vec::new();
        match &self.sound {
            Sound::Pcm(k) => {
                let mut left = self.data.1 / k.frame_bytes().max(1) as u64;
                let mut b = Vec::new();
                while left > 0 {
                    let n = left.min(1 << 16);
                    b.resize(n as usize * k.frame_bytes(), 0);
                    f.read_exact(&mut b)?;
                    k.decode(&b, &mut out);
                    left -= n;
                    progress(1.0 - left as f64 / self.frames.max(1) as f64);
                }
            }
            Sound::Alac(a) => {
                let mut d = alac::Decoder::new(*a);
                let mut b = Vec::new();
                for (i, n) in self.packets.iter().enumerate() {
                    b.resize(*n as usize, 0);
                    f.read_exact(&mut b)?;
                    let from = out.len();
                    if d.decode(&b, &mut out).is_err() {
                        // A damaged packet becomes silence.
                        out.truncate(from);
                        out.resize(from + a.packet_samples(&b) * a.channels as usize, 0.0);
                    }
                    progress((i + 1) as f64 / self.packets.len() as f64);
                }
                let ch = a.channels as usize;
                out.drain(..(self.skip as usize * ch).min(out.len()));
                out.truncate(self.frames as usize * ch);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Damaged files are refused or read, never more.
    #[test]
    fn damaged_files_never_panic() {
        let d = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/alac.caf")).unwrap();
        let p = std::env::temp_dir().join(format!("tiephoid-caf-{}.caf", std::process::id()));
        let mut seed = 5u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize
        };
        for _ in 0..200 {
            let mut m = d.clone();
            for _ in 0..1 + next() % 6 {
                let i = if next() % 3 == 0 { next() % m.len() } else { next() % 200 };
                m[i] = next() as u8;
            }
            m.truncate(d.len() - if next() % 4 == 0 { next() % d.len() } else { 0 });
            std::fs::write(&p, &m).unwrap();
            if let Ok(Some(c)) = open(&p) {
                let _ = c.decode(&p, &|_| ());
            }
        }
        let _ = std::fs::remove_file(&p);
    }
}
