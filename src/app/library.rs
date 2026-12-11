//! Media Library panel: Videos / Audio sections, thumbnail grid or list,
//! automatic folders for files that belong together (same date/time stamp
//! or the same first words, e.g. an OBS recording and its separate mic
//! track), filter by name, multi-select (click, Ctrl, Shift, box), drag or
//! double-click onto the timeline, right-click menu, remove.
//!
//! Thumbnails come from one key frame found through the file's own index
//! (a few hundred KB read per file), never a scan of the whole file.

use super::editor::{Editor, MediaDrag, MediaItem};
use super::menu::Action;
use crate::gfx::{rgb, with_alpha, Rect};
use crate::media::video::Image;
use crate::media::StreamKind;
use crate::ui::textfield::TextField;
use crate::ui::{id, id_n, Icon, Ui};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Grouping

/// Files whose names start with the same this-many words share a folder.
pub const GROUP_WORDS: usize = 2;

/// Words of a file name (extension dropped): only spaces and underscores
/// separate words; '-' and other symbols are part of a word.
/// "2026-11-06 19-30-12_1 mic" = ["2026-11-06", "19-30-12", "1", "mic"].
pub fn words(name: &str) -> Vec<&str> {
    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    stem.split(|c: char| c.is_whitespace() || c == '_').filter(|w| !w.is_empty()).collect()
}

/// A date/time stamp anywhere in a name: digit groups joined by '-', ' ', '.'
/// or ':' (at least one of '-', '.', ':'), e.g. "2026-11-06 19-30-12",
/// "26-11-14-13-42-27", "19-30"; or compact "20261106", "20261106_193012".
/// The first group may have 2, 4, 6 or 8 digits, later ones 2 (or 6 after a
/// compact date). Returns (key, the stamp as written).
pub fn timestamp(name: &str) -> Option<(String, String)> {
    let stem = Path::new(name).file_stem().and_then(|s| s.to_str()).unwrap_or(name);
    let c: Vec<char> = stem.chars().collect();
    let digits_at = |i: usize| c[i..].iter().take_while(|ch| ch.is_ascii_digit()).count();
    let mut i = 0;
    while i < c.len() {
        // A stamp starts at a word boundary (not glued to letters like "GX010123").
        if !c[i].is_ascii_digit() || (i > 0 && c[i - 1].is_alphanumeric()) {
            i += 1;
            continue;
        }
        let mut groups: Vec<usize> = Vec::new();
        let mut lens: Vec<usize> = Vec::new();
        let mut strong_sep = false;
        let mut j = i;
        loop {
            let n = digits_at(j);
            let ok = if lens.is_empty() { matches!(n, 2 | 4 | 6 | 8) } else { n == 2 || (n == 6 && lens.last() == Some(&8)) };
            if !ok || lens.len() == 6 {
                break;
            }
            groups.push(j);
            lens.push(n);
            j += n;
            if j + 1 < c.len() && c[j + 1].is_ascii_digit() {
                let sep = c[j];
                let compact_pair = sep == '_' && n == 8 && digits_at(j + 1) == 6;
                if matches!(sep, '-' | '.' | ':' | ' ') || compact_pair {
                    strong_sep |= sep != ' ';
                    j += 1;
                    continue;
                }
            }
            break;
        }
        let end = groups.last().zip(lens.last()).map(|(s, n)| s + n).unwrap_or(i);
        let glued = c.get(end).is_some_and(|ch| ch.is_alphanumeric());
        let valid = !glued && ((lens.len() >= 2 && strong_sep) || (lens.len() == 1 && matches!(lens[0], 6 | 8)));
        if valid {
            let key = groups.iter().zip(&lens).map(|(s, n)| c[*s..s + n].iter().collect::<String>()).collect::<Vec<_>>().join("-");
            return Some((key, c[i..end].iter().collect()));
        }
        i = end.max(i + 1);
    }
    None
}

/// Grouping key: the date/time stamp if the name has one (anywhere),
/// otherwise the first GROUP_WORDS words, case-insensitive.
pub fn group_key(name: &str) -> String {
    if let Some((key, _)) = timestamp(name) {
        return format!("time:{key}");
    }
    words(name).iter().take(GROUP_WORDS).map(|w| w.to_lowercase()).collect::<Vec<_>>().join(" ")
}

/// Folder title: the stamp as written, or the first words.
pub fn group_title(name: &str) -> String {
    match timestamp(name) {
        Some((_, written)) => written,
        None => words(name).iter().take(GROUP_WORDS).copied().collect::<Vec<_>>().join(" "),
    }
}

// ---------------------------------------------------------------------------
// Kinds

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Video,
    Audio,
}

impl Kind {
    fn title(self) -> &'static str {
        match self {
            Kind::Video => "Videos",
            Kind::Audio => "Audio",
        }
    }
}

pub fn kind_of(m: &MediaItem) -> Kind {
    if m.info.video().is_some() {
        Kind::Video
    } else {
        Kind::Audio
    }
}

