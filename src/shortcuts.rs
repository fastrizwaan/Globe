// SPDX-License-Identifier: GPL-3.0-or-later
//! Keyboard shortcuts. A page gets most keys first, and the browser those that the page made no use of. The user can
//! change them in the preferences or in a text file, which also works on another computer.
use crate::{app, engine, ffi, page_view::PageView, store, window::Window};
use gtk::{gdk, gio, glib, prelude::*};
use std::{cell::{Cell, RefCell}, collections::BTreeMap, path::PathBuf};

/// Something that has shortcuts.
pub struct Action {
    pub name: &'static str,
    pub title: &'static str,
    keys: &'static [&'static str],
    /// Whether its keys are the browser's even while a page has the focus.
    reserved: bool,
}
const fn action(name: &'static str, title: &'static str, keys: &'static [&'static str], reserved: bool) -> Action {
    Action { name, title, keys, reserved }
}

pub const SECTIONS: &[(&str, &[Action])] = &[
    ("Tabs and Windows", &[
        action("win.new-tab", "New Tab", &["<Control>t"], true),
        action("win.close-tab", "Close Tab", &["<Control>w"], true),
        action("win.reopen-tab", "Reopen Closed Tab", &["<Control><Shift>t"], true),
        action("win.next-tab", "Next Tab", &["<Control>Page_Down", "<Control>Tab"], true),
        action("win.previous-tab", "Previous Tab", &["<Control>Page_Up", "<Control><Shift>Tab"], true),
        action("win.overview", "View All Tabs", &["<Control><Shift>o"], true),
        action("win.search-tabs", "Search Tabs", &["<Control><Shift>a"], true),
        action("win.tab-sidebar", "Open or Close the Tab Sidebar", &["F9"], false),
        action("app.new-window", "New Window", &["<Control>n"], true),
        action("app.new-private-window", "New Incognito Window", &["<Control><Shift>n", "<Control><Shift>p"], true),
        action("app.quit", "Quit", &["<Control>q"], true),
    ]),
    ("Navigation", &[
        action("win.focus-location", "Go to Address Bar", &["<Control>l", "<Alt>d", "F6"], true),
        action("win.back", "Back", &["<Alt>Left"], false),
        action("win.forward", "Forward", &["<Alt>Right"], false),
        action("win.home", "Home", &["<Alt>Home"], false),
        action("win.reload", "Reload", &["<Control>r", "F5"], false),
        action("win.reload-bypass-cache", "Reload Without Cache", &["<Control><Shift>r"], false),
        action("win.stop", "Stop", &["Escape"], false),
    ]),
    ("Pages", &[
        action("win.find", "Find in Page", &["<Control>f"], false),
        action("win.find-next", "Next Match", &["<Control>g"], false),
        action("win.find-previous", "Previous Match", &["<Control><Shift>g"], false),
        action("win.zoom-in", "Zoom In", &["<Control>plus", "<Control>equal", "<Control>KP_Add"], false),
        action("win.zoom-out", "Zoom Out", &["<Control>minus", "<Control>KP_Subtract"], false),
        action("win.zoom-reset", "Reset Zoom", &["<Control>0"], false),
        action("win.bookmark", "Bookmark Page", &["<Control>d"], false),
        action("win.mute", "Mute Tab", &["<Control>m"], false),
        action("win.view-source", "View Source", &["<Control>u"], false),
        action("win.fullscreen", "Fullscreen", &["F11"], false),
    ]),
    ("General", &[
        action("win.bookmarks", "Bookmarks", &["<Control><Alt>b"], false),
        action("app.bookmarks-bar", "Bookmarks Bar", &["<Control><Shift>b"], false),
        action("win.history", "History", &["<Control>h"], false),
        action("win.downloads", "Downloads", &["<Control>j", "<Control><Shift>y"], false),
        action("win.screenshot", "Take Screenshot", &["<Control><Shift>s"], false),
        action("win.menu", "Main Menu", &["F10"], false),
        action("app.preferences", "Preferences", &["<Control>comma"], false),
        action("app.shortcuts", "Keyboard Shortcuts", &["<Control>question"], false),
    ]),
];

