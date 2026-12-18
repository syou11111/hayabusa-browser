use crate::clipboard::get_clipboard_text;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

#[cfg(windows)]
pub const WM_HAYABUSA_COMPANION_CMD: u32 = WM_APP + 106;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompanionTab {
    pub win_idx: usize,
    pub tab_idx: usize,
    pub title: String,
    pub url: String,
    pub active: bool,
    pub is_private: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompanionSnapshot {
    pub tabs: Vec<CompanionTab>,
    pub active_url: String,
    pub active_title: String,
    pub lite_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum CompanionCommand {
    SwitchTab { win_idx: usize, tab_idx: usize },
    CloseTab { win_idx: usize, tab_idx: usize },
    NewTab,
    ReopenTab,
    Back,
    Forward,
    Reload,
    ToggleLayout,
    ToggleLite,
    OpenUrl { url: String },
    SetClipboard { text: String },
}

struct SharedCompanion {
    snapshot: Mutex<CompanionSnapshot>,
    version: AtomicU64,
    commands: Mutex<VecDeque<CompanionCommand>>,
    running: Arc<AtomicBool>,
    connect_url: Mutex<Option<String>>,
    token: Mutex<String>,
}

#[derive(Clone)]
pub struct CompanionServer {
    inner: Arc<SharedCompanion>,
}

impl CompanionServer {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(SharedCompanion {
                snapshot: Mutex::new(CompanionSnapshot::default()),
                version: AtomicU64::new(1),
                commands: Mutex::new(VecDeque::new()),
                running: Arc::new(AtomicBool::new(false)),
                connect_url: Mutex::new(None),
                token: Mutex::new(String::new()),
            }),
        }
    }

    pub fn is_running(&self) -> bool {
        self.inner.running.load(Ordering::Relaxed)
    }

    pub fn connect_url(&self) -> Option<String> {
        self.inner.connect_url.lock().ok()?.clone()
    }

    pub fn update_snapshot(&self, snap: CompanionSnapshot) {
        if let Ok(mut g) = self.inner.snapshot.lock() {
            *g = snap;
        }
        self.inner.version.fetch_add(1, Ordering::Relaxed);
    }

    pub fn drain_commands(&self) -> Vec<CompanionCommand> {
        let Ok(mut g) = self.inner.commands.lock() else {
            return Vec::new();
        };
        g.drain(..).collect()
    }

    pub fn stop(&self) {
        self.inner.running.store(false, Ordering::Relaxed);
        if let Ok(mut g) = self.inner.connect_url.lock() {
            *g = None;
        }
    }

    #[cfg(windows)]
    pub fn start(&self, notify_hwnd: HWND) -> Result<String, String> {
        let hwnd_raw = notify_hwnd.0 as isize;
        let on_cmd: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let hwnd = HWND(hwnd_raw as _);
            unsafe {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_HAYABUSA_COMPANION_CMD,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
        self.start_with_notify(on_cmd)
    }

    pub fn start_with_notify(&self, on_cmd: Arc<dyn Fn() + Send + Sync>) -> Result<String, String> {
        if self.is_running() {
            if let Some(url) = self.connect_url() {
                return Ok(url);
            }
        }

        let listener = TcpListener::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let lan_ip = detect_lan_ip();
        let token = generate_token();
        let url = format!("http://{lan_ip}:{port}/?t={token}");

        if let Ok(mut tg) = self.inner.token.lock() {
            *tg = token;
        }
        if let Ok(mut ug) = self.inner.connect_url.lock() {
            *ug = Some(url.clone());
        }
        self.inner.running.store(true, Ordering::Relaxed);

        let inner = self.inner.clone();
        std::thread::Builder::new()
            .name("hb-companion".to_string())
            .spawn(move || {
                while inner.running.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let inner_c = inner.clone();
                            let on_cmd_c = on_cmd.clone();
                            std::thread::spawn(move || {
                                handle_client(stream, &inner_c, &*on_cmd_c);
                            });
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(80));
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(url)
    }
}

fn detect_lan_ip() -> String {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                return addr.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

fn generate_token() -> String {
    let mut bytes = [0u8; 24];
    if getrandom::getrandom(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(123456789);
        let pid = std::process::id() as u128;
        let mixed = nanos ^ pid.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (mixed >> ((i % 16) * 8)) as u8;
        }
    }
    let mut out = String::with_capacity(48);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn extract_query_token(target: &str) -> Option<&str> {
    let (_, query) = target.split_once('?')?;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "t" {
                return Some(v);
            }
        }
    }
    None
}

fn handle_client(mut stream: TcpStream, inner: &Arc<SharedCompanion>, on_cmd: &(dyn Fn() + Send + Sync)) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));

    let Some((method, target, body)) = read_http_request(&mut stream) else {
        return;
    };

    let expected_token = inner.token.lock().map(|g| g.clone()).unwrap_or_default();
    if !extract_query_token(&target)
        .is_some_and(|t| crate::userscript::constant_time_eq(t, &expected_token))
    {
        write_response(&mut stream, "403 Forbidden", "text/plain; charset=utf-8", b"Forbidden");
        return;
    }

    let path = target.split('?').next().unwrap_or("/");
    match (method.as_str(), path) {
        ("GET", "/") => {
            let html = COMPANION_HTML.replace("__HB_TOKEN__", &expected_token);
            write_response(&mut stream, "200 OK", "text/html; charset=utf-8", html.as_bytes());
        }
        ("GET", "/api/events") => {
            let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
            if stream.write_all(header.as_bytes()).is_err() {
                return;
            }
            let mut last_ver = 0u64;
            while inner.running.load(Ordering::Relaxed) {
                let cur_ver = inner.version.load(Ordering::Relaxed);
                if cur_ver != last_ver {
                    last_ver = cur_ver;
                    let json = inner
                        .snapshot
                        .lock()
                        .ok()
                        .and_then(|s| serde_json::to_string(&*s).ok())
                        .unwrap_or_else(|| "{}".to_string());
                    let msg = format!("data: {json}\n\n");
                    if stream.write_all(msg.as_bytes()).is_err() || stream.flush().is_err() {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        ("GET", "/api/clipboard") => {
            let clip = get_clipboard_text().unwrap_or_default();
            let active_url = inner
                .snapshot
                .lock()
                .ok()
                .map(|s| s.active_url.clone())
                .unwrap_or_default();
            let payload = serde_json::json!({
                "text": clip,
                "active_url": active_url,
            })
            .to_string();
            write_response(&mut stream, "200 OK", "application/json; charset=utf-8", payload.as_bytes());
        }
        ("POST", "/api/cmd") => {
            if let Ok(cmd) = serde_json::from_slice::<CompanionCommand>(&body) {
                if let Ok(mut q) = inner.commands.lock() {
                    q.push_back(cmd);
                }
                on_cmd();
                write_response(&mut stream, "200 OK", "application/json", b"{\"ok\":true}");
            } else {
                write_response(&mut stream, "400 Bad Request", "text/plain", b"Bad command");
            }
        }
        _ => {
            write_response(&mut stream, "404 Not Found", "text/plain", b"Not Found");
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut buf = Vec::with_capacity(2048);
    let mut tmp = [0u8; 1024];
    let header_end;
    loop {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 32_768 {
            return None;
        }
    }

    let head_str = std::str::from_utf8(&buf[..header_end]).ok()?;
    let mut lines = head_str.lines();
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let mut content_len = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    content_len = content_len.min(1_048_576);

    let mut body = buf[header_end..].to_vec();
    while body.len() < content_len {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_len);

    Some((method, target, body))
}

fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

const COMPANION_HTML: &str = r##"<!doctype html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<title>Hayabusa Companion</title>
<style>
  :root { --bg:#121216; --card:#1c1c23; --bd:#2f2f3b; --tx:#eeeef2; --mut:#9494a0; --acc:#38bdf8; --ok:#34d399; --priv:#a855f7; }
  * { box-sizing:border-box; -webkit-tap-highlight-color:transparent; }
  body { margin:0; padding:12px 12px 96px; font-family:system-ui,-apple-system,sans-serif; background:var(--bg); color:var(--tx); }
  .hdr { display:flex; align-items:center; justify-content:space-between; margin-bottom:10px; }
  .brand { font-weight:700; font-size:15px; letter-spacing:.3px; color:var(--acc); }
  .dot { width:8px; height:8px; border-radius:50%; background:var(--ok); display:inline-block; margin-right:6px; }
  .box { background:var(--card); border:1px solid var(--bd); border-radius:10px; padding:10px; margin-bottom:10px; }
  .row { display:flex; gap:8px; align-items:center; }
  textarea,input { width:100%; background:#14141a; color:var(--tx); border:1px solid var(--bd); border-radius:8px; padding:9px; font-size:14px; }
  button { background:#272732; color:var(--tx); border:1px solid var(--bd); border-radius:8px; padding:10px 12px; font-size:13px; font-weight:600; cursor:pointer; }
  button:active { transform:scale(.97); background:#343444; }
  .btn-acc { background:rgba(56,189,248,.16); border-color:var(--acc); color:var(--acc); }
  .tabs { display:flex; flex-direction:column; gap:6px; }
  .tab { display:flex; align-items:center; justify-content:space-between; background:var(--card); border:1px solid var(--bd); border-radius:9px; padding:10px 12px; }
  .tab.act { border-color:var(--acc); background:rgba(56,189,248,.09); }
  .tab.priv.act { border-color:var(--priv); }
  .tinfo { min-width:0; flex:1; padding-right:8px; }
  .ttitle { font-size:14px; font-weight:600; white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
  .turl { font-size:11px; color:var(--mut); white-space:nowrap; overflow:hidden; text-overflow:ellipsis; }
  .tclose { padding:6px 10px; font-size:14px; color:var(--mut); background:transparent; border:none; }
  .dock { position:fixed; left:0; right:0; bottom:0; background:#16161c; border-top:1px solid var(--bd); padding:8px; display:grid; grid-template-columns:repeat(6,1fr); gap:6px; }
  .dock button { padding:12px 4px; font-size:14px; }
  .lbl { font-size:11px; color:var(--mut); margin-bottom:6px; display:flex; justify-content:space-between; }
</style>
</head>
<body>
<div class="hdr">
  <div><span class="dot" id="dot"></span><span class="brand">Hayabusa Companion</span></div>
  <span id="liteState" style="font-size:12px;color:var(--mut)"></span>
</div>

<div class="box">
  <div class="lbl"><span>テキスト / URL 送受信</span><span id="pcUrlHint"></span></div>
  <textarea id="txt" rows="2" placeholder="スマホのテキストやURLをここへ貼り付け..."></textarea>
  <div class="row" style="margin-top:8px">
    <button class="btn-acc" style="flex:1" onclick="sendUrl()">URLを開く</button>
    <button style="flex:1" onclick="sendClip()">PCへコピー</button>
    <button style="flex:1" onclick="pullFromPc()">PCから取得</button>
  </div>
</div>

<div class="lbl" style="padding:0 2px"><span>開いているタブ</span><span id="tabCount">0</span></div>
<div class="tabs" id="tabs"></div>

<div class="dock">
  <button onclick="cmd('back')">←</button>
  <button onclick="cmd('forward')">→</button>
  <button onclick="cmd('reload')">↻</button>
  <button onclick="cmd('new_tab')">+Tab</button>
  <button onclick="cmd('toggle_layout')">縦/横</button>
  <button onclick="cmd('toggle_lite')">⚡</button>
</div>

<script>
const T = "__HB_TOKEN__";
function cmd(name, extra = {}) {
  return fetch("/api/cmd?t=" + encodeURIComponent(T), {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(Object.assign({ cmd: name }, extra))
  });
}
function sendUrl() {
  const v = document.getElementById("txt").value.trim();
  if (!v) return;
  cmd("open_url", { url: v });
  document.getElementById("txt").value = "";
}
function sendClip() {
  const v = document.getElementById("txt").value;
  if (!v) return;
  cmd("set_clipboard", { text: v });
}
async function pullFromPc() {
  const r = await fetch("/api/clipboard?t=" + encodeURIComponent(T));
  if (!r.ok) return;
  const d = await r.json();
  const val = d.text || d.active_url || "";
  document.getElementById("txt").value = val;
  if (navigator.clipboard && val) navigator.clipboard.writeText(val).catch(()=>{});
}
function esc(s) {
  return (s||"").replace(/[&<>"']/g, c => ({'&':'&amp;','<':'&lt;','>':'&gt;','"':'&quot;',"'":'&#39;'}[c]));
}
function render(snap) {
  document.getElementById("liteState").textContent = snap.lite_mode ? "⚡軽量ON" : "";
  document.getElementById("tabCount").textContent = snap.tabs.length + " tabs";
  const el = document.getElementById("tabs");
  el.innerHTML = snap.tabs.map(t => `
    <div class="tab ${t.active?'act':''} ${t.is_private?'priv':''}" onclick="cmd('switch_tab',{win_idx:${t.win_idx},tab_idx:${t.tab_idx}})">
      <div class="tinfo">
        <div class="ttitle">${t.is_private?'🕶 ':''}${esc(t.title || t.url)}</div>
        <div class="turl">${esc(t.url)}</div>
      </div>
      <button class="tclose" onclick="event.stopPropagation();cmd('close_tab',{win_idx:${t.win_idx},tab_idx:${t.tab_idx}})">✕</button>
    </div>
  `).join("");
}
const es = new EventSource("/api/events?t=" + encodeURIComponent(T));
es.onmessage = e => { try { render(JSON.parse(e.data)); } catch {} };
es.onerror = () => { document.getElementById("dot").style.background = "#f87171"; };
es.onopen = () => { document.getElementById("dot").style.background = "#34d399"; };
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_token_from_query() {
        assert_eq!(extract_query_token("/?t=abc123"), Some("abc123"));
        assert_eq!(
            extract_query_token("/api/events?foo=1&t=deadbeef&bar=2"),
            Some("deadbeef")
        );
        assert_eq!(extract_query_token("/api/events"), None);
    }

    #[test]
    fn deserializes_companion_commands() {
        let c1: CompanionCommand =
            serde_json::from_str(r#"{"cmd":"switch_tab","win_idx":0,"tab_idx":2}"#).unwrap();
        assert_eq!(c1, CompanionCommand::SwitchTab { win_idx: 0, tab_idx: 2 });

        let c2: CompanionCommand =
            serde_json::from_str(r#"{"cmd":"open_url","url":"https://rust-lang.org"}"#).unwrap();
        assert_eq!(
            c2,
            CompanionCommand::OpenUrl {
                url: "https://rust-lang.org".to_string()
            }
        );
    }

    #[test]
    fn generates_qr_matrix() {
        let code = qrcode::QrCode::new(b"http://192.168.1.10:54321/?t=abcdef0123456789").unwrap();
        assert!(code.width() >= 21);
    }

    #[test]
    fn generates_csprng_tokens() {
        let t1 = generate_token();
        let t2 = generate_token();
        assert_eq!(t1.len(), 48);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(t1, t2);
    }
}
