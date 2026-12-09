#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
MIME_DIR="$HOME/.local/share/mime/packages"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"

echo "==> Building Brainstorm (release)..."
cargo build --release --manifest-path "$REPO_DIR/Cargo.toml"

echo "==> Installing binary to $BIN_DIR/brainstorm..."
mkdir -p "$BIN_DIR" "$APP_DIR" "$MIME_DIR" "$ICON_DIR"
install -m 755 "$REPO_DIR/target/release/brainstorm-ui" "$BIN_DIR/brainstorm"

echo "==> Installing icon..."
install -m 644 "$REPO_DIR/assets/com.github.phil.brainstorm.svg" "$ICON_DIR/com.github.phil.brainstorm.svg"

echo "==> Registering .brainstorm MIME type..."
install -m 644 "$REPO_DIR/assets/brainstorm-mime.xml" "$MIME_DIR/brainstorm.xml"
update-mime-database "$HOME/.local/share/mime"

echo "==> Installing desktop entry..."
cat > "$APP_DIR/com.github.phil.brainstorm.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Brainstorm
Comment=Infinite-Canvas Notiz- und Mindmap-App mit Extrem-Zoom
Exec=$BIN_DIR/brainstorm %f
Icon=com.github.phil.brainstorm
Terminal=false
Categories=Office;Graphics;Education;
MimeType=application/x-brainstorm;
StartupWMClass=com.github.phil.brainstorm
EOF

update-desktop-database "$APP_DIR"
xdg-mime default com.github.phil.brainstorm.desktop application/x-brainstorm

echo "==> Done! .brainstorm files are now associated with Brainstorm."
