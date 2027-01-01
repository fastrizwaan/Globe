// SPDX-License-Identifier: GPL-3.0-or-later
//! A tab: its page, and what is shown over or instead of the page.
use crate::{app, dialogs, engine::{self, Event, Kind}, ffi, page_view::{PageView, Swipe}, passkeys, preferences, screenshot, start_page, store};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::{cell::{Cell, RefCell}, rc::Rc};

/// Pages often change right after they have loaded.
const PICTURE_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

pub struct Inner {
    pub root: gtk::Overlay,
    pub page: PageView,
    pub private: bool,
    /// It is the popup or the sidebar of an extension, and in no window's row of tabs.
    pub is_popup: bool,
    pub url: RefCell<String>,
    pub title: RefCell<String>,
    pub flags: Cell<i64>,
    pub zoom: Cell<f64>,
    pub icon: RefCell<Option<gdk::Texture>>,
    /// The icon is from an earlier visit, so the engine would not say that another website has none.
    icon_is_old: Cell<bool>,
    /// When it was last on the screen, or opened, in seconds.
    pub last_shown: Cell<i64>,
    /// The dialog that the page waits for, which the page can take back.
    pub dialog: RefCell<Option<adw::AlertDialog>>,
    pub popover: RefCell<Option<gtk::Popover>>,
    /// What that has for a text field, if it does.
    pub suggestions: RefCell<Option<dialogs::Suggestions>>,
    pub passkey: RefCell<Option<passkeys::Step>>,
    /// The link to the selected text, and the item of the menu for it, which can come in any order.
    pub highlight: RefCell<Option<String>>,
    /// The misspelled word that the next menu is for, and guesses for it in lines.
    pub spelling: RefCell<Option<(String, String)>>,
    pub highlight_action: RefCell<Option<gio::SimpleAction>>,
    pub pickers: [RefCell<Option<gio::Cancellable>>; 3],
    /// The engine has closed the page, or did not answer when asked to.
    pub closed: Cell<bool>,
    pub close_requested: Cell<Option<std::time::Instant>>,
    pub stack: gtk::Stack,
    crash: adw::StatusPage,
    link: gtk::Label,
    /// A page that only loads once the tab is shown.
    waiting: RefCell<Option<Waiting>>,
    /// The bookmark that is being opened, whose website may lead to another address.
    bookmark: RefCell<Option<String>>,
    /// The same once its page has come, with the address of that.
    bookmarked_page: RefCell<Option<(String, String)>>,
    /// The bookmark whose page has loaded, and has to be seen for a picture of it.
    picture_due: RefCell<Option<String>>,
    /// The engine shows why it could not load the page.
    failed: Cell<bool>,
}

struct Waiting {
    url: String,
    /// The page was unloaded, rather than being from the last session.
    discarded: Option<engine::Discarded>,
}

#[derive(Clone)]
pub struct Tab(pub Rc<Inner>);

