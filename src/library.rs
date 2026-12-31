// SPDX-License-Identifier: GPL-3.0-or-later
//! The sidebar with the bookmarks, and the dialogs with the history and the downloads.
use crate::{app, downloads, engine, keyboard, start_page, store::{self, Page}, window::Window, shortcuts};
use adw::prelude::*;
use gtk::glib;
use std::{cell::RefCell, rc::Rc};

/// Of the pages in the sidebar with the bookmarks.
const PICTURE_WIDTH: i32 = 56;

/// A stack with the list, and with what is there instead when it has no rows.
fn list_stack(icon: &str, title: &str, empty: &str) -> (gtk::Stack, gtk::ListBox) {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).valign(gtk::Align::Start).css_classes(["boxed-list"]).build();
    let content = adw::Clamp::builder().maximum_size(560).margin_top(12).margin_bottom(24).margin_start(12).margin_end(12).child(&list).build();
    let stack = gtk::Stack::builder().vexpand(true).build();
    stack.add_named(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&content).build(), Some("list"));
    stack.add_named(&adw::StatusPage::builder().icon_name(icon).title(title).description(empty).css_classes(["compact"]).build(), Some("empty"));
    stack.add_named(&adw::StatusPage::builder().icon_name("system-search-symbolic").title("No Results").css_classes(["compact"]).build(), Some("none"));
    (stack, list)
}

fn show_rows(stack: &gtk::Stack, rows: usize, searching: bool) {
    stack.set_visible_child_name(if rows > 0 { "list" } else if searching { "none" } else { "empty" });
}

fn row(page: &Page) -> adw::ActionRow {
    let address = engine::url_for_display(&page.url);
    let title = if page.title.is_empty() { &address } else { &page.title };
    // While a row is made, it would read its title as markup first.
    let row = adw::ActionRow::builder().use_markup(false).title_lines(1).subtitle_lines(1).activatable(true).build();
    row.set_title(title);
    row.set_subtitle(&address);
    row
}

fn flat_button(icon: &str, tooltip: &str) -> gtk::Button {
    gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).valign(gtk::Align::Center).css_classes(["flat"]).build()
}

fn open(window: &Window, url: &str) {
    let tab = window.current().filter(|tab| tab.is_start_page()).unwrap_or_else(|| window.add_tab(None, true));
    tab.load(url);
}

pub struct Bookmarks {
    pub root: adw::ToolbarView,
    edit: gtk::ToggleButton,
    search: gtk::SearchEntry,
    stack: gtk::Stack,
    list: gtk::ListBox,
    /// How to fill the list again, once there is a window that it belongs to.
    refill: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

impl Bookmarks {
    pub fn new() -> Self {
        let header = adw::HeaderBar::builder().show_title(false).show_start_title_buttons(false).show_end_title_buttons(false).build();
        let edit = gtk::ToggleButton::builder().child(&adw::ButtonContent::builder().icon_name("document-edit-symbolic").label("Edit").build()).build();
        header.pack_start(&edit);
        header.pack_end(&gtk::Button::builder().icon_name("sidebar-show-right-symbolic").tooltip_text("Close").action_name("win.bookmarks").build());
        let search = gtk::SearchEntry::builder().placeholder_text("Search bookmarks").margin_start(12).margin_end(12).build();
        shortcuts::keep_from(&search);
        let (stack, list) = list_stack("starred-symbolic", "No Bookmarks", "Bookmarked pages will appear here");
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&gtk::Label::builder().label("Bookmarks").css_classes(["title-1"]).margin_top(12).margin_bottom(12).build());
        content.append(&search);
        content.append(&stack);
        let root = adw::ToolbarView::builder().content(&content).build();
        root.add_top_bar(&header);

        let refill: Rc<RefCell<Option<Box<dyn Fn()>>>> = Default::default();
        let again = { let refill = refill.clone(); move || if let Some(refill) = &*refill.borrow() { refill() } };
        search.connect_search_changed({ let again = again.clone(); move |_| again() });
        edit.connect_toggled(move |edit| {
            let (icon, label) = if edit.is_active() { ("object-select-symbolic", "Done") } else { ("document-edit-symbolic", "Edit") };
            edit.set_child(Some(&adw::ButtonContent::builder().icon_name(icon).label(label).build()));
            again();
        });
        // The first Escape clears the search, the next one closes the sidebar.
        search.connect_stop_search(|search| if search.text().is_empty() {
            let _ = search.activate_action("win.bookmarks", None);
        } else {
            search.set_text("");
        });
        Self { root, edit, search, stack, list, refill }
    }

