# Packaging Blendhub

Laid out like Transmogrify's, Flamingo Files' and Flamingo Store's
`packaging/`, with the same scripts and workflow jobs.

| System | Package | Built on | Tested on |
|---|---|---|---|
| Arch Linux and derivatives | `.pkg.tar.zst` | Arch | Arch |
| Ubuntu 24.04+, Debian 13+ | `.deb` | Ubuntu 24.04 | Ubuntu 24.04, Debian 13, newest Ubuntu |
| Fedora 43+ | `.fc43.rpm` | Fedora 43 | Fedora 43, newest Fedora |
| openSUSE Tumbleweed | `.suse.rpm` | Tumbleweed | Tumbleweed |
| Anything with Flatpak | `.flatpak` | GNOME 50 runtime | builds only |
| Anything else with glibc | AppImage | Arch | Ubuntu 22.04 |

"Tested" means installed on a fresh system, asked for its version, and started
under a virtual display. Blender itself is not started there.

## Releasing

```sh
packaging/bump-version.sh 0.2.0 "One-line summary"
git commit -am "Release 0.2.0" && git push
```

Then publish a release with the new tag `v0.2.0` on GitHub's release page, or
push the tag. Either one runs `release.yml`: it checks that every file states
the same version, builds and tests every package, and adds them to the release
with `SHA256SUMS`. The release notes are `docs/releases/<version>.md` if it
exists, otherwise the one-line summary.

To try a change without releasing, push it to a branch or run **Packages**
from the Actions tab. The packages are then on the run's page.

## Building one by hand

Each `build.sh` takes `deps` (installs what the build needs, as root) or an
output folder:

```sh
packaging/arch/build.sh deps && packaging/arch/build.sh out    # Arch
packaging/deb/build.sh deps && packaging/deb/build.sh out      # Debian, Ubuntu
packaging/rpm/build.sh deps && packaging/rpm/build.sh out      # Fedora, openSUSE
flatpak-builder --user --install-deps-from=flathub --force-clean build-flatpak \
    packaging/flatpak/io.github.nykouu.Blendhub.json
packaging/ci/install-test.sh out                               # install and try it (root)
```

`make tarball` makes a folder that runs without installing, using the
system's GTK and libadwaita.

## Notes

- **Flatpak:** Blender runs on the computer itself, outside the sandbox,
  through `flatpak-spawn --host`. That needs the `org.freedesktop.Flatpak`
  permission, which Flathub reviewers may question. The Flatpak can only tell
  that a Blender is open when it started that Blender in its current run.
  It builds offline from `flatpak/cargo-sources.json`; after `Cargo.lock`
  changes, run `python3 packaging/flatpak/cargo-sources.py` (CI checks this).
- **AppImage:** Blender is started from inside it, so it gets the AppImage's
  environment. Blender brings its own libraries, so this should not matter,
  but tell us if a Blender started from the AppImage misbehaves where one
  started from a package does not.
- The `.deb` and `.rpm` are built by `make`, so they have the translations;
  Debian's and Ubuntu's container images leave translations out when
  installing, which the install test allows for.
