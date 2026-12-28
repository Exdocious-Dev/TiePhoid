// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Menu / panel `Action` handling for `Tiephoid` (split from `mod.rs` for C2).

use super::browser::FileBrowser;
use super::dock::{self, Dock};
use super::editor;
use super::effects_panel;
use super::export_dialog::ExportDialog;
use super::menu::Action;
use super::panels::PanelId;
use super::prefs_dialog::PrefsDialog;
use super::project_ops::{self, ListKind, ListWindow, Then};
use super::{
    audio, audiofx, captions, design, designer, install_dialog, library, libstore, office, panels, proxy, quiet,
    sounds, Modal, Tiephoid, POP_CC, POP_DESIGNER, POP_EXPORT, POP_PREFS, POP_QUIET,
};

impl Tiephoid {
    /// Shows panel `p`; with "Panels follow their work" on, the timeline lane
    /// that goes with it turns on and a panel that works on the picture opens
    /// beside the Timeline Preview rather than over it.
    pub(super) fn show_panel(&mut self, p: PanelId) {
        if !self.prefs.smart_panels {
            self.dock.show(p);
            return;
        }
        if self.dock.show_beside_picture(p) {
            self.status = format!("{} opened beside the Timeline Preview, so the picture stays in view", p.title());
        }
        match p {
            PanelId::Transcript => self.editor.cap_timeline = true,
            PanelId::Areas => self.editor.area_timeline = true,
            _ => {}
        }
    }

    /// Something was done at the timeline's playhead: its preview is shown.
    pub(super) fn timeline_worked(&mut self) {
        if self.dock.preview_the_timeline() {
            self.editor.source.playing = false;
        }
    }