/// Leaves whatever is open, for which nobody expects another key.
const FIXED: &str = "win.stop";

struct Binding {
    key: gdk::Key,
    modifiers: gdk::ModifierType,
    text: String,
    action: &'static Action,
    custom: bool,
}

type MenuItems = Vec<(String, String)>;

thread_local! {
    /// The keys of the actions that do not have their usual ones.
    static CUSTOM: RefCell<BTreeMap<&'static str, Vec<String>>> = const { RefCell::new(BTreeMap::new()) };
    static BINDINGS: RefCell<Vec<Binding>> = const { RefCell::new(Vec::new()) };
    /// The menus that show shortcuts, which change along with them.
    static MENUS: RefCell<Vec<(glib::WeakRef<gio::Menu>, MenuItems)>> = const { RefCell::new(Vec::new()) };
    /// The next keys are for the preferences.
    static PAUSED: Cell<bool> = const { Cell::new(false) };
}

fn actions() -> impl Iterator<Item = &'static Action> {
    SECTIONS.iter().flat_map(|section| section.1)
}
/// The actions that can get other keys.
pub fn is_fixed(action: &Action) -> bool {
    action.name == FIXED
}
/// The name in the file, without the part that only the program needs.
fn short_name(action: &Action) -> &'static str {
    action.name.split_once('.').map_or(action.name, |name| name.1)
}

pub fn file() -> PathBuf {
    store::data_dir().join("shortcuts.conf")
}

/// Reads the user's shortcuts.
pub fn load() {
    if let Ok(text) = std::fs::read_to_string(file()) {
        CUSTOM.set(parse(&text));
    }
    bind();
    tell_engine();
}

fn parse(text: &str) -> BTreeMap<&'static str, Vec<String>> {
    let mut custom = BTreeMap::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let Some((name, keys)) = line.split_once('=') else {
            eprintln!("Globe: this shortcut has no \"=\": {line}");
            continue;
        };
        let Some(action) = actions().find(|action| short_name(action) == name.trim() && !is_fixed(action)) else {
            eprintln!("Globe: there is no shortcut called {}", name.trim());
            continue;
        };
        let (good, bad): (Vec<_>, Vec<_>) = keys.split_whitespace().map(String::from).partition(|key| parse_keys(key).is_some_and(|(key, modifiers)| is_usable(key, modifiers)));
        bad.iter().for_each(|key| eprintln!("Globe: {key} cannot be a shortcut"));
        // With nothing after the sign, the action has no shortcut.
        if !good.is_empty() || bad.is_empty() {
            custom.insert(action.name, good);
        }
    }
    custom
}

fn save() {
    let mut text = String::from("# The keyboard shortcuts of Globe. It reads this file when it starts, and writes it when they change in the preferences.\n\
        # Take away the # before a line to change it. Several shortcuts have spaces between them, and none at all turns it off.\n");
    for (title, actions) in SECTIONS {
        text += &format!("\n# {title}\n");
        for action in actions.iter().filter(|action| !is_fixed(action)) {
            let custom = CUSTOM.with_borrow(|custom| custom.get(action.name).map(|keys| keys.join(" ")));
            let mark = if custom.is_some() { "" } else { "# " };
            text += format!("{mark}{} = {}", short_name(action), custom.unwrap_or_else(|| action.keys.join(" "))).trim_end();
            text.push('\n');
        }
    }
    let temporary = file().with_extension("tmp");
    if let Err(error) = std::fs::write(&temporary, text).and_then(|_| std::fs::rename(&temporary, file())) {
        eprintln!("Globe: cannot save the shortcuts: {error}");
    }
}

/// The same keys always look the same. Shift makes another key of some, such as Tab.
fn normal(key: gdk::Key) -> gdk::Key {
    if key == gdk::Key::ISO_Left_Tab { gdk::Key::Tab } else { key.to_lower() }
}
fn parse_keys(text: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    gtk::accelerator_parse(text).map(|(key, modifiers)| (normal(key), modifiers)).filter(|(key, _)| *key != gdk::Key::VoidSymbol)
}
fn only_modifiers(state: gdk::ModifierType) -> gdk::ModifierType {
    state & (gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SHIFT_MASK | gdk::ModifierType::SUPER_MASK)
}
/// Whether keys would not get in the way of typing.
fn is_usable(key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    let strong = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK;
    let alone = gdk::Key::from_name("F1").into_iter().chain((2..=24).filter_map(|n| gdk::Key::from_name(format!("F{n}")))).any(|f| f == key);
    key != gdk::Key::Escape && (modifiers.intersects(strong) || alone)
}

