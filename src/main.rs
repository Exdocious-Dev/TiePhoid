// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
// Release builds on Windows are GUI apps (no console window).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// Windows has every platform feature wired up and builds with no unused code.
// The Linux backend doesn't use the GPU drawing, popup windows, file drop and
// hardware paths yet (roadmap: Linux), so their shared parts go unused there.
#![cfg_attr(not(windows), allow(dead_code))]
// Style checks left off on purpose: decoders follow the standards' pseudo-code, where
// index loops, long argument lists and tuple-heavy types read closest to the documents.
#![allow(clippy::needless_range_loop, clippy::too_many_arguments, clippy::type_complexity)]
// Tests: settings built field by field, helper test modules after the main one, the
// `cfg(test)` early returns of the settings / office folders.
#![cfg_attr(test, allow(clippy::field_reassign_with_default, clippy::items_after_test_module, clippy::needless_return))]

//! Tiephoid - a video editor written in pure Rust with zero third-party
//! dependencies. See README.md for the architecture overview.
//!
//! Usage:
//!   tiephoid [files...]          open the editor, importing the given media
//!   tiephoid --probe <files...>  print container/stream info and packet stats

mod icon;
mod app;
mod gfx;
mod media;
mod platform;
mod ui;

use std::path::PathBuf;

fn probe(files: &[String]) -> i32 {
    let mut code = 0;
    for f in files {
        println!("=== {f}");
        let mut dmx = match media::open(std::path::Path::new(f)) {
            Ok(d) => d,
            Err(e) => {
                println!("  error: {e}");
                code = 1;
                continue;
            }
        };
        let info = dmx.info().clone();
        println!("  container {}  duration {:.3}s  size {} bytes", info.container.name(), info.duration, info.file_size);
        for s in &info.streams {
            println!(
                "  #{} track {} {:?} {} [{}] name='{}' lang='{}' {}x{} fps={:.3} rate={} ch={} extradata={}B",
                s.index, s.track_id, s.kind, s.codec.name(), s.codec_tag, s.name, s.language,
                s.width, s.height, s.fps, s.sample_rate, s.channels, s.extradata.len()
            );
            println!("      {}", s.detail);
        }
        // Packet statistics per stream.
        let n = info.streams.len();
        let (mut count, mut keys, mut bytes) = (vec![0u64; n], vec![0u64; n], vec![0u64; n]);
        let (mut first, mut last) = (vec![f64::MAX; n], vec![0f64; n]);
        let start = std::time::Instant::now();
        loop {
            match dmx.next_packet() {
                Ok(Some(p)) => {
                    count[p.stream] += 1;
                    keys[p.stream] += p.key as u64;
                    bytes[p.stream] += p.data.len() as u64;
                    first[p.stream] = first[p.stream].min(p.pts);
                    last[p.stream] = last[p.stream].max(p.pts + p.dur);
                }
                Ok(None) => break,
                Err(e) => {
                    println!("  demux error: {e}");
                    code = 1;
                    break;
                }
            }
        }
        let el = start.elapsed().as_secs_f64();
        for i in 0..n {
            println!(
                "  #{i}: {} packets ({} key) {} bytes, pts {:.3}..{:.3}",
                count[i], keys[i], bytes[i], if count[i] > 0 { first[i] } else { 0.0 }, last[i]
            );
        }
        println!("  demuxed in {:.1} ms", el * 1000.0);
        // Seek check
        if info.duration > 2.0 {
            let t = info.duration / 2.0;
            match dmx.seek(t).and_then(|_| dmx.next_packet()) {
                Ok(Some(p)) => println!("  seek({t:.2}) -> first packet stream #{} pts {:.3} key={}", p.stream, p.pts, p.key),
                Ok(None) => println!("  seek({t:.2}) -> end of stream"),
                Err(e) => println!("  seek error: {e}"),
            }
        }
    }
    code
}

/// `--decode-audio <file> <stream> <out.f32>`: decode one audio stream to raw
/// interleaved f32le (for verification against reference decoders).
fn decode_audio(args: &[String]) -> i32 {
    let [file, stream, out] = args else {
        eprintln!("usage: --decode-audio <file> <stream index> <out.f32>");
        return 2;
    };
    let stream: usize = stream.parse().unwrap_or(1);
    let run = || -> media::Result<(usize, f64, usize)> {
        let mut dmx = media::open(std::path::Path::new(file))?;
        let info = dmx.info().clone();
        let st = info.streams.get(stream).ok_or_else(|| media::MediaError("no such stream".into()))?;
        // Lossless ones: every sample as it is.
        if matches!(st.codec, media::Codec::Alac | media::Codec::Flac) {
            let alac = media::alac::Config::parse(&st.extradata).filter(|_| st.codec == media::Codec::Alac);
            let flac = media::flac::stream_info(&st.extradata);
            let mut dec = alac.map(media::alac::Decoder::new);
            let (mut pcm, mut frames) = (Vec::new(), 0);
            let t0 = std::time::Instant::now();
            while let Some(p) = dmx.next_packet()? {
                if p.stream == stream {
                    match (&mut dec, flac) {
                        (Some(d), _) => d.decode(&p.data, &mut pcm)?,
                        (None, Some((_, ch, bits))) => {
                            media::flac::frame(&p.data, ch, bits, &mut pcm).ok_or_else(|| media::MediaError("a damaged frame".into()))?;
                        }
                        _ => return Err(media::MediaError("the stream's details are missing".into())),
                    }
                    frames += 1;
                }
            }
            let el = t0.elapsed().as_secs_f64();
            std::fs::write(out, pcm.iter().flat_map(|v: &f32| v.to_le_bytes()).collect::<Vec<u8>>()).map_err(|e| media::MediaError(e.to_string()))?;
            return Ok((frames, el, st.channels as usize));
        }
        let mut asc = st.aac.clone().ok_or_else(|| media::MediaError("stream is not AAC".into()))?;
        media::audio::find_he_aac(std::path::Path::new(file), stream, &mut asc);
        let mut dec = media::aac::AacDecoder::new(&asc)?;
        let mut pcm = Vec::new();
        let mut frames = 0;
        let t0 = std::time::Instant::now();
        while let Some(p) = dmx.next_packet()? {
            if p.stream == stream {
                dec.decode(&p.data, &mut pcm)?;
                frames += 1;
            }
        }
        let el = t0.elapsed().as_secs_f64();
        let bytes: Vec<u8> = pcm.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(out, bytes).map_err(|e| media::MediaError(e.to_string()))?;
        Ok((frames, el, dec.channels))
    };
    match run() {
        Ok((frames, el, ch)) => {
            println!("decoded {frames} frames ({ch} ch) in {:.1} ms -> {out}", el * 1000.0);
            0
        }
        Err(e) => {
            println!("error: {e}");
            1
        }
    }
}

