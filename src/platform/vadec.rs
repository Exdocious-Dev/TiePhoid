// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Video through the graphics card on Linux (VA-API): the file is read and its
//! headers understood by Tiephoid's own code, the card decodes the pictures,
//! and they come out in display order.
//!
//! H.264 (8-bit 4:2:0, progressive), HEVC (Main, Main 10), VP9 (profiles 0 and
//! 2) and AV1 (Main), the last three with 8 or 10 bits. For everything else
//! `open` gives an error and Tiephoid's own decoder is used.

use super::vaapi::{self, bytes_of, Session, SliceBuffers};
use crate::media::av1_decode::{plan as av1, Frame};
use crate::media::av1_frame::FrameType;
use crate::media::h264::plan as h264;
use crate::media::h264::plan::{PicPlan, Ref};
use crate::media::hevc_dec::plan as hevc;
use crate::media::vp9::plan as vp9;
use crate::media::{Codec, Demuxer, Packet, StreamInfo};
use std::collections::{HashMap, VecDeque};
use std::path::Path;

#[path = "vadec_av1.rs"]
mod av1_card;
#[path = "vadec_hevc.rs"]
mod hevc_card;
#[path = "vadec_vp9.rs"]
mod vp9_card;

/// Packets looked at ahead: a picture may be shown once no packet still to
/// come has an earlier time. H.264 and HEVC reorder at most 16 pictures
/// (VP9 and AV1 none).
const LOOK_AHEAD: usize = 17;
/// Pictures given to the card before the first is waited for.
const IN_WORK: usize = 3;
/// Pictures on the card beyond the references: being decoded or not read yet.
const SPARE: usize = IN_WORK + 2;

// ---------------------------------------------------------------------------
// H.264's structures (va.h)

const PIC_INVALID: u32 = 1;
const PIC_SHORT: u32 = 8;
const PIC_LONG: u32 = 0x10;

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureH264 {
    picture_id: u32,
    frame_idx: u32,
    flags: u32,
    top_poc: i32,
    bottom_poc: i32,
    reserved: [u32; 4],
}

/// Tests: the card fails for good after this many pictures.
#[cfg(test)]
pub static FAIL_FROM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);
#[cfg(test)]
use std::sync::atomic::Ordering::SeqCst;

const NO_PICTURE: PictureH264 = PictureH264 { picture_id: u32::MAX, frame_idx: 0, flags: PIC_INVALID, top_poc: 0, bottom_poc: 0, reserved: [0; 4] };

