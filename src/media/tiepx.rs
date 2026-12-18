// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Tiephoid proxy files (.tiepx): small edit copies of a video, one JPEG per
//! frame, so any frame decodes on its own (instant scrubbing).
//!
//! Layout (little-endian): "TPPX" version(u32) width(u32) height(u32)
//! fps(f64), then the frames' JPEG data back to back, then the index (for
//! each frame: offset u64, length u32, time f64), then the index's offset
//! (u64) and "TPPXEND!". A file without that ending was not finished.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 4] = b"TPPX";
const END: &[u8; 8] = b"TPPXEND!";
const HEADER: u64 = 4 + 4 + 4 + 4 + 8;

/// Writes a proxy file frame by frame.
pub struct Writer {
    f: std::io::BufWriter<std::fs::File>,
    pos: u64,
    index: Vec<(u64, u32, f64)>,
}

impl Writer {
    pub fn create(path: &Path, w: usize, h: usize, fps: f64) -> std::io::Result<Writer> {
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        f.write_all(MAGIC)?;
        f.write_all(&1u32.to_le_bytes())?;
        f.write_all(&(w as u32).to_le_bytes())?;
        f.write_all(&(h as u32).to_le_bytes())?;
        f.write_all(&fps.to_le_bytes())?;
        Ok(Writer { f, pos: HEADER, index: Vec::new() })
    }

    /// One frame (a JPEG) shown from time `t`.
    pub fn frame(&mut self, jpeg: &[u8], t: f64) -> std::io::Result<()> {
        self.f.write_all(jpeg)?;
        self.index.push((self.pos, jpeg.len() as u32, t));
        self.pos += jpeg.len() as u64;
        Ok(())
    }

    pub fn finish(mut self) -> std::io::Result<()> {
        let at = self.pos;
        for (o, l, t) in &self.index {
            self.f.write_all(&o.to_le_bytes())?;
            self.f.write_all(&l.to_le_bytes())?;
            self.f.write_all(&t.to_le_bytes())?;
        }
        self.f.write_all(&at.to_le_bytes())?;
        self.f.write_all(END)?;
        self.f.flush()
    }
}

/// A finished proxy file's header and index.
pub struct Info {
    pub width: usize,
    pub height: usize,
    pub fps: f64,
    /// Each frame: (offset, length, time).
    pub frames: Vec<(u64, u32, f64)>,
}

pub fn read_info(path: &Path) -> std::io::Result<Info> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let mut f = std::fs::File::open(path)?;
    let mut h = [0u8; HEADER as usize];
    f.read_exact(&mut h)?;
    if &h[..4] != MAGIC {
        return Err(bad("not a Tiephoid proxy"));
    }
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap_or([0; 4]));
    let (width, height) = (u32_at(&h, 8) as usize, u32_at(&h, 12) as usize);
    let fps = f64::from_le_bytes(h[16..24].try_into().unwrap_or([0; 8]));
    let len = f.seek(SeekFrom::End(0))?;
    if len < HEADER + 16 {
        return Err(bad("proxy not finished"));
    }
    f.seek(SeekFrom::End(-16))?;
    let mut tail = [0u8; 16];
    f.read_exact(&mut tail)?;
    if &tail[8..] != END {
        return Err(bad("proxy not finished"));
    }
    let at = u64::from_le_bytes(tail[..8].try_into().unwrap_or([0; 8]));
    if at < HEADER || at > len - 16 || (len - 16 - at) % 20 != 0 {
        return Err(bad("proxy index damaged"));
    }
    f.seek(SeekFrom::Start(at))?;
    let mut idx = vec![0u8; (len - 16 - at) as usize];
    f.read_exact(&mut idx)?;
    let frames = idx
        .as_chunks::<20>().0.iter()
        .map(|c| (u64::from_le_bytes(c[..8].try_into().unwrap_or([0; 8])), u32_at(c, 8), f64::from_le_bytes(c[12..20].try_into().unwrap_or([0; 8]))))
        .filter(|(o, l, _)| o + *l as u64 <= at)
        .collect();
    Ok(Info { width, height, fps, frames })
}

/// One frame's JPEG data.
pub fn read_frame(path: &Path, offset: u64, len: u32) -> std::io::Result<Vec<u8>> {
    let mut f = std::fs::File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut b = vec![0u8; len as usize];
    f.read_exact(&mut b)?;
    Ok(b)
}

pub fn is_proxy(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tiepx"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn writes_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("tiepx-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir); // a failure shows up when the file is created
        let p = dir.join("a.tiepx");
        let mut w = super::Writer::create(&p, 64, 32, 30.0).unwrap();
        w.frame(b"one", 0.0).unwrap();
        w.frame(b"second", 1.0 / 30.0).unwrap();
        // Not finished yet: refused.
        drop(w);
        assert!(super::read_info(&p).is_err(), "an unfinished proxy is not used");
        let mut w = super::Writer::create(&p, 64, 32, 30.0).unwrap();
        w.frame(b"one", 0.0).unwrap();
        w.frame(b"second", 1.0 / 30.0).unwrap();
        w.finish().unwrap();
        let i = super::read_info(&p).unwrap();
        assert_eq!((i.width, i.height, i.fps, i.frames.len()), (64, 32, 30.0, 2));
        let (o, l, t) = i.frames[1];
        assert_eq!(super::read_frame(&p, o, l).unwrap(), b"second");
        assert!((t - 1.0 / 30.0).abs() < 1e-12);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
