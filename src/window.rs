// SPDX-License-Identifier: GPL-3.0-or-later
//! A browser window, laid out as GNOME Web is: one header bar with the address in the middle and tabs below it.
//! In a narrow window the bar goes to the bottom, with its buttons in a row below it, and bookmarks slide in from the side.
use crate::{app, bookmarks_bar, closed, dialogs, downloads, engine, extensions, ffi, keyboard, library, location::Location, preferences, screenshot, shortcuts, side_panel, side_tabs::{self, Place, Shape, SideTabs}, store::{self, Style}, tab::{self, Tab}, tab_drag, tab_list::TabList, tab_strip::{self, TabStrip}, theme, tiny_tabs};
use adw::prelude::*;
use gtk::{gio, glib};
use std::{cell::{Cell, RefCell}, rc::Rc, time::{Duration, Instant}};

/// A little longer than the animation of the overview.
const OVERVIEW_CLOSES: Duration = Duration::from_millis(600);
const HIDDEN_RESIZE_WAIT: Duration = Duration::from_millis(200);

pub struct Inner {
    pub window: adw::ApplicationWindow,
    pub toasts: adw::ToastOverlay,
    pub private: bool,
    pub closing: Cell<bool>,
    /// The tabs that the window had when it began to close, which of them was shown, and those that did close.
    order: RefCell<Vec<gtk::Widget>>,
    shown_last: Cell<usize>,
    gone: RefCell<Vec<(usize, closed::Tab)>>,
    /// The entry of the last tab among the closed ones, unless the window closed with it.
    last_closed: Cell<Option<u64>>,
    pub tab_list: TabList,
    pub extensions: extensions::Toolbar,
    pub tabs: adw::TabView,
    /// The tab that was selected last.
    shown: RefCell<std::rc::Weak<tab::Inner>>,
    overview: adw::TabOverview,
    toolbar: adw::ToolbarView,
    pub location: Location,
    find_bar: gtk::SearchBar,
    find_entry: gtk::SearchEntry,
    find_case: gtk::ToggleButton,
    find_count: gtk::Label,
    sidebar: adw::OverlaySplitView,
    bookmarks: library::Bookmarks,
    bookmarks_bar: bookmarks_bar::Bar,
    /// Around the pages, with the sidebar of an extension next to them.
    pub side_place: gtk::Box,
    header: adw::HeaderBar,
    header_places: [adw::Bin; 2],
    /// The buttons of the header bar, which a narrow window has at the bottom.
    header_buttons: [gtk::Box; 2],
    overview_button: gtk::Button,
    bottom_buttons: gtk::Revealer,
    restore: gtk::Button,
    menu_buttons: [gtk::MenuButton; 2],
    downloads_buttons: [gtk::MenuButton; 2],
    narrow: Cell<bool>,
    /// The tabs and the button for a new one, which are in the strip or in places of their own.
    pub bar: adw::TabBar,
    bar_place: adw::Bin,
    new_tab: gtk::Button,
    strip: TabStrip,
    side: SideTabs,
    /// Keeps the page beside the rail.
    rail_space: gtk::Box,
    /// The buttons of the window in the toolbar while there is a sidebar, and what opens that from there.
    side_controls: [gtk::WindowControls; 2],
    side_toggle: [gtk::Widget; 2],
    /// The window is too small for an open sidebar.
    tight: Cell<bool>,
    content: gtk::Box,
    page_place: gtk::Overlay,
    chip: gtk::Label,
    address_clamp: adw::Clamp,
    address_place: gtk::Box,
    /// Whether the window is laid out like that of Chrome, and whether the button for reloading is where that has it.
    style: Cell<Style>,
    /// The buttons whose icons are not the same in all styles, with the names of these.
    styled: [(gtk::Button, &'static str, &'static str); 4],
    forward: gtk::Button,
    library: gtk::Button,
    /// Round off the page in the style of Edge.
    corners: [gtk::Box; 4],
    reload_moved: Cell<bool>,
    menu_tab: RefCell<Option<adw::TabPage>>,
    resizing: Cell<Option<glib::SourceId>>,
    /// What the engine knows of the window, and whether it will hear of changes soon.
    reported: RefCell<Option<Report>>,
    reporting: Cell<bool>,
}

/// What extensions can see of a window.
#[derive(PartialEq)]
struct Report {
    views: Vec<u64>,
    pinned: usize,
    current: i64,
    state: i32,
    size: (i32, i32),
    focused: bool,
    closing: bool,
}

#[derive(Clone)]
pub struct Window(Rc<Inner>);
impl std::ops::Deref for Window {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
/// A window that something in it can refer to without keeping it alive.
#[derive(Clone)]
pub struct WeakWindow(std::rc::Weak<Inner>);
impl WeakWindow {
    pub fn upgrade(&self) -> Option<Window> {
        self.0.upgrade().map(Window)
    }
}
impl PartialEq for Window {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

fn button(icon: &str, tooltip: &str, action: &str) -> gtk::Button {
    gtk::Button::builder().icon_name(icon).tooltip_text(tooltip).action_name(action).build()
}

fn menu(sections: &[&[(&str, &str)]]) -> gio::Menu {
    let menu = gio::Menu::new();
    for entries in sections {
        menu.append_section(None, &shortcuts::menu_section(entries));
    }
    menu
}

/// Edge only has this button while there is somewhere to go.
fn show_forward(forward: &gtk::Button) {
    forward.set_visible(Style::of(forward) != Style::Edge || forward.is_sensitive());
}

fn menu_button() -> gtk::MenuButton {
    let main = menu(&[
        &[("_New Window", "app.new-window"), ("New _Incognito Window", "app.new-private-window"), ("Reopen Closed _Tab", "win.reopen-tab"), ("_Fullscreen", "win.fullscreen")],
        &[("Histo_ry", "win.history"), ("_Downloads", "win.downloads")],
        &[("Pr_eferences", "app.preferences"), ("_Keyboard Shortcuts", "app.shortcuts"), ("_About Globe", "app.about")],
    ]);
    if let Some(library) = main.item_link(1, gio::MENU_LINK_SECTION).and_downcast::<gio::Menu>() {
        library.append_submenu(Some("E_xtensions (Experimental)"), &menu(&[&[("_Get Extensions", "win.get-extensions"), ("_Manage Extensions", "win.extensions")]]));
    }
    gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main Menu").menu_model(&main).build()
}

impl Window {
    pub fn of(widget: &impl IsA<gtk::Widget>) -> Option<Self> {
        let root = widget.root()?;
        app::windows().into_iter().find(|window| window.window.upcast_ref::<gtk::Root>() == &root)
    }

