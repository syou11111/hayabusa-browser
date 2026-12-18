use reqwest::blocking::Client;
use reqwest::header::{COOKIE, HeaderMap, HeaderValue, RANGE, REFERER, USER_AGENT};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
#[cfg(windows)]
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

#[cfg(windows)]
pub const WM_HAYABUSA_DOWNLOAD_UPDATE: u32 = WM_APP + 105;

const PARALLEL_THRESHOLD: u64 = 2 * 1024 * 1024; // 2 MiB
const DEFAULT_CHUNKS: usize = 6;
const IO_BUF_SIZE: usize = 64 * 1024;

static NEXT_DL_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadStatus {
    Running,
    Completed,
    Failed(String),
    Canceled,
}

#[derive(Debug, Clone)]
pub struct DownloadEntry {
    pub id: u64,
    pub filename: String,
    pub path: PathBuf,
    pub received: u64,
    pub total: Option<u64>,
    pub speed_bps: u64,
    pub chunks: usize,
    pub status: DownloadStatus,
}

#[derive(Clone)]
pub struct DownloadManager {
    entries: Arc<Mutex<Vec<DownloadEntry>>>,
    cancels: Arc<Mutex<HashMap<u64, Arc<AtomicBool>>>>,
}

impl DownloadManager {
    pub fn new() -> Self {
        Self {
            entries: Arc::new(Mutex::new(Vec::new())),
            cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn latest(&self) -> Option<DownloadEntry> {
        self.entries.lock().ok()?.last().cloned()
    }

    pub fn cancel(&self, id: u64) {
        if let Ok(guard) = self.cancels.lock() {
            if let Some(flag) = guard.get(&id) {
                flag.store(true, Ordering::Relaxed);
            }
        }
    }

    pub fn open_in_explorer(path: &Path) {
        #[cfg(windows)]
        {
            let arg = format!("/select,\"{}\"", path.display());
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg_compat(&arg)
                .spawn();
        }
        #[cfg(not(windows))]
        {
            let target = path.parent().unwrap_or(path);
            let _ = std::process::Command::new("xdg-open").arg(target).spawn();
        }
    }

    #[cfg(windows)]
    pub fn start(
        &self,
        url: String,
        suggested_path: String,
        cookie_header: String,
        referer: String,
        notify_hwnd: HWND,
    ) -> u64 {
        let hwnd_raw = notify_hwnd.0 as isize;
        let on_update: Arc<dyn Fn(u64) + Send + Sync> = Arc::new(move |id| {
            let hwnd = HWND(hwnd_raw as _);
            unsafe {
                let _ = PostMessageW(
                    Some(hwnd),
                    WM_HAYABUSA_DOWNLOAD_UPDATE,
                    WPARAM(id as usize),
                    LPARAM(0),
                );
            }
        });
        self.start_with_notify(url, suggested_path, cookie_header, referer, on_update)
    }

    pub fn start_with_notify(
        &self,
        url: String,
        suggested_path: String,
        cookie_header: String,
        referer: String,
        on_update: Arc<dyn Fn(u64) + Send + Sync>,
    ) -> u64 {
        let id = NEXT_DL_ID.fetch_add(1, Ordering::Relaxed);
        let desired = default_download_path(&suggested_path, &url);
        if let Some(parent) = desired.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let out_path = unique_path(&desired);
        let filename = out_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("download")
            .to_string();

        let cancel_flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.cancels.lock() {
            guard.insert(id, cancel_flag.clone());
        }
        if let Ok(mut guard) = self.entries.lock() {
            guard.push(DownloadEntry {
                id,
                filename,
                path: out_path.clone(),
                received: 0,
                total: None,
                speed_bps: 0,
                chunks: 1,
                status: DownloadStatus::Running,
            });
        }

        let entries = self.entries.clone();
        let cancels = self.cancels.clone();

        std::thread::Builder::new()
            .name(format!("hb-dl-{id}"))
            .spawn(move || {
                let notify = move || {
                    on_update(id);
                };
                notify();

                let result = run_download(
                    id,
                    &url,
                    &out_path,
                    &cookie_header,
                    &referer,
                    &cancel_flag,
                    &entries,
                    &notify,
                );

                if let Ok(mut guard) = entries.lock() {
                    if let Some(entry) = guard.iter_mut().find(|e| e.id == id) {
                        match result {
                            Ok(()) => {
                                entry.status = DownloadStatus::Completed;
                                entry.speed_bps = 0;
                                if let Some(tot) = entry.total {
                                    entry.received = tot;
                                }
                            }
                            Err(DlError::Canceled) => {
                                entry.status = DownloadStatus::Canceled;
                                entry.speed_bps = 0;
                                let _ = fs::remove_file(&out_path);
                            }
                            Err(DlError::Msg(m)) => {
                                entry.status = DownloadStatus::Failed(m);
                                entry.speed_bps = 0;
                                let _ = fs::remove_file(&out_path);
                            }
                        }
                    }
                }
                if let Ok(mut guard) = cancels.lock() {
                    guard.remove(&id);
                }
                notify();
            })
            .ok();

        id
    }
}

#[cfg(windows)]
trait CommandRawExt {
    fn raw_arg_compat(&mut self, arg: &str) -> &mut Self;
}

#[cfg(windows)]
impl CommandRawExt for std::process::Command {
    fn raw_arg_compat(&mut self, arg: &str) -> &mut Self {
        use std::os::windows::process::CommandExt;
        self.raw_arg(arg)
    }
}

fn write_at_offset(file: &File, buf: &[u8], offset: u64) -> std::io::Result<usize> {
    #[cfg(windows)]
    {
        file.seek_write(buf, offset)
    }
    #[cfg(unix)]
    {
        file.write_at(buf, offset)
    }
}

enum DlError {
    Canceled,
    Msg(String),
}

#[allow(clippy::too_many_arguments)]
fn run_download(
    id: u64,
    url: &str,
    out_path: &Path,
    cookie_header: &str,
    referer: &str,
    cancel_flag: &Arc<AtomicBool>,
    entries: &Arc<Mutex<Vec<DownloadEntry>>>,
    notify: &(dyn Fn() + Sync),
) -> Result<(), DlError> {
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 HayabusaBrowser/0.1",
        ),
    );
    if !cookie_header.is_empty() {
        if let Ok(val) = HeaderValue::from_str(cookie_header) {
            headers.insert(COOKIE, val);
        }
    }
    if !referer.is_empty() {
        if let Ok(val) = HeaderValue::from_str(referer) {
            headers.insert(REFERER, val);
        }
    }

