use super::{
    BOOKMARKS_CLASS, WM_HAYABUSA_BOOKMARK_ACTION, draw_rect_border, draw_text,
    ensure_popup_classes, fill_rect, read_edit_text,
};
use crate::config::ThemeMode;
use crate::storage::{BookmarkEntry, parent_folder_path};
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
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_ESCAPE,
    VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL, ES_LEFT,
    GWLP_WNDPROC, GetClientRect, GetWindowRect, HMENU, HWND_TOP, MoveWindow, PostMessageW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW,
    SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WA_INACTIVE,
    WM_ACTIVATE, WM_CHAR, WM_CTLCOLOREDIT, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WNDPROC,
    WS_BORDER, WS_CHILD, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows_core::w;

const BM_W: i32 = 480;
const BM_HEADER_H: i32 = 66;
const BM_ROW_H: i32 = 42;
const BM_MAX_ROWS: usize = 10;

thread_local! {
    static BOOKMARKS_BY_HWND: RefCell<HashMap<isize, Rc<RefCell<BookmarksState>>>> = RefCell::new(HashMap::new());
    static BM_EDIT_TO_POPUP: RefCell<HashMap<isize, HWND>> = RefCell::new(HashMap::new());
    static BM_ORIG_EDIT_PROC: RefCell<WNDPROC> = const { RefCell::new(None) };
}
// ============================================================================
// File-Explorer Bookmarks Popup (Ctrl+Shift+O / Bookmarks Bar / Right-click ★)
// ============================================================================

