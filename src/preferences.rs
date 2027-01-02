// SPDX-License-Identifier: GPL-3.0-or-later
//! The preferences. Those that concern pages are passed on to the engine.
use crate::{app, engine, ffi, relay, shortcut_editor, start_page, side_tabs::{self, Place}, store::{self, Style}, theme, window::Window};
use adw::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::Cell;

/// The servers to choose from for DNS over HTTPS. The first one is used unless the user says otherwise.
const DNS_SERVERS: [(&str, &str); 4] = [
    ("Cloudflare", "https://cloudflare-dns.com/dns-query"),
    ("Quad9", "https://dns.quad9.net/dns-query"),
    ("Google", "https://dns.google/dns-query"),
    ("AdGuard", "https://dns.adguard-dns.com/dns-query"),
];
/// Names that only the local network knows, so they are left to the system. The engine does so for ".local" by itself.
const LOCAL_DOMAINS: [&str; 8] = ["lan", "home", "home.arpa", "internal", "intranet", "private", "corp", "localdomain"];

const THEMES: [&str; 3] = ["system", "light", "dark"];

/// After how many minutes out of sight a page is unloaded. The engine never does it with 0.
const UNLOAD_TIMES: [(i64, &str); 5] = [(15, "After 15 Minutes"), (30, "After 30 Minutes"), (60, "After 1 Hour"), (120, "After 2 Hours"), (0, "Never")];

const ZOOMS: [i64; 7] = [75, 90, 100, 110, 125, 150, 200];

/// Which version of themselves websites are asked for.
const VERSIONS: [&str; 3] = ["automatic", "desktop", "mobile"];

/// The page that the user chose for new tabs, unless it is Globe's own.
pub fn new_tab_page() -> Option<String> {
    engine::settings()["newTabPageURL"].as_str().filter(|url| !url.is_empty() && *url != "about:newtab").map(String::from)
}

/// Whether every screen is as small as that of a phone, whichever way it is held.
fn is_phone() -> bool {
    let Some(display) = gdk::Display::default() else { return false };
    let monitors: Vec<_> = display.monitors().iter::<gdk::Monitor>().flatten().map(|monitor| monitor.geometry()).collect();
    !monitors.is_empty() && monitors.iter().all(|area| area.width().min(area.height()) < 540)
}

/// Whether this is a page of the store for extensions. It hides most of them from phones, although Globe can install them there.
pub fn is_extension_store(url: &str) -> bool {
    store::host(url) == "addons.mozilla.org"
}

/// Tells websites whether this is a phone. Many send another page then, no matter how narrow the window is.
/// The engine tells all pages the same, so they are told of a desktop while the store for extensions is on the screen or about
/// to be loaded. Returns whether this has changed.
pub fn send_version(loading: Option<&str>) -> bool {
    thread_local!(static SENT: Cell<bool> = const { Cell::new(false) });
    let mobile = match store::text("website-version").as_deref() {
        Some("mobile") => true,
        Some("desktop") => false,
        _ => is_phone(),
    };
    let mobile = mobile && !loading.is_some_and(is_extension_store)
        && !app::windows().iter().filter_map(Window::current).any(|tab| is_extension_store(&tab.url.borrow()));
    // The engine empties its cache for this, and starts as a desktop.
    let changed = SENT.replace(mobile) != mobile;
    if changed {
        unsafe { ffi::gb_set_mobile(mobile) };
    }
    changed
}

pub fn send_to_engine() {
    send_version(None);
    unsafe { ffi::gb_set_spelling(store::flag("spell-check", true)) };
    // This used to darken websites under a light theme too. Whoever had it on keeps dark websites.
    if !store::flag("darken-prepared", false) {
        if engine::settings()["content"]["enableForceDark"] == true {
            engine::update_settings(&json!({ "appearance": { "websiteColorScheme": "dark" } }));
        }
        store::set("darken-prepared", true);
    }
    engine::update_settings(&json!({
        "globalPrivacyControl": store::flag("privacy-control", true),
        "content": { "defaultZoomLevelFactor": store::number("default-zoom", 100) as f64 / 100.0 },
    }));
}

