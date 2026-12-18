use crate::adblock_engine::AdblockService;
use crate::config::LiteMode;
use crate::tab_manager::TabId;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
    COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
    COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED, COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2_2, ICoreWebView2_3,
    ICoreWebView2_4, ICoreWebView2_8, ICoreWebView2_13, ICoreWebView2_19, ICoreWebView2Controller,
    ICoreWebView2Environment, ICoreWebView2Environment10, ICoreWebView2EnvironmentOptions,
    ICoreWebView2Profile5, ICoreWebView2Profile6, ICoreWebView2Profile7,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, DownloadStartingEventHandler, ExecuteScriptCompletedHandler,
    GetCookiesCompletedHandler, IsDocumentPlayingAudioChangedEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, ProfileAddBrowserExtensionCompletedHandler,
    ProfileGetBrowserExtensionsCompletedHandler, SourceChangedEventHandler,
    TrySuspendCompletedHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler,
    take_pwstr,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_ADD, VK_CONTROL, VK_F5, VK_LEFT, VK_MENU, VK_NUMPAD0, VK_OEM_MINUS,
    VK_OEM_PLUS, VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows_core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};

pub const WM_HAYABUSA_SHORTCUT: u32 = WM_APP + 100;

#[repr(usize)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    NewTab = 1,
    CloseTab = 2,
    ReopenClosedTab = 3,
    FocusAddressBar = 4,
    NewWindow = 5,
    ToggleLayout = 6,
    NextTab = 7,
    PrevTab = 8,
    Reload = 9,
    Back = 10,
    Forward = 11,
    FindInPage = 12,
    ZoomIn = 13,
    ZoomOut = 14,
    ZoomReset = 15,
    ToggleLiteMode = 16,
    CommandPalette = 17,
    ToggleBookmark = 18,
    NewPrivateWindow = 19,
    Translate = 20,
    OpenBookmarks = 21,
    ToggleBookmarksBar = 22,
    OpenUserscripts = 23,
    OpenExtensions = 24,
}

impl ShortcutAction {
    pub fn from_wparam(v: usize) -> Option<Self> {
        match v {
            1 => Some(Self::NewTab),
            2 => Some(Self::CloseTab),
            3 => Some(Self::ReopenClosedTab),
            4 => Some(Self::FocusAddressBar),
            5 => Some(Self::NewWindow),
            6 => Some(Self::ToggleLayout),
            7 => Some(Self::NextTab),
            8 => Some(Self::PrevTab),
            9 => Some(Self::Reload),
            10 => Some(Self::Back),
            11 => Some(Self::Forward),
            12 => Some(Self::FindInPage),
            13 => Some(Self::ZoomIn),
            14 => Some(Self::ZoomOut),
            15 => Some(Self::ZoomReset),
            16 => Some(Self::ToggleLiteMode),
            17 => Some(Self::CommandPalette),
            18 => Some(Self::ToggleBookmark),
            19 => Some(Self::NewPrivateWindow),
            20 => Some(Self::Translate),
            21 => Some(Self::OpenBookmarks),
            22 => Some(Self::ToggleBookmarksBar),
            23 => Some(Self::OpenUserscripts),
            24 => Some(Self::OpenExtensions),
            _ => None,
        }
    }
}

pub fn create_shared_environment(
    user_data_dir: &Path,
    enable_extensions: bool,
    browser_args: &str,
    on_ready: impl FnOnce(windows_core::Result<ICoreWebView2Environment>) + 'static,
) -> windows_core::Result<()> {
    let _ = std::fs::create_dir_all(user_data_dir);
    let data_dir_h = HSTRING::from(user_data_dir.as_os_str());

    let options_impl = CoreWebView2EnvironmentOptions::default();
    unsafe {
        if enable_extensions {
            options_impl.set_are_browser_extensions_enabled(true);
        }
        options_impl.set_additional_browser_arguments(browser_args.to_string());
    }
    let options: ICoreWebView2EnvironmentOptions = options_impl.into();

    let mut callback = Some(on_ready);
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |result, env| {
            if let Some(cb) = callback.take() {
                match result {
                    Ok(()) => {
                        if let Some(e) = env {
                            cb(Ok(e));
                        } else {
                            cb(Err(windows_core::Error::empty()));
                        }
                    }
                    Err(err) => cb(Err(err)),
                }
            }
            Ok(())
        },
    ));

    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &data_dir_h,
            &options,
            &handler,
        )
    }
}

pub struct TabWebViewCallbacks {
    pub on_navigation_starting: Box<dyn Fn(TabId, String)>,
    pub on_navigation_completed: Box<dyn Fn(TabId, bool, bool)>,
    pub on_source_changed: Box<dyn Fn(TabId, String, bool, bool)>,
    pub on_title_changed: Box<dyn Fn(TabId, String)>,
    pub on_new_window: Box<dyn Fn(String)>,
    pub on_blocked_request: Box<dyn Fn(TabId)>,
    pub on_audio_changed: Box<dyn Fn(TabId, bool)>,
    pub on_download_starting: Box<dyn Fn(String, String, String, String)>,
    pub on_web_message: Box<dyn Fn(TabId, String, String)>,
}