fn matches(binding: &Binding, key: gdk::Key, state: gdk::ModifierType) -> bool {
    // The shift that it takes to type a symbol, such as a plus, is not part of the shortcut.
    let is_symbol = binding.key.to_unicode().is_some_and(|character| !character.is_alphabetic() && !character.is_control());
    binding.key == key && (state == binding.modifiers || is_symbol && state == binding.modifiers | gdk::ModifierType::SHIFT_MASK)
}

/// Puts together which keys do what. Those that the user gave to an action are no longer those of another.
fn bind() {
    let mut bindings: Vec<Binding> = Vec::new();
    let add = |bindings: &mut Vec<Binding>, action: &'static Action, text: &str, custom: bool| {
        if let Some((key, modifiers)) = parse_keys(text) && !bindings.iter().any(|binding| matches(binding, key, modifiers) && (binding.custom || binding.action.name != action.name)) {
            bindings.push(Binding { key, modifiers, text: text.to_owned(), action, custom });
        }
    };
    CUSTOM.with_borrow(|custom| {
        for action in actions() {
            custom.get(action.name).into_iter().flatten().for_each(|text| add(&mut bindings, action, text, true));
        }
        for action in actions().filter(|action| !custom.contains_key(action.name)) {
            action.keys.iter().for_each(|text| add(&mut bindings, action, text, false));
        }
    });
    BINDINGS.set(bindings);
}

/// The shortcuts of an action.
pub fn keys_of(action: &str) -> Vec<String> {
    BINDINGS.with_borrow(|bindings| bindings.iter().filter(|binding| binding.action.name == action).map(|binding| binding.text.clone()).collect())
}
pub fn is_custom(action: &Action) -> bool {
    CUSTOM.with_borrow(|custom| custom.contains_key(action.name))
}
/// The keys as a shortcut, if they can be one.
pub fn as_shortcut(key: gdk::Key, state: gdk::ModifierType) -> Option<String> {
    let (key, modifiers) = (normal(key), only_modifiers(state));
    is_usable(key, modifiers).then(|| gtk::accelerator_name(key, modifiers).to_string())
}
/// What the keys do now.
pub fn user_of(text: &str) -> Option<&'static Action> {
    let (key, modifiers) = parse_keys(text)?;
    find(key, modifiers, |binding| binding.action)
}

/// Gives an action these shortcuts and no others, or its usual ones.
pub fn change(action: &'static Action, keys: Option<Vec<String>>) {
    CUSTOM.with_borrow_mut(|custom| match keys {
        Some(keys) => {
            // Another action that had one of them in the file as well gives it up there too.
            let taken: Vec<_> = keys.iter().filter_map(|text| parse_keys(text)).collect();
            custom.values_mut().for_each(|others| others.retain(|text| !parse_keys(text).is_some_and(|keys| taken.contains(&keys))));
            custom.insert(action.name, keys);
        }
        None => { custom.remove(action.name); }
    });
    changed();
}
pub fn reset_all() {
    CUSTOM.take();
    changed();
}

fn changed() {
    bind();
    save();
    tell_engine();
    let menus = MENUS.with_borrow(|menus| menus.iter().filter_map(|(menu, items)| Some((menu.upgrade()?, items.clone()))).collect::<Vec<_>>());
    for (menu, items) in menus {
        fill(&menu, &items);
    }
    app::windows().iter().for_each(|window| window.shortcuts_changed());
}