/// Turns off the engine's check for new versions of Ladybird, which say nothing about Globe. It runs as soon as the
/// engine starts, so this has to be in place before that.
pub fn prepare_engine_profile(profile: &std::path::Path) {
    let path = profile.join("config/Settings.json");
    let before = std::fs::read(&path).ok().and_then(|text| serde_json::from_slice::<Value>(&text).ok())
        .filter(Value::is_object).unwrap_or_else(|| json!({}));
    let mut settings = before.clone();
    settings["backgroundNetworking"]["features"]["updateChecks"] = json!(false);
    // This is done once for every profile, so that turning it off lasts. A server that was chosen before is kept.
    let first_time = !store::flag("dns-prepared", false);
    if first_time && settings["dnsSettings"]["mode"] != "custom" {
        settings["dnsSettings"] = dns_settings(DNS_SERVERS[0].1).expect("the address is valid");
        settings["dnsSettings"]["exceptions"] = match &before["dnsSettings"]["exceptions"] {
            Value::Array(exceptions) if !exceptions.is_empty() => json!(exceptions),
            _ => json!(LOCAL_DOMAINS),
        };
    }
    // The engine waits for two hours unless something else was chosen, and so did every version without this preference.
    let unload_after = &mut settings["tabs"]["discardHiddenTabsAfterMinutes"];
    if !store::flag("unload-prepared", false) && (unload_after.is_null() || *unload_after == 120) {
        *unload_after = json!(60);
    }
    if settings == before {
        store::set("unload-prepared", true);
        store::set("dns-prepared", true);
        return;
    }
    let saved = std::fs::create_dir_all(profile.join("config")).and_then(|_| std::fs::write(&path, settings.to_string()));
    if let Err(error) = saved {
        eprintln!("Globe: cannot prepare the engine's settings: {error}");
    } else {
        store::set("dns-prepared", true);
        store::set("unload-prepared", true);
    }
}

/// The engine's settings for DNS over HTTPS with the server at an address, if that is one.
fn dns_settings(address: &str) -> Option<Value> {
    let address = address.trim();
    let address = if address.contains("://") { address.to_owned() } else { format!("https://{address}") };
    let uri = glib::Uri::parse(&address, glib::UriFlags::ENCODED).ok().filter(|uri| uri.scheme() == "https" && uri.userinfo().is_none())?;
    let host = uri.host().filter(|host| !host.is_empty() && host.is_ascii() && !host.contains('%'))?;
    let port = if uri.port() == -1 { 443 } else { uri.port() };
    let path = match (uri.path().as_str(), uri.query()) {
        ("" | "/", None) => "/dns-query".to_owned(),
        (path, None) => path.to_owned(),
        (path, Some(query)) => format!("{path}?{query}"),
    };
    (port > 0 && path.starts_with('/')).then(|| json!({ "mode": "custom", "type": "https", "server": host.as_str(), "port": port, "path": path, "auto": false }))
}

/// The address of the server that is asked over HTTPS, if one is.
fn dns_address(settings: &Value) -> Option<String> {
    if settings["mode"] != "custom" || settings["type"] != "https" {
        return None;
    }
    let host = settings["server"].as_str()?;
    let host = if host.contains(':') { format!("[{host}]") } else { host.to_owned() };
    let port = settings["port"].as_u64().filter(|port| *port != 443).map(|port| format!(":{port}")).unwrap_or_default();
    Some(format!("https://{host}{port}{}", settings["path"].as_str()?))
}

/// Has Globe's relay look names up like the engine does.
fn apply_dns(settings: &Value) {
    let server = dns_address(settings);
    relay::set_dns(relay::Dns {
        unsupported: server.is_none() && settings["mode"] == "custom",
        exceptions: settings["exceptions"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_lowercase).collect(),
        server,
    });
}

/// Applies the settings that Globe itself follows.
pub fn apply() {
    apply_dns(&engine::settings()["dnsSettings"]);
    apply_theme();
}

/// Shows the theme that the settings ask for, in the interface and in web pages.
pub fn apply_theme() {
    thread_local!(static APPLIED: Cell<Option<(bool, bool, u32)>> = const { Cell::new(None) });
    let appearance = &engine::settings()["appearance"];
    let style = adw::StyleManager::default();
    // This may lead back here, before it returns.
    style.set_color_scheme(match appearance["interfaceTheme"].as_str() {
        Some("light") => adw::ColorScheme::ForceLight,
        Some("dark") => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
    });
    let dark = style.is_dark();
    let websites = websites_dark();
    darken_websites(websites);
    let accent = style.accent_color().to_rgba();
    let accent = [accent.red(), accent.green(), accent.blue()].iter().fold(0, |all, part| all << 8 | (part * 255.0).round() as u32);
    let theme = (dark, websites, accent);
    let before = APPLIED.replace(Some(theme));
    if before != Some(theme) {
        unsafe { ffi::gb_set_theme(dark, websites, accent) };
        if before.is_some_and(|before| before.1 != websites) {
            app::wake_hidden_pages();
        }
    }
}

