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
    pub bookmarks_bar_visible: bool,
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
            max_loaded_tabs: 12,
            suspend_after_secs: 180,
            adblock_enabled: true,
            lite_mode: false,
            bookmarks_bar_visible: true,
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
            if let Ok(cfg) = toml::from_str::<Self>(&content) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(serialized) = toml::to_string_pretty(self) {
            let _ = fs::write(path, serialized);
        }
    }
}
