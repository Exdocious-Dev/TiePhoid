// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! VP9 and VP8 video with Tiephoid's own decoders, frame by frame in display
//! order: for VP9 the fallback when the PC has no decoder for it (no graphics
//! card that decodes it, Linux). Same shape as the hardware reader and Av1Source: seek, then
//! next frame.

use super::av1_decode::Frame;
use super::vp8::Vp8Decoder;
use super::vp9::Vp9Decoder;
use super::Codec;
use std::collections::VecDeque;
use std::path::Path;

enum Dec {
    Vp9(Box<Vp9Decoder>),
    Vp8(Box<Vp8Decoder>),
}

impl Dec {
    fn new(c: Codec) -> Dec {
        if c == Codec::Vp8 { Dec::Vp8(Box::default()) } else { Dec::Vp9(Box::default()) }
    }
    fn is_key_frame(&self, d: &[u8]) -> bool {
        match self {
            Dec::Vp9(_) => Vp9Decoder::is_key_frame(d),
            Dec::Vp8(_) => Vp8Decoder::is_key_frame(d),
        }
    }
    fn decode(&mut self, d: &[u8]) -> Result<Vec<Frame>, String> {
        match self {
            Dec::Vp9(v) => v.decode(d),
            Dec::Vp8(v) => Ok(v.decode(d)?.into_iter().collect()),
        }
    }
}

pub struct Vp9Source {
    dmx: Box<dyn super::Demuxer>,
    codec: Codec,
    dec: Dec,
    /// A picture with its own transparency: the alpha frames' decoder (their
    /// luma is the alpha, handed out as a fourth plane).
    alpha: Option<Dec>,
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
        let codec = st.codec;
        if !matches!(codec, Codec::Vp9 | Codec::Vp8) {
            return Err("not a VP9 or VP8 stream".into());
        }
        let alpha = st.alpha.then(|| Dec::new(codec));
        Ok(Vp9Source { dmx, codec, dec: Dec::new(codec), alpha, stream, ready: VecDeque::new(), need_key: true, eof: false })
    }

    /// Go to the key frame at or before `t` (decoding restarts there).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.dec = Dec::new(self.codec);
        if self.alpha.is_some() {
            self.alpha = Some(Dec::new(self.codec));
        }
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
                        if !self.dec.is_key_frame(&p.data) {
                            continue;
                        }
                        self.need_key = false;
                    }
                    let mut frames = self.dec.decode(&p.data)?;
                    if let Some(ad) = self.alpha.as_mut() {
                        // Its alpha (fully solid where the block has none or it fails).
                        let alphas = p.alpha.as_deref().map(|a| ad.decode(a).unwrap_or_default()).unwrap_or_default();
                        for (k, f) in frames.iter_mut().enumerate() {
                            let full = (1u16 << f.bit_depth) - 1;
                            let plane = match alphas.get(k).and_then(|a| a.planes.first()) {
                                Some(ap) if ap.width >= f.width && ap.height >= f.height => {
                                    let mut ap = ap.clone();
                                    // (An 8-bit alpha beside a deeper picture: to its depth.)
                                    let shift = f.bit_depth.saturating_sub(alphas[k].bit_depth);
                                    if shift > 0 {
                                        ap.data.iter_mut().for_each(|v| *v <<= shift);
                                    }
                                    ap
                                }
                                _ => super::av1_decode::Plane { data: vec![full; f.width * f.height], stride: f.width, width: f.width, height: f.height },
                            };
                            f.planes.truncate(3);
                            f.planes.push(plane);
                        }
                    }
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

#[cfg(test)]
mod tests {
    /// A WebM with transparency (AlphaMode 1): picture and alpha both match
    /// the reference decoder. TIEPHOID_VP9_ALPHA_FILE=<file.webm> with
    /// TIEPHOID_VP9_ALPHA_REF=<raw yuva420p> from `ffmpeg -c:v libvpx-vp9`
    /// (the default decoder may fill opaque alpha and is not a valid oracle).
    #[test]
    fn webm_alpha_matches_the_reference() {
        let (Ok(f), Ok(r)) = (std::env::var("TIEPHOID_VP9_ALPHA_FILE"), std::env::var("TIEPHOID_VP9_ALPHA_REF")) else { return };
        let info = crate::media::probe(std::path::Path::new(&f)).unwrap();
        let v = info.video().unwrap();
        assert!(v.alpha, "AlphaMode read");
        let (w, h) = (v.width as usize, v.height as usize);
        let refd = std::fs::read(&r).unwrap();
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let fsz = w * h * 2 + cw * ch * 2;
        let mut src = super::Vp9Source::open(std::path::Path::new(&f), v.index).unwrap();
        let mut n = 0;
        while (n + 1) * fsz <= refd.len() {
            let (_, fr) = src.next().unwrap().expect("a frame");
            assert_eq!(fr.planes.len(), 4, "with its alpha plane");
            let rf = &refd[n * fsz..(n + 1) * fsz];
            let mut off = 0;
            for (k, (pw, ph)) in [(w, h), (cw, ch), (cw, ch), (w, h)].into_iter().enumerate() {
                let p = &fr.planes[k];
                let mut diff = 0usize;
                for y in 0..ph {
                    for x in 0..pw {
                        diff += (p.data[y * p.stride + x] as u8 != rf[off + y * pw + x]) as usize;
                    }
                }
                assert_eq!(diff, 0, "frame {n} plane {k}: {diff} samples differ");
                off += pw * ph;
            }
            n += 1;
        }
        assert!(n > 0);
        eprintln!("{n} frames with alpha match");
    }

}
