# Tiephoid roadmap

What's coming, roughly in order. Tiephoid is written from scratch: every format, effect and tool is its own code.

## Next

1. **Linux**: hardware decoding (the graphics card's decoders are found; decoding through them next), release
   builds that start on older Linux systems.
2. **Working together, tried for real**: two PCs on a shared drive; then seeing others' edits as they happen.
3. **Better speech-to-text**: more accurate captions, faster recognition, more languages.

## Later

- **Interlaced H.264** (1080i camcorder files) and 10-bit H.264 / more HEVC formats in Tiephoid's own decoders.
- **Compound clips and adjustment layers**; titles that follow a subject.
- **Faster VP9** on several cores, and E-AC-3 enhanced coupling if people ask for it.
- **Creator art packs**: transparent ProRes 4444 video, glowing and outlined text, a 9:16 safe-zone guide
  (transparent WebM video works now).
- **A faster own encoder**, then HEVC and AV1 ones.
- **Faster 4K without a graphics card.**
- **Frames straight from the graphics card's decoder to its encoder** (no trips through the CPU), and effects on
  the card in the preview too.

## Done

- **Editing tools**: cut fillers, edit by text, music lowered under voices, beat markers, speed ramps, colour
  match, hum and click removal, multicam, reframe for vertical, tracking, intro / outro templates, platform
  export presets with loudness.
- **More formats read by Tiephoid itself**: MP2 sound, HEVC in transport streams, more of H.264 (long-term
  references, frame-number gaps).
- **Working together**: saves that never overwrite each other (merged when you changed different things), who
  is on which episode, work orders and notes for the team.
- **Libraries**: global and office libraries for music, sounds, pictures and titles, with who added each and notes.
- **An installer** with the terms to accept: portable, install, update or repair.
- **Every panel comfortable anywhere** in the layout; the title designer reworked (undo, handles, layers).
- **Stabilization and scene detection**: shake (sideways, up and down, turning, zooming) and rolling-shutter
  skew steadied; scene cuts marked.
- **Tiephoid's own H.264 encoder**: exports need nothing from Windows. It is used wherever there is no hardware
  encoder (the graphics card's stays the fast path), at about the quality of Windows' own and with every High
  profile tool.
- **Formats read by Tiephoid itself**: Opus, Vorbis, AC-3, E-AC-3 (Dolby Digital Plus) and VP9 sound and video no
  longer go through Windows.
- **Smooth playback without a graphics card**: busy 1080p60 video plays smoothly in H.264, HEVC and AV1.
- **Decoding on the graphics card for real**: 4K plays at 170-190 frames a second, 4K exports at about 60.
- **Export effects on the graphics card**: busy 4K edits export about 10 times faster, the same picture exactly.

See the [features](README.md#-features) and [what's in each version](CHANGELOG.md).