    /// Called when the sidebar has opened.
    pub fn show(&self, window: &Window) {
        if self.refill.borrow().is_none() {
            let weak = window.downgrade();
            self.refill.replace(Some(Box::new(move || if let Some(window) = weak.upgrade() { window.fill_bookmarks() })));
        }
        self.edit.set_active(false);
        self.search.set_text("");
        self.fill(window);
        if self.search.is_visible() && self.search.grab_focus() {
            keyboard::show_for(&self.search);
        } else {
            self.edit.grab_focus();
        }
    }

    pub fn fill(&self, window: &Window) {
        let text = self.search.text().trim().to_lowercase();
        let mut pages = matching_bookmarks(&text);
        // Those in folders come last, each folder under its name.
        pages.sort_by_cached_key(|page| store::folder(&page.url).map(|folder| (folder.to_lowercase(), folder)));
        let folders: Vec<_> = pages.iter().map(|page| store::folder(&page.url)).collect();
        self.list.set_header_func(move |row, before| {
            let folder = |row: &gtk::ListBoxRow| folders.get(row.index() as usize).cloned().flatten();
            let name = folder(row).filter(|name| before.and_then(folder).as_ref() != Some(name));
            let header = name.map(|name| gtk::Label::builder().label(name).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["heading", "folder"]).build());
            row.set_header(header.as_ref());
        });
        let mut pictures = Vec::new();
        show_rows(&self.stack, pages.len(), !text.is_empty());
        self.search.set_visible(!pages.is_empty() || !text.is_empty());
        self.list.remove_all();
        for page in pages {
            let row = row(&page);
            let picture = adw::Bin::builder().child(&start_page::icon(&page.url, 16)).width_request(PICTURE_WIDTH).height_request(PICTURE_WIDTH * 5 / 8)
                .valign(gtk::Align::Center).overflow(gtk::Overflow::Hidden).css_classes(["bookmark-picture"]).build();
            row.add_prefix(&picture);
            pictures.push((page.url.clone(), picture.downgrade()));
            let weak = window.downgrade();
            if self.edit.is_active() {
                let (change, remove) = (flat_button("document-edit-symbolic", "Edit"), flat_button("user-trash-symbolic", "Remove"));
                change.connect_clicked({ let (weak, page) = (weak.clone(), page.clone()); move |_| if let Some(window) = weak.upgrade() { edit_bookmark(&window, page.clone(), false) } });
                remove.connect_clicked({ let url = page.url.clone(); move |_| {
                    store::set_bookmark(&url, None);
                    bookmarks_changed();
                } });
                row.add_suffix(&change);
                row.add_suffix(&remove);
                row.set_activatable(false);
            } else {
                row.connect_activated(move |_| if let Some(window) = weak.upgrade() {
                    window.close_sidebar();
                    open(&window, &page.url);
                });
            }
            self.list.append(&row);
        }
        start_page::load_pictures(pictures, PICTURE_WIDTH);
    }
}

/// The bookmarks with this in their name or address, in the order that they have everywhere.
pub fn matching_bookmarks(text: &str) -> Vec<Page> {
    store::bookmarks().into_iter().filter(|page| format!("{} {}", page.title, page.url).to_lowercase().contains(text)).collect()
}

/// Bookmarks a page that may not be open.
pub fn add_bookmark(url: &str, title: &str) {
    if !store::is_bookmarked(url) {
        store::set_bookmark(url, Some(title));
        if let Some(tab) = app::tab_with_page(url) {
            tab.take_picture(url);
        }
    }
    bookmarks_changed();
}

pub fn bookmarks_changed() {
    start_page::refresh();
    for window in app::windows() {
        window.bookmarks_changed();
    }
}

