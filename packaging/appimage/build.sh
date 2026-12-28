#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Build Blendhub-VERSION-ARCH.AppImage with quick-sharun (pkgforge-dev's
# Anylinux-AppImages), the same way as Transmogrify's. It bundles every
# library Blendhub uses, glibc and its dynamic loader included, so the
# AppImage doesn't depend on the host's C library and runs on old and new
# distributions alike.
#
#   packaging/appimage/build.sh [OUTDIR]
#
# Run it as root in an Arch Linux container with the build dependencies
# installed (see the appimage job in .github/workflows/packages.yml): it
# installs Blendhub into /usr first, because quick-sharun collects files from
# the system.
set -eu
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
OUT=${1:-$ROOT/target/appimage}
ARCH=$(uname -m)
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n1)
WORK="$ROOT/target/appimage-work"
ID=io.github.nykouu.Blendhub
# A pinned revision; quick-sharun pins the tools it downloads by checksum.
QS_REV=1a5594c7f47ec5cb46ce70f6e11b5c5781f17f5f

make -C "$ROOT" install PREFIX=/usr

rm -rf "$WORK"
mkdir -p "$WORK" "$OUT"
cd "$WORK"
TOOLS="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$QS_REV/useful-tools"
# GitHub's file server sometimes answers with an error for a moment, so try a few times.
fetch() { wget -q --tries=5 --waitretry=10 --retry-connrefused --retry-on-http-error=429,500,502,503,504 -O "$1" "$2"; }
fetch quick-sharun "$TOOLS/quick-sharun.sh"
fetch get-debloated-pkgs "$TOOLS/get-debloated-pkgs.sh"
chmod +x quick-sharun get-debloated-pkgs
# Slimmed-down Mesa (no 165 MB LLVM), ICU and GTK from the same project.
./get-debloated-pkgs --add-common --prefer-nano

export ICON=/usr/share/icons/hicolor/256x256/apps/$ID.png
export DESKTOP=/usr/share/applications/$ID.desktop
export OUTPATH="$OUT"
export OUTNAME="Blendhub-$VERSION-$ARCH.AppImage"
./quick-sharun /usr/bin/blendhub
# The translations, and where to find them: started through the bundled
# loader, the program's own folder is not where they are.
for mo in /usr/share/locale/*/LC_MESSAGES/blendhub.mo; do
    lang=${mo#/usr/share/locale/}
    install -Dm644 "$mo" "AppDir/share/locale/$lang"
done
echo 'BLENDHUB_LOCALEDIR=${SHARUN_DIR}/share/locale' >> AppDir/.env
./quick-sharun --make-appimage
# Starts it under a virtual display and fails the build if it crashes.
./quick-sharun --test "$OUT/$OUTNAME"
echo "Built $OUT/$OUTNAME"