    pub fn new(application: &adw::Application, private: bool) -> Self {
        let tabs = adw::TabView::new();
        // These are among Globe's own shortcuts, which the user can change.
        tabs.remove_shortcuts(adw::TabViewShortcuts::CONTROL_TAB | adw::TabViewShortcuts::CONTROL_SHIFT_TAB | adw::TabViewShortcuts::CONTROL_PAGE_UP | adw::TabViewShortcuts::CONTROL_PAGE_DOWN);
        let bar = adw::TabBar::builder().view(&tabs).build();
        tiny_tabs::allow(&bar);
        let location = Location::new(private);
        let header = adw::HeaderBar::new();
        let menu_buttons = [menu_button(), menu_button()];
        let downloads_buttons = [downloads::button(), downloads::button()];

        let row = || gtk::Box::builder().spacing(6).build();
        let (start, end) = (row(), row());
        start.add_css_class("buttons");
        end.add_css_class("buttons");
        let back = button("go-previous-symbolic", "Back", "win.back");
        let forward = button("go-next-symbolic", "Forward", "win.forward");
        start.append(&back);
        start.append(&forward);
        let new_tab = button("tab-new-symbolic", "New Tab", "win.new-tab");
        start.append(&new_tab);
        let tab_list = TabList::new();
        start.append(&tab_list.button);
        let extensions = extensions::Toolbar::new();
        end.append(&extensions.root);
        end.append(&extensions.lists[0]);
        end.append(&downloads_buttons[0]);
        let overview_button = button("view-grid-symbolic", "View All Tabs", "win.overview");
        end.append(&overview_button);
        let library = button("globe-library-symbolic", "Bookmarks", "win.bookmarks");
        end.append(&library);
        // The other layout has a picture in the header bar for this.
        let chip = gtk::Label::builder().label("Incognito").valign(gtk::Align::Center).visible(false).css_classes(["incognito-chip"]).build();
        end.append(&chip);
        end.append(&menu_buttons[0]);
        let restore = button("view-restore-symbolic", "Exit Fullscreen", "win.fullscreen");
        restore.set_visible(false);
        let side_controls = [gtk::PackType::Start, gtk::PackType::End].map(tab_strip::window_controls);
        side_controls.iter().for_each(|controls| controls.set_visible(false));
        header.pack_start(&side_controls[0]);
        header.pack_start(&start);
        header.pack_end(&side_controls[1]);
        header.pack_end(&restore);
        header.pack_end(&end);
        let clamp = adw::Clamp::builder().maximum_size(860).tightening_threshold(560).hexpand(true).child(&location.root).build();
        let address_place = gtk::Box::builder().hexpand(true).build();
        address_place.append(&clamp);
        header.set_title_widget(Some(&address_place));
        let header_places = [adw::Bin::new(), adw::Bin::new()];
        header_places[0].set_child(Some(&header));
        header_places[1].set_visible(false);

        let bottom = gtk::Box::builder().homogeneous(true).css_classes(["toolbar"]).build();
        let below = [button("go-previous-symbolic", "Back", "win.back"), button("go-next-symbolic", "Forward", "win.forward")];
        below.iter().for_each(|button| bottom.append(button));
        bottom.append(&adw::TabButton::builder().view(&tabs).action_name("win.overview").tooltip_text("View All Tabs").build());
        bottom.append(&button("globe-library-symbolic", "Bookmarks", "win.bookmarks"));
        bottom.append(&extensions.lists[1]);
        bottom.append(&menu_buttons[1]);
        bottom.append(&downloads_buttons[1]);
        let bottom_buttons = gtk::Revealer::builder().child(&bottom).transition_type(gtk::RevealerTransitionType::SlideUp).visible(false).reveal_child(true).build();

        let find_entry = gtk::SearchEntry::builder().placeholder_text("Find in page").width_chars(8).max_width_chars(32).hexpand(true).build();
        shortcuts::keep_from(&find_entry);
        let find_count = gtk::Label::builder().css_classes(["dim-label", "numeric"]).ellipsize(gtk::pango::EllipsizeMode::End).width_chars(9).build();
        let find_case = gtk::ToggleButton::builder().label("Aa").tooltip_text("Match Case").build();
        let find_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        find_box.append(&find_entry);
        find_box.append(&find_count);
        find_box.append(&button("go-up-symbolic", "Previous Match", "win.find-previous"));
        find_box.append(&button("go-down-symbolic", "Next Match", "win.find-next"));
        find_box.append(&find_case);
        let find_bar = gtk::SearchBar::builder().child(&find_box).show_close_button(true).build();
        find_bar.connect_entry(&find_entry);

        // Of what is at the top, a narrow window only has this.
        find_bar.connect_search_mode_enabled_notify(|bar| if let Some(root) = bar.root() {
            if bar.is_search_mode() { root.add_css_class("finding") } else { root.remove_css_class("finding") }
        });

        let toasts = adw::ToastOverlay::new();
        let page = gtk::Overlay::builder().child(&tabs).build();
        let corners = [(gtk::Align::Start, gtk::Align::Start), (gtk::Align::End, gtk::Align::Start), (gtk::Align::Start, gtk::Align::End), (gtk::Align::End, gtk::Align::End)].map(|(x, y)| {
            // They do not follow the direction of the text.
            let corner = gtk::Box::builder().halign(x).valign(y).can_target(false).visible(false).css_classes(["page-corner"]).build();
            corner.set_direction(gtk::TextDirection::Ltr);
            corner.add_css_class(if y == gtk::Align::Start { "top" } else { "bottom" });
            corner.add_css_class(if x == gtk::Align::Start { "left" } else { "right" });
            page.add_overlay(&corner);
            corner
        });
        toasts.set_child(Some(&page));
        toasts.add_css_class("page-place");
        let toolbar = adw::ToolbarView::builder().top_bar_style(adw::ToolbarStyle::RaisedBorder).bottom_bar_style(adw::ToolbarStyle::RaisedBorder).css_classes(["browser"]).build();
        let strip = TabStrip::new(&tabs);
        let [back_below, forward_below] = below;
        let (previous, next) = ("go-previous-symbolic", "go-next-symbolic");
        let styled = [(back, "back", previous), (forward.clone(), "forward", next), (back_below, "back", previous), (forward_below, "forward", next)];
        forward.connect_sensitive_notify(|forward| show_forward(forward));
        let bar_place = adw::Bin::builder().child(&bar).build();
        toolbar.add_top_bar(&strip.root);
        toolbar.add_top_bar(&header_places[0]);
        toolbar.add_top_bar(&bar_place);
        let bookmarks_bar = bookmarks_bar::Bar::new();
        toolbar.add_top_bar(&bookmarks_bar.root);
        toolbar.add_top_bar(&find_bar);
        toolbar.add_bottom_bar(&header_places[1]);
        toolbar.add_bottom_bar(&bottom_buttons);
        toasts.set_hexpand(true);
        let side_place = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let rail_space = gtk::Box::builder().width_request(side_tabs::RAIL).visible(false).build();
        side_place.append(&rail_space);
        side_place.append(&toasts);
        // The rail is over the page when it is wide.
        let page_place = gtk::Overlay::builder().child(&side_place).build();
        toolbar.set_content(Some(&page_place));
        toolbar.set_hexpand(true);
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        content.append(&toolbar);
        let side = SideTabs::new(&tabs);
        let side_toggle = [side_tabs::toggle_button().upcast::<gtk::Widget>(), gtk::Separator::builder().orientation(gtk::Orientation::Vertical).css_classes(["side-line"]).build().upcast()];
        let overview = adw::TabOverview::builder().view(&tabs).child(&content).enable_new_tab(true).secondary_menu(&menu(&[
            &[("_New Window", "app.new-window"), ("New _Incognito Window", "app.new-private-window")],
            &[("Reopen Closed _Tab", "win.reopen-tab")],
        ])).build();
        let bookmarks = library::Bookmarks::new();
        let sidebar = adw::OverlaySplitView::builder().content(&overview).sidebar(&bookmarks.root).sidebar_position(gtk::PackType::End)
            .max_sidebar_width(360.0).collapsed(true).show_sidebar(false).build();

        let window = adw::ApplicationWindow::builder().application(application).title("Globe").content(&sidebar)
            .default_width(store::number("window-width", 1100) as i32).default_height(store::number("window-height", 760) as i32)
            .width_request(320).height_request(294).build();
        window.add_css_class("browser");
        let style = adw::StyleManager::default();
        let update = glib::clone!(#[weak] window, move |style: &adw::StyleManager| {
            if style.is_dark() { window.add_css_class("dark") } else { window.remove_css_class("dark") }
        });
        update(&style);
        // The window's signals go away with it, those of the style manager do not.
        let handler = style.connect_dark_notify(update);
        let handler = RefCell::new(Some(handler));
        window.connect_destroy(move |_| if let Some(handler) = handler.take() { style.disconnect(handler) });
        if private {
            window.add_css_class("incognito");
        } else if store::flag("window-maximized", false) {
            window.maximize();
        }
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 600px").unwrap());
        narrow.add_setter(&bar, "visible", Some(&false.to_value()));
        // The find bar takes its width also while it is hidden, and phones are only 360 wide, or less.
        narrow.add_setter(&find_entry, "width-chars", Some(&4.to_value()));
        narrow.add_setter(&find_count, "width-chars", Some(&(-1).to_value()));
        narrow.add_setter(&find_box, "spacing", Some(&3.to_value()));

