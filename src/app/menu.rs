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
    MarkIn,
    MarkOut,
    ClearInOut,
    ToggleLoop,
    ToggleFollow,
    ToggleMute,
    Preferences,
    /// Store new preferences (and close the window when true).
    ApplyPrefs(Box<super::prefs::Prefs>, bool),
    /// Show or hide a dock panel (View menu, double-click area banner, etc.).
    TogglePanel(PanelId),
    /// Shows a panel (and brings it to the front of its group).
    ShowPanel(PanelId),
    ShowAllPanels,
    ResetLayout,
    /// Switch to a workstation (a saved layout), built-in or yours.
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
    Shortcuts,
    /// The Quiet times window.
    OpenQuiet,
    /// The Captions window.
    OpenCaptions,
    /// Show caption i in the Transcript panel (opened if hidden).
    ShowCaption(usize),
    /// Highlights: around the playhead, In to Out, the selected clips; place one (insert = make room).
    HighlightAround,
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
}

fn item(label: &str, shortcut: impl Into<String>, action: Action) -> Entry {
    Entry::Item { label: label.into(), shortcut: shortcut.into(), action, check: None, enabled: true }
}
fn check(label: &str, shortcut: impl Into<String>, action: Action, on: bool) -> Entry {
    Entry::Item { label: label.into(), shortcut: shortcut.into(), action, check: Some(on), enabled: true }
}

pub const MENUS: [&str; 5] = ["File", "Edit", "Options", "View", "About"];

pub struct MenuCtx<'a> {
    pub dock: &'a Dock,
    pub editor: &'a Editor,
    pub scale: i32,
    pub auto_scale: bool,
    pub keys: &'a super::prefs::Keymap,
    pub recent: &'a [std::path::PathBuf],
    /// A project or unsaved work is open (File > Close Project).
    pub has_project: bool,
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
            item("Set In", k(Cmd::MarkIn), Action::MarkIn),
            item("Set Out", k(Cmd::MarkOut), Action::MarkOut),
            item("Clear In / Out", k(Cmd::ClearInOut), Action::ClearInOut),
            item("Go to In", k(Cmd::GoIn), Action::GoIn),
            item("Go to Out", k(Cmd::GoOut), Action::GoOut),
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
            let mut v = vec![Entry::Header("Panels")];
            for p in PanelId::ALL {
                v.push(check(p.title(), "", Action::TogglePanel(p), cx.dock.is_shown(p)));
            }
            v.push(Entry::Separator);
            v.push(item("Show All Panels", "", Action::ShowAllPanels));
            v.push(item("Reset Layout", "", Action::ResetLayout));
            v.push(Entry::Header("Workstations"));
            let cur = super::dock::current_name(cx.dock);
            for name in super::dock::BUILTIN.iter().map(|s| s.to_string()).chain(super::dock::user_workstations()) {
                let on = cur.as_deref() == Some(name.as_str());
                v.push(check(&name, "", Action::UseWorkstation(name.clone()), on));
            }
            v.push(item("Save Layout as Workstation...", "", Action::SaveWorkstation));
            if let Some(c) = cur.filter(|c| !super::dock::BUILTIN.contains(&c.as_str())) {
                v.push(item(&format!("Delete Workstation \"{c}\""), "", Action::ConfirmDelete(format!("the workstation \"{c}\""), Box::new(Action::DeleteWorkstation(c)))));
            }
            v
        }
        _ => {
            let mut v = vec![item("About Tiephoid", k(Cmd::About), Action::About), item("Keyboard Shortcuts...", k(Cmd::Shortcuts), Action::Shortcuts), Entry::Separator];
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
}

impl MenuState {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
    pub fn close(&mut self) {
        self.open = None;
        self.popup = None;
    }
}

/// The wordmark: TIEPHOID, a little larger than the interface text, then the
/// version small in orange.
const WORDMARK: &str = "TIEPHOID";
const WORD_X10: i32 = 13;

fn version_label() -> String {
    format!("v{}", super::VERSION)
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
            if b.hovered {
                ui.c.fill_rect(r, if k == 2 { th.danger } else { th.tab_hover });
            }
            let bg_now = if b.hovered { th.tab_hover } else { th.menu_bar };
            let col = if b.hovered && k == 2 { th.clip_ink } else { th.text_dim };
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

/// Draw the open drop-down (on top of everything). Returns the chosen action.
pub fn popup(ui: &mut Ui, st: &mut MenuState, bar: Rect, cx: &MenuCtx) -> Option<Action> {
    let menu = st.open?;
    let th = ui.th;
    let s = ui.s();
    let rects = title_rects(ui, bar);
    let anchor = rects[menu];
    let list = entries(menu, cx);

    let row_h = 22 * s;
    let sep_h = 7 * s;
    let mut w = 160 * s;
    for e in &list {
        if let Entry::Item { label, shortcut, .. } = e {
            w = w.max(font::measure(label, s) + font::measure(shortcut, s) + 70 * s);
        }
    }
    let h: i32 = list
        .iter()
        .map(|e| match e {
            Entry::Separator => sep_h,
            _ => row_h,
        })
        .sum::<i32>()
        + 8 * s;
    let x = anchor.x.min(ui.c.width() - w - 2 * s).max(0);
    let pr = Rect::new(x, bar.bottom() - 2 * s, w, h);
    st.popup = Some(pr);

    // Shadow, body and the fade outline.
    ui.popup_box(pr);

    let (mx, my) = ui.mouse();
    let mut chosen = None;
    let mut y = pr.y + 4 * s;
    for (i, e) in list.iter().enumerate() {
        match e {
            Entry::Separator => {
                ui.c.hline(pr.x + 10 * s, pr.right() - 10 * s, y + sep_h / 2, 1, th.border);
                y += sep_h;
            }
            Entry::Header(t) => {
                let r = Rect::new(pr.x + 12 * s, y, pr.w - 24 * s, row_h);
                ui.text_left(r, t, th.text_faint);
                y += row_h;
            }
            Entry::Item { label, shortcut, action, check, enabled } => {
                let r = Rect::new(pr.x + 4 * s, y, pr.w - 8 * s, row_h);
                let hovered = ui.inp.inside && r.contains(mx, my) && *enabled;
                if hovered {
                    ui.c.fill_round_rect(r, ui.radius(), th.menu_hover);
                    ui.outline(r, ui.radius(), true);
                }
                if let Some(on) = check {
                    let ir = Rect::new(r.x + 4 * s, r.y, row_h, row_h).shrink(3 * s);
                    if *on {
                        ui.icon(ir, Icon::Check, th.text);
                    }
                }
                let col = if *enabled { th.text } else { th.text_faint };
                ui.text_left(Rect::new(r.x + 26 * s, r.y, r.w - 30 * s, r.h), label, col);
                if !shortcut.is_empty() {
                    ui.text_right(Rect::new(r.x, r.y, r.w - 10 * s, r.h), shortcut, th.text_dim);
                }
                let wid = id_n("menu-item", menu * 100 + i);
                if hovered && ui.inp.released[0] && (ui.st.active == 0 || ui.st.active == wid) {
                    chosen = Some(action.clone());
                }
                if hovered && ui.inp.pressed[0] {
                    ui.st.active = wid;
                }
                y += row_h;
            }
        }
    }

    // Click outside both popup and bar closes the menu.
    if ui.inp.pressed[0] && !pr.contains(mx, my) && !bar.contains(mx, my) {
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