/// "0:17", "12:05", "1:02:03".
pub fn short_duration(secs: f64) -> String {
    let t = secs.max(0.0).round() as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// ---------------------------------------------------------------------------
// Thumbnails

/// Thumbnail height in pixels (sharp at 2x interface scale).
const POSTER_H: usize = 144;

enum Poster {
    Pending,
    Ready(Arc<Image>),
    Failed,
}

struct Queue {
    jobs: Mutex<(Vec<(u64, PathBuf, usize, f64)>, bool)>,
    cv: Condvar,
}

/// Library thumbnails: one key frame per file, decoded by two background
/// workers (newest request first).
pub struct PosterCache {
    map: HashMap<u64, Poster>,
    queue: Arc<Queue>,
    tx: Sender<(u64, Option<Image>)>,
    rx: Receiver<(u64, Option<Image>)>,
    started: bool,
}

impl Default for PosterCache {
    fn default() -> Self {
        let (tx, rx) = channel();
        PosterCache { map: HashMap::new(), queue: Arc::new(Queue { jobs: Mutex::new((Vec::new(), false)), cv: Condvar::new() }), tx, rx, started: false }
    }
}

impl Drop for PosterCache {
    fn drop(&mut self) {
        self.queue.jobs.lock().unwrap_or_else(|p| p.into_inner()).1 = true;
        self.queue.cv.notify_all();
    }
}

impl PosterCache {
    fn start(&mut self) {
        self.started = true;
        for _ in 0..2 {
            let (q, tx) = (self.queue.clone(), self.tx.clone());
            std::thread::spawn(move || loop {
                let job = {
                    let mut g = q.jobs.lock().unwrap_or_else(|p| p.into_inner());
                    loop {
                        if g.1 {
                            return;
                        }
                        if let Some(j) = g.0.pop() {
                            break j;
                        }
                        g = q.cv.wait(g).unwrap_or_else(|p| p.into_inner());
                    }
                };
                let (id, path, stream, dur) = job;
                let img = std::panic::catch_unwind(|| poster(&path, stream, dur)).ok().flatten();
                if tx.send((id, img)).is_err() {
                    return;
                }
            });
        }
    }

    fn poll(&mut self) {
        while let Ok((id, img)) = self.rx.try_recv() {
            self.map.insert(id, img.map(|i| Poster::Ready(Arc::new(i))).unwrap_or(Poster::Failed));
        }
    }

    /// The thumbnail of a video media item, requesting it if new.
    fn get(&mut self, m: &MediaItem) -> Option<Arc<Image>> {
        match self.map.get(&m.id) {
            Some(Poster::Ready(i)) => Some(i.clone()),
            Some(_) => None,
            None => {
                let v = m.info.video()?;
                if !self.started {
                    self.start();
                }
                self.map.insert(m.id, Poster::Pending);
                self.queue.jobs.lock().unwrap_or_else(|p| p.into_inner()).0.push((m.id, m.info.path.clone(), v.index, m.info.duration));
                self.queue.cv.notify_one();
                None
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.map.values().any(|p| matches!(p, Poster::Pending))
    }
}

/// A thumbnail for a file of `dur` seconds: a little way in, and further in
/// when that picture is black (recordings often start on a black screen).
fn poster(path: &Path, stream: usize, dur: f64) -> Option<Image> {
    let bright = |img: &Image| {
        let n = img.px.len().max(1) as u64;
        let sum: u64 = img.px.iter().map(|p| ((p >> 16 & 255) + (p >> 8 & 255) + (p & 255)) as u64).sum();
        sum / n > 3 * 24
    };
    let mut first = None;
    for t in [(dur * 0.1).min(10.0), dur * 0.3, dur * 0.5] {
        let Ok(vf) = crate::media::video::poster_frame(path, stream, t) else { continue };
        let img = super::video::make_thumb_h(&vf.frame, &vf.color, POSTER_H);
        if bright(&img) {
            return Some(img);
        }
        // Some recorders write black key frames and build the picture in the
        // frames after them: decode a moment further with the GPU's decoder.
        let (w, h) = (vf.frame.width, vf.frame.height);
        if let Ok(mut r) = crate::platform::hwdec::HwReader::open(path, w, h) {
            if r.seek(t).is_ok() {
                let mut last = None;
                for _ in 0..90 {
                    match r.next() {
                        Ok(Some((pts, f, _))) => {
                            let done = pts >= t + 0.5;
                            last = Some(f);
                            if done {
                                break;
                            }
                        }
                        _ => break,
                    }
                }
                if let Some(f) = last {
                    let img = super::video::make_thumb_h(&f, &vf.color, POSTER_H);
                    if bright(&img) {
                        return Some(img);
                    }
                }
            }
        }
        first.get_or_insert(img);
    }
    first
}

// ---------------------------------------------------------------------------
// State

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LibView {
    #[default]
    Grid,
    List,
}

#[derive(Default)]
pub struct LibState {
    pub view: LibView,
    pub filter: TextField,
    /// Only favourites shown.
    pub favs_only: bool,
    /// Selected media ids (in the order they were selected).
    pub selection: Vec<u64>,
    anchor: Option<u64>,
    /// Open folders (by group key).
    pub open_folders: HashSet<String>,
    /// Files whose tracks are listed (right-click > Show tracks).
    pub show_tracks: HashSet<u64>,
    /// Collapsed sections ("Videos", "Audio", or "<folder key>/Audio" ...).
    pub collapsed: HashSet<String>,
    pub scroll: i32,
    /// Tile size steps (Ctrl+wheel): 0 = normal, MIN_ZOOM..=MAX_ZOOM.
    pub zoom: i32,
    /// Box select: start in content coordinates, selection kept (Ctrl).
    boxsel: Option<((i32, i32), Vec<u64>)>,
    last_click: Option<(u64, Instant)>,
    /// Right-click menu position.
    pub menu: Option<(i32, i32)>,
    /// A highlight's right-click menu: position and highlight id.
    pub hl_menu: Option<(i32, i32, u64)>,
    /// Where the menu was drawn last frame (clicks there are the menu's).
    menu_rect: Rect,
    /// For the menus (drawn after the panels): the tiles' display order and
    /// whether a menu opened this frame.
    order: Vec<u64>,
    menu_fresh: bool,
    pub posters: PosterCache,
    /// The Library view (instead of the project's media), and which library.
    pub shelf: bool,
    pub scope: Option<super::libstore::Scope>,
    shelf_scroll: i32,
    /// An entry's notes being typed: (its id, the box).
    notes_edit: Option<(String, TextField)>,
    /// The library as read (folder, when, entries, removals): read again every few seconds.
    pub(crate) shelf_cache: Option<(std::path::PathBuf, Instant, Vec<super::libstore::Item>, Vec<super::libstore::Removed>)>,
}

// ---------------------------------------------------------------------------
// Layout

enum Entry {
    File(u64),
    Folder { key: String, title: String, ids: Vec<u64> },
    /// An imported folder (its files and sub-folders, as on disk).
    Dir { key: String, title: String, ids: Vec<u64>, children: Vec<Entry> },
}

enum Li {
    /// Collapsible section header.
    Header { key: String, label: String, open: bool, sub: bool },
    Tile(u64),
    /// A highlight (by id).
    Highlight(u64),
    /// One track of an opened multi-track file: (media, stream, label, is video).
    Stream(u64, usize, String, bool),
    Folder { key: String, title: String, ids: Vec<u64>, open: bool },
    /// The box around an open folder's files.
    Frame,
}

struct Geo {
    tile_w: i32,
    tile_h: i32,
    row_h: i32,
    gap: i32,
    list: bool,
}

impl Geo {
    fn cols(&self, w: i32) -> i32 {
        ((w + self.gap) / (self.tile_w + self.gap)).max(1)
    }
    /// Tile width filling `w` with `cols` columns.
    fn fill_w(&self, w: i32) -> i32 {
        let c = self.cols(w);
        ((w - self.gap * (c - 1)) / c).max(20)
    }
}

/// Lays out entries at (x, *y) across `w`: grid flow or list rows. An open
/// folder breaks the row and its files follow in a frame.
fn place(entries: &[Entry], kinds: &HashMap<u64, Kind>, streams: &Streams, st: &LibState, g: &Geo, x: i32, w: i32, y: &mut i32, out: &mut Vec<(Rect, Li)>) {
    let tw = if g.list { w } else { g.fill_w(w) };
    let th = if g.list { g.row_h } else { tw * 9 / 16 + g.tile_h };
    let cols = if g.list { 1 } else { g.cols(w) };
    let mut col = 0;
    let end_row = |col: &mut i32, y: &mut i32| {
        if *col > 0 {
            *y += th + g.gap;
            *col = 0;
        }
    };
    for e in entries {
        let r = Rect::new(x + col * (tw + g.gap), *y, tw, th);
        match e {
            Entry::File(id) => {
                out.push((r, Li::Tile(*id)));
                // An opened multi-track file: its tracks follow in a frame.
                if let Some(list) = streams.get(id).filter(|_| st.open_folders.contains(&file_key(*id))) {
                    col += 1;
                    end_row(&mut col, y);
                    let fi = out.len();
                    out.push((Rect::default(), Li::Frame));
                    let top = *y;
                    let inset = g.gap + 2;
                    *y += inset;
                    let iw = w - 2 * inset;
                    let stw = if g.list { iw } else { g.fill_w(iw) };
                    let sth = if g.list { g.row_h } else { stw * 9 / 16 + g.tile_h };
                    let scols = if g.list { 1 } else { g.cols(iw) };
                    for (k, (stream, label, video)) in list.iter().enumerate() {
                        let c = k as i32 % scols;
                        if k > 0 && c == 0 {
                            *y += sth + g.gap;
                        }
                        out.push((Rect::new(x + inset + c * (stw + g.gap), *y, stw, sth), Li::Stream(*id, *stream, label.clone(), *video)));
                    }
                    *y += sth + inset;
                    out[fi].0 = Rect::new(x, top, w, *y - top);
                    *y += g.gap;
                    continue;
                }
            }
            Entry::Dir { key, title, ids, children } => {
                let open = st.open_folders.contains(key);
                out.push((r, Li::Folder { key: key.clone(), title: title.clone(), ids: ids.clone(), open }));
                if open {
                    col += 1;
                    end_row(&mut col, y);
                    let fi = out.len();
                    out.push((Rect::default(), Li::Frame));
                    let top = *y;
                    let inset = g.gap + 2;
                    *y += inset;
                    place(children, kinds, streams, st, g, x + inset, w - 2 * inset, y, out);
                    *y += inset - g.gap;
                    out[fi].0 = Rect::new(x, top, w, *y - top);
                    *y += g.gap;
                    continue;
                }
            }
            Entry::Folder { key, title, ids } => {
                let open = st.open_folders.contains(key);
                out.push((r, Li::Folder { key: key.clone(), title: title.clone(), ids: ids.clone(), open }));
                if open {
                    col += 1;
                    end_row(&mut col, y);
                    // The folder's files, inset in a frame; split by kind when mixed.
                    let fi = out.len();
                    out.push((Rect::default(), Li::Frame));
                    let top = *y;
                    let inset = g.gap + 2;
                    *y += inset;
                    let mut kinds_here: Vec<Kind> = Vec::new();
                    for k in [Kind::Video, Kind::Audio] {
                        if ids.iter().any(|i| kinds.get(i) == Some(&k)) {
                            kinds_here.push(k);
                        }
                    }
                    for k in &kinds_here {
                        let mine: Vec<Entry> = ids.iter().filter(|i| kinds.get(i) == Some(k)).map(|i| Entry::File(*i)).collect();
                        if kinds_here.len() > 1 {
                            let hkey = format!("{key}/{}", k.title());
                            let open = !st.collapsed.contains(&hkey);
                            out.push((Rect::new(x + inset, *y, w - 2 * inset, g.row_h * 3 / 4), Li::Header { key: hkey, label: format!("{} ({})", k.title(), mine.len()), open, sub: true }));
                            *y += g.row_h * 3 / 4 + g.gap / 2;
                            if !open {
                                continue;
                            }
                        }
                        place(&mine, kinds, streams, st, g, x + inset, w - 2 * inset, y, out);
                    }
                    *y += inset - g.gap;
                    out[fi].0 = Rect::new(x, top, w, *y - top);
                    *y += g.gap;
                    continue;
                }
            }
        }
        col += 1;
        if col >= cols {
            col = 0;
            *y += th + g.gap;
        }
    }
    end_row(&mut col, y);
}

/// Files grouped by name stamp (a group of one is just the file).
fn name_groups(items: &[&MediaItem]) -> Vec<Entry> {
    let mut groups: BTreeMap<String, Vec<&MediaItem>> = BTreeMap::new();
    for m in items {
        groups.entry(group_key(&m.info.file_name())).or_default().push(m);
    }
    groups
        .into_iter()
        .map(|(key, ms)| if ms.len() == 1 { Entry::File(ms[0].id) } else { Entry::Folder { key, title: group_title(&ms[0].info.file_name()), ids: ms.iter().map(|m| m.id).collect() } })
        .collect()
}

/// Imported folders as a tree: sub-folders first, then the files (name groups).
fn folder_tree(items: &[&MediaItem], depth: usize, prefix: &str) -> Vec<Entry> {
    let mut dirs: BTreeMap<String, Vec<&MediaItem>> = BTreeMap::new();
    let mut files: Vec<&MediaItem> = Vec::new();
    for m in items {
        let parts: Vec<&str> = m.folder.as_deref().unwrap_or("").split('/').filter(|p| !p.is_empty()).collect();
        match parts.get(depth) {
            Some(p) => dirs.entry(p.to_string()).or_default().push(m),
            None => files.push(m),
        }
    }
    let mut out: Vec<Entry> = dirs
        .into_iter()
        .map(|(name, ms)| {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            Entry::Dir { key: format!("dir:{path}"), title: name, ids: ms.iter().map(|m| m.id).collect(), children: folder_tree(&ms, depth + 1, &path) }
        })
        .collect();
    out.extend(name_groups(&files));
    out
}

/// Tracks of multi-track files: media id -> (stream, label, is video).
type Streams = HashMap<u64, Vec<(usize, String, bool)>>;

fn file_key(id: u64) -> String {
    format!("file:{id}")
}

/// A file with more than one track (video + audio, or several audio tracks).
fn multi_track(m: &MediaItem) -> bool {
    m.info.streams.iter().filter(|s| matches!(s.kind, StreamKind::Video | StreamKind::Audio)).count() > 1
}

// ---------------------------------------------------------------------------
// Panel

/// Remove media from the library: unused files leave the project; files with
/// clips on the timeline are only hidden (the clips keep working).
pub fn remove_from_library(ed: &mut Editor, ids: &[u64]) -> usize {
    let used: HashSet<u64> = ed.clips.iter().map(|c| c.media).collect();
    let mut n = 0;
    for id in ids {
        if used.contains(id) {
            if let Some(m) = ed.media.iter_mut().find(|m| m.id == *id && m.in_library) {
                m.in_library = false;
                n += 1;
            }
        } else if let Some(i) = ed.media.iter().position(|m| m.id == *id) {
            ed.media.remove(i);
            n += 1;
        }
        if ed.selected_media == Some(*id) {
            ed.selected_media = None;
        }
    }
    ed.lib.selection.retain(|s| !ids.contains(s));
    n
}

/// Put media at the end of the timeline, one after another.
fn append(ed: &mut Editor, ids: &[u64]) -> usize {
    // Positions worked out now: files may wait in the audio track picker.
    let mut at = ed.content_end().max(ed.add_queue.iter().map(|q| q.1).fold(0.0, f64::max));
    let mut n = 0;
    for id in ids {
        let d = ed.media_item(*id).map(|m| m.info.duration).unwrap_or(0.0);
        if ed.request_add(*id, at, None) {
            at += d;
            n += 1;
        }
    }
    n
}

/// Selected ids in library display order.
fn ordered(order: &[u64], sel: &[u64]) -> Vec<u64> {
    order.iter().copied().filter(|i| sel.contains(i)).collect()
}

pub fn panel(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    ed.lib.posters.poll();
    let shown_ids: HashSet<u64> = ed.media.iter().filter(|m| m.in_library).map(|m| m.id).collect();
    ed.lib.selection.retain(|i| shown_ids.contains(i));

    // ---- top bar: Import, count, view toggle
    let rh = ui.m.row_h;
    let (bar, rest) = r.take_top(rh + 2 * pad);
    let bar = bar.shrink(pad);
    let bw = ui.measure("Import") + 30 * s;
    let br = Rect::new(bar.x, bar.y, bw, bar.h);
    if ui.button(id("lib-import"), br, "") {
        out.push(Action::ImportMedia);
    }
    ui.icon(Rect::new(br.x + 4 * s, br.y, br.h, br.h).shrink(2 * s), Icon::Plus, th.text);
    ui.text_left(Rect::new(br.x + br.h + 4 * s, br.y, br.w, br.h), "Import", th.text);
    // Grid / list toggle (the lit half is the current view).
    // One square control, split on the diagonal: thumbnails in
    // the top-left half, list in the bottom-right; the lit half is the current
    // view. Click anywhere on it to switch.
    let sz = bar.h + 4 * s;
    let tg = Rect::new(bar.right() - sz, bar.y - 2 * s, sz, sz);
    let bt = ui.behave(id("lib-view"), tg);
    ui.tip(tg, "Switch between thumbnails and the list");
    if bt.clicked {
        ed.lib.view = if ed.lib.view == LibView::Grid { LibView::List } else { LibView::Grid };
    }
    ui.c.fill_round_rect(tg, 3 * s, if bt.hovered { th.button_hover } else { th.button });
    let (x0, y0, x1, y1) = (tg.x + s, tg.y + s, tg.right() - s, tg.bottom() - s);
    let lit = with_alpha(th.accent, 150);
    if ed.lib.view == LibView::Grid {
        ui.c.fill_triangle([(x0, y0), (x1, y0), (x0, y1)], lit);
    } else {
        ui.c.fill_triangle([(x1, y0), (x1, y1), (x0, y1)], lit);
    }
    ui.c.line(x1, y0, x0, y1, s.max(1), th.border);
    ui.c.stroke_rect(tg, 1, if bt.hovered { th.accent_hover } else { th.border });
    // Grid glyph (top-left) and list glyph (bottom-right).
    let q = sz / 4;
    let gcol = if ed.lib.view == LibView::Grid { th.text } else { th.text_faint };
    let lcol = if ed.lib.view == LibView::List { th.text } else { th.text_faint };
    let cell = (q - s).max(2);
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        ui.c.fill_rect(Rect::new(tg.x + 3 * s + dx * (cell + s), tg.y + 3 * s + dy * (cell + s), cell, cell), gcol);
    }
    let lx = tg.right() - 3 * s - 2 * q;
    for i in 0..3 {
        ui.c.fill_rect(Rect::new(lx, tg.bottom() - 3 * s - 2 * q + i * (2 * q / 3) + s, 2 * q, s.max(1)), lcol);
    }
    // Project / Library: the project's media, or the libraries kept for re-use.
    let mut cx = br.right() + 8 * s;
    for (k, label, on) in [(0usize, "Project", !ed.lib.shelf), (1, "Library", ed.lib.shelf)] {
        let w = super::timeline_popups::chip_w(ui, label);
        if cx + w > tg.x - 4 * s {
            break;
        }
        let cr = Rect::new(cx, bar.y, w, bar.h);
        ui.tip(cr, if k == 0 { "This project's media" } else { "The libraries: music, sounds, pictures and titles kept for every project (Global) or this office / project (Local)" });
        if super::timeline_popups::chip(ui, id_n("lib-shelf", k), cr, label, on) {
            ed.lib.shelf = k == 1;
        }
        cx += w + 4 * s;
    }
    if ed.lib.shelf {
        shelf_view(ui, ed, rest, out);
        return;
    }
    let n_items = shown_ids.len();
    let cnt = format!("{n_items} item{}", if n_items == 1 { "" } else { "s" });
    let room = Rect::new(cx, bar.y, tg.x - cx - 8 * s, bar.h);
    if ui.measure(&cnt) <= room.w {
        ui.text_right(room, &cnt, th.text_faint);
    }

    // ---- filter + remove row
    let (frow, rest) = rest.take_top(rh + pad);
    // Favourites only: a star chip beside the filter.
    let fav_label = format!("Favourites ({})", ed.media.iter().filter(|m| m.in_library && ed.favourites.contains(&m.id)).count());
    let fw = super::timeline_popups::chip_w(ui, &fav_label);
    let room = frow.w - 2 * pad;
    let show_chip = room > fw + 120 * s;
    let fr = Rect::new(frow.x + pad, frow.y, if show_chip { room - fw - 6 * s } else { room }, rh);
    ed.lib.filter.ui(ui, fr, "Filter by name");
    if show_chip {
        let cr = Rect::new(fr.right() + 6 * s, frow.y, fw, rh);
        ui.tip(cr, "Show only the files marked as favourites (right-click a file: Mark as favourite)");
        if super::timeline_popups::chip(ui, id("lib-favs"), cr, &fav_label, ed.lib.favs_only) {
            ed.lib.favs_only = !ed.lib.favs_only;
        }
    } else {
        ed.lib.favs_only = false;
    }
    let (srow, body) = rest.take_top(rh + pad);
    let nsel = ed.lib.selection.len();
    let rm_label = if nsel > 1 { format!("Remove ({nsel})") } else { "Remove".into() };
    let rmr = Rect::new(srow.x + pad, srow.y + pad / 2, ui.measure(&rm_label) + 20 * s, rh - pad / 2);
    let mut remove_now = false;
    if nsel > 0 {
        if ui.button(id("lib-remove"), rmr, &rm_label) {
            remove_now = true;
        }
        ui.text_left(Rect::new(rmr.right() + 8 * s, rmr.y, srow.right() - rmr.right() - 8 * s, rmr.h), &format!("{nsel} selected"), th.text_faint);
    } else {
        ui.text_left(Rect::new(srow.x + pad, rmr.y, srow.w - 2 * pad, rmr.h), "Double-click or drag to the timeline", th.text_faint);
    }
    ui.c.hline(body.x, body.right(), body.y, 1, th.border);
    if n_items == 0 && ed.highlights.is_empty() {
        super::panels::empty_state_pub(ui, body, Icon::Folder, "No media imported", "Import, or drop files or folders here");
        ed.lib.menu = None;
        return;
    }

    // ---- entries: filter, group, split into sections
    let f = ed.lib.filter.text.to_lowercase();
    let mut items: Vec<&MediaItem> = ed.media.iter().filter(|m| m.in_library).filter(|m| f.is_empty() || m.info.file_name().to_lowercase().contains(&f)).filter(|m| !ed.lib.favs_only || ed.favourites.contains(&m.id)).collect();
    items.sort_by_key(|m| m.info.file_name().to_lowercase());
    let kinds: HashMap<u64, Kind> = items.iter().map(|m| (m.id, kind_of(m))).collect();
    let streams: Streams = items
        .iter()
        .filter(|m| multi_track(m) && ed.lib.show_tracks.contains(&m.id))
        .map(|m| {
            let list = m
                .info
                .streams
                .iter()
                .filter(|s| matches!(s.kind, StreamKind::Video | StreamKind::Audio))
                .scan(0usize, |na, s| {
                    let v = s.kind == StreamKind::Video;
                    let label = if v { "Video".to_string() } else { *na += 1; s.label(*na - 1) };
                    Some((s.index, label, v))
                })
                .collect();
            (m.id, list)
        })
        .collect();
    // Imported folders (as on disk) first, then loose files grouped by name.
    let (in_folders, loose): (Vec<&MediaItem>, Vec<&MediaItem>) = items.iter().partition(|m| m.folder.is_some());
    let mut sections: Vec<(Kind, Vec<Entry>, usize)> = vec![(Kind::Video, Vec::new(), 0), (Kind::Audio, Vec::new(), 0)];
    let ids_kind = |ids: &[u64]| if ids.iter().any(|i| kinds.get(i) == Some(&Kind::Video)) { Kind::Video } else { Kind::Audio };
    for e in folder_tree(&in_folders, 0, "").into_iter().chain(name_groups(&loose)) {
        let ids: Vec<u64> = match &e {
            Entry::File(id) => vec![*id],
            Entry::Folder { ids, .. } | Entry::Dir { ids, .. } => ids.clone(),
        };
        let k = ids_kind(&ids);
        let sec = sections.iter_mut().find(|(sk, _, _)| *sk == k).unwrap();
        sec.2 += ids.len();
        sec.1.push(e);
    }

    let zf = 1.0 + ed.lib.zoom.clamp(MIN_ZOOM, MAX_ZOOM) as f32 * 0.2;
    let g = Geo {
        tile_w: (120.0 * s as f32 * zf) as i32,
        tile_h: ui.m.text_h() + 10 * s,
        row_h: (ui.m.text_h() * 2 + 12 * s).max(30 * s),
        gap: 6 * s,
        list: ed.lib.view == LibView::List,
    };
    let sb_w = ui.bar_w();
    let inner = Rect::new(body.x + pad, body.y + pad, body.w - 2 * pad - sb_w - 2 * s, body.h - pad);
    if inner.w < 20 * s || inner.h < 10 * s {
        return; // too small to show anything
    }
    let mut lay: Vec<(Rect, Li)> = Vec::new();
    let mut y = 0;
    for (k, entries, n) in &sections {
        if entries.is_empty() {
            continue;
        }
        let key = k.title().to_string();
        let open = !ed.lib.collapsed.contains(&key);
        lay.push((Rect::new(0, y, inner.w, rh), Li::Header { key, label: format!("{} ({n})", k.title()), open, sub: false }));
        y += rh + g.gap / 2;
        if open {
            place(entries, &kinds, &streams, &ed.lib, &g, 0, inner.w, &mut y, &mut lay);
        }
    }
    // Highlights: a section like Videos and Audio, after them.
    let hls: Vec<u64> = ed.highlights.iter().filter(|h| f.is_empty() || h.name.to_lowercase().contains(&f)).map(|h| h.id).collect();
    if !hls.is_empty() {
        let key = "Highlights".to_string();
        let open = !ed.lib.collapsed.contains(&key);
        lay.push((Rect::new(0, y, inner.w, rh), Li::Header { key, label: format!("Highlights ({})", hls.len()), open, sub: false }));
        y += rh + g.gap / 2;
        if open {
            let tw = if g.list { inner.w } else { g.fill_w(inner.w) };
            let hh = if g.list { g.row_h } else { tw * 9 / 16 + g.tile_h };
            let cols = if g.list { 1 } else { g.cols(inner.w) };
            for (i, hid) in hls.iter().enumerate() {
                let (c, row) = (i as i32 % cols, i as i32 / cols);
                lay.push((Rect::new(c * (tw + g.gap), y + row * (hh + g.gap), tw, hh), Li::Highlight(*hid)));
            }
            y += (hls.len() as i32 + cols - 1) / cols * (hh + g.gap);
        }
    }
    let content_h = y;
    // Scroll; Ctrl+wheel makes the tiles bigger or smaller.
    if ui.hover(body) && ui.inp.wheel != 0.0 {
        if ui.inp.mods.ctrl {
            let step = if ui.inp.wheel > 0.0 { 1 } else { -1 };
            ed.lib.zoom = (ed.lib.zoom + step).clamp(MIN_ZOOM, MAX_ZOOM);
            out.push(Action::FxPrefsChanged);
        } else {
            ed.lib.scroll -= (ui.inp.wheel * 60.0 * s as f32) as i32;
        }
    }
    let _max_scroll = (content_h - inner.h).max(0);
    ed.lib.scroll = ed.lib.scroll.clamp(0, _max_scroll);
    let (ox, oy) = (inner.x, inner.y - ed.lib.scroll);
    let to_screen = |r: Rect| Rect::new(r.x + ox, r.y + oy, r.w, r.h);
    // Display order of the tiles (for Shift ranges and drag order).
    let order: Vec<u64> = lay.iter().filter_map(|(_, l)| if let Li::Tile(i) = l { Some(*i) } else { None }).collect();

    let on_timeline: HashSet<u64> = ed.clips.iter().map(|c| c.media).collect();
    let menu_open = ed.lib.menu.is_some() || ed.lib.hl_menu.is_some();
    // The open menu covers the tiles: they must not take its clicks.
    let was_blocked = ui.blocked;
    if menu_open && ed.lib.menu_rect.contains(ui.inp.mx, ui.inp.my) {
        ui.blocked = true;
    }
    let view_r = Rect::new(body.x, body.y + 1, body.w, body.h - 1);
    ui.c.push_clip(view_r);
    let mut hit_any = false;
    let mut toggles: Vec<String> = Vec::new();
    let mut header_toggles: Vec<String> = Vec::new();
    let mut pressed_tile: Option<u64> = None;
    let mut right_tile: Option<u64> = None;
    let mut right_hl: Option<u64> = None;
    let (mx, my) = ui.mouse();
    // Frames first (behind the tiles).
    for (rr, l) in &lay {
        if let Li::Frame = l {
            let fr = to_screen(*rr);
            ui.c.fill_round_rect(fr, 4 * s, with_alpha(th.panel_alt, 200));
            ui.c.stroke_rect(fr, 1, with_alpha(th.accent, 120));
        }
    }
    for (k, (rr, l)) in lay.iter().enumerate() {
        let sr = to_screen(*rr);
        if sr.bottom() < view_r.y || sr.y > view_r.bottom() {
            if let Li::Tile(_) | Li::Folder { .. } | Li::Header { .. } = l {
                // Still counts for box select below (by rect), nothing to draw.
            }
            continue;
        }
        match l {
            Li::Frame => {}
            Li::Header { key, label, open, sub } => {
                let b = ui.behave(id_n("lib-head", k), sr);
                hit_any |= b.hovered;
                if b.hovered {
                    ui.c.fill_rect(sr, th.tab_hover);
                }
                let ir = Rect::new(sr.x, sr.y, sr.h, sr.h).shrink(3 * s);
                ui.icon(ir, if *open { Icon::ChevronDown } else { Icon::ChevronRight }, th.text_dim);
                let icon = if label.starts_with("Videos") {
                    Icon::Film
                } else if label.starts_with("Highlights") {
                    Icon::Star
                } else {
                    Icon::Wave
                };
                let ir2 = Rect::new(ir.right() + 2 * s, sr.y, sr.h, sr.h).shrink(3 * s);
                ui.icon(ir2, icon, if *sub { th.text_dim } else { th.accent_hover });
                ui.text_left(Rect::new(ir2.right() + 4 * s, sr.y, sr.w - ir2.right() + sr.x, sr.h), label, if *sub { th.text_dim } else { th.text });
                if !*sub {
                    ui.c.hline(sr.x, sr.right(), sr.bottom() - 1, 1, th.border);
                }
                if b.clicked && !menu_open {
                    header_toggles.push(key.clone());
                }
            }
            Li::Tile(mid) => {
                let Some(m) = ed.media.iter().find(|m| m.id == *mid) else { continue };
                let m = m.clone();
                // Multi-track file: the open / close badge on the picture.
                let badge = if streams.contains_key(mid) { Some(stream_badge(ui, sr, g.list)) } else { None };
                let on_badge = badge.is_some_and(|bb| ui.hover(bb));
                let b = ui.behave(id_n("lib-tile", *mid as usize), sr);
                hit_any |= b.hovered;
                if on_badge && ui.inp.pressed[0] && !menu_open {
                    toggles.push(file_key(*mid));
                } else if b.hovered && ui.inp.pressed[0] && !menu_open {
                    pressed_tile = Some(*mid);
                }
                if b.hovered && ui.inp.pressed[1] {
                    right_tile = Some(*mid);
                }
                let sel = ed.lib.selection.contains(mid);
                let current = ed.selected_media == Some(*mid);
                draw_item(ui, ed, &m, sr, g.list, sel, b.hovered, on_timeline.contains(mid), current);
                // Proxy: being made (a bar along the picture's foot) or ready ("P"
                // with the heights on disk listed under it).
                if kind_of(&m) == Kind::Video {
                    let img = if g.list {
                        let ih = sr.h - 6 * s;
                        Rect::new(sr.x + 3 * s, sr.y + 3 * s, ih * 16 / 9, ih)
                    } else {
                        Rect::new(sr.x + 3 * s, sr.y + 3 * s, sr.w - 6 * s, sr.w * 9 / 16 - 6 * s)
                    };
                    if let Some(f) = ed.proxy_progress(*mid) {
                        let bar = Rect::new(img.x, img.bottom() - 4 * s, img.w, 4 * s);
                        ui.c.fill_rect(bar, with_alpha(0, 170));
                        ui.c.fill_rect(Rect::new(bar.x, bar.y, (bar.w as f32 * f) as i32, bar.h), th.accent_hover);
                        let h = ed.proxy_jobs.iter().find(|j| j.media == *mid).map(|j| j.height).unwrap_or(super::proxy::height());
                        ui.tip(img, &format!("Making a {h}p proxy: {:.0}%", f * 100.0));
                        let lbl = format!("{h}p…");
                        let tw = ui.measure(&lbl) + 6 * s;
                        let tr = Rect::new(img.right() - tw - 3 * s, img.bottom() - ui.m.row_h - 6 * s, tw, ui.m.row_h);
                        ui.c.fill_round_rect(tr, 2 * s, with_alpha(0, 180));
                        ui.text_center(tr, &lbl, th.accent_hover);
                    } else {
                        let heights = ed.video.proxy_heights_for(*mid, &m.info.path).to_vec();
                        if !heights.is_empty() || ed.video.has_proxy(*mid, &m.info.path) {
                            let bs = (img.h * 26 / 100).clamp(10 * s, 16 * s);
                            let pb = Rect::new(img.right() - bs - 3 * s, img.y + 3 * s, bs, bs);
                            ui.c.fill_round_rect(pb, 3 * s, with_alpha(rgb(60, 160, 90), 230));
                            ui.text_center(pb, "P", rgb(255, 255, 255));
                            let list = if heights.is_empty() {
                                format!("{}p", super::proxy::height())
                            } else {
                                heights.iter().map(|h| format!("{h}p")).collect::<Vec<_>>().join("\n")
                            };
                            let tip = if heights.is_empty() {
                                "Has a proxy: the preview plays a small copy (exports use the original)".into()
                            } else {
                                format!(
                                    "Proxies on disk: {}. Preview uses the size picked under the program monitor (exports use the original).",
                                    heights.iter().map(|h| format!("{h}p")).collect::<Vec<_>>().join(", ")
                                )
                            };
                            ui.tip(pb, &tip);
                            // Heights listed under the P badge.
                            let mut yy = pb.bottom() + 2 * s;
                            for line in list.lines() {
                                let tw = ui.measure(line) + 4 * s;
                                let lr = Rect::new(img.right() - tw - 3 * s, yy, tw, ui.m.text_h());
                                if lr.bottom() <= img.bottom() - 2 * s {
                                    ui.c.fill_round_rect(lr, 2 * s, with_alpha(0, 160));
                                    ui.text_center(lr, line, rgb(220, 255, 220));
                                    yy = lr.bottom() + s;
                                }
                            }
                        }
                    }
                }
                if let Some(bb) = badge {
                    let open = ed.lib.open_folders.contains(&file_key(*mid));
                    draw_badge(ui, bb, open, on_badge);
                }
            }
            Li::Highlight(hid) => {
                let Some(h) = ed.highlights.iter().find(|h| h.id == *hid).cloned() else { continue };
                let b = ui.behave(id_n("lib-hl", *hid as usize), sr);
                hit_any |= b.hovered;
                draw_highlight(ui, ed, &h, sr, g.list, b.hovered);
                ui.tip(sr, &format!("{}: click to watch it on the timeline; double-click to place a copy at the playhead; drag onto the timeline (Alt when dropping: everything after moves to make room, e.g. a preroll); right-click for more", h.name));
                if b.hovered && ui.inp.pressed[0] && !menu_open {
                    ed.highlight_drag = Some((h.id, (mx, my), false));
                    let now = Instant::now();
                    if ed.hl_click.is_some_and(|(k, at)| k == h.id && now.duration_since(at).as_millis() < 400) {
                        ed.hl_click = None;
                        ed.highlight_drag = None;
                        out.push(Action::PlaceHighlight(h.id, false));
                    } else {
                        ed.hl_click = Some((h.id, now));
                    }
                }
                if b.clicked && !menu_open && !ed.highlight_drag.is_some_and(|d| d.2) {
                    ed.listen(h.start, h.len);
                }
                if b.hovered && ui.inp.pressed[1] {
                    right_hl = Some(*hid);
                }
            }
            Li::Stream(mid, stream, label, video) => {
                let b = ui.behave(id_n("lib-stream", (*mid as usize) * 64 + *stream), sr);
                hit_any |= b.hovered;
                draw_stream(ui, ed, *mid, *stream, label, *video, sr, g.list, b.hovered);
                if b.hovered && ui.inp.pressed[0] && !menu_open {
                    let now = Instant::now();
                    let key = u64::MAX - (*mid * 64 + *stream as u64);
                    let double = matches!(ed.lib.last_click, Some((j, t)) if j == key && now.duration_since(t).as_millis() < 450);
                    ed.lib.last_click = Some((key, now));
                    if double {
                        let at = ed.content_end();
                        ed.add_stream(*mid, *stream, at, None);
                        out.push(Action::Notify(format!("Added {label} to the end of the timeline")));
                    } else {
                        ed.media_drag = Some(MediaDrag { media: vec![*mid], stream: Some(*stream), start: (mx, my), active: false });
                    }
                }
            }
            Li::Folder { key, title, ids, open } => {
                let b = ui.behave(id_n("lib-folder", k), sr);
                hit_any |= b.hovered;
                if b.clicked && !menu_open {
                    toggles.push(key.clone());
                }
                let cover = ids.iter().filter_map(|i| ed.media.iter().find(|m| m.id == *i)).find(|m| kind_of(m) == Kind::Video).cloned();
                draw_folder(ui, ed, cover.as_ref(), title, ids.len(), sr, g.list, *open, b.hovered);
            }
        }
    }

    ui.blocked = was_blocked;
    // ---- box select on empty space
    // (Not on the scroll bar's strip: that's for dragging the bar.)
    let bar_strip = Rect::new(body.right() - sb_w - 2 * s, body.y, sb_w + 2 * s, body.h);
    let in_view = ui.hover(view_r) && !bar_strip.contains(mx, my);
    if in_view && ui.inp.pressed[0] && !hit_any && !menu_open && ui.st.active == 0 {
        let base = if ui.inp.mods.ctrl { ed.lib.selection.clone() } else { Vec::new() };
        if !ui.inp.mods.ctrl {
            ed.lib.selection.clear();
        }
        ed.lib.boxsel = Some(((mx - ox, my - oy), base));
        ui.st.active = id("lib-box");
    }
    if let Some((start, base)) = ed.lib.boxsel.clone() {
        if ui.inp.down[0] {
            let (cx, cy) = (mx - ox, my - oy);
            let br = Rect::new(start.0.min(cx), start.1.min(cy), (start.0 - cx).abs(), (start.1 - cy).abs());
            let mut sel = base;
            for (rr, l) in &lay {
                if let Li::Tile(i) = l {
                    if rr.intersect(&br).w > 0 && rr.intersect(&br).h > 0 && !sel.contains(i) {
                        sel.push(*i);
                    }
                }
            }
            ed.lib.selection = sel;
            let sbr = to_screen(br);
            ui.c.fill_rect(sbr, with_alpha(th.accent, 30));
            ui.c.stroke_rect(sbr, 1, th.accent);
        } else {
            ed.lib.boxsel = None;
        }
    }

    // ---- scroll bar (drag the thumb, or click beside it); the wheel is handled above
    let track_area = Rect::new(body.x, body.y + 2 * s, body.w - 2 * s, body.h - 4 * s);
    let mut sc = ed.lib.scroll;
    ui.vscroll(id("lib-scroll"), track_area, &mut sc, content_h + (track_area.h - inner.h), 0);
    ed.lib.scroll = sc;

    // ---- clicks on tiles: select, preview, drag, double-click adds
    if let Some(mid) = pressed_tile {
        let mods = ui.inp.mods;
        let now = Instant::now();
        let double = matches!(ed.lib.last_click, Some((j, t)) if j == mid && now.duration_since(t).as_millis() < 450);
        ed.lib.last_click = Some((mid, now));
        if mods.ctrl {
            if let Some(i) = ed.lib.selection.iter().position(|x| *x == mid) {
                ed.lib.selection.remove(i);
            } else {
                ed.lib.selection.push(mid);
            }
            ed.lib.anchor = Some(mid);
        } else if mods.shift && ed.lib.anchor.is_some() {
            let a = order.iter().position(|x| Some(*x) == ed.lib.anchor);
            let b = order.iter().position(|x| *x == mid);
            if let (Some(a), Some(b)) = (a, b) {
                ed.lib.selection = order[a.min(b)..=a.max(b)].to_vec();
            }
        } else {
            if !ed.lib.selection.contains(&mid) {
                ed.lib.selection = vec![mid];
            }
            ed.lib.anchor = Some(mid);
        }
        if ed.lib.selection.contains(&mid) {
            ed.select_media(mid);
            let drag = ordered(&order, &ed.lib.selection);
            ed.media_drag = Some(MediaDrag { media: drag, stream: None, start: (mx, my), active: false });
        }
        if double {
            let ids = ordered(&order, &ed.lib.selection);
            let ids = if ids.is_empty() { vec![mid] } else { ids };
            ed.media_drag = None;
            let n = append(ed, &ids);
            if ed.pending_add.is_none() {
                out.push(Action::Notify(format!("Added {n} file(s) to the end of the timeline")));
            }
        }
    }
    // A plain click (no drag) on a selected tile in a multi-selection selects just it.
    if ui.inp.released[0] && !ui.inp.mods.ctrl && !ui.inp.mods.shift {
        if let Some(md) = &ed.media_drag {
            if !md.active && md.media.len() > 1 && view_r.contains(mx, my) {
                if let Some((mid, _)) = ed.lib.last_click {
                    ed.lib.selection = vec![mid];
                }
            }
        }
    }
    if let Some(mid) = right_tile {
        if !ed.lib.selection.contains(&mid) {
            ed.lib.selection = vec![mid];
            ed.lib.anchor = Some(mid);
            ed.select_media(mid);
        }
        ed.lib.menu = Some((mx, my));
        ed.lib.hl_menu = None;
    }
    if let Some(hid) = right_hl {
        ed.lib.hl_menu = Some((mx, my, hid));
        ed.lib.menu = None;
    }
    for k in toggles {
        if !ed.lib.open_folders.remove(&k) {
            // Opening a multi-track file: read the rest of its audio (one pass) for the waveforms.
            if let Some(id) = k.strip_prefix("file:").and_then(|v| v.parse::<u64>().ok()) {
                if let Some(m) = ed.media.iter_mut().find(|m| m.id == id) {
                    let audio: Vec<usize> = m.info.streams.iter().filter(|st| st.kind == StreamKind::Audio).map(|st| st.index).collect();
                    for a in audio {
                        if let Some(e) = m.enabled.get_mut(a) {
                            *e = true;
                        }
                    }
                }
                ed.request_audio(id);
            }
            ed.lib.open_folders.insert(k);
        }
    }
    for k in header_toggles {
        if !ed.lib.collapsed.remove(&k) {
            ed.lib.collapsed.insert(k);
        }
    }

    // The menus are drawn over everything by the app (`draw_menus`).
    ed.lib.order = order.clone();
    ed.lib.menu_fresh = right_tile.is_some() || right_hl.is_some();
    ui.c.pop_clip();

    if remove_now {
        let ids = ordered(&order, &ed.lib.selection);
        let n = remove_from_library(ed, &ids);
        out.push(Action::Notify(format!("Removed {n} file(s) from the library (files on disk are untouched)")));
    }
}

/// The image area of a tile / row: video thumbnail, or a note and waveform for audio.
/// The Library view: Global / Local, Add files..., and the entries (who added
/// them and when, their notes; Use brings one into the project).
fn shelf_view(ui: &mut Ui, ed: &mut Editor, r: Rect, out: &mut Vec<Action>) {
    use super::libstore::{self, Scope};
    let th = ui.th;
    let s = ui.s();
    let pad = ui.m.pad;
    let rh = ui.m.row_h;
    let inner = r.shrink_xy(pad, pad / 2);
    let project = ed.project_file.clone();
    let scope = ed.lib.scope.unwrap_or(if project.as_deref().and_then(super::office::office_dir_of).is_some() { Scope::Local } else { Scope::Global });
    let (mut x, mut y) = (inner.x, inner.y);
    let local_name = if project.as_deref().and_then(super::office::office_dir_of).is_some() { "Local (this office)" } else { "Local (this project)" };
    for (k, sc, label, tip) in [(0usize, Scope::Global, "Global", "Kept for every project and office (in the work folder, outside any office)"), (1, Scope::Local, local_name, "Kept with this office, or with this project when it isn't in an office")] {
        let w = super::timeline_popups::chip_w(ui, label);
        // (On the next line when the panel is narrow.)
        if x + w > inner.right() && x > inner.x {
            x = inner.x;
            y += rh + 4 * s;
        }
        let cr = Rect::new(x, y, w, rh);
        ui.tip(cr, tip);
        if super::timeline_popups::chip(ui, id_n("lib-scope", k), cr, label, scope == sc) {
            ed.lib.scope = Some(sc);
            ed.lib.shelf_cache = None;
        }
        x += w + 4 * s;
    }
    let dir = libstore::dir_of(scope, project.as_deref());
    let aw = ui.measure("Add files...") + 20 * s;
    // Beside the switch when there is room, else on its own line.
    if x + aw > inner.right() {
        y += rh + 4 * s;
    }
    let ar = Rect::new(inner.right() - aw, y, aw, rh);
    ui.tip(ar, "Add files to this library: music, sounds, pictures and titles are copied in; videos are referenced where they are");
    if dir.is_some() && ui.button(id("lib-add"), ar, "Add files...") {
        out.push(Action::LibraryAdd(scope));
    }
    let mut y = y + rh + 6 * s;
    let Some(dir) = dir else {
        ui.text_wrap(Rect::new(inner.x, y, inner.w, 3 * rh), "Save the project first: its local library is kept beside it (or in its office).", th.text_faint);
        return;
    };
    ui.text_left(Rect::new(inner.x, y, inner.w, rh), &dir.display().to_string(), th.text_faint);
    y += rh + 4 * s;
    // The entries (read again every few seconds: others may add to a shared one).
    let stale = ed.lib.shelf_cache.as_ref().is_none_or(|(d, t, _, _)| *d != dir || t.elapsed().as_secs() >= 3);
    if stale {
        let (items, removed) = libstore::list(scope, &dir);
        ed.lib.shelf_cache = Some((dir.clone(), Instant::now(), items, removed));
    }
    let (items, removed) = ed.lib.shelf_cache.as_ref().map(|c| (c.2.clone(), c.3.clone())).unwrap_or_default();
    let list = Rect::new(inner.x, y, inner.w, inner.bottom() - y);
    ui.c.fill_round_rect(list, 4 * s, th.panel_alt);
    let row_h = rh * 2 + 6 * s;
    let extra = if removed.is_empty() { 0 } else { (removed.len().min(5) as i32 + 1) * rh };
    let view = ui.vscroll(id("lib-shelf-bar"), list.shrink(3 * s), &mut ed.lib.shelf_scroll, items.len() as i32 * row_h + extra + 4 * s, row_h);
    ui.c.push_clip(view);
    if items.is_empty() {
        ui.text_center(Rect::new(view.x, view.y, view.w, 3 * rh), "Nothing here yet: Add files..., or import music (it asks)", th.text_faint);
    }
    let user = ed.user_name.clone();
    let mut action: Option<(u8, usize)> = None;
    for (i, it) in items.iter().enumerate() {
        let rr = Rect::new(view.x, view.y + i as i32 * row_h - ed.lib.shelf_scroll, view.w, row_h);
        if rr.bottom() < view.y || rr.y > view.bottom() {
            continue;
        }
        ui.c.hline(rr.x + 4 * s, rr.right() - 4 * s, rr.bottom() - 1, 1, th.border);
        let bw = 52 * s;
        let use_r = Rect::new(rr.right() - 2 * bw - 10 * s, rr.y + 4 * s, bw, rh);
        let rm_r = Rect::new(rr.right() - bw - 4 * s, rr.y + 4 * s, bw, rh);
        ui.text_left(Rect::new(rr.x + 6 * s, rr.y + 4 * s, use_r.x - rr.x - 10 * s, rh), &it.name, th.text);
        let when = super::project_ops::ago(it.at);
        let how = if it.copied { "copied in" } else { "where it is" };
        ui.text_left(Rect::new(rr.x + 6 * s, rr.y + rh + 4 * s, rr.w * 2 / 5, rh), &format!("{} - {how} - {} {when}", it.kind, if it.by.is_empty() { "added".to_string() } else { format!("{} added it", it.by) }), th.text_faint);
        ui.tip(use_r, "Bring it into this project");
        if ui.button(id_n("lib-use", i), use_r, "Use") {
            action = Some((0, i));
        }
        ui.tip(rm_r, "Take it out of the library (who and when is kept; a copied file stays on disk)");
        if ui.button(id_n("lib-rm", i), rm_r, "x") {
            action = Some((1, i));
        }
        // Notes (e.g. where it came from): click to type.
        let nr = Rect::new(rr.x + rr.w * 2 / 5 + 10 * s, rr.y + rh + 4 * s, rr.w * 3 / 5 - 16 * s, rh - 2 * s);
        let editing = ed.lib.notes_edit.as_ref().is_some_and(|(id, _)| *id == it.id);
        if editing {
            let mut done = None;
            if let Some((_, f)) = ed.lib.notes_edit.as_mut() {
                f.focused = true;
                let ev = f.ui(ui, nr, "Where it came from...");
                if ev.enter || !f.focused {
                    done = Some(f.text.clone());
                }
            }
            if let Some(t) = done {
                ed.lib.notes_edit = None;
                if t != it.notes {
                    let _ = libstore::set_notes(scope, &dir, &it.id, &t, &user);
                    ed.lib.shelf_cache = None;
                }
            }
        } else {
            let b = ui.behave(id_n("lib-note", i), nr);
            if b.hovered {
                ui.c.fill_round_rect(nr, 3 * s, th.button_hover);
            }
            let shown = if it.notes.is_empty() { "Notes: where it came from..." } else { it.notes.as_str() };
            ui.text_left(nr.shrink_xy(4 * s, 0), shown, if it.notes.is_empty() { th.text_faint } else { th.text_dim });
            ui.tip(nr, "Notes on this file, e.g. where it came from (for copyright questions later): click to type");
            if b.clicked {
                let mut f = TextField::default();
                f.set(&it.notes);
                ed.lib.notes_edit = Some((it.id.clone(), f));
            }
        }
    }
    if !removed.is_empty() {
        let mut ry = view.y + items.len() as i32 * row_h - ed.lib.shelf_scroll + 4 * s;
        ui.text_left(Rect::new(view.x + 6 * s, ry, view.w, rh), "Taken out:", th.text_faint);
        ry += rh;
        let mut back = None;
        for (k, rmv) in removed.iter().rev().take(5).enumerate() {
            let bl = "Put back";
            let bw = ui.measure(bl) + 16 * s;
            let br = Rect::new(view.right() - bw - 4 * s, ry + 1, bw, rh - 2);
            ui.text_left(Rect::new(view.x + 12 * s, ry, br.x - view.x - 16 * s, rh), &format!("{} - by {} {}", rmv.name, if rmv.by.is_empty() { "someone" } else { &rmv.by }, super::project_ops::ago(rmv.at)), th.text_faint);
            ui.tip(br, "Put it back in the library (taking out only recorded it as removed)");
            if ui.button(id_n("lib-back", k), br, bl) {
                back = Some(rmv.clone());
            }
            ry += rh;
        }
        if let Some(r) = back {
            if libstore::put_back(scope, &dir, &r.id, &user).is_ok() {
                ed.lib.shelf_cache = None;
                out.push(Action::Notify(format!("{} put back in the library", r.name)));
            }
        }
    }
    ui.c.pop_clip();
    match action {
        Some((0, i)) => out.push(Action::UseFiles(vec![items[i].path(&dir)])),
        Some((1, i))
            if libstore::remove(scope, &dir, &items[i].id, &user).is_ok() => {
                ed.lib.shelf_cache = None;
                out.push(Action::Notify(format!("{} taken out of the library (Put back, under Taken out, returns it)", items[i].name)));
            }
        _ => {}
    }
}

/// A tile's picture, with a star when it is a favourite.
fn draw_picture(ui: &mut Ui, ed: &mut Editor, m: &MediaItem, img: Rect) {
    draw_picture_only(ui, ed, m, img);
    if ed.favourites.contains(&m.id) {
        let s = ui.s();
        let sz = (14 * s).min(img.h / 2).max(6);
        let r = Rect::new(img.right() - sz - 3 * s, img.y + 3 * s, sz, sz);
        ui.c.fill_round_rect(Rect::new(r.x - 2 * s, r.y - 2 * s, r.w + 4 * s, r.h + 4 * s), 3 * s, crate::gfx::with_alpha(0, 120));
        ui.icon(r, Icon::Star, ui.th.orange);
    }
}

fn draw_picture_only(ui: &mut Ui, ed: &mut Editor, m: &MediaItem, img: Rect) {
    let th = ui.th;
    let s = ui.s();
    match kind_of(m) {
        Kind::Video => {
            ui.c.fill_rect(img, th.monitor_bg);
            match ed.lib.posters.get(m) {
                Some(p) => {
                    // Fit, keeping the aspect ratio.
                    let (iw, ih) = (img.w as i64, img.h as i64);
                    let (pw, ph) = (p.w.max(1) as i64, p.h.max(1) as i64);
                    let (dw, dh) = if pw * ih > ph * iw { (iw, iw * ph / pw) } else { (ih * pw / ph, ih) };
                    let dr = img.center_sized(dw as i32, dh as i32);
                    ui.c.blit_scaled(dr, &p.px, p.w, p.h);
                }
                None => ui.icon(img.center_sized(img.h / 2, img.h / 2), Icon::Film, th.text_faint),
            }
        }
        Kind::Audio => {
            ui.c.fill_rect(img, rgb(24, 30, 38));
            let strip_h = (img.h * 32 / 100).max(4 * s);
            let strip = Rect::new(img.x + 3 * s, img.bottom() - strip_h - 2 * s, img.w - 6 * s, strip_h);
            let icon_r = Rect::new(img.x, img.y, img.w, strip.y - img.y);
            let isz = (icon_r.h * 7 / 10).max(8 * s);
            ui.icon(icon_r.center_sized(isz, isz), Icon::Wave, rgb(200, 205, 215));
            ui.c.fill_rect(strip, with_alpha(0, 110));
            let stream = m.info.streams.iter().find(|st| st.kind == StreamKind::Audio && m.is_enabled(st.index)).map(|st| st.index);
            if let Some(pcm) = stream.and_then(|st| ed.audio.pcm(m.id, st)) {
                let n = pcm.peaks.len();
                if n > 0 && strip.w > 2 {
                    let mid = strip.cy();
                    for x in 0..strip.w {
                        let a = x as usize * n / strip.w as usize;
                        let b = ((x as usize + 1) * n / strip.w as usize).max(a + 1).min(n);
                        let v = pcm.peaks[a..b].iter().copied().max().unwrap_or(0) as i32;
                        let hh = (v * (strip.h / 2 - s) / 255).max(if v > 0 { 1 } else { 0 });
                        ui.c.fill_rect(Rect::new(strip.x + x, mid - hh, 1, hh * 2 + 1), rgb(120, 200, 240));
                    }
                }
            }
        }
    }
    if ed.is_offline(m.id) {
        offline_x(ui, img);
        let p = m.info.path.display().to_string();
        ui.tip(img, &format!("Media offline: the file is missing, so it doesn't play.
{p}
Put the file back, or use Replace media."));
    }
}

/// A large red X over the middle of a picture: its file is missing.
fn offline_x(ui: &mut Ui, img: Rect) {
    let s = ui.s();
    let col = ui.th.offline;
    ui.c.push_clip(img);
    ui.c.fill_rect(img, with_alpha(0, 120));
    let sz = (img.w.min(img.h) * 80 / 100).max(8 * s);
    let b = img.center_sized(sz, sz);
    let t = (sz / 9).max(2 * s);
    // A dark edge under the red, so it reads on a bright or a red picture.
    for (w, c) in [(t + 2 * s, with_alpha(0, 200)), (t, col)] {
        ui.c.line(b.x, b.y, b.right(), b.bottom(), w, c);
        ui.c.line(b.x, b.bottom(), b.right(), b.y, w, c);
    }
    ui.c.pop_clip();
}

/// Tile size limits for Ctrl+wheel (steps of a fifth).
const MIN_ZOOM: i32 = -2;
const MAX_ZOOM: i32 = 6;

/// A highlight's tile / row: its first picture with a gold frame, its name.
fn draw_highlight(ui: &mut Ui, ed: &mut Editor, h: &super::highlights::Highlight, r: Rect, list: bool, hovered: bool) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_round_rect(r, 4 * s, if hovered { th.tab_hover } else { th.panel_alt });
    let first = h.clips.iter().find(|c| c.kind == super::editor::TrackKind::Video).or(h.clips.first()).and_then(|c| ed.media_item(c.media)).cloned();
    let img = if list {
        let ih = r.h - 6 * s;
        Rect::new(r.x + 3 * s, r.y + 3 * s, ih * 16 / 9, ih)
    } else {
        Rect::new(r.x + 3 * s, r.y + 3 * s, r.w - 6 * s, r.w * 9 / 16 - 6 * s)
    };
    match &first {
        Some(m) => draw_picture(ui, ed, m, img),
        None => ui.c.fill_rect(img, th.panel),
    }
    ui.c.stroke_rect(img, 2 * s, rgb(250, 210, 60));
    if list {
        let dur = short_duration(h.len);
        let dw = ui.measure(&dur) + 10 * s;
        let tx = img.right() + 8 * s;
        ui.text_left(Rect::new(tx, r.y, r.right() - tx - dw, r.h), &h.name, th.text);
        ui.text_right(Rect::new(r.x, r.y, r.w - 6 * s, r.h), &dur, th.text_dim);
    } else {
        duration_badge(ui, img, h.len);
        let ny = img.bottom() + 3 * s;
        ui.c.push_clip(r);
        ui.text_left(Rect::new(r.x + 5 * s, ny, r.w - 10 * s, r.bottom() - ny), &h.name, th.text);
        ui.c.pop_clip();
    }
    ui.outline(r, 4 * s, hovered);
}

/// Duration badge in the bottom-right corner of the picture.
fn duration_badge(ui: &mut Ui, img: Rect, secs: f64) {
    let s = ui.s();
    if secs <= 0.0 {
        return;
    }
    let t = short_duration(secs);
    let w = ui.measure(&t) + 6 * s;
    let h = ui.m.text_h() + 2 * s;
    let b = Rect::new(img.right() - w - 3 * s, img.bottom() - h - 3 * s, w, h);
    ui.c.fill_round_rect(b, 2 * s, with_alpha(0, 190));
    ui.text_center(b, &t, rgb(255, 255, 255));
}

/// The tick box in the top-left corner: the file is used on the timeline.
fn tick(ui: &mut Ui, img: Rect) {
    let th = ui.th;
    let s = ui.s();
    let sz = (img.h * 28 / 100).clamp(10 * s, 16 * s);
    let b = Rect::new(img.x + 3 * s, img.y + 3 * s, sz, sz);
    ui.c.fill_round_rect(b, 3 * s, th.accent);
    ui.icon(b, Icon::Check, th.on_accent);
}

fn draw_item(ui: &mut Ui, ed: &mut Editor, m: &MediaItem, r: Rect, list: bool, sel: bool, hovered: bool, used: bool, current: bool) {
    let th = ui.th;
    let s = ui.s();
    let fill = if sel { with_alpha(th.accent, 70) } else { th.panel_alt };
    ui.c.fill_round_rect(r, 4 * s, fill);
    // A whole multi-track file (opens to show its tracks).
    let name = m.info.file_name();
    if list {
        let ih = r.h - 6 * s;
        let img = Rect::new(r.x + 3 * s, r.y + 3 * s, ih * 16 / 9, ih);
        draw_picture(ui, ed, m, img);
        if used {
            tick(ui, img);
        }
        let dur = short_duration(m.info.duration);
        let dw = ui.measure(&dur) + 10 * s;
        let tx = img.right() + 8 * s;
        let tw = r.right() - tx - dw;
        let line = ui.m.text_h() + 2 * s;
        let top = r.cy() - line;
        let nm = if current { format!("> {name}") } else { name.clone() };
        ui.text_left(Rect::new(tx, top, tw, line), &nm, th.text);
        ui.text_left(Rect::new(tx, top + line, tw, line), &m.info.summary(), th.text_faint);
        ui.text_right(Rect::new(r.x, r.y, r.w - 6 * s, r.h), &dur, th.text_dim);
    } else {
        let img_h = r.w * 9 / 16 - 6 * s;
        let img = Rect::new(r.x + 3 * s, r.y + 3 * s, r.w - 6 * s, img_h);
        draw_picture(ui, ed, m, img);
        duration_badge(ui, img, m.info.duration);
        if used {
            tick(ui, img);
        }
        let ny = img.bottom() + 3 * s;
        let nr = Rect::new(r.x + 5 * s, ny, r.w - 10 * s - if current { 8 * s } else { 0 }, r.bottom() - ny);
        ui.text_left(nr, &name, th.text);
        if current {
            ui.c.circle((r.right() - 8 * s) as f32, nr.cy() as f32, 3.0 * s as f32, 0.0, th.accent_hover);
        }
    }
    // The border fade; turned round when hovered or selected.
    ui.outline(r, 4 * s, sel || hovered);
}

/// Where the open / close badge of a multi-track file sits on its tile.
fn stream_badge(ui: &Ui, r: Rect, list: bool) -> Rect {
    let s = ui.s();
    if list {
        let ih = r.h - 6 * s;
        let iw = ih * 16 / 9;
        let br = (ih * 30 / 100).clamp(6 * s, 10 * s);
        Rect::new(r.x + 3 * s + iw - 2 * br - 2 * s, r.y + 3 * s + ih / 2 - br, 2 * br, 2 * br)
    } else {
        let img_h = r.w * 9 / 16 - 6 * s;
        let br = (img_h * 22 / 100).clamp(6 * s, 12 * s);
        Rect::new(r.right() - 3 * s - 2 * br - 4 * s, r.y + 3 * s + img_h / 2 - br, 2 * br, 2 * br)
    }
}

fn draw_badge(ui: &mut Ui, bb: Rect, open: bool, hovered: bool) {
    let th = ui.th;
    let (cx, cy, br) = (bb.cx(), bb.cy(), bb.w / 2);
    ui.c.circle(cx as f32, cy as f32, br as f32, 0.0, with_alpha(0, 210));
    ui.c.circle(cx as f32, cy as f32, br as f32, 1.0, if hovered { rgb(255, 255, 255) } else { th.accent_hover });
    ui.icon(bb, if open { Icon::ChevronDown } else { Icon::ChevronRight }, th.accent_hover);
}

/// One track of an opened multi-track file.
fn draw_stream(ui: &mut Ui, ed: &mut Editor, mid: u64, stream: usize, label: &str, video: bool, r: Rect, list: bool, hovered: bool) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_round_rect(r, 4 * s, th.panel_alt);
    let img = if list {
        let ih = r.h - 6 * s;
        Rect::new(r.x + 3 * s, r.y + 3 * s, ih * 16 / 9, ih)
    } else {
        Rect::new(r.x + 3 * s, r.y + 3 * s, r.w - 6 * s, r.w * 9 / 16 - 6 * s)
    };
    if video {
        if let Some(m) = ed.media.iter().find(|m| m.id == mid).cloned() {
            draw_picture(ui, ed, &m, img);
        }
    } else {
        ui.c.fill_rect(img, rgb(24, 30, 38));
        let strip_h = (img.h * 40 / 100).max(4 * s);
        let strip = Rect::new(img.x + 3 * s, img.bottom() - strip_h - 2 * s, img.w - 6 * s, strip_h);
        let isz = ((strip.y - img.y) * 7 / 10).max(6 * s);
        ui.icon(Rect::new(img.x, img.y, img.w, strip.y - img.y).center_sized(isz, isz), Icon::Wave, rgb(200, 205, 215));
        if let Some(pcm) = ed.audio.pcm(mid, stream) {
            let n = pcm.peaks.len();
            if n > 0 && strip.w > 2 {
                let mid_y = strip.cy();
                for x in 0..strip.w {
                    let a = x as usize * n / strip.w as usize;
                    let b = ((x as usize + 1) * n / strip.w as usize).max(a + 1).min(n);
                    let v = pcm.peaks[a..b].iter().copied().max().unwrap_or(0) as i32;
                    let hh = (v * (strip.h / 2 - s) / 255).max((v > 0) as i32);
                    ui.c.fill_rect(Rect::new(strip.x + x, mid_y - hh, 1, hh * 2 + 1), rgb(120, 200, 240));
                }
            }
        }
    }
    let tr = if list { Rect::new(img.right() + 8 * s, r.y, r.right() - img.right() - 12 * s, r.h) } else { Rect::new(r.x + 5 * s, img.bottom() + 3 * s, r.w - 10 * s, r.bottom() - img.bottom() - 3 * s) };
    ui.text_left(tr, label, th.text);
    ui.outline(r, 4 * s, hovered);
}

fn draw_folder(ui: &mut Ui, ed: &mut Editor, cover: Option<&MediaItem>, title: &str, n: usize, r: Rect, list: bool, open: bool, hovered: bool) {
    let th = ui.th;
    let s = ui.s();
    ui.c.fill_round_rect(r, 4 * s, th.panel_alt);
    let img = if list {
        let ih = r.h - 6 * s;
        Rect::new(r.x + 3 * s + 3 * s, r.y + 3 * s + 2 * s, ih * 16 / 9 - 3 * s, ih - 2 * s)
    } else {
        Rect::new(r.x + 3 * s, r.y + 3 * s + 3 * s, r.w - 6 * s - 4 * s, r.w * 9 / 16 - 6 * s - 3 * s)
    };
    // A second sheet behind: reads as a stack of files.
    let behind = Rect::new(img.x + 3 * s, img.y - 3 * s, img.w, img.h);
    ui.c.stroke_rect(behind, 1, with_alpha(th.accent, 150));
    ui.c.fill_rect(behind.shrink(1), th.panel_alt);
    match cover {
        Some(c) => draw_picture(ui, ed, c, img),
        None => {
            ui.c.fill_rect(img, rgb(24, 30, 38));
            ui.icon(img.center_sized(img.h / 2, img.h / 2), Icon::Wave, rgb(200, 205, 215));
        }
    }
    ui.c.stroke_rect(img, 1, th.accent);
    // Open / close badge on the right of the picture.
    let br = (img.h * 22 / 100).clamp(6 * s, 12 * s);
    let (cx, cy) = (img.right() - br - 3 * s, img.cy());
    ui.c.circle(cx as f32, cy as f32, br as f32, 0.0, with_alpha(0, 200));
    ui.c.circle(cx as f32, cy as f32, br as f32, 1.0, th.accent_hover);
    let bb = Rect::new(cx - br, cy - br, 2 * br, 2 * br);
    ui.icon(bb, if open { Icon::ChevronDown } else { Icon::ChevronRight }, th.accent_hover);
    let label = format!("{title}  ({n})");
    if list {
        let tx = img.right() + 8 * s;
        let fi = Rect::new(tx, r.y, ui.m.text_h() + 4 * s, r.h);
        ui.icon(fi.center_sized(fi.w, fi.w), Icon::Folder, th.accent_hover);
        ui.text_left(Rect::new(fi.right() + 4 * s, r.y, r.right() - fi.right() - 8 * s, r.h), &label, th.text);
    } else {
        let ny = img.bottom() + 3 * s;
        let fh = ui.m.text_h();
        ui.icon(Rect::new(r.x + 4 * s, ny + (r.bottom() - ny - fh) / 2, fh, fh), Icon::Folder, th.accent_hover);
        ui.text_left(Rect::new(r.x + 8 * s + fh, ny, r.w - 12 * s - fh, r.bottom() - ny), &label, th.text);
    }
    ui.outline(r, 4 * s, hovered || open);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: &str, b: &str) {
        assert_eq!(group_key(a), group_key(b), "{a} / {b}");
    }
    fn differ(a: &str, b: &str) {
        assert_ne!(group_key(a), group_key(b), "{a} / {b}");
    }

    #[test]
    fn timestamp_groups() {
        same("2026-11-06-19-30-12.mkv", "2026-11-06-19-30-12_1 mic.wav");
        same("2026-11-06 19-30-12.mkv", "2026-11-06-19-30-12_1 mic.wav");
        same("Game 2026-11-06 19-30-12.mkv", "Mic 2026-11-06 19-30-12.wav");
        same("clip_2026-11-06-19-30-12_cam.mp4", "2026-11-06-19-30-12.mkv");
        same("26-11-14-13-42-27.mkv", "26-11-14-13-42-27_export.mp4");
        same("20261106_193012.mp4", "20261106_193012_mic.wav");
        differ("2026-11-06-19-30-12.mkv", "2026-11-06-19-45-00.mkv");
        differ("26-11-14-13-42-27.mkv", "26-11-14-14-03-13.mkv");
        same("clip 01 02 a.mp4", "clip 01 b.mp4");
    }

    #[test]
    fn name_groups() {
        assert_eq!(group_key("a123a 23da extra.mp4"), "a123a 23da");
        assert_eq!(group_key("Clip_001_take2.MOV"), "clip 001");
        assert_eq!(group_key("GX010123.mp4"), "gx010123");
    }

    /// Removing: unused files leave the project, used ones are only hidden
    /// (their clips keep working); re-importing shows them again; the hidden
    /// flag survives saving.
    #[test]
    fn remove_hides_used_media() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let a = add(&mut ed, 1, 5.0);
        let b = add(&mut ed, 1, 5.0);
        ed.insert_media(a, 0.0, None);
        ed.lib.selection = vec![a, b];
        assert_eq!(remove_from_library(&mut ed, &[a, b]), 2);
        assert!(ed.media_item(b).is_none(), "unused: gone");
        let ma = ed.media_item(a).expect("used: kept");
        assert!(!ma.in_library);
        assert!(ed.lib.selection.is_empty());
        let text = ed.project_text(None, true);
        assert!(text.contains("hidden=1"));
        let mut back = Editor::default();
        back.load_project_text(&text, None).unwrap();
        assert!(!back.media_item(a).unwrap().in_library);
        // Importing the same file again brings it back.
        let info = ed.media_item(a).unwrap().info.clone();
        let en = ed.media_item(a).unwrap().enabled.clone();
        assert_eq!(ed.add_media(info, en), a);
        assert!(ed.media_item(a).unwrap().in_library);
    }

    #[test]
    fn append_goes_to_the_end() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let a = add(&mut ed, 1, 5.0);
        let b = add(&mut ed, 1, 3.0);
        assert_eq!(append(&mut ed, &[a, b]), 2);
        assert!((ed.content_end() - 8.0).abs() < 1e-9);
    }

    #[test]
    fn imported_folders_keep_their_structure() {
        use crate::app::editor::tests_support::add;
        let mut ed = Editor::default();
        let a = add(&mut ed, 1, 5.0);
        let b = add(&mut ed, 1, 5.0);
        let c = add(&mut ed, 1, 5.0);
        for (id, f) in [(a, "Day"), (b, "Day/Cam B"), (c, "Day/Cam B")] {
            ed.media.iter_mut().find(|m| m.id == id).unwrap().folder = Some(f.into());
        }
        let items: Vec<&MediaItem> = ed.media.iter().collect();
        let tree = folder_tree(&items, 0, "");
        assert_eq!(tree.len(), 1, "one root folder");
        let Entry::Dir { title, ids, children, .. } = &tree[0] else { panic!("a folder") };
        assert_eq!(title, "Day");
        assert_eq!(ids.len(), 3);
        // Sub-folder first, then the file directly in Day.
        assert!(matches!(&children[0], Entry::Dir { title, ids, .. } if title == "Cam B" && ids.len() == 2));
        assert!(matches!(&children[1], Entry::File(id) if *id == a));
    }

    /// The scroll bar's thumb can be dragged (box select used to take the click).
    #[test]
    fn scroll_bar_drags() {
        use crate::app::editor::tests_support::add;
        use crate::gfx::Canvas;
        use crate::ui::{theme::DARK, Input, Metrics, UiState};
        let mut ed = Editor::default();
        for i in 0..60 {
            let id = add(&mut ed, 1, 5.0);
            // Distinct names, so they aren't grouped into one folder.
            let words = ["apple", "brick", "cloud", "delta", "ember", "frost", "grove", "harbor", "island", "jungle"];
            let name = format!("{} {} {i}.mkv", words[i % 10], words[i / 10]);
            ed.media.iter_mut().find(|m| m.id == id).unwrap().info.path = std::path::PathBuf::from(name);
        }
        let r = Rect::new(0, 0, 300, 300);
        let (mut c, mut inp, mut st) = (Canvas::new(r.w, r.h), Input::default(), UiState::default());
        let mut frame = |ed: &mut Editor, inp: &mut Input, st: &mut UiState| {
            let mut out = Vec::new();
            let mut ui = Ui { c: &mut c, inp, st, th: &DARK, m: Metrics::new(1), blocked: false };
            panel(&mut ui, ed, r, &mut out);
            if inp.released[0] {
                st.active = 0;
            }
            inp.end_frame();
        };
        frame(&mut ed, &mut inp, &mut st);
        // The thumb sits at the top of the bar on the right edge.
        let bar_x = r.right() - 2 - crate::ui::Ui::bar_w_at(1) / 2;
        // Low on the bar: beside the thumb (jumps there), then drag on.
        let y0 = r.h - 40;
        inp.mx = bar_x;
        inp.my = y0;
        inp.inside = true;
        inp.pressed[0] = true;
        inp.down[0] = true;
        frame(&mut ed, &mut inp, &mut st);
        let jumped = ed.lib.scroll;
        inp.my = y0 + 20;
        frame(&mut ed, &mut inp, &mut st);
        assert!(jumped > 0 && ed.lib.scroll > jumped, "dragging the bar scrolls the library");
        assert!(ed.lib.boxsel.is_none(), "and doesn't start a box selection");
    }

    /// Highlights sit in the list after Videos / Audio; right-clicking one
    /// opens its menu (it used to close in the same frame) and the menu works.
    #[test]
    fn highlight_right_click_opens_its_menu() {
        use crate::app::editor::tests_support::add;
        use crate::gfx::Canvas;
        use crate::ui::{theme::DARK, Input, Metrics, UiState};
        let mut ed = Editor::default();
        let m = add(&mut ed, 1, 6.0);
        ed.insert_media(m, 0.0, None);
        let hid = ed.add_highlight(1.0, 3.0).unwrap();
        let r = Rect::new(0, 0, 300, 500);
        let (mut c, mut inp, mut st) = (Canvas::new(r.w, r.h), Input::default(), UiState::default());
        let mut lay_hl = None;
        let mut frame = |ed: &mut Editor, inp: &mut Input, st: &mut UiState| {
            let mut out = Vec::new();
            let mut ui = Ui { c: &mut c, inp, st, th: &DARK, m: Metrics::new(1), blocked: false };
            panel(&mut ui, ed, r, &mut out);
            // The app draws the menus over everything, after the panels.
            draw_menus(&mut ui, ed, &mut out);
            inp.end_frame();
            out
        };
        frame(&mut ed, &mut inp, &mut st);
        // Find the highlight tile: scan the panel with the mouse for its tooltip-free hover.
        for y in (0..r.h).step_by(4) {
            inp.mx = 60;
            inp.my = y;
            inp.inside = true;
            inp.pressed[1] = true;
            frame(&mut ed, &mut inp, &mut st);
            if ed.lib.hl_menu.is_some() {
                lay_hl = Some(y);
                break;
            }
            ed.lib.menu = None;
        }
        let y = lay_hl.expect("right-clicking a highlight opens its menu");
        assert!(y > 60, "below the Videos section header and tiles (y {y})");
        // The next frame it is still open; clicking "Delete highlight" deletes it.
        frame(&mut ed, &mut inp, &mut st);
        let (_, _, h) = ed.lib.hl_menu.expect("still open");
        assert_eq!(h, hid);
        let rh = Metrics::new(1).row_h;
        inp.mx = ed.lib.menu_rect.x + 10;
        inp.my = ed.lib.menu_rect.y + 4 + 3 * rh + rh / 2;
        frame(&mut ed, &mut inp, &mut st);
        inp.pressed[0] = true;
        inp.down[0] = true;
        frame(&mut ed, &mut inp, &mut st);
        inp.down[0] = false;
        inp.released[0] = true;
        frame(&mut ed, &mut inp, &mut st);
        assert!(ed.highlights.is_empty(), "Delete highlight deleted it");
        // Ctrl+wheel makes tiles bigger, within limits.
        inp.mods.ctrl = true;
        for _ in 0..20 {
            inp.wheel = 1.0;
            frame(&mut ed, &mut inp, &mut st);
        }
        assert_eq!(ed.lib.zoom, MAX_ZOOM);
        for _ in 0..20 {
            inp.wheel = -1.0;
            frame(&mut ed, &mut inp, &mut st);
        }
        assert_eq!(ed.lib.zoom, MIN_ZOOM);
    }

    #[test]
    fn durations() {
        assert_eq!(short_duration(17.2), "0:17");
        assert_eq!(short_duration(725.0), "12:05");
        assert_eq!(short_duration(3723.0), "1:02:03");
    }
}

