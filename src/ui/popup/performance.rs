use super::{
    PERF_CLASS, WM_HAYABUSA_PERFORMANCE_ACTION, draw_rect_border, draw_text, ensure_popup_classes,
    fill_rect,
};
use crate::config::{CustomPerfOptions, LiteMode, PerformanceProfile, ThemeMode};
use crate::ui::hit_test::Rect;
use crate::ui::theme::Palette;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateSolidBrush, DeleteDC, DeleteObject, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, EndPaint, HBRUSH, HDC, HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject,
    SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, ES_AUTOHSCROLL, ES_LEFT, GetClientRect, GetWindowTextLengthW,
    GetWindowTextW, HMENU, HWND_TOP, MoveWindow, PostMessageW, SW_HIDE, SWP_SHOWWINDOW,
    SendMessageW, SetWindowPos, SetWindowTextW, ShowWindow, WA_INACTIVE, WINDOW_STYLE,
    WM_ACTIVATE, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_NCDESTROY, WM_PAINT, WM_SETFONT, WS_BORDER, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows_core::w;

thread_local! {
    static PERF_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<PerfState>>>> = RefCell::new(HashMap::new());
}

const PERF_W: i32 = 460;
const ECO_Y_OFF: i32 = 108;
const PERF_H: i32 = 446 + ECO_Y_OFF;

#[derive(Debug, Clone)]
pub enum PerformancePopupAction {
    ToggleEcoMedia,
    SetLiteMode(LiteMode),
    ToggleGpuEnabled,
    SelectProfile(PerformanceProfile),
    CycleRendererLimit,
    ToggleProcessPerSite,
    ToggleLowEndMode,
    ToggleOptimizeJsSize,
    ToggleDisableSpareRenderer,
    ToggleDisableBfCache,
    SaveExtraArgs(String),
    RestartNow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PerfHover {
    None,
    EcoToggle(usize),
    LiteDropdownOpt(usize),
    Profile(usize),
    CustomRow(usize),
    SaveArgsBtn,
    RestartBtn,
}

struct PerfState {
    hwnd: HWND,
    owner_hwnd: HWND,
    extra_edit: HWND,
    edit_bg_brush: Option<HBRUSH>,
    profile: PerformanceProfile,
    custom: CustomPerfOptions,
    eco_media: bool,
    lite_mode: LiteMode,
    gpu_enabled: bool,
    lite_dropdown_open: bool,
    hover: PerfHover,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    pending_action: Option<PerformancePopupAction>,
}

#[derive(Clone)]
pub struct PerformancePopup {
    state: Rc<RefCell<PerfState>>,
}

impl PerformancePopup {
    pub fn new(
        hinstance: HINSTANCE,
        owner_hwnd: HWND,
        theme: ThemeMode,
        font_ui: HFONT,
        font_small: HFONT,
    ) -> Self {
        ensure_popup_classes(hinstance);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PERF_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
                0,
                0,
                PERF_W,
                PERF_H,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .expect("failed to create performance popup")
        };

        let extra_edit = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_BORDER
                    | WINDOW_STYLE((ES_LEFT | ES_AUTOHSCROLL) as u32),
                14,
                366 + ECO_Y_OFF,
                PERF_W - 96,
                26,
                Some(hwnd),
                Some(HMENU(1 as _)),
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };

        unsafe {
            SendMessageW(extra_edit, WM_SETFONT, Some(WPARAM(font_small.0 as usize)), Some(LPARAM(1)));
        }

        let pal = Palette::for_mode(theme);
        let brush = unsafe { CreateSolidBrush(pal.address_bg) };

        let state = Rc::new(RefCell::new(PerfState {
            hwnd,
            owner_hwnd,
            extra_edit,
            edit_bg_brush: Some(brush),
            profile: PerformanceProfile::Balanced,
            custom: CustomPerfOptions::default(),
            eco_media: false,
            lite_mode: LiteMode::Off,
            gpu_enabled: true,
            lite_dropdown_open: false,
            hover: PerfHover::None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            pending_action: None,
        }));

        PERF_BY_HWND.with(|map| {
            map.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });

        Self { state }
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    pub fn take_action(&self) -> Option<PerformancePopupAction> {
        self.state.borrow_mut().pending_action.take()
    }

