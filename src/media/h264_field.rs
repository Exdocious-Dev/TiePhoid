// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Interlaced H.264 with field pictures (PAFF, ITU-T H.264 8.2): a field is
//! decoded as a picture of half the height (all prediction, transforms and
//! deblocking as for a frame, with field scans, field CABAC contexts and
//! field deblocking strengths), then the two fields are woven into the frame.
//!
//! References live in frame stores: a frame (coded as a frame) or the two
//! fields of one, each field marked unused, short-term or long-term. A field
//! picture refers to fields, a frame picture to frames: the other form is
//! made from the store when first asked for (a frame cut into its fields, or
//! two fields woven into a frame).

use super::*;

/// One frame store of the interlaced picture buffer.
#[derive(Clone)]
pub(super) struct Store {
    pub frame_num: u32,
    /// The frame (coded as one, or woven from its fields when a frame picture refers to it).
    pub frame: Option<Arc<RefPic>>,
    /// Top and bottom fields (decoded as fields, or cut out of the frame when a field picture refers to them).
    pub fields: [Option<Arc<RefPic>>; 2],
    /// Per field: 0 unused, 1 short-term, 2 long-term reference.
    pub mark: [u8; 2],
    pub lt: u32,
    /// Top / bottom field order counts.
    pub poc: [i32; 2],
}

/// A first field waiting for its second (output as one frame).
pub(super) struct Half {
    pub dec: Decoded,
    pub poc: i32,
    /// 1 top, 2 bottom.
    pub parity: u8,
    pub frame_num: u32,
}

/// `cf`: chroma_format_idc (1 4:2:0, 2 4:2:2, 3 4:4:4).
#[allow(clippy::too_many_arguments)]
fn new_ref(id: i32, w: usize, h: usize, cf: usize, poc: i32, frame_num: u32, parity: u8) -> RefPic {
    let n4 = w * h * 16;
    let (cmw, cmh) = (if cf == 3 { 16 } else { 8 }, if cf == 1 { 8 } else { 16 });
    RefPic {
        id,
        poc,
        frame_num,
        parity,
        w_mbs: w,
        h_mbs: h,
        planes: [Buf::new(vec![0; w * 16 * h * 16]), Buf::new(vec![128; w * cmw * h * cmh]), Buf::new(vec![128; w * cmw * h * cmh])],
        mv: Buf::new(vec![[[0; 2]; 2]; n4]),
        refi: Buf::new(vec![[-1; 2]; n4]),
        refid: Buf::new(vec![[-1; 2]; n4]),
        decoded: Progress::new(),
        ready: Progress::new(),
        src: ColSrc::Own,
        afrm: false,
        mbf: Buf::new(vec![0; w * h]),
        pocs: [poc, poc],
    }
}

/// Field `p` (0 top, 1 bottom) of a decoded frame, as a picture of its own.
fn split(f: &Arc<RefPic>, p: usize, id: i32, poc: i32) -> RefPic {
    f.ready.wait(usize::MAX);
    let mut r = new_ref(id, f.w_mbs, f.h_mbs / 2, f.cf(), poc, f.frame_num, p as u8 + 1);
    r.src = ColSrc::Frame(f.clone());
    let cmw = if f.cf() == 3 { 16 } else { 8 };
    for (i, src) in [f.y(), f.u(), f.v()].into_iter().enumerate() {
        let w = if i == 0 { f.w_mbs * 16 } else { f.w_mbs * cmw };
        // SAFETY: the new picture isn't shared yet.
        let dst = unsafe { r.planes[i].slice_mut() };
        for (y, row) in dst.chunks_exact_mut(w).enumerate() {
            let s = (2 * y + p) * w;
            row.copy_from_slice(&src[s..s + w]);
        }
    }
    r.decoded.set(usize::MAX);
    r.ready.set(usize::MAX);
    r
}