        let this = Window(Rc::new(Inner {
            window, toasts, private, closing: Cell::new(false), order: Default::default(), shown_last: Default::default(), gone: Default::default(), last_closed: Default::default(), tab_list, extensions, tabs, shown: Default::default(), overview, toolbar, location, find_bar, find_entry, find_case, find_count,
            sidebar, bookmarks, bookmarks_bar, side_place, header, header_places, header_buttons: [start, end], overview_button, bottom_buttons, restore, menu_buttons, downloads_buttons,
            narrow: Cell::new(false), bar, bar_place, new_tab, strip, side, rail_space, side_controls, side_toggle, tight: Default::default(), content, page_place, chip, address_clamp: clamp, address_place, style: Cell::new(Style::Gnome), styled, forward, library, corners, reload_moved: Cell::new(false), menu_tab: RefCell::new(None), resizing: Default::default(), reported: Default::default(), reporting: Default::default(),
        }));
        for on in [true, false] {
            let change = this.weakly(move |window, ()| window.set_narrow(on));
            if on { narrow.connect_apply(move |_| change(())) } else { narrow.connect_unapply(move |_| change(())) };
        }
        // Only the last one that fits counts, and that is the narrow one.
        let tight = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 820px").unwrap());
        for on in [true, false] {
            let change = this.weakly(move |window, ()| {
                window.tight.set(on);
                window.lay_out();
            });
            if on { tight.connect_apply(move |_| change(())) } else { tight.connect_unapply(move |_| change(())) };
        }
        this.window.add_breakpoint(tight);
        this.window.add_breakpoint(narrow);
        shortcuts::add_to(&this.window);
        keyboard::watch(&this.window);
        this.add_actions();
        this.connect_tabs();
        this.connect_find();
        this.connect_window();
        this.lay_out();
        this
    }

    pub fn downgrade(&self) -> WeakWindow {
        WeakWindow(Rc::downgrade(&self.0))
    }

