use reqwest::blocking::Client;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunAt {
    DocumentStart,
    DocumentEnd,
    DocumentIdle,
}

impl Default for RunAt {
    fn default() -> Self {
        Self::DocumentEnd
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Userscript {
    pub id: String,
    pub file_path: PathBuf,
    pub name: String,
    pub namespace: String,
    pub version: String,
    pub description: String,
    pub matches: Vec<String>,
    pub includes: Vec<String>,
    pub excludes: Vec<String>,
    pub run_at: RunAt,
    pub grants: Vec<String>,
    pub enabled: bool,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserscriptSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub match_preview: String,
    pub enabled: bool,
}

impl Userscript {
    pub fn matches_url(&self, raw_url: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let Ok(parsed) = Url::parse(raw_url) else {
            return false;
        };
        let scheme = parsed.scheme();
        if scheme != "http" && scheme != "https" {
            return false;
        }

        // Exclude rules always win
        for ex in &self.excludes {
            if match_pattern(&parsed, raw_url, ex) || glob_match(ex, raw_url) {
                return false;
            }
        }

        if self.matches.is_empty() && self.includes.is_empty() {
            return false;
        }

        for pat in &self.matches {
            if match_pattern(&parsed, raw_url, pat) {
                return true;
            }
        }
        for inc in &self.includes {
            if glob_match(inc, raw_url) {
                return true;
            }
        }
        false
    }

    pub fn summary(&self) -> UserscriptSummary {
        let match_preview = if !self.matches.is_empty() {
            self.matches.join(", ")
        } else if !self.includes.is_empty() {
            self.includes.join(", ")
        } else {
            "(マッチ設定なし)".to_string()
        };
        UserscriptSummary {
            id: self.id.clone(),
            name: self.name.clone(),
            version: self.version.clone(),
            description: self.description.clone(),
            match_preview,
            enabled: self.enabled,
        }
    }
}

pub fn parse_userscript(id: String, file_path: PathBuf, source: String, enabled: bool) -> Userscript {
    let mut name = String::new();
    let mut namespace = String::new();
    let mut version = "1.0".to_string();
    let mut description = String::new();
    let mut matches = Vec::new();
    let mut includes = Vec::new();
    let mut excludes = Vec::new();
    let mut run_at = RunAt::DocumentEnd;
    let mut grants = Vec::new();

    let mut in_meta = false;
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed == "// ==UserScript==" {
            in_meta = true;
            continue;
        }
        if trimmed == "// ==/UserScript==" {
            break;
        }
        if !in_meta {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("//") else {
            continue;
        };
        let rest = rest.trim();
        if !rest.starts_with('@') {
            continue;
        }
        let mut parts = rest.splitn(2, char::is_whitespace);
        let key = parts.next().unwrap_or("").trim();
        let val = parts.next().unwrap_or("").trim();
        if val.is_empty() {
            continue;
        }
        match key {
            "@name" => {
                if name.is_empty() {
                    name = val.to_string();
                }
            }
            "@namespace" => namespace = val.to_string(),
            "@version" => version = val.to_string(),
            "@description" => {
                if description.is_empty() {
                    description = val.to_string();
                }
            }
            "@match" => matches.push(val.to_string()),
            "@include" => includes.push(val.to_string()),
            "@exclude" | "@exclude-match" => excludes.push(val.to_string()),
            "@run-at" => {
                run_at = match val {
                    "document-start" => RunAt::DocumentStart,
                    "document-idle" => RunAt::DocumentIdle,
                    _ => RunAt::DocumentEnd,
                };
            }
            "@grant" => grants.push(val.to_string()),
            _ => {}
        }
    }

    if name.is_empty() {
        name = id.trim_end_matches(".user.js").to_string();
    }

    Userscript {
        id,
        file_path,
        name,
        namespace,
        version,
        description,
        matches,
        includes,
        excludes,
        run_at,
        grants,
        enabled,
        source,
    }
}

/// Chrome/Tampermonkey `@match` pattern matcher.
pub fn match_pattern(parsed: &Url, raw_url: &str, pattern: &str) -> bool {
    let pat = pattern.trim();
    if pat == "<all_urls>" || pat == "*" {
        return true;
    }
    let Some((scheme_pat, rest)) = pat.split_once("://") else {
        return glob_match(pat, raw_url);
    };
    let scheme_ok = match scheme_pat {
        "*" => parsed.scheme() == "http" || parsed.scheme() == "https",
        s => s.eq_ignore_ascii_case(parsed.scheme()),
    };
    if !scheme_ok {
        return false;
    }

    let (host_pat, path_pat) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/*"),
    };

    let host = parsed.host_str().unwrap_or("");
    let host_ok = if host_pat == "*" {
        true
    } else if let Some(suffix) = host_pat.strip_prefix("*.") {
        host.eq_ignore_ascii_case(suffix)
            || host
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", suffix.to_ascii_lowercase()))
    } else {
        host.eq_ignore_ascii_case(host_pat)
    };
    if !host_ok {
        return false;
    }

    let mut url_path = parsed.path().to_string();
    if let Some(q) = parsed.query() {
        url_path.push('?');
        url_path.push_str(q);
    }
    glob_match(path_pat, &url_path)
}

/// Simple `*` wildcard glob matcher (case-sensitive for paths, handles multiple `*`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let p_bytes: Vec<char> = pattern.chars().collect();
    let t_bytes: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t_bytes.len() {
        if pi < p_bytes.len() && p_bytes[pi] == t_bytes[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p_bytes.len() && p_bytes[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p_bytes.len() && p_bytes[pi] == '*' {
        pi += 1;
    }
    pi == p_bytes.len()
}

struct UserscriptInner {
    dir: PathBuf,
    scripts: Vec<Userscript>,
    disabled: HashSet<String>,
}

#[derive(Clone)]
pub struct UserscriptManager {
    inner: Arc<Mutex<UserscriptInner>>,
}

impl UserscriptManager {
    pub fn new(dir: PathBuf, disabled_ids: &[String]) -> Self {
        let _ = fs::create_dir_all(&dir);
        let disabled: HashSet<String> = disabled_ids.iter().cloned().collect();
        let mgr = Self {
            inner: Arc::new(Mutex::new(UserscriptInner {
                dir,
                scripts: Vec::new(),
                disabled,
            })),
        };
        mgr.reload();
        mgr
    }

    pub fn dir(&self) -> PathBuf {
        self.inner.lock().unwrap().dir.clone()
    }

    pub fn reload(&self) {
        let mut guard = self.inner.lock().unwrap();
        let _ = fs::create_dir_all(&guard.dir);
        let mut loaded = Vec::new();
        if let Ok(entries) = fs::read_dir(&guard.dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if !fname.ends_with(".user.js") {
                    continue;
                }
                if let Ok(source) = fs::read_to_string(&path) {
                    let enabled = !guard.disabled.contains(fname);
                    loaded.push(parse_userscript(fname.to_string(), path, source, enabled));
                }
            }
        }
        loaded.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        guard.scripts = loaded;
    }

    pub fn list(&self) -> Vec<UserscriptSummary> {
        let guard = self.inner.lock().unwrap();
        guard.scripts.iter().map(Userscript::summary).collect()
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn counts(&self) -> (usize, usize) {
        let guard = self.inner.lock().unwrap();
        let total = guard.scripts.len();
        let enabled = guard.scripts.iter().filter(|s| s.enabled).count();
        (enabled, total)
    }

    /// Toggles a script's enabled state. Returns updated list of disabled IDs for config persistence.
    pub fn toggle_enabled(&self, id: &str) -> Vec<String> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(sc) = guard.scripts.iter_mut().find(|s| s.id == id) {
            sc.enabled = !sc.enabled;
            if sc.enabled {
                guard.disabled.remove(id);
            } else {
                guard.disabled.insert(id.to_string());
            }
        }
        let mut out: Vec<String> = guard.disabled.iter().cloned().collect();
        out.sort();
        out
    }

    pub fn delete_script(&self, id: &str) -> Result<Vec<String>, String> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(pos) = guard.scripts.iter().position(|s| s.id == id) {
            let path = guard.scripts[pos].file_path.clone();
            if path.exists() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            guard.scripts.remove(pos);
        }
        guard.disabled.remove(id);
        let mut out: Vec<String> = guard.disabled.iter().cloned().collect();
        out.sort();
        Ok(out)
    }

    pub fn create_sample_script(&self) -> Result<PathBuf, String> {
        let dir = self.dir();
        let _ = fs::create_dir_all(&dir);
        let mut path = dir.join("hello-hayabusa.user.js");
        if path.exists() {
            for i in 2..100 {
                let cand = dir.join(format!("hello-hayabusa-{i}.user.js"));
                if !cand.exists() {
                    path = cand;
                    break;
                }
            }
        }
        let sample = r#"// ==UserScript==
// @name         Hayabusa Sample Script
// @namespace    https://hayabusa.local/
// @version      1.0
// @description  example.com でページ右下にバッジを表示するサンプル（自由に編集OK）
// @match        https://example.com/*
// @match        http://example.com/*
// @run-at       document-end
// @grant        GM_addStyle
// @grant        GM_setValue
// @grant        GM_getValue
// ==/UserScript==

(function() {
  'use strict';
  const count = (GM_getValue('visits', 0) || 0) + 1;
  GM_setValue('visits', count);
  GM_addStyle(`
    #hb-sample-badge {
      position: fixed; bottom: 14px; left: 14px; z-index: 2147483646;
      background: #18181b; color: #38bdf8; border: 1px solid #38bdf8;
      padding: 6px 12px; border-radius: 8px; font: 12px/1.3 "Segoe UI", sans-serif;
      box-shadow: 0 4px 16px rgba(0,0,0,0.45);
    }
  `);
  const el = document.createElement('div');
  el.id = 'hb-sample-badge';
  el.textContent = `⚡ Hayabusa UserScript Active (visit #${count})`;
  document.body.appendChild(el);
})();
"#;
        fs::write(&path, sample).map_err(|e| e.to_string())?;
        self.reload();
        Ok(path)
    }

    pub fn open_folder_in_explorer(&self) {
        let dir = self.dir();
        let _ = fs::create_dir_all(&dir);
        #[cfg(windows)]
        {
            let _ = Command::new("explorer.exe").arg(&dir).spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = Command::new("xdg-open").arg(&dir).spawn();
        }
    }

    /// Builds a self-contained JS injection bundle for all enabled scripts matching `url`.
    #[allow(dead_code)]
    pub fn build_injection_bundle(&self, url: &str) -> Option<String> {
        self.build_injection_bundle_with_token(url).map(|(b, _)| b)
    }

    /// Builds a self-contained JS injection bundle and a fresh CSPRNG bridge token.
    pub fn build_injection_bundle_with_token(&self, url: &str) -> Option<(String, String)> {
        let matched: Vec<Userscript> = {
            let guard = self.inner.lock().unwrap();
            guard
                .scripts
                .iter()
                .filter(|s| s.matches_url(url))
                .cloned()
                .collect()
        };
        if matched.is_empty() {
            return None;
        }

        let token = generate_bridge_token();
        let token_json = serde_json::to_string(&token).unwrap_or_else(|_| "\"\"".to_string());

        let mut bundle = format!(
            r#"(function(){{
  const __hbToken = {token_json};
  if (!window.__hbGmXhrMap) {{
    window.__hbGmXhrMap = new Map();
    window.__hbGmXhrSeq = 1;
    window.__hbGmXhrResolve = function(id, res) {{
      const cb = window.__hbGmXhrMap.get(id);
      if (!cb) return;
      window.__hbGmXhrMap.delete(id);
      try {{
        if (res.error) {{
          if (typeof cb.onerror === "function") cb.onerror(res);
        }} else {{
          if (typeof cb.onload === "function") cb.onload(res);
        }}
      }} catch (e) {{ console.error("[Hayabusa GM_xhr]", e); }}
    }};
  }}
"#,
        );

        for sc in &matched {
            let id_json = serde_json::to_string(&sc.id).unwrap_or_else(|_| "\"script\"".to_string());
            let name_json = serde_json::to_string(&sc.name).unwrap_or_else(|_| "\"\"".to_string());
            let ver_json = serde_json::to_string(&sc.version).unwrap_or_else(|_| "\"1.0\"".to_string());
            let desc_json = serde_json::to_string(&sc.description).unwrap_or_else(|_| "\"\"".to_string());
            let ns_json = serde_json::to_string(&sc.namespace).unwrap_or_else(|_| "\"\"".to_string());

            bundle.push_str(&format!(
                r#"  (function(){{
    const __sid = {id_json};
    const __prefix = "__hb_gm_" + __sid + ":";
    const unsafeWindow = window;
    const GM_info = {{
      scriptHandler: "Hayabusa",
      version: "0.1.0",
      script: {{ name: {name_json}, version: {ver_json}, description: {desc_json}, namespace: {ns_json} }}
    }};
    function GM_addStyle(css) {{
      const s = document.createElement("style");
      s.textContent = String(css || "");
      (document.head || document.documentElement).appendChild(s);
      return s;
    }}
    function GM_getValue(key, defVal) {{
      try {{
        const raw = localStorage.getItem(__prefix + key);
        if (raw === null) return defVal;
        return JSON.parse(raw);
      }} catch {{ return defVal; }}
    }}
    function GM_setValue(key, val) {{
      try {{ localStorage.setItem(__prefix + key, JSON.stringify(val)); }} catch {{}}
    }}
    function GM_deleteValue(key) {{
      try {{ localStorage.removeItem(__prefix + key); }} catch {{}}
    }}
    function GM_listValues() {{
      const out = [];
      try {{
        for (let i = 0; i < localStorage.length; i++) {{
          const k = localStorage.key(i);
          if (k && k.startsWith(__prefix)) out.push(k.slice(__prefix.length));
        }}
      }} catch {{}}
      return out;
    }}
    function GM_setClipboard(text) {{
      try {{
        if (window.chrome && window.chrome.webview) {{
          window.chrome.webview.postMessage(JSON.stringify({{ __hb_gm: "clipboard", token: __hbToken, text: String(text || "") }}));
        }}
      }} catch {{}}
    }}
    function GM_openInTab(url, opts) {{
      const active = (typeof opts === "boolean") ? !opts : (opts && typeof opts.active === "boolean" ? opts.active : true);
      try {{
        if (window.chrome && window.chrome.webview) {{
          window.chrome.webview.postMessage(JSON.stringify({{ __hb_gm: "open_tab", token: __hbToken, url: String(url || ""), active }}));
        }}
      }} catch {{}}
    }}
    function GM_xmlhttpRequest(details) {{
      if (!details || !details.url) return;
      const reqId = window.__hbGmXhrSeq++;
      window.__hbGmXhrMap.set(reqId, details);
      try {{
        if (window.chrome && window.chrome.webview) {{
          window.chrome.webview.postMessage(JSON.stringify({{
            __hb_gm: "xhr",
            token: __hbToken,
            reqId,
            method: String(details.method || "GET"),
            url: String(details.url),
            headers: details.headers || {{}},
            data: details.data != null ? String(details.data) : null
          }}));
        }}
      }} catch (e) {{
        window.__hbGmXhrMap.delete(reqId);
      }}
    }}
    function GM_log() {{
      console.log.apply(console, ["[" + GM_info.script.name + "]"].concat(Array.from(arguments)));
    }}
    const GM = {{
      info: GM_info,
      addStyle: (css) => Promise.resolve(GM_addStyle(css)),
      getValue: (k, d) => Promise.resolve(GM_getValue(k, d)),
      setValue: (k, v) => Promise.resolve(GM_setValue(k, v)),
      deleteValue: (k) => Promise.resolve(GM_deleteValue(k)),
      listValues: () => Promise.resolve(GM_listValues()),
      setClipboard: (t) => Promise.resolve(GM_setClipboard(t)),
      openInTab: (u, o) => GM_openInTab(u, o),
      xmlHttpRequest: (d) => GM_xmlhttpRequest(d)
    }};
    try {{
{source}
    }} catch (err) {{
      console.error("[Hayabusa UserScript Error: " + GM_info.script.name + "]", err);
    }}
  }})();
"#,
                source = sc.source
            ));
        }

        bundle.push_str("})();");
        Some((bundle, token))
    }
}

pub fn generate_bridge_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::getrandom(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = ((nanos >> ((i % 16) * 8)) as u8) ^ ((i as u8).wrapping_mul(0x5a));
        }
    }
    let mut out = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ba = a.as_bytes();
    let bb = b.as_bytes();
    if ba.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ba.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn is_allowed_web_url(raw: &str) -> bool {
    Url::parse(raw).is_ok_and(|u| matches!(u.scheme(), "http" | "https"))
}

#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn same_http_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (Url::parse(a), Url::parse(b)) else {
        return false;
    };
    if !matches!(ua.scheme(), "http" | "https") || !matches!(ub.scheme(), "http" | "https") {
        return false;
    }
    ua.origin() == ub.origin()
}

#[derive(Debug, Deserialize)]
#[serde(tag = "__hb_gm")]
pub enum GmWebMessage {
    #[serde(rename = "clipboard")]
    Clipboard {
        #[serde(default)]
        token: String,
        text: String,
    },
    #[serde(rename = "open_tab")]
    OpenTab {
        #[serde(default)]
        token: String,
        url: String,
        active: bool,
    },
    #[serde(rename = "xhr")]
    Xhr {
        #[serde(default)]
        token: String,
        #[serde(rename = "reqId")]
        req_id: u64,
        method: String,
        url: String,
        #[serde(default)]
        headers: HashMap<String, String>,
        data: Option<String>,
    },
}

impl GmWebMessage {
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn token(&self) -> &str {
        match self {
            Self::Clipboard { token, .. }
            | Self::OpenTab { token, .. }
            | Self::Xhr { token, .. } => token,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GmXhrResponse {
    pub status: u16,
    #[serde(rename = "statusText")]
    pub status_text: String,
    #[serde(rename = "responseText")]
    pub response_text: String,
    #[serde(rename = "finalUrl")]
    pub final_url: String,
    pub error: Option<String>,
}

pub fn execute_gm_xhr(
    method: &str,
    url: &str,
    headers: &HashMap<String, String>,
    data: Option<&str>,
) -> GmXhrResponse {
    if !is_allowed_web_url(url) {
        return GmXhrResponse {
            status: 0,
            status_text: String::new(),
            response_text: String::new(),
            final_url: url.to_string(),
            error: Some("Blocked URL scheme".to_string()),
        };
    }
    let parsed_method = Method::from_bytes(method.trim().to_ascii_uppercase().as_bytes())
        .unwrap_or(Method::GET);
    let client = match Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return GmXhrResponse {
                status: 0,
                status_text: String::new(),
                response_text: String::new(),
                final_url: url.to_string(),
                error: Some(e.to_string()),
            };
        }
    };

    let mut req = client.request(parsed_method, url);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(body) = data {
        req = req.body(body.to_string());
    }

    match req.send() {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let status_text = resp.status().canonical_reason().unwrap_or("").to_string();
            let final_url = resp.url().to_string();
            let response_text = resp.text().unwrap_or_default();
            GmXhrResponse {
                status,
                status_text,
                response_text,
                final_url,
                error: None,
            }
        }
        Err(e) => GmXhrResponse {
            status: 0,
            status_text: String::new(),
            response_text: String::new(),
            final_url: url.to_string(),
            error: Some(e.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tampermonkey_metadata_and_matches_urls() {
        let src = r#"
// ==UserScript==
// @name         YouTube Enhancer
// @namespace    https://example.com
// @version      2.1
// @description  Clean up YouTube UI
// @match        https://*.youtube.com/*
// @exclude      https://music.youtube.com/*
// @run-at       document-idle
// @grant        GM_addStyle
// @grant        GM_xmlhttpRequest
// ==/UserScript==
console.log("hi");
"#;
        let sc = parse_userscript(
            "yt.user.js".to_string(),
            PathBuf::from("yt.user.js"),
            src.to_string(),
            true,
        );
        assert_eq!(sc.name, "YouTube Enhancer");
        assert_eq!(sc.version, "2.1");
        assert_eq!(sc.run_at, RunAt::DocumentIdle);
        assert!(sc.matches_url("https://www.youtube.com/watch?v=123"));
        assert!(sc.matches_url("https://youtube.com/"));
        assert!(!sc.matches_url("https://music.youtube.com/"));
        assert!(!sc.matches_url("https://google.com/"));
    }

    #[test]
    fn glob_and_all_urls_match() {
        let src = r#"
// ==UserScript==
// @name   All Sites
// @match  <all_urls>
// ==/UserScript==
"#;
        let sc = parse_userscript("all.user.js".into(), PathBuf::from("all.user.js"), src.into(), true);
        assert!(sc.matches_url("https://docs.rs/reqwest"));
        assert!(sc.matches_url("http://localhost:8080/test"));
        assert!(!sc.matches_url("about:blank"));
    }

    #[test]
    fn manager_creates_sample_toggles_and_builds_bundle() {
        let tmp = std::env::temp_dir().join(format!("hb_us_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let mgr = UserscriptManager::new(tmp.clone(), &[]);
        assert_eq!(mgr.counts(), (0, 0));

        let created = mgr.create_sample_script().unwrap();
        assert!(created.exists());
        assert_eq!(mgr.counts(), (1, 1));

        let bundle = mgr.build_injection_bundle("https://example.com/page");
        assert!(bundle.is_some());
        let js = bundle.unwrap();
        assert!(js.contains("GM_addStyle"));
        assert!(js.contains("GM_xmlhttpRequest"));
        assert!(mgr.build_injection_bundle("https://google.com/").is_none());

        let disabled = mgr.toggle_enabled("hello-hayabusa.user.js");
        assert_eq!(disabled, vec!["hello-hayabusa.user.js".to_string()]);
        assert_eq!(mgr.counts(), (0, 1));
        assert!(mgr.build_injection_bundle("https://example.com/page").is_none());

        let after_del = mgr.delete_script("hello-hayabusa.user.js").unwrap();
        assert!(after_del.is_empty());
        assert_eq!(mgr.counts(), (0, 0));
        assert!(!created.exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn bridge_token_and_origin_validation() {
        let t1 = generate_bridge_token();
        let t2 = generate_bridge_token();
        assert_eq!(t1.len(), 32);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t1, t2);

        assert!(constant_time_eq(&t1, &t1));
        assert!(!constant_time_eq(&t1, &t2));
        assert!(!constant_time_eq("abc", "abcd"));

        assert!(is_allowed_web_url("https://example.com/path"));
        assert!(is_allowed_web_url("http://localhost:8080/"));
        assert!(!is_allowed_web_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_allowed_web_url("javascript:alert(1)"));
        assert!(!is_allowed_web_url("data:text/html,hi"));

        assert!(same_http_origin(
            "https://example.com/a?x=1",
            "https://example.com/b#y"
        ));
        assert!(!same_http_origin(
            "https://example.com:8443/a",
            "https://example.com/a"
        ));
        assert!(!same_http_origin(
            "http://example.com/a",
            "https://example.com/a"
        ));
        assert!(!same_http_origin(
            "https://evil.com/a",
            "https://example.com/a"
        ));
    }

    #[test]
    fn injection_bundle_embeds_token_and_parses_gm_message() {
        let tmp = std::env::temp_dir().join(format!("hb_us_tok_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        let mgr = UserscriptManager::new(tmp.clone(), &[]);
        let _ = mgr.create_sample_script().unwrap();

        let (bundle, token) = mgr
            .build_injection_bundle_with_token("https://example.com/page")
            .unwrap();
        assert!(bundle.contains(&token));

        let raw = format!(r#"{{"__hb_gm":"clipboard","token":"{token}","text":"hello"}}"#);
        let parsed: GmWebMessage = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.token(), token);

        let _ = fs::remove_dir_all(&tmp);
    }
}
