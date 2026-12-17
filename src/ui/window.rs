use crate::adblock_engine::AdblockService;
use crate::clipboard::set_clipboard_text;
use crate::companion::{
    CompanionCommand, CompanionServer, CompanionSnapshot, CompanionTab, WM_HAYABUSA_COMPANION_CMD,
};
use crate::config::{AppConfig, TabLayout, ThemeMode};
use crate::downloader::{
    DownloadManager, DownloadStatus, WM_HAYABUSA_DOWNLOAD_UPDATE, format_bytes,
};
use crate::extension::{
    ChromeTabInfo, ExtBridgeMessage, ExtensionManager, build_popup_chrome_bridge_js,
    download_and_extract_cws,
};
use crate::navigation::{extract_domain, resolve_input};
use crate::palette::{PaletteCommand, PaletteItemKind, build_palette_items};
use crate::storage::{BookmarkBarEntry, Storage};
use crate::tab_manager::{TabId, TabLifecycle, WindowTabs, next_zoom_in, next_zoom_out};
use crate::translator::{detect_target_lang, translate_batch, translate_text};
use crate::ui::hit_test::{HitTarget, Rect, UiLayout, compute_layout, hit_test};
use crate::ui::popup::{
    AutocompletePopup, BookmarkPopupAction, BookmarksPopup, CommandPalettePopup,
    ExtensionHostPopup, ExtensionPopupAction, ExtensionsPopup, KebabAction, KebabMenuPopup,
    MenuEntry, QrDialogPopup, UserscriptPopupAction, UserscriptsPopup,
    WM_HAYABUSA_AUTOCOMPLETE_PICK, WM_HAYABUSA_BOOKMARK_ACTION, WM_HAYABUSA_EXTENSION_ACTION,
    WM_HAYABUSA_EXT_HOST_CLOSE, WM_HAYABUSA_MENU_EXEC, WM_HAYABUSA_PALETTE_EXEC,
    WM_HAYABUSA_PALETTE_QUERY, WM_HAYABUSA_QR_STOP, WM_HAYABUSA_USERSCRIPT_ACTION,
};
use crate::ui::theme::Palette;
use crate::userscript::{GmWebMessage, GmXhrResponse, UserscriptManager, execute_gm_xhr};
use crate::webview::{
    ExtensionPopupWebView, ShortcutAction, TabWebView, TabWebViewCallbacks, WM_HAYABUSA_SHORTCUT,
    load_browser_extension, match_shortcut, remove_browser_extension, set_browser_extension_enabled,
};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateFontW, CreatePen, CreateSolidBrush, DEFAULT_CHARSET, DEFAULT_PITCH, DeleteDC,
    DeleteObject, DrawTextW, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE,
    DT_VCENTER, Ellipse, FF_SWISS, FillRect, FrameRect, HBRUSH, HDC, HFONT, LineTo, MoveToEx,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, SRCCOPY, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT, BeginPaint, EndPaint, InvalidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CallWindowProcW, CreateWindowExW, DefWindowProcW,
    DestroyWindow, ES_AUTOHSCROLL, ES_LEFT, GWLP_WNDPROC, GetClientRect, GetWindowTextLengthW,
    GetWindowTextW, HICON, HMENU, IDC_ARROW, IMAGE_ICON, KillTimer, LR_SHARED, LoadCursorW,
    LoadImageW, MoveWindow, PostMessageW, PostQuitMessage,
    RegisterClassExW, SW_HIDE, SW_SHOW, SendMessageW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW, SetWindowTextW, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CHAR,
    WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCDESTROY, WM_PAINT, WM_RBUTTONDOWN,
    WM_SETFONT, WM_SIZE, WM_TIMER, WNDCLASSEXW, WNDPROC, WS_CHILD, WS_CLIPCHILDREN,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows_core::{PCWSTR, w};

const EN_CHANGE_CODE: u32 = 0x0300;
const EN_KILLFOCUS_CODE: u32 = 0x0200;
const WM_HAYABUSA_TRANSLATE_DONE: u32 = WM_APP + 108;
const WM_HAYABUSA_GM_XHR_DONE: u32 = WM_APP + 112;
const WM_HAYABUSA_EXT_INSTALL_DONE: u32 = WM_APP + 114;
const WM_HAYABUSA_EXT_BRIDGE: u32 = WM_APP + 116;

const WINDOW_CLASS: PCWSTR = w!("HayabusaBrowserWindowClass");
const TIMER_MEMORY_ID: usize = 1;
const TIMER_MEMORY_MS: u32 = 15_000;

thread_local! {
    static APP_CTX: RefCell<Option<Rc<RefCell<BrowserApp>>>> = const { RefCell::new(None) };
    static ORIG_EDIT_PROC: RefCell<WNDPROC> = const { RefCell::new(None) };
    static EDIT_TO_PARENT: RefCell<HashMap<isize, HWND>> = RefCell::new(HashMap::new());
}

pub struct BrowserApp {
    pub config: AppConfig,
    pub adblock: AdblockService,
    pub storage: Storage,
    pub downloader: DownloadManager,
    pub companion: CompanionServer,
    pub userscripts: UserscriptManager,
    pub extensions: ExtensionManager,
    pub extensions_enabled_at_boot: bool,
    pub extensions_synced: bool,
    pub env: Option<ICoreWebView2Environment>,
    pub windows: HashMap<isize, Rc<RefCell<BrowserWindow>>>,
    pub window_order: Vec<isize>,
    pub last_active_hwnd: Option<isize>,
    class_registered: bool,
    hinstance: HINSTANCE,
    font_ui: HFONT,
    font_small: HFONT,
}

impl BrowserApp {
    pub fn init(
        config: AppConfig,
        adblock: AdblockService,
        storage: Storage,
        downloader: DownloadManager,
        companion: CompanionServer,
        userscripts: UserscriptManager,
        extensions: ExtensionManager,
        extensions_enabled_at_boot: bool,
    ) -> Rc<RefCell<Self>> {
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).unwrap_or_default().into() };
        let font_ui = unsafe {
            CreateFontW(
                -13,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                w!("Segoe UI"),
            )
        };
        let font_small = unsafe {
            CreateFontW(
                -11,
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                w!("Segoe UI"),
            )
        };

        let app = Rc::new(RefCell::new(Self {
            config,
            adblock,
            storage,
            downloader,
            companion,
            userscripts,
            extensions,
            extensions_enabled_at_boot,
            extensions_synced: false,
            env: None,
            windows: HashMap::new(),
            window_order: Vec::new(),
            last_active_hwnd: None,
            class_registered: false,
            hinstance,
            font_ui,
            font_small,
        }));

        APP_CTX.with(|cell| {
            *cell.borrow_mut() = Some(app.clone());
        });

        app
    }

    pub fn set_environment(app_rc: &Rc<RefCell<Self>>, env: ICoreWebView2Environment) {
        let wins: Vec<Rc<RefCell<BrowserWindow>>> = {
            let mut app = app_rc.borrow_mut();
            app.env = Some(env);
            app.windows.values().cloned().collect()
        };
        for w in wins {
            BrowserWindow::ensure_active_webview(&w);
        }
    }

    pub fn open_new_window(
        app_rc: &Rc<RefCell<Self>>,
        initial_url: Option<String>,
        is_private: bool,
    ) -> Option<Rc<RefCell<BrowserWindow>>> {
        let (
            hinstance,
            font_ui,
            font_small,
            start_url,
            tab_layout,
            theme,
            bookmarks_bar_visible,
            has_env,
        ) = {
            let mut app = app_rc.borrow_mut();
            if !app.class_registered {
                let h_icon = unsafe {
                    LoadImageW(
                        Some(app.hinstance),
                        PCWSTR(1 as _),
                        IMAGE_ICON,
                        32,
                        32,
                        LR_SHARED,
                    )
                    .map(|h| HICON(h.0))
                    .unwrap_or_default()
                };
                let h_icon_sm = unsafe {
                    LoadImageW(
                        Some(app.hinstance),
                        PCWSTR(1 as _),
                        IMAGE_ICON,
                        16,
                        16,
                        LR_SHARED,
                    )
                    .map(|h| HICON(h.0))
                    .unwrap_or_default()
                };
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    style: CS_HREDRAW | CS_VREDRAW,
                    lpfnWndProc: Some(window_proc),
                    hInstance: app.hinstance,
                    hIcon: h_icon,
                    hIconSm: h_icon_sm,
                    hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
                    lpszClassName: WINDOW_CLASS,
                    ..Default::default()
                };
                unsafe {
                    RegisterClassExW(&wc);
                }
                app.class_registered = true;
            }
            (
                app.hinstance,
                app.font_ui,
                app.font_small,
                initial_url.unwrap_or_else(|| app.config.homepage.clone()),
                app.config.tab_layout,
                app.config.theme,
                app.config.bookmarks_bar_visible,
                app.env.is_some(),
            )
        };

        let win_rc = Rc::new(RefCell::new(BrowserWindow::new(
            start_url,
            tab_layout,
            theme,
            is_private,
            bookmarks_bar_visible,
        )));

        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                WINDOW_CLASS,
                w!("Hayabusa Browser"),
                WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                1220,
                820,
                None,
                None,
                Some(hinstance),
                None,
            )
            .ok()?
        };

        {
            let mut w = win_rc.borrow_mut();
            w.hwnd = hwnd;
            w.init_controls(hinstance, font_ui, font_small);
        }

        {
            let mut app = app_rc.borrow_mut();
            app.windows.insert(hwnd.0 as isize, win_rc.clone());
            app.window_order.push(hwnd.0 as isize);
            app.last_active_hwnd = Some(hwnd.0 as isize);
        }

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            SetTimer(Some(hwnd), TIMER_MEMORY_ID, TIMER_MEMORY_MS, None);
        }

        if has_env {
            BrowserWindow::ensure_active_webview(&win_rc);
        }
        sync_companion_snapshot();

        Some(win_rc)
    }
}

enum TranslateOutput {
    Selection(String),
    Page(Vec<String>),
    Error(String),
}

#[derive(Deserialize)]
struct TranslateJsPayload {
    mode: String,
    text: Option<String>,
    items: Option<Vec<String>>,
}

pub struct BrowserWindow {
    pub hwnd: HWND,
    pub edit_hwnd: HWND,
    pub find_edit_hwnd: HWND,
    pub find_open: bool,
    pub find_query: String,
    pub find_match_current: usize,
    pub find_match_total: usize,
    pub autocomplete: Option<AutocompletePopup>,
    pub palette: Option<CommandPalettePopup>,
    pub kebab_menu: Option<KebabMenuPopup>,
    pub qr_dialog: Option<QrDialogPopup>,
    pub bookmarks_popup: Option<BookmarksPopup>,
    pub userscripts_popup: Option<UserscriptsPopup>,
    pub extensions_popup: Option<ExtensionsPopup>,
    pub ext_host_popup: Option<ExtensionHostPopup>,
    pub ext_popup_webview: Option<ExtensionPopupWebView>,
    pub is_private: bool,
    pub is_frozen: bool,
    pub download_bar_open: bool,
    pub bookmarks_bar_visible: bool,
    pub bookmark_bar_items: Vec<BookmarkBarEntry>,
    pending_translations: Arc<Mutex<Vec<(TabId, TranslateOutput)>>>,
    pending_gm_xhr: Arc<Mutex<Vec<(TabId, u64, GmXhrResponse)>>>,
    pending_cws_installs: Arc<Mutex<Vec<Result<String, String>>>>,
    pending_ext_bridge: Arc<Mutex<Vec<String>>>,
    pub tabs: WindowTabs,
    pub webviews: HashMap<TabId, TabWebView>,
    pub pending_creation: HashMap<TabId, bool>,
    pub tab_layout: TabLayout,
    pub theme: ThemeMode,
    pub scroll_offset: i32,
    pub hover_target: HitTarget,
    pub tracking_mouse: bool,
    pub cached_layout: UiLayout,
    pub edit_brush: HBRUSH,
    pub suppress_edit_sync: bool,
}

impl BrowserWindow {
    fn new(
        initial_url: String,
        tab_layout: TabLayout,
        theme: ThemeMode,
        is_private: bool,
        bookmarks_bar_visible: bool,
    ) -> Self {
        let palette = Palette::for_mode(theme);
        let edit_brush = unsafe { CreateSolidBrush(palette.address_bg) };
        let bookmark_bar_items = get_storage()
            .map(|st| st.list_bookmark_bar_items(24))
            .unwrap_or_default();
        let bm_count = bookmark_bar_items.len();
        Self {
            hwnd: HWND::default(),
            edit_hwnd: HWND::default(),
            find_edit_hwnd: HWND::default(),
            find_open: false,
            find_query: String::new(),
            find_match_current: 0,
            find_match_total: 0,
            autocomplete: None,
            palette: None,
            kebab_menu: None,
            qr_dialog: None,
            bookmarks_popup: None,
            userscripts_popup: None,
            extensions_popup: None,
            ext_host_popup: None,
            ext_popup_webview: None,
            is_private,
            is_frozen: false,
            download_bar_open: false,
            bookmarks_bar_visible,
            bookmark_bar_items,
            pending_translations: Arc::new(Mutex::new(Vec::new())),
            pending_gm_xhr: Arc::new(Mutex::new(Vec::new())),
            pending_cws_installs: Arc::new(Mutex::new(Vec::new())),
            pending_ext_bridge: Arc::new(Mutex::new(Vec::new())),
            tabs: WindowTabs::new(initial_url),
            webviews: HashMap::new(),
            pending_creation: HashMap::new(),
            tab_layout,
            theme,
            scroll_offset: 0,
            hover_target: HitTarget::None,
            tracking_mouse: false,
            cached_layout: compute_layout(
                1220,
                820,
                tab_layout,
                1,
                0,
                false,
                false,
                false,
                bookmarks_bar_visible,
                bm_count,
            ),
            edit_brush,
            suppress_edit_sync: false,
        }
    }

    fn init_controls(&mut self, hinstance: HINSTANCE, font: HFONT, font_small: HFONT) {
        let edit_style = WS_CHILD
            | WS_VISIBLE
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                ES_AUTOHSCROLL as u32 | ES_LEFT as u32,
            );
        let edit_hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                edit_style,
                0,
                0,
                100,
                24,
                Some(self.hwnd),
                Some(HMENU(101 as _)),
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        self.edit_hwnd = edit_hwnd;

