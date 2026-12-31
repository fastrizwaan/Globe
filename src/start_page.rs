// SPDX-License-Identifier: GPL-3.0-or-later
//! What a new tab shows: the bookmarks, with pictures of their pages, and the sites that are visited most.
use crate::{app, library, menu, shortcuts, store::{self, Page}, window::Window};
use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf::{Colorspace, InterpType, Pixbuf}, gio, glib};
use std::{cell::RefCell, rc::{Rc, Weak}};

/// The names of the sizes, and how wide a tile is then.
const SIZES: [(&str, i32); 4] = [("Small", 116), ("Medium", 152), ("Large", 208), ("Extra Large", 264)];
/// The size that pictures of pages are kept in, which is enough for the largest tiles on a screen with many pixels.
pub const PICTURE: (f32, f32) = (528.0, 330.0);
const SPACE: i32 = 12;
/// How many percent of the window the tiles take. The rest is free space on both sides.
const WIDTH: i64 = 70;
/// There is no such space in windows that have no more room than this.
const NARROW: i32 = 600;
/// Tiles are not made smaller than this for the number of columns that was chosen.
const LEAST: i32 = 72;
/// Tiles of sites that are narrower than this only have an icon and a name, to be no higher than those of bookmarks.
const COMPACT: i32 = 130;
/// The background is kept no larger than this.
const BACKGROUND_SIZE: i32 = 2560;

/// How the tiles of a section are laid out. The settings start with its name.
struct Layout {
    shown: bool,
    columns: i64,
    /// None means as many as it takes.
    rows: Option<i64>,
    width: i32,
    /// What a tile asks for. It is less than their width, so that the window can still be made smaller.
    least: i32,
}

struct Section {
    name: &'static str,
    title: &'static str,
    rows: i64,
}
const BOOKMARKS: Section = Section { name: "bookmarks", title: "Bookmarks", rows: 0 };
const SITES: Section = Section { name: "sites", title: "Most Visited", rows: 4 };

impl Section {
    fn key(&self, what: &str) -> String {
        format!("start-{}-{what}", self.name)
    }
    /// Of tiles that fill this much room next to each other. Either their number was chosen, or about how wide they are.
    fn layout(&self, room: i32) -> Layout {
        let rows = store::number(&self.key("rows"), self.rows).clamp(0, 50);
        let chosen = store::number("start-columns", 0).clamp(0, 12) as i32;
        let wanted = SIZES[size()].1;
        let width = |columns: i32| (room - (columns - 1) * SPACE) / columns;
        let fitting = |width: i32| ((room + SPACE) / (width + SPACE)).max(1);
        let (columns, least) = if chosen > 0 { (chosen.min(fitting(LEAST)), LEAST) } else {
            let fewer = fitting(wanted);
            let columns = if (wanted - width(fewer + 1)).abs() < (width(fewer) - wanted).abs() { fewer + 1 } else { fewer };
            // No tile gets narrower than this, except when there is only one column.
            (columns, wanted * 3 / 5)
        };
        Layout { shown: store::flag(&self.key("shown"), true), columns: columns as i64, rows: (rows > 0).then_some(rows), width: width(columns).max(1), least }
    }
}

/// Of the tiles in both sections, which had their own sizes before.
fn size() -> usize {
    (store::number("start-size", store::number("start-bookmarks-size", 1)).max(0) as usize).min(SIZES.len() - 1)
}

struct Start {
    /// The page keeps this, so this must not keep the page.
    root: glib::WeakRef<gtk::Overlay>,
    stack: glib::WeakRef<gtk::Stack>,
    scroller: glib::WeakRef<gtk::ScrolledWindow>,
    clamp: glib::WeakRef<adw::Clamp>,
    background: gtk::Picture,
    search: gtk::SearchEntry,
    all: gtk::Button,
    /// Shows the bookmarks that there are no rows for as well.
    shows_all: std::cell::Cell<bool>,
    bookmarks: (gtk::Box, gtk::FlowBox),
    sites: (gtk::Box, gtk::FlowBox),
    /// Gives the tiles of both sections the same height.
    heights: gtk::SizeGroup,
    /// The columns and the room that they were made for.
    fitted: std::cell::Cell<(i64, i32)>,
    /// The pictures in the tiles of bookmarks, whose height follows their width.
    pictures: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
}

