use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub const UBLOCK_ORIGIN_LITE_CWS_ID: &str = "ddkjiahejlhfcafbddmgiahcphecmpfh";

#[derive(Debug, Clone)]
pub struct ExtensionEntry {
    pub id: String,
    pub folder_path: PathBuf,
    pub webview_ext_id: Option<String>,
    pub name: String,
    pub version: String,
    pub description: String,
    pub manifest_version: u32,
    pub default_popup: Option<String>,
    pub options_page: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub has_popup: bool,
    pub enabled: bool,
    pub loaded_in_webview: bool,
}

impl ExtensionEntry {
    pub fn summary(&self) -> ExtensionSummary {
        ExtensionSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            description: self.description.clone(),
            has_popup: self.default_popup.is_some() || self.options_page.is_some(),
            enabled: self.enabled,
            loaded_in_webview: self.webview_ext_id.is_some(),
        }
    }

    pub fn ui_entry_page(&self) -> Option<String> {
        self.default_popup
            .clone()
            .or_else(|| self.options_page.clone())
    }
}

/// Extracts a 32-character Chrome Web Store extension ID (`a`..=`p`) from either a raw ID or CWS URL.
pub fn extract_cws_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_cws_id(trimmed) {
        return Some(trimmed.to_ascii_lowercase());
    }
    let without_q = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    for seg in without_q.split('/').rev() {
        if is_cws_id(seg) {
            return Some(seg.to_ascii_lowercase());
        }
    }
    None
}

fn is_cws_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b.to_ascii_lowercase()))
}

/// Finds the byte offset of the ZIP payload inside a CRX3, CRX2, or raw ZIP buffer.
pub fn crx_zip_offset(data: &[u8]) -> Result<usize, String> {
    if data.len() >= 4 && &data[0..4] == b"PK\x03\x04" {
        return Ok(0);
    }
    if data.len() < 12 || &data[0..4] != b"Cr24" {
        return Err("有効な CRX または ZIP ファイルではありません".to_string());
    }
    let version = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    match version {
        3 => {
            let header_len = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
            let offset = 12usize
                .checked_add(header_len)
                .ok_or_else(|| "CRX3 header overflow".to_string())?;
            if offset >= data.len() {
                return Err("Truncated CRX3 archive".to_string());
            }
            Ok(offset)
        }
        2 => {
            if data.len() < 16 {
                return Err("Truncated CRX2 header".to_string());
            }
            let pubkey_len = u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize;
            let sig_len = u32::from_le_bytes([data[12], data[13], data[14], data[15]]) as usize;
            let offset = 16usize
                .checked_add(pubkey_len)
                .and_then(|v| v.checked_add(sig_len))
                .ok_or_else(|| "CRX2 header overflow".to_string())?;
            if offset >= data.len() {
                return Err("Truncated CRX2 archive".to_string());
            }
            Ok(offset)
        }
        other => Err(format!("Unsupported CRX version: {other}")),
    }
}

/// Safely extracts a CRX3, CRX2, or ZIP archive into `dest_dir`.
pub fn extract_crx_or_zip(data: &[u8], dest_dir: &Path) -> Result<(), String> {
    let offset = crx_zip_offset(data)?;
    let cursor = Cursor::new(&data[offset..]);
    let mut archive = zip::ZipArchive::new(cursor).map_err(|e| format!("Invalid ZIP: {e}"))?;
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;

    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(rel_path) = file.enclosed_name().map(|p| p.to_path_buf()) else {
            continue;
        };
        if rel_path.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir)) {
            continue;
        }
        let out_path = dest_dir.join(&rel_path);
        if file.is_dir() {
            let _ = fs::create_dir_all(&out_path);
        } else {
            if let Some(parent) = out_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            fs::write(&out_path, buf).map_err(|e| e.to_string())?;
        }
    }

    // Flatten if archive wrapped all files inside a single top-level directory
    if !dest_dir.join("manifest.json").exists() {
        if let Ok(mut entries) = fs::read_dir(dest_dir) {
            if let Some(Ok(first)) = entries.next() {
                if entries.next().is_none()
                    && first.path().is_dir()
                    && first.path().join("manifest.json").exists()
                {
                    let nested = first.path();
                    if let Ok(inner_entries) = fs::read_dir(&nested) {
                        for item in inner_entries.flatten() {
                            let target = dest_dir.join(item.file_name());
                            let _ = fs::rename(item.path(), target);
                        }
                    }
                    let _ = fs::remove_dir_all(&nested);
                }
            }
        }
    }

    if !dest_dir.join("manifest.json").exists() {
        return Err("manifest.json が見つかりませんでした".to_string());
    }
    Ok(())
}