fn websites_dark() -> bool {
    match engine::settings()["appearance"]["websiteColorScheme"].as_str() {
        Some("light") => false,
        Some("dark") => true,
        _ => adw::StyleManager::default().is_dark(),
    }
}

/// Has the engine darken the websites that have no dark style, but only while websites are to be dark.
fn darken_websites(dark: bool) {
    thread_local!(static SENT: Cell<Option<bool>> = const { Cell::new(None) });
    let active = engine::settings()["content"]["enableForceDark"] == true;
    // It was changed on the engine's own settings page.
    if dark && SENT.get().is_some_and(|sent| sent != active) {
        store::set("darken-websites", active);
    }
    let wanted = dark && store::flag("darken-websites", true);
    SENT.set(Some(wanted));
    if active != wanted {
        engine::update_settings(&json!({ "content": { "enableForceDark": wanted } }));
    }
}

fn theme_row(title: &str, names: [&str; 3], key: &'static str) -> adw::ComboRow {
    let settings = engine::settings();
    let current = THEMES.iter().position(|theme| settings["appearance"][key] == *theme).unwrap_or(0);
    let row = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&names)).selected(current as u32).build();
    row.connect_selected_notify(move |row| {
        engine::update_settings(&json!({ "appearance": { key: THEMES[row.selected() as usize] } }));
        apply_theme();
    });
    row
}

/// Whether windows look like those of GNOME, or have the tabs, sizes and colors of another browser.
fn style_row(overview: &adw::SwitchRow) -> adw::ComboRow {
    let row = adw::ComboRow::builder().title("Application Style").subtitle("How tabs, the toolbar and the address look")
        .model(&gtk::StringList::new(&["GNOME", "Chrome", "Edge", "Firefox", "Safari"])).selected(Style::ALL.iter().position(|style| *style == store::style()).unwrap_or(0) as u32).build();
    row.connect_selected_notify(glib::clone!(#[weak] overview, move |row| {
        store::set("layout", Style::ALL[row.selected() as usize].name());
        overview.set_active(store::shows_overview_button());
        app::windows().iter().for_each(Window::lay_out);
    }));
    row
}

/// Where the tabs are, and whether their sidebar gets wide under the pointer while it is closed.
fn tabs_place_rows() -> (adw::ComboRow, adw::SwitchRow) {
    let place = adw::ComboRow::builder().title("Tabs").subtitle("F9 opens and closes the sidebar")
        .model(&gtk::StringList::new(&["At the Top", "On the Side", "Everything in the Sidebar"])).selected(Place::ALL.iter().position(|place| *place == Place::chosen()).unwrap_or(0) as u32).build();
    let widens = adw::SwitchRow::builder().title("Expand Sidebar on Hover").subtitle("Shows the titles of tabs while the sidebar is closed").active(side_tabs::widens())
        .sensitive(Place::chosen() != Place::Top).build();
    place.connect_selected_notify(glib::clone!(#[weak] widens, move |row| {
        let place = Place::ALL[row.selected() as usize];
        place.choose();
        widens.set_sensitive(place != Place::Top);
        app::windows().iter().for_each(Window::lay_out);
    }));
    widens.connect_active_notify(|row| store::set("tabs-sidebar-widens", row.is_active()));
    (place, widens)
}

/// It follows the style until the user changes it.
fn overview_row() -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title("Show View All Tabs Button").subtitle("Opens an overview with pictures of all tabs")
        .active(store::shows_overview_button()).build();
    row.connect_active_notify(|row| if row.is_active() != store::shows_overview_button() {
        store::set("overview-button", row.is_active());
        app::windows().iter().for_each(Window::lay_out);
    });
    row
}

fn bookmarks_bar_row() -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title("Bookmarks Bar").subtitle("Below the address, unless the window is narrow").active(store::flag("bookmarks-bar", false)).build();
    row.connect_active_notify(|row| {
        store::set("bookmarks-bar", row.is_active());
        app::windows().iter().for_each(Window::lay_out);
    });
    row
}

