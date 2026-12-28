// Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
// SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
//! Top menu bar: File, Edit, Options, View, About.

use super::dock::Dock;
use super::editor::Editor;
use super::panels::PanelId;
use crate::gfx::{font, Rect};
use crate::ui::{id_n, Icon, Ui};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Show a message in the status bar.
    Notify(String),
    NewProject,
    OpenProject,
    /// The home screen (recent projects and offices).
    ShowHome,
    /// Close the open project/office episode and return to the home screen.
    CloseProject,
    /// Open this project file (asks to save changes first).
    OpenPath(std::path::PathBuf),
    /// Take a project off the recent list.
    RemoveRecent(std::path::PathBuf),
    /// A recent project was renamed (old, new).
    RenameRecent(std::path::PathBuf, std::path::PathBuf),
    /// Make an episode in an office and open it.
    NewEpisode(Box<(super::office::Office, super::office::EpisodeInfo)>),
    /// Open the n-th recent project.
    OpenRecent(usize),
    /// The window listing every recent project.
    ShowRecent,
    /// The window listing autosaves (unsaved work from crashes).
    ShowAutosaves,
    /// Install Tiephoid on this computer (and associate .tieproj files).
    Install,
    Uninstall,
    Save,
    SaveAs,
    ImportMedia,
    /// Files chosen to go into a library (global or local).
    LibraryAdd(super::libstore::Scope),
    /// Library files brought into the project.
    UseFiles(Vec<std::path::PathBuf>),
    /// Library files dropped on the timeline at (x, y): imported and placed there.
    UseFilesAt(Vec<std::path::PathBuf>, i32, i32),
    /// Library files imported and put at the end of the timeline.
    UseFilesAtEnd(Vec<std::path::PathBuf>),
    /// Delete a library entry for good (scope, folder, id, name), asked first unless .
    LibraryDelete(super::libstore::Scope, std::path::PathBuf, String, String, bool),
    /// Find moved files: pick one missing file where it is now; the others are looked for near it.
    RelinkMedia,
    /// The selected clips (and the titles over them) saved as a template.
    SaveTemplate,
    /// The selected clip's colours matched to another clip's.
    MatchColours,
    MakeMulticam,
    ReframeVertical,
    AdjustmentLayer,
    TrackShape,
    FollowUnder,
    /// Several subjects: Drives follows the picked subject from the playhead on.
    SwitchSubject,
    /// Cut the multicam to angle k (0 = angle 1) at the playhead.
    MulticamAngle(usize),
    /// Import a file, then clip (id) plays it instead (Replace media > Choose a file).
    ReplaceFromFile(u64),
    Export,
    /// One frame of the program at the playhead as PNG or JPEG.
    ExportStill,
    Exit,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
    SetScale(i32),
    AutoScale,
    ToggleSnapping,
    /// Split the clips under the playhead (the selected ones, if any are there).
    Split,
    RippleDelete,
    /// The In-Out range on every track: removed with the gap closed / left.
    DeleteInOut,
    LiftInOut,
    GoIn,
    GoOut,
    Duplicate,
    Link,
    Unlink,
    AddMarker,
    AddChapter,
    MarkIn,
    MarkOut,
    ClearInOut,
    /// The Media Preview's In to Out onto the timeline at the playhead: true = overwrite.
    PlaceRange(bool),
    ToggleLoop,
    ToggleFollow,
    ToggleMute,
    Preferences,
    /// Store new preferences (and close the window when true).
    ApplyPrefs(Box<super::prefs::Prefs>, bool),
    /// Preferences closed without OK: back to the settings from when it opened.
    CancelPrefs,
    /// Show or hide a dock panel (View menu, double-click area banner, etc.).
    TogglePanel(PanelId),
    /// Shows a panel (and brings it to the front of its group).
    ShowPanel(PanelId),
    ShowAllPanels,
    /// Shows / hides every panel of a group (`panels::PANEL_GROUPS` index).
    ShowPanelGroup(usize),
    HidePanelGroup(usize),
    /// Shows or hides one of the timeline's optional lanes (`editor::LANES` index).
    ToggleLane(usize),
    /// Panels follow their work (see `Prefs::smart_panels`) on / off.
    ToggleSmartPanels,
    ResetLayout,
    /// Switch to a workspace (a saved layout), built-in or yours.
    UseWorkstation(String),
    /// Ask for a name and save the layout as a workstation.
    SaveWorkstation,
    DeleteWorkstation(String),
    /// Finish with these ticks: cut the areas, cut music past the end.
    FinishRun(bool, bool),
    /// Start the just installed / repaired Tiephoid and close this window (asks to save first).
    LaunchInstalled(std::path::PathBuf),
    /// Asks "Delete <what>? This can't be undone." first; the action runs on Delete.
    ConfirmDelete(String, Box<Action>),
    /// Deletes an autosave file (crash-recovery data).
    DeleteAutosave(std::path::PathBuf),
    /// Deletes a custom title preset file.
    /// A custom title's file; false: asks first.
    DeleteTitlePreset(std::path::PathBuf, bool),
    /// Deletes a Quiet times preset of the user's own.
    DeleteQuietPreset(String),
    /// Deletes every proxy file on this PC.
    DeleteAllProxies,
    /// Deletes these media files' proxies.
    DeleteProxies(Vec<u64>),
    About,
    CheckUpdates,
    Shortcuts,
    /// The Quiet times window.
    OpenQuiet,
    /// The Captions window.
    OpenCaptions,
    /// Show caption i in the Transcript panel (opened if hidden).
    ShowCaption(usize),
    /// Highlights: around the playhead, In to Out, the selected clips; place one (insert = make room).
    HighlightAround,
    /// A keyboard command, from a button (the Tools panel's actions).
    Command(super::prefs::Cmd),
    /// Keyframe the clip at the playhead (the Keyframe tool pressed again).
    KeyframeHere,
    /// Transcribe speech (or stop it when it is running).
    Transcribe,
    HighlightSelected,
    PlaceHighlight(u64, bool),
    /// Social around the playhead / selection / In–Out.
    ShotAround,
    /// Resize the selected Social to In–Out (when both marks are set).
    ShotFitInOut,
    /// Open the Title designer: for title `n` on the timeline, or a new one.
    OpenTitleDesigner(Option<usize>),
    /// Put a title preset at the playhead (Titles tab).
    /// Open a title preset in the Title designer as a new title.
    EditTitle(Box<super::design::Design>),
    /// Play a transition sound at a level (dB).
    PlaySoundDb(String, f32),
    /// Play the demo sound through an audio effect (Effects panel).
    PreviewFx(String),
    /// Save / load the captions as SubRip.
    ExportSrt,
    ImportSrt,
    /// Cut filler words (asks for a voice model first when there are no words and none is there).
    CutFillers,
    /// Transcribe with this speech model (a file in the models folder; empty: Standard;
    /// "whisper:..." a Whisper model, see whisper_models). Saved.
    PickSpeechModel(String),
    /// Download a Whisper size (its id), then use it for this language.
    WhisperDownload(String, String),
    /// Stop the Whisper download.
    WhisperCancel,
    /// Use a Whisper model file already on this PC, for this language (opens the file browser).
    PickWhisperFile(String),
    /// Choose a .cube colour table for the selected video clips.
    PickLut,
    /// Conclude every flag (cut closed ones, dismiss open ones).
    Finish,
    /// Put an effect / transition (by id) on the selected clips.
    ApplyFx(String),
    /// Favourites, transition length or quiet settings changed (save them).
    FxPrefsChanged,
    /// A transition on every cut (within the selected clips, if any).
    TransitionCuts,
    /// Line up the selected separately recorded audio with the video by sound.
    Sync,
    /// Play a transition sound once (by file name) to hear it.
    PlaySound(String),
}

