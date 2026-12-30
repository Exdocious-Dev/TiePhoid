# Tiephoid on Linux

One download that runs on desktop Linux with nothing to install.

## What it needs

| Need | If it is missing |
|---|---|
| 64-bit Linux with **glibc 2.30** or newer (about 2020 on: Ubuntu 20.04, Debian 11, Fedora 32) | `start-tiephoid.sh` says so |
| A desktop with **X11**, or **Wayland with XWayland** (GNOME, KDE and the other big desktops) | Tiephoid says so |
| `libX11.so.6` (comes with the desktop) | Tiephoid says so: install your distribution's libX11 package |
| `libasound.so.2` (ALSA, for sound) | Everything but playback sound works |
| OpenGL | Tiephoid draws on the processor |

**Not supported as downloaded:** Alpine and other musl systems (`apk add gcompat` sometimes helps), and NixOS (turn on
`programs.nix-ld.enable`, or start it with `steam-run ./tiephoid`).

## The download

`tiephoid-<version>-linux-x86_64.tar.gz` holds the program, `start-tiephoid.sh`, `README-LINUX.txt`, `LICENSE` and
`NOTICE.md`. GitHub Actions builds it on Ubuntu 20.04 ([release.yml](../.github/workflows/release.yml)). To make it
yourself, run this on Linux from the repository root:

```sh
sh packaging/linux/make-tarball.sh dist
```

The glibc it needs follows the system it is built on (2.34 on Ubuntu 22.04); the script reads it from the program and
writes it into the launcher and the readme.

`start-tiephoid.sh` checks what Linux itself checks before a program starts (NixOS, musl, glibc too old, no desktop),
where Tiephoid can't show a message, and says what to do in one short line or dialog.

*About > Install Tiephoid* adds a menu entry, an icon and the `.tieproj` file type for the current user, without a password.

## Different from Windows

- Tiephoid's own decoders do the work on the processor. Decoding H.264, HEVC, VP9 and AV1 on the graphics card (VA-API) is being tested:
  start Tiephoid with `TIEPHOID_VA=1` to try it. It needs `libva2`, `libva-drm2` and the card's VA-API driver, and access to
  `/dev/dri` (on some systems: your account in the `render` group). Interlaced and 10-bit H.264, HEVC, VP9 and AV1 other than 4:2:0 in 8 or 10-bit, and video with transparency stay on the processor.
- The same switch makes exports on the graphics card, in H.264, HEVC or AV1. Tiephoid tries a few pictures first: a card that
  can't do it leaves H.264 to Tiephoid's own encoder. HEVC and AV1 exports need a card that encodes them.
- Captions from speech run on the processor (on Windows the graphics card can do it).
- WMA files can't be read (that still uses Windows).

## Still to do

- Decoding and exporting on the graphics card: tried on real AMD, Intel and NVIDIA systems, then on by default.
- A native Wayland window, and sound without ALSA.
- One build that also runs on musl systems and NixOS.
