// SPDX-License-Identifier: GPL-3.0-or-later
//! Extensions. The engine installs and runs them, and Globe has their buttons, menus and popups, and asks the user.
//!
//! All texts of an extension are its own words, so none is ever read as markup.
use crate::{app, engine::{self, Event}, ffi, side_panel, tab::Tab, window::Window};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::Value;
use std::{cell::{Cell, RefCell}, collections::{BTreeSet, HashMap}, rc::Rc, time::Duration};

pub const ICON: &str = "application-x-addon-symbolic";
/// How long a popup takes no input after it appears, as a click may be meant for what was there before.
const POPUP_INPUT_WAIT: Duration = Duration::from_millis(400);

struct Action {
    id: String,
    name: String,
    pinned: bool,
    /// It only shows for the pages that it is for.
    is_page_action: bool,
    has_options: bool,
    /// It opens the sidebar of the extension, which can have a button of the other kind as well.
    is_sidebar: bool,
    runs_in_private: bool,
    state: State,
    /// What it shows for some pages instead, by their view.
    tabs: HashMap<u64, State>,
}

#[derive(Clone, Default, PartialEq)]
struct State {
    title: String,
    icon: Option<gdk::Texture>,
    badge: String,
    /// The style of the badge, if the extension chose its colors.
    badge_class: Option<String>,
    enabled: bool,
}

struct Popup {
    view: u64,
    owner: u64,
    tab: Tab,
    popover: gtk::Popover,
    ready: Cell<bool>,
    shown: Cell<bool>,
}

