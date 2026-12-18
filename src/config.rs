use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TabLayout {
    Horizontal,
    Vertical,
}

impl Default for TabLayout {
    fn default() -> Self {
        Self::Horizontal
    }
}

impl TabLayout {
    pub fn toggled(self) -> Self {
        match self {
            Self::Horizontal => Self::Vertical,
            Self::Vertical => Self::Horizontal,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Dark,
    Light,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::Dark
    }
}

impl ThemeMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiteMode {
    Off,
    EcoSave,
    UltraNoJs,
}

impl Default for LiteMode {
    fn default() -> Self {
        Self::Off
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerformanceProfile {
    Balanced,
    UltraLight,
    Speed,
    Custom,
}

impl Default for PerformanceProfile {
    fn default() -> Self {
        Self::Balanced
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomPerfOptions {
    pub renderer_limit: u32,
    pub process_per_site: bool,
    pub low_end_mode: bool,
    pub optimize_js_size: bool,
    pub disable_spare_renderer: bool,
    pub disable_bf_cache: bool,
    pub extra_browser_args: String,
}

impl Default for CustomPerfOptions {
    fn default() -> Self {
        Self {
            renderer_limit: 4,
            process_per_site: false,
            low_end_mode: false,
            optimize_js_size: false,
            disable_spare_renderer: false,
            disable_bf_cache: false,
            extra_browser_args: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub search_engine_url: String,
    pub homepage: String,
    pub tab_layout: TabLayout,
    pub theme: ThemeMode,
    pub max_loaded_tabs: usize,
    pub suspend_after_secs: u64,
    pub adblock_enabled: bool,
    pub lite_mode: bool,
    pub lite_level: LiteMode,
    pub eco_media_mode: bool,
    pub gpu_enabled: bool,
    pub bookmarks_bar_visible: bool,
    pub performance_profile: PerformanceProfile,
    pub custom_perf: CustomPerfOptions,
    pub adblock_whitelist: Vec<String>,
    pub disabled_userscripts: Vec<String>,
    pub disabled_extensions: Vec<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            search_engine_url: "https://www.google.com/search?q={}".to_string(),
            homepage: "https://www.google.com".to_string(),
            tab_layout: TabLayout::Horizontal,
            theme: ThemeMode::Dark,
            max_loaded_tabs: 6,
            suspend_after_secs: 60,
            adblock_enabled: true,
            lite_mode: false,
            lite_level: LiteMode::Off,
            eco_media_mode: false,
            gpu_enabled: true,
            bookmarks_bar_visible: true,
            performance_profile: PerformanceProfile::Balanced,
            custom_perf: CustomPerfOptions::default(),
            adblock_whitelist: Vec::new(),
            disabled_userscripts: Vec::new(),
            disabled_extensions: Vec::new(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    base.join("HayabusaBrowser")
}

#[cfg(windows)]
pub fn webview_data_dir() -> PathBuf {
    data_dir().join("WebView2Data")
}

#[cfg(target_os = "linux")]
pub fn webkit_data_dir() -> PathBuf {
    data_dir().join("WebKitData")
}

#[allow(dead_code)]
pub fn filters_dir() -> PathBuf {
    data_dir().join("filters")
}

pub fn db_path() -> PathBuf {
    data_dir().join("hayabusa.db")
}

pub fn userscripts_dir() -> PathBuf {
    data_dir().join("userscripts")
}

#[cfg(windows)]
pub fn extensions_dir() -> PathBuf {
    data_dir().join("extensions")
}

impl AppConfig {
    fn config_path() -> PathBuf {
        data_dir().join("config.toml")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            match toml::from_str::<Self>(&content) {
                Ok(mut cfg) => {
                    if cfg.lite_mode && cfg.lite_level == LiteMode::Off {
                        cfg.lite_level = LiteMode::EcoSave;
                    }
                    return cfg;
                }
                Err(err) => {
                    eprintln!("[Hayabusa config] Failed to parse {}: {err}", path.display());
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            if let Err(err) = fs::create_dir_all(parent) {
                eprintln!("[Hayabusa config] Failed to create {}: {err}", parent.display());
                return;
            }
        }
        match toml::to_string_pretty(self) {
            Ok(serialized) => {
                if let Err(err) = fs::write(&path, serialized) {
                    eprintln!("[Hayabusa config] Failed to write {}: {err}", path.display());
                }
            }
            Err(err) => {
                eprintln!("[Hayabusa config] Failed to serialize config: {err}");
            }
        }
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn build_browser_args(&self) -> String {
        let mut args = vec![
            "--disable-background-networking".to_string(),
            "--disable-component-update".to_string(),
            "--disable-default-apps".to_string(),
            "--disable-domain-reliability".to_string(),
            "--disable-breakpad".to_string(),
            "--disable-hang-monitor".to_string(),
            "--disable-sync".to_string(),
            "--metrics-recording-only".to_string(),
            "--no-default-browser-check".to_string(),
            "--no-first-run".to_string(),
        ];

        let mut disabled_features = vec![
            "Translate",
            "AutofillServerCommunication",
            "OptimizationHints",
            "MediaRouter",
        ];

        match self.performance_profile {
            PerformanceProfile::Balanced => {
                args.push("--renderer-process-limit=4".to_string());
                args.push("--disable-speech-api".to_string());
                disabled_features.push("SpareRendererForSitePerProcess");
                if self.eco_media_mode {
                    args.push("--enable-low-end-device-mode".to_string());
                    args.push(
                        "--js-flags=\"--optimize_for_size --max-old-space-size=512\"".to_string(),
                    );
                }
            }
            PerformanceProfile::UltraLight => {
                args.push("--renderer-process-limit=2".to_string());
                args.push("--process-per-site".to_string());
                args.push("--enable-low-end-device-mode".to_string());
                args.push(
                    "--js-flags=\"--optimize_for_size --max-old-space-size=384\"".to_string(),
                );
                args.push("--disable-speech-api".to_string());
                args.push("--disable-print-preview".to_string());
                args.push("--disable-spell-checking".to_string());
                args.push("--disable-notifications".to_string());
                disabled_features.push("SpareRendererForSitePerProcess");
                disabled_features.push("BackForwardCache");
            }
            PerformanceProfile::Speed => {
                if self.eco_media_mode {
                    args.push("--enable-low-end-device-mode".to_string());
                    args.push(
                        "--js-flags=\"--optimize_for_size --max-old-space-size=512\"".to_string(),
                    );
                    disabled_features.push("SpareRendererForSitePerProcess");
                }
            }
            PerformanceProfile::Custom => {
                let c = &self.custom_perf;
                if c.renderer_limit > 0 {
                    args.push(format!("--renderer-process-limit={}", c.renderer_limit));
                }
                if c.process_per_site {
                    args.push("--process-per-site".to_string());
                }
                if c.low_end_mode {
                    args.push("--enable-low-end-device-mode".to_string());
                }
                if c.optimize_js_size {
                    args.push("--js-flags=\"--optimize_for_size\"".to_string());
                }
                if c.disable_spare_renderer {
                    disabled_features.push("SpareRendererForSitePerProcess");
                }
                if c.disable_bf_cache {
                    disabled_features.push("BackForwardCache");
                }
                let extra = c.extra_browser_args.trim();
                if !extra.is_empty() {
                    args.push(extra.to_string());
                }
            }
        }

        if !self.gpu_enabled {
            args.push("--disable-gpu".to_string());
            args.push("--disable-gpu-compositing".to_string());
        }

        args.push(format!("--disable-features={}", disabled_features.join(",")));
        args.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_browser_args_for_all_profiles() {
        let mut cfg = AppConfig::default();
        let balanced = cfg.build_browser_args();
        assert!(balanced.contains("--renderer-process-limit=4"));
        assert!(!balanced.contains("msEdgeSmartScreen"));
        assert!(!balanced.contains("disable-client-side-phishing-detection"));

        cfg.performance_profile = PerformanceProfile::UltraLight;
        let ultra = cfg.build_browser_args();
        assert!(ultra.contains("--renderer-process-limit=2"));
        assert!(ultra.contains("--process-per-site"));
        assert!(ultra.contains("--enable-low-end-device-mode"));
        assert!(ultra.contains("SpareRendererForSitePerProcess"));
        assert!(ultra.contains("BackForwardCache"));

        cfg.performance_profile = PerformanceProfile::Speed;
        let speed = cfg.build_browser_args();
        assert!(!speed.contains("--renderer-process-limit"));
        assert!(!speed.contains("--disable-gpu"));

        cfg.gpu_enabled = false;
        let no_gpu = cfg.build_browser_args();
        assert!(no_gpu.contains("--disable-gpu"));
        assert!(no_gpu.contains("--disable-gpu-compositing"));
        cfg.gpu_enabled = true;

        cfg.performance_profile = PerformanceProfile::Custom;
        cfg.custom_perf = CustomPerfOptions {
            renderer_limit: 3,
            process_per_site: true,
            low_end_mode: false,
            optimize_js_size: true,
            disable_spare_renderer: true,
            disable_bf_cache: false,
            extra_browser_args: "--enable-quic".to_string(),
        };
        let custom = cfg.build_browser_args();
        assert!(custom.contains("--renderer-process-limit=3"));
        assert!(custom.contains("--process-per-site"));
        assert!(custom.contains("--optimize_for_size"));
        assert!(custom.contains("SpareRendererForSitePerProcess"));
        assert!(!custom.contains("BackForwardCache"));
        assert!(custom.contains("--enable-quic"));
    }
}