/// Downloads a Chrome extension `.crx` from Chrome Web Store and unpacks it to `extensions_dir/<id>`.
pub fn download_and_extract_cws(input: &str, extensions_dir: &Path) -> Result<(String, PathBuf), String> {
    let ext_id = extract_cws_id(input)
        .ok_or_else(|| "Chrome Web Store の URL または 32文字のIDを入力してください".to_string())?;
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0.6778.109&acceptformat=crx2,crx3&x=id%3D{ext_id}%26uc"
    );
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
        .map_err(|e| e.to_string())?;

    let resp = client.get(&url).send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("ダウンロード失敗: HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().map_err(|e| e.to_string())?;
    if bytes.is_empty() {
        return Err("空の CRX レスポンスでした".to_string());
    }

    let dest = extensions_dir.join(&ext_id);
    if dest.exists() {
        let _ = fs::remove_dir_all(&dest);
    }
    extract_crx_or_zip(&bytes, &dest)?;
    Ok((ext_id, dest))
}

fn load_locale_messages(folder: &Path, default_locale: Option<&str>) -> HashMap<String, String> {
    let mut candidates = vec!["ja".to_string(), "en".to_string(), "en_US".to_string()];
    if let Some(loc) = default_locale {
        candidates.insert(1, loc.to_string());
    }
    for loc in candidates {
        let p = folder.join("_locales").join(&loc).join("messages.json");
        if let Ok(raw) = fs::read_to_string(&p) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) {
                let mut out = HashMap::new();
                for (k, v) in map {
                    if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
                        out.insert(k.to_ascii_lowercase(), msg.to_string());
                    }
                }
                if !out.is_empty() {
                    return out;
                }
            }
        }
    }
    HashMap::new()
}

fn resolve_i18n(raw: &str, msgs: &HashMap<String, String>) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix("__MSG_").and_then(|s| s.strip_suffix("__")) {
        if let Some(val) = msgs.get(&inner.to_ascii_lowercase()) {
            return val.clone();
        }
    }
    trimmed.to_string()
}