thread_local! {
    static ICONS: RefCell<HashMap<u64, gdk::Texture>> = RefCell::new(HashMap::new());
    static ACTIONS: RefCell<Rc<Vec<Action>>> = RefCell::default();
    static REPORTED: RefCell<String> = const { RefCell::new(String::new()) };
    static POPUP: RefCell<Option<Rc<Popup>>> = const { RefCell::new(None) };
    static PROMPTS: RefCell<HashMap<u64, adw::AlertDialog>> = RefCell::new(HashMap::new());
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub fn icon_arrived(event: Event) {
    let Some(data) = event.data else { return };
    let format = match event.d {
        3 => gdk::MemoryFormat::R8g8b8a8Premultiplied,
        2 => gdk::MemoryFormat::R8g8b8a8,
        1 => gdk::MemoryFormat::B8g8r8a8Premultiplied,
        _ => gdk::MemoryFormat::B8g8r8a8,
    };
    let texture = gdk::MemoryTexture::new(event.a as i32, event.b as i32, format, &glib::Bytes::from_owned(data), event.c as usize);
    ICONS.with_borrow_mut(|icons| icons.insert(event.id, texture.upcast()));
}

pub fn changed(event: Event) {
    // Many pages change nothing that is seen.
    if REPORTED.with_borrow(|before| before == event.text()) {
        return;
    }
    let list: Value = serde_json::from_str(event.text()).unwrap_or_default();
    let mut used = BTreeSet::new();
    let mut state = |value: &Value| {
        let icon = value["icon"].as_str().and_then(|id| id.parse().ok()).inspect(|id| { used.insert(*id); });
        State {
            title: text(&value["title"]), badge: text(&value["badge"]), enabled: value["enabled"] == true,
            icon: icon.and_then(|id| ICONS.with_borrow(|icons| icons.get(&id).cloned())),
            badge_class: badge_class(value["background"].as_str(), value["color"].as_str()),
        }
    };
    let actions = list.as_array().into_iter().flatten().map(|action| Action {
        id: text(&action["id"]), name: text(&action["name"]), pinned: action["pinned"] == true, is_page_action: action["pageAction"] == true,
        has_options: action["options"] == true, is_sidebar: action["sidebar"] == true, runs_in_private: action["private"] == true, state: state(&action["state"]),
        tabs: action["tabs"].as_object().into_iter().flatten().filter_map(|(view, value)| Some((view.parse().ok()?, state(value)))).collect(),
    }).collect();
    ACTIONS.set(Rc::new(actions));
    // The bridge sends an icon again that was out of use.
    ICONS.with_borrow_mut(|icons| icons.retain(|id, _| used.contains(id)));
    REPORTED.set(event.s1.unwrap_or_default());
    for window in app::windows() {
        window.extensions.update(&window);
        side_panel::update(&window);
    }
}

/// A style for a badge with these colors, as 0xAARRGGBB.
fn badge_class(background: Option<&str>, color: Option<&str>) -> Option<String> {
    thread_local! {
        static STYLES: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
        static PROVIDER: gtk::CssProvider = {
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("there is a display"), &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
            provider
        };
    }
    let css = |name: &str, value: Option<&str>| value.and_then(|value| u32::from_str_radix(value, 16).ok())
        .map(|value| format!("{name}: rgba({}, {}, {}, {:.3}); ", value >> 16 & 255, value >> 8 & 255, value & 255, (value >> 24) as f64 / 255.0));
    let rules = [css("background-color", background), css("color", color)].into_iter().flatten().collect::<String>();
    if rules.is_empty() {
        return None;
    }
    let class = format!("badge-{}-{}", background.unwrap_or("none"), color.unwrap_or("none"));
    STYLES.with_borrow_mut(|styles| {
        // An extension could go through all colors there are.
        if styles.len() > 200 {
            styles.clear();
        }
        if styles.insert(format!("label.extension-badge.{class} {{ {rules}}}\n")) {
            PROVIDER.with(|provider| provider.load_from_string(&styles.iter().map(String::as_str).collect::<String>()));
        }
    });
    Some(class)
}

/// The icon of an extension with its badge.
struct Face {
    root: gtk::Overlay,
    image: gtk::Image,
    badge: gtk::Label,
    shown: RefCell<Option<State>>,
}
impl Face {
    fn new() -> Self {
        let image = gtk::Image::from_icon_name(ICON);
        image.set_pixel_size(16);
        let badge = gtk::Label::builder().halign(gtk::Align::End).valign(gtk::Align::End).visible(false).can_target(false).css_classes(["extension-badge"]).build();
        let root = gtk::Overlay::builder().child(&image).build();
        root.add_overlay(&badge);
        Self { root, image, badge, shown: Default::default() }
    }
    fn show(&self, state: &State) {
        if self.shown.borrow().as_ref() == Some(state) {
            return;
        }
        match &state.icon {
            Some(icon) => self.image.set_paintable(Some(icon)),
            None => self.image.set_icon_name(Some(ICON)),
        }
        self.badge.set_visible(!state.badge.is_empty());
        self.badge.set_text(&state.badge.chars().take(5).collect::<String>());
        let classes: Vec<_> = ["extension-badge"].into_iter().chain(state.badge_class.as_deref()).collect();
        self.badge.set_css_classes(&classes);
        self.shown.replace(Some(state.clone()));
    }
}

/// The buttons of extensions in a window: one for each that is pinned, and one with a list of all, which a narrow window
/// has at the bottom.
pub struct Toolbar {
    pub root: gtk::Box,
    pinned: RefCell<Vec<(String, gtk::Button, Face)>>,
    /// Around the buttons with the list. A popup of an extension without a button of its own comes from there.
    pub lists: [adw::Bin; 2],
}

/// The extensions that a window shows, with what they show for its page.
fn shown_in(window: &Window) -> Vec<(usize, State)> {
    let view = window.current().map_or(0, |tab| tab.view());
    let actions = ACTIONS.with_borrow(Rc::clone);
    actions.iter().enumerate().filter(|(_, action)| !window.private || action.runs_in_private).filter_map(|(index, action)| {
        let mut state = action.tabs.get(&view).unwrap_or(&action.state).clone();
        // Extensions can do nothing with a tab that has no page yet.
        state.enabled &= view != 0;
        (!action.is_page_action || state.enabled).then_some((index, state))
    }).collect()
}

/// The button of an extension, or else what opens its sidebar.
fn with_action<R>(id: &str, run: impl FnOnce(&Action) -> R) -> Option<R> {
    ACTIONS.with_borrow(Rc::clone).iter().filter(|action| action.id == id).min_by_key(|action| action.is_sidebar).map(run)
}

/// The name and the icon of the sidebar of an extension.
pub fn sidebar_face(window: &Window, id: &str) -> (String, Option<gdk::Texture>) {
    let view = window.current().map_or(0, |tab| tab.view());
    ACTIONS.with_borrow(Rc::clone).iter().filter(|action| action.id == id).max_by_key(|action| action.is_sidebar).map(|action| {
        let state = action.tabs.get(&view).unwrap_or(&action.state);
        (if state.title.is_empty() { action.name.clone() } else { state.title.clone() }, state.icon.clone())
    }).unwrap_or_default()
}

/// The view of the page that is shown where the widget is.
fn view_at(widget: &impl IsA<gtk::Widget>) -> u64 {
    Window::of(widget).and_then(|window| window.current()).map_or(0, |tab| tab.view())
}

fn click(widget: &impl IsA<gtk::Widget>, id: &str, sidebar: bool) {
    let view = view_at(widget);
    if view != 0 {
        unsafe { ffi::gb_extension_click(view, engine::c(id).as_ptr(), sidebar) };
    }
}

impl Toolbar {
    pub fn new() -> Self {
        let list = || {
            let button = gtk::MenuButton::builder().icon_name(ICON).tooltip_text("Extensions").build();
            button.set_create_popup_func(|button| button.set_popover(Some(&list_popover(button))));
            adw::Bin::builder().child(&button).visible(false).build()
        };
        Self { root: gtk::Box::builder().spacing(6).visible(false).build(), pinned: Default::default(), lists: [list(), list()] }
    }

    pub fn has_open_list(&self) -> bool {
        self.lists.iter().any(|list| list.child().and_downcast::<gtk::MenuButton>().is_some_and(|button| button.is_active()))
    }

    pub fn update(&self, window: &Window) {
        let shown = shown_in(window);
        if shown.is_empty() && !self.lists[0].is_visible() {
            return;
        }
        let actions = ACTIONS.with_borrow(Rc::clone);
        self.lists.iter().for_each(|list| list.set_visible(!shown.is_empty()));
        let pinned: Vec<_> = shown.iter().map(|(index, state)| (&actions[*index], state)).filter(|(action, _)| action.pinned && !action.is_sidebar).collect();
        let mut buttons = self.pinned.borrow_mut();
        if !buttons.iter().map(|button| &button.0).eq(pinned.iter().map(|(action, _)| &action.id)) {
            for (_, button, _) in buttons.drain(..) {
                close_popup_at(&button);
                self.root.remove(&button);
            }
            for (action, _) in &pinned {
                let face = Face::new();
                let button = gtk::Button::builder().child(&face.root).css_classes(["image-button", "extension"]).build();
                let id = action.id.clone();
                button.connect_clicked(move |button| click(button, &id, false));
                let menu = gtk::GestureClick::builder().button(3).build();
                let id = action.id.clone();
                menu.connect_pressed(move |gesture, _, _, _| if let Some(button) = gesture.widget() {
                    let popover = action_menu(&button, &id);
                    popover.set_parent(&button);
                    popover.connect_closed(|popover| {
                        let popover = popover.clone();
                        glib::idle_add_local_once(move || popover.unparent());
                    });
                    popover.popup();
                });
                button.add_controller(menu);
                self.root.append(&button);
                buttons.push((action.id.clone(), button, face));
            }
        }
        for ((action, state), (_, button, face)) in pinned.iter().zip(buttons.iter()) {
            face.show(state);
            let title = if state.title.is_empty() { &action.name } else { &state.title };
            if button.tooltip_text().as_deref() != Some(title) {
                button.set_tooltip_text(Some(title));
            }
            button.set_sensitive(state.enabled);
        }
        self.root.set_visible(!buttons.is_empty());
    }

    /// Where the popup of an extension comes from.
    fn anchor(&self, id: &str, narrow: bool) -> gtk::Widget {
        let pinned = self.pinned.borrow().iter().find(|button| button.0 == id && !narrow).map(|button| button.1.clone().upcast());
        pinned.unwrap_or_else(|| self.lists[narrow as usize].clone().upcast())
    }
}

/// The list of all extensions, for the button that it opens at.
fn list_popover(button: &gtk::MenuButton) -> gtk::Popover {
    let rows = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let popover = gtk::Popover::builder().css_classes(["extension-list"]).build();
    let heading = gtk::Label::builder().label("Extensions").xalign(0.0).css_classes(["heading"]).build();
    rows.append(&heading);
    let actions = ACTIONS.with_borrow(Rc::clone);
    for (index, state) in Window::of(button).map(|window| shown_in(&window)).unwrap_or_default() {
        let action = &actions[index];
        let face = Face::new();
        face.show(&state);
        let name = gtk::Label::builder().label(if action.is_sidebar { format!("{} Sidebar", action.name) } else { action.name.clone() }).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(32).build();
        let content = gtk::Box::builder().spacing(12).build();
        content.append(&face.root);
        content.append(&name);
        let open = gtk::Button::builder().child(&content).css_classes(["flat"]).sensitive(state.enabled).tooltip_text(&state.title).hexpand(true).build();
        let (id, sidebar) = (action.id.clone(), action.is_sidebar);
        open.connect_clicked(glib::clone!(#[weak] popover, #[weak] button, move |_| {
            popover.popdown();
            click(&button, &id, sidebar);
        }));
        let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("More").css_classes(["flat"]).build();
        let id = action.id.clone();
        more.set_create_popup_func(move |more| more.set_popover(Some(&action_menu(more, &id))));
        let row = gtk::Box::builder().spacing(3).build();
        row.append(&open);
        // The menu is the one of the button, unless there is none.
        more.set_visible(!sidebar || !actions.iter().any(|other| other.id == action.id && !other.is_sidebar));
        row.append(&more);
        rows.append(&row);
    }
    rows.append(&gtk::Separator::builder().margin_top(6).margin_bottom(6).build());
    for (label, action) in [("Get Extensions", "win.get-extensions"), ("Manage Extensions", "win.extensions")] {
        let item = gtk::Button::builder().label(label).css_classes(["flat"]).build();
        item.connect_clicked(glib::clone!(#[weak] popover, #[weak] button, move |_| {
            popover.popdown();
            let _ = button.activate_action(action, None);
        }));
        rows.append(&item);
    }
    let scroll = gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).propagate_natural_width(true)
        .max_content_height(480).child(&rows).build();
    popover.set_child(Some(&scroll));
    popover
}

