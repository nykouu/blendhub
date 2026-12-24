# Blendhub

Download, launch and manage Blender on Linux. A GTK4 and libadwaita app written in Rust.

**Status:** ready for a first release. Builds come from blender.org, Bforartists and UPBGE. Resources come from extensions.blender.org, Superhive, other repositories in Blender’s format, GitHub releases, shops such as Gumroad, and local files. Available in English, German, French, Spanish and Brazilian Portuguese.

Blendhub is not affiliated with the Blender Foundation.

## Run it

Needs Rust 1.92, GTK 4.12 and libadwaita 1.5, or newer.

| System | Packages |
| --- | --- |
| Arch | `sudo pacman -S --needed rust gcc pkgconf gtk4 libadwaita` |
| Fedora | `sudo dnf install cargo gcc pkgconf gtk4-devel libadwaita-devel` |
| Debian, Ubuntu | `sudo apt install gcc pkg-config gettext libgtk-4-dev libadwaita-1-dev`, and Rust from rustup.rs |

    cargo run --release

`gettext` (on Arch and Fedora usually there already) builds the translations; `cargo run` alone shows
English.

## Install it

Each release on https://github.com/nykouu/blendhub/releases has packages for Arch, Debian and Ubuntu,
Fedora, openSUSE, a Flatpak and an AppImage. To install from the project folder instead: `make`, then
`sudo make install`, which puts it in `/usr/local`; `make uninstall` removes it.
[`packaging/README.md`](packaging/README.md) says how the packages are made and released, and what the
Flatpak and the AppImage can and cannot do.

## Translations

The texts are in `po/`. `make pot` reads them from the sources into `po/blendhub.pot`; then
`msgmerge -U po/LANG.po po/blendhub.pot` updates a language, and a new language needs its code in
`po/LINGUAS`. The current translations were not checked by native speakers yet.

## Where builds come from

Releases and LTS releases come from download.blender.org. When it refuses programs (it answers with a
browser check at times) or cannot be reached, Blendhub reads the same folders from Blender's official
mirrors: ftp.nluug.nl, mirrors.ocf.berkeley.edu and mirror.clarkson.edu. A build from a mirror is checked
against the checksum list of blender.org or another mirror, never against the list of the mirror it came
from. Daily and experimental builds come from builder.blender.org.

Releases go back to Blender 2.40 (2005), the first with Linux builds for 64-bit PCs. Releases before
2.80 were made for the systems of their time and are marked as such: many need libraries that current
systems no longer have and will not start. Checksums before 2.79 are MD5 values, and some releases of
2.57–2.76 have no checksum list at all. Before 2.50, Blender keeps its settings in `~/.blender` whatever
the instance says.

## Forks

The Builds page's Forks tab offers the newest releases of Bforartists and UPBGE from their GitHub pages,
and UPBGE's newest weekly build. Both keep their settings apart for each instance like Blender does.
Bforartists keeps its normal settings in `~/.config/bforartists`.

## Where new versions come from

| Source | How |
| --- | --- |
| Repositories (extensions.blender.org, Superhive, others) | Their lists are read again every few hours, and with F5 |
| Local files and folders | The place a resource was added from is looked at again |
| GitHub | Releases are read every six hours. A release file is downloaded by itself and its checksum checked when GitHub has one. Without a file, the source archive is used |
| Shops such as Gumroad | Gumroad has no way for apps to ask for versions, so Get Update opens the product page. Blendhub adds the file when it arrives in the Downloads folder: for an hour after Get Update, or always with the Preferences switch. Only new versions of resources already in the library are taken. A GitHub project that publishes the versions can announce them |

## What is stored where

| Place | Content |
| --- | --- |
| `~/Blender/Builds` | Unpacked builds, each with a small `.json` file beside it |
| `~/Blender/Instances` | One folder for each instance: `instance.json` and its Blender settings |
| `~/Blender/Resources` | Every version of an add-on, theme or asset library that was ever used, as zips |
| `~/Blender/.downloads` | Unfinished downloads, so that they can continue |
| `~/Blender/Resources/repositories.json` | Connected repositories such as Superhive, without their tokens |
| `~/.config/blendhub/config.json` | Preferences, and files that always open with the same instance |
| `~/.cache/blendhub` | The last lists of releases and extensions, and the app icon |
| System keyring | Repository tokens. Without a keyring service, `~/.local/share/blendhub/tokens.json`, readable only by you |
| `~/.local/share/applications` | Only after a choice in the app: entries for Blendhub and for instances |

`~/Blender` is created with the first download. Set `BLENDHUB_LIBRARY` to use another folder.

When a change to an instance fails, `last-change.log` in its folder holds what Blender printed.

## Layout

| Part | Job |
| --- | --- |
| `crates/blendhub-core` | Builds, instances, resources and `.blend` file versions. No interface code |
| `crates/blendhub` | The app |
| `spikes/m1` | Tests of the Blender behavior the app relies on |
| `data` | Desktop entry, AppStream file, symbolic icon and store screenshots |
| `po` | Translations |
| `packaging` | Packages for each system, and the release scripts |
| `.github/workflows` | Tests on each push; packages on each change to them and for each release |

## License

GPL-3.0-or-later, see `COPYING`.
