# Changelog

What's in each version of Tiephoid, newest first. Each version's release notes are in [`changelogs/`](changelogs/).

## [Unreleased]

## [0.1.1] (pre-release)
Release notes: [changelogs/v0.1.1.md](changelogs/v0.1.1.md).
- **Added:** Tiephoid's own H.264 video encoder, so exports no longer need anything from Windows or the graphics card: Export > Format H.264 > Own encoder (also used by itself on PCs without an H.264 encoder, and on Linux, where exporting works for the first time). It makes standard H.264 (Constrained Baseline) that plays everywhere, with quarter-sample motion, 4x4 and 16x16 intra prediction, skipped blocks, deblocking and a bit rate target; 720p exports at about 58 frames a second. Checked against the reference decoder picture by picture. Command line: `--h264-encode <in.yuv> <W>x<H> <fps> <out.mp4> [qp | 4000k]`.
- **Faster:** H.264 decodes several pictures at once (each starts as soon as the rows it predicts from are finished): busy 1080p60 plays at about 234 frames a second on the CPU (was 69), 4K at about 67 (was 20). Same picture bit for bit.
- **Faster:** AV1 decodes several frames at once (each starts as soon as the one before is read, and waits only for the pictures it predicts from), and each frame is read on one thread while others rebuild its pixels row by row: busy 1080p60 plays at about 67 frames a second on the CPU (was 44), OBS recordings at about 130 (was 99), 4K at about 21 (was 12.5). Same picture bit for bit.
- **Faster:** HEVC files with wavefront rows (x265's default) read their rows on all cores, several pictures are finished at once, and the transform and SAO filter are quicker: 4K plays at about 36 frames a second on the CPU (was 23). Same picture bit for bit.
- **Added:** "Bring the joy home: support Tiephoid" at the right of the (slightly taller) status bar: opens the support page, glows softly for a few seconds now and then (still in between), its x hides it for the rest of the session.

## [0.1.0] (pre-release)
- The first public preview: see the [release notes](changelogs/v0.1.0.md) for everything it does.