/// The menu of the button of an extension.
fn action_menu(widget: &impl IsA<gtk::Widget>, id: &str) -> gtk::PopoverMenu {
    let view = view_at(widget);
    let actions = gio::SimpleActionGroup::new();
    let menu = gio::Menu::new();
    if view != 0 {
        let items = engine::take(unsafe { ffi::gb_extension_button_menu(view, engine::c(id).as_ptr()) }).unwrap_or_default();
        add_menu_items(&menu, &actions, "extension", view, &items, false);
    }
    let own = gio::Menu::new();
    let add = |name: &str, label: &str, enabled: bool, run: Box<dyn Fn()>| {
        let action = gio::SimpleAction::new(name, None);
        action.set_enabled(enabled);
        action.connect_activate(move |_, _| run());
        actions.add_action(&action);
        own.append(Some(label), Some(&format!("extension.{name}")));
    };
    let (options, pinned, sidebar) = with_action(id, |action| (action.has_options, action.pinned, action.is_sidebar)).unwrap_or_default();
    let c_id = engine::c(id);
    if options {
        let id = c_id.clone();
        add("options", "_Options", view != 0, Box::new(move || unsafe { ffi::gb_extension_options(view, id.as_ptr()) }));
    }
    if !sidebar {
        add("pin", if pinned { "_Unpin From Toolbar" } else { "_Pin to Toolbar" }, true, Box::new(move || unsafe { ffi::gb_extension_pin(c_id.as_ptr(), !pinned) }));
    }
    own.append(Some("_Manage Extensions"), Some("win.extensions"));
    menu.append_section(None, &own);
    let popover = gtk::PopoverMenu::from_model(Some(&menu));
    popover.insert_action_group("extension", Some(&actions));
    popover
}

