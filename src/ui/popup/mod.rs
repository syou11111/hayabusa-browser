mod bookmarks;
mod extensions;
mod performance;
mod userscripts;

pub use bookmarks::{BookmarkPopupAction, BookmarksPopup};
pub use extensions::{ExtensionHostPopup, ExtensionPopupAction, ExtensionsPopup};
pub use performance::{PerformancePopup, PerformancePopupAction};
pub use userscripts::{UserscriptPopupAction, UserscriptsPopup};
use crate::config::ThemeMode;
use crate::palette::{PaletteItem, PaletteItemKind};
use crate::storage::{Suggestion, SuggestionKind};
use crate::ui::hit_test::Rect;
use crate::ui::theme::Palette;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC,
    CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, EndPaint, FillRect, FrameRect, HBRUSH, HDC,
    HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject, SetBkColor, SetBkMode, SetTextColor,
    TRANSPARENT,
};
use windows::Win32::UI::Controls::{EM_SETSEL, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, GetKeyState, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    ES_AUTOHSCROLL, ES_LEFT, GWLP_WNDPROC, GetClientRect, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, HMENU, HWND_TOP, IDC_ARROW, LoadCursorW, MA_NOACTIVATE, MoveWindow,
    PostMessageW, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_COMMAND, WM_CTLCOLOREDIT, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY,
    WM_PAINT, WM_SETFONT, WNDCLASSEXW, WNDPROC, WS_BORDER, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows_core::{PCWSTR, w};

pub const WM_HAYABUSA_AUTOCOMPLETE_PICK: u32 = WM_APP + 101;
pub const WM_HAYABUSA_PALETTE_EXEC: u32 = WM_APP + 102;
pub const WM_HAYABUSA_PALETTE_QUERY: u32 = WM_APP + 103;
pub const WM_HAYABUSA_MENU_EXEC: u32 = WM_APP + 104;
pub const WM_HAYABUSA_QR_STOP: u32 = WM_APP + 107;
pub const WM_HAYABUSA_BOOKMARK_ACTION: u32 = WM_APP + 109;
pub const WM_HAYABUSA_USERSCRIPT_ACTION: u32 = WM_APP + 111;
pub const WM_HAYABUSA_EXTENSION_ACTION: u32 = WM_APP + 113;
pub const WM_HAYABUSA_EXT_HOST_CLOSE: u32 = WM_APP + 115;
pub const WM_HAYABUSA_PERFORMANCE_ACTION: u32 = WM_APP + 120;

const AUTOCOMPLETE_CLASS: PCWSTR = w!("HayabusaAutocompleteClass");
const PALETTE_CLASS: PCWSTR = w!("HayabusaPaletteClass");
const MENU_CLASS: PCWSTR = w!("HayabusaKebabMenuClass");
const QR_CLASS: PCWSTR = w!("HayabusaQrDialogClass");
pub(super) const BOOKMARKS_CLASS: PCWSTR = w!("HayabusaBookmarksClass");
pub(super) const USERSCRIPTS_CLASS: PCWSTR = w!("HayabusaUserscriptsClass");
pub(super) const EXTENSIONS_CLASS: PCWSTR = w!("HayabusaExtensionsClass");
pub(super) const EXT_HOST_CLASS: PCWSTR = w!("HayabusaExtHostClass");
pub(super) const PERF_CLASS: PCWSTR = w!("HayabusaPerfClass");
const EN_CHANGE_CODE: u32 = 0x0300;

const AC_ROW_H: i32 = 30;
const PALETTE_W: i32 = 580;
const PALETTE_HEADER_H: i32 = 44;
const PALETTE_ROW_H: i32 = 34;
const PALETTE_MAX_ROWS: usize = 10;
const MENU_W: i32 = 256;
const MENU_ITEM_H: i32 = 30;
const MENU_SEP_H: i32 = 9;
const QR_W: i32 = 320;
const QR_H: i32 = 396;

thread_local! {
    static AC_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<AutocompleteState>>>> = RefCell::new(HashMap::new());
    static PALETTE_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<PaletteState>>>> = RefCell::new(HashMap::new());
    static MENU_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<KebabMenuState>>>> = RefCell::new(HashMap::new());
    static QR_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<QrDialogState>>>> = RefCell::new(HashMap::new());
    static PALETTE_EDIT_TO_POPUP: RefCell<HashMap<isize, HWND>> = RefCell::new(HashMap::new());
    static PALETTE_ORIG_EDIT_PROC: RefCell<WNDPROC> = const { RefCell::new(None) };
    static POPUP_CLASSES_REGISTERED: RefCell<bool> = const { RefCell::new(false) };
}

pub(super) fn ensure_popup_classes(hinstance: HINSTANCE) {
    POPUP_CLASSES_REGISTERED.with(|cell| {
        if *cell.borrow() {
            return;
        }
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let wc_ac = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(ac_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: AUTOCOMPLETE_CLASS,
            ..Default::default()
        };
        let wc_pal = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(palette_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: PALETTE_CLASS,
            ..Default::default()
        };
        let wc_menu = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(menu_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: MENU_CLASS,
            ..Default::default()
        };
        let wc_qr = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(qr_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: QR_CLASS,
            ..Default::default()
        };
        let wc_perf = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(performance::perf_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: PERF_CLASS,
            ..Default::default()
        };
        let wc_bm = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(bookmarks::bookmarks_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: BOOKMARKS_CLASS,
            ..Default::default()
        };
        let wc_us = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(userscripts::userscripts_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: USERSCRIPTS_CLASS,
            ..Default::default()
        };
        let wc_ext = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(extensions::extensions_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: EXTENSIONS_CLASS,
            ..Default::default()
        };
        let wc_ext_host = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(extensions::ext_host_window_proc),
            hInstance: hinstance,
            hCursor: cursor,
            lpszClassName: EXT_HOST_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc_ac);
            RegisterClassExW(&wc_pal);
            RegisterClassExW(&wc_menu);
            RegisterClassExW(&wc_qr);
            RegisterClassExW(&wc_perf);
            RegisterClassExW(&wc_bm);
            RegisterClassExW(&wc_us);
            RegisterClassExW(&wc_ext);
            RegisterClassExW(&wc_ext_host);
        }
        *cell.borrow_mut() = true;
    });
}

