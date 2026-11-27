PREFIX ?= /usr/local
DESTDIR ?=
BIN := target/release/aliasview

.PHONY: all check benchmark startup install uninstall clean

all: $(BIN)

$(BIN): Cargo.toml Cargo.lock $(shell find src -name '*.rs')
	cargo build --release

check:
	cargo test --release
	cargo clippy --release --all-targets -- -D warnings

# Decode time and memory per format, at 24 MP. Needs ImageMagick and heif-enc.
benchmark: $(BIN)
	python3 bench/decode.py

# Window shown, RSS and CPU against imv and mpv, in a throwaway headless sway.
# Needs Docker; never opens a window on the session you're in.
startup: $(BIN)
	bench/startup.sh

install: $(BIN)
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/aliasview
	install -Dm644 packaging/com.aliasproject.Aliasview.desktop $(DESTDIR)$(PREFIX)/share/applications/com.aliasproject.Aliasview.desktop
	install -Dm644 packaging/icons/com.aliasproject.Aliasview.svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/com.aliasproject.Aliasview.svg
	install -Dm644 LICENSE $(DESTDIR)$(PREFIX)/share/licenses/aliasview/LICENSE

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/aliasview \
		$(DESTDIR)$(PREFIX)/share/applications/com.aliasproject.Aliasview.desktop \
		$(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/com.aliasproject.Aliasview.svg \
		$(DESTDIR)$(PREFIX)/share/licenses/aliasview/LICENSE

clean:
	cargo clean