thread_local! {
    static PAGES: RefCell<Vec<Weak<Start>>> = const { RefCell::new(Vec::new()) };
    /// How wide the page was that was seen last, which a new one is likely to be too.
    static SEEN_WIDTH: std::cell::Cell<i32> = const { std::cell::Cell::new(0) };
    static BACKGROUND: RefCell<Option<gdk::Texture>> = const { RefCell::new(None) };
}

pub fn new(private: bool) -> gtk::Widget {
    if private {
        return adw::StatusPage::builder().icon_name("user-not-tracked-symbolic").title("Incognito Mode")
            .description("Pages from this window are not kept in the history, and its cookies are forgotten once all incognito windows are closed. Downloaded files and bookmarks are kept.")
            .build().upcast();
    }
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(36).margin_top(48).margin_bottom(48).margin_start(SPACE).margin_end(SPACE).build();
    let search = gtk::SearchEntry::builder().placeholder_text("Search Bookmarks").valign(gtk::Align::Center).build();
    shortcuts::keep_from(&search);
    let section = |section: &Section, end: Option<&gtk::SearchEntry>| {
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, SPACE);
        heading.append(&gtk::Label::builder().label(section.title).xalign(0.0).hexpand(true).css_classes(["title-2"]).build());
        if let Some(end) = end {
            heading.append(end);
        }
        // The pictures in the tiles expand, but this must not take the free space of a page with few tiles.
        let tiles = gtk::FlowBox::builder().vexpand(false).selection_mode(gtk::SelectionMode::None).homogeneous(true)
            .min_children_per_line(1).css_classes(["tiles"]).column_spacing(SPACE as u32).row_spacing(SPACE as u32).build();
        let whole = gtk::Box::new(gtk::Orientation::Vertical, 18);
        whole.append(&heading);
        whole.append(&tiles);
        content.append(&whole);
        (whole, tiles)
    };
    let bookmarks = section(&BOOKMARKS, Some(&search));
    let all = gtk::Button::builder().halign(gtk::Align::Center).css_classes(["pill"]).build();
    bookmarks.0.append(&all);
    let sites = section(&SITES, None);
    let clamp = adw::Clamp::builder().unit(adw::LengthUnit::Px).child(&content).build();
    let empty = adw::StatusPage::builder().icon_name(crate::APP_ID).title("Welcome to Globe")
        .description("Type an address or a search above to begin. Your bookmarks and the sites you visit most will appear here.").build();
    let add = gtk::Button::builder().label("_Add Bookmark").use_underline(true).halign(gtk::Align::Center).css_classes(["pill"]).build();
    add.connect_clicked(|button| add_bookmark(button));
    empty.set_child(Some(&add));
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).child(&clamp).build();
    stack.add_named(&scroller, Some("sites"));
    let background = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).build();
    let customize = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text("Customize This Page").halign(gtk::Align::End).valign(gtk::Align::End)
        .margin_bottom(SPACE).margin_end(SPACE).css_classes(["circular", "customize"]).build();
    customize.connect_clicked(|button| if let Some(window) = Window::of(button) { show_options(&window) });
    let root = gtk::Overlay::builder().child(&background).build();
    root.add_overlay(&stack);
    root.add_overlay(&customize);

    let start = Rc::new(Start {
        root: root.downgrade(), stack: stack.downgrade(), scroller: scroller.downgrade(), clamp: clamp.downgrade(), background, search: search.clone(), all: all.clone(),
        shows_all: Default::default(), bookmarks, sites, heights: gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical), fitted: Default::default(), pictures: Default::default(),
    });
    // Widgets cannot change while they are given their places, so this waits until that is done.
    let weak = Rc::downgrade(&start);
    scroller.hadjustment().connect_page_size_notify(move |_| {
        let weak = weak.clone();
        glib::idle_add_local_once(move || if let Some(start) = weak.upgrade().filter(|start| start.is_seen()) { start.resized() });
    });
    PAGES.with_borrow_mut(|pages| {
        pages.retain(|page| page.strong_count() > 0);
        pages.push(Rc::downgrade(&start));
    });
    let weak = Rc::downgrade(&start);
    search.connect_search_changed(move |_| if let Some(start) = weak.upgrade().filter(|start| start.is_seen()) { start.fill_bookmarks() });
    search.connect_stop_search(|search| search.set_text(""));
    let weak = Rc::downgrade(&start);
    all.connect_clicked(move |_| if let Some(start) = weak.upgrade() {
        start.shows_all.set(!start.shows_all.get());
        start.fill_bookmarks();
    });
    // What is not seen needs no memory. The tile that was clicked is still in use now.
    let weak = Rc::downgrade(&start);
    stack.connect_unmap(move |_| {
        let weak = weak.clone();
        glib::idle_add_local_once(move || if let Some(start) = weak.upgrade().filter(|start| !start.is_seen()) {
            start.bookmarks.1.remove_all();
            start.sites.1.remove_all();
            start.background.set_paintable(gdk::Paintable::NONE);
        });
    });
    // This keeps it for as long as there is the widget.
    stack.connect_map(move |_| {
        start.shows_all.set(false);
        start.fill();
    });
    root.upcast()
}