    pub(super) fn apply(&mut self, a: Action) {
        // In / Out on the Media Preview while it is in use (its own file's marks).
        if matches!(a, Action::MarkIn | Action::MarkOut | Action::ClearInOut) && self.dock.media_preview_in_use() && self.editor.selected_media.is_some() {
            let t = self.editor.source.position;
            let e = &mut self.editor;
            match a {
                Action::MarkIn => {
                    e.src_in = Some(t);
                    if e.src_out.is_some_and(|o| o <= t) {
                        e.src_out = None;
                    }
                    self.status = format!("Media Preview In at {} (comma inserts it at the timeline's playhead, full stop overwrites)", e.timecode(t));
                }
                Action::MarkOut => {
                    e.src_out = Some(t);
                    if e.src_in.is_some_and(|i| i >= t) {
                        e.src_in = None;
                    }
                    self.status = format!("Media Preview Out at {} (comma inserts it at the timeline's playhead, full stop overwrites)", e.timecode(t));
                }
                _ => {
                    (e.src_in, e.src_out) = (None, None);
                    self.status = "Media Preview In / Out cleared".into();
                }
            }
            return;
        }
        if matches!(a, Action::Split | Action::GoIn | Action::GoOut | Action::MarkIn | Action::MarkOut | Action::AddMarker | Action::AddChapter | Action::KeyframeHere | Action::HighlightAround) {
            self.timeline_worked();
        }
        match a {
            Action::NewProject => self.guard(Then::New),
            Action::CloseProject => self.guard(Then::CloseProject),
            Action::ShowHome => {
                self.menu.close();
                let mut h = self.home.take().unwrap_or_default();
                h.refresh();
                self.home = Some(h);
            }
            Action::OpenPath(p) => self.guard(Then::OpenPath(p)),
            Action::RemoveRecent(p) => {
                self.prefs.recent.retain(|r| !project_ops::same_path(r, &p));
                self.save_prefs();
            }
            Action::RenameRecent(old, new) => {
                let new = project_ops::canon_path(&new);
                for r in self.prefs.recent.iter_mut() {
                    if project_ops::same_path(r, &old) {
                        *r = new.clone();
                    }
                }
                self.save_prefs();
            }
            Action::NewEpisode(b) => self.guard(Then::NewEpisode(b)),
            Action::OpenProject => self.guard(Then::OpenBrowse),
            Action::OpenRecent(i) => {
                if let Some(p) = self.prefs.recent.get(i).cloned() {
                    self.guard(Then::OpenPath(p));
                }
            }
            Action::Install => {
                self.menu.close();
                self.install_dialog = Some(install_dialog::InstallDialog::from_help());
            }
            Action::Uninstall => {
                self.menu.close();
                // Never straight away: a page asks first (it can't be undone).
                self.install_dialog = Some(install_dialog::InstallDialog::uninstall());
            }
            Action::ShowRecent => {
                self.menu.close();
                self.list_window = Some(ListWindow { kind: ListKind::Recent, scroll: 0 });
            }
            Action::ShowAutosaves => {
                self.menu.close();
                self.list_window = Some(ListWindow { kind: ListKind::Autosaves, scroll: 0 });
            }
            Action::Save => self.save(None),
            Action::SaveAs => self.save_as(None),
            Action::ReplaceFromFile(cid) => {
                self.replace_target = Some(cid);
                self.apply(Action::ImportMedia);
            }
            Action::RelinkMedia => {
                let mut b = FileBrowser::new(self.last_dir.clone());
                b.for_relink = true;
                self.browser = Some(b);
                self.status = "Pick one of the missing files where it is now: the others are looked for in its folder and the folders inside it".into();
            }
            Action::LibraryDelete(scope, dir, id, name, sure) => {
                if !sure {
                    let what = format!("\"{name}\" from the library (a copy kept in the library folder is deleted too; a file used where it is stays)");
                    self.ask = Some(project_ops::Ask::Delete { what, then: Box::new(Action::LibraryDelete(scope, dir, id, name, true)) });
                } else {
                    self.status = match super::libstore::delete(scope, &dir, &id, &self.editor.user_name) {
                        Ok(()) => format!("Deleted \"{name}\" from the library"),
                        Err(e) => format!("Couldn't delete \"{name}\" from the library: {e}"),
                    };
                    self.editor.lib.shelf_ui.cache = None;
                }
            }
            Action::LibraryAdd(scope) => {
                let mut b = FileBrowser::new(self.last_dir.clone());
                b.for_library = Some(scope);
                self.browser = Some(b);
            }
            Action::UseFiles(paths) => self.import_paths(&paths, None),
            Action::UseFilesAt(paths, x, y) => self.import_paths(&paths, Some((x, y))),
            Action::UseFilesAtEnd(paths) => {
                self.import_paths(&paths, None);
                let ids: Vec<u64> = paths.iter().filter_map(|p| self.editor.media.iter().find(|m| m.info.path == *p).map(|m| m.id)).collect();
                if !ids.is_empty() {
                    let n = super::library::append(&mut self.editor, &ids);
                    if self.editor.pending_add.is_none() {
                        self.status = format!("Put {n} file(s) at the end of the timeline");
                    }
                }
            }
            Action::FollowUnder => {
                self.menu.close();
                let ed = &self.editor;
                let t = ed.program.position;
                let pick = ed.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video && ed.selected.contains(&c.id)).min_by_key(|c| c.track).map(|c| c.id);
                self.status = match pick {
                    Some(id) => self.editor.start_follow(id, t, false),
                    None => "Select the clip that should follow (a sticker, picture or title clip over another clip)".into(),
                };
            }
            Action::SwitchSubject => {
                self.menu.close();
                let t = self.editor.program.position;
                self.status = self.editor.switch_subject(t, 0.5);
            }
            Action::AdjustmentLayer => {
                self.menu.close();
                self.status = self.editor.add_adjustment_layer();
            }
            Action::TrackShape => {
                self.menu.close();
                let ed = &self.editor;
                let t = ed.program.position;
                let pick = ed
                    .clips
                    .iter()
                    .filter(|c| c.kind == crate::app::editor::TrackKind::Video)
                    .find(|c| ed.selected.contains(&c.id))
                    .or_else(|| ed.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video && c.start <= t && t < c.end()).min_by_key(|c| c.track))
                    .map(|c| c.id);
                self.status = match pick {
                    Some(id) => self.editor.start_track(id, t),
                    None => "Select the video clip whose shape should follow its subject".into(),
                };
            }
            Action::ReframeVertical => {
                self.menu.close();
                let ed = &self.editor;
                let t = ed.program.position;
                let pick = ed
                    .clips
                    .iter()
                    .filter(|c| c.kind == crate::app::editor::TrackKind::Video)
                    .find(|c| ed.selected.contains(&c.id))
                    .or_else(|| ed.clips.iter().filter(|c| c.kind == crate::app::editor::TrackKind::Video && c.start <= t && t < c.end()).min_by_key(|c| c.track))
                    .map(|c| c.id);
                self.status = match pick {
                    Some(id) => self.editor.start_reframe(id),
                    None => "Select the video clip to reframe (or put the playhead over it)".into(),
                };
            }
            Action::MakeMulticam => {
                self.menu.close();
                let sel = self.editor.selected.clone();
                self.status = self.editor.make_multicam(&sel);
            }
            Action::MulticamAngle(k) => {
                let t = self.editor.program.position;
                self.status = self.editor.multicam_cut(k, t);
            }
            Action::MatchColours => {
                self.menu.close();
                self.status = self.editor.match_colours_cmd();
            }
            Action::SaveTemplate => {
                self.menu.close();
                let sel = self.editor.selected.clone();
                match self.editor.template_text(&sel) {
                    None => self.status = "Select the clips of the intro / outro first (the titles over them come along)".into(),
                    Some(text) => {
                        let scope = if self.project_path.as_deref().and_then(office::office_dir_of).is_some() { libstore::Scope::Local } else { libstore::Scope::Global };
                        self.tpl_prompt = Some((text, scope));
                        self.ws_prompt = Some((crate::ui::textfield::TextField { focused: true, ..Default::default() }, String::new()));
                    }
                }
            }
            Action::ImportMedia => {
                self.menu.close();
                let mut start = self.last_dir.clone();
                let mut recent = self.prefs.recent_folders.clone();
                // An office episode: its office's Media first, then the episode's own Media and Sounds.
                if let (Some(ep), Some(pp)) = (&self.editor.episode, &self.project_path) {
                    let mut own = Vec::new();
                    if let Some(d) = office::dir_of(&ep.office) {
                        own.push(d.join("Media"));
                        own.push(d.join("Sounds"));
                    }
                    if let Some(d) = pp.parent() {
                        own.push(d.join("Media"));
                        own.push(d.join("Sounds"));
                    }
                    own.retain(|d| d.is_dir());
                    if let Some(first) = own.first() {
                        start = first.clone();
                    }
                    recent.retain(|r| !own.contains(r));
                    own.extend(recent);
                    recent = own;
                }
                let mut b = FileBrowser::new(start);
                b.recent = recent;
                self.browser = Some(b);
            }
            Action::Export => {
                self.menu.close();
                if self.export_bg.is_some() {
                    self.show_export();
                } else if self.export_dialog.is_some() {
                    self.raise_popup(POP_EXPORT);
                } else if self.editor.clips.is_empty() {
                    self.status = "Nothing to export: the timeline is empty".into();
                } else {
                    let mut d = ExportDialog::new(&self.editor, &self.prefs);
                    // An office episode exports to the office's Exports\<episode>\, named by the office.
                    if let (Some(ep), Some(pp)) = (&self.editor.episode, &self.project_path) {
                        if let Some(p) = office::load(&ep.office).and_then(|o| office::export_path(&o, ep, pp, "mp4")) {
                            d.path = p;
                        }
                    } else if let Some(n) = self.project_path.as_ref().and_then(|p| p.file_stem()) {
                        d.suggest_title(&n.to_string_lossy());
                    }
                    self.export_dialog = Some(d);
                }
            }
            Action::ExportStill => {
                self.menu.close();
                if self.editor.clips.is_empty() {
                    self.status = "Nothing to export: the timeline is empty".into();
                } else {
                    let dir = if self.prefs.export_folder == 1 && self.prefs.export_dir.is_dir() { self.prefs.export_dir.clone() } else { super::export_dialog::videos_dir().unwrap_or_else(|| self.last_dir.clone()) };
                    let name = self.project_path.as_ref().and_then(|p| p.file_stem()).map(|s| format!("{} still", s.to_string_lossy())).unwrap_or_else(|| "Still".into());
                    let path = dir.join(format!("{name}.png"));
                    self.browser = Some(FileBrowser::save_with_ext(&path, "png"));
                }
            }
            Action::Exit => self.guard(Then::Quit),
            Action::Undo => {
                self.status = match self.editor.undo() {
                    Some(l) => format!("Undo: {l}"),
                    None => "Nothing to undo".into(),
                }
            }
            Action::Redo => {
                self.status = match self.editor.redo() {
                    Some(l) => format!("Redo: {l}"),
                    None => "Nothing to redo".into(),
                }
            }
            Action::Delete if self.library_focused() && !self.editor.lib.selection.is_empty() => {
                let ids = self.editor.lib.selection.clone();
                let n = library::remove_from_library(&mut self.editor, &ids);
                self.status = format!("Removed {n} file(s) from the library (files on disk are untouched)");
            }
            Action::Delete if self.editor.selected.is_empty() && self.editor.fx_sel.is_some() => {
                if let Some(g) = self.editor.fx_sel {
                    self.editor.remove_region(g);
                    self.status = "Placed effect removed (Ctrl+Z brings it back)".into();
                }
            }
            Action::Delete if self.editor.selected.is_empty() && self.editor.tr_sel.is_some() => {
                if let Some((cid, at_start)) = self.editor.tr_sel.take() {
                    self.editor.record_edit("Remove transition");
                    if let Some(c) = self.editor.clips.iter_mut().find(|c| c.id == cid) {
                        if at_start {
                            c.tin = None;
                        } else {
                            c.tout = None;
                        }
                    }
                    self.status = "Transition removed (Ctrl+Z brings it back)".into();
                }
            }
            Action::Delete if self.editor.selected.is_empty() && self.editor.title_sel.is_some() => {
                let i = self.editor.title_sel.unwrap_or(0);
                self.editor.delete_title(i);
                self.status = "Title deleted (Ctrl+Z brings it back)".into();
            }
            Action::Delete if self.editor.selected.is_empty() && !self.editor.key_sel.is_empty() => {
                let n = self.editor.delete_selected_keys();
                self.status = if n > 0 {
                    format!("Deleted {n} keyframe(s) (Ctrl+Z brings them back)")
                } else {
                    "Nothing selected".into()
                };
            }
            Action::Delete => {
                let n = self.editor.delete_selected();
                self.status = if n > 0 { format!("Deleted {n} clip(s)") } else { "Nothing selected".into() };
            }
            Action::SelectAll if self.library_focused() => {
                self.editor.lib.selection = self.editor.media.iter().filter(|m| m.in_library).map(|m| m.id).collect();
                self.status = format!("Selected {} file(s) in the library", self.editor.lib.selection.len());
            }
            Action::SelectAll => {
                self.editor.select_all();
                self.status = format!("Selected {} clip(s)", self.editor.selected.len());
            }
            Action::Copy | Action::Cut => {
                let ed = &mut self.editor;
                let sel = ed.selected.clone();
                ed.clipboard = ed.copy_groups(&sel);
                let n = ed.clipboard.len();
                if n == 0 {
                    self.status = "Nothing selected".into();
                } else if matches!(a, Action::Cut) {
                    ed.delete_clips(&sel);
                    self.status = format!("Cut {n} clip(s)");
                } else {
                    self.status = format!("Copied {n} clip(s)");
                }
            }
            Action::Paste => {
                let ed = &mut self.editor;
                let clip = ed.clipboard.clone();
                let at = ed.program.position;
                let n = ed.paste(&clip, at, "Paste").len();
                self.status = if n > 0 { format!("Pasted {n} clip(s)") } else { "Clipboard is empty".into() };
            }
            Action::Split => {
                let ed = &mut self.editor;
                let t = ed.program.position;
                let sel: Vec<u64> = ed.selected.iter().copied().filter(|id| ed.clip(*id).is_some_and(|c| c.start < t && c.end() > t)).collect();
                let only = if sel.is_empty() { None } else { Some(&sel[..]) };
                self.status = if ed.split_all(t, only) { format!("Split at {}", ed.timecode(t)) } else { "No clip under the playhead".into() };
            }
            Action::GoIn | Action::GoOut => {
                let go_in = matches!(a, Action::GoIn);
                match if go_in { self.editor.mark_in } else { self.editor.mark_out } {
                    Some(t) => {
                        self.editor.program.playing = false;
                        self.editor.program.position = t;
                        self.editor.reveal = Some(t);
                    }
                    None => self.status = format!("No {} set (I / O sets it)", if go_in { "In" } else { "Out" }),
                }
            }
            Action::DeleteInOut | Action::LiftInOut => {
                let close = matches!(a, Action::DeleteInOut);
                match (self.editor.mark_in, self.editor.mark_out) {
                    (Some(i), Some(o)) if o > i => {
                        let n = self.editor.delete_range(i, o, close);
                        self.status = format!("{} In to Out ({n} clip piece(s)){}", if close { "Deleted" } else { "Lifted" }, if close { ", the gap closed" } else { ", a gap left" });
                    }
                    _ => self.status = "Set In and Out first (I / O)".into(),
                }
            }
            Action::RippleDelete => {
                let sel = self.editor.selected.clone();
                let n = self.editor.ripple_delete(&sel);
                self.status = if n > 0 { format!("Ripple deleted {n} clip(s)") } else { "Nothing selected".into() };
            }
            Action::Duplicate => {
                let sel = self.editor.selected.clone();
                let n = self.editor.duplicate(&sel).len();
                self.status = if n > 0 { format!("Duplicated {n} clip(s)") } else { "Nothing selected".into() };
            }
            Action::Link => {
                let sel = self.editor.selected.clone();
                self.status = if self.editor.link(&sel) { "Linked".into() } else { "Select clips from two or more groups to link".into() };
            }
            Action::Unlink => {
                let sel = self.editor.selected.clone();
                self.status = if self.editor.unlink(&sel) { "Unlinked".into() } else { "Nothing linked selected".into() };
            }
            Action::AddMarker => {
                let t = self.editor.program.position;
                let added = self.editor.toggle_marker(t);
                self.status = format!("Marker {} at {}", if added { "added" } else { "removed" }, self.editor.timecode(t));
            }
            Action::AddChapter => {
                let t = self.editor.program.position;
                if let Some(i) = self.editor.add_chapter(t) {
                    // The timeline opens its name box at the playhead.
                    self.editor.name_at_playhead = Some(i);
                    self.status = format!("Chapter at {}: type its name, Enter to keep it", self.editor.timecode(t));
                }
            }
            Action::MarkIn => {
                let t = self.editor.program.position;
                self.editor.set_mark_in(t);
                self.status = format!("In at {}", self.editor.timecode(t));
            }
            Action::MarkOut => {
                let t = self.editor.program.position;
                self.editor.set_mark_out(t);
                self.status = format!("Out at {}", self.editor.timecode(t));
            }
            Action::PlaceRange(overwrite) => match self.editor.src_range() {
                None => self.status = "Open a file in the Media Preview first (double-click it in the Media Library); I and O there choose the part".into(),
                Some((m, a, b)) => {
                    let at = self.editor.program.position;
                    if self.editor.place_range(m, a, b, at, overwrite) {
                        self.timeline_worked();
                        let len = self.editor.timecode(b - a);
                        self.status = format!("{} {len} at {}", if overwrite { "Overwrote with" } else { "Inserted" }, self.editor.timecode(at));
                        // (The playhead goes to its end, ready for the next.)
                        self.editor.program.position = self.editor.snap_frame(at + (b - a));
                    } else {
                        self.status = "It couldn't go there: a locked channel is in the way".into();
                    }
                }
            },
            Action::ClearInOut => {
                self.editor.mark_in = None;
                self.editor.mark_out = None;
                self.status = "In / Out cleared".into();
            }
            Action::ToggleLoop => {
                let l = &mut self.editor.program.looping;
                *l = !*l;
                self.status = format!("Loop {}", if *l { "on" } else { "off" });
            }
            Action::ToggleFollow => {
                self.editor.follow = !self.editor.follow;
                self.status = format!("Follow playhead {}", if self.editor.follow { "on" } else { "off" });
            }
            Action::ToggleMute => {
                self.editor.muted = !self.editor.muted;
                self.status = if self.editor.muted { "Muted".into() } else { "Sound on".into() };
            }
            Action::Notify(s) => self.status = s,
            Action::SetScale(n) => {
                let n = n.clamp(1, 4);
                if n > self.fit_scale {
                    // Bigger than the window holds: everything would not fit.
                    let (w, h) = (super::MIN_UI.0 * n, super::MIN_UI.1 * n);
                    self.status = format!("Interface scale {n}x needs a window of at least {w} x {h}; staying at {}x", self.ui_scale());
                } else {
                    self.auto_scale = false;
                    self.scale = n;
                    self.remember_scale();
                    self.status = format!("Interface scale {}x", self.scale);
                }
            }
            Action::AutoScale => {
                self.auto_scale = true;
                self.scale = self.auto_scale_value();
                self.remember_scale();
                self.status = format!("Interface scale automatic ({}x)", self.ui_scale());
            }
            Action::CancelPrefs => self.cancel_prefs(),
            Action::ApplyPrefs(p, close) => {
                let n = super::prefs_dialog::changes(&self.prefs, &p);
                self.prefs = *p;
                self.apply_prefs(false);
                self.status = match self.prefs.save() {
                    Ok(path) => format!("Preferences applied and saved: {n} setting{} changed ({})", if n == 1 { "" } else { "s" }, path.display()),
                    Err(e) => format!("Preferences applied, but could not be saved: {e}"),
                };
                if close {
                    self.prefs_dialog = None;
                }
            }
            Action::ToggleSnapping => {
                self.editor.snapping = !self.editor.snapping;
                self.status = format!("Snapping {}", if self.editor.snapping { "on" } else { "off" });
            }
            Action::Preferences => {
                self.menu.close();
                // Already open (maybe behind Tiephoid's window): brought to the front, as it is.
                if self.prefs_dialog.is_some() {
                    self.raise_popup(POP_PREFS);
                } else {
                    self.prefs_dialog = Some(PrefsDialog::new(&self.prefs));
                }
            }
            Action::TogglePanel(p) => {
                if self.dock.is_shown(p) {
                    self.dock.hide(p);
                } else {
                    self.show_panel(p);
                }
            }
            Action::ShowPanel(p) => self.show_panel(p),
            Action::ShowPanelGroup(g) => {
                if let Some((name, ps)) = panels::PANEL_GROUPS.get(g) {
                    for p in ps.iter() {
                        if !self.dock.is_shown(*p) {
                            self.dock.show(*p);
                        }
                    }
                    self.status = format!("Showing every {name} panel");
                }
            }
            Action::HidePanelGroup(g) => {
                if let Some((name, ps)) = panels::PANEL_GROUPS.get(g) {
                    for p in ps.iter() {
                        self.dock.hide(*p);
                    }
                    self.status = format!("The {name} panels are hidden (View > Panels brings them back)");
                }
            }
            Action::ToggleLane(i) => {
                let on = !self.editor.lanes().get(i).copied().unwrap_or(true);
                self.editor.set_lane(i, on);
            }
            Action::ToggleSmartPanels => {
                self.prefs.smart_panels = !self.prefs.smart_panels;
                let _ = self.prefs.save();
                self.status = if self.prefs.smart_panels { "Panels follow their work: on".into() } else { "Panels follow their work: off (panels open where they were, lanes as you set them)".into() };
            }
            Action::ShowAllPanels => {
                for p in PanelId::ALL {
                    if !self.dock.is_shown(p) {
                        self.dock.show(p);
                    }
                }
            }
            Action::ResetLayout => {
                self.dock = Dock::default();
                self.status = "Layout reset".into();
            }
            Action::UseWorkstation(name) => match dock::workstation(&name) {
                Some(d) => {
                    // Its timeline lanes too (captions only for Subtitles, every lane for Social clipping...).
                    if let Some(l) = d.lanes {
                        for (i, on) in l.iter().enumerate() {
                            self.editor.set_lane(i, *on);
                        }
                    }
                    // The Effects panel on the tab it's for (Colour opens on Colour).
                    if let Some(f) = d.fx_tab {
                        self.editor.fx_tab = f;
                    }
                    // Captions on the picture only in Subtitles (the CC button turns them on anywhere).
                    self.editor.cap_show = name == "Subtitles";
                    self.dock = d;
                    let about = dock::builtin_about(&name);
                    self.status = if about.is_empty() { format!("Workspace: {name}") } else { format!("Workspace: {name} ({about})") };
                }
                None => self.status = format!("The workspace \"{name}\" isn't there any more"),
            },
            Action::SaveWorkstation => {
                let mut f = crate::ui::textfield::TextField { focused: true, ..Default::default() };
                f.set(&dock::current_name(&self.dock).filter(|n| !dock::BUILTIN.contains(&n.as_str())).unwrap_or_default());
                self.ws_prompt = Some((f, String::new()));
                self.tpl_prompt = None;
            }
            Action::LaunchInstalled(exe) => self.guard(Then::Launch(exe)),
            Action::ConfirmDelete(what, then) => {
                self.menu.close();
                self.ask = Some(project_ops::Ask::Delete { what, then });
            }
            Action::DeleteAutosave(f) => {
                if let Some(a) = project_ops::list_autosaves().into_iter().find(|a| a.file == f) {
                    let _ = std::fs::remove_file(&a.file);
                    let _ = std::fs::remove_file(a.file.with_extension("info"));
                    self.status = format!("Deleted the autosave of {}", a.title());
                }
            }
            Action::DeleteTitlePreset(p, false) => {
                let what = format!("the custom title {}", design::file_name(&p.to_string_lossy()));
                self.ask = Some(project_ops::Ask::Delete { what, then: Box::new(Action::DeleteTitlePreset(p, true)) });
            }
            Action::DeleteTitlePreset(p, true) => {
                self.status = match std::fs::remove_file(&p) {
                    Ok(()) => format!("Deleted the preset {}", design::file_name(&p.to_string_lossy())),
                    Err(e) => format!("Couldn't delete the preset: {e}"),
                };
            }
            Action::DeleteQuietPreset(name) => {
                self.status = match quiet::delete_profile(&name) {
                    Ok(()) => format!("Deleted the preset \"{name}\""),
                    Err(e) => e,
                };
            }
            Action::DeleteAllProxies => {
                let (n, _) = proxy::usage();
                proxy::delete_all();
                for j in &self.editor.proxy_jobs {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                self.editor.video.clear_proxies();
                self.status = format!("Deleted {n} proxy file(s)");
                if let Some(d) = self.prefs_dialog.as_mut() {
                    d.note = Some(self.status.clone());
                }
            }
            Action::DeleteProxies(ids) => {
                let n = ids.iter().filter(|id| self.editor.delete_proxy(**id)).count();
                self.status = format!("Deleted {n} proxy file(s): the preview plays the original again");
            }
            Action::DeleteWorkstation(name) => {
                self.status = match dock::delete_workstation(&name) {
                    Ok(()) => format!("Deleted the workspace \"{name}\" (the layout stays as it is)"),
                    Err(e) => format!("Couldn't delete it: {e}"),
                };
            }
            Action::About => self.modal = Some(Modal::About),
            Action::CheckUpdates => {
                self.updates.opened();
                self.modal = Some(Modal::Updates);
            }
            Action::Shortcuts => {
                // The key map lives in Preferences > Keyboard.
                self.menu.close();
                let mut d = PrefsDialog::new(&self.prefs);
                d.show_keyboard();
                self.prefs_dialog = Some(d);
            }
            Action::ExportSrt => {
                let base = self.project_path.clone().unwrap_or_else(|| self.last_dir.join("Captions.tieproj")).with_extension("srt");
                self.browser = Some(FileBrowser::save_with_ext(&base, "srt"));
            }
            Action::PickSpeechModel(f) => {
                self.prefs.speech_model = f.clone();
                super::voice_fit::set_pick(&f);
                if let Some(d) = self.prefs_dialog.as_mut() {
                    d.draft.speech_model = f.clone();
                }
                let name = super::whisper_models::pick_label(&f).unwrap_or_else(|| super::voice_fit::display_name(&f));
                self.status = match self.prefs.save() {
                    Ok(_) => format!("Transcribing with {name}"),
                    Err(e) => format!("Transcribing with {name} (could not save the choice: {e})"),
                };
            }
            Action::ImportSrt => {
                self.browser = Some(FileBrowser::open_with_ext(self.last_dir.clone(), "srt"));
            }
            Action::WhisperDownload(id, lang) => {
                let ed = &mut self.editor;
                self.status = match (super::whisper_models::size(&id), &ed.whisper_dl) {
                    (_, Some(_)) => "A Whisper model is already downloading: one at a time".into(),
                    (None, _) => "That Whisper size isn't known".into(),
                    (Some(s), None) => {
                        ed.whisper_dl = Some(super::whisper_models::start_download(s));
                        ed.whisper_lang = lang;
                        format!("Downloading Whisper {} ({} MB); it is checked before it is kept. Transcribe uses it when it is done", s.name, s.bytes / 1_000_000)
                    }
                };
            }
            Action::WhisperCancel => {
                if let Some(d) = &self.editor.whisper_dl {
                    d.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.status = "Stopping the download".into();
                }
            }
            Action::PickWhisperFile(lang) => {
                self.editor.whisper_lang = lang;
                self.browser = Some(FileBrowser::open_with_ext(self.last_dir.clone(), "bin"));
            }
            Action::PickLut => {
                self.browser = Some(FileBrowser::open_with_ext(self.last_dir.clone(), "cube"));
            }
            Action::HighlightAround | Action::HighlightSelected => {
                let ed = &mut self.editor;
                let r = match &a {
                    Action::HighlightAround => ed.highlight_around(ed.program.position),
                    _ => ed.highlight_selected(),
                };
                self.status = match r {
                    Some(_) => "Highlighted: it's a yellow strip on the timeline (drag its ends to adjust) and a tile in the Media Library".into(),
                    None => "Nothing to highlight there".into(),
                };
            }
            Action::ShotAround => {
                self.status = match self.editor.add_shot_around_playhead() {
                    Some(_) => "Social added — blue strip on the ruler; Vertical / Zoom tracking writes blue keys for that Social's export".into(),
                    None => "Nothing to mark as a Social there (need at least 0.2 s)".into(),
                };
            }
            Action::ShotFitInOut => {
                let ed = &mut self.editor;
                self.status = match ed.shot_sel.filter(|_| ed.mark_in.is_some() && ed.mark_out.is_some()) {
                    Some(id) => {
                        let (a, b) = ed.in_out();
                        if ed.set_shot_span(id, a, b) {
                            "Selected Social fitted to In–Out".into()
                        } else {
                            "Social already matches In–Out (or is too short)".into()
                        }
                    }
                    None => "Select a Social and set In / Out first".into(),
                };
            }
            Action::PlaceHighlight(id, insert) => {
                let t = self.editor.program.position;
                let n = self.editor.place_highlight(id, t, insert);
                self.status = if n > 0 { format!("Highlight placed at {} ({n} clip(s))", self.editor.timecode(t)) } else { "That highlight is gone".into() };
            }
            Action::EditTitle(d) => {
                self.designer = Some(designer::Designer::new(None, *d).at_start());
                self.editor.title_menu = None;
            }
            Action::OpenTitleDesigner(target) => {
                let design = target.and_then(|i| self.editor.titles.get(i)).map(|t| {
                    let mut d = t.design.clone();
                    d.len = t.end - t.start;
                    d
                });
                let target = target.filter(|_| design.is_some());
                let follows = target.and_then(|i| self.editor.titles.get(i)).map(|t| t.design.clone());
                // The same title already open: its window comes to the front as it is.
                if self.designer.as_ref().is_some_and(|d| d.target == target && target.is_some()) {
                    self.raise_popup(POP_DESIGNER);
                } else {
                    let keep = self.designer.as_ref().is_some_and(|d| d.on_top);
                    let mut d = designer::Designer::new(target, design.unwrap_or_else(|| design::builtin_presets()[0].clone())).at_start();
                    d.on_top = keep;
                    d.follows = follows;
                    self.designer = Some(d);
                    self.raise_popup(POP_DESIGNER);
                }
                self.editor.title_menu = None;
            }
            Action::OpenCaptions => {
                self.menu.close();
                if self.cc_win.is_none() {
                    self.cc_win = Some(captions::CaptionsWindow::new());
                } else {
                    self.raise_popup(POP_CC);
                }
            }
            Action::ShowCaption(i) => {
                self.dock.show(panels::PanelId::Transcript);
                self.editor.go_to_caption(i);
                self.editor.transcript.focus(i);
            }
            Action::OpenQuiet => {
                self.menu.close();
                if self.quiet_win.is_none() {
                    self.quiet_win = Some(quiet::QuietWindow::new());
                } else {
                    self.raise_popup(POP_QUIET);
                }
            }
            Action::Command(cmd) => {
                let mut more = Vec::new();
                self.run_command(cmd, &mut more);
                for m in more {
                    self.apply(m);
                }
            }
            Action::CutFillers => {
                let ed = &mut self.editor;
                if ed.words.is_empty() && ed.captions.is_empty() && !super::captions::can_hear() {
                    self.ask_for_voice_model();
                } else {
                    self.status = ed.cut_fillers_msg();
                }
            }
            Action::Transcribe => {
                let ed = &mut self.editor;
                if let Some(j) = &ed.speech {
                    j.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    self.status = "Stopping the transcription".into();
                } else if !super::captions::can_hear() {
                    self.ask_for_voice_model();
                } else {
                    self.status = match ed.start_speech() {
                        Ok(m) | Err(m) => m,
                    };
                }
            }
            Action::KeyframeHere => {
                use crate::app::editor::TrackKind;
                let ed = &mut self.editor;
                let t = ed.program.position;
                let under = |c: &crate::app::editor::Clip| c.kind == TrackKind::Video && c.start <= t && t < c.end();
                let pick = ed.clips.iter().position(|c| under(c) && ed.selected.contains(&c.id)).or_else(|| ed.clips.iter().enumerate().filter(|(_, c)| under(c)).min_by_key(|(_, c)| c.track).map(|(i, _)| i));
                self.status = match pick {
                    Some(ci) => {
                        let c = ed.clips[ci].clone();
                        let t = ed.snap_frame(t).clamp(c.start, c.end());
                        let half = 0.5 / ed.fps.max(1.0);
                        ed.record_edit("Add keyframe");
                        let (nx, nf) = (super::compose::keyed(&c, t), super::compose::keyed_fx(&c, t));
                        super::compose::set_key(&mut ed.clips[ci], t, &nx, &nf, half);
                        "Keyframe added at the playhead: change the picture here (Crop tool on the preview, or the Inspector)".into()
                    }
                    None => "Put the playhead over a video clip to keyframe it".into(),
                };
            }
            Action::Finish => {
                self.menu.close();
                self.finish_dlg = Some([true, true]);
            }
            Action::FinishRun(areas, music) => {
                let mut parts = Vec::new();
                if areas {
                    let f = self.editor.finish_areas(None);
                    let tr = if f.transitions > 0 { format!(", {} transition(s)", f.transitions) } else { String::new() };
                    parts.push(format!("{} cut ({} shorter{tr}), {} open flag(s) dismissed", f.cuts, quiet::fmt_secs(f.secs), f.dismissed));
                }
                if music {
                    let (n, secs) = self.editor.trim_past_end();
                    parts.push(if n > 0 { format!("{n} music / ambience clip(s) ended with the picture ({} less)", quiet::fmt_secs(secs)) } else { "no music past the end".into() });
                }
                self.status = if parts.is_empty() { "Finish: nothing ticked".into() } else { format!("Finished: {}. Ctrl+Z to undo.", parts.join("; ")) };
            }
            Action::ApplyFx(fid) if fid == "a_loudness" => {
                self.status = match self.editor.start_loudness() {
                    Ok(m) | Err(m) => m,
                };
            }
            Action::ApplyFx(fid) => {
                self.status = match self.editor.apply_effect(&fid) {
                    Ok(m) | Err(m) => m,
                };
            }
            Action::FxPrefsChanged => self.fx_dirty = true,
            Action::PreviewFx(fid) => {
                let mut fx = audiofx::AudioFx::default();
                audiofx::apply(&fid, &mut fx);
                let pcm = sounds::demo_pcm();
                let frames = pcm.frames() as i64;
                let len = pcm.duration();
                let src = audio::Source { ramp: None, speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), pcm, start: 0, src_in: 0, len: frames, track: usize::MAX, fx, st: Default::default(), regions: Vec::new(), env: Vec::new(), noise: None };
                let gain = if self.editor.muted { 0.0 } else { self.editor.volume };
                let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(len + 0.3);
                self.sound_preview = Some((audio::Engine::start(vec![src], 0.0, gain, 0), end));
                self.status = format!("Listening: {} on a demo sound (headphones show the space effects best)", effects_panel::label_of(&fid));
            }
            Action::PlaySoundDb(name, db) => {
                if let Some(pcm) = sounds::pcm(&name) {
                    let len = pcm.duration();
                    let frames = pcm.frames() as i64;
                    let fx = audiofx::AudioFx { gain_db: db, ..Default::default() };
                    let src = audio::Source { ramp: None, speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), pcm, start: 0, src_in: 0, len: frames, track: usize::MAX, fx, st: Default::default(), regions: Vec::new(), env: Vec::new(), noise: None };
                    let gain = if self.editor.muted { 0.0 } else { self.editor.volume };
                    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(len + 0.3);
                    self.sound_preview = Some((audio::Engine::start(vec![src], 0.0, gain, 0), end));
                    self.status = format!("Playing {name} at {db:+.0} dB");
                }
            }
            Action::PlaySound(name) => {
                self.status = match sounds::pcm(&name) {
                    Some(pcm) => {
                        let len = pcm.duration();
                        let frames = pcm.frames() as i64;
                        let src = audio::Source { ramp: None, speed: 1.0, reverse: false, keep_pitch: false, grains: Vec::new(), pcm, start: 0, src_in: 0, len: frames, track: usize::MAX, fx: Default::default(), st: Default::default(), regions: Vec::new(), env: Vec::new(), noise: None };
                        let gain = if self.editor.muted { 0.0 } else { self.editor.volume };
                        let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(len + 0.3);
                        self.sound_preview = Some((audio::Engine::start(vec![src], 0.0, gain, 0), end));
                        format!("Playing {name} ({len:.1} s)")
                    }
                    None => format!("Could not read {name}"),
                };
            }
            Action::Sync => {
                self.status = match self.editor.start_sync() {
                    Ok(m) | Err(m) => m,
                };
            }
            Action::TransitionCuts => {
                let ed = &mut self.editor;
                let sel: Vec<&editor::Clip> = ed.clips.iter().filter(|c| ed.selected.contains(&c.id)).collect();
                let range = if sel.is_empty() { None } else { Some((sel.iter().map(|c| c.start).fold(f64::MAX, f64::min), sel.iter().map(|c| c.end()).fold(0.0, f64::max))) };
                let n = ed.transition_all_cuts(range);
                let what = if ed.smooth.kind == "*" { "random favourites".to_string() } else { effects_panel::label_of(&ed.smooth.kind) };
                self.status = if n > 0 { format!("{n} transition(s) on the cuts ({what}, {:.1} s). Ctrl+Z to undo.", ed.smooth.dur) } else { "No cuts without a transition here".into() };
            }
        }
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;

    /// Choosing a workspace sets its layout and its timeline lanes (Subtitles:
    /// only captions); a lane toggles from the View menu. With "Panels follow
    /// their work" on, showing the Transcript turns the Captions lane on and
    /// Subject / tracking opens beside the preview; off, neither happens.
    #[test]
    fn workspaces_and_panels_that_follow_their_work() {
        let mut app = Tiephoid::new(Vec::new());
        app.apply(Action::UseWorkstation("Subtitles".into()));
        assert_eq!(app.editor.lanes(), [true, false, false, false]);
        assert_eq!(dock::current_name(&app.dock).as_deref(), Some("Subtitles"));
        assert!(app.status.starts_with("Workspace: Subtitles"));
        app.apply(Action::ToggleLane(2));
        assert_eq!(app.editor.lanes(), [true, false, true, false]);
        app.apply(Action::UseWorkstation("Colour".into()));
        assert_eq!(app.editor.fx_tab, 1, "Colour opens the Effects panel on Colour");
        app.apply(Action::UseWorkstation("Editing".into()));
        assert_eq!(app.editor.lanes(), [true; 4]);
        assert_eq!(app.editor.fx_tab, 0);
        // Smart panels on (the default).
        assert!(app.prefs.smart_panels);
        app.editor.cap_timeline = false;
        app.apply(Action::TogglePanel(PanelId::Transcript)); // shown in Editing: hides it
        app.apply(Action::TogglePanel(PanelId::Transcript));
        assert!(app.dock.is_shown(PanelId::Transcript) && app.editor.cap_timeline, "the Captions lane with the Transcript");
        app.apply(Action::ShowPanel(PanelId::Tracking));
        assert_ne!(app.dock.find(PanelId::Tracking), app.dock.find(PanelId::TimelinePreview));
        // Off: panels open where they were, lanes as they are.
        app.apply(Action::UseWorkstation("Editing".into()));
        app.prefs.smart_panels = false;
        app.editor.cap_timeline = false;
        app.apply(Action::HidePanelGroup(2));
        assert!(!app.dock.is_shown(PanelId::Transcript) && !app.dock.is_shown(PanelId::Areas));
        app.apply(Action::ShowPanelGroup(2));
        assert!(app.dock.is_shown(PanelId::Transcript) && app.dock.is_shown(PanelId::Areas));
        assert!(!app.editor.cap_timeline);
        app.apply(Action::ShowPanel(PanelId::Tracking));
        assert_eq!(app.dock.find(PanelId::Tracking), app.dock.find(PanelId::TimelinePreview));
    }
}