    /// Runs a callback with the window, for as long as the window exists.
    /// Finds the window again, if it still exists.
    pub fn weak(&self) -> impl Fn() -> Option<Window> + 'static {
        let weak = Rc::downgrade(&self.0);
        move || weak.upgrade().map(Window)
    }
    fn weakly<A>(&self, run: impl Fn(&Window, A) + 'static) -> impl Fn(A) + 'static {
        let weak = Rc::downgrade(&self.0);
        move |argument| if let Some(inner) = weak.upgrade() {
            run(&Window(inner), argument)
        }
    }

    fn add_actions(&self) {
        let add = |name: &str, run: fn(&Window)| {
            let action = gio::SimpleAction::new(name, None);
            let run = self.weakly(move |window, ()| run(window));
            action.connect_activate(move |_, _| run(()));
            self.window.add_action(&action);
        };
        fn on_view(window: &Window, run: impl Fn(u64)) {
            if let Some(tab) = window.current().filter(|tab| tab.view() != 0) {
                run(tab.view());
            }
        }
        add("new-tab", |w| {
            w.overview.set_open(false);
            w.open_new_tab();
            w.focus_location();
        });
        add("close-tab", |w| if let Some(page) = w.tabs.selected_page() { w.tabs.close_page(&page) });
        add("reopen-tab", |w| closed::reopen(w, None));
        add("previous-tab", |w| if !w.tabs.select_previous_page() && w.tabs.n_pages() > 0 {
            w.tabs.set_selected_page(&w.tabs.nth_page(w.tabs.n_pages() - 1));
        });
        add("next-tab", |w| if !w.tabs.select_next_page() && w.tabs.n_pages() > 0 {
            w.tabs.set_selected_page(&w.tabs.nth_page(0));
        });
        add("overview", |w| w.overview.set_open(!w.overview.is_open()));
        add("search-tabs", |w| if w.narrow.get() {
            // The button is not there, but the overview has a search as well.
            w.overview.set_open(true);
        } else {
            w.show_bars(true);
            w.tab_list.button.popup();
        });
        add("tab-sidebar", |w| match w.side.shape() {
            Shape::Hidden => {}
            // There is no room beside the page, but over it.
            Shape::Rail(_) if w.tight.get() => w.side.set_wide(!w.side.is_wide()),
            shape => {
                store::set("tabs-sidebar-closed", matches!(shape, Shape::Open(_)));
                app::windows().iter().for_each(Window::lay_out);
            }
        });
        add("focus-location", Window::focus_location);
        add("back", |w| on_view(w, |view| unsafe { ffi::gb_view_go(view, -1) }));
        add("forward", |w| on_view(w, |view| unsafe { ffi::gb_view_go(view, 1) }));
        add("home", |w| { w.open_new_tab(); });
        add("reload", |w| if let Some(tab) = w.current() { tab.reload(false) });
        add("reload-bypass-cache", |w| if let Some(tab) = w.current() { tab.reload(true) });
        add("stop", |w| {
            if w.sidebar.shows_sidebar() {
                w.close_sidebar();
            } else if w.find_bar.is_search_mode() {
                w.find_bar.set_search_mode(false);
            } else {
                on_view(w, |view| unsafe { ffi::gb_view_stop(view) });
            }
        });
        add("find", |w| if w.current().is_some_and(|tab| tab.view() != 0) {
            w.find_bar.set_search_mode(true);
            w.find_entry.grab_focus();
            w.find_entry.select_region(0, -1);
            keyboard::show_for(&w.find_entry);
        });
        add("find-next", |w| on_view(w, |view| unsafe { ffi::gb_view_find_step(view, 1) }));
        add("find-previous", |w| on_view(w, |view| unsafe { ffi::gb_view_find_step(view, -1) }));
        add("zoom-in", |w| on_view(w, |view| unsafe { ffi::gb_view_zoom(view, 1) }));
        add("zoom-out", |w| on_view(w, |view| unsafe { ffi::gb_view_zoom(view, -1) }));
        add("zoom-reset", |w| on_view(w, |view| unsafe { ffi::gb_view_zoom(view, 0) }));
        add("mute", |w| on_view(w, |view| unsafe { ffi::gb_view_toggle_mute(view) }));
        add("view-source", |w| on_view(w, |view| unsafe { ffi::gb_view_edit(view, 9) }));
        add("bookmark", Window::bookmark);
        add("site-settings", |w| w.add_tab(None, true).load("about:settings"));
        add("security", |w| if let Some(tab) = w.current() { dialogs::security(w, &tab) });
        add("bookmarks", |w| w.sidebar.set_show_sidebar(!w.sidebar.shows_sidebar()));
        add("history", library::show_history);
        add("downloads", library::show_downloads);
        add("screenshot", |w| if let Some(tab) = w.current() { screenshot::start(&tab) });
        fn open(w: &Window, address: &str) {
            w.current().filter(Tab::is_start_page).unwrap_or_else(|| w.add_tab(None, true)).load(address);
        }
        add("extensions", |w| open(w, "about:extensions"));
        add("get-extensions", |w| open(w, "https://addons.mozilla.org/firefox/extensions/"));
        add("menu", |w| {
            w.show_bars(true);
            w.menu_buttons[w.narrow.get() as usize].popup();
        });
        add("fullscreen", |w| w.window.set_fullscreened(!w.window.is_fullscreen()));
        add("leave-fullscreen", |w| w.window.unfullscreen());
        fn menu_page(window: &Window) -> Option<adw::TabPage> {
            window.menu_tab.borrow().clone().or_else(|| window.tabs.selected_page())
        }
        add("tabs-vertical", |_| {
            if Place::chosen() == Place::Top { Place::Side.choose() } else { Place::Top.choose() }
            app::windows().iter().for_each(Window::lay_out);
        });
        add("tab-duplicate", |w| if let Some(tab) = menu_page(w).and_then(|page| app::tab_with_root(&page.child())) {
            let url = tab.url.borrow().clone();
            let new = w.add_tab(Some(&tab), true);
            if !url.is_empty() {
                new.load(&url);
            }
        });
        add("tab-pin", |w| if let Some(page) = menu_page(w) { w.tabs.set_page_pinned(&page, !page.is_pinned()) });
        add("tab-close-others", |w| if let Some(page) = menu_page(w) { w.tabs.close_other_pages(&page) });
        add("tab-close-after", |w| if let Some(page) = menu_page(w) { w.tabs.close_pages_after(&page) });
        add("tab-close", |w| if let Some(page) = menu_page(w) { w.tabs.close_page(&page) });
    }

    fn connect_tabs(&self) {
        let menu = gio::Menu::new();
        let after = if gtk::Widget::default_direction() == gtk::TextDirection::Rtl { "Close Tabs to the _Left" } else { "Close Tabs to the _Right" };
        for entries in [&[("_Duplicate", "win.tab-duplicate"), ("_Pin or Unpin", "win.tab-pin")][..], &[("Close _Other Tabs", "win.tab-close-others"), (after, "win.tab-close-after"), ("_Close", "win.tab-close")]] {
            let section = gio::Menu::new();
            for (label, action) in entries {
                section.append(Some(label), Some(action));
            }
            menu.append_section(None, &section);
        }
        self.tabs.set_menu_model(Some(&menu));
        let closing = menu.item_link(1, gio::MENU_LINK_SECTION).and_downcast::<gio::Menu>().expect("it has a second section");
        let vertical = gio::Menu::new();
        menu.insert_section(1, None, &vertical);
        let set_menu = self.weakly(move |window, page: Option<adw::TabPage>| {
            if page.is_some() {
                vertical.remove_all();
                vertical.append(Some(if Place::chosen() == Place::Top { "Show Tabs _Vertically" } else { "Show Tabs at the _Top" }), Some("win.tabs-vertical"));
            }
            if let Some(page) = &page {
                let label = if window.side.shape() == Shape::Hidden { after } else { "Close Tabs _Below" };
                closing.remove(1);
                closing.insert(1, Some(label), Some("win.tab-close-after"));
                for (name, on) in [("tab-close-others", window.tabs.n_pages() > 1), ("tab-close-after", window.tabs.page_position(page) + 1 < window.tabs.n_pages())] {
                    if let Some(action) = window.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                        action.set_enabled(on);
                    }
                }
            }
            window.menu_tab.replace(page);
        });
        self.tabs.connect_setup_menu(move |_, page| set_menu(page.cloned()));

        let selected = self.weakly(|window, ()| window.selection_changed());
        self.tabs.connect_selected_page_notify(move |_| selected(()));

        let weak = Rc::downgrade(&self.0);
        self.tabs.connect_close_page(move |view, page| {
            let Some(tab) = app::tab_with_root(&page.child()) else { return glib::Propagation::Proceed };
            // A pinned tab does not close by accident.
            if page.is_pinned() && weak.upgrade().is_some_and(|window| !window.closing.get()) && !tab.closed.get() {
                view.close_page_finish(page, false);
                return glib::Propagation::Stop;
            }
            let unresponsive = tab.close_requested.get().is_some_and(|at| at.elapsed() > Duration::from_secs(2)) && tab.dialog.borrow().is_none();
            if tab.view() == 0 || tab.closed.get() || tab.has(engine::CRASHED) || unresponsive {
                return glib::Propagation::Proceed;
            }
            // The page may ask to stay. If it does not, the engine reports that it is closed.
            tab.close_requested.set(Some(Instant::now()));
            unsafe { ffi::gb_view_request_close(tab.view()) };
            view.close_page_finish(page, false);
            glib::Propagation::Stop
        });
        let emptied = self.weakly(|window, ()| if window.tabs.n_pages() == 0 && !window.tabs.is_transferring_page() {
            window.keep_closed(false);
            app::window_was_emptied(window, window.last_closed.get());
            window.report(true);
            window.window.destroy();
            // GTK would only tell that the window is gone after the last reference to it, which the app has.
            app::window_closed(window);
        });
        let emptied = Rc::new(emptied);
        let detached = self.weakly(|window, page: adw::TabPage| {
            window.report_soon();
            if window.tabs.is_transferring_page() {
                tab_drag::detached(&page, window.private);
                return;
            }
            if let Some(tab) = app::tab_with_root(&page.child()) {
                window.keep_tab(&tab);
                app::unregister(&tab);
                tab.close_popover();
                tab.page.detach();
            }
        });
        self.tabs.connect_page_detached({ let emptied = emptied.clone(); move |view, page, _| {
            detached(page.clone());
            // Only now the last tab is among those that closed with the window.
            if view.n_pages() == 0 {
                emptied(());
            }
        } });
        let reordered = self.weakly(|window, ()| window.report_soon());
        self.tabs.connect_page_reordered(move |_, _, _| reordered(()));
        let pinned = self.weakly(|window, ()| window.report_soon());
        self.tabs.connect_n_pinned_pages_notify(move |_| pinned(()));
        self.tabs.connect_is_transferring_page_notify(move |view| if view.n_pages() == 0 && !view.is_transferring_page() {
            // Whoever moves the tab is not done with this window yet.
            let emptied = emptied.clone();
            glib::idle_add_local_once(move || emptied(()));
        });
        tab_drag::watch(self, &self.strip.root, &self.bar);
        // Files open where no page can take them, such as over the tabs or the start page.
        let drop = gtk::DropTarget::new(gtk::gdk::FileList::static_type(), gtk::gdk::DragAction::COPY);
        let dropped = self.weakly(|window, files: gtk::gdk::FileList| for file in files.files() {
            window.current().filter(Tab::is_start_page).unwrap_or_else(|| window.add_tab(None, true)).load(&file.uri());
        });
        drop.connect_drop(move |_, value, _, _| value.get().map(&dropped).is_ok());
        self.window.add_controller(drop);
        // A tab that was dragged away leaves the window empty as well.
        let attached = self.weakly(|window, page: adw::TabPage| if let Some(tab) = app::tab_with_root(&page.child()) { window.tab_changed(&tab) });
        self.tabs.connect_page_attached(move |_, page, _| attached(page.clone()));
        let private = self.private;
        self.tabs.connect_create_window(move |_| {
            let window = app::new_empty_window(private);
            window.present();
            Some(window.tabs.clone())
        });
        self.tabs.connect_indicator_activated(|_, page| if let Some(tab) = app::tab_with_root(&page.child()).filter(|tab| tab.view() != 0) {
            unsafe { ffi::gb_view_toggle_mute(tab.view()) };
        });
        let weak = Rc::downgrade(&self.0);
        self.overview.connect_open_notify(move |overview| {
            if overview.is_open() {
                if let Some(inner) = weak.upgrade() {
                    Window(inner).all_tabs().iter().for_each(|tab| tab.page.set_in_overview(true));
                }
                return;
            }
            // The small pictures are still seen while the overview closes.
            let weak = weak.clone();
            glib::timeout_add_local_once(OVERVIEW_CLOSES, move || if let Some(inner) = weak.upgrade()
                && !inner.overview.is_open()
            {
                Window(inner).all_tabs().iter().for_each(|tab| tab.page.set_in_overview(false));
            });
        });
        let weak = Rc::downgrade(&self.0);
        self.overview.connect_create_tab(move |_| {
            let window = Window(weak.upgrade().expect("the overview is part of its window"));
            let tab = window.open_new_tab();
            let page = window.tabs.page(&tab.root);
            // The overview takes the focus along as it closes.
            let (weak, opened) = (weak.clone(), page.clone());
            glib::timeout_add_local_once(OVERVIEW_CLOSES, move || if let Some(window) = weak.upgrade().map(Window)
                && !window.overview.is_open()
                && window.tabs.selected_page().is_some_and(|page| page == opened)
                && window.window.visible_dialog().is_none()
                && !gtk::prelude::GtkWindowExt::focus(&window.window).is_some_and(|focus| focus.is::<gtk::Text>() && focus.is_mapped())
            {
                window.focus_location();
            });
            page
        });
    }

