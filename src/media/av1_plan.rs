// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What a graphics card needs to decode each AV1 picture: Tiephoid's own
//! decoder reads the frame headers, finds the tiles and keeps the eight
//! reference slots; the card does the rest. Film grain is put on afterwards
//! by our own code (it isn't part of what later pictures refer to).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))] // (elsewhere only its tests use it)

use super::inter::setup_shear;
use super::{Frame, SequenceHeader};
use crate::media::av1::{obus, ObuType};
use crate::media::av1_frame::{tile_group, FilmGrain, FrameHeader, FrameType, HeaderParser};
use crate::media::bits::BitReader;

/// One tile: its place in the frame and its bytes in `PicPlan::data`.
pub struct Tile {
    pub row: usize,
    pub col: usize,
    pub at: usize,
    pub len: usize,
}

pub struct PicPlan {
    pub id: i32,
    pub h: Box<FrameHeader>,
    pub show: bool,
    pub seq: Box<SequenceHeader>,
    /// The frame's tile groups, one after the other.
    pub data: Vec<u8>,
    pub tiles: Vec<Tile>,
    /// The picture in each slot, before this one and after it.
    pub refs: [Option<i32>; 8],
    pub keep: [Option<i32>; 8],
    /// Whether each reference's global motion can be used for warping (by reference type).
    pub gm_valid: [bool; 8],
    pub grain: Option<Grain>,
}

/// Film grain to put on a shown picture.
pub struct Grain {
    params: Box<FilmGrain>,
    identity: bool,
}

impl Grain {
    fn of(h: &FrameHeader, seq: &SequenceHeader) -> Option<Grain> {
        let on = seq.film_grain_params_present && h.film_grain.apply_grain && !crate::media::light_decode();
        on.then(|| Grain { params: Box::new(h.film_grain.clone()), identity: seq.color.matrix_coefficients == 0 })
    }

    pub fn apply(&self, f: &Frame) -> Frame {
        crate::media::av1_grain::apply(f, &self.params, self.identity)
    }
}

/// One frame of a packet.
pub enum Step {
    Decode(Box<PicPlan>),
    /// Only show a picture decoded before.
    Show(i32, Option<Grain>),
}

impl Step {
    pub fn shown(&self) -> bool {
        match self {
            Step::Decode(p) => p.show,
            Step::Show(..) => true,
        }
    }
}

pub struct Planner {
    first: SequenceHeader,
    hp: HeaderParser,
    slots: [Option<i32>; 8],
    next_id: i32,
    /// A frame whose tiles haven't all come yet.
    pending: Option<Box<PicPlan>>,
}

impl Planner {
    pub fn new(seq: SequenceHeader) -> Planner {
        Planner { hp: HeaderParser::new(seq.clone()), first: seq, slots: [None; 8], next_id: 0, pending: None }
    }

    /// Forget everything (before decoding from another key frame).
    pub fn reset(&mut self) {
        self.hp = HeaderParser::new(self.first.clone());
        (self.slots, self.pending) = ([None; 8], None);
    }