    pub fn update(
        &self,
        profile: PerformanceProfile,
        custom: CustomPerfOptions,
        eco_media: bool,
        lite_mode: LiteMode,
        gpu_enabled: bool,
        theme: ThemeMode,
    ) {
        let (hwnd, edit_hwnd, extra_text) = {
            let mut st = self.state.borrow_mut();
            let theme_changed = st.theme != theme;
            st.profile = profile;
            let extra = custom.extra_browser_args.clone();
            st.custom = custom;
            st.eco_media = eco_media;
            st.lite_mode = lite_mode;
            st.gpu_enabled = gpu_enabled;
            st.theme = theme;
            if theme_changed {
                if let Some(old) = st.edit_bg_brush.take() {
                    unsafe {
                        let _ = DeleteObject(old.into());
                    }
                }
                let pal = Palette::for_mode(theme);
                st.edit_bg_brush = Some(unsafe { CreateSolidBrush(pal.address_bg) });
            }
            (st.hwnd, st.extra_edit, extra)
        };

        let wide: Vec<u16> = extra_text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let _ = SetWindowTextW(edit_hwnd, windows_core::PCWSTR(wide.as_ptr()));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn show(
        &self,
        anchor: Rect,
        profile: PerformanceProfile,
        custom: CustomPerfOptions,
        eco_media: bool,
        lite_mode: LiteMode,
        gpu_enabled: bool,
        theme: ThemeMode,
    ) {
        self.update(profile, custom, eco_media, lite_mode, gpu_enabled, theme);
        let (hwnd, owner, edit_hwnd) = {
            let mut st = self.state.borrow_mut();
            st.visible = true;
            st.lite_dropdown_open = false;
            st.hover = PerfHover::None;
            (st.hwnd, st.owner_hwnd, st.extra_edit)
        };

        let mut pt = POINT {
            x: anchor.right - PERF_W,
            y: anchor.bottom + 4,
        };
        if pt.x < 8 {
            pt.x = 8;
        }
        unsafe {
            let _ = ClientToScreen(owner, &mut pt);
            let _ = MoveWindow(edit_hwnd, 14, 366 + ECO_Y_OFF, PERF_W - 96, 26, true);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                pt.x,
                pt.y,
                PERF_W,
                PERF_H,
                SWP_SHOWWINDOW,
            );
            let _ = SetFocus(Some(hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn hide(&self) {
        let mut st = self.state.borrow_mut();
        if !st.visible {
            return;
        }
        st.visible = false;
        let hwnd = st.hwnd;
        drop(st);
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn eco_toggle_rect(idx: usize) -> Rect {
    let top = 38 + idx as i32 * 30;
    Rect::new(12, top, PERF_W - 12, top + 26)
}

fn lite_dropdown_opt_rect(idx: usize) -> Rect {
    let top = 96 + idx as i32 * 26;
    Rect::new(PERF_W - 260, top, PERF_W - 12, top + 26)
}

fn profile_row_rect(idx: usize) -> Rect {
    let top = 40 + ECO_Y_OFF + idx as i32 * 36;
    Rect::new(12, top, PERF_W - 12, top + 32)
}

fn custom_row_rect(idx: usize) -> Rect {
    let top = 194 + ECO_Y_OFF + idx as i32 * 26;
    Rect::new(14, top, PERF_W - 14, top + 24)
}

fn save_args_btn_rect() -> Rect {
    Rect::new(PERF_W - 76, 366 + ECO_Y_OFF, PERF_W - 14, 392 + ECO_Y_OFF)
}

fn restart_btn_rect() -> Rect {
    Rect::new(PERF_W - 134, PERF_H - 40, PERF_W - 14, PERF_H - 10)
}

fn hit_test_perf(x: i32, y: i32, dropdown_open: bool) -> PerfHover {
    if dropdown_open {
        for i in 0..3 {
            if lite_dropdown_opt_rect(i).contains(x, y) {
                return PerfHover::LiteDropdownOpt(i);
            }
        }
    }
    for i in 0..3 {
        if eco_toggle_rect(i).contains(x, y) {
            return PerfHover::EcoToggle(i);
        }
    }
    for i in 0..4 {
        if profile_row_rect(i).contains(x, y) {
            return PerfHover::Profile(i);
        }
    }
    for i in 0..6 {
        if custom_row_rect(i).contains(x, y) {
            return PerfHover::CustomRow(i);
        }
    }
    if save_args_btn_rect().contains(x, y) {
        return PerfHover::SaveArgsBtn;
    }
    if restart_btn_rect().contains(x, y) {
        return PerfHover::RestartBtn;
    }
    PerfHover::None
}

fn read_edit_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

pub(super) unsafe extern "system" fn perf_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_CTLCOLOREDIT => {
            let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
            if let Some(rc) = st_opt {
                let st = rc.borrow();
                let pal = Palette::for_mode(st.theme);
                let hdc = HDC(wparam.0 as _);
                unsafe {
                    SetTextColor(hdc, pal.text);
                    SetBkColor(hdc, pal.address_bg);
                }
                if let Some(b) = st.edit_bg_brush {
                    return LRESULT(b.0 as isize);
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
                if let Some(rc) = st_opt {
                    let mut st = rc.borrow_mut();
                    st.visible = false;
                    let h = st.hwnd;
                    drop(st);
                    unsafe {
                        let _ = ShowWindow(h, SW_HIDE);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
                if let Some(rc) = st_opt {
                    let mut st = rc.borrow_mut();
                    st.visible = false;
                    let owner = st.owner_hwnd;
                    let h = st.hwnd;
                    drop(st);
                    unsafe {
                        let _ = ShowWindow(h, SW_HIDE);
                        let _ = SetFocus(Some(owner));
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
            if let Some(rc) = st_opt {
                let mut st = rc.borrow_mut();
                let hover = hit_test_perf(x, y, st.lite_dropdown_open);
                if !st.tracking {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    st.tracking = true;
                }
                if st.hover != hover {
                    st.hover = hover;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
            if let Some(rc) = st_opt {
                let mut st = rc.borrow_mut();
                st.tracking = false;
                st.hover = PerfHover::None;
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
            if let Some(rc) = st_opt {
                let mut st = rc.borrow_mut();
                let hit = hit_test_perf(x, y, st.lite_dropdown_open);
                if matches!(hit, PerfHover::EcoToggle(1)) {
                    st.lite_dropdown_open = !st.lite_dropdown_open;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return LRESULT(0);
                }
                let was_open = st.lite_dropdown_open;
                st.lite_dropdown_open = false;
                let action = match hit {
                    PerfHover::LiteDropdownOpt(0) => Some(PerformancePopupAction::SetLiteMode(LiteMode::Off)),
                    PerfHover::LiteDropdownOpt(1) => Some(PerformancePopupAction::SetLiteMode(LiteMode::EcoSave)),
                    PerfHover::LiteDropdownOpt(2) => Some(PerformancePopupAction::SetLiteMode(LiteMode::UltraNoJs)),
                    PerfHover::EcoToggle(0) => Some(PerformancePopupAction::ToggleEcoMedia),
                    PerfHover::EcoToggle(2) => Some(PerformancePopupAction::ToggleGpuEnabled),
                    PerfHover::Profile(0) => Some(PerformancePopupAction::SelectProfile(PerformanceProfile::Balanced)),
                    PerfHover::Profile(1) => Some(PerformancePopupAction::SelectProfile(PerformanceProfile::UltraLight)),
                    PerfHover::Profile(2) => Some(PerformancePopupAction::SelectProfile(PerformanceProfile::Speed)),
                    PerfHover::Profile(3) => Some(PerformancePopupAction::SelectProfile(PerformanceProfile::Custom)),
                    PerfHover::CustomRow(0) => Some(PerformancePopupAction::CycleRendererLimit),
                    PerfHover::CustomRow(1) => Some(PerformancePopupAction::ToggleProcessPerSite),
                    PerfHover::CustomRow(2) => Some(PerformancePopupAction::ToggleLowEndMode),
                    PerfHover::CustomRow(3) => Some(PerformancePopupAction::ToggleOptimizeJsSize),
                    PerfHover::CustomRow(4) => Some(PerformancePopupAction::ToggleDisableSpareRenderer),
                    PerfHover::CustomRow(5) => Some(PerformancePopupAction::ToggleDisableBfCache),
                    PerfHover::SaveArgsBtn => {
                        let txt = read_edit_text(st.extra_edit);
                        Some(PerformancePopupAction::SaveExtraArgs(txt))
                    }
                    PerfHover::RestartBtn => Some(PerformancePopupAction::RestartNow),
                    _ => None,
                };
                if let Some(act) = action {
                    st.pending_action = Some(act);
                    let owner = st.owner_hwnd;
                    drop(st);
                    unsafe {
                        let _ = PostMessageW(Some(owner), WM_HAYABUSA_PERFORMANCE_ACTION, WPARAM(0), LPARAM(0));
                    }
                } else if was_open {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let st_opt = PERF_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
            if let Some(rc) = st_opt {
                let st = rc.borrow();
                paint_perf(&st);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            PERF_BY_HWND.with(|map| {
                if let Some(rc) = map.borrow_mut().remove(&(hwnd.0 as isize)) {
                    let mut st = rc.borrow_mut();
                    if let Some(b) = st.edit_bg_brush.take() {
                        unsafe {
                            let _ = DeleteObject(b.into());
                        }
                    }
                }
            });
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_perf(st: &PerfState) {
    let mut ps = PAINTSTRUCT::default();
    let hdc_screen = unsafe { BeginPaint(st.hwnd, &mut ps) };
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(st.hwnd, &mut rc);
    }
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);
    let pal = Palette::for_mode(st.theme);

    unsafe {
        let hdc = CreateCompatibleDC(Some(hdc_screen));
        let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old_bmp = SelectObject(hdc, bmp.into());
        SetBkMode(hdc, TRANSPARENT);

        fill_rect(hdc, Rect::new(0, 0, w, h), pal.bg);

        // Header
        SelectObject(hdc, st.font_ui.into());
        draw_text(
            hdc,
            "🌿 エコ設定（即時反映・起動プロファイル）",
            Rect::new(14, 10, w - 14, 34),
            pal.text,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        // Row 0: Eco Media toggle
        {
            let r = eco_toggle_rect(0);
            let active = st.eco_media;
            let hovered = st.hover == PerfHover::EcoToggle(0);
            let bg = if active {
                pal.tab_active
            } else if hovered {
                pal.tab_hover
            } else {
                pal.surface
            };
            fill_rect(hdc, r, bg);
            draw_rect_border(hdc, r, if active { pal.accent } else { pal.border });
            SelectObject(hdc, st.font_small.into());
            draw_text(
                hdc,
                "🌿 エコ画質モード (480p・AV1回避・低解像度画像)",
                Rect::new(r.left + 8, r.top, r.right - 64, r.bottom),
                if active { pal.accent } else { pal.text },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let badge = Rect::new(r.right - 56, r.top + 3, r.right - 6, r.bottom - 3);
            fill_rect(hdc, badge, if active { pal.tab_active } else { pal.bg });
            draw_rect_border(hdc, badge, if active { pal.accent } else { pal.border });
            draw_text(
                hdc,
                on_off(active),
                badge,
                if active { pal.accent } else { pal.text_muted },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // Row 1: Lite Mode dropdown selector
        {
            let r = eco_toggle_rect(1);
            let active = st.lite_mode != LiteMode::Off;
            let hovered = st.hover == PerfHover::EcoToggle(1) || st.lite_dropdown_open;
            let bg = if active {
                pal.tab_active
            } else if hovered {
                pal.tab_hover
            } else {
                pal.surface
            };
            fill_rect(hdc, r, bg);
            draw_rect_border(
                hdc,
                r,
                if active || st.lite_dropdown_open { pal.accent } else { pal.border },
            );
            SelectObject(hdc, st.font_small.into());
            draw_text(
                hdc,
                "⚡ 軽量モード（クリックでプルダウン選択）",
                Rect::new(r.left + 8, r.top, r.right - 122, r.bottom),
                if active { pal.accent } else { pal.text },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let dd_label = match st.lite_mode {
                LiteMode::Off => "OFF ▼",
                LiteMode::EcoSave => "省エネ ▼",
                LiteMode::UltraNoJs => "JS完全OFF ▼",
            };
            let badge = Rect::new(r.right - 114, r.top + 3, r.right - 6, r.bottom - 3);
            fill_rect(hdc, badge, if active { pal.tab_active } else { pal.bg });
            draw_rect_border(hdc, badge, if active { pal.accent } else { pal.border });
            draw_text(
                hdc,
                dd_label,
                badge,
                if active { pal.accent } else { pal.text_muted },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // Row 2: GPU Acceleration toggle (takes effect after restart)
        {
            let r = eco_toggle_rect(2);
            let active = st.gpu_enabled;
            let hovered = st.hover == PerfHover::EcoToggle(2);
            let bg = if active {
                pal.tab_active
            } else if hovered {
                pal.tab_hover
            } else {
                pal.surface
            };
            fill_rect(hdc, r, bg);
            draw_rect_border(hdc, r, if active { pal.accent } else { pal.border });
            SelectObject(hdc, st.font_small.into());
            draw_text(
                hdc,
                "🎮 GPU 使用 (OFFで省メモリ・要再起動)",
                Rect::new(r.left + 8, r.top, r.right - 64, r.bottom),
                if active { pal.accent } else { pal.text },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let badge = Rect::new(r.right - 56, r.top + 3, r.right - 6, r.bottom - 3);
            fill_rect(hdc, badge, if active { pal.tab_active } else { pal.bg });
            draw_rect_border(hdc, badge, if active { pal.accent } else { pal.border });
            draw_text(
                hdc,
                on_off(active),
                badge,
                if active { pal.accent } else { pal.text_muted },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        SelectObject(hdc, st.font_small.into());
        draw_text(
            hdc,
            "WebView2 起動プロファイル（再起動後に反映）",
            Rect::new(14, 20 + ECO_Y_OFF, w - 14, 38 + ECO_Y_OFF),
            pal.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        let profiles = [
            (PerformanceProfile::Balanced, "1. バランス (標準)", "limit=4 / 安定と速度の標準設定"),
            (PerformanceProfile::UltraLight, "2. 超省メモリ", "limit=2 / 待機プロセス・BFキャッシュ停止"),
            (PerformanceProfile::Speed, "3. 速度優先", "プロセス上限なし / 高速「戻る」維持"),
            (PerformanceProfile::Custom, "4. カスタム", "下の個別設定・追加引数を適用"),
        ];

        for (i, (prof, title, sub)) in profiles.iter().enumerate() {
            let r = profile_row_rect(i);
            let selected = st.profile == *prof;
            let hovered = st.hover == PerfHover::Profile(i);
            let bg = if selected {
                pal.tab_active
            } else if hovered {
                pal.tab_hover
            } else {
                pal.surface
            };
            fill_rect(hdc, r, bg);
            draw_rect_border(hdc, r, if selected { pal.accent } else { pal.border });
            let mark = if selected { "●" } else { "○" };
            SelectObject(hdc, st.font_ui.into());
            draw_text(
                hdc,
                &format!("{mark} {title}"),
                Rect::new(r.left + 10, r.top, r.left + 190, r.bottom),
                if selected { pal.accent } else { pal.text },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
            SelectObject(hdc, st.font_small.into());
            draw_text(
                hdc,
                sub,
                Rect::new(r.left + 194, r.top, r.right - 8, r.bottom),
                pal.text_muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }

        // Custom section header
        SelectObject(hdc, st.font_small.into());
        draw_text(
            hdc,
            "カスタム詳細（クリックで自動切替）",
            Rect::new(14, 174 + ECO_Y_OFF, w - 14, 192 + ECO_Y_OFF),
            pal.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );

        let lim_val = if st.custom.renderer_limit == 0 {
            "無制限".to_string()
        } else {
            format!("{}個", st.custom.renderer_limit)
        };
        let rows = [
            ("プロセス上限 (--renderer-process-limit)".to_string(), lim_val, st.custom.renderer_limit > 0),
            ("サイト単位プロセス共有 (--process-per-site)".to_string(), on_off(st.custom.process_per_site).to_string(), st.custom.process_per_site),
            ("低メモリモード (--enable-low-end-device-mode)".to_string(), on_off(st.custom.low_end_mode).to_string(), st.custom.low_end_mode),
            ("V8 省メモリ (--js-flags=--optimize_for_size)".to_string(), on_off(st.custom.optimize_js_size).to_string(), st.custom.optimize_js_size),
            ("待機レンダラー停止 (SpareRenderer無効)".to_string(), on_off(st.custom.disable_spare_renderer).to_string(), st.custom.disable_spare_renderer),
            ("BFキャッシュ停止 (BackForwardCache無効)".to_string(), on_off(st.custom.disable_bf_cache).to_string(), st.custom.disable_bf_cache),
        ];

        for (i, (label, val, active)) in rows.iter().enumerate() {
            let r = custom_row_rect(i);
            let hovered = st.hover == PerfHover::CustomRow(i);
            if hovered {
                fill_rect(hdc, r, pal.tab_hover);
            }
            draw_text(
                hdc,
                label,
                Rect::new(r.left + 6, r.top, r.right - 72, r.bottom),
                pal.text,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            let badge = Rect::new(r.right - 64, r.top + 2, r.right - 4, r.bottom - 2);
            fill_rect(hdc, badge, if *active { pal.tab_active } else { pal.surface });
            draw_rect_border(hdc, badge, if *active { pal.accent } else { pal.border });
            draw_text(
                hdc,
                val,
                badge,
                if *active { pal.accent } else { pal.text_muted },
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }

        // Extra args label & Save button
        draw_text(
            hdc,
            "追加起動引数 (カスタム時):",
            Rect::new(14, 348 + ECO_Y_OFF, w - 14, 364 + ECO_Y_OFF),
            pal.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let save_r = save_args_btn_rect();
        fill_rect(
            hdc,
            save_r,
            if st.hover == PerfHover::SaveArgsBtn { pal.tab_hover } else { pal.surface },
        );
        draw_rect_border(hdc, save_r, pal.border);
        draw_text(hdc, "保存", save_r, pal.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

        // Footer
        draw_text(
            hdc,
            "※ 起動引数の変更は再起動後に反映されます",
            Rect::new(14, h - 38, w - 140, h - 10),
            pal.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
        let rst_r = restart_btn_rect();
        fill_rect(
            hdc,
            rst_r,
            if st.hover == PerfHover::RestartBtn { pal.tab_hover } else { pal.tab_active },
        );
        draw_rect_border(hdc, rst_r, pal.accent);
        draw_text(
            hdc,
            "🔄 今すぐ再起動",
            rst_r,
            pal.accent,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        // Render Lite Mode dropdown overlay last so it appears above profile rows
        if st.lite_dropdown_open {
            let opts = [
                (LiteMode::Off, "OFF（通常表示）"),
                (LiteMode::EcoSave, "省エネ（画像・動画・アニメ・WebGL停止）"),
                (LiteMode::UltraNoJs, "超高速（JS完全OFF・テキスト閲覧特化）"),
            ];
            let box_r = Rect::new(PERF_W - 260, 96, PERF_W - 12, 96 + 3 * 26);
            fill_rect(hdc, box_r, pal.surface);
            for (i, (mode, txt)) in opts.iter().enumerate() {
                let r = lite_dropdown_opt_rect(i);
                let sel = st.lite_mode == *mode;
                let hov = st.hover == PerfHover::LiteDropdownOpt(i);
                let bg = if hov {
                    pal.tab_hover
                } else if sel {
                    pal.tab_active
                } else {
                    pal.surface
                };
                fill_rect(hdc, r, bg);
                SelectObject(hdc, st.font_small.into());
                let mark = if sel { "✓ " } else { "   " };
                draw_text(
                    hdc,
                    &format!("{mark}{txt}"),
                    Rect::new(r.left + 6, r.top, r.right - 6, r.bottom),
                    if sel { pal.accent } else { pal.text },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
            draw_rect_border(hdc, box_r, pal.accent);
        }

        let _ = BitBlt(hdc_screen, 0, 0, w, h, Some(hdc), 0, 0, SRCCOPY);
        SelectObject(hdc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(hdc);
        let _ = EndPaint(st.hwnd, &ps);
    }
}

fn on_off(b: bool) -> &'static str {
    if b { "ON" } else { "OFF" }
}