    fn connect_find(&self) {
        let search = self.weakly(|window, ()| {
            let Some(tab) = window.current().filter(|tab| tab.view() != 0) else { return };
            let text = window.find_entry.text();
            if text.is_empty() {
                window.find_count.set_label("");
                unsafe { ffi::gb_view_find_end(tab.view()) };
            } else {
                engine::find(tab.view(), &text, window.find_case.is_active());
            }
        });
        let search = Rc::new(search);
        self.find_entry.connect_search_changed({ let search = search.clone(); move |_| search(()) });
        self.find_case.connect_toggled(move |_| search(()));
        let step = Rc::new(self.weakly(|window, direction: i32| if let Some(tab) = window.current().filter(|tab| tab.view() != 0) {
            unsafe { ffi::gb_view_find_step(tab.view(), direction) };
        }));
        self.find_entry.connect_activate({ let step = step.clone(); move |_| step(1) });
        self.find_entry.connect_next_match({ let step = step.clone(); move |_| step(1) });
        self.find_entry.connect_previous_match(move |_| step(-1));
        let ended = self.weakly(|window, ()| if let Some(tab) = window.current().filter(|tab| tab.view() != 0) {
            unsafe { ffi::gb_view_find_end(tab.view()) };
            tab.page.grab_focus();
        });
        self.find_bar.connect_search_mode_enabled_notify(move |bar| if !bar.is_search_mode() {
            ended(());
        });
    }

    fn connect_window(&self) {
        let weak = Rc::downgrade(&self.0);
        self.window.connect_close_request(move |_| {
            let Some(window) = weak.upgrade().map(Window) else { return glib::Propagation::Proceed };
            window.close_all_tabs();
            glib::Propagation::Stop
        });
        for property in ["is-active", "fullscreened", "maximized", "suspended", "default-width", "default-height"] {
            let changed = self.weakly(move |window, ()| {
                window.report_soon();
                if property == "default-width" {
                    side_panel::arrange(window);
                }
            });
            self.window.connect_notify_local(Some(property), move |_, _| changed(()));
        }
        let shown = self.weakly(|window, ()| window.report_soon());
        self.window.connect_map(move |_| shown(()));
        let fullscreen = self.weakly(|window, ()| {
            let on = window.window.is_fullscreen();
            window.lay_out();
            window.restore.set_visible(on);
            window.toolbar.set_extend_content_to_top_edge(on);
            window.toolbar.set_extend_content_to_bottom_edge(on);
            window.show_bars(!on);
            if let Some(tab) = window.current().filter(|tab| tab.view() != 0) {
                unsafe { ffi::gb_view_set_fullscreen(tab.view(), on) };
                if !on && tab.page.fills_screen() {
                    tab.page.set_fills_screen(false);
                    unsafe { ffi::gb_view_exit_fullscreen(tab.view()) };
                }
            }
        });
        self.window.connect_fullscreened_notify(move |_| fullscreen(()));
        // In fullscreen, the bars come back while the pointer is at the edge that they are on.
        let moved = self.weakly(|window, y: f64| {
            if !window.window.is_fullscreen() || window.current().is_some_and(|tab| tab.page.fills_screen()) {
                return;
            }
            let shown = window.toolbar.reveals_top_bars();
            let near = |height: i32| if shown { height.max(5) as f64 } else { 5.0 };
            let at_edge = if window.narrow.get() { y >= window.window.height() as f64 - near(window.toolbar.bottom_bar_height()) } else { y <= near(window.toolbar.top_bar_height()) };
            let menu_open = window.menu_buttons.iter().chain(&window.downloads_buttons).chain([&window.tab_list.button]).any(|button| button.is_active()) || window.extensions.has_open_list() || window.bookmarks_bar.has_open_list() || extensions::has_popup();
            window.show_bars(at_edge || menu_open || window.location.is_busy() || window.find_bar.is_search_mode());
        });
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        motion.connect_motion(move |_, _, y| moved(y));
        self.window.add_controller(motion);
        // Scrolling down makes room for the page.
        let scrolled = self.weakly(|window, down: bool| window.bottom_buttons.set_reveal_child(!down));
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        scroll.connect_scroll(move |_, _, dy| {
            if dy != 0.0 {
                scrolled(dy > 0.0);
            }
            glib::Propagation::Proceed
        });
        self.toasts.add_controller(scroll);
        let opened = self.weakly(|window, ()| if window.sidebar.shows_sidebar() {
            window.bookmarks.show(window);
        } else if let Some(tab) = window.current() {
            tab.focus();
        });
        self.sidebar.connect_show_sidebar_notify(move |_| opened(()));
        let submitted = self.weakly(|window, (url, new_tab): (String, bool)| {
            let current = window.current();
            let tab = current.clone().filter(|tab| !new_tab || tab.is_start_page()).unwrap_or_else(|| window.add_tab(current.as_ref(), true));
            tab.load(&url);
        });
        self.location.connect_submit(move |url, new_tab| submitted((url, new_tab)));
        let left = self.weakly(|window, ()| if let Some(tab) = window.current() {
            window.location.show_page(&tab);
            tab.focus();
        });
        self.location.connect_cancel(move || left(()));
    }

    fn show_bars(&self, show: bool) {
        self.toolbar.set_reveal_top_bars(show);
        self.toolbar.set_reveal_bottom_bars(show);
        if show {
            self.bottom_buttons.set_reveal_child(true);
        }
    }
    fn focus_location(&self) {
        self.show_bars(true);
        self.location.focus();
    }
    pub fn close_sidebar(&self) {
        self.sidebar.set_show_sidebar(false);
    }

    fn set_narrow(&self, narrow: bool) {
        self.narrow.set(narrow);
        let editing = self.location.is_editing();
        self.header_places[!narrow as usize].set_child(gtk::Widget::NONE);
        self.header_places[narrow as usize].set_child(Some(&self.header));
        self.header_places[0].set_visible(!narrow);
        self.header_places[1].set_visible(narrow);
        for buttons in &self.header_buttons {
            buttons.set_visible(!narrow);
        }
        self.bottom_buttons.set_visible(narrow);
        self.location.set_narrow(narrow);
        if narrow { self.window.add_css_class("narrow") } else { self.window.remove_css_class("narrow") }
        self.lay_out();
        if editing {
            self.location.focus();
        }
    }