#[derive(Debug, Clone)]
pub enum BookmarkPopupAction {
    OpenUrl { url: String, new_tab: bool },
    OpenFolder(String),
    CreateFolder { parent: String, name: String },
    DeleteFolder(String),
    DeleteBookmark(String),
    MoveBookmark { url: String, target_folder: String },
    AddCurrentTab { folder: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BmHover {
    None,
    UpBtn,
    NewFolderBtn,
    AddHereBtn,
    Row(usize),
    RowMove(usize),
    RowDelete(usize),
}

struct BookmarksState {
    hwnd: HWND,
    owner_hwnd: HWND,
    edit_hwnd: HWND,
    edit_brush: HBRUSH,
    current_folder: String,
    folders: Vec<(String, String)>, // (display_name, full_path)
    bookmarks: Vec<BookmarkEntry>,
    all_folders: Vec<String>,
    creating_folder: bool,
    moving_url: Option<String>,
    scroll_offset: usize,
    hover: BmHover,
    tracking: bool,
    visible: bool,
    theme: ThemeMode,
    font_ui: HFONT,
    font_small: HFONT,
    pending_action: Option<BookmarkPopupAction>,
}

impl BookmarksState {
    fn total_rows(&self) -> usize {
        if self.moving_url.is_some() {
            1 + self.all_folders.len() // "/" + all folders
        } else {
            self.folders.len() + self.bookmarks.len()
        }
    }
}

#[derive(Clone)]
pub struct BookmarksPopup {
    state: Rc<RefCell<BookmarksState>>,
}

impl BookmarksPopup {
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
                BOOKMARKS_CLASS,
                w!(""),
                WS_POPUP | WS_BORDER | WS_CLIPCHILDREN,
                0,
                0,
                BM_W,
                260,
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
                BM_W - 24,
                22,
                Some(hwnd),
                Some(HMENU(301 as _)),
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
                bm_edit_subclass_proc as *const () as isize,
            );
            BM_ORIG_EDIT_PROC.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.is_none() && prev != 0 {
                    *slot = Some(std::mem::transmute::<
                        isize,
                        unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                    >(prev));
                }
            });
            BM_EDIT_TO_POPUP.with(|m| {
                m.borrow_mut().insert(edit_hwnd.0 as isize, hwnd);
            });
        }

        let palette = Palette::for_mode(theme);
        let edit_brush = unsafe { CreateSolidBrush(palette.address_bg) };

        let state = Rc::new(RefCell::new(BookmarksState {
            hwnd,
            owner_hwnd,
            edit_hwnd,
            edit_brush,
            current_folder: String::new(),
            folders: Vec::new(),
            bookmarks: Vec::new(),
            all_folders: Vec::new(),
            creating_folder: false,
            moving_url: None,
            scroll_offset: 0,
            hover: BmHover::None,
            tracking: false,
            visible: false,
            theme,
            font_ui,
            font_small,
            pending_action: None,
        }));
        BOOKMARKS_BY_HWND.with(|m| {
            m.borrow_mut().insert(hwnd.0 as isize, state.clone());
        });
        Self { state }
    }

    pub fn is_visible(&self) -> bool {
        self.state.borrow().visible
    }

    pub fn current_folder(&self) -> String {
        self.state.borrow().current_folder.clone()
    }

    pub fn show(
        &self,
        anchor_client_rect: Rect,
        folder: String,
        folders: Vec<(String, String)>,
        bookmarks: Vec<BookmarkEntry>,
        all_folders: Vec<String>,
        theme: ThemeMode,
    ) {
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
            st.current_folder = folder;
            st.folders = folders;
            st.bookmarks = bookmarks;
            st.all_folders = all_folders;
            st.creating_folder = false;
            st.moving_url = None;
            st.scroll_offset = 0;
            st.hover = BmHover::None;
            st.visible = true;
            let visible_rows = st.total_rows().clamp(1, BM_MAX_ROWS) as i32;
            let h = BM_HEADER_H + visible_rows * BM_ROW_H + 8;
            (st.hwnd, st.edit_hwnd, st.owner_hwnd, h)
        };

        let mut pt = POINT {
            x: (anchor_client_rect.right - BM_W).max(8),
            y: anchor_client_rect.bottom + 2,
        };
        unsafe {
            let _ = ShowWindow(edit_hwnd, SW_HIDE);
            let _ = ClientToScreen(owner_hwnd, &mut pt);
            let _ = SetWindowPos(hwnd, Some(HWND_TOP), pt.x, pt.y, BM_W, total_h, SWP_SHOWWINDOW);
            let _ = SetFocus(Some(hwnd));
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn refresh_dir(
        &self,
        folder: String,
        folders: Vec<(String, String)>,
        bookmarks: Vec<BookmarkEntry>,
        all_folders: Vec<String>,
    ) {
        let (hwnd, edit_hwnd, visible, total_h) = {
            let mut st = self.state.borrow_mut();
            st.current_folder = folder;
            st.folders = folders;
            st.bookmarks = bookmarks;
            st.all_folders = all_folders;
            st.creating_folder = false;
            st.moving_url = None;
            let max_scroll = st.total_rows().saturating_sub(BM_MAX_ROWS);
            if st.scroll_offset > max_scroll {
                st.scroll_offset = max_scroll;
            }
            st.hover = BmHover::None;
            let visible_rows = st.total_rows().clamp(1, BM_MAX_ROWS) as i32;
            let h = BM_HEADER_H + visible_rows * BM_ROW_H + 8;
            (st.hwnd, st.edit_hwnd, st.visible, h)
        };
        if visible && !hwnd.is_invalid() {
            let mut wr = RECT::default();
            unsafe {
                let _ = ShowWindow(edit_hwnd, SW_HIDE);
                if GetWindowRect(hwnd, &mut wr).is_ok() {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        wr.left,
                        wr.top,
                        BM_W,
                        total_h,
                        SWP_SHOWWINDOW,
                    );
                }
                let _ = SetFocus(Some(hwnd));
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    pub fn hide(&self) {
        let (hwnd, edit_hwnd, was_visible) = {
            let mut st = self.state.borrow_mut();
            let v = st.visible;
            st.visible = false;
            st.creating_folder = false;
            st.moving_url = None;
            st.hover = BmHover::None;
            (st.hwnd, st.edit_hwnd, v)
        };
        if was_visible && !hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(edit_hwnd, SW_HIDE);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn take_action(&self) -> Option<BookmarkPopupAction> {
        self.state.borrow_mut().pending_action.take()
    }

    pub fn destroy(&self) {
        let (hwnd, edit_hwnd, brush) = {
            let st = self.state.borrow();
            (st.hwnd, st.edit_hwnd, st.edit_brush)
        };
        BM_EDIT_TO_POPUP.with(|m| {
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

fn bm_up_rect() -> Rect {
    Rect::new(BM_W - 210, 8, BM_W - 154, 30)
}

fn bm_new_folder_rect() -> Rect {
    Rect::new(BM_W - 148, 8, BM_W - 80, 30)
}

fn bm_add_here_rect() -> Rect {
    Rect::new(BM_W - 74, 8, BM_W - 10, 30)
}

fn bm_delete_rect(row_top: i32) -> Rect {
    Rect::new(BM_W - 34, row_top + 9, BM_W - 10, row_top + BM_ROW_H - 9)
}

fn bm_move_rect(row_top: i32) -> Rect {
    Rect::new(BM_W - 62, row_top + 9, BM_W - 38, row_top + BM_ROW_H - 9)
}

fn bm_hit_test(st: &BookmarksState, x: i32, y: i32) -> BmHover {
    if st.moving_url.is_none() {
        if !st.current_folder.is_empty() && bm_up_rect().contains(x, y) {
            return BmHover::UpBtn;
        }
        if bm_new_folder_rect().contains(x, y) {
            return BmHover::NewFolderBtn;
        }
        if bm_add_here_rect().contains(x, y) {
            return BmHover::AddHereBtn;
        }
    }
    let total = st.total_rows();
    if total == 0 || y < BM_HEADER_H {
        return BmHover::None;
    }
    let rel = ((y - BM_HEADER_H) / BM_ROW_H) as usize;
    if rel >= BM_MAX_ROWS {
        return BmHover::None;
    }
    let idx = st.scroll_offset + rel;
    if idx >= total {
        return BmHover::None;
    }
    let row_top = BM_HEADER_H + (rel as i32) * BM_ROW_H;
    if st.moving_url.is_none() {
        if bm_delete_rect(row_top).contains(x, y) {
            return BmHover::RowDelete(idx);
        }
        if idx >= st.folders.len() && bm_move_rect(row_top).contains(x, y) {
            return BmHover::RowMove(idx);
        }
    }
    BmHover::Row(idx)
}

unsafe extern "system" fn bm_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_RETURN.0 || vk == VK_ESCAPE.0 {
                let popup_opt = BM_EDIT_TO_POPUP.with(|m| m.borrow().get(&(hwnd.0 as isize)).copied());
                if let Some(popup_hwnd) = popup_opt {
                    if let Some(state_rc) =
                        BOOKMARKS_BY_HWND.with(|m| m.borrow().get(&(popup_hwnd.0 as isize)).cloned())
                    {
                        if vk == VK_RETURN.0 {
                            let name = read_edit_text(hwnd).trim().to_string();
                            let (owner, submitted) = {
                                let mut st = state_rc.borrow_mut();
                                st.creating_folder = false;
                                if !name.is_empty() {
                                    st.pending_action = Some(BookmarkPopupAction::CreateFolder {
                                        parent: st.current_folder.clone(),
                                        name,
                                    });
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
                                        WM_HAYABUSA_BOOKMARK_ACTION,
                                        WPARAM(0),
                                        LPARAM(0),
                                    );
                                }
                            }
                        } else {
                            {
                                let mut st = state_rc.borrow_mut();
                                st.creating_folder = false;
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
    let orig = BM_ORIG_EDIT_PROC.with(|c| *c.borrow());
    unsafe { CallWindowProcW(orig, hwnd, msg, wparam, lparam) }
}

pub(super) unsafe extern "system" fn bookmarks_window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_opt = BOOKMARKS_BY_HWND.with(|m| m.borrow().get(&(hwnd.0 as isize)).cloned());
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
            paint_bookmarks(hdc, &state_rc.borrow());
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
                let hit = bm_hit_test(&st, x, y);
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
                st.hover = BmHover::None;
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
                let max_scroll = st.total_rows().saturating_sub(BM_MAX_ROWS);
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
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };

            let (owner, edit_hwnd, open_edit, hide_popup, post_action, repaint_only) = {
                let mut st = state_rc.borrow_mut();
                let hit = bm_hit_test(&st, x, y);
                let owner = st.owner_hwnd;
                let edit_hwnd = st.edit_hwnd;
                let mut open_edit = false;
                let mut hide_popup = false;
                let mut post_action = false;
                let mut repaint_only = false;

                if let Some(moving_url) = st.moving_url.clone() {
                    if let BmHover::Row(idx) = hit {
                        let target = if idx == 0 {
                            String::new()
                        } else {
                            st.all_folders.get(idx - 1).cloned().unwrap_or_default()
                        };
                        st.moving_url = None;
                        st.pending_action = Some(BookmarkPopupAction::MoveBookmark {
                            url: moving_url,
                            target_folder: target,
                        });
                        post_action = true;
                    } else {
                        st.moving_url = None;
                        repaint_only = true;
                    }
                } else {
                    match hit {
                        BmHover::UpBtn => {
                            let parent = parent_folder_path(&st.current_folder);
                            st.pending_action = Some(BookmarkPopupAction::OpenFolder(parent));
                            post_action = true;
                        }
                        BmHover::NewFolderBtn => {
                            st.creating_folder = !st.creating_folder;
                            open_edit = st.creating_folder;
                            repaint_only = true;
                        }
                        BmHover::AddHereBtn => {
                            let folder = st.current_folder.clone();
                            st.pending_action = Some(BookmarkPopupAction::AddCurrentTab { folder });
                            post_action = true;
                        }
                        BmHover::RowDelete(idx) => {
                            if idx < st.folders.len() {
                                let path = st.folders[idx].1.clone();
                                st.pending_action = Some(BookmarkPopupAction::DeleteFolder(path));
                                post_action = true;
                            } else if let Some(bm) = st.bookmarks.get(idx - st.folders.len()) {
                                st.pending_action =
                                    Some(BookmarkPopupAction::DeleteBookmark(bm.url.clone()));
                                post_action = true;
                            }
                        }
                        BmHover::RowMove(idx) => {
                            if let Some(bm) = st.bookmarks.get(idx.saturating_sub(st.folders.len())) {
                                st.moving_url = Some(bm.url.clone());
                                st.scroll_offset = 0;
                                st.hover = BmHover::None;
                                repaint_only = true;
                            }
                        }
                        BmHover::Row(idx) => {
                            if idx < st.folders.len() {
                                let path = st.folders[idx].1.clone();
                                st.pending_action = Some(BookmarkPopupAction::OpenFolder(path));
                                post_action = true;
                            } else if let Some(bm) = st.bookmarks.get(idx - st.folders.len()) {
                                st.pending_action = Some(BookmarkPopupAction::OpenUrl {
                                    url: bm.url.clone(),
                                    new_tab: ctrl,
                                });
                                st.visible = false;
                                hide_popup = true;
                                post_action = true;
                            }
                        }
                        BmHover::None => {}
                    }
                }
                (owner, edit_hwnd, open_edit, hide_popup, post_action, repaint_only)
            };

            if open_edit {
                unsafe {
                    let _ = SetWindowTextW(edit_hwnd, w!(""));
                    let _ = MoveWindow(edit_hwnd, 12, 38, BM_W - 24, 22, true);
                    let _ = ShowWindow(edit_hwnd, SW_SHOW);
                    let _ = SetFocus(Some(edit_hwnd));
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            } else if repaint_only {
                let total_h = {
                    let st = state_rc.borrow();
                    let rows = st.total_rows().clamp(1, BM_MAX_ROWS) as i32;
                    BM_HEADER_H + rows * BM_ROW_H + 8
                };
                let mut wr = RECT::default();
                unsafe {
                    let _ = ShowWindow(edit_hwnd, SW_HIDE);
                    if GetWindowRect(hwnd, &mut wr).is_ok() {
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOP),
                            wr.left,
                            wr.top,
                            BM_W,
                            total_h,
                            SWP_SHOWWINDOW,
                        );
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            if hide_popup {
                unsafe {
                    let _ = ShowWindow(edit_hwnd, SW_HIDE);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            if post_action {
                unsafe {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_HAYABUSA_BOOKMARK_ACTION,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_MBUTTONDOWN => {
            let x = (lparam.0 as u32 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 as u32 >> 16) & 0xFFFF) as i16 as i32;
            let (owner, edit_hwnd, opened) = {
                let mut st = state_rc.borrow_mut();
                if st.moving_url.is_none() {
                    if let BmHover::Row(idx) = bm_hit_test(&st, x, y) {
                        if idx >= st.folders.len() {
                            if let Some(bm) = st.bookmarks.get(idx - st.folders.len()) {
                                st.pending_action = Some(BookmarkPopupAction::OpenUrl {
                                    url: bm.url.clone(),
                                    new_tab: true,
                                });
                                st.visible = false;
                                (st.owner_hwnd, st.edit_hwnd, true)
                            } else {
                                (st.owner_hwnd, st.edit_hwnd, false)
                            }
                        } else {
                            (st.owner_hwnd, st.edit_hwnd, false)
                        }
                    } else {
                        (st.owner_hwnd, st.edit_hwnd, false)
                    }
                } else {
                    (st.owner_hwnd, st.edit_hwnd, false)
                }
            };
            if opened {
                unsafe {
                    let _ = ShowWindow(edit_hwnd, SW_HIDE);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    let _ = PostMessageW(
                        Some(owner),
                        WM_HAYABUSA_BOOKMARK_ACTION,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if wparam.0 as u16 == VK_ESCAPE.0 {
                let (was_moving, edit_hwnd) = {
                    let mut st = state_rc.borrow_mut();
                    if st.moving_url.is_some() {
                        st.moving_url = None;
                        st.scroll_offset = 0;
                        (true, st.edit_hwnd)
                    } else {
                        st.visible = false;
                        st.creating_folder = false;
                        (false, st.edit_hwnd)
                    }
                };
                if was_moving {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                } else {
                    unsafe {
                        let _ = ShowWindow(edit_hwnd, SW_HIDE);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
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
                    st.creating_folder = false;
                    st.moving_url = None;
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
            BOOKMARKS_BY_HWND.with(|m| {
                m.borrow_mut().remove(&(hwnd.0 as isize));
            });
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint_bookmarks(hdc_screen: HDC, st: &BookmarksState) {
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

        if st.moving_url.is_some() {
            draw_text(
                mem_dc,
                "↪ 移動先フォルダを選択",
                Rect::new(14, 8, w - 14, 32),
                p.accent,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
            SelectObject(mem_dc, st.font_small.into());
            draw_text(
                mem_dc,
                "移動先のフォルダをクリックしてください（Esc でキャンセル）",
                Rect::new(14, 34, w - 14, BM_HEADER_H - 4),
                p.text_muted,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        } else {
            let path_label = if st.current_folder.is_empty() {
                "📂 /".to_string()
            } else {
                format!("📂 /{}", st.current_folder)
            };
            draw_text(
                mem_dc,
                &path_label,
                Rect::new(12, 8, BM_W - 216, 30),
                p.accent,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );

            SelectObject(mem_dc, st.font_small.into());
            if !st.current_folder.is_empty() {
                let up_r = bm_up_rect();
                fill_rect(
                    mem_dc,
                    up_r,
                    if st.hover == BmHover::UpBtn { p.tab_hover } else { p.tab_active },
                );
                draw_rect_border(mem_dc, up_r, p.border);
                draw_text(mem_dc, "⬆ 上へ", up_r, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            }

            let nf_r = bm_new_folder_rect();
            fill_rect(
                mem_dc,
                nf_r,
                if st.creating_folder || st.hover == BmHover::NewFolderBtn {
                    p.tab_hover
                } else {
                    p.tab_active
                },
            );
            draw_rect_border(mem_dc, nf_r, if st.creating_folder { p.accent } else { p.border });
            draw_text(mem_dc, "+📁 新規", nf_r, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let add_r = bm_add_here_rect();
            fill_rect(
                mem_dc,
                add_r,
                if st.hover == BmHover::AddHereBtn { p.tab_hover } else { p.tab_active },
            );
            draw_rect_border(mem_dc, add_r, p.border);
            draw_text(mem_dc, "+★ 追加", add_r, p.accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            if st.creating_folder {
                draw_rect_border(mem_dc, Rect::new(10, 36, w - 10, 62), p.accent);
            } else {
                draw_text(
                    mem_dc,
                    "フォルダ: 開く  /  ブックマーク: 開く・中クリック新タブ・↪移動・×削除",
                    Rect::new(12, 36, w - 12, BM_HEADER_H - 4),
                    p.text_muted,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
        }
        fill_rect(mem_dc, Rect::new(8, BM_HEADER_H - 1, w - 8, BM_HEADER_H), p.border);

        let total = st.total_rows();
        if total == 0 {
            SelectObject(mem_dc, st.font_ui.into());
            draw_text(
                mem_dc,
                "このフォルダは空です（+★ 追加 または +📁 新規）",
                Rect::new(14, BM_HEADER_H + 4, w - 14, BM_HEADER_H + BM_ROW_H),
                p.text_muted,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
            );
        } else if st.moving_url.is_some() {
            let end = (st.scroll_offset + BM_MAX_ROWS).min(total);
            for (rel, idx) in (st.scroll_offset..end).enumerate() {
                let top = BM_HEADER_H + (rel as i32) * BM_ROW_H;
                let row_r = Rect::new(4, top + 2, w - 4, top + BM_ROW_H - 2);
                if st.hover == BmHover::Row(idx) {
                    fill_rect(mem_dc, row_r, p.tab_hover);
                }
                let label = if idx == 0 {
                    "📂 / （ルート・ブックマークバー）".to_string()
                } else {
                    format!("📁 /{}", st.all_folders[idx - 1])
                };
                SelectObject(mem_dc, st.font_ui.into());
                draw_text(
                    mem_dc,
                    &label,
                    Rect::new(14, top + 2, w - 14, top + BM_ROW_H - 2),
                    p.text,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
        } else {
            let end = (st.scroll_offset + BM_MAX_ROWS).min(total);
            for (rel, idx) in (st.scroll_offset..end).enumerate() {
                let top = BM_HEADER_H + (rel as i32) * BM_ROW_H;
                let row_r = Rect::new(4, top + 2, w - 4, top + BM_ROW_H - 2);
                let is_row_hover = matches!(
                    st.hover,
                    BmHover::Row(i) | BmHover::RowMove(i) | BmHover::RowDelete(i) if i == idx
                );
                if is_row_hover {
                    fill_rect(mem_dc, row_r, p.tab_hover);
                }

                if idx < st.folders.len() {
                    let (name, _) = &st.folders[idx];
                    SelectObject(mem_dc, st.font_ui.into());
                    let label = format!("📁 {name}");
                    draw_text(
                        mem_dc,
                        &label,
                        Rect::new(14, top + 2, w - 64, top + BM_ROW_H - 2),
                        p.text,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    draw_text(
                        mem_dc,
                        "›",
                        Rect::new(w - 58, top + 2, w - 38, top + BM_ROW_H - 2),
                        p.text_muted,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                } else {
                    let item = &st.bookmarks[idx - st.folders.len()];
                    SelectObject(mem_dc, st.font_ui.into());
                    let title = if item.title.is_empty() {
                        item.url.as_str()
                    } else {
                        item.title.as_str()
                    };
                    let title_label = format!("★ {title}");
                    draw_text(
                        mem_dc,
                        &title_label,
                        Rect::new(14, top + 4, w - 68, top + 22),
                        p.text,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                    SelectObject(mem_dc, st.font_small.into());
                    draw_text(
                        mem_dc,
                        &item.url,
                        Rect::new(14, top + 22, w - 68, top + BM_ROW_H - 4),
                        p.text_muted,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );

                    // Move button ↪
                    let mv_r = bm_move_rect(top);
                    if st.hover == BmHover::RowMove(idx) {
                        fill_rect(mem_dc, mv_r, p.tab_active);
                        draw_rect_border(mem_dc, mv_r, p.accent);
                    }
                    SelectObject(mem_dc, st.font_ui.into());
                    draw_text(
                        mem_dc,
                        "↪",
                        mv_r,
                        if st.hover == BmHover::RowMove(idx) {
                            p.accent
                        } else {
                            p.text_muted
                        },
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                    );
                }

                // Delete button ×
                let del_r = bm_delete_rect(top);
                if st.hover == BmHover::RowDelete(idx) {
                    fill_rect(mem_dc, del_r, p.tab_active);
                    draw_rect_border(mem_dc, del_r, p.find_nomatch);
                }
                SelectObject(mem_dc, st.font_ui.into());
                draw_text(
                    mem_dc,
                    "×",
                    del_r,
                    if st.hover == BmHover::RowDelete(idx) {
                        p.find_nomatch
                    } else {
                        p.text_muted
                    },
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

