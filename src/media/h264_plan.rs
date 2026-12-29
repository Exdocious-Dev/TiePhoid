// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! An H.264 picture described for a graphics card's decoder.
//!
//! The card turns slice data into samples; everything around that is the
//! caller's work: parameter sets, slice headers, picture order counts, the
//! reference lists and which pictures stay references. Tiephoid's decoder
//! already does all of it, so with `headers_only` it runs as usual up to the
//! slice data and hands over what it found instead of decoding.
//!
//! Progressive 8-bit 4:2:0 only; anything else is refused when opened, and
//! Tiephoid's own decoder takes it.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))] // (elsewhere only its tests use it)

use super::{parse_avcc, H264Decoder, HResult, Pps, RefPic, Sps, MAX_REFS};
use std::sync::Arc;

/// A picture used as a reference.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ref {
    pub id: i32,
    /// frame_num, or LongTermFrameIdx for a long-term reference.
    pub frame_idx: u32,
    pub poc: i32,
    pub long: bool,
}

pub struct SlicePlan {
    /// The NAL unit as it came (with its emulation prevention bytes).
    pub nal: Vec<u8>,
    /// Where the slice data starts: bits from the start of the NAL unit,
    /// counted without emulation prevention bytes.
    pub data_bit: usize,
    pub first_mb: usize,
    /// 0 P, 1 B, 2 I.
    pub slice_type: u32,
    pub direct_spatial: bool,
    pub num_ref: [usize; 2],
    pub cabac_init_idc: u8,
    pub qp_delta: i32,
    pub disable_deblock: u32,
    pub alpha_off: i32,
    pub beta_off: i32,
    pub lists: [Vec<Ref>; 2],
    /// Weights sent in the slice (explicit weighted prediction).
    pub weighted: bool,
    pub luma_denom: i32,
    pub chroma_denom: i32,
    pub lw: [[[i32; 2]; MAX_REFS]; 2],
    pub cw: [[[[i32; 2]; 2]; MAX_REFS]; 2],
}

pub struct PicPlan {
    pub id: i32,
    pub frame_num: u32,
    pub poc: i32,
    /// Later pictures may predict from it.
    pub is_ref: bool,
    pub sps: Sps,
    pub pps: Pps,
    /// Every reference picture held while this one decodes.
    pub refs: Vec<Ref>,
    pub slices: Vec<SlicePlan>,
    /// The references still held after this picture (itself included, if it is one).
    pub keep: Vec<i32>,
}

/// Can a graphics card take this stream? The reason if not.
pub fn check(sps: &Sps) -> HResult<()> {
    let no = |what: &str| Err(format!("{what} H.264: Tiephoid's own decoder is used"));
    match sps {
        s if s.chroma_format_idc != 1 => no("4:2:2 / 4:4:4"),
        s if s.bit_depth != 8 => no("10-bit"),
        s if !s.frame_mbs_only => no("interlaced"),
        // Baseline outside its constrained part has tools cards leave out.
        s if s.profile_idc == 66 && s.constraints & 0x40 == 0 => no("full Baseline"),
        s if !matches!(s.profile_idc, 66 | 77 | 100) => no("this profile of"),
        _ => Ok(()),
    }
}

/// Reads a stream's headers and describes each picture.
pub struct Planner {
    dec: H264Decoder,
}

impl Planner {
    pub fn new(avcc: &[u8]) -> HResult<Planner> {
        parse_avcc(avcc)?;
        let mut dec = H264Decoder::new(avcc)?;
        dec.headers_only = true;
        check(dec.active_sps().ok_or("H.264 has no SPS")?)?;
        Ok(Planner { dec })
    }

    pub fn sps(&self) -> Option<&Sps> {
        self.dec.active_sps()
    }

    /// Forget the references (before starting at another key frame).
    pub fn reset(&mut self) {
        self.dec.reset();
    }