    /// Puts the tabs and buttons where the chosen layout has them. A narrow window looks the same in both.
    pub fn lay_out(&self) {
        let (style, narrow) = (store::style(), self.narrow.get());
        let chrome = style.is_strip();
        // In fullscreen, the tabs come back with the toolbar.
        let shape = match Place::chosen() {
            _ if narrow || self.window.is_fullscreen() => Shape::Hidden,
            Place::Top => Shape::Hidden,
            place if self.tight.get() || store::flag("tabs-sidebar-closed", false) => Shape::Rail(place == Place::All),
            place => Shape::Open(place == Place::All),
        };
        let moves = shape != self.side.shape() || (shape != Shape::Hidden && style != self.style.get());
        let editing = moves && self.location.is_editing();
        if moves {
            self.leave_side();
        }
        let before = self.style.replace(style);
        if before != style {
            let list = &self.tab_list.button;
            // In Safari, the button for a new tab is at the other end, before the one for the overview.
            if !before.is_strip() {
                self.header_buttons[usize::from(before == Style::Safari)].remove(&self.new_tab);
            }
            if chrome && !before.is_strip() {
                self.bar_place.set_child(gtk::Widget::NONE);
                self.header_buttons[0].remove(list);
                self.strip.fill(list, &self.bar, &self.new_tab);
                self.window.add_css_class("strip");
            } else if !chrome && before.is_strip() {
                self.strip.empty(list, &self.bar, &self.new_tab);
                self.header_buttons[0].append(list);
                self.bar_place.set_child(Some(&self.bar));
                self.window.remove_css_class("strip");
            }
            match style {
                Style::Gnome => self.header_buttons[0].insert_child_after(&self.new_tab, list.prev_sibling().as_ref()),
                Style::Safari => self.header_buttons[1].insert_child_after(&self.new_tab, self.overview_button.prev_sibling().as_ref()),
                _ => self.strip.put_list(list, style == Style::Firefox),
            }
            if style != Style::Gnome {
                self.window.add_css_class(style.name());
            }
            self.window.remove_css_class(before.name());
            self.chip.set_visible(chrome && self.private);
            // Chrome also shows a single tab.
            self.bar.set_autohide(!chrome);
            // Safari has the button that closes a tab at its start.
            self.bar.set_inverted(style == Style::Safari);
            self.address_clamp.set_maximum_size(if chrome { 10000 } else { 860 });
            self.address_clamp.set_tightening_threshold(if chrome { 10000 } else { 560 });
            self.address_place.set_layout_manager(Some(if chrome { glib::Object::new::<tab_strip::Fill>().upcast::<gtk::LayoutManager>() } else { gtk::BoxLayout::new(gtk::Orientation::Horizontal).upcast() }));
            self.new_tab.set_icon_name(&style.icon("new-tab", if style == Style::Gnome { "tab-new-symbolic" } else { "list-add-symbolic" }));
            list.set_icon_name(&style.icon("tabs", "pan-down-symbolic"));
            for button in [self.new_tab.upcast_ref::<gtk::Widget>(), list.upcast_ref()] {
                if chrome { button.add_css_class("flat") } else { button.remove_css_class("flat") }
            }
            self.menu_buttons[0].set_icon_name(&style.icon("menu", if chrome { "view-more-symbolic" } else { "open-menu-symbolic" }));
            for (button, name, otherwise) in &self.styled {
                button.set_icon_name(&style.icon(name, otherwise));
            }
            self.library.set_icon_name(&if style == Style::Edge { style.icon("library", "") } else { "globe-library-symbolic".to_owned() });
            self.location.set_style(style);
            self.strip.set_style(style);
            self.side.set_style(style);
            self.side_controls.iter().for_each(|controls| tab_strip::dress(controls, style));
            tiny_tabs::set_style(&self.bar, style);
            show_forward(&self.forward);
            // The icon of websites without one is not the same.
            self.all_tabs().iter().for_each(|tab| self.tab_changed(tab));
        }
        self.overview_button.set_visible(store::shows_overview_button());
        for corner in &self.corners {
            corner.set_visible(style == Style::Edge && !narrow && !self.window.is_fullscreen());
        }
        let beside = chrome && !narrow;
        if self.reload_moved.replace(beside) != beside {
            if beside {
                self.location.give_reload();
                self.header_buttons[0].append(&self.location.reload);
            } else {
                self.header_buttons[0].remove(&self.location.reload);
                self.location.take_reload();
            }
        }
        self.location.set_whole(beside);
        self.bookmarks_bar.show(store::flag("bookmarks-bar", false) && !narrow);
        side_panel::arrange(self);
        let aside = shape != Shape::Hidden;
        self.strip.root.set_visible(beside && !aside);
        self.bar_place.set_visible(!aside);
        self.new_tab.set_visible(!aside);
        self.header_places[0].set_visible(!narrow && shape != Shape::Open(true));
        let controls = !narrow && !self.window.is_fullscreen();
        self.strip.show_controls(controls);
        self.header.set_show_start_title_buttons(controls && !chrome && !aside);
        self.header.set_show_end_title_buttons(controls && !chrome && !aside);
        if moves {
            self.enter_side(shape);
        }
        if editing {
            self.location.focus();
        }
        // Incognito windows keep their own colors, to be told apart.
        if beside && !self.private && theme::is_active() { self.window.add_css_class("themed") } else { self.window.remove_css_class("themed") }
    }

    /// Puts everything back that the sidebar had from the places where the style has it.
    fn leave_side(&self) {
        let shape = self.side.shape();
        if shape == Shape::Hidden {
            return;
        }
        let list = self.tab_list.button.upcast_ref::<gtk::Widget>();
        let buttons = &self.header_buttons;
        for widget in self.side_toggle.iter().chain([list]) {
            if let Some(place) = widget.parent().and_downcast::<gtk::Box>() {
                place.remove(widget);
            }
        }
        if shape == Shape::Open(true) {
            self.side.nav.remove(&buttons[0]);
            self.side.foot.remove(&buttons[1]);
            self.header.pack_start(&buttons[0]);
            self.header.pack_end(&buttons[1]);
            self.side.address.remove(&self.address_clamp);
            self.address_place.append(&self.address_clamp);
        }
        let style = self.style.get();
        if style.is_strip() {
            self.strip.take_list(list, style == Style::Firefox);
        } else {
            buttons[0].append(list);
        }
        if let Some(place) = self.side.root.parent() {
            match place.downcast::<gtk::Overlay>() {
                Ok(place) => place.remove_overlay(&self.side.root),
                Err(_) => self.content.remove(&self.side.root),
            }
        }
        self.rail_space.set_visible(false);
        self.side_controls.iter().for_each(|controls| controls.set_visible(false));
        for class in ["side-tabs", "side-open", "side-all"] {
            self.window.remove_css_class(class);
        }
        self.location.set_slim(false);
        self.side.set_shape(Shape::Hidden);
    }
    /// Gives the sidebar its place, and what belongs into it.
    fn enter_side(&self, shape: Shape) {
        if shape == Shape::Hidden {
            return;
        }
        let list = self.tab_list.button.upcast_ref::<gtk::Widget>();
        let buttons = &self.header_buttons;
        if let Some(place) = list.parent().and_downcast::<gtk::Box>() {
            place.remove(list);
        }
        self.window.add_css_class("side-tabs");
        if let Shape::Open(all) = shape {
            self.window.add_css_class("side-open");
            self.side.head.append(list);
            self.content.prepend(&self.side.root);
            if all {
                self.window.add_css_class("side-all");
                self.header.remove(&buttons[0]);
                self.header.remove(&buttons[1]);
                self.side.nav.append(&buttons[0]);
                self.side.foot.append(&buttons[1]);
                self.address_place.remove(&self.address_clamp);
                self.side.address.append(&self.address_clamp);
                self.location.set_slim(true);
            }
        } else {
            // Everything in the sidebar also has the button at its end.
            let toggle = if shape == Shape::Rail(true) { &self.side_toggle[1..] } else { &self.side_toggle[..] };
            toggle.iter().rev().for_each(|widget| buttons[0].prepend(widget));
            buttons[0].prepend(list);
            self.page_place.add_overlay(&self.side.root);
            self.rail_space.set_visible(true);
        }
        self.side_controls[0].set_visible(!matches!(shape, Shape::Open(_)));
        self.side_controls[1].set_visible(true);
        self.side.set_shape(shape);
    }

    /// Closes the window once its pages agree.
    pub fn close_all_tabs(&self) {
        if self.closing.get() {
            return;
        }
        if !self.private {
            store::set("window-maximized", self.window.is_maximized());
            if self.tabs.width() > 0 && !self.window.is_fullscreen() {
                store::set("page-width", self.tabs.width());
                store::set("page-height", self.tabs.height());
            }
            if !self.window.is_maximized() && !self.window.is_fullscreen() {
                store::set("window-width", self.window.width());
                store::set("window-height", self.window.height());
            }
        }
        app::windows_will_close(std::slice::from_ref(self));
        side_panel::close_all(self);
        self.closing.set(true);
        self.order.replace(self.all_tabs().iter().map(|tab| tab.root.clone().upcast()).collect());
        self.shown_last.set(self.tabs.selected_page().map_or(0, |page| self.tabs.page_position(&page) as usize));
        let pages = || (0..self.tabs.n_pages()).map(|i| self.tabs.nth_page(i)).collect::<Vec<_>>();
        for page in pages() {
            self.tabs.close_page(&page);
        }
        // Pages that neither close nor ask something in time are stuck.
        let force = self.weakly(|window, ()| {
            if !window.closing.get() {
                return;
            }
            for page in (0..window.tabs.n_pages()).map(|i| window.tabs.nth_page(i)).collect::<Vec<_>>() {
                if let Some(tab) = app::tab_with_root(&page.child()).filter(|tab| tab.dialog.borrow().is_none()) {
                    tab.closed.set(true);
                    window.tabs.close_page(&page);
                }
            }
        });
        glib::timeout_add_local_once(Duration::from_secs(3), move || force(()));
    }

