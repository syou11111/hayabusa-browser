mod dialogs;

use crate::adblock_engine::AdblockService;
use crate::companion::{CompanionCommand, CompanionServer, CompanionSnapshot, CompanionTab};
use crate::config::{
    AppConfig, PerformanceProfile, TabLayout, ThemeMode, db_path, userscripts_dir, webkit_data_dir,
};
use crate::downloader::{DownloadManager, DownloadStatus, format_bytes};
use crate::navigation::{extract_domain, resolve_input, resolve_startup_arg};
use crate::palette::{PaletteCommand, PaletteItemKind};
use crate::storage::{BookmarkBarEntry, Storage};
use crate::tab_manager::{TabId, TabLifecycle, WindowTabs, next_zoom_in, next_zoom_out};
use crate::translator::{detect_target_lang, translate_batch, translate_text};
use crate::userscript::{GmWebMessage, UserscriptManager, execute_gm_xhr};
use glib::prelude::*;
use gtk::prelude::*;
use serde::Deserialize;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use webkit2gtk::{
    DownloadExt, FindControllerExt, FindOptions, LoadEvent, NavigationPolicyDecisionExt,
    PolicyDecisionExt, PolicyDecisionType, SettingsExt, URIRequestExt, UserContentInjectedFrames,
    UserContentManager, UserContentManagerExt, UserScript, UserScriptInjectionTime, WebContext,
    WebContextExt, WebView, WebViewExt, WebsiteDataManager,
};

const ICON_PNG: &[u8] = include_bytes!("../../assets/hayabusa.png");

const HB_BRIDGE_JS: &str = r#"(function(){
  if (!window.chrome) window.chrome = {};
  if (!window.chrome.webview) {
    window.chrome.webview = {
      postMessage: function(msg) {
        try {
          if (window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.hayabusa) {
            window.webkit.messageHandlers.hayabusa.postMessage(typeof msg === "string" ? msg : JSON.stringify(msg));
          }
        } catch (e) {}
      }
    };
  }
})();"#;

#[derive(Deserialize)]
struct TranslateJsPayload {
    mode: String,
    text: Option<String>,
    items: Option<Vec<String>>,
}

enum TranslateOutput {
    Selection(String),
    Page(Vec<String>),
    Error(String),
}

struct SharedApp {
    config: RefCell<AppConfig>,
    adblock: AdblockService,
    storage: Storage,
    downloader: DownloadManager,
    companion: CompanionServer,
    userscripts: UserscriptManager,
    css_provider: gtk::CssProvider,
    icon: Option<gdk_pixbuf::Pixbuf>,
    windows: RefCell<Vec<Rc<RefCell<BrowserWindow>>>>,
    companion_dirty: Arc<AtomicBool>,
    download_dirty: Arc<AtomicBool>,
    pending_translations: Arc<Mutex<Vec<(TabId, TranslateOutput)>>>,
    pending_gm_xhr: Arc<Mutex<Vec<(TabId, String)>>>,
}

struct BrowserWindow {
    app: Rc<SharedApp>,
    window: gtk::Window,
    is_private: bool,
    web_context: WebContext,
    tabs: WindowTabs,
    webviews: HashMap<TabId, WebView>,
    window_frozen: bool,

    // Layout & chrome containers
    horiz_slot: gtk::Box,
    vert_slot: gtk::Box,
    tabs_scroll: gtk::ScrolledWindow,
    tab_strip: gtk::Box,
    bookmarks_bar: gtk::Box,
    find_bar: gtk::Box,
    dl_bar: gtk::Box,
    stack: gtk::Stack,

    // Toolbar controls
    back_btn: gtk::Button,
    fwd_btn: gtk::Button,
    reload_btn: gtk::Button,
    url_entry: gtk::Entry,
    bookmark_btn: gtk::Button,
    lite_btn: gtk::Button,
    shield_btn: gtk::Button,
    layout_btn: gtk::Button,
    win_freeze_btn: gtk::Button,
    kebab_btn: gtk::MenuButton,

    // Find bar controls
    find_entry: gtk::Entry,
    find_count_lbl: gtk::Label,

    // Download bar controls
    dl_label: gtk::Label,
    dl_open_btn: gtk::Button,
    dl_cancel_btn: gtk::Button,

    updating_url: Rc<Cell<bool>>,
}

fn configure_linux_graphics_env() {
    let is_wsl = std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::fs::read_to_string("/proc/version")
            .map(|v| v.to_ascii_lowercase().contains("microsoft"))
            .unwrap_or(false);
    let no_dri = !std::path::Path::new("/dev/dri").exists();

    if is_wsl && std::env::var_os("GDK_BACKEND").is_none() && std::env::var_os("DISPLAY").is_some() {
        // SAFETY: Called once at process startup before spawning background threads or initializing GTK.
        unsafe { std::env::set_var("GDK_BACKEND", "x11") };
    }
    if (is_wsl || no_dri) && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: Called once at process startup before spawning background threads or initializing GTK.
        unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
    }
}

pub fn run() {
    configure_linux_graphics_env();
    if gtk::init().is_err() {
        eprintln!("Failed to initialize GTK3");
        return;
    }

    let config = AppConfig::load();
    let adblock = AdblockService::new(
        config.adblock_enabled,
        config.lite_mode,
        config.adblock_whitelist.clone(),
    );
    adblock.spawn_background_update();

    let storage = Storage::open(&db_path()).unwrap_or_else(|_| {
        Storage::open_in_memory().expect("failed to initialize fallback in-memory storage")
    });
    let downloader = DownloadManager::new();
    let companion = CompanionServer::new();
    let userscripts = UserscriptManager::new(userscripts_dir(), &config.disabled_userscripts);

    let mut is_private = false;
    let mut raw_target: Option<String> = None;
    for arg in std::env::args().skip(1) {
        if arg.eq_ignore_ascii_case("--inprivate") || arg.eq_ignore_ascii_case("--private") {
            is_private = true;
        } else if !arg.starts_with('-') && raw_target.is_none() {
            raw_target = Some(arg);
        }
    }
    let initial_url = raw_target
        .map(|raw| resolve_startup_arg(&raw, &config.search_engine_url, &config.homepage));

    let css_provider = gtk::CssProvider::new();
    apply_theme_css(&css_provider, config.theme);
    if let Some(screen) = gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &css_provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let icon = load_embedded_icon();
    if let Some(ref pix) = icon {
        gtk::Window::set_default_icon(pix);
    }

    let app = Rc::new(SharedApp {
        config: RefCell::new(config),
        adblock,
        storage,
        downloader,
        companion,
        userscripts,
        css_provider,
        icon,
        windows: RefCell::new(Vec::new()),
        companion_dirty: Arc::new(AtomicBool::new(false)),
        download_dirty: Arc::new(AtomicBool::new(false)),
        pending_translations: Arc::new(Mutex::new(Vec::new())),
        pending_gm_xhr: Arc::new(Mutex::new(Vec::new())),
    });

    open_new_window(&app, initial_url, is_private);

    // Periodic lightweight timer for companion commands, download progress, and translations
    let app_timer = app.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
        if app_timer.download_dirty.swap(false, Ordering::Relaxed) {
            refresh_all_download_bars(&app_timer);
        }
        if app_timer.companion_dirty.swap(false, Ordering::Relaxed) {
            process_companion_commands(&app_timer);
        }
        apply_pending_gm_xhr(&app_timer);
        apply_pending_translations(&app_timer);
        glib::ControlFlow::Continue
    });

    gtk::main();
}

fn load_embedded_icon() -> Option<gdk_pixbuf::Pixbuf> {
    let loader = gdk_pixbuf::PixbufLoader::with_type("png").ok()?;
    loader.write(ICON_PNG).ok()?;
    loader.close().ok()?;
    loader.pixbuf()
}

