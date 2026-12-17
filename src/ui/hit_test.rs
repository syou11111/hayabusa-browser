use crate::config::TabLayout;
use crate::ui::theme::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    Tab(usize),
    TabFreeze(usize),
    TabClose(usize),
    WindowFreeze,
    NewTab,
    Back,
    Forward,
    Reload,
    Bookmark,
    ZoomReset,
    Shield,
    Menu,
    FindPrev,
    FindNext,
    FindClose,
    DownloadAction,
    DownloadClose,
    BookmarkBarItem(usize),
    BookmarkBarManage,
    None,
}

#[derive(Debug, Clone)]
pub struct UiLayout {
    pub tab_rects: Vec<Rect>,
    pub tab_freeze_rects: Vec<Option<Rect>>,
    pub tab_close_rects: Vec<Rect>,
    pub window_freeze_rect: Rect,
    pub new_tab_rect: Rect,
    pub back_rect: Rect,
    pub forward_rect: Rect,
    pub reload_rect: Rect,
    pub address_box_rect: Rect,
    pub address_edit_rect: Rect,
    pub bookmark_rect: Rect,
    pub zoom_rect: Option<Rect>,
    pub shield_rect: Rect,
    pub menu_rect: Rect,
    pub progress_rect: Rect,
    pub bookmarks_bar_rect: Option<Rect>,
    pub bookmark_bar_item_rects: Vec<Rect>,
    pub bookmark_bar_manage_rect: Option<Rect>,
    pub find_bar_rect: Option<Rect>,
    pub find_box_rect: Option<Rect>,
    pub find_edit_rect: Option<Rect>,
    pub find_count_rect: Option<Rect>,
    pub find_prev_rect: Option<Rect>,
    pub find_next_rect: Option<Rect>,
    pub find_close_rect: Option<Rect>,
    pub download_bar_rect: Option<Rect>,
    pub download_action_rect: Option<Rect>,
    pub download_close_rect: Option<Rect>,
    pub webview_rect: Rect,
    pub sidebar_rect: Option<Rect>,
}

pub fn compute_layout(
    width: i32,
    height: i32,
    layout: TabLayout,
    tab_count: usize,
    scroll_offset: i32,
    show_zoom: bool,
    find_open: bool,
    download_bar_open: bool,
    bookmarks_bar_open: bool,
    bookmark_bar_count: usize,
) -> UiLayout {
    let w = width.max(360);
    let h = height.max(220);

    match layout {
        TabLayout::Horizontal => compute_horizontal(
            w,
            h,
            tab_count,
            show_zoom,
            find_open,
            download_bar_open,
            bookmarks_bar_open,
            bookmark_bar_count,
        ),
        TabLayout::Vertical => compute_vertical(
            w,
            h,
            tab_count,
            scroll_offset,
            show_zoom,
            find_open,
            download_bar_open,
            bookmarks_bar_open,
            bookmark_bar_count,
        ),
    }
}

fn compute_right_toolbar_controls(
    w: i32,
    btn_y1: i32,
    btn_y2: i32,
    show_zoom: bool,
    include_win_freeze: bool,
) -> (Rect, Option<Rect>, Rect, Option<Rect>, Rect, i32) {
    let menu_rect = Rect::new(w - 6 - BTN_SIZE, btn_y1, w - 6, btn_y2);
    let (win_freeze_opt, after_menu_left) = if include_win_freeze {
        let wr = Rect::new(menu_rect.left - 4 - BTN_SIZE, btn_y1, menu_rect.left - 4, btn_y2);
        (Some(wr), wr.left)
    } else {
        (None, menu_rect.left)
    };
    let shield_rect = Rect::new(
        after_menu_left - 6 - SHIELD_BTN_WIDTH,
        btn_y1,
        after_menu_left - 6,
        btn_y2,
    );
    let (zoom_rect, next_right) = if show_zoom {
        let zr = Rect::new(
            shield_rect.left - 6 - ZOOM_BTN_WIDTH,
            btn_y1,
            shield_rect.left - 6,
            btn_y2,
        );
        (Some(zr), zr.left)
    } else {
        (None, shield_rect.left)
    };
    let bookmark_rect = Rect::new(next_right - 6 - BTN_SIZE, btn_y1, next_right - 6, btn_y2);
    (
        menu_rect,
        win_freeze_opt,
        shield_rect,
        zoom_rect,
        bookmark_rect,
        bookmark_rect.left,
    )
}