/// Adds what extensions have for a menu. Several items of one extension go into a submenu with its name, if that is wanted.
pub fn add_menu_items(menu: &gio::Menu, actions: &gio::SimpleActionGroup, group: &str, view: u64, menus: &str, submenus: bool) {
    let menus: Value = serde_json::from_str(menus).unwrap_or_default();
    for extension in menus.as_array().into_iter().flatten() {
        let items: Vec<&Value> = extension["items"].as_array().into_iter().flatten().collect();
        let place = gio::Menu::new();
        fill(&place, actions, group, view, &items, None);
        if submenus && items.iter().filter(|item| item["parent"].is_null()).count() > 1 {
            let named = gio::Menu::new();
            named.append_submenu(Some(&text(&extension["name"]).replace('_', "__")), &place);
            menu.append_section(None, &named);
        } else {
            menu.append_section(None, &place);
        }
    }
}

fn fill(menu: &gio::Menu, actions: &gio::SimpleActionGroup, group: &str, view: u64, items: &[&Value], parent: Option<u64>) {
    let mut section = gio::Menu::new();
    menu.append_section(None, &section);
    for item in items.iter().filter(|item| item["parent"].as_u64() == parent) {
        let Some(id) = item["id"].as_u64() else { continue };
        if item["type"] == "separator" {
            section = gio::Menu::new();
            menu.append_section(None, &section);
            continue;
        }
        let title = text(&item["title"]).replace('_', "__");
        // One that is its own parent would never end.
        if parent != Some(id) && items.iter().any(|other| other["parent"].as_u64() == Some(id)) {
            let submenu = gio::Menu::new();
            fill(&submenu, actions, group, view, items, Some(id));
            section.append_submenu(Some(&title), &submenu);
            continue;
        }
        let name = format!("item-{id}");
        let action = if item["type"] == "checkbox" || item["type"] == "radio" {
            gio::SimpleAction::new_stateful(&name, None, &(item["checked"] == true).to_variant())
        } else {
            gio::SimpleAction::new(&name, None)
        };
        action.set_enabled(item["enabled"] == true);
        action.connect_activate(move |_, _| unsafe { ffi::gb_extension_menu_click(view, id) });
        actions.add_action(&action);
        section.append(Some(&title), Some(&format!("{group}.{name}")));
    }
}

