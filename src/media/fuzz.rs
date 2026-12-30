// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Fuzz test for the decoders that read untrusted files: damaged copies of
//! real files must give errors or noise, never a crash. Run with
//! `TIEPHOID_FUZZ=<folder with .mp3 / .flac / .tar.gz files> cargo test --release fuzz -- --nocapture`.

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};

    fn rng(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    /// A damaged copy: flipped bits, a cut-off end, a stretch of junk, or a repeated chunk.
    fn mutate(d: &[u8], seed: &mut u64) -> Vec<u8> {
        let mut v = d.to_vec();
        if v.is_empty() {
            return v;
        }
        match rng(seed) % 4 {
            0 => {
                for _ in 0..1 + rng(seed) % 64 {
                    let i = (rng(seed) % v.len() as u64) as usize;
                    v[i] ^= 1 << (rng(seed) % 8);
                }
            }
            1 => {
                let n = (rng(seed) % v.len() as u64) as usize;
                v.truncate(n);
            }
            2 => {
                let i = (rng(seed) % v.len() as u64) as usize;
                let n = ((rng(seed) % 4096) as usize).min(v.len() - i);
                for b in &mut v[i..i + n] {
                    *b = rng(seed) as u8;
                }
            }
            _ => {
                let i = (rng(seed) % v.len() as u64) as usize;
                let n = ((rng(seed) % 2048) as usize).min(v.len() - i);
                let chunk = v[i..i + n].to_vec();
                let at = (rng(seed) % v.len() as u64) as usize;
                v.splice(at..at, chunk);
            }
        }
        v
    }

    #[test]
    fn fuzz_decoders_never_panic() {
        let Ok(dir) = std::env::var("TIEPHOID_FUZZ") else { return };
        let rounds: usize = std::env::var("TIEPHOID_FUZZ_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
        std::panic::set_hook(Box::new(|_| {}));
        let mut failures = Vec::new();
        let mut seed = 0x1234_5678_9ABC_DEF1u64;
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            let Ok(d) = std::fs::read(&p) else { continue };
            let kind = if name.ends_with(".mp3") { 0 } else if name.ends_with(".flac") { 1 } else if name.ends_with(".gz") { 2 } else if name.ends_with(".png") { 3 } else if name.ends_with(".jpg") { 4 } else if name.ends_with(".mkv") { 5 } else if name.ends_with(".mp4") || name.ends_with(".mov") { 6 } else if name.ends_with(".avi") { 7 } else { continue };
            // The undamaged file must open from memory (else the rounds test nothing).
            if kind >= 5 {
                let input: crate::media::Input = Box::new(std::io::Cursor::new(d.clone()));
                let n = if kind == 5 {
                    crate::media::mkv::MkvDemuxer::open_input(input, d.len() as u64, std::path::Path::new(&name)).map(|mut x| (0..50).filter(|_| matches!(crate::media::Demuxer::next_packet(&mut x), Ok(Some(_)))).count())
                } else if kind == 7 {
                    crate::media::avi::AviDemuxer::open_input(input, d.len() as u64, std::path::Path::new(&name)).map(|mut x| (0..50).filter(|_| matches!(crate::media::Demuxer::next_packet(&mut x), Ok(Some(_)))).count())
                } else {
                    crate::media::mp4::Mp4Demuxer::open_input(input, d.len() as u64, std::path::Path::new(&name)).map(|mut x| (0..50).filter(|_| matches!(crate::media::Demuxer::next_packet(&mut x), Ok(Some(_)))).count())
                };
                eprintln!("{name}: {:?} packets from the undamaged file", n.as_ref().map_err(|e| e.0.clone()));
                assert!(n.is_ok_and(|n| n > 10), "{name} must open from memory");
            }
            for r in 0..rounds {
                let m = mutate(&d, &mut seed);
                let ok = catch_unwind(AssertUnwindSafe(|| match kind {
                    0 => {
                        let _ = crate::media::mp3::decode(&m);
                        let _ = crate::media::mp3::probe(&m, m.len() as u64);
                    }
                    1 => {
                        let _ = crate::media::flac::decode(&m);
                    }
                    3 => {
                        let _ = crate::media::png::decode(&m);
                    }
                    4 => {
                        let _ = crate::media::jpeg::decode(&m);
                    }
                    5..=7 => {
                        // Containers, read from memory: open, then read up to 400 packets and seek once.
                        let len = m.len() as u64;
                        let input: crate::media::Input = Box::new(std::io::Cursor::new(m.clone()));
                        let dmx: Option<Box<dyn crate::media::Demuxer>> = if kind == 5 {
                            crate::media::mkv::MkvDemuxer::open_input(input, len, std::path::Path::new(&name)).ok().map(|d| Box::new(d) as Box<dyn crate::media::Demuxer>)
                        } else if kind == 7 {
                            crate::media::avi::AviDemuxer::open_input(input, len, std::path::Path::new(&name)).ok().map(|d| Box::new(d) as Box<dyn crate::media::Demuxer>)
                        } else {
                            crate::media::mp4::Mp4Demuxer::open_input(input, len, std::path::Path::new(&name)).ok().map(|d| Box::new(d) as Box<dyn crate::media::Demuxer>)
                        };
                        if let Some(mut d) = dmx {
                            let _ = d.info().summary();
                            for _ in 0..400 {
                                match d.next_packet() {
                                    Ok(Some(_)) => {}
                                    _ => break,
                                }
                            }
                            let _ = d.seek(1.0);
                            let _ = d.next_packet();
                        }
                    }
                    _ => {
                        let mut tar = crate::media::inflate::Tar::new(|_: &str| true);
                        let mut n = 0usize;
                        let _ = crate::media::inflate::gunzip(&m[..], &mut |piece| {
                            tar.feed(piece, &mut |_, data| n += data.len());
                            true
                        });
                    }
                }));
                if ok.is_err() {
                    std::fs::write(std::env::temp_dir().join(format!("tiephoid-fuzz-{name}-{r}")), &m).ok();
                    failures.push(format!("{name} round {r}"));
                }
            }
        }
        let _ = std::panic::take_hook();
        assert!(failures.is_empty(), "{} crashes: {:?}", failures.len(), &failures[..failures.len().min(10)]);
    }

    /// Replays a saved fuzz round: TIEPHOID_FUZZ_REPLAY=<packets file>
    /// TIEPHOID_FUZZ_SOURCE=<the media it came from> (for the stream's
    /// configuration), one packet at a time, saying which one it is on.
    #[test]
    fn fuzz_replay() {
        let (Ok(file), Ok(src)) = (std::env::var("TIEPHOID_FUZZ_REPLAY"), std::env::var("TIEPHOID_FUZZ_SOURCE")) else { return };
        let d = std::fs::read(file).unwrap();
        let mut packets = Vec::new();
        let mut i = 0;
        while i + 4 <= d.len() {
            let n = u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]) as usize;
            packets.push(d[i + 4..(i + 4 + n).min(d.len())].to_vec());
            i += 4 + n;
        }
        let info = crate::media::probe(std::path::Path::new(&src)).unwrap();
        let st = info.streams.iter().find(|s| s.kind == crate::media::StreamKind::Video).unwrap();
        eprintln!("{} packets, {}", packets.len(), st.codec.name());
        match st.codec {
            crate::media::Codec::H264 => {
                let mut dec = crate::media::h264::H264Decoder::new(&st.extradata).unwrap();
                for (k, p) in packets.iter().enumerate() {
                    eprintln!("packet {k} ({} bytes)", p.len());
                    let _ = dec.decode(p);
                }
            }
            crate::media::Codec::Av1 => {
                let mut dec = crate::media::av1_decode::Av1Decoder::new(st.av1.clone().unwrap());
                for (k, p) in packets.iter().enumerate() {
                    eprintln!("packet {k} ({} bytes)", p.len());
                    let _ = dec.decode_tu(p);
                }
            }
            crate::media::Codec::Hevc => {
                let (nl, params) = crate::media::hevc::parse_hvcc(&st.extradata).unwrap();
                let mut dec = crate::media::hevc_dec::HevcDecoder::default();
                for n in &params {
                    let _ = dec.decode_nal(n);
                }
                for (k, p) in packets.iter().enumerate() {
                    eprintln!("packet {k} ({} bytes)", p.len());
                    for n in crate::media::hevc::split_nals(p, nl) {
                        let _ = dec.decode_nal(n);
                    }
                }
            }
            c => panic!("no replay for {}", c.name()),
        }
        eprintln!("done");
    }

    /// A panic's message.
    fn panic_text(e: &Box<dyn std::any::Any + Send>) -> String {
        e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
    }

    /// The codecs on damaged packets: each file's first packets (per stream)
    /// decoded with a few of them damaged each round. H.264, HEVC, AV1, VP9,
    /// AAC, Opus, AC-3 / E-AC-3 (in MKV / MP4 / WebM), and raw .ac3 / .eac3.
    /// `TIEPHOID_FUZZ_CODECS=<folder> [TIEPHOID_FUZZ_ROUNDS=n] cargo test --release fuzz_codecs -- --nocapture`.
    #[test]
    fn fuzz_codecs_never_panic() {
        use crate::media::Codec;
        let Ok(dir) = std::env::var("TIEPHOID_FUZZ_CODECS") else { return };
        let rounds: usize = std::env::var("TIEPHOID_FUZZ_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(200);
        std::panic::set_hook(Box::new(|_| {}));
        let mut failures = Vec::new();
        let mut slow = Vec::new();
        let mut seed = 0x0BAD_C0DE_1234_5679u64;
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().to_string();
            // Raw AC-3 / E-AC-3: the whole stream damaged.
            if name.ends_with(".ac3") || name.ends_with(".eac3") {
                let d = std::fs::read(&p).unwrap();
                for r in 0..rounds {
                    let m = mutate(&d, &mut seed);
                    if let Err(e) = catch_unwind(AssertUnwindSafe(|| {
                        let _ = crate::media::ac3::decode(&m);
                    })) {
                        failures.push(format!("{name} round {r}: {}", panic_text(&e)));
                        std::fs::write(std::env::temp_dir().join(format!("tiephoid-fuzz-{name}-{r}")), &m).ok();
                    }
                }
                eprintln!("{name}: {rounds} rounds");
                continue;
            }
            let Ok(mut dmx) = crate::media::open(&p) else { continue };
            let info = dmx.info().clone();
            let mut packets: Vec<Vec<Vec<u8>>> = vec![Vec::new(); info.streams.len()];
            while let Ok(Some(pk)) = dmx.next_packet() {
                if pk.stream < packets.len() && packets[pk.stream].len() < 48 {
                    packets[pk.stream].push(pk.data);
                }
                if packets.iter().all(|v| v.len() >= 48) {
                    break;
                }
            }
            for (si, st) in info.streams.iter().enumerate() {
                let pk = &packets[si];
                if pk.is_empty() {
                    continue;
                }
                let codec = st.codec;
                if !matches!(codec, Codec::H264 | Codec::Hevc | Codec::Av1 | Codec::Vp9 | Codec::Vp8 | Codec::Mjpeg | Codec::Mpeg2 | Codec::Aac | Codec::Opus | Codec::Ac3 | Codec::Eac3 | Codec::Alac | Codec::Flac) {
                    continue;
                }
                let t0 = std::time::Instant::now();
                for r in 0..rounds {
                    // Damage one to three packets.
                    let mut m = pk.clone();
                    for _ in 0..1 + rng(&mut seed) % 3 {
                        let k = (rng(&mut seed) % m.len() as u64) as usize;
                        m[k] = mutate(&m[k], &mut seed);
                    }
                    // (TIEPHOID_FUZZ_TRACE: each round's packets saved first, for a round that never ends.)
                    if std::env::var_os("TIEPHOID_FUZZ_TRACE").is_some() {
                        let dump: Vec<u8> = m.iter().flat_map(|x| (x.len() as u32).to_le_bytes().into_iter().chain(x.iter().copied())).collect();
                        std::fs::write(std::env::temp_dir().join(format!("tiephoid-fuzz-current-{name}")), dump).ok();
                        eprintln!("{name} round {r}");
                    }
                    let rt = std::time::Instant::now();
                    let ok = catch_unwind(AssertUnwindSafe(|| match codec {
                        Codec::H264 => {
                            if let Ok(mut d) = crate::media::h264::H264Decoder::new(&st.extradata) {
                                for x in &m {
                                    let _ = d.decode(x);
                                }
                            }
                        }
                        Codec::Hevc => {
                            if let Ok((nl, params)) = crate::media::hevc::parse_hvcc(&st.extradata) {
                                let mut d = crate::media::hevc_dec::HevcDecoder::default();
                                for n in &params {
                                    let _ = d.decode_nal(n);
                                }
                                for x in &m {
                                    for n in crate::media::hevc::split_nals(x, nl) {
                                        let _ = d.decode_nal(n);
                                    }
                                }
                                let _ = d.flush();
                            }
                        }
                        Codec::Av1 => {
                            if let Some(seq) = st.av1.clone() {
                                let mut d = crate::media::av1_decode::Av1Decoder::new(seq);
                                for x in &m {
                                    let _ = d.decode_tu(x);
                                }
                            }
                        }
                        Codec::Vp9 => {
                            let mut d = crate::media::vp9::Vp9Decoder::new();
                            for x in &m {
                                let _ = d.decode(x);
                            }
                        }
                        Codec::Vp8 => {
                            let mut d = crate::media::vp8::Vp8Decoder::new();
                            for x in &m {
                                let _ = d.decode(x);
                            }
                        }
                        Codec::Mpeg2 => {
                            let mut d = crate::media::mpeg2::Mpeg2Decoder::new(&st.extradata);
                            for x in &m {
                                let _ = d.decode(x, 0.0);
                            }
                            d.flush();
                        }
                        Codec::Mjpeg => {
                            for x in &m {
                                let _ = crate::media::mjpeg::decode(x, crate::media::mjpeg::Shape::of(st));
                            }
                        }
                        Codec::Aac => {
                            if let Some(asc) = st.aac.as_ref() {
                                let (mut asc, mut n) = (asc.clone(), 0);
                                crate::media::aac::look_for_sbr(&mut asc, || {
                                    n += 1;
                                    m.get(n - 1).cloned()
                                });
                                if let Ok(mut d) = crate::media::aac::AacDecoder::new(&asc) {
                                    d.starts_inside(&asc, 9);
                                    let mut out = Vec::new();
                                    for x in &m {
                                        let _ = d.decode(x, &mut out);
                                    }
                                }
                            }
                        }
                        Codec::Alac => {
                            if let Some(c) = crate::media::alac::Config::parse(&st.extradata) {
                                let mut d = crate::media::alac::Decoder::new(c);
                                let mut out = Vec::new();
                                for x in &m {
                                    out.clear();
                                    c.packet_samples(x);
                                    let _ = d.decode(x, &mut out);
                                }
                            }
                        }
                        Codec::Flac => {
                            for x in &m {
                                let _ = crate::media::flac::frame(x, 2, 16, &mut Vec::new());
                            }
                        }
                        Codec::Opus => {
                            if let Some(head) = crate::media::opus::parse_head(&st.extradata) {
                                let _ = crate::media::opus::decode_packets(&head, m.iter().map(|v| v.as_slice()), None);
                            }
                        }
                        _ => {
                            let all: Vec<u8> = m.concat();
                            let _ = crate::media::ac3::decode(&all);
                        }
                    }));
                    if let Err(e) = &ok {
                        failures.push(format!("{name} {} round {r}: {}", codec.name(), panic_text(e)));
                        if failures.len() < 20 {
                            let dump: Vec<u8> = m.iter().flat_map(|x| (x.len() as u32).to_le_bytes().into_iter().chain(x.iter().copied())).collect();
                            std::fs::write(std::env::temp_dir().join(format!("tiephoid-fuzz-{name}-{}-{r}", codec.name())), dump).ok();
                        }
                    }
                    if rt.elapsed() > std::time::Duration::from_secs(5) {
                        slow.push(format!("{name} {} round {r}: {:?}", codec.name(), rt.elapsed()));
                    }
                }
                eprintln!("{name} {}: {} packets, {rounds} rounds in {:.1} s", codec.name(), pk.len(), t0.elapsed().as_secs_f64());
            }
        }
        let _ = std::panic::take_hook();
        assert!(slow.is_empty(), "rounds that took over 5 s: {slow:?}");
        assert!(failures.is_empty(), "{} crashes: {:?}", failures.len(), &failures[..failures.len().min(20)]);
    }
}
