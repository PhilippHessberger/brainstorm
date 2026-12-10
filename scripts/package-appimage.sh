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

if [[ "$SKIP_BUILD" -eq 0 ]]; then
    echo "==> Building Brainstorm (release)..."
    cargo build --release --manifest-path "$REPO_DIR/Cargo.toml"
fi

BIN_PATH="$REPO_DIR/target/release/brainstorm-ui"
if [[ ! -f "$BIN_PATH" ]]; then
    echo "Release binary not found at $BIN_PATH" >&2
    exit 1
fi

APPIMAGETOOL_BIN="${APPIMAGETOOL:-}"
if [[ -z "$APPIMAGETOOL_BIN" ]]; then
    if command -v appimagetool >/dev/null 2>&1; then
        APPIMAGETOOL_BIN="$(command -v appimagetool)"
    else
        echo "appimagetool not found in PATH (set APPIMAGETOOL=/path/to/appimagetool-x86_64.AppImage)." >&2
        exit 1
    fi
fi

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APPDIR="$WORK_DIR/Brainstorm.AppDir"
mkdir -p \
    "$APPDIR/usr/bin" \
    "$APPDIR/usr/lib" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
    "$APPDIR/usr/share/glib-2.0/schemas" \
    "$OUT_DIR"

echo "==> Populating AppDir..."
install -m 755 "$BIN_PATH" "$APPDIR/usr/bin/brainstorm"
strip --strip-unneeded "$APPDIR/usr/bin/brainstorm" 2>/dev/null || true

# Bundle Poppler CLI tools so PDF import works out of the box
BINS_TO_SCAN=("$APPDIR/usr/bin/brainstorm")
for tool in pdftoppm pdfinfo; do
    if command -v "$tool" >/dev/null 2>&1; then
        tool_path="$(command -v "$tool")"
        install -m 755 "$tool_path" "$APPDIR/usr/bin/$tool"
        BINS_TO_SCAN+=("$APPDIR/usr/bin/$tool")
    fi
done

# Desktop file and icon (at AppDir root and standard hicolor/applications paths)
install -m 644 \
    "$REPO_DIR/assets/com.github.phil.brainstorm.svg" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps/com.github.phil.brainstorm.svg"
install -m 644 \
    "$REPO_DIR/assets/com.github.phil.brainstorm.svg" \
    "$APPDIR/com.github.phil.brainstorm.svg"
ln -sf "com.github.phil.brainstorm.svg" "$APPDIR/.DirIcon"

cat > "$APPDIR/com.github.phil.brainstorm.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=Brainstorm
Comment=Infinite-Canvas Notiz- und Mindmap-App mit Extrem-Zoom
Exec=brainstorm %f
Icon=com.github.phil.brainstorm
Terminal=false
Categories=Office;Graphics;Education;
MimeType=application/x-brainstorm;
StartupWMClass=com.github.phil.brainstorm
EOF
cp "$APPDIR/com.github.phil.brainstorm.desktop" \
    "$APPDIR/usr/share/applications/com.github.phil.brainstorm.desktop"

# GLib compiled schemas (required by GTK4 FileDialog / settings)
if [[ -f /usr/share/glib-2.0/schemas/gschemas.compiled ]]; then
    install -m 644 \
        /usr/share/glib-2.0/schemas/gschemas.compiled \
        "$APPDIR/usr/share/glib-2.0/schemas/gschemas.compiled"
fi

# Bundle Poppler data (CMaps / encodings) if present
if [[ -d /usr/share/poppler ]]; then
    cp -a /usr/share/poppler "$APPDIR/usr/share/poppler"
fi

# Collect shared library dependencies (excluding core host/GPU/Wayland/X11 libraries)
should_exclude_lib() {
    local base="$1"
    case "$base" in
        ld-linux*.so*|\
        libc.so*|libm.so*|libdl.so*|librt.so*|libpthread.so*|libresolv.so*|\
        libanl.so*|libutil.so*|libnss*.so*|libnsl.so*|libcrypt.so*|\
        libgcc_s.so*|libstdc++.so*|\
        libGL.so*|libGLX.so*|libGLdispatch.so*|libEGL.so*|libOpenGL.so*|\
        libdrm*.so*|libgbm.so*|libvulkan.so*|\
        libwayland-*.so*|libX11*.so*|libxcb*.so*|libXext.so*|libXrender.so*|\
        libXi.so*|libXrandr.so*|libXcursor.so*|libXfixes.so*|libXdamage.so*|\
        libXcomposite.so*|libXinerama.so*|libxkbcommon*.so*|\
        libfontconfig.so*|libfreetype.so*|libharfbuzz*.so*|libexpat.so*|\
        libz.so*|libdbus-1.so*|libsystemd.so*|libudev.so*|libmount.so*|\
        libblkid.so*|libselinux.so*|libgpg-error.so*|libgcrypt.so*|\
        libasound.so*|libpipewire-*.so*|libpulse*.so*|libthai.so*|libfribidi.so*)
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

echo "==> Bundling shared libraries..."
declare -A COPIED_LIBS=()
copy_deps() {
    local target="$1"
    while IFS= read -r lib_path; do
        [[ -z "$lib_path" || ! -f "$lib_path" ]] && continue
        local base
        base="$(basename "$lib_path")"
        if should_exclude_lib "$base"; then
            continue
        fi
        if [[ -z "${COPIED_LIBS[$base]+x}" ]]; then
            COPIED_LIBS["$base"]=1
            cp -L "$lib_path" "$APPDIR/usr/lib/$base"
            chmod 644 "$APPDIR/usr/lib/$base"
        fi
    done < <(ldd "$target" 2>/dev/null | awk '/=> \// { print $3 }')
}

for bin in "${BINS_TO_SCAN[@]}"; do
    copy_deps "$bin"
done

# One extra pass over copied libraries for transitive dependencies
for lib in "$APPDIR/usr/lib/"*.so*; do
    [[ -f "$lib" ]] && copy_deps "$lib"
done

echo "==> Bundled ${#COPIED_LIBS[@]} shared libraries."

cat > "$APPDIR/AppRun" <<'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export XDG_DATA_DIRS="$HERE/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
if [ -d "$HERE/usr/share/glib-2.0/schemas" ]; then
    export GSETTINGS_SCHEMA_DIR="$HERE/usr/share/glib-2.0/schemas${GSETTINGS_SCHEMA_DIR:+:$GSETTINGS_SCHEMA_DIR}"
fi
exec "$HERE/usr/bin/brainstorm" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

APPIMAGE_OUT="$OUT_DIR/Brainstorm-${VERSION}-x86_64.AppImage"
echo "==> Building AppImage: $APPIMAGE_OUT"
export ARCH=x86_64
if [[ -e /dev/fuse ]] && "$APPIMAGETOOL_BIN" --version >/dev/null 2>&1; then
    "$APPIMAGETOOL_BIN" --no-appstream "$APPDIR" "$APPIMAGE_OUT"
else
    "$APPIMAGETOOL_BIN" --appimage-extract-and-run --no-appstream "$APPDIR" "$APPIMAGE_OUT"
fi
chmod 755 "$APPIMAGE_OUT"
echo "==> Done: $APPIMAGE_OUT"