    let client = Client::builder()
        .default_headers(headers)
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| DlError::Msg(e.to_string()))?;

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(DlError::Canceled);
    }

    // Probe HEAD for Content-Length & Accept-Ranges
    let mut probe_total: Option<u64> = None;
    let mut supports_ranges = false;
    if let Ok(head_resp) = client.head(url).send() {
        if head_resp.status().is_success() {
            if let Some(len) = head_resp
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
            {
                probe_total = Some(len);
            }
            if let Some(ar) = head_resp
                .headers()
                .get(reqwest::header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok())
            {
                supports_ranges = ar.to_ascii_lowercase().contains("bytes");
            }
        }
    }

    if let (true, Some(total)) = (supports_ranges, probe_total) {
        if total >= PARALLEL_THRESHOLD {
            let chunks = compute_chunks(total, DEFAULT_CHUNKS);
            if chunks.len() > 1 {
                if let Ok(mut guard) = entries.lock() {
                    if let Some(e) = guard.iter_mut().find(|x| x.id == id) {
                        e.total = Some(total);
                        e.chunks = chunks.len();
                    }
                }
                notify();
                return run_parallel_chunks(
                    id,
                    &client,
                    url,
                    out_path,
                    total,
                    &chunks,
                    cancel_flag,
                    entries,
                    notify,
                );
            }
        }
    }

    // Fallback: single fast stream
    run_single_stream(id, &client, url, out_path, probe_total, cancel_flag, entries, notify)
}

