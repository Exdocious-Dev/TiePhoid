#!/bin/sh
# Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
# SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
#
# Starts Tiephoid after checking the few things Linux checks before a program
# even starts (where Tiephoid itself could not show a message): a glibc system,
# a new enough glibc, and a desktop to open the window on. Everything else
# (no sound, no graphics card, no libX11) Tiephoid reports by itself.
# Plain POSIX sh: runs on every Linux.

here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
bin="$here/tiephoid"
# The oldest glibc this build runs on (filled in when the package is made).
need="@GLIBC_FLOOR@"

say() {
    # A dialog when started from a file manager, the terminal otherwise.
    if [ -z "$TERM" ] || [ ! -t 2 ]; then
        zenity --error --title=Tiephoid --text "$1" 2>/dev/null \
            || kdialog --title Tiephoid --error "$1" 2>/dev/null \
            || notify-send Tiephoid "$1" 2>/dev/null
    fi
    printf 'Tiephoid: %s\n' "$1" >&2
}

if [ ! -x "$bin" ]; then
    say "The program file (tiephoid) is missing or not executable beside this script. Unpack the whole download again."
    exit 1
fi

if [ -e /etc/NIXOS ]; then
    say "NixOS doesn't run downloaded Linux programs by default. Add programs.nix-ld.enable = true; to your configuration, or start Tiephoid with: steam-run $bin"
    exit 1
fi

if ls /lib/ld-musl-* >/dev/null 2>&1 && ! getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
    say "Tiephoid needs a glibc-based Linux (this one uses musl, e.g. Alpine). On Alpine you can try: apk add gcompat"
    exit 1
fi

have=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed 's/^glibc //')
if [ -n "$have" ] && [ "$need" != "@GLIBC_FLOOR@" ]; then
    # Older than needed when it sorts first and differs.
    low=$(printf '%s\n%s\n' "$have" "$need" | sort -t. -k1,1n -k2,2n | head -n 1)
    if [ "$low" = "$have" ] && [ "$have" != "$need" ]; then
        say "Your Linux is older than this Tiephoid supports (it needs glibc $need, this system has $have). Please update your system, or use a newer distribution."
        exit 1
    fi
fi

if [ -z "$DISPLAY" ] && [ -z "$WAYLAND_DISPLAY" ] && [ "$#" -eq 0 ]; then
    say "Tiephoid needs a desktop to show its window. Start it from your desktop session, not a plain text console or SSH."
    exit 1
fi

exec "$bin" "$@"