/// The frame of two decoded fields.
fn weave(t: &Arc<RefPic>, b: &Arc<RefPic>, id: i32, poc: i32) -> RefPic {
    t.ready.wait(usize::MAX);
    b.ready.wait(usize::MAX);
    let mut r = new_ref(id, t.w_mbs, t.h_mbs * 2, t.cf(), poc, t.frame_num, 0);
    r.src = ColSrc::Fields([t.clone(), b.clone()]);
    let cmw = if t.cf() == 3 { 16 } else { 8 };
    for i in 0..3 {
        let w = if i == 0 { t.w_mbs * 16 } else { t.w_mbs * cmw };
        let (st, sb) = match i {
            0 => (t.y(), b.y()),
            1 => (t.u(), b.u()),
            _ => (t.v(), b.v()),
        };
        // SAFETY: the new picture isn't shared yet.
        let dst = unsafe { r.planes[i].slice_mut() };
        for (y, row) in dst.chunks_exact_mut(w).enumerate() {
            let src = if y % 2 == 0 { st } else { sb };
            let s = (y / 2) * w;
            row.copy_from_slice(&src[s..s + w]);
        }
    }
    r.decoded.set(usize::MAX);
    r.ready.set(usize::MAX);
    r
}

/// Two decoded fields (uncropped vertically) woven into the output frame,
/// then cropped as the sequence says.
pub(super) fn weave_output(first: Frame, second: Frame, first_parity: u8, sps: &Sps) -> Frame {
    let (top, bot) = if first_parity == 1 { (first, second) } else { (second, first) };
    let (_, _, ct, cb) = sps.crop;
    let mut planes = Vec::new();
    for i in 0..3 {
        let (t, b) = (&top.planes[i], &bot.planes[i]);
        // (Chroma rows: half the luma ones for 4:2:0, as many for 4:2:2.)
        let sub = if i > 0 && top.sub_y { 2 } else { 1 };
        let (cct, ccb) = (ct / sub, cb / sub);
        let full = t.height + b.height;
        let h = full.saturating_sub(cct + ccb).max(1);
        let w = t.width;
        let mut data = vec![0u16; w * h];
        for (y, row) in data.chunks_exact_mut(w).enumerate() {
            let fy = y + cct;
            let src = if fy % 2 == 0 { t } else { b };
            let sy = (fy / 2).min(src.height - 1);
            row.copy_from_slice(&src.data[sy * src.stride..sy * src.stride + w]);
        }
        planes.push(Plane { data, stride: w, width: w, height: h });
    }
    let (width, height) = (top.width, (planes[0].height));
    Frame { planes, width, height, bit_depth: top.bit_depth, sub_x: true, sub_y: top.sub_y }
}

impl H264Decoder {
    fn new_pic_id(&mut self) -> i32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    /// Field `p` (0 top, 1 bottom) of store `si`.
    fn field_view(&mut self, si: usize, p: usize) -> Option<Arc<RefPic>> {
        if let Some(f) = &self.stores[si].fields[p] {
            return Some(f.clone());
        }
        let fr = self.stores[si].frame.clone()?;
        let id = self.new_pic_id();
        let f = Arc::new(split(&fr, p, id, self.stores[si].poc[p]));
        self.stores[si].fields[p] = Some(f.clone());
        Some(f)
    }

    /// Store `si` as a frame.
    fn frame_view(&mut self, si: usize) -> Option<Arc<RefPic>> {
        if let Some(f) = &self.stores[si].frame {
            return Some(f.clone());
        }
        let (t, b) = (self.stores[si].fields[0].clone()?, self.stores[si].fields[1].clone()?);
        let id = self.new_pic_id();
        let poc = self.stores[si].poc[0].min(self.stores[si].poc[1]);
        let f = Arc::new(weave(&t, &b, id, poc));
        self.stores[si].frame = Some(f.clone());
        Some(f)
    }

