<div align="center">

# 🎬 Tiephoid

**A video editor for creators, written from scratch.**<br>
One download, nothing to install, every format read by its own code.

`v0.2.0` · `pre-release` · `Windows` · `Linux (in progress)` · `0 dependencies` · `GPL-3.0`

<br>

<img src="docs/images/editor.png" alt="Tiephoid in Neon Dark: library, preview, inspector, tools, timeline and mixer" width="100%">

<sub>Neon Dark: a sample edit with a title, quiet times, cut areas, a highlight, markers and a chapter</sub>

<br>

[Getting started](#-getting-started) · [Features](#-features) · [Tools and keys](#%EF%B8%8F-tools-and-keys) · [Formats](#-formats) · [Roadmap](ROADMAP.md) · [License](#-license-and-support)

</div>

<br>

## 🚀 Getting started

1. **Download** `tiephoid.exe` from the latest release and run it. That's all it needs: run it from any folder
   (a flash drive too), or let the first start install it.
2. **Optional: install it.** *About > Install Tiephoid* adds a Start menu entry and makes `.tieproj` projects open
   with a double-click; it updates or repairs too. Uninstalling asks first and keeps your projects.
3. **Optional: captions from speech.** Put the speech model, `speech.tiem`, in `%APPDATA%\Tiephoid`
   (or beside `tiephoid.exe`). Without it everything else works, and *Captions from speech* tells you where it goes.

Your work stays yours: projects (`.tieproj`) are plain files, never encrypted. Settings live in
`%APPDATA%\Tiephoid`, and offices in `Documents\Tiephoid\Offices` (or any folder you choose, a shared drive included).

## ✨ Features

<table>
<tr>
<td width="50%" valign="top">

### 📁 Projects and offices
- Home screen with recent projects, New and Open
- **Offices**, one per series: numbered episodes named for you (`S1E003 - Getting happy`), with their own Media,
  Sounds, Backups and Exports folders
- **Supervised offices:** the office's creator sets a pass phrase; renaming or deleting episodes asks for it on any PC
  (a guard against mistakes, not a lock: anyone who can edit the office's files can remove it)
  (only a fingerprint of it is stored). Deleted files go to the Recycle Bin; missing episodes are marked, and Sync tidies the list
- **Working together** on a shared drive: saves never overwrite each other (merged when you changed different
  things), who is on which episode, work orders and timed notes with replies
- **Libraries** for music, sounds, pictures, titles and intro / outro templates, per office or for every project
- Autosave, crash recovery, undo for every edit; deleting anything that can't be undone asks first
- Media Library with thumbnails, favourites, proxies, highlights and search; big folders import in the background

</td>
<td width="50%" valign="top">

### ✂️ Editing
- Trim, ripple, roll, slip and slide; split, groups and one Link / Unlink button
- **Speed ramps** drawn like volume zones: the timeline stretches where a ramp plays, so nothing moves under the
  pointer and everything on the footage stays with it; speed 0.25x to 4x, freeze frames, Reverse, keep pitch
- **Edit by text** (delete words in the transcript to cut them), **cut fillers**, multicam, hold the last frame
- **Compound clips** (several clips folded into one block that edits as one), adjustment layers graded as one picture
- Position, size, crop, turn, opacity and blend modes, all keyframed; adjustment layers
- Masks (rectangle, ellipse, path), chroma key, **subject tracking** with its own panel and preview (an overlay,
  a mask, a title or the vertical crop follows the subject, smoothly); the preview shows what a vertical 9:16 crop
  or a zoom around the subject keeps and how far it moves
- **Reframe for vertical**, stabilization, scene detection; scrubbing with sound, J / L shuttle

</td>
</tr>
<tr>
<td valign="top">

### 🎨 Colour and effects
- Colour tab: levels, lift / gamma / gain, colour wheels, tone curve, qualifier, `.cube` LUTs, white-balance
  eyedropper, looks, copy / paste, Before
- Scopes: waveform, vectorscope, histogram
- **Match colours** to the clip before; picture and sound effects placed over part of a clip
- Colour floaters for a flash, a dream or a blurry wake-up
- 35 transitions, each with an optional sound; subtle cue sounds (page slide, rub, blow, suck)
- **Auto transitions** per kind of cut (quiet times, cut areas, fillers, razor, split...), each with its own sound
  level; random picks seeded per project, so the preview is always the export

</td>
<td valign="top">

### 🔊 Sound
- A full mixer with up to 128 audio tracks
- Volume zones that lower *or* raise a stretch (up to +12 dB), level points and fades with curves
- Voice clean-up: noise reduction, de-esser, **hum and click removal**
- **Music lowered under voices** automatically; **beat markers** clips snap to
- Loudness evening-out to a LUFS target; space and ear effects

</td>
</tr>
<tr>
<td valign="top">

### 💬 Titles and captions
- Title designer: layers, fonts, keyframes, colours, sounds and presets
- **Captions from speech** with Tiephoid's own recogniser, which marks the words it wasn't sure of
- Transcript panel with Check words, Find retakes and Find foul words
- Caption styles: presets, shadow, position, karaoke; `.srt` / `.vtt` in and out
- Censor: mutes and masks foul words

</td>
<td valign="top">

### ⏱️ Review and finish
- **Quiet times** found automatically, with a live preview of the settings
- Areas to cut, editor's recommendations, reviewer's cuts and highlights
- Everything marked stays with its media when clips move
- **Finish** applies the cuts for good, with transitions if you want them (the timeline's Finish button)
- Markers, foul markers and chapters (exported as YouTube chapters)

</td>
</tr>
<tr>
<td valign="top">

### 📤 Export
- MP4 in H.264, HEVC or AV1, on the graphics card when there is one
- Tiephoid's own AAC sound encoder and MP4 writer
- Platform presets with their loudness: YouTube, Shorts / Reels / TikTok, Instagram, Podcast
- Vertical sizes, crop-to-fill, captions and titles burned in
- Background export and an export queue

</td>
<td valign="top">

### 🖥️ Made for any PC
- Neon Dark and Neon Light themes: green-to-orange outlines on dark or light panels
- Dockable panels: drag a tab to move it, close or bring back any panel
- Usable at any window size: every panel scrolls, nothing is cut off
- Small preview copies (proxies) and a preview-quality button for smooth playback
- OpenGL 2.1 or CPU drawing for older PCs
- Every shortcut can be changed
- Popups open as their own windows you can drag anywhere, send behind Tiephoid or pin on top
- **Workstations**: save your own panel layouts and switch between them (Window > Workstations)

</td>
</tr>
</table>

## 📸 A closer look

<img src="docs/images/editor-light.png" alt="Tiephoid in Neon Light" width="100%">
<sub><b>Neon Light</b>: the same edit; every panel can be moved, closed or brought back, and saved as a workstation</sub>

<table>
<tr>
<td width="50%"><img src="docs/images/title-designer.png" alt="Title designer: layers, keyframes, shadows"><br><sub><b>Title designer</b>: layers, keyframes (Ctrl+drag copies one), drop and inner shadows, presets</sub></td>
<td width="50%"><img src="docs/images/quiet-times.png" alt="Quiet times: settings, presets and a live example"><br><sub><b>Quiet times</b>: finds where nobody talks, with your own presets and a live example of the settings</sub></td>
</tr>
</table>

## 🧩 Formats

Every format below is read by Tiephoid's own code, written from the published specification and checked against
reference decodes of our test files. Hardware decoding and encoding are used when the PC offers them, always with
Tiephoid's own code behind them.

| | Format | Status |
|---|---|---|
| 🎞️ | **AV1** | Every coding tool (film grain and superres too), 8 and 10-bit, 4:2:2 / 4:4:4, monochrome; 1080p60 OBS recordings at ~99 fps on the CPU |
| 🎞️ | **HEVC / H.265** | Main, Main 10 and every range extension profile: 4:2:2, 4:4:4, monochrome, up to 16-bit, all its coding tools; 4K60 on the CPU |
| 🎞️ | **H.264** | Baseline, Main, High, **High 10** and **High 4:2:2** (10-bit, 4:2:2 from pro cameras); CABAC and CAVLC; **interlaced 1080i** (field pictures and MBAFF); frame-exact playback |
| 🎞️ | **VP9** | Profiles 0-3, 8 to 12-bit; transparent WebM |
| 📦 | **MKV / WebM, MP4 / MOV** | Including fragmented MP4 (OBS, phones) |
| 📼 | **MPEG-TS (.ts, .m2ts, .mts)** | Camcorder and broadcast files: H.264, HEVC, AAC, AC-3, E-AC-3, MP2, LPCM |
| 🔊 | **AAC, MP3, MP2, FLAC, WAV, AIFF, Opus, Vorbis, AC-3, E-AC-3** | Bit-exact or within hearing limits of the reference |
| 🖼️ | **PNG, JPEG** | For titles and stills |
| 🗣️ | **Speech to text** | Tiephoid's own model and trainer (CPU and GPU) |

<sub>WMA sound still goes through Windows for now. 4:4:4 H.264 is on the
[roadmap](ROADMAP.md).</sub>

## ⌨️ Tools and keys

Left hand on the keys, right hand on the mouse.

| Key | Tool | Does |
|:---:|---|---|
| **A** | Select | Move and trim clips · **Alt**+drag an edge: ripple trim |
| **R** | Razor | Click a clip to split it there |
| **W** | Slip | Slide the footage inside a clip |
| **F** | Cut area | Drag to flag a stretch to cut · **Ctrl**: suggest a cut instead |
| **H** | Highlight | Drag to keep a stretch as a highlight |
| **V** | Volume | Drag a volume zone on an audio track, click for a level point |
| **G** | Speed | Drag across a clip for a speed ramp, click for a point on it |
| **E** | Keyframe | Click a clip to keyframe its picture at that moment |
| **C** | Crop / position | On the preview: move, resize, crop or turn the selected clip |
| **Q** | Quiet times | Find where nobody talks |
| **S** | (split) | Split at the playhead |

| Do this | To |
|---|---|
| Drag a clip | Move it with its linked clips and everything marked on it |
| Drag an edge | Trim · **Alt**: ripple trim · **Ctrl** on a cut: roll |
| Middle-drag | Move the whole chain |
| Right-click the time bar | Add a marker or chapter, cut areas, Quiet times, scene cuts |
| Right-click a clip | Speed ramp, reverse, reframe, tracking, match colours and more |
| **Alt**+click a speed point | Its exact moment and speed in the Inspector |
| **Del** · **Shift+Del** | Delete · ripple delete |
| **Ctrl+C / X / V / D** | Copy · cut · paste · duplicate |
| **I** · **O** · **Shift+I / O** | In · Out · go there |
| **Shift+M** · **Ctrl+↑ / ↓** | Marker · jump between markers |
| **Ctrl+E** | Export |

Every key can be changed in **Options > Preferences > Keyboard**.

## 🛠️ For developers

```sh
cargo run --release                        # the editor
cargo run --release -- clip.mp4 song.mp3   # start with media imported
cargo test --release                       # every test, including the usability audit
```

<details>
<summary><b>Command-line checks</b> (decoders, probing, export, speech)</summary>

<br>

```sh
tiephoid --probe file.mkv                  # streams and packet stats
tiephoid --h264-decode file.mp4 NUL        # time every H.264 picture (NUL: nothing written)
tiephoid --av1-decode file.mkv NUL         # same for AV1
tiephoid --hw-decode file.mkv NUL          # the graphics card's decoder
tiephoid --loudness file.mkv 1             # LUFS of an audio stream
tiephoid --export-test media out.mp4 10    # export 10 s of a file
tiephoid --transcribe speech.tiem file     # words with their times
```

Benchmarks that would write frames take `NUL` (Windows) or `/dev/null` (Linux) as the output, so nothing large
lands on the disk.

| Switch | Does |
|---|---|
| `TIEPHOID_NO_GPU=1` | Draw on the CPU |
| `TIEPHOID_NO_HW=1` | No hardware decoding |
| `TIEPHOID_PROF=1` | Decode timings per stage |
| `TIEPHOID_LIGHT=1` | Decode benchmarks as light preview |
| `TIEPHOID_SCALE=2` | Force the UI scale (Linux) |
| `TIEPHOID_OFFICES_DIR=<dir>` | Keep offices somewhere else (e.g. a shared drive) |

</details>

<details>
<summary><b>Linux</b></summary>

<br>

Builds and runs on X11 / XWayland. Building needs the X11 headers (`sudo apt install libx11-dev` or
`sudo dnf install libX11-devel`); sound uses ALSA, loaded when it starts. *About > Install* installs for the current
user (`~/.local/bin`, a menu entry, the `.tieproj` file type). Status and plans:
[`docs/linux-compatibility.md`](docs/linux-compatibility.md).

</details>

<details>
<summary><b>Source map</b></summary>

<br>

```
src/main.rs            entry point, command-line tools
src/icon.rs            the app icon, drawn in code (build.rs puts it in the .exe)
src/platform/          Win32 and X11 windows, OpenGL, audio out, hardware codecs, install
src/gfx/               framebuffer, shapes, TrueType text
src/ui/                immediate-mode toolkit, theme, icons, usability audit
src/app/               the editor
  editor.rs, editor/     model: media, tracks, clips, undo, projects, areas
  ramp.rs                speed ramps (and the stretched timeline view)
  panels.rs              monitors, timeline, inspector, tools, mixer
  effects_panel.rs       effects, transitions, Colour tab
  fxregion.rs            effects placed over part of a track
  designer.rs, design.rs Title designer
  captions.rs, transcript.rs, quiet.rs   captions, speech, quiet times
  office.rs, home.rs     offices and the home screen
  team.rs, merge.rs      working together: saves, merges, work orders, notes
  library.rs, libstore.rs  libraries; templates.rs intro / outro templates
  export.rs, sounds.rs, transitions.rs, compose.rs, videofx.rs, audiofx.rs
src/media/             containers (mkv, mp4, ts), decoders (av1, hevc, h264 + h264_field,
                       vp9, aac, mp3, flac, opus, vorbis, ac3, eac3, png, jpeg), H.264 and
                       AAC encoders, MP4 writer, speech model, loudness
```

</details>

<details>
<summary><b>Project documents</b></summary>

<br>

| | |
|---|---|
| 📋 [`ROADMAP.md`](ROADMAP.md) | What's next |
| 📝 [`CHANGELOG.md`](CHANGELOG.md) | What's in each version |
| 🐧 [`docs/linux-compatibility.md`](docs/linux-compatibility.md) | Linux status and plans |
| ❤️ [`SUPPORT.md`](SUPPORT.md) | Supporting the project |

</details>

## 📜 License and support

Tiephoid is **free and open source** under the **GNU General Public License, version 3 or later**
([LICENSE](LICENSE)), with a few additional terms ([NOTICE.md](NOTICE.md)): use it, study it, change it and
share it, for any purpose, including making and selling videos. No purchases, ever.

### ❤️ Please support Tiephoid

Tiephoid is written from scratch by one author: every decoder, effect and tool is its own code. **If it helps
you make your videos, please support it** so it keeps growing: **Help > About > Support Tiephoid**, or the
*support Tiephoid* reminder at the bottom right of the window ([SUPPORT.md](SUPPORT.md)). Every copy and
changed version keeps those ways to support the project.

<sub>Tiephoid uses your processor, graphics card and disks fully, at times for long stretches. It comes with
no warranty: the authors are not responsible for hardware failures or lost data (see [NOTICE.md](NOTICE.md));
reported problems are fixed as and when they can be.</sub>

<br>

<div align="center">
<sub>All code written for Tiephoid · no third-party libraries</sub>
</div>
