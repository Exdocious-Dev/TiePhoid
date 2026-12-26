// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Whisper models for Transcribe: the sizes Whisper comes in (per language:
//! English has English-only versions of the smaller ones), where each file is
//! downloaded from and its SHA-256 (a download is kept only when it matches),
//! the pick ("whisper:<size>:<language>" or "whisper-file:<language>:<path>"
//! for a file the user already has), and running one on the GPU or the CPU.
//!
//! The files are OpenAI's Whisper weights in the ggml layout (whisper.cpp's
//! copies): MIT (large-v3-turbo; the ggml copies) and Apache-2.0 (the other
//! sizes). Their licence texts are in `assets/licenses/` and shown in the app.

use crate::media::speech::Word;
use crate::media::whisper;
#[cfg(windows)]
use crate::media::whisper::Engine;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Licence {
    Apache,
    Mit,
}

/// One Whisper size as a downloadable file.
#[derive(Debug, PartialEq)]
pub struct Size {
    pub id: &'static str,
    pub name: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha: &'static str,
    pub english_only: bool,
    pub licence: Licence,
    pub about: &'static str,
}

/// Every size offered (5-bit copies: a third of the full size, nearly the
/// same results). Sizes and SHA-256 from the files' own listing (2026-12-24).
pub const SIZES: &[Size] = &[
    Size { id: "tiny.en", name: "Tiny", file: "ggml-tiny.en-q5_1.bin", bytes: 32_166_155, sha: "c77c5766f1cef09b6b7d47f21b546cbddd4157886b3b5d6d4f709e91e66c7c2b", english_only: true, licence: Licence::Apache, about: "fastest, rough" },
    Size { id: "base.en", name: "Base", file: "ggml-base.en-q5_1.bin", bytes: 59_721_011, sha: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f", english_only: true, licence: Licence::Apache, about: "fast, fair" },
    Size { id: "small.en", name: "Small", file: "ggml-small.en-q5_1.bin", bytes: 190_098_681, sha: "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30", english_only: true, licence: Licence::Apache, about: "good" },
    Size { id: "medium.en", name: "Medium", file: "ggml-medium.en-q5_0.bin", bytes: 539_225_533, sha: "76733e26ad8fe1c7a5bf7531a9d41917b2adc0f20f2e4f5531688a8c6cd88eb0", english_only: true, licence: Licence::Apache, about: "very good, slower" },
    Size { id: "tiny", name: "Tiny", file: "ggml-tiny-q5_1.bin", bytes: 32_152_673, sha: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7", english_only: false, licence: Licence::Apache, about: "fastest, rough" },
    Size { id: "base", name: "Base", file: "ggml-base-q5_1.bin", bytes: 59_707_625, sha: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898", english_only: false, licence: Licence::Apache, about: "fast, fair" },
    Size { id: "small", name: "Small", file: "ggml-small-q5_1.bin", bytes: 190_085_487, sha: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb", english_only: false, licence: Licence::Apache, about: "good" },
    Size { id: "medium", name: "Medium", file: "ggml-medium-q5_0.bin", bytes: 539_212_467, sha: "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f", english_only: false, licence: Licence::Apache, about: "very good, slower" },
    Size { id: "large-v3", name: "Large-v3", file: "ggml-large-v3-q5_0.bin", bytes: 1_081_140_203, sha: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1", english_only: false, licence: Licence::Apache, about: "best, slowest (a GPU helps)" },
    Size { id: "turbo", name: "Turbo", file: "ggml-large-v3-turbo-q5_0.bin", bytes: 574_041_195, sha: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2", english_only: false, licence: Licence::Mit, about: "near the best, much faster" },
];

/// Where the files come from, tried in order (the name is added at the end).
pub const SOURCES: &[&str] = &["https://huggingface.co/ggerganov/whisper.cpp/resolve/main/"];

pub const LICENCE_OPENAI: &str = include_str!("../../assets/licenses/whisper-openai-mit.txt");
pub const LICENCE_GGML: &str = include_str!("../../assets/licenses/whisper-ggml-mit.txt");
pub const LICENCE_APACHE: &str = include_str!("../../assets/licenses/apache-2.0.txt");

/// The notice shown where models are offered.
pub const NOTICE: &str = "Whisper models are made by OpenAI and free to use: Turbo under the MIT licence, the other sizes under the Apache License 2.0; these copies (ggml) are from the whisper.cpp project, MIT. Tiephoid runs them with its own engine.";

/// Every licence text, for the Licences window.
pub fn licences() -> String {
    format!(
        "{NOTICE}\n\nWhisper (OpenAI): MIT licence\n\n{LICENCE_OPENAI}\n\nThe ggml copies (whisper.cpp): MIT licence\n\n{LICENCE_GGML}\n\nWhisper Tiny, Base, Small, Medium and Large-v3 weights: Apache License 2.0\n(Tiephoid reads them in the ggml layout, unchanged in what they compute.)\n\n{LICENCE_APACHE}"
    )
}

/// The sizes for a language, smallest first (English: the English-only
/// versions up to Medium, then Large-v3 and Turbo).
pub fn sizes_for(lang: &str) -> Vec<&'static Size> {
    let en = lang == "en";
    SIZES.iter().filter(|s| if en { s.english_only || matches!(s.id, "large-v3" | "turbo") } else { !s.english_only }).collect()
}

pub fn size(id: &str) -> Option<&'static Size> {
    SIZES.iter().find(|s| s.id == id)
}

pub fn path_of(s: &Size) -> Option<PathBuf> {
    super::voice_fit::models_dir().map(|d| d.join(s.file))
}

/// Downloaded and whole.
pub fn ready(s: &Size) -> bool {
    path_of(s).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.len() == s.bytes)
}

/// A language's name ("es" -> "Spanish").
pub fn lang_name(code: &str) -> &'static str {
    whisper::LANGS.iter().find(|l| l.0 == code).map_or("English", |l| l.1)
}

/// What a pick means.
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    Size(&'static Size, String),
    File(PathBuf, String),
}

pub fn parse(pick: &str) -> Option<Pick> {
    if let Some(r) = pick.strip_prefix("whisper:") {
        let (id, lang) = r.split_once(':').unwrap_or((r, "en"));
        return size(id).map(|s| Pick::Size(s, lang.to_string()));
    }
    if let Some(r) = pick.strip_prefix("whisper-file:") {
        let (lang, path) = r.split_once(':')?;
        return Some(Pick::File(PathBuf::from(path), lang.to_string()));
    }
    None
}

pub fn pick_size(s: &Size, lang: &str) -> String {
    format!("whisper:{}:{lang}", s.id)
}

pub fn pick_file(path: &std::path::Path, lang: &str) -> String {
    format!("whisper-file:{lang}:{}", path.display())
}

/// On screen: "Whisper Turbo, Spanish".
pub fn pick_label(pick: &str) -> Option<String> {
    Some(match parse(pick)? {
        Pick::Size(s, l) => format!("Whisper {}, {}", s.name, lang_name(&l)),
        Pick::File(p, l) => format!("Whisper ({}), {}", p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), lang_name(&l)),
    })
}

/// The file and language to transcribe with, or why not.
pub fn resolve(pick: &str) -> Option<Result<(PathBuf, String), String>> {
    Some(match parse(pick)? {
        Pick::Size(s, l) => match path_of(s) {
            Some(p) if ready(s) => Ok((p, l)),
            _ => Err(format!("Whisper {} isn't downloaded yet: pick it in the Transcript panel's model list to download it ({} MB)", s.name, s.bytes / 1_000_000)),
        },
        Pick::File(p, l) => {
            if p.is_file() {
                Ok((p, l))
            } else {
                Err(format!("The Whisper file {} isn't there any more: pick another in the Transcript panel", p.display()))
            }
        }
    })
}

/// A download in the background.
pub struct Download {
    pub id: &'static str,
    pub got: Arc<AtomicU64>,
    pub total: u64,
    pub cancel: Arc<AtomicBool>,
    pub rx: std::sync::mpsc::Receiver<Result<(), String>>,
}

impl Download {
    pub fn percent(&self) -> u64 {
        self.got.load(Ordering::Relaxed) * 100 / self.total.max(1)
    }
}

pub fn start_download(s: &'static Size) -> Download {
    let got = Arc::new(AtomicU64::new(0));
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel();
    let (g2, c2) = (got.clone(), cancel.clone());
    std::thread::spawn(move || {
        let r = (|| {
            let to = path_of(s).ok_or("there is no models folder")?;
            if let Some(d) = to.parent() {
                std::fs::create_dir_all(d).map_err(|e| format!("couldn't make {}: {e}", d.display()))?;
            }
            let mut last = String::new();
            for src in SOURCES {
                let url = format!("{src}{}", s.file);
                match crate::platform::https::download(&url, &to, s.bytes, s.sha, &mut |n| {
                    g2.store(n, Ordering::Relaxed);
                    !c2.load(Ordering::Relaxed)
                }) {
                    Ok(()) => return Ok(()),
                    Err(e) if e == "cancelled" => return Err(e),
                    Err(e) => last = e,
                }
            }
            Err(last)
        })();
        let _ = tx.send(r);
    });
    Download { id: s.id, got, total: s.bytes, cancel, rx }
}

/// Runs a Whisper model: on the GPU when there is one, else the CPU.
pub struct Runner<'a> {
    m: &'a whisper::Model,
    #[cfg(windows)]
    gpu: Option<crate::media::whisper_gpu::Gpu<'a>>,
    cpu: whisper::Cpu<'a>,
}

