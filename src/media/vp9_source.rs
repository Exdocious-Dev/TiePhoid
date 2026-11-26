//! VP9 video with Tiephoid's own decoder, frame by frame in display order:
//! the fallback when the PC has no VP9 decoder (no graphics card that decodes
//! it, Linux). Same shape as the hardware reader and Av1Source: seek, then
//! next frame.

use super::av1_decode::Frame;
use super::vp9::Vp9Decoder;
use std::collections::VecDeque;
use std::path::Path;

pub struct Vp9Source {
    dmx: Box<dyn super::Demuxer>,
    dec: Vp9Decoder,
    stream: usize,
    /// Decoded frames waiting to be handed out, with their times.
    ready: VecDeque<(f64, Frame)>,
    /// After opening or seeking: packets are skipped up to a key frame.
    need_key: bool,
    eof: bool,
}

impl Vp9Source {
    pub fn open(path: &Path, stream: usize) -> Result<Vp9Source, String> {
        let dmx = super::open(path).map_err(|e| e.to_string())?;
        let st = dmx.info().streams.get(stream).ok_or("no such stream")?;
        if st.codec != super::Codec::Vp9 {
            return Err("not a VP9 stream".into());
        }
        Ok(Vp9Source { dmx, dec: Vp9Decoder::new(), stream, ready: VecDeque::new(), need_key: true, eof: false })
    }

    /// Go to the key frame at or before `t` (decoding restarts there).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.dec = Vp9Decoder::new();
        self.ready.clear();
        self.need_key = true;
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
                    if self.need_key {
                        if !Vp9Decoder::is_key_frame(&p.data) {
                            continue;
                        }
                        self.need_key = false;
                    }
                    let frames = self.dec.decode(&p.data)?;
                    let n = frames.len().max(1) as f64;
                    for (k, f) in frames.into_iter().enumerate() {
                        // A packet normally shows one frame (at the packet's time).
                        self.ready.push_back((p.pts + k as f64 * p.dur.max(0.0) / n, f));
                    }
                }
                Some(_) => {}
                None => self.eof = true,
            }
        }
    }
}
