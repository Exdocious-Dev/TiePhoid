// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What a graphics card needs to decode each VP9 picture: Tiephoid's own
//! decoder reads the frame headers and keeps the eight reference slots; the
//! card does the rest (the probabilities and segment maps too).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))] // (elsewhere only its tests use it)

use super::{split_superframe, Hdr, Head, Pic, Vp9Decoder};
use std::sync::Arc;

pub struct PicPlan {
    pub id: i32,
    /// The frame as it came: both headers and the tiles.
    pub data: Vec<u8>,
    pub h: Box<Hdr>,
    pub profile: u8,
    /// The picture in each slot, before this one and after it.
    pub refs: [Option<i32>; 8],
    pub keep: [Option<i32>; 8],
}

/// One frame of a packet.
pub enum Step {
    Decode(PicPlan),
    /// Only show a picture decoded before.
    Show(i32),
}

#[cfg(test)]
impl Step {
    pub fn shown(&self) -> bool {
        match self {
            Step::Decode(p) => p.h.show_frame,
            Step::Show(_) => true,
        }
    }
}

#[derive(Default)]
pub struct Planner {
    dec: Vp9Decoder,
    slots: [Option<i32>; 8],
    next_id: i32,
}

impl Planner {
    /// Forget everything (before decoding from another key frame).
    pub fn reset(&mut self) {
        (self.dec, self.slots) = (Vp9Decoder::new(), [None; 8]);
    }

    /// The frames in one packet, in order.
    pub fn packet(&mut self, data: &[u8]) -> Result<Vec<Step>, String> {
        split_superframe(data).into_iter().map(|f| self.frame(f)).collect()
    }

    fn frame(&mut self, data: &[u8]) -> Result<Step, String> {
        let h = match self.dec.read_header(data)? {
            Head::Show(slot) => return Ok(Step::Show(self.slots[slot].ok_or("VP9: missing frame to show")?)),
            Head::Frame(h) => h,
        };
        let profile = data[0] >> 5 & 1 | data[0] >> 3 & 2; // (its low bit comes first)
        if (h.ssx, h.ssy) != (1, 1) || !matches!((profile, h.bit_depth), (0, 8) | (2, 10)) {
            return Err("VP9 that isn't 4:2:0 with 8 or 10 bits: Tiephoid's own decoder is used".into());
        }
        if h.header_size > u16::MAX as usize || h.head_len > u8::MAX as usize {
            return Err("VP9: headers too long".into());
        }
        let (id, refs) = (self.next_id, self.slots);
        self.next_id = self.next_id.wrapping_add(1) & i32::MAX;
        // (The size and format are all later headers ask of a reference.)
        let pic = Arc::new(Pic { planes: Default::default(), stride: [0; 3], width: h.width, height: h.height, ssx: h.ssx, ssy: h.ssy, bit_depth: h.bit_depth });
        for i in (0..8).filter(|i| h.refresh_flags >> i & 1 == 1) {
            self.slots[i] = Some(id);
            self.dec.refs[i] = Some(pic.clone());
        }
        Ok(Step::Decode(PicPlan { id, data: data.to_vec(), h, profile, refs, keep: self.slots }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packets() -> Vec<Vec<u8>> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/vp9.webm");
        let mut dmx = crate::media::open(&path).unwrap();
        let stream = dmx.info().video().unwrap().index;
        let all = std::iter::from_fn(|| dmx.next_packet().unwrap());
        all.filter(|p| p.stream == stream).map(|p| p.data.to_vec()).collect()
    }

    /// The small VP9 file's frames: as many shown as the decoder shows, every
    /// reference one that was decoded before, the sizes in the header right.
    #[test]
    fn plans_follow_the_decoder() {
        let (mut plan, mut own) = (Planner::default(), Vp9Decoder::new());
        let (mut n, mut inter) = (0, 0);
        for p in packets() {
            let steps = plan.packet(&p).unwrap();
            assert_eq!(steps.iter().filter(|s| s.shown()).count(), own.decode(&p).unwrap().len());
            for s in steps {
                let Step::Decode(p) = s else { continue };
                assert_eq!(p.id, n);
                assert!(p.h.head_len + p.h.header_size < p.data.len());
                assert_eq!((p.profile, p.h.width, p.h.height), (0, own.last_w, own.last_h));
                if !p.h.frame_is_intra {
                    assert!(p.h.ref_idx.iter().all(|&i| p.refs[i].is_some_and(|r| r < n)));
                    inter += 1;
                }
                n += 1;
            }
        }
        assert!(n > 5 && inter > 0);
        plan.reset();
        assert!(plan.packet(&packets()[1]).is_err(), "needs what came before");
    }

    #[test]
    fn unsuitable_streams_are_refused() {
        // A key frame's header with each profile: marker, profile, shown, sync code, then its own format.
        let key = packets().swap_remove(0);
        assert!(Planner::default().packet(&key).is_ok());
        let mut other = key.clone();
        other[0] |= 0x20; // profile 1: not 4:2:0
        assert!(Planner::default().packet(&other).is_err());
        for n in 0..key.len().min(40) {
            let _ = Planner::default().packet(&key[..n]); // (cut short: an error at most)
        }
    }
}
