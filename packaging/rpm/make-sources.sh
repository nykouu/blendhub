#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Make the tarballs blendhub.spec builds from, in DIR (default: ~/rpmbuild/SOURCES):
#   blendhub-VERSION.tar.gz         the source tree at HEAD (git archive)
#   blendhub-VERSION-vendor.tar.xz  every crate dependency (cargo vendor), for offline builds
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$HOME/rpmbuild/SOURCES}
VERSION=$(sed -n 's/^Version: *//p' "$ROOT/packaging/rpm/blendhub.spec")
mkdir -p "$OUT"
cd "$ROOT"
git archive --format=tar.gz -o "$OUT/blendhub-$VERSION.tar.gz" --prefix="blendhub-$VERSION/" HEAD
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cargo vendor --quiet --locked --versioned-dirs "$tmp/vendor" >/dev/null
tar -C "$tmp" -cJf "$OUT/blendhub-$VERSION-vendor.tar.xz" vendor
ls "$OUT"