fn apply_theme_css(provider: &gtk::CssProvider, theme: ThemeMode) {
    let css = match theme {
        ThemeMode::Dark => {
            r#"
window, .hb-chrome { background-color: #18181f; color: #eceef4; }
entry { background-color: #23232e; color: #eceef4; border: 1px solid #353546; border-radius: 6px; padding: 3px 8px; }
entry:focus { border-color: #38bdf8; }
button.hb-btn { background: #23232e; color: #e2e4ec; border: 1px solid #323242; border-radius: 6px; padding: 2px 7px; min-height: 24px; }
button.hb-btn:hover { background: #2e2e3d; border-color: #46465e; }
button.hb-active { background: #1e3a52; color: #38bdf8; border-color: #38bdf8; }
box.hb-tab { background: #20202a; border: 1px solid #2e2e3c; border-radius: 6px; padding: 1px 4px; }
box.hb-tab-active { background: #2b3242; border: 1px solid #38bdf8; border-radius: 6px; padding: 1px 4px; }
box.hb-tab-frozen { opacity: 0.65; }
box.hb-bar { background: #14141a; border-bottom: 1px solid #282834; padding: 3px 6px; }
box.hb-find { background: #1e2430; border-bottom: 2px solid #38bdf8; padding: 4px 8px; }
box.hb-dl { background: #14141a; border-top: 1px solid #282834; padding: 4px 8px; }
.hb-dim { color: #94a3b8; font-size: 11px; }
"#
        }
        ThemeMode::Light => {
            r#"
window, .hb-chrome { background-color: #f4f6fa; color: #18181f; }
entry { background-color: #ffffff; color: #18181f; border: 1px solid #cbd5e1; border-radius: 6px; padding: 3px 8px; }
entry:focus { border-color: #0284c7; }
button.hb-btn { background: #ffffff; color: #1e293b; border: 1px solid #cbd5e1; border-radius: 6px; padding: 2px 7px; min-height: 24px; }
button.hb-btn:hover { background: #e2e8f0; }
button.hb-active { background: #e0f2fe; color: #0284c7; border-color: #0284c7; }
box.hb-tab { background: #e9edf5; border: 1px solid #cbd5e1; border-radius: 6px; padding: 1px 4px; }
box.hb-tab-active { background: #ffffff; border: 1px solid #0284c7; border-radius: 6px; padding: 1px 4px; }
box.hb-tab-frozen { opacity: 0.65; }
box.hb-bar { background: #e9edf5; border-bottom: 1px solid #cbd5e1; padding: 3px 6px; }
box.hb-find { background: #e0f2fe; border-bottom: 2px solid #0284c7; padding: 4px 8px; }
box.hb-dl { background: #e9edf5; border-top: 1px solid #cbd5e1; padding: 4px 8px; }
.hb-dim { color: #475569; font-size: 11px; }
"#
        }
    };
    let _ = provider.load_from_data(css.as_bytes());
}

fn create_web_context(is_private: bool) -> WebContext {
    if is_private {
        WebContext::new_ephemeral()
    } else {
        let base = webkit_data_dir();
        let data_dir = base.join("data");
        let cache_dir = base.join("cache");
        let _ = std::fs::create_dir_all(&data_dir);
        let _ = std::fs::create_dir_all(&cache_dir);
        let manager = WebsiteDataManager::builder()
            .base_data_directory(&data_dir.to_string_lossy().to_string())
            .base_cache_directory(&cache_dir.to_string_lossy().to_string())
            .build();
        WebContext::with_website_data_manager(&manager)
    }
}

fn open_new_window(app: &Rc<SharedApp>, initial_url: Option<String>, is_private: bool) {
    let homepage = app.config.borrow().homepage.clone();
    let start_url = initial_url.unwrap_or(homepage);

    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    let title = if is_private {
        "Hayabusa Browser [シークレット]"
    } else {
        "Hayabusa Browser"
    };
    window.set_title(title);
    window.set_default_size(1160, 740);
    if let Some(ref pix) = app.icon {
        window.set_icon(Some(pix));
    }
    window.style_context().add_class("hb-chrome");

    let web_context = create_web_context(is_private);
    {
        let dl_mgr = app.downloader.clone();
        let dl_dirty = app.download_dirty.clone();
        web_context.connect_download_started(move |_, dl| {
            if let Some(req) = dl.request() {
                if let Some(uri) = req.uri() {
                    let uri_str = uri.to_string();
                    if uri_str.starts_with("http://") || uri_str.starts_with("https://") {
                        dl.cancel();
                        let dirty = dl_dirty.clone();
                        dl_mgr.start_with_notify(
                            uri_str,
                            String::new(),
                            String::new(),
                            String::new(),
                            Arc::new(move |_| dirty.store(true, Ordering::Relaxed)),
                        );
                    }
                }
            }
        });
    }

    // Main outer vertical layout
    let outer_vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);

    // Top Navigation Bar
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    toolbar.style_context().add_class("hb-bar");

    let back_btn = gtk::Button::with_label("←");
    let fwd_btn = gtk::Button::with_label("→");
    let reload_btn = gtk::Button::with_label("↻");
    for b in [&back_btn, &fwd_btn, &reload_btn] {
        b.style_context().add_class("hb-btn");
    }

    let url_entry = gtk::Entry::new();
    url_entry.set_hexpand(true);
    url_entry.set_placeholder_text(Some("URLまたはGoogle検索語句を入力 (Ctrl+L)"));

    let completion = gtk::EntryCompletion::new();
    let comp_store = gtk::ListStore::new(&[String::static_type(), String::static_type()]);
    completion.set_model(Some(&comp_store));
    completion.set_text_column(0);
    completion.set_match_func(|_, _, _| true);
    url_entry.set_completion(Some(&completion));

    let bookmark_btn = gtk::Button::with_label("☆");
    let lite_btn = gtk::Button::with_label("⚡");
    let shield_btn = gtk::Button::with_label("🛡");
    let layout_label = if app.config.borrow().tab_layout == TabLayout::Horizontal {
        "縦"
    } else {
        "横"
    };
    let layout_btn = gtk::Button::with_label(layout_label);
    let win_freeze_btn = gtk::Button::with_label("❄ 凍結");
    let kebab_btn = gtk::MenuButton::new();
    kebab_btn.set_label("⋮");
    for b in [&bookmark_btn, &lite_btn, &shield_btn, &layout_btn, &win_freeze_btn] {
        b.style_context().add_class("hb-btn");
    }
    kebab_btn.style_context().add_class("hb-btn");

    toolbar.pack_start(&back_btn, false, false, 0);
    toolbar.pack_start(&fwd_btn, false, false, 0);
    toolbar.pack_start(&reload_btn, false, false, 0);
    toolbar.pack_start(&url_entry, true, true, 2);
    toolbar.pack_start(&bookmark_btn, false, false, 0);
    toolbar.pack_start(&lite_btn, false, false, 0);
    toolbar.pack_start(&shield_btn, false, false, 0);
    toolbar.pack_start(&layout_btn, false, false, 0);
    toolbar.pack_start(&win_freeze_btn, false, false, 0);
    toolbar.pack_start(&kebab_btn, false, false, 0);

    let horiz_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    horiz_slot.style_context().add_class("hb-bar");

    let bookmarks_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bookmarks_bar.style_context().add_class("hb-bar");

    let find_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    find_bar.style_context().add_class("hb-find");
    let find_lbl = gtk::Label::new(Some("🔍 検索:"));
    let find_entry = gtk::Entry::new();
    find_entry.set_width_chars(24);
    let find_count_lbl = gtk::Label::new(Some("0件"));
    let find_prev_btn = gtk::Button::with_label("▲");
    let find_next_btn = gtk::Button::with_label("▼");
    let find_close_btn = gtk::Button::with_label("×");
    for b in [&find_prev_btn, &find_next_btn, &find_close_btn] {
        b.style_context().add_class("hb-btn");
    }
    find_bar.pack_start(&find_lbl, false, false, 0);
    find_bar.pack_start(&find_entry, false, false, 0);
    find_bar.pack_start(&find_count_lbl, false, false, 2);
    find_bar.pack_start(&find_prev_btn, false, false, 0);
    find_bar.pack_start(&find_next_btn, false, false, 0);
    find_bar.pack_end(&find_close_btn, false, false, 0);

    // Body container (vertical tab sidebar on left + content stack on right)
    let body_hbox = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let vert_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    vert_slot.set_size_request(210, -1);
    vert_slot.style_context().add_class("hb-bar");

    let tabs_scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    tabs_scroll.set_hexpand(true);
    let tab_strip = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tabs_scroll.add(&tab_strip);

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    // Frozen tab placeholder page
    let frozen_page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    frozen_page.set_valign(gtk::Align::Center);
    frozen_page.set_halign(gtk::Align::Center);
    let frozen_msg = gtk::Label::new(Some("❄ このタブはメモリ節約のため凍結されています"));
    let frozen_resume_btn = gtk::Button::with_label("クリックしてタブを再開");
    frozen_resume_btn.style_context().add_class("hb-active");
    frozen_page.pack_start(&frozen_msg, false, false, 0);
    frozen_page.pack_start(&frozen_resume_btn, false, false, 0);
    stack.add_named(&frozen_page, "frozen");

    body_hbox.pack_start(&vert_slot, false, false, 0);
    body_hbox.pack_start(&stack, true, true, 0);

    // Bottom Download Bar
    let dl_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    dl_bar.style_context().add_class("hb-dl");
    let dl_label = gtk::Label::new(Some(""));
    dl_label.set_xalign(0.0);
    dl_label.set_hexpand(true);
    let dl_open_btn = gtk::Button::with_label("📁 フォルダ");
    let dl_cancel_btn = gtk::Button::with_label("× 中止");
    dl_open_btn.style_context().add_class("hb-btn");
    dl_cancel_btn.style_context().add_class("hb-btn");
    dl_bar.pack_start(&dl_label, true, true, 0);
    dl_bar.pack_end(&dl_cancel_btn, false, false, 0);
    dl_bar.pack_end(&dl_open_btn, false, false, 0);

    outer_vbox.pack_start(&toolbar, false, false, 0);
    outer_vbox.pack_start(&horiz_slot, false, false, 0);
    outer_vbox.pack_start(&bookmarks_bar, false, false, 0);
    outer_vbox.pack_start(&find_bar, false, false, 0);
    outer_vbox.pack_start(&body_hbox, true, true, 0);
    outer_vbox.pack_start(&dl_bar, false, false, 0);
    window.add(&outer_vbox);

    let win_rc = Rc::new(RefCell::new(BrowserWindow {
        app: app.clone(),
        window: window.clone(),
        is_private,
        web_context,
        tabs: WindowTabs::new(start_url),
        webviews: HashMap::new(),
        window_frozen: false,
        horiz_slot,
        vert_slot,
        tabs_scroll,
        tab_strip,
        bookmarks_bar,
        find_bar: find_bar.clone(),
        dl_bar: dl_bar.clone(),
        stack,
        back_btn: back_btn.clone(),
        fwd_btn: fwd_btn.clone(),
        reload_btn: reload_btn.clone(),
        url_entry: url_entry.clone(),
        bookmark_btn: bookmark_btn.clone(),
        lite_btn: lite_btn.clone(),
        shield_btn: shield_btn.clone(),
        layout_btn: layout_btn.clone(),
        win_freeze_btn: win_freeze_btn.clone(),
        kebab_btn: kebab_btn.clone(),
        find_entry: find_entry.clone(),
        find_count_lbl,
        dl_label,
        dl_open_btn: dl_open_btn.clone(),
        dl_cancel_btn: dl_cancel_btn.clone(),
        updating_url: Rc::new(Cell::new(false)),
    }));

    app.windows.borrow_mut().push(win_rc.clone());

    wire_window_signals(&win_rc, &completion, &comp_store, &frozen_resume_btn, &find_prev_btn, &find_next_btn, &find_close_btn);
    apply_layout_slot(&win_rc);
    refresh_bookmarks_bar(&win_rc);
    ensure_active_tab_loaded(&win_rc);
    refresh_tabs_ui(&win_rc);
    refresh_toolbar_ui(&win_rc);

    window.show_all();
    find_bar.hide();
    dl_bar.hide();
    if !app.config.borrow().bookmarks_bar_visible {
        win_rc.borrow().bookmarks_bar.hide();
    }
    let layout = app.config.borrow().tab_layout;
    if layout == TabLayout::Horizontal {
        win_rc.borrow().vert_slot.hide();
    } else {
        win_rc.borrow().horiz_slot.hide();
    }
}

fn wire_window_signals(
    win_rc: &Rc<RefCell<BrowserWindow>>,
    completion: &gtk::EntryCompletion,
    comp_store: &gtk::ListStore,
    frozen_resume_btn: &gtk::Button,
    find_prev_btn: &gtk::Button,
    find_next_btn: &gtk::Button,
    find_close_btn: &gtk::Button,
) {
    let w = win_rc.borrow();

    // Window delete event
    {
        let wrc = win_rc.clone();
        w.window.connect_delete_event(move |win, _| {
            let app = wrc.borrow().app.clone();
            {
                let mut wins = app.windows.borrow_mut();
                wins.retain(|item| !Rc::ptr_eq(item, &wrc));
            }
            if app.windows.borrow().is_empty() {
                app.companion.stop();
                gtk::main_quit();
            }
            let _ = win;
            glib::Propagation::Proceed
        });
    }

    // Back / Forward / Reload
    {
        let wrc = win_rc.clone();
        w.back_btn.connect_clicked(move |_| {
            if let Some(wv) = active_webview(&wrc) {
                wv.go_back();
            }
        });
    }
    {
        let wrc = win_rc.clone();
        w.fwd_btn.connect_clicked(move |_| {
            if let Some(wv) = active_webview(&wrc) {
                wv.go_forward();
            }
        });
    }
    {
        let wrc = win_rc.clone();
        w.reload_btn.connect_clicked(move |_| {
            if let Some(wv) = active_webview(&wrc) {
                if wv.is_loading() {
                    wv.stop_loading();
                } else {
                    wv.reload();
                }
            }
        });
    }

    // Address bar navigate & autocomplete
    {
        let wrc = win_rc.clone();
        w.url_entry.connect_activate(move |entry| {
            let raw = entry.text().to_string();
            navigate_active_tab(&wrc, &raw);
        });
    }
    {
        let wrc = win_rc.clone();
        let store = comp_store.clone();
        w.url_entry.connect_changed(move |entry| {
            let (updating, storage) = {
                let br = wrc.borrow();
                (br.updating_url.get(), br.app.storage.clone())
            };
            if updating {
                return;
            }
            store.clear();
            let q = entry.text().to_string();
            if q.trim().is_empty() {
                return;
            }
            for sug in storage.autocomplete(&q, 8) {
                let disp = format!("{} — {}", sug.url, sug.title);
                store.insert_with_values(None, &[(0, &disp), (1, &sug.url)]);
            }
        });
    }
    {
        let wrc = win_rc.clone();
        completion.connect_match_selected(move |_, model, iter| {
            if let Ok(url_val) = model.value(iter, 1).get::<String>() {
                navigate_active_tab(&wrc, &url_val);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }

    // Bookmark toggle
    {
        let wrc = win_rc.clone();
        w.bookmark_btn.connect_clicked(move |_| toggle_bookmark_active(&wrc));
    }

    // Lite Mode toggle
    {
        let wrc = win_rc.clone();
        w.lite_btn.connect_clicked(move |_| toggle_lite_mode(&wrc));
    }

    // Shield whitelist toggle for current host
    {
        let wrc = win_rc.clone();
        w.shield_btn.connect_clicked(move |_| {
            let (url, adblock, cfg_ref) = {
                let br = wrc.borrow();
                let u = br.tabs.active_tab().map(|t| t.url.clone()).unwrap_or_default();
                (u, br.app.adblock.clone(), br.app.config.clone())
            };
            if let Some(domain) = extract_domain(&url) {
                adblock.toggle_domain(&domain);
                {
                    let mut cfg = cfg_ref.borrow_mut();
                    cfg.adblock_whitelist = adblock.export_whitelist();
                    cfg.save();
                }
                if let Some(wv) = active_webview(&wrc) {
                    wv.reload();
                }
            } else {
                let now_en = adblock.toggle_global();
                let mut cfg = cfg_ref.borrow_mut();
                cfg.adblock_enabled = now_en;
                cfg.save();
            }
            refresh_toolbar_ui(&wrc);
        });
    }

    // Layout toggle
    {
        let wrc = win_rc.clone();
        w.layout_btn.connect_clicked(move |_| toggle_layout(&wrc));
    }

    // Window freeze toggle
    {
        let wrc = win_rc.clone();
        w.win_freeze_btn.connect_clicked(move |_| toggle_window_freeze(&wrc));
    }

    // Frozen placeholder resume button
    {
        let wrc = win_rc.clone();
        frozen_resume_btn.connect_clicked(move |_| {
            unfreeze_active_tab(&wrc);
        });
    }

    // Kebab Popover Menu
    setup_kebab_menu(win_rc, &w.kebab_btn);

    // Find bar
    {
        let wrc = win_rc.clone();
        w.find_entry.connect_changed(move |entry| {
            run_find_in_page(&wrc, &entry.text());
        });
    }
    {
        let wrc = win_rc.clone();
        w.find_entry.connect_activate(move |_| {
            if let Some(wv) = active_webview(&wrc) {
                if let Some(fc) = wv.find_controller() {
                    fc.search_next();
                }
            }
        });
    }
    {
        let wrc = win_rc.clone();
        find_next_btn.connect_clicked(move |_| {
            if let Some(wv) = active_webview(&wrc) {
                if let Some(fc) = wv.find_controller() {
                    fc.search_next();
                }
            }
        });
    }
    {
        let wrc = win_rc.clone();
        find_prev_btn.connect_clicked(move |_| {
            if let Some(wv) = active_webview(&wrc) {
                if let Some(fc) = wv.find_controller() {
                    fc.search_previous();
                }
            }
        });
    }
    {
        let wrc = win_rc.clone();
        find_close_btn.connect_clicked(move |_| close_find_bar(&wrc));
    }

    // Download bar actions
    {
        let wrc = win_rc.clone();
        w.dl_open_btn.connect_clicked(move |_| {
            let dl = wrc.borrow().app.downloader.clone();
            if let Some(entry) = dl.latest() {
                DownloadManager::open_in_explorer(&entry.path);
            }
        });
    }
    {
        let wrc = win_rc.clone();
        w.dl_cancel_btn.connect_clicked(move |_| {
            let dl = wrc.borrow().app.downloader.clone();
            if let Some(entry) = dl.latest() {
                if entry.status == DownloadStatus::Running {
                    dl.cancel(entry.id);
                } else {
                    wrc.borrow().dl_bar.hide();
                }
            }
        });
    }

    // Global keyboard shortcuts on window
    {
        let wrc = win_rc.clone();
        w.window.connect_key_press_event(move |_, ev| handle_shortcut(&wrc, ev));
    }
}

fn setup_kebab_menu(win_rc: &Rc<RefCell<BrowserWindow>>, kebab_btn: &gtk::MenuButton) {
    let popover = gtk::Popover::new(Some(kebab_btn));
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
    vbox.set_margin_top(8);
    vbox.set_margin_bottom(8);
    vbox.set_margin_start(8);
    vbox.set_margin_end(8);

    // Zoom row
    let zoom_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let z_out = gtk::Button::with_label("−");
    let z_reset = gtk::Button::with_label("100%");
    let z_in = gtk::Button::with_label("+");
    z_out.style_context().add_class("hb-btn");
    z_reset.style_context().add_class("hb-btn");
    z_in.style_context().add_class("hb-btn");
    zoom_row.pack_start(&gtk::Label::new(Some("拡大:")), false, false, 4);
    zoom_row.pack_start(&z_out, true, true, 0);
    zoom_row.pack_start(&z_reset, true, true, 0);
    zoom_row.pack_start(&z_in, true, true, 0);
    vbox.pack_start(&zoom_row, false, false, 0);

    {
        let wrc = win_rc.clone();
        z_out.connect_clicked(move |_| adjust_zoom(&wrc, -1));
    }
    {
        let wrc = win_rc.clone();
        z_reset.connect_clicked(move |_| adjust_zoom(&wrc, 0));
    }
    {
        let wrc = win_rc.clone();
        z_in.connect_clicked(move |_| adjust_zoom(&wrc, 1));
    }

    let items: &[(&str, fn(&Rc<RefCell<BrowserWindow>>))] = &[
        ("新規ウィンドウ (Ctrl+N)", |w| {
            let app = w.borrow().app.clone();
            open_new_window(&app, None, false);
        }),
        ("シークレットウィンドウ (Ctrl+Shift+N)", |w| {
            let app = w.borrow().app.clone();
            open_new_window(&app, None, true);
        }),
        ("コマンドパレット (Ctrl+K)", open_command_palette),
        ("ブックマーク管理 (Ctrl+Shift+O)", open_bookmarks_manager),
        ("ブックマークバー表示切替 (Ctrl+Shift+B)", toggle_bookmarks_bar),
        ("閲覧履歴", open_history_manager),
        ("ユーザースクリプト (.user.js) (Ctrl+Shift+U)", open_userscripts_manager),
        ("ページ / 選択テキストを翻訳 (Ctrl+Shift+Y)", translate_active_tab),
        ("スマホ左手デバイス連携 (QR)", open_companion_dialog),
        ("⚙ パフォーマンス設定", open_performance_dialog),
        ("ダーク / ライトテーマ切替", toggle_theme),
    ];

    for &(label, action) in items {
        let btn = gtk::Button::with_label(label);
        btn.set_relief(gtk::ReliefStyle::None);
        if let Some(lbl) = btn.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            lbl.set_xalign(0.0);
        }
        let wrc = win_rc.clone();
        let pop = popover.clone();
        btn.connect_clicked(move |_| {
            pop.popdown();
            action(&wrc);
        });
        vbox.pack_start(&btn, false, false, 0);
    }

    vbox.show_all();
    popover.add(&vbox);
    kebab_btn.set_popover(Some(&popover));
}

fn handle_shortcut(win_rc: &Rc<RefCell<BrowserWindow>>, ev: &gdk::EventKey) -> glib::Propagation {
    let state = ev.state();
    let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = state.contains(gdk::ModifierType::SHIFT_MASK);
    let alt = state.contains(gdk::ModifierType::MOD1_MASK);
    let key = ev.keyval();

    use gdk::keys::constants as k;

    if key == k::Escape {
        if win_rc.borrow().find_bar.is_visible() {
            close_find_bar(win_rc);
            return glib::Propagation::Stop;
        }
    }
    if key == k::F5 {
        if let Some(wv) = active_webview(win_rc) {
            wv.reload();
        }
        return glib::Propagation::Stop;
    }
    if alt && key == k::Left {
        if let Some(wv) = active_webview(win_rc) {
            wv.go_back();
        }
        return glib::Propagation::Stop;
    }
    if alt && key == k::Right {
        if let Some(wv) = active_webview(win_rc) {
            wv.go_forward();
        }
        return glib::Propagation::Stop;
    }

    if !ctrl {
        return glib::Propagation::Proceed;
    }

    let handled = match key {
        k::t | k::T if shift => {
            reopen_closed_tab(win_rc);
            true
        }
        k::t | k::T => {
            let hp = win_rc.borrow().app.config.borrow().homepage.clone();
            new_tab(win_rc, hp, true);
            true
        }
        k::w | k::W => {
            let idx = win_rc.borrow().tabs.active_index;
            close_tab_at(win_rc, idx);
            true
        }
        k::l | k::L if shift => {
            toggle_lite_mode(win_rc);
            true
        }
        k::l | k::L => {
            let entry = win_rc.borrow().url_entry.clone();
            entry.grab_focus();
            entry.select_region(0, -1);
            true
        }
        k::r | k::R => {
            if let Some(wv) = active_webview(win_rc) {
                wv.reload();
            }
            true
        }
        k::f | k::F => {
            let (fb, fe) = {
                let br = win_rc.borrow();
                (br.find_bar.clone(), br.find_entry.clone())
            };
            fb.show_all();
            fe.grab_focus();
            true
        }
        k::b | k::B if shift => {
            toggle_bookmarks_bar(win_rc);
            true
        }
        k::b | k::B => {
            toggle_layout(win_rc);
            true
        }
        k::d | k::D => {
            toggle_bookmark_active(win_rc);
            true
        }
        k::k | k::K => {
            open_command_palette(win_rc);
            true
        }
        k::n | k::N if shift => {
            let app = win_rc.borrow().app.clone();
            open_new_window(&app, None, true);
            true
        }
        k::n | k::N => {
            let app = win_rc.borrow().app.clone();
            open_new_window(&app, None, false);
            true
        }
        k::o | k::O if shift => {
            open_bookmarks_manager(win_rc);
            true
        }
        k::u | k::U if shift => {
            open_userscripts_manager(win_rc);
            true
        }
        k::y | k::Y if shift => {
            translate_active_tab(win_rc);
            true
        }
        k::plus | k::equal | k::KP_Add => {
            adjust_zoom(win_rc, 1);
            true
        }
        k::minus | k::KP_Subtract => {
            adjust_zoom(win_rc, -1);
            true
        }
        k::_0 | k::KP_0 => {
            adjust_zoom(win_rc, 0);
            true
        }
        k::ISO_Left_Tab | k::Tab if shift => {
            let prev_id = win_rc.borrow_mut().tabs.activate_prev();
            if let Some(id) = prev_id {
                switch_to_tab(win_rc, id);
            }
            true
        }
        k::Tab => {
            let next_id = win_rc.borrow_mut().tabs.activate_next();
            if let Some(id) = next_id {
                switch_to_tab(win_rc, id);
            }
            true
        }
        _ => false,
    };

    if handled {
        glib::Propagation::Stop
    } else {
        glib::Propagation::Proceed
    }
}

fn active_webview(win_rc: &Rc<RefCell<BrowserWindow>>) -> Option<WebView> {
    let br = win_rc.borrow();
    let tab = br.tabs.active_tab()?;
    br.webviews.get(&tab.id).cloned()
}

fn apply_layout_slot(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (layout, horiz, vert, scroll, strip, lbtn) = {
        let br = win_rc.borrow();
        (
            br.app.config.borrow().tab_layout,
            br.horiz_slot.clone(),
            br.vert_slot.clone(),
            br.tabs_scroll.clone(),
            br.tab_strip.clone(),
            br.layout_btn.clone(),
        )
    };

    if let Some(parent) = scroll.parent().and_then(|p| p.downcast::<gtk::Container>().ok()) {
        parent.remove(&scroll);
    }

    match layout {
        TabLayout::Horizontal => {
            strip.set_orientation(gtk::Orientation::Horizontal);
            scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
            horiz.pack_start(&scroll, true, true, 0);
            vert.hide();
            horiz.show_all();
            lbtn.set_label("縦");
        }
        TabLayout::Vertical => {
            strip.set_orientation(gtk::Orientation::Vertical);
            scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            vert.pack_start(&scroll, true, true, 0);
            horiz.hide();
            vert.show_all();
            lbtn.set_label("横");
        }
    }
}

fn toggle_layout(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let app = win_rc.borrow().app.clone();
    {
        let mut cfg = app.config.borrow_mut();
        cfg.tab_layout = cfg.tab_layout.toggled();
        cfg.save();
    }
    let wins = app.windows.borrow().clone();
    for w in wins {
        apply_layout_slot(&w);
        refresh_tabs_ui(&w);
    }
}

fn toggle_theme(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let app = win_rc.borrow().app.clone();
    let new_theme = {
        let mut cfg = app.config.borrow_mut();
        cfg.theme = cfg.theme.toggled();
        cfg.save();
        cfg.theme
    };
    apply_theme_css(&app.css_provider, new_theme);
}

fn ensure_active_tab_loaded(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (tab_id, url, lifecycle, stack, web_ctx, app, lite) = {
        let br = win_rc.borrow();
        let Some(tab) = br.tabs.active_tab() else {
            return;
        };
        (
            tab.id,
            tab.url.clone(),
            tab.lifecycle,
            br.stack.clone(),
            br.web_context.clone(),
            br.app.clone(),
            br.app.adblock.is_lite_mode(),
        )
    };

    if matches!(lifecycle, TabLifecycle::Discarded | TabLifecycle::Suspended) {
        stack.set_visible_child_name("frozen");
        return;
    }

    if let Some(wv) = win_rc.borrow().webviews.get(&tab_id).cloned() {
        apply_lite_settings(&wv, lite);
        stack.set_visible_child(&wv);
        return;
    }

    let ucm = UserContentManager::new();
    let _ = ucm.register_script_message_handler("hayabusa");
    ucm.add_script(&UserScript::new(
        HB_BRIDGE_JS,
        UserContentInjectedFrames::AllFrames,
        UserScriptInjectionTime::Start,
        &[],
        &[],
    ));

    {
        let wrc = win_rc.clone();
        ucm.connect_script_message_received(Some("hayabusa"), move |_, res| {
            if let Some(val) = res.js_value() {
                let raw = val.to_string();
                handle_gm_message(&wrc, tab_id, &raw);
            }
        });
    }

    let wv = WebView::builder()
        .web_context(&web_ctx)
        .user_content_manager(&ucm)
        .build();
    apply_lite_settings(&wv, lite);

    // Lightweight adblock + tracking network policy hook on main/subframe navigations
    {
        let adblock = app.adblock.clone();
        let wrc = win_rc.clone();
        wv.connect_decide_policy(move |view, decision, dtype| {
            if dtype == PolicyDecisionType::NavigationAction {
                if let Some(nav) = decision.downcast_ref::<webkit2gtk::NavigationPolicyDecision>() {
                    if let Some(req) = nav.navigation_action().and_then(|a| a.request()) {
                        if let Some(uri) = req.uri() {
                            let req_url = uri.to_string();
                            let src_url = view
                                .uri()
                                .map(|u| u.to_string())
                                .unwrap_or_else(|| req_url.clone());
                            if req_url != src_url && adblock.should_block(&req_url, &src_url, "sub_frame") {
                                decision.ignore();
                                if let Some(t) = wrc.borrow_mut().tabs.tab_mut_by_id(tab_id) {
                                    t.blocked_count = t.blocked_count.saturating_add(1);
                                }
                                refresh_toolbar_ui(&wrc);
                                return true;
                            }
                        }
                    }
                }
            }
            false
        });
    }

    // Track title, URI, load events, and inject userscripts
    {
        let wrc = win_rc.clone();
        wv.connect_notify_local(Some("title"), move |view, _| {
            if let Some(title) = view.title() {
                let t_str = title.to_string();
                let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
                let is_priv = {
                    let mut br = wrc.borrow_mut();
                    if let Some(tab) = br.tabs.tab_mut_by_id(tab_id) {
                        tab.title = t_str.clone();
                    }
                    br.is_private
                };
                if !is_priv {
                    wrc.borrow().app.storage.update_title(&url, &t_str);
                }
                refresh_tabs_ui(&wrc);
            }
        });
    }
    {
        let wrc = win_rc.clone();
        wv.connect_notify_local(Some("uri"), move |view, _| {
            if let Some(uri) = view.uri() {
                let u_str = uri.to_string();
                {
                    let mut br = wrc.borrow_mut();
                    if let Some(tab) = br.tabs.tab_mut_by_id(tab_id) {
                        tab.url = u_str;
                        tab.can_go_back = view.can_go_back();
                        tab.can_go_forward = view.can_go_forward();
                    }
                }
                refresh_toolbar_ui(&wrc);
            }
        });
    }
    {
        let wrc = win_rc.clone();
        wv.connect_load_changed(move |view, ev| {
            let is_loading = matches!(ev, LoadEvent::Started | LoadEvent::Redirected | LoadEvent::Committed);
            let cur_url = view.uri().map(|u| u.to_string()).unwrap_or_default();
            {
                let mut br = wrc.borrow_mut();
                if let Some(tab) = br.tabs.tab_mut_by_id(tab_id) {
                    tab.is_loading = is_loading;
                    tab.can_go_back = view.can_go_back();
                    tab.can_go_forward = view.can_go_forward();
                }
            }
            if ev == LoadEvent::Finished {
                let (is_priv, storage, userscripts, adblock) = {
                    let br = wrc.borrow();
                    (
                        br.is_private,
                        br.app.storage.clone(),
                        br.app.userscripts.clone(),
                        br.app.adblock.clone(),
                    )
                };
                if !is_priv && !cur_url.is_empty() {
                    let title = view.title().map(|t| t.to_string()).unwrap_or_default();
                    storage.record_visit(&cur_url, &title);
                }
                if let Some(bundle) = userscripts.build_injection_bundle(&cur_url) {
                    view.evaluate_javascript(&bundle, None, None, gtk::gio::Cancellable::NONE, |_| {});
                }
                if adblock.is_shield_active_for(&cur_url) {
                    let cosmetic_js = build_adblock_dom_js();
                    view.evaluate_javascript(cosmetic_js, None, None, gtk::gio::Cancellable::NONE, |_| {});
                }
            }
            refresh_toolbar_ui(&wrc);
            refresh_tabs_ui(&wrc);
        });
    }

    // Handle target="_blank" new window requests as a new tab
    {
        let wrc = win_rc.clone();
        wv.connect_create(move |_, action| {
            if let Some(req) = action.request() {
                if let Some(uri) = req.uri() {
                    new_tab(&wrc, uri.to_string(), true);
                }
            }
            None
        });
    }

    let name = format!("tab-{}", tab_id.0);
    stack.add_named(&wv, &name);
    wv.show();
    stack.set_visible_child(&wv);

    {
        let mut br = win_rc.borrow_mut();
        if let Some(tab) = br.tabs.tab_mut_by_id(tab_id) {
            tab.lifecycle = TabLifecycle::Active;
        }
        br.webviews.insert(tab_id, wv.clone());
    }

    if !url.is_empty() {
        wv.load_uri(&url);
    }
}

fn apply_lite_settings(wv: &WebView, lite: bool) {
    if let Some(settings) = WebViewExt::settings(wv) {
        settings.set_enable_javascript(true);
        settings.set_auto_load_images(!lite);
        settings.set_enable_webgl(!lite);
        settings.set_enable_media(!lite);
    }
}

fn build_adblock_dom_js() -> &'static str {
    r#"(function(){
  if (window.__hbAdDomDone) return;
  window.__hbAdDomDone = true;
  const sel = '[id*="google_ads"],[class*="adsbygoogle"],ins.adsbygoogle,[data-ad-slot],iframe[src*="doubleclick.net"],iframe[src*="googlesyndication"]';
  const hide = () => {
    document.querySelectorAll(sel).forEach(el => { el.style.setProperty('display','none','important'); });
  };
  hide();
  new MutationObserver(hide).observe(document.documentElement || document, { childList: true, subtree: true });
})();"#
}

fn navigate_active_tab(win_rc: &Rc<RefCell<BrowserWindow>>, raw_input: &str) {
    let (search_tpl, homepage) = {
        let br = win_rc.borrow();
        let cfg = br.app.config.borrow();
        (cfg.search_engine_url.clone(), cfg.homepage.clone())
    };
    let resolved = resolve_input(raw_input, &search_tpl, &homepage);
    {
        let mut br = win_rc.borrow_mut();
        if let Some(tab) = br.tabs.active_tab_mut() {
            tab.url = resolved.clone();
            if matches!(tab.lifecycle, TabLifecycle::Discarded | TabLifecycle::Suspended) {
                tab.lifecycle = TabLifecycle::Unloaded;
            }
        }
    }
    ensure_active_tab_loaded(win_rc);
    if let Some(wv) = active_webview(win_rc) {
        wv.load_uri(&resolved);
    }
    refresh_toolbar_ui(win_rc);
}

fn new_tab(win_rc: &Rc<RefCell<BrowserWindow>>, url: String, activate: bool) {
    let id = win_rc.borrow_mut().tabs.new_tab(url, activate);
    if activate {
        switch_to_tab(win_rc, id);
    } else {
        refresh_tabs_ui(win_rc);
    }
}

fn switch_to_tab(win_rc: &Rc<RefCell<BrowserWindow>>, id: TabId) {
    let idx_opt = win_rc.borrow().tabs.index_of(id);
    if let Some(idx) = idx_opt {
        win_rc.borrow_mut().tabs.activate_tab(idx);
    }
    ensure_active_tab_loaded(win_rc);
    refresh_tabs_ui(win_rc);
    refresh_toolbar_ui(win_rc);
}

fn close_tab_at(win_rc: &Rc<RefCell<BrowserWindow>>, index: usize) {
    let close_res = win_rc.borrow_mut().tabs.close_tab(index);
    let Some((removed, next_active)) = close_res else {
        return;
    };
    let (stack, removed_wv) = {
        let mut br = win_rc.borrow_mut();
        (br.stack.clone(), br.webviews.remove(&removed.id))
    };
    if let Some(wv) = removed_wv {
        stack.remove(&wv);
    }
    if next_active.is_none() {
        let hp = win_rc.borrow().app.config.borrow().homepage.clone();
        new_tab(win_rc, hp, true);
        return;
    }
    ensure_active_tab_loaded(win_rc);
    refresh_tabs_ui(win_rc);
    refresh_toolbar_ui(win_rc);
}

fn reopen_closed_tab(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let reopened = win_rc.borrow_mut().tabs.reopen_closed_tab();
    if let Some(id) = reopened {
        switch_to_tab(win_rc, id);
    }
}

fn freeze_tab_by_id(win_rc: &Rc<RefCell<BrowserWindow>>, id: TabId) {
    let (is_frozen, stack, removed_wv) = {
        let mut br = win_rc.borrow_mut();
        let cur = br
            .tabs
            .tab_mut_by_id(id)
            .map(|t| matches!(t.lifecycle, TabLifecycle::Discarded | TabLifecycle::Suspended))
            .unwrap_or(false);
        if cur {
            if let Some(t) = br.tabs.tab_mut_by_id(id) {
                t.lifecycle = TabLifecycle::Unloaded;
            }
            (false, br.stack.clone(), None)
        } else {
            let wv = br.webviews.remove(&id);
            if let Some(t) = br.tabs.tab_mut_by_id(id) {
                t.lifecycle = TabLifecycle::Discarded;
                t.is_loading = false;
            }
            (true, br.stack.clone(), wv)
        }
    };
    if let Some(wv) = removed_wv {
        stack.remove(&wv);
    }
    if !is_frozen {
        ensure_active_tab_loaded(win_rc);
    } else if win_rc.borrow().tabs.active_tab().map(|t| t.id) == Some(id) {
        stack.set_visible_child_name("frozen");
    }
    refresh_tabs_ui(win_rc);
}

fn unfreeze_active_tab(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let active_id = win_rc.borrow().tabs.active_tab().map(|t| t.id);
    if let Some(id) = active_id {
        if let Some(t) = win_rc.borrow_mut().tabs.tab_mut_by_id(id) {
            t.lifecycle = TabLifecycle::Unloaded;
        }
        ensure_active_tab_loaded(win_rc);
        refresh_tabs_ui(win_rc);
    }
}

fn toggle_window_freeze(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let freeze = !win_rc.borrow().window_frozen;
    let (stack, btn, removed_wvs) = {
        let mut br = win_rc.borrow_mut();
        br.window_frozen = freeze;
        let ids: Vec<TabId> = br.tabs.tabs.iter().map(|t| t.id).collect();
        let mut removed = Vec::new();
        if freeze {
            for id in ids {
                if let Some(wv) = br.webviews.remove(&id) {
                    removed.push(wv);
                }
                if let Some(t) = br.tabs.tab_mut_by_id(id) {
                    t.lifecycle = TabLifecycle::Discarded;
                    t.is_loading = false;
                }
            }
        } else if let Some(active) = br.tabs.active_tab_mut() {
            active.lifecycle = TabLifecycle::Unloaded;
        }
        (br.stack.clone(), br.win_freeze_btn.clone(), removed)
    };
    for wv in removed_wvs {
        stack.remove(&wv);
    }
    if freeze {
        stack.set_visible_child_name("frozen");
        btn.set_label("❄ 復帰");
        btn.style_context().add_class("hb-active");
    } else {
        btn.set_label("❄ 凍結");
        btn.style_context().remove_class("hb-active");
        ensure_active_tab_loaded(win_rc);
    }
    refresh_tabs_ui(win_rc);
}

fn freeze_other_tabs(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (stack, removed_wvs) = {
        let mut br = win_rc.borrow_mut();
        let active_id = br.tabs.active_tab().map(|t| t.id);
        let ids: Vec<TabId> = br
            .tabs
            .tabs
            .iter()
            .filter(|t| Some(t.id) != active_id)
            .map(|t| t.id)
            .collect();
        let mut removed = Vec::new();
        for id in ids {
            if let Some(wv) = br.webviews.remove(&id) {
                removed.push(wv);
            }
            if let Some(t) = br.tabs.tab_mut_by_id(id) {
                t.lifecycle = TabLifecycle::Discarded;
                t.is_loading = false;
            }
        }
        (br.stack.clone(), removed)
    };
    for wv in removed_wvs {
        stack.remove(&wv);
    }
    refresh_tabs_ui(win_rc);
}

fn refresh_tabs_ui(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (strip, tabs_snapshot, active_idx, layout) = {
        let br = win_rc.borrow();
        (
            br.tab_strip.clone(),
            br.tabs.tabs.clone(),
            br.tabs.active_index,
            br.app.config.borrow().tab_layout,
        )
    };

    for child in strip.children() {
        strip.remove(&child);
    }

    for (idx, tab) in tabs_snapshot.iter().enumerate() {
        let is_active = idx == active_idx;
        let is_frozen = matches!(tab.lifecycle, TabLifecycle::Discarded | TabLifecycle::Suspended);

        let pill = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        pill.style_context()
            .add_class(if is_active { "hb-tab-active" } else { "hb-tab" });
        if is_frozen {
            pill.style_context().add_class("hb-tab-frozen");
        }
        if layout == TabLayout::Horizontal {
            pill.set_size_request(155, -1);
        }

        let display_title = if tab.title.is_empty() {
            "新しいタブ"
        } else {
            &tab.title
        };
        let label_text = if is_frozen {
            format!("❄ {display_title}")
        } else if tab.is_loading {
            format!("◌ {display_title}")
        } else {
            display_title.to_string()
        };

        let sel_btn = gtk::Button::with_label(&label_text);
        sel_btn.set_relief(gtk::ReliefStyle::None);
        sel_btn.set_hexpand(true);
        if let Some(lbl) = sel_btn.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            lbl.set_xalign(0.0);
            lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            lbl.set_max_width_chars(18);
        }
        let id = tab.id;
        let wrc1 = win_rc.clone();
        sel_btn.connect_clicked(move |_| {
            if let Some(t) = wrc1.borrow_mut().tabs.tab_mut_by_id(id) {
                if matches!(t.lifecycle, TabLifecycle::Discarded | TabLifecycle::Suspended) {
                    t.lifecycle = TabLifecycle::Unloaded;
                }
            }
            switch_to_tab(&wrc1, id);
        });

        let freeze_btn = gtk::Button::with_label("❄");
        freeze_btn.set_relief(gtk::ReliefStyle::None);
        freeze_btn.set_tooltip_text(Some("タブを凍結 / 再開"));
        let wrc2 = win_rc.clone();
        freeze_btn.connect_clicked(move |_| freeze_tab_by_id(&wrc2, id));

        let close_btn = gtk::Button::with_label("×");
        close_btn.set_relief(gtk::ReliefStyle::None);
        close_btn.set_tooltip_text(Some("タブを閉じる (Ctrl+W)"));
        let wrc3 = win_rc.clone();
        close_btn.connect_clicked(move |_| {
            let pos = wrc3.borrow().tabs.index_of(id);
            if let Some(p) = pos {
                close_tab_at(&wrc3, p);
            }
        });

        pill.pack_start(&sel_btn, true, true, 0);
        pill.pack_start(&freeze_btn, false, false, 0);
        pill.pack_start(&close_btn, false, false, 0);
        strip.pack_start(&pill, false, false, 0);
    }

    let add_btn = gtk::Button::with_label("+");
    add_btn.style_context().add_class("hb-btn");
    add_btn.set_tooltip_text(Some("新しいタブ (Ctrl+T)"));
    let wrc = win_rc.clone();
    add_btn.connect_clicked(move |_| {
        let hp = wrc.borrow().app.config.borrow().homepage.clone();
        new_tab(&wrc, hp, true);
    });
    strip.pack_start(&add_btn, false, false, 0);

    strip.show_all();
}

fn refresh_toolbar_ui(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (
        tab,
        back_btn,
        fwd_btn,
        reload_btn,
        url_entry,
        bookmark_btn,
        lite_btn,
        shield_btn,
        updating_url,
        is_bm,
        lite,
        shield,
    ) = {
        let br = win_rc.borrow();
        let Some(tab) = br.tabs.active_tab().cloned() else {
            return;
        };
        let is_bm = br.app.storage.is_bookmarked(&tab.url);
        let lite = br.app.adblock.is_lite_mode();
        let shield = br.app.adblock.is_shield_active_for(&tab.url);
        (
            tab,
            br.back_btn.clone(),
            br.fwd_btn.clone(),
            br.reload_btn.clone(),
            br.url_entry.clone(),
            br.bookmark_btn.clone(),
            br.lite_btn.clone(),
            br.shield_btn.clone(),
            br.updating_url.clone(),
            is_bm,
            lite,
            shield,
        )
    };

    back_btn.set_sensitive(tab.can_go_back);
    fwd_btn.set_sensitive(tab.can_go_forward);
    reload_btn.set_label(if tab.is_loading { "✕" } else { "↻" });

    if !url_entry.has_focus() {
        updating_url.set(true);
        url_entry.set_text(&tab.url);
        updating_url.set(false);
    }

    bookmark_btn.set_label(if is_bm { "★" } else { "☆" });
    if is_bm {
        bookmark_btn.style_context().add_class("hb-active");
    } else {
        bookmark_btn.style_context().remove_class("hb-active");
    }

    if lite {
        lite_btn.style_context().add_class("hb-active");
    } else {
        lite_btn.style_context().remove_class("hb-active");
    }

    let shield_txt = if tab.blocked_count > 0 {
        format!("🛡 {}", tab.blocked_count)
    } else {
        "🛡".to_string()
    };
    shield_btn.set_label(&shield_txt);
    if shield {
        shield_btn.style_context().add_class("hb-active");
    } else {
        shield_btn.style_context().remove_class("hb-active");
    }
}

fn toggle_bookmark_active(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (url, title, storage) = {
        let br = win_rc.borrow();
        let Some(t) = br.tabs.active_tab() else {
            return;
        };
        (t.url.clone(), t.title.clone(), br.app.storage.clone())
    };
    storage.toggle_bookmark(&url, &title);
    refresh_toolbar_ui(win_rc);
    refresh_bookmarks_bar(win_rc);
}

fn toggle_bookmarks_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let visible = {
        let br = win_rc.borrow();
        let mut cfg = br.app.config.borrow_mut();
        cfg.bookmarks_bar_visible = !cfg.bookmarks_bar_visible;
        cfg.save();
        cfg.bookmarks_bar_visible
    };
    let wins = win_rc.borrow().app.windows.borrow().clone();
    for w in wins {
        if visible {
            refresh_bookmarks_bar(&w);
            w.borrow().bookmarks_bar.show_all();
        } else {
            w.borrow().bookmarks_bar.hide();
        }
    }
}

fn refresh_bookmarks_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (bar, storage, visible) = {
        let br = win_rc.borrow();
        (
            br.bookmarks_bar.clone(),
            br.app.storage.clone(),
            br.app.config.borrow().bookmarks_bar_visible,
        )
    };
    for child in bar.children() {
        bar.remove(&child);
    }
    if !visible {
        bar.hide();
        return;
    }

    let items = storage.list_bookmark_bar_items(20);
    if items.is_empty() {
        let empty = gtk::Label::new(Some("☆ ブックマークバー (Ctrl+D で追加 / Ctrl+Shift+O で管理)"));
        empty.style_context().add_class("hb-dim");
        bar.pack_start(&empty, false, false, 4);
    } else {
        for item in items {
            match item {
                BookmarkBarEntry::Bookmark { title, url } => {
                    let btn = gtk::Button::with_label(&title);
                    btn.style_context().add_class("hb-btn");
                    let wrc = win_rc.clone();
                    btn.connect_clicked(move |_| navigate_active_tab(&wrc, &url));
                    bar.pack_start(&btn, false, false, 0);
                }
                BookmarkBarEntry::Folder { name, path } => {
                    let mbtn = gtk::MenuButton::new();
                    mbtn.set_label(&format!("📁 {name}"));
                    mbtn.style_context().add_class("hb-btn");
                    let pop = gtk::Popover::new(Some(&mbtn));
                    let pbox = gtk::Box::new(gtk::Orientation::Vertical, 2);
                    pbox.set_margin_top(6);
                    pbox.set_margin_bottom(6);
                    pbox.set_margin_start(6);
                    pbox.set_margin_end(6);
                    let (_, bms) = storage.list_dir(&path);
                    for bm in bms {
                        let b = gtk::Button::with_label(if bm.title.is_empty() {
                            &bm.url
                        } else {
                            &bm.title
                        });
                        b.set_relief(gtk::ReliefStyle::None);
                        let wrc = win_rc.clone();
                        let p = pop.clone();
                        b.connect_clicked(move |_| {
                            p.popdown();
                            navigate_active_tab(&wrc, &bm.url);
                        });
                        pbox.pack_start(&b, false, false, 0);
                    }
                    pbox.show_all();
                    pop.add(&pbox);
                    mbtn.set_popover(Some(&pop));
                    bar.pack_start(&mbtn, false, false, 0);
                }
            }
        }
    }
    bar.show_all();
}

fn toggle_lite_mode(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let app = win_rc.borrow().app.clone();
    let now_lite = app.adblock.toggle_lite_mode();
    {
        let mut cfg = app.config.borrow_mut();
        cfg.lite_mode = now_lite;
        cfg.save();
    }
    let wins = app.windows.borrow().clone();
    for w in wins {
        for wv in w.borrow().webviews.values() {
            apply_lite_settings(wv, now_lite);
        }
        refresh_toolbar_ui(&w);
    }
}

fn adjust_zoom(win_rc: &Rc<RefCell<BrowserWindow>>, dir: i32) {
    let new_zoom = {
        let mut br = win_rc.borrow_mut();
        let Some(tab) = br.tabs.active_tab_mut() else {
            return;
        };
        tab.zoom_factor = if dir > 0 {
            next_zoom_in(tab.zoom_factor)
        } else if dir < 0 {
            next_zoom_out(tab.zoom_factor)
        } else {
            1.0
        };
        tab.zoom_factor
    };
    if let Some(wv) = active_webview(win_rc) {
        wv.set_zoom_level(new_zoom);
    }
}

fn run_find_in_page(win_rc: &Rc<RefCell<BrowserWindow>>, query: &str) {
    let Some(wv) = active_webview(win_rc) else {
        return;
    };
    let Some(fc) = wv.find_controller() else {
        return;
    };
    if query.is_empty() {
        fc.search_finish();
        win_rc.borrow().find_count_lbl.set_text("0件");
        return;
    }
    let lbl = win_rc.borrow().find_count_lbl.clone();
    fc.connect_counted_matches(move |_, count| {
        lbl.set_text(&format!("{count}件"));
    });
    let opts = (FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND).bits();
    fc.count_matches(query, opts, 999);
    fc.search(query, opts, 999);
}

fn close_find_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
    if let Some(wv) = active_webview(win_rc) {
        if let Some(fc) = wv.find_controller() {
            fc.search_finish();
        }
    }
    let br = win_rc.borrow();
    br.find_bar.hide();
    br.find_count_lbl.set_text("0件");
}

fn open_command_palette(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (parent, tabs, storage) = {
        let br = win_rc.borrow();
        (br.window.clone(), br.tabs.tabs.clone(), br.app.storage.clone())
    };
    let wrc = win_rc.clone();
    dialogs::show_command_palette(&parent, &tabs, &storage, move |kind| match kind {
        PaletteItemKind::Tab(idx) => {
            let id = wrc.borrow_mut().tabs.activate_tab(idx);
            if let Some(tid) = id {
                switch_to_tab(&wrc, tid);
            }
        }
        PaletteItemKind::Bookmark(url) | PaletteItemKind::History(url) => {
            navigate_active_tab(&wrc, &url);
        }
        PaletteItemKind::Command(cmd) => match cmd {
            PaletteCommand::ToggleLayout => toggle_layout(&wrc),
            PaletteCommand::ToggleTheme => toggle_theme(&wrc),
            PaletteCommand::ToggleLiteMode => toggle_lite_mode(&wrc),
            PaletteCommand::NewTab => {
                let hp = wrc.borrow().app.config.borrow().homepage.clone();
                new_tab(&wrc, hp, true);
            }
            PaletteCommand::NewWindow => {
                let app = wrc.borrow().app.clone();
                open_new_window(&app, None, false);
            }
            PaletteCommand::NewPrivateWindow => {
                let app = wrc.borrow().app.clone();
                open_new_window(&app, None, true);
            }
            PaletteCommand::ReopenClosedTab => reopen_closed_tab(&wrc),
            PaletteCommand::ToggleBookmark => toggle_bookmark_active(&wrc),
            PaletteCommand::ToggleBookmarksBar => toggle_bookmarks_bar(&wrc),
            PaletteCommand::OpenBookmarks => open_bookmarks_manager(&wrc),
            PaletteCommand::ClearHistory => wrc.borrow().app.storage.clear_history(),
            PaletteCommand::Translate => translate_active_tab(&wrc),
            PaletteCommand::ToggleCompanion => open_companion_dialog(&wrc),
            PaletteCommand::OpenUserscripts => open_userscripts_manager(&wrc),
            PaletteCommand::OpenExtensions => {
                let p = wrc.borrow().window.clone();
                dialogs::show_info_bar_dialog(
                    &p,
                    "拡張機能について",
                    "Linux版 (WebKit2GTK) では Chrome拡張(.crx) は非対応です。\n代わりに「ユーザースクリプト (.user.js)」をご利用ください。",
                );
            }
            PaletteCommand::ToggleWindowFreeze => toggle_window_freeze(&wrc),
            PaletteCommand::FreezeOtherTabs => freeze_other_tabs(&wrc),
            PaletteCommand::OpenPerformance => open_performance_dialog(&wrc),
        },
    });
}

fn open_bookmarks_manager(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (parent, storage, url, title) = {
        let br = win_rc.borrow();
        let (u, t) = br
            .tabs
            .active_tab()
            .map(|tab| (tab.url.clone(), tab.title.clone()))
            .unwrap_or_default();
        (br.window.clone(), br.app.storage.clone(), u, t)
    };
    let wrc1 = win_rc.clone();
    let wrc2 = win_rc.clone();
    dialogs::show_bookmarks_dialog(
        &parent,
        &storage,
        url,
        title,
        move |u| navigate_active_tab(&wrc1, &u),
        move || {
            refresh_toolbar_ui(&wrc2);
            refresh_bookmarks_bar(&wrc2);
        },
    );
}

fn open_history_manager(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (parent, storage) = {
        let br = win_rc.borrow();
        (br.window.clone(), br.app.storage.clone())
    };
    let wrc = win_rc.clone();
    dialogs::show_history_dialog(&parent, &storage, move |u| navigate_active_tab(&wrc, &u));
}

fn open_performance_dialog(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (parent, cfg_ref) = {
        let br = win_rc.borrow();
        (br.window.clone(), br.app.config.clone())
    };
    let dialog = gtk::Dialog::with_buttons(
        Some("⚙ パフォーマンス設定"),
        Some(&parent),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        &[("閉じる", gtk::ResponseType::Close)],
    );
    dialog.set_default_size(400, 260);
    let area = dialog.content_area();
    area.set_spacing(6);
    area.set_margin_top(10);
    area.set_margin_bottom(10);
    area.set_margin_start(12);
    area.set_margin_end(12);

    let note = gtk::Label::new(Some("起動プロファイル選択（WebView2起動引数はWindows版で適用、config.tomlに保存）:"));
    note.set_line_wrap(true);
    note.set_xalign(0.0);
    area.pack_start(&note, false, false, 0);

    let current = cfg_ref.borrow().performance_profile;
    let profiles = [
        (PerformanceProfile::Balanced, "1. バランス (標準)"),
        (PerformanceProfile::UltraLight, "2. 超省メモリ"),
        (PerformanceProfile::Speed, "3. 速度優先"),
        (PerformanceProfile::Custom, "4. カスタム (config.toml / 詳細設定)"),
    ];
    let mut first_radio: Option<gtk::RadioButton> = None;
    for (prof, label) in profiles {
        let rb = match &first_radio {
            None => gtk::RadioButton::with_label(label),
            Some(group) => gtk::RadioButton::with_label_from_widget(group, label),
        };
        if prof == current {
            rb.set_active(true);
        }
        let cfg_c = cfg_ref.clone();
        rb.connect_toggled(move |b| {
            if b.is_active() {
                let mut cfg = cfg_c.borrow_mut();
                cfg.performance_profile = prof;
                cfg.save();
            }
        });
        area.pack_start(&rb, false, false, 0);
        if first_radio.is_none() {
            first_radio = Some(rb);
        }
    }

    dialog.connect_response(|d, _| d.close());
    dialog.show_all();
}

fn open_userscripts_manager(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (parent, mgr, cfg_ref) = {
        let br = win_rc.borrow();
        (br.window.clone(), br.app.userscripts.clone(), br.app.config.clone())
    };
    dialogs::show_userscripts_dialog(&parent, &mgr, move |disabled| {
        let mut cfg = cfg_ref.borrow_mut();
        cfg.disabled_userscripts = disabled;
        cfg.save();
    });
}

fn open_companion_dialog(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (parent, companion, dirty) = {
        let br = win_rc.borrow();
        (
            br.window.clone(),
            br.app.companion.clone(),
            br.app.companion_dirty.clone(),
        )
    };
    match companion.start_with_notify(Arc::new(move || dirty.store(true, Ordering::Relaxed))) {
        Ok(url) => {
            update_companion_snapshot(&win_rc.borrow().app);
            dialogs::show_companion_dialog(&parent, &url, &companion);
        }
        Err(e) => {
            dialogs::show_info_bar_dialog(&parent, "Companion エラー", &e);
        }
    }
}

fn update_companion_snapshot(app: &Rc<SharedApp>) {
    let mut tabs = Vec::new();
    let mut active_url = String::new();
    let mut active_title = String::new();

    for (win_idx, wrc) in app.windows.borrow().iter().enumerate() {
        let br = wrc.borrow();
        for (tab_idx, t) in br.tabs.tabs.iter().enumerate() {
            let active = tab_idx == br.tabs.active_index;
            if active && active_url.is_empty() {
                active_url = t.url.clone();
                active_title = t.title.clone();
            }
            tabs.push(CompanionTab {
                win_idx,
                tab_idx,
                title: t.title.clone(),
                url: t.url.clone(),
                active,
                is_private: br.is_private,
            });
        }
    }
    app.companion.update_snapshot(CompanionSnapshot {
        tabs,
        active_url,
        active_title,
        lite_mode: app.adblock.is_lite_mode(),
    });
}

fn process_companion_commands(app: &Rc<SharedApp>) {
    let cmds = app.companion.drain_commands();
    if cmds.is_empty() {
        return;
    }
    let wins = app.windows.borrow().clone();
    let Some(first_win) = wins.first().cloned() else {
        return;
    };

    for cmd in cmds {
        match cmd {
            CompanionCommand::SwitchTab { win_idx, tab_idx } => {
                if let Some(w) = wins.get(win_idx) {
                    let id = w.borrow_mut().tabs.activate_tab(tab_idx);
                    if let Some(tid) = id {
                        switch_to_tab(w, tid);
                    }
                    w.borrow().window.present();
                }
            }
            CompanionCommand::CloseTab { win_idx, tab_idx } => {
                if let Some(w) = wins.get(win_idx) {
                    close_tab_at(w, tab_idx);
                }
            }
            CompanionCommand::NewTab => {
                let hp = app.config.borrow().homepage.clone();
                new_tab(&first_win, hp, true);
            }
            CompanionCommand::ReopenTab => reopen_closed_tab(&first_win),
            CompanionCommand::Back => {
                if let Some(wv) = active_webview(&first_win) {
                    wv.go_back();
                }
            }
            CompanionCommand::Forward => {
                if let Some(wv) = active_webview(&first_win) {
                    wv.go_forward();
                }
            }
            CompanionCommand::Reload => {
                if let Some(wv) = active_webview(&first_win) {
                    wv.reload();
                }
            }
            CompanionCommand::ToggleLayout => toggle_layout(&first_win),
            CompanionCommand::ToggleLite => toggle_lite_mode(&first_win),
            CompanionCommand::OpenUrl { url } => navigate_active_tab(&first_win, &url),
            CompanionCommand::SetClipboard { text } => {
                crate::clipboard::set_clipboard_text(&text);
            }
        }
    }
    update_companion_snapshot(app);
}

fn refresh_all_download_bars(app: &Rc<SharedApp>) {
    let Some(entry) = app.downloader.latest() else {
        return;
    };
    let text = match &entry.status {
        DownloadStatus::Running => {
            let total_str = entry
                .total
                .map(format_bytes)
                .unwrap_or_else(|| "?".to_string());
            let pct = entry
                .total
                .filter(|&t| t > 0)
                .map(|t| format!(" ({}%)", (entry.received * 100 / t).min(100)))
                .unwrap_or_default();
            format!(
                "⬇ {}  {}/{}{}  {}/s  [{}並列]",
                entry.filename,
                format_bytes(entry.received),
                total_str,
                pct,
                format_bytes(entry.speed_bps),
                entry.chunks
            )
        }
        DownloadStatus::Completed => {
            format!("✅ 完了: {} ({})", entry.filename, format_bytes(entry.received))
        }
        DownloadStatus::Failed(err) => format!("⚠ 失敗: {} — {}", entry.filename, err),
        DownloadStatus::Canceled => format!("中止: {}", entry.filename),
    };

    for wrc in app.windows.borrow().iter() {
        let br = wrc.borrow();
        br.dl_label.set_text(&text);
        br.dl_cancel_btn.set_label(if entry.status == DownloadStatus::Running {
            "× 中止"
        } else {
            "閉じる"
        });
        br.dl_bar.show_all();
    }
}

fn handle_gm_message(win_rc: &Rc<RefCell<BrowserWindow>>, tab_id: TabId, raw: &str) {
    let Ok(msg) = serde_json::from_str::<GmWebMessage>(raw) else {
        return;
    };
    match msg {
        GmWebMessage::Clipboard { text, .. } => {
            crate::clipboard::set_clipboard_text(&text);
        }
        GmWebMessage::OpenTab { url, active, .. } => {
            if url.starts_with("http://") || url.starts_with("https://") {
                new_tab(win_rc, url, active);
            }
        }
        GmWebMessage::Xhr {
            req_id,
            method,
            url,
            headers,
            data,
            ..
        } => {
            let pending = win_rc.borrow().app.pending_gm_xhr.clone();
            std::thread::spawn(move || {
                let resp = execute_gm_xhr(&method, &url, &headers, data.as_deref());
                let json = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".to_string());
                let js = format!(
                    "if(typeof window.__hbGmXhrResolve==='function'){{window.__hbGmXhrResolve({req_id},{json});}}"
                );
                if let Ok(mut g) = pending.lock() {
                    g.push((tab_id, js));
                }
            });
        }
    }
}

fn apply_pending_gm_xhr(app: &Rc<SharedApp>) {
    let items: Vec<(TabId, String)> = {
        let Ok(mut g) = app.pending_gm_xhr.lock() else {
            return;
        };
        g.drain(..).collect()
    };
    if items.is_empty() {
        return;
    }
    for (tab_id, js) in items {
        for wrc in app.windows.borrow().iter() {
            if let Some(wv) = wrc.borrow().webviews.get(&tab_id).cloned() {
                wv.evaluate_javascript(&js, None, None, gtk::gio::Cancellable::NONE, |_| {});
            }
        }
    }
}

fn translate_active_tab(win_rc: &Rc<RefCell<BrowserWindow>>) {
    let (tab_id, wv_opt, pending) = {
        let br = win_rc.borrow();
        let Some(tab) = br.tabs.active_tab() else {
            return;
        };
        (
            tab.id,
            br.webviews.get(&tab.id).cloned(),
            br.app.pending_translations.clone(),
        )
    };
    let Some(wv) = wv_opt else {
        return;
    };

    let extract_js = r#"(function(){
  if (window.__hbTranslated && window.__hbTransNodes && window.__hbTransOrig) {
    for (let i = 0; i < window.__hbTransNodes.length; i++) {
      try { window.__hbTransNodes[i].nodeValue = window.__hbTransOrig[i]; } catch {}
    }
    window.__hbTranslated = false;
    const pill = document.getElementById("hb-trans-pill");
    if (pill) pill.remove();
    return "RESTORED";
  }
  const sel = window.getSelection ? window.getSelection().toString().trim() : "";
  if (sel) {
    return JSON.stringify({ mode: "selection", text: sel.slice(0, 2000) });
  }
  const skip = new Set(["SCRIPT","STYLE","NOSCRIPT","CODE","PRE","TEXTAREA","INPUT","SELECT","OPTION","SVG"]);
  const nodes = [];
  const items = [];
  if (document.body) {
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
      acceptNode(n) {
        const p = n.parentElement;
        if (!p || skip.has(p.tagName)) return NodeFilter.FILTER_REJECT;
        const t = (n.nodeValue || "").trim();
        if (t.length < 4) return NodeFilter.FILTER_SKIP;
        if (p.offsetParent === null && getComputedStyle(p).position !== "fixed") return NodeFilter.FILTER_REJECT;
        return NodeFilter.FILTER_ACCEPT;
      }
    });
    while (walker.nextNode() && nodes.length < 60) {
      nodes.push(walker.currentNode);
      items.push(walker.currentNode.nodeValue.trim());
    }
  }
  window.__hbTransNodes = nodes;
  window.__hbTransOrig = nodes.map(n => n.nodeValue);
  return JSON.stringify({ mode: "page", items });
})()"#;

    wv.evaluate_javascript(extract_js, None, None, gtk::gio::Cancellable::NONE, move |res| {
        let Ok(val) = res else {
            return;
        };
        let raw = val.to_string();
        if raw == "RESTORED" {
            return;
        }
        let Ok(payload) = serde_json::from_str::<TranslateJsPayload>(&raw) else {
            return;
        };
        std::thread::spawn(move || {
            let output = match payload.mode.as_str() {
                "selection" => {
                    let txt = payload.text.unwrap_or_default();
                    let tl = detect_target_lang(&txt);
                    match translate_text(&txt, tl) {
                        Ok(tr) => TranslateOutput::Selection(tr),
                        Err(e) => TranslateOutput::Error(e),
                    }
                }
                "page" => {
                    let items = payload.items.unwrap_or_default();
                    let sample: String = items.iter().take(10).cloned().collect::<Vec<_>>().join(" ");
                    let tl = detect_target_lang(&sample);
                    match translate_batch(&items, tl) {
                        Ok(tr) => TranslateOutput::Page(tr),
                        Err(e) => TranslateOutput::Error(e),
                    }
                }
                _ => return,
            };
            if let Ok(mut g) = pending.lock() {
                g.push((tab_id, output));
            }
        });
    });
}

fn apply_pending_translations(app: &Rc<SharedApp>) {
    let items: Vec<(TabId, TranslateOutput)> = {
        let Ok(mut g) = app.pending_translations.lock() else {
            return;
        };
        g.drain(..).collect()
    };
    if items.is_empty() {
        return;
    }

    for (tab_id, out) in items {
        for wrc in app.windows.borrow().iter() {
            if let Some(wv) = wrc.borrow().webviews.get(&tab_id).cloned() {
                match out {
                    TranslateOutput::Selection(ref text) => {
                        let json_text = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
                        let js = format!(
                            r#"(function(){{
  const old=document.getElementById("hb-trans-card"); if(old) old.remove();
  const c=document.createElement("div"); c.id="hb-trans-card";
  c.style.cssText="position:fixed;right:18px;bottom:18px;z-index:2147483647;max-width:380px;max-height:240px;overflow:auto;background:#18181f;color:#eeeef2;border:1px solid #38bdf8;border-radius:10px;padding:12px 14px;font:13px/1.5 sans-serif;box-shadow:0 8px 28px rgba(0,0,0,.55);";
  const cl=document.createElement("button"); cl.textContent="×"; cl.style.cssText="float:right;background:transparent;color:#9494a0;border:none;cursor:pointer;font-size:15px;";
  cl.onclick=()=>c.remove();
  const hdr=document.createElement("div"); hdr.style.cssText="margin-bottom:6px;font-size:11px;color:#38bdf8;font-weight:700;";
  hdr.textContent="🌐 Hayabusa 翻訳";
  const body=document.createElement("div"); body.style.whiteSpace="pre-wrap"; body.textContent={json_text};
  c.appendChild(cl); c.appendChild(hdr); c.appendChild(body); document.body.appendChild(c);
}})()"#
                        );
                        wv.evaluate_javascript(&js, None, None, gtk::gio::Cancellable::NONE, |_| {});
                    }
                    TranslateOutput::Page(ref translated) => {
                        let json_arr = serde_json::to_string(translated).unwrap_or_else(|_| "[]".to_string());
                        let js = format!(
                            r#"(function(){{
  const arr={json_arr};
  if(window.__hbTransNodes){{
    for(let i=0;i<Math.min(arr.length,window.__hbTransNodes.length);i++){{
      try{{ window.__hbTransNodes[i].nodeValue=arr[i]; }}catch{{}}
    }}
    window.__hbTranslated=true;
    const old=document.getElementById("hb-trans-pill"); if(old) old.remove();
    const p=document.createElement("div"); p.id="hb-trans-pill";
    p.style.cssText="position:fixed;top:12px;right:16px;z-index:2147483647;background:#18181f;color:#38bdf8;border:1px solid #38bdf8;border-radius:999px;padding:5px 12px;font:12px sans-serif;cursor:pointer;";
    p.textContent="🌐 翻訳済み (クリックで元に戻す)";
    p.onclick=()=>{{
      for(let i=0;i<window.__hbTransNodes.length;i++){{try{{window.__hbTransNodes[i].nodeValue=window.__hbTransOrig[i];}}catch{{}}}}
      window.__hbTranslated=false; p.remove();
    }};
    document.body.appendChild(p);
  }}
}})()"#
                        );
                        wv.evaluate_javascript(&js, None, None, gtk::gio::Cancellable::NONE, |_| {});
                    }
                    TranslateOutput::Error(ref err) => {
                        let msg = serde_json::to_string(&format!("翻訳エラー: {err}"))
                            .unwrap_or_else(|_| "\"翻訳エラー\"".to_string());
                        let js = format!("alert({msg});");
                        wv.evaluate_javascript(&js, None, None, gtk::gio::Cancellable::NONE, |_| {});
                    }
                }
            }
        }
    }
}
