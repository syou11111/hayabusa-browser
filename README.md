# Hayabusa Browser

**超軽量・高速なネイティブ Web ブラウザ（Rust 製）**  
Windows 版（Win32 + WebView2）および Linux / Xubuntu 版（GTK3 + WebKit2GTK 4.1）に対応しています。

## 主な機能
- **超軽量バイナリ**：Windows 版 約 7.0 MB / Linux 版 約 6.8 MB（Electron 等不使用）
- **横タブ / 縦タブ切替**（`Ctrl+B`）・ダーク / ライトテーマ切替
- **タブ凍結 / ウィンドウ凍結**（`❄` ボタンで WebView を破棄し即座にメモリ解放）
- **広告ブロック（`🛡`）& ワンクリック軽量モード（`⚡` / `Ctrl+Shift+L`）**
- **6並列ダウンロード**（`Range` 分割 + リアルタイム速度表示）
- **SQLite ブックマーク管理・ブックマークバー・履歴・アドレスバー補完**
- **ページ内検索（件数表示 `Ctrl+F`）・ズーム・コマンドパレット（`Ctrl+K`）**
- **Tampermonkey 互換ユーザースクリプト（`.user.js` / `Ctrl+Shift+U`）**
- **オンデマンド翻訳（`Ctrl+Shift+Y`）**
- **Hayabusa Companion**：同一 Wi-Fi のスマホをブラウザ用左手デバイス化（QR 連携）
- **シークレットウィンドウ（`Ctrl+Shift+N`）**
- **Windows 版のみ**：Chrome 拡張機能（`.crx` / 解凍済みフォルダ）対応

## インストール

### Windows
[Releases](https://github.com/syou11111/hayabusa-browser/releases/tag/v0.2.0) から `HayabusaBrowser-Setup.exe` をダウンロードして実行してください。

### Linux (Xubuntu / Ubuntu 24.04+)
```bash
# .deb パッケージ（推奨）
sudo apt install ./hayabusa-browser_0.2.0_amd64.deb

# または .tar.gz（sudo 不要）
tar -xzf hayabusa-browser-linux-x86_64.tar.gz
cd hayabusa-browser-linux-x86_64
./install.sh
```

## ビルド方法

```bash
# テスト
cargo test

# リリースビルド（Windows）
cargo build --release

# リリースビルド（Linux: libgtk-3-dev, libwebkit2gtk-4.1-dev が必要）
cargo build --release
./linux/build-packages.sh target/release/hayabusa-browser
```
