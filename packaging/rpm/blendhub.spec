# SPDX-License-Identifier: GPL-3.0-or-later
# Fedora and openSUSE. Builds offline from the source tarball and a tarball of
# vendored crates; packaging/rpm/make-sources.sh makes both.

Name:           blendhub
Version:        0.1.3
Release:        1%{?dist}
Summary:        Download, launch and manage Blender
# Blendhub is GPL-3.0-or-later; the vendored Rust crates are
# MIT/Apache-2.0/BSD/ISC/Zlib/Unicode.
License:        GPL-3.0-or-later
URL:            https://github.com/nykouu/blendhub
Source0:        %{name}-%{version}.tar.gz
Source1:        %{name}-%{version}-vendor.tar.xz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo >= 1.92
BuildRequires:  rust >= 1.92
BuildRequires:  gcc
BuildRequires:  make
BuildRequires:  gettext
BuildRequires:  pkgconfig(gtk4) >= 4.12
BuildRequires:  pkgconfig(libadwaita-1) >= 1.5
BuildRequires:  desktop-file-utils

Requires:       hicolor-icon-theme

%description
Blendhub keeps several versions of Blender side by side. Each instance has its
own settings and add-ons, so a change in one never breaks another. It
downloads builds from blender.org, Bforartists and UPBGE, and keeps add-ons,
themes and asset libraries from Blender Extensions, Superhive, other
repositories, GitHub, shops such as Gumroad, and local files in one library.

%prep
%autosetup -n %{name}-%{version} -a 1
mkdir -p .cargo
cat > .cargo/config.toml <<'CFG'
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "vendor"
CFG

%build
export RUSTFLAGS="%{?build_rustflags}"
make CARGOFLAGS="--locked --offline"

%install
make install DESTDIR=%{buildroot} PREFIX=%{_prefix} CARGOFLAGS="--locked --offline"
%find_lang %{name}

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/io.github.nykouu.Blendhub.desktop
%{buildroot}%{_bindir}/blendhub --version

%files -f %{name}.lang
%license COPYING
%doc README.md
%{_bindir}/blendhub
%{_datadir}/applications/io.github.nykouu.Blendhub.desktop
%{_datadir}/metainfo/io.github.nykouu.Blendhub.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/io.github.nykouu.Blendhub*

%changelog
* Wed Dec 23 2026 nykouu <nykouu@users.noreply.github.com> - 0.1.3-1
- Stable releases go back to Blender 2.40, with older builds marked as possibly not starting on current systems
- An instance can show a picture of your choice as its banner, chosen on its details page
- Six more instance colors, and a custom color of your choice

* Wed Dec 23 2026 nykouu <nykouu@users.noreply.github.com> - 0.1.2-1
- Launching from the Flatpak opens Blender on the desktop's display, and Stable and LTS builds come from Blender's mirrors when blender.org sends a browser check

* Thu Dec 17 2026 nykouu <nykouu@users.noreply.github.com> - 0.1.1-1
- Packages for Arch, Debian and Ubuntu, Fedora, openSUSE, Flatpak and AppImage, and a --version option

* Thu Dec 17 2026 nykouu <nykouu@users.noreply.github.com> - 0.1.0-1
- First release
