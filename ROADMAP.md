# Tiephoid roadmap

What's coming, roughly in order. Tiephoid is written from scratch: every format, effect and tool is its own code.

## Next

1. **Tidying and speed**: VP9 on several cores, quick code clean-ups.
2. **The last rare H.264 kinds**: lossless 4:2:0 / 4:2:2, 11 to 14-bit, RGB.
3. **Tracking, finishing touches**: optional Mask.rot for box/ellipse (path masks and titles already turn).
4. **Linux**: decoding and exporting on the graphics card, tried on real AMD, Intel and NVIDIA cards, then on by default.
5. **Working together, tried for real**: two PCs on a shared drive; then seeing others' edits as they happen.
6. **A signed Windows download**: not signed yet; applying to SignPath Foundation again once the project has more public history.

## Later

- **ProRes**: held back until Apple, whose format it is, confirms that its licence terms fit Tiephoid.
- **Creator art packs**: transparent video, glowing and outlined text.
- **A faster own encoder**, then HEVC and AV1 ones.
- **Faster 4K without a graphics card**, and frames straight from the graphics card's decoder to its encoder.
- E-AC-3 enhanced coupling if people ask for it.

## Further plans

Bigger pieces for after 1.0. They take time and care, and will come step by step.

- **Blender for assets**: making titles, backgrounds, lower thirds and other assets in Blender, created and changed
  on the fly from inside Tiephoid and placed straight on the timeline.
- **Better captions from speech**: faster on the processor and on Linux. Tiephoid's own speech models may follow, one
  language at a time, made from public speech with an open licence and only when they are clearly good enough. Speech
  models stay optional, and everything is heard on your own PC.
- **AI features, privacy first**: help with editing later on. Tiephoid is open source, so this has to be designed
  with care: your media, voices and keys stay yours, nothing leaves your PC unless you choose it, and no
  personal data is ever collected.

## Done

- **More formats, steadier playback** (v1.0.3): right pictures after a jump in open-GOP H.264, playback and exports that carry on
  when the graphics card's decoder stops, and older formats read by Tiephoid itself: MPEG-2, VP8, Motion JPEG, HE-AAC and
  Apple Lossless sound, AVI files.
- **Smoother playback, and transcript lines that keep their speaker** (v1.0.2): every picture of a 60 fps video is shown,
  a line can have a name of its own, the Transcript shows where the playhead is, and Tiephoid says when a newer version
  is out without ever updating by itself.
- **Captions from speech, and ready to post** (v1.0.1): Whisper speech models picked in the Transcript panel and run by
  Tiephoid's own engine, a post document for YouTube, TikTok, Instagram and Facebook, everything dragged to the timeline
  showing where it will land, and tools that go back to Select.
- **Version 1.0, the first stable release**: the common tools on the timeline bar beside the time, keys on the left
  hand (Q W E R T / A S D F G H / 1 2 3 4), a flat look, a how-to behind every **?**, clear red close boxes, every
  video's audio tracks set as it comes in, and a Linux download.
- **Workspaces and smoother tracking** (v0.4.0): a workspace for each kind of work, fields in sections, a tracking
  range with a scrubber that keeps to it, framings that glide in and out, and the export format picked for each PC.
- **Ready for Shorts, Reels and TikTok** (v0.3.0): captions and titles in a vertical export stay clear of what the apps
  draw over the picture; the safe-zone guide shows where.
- **Auto transitions** per kind of cut, each with its own sound level, random but the same every time
  (seeded per project); razor and split cuts stay plain. Subtle cue sounds: page slide, rub, blow, suck.
- **Tracking for shorts** (v0.2.1): points and several subjects, Zoom / vertical follow with push-in, Switch here,
  corrections, multi-core coarse search, subjects kept across Razor / Split; framing only on the tracking preview.
- **Tracking preview**: what a vertical crop or a zoom around the subject keeps, and how far it moves.
- **Subject tracking panel**: pick the subject with a box on its own preview, see the tracked path and how sure the
  tracker was, set how smoothly overlays, masks, vertical reframing and titles follow it.
- **Compound clips**, titles that follow a subject, adjustment layers graded as one picture; Speed, Keyframe and
  Crop tools; Finish as a dialog.
- **More formats read by Tiephoid itself**: 10-bit, 4:2:2 and 4:4:4 H.264, every HEVC range extension (4:2:2, 4:4:4, up to
  16-bit), AV1 film grain and superres, all checked bit for bit against the official test streams.
- **Interlaced H.264** (1080i from camcorders and TV): field pictures and MBAFF, decoded by Tiephoid itself and
  checked bit for bit against the official test streams.
- **Speed ramps, reworked**: drawn like volume zones; the timeline stretches where a ramp plays, so nothing moves
  under the pointer, and titles, areas, captions and B-roll stay on their footage.
- **Tools for the left hand**: a key for every tool and a tidier Tools panel and menus (the keys moved again in 1.0).
- **Safer**: deleting anything that can't be undone asks first; big imports read in the background.
- **Editing tools**: cut fillers, edit by text, music lowered under voices, beat markers, colour match, hum and
  click removal, multicam, reframe for vertical, tracking, adjustment layers, intro / outro templates, platform
  export presets with loudness.
- **Working together**: saves that never overwrite each other (merged when you changed different things), who
  is on which episode, work orders and notes for the team.
- **Libraries**, **an installer**, **every panel comfortable anywhere**, a reworked title designer.
- **Stabilization and scene detection**; **Tiephoid's own H.264 encoder**.
- **Formats read by Tiephoid itself**: Opus, Vorbis, AC-3, E-AC-3, MP2, VP9, HEVC in transport streams.
- **Smooth playback without a graphics card**, real graphics-card decoding, and export effects on the card.

See [what you can do](README.md#what-you-can-do) and [what's in each version](CHANGELOG.md).
