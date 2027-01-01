// SPDX-License-Identifier: GPL-3.0-or-later
//! The application: it starts the engine, and hands the engine's events to the tabs and windows.
use crate::{APP_ID, bookmarks_bar, closed, dialogs, downloads, engine::{self, Event, Kind}, extensions, ffi, media_controls, picture, places, preferences, shortcuts, side_panel, start_page, store, tab::Tab, tab_drag, theme, window::Window};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{cell::{Cell, RefCell}, path::PathBuf};

thread_local! {
    static WINDOWS: RefCell<Vec<Window>> = const { RefCell::new(Vec::new()) };
    static TABS: RefCell<Vec<Tab>> = const { RefCell::new(Vec::new()) };
    static SAVE_PENDING: Cell<bool> = const { Cell::new(false) };
    /// The session is as it should come back, while the windows of it are closing.
    static SESSION_FROZEN: Cell<bool> = const { Cell::new(false) };
    static ASK_FOR_DOWNLOAD: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The last session was opened, so it may be replaced. Until then it is all there is of the user's tabs.
    static SESSION_OPENED: Cell<bool> = const { Cell::new(false) };
    static OWN_WINDOW: Cell<bool> = const { Cell::new(false) };
    static RESTART: Cell<bool> = const { Cell::new(false) };
    static CLIPBOARD_ITEM: RefCell<Vec<gdk::ContentProvider>> = const { RefCell::new(Vec::new()) };
    /// Prints what the engine reports.
    static DEBUG: bool = std::env::var_os("GLOBE_DEBUG").is_some();
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

/// Whether this is the only Globe, which others hand their addresses to.
pub fn is_unique() -> bool {
    !application().flags().contains(gio::ApplicationFlags::NON_UNIQUE)
}
pub fn application() -> adw::Application {
    gio::Application::default().and_downcast().expect("the application runs")
}

/// The folder of the package that Globe runs from, or none if it runs from its source.
fn installed_root() -> Option<PathBuf> {
    let root = std::env::current_exe().ok()?.parent()?.parent()?.to_owned();
    root.join("libexec/ladybird-hub").exists().then_some(root)
}

fn engine_root() -> PathBuf {
    if let Some(root) = std::env::var_os("GLOBE_ENGINE") {
        return root.into();
    }
    installed_root().unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/engine").into())
}

pub fn run() -> glib::ExitCode {
    glib::set_application_name("Globe");
    glib::set_prgname(Some(APP_ID));
    let mut flags = gio::ApplicationFlags::HANDLES_OPEN;
    if std::env::var_os("GLOBE_DATA_DIR").is_some() {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let app = adw::Application::builder().application_id(APP_ID).flags(flags).build();
    for (name, help) in [("new-window", "Open a new window"), ("private-window", "Open a new incognito window")] {
        app.add_main_option(name, glib::Char::from(0), glib::OptionFlags::NONE, glib::OptionArg::None, help, None);
    }
    app.connect_handle_local_options(|app, options| {
        // This reaches the Globe that is running already, if there is one.
        if let Err(error) = register_app(app) {
            eprintln!("Globe: {error}");
            return std::ops::ControlFlow::Break(glib::ExitCode::FAILURE);
        }
        for (name, action) in [("new-window", "new-window"), ("private-window", "new-private-window")] {
            if options.contains(name) {
                app.activate_action(action, None);
                if app.is_remote() {
                    return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
                }
                OWN_WINDOW.set(name == "private-window");
            }
        }
        std::ops::ControlFlow::Continue(())
    });
    app.connect_startup(|app| {
        gtk::Window::set_default_icon_name(APP_ID);
        tab_drag::init();
        store::open();
        closed::load();
        shortcuts::load();
        add_style();
        theme::start();
        add_actions(app);
        start_engine();
    });
    app.connect_activate(|_| {
        if !STARTED.get() {
            raise_notice();
        // An option may have opened a window already.
        } else if !OWN_WINDOW.take() {
            open_first_window(&[]);
        }
    });
    app.connect_open(|_, files, _| {
        if STARTED.get() {
            let urls: Vec<_> = files.iter().map(address_of).collect();
            open_first_window(&urls);
        } else {
            raise_notice();
        }
    });
    app.connect_shutdown(|_| {
        media_controls::stop();
        picture::close_all();
        TABS.take();
        WINDOWS.take();
        engine::shutdown();
    });
    let code = app.run();
    if RESTART.get() && let Ok(exe) = std::env::current_exe() {
        use std::os::unix::process::CommandExt;
        eprintln!("Globe: cannot restart: {}", std::process::Command::new(exe).exec());
    }
    code
}

/// This fails if another Globe is there but quits before it answers. This one then takes its place.
fn register_app(app: &adw::Application) -> Result<(), glib::Error> {
    for _ in 0..10 {
        if app.register(gio::Cancellable::NONE).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    app.register(gio::Cancellable::NONE)
}

/// An argument such as "example.com" arrives as a file that does not exist.
fn address_of(file: &gio::File) -> String {
    match file.path() {
        Some(path) if !path.exists() => {
            let name = file.basename().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            engine::url_from_input(&name).unwrap_or_else(|| file.uri().into())
        }
        _ => file.uri().into(),
    }
}

fn add_style() {
    let display = gdk::Display::default().expect("there is a display");
    let css = gtk::CssProvider::new();
    css.load_from_string(include_str!("../data/style.css"));
    gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let icons = installed_root().map(|root| root.join("share/icons")).unwrap_or_else(|| concat!(env!("CARGO_MANIFEST_DIR"), "/data/icons").into());
    // First, as another Globe on the system may have older icons.
    let theme = gtk::IconTheme::for_display(&display);
    let paths: Vec<PathBuf> = std::iter::once(icons).chain(theme.search_path()).collect();
    theme.set_search_path(&paths.iter().map(PathBuf::as_path).collect::<Vec<_>>());
}

fn start_engine() {
    let display = gdk::Display::default().expect("there is a display");
    if let Some(monitor) = display.monitors().item(0).and_downcast::<gdk::Monitor>() {
        let (area, scale) = (monitor.geometry(), monitor.scale());
        let size = |length: i32| (length as f64 * scale).round() as i32;
        unsafe { ffi::gb_set_screen(size(area.width()), size(area.height())) };
    }
    engine::negotiate_dmabuf(&display);
    let style = adw::StyleManager::default();
    dialogs::downloads_folder();
    let profile = store::data_dir().join("engine");
    preferences::prepare_engine_profile(&profile);
    if let Some(proxy) = preferences::engine_proxy() {
        engine::set_proxy(&proxy);
    }
    let result = engine::start(&engine_root(), &profile, style.is_dark(), handle);
    if result != 0 {
        let reason = if result == 1 { "Another Globe is using the same profile." } else { "The Ladybird engine did not start." };
        fail("Globe Cannot Start", reason);
        return;
    }
    STARTED.set(true);
    trim_memory_soon();
    unsafe { ffi::gb_ui_started() };
    engine::read_settings();
    preferences::send_to_engine();
    style.connect_dark_notify(|_| preferences::apply_theme());
    style.connect_accent_color_notify(|_| preferences::apply_theme());
    preferences::apply();
}

/// Shows why Globe cannot go on. Nothing but this is on the screen.
fn fail(heading: &str, body: &str) {
    eprintln!("Globe: {body}");
    let app = application();
    let window = adw::ApplicationWindow::builder().application(&app).title("Globe").default_width(480).default_height(360).build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(&adw::StatusPage::builder().icon_name("dialog-error-symbolic").title(heading).description(body).build()));
    window.set_content(Some(&view));
    window.present();
}

fn add_actions(app: &adw::Application) {
    let add = |name: &'static str, run: fn()| {
        let action = gio::SimpleAction::new(name, None);
        action.connect_activate(move |_, _| run());
        app.add_action(&action);
    };
    add("new-window", || if STARTED.get() { new_window(false).present() } else { raise_notice() });
    add("new-private-window", || if STARTED.get() { new_window(true).present() } else { raise_notice() });
    add("quit", quit);
    add("restart", || {
        RESTART.set(true);
        quit();
    });
    add("preferences", || if let Some(window) = active_window() { preferences::show(&window) });
    add("shortcuts", || if let Some(window) = active_window() { shortcuts::show(&window.window) });
    add("bookmarks-bar", bookmarks_bar::toggle);
    add("about", || if let Some(window) = active_window() { about(&window) });
    let clicked = gio::SimpleAction::new("notification-clicked", Some(glib::VariantTy::UINT64));
    clicked.connect_activate(|_, id| {
        if let Some(id) = id.and_then(|id| id.get::<u64>()) {
            unsafe { ffi::gb_notification_result(id, 1) };
        }
    });
    app.add_action(&clicked);
}

fn about(window: &Window) {
    let about = adw::AboutDialog::builder().application_name("Globe").application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION")).developer_name("The Globe contributors")
        .comments("A GNOME web browser on the Ladybird engine.\n\nGlobe is an independent project, not made or endorsed by the Ladybird Browser Initiative.")
        .license_type(gtk::License::Gpl30)
        .website("https://github.com/fastrizwaan/Globe").issue_url("https://github.com/fastrizwaan/Globe/issues").build();
    about.add_legal_section("Ladybird", Some("© 2018–2026 the Ladybird and SerenityOS developers"), gtk::License::Bsd, None);
    about.present(Some(&window.window));
}

/// Without the engine, there is only a window that tells why, which another start of Globe brings to the front.
pub fn raise_notice() {
    let told = windows().into_iter().find(|window| window.window.visible_dialog().is_some()).map(|window| window.window.clone().upcast::<gtk::Window>());
    if let Some(window) = told.or_else(|| application().active_window()) {
        window.present();
    }
}
pub fn is_started() -> bool {
    STARTED.get()
}

/// Opens the last session or, if Globe runs already, brings one of its windows to the front.
fn open_first_window(urls: &[String]) {
    if !SESSION_OPENED.replace(true) {
        let mut session = store::last_session();
        SESSION_FROZEN.set(false);
        if !store::flag("restore-session", true) && !session.is_empty() {
            // As in Chrome, they are what was closed last, so that Ctrl+Shift+T opens them.
            closed::add_session(std::mem::take(&mut session), store::last_session_time());
            store::save_session(&[]);
        }
        for (pages, selected) in &session {
            let window = new_empty_window(false);
            window.fill(pages, *selected, None);
            window.present();
        }
        if session.is_empty() && urls.is_empty() && windows().iter().all(|window| window.private) {
            new_window(false);
        }
    }
    let normal = || windows().into_iter().rev().filter(|window| !window.private);
    // A window that is closing would be gone in a moment, unless one of its pages asks whether to leave.
    let asks = || normal().find(|window| urls.is_empty() && window.all_tabs().iter().any(|tab| tab.dialog.borrow().is_some()));
    let window = normal().find(|window| !window.closing.get()).or_else(asks);
    // It opens again by itself.
    if window.is_none() && urls.is_empty() && RESTART.get() {
        return;
    }
    let window = window.unwrap_or_else(|| new_empty_window(false));
    for url in urls {
        window.add_tab(None, true).load(url);
    }
    // Only incognito windows were open.
    if window.has_no_tabs() {
        window.open_new_tab();
    }
    window.present();
}

pub fn windows() -> Vec<Window> {
    WINDOWS.with_borrow(Clone::clone)
}
pub fn active_window() -> Option<Window> {
    let windows = windows();
    windows.iter().find(|window| window.window.is_active()).or(windows.last()).cloned()
}
pub fn new_empty_window(private: bool) -> Window {
    // The session was kept while there were only incognito windows. Now there is another one to save.
    if !private && SESSION_FROZEN.replace(false) {
        closed::session_goes();
        save_session_soon();
    }
    let window = Window::new(&application(), private);
    WINDOWS.with_borrow_mut(|windows| windows.push(window.clone()));
    window
}
pub fn new_window(private: bool) -> Window {
    let window = new_empty_window(private);
    window.open_new_tab();
    window
}
pub fn window_closed(window: &Window) {
    WINDOWS.with_borrow_mut(|windows| windows.retain(|other| other != window));
    if window.private && !windows().iter().any(|window| window.private) {
        unsafe { ffi::gb_reset_private_session() };
    }
    save_session_soon();
}

/// Gives back memory that is no longer used, which the allocator keeps otherwise. When graphics drivers compile their
/// shaders for the first time, that is over 60 MB. This waits until what frees the memory is over.
pub fn trim_memory_soon() {
    thread_local!(static WAITING: Cell<bool> = const { Cell::new(false) });
    if !WAITING.replace(true) {
        glib::timeout_add_seconds_local_once(5, || {
            WAITING.set(false);
            unsafe { ffi::malloc_trim(0) };
        });
    }
}

/// Lets hidden pages notice another theme, a few at a time. The engine only tells pages that are shown, and some change
/// their icon then, such as those of GitHub.
pub fn wake_hidden_pages() {
    thread_local!(static WAITING: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) });
    fn wake_some() {
        let some = WAITING.with_borrow_mut(|waiting| waiting.split_off(waiting.len().saturating_sub(4)));
        if some.is_empty() {
            return;
        }
        let set_awake = |views: &[u64], awake: bool| TABS.with_borrow(|tabs| {
            // One that is closed, unloaded or shown by now is left alone.
            for tab in tabs.iter().filter(|tab| views.contains(&tab.view()) && !tab.page.is_seen()) {
                unsafe { ffi::gb_view_set_awake(tab.view(), awake) };
            }
        });
        set_awake(&some, true);
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
            set_awake(&some, false);
            wake_some();
        });
    }
    let hidden = TABS.with_borrow(|tabs| tabs.iter().filter(|tab| tab.view() != 0 && !tab.page.is_seen()).map(Tab::view).collect());
    if WAITING.replace(hidden).is_empty() {
        wake_some();
    }
}

