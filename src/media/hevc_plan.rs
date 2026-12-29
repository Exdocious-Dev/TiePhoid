// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! What a graphics card needs to decode each HEVC picture: Tiephoid's own
//! decoder reads the headers and keeps the picture order, the reference
//! picture sets and the lists; the card decodes the slices.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))] // (elsewhere only its tests use it)

use super::super::hevc::{nal_header, nut, parse_hvcc, parse_slice_header, rbsp_ep, split_nals, HResult, Pps, SliceHeader, SliceType, Sps};
use super::{DpbPic, HevcDecoder, Mark};

/// More than any slice header takes (440 entry points of 4 bytes, an extension of 256).
const HEADER_BYTES: usize = 8192;

/// A reference picture and which set of the current picture it is in.
pub struct Ref {
    pub id: i32,
    pub poc: i32,
    pub long: bool,
    pub before: bool,
    pub after: bool,
    pub long_now: bool,
}

pub struct SlicePlan {
    /// The NAL unit as it came.
    pub nal: Vec<u8>,
    pub sh: SliceHeader,
    /// Where its data starts, from the NAL unit's start with the emulation
    /// prevention bytes taken out, and how many of those are before it.
    pub data_offset: usize,
    pub removed: usize,
    /// Indices into `PicPlan::refs`.
    pub lists: [Vec<u8>; 2],
}

pub struct PicPlan {
    pub id: i32,
    pub poc: i32,
    /// Pictures whose showing is settled by now: shown, or dropped (by a later
    /// key frame, or never meant to be seen). At the end the rest are shown.
    pub settled: Vec<(i32, bool)>,
    pub sps: Sps,
    pub pps: Pps,
    pub refs: Vec<Ref>,
    pub slices: Vec<SlicePlan>,
}

/// Whether graphics cards' Main and Main 10 decoders take the stream.
pub fn check(sps: &Sps, pps: &Pps) -> HResult<()> {
    let own = |what: &str| Err(format!("{what}: Tiephoid's own decoder is used"));
    let r = &sps.rext;
    if sps.chroma_format_idc != 1 {
        return own("HEVC that isn't 4:2:0");
    }
    if sps.bit_depth != sps.bit_depth_c || !matches!(sps.bit_depth, 8 | 10) {
        return own("HEVC that is neither 8 nor 10-bit");
    }
    let tools = [r.ts_rotation, r.ts_context, r.implicit_rdpcm, r.explicit_rdpcm, r.extended_precision, r.intra_smoothing_off, r.high_precision_offsets, r.persistent_rice, r.bypass_alignment];
    if tools.contains(&true) || pps.cross_component_prediction || pps.chroma_qp_offset_list.is_some() || pps.log2_max_ts != 2 || pps.log2_sao_scale != [0, 0] {
        return own("HEVC with range extension tools");
    }
    // (The card's tables: 20 columns and 22 rows at most, as every level allows.)
    if pps.col_widths.len() > 20 || pps.row_heights.len() > 22 {
        return own("HEVC with more tiles than any level allows");
    }
    Ok(())
}

pub struct Planner {
    dec: HevcDecoder,
    nal_len: usize,
    params: Vec<Vec<u8>>,
}

impl Planner {
    pub fn new(hvcc: &[u8]) -> HResult<Planner> {
        let (nal_len, params) = parse_hvcc(hvcc)?;
        let mut p = Planner { dec: HevcDecoder::default(), nal_len, params };
        p.reset()?;
        Ok(p)
    }

    /// Forget everything but the file's own headers (before decoding from another key frame).
    pub fn reset(&mut self) -> HResult<()> {
        self.dec = HevcDecoder { headers_only: true, ..Default::default() };
        for n in &self.params {
            if nal_header(n).is_some_and(|h| h.1 == 0) {
                self.dec.ps.add(n)?;
            }
        }
        Ok(())
    }