fn compute_bookmarks_bar(
    left: i32,
    top: i32,
    right: i32,
    open: bool,
    item_count: usize,
) -> (Option<Rect>, Vec<Rect>, Option<Rect>, i32) {
    if !open {
        return (None, Vec::new(), None, top);
    }
    let bottom = top + BOOKMARKS_BAR_HEIGHT;
    let bar = Rect::new(left, top, right, bottom);
    let manage_w = 72;
    let manage_r = Rect::new(right - 8 - manage_w, top + 3, right - 8, bottom - 3);

    let mut rects = Vec::new();
    let max_x = manage_r.left - 8;
    let mut x = left + 8;
    let item_w = 124;
    for _ in 0..item_count {
        if x + 64 > max_x {
            break;
        }
        let r = Rect::new(x, top + 3, (x + item_w).min(max_x), bottom - 3);
        rects.push(r);
        x = r.right + 4;
    }
    (Some(bar), rects, Some(manage_r), bottom)
}

fn compute_find_bar(
    left: i32,
    top: i32,
    right: i32,
    find_open: bool,
) -> (
    Option<Rect>,
    Option<Rect>,
    Option<Rect>,
    Option<Rect>,
    Option<Rect>,
    Option<Rect>,
    Option<Rect>,
    i32,
) {
    if !find_open {
        return (None, None, None, None, None, None, None, top);
    }
    let bottom = top + FIND_BAR_HEIGHT;
    let bar = Rect::new(left, top, right, bottom);

    let close_r = Rect::new(right - 8 - 26, top + 4, right - 8, bottom - 4);
    let next_r = Rect::new(close_r.left - 4 - 26, top + 4, close_r.left - 4, bottom - 4);
    let prev_r = Rect::new(next_r.left - 2 - 26, top + 4, next_r.left - 2, bottom - 4);
    let count_r = Rect::new(
        prev_r.left - 6 - FIND_COUNT_WIDTH,
        top + 4,
        prev_r.left - 6,
        bottom - 4,
    );

    let box_left = left + 8;
    let box_right = (count_r.left - 6).max(box_left + 120);
    let box_r = Rect::new(box_left, top + 4, box_right, bottom - 4);
    let edit_r = Rect::new(box_r.left + 8, box_r.top + 4, box_r.right - 8, box_r.bottom - 4);

    (
        Some(bar),
        Some(box_r),
        Some(edit_r),
        Some(count_r),
        Some(prev_r),
        Some(next_r),
        Some(close_r),
        bottom,
    )
}

fn compute_download_bar(
    left: i32,
    h: i32,
    right: i32,
    open: bool,
) -> (Option<Rect>, Option<Rect>, Option<Rect>, i32) {
    if !open {
        return (None, None, None, h);
    }
    let top = (h - DOWNLOAD_BAR_HEIGHT).max(100);
    let bar = Rect::new(left, top, right, h);
    let close_r = Rect::new(right - 8 - 26, top + 4, right - 8, h - 4);
    let action_r = Rect::new(close_r.left - 6 - 96, top + 4, close_r.left - 6, h - 4);
    (Some(bar), Some(action_r), Some(close_r), top)
}