impl std::ops::Deref for Tab {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
impl PartialEq for Tab {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Tab {
    pub fn new(private: bool) -> Self {
        Self::make(private, false, false)
    }
    /// The page of a popup of an extension, which is as large as the page asks for.
    pub fn new_popup(private: bool) -> Self {
        Self::make(private, true, true)
    }
    /// The page of the sidebar of an extension, which fills that.
    pub fn new_panel(private: bool) -> Self {
        Self::make(private, true, false)
    }
    fn make(private: bool, is_popup: bool, shrinks: bool) -> Self {
        let page = PageView::default();
        let crash = adw::StatusPage::builder().icon_name("computer-fail-symbolic").title("This Page Stopped Working").build();
        let reload = gtk::Button::builder().label("_Reload").use_underline(true).halign(gtk::Align::Center)
            .action_name("win.reload").css_classes(["pill", "suggested-action"]).build();
        crash.set_child(Some(&reload));
        let start = start_page::new(private);
        // Without a focused widget that is on the screen, the window would not hear of keys.
        start.set_focusable(true);
        start.add_css_class("start-page");
        crash.set_focusable(true);
        crash.add_css_class("background");
        crash.set_visible(false);
        let stack = gtk::Stack::builder().hhomogeneous(!shrinks).vhomogeneous(!shrinks).build();
        stack.add_named(&start, Some("start"));
        stack.add_named(&page, Some("page"));

        let link = gtk::Label::builder().halign(gtk::Align::Start).valign(gtk::Align::End).visible(false)
            .ellipsize(gtk::pango::EllipsizeMode::Middle).max_width_chars(80).css_classes(["osd", "link-status"]).build();
        link.set_can_target(false);
        let sign = gtk::Image::builder().valign(gtk::Align::Center).visible(false).can_target(false).css_classes(["swipe-sign", "osd"]).build();
        sign.set_direction(gtk::TextDirection::Ltr);
        let root = gtk::Overlay::builder().child(&stack).build();
        if shrinks {
            root.set_halign(gtk::Align::Center);
        }
        root.add_overlay(&link);
        root.add_overlay(&sign);
        // The page stays behind this, since the engine waits for it to be drawn again before it calls it recovered.
        root.add_overlay(&crash);

        let tab = Tab(Rc::new(Inner {
            root, page, private, is_popup, stack, crash, link,
            url: Default::default(), title: Default::default(), flags: Default::default(), zoom: Cell::new(1.0),
            icon: Default::default(), icon_is_old: Default::default(), last_shown: Cell::new(glib::real_time() / 1_000_000), dialog: Default::default(), popover: Default::default(), suggestions: Default::default(), passkey: Default::default(), highlight: Default::default(), highlight_action: Default::default(), spelling: Default::default(), pickers: Default::default(),
            closed: Default::default(), close_requested: Default::default(), waiting: Default::default(), bookmark: Default::default(), bookmarked_page: Default::default(), picture_due: Default::default(), failed: Default::default(),
        }));
        tab.page.connect_swipe(move |swipe| show_swipe(&sign, swipe));
        let weak = Rc::downgrade(&tab.0);
        tab.page.connect_menu({
            let weak = weak.clone();
            move |event| if let Some(tab) = weak.upgrade() {
                dialogs::context_menu(&Tab(tab), event);
            }
        });
        tab.page.connect_shortcut(move |key, state| {
            let Some(tab) = weak.upgrade() else { return };
            if let Some(action) = crate::shortcuts::action_for(unsafe { glib::translate::from_glib(key) }, state) {
                let _ = tab.page.activate_action(action, None);
            }
        });
        tab
    }

    pub fn view(&self) -> u64 {
        self.page.view()
    }
    pub fn has(&self, flag: i64) -> bool {
        self.flags.get() & flag != 0
    }
    pub fn is_start_page(&self) -> bool {
        self.view() == 0 && self.waiting.borrow().is_none()
    }

    pub fn display_title(&self) -> String {
        let title = self.title.borrow();
        if !title.is_empty() {
            title.clone()
        } else if self.is_start_page() {
            if self.private { "Incognito Tab".into() } else { "New Tab".into() }
        } else {
            engine::url_for_display(&self.url.borrow())
        }
    }

    pub fn focus(&self) {
        if self.crash.is_visible() {
            self.crash.grab_focus();
        } else if let Some(child) = self.stack.visible_child() {
            child.grab_focus();
        }
    }

    /// Shows a page that the engine has already made.
    pub fn adopt(&self, view: u64) {
        self.page.attach(view);
        self.stack.set_visible_child_name("page");
        unsafe { ffi::gb_view_refresh(view) };
    }

    pub fn load(&self, url: &str) {
        self.open(url, None);
    }

    /// The engine gives a page that it could not load a title for the tab, but none for the history.
    pub fn visited(&self, url: &str, title: &str) {
        let shown = self.title.borrow();
        self.failed.set(title.is_empty() && !shown.is_empty() && *shown != url);
        // The bookmark is the first page after it was opened, and not one that a link on it led to before it had loaded.
        let opened = self.bookmark.take();
        self.bookmarked_page.replace(opened.map(|bookmark| (bookmark, url.to_owned())));
    }

    /// Keeps what the page looks like for the start page, if it is a bookmark.
    pub fn take_picture(&self, bookmark: &str) {
        if !self.private && !self.is_popup && !self.failed.get() && store::flag("bookmark-pictures", true) && store::is_bookmarked(bookmark)
            && let Some(picture) = self.page.picture(start_page::PICTURE.0, start_page::PICTURE.1) {
            store::set_picture(bookmark, &picture.save_to_png_bytes());
        }
    }
    /// Takes the picture that is due since the page has loaded, once the tab is on the screen.
    pub fn take_due_picture(&self) {
        if self.view() == 0 || !self.page.is_mapped() {
            return;
        }
        let Some(bookmark) = self.picture_due.take() else { return };
        let (weak, view, url) = (Rc::downgrade(&self.0), self.view(), self.url.borrow().clone());
        glib::timeout_add_local_once(PICTURE_WAIT, move || if let Some(tab) = weak.upgrade().map(Tab)
            && tab.view() == view && *tab.url.borrow() == url && tab.page.is_mapped() && !tab.crash.is_visible() {
            tab.take_picture(&bookmark);
        });
    }