pub fn parse_extension_folder(id: String, folder: PathBuf, enabled: bool) -> Option<ExtensionEntry> {
    let manifest_raw = fs::read_to_string(folder.join("manifest.json")).ok()?;
    let val: Value = serde_json::from_str(&manifest_raw).ok()?;
    let default_locale = val.get("default_locale").and_then(|v| v.as_str());
    let msgs = load_locale_messages(&folder, default_locale);

    let name_raw = val.get("name").and_then(|v| v.as_str()).unwrap_or(&id);
    let name = resolve_i18n(name_raw, &msgs);
    let version = val
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0")
        .to_string();
    let desc_raw = val.get("description").and_then(|v| v.as_str()).unwrap_or("");
    let description = resolve_i18n(desc_raw, &msgs);
    let manifest_version = val
        .get("manifest_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(3) as u32;

    let default_popup = val
        .get("action")
        .and_then(|a| a.get("default_popup"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            val.get("browser_action")
                .and_then(|a| a.get("default_popup"))
                .and_then(|v| v.as_str())
        })
        .or_else(|| {
            val.get("page_action")
                .and_then(|a| a.get("default_popup"))
                .and_then(|v| v.as_str())
        })
        .map(|s| s.trim_start_matches('/').to_string())
        .filter(|s| !s.is_empty());

    let options_page = val
        .get("options_ui")
        .and_then(|o| o.get("page"))
        .and_then(|v| v.as_str())
        .or_else(|| val.get("options_page").and_then(|v| v.as_str()))
        .map(|s| s.trim_start_matches('/').to_string())
        .filter(|s| !s.is_empty());

    Some(ExtensionEntry {
        id,
        folder_path: folder,
        webview_ext_id: None,
        name,
        version,
        description,
        manifest_version,
        default_popup,
        options_page,
        enabled,
    })
}

struct ExtensionInner {
    dir: PathBuf,
    entries: Vec<ExtensionEntry>,
    disabled: HashSet<String>,
}

#[derive(Clone)]
pub struct ExtensionManager {
    inner: Arc<Mutex<ExtensionInner>>,
}

impl ExtensionManager {
    pub fn new(dir: PathBuf, disabled_ids: &[String]) -> Self {
        let _ = fs::create_dir_all(&dir);
        let disabled: HashSet<String> = disabled_ids.iter().cloned().collect();
        let mgr = Self {
            inner: Arc::new(Mutex::new(ExtensionInner {
                dir,
                entries: Vec::new(),
                disabled,
            })),
        };
        mgr.reload();
        mgr
    }

    pub fn dir(&self) -> PathBuf {
        self.inner.lock().unwrap().dir.clone()
    }

    /// Scans `extensions_dir`: auto-unpacks any dropped `.crx`/`.zip` files and parses all manifest folders.
    pub fn reload(&self) {
        let mut guard = self.inner.lock().unwrap();
        let _ = fs::create_dir_all(&guard.dir);

        let prev_wv_ids: HashMap<String, String> = guard
            .entries
            .iter()
            .filter_map(|e| e.webview_ext_id.as_ref().map(|w| (e.id.clone(), w.clone())))
            .collect();

        if let Ok(entries) = fs::read_dir(&guard.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if !ext.eq_ignore_ascii_case("crx") && !ext.eq_ignore_ascii_case("zip") {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("ext")
                    .to_string();
                let dest = guard.dir.join(&stem);
                if !dest.exists() {
                    if let Ok(bytes) = fs::read(&path) {
                        if extract_crx_or_zip(&bytes, &dest).is_ok() {
                            let _ = fs::remove_file(&path);
                        }
                    }
                }
            }
        }

        let mut loaded = Vec::new();
        if let Ok(entries) = fs::read_dir(&guard.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(id) = path.file_name().and_then(|n| n.to_str()).map(|s| s.to_string()) else {
                    continue;
                };
                let enabled = !guard.disabled.contains(&id);
                if let Some(mut ext) = parse_extension_folder(id.clone(), path, enabled) {
                    ext.webview_ext_id = prev_wv_ids.get(&id).cloned();
                    loaded.push(ext);
                }
            }
        }
        loaded.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        guard.entries = loaded;
    }

    pub fn list(&self) -> Vec<ExtensionSummary> {
        let guard = self.inner.lock().unwrap();
        guard.entries.iter().map(ExtensionEntry::summary).collect()
    }

    pub fn entries(&self) -> Vec<ExtensionEntry> {
        self.inner.lock().unwrap().entries.clone()
    }

    pub fn get(&self, id: &str) -> Option<ExtensionEntry> {
        self.inner
            .lock()
            .unwrap()
            .entries
            .iter()
            .find(|e| e.id == id)
            .cloned()
    }

    pub fn counts(&self) -> (usize, usize) {
        let guard = self.inner.lock().unwrap();
        let total = guard.entries.len();
        let enabled = guard.entries.iter().filter(|e| e.enabled).count();
        (enabled, total)
    }

    pub fn set_webview_ext_id(&self, id: &str, wv_id: String) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(e) = guard.entries.iter_mut().find(|e| e.id == id) {
            e.webview_ext_id = Some(wv_id);
        }
    }

    /// Toggles enabled state; returns `(new_enabled, webview_ext_id, updated_disabled_ids)`.
    pub fn toggle_enabled(&self, id: &str) -> (bool, Option<String>, Vec<String>) {
        let mut guard = self.inner.lock().unwrap();
        let mut new_enabled = false;
        let mut wv_id = None;
        if let Some(e) = guard.entries.iter_mut().find(|e| e.id == id) {
            e.enabled = !e.enabled;
            new_enabled = e.enabled;
            wv_id = e.webview_ext_id.clone();
            if e.enabled {
                guard.disabled.remove(id);
            } else {
                guard.disabled.insert(id.to_string());
            }
        }
        let mut out: Vec<String> = guard.disabled.iter().cloned().collect();
        out.sort();
        (new_enabled, wv_id, out)
    }

    /// Deletes an unpacked extension folder; returns `(webview_ext_id, updated_disabled_ids)`.
    pub fn delete_extension(&self, id: &str) -> Result<(Option<String>, Vec<String>), String> {
        let mut guard = self.inner.lock().unwrap();
        let mut wv_id = None;
        if let Some(pos) = guard.entries.iter().position(|e| e.id == id) {
            let folder = guard.entries[pos].folder_path.clone();
            wv_id = guard.entries[pos].webview_ext_id.clone();
            if folder.exists() {
                fs::remove_dir_all(&folder).map_err(|e| e.to_string())?;
            }
            guard.entries.remove(pos);
        }
        guard.disabled.remove(id);
        let mut out: Vec<String> = guard.disabled.iter().cloned().collect();
        out.sort();
        Ok((wv_id, out))
    }

    pub fn open_folder_in_explorer(&self) {
        let dir = self.dir();
        let _ = fs::create_dir_all(&dir);
        let _ = Command::new("explorer.exe").arg(&dir).spawn();
    }
}