pub struct TabWebView {
    pub controller: ICoreWebView2Controller,
    pub core: ICoreWebView2,
    pub core3: Option<ICoreWebView2_3>,
    resource_filter_active: Cell<bool>,
    eco_script_registered: Cell<bool>,
    lite_script_registered: Cell<bool>,
}

const RESOURCE_FILTER_CONTEXTS: &[COREWEBVIEW2_WEB_RESOURCE_CONTEXT] = &[
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER,
];

impl TabWebView {
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        tab_id: TabId,
        env: &ICoreWebView2Environment,
        parent_hwnd: HWND,
        bounds: RECT,
        visible: bool,
        is_private: bool,
        initial_url: String,
        adblock: AdblockService,
        callbacks: Rc<TabWebViewCallbacks>,
        on_created: impl FnOnce(TabId, windows_core::Result<TabWebView>) + 'static,
    ) {
        let env_clone = env.clone();
        let mut on_created = Some(on_created);

        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller_opt| {
                let Some(finish) = on_created.take() else {
                    return Ok(());
                };
                if let Err(err) = result {
                    finish(tab_id, Err(err));
                    return Ok(());
                }
                let Some(controller) = controller_opt else {
                    finish(tab_id, Err(windows_core::Error::empty()));
                    return Ok(());
                };

                match Self::configure_controller(
                    tab_id,
                    &env_clone,
                    controller,
                    parent_hwnd,
                    bounds,
                    visible,
                    &initial_url,
                    adblock.clone(),
                    callbacks.clone(),
                ) {
                    Ok(wv) => finish(tab_id, Ok(wv)),
                    Err(e) => finish(tab_id, Err(e)),
                }
                Ok(())
            },
        ));

        let call_res = unsafe {
            if is_private {
                if let Ok(env10) = env.cast::<ICoreWebView2Environment10>() {
                    if let Ok(opts) = env10.CreateCoreWebView2ControllerOptions() {
                        let _ = opts.SetIsInPrivateModeEnabled(true);
                        env10.CreateCoreWebView2ControllerWithOptions(parent_hwnd, &opts, &handler)
                    } else {
                        env.CreateCoreWebView2Controller(parent_hwnd, &handler)
                    }
                } else {
                    env.CreateCoreWebView2Controller(parent_hwnd, &handler)
                }
            } else {
                env.CreateCoreWebView2Controller(parent_hwnd, &handler)
            }
        };
        if let Err(err) = call_res {
            let _ = err;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn configure_controller(
        tab_id: TabId,
        env: &ICoreWebView2Environment,
        controller: ICoreWebView2Controller,
        parent_hwnd: HWND,
        bounds: RECT,
        visible: bool,
        initial_url: &str,
        adblock: AdblockService,
        callbacks: Rc<TabWebViewCallbacks>,
    ) -> windows_core::Result<Self> {
        unsafe {
            controller.SetBounds(bounds)?;
            controller.SetIsVisible(visible)?;

            let core = controller.CoreWebView2()?;
            let core3 = core.cast::<ICoreWebView2_3>().ok();

            let lite_at_boot = adblock.lite_mode();
            if let Ok(settings) = core.Settings() {
                let _ = settings.SetAreDefaultContextMenusEnabled(true);
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsScriptEnabled(lite_at_boot != LiteMode::UltraNoJs);
            }
            if let Ok(core13) = core.cast::<ICoreWebView2_13>() {
                if let Ok(profile) = core13.Profile() {
                    if let Ok(profile5) = profile.cast::<ICoreWebView2Profile5>() {
                        let _ = profile5.SetPreferredTrackingPreventionLevel(
                            COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
                        );
                    }
                    if let Ok(profile6) = profile.cast::<ICoreWebView2Profile6>() {
                        let _ = profile6.SetIsGeneralAutofillEnabled(false);
                        let _ = profile6.SetIsPasswordAutosaveEnabled(false);
                    }
                }
            }

            let eco_at_boot = adblock.is_eco_media_mode();
            if eco_at_boot {
                let _ = core.AddScriptToExecuteOnDocumentCreated(w!("window.__hbEcoMedia = true;"), None);
                let eco_script = HSTRING::from(crate::adblock_engine::eco_media_script());
                let _ = core.AddScriptToExecuteOnDocumentCreated(&eco_script, None);
            }
            let lite_script_boot = lite_at_boot == LiteMode::EcoSave;
            if lite_script_boot {
                let _ = core.AddScriptToExecuteOnDocumentCreated(w!("window.__hbLiteSave = true;"), None);
                let lite_script = HSTRING::from(crate::adblock_engine::lite_save_script());
                let _ = core.AddScriptToExecuteOnDocumentCreated(&lite_script, None);
            }

            let cached_source_url = Rc::new(RefCell::new(initial_url.to_string()));

            // Targeted WebResourceRequested filters: only attach IPC hook when lite or eco media mode is active
            let filter_needed = adblock.is_lite_mode() || adblock.is_eco_media_mode();
            if filter_needed {
                for &filter_ctx in RESOURCE_FILTER_CONTEXTS {
                    let _ = core.AddWebResourceRequestedFilter(w!("*"), filter_ctx);
                }
            }
            {
                let env_for_block = env.clone();
                let adblock_for_req = adblock.clone();
                let cb_for_req = callbacks.clone();
                let src_cache = cached_source_url.clone();
                let mut token = 0i64;
                let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
                    let _ = args.ResourceContext(&mut ctx);
                    // Fast path: never intercept top-level documents or when lite/eco features are off
                    if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                        || (!adblock_for_req.is_lite_mode() && !adblock_for_req.is_eco_media_mode())
                    {
                        return Ok(());
                    }
                    let Ok(req) = args.Request() else {
                        return Ok(());
                    };
                    let mut uri_raw = PWSTR::null();
                    if req.Uri(&mut uri_raw).is_err() {
                        return Ok(());
                    }
                    let req_url = take_pwstr(uri_raw);
                    let source_url = src_cache.borrow().clone();
                    let rtype = resource_context_to_str(ctx);

                    if adblock_for_req.should_block_for_lite_mode(&req_url, &source_url, rtype) {
                        if let Ok(resp) = env_for_block.CreateWebResourceResponse(
                            None,
                            403,
                            w!("Blocked"),
                            w!(""),
                        ) {
                            let _ = args.SetResponse(&resp);
                            (cb_for_req.on_blocked_request)(tab_id);
                        }
                    } else if adblock_for_req.is_eco_media_mode() {
                        if let Ok(headers) = req.Headers() {
                            let _ = headers.SetHeader(w!("Save-Data"), w!("on"));
                            let _ = headers.SetHeader(w!("DPR"), w!("1"));
                        }
                    }
                    Ok(())
                }));
                let _ = core.add_WebResourceRequested(&handler, &mut token);
            }

            // NavigationStarting
            {
                let cb = callbacks.clone();
                let src_cache = cached_source_url.clone();
                let mut token = 0i64;
                let handler = NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut uri_raw = PWSTR::null();
                        if args.Uri(&mut uri_raw).is_ok() {
                            let uri = take_pwstr(uri_raw);
                            if !uri.is_empty() {
                                *src_cache.borrow_mut() = uri.clone();
                            }
                            (cb.on_navigation_starting)(tab_id, uri);
                        }
                    }
                    Ok(())
                }));
                let _ = core.add_NavigationStarting(&handler, &mut token);
            }

            // NavigationCompleted
            {
                let cb = callbacks.clone();
                let mut token = 0i64;
                let handler =
                    NavigationCompletedEventHandler::create(Box::new(move |sender, _args| {
                        let (can_back, can_fwd) = if let Some(wv) = sender {
                            let mut b = BOOL(0);
                            let mut f = BOOL(0);
                            let _ = wv.CanGoBack(&mut b);
                            let _ = wv.CanGoForward(&mut f);
                            (b.as_bool(), f.as_bool())
                        } else {
                            (false, false)
                        };
                        (cb.on_navigation_completed)(tab_id, can_back, can_fwd);
                        Ok(())
                    }));
                let _ = core.add_NavigationCompleted(&handler, &mut token);
            }

            // WebMessageReceived (GM_* bridge & future chrome.* bridge)
            {
                let cb = callbacks.clone();
                let mut token = 0i64;
                let handler =
                    WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut src_raw = PWSTR::null();
                            let source_url = if args.Source(&mut src_raw).is_ok() {
                                take_pwstr(src_raw)
                            } else {
                                String::new()
                            };
                            let mut msg_raw = PWSTR::null();
                            if args.TryGetWebMessageAsString(&mut msg_raw).is_ok() {
                                let msg = take_pwstr(msg_raw);
                                if !msg.is_empty() {
                                    (cb.on_web_message)(tab_id, source_url, msg);
                                }
                            }
                        }
                        Ok(())
                    }));
                let _ = core.add_WebMessageReceived(&handler, &mut token);
            }

            // SourceChanged
            {
                let cb = callbacks.clone();
                let src_cache = cached_source_url;
                let mut token = 0i64;
                let handler = SourceChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(wv) = sender {
                        let mut src_raw = PWSTR::null();
                        let url = if wv.Source(&mut src_raw).is_ok() {
                            take_pwstr(src_raw)
                        } else {
                            String::new()
                        };
                        if !url.is_empty() {
                            *src_cache.borrow_mut() = url.clone();
                        }
                        let mut b = BOOL(0);
                        let mut f = BOOL(0);
                        let _ = wv.CanGoBack(&mut b);
                        let _ = wv.CanGoForward(&mut f);
                        (cb.on_source_changed)(tab_id, url, b.as_bool(), f.as_bool());
                    }
                    Ok(())
                }));
                let _ = core.add_SourceChanged(&handler, &mut token);
            }

            // DocumentTitleChanged
            {
                let cb = callbacks.clone();
                let mut token = 0i64;
                let handler = DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(wv) = sender {
                        let mut title_raw = PWSTR::null();
                        if wv.DocumentTitle(&mut title_raw).is_ok() {
                            let title = take_pwstr(title_raw);
                            (cb.on_title_changed)(tab_id, title);
                        }
                    }
                    Ok(())
                }));
                let _ = core.add_DocumentTitleChanged(&handler, &mut token);
            }

            // NewWindowRequested -> open as new tab in same window
            {
                let cb = callbacks.clone();
                let mut token = 0i64;
                let handler = NewWindowRequestedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut uri_raw = PWSTR::null();
                        if args.Uri(&mut uri_raw).is_ok() {
                            let uri = take_pwstr(uri_raw);
                            let _ = args.SetHandled(true);
                            if !uri.is_empty() {
                                (cb.on_new_window)(uri);
                            }
                        }
                    }
                    Ok(())
                }));
                let _ = core.add_NewWindowRequested(&handler, &mut token);
            }

            // IsDocumentPlayingAudioChanged
            if let Ok(core8) = core.cast::<ICoreWebView2_8>() {
                let cb = callbacks.clone();
                let mut token = 0i64;
                let handler =
                    IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |sender, _| {
                        if let Some(wv) = sender {
                            if let Ok(wv8) = wv.cast::<ICoreWebView2_8>() {
                                let mut playing = BOOL(0);
                                if wv8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                                    (cb.on_audio_changed)(tab_id, playing.as_bool());
                                }
                            }
                        }
                        Ok(())
                    }));
                let _ = core8.add_IsDocumentPlayingAudioChanged(&handler, &mut token);
            }

            // DownloadStarting -> hand off HTTP(S) downloads to Rust parallel chunk downloader
            if let Ok(core4) = core.cast::<ICoreWebView2_4>() {
                let cb = callbacks.clone();
                let core_for_dl = core.clone();
                let mut token = 0i64;
                let handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let Ok(op) = args.DownloadOperation() else {
                        return Ok(());
                    };
                    let mut uri_raw = PWSTR::null();
                    if op.Uri(&mut uri_raw).is_err() {
                        return Ok(());
                    }
                    let uri = take_pwstr(uri_raw);
                    let lower = uri.to_ascii_lowercase();
                    if !lower.starts_with("http://") && !lower.starts_with("https://") {
                        return Ok(());
                    }

                    let mut path_raw = PWSTR::null();
                    let suggested_path = if args.ResultFilePath(&mut path_raw).is_ok() {
                        take_pwstr(path_raw)
                    } else {
                        String::new()
                    };

                    let _ = args.SetCancel(true);
                    let _ = args.SetHandled(true);

                    let mut src_raw = PWSTR::null();
                    let referer = if core_for_dl.Source(&mut src_raw).is_ok() {
                        take_pwstr(src_raw)
                    } else {
                        String::new()
                    };

                    let mut handed_off = false;
                    if let Ok(core2) = core_for_dl.cast::<ICoreWebView2_2>() {
                        if let Ok(cm) = core2.CookieManager() {
                            let uri_h = HSTRING::from(uri.as_str());
                            let cb_inner = cb.clone();
                            let uri_inner = uri.clone();
                            let path_inner = suggested_path.clone();
                            let ref_inner = referer.clone();
                            let ck_handler = GetCookiesCompletedHandler::create(Box::new(
                                move |res, list_opt| {
                                    let mut cookie_parts = Vec::new();
                                    if res.is_ok() {
                                        if let Some(list) = list_opt {
                                            let mut count = 0u32;
                                            if list.Count(&mut count).is_ok() {
                                                for i in 0..count {
                                                    if let Ok(c) = list.GetValueAtIndex(i) {
                                                        let mut nr = PWSTR::null();
                                                        let mut vr = PWSTR::null();
                                                        if c.Name(&mut nr).is_ok()
                                                            && c.Value(&mut vr).is_ok()
                                                        {
                                                            let name = take_pwstr(nr);
                                                            let val = take_pwstr(vr);
                                                            if !name.is_empty() {
                                                                cookie_parts.push(format!("{name}={val}"));
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    (cb_inner.on_download_starting)(
                                        uri_inner.clone(),
                                        path_inner.clone(),
                                        cookie_parts.join("; "),
                                        ref_inner.clone(),
                                    );
                                    Ok(())
                                },
                            ));
                            if cm.GetCookies(&uri_h, &ck_handler).is_ok() {
                                handed_off = true;
                            }
                        }
                    }

                    if !handed_off {
                        (cb.on_download_starting)(uri, suggested_path, String::new(), referer);
                    }
                    Ok(())
                }));
                let _ = core4.add_DownloadStarting(&handler, &mut token);
            }

            // AcceleratorKeyPressed -> forward browser shortcuts to Win32 window
            {
                let mut token = 0i64;
                let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN;
                    let _ = args.KeyEventKind(&mut kind);
                    if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        return Ok(());
                    }
                    let mut vkey = 0u32;
                    if args.VirtualKey(&mut vkey).is_err() {
                        return Ok(());
                    }
                    if let Some(action) = match_shortcut(vkey) {
                        let _ = args.SetHandled(true);
                        let _ = PostMessageW(
                            Some(parent_hwnd),
                            WM_HAYABUSA_SHORTCUT,
                            WPARAM(action as usize),
                            LPARAM(0),
                        );
                    }
                    Ok(())
                }));
                let _ = controller.add_AcceleratorKeyPressed(&handler, &mut token);
            }

            if !initial_url.is_empty() {
                let url_h = HSTRING::from(initial_url);
                let _ = core.Navigate(&url_h);
            }

            let view = Self {
                controller,
                core,
                core3,
                resource_filter_active: Cell::new(filter_needed),
                eco_script_registered: Cell::new(eco_at_boot),
                lite_script_registered: Cell::new(lite_script_boot),
            };
            if !visible {
                view.set_memory_usage_low(true);
            }
            Ok(view)
        }
    }

    pub fn set_bounds(&self, bounds: RECT) {
        unsafe {
            let _ = self.controller.SetBounds(bounds);
        }
    }

    pub fn set_visible(&self, visible: bool) {
        unsafe {
            let _ = self.controller.SetIsVisible(visible);
        }
        self.set_memory_usage_low(!visible);
    }

    pub fn set_memory_usage_low(&self, low: bool) {
        unsafe {
            if let Ok(core19) = self.core.cast::<ICoreWebView2_19>() {
                let level = if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                };
                let _ = core19.SetMemoryUsageTargetLevel(level);
            }
        }
    }

    pub fn set_resource_filter_enabled(&self, enabled: bool) {
        if self.resource_filter_active.get() == enabled {
            return;
        }
        unsafe {
            for &filter_ctx in RESOURCE_FILTER_CONTEXTS {
                if enabled {
                    let _ = self.core.AddWebResourceRequestedFilter(w!("*"), filter_ctx);
                } else {
                    let _ = self
                        .core
                        .RemoveWebResourceRequestedFilter(w!("*"), filter_ctx);
                }
            }
        }
        self.resource_filter_active.set(enabled);
    }

    pub fn set_eco_media_enabled(&self, enabled: bool) {
        if enabled && !self.eco_script_registered.get() {
            unsafe {
                let eco_script = HSTRING::from(crate::adblock_engine::eco_media_script());
                let _ = self
                    .core
                    .AddScriptToExecuteOnDocumentCreated(&eco_script, None);
            }
            self.eco_script_registered.set(true);
        }
        self.execute_script_fire_and_forget(if enabled {
            "window.__hbEcoMedia = true;"
        } else {
            "window.__hbEcoMedia = false;"
        });
    }

    pub fn apply_lite_mode(&self, mode: LiteMode) {
        unsafe {
            if let Ok(settings) = self.core.Settings() {
                let _ = settings.SetIsScriptEnabled(mode != LiteMode::UltraNoJs);
            }
            if mode == LiteMode::EcoSave && !self.lite_script_registered.get() {
                let lite_script = HSTRING::from(crate::adblock_engine::lite_save_script());
                let _ = self
                    .core
                    .AddScriptToExecuteOnDocumentCreated(&lite_script, None);
                self.lite_script_registered.set(true);
            }
        }
        if mode != LiteMode::UltraNoJs {
            self.execute_script_fire_and_forget(if mode == LiteMode::EcoSave {
                "window.__hbLiteSave = true;"
            } else {
                "window.__hbLiteSave = false;"
            });
        }
    }

    pub fn focus(&self) {
        unsafe {
            let _ = self
                .controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
        }
    }

    pub fn navigate(&self, url: &str) {
        let url_h = HSTRING::from(url);
        unsafe {
            let _ = self.core.Navigate(&url_h);
        }
    }

    pub fn go_back(&self) {
        unsafe {
            let _ = self.core.GoBack();
        }
    }

    pub fn go_forward(&self) {
        unsafe {
            let _ = self.core.GoForward();
        }
    }

    pub fn reload(&self) {
        unsafe {
            let _ = self.core.Reload();
        }
    }

    pub fn stop(&self) {
        unsafe {
            let _ = self.core.Stop();
        }
    }

    pub fn try_suspend(&self, on_done: impl FnOnce(bool) + 'static) {
        let Some(ref core3) = self.core3 else {
            on_done(false);
            return;
        };
        let mut cb = Some(on_done);
        let handler = TrySuspendCompletedHandler::create(Box::new(move |res, succeeded| {
            if let Some(f) = cb.take() {
                f(res.is_ok() && succeeded);
            }
            Ok(())
        }));
        unsafe {
            if core3.TrySuspend(&handler).is_err() {
                // If synchronous error occurs, callback won't run.
            }
        }
    }

    pub fn resume(&self) {
        if let Some(ref core3) = self.core3 {
            unsafe {
                let _ = core3.Resume();
            }
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = self.controller.Close();
        }
    }

    pub fn set_zoom_factor(&self, factor: f64) {
        unsafe {
            let _ = self.controller.SetZoomFactor(factor);
        }
    }

    pub fn find_in_page(
        &self,
        query: &str,
        step: i32,
        on_result: impl FnOnce(usize, usize) + 'static,
    ) {
        if query.is_empty() {
            self.clear_find_selection();
            on_result(0, 0);
            return;
        }
        let escaped = escape_js_string(query);
        let script = format!(
            r#"(function() {{
    const q = "{escaped}";
    const ql = q.toLowerCase();
    const styleId = "hayabusa-find-style";
    if (!document.getElementById(styleId)) {{
        const st = document.createElement("style");
        st.id = styleId;
        st.textContent = "mark[data-hb-find]{{background:#fde047!important;color:#111827!important;border-radius:2px!important;padding:0 1px!important;}}mark[data-hb-find='active']{{background:#fb923c!important;color:#000000!important;outline:2px solid #ea580c!important;box-shadow:0 0 0 2px rgba(234,88,12,0.45)!important;}}";
        (document.head || document.documentElement).appendChild(st);
    }}
    function unwrapMarks() {{
        const old = document.querySelectorAll("mark[data-hb-find]");
        for (const m of old) {{
            const p = m.parentNode;
            if (!p) continue;
            p.replaceChild(document.createTextNode(m.textContent || ""), m);
            p.normalize();
        }}
    }}
    let st = window.__hbFindState;
    if (!st || st.query !== q || (st.marks.length > 0 && !st.marks[0].isConnected)) {{
        unwrapMarks();
        const marks = [];
        if (document.body) {{
            const skip = new Set(["SCRIPT","STYLE","NOSCRIPT","TEXTAREA","INPUT","SELECT","OPTION","MARK"]);
            const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {{
                acceptNode(node) {{
                    const p = node.parentElement;
                    if (!p || skip.has(p.tagName)) return NodeFilter.FILTER_REJECT;
                    if (!node.nodeValue || !node.nodeValue.toLowerCase().includes(ql)) return NodeFilter.FILTER_SKIP;
                    if (p.offsetParent === null && getComputedStyle(p).position !== "fixed") return NodeFilter.FILTER_REJECT;
                    return NodeFilter.FILTER_ACCEPT;
                }}
            }});
            const nodes = [];
            while (walker.nextNode()) nodes.push(walker.currentNode);
            for (const textNode of nodes) {{
                if (marks.length >= 2000) break;
                const val = textNode.nodeValue;
                const valLower = val.toLowerCase();
                let pos = 0;
                let idx = valLower.indexOf(ql, pos);
                if (idx === -1) continue;
                const frag = document.createDocumentFragment();
                while (idx !== -1 && marks.length < 2000) {{
                    if (idx > pos) frag.appendChild(document.createTextNode(val.slice(pos, idx)));
                    const mk = document.createElement("mark");
                    mk.setAttribute("data-hb-find", "1");
                    mk.textContent = val.slice(idx, idx + q.length);
                    frag.appendChild(mk);
                    marks.push(mk);
                    pos = idx + q.length;
                    idx = valLower.indexOf(ql, pos);
                }}
                if (pos < val.length) frag.appendChild(document.createTextNode(val.slice(pos)));
                if (textNode.parentNode) textNode.parentNode.replaceChild(frag, textNode);
            }}
        }}
        st = {{ query: q, marks, index: 0 }};
        window.__hbFindState = st;
    }} else if (st.marks.length > 0) {{
        st.marks[st.index].setAttribute("data-hb-find", "1");
        if ({step} > 0) {{
            st.index = (st.index + 1) % st.marks.length;
        }} else if ({step} < 0) {{
            st.index = (st.index - 1 + st.marks.length) % st.marks.length;
        }}
    }}
    if (st.marks.length === 0) return "0/0";
    const cur = st.marks[st.index];
    cur.setAttribute("data-hb-find", "active");
    cur.scrollIntoView({{ behavior: "auto", block: "center", inline: "nearest" }});
    return String(st.index + 1) + "/" + String(st.marks.length);
}})()"#
        );
        let h = HSTRING::from(script);
        let mut cb = Some(on_result);
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |res, raw| {
            if let Some(f) = cb.take() {
                if res.is_ok() {
                    let (cur, total) = parse_find_result(&raw);
                    f(cur, total);
                } else {
                    f(0, 0);
                }
            }
            Ok(())
        }));
        unsafe {
            let _ = self.core.ExecuteScript(&h, &handler);
        }
    }

    pub fn clear_find_selection(&self) {
        let script = w!(
            r#"(function(){const old=document.querySelectorAll("mark[data-hb-find]");for(const m of old){const p=m.parentNode;if(!p)continue;p.replaceChild(document.createTextNode(m.textContent||""),m);p.normalize();}window.__hbFindState=null;if(window.getSelection){window.getSelection().removeAllRanges();}})()"#
        );
        unsafe {
            let _ = self.core.ExecuteScript(script, None);
        }
    }

    pub fn execute_script_with_result(
        &self,
        script: &str,
        on_done: impl FnOnce(Option<String>) + 'static,
    ) {
        let h = HSTRING::from(script);
        let mut cb = Some(on_done);
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |res, raw| {
            if let Some(f) = cb.take() {
                if res.is_ok() {
                    f(Some(raw));
                } else {
                    f(None);
                }
            }
            Ok(())
        }));
        unsafe {
            let _ = self.core.ExecuteScript(&h, &handler);
        }
    }

    pub fn execute_script_fire_and_forget(&self, script: &str) {
        let h = HSTRING::from(script);
        unsafe {
            let _ = self.core.ExecuteScript(&h, None);
        }
    }

    pub fn profile7(&self) -> Option<ICoreWebView2Profile7> {
        let core13: ICoreWebView2_13 = self.core.cast().ok()?;
        let profile = unsafe { core13.Profile().ok()? };
        profile.cast().ok()
    }
}