    /// The picture in one packet; None without one, or for one that can't be
    /// decoded from here (it needs pictures from before the key frame).
    pub fn picture(&mut self, data: &[u8]) -> HResult<Option<PicPlan>> {
        let d = &mut self.dec;
        let mut pic: Option<PicPlan> = None;
        let mut sets = super::Sets::default();
        let mut output = true;
        for nal in split_nals(data, self.nal_len) {
            let Some((t, layer, tid)) = nal_header(nal) else { continue };
            // (Other layers, such as a second eye's view, are no part of the main picture.)
            if layer != 0 {
                continue;
            }
            match t {
                nut::VPS | nut::SPS | nut::PPS => d.ps.add(nal)?,
                nut::EOS => d.started = false,
                _ => {}
            }
            if t > nut::RSV_IRAP_23 {
                continue;
            }
            let (head, removed) = rbsp_ep(&nal[2..nal.len().min(HEADER_BYTES)]);
            let sh = parse_slice_header(&head, t, &d.ps.sps, &d.ps.pps, d.prev_sh.as_ref())?;
            if sh.first_in_pic {
                if pic.is_some() {
                    return Err("two HEVC pictures in one packet: Tiephoid's own decoder is used".into());
                }
                let pps = d.ps.pps.get(&sh.pps_id).ok_or("missing PPS")?.clone();
                let sps = d.ps.sps.get(&pps.sps_id).ok_or("missing SPS")?.clone();
                check(&sps, &pps)?;
                if let Some(s) = d.begin_picture(&sh, t, tid, &sps) {
                    if d.dpb.len() > 15 {
                        return Err("too many HEVC reference pictures".into());
                    }
                    (sets, output) = (s, sh.pic_output);
                    let refs = d.dpb.iter().enumerate();
                    let refs = refs.map(|(i, p)| Ref { id: p.id as i32, poc: p.poc, long: p.mark == Mark::Long, before: sets.before.contains(&i), after: sets.after.contains(&i), long_now: sets.long.contains(&i) });
                    pic = Some(PicPlan { id: d.next_id as i32, poc: sets.poc, settled: Vec::new(), refs: refs.collect(), slices: Vec::new(), sps, pps });
                }
            }
            if !d.skipping {
                let pic = pic.as_mut().ok_or("slice without a picture")?;
                if sh.pps_id != pic.pps.id {
                    return Err("HEVC slices with different picture headers: Tiephoid's own decoder is used".into());
                }
                let mut lists = [Vec::new(), Vec::new()];
                if sh.slice_type != SliceType::I {
                    lists = sets.lists(&sh)?.map(|l| l.into_iter().map(|(i, _)| i as u8).collect());
                }
                // A removed byte's place, less those removed before it: where it was among the bytes left.
                let removed = removed.iter().enumerate().take_while(|(k, at)| *at - k < sh.data_offset).count();
                pic.slices.push(SlicePlan { nal: nal.to_vec(), data_offset: 2 + sh.data_offset, removed, lists, sh: sh.clone() });
            }
            d.prev_sh = Some(sh);
        }
        if let Some(p) = &mut pic {
            let id = p.id as u32;
            d.dpb.push(DpbPic { pic: Default::default(), motion: Default::default(), poc: p.poc, id, mark: Mark::Short, w4: 0 });
            super::await_output(&mut d.pending, &mut d.fate, id, p.poc, output);
            d.bump_while_over(false);
            p.settled = d.fate.drain().map(|(id, shown)| (id as i32, shown)).collect();
        }
        Ok(pic)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The small HEVC file's pictures: order counts and references as in the
    /// decoder itself, slices and lists that make sense.
    #[test]
    fn plans_follow_the_decoder() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/hevc.mp4");
        let mut dmx = crate::media::open(&path).unwrap();
        let v = dmx.info().video().unwrap().clone();
        let mut plan = Planner::new(&v.extradata).unwrap();
        let mut own = HevcDecoder::default();
        let (nal_len, params) = parse_hvcc(&v.extradata).unwrap();
        params.iter().for_each(|p| assert!(own.decode_nal(p).unwrap().is_none()));
        let (mut n, mut inter, mut settled) = (0, 0, Vec::new());
        while let Some(p) = dmx.next_packet().unwrap() {
            if p.stream != v.index {
                continue;
            }
            let a = plan.picture(&p.data).unwrap().unwrap();
            for nal in split_nals(&p.data, nal_len) {
                let _ = own.decode_nal(nal).unwrap();
            }
            assert_eq!(a.poc, own.cur.as_ref().unwrap().sets.poc);
            assert_eq!(a.refs.iter().map(|r| r.poc).collect::<Vec<_>>(), own.dpb.iter().map(|p| p.poc).collect::<Vec<_>>());
            for s in &a.slices {
                assert!(s.nal.len() > s.data_offset + s.removed && s.data_offset > 3);
                assert_eq!(s.lists.each_ref().map(Vec::len), s.sh.num_ref_idx.map(|n| n as usize));
                assert!(s.lists.iter().flatten().all(|&i| a.refs[i as usize].before || a.refs[i as usize].after));
                inter += usize::from(!s.lists[0].is_empty());
            }
            assert_eq!(n == 0, a.refs.is_empty());
            settled.extend(a.settled);
            n += 1;
        }
        assert!(n > 5 && inter > 0);
        // (All but the last few, each once, and shown.)
        let ids: std::collections::HashSet<i32> = settled.iter().map(|s| s.0).collect();
        assert!(settled.iter().all(|s| s.1) && ids.len() == settled.len() && (n - 5..=n).contains(&ids.len()), "{settled:?} of {n}");
    }

    #[test]
    fn unsuitable_streams_are_refused() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/hevc.mp4");
        let v = crate::media::probe(&path).unwrap().video().unwrap().clone();
        let p = Planner::new(&v.extradata).unwrap();
        let (sps, pps) = (p.dec.ps.sps.values().next().unwrap(), p.dec.ps.pps.values().next().unwrap());
        assert!(check(sps, pps).is_ok());
        let with = |bit_depth, bit_depth_c, chroma_format_idc| check(&Sps { bit_depth, bit_depth_c, chroma_format_idc, ..sps.clone() }, pps);
        assert!(with(10, 10, 1).is_ok());
        assert!(with(12, 12, 1).is_err() && with(8, 10, 1).is_err() && with(8, 8, 2).is_err());
        assert!(check(sps, &Pps { log2_max_ts: 3, ..pps.clone() }).is_err());
    }
}