pub fn register(tab: &Tab) {
    TABS.with_borrow_mut(|tabs| tabs.push(tab.clone()));
}
pub fn unregister(tab: &Tab) {
    trim_memory_soon();
    TABS.with_borrow_mut(|tabs| tabs.retain(|other| other != tab));
    save_session_soon();
}
pub fn tab_with_root(root: &gtk::Widget) -> Option<Tab> {
    TABS.with_borrow(|tabs| tabs.iter().find(|tab| tab.root.upcast_ref::<gtk::Widget>() == root).cloned())
}
pub fn tab_with_view(view: u64) -> Option<Tab> {
    TABS.with_borrow(|tabs| tabs.iter().find(|tab| view != 0 && tab.view() == view).cloned())
}
pub fn tab_with_page(url: &str) -> Option<Tab> {
    TABS.with_borrow(|tabs| tabs.iter().find(|tab| !tab.private && *tab.url.borrow() == url).cloned())
}
/// What goes from the history also goes from the closed tabs, which would still tell of it.
pub fn forget_page(url: &str) {
    store::forget(url);
    places::forgotten([url.to_owned()].iter());
    closed::forget_pages(|page| page == url);
    forget_in_kept_session(|page| page == url);
    start_page::refresh();
}
pub fn forget_site(host: &str) {
    places::forgotten(store::forget_site(host).iter());
    closed::forget_pages(|page| store::host(page) == host);
    forget_in_kept_session(|page| store::host(page) == host);
    start_page::refresh();
}
/// Forgets the pages visited since a time, in seconds.
pub fn forget_history_since(time: i64) {
    // One may have been closed before, and its page visited again since.
    let pages = store::forget_since(time);
    if time <= 0 { places::all_forgotten() } else { places::forgotten(pages.iter()) }
    closed::forget_since(time, &pages);
    forget_in_kept_session(|page| pages.contains(page));
    start_page::refresh();
}
/// No window has the pages of a session that is kept, or that was not opened yet, so they can go as well.
fn forget_in_kept_session(goes: impl Fn(&str) -> bool) {
    if SESSION_OPENED.get() && !SESSION_FROZEN.get() {
        return;
    }
    let session: Vec<_> = store::last_session().into_iter().filter_map(|(mut pages, selected)| {
        pages.retain(|page| !goes(&page.url));
        (!pages.is_empty()).then(|| { let last = pages.len() as u32 - 1; (pages, selected.min(last)) })
    }).collect();
    store::save_session(&session);
}
/// The one that was seen last is the first.
pub fn recent_tabs(private: bool) -> Vec<Tab> {
    let mut tabs: Vec<Tab> = TABS.with_borrow(|tabs| tabs.iter().filter(|tab| tab.private == private && !tab.closed.get()).cloned().collect());
    tabs.sort_by_key(|tab| std::cmp::Reverse(tab.last_shown.get()));
    tabs
}

