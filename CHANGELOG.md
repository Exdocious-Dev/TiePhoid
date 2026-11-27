# Changelog

What's in each version of Tiephoid, newest first. Each version's release notes are in [`changelogs/`](changelogs/).

## [Unreleased]
- **Fixed:** after jumping back while playing, the picture could stay stuck (only key frames) while the sound played on: the graphics card's reader is opened again when it fails, and exact playback is never given up for good. Player problems are noted in player.log in the settings folder.
- **Fixed:** damaged H.264, HEVC and E-AC-3 data no longer freezes or crashes the decoders (found by a new damaged-data test).
- **Smaller exports:** Tiephoid's own H.264 encoder makes files about 10% smaller at the same quality: all chroma and 16x16 prediction modes, better 4x4 mode choices, and each macroblock decided by its real cost (squared error and CABAC bits).
- **Added:** Tiephoid's own E-AC-3 (Dolby Digital Plus) decoder: E-AC-3 sound in MKV, MP4 and MPEG-TS, and .eac3 / .ec3 files, no longer goes through Windows (which played it about 7 dB too loud); spectral extension and the adaptive hybrid transform included, 7.1 streams play their 5.1 mix. (Enhanced coupling, rarely used, isn't supported yet: such sound plays through Windows where it can, otherwise Tiephoid says so; it's a feature request.)
- **Fixed:** playback could start stuttering badly (after full screen, or a pause) when the Source monitor showed the file the Program was playing: each now has its own player. The picture also follows the sound clock more evenly.
- **Offices:** listed by when they were made, newest first, with a button to turn the order round; in the New office form Tab moves between the boxes and Enter in any box makes the office; the supervisor's pass phrase is optional (no phrase: an office without a supervisor).

## [0.1.2] (pre-release)
Release notes: [changelogs/v0.1.2.md](changelogs/v0.1.2.md).
- **Added:** Tiephoid's own VP9 decoder: WebM / MKV / MP4 VP9 video (YouTube, browsers, OBS) plays frame by frame and exports on PCs without a VP9 graphics-card decoder and on Linux (8 to 12 bits, 4:2:0 to 4:4:4); key-frame previews use it everywhere.
- **Fixed:** exporting 4:4:4 or 4:2:2 video no longer smears its colours.
- **Added:** Tiephoid's own Opus decoder: .opus files and Opus sound in WebM, MKV and MP4 (YouTube downloads, OBS and voice recordings) no longer go through Windows. Music, speech and mixed streams, mono to 7.1; speech decodes bit for bit like the reference decoder, music to within its rounding.
- **Added:** Tiephoid's own AC-3 (Dolby Digital) decoder: AC-3 sound in camera files, MKV, MP4 and MPEG-TS, and .ac3 files, no longer goes through Windows (mono to 5.1, coupling, all sample rates). Matches the reference decoder sample for sample (to float rounding; its random fill for silent bands differs by design).
- **Faster:** exports work out effects on the graphics card: grades, LUTs, blur and sharpen, masks, green screen, blend modes, picture-in-picture and turning, every transition, fades, titles and burned-in captions, with our own shaders. A busy 4K edit exports about 10 times faster (3 -> 29 frames a second), busy 1080p about 3 times; the file is exactly the same as from the CPU. Plain cuts still go the direct way. Preferences > Performance > Export effects with the graphics card (on).
- **Added:** stabilization: right-click a video clip > Stabilize steadies a shaky shot (the shake is measured, the camera's path smoothed, and the picture zoomed in just enough to hide the edges, at most 12%). Undoable, saved with the project, in the preview and the export. On a test clip with heavy shake, frame-to-frame jumps fell about 10 times.
- **Added:** scene detection: right-click the time ruler > Find scene cuts marks every cut to a new shot in the selected video clips (all of them if none is selected) with a marker, as one undo step. Finds the same cuts as ffmpeg's scene filter; a short transition counts once.
- **Fixed:** logging out or shutting down with unsaved changes keeps them: they are offered again at the next start (Windows and Linux). Linux: the window reports its process (for "force quit" and window grouping), command-line output piped into other tools no longer ends with a crash report, and the shortcut search hint in Preferences fits. Linux no longer needs libX11 just to start: without it (or without a display) a message says what is missing, in a desktop dialog when there is no terminal; without sound the status bar says so plainly.
- **Smaller exports:** Tiephoid's own H.264 encoder now uses CABAC, the 8x8 transform and B pictures (High profile): about 17% smaller on calm video and 38% smaller on busy 1080p at the same quality, and faster (720p exports at about 65 frames a second). Checked against the reference decoder picture by picture.
- **Added:** Tiephoid's own Vorbis decoder: Ogg Vorbis files and Vorbis sound in WebM / MKV no longer go through Windows (same samples as the reference decoder, to float rounding).
- **Faster:** hardware decoding now really runs on the graphics card (before, Windows quietly decoded in software): 4K plays at 170-190 frames a second with it, 4K exports run at about 60 (was 48), and the CPU is left free for effects.

## [0.1.1] (pre-release)
Release notes: [changelogs/v0.1.1.md](changelogs/v0.1.1.md).
- **Added:** Tiephoid's own H.264 video encoder, so exports no longer need anything from Windows or the graphics card: Export > Format H.264 > Own encoder (also used by itself on PCs without an H.264 encoder, and on Linux, where exporting works for the first time). It makes standard H.264 (Constrained Baseline) that plays everywhere, with quarter-sample motion, 4x4 and 16x16 intra prediction, skipped blocks, deblocking and a bit rate target; 720p exports at about 58 frames a second. Checked against the reference decoder picture by picture. Command line: `--h264-encode <in.yuv> <W>x<H> <fps> <out.mp4> [qp | 4000k]`.
- **Faster:** H.264 decodes several pictures at once (each starts as soon as the rows it predicts from are finished): busy 1080p60 plays at about 234 frames a second on the CPU (was 69), 4K at about 67 (was 20). Same picture bit for bit.
- **Faster:** AV1 decodes several frames at once (each starts as soon as the one before is read, and waits only for the pictures it predicts from), and each frame is read on one thread while others rebuild its pixels row by row: busy 1080p60 plays at about 67 frames a second on the CPU (was 44), OBS recordings at about 130 (was 99), 4K at about 21 (was 12.5). Same picture bit for bit.
- **Faster:** HEVC files with wavefront rows (x265's default) read their rows on all cores, several pictures are finished at once, and the transform and SAO filter are quicker: 4K plays at about 36 frames a second on the CPU (was 23). Same picture bit for bit.
- **Added:** "Bring the joy home: support Tiephoid" at the right of the (slightly taller) status bar: opens the support page, glows softly for a few seconds now and then (still in between), its x hides it for the rest of the session.

## [0.1.0] (pre-release)
- The first public preview: see the [release notes](changelogs/v0.1.0.md) for everything it does.
