# Tiephoid roadmap

What's coming, roughly in order. Tiephoid is written from scratch: every format, effect and tool is its own code.

## Next

1. **Tidying and speed**: VP9 on several cores, quick code clean-ups.
2. **The last rare H.264 kinds**: lossless 4:2:0 / 4:2:2, 11 to 14-bit, RGB.
3. **Tracking, finishing touches**: optional Mask.rot for box/ellipse (path masks and titles already turn).
4. **Linux**: hardware decoding.
5. **Working together, tried for real**: two PCs on a shared drive; then seeing others' edits as they happen.

## Later

- **Extensions, next steps**: signed extensions, and a box for installed ones on Linux.
- **Better speech-to-text**: more accurate captions and fillers, once there's more correctly transcribed training
  speech.
- **Creator art packs**: transparent ProRes 4444 video, glowing and outlined text, a 9:16 safe-zone guide.
- **A faster own encoder**, then HEVC and AV1 ones.
- **Faster 4K without a graphics card**, and frames straight from the graphics card's decoder to its encoder.
- E-AC-3 enhanced coupling if people ask for it.

## Done

- **Extensions**: connect an assistant program on your PC, talk with it in the Assistant panel, and apply the edits it
  suggests (or don't). Installed extensions run boxed in, without seeing your files.
- **Workspaces and smoother tracking** (v0.4.0): a workspace for each kind of work, fields in sections, a tracking
  range with a scrubber that keeps to it, framings that glide in and out, and the export format picked for each PC.
- **Ready for Shorts, Reels and TikTok** (v0.3.0): captions and titles in a vertical export stay clear of what the apps
  draw over the picture; the safe-zone guide shows where.
- **Auto transitions** per kind of cut, each with its own sound level, random but the same every time
  (seeded per project); razor and split cuts stay plain. Subtle cue sounds: page slide, rub, blow, suck.
- **Tracking for shorts** (v0.2.1): points and several subjects, Zoom / vertical follow with push-in, Switch here (T),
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
- **Tools for the left hand**: A Select, R Razor, F Cut area, H Highlight, V Volume, W Slip; a tidier Tools panel
  and menus.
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
