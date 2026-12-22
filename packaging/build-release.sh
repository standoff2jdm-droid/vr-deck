#!/usr/bin/env bash
# Build portable .tar.gz and .AppImage releases for VR Deck (Rust, x86_64).
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$REPO_DIR/dist"
BUILD_DIR="$REPO_DIR/build/release"
APP_DIR="$BUILD_DIR/AppDir"

VERSION="$(grep -m1 '^version\s*=' "$REPO_DIR/Cargo.toml" | sed -E 's/.*"([^"]+)".*/\1/')"
ARCH="$(uname -m)"

say() { echo "[build-release] $*"; }
die() { echo "[build-release] error: $*" >&2; exit 1; }

APPIMAGETOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
[[ -n "$APPIMAGETOOL" ]] || die "appimagetool not found in PATH (or set APPIMAGETOOL=/path/to/appimagetool)"

say "building Rust release binaries for VR Deck v${VERSION} (${ARCH})..."
cargo build --manifest-path "$REPO_DIR/Cargo.toml" --release --workspace

BIN_GUI="$REPO_DIR/target/release/vr-deck"
BIN_OSC="$REPO_DIR/target/release/vr-deck-osc"
[[ -x "$BIN_GUI" && -x "$BIN_OSC" ]] || die "release binaries missing"

mkdir -p "$DIST_DIR"
rm -rf "$BUILD_DIR"
mkdir -p "$APP_DIR/usr/bin" "$APP_DIR/usr/share/applications" "$APP_DIR/usr/share/icons/hicolor/scalable/apps"

cp -f "$BIN_GUI" "$APP_DIR/usr/bin/vr-deck"
cp -f "$BIN_OSC" "$APP_DIR/usr/bin/vr-deck-osc"
chmod +x "$APP_DIR/usr/bin/vr-deck" "$APP_DIR/usr/bin/vr-deck-osc"

cat > "$APP_DIR/AppRun" <<'EOF'
#!/usr/bin/env bash
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
if [[ "${1:-}" == "--osc-only" || "$(basename "$0")" == "vr-deck-osc" ]]; then
    if [[ "${1:-}" == "--osc-only" ]]; then
        shift
    fi
    exec "$HERE/usr/bin/vr-deck-osc" "$@"
fi
exec "$HERE/usr/bin/vr-deck" "$@"
EOF
chmod +x "$APP_DIR/AppRun"

sed "s|__VR_DECK_BIN__|vr-deck|g" "$REPO_DIR/packaging/vr-deck.desktop" > "$APP_DIR/vr-deck.desktop"
cp -f "$APP_DIR/vr-deck.desktop" "$APP_DIR/usr/share/applications/vr-deck.desktop"
cp -f "$REPO_DIR/assets/vr-deck.svg" "$APP_DIR/vr-deck.svg"
cp -f "$REPO_DIR/assets/vr-deck.svg" "$APP_DIR/.DirIcon"
cp -f "$REPO_DIR/assets/vr-deck.svg" "$APP_DIR/usr/share/icons/hicolor/scalable/apps/vr-deck.svg"

# 1. Portable tar.gz
TAR_NAME="vr-deck-${VERSION}-linux-${ARCH}.tar.gz"
TAR_STAGE="$BUILD_DIR/vr-deck-${VERSION}-linux-${ARCH}"
mkdir -p "$TAR_STAGE/bin"
cp -f "$BIN_GUI" "$TAR_STAGE/bin/vr-deck"
cp -f "$BIN_OSC" "$TAR_STAGE/bin/vr-deck-osc"
ln -sf "bin/vr-deck" "$TAR_STAGE/vr-deck"
ln -sf "bin/vr-deck-osc" "$TAR_STAGE/vr-deck-osc"
cp -f "$REPO_DIR/packaging/vr-deck.desktop" "$TAR_STAGE/vr-deck.desktop"
cp -f "$REPO_DIR/packaging/install.sh" "$TAR_STAGE/install.sh"
cp -f "$REPO_DIR/packaging/uninstall.sh" "$TAR_STAGE/uninstall.sh"
cp -f "$REPO_DIR/assets/vr-deck.svg" "$TAR_STAGE/vr-deck.svg"
cp -f "$REPO_DIR/README.md" "$REPO_DIR/LICENSE" "$REPO_DIR/CHANGELOG.md" "$TAR_STAGE/"

say "creating $DIST_DIR/$TAR_NAME..."
tar -C "$BUILD_DIR" -czf "$DIST_DIR/$TAR_NAME" "vr-deck-${VERSION}-linux-${ARCH}"

# 2. AppImage
APPIMAGE_NAME="vr-deck-${VERSION}-${ARCH}.AppImage"
say "creating $DIST_DIR/$APPIMAGE_NAME..."
ARCH="$ARCH" "$APPIMAGETOOL" --appimage-extract-and-run "$APP_DIR" "$DIST_DIR/$APPIMAGE_NAME"
chmod +x "$DIST_DIR/$APPIMAGE_NAME"

say "generating SHA256SUMS..."
(cd "$DIST_DIR" && sha256sum "$TAR_NAME" "$APPIMAGE_NAME" > SHA256SUMS)

say "verifying built artifacts..."
"$DIST_DIR/$APPIMAGE_NAME" --appimage-extract-and-run --version
ls -lh "$DIST_DIR/$TAR_NAME" "$DIST_DIR/$APPIMAGE_NAME" "$DIST_DIR/SHA256SUMS"
