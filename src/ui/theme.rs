use crate::config::ThemeMode;
use windows::Win32::Foundation::COLORREF;

pub const TAB_BAR_HEIGHT: i32 = 34;
pub const SIDEBAR_WIDTH: i32 = 210;
pub const TOOLBAR_HEIGHT: i32 = 38;
pub const PROGRESS_HEIGHT: i32 = 2;
pub const TAB_ITEM_HEIGHT: i32 = 32;
pub const TAB_MIN_WIDTH: i32 = 90;
pub const TAB_MAX_WIDTH: i32 = 210;
pub const BTN_SIZE: i32 = 30;
pub const SHIELD_BTN_WIDTH: i32 = 66;
pub const ZOOM_BTN_WIDTH: i32 = 44;
pub const FIND_BAR_HEIGHT: i32 = 34;
pub const BOOKMARKS_BAR_HEIGHT: i32 = 28;
pub const FIND_COUNT_WIDTH: i32 = 64;
pub const DOWNLOAD_BAR_HEIGHT: i32 = 34;
pub const NEW_TAB_BTN_WIDTH: i32 = 28;
pub const SIDEBAR_NEW_TAB_HEIGHT: i32 = 32;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF((r as u32) | ((g as u32) << 8) | ((b as u32) << 16))
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: COLORREF,
    pub surface: COLORREF,
    pub tab_active: COLORREF,
    pub tab_hover: COLORREF,
    pub address_bg: COLORREF,
    pub border: COLORREF,
    pub text: COLORREF,
    pub text_muted: COLORREF,
    pub accent: COLORREF,
    pub shield_on: COLORREF,
    pub shield_off: COLORREF,
    pub lite_on: COLORREF,
    pub find_nomatch: COLORREF,
    pub private_accent: COLORREF,
    pub dot_active: COLORREF,
    pub dot_suspended: COLORREF,
    pub dot_discarded: COLORREF,
}

impl Palette {
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self {
                bg: rgb(24, 24, 27),
                surface: rgb(32, 32, 37),
                tab_active: rgb(46, 46, 54),
                tab_hover: rgb(38, 38, 44),
                address_bg: rgb(20, 20, 24),
                border: rgb(56, 56, 64),
                text: rgb(238, 238, 242),
                text_muted: rgb(148, 148, 160),
                accent: rgb(56, 189, 248),
                shield_on: rgb(52, 211, 153),
                shield_off: rgb(130, 130, 140),
                lite_on: rgb(250, 204, 21),
                find_nomatch: rgb(248, 113, 113),
                private_accent: rgb(168, 85, 247),
                dot_active: rgb(52, 211, 153),
                dot_suspended: rgb(251, 191, 36),
                dot_discarded: rgb(110, 110, 122),
            },
            ThemeMode::Light => Self {
                bg: rgb(238, 240, 244),
                surface: rgb(250, 250, 252),
                tab_active: rgb(255, 255, 255),
                tab_hover: rgb(228, 232, 238),
                address_bg: rgb(255, 255, 255),
                border: rgb(210, 214, 222),
                text: rgb(24, 24, 28),
                text_muted: rgb(110, 114, 124),
                accent: rgb(14, 165, 233),
                shield_on: rgb(16, 185, 129),
                shield_off: rgb(156, 163, 175),
                lite_on: rgb(217, 119, 6),
                find_nomatch: rgb(220, 38, 38),
                private_accent: rgb(147, 51, 234),
                dot_active: rgb(16, 185, 129),
                dot_suspended: rgb(245, 158, 11),
                dot_discarded: rgb(180, 185, 195),
            },
        }
    }
}