/// The name and address of a bookmark, to be changed. A new one goes away again when that is cancelled, and one without an
/// address is only made here.
pub fn edit_bookmark(window: &Window, page: Page, new: bool) {
    let name = adw::EntryRow::builder().title("Name").text(&page.title).activates_default(true).build();
    let address = adw::EntryRow::builder().title("Address").text(&page.url).activates_default(true).input_purpose(gtk::InputPurpose::Url).build();
    let group = adw::PreferencesGroup::new();
    group.add(&name);
    group.add(&address);
    let dialog = adw::AlertDialog::builder().heading("Bookmark").extra_child(&group).default_response("save").close_response("cancel").build();
    if !page.url.is_empty() {
        dialog.add_response("remove", "_Remove");
        dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    }
    dialog.add_responses(&[("cancel", "_Cancel"), ("save", "_Save")]);
    dialog.set_response_enabled("save", !page.url.is_empty());
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    address.connect_changed(glib::clone!(#[weak] dialog, move |address| dialog.set_response_enabled("save", engine::url_from_input(&address.text()).is_some())));
    dialog.set_focus(Some(if page.url.is_empty() { &address } else { &name }));
    let url = page.url;
    dialog.connect_response(None, move |_, response| {
        match response {
            "cancel" if new => store::set_bookmark(&url, None),
            "remove" => store::set_bookmark(&url, None),
            "save" => {
                let changed = if address.text() == url { Some(url.clone()) } else { engine::url_from_input(&address.text()) };
                let Some(changed) = changed else { return };
                if url.is_empty() {
                    return add_bookmark(&changed, name.text().trim());
                }
                store::change_bookmark(&url, Page { url: changed, title: name.text().trim().into() });
            }
            _ => return,
        }
        bookmarks_changed();
    });
    dialog.present(Some(&window.window));
}

/// What a dialog with a list shows, and how it is cleared.
struct ListDialog {
    title: &'static str,
    search: &'static str,
    icon: &'static str,
    none: &'static str,
    empty: &'static str,
    clear: (&'static str, &'static str),
    forget_since: fn(i64),
    rows: fn(&Window, &adw::Dialog, &str) -> Vec<adw::ActionRow>,
}

/// Shows such a dialog. Returns it with the box around its list, and with what fills the list again.
fn show_list(window: &Window, what: ListDialog) -> (adw::Dialog, gtk::Box, Rc<dyn Fn()>) {
    let dialog = adw::Dialog::builder().title(what.title).content_width(600).content_height(640).build();
    let header = adw::HeaderBar::new();
    let search = gtk::SearchEntry::builder().placeholder_text(what.search).hexpand(true).build();
    shortcuts::keep_from(&search);
    let clamp = adw::Clamp::builder().maximum_size(560).child(&search).margin_start(12).margin_end(12).margin_bottom(6).build();
    let (stack, list) = list_stack(what.icon, what.none, what.empty);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&stack);
    let view = adw::ToolbarView::builder().content(&content).build();
    view.add_top_bar(&header);
    view.add_top_bar(&clamp);
    dialog.set_child(Some(&view));

    let fill: Rc<dyn Fn()> = Rc::new({
        let (window, dialog) = (window.downgrade(), dialog.downgrade());
        let (search, list, stack) = (search.downgrade(), list.downgrade(), stack.downgrade());
        move || {
            let (Some(window), Some(search), Some(list), Some(stack), Some(dialog)) = (window.upgrade(), search.upgrade(), list.upgrade(), stack.upgrade(), dialog.upgrade()) else { return };
            let text = search.text().trim().to_lowercase();
            let rows = (what.rows)(&window, &dialog, &text);
            show_rows(&stack, rows.len(), !text.is_empty());
            list.remove_all();
            for row in rows {
                list.append(&row);
            }
        }
    });
    search.connect_search_changed({ let fill = fill.clone(); move |_| fill() });
    search.connect_stop_search(glib::clone!(#[weak] dialog, move |_| { dialog.close(); }));
    let clear = gtk::Button::builder().label("Clear…").tooltip_text(format!("Clear {}", what.title)).build();
    clear.connect_clicked({ let fill = fill.clone(); move |button| ask_to_clear(button, what.clear, what.forget_since, fill.clone()) });
    header.pack_start(&clear);
    fill();
    dialog.present(Some(&window.window));
    search.grab_focus();
    keyboard::show_for(&search);
    (dialog, content, fill)
}

pub fn show_history(window: &Window) {
    show_list(window, ListDialog {
        title: "History", search: "Search history",
        icon: "document-open-recent-symbolic", none: "No History", empty: "The pages that you visit will appear here.",
        clear: ("Clear History?", "The addresses of the pages you visited will be forgotten. This cannot be undone."),
        forget_since: app::forget_history_since,
        rows: |window, dialog, text| store::search_history(text, 300).into_iter().map(|(page, time)| history_row(window, dialog, page, time)).collect(),
    });
}

/// The downloads under way, and below them all that are over, also from before Globe was started.
pub fn show_downloads(window: &Window) {
    let (dialog, content, fill) = show_list(window, ListDialog {
        title: "Downloads", search: "Search downloads",
        icon: "folder-download-symbolic", none: "No Finished Downloads", empty: "Your downloads will stay listed here.",
        clear: ("Clear Downloads?", "The list of downloads will be forgotten. The files stay where they are."),
        forget_since: store::forget_downloads_since,
        rows: |_, _, text| store::search_downloads(text, 300).into_iter().map(download_row).collect(),
    });
    let active = downloads::active_list(&dialog);
    let clamp = adw::Clamp::builder().maximum_size(560).margin_top(12).margin_start(12).margin_end(12).child(&active).build();
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(240).child(&clamp).build();
    active.bind_property("visible", &scroller, "visible").sync_create().build();
    content.prepend(&scroller);
    let dialog = dialog.downgrade();
    downloads::watch(move || {
        let open = dialog.upgrade().is_some();
        if open { fill() }
        open
    });
}

fn time_label(time: i64) -> Option<gtk::Label> {
    let when = glib::DateTime::from_unix_local(time).ok()?;
    let today = glib::DateTime::now_local().is_ok_and(|now| now.ymd() == when.ymd());
    let text = when.format(if today { "%H:%M" } else { "%-d %b" }).unwrap_or_default();
    Some(gtk::Label::builder().label(text).css_classes(["dim-label", "numeric"]).build())
}

fn download_row(download: store::Download) -> adw::ActionRow {
    let exists = download.status == downloads::COMPLETED && download.path.exists();
    let state = match download.status {
        downloads::COMPLETED if exists => glib::format_size(download.size.max(0) as u64).into(),
        downloads::COMPLETED => "Moved or deleted".to_string(),
        downloads::CANCELED => "Cancelled".into(),
        _ => "Failed".into(),
    };
    let host = store::host(&download.url);
    let subtitle = if host.is_empty() { state } else { format!("{state} · {host}") };
    let row = adw::ActionRow::builder().use_markup(false).title(downloads::file_name(&download.path)).subtitle(subtitle)
        .title_lines(1).subtitle_lines(1).activatable(exists).build();
    if let Some(label) = time_label(download.time) {
        row.add_suffix(&label);
    }
    if exists {
        let folder = flat_button("folder-open-symbolic", "Show in Folder");
        let path = download.path.clone();
        folder.connect_clicked(move |button| downloads::open(&path, button, true));
        row.add_suffix(&folder);
        row.connect_activated(move |row| downloads::open(&download.path, row, false));
    }
    let remove = flat_button("list-remove-symbolic", "Remove From List");
    remove.connect_clicked(glib::clone!(#[weak] row, move |_| {
        store::forget_download(download.id);
        remove_row(&row);
    }));
    row.add_suffix(&remove);
    row
}

fn remove_row(row: &adw::ActionRow) {
    if let Some(list) = row.parent().and_downcast::<gtk::ListBox>() {
        list.remove(row);
    }
}

fn history_row(window: &Window, dialog: &adw::Dialog, page: Page, time: i64) -> adw::ActionRow {
    let row = row(&page);
    if let Some(label) = time_label(time) {
        row.add_suffix(&label);
    }
    let remove = flat_button("user-trash-symbolic", "Remove");
    let url = page.url.clone();
    remove.connect_clicked(glib::clone!(#[weak] row, move |_| {
        app::forget_page(&url);
        remove_row(&row);
    }));
    row.add_suffix(&remove);
    let window = window.downgrade();
    row.connect_activated(glib::clone!(#[weak] dialog, move |_| {
        dialog.close();
        if let Some(window) = window.upgrade() {
            open(&window, &page.url);
        }
    }));
    row
}

fn ask_to_clear(widget: &gtk::Button, (heading, body): (&str, &str), forget_since: fn(i64), done: Rc<dyn Fn()>) {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    let range = gtk::DropDown::from_strings(&["Last hour", "Last day", "Last week", "All time"]);
    dialog.set_extra_child(Some(&range));
    dialog.add_responses(&[("cancel", "_Cancel"), ("clear", "C_lear")]);
    dialog.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
    dialog.set_close_response("cancel");
    dialog.connect_response(Some("clear"), move |_, _| {
        let now = glib::real_time() / 1_000_000;
        let since = [3600, 86400, 7 * 86400].get(range.selected() as usize).map_or(0, |seconds| now - seconds);
        forget_since(since);
        done();
    });
    dialog.present(Some(widget));
}