/// Shows changes to the bookmarks, the history and the settings on the start pages that are on the screen.
pub fn refresh() {
    let pages: Vec<_> = PAGES.with_borrow(|pages| pages.iter().filter_map(Weak::upgrade).collect());
    for start in pages.iter().filter(|start| start.is_seen()) {
        start.refill();
    }
}

impl Start {
    fn is_seen(&self) -> bool {
        self.stack.upgrade().is_some_and(|stack| stack.is_mapped())
    }

    /// Measured without the scroll bar, which may come and go with the height of the tiles.
    fn room(&self) -> i32 {
        let width = self.scroller.upgrade().map_or(0, |scroller| scroller.width());
        if width > 0 {
            SEEN_WIDTH.set(width);
        }
        let width = Some(SEEN_WIDTH.get()).filter(|width| *width > 0).unwrap_or_else(|| store::number("window-width", 1100) as i32);
        let whole = (width - 2 * SPACE).max(1);
        let part = whole as i64 * store::number("start-width", WIDTH).clamp(40, 100) / 100;
        (part as i32).max(whole.min(NARROW))
    }

    /// Leaves the rest of the window free, on both sides.
    fn set_room(&self, room: i32) {
        if let Some(clamp) = self.clamp.upgrade() {
            clamp.set_maximum_size(room + 2 * SPACE);
            clamp.set_tightening_threshold(room + 2 * SPACE);
        }
    }

    /// Fits the tiles into a window that has another width now.
    fn resized(&self) {
        let (room, (columns, before)) = (self.room(), self.fitted.get());
        if room == before {
            return;
        }
        let bookmarks = BOOKMARKS.layout(room);
        if bookmarks.columns != columns || (bookmarks.width < COMPACT) != (BOOKMARKS.layout(before).width < COMPACT) {
            return self.refill();
        }
        self.fitted.set((columns, room));
        self.set_room(room);
        for picture in self.pictures.borrow().iter().filter_map(glib::WeakRef::upgrade) {
            picture.set_size_request(bookmarks.least, height(bookmarks.width));
        }
    }

    fn refill(&self) {
        self.fill();
        // A window without a focused widget does not hear of keys, and the focused one may be gone.
        if let Some(root) = self.root.upgrade() && root.root().is_some_and(|window| window.focus().is_none()) {
            root.grab_focus();
        }
    }