fn firefox_theme_row() -> adw::ActionRow {
    let row = adw::ActionRow::builder().title("Firefox Theme").use_markup(false).subtitle_lines(2).build();
    let remove = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove").valign(gtk::Align::Center).css_classes(["flat"]).build();
    let find = gtk::Button::builder().label("Get Themes").valign(gtk::Align::Center).build();
    let update = glib::clone!(#[weak] row, #[weak] remove, move || {
        let name = theme::name();
        row.set_subtitle(&match &name {
            Some(name) if store::style().is_strip() => name.clone(),
            Some(name) => format!("{name}. Shows in the styles of Chrome, Edge and Firefox"),
            None => "None. For the styles of Chrome, Edge and Firefox".to_owned(),
        });
        remove.set_visible(name.is_some());
    });
    update();
    remove.connect_clicked(move |_| {
        theme::remove();
        update();
    });
    find.connect_clicked(|button| if let Some(window) = Window::of(button) {
        if let Some(dialog) = button.ancestor(adw::Dialog::static_type()).and_downcast::<adw::Dialog>() {
            dialog.close();
        }
        window.add_tab(None, true).load("https://addons.mozilla.org/firefox/themes/");
    });
    row.add_suffix(&remove);
    row.add_suffix(&find);
    row
}

fn appearance_group() -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Appearance").build();
    group.add(&theme_row("Theme", ["Follow System", "Light", "Dark"], "interfaceTheme"));
    group.add(&theme_row("Websites", ["Same as Theme", "Light", "Dark"], "websiteColorScheme"));
    let darken = adw::SwitchRow::builder().title("Darken Light-Only Websites").subtitle("When websites are dark, also darken those without a dark style")
        .active(store::flag("darken-websites", true)).build();
    darken.connect_active_notify(|row| {
        store::set("darken-websites", row.is_active());
        darken_websites(websites_dark());
    });
    group.add(&darken);
    group.add(&firefox_theme_row());
    group.add(&bookmarks_bar_row());
    let (place, widens) = tabs_place_rows();
    group.add(&place);
    group.add(&widens);
    group
}

fn dns_group(dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Secure DNS")
        .description("Hides from your network which sites are looked up. The provider sees them instead. If pages stop loading, such as on a Wi-Fi network with a sign-in page, turn this off.").build();
    let active = dns_address(&engine::settings()["dnsSettings"]);
    let address = active.clone().or_else(|| store::text("dns-server")).unwrap_or_else(|| DNS_SERVERS[0].1.into());
    let known = DNS_SERVERS.iter().position(|server| server.1 == address);

    let toggle = adw::SwitchRow::builder().title("DNS over HTTPS").subtitle("Look up website addresses over an encrypted connection").active(active.is_some()).build();
    let names: Vec<_> = DNS_SERVERS.iter().map(|server| server.0).chain(["Custom"]).collect();
    let provider = adw::ComboRow::builder().title("Provider").model(&gtk::StringList::new(&names)).selected(known.unwrap_or(DNS_SERVERS.len()) as u32).build();
    let custom = adw::EntryRow::builder().title("Server Address").show_apply_button(true).input_purpose(gtk::InputPurpose::Url).build();
    if known.is_none() {
        custom.set_text(&address);
    }
    toggle.bind_property("active", &provider, "sensitive").sync_create().build();
    toggle.bind_property("active", &custom, "sensitive").sync_create().build();
    custom.set_visible(known.is_none());

    // An address that is not finished changes nothing, so the server from before stays in use.
    let apply = glib::clone!(#[weak] toggle, #[weak] provider, #[weak] custom, move || {
        if !toggle.is_active() {
            engine::update_settings(&json!({ "dnsSettings": { "mode": "system" } }));
            apply();
            return;
        }
        let address = DNS_SERVERS.get(provider.selected() as usize).map(|server| server.1.to_owned()).unwrap_or_else(|| custom.text().into());
        let settings = dns_settings(&address);
        if settings.is_none() && !address.is_empty() { custom.add_css_class("error") } else { custom.remove_css_class("error") }
        if let Some(settings) = settings {
            store::set("dns-server", dns_address(&settings));
            engine::update_settings(&json!({ "dnsSettings": settings }));
            apply();
        }
    });
    toggle.connect_active_notify(glib::clone!(#[strong] apply, move |_| apply()));
    provider.connect_selected_notify(glib::clone!(#[strong] apply, #[weak] custom, move |provider| {
        let chosen = provider.selected() as usize == DNS_SERVERS.len();
        custom.set_visible(chosen);
        if chosen {
            // The dialog scrolls to the entry, for which it needs its place first.
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), glib::clone!(#[weak] custom, move || { custom.grab_focus(); }));
        }
        apply();
    }));
    custom.connect_apply(move |_| apply());
    group.add(&toggle);
    group.add(&provider);
    group.add(&custom);
    let unblock = adw::SwitchRow::builder().title("Connection Recovery").subtitle("If the network cuts off a website, reconnect with its name sent in two parts")
        .active(store::flag("unblock", true)).build();
    unblock.connect_active_notify(glib::clone!(#[weak] dialog, move |row| {
        store::set("unblock", row.is_active());
        ask_for_restart(&dialog);
    }));
    group.add(&unblock);
    group
}

