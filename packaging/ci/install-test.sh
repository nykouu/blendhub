#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# Install the package built for this system from DIR and check that it runs:
#   packaging/ci/install-test.sh DIR
# Run as root in a fresh container of the target system (the Packages
# workflow does this for each distribution). The program must find all of its
# libraries, answer --version, bring its translations, and start.
set -eu
DIR=${1:?usage: $0 DIR}
. /etc/os-release
echo "== $PRETTY_NAME"
case " $ID ${ID_LIKE:-} " in
    *" arch "*)
        pacman -Syu --noconfirm
        pacman -U --noconfirm "$DIR"/*.pkg.tar.zst
        pacman -S --noconfirm --needed xorg-server-xvfb ;;
    *" debian "*|*" ubuntu "*)
        export DEBIAN_FRONTEND=noninteractive
        apt-get update
        apt-get install -y "$(realpath "$DIR"/*.deb)"
        apt-get install -y --no-install-recommends xvfb ;;
    *" fedora "*)
        dnf install -y "$DIR"/*.rpm
        dnf install -y xorg-x11-server-Xvfb ;;
    *" suse "*|*" opensuse "*)
        # openSUSE's download server often times out; it recovers in minutes.
        for try in 1 2 3 4 5 6; do
            zypper --non-interactive refresh && break
            echo "try $try failed; waiting"
            sleep 90
        done
        zypper --non-interactive --no-gpg-checks install --force-resolution --allow-unsigned-rpm "$DIR"/*.rpm
        zypper --non-interactive install xorg-x11-server-Xvfb ;;
    *) echo "no installer for $ID" >&2; exit 1 ;;
esac
path=$(command -v blendhub)
if ldd "$path" | grep "not found"; then
    echo "libraries missing" >&2
    exit 1
fi
blendhub --version
if [ -f /usr/share/locale/es/LC_MESSAGES/blendhub.mo ]; then
    ls /usr/share/locale/*/LC_MESSAGES/blendhub.mo
elif grep -qs 'path-exclude=/usr/share/locale' /etc/dpkg/dpkg.cfg.d/*; then
    # (Debian's and Ubuntu's container images leave out every translation)
    dpkg -L blendhub | grep 'LC_MESSAGES/blendhub.mo$' || { echo "the package has no translations" >&2; exit 1; }
else
    echo "translations missing" >&2
    exit 1
fi
# Still running when the timeout stopped it (124) means it started.
Xvfb :99 -screen 0 1280x800x24 > /dev/null 2>&1 &
sleep 2
code=0
HOME=$(mktemp -d) DISPLAY=:99 timeout 15 blendhub > log 2>&1 || code=$?
kill %1 2>/dev/null || true
cat log
[ "$code" = 124 ] || { echo "it did not keep running ($code)" >&2; exit 1; }
echo "== installed and runs"
