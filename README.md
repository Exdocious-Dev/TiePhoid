<div align="center">

# Tiephoid

### Free, open-source video editor for Windows and Linux

Edit YouTube videos, Shorts, Reels, TikToks and podcasts. Captions from speech, silence removal, subject tracking,
multicam and colour, all on your own PC. No account and no watermark.

One download. Nothing else to install. Written from scratch in Rust, with every format read by Tiephoid’s own code.

<a href="https://github.com/Exdocious-Dev/TiePhoid/releases/latest"><img src="https://img.shields.io/github/v/release/Exdocious-Dev/TiePhoid?label=release&color=2ea043&labelColor=24292f&logo=github&logoColor=white" alt="Latest release"></a>
<a href="https://tiephoid.com/downloads/"><img src="https://img.shields.io/badge/download-latest%20release-2ea043?labelColor=24292f&logo=github&logoColor=white" alt="Download the latest release"></a>
<a href="https://github.com/Exdocious-Dev/TiePhoid/releases"><img src="https://img.shields.io/github/downloads/Exdocious-Dev/TiePhoid/total?label=total%20downloads&color=2ea043&labelColor=24292f&logo=github&logoColor=white" alt="Total downloads"></a>
<a href="#get-started"><img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20Linux-0969da?labelColor=24292f&logo=linux&logoColor=white" alt="Windows and Linux"></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-f0962a?labelColor=24292f&logo=gnu&logoColor=white" alt="GPL-3.0 licence"></a>
<br>
<a href="#for-developers"><img src="https://img.shields.io/badge/written%20in-Rust-b7410e?labelColor=24292f&logo=rust&logoColor=white" alt="Written in Rust"></a>
<a href="#formats"><img src="https://img.shields.io/badge/dependencies-0-2ea043?labelColor=24292f" alt="0 dependencies"></a>
<a href="#formats"><img src="https://img.shields.io/badge/decoders-written%20from%20scratch-8957e5?labelColor=24292f" alt="Decoders written from scratch"></a>

<br>

<img src="docs/images/editor.png" alt="Tiephoid split down the middle: Neon Dark on the left, Neon Light on the right, editing a short travel video" width="100%">

<sub><b>Neon Dark</b> (left) and <b>Neon Light</b> (right) — a short travel edit: trimmed shots with transitions, B-roll picture-in-picture gliding in, a speed zone, titles, captions, and music dipping under the action</sub>

<br>

