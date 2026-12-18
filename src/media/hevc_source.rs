// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC video with Tiephoid's own decoder, frame by frame in display order:
//! the fallback when the PC has no HEVC decoder (Windows without the HEVC
//! Video Extension or a graphics card that decodes it, Linux). Same shape as
//! the hardware reader and Av1Source: seek, then next frame.

use super::av1_decode::{Frame, Plane};
use super::hevc::{parse_hvcc, split_nals};
use super::hevc_dec::HevcDecoder;
use std::path::Path;

pub struct HevcSource {
    dmx: Box<dyn super::Demuxer>,
    stream: usize,
    nal_len: usize,
    param_nals: Vec<Vec<u8>>,
    dec: HevcDecoder,
    /// Times of the pictures handed to the decoder, in decoding order.
    times: std::collections::VecDeque<f64>,
    /// Decoded, waiting for display order.
    held: Vec<(f64, Frame)>,
    eof: bool,
}

/// A decoded picture, cropped, as Tiephoid's planar frame (grey pictures
/// get neutral 4:2:0 chroma).
pub fn to_frame(p: &super::hevc_ctu::Picture) -> Frame {
    let mut planes: Vec<Plane> = (0..p.comps())
        .map(|c| {
            let (w, h, mut data) = p.cropped(c);
            // Chroma at another depth than luma (range extension): brought to luma's.
            if c > 0 && p.bit_depth_c != p.bit_depth {
                for v in data.iter_mut() {
                    *v = if p.bit_depth > p.bit_depth_c { *v << (p.bit_depth - p.bit_depth_c) } else { *v >> (p.bit_depth_c - p.bit_depth) };
                }
            }
            Plane { data, stride: w, width: w, height: h }
        })
        .collect();
    let (width, height) = (planes[0].width, planes[0].height);
    if p.fmt == 0 {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        for _ in 0..2 {
            planes.push(Plane { data: vec![1 << (p.bit_depth - 1); cw * ch], stride: cw, width: cw, height: ch });
        }
    }
    let (sx, sy) = super::hevc_ctu::chroma_shift(p.fmt.max(1));
    Frame { planes, width, height, bit_depth: p.bit_depth as u8, sub_x: sx == 1, sub_y: sy == 1 }
}

impl HevcSource {
    pub fn open(path: &Path, stream: usize) -> Result<HevcSource, String> {
        let dmx = super::open(path).map_err(|e| e.to_string())?;
        let st = dmx.info().streams.get(stream).ok_or("no such stream")?;
        if st.codec != super::Codec::Hevc {
            return Err("not an HEVC stream".into());
        }
        let (nal_len, param_nals) = parse_hvcc(&st.extradata)?;
        let mut s = HevcSource { dmx, stream, nal_len, param_nals, dec: HevcDecoder::default(), times: Default::default(), held: Vec::new(), eof: false };
        s.reset()?;
        Ok(s)
    }

    fn reset(&mut self) -> Result<(), String> {
        self.dec = HevcDecoder::default();
        for n in &self.param_nals {
            self.dec.decode_nal(n)?;
        }
        self.times.clear();
        self.held.clear();
        self.eof = false;
        Ok(())
    }

    /// Go to the key frame at or before `t` (decoding restarts there).
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.reset()
    }

    /// Pictures that may still come out before the earliest held one.
    fn reorder_depth(&self) -> usize {
        self.dec.ps.sps.values().map(|s| s.max_num_reorder as usize).max().unwrap_or(4)
    }

    fn take(&mut self, done: super::hevc_dec::Decoded) {
        let t = self.times.pop_front().unwrap_or(0.0);
        // (A picture the stream doesn't show still had its time.)
        if done.output {
            self.held.push((t, to_frame(&done.pic)));
        }
    }

    /// The next frame in display order and its time, None at the end.
    pub fn next(&mut self) -> Result<Option<(f64, Frame)>, String> {
        loop {
            let ready = if self.eof { !self.held.is_empty() } else { self.held.len() > self.reorder_depth() };
            if ready {
                let i = (0..self.held.len()).min_by(|&a, &b| self.held[a].0.total_cmp(&self.held[b].0)).unwrap_or(0);
                return Ok(Some(self.held.remove(i)));
            }
            if self.eof {
                return Ok(None);
            }
            match self.dmx.next_packet().map_err(|e| e.to_string())? {
                Some(p) if p.stream == self.stream => {
                    let before = self.dec.pictures_started();
                    for nal in split_nals(&p.data, self.nal_len) {
                        if let Some(d) = self.dec.decode_nal(nal)? {
                            self.take(d);
                        }
                    }
                    // A picture that was skipped (RASL after a seek) has no time to keep.
                    if self.dec.pictures_started() > before {
                        self.times.push_back(p.pts);
                    }
                }
                Some(_) => {}
                None => {
                    for d in self.dec.flush() {
                        self.take(d);
                    }
                    self.eof = true;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// TIEPHOID_HEVC_MP4=<mp4/mkv> TIEPHOID_HEVC_MP4_REF=<ffmpeg raw yuv of it, in
    /// its own format (16-bit little-endian samples above 8 bits)>: every
    /// frame in display order, and again after a seek, matches the reference.
    #[test]
    fn container_frames_match_the_reference() {
        let (Ok(f), Ok(rf)) = (std::env::var("TIEPHOID_HEVC_MP4"), std::env::var("TIEPHOID_HEVC_MP4_REF")) else { return };
        let path = std::path::Path::new(&f);
        let info = crate::media::probe(path).unwrap();
        let v = info.video().unwrap().clone();
        let reference = std::fs::read(rf).unwrap();
        let mut src = super::HevcSource::open(path, v.index).unwrap();
        let bytes = |fr: &super::Frame| if fr.bit_depth > 8 { 2 } else { 1 };
        let frame_bytes = |fr: &super::Frame| fr.planes.iter().map(|p| p.width * p.height).sum::<usize>() * bytes(fr);
        let same = |fr: &super::Frame, k: usize| -> bool {
            let n = frame_bytes(fr);
            let r = &reference[k * n..(k + 1) * n];
            let mine: Vec<u8> = fr.planes.iter().flat_map(|p| p.data.iter().flat_map(|&x| if bytes(fr) == 2 { x.to_le_bytes().to_vec() } else { vec![x as u8] })).collect();
            mine == r
        };
        let t0 = std::time::Instant::now();
        let mut times = Vec::new();
        let mut k = 0;
        while let Some((t, fr)) = src.next().unwrap() {
            assert!(same(&fr, k), "frame {k} at {t:.3} differs");
            times.push(t);
            k += 1;
        }
        eprintln!("{k} frames in display order in {:?}", t0.elapsed());
        assert!(times.windows(2).all(|w| w[1] > w[0]), "times rise");
        assert_eq!(k * frame_bytes(&{ let mut s2 = super::HevcSource::open(path, v.index).unwrap(); s2.next().unwrap().unwrap().1 }), reference.len());
        // Seek into the middle: frames from the key frame on come out right (leading pictures skipped).
        let mid = times[times.len() / 2];
        src.seek(mid).unwrap();
        let (t, fr) = src.next().unwrap().unwrap();
        let idx = times.iter().position(|&x| (x - t).abs() < 1e-6).expect("a known time");
        assert!(same(&fr, idx), "first frame after the seek ({t:.3})");
        let (t2, fr2) = src.next().unwrap().unwrap();
        let idx2 = times.iter().position(|&x| (x - t2).abs() < 1e-6).unwrap();
        assert!(same(&fr2, idx2));
        eprintln!("seek to {mid:.3}: resumed at {t:.3} then {t2:.3}, exact");
    }
}