/// The address of a proxy the way that the engine takes it, if the text is one.
fn proxy_address(text: &str) -> Option<String> {
    let text = text.trim();
    let (scheme, rest) = text.split_once("://").unwrap_or(("http", text));
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => "http",
        "https" => "https",
        // With these, the proxy also looks up the names of sites. Otherwise the network could tell which they are.
        "socks" | "socks5" | "socks5h" => "socks5h",
        "socks4" | "socks4a" => "socks4a",
        _ => return None,
    };
    let address = format!("{scheme}://{}", rest.trim_end_matches('/'));
    let uri = glib::Uri::parse(&address, glib::UriFlags::ENCODED).ok()?;
    let complete = uri.host().is_some_and(|host| !host.is_empty()) && uri.port() > 0 && uri.path().is_empty() && uri.query().is_none();
    complete.then_some(address)
}

/// The proxy that the user wants, if any.
pub fn proxy() -> Option<String> {
    store::text("proxy").filter(|_| store::flag("use-proxy", false)).and_then(|text| proxy_address(&text))
}

/// What the engine connects through: the user's proxy, or else Globe's own relay.
pub fn engine_proxy() -> Option<String> {
    // A proxy that the system asks for is left to the engine.
    let from_system = || std::env::vars_os().any(|(name, value)| {
        !value.is_empty() && ["http_proxy", "https_proxy", "all_proxy"].contains(&name.to_string_lossy().to_lowercase().as_str())
    });
    proxy().or_else(|| {
        if from_system() {
            return None;
        }
        let relay = store::flag("unblock", true).then(relay::start)?;
        relay.inspect_err(|error| eprintln!("Globe: cannot start the relay: {error}")).ok()
    })
}

fn ask_for_restart(dialog: &adw::PreferencesDialog) {
    dialog.add_toast(adw::Toast::builder().title("Restart Globe to apply this").button_label("_Restart").action_name("app.restart").timeout(0).build());
}

fn proxy_group(dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Proxy")
        .description("Loads websites through another server, such as one of a VPN provider. It also looks up their addresses then, instead of the DNS provider.").build();
    let toggle = adw::SwitchRow::builder().title("Use a Proxy").active(proxy().is_some()).build();
    let address = adw::EntryRow::builder().title("Address, such as socks5://host:1080").show_apply_button(true).input_purpose(gtk::InputPurpose::Url)
        .text(store::text("proxy").unwrap_or_default()).build();
    toggle.bind_property("active", &address, "sensitive").sync_create().build();
    let apply = glib::clone!(#[weak] toggle, #[weak] address, #[weak] dialog, move || {
        let before = proxy();
        let text = address.text();
        let valid = proxy_address(&text).is_some();
        if valid || text.is_empty() { address.remove_css_class("error") } else { address.add_css_class("error") }
        // As above, an address that is not finished changes nothing.
        if !toggle.is_active() {
            store::set("use-proxy", false);
        } else if valid {
            store::set("proxy", text.trim());
            store::set("use-proxy", true);
        }
        if proxy() != before {
            ask_for_restart(&dialog);
        }
    });
    toggle.connect_active_notify(glib::clone!(#[strong] apply, #[weak] address, move |toggle| {
        apply();
        if toggle.is_active() && proxy().is_none() {
            address.grab_focus();
        }
    }));
    address.connect_apply(move |_| apply());
    group.add(&toggle);
    group.add(&address);
    group
}

