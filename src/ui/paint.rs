use crate::downloader::{DownloadStatus, format_bytes};
use crate::storage::BookmarkBarEntry;
use crate::tab_manager::TabLifecycle;
use crate::ui::hit_test::{HitTarget, Rect};
use crate::ui::theme::Palette;
use crate::ui::win32_helpers::{
    draw_button, draw_dot, draw_hline, draw_nav_button, draw_rect_border, draw_text, draw_vline,
    fill_rect,
};
use crate::ui::window::{BrowserWindow, adblock_badge_state, get_downloader};
use crate::config::TabLayout;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT,
    DT_SINGLELINE, DT_VCENTER, HDC, HFONT, SRCCOPY, SelectObject, SetBkMode, TRANSPARENT,
};

impl BrowserWindow {
    pub(crate) fn paint(
        &mut self,
        hdc_screen: HDC,
        width: i32,
        height: i32,
        font_ui: HFONT,
        font_small: HFONT,
    ) {
        let p = Palette::for_mode(self.theme);

        unsafe {
            if self.backbuf_dc.is_invalid() || self.backbuf_w != width || self.backbuf_h != height {
                self.release_backbuffer();
                let dc = CreateCompatibleDC(Some(hdc_screen));
                let bmp = CreateCompatibleBitmap(hdc_screen, width, height);
                let old_bmp = SelectObject(dc, bmp.into());
                SetBkMode(dc, TRANSPARENT);
                self.backbuf_dc = dc;
                self.backbuf_bmp = bmp;
                self.backbuf_old_bmp = old_bmp;
                self.backbuf_w = width;
                self.backbuf_h = height;
            }
            let ui = &self.cached_layout;
            let mem_dc = self.backbuf_dc;
            let old_font = SelectObject(mem_dc, font_ui.into());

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
                draw_text(
                    mem_dc,
                    &label,
                    text_r,
                    text_color,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );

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
                draw_text(
                    mem_dc,
                    "×",
                    close_r,
                    close_color,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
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
            draw_text(
                mem_dc,
                new_tab_label,
                ui.new_tab_rect,
                p.text,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );

            // Window freeze button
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
            let (can_back, can_fwd, is_loading, active_url, zoom_factor) = self
                .tabs
                .active_tab()
                .map(|t| {
                    (
                        t.can_go_back,
                        t.can_go_forward,
                        t.is_loading,
                        t.url.as_str(),
                        t.zoom_factor,
                    )
                })
                .unwrap_or((false, false, false, "", 1.0));

            draw_nav_button(
                mem_dc,
                ui.back_rect,
                "←",
                can_back,
                self.hover_target == HitTarget::Back,
                &p,
            );
            draw_nav_button(
                mem_dc,
                ui.forward_rect,
                "→",
                can_fwd,
                self.hover_target == HitTarget::Forward,
                &p,
            );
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
            let is_bookmarked = self.active_url_bookmarked;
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

            // Kebab menu button (⋮)
            let (_, lite_active) = adblock_badge_state(active_url);
            SelectObject(mem_dc, font_ui.into());
            draw_button(mem_dc, ui.menu_rect, "⋮", self.hover_target == HitTarget::Menu, &p);
            if lite_active {
                draw_dot(mem_dc, ui.menu_rect.right - 5, ui.menu_rect.top + 5, 2, p.lite_on);
            }

            // Progress bar
            if is_loading {
                fill_rect(
                    mem_dc,
                    ui.progress_rect,
                    if self.is_private { p.private_accent } else { p.accent },
                );
            } else {
                fill_rect(
                    mem_dc,
                    ui.progress_rect,
                    if self.is_private { p.private_accent } else { p.border },
                );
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
        }
    }
}