/// Messages sent from our Plan B `chrome.*` shim inside an Extension Popup WebView2 to Rust.
#[derive(Debug, Deserialize)]
#[serde(tag = "__hb_ext")]
pub enum ExtBridgeMessage {
    #[serde(rename = "tabs_query")]
    TabsQuery {
        #[serde(rename = "reqId")]
        req_id: u64,
        #[serde(default)]
        active: Option<bool>,
    },
    #[serde(rename = "tabs_create")]
    TabsCreate {
        #[serde(rename = "reqId")]
        req_id: u64,
        url: String,
        #[serde(default = "default_true")]
        active: bool,
    },
    #[serde(rename = "tabs_update")]
    TabsUpdate {
        #[serde(rename = "reqId")]
        req_id: u64,
        url: Option<String>,
    },
    #[serde(rename = "tabs_remove")]
    TabsRemove {
        #[serde(rename = "reqId")]
        req_id: u64,
        #[serde(rename = "tabId")]
        tab_id: u64,
    },
    #[serde(rename = "tabs_send_message")]
    TabsSendMessage {
        #[serde(rename = "reqId")]
        req_id: u64,
        message: Value,
    },
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize)]
pub struct ChromeTabInfo {
    pub id: u64,
    pub index: usize,
    pub active: bool,
    pub title: String,
    pub url: String,
    pub pinned: bool,
}