    fn fill(&self) {
        let (Some(root), Some(stack)) = (self.root.upgrade(), self.stack.upgrade()) else { return };
        let room = self.room();
        let (bookmarks, sites) = (BOOKMARKS.layout(room), SITES.layout(room));
        self.fitted.set((bookmarks.columns, room));
        // Without a limit on its rows, as many as there are for the bookmarks would be a very long page.
        let pages = if sites.shown { store::most_visited((sites.columns * sites.rows.unwrap_or(SITES.rows)) as usize) } else { Vec::new() };
        let has_bookmarks = store::has_bookmarks();
        stack.set_visible_child_name(if pages.is_empty() && !has_bookmarks && (bookmarks.shown || sites.shown) { "empty" } else { "sites" });
        self.set_room(room);
        self.bookmarks.0.set_visible(bookmarks.shown);
        self.sites.0.set_visible(!pages.is_empty());
        self.search.set_visible(has_bookmarks);
        self.fill_bookmarks();
        self.sites.1.remove_all();
        self.sites.1.set_max_children_per_line(sites.columns as u32);
        for page in &pages {
            let tile = site_tile(page, sites.least, sites.width < COMPACT);
            self.heights.add_widget(&tile);
            self.sites.1.append(&tile);
        }
        let background = background();
        if background.is_some() { root.add_css_class("has-background") } else { root.remove_css_class("has-background") }
        self.background.set_paintable(background.as_ref());
    }

    fn fill_bookmarks(&self) {
        let layout = BOOKMARKS.layout(self.room());
        let tiles = &self.bookmarks.1;
        tiles.remove_all();
        self.all.set_visible(false);
        if !layout.shown {
            return;
        }
        tiles.set_max_children_per_line(layout.columns as u32);
        let text = self.search.text().trim().to_lowercase();
        let bookmarks = library::matching_bookmarks(&text);
        // One place is for adding another one. A search always shows all that it finds.
        let places = layout.rows.filter(|_| text.is_empty()).map_or(usize::MAX, |rows| (rows * layout.columns - 1).max(1) as usize);
        if bookmarks.len() > places {
            self.all.set_visible(true);
            self.all.set_label(&if self.shows_all.get() { "Show Fewer".to_owned() } else { format!("Show All {}", bookmarks.len()) });
        }
        let places = if self.shows_all.get() { usize::MAX } else { places };
        let (mut pictures, mut sized) = (Vec::new(), Vec::new());
        for page in bookmarks.iter().take(places) {
            let (tile, picture) = bookmark_tile(page, layout.least, height(layout.width));
            self.heights.add_widget(&tile);
            tiles.append(&tile);
            pictures.push((page.url.clone(), picture.downgrade()));
            sized.push(picture.upcast::<gtk::Widget>().downgrade());
        }
        if text.is_empty() {
            let (tile, picture) = add_tile(layout.least, height(layout.width));
            self.heights.add_widget(&tile);
            tiles.append(&tile);
            sized.push(picture.upcast::<gtk::Widget>().downgrade());
        } else if bookmarks.is_empty() {
            tiles.append(&gtk::Label::builder().label("No Results").css_classes(["dim-label"]).build());
        }
        self.pictures.replace(sized);
        load_pictures(pictures, layout.width);
    }
}

/// Puts the pictures of bookmarked pages where they belong, without keeping anything waiting for them.
pub fn load_pictures(pictures: Vec<(String, glib::WeakRef<adw::Bin>)>, width: i32) {
    if !store::flag("bookmark-pictures", true) {
        return;
    }
    let mut pictures = pictures.into_iter();
    glib::idle_add_local(move || {
        let Some((url, bin)) = pictures.next() else { return glib::ControlFlow::Break };
        let Some(bin) = bin.upgrade() else { return glib::ControlFlow::Break };
        let picture = store::picture(&url).and_then(|png| {
            let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(png));
            Pixbuf::from_stream_at_scale(&stream, (width * bin.scale_factor()).min(PICTURE.0 as i32), -1, true, gio::Cancellable::NONE).ok()
        });
        if let Some(picture) = picture {
            let texture = gdk::Texture::for_pixbuf(&picture);
            bin.set_child(Some(&gtk::Picture::builder().paintable(&texture).content_fit(gtk::ContentFit::Cover).can_shrink(true).build()));
        }
        glib::ControlFlow::Continue
    });
}