    /// The frames in one packet, in order.
    pub fn packet(&mut self, data: &[u8]) -> Result<Vec<Step>, String> {
        let mut out = Vec::new();
        for o in obus(data) {
            match o.kind {
                ObuType::SequenceHeader => {
                    if let Some(s) = SequenceHeader::parse(o.payload) {
                        self.hp.seq = s;
                    }
                }
                ObuType::FrameHeader | ObuType::Frame => {
                    let mut r = BitReader::new(o.payload);
                    let h = self.hp.frame_header(&mut r)?;
                    if h.show_existing_frame {
                        let id = self.slots[h.frame_to_show_map_idx].ok_or("AV1: missing frame to show")?;
                        if h.frame_type == FrameType::Key {
                            self.slots = [Some(id); 8]; // (it refreshes every slot)
                        }
                        out.push(Step::Show(id, Grain::of(&h, &self.hp.seq)));
                        continue;
                    }
                    self.pending = Some(Box::new(self.start(h)?));
                    if o.kind == ObuType::Frame {
                        r.byte_align();
                        let tiles = o.payload.get(r.bit_pos() / 8..).ok_or("AV1: frame without tiles")?;
                        out.extend(self.tiles(tiles)?);
                    }
                }
                ObuType::TileGroup => out.extend(self.tiles(o.payload)?),
                _ => {}
            }
        }
        // Each quality layer comes as a shown picture: only the best, the last one, counts.
        if self.hp.seq.spatial_layers() {
            let mut left = out.iter().filter(|s| s.shown()).count();
            out.retain_mut(|s| {
                left -= s.shown() as usize;
                match s {
                    Step::Decode(p) => p.show &= left == 0,
                    Step::Show(..) => return left == 0,
                }
                true
            });
        }
        Ok(out)
    }

    /// A frame's header read: everything but its tiles.
    fn start(&mut self, h: FrameHeader) -> Result<PicPlan, String> {
        let seq = &self.hp.seq;
        if seq.profile != 0 || seq.color.mono_chrome || seq.color.bit_depth > 10 {
            return Err("AV1 that isn't 4:2:0 with 8 or 10 bits: Tiephoid's own decoder is used".into());
        }
        if !h.frame_type.is_intra() && h.ref_frame_idx.iter().any(|&i| self.slots[i].is_none()) {
            return Err("AV1: missing reference frame".into());
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1) & i32::MAX;
        Ok(PicPlan {
            id,
            grain: Grain::of(&h, seq),
            gm_valid: std::array::from_fn(|i| h.gm_type[i] < 2 || setup_shear(&h.gm_params[i]).0),
            show: h.show_frame,
            seq: Box::new(seq.clone()),
            h: Box::new(h),
            data: Vec::new(),
            tiles: Vec::new(),
            refs: self.slots,
            keep: self.slots,
        })
    }