    fn open(&self, url: &str, discarded: Option<engine::Discarded>) {
        self.waiting.take();
        self.picture_due.take();
        self.bookmark.replace(store::is_bookmarked(url).then(|| url.to_owned()));
        if self.view() == 0 {
            let view = unsafe { ffi::gb_view_new(self.private, self.page.scale(), 0) };
            if view == 0 {
                // Another window asks to restart.
                if !app::is_started() {
                    return app::raise_notice();
                }
                app::toast(&self.root, "The page could not be opened");
                return;
            }
            self.page.attach(view);
        }
        self.set_url(url.to_owned());
        preferences::send_version(Some(url));
        self.stack.set_visible_child_name("page");
        if !discarded.is_some_and(|discarded| discarded.restore(self.view())) {
            engine::load(self.view(), url);
        }
        self.focus();
        self.changed();
    }

    pub fn load_later(&self, page: &store::Page) {
        self.url.replace(page.url.clone());
        self.title.replace(page.title.clone());
        self.icon.replace(start_page::saved_icon(&page.url));
        self.icon_is_old.set(true);
        self.waiting.replace(Some(Waiting { url: page.url.clone(), discarded: None }));
        self.stack.set_visible_child_name("page");
    }
    fn set_url(&self, url: String) {
        if self.icon_is_old.get() && store::host(&url) != store::host(&self.url.borrow()) {
            self.icon.take();
            self.icon_is_old.set(false);
        }
        self.url.replace(url);
    }

    /// Loads a page that waited for the tab to be shown.
    pub fn wake(&self) {
        let waiting = self.waiting.take();
        if let Some(Waiting { url, discarded }) = waiting {
            self.open(&url, discarded);
        }
    }

    /// Unloads a page that has not been seen for long, which gives its memory back. It returns once the tab is shown.
    pub fn unload(&self, needed: bool) {
        if needed || self.dialog.borrow().is_some() || self.close_requested.get().is_some() {
            unsafe { ffi::gb_view_keep(self.view()) };
            return;
        }
        let Some(discarded) = engine::Discarded::from_view(self.view()) else { return };
        self.page.shrink_frame();
        self.page.detach();
        self.waiting.replace(Some(Waiting { url: self.url.borrow().clone(), discarded: Some(discarded) }));
        self.flags.set(self.flags.get() & engine::MUTED);
        self.icon_is_old.set(true);
        self.changed();
        app::trim_memory_soon();
    }

    pub fn reload(&self, bypass_cache: bool) {
        if self.view() != 0 {
            unsafe { ffi::gb_view_reload(self.view(), bypass_cache) };
        }
    }

    pub fn close_popover(&self) {
        let popover = self.popover.take();
        if let Some(popover) = popover {
            popover.popdown();
        }
    }

    fn changed(&self) {
        app::tab_changed(self);
    }

