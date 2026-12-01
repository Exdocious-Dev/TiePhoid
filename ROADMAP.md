# Tiephoid roadmap

What's coming, roughly in order. Tiephoid is written from scratch: every format, effect and tool is its own code.

## Next

1. **Fixes from testing**: pictures in the title designer, overlays and right-click menus always on top,
   naming chapters, sounds in titles.
2. **Timeline areas** with handles shown while Ctrl is held, Alt+click to inspect them.
3. **Seeing styles while changing them**: captions and colour keep their example in view.
4. **Every panel comfortable anywhere** in the layout.
5. **Libraries**: global and office libraries for music, titles and pictures, with who added each and notes.
6. **Working together**: work folders per user, more than one person on an office at a time.
7. **An installer** with the terms to accept.
8. **Linux**: hardware decoding (drawing on the graphics card, dropping files, audio devices and popup
   windows are in).
9. **Better speech-to-text**: more accurate captions, faster recognition, more languages.

## Later

- **Faster VP9** on several cores, and E-AC-3 enhanced coupling if people ask for it.
- **Creator art packs**: transparent ProRes 4444 video, glowing and outlined text, a 9:16 safe-zone guide
  (transparent WebM video works now).
- **A faster own encoder**, then HEVC and AV1 ones.
- **Faster 4K without a graphics card.**
- **Frames straight from the graphics card's decoder to its encoder** (no trips through the CPU), and effects on
  the card in the preview too.

## Done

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