pub fn toast(widget: &impl IsA<gtk::Widget>, text: &str) {
    if let Some(window) = Window::of(widget).or_else(active_window) {
        // Text from pages must not be read as markup.
        window.toasts.add_toast(adw::Toast::builder().title(text).use_markup(false).build());
    }
}
pub fn tab_changed(tab: &Tab) {
    if tab.is_popup {
        return;
    }
    if let Some(window) = Window::of(&tab.root) {
        window.tab_changed(tab);
    }
    save_session_soon();
}
pub fn show_tab(tab: &Tab) {
    if let Some(window) = Window::of(&tab.root).filter(|_| !tab.is_popup) {
        window.show_tab(tab);
    }
}
/// The other tabs that have every word of the text in their title or address.
pub fn matching_tabs(text: &str, private: bool, widget: &impl IsA<gtk::Widget>) -> Vec<Tab> {
    let current = Window::of(widget).and_then(|window| window.current());
    let words: Vec<String> = text.split_whitespace().map(str::to_lowercase).collect();
    TABS.with_borrow(|tabs| tabs.iter().filter(|tab| {
        let page = format!("{} {}", tab.title.borrow(), tab.url.borrow()).to_lowercase();
        tab.private == private && !tab.url.borrow().is_empty() && Some(*tab) != current.as_ref() && words.iter().all(|word| page.contains(word))
    }).cloned().collect())
}
/// Shows a tab, which may be in another window, and closes the empty one that it was looked for in.
pub fn switch_to(tab: &Tab, from: &impl IsA<gtk::Widget>) {
    let left = Window::of(from).and_then(|window| window.current()).filter(|left| left.is_start_page() && left != tab);
    show_tab(tab);
    if let Some(window) = Window::of(&tab.root) {
        window.present();
        tab.focus();
    }
    if let Some(left) = left && let Some(window) = Window::of(&left.root) {
        window.tab_was_closed(&left);
    }
}
/// Opens a page in a new tab next to this one, and shows it at once if it should.
pub fn open_beside(tab: &Tab, url: &str, show: bool) {
    if let Some(window) = Window::of(&tab.root) {
        window.add_tab(Some(tab).filter(|tab| !tab.is_popup), show || tab.is_popup).load(url);
    }
}
/// The next download is one that the user wants to save from this address.
pub fn ask_for_next_download(url: &str) {
    ASK_FOR_DOWNLOAD.replace(Some(url.to_owned()));
}

