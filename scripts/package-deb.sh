#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$REPO_DIR/dist"
SKIP_BUILD=0
VERSION=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            VERSION="${2#v}"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="$2"
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 1
            ;;
    esac
done

if [[ -z "$VERSION" ]]; then
    VERSION="$(awk -F'"' '/^version = / { print $2; exit }' "$REPO_DIR/Cargo.toml")"
fi

ARCH="$(dpkg --print-architecture)"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
    echo "==> Building Brainstorm (release)..."
    cargo build --release --manifest-path "$REPO_DIR/Cargo.toml"
fi

BIN_PATH="$REPO_DIR/target/release/brainstorm-ui"
if [[ ! -f "$BIN_PATH" ]]; then
    echo "Release binary not found at $BIN_PATH" >&2
    exit 1
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

mkdir -p \
    "$STAGE_DIR/DEBIAN" \
    "$STAGE_DIR/usr/bin" \
    "$STAGE_DIR/usr/share/applications" \
    "$STAGE_DIR/usr/share/icons/hicolor/scalable/apps" \
    "$STAGE_DIR/usr/share/mime/packages" \
    "$OUT_DIR"

install -m 755 "$BIN_PATH" "$STAGE_DIR/usr/bin/brainstorm"
strip --strip-unneeded "$STAGE_DIR/usr/bin/brainstorm" 2>/dev/null || true

install -m 644 \
    "$REPO_DIR/assets/com.github.phil.brainstorm.svg" \
    "$STAGE_DIR/usr/share/icons/hicolor/scalable/apps/com.github.phil.brainstorm.svg"

install -m 644 \
    "$REPO_DIR/assets/brainstorm-mime.xml" \
    "$STAGE_DIR/usr/share/mime/packages/brainstorm.xml"

cat > "$STAGE_DIR/usr/share/applications/com.github.phil.brainstorm.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Brainstorm
Comment=Infinite-Canvas Notiz- und Mindmap-App mit Extrem-Zoom
Exec=/usr/bin/brainstorm %f
Icon=com.github.phil.brainstorm
Terminal=false
Categories=Office;Graphics;Education;
MimeType=application/x-brainstorm;
StartupWMClass=com.github.phil.brainstorm
EOF
chmod 644 "$STAGE_DIR/usr/share/applications/com.github.phil.brainstorm.desktop"

cat > "$STAGE_DIR/DEBIAN/control" <<EOF
Package: brainstorm
Version: ${VERSION}
Section: graphics
Priority: optional
Architecture: ${ARCH}
Depends: libgtk-4-1, poppler-utils, libgl1, libegl1
Maintainer: Philipp Hessberger <philipph128@gmail.com>
Homepage: https://github.com/PhilippHessberger/brainstorm
Description: Infinite-Canvas Notiz- und Mindmap-App mit Extrem-Zoom
 Brainstorm ist eine GPU-beschleunigte Infinite-Canvas-Notiz- und Mindmap-App
 mit Stylus-Druckempfindlichkeit, Extrem-Zoom (LOD), PDF-/Bild-Import und
 lokalem LAN-Sync.
EOF

cat > "$STAGE_DIR/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-mime-database >/dev/null 2>&1; then
    update-mime-database /usr/share/mime >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
EOF
chmod 755 "$STAGE_DIR/DEBIAN/postinst"

cat > "$STAGE_DIR/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v update-mime-database >/dev/null 2>&1; then
    update-mime-database /usr/share/mime >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true
fi
EOF
chmod 755 "$STAGE_DIR/DEBIAN/postrm"
find "$STAGE_DIR" -type d -exec chmod 755 {} +

DEB_OUT="$OUT_DIR/Brainstorm_${VERSION}_${ARCH}.deb"
echo "==> Building Debian package: $DEB_OUT"
dpkg-deb --root-owner-group --build "$STAGE_DIR" "$DEB_OUT"
echo "==> Done: $DEB_OUT"
