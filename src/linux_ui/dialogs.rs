use crate::companion::CompanionServer;
use crate::palette::{PaletteItem, PaletteItemKind, build_palette_items};
use crate::storage::{Storage, normalize_folder_path, parent_folder_path};
use crate::tab_manager::TabMeta;
use crate::userscript::UserscriptManager;
use gtk::prelude::*;
use qrcode::QrCode;
use qrcode::types::Color;
use std::cell::RefCell;
use std::rc::Rc;

pub fn show_info_bar_dialog(parent: &gtk::Window, title: &str, message: &str) {
    let dialog = gtk::MessageDialog::new(
        Some(parent),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Info,
        gtk::ButtonsType::Ok,
        message,
    );
    dialog.set_title(title);
    dialog.connect_response(|d, _| d.close());
    dialog.show_all();
}

pub fn show_command_palette<F>(
    parent: &gtk::Window,
    tabs: &[TabMeta],
    storage: &Storage,
    on_select: F,
) where
    F: Fn(PaletteItemKind) + 'static,
{
    let dialog = gtk::Window::new(gtk::WindowType::Toplevel);
    dialog.set_title("コマンドパレット (Ctrl+K)");
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.set_default_size(560, 420);
    dialog.set_position(gtk::WindowPosition::CenterOnParent);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
    vbox.set_margin_top(10);
    vbox.set_margin_bottom(10);
    vbox.set_margin_start(10);
    vbox.set_margin_end(10);

    let entry = gtk::Entry::new();
    entry.set_placeholder_text(Some("タブ・ブックマーク・履歴・コマンドを検索..."));
    vbox.pack_start(&entry, false, false, 0);

    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_vexpand(true);
    let listbox = gtk::ListBox::new();
    scroll.add(&listbox);
    vbox.pack_start(&scroll, true, true, 0);
    dialog.add(&vbox);

    let tabs_owned: Vec<TabMeta> = tabs.to_vec();
    let storage_c = storage.clone();
    let items_ref: Rc<RefCell<Vec<PaletteItem>>> = Rc::new(RefCell::new(Vec::new()));

    let populate = {
        let listbox = listbox.clone();
        let items_ref = items_ref.clone();
        let tabs_owned = tabs_owned.clone();
        let storage_c = storage_c.clone();
        move |query: &str| {
            for child in listbox.children() {
                listbox.remove(&child);
            }
            let items = build_palette_items(query, &tabs_owned, &storage_c, 25);
            for item in &items {
                let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                row_box.set_margin_top(4);
                row_box.set_margin_bottom(4);
                row_box.set_margin_start(6);
                row_box.set_margin_end(6);
                let badge = gtk::Label::new(Some(&format!("[{}]", item.badge)));
                badge.style_context().add_class("hb-dim");
                let title = gtk::Label::new(Some(&item.title));
                title.set_xalign(0.0);
                title.set_ellipsize(gtk::pango::EllipsizeMode::End);
                title.set_hexpand(true);
                let sub = gtk::Label::new(Some(&item.subtitle));
                sub.style_context().add_class("hb-dim");
                sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
                sub.set_max_width_chars(24);
                row_box.pack_start(&badge, false, false, 0);
                row_box.pack_start(&title, true, true, 0);
                row_box.pack_end(&sub, false, false, 0);
                listbox.add(&row_box);
            }
            *items_ref.borrow_mut() = items;
            listbox.show_all();
            if let Some(first) = listbox.row_at_index(0) {
                listbox.select_row(Some(&first));
            }
        }
    };

    populate("");
    let populate_c = populate.clone();
    entry.connect_changed(move |e| {
        populate_c(&e.text());
    });

    let on_select = Rc::new(on_select);
    {
        let items_ref = items_ref.clone();
        let on_select = on_select.clone();
        let dialog_c = dialog.clone();
        listbox.connect_row_activated(move |_, row| {
            let idx = row.index();
            if idx >= 0 {
                if let Some(item) = items_ref.borrow().get(idx as usize).cloned() {
                    dialog_c.close();
                    on_select(item.kind);
                }
            }
        });
    }

    {
        let listbox_c = listbox.clone();
        let items_ref = items_ref.clone();
        let on_select = on_select.clone();
        let dialog_c = dialog.clone();
        entry.connect_activate(move |_| {
            let idx = listbox_c.selected_row().map(|r| r.index()).unwrap_or(0);
            if idx >= 0 {
                if let Some(item) = items_ref.borrow().get(idx as usize).cloned() {
                    dialog_c.close();
                    on_select(item.kind);
                }
            }
        });
    }

    {
        let dialog_c = dialog.clone();
        dialog.connect_key_press_event(move |_, ev| {
            if ev.keyval() == gdk::keys::constants::Escape {
                dialog_c.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    dialog.show_all();
    entry.grab_focus();
}

pub fn show_bookmarks_dialog<F, R>(
    parent: &gtk::Window,
    storage: &Storage,
    current_url: String,
    current_title: String,
    on_open_url: F,
    on_changed: R,
) where
    F: Fn(String) + 'static,
    R: Fn() + 'static,
{
    let dialog = gtk::Window::new(gtk::WindowType::Toplevel);
    dialog.set_title("★ ブックマーク エクスプローラ");
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.set_default_size(600, 460);
    dialog.set_position(gtk::WindowPosition::CenterOnParent);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
    vbox.set_margin_top(10);
    vbox.set_margin_bottom(10);
    vbox.set_margin_start(10);
    vbox.set_margin_end(10);

    let top_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let up_btn = gtk::Button::with_label("⬆ 上へ");
    let path_label = gtk::Label::new(Some("/"));
    path_label.set_xalign(0.0);
    path_label.set_hexpand(true);
    let add_cur_btn = gtk::Button::with_label("+ 現在のページ");
    let new_folder_btn = gtk::Button::with_label("📁+ 新規フォルダ");
    top_row.pack_start(&up_btn, false, false, 0);
    top_row.pack_start(&path_label, true, true, 4);
    top_row.pack_end(&new_folder_btn, false, false, 0);
    top_row.pack_end(&add_cur_btn, false, false, 0);
    vbox.pack_start(&top_row, false, false, 0);

    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_vexpand(true);
    let listbox = gtk::ListBox::new();
    listbox.set_selection_mode(gtk::SelectionMode::None);
    scroll.add(&listbox);
    vbox.pack_start(&scroll, true, true, 0);
    dialog.add(&vbox);

    let current_folder = Rc::new(RefCell::new(String::new()));
    let on_open_url = Rc::new(on_open_url);
    let on_changed = Rc::new(on_changed);

    let refresh: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    {
        let storage_c = storage.clone();
        let listbox_c = listbox.clone();
        let path_label_c = path_label.clone();
        let current_folder_c = current_folder.clone();
        let dialog_c = dialog.clone();
        let on_open_c = on_open_url.clone();
        let on_changed_c = on_changed.clone();
        let refresh_weak = Rc::downgrade(&refresh);

        *refresh.borrow_mut() = Some(Box::new(move || {
            for child in listbox_c.children() {
                listbox_c.remove(&child);
            }
            let cur = current_folder_c.borrow().clone();
            path_label_c.set_text(&if cur.is_empty() {
                "📁 / (ルート)".to_string()
            } else {
                format!("📁 /{cur}")
            });

            let (folders, bookmarks) = storage_c.list_dir(&cur);
            for (name, full_path) in folders {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.set_margin_top(2);
                row.set_margin_bottom(2);
                let open_f = gtk::Button::with_label(&format!("📁 {name}"));
                open_f.set_relief(gtk::ReliefStyle::None);
                open_f.set_hexpand(true);
                if let Some(lbl) = open_f.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                    lbl.set_xalign(0.0);
                }
                let cf = current_folder_c.clone();
                let rw = refresh_weak.clone();
                let fp = full_path.clone();
                open_f.connect_clicked(move |_| {
                    *cf.borrow_mut() = fp.clone();
                    if let Some(rc) = rw.upgrade() {
                        if let Some(f) = rc.borrow().as_ref() {
                            f();
                        }
                    }
                });

                let del_f = gtk::Button::with_label("削除");
                let st = storage_c.clone();
                let fp2 = full_path.clone();
                let oc = on_changed_c.clone();
                let rw2 = refresh_weak.clone();
                del_f.connect_clicked(move |_| {
                    st.delete_folder(&fp2);
                    oc();
                    if let Some(rc) = rw2.upgrade() {
                        if let Some(f) = rc.borrow().as_ref() {
                            f();
                        }
                    }
                });
                row.pack_start(&open_f, true, true, 0);
                row.pack_end(&del_f, false, false, 0);
                listbox_c.add(&row);
            }

            for bm in bookmarks {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.set_margin_top(2);
                row.set_margin_bottom(2);
                let disp = if bm.title.is_empty() {
                    bm.url.clone()
                } else {
                    format!("{}  ({})", bm.title, bm.url)
                };
                let open_b = gtk::Button::with_label(&format!("★ {disp}"));
                open_b.set_relief(gtk::ReliefStyle::None);
                open_b.set_hexpand(true);
                if let Some(lbl) = open_b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                    lbl.set_xalign(0.0);
                    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                }
                let url = bm.url.clone();
                let oo = on_open_c.clone();
                let dc = dialog_c.clone();
                open_b.connect_clicked(move |_| {
                    dc.close();
                    oo(url.clone());
                });

                let del_b = gtk::Button::with_label("削除");
                let st = storage_c.clone();
                let url2 = bm.url.clone();
                let oc = on_changed_c.clone();
                let rw = refresh_weak.clone();
                del_b.connect_clicked(move |_| {
                    st.remove_bookmark(&url2);
                    oc();
                    if let Some(rc) = rw.upgrade() {
                        if let Some(f) = rc.borrow().as_ref() {
                            f();
                        }
                    }
                });
                row.pack_start(&open_b, true, true, 0);
                row.pack_end(&del_b, false, false, 0);
                listbox_c.add(&row);
            }

            listbox_c.show_all();
        }));
    }

    if let Some(f) = refresh.borrow().as_ref() {
        f();
    }

    {
        let cf = current_folder.clone();
        let r = refresh.clone();
        up_btn.connect_clicked(move |_| {
            let parent_f = parent_folder_path(&cf.borrow());
            *cf.borrow_mut() = parent_f;
            if let Some(f) = r.borrow().as_ref() {
                f();
            }
        });
    }

    {
        let st = storage.clone();
        let cf = current_folder.clone();
        let r = refresh.clone();
        let oc = on_changed.clone();
        add_cur_btn.connect_clicked(move |_| {
            if st.add_bookmark_in_folder(&current_url, &current_title, &cf.borrow()) {
                oc();
                if let Some(f) = r.borrow().as_ref() {
                    f();
                }
            }
        });
    }

    {
        let st = storage.clone();
        let cf = current_folder.clone();
        let r = refresh.clone();
        let oc = on_changed.clone();
        let d_parent = dialog.clone();
        new_folder_btn.connect_clicked(move |_| {
            let prompt = gtk::Dialog::with_buttons(
                Some("新規フォルダ作成"),
                Some(&d_parent),
                gtk::DialogFlags::MODAL,
                &[
                    ("キャンセル", gtk::ResponseType::Cancel),
                    ("作成", gtk::ResponseType::Ok),
                ],
            );
            let area = prompt.content_area();
            let inp = gtk::Entry::new();
            inp.set_placeholder_text(Some("フォルダ名"));
            inp.set_margin_top(8);
            inp.set_margin_bottom(8);
            inp.set_margin_start(8);
            inp.set_margin_end(8);
            area.pack_start(&inp, false, false, 0);
            prompt.show_all();
            if prompt.run() == gtk::ResponseType::Ok {
                let raw = inp.text().to_string();
                let name = normalize_folder_path(&raw);
                if !name.is_empty() {
                    let cur = cf.borrow().clone();
                    let full = if cur.is_empty() {
                        name
                    } else {
                        format!("{cur}/{name}")
                    };
                    st.create_folder(&full);
                    oc();
                    if let Some(f) = r.borrow().as_ref() {
                        f();
                    }
                }
            }
            prompt.close();
        });
    }

    dialog.show_all();
}

pub fn show_history_dialog<F>(parent: &gtk::Window, storage: &Storage, on_open_url: F)
where
    F: Fn(String) + 'static,
{
    let dialog = gtk::Window::new(gtk::WindowType::Toplevel);
    dialog.set_title("履歴");
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.set_default_size(600, 440);
    dialog.set_position(gtk::WindowPosition::CenterOnParent);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
    vbox.set_margin_top(10);
    vbox.set_margin_bottom(10);
    vbox.set_margin_start(10);
    vbox.set_margin_end(10);

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let search = gtk::Entry::new();
    search.set_placeholder_text(Some("履歴を検索..."));
    search.set_hexpand(true);
    let clear_btn = gtk::Button::with_label("履歴をすべて削除");
    top.pack_start(&search, true, true, 0);
    top.pack_end(&clear_btn, false, false, 0);
    vbox.pack_start(&top, false, false, 0);

    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_vexpand(true);
    let listbox = gtk::ListBox::new();
    listbox.set_selection_mode(gtk::SelectionMode::None);
    scroll.add(&listbox);
    vbox.pack_start(&scroll, true, true, 0);
    dialog.add(&vbox);

    let on_open_url = Rc::new(on_open_url);
    let populate = {
        let storage = storage.clone();
        let listbox = listbox.clone();
        let dialog_c = dialog.clone();
        let on_open = on_open_url.clone();
        move |query: &str| {
            for child in listbox.children() {
                listbox.remove(&child);
            }
            for h in storage.search_history(query, 80) {
                let label = if h.title.is_empty() {
                    h.url.clone()
                } else {
                    format!("{}  —  {}", h.title, h.url)
                };
                let btn = gtk::Button::with_label(&label);
                btn.set_relief(gtk::ReliefStyle::None);
                if let Some(lbl) = btn.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
                    lbl.set_xalign(0.0);
                    lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
                }
                let url = h.url.clone();
                let oo = on_open.clone();
                let dc = dialog_c.clone();
                btn.connect_clicked(move |_| {
                    dc.close();
                    oo(url.clone());
                });
                listbox.add(&btn);
            }
            listbox.show_all();
        }
    };

    populate("");
    {
        let p = populate.clone();
        search.connect_changed(move |e| p(&e.text()));
    }
    {
        let st = storage.clone();
        let s = search.clone();
        let p = populate.clone();
        clear_btn.connect_clicked(move |_| {
            st.clear_history();
            p(&s.text());
        });
    }

    dialog.show_all();
}

pub fn show_userscripts_dialog<F>(
    parent: &gtk::Window,
    mgr: &UserscriptManager,
    on_disabled_changed: F,
) where
    F: Fn(Vec<String>) + 'static,
{
    let dialog = gtk::Window::new(gtk::WindowType::Toplevel);
    dialog.set_title("🧩 ユーザースクリプト管理 (.user.js)");
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.set_default_size(600, 440);
    dialog.set_position(gtk::WindowPosition::CenterOnParent);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 6);
    vbox.set_margin_top(10);
    vbox.set_margin_bottom(10);
    vbox.set_margin_start(10);
    vbox.set_margin_end(10);

    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let hint = gtk::Label::new(Some("*.user.js をフォルダに配置して「再読込」"));
    hint.set_xalign(0.0);
    hint.set_hexpand(true);
    let folder_btn = gtk::Button::with_label("📁 フォルダ");
    let sample_btn = gtk::Button::with_label("+ サンプル");
    let reload_btn = gtk::Button::with_label("🔄 再読込");
    bar.pack_start(&hint, true, true, 0);
    bar.pack_end(&reload_btn, false, false, 0);
    bar.pack_end(&sample_btn, false, false, 0);
    bar.pack_end(&folder_btn, false, false, 0);
    vbox.pack_start(&bar, false, false, 0);

    let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
    scroll.set_vexpand(true);
    let listbox = gtk::ListBox::new();
    listbox.set_selection_mode(gtk::SelectionMode::None);
    scroll.add(&listbox);
    vbox.pack_start(&scroll, true, true, 0);
    dialog.add(&vbox);

    let on_changed = Rc::new(on_disabled_changed);
    let refresh: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    {
        let mgr_c = mgr.clone();
        let listbox_c = listbox.clone();
        let oc = on_changed.clone();
        let rw = Rc::downgrade(&refresh);

        *refresh.borrow_mut() = Some(Box::new(move || {
            for child in listbox_c.children() {
                listbox_c.remove(&child);
            }
            for sc in mgr_c.list() {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                row.set_margin_top(4);
                row.set_margin_bottom(4);

                let toggle = gtk::Button::with_label(if sc.enabled { "ON" } else { "OFF" });
                let mgr1 = mgr_c.clone();
                let id1 = sc.id.clone();
                let oc1 = oc.clone();
                let rw1 = rw.clone();
                toggle.connect_clicked(move |_| {
                    let disabled = mgr1.toggle_enabled(&id1);
                    oc1(disabled);
                    if let Some(rc) = rw1.upgrade() {
                        if let Some(f) = rc.borrow().as_ref() {
                            f();
                        }
                    }
                });

                let info_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
                info_box.set_hexpand(true);
                let title = gtk::Label::new(Some(&format!("{}  v{}", sc.name, sc.version)));
                title.set_xalign(0.0);
                let desc = gtk::Label::new(Some(&format!("{} ({})", sc.description, sc.match_preview)));
                desc.set_xalign(0.0);
                desc.set_ellipsize(gtk::pango::EllipsizeMode::End);
                desc.style_context().add_class("hb-dim");
                info_box.pack_start(&title, false, false, 0);
                info_box.pack_start(&desc, false, false, 0);

                let del_btn = gtk::Button::with_label("削除");
                let mgr2 = mgr_c.clone();
                let id2 = sc.id.clone();
                let oc2 = oc.clone();
                let rw2 = rw.clone();
                del_btn.connect_clicked(move |_| {
                    if let Ok(disabled) = mgr2.delete_script(&id2) {
                        oc2(disabled);
                    }
                    if let Some(rc) = rw2.upgrade() {
                        if let Some(f) = rc.borrow().as_ref() {
                            f();
                        }
                    }
                });

                row.pack_start(&toggle, false, false, 0);
                row.pack_start(&info_box, true, true, 0);
                row.pack_end(&del_btn, false, false, 0);
                listbox_c.add(&row);
            }
            listbox_c.show_all();
        }));
    }

    if let Some(f) = refresh.borrow().as_ref() {
        f();
    }
    {
        let m = mgr.clone();
        folder_btn.connect_clicked(move |_| m.open_folder_in_explorer());
    }
    {
        let m = mgr.clone();
        let r = refresh.clone();
        sample_btn.connect_clicked(move |_| {
            let _ = m.create_sample_script();
            if let Some(f) = r.borrow().as_ref() {
                f();
            }
        });
    }
    {
        let m = mgr.clone();
        let r = refresh.clone();
        reload_btn.connect_clicked(move |_| {
            m.reload();
            if let Some(f) = r.borrow().as_ref() {
                f();
            }
        });
    }

    dialog.show_all();
}

