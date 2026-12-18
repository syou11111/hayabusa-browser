use super::{
    EXTENSIONS_CLASS, EXT_HOST_CLASS, WM_HAYABUSA_EXTENSION_ACTION, WM_HAYABUSA_EXT_HOST_CLOSE,
    draw_rect_border, draw_text, ensure_popup_classes, fill_rect, read_edit_text,
};
use crate::config::ThemeMode;
use crate::extension::{ExtensionSummary, UBLOCK_ORIGIN_LITE_CWS_ID};
use crate::ui::hit_test::Rect;
use crate::ui::theme::Palette;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateSolidBrush, DeleteDC, DeleteObject, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE,
    DT_VCENTER, EndPaint, HBRUSH, HDC, HFONT, InvalidateRect,
    PAINTSTRUCT, SRCCOPY, SelectObject, SetBkColor, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL, ES_LEFT,
    GWLP_WNDPROC, GetClientRect, GetWindowRect, HMENU, HWND_TOP, MoveWindow, PostMessageW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WNDPROC, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_POPUP, WS_SYSMENU,
};
use windows_core::{PCWSTR, w};

thread_local! {
    static EXTENSIONS_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<ExtensionsState>>>> = RefCell::new(HashMap::new());
    static EXT_HOST_OWNER: RefCell<HashMap<isize, HWND>> = RefCell::new(HashMap::new());
    static EXT_EDIT_TO_POPUP: RefCell<HashMap<isize, HWND>> = RefCell::new(HashMap::new());
    static EXT_ORIG_EDIT_PROC: RefCell<WNDPROC> = const { RefCell::new(None) };
}
// ============================================================================
// Chrome Extensions Manager Popup (Ctrl+Shift+E / Kebab Menu)
// ============================================================================

const EXT_W: i32 = 560;
const EXT_HEADER_H: i32 = 66;
const EXT_ROW_H: i32 = 46;
const EXT_MAX_ROWS: usize = 9;
const EXT_HOST_W: i32 = 390;
const EXT_HOST_H: i32 = 520;

#[derive(Debug, Clone)]
pub enum ExtensionPopupAction {
    Toggle(String),
    OpenUi(String),
    Delete(String),
    InstallCws(String),
    OpenFolder,
    Reload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtHover {
    None,
    UboBtn,
    FolderBtn,
    CwsBtn,
    ReloadBtn,
    Row(usize),
    RowUi(usize),
    RowDelete(usize),
}

struct ExtensionsState {
    hwnd: HWND,
    owner_hwnd: HWND,
    edit_hwnd: HWND,
    edit_brush: HBRUSH,
    items: Vec<ExtensionSummary>,
    entering_cws: bool,
    status_msg: String,
    scroll_offset: usize,
    hover: ExtHover,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    pending_action: Option<ExtensionPopupAction>,
}

#[derive(Clone)]
pub struct ExtensionsPopup {
    state: Rc<RefCell<ExtensionsState>>,
}

impl ExtensionsPopup {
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
                EXTENSIONS_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
                0,
                0,
                EXT_W,
                240,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };

