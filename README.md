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

| Way | How |
| --- | --- |
| From the project folder | `make` and then `sudo make install`, which puts it in `/usr/local`. `make uninstall` removes it |
| Arch (AUR) | `build-aux/arch/PKGBUILD`, once a `v0.1.0` tag is on GitHub |
| Flatpak | `flatpak-builder --user --install build-dir build-aux/flatpak/io.github.nykouu.Blendhub.json` |
| Without installing | `make tarball` makes `target/blendhub-VERSION-linux-ARCH.tar.xz`. Unpack it anywhere and run `bin/blendhub`. It needs GTK and libadwaita from the system |

In the Flatpak, Blender runs on the computer itself, outside the sandbox, through `flatpak-spawn --host`.
That needs the `org.freedesktop.Flatpak` permission, which Flathub reviewers may question. The Flatpak can
also only tell that a Blender is open when it started that Blender itself, in its current run: after
Blendhub is closed and opened again, close any Blender it started before changing add-ons.

After `Cargo.lock` changes, run `python3 build-aux/flatpak/cargo-sources.py` so that the Flatpak can build
without the internet.

`blendhub FILE.blend` opens a file, and `blendhub --launch ID` opens an instance directly. The ID is
the name of its folder.

Tests need no internet connection:

    cargo test

The test that installs, updates and removes add-ons with a real Blender is skipped unless you name one:

    TEST_BLENDER=~/Blender/Builds/5.3.1 cargo test -p blendhub-core --test resources

Saved answers from GitHub can be checked the same way: put `magic.json`, `magic_uv.zip`, `photo.json` and
`photo.zip` (nutti/Magic-UV and SBCV/Blender-Addon-Photogrammetry-Importer) in a folder and set
`GITHUB_SAMPLES` to it.

## Translations

The texts are in `po/`. `make pot` reads them from the sources into `po/blendhub.pot`; then
`msgmerge -U po/LANG.po po/blendhub.pot` updates a language, and a new language needs its code in
`po/LINGUAS`. The current translations were not checked by native speakers yet.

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
| `build-aux` | Flatpak manifest and Arch PKGBUILD |

## License

GPL-3.0-or-later, see `COPYING`.