/// Prepares the popup of an extension, which stays hidden until its page has something to show.
pub fn open_popup(event: Event) {
    let (view, owner) = (event.id, event.view);
    dismiss_popup();
    // The user may have gone to another tab since the click.
    let Some(window) = app::windows().into_iter().find(|window| window.current().is_some_and(|tab| owner != 0 && tab.view() == owner)) else {
        return unsafe { ffi::gb_popup_dismissed(view) };
    };
    let id = event.text().to_owned();
    let tab = Tab::new_popup(window.private);
    // The name is the one that was installed. The page could call itself anything.
    let name = with_action(&id, |action| action.name.clone()).unwrap_or(id.clone());
    let title = gtk::Label::builder().label(&name).ellipsize(gtk::pango::EllipsizeMode::End).width_request(200).max_width_chars(20).css_classes(["caption-heading", "dim-label"]).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&title);
    content.append(&tab.root);
    let popover = gtk::Popover::builder().child(&content).css_classes(["extension-popup"]).build();
    popover.set_parent(&window.extensions.anchor(&id, window.is_narrow()));
    let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    // The page could keep Escape to itself otherwise.
    keys.connect_key_pressed(|_, key, _, _| if key == gdk::Key::Escape {
        dismiss_popup();
        glib::Propagation::Stop
    } else {
        glib::Propagation::Proceed
    });
    popover.add_controller(keys);
    popover.connect_closed(move |_| if popup(view).is_some() { dismiss_popup() });
    unsafe { ffi::gb_popup_adopt(view, window.private, window.scale()) };
    POPUP.set(Some(Rc::new(Popup { view, owner, tab: tab.clone(), popover, ready: Default::default(), shown: Default::default() })));
    resize_popup(view, event.a, event.b);
    tab.page.set_can_target(false);
    tab.page.set_can_focus(false);
    tab.adopt(view);
    // A hidden page would not paint, and never be ready.
    unsafe { ffi::gb_view_set_visible(view, true) };
    tab.page.connect_frame(move || show_popup(view, false));
}

fn popup(view: u64) -> Option<Rc<Popup>> {
    POPUP.with_borrow(Clone::clone).filter(|popup| popup.view == view)
}
pub fn popup_tab(view: u64) -> Option<Tab> {
    popup(view).map(|popup| popup.tab.clone())
}
pub fn has_popup() -> bool {
    POPUP.with_borrow(Option::is_some)
}