    /// A group of the pending frame's tiles; the frame, once it has them all.
    fn tiles(&mut self, payload: &[u8]) -> Result<Option<Step>, String> {
        let Some(mut p) = self.pending.take() else { return Ok(None) };
        let (tiles, last) = tile_group(payload, &p.h)?;
        let at = p.data.len();
        p.data.extend_from_slice(payload);
        p.tiles.extend(tiles.into_iter().map(|(n, r)| Tile { row: n / p.h.tile.cols, col: n % p.h.tile.cols, at: at + r.start, len: r.len() }));
        if !last {
            self.pending = Some(p);
            return Ok(None);
        }
        if p.tiles.len() != p.h.tile.cols * p.h.tile.rows {
            return Err("AV1: a frame with tiles missing".into());
        }
        for i in (0..8).filter(|i| p.h.refresh_frame_flags >> i & 1 == 1) {
            self.slots[i] = Some(p.id);
        }
        p.keep = self.slots;
        self.hp.finish_frame(&p.h);
        Ok(Some(Step::Decode(p)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Av1Decoder;
    use super::*;

    fn packets() -> (SequenceHeader, Vec<Vec<u8>>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/av1.mkv");
        let mut dmx = crate::media::open(&path).unwrap();
        let v = dmx.info().video().unwrap().clone();
        let all = std::iter::from_fn(|| dmx.next_packet().unwrap());
        (v.av1.unwrap(), all.filter(|p| p.stream == v.index).map(|p| p.data.to_vec()).collect())
    }

    /// The small AV1 file's frames: as many shown as the decoder shows, every
    /// reference one that was decoded before, every tile inside the data.
    #[test]
    fn plans_follow_the_decoder() {
        let (seq, packets) = packets();
        let (mut plan, mut own) = (Planner::new(seq.clone()), Av1Decoder::new(seq));
        let (mut n, mut inter) = (0, 0);
        for data in &packets {
            let steps = plan.packet(data).unwrap();
            let shown = steps.iter().filter(|s| s.shown()).count();
            assert_eq!(shown, own.decode_tu(data).unwrap().len());
            for s in steps {
                let Step::Decode(p) = s else { continue };
                assert_eq!(p.id, n);
                assert!(p.tiles.iter().all(|t| t.len > 0 && t.at + t.len <= p.data.len()));
                if !p.h.frame_type.is_intra() {
                    assert!(p.h.ref_frame_idx.iter().all(|&i| p.refs[i].is_some_and(|r| r < n)));
                    inter += 1;
                }
                n += 1;
            }
        }
        assert!(n > 5 && inter > 0);
        plan.reset();
        assert!(plan.packet(&packets[1]).is_err(), "needs what came before");
    }

    /// A stream with two quality layers: one picture a packet, the last one.
    #[test]
    fn only_the_best_layer_is_shown() {
        let (seq, packets) = packets();
        let (mut own, mut whole, mut plan) = (Av1Decoder::new(seq.clone()), Av1Decoder::new(seq.clone()), Planner::new(seq));
        own.decode_tu(&packets[0]).unwrap();
        plan.packet(&packets[0]).unwrap();
        let all: Vec<_> = packets[..4].iter().flat_map(|p| whole.decode_tu(p).unwrap()).collect();
        let layers = packets[1..4].concat();
        assert!(packets[1..4].iter().all(|p| obus(p).iter().all(|o| o.kind != ObuType::SequenceHeader)));
        for hp in [&mut own.hp, &mut plan.hp] {
            hp.seq.operating_points[0].idc = 0x301;
        }
        let shown = own.decode_tu(&layers).unwrap();
        assert_eq!(shown.len(), 1);
        assert!(shown[0].to_yuv8() == all[all.len() - 1].to_yuv8());
        let steps = plan.packet(&layers).unwrap();
        assert_eq!(steps.iter().filter(|s| s.shown()).count(), 1);
        assert!(steps.iter().rposition(|s| s.shown()) >= steps.iter().rposition(|s| matches!(s, Step::Decode(p) if p.h.show_frame)));
    }

    #[test]
    fn unsuitable_or_damaged_streams_are_refused() {
        let (seq, packets) = packets();
        let changes: [fn(&mut SequenceHeader); 3] = [|s| s.profile = 1, |s| s.color.mono_chrome = true, |s| s.color.bit_depth = 12];
        for change in changes {
            let mut p = Planner::new(seq.clone());
            change(&mut p.hp.seq);
            let h = FrameHeader::default();
            assert!(p.start(h).is_err());
        }
        for n in 0..packets[0].len().min(200) {
            let _ = Planner::new(seq.clone()).packet(&packets[0][..n]); // (cut short: an error at most)
        }
    }

    /// Tiles in several groups are the same tiles; numbers out of range are refused.
    #[test]
    fn tile_groups_are_found() {
        let mut h = FrameHeader::default();
        (h.tile.cols, h.tile.rows, h.tile.cols_log2, h.tile.rows_log2, h.tile.tile_size_bytes) = (2, 2, 1, 1, 1);
        // All four at once: no numbers, then size - 1 before each but the last.
        let (t, last) = tile_group(&[0, 1, 7, 7, 0, 8, 2, 9, 9, 9, 5, 5], &h).unwrap();
        assert_eq!((t, last), (vec![(0, 2..4), (1, 5..6), (2, 7..10), (3, 10..12)], true));
        // 1 (numbers follow), first 01, last 10.
        let (t, last) = tile_group(&[0b1011_0000, 0, 8, 9, 9], &h).unwrap();
        assert_eq!((t, last), (vec![(1, 2..3), (2, 3..5)], false));
        assert!(tile_group(&[0b1110_0000, 0, 8, 9], &h).is_err(), "from 3 to 0");
        assert!(tile_group(&[0, 200, 7], &h).is_err());
        assert!(tile_group(&[], &h).is_err());
    }
}
