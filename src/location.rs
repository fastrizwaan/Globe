// SPDX-License-Identifier: GPL-3.0-or-later
//! The address bar in the middle of the header bar. It shows the site between the site menu and the reload button, and
//! turns into a text entry with suggestions below it once it is clicked.
use crate::{address_panels::{self, ZoomPanel}, app, engine, keyboard, shortcuts, site_panel::SitePanel, start_page, store::{self, Style}, tab::Tab};
use gtk::{gdk, gio, glib, pango, prelude::*};
use std::{cell::{Cell, RefCell}, collections::HashMap, ops::Range, rc::Rc, time::Duration};

const PLACEHOLDER: &str = "Search for websites, bookmarks, and open tabs";

#[derive(Clone)]
enum Target {
    Url(String),
    Tab(Tab),
}
struct Suggestion {
    target: Target,
    /// What the entry shows while the suggestion is selected.
    text: String,
    /// That of the website, if it has one.
    icon: Option<gdk::Paintable>,
    /// Whether it came from the search engine.
    web: bool,
    /// What its line says, unless it has two of them.
    line: Option<(gtk::Label, Line)>,
}
/// What a line of the list says, in the styles that have one for each suggestion.
struct Line {
    title: String,
    detail: String,
    link: bool,
    bold: Vec<Range<usize>>,
}
/// What a row of the list says.
struct Row<'a> {
    icon: gtk::Image,
    title: &'a str,
    detail: &'a str,
    /// Whether the detail is an address.
    link: bool,
    /// The parts that are bold in the layout of Chrome.
    bold: Vec<Range<usize>>,
    /// The page of the history that a button takes away.
    page: Option<&'a str>,
}

thread_local!(static LAST_QUESTION: Cell<u64> = const { Cell::new(0) });
/// How long nothing is typed before the search engine is asked.
/// The least width of the suggestions in a sidebar.
const SLIM_LIST: i32 = 440;
const PAUSE: Duration = Duration::from_millis(100);

pub struct Inner {
    pub root: gtk::Stack,
    address: gtk::Label,
    site_menu: gio::Menu,
    /// Whether the page is bookmarked, muted and plays sound in the menu as it is.
    site_menu_for: Cell<Option<(bool, bool, bool)>>,
    site_menu_button: gtk::MenuButton,
    /// One of these two belongs to the button, depending on the layout.
    site_popover: gtk::Popover,
    site_panel: SitePanel,
    zoom: gtk::Button,
    pub reload: gtk::Button,
    row: gtk::Box,
    /// Whether the address is shown as in Chrome: at the start, and with what is after the website.
    whole: Cell<bool>,
    slim: Cell<bool>,
    style: Cell<Style>,
    /// Bookmarks the page, in the styles that have this next to the address.
    star: gtk::Button,
    /// The bookmark that is being changed below it, and the address of that.
    bookmark_panel: RefCell<Option<(glib::WeakRef<gtk::Popover>, String)>>,
    /// Shows that the page is not in its usual size, next to the star.
    magnifier: gtk::Button,
    zoom_panel: ZoomPanel,
    /// The page that is shown and its zoom level.
    zoomed: RefCell<(String, f64)>,
    progress: gtk::ProgressBar,
    entry: gtk::Entry,
    popover: gtk::Popover,
    list: gtk::ListBox,
    scroller: gtk::ScrolledWindow,
    /// The first one is what Enter does.
    suggestions: RefCell<Vec<Suggestion>>,
    /// Whether the first one may complete what was typed.
    completing: Cell<bool>,
    /// What the search engine suggested last, and where that goes in the list.
    web: RefCell<Vec<String>>,
    web_at: Cell<usize>,
    /// The question to the search engine that is waited for.
    question: Cell<u64>,
    asking: RefCell<Option<glib::SourceId>>,
    full_url: RefCell<String>,
    /// What the user typed, without the completion that may follow it in the entry.
    typed: RefCell<String>,
    private: bool,
    editing: Cell<bool>,
    /// The entry is being changed by Globe rather than by the user.
    updating: Cell<bool>,
    pulse: RefCell<Option<glib::SourceId>>,
    /// Runs with the address, and whether it is for a new tab.
    submit: RefCell<Option<Box<dyn Fn(String, bool)>>>,
    cancel: RefCell<Option<Box<dyn Fn()>>>,
}