thread_local! {
    /// The key of an extension that is held down.
    static HELD: Cell<u32> = const { Cell::new(0) };
    /// The shortcuts that extensions have in windows, and in incognito windows, with their names for them.
    static EXTENSION_KEYS: RefCell<[Vec<(gdk::Key, gdk::ModifierType, String)>; 2]> = const { RefCell::new([Vec::new(), Vec::new()]) };
}
/// The keys that extensions call otherwise than GTK does.
const EXTENSION_NAMES: [(&str, &str); 5] = [("Comma", "comma"), ("Period", "period"), ("PageUp", "Page_Up"), ("PageDown", "Page_Down"), ("Space", "space")];

/// Reads a shortcut as extensions write it, such as Alt+Shift+U.
fn from_extension(text: &str) -> Option<(gdk::Key, gdk::ModifierType)> {
    let mut parts: Vec<&str> = text.split('+').collect();
    let name = parts.pop()?;
    let mut modifiers = gdk::ModifierType::empty();
    for part in parts {
        modifiers |= match part {
            "Alt" => gdk::ModifierType::ALT_MASK,
            "Ctrl" => gdk::ModifierType::CONTROL_MASK,
            "Shift" => gdk::ModifierType::SHIFT_MASK,
            _ => return None,
        };
    }
    let name = EXTENSION_NAMES.iter().find(|names| names.0 == name).map_or(name, |names| names.1);
    Some((normal(gdk::Key::from_name(name)?), modifiers))
}
fn to_extension(binding: &Binding) -> Option<String> {
    if binding.modifiers.contains(gdk::ModifierType::SUPER_MASK) {
        return None;
    }
    let name = binding.key.name()?;
    let name = EXTENSION_NAMES.iter().find(|names| names.1 == name).map_or(name.to_string(), |names| names.0.to_owned());
    let name = if name.chars().count() == 1 { name.to_uppercase() } else { name };
    let modifiers = [(gdk::ModifierType::ALT_MASK, "Alt+"), (gdk::ModifierType::CONTROL_MASK, "Ctrl+"), (gdk::ModifierType::SHIFT_MASK, "Shift+")];
    Some(modifiers.iter().filter(|modifier| binding.modifiers.contains(modifier.0)).map(|modifier| modifier.1).collect::<String>() + &name)
}
/// Extensions get none of Globe's own shortcuts.
fn tell_engine() {
    let names = BINDINGS.with_borrow(|bindings| bindings.iter().filter_map(to_extension).collect::<Vec<_>>()).join("\n");
    unsafe { ffi::gb_set_shortcuts(engine::c(&names).as_ptr()) };
}
pub fn set_extension_keys(normal: &str, private: &str) {
    let read = |text: &str| text.lines().filter_map(|line| from_extension(line).map(|(key, modifiers)| (key, modifiers, line.to_owned()))).collect();
    EXTENSION_KEYS.set([read(normal), read(private)]);
}
/// Runs the shortcut of an extension, if the keys are one.
fn run_extension(widget: Option<gtk::Widget>, key: gdk::Key, code: u32, state: gdk::ModifierType) -> bool {
    if EXTENSION_KEYS.with_borrow(|keys| keys.iter().all(Vec::is_empty)) {
        return false;
    }
    let Some(window) = widget.and_then(|widget| Window::of(&widget)) else { return false };
    // With Shift, a digit is another key.
    let plain = WidgetExt::display(&window.window).translate_key(code, gdk::ModifierType::empty(), 0).map_or(key, |key| key.0);
    let (key, plain, state) = (normal(key), normal(plain), only_modifiers(state));
    let name = EXTENSION_KEYS.with_borrow(|keys| keys[window.private as usize].iter().find(|keys| (keys.0 == key || keys.0 == plain) && keys.1 == state).map(|keys| keys.2.clone()));
    let Some((name, tab)) = name.zip(window.current().filter(|tab| tab.view() != 0)) else { return false };
    unsafe { ffi::gb_extension_shortcut(tab.view(), engine::c(&name).as_ptr()) };
    true
}

pub fn pause(paused: bool) {
    PAUSED.set(paused);
}