fn background_path() -> std::path::PathBuf {
    store::data_dir().join("background.jpg")
}
fn background() -> Option<gdk::Texture> {
    if !store::flag("start-background", false) {
        return None;
    }
    if BACKGROUND.with_borrow(Option::is_none) {
        BACKGROUND.set(gdk::Texture::from_filename(background_path()).ok());
    }
    BACKGROUND.with_borrow(Clone::clone)
}
fn forget_background() {
    store::set("start-background", false);
    BACKGROUND.take();
    let _ = std::fs::remove_file(background_path());
}
fn choose_background(window: &Window, done: impl Fn() + 'static) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Images"));
    filter.add_mime_type("image/*");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder().title("Background Image").filters(&filters).build();
    let window = window.window.clone();
    dialog.open(Some(&window.clone()), gio::Cancellable::NONE, move |file| {
        let Ok(file) = file else { return };
        let window = window.clone();
        file.load_bytes_async(gio::Cancellable::NONE, move |bytes| {
            let image = bytes.ok().and_then(|(bytes, _)| Pixbuf::from_stream(&gio::MemoryInputStream::from_bytes(&bytes), gio::Cancellable::NONE).ok())
                .and_then(|image| image.apply_embedded_orientation());
            let saved = image.and_then(|image| {
                let shrink = (BACKGROUND_SIZE as f64 / image.width().max(image.height()) as f64).min(1.0);
                let size = |length: i32| ((length as f64 * shrink) as i32).max(1);
                let (width, height) = (size(image.width()), size(image.height()));
                // On white, since a JPEG has nothing that can be seen through, and gdk-pixbuf saves one without colors from such an image.
                let flat = Pixbuf::new(Colorspace::Rgb, false, 8, width, height)?;
                flat.fill(0xffffffff);
                let scale = |new: i32, old: i32| new as f64 / old as f64;
                image.composite(&flat, 0, 0, width, height, 0.0, 0.0, scale(width, image.width()), scale(height, image.height()), InterpType::Bilinear, 255);
                flat.savev(background_path(), "jpeg", &[("quality", "90")]).ok()
            });
            if saved.is_none() {
                return app::toast(&window, "This image cannot be used");
            }
            BACKGROUND.take();
            store::set("start-background", true);
            refresh();
            done();
        });
    });
}