fn new_tab_rows(group: &adw::PreferencesGroup) {
    let current = new_tab_page();
    let choice = adw::ComboRow::builder().title("New Tab Page").model(&gtk::StringList::new(&["Start Page", "Website"])).selected(current.is_some() as u32).build();
    let address = adw::EntryRow::builder().title("Address of the Website").show_apply_button(true).input_purpose(gtk::InputPurpose::Url)
        .text(current.as_deref().unwrap_or("")).visible(current.is_some()).build();
    // As with the DNS server, an address that is not finished changes nothing.
    let apply = glib::clone!(#[weak] choice, #[weak] address, move || {
        let text = address.text();
        let url = engine::url_from_input(text.trim());
        let wanted = if choice.selected() == 0 { Some("about:newtab".to_owned()) } else { url.clone() };
        if url.is_some() || text.is_empty() { address.remove_css_class("error") } else { address.add_css_class("error") }
        if let Some(url) = wanted {
            engine::update_settings(&json!({ "newTabPageURL": url }));
        }
    });
    choice.connect_selected_notify(glib::clone!(#[strong] apply, #[weak] address, move |choice| {
        address.set_visible(choice.selected() == 1);
        if choice.selected() == 1 {
            glib::timeout_add_local_once(std::time::Duration::from_millis(100), glib::clone!(#[weak] address, move || { address.grab_focus(); }));
        }
        apply();
    }));
    address.connect_apply(move |_| apply());
    group.add(&choice);
    group.add(&address);
    let customize = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text("Customize").valign(gtk::Align::Center).css_classes(["flat"]).visible(current.is_none()).build();
    customize.connect_clicked(|button| if let Some(window) = Window::of(button) { start_page::show_options(&window) });
    choice.connect_selected_notify(glib::clone!(#[weak] customize, move |choice| customize.set_visible(choice.selected() == 0)));
    choice.add_suffix(&customize);
}

fn version_row() -> adw::ComboRow {
    let current = store::text("website-version");
    let row = adw::ComboRow::builder().title("Version of Websites").subtitle("Pages that are open change once you reload them")
        .model(&gtk::StringList::new(&["Automatic", "Desktop", "Mobile"])).selected(VERSIONS.iter().position(|version| current.as_deref() == Some(*version)).unwrap_or(0) as u32).build();
    row.connect_selected_notify(|row| {
        store::set("website-version", VERSIONS[row.selected() as usize]);
        send_version(None);
    });
    row
}

/// The engine blocks nothing without lists, which it has and keeps up to date, but leaves off.
fn block_ads_row() -> adw::SwitchRow {
    let has_lists = || {
        let settings = &engine::settings()["contentBlockers"];
        let listed = |key: &str| settings[key].as_array().is_some_and(|lists| lists.iter().any(|list| list["enabled"] == true));
        settings["builtInLists"].as_object().is_some_and(|lists| lists.values().any(|enabled| *enabled == true)) || listed("customSubscriptions") || listed("localLists")
            || settings["customFilters"].as_str().is_some_and(|filters| !filters.trim().is_empty())
    };
    let active = engine::settings()["contentBlockers"]["enabled"] == true && has_lists();
    let row = adw::SwitchRow::builder().title("Block Ads and Trackers").subtitle("With EasyList and EasyPrivacy. More lists are in the engine settings").active(active).build();
    row.connect_active_notify(move |row| {
        let mut blockers = json!({ "enabled": row.is_active() });
        // Lists that were chosen in the engine's settings stay as they are.
        if row.is_active() && !has_lists() {
            blockers["builtInLists"] = json!({ "easyList": true, "easyPrivacy": true });
        }
        let mut changes = json!({ "contentBlockers": blockers });
        if row.is_active() {
            // Without this the engine never gets the lists.
            changes["backgroundNetworking"]["features"]["contentBlockerSubscriptionUpdates"] = json!(true);
        }
        engine::update_settings(&changes);
    });
    row
}

fn switch(title: &str, subtitle: &str, key: &'static str, default: bool) -> adw::SwitchRow {
    let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(store::flag(key, default)).build();
    row.connect_active_notify(move |row| {
        store::set(key, row.is_active());
        send_to_engine();
    });
    row
}

pub fn show(window: &Window) {
    let general = adw::PreferencesGroup::builder().title("General").build();
    let overview = overview_row();
    general.add(&style_row(&overview));
    general.add(&overview);
    let names: Vec<_> = store::SEARCH_ENGINES.iter().map(|engine| engine.name).collect();
    let current = store::SEARCH_ENGINES.iter().position(|engine| engine.name == store::search_engine().name).unwrap_or(0);
    let search = adw::ComboRow::builder().title("Search Engine").model(&gtk::StringList::new(&names)).selected(current as u32).build();
    search.connect_selected_notify(|row| {
        store::set("search-engine", store::SEARCH_ENGINES[row.selected() as usize].name);
        app::windows().iter().for_each(Window::lay_out);
    });
    general.add(&search);
    general.add(&switch("Search Suggestions", "Send what is typed in the address bar to the search engine. Not in incognito windows", "search-suggestions", true));
    new_tab_rows(&general);
    general.add(&switch("Reopen Tabs at Start", "Continue where you left off", "restore-session", true));
    general.add(&switch("Ask Where to Save Downloads", "Otherwise they go to the Downloads folder", "ask-download", false));

    let keys = adw::ActionRow::builder().title("Keyboard Shortcuts").activatable(true).build();
    keys.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    general.add(&keys);

    let pages = adw::PreferencesGroup::builder().title("Web Pages").build();
    let labels: Vec<_> = ZOOMS.iter().map(|zoom| format!("{zoom}%")).collect();
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    let zoom = store::number("default-zoom", 100);
    let zoom = adw::ComboRow::builder().title("Default Zoom").model(&gtk::StringList::new(&labels)).selected(ZOOMS.iter().position(|z| *z == zoom).unwrap_or(2) as u32).build();
    zoom.connect_selected_notify(|row| {
        store::set("default-zoom", ZOOMS[row.selected() as usize]);
        send_to_engine();
    });
    pages.add(&zoom);
    let current = engine::settings()["tabs"]["discardHiddenTabsAfterMinutes"].as_i64().unwrap_or(120);
    let names: Vec<_> = UNLOAD_TIMES.iter().map(|time| time.1).collect();
    let unload = adw::ComboRow::builder().title("Unload Hidden Tabs").subtitle("Frees their memory. They load again when you return to them")
        .model(&gtk::StringList::new(&names)).selected(UNLOAD_TIMES.iter().position(|time| time.0 == current).unwrap_or(3) as u32).build();
    unload.connect_selected_notify(|row| {
        engine::update_settings(&json!({ "tabs": { "discardHiddenTabsAfterMinutes": UNLOAD_TIMES[row.selected() as usize].0 } }));
    });
    pages.add(&unload);
    pages.add(&version_row());
    pages.add(&block_ads_row());
    pages.add(&switch("Smooth Touch Scrolling", "On a touchscreen, pages glide on after a flick", "touch-momentum", true));
    pages.add(&switch("Faster Mouse Wheel", "Quick turns of the wheel scroll further", "wheel-speedup", true));
    pages.add(&switch("Check Spelling", "Of what you type in pages, with the dictionaries for the languages of your desktop", "spell-check", true));
    pages.add(&switch("Swipe to Go Back or Forward", "With two fingers on a touchpad, where a page does not scroll sideways", "swipe-navigation", true));
    pages.add(&switch("Ask Sites Not to Sell Your Data", "Sends the Global Privacy Control signal", "privacy-control", true));
    pages.add(&switch("Inspect Element", "Show it in the menu of pages, for web developers", "developer-tools", false));

    let engine_group = adw::PreferencesGroup::builder().title("Ladybird Engine").build();
    let more = adw::ActionRow::builder().title("Engine Settings").subtitle("Cookies, site data, permissions and more").activatable(true).build();
    more.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    engine_group.add(&more);

    let dialog = adw::PreferencesDialog::new();
    let page = adw::PreferencesPage::new();
    page.add(&general);
    page.add(&appearance_group());
    page.add(&dns_group(&dialog));
    page.add(&proxy_group(&dialog));
    page.add(&pages);
    page.add(&engine_group);
    dialog.add(&page);
    keys.connect_activated(glib::clone!(#[weak] dialog, move |_| dialog.push_subpage(&shortcut_editor::page())));
    more.connect_activated(glib::clone!(#[weak] dialog, #[strong] window, move |_| {
        dialog.close();
        window.add_tab(None, true).load("about:settings");
    }));
    dialog.present(Some(&window.window));
}