    pub fn present(&self) {
        self.window.present();
        // A page can only take the focus once it is on the screen.
        if let Some(tab) = self.current().filter(|tab| !tab.is_start_page()) {
            tab.focus();
        }
    }
    pub fn current(&self) -> Option<Tab> {
        app::tab_with_root(&self.tabs.selected_page()?.child())
    }

    /// Adds a tab at the end without selecting it.
    pub fn append(&self, activate: bool) -> Tab {
        let tab = Tab::new(self.private);
        app::register(&tab);
        let page = self.tabs.append(&tab.root);
        page.set_title(&tab.display_title());
        if activate {
            self.tabs.set_selected_page(&page);
        }
        tab
    }
    pub fn add_tab(&self, beside: Option<&Tab>, activate: bool) -> Tab {
        let tab = Tab::new(self.private);
        app::register(&tab);
        let parent = beside.map(|tab| self.tabs.page(&tab.root));
        let page = self.tabs.add_page(&tab.root, parent.as_ref());
        page.set_title(&tab.display_title());
        if activate {
            self.tabs.set_selected_page(&page);
            if beside.is_none() {
                self.focus_location();
            }
        }
        tab
    }
    /// Adds the tab that the user gets when asking for a new one, with the page that was chosen for it.
    pub fn open_new_tab(&self) -> Tab {
        let tab = self.add_tab(None, true);
        // Incognito windows say what they are instead.
        if !self.private && let Some(url) = preferences::new_tab_page() {
            tab.load(&url);
            self.focus_location();
        }
        tab
    }
    pub fn is_narrow(&self) -> bool {
        self.narrow.get()
    }
    pub fn scale(&self) -> f64 {
        self.window.surface().map_or(1.0, |surface| surface.scale())
    }
    /// Puts a tab in another place, which can be in another window.
    pub fn move_tab(&self, tab: &Tab, to: &Window, index: i32) {
        let page = self.tabs.page(&tab.root);
        // The pinned tabs are always the first ones.
        let pinned = to.tabs.n_pinned_pages();
        if to != self {
            self.tabs.transfer_page(&page, &to.tabs, if page.is_pinned() { index.min(pinned) } else { index.clamp(pinned, to.tabs.n_pages()) });
        } else if page.is_pinned() {
            self.tabs.reorder_page(&page, index.min(pinned - 1));
        } else {
            self.tabs.reorder_page(&page, index.clamp(pinned, self.tabs.n_pages() - 1));
        }
    }
    pub fn pin_tab(&self, tab: &Tab, pinned: bool) {
        self.tabs.set_page_pinned(&self.tabs.page(&tab.root), pinned);
        self.report_soon();
    }
    /// Gives the window a size, unless it is zero, and a state as in a report.
    pub fn arrange(&self, width: i32, height: i32, state: Option<u64>) {
        if width > 0 || height > 0 {
            let (old_width, old_height) = self.window.default_size();
            self.window.set_default_size(if width > 0 { width } else { old_width }, if height > 0 { height } else { old_height });
        }
        match state {
            Some(1) => self.window.minimize(),
            Some(2) => self.window.maximize(),
            Some(3) => self.window.fullscreen(),
            Some(_) => {
                self.window.unfullscreen();
                self.window.unmaximize();
                self.window.unminimize();
            }
            None => {}
        }
    }
    /// The number that the engine knows the window by.
    pub fn key(&self) -> u64 {
        self.window.id() as u64
    }
    /// Tells the engine of the window once all of a change is made.
    pub fn report_soon(&self) {
        if !self.reporting.replace(true) {
            let report = self.weakly(|window, ()| window.report(false));
            glib::idle_add_local_once(move || report(()));
        }
    }
    pub fn report(&self, closing: bool) {
        self.reporting.set(false);
        if !closing && (self.tabs.n_pages() == 0 || !self.window.is_mapped()) {
            return;
        }
        let views: Vec<u64> = self.all_tabs().iter().map(|tab| tab.view()).collect();
        let report = Report {
            current: self.tabs.selected_page().map_or(-1, |page| self.tabs.page_position(&page) as i64),
            state: if self.window.is_fullscreen() { 3 } else if self.window.is_maximized() { 2 } else if self.window.is_suspended() { 1 } else { 0 },
            size: (self.window.width(), self.window.height()),
            focused: self.window.is_active(), pinned: self.tabs.n_pinned_pages() as usize, views, closing,
        };
        if self.reported.borrow().as_ref().is_some_and(|before| *before == report || before.closing) {
            return;
        }
        // The pinned tabs are always the first ones. Views that this window did not have before are told in any case.
        let before = self.reported.take().map(|before| (before.views, before.pinned)).unwrap_or_default();
        for (index, &view) in report.views.iter().enumerate().filter(|(_, view)| **view != 0) {
            let pinned = index < report.pinned;
            if before.0.iter().position(|before| *before == view).is_none_or(|index| (index < before.1) != pinned) {
                unsafe { ffi::gb_view_set_pinned(view, pinned) };
            }
        }
        let window = ffi::GbWindow {
            key: self.key(), is_private: self.private, is_popup: false, focused: report.focused, closing, state: report.state,
            width: report.size.0, height: report.size.1, views: report.views.as_ptr(), n_views: report.views.len(), current: report.current,
        };
        unsafe { ffi::gb_report_window(&window) };
        self.reported.replace(Some(report));
    }

    pub fn shortcuts_changed(&self) {
        self.location.forget_site_menu();
        if let Some(tab) = self.current() {
            self.location.show_page(&tab);
        }
    }
    pub fn select(&self, index: u32) {
        if self.tabs.n_pages() > 0 {
            self.tabs.set_selected_page(&self.tabs.nth_page((index as i32).min(self.tabs.n_pages() - 1)));
        }
        self.selection_changed();
    }
    pub fn show_tab(&self, tab: &Tab) {
        self.overview.set_open(false);
        self.tabs.set_selected_page(&self.tabs.page(&tab.root));
    }
    pub fn refresh_all_tabs(&self) {
        for tab in self.all_tabs() {
            self.tab_changed(&tab);
        }
    }
    /// Pages in other tabs get the new size too, but only the last one while the window is being resized.
    pub fn resize_hidden_pages_soon(&self) {
        let weak = Rc::downgrade(&self.0);
        let id = glib::timeout_add_local_once(HIDDEN_RESIZE_WAIT, move || if let Some(inner) = weak.upgrade() {
            let window = Window(inner);
            // It has run, and can't be removed any more.
            window.resizing.take().map(std::mem::forget);
            for tab in window.all_tabs().iter().filter(|tab| !tab.page.is_mapped()) {
                tab.page.update_viewport();
            }
        });
        if let Some(before) = self.resizing.replace(Some(id)) {
            before.remove();
        }
    }
    pub fn all_tabs(&self) -> Vec<Tab> {
        (0..self.tabs.n_pages()).filter_map(|i| app::tab_with_root(&self.tabs.nth_page(i).child())).collect()
    }
    pub fn session(&self) -> (Vec<store::Page>, u32) {
        let current = self.current();
        let mut selected = 0;
        let mut pages = Vec::new();
        for tab in self.all_tabs() {
            let url = tab.url.borrow().clone();
            if url.is_empty() || url == "about:blank" {
                continue;
            }
            if Some(&tab) == current.as_ref() {
                selected = pages.len() as u32;
            }
            pages.push(store::Page { url, title: tab.title.borrow().clone() });
        }
        (pages, selected)
    }