/// The preferences of this page.
pub fn show_options(window: &Window) {
    let dialog = adw::PreferencesDialog::builder().title("New Tab Page").content_width(520).build();
    let page = adw::PreferencesPage::new();
    let switch = |title: &str, subtitle: &str, key: String| {
        let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(store::flag(&key, true)).build();
        row.connect_active_notify(move |row| {
            store::set(&key, row.is_active());
            if key == "bookmark-pictures" && !row.is_active() {
                store::forget_pictures();
            }
            library::bookmarks_changed();
        });
        row
    };
    let number = |title: &str, key: String, (least, most): (i64, i64), default: i64, zero: Option<&'static str>| {
        let row = adw::SpinRow::with_range(least as f64, most as f64, 1.0);
        row.set_title(title);
        // Zero is as many as it takes.
        if let Some(word) = zero {
            row.set_numeric(false);
            row.connect_output(move |row| {
                let number = row.value() as i64;
                row.set_text(&if number == 0 { word.to_owned() } else { number.to_string() });
                true
            });
            row.connect_input(move |row| Some(if row.text().trim().eq_ignore_ascii_case(word) { Ok(0.0) } else { row.text().trim().parse().map_err(drop) }));
        }
        row.set_value(store::number(&key, default) as f64);
        if let Some(word) = zero.filter(|_| row.value() == 0.0) {
            // It was zero before, so that nothing has written the word yet.
            row.set_text(word);
        }
        row.connect_value_notify(move |row| {
            store::set(&key, row.value() as i64);
            refresh();
        });
        row
    };
    let group = adw::PreferencesGroup::new();
    let width = adw::SpinRow::with_range(40.0, 100.0, 5.0);
    width.set_title("Width");
    width.set_subtitle("Percent of the window. The rest is free space on both sides");
    width.set_value(store::number("start-width", WIDTH) as f64);
    width.connect_value_notify(|row| {
        store::set("start-width", row.value() as i64);
        refresh();
    });
    group.add(&width);
    let columns = number("Columns", "start-columns".into(), (0, 12), 0, Some("Auto"));
    group.add(&columns);
    let names: Vec<_> = SIZES.iter().map(|size| size.0).collect();
    let size = adw::ComboRow::builder().title("Size").model(&gtk::StringList::new(&names)).selected(size() as u32).build();
    size.connect_selected_notify(|row| {
        store::set("start-size", row.selected() as i64);
        refresh();
    });
    // The number of columns decides it otherwise.
    columns.bind_property("value", &size, "visible").transform_to(|_, columns: f64| Some(columns == 0.0)).sync_create().build();
    group.add(&size);
    page.add(&group);
    for section in [&BOOKMARKS, &SITES] {
        let group = adw::PreferencesGroup::builder().title(section.title).build();
        group.add(&switch("Show on New Tabs", "", section.key("shown")));
        group.add(&number("Rows", section.key("rows"), if section.rows == 0 { (0, 50) } else { (1, 50) }, section.rows, (section.rows == 0).then_some("All")));
        if section.name == BOOKMARKS.name {
            group.add(&switch("Pictures of Pages", "Taken when you bookmark or visit a page, and kept on this device", "bookmark-pictures".into()));
        }
        page.add(&group);
    }
    let group = adw::PreferencesGroup::builder().title("Background").build();
    let row = adw::ActionRow::builder().title("Background Image").activatable(true).build();
    let remove = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove").valign(gtk::Align::Center).css_classes(["flat"]).build();
    row.add_suffix(&remove);
    row.add_suffix(&gtk::Image::from_icon_name("folder-open-symbolic"));
    let update = glib::clone!(#[weak] row, #[weak] remove, move || {
        let on = store::flag("start-background", false);
        row.set_subtitle(if on { "Your own image" } else { "None" });
        remove.set_visible(on);
    });
    update();
    remove.connect_clicked({ let update = update.clone(); move |_| {
        forget_background();
        refresh();
        update();
    } });
    // The settings from before both sections shared them count as well.
    let keys: Vec<String> = ["start-width", "start-columns", "start-size", "start-bookmarks-size", "bookmark-pictures", "closed-tabs"].map(String::from).into_iter()
        .chain([&BOOKMARKS, &SITES].into_iter().flat_map(|section| ["shown", "rows"].map(|what| section.key(what)))).collect();
    let weak = window.downgrade();
    row.connect_activated(move |_| if let Some(window) = weak.upgrade() { choose_background(&window, update.clone()) });
    group.add(&row);
    page.add(&group);
    let group = adw::PreferencesGroup::builder().title("List of Tabs").build();
    group.add(&number("Recently Closed Tabs", "closed-tabs".into(), (1, 100), crate::tab_list::CLOSED, None));
    page.add(&group);
    let group = adw::PreferencesGroup::new();
    let reset = adw::ButtonRow::builder().title("Reset to Defaults").build();
    reset.add_css_class("destructive-action");
    let weak = window.downgrade();
    reset.connect_activated(glib::clone!(#[weak] dialog, move |_| {
        let question = adw::AlertDialog::builder().heading("Reset This Page?")
            .body("All settings of the new tab page go back to how they were at first, and the background image is removed. Your bookmarks and history stay.")
            .default_response("cancel").close_response("cancel").build();
        question.add_responses(&[("cancel", "_Cancel"), ("reset", "_Reset")]);
        question.set_response_appearance("reset", adw::ResponseAppearance::Destructive);
        let (weak, keys, options) = (weak.clone(), keys.clone(), dialog.downgrade());
        question.connect_response(Some("reset"), move |_, _| {
            for key in &keys {
                store::set(key, ());
            }
            forget_background();
            library::bookmarks_changed();
            // It is opened again, to show the settings as they are now.
            if let Some(options) = options.upgrade() {
                options.force_close();
            }
            if let Some(window) = weak.upgrade() {
                show_options(&window);
            }
        });
        question.present(Some(&dialog));
    }));
    group.add(&reset);
    page.add(&group);
    dialog.add(&page);
    dialog.present(Some(&window.window));
}

