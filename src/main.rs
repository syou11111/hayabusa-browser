#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adblock_engine;
mod clipboard;
mod companion;
mod config;
mod downloader;
#[cfg(windows)]
mod extension;
#[cfg(target_os = "linux")]
mod linux_ui;
mod navigation;
mod palette;
mod storage;
mod tab_manager;
mod translator;
#[cfg(windows)]
mod ui;
mod userscript;
#[cfg(windows)]
mod webview;

#[cfg(windows)]
fn main() {
    use crate::adblock_engine::AdblockService;
    use crate::companion::CompanionServer;
    use crate::config::{AppConfig, db_path, extensions_dir, userscripts_dir, webview_data_dir};
    use crate::downloader::DownloadManager;
    use crate::extension::ExtensionManager;
    use crate::navigation::resolve_startup_arg;
    use crate::storage::Storage;
    use crate::ui::window::BrowserApp;
    use crate::userscript::UserscriptManager;
    use crate::webview::create_shared_environment;
    use std::rc::Rc;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, TranslateMessage,
    };

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let config = AppConfig::load();
    let adblock = AdblockService::new(
        config.adblock_enabled,
        config.lite_mode,
        config.adblock_whitelist.clone(),
    );
    adblock.set_lite_mode(config.lite_level);
    adblock.spawn_background_update();

    let storage = Storage::open(&db_path()).unwrap_or_else(|_| {
        Storage::open_in_memory().expect("failed to initialize fallback in-memory storage")
    });
    let downloader = DownloadManager::new();
    let companion = CompanionServer::new();
    let userscripts = UserscriptManager::new(userscripts_dir(), &config.disabled_userscripts);
    let extensions = ExtensionManager::new(extensions_dir(), &config.disabled_extensions);
    let enable_extensions = extensions.counts().1 > 0;

    let mut is_private = false;
    let mut raw_target: Option<String> = None;
    for arg in std::env::args().skip(1) {
        if arg.eq_ignore_ascii_case("--inprivate") || arg.eq_ignore_ascii_case("--private") {
            is_private = true;
        } else if !arg.starts_with('-') && raw_target.is_none() {
            raw_target = Some(arg);
        }
    }
    let initial_url = raw_target.map(|raw| {
        resolve_startup_arg(&raw, &config.search_engine_url, &config.homepage)
    });

    let browser_args = config.build_browser_args();
    let app = BrowserApp::init(
        config,
        adblock,
        storage,
        downloader,
        companion,
        userscripts,
        extensions,
        enable_extensions,
    );
    BrowserApp::open_new_window(&app, initial_url, is_private);

    let app_weak = Rc::downgrade(&app);
    let _ = create_shared_environment(&webview_data_dir(), enable_extensions, &browser_args, move |res| {
        if let Ok(env) = res {
            if let Some(app_rc) = app_weak.upgrade() {
                BrowserApp::set_environment(&app_rc, env);
            }
        }
    });

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        CoUninitialize();
    }
}

#[cfg(target_os = "linux")]
fn main() {
    linux_ui::run();
}