/// `--av1-headers <file>`: parse every AV1 frame header and report stats
/// plus self-check failures (trailing bits, tile sizes).
fn av1_headers(args: &[String]) -> i32 {
    use media::av1_frame::{FrameType, HeaderParser};
    let Some(file) = args.first() else {
        eprintln!("usage: --av1-headers <file>");
        return 2;
    };
    let mut dmx = match media::open(std::path::Path::new(file)) {
        Ok(d) => d,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let info = dmx.info().clone();
    let Some(v) = info.streams.iter().find(|s| s.codec == media::Codec::Av1) else {
        println!("no AV1 stream");
        return 1;
    };
    let Some(seq) = v.av1.clone() else {
        println!("no AV1 sequence header");
        return 1;
    };
    let vi = v.index;
    let mut p = HeaderParser::new(seq);
    let (mut tus, mut frames, mut shown, mut errors, mut tiles) = (0, 0, 0, 0, 0);
    let mut types = [0usize; 4];
    let (mut existing, mut qmin, mut qmax) = (0, 255, 0);
    let (mut cdef, mut lr, mut sup, mut grain, mut seg, mut warped, mut refsel) = (0, 0, 0, 0, 0, 0, 0);
    let mut unref = 0usize;
    let mut sizes = std::collections::BTreeSet::new();
    let mut shown_types = String::new();
    // Inter-frame tool census.
    let (mut switchable_motion, mut skip_mode, mut ref_mvs, mut hp_mv, mut int_mv, mut dq, mut dlf, mut txsel, mut redtx) = (0, 0, 0, 0, 0, 0, 0, 0, 0);
    let mut interp = [0usize; 5];
    let mut gm = 0;
    let mut primary_none = 0;
    let mut err_res = 0;
    let t0 = std::time::Instant::now();
    while let Ok(Some(pk)) = dmx.next_packet() {
        if pk.stream != vi {
            continue;
        }
        tus += 1;
        let rep = p.parse_tu(&pk.data);
        tiles += rep.tiles;
        for e in &rep.errors {
            errors += 1;
            if errors <= 10 {
                println!("  TU {tus}: {e}");
            }
        }
        for h in &rep.headers {
            if h.show_existing_frame {
                existing += 1;
                shown += 1;
                if shown_types.len() < 120 {
                    shown_types.push('E');
                }
                continue;
            }
            frames += 1;
            types[h.frame_type as usize] += 1;
            if h.show_frame {
                shown += 1;
                if shown_types.len() < 120 {
                    shown_types.push(match h.frame_type {
                        FrameType::Key => 'K',
                        FrameType::Inter => 'P',
                        FrameType::IntraOnly => 'I',
                        FrameType::Switch => 'S',
                    });
                }
            }
            if h.frame_type == FrameType::Key && types[0] <= 2 {
                println!(
                    "  key frame: q={} qm={} sct={} intrabc={} dq={} dlf={} txsel={} redtx={} lf={:?} sharp={} cdef_bits={} damp={} y={:?} uv={:?} dqy={} dqu={}/{} 128sb={} filt_intra={} edge={} cdf_upd={}",
                    h.base_q_idx, h.using_qmatrix, h.allow_screen_content_tools, h.allow_intrabc, h.delta_q_present, h.delta_lf_present,
                    h.tx_mode_select, h.reduced_tx_set, h.loop_filter_level, h.loop_filter_sharpness, h.cdef_bits, h.cdef_damping,
                    h.cdef_y_strengths, h.cdef_uv_strengths, h.delta_q_y_dc, h.delta_q_u_dc, h.delta_q_u_ac,
                    p.seq.use_128x128_superblock, p.seq.enable_filter_intra, p.seq.enable_intra_edge_filter, !h.disable_cdf_update
                );
            }
            qmin = qmin.min(h.base_q_idx);
            qmax = qmax.max(h.base_q_idx);
            sizes.insert((h.upscaled_width, h.frame_height, h.tile.cols, h.tile.rows));
            cdef += h.cdef_y_strengths.iter().any(|s| s.0 + s.1 > 0) as usize;
            lr += h.restoration_type.iter().any(|t| *t != media::av1_frame::RestorationType::None) as usize;
            sup += h.use_superres as usize;
            grain += h.film_grain.apply_grain as usize;
            seg += h.segmentation_enabled as usize;
            warped += h.allow_warped_motion as usize;
            refsel += h.reference_select as usize;
            unref += (h.refresh_frame_flags == 0) as usize;
            if !h.frame_type.is_intra() {
                switchable_motion += h.is_motion_mode_switchable as usize;
                skip_mode += h.skip_mode_present as usize;
                ref_mvs += h.use_ref_frame_mvs as usize;
                hp_mv += h.allow_high_precision_mv as usize;
                int_mv += h.force_integer_mv as usize;
                interp[(h.interpolation_filter as usize).min(4)] += 1;
                gm += h.gm_type.iter().skip(1).any(|t| *t != 0) as usize;
            }
            dq += h.delta_q_present as usize;
            dlf += h.delta_lf_present as usize;
            txsel += h.tx_mode_select as usize;
            redtx += h.reduced_tx_set as usize;
            primary_none += (h.primary_ref_frame == 7) as usize;
            err_res += h.error_resilient_mode as usize;
        }
    }
    println!("=== {file}");
    println!("  temporal units {tus}, coded frames {frames}, shown frames {shown} (show-existing {existing})");
    println!("  frame types: key {} inter {} intra-only {} switch {}", types[0], types[1], types[2], types[3]);
    println!("  sizes/tiles: {sizes:?}, total tiles {tiles}");
    println!("  base_q_idx {qmin}..{qmax}; frames using CDEF {cdef}, loop restoration {lr}, superres {sup}, film grain {grain}, segmentation {seg}, warped {warped}, compound refs {refsel}, not referenced (refresh 0) {unref}");
    println!("  first shown: {shown_types}");
    let sq = &p.seq;
    println!(
        "  sequence: 128sb={} filter_intra={} edge_filter={} interintra={} masked={} warped={} dual_filter={} order_hint={}({} bits) jnt_comp={} ref_frame_mvs={} superres={} cdef={} restoration={} grain={}",
        sq.use_128x128_superblock, sq.enable_filter_intra, sq.enable_intra_edge_filter, sq.enable_interintra_compound, sq.enable_masked_compound,
        sq.enable_warped_motion, sq.enable_dual_filter, sq.enable_order_hint, sq.order_hint_bits, sq.enable_jnt_comp, sq.enable_ref_frame_mvs,
        sq.enable_superres, sq.enable_cdef, sq.enable_restoration, sq.film_grain_params_present
    );
    println!(
        "  inter frames: switchable motion mode {switchable_motion}, skip mode {skip_mode}, ref-frame mvs {ref_mvs}, high-precision mv {hp_mv}, integer mv {int_mv}, global motion {gm}, interp filters [8tap {}, smooth {}, sharp {}, bilinear {}, switchable {}]",
        interp[0], interp[1], interp[2], interp[3], interp[4]
    );
    println!("  all frames: delta q {dq}, delta lf {dlf}, tx select {txsel}, reduced tx set {redtx}, primary ref none {primary_none}, error resilient {err_res}");
    println!("  self-check errors: {errors}   ({:.1} ms)", t0.elapsed().as_secs_f64() * 1000.0);
    (errors > 0) as i32
}

/// A message for the user outside the main window (installer result).
fn show_message(msg: &str, ok: bool) {
    #[cfg(windows)]
    {
        #[link(name = "user32")]
        extern "system" {
            fn MessageBoxW(h: *mut std::ffi::c_void, text: *const u16, caption: *const u16, flags: u32) -> i32;
        }
        let w = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
        let (text, caption) = (w(msg), w("Tiephoid"));
        // SAFETY: both UTF-16 buffers stay alive for the MessageBoxW call; hwnd is null (no owner).
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), if ok { 0x40 } else { 0x10 });
        }
    }
    #[cfg(not(windows))]
    {
        println!("{msg}");
        platform::tell_user(msg, !ok);
    }
}

/// Release builds use the GUI subsystem on Windows; attach to the parent
/// console so the command-line tools can print.
fn attach_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn AttachConsole(pid: u32) -> i32;
        }
        // SAFETY: AttachConsole only takes a process id; failure is ignored (no console to attach).
        unsafe {
            AttachConsole(0xFFFF_FFFF); // ATTACH_PARENT_PROCESS
        }
    }
}

/// `--av1-decode <file> <out.yuv> [frames]`: decode AV1 frames to raw I420.
/// `--h264-encode <in.yuv> <W>x<H> <fps> <out.mp4> [qp | <n>k for kbit/s] [rec.yuv]`:
/// Tiephoid's own H.264 encoder on raw I420 frames; prints size, speed and PSNR,
/// and optionally writes the encoder's rebuilt pictures (to compare decoders with).
fn h264_encode(args: &[String]) -> i32 {
    let (Some(input), Some(size), Some(fps), Some(out)) = (args.first(), args.get(1), args.get(2), args.get(3)) else {
        eprintln!("usage: --h264-encode <in.yuv> <W>x<H> <fps> <out.mp4> [qp | 4000k] [rec.yuv]");
        return 2;
    };
    let Some((w, h)) = size.split_once('x').and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))) else {
        eprintln!("bad size {size}");
        return 2;
    };
    let fps: f64 = fps.parse().unwrap_or(30.0);
    let (qp, bitrate) = match args.get(4) {
        Some(q) if q.ends_with('k') => (26, q.trim_end_matches('k').parse::<u64>().unwrap_or(4000) * 1000),
        Some(q) => (q.parse().unwrap_or(26), 0),
        None => (26, 0),
    };
    // A video file instead of raw I420: its H.264 pictures through our decoder
    // (TIEPHOID_ENC_FRAMES of them, 240 unless set), in display order.
    let is_raw = input.to_ascii_lowercase().ends_with(".yuv");
    let data = if is_raw {
        match std::fs::read(input) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{input}: {e}");
                return 1;
            }
        }
    } else {
        let max: usize = std::env::var("TIEPHOID_ENC_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(240);
        match decoded_frames(input, w, h, max) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("{input}: {e}");
                return 1;
            }
        }
    };
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let fsz = w * h + 2 * cw * ch;
    let mut enc = media::h264_enc::Encoder::new(media::h264_enc::Settings { width: w, height: h, fps, bitrate, qp, gop: std::env::var("TIEPHOID_ENC_GOP").ok().and_then(|v| v.parse().ok()).unwrap_or((fps * 2.0).round() as u32), cabac: std::env::var_os("TIEPHOID_CAVLC").is_none(), bframes: std::env::var_os("TIEPHOID_NO_B").is_none() });
    let spec = media::mp4_write::TrackSpec::Video { kind: media::mp4_write::VideoKind::H264, width: w as u16, height: h as u16, config: enc.avcc(), timescale: 90_000 };
    let mut mux = match media::mp4_write::Mp4Mux::create(std::path::Path::new(out), &[spec]) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{out}: {e}");
            return 1;
        }
    };
    let mut rec_out = args.get(5).map(|_| Vec::new());
    let dur = (90_000.0 / fps).round() as u32;
    let t0 = std::time::Instant::now();
    let (mut bytes, mut n, mut se) = (0usize, 0usize, 0f64);
    enc.keep_rebuilt(true);
    let frames: Vec<&[u8]> = data.chunks_exact(fsz).collect();
    let mut shown: Vec<(u64, [Vec<u8>; 3])> = Vec::new();
    let mut written = 0u64;
    for k in 0..=frames.len() {
        let coded = match frames.get(k) {
            Some(f) => {
                let (y, rest) = f.split_at(w * h);
                let (u, v) = rest.split_at(cw * ch);
                enc.push(y, u, v)
            }
            None => enc.flush(),
        };
        for c in coded {
            bytes += c.data.len();
            // Shown at its display time (B pictures come after the picture they precede).
            let cts = (c.display + enc.delay()).saturating_sub(written) as u32 * dur;
            if let Err(e) = mux.write(0, &c.data, dur, cts, c.key) {
                eprintln!("{out}: {e}");
                return 1;
            }
            written += 1;
            if let Some(r) = c.rebuilt {
                let src = &frames[c.display as usize][..w * h];
                let e = r[0].iter().zip(src).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>();
                se += e;
                if std::env::var_os("TIEPHOID_ENC_PERFRAME").is_some() {
                    let m = e / (w * h) as f64;
                    eprintln!("frame {} {} {:.2} dB {} bytes", c.display, if c.key { "I" } else { "P/B" }, 10.0 * (65025.0 / m.max(1e-9)).log10(), c.data.len());
                }
                shown.push((c.display, r));
            }
            n += 1;
        }
    }
    shown.sort_by_key(|s| s.0);
    if let Some(r) = rec_out.as_mut() {
        for (_, planes) in &shown {
            for p in planes {
                r.extend_from_slice(p);
            }
        }
    }
    if let Err(e) = mux.finish() {
        eprintln!("{out}: {e}");
        return 1;
    }
    if let (Some(path), Some(r)) = (args.get(5), rec_out) {
        let _ = std::fs::write(path, r); // a check file only
    }
    let secs = t0.elapsed().as_secs_f64();
    let mse = se / (n.max(1) * w * h) as f64;
    println!(
        "{n} pictures in {:.2} s ({:.1} fps), {:.0} kbit/s, luma PSNR {:.2} dB",
        secs,
        n as f64 / secs.max(1e-9),
        bytes as f64 * 8.0 / (n.max(1) as f64 / fps) / 1000.0,
        if mse > 0.0 { 10.0 * (255.0f64 * 255.0 / mse).log10() } else { 99.0 }
    );
    0
}