impl<'a> Runner<'a> {
    pub fn new(m: &'a whisper::Model) -> Runner<'a> {
        Runner {
            m,
            #[cfg(windows)]
            gpu: if std::env::var_os("TIEPHOID_WHISPER_CPU").is_none() { crate::media::whisper_gpu::Gpu::new(m).ok() } else { None },
            cpu: whisper::Cpu::new(m),
        }
    }

    pub fn on_gpu(&self) -> bool {
        #[cfg(windows)]
        return self.gpu.is_some();
        #[cfg(not(windows))]
        false
    }

    /// Words with times (seconds into `pcm`, 16 kHz mono).
    pub fn words(&mut self, pcm: &[f32], lang: &str, cancel: &AtomicBool, progress: &dyn Fn(f64)) -> Vec<Word> {
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut segs = None;
        #[cfg(windows)]
        if let Some(g) = self.gpu.as_mut() {
            let s = whisper::transcribe(self.m, g, pcm, lang, cancel, progress);
            if g.healthy() {
                segs = Some(s);
            } else {
                // The card let us down part way: this sound again, and the rest, on the CPU.
                self.gpu = None;
            }
        }
        let segs = segs.unwrap_or_else(|| whisper::transcribe(self.m, &mut self.cpu, pcm, lang, cancel, progress));
        let mut w = whisper::words(self.m, &segs);
        whisper::tighten(&mut w, pcm);
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_read_back_and_sizes_fit_their_language() {
        let t = size("turbo").expect("turbo");
        assert_eq!(parse(&pick_size(t, "es")), Some(Pick::Size(t, "es".into())));
        assert_eq!(pick_label(&pick_size(t, "es")).as_deref(), Some("Whisper Turbo, Spanish"));
        let f = std::path::Path::new("C:\\models\\my model.bin");
        assert_eq!(parse(&pick_file(f, "en")), Some(Pick::File(f.to_path_buf(), "en".into())));
        assert_eq!(parse("speech.tiem"), None, "our own models stay as they are");
        let en: Vec<&str> = sizes_for("en").iter().map(|s| s.id).collect();
        assert_eq!(en, ["tiny.en", "base.en", "small.en", "medium.en", "large-v3", "turbo"]);
        let es: Vec<&str> = sizes_for("es").iter().map(|s| s.id).collect();
        assert_eq!(es, ["tiny", "base", "small", "medium", "large-v3", "turbo"]);
        assert!(SIZES.iter().all(|s| s.sha.len() == 64 && s.bytes > 1_000_000));
        assert!(licences().contains("Copyright (c) 2022 OpenAI") && licences().contains("The ggml authors") && licences().contains("Apache License"));
        // Not downloaded (tests have their own models folder): it says how to get it.
        assert!(resolve(&pick_size(t, "en")).is_some_and(|r| r.is_err()));
    }
}
