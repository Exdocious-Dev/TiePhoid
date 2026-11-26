# Tiephoid roadmap

What's coming, roughly in order. Tiephoid is written from scratch: every format, effect and tool is its own code.

## Next

1. **Tiephoid's own video encoder** (H.264 first), so exports need nothing from Windows.
2. **Linux**: drawing on the graphics card, dropping files in, choosing audio devices, popups as their own
   windows.
3. **Stabilization and scene detection.**
4. **Better speech-to-text**: more accurate captions, faster recognition, more languages.

## Later

- **Faster VP9** on several cores, and E-AC-3 enhanced coupling if people ask for it.
- **Creator art packs**: transparent videos, glowing and outlined text, a 9:16 safe-zone guide.
- **Faster 4K without a graphics card.**
- **Frames straight from the graphics card's decoder to its encoder** (no trips through the CPU), and effects on
  the card in the preview too.

## Done

- **Formats read by Tiephoid itself**: Opus, Vorbis, AC-3, E-AC-3 (Dolby Digital Plus) and VP9 sound and video no
  longer go through Windows.
- **Smooth playback without a graphics card**: busy 1080p60 video plays smoothly in H.264, HEVC and AV1.
- **Decoding on the graphics card for real**: 4K plays at 170-190 frames a second, 4K exports at about 60.
- **Export effects on the graphics card**: busy 4K edits export about 10 times faster, the same picture exactly.

See the [features](README.md#-features) and [what's in each version](CHANGELOG.md).