/// The first `max` pictures of a file's H.264 video, decoded by Tiephoid's
/// decoder, as I420 of the given size (which must be the stream's), in display order.
fn decoded_frames(file: &str, w: usize, h: usize, max: usize) -> Result<Vec<u8>, String> {
    let mut dmx = media::open(std::path::Path::new(file)).map_err(|e| e.to_string())?;
    let info = dmx.info().clone();
    let v = info.streams.iter().find(|s| s.codec == media::Codec::H264).ok_or("no H.264 stream")?;
    let mut dec = media::h264::H264Decoder::new(&v.extradata).map_err(|e| e.to_string())?;
    let mut pics: Vec<((usize, i32), Vec<u8>)> = Vec::new();
    let mut run = 0usize;
    while let Some(p) = dmx.next_packet().map_err(|e| e.to_string())? {
        if p.stream != v.index {
            continue;
        }
        if p.key {
            run += 1;
        }
        if let Some((f, poc)) = dec.decode(&p.data).map_err(|e| e.to_string())? {
            if f.width != w || f.height != h {
                return Err(format!("the video is {}x{}", f.width, f.height));
            }
            pics.push(((run, poc), f.to_yuv8()));
        }
        // (A few extra for the reordering, then the display order's first `max`.)
        if pics.len() >= max + 16 {
            break;
        }
    }
    pics.sort_by_key(|p| p.0);
    Ok(pics.into_iter().take(max).flat_map(|p| p.1).collect())
}

