#!/bin/sh
# Tiephoid - a video editor for creators. Copyright (C) 2026 Exdocious.
# SPDX-License-Identifier: GPL-3.0-or-later (with the additional terms in NOTICE.md)
#
# Makes the Linux download: tiephoid-<version>-linux-x86_64.tar.gz with the
# program, start-tiephoid.sh, README-LINUX.txt, LICENSE and NOTICE.md.
#
#   packaging/linux/make-tarball.sh [out-dir]
#
# Run on Linux from the repository root. Builds with `cargo build --release
# --locked` (set CARGO_TARGET_DIR to build elsewhere) unless TIEPHOID_BIN
# names a binary already built. The oldest glibc the binary needs is read from
# it and written into the launcher and the readme. The archive is the same for
# the same binary (fixed owner, order and times).
set -eu

out=${1:-dist}
ver=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$ver" ] || { echo "make-tarball: run from the repository root (no version in Cargo.toml)" >&2; exit 1; }

if [ -n "${TIEPHOID_BIN:-}" ]; then
    bin=$TIEPHOID_BIN
else
    cargo build --release --locked
    bin=${CARGO_TARGET_DIR:-target}/release/tiephoid
fi
[ -x "$bin" ] || { echo "make-tarball: no program at $bin" >&2; exit 1; }

floor=$(objdump -T "$bin" | grep -o 'GLIBC_[0-9.]*' | sed 's/GLIBC_//' | sort -t. -k1,1n -k2,2n -u | tail -n 1)
[ -n "$floor" ] || { echo "make-tarball: could not read the glibc version from $bin" >&2; exit 1; }

name=tiephoid-$ver-linux-x86_64
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
dir=$stage/$name
mkdir -p "$dir"

install -m 755 "$bin" "$dir/tiephoid"
sed "s/@GLIBC_FLOOR@/$floor/g" packaging/linux/start-tiephoid.sh > "$dir/start-tiephoid.sh"
chmod 755 "$dir/start-tiephoid.sh"
sed -e "s/@GLIBC_FLOOR@/$floor/g" -e "s/@VERSION@/$ver/g" packaging/linux/README-LINUX.txt > "$dir/README-LINUX.txt"
cp LICENSE NOTICE.md "$dir/"
chmod 644 "$dir/README-LINUX.txt" "$dir/LICENSE" "$dir/NOTICE.md"

mkdir -p "$out"
# The time of the last commit, so the same source makes the same archive.
when=$(git log -1 --format=%ct 2>/dev/null || date +%s)
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$when" \
    -C "$stage" -cf - "$name" | gzip -9n > "$out/$name.tar.gz"
( cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256" )

echo "$out/$name.tar.gz (needs glibc $floor)"
cat "$out/$name.tar.gz.sha256"
