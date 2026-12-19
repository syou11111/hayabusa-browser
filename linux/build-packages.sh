#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_PATH="${1:-/tmp/hayabusa-linux-target/release/hayabusa-browser}"
DIST_DIR="$ROOT_DIR/dist"
STAGE="/tmp/hayabusa-pkg-stage"

if [ ! -f "$BIN_PATH" ]; then
    echo "Release binary not found at: $BIN_PATH" >&2
    exit 1
fi

rm -rf "$STAGE"
mkdir -p "$DIST_DIR" "$STAGE/deb/DEBIAN" \
    "$STAGE/deb/usr/bin" \
    "$STAGE/deb/usr/share/applications" \
    "$STAGE/deb/usr/share/icons/hicolor/256x256/apps" \
    "$STAGE/tar/hayabusa-browser-linux-x86_64"

# Stage .deb
install -m 755 "$BIN_PATH" "$STAGE/deb/usr/bin/hayabusa-browser"
tr -d '\r' < "$ROOT_DIR/linux/hayabusa-browser.desktop" > "$STAGE/deb/usr/share/applications/hayabusa-browser.desktop"
chmod 644 "$STAGE/deb/usr/share/applications/hayabusa-browser.desktop"
install -m 644 "$ROOT_DIR/assets/hayabusa.png" "$STAGE/deb/usr/share/icons/hicolor/256x256/apps/hayabusa-browser.png"

INSTALLED_KB=$(du -ks "$STAGE/deb/usr" | awk '{print $1}')

cat > "$STAGE/deb/DEBIAN/control" <<EOF
Package: hayabusa-browser
Version: 0.2.0
Section: web
Priority: optional
Architecture: amd64
Installed-Size: ${INSTALLED_KB}
Depends: libgtk-3-0t64 | libgtk-3-0, libwebkit2gtk-4.1-0
Maintainer: Hayabusa Browser <hayabusa@local>
Description: Ultra-lightweight native web browser (GTK3 + WebKit2GTK)
 Minimal native Rust web browser designed for speed and low memory usage,
 featuring horizontal/vertical tabs, tab & window freeze, built-in adblock,
 lite mode, 6-chunk parallel downloads, userscripts, and Hayabusa Companion.
EOF

cat > "$STAGE/deb/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 755 "$STAGE/deb/DEBIAN/postinst"

cat > "$STAGE/deb/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 755 "$STAGE/deb/DEBIAN/postrm"

dpkg-deb --build --root-owner-group "$STAGE/deb" "$DIST_DIR/hayabusa-browser_0.2.0_amd64.deb"

# Stage portable .tar.gz
TAR_ROOT="$STAGE/tar/hayabusa-browser-linux-x86_64"
install -m 755 "$BIN_PATH" "$TAR_ROOT/hayabusa-browser"
install -m 644 "$ROOT_DIR/assets/hayabusa.png" "$TAR_ROOT/hayabusa.png"
tr -d '\r' < "$ROOT_DIR/linux/hayabusa-browser.desktop" > "$TAR_ROOT/hayabusa-browser.desktop"
tr -d '\r' < "$ROOT_DIR/linux/install.sh" > "$TAR_ROOT/install.sh"
tr -d '\r' < "$ROOT_DIR/linux/uninstall.sh" > "$TAR_ROOT/uninstall.sh"
chmod 755 "$TAR_ROOT/install.sh" "$TAR_ROOT/uninstall.sh"

tar -C "$STAGE/tar" -czf "$DIST_DIR/hayabusa-browser-linux-x86_64.tar.gz" hayabusa-browser-linux-x86_64
rm -rf "$STAGE"

ls -lh "$DIST_DIR/hayabusa-browser_0.2.0_amd64.deb" "$DIST_DIR/hayabusa-browser-linux-x86_64.tar.gz"