[Why Tiephoid](#why-tiephoid) ·
[Get started](#get-started) ·
[What you can do](#what-you-can-do) ·
[Formats](#formats) ·
[Keys](#tools-and-keys) ·
[Questions](#questions-and-answers) ·
[Roadmap](ROADMAP.md) ·
[Support](#license-and-support)

</div>

---

## What is Tiephoid?

Tiephoid is a desktop video editor (a non-linear editor, or NLE). You put your clips on a timeline with several video
and audio channels, cut them, add titles, captions, transitions, effects and music, and export an MP4.

It is made for people who edit often:

- **YouTube creators:** long videos, chapters, captions, and the title, description and tags ready to paste
- **Shorts, Reels and TikTok:** vertical 9:16 video that follows the subject
- **Podcasts, interviews and streams:** several cameras and microphones, silences and filler words cut out, a transcript
- **Series and small teams:** episodes kept together, on one PC or a shared drive

**New in [1.0.3](changelogs/v1.0.3.md):** MPEG-2, VP8, Motion JPEG and AVI files, Apple Lossless and HE-AAC sound, retake markers
on the exact words, and playback and exports that carry on if the graphics card's decoder stops.

---

## Why Tiephoid

| | |
|---|---|
| **One file, ready to run** | Download `tiephoid.exe` and open it — from a folder or a flash drive. Optional install if you want Start menu and `.tieproj` double-click. |
| **Nothing locked in** | Projects are plain `.tieproj` files. Never encrypted. Your media stays yours. Open source (GPL-3.0). |
| **Reads what you shoot** | H.264 (incl. 10-bit and 4:2:2), HEVC, AV1, VP9, VP8, MPEG-2, MKV/MP4/MOV, camcorder `.ts` / `.mts`, and common sound — decoded by Tiephoid itself, checked against official test streams. |
| **Built for series work** | **Offices** keep episodes, media, sounds, backups and exports together. Shared drives: saves that merge instead of overwrite, who’s on which episode, work orders and notes. |
| **Quick to a tight cut** | The common tools on the timeline bar with left-hand keys, Quiet times to find the silences, cut areas, speed ramps, and Finish when the cut list is ready. |
| **Made for shorts too** | Subject tracking with Zoom / vertical 9:16 follow, reframe, compound clips, platform export presets, and a post document with the words for YouTube, TikTok, Instagram and Facebook ready to paste. |
| **Comfortable on any PC** | Neon Dark / Neon Light, the common tools right on the timeline bar, dockable panels split into sections, workspaces for each kind of work (editing, colour, subtitles, tracking, social clipping and more), proxies, OpenGL or CPU drawing. Every shortcut can be changed. |

---

## Get started

1. **Download** from [tiephoid.com/downloads](https://tiephoid.com/downloads/) (or the [latest release](https://github.com/Exdocious-Dev/TiePhoid/releases/latest) on GitHub) and run it:
   - **Windows:** [`tiephoid.exe`](https://tiephoid.com/download/windows).
   - **Linux:** [`tiephoid-<version>-linux-x86_64.tar.gz`](https://tiephoid.com/download/linux), then `tar xzf` it and run `./start-tiephoid.sh` (64-bit desktop Linux from about 2020 on, X11 or Wayland; README-LINUX.txt inside gives the exact glibc it needs).
2. **Optional — install:** *About > Install Tiephoid* (Start menu, file type, update / repair). Uninstall asks first and keeps your projects.
3. **Optional — captions from speech:** this needs a speech model, and none comes with the program. In the Transcript panel pick your language and a Whisper size: Tiephoid downloads it once, checks it and keeps it on your PC. A ggml Whisper file you already have works too.
4. **Stuck?** Every **?** in the editor opens a short how-to with examples. Found a problem, or have an idea? See [Problems and ideas](#problems-and-ideas).

**Where things live**

| What | Where |
|------|--------|
| Settings, installed | Windows: `%APPDATA%\Tiephoid` · Linux: `~/.config/tiephoid` |
| Settings, run portable | A `Data` folder beside the program |
| Offices (episodes) | `Documents\Tiephoid\Offices` (or any folder / shared drive you choose) |
| Projects | `.tieproj` files you save — plain text, never encrypted |

---

## What you can do

### Projects and offices
- Home screen: recent projects, New, Open  
- **Offices** per series — numbered episodes (`S1E003 - Getting happy`), with Media, Sounds, Backups, Exports  
- Supervised offices (pass phrase for rename / delete on any PC — a guard against mistakes, not a lock)  
- **Working together** on a shared drive: merges, who’s editing, work orders, timed notes  
- Libraries (music, sounds, pictures, titles, intro / outro templates)  
- Autosave, crash recovery, undo for every edit  

### Editing
- Select, Razor, Slip, Volume, Speed, Keyframe, Crop and more right on the timeline bar · Delete (Shift: ripple) · Link / Unlink  
- Trim, ripple, roll, slip, slide · split · groups  
- Every video's audio tracks set as it comes in: which channel, voice, captions  
- **Speed ramps** that stretch the timeline under the pointer (0.25x–4x, freeze, reverse, keep pitch)  
- Multicam · hold last frame  
- Compound clips · adjustment layers (graded as one picture)  
- Keyframed position, size, crop, turn, opacity, blend modes  
- Masks, chroma key, **subject tracking** (points / several subjects, Zoom & vertical follow, Switch subject with **3**)  
- Reframe for vertical, stabilization, scene detection · J / L shuttle  

### Colour, effects, sound
- Colour tab: levels, wheels, curve, qualifier, `.cube` LUTs, looks, Before  
- Scopes · match colours · effects over part of a clip · 37 transitions + auto transitions per kind of cut  
- Mixer (up to 128 channels) · volume zones · voice clean-up · music under voices · beat markers · LUFS  

### Titles, captions, review, export
- Title designer (layers, keyframes, shadows, presets)  
- Captions typed or imported (`.srt` / `.vtt`), shown on the preview (**CC**) · censor  
- Optional: captions from speech, cut fillers and edit by text, heard on your own PC with a Whisper speech model you pick and download in the Transcript panel  
- Your own title categories · Quiet times profiles you name and keep  
- Quiet times · cut areas · highlights · Finish · chapters for YouTube (a paste-ready CHAPTERS: list beside each export)  
- Export MP4 (H.264 / HEVC / AV1) · own AAC + MP4 writer · platform presets · background queue  
- The Export window plays the video as it will be written, and gets it ready for YouTube, TikTok, Instagram and Facebook: the video in each shape and a post document (PDF or text) with a link to each platform's upload page, each title, description and tags in a box to copy (your own text and links from Preferences > Socials) and each platform's rules checked. You post by hand; Tiephoid does not upload  

### Look and feel
- Neon Dark / Neon Light in a flat, quiet style · dockable panels in sections · **Workspaces** · usable at every window size  
- The pointer shows the tool you hold · tips show the name, the key and a line or two  
- **?** beside a section opens a how-to with everyday examples, so panels stay uncluttered  
- Clear red close boxes on the window, panels, dialogs and popups  
- A **common key** (or a pen / macro-pad button) that works as Shift  
- Proxies · preview quality · OpenGL 2.1 or CPU · popups as their own windows  

---

## A closer look

<img src="docs/images/editor-closer.png" alt="The same edit on the beach shot, captions on the preview, dark and light side by side" width="100%">
<sub><b>Captions on the preview</b> (CC) — the same edit on the beach shot; panels move, close, return, and save as a workspace</sub>

<table>
<tr>
<td width="50%"><img src="docs/images/title-designer.png" alt="Title designer, dark and light"><br><sub><b>Title designer</b> — layers, keyframes, shadows, presets</sub></td>
<td width="50%"><img src="docs/images/quiet-times.png" alt="Quiet times, dark and light"><br><sub><b>Quiet times</b> — find silence, with presets and a live example</sub></td>
</tr>
</table>

<table>
<tr>
<td width="50%"><img src="docs/images/subject-tracking.png" alt="Subject tracking: a box follows a kite while a vertical 9:16 frame moves with it"><br><sub><b>Subject tracking</b>: the vertical frame follows the subject</sub></td>
<td width="50%"><img src="docs/images/vertical-video.png" alt="The finished vertical 1080x1920 video in the editor"><br><sub><b>Vertical video</b> for Shorts, Reels and TikTok, 1080x1920</sub></td>
</tr>
<tr>
<td width="50%"><img src="docs/images/colour-wheels.png" alt="Colour grading with a tone curve and wheels for shadows, mids and highlights"><br><sub><b>Colour grading</b>: curve, qualifier and wheels</sub></td>
<td width="50%"><img src="docs/images/multicam.png" alt="Multicam editing: two camera angles side by side above the timeline"><br><sub><b>Multicam</b>: see every angle and cut between them</sub></td>
</tr>
</table>

<sub>Example footage and music: CC0 (public domain) clips from Wikimedia Commons.</sub>

---

## Formats

Every format below is read by Tiephoid’s own code from the published specification, checked against reference decodes. Hardware decode / encode is used when the PC has it — always with Tiephoid’s code as the fallback.

| | Format | Notes |
|---|---|---|
| Video | **AV1** | Every coding tool (film grain, superres); 8 / 10-bit; 4:2:2 / 4:4:4 |
| Video | **HEVC / H.265** | Main, Main 10, every range extension (up to 16-bit, 4:2:2 / 4:4:4) |
| Video | **H.264** | High 10, High 4:2:2, High 4:4:4, interlaced 1080i (field + MBAFF) |
| Video | **VP9** | Profiles 0–3; transparent WebM |
| Video | **VP8** | Older WebM; transparent WebM |
| Video | **MPEG-2, MPEG-1** | Discs, older camcorders, HDV, XDCAM; interlaced; 4:2:0 / 4:2:2 |
| Video | **Motion JPEG** | Older cameras and webcams; interlaced; 4:2:0 / 4:2:2 / 4:4:4 |
| Container | **MKV / WebM, MP4 / MOV** | Including fragmented MP4 (phones, OBS) |
| Container | **AVI** | Motion JPEG video |
| Container | **MPEG-PS** (`.mpg`, `.vob`, `.mod`) | MPEG-2 / MPEG-1 video; also raw `.m2v` / `.m1v` |
| Container | **MPEG-TS** (`.ts`, `.m2ts`, `.mts`) | Camcorder / broadcast |
| Audio | **AAC, HE-AAC (v1 and v2), MP3, MP2, FLAC, Apple Lossless (ALAC), WAV, AIFF, CAF, uncompressed (PCM), Opus, Vorbis, AC-3, E-AC-3** | |
| Still | **PNG, JPEG** | Titles and stills |

<sub>WMA still uses Windows for now. The last rare H.264 kinds (11 to 14-bit, RGB) are on the [roadmap](ROADMAP.md).</sub>

---

## Tools and keys

Left hand on the keys, right hand on the mouse. Every shortcut is changeable in **Options > Preferences > Keyboard**.

| Key | Tool | Does |
|:---:|---|---|
| **Q** | Select | Move and trim · **Alt**+edge: ripple |
| **W** | Slip | Slide footage inside a clip |
| **E** | Social | Mark a stretch for Shorts / Reels / TikTok |
| **R** | Speed | Speed ramp · **R R**: speed zone at the playhead |
| **T** | Volume | Volume zone / level point |
| **A** | Cut area | Flag a stretch to cut · **Shift+A**: Suggest cut, which only suggests it |
| **S** | Razor | Split at the pointer · **S S**: split at the playhead |
| **D** | Keyframe | Picture keyframe · **D D**: at the playhead |
| **F** | Crop / position | On the preview |
| **G** | Marker | Click: marker · **G G**: marker at the playhead · **Shift+G**: Chapter, each click a YouTube chapter (twice: at the playhead) |
| **H** | Highlight | Keep a stretch as a highlight · **H H**: round the playhead |
| **1** / **2** / **3** / **4** | Quiet times / Transcribe / Switch subject / Finish | |
| **Esc** | | Back to Select |

The common tools sit on the timeline bar beside the time; less used actions are in **View > Tools**. A tool goes back to Select once it has done its job with the mouse; hold **Alt** to keep it in hand (**Preferences > Timeline > After using a tool** turns this round). Each tool can have a second key that does its job at the playhead at once. **Options > Preferences > Keyboard > Common key** turns a key (or a pen / macro-pad button) into a second Shift.

| Do this | To |
|---|---|
| Drag a clip | Move it with linked clips and marks |
| Drag an edge | Trim · **Alt** ripple · **Ctrl** on a cut: roll |
| **Del** / **Shift+Del** | Delete / ripple delete |
| **Ctrl+C / X / V / D** | Copy / cut / paste / duplicate |
| **I** / **O** | In / Out (on the Media Preview too) |
| **,** / **.** | Insert / overwrite that part at the playhead |
| **Ctrl+E** | Export |

---

## Questions and answers

**Is it really free?** Yes. It is open source under the GNU GPL v3 or later, exports have no watermark, and you can use it for paid work. Supporting it is voluntary.

**Which systems does it run on?** 64-bit Windows, and 64-bit desktop Linux from about 2020 on. There is no Mac version.

**Do I need an account or the internet?** No account. Editing works offline. Tiephoid goes online only to check for a newer version (you can turn that off) and to download a speech model if you pick one.

**Can it make subtitles from speech?** Yes. Pick a language and a Whisper speech model in the Transcript panel; it is downloaded once. The speech is then turned into text on your own PC, and your recordings are not sent anywhere. You can save the captions as `.srt` or burn them into the video.

**Can it cut silences and filler words?** Yes. *Quiet times* finds the silences. With a transcript you can also cut fillers and edit the video by its text.

**Can it turn a wide video into a vertical one?** Yes. Tiephoid can track a subject and keep it inside a 9:16 frame.

**Does it upload my videos?** No. It gets the video, title, description and tags ready, and you post them yourself.

**Does it update itself?** No. It tells you when a newer version is out and links to the download page.

**Why does Windows warn me?** The download is not code-signed yet. See [Code signing policy](#code-signing-policy) for what to click and how to check the file.

---

## For developers

```sh
cargo run --release                        # the editor
cargo run --release -- clip.mp4 song.mp3   # start with media
cargo test --release                       # full suite (incl. usability audit)
cargo build --profile fast                 # day-to-day builds
```

<details>
<summary><b>Command-line checks</b></summary>

```sh
tiephoid --probe file.mkv
tiephoid --h264-decode file.mp4 NUL        # NUL / /dev/null: nothing large written
tiephoid --av1-decode file.mkv NUL
tiephoid --hw-decode file.mkv NUL
tiephoid --loudness file.mkv 1
tiephoid --export-test media out.mp4 10
tiephoid --transcribe speech.tiem file     # one of Tiephoid's own models, not Whisper
```

| Switch | Does |
|---|---|
| `TIEPHOID_NO_GPU=1` | Draw on the CPU |
| `TIEPHOID_NO_HW=1` | No hardware decoding |
| `TIEPHOID_VA=1` | Linux: H.264, HEVC, VP9 and AV1 decoding, and H.264, HEVC and AV1 export, on the graphics card (being tested) |
| `TIEPHOID_PROF=1` | Decode timings |
| `TIEPHOID_LIGHT=1` | Light preview decode benches |
| `TIEPHOID_SCALE=2` | UI scale (Linux) |
| `TIEPHOID_OFFICES_DIR=<dir>` | Offices elsewhere (e.g. shared drive) |

</details>

<details>
<summary><b>Linux</b></summary>

Runs on X11 or Wayland (XWayland); libX11 and ALSA are loaded when needed, so a missing one is reported instead of stopping the start. *About > Install Tiephoid* adds it to your menu (current user, no password). Make the download with `packaging/linux/make-tarball.sh` (run on Linux from the repository root; built on Ubuntu 20.04 it runs on glibc 2.30 and newer). See [`docs/linux-compatibility.md`](docs/linux-compatibility.md).

</details>

<details>
<summary><b>Source map</b></summary>

```
src/main.rs       entry + CLI tools
src/platform/     Win32 / X11, OpenGL, audio, hardware codecs, install
src/gfx/          canvas, shapes, TrueType
src/ui/           immediate-mode UI, theme, audit
src/app/          editor (panels, tracking, export, offices, team…)
src/media/        containers + own decoders / encoders + speech
```

</details>

| Doc | |
|---|---|
| [`ROADMAP.md`](ROADMAP.md) | What’s next, and the bigger plans (Blender assets, speech, privacy-first AI) |
| [`CHANGELOG.md`](CHANGELOG.md) | What’s in each version |
| [`docs/linux-compatibility.md`](docs/linux-compatibility.md) | Linux status |
| [`SUPPORT.md`](SUPPORT.md) | Supporting the project |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Helping with code, reports and ideas |
| [`SECURITY.md`](SECURITY.md) | Reporting a security problem in private |

---

## Check it yourself

You don't have to take anyone's word for what Tiephoid does. All of its source code is in this repository, with no outside packages to follow: read it, build it yourself, or run the repository through an AI or any audit tool you trust. The author has been auditing it this way throughout development, to keep it safe for everyone who uses it. Found something? Please [report it](https://tiephoid.com/report/) or [open an issue](https://github.com/Exdocious-Dev/TiePhoid/issues); security problems go [in private](SECURITY.md).

---

## Problems and ideas

Use whichever suits you.

| | On GitHub (public, needs an account) | On the website (no account) |
|---|---|---|
| **Report a problem** | [GitHub Issues](https://github.com/Exdocious-Dev/TiePhoid/issues) | [tiephoid.com/report](https://tiephoid.com/report/) (private) |
| **Share an idea** | [GitHub Issues](https://github.com/Exdocious-Dev/TiePhoid/issues) | [tiephoid.com/ideas](https://tiephoid.com/ideas/) (public board with voting; can be marked private) |

A crash log can contain your user name and folder names: look through it before you attach it, above all in a public issue. Anything else: support@tiephoid.com.

---

## Code signing policy

**The Windows download is not code-signed yet.** Windows SmartScreen may warn about an unknown publisher the first time you open it: choose **More info**, then **Run anyway**.

We applied to [SignPath Foundation](https://signpath.org), which signs open source projects for free. Tiephoid had only just been released, so the application was turned down for now. We will apply again once the project has more public history.

**Check your download.** Each release lists the SHA-256 checksum of every file in `SHA256SUMS.txt`. Compare it with what your own copy gives:

| | Command |
|---|---|
| **Windows** | `certutil -hashfile tiephoid.exe SHA256` |
| **Linux** | `sha256sum tiephoid-<version>-linux-x86_64.tar.gz` |

- **Committers, reviewers and approvers:** [Exdocious](https://github.com/Exdocious-Dev)

The downloads are built by GitHub Actions from the source code in this repository ([release.yml](.github/workflows/release.yml)), and each release is published by hand. Changes from anyone else are reviewed before they go in.

**Privacy:** Apart from the version check below, this program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. Tiephoid has no accounts of its own and no telemetry. It goes online itself only for two things: once at each start it asks GitHub whether a newer version is out (it only tells you, never updates by itself; turn it off in Preferences > General), and when you choose to download a Whisper speech model, from huggingface.co. Those sites see your internet address, as any website does; nothing about you or your projects is sent, and your media and what is said in it never leave your computer. Its buttons that open a web page use your own browser, and shared Offices only use the folder or shared drive you choose.

---

## License and support

Tiephoid is **free and open source** under the **GNU GPL v3 or later** ([LICENSE](LICENSE)), with additional terms in [NOTICE.md](NOTICE.md). Use it, study it, change it, share it — including for paid video work. Supporting it is voluntary.

### Please support Tiephoid

Every decoder, effect and tool is written for Tiephoid. If it helps you make videos, please support it: **About > About Tiephoid > Support Tiephoid**, or the reminder at the bottom right of the window — details in [SUPPORT.md](SUPPORT.md).

**[tiephoid.com/support](https://tiephoid.com/support/)** · **[Ko-fi](https://www.ko-fi.com/exdocious_dev)** · **[PayPal](https://www.paypal.biz/exdocious0)**

<sub>Tiephoid can use your CPU, GPU and disks heavily. It comes with no warranty (see NOTICE.md). Problems are fixed as and when they can be.</sub>

<div align="center">

<sub>All code written for Tiephoid · no third-party libraries</sub>

</div>
