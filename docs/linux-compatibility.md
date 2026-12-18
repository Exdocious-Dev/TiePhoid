# Linux: running with nothing installed

Goal: Tiephoid is one download that runs on any desktop Linux with nothing to
install (same rule as Windows, where the C runtime is built into the .exe).
This note lists where the current Linux build falls short, what can fix each
case, and what the user should be told when a case can't be fixed.

## Status (18 Dec 2026)

- **The download is a `.tar.gz`**: `tiephoid-<version>-linux-x86_64.tar.gz` with the program,
  `start-tiephoid.sh`, `README-LINUX.txt`, `LICENSE` and `NOTICE.md`, made by
  `packaging/linux/make-tarball.sh` (on Linux, from the repository root; same archive for the same
  binary). Built on Ubuntu 20.04 it needs **glibc 2.30** (built on 22.04: 2.34). The script reads the
  floor from the binary and writes it into the launcher and the readme. Made two ways:
  - CI's `linux-release-old` job (Ubuntu 20.04 container);
  - on the dev PC, a WSL `Ubuntu-20.04` distro (Canonical's 20.04 cloud root image, imported with
    `wsl --import`, since WSL's own list no longer has 20.04), with build-essential, git and rustup:
    `CARGO_TARGET_DIR=$HOME/tiephoid-target sh packaging/linux/make-tarball.sh $HOME/tiephoid-dist`
    from the repository under /mnt/c. Tried on Ubuntu 20.04 and 22.04.
- **`start-tiephoid.sh`** (plain POSIX sh) checks what Linux checks before a program starts, where
  Tiephoid can't show a message itself: NixOS, musl, glibc too old, no desktop (command-line switches
  still run without one). Each case gets one short message (a zenity / kdialog / notify-send dialog
  when there's no terminal). Tried in WSL: each case exits 1 with its message; `--probe` through it works.
- Done since the November tests: libX11 loaded with `dlopen` (fix 2), startup errors in a dialog
  (fix 3), `_NET_WM_PID` + `WM_CLIENT_MACHINE`, SIGTERM saves and removes `session.lock`, piped
  output ending quietly (SIGPIPE default; `--probe | head` exits 141, no crash.log).
- An AppImage is not made: its standard runtime (MIT) would ship inside the file. The tar.gz needs
  nothing more: the program is one file and Help > About > Install adds the menu entry and icon.
- Left: a real-hardware
  check (live USB of Ubuntu / Fedora: sound, speed, window manager); fixes 4-7 below.

## Test results (WSL2 Ubuntu 22.04, 18 Nov 2026)

Built and run in WSL2 + WSLg on Ubuntu 22.04.5 (glibc 2.35), Rust 1.100.0,
`CARGO_TARGET_DIR` outside the repo so the Windows `target/` was not touched.

**Works**
- `cargo build --release`: clean, no warnings, 58 s. Binary 16.6 MB.
- Starts on a **clean** WSL Ubuntu with nothing added: `libX11.so.6` (and
  libxcb, libGL) are already in the base image; `libasound.so.2` is not.
- Window opens through WSLg, the AV1 sample imports, all 6 named audio streams
  show in the Inspector, timeline / mixer / status bar ("CPU render", UI 1x) draw
  correctly. 24 MB RSS, about 6% CPU idle.
- Sound: with `libasound2` + `libasound2-plugins` (routed to WSLg's PulseAudio),
  playback shows up as a live stream "ALSA plug-in [tiephoid]", 48 kHz s16 stereo.
- Decoders: H.264 sample, all 4,330 pictures (10.3 ms each); AV1 23 key frames;
  AAC audio; MP3 loudness (-14.40 LUFS). `--hw-decode` correctly says "not
  available on this platform yet".
- `cargo test --release`: 201 passed, 6 ignored, **1 failed** (below).

**Hard needs of the binary** (`readelf -d`): `libX11.so.6`, `libgcc_s.so.1`,
`libm.so.6`, `libc.so.6`. Highest glibc symbol: **GLIBC_2.34**. Built on 22.04,
it won't start on anything older than about late 2021 (Ubuntu 21.10, Debian 12,
Fedora 35, RHEL 9). The 2.34 symbols are `__libc_start_main`, `dlopen`/`dlsym`
and `pthread_*`; glibc 2.34 merged libpthread and libdl into libc, so any build
on 2.34+ gets them. Building on Ubuntu 20.04 (glibc 2.31) moves the floor back
(fix 1).

**Found**
1. **Preferences text cut off in the inline popups (Linux).**
   `app::tests::ui_is_usable_at_every_size` fails: "Custom" (Quiet times profile
   dropdown, prefs page 6) and "Last used folder" (Export "Save to", page 4) are
   cut off at every window size. Since `5830e29` ("Popups as their own windows")
   only Windows uses popup windows; Linux keeps the inline ones
   (`platform::popup_windows()`), so this path is now Linux-only. It should
   reproduce on Windows with `TIEPHOID_INLINE_POPUPS=1` (not yet run on Windows).
2. **Panic on a closed stdout.** `tiephoid --probe file | head -4` panics with
   "failed printing to stdout: Broken pipe" and writes `crash.log`. Harmless for the
   GUI, but command-line output should ignore `BrokenPipe` (use `writeln!` and drop
   the error, or exit quietly).
3. **No `_NET_WM_PID` on the window.** `xdotool search --pid` can't find it;
   some window managers and task switchers use this to group windows and offer
   "force quit". Set `_NET_WM_PID` (and `WM_CLIENT_MACHINE`) in `x11.rs`.
4. **`session.lock` stays after the process is killed** (SIGTERM). Worth checking
   what the next start does with it, and handling SIGTERM (logout / shutdown
   sends it) by saving and removing the lock like a normal close.
5. Not yet tested: what the UI shows when `libasound.so.2` is missing and the
   user presses play (the first run had no libasound but playback was not
   started).

WSL notes: WSLg adds its own title bar above Tiephoid's (a WSLg thing, not ours).
Reading files from `/mnt/c` is slow (`--probe` on a 14 MB file took 7.9 s), so
time media from the Linux disk.

## What the Linux build needs today

| Need | How it's used now | If missing |
|---|---|---|
| glibc (the C library) | every normal Rust program links it | Program never starts. Error comes from Linux, not from us |
| glibc **version** | the build machine's version becomes the minimum (2.34 when built on Ubuntu 22.04) | Program never starts: "version `GLIBC_2.xx' not found" |
| `libX11.so.6` | linked at build time (`src/platform/x11.rs:106`, `#[link(name = "X11")]`) | Program never starts: "error while loading shared libraries" |
| An X11 display (X11 or XWayland) | `XOpenDisplay` (`x11.rs:230`) | Prints "cannot open X display" to the terminal and exits. Nothing visible if started from a file manager |
| `libasound.so.2` (ALSA) | loaded at run time with `dlopen` (`audio_out.rs:260`) | App runs; playback records the error in `failed` (`app/audio.rs:266`). Already the right design |

The first three fail **before `main()` runs**: the Linux loader refuses the
program, so no code of ours can show a message. That is the key constraint.
These cases can only be fixed by changing how the binary is built or linked,
or by putting a small launcher in front of it.

## Who is cut off, and how common it is

Checked November 2026:

- **Mainstream desktops** (Ubuntu, Mint, Debian, Fedora, Arch, openSUSE, Pop!_OS,
  SteamOS, ...): fine. libX11 and ALSA come with the desktop. GNOME 50 and KDE
  are Wayland sessions, but both ship XWayland, so X11 apps open normally.
- **Distros older than the build machine**: cut off by the glibc version. This is
  the case that matters for "unknown Linux version".
- **Alpine, Void-musl, Chimera (musl instead of glibc)**: cut off. A glibc program
  fails with a misleading "not found". The `gcompat` package only sometimes helps.
- **NixOS**: cut off. It won't run generic Linux programs unless the user turns on
  `programs.nix-ld.enable = true;` (and lists the libraries).
- **Wayland without XWayland** (e.g. a minimal Sway setup): no window can open.

## Fixes, best first

1. **Set the glibc floor on purpose (cheap, do first).**
   Build Linux releases on an old distro, e.g. Ubuntu 20.04 (glibc 2.31,
   covers 2020-and-newer distros), in a container or a WSL distro used only for
   building. Check the result with
   `objdump -T tiephoid | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1`.
   Put that version in the system requirements.

2. **Stop linking libX11 at build time (cheap).**
   Load `libX11.so.6` with `dlopen`, like ALSA already is. Then a missing libX11
   becomes an error we can report, instead of the loader killing us silently.

3. **Show startup errors where the user can see them (cheap).**
   On Linux, `main.rs`'s message function only `println!`s. If there is no
   terminal (double-clicked from a file manager), the user sees nothing. Try in
   order: `zenity --error`, `kdialog --error`, `notify-send`, then stderr. These
   are only used to *report* an error, never needed for normal running.

4. **Speak the X11 protocol directly (bigger; fits the zero-dependency rule).**
   The X11 protocol is a published spec over a Unix socket. The calls used in
   `x11.rs` (about 30: window, events, PutImage, atoms, properties, keyboard
   mapping) can be written as our own requests, removing libX11 completely.

5. **Native Wayland (bigger).**
   Wayland is also a published wire protocol (core + `xdg-shell` + `wl_shm` for
   our software framebuffer). That covers desktops without XWayland and is where
   Linux desktops are heading. Tiephoid draws its own UI, so client-side window
   decorations fit naturally.

6. **Sound without libasound (bigger, optional).**
   PulseAudio's native protocol over `$XDG_RUNTIME_DIR/pulse/native` is also
   served by PipeWire, so it covers almost every desktop. Keep ALSA `dlopen` as
   the fallback.

7. **Fully static build for musl and NixOS (only after 4-6).**
   With 4-6 done, a static `x86_64-unknown-linux-musl` build needs no system
   libraries at all and runs on Alpine, NixOS and any glibc version. **Trade-off:**
   a static binary can't `dlopen`, so it can't use GPU drivers (GLX/OpenGL,
   VA-API on the roadmap). Options: a static "universal" build with CPU-only
   decoding next to the normal glibc build, or the normal build tries GPU and a
   static build is offered for musl and NixOS.

### Should the editor install what's missing itself?

**No.** Package names and package managers differ per distro, installing needs an
admin password, and it breaks the "nothing to install" promise. Remove the
dependency instead (fixes 2, 4-7). For cases a glibc build can't handle, an
optional `tiephoid.sh` launcher (plain POSIX `sh`, runs everywhere) can detect
the problem *before* starting the binary and say what to do:

- musl: `ls /lib/ld-musl-* 2>/dev/null`
- NixOS: `[ -e /etc/NIXOS ]`
- glibc too old: compare `getconf GNU_LIBC_VERSION` with the build's floor
- no display: `[ -z "$DISPLAY" ] && [ -z "$WAYLAND_DISPLAY" ]`

## What to tell the user

Keep it short and friendly. Each message says what happened, whether their work
is safe, and one thing to do.

**System requirements (download page / README):**
> Tiephoid for Linux runs on 64-bit desktop Linux from 2020 onwards (Ubuntu 20.04,
> Debian 11, Fedora 32 or newer) with nothing to install. Works on X11 and Wayland
> desktops (GNOME, KDE and others). Not yet supported out of the box: Alpine and
> other musl-based systems, and NixOS (see below).

**Launcher / startup messages:**

- glibc too old:
  > Your Linux version is older than Tiephoid supports (needs glibc 2.31, you have
  > 2.27). Please update your system, or use a newer distribution.
- musl (Alpine etc.):
  > Tiephoid needs a glibc-based Linux. On Alpine you can try `apk add gcompat`;
  > a version that runs everywhere is planned.
- NixOS:
  > NixOS doesn't run downloaded Linux programs by default. Add
  > `programs.nix-ld.enable = true;` to your configuration, or start Tiephoid with
  > `steam-run ./tiephoid`.
- No display:
  > Tiephoid needs a desktop to show its window. Start it from your desktop
  > session, not a plain text console or SSH.
- No libX11 (after fix 2):
  > Your desktop is missing X11 support (libX11), which Tiephoid uses to open its
  > window. Install your distribution's "libX11" package.

**In-app notices (app is running; never block, never a pop-up storm):**

- No sound (ALSA missing or the device fails to open): one status-bar line,
  > Sound is unavailable on this system. Editing and export still work.

  Check that `failed` from `app/audio.rs` ends up as a plain line like this, not
  the raw `snd_pcm_open failed`.
- No GPU path (later, GLX/VA-API): say nothing. Falling back to our own decoder is
  normal. At most a line in About > System info.

## How to test

- WSL2 + WSLg (Ubuntu) is good for building, `cargo test`, the decoders and the
  basic X11 window. Not representative for sound, speed or window-manager
  behaviour. Decode benchmarks on Linux must write to `/dev/null`, **not** `NUL`
  (on Linux `NUL` is an ordinary file name).
- Real check: a live USB of Ubuntu and Fedora on real hardware.
- Edge cases: an Alpine container (musl), an old distro (glibc floor), NixOS
  without nix-ld, and a Sway session without XWayland.
