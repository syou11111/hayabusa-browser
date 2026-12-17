#!/usr/bin/env bash
set -euo pipefail

echo "=== Hayabusa Browser アンインストーラー (完全削除) ==="

rm -f "$HOME/.local/bin/hayabusa-browser"
rm -f "$HOME/.local/share/applications/hayabusa-browser.desktop"
rm -f "$HOME/.local/share/icons/hicolor/256x256/apps/hayabusa-browser.png"

# Remove all user data, config, and cache ("立つ鳥跡を濁さず")
rm -rf "$HOME/.local/share/HayabusaBrowser"
rm -rf "$HOME/.cache/HayabusaBrowser"
rm -rf "$HOME/.config/HayabusaBrowser"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$HOME/.local/share/applications" >/dev/null 2>&1 || true
fi

echo "Hayabusa Browser および関連データ・キャッシュ・設定をすべて削除しました。"
