#!/usr/bin/env bash
# Build portable .tar.gz and .AppImage releases for VR Deck (x86_64).
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$REPO_DIR/dist"
BUILD_DIR="$REPO_DIR/build/release"
CACHE_DIR="$REPO_DIR/.cache/release"
APP_DIR="$BUILD_DIR/AppDir"

VERSION="$(python3 - <<PY
import tomllib
with open("$REPO_DIR/pyproject.toml", "rb") as f:
    print(tomllib.load(f)["project"]["version"])
PY
)"
ARCH="$(uname -m)"

say() { echo "[build-release] $*"; }
die() { echo "[build-release] error: $*" >&2; exit 1; }

APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
[[ -n "$APPIMAGETOOL" ]] || die "appimagetool not found in PATH (or set APPIMAGETOOL=/path/to/appimagetool)"

mkdir -p "$DIST_DIR" "$CACHE_DIR"
rm -rf "$BUILD_DIR"
mkdir -p "$APP_DIR/usr"

# 1. Fetch standalone relocatable Python 3.12 (cached)
PY_TAR="$CACHE_DIR/python312-${ARCH}.tar.gz"
if [[ ! -f "$PY_TAR" ]]; then
    say "fetching standalone Python 3.12 release metadata..."
    PY_URL="$(python3 - <<PY
import json, urllib.request
req = urllib.request.Request(
    "https://api.github.com/repos/astral-sh/python-build-standalone/releases/latest",
    headers={"User-Agent": "vr-deck-builder"},
)
with urllib.request.urlopen(req, timeout=20) as resp:
    rel = json.load(resp)
for a in rel.get("assets", []):
    n = a.get("name", "")
    if n.startswith("cpython-3.12.") and "x86_64-unknown-linux-gnu-install_only_stripped.tar.gz" in n:
        print(a["browser_download_url"])
        break
PY
)"
    [[ -n "$PY_URL" ]] || die "Could not locate standalone Python 3.12 archive"
    say "downloading $PY_URL..."
    curl -fsSL "$PY_URL" -o "$PY_TAR.tmp"
    mv "$PY_TAR.tmp" "$PY_TAR"
fi

say "extracting standalone Python into AppDir..."
tar -xzf "$PY_TAR" -C "$APP_DIR/usr" --strip-components=1

PY_BIN="$APP_DIR/usr/bin/python3"
[[ -x "$PY_BIN" ]] || die "Standalone python3 binary missing at $PY_BIN"

say "installing runtime dependencies (PySide6-Essentials + miband7-ble-hr + vr-deck)..."
"$PY_BIN" -m pip install --no-cache-dir --upgrade pip setuptools >/dev/null
"$PY_BIN" -m pip install --no-cache-dir \
    "PySide6-Essentials>=6.7" \
    "bleak>=0.22" \
    "cryptography>=42.0" \
    "miband7-ble-hr @ git+https://github.com/standoff2jdm-droid/miband7-ble-hr.git"
"$PY_BIN" -m pip install --no-cache-dir --no-deps --no-build-isolation "$REPO_DIR"

# Trim unused test/cache directories
find "$APP_DIR/usr" -type d -name "__pycache__" -prune -exec rm -rf {} +

# 2. AppRun, desktop entry, and icon
cat > "$APP_DIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "$0")")"
export PYTHONNOUSERSITE=1
export PATH="$HERE/usr/bin:$PATH"
if [[ "${1:-}" == "--osc-only" || "$(basename "$0")" == "vr-deck-osc" ]]; then
    if [[ "${1:-}" == "--osc-only" ]]; then
        shift
    fi
    exec "$HERE/usr/bin/python3" -m vr_deck.cli --osc-only "$@"
fi
exec "$HERE/usr/bin/python3" -m vr_deck.cli "$@"
EOF
chmod +x "$APP_DIR/AppRun"

sed "s|__VR_DECK_BIN__|vr-deck|g" "$REPO_DIR/packaging/vr-deck.desktop" > "$APP_DIR/vr-deck.desktop"
cp -f "$REPO_DIR/src/vr_deck/assets/vr-deck.svg" "$APP_DIR/vr-deck.svg"
cp -f "$REPO_DIR/src/vr_deck/assets/vr-deck.svg" "$APP_DIR/.DirIcon"

# 3. Build portable tar.gz
TAR_NAME="vr-deck-${VERSION}-linux-${ARCH}.tar.gz"
TAR_STAGE="$BUILD_DIR/vr-deck-${VERSION}-linux-${ARCH}"
mkdir -p "$TAR_STAGE"
cp -a "$APP_DIR/usr" "$TAR_STAGE/usr"
cp -f "$APP_DIR/AppRun" "$TAR_STAGE/vr-deck"
ln -sf "vr-deck" "$TAR_STAGE/vr-deck-osc"
cp -f "$REPO_DIR/packaging/vr-deck.desktop" "$TAR_STAGE/vr-deck.desktop"
cp -f "$REPO_DIR/src/vr_deck/assets/vr-deck.svg" "$TAR_STAGE/vr-deck.svg"
cp -f "$REPO_DIR/README.md" "$REPO_DIR/LICENSE" "$TAR_STAGE/"

say "creating $DIST_DIR/$TAR_NAME..."
tar -C "$BUILD_DIR" -czf "$DIST_DIR/$TAR_NAME" "vr-deck-${VERSION}-linux-${ARCH}"

# 4. Build AppImage
APPIMAGE_NAME="vr-deck-${VERSION}-${ARCH}.AppImage"
say "creating $DIST_DIR/$APPIMAGE_NAME..."
ARCH="$ARCH" "$APPIMAGETOOL" --appimage-extract-and-run "$APP_DIR" "$DIST_DIR/$APPIMAGE_NAME"
chmod +x "$DIST_DIR/$APPIMAGE_NAME"

say "verifying built artifacts..."
"$DIST_DIR/$APPIMAGE_NAME" --appimage-extract-and-run --version
ls -lh "$DIST_DIR/$TAR_NAME" "$DIST_DIR/$APPIMAGE_NAME"
