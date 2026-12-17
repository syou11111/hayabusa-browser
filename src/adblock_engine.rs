use crate::config::filters_dir;
use crate::navigation::{extract_domain, is_third_party};
use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

const BUILTIN_RULES: &str = r#"
||doubleclick.net^
||googlesyndication.com^
||googleadservices.com^
||adservice.google.com^
||google-analytics.com^
||googletagmanager.com^
||googletagservices.com^
||pagead2.googlesyndication.com^
||ads.yahoo.com^
||yads.c.yimg.jp^
||criteo.com^
||criteo.net^
||taboola.com^
||outbrain.com^
||amazon-adsystem.com^
||connect.facebook.net/en_US/fbevents.js
||ads-twitter.com^
||analytics.twitter.com^
||bat.bing.com^
||scorecardresearch.com^
||quantserve.com^
||hotjar.com^
||mixpanel.com^
||segment.io^
||adnxs.com^
||pubmatic.com^
||rubiconproject.com^
||openx.net^
||popads.net^
||microad.jp^
||adingo.jp^
||nend.net^
"#;

const FILTER_SOURCES: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
];

const CACHE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const ENGINE_CACHE_FILE: &str = "engine.dat";

struct AdblockState {
    engine: Engine,
    enabled: bool,
    whitelist: HashSet<String>,
}

#[derive(Clone)]
pub struct AdblockService {
    state: Arc<RwLock<AdblockState>>,
    enabled_flag: Arc<AtomicBool>,
    lite_mode: Arc<AtomicBool>,
}