pub fn load_browser_extension(
    profile7: &ICoreWebView2Profile7,
    folder: &Path,
    on_done: impl FnOnce(Option<String>) + 'static,
) {
    let folder_h = HSTRING::from(folder.as_os_str());
    let mut cb = Some(on_done);
    let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |res, ext_opt| {
        if let Some(f) = cb.take() {
            if res.is_ok() {
                if let Some(ext) = ext_opt {
                    let mut id_raw = PWSTR::null();
                    let id = unsafe {
                        if ext.Id(&mut id_raw).is_ok() {
                            take_pwstr(id_raw)
                        } else {
                            String::new()
                        }
                    };
                    f(if id.is_empty() { None } else { Some(id) });
                    return Ok(());
                }
            }
            f(None);
        }
        Ok(())
    }));
    unsafe {
        let _ = profile7.AddBrowserExtension(&folder_h, &handler);
    }
}

pub fn set_browser_extension_enabled(
    profile7: &ICoreWebView2Profile7,
    wv_ext_id: &str,
    enabled: bool,
) {
    let target = wv_ext_id.to_string();
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |res, list_opt| {
        if res.is_ok() {
            if let Some(list) = list_opt {
                unsafe {
                    let mut count = 0u32;
                    if list.Count(&mut count).is_ok() {
                        for i in 0..count {
                            if let Ok(ext) = list.GetValueAtIndex(i) {
                                let mut id_raw = PWSTR::null();
                                if ext.Id(&mut id_raw).is_ok() && take_pwstr(id_raw) == target {
                                    let _ = ext.Enable(enabled, None);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }));
    unsafe {
        let _ = profile7.GetBrowserExtensions(&handler);
    }
}

pub fn remove_browser_extension(profile7: &ICoreWebView2Profile7, wv_ext_id: &str) {
    let target = wv_ext_id.to_string();
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |res, list_opt| {
        if res.is_ok() {
            if let Some(list) = list_opt {
                unsafe {
                    let mut count = 0u32;
                    if list.Count(&mut count).is_ok() {
                        for i in 0..count {
                            if let Ok(ext) = list.GetValueAtIndex(i) {
                                let mut id_raw = PWSTR::null();
                                if ext.Id(&mut id_raw).is_ok() && take_pwstr(id_raw) == target {
                                    let _ = ext.Remove(None);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }));
    unsafe {
        let _ = profile7.GetBrowserExtensions(&handler);
    }
}

pub struct ExtensionPopupWebView {
    pub controller: ICoreWebView2Controller,
    pub core: ICoreWebView2,
}

impl ExtensionPopupWebView {
    #[allow(clippy::too_many_arguments)]
    pub fn create(
        env: &ICoreWebView2Environment,
        parent_hwnd: HWND,
        bounds: RECT,
        ext_id: &str,
        folder_path: &Path,
        entry_page: &str,
        bridge_js: &str,
        on_message: Box<dyn Fn(String)>,
        on_created: impl FnOnce(windows_core::Result<ExtensionPopupWebView>) + 'static,
    ) {
        let sanitized: String = ext_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(32)
            .collect::<String>()
            .to_ascii_lowercase();
        let host = if sanitized.is_empty() {
            "ext.hayabusa.local".to_string()
        } else {
            format!("ext-{sanitized}.hayabusa.local")
        };
        let folder = folder_path.to_path_buf();
        let entry = entry_page.trim_start_matches('/').to_string();
        let bridge = bridge_js.to_string();
        let mut on_created = Some(on_created);

        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller_opt| {
                let Some(finish) = on_created.take() else {
                    return Ok(());
                };
                if let Err(err) = result {
                    finish(Err(err));
                    return Ok(());
                }
                let Some(controller) = controller_opt else {
                    finish(Err(windows_core::Error::empty()));
                    return Ok(());
                };
                let core = match unsafe { controller.CoreWebView2() } {
                    Ok(c) => c,
                    Err(e) => {
                        finish(Err(e));
                        return Ok(());
                    }
                };
                unsafe {
                    let _ = controller.SetBounds(bounds);
                    let _ = controller.SetIsVisible(true);
                    if let Ok(settings) = core.Settings() {
                        let _ = settings.SetAreDefaultContextMenusEnabled(false);
                        let _ = settings.SetAreDevToolsEnabled(true);
                        let _ = settings.SetIsStatusBarEnabled(false);
                    }
                    if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                        let host_h = HSTRING::from(host.as_str());
                        let folder_h = HSTRING::from(folder.as_os_str());
                        let _ = core3.SetVirtualHostNameToFolderMapping(
                            &host_h,
                            &folder_h,
                            COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW,
                        );
                    }
                    let bridge_h = HSTRING::from(bridge.as_str());
                    let _ = core.AddScriptToExecuteOnDocumentCreated(&bridge_h, None);

                    let expected_origin = format!("https://{host}/");
                    let mut token = 0i64;
                    let msg_handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut src_raw = PWSTR::null();
                            let source_url = if args.Source(&mut src_raw).is_ok() {
                                take_pwstr(src_raw)
                            } else {
                                String::new()
                            };
                            if !crate::userscript::same_http_origin(&source_url, &expected_origin) {
                                return Ok(());
                            }
                            let mut msg_raw = PWSTR::null();
                            if args.TryGetWebMessageAsString(&mut msg_raw).is_ok() {
                                let msg = take_pwstr(msg_raw);
                                if !msg.is_empty() {
                                    on_message(msg);
                                }
                            }
                        }
                        Ok(())
                    }));
                    let _ = core.add_WebMessageReceived(&msg_handler, &mut token);

                    let url = format!("https://{host}/{entry}");
                    let url_h = HSTRING::from(url.as_str());
                    let _ = core.Navigate(&url_h);
                }
                finish(Ok(ExtensionPopupWebView { controller, core }));
                Ok(())
            },
        ));

        let call_res = unsafe { env.CreateCoreWebView2Controller(parent_hwnd, &handler) };
        if let Err(err) = call_res {
            // Handler will not be invoked if CreateCoreWebView2Controller returns synchronously with Err
            let _ = err;
        }
    }

    pub fn set_bounds(&self, bounds: RECT) {
        unsafe {
            let _ = self.controller.SetBounds(bounds);
        }
    }

    pub fn resolve_bridge(&self, req_id: u64, result_json: &str) {
        let js = format!(
            "if(typeof window.__hbExtResolve==='function'){{window.__hbExtResolve({req_id},{result_json});}}"
        );
        let h = HSTRING::from(js.as_str());
        unsafe {
            let _ = self.core.ExecuteScript(&h, None);
        }
    }

    pub fn close(self) {
        unsafe {
            let _ = self.controller.Close();
        }
    }
}

pub fn parse_find_result(raw: &str) -> (usize, usize) {
    let trimmed = raw.trim().trim_matches('"');
    let Some((a, b)) = trimmed.split_once('/') else {
        return (0, 0);
    };
    let Ok(cur) = a.parse::<usize>() else {
        return (0, 0);
    };
    let Ok(total) = b.parse::<usize>() else {
        return (0, 0);
    };
    (cur, total)
}

fn escape_js_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn is_key_down(vkey: i32) -> bool {
    unsafe { (GetKeyState(vkey) as u16 & 0x8000) != 0 }
}

pub fn match_shortcut(vkey: u32) -> Option<ShortcutAction> {
    let ctrl = is_key_down(VK_CONTROL.0 as i32);
    let shift = is_key_down(VK_SHIFT.0 as i32);
    let alt = is_key_down(VK_MENU.0 as i32);

    if ctrl && shift && !alt {
        return match vkey {
            x if x == b'T' as u32 => Some(ShortcutAction::ReopenClosedTab),
            x if x == b'L' as u32 => Some(ShortcutAction::ToggleLiteMode),
            x if x == b'N' as u32 => Some(ShortcutAction::NewPrivateWindow),
            x if x == b'Y' as u32 => Some(ShortcutAction::Translate),
            x if x == b'B' as u32 => Some(ShortcutAction::ToggleBookmarksBar),
            x if x == b'O' as u32 => Some(ShortcutAction::OpenBookmarks),
            x if x == b'U' as u32 => Some(ShortcutAction::OpenUserscripts),
            x if x == b'E' as u32 => Some(ShortcutAction::OpenExtensions),
            x if x == VK_TAB.0 as u32 => Some(ShortcutAction::PrevTab),
            x if x == VK_OEM_PLUS.0 as u32 || x == VK_ADD.0 as u32 => Some(ShortcutAction::ZoomIn),
            _ => None,
        };
    }
    if ctrl && !shift && !alt {
        return match vkey {
            x if x == b'T' as u32 => Some(ShortcutAction::NewTab),
            x if x == b'W' as u32 => Some(ShortcutAction::CloseTab),
            x if x == b'L' as u32 => Some(ShortcutAction::FocusAddressBar),
            x if x == b'N' as u32 => Some(ShortcutAction::NewWindow),
            x if x == b'B' as u32 => Some(ShortcutAction::ToggleLayout),
            x if x == b'R' as u32 => Some(ShortcutAction::Reload),
            x if x == b'F' as u32 => Some(ShortcutAction::FindInPage),
            x if x == b'K' as u32 => Some(ShortcutAction::CommandPalette),
            x if x == b'D' as u32 => Some(ShortcutAction::ToggleBookmark),
            x if x == b'0' as u32 || x == VK_NUMPAD0.0 as u32 => Some(ShortcutAction::ZoomReset),
            x if x == VK_OEM_PLUS.0 as u32 || x == VK_ADD.0 as u32 => Some(ShortcutAction::ZoomIn),
            x if x == VK_OEM_MINUS.0 as u32 || x == VK_SUBTRACT.0 as u32 => {
                Some(ShortcutAction::ZoomOut)
            }
            x if x == VK_TAB.0 as u32 => Some(ShortcutAction::NextTab),
            _ => None,
        };
    }
    if alt && !ctrl && !shift {
        return match vkey {
            x if x == VK_LEFT.0 as u32 => Some(ShortcutAction::Back),
            x if x == VK_RIGHT.0 as u32 => Some(ShortcutAction::Forward),
            _ => None,
        };
    }
    if !ctrl && !shift && !alt && vkey == VK_F5.0 as u32 {
        return Some(ShortcutAction::Reload);
    }
    None
}

fn resource_context_to_str(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
    match ctx {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "document",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => "xmlhttprequest",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "fetch",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_find_result_counts() {
        assert_eq!(parse_find_result("\"3/12\""), (3, 12));
        assert_eq!(parse_find_result("0/0"), (0, 0));
        assert_eq!(parse_find_result("null"), (0, 0));
        assert_eq!(parse_find_result(""), (0, 0));
    }
}
