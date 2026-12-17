#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/256x256/apps"

echo "=== Hayabusa Browser (Xubuntu / Linux) インストーラー ==="

missing=()
if ! ldconfig -p 2>/dev/null | grep -q "libwebkit2gtk-4.1.so.0"; then
    missing+=("libwebkit2gtk-4.1-0")
fi
if ! ldconfig -p 2>/dev/null | grep -q "libgtk-3.so.0"; then
    missing+=("libgtk-3-0")
fi

if [ ${#missing[@]} -gt 0 ]; then
    echo ""
    echo "[注意] 必要なランタイムライブラリが見つかりませんでした: ${missing[*]}"
    echo "以下のコマンドでインストールしてからご利用ください:"
    echo "  sudo apt update && sudo apt install -y ${missing[*]}"
    echo ""
fi

mkdir -p "$BIN_DIR" "$APP_DIR" "$ICON_DIR"
install -m 755 "$SCRIPT_DIR/hayabusa-browser" "$BIN_DIR/hayabusa-browser"
install -m 644 "$SCRIPT_DIR/hayabusa.png" "$ICON_DIR/hayabusa-browser.png"

sed "s|^Exec=hayabusa-browser|Exec=$BIN_DIR/hayabusa-browser|g" \
    "$SCRIPT_DIR/hayabusa-browser.desktop" > "$APP_DIR/hayabusa-browser.desktop"
chmod 644 "$APP_DIR/hayabusa-browser.desktop"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t -f "$HOME/.local/share/icons/hicolor" >/dev/null 2>&1 || true
fi

echo "インストール完了!"
echo "  実行ファイル: $BIN_DIR/hayabusa-browser"
echo "  アプリメニュー (XFCE): インターネット -> Hayabusa Browser"
if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
    echo "  ※ 端末から 'hayabusa-browser' を起動する場合は PATH に $BIN_DIR を追加してください"
fi