fn compute_horizontal(
    w: i32,
    h: i32,
    tab_count: usize,
    show_zoom: bool,
    find_open: bool,
    download_bar_open: bool,
    bookmarks_bar_open: bool,
    bookmark_bar_count: usize,
) -> UiLayout {
    let win_freeze_w = 58;
    let window_freeze_rect = Rect::new(w - 6 - win_freeze_w, 4, w - 6, TAB_BAR_HEIGHT - 4);
    let tabs_avail = (window_freeze_rect.left - NEW_TAB_BTN_WIDTH - 14).max(80);
    let tab_w = if tab_count == 0 {
        TAB_MAX_WIDTH
    } else {
        (tabs_avail / tab_count as i32).clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH)
    };

    let mut tab_rects = Vec::with_capacity(tab_count);
    let mut tab_freeze_rects = Vec::with_capacity(tab_count);
    let mut tab_close_rects = Vec::with_capacity(tab_count);
    let mut x = 6;
    let max_tabs_right = window_freeze_rect.left - NEW_TAB_BTN_WIDTH - 8;
    for _ in 0..tab_count {
        let r = Rect::new(x, 4, (x + tab_w).min(max_tabs_right), TAB_BAR_HEIGHT);
        let close_r = Rect::new(r.right - 20, r.top + 6, r.right - 4, r.top + 22);
        let freeze_r = if r.width() >= 76 {
            Some(Rect::new(close_r.left - 18, r.top + 6, close_r.left - 2, r.top + 22))
        } else {
            None
        };
        tab_rects.push(r);
        tab_freeze_rects.push(freeze_r);
        tab_close_rects.push(close_r);
        x = r.right + 2;
    }

    let new_tab_x = x.min(window_freeze_rect.left - NEW_TAB_BTN_WIDTH - 6);
    let new_tab_rect = Rect::new(
        new_tab_x,
        4,
        new_tab_x + NEW_TAB_BTN_WIDTH,
        TAB_BAR_HEIGHT - 4,
    );

    let tb_top = TAB_BAR_HEIGHT;
    let tb_bottom = tb_top + TOOLBAR_HEIGHT;
    let btn_y1 = tb_top + 4;
    let btn_y2 = tb_bottom - 4;

    let back_rect = Rect::new(6, btn_y1, 6 + BTN_SIZE, btn_y2);
    let forward_rect = Rect::new(back_rect.right + 2, btn_y1, back_rect.right + 2 + BTN_SIZE, btn_y2);
    let reload_rect = Rect::new(
        forward_rect.right + 2,
        btn_y1,
        forward_rect.right + 2 + BTN_SIZE,
        btn_y2,
    );

    let (menu_rect, _, shield_rect, zoom_rect, bookmark_rect, right_edge) =
        compute_right_toolbar_controls(w, btn_y1, btn_y2, show_zoom, false);

    let addr_left = reload_rect.right + 8;
    let addr_right = (right_edge - 8).max(addr_left + 80);
    let address_box_rect = Rect::new(addr_left, btn_y1, addr_right, btn_y2);
    let address_edit_rect = Rect::new(addr_left + 8, btn_y1 + 5, addr_right - 8, btn_y2 - 5);

    let progress_rect = Rect::new(0, tb_bottom, w, tb_bottom + PROGRESS_HEIGHT);
    let (bookmarks_bar_rect, bookmark_bar_item_rects, bookmark_bar_manage_rect, after_bm_top) =
        compute_bookmarks_bar(0, progress_rect.bottom, w, bookmarks_bar_open, bookmark_bar_count);
    let (
        find_bar_rect,
        find_box_rect,
        find_edit_rect,
        find_count_rect,
        find_prev_rect,
        find_next_rect,
        find_close_rect,
        wv_top,
    ) = compute_find_bar(0, after_bm_top, w, find_open);

    let (download_bar_rect, download_action_rect, download_close_rect, wv_bottom) =
        compute_download_bar(0, h, w, download_bar_open);

    let webview_rect = Rect::new(0, wv_top, w, wv_bottom);

    UiLayout {
        tab_rects,
        tab_freeze_rects,
        tab_close_rects,
        window_freeze_rect,
        new_tab_rect,
        back_rect,
        forward_rect,
        reload_rect,
        address_box_rect,
        address_edit_rect,
        bookmark_rect,
        zoom_rect,
        shield_rect,
        menu_rect,
        progress_rect,
        bookmarks_bar_rect,
        bookmark_bar_item_rects,
        bookmark_bar_manage_rect,
        find_bar_rect,
        find_box_rect,
        find_edit_rect,
        find_count_rect,
        find_prev_rect,
        find_next_rect,
        find_close_rect,
        download_bar_rect,
        download_action_rect,
        download_close_rect,
        webview_rect,
        sidebar_rect: None,
    }
}