/// The Media Library's right-click menus (a file's, a highlight's), drawn
/// over everything after the panels.
pub fn draw_menus(ui: &mut Ui, ed: &mut Editor, out: &mut Vec<Action>) {
    if ed.lib.menu.is_none() && ed.lib.hl_menu.is_none() {
        return;
    }
    let order = ed.lib.order.clone();
    let (mx, my) = ui.mouse();
    let fresh = std::mem::take(&mut ed.lib.menu_fresh);
    // ---- a highlight's right-click menu (the same menu as for files)
    if let Some((px, py, hid)) = ed.lib.hl_menu {
        let entries = ["Go to highlight", "Place highlight at start", "Place highlight over start", "Delete highlight", "Update placed copies"].map(String::from);
        let (choice, mr) = lib_menu(ui, px, py, &entries, Some(3), "lib-hl-menu");
        ed.lib.menu_rect = mr;
        let name = ed.highlights.iter().find(|h| h.id == hid).map(|h| h.name.clone()).unwrap_or_default();
        match choice {
            Some(0) => {
                if let Some(h) = ed.highlights.iter().find(|h| h.id == hid) {
                    let t = h.start;
                    ed.program.playing = false;
                    ed.program.position = t;
                    ed.reveal = Some(t);
                }
                ed.lib.hl_menu = None;
            }
            Some(1) => {
                // Everything moves later to make room at the start.
                let n = ed.place_highlight(hid, 0.0, true);
                out.push(Action::Notify(format!("\"{name}\" placed at the start ({n} clip(s)); the rest moved later")));
                ed.lib.hl_menu = None;
            }
            Some(2) => {
                let n = ed.place_highlight_over(hid, 0.0);
                out.push(Action::Notify(format!("\"{name}\" placed over the start ({n} clip(s))")));
                ed.lib.hl_menu = None;
            }
            Some(3) => {
                ed.delete_highlight(hid);
                out.push(Action::Notify(format!("Deleted the highlight \"{name}\" (Ctrl+Z brings it back)")));
                ed.lib.hl_menu = None;
            }
            Some(4) => {
                // Taken again from the timeline; every placed copy follows.
                let n = ed.update_placed(hid);
                out.push(Action::Notify(format!("\"{name}\" taken again from the timeline; {n} placed cop{} updated", if n == 1 { "y" } else { "ies" })));
                ed.lib.hl_menu = None;
            }
            _ => {
                if (ui.inp.pressed[0] || ui.inp.pressed[1]) && !mr.contains(mx, my) && !fresh {
                    ed.lib.hl_menu = None;
                }
            }
        }
    }

    // ---- right-click menu
    if let Some((px, py)) = ed.lib.menu {
        let n = ed.lib.selection.len();
        let sfx = if n > 1 { format!(" ({n})") } else { String::new() };
        let one_multi = if n == 1 { ed.lib.selection.first().copied().filter(|id| ed.media.iter().any(|m| m.id == *id && multi_track(m))) } else { None };
        let mut entries = vec![format!("Add at playhead{sfx}"), format!("Add to end of timeline{sfx}"), format!("Remove from library{sfx}"), "Select all".to_string()];
        if let Some(id) = one_multi {
            entries.push(if ed.lib.show_tracks.contains(&id) { "Hide its tracks".to_string() } else { "Show its tracks (drag one alone)".to_string() });
        }
        // Proxies for the selected videos.
        let vids: Vec<(u64, std::path::PathBuf)> = ed.lib.selection.iter().filter_map(|id| ed.media_item(*id).filter(|m| kind_of(m) == Kind::Video).map(|m| (*id, m.info.path.clone()))).collect();
        let mut can_make = false;
        let mut can_del = false;
        for (id, p) in &vids {
            let has = ed.video.has_proxy(*id, p) || ed.proxy_progress(*id).is_some();
            can_make |= !has;
            can_del |= has;
        }
        // The proxy switched off for these (the original plays) or on again.
        let with_proxy: Vec<u64> = vids.iter().filter(|(id, p)| ed.video.has_proxy(*id, p)).map(|(id, _)| *id).collect();
        let all_off = !with_proxy.is_empty() && with_proxy.iter().all(|id| ed.video.no_proxy.contains(id));
        let any_missing = ed.media.iter().any(|m| ed.is_offline(m.id) || (!cfg!(test) && !m.info.path.is_file()));
        let extra_base = entries.len();
        let sel_ids: Vec<u64> = ed.lib.selection.clone();
        let all_fav = !sel_ids.is_empty() && sel_ids.iter().all(|id| ed.favourites.contains(id));
        if !sel_ids.is_empty() {
            entries.push(if all_fav { format!("Not a favourite{sfx}") } else { format!("Mark as favourite{sfx}") });
        }
        if !with_proxy.is_empty() {
            entries.push(if all_off { format!("Use the proxy{sfx}") } else { format!("Use the original (not the proxy){sfx}") });
        }
        if any_missing {
            entries.push("Find moved files...".to_string());
        }
        let proxy_base = entries.len();
        if can_make {
            entries.push(format!("Make proxy{sfx}"));
        }
        if can_del {
            entries.push(format!("Delete proxy{sfx}"));
        }
        let (choice, mr) = lib_menu(ui, px, py, &entries, Some(2), "lib-menu");
        ed.lib.menu_rect = mr;
        let ids = ordered(&order, &ed.lib.selection);
        match choice {
            Some(i) if i >= extra_base && i < proxy_base => {
                if entries[i].starts_with("Find moved") {
                    out.push(Action::RelinkMedia);
                } else if entries[i].starts_with("Mark as favourite") || entries[i].starts_with("Not a favourite") {
                    for id in &sel_ids {
                        if all_fav {
                            ed.favourites.remove(id);
                        } else {
                            ed.favourites.insert(*id);
                        }
                    }
                    out.push(Action::Notify(if all_fav { format!("{} file(s) no longer favourites", sel_ids.len()) } else { format!("{} file(s) marked as favourites (Favourites shows only them)", sel_ids.len()) }));
                } else {
                    let off = !all_off;
                    for id in &with_proxy {
                        ed.video.set_proxy_off(*id, off);
                    }
                    out.push(Action::Notify(if off { format!("{} file(s) play from the original (the proxy is kept; switch back any time)", with_proxy.len()) } else { format!("{} file(s) play from their proxy again", with_proxy.len()) }));
                }
                ed.lib.menu = None;
            }
            Some(i) if i >= proxy_base => {
                if entries[i].starts_with("Make") {
                    let mut blocked = None;
                    let mut warn = None;
                    let mut est = 0u64;
                    let h = super::proxy::height();
                    let n = vids.iter().filter(|(id, _)| {
                        let dur = ed.media_item(*id).map(|m| m.info.duration).unwrap_or(0.0);
                        match ed.make_proxy(*id) {
                            Ok((true, w)) => {
                                est = est.saturating_add(super::proxy::estimate_bytes(dur, h));
                                if warn.is_none() {
                                    warn = w;
                                }
                                true
                            }
                            Ok((false, _)) => false,
                            Err(e) => {
                                if blocked.is_none() {
                                    blocked = Some(e);
                                }
                                false
                            }
                        }
                    }).count();
                    if n > 0 {
                        out.push(Action::Notify(format!(
                            "Making {n} proxy file(s) in the background (about {}): a small copy for smooth previews (exports always use the original)",
                            super::proxy::estimate_label(est)
                        )));
                        if let Some(w) = warn {
                            out.push(Action::Notify(w));
                        }
                    } else if let Some(e) = blocked {
                        out.push(Action::Notify(format!("Could not make proxies: {e}")));
                    } else {
                        out.push(Action::Notify("Those files already have a proxy at this height".into()));
                    }
                } else {
                    let ids: Vec<u64> = vids.iter().map(|(id, _)| *id).collect();
                    out.push(Action::ConfirmDelete(format!("{} proxy file(s) (they can be made again, which takes a while)", ids.len()), Box::new(Action::DeleteProxies(ids))));
                }
                ed.lib.menu = None;
            }
            Some(0) => {
                let mut t = ed.program.position;
                for id in &ids {
                    let d = ed.media_item(*id).map(|m| m.info.duration).unwrap_or(0.0);
                    if ed.request_add(*id, t, None) {
                        t += d;
                    }
                }
                ed.lib.menu = None;
            }
            Some(1) => {
                let n = append(ed, &ids);
                if ed.pending_add.is_none() {
                    out.push(Action::Notify(format!("Added {n} file(s) to the end of the timeline")));
                }
                ed.lib.menu = None;
            }
            Some(2) => {
                let n = remove_from_library(ed, &ids);
                out.push(Action::Notify(format!("Removed {n} file(s) from the library (files on disk are untouched)")));
                ed.lib.menu = None;
            }
            Some(3) => {
                ed.lib.selection = order.clone();
                ed.lib.menu = None;
            }
            Some(4) => {
                if let Some(id) = one_multi {
                    if !ed.lib.show_tracks.remove(&id) {
                        ed.lib.show_tracks.insert(id);
                        // Shown open, with every audio track read for its waveform.
                        ed.lib.open_folders.insert(file_key(id));
                        if let Some(m) = ed.media.iter_mut().find(|m| m.id == id) {
                            let audio: Vec<usize> = m.info.streams.iter().filter(|st| st.kind == StreamKind::Audio).map(|st| st.index).collect();
                            for a in audio {
                                if let Some(e) = m.enabled.get_mut(a) {
                                    *e = true;
                                }
                            }
                        }
                        ed.request_audio(id);
                    }
                }
                ed.lib.menu = None;
            }
            _ => {
                if (ui.inp.pressed[0] || ui.inp.pressed[1]) && !mr.contains(mx, my) && !fresh && !fresh {
                    ed.lib.menu = None;
                }
            }
        }
    }
}

