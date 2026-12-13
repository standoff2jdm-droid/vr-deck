#!/usr/bin/env bash
# Remove the VR Deck venv, launchers and desktop entry.
# Usage: ./packaging/uninstall.sh [--purge]
set -euo pipefail

VENV_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/vr-deck-venv"
BIN_DIR="$HOME/.local/bin"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/vr-deck"
PURGE=0

for arg in "$@"; do
    case "$arg" in
        --purge) PURGE=1 ;;
        -h|--help)
            echo "Usage: $0 [--purge]"
            echo "  --purge  also delete ~/.config/vr-deck (settings, window geometry)"
            exit 0
            ;;
        *) echo "Unknown option: $arg" >&2; exit 2 ;;
    esac
done

rm -f "$BIN_DIR/vr-deck" "$BIN_DIR/vr-deck-osc"
rm -f "$APP_DIR/vr-deck.desktop" "$ICON_DIR/vr-deck.svg"
rm -rf "$VENV_DIR"
if [[ "$PURGE" -eq 1 ]]; then
    rm -rf "$CONFIG_DIR"
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

echo "[vr-deck] uninstalled."
echo "  WiVRn/WayVR builds in ~/.local/src were left untouched."
[[ "$PURGE" -eq 0 ]] && echo "  Settings kept in $CONFIG_DIR (use --purge to remove)."