fn compute_vertical(
    w: i32,
    h: i32,
    tab_count: usize,
    scroll_offset: i32,
    show_zoom: bool,
    find_open: bool,
    download_bar_open: bool,
    bookmarks_bar_open: bool,
    bookmark_bar_count: usize,
) -> UiLayout {
    let tb_top = 0;
    let tb_bottom = TOOLBAR_HEIGHT;
    let btn_y1 = tb_top + 4;
    let btn_y2 = tb_bottom - 4;

    let back_rect = Rect::new(6, btn_y1, 6 + BTN_SIZE, btn_y2);
    let forward_rect = Rect::new(back_rect.right + 2, btn_y1, back_rect.right + 2 + BTN_SIZE, btn_y2);
    let reload_rect = Rect::new(
        forward_rect.right + 2,
        btn_y1,
        forward_rect.right + 2 + BTN_SIZE,
        btn_y2,
    );

    let (menu_rect, win_freeze_opt, shield_rect, zoom_rect, bookmark_rect, right_edge) =
        compute_right_toolbar_controls(w, btn_y1, btn_y2, show_zoom, true);
    let window_freeze_rect = win_freeze_opt.unwrap_or(Rect::new(0, 0, 0, 0));

    let addr_left = reload_rect.right + 8;
    let addr_right = (right_edge - 8).max(addr_left + 80);
    let address_box_rect = Rect::new(addr_left, btn_y1, addr_right, btn_y2);
    let address_edit_rect = Rect::new(addr_left + 8, btn_y1 + 5, addr_right - 8, btn_y2 - 5);

    let progress_rect = Rect::new(0, tb_bottom, w, tb_bottom + PROGRESS_HEIGHT);
    let content_top = progress_rect.bottom;

    let sidebar_rect = Some(Rect::new(0, content_top, SIDEBAR_WIDTH, h));
    let new_tab_rect = Rect::new(
        6,
        content_top + 6,
        SIDEBAR_WIDTH - 6,
        content_top + 6 + SIDEBAR_NEW_TAB_HEIGHT,
    );

    let list_top = new_tab_rect.bottom + 6;
    let mut tab_rects = Vec::with_capacity(tab_count);
    let mut tab_freeze_rects = Vec::with_capacity(tab_count);
    let mut tab_close_rects = Vec::with_capacity(tab_count);
    for i in 0..tab_count {
        let y = list_top + (i as i32) * (TAB_ITEM_HEIGHT + 2) - scroll_offset;
        let r = Rect::new(6, y, SIDEBAR_WIDTH - 6, y + TAB_ITEM_HEIGHT);
        let close_r = Rect::new(r.right - 22, r.top + 6, r.right - 4, r.bottom - 6);
        let freeze_r = Some(Rect::new(close_r.left - 20, r.top + 6, close_r.left - 2, r.bottom - 6));
        tab_rects.push(r);
        tab_freeze_rects.push(freeze_r);
        tab_close_rects.push(close_r);
    }

    let (bookmarks_bar_rect, bookmark_bar_item_rects, bookmark_bar_manage_rect, after_bm_top) =
        compute_bookmarks_bar(
            SIDEBAR_WIDTH,
            content_top,
            w,
            bookmarks_bar_open,
            bookmark_bar_count,
        );

    let (
        find_bar_rect,
        find_box_rect,
        find_edit_rect,
        find_count_rect,
        find_prev_rect,
        find_next_rect,
        find_close_rect,
        wv_top,
    ) = compute_find_bar(SIDEBAR_WIDTH, after_bm_top, w, find_open);

    let (download_bar_rect, download_action_rect, download_close_rect, wv_bottom) =
        compute_download_bar(SIDEBAR_WIDTH, h, w, download_bar_open);

    let webview_rect = Rect::new(SIDEBAR_WIDTH, wv_top, w, wv_bottom);

    UiLayout {
        tab_rects,
        tab_freeze_rects,
        tab_close_rects,
        window_freeze_rect,
        new_tab_rect,
        back_rect,
        forward_rect,
        reload_rect,
        address_box_rect,
        address_edit_rect,
        bookmark_rect,
        zoom_rect,
        shield_rect,
        menu_rect,
        progress_rect,
        bookmarks_bar_rect,
        bookmark_bar_item_rects,
        bookmark_bar_manage_rect,
        find_bar_rect,
        find_box_rect,
        find_edit_rect,
        find_count_rect,
        find_prev_rect,
        find_next_rect,
        find_close_rect,
        download_bar_rect,
        download_action_rect,
        download_close_rect,
        webview_rect,
        sidebar_rect,
    }
}