pub enum Entry {
    Item { label: String, shortcut: String, action: Action, check: Option<bool>, enabled: bool },
    Separator,
    Header(&'static str),
    /// A row that opens a list beside it (hovered): its label, a note on the
    /// right (e.g. "3 of 6"), and its entries.
    Sub { label: String, note: String, entries: Vec<Entry> },
}

fn item(label: &str, shortcut: impl Into<String>, action: Action) -> Entry {
    Entry::Item { label: label.into(), shortcut: shortcut.into(), action, check: None, enabled: true }
}
fn check(label: &str, shortcut: impl Into<String>, action: Action, on: bool) -> Entry {
    Entry::Item { label: label.into(), shortcut: shortcut.into(), action, check: Some(on), enabled: true }
}

pub const MENUS: [&str; 6] = ["File", "Edit", "Options", "View", "Workspace", "About"];

pub struct MenuCtx<'a> {
    pub dock: &'a Dock,
    pub editor: &'a Editor,
    pub scale: i32,
    pub auto_scale: bool,
    pub keys: &'a super::prefs::Keymap,
    pub recent: &'a [std::path::PathBuf],
    /// A project or unsaved work is open (File > Close Project).
    pub has_project: bool,
    /// Panels follow their work (Workspace menu).
    pub smart_panels: bool,
    /// The Check for Updates row (says so when a newer version is known).
    pub updates: String,
}