pub fn resize_popup(view: u64, width: i64, height: i64) {
    let Some(popup) = popup(view) else { return };
    let monitor = popup.popover.root().and_then(|root| WidgetExt::display(&root).monitor_at_surface(&root.surface()?)).map(|monitor| monitor.geometry());
    let (most_width, most_height) = monitor.map_or((800, 600), |monitor| ((monitor.width() - 24).min(800), (monitor.height() - 140).min(600)));
    popup.tab.page.set_fixed_size((width as i32).clamp(25, most_width.max(25)), (height as i32).clamp(25, most_height.max(25)));
}

/// Shows a popup once the engine says that it is ready and its page has painted at its size.
pub fn show_popup(view: u64, ready: bool) {
    let Some(popup) = popup(view) else { return };
    popup.ready.set(popup.ready.get() || ready);
    if popup.shown.get() || !popup.ready.get() || !popup.tab.page.has_frame_of_its_size() {
        return;
    }
    let is_wanted = Window::of(&popup.popover).is_some_and(|window| window.window.is_active() && window.current().is_some_and(|tab| tab.view() == popup.owner));
    if !is_wanted {
        return dismiss_popup();
    }
    popup.shown.set(true);
    popup.popover.popup();
    glib::timeout_add_local_once(POPUP_INPUT_WAIT, move || if let Some(popup) = self::popup(view) {
        popup.tab.page.set_can_target(true);
        popup.tab.page.set_can_focus(true);
        popup.tab.page.grab_focus();
        unsafe { ffi::gb_popup_shown(view) };
    });
}

pub fn dismiss_popup() {
    let Some(popup) = POPUP.take() else { return };
    unsafe { ffi::gb_popup_dismissed(popup.view) };
    popup.tab.close_popover();
    let window = Window::of(&popup.popover);
    popup.popover.popdown();
    // This may be about to be called by something in it.
    glib::idle_add_local_once(move || {
        popup.tab.page.detach();
        // The button would have the focus now, and what is typed next would not get to the page.
        if let Some(tab) = window.filter(|_| popup.shown.get()).and_then(|window| window.current()) {
            tab.focus();
        }
        popup.popover.unparent();
    });
}
/// The page that a popup is for is no longer seen.
pub fn dismiss_popup_for_other(window: &Window, view: u64) {
    if POPUP.with_borrow(|popup| popup.as_ref().is_some_and(|popup| popup.owner != view && Window::of(&popup.popover).as_ref() == Some(window))) {
        dismiss_popup();
    }
}
fn close_popup_at(button: &gtk::Button) {
    if POPUP.with_borrow(|popup| popup.as_ref().is_some_and(|popup| popup.popover.parent().as_ref() == Some(button.upcast_ref()))) {
        dismiss_popup();
    }
}

fn add_groups(content: &gtk::Box, groups: &Value) {
    let add = |text: &str, classes: &[&str], indent: i32| {
        content.append(&gtk::Label::builder().label(text).xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).css_classes(classes.to_vec()).margin_start(indent).build());
    };
    for group in groups.as_array().into_iter().flatten() {
        add(group["heading"].as_str().unwrap_or(""), &["heading"], 0);
        for line in group["lines"].as_array().into_iter().flatten() {
            add(&format!("• {}", line.as_str().unwrap_or("")), &[], 12);
        }
    }
}

/// The extensions that were tried in Globe and work, by the names that Mozilla signed. The README lists them too.
const TESTED: [&str; 11] = [
    "uBlock Origin", "ClearURLs", "Dark Reader", "I still don't care about cookies", "Privacy Badger", "Return YouTube Dislike",
    "SingleFile", "SponsorBlock for YouTube - Skip Sponsorships", "Stylus", "Vimium", "Violentmonkey",
];

