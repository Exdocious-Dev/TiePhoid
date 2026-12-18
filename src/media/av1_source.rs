// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! AV1 video with Tiephoid's own decoder, frame by frame in display order:
//! the fallback when the operating system has no AV1 decoder (Windows
//! without the AV1 Video Extension, Linux). Same shape as the hardware
//! reader: seek, then next frame.

use super::av1::SequenceHeader;
use super::av1_decode::{Av1Decoder, Frame, Shown};
use std::collections::VecDeque;
use std::path::Path;

pub struct Av1Source {
    dmx: Box<dyn super::Demuxer>,
    seq: SequenceHeader,
    dec: Av1Decoder,
    stream: usize,
    /// Frames to show in order: decoded, or still decoding on their own thread.
    ready: VecDeque<(f64, Shown)>,
    eof: bool,
}

impl Av1Source {
    pub fn open(path: &Path, stream: usize) -> Result<Av1Source, String> {
        let dmx = super::open(path).map_err(|e| e.to_string())?;
        let st = dmx.info().streams.get(stream).ok_or("no such stream")?;
        let seq = st.av1.clone().ok_or("not an AV1 stream")?;
        Ok(Av1Source { dmx, dec: Av1Decoder::new(seq.clone()), seq, stream, ready: VecDeque::new(), eof: false })
    }

    /// Go to the key frame at or before `t` (decoding restarts there).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.dec = Av1Decoder::new(self.seq.clone());
        self.ready.clear();
        self.eof = false;
        Ok(())
    }

    /// The next shown frame and its time, None at the end. While the next one
    /// is still decoding on its own thread, the following ones are decoded
    /// meanwhile (up to a few ahead).
    pub fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        const AHEAD: usize = 8;
        loop {
            let take = self.ready.front().is_some_and(|f| f.1.is_ready()) || self.ready.len() >= AHEAD || (self.eof && !self.ready.is_empty());
            if take {
                let (t, f) = self.ready.pop_front().expect("checked above");
                let f = f.wait()?;
                let mut f = std::sync::Arc::try_unwrap(f).unwrap_or_else(|a| (*a).clone());
                if f.planes.len() == 1 {
                    // Monochrome: neutral 4:2:0 chroma, so the frame reads like any other.
                    let (cw, ch) = (f.width.div_ceil(2), f.height.div_ceil(2));
                    let mid = 1u16 << (f.bit_depth - 1);
                    for _ in 0..2 {
                        f.planes.push(super::av1_decode::Plane { data: vec![mid; cw * ch], stride: cw, width: cw, height: ch });
                    }
                    (f.sub_x, f.sub_y) = (true, true);
                }
                return Ok(Some((t, f)));
            }
            if self.eof {
                return Ok(None);
            }
            match self.dmx.next_packet().map_err(|e| e.to_string())? {
                Some(p) if p.stream == self.stream => {
                    let frames = self.dec.decode_tu_async(&p.data)?;
                    let n = frames.len().max(1) as f64;
                    for (k, f) in frames.into_iter().enumerate() {
                        // A temporal unit normally shows one frame (at the packet's time).
                        self.ready.push_back((p.pts + k as f64 * p.dur.max(0.0) / n, f));
                    }
                }
                Some(_) => {}
                None => self.eof = true,
            }
        }
    }
}