    /// Notes a tab that has closed, to open it again. Those of a window that closes are kept together.
    fn keep_tab(&self, tab: &Tab) {
        let kept = closed::Tab::of(tab);
        let root = tab.root.upcast_ref::<gtk::Widget>();
        match self.order.borrow().iter().position(|other| other == root).filter(|_| self.closing.get()) {
            Some(place) => self.gone.borrow_mut().extend(kept.map(|kept| (place, kept))),
            None => {
                self.last_closed.set(kept.as_ref().map(|kept| kept.id));
                closed::add(kept.into_iter().collect(), 0, false);
            }
        }
    }
    /// Adds the tabs that closed with the window to the closed ones, or each for itself if the window stays.
    pub fn keep_closed(&self, stays: bool) {
        let mut gone = self.gone.take();
        self.order.take();
        if stays {
            gone.into_iter().for_each(|(_, tab)| closed::add(vec![tab], 0, false));
            return;
        }
        gone.sort_by_key(|(place, _)| *place);
        // The start page is not kept, so that what is before it may be all there is.
        let selected = gone.iter().position(|(place, _)| *place >= self.shown_last.get()).unwrap_or(gone.len().saturating_sub(1));
        closed::add(gone.into_iter().map(|(_, tab)| tab).collect(), selected as u32, app::session_is_kept());
    }
    pub fn has_no_tabs(&self) -> bool {
        self.tabs.n_pages() == 0
    }
    /// The only tab, if there is nothing in it.
    pub fn only_start_page(&self) -> Option<Tab> {
        self.current().filter(|tab| !self.private && self.tabs.n_pages() == 1 && tab.is_start_page())
    }
    /// Adds tabs that load once they are shown, and closes the one whose place they take.
    pub fn fill(&self, pages: &[store::Page], selected: u32, instead_of: Option<&Tab>) {
        let before = self.tabs.n_pages() as u32;
        for page in pages {
            self.append(false).load_later(page);
        }
        self.refresh_all_tabs();
        self.select(before + selected);
        if let Some(tab) = instead_of {
            self.close_tab(tab);
        }
    }

    /// As with the button of the tab. The page may ask to stay.
    pub fn close_tab(&self, tab: &Tab) {
        self.tabs.close_page(&self.tabs.page(&tab.root));
    }
    /// The engine wants to unload a page. The user may have come back to it, and keeps a pinned one at hand.
    pub fn unload_tab(&self, tab: &Tab) {
        tab.unload(self.current().as_ref() == Some(tab) || self.tabs.page(&tab.root).is_pinned());
    }
    pub fn tab_was_closed(&self, tab: &Tab) {
        tab.closed.set(true);
        self.tabs.close_page(&self.tabs.page(&tab.root));
    }

    pub fn tab_changed(&self, tab: &Tab) {
        self.report_soon();
        let page = self.tabs.page(&tab.root);
        page.set_title(&tab.display_title());
        page.set_tooltip(&glib::markup_escape_text(&tab.display_title()));
        page.set_loading(tab.has(engine::LOADING));
        // A tab that has shrunk to its icon needs to have one.
        let icon = tab.icon.borrow().clone().map(|icon| icon.upcast::<gio::Icon>());
        page.set_icon(Some(&icon.unwrap_or_else(|| gio::ThemedIcon::new(if self.style.get() == Style::Edge { "globe-edge-website-symbolic" } else { "globe-website-symbolic" }).upcast())));
        let (muted, plays) = if matches!(self.style.get(), Style::Chrome | Style::Edge) { ("globe-muted-symbolic", "globe-sound-symbolic") } else { ("audio-volume-muted-symbolic", "audio-volume-high-symbolic") };
        let sound = if tab.has(engine::MUTED) { Some(muted) } else if tab.has(engine::PLAYS_AUDIO) { Some(plays) } else { None };
        page.set_indicator_icon(sound.map(gio::ThemedIcon::new).as_ref());
        page.set_indicator_activatable(sound.is_some());
        page.set_indicator_tooltip(if tab.has(engine::MUTED) { "Unmute" } else { "Mute" });
        self.side.update(&page);
        if self.tabs.selected_page().as_ref() == Some(&page) {
            self.show_state(tab);
        }
    }

    fn show_state(&self, tab: &Tab) {
        self.extensions.update(self);
        extensions::dismiss_popup_for_other(self, tab.view());
        side_panel::update(self);
        let enable = |name: &str, on: bool| if let Some(action) = self.window.lookup_action(name).and_downcast::<gio::SimpleAction>() {
            action.set_enabled(on);
        };
        let has_page = tab.view() != 0;
        enable("back", tab.has(engine::CAN_GO_BACK));
        enable("forward", tab.has(engine::CAN_GO_FORWARD));
        for name in ["reload", "reload-bypass-cache", "find", "view-source", "bookmark", "security", "screenshot"] {
            enable(name, has_page);
        }
        let zoom = (tab.zoom.get() * 100.0).round() as i64;
        enable("zoom-in", has_page && zoom < 500);
        enable("zoom-out", has_page && zoom > 30);
        enable("zoom-reset", has_page && zoom != store::number("default-zoom", 100));
        let suffix = if self.private { "Globe (Incognito)" } else { "Globe" };
        self.window.set_title(Some(&format!("{} — {suffix}", tab.display_title())));
        self.location.show_page(tab);
    }

    fn selection_changed(&self) {
        self.report_soon();
        let Some(tab) = self.current() else { return };
        let now = glib::real_time() / 1_000_000;
        for tab in self.shown.replace(Rc::downgrade(&tab.0)).upgrade().map(Tab).iter().chain([&tab]) {
            tab.last_shown.set(now);
            // In the overview, neither of them comes to the screen or leaves it.
            tab.page.update_seen();
        }
        if self.find_bar.is_search_mode() {
            self.find_bar.set_search_mode(false);
        }
        self.location.leave();
        preferences::send_version(None);
        tab.wake();
        self.show_state(&tab);
        if tab.view() != 0 {
            unsafe { ffi::gb_active_view_changed(tab.view()) };
        }
        tab.focus();
        // It is on the screen after this.
        glib::idle_add_local_once(glib::clone!(#[strong] tab, move || tab.take_due_picture()));
    }

    pub fn show_find_result(&self, tab: &Tab, index: i64, total: i64) {
        if self.current().as_ref() == Some(tab) {
            let text = match total {
                0 => "No results".into(),
                total if total > 0 => format!("{} of {total}", index + 1),
                _ => String::new(),
            };
            self.find_count.set_label(&text);
        }
    }

    pub fn page_fullscreen(&self, tab: &Tab, on: bool) {
        tab.page.set_fills_screen(on);
        if on {
            self.show_tab(tab);
            if !self.window.is_fullscreen() {
                self.toasts.add_toast(adw::Toast::builder().title("Press Esc to leave fullscreen").timeout(3).build());
            }
        }
        self.window.set_fullscreened(on);
        side_panel::arrange(self);
    }

    /// Adds a bookmark for the page if there is none yet, and shows it to be changed.
    fn bookmark(&self) {
        let Some(tab) = self.current().filter(|tab| tab.view() != 0) else { return };
        let url = tab.url.borrow().clone();
        let new = !store::is_bookmarked(&url);
        if new {
            store::set_bookmark(&url, Some(&tab.display_title()));
            self.location.show_page(&tab);
            tab.take_picture(&url);
        }
        if let Some(page) = store::bookmarks().into_iter().find(|page| page.url == url) {
            // In the style of GNOME and in narrow windows, there is a dialog instead.
            if !self.location.edit_bookmark(&page, new) {
                library::edit_bookmark(self, page, new);
            }
        }
    }

    pub fn fill_bookmarks(&self) {
        self.bookmarks.fill(self);
    }
    /// Shows changes to the bookmarks wherever they are seen.
    pub fn bookmarks_changed(&self) {
        self.refresh_all_tabs();
        self.bookmarks.fill(self);
        self.bookmarks_bar.fill();
    }
}
