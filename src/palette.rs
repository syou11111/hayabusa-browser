use crate::storage::Storage;
use crate::tab_manager::TabMeta;
use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteCommand {
    ToggleLayout,
    ToggleTheme,
    ToggleLiteMode,
    NewTab,
    NewWindow,
    NewPrivateWindow,
    ReopenClosedTab,
    ToggleBookmark,
    ToggleBookmarksBar,
    OpenBookmarks,
    ClearHistory,
    Translate,
    ToggleCompanion,
    OpenUserscripts,
    OpenExtensions,
    ToggleWindowFreeze,
    FreezeOtherTabs,
    OpenPerformance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteItemKind {
    Tab(usize),
    Bookmark(String),
    History(String),
    Command(PaletteCommand),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub kind: PaletteItemKind,
    pub badge: &'static str,
    pub title: String,
    pub subtitle: String,
}

struct CommandDef {
    cmd: PaletteCommand,
    title: &'static str,
    subtitle: &'static str,
    keywords: &'static str,
}

const COMMANDS: &[CommandDef] = &[
    CommandDef {
        cmd: PaletteCommand::ToggleLayout,
        title: "横タブ / 縦タブ切替 (Toggle Tab Layout)",
        subtitle: "Ctrl+B",
        keywords: "layout vertical horizontal tab 縦タブ 横タブ レイアウト",
    },
    CommandDef {
        cmd: PaletteCommand::ToggleTheme,
        title: "ダーク / ライトテーマ切替 (Toggle Theme)",
        subtitle: "Theme",
        keywords: "theme dark light color ダーク ライト テーマ",
    },
    CommandDef {
        cmd: PaletteCommand::ToggleLiteMode,
        title: "軽量モード切替 (Toggle Lite Mode)",
        subtitle: "Ctrl+Shift+L",
        keywords: "lite fast speed image script 軽量 モード 高速",
    },
    CommandDef {
        cmd: PaletteCommand::NewTab,
        title: "新しいタブを開く (New Tab)",
        subtitle: "Ctrl+T",
        keywords: "new tab 新規 タブ",
    },
    CommandDef {
        cmd: PaletteCommand::NewWindow,
        title: "新しいウィンドウを開く (New Window)",
        subtitle: "Ctrl+N",
        keywords: "new window 新規 ウィンドウ",
    },
    CommandDef {
        cmd: PaletteCommand::NewPrivateWindow,
        title: "シークレットウィンドウを開く (New Private Window)",
        subtitle: "Ctrl+Shift+N",
        keywords: "private incognito secret シークレット プライベート",
    },
    CommandDef {
        cmd: PaletteCommand::ReopenClosedTab,
        title: "閉じたタブを復元 (Reopen Closed Tab)",
        subtitle: "Ctrl+Shift+T",
        keywords: "reopen restore closed tab 復元 閉じた",
    },
    CommandDef {
        cmd: PaletteCommand::ToggleBookmark,
        title: "ブックマーク追加 / 解除 (Toggle Bookmark)",
        subtitle: "Ctrl+D",
        keywords: "bookmark star favorite ブックマーク お気に入り",
    },
    CommandDef {
        cmd: PaletteCommand::ToggleBookmarksBar,
        title: "ブックマークバー表示切替 (Toggle Bookmarks Bar)",
        subtitle: "Ctrl+Shift+B",
        keywords: "bookmarks bar show hide ブックマークバー 表示 切替",
    },
    CommandDef {
        cmd: PaletteCommand::OpenBookmarks,
        title: "ブックマーク管理を開く (Bookmarks Explorer)",
        subtitle: "Ctrl+Shift+O",
        keywords: "bookmarks folder file explorer manager ブックマーク フォルダ 管理 一覧",
    },
    CommandDef {
        cmd: PaletteCommand::ClearHistory,
        title: "閲覧履歴をすべて削除 (Clear Browsing History)",
        subtitle: "Storage",
        keywords: "clear delete history 履歴 削除 消去",
    },
    CommandDef {
        cmd: PaletteCommand::Translate,
        title: "ページ / 選択テキストを翻訳 (Translate)",
        subtitle: "Ctrl+Shift+Y",
        keywords: "translate language 翻訳 日本語 英語",
    },
    CommandDef {
        cmd: PaletteCommand::ToggleCompanion,
        title: "スマホ左手デバイス連携 (Hayabusa Companion)",
        subtitle: "QR",
        keywords: "companion phone mobile qr 左手 スマホ 連携",
    },
    CommandDef {
        cmd: PaletteCommand::OpenUserscripts,
        title: "ユーザースクリプト管理 (Userscripts / .user.js)",
        subtitle: "Ctrl+Shift+U",
        keywords: "userscript tampermonkey script js ユーザースクリプト スクリプト",
    },
    CommandDef {
        cmd: PaletteCommand::OpenExtensions,
        title: "Chrome 拡張機能管理 (Extensions)",
        subtitle: "Ctrl+Shift+E",
        keywords: "chrome extension crx addon 拡張機能 プラグイン",
    },
    CommandDef {
        cmd: PaletteCommand::ToggleWindowFreeze,
        title: "ウィンドウを凍結 / 復帰 (Freeze Window)",
        subtitle: "❄",
        keywords: "freeze suspend window memory 凍結 スリープ ウィンドウ メモリ",
    },
    CommandDef {
        cmd: PaletteCommand::FreezeOtherTabs,
        title: "他のタブをすべて凍結 (Freeze Other Tabs)",
        subtitle: "❄",
        keywords: "freeze suspend tabs other memory 凍結 タブ 一括 メモリ",
    },
    CommandDef {
        cmd: PaletteCommand::OpenPerformance,
        title: "パフォーマンス設定 / 起動引数 (Performance Profile)",
        subtitle: "Profile",
        keywords: "performance memory speed custom args profile パフォーマンス 省メモリ カスタム 引数",
    },
];

fn contains_ascii_icase(haystack: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.len() > hb.len() {
        return false;
    }
    if haystack.is_ascii() && needle_lower.is_ascii() {
        return hb
            .windows(nb.len())
            .any(|w| w.iter().zip(nb).all(|(&a, &b)| a.to_ascii_lowercase() == b));
    }
    haystack.to_lowercase().contains(needle_lower)
}

pub fn build_palette_items(
    query: &str,
    tabs: &[TabMeta],
    storage: &Storage,
    max_items: usize,
) -> Vec<PaletteItem> {
    let q = query.trim().to_ascii_lowercase();
    let mut items = Vec::with_capacity(max_items);

    // 1. Open tabs
    for (idx, tab) in tabs.iter().enumerate() {
        if q.is_empty()
            || contains_ascii_icase(&tab.title, &q)
            || contains_ascii_icase(&tab.url, &q)
        {
            items.push(PaletteItem {
                kind: PaletteItemKind::Tab(idx),
                badge: "TAB",
                title: if tab.title.is_empty() {
                    tab.url.clone()
                } else {
                    tab.title.clone()
                },
                subtitle: tab.url.clone(),
            });
            if items.len() >= max_items {
                return items;
            }
        }
    }

    // 2. Commands
    for def in COMMANDS {
        if q.is_empty()
            || contains_ascii_icase(def.title, &q)
            || contains_ascii_icase(def.keywords, &q)
        {
            items.push(PaletteItem {
                kind: PaletteItemKind::Command(def.cmd),
                badge: "CMD",
                title: def.title.to_string(),
                subtitle: def.subtitle.to_string(),
            });
            if items.len() >= max_items {
                return items;
            }
        }
    }

    // 3. Bookmarks & 4. History (deduplicated)
    let mut seen_urls = HashSet::new();
    for b in storage.list_bookmarks(&q, max_items) {
        if seen_urls.insert(b.url.clone()) {
            items.push(PaletteItem {
                kind: PaletteItemKind::Bookmark(b.url.clone()),
                badge: "★",
                title: if b.title.is_empty() {
                    b.url.clone()
                } else {
                    b.title
                },
                subtitle: b.url,
            });
            if items.len() >= max_items {
                return items;
            }
        }
    }

    for h in storage.search_history(&q, max_items) {
        if seen_urls.insert(h.url.clone()) {
            items.push(PaletteItem {
                kind: PaletteItemKind::History(h.url.clone()),
                badge: "⏱",
                title: if h.title.is_empty() {
                    h.url.clone()
                } else {
                    h.title
                },
                subtitle: h.url,
            });
            if items.len() >= max_items {
                return items;
            }
        }
    }

    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_tabs_commands_bookmarks_and_history() {
        let storage = Storage::open_in_memory().unwrap();
        storage.toggle_bookmark("https://doc.rust-lang.org", "The Rust Book");
        storage.record_visit("https://github.com/rust-lang/rust", "Rust GitHub");

        let mut tab1 = TabMeta::new("https://google.com".to_string());
        tab1.title = "Google".to_string();
        let mut tab2 = TabMeta::new("https://news.ycombinator.com".to_string());
        tab2.title = "Hacker News".to_string();
        let tabs = vec![tab1, tab2];

        let tab_res = build_palette_items("hacker", &tabs, &storage, 12);
        assert!(matches!(tab_res[0].kind, PaletteItemKind::Tab(1)));

        let cmd_res = build_palette_items("縦タブ", &tabs, &storage, 12);
        assert!(cmd_res.iter().any(|i| matches!(
            i.kind,
            PaletteItemKind::Command(PaletteCommand::ToggleLayout)
        )));

        let rust_res = build_palette_items("rust", &tabs, &storage, 12);
        assert!(rust_res
            .iter()
            .any(|i| matches!(i.kind, PaletteItemKind::Bookmark(_))));
        assert!(rust_res
            .iter()
            .any(|i| matches!(i.kind, PaletteItemKind::History(_))));

        let capped = build_palette_items("", &tabs, &storage, 5);
        assert_eq!(capped.len(), 5);
    }
}
