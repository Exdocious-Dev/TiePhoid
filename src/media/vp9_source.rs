// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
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
    /// A picture with its own transparency: the alpha frames' decoder (their
    /// luma is the alpha, handed out as a fourth plane).
    alpha: Option<Vp9Decoder>,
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
        let alpha = st.alpha.then(Vp9Decoder::new);
        Ok(Vp9Source { dmx, dec: Vp9Decoder::new(), alpha, stream, ready: VecDeque::new(), need_key: true, eof: false })
    }

    /// Go to the key frame at or before `t` (decoding restarts there).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.dec = Vp9Decoder::new();
        if self.alpha.is_some() {
            self.alpha = Some(Vp9Decoder::new());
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
                        if !Vp9Decoder::is_key_frame(&p.data) {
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
        let fsz = w * h * 2 + (w / 2) * (h / 2) * 2;
        let mut src = super::Vp9Source::open(std::path::Path::new(&f), v.index).unwrap();
        let mut n = 0;
        while (n + 1) * fsz <= refd.len() {
            let (_, fr) = src.next().unwrap().expect("a frame");
            assert_eq!(fr.planes.len(), 4, "with its alpha plane");
            let rf = &refd[n * fsz..(n + 1) * fsz];
            let mut off = 0;
            for (k, (pw, ph)) in [(w, h), (w / 2, h / 2), (w / 2, h / 2), (w, h)].into_iter().enumerate() {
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
