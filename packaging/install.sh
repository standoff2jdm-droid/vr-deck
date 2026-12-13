#!/usr/bin/env bash
# VR Deck installer: creates an isolated venv, installs the app and desktop entries.
# Usage: ./packaging/install.sh [--recreate]
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VENV_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/vr-deck-venv"
BIN_DIR="$HOME/.local/bin"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
PYTHON_BIN="${PYTHON:-python3}"
RECREATE=0

for arg in "$@"; do
    case "$arg" in
        --recreate) RECREATE=1 ;;
        -h|--help)
            echo "Usage: $0 [--recreate]"
            echo "  --recreate  delete and rebuild the Python virtual environment"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            echo "Usage: $0 [--recreate]" >&2
            exit 2
            ;;
    esac
done

say()  { echo "[vr-deck] $*"; }
warn() { echo "[vr-deck] warning: $*" >&2; }
die()  { echo "[vr-deck] error: $*" >&2; exit 1; }

detect_distro() {
    local id="" like=""
    if [[ -r /etc/os-release ]]; then
        # shellcheck disable=SC1091
        . /etc/os-release
        id="${ID:-}"
        like="${ID_LIKE:-}"
    fi
    case " $id $like " in
        *" arch "*|*" steamos "*) echo arch ;;
        *" fedora "*|*" rhel "*) echo fedora ;;
        *" debian "*|*" ubuntu "*) echo debian ;;
        *) echo "$id" ;;
    esac
}

DISTRO="$(detect_distro)"

install_hint() {
    case "$DISTRO" in
        arch)
            echo "  sudo pacman -S --needed python python-pip pyside6 python-venv"
            ;;
        fedora)
            echo "  sudo dnf install python3 python3-pip python3-pyside6"
            ;;
        debian)
            echo "  sudo apt install python3 python3-venv python3-pip libegl1 libxkbcommon-x11-0"
            ;;
        *)
            echo "  Install Python 3.10+, pip, venv and PySide6 with your package manager."
            ;;
    esac
}

say "checking Python..."
command -v "$PYTHON_BIN" >/dev/null 2>&1 || die "python3 not found. Install Python 3.10 or newer."
if ! "$PYTHON_BIN" - <<'PY'
import sys
raise SystemExit(0 if sys.version_info >= (3, 10) else 1)
PY
then
    die "Python 3.10 or newer is required (found $("$PYTHON_BIN" -c 'import sys; print(sys.version.split()[0])'))."
fi

if ! "$PYTHON_BIN" -c "import venv, ensurepip" >/dev/null 2>&1; then
    echo "[vr-deck] error: Python venv/ensurepip support is missing." >&2
    install_hint >&2
    exit 1
fi

if [[ "$RECREATE" -eq 1 && -d "$VENV_DIR" ]]; then
    say "removing existing virtual environment at $VENV_DIR"
    rm -rf "$VENV_DIR"
fi

# Reuse distro PySide6 when it is new enough (Arch pyside6, Fedora python3-pyside6).
SYSTEM_QT=0
if "$PYTHON_BIN" - <<'PY' >/dev/null 2>&1
import PySide6
from PySide6 import __version__ as v
parts = tuple(int(p) for p in v.split(".")[:2] if p.isdigit())
raise SystemExit(0 if parts >= (6, 7) else 1)
PY
then
    SYSTEM_QT=1
fi

if [[ ! -x "$VENV_DIR/bin/python" ]]; then
    say "creating virtual environment at $VENV_DIR"
    if [[ "$SYSTEM_QT" -eq 1 ]]; then
        say "using system PySide6 (>= 6.7) via --system-site-packages"
        if ! "$PYTHON_BIN" -m venv --system-site-packages "$VENV_DIR"; then
            rm -rf "$VENV_DIR"
            die "could not create the virtual environment. Install the venv package:
$(install_hint)"
        fi
    else
        if ! "$PYTHON_BIN" -m venv "$VENV_DIR"; then
            rm -rf "$VENV_DIR"
            die "could not create the virtual environment. Install the venv package:
$(install_hint)"
        fi
    fi
else
    say "reusing existing virtual environment"
fi

say "updating pip..."
"$VENV_DIR/bin/python" -m pip install --upgrade pip --retries 3 --timeout 60 >/dev/null \
    || warn "pip self-update failed; continuing with the bundled pip"

if ! "$VENV_DIR/bin/python" -c "import PySide6" >/dev/null 2>&1 \
   && ! command -v git >/dev/null 2>&1; then
    echo "[vr-deck] error: git is required to fetch the miband7-ble-hr dependency." >&2
    install_hint >&2
    exit 1
fi

if [[ -d "$REPO_DIR/../miband7-ble-hr" ]]; then
    say "installing local miband7-ble-hr from ../miband7-ble-hr"
    "$VENV_DIR/bin/python" -m pip install --retries 3 --timeout 60 \
        -e "$REPO_DIR/../miband7-ble-hr" \
        || warn "local miband7-ble-hr install failed; the Git dependency will be used instead"
fi

say "installing vr-deck..."
if ! "$VENV_DIR/bin/python" -m pip install --retries 3 --timeout 60 -e "$REPO_DIR"; then
    echo "[vr-deck] error: installing vr-deck failed." >&2
    echo "Common fixes:" >&2
    install_hint >&2
    echo "  If PySide6 wheels are unavailable for this Python version, install PySide6" >&2
    echo "  from your distro and rerun: $0 --recreate" >&2
    exit 1
fi

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
ln -sf "$VENV_DIR/bin/vr-deck" "$BIN_DIR/vr-deck"
ln -sf "$VENV_DIR/bin/vr-deck-osc" "$BIN_DIR/vr-deck-osc"

cp -f "$REPO_DIR/src/vr_deck/assets/vr-deck.svg" "$ICON_DIR/vr-deck.svg"
sed "s|__VR_DECK_BIN__|$BIN_DIR/vr-deck|g" "$REPO_DIR/packaging/vr-deck.desktop" > "$APP_DIR/vr-deck.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

say "verifying installation..."
"$VENV_DIR/bin/vr-deck" --version || die "installed vr-deck did not start. Run 'vr-deck diagnostics' for details."

echo
echo "[vr-deck] installed successfully."
echo "  Run:        $BIN_DIR/vr-deck"
echo "  Checks:     $BIN_DIR/vr-deck preflight"
echo "  Diagnostics:$BIN_DIR/vr-deck diagnostics"
echo "  Update:     git pull && ./packaging/install.sh"
echo "  Reinstall:  ./packaging/install.sh --recreate"