fn save_session_now() {
    if SESSION_FROZEN.get() || !SESSION_OPENED.get() || !STARTED.get() {
        return;
    }
    let session: Vec<_> = windows().iter().filter(|window| !window.private && !window.closing.get()).map(Window::session).filter(|window| !window.0.is_empty()).collect();
    store::save_session(&session);
}
pub fn save_session_soon() {
    if !SAVE_PENDING.replace(true) {
        glib::timeout_add_seconds_local_once(2, || {
            SAVE_PENDING.set(false);
            save_session_now();
        });
    }
}
/// Whether the windows that are closing are the last session.
pub fn session_is_kept() -> bool {
    SESSION_FROZEN.get()
}
/// The last tab of a window was closed, which had an entry among the closed ones. This also closes the window.
pub fn window_was_emptied(window: &Window, last: Option<u64>) {
    if window.private || SESSION_FROZEN.get() || !SESSION_OPENED.get() || windows().iter().any(|other| !other.private && other != window) {
        return;
    }
    let session: Vec<_> = last.and_then(closed::last_is_session).into_iter().collect();
    store::save_session(&session);
    SESSION_FROZEN.set(true);
}
/// Keeps the session as it is now if the windows that are about to close are the last ones.
pub fn windows_will_close(closing: &[Window]) {
    // It may not be open yet, and is only replaced by one that was.
    if !SESSION_OPENED.get() {
        return;
    }
    if windows().iter().all(|window| window.private || closing.contains(window)) {
        save_session_now();
        SESSION_FROZEN.set(true);
    }
}
pub fn closing_was_declined() {
    let kept = SESSION_FROZEN.replace(false);
    RESTART.set(false);
    for window in windows() {
        window.closing.set(false);
        // The tabs that did close are no window.
        window.keep_closed(true);
    }
    if kept {
        closed::session_goes();
        save_session_soon();
    }
}
pub fn quit() {
    let windows = windows();
    windows_will_close(&windows);
    if windows.is_empty() {
        application().quit();
    }
    for window in windows {
        window.close_all_tabs();
    }
}

