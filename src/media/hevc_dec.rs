// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! HEVC decoding of whole pictures (H.265 8.1 - 8.3): parameter sets, picture
//! order count, reference picture sets and the decoded picture buffer,
//! reference picture lists, RASL skipping, then each slice segment through
//! hevc_ctu and the in-loop filters at the end of each picture.

use super::hevc::{nal_header, nut, parse_slice_header, pic_order_cnt, HResult, ParamSets, Pps, SliceHeader, SliceType, Sps};
use super::hevc_ctu::{decode_slice_segment, InterSlice, PicState, Picture};
use super::hevc_inter::{PicSlot, RefPic, Stored};
use std::sync::Arc;

/// Pictures for a graphics card to decode (this decoder reads their headers).
#[cfg(any(target_os = "linux", test))]
#[path = "hevc_plan.rs"]
pub mod plan;

/// TIEPHOID_HEVC_PROF: time spent decoding slices / filtering (profiling).
pub static PROF: [std::sync::atomic::AtomicU64; 3] = [std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0), std::sync::atomic::AtomicU64::new(0)];

fn prof_add(k: usize, t0: std::time::Instant) {
    if super::hevc_ctu::profiling() {
        PROF[k].fetch_add(t0.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mark {
    Unused,
    Short,
    Long,
}

struct DpbPic {
    pic: Arc<PicSlot>,
    motion: Arc<Vec<Stored>>,
    poc: i32,
    id: u32,
    mark: Mark,
    w4: usize,
}

struct Cur {
    st: PicState,
    sps: Sps,
    pps: Pps,
    id: u32,
    /// PicOutputFlag (pic_output_flag of its slices).
    output: bool,
    sets: Sets,
}

/// A picture's order count and its reference sets (places in the picture
/// buffer), for the slices' lists.
#[derive(Default)]
struct Sets {
    poc: i32,
    before: Vec<usize>,
    after: Vec<usize>,
    long: Vec<usize>,
}

/// A finished picture in decoding order: sort by (cvs, poc) for display order
/// (the tests do; the app's source keeps its own order).
#[cfg_attr(not(test), allow(dead_code))]
pub struct Decoded {
    pub pic: Arc<Picture>,
    pub poc: i32,
    /// Coded video sequence number (POC restarts with each).
    pub cvs: u32,
    /// Whether the output process (C.5.2) shows it: false for pictures with
    /// pic_output_flag 0 and ones an IRAP's no_output_of_prior_pics drops.
    pub output: bool,
    id: u32,
}

/// A parsed picture handed to the finishing thread.
struct Job {
    st: PicState,
    sps: Sps,
    pps: Pps,
    slot: Arc<PicSlot>,
    poc: i32,
    cvs: u32,
    id: u32,
}

/// Pictures finished at once (each waits for its references first; one
/// picture's rebuilding alone leaves most cores idle).
const FINISHERS: usize = 3;

/// The threads that finish pictures (samples, then the in-loop filters)
/// while the next pictures are parsed; results come back in decoding order.
struct Finisher {
    tx: std::sync::mpsc::Sender<(u64, Job)>,
    rx: std::sync::mpsc::Receiver<(u64, Decoded, PicState)>,
    /// Pictures handed out / handed back so far (sequence numbers).
    sent: u64,
    given: u64,
    /// Finished pictures waiting for an earlier one.
    early: std::collections::BTreeMap<u64, Decoded>,
}

impl Finisher {
    fn new() -> Finisher {
        let (tx, jobs) = std::sync::mpsc::channel::<(u64, Job)>();
        let jobs = Arc::new(std::sync::Mutex::new(jobs));
        let (done_tx, rx) = std::sync::mpsc::channel();
        let mut started = 0;
        for i in 0..FINISHERS {
            let (jobs, done_tx) = (jobs.clone(), done_tx.clone());
            let ok = std::thread::Builder::new().name(format!("tiephoid-hevc-finish-{i}")).spawn(move || loop {
                let next = jobs.lock().unwrap_or_else(|e| e.into_inner()).recv();
                let Ok((seq, mut j)) = next else { break };
                j.st.wait_for_references();
                let t0 = std::time::Instant::now();
                // Damaged data that makes finishing panic: the picture as far as
                // it got (its slot must be filled, and this worker must live on).
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| j.st.finish(&j.sps, &j.pps)));
                prof_add(1, t0);
                let pic = Arc::new(std::mem::replace(&mut j.st.pic, Picture { w: 0, h: 0, cw: 0, ch: 0, planes: [Vec::new(), Vec::new(), Vec::new()], bit_depth: 8, bit_depth_c: 8, crop: [0; 4], fmt: 1 }));
                j.slot.set(pic.clone());
                j.st.motion_shared = None;
                if done_tx.send((seq, Decoded { pic, poc: j.poc, cvs: j.cvs, output: true, id: j.id }, j.st)).is_err() {
                    break;
                }
            });
            started += usize::from(ok.is_ok());
        }
        // Without these threads no picture would ever finish: not starting any is an error.
        assert!(started > 0, "could not start the HEVC finishing threads");
        Finisher { tx, rx, sent: 0, given: 0, early: Default::default() }
    }
}

#[derive(Default)]
pub struct HevcDecoder {
    pub ps: ParamSets,
    dpb: Vec<DpbPic>,
    next_id: u32,
    prev_tid0_poc: i32,
    started: bool,
    skip_rasl: bool,
    skipping: bool,
    cur: Option<Cur>,
    prev_sh: Option<SliceHeader>,
    cvs: u32,
    started_count: u64,
    /// The last picture's state, and samples / motion of pictures no longer
    /// used, for the next picture (no fresh tables per picture).
    spare: Option<PicState>,
    free: Vec<([Vec<u16>; 3], Vec<Stored>)>,
    /// Pictures out of the picture buffer that a picture still being finished
    /// may read: their memory is reused once nothing holds them.
    limbo: Vec<(Arc<PicSlot>, Arc<Vec<Stored>>)>,
    finisher: Option<Finisher>,
    /// The output process (C.5.2): pictures "needed for output" (id, POC,
    /// PicLatencyCount), the decisions made (id: output or dropped), its limits
    /// (sps_max_num_reorder_pics, _latency_increase_plus1, _dec_pic_buffering),
    /// and finished pictures waiting (in decoding order) for their decision.
    pending: Vec<(u32, i32, u32)>,
    fate: std::collections::HashMap<u32, bool>,
    limits: (usize, u32, usize),
    held: std::collections::VecDeque<Decoded>,
    /// Only headers are read (see `plan`): the pictures have no samples.
    headers_only: bool,
}

/// A finished picture waits for its output, or isn't shown (C.5.2.3).
fn await_output(pending: &mut Vec<(u32, i32, u32)>, fate: &mut std::collections::HashMap<u32, bool>, id: u32, poc: i32, output: bool) {
    if output {
        pending.iter_mut().filter(|p| p.1 > poc).for_each(|p| p.2 += 1);
        pending.push((id, poc, 0));
    } else {
        fate.insert(id, false);
    }
}

impl HevcDecoder {
    /// Feeds one NAL unit (without start code / length). Returns a picture when
    /// one finishes (the previous picture, once the next one starts).
    pub fn decode_nal(&mut self, nal: &[u8]) -> HResult<Option<Decoded>> {
        let Some((t, layer, tid)) = nal_header(nal) else { return Ok(self.pop_ready(false)) };
        // (Other layers, such as a second eye's view, are no part of the main picture.)
        if layer != 0 {
            return Ok(self.pop_ready(false));
        }
        if t >= 32 {
            if t == nut::VPS || t == nut::SPS || t == nut::PPS {
                self.ps.add(nal)?;
            }
            if t == nut::EOS {
                // The next picture starts afresh (and, being an IRAP that does, decides
                // what happens to the pictures still waiting: C.5.2.2).
                self.started = false;
            }
            return Ok(self.pop_ready(false));
        }
        if t > nut::RSV_IRAP_23 {
            return Ok(self.pop_ready(false)); // reserved VCL types
        }
        let (d, ep) = super::hevc::rbsp_ep(&nal[2..]);
        let sh = parse_slice_header(&d, t, &self.ps.sps, &self.ps.pps, self.prev_sh.as_ref())?;
        if sh.first_in_pic {
            let fin = self.finish(false);
            self.held.extend(fin);
            let t0 = std::time::Instant::now();
            self.start_picture(&sh, t, tid)?;
            prof_add(2, t0);
        }
        if !self.skipping {
            let cur = self.cur.as_mut().ok_or("slice without a picture")?;
            let pps = self.ps.pps.get(&sh.pps_id).ok_or("missing PPS")?.clone();
            let sps = self.ps.sps.get(&pps.sps_id).ok_or("missing SPS")?.clone();
            let inter = if sh.slice_type != SliceType::I { Some(Self::lists(&self.dpb, &cur.sets, &sh)?) } else { None };
            let t0 = std::time::Instant::now();
            decode_slice_segment(&sps, &pps, &sh, &d, &ep, &mut cur.st, inter.as_ref())?;
            prof_add(0, t0);
        }
        self.prev_sh = Some(sh);
        Ok(self.pop_ready(false))
    }

    /// The oldest finished picture once its output is decided (all of them at the end).
    fn pop_ready(&mut self, all: bool) -> Option<Decoded> {
        let id = self.held.front()?.id;
        let fate = self.fate.remove(&id);
        if fate.is_none() && !all {
            return None;
        }
        let mut d = self.held.pop_front()?;
        d.output = fate.unwrap_or(true);
        Some(d)
    }

    /// "Bumping" (C.5.2.4): the waiting picture with the smallest POC is shown.
    fn bump(&mut self) {
        if let Some(i) = (0..self.pending.len()).min_by_key(|&i| self.pending[i].1) {
            let (id, _, _) = self.pending.remove(i);
            self.fate.insert(id, true);
        }
    }

    /// Every waiting picture shown (`show`) or dropped.
    fn bump_all(&mut self, show: bool) {
        for (id, _, _) in self.pending.drain(..) {
            self.fate.insert(id, show);
        }
    }

    /// Bumping while too many pictures wait or one waited too long (C.5.2.2 /
    /// C.5.2.3); `storage`: also while the picture buffer is full.
    fn bump_while_over(&mut self, storage: bool) {
        let (reorder, lat1, dpb_size) = self.limits;
        loop {
            let latency = lat1 != 0 && self.pending.iter().any(|p| p.2 >= reorder as u32 + lat1 - 1);
            let held: usize = self.dpb.len() + self.pending.iter().filter(|p| !self.dpb.iter().any(|d| d.id == p.0)).count();
            if self.pending.is_empty() || !(self.pending.len() > reorder || latency || (storage && held >= dpb_size)) {
                break;
            }
            self.bump();
        }
    }

    /// Pictures begun so far (skipped RASL pictures don't count).
    pub fn pictures_started(&self) -> u64 {
        self.started_count
    }

    /// The pictures still on their way (call at the end of the stream), in decoding order.
    pub fn flush(&mut self) -> Vec<Decoded> {
        let fin = self.finish(true);
        self.held.extend(fin);
        self.bump_all(true);
        let mut out = Vec::new();
        while let Some(d) = self.pop_ready(true) {
            out.push(d);
        }
        out
    }

    /// Hands the parsed picture to the finishing thread (its motion goes to
    /// the picture buffer now, its samples when finished) and returns the
    /// picture before it once that is finished (all of them when `all`).
    fn finish(&mut self, all: bool) -> Vec<Decoded> {
        let fin = self.finisher.get_or_insert_with(Finisher::new);
        if let Some(mut c) = self.cur.take() {
            let w4 = c.sps.width.div_ceil(4) as usize;
            let motion = Arc::new(std::mem::take(&mut c.st.motion));
            c.st.motion_shared = Some(motion.clone());
            let slot = Arc::new(PicSlot::default());
            self.dpb.push(DpbPic { pic: slot.clone(), motion, poc: c.sets.poc, id: c.id, mark: Mark::Short, w4 });
            let id = c.id;
            await_output(&mut self.pending, &mut self.fate, id, c.sets.poc, c.output);
            if fin.tx.send((fin.sent, Job { st: c.st, sps: c.sps, pps: c.pps, slot, poc: c.sets.poc, cvs: self.cvs, id })).is_ok() {
                fin.sent += 1;
            }
        }
        let mut out = Vec::new();
        // A few pictures stay in flight (finishing while the next is parsed).
        let keep = if all { 0 } else { FINISHERS as u64 };
        while fin.sent - fin.given > keep {
            if let Some(d) = fin.early.remove(&fin.given) {
                fin.given += 1;
                out.push(d);
                continue;
            }
            match fin.rx.recv() {
                Ok((seq, d, st)) => {
                    self.spare = Some(st);
                    fin.early.insert(seq, d);
                }
                Err(_) => {
                    // (The threads are gone: nothing more will come.)
                    fin.given = fin.sent;
                    fin.early.clear();
                    break;
                }
            }
        }
        self.bump_while_over(false);
        out
    }

    fn start_picture(&mut self, sh: &SliceHeader, t: u8, tid: u8) -> HResult<()> {
        let pps = self.ps.pps.get(&sh.pps_id).ok_or("missing PPS")?.clone();
        let sps = self.ps.sps.get(&pps.sps_id).ok_or("missing SPS")?.clone();
        let Some(sets) = self.begin_picture(sh, t, tid, &sps) else { return Ok(()) };
        // Pictures nothing holds any more give their memory back.
        let mut k = 0;
        while k < self.limbo.len() {
            // (Its samples may still be on their way out as a decoded picture: wait for that too.)
            let unheld = Arc::strong_count(&self.limbo[k].0) == 1 && Arc::strong_count(&self.limbo[k].1) == 1 && self.limbo[k].0.try_get().is_some_and(|p| Arc::strong_count(p) == 1);
            if unheld {
                let (slot, m) = self.limbo.swap_remove(k);
                if let (Ok(slot), Ok(m)) = (Arc::try_unwrap(slot), Arc::try_unwrap(m)) {
                    if let Some(Ok(pic)) = slot.into_inner().map(Arc::try_unwrap) {
                        if self.free.len() < 4 {
                            self.free.push((pic.planes, m));
                        }
                    }
                }
            } else {
                k += 1;
            }
        }
        let (planes, motion) = match self.free.pop() {
            Some((p, m)) => (Some(p), Some(m)),
            None => (None, None),
        };
        let st = self.spare.take().and_then(|st| st.recycle(&sps, &pps, planes, motion)).unwrap_or_else(|| PicState::new(&sps, &pps));
        self.cur = Some(Cur { st, sps, pps, id: self.next_id, output: sh.pic_output, sets });
        Ok(())
    }

    /// The picture's order count and references (8.3.1, 8.3.2), and what
    /// leaves the picture buffer. None for one that is skipped.
    fn begin_picture(&mut self, sh: &SliceHeader, t: u8, tid: u8, sps: &Sps) -> Option<Sets> {
        let irap = sh.is_irap();
        let no_rasl_output = irap && (sh.is_idr() || (nut::BLA_W_LP..=18).contains(&t) || !self.started);
        if no_rasl_output {
            self.cvs += 1;
            self.skip_rasl = !sh.is_idr();
            for p in &mut self.dpb {
                p.mark = Mark::Unused;
            }
        } else if irap {
            self.skip_rasl = false;
        }
        self.started = true;
        // RASL pictures of a CRA we started at can't be decoded (their references are missing).
        self.skipping = (t == 8 || t == nut::RASL_R) && self.skip_rasl;
        if self.skipping {
            return None;
        }
        let max_lsb = 1i32 << sps.log2_max_poc_lsb;
        let poc = if no_rasl_output { if sh.is_idr() { 0 } else { sh.poc_lsb as i32 } } else { pic_order_cnt(sh, sps.log2_max_poc_lsb, self.prev_tid0_poc) };
        // Sub-layer non-reference, RASL and RADL pictures don't anchor the next POC.
        if tid == 0 && !(t <= 14 && t.is_multiple_of(2)) && !(6..=9).contains(&t) {
            self.prev_tid0_poc = poc;
        }
        // Reference picture set (8.3.2): what stays, as short- or long-term.
        let find = |dpb: &[DpbPic], want: i32, lsb_only: bool| dpb.iter().position(|p| p.mark != Mark::Unused && if lsb_only { (p.poc & (max_lsb - 1)) == want } else { p.poc == want });
        let mut keep = vec![Mark::Unused; self.dpb.len()];
        let (mut st_before, mut st_after, mut lt_curr) = (Vec::new(), Vec::new(), Vec::new());
        if !sh.is_idr() {
            for &(lsb_or_poc, used, msb) in &sh.long_term {
                let target = if msb { poc - sh.poc_lsb as i32 + lsb_or_poc } else { lsb_or_poc };
                let i = match find(&self.dpb, target, !msb) {
                    Some(i) => i,
                    None => self.missing(sps, if msb { target } else { poc - 1000 }),
                };
                keep.resize(self.dpb.len(), Mark::Unused);
                keep[i] = Mark::Long;
                if used {
                    lt_curr.push(i);
                }
            }
            for (list, out) in [(&sh.rps.s0, &mut st_before), (&sh.rps.s1, &mut st_after)] {
                for &(delta, used) in list.iter() {
                    let i = match self.dpb.iter().position(|p| p.mark == Mark::Short && p.poc == poc + delta) {
                        Some(i) => i,
                        None => self.missing(sps, poc + delta),
                    };
                    keep.resize(self.dpb.len(), Mark::Unused);
                    if keep[i] == Mark::Unused {
                        keep[i] = Mark::Short;
                    }
                    if used {
                        out.push(i);
                    }
                }
            }
        }
        keep.resize(self.dpb.len(), Mark::Unused);
        for (p, k) in self.dpb.iter_mut().zip(&keep) {
            p.mark = *k;
        }
        // Drop what isn't referenced any more (indices of the sets are re-mapped).
        let mut remap = vec![usize::MAX; self.dpb.len()];
        let mut kept = Vec::new();
        for (i, p) in std::mem::take(&mut self.dpb).into_iter().enumerate() {
            if p.mark != Mark::Unused {
                remap[i] = kept.len();
                kept.push(p);
            } else if self.limbo.len() < 12 && !self.headers_only {
                // Its memory serves a later picture once nothing else holds it.
                self.limbo.push((p.pic, p.motion));
            }
        }
        self.dpb = kept;
        // Output before this picture (C.5.2.2): an IRAP that starts afresh shows
        // (or, with NoOutputOfPriorPicsFlag, drops) every waiting picture; else
        // bumping while there are too many or the buffer is full.
        self.limits = (sps.max_num_reorder as usize, sps.max_latency_increase_plus1, sps.max_dec_pic_buffering as usize);
        if irap && no_rasl_output && self.started_count > 0 {
            // (CRA: NAL type 21, which always drops them.)
            let drop = t == 21 || sh.no_output_of_prior_pics;
            self.bump_all(!drop);
        } else {
            self.bump_while_over(true);
        }
        let map = |v: Vec<usize>| v.into_iter().map(|i| remap[i]).collect::<Vec<_>>();
        self.next_id += 1;
        self.started_count += 1;
        Some(Sets { poc, before: map(st_before), after: map(st_after), long: map(lt_curr) })
    }

    /// A grey stand-in for a reference picture the stream lost (8.3.3).
    fn missing(&mut self, sps: &Sps, poc: i32) -> usize {
        let (w, h) = (sps.width as usize, sps.height as usize);
        self.next_id += 1;
        if self.headers_only {
            self.dpb.push(DpbPic { pic: Default::default(), motion: Default::default(), poc, id: self.next_id, mark: Mark::Short, w4: 0 });
            return self.dpb.len() - 1;
        }
        let pic = Picture::blank(sps, 1u16 << (sps.bit_depth - 1));
        let w4 = w.div_ceil(4);
        self.dpb.push(DpbPic { pic: Arc::new(PicSlot::ready(Arc::new(pic))), motion: Arc::new(vec![Stored::default(); w4 * h.div_ceil(4)]), poc, id: self.next_id, mark: Mark::Short, w4 });
        self.dpb.len() - 1
    }

    /// Reference picture lists of a slice (8.3.4).
    fn lists(dpb: &[DpbPic], sets: &Sets, sh: &SliceHeader) -> HResult<InterSlice> {
        let rp = |(i, lt): (usize, bool)| -> RefPic {
            let p = &dpb[i];
            RefPic { pic: p.pic.clone(), poc: p.poc, id: p.id, long_term: lt || p.mark == Mark::Long, motion: p.motion.clone(), w4: p.w4 }
        };
        Ok(InterSlice { poc: sets.poc, lists: sets.lists(sh)?.map(|l| l.into_iter().map(rp).collect()) })
    }
}

impl Sets {
    /// A slice's lists (8.3.4): (place in the picture buffer, from the long-term set).
    fn lists(&self, sh: &SliceHeader) -> HResult<[Vec<(usize, bool)>; 2]> {
        let total = self.before.len() + self.after.len() + self.long.len();
        if total == 0 {
            return Err("P / B slice with no reference pictures".into());
        }
        let mut lists = [Vec::new(), Vec::new()];
        for (l, list) in lists.iter_mut().enumerate() {
            let n = sh.num_ref_idx[l] as usize;
            if n == 0 {
                continue;
            }
            let (first, second) = if l == 0 { (&self.before, &self.after) } else { (&self.after, &self.before) };
            let order: Vec<(usize, bool)> = first.iter().chain(second).map(|&i| (i, false)).chain(self.long.iter().map(|&i| (i, true))).collect();
            let len = n.max(total);
            for k in 0..n {
                let e = match &sh.list_entry[l] {
                    Some(v) => *v.get(k).ok_or("bad list entry")? as usize,
                    None => k,
                };
                if e >= len {
                    return Err("list entry past the reference set".into());
                }
                list.push(order[e % order.len()]);
            }
        }
        Ok(lists)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::hevc_ctu::annexb_nals;

    /// TIEPHOID_HEVC_ANNEXB=<file.hevc> TIEPHOID_HEVC_REF=<ffmpeg yuv420p>: every
    /// picture (I, P, B) matches the reference, in display order.
    #[test]
    fn stream_matches_the_reference() {
        let (Ok(f), Ok(rf)) = (std::env::var("TIEPHOID_HEVC_ANNEXB"), std::env::var("TIEPHOID_HEVC_REF")) else { return };
        let data = std::fs::read(f).unwrap();
        // TIEPHOID_HEVC_REF=crc: prints each picture's adler32 in display order
        // instead (8-bit; compare with ffmpeg -f framecrc; no big reference file).
        let crc = rf == "crc";
        // TIEPHOID_HEVC_REF=none: no comparison (with TIEPHOID_HEVC_DUMP, for references given as an MD5).
        let none = rf == "none";
        let reference = if crc || none { Vec::new() } else { std::fs::read(rf).unwrap() };
        let mut dec = HevcDecoder::default();
        let mut out = Vec::new();
        let t0 = std::time::Instant::now();
        // TIEPHOID_HEVC_DROP=1: time only, dropping pictures as playback does (they get recycled).
        let drop = std::env::var_os("TIEPHOID_HEVC_DROP").is_some();
        let mut dropped = 0;
        for nal in annexb_nals(&data) {
            if let Some(p) = dec.decode_nal(nal).unwrap() {
                if drop {
                    dropped += 1;
                } else {
                    out.push(p);
                }
            }
        }
        if drop {
            dropped += dec.flush().len();
            let c = &crate::media::hevc_ctu::PROF;
            let fp = &crate::media::hevc_filter::FPROF;
            let ms = |a: &std::sync::atomic::AtomicU64| a.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6;
            eprintln!("{dropped} pictures in {:?} (dropped): slices {:.1} ms, setup {:.1} ms, finishing {:.1} ms (reconstruction {:.1}, strengths {:.1}, deblocking {:.1}, SAO {:.1})", t0.elapsed(), ms(&PROF[0]), ms(&PROF[2]), ms(&PROF[1]), ms(&c[3]), ms(&fp[0]), ms(&fp[1]), ms(&fp[2]));
            return;
        }
        out.extend(dec.flush());
        eprintln!("{} pictures in {:?} (slices {:.1} ms, filters {:.1} ms, picture setup {:.1} ms)", out.len(), t0.elapsed(), PROF[0].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, PROF[1].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, PROF[2].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6);
        let fp = &crate::media::hevc_filter::FPROF;
        eprintln!("  filters: strengths {:.1} ms, deblocking {:.1} ms, SAO {:.1} ms", fp[0].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, fp[1].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, fp[2].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6);
        let c = &crate::media::hevc_ctu::PROF;
        eprintln!("  reconstruction (in filters, on several cores) {:.1} ms; summed over threads: motion comp {:.1} ms, intra / refs {:.1} ms; residual + transform (parsing) {:.1} ms", c[3].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, c[0].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, c[1].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6, c[2].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6);
        out.retain(|p| p.output);
        out.sort_by_key(|p| (p.cvs, p.poc));
        if crc {
            for p in &out {
                let (mut a, mut b) = (0u32, 0u32); // (ffmpeg starts adler32 at 0)
                for c in 0..3 {
                    for v in p.pic.cropped(c).2 {
                        a = (a + v as u32) % 65521;
                        b = (b + a) % 65521;
                    }
                }
                println!("crc 0x{:08x}", (b << 16) | a);
            }
            return;
        }
        // TIEPHOID_HEVC_DUMP=<file>: our pictures as raw planes (same layout as the reference).
        if let Ok(dump) = std::env::var("TIEPHOID_HEVC_DUMP") {
            let mut v = Vec::new();
            for p in &out {
                for c in 0..p.pic.comps() {
                    for x in p.pic.cropped(c).2 {
                        if p.pic.bit_depth.max(p.pic.bit_depth_c) > 8 { v.extend_from_slice(&x.to_le_bytes()) } else { v.push(x as u8) }
                    }
                }
            }
            std::fs::write(dump, v).unwrap();
        }
        if none {
            eprintln!("{} pictures", out.len());
            return;
        }
        let mut off = 0;
        let mut bad_pics = 0;
        for (i, p) in out.iter().enumerate() {
            let mut line = format!("picture {i} (poc {}):", p.poc);
            for c in 0..p.pic.comps() {
                // 8-bit references are bytes; deeper ones (yuv420p10le) two bytes per sample.
                let (w, h, plane) = p.pic.cropped(c);
                let bytes = if p.pic.bit_depth > 8 { 2 } else { 1 };
                let r: Vec<u16> = if bytes == 2 { reference[off..off + 2 * w * h].as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).collect() } else { reference[off..off + w * h].iter().map(|&b| b as u16).collect() };
                off += bytes * w * h;
                let diff = (0..w * h).filter(|&k| plane[k] != r[k]).count();
                match (0..w * h).find(|&k| plane[k] != r[k]) {
                    None => line += " exact",
                    Some(k) => {
                        bad_pics += 1;
                        line += &format!(" {diff} differ from ({}, {})", k % w, k / w);
                    }
                }
            }
            eprintln!("{line}");
        }
        assert_eq!(off, reference.len(), "picture count");
        assert_eq!(bad_pics, 0);
    }
}