fn add_bookmark(widget: &gtk::Button) {
    if let Some(window) = Window::of(widget) {
        library::edit_bookmark(&window, Page { url: String::new(), title: String::new() }, true);
    }
}

/// The icon that a website had when it was last visited.
pub fn saved_icon(url: &str) -> Option<gdk::Texture> {
    store::icon(&store::host(url)).and_then(|png| gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).ok())
}
pub fn icon(url: &str, size: i32) -> gtk::Image {
    let image = saved_icon(url).map_or_else(|| gtk::Image::from_icon_name("globe-website-symbolic"), |icon| gtk::Image::from_paintable(Some(&icon)));
    image.set_pixel_size(size);
    image.set_halign(gtk::Align::Center);
    image
}

/// Of the picture in a tile.
fn height(width: i32) -> i32 {
    width * 5 / 8
}

pub fn title(page: &Page) -> String {
    [&page.title, &store::host(&page.url), &page.url].into_iter().find(|text| !text.is_empty()).cloned().unwrap_or_default()
}

/// A button that loads the page, with its menu in a corner.
fn tile(page: &Page, content: &impl IsA<gtk::Widget>, items: impl Fn(&gtk::Widget, &Page) -> Vec<Vec<menu::Item>> + 'static) -> (gtk::Overlay, gtk::Button) {
    let button = gtk::Button::builder().child(content).tooltip_text(&page.url).css_classes(["card", "site"]).build();
    let url = page.url.clone();
    button.connect_clicked(move |button| if let Some(tab) = Window::of(button).and_then(|window| window.current()) {
        tab.load(&url);
    });
    let whole = gtk::Overlay::builder().child(&button).css_classes(["tile"]).build();
    let middle = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
    let url = page.url.clone();
    middle.connect_released(move |click, _, _, _| if let Some(window) = click.widget().and_then(|widget| Window::of(&widget)) {
        window.add_tab(None, false).load(&url);
    });
    whole.add_controller(middle);
    let (weak, page) = (whole.downgrade(), page.clone());
    let more = menu::button(&whole, move || weak.upgrade().map(|whole| items(whole.upcast_ref(), &page)).unwrap_or_default());
    more.set_halign(gtk::Align::End);
    more.set_valign(gtk::Align::Start);
    whole.add_overlay(&more);
    (whole, button)
}

/// The ways to open a page, for its menu.
pub fn ways_to_open(widget: &gtk::Widget, url: &str) -> Vec<menu::Item> {
    let (weak, here) = (widget.downgrade(), url.to_owned());
    let mut items: Vec<menu::Item> = vec![("Open in New _Tab", Box::new(move || if let Some(window) = weak.upgrade().and_then(|widget| Window::of(&widget)) {
        window.add_tab(None, false).load(&here);
    }))];
    for (label, private) in [("Open in New _Window", false), ("Open in New _Incognito Window", true)] {
        let url = url.to_owned();
        items.push((label, Box::new(move || {
            let window = app::new_empty_window(private);
            window.add_tab(None, true).load(&url);
            window.present();
        })));
    }
    items
}

/// The menu of a bookmark.
pub fn bookmark_items(widget: &gtk::Widget, page: &Page) -> Vec<Vec<menu::Item>> {
    let (weak, edited) = (widget.downgrade(), page.clone());
    let (url, copied, from) = (page.url.clone(), page.url.clone(), widget.downgrade());
    vec![ways_to_open(widget, &page.url), vec![
        ("_Edit…", Box::new(move || if let Some(window) = weak.upgrade().and_then(|widget| Window::of(&widget)) { library::edit_bookmark(&window, edited.clone(), false) })),
        ("_Copy Address", Box::new(move || if let Some(widget) = from.upgrade() { menu::copy(&widget, &copied) })),
    ], vec![
        ("_Remove", Box::new(move || {
            store::set_bookmark(&url, None);
            library::bookmarks_changed();
        })),
    ]]
}

