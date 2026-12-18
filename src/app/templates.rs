// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Templates: a saved stretch of timeline (clips with their effects and
//! transitions, titles over them) dropped into any episode, e.g. an intro or
//! an outro. A template is a small project file (`.tietemplate`) kept in a
//! library: the global one, or the office's (everyone in the office sees it).
//! Library > Use (or importing the file) puts it at the playhead.

use super::editor::{Clip, Copied, Editor, MediaItem};
use super::libstore::{self, Scope};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub const EXT: &str = "tietemplate";

/// A template file (by its extension).
pub fn is_template(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXT))
}

impl Editor {
    /// The selected clips (whole groups) and the titles within their stretch,
    /// as a template's text. None when nothing is selected.
    pub fn template_text(&self, ids: &[u64]) -> Option<String> {
        let group: HashSet<u64> = self.whole_groups(ids).into_iter().collect();
        if group.is_empty() {
            return None;
        }
        let clips: Vec<&Clip> = self.clips.iter().filter(|c| group.contains(&c.id)).collect();
        let (a, b) = clips.iter().fold((f64::MAX, f64::MIN), |(a, b), c| (a.min(c.start), b.max(c.end())));
        let media: HashSet<u64> = clips.iter().map(|c| c.media).collect();
        let full = self.project_text(None, false);
        let mut out = String::new();
        for (i, line) in full.lines().enumerate() {
            let mut it = line.split('\t');
            let rec = it.next().unwrap_or("");
            let field = |k: &str| line.split('\t').skip(1).find_map(|kv| kv.strip_prefix(k).and_then(|v| v.strip_prefix('='))).map(str::to_string);
            let num = |k: &str| field(k).and_then(|v| v.parse::<f64>().ok());
            let keep = i == 0
                || match rec {
                    "sequence" | "track" => true,
                    "media" => num("id").is_some_and(|id| media.contains(&(id as u64))),
                    "stream" => num("media").is_some_and(|id| media.contains(&(id as u64))),
                    "clip" => num("id").is_some_and(|id| group.contains(&(id as u64))),
                    "title" => num("start").is_some_and(|s| s >= a - 1e-6) && num("end").is_some_and(|e| e <= b + 1e-6),
                    _ => false,
                };
            if keep {
                out.push_str(line);
                out.push('\n');
            }
        }
        Some(out)
    }

    /// Puts a template at `at` (its tracks as saved; anything in the way
    /// stays and the template goes onto free tracks, like Paste). Its files
    /// join the project (ones already in it are reused). One undo step.
    pub fn insert_template(&mut self, text: &str, at: f64) -> Result<String, String> {
        let mut tmp = Editor::default();
        tmp.load_project_text(text, None).map_err(|e| format!("Not a template ({e})"))?;
        if tmp.clips.is_empty() && tmp.titles.is_empty() {
            return Err("The template is empty".into());
        }
        let a = tmp.clips.iter().map(|c| c.start).chain(tmp.titles.iter().map(|t| t.start)).fold(f64::MAX, f64::min);
        // Its files: the project's own when it has them, else added.
        let mut map: HashMap<u64, u64> = HashMap::new();
        let mut added = 0;
        for m in &tmp.media {
            if !tmp.clips.iter().any(|c| c.media == m.id) {
                continue;
            }
            let id = match self.media.iter().find(|o| o.info.path == m.info.path) {
                Some(o) => o.id,
                None => {
                    let id = self.new_id();
                    self.media.push(MediaItem { id, info: m.info.clone(), enabled: m.enabled.clone(), in_library: true, folder: None });
                    self.request_audio(id);
                    added += 1;
                    id
                }
            };
            map.insert(m.id, id);
        }
        let mut copied: Vec<Copied> = tmp.clips.iter().map(|c| Copied { clip: Clip { media: map.get(&c.media).copied().unwrap_or(c.media), hl: (0, 0, 0.0, 0), ..c.clone() }, pos: tmp.track_pos(c.track) }).collect();
        copied.sort_by(|x, y| x.clip.start.total_cmp(&y.clip.start));
        // Where it landed (Paste moves it past the end when its tracks are busy everywhere).
        let shift = if copied.is_empty() {
            self.begin_edit("Insert template");
            self.snap_frame(at.max(0.0)) - a
        } else {
            let ids = self.paste(&copied, at, "Insert template");
            let first = self.clip(ids[0]).map_or(at, |c| c.start);
            first - copied[0].clip.start
        };
        for t in &tmp.titles {
            let mut t = t.clone();
            t.start += shift;
            t.end += shift;
            self.titles.push(t);
        }
        self.titles.sort_by(|x, y| x.start.total_cmp(&y.start));
        self.update_duration_pub();
        let missing = tmp.media.iter().filter(|m| map.contains_key(&m.id) && !m.info.path.exists()).count();
        let mut msg = format!("Template put in at {}: {} clip(s), {} title(s)", self.timecode(a + shift), tmp.clips.len(), tmp.titles.len());
        if added > 0 {
            msg.push_str(&format!(", {added} file(s) added to the project"));
        }
        if missing > 0 {
            msg.push_str(&format!(" ({missing} file(s) missing: Media Library > Find moved files...)"));
        }
        Ok(msg)
    }
}