#[allow(clippy::too_many_arguments)]
fn run_parallel_chunks(
    id: u64,
    client: &Client,
    url: &str,
    out_path: &Path,
    total: u64,
    chunks: &[(u64, u64)],
    cancel_flag: &Arc<AtomicBool>,
    entries: &Arc<Mutex<Vec<DownloadEntry>>>,
    notify: &(dyn Fn() + Sync),
) -> Result<(), DlError> {
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(out_path)
        .map_err(|e| DlError::Msg(e.to_string()))?;
    file.set_len(total).map_err(|e| DlError::Msg(e.to_string()))?;

    let received = Arc::new(AtomicU64::new(0));
    let start_time = Instant::now();
    let last_notify = Arc::new(Mutex::new(Instant::now()));
    let first_err: Mutex<Option<String>> = Mutex::new(None);

    std::thread::scope(|s| {
        for &(start, end) in chunks {
            let client_ref = client;
            let file_ref = &file;
            let received_ref = &received;
            let cancel_ref = cancel_flag;
            let last_notify_ref = &last_notify;
            let err_ref = &first_err;

            s.spawn(move || {
                let range_hdr = format!("bytes={start}-{end}");
                let mut resp = match client_ref.get(url).header(RANGE, range_hdr).send() {
                    Ok(r) => r,
                    Err(e) => {
                        let mut g = err_ref.lock().unwrap();
                        if g.is_none() {
                            *g = Some(e.to_string());
                        }
                        cancel_ref.store(true, Ordering::Relaxed);
                        return;
                    }
                };
                if resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                    let mut g = err_ref.lock().unwrap();
                    if g.is_none() {
                        *g = Some(format!(
                            "Expected 206 Partial Content for range {start}-{end}, got {}",
                            resp.status()
                        ));
                    }
                    cancel_ref.store(true, Ordering::Relaxed);
                    return;
                }

                let valid_range = resp
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_content_range)
                    .is_some_and(|(cs, ce, ct)| {
                        cs == start && ce == end && ct.is_none_or(|t| t == total)
                    });
                if !valid_range {
                    let mut g = err_ref.lock().unwrap();
                    if g.is_none() {
                        *g = Some(format!(
                            "Invalid or mismatched Content-Range for {start}-{end}/{total}"
                        ));
                    }
                    cancel_ref.store(true, Ordering::Relaxed);
                    return;
                }

                let expected_len = end - start + 1;
                let mut chunk_written: u64 = 0;
                let mut offset = start;
                let mut buf = vec![0u8; IO_BUF_SIZE];
                loop {
                    if cancel_ref.load(Ordering::Relaxed) {
                        return;
                    }
                    match resp.read(&mut buf) {
                        Ok(0) => {
                            if chunk_written != expected_len {
                                let mut g = err_ref.lock().unwrap();
                                if g.is_none() {
                                    *g = Some(format!(
                                        "Truncated range chunk: expected {expected_len}, got {chunk_written}"
                                    ));
                                }
                                cancel_ref.store(true, Ordering::Relaxed);
                            }
                            break;
                        }
                        Ok(n) => {
                            if chunk_written + (n as u64) > expected_len {
                                let mut g = err_ref.lock().unwrap();
                                if g.is_none() {
                                    *g = Some(format!(
                                        "Range chunk exceeded expected length {expected_len}"
                                    ));
                                }
                                cancel_ref.store(true, Ordering::Relaxed);
                                return;
                            }
                            let mut written = 0;
                            while written < n {
                                match write_at_offset(file_ref, &buf[written..n], offset + written as u64) {
                                    Ok(0) => {
                                        let mut g = err_ref.lock().unwrap();
                                        if g.is_none() {
                                            *g = Some("Disk write returned 0".to_string());
                                        }
                                        cancel_ref.store(true, Ordering::Relaxed);
                                        return;
                                    }
                                    Ok(w) => written += w,
                                    Err(e) => {
                                        let mut g = err_ref.lock().unwrap();
                                        if g.is_none() {
                                            *g = Some(e.to_string());
                                        }
                                        cancel_ref.store(true, Ordering::Relaxed);
                                        return;
                                    }
                                }
                            }
                            chunk_written += n as u64;
                            offset += n as u64;
                            let total_rec =
                                received_ref.fetch_add(n as u64, Ordering::Relaxed) + n as u64;

                            if let Ok(mut ln) = last_notify_ref.try_lock() {
                                if ln.elapsed() >= Duration::from_millis(120) {
                                    *ln = Instant::now();
                                    let elapsed = start_time.elapsed().as_secs_f64().max(0.05);
                                    let speed = (total_rec as f64 / elapsed) as u64;
                                    if let Ok(mut guard) = entries.lock() {
                                        if let Some(e) = guard.iter_mut().find(|x| x.id == id) {
                                            e.received = total_rec;
                                            e.speed_bps = speed;
                                        }
                                    }
                                    notify();
                                }
                            }
                        }
                        Err(e) => {
                            let mut g = err_ref.lock().unwrap();
                            if g.is_none() {
                                *g = Some(e.to_string());
                            }
                            cancel_ref.store(true, Ordering::Relaxed);
                            return;
                        }
                    }
                }
            });
        }
    });

    if let Some(err) = first_err.into_inner().unwrap() {
        return Err(DlError::Msg(err));
    }
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(DlError::Canceled);
    }
    file.flush().map_err(|e| DlError::Msg(e.to_string()))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_single_stream(
    id: u64,
    client: &Client,
    url: &str,
    out_path: &Path,
    probe_total: Option<u64>,
    cancel_flag: &Arc<AtomicBool>,
    entries: &Arc<Mutex<Vec<DownloadEntry>>>,
    notify: &(dyn Fn() + Sync),
) -> Result<(), DlError> {
    let mut resp = client
        .get(url)
        .send()
        .map_err(|e| DlError::Msg(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(DlError::Msg(format!("HTTP {}", resp.status())));
    }

    let total = resp.content_length().or(probe_total);
    if let Ok(mut guard) = entries.lock() {
        if let Some(e) = guard.iter_mut().find(|x| x.id == id) {
            e.total = total;
            e.chunks = 1;
        }
    }
    notify();

    let mut file = File::create(out_path).map_err(|e| DlError::Msg(e.to_string()))?;
    let mut buf = vec![0u8; IO_BUF_SIZE];
    let mut received: u64 = 0;
    let start_time = Instant::now();
    let mut last_notify = Instant::now();

    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            return Err(DlError::Canceled);
        }
        let n = resp
            .read(&mut buf)
            .map_err(|e| DlError::Msg(e.to_string()))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| DlError::Msg(e.to_string()))?;
        received += n as u64;

        if last_notify.elapsed() >= Duration::from_millis(120) {
            last_notify = Instant::now();
            let elapsed = start_time.elapsed().as_secs_f64().max(0.05);
            let speed = (received as f64 / elapsed) as u64;
            if let Ok(mut guard) = entries.lock() {
                if let Some(e) = guard.iter_mut().find(|x| x.id == id) {
                    e.received = received;
                    e.speed_bps = speed;
                }
            }
            notify();
        }
    }

    file.flush().map_err(|e| DlError::Msg(e.to_string()))?;
    if let Ok(mut guard) = entries.lock() {
        if let Some(e) = guard.iter_mut().find(|x| x.id == id) {
            e.received = received;
            if e.total.is_none() {
                e.total = Some(received);
            }
        }
    }
    Ok(())
}