fn bookmark_tile(page: &Page, width: i32, height: i32) -> (gtk::Overlay, adw::Bin) {
    let picture = adw::Bin::builder().child(&icon(&page.url, 32)).width_request(width).height_request(height).vexpand(true).overflow(gtk::Overflow::Hidden).css_classes(["picture"]).build();
    let name = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(6).css_classes(["name"]).build();
    name.append(&icon(&page.url, 16));
    name.append(&gtk::Label::builder().label(title(page)).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).width_chars(1).max_width_chars(1).hexpand(true).build());
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&picture);
    content.append(&name);
    let (whole, button) = tile(page, &content, bookmark_items);
    button.add_css_class("bookmark");

    // It goes to where it is dropped.
    let drag = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).propagation_phase(gtk::PropagationPhase::Capture).build();
    let url = page.url.clone();
    drag.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&url.to_value())));
    drag.connect_drag_begin(|source, _| if let Some(widget) = source.widget() {
        source.set_icon(Some(&gtk::WidgetPaintable::new(Some(&widget)).current_image()), widget.width() / 2, widget.height() / 2);
    });
    // A finger scrolls the page, and opens the menu when it stays.
    let input = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    input.connect_event(glib::clone!(#[weak] drag, #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
        match event.event_type() {
            gdk::EventType::TouchBegin => drag.set_propagation_phase(gtk::PropagationPhase::None),
            gdk::EventType::ButtonPress => drag.set_propagation_phase(gtk::PropagationPhase::Capture),
            _ => {}
        }
        glib::Propagation::Proceed
    }));
    whole.add_controller(input);
    button.add_controller(drag);
    let drop = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
    let url = page.url.clone();
    drop.connect_drop(move |_, value, _, _| {
        let moved = value.get::<String>().is_ok_and(|dragged| store::move_bookmark(&dragged, &url));
        if moved {
            // The tile that is dropped on must not go away before this has returned.
            glib::idle_add_local_once(library::bookmarks_changed);
        }
        moved
    });
    whole.add_controller(drop);
    (whole, picture)
}

fn add_tile(width: i32, height: i32) -> (gtk::Button, gtk::Image) {
    let picture = gtk::Image::builder().icon_name("list-add-symbolic").pixel_size(32).width_request(width).height_request(height).vexpand(true).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&picture);
    content.append(&gtk::Label::builder().label("Add Bookmark").ellipsize(gtk::pango::EllipsizeMode::End).width_chars(1).max_width_chars(1).hexpand(true).css_classes(["name"]).build());
    let button = gtk::Button::builder().child(&content).css_classes(["card", "site", "bookmark", "add"]).build();
    button.connect_clicked(add_bookmark);
    (button, picture)
}

fn site_tile(page: &Page, width: i32, compact: bool) -> gtk::Overlay {
    let host = store::host(&page.url);
    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).valign(gtk::Align::Center).build();
    let image = icon(&page.url, 32);
    image.add_css_class("site-icon");
    content.append(&image);
    content.set_width_request(width - 24);
    let label = |text: &str, classes: &[&str]| gtk::Label::builder().label(text).ellipsize(gtk::pango::EllipsizeMode::End)
        .width_chars(1).max_width_chars(1).hexpand(true).css_classes(classes.to_vec()).build();
    content.append(&label(&title(page), &["heading"]));
    if !compact {
        content.append(&label(&host, &["caption", "dim-label"]));
    }
    let (whole, button) = tile(page, &content, |widget, page| {
        let (added, copied, from, host) = (page.clone(), page.url.clone(), widget.downgrade(), store::host(&page.url));
        vec![ways_to_open(widget, &page.url), vec![
            ("Add to _Bookmarks", Box::new(move || {
                library::add_bookmark(&added.url, &title(&added));
            })),
            ("_Copy Address", Box::new(move || if let Some(widget) = from.upgrade() { menu::copy(&widget, &copied) })),
        ], vec![
            ("_Delete Website From History", Box::new(move || app::forget_site(&host))),
        ]]
    });
    if compact {
        button.add_css_class("compact");
    }
    whole
}
