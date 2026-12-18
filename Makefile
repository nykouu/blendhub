# Builds and installs Blendhub. Needs cargo, and msgfmt from gettext for the translations.
#
#   make                       build
#   make install               install to /usr/local; set PREFIX and DESTDIR for packages
#   make uninstall
#   make tarball               a folder that runs without installing, packed as .tar.xz
#   make pot                   update po/blendhub.pot from the sources (needs python3)

PREFIX ?= /usr/local
DESTDIR ?=
CARGO ?= cargo
CARGOFLAGS ?= --locked
APP_ID := io.github.nykouu.Blendhub
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH := $(shell uname -m)
LANGUAGES := $(shell cat po/LINGUAS)

BIN := target/release/blendhub
MO := $(foreach l,$(LANGUAGES),target/locale/$(l)/LC_MESSAGES/blendhub.mo)

all: $(BIN) $(MO)

$(BIN): FORCE
	$(CARGO) build --release $(CARGOFLAGS)

target/locale/%/LC_MESSAGES/blendhub.mo: po/%.po
	mkdir -p $(dir $@)
	msgfmt --check -o $@ $<

pot:
	python3 po/extract.py

install: all
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/blendhub
	install -Dm644 data/$(APP_ID).desktop $(DESTDIR)$(PREFIX)/share/applications/$(APP_ID).desktop
	install -Dm644 data/$(APP_ID).metainfo.xml $(DESTDIR)$(PREFIX)/share/metainfo/$(APP_ID).metainfo.xml
	install -Dm644 crates/blendhub/data/icon.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg
	install -Dm644 data/$(APP_ID)-symbolic.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	for l in $(LANGUAGES); do \
		install -Dm644 target/locale/$$l/LC_MESSAGES/blendhub.mo $(DESTDIR)$(PREFIX)/share/locale/$$l/LC_MESSAGES/blendhub.mo; \
	done

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/blendhub
	rm -f $(DESTDIR)$(PREFIX)/share/applications/$(APP_ID).desktop
	rm -f $(DESTDIR)$(PREFIX)/share/metainfo/$(APP_ID).metainfo.xml
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/symbolic/apps/$(APP_ID)-symbolic.svg
	for l in $(LANGUAGES); do rm -f $(DESTDIR)$(PREFIX)/share/locale/$$l/LC_MESSAGES/blendhub.mo; done

TARBALL := blendhub-$(VERSION)-linux-$(ARCH)

tarball: all
	rm -rf target/$(TARBALL)
	$(MAKE) install DESTDIR=$(CURDIR)/target/$(TARBALL) PREFIX= CARGOFLAGS="$(CARGOFLAGS)"
	cp README.md COPYING target/$(TARBALL)/
	tar -C target -cJf target/$(TARBALL).tar.xz $(TARBALL)
	@echo target/$(TARBALL).tar.xz

FORCE:
.PHONY: all pot install uninstall tarball FORCE