impl AdblockService {
    pub fn new(enabled: bool, lite_mode: bool, whitelist: Vec<String>) -> Self {
        // Build only lightweight built-in rules synchronously (~1ms) so startup never blocks
        // on parsing multi-megabyte filter files on the UI thread.
        let engine = Self::build_builtin_engine();
        let whitelist_set = whitelist
            .into_iter()
            .map(|d| d.to_ascii_lowercase())
            .collect();

        Self {
            state: Arc::new(RwLock::new(AdblockState {
                engine,
                enabled,
                whitelist: whitelist_set,
            })),
            enabled_flag: Arc::new(AtomicBool::new(enabled)),
            lite_mode: Arc::new(AtomicBool::new(lite_mode)),
        }
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn is_enabled(&self) -> bool {
        self.enabled_flag.load(Ordering::Relaxed)
    }

    pub fn is_lite_mode(&self) -> bool {
        self.lite_mode.load(Ordering::Relaxed)
    }

    pub fn toggle_lite_mode(&self) -> bool {
        let prev = self.lite_mode.fetch_xor(true, Ordering::Relaxed);
        !prev
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn should_block_for_lite_mode(
        &self,
        request_url: &str,
        source_url: &str,
        resource_type: &str,
    ) -> bool {
        if !self.is_lite_mode() {
            return false;
        }
        match resource_type {
            "image" | "font" | "media" => true,
            "script" => is_third_party(request_url, source_url),
            _ => false,
        }
    }

    fn build_builtin_engine() -> Engine {
        let mut filter_set = FilterSet::new(false);
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
        Engine::new_with_filter_set(filter_set)
    }

    fn build_full_engine(dir: &Path) -> Engine {
        let mut filter_set = FilterSet::new(false);
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());

        for (filename, _) in FILTER_SOURCES {
            let path = dir.join(filename);
            if let Ok(content) = fs::read_to_string(&path) {
                if !content.is_empty() {
                    filter_set.add_filter_list(content, ParseOptions::default());
                }
            }
        }

        Engine::new_with_filter_set(filter_set)
    }

    fn is_engine_cache_fresh(dir: &Path) -> bool {
        let cache_path = dir.join(ENGINE_CACHE_FILE);
        let Ok(cache_mtime) = fs::metadata(&cache_path).and_then(|m| m.modified()) else {
            return false;
        };
        for (filename, _) in FILTER_SOURCES {
            let txt_path = dir.join(filename);
            if let Ok(txt_mtime) = fs::metadata(&txt_path).and_then(|m| m.modified()) {
                if txt_mtime > cache_mtime {
                    return false;
                }
            }
        }
        true
    }

    fn load_or_build_full_engine(dir: &Path) -> Engine {
        let cache_path = dir.join(ENGINE_CACHE_FILE);
        if Self::is_engine_cache_fresh(dir) {
            if let Ok(bytes) = fs::read(&cache_path) {
                let mut eng = Engine::default();
                if eng.deserialize(&bytes).is_ok() {
                    return eng;
                }
            }
        }
        let eng = Self::build_full_engine(dir);
        let _ = fs::write(&cache_path, eng.serialize());
        eng
    }

    /// Spawns a background thread to load cached full lists (using binary engine.dat) after initial paint.
    pub fn spawn_background_update(&self) {
        let service = self.clone();
        std::thread::Builder::new()
            .name("adblock-updater".to_string())
            .spawn(move || {
                // Let WebView2 cold-boot and first paint get priority I/O & CPU first
                std::thread::sleep(Duration::from_millis(1500));

                let dir = filters_dir();
                let _ = fs::create_dir_all(&dir);

                let has_cached = FILTER_SOURCES
                    .iter()
                    .any(|(filename, _)| dir.join(filename).is_file())
                    || dir.join(ENGINE_CACHE_FILE).is_file();
                if has_cached {
                    let cached_engine = Self::load_or_build_full_engine(&dir);
                    if let Ok(mut guard) = service.state.write() {
                        guard.engine = cached_engine;
                    }
                }

                let needs_update = FILTER_SOURCES.iter().any(|(filename, _)| {
                    let path = dir.join(filename);
                    match fs::metadata(&path).and_then(|m| m.modified()) {
                        Ok(modified) => SystemTime::now()
                            .duration_since(modified)
                            .map(|age| age > CACHE_MAX_AGE)
                            .unwrap_or(true),
                        Err(_) => true,
                    }
                });

                if !needs_update {
                    return;
                }

                let Ok(client) = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(15))
                    .user_agent("HayabusaBrowser/0.1")
                    .build()
                else {
                    return;
                };

                let mut updated = false;
                for (filename, url) in FILTER_SOURCES {
                    let path = dir.join(filename);
                    let stale = match fs::metadata(&path).and_then(|m| m.modified()) {
                        Ok(modified) => SystemTime::now()
                            .duration_since(modified)
                            .map(|age| age > CACHE_MAX_AGE)
                            .unwrap_or(true),
                        Err(_) => true,
                    };
                    if !stale {
                        continue;
                    }
                    if let Ok(resp) = client.get(*url).send() {
                        if resp.status().is_success() {
                            if let Ok(text) = resp.text() {
                                if text.len() > 1024 && fs::write(&path, text).is_ok() {
                                    updated = true;
                                }
                            }
                        }
                    }
                }

                if updated {
                    let new_engine = Self::build_full_engine(&dir);
                    let _ = fs::write(dir.join(ENGINE_CACHE_FILE), new_engine.serialize());
                    if let Ok(mut guard) = service.state.write() {
                        guard.engine = new_engine;
                    }
                }
            })
            .ok();
    }

    pub fn should_block(&self, request_url: &str, source_url: &str, resource_type: &str) -> bool {
        let Ok(guard) = self.state.read() else {
            return false;
        };
        if !guard.enabled {
            return false;
        }
        if let Some(domain) = extract_domain(source_url) {
            if guard.whitelist.contains(&domain) {
                return false;
            }
        }
        let Ok(req) = Request::new(request_url, source_url, resource_type, "GET") else {
            return false;
        };
        guard.engine.check_network_request(&req).should_block()
    }

    pub fn is_shield_active_for(&self, source_url: &str) -> bool {
        let Ok(guard) = self.state.read() else {
            return false;
        };
        if !guard.enabled {
            return false;
        }
        if let Some(domain) = extract_domain(source_url) {
            !guard.whitelist.contains(&domain)
        } else {
            true
        }
    }

