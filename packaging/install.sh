#!/usr/bin/env bash
# Install VR Deck (Rust) binaries, desktop entry, and icon into ~/.local.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PREFIX_BIN="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"

mkdir -p "$PREFIX_BIN" "$APP_DIR" "$ICON_DIR"

if [[ -x "$SCRIPT_DIR/bin/vr-deck" && -x "$SCRIPT_DIR/bin/vr-deck-osc" ]]; then
    install -m 755 "$SCRIPT_DIR/bin/vr-deck" "$PREFIX_BIN/vr-deck"
    install -m 755 "$SCRIPT_DIR/bin/vr-deck-osc" "$PREFIX_BIN/vr-deck-osc"
    DESKTOP_SRC="$SCRIPT_DIR/vr-deck.desktop"
    ICON_SRC="$SCRIPT_DIR/vr-deck.svg"
else
    REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
    cargo build --manifest-path "$REPO_DIR/Cargo.toml" --release --workspace
    install -m 755 "$REPO_DIR/target/release/vr-deck" "$PREFIX_BIN/vr-deck"
    install -m 755 "$REPO_DIR/target/release/vr-deck-osc" "$PREFIX_BIN/vr-deck-osc"
    DESKTOP_SRC="$REPO_DIR/packaging/vr-deck.desktop"
    ICON_SRC="$REPO_DIR/assets/vr-deck.svg"
fi

sed "s|__VR_DECK_BIN__|$PREFIX_BIN/vr-deck|g" "$DESKTOP_SRC" > "$APP_DIR/vr-deck.desktop"
install -m 644 "$ICON_SRC" "$ICON_DIR/vr-deck.svg"

command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true

echo "Installed VR Deck to $PREFIX_BIN/vr-deck"
