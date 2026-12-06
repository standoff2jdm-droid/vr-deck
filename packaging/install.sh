#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VENV_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/vr-deck-venv"
BIN_DIR="$HOME/.local/bin"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"

echo "[vr-deck] setting up virtual environment at $VENV_DIR..."
# Reuse system site-packages when distro PySide6 (e.g., Arch pacman pyside6) is already installed.
if python3 -c "import PySide6" >/dev/null 2>&1; then
    python3 -m venv --system-site-packages "$VENV_DIR"
else
    python3 -m venv "$VENV_DIR"
fi

"$VENV_DIR/bin/pip" install --upgrade pip >/dev/null
if [[ -d "$REPO_DIR/../miband7-ble-hr" ]]; then
    "$VENV_DIR/bin/pip" install -e "$REPO_DIR/../miband7-ble-hr"
fi
"$VENV_DIR/bin/pip" install -e "$REPO_DIR"

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
ln -sf "$VENV_DIR/bin/vr-deck" "$BIN_DIR/vr-deck"
ln -sf "$VENV_DIR/bin/vr-deck-osc" "$BIN_DIR/vr-deck-osc"

cp -f "$REPO_DIR/src/vr_deck/assets/vr-deck.svg" "$ICON_DIR/vr-deck.svg"
sed "s|__VR_DECK_BIN__|$BIN_DIR/vr-deck|g" "$REPO_DIR/packaging/vr-deck.desktop" > "$APP_DIR/vr-deck.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

echo "[vr-deck] installed!"
echo "  Run GUI:    vr-deck"
echo "  Run checks: vr-deck preflight"
