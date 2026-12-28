Tiephoid for Linux (64-bit)
===========================

Nothing to install: unpack and run.

    tar xzf tiephoid-@VERSION@-linux-x86_64.tar.gz
    cd tiephoid-@VERSION@-linux-x86_64
    ./start-tiephoid.sh

start-tiephoid.sh checks that this Linux can run Tiephoid and says what to do
if not; ./tiephoid starts the program directly.

To add it to your applications menu (for you only, no password needed): in
Tiephoid, About > Install Tiephoid. That puts it in ~/.local/bin with a menu
entry, an icon and the .tieproj file type. Uninstall is in the same place and
keeps your projects.


Runs on
-------

64-bit desktop Linux with glibc @GLIBC_FLOOR@ or newer, on X11 or Wayland
(through XWayland, which GNOME, KDE and the other big desktops include).

Uses what every desktop already has:
  - libX11 (the window). Missing: Tiephoid says so; install your
    distribution's libX11 package.
  - ALSA, libasound.so.2 (sound). Missing: everything works except playback
    sound; install libasound2 (Debian / Ubuntu) or alsa-lib (Fedora, Arch).
  - OpenGL (drawing). Missing: Tiephoid draws on the processor instead.

Not yet supported out of the box: musl-based systems (Alpine) and NixOS
(start-tiephoid.sh explains the workarounds).


Where things are kept
---------------------

  Settings      ~/.config/tiephoid (run portable: a Data folder beside the program)
  Projects      .tieproj files you save (plain text, never encrypted)
  Speech model  optional, for captions from speech; none comes with Tiephoid.
                Pick a language and a Whisper size in the Transcript panel:
                it is downloaded, checked and kept in
                ~/.config/tiephoid/models


Licence
-------

Tiephoid is free software under the GNU General Public License version 3 or
later, with additional terms (LICENSE and NOTICE.md in this folder). It comes
with no warranty. Copyright (C) 2026 Exdocious.