/// A menu item that shows its shortcut.
pub fn menu_item(label: &str, action: &str) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), Some(action));
    if let Some(shortcut) = keys_of(action).first() {
        item.set_attribute_value("accel", Some(&shortcut.to_variant()));
    }
    item
}
fn fill(menu: &gio::Menu, items: &MenuItems) {
    menu.remove_all();
    items.iter().for_each(|(label, action)| menu.append_item(&menu_item(label, action)));
}
/// A part of a menu, whose items always show the shortcuts of the moment.
pub fn menu_section(entries: &[(&str, &str)]) -> gio::Menu {
    let menu = gio::Menu::new();
    let items: MenuItems = entries.iter().map(|(label, action)| (label.to_string(), action.to_string())).collect();
    fill(&menu, &items);
    MENUS.with_borrow_mut(|menus| {
        menus.retain(|menu| menu.0.upgrade().is_some());
        menus.push((menu.downgrade(), items));
    });
    menu
}

fn find<R>(key: gdk::Key, state: gdk::ModifierType, get: impl Fn(&Binding) -> R) -> Option<R> {
    let (key, state) = (normal(key), only_modifiers(state));
    BINDINGS.with_borrow(|bindings| bindings.iter().find(|binding| matches(binding, key, state)).map(get))
}

pub fn is_reserved(key: gdk::Key, state: gdk::ModifierType) -> bool {
    find(key, state, |binding| binding.action.reserved).unwrap_or(false)
}

pub fn action_for(key: gdk::Key, state: gdk::ModifierType) -> Option<&'static str> {
    find(key, state, |binding| binding.action.name).filter(|_| !PAUSED.get())
}

/// Text fields of GTK change their direction with Ctrl+Shift+T, which has to reopen a tab instead.
pub fn keep_from(entry: &impl IsA<gtk::Editable>) {
    if let Some(text) = entry.delegate() {
        text.upcast_ref::<gtk::Widget>().action_set_enabled("misc.toggle-direction", false);
    }
}

fn run(controller: &gtk::EventControllerKey, name: &str) -> glib::Propagation {
    let done = controller.widget().is_some_and(|widget| widget.activate_action(name, None).is_ok());
    if done { glib::Propagation::Stop } else { glib::Propagation::Proceed }
}
/// Handles those that the focused widget made no use of. Popovers need this of their own, as their keys do not get to the window.
pub fn add_unused_to(widget: &impl IsA<gtk::Widget>) {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(|controller, key, _, state| action_for(key, state).map_or(glib::Propagation::Proceed, |name| run(controller, name)));
    widget.add_controller(keys);
}

/// Handles the shortcuts wherever in the window the focus is, once the focused widget made no use of the key.
pub fn add_to(window: &(impl IsA<gtk::Window> + IsA<gtk::Widget>)) {
    add_unused_to(window);
    // Text fields and tabs have keys of their own, which come after those that the user chose. A page still gets those
    // that are not reserved.
    let first = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    first.connect_key_released(|_, _, _, _| HELD.set(0));
    first.connect_key_pressed(|controller, key, code, state| {
        if find(key, state, |_| ()).is_none() && !PAUSED.get() && (HELD.get() == code && code != 0 || run_extension(controller.widget(), key, code, state)) {
            // A key that stays down does it only once.
            HELD.set(code);
            return glib::Propagation::Stop;
        }
        let Some((name, custom, reserved)) = find(key, state, |binding| (binding.action.name, binding.custom, binding.action.reserved)).filter(|_| !PAUSED.get()) else {
            return glib::Propagation::Proceed;
        };
        let in_page = controller.widget().and_downcast::<gtk::Window>().and_then(|window| gtk::prelude::GtkWindowExt::focus(&window)).is_some_and(|focus| focus.is::<PageView>());
        let early = custom || ["win.search-tabs", "win.previous-tab", "win.next-tab"].contains(&name);
        if early && (reserved || !in_page) { run(controller, name) } else { glib::Propagation::Proceed }
    });
    window.add_controller(first);
}

pub fn show(window: &impl IsA<gtk::Widget>) {
    use adw::prelude::*;
    let dialog = adw::ShortcutsDialog::new();
    for (title, actions) in SECTIONS {
        let section = adw::ShortcutsSection::new(Some(title));
        for action in *actions {
            if let Some(shortcut) = keys_of(action.name).first() {
                section.add(adw::ShortcutsItem::new(action.title, shortcut));
            }
        }
        dialog.add(section);
    }
    dialog.present(Some(window));
}