    #[cfg(target_os = "linux")]
    pub fn toggle_global(&self) -> bool {
        let now = !self.enabled_flag.load(Ordering::Relaxed);
        self.enabled_flag.store(now, Ordering::Relaxed);
        if let Ok(mut guard) = self.state.write() {
            guard.enabled = now;
        }
        now
    }

    /// Toggles blocking for the given domain. Returns true if blocking is now active for that domain.
    pub fn toggle_domain(&self, domain: &str) -> bool {
        let key = domain.to_ascii_lowercase();
        if let Ok(mut guard) = self.state.write() {
            if guard.whitelist.contains(&key) {
                guard.whitelist.remove(&key);
                return guard.enabled;
            } else {
                guard.whitelist.insert(key);
                return false;
            }
        }
        false
    }

    pub fn export_whitelist(&self) -> Vec<String> {
        self.state
            .read()
            .map(|g| g.whitelist.iter().cloned().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_service() -> AdblockService {
        let mut filter_set = FilterSet::new(false);
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
        AdblockService {
            state: Arc::new(RwLock::new(AdblockState {
                engine: Engine::new_with_filter_set(filter_set),
                enabled: true,
                whitelist: HashSet::new(),
            })),
            enabled_flag: Arc::new(AtomicBool::new(true)),
            lite_mode: Arc::new(AtomicBool::new(false)),
        }
    }

    #[test]
    fn fast_enabled_flag_reflects_state() {
        let svc = test_service();
        assert!(svc.is_enabled());
        assert!(!svc.is_lite_mode());
    }

    #[test]
    fn blocks_known_ads_and_allows_normal_traffic() {
        let svc = test_service();
        assert!(svc.should_block(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            "https://example.com/article",
            "script"
        ));
        assert!(!svc.should_block(
            "https://example.com/styles/main.css",
            "https://example.com/article",
            "stylesheet"
        ));
    }

    #[test]
    fn respects_domain_whitelist_toggle() {
        let svc = test_service();
        assert!(svc.is_shield_active_for("https://example.com/news"));

        let active_after = svc.toggle_domain("example.com");
        assert!(!active_after);
        assert!(!svc.is_shield_active_for("https://example.com/news"));
        assert!(!svc.should_block(
            "https://doubleclick.net/pixel.gif",
            "https://example.com/news",
            "image"
        ));

        let active_restored = svc.toggle_domain("example.com");
        assert!(active_restored);
        assert!(svc.should_block(
            "https://doubleclick.net/pixel.gif",
            "https://example.com/news",
            "image"
        ));
    }

    #[test]
    fn lite_mode_blocks_media_fonts_images_and_3p_scripts() {
        let svc = test_service();
        assert!(!svc.should_block_for_lite_mode(
            "https://example.com/pic.png",
            "https://example.com/",
            "image"
        ));

        assert!(svc.toggle_lite_mode());
        assert!(svc.should_block_for_lite_mode(
            "https://example.com/pic.png",
            "https://example.com/",
            "image"
        ));
        assert!(svc.should_block_for_lite_mode(
            "https://example.com/font.woff2",
            "https://example.com/",
            "font"
        ));
        assert!(svc.should_block_for_lite_mode(
            "https://other.net/widget.js",
            "https://example.com/",
            "script"
        ));
        assert!(!svc.should_block_for_lite_mode(
            "https://cdn.example.com/app.js",
            "https://www.example.com/",
            "script"
        ));
        assert!(!svc.should_block_for_lite_mode(
            "https://example.com/style.css",
            "https://example.com/",
            "stylesheet"
        ));
    }

    #[test]
    fn engine_serialize_roundtrip() {
        let mut filter_set = FilterSet::new(false);
        filter_set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
        let eng = Engine::new_with_filter_set(filter_set);
        let bytes = eng.serialize();

        let mut restored = Engine::default();
        assert!(restored.deserialize(&bytes).is_ok());
        let req = Request::new(
            "https://doubleclick.net/ad.js",
            "https://example.com/",
            "script",
            "GET",
        )
        .unwrap();
        assert!(restored.check_network_request(&req).should_block());
    }
}