/// Asks whether an extension is to be installed, or may do more than it could. Nothing happens unless the user says so.
pub fn ask(event: Event) {
    let (id, installs, signed, updates) = (event.id, event.a != 0, event.b != 0, event.c != 0);
    let answer = move |accepted: bool| unsafe { ffi::gb_answer_yes_no(id, accepted) };
    let Some(window) = app::active_window() else { return answer(false) };
    // It would cover the question, and take the first click.
    dismiss_popup();
    let texts: Value = serde_json::from_str(event.s2.as_deref().unwrap_or_default()).unwrap_or_default();
    let line = |key: &str| texts[key].as_str().filter(|text| !text.is_empty());
    let body = [line("version"), line("intro")].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    let dialog = adw::AlertDialog::new(Some(event.text()), Some(&body));
    let accept = if !installs { "_Allow" } else if updates { "_Update" } else { "_Install" };
    dialog.add_responses(&[("cancel", if installs { "_Cancel" } else { "_Deny" }), ("accept", accept)]);
    dialog.set_response_appearance("accept", adw::ResponseAppearance::Suggested);
    // A key that was pressed for something else must not accept.
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");

    let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    add_groups(&content, &texts["groups"]);
    if let Some(kept) = line("keptIntro") {
        let more = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_top(6).build();
        add_groups(&more, &texts["keptGroups"]);
        let label = gtk::Label::builder().label(kept).xalign(0.0).wrap(true).build();
        content.append(&gtk::Expander::builder().label_widget(&label).child(&more).build());
    }
    let all = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    all.append(&gtk::ScrolledWindow::builder().hscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).max_content_height(280).child(&content).build());
    if let Some(notice) = line("notice") {
        all.append(&gtk::Label::builder().label(notice).xalign(0.0).wrap(true).css_classes(["dim-label"]).build());
    }
    if installs && !updates && !(signed && TESTED.iter().any(|name| event.text().contains(&format!("“{name}”")))) {
        let note = "Extensions are experimental, and this one has not been tested in Globe. It was made for Firefox, and may not work here.";
        all.append(&gtk::Label::builder().label(note).xalign(0.0).wrap(true).css_classes(["warning"]).build());
    }
    if installs && !signed {
        let trust = gtk::CheckButton::builder().label("I trust this extension").build();
        dialog.set_response_enabled("accept", false);
        trust.connect_toggled(glib::clone!(#[weak] dialog, move |trust| dialog.set_response_enabled("accept", trust.is_active())));
        all.append(&trust);
    }
    dialog.set_extra_child(Some(&all));
    dialog.connect_response(None, move |_, response| if PROMPTS.with_borrow_mut(|prompts| prompts.remove(&id)).is_some() {
        answer(response == "accept");
    });
    PROMPTS.with_borrow_mut(|prompts| prompts.insert(id, dialog.clone()));
    dialog.present(Some(&window.window));
}
/// The extension no longer wants what it asked for.
pub fn withdraw_prompt(id: u64) {
    if let Some(dialog) = PROMPTS.with_borrow_mut(|prompts| prompts.remove(&id)) {
        dialog.force_close();
    }
}

pub fn notice(title: &str, body: &str) {
    eprintln!("Globe: {title}: {body}");
    let Some(window) = app::active_window() else { return };
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    dialog.add_response("ok", "_OK");
    dialog.present(Some(&window.window));
}

pub fn install(path: &std::path::Path) {
    use std::os::unix::ffi::OsStrExt;
    // The engine has no use for a theme.
    if let Some(manifest) = crate::xpi::theme(path) {
        return crate::theme::install(path, &manifest);
    }
    if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
        unsafe { ffi::gb_install_extension(path.as_ptr()) };
    }
}
pub fn choose_file() {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Extensions"));
    ["xpi", "zip"].iter().for_each(|suffix| filter.add_suffix(suffix));
    let filters = gio::ListStore::from_iter([filter]);
    let dialog = gtk::FileDialog::builder().title("Install Extension").filters(&filters).build();
    let window = app::active_window().map(|window| window.window.clone());
    dialog.open(window.as_ref(), gio::Cancellable::NONE, |file| if let Some(path) = file.ok().and_then(|file| file.path()) {
        install(&path);
    });
}