        let find_style = WS_CHILD
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                ES_AUTOHSCROLL as u32 | ES_LEFT as u32,
            );
        let find_edit_hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                find_style,
                0,
                0,
                100,
                24,
                Some(self.hwnd),
                Some(HMENU(102 as _)),
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        self.find_edit_hwnd = find_edit_hwnd;

        unsafe {
            SendMessageW(
                edit_hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            SendMessageW(
                find_edit_hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            let prev = SetWindowLongPtrW(
                edit_hwnd,
                GWLP_WNDPROC,
                edit_subclass_proc as *const () as isize,
            );
            let _ = SetWindowLongPtrW(
                find_edit_hwnd,
                GWLP_WNDPROC,
                find_edit_subclass_proc as *const () as isize,
            );
            ORIG_EDIT_PROC.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.is_none() && prev != 0 {
                    *slot = Some(std::mem::transmute::<
                        isize,
                        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                    >(prev));
                }
            });
            EDIT_TO_PARENT.with(|map| {
                let mut m = map.borrow_mut();
                m.insert(edit_hwnd.0 as isize, self.hwnd);
                m.insert(find_edit_hwnd.0 as isize, self.hwnd);
            });
        }

        self.autocomplete = Some(AutocompletePopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.palette = Some(CommandPalettePopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.kebab_menu = Some(KebabMenuPopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.qr_dialog = Some(QrDialogPopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.bookmarks_popup = Some(BookmarksPopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.userscripts_popup = Some(UserscriptsPopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.extensions_popup = Some(ExtensionsPopup::new(
            hinstance,
            self.hwnd,
            self.theme,
            font,
            font_small,
        ));
        self.ext_host_popup = Some(ExtensionHostPopup::new(hinstance, self.hwnd));

        self.relayout();
        self.sync_address_bar();
    }

    fn show_zoom_badge(&self) -> bool {
        self.tabs
            .active_tab()
            .map(|t| (t.zoom_factor - 1.0).abs() > 0.001)
            .unwrap_or(false)
    }

    fn relayout(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let w = (rc.right - rc.left).max(360);
        let h = (rc.bottom - rc.top).max(220);
        let max_scroll = ((self.tabs.tabs.len() as i32) * 34 - (h - 100)).max(0);
        self.scroll_offset = self.scroll_offset.clamp(0, max_scroll);

        let show_zoom = self.show_zoom_badge();
        self.cached_layout = compute_layout(
            w,
            h,
            self.tab_layout,
            self.tabs.tabs.len(),
            self.scroll_offset,
            show_zoom,
            self.find_open,
            self.download_bar_open,
            self.bookmarks_bar_visible,
            self.bookmark_bar_items.len(),
        );

        let er = self.cached_layout.address_edit_rect;
        unsafe {
            let _ = MoveWindow(
                self.edit_hwnd,
                er.left,
                er.top,
                er.width(),
                (er.bottom - er.top).max(16),
                true,
            );
            if let Some(fr) = self.cached_layout.find_edit_rect {
                let _ = MoveWindow(
                    self.find_edit_hwnd,
                    fr.left,
                    fr.top,
                    fr.width(),
                    (fr.bottom - fr.top).max(16),
                    true,
                );
                let _ = ShowWindow(self.find_edit_hwnd, SW_SHOW);
            } else {
                let _ = ShowWindow(self.find_edit_hwnd, SW_HIDE);
            }
        }

        let wr = self.webview_win32_rect();
        if let Some(active) = self.tabs.active_tab() {
            if let Some(wv) = self.webviews.get(&active.id) {
                wv.set_bounds(wr);
            }
        }
    }

    fn webview_win32_rect(&self) -> RECT {
        let r = self.cached_layout.webview_rect;
        RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }

    fn repaint(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn sync_address_bar(&mut self) {
        if self.suppress_edit_sync {
            return;
        }
        self.suppress_edit_sync = true;
        let url = self
            .tabs
            .active_tab()
            .map(|t| t.url.as_str())
            .unwrap_or("");
        let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = SetWindowTextW(self.edit_hwnd, PCWSTR(wide.as_ptr()));
        }
        self.suppress_edit_sync = false;
        self.update_window_title();
    }

    fn update_window_title(&self) {
        let freeze_prefix = if self.is_frozen { "[❄ 凍結中] " } else { "" };
        let prefix = if self.is_private {
            "[シークレット] "
        } else {
            ""
        };
        let title = self
            .tabs
            .active_tab()
            .map(|t| {
                if t.title.is_empty() {
                    format!("{freeze_prefix}{prefix}Hayabusa Browser")
                } else {
                    format!("{freeze_prefix}{prefix}{} - Hayabusa Browser", t.title)
                }
            })
            .unwrap_or_else(|| format!("{freeze_prefix}{prefix}Hayabusa Browser"));
        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr()));
        }
    }

    fn ensure_active_webview(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let (hwnd, tab_id, url, bounds, is_private, is_discarded_or_unloaded) = {
            let mut w = win_rc.borrow_mut();
            let active_id = match w.tabs.active_tab() {
                Some(t) => t.id,
                None => return,
            };

            // Hide other webviews
            for (&id, wv) in &w.webviews {
                wv.set_visible(id == active_id);
            }

            let has_wv = w.webviews.contains_key(&active_id);
            if has_wv {
                let bounds = w.webview_win32_rect();
                if let Some(wv) = w.webviews.get(&active_id) {
                    wv.set_bounds(bounds);
                    wv.set_visible(true);
                }
                let was_suspended = w
                    .tabs
                    .tab_mut_by_id(active_id)
                    .map(|t| t.lifecycle == TabLifecycle::Suspended)
                    .unwrap_or(false);
                if was_suspended {
                    if let Some(wv) = w.webviews.get(&active_id) {
                        wv.resume();
                    }
                    if let Some(t) = w.tabs.tab_mut_by_id(active_id) {
                        t.lifecycle = TabLifecycle::Active;
                    }
                    w.repaint();
                }
                return;
            }

            if w.pending_creation.contains_key(&active_id) {
                return;
            }
            w.pending_creation.insert(active_id, true);

            let tab = w.tabs.active_tab().unwrap();
            (
                w.hwnd,
                active_id,
                tab.url.clone(),
                w.webview_win32_rect(),
                w.is_private,
                true,
            )
        };

        if !is_discarded_or_unloaded {
            return;
        }

        let (env_opt, adblock) = APP_CTX.with(|cell| {
            let borrow = cell.borrow();
            let Some(app_rc) = borrow.as_ref() else {
                return (None, None);
            };
            let app = app_rc.borrow();
            (app.env.clone(), Some(app.adblock.clone()))
        });

        let (Some(env), Some(adblock)) = (env_opt, adblock) else {
            win_rc.borrow_mut().pending_creation.remove(&tab_id);
            return;
        };

        let callbacks = Self::build_callbacks(win_rc);
        let win_weak = Rc::downgrade(win_rc);

        TabWebView::create(
            tab_id,
            &env,
            hwnd,
            bounds,
            true,
            is_private,
            url,
            adblock,
            callbacks,
            move |created_id, res| {
                let Some(win_rc) = win_weak.upgrade() else {
                    return;
                };
                let mut w = win_rc.borrow_mut();
                w.pending_creation.remove(&created_id);
                if let Ok(wv) = res {
                    let is_still_active = w
                        .tabs
                        .active_tab()
                        .map(|t| t.id == created_id)
                        .unwrap_or(false);
                    wv.set_visible(is_still_active);
                    if is_still_active {
                        let wr = w.webview_win32_rect();
                        wv.set_bounds(wr);
                    }
                    if let Some(t) = w.tabs.tab_mut_by_id(created_id) {
                        t.lifecycle = TabLifecycle::Active;
                        if (t.zoom_factor - 1.0).abs() > 0.001 {
                            wv.set_zoom_factor(t.zoom_factor);
                        }
                    }
                    let should_sync_ext = !w.is_private;
                    let profile_opt = if should_sync_ext { wv.profile7() } else { None };
                    w.webviews.insert(created_id, wv);
                    w.repaint();
                    drop(w);
                    if let Some(profile7) = profile_opt {
                        BrowserWindow::sync_extensions_to_profile(&profile7, false);
                    }
                }
            },
        );
    }

    fn build_callbacks(win_rc: &Rc<RefCell<BrowserWindow>>) -> Rc<TabWebViewCallbacks> {
        let w1 = Rc::downgrade(win_rc);
        let w2 = Rc::downgrade(win_rc);
        let w3 = Rc::downgrade(win_rc);
        let w4 = Rc::downgrade(win_rc);
        let w5 = Rc::downgrade(win_rc);
        let w6 = Rc::downgrade(win_rc);
        let w7 = Rc::downgrade(win_rc);
        let w8 = Rc::downgrade(win_rc);
        let w9 = Rc::downgrade(win_rc);

        Rc::new(TabWebViewCallbacks {
            on_navigation_starting: Box::new(move |id, uri| {
                if let Some(rc) = w1.upgrade() {
                    let mut w = rc.borrow_mut();
                    let is_active = w.tabs.active_tab().map(|t| t.id == id).unwrap_or(false);
                    if let Some(t) = w.tabs.tab_mut_by_id(id) {
                        t.is_loading = true;
                        t.blocked_count = 0;
                        if !uri.is_empty() {
                            t.url = uri;
                        }
                    }
                    if is_active {
                        w.sync_address_bar();
                    }
                    w.repaint();
                }
            }),
            on_navigation_completed: Box::new(move |id, can_back, can_fwd| {
                let inject_url = if let Some(rc) = w2.upgrade() {
                    let mut w = rc.borrow_mut();
                    let mut url = String::new();
                    if let Some(t) = w.tabs.tab_mut_by_id(id) {
                        t.is_loading = false;
                        t.can_go_back = can_back;
                        t.can_go_forward = can_fwd;
                        url = t.url.clone();
                    }
                    w.repaint();
                    Some((rc.clone(), url))
                } else {
                    None
                };
                if let Some((rc, url)) = inject_url {
                    if let Some(us) = get_userscripts() {
                        if let Some(bundle) = us.build_injection_bundle(&url) {
                            let w = rc.borrow();
                            if let Some(wv) = w.webviews.get(&id) {
                                wv.execute_script_fire_and_forget(&bundle);
                            }
                        }
                    }
                }
            }),
            on_source_changed: Box::new(move |id, url, can_back, can_fwd| {
                let hist_info = if let Some(rc) = w3.upgrade() {
                    let mut w = rc.borrow_mut();
                    let is_active = w.tabs.active_tab().map(|t| t.id == id).unwrap_or(false);
                    let mut title = String::new();
                    if let Some(t) = w.tabs.tab_mut_by_id(id) {
                        t.url = url.clone();
                        t.can_go_back = can_back;
                        t.can_go_forward = can_fwd;
                        title = t.title.clone();
                    }
                    if is_active {
                        w.sync_address_bar();
                    }
                    w.repaint();
                    if w.is_private { None } else { Some(title) }
                } else {
                    None
                };
                if let Some(title) = hist_info {
                    record_visit_in_storage(&url, &title);
                }
                sync_companion_snapshot();
            }),
            on_title_changed: Box::new(move |id, title| {
                let hist_info = if let Some(rc) = w4.upgrade() {
                    let mut w = rc.borrow_mut();
                    let is_active = w.tabs.active_tab().map(|t| t.id == id).unwrap_or(false);
                    let mut url = String::new();
                    if let Some(t) = w.tabs.tab_mut_by_id(id) {
                        if !title.is_empty() {
                            t.title = title.clone();
                        }
                        url = t.url.clone();
                    }
                    if is_active {
                        w.update_window_title();
                    }
                    w.repaint();
                    if w.is_private { None } else { Some(url) }
                } else {
                    None
                };
                if let Some(url) = hist_info {
                    update_title_in_storage(&url, &title);
                }
                sync_companion_snapshot();
            }),
            on_new_window: Box::new(move |uri| {
                if let Some(rc) = w5.upgrade() {
                    Self::open_tab(&rc, uri, true);
                }
            }),
            on_blocked_request: Box::new(move |id| {
                if let Some(rc) = w6.upgrade() {
                    let mut w = rc.borrow_mut();
                    if let Some(t) = w.tabs.tab_mut_by_id(id) {
                        t.blocked_count = t.blocked_count.saturating_add(1);
                    }
                    if w.tabs.active_tab().map(|t| t.id == id).unwrap_or(false) {
                        w.repaint();
                    }
                }
            }),
            on_audio_changed: Box::new(move |id, playing| {
                if let Some(rc) = w7.upgrade() {
                    let mut w = rc.borrow_mut();
                    if let Some(t) = w.tabs.tab_mut_by_id(id) {
                        t.is_audio_playing = playing;
                    }
                    w.repaint();
                }
            }),
            on_download_starting: Box::new(move |url, suggested_path, cookie_header, referer| {
                if let Some(rc) = w8.upgrade() {
                    let notify_hwnd = {
                        let mut w = rc.borrow_mut();
                        if !w.download_bar_open {
                            w.download_bar_open = true;
                            w.relayout();
                        }
                        w.repaint();
                        w.hwnd
                    };
                    if let Some(dl) = get_downloader() {
                        dl.start(url, suggested_path, cookie_header, referer, notify_hwnd);
                    }
                }
            }),
            on_web_message: Box::new(move |tab_id, raw_msg| {
                let Ok(gm) = serde_json::from_str::<GmWebMessage>(&raw_msg) else {
                    return;
                };
                let Some(rc) = w9.upgrade() else {
                    return;
                };
                match gm {
                    GmWebMessage::Clipboard { text } => {
                        set_clipboard_text(&text);
                    }
                    GmWebMessage::OpenTab { url, active } => {
                        Self::open_tab(&rc, url, active);
                    }
                    GmWebMessage::Xhr {
                        req_id,
                        method,
                        url,
                        headers,
                        data,
                    } => {
                        let (hwnd_raw, pending) = {
                            let w = rc.borrow();
                            (w.hwnd.0 as isize, w.pending_gm_xhr.clone())
                        };
                        std::thread::spawn(move || {
                            let resp = execute_gm_xhr(&method, &url, &headers, data.as_deref());
                            if let Ok(mut guard) = pending.lock() {
                                guard.push((tab_id, req_id, resp));
                            }
                            let notify_hwnd = HWND(hwnd_raw as _);
                            unsafe {
                                let _ = PostMessageW(
                                    Some(notify_hwnd),
                                    WM_HAYABUSA_GM_XHR_DONE,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        });
                    }
                }
            }),
        })
    }

    pub fn open_tab(win_rc: &Rc<RefCell<BrowserWindow>>, url: String, activate: bool) {
        {
            let mut w = win_rc.borrow_mut();
            w.tabs.new_tab(url, activate);
            w.relayout();
            if activate {
                w.sync_address_bar();
            }
            w.repaint();
        }
        if activate {
            Self::ensure_active_webview(win_rc);
        }
        sync_companion_snapshot();
    }

    pub fn switch_to_tab(win_rc: &Rc<RefCell<BrowserWindow>>, index: usize) {
        {
            let mut w = win_rc.borrow_mut();
            if w.tabs.activate_tab(index).is_none() {
                return;
            }
            if w.is_frozen {
                w.is_frozen = false;
                w.update_window_title();
            }
            w.relayout();
            w.sync_address_bar();
            w.repaint();
        }
        Self::ensure_active_webview(win_rc);
        sync_companion_snapshot();
    }

    pub fn freeze_tab_at(win_rc: &Rc<RefCell<BrowserWindow>>, index: usize, force_discard: bool) {
        let (tab_id, was_suspended, has_wv) = {
            let w = win_rc.borrow();
            let Some(t) = w.tabs.tabs.get(index) else {
                return;
            };
            (
                t.id,
                t.lifecycle == TabLifecycle::Suspended,
                w.webviews.contains_key(&t.id),
            )
        };

        if force_discard || was_suspended {
            let mut w = win_rc.borrow_mut();
            if let Some(wv) = w.webviews.remove(&tab_id) {
                wv.close();
            }
            if let Some(t) = w.tabs.tab_mut_by_id(tab_id) {
                t.lifecycle = TabLifecycle::Discarded;
                t.is_loading = false;
            }
            w.repaint();
            return;
        }

        if !has_wv {
            return;
        }

        let win_weak = Rc::downgrade(win_rc);
        {
            let mut w = win_rc.borrow_mut();
            if let Some(wv) = w.webviews.get(&tab_id) {
                wv.set_visible(false);
                wv.try_suspend(move |ok| {
                    if ok {
                        if let Some(rc) = win_weak.upgrade() {
                            let mut w = rc.borrow_mut();
                            if let Some(t) = w.tabs.tab_mut_by_id(tab_id) {
                                t.lifecycle = TabLifecycle::Suspended;
                            }
                            w.repaint();
                        }
                    }
                });
            }
            if let Some(t) = w.tabs.tab_mut_by_id(tab_id) {
                t.lifecycle = TabLifecycle::Suspended;
            }
            w.repaint();
        }
    }

    pub fn freeze_other_tabs(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let targets: Vec<usize> = {
            let w = win_rc.borrow();
            let active = w.tabs.active_index;
            w.tabs
                .tabs
                .iter()
                .enumerate()
                .filter(|(idx, t)| {
                    *idx != active
                        && !t.is_audio_playing
                        && t.lifecycle == TabLifecycle::Active
                        && w.webviews.contains_key(&t.id)
                })
                .map(|(idx, _)| idx)
                .collect()
        };
        for idx in targets {
            Self::freeze_tab_at(win_rc, idx, false);
        }
    }

    pub fn toggle_window_freeze(win_rc: &Rc<RefCell<BrowserWindow>>, force_discard: bool) {
        let currently_frozen = win_rc.borrow().is_frozen;
        if currently_frozen && !force_discard {
            {
                let mut w = win_rc.borrow_mut();
                w.is_frozen = false;
                w.update_window_title();
                w.repaint();
            }
            Self::ensure_active_webview(win_rc);
            return;
        }

        if force_discard {
            let mut w = win_rc.borrow_mut();
            w.is_frozen = true;
            let ids: Vec<TabId> = w.webviews.keys().copied().collect();
            for id in ids {
                if let Some(wv) = w.webviews.remove(&id) {
                    wv.close();
                }
                if let Some(t) = w.tabs.tab_mut_by_id(id) {
                    t.lifecycle = TabLifecycle::Discarded;
                    t.is_loading = false;
                }
            }
            w.update_window_title();
            w.repaint();
            return;
        }

        let ids: Vec<TabId> = {
            let mut w = win_rc.borrow_mut();
            w.is_frozen = true;
            w.update_window_title();
            let list: Vec<TabId> = w.webviews.keys().copied().collect();
            for &id in &list {
                if let Some(wv) = w.webviews.get(&id) {
                    wv.set_visible(false);
                }
                if let Some(t) = w.tabs.tab_mut_by_id(id) {
                    t.lifecycle = TabLifecycle::Suspended;
                }
            }
            w.repaint();
            list
        };

        for id in ids {
            let win_weak = Rc::downgrade(win_rc);
            let w = win_rc.borrow();
            if let Some(wv) = w.webviews.get(&id) {
                wv.try_suspend(move |ok| {
                    if ok {
                        if let Some(rc) = win_weak.upgrade() {
                            if let Ok(mut w) = rc.try_borrow_mut() {
                                if let Some(t) = w.tabs.tab_mut_by_id(id) {
                                    t.lifecycle = TabLifecycle::Suspended;
                                }
                                w.repaint();
                            }
                        }
                    }
                });
            }
        }
    }

    pub fn close_tab_at(win_rc: &Rc<RefCell<BrowserWindow>>, index: usize) {
        let should_close_window = {
            let mut w = win_rc.borrow_mut();
            let Some((removed, next_active)) = w.tabs.close_tab(index) else {
                return;
            };
            if let Some(wv) = w.webviews.remove(&removed.id) {
                wv.close();
            }
            if next_active.is_none() {
                true
            } else {
                w.relayout();
                w.sync_address_bar();
                w.repaint();
                false
            }
        };

        if should_close_window {
            let hwnd = win_rc.borrow().hwnd;
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        } else {
            Self::ensure_active_webview(win_rc);
        }
        sync_companion_snapshot();
    }

    pub fn navigate_from_address_bar(win_rc: &Rc<RefCell<BrowserWindow>>, raw_input: &str) {
        let (search_tpl, homepage) = APP_CTX.with(|cell| {
            let b = cell.borrow();
            if let Some(app_rc) = b.as_ref() {
                let app = app_rc.borrow();
                (
                    app.config.search_engine_url.clone(),
                    app.config.homepage.clone(),
                )
            } else {
                (
                    "https://www.google.com/search?q={}".to_string(),
                    "https://www.google.com".to_string(),
                )
            }
        });

        let target = resolve_input(raw_input, &search_tpl, &homepage);
        {
            let mut w = win_rc.borrow_mut();
            let active_id = w.tabs.active_tab_mut().map(|tab| {
                tab.url = target.clone();
                tab.id
            });
            if let Some(id) = active_id {
                if let Some(wv) = w.webviews.get(&id) {
                    wv.navigate(&target);
                    wv.focus();
                }
            }
            w.sync_address_bar();
            w.repaint();
        }
        Self::ensure_active_webview(win_rc);
    }

    pub fn handle_shortcut(win_rc: &Rc<RefCell<BrowserWindow>>, action: ShortcutAction) {
        match action {
            ShortcutAction::NewTab => {
                let home = APP_CTX.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|a| a.borrow().config.homepage.clone())
                        .unwrap_or_else(|| "https://www.google.com".to_string())
                });
                Self::open_tab(win_rc, home, true);
                Self::focus_address_bar(win_rc);
            }
            ShortcutAction::CloseTab => {
                let idx = win_rc.borrow().tabs.active_index;
                Self::close_tab_at(win_rc, idx);
            }
            ShortcutAction::ReopenClosedTab => {
                let reopened = win_rc.borrow_mut().tabs.reopen_closed_tab().is_some();
                if reopened {
                    {
                        let mut w = win_rc.borrow_mut();
                        w.relayout();
                        w.sync_address_bar();
                        w.repaint();
                    }
                    Self::ensure_active_webview(win_rc);
                }
            }
            ShortcutAction::FocusAddressBar => Self::focus_address_bar(win_rc),
            ShortcutAction::NewWindow => {
                let app_opt = APP_CTX.with(|cell| cell.borrow().clone());
                if let Some(app_rc) = app_opt {
                    BrowserApp::open_new_window(&app_rc, None, false);
                }
            }
            ShortcutAction::NewPrivateWindow => {
                let app_opt = APP_CTX.with(|cell| cell.borrow().clone());
                if let Some(app_rc) = app_opt {
                    BrowserApp::open_new_window(&app_rc, None, true);
                }
            }
            ShortcutAction::ToggleLayout => Self::toggle_layout(win_rc),
            ShortcutAction::NextTab => {
                {
                    let mut w = win_rc.borrow_mut();
                    w.tabs.activate_next();
                    w.relayout();
                    w.sync_address_bar();
                    w.repaint();
                }
                Self::ensure_active_webview(win_rc);
            }
            ShortcutAction::PrevTab => {
                {
                    let mut w = win_rc.borrow_mut();
                    w.tabs.activate_prev();
                    w.relayout();
                    w.sync_address_bar();
                    w.repaint();
                }
                Self::ensure_active_webview(win_rc);
            }
            ShortcutAction::Reload => {
                let w = win_rc.borrow();
                if let Some(t) = w.tabs.active_tab() {
                    if let Some(wv) = w.webviews.get(&t.id) {
                        if t.is_loading {
                            wv.stop();
                        } else {
                            wv.reload();
                        }
                    }
                }
            }
            ShortcutAction::Back => {
                let w = win_rc.borrow();
                if let Some(t) = w.tabs.active_tab() {
                    if let Some(wv) = w.webviews.get(&t.id) {
                        wv.go_back();
                    }
                }
            }
            ShortcutAction::Forward => {
                let w = win_rc.borrow();
                if let Some(t) = w.tabs.active_tab() {
                    if let Some(wv) = w.webviews.get(&t.id) {
                        wv.go_forward();
                    }
                }
            }
            ShortcutAction::FindInPage => Self::open_find_bar(win_rc),
            ShortcutAction::ZoomIn => Self::step_zoom(win_rc, Some(true)),
            ShortcutAction::ZoomOut => Self::step_zoom(win_rc, Some(false)),
            ShortcutAction::ZoomReset => Self::step_zoom(win_rc, None),
            ShortcutAction::ToggleLiteMode => Self::toggle_lite_mode(win_rc),
            ShortcutAction::CommandPalette => Self::open_command_palette(win_rc),
            ShortcutAction::ToggleBookmark => Self::toggle_active_bookmark(win_rc),
            ShortcutAction::Translate => Self::translate_active_tab(win_rc),
            ShortcutAction::OpenBookmarks => Self::open_bookmarks_popup(win_rc, None, None),
            ShortcutAction::ToggleBookmarksBar => Self::toggle_bookmarks_bar(win_rc),
            ShortcutAction::OpenUserscripts => Self::toggle_userscripts_popup(win_rc),
            ShortcutAction::OpenExtensions => Self::toggle_extensions_popup(win_rc),
        }
    }

    fn refresh_bookmarks_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let items = get_storage()
            .map(|st| st.list_bookmark_bar_items(24))
            .unwrap_or_default();
        let mut w = win_rc.borrow_mut();
        w.bookmark_bar_items = items;
        w.relayout();
        w.repaint();
    }

    fn toggle_bookmarks_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let new_vis = {
            let mut w = win_rc.borrow_mut();
            w.bookmarks_bar_visible = !w.bookmarks_bar_visible;
            w.relayout();
            w.repaint();
            w.bookmarks_bar_visible
        };
        APP_CTX.with(|cell| {
            if let Some(app_rc) = cell.borrow().as_ref() {
                app_rc.borrow_mut().config.bookmarks_bar_visible = new_vis;
            }
        });
    }

    fn toggle_active_bookmark(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let (url, title) = {
            let w = win_rc.borrow();
            w.tabs
                .active_tab()
                .map(|t| (t.url.clone(), t.title.clone()))
                .unwrap_or_default()
        };
        if url.is_empty() {
            return;
        }
        if let Some(st) = get_storage() {
            st.toggle_bookmark(&url, &title);
            Self::refresh_bookmarks_bar(win_rc);
        }
    }

    fn open_bookmarks_popup(
        win_rc: &Rc<RefCell<BrowserWindow>>,
        folder_override: Option<String>,
        anchor_override: Option<Rect>,
    ) {
        let Some(st) = get_storage() else {
            return;
        };
        let (bm_opt, anchor, theme, was_vis, cur_folder) = {
            let w = win_rc.borrow();
            if let Some(ref ac) = w.autocomplete {
                ac.hide();
            }
            if let Some(ref menu) = w.kebab_menu {
                menu.hide();
            }
            let Some(ref bm) = w.bookmarks_popup else {
                return;
            };
            let anchor = anchor_override.unwrap_or(w.cached_layout.bookmark_rect);
            (Some(bm.clone()), anchor, w.theme, bm.is_visible(), bm.current_folder())
        };
        if let Some(bm) = bm_opt {
            if was_vis && folder_override.is_none() {
                bm.hide();
            } else {
                let target_folder = folder_override.unwrap_or(cur_folder);
                let (folders, bookmarks) = st.list_dir(&target_folder);
                let all_folders = st.list_all_folders();
                bm.show(anchor, target_folder, folders, bookmarks, all_folders, theme);
            }
        }
    }

    fn handle_bookmark_action(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let action = win_rc
            .borrow()
            .bookmarks_popup
            .as_ref()
            .and_then(|bm| bm.take_action());
        let Some(action) = action else {
            return;
        };
        let Some(st) = get_storage() else {
            return;
        };
        match action {
            BookmarkPopupAction::OpenUrl { url, new_tab } => {
                if new_tab {
                    {
                        let mut w = win_rc.borrow_mut();
                        w.tabs.new_tab(url, true);
                        w.relayout();
                        w.sync_address_bar();
                        w.repaint();
                    }
                    Self::ensure_active_webview(win_rc);
                    sync_companion_snapshot();
                } else {
                    Self::navigate_from_address_bar(win_rc, &url);
                }
            }
            BookmarkPopupAction::OpenFolder(folder) => {
                let (folders, bookmarks) = st.list_dir(&folder);
                let all_folders = st.list_all_folders();
                let bm_opt = win_rc.borrow().bookmarks_popup.clone();
                if let Some(bm) = bm_opt {
                    bm.refresh_dir(folder, folders, bookmarks, all_folders);
                }
            }
            BookmarkPopupAction::CreateFolder { parent, name } => {
                let full_path = if parent.is_empty() {
                    name
                } else {
                    format!("{parent}/{name}")
                };
                st.create_folder(&full_path);
                let (folders, bookmarks) = st.list_dir(&parent);
                let all_folders = st.list_all_folders();
                let bm_opt = win_rc.borrow().bookmarks_popup.clone();
                if let Some(bm) = bm_opt {
                    bm.refresh_dir(parent, folders, bookmarks, all_folders);
                }
                Self::refresh_bookmarks_bar(win_rc);
            }
            BookmarkPopupAction::DeleteFolder(path) => {
                st.delete_folder(&path);
                let cur = win_rc
                    .borrow()
                    .bookmarks_popup
                    .as_ref()
                    .map(|b| b.current_folder())
                    .unwrap_or_default();
                let (folders, bookmarks) = st.list_dir(&cur);
                let all_folders = st.list_all_folders();
                let bm_opt = win_rc.borrow().bookmarks_popup.clone();
                if let Some(bm) = bm_opt {
                    bm.refresh_dir(cur, folders, bookmarks, all_folders);
                }
                Self::refresh_bookmarks_bar(win_rc);
            }
            BookmarkPopupAction::DeleteBookmark(url) => {
                st.remove_bookmark(&url);
                let cur = win_rc
                    .borrow()
                    .bookmarks_popup
                    .as_ref()
                    .map(|b| b.current_folder())
                    .unwrap_or_default();
                let (folders, bookmarks) = st.list_dir(&cur);
                let all_folders = st.list_all_folders();
                let bm_opt = win_rc.borrow().bookmarks_popup.clone();
                if let Some(bm) = bm_opt {
                    bm.refresh_dir(cur, folders, bookmarks, all_folders);
                }
                Self::refresh_bookmarks_bar(win_rc);
            }
            BookmarkPopupAction::MoveBookmark { url, target_folder } => {
                st.move_bookmark(&url, &target_folder);
                let cur = win_rc
                    .borrow()
                    .bookmarks_popup
                    .as_ref()
                    .map(|b| b.current_folder())
                    .unwrap_or_default();
                let (folders, bookmarks) = st.list_dir(&cur);
                let all_folders = st.list_all_folders();
                let bm_opt = win_rc.borrow().bookmarks_popup.clone();
                if let Some(bm) = bm_opt {
                    bm.refresh_dir(cur, folders, bookmarks, all_folders);
                }
                Self::refresh_bookmarks_bar(win_rc);
            }
            BookmarkPopupAction::AddCurrentTab { folder } => {
                let (url, title) = {
                    let w = win_rc.borrow();
                    w.tabs
                        .active_tab()
                        .map(|t| (t.url.clone(), t.title.clone()))
                        .unwrap_or_default()
                };
                if !url.is_empty() {
                    st.add_bookmark_in_folder(&url, &title, &folder);
                }
                let (folders, bookmarks) = st.list_dir(&folder);
                let all_folders = st.list_all_folders();
                let bm_opt = win_rc.borrow().bookmarks_popup.clone();
                if let Some(bm) = bm_opt {
                    bm.refresh_dir(folder, folders, bookmarks, all_folders);
                }
                Self::refresh_bookmarks_bar(win_rc);
            }
        }
    }

    fn open_command_palette(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let Some(st) = get_storage() else {
            return;
        };
        let (pal_opt, items, theme) = {
            let w = win_rc.borrow();
            if let Some(ref ac) = w.autocomplete {
                ac.hide();
            }
            let items = build_palette_items("", &w.tabs.tabs, &st, 12);
            (w.palette.clone(), items, w.theme)
        };
        if let Some(pal) = pal_opt {
            pal.show(items, theme);
        }
    }

    fn refresh_command_palette(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let Some(st) = get_storage() else {
            return;
        };
        let pal_opt = win_rc.borrow().palette.clone();
        if let Some(pal) = pal_opt {
            let query = pal.query();
            let items = {
                let w = win_rc.borrow();
                build_palette_items(&query, &w.tabs.tabs, &st, 12)
            };
            pal.set_items(items);
        }
    }

    fn execute_palette_item(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let pal_opt = win_rc.borrow().palette.clone();
        let Some(pal) = pal_opt else {
            return;
        };
        let Some(kind) = pal.take_executed() else {
            return;
        };
        match kind {
            PaletteItemKind::Tab(idx) => Self::switch_to_tab(win_rc, idx),
            PaletteItemKind::Bookmark(url) | PaletteItemKind::History(url) => {
                Self::navigate_from_address_bar(win_rc, &url);
            }
            PaletteItemKind::Command(cmd) => match cmd {
                PaletteCommand::ToggleLayout => Self::toggle_layout(win_rc),
                PaletteCommand::ToggleTheme => Self::toggle_theme(win_rc),
                PaletteCommand::ToggleLiteMode => Self::toggle_lite_mode(win_rc),
                PaletteCommand::NewTab => Self::handle_shortcut(win_rc, ShortcutAction::NewTab),
                PaletteCommand::NewWindow => {
                    Self::handle_shortcut(win_rc, ShortcutAction::NewWindow)
                }
                PaletteCommand::NewPrivateWindow => {
                    Self::handle_shortcut(win_rc, ShortcutAction::NewPrivateWindow)
                }
                PaletteCommand::ReopenClosedTab => {
                    Self::handle_shortcut(win_rc, ShortcutAction::ReopenClosedTab)
                }
                PaletteCommand::ToggleBookmark => Self::toggle_active_bookmark(win_rc),
                PaletteCommand::ToggleBookmarksBar => Self::toggle_bookmarks_bar(win_rc),
                PaletteCommand::OpenBookmarks => Self::open_bookmarks_popup(win_rc, None, None),
                PaletteCommand::ClearHistory => {
                    if let Some(st) = get_storage() {
                        st.clear_history();
                    }
                }
                PaletteCommand::Translate => Self::translate_active_tab(win_rc),
                PaletteCommand::ToggleCompanion => Self::open_companion_dialog(win_rc),
                PaletteCommand::OpenUserscripts => Self::toggle_userscripts_popup(win_rc),
                PaletteCommand::OpenExtensions => Self::toggle_extensions_popup(win_rc),
                PaletteCommand::ToggleWindowFreeze => Self::toggle_window_freeze(win_rc, false),
                PaletteCommand::FreezeOtherTabs => Self::freeze_other_tabs(win_rc),
            },
        }
    }

    fn toggle_kebab_menu(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let (menu_opt, anchor, entries, theme, is_vis) = {
            let w = win_rc.borrow();
            let Some(ref menu) = w.kebab_menu else {
                return;
            };
            if menu.is_visible() {
                (Some(menu.clone()), w.cached_layout.menu_rect, Vec::new(), w.theme, true)
            } else {
                let lite_active = APP_CTX.with(|cell| {
                    cell.try_borrow()
                        .ok()
                        .and_then(|b| {
                            b.as_ref()
                                .and_then(|a| a.try_borrow().ok().map(|app| app.adblock.is_lite_mode()))
                        })
                        .unwrap_or(false)
                });
                let layout_label = if w.tab_layout == TabLayout::Horizontal {
                    "縦タブに切替".to_string()
                } else {
                    "横タブに切替".to_string()
                };
                let lite_label = if lite_active {
                    "⚡ 軽量モード: ON".to_string()
                } else {
                    "⚡ 軽量モード: OFF".to_string()
                };
                let theme_label = if w.theme == ThemeMode::Dark {
                    "☀ ライトテーマに切替".to_string()
                } else {
                    "☾ ダークテーマに切替".to_string()
                };
                let entries = vec![
                    MenuEntry::Item {
                        action: KebabAction::NewTab,
                        label: "新しいタブ".to_string(),
                        shortcut: "Ctrl+T",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::NewWindow,
                        label: "新しいウィンドウ".to_string(),
                        shortcut: "Ctrl+N",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::NewPrivateWindow,
                        label: "シークレットウィンドウ".to_string(),
                        shortcut: "Ctrl+Shift+N",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::ReopenClosedTab,
                        label: "閉じたタブを復元".to_string(),
                        shortcut: "Ctrl+Shift+T",
                        highlight: false,
                    },
                    MenuEntry::Separator,
                    MenuEntry::Item {
                        action: KebabAction::ToggleLayout,
                        label: layout_label,
                        shortcut: "Ctrl+B",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::ToggleLiteMode,
                        label: lite_label,
                        shortcut: "Ctrl+Shift+L",
                        highlight: lite_active,
                    },
                    MenuEntry::Item {
                        action: KebabAction::ToggleTheme,
                        label: theme_label,
                        shortcut: "",
                        highlight: false,
                    },
                    MenuEntry::Separator,
                    MenuEntry::Item {
                        action: KebabAction::FindInPage,
                        label: "ページ内検索".to_string(),
                        shortcut: "Ctrl+F",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::CommandPalette,
                        label: "コマンドパレット".to_string(),
                        shortcut: "Ctrl+K",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::ToggleBookmarksBar,
                        label: if w.bookmarks_bar_visible {
                            "★ ブックマークバー: ON".to_string()
                        } else {
                            "★ ブックマークバー: OFF".to_string()
                        },
                        shortcut: "Ctrl+Shift+B",
                        highlight: w.bookmarks_bar_visible,
                    },
                    MenuEntry::Item {
                        action: KebabAction::Bookmarks,
                        label: "📂 ブックマーク管理 (フォルダ)".to_string(),
                        shortcut: "Ctrl+Shift+O",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::Translate,
                        label: "🌐 ページ / 選択を翻訳".to_string(),
                        shortcut: "Ctrl+Shift+Y",
                        highlight: false,
                    },
                    MenuEntry::Item {
                        action: KebabAction::Companion,
                        label: if get_companion().map(|c| c.is_running()).unwrap_or(false) {
                            "📱 スマホ連携 (接続中 QR)".to_string()
                        } else {
                            "📱 スマホ左手デバイス連携".to_string()
                        },
                        shortcut: "",
                        highlight: get_companion().map(|c| c.is_running()).unwrap_or(false),
                    },
                    MenuEntry::Item {
                        action: KebabAction::Userscripts,
                        label: {
                            let (en, tot) = get_userscripts().map(|u| u.counts()).unwrap_or((0, 0));
                            format!("🧩 ユーザースクリプト ({en}/{tot})")
                        },
                        shortcut: "Ctrl+Shift+U",
                        highlight: get_userscripts().map(|u| u.counts().0 > 0).unwrap_or(false),
                    },
                    MenuEntry::Item {
                        action: KebabAction::Extensions,
                        label: {
                            let (en, tot) = get_extensions().map(|e| e.counts()).unwrap_or((0, 0));
                            format!("🧱 Chrome 拡張 ({en}/{tot})")
                        },
                        shortcut: "Ctrl+Shift+E",
                        highlight: get_extensions().map(|e| e.counts().0 > 0).unwrap_or(false),
                    },
                    MenuEntry::Item {
                        action: KebabAction::ClearHistory,
                        label: "閲覧履歴を削除".to_string(),
                        shortcut: "",
                        highlight: false,
                    },
                ];
                (Some(menu.clone()), w.cached_layout.menu_rect, entries, w.theme, false)
            }
        };
        if let Some(menu) = menu_opt {
            if is_vis {
                menu.hide();
            } else {
                menu.show(anchor, entries, theme);
            }
        }
    }

    fn execute_kebab_action(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let menu_opt = win_rc.borrow().kebab_menu.clone();
        let Some(menu) = menu_opt else {
            return;
        };
        let Some(action) = menu.take_executed() else {
            return;
        };
        match action {
            KebabAction::NewTab => Self::handle_shortcut(win_rc, ShortcutAction::NewTab),
            KebabAction::NewWindow => Self::handle_shortcut(win_rc, ShortcutAction::NewWindow),
            KebabAction::NewPrivateWindow => {
                Self::handle_shortcut(win_rc, ShortcutAction::NewPrivateWindow)
            }
            KebabAction::ReopenClosedTab => {
                Self::handle_shortcut(win_rc, ShortcutAction::ReopenClosedTab)
            }
            KebabAction::ToggleLayout => Self::toggle_layout(win_rc),
            KebabAction::ToggleLiteMode => Self::toggle_lite_mode(win_rc),
            KebabAction::ToggleTheme => Self::toggle_theme(win_rc),
            KebabAction::FindInPage => Self::open_find_bar(win_rc),
            KebabAction::CommandPalette => Self::open_command_palette(win_rc),
            KebabAction::ToggleBookmarksBar => Self::toggle_bookmarks_bar(win_rc),
            KebabAction::Bookmarks => Self::open_bookmarks_popup(win_rc, None, None),
            KebabAction::Translate => Self::translate_active_tab(win_rc),
            KebabAction::Companion => Self::open_companion_dialog(win_rc),
            KebabAction::Userscripts => Self::toggle_userscripts_popup(win_rc),
            KebabAction::Extensions => Self::toggle_extensions_popup(win_rc),
            KebabAction::ClearHistory => {
                if let Some(st) = get_storage() {
                    st.clear_history();
                }
            }
        }
    }

    fn toggle_userscripts_popup(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let Some(us_mgr) = get_userscripts() else {
            return;
        };
        let (popup_opt, anchor, theme, is_vis) = {
            let w = win_rc.borrow();
            if let Some(ref ac) = w.autocomplete {
                ac.hide();
            }
            if let Some(ref menu) = w.kebab_menu {
                menu.hide();
            }
            if let Some(ref bm) = w.bookmarks_popup {
                bm.hide();
            }
            if let Some(ref ex) = w.extensions_popup {
                ex.hide();
            }
            let Some(ref us) = w.userscripts_popup else {
                return;
            };
            (Some(us.clone()), w.cached_layout.menu_rect, w.theme, us.is_visible())
        };
        if let Some(popup) = popup_opt {
            if is_vis {
                popup.hide();
            } else {
                us_mgr.reload();
                popup.show(anchor, us_mgr.list(), theme);
            }
        }
    }

    fn handle_userscript_action(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let action = win_rc
            .borrow()
            .userscripts_popup
            .as_ref()
            .and_then(|u| u.take_action());
        let Some(action) = action else {
            return;
        };
        let Some(us_mgr) = get_userscripts() else {
            return;
        };
        match action {
            UserscriptPopupAction::Toggle(id) => {
                let disabled = us_mgr.toggle_enabled(&id);
                APP_CTX.with(|cell| {
                    if let Some(app_rc) = cell.borrow().as_ref() {
                        app_rc.borrow_mut().config.disabled_userscripts = disabled;
                    }
                });
            }
            UserscriptPopupAction::Delete(id) => {
                if let Ok(disabled) = us_mgr.delete_script(&id) {
                    APP_CTX.with(|cell| {
                        if let Some(app_rc) = cell.borrow().as_ref() {
                            app_rc.borrow_mut().config.disabled_userscripts = disabled;
                        }
                    });
                }
            }
            UserscriptPopupAction::OpenFolder => {
                us_mgr.open_folder_in_explorer();
            }
            UserscriptPopupAction::CreateSample => {
                let _ = us_mgr.create_sample_script();
            }
            UserscriptPopupAction::Reload => {
                us_mgr.reload();
            }
        }
        let popup_opt = win_rc.borrow().userscripts_popup.clone();
        if let Some(popup) = popup_opt {
            popup.refresh(us_mgr.list());
        }
    }

    fn apply_pending_gm_xhr(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let items: Vec<(TabId, u64, GmXhrResponse)> = {
            let w = win_rc.borrow();
            let Ok(mut guard) = w.pending_gm_xhr.lock() else {
                return;
            };
            guard.drain(..).collect()
        };
        if items.is_empty() {
            return;
        }
        let w = win_rc.borrow();
        for (tab_id, req_id, resp) in items {
            let Some(wv) = w.webviews.get(&tab_id) else {
                continue;
            };
            if let Ok(json) = serde_json::to_string(&resp) {
                let js = format!(
                    "if(typeof window.__hbGmXhrResolve==='function'){{window.__hbGmXhrResolve({req_id},{json});}}"
                );
                wv.execute_script_fire_and_forget(&js);
            }
        }
    }

    fn sync_extensions_to_profile(
        profile7: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Profile7,
        force_new_only: bool,
    ) {
        let already_synced = APP_CTX.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|b| {
                    b.as_ref().and_then(|a| {
                        a.try_borrow_mut().ok().map(|mut app| {
                            let prev = app.extensions_synced;
                            app.extensions_synced = true;
                            prev
                        })
                    })
                })
                .unwrap_or(true)
        });
        if !force_new_only && already_synced {
            return;
        }
        let Some(ext_mgr) = get_extensions() else {
            return;
        };
        for entry in ext_mgr.entries() {
            if entry.webview_ext_id.is_some() {
                continue;
            }
            let ext_id = entry.id.clone();
            let initially_enabled = entry.enabled;
            let mgr_clone = ext_mgr.clone();
            let prof_clone = profile7.clone();
            load_browser_extension(profile7, &entry.folder_path, move |wv_id_opt| {
                if let Some(wv_id) = wv_id_opt {
                    mgr_clone.set_webview_ext_id(&ext_id, wv_id.clone());
                    if !initially_enabled {
                        set_browser_extension_enabled(&prof_clone, &wv_id, false);
                    }
                }
            });
        }
    }

    fn toggle_extensions_popup(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let Some(ext_mgr) = get_extensions() else {
            return;
        };
        let (popup_opt, anchor, theme, is_vis, prof_opt) = {
            let w = win_rc.borrow();
            if let Some(ref ac) = w.autocomplete {
                ac.hide();
            }
            if let Some(ref menu) = w.kebab_menu {
                menu.hide();
            }
            if let Some(ref bm) = w.bookmarks_popup {
                bm.hide();
            }
            if let Some(ref us) = w.userscripts_popup {
                us.hide();
            }
            let prof = w.webviews.values().find_map(|wv| wv.profile7());
            let Some(ref ex) = w.extensions_popup else {
                return;
            };
            (Some(ex.clone()), w.cached_layout.menu_rect, w.theme, ex.is_visible(), prof)
        };
        if let Some(popup) = popup_opt {
            if is_vis {
                popup.hide();
            } else {
                ext_mgr.reload();
                if let Some(ref p7) = prof_opt {
                    Self::sync_extensions_to_profile(p7, true);
                }
                popup.show(anchor, ext_mgr.list(), theme);
            }
        }
    }

    fn handle_extension_action(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let action = win_rc
            .borrow()
            .extensions_popup
            .as_ref()
            .and_then(|u| u.take_action());
        let Some(action) = action else {
            return;
        };
        let Some(ext_mgr) = get_extensions() else {
            return;
        };
        let prof_opt = win_rc
            .borrow()
            .webviews
            .values()
            .find_map(|wv| wv.profile7());

        match action {
            ExtensionPopupAction::Toggle(id) => {
                let (new_en, wv_id_opt, disabled) = ext_mgr.toggle_enabled(&id);
                APP_CTX.with(|cell| {
                    if let Some(app_rc) = cell.borrow().as_ref() {
                        app_rc.borrow_mut().config.disabled_extensions = disabled;
                    }
                });
                if let (Some(p7), Some(wv_id)) = (prof_opt.as_ref(), wv_id_opt.as_deref()) {
                    set_browser_extension_enabled(p7, wv_id, new_en);
                }
                if let Some(popup) = win_rc.borrow().extensions_popup.clone() {
                    popup.refresh(ext_mgr.list(), None);
                }
            }
            ExtensionPopupAction::Delete(id) => {
                {
                    let mut w = win_rc.borrow_mut();
                    if let Some(wv) = w.ext_popup_webview.take() {
                        wv.close();
                    }
                    if let Some(ref host) = w.ext_host_popup {
                        host.hide();
                    }
                }
                if let Ok((wv_id_opt, disabled)) = ext_mgr.delete_extension(&id) {
                    APP_CTX.with(|cell| {
                        if let Some(app_rc) = cell.borrow().as_ref() {
                            app_rc.borrow_mut().config.disabled_extensions = disabled;
                        }
                    });
                    if let (Some(p7), Some(wv_id)) = (prof_opt.as_ref(), wv_id_opt.as_deref()) {
                        remove_browser_extension(p7, wv_id);
                    }
                }
                if let Some(popup) = win_rc.borrow().extensions_popup.clone() {
                    popup.refresh(ext_mgr.list(), None);
                }
            }
            ExtensionPopupAction::OpenFolder => {
                ext_mgr.open_folder_in_explorer();
            }
            ExtensionPopupAction::Reload => {
                ext_mgr.reload();
                if let Some(ref p7) = prof_opt {
                    Self::sync_extensions_to_profile(p7, true);
                }
                if let Some(popup) = win_rc.borrow().extensions_popup.clone() {
                    popup.refresh(ext_mgr.list(), Some("再読み込み完了".to_string()));
                }
            }
            ExtensionPopupAction::InstallCws(input) => {
                let (hwnd_raw, pending, ext_dir, popup_opt) = {
                    let w = win_rc.borrow();
                    (
                        w.hwnd.0 as isize,
                        w.pending_cws_installs.clone(),
                        ext_mgr.dir(),
                        w.extensions_popup.clone(),
                    )
                };
                if let Some(popup) = popup_opt {
                    popup.set_status("Chrome Web Store からダウンロード中...".to_string());
                }
                let mgr_bg = ext_mgr.clone();
                std::thread::spawn(move || {
                    let outcome = download_and_extract_cws(&input, &ext_dir).map(|(id, _)| {
                        mgr_bg.reload();
                        mgr_bg
                            .get(&id)
                            .map(|e| format!("導入完了: {}", e.name))
                            .unwrap_or_else(|| format!("導入完了: {id}"))
                    });
                    if let Ok(mut guard) = pending.lock() {
                        guard.push(outcome);
                    }
                    let notify_hwnd = HWND(hwnd_raw as _);
                    unsafe {
                        let _ = PostMessageW(
                            Some(notify_hwnd),
                            WM_HAYABUSA_EXT_INSTALL_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                });
            }
            ExtensionPopupAction::OpenUi(id) => {
                Self::open_extension_ui(win_rc, &id);
            }
        }
    }

    fn apply_pending_cws_installs(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let results: Vec<Result<String, String>> = {
            let w = win_rc.borrow();
            let Ok(mut guard) = w.pending_cws_installs.lock() else {
                return;
            };
            guard.drain(..).collect()
        };
        if results.is_empty() {
            return;
        }
        let Some(ext_mgr) = get_extensions() else {
            return;
        };
        let prof_opt = win_rc
            .borrow()
            .webviews
            .values()
            .find_map(|wv| wv.profile7());
        if let Some(ref p7) = prof_opt {
            Self::sync_extensions_to_profile(p7, true);
        }
        let ext_boot = APP_CTX.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|b| {
                    b.as_ref()
                        .and_then(|a| a.try_borrow().ok().map(|app| app.extensions_enabled_at_boot))
                })
                .unwrap_or(false)
        });
        let last_msg = match results.last().unwrap() {
            Ok(m) => {
                if !ext_boot {
                    format!("{m}（初回有効化のため再起動してください）")
                } else {
                    m.clone()
                }
            }
            Err(e) => format!("エラー: {e}"),
        };
        if let Some(popup) = win_rc.borrow().extensions_popup.clone() {
            popup.refresh(ext_mgr.list(), Some(last_msg));
        }
    }

    fn open_extension_ui(win_rc: &Rc<RefCell<BrowserWindow>>, id: &str) {
        let Some(ext_mgr) = get_extensions() else {
            return;
        };
        let Some(entry) = ext_mgr.get(id) else {
            return;
        };
        let Some(page) = entry.ui_entry_page() else {
            return;
        };
        let env_opt = APP_CTX.with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|b| b.as_ref().and_then(|a| a.try_borrow().ok().and_then(|app| app.env.clone())))
        });
        let Some(env) = env_opt else {
            return;
        };

        let (host_opt, anchor, hwnd_raw, pending_bridge) = {
            let mut w = win_rc.borrow_mut();
            if let Some(ref ex) = w.extensions_popup {
                ex.hide();
            }
            if let Some(old_wv) = w.ext_popup_webview.take() {
                old_wv.close();
            }
            (
                w.ext_host_popup.clone(),
                w.cached_layout.menu_rect,
                w.hwnd.0 as isize,
                w.pending_ext_bridge.clone(),
            )
        };

        let Some(host) = host_opt else {
            return;
        };
        let bounds = host.show(anchor, &entry.name);
        let bridge_js = build_popup_chrome_bridge_js(&entry);
        let win_weak = Rc::downgrade(win_rc);

        ExtensionPopupWebView::create(
            &env,
            host.hwnd,
            bounds,
            &entry.id,
            &entry.folder_path,
            &page,
            &bridge_js,
            Box::new(move |msg| {
                if let Ok(mut guard) = pending_bridge.lock() {
                    guard.push(msg);
                }
                let notify_hwnd = HWND(hwnd_raw as _);
                unsafe {
                    let _ = PostMessageW(
                        Some(notify_hwnd),
                        WM_HAYABUSA_EXT_BRIDGE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }),
            move |res| {
                let Some(rc) = win_weak.upgrade() else {
                    return;
                };
                if let Ok(wv) = res {
                    let mut w = rc.borrow_mut();
                    let mut cr = RECT::default();
                    unsafe {
                        let _ = GetClientRect(host.hwnd, &mut cr);
                    }
                    wv.set_bounds(cr);
                    w.ext_popup_webview = Some(wv);
                }
            },
        );
    }

    fn apply_pending_ext_bridge(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let msgs: Vec<String> = {
            let w = win_rc.borrow();
            let Ok(mut guard) = w.pending_ext_bridge.lock() else {
                return;
            };
            guard.drain(..).collect()
        };
        for raw in msgs {
            let Ok(msg) = serde_json::from_str::<ExtBridgeMessage>(&raw) else {
                continue;
            };
            match msg {
                ExtBridgeMessage::TabsQuery { req_id, active } => {
                    let tabs: Vec<ChromeTabInfo> = {
                        let w = win_rc.borrow();
                        let active_idx = w.tabs.active_index;
                        w.tabs
                            .tabs
                            .iter()
                            .enumerate()
                            .filter(|(idx, _)| match active {
                                Some(true) => *idx == active_idx,
                                Some(false) => *idx != active_idx,
                                None => true,
                            })
                            .map(|(idx, t)| ChromeTabInfo {
                                id: t.id.0 as u64,
                                index: idx,
                                active: idx == active_idx,
                                title: t.title.clone(),
                                url: t.url.clone(),
                                pinned: t.pinned,
                            })
                            .collect()
                    };
                    if let Ok(json) = serde_json::to_string(&tabs) {
                        if let Some(ref pv) = win_rc.borrow().ext_popup_webview {
                            pv.resolve_bridge(req_id, &json);
                        }
                    }
                }
                ExtBridgeMessage::TabsCreate { req_id, url, active } => {
                    let (search, home) = APP_CTX.with(|cell| {
                        cell.try_borrow()
                            .ok()
                            .and_then(|b| {
                                b.as_ref().and_then(|a| {
                                    a.try_borrow().ok().map(|app| {
                                        (
                                            app.config.search_engine_url.clone(),
                                            app.config.homepage.clone(),
                                        )
                                    })
                                })
                            })
                            .unwrap_or_else(|| {
                                (
                                    "https://www.google.com/search?q={}".to_string(),
                                    "https://www.google.com".to_string(),
                                )
                            })
                    });
                    let resolved = resolve_input(&url, &search, &home);
                    Self::open_tab(win_rc, resolved, active);
                    let info_opt = {
                        let w = win_rc.borrow();
                        let active_idx = w.tabs.active_index;
                        w.tabs.tabs.get(active_idx).map(|t| ChromeTabInfo {
                            id: t.id.0 as u64,
                            index: active_idx,
                            active: true,
                            title: t.title.clone(),
                            url: t.url.clone(),
                            pinned: t.pinned,
                        })
                    };
                    let json = info_opt
                        .and_then(|i| serde_json::to_string(&i).ok())
                        .unwrap_or_else(|| "null".to_string());
                    if let Some(ref pv) = win_rc.borrow().ext_popup_webview {
                        pv.resolve_bridge(req_id, &json);
                    }
                }
                ExtBridgeMessage::TabsUpdate { req_id, url } => {
                    if let Some(u) = url {
                        Self::navigate_from_address_bar(win_rc, &u);
                    }
                    let info_opt = {
                        let w = win_rc.borrow();
                        let active_idx = w.tabs.active_index;
                        w.tabs.tabs.get(active_idx).map(|t| ChromeTabInfo {
                            id: t.id.0 as u64,
                            index: active_idx,
                            active: true,
                            title: t.title.clone(),
                            url: t.url.clone(),
                            pinned: t.pinned,
                        })
                    };
                    let json = info_opt
                        .and_then(|i| serde_json::to_string(&i).ok())
                        .unwrap_or_else(|| "null".to_string());
                    if let Some(ref pv) = win_rc.borrow().ext_popup_webview {
                        pv.resolve_bridge(req_id, &json);
                    }
                }
                ExtBridgeMessage::TabsRemove { req_id, tab_id } => {
                    let idx_opt = win_rc
                        .borrow()
                        .tabs
                        .tabs
                        .iter()
                        .position(|t| t.id.0 as u64 == tab_id);
                    if let Some(idx) = idx_opt {
                        Self::close_tab_at(win_rc, idx);
                    }
                    if let Some(ref pv) = win_rc.borrow().ext_popup_webview {
                        pv.resolve_bridge(req_id, "null");
                    }
                }
                ExtBridgeMessage::TabsSendMessage { req_id, message } => {
                    if let Ok(msg_json) = serde_json::to_string(&message) {
                        let js = format!(
                            "window.dispatchEvent(new CustomEvent('__hb_ext_msg',{{detail:{msg_json}}}));"
                        );
                        let w = win_rc.borrow();
                        if let Some(t) = w.tabs.active_tab() {
                            if let Some(wv) = w.webviews.get(&t.id) {
                                wv.execute_script_fire_and_forget(&js);
                            }
                        }
                    }
                    if let Some(ref pv) = win_rc.borrow().ext_popup_webview {
                        pv.resolve_bridge(req_id, "null");
                    }
                }
            }
        }
    }

    fn open_companion_dialog(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let Some(comp) = get_companion() else {
            return;
        };
        let (hwnd, qr_opt, theme) = {
            let w = win_rc.borrow();
            (w.hwnd, w.qr_dialog.clone(), w.theme)
        };
        if let Ok(url) = comp.start(hwnd) {
            sync_companion_snapshot();
            if let Some(qr) = qr_opt {
                qr.show(url, theme);
            }
        }
    }

    fn translate_active_tab(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let (tab_id, hwnd, pending, wv_exists) = {
            let w = win_rc.borrow();
            let Some(tab) = w.tabs.active_tab() else {
                return;
            };
            (
                tab.id,
                w.hwnd,
                w.pending_translations.clone(),
                w.webviews.contains_key(&tab.id),
            )
        };
        if !wv_exists {
            return;
        }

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

        let w = win_rc.borrow();
        let Some(wv) = w.webviews.get(&tab_id) else {
            return;
        };
        let hwnd_raw = hwnd.0 as isize;
        wv.execute_script_with_result(extract_js, move |res_opt| {
            let Some(raw) = res_opt else {
                return;
            };
            let Ok(inner) = serde_json::from_str::<String>(&raw) else {
                return;
            };
            if inner == "RESTORED" {
                return;
            }
            let Ok(payload) = serde_json::from_str::<TranslateJsPayload>(&inner) else {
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
                if let Ok(mut guard) = pending.lock() {
                    guard.push((tab_id, output));
                }
                let notify_hwnd = HWND(hwnd_raw as _);
                unsafe {
                    let _ = PostMessageW(
                        Some(notify_hwnd),
                        WM_HAYABUSA_TRANSLATE_DONE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });
        });
    }

    fn apply_pending_translations(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let items: Vec<(TabId, TranslateOutput)> = {
            let w = win_rc.borrow();
            let Ok(mut guard) = w.pending_translations.lock() else {
                return;
            };
            guard.drain(..).collect()
        };
        if items.is_empty() {
            return;
        }
        let w = win_rc.borrow();
        for (tab_id, out) in items {
            let Some(wv) = w.webviews.get(&tab_id) else {
                continue;
            };
            match out {
                TranslateOutput::Selection(text) => {
                    let json_text = serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".to_string());
                    let js = format!(
                        r#"(function(){{
  const old=document.getElementById("hb-trans-card"); if(old) old.remove();
  const c=document.createElement("div"); c.id="hb-trans-card";
  c.style.cssText="position:fixed;right:18px;bottom:18px;z-index:2147483647;max-width:380px;max-height:240px;overflow:auto;background:#18181f;color:#eeeef2;border:1px solid #38bdf8;border-radius:10px;padding:12px 14px;font:13px/1.5 system-ui,sans-serif;box-shadow:0 8px 28px rgba(0,0,0,.55);";
  const hdr=document.createElement("div"); hdr.style.cssText="display:flex;justify-content:space-between;align-items:center;margin-bottom:6px;font-size:11px;color:#38bdf8;font-weight:700;";
  hdr.textContent="🌐 Hayabusa 翻訳";
  const btns=document.createElement("span");
  const cp=document.createElement("button"); cp.textContent="コピー"; cp.style.cssText="background:#272732;color:#eeeef2;border:1px solid #3f3f4e;border-radius:5px;padding:2px 8px;margin-right:6px;cursor:pointer;font-size:11px;";
  cp.onclick=()=>navigator.clipboard&&navigator.clipboard.writeText({json_text});
  const cl=document.createElement("button"); cl.textContent="×"; cl.style.cssText="background:transparent;color:#9494a0;border:none;cursor:pointer;font-size:15px;";
  cl.onclick=()=>c.remove();
  btns.appendChild(cp); btns.appendChild(cl); hdr.appendChild(btns);
  const body=document.createElement("div"); body.style.whiteSpace="pre-wrap"; body.textContent={json_text};
  c.appendChild(hdr); c.appendChild(body); document.body.appendChild(c);
}})()"#
                    );
                    wv.execute_script_fire_and_forget(&js);
                }
                TranslateOutput::Page(translated) => {
                    let json_arr =
                        serde_json::to_string(&translated).unwrap_or_else(|_| "[]".to_string());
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
    p.style.cssText="position:fixed;top:12px;right:16px;z-index:2147483647;background:#18181f;color:#38bdf8;border:1px solid #38bdf8;border-radius:999px;padding:5px 12px;font:12px system-ui,sans-serif;cursor:pointer;box-shadow:0 4px 14px rgba(0,0,0,.4);";
    p.textContent="🌐 翻訳済み (クリックで元に戻す)";
    p.onclick=()=>{{
      for(let i=0;i<window.__hbTransNodes.length;i++){{try{{window.__hbTransNodes[i].nodeValue=window.__hbTransOrig[i];}}catch{{}}}}
      window.__hbTranslated=false; p.remove();
    }};
    document.body.appendChild(p);
  }}
}})()"#
                    );
                    wv.execute_script_fire_and_forget(&js);
                }
                TranslateOutput::Error(err) => {
                    let msg = serde_json::to_string(&format!("翻訳エラー: {err}"))
                        .unwrap_or_else(|_| "\"翻訳エラー\"".to_string());
                    let js = format!(
                        r#"(function(){{
  const old=document.getElementById("hb-trans-card"); if(old) old.remove();
  const c=document.createElement("div"); c.id="hb-trans-card";
  c.style.cssText="position:fixed;right:18px;bottom:18px;z-index:2147483647;background:#18181f;color:#f87171;border:1px solid #f87171;border-radius:8px;padding:10px 14px;font:12px system-ui,sans-serif;";
  c.textContent={msg}; setTimeout(()=>c.remove(),4000); document.body.appendChild(c);
}})()"#
                    );
                    wv.execute_script_fire_and_forget(&js);
                }
            }
        }
    }

    fn open_find_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let find_hwnd = {
            let mut w = win_rc.borrow_mut();
            if !w.find_open {
                w.find_open = true;
                w.relayout();
                w.repaint();
            }
            w.find_edit_hwnd
        };
        unsafe {
            let _ = SetFocus(Some(find_hwnd));
            SendMessageW(find_hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1isize)));
        }
    }

    fn close_find_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let mut w = win_rc.borrow_mut();
        if w.find_open {
            w.find_open = false;
            w.find_match_current = 0;
            w.find_match_total = 0;
            w.relayout();
            w.repaint();
        }
        if let Some(t) = w.tabs.active_tab() {
            if let Some(wv) = w.webviews.get(&t.id) {
                wv.clear_find_selection();
                wv.focus();
            }
        }
    }

    fn find_in_active_tab(win_rc: &Rc<RefCell<BrowserWindow>>, query: &str, step: i32) {
        let win_weak = Rc::downgrade(win_rc);
        let q = query.to_string();
        let w = win_rc.borrow();
        let active_id = w.tabs.active_tab().map(|t| t.id);
        drop(w);

        {
            let mut w = win_rc.borrow_mut();
            w.find_query = q.clone();
            if q.is_empty() {
                w.find_match_current = 0;
                w.find_match_total = 0;
                w.repaint();
            }
        }

        if let Some(id) = active_id {
            let w = win_rc.borrow();
            if let Some(wv) = w.webviews.get(&id) {
                wv.find_in_page(&q, step, move |cur, total| {
                    if let Some(rc) = win_weak.upgrade() {
                        if let Ok(mut w) = rc.try_borrow_mut() {
                            w.find_match_current = cur;
                            w.find_match_total = total;
                            w.repaint();
                        }
                    }
                });
            }
        }
    }

    fn step_zoom(win_rc: &Rc<RefCell<BrowserWindow>>, dir: Option<bool>) {
        let mut w = win_rc.borrow_mut();
        let Some(t) = w.tabs.active_tab_mut() else {
            return;
        };
        let new_zoom = match dir {
            Some(true) => next_zoom_in(t.zoom_factor),
            Some(false) => next_zoom_out(t.zoom_factor),
            None => 1.0,
        };
        t.zoom_factor = new_zoom;
        let id = t.id;
        if let Some(wv) = w.webviews.get(&id) {
            wv.set_zoom_factor(new_zoom);
        }
        w.relayout();
        w.repaint();
    }

    fn toggle_lite_mode(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let new_lite = APP_CTX.with(|cell| {
            let b = cell.borrow();
            let Some(app_rc) = b.as_ref() else {
                return false;
            };
            let mut app = app_rc.borrow_mut();
            let active = app.adblock.toggle_lite_mode();
            app.config.lite_mode = active;
            active
        });
        let _ = new_lite;
        {
            let w = win_rc.borrow();
            if let Some(t) = w.tabs.active_tab() {
                if let Some(wv) = w.webviews.get(&t.id) {
                    wv.reload();
                }
            }
            w.repaint();
        }
    }

    fn focus_address_bar(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let edit_hwnd = win_rc.borrow().edit_hwnd;
        unsafe {
            let _ = SetFocus(Some(edit_hwnd));
            SendMessageW(edit_hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1isize)));
        }
    }

    fn toggle_layout(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let new_layout = {
            let mut w = win_rc.borrow_mut();
            w.tab_layout = w.tab_layout.toggled();
            w.scroll_offset = 0;
            w.relayout();
            w.repaint();
            w.tab_layout
        };
        APP_CTX.with(|cell| {
            if let Some(app_rc) = cell.borrow().as_ref() {
                app_rc.borrow_mut().config.tab_layout = new_layout;
            }
        });
    }

    fn toggle_theme(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let new_theme = {
            let mut w = win_rc.borrow_mut();
            w.theme = w.theme.toggled();
            let palette = Palette::for_mode(w.theme);
            unsafe {
                if !w.edit_brush.is_invalid() {
                    let _ = DeleteObject(w.edit_brush.into());
                }
                w.edit_brush = CreateSolidBrush(palette.address_bg);
                let _ = InvalidateRect(Some(w.edit_hwnd), None, true);
                let _ = InvalidateRect(Some(w.find_edit_hwnd), None, true);
            }
            w.repaint();
            w.theme
        };
        APP_CTX.with(|cell| {
            if let Some(app_rc) = cell.borrow().as_ref() {
                app_rc.borrow_mut().config.theme = new_theme;
            }
        });
    }

    fn run_memory_maintenance(win_rc: &Rc<RefCell<BrowserWindow>>) {
        let (max_loaded, suspend_secs) = APP_CTX.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|a| {
                    let cfg = &a.borrow().config;
                    (cfg.max_loaded_tabs, cfg.suspend_after_secs)
                })
                .unwrap_or((12, 180))
        });

        let to_discard = win_rc.borrow().tabs.select_tabs_to_discard(max_loaded);
        if !to_discard.is_empty() {
            let mut w = win_rc.borrow_mut();
            for id in to_discard {
                if let Some(wv) = w.webviews.remove(&id) {
                    wv.close();
                }
                if let Some(t) = w.tabs.tab_mut_by_id(id) {
                    t.lifecycle = TabLifecycle::Discarded;
                    t.is_loading = false;
                }
            }
            w.repaint();
        }

        let to_suspend = win_rc
            .borrow()
            .tabs
            .select_tabs_to_suspend(Instant::now(), suspend_secs);
        for id in to_suspend {
            let win_weak = Rc::downgrade(win_rc);
            let w = win_rc.borrow();
            if let Some(wv) = w.webviews.get(&id) {
                wv.try_suspend(move |ok| {
                    if ok {
                        if let Some(rc) = win_weak.upgrade() {
                            let mut w = rc.borrow_mut();
                            let is_active =
                                w.tabs.active_tab().map(|a| a.id == id).unwrap_or(false);
                            if !is_active {
                                if let Some(t) = w.tabs.tab_mut_by_id(id) {
                                    t.lifecycle = TabLifecycle::Suspended;
                                }
                                w.repaint();
                            }
                        }
                    }
                });
            }
        }
    }

    fn paint(&self, hdc_screen: HDC, width: i32, height: i32, font_ui: HFONT, font_small: HFONT) {
        let p = Palette::for_mode(self.theme);
        let ui = &self.cached_layout;

        unsafe {
            let mem_dc = CreateCompatibleDC(Some(hdc_screen));
            let bmp = CreateCompatibleBitmap(hdc_screen, width, height);
            let old_bmp = SelectObject(mem_dc, bmp.into());
            let old_font = SelectObject(mem_dc, font_ui.into());
            SetBkMode(mem_dc, TRANSPARENT);

            // Fill chrome background
            fill_rect(mem_dc, Rect::new(0, 0, width, height), p.bg);

            // Toolbar surface
            let tb_top = if self.tab_layout == TabLayout::Horizontal {
                crate::ui::theme::TAB_BAR_HEIGHT
            } else {
                0
            };
            let tb_rect = Rect::new(0, tb_top, width, tb_top + crate::ui::theme::TOOLBAR_HEIGHT);
            fill_rect(mem_dc, tb_rect, p.surface);
            draw_hline(mem_dc, 0, width, tb_rect.bottom - 1, p.border);

            // Sidebar surface in vertical mode
            if let Some(sb) = ui.sidebar_rect {
                fill_rect(mem_dc, sb, p.bg);
                draw_vline(mem_dc, sb.right - 1, sb.top, sb.bottom, p.border);
            }

            // Draw tabs
            let list_clip_top = if ui.sidebar_rect.is_some() {
                ui.new_tab_rect.bottom + 2
            } else {
                0
            };

            for (idx, (tab, rect)) in self.tabs.tabs.iter().zip(ui.tab_rects.iter()).enumerate() {
                if rect.bottom <= list_clip_top {
                    continue;
                }
                let is_active = idx == self.tabs.active_index;
                let is_hover = matches!(
                    self.hover_target,
                    HitTarget::Tab(h) | HitTarget::TabFreeze(h) | HitTarget::TabClose(h) if h == idx
                );
                let tab_bg = if is_active {
                    p.tab_active
                } else if is_hover {
                    p.tab_hover
                } else {
                    p.bg
                };
                fill_rect(mem_dc, *rect, tab_bg);
                if is_active {
                    // Subtle accent indicator bar (purple when in private mode)
                    let accent = if self.is_private {
                        p.private_accent
                    } else {
                        p.accent
                    };
                    let ind = if self.tab_layout == TabLayout::Horizontal {
                        Rect::new(rect.left, rect.top, rect.right, rect.top + 2)
                    } else {
                        Rect::new(rect.left, rect.top + 4, rect.left + 3, rect.bottom - 4)
                    };
                    fill_rect(mem_dc, ind, accent);
                }

                // Lifecycle status dot
                let dot_color = match tab.lifecycle {
                    TabLifecycle::Active => p.dot_active,
                    TabLifecycle::Suspended => p.dot_suspended,
                    TabLifecycle::Discarded | TabLifecycle::Unloaded => p.dot_discarded,
                };
                let cy = (rect.top + rect.bottom) / 2;
                let cx = rect.left + 11;
                draw_dot(mem_dc, cx, cy, 3, dot_color);

                // Title text
                let close_r = ui.tab_close_rects[idx];
                let freeze_r_opt = ui.tab_freeze_rects.get(idx).and_then(|r| *r);
                let text_right = freeze_r_opt.map(|fr| fr.left - 2).unwrap_or(close_r.left - 2);
                let text_r = Rect::new(rect.left + 20, rect.top, text_right, rect.bottom);
                let is_tab_frozen =
                    matches!(tab.lifecycle, TabLifecycle::Suspended | TabLifecycle::Discarded);
                let label = if tab.pinned {
                    format!("📌 {}", tab.title)
                } else if tab.is_audio_playing {
                    format!("🔊 {}", tab.title)
                } else {
                    tab.title.clone()
                };
                let text_color = if is_active && !is_tab_frozen {
                    p.text
                } else {
                    p.text_muted
                };
                draw_text(mem_dc, &label, text_r, text_color, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

                // Tab freeze button ❄ (next to ×)
                if let Some(fr) = freeze_r_opt {
                    let fr_hover = self.hover_target == HitTarget::TabFreeze(idx);
                    if fr_hover {
                        fill_rect(mem_dc, fr, p.surface);
                    }
                    let fr_color = if fr_hover || is_tab_frozen {
                        p.accent
                    } else {
                        p.text_muted
                    };
                    draw_text(mem_dc, "❄", fr, fr_color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }

                // Close button ×
                let close_hover = self.hover_target == HitTarget::TabClose(idx);
                let close_color = if close_hover { p.text } else { p.text_muted };
                draw_text(mem_dc, "×", close_r, close_color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            // New tab button
            let new_tab_bg = if self.hover_target == HitTarget::NewTab {
                p.tab_hover
            } else {
                p.surface
            };
            fill_rect(mem_dc, ui.new_tab_rect, new_tab_bg);
            let new_tab_label = if ui.sidebar_rect.is_some() {
                "+ New Tab"
            } else {
                "+"
            };
            draw_text(mem_dc, new_tab_label, ui.new_tab_rect, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            // Window freeze button (below minimize button in horizontal mode, or toolbar in vertical mode)
            {
                SelectObject(mem_dc, font_small.into());
                let wf_r = ui.window_freeze_rect;
                let wf_hover = self.hover_target == HitTarget::WindowFreeze;
                let wf_bg = if self.is_frozen {
                    p.tab_active
                } else if wf_hover {
                    p.tab_hover
                } else {
                    p.surface
                };
                fill_rect(mem_dc, wf_r, wf_bg);
                draw_rect_border(
                    mem_dc,
                    wf_r,
                    if self.is_frozen || wf_hover { p.accent } else { p.border },
                );
                let wf_label = if ui.sidebar_rect.is_some() {
                    "❄"
                } else if self.is_frozen {
                    "❄ 復帰"
                } else {
                    "❄ 凍結"
                };
                let wf_color = if self.is_frozen || wf_hover {
                    p.accent
                } else {
                    p.text_muted
                };
                draw_text(mem_dc, wf_label, wf_r, wf_color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(mem_dc, font_ui.into());
            }

            // Nav buttons
            let (can_back, can_fwd, is_loading, blocked, active_url, zoom_factor) = self
                .tabs
                .active_tab()
                .map(|t| {
                    (
                        t.can_go_back,
                        t.can_go_forward,
                        t.is_loading,
                        t.blocked_count,
                        t.url.as_str(),
                        t.zoom_factor,
                    )
                })
                .unwrap_or((false, false, false, 0, "", 1.0));

            draw_nav_button(mem_dc, ui.back_rect, "←", can_back, self.hover_target == HitTarget::Back, &p);
            draw_nav_button(mem_dc, ui.forward_rect, "→", can_fwd, self.hover_target == HitTarget::Forward, &p);
            draw_nav_button(
                mem_dc,
                ui.reload_rect,
                if is_loading { "✕" } else { "↻" },
                true,
                self.hover_target == HitTarget::Reload,
                &p,
            );

            // Address bar box
            fill_rect(mem_dc, ui.address_box_rect, p.address_bg);
            draw_rect_border(mem_dc, ui.address_box_rect, p.border);

            // Bookmark star button
            let is_bookmarked = get_storage()
                .map(|st| st.is_bookmarked(active_url))
                .unwrap_or(false);
            let bm_bg = if self.hover_target == HitTarget::Bookmark {
                p.tab_hover
            } else {
                p.surface
            };
            fill_rect(mem_dc, ui.bookmark_rect, bm_bg);
            draw_rect_border(mem_dc, ui.bookmark_rect, p.border);
            let bm_icon = if is_bookmarked { "★" } else { "☆" };
            let bm_color = if is_bookmarked { p.lite_on } else { p.text_muted };
            draw_text(
                mem_dc,
                bm_icon,
                ui.bookmark_rect,
                bm_color,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // Zoom badge (shown when zoom != 100%)
            if let Some(zr) = ui.zoom_rect {
                SelectObject(mem_dc, font_small.into());
                let pct = (zoom_factor * 100.0).round() as i32;
                let zoom_label = format!("{pct}%");
                draw_button(mem_dc, zr, &zoom_label, self.hover_target == HitTarget::ZoomReset, &p);
            }

            // Shield badge
            let (shield_active, lite_active) = APP_CTX.with(|cell| {
                cell.try_borrow()
                    .ok()
                    .and_then(|b| {
                        b.as_ref().and_then(|a| {
                            a.try_borrow().ok().map(|app| {
                                (
                                    app.adblock.is_shield_active_for(active_url),
                                    app.adblock.is_lite_mode(),
                                )
                            })
                        })
                    })
                    .unwrap_or((true, false))
            });
            SelectObject(mem_dc, font_small.into());
            let shield_bg = if self.hover_target == HitTarget::Shield {
                p.tab_hover
            } else {
                p.surface
            };
            fill_rect(mem_dc, ui.shield_rect, shield_bg);
            draw_rect_border(mem_dc, ui.shield_rect, p.border);
            let shield_text = if shield_active {
                format!("🛡 {blocked}")
            } else {
                "🛡 OFF".to_string()
            };
            let shield_color = if shield_active { p.shield_on } else { p.shield_off };
            draw_text(mem_dc, &shield_text, ui.shield_rect, shield_color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            // Kebab menu button (⋮)
            SelectObject(mem_dc, font_ui.into());
            draw_button(mem_dc, ui.menu_rect, "⋮", self.hover_target == HitTarget::Menu, &p);
            if lite_active {
                draw_dot(mem_dc, ui.menu_rect.right - 5, ui.menu_rect.top + 5, 2, p.lite_on);
            }

            // Progress bar
            if is_loading {
                fill_rect(mem_dc, ui.progress_rect, if self.is_private { p.private_accent } else { p.accent });
            } else {
                fill_rect(mem_dc, ui.progress_rect, if self.is_private { p.private_accent } else { p.border });
            }

            // Bookmarks bar
            if let Some(bm_bar) = ui.bookmarks_bar_rect {
                fill_rect(mem_dc, bm_bar, p.surface);
                draw_hline(mem_dc, bm_bar.left, bm_bar.right, bm_bar.bottom - 1, p.border);
                SelectObject(mem_dc, font_small.into());

                if self.bookmark_bar_items.is_empty() {
                    let hint_right = ui
                        .bookmark_bar_manage_rect
                        .map(|r| r.left - 8)
                        .unwrap_or(bm_bar.right - 8);
                    draw_text(
                        mem_dc,
                        "★ ブックマークバー（★ボタンで追加 / 右端「📂 管理」でフォルダ整理）",
                        Rect::new(bm_bar.left + 10, bm_bar.top, hint_right, bm_bar.bottom),
                        p.text_muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                } else {
                    for (idx, r) in ui.bookmark_bar_item_rects.iter().enumerate() {
                        let Some(entry) = self.bookmark_bar_items.get(idx) else {
                            break;
                        };
                        let hovered = self.hover_target == HitTarget::BookmarkBarItem(idx);
                        if hovered {
                            fill_rect(mem_dc, *r, p.tab_hover);
                            draw_rect_border(mem_dc, *r, p.border);
                        }
                        let (label, color) = match entry {
                            BookmarkBarEntry::Folder { name, .. } => {
                                (format!("📁 {name}"), p.accent)
                            }
                            BookmarkBarEntry::Bookmark { title, .. } => {
                                (format!("★ {title}"), p.text)
                            }
                        };
                        draw_text(
                            mem_dc,
                            &label,
                            Rect::new(r.left + 6, r.top, r.right - 6, r.bottom),
                            color,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                    }
                }

                if let Some(mgr_r) = ui.bookmark_bar_manage_rect {
                    let hovered = self.hover_target == HitTarget::BookmarkBarManage;
                    fill_rect(mem_dc, mgr_r, if hovered { p.tab_hover } else { p.tab_active });
                    draw_rect_border(mem_dc, mgr_r, p.border);
                    draw_text(
                        mem_dc,
                        "📂 管理",
                        mgr_r,
                        p.text,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                }
                SelectObject(mem_dc, font_ui.into());
            }

            // Find in page bar
            if let (Some(bar_r), Some(box_r), Some(count_r), Some(prev_r), Some(next_r), Some(close_r)) = (
                ui.find_bar_rect,
                ui.find_box_rect,
                ui.find_count_rect,
                ui.find_prev_rect,
                ui.find_next_rect,
                ui.find_close_rect,
            ) {
                fill_rect(mem_dc, bar_r, p.surface);
                draw_hline(mem_dc, bar_r.left, bar_r.right, bar_r.bottom - 1, p.border);
                fill_rect(mem_dc, box_r, p.address_bg);
                draw_rect_border(mem_dc, box_r, p.accent);

                if !self.find_query.is_empty() {
                    SelectObject(mem_dc, font_small.into());
                    let (count_text, count_color) = if self.find_match_total == 0 {
                        ("0 / 0".to_string(), p.find_nomatch)
                    } else {
                        (
                            format!("{} / {}", self.find_match_current, self.find_match_total),
                            p.text,
                        )
                    };
                    draw_text(
                        mem_dc,
                        &count_text,
                        count_r,
                        count_color,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                    SelectObject(mem_dc, font_ui.into());
                }

                draw_button(mem_dc, prev_r, "↑", self.hover_target == HitTarget::FindPrev, &p);
                draw_button(mem_dc, next_r, "↓", self.hover_target == HitTarget::FindNext, &p);
                draw_button(mem_dc, close_r, "×", self.hover_target == HitTarget::FindClose, &p);
            }

            // Bottom parallel download bar
            if let (Some(bar_r), Some(act_r), Some(close_r)) = (
                ui.download_bar_rect,
                ui.download_action_rect,
                ui.download_close_rect,
            ) {
                fill_rect(mem_dc, bar_r, p.surface);
                draw_hline(mem_dc, bar_r.left, bar_r.right, bar_r.top, p.border);

                if let Some(entry) = get_downloader().and_then(|d| d.latest()) {
                    // Progress fill along bottom 3px of download bar
                    if let Some(tot) = entry.total {
                        if tot > 0 {
                            let ratio = (entry.received as f64 / tot as f64).clamp(0.0, 1.0);
                            let fill_w = (bar_r.width() as f64 * ratio) as i32;
                            let bar_color = match entry.status {
                                DownloadStatus::Completed => p.shield_on,
                                DownloadStatus::Failed(_) => p.find_nomatch,
                                _ => p.accent,
                            };
                            fill_rect(
                                mem_dc,
                                Rect::new(bar_r.left, bar_r.bottom - 3, bar_r.left + fill_w, bar_r.bottom),
                                bar_color,
                            );
                        }
                    }

                    SelectObject(mem_dc, font_small.into());
                    let badge_r = Rect::new(bar_r.left + 8, bar_r.top + 6, bar_r.left + 56, bar_r.bottom - 6);
                    let badge_txt = if entry.chunks > 1 {
                        format!("{}x 並列", entry.chunks)
                    } else {
                        "1x DL".to_string()
                    };
                    let badge_col = if entry.chunks > 1 { p.shield_on } else { p.text_muted };
                    draw_rect_border(mem_dc, badge_r, badge_col);
                    draw_text(
                        mem_dc,
                        &badge_txt,
                        badge_r,
                        badge_col,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );

                    SelectObject(mem_dc, font_ui.into());
                    let status_text = match &entry.status {
                        DownloadStatus::Running => {
                            let rec = format_bytes(entry.received);
                            let tot = entry
                                .total
                                .map(format_bytes)
                                .unwrap_or_else(|| "?".to_string());
                            let spd = format_bytes(entry.speed_bps);
                            format!("{} — {rec} / {tot} ({spd}/s)", entry.filename)
                        }
                        DownloadStatus::Completed => {
                            format!("{} — 完了 ({})", entry.filename, format_bytes(entry.received))
                        }
                        DownloadStatus::Canceled => format!("{} — キャンセル", entry.filename),
                        DownloadStatus::Failed(err) => {
                            format!("{} — 失敗: {err}", entry.filename)
                        }
                    };
                    let info_r = Rect::new(badge_r.right + 10, bar_r.top, act_r.left - 8, bar_r.bottom);
                    draw_text(
                        mem_dc,
                        &status_text,
                        info_r,
                        p.text,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );

                    SelectObject(mem_dc, font_small.into());
                    match entry.status {
                        DownloadStatus::Running => {
                            draw_button(mem_dc, act_r, "中止", self.hover_target == HitTarget::DownloadAction, &p);
                        }
                        DownloadStatus::Completed => {
                            draw_button(mem_dc, act_r, "フォルダを開く", self.hover_target == HitTarget::DownloadAction, &p);
                        }
                        _ => {}
                    }
                }
                SelectObject(mem_dc, font_ui.into());
                draw_button(mem_dc, close_r, "×", self.hover_target == HitTarget::DownloadClose, &p);
            }

            // Frozen tab / window overlay inside webview area
            let active_lifecycle = self.tabs.active_tab().map(|t| t.lifecycle);
            let show_frozen_overlay = self.is_frozen
                || matches!(
                    active_lifecycle,
                    Some(TabLifecycle::Suspended | TabLifecycle::Discarded)
                );
            if show_frozen_overlay && ui.webview_rect.width() > 80 {
                fill_rect(mem_dc, ui.webview_rect, p.bg);
                let cx = (ui.webview_rect.left + ui.webview_rect.right) / 2;
                let cy = (ui.webview_rect.top + ui.webview_rect.bottom) / 2;
                let card = Rect::new(cx - 220, cy - 52, cx + 220, cy + 52);
                fill_rect(mem_dc, card, p.surface);
                draw_rect_border(mem_dc, card, p.accent);
                let (title_txt, sub_txt) = if self.is_frozen {
                    (
                        "❄ ウィンドウは凍結中です",
                        "クリック または 右上の「❄ 復帰」で再開できます（Shift+❄で完全解放）",
                    )
                } else if active_lifecycle == Some(TabLifecycle::Discarded) {
                    (
                        "🧊 このタブは完全凍結中です（メモリ解放済み）",
                        "クリックするとページを再読み込みして復帰します",
                    )
                } else {
                    (
                        "❄ このタブは軽凍結中です（高速復帰可能）",
                        "クリックで即座に復帰 / もう一度 ❄ でメモリ完全解放",
                    )
                };
                SelectObject(mem_dc, font_ui.into());
                draw_text(
                    mem_dc,
                    title_txt,
                    Rect::new(card.left + 12, card.top + 14, card.right - 12, card.top + 48),
                    p.accent,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
                SelectObject(mem_dc, font_small.into());
                draw_text(
                    mem_dc,
                    sub_txt,
                    Rect::new(card.left + 12, card.top + 50, card.right - 12, card.bottom - 14),
                    p.text_muted,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }

            let _ = BitBlt(hdc_screen, 0, 0, width, height, Some(mem_dc), 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_font);
            SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem_dc);
        }
    }
}

unsafe fn fill_rect(hdc: HDC, r: Rect, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let wr = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        FillRect(hdc, &wr, brush);
        let _ = DeleteObject(brush.into());
    }
}

unsafe fn draw_rect_border(hdc: HDC, r: Rect, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let wr = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        FrameRect(hdc, &wr, brush);
        let _ = DeleteObject(brush.into());
    }
}

unsafe fn draw_hline(hdc: HDC, x1: i32, x2: i32, y: i32, color: COLORREF) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, x1, y, None);
        let _ = LineTo(hdc, x2, y);
        SelectObject(hdc, old);
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn draw_vline(hdc: HDC, x: i32, y1: i32, y2: i32, color: COLORREF) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, x, y1, None);
        let _ = LineTo(hdc, x, y2);
        SelectObject(hdc, old);
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn draw_dot(hdc: HDC, cx: i32, cy: i32, r: i32, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, color);
        let ob = SelectObject(hdc, brush.into());
        let op = SelectObject(hdc, pen.into());
        let _ = Ellipse(hdc, cx - r, cy - r, cx + r + 1, cy + r + 1);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    r: Rect,
    color: COLORREF,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    let mut wr = RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    };
    unsafe {
        SetTextColor(hdc, color);
        DrawTextW(hdc, &mut wide, &mut wr, flags | DT_NOPREFIX);
    }
}

unsafe fn draw_button(hdc: HDC, r: Rect, text: &str, hovered: bool, p: &Palette) {
    unsafe {
        let bg = if hovered { p.tab_hover } else { p.surface };
        fill_rect(hdc, r, bg);
        draw_rect_border(hdc, r, p.border);
        draw_text(hdc, text, r, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

unsafe fn draw_nav_button(
    hdc: HDC,
    r: Rect,
    text: &str,
    enabled: bool,
    hovered: bool,
    p: &Palette,
) {
    unsafe {
        let bg = if hovered && enabled {
            p.tab_hover
        } else {
            p.surface
        };
        fill_rect(hdc, r, bg);
        let color = if enabled { p.text } else { p.text_muted };
        draw_text(hdc, text, r, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

fn find_window(hwnd: HWND) -> Option<Rc<RefCell<BrowserWindow>>> {
    APP_CTX.with(|cell| {
        let b = cell.try_borrow().ok()?;
        let app = b.as_ref()?.try_borrow().ok()?;
        app.windows.get(&(hwnd.0 as isize)).cloned()
    })
}

fn get_storage() -> Option<Storage> {
    APP_CTX.with(|cell| {
        let b = cell.try_borrow().ok()?;
        let app = b.as_ref()?.try_borrow().ok()?;
        Some(app.storage.clone())
    })
}

fn get_downloader() -> Option<DownloadManager> {
    APP_CTX.with(|cell| {
        let b = cell.try_borrow().ok()?;
        let app = b.as_ref()?.try_borrow().ok()?;
        Some(app.downloader.clone())
    })
}

fn get_companion() -> Option<CompanionServer> {
    APP_CTX.with(|cell| {
        let b = cell.try_borrow().ok()?;
        let app = b.as_ref()?.try_borrow().ok()?;
        Some(app.companion.clone())
    })
}

fn sync_companion_snapshot() {
    let Some(comp) = get_companion() else {
        return;
    };
    if !comp.is_running() {
        return;
    }
    let snap_opt = APP_CTX.with(|cell| {
        let b = cell.try_borrow().ok()?;
        let app = b.as_ref()?.try_borrow().ok()?;
        let mut tabs = Vec::new();
        let mut active_url = String::new();
        let mut active_title = String::new();
        for (win_idx, hwnd_key) in app.window_order.iter().enumerate() {
            let Some(win_rc) = app.windows.get(hwnd_key) else {
                continue;
            };
            let Ok(w) = win_rc.try_borrow() else {
                continue;
            };
            let is_fg_win = app.last_active_hwnd == Some(*hwnd_key);
            for (tab_idx, t) in w.tabs.tabs.iter().enumerate() {
                let is_active_tab = tab_idx == w.tabs.active_index;
                if is_fg_win && is_active_tab {
                    active_url = t.url.clone();
                    active_title = t.title.clone();
                }
                tabs.push(CompanionTab {
                    win_idx,
                    tab_idx,
                    title: t.title.clone(),
                    url: t.url.clone(),
                    active: is_fg_win && is_active_tab,
                    is_private: w.is_private,
                });
            }
        }
        Some(CompanionSnapshot {
            tabs,
            active_url,
            active_title,
            lite_mode: app.adblock.is_lite_mode(),
        })
    });
    if let Some(snap) = snap_opt {
        comp.update_snapshot(snap);
    }
}

fn handle_companion_commands() {
    let Some(comp) = get_companion() else {
        return;
    };
    let cmds = comp.drain_commands();
    if cmds.is_empty() {
        return;
    }
    for cmd in cmds {
        match cmd {
            CompanionCommand::SwitchTab { win_idx, tab_idx } => {
                let target_win = APP_CTX.with(|cell| {
                    let b = cell.try_borrow().ok()?;
                    let app = b.as_ref()?.try_borrow().ok()?;
                    let key = app.window_order.get(win_idx).copied()?;
                    app.windows.get(&key).cloned()
                });
                if let Some(win_rc) = target_win {
                    let hwnd = win_rc.borrow().hwnd;
                    unsafe {
                        let _ = SetForegroundWindow(hwnd);
                    }
                    BrowserWindow::switch_to_tab(&win_rc, tab_idx);
                }
            }
            CompanionCommand::CloseTab { win_idx, tab_idx } => {
                let target_win = APP_CTX.with(|cell| {
                    let b = cell.try_borrow().ok()?;
                    let app = b.as_ref()?.try_borrow().ok()?;
                    let key = app.window_order.get(win_idx).copied()?;
                    app.windows.get(&key).cloned()
                });
                if let Some(win_rc) = target_win {
                    BrowserWindow::close_tab_at(&win_rc, tab_idx);
                }
            }
            CompanionCommand::SetClipboard { text } => {
                set_clipboard_text(&text);
            }
            other => {
                let active_win = APP_CTX.with(|cell| {
                    let b = cell.try_borrow().ok()?;
                    let app = b.as_ref()?.try_borrow().ok()?;
                    let key = app
                        .last_active_hwnd
                        .or_else(|| app.window_order.first().copied())?;
                    app.windows.get(&key).cloned()
                });
                if let Some(win_rc) = active_win {
                    match other {
                        CompanionCommand::NewTab => {
                            BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::NewTab);
                        }
                        CompanionCommand::ReopenTab => {
                            BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::ReopenClosedTab);
                        }
                        CompanionCommand::Back => {
                            BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Back);
                        }
                        CompanionCommand::Forward => {
                            BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Forward);
                        }
                        CompanionCommand::Reload => {
                            BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Reload);
                        }
                        CompanionCommand::ToggleLayout => BrowserWindow::toggle_layout(&win_rc),
                        CompanionCommand::ToggleLite => BrowserWindow::toggle_lite_mode(&win_rc),
                        CompanionCommand::OpenUrl { url } => {
                            let search_tpl_home = APP_CTX.with(|cell| {
                                cell.borrow()
                                    .as_ref()
                                    .map(|a| {
                                        let cfg = &a.borrow().config;
                                        (cfg.search_engine_url.clone(), cfg.homepage.clone())
                                    })
                                    .unwrap_or_else(|| {
                                        (
                                            "https://www.google.com/search?q={}".to_string(),
                                            "https://www.google.com".to_string(),
                                        )
                                    })
                            });
                            let target = resolve_input(&url, &search_tpl_home.0, &search_tpl_home.1);
                            BrowserWindow::open_tab(&win_rc, target, true);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    sync_companion_snapshot();
}

fn record_visit_in_storage(url: &str, title: &str) {
    if let Some(st) = get_storage() {
        st.record_visit(url, title);
    }
}

fn update_title_in_storage(url: &str, title: &str) {
    if let Some(st) = get_storage() {
        st.update_title(url, title);
    }
}

fn get_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn read_edit_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buf = vec![0u16; (len + 1).max(1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..copied])
}

unsafe extern "system" fn find_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            if vk == VK_RETURN.0 as u32 {
                let text = read_edit_text(hwnd);
                let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        BrowserWindow::find_in_active_tab(
                            &win_rc,
                            &text,
                            if shift { -1 } else { 1 },
                        );
                    }
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 as u32 {
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        BrowserWindow::close_find_bar(&win_rc);
                    }
                }
                return LRESULT(0);
            }
            if vk == b'A' as u32 {
                let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
                if ctrl {
                    unsafe {
                        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1isize)));
                    }
                    return LRESULT(0);
                }
            }
            if let Some(action) = match_shortcut(vk) {
                if action == ShortcutAction::FindInPage {
                    unsafe {
                        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1isize)));
                    }
                    return LRESULT(0);
                }
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        BrowserWindow::handle_shortcut(&win_rc, action);
                        return LRESULT(0);
                    }
                }
            }
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            if ch == 13 || ch == 10 || ch == 27 || ch == 1 {
                return LRESULT(0);
            }
        }
        _ => {}
    }

    let orig = ORIG_EDIT_PROC.with(|c| *c.borrow());
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            if vk == VK_DOWN.0 as u32 || vk == VK_UP.0 as u32 {
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        let ac_opt = win_rc.borrow().autocomplete.clone();
                        if let Some(ac) = ac_opt {
                            if ac.is_visible() {
                                ac.move_selection(if vk == VK_DOWN.0 as u32 { 1 } else { -1 });
                                return LRESULT(0);
                            }
                        }
                    }
                }
            }
            if vk == VK_RETURN.0 as u32 {
                let text = read_edit_text(hwnd);
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        let ac_opt = win_rc.borrow().autocomplete.clone();
                        let picked = ac_opt.as_ref().and_then(|ac| {
                            let sel = ac.selected_url();
                            ac.hide();
                            sel
                        });
                        let target = picked.unwrap_or(text);
                        BrowserWindow::navigate_from_address_bar(&win_rc, &target);
                    }
                }
                return LRESULT(0);
            }
            if vk == VK_ESCAPE.0 as u32 {
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        let ac_opt = win_rc.borrow().autocomplete.clone();
                        if let Some(ac) = ac_opt {
                            if ac.is_visible() {
                                ac.hide();
                                return LRESULT(0);
                            }
                        }
                        let mut w = win_rc.borrow_mut();
                        w.sync_address_bar();
                        if let Some(t) = w.tabs.active_tab() {
                            if let Some(wv) = w.webviews.get(&t.id) {
                                wv.focus();
                            }
                        }
                    }
                }
                return LRESULT(0);
            }
            if vk == b'A' as u32 {
                let ctrl = unsafe {
                    (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(
                        windows::Win32::UI::Input::KeyboardAndMouse::VK_CONTROL.0 as i32,
                    ) as u16
                        & 0x8000)
                        != 0
                };
                if ctrl {
                    unsafe {
                        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1isize)));
                    }
                    return LRESULT(0);
                }
            }
            if let Some(action) = match_shortcut(vk) {
                let parent = EDIT_TO_PARENT.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(p_hwnd) = parent {
                    if let Some(win_rc) = find_window(p_hwnd) {
                        BrowserWindow::handle_shortcut(&win_rc, action);
                        return LRESULT(0);
                    }
                }
            }
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            if ch == 13 || ch == 10 || ch == 27 || ch == 1 {
                return LRESULT(0);
            }
        }
        _ => {}
    }

    let orig = ORIG_EDIT_PROC.with(|c| *c.borrow());
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => {
            if ((wparam.0 & 0xFFFF) as u32) != WA_INACTIVE {
                APP_CTX.with(|cell| {
                    if let Ok(b) = cell.try_borrow() {
                        if let Some(app_rc) = b.as_ref() {
                            if let Ok(mut app) = app_rc.try_borrow_mut() {
                                app.last_active_hwnd = Some(hwnd.0 as isize);
                            }
                        }
                    }
                });
                sync_companion_snapshot();
            }
        }
        WM_MOVE => {
            if let Some(win_rc) = find_window(hwnd) {
                if let Ok(w) = win_rc.try_borrow() {
                    if let Some(ref ac) = w.autocomplete {
                        ac.hide();
                    }
                    if let Some(ref pal) = w.palette {
                        pal.hide();
                    }
                    if let Some(ref menu) = w.kebab_menu {
                        menu.hide();
                    }
                    if let Some(ref bm) = w.bookmarks_popup {
                        bm.hide();
                    }
                    if let Some(ref us) = w.userscripts_popup {
                        us.hide();
                    }
                    if let Some(ref ex) = w.extensions_popup {
                        ex.hide();
                    }
                }
            }
        }
        WM_SIZE => {
            if let Some(win_rc) = find_window(hwnd) {
                if let Ok(mut w) = win_rc.try_borrow_mut() {
                    if let Some(ref ac) = w.autocomplete {
                        ac.hide();
                    }
                    if let Some(ref menu) = w.kebab_menu {
                        menu.hide();
                    }
                    if let Some(ref bm) = w.bookmarks_popup {
                        bm.hide();
                    }
                    if let Some(ref us) = w.userscripts_popup {
                        us.hide();
                    }
                    if let Some(ref ex) = w.extensions_popup {
                        ex.hide();
                    }
                    w.relayout();
                    w.repaint();
                }
            }
            return LRESULT(0);
        }
        WM_COMMAND => {
            let notify_code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            let ctrl_hwnd = HWND(lparam.0 as _);
            if notify_code == EN_CHANGE_CODE {
                if let Some(win_rc) = find_window(hwnd) {
                    let action_target = win_rc
                        .try_borrow()
                        .ok()
                        .map(|w| {
                            if w.find_open && w.find_edit_hwnd == ctrl_hwnd {
                                1
                            } else if !w.suppress_edit_sync && w.edit_hwnd == ctrl_hwnd {
                                2
                            } else {
                                0
                            }
                        })
                        .unwrap_or(0);
                    if action_target == 1 {
                        let text = read_edit_text(ctrl_hwnd);
                        BrowserWindow::find_in_active_tab(&win_rc, &text, 0);
                    } else if action_target == 2 {
                        let text = read_edit_text(ctrl_hwnd);
                        let (ac_opt, anchor, theme) = {
                            let w = win_rc.borrow();
                            (
                                w.autocomplete.clone(),
                                w.cached_layout.address_box_rect,
                                w.theme,
                            )
                        };
                        if let Some(ac) = ac_opt {
                            if let Some(st) = get_storage() {
                                let suggestions = st.autocomplete(&text, 6);
                                ac.show(anchor, suggestions, theme);
                            }
                        }
                    }
                }
            } else if notify_code == EN_KILLFOCUS_CODE {
                if let Some(win_rc) = find_window(hwnd) {
                    if let Ok(w) = win_rc.try_borrow() {
                        if w.edit_hwnd == ctrl_hwnd {
                            if let Some(ref ac) = w.autocomplete {
                                ac.hide();
                            }
                        }
                    }
                }
            }
        }
        WM_CTLCOLOREDIT => {
            if let Some(win_rc) = find_window(hwnd) {
                if let Ok(w) = win_rc.try_borrow() {
                    let p = Palette::for_mode(w.theme);
                    let hdc = HDC(wparam.0 as _);
                    unsafe {
                        SetTextColor(hdc, p.text);
                        SetBkColor(hdc, p.address_bg);
                    }
                    return LRESULT(w.edit_brush.0 as isize);
                }
            }
        }
        WM_PAINT => {
            if let Some(win_rc) = find_window(hwnd) {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let width = (rc.right - rc.left).max(1);
                let height = (rc.bottom - rc.top).max(1);
                let (font_ui, font_small) = APP_CTX.with(|cell| {
                    let Ok(b) = cell.try_borrow() else {
                        return (HFONT::default(), HFONT::default());
                    };
                    if let Some(a) = b.as_ref() {
                        if let Ok(app) = a.try_borrow() {
                            return (app.font_ui, app.font_small);
                        }
                    }
                    (HFONT::default(), HFONT::default())
                });
                if let Ok(w) = win_rc.try_borrow() {
                    w.paint(hdc, width, height, font_ui, font_small);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            if let Some(win_rc) = find_window(hwnd) {
                let (x, y) = get_xy(lparam);
                if let Ok(mut w) = win_rc.try_borrow_mut() {
                    if !w.tracking_mouse {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        unsafe {
                            let _ = TrackMouseEvent(&mut tme);
                        }
                        w.tracking_mouse = true;
                    }
                    let target = hit_test(&w.cached_layout, x, y);
                    if target != w.hover_target {
                        w.hover_target = target;
                        w.repaint();
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if let Some(win_rc) = find_window(hwnd) {
                if let Ok(mut w) = win_rc.try_borrow_mut() {
                    w.tracking_mouse = false;
                    if w.hover_target != HitTarget::None {
                        w.hover_target = HitTarget::None;
                        w.repaint();
                    }
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if let Some(win_rc) = find_window(hwnd) {
                let (x, y) = get_xy(lparam);
                let target = hit_test(&win_rc.borrow().cached_layout, x, y);
                match target {
                    HitTarget::Tab(idx) => BrowserWindow::switch_to_tab(&win_rc, idx),
                    HitTarget::TabFreeze(idx) => {
                        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
                        BrowserWindow::freeze_tab_at(&win_rc, idx, shift);
                    }
                    HitTarget::TabClose(idx) => BrowserWindow::close_tab_at(&win_rc, idx),
                    HitTarget::WindowFreeze => {
                        let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
                        BrowserWindow::toggle_window_freeze(&win_rc, shift);
                    }
                    HitTarget::NewTab => {
                        BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::NewTab)
                    }
                    HitTarget::Back => {
                        BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Back)
                    }
                    HitTarget::Forward => {
                        BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Forward)
                    }
                    HitTarget::Reload => {
                        BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Reload)
                    }
                    HitTarget::Bookmark => {
                        BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::ToggleBookmark)
                    }
                    HitTarget::ZoomReset => {
                        BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::ZoomReset)
                    }
                    HitTarget::Shield => {
                        let active_url = win_rc
                            .borrow()
                            .tabs
                            .active_tab()
                            .map(|t| t.url.clone())
                            .unwrap_or_default();
                        if let Some(domain) = extract_domain(&active_url) {
                            APP_CTX.with(|cell| {
                                if let Some(app_rc) = cell.borrow().as_ref() {
                                    let app = app_rc.borrow();
                                    app.adblock.toggle_domain(&domain);
                                }
                            });
                            BrowserWindow::handle_shortcut(&win_rc, ShortcutAction::Reload);
                            win_rc.borrow().repaint();
                        }
                    }
                    HitTarget::Menu => BrowserWindow::toggle_kebab_menu(&win_rc),
                    HitTarget::FindPrev => {
                        let f_hwnd = win_rc.borrow().find_edit_hwnd;
                        let text = read_edit_text(f_hwnd);
                        BrowserWindow::find_in_active_tab(&win_rc, &text, -1);
                    }
                    HitTarget::FindNext => {
                        let f_hwnd = win_rc.borrow().find_edit_hwnd;
                        let text = read_edit_text(f_hwnd);
                        BrowserWindow::find_in_active_tab(&win_rc, &text, 1);
                    }
                    HitTarget::FindClose => BrowserWindow::close_find_bar(&win_rc),
                    HitTarget::DownloadAction => {
                        if let Some(dl) = get_downloader() {
                            if let Some(entry) = dl.latest() {
                                match entry.status {
                                    DownloadStatus::Running => dl.cancel(entry.id),
                                    DownloadStatus::Completed => {
                                        DownloadManager::open_in_explorer(&entry.path);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    HitTarget::DownloadClose => {
                        let mut w = win_rc.borrow_mut();
                        w.download_bar_open = false;
                        w.relayout();
                        w.repaint();
                    }
                    HitTarget::BookmarkBarItem(idx) => {
                        let ctrl = unsafe {
                            (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
                        };
                        let (entry_opt, rect_opt) = {
                            let w = win_rc.borrow();
                            (
                                w.bookmark_bar_items.get(idx).cloned(),
                                w.cached_layout.bookmark_bar_item_rects.get(idx).copied(),
                            )
                        };
                        if let Some(entry) = entry_opt {
                            match entry {
                                BookmarkBarEntry::Folder { path, .. } => {
                                    let anchor = rect_opt.map(|r| {
                                        Rect::new(r.left, r.top, r.left + 480, r.bottom)
                                    });
                                    BrowserWindow::open_bookmarks_popup(
                                        &win_rc,
                                        Some(path),
                                        anchor,
                                    );
                                }
                                BookmarkBarEntry::Bookmark { url, .. } => {
                                    if ctrl {
                                        {
                                            let mut w = win_rc.borrow_mut();
                                            w.tabs.new_tab(url, true);
                                            w.relayout();
                                            w.sync_address_bar();
                                            w.repaint();
                                        }
                                        BrowserWindow::ensure_active_webview(&win_rc);
                                        sync_companion_snapshot();
                                    } else {
                                        BrowserWindow::navigate_from_address_bar(&win_rc, &url);
                                    }
                                }
                            }
                        }
                    }
                    HitTarget::BookmarkBarManage => {
                        let anchor = win_rc.borrow().cached_layout.bookmark_bar_manage_rect;
                        BrowserWindow::open_bookmarks_popup(&win_rc, Some(String::new()), anchor);
                    }
                    HitTarget::None => {
                        let (in_wv, wake_needed, active_idx) = {
                            let w = win_rc.borrow();
                            let in_wv = w.cached_layout.webview_rect.contains(x, y);
                            let frozen = w.is_frozen
                                || w.tabs
                                    .active_tab()
                                    .map(|t| matches!(t.lifecycle, TabLifecycle::Suspended | TabLifecycle::Discarded))
                                    .unwrap_or(false);
                            (in_wv, frozen, w.tabs.active_index)
                        };
                        if in_wv && wake_needed {
                            BrowserWindow::switch_to_tab(&win_rc, active_idx);
                        }
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MBUTTONDOWN => {
            if let Some(win_rc) = find_window(hwnd) {
                let (x, y) = get_xy(lparam);
                let target = hit_test(&win_rc.borrow().cached_layout, x, y);
                match target {
                    HitTarget::Tab(idx) => BrowserWindow::close_tab_at(&win_rc, idx),
                    HitTarget::BookmarkBarItem(idx) => {
                        let url_opt = win_rc
                            .borrow()
                            .bookmark_bar_items
                            .get(idx)
                            .and_then(|e| match e {
                                BookmarkBarEntry::Bookmark { url, .. } => Some(url.clone()),
                                BookmarkBarEntry::Folder { .. } => None,
                            });
                        if let Some(url) = url_opt {
                            {
                                let mut w = win_rc.borrow_mut();
                                w.tabs.new_tab(url, true);
                                w.relayout();
                                w.sync_address_bar();
                                w.repaint();
                            }
                            BrowserWindow::ensure_active_webview(&win_rc);
                            sync_companion_snapshot();
                        }
                    }
                    _ => {}
                }
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            if let Some(win_rc) = find_window(hwnd) {
                let (x, y) = get_xy(lparam);
                let target = hit_test(&win_rc.borrow().cached_layout, x, y);
                match target {
                    HitTarget::Tab(idx) => {
                        let mut w = win_rc.borrow_mut();
                        w.tabs.toggle_pin(idx);
                        w.relayout();
                        w.repaint();
                    }
                    HitTarget::Bookmark => {
                        BrowserWindow::open_bookmarks_popup(&win_rc, None, None);
                    }
                    HitTarget::BookmarkBarItem(_) | HitTarget::BookmarkBarManage => {
                        let anchor = win_rc.borrow().cached_layout.bookmark_bar_manage_rect;
                        BrowserWindow::open_bookmarks_popup(&win_rc, Some(String::new()), anchor);
                    }
                    _ => {}
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if let Some(win_rc) = find_window(hwnd) {
                let delta = ((wparam.0 >> 16) as i16) as i32;
                let mut w = win_rc.borrow_mut();
                if w.tab_layout == TabLayout::Vertical {
                    w.scroll_offset = (w.scroll_offset - (delta / 120) * 34).max(0);
                    w.relayout();
                    w.repaint();
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if let Some(action) = match_shortcut(wparam.0 as u32) {
                if let Some(win_rc) = find_window(hwnd) {
                    BrowserWindow::handle_shortcut(&win_rc, action);
                    return LRESULT(0);
                }
            }
        }
        WM_HAYABUSA_SHORTCUT => {
            if let Some(action) = ShortcutAction::from_wparam(wparam.0) {
                if let Some(win_rc) = find_window(hwnd) {
                    BrowserWindow::handle_shortcut(&win_rc, action);
                }
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_AUTOCOMPLETE_PICK => {
            if let Some(win_rc) = find_window(hwnd) {
                let picked = win_rc
                    .borrow()
                    .autocomplete
                    .as_ref()
                    .and_then(|ac| ac.take_picked_url());
                if let Some(url) = picked {
                    BrowserWindow::navigate_from_address_bar(&win_rc, &url);
                }
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_PALETTE_QUERY => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::refresh_command_palette(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_PALETTE_EXEC => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::execute_palette_item(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_MENU_EXEC => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::execute_kebab_action(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_DOWNLOAD_UPDATE => {
            if let Some(win_rc) = find_window(hwnd) {
                if let Ok(w) = win_rc.try_borrow() {
                    w.repaint();
                }
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_COMPANION_CMD => {
            handle_companion_commands();
            return LRESULT(0);
        }
        WM_HAYABUSA_QR_STOP => {
            if let Some(comp) = get_companion() {
                comp.stop();
            }
            if let Some(win_rc) = find_window(hwnd) {
                if let Ok(w) = win_rc.try_borrow() {
                    w.repaint();
                }
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_TRANSLATE_DONE => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::apply_pending_translations(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_BOOKMARK_ACTION => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::handle_bookmark_action(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_USERSCRIPT_ACTION => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::handle_userscript_action(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_GM_XHR_DONE => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::apply_pending_gm_xhr(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_EXTENSION_ACTION => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::handle_extension_action(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_EXT_INSTALL_DONE => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::apply_pending_cws_installs(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_EXT_BRIDGE => {
            if let Some(win_rc) = find_window(hwnd) {
                BrowserWindow::apply_pending_ext_bridge(&win_rc);
            }
            return LRESULT(0);
        }
        WM_HAYABUSA_EXT_HOST_CLOSE => {
            if let Some(win_rc) = find_window(hwnd) {
                let mut w = win_rc.borrow_mut();
                if let Some(pv) = w.ext_popup_webview.take() {
                    pv.close();
                }
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_MEMORY_ID {
                if let Some(win_rc) = find_window(hwnd) {
                    BrowserWindow::run_memory_maintenance(&win_rc);
                }
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_MEMORY_ID);
            }
            if let Some(win_rc) = find_window(hwnd) {
                let mut w = win_rc.borrow_mut();
                let edit_h = w.edit_hwnd;
                let find_h = w.find_edit_hwnd;
                EDIT_TO_PARENT.with(|m| {
                    let mut map = m.borrow_mut();
                    map.remove(&(edit_h.0 as isize));
                    map.remove(&(find_h.0 as isize));
                });
                if let Some(ac) = w.autocomplete.take() {
                    ac.destroy();
                }
                if let Some(pal) = w.palette.take() {
                    pal.destroy();
                }
                if let Some(menu) = w.kebab_menu.take() {
                    menu.destroy();
                }
                if let Some(qr) = w.qr_dialog.take() {
                    qr.destroy();
                }
                if let Some(bm) = w.bookmarks_popup.take() {
                    bm.destroy();
                }
                if let Some(us) = w.userscripts_popup.take() {
                    us.destroy();
                }
                if let Some(ex) = w.extensions_popup.take() {
                    ex.destroy();
                }
                if let Some(pv) = w.ext_popup_webview.take() {
                    pv.close();
                }
                if let Some(host) = w.ext_host_popup.take() {
                    host.destroy();
                }
                for (_, wv) in w.webviews.drain() {
                    wv.close();
                }
                if !w.edit_brush.is_invalid() {
                    unsafe {
                        let _ = DeleteObject(w.edit_brush.into());
                    }
                    w.edit_brush = HBRUSH::default();
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            let should_quit = APP_CTX.with(|cell| {
                let b = cell.borrow();
                if let Some(app_rc) = b.as_ref() {
                    let mut app = app_rc.borrow_mut();
                    app.windows.remove(&(hwnd.0 as isize));
                    app.window_order.retain(|&h| h != hwnd.0 as isize);
                    if app.last_active_hwnd == Some(hwnd.0 as isize) {
                        app.last_active_hwnd = app.window_order.first().copied();
                    }
                    if app.windows.is_empty() {
                        app.companion.stop();
                        app.config.adblock_whitelist = app.adblock.export_whitelist();
                        app.config.save();
                        return true;
                    }
                }
                false
            });
            if should_quit {
                unsafe {
                    PostQuitMessage(0);
                }
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn get_userscripts() -> Option<UserscriptManager> {
    APP_CTX.with(|cell| {
        cell.try_borrow().ok().and_then(|b| {
            b.as_ref()
                .and_then(|a| a.try_borrow().ok().map(|app| app.userscripts.clone()))
        })
    })
}

fn get_extensions() -> Option<ExtensionManager> {
    APP_CTX.with(|cell| {
        cell.try_borrow().ok().and_then(|b| {
            b.as_ref()
                .and_then(|a| a.try_borrow().ok().map(|app| app.extensions.clone()))
        })
    })
}