/// The Media Library's right-click menu (files and highlights alike) at
/// (px, py), kept inside `view`; `danger` is drawn red. The item clicked, and
/// where the menu is.
fn lib_menu(ui: &mut Ui, px: i32, py: i32, entries: &[String], danger: Option<usize>, key: &str) -> (Option<usize>, Rect) {
    let th = ui.th;
    let s = ui.s();
    let rh = ui.m.row_h;
    let w = entries.iter().map(|e| ui.measure(e)).max().unwrap_or(0) + 28 * s;
    let h = entries.len() as i32 * rh + 8 * s;
    // In front of everything: kept inside the window, not the panel.
    let full = ui.c.bounds();
    let x = px.min(full.right() - w).max(full.x);
    let y = py.min(full.bottom() - h).max(full.y);
    let mr = Rect::new(x, y, w, h);
    ui.c.push_clip(full);
    ui.popup_box(mr);
    let mut choice = None;
    for (i, e) in entries.iter().enumerate() {
        let ir = Rect::new(mr.x + 4 * s, mr.y + 4 * s + i as i32 * rh, mr.w - 8 * s, rh);
        let b = ui.behave(id_n(key, i), ir);
        if b.hovered {
            ui.c.fill_round_rect(ir, 3 * s, th.menu_hover);
        }
        ui.text_left(ir.shrink_xy(8 * s, 0), e, if danger == Some(i) { th.warn_text } else { th.text });
        if b.clicked {
            choice = Some(i);
        }
    }
    ui.c.pop_clip();
    (choice, mr)
}
