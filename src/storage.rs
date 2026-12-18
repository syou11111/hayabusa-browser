use rusqlite::{Connection, params};
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub url: String,
    pub title: String,
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BookmarkBarEntry {
    Folder { name: String, path: String },
    Bookmark { title: String, url: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Bookmark,
    History,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub title: String,
    pub url: String,
}

#[derive(Clone)]
pub struct Storage {
    conn: Arc<Mutex<Connection>>,
}

impl Storage {
    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("[Hayabusa storage] Failed to create {}: {err}", parent.display());
            }
        }
        let conn = Connection::open(path)?;
        let storage = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let conn = Connection::open_in_memory()?;
        let storage = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        storage.init_schema()?;
        Ok(storage)
    }

    fn init_schema(&self) -> Result<(), rusqlite::Error> {
        let guard = self.conn.lock().unwrap();
        guard.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -4000;
             CREATE TABLE IF NOT EXISTS bookmarks (
                 url TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 folder TEXT NOT NULL DEFAULT '',
                 created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS bookmark_folders (
                 path TEXT PRIMARY KEY,
                 created_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS history (
                 url TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 visit_count INTEGER NOT NULL DEFAULT 1,
                 last_visited INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_bookmarks_created ON bookmarks(created_at DESC);
             CREATE INDEX IF NOT EXISTS idx_history_rank ON history(visit_count DESC, last_visited DESC);",
        )?;
        // Safe migration for existing databases created before `folder` column existed
        let _ = guard.execute(
            "ALTER TABLE bookmarks ADD COLUMN folder TEXT NOT NULL DEFAULT ''",
            [],
        );
        Ok(())
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        if !is_storable_url(url) {
            return false;
        }
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        guard
            .query_row(
                "SELECT 1 FROM bookmarks WHERE url = ?1 LIMIT 1",
                params![url],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// Toggles a bookmark for `url`. Returns `true` if now bookmarked, `false` if removed or invalid.
    pub fn toggle_bookmark(&self, url: &str, title: &str) -> bool {
        if !is_storable_url(url) {
            return false;
        }
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        let exists = guard
            .query_row(
                "SELECT 1 FROM bookmarks WHERE url = ?1 LIMIT 1",
                params![url],
                |_| Ok(()),
            )
            .is_ok();
        if exists {
            if let Err(err) = guard.execute("DELETE FROM bookmarks WHERE url = ?1", params![url]) {
                eprintln!("[Hayabusa storage] Failed to delete bookmark: {err}");
            }
            false
        } else {
            let clean_title = if title.trim().is_empty() { url } else { title.trim() };
            let now = unix_now();
            if let Err(err) = guard.execute(
                "INSERT OR REPLACE INTO bookmarks (url, title, folder, created_at) VALUES (?1, ?2, '', ?3)",
                params![url, clean_title, now],
            ) {
                eprintln!("[Hayabusa storage] Failed to save bookmark: {err}");
            }
            true
        }
    }

    pub fn add_bookmark_in_folder(&self, url: &str, title: &str, folder: &str) -> bool {
        if !is_storable_url(url) {
            return false;
        }
        let norm_folder = normalize_folder_path(folder);
        if !norm_folder.is_empty() {
            self.create_folder(&norm_folder);
        }
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        let clean_title = if title.trim().is_empty() { url } else { title.trim() };
        let now = unix_now();
        guard
            .execute(
                "INSERT OR REPLACE INTO bookmarks (url, title, folder, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![url, clean_title, norm_folder, now],
            )
            .is_ok()
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn move_bookmark(&self, url: &str, target_folder: &str) -> bool {
        let norm_folder = normalize_folder_path(target_folder);
        if !norm_folder.is_empty() {
            self.create_folder(&norm_folder);
        }
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        guard
            .execute(
                "UPDATE bookmarks SET folder = ?2 WHERE url = ?1",
                params![url, norm_folder],
            )
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn create_folder(&self, raw_path: &str) -> bool {
        let norm = normalize_folder_path(raw_path);
        if norm.is_empty() {
            return false;
        }
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        let now = unix_now();
        let mut prefix = String::new();
        for seg in norm.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(seg);
            let _ = guard.execute(
                "INSERT OR IGNORE INTO bookmark_folders (path, created_at) VALUES (?1, ?2)",
                params![prefix, now],
            );
        }
        true
    }

    pub fn delete_folder(&self, raw_path: &str) -> bool {
        let norm = normalize_folder_path(raw_path);
        if norm.is_empty() {
            return false;
        }
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        let child_like = format!("{norm}/%");
        let _ = guard.execute(
            "DELETE FROM bookmarks WHERE folder = ?1 OR folder LIKE ?2",
            params![norm, child_like],
        );
        let removed = guard
            .execute(
                "DELETE FROM bookmark_folders WHERE path = ?1 OR path LIKE ?2",
                params![norm, child_like],
            )
            .unwrap_or(0);
        removed > 0
    }

    pub fn list_all_folders(&self) -> Vec<String> {
        let Ok(guard) = self.conn.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = guard.prepare(
            "SELECT path FROM bookmark_folders ORDER BY path COLLATE NOCASE ASC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0)) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    /// Lists direct child folders (sorted by name) and direct child bookmarks inside `folder`.
    pub fn list_dir(&self, folder: &str) -> (Vec<(String, String)>, Vec<BookmarkEntry>) {
        let norm = normalize_folder_path(folder);
        let all_folders = self.list_all_folders();
        let mut child_folders = Vec::new();
        for f in all_folders {
            let parent = parent_folder_path(&f);
            if parent == norm {
                let name = f.rsplit('/').next().unwrap_or(&f).to_string();
                child_folders.push((name, f));
            }
        }

        let Ok(guard) = self.conn.lock() else {
            return (child_folders, Vec::new());
        };
        let Ok(mut stmt) = guard.prepare(
            "SELECT url, title, folder FROM bookmarks WHERE folder = ?1 ORDER BY created_at DESC",
        ) else {
            return (child_folders, Vec::new());
        };
        let Ok(rows) = stmt.query_map(params![norm], |row| {
            Ok(BookmarkEntry {
                url: row.get(0)?,
                title: row.get(1)?,
                folder: row.get(2)?,
            })
        }) else {
            return (child_folders, Vec::new());
        };
        let bookmarks: Vec<BookmarkEntry> = rows.filter_map(Result::ok).collect();
        (child_folders, bookmarks)
    }

    /// Returns root-level items for the Bookmarks Bar (folders first, then bookmarks).
    pub fn list_bookmark_bar_items(&self, limit: usize) -> Vec<BookmarkBarEntry> {
        let (folders, bookmarks) = self.list_dir("");
        let mut out = Vec::with_capacity((folders.len() + bookmarks.len()).min(limit));
        for (name, path) in folders {
            if out.len() >= limit {
                break;
            }
            out.push(BookmarkBarEntry::Folder { name, path });
        }
        for bm in bookmarks {
            if out.len() >= limit {
                break;
            }
            let title = if bm.title.is_empty() {
                bm.url.clone()
            } else {
                bm.title
            };
            out.push(BookmarkBarEntry::Bookmark { title, url: bm.url });
        }
        out
    }

    pub fn remove_bookmark(&self, url: &str) -> bool {
        let Ok(guard) = self.conn.lock() else {
            return false;
        };
        guard
            .execute("DELETE FROM bookmarks WHERE url = ?1", params![url])
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub fn list_bookmarks(&self, query: &str, limit: usize) -> Vec<BookmarkEntry> {
        let Ok(guard) = self.conn.lock() else {
            return Vec::new();
        };
        let pattern = like_pattern(query);
        let Ok(mut stmt) = guard.prepare(
            "SELECT url, title, folder FROM bookmarks
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
             ORDER BY created_at DESC
             LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![pattern, limit as i64], |row| {
            Ok(BookmarkEntry {
                url: row.get(0)?,
                title: row.get(1)?,
                folder: row.get(2)?,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    pub fn record_visit(&self, url: &str, title: &str) {
        if !is_storable_url(url) {
            return;
        }
        let Ok(guard) = self.conn.lock() else {
            return;
        };
        let now = unix_now();
        let clean_title = title.trim();
        let _ = guard.execute(
            "INSERT INTO history (url, title, visit_count, last_visited)
             VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(url) DO UPDATE SET
                 visit_count = history.visit_count + 1,
                 last_visited = excluded.last_visited,
                 title = CASE WHEN length(excluded.title) > 0 THEN excluded.title ELSE history.title END",
            params![url, clean_title, now],
        );
    }

    pub fn update_title(&self, url: &str, title: &str) {
        let clean_title = title.trim();
        if !is_storable_url(url) || clean_title.is_empty() {
            return;
        }
        if let Ok(guard) = self.conn.lock() {
            let _ = guard.execute(
                "UPDATE history SET title = ?2 WHERE url = ?1",
                params![url, clean_title],
            );
        }
    }

    pub fn search_history(&self, query: &str, limit: usize) -> Vec<HistoryEntry> {
        let Ok(guard) = self.conn.lock() else {
            return Vec::new();
        };
        let pattern = like_pattern(query);
        let Ok(mut stmt) = guard.prepare(
            "SELECT url, title, visit_count FROM history
             WHERE url LIKE ?1 ESCAPE '\\' OR title LIKE ?1 ESCAPE '\\'
             ORDER BY visit_count DESC, last_visited DESC
             LIMIT ?2",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map(params![pattern, limit as i64], |row| {
            Ok(HistoryEntry {
                url: row.get(0)?,
                title: row.get(1)?,
                visit_count: row.get(2)?,
            })
        }) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok).collect()
    }

    pub fn clear_history(&self) {
        if let Ok(guard) = self.conn.lock() {
            let _ = guard.execute("DELETE FROM history", []);
        }
    }

    pub fn autocomplete(&self, query: &str, limit: usize) -> Vec<Suggestion> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Vec::new();
        }
        let Ok(guard) = self.conn.lock() else {
            return Vec::new();
        };
        let pat = like_pattern(trimmed);
        let mut results = Vec::with_capacity(limit);
        let mut seen = HashSet::new();

        if let Ok(mut stmt) = guard.prepare(
            "SELECT url, title FROM bookmarks
             WHERE title LIKE ?1 ESCAPE '\\' OR url LIKE ?1 ESCAPE '\\'
             ORDER BY created_at DESC LIMIT ?2",
        ) {
            if let Ok(rows) = stmt.query_map(params![pat, limit as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }) {
                for (url, title) in rows.flatten() {
                    if seen.insert(url.clone()) {
                        results.push(Suggestion {
                            kind: SuggestionKind::Bookmark,
                            title: if title.is_empty() { url.clone() } else { title },
                            url,
                        });
                        if results.len() >= limit {
                            return results;
                        }
                    }
                }
            }
        }

        if let Ok(mut stmt) = guard.prepare(
            "SELECT url, title FROM history
             WHERE title LIKE ?1 ESCAPE '\\' OR url LIKE ?1 ESCAPE '\\'
             ORDER BY visit_count DESC, last_visited DESC LIMIT ?2",
        ) {
            if let Ok(rows) = stmt.query_map(params![pat, limit as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            }) {
                for (url, title) in rows.flatten() {
                    if seen.insert(url.clone()) {
                        results.push(Suggestion {
                            kind: SuggestionKind::History,
                            title: if title.is_empty() { url.clone() } else { title },
                            url,
                        });
                        if results.len() >= limit {
                            return results;
                        }
                    }
                }
            }
        }

        results
    }
}

pub fn normalize_folder_path(raw: &str) -> String {
    raw.replace('\\', "/")
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .collect::<Vec<_>>()
        .join("/")
}

pub fn parent_folder_path(path: &str) -> String {
    let norm = normalize_folder_path(path);
    match norm.rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

fn is_storable_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn like_pattern(query: &str) -> String {
    let q = query.trim();
    if q.is_empty() {
        return "%".to_string();
    }
    let mut escaped = String::with_capacity(q.len() + 4);
    escaped.push('%');
    for ch in q.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped.push('%');
    escaped
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bookmark_toggle_and_list() {
        let st = Storage::open_in_memory().unwrap();
        assert!(!st.is_bookmarked("https://rust-lang.org"));
        assert!(st.toggle_bookmark("https://rust-lang.org", "Rust Programming Language"));
        assert!(st.is_bookmarked("https://rust-lang.org"));
        assert_eq!(st.list_bookmarks("rust", 10).len(), 1);

        assert!(!st.toggle_bookmark("https://rust-lang.org", "Rust"));
        assert!(!st.is_bookmarked("https://rust-lang.org"));
        assert_eq!(st.list_bookmarks("rust", 10).len(), 0);

        assert!(st.toggle_bookmark("https://docs.rs", "Docs.rs"));
        assert!(st.remove_bookmark("https://docs.rs"));
        assert!(!st.remove_bookmark("https://docs.rs"));
        assert!(!st.is_bookmarked("https://docs.rs"));
    }

    #[test]
    fn bookmark_folders_hierarchy_and_move() {
        let st = Storage::open_in_memory().unwrap();
        assert!(st.create_folder("Work/Rust"));
        assert_eq!(st.list_all_folders(), vec!["Work", "Work/Rust"]);

        assert!(st.add_bookmark_in_folder("https://rust-lang.org", "Rust", "Work/Rust"));
        assert!(st.add_bookmark_in_folder("https://google.com", "Google", ""));

        let (root_folders, root_bms) = st.list_dir("");
        assert_eq!(root_folders, vec![("Work".to_string(), "Work".to_string())]);
        assert_eq!(root_bms.len(), 1);
        assert_eq!(root_bms[0].url, "https://google.com");

        assert!(st.move_bookmark("https://google.com", "Work"));
        let (work_folders, work_bms) = st.list_dir("Work");
        assert_eq!(work_folders, vec![("Rust".to_string(), "Work/Rust".to_string())]);
        assert_eq!(work_bms.len(), 1);
        assert_eq!(work_bms[0].url, "https://google.com");

        assert!(st.delete_folder("Work"));
        assert!(st.list_all_folders().is_empty());
        assert!(st.list_bookmarks("", 10).is_empty());
    }

    #[test]
    fn history_upsert_title_and_clear() {
        let st = Storage::open_in_memory().unwrap();
        st.record_visit("https://example.com", "");
        st.record_visit("https://example.com", "Example");
        st.update_title("https://example.com", "Example Domain");

        let rows = st.search_history("example", 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].visit_count, 2);
        assert_eq!(rows[0].title, "Example Domain");

        st.clear_history();
        assert!(st.search_history("", 10).is_empty());
    }

    #[test]
    fn autocomplete_prioritizes_bookmarks_and_deduplicates() {
        let st = Storage::open_in_memory().unwrap();
        st.record_visit("https://docs.rs/reqwest", "reqwest - Rust");
        st.record_visit("https://crates.io/crates/adblock", "adblock - crates.io");
        st.toggle_bookmark("https://docs.rs/reqwest", "Reqwest Docs");

        let suggestions = st.autocomplete("req", 5);
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].kind, SuggestionKind::Bookmark);
        assert_eq!(suggestions[0].title, "Reqwest Docs");

        let all = st.autocomplete("https://", 5);
        assert_eq!(all.len(), 2);
    }
}