fn entries(menu: usize, cx: &MenuCtx) -> Vec<Entry> {
    use super::prefs::Cmd;
    let k = |c: Cmd| cx.keys.hint(c);
    match menu {
        0 => {
            let mut v = vec![
                item("Home", "", Action::ShowHome),
                item("New Project", k(Cmd::NewProject), Action::NewProject),
                item("Open Project...", k(Cmd::OpenProject), Action::OpenProject),
            ];
            if cx.has_project {
                v.push(item("Close Project", "", Action::CloseProject));
            }
            if !cx.recent.is_empty() {
                v.push(Entry::Header("Recent Projects"));
                for (i, p) in cx.recent.iter().enumerate().take(super::project_ops::RECENT_MENU) {
                    let name = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    let folder = p.parent().and_then(|d| d.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    v.push(item(&format!("{}  {name}", i + 1), folder, Action::OpenRecent(i)));
                }
                if cx.recent.len() > super::project_ops::RECENT_MENU {
                    v.push(item("Show all recent projects...", format!("{}", cx.recent.len()), Action::ShowRecent));
                }
            }
            v.push(item("Recover Autosaves...", "", Action::ShowAutosaves));
            v.extend(vec![
            Entry::Separator,
            item("Save", k(Cmd::Save), Action::Save),
            item("Save As...", k(Cmd::SaveAs), Action::SaveAs),
            Entry::Separator,
            item("Import Media...", k(Cmd::Import), Action::ImportMedia),
            item("Export...", k(Cmd::Export), Action::Export),
            item("Export Still...", "", Action::ExportStill),
            Entry::Separator,
            item("Exit", k(Cmd::Quit), Action::Exit),
            ]);
            v
        }
        1 => vec![
            Entry::Item { label: "Undo".into(), shortcut: k(Cmd::Undo), action: Action::Undo, check: None, enabled: cx.editor.can_undo() },
            Entry::Item { label: "Redo".into(), shortcut: k(Cmd::Redo), action: Action::Redo, check: None, enabled: cx.editor.can_redo() },
            Entry::Separator,
            item("Cut", k(Cmd::Cut), Action::Cut),
            item("Copy", k(Cmd::Copy), Action::Copy),
            item("Paste", k(Cmd::Paste), Action::Paste),
            item("Delete", k(Cmd::Delete), Action::Delete),
            item("Ripple Delete", k(Cmd::RippleDelete), Action::RippleDelete),
            item("Duplicate", k(Cmd::Duplicate), Action::Duplicate),
            Entry::Separator,
            item("Split at Playhead", k(Cmd::Split), Action::Split),
            item("Link Clips", k(Cmd::Link), Action::Link),
            item("Unlink Clips", k(Cmd::Unlink), Action::Unlink),
            item("Sync Audio to Video (by sound)", "", Action::Sync),
            Entry::Separator,
            item("Add / Remove Marker", k(Cmd::AddMarker), Action::AddMarker),
            item("Add Chapter", k(Cmd::AddChapter), Action::AddChapter),
            item("Set In", k(Cmd::MarkIn), Action::MarkIn),
            item("Set Out", k(Cmd::MarkOut), Action::MarkOut),
            item("Clear In / Out", k(Cmd::ClearInOut), Action::ClearInOut),
            item("Go to In", k(Cmd::GoIn), Action::GoIn),
            item("Go to Out", k(Cmd::GoOut), Action::GoOut),
            item("Insert from Media Preview", k(Cmd::InsertRange), Action::PlaceRange(false)),
            item("Overwrite from Media Preview", k(Cmd::OverwriteRange), Action::PlaceRange(true)),
            item("Delete In to Out (close the gap)", "", Action::DeleteInOut),
            item("Lift In to Out (leave a gap)", "", Action::LiftInOut),
            Entry::Separator,
            item("Quiet Times...", "", Action::OpenQuiet),
            item("Captions...", "", Action::OpenCaptions),
            item("Title Designer...", "", Action::OpenTitleDesigner(None)),
            Entry::Separator,
            item("Highlight 1 s Around the Playhead", k(Cmd::Highlight), Action::HighlightAround),
            item("Highlight the Selected Clips", "", Action::HighlightSelected),
            item("Social Around the Playhead", "", Action::ShotAround),
            item("Fit Selected Social to In–Out", "", Action::ShotFitInOut),
            item("Transitions on Every Cut (or the selected clips)", "", Action::TransitionCuts),
            item("Save Selection as Template...", k(Cmd::SaveTemplate), Action::SaveTemplate),
            item("Make Multicam from the Selected Clips", k(Cmd::MakeMulticam), Action::MakeMulticam),
            item("Add Adjustment Layer (grades everything under it)", k(Cmd::AdjustmentLayer), Action::AdjustmentLayer),
            Entry::Item { label: format!("Finish Flags ({})", cx.editor.areas.len()), shortcut: String::new(), action: Action::Finish, check: None, enabled: !cx.editor.areas.is_empty() },
            Entry::Separator,
            item("Select All", k(Cmd::SelectAll), Action::SelectAll),
        ],
        2 => vec![
            Entry::Header("Interface Scale"),
            check("Automatic (DPI)", "", Action::AutoScale, cx.auto_scale),
            check("1x", "", Action::SetScale(1), !cx.auto_scale && cx.scale == 1),
            check("2x", "", Action::SetScale(2), !cx.auto_scale && cx.scale == 2),
            check("3x", "", Action::SetScale(3), !cx.auto_scale && cx.scale == 3),
            Entry::Separator,
            check("Snapping", k(Cmd::ToggleSnapping), Action::ToggleSnapping, cx.editor.snapping),
            check("Follow Playhead", k(Cmd::ToggleFollow), Action::ToggleFollow, cx.editor.follow),
            check("Loop Playback", k(Cmd::Loop), Action::ToggleLoop, cx.editor.program.looping),
            Entry::Separator,
            item("Preferences...", k(Cmd::Preferences), Action::Preferences),
        ],
        3 => {
            // The panels in groups by the work they do, each a list beside it.
            let mut v = vec![Entry::Header("Panels")];
            for (g, (name, ps)) in super::panels::PANEL_GROUPS.iter().enumerate() {
                let shown = ps.iter().filter(|p| cx.dock.is_shown(**p)).count();
                let mut sub: Vec<Entry> = ps.iter().map(|p| check(p.title(), "", Action::TogglePanel(*p), cx.dock.is_shown(*p))).collect();
                if ps.len() > 1 {
                    sub.push(Entry::Separator);
                    sub.push(Entry::Item { label: format!("Show every {} panel", name.to_lowercase()), shortcut: String::new(), action: Action::ShowPanelGroup(g), check: None, enabled: shown < ps.len() });
                    sub.push(Entry::Item { label: format!("Hide every {} panel", name.to_lowercase()), shortcut: String::new(), action: Action::HidePanelGroup(g), check: None, enabled: shown > 0 });
                }
                v.push(Entry::Sub { label: name.to_string(), note: format!("{shown} of {}", ps.len()), entries: sub });
            }
            v.push(item("Show All Panels", "", Action::ShowAllPanels));
            v.push(item("Reset Layout", "", Action::ResetLayout));
            v.push(Entry::Separator);
            // The timeline's optional lanes.
            let lanes = cx.editor.lanes();
            let sub: Vec<Entry> = super::editor::LANES.iter().enumerate().map(|(i, (n, _))| check(n, "", Action::ToggleLane(i), lanes[i])).collect();
            v.push(Entry::Sub { label: "Timeline lanes".into(), note: format!("{} of 4", lanes.iter().filter(|l| **l).count()), entries: sub });
            v
        }
        4 => {
            // Workspaces: the layouts made for a kind of work, then yours.
            let cur = super::dock::current_name(cx.dock);
            let mut v = vec![Entry::Header("Workspaces")];
            for name in super::dock::BUILTIN {
                v.push(check(name, "", Action::UseWorkstation(name.to_string()), cur.as_deref() == Some(name)));
            }
            let mine = super::dock::user_workstations();
            if !mine.is_empty() {
                v.push(Entry::Header("Yours"));
                for name in mine {
                    let on = cur.as_deref() == Some(name.as_str());
                    v.push(check(&name, "", Action::UseWorkstation(name.clone()), on));
                }
            }
            v.push(Entry::Separator);
            v.push(item("Save Layout as Workspace...", "", Action::SaveWorkstation));
            if let Some(c) = cur.filter(|c| !super::dock::BUILTIN.contains(&c.as_str())) {
                v.push(item(&format!("Delete Workspace \"{c}\""), "", Action::ConfirmDelete(format!("the workspace \"{c}\""), Box::new(Action::DeleteWorkstation(c)))));
            }
            v.push(Entry::Separator);
            v.push(check("Panels Follow Their Work", "", Action::ToggleSmartPanels, cx.smart_panels));
            v
        }
        _ => {
            let mut v = vec![item("About Tiephoid", k(Cmd::About), Action::About), item("Keyboard Shortcuts...", k(Cmd::Shortcuts), Action::Shortcuts), item(&cx.updates, "", Action::CheckUpdates), Entry::Separator];
            if crate::platform::install::is_installed() {
                v.push(item("Uninstall Tiephoid...", "", Action::Uninstall));
            } else {
                v.push(item("Install Tiephoid...", "", Action::Install));
            }
            v
        }
    }
}

#[derive(Default)]
pub struct MenuState {
    pub open: Option<usize>,
    /// Popup rect of the open menu (from the last frame) for hit blocking.
    pub popup: Option<Rect>,
    /// The list open beside it (the menu and the row's index in it) and where it is.
    pub sub: Option<(usize, usize)>,
    pub sub_popup: Option<Rect>,
}

impl MenuState {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
    pub fn close(&mut self) {
        self.open = None;
        self.popup = None;
        self.sub = None;
        self.sub_popup = None;
    }
}

/// The wordmark: TIEPHOID, a little larger than the interface text, then the
/// version small in orange.
const WORDMARK: &str = "TIEPHOID";
const WORD_X10: i32 = 13;

/// "v1.0" for 1.0.0, "v1.2.3" otherwise (a .0 patch is left off).
fn version_label() -> String {
    format!("v{}", super::VERSION.strip_suffix(".0").filter(|v| v.contains('.')).unwrap_or(super::VERSION))
}

/// Width of the logo + wordmark + version at the left of the bar.
fn badge_w(ui: &Ui, bar: Rect) -> i32 {
    let s = ui.s();
    let n = (bar.h - 8 * s).max(8);
    8 * s + n + 8 * s + font::measure_x10(WORDMARK, s * WORD_X10) + 6 * s + font::measure_x10(&version_label(), s * 8) + 14 * s
}

/// The menu titles: outlined pills in a row after the wordmark.
fn title_rects(ui: &Ui, bar: Rect) -> Vec<Rect> {
    let s = ui.s();
    let mut x = bar.x + badge_w(ui, bar);
    let h = (bar.h - 10 * s).max(ui.m.text_h() + 4 * s).min(bar.h);
    MENUS
        .iter()
        .map(|t| {
            let w = font::measure(t, s) + 18 * s;
            let r = Rect::new(x, bar.y + (bar.h - h) / 2, w, h);
            x += w + 6 * s;
            r
        })
        .collect()
}

/// Where the parts of the title bar are (for dragging the window by it).
#[derive(Clone, Copy, Debug, Default)]
pub struct BarLayout {
    /// Menus end here (left of this: clickable).
    pub menus_end: i32,
    /// Window buttons start here (right of this: clickable).
    pub buttons_x: i32,
    pub height: i32,
}


/// Draw the title / menu bar: logo, name and menus on the left, the project in
/// the centre, and (own title bar) minimize / maximize / close on the right.
pub fn bar(
    ui: &mut Ui, st: &mut MenuState, bar: Rect, interactive: bool, title: &str, window_buttons: bool, maximized: bool,
    cmd: &mut Option<crate::platform::WindowCmd>,
) -> BarLayout {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_rect(bar, th.menu_bar);

    // Logo, the TIEPHOID wordmark and the version on the left.
    let n = (bar.h - 8 * s).max(8) as usize;
    let logo = logo(n);
    ui.c.blit_argb(bar.x + 8 * s, bar.y + (bar.h - n as i32) / 2, n, &logo);
    let wx = bar.x + 8 * s + n as i32 + 8 * s;
    let ww = font::measure_x10(WORDMARK, s * WORD_X10);
    ui.text_left_x10(Rect::new(wx, bar.y, ww + 2 * s, bar.h), WORDMARK, th.text, WORD_X10);
    let v = version_label();
    // The version sits on the wordmark's baseline.
    let cap = |x10: i32| font::CAP_H * s * x10 / 10;
    let base = bar.y + (bar.h - cap(WORD_X10)) / 2 + cap(WORD_X10);
    font::draw_x10(ui.c, wx + ww + 6 * s, base - cap(8), &v, s * 8, th.orange);


    // Window buttons on the right.
    let bw = 46 * s;
    let mut buttons_x = bar.right();
    if window_buttons {
        buttons_x = bar.right() - 3 * bw;
        let was = ui.blocked;
        ui.blocked = false;
        for (k, what) in [(0, crate::platform::WindowCmd::Minimize), (1, crate::platform::WindowCmd::ToggleMaximize), (2, crate::platform::WindowCmd::Close)] {
            let r = Rect::new(buttons_x + k * bw, bar.y, bw, bar.h - 1);
            let b = ui.behave(crate::ui::id_n("win-btn", k as usize), r);
            ui.tip(r, ["Minimise", if maximized { "Restore" } else { "Maximise" }, "Close"][k as usize]);
            if k == 2 {
                // Close: a soft red box with a white x, always there to see.
                ui.close_face(r.shrink_xy(8 * s, 5 * s), b.hovered);
                if b.clicked {
                    *cmd = Some(what);
                }
                continue;
            }
            if b.hovered {
                ui.c.fill_rect(r, th.tab_hover);
            }
            let bg_now = if b.hovered { th.tab_hover } else { th.menu_bar };
            let col = th.text_dim;
            let (cx, cy) = (r.cx(), r.cy());
            let g = 5 * s;
            match k {
                0 => ui.c.hline(cx - g, cx + g, cy, s.max(1), col),
                1 if maximized => {
                    // restore: two overlapping squares
                    ui.c.stroke_rect(Rect::new(cx - g + 2 * s, cy - g, 2 * g - 2 * s, 2 * g - 2 * s), s.max(1), col);
                    ui.c.fill_rect(Rect::new(cx - g, cy - g + 2 * s, 2 * g - 2 * s, 2 * g - 2 * s), bg_now);
                    ui.c.stroke_rect(Rect::new(cx - g, cy - g + 2 * s, 2 * g - 2 * s, 2 * g - 2 * s), s.max(1), col);
                }
                1 => ui.c.stroke_rect(Rect::new(cx - g, cy - g, 2 * g, 2 * g), s.max(1), col),
                _ => {
                    ui.c.line(cx - g, cy - g, cx + g, cy + g, s.max(1), col);
                    ui.c.line(cx - g, cy + g, cx + g, cy - g, s.max(1), col);
                }
            }
            if b.clicked {
                *cmd = Some(what);
            }
        }
        ui.blocked = was;
    }

    let menus_end = title_rects(ui, bar).last().map_or(bar.x, |r| r.right());
    // Project name (with * while unsaved) in the centre.
    if !title.is_empty() {
        let tw = ui.measure(title);
        let tx = (bar.cx() - tw / 2).max(menus_end + 20 * s);
        if tx + tw < buttons_x - 20 * s {
            ui.text(tx, ui.m.text_y(bar), title, th.text);
        }
    }

    let rects = title_rects(ui, bar);
    let (mx, my) = ui.mouse();
    let was_blocked = ui.blocked;
    ui.blocked = false; // the bar itself is always interactive
    for (i, r) in rects.iter().enumerate() {
        let hovered = interactive && ui.inp.inside && r.contains(mx, my);
        let is_open = st.open == Some(i);
        if hovered && ui.inp.pressed[0] {
            st.open = if is_open { None } else { Some(i) };
        } else if hovered && st.open.is_some() && !is_open {
            st.open = Some(i); // slide between open menus
        }
        let is_open = st.open == Some(i);
        // Outlined pills: the fade at rest, turned round when hovered or open.
        let rad = ui.radius().min(r.h / 2);
        ui.c.fill_round_rect(*r, rad, if is_open { th.button_press } else if hovered { th.button_hover } else { th.menu_bar });
        ui.outline(*r, rad, is_open || hovered);
        ui.text_center(*r, MENUS[i], if is_open || hovered { th.text } else { th.text_dim });
    }
    ui.blocked = was_blocked;
    BarLayout { menus_end, buttons_x, height: bar.h }
}

/// A menu row's height and a separator's (unscaled).
const ROW_H: i32 = 22;
const SEP_H: i32 = 7;

/// The size a list of entries needs (w, h).
fn list_size(list: &[Entry], s: i32) -> (i32, i32) {
    let mut w = 160 * s;
    for e in list {
        match e {
            Entry::Item { label, shortcut, .. } => w = w.max(font::measure(label, s) + font::measure(shortcut, s) + 70 * s),
            Entry::Sub { label, note, .. } => w = w.max(font::measure(label, s) + font::measure(note, s) + 90 * s),
            _ => {}
        }
    }
    (w, row_rects(list, Rect::new(0, 0, w, 0), s).last().map_or(0, |r| r.bottom()) + 4 * s)
}

/// Where each entry of `list` goes in popup `pr`.
fn row_rects(list: &[Entry], pr: Rect, s: i32) -> Vec<Rect> {
    let mut y = pr.y + 4 * s;
    list.iter()
        .map(|e| {
            let h = if matches!(e, Entry::Separator) { SEP_H * s } else { ROW_H * s };
            let r = Rect::new(pr.x + 4 * s, y, pr.w - 8 * s, h);
            y += h;
            r
        })
        .collect()
}

/// Draws `list` in popup `pr` (`key` keeps its widget ids apart; `open`: the
/// row whose list is open beside it). The action clicked, the Sub row under
/// the mouse, and whether a plain item is under it.
fn draw_list(ui: &mut Ui, list: &[Entry], pr: Rect, key: usize, open: Option<usize>) -> (Option<Action>, Option<usize>, bool) {
    let th = ui.th;
    let s = ui.s();
    let (mx, my) = ui.mouse();
    let mut chosen = None;
    let mut over_sub = None;
    let mut over_item = false;
    for (i, (e, r)) in list.iter().zip(row_rects(list, pr, s)).enumerate() {
        match e {
            Entry::Separator => ui.c.hline(pr.x + 10 * s, pr.right() - 10 * s, r.cy(), 1, th.border),
            Entry::Header(t) => ui.text_left(Rect::new(pr.x + 12 * s, r.y, pr.w - 24 * s, r.h), t, th.text_faint),
            Entry::Sub { label, note, .. } => {
                let hovered = ui.inp.inside && r.contains(mx, my);
                if hovered {
                    over_sub = Some(i);
                }
                if hovered || open == Some(i) {
                    ui.c.fill_round_rect(r, ui.radius(), th.menu_hover);
                    ui.outline(r, ui.radius(), true);
                }
                ui.text_left(Rect::new(r.x + 26 * s, r.y, r.w - 30 * s, r.h), label, th.text);
                // The note, then an arrow: a list opens to the side.
                let a = 4 * s;
                let (ax, ay) = (r.right() - 10 * s, r.cy());
                ui.c.fill_triangle([(ax - a, ay - a), (ax, ay), (ax - a, ay + a)], th.text_dim);
                ui.text_right(Rect::new(r.x, r.y, r.w - 22 * s, r.h), note, th.text_faint);
            }
            Entry::Item { label, shortcut, action, check, enabled } => {
                let hovered = ui.inp.inside && r.contains(mx, my) && *enabled;
                if ui.inp.inside && r.contains(mx, my) {
                    over_item = true;
                }
                if hovered {
                    ui.c.fill_round_rect(r, ui.radius(), th.menu_hover);
                    ui.outline(r, ui.radius(), true);
                }
                if let Some(on) = check {
                    let ir = Rect::new(r.x + 4 * s, r.y, r.h, r.h).shrink(3 * s);
                    if *on {
                        ui.icon(ir, Icon::Check, th.text);
                    }
                }
                let col = if *enabled { th.text } else { th.text_faint };
                ui.text_left(Rect::new(r.x + 26 * s, r.y, r.w - 30 * s, r.h), label, col);
                if !shortcut.is_empty() {
                    ui.text_right(Rect::new(r.x, r.y, r.w - 10 * s, r.h), shortcut, th.text_dim);
                }
                let wid = id_n("menu-item", key + i);
                if hovered && ui.inp.released[0] && (ui.st.active == 0 || ui.st.active == wid) {
                    chosen = Some(action.clone());
                }
                if hovered && ui.inp.pressed[0] {
                    ui.st.active = wid;
                }
            }
        }
    }
    (chosen, over_sub, over_item)
}

/// Draw the open drop-down (on top of everything), and a list beside it when
/// a row that has one is hovered. Returns the chosen action.
pub fn popup(ui: &mut Ui, st: &mut MenuState, bar: Rect, cx: &MenuCtx) -> Option<Action> {
    let menu = st.open?;
    let s = ui.s();
    let rects = title_rects(ui, bar);
    let anchor = rects[menu];
    let list = entries(menu, cx);
    let (w, h) = list_size(&list, s);
    let x = anchor.x.min(ui.c.width() - w - 2 * s).max(0);
    let pr = Rect::new(x, bar.bottom() - 2 * s, w, h);
    st.popup = Some(pr);
    // (A list left open from another menu goes.)
    if st.sub.is_some_and(|(m, _)| m != menu) {
        st.sub = None;
    }

    // Shadow, body and the fade outline.
    ui.popup_box(pr);
    let open = st.sub.map(|(_, i)| i);
    let (mut chosen, over_sub, over_item) = draw_list(ui, &list, pr, menu * 10_000, open);
    // Hovering a row with a list opens it; another item closes it (the list
    // itself keeps it open while the mouse crosses over to it).
    if let Some(i) = over_sub {
        st.sub = Some((menu, i));
    } else if over_item {
        st.sub = None;
    }
    st.sub_popup = None;
    if let Some((_, i)) = st.sub {
        if let (Some(Entry::Sub { entries, .. }), Some(row)) = (list.get(i), row_rects(&list, pr, s).get(i).copied()) {
            let (sw, sh) = list_size(entries, s);
            // To the right of the menu; to the left when there's no room.
            let mut sx = pr.right() - 4 * s;
            if sx + sw > ui.c.width() {
                sx = (pr.x - sw + 4 * s).max(0);
            }
            let sy = (row.y - 4 * s).min(ui.c.height() - sh).max(0);
            let sr = Rect::new(sx, sy, sw, sh);
            st.sub_popup = Some(sr);
            ui.popup_box(sr);
            let (c, _, _) = draw_list(ui, entries, sr, menu * 10_000 + (i + 1) * 100, None);
            if c.is_some() {
                chosen = c;
            }
        }
    }

    // Click outside the menu, its open list and the bar closes the menu.
    let (mx, my) = ui.mouse();
    let in_sub = st.sub_popup.is_some_and(|r| r.contains(mx, my));
    if ui.inp.pressed[0] && !pr.contains(mx, my) && !bar.contains(mx, my) && !in_sub {
        st.close();
    }
    if chosen.is_some() {
        st.close();
    }
    chosen
}

/// The app icon at `n` x `n` pixels (rendered once per size).
pub fn logo(n: usize) -> std::sync::Arc<Vec<u32>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<usize, Arc<Vec<u32>>>>> = OnceLock::new();
    let mut c = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    c.entry(n).or_insert_with(|| Arc::new(crate::icon::icon_pixels(n))).clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One frame of an open menu with this input; the action chosen.
    fn frame(st: &mut MenuState, uist: &mut crate::ui::UiState, inp: &mut crate::ui::Input, cx: &MenuCtx) -> Option<Action> {
        let mut c = crate::gfx::Canvas::new(1440, 860);
        let r;
        {
            let mut ui = Ui { c: &mut c, inp, st: uist, th: &crate::ui::theme::DARK, m: crate::ui::Metrics::new(1), blocked: false };
            r = popup(&mut ui, st, Rect::new(0, 0, 1440, 30), cx);
            if inp.released[0] {
                ui.st.active = 0;
            }
        }
        inp.end_frame();
        r
    }

    /// View > Panels: a row for each group of panels with how many show; the
    /// mouse on one opens its list beside the menu, crossing over to it keeps
    /// it open, and a click there toggles that panel. Workspace lists the
    /// built-in workspaces with the one in use ticked.
    #[test]
    fn panel_groups_open_lists_beside_the_menu() {
        let dock = Dock::default();
        let editor = Editor::default();
        let keys = super::super::prefs::Keymap::default();
        let cx = MenuCtx { dock: &dock, editor: &editor, scale: 1, auto_scale: false, keys: &keys, recent: &[], has_project: false, smart_panels: true, updates: "Check for Updates...".into() };
        let list = entries(3, &cx);
        let groups: Vec<(&str, &str)> = list.iter().filter_map(|e| if let Entry::Sub { label, note, .. } = e { Some((label.as_str(), note.as_str())) } else { None }).collect();
        assert_eq!(groups.len(), super::super::panels::PANEL_GROUPS.len() + 1, "{groups:?}");
        // (The Tools panel is hidden by default: the tools are on the timeline bar.)
        assert_eq!(groups[0], ("Editing", "5 of 6"));
        assert!(groups.iter().any(|g| g.0 == "Timeline lanes"));
        // Every panel is in exactly one group.
        for p in PanelId::ALL {
            assert_eq!(super::super::panels::PANEL_GROUPS.iter().filter(|(_, ps)| ps.contains(&p)).count(), 1, "{}", p.title());
        }
        let mut st = MenuState { open: Some(3), ..Default::default() };
        let mut uist = crate::ui::UiState::default();
        let mut inp = crate::ui::Input { inside: true, mx: 1400, my: 800, ..Default::default() };
        frame(&mut st, &mut uist, &mut inp, &cx);
        let pr = st.popup.unwrap();
        let i = list.iter().position(|e| matches!(e, Entry::Sub { label, .. } if label == "Media and looks")).unwrap();
        let row = row_rects(&list, pr, 1)[i];
        (inp.mx, inp.my) = (row.cx(), row.cy());
        frame(&mut st, &mut uist, &mut inp, &cx);
        assert_eq!(st.sub, Some((3, i)));
        let sr = st.sub_popup.expect("its list beside the menu");
        assert!(sr.x >= pr.right() - 8, "to the right: {sr:?} {pr:?}");
        // Across to the list (over its first row: Media Library) and click.
        let Entry::Sub { entries: sub, .. } = &list[i] else { unreachable!() };
        let first = row_rects(sub, sr, 1)[0];
        (inp.mx, inp.my) = (first.cx(), first.cy());
        frame(&mut st, &mut uist, &mut inp, &cx);
        assert!(st.sub.is_some(), "still open over the list");
        inp.pressed[0] = true;
        inp.down[0] = true;
        assert!(frame(&mut st, &mut uist, &mut inp, &cx).is_none());
        inp.down[0] = false;
        inp.released[0] = true;
        let a = frame(&mut st, &mut uist, &mut inp, &cx);
        assert!(matches!(a, Some(Action::TogglePanel(PanelId::MediaLibrary))), "{a:?}");
        assert!(!st.is_open(), "closed after choosing");
        // The Workspace menu.
        let ws = entries(4, &cx);
        let ticked: Vec<&str> = ws.iter().filter_map(|e| if let Entry::Item { label, check: Some(true), .. } = e { Some(label.as_str()) } else { None }).collect();
        assert_eq!(ticked, vec!["Editing", "Panels Follow Their Work"]);
        for b in super::super::dock::BUILTIN {
            assert!(ws.iter().any(|e| matches!(e, Entry::Item { label, .. } if label == b)), "{b}");
        }
    }
}
