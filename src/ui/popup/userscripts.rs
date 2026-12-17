use super::{
    USERSCRIPTS_CLASS, WM_HAYABUSA_USERSCRIPT_ACTION, draw_rect_border, draw_text,
    ensure_popup_classes, fill_rect,
};
use crate::config::ThemeMode;
use crate::ui::hit_test::Rect;
use crate::ui::theme::Palette;
use crate::userscript::UserscriptSummary;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC,
    DeleteObject, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, EndPaint,
    HDC, HFONT, InvalidateRect, PAINTSTRUCT, SRCCOPY, SelectObject,
    SetBkMode, TRANSPARENT,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowRect, HWND_TOP, PostMessageW,
    SW_HIDE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WS_BORDER,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_core::w;

thread_local! {
    static USERSCRIPTS_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<UserscriptsState>>>> = RefCell::new(HashMap::new());
}
// ============================================================================
// Userscripts Manager Popup (Ctrl+Shift+U / Kebab Menu)
// ============================================================================

const US_W: i32 = 480;
const US_HEADER_H: i32 = 64;
const US_ROW_H: i32 = 46;
const US_MAX_ROWS: usize = 9;

#[derive(Debug, Clone)]
pub enum UserscriptPopupAction {
    Toggle(String),
    Delete(String),
    OpenFolder,
    CreateSample,
    Reload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsHover {
    None,
    FolderBtn,
    SampleBtn,
    ReloadBtn,
    Row(usize),
    RowDelete(usize),
}

struct UserscriptsState {
    hwnd: HWND,
    owner_hwnd: HWND,
    items: Vec<UserscriptSummary>,
    scroll_offset: usize,
    hover: UsHover,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    pending_action: Option<UserscriptPopupAction>,
}

#[derive(Clone)]
pub struct UserscriptsPopup {
    state: Rc<RefCell<UserscriptsState>>,
}

impl UserscriptsPopup {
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
                USERSCRIPTS_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER,
                0,
                0,
                US_W,
                220,
                Some(owner_hwnd),
                None,
                Some(hinstance),
                None,
            )
            .unwrap_or_default()
        };
        let state = Rc::new(RefCell::new(UserscriptsState {
            hwnd,
            owner_hwnd,
            items: Vec::new(),
            scroll_offset: 0,
            hover: UsHover::None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            pending_action: None,
        }));
        USERSCRIPTS_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });
        Self { state }
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    pub fn show(&self, anchor_client_rect: Rect, items: Vec<UserscriptSummary>, theme: ThemeMode) {
        let (hwnd, owner_hwnd, total_h) = {
            let mut st = self.state.borrow_mut();
            st.items = items;
            st.scroll_offset = 0;
            st.hover = UsHover::None;
            st.theme = theme;
            st.visible = true;
            let rows = st.items.len().clamp(1, US_MAX_ROWS) as i32;
            (st.hwnd, st.owner_hwnd, US_HEADER_H + rows * US_ROW_H + 8)
        };
        let mut pt = POINT {
            x: (anchor_client_rect.right - US_W).max(8),
            y: anchor_client_rect.bottom + 2,
        };
        unsafe {
            let _ = ClientToScreen(owner_hwnd, &mut pt);
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), pt.x, pt.y, US_W, total_h, SWP_SHOWWINDOW);
            let _ = SetFocus(Some(hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn refresh(&self, items: Vec<UserscriptSummary>) {
        let (hwnd, visible, total_h) = {
            let mut st = self.state.borrow_mut();
            st.items = items;
            let max_scroll = st.items.len().saturating_sub(US_MAX_ROWS);
            if st.scroll_offset > max_scroll {
                st.scroll_offset = max_scroll;
            }
            let rows = st.items.len().clamp(1, US_MAX_ROWS) as i32;
            (st.hwnd, st.visible, US_HEADER_H + rows * US_ROW_H + 8)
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
                        US_W,
                        total_h,
                        SWP_SHOWWINDOW,
                    );
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn hide(&self) {
        let (hwnd, was_visible) = {
            let mut st = self.state.borrow_mut();
            let v = st.visible;
            st.visible = false;
            st.hover = UsHover::None;
            (st.hwnd, v)
        };
        if was_visible && !hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn take_action(&self) -> Option<UserscriptPopupAction> {
        self.state.borrow_mut().pending_action.take()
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

fn us_folder_rect() -> Rect {
    Rect::new(US_W - 236, 8, US_W - 162, 30)
}

fn us_sample_rect() -> Rect {
    Rect::new(US_W - 156, 8, US_W - 82, 30)
}

fn us_reload_rect() -> Rect {
    Rect::new(US_W - 76, 8, US_W - 10, 30)
}

fn us_delete_rect(row_top: i32) -> Rect {
    Rect::new(US_W - 34, row_top + 11, US_W - 10, row_top + US_ROW_H - 11)
}

fn us_hit_test(st: &UserscriptsState, x: i32, y: i32) -> UsHover {
    if us_folder_rect().contains(x, y) {
        return UsHover::FolderBtn;
    }
    if us_sample_rect().contains(x, y) {
        return UsHover::SampleBtn;
    }
    if us_reload_rect().contains(x, y) {
        return UsHover::ReloadBtn;
    }
    if st.items.is_empty() || y < US_HEADER_H {
        return UsHover::None;
    }
    let rel = ((y - US_HEADER_H) / US_ROW_H) as usize;
    if rel >= US_MAX_ROWS {
        return UsHover::None;
    }
    let idx = st.scroll_offset + rel;
    if idx < st.items.len() {
        let row_top = US_HEADER_H + (rel as i32) * US_ROW_H;
        if us_delete_rect(row_top).contains(x, y) {
            UsHover::RowDelete(idx)
        } else {
            UsHover::Row(idx)
        }
    } else {
        UsHover::None
    }
}

pub(super) unsafe extern "system" fn userscripts_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_opt = USERSCRIPTS_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
    let Some(state_rc) = state_opt else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            paint_userscripts(hdc, &state_rc.borrow());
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
                let hit = us_hit_test(&st, x, y);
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
                st.hover = UsHover::None;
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
                let max_scroll = st.items.len().saturating_sub(US_MAX_ROWS);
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
            let (owner, posted) = {
                let mut st = state_rc.borrow_mut();
                let action = match us_hit_test(&st, x, y) {
                    UsHover::FolderBtn => Some(UserscriptPopupAction::OpenFolder),
                    UsHover::SampleBtn => Some(UserscriptPopupAction::CreateSample),
                    UsHover::ReloadBtn => Some(UserscriptPopupAction::Reload),
                    UsHover::Row(idx) => st
                        .items
                        .get(idx)
                        .map(|s| UserscriptPopupAction::Toggle(s.id.clone())),
                    UsHover::RowDelete(idx) => st
                        .items
                        .get(idx)
                        .map(|s| UserscriptPopupAction::Delete(s.id.clone())),
                    UsHover::None => None,
                };
                if let Some(a) = action {
                    st.pending_action = Some(a);
                    (st.owner_hwnd, true)
                } else {
                    (st.owner_hwnd, false)
                }
            };
            if posted {
                unsafe {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_HAYABUSA_USERSCRIPT_ACTION,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                {
                    let mut st = state_rc.borrow_mut();
                    st.visible = false;
                }
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                return LRESULT(0);
            }
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let should_hide = {
                    let mut st = state_rc.borrow_mut();
                    let v = st.visible;
                    st.visible = false;
                    v
                };
                if should_hide {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
        }
        WM_NCDESTROY => {
            USERSCRIPTS_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_userscripts(hdc_screen: HDC, st: &UserscriptsState) {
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
        let hdr = format!("🧩 スクリプト ({enabled_cnt}/{})", st.items.len());
        draw_text(
            mem_dc,
            &hdr,
            Rect::new(12, 8, US_W - 242, 30),
            p.accent,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );

        SelectObject(mem_dc, st.font_small.into());
        for (r, lbl, active) in [
            (us_folder_rect(), "📂 フォルダ", st.hover == UsHover::FolderBtn),
            (us_sample_rect(), "+ サンプル", st.hover == UsHover::SampleBtn),
            (us_reload_rect(), "🔄 再読込", st.hover == UsHover::ReloadBtn),
        ] {
            fill_rect(mem_dc, r, if active { p.tab_hover } else { p.tab_active });
            draw_rect_border(mem_dc, r, p.border);
            draw_text(mem_dc, lbl, r, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }

        draw_text(
            mem_dc,
            "*.user.js をフォルダに配置して「再読込」 / 行クリックで ON・OFF 切替",
            Rect::new(12, 36, w - 12, US_HEADER_H - 4),
            p.text_muted,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
        );
        fill_rect(mem_dc, Rect::new(8, US_HEADER_H - 1, w - 8, US_HEADER_H), p.border);

        if st.items.is_empty() {
            SelectObject(mem_dc, st.font_ui.into());
            draw_text(
                mem_dc,
                "ユーザースクリプトがありません（「+ サンプル」で作成できます）",
                Rect::new(14, US_HEADER_H + 4, w - 14, US_HEADER_H + US_ROW_H),
                p.text_muted,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        } else {
            let end = (st.scroll_offset + US_MAX_ROWS).min(st.items.len());
            for (rel, idx) in (st.scroll_offset..end).enumerate() {
                let sc = &st.items[idx];
                let top = US_HEADER_H + (rel as i32) * US_ROW_H;
                let row_r = Rect::new(4, top + 2, w - 4, top + US_ROW_H - 2);
                if matches!(st.hover, UsHover::Row(i) | UsHover::RowDelete(i) if i == idx) {
                    fill_rect(mem_dc, row_r, p.tab_hover);
                }

                // ON/OFF badge
                let pill_r = Rect::new(12, top + 12, 50, top + US_ROW_H - 12);
                fill_rect(mem_dc, pill_r, p.tab_active);
                draw_rect_border(mem_dc, pill_r, if sc.enabled { p.shield_on } else { p.border });
                SelectObject(mem_dc, st.font_small.into());
                draw_text(
                    mem_dc,
                    if sc.enabled { "ON" } else { "OFF" },
                    pill_r,
                    if sc.enabled { p.shield_on } else { p.text_muted },
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );

                SelectObject(mem_dc, st.font_ui.into());
                let title = format!("{}  v{}", sc.name, sc.version);
                draw_text(
                    mem_dc,
                    &title,
                    Rect::new(60, top + 4, w - 42, top + 24),
                    if sc.enabled { p.text } else { p.text_muted },
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(mem_dc, st.font_small.into());
                let sub = if sc.description.is_empty() {
                    sc.match_preview.as_str()
                } else {
                    sc.description.as_str()
                };
                draw_text(
                    mem_dc,
                    sub,
                    Rect::new(60, top + 24, w - 42, top + US_ROW_H - 4),
                    p.text_muted,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

                let del_r = us_delete_rect(top);
                let del_hover = st.hover == UsHover::RowDelete(idx);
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