/// Saves a template as `name` into the library of `scope` (copied in, so it
/// stays when this project moves). Returns the message to show.
pub fn save(scope: Scope, project: Option<&Path>, name: &str, text: &str, user: &str) -> Result<String, String> {
    let name = super::office::safe_name(name.trim());
    if name.is_empty() {
        return Err("Give the template a name".into());
    }
    let dir = libstore::dir_of(scope, project).ok_or("Save the project first: its local library is kept beside it (or in its office)")?;
    // Written to a temporary file, then copied into the library like any other file.
    let tmp_dir = std::env::temp_dir().join(format!("tiephoid-template-{}", std::process::id()));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| e.to_string())?;
    let file = tmp_dir.join(format!("{name}.{EXT}"));
    std::fs::write(&file, text).map_err(|e| e.to_string())?;
    let r = libstore::add(scope, &dir, &file, true, user);
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_dir(&tmp_dir);
    r?;
    Ok(format!("Saved the template \"{name}\" in the {} library (Media Library > Library > Use puts it at the playhead)", if scope == Scope::Global { "global" } else { "office / local" }))
}

#[cfg(test)]
mod tests {
    use super::super::editor::{tests_support, Editor, TrackKind};

    fn ed_with_clip() -> (Editor, u64) {
        let mut ed = Editor::default();
        let m = tests_support::add(&mut ed, 1, 3.0);
        ed.insert_media(m, 5.0, None);
        let id = ed.clips.iter().find(|c| c.kind == TrackKind::Video).unwrap().id;
        ed.titles.push(super::super::titles::Title { start: 5.5, end: 7.0, design: crate::app::design::Design::from_text("TIETITLE").unwrap() });
        ed.titles.push(super::super::titles::Title { start: 20.0, end: 21.0, design: crate::app::design::Design::from_text("TIETITLE").unwrap() });
        (ed, id)
    }

    /// A template keeps the selected clip and the titles over it, and goes in
    /// at the playhead of another project, with its file, in one undo step.
    #[test]
    fn a_template_goes_into_another_project() {
        let (ed, id) = ed_with_clip();
        let text = ed.template_text(&[id]).unwrap();
        assert_eq!(text.lines().filter(|l| l.starts_with("clip\t")).count(), 2, "the video and its sound");
        assert_eq!(text.lines().filter(|l| l.starts_with("title\t")).count(), 1, "only the title over the clip");
        let mut other = Editor::default();
        let msg = other.insert_template(&text, 2.0).unwrap();
        assert!(msg.contains("2 clip(s), 1 title(s)"), "{msg}");
        assert_eq!(other.clips.len(), 2);
        assert!(other.clips.iter().all(|c| (c.start - 2.0).abs() < 1e-6));
        assert!((other.titles[0].start - 2.5).abs() < 1e-6, "{}", other.titles[0].start);
        assert_eq!(other.media.len(), 1);
        assert!(other.clips.iter().all(|c| c.media == other.media[0].id));
        other.undo();
        assert!(other.clips.is_empty() && other.titles.is_empty(), "one undo takes it all out");
        // In again over itself: the file is reused, the clip goes on another track.
        other.redo();
        other.insert_template(&text, 2.0).unwrap();
        assert_eq!(other.media.len(), 1);
        assert_eq!(other.clips.len(), 4);
        let v: Vec<usize> = other.clips.iter().filter(|c| c.kind == TrackKind::Video).map(|c| c.track).collect();
        assert_ne!(v[0], v[1], "the second goes on another track");
        // Saved into the project's local library, listed there as a template, and it reads back.
        let dir = std::env::temp_dir().join(format!("tiephoid-tpl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let proj = dir.join("show.tiephoid");
        assert!(super::save(super::Scope::Local, Some(&proj), "  ", &text, "me").is_err(), "a name is needed");
        super::save(super::Scope::Local, Some(&proj), "Intro", &text, "me").unwrap();
        let lib = super::libstore::local_dir(Some(&proj)).unwrap();
        let (items, _) = super::libstore::list(super::Scope::Local, &lib);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, "template");
        assert!(super::is_template(&items[0].path(&lib)));
        let back = std::fs::read_to_string(items[0].path(&lib)).unwrap();
        assert!(Editor::default().insert_template(&back, 0.0).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(Editor::default().template_text(&[]).is_none());
        assert!(Editor::default().insert_template("nonsense", 0.0).is_err());
    }
}