/// Does what an extension asks for with the tabs and windows. The engine has to know of each change before the answer.
pub fn window_request(event: Event) {
    let id = event.id;
    let request: Value = serde_json::from_str(event.text()).unwrap_or_default();
    let done = move |result: Result<u64, &str>| {
        app::windows().iter().for_each(|window| window.report(false));
        let error = result.err().map(engine::c);
        unsafe { ffi::gb_window_request_done(id, error.as_ref().map_or(std::ptr::null(), |error| error.as_ptr()), result.unwrap_or(0)) };
    };
    let number = |key: &str| request[key].as_u64().unwrap_or(0);
    let find_window = |key: u64| app::windows().into_iter().find(|window| window.key() == key && !window.closing.get());
    let find_tab = |view: u64| app::tab_with_view(view).and_then(|tab| Some((Window::of(&tab.root)?, tab)));
    let size = |key: &str| request[key].as_i64().unwrap_or(0).clamp(0, 10000) as i32;
    let state = request["state"].as_u64();
    const GONE: &str = "The tab or the window is gone";
    const PRIVATE: &str = "Tabs cannot move between incognito windows and others";
    match request["kind"].as_str().unwrap_or("") {
        "move" => {
            let moves: Vec<_> = request["moves"].as_array().into_iter().flatten().map(|item| {
                (find_tab(item["view"].as_u64().unwrap_or(0)), find_window(item["window"].as_u64().unwrap_or(0)), item["index"].as_u64().unwrap_or(0))
            }).collect();
            // Either all of them move or none.
            for (from, to, _) in &moves {
                match (from, to) {
                    (Some((from, _)), Some(to)) if from.private == to.private => {}
                    (Some(_), Some(_)) => return done(Err(PRIVATE)),
                    _ => return done(Err(GONE)),
                }
            }
            for (from, to, index) in moves {
                if let (Some((from, tab)), Some(to)) = (from, to) {
                    from.move_tab(&tab, &to, index.min(i32::MAX as u64) as i32);
                }
            }
            done(Ok(0));
        }
        "activate" => match find_tab(number("view")) {
            Some((window, tab)) => {
                window.show_tab(&tab);
                done(Ok(0));
            }
            None => done(Err(GONE)),
        },
        "pin" => match find_tab(number("view")) {
            Some((window, tab)) => {
                window.pin_tab(&tab, request["pinned"] == true);
                done(Ok(0));
            }
            None => done(Err(GONE)),
        },
        // Its page has agreed to close.
        "close" => match find_tab(number("view")) {
            Some((window, tab)) => {
                window.tab_was_closed(&tab);
                done(Ok(0));
            }
            None => done(Err(GONE)),
        },
        "open" => {
            let private = request["private"] == true;
            let moved = if number("view") != 0 {
                match find_tab(number("view")) {
                    Some((from, _)) if from.private != private => return done(Err(PRIVATE)),
                    Some(found) => Some(found),
                    None => return done(Err(GONE)),
                }
            } else {
                None
            };
            let window = app::new_empty_window(private);
            window.arrange(size("width"), size("height"), state);
            let urls: Vec<&str> = request["urls"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            match moved {
                Some((from, tab)) => from.move_tab(&tab, &window, 0),
                None if urls.is_empty() => { window.open_new_tab(); }
                None => urls.iter().enumerate().for_each(|(index, url)| window.append(index == 0).load(url)),
            }
            window.present();
            done(Ok(window.key()));
        }
        "change" => match find_window(number("window")) {
            Some(window) => {
                window.arrange(size("width"), size("height"), state);
                if request["focused"] == true {
                    window.present();
                }
                done(Ok(0));
            }
            None => done(Err(GONE)),
        },
        "remove" => match find_window(number("window")) {
            Some(window) => {
                let key = window.key();
                window.close_all_tabs();
                drop(window);
                // Its pages may ask to stay.
                let tries = Cell::new(0);
                glib::timeout_add_local(Duration::from_millis(50), move || {
                    tries.set(tries.get() + 1);
                    let open = app::windows().into_iter().find(|window| window.key() == key);
                    if open.as_ref().is_some_and(|window| window.closing.get()) && tries.get() < 1200 {
                        return glib::ControlFlow::Continue;
                    }
                    done(if open.is_none() { Ok(0) } else { Err("The window was not closed") });
                    glib::ControlFlow::Break
                });
            }
            None => done(Err(GONE)),
        },
        _ => done(Err("Not supported")),
    }
}