// ============================================================================
// Address Bar Autocomplete Popup
// ============================================================================

struct AutocompleteState {
    hwnd: HWND,
    owner_hwnd: HWND,
    items: Vec<Suggestion>,
    selected: Option<usize>,
    hovered: Option<usize>,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    picked_url: Option<String>,
}

#[derive(Clone)]
pub struct AutocompletePopup {
    state: Rc<RefCell<AutocompleteState>>,
}

impl AutocompletePopup {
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
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                AUTOCOMPLETE_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER,
                0,
                0,
                400,
                100,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        let state = Rc::new(RefCell::new(AutocompleteState {
            hwnd,
            owner_hwnd,
            items: Vec::new(),
            selected: None,
            hovered: None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            picked_url: None,
        }));
        AC_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });
        Self { state }
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    pub fn show(
        &self,
        anchor_client_rect: Rect,
        items: Vec<Suggestion>,
        theme: ThemeMode,
    ) {
        if items.is_empty() {
            self.hide();
            return;
        }
        let (hwnd, owner_hwnd, height) = {
            let mut st = self.state.borrow_mut();
            st.items = items;
            st.selected = None;
            st.hovered = None;
            st.theme = theme;
            st.visible = true;
            let h = (st.items.len() as i32) * AC_ROW_H + 6;
            (st.hwnd, st.owner_hwnd, h)
        };

        let mut pt = POINT {
            x: anchor_client_rect.left,
            y: anchor_client_rect.bottom + 2,
        };
        unsafe {
            let _ = ClientToScreen(owner_hwnd, &mut pt);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                pt.x,
                pt.y,
                anchor_client_rect.width().max(260),
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn hide(&self) {
        let (hwnd, was_visible) = {
            let mut st = self.state.borrow_mut();
            let v = st.visible;
            st.visible = false;
            st.selected = None;
            st.hovered = None;
            (st.hwnd, v)
        };
        if was_visible && !hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn move_selection(&self, delta: i32) {
        let hwnd = {
            let mut st = self.state.borrow_mut();
            if !st.visible || st.items.is_empty() {
                return;
            }
            let len = st.items.len();
            st.selected = match st.selected {
                None => {
                    if delta > 0 {
                        Some(0)
                    } else {
                        Some(len - 1)
                    }
                }
                Some(cur) => {
                    if delta > 0 {
                        if cur + 1 >= len { None } else { Some(cur + 1) }
                    } else if cur == 0 {
                        None
                    } else {
                        Some(cur - 1)
                    }
                }
            };
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn selected_url(&self) -> Option<String> {
        let st = self.state.borrow();
        if !st.visible {
            return None;
        }
        st.selected.and_then(|i| st.items.get(i).map(|s| s.url.clone()))
    }

    pub fn take_picked_url(&self) -> Option<String> {
        self.state.borrow_mut().picked_url.take()
    }

    pub fn destroy(&self) {
        let hwnd = self.state.borrow().hwnd;
        if !hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

unsafe extern "system" fn ac_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_opt = AC_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_PAINT => {
            if let Some(st_rc) = st_opt {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                if let Ok(st) = st_rc.try_borrow() {
                    paint_autocomplete(&st, hdc, w, h);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            if let Some(st_rc) = st_opt {
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut st = st_rc.borrow_mut();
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
                let row = ((y - 3) / AC_ROW_H).max(0) as usize;
                let new_hover = if y >= 3 && row < st.items.len() {
                    Some(row)
                } else {
                    None
                };
                if new_hover != st.hovered {
                    st.hovered = new_hover;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if let Some(st_rc) = st_opt {
                let mut st = st_rc.borrow_mut();
                st.tracking = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if let Some(st_rc) = st_opt {
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let row = ((y - 3) / AC_ROW_H).max(0) as usize;
                let owner_opt = {
                    let mut st = st_rc.borrow_mut();
                    if y >= 3 && row < st.items.len() {
                        st.picked_url = Some(st.items[row].url.clone());
                        st.visible = false;
                        Some(st.owner_hwnd)
                    } else {
                        None
                    }
                };
                if let Some(owner) = owner_opt {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        let _ = PostMessageW(
                            Some(owner),
                            WM_HAYABUSA_AUTOCOMPLETE_PICK,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            AC_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_autocomplete(st: &AutocompleteState, hdc_screen: HDC, w: i32, h: i32) {
    let p = Palette::for_mode(st.theme);
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc_screen));
        let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let old_font = SelectObject(mem_dc, st.font_ui.into());
        SetBkMode(mem_dc, TRANSPARENT);

        fill_rect(mem_dc, Rect::new(0, 0, w, h), p.surface);
        draw_rect_border(mem_dc, Rect::new(0, 0, w, h), p.border);

        for (idx, item) in st.items.iter().enumerate() {
            let y = 3 + (idx as i32) * AC_ROW_H;
            let row_r = Rect::new(3, y, w - 3, y + AC_ROW_H);
            let is_sel = st.selected == Some(idx);
            let is_hov = st.hovered == Some(idx);
            if is_sel || is_hov {
                fill_rect(mem_dc, row_r, p.tab_active);
            }
            if is_sel {
                fill_rect(mem_dc, Rect::new(3, y + 4, 6, y + AC_ROW_H - 4), p.accent);
            }

            let badge_r = Rect::new(10, y, 30, y + AC_ROW_H);
            let (badge, badge_color) = match item.kind {
                SuggestionKind::Bookmark => ("★", p.lite_on),
                SuggestionKind::History => ("⏱", p.text_muted),
            };
            SelectObject(mem_dc, st.font_small.into());
            draw_text(
                mem_dc,
                badge,
                badge_r,
                badge_color,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            SelectObject(mem_dc, st.font_ui.into());
            let title_w = ((w - 40) / 2).max(120);
            let title_r = Rect::new(32, y, 32 + title_w, y + AC_ROW_H);
            draw_text(
                mem_dc,
                &item.title,
                title_r,
                p.text,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            let url_r = Rect::new(title_r.right + 8, y, w - 10, y + AC_ROW_H);
            if url_r.width() > 40 {
                SelectObject(mem_dc, st.font_small.into());
                draw_text(
                    mem_dc,
                    &item.url,
                    url_r,
                    p.text_muted,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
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
// Command Palette Popup (Ctrl+K)
// ============================================================================

struct PaletteState {
    hwnd: HWND,
    edit_hwnd: HWND,
    owner_hwnd: HWND,
    items: Vec<PaletteItem>,
    selected: usize,
    hovered: Option<usize>,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    edit_brush: HBRUSH,
    executed: Option<PaletteItemKind>,
}

#[derive(Clone)]
pub struct CommandPalettePopup {
    state: Rc<RefCell<PaletteState>>,
}

impl CommandPalettePopup {
    pub fn new(
        hinstance: HINSTANCE,
        owner_hwnd: HWND,
        theme: ThemeMode,
        font_ui: HFONT,
        font_small: HFONT,
    ) -> Self {
        ensure_popup_classes(hinstance);
        let p = Palette::for_mode(theme);
        let edit_brush = unsafe { CreateSolidBrush(p.address_bg) };

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PALETTE_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
                0,
                0,
                PALETTE_W,
                PALETTE_HEADER_H + 100,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };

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
                14,
                10,
                PALETTE_W - 28,
                24,
                Some(hwnd),
                Some(HMENU(201 as _)),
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
                palette_edit_proc as *const () as isize,
            );
            PALETTE_ORIG_EDIT_PROC.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.is_none() && prev != 0 {
                    *slot = Some(std::mem::transmute::<
                        isize,
                        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                    >(prev));
                }
            });
            PALETTE_EDIT_TO_POPUP.with(|m| {
                m.borrow_mut().insert(edit_hwnd.0 as isize, hwnd);
            });
        }

        let state = Rc::new(RefCell::new(PaletteState {
            hwnd,
            edit_hwnd,
            owner_hwnd,
            items: Vec::new(),
            selected: 0,
            hovered: None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            edit_brush,
            executed: None,
        }));
        PALETTE_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });

        Self { state }
    }

    pub fn show(&self, items: Vec<PaletteItem>, theme: ThemeMode) {
        let (hwnd, edit_hwnd, owner_hwnd, height) = {
            let mut st = self.state.borrow_mut();
            if st.theme != theme {
                let p = Palette::for_mode(theme);
                unsafe {
                    if !st.edit_brush.is_invalid() {
                        let _ = DeleteObject(st.edit_brush.into());
                    }
                    st.edit_brush = CreateSolidBrush(p.address_bg);
                }
            }
            st.theme = theme;
            st.items = items;
            st.selected = 0;
            st.hovered = None;
            st.visible = true;
            let rows = st.items.len().clamp(1, PALETTE_MAX_ROWS) as i32;
            let h = PALETTE_HEADER_H + rows * PALETTE_ROW_H + 8;
            (st.hwnd, st.edit_hwnd, st.owner_hwnd, h)
        };

        let mut owner_rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(owner_hwnd, &mut owner_rc);
            let owner_w = (owner_rc.right - owner_rc.left).max(PALETTE_W);
            let x = owner_rc.left + (owner_w - PALETTE_W) / 2;
            let y = owner_rc.top + 68;

            let _ = SetWindowTextW(edit_hwnd, w!(""));
            let _ = MoveWindow(edit_hwnd, 14, 11, PALETTE_W - 28, 22, true);
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), x, y, PALETTE_W, height, SWP_SHOWWINDOW);
            let _ = SetFocus(Some(edit_hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn set_items(&self, items: Vec<PaletteItem>) {
        let (hwnd, owner_hwnd, height, visible) = {
            let mut st = self.state.borrow_mut();
            if !st.visible {
                return;
            }
            st.items = items;
            st.selected = 0;
            st.hovered = None;
            let rows = st.items.len().clamp(1, PALETTE_MAX_ROWS) as i32;
            let h = PALETTE_HEADER_H + rows * PALETTE_ROW_H + 8;
            (st.hwnd, st.owner_hwnd, h, st.visible)
        };
        if visible {
            let mut owner_rc = RECT::default();
            unsafe {
                let _ = GetWindowRect(owner_hwnd, &mut owner_rc);
                let owner_w = (owner_rc.right - owner_rc.left).max(PALETTE_W);
                let x = owner_rc.left + (owner_w - PALETTE_W) / 2;
                let y = owner_rc.top + 68;
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOP),
                    x,
                    y,
                    PALETTE_W,
                    height,
                    SWP_NOACTIVATE,
                );
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn query(&self) -> String {
        let edit_hwnd = self.state.borrow().edit_hwnd;
        read_edit_text(edit_hwnd)
    }

    pub fn hide(&self) {
        let (hwnd, was_visible) = {
            let mut st = self.state.borrow_mut();
            let v = st.visible;
            st.visible = false;
            (st.hwnd, v)
        };
        if was_visible && !hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn take_executed(&self) -> Option<PaletteItemKind> {
        self.state.borrow_mut().executed.take()
    }

    pub fn destroy(&self) {
        let (hwnd, edit_hwnd) = {
            let st = self.state.borrow();
            (st.hwnd, st.edit_hwnd)
        };
        PALETTE_EDIT_TO_POPUP.with(|m| {
            m.borrow_mut().remove(&(edit_hwnd.0 as isize));
        });
        if !hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

unsafe extern "system" fn palette_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            let popup_hwnd =
                PALETTE_EDIT_TO_POPUP.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
            if let Some(p_hwnd) = popup_hwnd {
                let st_opt = PALETTE_BY_HWND.with(|m| m.borrow().get(&(p_hwnd.0 as isize)).cloned());
                if let Some(st_rc) = st_opt {
                    if vk == VK_DOWN.0 as u32 {
                        let mut st = st_rc.borrow_mut();
                        let vis_len = st.items.len().min(PALETTE_MAX_ROWS);
                        if vis_len > 0 {
                            st.selected = (st.selected + 1) % vis_len;
                            unsafe {
                                let _ = InvalidateRect(Some(p_hwnd), None, false);
                            }
                        }
                        return LRESULT(0);
                    }
                    if vk == VK_UP.0 as u32 {
                        let mut st = st_rc.borrow_mut();
                        let vis_len = st.items.len().min(PALETTE_MAX_ROWS);
                        if vis_len > 0 {
                            st.selected = (st.selected + vis_len - 1) % vis_len;
                            unsafe {
                                let _ = InvalidateRect(Some(p_hwnd), None, false);
                            }
                        }
                        return LRESULT(0);
                    }
                    if vk == VK_RETURN.0 as u32 {
                        let owner_opt = {
                            let mut st = st_rc.borrow_mut();
                            let kind = st.items.get(st.selected).map(|i| i.kind.clone());
                            st.visible = false;
                            if let Some(k) = kind {
                                st.executed = Some(k);
                                Some(st.owner_hwnd)
                            } else {
                                None
                            }
                        };
                        unsafe {
                            let _ = ShowWindow(p_hwnd, SW_HIDE);
                            if let Some(owner) = owner_opt {
                                let _ = PostMessageW(
                                    Some(owner),
                                    WM_HAYABUSA_PALETTE_EXEC,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                        return LRESULT(0);
                    }
                    if vk == VK_ESCAPE.0 as u32
                        || (vk == b'K' as u32
                            && unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 })
                    {
                        st_rc.borrow_mut().visible = false;
                        unsafe {
                            let _ = ShowWindow(p_hwnd, SW_HIDE);
                        }
                        return LRESULT(0);
                    }
                    if vk == b'A' as u32
                        && unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 }
                    {
                        unsafe {
                            SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1isize)));
                        }
                        return LRESULT(0);
                    }
                }
            }
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            if ch == 13 || ch == 10 || ch == 27 || ch == 1 || ch == 11 {
                return LRESULT(0);
            }
        }
        _ => {}
    }
    let orig = PALETTE_ORIG_EDIT_PROC.with(|c| *c.borrow());
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn palette_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_opt = PALETTE_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => {
            let state_code = (wparam.0 & 0xFFFF) as u32;
            if state_code == WA_INACTIVE {
                if let Some(st_rc) = st_opt {
                    let other = HWND(lparam.0 as _);
                    let should_hide = st_rc
                        .try_borrow()
                        .map(|st| st.visible && other != st.hwnd && other != st.edit_hwnd)
                        .unwrap_or(false);
                    if should_hide {
                        st_rc.borrow_mut().visible = false;
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                }
            }
        }
        WM_CTLCOLOREDIT => {
            if let Some(st_rc) = st_opt {
                if let Ok(st) = st_rc.try_borrow() {
                    let p = Palette::for_mode(st.theme);
                    let hdc = HDC(wparam.0 as _);
                    unsafe {
                        SetTextColor(hdc, p.text);
                        SetBkColor(hdc, p.address_bg);
                    }
                    return LRESULT(st.edit_brush.0 as isize);
                }
            }
        }
        WM_COMMAND => {
            let notify_code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if notify_code == EN_CHANGE_CODE {
                if let Some(st_rc) = st_opt {
                    let owner_opt = st_rc
                        .try_borrow()
                        .ok()
                        .filter(|st| st.visible)
                        .map(|st| st.owner_hwnd);
                    if let Some(owner) = owner_opt {
                        unsafe {
                            let _ = PostMessageW(
                                Some(owner),
                                WM_HAYABUSA_PALETTE_QUERY,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                }
            }
        }
        WM_PAINT => {
            if let Some(st_rc) = st_opt {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                if let Ok(st) = st_rc.try_borrow() {
                    paint_palette(&st, hdc, w, h);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            if let Some(st_rc) = st_opt {
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut st = st_rc.borrow_mut();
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
                let vis_len = st.items.len().min(PALETTE_MAX_ROWS);
                let row = ((y - PALETTE_HEADER_H) / PALETTE_ROW_H).max(0) as usize;
                let new_hover = if y >= PALETTE_HEADER_H && row < vis_len {
                    Some(row)
                } else {
                    None
                };
                if new_hover != st.hovered {
                    st.hovered = new_hover;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if let Some(st_rc) = st_opt {
                let mut st = st_rc.borrow_mut();
                st.tracking = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if let Some(st_rc) = st_opt {
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let row = ((y - PALETTE_HEADER_H) / PALETTE_ROW_H).max(0) as usize;
                let owner_opt = {
                    let mut st = st_rc.borrow_mut();
                    let vis_len = st.items.len().min(PALETTE_MAX_ROWS);
                    if y >= PALETTE_HEADER_H && row < vis_len {
                        st.executed = Some(st.items[row].kind.clone());
                        st.visible = false;
                        Some(st.owner_hwnd)
                    } else {
                        None
                    }
                };
                if let Some(owner) = owner_opt {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        let _ = PostMessageW(
                            Some(owner),
                            WM_HAYABUSA_PALETTE_EXEC,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            if let Some(st_rc) = st_opt {
                let mut st = st_rc.borrow_mut();
                if !st.edit_brush.is_invalid() {
                    unsafe {
                        let _ = DeleteObject(st.edit_brush.into());
                    }
                    st.edit_brush = HBRUSH::default();
                }
            }
            PALETTE_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_palette(st: &PaletteState, hdc_screen: HDC, w: i32, h: i32) {
    let p = Palette::for_mode(st.theme);
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc_screen));
        let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let old_font = SelectObject(mem_dc, st.font_ui.into());
        SetBkMode(mem_dc, TRANSPARENT);

        fill_rect(mem_dc, Rect::new(0, 0, w, h), p.surface);
        draw_rect_border(mem_dc, Rect::new(0, 0, w, h), p.accent);

        // Search box frame
        let box_r = Rect::new(8, 6, w - 8, PALETTE_HEADER_H - 6);
        fill_rect(mem_dc, box_r, p.address_bg);
        draw_rect_border(mem_dc, box_r, p.border);

        if st.items.is_empty() {
            let empty_r = Rect::new(12, PALETTE_HEADER_H, w - 12, PALETTE_HEADER_H + PALETTE_ROW_H);
            draw_text(
                mem_dc,
                "一致するタブ・ブックマーク・履歴・コマンドがありません",
                empty_r,
                p.text_muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );
        } else {
            for (idx, item) in st.items.iter().take(PALETTE_MAX_ROWS).enumerate() {
                let y = PALETTE_HEADER_H + (idx as i32) * PALETTE_ROW_H;
                let row_r = Rect::new(4, y, w - 4, y + PALETTE_ROW_H);
                let is_sel = st.selected == idx;
                let is_hov = st.hovered == Some(idx);
                if is_sel || is_hov {
                    fill_rect(mem_dc, row_r, p.tab_active);
                }
                if is_sel {
                    fill_rect(mem_dc, Rect::new(4, y + 5, 7, y + PALETTE_ROW_H - 5), p.accent);
                }

                let badge_r = Rect::new(12, y + 6, 52, y + PALETTE_ROW_H - 6);
                let badge_color = match item.kind {
                    PaletteItemKind::Tab(_) => p.accent,
                    PaletteItemKind::Command(_) => p.shield_on,
                    PaletteItemKind::Bookmark(_) => p.lite_on,
                    PaletteItemKind::History(_) => p.text_muted,
                };
                draw_rect_border(mem_dc, badge_r, badge_color);
                SelectObject(mem_dc, st.font_small.into());
                draw_text(
                    mem_dc,
                    item.badge,
                    badge_r,
                    badge_color,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                SelectObject(mem_dc, st.font_ui.into());
                let sub_w = 190;
                let title_r = Rect::new(60, y, (w - sub_w - 16).max(120), y + PALETTE_ROW_H);
                draw_text(
                    mem_dc,
                    &item.title,
                    title_r,
                    p.text,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                let sub_r = Rect::new(title_r.right + 8, y, w - 12, y + PALETTE_ROW_H);
                if sub_r.width() > 40 {
                    SelectObject(mem_dc, st.font_small.into());
                    draw_text(
                        mem_dc,
                        &item.subtitle,
                        sub_r,
                        p.text_muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
            }
        }

        let _ = BitBlt(hdc_screen, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_font);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
    }
}

pub(super) fn read_edit_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buf = vec![0u16; (len + 1).max(1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..copied])
}

pub(super) unsafe fn fill_rect(hdc: HDC, r: Rect, color: COLORREF) {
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

pub(super) unsafe fn draw_rect_border(hdc: HDC, r: Rect, color: COLORREF) {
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

pub(super) unsafe fn draw_text(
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

// ============================================================================
// Kebab Menu Popup (⋮)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KebabAction {
    NewTab,
    NewWindow,
    NewPrivateWindow,
    ReopenClosedTab,
    ToggleLayout,
    ToggleTheme,
    FindInPage,
    CommandPalette,
    ToggleBookmarksBar,
    Bookmarks,
    ClearHistory,
    Translate,
    Companion,
    Userscripts,
    Extensions,
    Performance,
}

#[derive(Debug, Clone)]
pub enum MenuEntry {
    Item {
        action: KebabAction,
        label: String,
        shortcut: &'static str,
        highlight: bool,
    },
    Separator,
}

struct KebabMenuState {
    hwnd: HWND,
    owner_hwnd: HWND,
    entries: Vec<MenuEntry>,
    hovered: Option<usize>,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    executed: Option<KebabAction>,
}

#[derive(Clone)]
pub struct KebabMenuPopup {
    state: Rc<RefCell<KebabMenuState>>,
}

impl KebabMenuPopup {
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
                MENU_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER,
                0,
                0,
                MENU_W,
                120,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        let state = Rc::new(RefCell::new(KebabMenuState {
            hwnd,
            owner_hwnd,
            entries: Vec::new(),
            hovered: None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            executed: None,
        }));
        MENU_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });
        Self { state }
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    pub fn show(&self, anchor_client_rect: Rect, entries: Vec<MenuEntry>, theme: ThemeMode) {
        let (hwnd, owner_hwnd, total_h) = {
            let mut st = self.state.borrow_mut();
            st.entries = entries;
            st.hovered = None;
            st.theme = theme;
            st.visible = true;
            let body_h: i32 = st
                .entries
                .iter()
                .map(|e| match e {
                    MenuEntry::Item { .. } => MENU_ITEM_H,
                    MenuEntry::Separator => MENU_SEP_H,
                })
                .sum();
            (st.hwnd, st.owner_hwnd, body_h + 10)
        };

        let mut pt = POINT {
            x: anchor_client_rect.right - MENU_W,
            y: anchor_client_rect.bottom + 2,
        };
        unsafe {
            let _ = ClientToScreen(owner_hwnd, &mut pt);
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), pt.x, pt.y, MENU_W, total_h, SWP_SHOWWINDOW);
            let _ = SetFocus(Some(hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn hide(&self) {
        let (hwnd, was_visible) = {
            let mut st = self.state.borrow_mut();
            let v = st.visible;
            st.visible = false;
            st.hovered = None;
            (st.hwnd, v)
        };
        if was_visible && !hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn take_executed(&self) -> Option<KebabAction> {
        self.state.borrow_mut().executed.take()
    }

    pub fn destroy(&self) {
        let hwnd = self.state.borrow().hwnd;
        if !hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

fn menu_index_at_y(entries: &[MenuEntry], y: i32) -> Option<usize> {
    let mut cur_y = 5;
    for (idx, entry) in entries.iter().enumerate() {
        let h = match entry {
            MenuEntry::Item { .. } => MENU_ITEM_H,
            MenuEntry::Separator => MENU_SEP_H,
        };
        if y >= cur_y && y < cur_y + h {
            return match entry {
                MenuEntry::Item { .. } => Some(idx),
                MenuEntry::Separator => None,
            };
        }
        cur_y += h;
    }
    None
}

unsafe extern "system" fn menu_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_opt = MENU_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => {
            if ((wparam.0 & 0xFFFF) as u32) == WA_INACTIVE {
                if let Some(st_rc) = st_opt {
                    if let Ok(mut st) = st_rc.try_borrow_mut() {
                        if st.visible {
                            st.visible = false;
                            st.hovered = None;
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            }
                        }
                    }
                }
            }
        }
        WM_KEYDOWN => {
            if (wparam.0 as u32) == VK_ESCAPE.0 as u32 {
                if let Some(st_rc) = st_opt {
                    st_rc.borrow_mut().visible = false;
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
                return LRESULT(0);
            }
        }
        WM_PAINT => {
            if let Some(st_rc) = st_opt {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                if let Ok(st) = st_rc.try_borrow() {
                    paint_kebab_menu(&st, hdc, w, h);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            if let Some(st_rc) = st_opt {
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut st = st_rc.borrow_mut();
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
                let new_hover = menu_index_at_y(&st.entries, y);
                if new_hover != st.hovered {
                    st.hovered = new_hover;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            if let Some(st_rc) = st_opt {
                let mut st = st_rc.borrow_mut();
                st.tracking = false;
                if st.hovered.is_some() {
                    st.hovered = None;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if let Some(st_rc) = st_opt {
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let owner_opt = {
                    let mut st = st_rc.borrow_mut();
                    if let Some(idx) = menu_index_at_y(&st.entries, y) {
                        if let Some(MenuEntry::Item { action, .. }) = st.entries.get(idx) {
                            st.executed = Some(*action);
                            st.visible = false;
                            st.hovered = None;
                            Some(st.owner_hwnd)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some(owner) = owner_opt {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        let _ = PostMessageW(
                            Some(owner),
                            WM_HAYABUSA_MENU_EXEC,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            MENU_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_kebab_menu(st: &KebabMenuState, hdc_screen: HDC, w: i32, h: i32) {
    let p = Palette::for_mode(st.theme);
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc_screen));
        let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let old_font = SelectObject(mem_dc, st.font_ui.into());
        SetBkMode(mem_dc, TRANSPARENT);

        fill_rect(mem_dc, Rect::new(0, 0, w, h), p.surface);
        draw_rect_border(mem_dc, Rect::new(0, 0, w, h), p.border);

        let mut cur_y = 5;
        for (idx, entry) in st.entries.iter().enumerate() {
            match entry {
                MenuEntry::Separator => {
                    fill_rect(mem_dc, Rect::new(10, cur_y + 4, w - 10, cur_y + 5), p.border);
                    cur_y += MENU_SEP_H;
                }
                MenuEntry::Item {
                    label,
                    shortcut,
                    highlight,
                    ..
                } => {
                    let row_r = Rect::new(4, cur_y, w - 4, cur_y + MENU_ITEM_H);
                    if st.hovered == Some(idx) {
                        fill_rect(mem_dc, row_r, p.tab_active);
                    }
                    SelectObject(mem_dc, st.font_ui.into());
                    let label_color = if *highlight { p.lite_on } else { p.text };
                    let label_r = Rect::new(12, cur_y, w - 78, cur_y + MENU_ITEM_H);
                    draw_text(
                        mem_dc,
                        label,
                        label_r,
                        label_color,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    if !shortcut.is_empty() {
                        SelectObject(mem_dc, st.font_small.into());
                        let sc_r = Rect::new(w - 86, cur_y, w - 12, cur_y + MENU_ITEM_H);
                        draw_text(
                            mem_dc,
                            shortcut,
                            sc_r,
                            p.text_muted,
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    cur_y += MENU_ITEM_H;
                }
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
// Hayabusa Companion QR Code Dialog
// ============================================================================

struct QrDialogState {
    hwnd: HWND,
    owner_hwnd: HWND,
    url: String,
    modules: Vec<bool>,
    qr_width: usize,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
}

#[derive(Clone)]
pub struct QrDialogPopup {
    state: Rc<RefCell<QrDialogState>>,
}

impl QrDialogPopup {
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
                QR_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER,
                0,
                0,
                QR_W,
                QR_H,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        let state = Rc::new(RefCell::new(QrDialogState {
            hwnd,
            owner_hwnd,
            url: String::new(),
            modules: Vec::new(),
            qr_width: 0,
            visible: false,
            theme,
            font_ui,
            font_small,
        }));
        QR_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });
        Self { state }
    }

    pub fn show(&self, url: String, theme: ThemeMode) {
        let (modules, qr_width) = match qrcode::QrCode::new(url.as_bytes()) {
            Ok(code) => {
                let w = code.width();
                let mods = code
                    .to_colors()
                    .into_iter()
                    .map(|c| c == qrcode::Color::Dark)
                    .collect();
                (mods, w)
            }
            Err(_) => (Vec::new(), 0),
        };

        let (hwnd, owner_hwnd) = {
            let mut st = self.state.borrow_mut();
            st.url = url;
            st.modules = modules;
            st.qr_width = qr_width;
            st.theme = theme;
            st.visible = true;
            (st.hwnd, st.owner_hwnd)
        };

        let mut owner_rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(owner_hwnd, &mut owner_rc);
            let ow = (owner_rc.right - owner_rc.left).max(QR_W);
            let oh = (owner_rc.bottom - owner_rc.top).max(QR_H);
            let x = owner_rc.left + (ow - QR_W) / 2;
            let y = owner_rc.top + (oh - QR_H) / 2;
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), x, y, QR_W, QR_H, SWP_SHOWWINDOW);
            let _ = SetFocus(Some(hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn destroy(&self) {
        let hwnd = self.state.borrow().hwnd;
        if !hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

fn qr_stop_rect() -> Rect {
    Rect::new(16, QR_H - 48, 152, QR_H - 16)
}

fn qr_close_rect() -> Rect {
    Rect::new(168, QR_H - 48, QR_W - 16, QR_H - 16)
}

unsafe extern "system" fn qr_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let st_opt = QR_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_ACTIVATE => {
            if ((wparam.0 & 0xFFFF) as u32) == WA_INACTIVE {
                if let Some(st_rc) = st_opt {
                    if let Ok(mut st) = st_rc.try_borrow_mut() {
                        if st.visible {
                            st.visible = false;
                            unsafe {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            }
                        }
                    }
                }
            }
        }
        WM_KEYDOWN => {
            if (wparam.0 as u32) == VK_ESCAPE.0 as u32 {
                if let Some(st_rc) = st_opt {
                    st_rc.borrow_mut().visible = false;
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
                return LRESULT(0);
            }
        }
        WM_PAINT => {
            if let Some(st_rc) = st_opt {
                let mut ps = PAINTSTRUCT::default();
                let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
                let mut rc = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rc);
                }
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                if let Ok(st) = st_rc.try_borrow() {
                    paint_qr_dialog(&st, hdc, w, h);
                }
                unsafe {
                    let _ = EndPaint(hwnd, &ps);
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONDOWN => {
            if let Some(st_rc) = st_opt {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                if qr_stop_rect().contains(x, y) {
                    let owner = {
                        let mut st = st_rc.borrow_mut();
                        st.visible = false;
                        st.owner_hwnd
                    };
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        let _ = PostMessageW(
                            Some(owner),
                            WM_HAYABUSA_QR_STOP,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                } else if qr_close_rect().contains(x, y) {
                    st_rc.borrow_mut().visible = false;
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_NCDESTROY => {
            QR_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_qr_dialog(st: &QrDialogState, hdc_screen: HDC, w: i32, h: i32) {
    let p = Palette::for_mode(st.theme);
    unsafe {
        let mem_dc = CreateCompatibleDC(Some(hdc_screen));
        let bmp = CreateCompatibleBitmap(hdc_screen, w, h);
        let old_bmp = SelectObject(mem_dc, bmp.into());
        let old_font = SelectObject(mem_dc, st.font_ui.into());
        SetBkMode(mem_dc, TRANSPARENT);

        fill_rect(mem_dc, Rect::new(0, 0, w, h), p.surface);
        draw_rect_border(mem_dc, Rect::new(0, 0, w, h), p.accent);

        draw_text(
            mem_dc,
            "📱 Hayabusa Companion",
            Rect::new(16, 12, w - 16, 36),
            p.accent,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(mem_dc, st.font_small.into());
        draw_text(
            mem_dc,
            "スマホでQRを読むと左手リモコンになります",
            Rect::new(16, 36, w - 16, 56),
            p.text_muted,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        // White QR quiet-zone box
        let qr_box = Rect::new(50, 64, 270, 284);
        let white = COLORREF(0x00FF_FFFF);
        let black = COLORREF(0x0000_0000);
        fill_rect(mem_dc, qr_box, white);

        if st.qr_width > 0 && st.modules.len() == st.qr_width * st.qr_width {
            let pad = 12;
            let avail = (qr_box.width() - pad * 2).max(1);
            let cell = (avail / st.qr_width as i32).max(1);
            let total_px = cell * st.qr_width as i32;
            let ox = qr_box.left + (qr_box.width() - total_px) / 2;
            let oy = qr_box.top + (qr_box.width() - total_px) / 2;

            let brush_black = CreateSolidBrush(black);
            for row in 0..st.qr_width {
                for col in 0..st.qr_width {
                    if st.modules[row * st.qr_width + col] {
                        let mr = RECT {
                            left: ox + (col as i32) * cell,
                            top: oy + (row as i32) * cell,
                            right: ox + ((col + 1) as i32) * cell,
                            bottom: oy + ((row + 1) as i32) * cell,
                        };
                        FillRect(mem_dc, &mr, brush_black);
                    }
                }
            }
            let _ = DeleteObject(brush_black.into());
        }

        draw_text(
            mem_dc,
            &st.url,
            Rect::new(16, 294, w - 16, 326),
            p.text_muted,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        let stop_r = qr_stop_rect();
        fill_rect(mem_dc, stop_r, p.tab_active);
        draw_rect_border(mem_dc, stop_r, p.find_nomatch);
        draw_text(
            mem_dc,
            "連携を停止",
            stop_r,
            p.find_nomatch,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        let close_r = qr_close_rect();
        fill_rect(mem_dc, close_r, p.tab_active);
        draw_rect_border(mem_dc, close_r, p.border);
        draw_text(
            mem_dc,
            "バックグラウンド維持",
            close_r,
            p.text,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );

        let _ = BitBlt(hdc_screen, 0, 0, w, h, Some(mem_dc), 0, 0, SRCCOPY);
        SelectObject(mem_dc, old_font);
        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
    }
}

