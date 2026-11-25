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
            let kind = if name.ends_with(".mp3") { 0 } else if name.ends_with(".flac") { 1 } else if name.ends_with(".gz") { 2 } else if name.ends_with(".png") { 3 } else if name.ends_with(".jpg") { 4 } else if name.ends_with(".mkv") { 5 } else if name.ends_with(".mp4") { 6 } else { continue };
            // The undamaged file must open from memory (else the rounds test nothing).
            if kind >= 5 {
                let input: crate::media::Input = Box::new(std::io::Cursor::new(d.clone()));
                let n = if kind == 5 {
                    crate::media::mkv::MkvDemuxer::open_input(input, d.len() as u64, std::path::Path::new(&name)).map(|mut x| (0..50).filter(|_| matches!(crate::media::Demuxer::next_packet(&mut x), Ok(Some(_)))).count())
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
                    5 | 6 => {
                        // Containers, read from memory: open, then read up to 400 packets and seek once.
                        let len = m.len() as u64;
                        let input: crate::media::Input = Box::new(std::io::Cursor::new(m.clone()));
                        let dmx: Option<Box<dyn crate::media::Demuxer>> = if kind == 5 {
                            crate::media::mkv::MkvDemuxer::open_input(input, len, std::path::Path::new(&name)).ok().map(|d| Box::new(d) as Box<dyn crate::media::Demuxer>)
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
}