#[derive(Clone)]
pub struct Location(Rc<Inner>);
impl std::ops::Deref for Location {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// The menu of what can be done with the page, with the zoom level on top.
fn site_menu_button(items: &gio::Menu) -> (gtk::MenuButton, gtk::Button) {
    let menu = gio::Menu::new();
    let zoom = gio::Menu::new();
    let item = gio::MenuItem::new(None, None);
    item.set_attribute_value("custom", Some(&"zoom".to_variant()));
    zoom.append_item(&item);
    menu.append_section(None, &zoom);
    menu.append_section(None, items);
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    let part = |tooltip, action| gtk::Button::builder().tooltip_text(tooltip).action_name(action).build();
    let (out, level, into) = (part("Zoom Out", "win.zoom-out"), part("Reset Zoom", "win.zoom-reset"), part("Zoom In", "win.zoom-in"));
    out.set_icon_name("zoom-out-symbolic");
    level.set_label("100%");
    level.add_css_class("numeric");
    into.set_icon_name("zoom-in-symbolic");
    let controls = gtk::Box::builder().homogeneous(true).css_classes(["linked", "zoom-controls"]).build();
    for part in [&out, &level, &into] {
        controls.append(part);
    }
    popover.add_child(&controls, "zoom");
    let button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("Site Menu").popover(&popover).css_classes(["site-menu"]).build();
    (button, level)
}

/// Whether a host is this computer, so that no network is involved.
pub fn is_local(host: &str) -> bool {
    host == "localhost" || host.ends_with(".localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|address| address.is_loopback())
}

/// What the address bar shows for a page, and the part of it that stands out: the domain that somebody registered.
fn describe(url: &str) -> (String, std::ops::Range<usize>) {
    let uri = glib::Uri::parse(url, glib::UriFlags::PARSE_RELAXED).ok().filter(|uri| matches!(uri.scheme().as_str(), "http" | "https"));
    let Some((uri, host)) = uri.and_then(|uri| uri.host().filter(|host| !host.is_empty()).map(|host| (uri, host))) else {
        return (engine::url_for_display(url), 0..0);
    };
    // The engine decides how a host in another script is shown, since some imitate the names of others.
    let shown = engine::url_for_display(&format!("{}://{}/", uri.scheme(), if host.contains(':') { format!("[{host}]") } else { host.to_string() }));
    let shown = shown.split_once("://").map_or(shown.as_str(), |(_, rest)| rest).trim_end_matches('/').to_owned();
    let warning = if uri.scheme() == "http" && !is_local(&host) { "Not Secure — " } else { "" };
    let domain = engine::registrable_domain(url).filter(|domain| shown.ends_with(domain.as_str())).unwrap_or_else(|| shown.clone());
    let port = if uri.port() > 0 { format!(":{}", uri.port()) } else { String::new() };
    let end = warning.len() + shown.len();
    (format!("{warning}{shown}{port}"), end - domain.len()..end)
}

fn without_scheme(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest).trim_start_matches("www.")
}

/// The site that was visited most among those whose name starts with the typed text, and its address. Without
/// `complete`, only the one with exactly that name.
fn visited_site(typed: &str, complete: bool) -> Option<(String, String)> {
    if typed.is_empty() || typed.contains(|c: char| c.is_whitespace() || c == '/') {
        return None;
    }
    let start = typed.to_lowercase();
    let mut sites: HashMap<String, (i64, bool, String)> = HashMap::new();
    for (page, visits) in store::pages_of_sites(&start) {
        let Some((scheme @ ("http" | "https"), rest)) = page.url.split_once("://") else { continue };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let url = format!("{scheme}://{host}/");
        let shown = if host.contains("xn--") { engine::url_for_display(&url) } else { host.to_owned() };
        let shown = shown.split_once("://").map_or(shown.as_str(), |(_, rest)| rest).trim_end_matches('/');
        let shown = if start.starts_with("www.") { shown } else { shown.trim_start_matches("www.") };
        if host.contains('@') || !shown.starts_with(&start) || (!complete && shown != start) {
            continue;
        }
        let secure = scheme == "https";
        let site = sites.entry(shown.to_owned()).or_insert_with(|| (0, secure, url.clone()));
        site.0 += visits;
        if secure && !site.1 {
            (site.1, site.2) = (true, url);
        }
    }
    let (site, (_, _, url)) = sites.into_iter().max_by(|(a, x), (b, y)| (x.0, b.len(), b).cmp(&(y.0, a.len(), a)))?;
    Some((format!("{typed}{}", &site[start.len()..]), url))
}

/// Where the words are in a text, whatever their case.
fn matches(text: &str, words: &str) -> Vec<Range<usize>> {
    let words: Vec<Vec<char>> = words.split_whitespace().map(|word| word.to_lowercase().chars().collect()).collect();
    // Letters can have another length in lower case, so each keeps its place.
    let letters: Vec<(usize, usize, char)> = text.char_indices().flat_map(|(at, letter)| letter.to_lowercase().map(move |lower| (at, at + letter.len_utf8(), lower))).collect();
    let mut found = Vec::new();
    for word in &words {
        let mut at = 0;
        while at + word.len() <= letters.len() {
            if letters[at..at + word.len()].iter().map(|letter| letter.2).eq(word.iter().copied()) {
                found.push(letters[at].0..letters[at + word.len() - 1].1);
                at += word.len();
            } else {
                at += 1;
            }
        }
    }
    found
}

/// Reads the answer of a search engine: a list with the text that was asked for, and the list of suggestions.
fn web_suggestions(answer: &str, typed: &str) -> Vec<String> {
    let answer: serde_json::Value = serde_json::from_str(answer).unwrap_or_default();
    let mut found: Vec<String> = Vec::new();
    for text in answer[1].as_array().into_iter().flatten().filter_map(|text| text.as_str()) {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let known = |other: &str| other.to_lowercase() == text.to_lowercase();
        // Addresses among them would look like searches.
        let fits = !text.is_empty() && text.len() <= 200 && !text.contains(char::is_control) && !text.contains("://");
        if fits && !known(typed) && !found.iter().any(|other| known(other)) {
            found.push(text);
        }
    }
    found.truncate(5);
    found
}

impl Location {
    pub fn new(private: bool) -> Self {
        let address = gtk::Label::builder().ellipsize(pango::EllipsizeMode::End).build();
        let open = gtk::Button::builder().child(&address).hexpand(true).tooltip_text("Edit Address").css_classes(["address"]).build();
        let site_menu = gio::Menu::new();
        let (site_menu_button, zoom) = site_menu_button(&site_menu);
        let reload = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Reload").action_name("win.reload").build();
        let site_popover = site_menu_button.popover().expect("it has just got one");
        let row = gtk::Box::builder().css_classes(["linked"]).build();
        row.append(&site_menu_button);
        row.append(&open);
        let star = gtk::Button::builder().tooltip_text("Add Bookmark…").action_name("win.bookmark").visible(false).css_classes(["star"]).build();
        let magnifier = gtk::Button::builder().visible(false).css_classes(["zoom"]).build();
        let zoom_panel = ZoomPanel::new(&magnifier);
        row.append(&magnifier);
        row.append(&star);
        row.append(&reload);
        let progress = gtk::ProgressBar::builder().valign(gtk::Align::End).visible(false).can_target(false).pulse_step(0.08).css_classes(["osd"]).build();
        let display = gtk::Overlay::builder().child(&row).build();
        display.add_overlay(&progress);

        let entry = gtk::Entry::builder().placeholder_text(PLACEHOLDER).hexpand(true).input_purpose(gtk::InputPurpose::Url)
            .input_hints(gtk::InputHints::NO_SPELLCHECK | gtk::InputHints::NO_EMOJI).build();
        shortcuts::keep_from(&entry);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).build();
        let scroller = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(400).child(&list).build();
        let popover = gtk::Popover::builder().child(&scroller).autohide(false).has_arrow(false).position(gtk::PositionType::Bottom).css_classes(["menu", "suggestions"]).build();
        popover.set_can_focus(false);
        popover.set_parent(&entry);