    /// The picture in one access unit; None if there is none in it.
    pub fn picture(&mut self, data: &[u8]) -> HResult<Option<PicPlan>> {
        let d = &mut self.dec;
        d.cur = None;
        d.jobs.clear();
        let mut pic = None;
        d.read_nals(data, &mut pic)?;
        let Some(mut pic) = pic else { return Ok(None) };
        let cur = d.cur.take().ok_or("picture without slice header")?;
        check(&cur.sps)?;
        let jobs = std::mem::take(&mut d.jobs);
        let pps_id = jobs.first().ok_or("picture without slices")?.sent.0;
        if jobs.iter().any(|j| j.sent.0 != pps_id) {
            return Err("slices with different picture headers: Tiephoid's own decoder is used".into());
        }
        let long_idx = |id: i32| d.ltr.iter().find(|(_, q)| q.id == id).map(|(i, _)| *i);
        let to_ref = |r: &Arc<RefPic>| {
            let long = long_idx(r.id);
            Ref { id: r.id, frame_idx: long.unwrap_or(r.frame_num), poc: r.poc, long: long.is_some() }
        };
        let refs = d.dpb.iter().chain(d.ltr.iter().map(|(_, p)| p)).map(to_ref).collect();
        let pps = jobs[0].pps.clone();
        let slices = jobs
            .into_iter()
            .map(|j| {
                let s = &j.slice;
                SlicePlan {
                    data_bit: 8 + j.bitpos,
                    first_mb: s.first_mb,
                    slice_type: s.slice_type,
                    direct_spatial: s.direct_spatial,
                    num_ref: s.num_ref,
                    cabac_init_idc: j.model.saturating_sub(1) as u8,
                    qp_delta: s.qp - j.pps.pic_init_qp,
                    disable_deblock: s.disable_deblock,
                    alpha_off: s.alpha_off,
                    beta_off: s.beta_off,
                    lists: [s.lists[0].iter().map(to_ref).collect(), s.lists[1].iter().map(to_ref).collect()],
                    weighted: s.wmode == 1,
                    luma_denom: s.luma_denom,
                    chroma_denom: s.chroma_denom,
                    lw: s.lw,
                    cw: s.cw,
                    nal: j.sent.1,
                }
            })
            .collect();
        let (id, frame_num, poc, is_ref, sps) = (pic.shared.id, cur.frame_num, cur.poc, cur.nal_ref_idc != 0, cur.sps.clone());
        d.finish_picture(&mut pic, cur);
        let keep = d.dpb.iter().chain(d.ltr.iter().map(|(_, p)| p)).map(|r| r.id).collect();
        Ok(Some(PicPlan { id, frame_num, poc, is_ref, sps, pps, refs, slices, keep }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The small H.264 file's pictures: one IDR first, every list entry a
    /// held reference, the order counts those of the pictures decoded.
    #[test]
    fn plans_follow_the_decoder() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codecs/h264.mp4");
        let mut dmx = crate::media::open(&path).unwrap();
        let v = dmx.info().video().unwrap().clone();
        let mut plan = Planner::new(&v.extradata).unwrap();
        let mut own = H264Decoder::new(&v.extradata).unwrap();
        let mut n = 0;
        while let Some(p) = dmx.next_packet().unwrap() {
            if p.stream != v.index {
                continue;
            }
            let a = plan.picture(&p.data).unwrap().unwrap();
            let (_, poc) = own.decode(&p.data).unwrap().unwrap();
            assert_eq!(a.poc, poc);
            assert_eq!(a.keep.contains(&a.id), a.is_ref);
            assert_eq!(a.keep.len(), own.dpb.len() + own.ltr.len());
            for s in &a.slices {
                assert!(s.nal.len() * 8 > s.data_bit && s.data_bit > 8);
                assert_eq!(s.slice_type == 2, s.lists[0].is_empty());
                assert!(s.lists.iter().flatten().all(|r| a.refs.contains(r)));
            }
            assert_eq!(n == 0, a.refs.is_empty());
            n += 1;
        }
        assert!(n > 5);
    }

    #[test]
    fn unsuitable_streams_are_refused() {
        let ok = Sps { profile_idc: 100, chroma_format_idc: 1, bit_depth: 8, frame_mbs_only: true, ..Default::default() };
        assert!(check(&ok).is_ok());
        assert!(check(&Sps { frame_mbs_only: false, ..ok.clone() }).unwrap_err().contains("interlaced"));
        assert!(check(&Sps { bit_depth: 10, ..ok.clone() }).unwrap_err().contains("10-bit"));
        assert!(check(&Sps { chroma_format_idc: 2, ..ok.clone() }).is_err());
        assert!(check(&Sps { profile_idc: 66, ..ok.clone() }).is_err());
        assert!(check(&Sps { profile_idc: 66, constraints: 0x40, ..ok }).is_ok());
    }
}