/// Builds the Plan B `window.chrome` polyfill/bridge injected into Extension Popup WebView2 windows.
pub fn build_popup_chrome_bridge_js(ext: &ExtensionEntry) -> String {
    let ext_id = serde_json::to_string(&ext.id).unwrap_or_else(|_| "\"ext\"".to_string());
    let name = serde_json::to_string(&ext.name).unwrap_or_else(|_| "\"\"".to_string());
    let ver = serde_json::to_string(&ext.version).unwrap_or_else(|_| "\"1.0\"".to_string());
    let mv = ext.manifest_version;

    format!(
        r#"(function(){{
  const EXT_ID = {ext_id};
  const STORAGE_PREFIX = "__hb_ext_st_" + EXT_ID + ":";
  const pending = new Map();
  let seq = 1;

  window.__hbExtResolve = function(reqId, result) {{
    const entry = pending.get(reqId);
    if (!entry) return;
    pending.delete(reqId);
    if (entry.cb) {{ try {{ entry.cb(result); }} catch (e) {{ console.error(e); }} }}
    entry.resolve(result);
  }};

  function callHost(payload, cb) {{
    return new Promise((resolve) => {{
      const reqId = seq++;
      pending.set(reqId, {{ resolve, cb: typeof cb === "function" ? cb : null }});
      try {{
        window.chrome.webview.postMessage(JSON.stringify(Object.assign({{ reqId }}, payload)));
      }} catch (e) {{
        pending.delete(reqId);
        resolve(null);
      }}
    }});
  }}

  function makeStorageArea() {{
    return {{
      get(keys, cb) {{
        const out = {{}};
        try {{
          if (keys == null) {{
            for (let i = 0; i < localStorage.length; i++) {{
              const k = localStorage.key(i);
              if (k && k.startsWith(STORAGE_PREFIX)) {{
                out[k.slice(STORAGE_PREFIX.length)] = JSON.parse(localStorage.getItem(k));
              }}
            }}
          }} else if (typeof keys === "string") {{
            const raw = localStorage.getItem(STORAGE_PREFIX + keys);
            if (raw !== null) out[keys] = JSON.parse(raw);
          }} else if (Array.isArray(keys)) {{
            for (const k of keys) {{
              const raw = localStorage.getItem(STORAGE_PREFIX + k);
              if (raw !== null) out[k] = JSON.parse(raw);
            }}
          }} else if (typeof keys === "object") {{
            for (const [k, def] of Object.entries(keys)) {{
              const raw = localStorage.getItem(STORAGE_PREFIX + k);
              out[k] = raw !== null ? JSON.parse(raw) : def;
            }}
          }}
        }} catch {{}}
        if (typeof cb === "function") cb(out);
        return Promise.resolve(out);
      }},
      set(items, cb) {{
        try {{
          for (const [k, v] of Object.entries(items || {{}})) {{
            localStorage.setItem(STORAGE_PREFIX + k, JSON.stringify(v));
          }}
        }} catch {{}}
        if (typeof cb === "function") cb();
        return Promise.resolve();
      }},
      remove(keys, cb) {{
        const list = Array.isArray(keys) ? keys : [keys];
        for (const k of list) {{ try {{ localStorage.removeItem(STORAGE_PREFIX + k); }} catch {{}} }}
        if (typeof cb === "function") cb();
        return Promise.resolve();
      }},
      clear(cb) {{
        const del = [];
        for (let i = 0; i < localStorage.length; i++) {{
          const k = localStorage.key(i);
          if (k && k.startsWith(STORAGE_PREFIX)) del.push(k);
        }}
        for (const k of del) localStorage.removeItem(k);
        if (typeof cb === "function") cb();
        return Promise.resolve();
      }}
    }};
  }}

  window.chrome = window.chrome || {{}};
  window.chrome.runtime = Object.assign(window.chrome.runtime || {{}}, {{
    id: EXT_ID,
    lastError: null,
    getManifest: () => ({{ name: {name}, version: {ver}, manifest_version: {mv} }}),
    getURL: (p) => location.origin + "/" + String(p || "").replace(/^\/+/, ""),
    sendMessage: (msg, cb) => callHost({{ __hb_ext: "tabs_send_message", message: msg }}, cb),
    onMessage: {{ addListener() {{}}, removeListener() {{}} }}
  }});
  window.chrome.tabs = {{
    query: (q, cb) => callHost({{ __hb_ext: "tabs_query", active: q && typeof q.active === "boolean" ? q.active : null }}, cb),
    create: (props, cb) => callHost({{ __hb_ext: "tabs_create", url: String((props && props.url) || "https://www.google.com"), active: props && typeof props.active === "boolean" ? props.active : true }}, cb),
    update: (tabIdOrProps, maybeProps, cb) => {{
      const props = typeof tabIdOrProps === "object" ? tabIdOrProps : (maybeProps || {{}});
      const fn = typeof maybeProps === "function" ? maybeProps : cb;
      return callHost({{ __hb_ext: "tabs_update", url: props.url || null }}, fn);
    }},
    remove: (tabId, cb) => callHost({{ __hb_ext: "tabs_remove", tabId: Array.isArray(tabId) ? Number(tabId[0]) : Number(tabId) }}, cb),
    sendMessage: (_tabId, msg, cb) => callHost({{ __hb_ext: "tabs_send_message", message: msg }}, cb)
  }};
  const area = makeStorageArea();
  window.chrome.storage = {{ local: area, sync: area, session: area }};
  window.chrome.windows = {{
    getCurrent: (cb) => {{
      const win = {{ id: 1, focused: true, type: "normal" }};
      if (typeof cb === "function") cb(win);
      return Promise.resolve(win);
    }}
  }};
  window.chrome.i18n = {{
    getMessage: (k) => String(k || ""),
    getUILanguage: () => "ja"
  }};
  window.browser = window.chrome;
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn extracts_cws_extension_ids() {
        let id = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        assert_eq!(extract_cws_id(id), Some(id.to_string()));
        assert_eq!(
            extract_cws_id(
                "https://chromewebstore.google.com/detail/ublock-origin/cjpalhdlnbpafiamejdnhcphjbkeiagm?hl=ja"
            ),
            Some(id.to_string())
        );
        assert_eq!(
            extract_cws_id(UBLOCK_ORIGIN_LITE_CWS_ID),
            Some(UBLOCK_ORIGIN_LITE_CWS_ID.to_string())
        );
        assert_eq!(extract_cws_id("https://example.com/not-an-id"), None);
    }

    #[test]
    fn unpacks_crx3_and_parses_manifest_with_i18n() {
        let mut zip_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut zip_buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("manifest.json", opts).unwrap();
            zw.write_all(
                br#"{
                  "manifest_version": 3,
                  "name": "__MSG_appName__",
                  "version": "1.2.3",
                  "description": "Test ext",
                  "action": { "default_popup": "popup.html" }
                }"#,
            )
            .unwrap();
            zw.start_file("_locales/ja/messages.json", opts).unwrap();
            zw.write_all(r#"{"appName":{"message":"はやぶさ拡張"}}"#.as_bytes())
                .unwrap();
            zw.start_file("popup.html", opts).unwrap();
            zw.write_all(b"<h1>Popup</h1>").unwrap();
            zw.finish().unwrap();
        }

        let mut crx3 = Vec::new();
        crx3.extend_from_slice(b"Cr24");
        crx3.extend_from_slice(&3u32.to_le_bytes());
        crx3.extend_from_slice(&4u32.to_le_bytes());
        crx3.extend_from_slice(&[0u8; 4]);
        crx3.extend_from_slice(&zip_buf);

        let tmp = std::env::temp_dir().join(format!("hb_ext_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let dest = tmp.join("testext");
        extract_crx_or_zip(&crx3, &dest).unwrap();

        let mgr = ExtensionManager::new(tmp.clone(), &[]);
        assert_eq!(mgr.counts(), (1, 1));
        let list = mgr.list();
        assert_eq!(list[0].name, "はやぶさ拡張");
        assert_eq!(list[0].version, "1.2.3");
        assert!(list[0].has_popup);

        let entry = mgr.get("testext").unwrap();
        let shim = build_popup_chrome_bridge_js(&entry);
        assert!(shim.contains("chrome.tabs"));
        assert!(shim.contains("chrome.storage"));

        let (en, _, disabled) = mgr.toggle_enabled("testext");
        assert!(!en);
        assert_eq!(disabled, vec!["testext".to_string()]);

        let (_, after_del) = mgr.delete_extension("testext").unwrap();
        assert!(after_del.is_empty());
        assert_eq!(mgr.counts(), (0, 0));

        let _ = fs::remove_dir_all(&tmp);
    }
}