    pub fn handle(&self, event: Event) {
        let view = event.view;
        match event.kind {
            Kind::State => {
                let crashed = event.a & engine::CRASHED != 0;
                if crashed != self.has(engine::CRASHED) {
                    let memory = event.s3.as_deref() == Some("memory");
                    self.crash.set_description(Some(if memory { "The page used too much memory." } else { "Reloading the page may help." }));
                    self.stack.set_visible_child_name("page");
                    self.crash.set_visible(crashed);
                    self.page.set_awake(false);
                    if self.root.is_mapped() {
                        self.focus();
                    }
                }
                self.flags.set(event.a);
                self.zoom.set(event.x);
                // Until something commits, a new page is blank, and the address that was asked for says more.
                if event.text() != "about:blank" || self.url.borrow().is_empty() {
                    let url = event.s1.unwrap_or_default();
                    let is_new = *self.url.borrow() != url;
                    self.set_url(url.clone());
                    // A link led to the store for extensions, which was asked for its version for phones.
                    if is_new && preferences::send_version(Some(&url)) && preferences::is_extension_store(&url) {
                        engine::load(self.view(), &url);
                    }
                }
                self.title.replace(event.s2.unwrap_or_default());
                self.changed();
            }
            Kind::Favicon => {
                let texture: Option<gdk::Texture> = event.data.map(|data| {
                    let bytes = glib::Bytes::from_owned(data);
                    gdk::MemoryTexture::new(event.a as i32, event.b as i32, gdk::MemoryFormat::B8g8r8a8Premultiplied, &bytes, event.c as usize).upcast()
                });
                if let Some(texture) = texture.as_ref().filter(|_| !self.private) {
                    store::set_icon(&self.url.borrow(), &texture.save_to_png_bytes());
                }
                self.icon.replace(texture);
                self.icon_is_old.set(false);
                self.changed();
            }
            Kind::LoadFinish => {
                app::save_session_soon();
                app::trim_memory_soon();
                if event.text() != "about:blank" {
                    let url = self.url.borrow().clone();
                    let bookmark = self.bookmarked_page.take().filter(|(_, page)| *page == url).map_or(url, |(bookmark, _)| bookmark);
                    self.picture_due.replace((!self.private && store::is_bookmarked(&bookmark)).then_some(bookmark));
                    self.take_due_picture();
                }
            }
            Kind::LinkHover => {
                self.link.set_visible(event.s1.is_some());
                self.link.set_label(&engine::url_for_display(event.text()));
            }
            // Since the engine said so, the tab may have been shown.
            Kind::FrameRetired if !self.page.is_seen() => self.page.shrink_frame(),
            Kind::FrameRetired => {}
            Kind::Cursor => self.page.set_page_cursor(event.s1),
            Kind::PointerLock => if event.a != 0 { self.page.hold_pointer() } else { self.page.let_pointer_go() },
            Kind::Tooltip => self.page.set_tooltip_text(event.s1.as_deref()),
            Kind::NothingToScroll => {
                let back = event.a < 0;
                if store::flag("swipe-navigation", true) && self.has(if back { engine::CAN_GO_BACK } else { engine::CAN_GO_FORWARD }) {
                    self.page.offer_swipe(back);
                }
            }
            Kind::KeyUnhandled => self.page.key_was_unhandled(event.id),
            Kind::InputMethod => self.page.set_input_method(event.a != 0, event.b, event.c, event.d),
            Kind::Validation => app::toast(&self.root, event.text()),
            Kind::DismissDialog => {
                let dialog = self.dialog.take();
                if let Some(dialog) = dialog {
                    dialog.set_close_response(if event.a != 0 { "ok" } else { "cancel" });
                    dialog.close();
                }
            }
            Kind::CancelPermission | Kind::CancelAuth => {
                let dialog = self.dialog.take();
                if let Some(dialog) = dialog {
                    dialog.close();
                }
            }
            Kind::CloseSelect => self.close_popover(),
            Kind::Alert | Kind::Confirm | Kind::Prompt | Kind::BeforeUnload | Kind::ExternalUrl | Kind::Permission
            | Kind::PasteConfirm | Kind::Auth => dialogs::ask(self, event),
            Kind::PasskeyChoice | Kind::SecurityKey | Kind::PhonePrompt | Kind::Pin | Kind::PasskeyDismiss | Kind::PasskeyMessage => passkeys::handle(self, event),
            Kind::Screenshot => screenshot::start(self),
            Kind::Snapshot => screenshot::choose(self, event),
            Kind::FilePicker => dialogs::pick_files(self, event),
            Kind::ColorPicker => dialogs::pick_color(self, event),
            Kind::DatePicker => dialogs::pick_date(self, event),
            Kind::WithdrawPicker => {
                let picker = self.pickers.get(event.a as usize).and_then(|picker| picker.take());
                if let Some(picker) = picker {
                    picker.cancel();
                }
            }
            Kind::Select => dialogs::select(self, event),
            Kind::ContextMenu => if let Some(event) = self.page.menu_to_show(event) {
                dialogs::context_menu(self, event);
            },
            Kind::Awake => self.page.set_awake(event.a != 0),
            Kind::DropUnused => for file in self.page.take_dropped(event.id).map(|files| files.files()).into_iter().flatten() {
                app::open_beside(self, &file.uri(), true);
            },
            Kind::Spelling => drop(self.spelling.replace(event.s1.zip(event.s2))),
            Kind::Highlight => dialogs::highlight_arrived(self, event),
            _ => eprintln!("Globe: unexpected {:?} for view {view}", event.kind),
        }
    }
}

/// Shows how far two fingers have moved to go back or forward: an arrow comes in from that side, and is lit once it is enough.
fn show_swipe(sign: &gtk::Image, swipe: Option<Swipe>) {
    sign.set_visible(swipe.is_some());
    let Some(Swipe { back, way }) = swipe else { return };
    sign.set_icon_name(Some(if back { "go-previous-symbolic" } else { "go-next-symbolic" }));
    // Back is on the left, whatever the direction of the text.
    let at_start = back != (sign.parent().is_some_and(|page| page.direction() == gtk::TextDirection::Rtl));
    sign.set_halign(if at_start { gtk::Align::Start } else { gtk::Align::End });
    let margin = (way * 24.0).round() as i32;
    sign.set_margin_start(if at_start { margin } else { 0 });
    sign.set_margin_end(if at_start { 0 } else { margin });
    sign.set_opacity(0.3 + 0.7 * way);
    sign.set_css_classes(if way == 1.0 { &["swipe-sign", "enough"] } else { &["swipe-sign", "osd"] });
}