fn handle(event: Event) {
    if DEBUG.with(|debug| *debug) {
        eprintln!("{event:?}");
    }
    match event.kind {
        Kind::NewTab => return open_tab(event),
        Kind::Download => return downloads::update(event),
        Kind::DownloadRemoved => return downloads::remove(event.id),
        Kind::DownloadPath => return dialogs::download_path(event, ASK_FOR_DOWNLOAD.take()),
        Kind::SetClipboard => return clipboard(event.a != 0).set_text(event.text()),
        Kind::SetClipboardItem => return set_clipboard_item(event),
        Kind::ReadClipboard => return read_clipboard(event),
        Kind::Notification => {
            let notification = gio::Notification::new(event.text());
            notification.set_body(event.s2.as_deref());
            notification.set_default_action_and_target_value("app.notification-clicked", Some(&event.id.to_variant()));
            application().send_notification(Some(&format!("page-{}", event.id)), &notification);
            unsafe { ffi::gb_notification_result(event.id, 0) };
            return;
        }
        Kind::NotificationClose => return application().withdraw_notification(&format!("page-{}", event.id)),
        Kind::Error => {
            eprintln!("Globe: {}", event.text());
            if let Some(window) = active_window() {
                toast(&window.window, event.text());
            }
            return;
        }
        Kind::Saved => {
            let Some(window) = active_window() else { return };
            let toast = adw::Toast::builder().title(format!("{} saved", event.text())).use_markup(false).button_label("Open").build();
            let file = gio::File::for_path(event.s2.unwrap_or_default());
            toast.connect_button_clicked(move |_| gtk::FileLauncher::new(Some(&file)).launch(active_window().map(|window| window.window.clone()).as_ref(), gio::Cancellable::NONE, |_| ()));
            return window.toasts.add_toast(toast);
        }
        Kind::Quit => return quit(),
        // They also change on the engine's own settings page.
        Kind::Settings => {
            if engine::settings_reported(&event.s1.unwrap_or_default(), event.id) {
                preferences::apply();
            }
            return;
        }
        Kind::Disconnected => return engine_stopped(),
        Kind::ExtensionIcon => return extensions::icon_arrived(event),
        Kind::Extensions => return extensions::changed(event),
        Kind::ExtensionShortcuts => return shortcuts::set_extension_keys(event.text(), event.s2.as_deref().unwrap_or("")),
        Kind::Places => return places::asked(event),
        Kind::SidebarOpen => return side_panel::open(event),
        Kind::SidebarShow => return side_panel::show(event.view, event.a != 0),
        Kind::SidebarClose => return side_panel::close(event.view),
        Kind::PopupOpen => return extensions::open_popup(event),
        Kind::PopupResize => return extensions::resize_popup(event.view, event.a, event.b),
        Kind::PopupShow => return extensions::show_popup(event.view, true),
        Kind::PopupClose => return if extensions::popup_tab(event.view).is_some() { extensions::dismiss_popup() },
        Kind::ExtensionPrompt => return extensions::ask(event),
        Kind::ExtensionPromptClose => return extensions::withdraw_prompt(event.id),
        Kind::ExtensionNotice => return extensions::notice(event.text(), event.s2.as_deref().unwrap_or("")),
        Kind::ChooseExtension => return extensions::choose_file(),
        Kind::WindowRequest => return extensions::window_request(event),
        Kind::SearchSuggestions => return windows().iter().for_each(|window| window.location.answered(event.id, event.text())),
        Kind::MediaArt => return media_controls::art_arrived(event),
        Kind::Media => return media_controls::update(event),
        Kind::PictureOpen => return picture::open(event),
        Kind::PictureHide => return picture::hide(event),
        Kind::PictureSize => return picture::reshape(event),
        Kind::PictureClose => return picture::close(event),
        Kind::PictureControl => return picture::control(event),
        Kind::PicturePress => return picture::pressed(event),
        Kind::Unknown => return,
        _ => {}
    }
    // A tab can close while events for it are still on their way.
    let Some(tab) = tab_with_view(event.view) else {
        if let Some(tab) = extensions::popup_tab(event.view).or_else(|| picture::tab(event.view)).or_else(|| side_panel::tab(event.view)) {
            match event.kind {
                Kind::Close if extensions::popup_tab(event.view).is_some() => extensions::dismiss_popup(),
                Kind::Close => side_panel::close(event.view),
                Kind::Visit | Kind::VisitTitle | Kind::Favicon | Kind::Activate | Kind::Fullscreen | Kind::FindResult | Kind::Discard => {}
                _ => tab.handle(event),
            }
        }
        return;
    };
    match event.kind {
        Kind::Visit => {
            let title = event.s2.as_deref().unwrap_or("");
            tab.visited(event.text(), title);
            if !tab.private {
                store::visit(event.text(), title);
                places::visited(event.text());
            }
        }
        Kind::VisitTitle if !tab.private => store::retitle(event.text(), event.s2.as_deref().unwrap_or("")),
        Kind::VisitTitle => {}
        Kind::Close | Kind::Activate | Kind::Fullscreen | Kind::FindResult | Kind::Discard => {
            let Some(window) = Window::of(&tab.root) else { return };
            match event.kind {
                Kind::Close => window.tab_was_closed(&tab),
                Kind::Activate => {
                    window.show_tab(&tab);
                    window.present();
                }
                Kind::Discard => window.unload_tab(&tab),
                Kind::Fullscreen => window.page_fullscreen(&tab, event.a != 0),
                _ => window.show_find_result(&tab, event.a, event.b),
            }
        }
        _ => tab.handle(event),
    }
}

