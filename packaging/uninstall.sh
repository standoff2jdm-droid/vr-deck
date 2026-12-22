#!/usr/bin/env bash
set -euo pipefail

rm -f "$HOME/.local/bin/vr-deck" \
      "$HOME/.local/bin/vr-deck-osc" \
      "$HOME/.local/share/applications/vr-deck.desktop" \
      "$HOME/.local/share/icons/hicolor/scalable/apps/vr-deck.svg" \
      "$HOME/.config/autostart/vr-deck.desktop"

echo "Uninstalled VR Deck from ~/.local (config in ~/.config/vr-deck preserved)."