#[repr(C)]
#[derive(Clone, Copy)]
struct PictureParamsH264 {
    current: PictureH264,
    references: [PictureH264; 16],
    width_mbs_minus1: u16,
    height_mbs_minus1: u16,
    bit_depth_luma_minus8: u8,
    bit_depth_chroma_minus8: u8,
    num_ref_frames: u8,
    seq_fields: u32,
    num_slice_groups_minus1: u8,
    slice_group_map_type: u8,
    slice_group_change_rate_minus1: u16,
    pic_init_qp_minus26: i8,
    pic_init_qs_minus26: i8,
    chroma_qp_offset: i8,
    second_chroma_qp_offset: i8,
    pic_fields: u32,
    frame_num: u16,
    reserved: [u32; 8],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct IqMatrixH264 {
    list4: [[u8; 16]; 6],
    list8: [[u8; 64]; 2],
    reserved: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct SliceParamsH264 {
    data_size: u32,
    data_offset: u32,
    data_flag: u32,
    data_bit_offset: u16,
    first_mb: u16,
    slice_type: u8,
    direct_spatial: u8,
    num_ref_l0_minus1: u8,
    num_ref_l1_minus1: u8,
    cabac_init_idc: u8,
    qp_delta: i8,
    disable_deblock: u8,
    alpha_offset_div2: i8,
    beta_offset_div2: i8,
    lists: [[PictureH264; 32]; 2],
    luma_denom: u8,
    chroma_denom: u8,
    weights: [WeightsH264; 2],
    reserved: [u32; 4],
}

/// One list's explicit weights (in va.h: luma_weight_l0_flag ... chroma_offset_l0).
#[repr(C)]
#[derive(Clone, Copy)]
struct WeightsH264 {
    luma_sent: u8,
    luma_weight: [i16; 32],
    luma_offset: [i16; 32],
    chroma_sent: u8,
    chroma_weight: [[i16; 2]; 32],
    chroma_offset: [[i16; 2]; 32],
}

// Sizes and places as a C compiler gives them for va.h's own structures.
const _: () = {
    use std::mem::{offset_of, size_of};
    assert!(size_of::<PictureH264>() == 36);
    assert!(size_of::<PictureParamsH264>() == 672);
    assert!(offset_of!(PictureParamsH264, width_mbs_minus1) == 612);
    assert!(offset_of!(PictureParamsH264, seq_fields) == 620);
    assert!(offset_of!(PictureParamsH264, pic_init_qp_minus26) == 628);
    assert!(offset_of!(PictureParamsH264, pic_fields) == 632);
    assert!(offset_of!(PictureParamsH264, frame_num) == 636);
    assert!(size_of::<IqMatrixH264>() == 240);
    assert!(size_of::<SliceParamsH264>() == 3128);
    assert!(offset_of!(SliceParamsH264, slice_type) == 16);
    assert!(offset_of!(SliceParamsH264, lists) == 28);
    assert!(offset_of!(SliceParamsH264, luma_denom) == 2332);
    assert!(offset_of!(SliceParamsH264, weights) + offset_of!(WeightsH264, luma_weight) == 2336);
    assert!(offset_of!(SliceParamsH264, weights) + offset_of!(WeightsH264, chroma_weight) == 2466);
    assert!(offset_of!(SliceParamsH264, weights) + size_of::<WeightsH264>() + offset_of!(WeightsH264, luma_weight) == 2724);
    assert!(offset_of!(SliceParamsH264, weights) + size_of::<WeightsH264>() + offset_of!(WeightsH264, chroma_offset) == 2982);
};

// ---------------------------------------------------------------------------

/// Tiephoid's own decoder reading a stream's headers.
enum Planner {
    H264(Box<h264::Planner>),
    Hevc(Box<hevc::Planner>),
    Vp9(Box<vp9::Planner>),
    Av1(Box<av1::Planner>),
}

/// What it says about one picture.
enum Plan {
    H264(Box<PicPlan>),
    Hevc(Box<hevc::PicPlan>),
}

impl Planner {
    fn new(v: &StreamInfo) -> Result<Planner, String> {
        let extra = &v.extradata;
        match v.codec {
            Codec::H264 => Ok(Planner::H264(Box::new(h264::Planner::new(extra)?))),
            Codec::Hevc => Ok(Planner::Hevc(Box::new(hevc::Planner::new(extra)?))),
            Codec::Vp9 => Ok(Planner::Vp9(Box::default())),
            Codec::Av1 => Ok(Planner::Av1(Box::new(av1::Planner::new(v.av1.clone().ok_or("AV1 without its sequence header")?)))),
            codec => Err(format!("{} isn't decoded on the graphics card on Linux", codec.name())),
        }
    }

    fn reset(&mut self) -> Result<(), String> {
        match self {
            Planner::H264(p) => p.reset(),
            Planner::Hevc(p) => p.reset()?,
            Planner::Vp9(p) => p.reset(),
            Planner::Av1(p) => p.reset(),
        }
        Ok(())
    }

    /// The frames in a VP9 or AV1 packet, which may hold several; None for the others.
    fn steps(&mut self, data: &[u8]) -> Result<Option<Vec<Step>>, String> {
        Ok(Some(match self {
            Planner::Vp9(p) => {
                let step = |s| match s {
                    vp9::Step::Decode(p) => Step::Decode(Box::new(Coded::Vp9(p))),
                    vp9::Step::Show(id) => Step::Show(id, None),
                };
                p.packet(data)?.into_iter().map(step).collect()
            }
            Planner::Av1(p) => {
                let step = |s| match s {
                    av1::Step::Decode(p) => Step::Decode(Box::new(Coded::Av1(p))),
                    av1::Step::Show(id, grain) => Step::Show(id, grain),
                };
                p.packet(data)?.into_iter().map(step).collect()
            }
            _ => return Ok(None),
        }))
    }

    /// The picture in an H.264 or HEVC packet.
    fn picture(&mut self, data: &[u8]) -> Result<Option<Plan>, String> {
        Ok(match self {
            Planner::H264(p) => p.picture(data)?.map(|p| Plan::H264(Box::new(p))),
            Planner::Hevc(p) => p.picture(data)?.map(|p| Plan::Hevc(Box::new(p))),
            Planner::Vp9(_) | Planner::Av1(_) => None,
        })
    }
}

/// What a session is made for.
#[derive(Clone, PartialEq)]
struct Format {
    size: (usize, usize),
    ten_bit: bool,
    /// The card's profiles that decode it, the closest first.
    profiles: &'static [i32],
    /// Cut off at the left, right, top and bottom.
    crop: (usize, usize, usize, usize),
}

impl Plan {
    fn id(&self) -> i32 {
        match self {
            Plan::H264(p) => p.id,
            Plan::Hevc(p) => p.id,
        }
    }

    fn format(&self) -> Format {
        match self {
            Plan::H264(p) => Format {
                size: (p.sps.width_mbs * 16, p.sps.height_mbs * 16),
                ten_bit: false,
                // (Each profile here also decodes the ones before it.)
                profiles: match p.sps.profile_idc {
                    66 => &[vaapi::H264_CONSTRAINED_BASELINE, vaapi::H264_MAIN, vaapi::H264_HIGH],
                    77 => &[vaapi::H264_MAIN, vaapi::H264_HIGH],
                    _ => &[vaapi::H264_HIGH],
                },
                crop: p.sps.crop,
            },
            Plan::Hevc(p) => {
                let c = p.sps.crop.map(|v| v as usize);
                let ten_bit = p.sps.bit_depth > 8;
                let profiles: &[i32] = if ten_bit { &[vaapi::HEVC_MAIN10] } else { &[vaapi::HEVC_MAIN] };
                Format { size: (p.sps.width as usize, p.sps.height as usize), ten_bit, profiles, crop: (c[0], c[1], c[2], c[3]) }
            }
        }
    }

    /// Pictures the stream keeps as references at most.
    fn references(&self) -> usize {
        match self {
            Plan::H264(p) => p.sps.max_num_ref_frames.clamp(1, 16) as usize,
            Plan::Hevc(p) => p.sps.max_dec_pic_buffering.clamp(1, 16) as usize,
        }
    }
}

/// One frame of a VP9 or AV1 packet, whose pictures are decoded and shown in
/// the order they come.
enum Step {
    Decode(Box<Coded>),
    /// Only show a picture decoded before.
    Show(i32, Option<av1::Grain>),
}

enum Coded {
    Vp9(vp9::PicPlan),
    Av1(Box<av1::PicPlan>),
}

impl Step {
    fn shown(&self) -> bool {
        match self {
            Step::Decode(c) => match &**c {
                Coded::Vp9(p) => p.h.show_frame,
                Coded::Av1(p) => p.h.show_frame,
            },
            Step::Show(..) => true,
        }
    }
}

impl Coded {
    fn key(&self) -> bool {
        match self {
            Coded::Vp9(p) => p.h.frame_type == 0,
            Coded::Av1(p) => p.h.frame_type == FrameType::Key,
        }
    }

    fn format(&self) -> Format {
        let (w, h, ten_bit, profiles): (_, _, _, &[i32]) = match self {
            Coded::Vp9(p) if p.h.bit_depth > 8 => (p.h.width, p.h.height, true, &[vaapi::VP9_PROFILE2]),
            Coded::Vp9(p) => (p.h.width, p.h.height, false, &[vaapi::VP9_PROFILE0]),
            Coded::Av1(p) => (p.h.upscaled_width as usize, p.h.frame_height as usize, p.seq.color.bit_depth > 8, &[vaapi::AV1_PROFILE0]),
        };
        // (Whole 8x8 blocks are decoded.)
        let size = (w.next_multiple_of(8), h.next_multiple_of(8));
        Format { size, ten_bit, profiles, crop: (0, size.0 - w, 0, size.1 - h) }
    }
}

/// A decoded picture not shown yet: on the card, or already read into memory.
struct Ready {
    id: i32,
    pts: f64,
    /// Whether it is certain to be shown (an HEVC key frame can still drop it).
    settled: bool,
    at: Place,
    /// Film grain to put on it (AV1).
    grain: Option<av1::Grain>,
}

enum Place {
    Card(usize),
    Memory(Frame),
}

pub struct Reader {
    dmx: Box<dyn Demuxer>,
    stream: usize,
    plan: Planner,
    /// What the session was made for.
    made_for: Option<Format>,
    session: Option<Session>,
    /// What part of the decoded picture is shown: left, top, width, height.
    crop: (usize, usize, usize, usize),
    /// Which picture on the card holds each reference (by the decoder's id).
    refs: HashMap<i32, usize>,
    /// The picture decoded last (stands in for a reference that is missing).
    latest: usize,
    /// Packets read and not decoded yet.
    queue: VecDeque<Packet>,
    eof: bool,
    /// The time of the key frame decoding started at; None before it.
    start: Option<f64>,
    ready: Vec<Ready>,
    /// The first frame, decoded when opened to see that the card really does it.
    first: Option<(f64, Frame)>,
}

impl Reader {
    pub fn open(path: &Path, _share: bool) -> Result<Reader, String> {
        // Not tried on a real Linux PC yet, and a driver that crashes takes
        // Tiephoid with it (WSL's does): only when asked for.
        if std::env::var_os("TIEPHOID_VA").is_none() {
            return Err("decoding on the graphics card is still being tested on Linux (TIEPHOID_VA=1 turns it on)".into());
        }
        let dmx = crate::media::open(path).map_err(|e| e.to_string())?;
        let v = dmx.info().video().ok_or("no video stream")?;
        if v.alpha {
            return Err("a video with transparency: Tiephoid's own decoder is used".into());
        }
        let (stream, plan) = (v.index, Planner::new(v)?);
        let mut r = Reader {
            dmx,
            stream,
            plan,
            made_for: None,
            session: None,
            crop: (0, 0, 0, 0),
            refs: HashMap::new(),
            latest: 0,
            queue: VecDeque::new(),
            eof: false,
            start: None,
            ready: Vec::new(),
            first: None,
        };
        r.first = Some(r.advance()?.ok_or("no picture in this video")?);
        Ok(r)
    }

    /// Go to the key frame at or before `t`.
    pub fn seek(&mut self, t: f64) -> Result<(), String> {
        self.dmx.seek(t).map_err(|e| e.to_string())?;
        self.plan.reset()?;
        self.refs.clear();
        self.queue.clear();
        // (Pictures nobody will read are finished before they are used again.)
        for r in std::mem::take(&mut self.ready) {
            if let (Place::Card(k), Some(s)) = (r.at, &self.session) {
                s.wait(k)?;
            }
        }
        (self.first, self.start, self.eof) = (None, None, false);
        Ok(())
    }

    /// The next frame in display order and its time, None at the end. (The
    /// size asked for is the video's own, which the stream says too.)
    pub fn next(&mut self, _w: usize, _h: usize) -> Result<Option<(f64, Frame, Option<super::hwdec::Share>)>, String> {
        let f = match self.first.take() {
            Some(f) => Some(f),
            None => self.advance()?,
        };
        Ok(f.map(|(t, f)| (t, f, None)))
    }

    fn advance(&mut self) -> Result<Option<(f64, Frame)>, String> {
        #[cfg(test)]
        match FAIL_FROM.load(SeqCst) {
            0 => return Err("the card stopped (a test)".into()),
            n => FAIL_FROM.store(n - 1, SeqCst),
        }
        loop {
            while !self.eof && self.queue.len() < LOOK_AHEAD {
                match self.dmx.next_packet().map_err(|e| e.to_string())? {
                    Some(p) if p.stream == self.stream => self.queue.push_back(p),
                    Some(_) => {}
                    None => self.eof = true,
                }
            }
            let earliest = (0..self.ready.len()).min_by(|&a, &b| self.ready[a].pts.total_cmp(&self.ready[b].pts));
            if let Some(i) = earliest {
                let t = self.ready[i].pts;
                let final_ = self.ready[i].settled && self.queue.iter().all(|p| p.pts > t) || self.queue.is_empty();
                if final_ && (self.ready.len() >= IN_WORK || self.queue.is_empty()) {
                    let r = self.ready.remove(i);
                    let f = match r.at {
                        Place::Memory(f) => f,
                        Place::Card(k) => self.read(k)?,
                    };
                    return Ok(Some((r.pts, match r.grain {
                        Some(g) => g.apply(&f),
                        None => f,
                    })));
                }
            }
            let Some(p) = self.queue.pop_front() else { return Ok(None) };
            self.decode(p)?;
        }
    }

    fn read(&mut self, k: usize) -> Result<Frame, String> {
        let (x, y, w, h) = self.crop;
        self.session.as_mut().ok_or("no decoder")?.read(k, x, y, w, h)
    }

    fn decode(&mut self, p: Packet) -> Result<(), String> {
        let start = match self.start {
            Some(t) => t,
            // Decoding starts at a key frame.
            None if p.key => *self.start.insert(p.pts),
            None => return Ok(()),
        };
        if let Some(steps) = self.plan.steps(&p.data)? {
            return self.decode_steps(steps, &p);
        }
        // Pictures shown before the key frame may need ones from before it,
        // which aren't here. They are followed (later pictures count on their
        // numbers) but not decoded or shown. HEVC says itself which those are.
        let leading = p.pts < start - 1e-6 && matches!(self.plan, Planner::H264(_));
        let pic = match self.plan.picture(&p.data) {
            Ok(Some(pic)) => pic,
            Ok(None) => return Ok(()),
            Err(_) if leading => return Ok(()),
            Err(e) => return Err(e),
        };
        if leading {
            return Ok(());
        }
        self.prepare(pic.format(), pic.references())?;
        // (HEVC says before each picture what is still needed, H.264 after it.)
        if let Plan::Hevc(pic) = &pic {
            self.refs.retain(|id, _| pic.refs.iter().any(|r| r.id == *id));
        }
        let k = self.free_picture()?;
        match &pic {
            Plan::H264(pic) => self.submit(pic, k)?,
            Plan::Hevc(pic) => {
                let s = self.session.as_ref().ok_or("no decoder")?;
                hevc_card::submit(s, pic, k, &|id| self.refs.get(&id).map(|k| s.surface(*k)), s.surface(self.latest))?;
            }
        }
        self.latest = k;
        self.refs.insert(pic.id(), k);
        self.ready.push(Ready { id: pic.id(), pts: p.pts, settled: matches!(pic, Plan::H264(_)), at: Place::Card(k), grain: None });
        match &pic {
            Plan::H264(pic) => self.refs.retain(|id, _| pic.keep.contains(id)),
            Plan::Hevc(pic) => {
                for (id, shown) in &pic.settled {
                    if *shown {
                        self.ready.iter_mut().filter(|r| r.id == *id).for_each(|r| r.settled = true);
                    } else {
                        self.ready.retain(|r| r.id != *id);
                    }
                }
            }
        }
        Ok(())
    }

    /// The frames of a VP9 or AV1 packet: decoded, shown, or both.
    fn decode_steps(&mut self, steps: Vec<Step>, p: &Packet) -> Result<(), String> {
        let shown = steps.iter().filter(|s| s.shown()).count().max(1);
        let mut n = 0;
        for step in steps {
            let show = step.shown();
            let (id, k, grain) = match step {
                Step::Show(id, grain) => (id, *self.refs.get(&id).ok_or("missing frame to show")?, grain),
                Step::Decode(mut pic) => {
                    let format = pic.format();
                    // (A new size without a key frame predicts from pictures of the old one.)
                    if !pic.key() && self.made_for.as_ref() != Some(&format) {
                        return Err("a video that changes its size on the way: Tiephoid's own decoder is used".into());
                    }
                    self.prepare(format, 8)?;
                    let k = self.free_picture()?;
                    let s = self.session.as_ref().ok_or("no decoder")?;
                    let surface = |id| self.refs.get(&id).map(|k| s.surface(*k));
                    let (id, keep, grain) = match &mut *pic {
                        Coded::Vp9(pic) => {
                            vp9_card::submit(s, pic, k, &surface)?;
                            (pic.id, pic.keep, None)
                        }
                        Coded::Av1(pic) => {
                            av1_card::submit(s, pic, k, &surface)?;
                            (pic.id, pic.keep, pic.grain.take())
                        }
                    };
                    self.refs.insert(id, k);
                    self.refs.retain(|id, _| keep.contains(&Some(*id)));
                    self.latest = k;
                    (id, k, grain)
                }
            };
            if show {
                // (A packet normally shows one frame, at the packet's time.)
                self.ready.push(Ready { id, pts: p.pts + n as f64 * p.dur.max(0.0) / shown as f64, settled: true, at: Place::Card(k), grain });
                n += 1;
            }
        }
        Ok(())
    }

    /// A session for this picture's size and profile: the one there is, or a new one.
    fn prepare(&mut self, want: Format, references: usize) -> Result<(), String> {
        let need = references + SPARE;
        if self.made_for.as_ref() == Some(&want) && self.session.as_ref().is_some_and(|s| s.pictures() >= need) {
            return Ok(());
        }
        // What is still to be shown is read before its session goes.
        for i in 0..self.ready.len() {
            self.fetch_to_memory(i)?;
        }
        self.refs.clear();
        self.session = None;
        let ((w, h), (l, r, t, b)) = (want.size, want.crop);
        if l + r >= w || t + b >= h {
            return Err("cropping out of range (damaged video?)".into());
        }
        self.crop = (l, t, w - l - r, h - t - b);
        self.session = Some(Session::new(want.profiles, w, h, want.ten_bit, need)?);
        self.made_for = Some(want);
        self.latest = 0;
        Ok(())
    }

    fn fetch_to_memory(&mut self, i: usize) -> Result<(), String> {
        if let Place::Card(k) = self.ready[i].at {
            self.ready[i].at = Place::Memory(self.read(k)?);
        }
        Ok(())
    }

    /// A picture on the card nothing needs any more. If all are taken, the
    /// longest waiting ones are read into memory.
    fn free_picture(&mut self) -> Result<usize, String> {
        let n = self.session.as_ref().ok_or("no decoder")?.pictures();
        loop {
            let waiting = |k: usize| self.ready.iter().any(|r| matches!(r.at, Place::Card(c) if c == k));
            if let Some(k) = (0..n).find(|k| !self.refs.values().any(|v| v == k) && !waiting(*k)) {
                return Ok(k);
            }
            let i = self.ready.iter().position(|r| matches!(r.at, Place::Card(_))).ok_or("the graphics card ran out of pictures")?;
            self.fetch_to_memory(i)?;
        }
    }

    fn submit(&self, pic: &PicPlan, target: usize) -> Result<(), String> {
        let s = self.session.as_ref().ok_or("no decoder")?;
        // (A missing reference, e.g. after damage: the last picture stands in.)
        let at = |r: &Ref| PictureH264 {
            picture_id: s.surface(self.refs.get(&r.id).copied().unwrap_or(self.latest)),
            frame_idx: r.frame_idx,
            flags: if r.long { PIC_LONG } else { PIC_SHORT },
            top_poc: r.poc,
            bottom_poc: r.poc,
            reserved: [0; 4],
        };
        let (sps, pps) = (&pic.sps, &pic.pps);
        // SAFETY: plain numbers, for which all zero bytes are a value (and the padding is then set too).
        let mut pp: PictureParamsH264 = unsafe { std::mem::zeroed() };
        pp.current = PictureH264 { picture_id: s.surface(target), frame_idx: pic.frame_num, flags: if pic.is_ref { PIC_SHORT } else { 0 }, top_poc: pic.poc, bottom_poc: pic.poc, reserved: [0; 4] };
        pp.references = [NO_PICTURE; 16];
        for (d, r) in pp.references.iter_mut().zip(pic.refs.iter().filter(|r| self.refs.contains_key(&r.id))) {
            *d = at(r);
        }
        pp.width_mbs_minus1 = (sps.width_mbs - 1) as u16;
        pp.height_mbs_minus1 = (sps.height_mbs - 1) as u16;
        pp.num_ref_frames = sps.max_num_ref_frames as u8;
        pp.seq_fields = sps.chroma_format_idc
            | (sps.gaps_allowed as u32) << 3
            | (sps.frame_mbs_only as u32) << 4
            | (sps.mbaff as u32) << 5
            | (sps.direct_8x8_inference as u32) << 6
            | ((sps.level_idc >= 31) as u32) << 7 // MinLumaBiPredSize8x8 (A.3.3.2)
            | (sps.log2_max_frame_num - 4) << 8
            | sps.poc_type << 12
            | sps.log2_max_poc_lsb.saturating_sub(4) << 14
            | (sps.delta_poc_zero as u32) << 18;
        pp.pic_init_qp_minus26 = (pps.pic_init_qp - 26) as i8;
        pp.pic_init_qs_minus26 = (pps.pic_init_qs - 26) as i8;
        pp.chroma_qp_offset = pps.chroma_qp_offset[0] as i8;
        pp.second_chroma_qp_offset = pps.chroma_qp_offset[1] as i8;
        pp.pic_fields = pps.cabac as u32
            | (pps.weighted_pred as u32) << 1
            | pps.weighted_bipred_idc << 2
            | (pps.transform_8x8_mode as u32) << 4
            | (pps.constrained_intra_pred as u32) << 6
            | (pps.bottom_field_pic_order as u32) << 7
            | (pps.deblocking_control_present as u32) << 8
            | (pps.redundant_pic_cnt_present as u32) << 9
            | (pic.is_ref as u32) << 10;
        pp.frame_num = pic.frame_num as u16;
        let iq = IqMatrixH264 { list4: pps.scale4, list8: pps.scale8.0, reserved: [0; 4] };

        let params: Vec<SliceParamsH264> = pic
            .slices
            .iter()
            .map(|sl| {
                // SAFETY: as above.
                let mut p: SliceParamsH264 = unsafe { std::mem::zeroed() };
                p.data_size = sl.nal.len() as u32;
                p.data_bit_offset = sl.data_bit as u16;
                p.first_mb = sl.first_mb as u16;
                p.slice_type = sl.slice_type as u8;
                p.direct_spatial = sl.direct_spatial as u8;
                p.num_ref_l0_minus1 = sl.num_ref[0].saturating_sub(1) as u8;
                p.num_ref_l1_minus1 = sl.num_ref[1].saturating_sub(1) as u8;
                p.cabac_init_idc = sl.cabac_init_idc;
                p.qp_delta = sl.qp_delta as i8;
                p.disable_deblock = sl.disable_deblock as u8;
                p.alpha_offset_div2 = (sl.alpha_off / 2) as i8;
                p.beta_offset_div2 = (sl.beta_off / 2) as i8;
                p.lists = [[NO_PICTURE; 32]; 2];
                for list in 0..2 {
                    for (d, r) in p.lists[list].iter_mut().zip(&sl.lists[list]) {
                        *d = at(r);
                    }
                    if sl.weighted && sl.num_ref[list] > 0 {
                        // (Entries without weights of their own have the ones that change nothing.)
                        let w = &mut p.weights[list];
                        (w.luma_sent, w.chroma_sent) = (1, 1);
                        for i in 0..sl.num_ref[list] {
                            w.luma_weight[i] = sl.lw[list][i][0] as i16;
                            w.luma_offset[i] = sl.lw[list][i][1] as i16;
                            for c in 0..2 {
                                w.chroma_weight[i][c] = sl.cw[list][i][c][0] as i16;
                                w.chroma_offset[i][c] = sl.cw[list][i][c][1] as i16;
                            }
                        }
                    }
                }
                p.luma_denom = sl.luma_denom as u8;
                p.chroma_denom = sl.chroma_denom as u8;
                p
            })
            .collect();
        let slices: Vec<SliceBuffers> = params.iter().zip(&pic.slices).map(|(p, sl)| SliceBuffers { params: bytes_of(p), count: 1, data: &sl.nal }).collect();
        s.decode(target, &[(vaapi::PICTURE_PARAMS, bytes_of(&pp)), (vaapi::IQ_MATRIX, bytes_of(&iq))], &slices)
    }
}