fn open_tab(event: Event) {
    let private = event.b != 0;
    let source = tab_with_view(event.view);
    // What an extension or a notification opens belongs to no tab, and goes to the window that is in use.
    let in_use = || active_window().filter(|window| window.private == private).or_else(|| windows().into_iter().rev().find(|window| window.private == private));
    let beside = source.as_ref().and_then(|tab| Window::of(&tab.root)).filter(|window| window.private == private).or_else(in_use).filter(|window| event.c == 0 && !window.closing.get());
    let new = beside.is_none();
    let window = beside.unwrap_or_else(|| new_empty_window(private));
    let tab = window.add_tab(source.as_ref().filter(|_| !new), new || event.a != 0);
    if event.id != 0 {
        tab.adopt(event.id);
    } else {
        tab.load(event.text());
    }
    if new {
        window.present();
    } else if source.is_none() && event.a != 0 {
        tab.focus();
    }
}

fn engine_stopped() {
    if !STARTED.replace(false) {
        return;
    }
    let Some(window) = active_window() else { return application().quit() };
    let dialog = adw::AlertDialog::new(Some("The Browser Engine Stopped"), Some("Globe has to restart. Your tabs will open again."));
    dialog.add_responses(&[("quit", "_Quit"), ("restart", "_Restart")]);
    dialog.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("restart"));
    dialog.set_close_response("quit");
    dialog.connect_response(None, |_, response| {
        RESTART.set(response == "restart");
        application().quit();
    });
    dialog.present(Some(&window.window));
}