        let root = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).css_classes(["location"]).build();
        root.add_named(&display, Some("display"));
        root.add_named(&entry, Some("edit"));
        let this = Location(Rc::new(Inner {
            root, address, site_menu, site_menu_for: Default::default(), site_menu_button, site_popover, site_panel: SitePanel::new(), zoom, reload, row, whole: Default::default(), slim: Default::default(), style: Cell::new(Style::Gnome), star, bookmark_panel: Default::default(), magnifier, zoom_panel, zoomed: Default::default(), progress, entry, popover, list, scroller, private,
            suggestions: Default::default(), completing: Default::default(), web: Default::default(), web_at: Default::default(), question: Default::default(), asking: Default::default(), full_url: Default::default(), typed: Default::default(), editing: Default::default(),
            updating: Default::default(), pulse: Default::default(), submit: Default::default(), cancel: Default::default(),
        }));
        let weak = Rc::downgrade(&this.0);
        open.connect_clicked(move |_| if let Some(this) = weak.upgrade().map(Location) { this.focus() });
        this.connect();
        this.show_address();
        this
    }

    fn connect(&self) {
        let weak = Rc::downgrade(&self.0);
        let get = move || weak.upgrade().map(Location);

        let actions = gio::SimpleActionGroup::new();
        let paste = gio::SimpleAction::new("paste-and-go", None);
        paste.connect_activate({ let get = get.clone(); move |_, _| if let Some(this) = get() {
            glib::spawn_future_local(async move {
                if let Ok(Some(text)) = this.entry.clipboard().read_text_future().await {
                    this.go(&text.split_whitespace().collect::<Vec<_>>().join(" "), false);
                }
            });
        } });
        actions.add_action(&paste);
        self.entry.insert_action_group("location", Some(&actions));
        let menu = gio::Menu::new();
        menu.append(Some("Paste and _Go"), Some("location.paste-and-go"));
        self.entry.set_extra_menu(Some(&menu));

        self.magnifier.connect_clicked({ let get = get.clone(); move |_| if let Some(this) = get() { this.zoom_panel.toggle() } });
        self.zoom_panel.popover.connect_closed({ let get = get.clone(); move |_| if let Some(this) = get() { this.show_magnifier() } });

        let duplicate = gtk::GestureClick::builder().button(gdk::BUTTON_MIDDLE).build();
        // Otherwise the header bar takes the click as one on the title bar.
        duplicate.connect_pressed(|gesture, _, _, _| { gesture.set_state(gtk::EventSequenceState::Claimed); });
        duplicate.connect_released(|gesture, _, _, _| if let Some(button) = gesture.widget() {
            let _ = button.activate_action("win.tab-duplicate", None);
        });
        self.reload.add_controller(duplicate);

        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave({ let get = get.clone(); move |_| if let Some(this) = get() {
            // While another window is in front, this one keeps its focus and with it what was typed.
            let inside = this.entry.root().and_then(|root| root.focus()).is_some_and(|widget| widget.is_ancestor(&this.entry));
            if inside { this.popover.popdown() } else { this.leave() }
        } });
        self.entry.add_controller(focus);
        self.popover.connect_visible_notify({ let root = self.root.downgrade(); move |popover| if let Some(root) = root.upgrade() {
            if popover.is_visible() { root.add_css_class("listing") } else { root.remove_css_class("listing") }
        } });
        self.entry.connect_changed({ let get = get.clone(); move |entry| {
            let clear = (!entry.text().is_empty()).then_some("edit-clear-symbolic");
            entry.set_icon_from_icon_name(gtk::EntryIconPosition::Secondary, clear);
            entry.set_icon_tooltip_text(gtk::EntryIconPosition::Secondary, clear.map(|_| "Clear"));
            let Some(this) = get() else { return };
            if this.editing.get() && !this.updating.get() {
                this.was_typed();
            }
            this.show_target();
        } });
        self.entry.connect_icon_press(|entry, position| if position == gtk::EntryIconPosition::Secondary {
            entry.set_text("");
            entry.grab_focus();
            keyboard::show_for(entry);
        });
        // GTK leaves the keyboard away while text is selected, and here that can be all there is to tap on.
        let taps = gtk::EventControllerLegacy::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        taps.connect_event(glib::clone!(#[weak(rename_to = entry)] self.entry, #[upgrade_or] glib::Propagation::Proceed, move |_, event| {
            if event.event_type() == gdk::EventType::TouchEnd && entry.selection_bounds().is_some() {
                keyboard::show_for(&entry);
            }
            glib::Propagation::Proceed
        }));
        self.entry.add_controller(taps);
        self.entry.connect_activate({ let get = get.clone(); move |_| if let Some(this) = get() { this.activate(false) } });
        self.list.connect_row_activated({ let get = get.clone(); move |_, row| if let Some(this) = get() { this.pick(row.index() as usize, false) } });

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(this) = get() else { return glib::Propagation::Proceed };
            let choosing = this.popover.is_visible();
            match key {
                gdk::Key::Escape => {
                    this.leave();
                    if let Some(cancel) = &*this.cancel.borrow() {
                        cancel();
                    }
                }
                gdk::Key::Down | gdk::Key::KP_Down if choosing => this.move_selection(1),
                gdk::Key::Up | gdk::Key::KP_Up if choosing => this.move_selection(-1),
                gdk::Key::Tab if choosing => this.move_selection(1),
                gdk::Key::ISO_Left_Tab if choosing => this.move_selection(-1),
                // As in other browsers, this completes the name of a site.
                gdk::Key::Return | gdk::Key::KP_Enter if state.contains(gdk::ModifierType::CONTROL_MASK) => {
                    let text = this.typed.borrow().trim().to_owned();
                    if let Some(url) = engine::url_from_input(&format!("www.{text}.com")) {
                        this.open(url, false);
                    }
                }
                gdk::Key::Return | gdk::Key::KP_Enter if state.contains(gdk::ModifierType::ALT_MASK) => this.activate(true),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.entry.add_controller(keys);
    }

    pub fn connect_submit(&self, run: impl Fn(String, bool) + 'static) {
        self.submit.replace(Some(Box::new(run)));
    }
    pub fn connect_cancel(&self, run: impl Fn() + 'static) {
        self.cancel.replace(Some(Box::new(run)));
    }

    /// Whether the address bar is in use, so that it has to stay where it is.
    pub fn is_busy(&self) -> bool {
        self.editing.get() || self.site_menu_button.is_active() || self.zoom_panel.popover.is_visible() || self.bookmark_popover().is_some_and(|popover| popover.is_visible())
    }
    pub fn is_editing(&self) -> bool {
        self.editing.get()
    }
    /// In narrow windows the address bar is at the bottom, and there is only space above it.
    pub fn set_whole(&self, whole: bool) {
        if self.whole.replace(whole) != whole {
            self.site_menu_button.set_popover(Some(if whole { &self.site_panel.popover } else { &self.site_popover }));
        }
        if !whole {
            self.zoom_panel.popover.popdown();
            self.close_bookmark();
        }
        self.address.set_halign(if whole { gtk::Align::Start } else { gtk::Align::Fill });
        self.show_address();
        self.show_target();
    }

    /// In a sidebar there is less room than the suggestions need, so they go beyond it.
    pub fn set_slim(&self, slim: bool) {
        self.slim.set(slim);
        self.popover.set_halign(if slim { gtk::Align::Start } else { gtk::Align::Fill });
    }

    pub fn set_style(&self, style: Style) {
        self.style.set(style);
    }

    fn bookmark_popover(&self) -> Option<gtk::Popover> {
        self.bookmark_panel.borrow().as_ref()?.0.upgrade()
    }
    fn close_bookmark(&self) {
        let popover = self.bookmark_popover();
        self.bookmark_panel.take();
        if let Some(popover) = popover {
            popover.popdown();
        }
    }
    /// Shows the bookmark below the star, to be changed. Returns whether there is a star, which some layouts do not have.
    pub fn edit_bookmark(&self, page: &store::Page, new: bool) -> bool {
        // The star also closes it.
        if self.bookmark_popover().is_some_and(|popover| popover.is_visible()) {
            self.close_bookmark();
            return true;
        }
        self.leave();
        if !self.star.is_visible() || !self.star.is_mapped() {
            return false;
        }
        self.close_bookmark();
        let popover = address_panels::show_bookmark(&self.star, page.clone(), new);
        self.bookmark_panel.replace(Some((popover.downgrade(), page.url.clone())));
        true
    }

    fn show_magnifier(&self) {
        let (empty, zoom) = { let zoomed = self.zoomed.borrow(); (zoomed.0.is_empty(), (zoomed.1 * 100.0).round() as i64) };
        let usual = store::number("default-zoom", 100);
        self.magnifier.set_icon_name(if zoom < usual { "globe-zoom-out-symbolic" } else { "globe-zoom-in-symbolic" });
        self.magnifier.set_tooltip_text(Some(&format!("Zoom: {zoom}%")));
        self.magnifier.set_visible(self.whole.get() && !empty && (zoom != usual || self.zoom_panel.popover.is_visible()));
    }

    /// Shows the zoom level of the page, also for a moment below the magnifier when it was changed.
    fn show_zoom(&self, url: &str, zoom: f64, loading: bool) {
        let (before, level) = self.zoomed.replace((url.to_owned(), zoom));
        self.zoom_panel.set_level(zoom);
        if before != url {
            self.zoom_panel.popover.popdown();
        }
        self.show_magnifier();
        // Another website can have another level, which is no change.
        if before == url && level != zoom && !loading && self.whole.get() && !self.editing.get() && !url.is_empty() {
            self.magnifier.set_visible(true);
            // It has no place yet if it was hidden.
            let weak = Rc::downgrade(&self.0);
            glib::timeout_add_local_once(Duration::from_millis(40), move || {
                if let Some(this) = weak.upgrade().filter(|this| this.magnifier.is_mapped()) {
                    this.zoom_panel.show_shortly();
                }
            });
        }
    }

    /// Shows whether what is in the entry is an address, or else with what it is searched.
    fn show_target(&self) {
        let selected = self.list.selected_row().map(|row| row.index() as usize);
        let icon = selected.and_then(|index| self.suggestions.borrow().get(index)?.icon.clone()).filter(|_| self.whole.get());
        if icon.is_some() {
            return self.entry.set_icon_from_paintable(gtk::EntryIconPosition::Primary, icon.as_ref());
        }
        let text = self.entry.text();
        let icon = self.whole.get().then(|| match engine::url_from_input(&text) {
            Some(_) if !text.trim().is_empty() => "globe-website-symbolic".to_owned(),
            _ => self.search_icon(),
        });
        self.entry.set_icon_from_icon_name(gtk::EntryIconPosition::Primary, icon.as_deref());
        self.entry.set_icon_activatable(gtk::EntryIconPosition::Primary, false);
    }

    /// Edge has a magnifier where the others show the search engine.
    fn search_icon(&self) -> String {
        if self.style.get() == Style::Edge { Style::Edge.icon("search", "") } else { store::search_engine().icon() }
    }

    /// Takes the button for reloading back, after it was somewhere else.
    pub fn take_reload(&self) {
        self.row.append(&self.reload);
    }
    /// Gives it away.
    pub fn give_reload(&self) {
        self.row.remove(&self.reload);
    }

    pub fn set_narrow(&self, narrow: bool) {
        self.popover.set_position(if narrow { gtk::PositionType::Top } else { gtk::PositionType::Bottom });
    }

    pub fn focus(&self) {
        self.zoom_panel.popover.popdown();
        self.close_bookmark();
        if !self.editing.replace(true) {
            let url = self.full_url.borrow().clone();
            self.set_text(&url);
            self.show_target();
            self.typed.replace(url);
            self.root.set_visible_child_name("edit");
            self.root.add_css_class("editing");
        }
        self.entry.grab_focus();
        // The cursor is at the start, so that a long address shows the website and not its end.
        self.entry.select_region(-1, 0);
        keyboard::show_for(&self.entry);
    }

    pub fn leave(&self) {
        self.popover.popdown();
        self.stop_asking();
        self.web.take();
        self.suggestions.take();
        if self.editing.replace(false) {
            self.root.set_visible_child_name("display");
            self.root.remove_css_class("editing");
        }
    }

    fn set_text(&self, text: &str) {
        self.updating.set(true);
        self.entry.set_text(text);
        self.entry.set_position(-1);
        self.updating.set(false);
    }

    fn show_address(&self) {
        let url = self.full_url.borrow().clone();
        let icon = match self.whole.get() {
            true if url.is_empty() => self.search_icon(),
            // The shield has a check mark, which would not be true for this.
            true if self.style.get() == Style::Firefox && describe(&url).0.starts_with("Not Secure") => "channel-insecure-symbolic".to_owned(),
            true => self.style.get().icon("site", "globe-tune-symbolic"),
            false => "view-more-symbolic".to_owned(),
        };
        // A new tab has no website, and the button only shows what is searched.
        self.star.set_visible(self.whole.get() && !url.is_empty());
        self.site_menu_button.set_can_target(!(self.whole.get() && url.is_empty()));
        // Setting it makes a new image each time.
        if self.site_menu_button.icon_name().as_deref() != Some(icon.as_str()) {
            self.site_menu_button.set_icon_name(&icon);
        }
        let (text, domain) = if url.is_empty() { (PLACEHOLDER.to_owned(), 0..0) } else { describe(&url) };
        // It comes from the engine with everything unusual escaped, so it cannot pass for a part of the website's name.
        let rest = url.split_once("://").and_then(|(_, rest)| Some(&rest[rest.find(['/', '?', '#'])?..])).filter(|rest| *rest != "/" && rest.is_ascii());
        let text = match rest {
            Some(rest) if self.whole.get() && !domain.is_empty() => format!("{text}{}", &rest[..rest.len().min(1000)]),
            _ => text,
        };
        self.address.set_label(&text);
        // The domain stands out, since that is what says whose page this is.
        let attributes = pango::AttrList::new();
        attributes.insert(pango::AttrInt::new_weight(pango::Weight::Normal));
        let warning = if text.starts_with("Not Secure") { text.find('—').unwrap_or(0) } else { 0 };
        for (from, to) in [(warning, domain.start), (domain.end, text.len())] {
            if from < to {
                let mut dim = pango::AttrInt::new_foreground_alpha(u16::MAX / 100 * 55);
                dim.set_start_index(from as u32);
                dim.set_end_index(to as u32);
                attributes.insert(dim);
            }
        }
        self.address.set_attributes(Some(&attributes));
    }

    pub fn show_page(&self, tab: &Tab) {
        let url = tab.url.borrow().clone();
        self.full_url.replace(if url == "about:blank" { String::new() } else { url.clone() });
        self.show_address();
        self.zoom.set_label(&format!("{:.0}%", tab.zoom.get() * 100.0));
        if self.bookmark_panel.borrow().as_ref().is_some_and(|(_, bookmarked)| *bookmarked != url) {
            self.close_bookmark();
        }
        let shown = self.full_url.borrow().clone();
        self.show_zoom(&shown, tab.zoom.get(), tab.has(engine::LOADING));

        if self.whole.get() {
            let (site, _) = describe(&url);
            self.site_panel.show(tab, site.strip_prefix("Not Secure — ").unwrap_or(&site));
        }

        let loading = tab.has(engine::LOADING);
        self.reload.set_icon_name(&if loading { "process-stop-symbolic".to_owned() } else { self.style.get().icon("reload", "view-refresh-symbolic") });
        let marked = store::is_bookmarked(&url);
        self.star.set_icon_name(&self.style.get().icon(if marked { "starred" } else { "star" }, "non-starred-symbolic"));
        self.star.set_tooltip_text(Some(if marked { "Edit Bookmark…" } else { "Add Bookmark…" }));
        if marked { self.star.add_css_class("marked") } else { self.star.remove_css_class("marked") }
        self.reload.set_tooltip_text(Some(if loading { "Stop" } else { "Reload" }));
        self.reload.set_action_name(Some(if loading { "win.stop" } else { "win.reload" }));
        self.show_loading(loading);

        self.fill_site_menu(marked, tab.has(engine::MUTED), tab.has(engine::PLAYS_AUDIO));
    }

    /// Has the menu made again, for other shortcuts.
    pub fn forget_site_menu(&self) {
        self.site_menu_for.take();
    }

    /// GTK makes new buttons for a menu whenever it changes, so it is left alone if the page needs the same one.
    fn fill_site_menu(&self, marked: bool, muted: bool, plays: bool) {
        if self.site_menu_for.replace(Some((marked, muted, plays))) == Some((marked, muted, plays)) {
            return;
        }
        self.site_menu.remove_all();
        let mut items = vec![("_Find…", "win.find")];
        if muted || plays {
            items.push((if muted { "Un_mute Tab" } else { "_Mute Tab" }, "win.mute"));
        }
        items.push((if marked { "Edit _Bookmark…" } else { "Add _Bookmark…" }, "win.bookmark"));
        items.push(("_Security & Permissions", "win.security"));
        for (label, action) in items {
            self.site_menu.append_item(&shortcuts::menu_item(label, action));
        }
    }

    /// The engine does not tell how far a page has loaded, so the bar only shows that it is.
    fn show_loading(&self, loading: bool) {
        let mut pulse = self.pulse.borrow_mut();
        self.progress.set_visible(loading);
        if loading && pulse.is_none() {
            let progress = self.progress.downgrade();
            *pulse = Some(glib::timeout_add_local(Duration::from_millis(80), move || match progress.upgrade() {
                Some(progress) => {
                    progress.pulse();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            }));
        } else if !loading && let Some(source) = pulse.take() {
            source.remove();
            // A bar that has pulsed asks for every frame of the screen, even when it is hidden, until it gets a fraction.
            self.progress.set_fraction(0.0);
        }
    }

    fn was_typed(&self) {
        let text = self.entry.text().to_string();
        let before = self.typed.replace(text.clone());
        // Only what is typed is completed. After deleting, the same letters would come back.
        self.completing.set(text.chars().count() > before.chars().count() && self.entry.position() as usize == text.chars().count());
        self.suggest();
        self.ask(text.trim());
        let weak = Rc::downgrade(&self.0);
        // The entry is still handling the key that brought us here.
        glib::idle_add_local_full(glib::Priority::HIGH, move || {
            if let Some(this) = weak.upgrade().map(Location) && this.editing.get() && this.entry.text() == text && this.list.selected_row().is_some_and(|row| row.index() == 0) {
                this.show_selected();
            }
            glib::ControlFlow::Break
        });
    }

    /// Puts what the selected suggestion stands for in the entry. What completes the typed text is selected, so that
    /// typing on replaces it.
    fn show_selected(&self) {
        let index = self.list.selected_row().map_or(0, |row| row.index());
        let Some(text) = self.suggestions.borrow().get(index as usize).map(|suggestion| suggestion.text.clone()) else { return };
        let typed = self.typed.borrow().chars().count();
        self.write_lines();
        if self.entry.text() != text {
            self.set_text(&text);
            if index == 0 && text.chars().count() > typed {
                self.entry.select_region(typed as i32, -1);
            }
        }
        self.show_target();
    }

    /// Lists what the typed text can mean, with what Enter does on top.
    fn suggest(&self) {
        self.list.remove_all();
        self.suggestions.borrow_mut().clear();
        let typed = self.typed.borrow().clone();
        let text = typed.trim();
        if text.is_empty() {
            return self.popover.popdown();
        }
        let address = engine::url_from_input(text);
        let site = visited_site(&typed, self.completing.get()).filter(|(site, _)| address.is_none() || site.len() > typed.len());
        let first = match (site, address) {
            (Some((text, url)), _) => Some((text, url)),
            (None, Some(url)) => Some((typed.clone(), url)),
            (None, None) => None,
        };
        match &first {
            Some((text, url)) => self.add_page(url, &store::title(url).unwrap_or_default(), Some(text.clone())),
            None => self.add_search(None, store::search_engine(), text, false),
        }
        for tab in app::matching_tabs(text, self.private, &self.root).into_iter().take(3) {
            let address = engine::url_for_display(&tab.url.borrow());
            let icon = tab.icon.borrow().as_ref().map_or_else(|| gtk::Image::from_icon_name("tab-new-symbolic"), |icon| gtk::Image::from_paintable(Some(icon)));
            let title = tab.display_title();
            let row = Row { icon, title: &title, detail: &format!("Switch to Tab — {address}"), link: true, bold: matches(&title, text), page: None };
            self.add(None, row, Target::Tab(tab), address.clone(), false);
        }
        let same = |url: &str| first.as_ref().is_some_and(|(_, first)| first.trim_end_matches('/') == url.trim_end_matches('/'));
        for page in store::suggest(text, 6).into_iter().filter(|page| !same(&page.url)).take(5) {
            self.add_page(&page.url, &page.title, None);
        }
        if first.is_some() {
            self.add_search(None, store::search_engine(), text, false);
        }
        self.web_at.set(self.suggestions.borrow().len());
        // Until there is an answer for this text, those for the one before are good if they fit.
        let lower = text.to_lowercase();
        self.web.borrow_mut().retain(|other| other.to_lowercase().starts_with(&lower));
        self.add_web();
        if !self.whole.get() {
            let current = store::search_engine().name;
            for engine in store::SEARCH_ENGINES.iter().filter(|engine| engine.name != current).take(2) {
                self.add_search(None, engine, text, false);
            }
        }
        self.list.select_row(self.list.row_at_index(0).as_ref());
        self.write_lines();
        self.scroller.vadjustment().set_value(0.0);
        // In Chrome there is a line around the address, and in Firefox the list is wider.
        let more = match self.style.get() { Style::Firefox => 0, _ => 2 };
        let least = if self.slim.get() { SLIM_LIST } else { 0 };
        let width = (self.root.width() + more).max(least);
        self.scroller.set_size_request(if self.whole.get() { width } else { -1 }, -1);
        self.popover.set_size_request(if self.whole.get() { -1 } else { self.entry.width().max(least) }, -1);
        self.popover.popup();
        // The entry does not lay the list out again when its length changes.
        self.popover.present();
    }

    fn add_page(&self, url: &str, title: &str, text: Option<String>) {
        let typed = self.typed.borrow().trim().to_owned();
        let address = engine::url_for_display(url);
        let bookmarked = store::is_bookmarked(url);
        let icon = if bookmarked && !self.whole.get() { gtk::Image::from_icon_name("starred-symbolic") } else { start_page::icon(url, 16) };
        let detail = if self.whole.get() { without_scheme(&address).trim_end_matches('/') } else { &address };
        let title = if title.is_empty() { detail } else { title };
        let page = (!bookmarked && store::title(url).is_some()).then_some(url);
        let row = Row { icon, title, detail, link: true, bold: matches(title, &typed), page };
        self.add(None, row, Target::Url(url.to_owned()), text.unwrap_or_else(|| address.clone()), false);
    }

    fn add_search(&self, at: Option<usize>, engine: &store::SearchEngine, text: &str, web: bool) {
        let style = if self.whole.get() { self.style.get() } else { Style::Gnome };
        let icon = gtk::Image::from_icon_name(&style.icon("search", "system-search-symbolic"));
        let typed = self.typed.borrow().trim().to_lowercase();
        // What the search engine adds is what tells its suggestions apart.
        let bold = if web && text.to_lowercase().starts_with(&typed) && text.is_char_boundary(typed.len()) { vec![typed.len()..text.len()] } else { Vec::new() };
        let detail = match style {
            Style::Firefox => format!("Search with {}", engine.name),
            Style::Chrome | Style::Edge if web => String::new(),
            _ => format!("{} Search", engine.name),
        };
        let row = Row { icon, title: text, detail: &detail, link: false, bold, page: None };
        let shown = if at.is_none() && self.suggestions.borrow().is_empty() { self.typed.borrow().clone() } else { text.to_owned() };
        self.add(at, row, Target::Url(engine.search(text)), shown, web);
    }

    fn add_web(&self) {
        for (index, text) in self.web.borrow().iter().enumerate() {
            self.add_search(Some(self.web_at.get() + index), store::search_engine(), text, true);
        }
    }

    fn add(&self, at: Option<usize>, row: Row, target: Target, text: String, web: bool) {
        let label = |text: &str, classes: &[&str]| gtk::Label::builder().label(text).xalign(0.0).hexpand(true).single_line_mode(true).ellipsize(pango::EllipsizeMode::End).css_classes(classes.to_vec()).build();
        row.icon.set_pixel_size(16);
        let icon = row.icon.paintable();
        let grid = gtk::Grid::builder().column_spacing(if self.whole.get() { 0 } else { 6 }).row_spacing(3).valign(gtk::Align::Center).build();
        grid.attach(&row.icon, 0, 0, 1, 1);
        let mut line = None;
        if self.whole.get() {
            let words = label("", &[]);
            grid.attach(&words, 1, 0, 1, 1);
            line = Some((words, Line { title: row.title.to_owned(), detail: row.detail.to_owned(), link: row.link, bold: row.bold }));
        } else {
            grid.attach(&label(row.title, &[]), 1, 0, 1, 1);
            grid.attach(&label(row.detail, &["dim-label", "caption"]), 1, 1, 1, 1);
        }
        if let Some(url) = row.page.filter(|_| self.whole.get()) {
            let remove = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Remove From History").valign(gtk::Align::Center).focus_on_click(false).can_focus(false).css_classes(["flat", "circular"]).build();
            let (weak, url) = (Rc::downgrade(&self.0), url.to_owned());
            remove.connect_clicked(move |_| {
                let (weak, url) = (weak.clone(), url.clone());
                // The button goes with its row.
                glib::idle_add_local_once(move || if let Some(this) = weak.upgrade().map(Location) { this.forget(&url) });
            });
            grid.attach(&remove, 2, 0, 1, 1);
        }
        let mut suggestions = self.suggestions.borrow_mut();
        let at = at.unwrap_or(suggestions.len());
        self.list.insert(&grid, at as i32);
        suggestions.insert(at, Suggestion { target, text, icon, web, line });
    }

    /// Writes the lines of the list. What the selected one says can be more than in the others, and in other colors.
    fn write_lines(&self) {
        let selected = self.list.selected_row().map_or(-1, |row| row.index());
        for (index, suggestion) in self.suggestions.borrow().iter().enumerate() {
            let Some((label, line)) = &suggestion.line else { continue };
            let (text, attributes) = self.write_line(line, index as i32 == selected);
            if label.text() != text {
                label.set_label(&text);
            }
            label.set_attributes(Some(&attributes));
        }
    }

    /// A line as in the browser of the style: the title, and the address in blue.
    fn write_line(&self, line: &Line, selected: bool) -> (String, pango::AttrList) {
        let firefox = self.style.get() == Style::Firefox;
        // Firefox says how it searches only where that would happen.
        let both = !line.detail.is_empty() && line.detail != line.title && (line.link || selected || !firefox);
        let text = if both { format!("{}{}{}", line.title, if firefox { "  •  " } else { " - " }, line.detail) } else { line.title.clone() };
        let attributes = pango::AttrList::new();
        let add = |mut attribute: pango::Attribute, range: Range<usize>| {
            attribute.set_start_index(range.start as u32);
            attribute.set_end_index(range.end as u32);
            attributes.insert(attribute);
        };
        let start = if both { text.len() - line.detail.len() } else { 0 };
        // There, the selected one is on blue.
        let blue = line.link && !(firefox && selected);
        if both {
            let dim = !(firefox && selected);
            add(pango::AttrInt::new_foreground_alpha(u16::MAX / 100 * 65).upcast(), line.title.len()..if dim && !line.link { text.len() } else { start });
            if firefox {
                add(pango::AttrFloat::new_scale(0.87).upcast(), start..text.len());
            }
        }
        if blue && (both || line.title == line.detail) {
            let (red, green, blue) = match (self.style.get(), adw::StyleManager::default().is_dark()) {
                (Style::Edge, false) => (0x0f, 0x54, 0xcd),
                (Style::Firefox, false) => (0x1b, 0x6a, 0xcb),
                (Style::Firefox, true) => (0x62, 0xa0, 0xea),
                (_, false) => (0x0b, 0x57, 0xd0),
                (_, true) => (0xa8, 0xc7, 0xfa),
            };
            add(pango::AttrColor::new_foreground(red * 257, green * 257, blue * 257).upcast(), start..text.len());
        }
        for range in &line.bold {
            add(pango::AttrInt::new_weight(pango::Weight::Bold).upcast(), range.clone());
        }
        if both && line.link && !firefox {
            for range in matches(&line.detail, self.typed.borrow().trim()) {
                add(pango::AttrInt::new_weight(pango::Weight::Bold).upcast(), start + range.start..start + range.end);
            }
        }
        (text, attributes)
    }

    /// Takes a page out of the history and out of the list.
    fn forget(&self, url: &str) {
        app::forget_page(url);
        if !self.editing.get() {
            return;
        }
        let first = self.suggestions.borrow().first().is_some_and(|first| matches!(&first.target, Target::Url(other) if other == url));
        if first {
            self.completing.set(false);
        }
        self.suggest();
        self.show_selected();
    }

    /// Asks the search engine what others search for, unless the text is none of its business.
    fn ask(&self, text: &str) {
        self.stop_asking();
        let wanted = !self.private && store::flag("search-suggestions", true) && store::search_engine().suggests;
        if !wanted || text.is_empty() || text.len() > 200 || text.contains("://") || text.contains('@') || engine::url_from_input(text).is_some() {
            return;
        }
        let (weak, text) = (Rc::downgrade(&self.0), text.to_owned());
        self.asking.replace(Some(glib::timeout_add_local_once(PAUSE, move || if let Some(this) = weak.upgrade().map(Location) {
            this.asking.take();
            let question = LAST_QUESTION.get() + 1;
            LAST_QUESTION.set(question);
            this.question.set(question);
            engine::fetch_suggestions(question, store::search_engine().name, &text);
        })));
    }
    fn stop_asking(&self) {
        self.question.set(0);
        if let Some(source) = self.asking.take() {
            source.remove();
        }
    }

    /// Takes the answer of the search engine. What Enter does stays as it is.
    pub fn answered(&self, question: u64, answer: &str) {
        if self.question.get() != question || !self.editing.get() {
            return;
        }
        self.question.set(0);
        let selected = self.list.selected_row().map_or(0, |row| row.index() as usize);
        if self.suggestions.borrow().get(selected).is_none_or(|suggestion| suggestion.web) {
            return;
        }
        let at = self.web_at.get();
        while self.suggestions.borrow().get(at).is_some_and(|suggestion| suggestion.web) {
            self.suggestions.borrow_mut().remove(at);
            if let Some(row) = self.list.row_at_index(at as i32) {
                self.list.remove(&row);
            }
        }
        let typed = self.typed.borrow().trim().to_owned();
        self.web.replace(web_suggestions(answer, &typed));
        self.add_web();
        self.write_lines();
        if self.popover.is_visible() {
            self.popover.present();
        }
    }

    fn move_selection(&self, by: i32) {
        let count = self.suggestions.borrow().len() as i32;
        if count == 0 {
            return;
        }
        let index = (self.list.selected_row().map_or(0, |row| row.index()) + by).rem_euclid(count);
        let row = self.list.row_at_index(index);
        self.list.select_row(row.as_ref());
        self.show_selected();
        if let Some(bounds) = row.and_then(|row| row.compute_bounds(&self.list)) {
            self.scroller.vadjustment().clamp_page(bounds.y() as f64, (bounds.y() + bounds.height()) as f64);
        }
    }

    fn activate(&self, new_tab: bool) {
        let count = self.suggestions.borrow().len();
        match self.list.selected_row().map(|row| row.index() as usize).filter(|index| *index < count) {
            Some(index) => self.pick(index, new_tab),
            None => self.go(self.entry.text().trim(), new_tab),
        }
    }

    fn go(&self, text: &str, new_tab: bool) {
        if !text.is_empty() {
            self.open(engine::url_from_input(text).unwrap_or_else(|| store::search_url(text)), new_tab);
        }
    }

    fn pick(&self, index: usize, new_tab: bool) {
        let target = self.suggestions.borrow().get(index).map(|suggestion| suggestion.target.clone());
        match target {
            Some(Target::Url(url)) => self.open(url, new_tab),
            Some(Target::Tab(tab)) => {
                self.leave();
                app::switch_to(&tab, &self.root);
            }
            None => {}
        }
    }

    fn open(&self, url: String, new_tab: bool) {
        if !new_tab {
            self.full_url.replace(url.clone());
            self.show_address();
        }
        self.leave();
        if let Some(submit) = &*self.submit.borrow() {
            submit(url, new_tab);
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        for source in [self.pulse.take(), self.asking.take()].into_iter().flatten() {
            source.remove();
        }
        self.popover.unparent();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_of_search_engines() {
        let answer = r#"["globe",["Globe","globe  browser","globe browser","https://globe.example/","हिंदी","a","b","c","d"],[],{"google:x":[1]}]"#;
        assert_eq!(web_suggestions(answer, "globe"), ["globe browser", "हिंदी", "a", "b", "c"]);
        for broken in ["", "<html>", "{}", "[]", r#"["a"]"#, r#"["a",[1,null]]"#] {
            assert!(web_suggestions(broken, "a").is_empty());
        }
    }

    #[test]
    fn matches_keep_their_place() {
        assert_eq!(matches("FlatPark - a flat", "flat"), [0..4, 13..17]);
        // The first letter is longer in lower case.
        assert_eq!(matches("İstanbul x", "x"), [10..11]);
        assert!(matches("abc", "").is_empty() && matches("a", "abc").is_empty());
    }
}