    /// MBAFF: the top and bottom fields of each frame in the lists (for field macroblocks).
    pub(super) fn mbaff_fields(&mut self, lists: &[Vec<Arc<RefPic>>; 2]) -> HResult<[Vec<[Arc<RefPic>; 2]>; 2]> {
        let mut out: [Vec<[Arc<RefPic>; 2]>; 2] = [Vec::new(), Vec::new()];
        for list in 0..2 {
            for f in &lists[list] {
                let si = self.stores.iter().position(|s| s.frame.as_ref().is_some_and(|x| x.id == f.id)).ok_or("a reference frame is missing")?;
                let (t, b) = (self.field_view(si, 0), self.field_view(si, 1));
                out[list].push([t.ok_or("a reference field is missing")?, b.ok_or("a reference field is missing")?]);
            }
        }
        Ok(out)
    }

    /// Every reference view in the frame stores: (picture id, store, parity: 0 frame, 1 top, 2 bottom).
    pub(super) fn ref_store_map(&self) -> Vec<(i32, usize, u8)> {
        let mut out = Vec::new();
        for (si, s) in self.stores.iter().enumerate() {
            if let Some(f) = &s.frame {
                out.push((f.id, si, 0));
            }
            for p in 0..2 {
                if let Some(f) = &s.fields[p] {
                    out.push((f.id, si, p as u8 + 1));
                }
            }
        }
        out
    }

    /// FrameNumWrap of store `s` while decoding frame_num `cur`.
    fn wrap(&self, s: &Store, cur: u32, max_fn: i32) -> i32 {
        if s.frame_num > cur { s.frame_num as i32 - max_fn } else { s.frame_num as i32 }
    }