pub fn hit_test(ui: &UiLayout, x: i32, y: i32) -> HitTarget {
    if ui.window_freeze_rect.contains(x, y) {
        return HitTarget::WindowFreeze;
    }
    if ui.new_tab_rect.contains(x, y) {
        return HitTarget::NewTab;
    }
    if ui.back_rect.contains(x, y) {
        return HitTarget::Back;
    }
    if ui.forward_rect.contains(x, y) {
        return HitTarget::Forward;
    }
    if ui.reload_rect.contains(x, y) {
        return HitTarget::Reload;
    }
    if ui.bookmark_rect.contains(x, y) {
        return HitTarget::Bookmark;
    }
    if let Some(zr) = ui.zoom_rect {
        if zr.contains(x, y) {
            return HitTarget::ZoomReset;
        }
    }
    if ui.shield_rect.contains(x, y) {
        return HitTarget::Shield;
    }
    if ui.menu_rect.contains(x, y) {
        return HitTarget::Menu;
    }
    if let Some(r) = ui.bookmark_bar_manage_rect {
        if r.contains(x, y) {
            return HitTarget::BookmarkBarManage;
        }
    }
    for (idx, r) in ui.bookmark_bar_item_rects.iter().enumerate() {
        if r.contains(x, y) {
            return HitTarget::BookmarkBarItem(idx);
        }
    }
    if let Some(r) = ui.find_prev_rect {
        if r.contains(x, y) {
            return HitTarget::FindPrev;
        }
    }
    if let Some(r) = ui.find_next_rect {
        if r.contains(x, y) {
            return HitTarget::FindNext;
        }
    }
    if let Some(r) = ui.find_close_rect {
        if r.contains(x, y) {
            return HitTarget::FindClose;
        }
    }
    if let Some(r) = ui.download_action_rect {
        if r.contains(x, y) {
            return HitTarget::DownloadAction;
        }
    }
    if let Some(r) = ui.download_close_rect {
        if r.contains(x, y) {
            return HitTarget::DownloadClose;
        }
    }

    let list_top = if ui.sidebar_rect.is_some() {
        ui.new_tab_rect.bottom
    } else {
        0
    };

    for (idx, (tab_r, close_r)) in ui
        .tab_rects
        .iter()
        .zip(ui.tab_close_rects.iter())
        .enumerate()
    {
        if y < list_top {
            continue;
        }
        if close_r.contains(x, y) {
            return HitTarget::TabClose(idx);
        }
        if let Some(fr) = ui.tab_freeze_rects.get(idx).and_then(|r| *r) {
            if fr.contains(x, y) {
                return HitTarget::TabFreeze(idx);
            }
        }
        if tab_r.contains(x, y) {
            return HitTarget::Tab(idx);
        }
    }

    HitTarget::None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_layout_positions_and_hits() {
        let ui = compute_layout(
            1200,
            800,
            TabLayout::Horizontal,
            3,
            0,
            false,
            false,
            false,
            false,
            0,
        );
        assert!(ui.sidebar_rect.is_none());
        assert!(ui.zoom_rect.is_none());
        assert!(ui.bookmarks_bar_rect.is_none());
        assert!(ui.find_bar_rect.is_none());
        assert!(ui.download_bar_rect.is_none());
        assert_eq!(ui.webview_rect.left, 0);
        assert_eq!(
            ui.webview_rect.top,
            TAB_BAR_HEIGHT + TOOLBAR_HEIGHT + PROGRESS_HEIGHT
        );
        assert_eq!(ui.webview_rect.bottom, 800);

        let t1 = ui.tab_rects[1];
        assert_eq!(hit_test(&ui, t1.left + 10, t1.top + 10), HitTarget::Tab(1));
        let c1 = ui.tab_close_rects[1];
        assert_eq!(
            hit_test(&ui, c1.left + 4, c1.top + 4),
            HitTarget::TabClose(1)
        );
        let f1 = ui.tab_freeze_rects[1].unwrap();
        assert_eq!(
            hit_test(&ui, f1.left + 4, f1.top + 4),
            HitTarget::TabFreeze(1)
        );
        assert_eq!(
            hit_test(
                &ui,
                ui.window_freeze_rect.left + 6,
                ui.window_freeze_rect.top + 6
            ),
            HitTarget::WindowFreeze
        );
        assert_eq!(
            hit_test(&ui, ui.bookmark_rect.left + 5, ui.bookmark_rect.top + 5),
            HitTarget::Bookmark
        );
        assert_eq!(
            hit_test(&ui, ui.shield_rect.left + 5, ui.shield_rect.top + 5),
            HitTarget::Shield
        );
        assert_eq!(
            hit_test(&ui, ui.menu_rect.left + 5, ui.menu_rect.top + 5),
            HitTarget::Menu
        );
    }

    #[test]
    fn vertical_layout_with_zoom_find_and_download_bar() {
        let ui = compute_layout(
            1200,
            800,
            TabLayout::Vertical,
            4,
            0,
            true,
            true,
            true,
            true,
            3,
        );
        assert!(ui.sidebar_rect.is_some());
        assert!(ui.zoom_rect.is_some());
        assert!(ui.bookmarks_bar_rect.is_some());
        assert_eq!(ui.bookmark_bar_item_rects.len(), 3);
        assert!(ui.find_bar_rect.is_some());
        assert!(ui.download_bar_rect.is_some());
        assert!(ui.find_count_rect.is_some());
        assert!(ui.find_box_rect.unwrap().right < ui.find_count_rect.unwrap().left);
        assert_eq!(ui.webview_rect.left, SIDEBAR_WIDTH);
        assert_eq!(
            ui.webview_rect.top,
            TOOLBAR_HEIGHT + PROGRESS_HEIGHT + BOOKMARKS_BAR_HEIGHT + FIND_BAR_HEIGHT
        );
        assert_eq!(ui.webview_rect.bottom, 800 - DOWNLOAD_BAR_HEIGHT);

        let b0 = ui.bookmark_bar_item_rects[0];
        assert_eq!(
            hit_test(&ui, b0.left + 8, b0.top + 8),
            HitTarget::BookmarkBarItem(0)
        );
        let bm_mgr = ui.bookmark_bar_manage_rect.unwrap();
        assert_eq!(
            hit_test(&ui, bm_mgr.left + 8, bm_mgr.top + 8),
            HitTarget::BookmarkBarManage
        );

        let dar = ui.download_action_rect.unwrap();
        assert_eq!(
            hit_test(&ui, dar.left + 5, dar.top + 5),
            HitTarget::DownloadAction
        );
        let dcr = ui.download_close_rect.unwrap();
        assert_eq!(
            hit_test(&ui, dcr.left + 5, dcr.top + 5),
            HitTarget::DownloadClose
        );
        let vf = ui.tab_freeze_rects[0].unwrap();
        assert_eq!(
            hit_test(&ui, vf.left + 4, vf.top + 4),
            HitTarget::TabFreeze(0)
        );
        assert_eq!(
            hit_test(
                &ui,
                ui.window_freeze_rect.left + 4,
                ui.window_freeze_rect.top + 4
            ),
            HitTarget::WindowFreeze
        );
    }
}