pub fn compute_chunks(total_bytes: u64, num_chunks: usize) -> Vec<(u64, u64)> {
    if total_bytes == 0 || num_chunks == 0 {
        return Vec::new();
    }
    let count = (num_chunks as u64).min(total_bytes);
    let base = total_bytes / count;
    let rem = total_bytes % count;
    let mut out = Vec::with_capacity(count as usize);
    let mut offset = 0u64;
    for i in 0..count {
        let len = base + if i < rem { 1 } else { 0 };
        let end = offset + len - 1;
        out.push((offset, end));
        offset = end + 1;
    }
    out
}

pub fn default_download_path(suggested_path: &str, url: &str) -> PathBuf {
    let trimmed = suggested_path.trim();
    if !trimmed.is_empty() {
        return PathBuf::from(trimmed);
    }
    let dl_dir = dirs::download_dir().unwrap_or_else(|| PathBuf::from("."));
    let name = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back())
                .map(|s| s.to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "download.bin".to_string());
    dl_dir.join(name)
}

pub fn unique_path(desired: &Path) -> PathBuf {
    if !desired.exists() {
        return desired.to_path_buf();
    }
    let parent = desired.parent().unwrap_or_else(|| Path::new("."));
    let stem = desired
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("download");
    let ext = desired.extension().and_then(|s| s.to_str());

    for i in 1..10_000 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let cand = parent.join(candidate_name);
        if !cand.exists() {
            return cand;
        }
    }
    desired.to_path_buf()
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_ranges_cover_exact_and_remainder_sizes() {
        let c1 = compute_chunks(120, 6);
        assert_eq!(c1.len(), 6);
        assert_eq!(c1[0], (0, 19));
        assert_eq!(c1[5], (100, 119));

        let c2 = compute_chunks(100, 6);
        assert_eq!(c2.len(), 6);
        assert_eq!(c2.first().unwrap().0, 0);
        assert_eq!(c2.last().unwrap().1, 99);
        for w in c2.windows(2) {
            assert_eq!(w[0].1 + 1, w[1].0);
        }

        let c3 = compute_chunks(3, 6);
        assert_eq!(c3, vec![(0, 0), (1, 1), (2, 2)]);
    }

    #[test]
    fn formats_byte_sizes_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
    }

    #[test]
    fn generates_unique_path_when_file_exists() {
        let dir = std::env::temp_dir().join("hayabusa_dl_unique_test");
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("sample.zip");
        let _ = fs::remove_file(&p);
        assert_eq!(unique_path(&p), p);

        fs::write(&p, b"test").unwrap();
        let next = unique_path(&p);
        assert_eq!(next, dir.join("sample (1).zip"));

        let _ = fs::remove_file(&p);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn validates_content_range_headers() {
        assert_eq!(parse_content_range("bytes 0-99/1000"), Some((0, 99, Some(1000))));
        assert_eq!(parse_content_range("bytes 100-199/*"), Some((100, 199, None)));
        assert_eq!(parse_content_range("items 0-99/1000"), None);
        assert_eq!(parse_content_range("bytes 200-100/1000"), None);
        assert_eq!(parse_content_range("bytes */1000"), None);
        assert_eq!(parse_content_range("malformed"), None);
    }
}

pub fn parse_content_range(header_val: &str) -> Option<(u64, u64, Option<u64>)> {
    let rest = header_val.trim().strip_prefix("bytes ")?.trim();
    let (range_part, total_part) = rest.split_once('/')?;
    let (start_s, end_s) = range_part.split_once('-')?;
    let start: u64 = start_s.trim().parse().ok()?;
    let end: u64 = end_s.trim().parse().ok()?;
    if start > end {
        return None;
    }
    let total = if total_part.trim() == "*" {
        None
    } else {
        let t: u64 = total_part.trim().parse().ok()?;
        if end >= t {
            return None;
        }
        Some(t)
    };
    Some((start, end, total))
}