    /// Field picture order counts (8.2.1) of the current picture: (top, bottom, msb, lsb, FrameNumOffset).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn poc_interlaced(&self, sps: &Sps, idr: bool, nal_ref_idc: u8, frame_num: u32, lsb: i32, delta_bottom: i32, delta_poc: [i32; 2], field: u8) -> (i32, i32, i32, i32, i32) {
        if sps.poc_type == 0 {
            let (pm, pl) = if idr { (0, 0) } else { (self.prev_ref_poc_msb, self.prev_ref_poc_lsb) };
            let max = 1i32 << sps.log2_max_poc_lsb;
            let msb = if lsb < pl && pl - lsb >= max / 2 {
                pm + max
            } else if lsb > pl && lsb - pl > max / 2 {
                pm - max
            } else {
                pm
            };
            let v = msb + lsb;
            return match field {
                0 => (v, v + delta_bottom, msb, lsb, 0),
                _ => (v, v, msb, lsb, 0),
            };
        }
        let max_fn = 1i32 << sps.log2_max_frame_num;
        let off = if idr {
            0
        } else if self.prev_frame_num > frame_num {
            self.prev_frame_num_offset + max_fn
        } else {
            self.prev_frame_num_offset
        };
        if sps.poc_type == 1 {
            let n = sps.offset_ref_frame.len() as i32;
            let mut abs = if n != 0 { off + frame_num as i32 } else { 0 };
            if nal_ref_idc == 0 && abs > 0 {
                abs -= 1;
            }
            let mut expected = 0i32;
            if abs > 0 {
                let cycle: i32 = sps.offset_ref_frame.iter().sum();
                let (cnt, inc) = ((abs - 1) / n, (abs - 1) % n);
                expected = cnt.wrapping_mul(cycle);
                for o in &sps.offset_ref_frame[..=inc as usize] {
                    expected = expected.wrapping_add(*o);
                }
            }
            if nal_ref_idc == 0 {
                expected += sps.offset_non_ref;
            }
            return match field {
                0 => {
                    let t = expected + delta_poc[0];
                    (t, t + sps.offset_top_bottom + delta_poc[1], 0, 0, off)
                }
                1 => {
                    let t = expected + delta_poc[0];
                    (t, t, 0, 0, off)
                }
                _ => {
                    let b = expected + sps.offset_top_bottom + delta_poc[0];
                    (b, b, 0, 0, off)
                }
            };
        }
        let t = if idr {
            0
        } else if nal_ref_idc == 0 {
            2 * (off + frame_num as i32) - 1
        } else {
            2 * (off + frame_num as i32)
        };
        (t, t, 0, 0, off)
    }

    /// The store holding the first field of the current (second) field, if any.
    fn pair_store(&self, cur: &CurPic) -> Option<usize> {
        if !cur.second {
            return None;
        }
        let p = cur.field as usize - 1;
        let si = self.stores.len().checked_sub(1)?;
        let s = &self.stores[si];
        (s.frame_num == cur.frame_num && s.frame.is_none() && s.fields[p].is_none() && s.fields[1 - p].is_some()).then_some(si)
    }

    /// Reference marking (8.2.5) for an interlaced stream: fields and frames.
    pub(super) fn finish_interlaced(&mut self, pic: &mut Pic, cur: CurPic) {
        self.prev_frame_num = cur.frame_num;
        self.prev_frame_num_offset = cur.frame_num_offset;
        if cur.nal_ref_idc == 0 {
            return;
        }
        self.prev_ref_frame_num = cur.frame_num;
        let max_fn = 1i32 << cur.sps.log2_max_frame_num;
        let field = cur.field as usize; // 0 frame, 1 top, 2 bottom
        let pair = self.pair_store(&cur);
        // (A field's PicNum: 2 FrameNumWrap + 1 for its own parity, 2 FrameNumWrap for the other.)
        let pic_num = |me: &Self, s: &Store, p: usize| -> i32 {
            let w = me.wrap(s, cur.frame_num, max_fn);
            if field == 0 { w } else if p + 1 == field { 2 * w + 1 } else { 2 * w }
        };
        let lt_num = |s: &Store, p: usize| -> i32 { if field == 0 { s.lt as i32 } else if p + 1 == field { 2 * s.lt as i32 + 1 } else { 2 * s.lt as i32 } };
        let curr_pic_num = if field == 0 { cur.frame_num as i32 } else { 2 * cur.frame_num as i32 + 1 };
        let mut mmco5 = false;
        let mut cur_long: Option<u32> = None;
        // The fields a marking applies to: (store, parity) - a frame's both fields.
        let targets = |me: &Self, f: &dyn Fn(&Self, &Store, usize) -> bool| -> Vec<(usize, usize)> {
            let mut v = Vec::new();
            for (si, s) in me.stores.iter().enumerate() {
                if field == 0 {
                    if f(me, s, 0) && f(me, s, 1) {
                        v.push((si, 0));
                        v.push((si, 1));
                    }
                } else {
                    for p in 0..2 {
                        if f(me, s, p) {
                            v.push((si, p));
                        }
                    }
                }
            }
            v
        };
        if cur.idr {
            self.stores.clear();
            if cur.idr_long {
                cur_long = Some(0);
                self.max_lt = 1;
            } else {
                self.max_lt = 0;
            }
        } else if !cur.mmco.is_empty() {
            let stands_in = |d: &Self, s: &Store| s.frame.as_ref().is_some_and(|p| d.stand_ins.contains(&p.id));
            let held = |d: &Self| -> Vec<i32> { d.stores.iter().filter(|s| s.mark != [0, 0] && stands_in(d, s)).map(|s| d.wrap(s, cur.frame_num, max_fn)).collect() };
            let before = held(self);
            for &(op, a, b) in &cur.mmco {
                match op {
                    1 => {
                        let x = curr_pic_num - (a as i32 + 1);
                        for (si, p) in targets(self, &|me, s, p| s.mark[p] == 1 && pic_num(me, s, p) == x) {
                            self.stores[si].mark[p] = 0;
                        }
                    }
                    2 => {
                        for (si, p) in targets(self, &|_, s, p| s.mark[p] == 2 && lt_num(s, p) == a as i32) {
                            self.stores[si].mark[p] = 0;
                        }
                    }
                    3 => {
                        let x = curr_pic_num - (a as i32 + 1);
                        let ts = targets(self, &|me, s, p| s.mark[p] == 1 && pic_num(me, s, p) == x);
                        if let Some(&(tsi, _)) = ts.first() {
                            // The index leaves any other frame (or a field not of this frame).
                            for (si, s) in self.stores.iter_mut().enumerate() {
                                if si != tsi && s.lt == b {
                                    for m in s.mark.iter_mut().filter(|m| **m == 2) {
                                        *m = 0;
                                    }
                                }
                            }
                            for (si, p) in ts {
                                self.stores[si].mark[p] = 2;
                                self.stores[si].lt = b;
                            }
                        }
                    }
                    4 => {
                        self.max_lt = a;
                        for s in self.stores.iter_mut() {
                            if s.lt >= a {
                                for m in s.mark.iter_mut().filter(|m| **m == 2) {
                                    *m = 0;
                                }
                            }
                        }
                    }
                    5 => {
                        for s in self.stores.iter_mut() {
                            s.mark = [0, 0];
                        }
                        self.max_lt = 0;
                        mmco5 = true;
                    }
                    6 => {
                        for (si, s) in self.stores.iter_mut().enumerate() {
                            if Some(si) != pair && s.lt == a {
                                for m in s.mark.iter_mut().filter(|m| **m == 2) {
                                    *m = 0;
                                }
                            }
                        }
                        cur_long = Some(a);
                    }
                    _ => {}
                }
            }
            if self.stand_ins_let_go(cur.poc, &before, &held(self)) {
                let gone = std::mem::take(&mut self.stand_ins);
                for s in self.stores.iter_mut().filter(|s| s.frame.as_ref().is_some_and(|p| gone.contains(&p.id))) {
                    s.mark = [0, 0];
                }
            }
        } else if pair.is_none() || self.stores[pair.unwrap_or(0)].mark == [0, 0] {
            // Sliding window (not for the second field of a reference pair).
            let max = cur.sps.max_num_ref_frames.max(1) as usize;
            loop {
                let short = self.stores.iter().filter(|s| s.mark.contains(&1)).count();
                let long = self.stores.iter().filter(|s| !s.mark.contains(&1) && s.mark.contains(&2)).count();
                if short + long < max || short == 0 {
                    break;
                }
                let Some((si, _)) = self.stores.iter().enumerate().filter(|(_, s)| s.mark.contains(&1)).min_by_key(|(_, s)| self.wrap(s, cur.frame_num, max_fn)) else { break };
                for m in self.stores[si].mark.iter_mut().filter(|m| **m == 1) {
                    *m = 0;
                }
            }
        }
        let (top, bot) = if mmco5 { (cur.top_poc - cur.top_poc.min(cur.bot_poc), cur.bot_poc - cur.top_poc.min(cur.bot_poc)) } else { (cur.top_poc, cur.bot_poc) };
        if mmco5 {
            self.prev_ref_poc_msb = 0;
            self.prev_ref_poc_lsb = if field == 2 { 0 } else { top };
            self.prev_frame_num = 0;
            self.prev_frame_num_offset = 0;
            self.prev_ref_frame_num = 0;
        } else {
            self.prev_ref_poc_msb = cur.poc_msb;
            self.prev_ref_poc_lsb = cur.poc_lsb;
        }
        let poc = if field == 1 {
            top
        } else if field == 2 {
            bot
        } else {
            top.min(bot)
        };
        if let Some(m) = Arc::get_mut(&mut pic.shared) {
            m.poc = poc;
            m.pocs = [top, bot];
            m.frame_num = if mmco5 { 0 } else { cur.frame_num };
            m.parity = cur.field;
        }
        let mark = if cur_long.is_some() { 2 } else { 1 };
        let lt = cur_long.unwrap_or(0);
        match (field, pair) {
            (0, _) => self.stores.push(Store { frame_num: if mmco5 { 0 } else { cur.frame_num }, frame: Some(pic.shared.clone()), fields: [None, None], mark: [mark, mark], lt, poc: [top, bot] }),
            (f, Some(si)) => {
                let s = &mut self.stores[si];
                s.fields[f - 1] = Some(pic.shared.clone());
                s.mark[f - 1] = mark;
                s.poc[f - 1] = poc;
                if cur_long.is_some() {
                    s.lt = lt;
                }
                s.frame = None;
            }
            (f, None) => {
                let mut s = Store { frame_num: if mmco5 { 0 } else { cur.frame_num }, frame: None, fields: [None, None], mark: [0, 0], lt, poc: [poc, poc] };
                s.fields[f - 1] = Some(pic.shared.clone());
                s.mark[f - 1] = mark;
                self.stores.push(s);
            }
        }
        // Stores no longer referenced go (the newest stays: its other field may come).
        let n = self.stores.len();
        let mut k = 0;
        self.stores.retain(|s| {
            k += 1;
            k == n || s.mark != [0, 0]
        });
    }

    /// Gaps in frame_num for an interlaced stream: non-existing frames.
    pub(super) fn gap_interlaced(&mut self, sps: &Sps, frame_num: u32) {
        let max_fn = 1u32 << sps.log2_max_frame_num;
        let prev = self.prev_ref_frame_num;
        if frame_num == prev || frame_num == (prev + 1) % max_fn {
            return;
        }
        let max = sps.max_num_ref_frames.max(1) as usize;
        let mut f = (prev + 1) % max_fn;
        let mut guard = 0;
        while f != frame_num && guard < max_fn {
            guard += 1;
            loop {
                let short = self.stores.iter().filter(|s| s.mark.contains(&1)).count();
                let long = self.stores.iter().filter(|s| !s.mark.contains(&1) && s.mark.contains(&2)).count();
                if short + long < max || short == 0 {
                    break;
                }
                let Some((si, _)) = self.stores.iter().enumerate().filter(|(_, s)| s.mark.contains(&1)).min_by_key(|(_, s)| self.wrap(s, f, max_fn as i32)) else { break };
                for m in self.stores[si].mark.iter_mut().filter(|m| **m == 1) {
                    *m = 0;
                }
            }
            self.stores.retain(|s| s.mark != [0, 0]);
            let id = self.new_pic_id();
            let p = new_ref(id, sps.width_mbs, sps.height_mbs, sps.chroma_format_idc as usize, 0, f, 0);
            p.decoded.set(usize::MAX);
            p.ready.set(usize::MAX);
            if self.fresh {
                self.stand_ins.push(id);
            }
            self.stores.push(Store { frame_num: f, frame: Some(Arc::new(p)), fields: [None, None], mark: [1, 1], lt: 0, poc: [0, 0] });
            if f < self.prev_frame_num {
                self.prev_frame_num_offset += max_fn as i32;
            }
            self.prev_frame_num = f;
            f = (f + 1) % max_fn;
        }
        self.prev_ref_frame_num = (frame_num + max_fn - 1) % max_fn;
    }

    /// Initial reference lists (8.2.4.2) and their modifications (8.2.4.3)
    /// for a picture of an interlaced stream (a field or a frame).
    pub(super) fn lists_interlaced(&mut self, cur: &CurPic, slice_type: u32, num_ref: [usize; 2], mods: &[Vec<(u32, u32)>; 2]) -> HResult<([Vec<Arc<RefPic>>; 2], [Vec<bool>; 2])> {
        let max_fn = 1i32 << cur.sps.log2_max_frame_num;
        let field = cur.field as usize;
        let cur_poc = cur.poc;
        // Entries as (store, parity or 2 for the frame, long).
        type E = (usize, usize, bool);
        let n = self.stores.len();
        let mut lists: [Vec<E>; 2] = [Vec::new(), Vec::new()];
        let frame_poc = |s: &Store, kind: u8| -> i32 {
            // A frame (or a pair) counts the order of its fields marked as references.
            let ps: Vec<i32> = (0..2).filter(|&p| s.mark[p] == kind).map(|p| s.poc[p]).collect();
            ps.into_iter().min().unwrap_or(i32::MAX)
        };
        if field == 0 {
            // Frames: both fields short-term (or both long-term).
            let short: Vec<usize> = (0..n).filter(|&i| self.stores[i].mark == [1, 1]).collect();
            let mut long: Vec<usize> = (0..n).filter(|&i| self.stores[i].mark == [2, 2]).collect();
            long.sort_by_key(|&i| self.stores[i].lt);
            if slice_type == 0 {
                let mut s = short;
                s.sort_by_key(|&i| std::cmp::Reverse(self.wrap(&self.stores[i], cur.frame_num, max_fn)));
                lists[0] = s.into_iter().map(|i| (i, 2, false)).collect();
                lists[0].extend(long.iter().map(|&i| (i, 2, true)));
            } else {
                let poc = |i: usize| self.stores[i].poc[0].min(self.stores[i].poc[1]);
                let mut before: Vec<usize> = short.iter().copied().filter(|&i| poc(i) < cur_poc).collect();
                let mut after: Vec<usize> = short.iter().copied().filter(|&i| poc(i) > cur_poc).collect();
                before.sort_by_key(|&i| std::cmp::Reverse(poc(i)));
                after.sort_by_key(|&i| poc(i));
                let l = |a: &[usize], b: &[usize]| -> Vec<E> { a.iter().chain(b).map(|&i| (i, 2, false)).chain(long.iter().map(|&i| (i, 2, true))).collect() };
                lists = [l(&before, &after), l(&after, &before)];
            }
        } else {
            // Fields: frames ordered, then their fields taken by alternating parity, own parity first.
            let same = field - 1;
            let alternate = |me: &Self, frames: &[usize], kind: u8, long: bool| -> Vec<E> {
                let has = |i: usize, p: usize| me.stores[i].mark[p] == kind;
                let (mut a, mut b) = (0usize, 0usize);
                let mut out = Vec::new();
                let mut want_same = true;
                loop {
                    let next = |from: &mut usize, p: usize| -> Option<usize> {
                        while *from < frames.len() {
                            let i = frames[*from];
                            *from += 1;
                            if has(i, p) {
                                return Some(i);
                            }
                        }
                        None
                    };
                    let (from, p) = if want_same { (&mut a, same) } else { (&mut b, 1 - same) };
                    match next(from, p) {
                        Some(i) => out.push((i, p, long)),
                        None => {
                            // This parity has run out: the rest of the other, in order.
                            let (from, p) = if want_same { (&mut b, 1 - same) } else { (&mut a, same) };
                            while let Some(i) = next(from, p) {
                                out.push((i, p, long));
                            }
                            break;
                        }
                    }
                    want_same = !want_same;
                }
                out
            };
            let short: Vec<usize> = (0..n).filter(|&i| self.stores[i].mark.contains(&1)).collect();
            let mut long: Vec<usize> = (0..n).filter(|&i| self.stores[i].mark.contains(&2)).collect();
            long.sort_by_key(|&i| self.stores[i].lt);
            let long_f = alternate(self, &long, 2, true);
            if slice_type == 0 {
                let mut s = short;
                s.sort_by_key(|&i| std::cmp::Reverse(self.wrap(&self.stores[i], cur.frame_num, max_fn)));
                lists[0] = alternate(self, &s, 1, false);
                lists[0].extend(long_f.iter().copied());
            } else {
                let poc = |i: usize| frame_poc(&self.stores[i], 1);
                let mut before: Vec<usize> = short.iter().copied().filter(|&i| poc(i) <= cur_poc).collect();
                let mut after: Vec<usize> = short.iter().copied().filter(|&i| poc(i) > cur_poc).collect();
                before.sort_by_key(|&i| std::cmp::Reverse(poc(i)));
                after.sort_by_key(|&i| poc(i));
                let l = |a: &[usize], b: &[usize]| -> Vec<usize> { a.iter().chain(b).copied().collect() };
                let mut l0 = alternate(self, &l(&before, &after), 1, false);
                let mut l1 = alternate(self, &l(&after, &before), 1, false);
                l0.extend(long_f.iter().copied());
                l1.extend(long_f.iter().copied());
                lists = [l0, l1];
            }
        }
        if slice_type == 1 && lists[1].len() > 1 && lists[0] == lists[1] {
            lists[1].swap(0, 1);
        }
        // Modifications.
        let curr_pic_num = if field == 0 { cur.frame_num as i32 } else { 2 * cur.frame_num as i32 + 1 };
        let max_pic_num = if field == 0 { max_fn } else { 2 * max_fn };
        for list in 0..2 {
            let mut pred = curr_pic_num;
            for (idx, &(op, v)) in mods[list].iter().enumerate() {
                let e: E = if op == 2 {
                    let mut found = None;
                    for (i, s) in self.stores.iter().enumerate() {
                        for p in 0..2 {
                            let ltn = if field == 0 { s.lt as i32 } else if p + 1 == field { 2 * s.lt as i32 + 1 } else { 2 * s.lt as i32 };
                            let ok = if field == 0 { s.mark == [2, 2] } else { s.mark[p] == 2 };
                            if ok && ltn == v as i32 && found.is_none() {
                                found = Some((i, if field == 0 { 2 } else { p }, true));
                            }
                        }
                    }
                    found.ok_or("reference list modification names a missing long-term picture")?
                } else {
                    let abs = v as i32 + 1;
                    let mut nw = if op == 0 { pred - abs } else { pred + abs };
                    if nw < 0 {
                        nw += max_pic_num;
                    } else if nw >= max_pic_num {
                        nw -= max_pic_num;
                    }
                    pred = nw;
                    let x = if nw > curr_pic_num { nw - max_pic_num } else { nw };
                    let mut found = None;
                    for (i, s) in self.stores.iter().enumerate() {
                        let w = self.wrap(s, cur.frame_num, max_fn);
                        for p in 0..2 {
                            let pn = if field == 0 { w } else if p + 1 == field { 2 * w + 1 } else { 2 * w };
                            let ok = if field == 0 { s.mark == [1, 1] } else { s.mark[p] == 1 };
                            if ok && pn == x && found.is_none() {
                                found = Some((i, if field == 0 { 2 } else { p }, false));
                            }
                        }
                    }
                    found.ok_or("reference list modification names a missing picture")?
                };
                let l = &mut lists[list];
                l.insert(idx.min(l.len()), e);
                let mut k = idx + 1;
                while k < l.len() {
                    if l[k] == e {
                        l.remove(k);
                    } else {
                        k += 1;
                    }
                }
            }
            lists[list].truncate(num_ref[list]);
        }
        // The pictures themselves.
        let mut out: [Vec<Arc<RefPic>>; 2] = [Vec::new(), Vec::new()];
        let mut lt: [Vec<bool>; 2] = [Vec::new(), Vec::new()];
        for list in 0..2 {
            for &(si, p, long) in &lists[list].clone() {
                let pic = if p == 2 { self.frame_view(si) } else { self.field_view(si, p) };
                out[list].push(pic.ok_or("a reference picture is missing a field")?);
                lt[list].push(long);
            }
        }
        Ok((out, lt))
    }
}