        let edit_style = WS_CHILD
            | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                ES_AUTOHSCROLL as u32 | ES_LEFT as u32,
            );
        let edit_hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                edit_style,
                12,
                38,
                EXT_W - 24,
                22,
                Some(hwnd),
                Some(HMENU(401 as _)),
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        unsafe {
            SendMessageW(
                edit_hwnd,
                WM_SETFONT,
                Some(WPARAM(font_ui.0 as usize)),
                Some(LPARAM(1)),
            );
            let prev = SetWindowLongPtrW(
                edit_hwnd,
                GWLP_WNDPROC,
                ext_edit_subclass_proc as *const () as isize,
            );
            EXT_ORIG_EDIT_PROC.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.is_none() && prev != 0 {
                    *slot = Some(std::mem::transmute::<
                        isize,
                        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                    >(prev));
                }
            });
            EXT_EDIT_TO_POPUP.with(|m| {
                m.borrow_mut().insert(edit_hwnd.0 as isize, hwnd);
            });
        }

        let pal = Palette::for_mode(theme);
        let edit_brush = unsafe { CreateSolidBrush(pal.address_bg) };

        let state = Rc::new(RefCell::new(ExtensionsState {
            hwnd,
            owner_hwnd,
            edit_hwnd,
            edit_brush,
            items: Vec::new(),
            entering_cws: false,
            status_msg: String::new(),
            scroll_offset: 0,
            hover: ExtHover::None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            pending_action: None,
        }));
        EXTENSIONS_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });
        Self { state }
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    pub fn show(&self, anchor_client_rect: Rect, items: Vec<ExtensionSummary>, theme: ThemeMode) {
        let (hwnd, edit_hwnd, owner_hwnd, total_h) = {
            let mut st = self.state.borrow_mut();
            if st.theme != theme {
                st.theme = theme;
                let pal = Palette::for_mode(theme);
                unsafe {
                    if !st.edit_brush.is_invalid() {
                        let _ = DeleteObject(st.edit_brush.into());
                    }
                    st.edit_brush = CreateSolidBrush(pal.address_bg);
                }
            }
            st.items = items;
            st.entering_cws = false;
            st.scroll_offset = 0;
            st.hover = ExtHover::None;
            st.visible = true;
            let rows = st.items.len().clamp(1, EXT_MAX_ROWS) as i32;
            (st.hwnd, st.edit_hwnd, st.owner_hwnd, EXT_HEADER_H + rows * EXT_ROW_H + 8)
        };
        let mut pt = POINT {
            x: (anchor_client_rect.right - EXT_W).max(8),
            y: anchor_client_rect.bottom + 2,
        };
        unsafe {
            let _ = ShowWindow(edit_hwnd, SW_HIDE);
            let _ = ClientToScreen(owner_hwnd, &mut pt);
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), pt.x, pt.y, EXT_W, total_h, SWP_SHOWWINDOW);
            let _ = SetFocus(Some(hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn refresh(&self, items: Vec<ExtensionSummary>, status: Option<String>) {
        let (hwnd, visible, total_h) = {
            let mut st = self.state.borrow_mut();
            st.items = items;
            if let Some(msg) = status {
                st.status_msg = msg;
            }
            let max_scroll = st.items.len().saturating_sub(EXT_MAX_ROWS);
            if st.scroll_offset > max_scroll {
                st.scroll_offset = max_scroll;
            }
            let rows = st.items.len().clamp(1, EXT_MAX_ROWS) as i32;
            (st.hwnd, st.visible, EXT_HEADER_H + rows * EXT_ROW_H + 8)
        };
        if visible && !hwnd.is_invalid() {
            let mut wr = RECT::default();
            unsafe {
                if GetWindowRect(hwnd, &mut wr).is_ok() {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        wr.left,
                        wr.top,
                        EXT_W,
                        total_h,
                        SWP_SHOWWINDOW,
                    );
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn set_status(&self, msg: String) {
        let (hwnd, visible) = {
            let mut st = self.state.borrow_mut();
            st.status_msg = msg;
            (st.hwnd, st.visible)
        };
        if visible && !hwnd.is_invalid() {
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn hide(&self) {
        let (hwnd, edit_hwnd, was_visible) = {
            let mut st = self.state.borrow_mut();
            let v = st.visible;
            st.visible = false;
            st.entering_cws = false;
            st.hover = ExtHover::None;
            (st.hwnd, st.edit_hwnd, v)
        };
        if was_visible && !hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(edit_hwnd, SW_HIDE);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn take_action(&self) -> Option<ExtensionPopupAction> {
        self.state.borrow_mut().pending_action.take()
    }

    pub fn destroy(&self) {
        let (hwnd, edit_hwnd, brush) = {
            let st = self.state.borrow();
            (st.hwnd, st.edit_hwnd, st.edit_brush)
        };
        EXT_EDIT_TO_POPUP.with(|m| {
            m.borrow_mut().remove(&(edit_hwnd.0 as isize));
        });
        if !hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        if !brush.is_invalid() {
            unsafe {
                let _ = DeleteObject(brush.into());
            }
        }
    }
}

fn ext_ubo_rect() -> Rect {
    Rect::new(EXT_W - 344, 8, EXT_W - 252, 30)
}

fn ext_folder_rect() -> Rect {
    Rect::new(EXT_W - 246, 8, EXT_W - 170, 30)
}

fn ext_cws_rect() -> Rect {
    Rect::new(EXT_W - 164, 8, EXT_W - 82, 30)
}

fn ext_reload_rect() -> Rect {
    Rect::new(EXT_W - 76, 8, EXT_W - 10, 30)
}

fn ext_delete_rect(row_top: i32) -> Rect {
    Rect::new(EXT_W - 34, row_top + 11, EXT_W - 10, row_top + EXT_ROW_H - 11)
}

fn ext_ui_rect(row_top: i32) -> Rect {
    Rect::new(EXT_W - 84, row_top + 11, EXT_W - 38, row_top + EXT_ROW_H - 11)
}

fn ext_hit_test(st: &ExtensionsState, x: i32, y: i32) -> ExtHover {
    if ext_ubo_rect().contains(x, y) {
        return ExtHover::UboBtn;
    }
    if ext_folder_rect().contains(x, y) {
        return ExtHover::FolderBtn;
    }
    if ext_cws_rect().contains(x, y) {
        return ExtHover::CwsBtn;
    }
    if ext_reload_rect().contains(x, y) {
        return ExtHover::ReloadBtn;
    }
    if st.items.is_empty() || y < EXT_HEADER_H {
        return ExtHover::None;
    }
    let rel = ((y - EXT_HEADER_H) / EXT_ROW_H) as usize;
    if rel >= EXT_MAX_ROWS {
        return ExtHover::None;
    }
    let idx = st.scroll_offset + rel;
    if idx >= st.items.len() {
        return ExtHover::None;
    }
    let row_top = EXT_HEADER_H + (rel as i32) * EXT_ROW_H;
    if ext_delete_rect(row_top).contains(x, y) {
        return ExtHover::RowDelete(idx);
    }
    if st.items[idx].has_popup && ext_ui_rect(row_top).contains(x, y) {
        return ExtHover::RowUi(idx);
    }
    ExtHover::Row(idx)
}

unsafe extern "system" fn ext_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
                let popup_opt = EXT_EDIT_TO_POPUP.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(popup_hwnd) = popup_opt {
                    if let Some(state_rc) =
                        EXTENSIONS_BY_HWND.with(|m| m.borrow().get(&(popup_hwnd.0 as isize)).cloned())
                    {
                        if vk == VK_RETURN.0 {
                            let input = read_edit_text(hwnd).trim().to_string();
                            let (owner, submitted) = {
                                let mut st = state_rc.borrow_mut();
                                st.entering_cws = false;
                                if !input.is_empty() {
                                    st.pending_action = Some(ExtensionPopupAction::InstallCws(input));
                                    (st.owner_hwnd, true)
                                } else {
                                    (st.owner_hwnd, false)
                                }
                            };
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                                let _ = SetFocus(Some(popup_hwnd));
                                let _ = InvalidateRect(Some(popup_hwnd), None, false);
                                if submitted {
                                    let _ = PostMessageW(
                                        Some(owner),
                                        WM_HAYABUSA_EXTENSION_ACTION,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        } else {
                            {
                                let mut st = state_rc.borrow_mut();
                                st.entering_cws = false;
                            }
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                                let _ = SetFocus(Some(popup_hwnd));
                                let _ = InvalidateRect(Some(popup_hwnd), None, false);
                            }
                        }
                    }
                }
                return LRESULT(0);
            }
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            if ch == 13 || ch == 10 || ch == 27 {
                return LRESULT(0);
            }
        }
        _ => {}
    }
    let orig = EXT_ORIG_EDIT_PROC.with(|c| *c.borrow());
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

pub(super) unsafe extern "system" fn extensions_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_opt = EXTENSIONS_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
    let Some(state_rc) = state_opt else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as _);
            let st = state_rc.borrow();
            let p = Palette::for_mode(st.theme);
            unsafe {
                SetTextColor(hdc, p.text);
                SetBkColor(hdc, p.address_bg);
            }
            return LRESULT(st.edit_brush.0 as isize);
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            paint_extensions(hdc, &state_rc.borrow());
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 as u32 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 as u32 >> 16) & 0xFFFF) as i16 as i32;
            let (need_track, changed) = {
                let mut st = state_rc.borrow_mut();
                let need = !st.tracking;
                if need {
                    st.tracking = true;
                }
                let hit = ext_hit_test(&st, x, y);
                let ch = st.hover != hit;
                st.hover = hit;
                (need, ch)
            };
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            {
                let mut st = state_rc.borrow_mut();
                st.tracking = false;
                st.hover = ExtHover::None;
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let changed = {
                let mut st = state_rc.borrow_mut();
                let max_scroll = st.items.len().saturating_sub(EXT_MAX_ROWS);
                let prev = st.scroll_offset;
                if delta < 0 {
                    st.scroll_offset = (st.scroll_offset + 2).min(max_scroll);
                } else if delta > 0 {
                    st.scroll_offset = st.scroll_offset.saturating_sub(2);
                }
                st.scroll_offset != prev
            };
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 as u32 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 as u32 >> 16) & 0xFFFF) as i16 as i32;
            let (owner, edit_hwnd, open_edit, close_edit, posted) = {
                let mut st = state_rc.borrow_mut();
                let mut open_edit = false;
                let mut close_edit = false;
                let mut action = None;
                match ext_hit_test(&st, x, y) {
                    ExtHover::UboBtn => {
                        action = Some(ExtensionPopupAction::InstallCws(
                            UBLOCK_ORIGIN_LITE_CWS_ID.to_string(),
                        ));
                    }
                    ExtHover::FolderBtn => action = Some(ExtensionPopupAction::OpenFolder),
                    ExtHover::CwsBtn => {
                        st.entering_cws = !st.entering_cws;
                        open_edit = st.entering_cws;
                        close_edit = !st.entering_cws;
                    }
                    ExtHover::ReloadBtn => action = Some(ExtensionPopupAction::Reload),
                    ExtHover::Row(idx) => {
                        action = st.items.get(idx).map(|e| ExtensionPopupAction::Toggle(e.id.clone()));
                    }
                    ExtHover::RowUi(idx) => {
                        action = st.items.get(idx).map(|e| ExtensionPopupAction::OpenUi(e.id.clone()));
                    }
                    ExtHover::RowDelete(idx) => {
                        action = st.items.get(idx).map(|e| ExtensionPopupAction::Delete(e.id.clone()));
                    }
                    ExtHover::None => {}
                }
                let posted = if let Some(a) = action {
                    st.pending_action = Some(a);
                    true
                } else {
                    false
                };
                (st.owner_hwnd, st.edit_hwnd, open_edit, close_edit, posted)
            };

            if open_edit {
                unsafe {
                    let _ = SetWindowTextW(edit_hwnd, w!(""));
                    let _ = MoveWindow(edit_hwnd, 12, 38, EXT_W - 24, 22, true);
                    let _ = ShowWindow(edit_hwnd, SW_SHOW);
                    let _ = SetFocus(Some(edit_hwnd));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if close_edit {
                unsafe {
                    let _ = ShowWindow(edit_hwnd, SW_HIDE);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            if posted {
                unsafe {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_HAYABUSA_EXTENSION_ACTION,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let edit_hwnd = {
                    let mut st = state_rc.borrow_mut();
                    st.visible = false;
                    st.entering_cws = false;
                    st.edit_hwnd
                };
                unsafe {
                    let _ = ShowWindow(edit_hwnd, SW_HIDE);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                return LRESULT(0);
            }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let (should_hide, edit_hwnd) = {
                    let mut st = state_rc.borrow_mut();
                    let v = st.visible;
                    st.visible = false;
                    st.entering_cws = false;
                    (v, st.edit_hwnd)
                };
                if should_hide {
                    unsafe {
                        let _ = ShowWindow(edit_hwnd, SW_HIDE);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
        }
        WM_NCDESTROY => {
            EXTENSIONS_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_extensions(hdc_screen: HDC, st: &ExtensionsState) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(st.hwnd, &mut rc);
    }
    let w = (rc.right - rc.left).max(1);
    let h = (rc.bottom - rc.top).max(1);
    let p = Palette::for_mode(st.theme);

    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc_screen));
        let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let old_font = SelectObject(mem_dc, st.font_ui.into());
        SetBkMode(mem_dc, TRANSPARENT);

        fill_rect(mem_dc, Rect::new(0, 0, w, h), p.surface);
        draw_rect_border(mem_dc, Rect::new(0, 0, w, h), p.border);

        let enabled_cnt = st.items.iter().filter(|s| s.enabled).count();
        let hdr = format!("🧱 Chrome 拡張 ({enabled_cnt}/{})", st.items.len());
        draw_text(
            mem_dc,
            &hdr,
            Rect::new(12, 8, EXT_W - 350, 30),
            p.accent,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        let ubo_installed = st.items.iter().any(|e| e.id == UBLOCK_ORIGIN_LITE_CWS_ID);
        let ubo_lbl = if ubo_installed { "🛡 uBO 済" } else { "🛡 uBO Lite" };

        SelectObject(mem_dc, st.font_small.into());
        for (r, lbl, active, accent_border) in [
            (
                ext_ubo_rect(),
                ubo_lbl,
                st.hover == ExtHover::UboBtn,
                !ubo_installed,
            ),
            (
                ext_folder_rect(),
                "📂 フォルダ",
                st.hover == ExtHover::FolderBtn,
                false,
            ),
            (
                ext_cws_rect(),
                "+ CWS導入",
                st.entering_cws || st.hover == ExtHover::CwsBtn,
                st.entering_cws,
            ),
            (
                ext_reload_rect(),
                "🔄 再読込",
                st.hover == ExtHover::ReloadBtn,
                false,
            ),
        ] {
            fill_rect(mem_dc, r, if active { p.tab_hover } else { p.tab_active });
            draw_rect_border(mem_dc, r, if accent_border { p.accent } else { p.border });
            draw_text(mem_dc, lbl, r, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        if st.entering_cws {
            draw_rect_border(mem_dc, Rect::new(10, 36, w - 10, 62), p.accent);
        } else {
            let sub_hint = if !st.status_msg.is_empty() {
                st.status_msg.as_str()
            } else {
                "CWS URL/ID で直接導入、または .crx/.zip をフォルダへ入れて再読込"
            };
            draw_text(
                mem_dc,
                sub_hint,
                Rect::new(12, 36, w - 12, EXT_HEADER_H - 4),
                if !st.status_msg.is_empty() { p.accent } else { p.text_muted },
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        }
        fill_rect(mem_dc, Rect::new(8, EXT_HEADER_H - 1, w - 8, EXT_HEADER_H), p.border);

        if st.items.is_empty() {
            SelectObject(mem_dc, st.font_ui.into());
            draw_text(
                mem_dc,
                "拡張機能がありません（「+ CWS導入」で Chrome 拡張を追加）",
                Rect::new(14, EXT_HEADER_H + 4, w - 14, EXT_HEADER_H + EXT_ROW_H),
                p.text_muted,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        } else {
            let end = (st.scroll_offset + EXT_MAX_ROWS).min(st.items.len());
            for (rel, idx) in (st.scroll_offset..end).enumerate() {
                let ext = &st.items[idx];
                let top = EXT_HEADER_H + (rel as i32) * EXT_ROW_H;
                let row_r = Rect::new(4, top + 2, w - 4, top + EXT_ROW_H - 2);
                if matches!(
                    st.hover,
                    ExtHover::Row(i) | ExtHover::RowUi(i) | ExtHover::RowDelete(i) if i == idx
                ) {
                    fill_rect(mem_dc, row_r, p.tab_hover);
                }

                // ON/OFF badge
                let pill_r = Rect::new(12, top + 12, 50, top + EXT_ROW_H - 12);
                fill_rect(mem_dc, pill_r, p.tab_active);
                draw_rect_border(mem_dc, pill_r, if ext.enabled { p.shield_on } else { p.border });
                SelectObject(mem_dc, st.font_small.into());
                draw_text(
                    mem_dc,
                    if ext.enabled { "ON" } else { "OFF" },
                    pill_r,
                    if ext.enabled { p.shield_on } else { p.text_muted },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                let text_right = if ext.has_popup { w - 90 } else { w - 42 };
                SelectObject(mem_dc, st.font_ui.into());
                let title = format!("{}  v{}", ext.name, ext.version);
                draw_text(
                    mem_dc,
                    &title,
                    Rect::new(60, top + 4, text_right, top + 24),
                    if ext.enabled { p.text } else { p.text_muted },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(mem_dc, st.font_small.into());
                let sub = if ext.description.is_empty() {
                    ext.id.as_str()
                } else {
                    ext.description.as_str()
                };
                draw_text(
                    mem_dc,
                    sub,
                    Rect::new(60, top + 24, text_right, top + EXT_ROW_H - 4),
                    p.text_muted,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                if ext.has_popup {
                    let ui_r = ext_ui_rect(top);
                    let ui_hover = st.hover == ExtHover::RowUi(idx);
                    fill_rect(mem_dc, ui_r, if ui_hover { p.tab_hover } else { p.tab_active });
                    draw_rect_border(mem_dc, ui_r, if ui_hover { p.accent } else { p.border });
                    draw_text(mem_dc, "🪟 UI", ui_r, p.accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }

                let del_r = ext_delete_rect(top);
                let del_hover = st.hover == ExtHover::RowDelete(idx);
                if del_hover {
                    fill_rect(mem_dc, del_r, p.tab_active);
                    draw_rect_border(mem_dc, del_r, p.find_nomatch);
                }
                SelectObject(mem_dc, st.font_ui.into());
                draw_text(
                    mem_dc,
                    "×",
                    del_r,
                    if del_hover { p.find_nomatch } else { p.text_muted },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }
        }

        let _ = BitBlt(hdc_screen, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_font);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
    }
}

// ============================================================================
// Extension Popup Host Window (Hosts default_popup / options UI WebView2)
// ============================================================================

#[derive(Clone)]
pub struct ExtensionHostPopup {
    pub hwnd: HWND,
    pub owner_hwnd: HWND,
}

impl ExtensionHostPopup {
    pub fn new(hinstance: HINSTANCE, owner_hwnd: HWND) -> Self {
        ensure_popup_classes(hinstance);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                EXT_HOST_CLASS,
                w!("Extension"),
                WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN,
                0,
                0,
                EXT_HOST_W,
                EXT_HOST_H,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        EXT_HOST_OWNER.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, owner_hwnd);
        });
        Self { hwnd, owner_hwnd }
    }

    pub fn show(&self, anchor_client_rect: Rect, title: &str) -> RECT {
        let mut wide: Vec<u16> = format!("{title} — Hayabusa")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut pt = POINT {
            x: (anchor_client_rect.right - EXT_HOST_W).max(12),
            y: anchor_client_rect.bottom + 4,
        };
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_mut_ptr()));
            let _ = ClientToScreen(self.owner_hwnd, &mut pt);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                pt.x,
                pt.y,
                EXT_HOST_W,
                EXT_HOST_H,
                SWP_SHOWWINDOW,
            );
            let _ = SetFocus(Some(self.hwnd));
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        rc
    }

    pub fn hide(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn destroy(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

pub(super) unsafe extern "system" fn ext_host_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CLOSE => {
            let owner = EXT_HOST_OWNER.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
                if let Some(o) = owner {
                    let _ = PostMessageW(
                        Some(o),
                        WM_HAYABUSA_EXT_HOST_CLOSE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            EXT_HOST_OWNER.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
