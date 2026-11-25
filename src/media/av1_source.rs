//! AV1 video with Tiephoid's own decoder, frame by frame in display order:
//! the fallback when the operating system has no AV1 decoder (Windows
//! without the AV1 Video Extension, Linux). Same shape as the hardware
//! reader: seek, then next frame.

use super::av1::SequenceHeader;
use super::av1_decode::{Av1Decoder, Frame};
use std::collections::VecDeque;
use std::path::Path;

pub struct Av1Source {
    dmx: Box<dyn super::Demuxer>,
    seq: SequenceHeader,
    dec: Av1Decoder,
    stream: usize,
    ready: VecDeque<(f64, Frame)>,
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

    /// The next shown frame and its time, None at the end.
    pub fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        loop {
            if let Some(f) = self.ready.pop_front() {
                return Ok(Some(f));
            }
            if self.eof {
                return Ok(None);
            }
            match self.dmx.next_packet().map_err(|e| e.to_string())? {
                Some(p) if p.stream == self.stream => {
                    let frames = self.dec.decode_tu(&p.data)?;
                    let n = frames.len().max(1) as f64;
                    for (k, f) in frames.into_iter().enumerate() {
                        // A temporal unit normally shows one frame (at the packet's time).
                        self.ready.push_back((p.pts + k as f64 * p.dur.max(0.0) / n, (*f).clone()));
                    }
                }
                Some(_) => {}
                None => self.eof = true,
            }
        }
    }
}