pub fn show_companion_dialog(parent: &gtk::Window, url: &str, companion: &CompanionServer) {
    let dialog = gtk::Window::new(gtk::WindowType::Toplevel);
    dialog.set_title("📱 Hayabusa Companion (スマホ左手デバイス)");
    dialog.set_transient_for(Some(parent));
    dialog.set_modal(true);
    dialog.set_default_size(360, 420);
    dialog.set_position(gtk::WindowPosition::CenterOnParent);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 10);
    vbox.set_margin_top(14);
    vbox.set_margin_bottom(14);
    vbox.set_margin_start(14);
    vbox.set_margin_end(14);

    let info = gtk::Label::new(Some("同一Wi-FiのスマホでQRを読み取ると、タブ切替・クリップボード送受信ができます。"));
    info.set_line_wrap(true);
    vbox.pack_start(&info, false, false, 0);

    let qr_code = QrCode::new(url.as_bytes()).ok();
    let area = gtk::DrawingArea::new();
    area.set_size_request(240, 240);
    if let Some(code) = qr_code {
        let width = code.width();
        let mods: Vec<bool> = code.to_colors().into_iter().map(|c| c == Color::Dark).collect();
        area.connect_draw(move |widget, cr| {
            let alloc = widget.allocation();
            let size = alloc.width().min(alloc.height()) as f64;
            let ox = (alloc.width() as f64 - size) / 2.0;
            let oy = (alloc.height() as f64 - size) / 2.0;
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.rectangle(ox, oy, size, size);
            let _ = cr.fill();

            let quiet = 2usize;
            let total = (width + quiet * 2) as f64;
            let cell = size / total;
            cr.set_source_rgb(0.08, 0.08, 0.12);
            for y in 0..width {
                for x in 0..width {
                    if mods[y * width + x] {
                        cr.rectangle(
                            ox + (x + quiet) as f64 * cell,
                            oy + (y + quiet) as f64 * cell,
                            cell.ceil(),
                            cell.ceil(),
                        );
                    }
                }
            }
            let _ = cr.fill();
            glib::Propagation::Proceed
        });
    }
    vbox.pack_start(&area, true, true, 0);

    let url_entry = gtk::Entry::new();
    url_entry.set_text(url);
    url_entry.set_editable(false);
    vbox.pack_start(&url_entry, false, false, 0);

    let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let copy_btn = gtk::Button::with_label("URLコピー");
    let stop_btn = gtk::Button::with_label("サーバー停止");
    let close_btn = gtk::Button::with_label("閉じる");
    btn_row.pack_start(&copy_btn, true, true, 0);
    btn_row.pack_start(&stop_btn, true, true, 0);
    btn_row.pack_end(&close_btn, false, false, 0);
    vbox.pack_start(&btn_row, false, false, 0);

    {
        let u = url.to_string();
        copy_btn.connect_clicked(move |_| {
            crate::clipboard::set_clipboard_text(&u);
        });
    }
    {
        let c = companion.clone();
        let d = dialog.clone();
        stop_btn.connect_clicked(move |_| {
            c.stop();
            d.close();
        });
    }
    {
        let d = dialog.clone();
        close_btn.connect_clicked(move |_| d.close());
    }

    dialog.add(&vbox);
    dialog.show_all();
}