/// --vp9-decode <file> <out.yuv | NUL | crc | crc16> [max frames]: Tiephoid's
/// own VP9 decoder on a file ("crc": ffmpeg framecrc-style adler32 per frame).
fn vp9_decode(args: &[String]) -> i32 {
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --vp9-decode <file> <out.yuv | NUL | crc | crc16> [max frames]");
        return 2;
    };
    let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let mut dmx = match media::open(std::path::Path::new(file)) {
        Ok(d) => d,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let info = dmx.info().clone();
    let Some(v) = info.streams.iter().find(|s| s.codec == media::Codec::Vp9) else {
        println!("no VP9 stream");
        return 1;
    };
    let mut dec = media::vp9::Vp9Decoder::new();
    let mut yuv = Vec::new();
    let keep = !(out.eq_ignore_ascii_case("nul") || out == "crc" || out == "crc16");
    let mut n = 0;
    let t0 = std::time::Instant::now();
    'packets: while let Ok(Some(p)) = dmx.next_packet() {
        if p.stream != v.index {
            continue;
        }
        let frames = match dec.decode(&p.data) {
            Ok(f) => f,
            Err(e) => {
                println!("stopped after {n} frame(s): {e}");
                return 1;
            }
        };
        for f in frames {
            if n >= max {
                break 'packets;
            }
            if out == "crc" || out == "crc16" {
                let d = if out == "crc16" { f.to_yuv16le() } else { f.to_yuv8() };
                let (mut a, mut b) = (0u32, 0u32);
                for chunk in d.chunks(5552) {
                    for &v in chunk {
                        a += v as u32;
                        b += a;
                    }
                    a %= 65521;
                    b %= 65521;
                }
                println!("{n} 0x{:08x}", (b << 16) | a);
            } else if keep {
                yuv.extend_from_slice(&f.to_yuv8());
            }
            n += 1;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    println!("{n} frames in {secs:.2} s ({:.1} ms/frame)", secs * 1000.0 / n.max(1) as f64);
    if keep {
        if let Err(e) = std::fs::write(out, &yuv) {
            println!("error writing {out}: {e}");
            return 1;
        }
    }
    0
}

fn av1_decode(args: &[String]) -> i32 {
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --av1-decode <file> <out.yuv> [max frames]");
        return 2;
    };
    let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(1);
    let keys_only = args.get(3).map(|s| s == "keys").unwrap_or(false);
    let mut dmx = match media::open(std::path::Path::new(file)) {
        Ok(d) => d,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let info = dmx.info().clone();
    let Some(v) = info.streams.iter().find(|s| s.codec == media::Codec::Av1) else {
        println!("no AV1 stream");
        return 1;
    };
    let mut dec = media::av1_decode::Av1Decoder::new(v.av1.clone().expect("sequence header"));
    let mut yuv = Vec::new();
    let mut n = 0;
    let t0 = std::time::Instant::now();
    let mut inflight: std::collections::VecDeque<media::av1_decode::Shown> = std::collections::VecDeque::new();
    // One shown frame: its crc line, or its samples kept for the output file.
    let emit = |f: &media::av1_decode::Frame, n: usize, yuv: &mut Vec<u8>| {
        // out = "crc": ffmpeg-style adler32 per frame (compare with `ffmpeg -i file
        // -f framecrc -`) instead of writing frames; "crc16": over full-depth
        // samples (ffmpeg -pix_fmt yuv420p10le).
        if out == "crc" || out == "crc16" {
            let d = if out == "crc16" { f.to_yuv16le() } else { f.to_yuv8() };
            let (mut a, mut b) = (0u32, 0u32); // ffmpeg framecrc: adler32 seeded with 0
            for chunk in d.chunks(5552) {
                for &v in chunk {
                    a += v as u32;
                    b += a;
                }
                a %= 65521;
                b %= 65521;
            }
            println!("{n} 0x{:08x}", (b << 16) | a);
        } else {
            yuv.extend_from_slice(&f.to_yuv8());
        }
    };
    while let Ok(Some(p)) = dmx.next_packet() {
        if p.stream != v.index || (keys_only && !p.key) {
            continue;
        }
        match dec.decode_tu_async(&p.data) {
            Ok(shown) => {
                // Up to eight frames decoding at once (as the player does).
                inflight.extend(shown);
                let mut frames = Vec::new();
                while inflight.front().is_some_and(|f| f.is_ready()) || inflight.len() > 8 {
                    match inflight.pop_front().map(|f| f.wait()) {
                        Some(Ok(f)) => frames.push(f),
                        Some(Err(e)) => {
                            println!("stopped after {n} frame(s): {e}");
                            return 1;
                        }
                        None => break,
                    }
                }
                for f in frames {
                    if n < max {
                        emit(&f, n, &mut yuv);
                        n += 1;
                    }
                }
            }
            Err(e) => {
                println!("stopped after {n} frame(s): {e}");
                break;
            }
        }
        if n + inflight.len() >= max {
            break;
        }
    }
    // The frames still decoding, in order.
    for f in inflight {
        match f.wait() {
            Ok(f) if n < max => {
                emit(&f, n, &mut yuv);
                n += 1;
            }
            Ok(_) => {}
            Err(e) => {
                println!("stopped after {n} frame(s): {e}");
                break;
            }
        }
    }
    println!("decoded {n} frame(s) in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
    if out == "crc" || out == "crc16" {
        return 0;
    }
    if let Err(e) = std::fs::write(out, yuv) {
        println!("write error: {e}");
        return 1;
    }
    0
}

/// `--decode-video <file> <out.yuv> [max]`: decode key frames of the first
/// video stream (any supported codec) to raw I420, via the preview path.
fn decode_video(args: &[String]) -> i32 {
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --decode-video <file> <out.yuv> [max frames]");
        return 2;
    };
    let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let path = std::path::Path::new(file);
    let info = match media::probe(path) {
        Ok(i) => i,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let Some(v) = info.video() else {
        println!("no video stream");
        return 1;
    };
    let idx = match media::video::build_key_index(path, v.index) {
        Ok(i) => i,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let mut yuv = Vec::new();
    let t0 = std::time::Instant::now();
    let mut n = 0;
    for i in 0..idx.times.len().min(max) {
        match media::video::decode_key(&idx, i) {
            Ok(f) => {
                yuv.extend_from_slice(&f.frame.to_yuv8());
                n += 1;
            }
            Err(e) => {
                println!("key frame {i}: {e}");
                break;
            }
        }
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("decoded {n} key frame(s) of {} ({}) in {ms:.1} ms ({:.1} ms each)", idx.times.len(), v.codec.name(), ms / n.max(1) as f64);
    if std::fs::write(out, yuv).is_err() {
        return 1;
    }
    0
}

/// `--mpeg2-decode <file> <out.yuv | NUL> [max]`: every MPEG-2 (or MPEG-1)
/// picture in display order, planar as it is stored (TIEPHOID_TIMES=1: their times).
fn mpeg2_decode(args: &[String]) -> i32 {
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --mpeg2-decode <file> <out.yuv | NUL> [max frames]");
        return 2;
    };
    let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let path = std::path::Path::new(file);
    let run = || -> Result<(), String> {
        let info = media::probe(path).map_err(|e| e.to_string())?;
        let v = info.video().ok_or("no video stream")?;
        println!("{} {}x{} {:.3} fps, {:.3} s", v.detail, v.width, v.height, v.fps, info.duration);
        let mut src = media::mpeg2::Mpeg2Source::open(path, v.index)?;
        src.as_stored();
        let mut to = std::io::BufWriter::new(std::fs::File::create(out).map_err(|e| e.to_string())?);
        let times = std::env::var_os("TIEPHOID_TIMES").is_some();
        let (mut n, t0) = (0, std::time::Instant::now());
        while let Some((t, f)) = src.next()?.filter(|_| n < max) {
            if times {
                println!("{t:.4}");
            }
            if !out.eq_ignore_ascii_case("nul") {
                std::io::Write::write_all(&mut to, &f.to_yuv8()).map_err(|e| e.to_string())?;
            }
            n += 1;
        }
        let secs = t0.elapsed().as_secs_f64();
        println!("{n} frames in {secs:.2} s ({:.1} ms/frame)", secs * 1000.0 / n.max(1) as f64);
        Ok(())
    };
    match run() {
        Ok(()) => 0,
        Err(e) => {
            println!("error: {e}");
            1
        }
    }
}

/// `--h264-decode <file> <out.yuv> [max]`: decode every picture of the first
/// H.264 stream in decoding order and write them to raw I420 in display order
/// (deeper streams: 16-bit little-endian samples, as yuv420p10le).
fn h264_decode(args: &[String]) -> i32 {
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --h264-decode <file> <out.yuv> [max frames]");
        return 2;
    };
    let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    let path = std::path::Path::new(file);
    let mut dmx = match media::open(path) {
        Ok(d) => d,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let Some(v) = dmx.info().video().cloned() else {
        println!("no video stream");
        return 1;
    };
    let mut dec = match media::h264::H264Decoder::new(&v.extradata) {
        Ok(d) => d,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let mut frames: Vec<(f64, Vec<u8>)> = Vec::new();
    // Non-reference pictures decode on their own threads; keep a few in flight.
    let mut inflight: std::collections::VecDeque<(f64, media::h264::Decoded)> = std::collections::VecDeque::new();
    let mut failed = false;
    let mut finish = |pts: f64, d: media::h264::Decoded, frames: &mut Vec<(f64, Vec<u8>)>| match d.wait() {
        Ok(f) => frames.push((pts, if f.bit_depth > 8 { f.to_yuv16le() } else { f.to_yuv8() })),
        Err(e) => {
            println!("picture (pts {pts:.3}): {e}");
            failed = true;
        }
    };
    let t0 = std::time::Instant::now();
    let mut n = 0;
    let by_poc = std::env::var_os("TIEPHOID_ORDER_POC").is_some();
    let mut epoch = 0u64;
    while n < max {
        let p = match dmx.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(e) => {
                println!("demux error: {e}");
                break;
            }
        };
        if p.stream != v.index {
            continue;
        }
        // TIEPHOID_ORDER_POC=1: display order from the pictures' order counts
        // (restarting at each IDR) instead of the container's times (raw
        // streams wrapped without real times, e.g. conformance bitstreams).
        if by_poc {
            let mut q = 0;
            while q + 4 < p.data.len() {
                let l = u32::from_be_bytes([p.data[q], p.data[q + 1], p.data[q + 2], p.data[q + 3]]) as usize;
                if p.data[q + 4] & 0x1F == 5 {
                    epoch += 1;
                    break;
                }
                q += 4 + l;
            }
        }
        match dec.decode_parallel(&p.data, true) {
            Ok(Some((d, poc))) => inflight.push_back((if by_poc { epoch as f64 * 4294967296.0 + poc as f64 } else { p.pts }, d)),
            Ok(None) => {}
            Err(e) => {
                println!("picture {n} (pts {:.3}): {e}", p.pts);
                break;
            }
        }
        while inflight.len() > 6 || inflight.front().map(|f| f.1.is_ready()).unwrap_or(false) {
            let (pts, d) = inflight.pop_front().unwrap();
            finish(pts, d, &mut frames);
        }
        n += 1;
    }
    for (pts, d) in inflight {
        finish(pts, d, &mut frames);
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    frames.sort_by(|a, b| a.0.total_cmp(&b.0));
    println!("decoded {} picture(s) in {ms:.1} ms ({:.2} ms each)", frames.len(), ms / frames.len().max(1) as f64);
    // out = "crc": ffmpeg-style adler32 per picture in display order (compare
    // with `ffmpeg -i file -map 0:v:0 -fps_mode passthrough -f framecrc -`).
    if out == "crc" {
        for (n, (_, d)) in frames.iter().enumerate() {
            let (mut a, mut b) = (0u32, 0u32);
            for chunk in d.chunks(5552) {
                for &v in chunk {
                    a += v as u32;
                    b += a;
                }
                a %= 65521;
                b %= 65521;
            }
            println!("{n} 0x{:08x}", (b << 16) | a);
        }
        return 0;
    }
    let yuv: Vec<u8> = frames.into_iter().flat_map(|f| f.1).collect();
    if std::fs::write(out, yuv).is_err() {
        return 1;
    }
    0
}

/// `--hw-decode <file> <out.yuv> [frames] [start s]`: decode with the OS / GPU
/// hardware decoder (display order, raw I420) and report the speed.
fn hw_decode(args: &[String]) -> i32 {
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --hw-decode <file> <out.yuv> [frames] [start seconds]");
        return 2;
    };
    let max: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(120);
    let start: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let path = std::path::Path::new(file);
    let info = match media::probe(path) {
        Ok(i) => i,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    let Some(v) = info.video() else {
        println!("no video stream");
        return 1;
    };
    let t0 = std::time::Instant::now();
    let mut r = match platform::hwdec::HwReader::open(path, v.width as usize, v.height as usize) {
        Ok(r) => r,
        Err(e) => {
            println!("hardware decoding unavailable: {e}");
            return 1;
        }
    };
    println!("opened in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
    if start >= 0.0 && args.get(3).is_some() {
        let ts = std::time::Instant::now();
        if let Err(e) = r.seek(start) {
            println!("{e}");
            return 1;
        }
        println!("seek in {:.1} ms", ts.elapsed().as_secs_f64() * 1000.0);
    }
    let t0 = std::time::Instant::now();
    let mut yuv = Vec::new();
    let mut n = 0;
    let mut first = None;
    while n < max {
        match r.next() {
            Ok(Some((pts, f, _))) => {
                first.get_or_insert(pts);
                if std::env::var_os("TIEPHOID_TIMES").is_some() {
                    println!("{pts:.4}");
                }
                yuv.extend_from_slice(&f.to_yuv8());
                n += 1;
            }
            Ok(None) => break,
            Err(e) => {
                println!("frame {n}: {e}");
                break;
            }
        }
    }
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!("decoded {n} frame(s) from {:.3} s in {ms:.1} ms ({:.2} ms each, {:.0} fps)", first.unwrap_or(0.0), ms / n.max(1) as f64, n as f64 * 1000.0 / ms.max(0.001));
    if std::fs::write(out, yuv).is_err() {
        return 1;
    }
    0
}

/// `--export-test <media> <out.mp4> [seconds] [start]`: put a file on an empty
/// timeline and export that range (checks the whole export path).
fn export_test(args: &[String]) -> i32 {
    use app::export::{ExportJob, Quality};
    let (Some(file), Some(out)) = (args.first(), args.get(1)) else {
        eprintln!("usage: --export-test <media> <out.mp4> [seconds] [start seconds]");
        return 2;
    };
    let secs: f64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(10.0);
    // TIEPHOID_HW_ENCODE=0: Tiephoid's own H.264 encoder (what PCs without a hardware
    // encoder get); TIEPHOID_OWN_ENCODER: Tiephoid's own.
    if std::env::var("TIEPHOID_HW_ENCODE").is_ok_and(|v| v == "0") {
        platform::set_hw_encode(false);
    }
    // TIEPHOID_NO_HW: no GPU decoding (tests Tiephoid's own decoders as on a PC without them).
    if std::env::var_os("TIEPHOID_NO_HW").is_some() {
        platform::hwdec::set_enabled(false);
    }
    let start: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let mut ed = app::editor::Editor::default();
    let info = match media::probe(std::path::Path::new(file)) {
        Ok(i) => i,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    // TIEPHOID_ALL_AUDIO: every audio stream (like an OBS recording imported with all tracks).
    let en = app::editor::default_enabled_with(&info, std::env::var("TIEPHOID_ALL_AUDIO").is_ok());
    let id = ed.add_media(info, en);
    ed.insert_media(id, 0.0, None);
    // TIEPHOID_SPEED=2 (or 0 for a freeze frame): the clip at that speed.
    if let Some(sp) = std::env::var("TIEPHOID_SPEED").ok().and_then(|v| v.parse::<f64>().ok()) {
        if let Some(c) = ed.clips.first().map(|c| c.id) {
            println!("{}", ed.set_speed(c, sp));
        }
    }
    let t0 = std::time::Instant::now();
    while ed.audio.loading() {
        ed.audio.poll();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    ed.audio.poll();
    println!("audio ready in {:.1} s", t0.elapsed().as_secs_f64());
    let end = (start + secs).min(ed.program_duration());
    let mut job = match ExportJob::from_editor(&ed, out.into(), (start, end), ed.width as usize, ed.height as usize, Quality::Medium) {
        Ok(j) => j,
        Err(e) => {
            println!("error: {e}");
            return 1;
        }
    };
    // TIEPHOID_CODEC=h264 | hevc | av1 | auto (the format Automatic picks for this PC).
    if let Ok(c) = std::env::var("TIEPHOID_CODEC") {
        use platform::hwenc::VideoCodec;
        let codec = match c.to_ascii_lowercase().as_str() {
            "hevc" => VideoCodec::Hevc,
            "av1" => VideoCodec::Av1,
            "auto" => app::encpick::auto_codec(false, true),
            _ => VideoCodec::H264,
        };
        job.settings.codec = codec;
        job.settings.video_bitrate = codec.bitrate_for(job.settings.video_bitrate);
        println!("format: {}", codec.label());
    }
    println!("exporting {:.1} s at {}x{} {}/{} fps, {:.1} Mbit/s", end - start, job.settings.width, job.settings.height, job.settings.fps_num, job.settings.fps_den, job.settings.video_bitrate as f64 / 1e6);
    let p = job.start();
    loop {
        if let Some(r) = p.result.lock().unwrap().take() {
            match r {
                Ok(m) => {
                    println!("{m}");
                    return 0;
                }
                Err(e) => {
                    println!("export failed: {e}");
                    return 1;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// `--train-speech <model.tiem> <archive.tar.gz>... [--channels 256] [--blocks 8] [--epochs 16]`:
/// trains (or continues training) Tiephoid's speech model on Common Voice
/// style archives, read in place. The model is saved after every epoch.
fn train_speech(args: &[String]) -> i32 {
    use media::speech::*;
    let mut archives = Vec::new();
    let mut opts = std::collections::HashMap::new();
    // Optional dir for WER-gate snapshots (wer-before.txt / wer-after.txt). Scaffolding
    // only — do not launch a gate run unless the user explicitly asks.
    let mut wer_gate: Option<std::path::PathBuf> = None;
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        if a.as_str() == "--wer-gate" {
            wer_gate = it.next().map(std::path::PathBuf::from);
        } else if let Some(k) = a.strip_prefix("--") {
            opts.insert(k.to_string(), it.next().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0));
        } else {
            archives.push(std::path::PathBuf::from(a));
        }
    }
    let (Some(out), false) = (args.first(), archives.is_empty()) else {
        eprintln!("usage: tiephoid --train-speech <model.tiem> <archive.tar.gz>... [--channels 256] [--blocks 8] [--kernel 5] [--epochs 16] [--cpu 1] [--own-repeat 20] [--lr 50 (x 0.00001)] [--start-epoch 0] [--wer-gate <dir>]");
        return 2;
    };
    let opt = |k: &str, d: usize| opts.get(k).copied().filter(|v| *v > 0).unwrap_or(d);
    let out = std::path::Path::new(out);
    let t0 = std::time::Instant::now();
    let log = |m: &str| println!("[{:6.1} min] {m}", t0.elapsed().as_secs_f64() / 60.0);
    let corpus = load_corpus(&archives, &log);
    // The user's own recordings are few, so each is seen several times per epoch.
    let repeat = opt("own-repeat", 20);
    let mut train: Vec<&Utt> = corpus.iter().filter(|u| !u.holdout).collect();
    let own_train: Vec<&Utt> = corpus.iter().filter(|u| u.own && !u.holdout).collect();
    for _ in 1..repeat {
        train.extend(own_train.iter().copied());
    }
    let mut held: Vec<&Utt> = corpus.iter().filter(|u| u.holdout && !u.own).collect();
    held.truncate(1500);
    let own_held: Vec<&Utt> = corpus.iter().filter(|u| u.holdout && u.own).collect();
    if train.is_empty() {
        eprintln!("no usable clips found");
        return 1;
    }
    let hours = |v: &[&Utt]| v.iter().map(|u| u.t as f64 / 100.0).sum::<f64>() / 3600.0;
    let mut model = Model::load_to_train(out).unwrap_or_else(|_| Model::with_kernel(opt("channels", 256), opt("blocks", 8), opt("kernel", 5)));
    log(&format!("training on {} clips ({:.1} h), checking on {} ({:.1} h); model {} parameters", train.len(), hours(&train), held.len(), hours(&held), model.params()));
    if std::env::var_os("TIEPHOID_STT_NOPREP").is_some() {
        log("STT preprocess: off (TIEPHOID_STT_NOPREP) — train/decode wall-clock raw");
    } else {
        log(&format!(
            "STT preprocess: matched speed_090 ({}/{}) on every clip — keep decode matched; resume with --start-epoch N",
            STT_SPEED_FROM, STT_SPEED_TO
        ));
    }
    if std::env::var_os("TIEPHOID_STT_NO_TRAIN_NOISE").is_some() {
        log("train noise: off (TIEPHOID_STT_NO_TRAIN_NOISE) — SpecAugment only");
    } else {
        log("train noise: on (CC0 synthetic ~50% clips, ~12 dB on log-mel; train-only, never at decode)");
    }
    // WER-gate before snapshot (fixed holdouts; no train noise applied in error_rates).
    if let Some(dir) = &wer_gate {
        let mut lines = Vec::new();
        if !held.is_empty() {
            let (c, w) = error_rates(&model, &held);
            lines.push(format_wer_gate_line("public", c, w, "before train"));
            log(&format!("WER gate before (public): CER {:.1}% WER {:.1}%", c * 100.0, w * 100.0));
        }
        if !own_held.is_empty() {
            let (c, w) = error_rates(&model, &own_held);
            lines.push(format_wer_gate_line("own", c, w, "before train"));
            log(&format!("WER gate before (own): CER {:.1}% WER {:.1}%", c * 100.0, w * 100.0));
        }
        let path = dir.join("wer-before.txt");
        if let Err(e) = write_wer_gate_file(&path, &lines) {
            eprintln!("could not write WER gate {}: {e}", path.display());
        } else {
            log(&format!("WER gate wrote {}", path.display()));
        }
    }
    let mut adam = Adam::new(&model);
    // The GPU when it can (same maths, about ten times faster); else every CPU core.
    let mut gpu = if opts.contains_key("cpu") { None } else {
        match media::speech_gpu::GpuTrainer::new(&model) {
            Ok(g) => {
                log(&format!("training on the GPU: {}", g.renderer()));
                Some(g)
            }
            Err(e) => {
                log(&format!("training on the CPU ({e})"));
                None
            }
        }
    };
    let batch = 24;
    // Peak learning rate in units of 0.00001 (default 50 = 0.0005; lower for fine-tuning).
    let peak = opt("lr", 50) as f32 * 1e-5;
    let epochs = opt("epochs", 16);
    let per_epoch = train.len().div_ceil(batch);
    let total = (epochs * per_epoch) as f32;
    let mut order: Vec<usize> = (0..train.len()).collect();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut step = 0usize;
    // Carrying on from a saved model: its finished epochs are skipped (the shuffles still
    // run so the order matches), the schedule continues and the warm-up starts again
    // for the fresh optimiser.
    let start = opts.get("start-epoch").copied().unwrap_or(0).min(epochs);
    let first_step = start * per_epoch;
    for epoch in 0..epochs {
        for i in (1..order.len()).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            order.swap(i, (seed % (i as u64 + 1)) as usize);
        }
        // Similar lengths together so the threads finish together.
        for group in order.chunks_mut(batch * 40) {
            group.sort_by_key(|&i| train[i].t);
        }
        let mut batches: Vec<&[usize]> = order.chunks(batch).collect();
        for i in (1..batches.len()).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            batches.swap(i, (seed % (i as u64 + 1)) as usize);
        }
        if epoch < start {
            step += batches.len();
            continue;
        }
        let (mut sum, mut n) = (0f32, 0usize);
        for b in batches {
            let items: Vec<(Vec<f32>, usize, Vec<usize>)> = b
                .iter()
                .map(|&i| {
                    let u = train[i];
                    let mut f = u.features();
                    augment(&mut f, u.t, &mut seed);
                    (f, u.t, u.labels.clone())
                })
                .collect();
            // Warm-up, then a cosine decay to a tenth.
            let p = step as f32 / total;
            let lr = peak * ((step.saturating_sub(first_step) as f32 + 1.0) / 1000.0).min(1.0) * (0.1 + 0.9 * 0.5 * (1.0 + (std::f32::consts::PI * p.min(1.0)).cos()));
            let loss = match gpu.as_mut() {
                Some(g) => g.train_batch(&items, lr),
                None => train_batch(&mut model, &mut adam, &items, lr),
            };
            if loss.is_finite() {
                sum += loss;
                n += 1;
            }
            step += 1;
            if step.is_multiple_of(200) {
                if let Some(g) = &gpu {
                    g.download(&mut model);
                }
                let u = train[b[0]];
                let (lg, to, _) = model.forward(&u.features(), u.t);
                let said: Vec<String> = greedy(&lg, to).into_iter().map(|w| w.text).collect();
                log(&format!("epoch {epoch} step {step}/{} loss {:.3} lr {lr:.2e}\n    want: {}\n    got:  {}", epochs * per_epoch, sum / n.max(1) as f32, u.text, said.join(" ")));
                sum = 0.0;
                n = 0;
            }
        }
        if let Some(g) = &gpu {
            g.download(&mut model);
        }
        if let Err(e) = model.save(out) {
            eprintln!("could not save the model: {e}");
        }
        // Per-epoch sidecar so a later crash / bad epoch can roll back without
        // losing the whole run (same bytes as `out` at this point).
        let side = out.with_file_name(format!(
            "{}-epoch{}.tiem",
            out.file_stem().and_then(|s| s.to_str()).unwrap_or("speech"),
            epoch
        ));
        if let Err(e) = std::fs::copy(out, &side) {
            eprintln!("could not write epoch backup {}: {e}", side.display());
        } else {
            log(&format!("epoch backup {}", side.display()));
        }
        let (cer, wer) = error_rates(&model, &held);
        log(&format!("epoch {epoch} done: held-out letters wrong {:.1}%, words wrong {:.1}% (saved {})", cer * 100.0, wer * 100.0, out.display()));
        if !own_held.is_empty() {
            let (c, w) = error_rates(&model, &own_held);
            log(&format!("epoch {epoch} your voices (held out): letters wrong {:.1}%, words wrong {:.1}%", c * 100.0, w * 100.0));
        }
    }
    // WER-gate after snapshot — compare to wer-before.txt; keep change only if WER improved.
    if let Some(dir) = &wer_gate {
        let mut lines = Vec::new();
        if !held.is_empty() {
            let (c, w) = error_rates(&model, &held);
            lines.push(format_wer_gate_line("public", c, w, "after train"));
            log(&format!("WER gate after (public): CER {:.1}% WER {:.1}%", c * 100.0, w * 100.0));
        }
        if !own_held.is_empty() {
            let (c, w) = error_rates(&model, &own_held);
            lines.push(format_wer_gate_line("own", c, w, "after train"));
            log(&format!("WER gate after (own): CER {:.1}% WER {:.1}%", c * 100.0, w * 100.0));
        }
        let path = dir.join("wer-after.txt");
        if let Err(e) = write_wer_gate_file(&path, &lines) {
            eprintln!("could not write WER gate {}: {e}", path.display());
        } else {
            log(&format!("WER gate wrote {} — keep change only if WER dropped vs wer-before.txt", path.display()));
        }
    }
    0
}

/// `--build-lm <out.tielm> <archive or .tielist>...`: the word list for decoding,
/// from the training transcripts (held-out ones left out).
fn build_lm(args: &[String]) -> i32 {
    let Some(out) = args.first() else {
        eprintln!("usage: tiephoid --build-lm <out.tielm> <archive.tar.gz | list.tielist>...");
        return 2;
    };
    let archives: Vec<std::path::PathBuf> = args[1..].iter().map(std::path::PathBuf::from).collect();
    let texts = media::speech::corpus_texts(&archives);
    let lm = media::speech::Lm::build(&texts);
    println!("{} sentences, {} words in the list", texts.len(), lm.len());
    match lm.save(std::path::Path::new(out)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `--eval-speech <model.tiem> <words.tielm> <archive or .tielist>... [--alpha a --beta b]`:
/// held-out error rates, letter by letter and with word-aware decoding.
fn eval_speech(args: &[String]) -> i32 {
    use media::speech::*;
    let (Some(m), Some(l)) = (args.first(), args.get(1)) else {
        eprintln!("usage: tiephoid --eval-speech <model.tiem> <words.tielm> <archive | list>... [--alpha 0.6] [--beta 1.5] [--out <wer-gate.txt>]\nA .tiem file is one of Tiephoid's own speech models. Whisper models are for the program (Transcript panel).");
        return 2;
    };
    let mut archives = Vec::new();
    let (mut alphas, mut betas) = (vec![0.6f32], vec![1.5f32]);
    let mut out_path: Option<std::path::PathBuf> = None;
    let mut it = args[2..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--alpha" => alphas = it.next().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
            "--beta" => betas = it.next().map(|v| v.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or_default(),
            "--out" => out_path = it.next().map(std::path::PathBuf::from),
            _ => archives.push(std::path::PathBuf::from(a)),
        }
    }
    let (Ok(model), Ok(mut lm)) = (Model::load(std::path::Path::new(m)), Lm::load(std::path::Path::new(l))) else {
        eprintln!("could not load the model or the word list");
        return 1;
    };
    let corpus = load_corpus(&archives, &|s| println!("{s}"));
    let mut gate_lines: Vec<String> = Vec::new();
    for (name, set) in [("public", corpus.iter().filter(|u| u.holdout && !u.own).take(1500).collect::<Vec<_>>()), ("your voices", corpus.iter().filter(|u| u.holdout && u.own).collect())] {
        if set.is_empty() {
            continue;
        }
        let (c, w) = error_rates(&model, &set);
        println!("{name} ({} clips) letter by letter: letters wrong {:.1}%, words wrong {:.1}%", set.len(), c * 100.0, w * 100.0);
        let tag = if name == "public" { "public" } else { "own" };
        gate_lines.push(format_wer_gate_line(tag, c, w, "greedy"));
        for &a in &alphas {
            for &b in &betas {
                lm.alpha = a;
                lm.beta = b;
                let (c, w) = error_rates_with(&model, &set, Some(&lm));
                println!("{name} with words (alpha {a}, beta {b}): letters wrong {:.1}%, words wrong {:.1}%", c * 100.0, w * 100.0);
                gate_lines.push(format_wer_gate_line(tag, c, w, &format!("lm a{a} b{b}")));
            }
        }
    }
    if let Some(path) = out_path {
        if let Err(e) = write_wer_gate_file(&path, &gate_lines) {
            eprintln!("could not write {}: {e}", path.display());
            return 1;
        }
        println!("WER gate wrote {}", path.display());
    }
    0
}

/// `--pack-speech <in.tiem> <out.tiem> [details]`: the model with 16-bit weights, as one
/// file with its word list (the standard one unless --words) and what it is.
fn pack_speech(args: &[String]) -> i32 {
    use media::speech::{standard_words, Model, Pack, STANDARD_WORDS};
    let usage = || {
        eprintln!("usage: tiephoid --pack-speech <in.tiem> <out.tiem> --name <name> --version <n> --language <en> --sources <text> --licence <text> [--words words.tielm] [--official]");
        2
    };
    let (Some(i), Some(o)) = (args.first(), args.get(1)) else { return usage() };
    let (mut info, mut words, mut kind) = (Vec::new(), None, "personal");
    let mut rest = args[2..].iter();
    while let Some(a) = rest.next() {
        match a.as_str() {
            "--official" => kind = "official",
            "--words" => match rest.next().map(std::fs::read) {
                Some(Ok(b)) => words = Some(b),
                _ => return usage(),
            },
            "--name" | "--version" | "--language" | "--sources" | "--licence" => match rest.next() {
                Some(v) => info.push((a[2..].to_string(), v.clone())),
                None => return usage(),
            },
            _ => return usage(),
        }
    }
    if info.len() < 5 {
        return usage();
    }
    if words.is_none() {
        info.push(("words_from".into(), STANDARD_WORDS.to_string()));
    }
    info.push(("kind".into(), kind.into()));
    let packed = Model::load(std::path::Path::new(i)).and_then(|mut m| {
        m.pack = Some(std::sync::Arc::new(Pack::new(info, words.unwrap_or_else(standard_words))?));
        m.save_half(std::path::Path::new(o)).map_err(|e| e.to_string())
    });
    match packed {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `--avg-speech <a.tiem> <b.tiem>... -o <out.tiem>`: average checkpoints (#12).
fn avg_speech(args: &[String]) -> i32 {
    let mut out: Option<&str> = None;
    let mut paths = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-o" || args[i] == "--out" {
            out = args.get(i + 1).map(|s| s.as_str());
            i += 2;
            continue;
        }
        paths.push(std::path::Path::new(args[i].as_str()));
        i += 1;
    }
    let Some(o) = out else {
        eprintln!("usage: tiephoid --avg-speech <a.tiem> <b.tiem>... -o <out.tiem>");
        return 2;
    };
    if paths.len() < 2 {
        eprintln!("need at least two checkpoints to average");
        return 2;
    }
    match media::speech_improve::average_checkpoints(&paths) {
        Ok(m) => match m.save(std::path::Path::new(o)) {
            Ok(()) => {
                println!("wrote averaged model {} ({} checkpoints)", o, paths.len());
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `--bpe-train <out.tpbpe> <text.txt>... [--merges 500]`: train a BPE sidecar (#7).
fn bpe_train(args: &[String]) -> i32 {
    let mut merges = 500usize;
    let mut out: Option<&str> = None;
    let mut texts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--merges" {
            merges = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(500);
            i += 2;
            continue;
        }
        if out.is_none() {
            out = Some(args[i].as_str());
            i += 1;
            continue;
        }
        match std::fs::read_to_string(&args[i]) {
            Ok(t) => texts.extend(t.lines().filter(|l| !l.trim().is_empty()).map(|l| l.to_lowercase())),
            Err(e) => {
                eprintln!("{}: {e}", args[i]);
                return 1;
            }
        }
        i += 1;
    }
    let Some(o) = out else {
        eprintln!("usage: tiephoid --bpe-train <out.tpbpe> <text.txt>... [--merges 500]");
        return 2;
    };
    if texts.is_empty() {
        eprintln!("no training lines");
        return 2;
    }
    let b = media::speech_improve::Bpe::train(&texts, merges);
    match b.save(std::path::Path::new(o)) {
        Ok(()) => match media::speech_improve::Bpe::load(std::path::Path::new(o)) {
            Ok(b2) if b2.merges == b.merges => {
                println!("wrote {} merges to {}", b.merges.len(), o);
                0
            }
            Ok(_) => {
                eprintln!("wrote {} but reload merges differed", o);
                1
            }
            Err(e) => {
                eprintln!("wrote but failed to reload: {e}");
                1
            }
        },
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `--ssl-pretrain <model.tiem> <list.tielist|archive>... [--steps 100]`: dry-run
/// masked-mel SSL loss scaffolding (#9). Does not replace supervised CTC weights
/// unless the user later folds a full train (needs go-ahead).
fn ssl_pretrain(args: &[String]) -> i32 {
    use media::speech::*;
    let mut steps = 100usize;
    let mut paths = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--steps" {
            steps = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(100).max(1);
            i += 2;
            continue;
        }
        paths.push(std::path::PathBuf::from(&args[i]));
        i += 1;
    }
    if paths.len() < 2 {
        eprintln!("usage: tiephoid --ssl-pretrain <model.tiem> <list|archive>... [--steps 100]");
        return 2;
    }
    let model_path = paths.remove(0);
    let mut model = match Model::load_to_train(&model_path) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let log = |s: &str| eprintln!("{s}");
    let utts = load_corpus(&paths, &log);
    if utts.is_empty() {
        eprintln!("no utterances loaded");
        return 1;
    }
    let mut seed = 0x5EED_u64;
    let mut sum = 0f32;
    let n = steps.min(utts.len().max(1) * 4);
    for step in 0..n {
        let u = &utts[step % utts.len()];
        let feats = u.features();
        let loss = media::speech_improve::ssl_masked_loss(&model, &feats, u.t, &mut seed);
        sum += loss;
        if step % 20 == 0 {
            eprintln!("ssl step {step}/{n} loss {loss:.4} (running mean {:.4})", sum / (step + 1) as f32);
        }
        let _ = &mut model; // scaffolding: no weight write unless a later train session
    }
    eprintln!("ssl scaffolding done; mean loss {:.4} — no weights written (use supervised train to ship)", sum / n as f32);
    0
}

/// `--speech-edit-bench <base.tiem> <audio.wav> <list.tielist> [--epochs 3] [--cpu 1] [--out report.txt]`:
/// fine-tune a copy of the model on each waveform edit of the listed own-voice
/// clips; always evaluate on **raw** held-out clips. Prints CER/WER per edit.
fn speech_edit_bench(args: &[String]) -> i32 {
    use media::speech::*;
    let mut epochs = 3usize;
    let mut cpu = false;
    let mut out_path: Option<String> = None;
    let mut only: Option<String> = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--epochs" => epochs = it.next().and_then(|s| s.parse().ok()).unwrap_or(3).max(1),
            "--cpu" => {
                cpu = true;
                let _ = it.next();
            }
            "--out" => out_path = it.next().map(|s| s.to_string()),
            "--only" => only = it.next().map(|s| s.to_string()),
            _ => paths.push(a.as_str()),
        }
    }
    let (Some(model_path), Some(wav_path), Some(list_path)) = (paths.first(), paths.get(1), paths.get(2)) else {
        eprintln!("usage: tiephoid --speech-edit-bench <base.tiem> <16k-mono.wav> <list.tielist> [--epochs 3] [--only raw] [--cpu 1] [--out report.txt]");
        return 2;
    };
    let mut report = String::new();
    let mut log = |s: &str| {
        println!("{s}");
        report.push_str(s);
        report.push('\n');
    };
    let segs = match app::speech_prep::read_tielist(std::path::Path::new(list_path)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let pcm = match load_16k(std::path::Path::new(wav_path), None) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let raw_all = app::speech_prep::utts_for_edit(&pcm, &segs, "raw");
    let held: Vec<&Utt> = raw_all.iter().filter(|u| u.holdout).collect();
    let held = if held.is_empty() {
        // Every 5th clip as holdout if the list marked none.
        raw_all.iter().enumerate().filter(|(i, _)| i % 5 == 4).map(|(_, u)| u).collect::<Vec<_>>()
    } else {
        held
    };
    if held.is_empty() || raw_all.len() < 4 {
        eprintln!("need more clips (got {}, held {})", raw_all.len(), held.len());
        return 1;
    }
    log(&format!("bench: {} clips, {} held-out (always raw audio); {} epochs each edit", raw_all.len(), held.len(), epochs));
    let (base_cer, base_wer) = error_rates(&Model::load(std::path::Path::new(model_path)).unwrap_or_else(|_| Model::with_kernel(256, 8, 5)), &held);
    log(&format!("baseline (no fine-tune): letters wrong {:.1}%, words wrong {:.1}%", base_cer * 100.0, base_wer * 100.0));
    log(&format!("{:<16} {:>8} {:>8} {:>7}  {}", "edit", "CER%", "WER%", "secs", "note"));
    let mut best: Option<(String, f64, f64)> = None;
    for ed in app::speech_prep::EDITS.iter().filter(|e| only.as_ref().is_none_or(|o| o == e.id)) {
        let t0 = std::time::Instant::now();
        let mut model = match Model::load(std::path::Path::new(model_path)) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("{e}");
                return 1;
            }
        };
        let edited = app::speech_prep::utts_for_edit(&pcm, &segs, ed.id);
        let train: Vec<&Utt> = edited.iter().filter(|u| !u.holdout).collect();
        if train.is_empty() {
            log(&format!("{:<16} {:>8} {:>8} {:>7}  {} (no train clips)", ed.id, "-", "-", 0, ed.note));
            continue;
        }
        let mut adam = Adam::new(&model);
        let mut gpu = if cpu {
            None
        } else {
            media::speech_gpu::GpuTrainer::new(&model).ok()
        };
        let batch = 8.min(train.len());
        let mut seed = 0xA5A5_5A5Au64;
        for _epoch in 0..epochs {
            let mut order: Vec<usize> = (0..train.len()).collect();
            for i in (1..order.len()).rev() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                order.swap(i, (seed % (i as u64 + 1)) as usize);
            }
            for chunk in order.chunks(batch) {
                let items: Vec<(Vec<f32>, usize, Vec<usize>)> = chunk
                    .iter()
                    .map(|&i| {
                        let u = train[i];
                        let mut f = u.features();
                        augment(&mut f, u.t, &mut seed);
                        (f, u.t, u.labels.clone())
                    })
                    .collect();
                let lr = 1e-4;
                match gpu.as_mut() {
                    Some(g) => {
                        let _ = g.train_batch(&items, lr);
                    }
                    None => {
                        let _ = train_batch(&mut model, &mut adam, &items, lr);
                    }
                }
            }
        }
        if let Some(g) = &gpu {
            g.download(&mut model);
        }
        // Eval on raw holdout (same texts), not on edited audio.
        let (cer, wer) = error_rates(&model, &held);
        let secs = t0.elapsed().as_secs_f64();
        log(&format!("{:<16} {:>8.1} {:>8.1} {:>7.1}  {}", ed.id, cer * 100.0, wer * 100.0, secs, ed.note));
        match &best {
            Some((_, _, bw)) if wer >= *bw => {}
            _ => best = Some((ed.id.to_string(), cer, wer)),
        }
    }
    if let Some((id, cer, wer)) = best {
        log(&format!("best edit for this clip (lowest WER on raw holdout): {id} (CER {:.1}%, WER {:.1}%)", cer * 100.0, wer * 100.0));
    }
    if let Some(p) = out_path {
        if let Err(e) = std::fs::write(&p, &report) {
            eprintln!("could not write {p}: {e}");
            return 1;
        }
    }
    0
}

/// `--prep-speech-train <in> <out.wav> [--stream N]`: clean audio for ASR
/// training only (voice clean-up FX). Does not open or change a project /
/// export. Writes 16 kHz mono PCM WAV for `--train-speech` / `.tielist`.
fn prep_speech_train(args: &[String]) -> i32 {
    let mut stream = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--stream" {
            stream = it.next().and_then(|s| s.parse().ok());
        } else {
            paths.push(a.as_str());
        }
    }
    let (Some(input), Some(output)) = (paths.first(), paths.get(1)) else {
        eprintln!("usage: tiephoid --prep-speech-train <audio|video> <out.wav> [--stream N]");
        eprintln!("  Writes wall-clock 16 kHz mono for .tielist labeling. Matched STT domain");
        eprintln!("  (speed_090) is applied automatically by --train-speech / --transcribe.");
        eprintln!("  Sequence/export untouched.");
        return 2;
    };
    match app::speech_prep::prep_file(std::path::Path::new(input), std::path::Path::new(output), stream) {
        Ok(secs) => {
            println!("wrote {output} ({secs:.1} s, 16 kHz mono wall-clock); STT speed_090 at train/decode");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `--transcribe <model.tiem> <file> [audio stream] [--words words.tielm] [--out words.txt]`
/// (models are separate downloads; without --words, a word list beside the model or the built-in one is used):
/// prints the words with their times (and writes `--out` when given — needed
/// on Windows GUI builds where redirected stdout may be empty).
fn transcribe(args: &[String]) -> i32 {
    use media::speech::*;
    let mut stream = None;
    let mut out_path = None;
    let mut words_path = None;
    let mut paths = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out_path = it.next().map(|s| s.as_str()),
            "--words" => words_path = it.next().map(std::path::PathBuf::from),
            s if s.parse::<usize>().is_ok() && paths.len() >= 2 && stream.is_none() => stream = s.parse().ok(),
            _ => paths.push(a.as_str()),
        }
    }
    let (Some(m), Some(a)) = (paths.first(), paths.get(1)) else {
        eprintln!("usage: tiephoid --transcribe <model.tiem> <audio or video file> [audio stream] [--words words.tielm] [--out words.txt]\nA .tiem file is one of Tiephoid's own speech models. Whisper models are for the program (Transcript panel).");
        return 2;
    };
    let model = match Model::load(std::path::Path::new(m)) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let pcm = match load_16k(std::path::Path::new(a), stream) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let lm = match words_path {
        Some(p) => match load_words(&p) {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("{}: {e}", p.display());
                return 1;
            }
        },
        None => app::voice_fit::words_for(std::path::Path::new(m), None, None).map_or_else(|| model.words(None), |p| model.words(Some(&p))),
    };
    let (words, on_gpu) = media::speech::transcribe_with_device(&model, lm.as_ref(), &pcm, &cancel, &|_| {});
    eprintln!("{}", if on_gpu { "recognising on the GPU" } else { "recognising on the CPU (no compute GPU, or TIEPHOID_STT_CPU=1)" });
    let mut text = String::new();
    for w in &words {
        let line = format!("{:8.2} {:8.2}  {}\n", w.start, w.end, w.text);
        print!("{line}");
        text.push_str(&line);
    }
    if let Some(p) = out_path {
        if let Err(e) = std::fs::write(p, &text) {
            eprintln!("could not write {p}: {e}");
            return 1;
        }
        eprintln!("{} words -> {p}", words.len());
    }
    0
}

/// A crash leaves its reason in Tiephoid's settings folder (crash.log, last 20 KB):
/// a windowed program has no console to print it to.
fn install_crash_log() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A command-line tool's output piped into something that stopped
        // reading (`--probe file | head`): not a crash, just stop quietly.
        if info.to_string().contains("failed printing to stdout") {
            std::process::exit(0);
        }
        if let Some(dir) = app::prefs::config_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join("crash.log");
            let mut old = std::fs::read_to_string(&path).unwrap_or_default();
            if old.len() > 20_000 {
                // (Cut on a character boundary: a panic in here would abort.)
                let mut at = old.len() - 10_000;
                while !old.is_char_boundary(at) {
                    at += 1;
                }
                old = old[at..].to_string();
            }
            let bt = std::backtrace::Backtrace::force_capture();
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            // A background job's failure is caught and reported by the editor,
            // which carries on; only the main thread's is a crash.
            let thread = std::thread::current();
            let what = match thread.name() {
                Some("main") => "crashed".to_string(),
                Some(n) => format!("background job '{n}' failed (the editor carried on)"),
                None => "background job failed (the editor carried on)".to_string(),
            };
            let entry = format!("--- Tiephoid {} {what} (unix time {secs})
{info}
{bt}
", env!("CARGO_PKG_VERSION"));
            let _ = std::fs::write(&path, old + &entry); // the crash log is best effort: nothing to tell if it fails
        }
        default(info);
    }));
}

fn main() {
    install_crash_log();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Command-line runs on Unix: output piped into `head` and the like ends
    // quietly when the reader goes (default SIGPIPE), not with a panic.
    #[cfg(unix)]
    if args.first().is_some_and(|a| a.starts_with("--")) {
        extern "C" {
            fn signal(sig: i32, handler: usize) -> usize;
        }
        // SAFETY: SIGPIPE (13) back to its default action (SIG_DFL = 0).
        unsafe { signal(13, 0) };
    }
    if let Some(mode) = args.first().filter(|a| *a == "--install" || *a == "--uninstall") {
        let r = if mode == "--install" {
            // The plan from the Install dialog; none = for everyone, the usual places.
            let plan = args.get(1).and_then(|a| platform::install::Plan::from_arg(a)).unwrap_or_else(|| platform::install::Plan::new(true));
            // A clean reinstall: the old install to remove first (and its data to move).
            let old = args.iter().position(|a| a == "--replace").and_then(|i| args.get(i + 1)).and_then(|a| platform::install::Plan::from_arg(a));
            platform::install::install_replacing(&plan, old.as_ref(), args.iter().any(|a| a == "--migrate"), args.iter().any(|a| a == "--remove-others"))
        } else {
            platform::install::uninstall()
        };
        let (ok, msg) = match r {
            Ok(m) => (true, m),
            Err(e) => (false, format!("Tiephoid could not finish: {e}")),
        };
        // Asked by the app (--result <file>): the outcome goes back to it in the
        // file, no message box; --quiet: none at all.
        let flag = |f: &str| args.iter().position(|a| a == f);
        if let Some(i) = flag("--result") {
            if let Some(f) = args.get(i + 1) {
                let _ = std::fs::write(f, format!("{}\n{msg}", if ok { "ok" } else { "error" }));
            }
        } else if flag("--quiet").is_none() {
            show_message(&msg, ok);
        }
        std::process::exit(if ok { 0 } else { 1 });
    }
    if args.first().map(|a| a == "--speech-edit-bench").unwrap_or(false) {
        attach_console();
        std::process::exit(speech_edit_bench(&args[1..]));
    }
    if args.first().map(|a| a == "--prep-speech-train").unwrap_or(false) {
        attach_console();
        std::process::exit(prep_speech_train(&args[1..]));
    }
    if args.first().map(|a| a == "--train-voice").unwrap_or(false) {
        // (Started by the editor, Preferences > Training; talks over its output.)
        std::process::exit(app::voice_fit::cli(&args[1..]));
    }
    if args.first().map(|a| a == "--train-speech").unwrap_or(false) {
        attach_console();
        std::process::exit(train_speech(&args[1..]));
    }
    if args.first().map(|a| a == "--pack-speech").unwrap_or(false) {
        attach_console();
        std::process::exit(pack_speech(&args[1..]));
    }
    if args.first().map(|a| a == "--avg-speech").unwrap_or(false) {
        attach_console();
        std::process::exit(avg_speech(&args[1..]));
    }
    if args.first().map(|a| a == "--bpe-train").unwrap_or(false) {
        attach_console();
        std::process::exit(bpe_train(&args[1..]));
    }
    if args.first().map(|a| a == "--ssl-pretrain").unwrap_or(false) {
        attach_console();
        std::process::exit(ssl_pretrain(&args[1..]));
    }
    if args.first().map(|a| a == "--build-lm").unwrap_or(false) {
        attach_console();
        std::process::exit(build_lm(&args[1..]));
    }
    if args.first().map(|a| a == "--eval-speech").unwrap_or(false) {
        attach_console();
        std::process::exit(eval_speech(&args[1..]));
    }
    if args.first().map(|a| a == "--transcribe").unwrap_or(false) {
        attach_console();
        std::process::exit(transcribe(&args[1..]));
    }
    if args.first().map(|a| a == "--export-test").unwrap_or(false) {
        attach_console();
        std::process::exit(export_test(&args[1..]));
    }
    if args.first().map(|a| a == "--hw-decode").unwrap_or(false) {
        attach_console();
        std::process::exit(hw_decode(&args[1..]));
    }
    // TIEPHOID_LIGHT=1: the decode benchmarks run as a light preview would (profiling).
    if std::env::var_os("TIEPHOID_LIGHT").is_some() {
        media::mark_preview_thread();
        media::LIGHT_PREVIEW.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if args.first().map(|a| a == "--h264-decode").unwrap_or(false) {
        attach_console();
        std::process::exit(h264_decode(&args[1..]));
    }
    if args.first().map(|a| a == "--mpeg2-decode").unwrap_or(false) {
        attach_console();
        std::process::exit(mpeg2_decode(&args[1..]));
    }
    if args.first().map(|a| a == "--decode-video").unwrap_or(false) {
        attach_console();
        std::process::exit(decode_video(&args[1..]));
    }
    if args.first().map(|a| a == "--av1-decode").unwrap_or(false) {
        attach_console();
        std::process::exit(av1_decode(&args[1..]));
    }
    if args.first().map(|a| a == "--vp9-decode").unwrap_or(false) {
        attach_console();
        std::process::exit(vp9_decode(&args[1..]));
    }
    if args.first().map(|a| a == "--aac-encode").unwrap_or(false) {
        attach_console();
        // --aac-encode <in> <out.mp4> [kbit/s]: sound through Tiephoid's own AAC encoder.
        let (Some(i), Some(o)) = (args.get(1), args.get(2)) else {
            eprintln!("usage: --aac-encode <in> <out.mp4> [kbit/s, 128]");
            std::process::exit(2);
        };
        let kbps: u32 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(128);
        let t0 = std::time::Instant::now();
        match media::aac_enc::encode_file(std::path::Path::new(i), std::path::Path::new(o), kbps * 1000) {
            Ok((secs, bytes)) => println!("{secs:.1} s of sound, {:.1} kbit/s, encoded in {:.2} s", bytes as f64 * 8.0 / secs / 1000.0, t0.elapsed().as_secs_f64()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        std::process::exit(0);
    }
    if args.first().map(|a| a == "--h264-encode").unwrap_or(false) {
        attach_console();
        std::process::exit(h264_encode(&args[1..]));
    }
    if args.first().map(|a| a == "--remux").unwrap_or(false) {
        attach_console();
        // --remux <in> <out.mp4>: H.264 / AAC rewritten by Tiephoid's own MP4 writer.
        let (Some(i), Some(o)) = (args.get(1), args.get(2)) else {
            eprintln!("usage: --remux <in> <out.mp4>");
            std::process::exit(2);
        };
        match media::mp4_write::remux(std::path::Path::new(i), std::path::Path::new(o)) {
            Ok((n, t)) => println!("{n} packets in {t} track(s) written"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        std::process::exit(0);
    }
    if args.first().map(|a| a == "--export-check").unwrap_or(false) {
        attach_console();
        // --export-check [--run]: the graphics card's encoders, what Automatic
        // picks, and (--run) a fresh half-second trial of each hardware format.
        print!("{}", app::encpick::report(args.get(1).is_some_and(|a| a == "--run")));
        std::process::exit(0);
    }
    if args.first().map(|a| a == "--check-update").unwrap_or(false) {
        attach_console();
        // --check-update: the latest release, as About > Check for Updates reads it.
        std::process::exit(match app::updates::ask() {
            Ok(l) => {
                println!("this is {}, the latest release is {}.{}.{} ({})", app::VERSION, l.version.0, l.version.1, l.version.2, l.date);
                l.news.iter().for_each(|n| println!("- {n}"));
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        });
    }
    if args.first().map(|a| a == "--probe").unwrap_or(false) {
        attach_console();
        std::process::exit(probe(&args[1..]));
    }
    if args.first().map(|a| a == "--loudness").unwrap_or(false) {
        attach_console();
        // --loudness <file> <stream index>: integrated loudness (LUFS), as Tiephoid measures it.
        let (Some(file), Some(stream)) = (args.get(1), args.get(2).and_then(|s| s.parse::<usize>().ok())) else {
            eprintln!("usage: --loudness <file> <stream index>");
            std::process::exit(2);
        };
        let (pr, cancel) = (std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicBool::new(false));
        let t0 = std::time::Instant::now();
        match media::audio::decode_stream(std::path::Path::new(file), stream, 48_000, &pr, &cancel) {
            Ok(pcm) => {
                let t1 = t0.elapsed();
                let l = media::loudness::integrated(pcm.rate, pcm.frames(), &mut |f, o| pcm.read(f, o));
                println!("{} LUFS (decode {:.0} ms, measure {:.0} ms)", l.map_or("silent".to_string(), |v| format!("{v:.2}")), t1.as_secs_f64() * 1e3, (t0.elapsed() - t1).as_secs_f64() * 1e3);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
    }
    if args.first().map(|a| a == "--decode-audio").unwrap_or(false) {
        attach_console();
        std::process::exit(decode_audio(&args[1..]));
    }
    if args.first().map(|a| a == "--av1-headers").unwrap_or(false) {
        attach_console();
        std::process::exit(av1_headers(&args[1..]));
    }
    // Unknown --flag must never open the editor / installer (Windows GUI subsystem).
    if let Some(a) = args.first().filter(|a| a.starts_with("--")) {
        attach_console();
        eprintln!("unknown option: {a}");
        eprintln!("speech: --prep-speech-train | --speech-edit-bench | --train-speech | --avg-speech | --bpe-train | --ssl-pretrain | --build-lm | --eval-speech | --transcribe");
        std::process::exit(2);
    }
    let (projects, files): (Vec<PathBuf>, Vec<PathBuf>) =
        args.iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).partition(|p| app::browser::is_project(p));
    let mut tiephoid = app::Tiephoid::new(files);
    tiephoid.start_session(projects.into_iter().next());
    platform::run("Tiephoid", 1440, 860, Box::new(tiephoid));
}
