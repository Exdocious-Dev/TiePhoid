# Tiephoid roadmap

What's coming, roughly in order. Tiephoid is written from scratch: every format, effect and tool is its own code.

## Next

1. **Tools, the rest of the clean-up**: a Speed tool (draw and shape speed ramps like volume zones), a Keyframe
   tool and a Crop / position tool on the preview; Finish as a dialog that also trims music running past the end.
2. **Subject tracking panel**: pick the subject with a box on its own preview, see the tracked path and how sure
   the tracker is, and set how smoothly things follow it (masks, overlays, vertical reframing, later titles).
3. **More formats in Tiephoid's own decoders**: 10-bit and 4:2:2 H.264, more HEVC formats (4:2:2, 4:4:4, 12-bit),
   the AV1 tools no sample has used yet.
4. **Linux**: hardware decoding, and release builds that start on older Linux systems.
5. **Working together, tried for real**: two PCs on a shared drive; then seeing others' edits as they happen.

## Later

- **Better speech-to-text**: more accurate captions and fillers, once there's more correctly transcribed training
  speech.
- **Compound clips**; titles that follow a subject; adjustment layers graded as one picture.
- **Faster VP9** on several cores, and E-AC-3 enhanced coupling if people ask for it.
- **Creator art packs**: transparent ProRes 4444 video, glowing and outlined text, a 9:16 safe-zone guide.
- **A faster own encoder**, then HEVC and AV1 ones.
- **Faster 4K without a graphics card**, and frames straight from the graphics card's decoder to its encoder.

## Done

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

See the [features](README.md#-features) and [what's in each version](CHANGELOG.md).