fn clipboard(primary: bool) -> gdk::Clipboard {
    let display = gdk::Display::default().expect("there is a display");
    if primary { display.primary_clipboard() } else { display.clipboard() }
}

/// A copied item arrives as one event for each of its types.
fn set_clipboard_item(event: Event) {
    let provider = gdk::ContentProvider::for_bytes(event.text(), &glib::Bytes::from(event.data.as_deref().unwrap_or_default()));
    CLIPBOARD_ITEM.with_borrow_mut(|parts| {
        if event.b != 0 {
            parts.clear();
        }
        parts.push(provider);
        if event.c != 0 {
            let _ = clipboard(false).set_content(Some(&gdk::ContentProvider::new_union(parts)));
        }
    });
}

fn read_clipboard(event: Event) {
    let (id, clipboard) = (event.id, clipboard(event.a != 0));
    glib::spawn_future_local(async move {
        if event.b == 0 {
            let text = clipboard.read_text_future().await.ok().flatten().unwrap_or_default();
            return engine::answer_clipboard_text(id, &text);
        }
        let mut parts = Vec::new();
        for mime in ["text/plain", "text/html", "image/png"] {
            if mime == "text/plain" {
                if let Ok(Some(text)) = clipboard.read_text_future().await {
                    parts.push((mime.to_owned(), text.as_bytes().to_vec()));
                }
            } else if clipboard.formats().contain_mime_type(mime)
                && let Ok((stream, _)) = clipboard.read_future(&[mime], glib::Priority::DEFAULT).await
            {
                let output = gio::MemoryOutputStream::new_resizable();
                let flags = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
                if output.splice_future(&stream, flags, glib::Priority::DEFAULT).await.is_ok() {
                    parts.push((mime.to_owned(), output.steal_as_bytes().to_vec()));
                }
            }
        }
        engine::answer_clipboard_item(id, &parts);
    });
}
